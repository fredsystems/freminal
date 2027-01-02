// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Search-in-scrollback: the overlay UI, and what the view does with matches.
//! Matching itself is in [`super::search_engine`], and runs on the pane's
//! search thread (`search_worker`).
//!
//! The search runs against a full-buffer corpus (scrollback + visible)
//! fetched on demand from the PTY thread via
//! `InputEvent::RequestSearchBuffer`, and refreshed once output has changed the
//! buffer since it was cut: the snapshot's output generation is newer than the
//! corpus's. At equal generations a differing extent (`row_base` +
//! `total_rows`) refreshes it too, as a safety net. A corpus newer than the
//! snapshot being drawn is left alone. See `SearchState::corpus_is_stale`.
//!
//! # Data flow
//!
//! 1. The user opens the search overlay (`Ctrl+Shift+F` → `KeyAction::OpenSearch`).
//! 2. The overlay is rendered as an `egui::Area` on top of the terminal area.
//! 3. The widget sends `InputEvent::RequestSearchBuffer` to the PTY thread,
//!    which responds with the concatenated scrollback + visible `TChar` data.
//! 4. The corpus and the query go to the search thread, and a later frame's
//!    `SearchState::advance_search()` stores what it found in
//!    `SearchState::matches`.  Match rows are stable logical row numbers
//!    (`RowNumber`), numbered from the corpus's `row_base`.
//! 5. `matches_to_highlights()` filters to the visible window and converts
//!    rows to screen-relative for the renderer vertex builder.
//! 6. The current match scroll offset is updated by `scroll_to_match()`,
//!    which converts the match's row number to a buffer index at the seam.

use super::chrome_paint::close_button::card_close_button;
use super::chrome_paint::surface::ChromeShape;
use super::chrome_style::chrome_theme;
use super::icons::ChromeIcon;
use super::select_list::{ListInput, focus_before_field};
use super::window_overlay::PaneSurface;
use crossbeam_channel::Sender;
use egui::{self, Align2, Area, Color32, Frame, Key, Order, Pos2, Rect, Shadow, Ui};
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_terminal_emulator::{io::InputEvent, snapshot::TerminalSnapshot};

use super::hover_cursor::HoverAffordance;
use super::{
    panes::PaneId,
    renderer::MatchHighlight,
    search_engine::{MatchTotal, QUERY_CHAR_LIMIT, SearchedRows},
    view_state::{BarReport, BarTint, SearchState, SearchStatus, ViewState},
};

// ---------------------------------------------------------------------------
//  Search result returned from the overlay widget
// ---------------------------------------------------------------------------

/// Action produced by the search overlay on a given frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchBarAction {
    /// No action this frame.
    None,
    /// The user pressed the close button or Escape while the search bar was focused.
    Close,
    /// Navigate to the next match.
    Next,
    /// Navigate to the previous match.
    Prev,
}

/// Safety classification for a search bar's actual paint bounds this frame.
///
/// [`Self::Bounded`] means every pixel [`show_search_bar`] painted this
/// frame stayed inside [`SearchBarFrame::paint_rect`] -- the caller may
/// treat the previous and current frame's rect as the search overlay's
/// complete damage, and does not need to force the whole window `Full`
/// while search is open. [`Self::TooltipMayEscape`] means a tooltip-bearing
/// control (Prev, Next, Close, or the match-case checkbox) is hovered this
/// frame, so egui's hover-delay tooltip may paint outside `paint_rect` once
/// it appears.
///
/// This may over-report during the tooltip delay (safe: a needless repaint
/// of a small region for a few frames); assuming a tooltip bound that does
/// not actually exist would under-report (a stale tooltip fragment left on
/// screen with no later event to correct it) -- the same asymmetry
/// `frame_dirty::ChangedRows` documents for row-level damage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchOverlaySafety {
    /// The bar's chrome painted only inside `paint_rect` this frame.
    Bounded,
    /// A tooltip-bearing control is hovered; chrome may escape `paint_rect`.
    TooltipMayEscape,
}

impl SearchOverlaySafety {
    /// Conservatively combine independent search-overlay paint sources.
    /// Any source whose tooltip may escape makes the whole overlay
    /// unbounded for this frame.
    #[must_use]
    pub(super) const fn combine(self, other: Self) -> Self {
        if matches!(self, Self::TooltipMayEscape) || matches!(other, Self::TooltipMayEscape) {
            Self::TooltipMayEscape
        } else {
            Self::Bounded
        }
    }
}

/// What [`show_search_bar`] actually drew this frame.
///
/// Replaces the bare [`SearchBarAction`] the function used to return, so the
/// caller can build the search overlay's exact old/new damage instead of
/// treating every open-search frame as globally damaging.
#[derive(Debug, Clone, Copy)]
pub struct SearchBarFrame {
    /// The action the user triggered this frame, if any.
    pub action: SearchBarAction,
    /// The bar's actual paint bounds this frame, in the same logical-point
    /// coordinate space as the `terminal_rect` passed in: the rect the popup
    /// frame was drawn in, together with its drop shadow. See
    /// `expand_by_shadow_margin`.
    pub paint_rect: Rect,
    /// Whether this frame's chrome is safely bounded to `paint_rect`.
    pub safety: SearchOverlaySafety,
    /// How long until the caller must draw the bar again with no further
    /// input: until it says something else, or zero when it was drawn out of
    /// place because its size changed.
    pub changes_in: Option<std::time::Duration>,
}

/// The bounds of a popup frame drawn at `frame_rect` with its drop shadow.
///
/// A [`Shadow::margin`] is negative on the side the shadow is offset away
/// from, so the margin alone would cut into the frame. The result is never
/// smaller than `frame_rect`.
///
/// Pure and free of any `Ui`/`Context`, so the arithmetic is unit-testable
/// directly against an asymmetric [`Shadow`].
#[must_use]
fn expand_by_shadow_margin(frame_rect: Rect, shadow: Shadow) -> Rect {
    frame_rect.union(frame_rect + shadow.margin())
}

/// Whether a bar drawn at `drawn` must be drawn again to move to where its
/// area reports it, at `reported`.
///
/// A bar held at the window's edge, in a pane narrower than itself, stays
/// where it was drawn. A change of its size then asks for a frame that moves
/// nothing, once.
///
/// Only the top-left corners are compared, by more than one physical pixel on
/// either axis. A settled bar matches exactly today; the allowance is there so
/// that a rounding difference within a pixel, which no further frame would
/// correct, can never keep asking for frames.
#[must_use]
fn is_out_of_place(drawn: Rect, reported: Rect, pixels_per_point: f32) -> bool {
    (drawn.min - reported.min).abs().max_elem() > 1.0 / pixels_per_point
}

// ---------------------------------------------------------------------------
//  Highlights
// ---------------------------------------------------------------------------

/// Convert `SearchState::matches` into `MatchHighlight` instances suitable
/// for the renderer vertex builder.
///
/// Only matches whose row falls within the `term_height` rows starting at
/// `window_start` are included. Logical row numbers are converted to rows
/// relative to the window for rendering; a match whose row is evicted (below
/// the window) or in the other screen's namespace is simply not drawn.
///
/// The current match uses `is_current = true`; all others use `is_current = false`.
///
/// The matches must be in ascending row order, which is the order a search
/// returns them in and which translating them through splices keeps. Only the
/// matches in the window are then visited, however many there are.
#[must_use]
pub fn matches_to_highlights(
    state: &SearchState,
    window_start: RowNumber,
    term_height: usize,
) -> Vec<MatchHighlight> {
    let first = state
        .matches
        .partition_point(|span| span.row < window_start);
    let highlights: Vec<_> = state
        .matches
        .iter()
        .enumerate()
        .skip(first)
        .map_while(|(i, span)| {
            // `None` past the window, and for the other screen's rows, which
            // all number after every primary row.
            let row = span
                .row
                .rows_after(window_start)
                .filter(|&row| row < term_height)?;
            Some(MatchHighlight {
                row,
                col_start: span.col_start,
                col_end: span.col_end,
                is_current: i == state.current_match,
            })
        })
        .collect();
    // Only what was looked at, and its neighbours: checking every match would
    // cost the walk this avoids.
    debug_assert!(
        state
            .matches
            .iter()
            .skip(first.saturating_sub(1))
            .take(highlights.len().saturating_add(2))
            .is_sorted_by_key(|span| span.row),
        "search matches are in row order"
    );
    highlights
}

/// [`matches_to_highlights`] by looking at every match, whatever their order:
/// what the binary search is checked against.
#[cfg(test)]
fn matches_to_highlights_by_walking(
    state: &SearchState,
    window_start: RowNumber,
    term_height: usize,
) -> Vec<MatchHighlight> {
    state
        .matches
        .iter()
        .enumerate()
        .filter_map(|(i, span)| {
            let row = span.row.rows_after(window_start)?;
            (row < term_height).then_some(MatchHighlight {
                row,
                col_start: span.col_start,
                col_end: span.col_end,
                is_current: i == state.current_match,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
//  Scroll-to-match
// ---------------------------------------------------------------------------

/// Adjust `view_state.scroll_offset` so that the current match row is
/// centred (or at least visible) in the viewport.
///
/// Returns `Some(new_offset)` when the scroll offset was updated (the caller
/// should send `InputEvent::ScrollView` to the PTY thread), or `None` when
/// no change was needed (no matches, or the offset did not change).
pub fn scroll_to_match(view_state: &mut ViewState, snap: &TerminalSnapshot) -> Option<usize> {
    let span = view_state.search_state.current()?;
    // `span.row` is a stable row number; resolve it to this snapshot's buffer
    // index. A match whose row has since been evicted has nowhere to scroll to.
    let abs_row = snap.retained_index_of(span.row)?;

    // We want abs_row to be visible. Compute the scroll_offset that centres it.
    let half_height = snap.term_height / 2;
    let ideal_start = abs_row.saturating_sub(half_height);
    // The maximum valid start puts the last `term_height` rows on screen.
    let max_start = snap.total_rows.saturating_sub(snap.term_height);
    let clamped_start = ideal_start.min(max_start);
    let new_scroll_offset = max_start
        .saturating_sub(clamped_start)
        .min(snap.max_scroll_offset);

    let old = view_state.scroll_offset;
    view_state.scroll_offset = new_scroll_offset;
    if new_scroll_offset == old {
        None
    } else {
        Some(new_scroll_offset)
    }
}

/// Scroll to the current search match and, if the scroll offset changed,
/// send the new offset to the PTY thread.
///
/// This is a convenience wrapper around [`scroll_to_match`] that eliminates
/// the repeated `if let Some(offset) … send(ScrollView)` pattern at every
/// call-site.
pub fn scroll_to_match_and_send(
    view_state: &mut ViewState,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
) {
    if let Some(offset) = scroll_to_match(view_state, snap)
        && let Err(e) = input_tx.send(crate::gui::terminal::input::scroll_event(
            snap,
            &view_state.folded_blocks,
            offset,
        ))
    {
        error!("Failed to send scroll offset to PTY: {e}");
    }
}

// ---------------------------------------------------------------------------
//  Command-boundary jump
// ---------------------------------------------------------------------------

/// Jump to the previous command boundary (OSC 133 prompt start).
///
/// Searches `snap.prompt_rows` for the highest prompt row that is above the
/// current visible window top, then scrolls to place that row near the top
/// of the viewport.
///
/// Returns `Some(new_scroll_offset)` if the scroll offset changed, `None`
/// otherwise.
pub fn jump_to_prev_command(view_state: &mut ViewState, snap: &TerminalSnapshot) -> Option<usize> {
    if snap.prompt_rows.is_empty() || snap.total_rows <= snap.term_height {
        return None;
    }

    let max_start = snap.total_rows.saturating_sub(snap.term_height);
    // Use snap.scroll_offset (source of truth matching snap.total_rows).
    let window_start = max_start.saturating_sub(snap.scroll_offset);

    // Find the last prompt row strictly above the current window start.
    // Prompt marks are logical row numbers; resolve each to a buffer index
    // (a lingering mark whose row was evicted resolves to nothing and is
    // skipped).
    let target = snap
        .prompt_rows
        .iter()
        .rev()
        .filter_map(|&r| snap.retained_index_of(r))
        .find(|&r| r < window_start)?;

    let new_start = target.min(max_start);
    let new_scroll_offset = max_start
        .saturating_sub(new_start)
        .min(snap.max_scroll_offset);

    let old = snap.scroll_offset;
    view_state.scroll_offset = new_scroll_offset;
    if new_scroll_offset == old {
        None
    } else {
        Some(new_scroll_offset)
    }
}

/// Jump to the next command boundary (OSC 133 prompt start).
///
/// Searches `snap.prompt_rows` for the lowest prompt row that is below the
/// current visible window top, then scrolls to place that row near the top
/// of the viewport.
///
/// Returns `Some(new_scroll_offset)` if the scroll offset changed, `None`
/// otherwise.
pub fn jump_to_next_command(view_state: &mut ViewState, snap: &TerminalSnapshot) -> Option<usize> {
    if snap.prompt_rows.is_empty() || snap.total_rows <= snap.term_height {
        return None;
    }

    let max_start = snap.total_rows.saturating_sub(snap.term_height);
    let window_start = max_start.saturating_sub(snap.scroll_offset);

    // Find the first prompt row strictly after the current window start.
    // See `jump_to_prev_command` for the number -> index resolution.
    let target = snap
        .prompt_rows
        .iter()
        .filter_map(|&r| snap.retained_index_of(r))
        .find(|&r| r > window_start)?;

    let new_start = target.min(max_start);
    let new_scroll_offset = max_start
        .saturating_sub(new_start)
        .min(snap.max_scroll_offset);

    let old = snap.scroll_offset;
    view_state.scroll_offset = new_scroll_offset;
    if new_scroll_offset == old {
        None
    } else {
        Some(new_scroll_offset)
    }
}

// ---------------------------------------------------------------------------
//  Overlay UI
// ---------------------------------------------------------------------------

/// How long after an edit the bar goes on saying what it said before it, in
/// seconds of frame time.
///
/// Long enough for a frame and a trip to the search thread and back, so that an
/// ordinary search changes the bar once; short enough that what is still shown
/// is not taken for the answer.
const EDIT_HOLD_SECONDS: f64 = 0.2;

/// What the counter says while a search is awaited.
const SEARCHING: &str = "Searching\u{2026}";

/// What the bar adds when the search did not read every row, so that "No
/// matches" is not taken to cover the older ones.
const OLDER_ROWS_NOT_SEARCHED: &str = "Older rows not searched";

/// What the bar says at frame time `now`, and how long until it says something
/// else with no further input.
///
/// While the query awaits its answer the bar goes on saying what it said, for
/// [`EDIT_HOLD_SECONDS`] from the first edit not answered. Later edits do not
/// extend that, or steady typing over a slow search would hold an old answer
/// for good.
fn bar_report(search: &mut SearchState, now: f64) -> (BarReport, Option<std::time::Duration>) {
    if !search.awaits_answer() {
        let nothing = !search.query.is_empty()
            && (search.found_nothing() || matches!(search.status, SearchStatus::Rejected(_)));
        search.bar.unanswered_since = None;
        let counter = match_counter(search);
        search.bar.shown = BarReport {
            searched: if counter.is_empty() {
                SearchedRows::All
            } else {
                search.searched_rows
            },
            counter,
            tint: if nothing {
                BarTint::NoMatch
            } else {
                BarTint::Plain
            },
        };
        return (search.bar.shown.clone(), None);
    }
    let since = *search.bar.unanswered_since.get_or_insert(now);
    let left = since + EDIT_HOLD_SECONDS - now;
    if left > 0.0 {
        let left = std::time::Duration::try_from_secs_f64(left).ok();
        return (search.bar.shown.clone(), left);
    }
    search.bar.shown = BarReport {
        counter: SEARCHING.to_owned(),
        searched: SearchedRows::All,
        tint: BarTint::Plain,
    };
    (search.bar.shown.clone(), None)
}

/// The text of the search bar's match counter.
///
/// "No matches" is said only of a search that finished. A query that was
/// rejected or has not been tried yet leaves the counter empty. A `+` after the
/// total means there are more matches than the search keeps.
fn match_counter(search: &SearchState) -> String {
    if search.status == SearchStatus::Unavailable {
        "Search unavailable".to_owned()
    } else if search.query.is_empty() {
        String::new()
    } else if matches!(search.status, SearchStatus::Searching { .. }) {
        SEARCHING.to_owned()
    } else if !search.matches.is_empty() {
        let more = match search.match_total {
            MatchTotal::Exact => "",
            MatchTotal::Capped => "+",
        };
        format!(
            "{}/{}{more}",
            search.current_match + 1,
            search.matches.len()
        )
    } else if search.found_nothing() {
        "No matches".to_owned()
    } else {
        String::new()
    }
}

/// A button showing `icon`, which a tooltip and assistive technology call
/// `name`.
fn icon_button(ui: &mut Ui, icon: ChromeIcon, name: &str) -> egui::Response {
    let response = ui.button(icon.rich_text());
    let enabled = ui.is_enabled();
    // Over the name egui gave it, which is the icon's character.
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    response.on_hover_text(name)
}

/// Row 1 of the search bar: the text-input field, match counter, and the
/// Prev/Next/Close buttons. Extracted from [`show_search_bar`] to keep that
/// function under clippy's `too_many_lines` threshold; not meaningfully
/// reusable or testable on its own (it needs a live `Ui`), so this is a
/// pure decomposition, not a new concept.
///
/// Returns the action triggered this frame (if any), the paint-safety
/// classification of the tooltip-bearing controls (Prev, Next, or Close) and
/// [`SearchBarFrame::changes_in`].
fn show_search_bar_row_1(
    ui: &mut Ui,
    view_state: &mut ViewState,
    input: ListInput,
) -> (
    SearchBarAction,
    SearchOverlaySafety,
    Option<std::time::Duration>,
) {
    let mut bar_changes_in = None;
    let mut action = SearchBarAction::None;
    let mut safety = SearchOverlaySafety::Bounded;

    ui.horizontal(|ui| {
        // When the query found nothing or was rejected, tint the text-edit
        // background red so that state is visible even without reading the
        // labels.
        let now = ui.input(|i| i.time);
        let (before_edit, _) = bar_report(&mut view_state.search_state, now);
        // Tint from the palette error color so the no-match
        // state follows the theme (no hard-coded red).
        let error_color = ui.visuals().error_fg_color;
        let no_match_bg =
            Color32::from_rgba_unmultiplied(error_color.r(), error_color.g(), error_color.b(), 48);
        // Its own identity, known before the field is added. `ui` is the
        // bar's own, so no two panes share it.
        let id = ui.make_persistent_id("search_query");
        focus_before_field(ui, id, input);
        let mut text_edit = egui::TextEdit::singleline(&mut view_state.search_state.query)
            .id(id)
            .hint_text("Search…")
            .desired_width(180.0)
            .char_limit(QUERY_CHAR_LIMIT)
            .lock_focus(true);
        if before_edit.tint == BarTint::NoMatch {
            text_edit = text_edit.background_color(no_match_bg);
        }

        // Text input.
        let response = ui.add(text_edit);

        // Handle Enter / Shift+Enter inside the text field.
        if input == ListInput::Takes
            && response.lost_focus()
            && ui.input(|i| i.key_pressed(Key::Enter))
        {
            if ui.input(|i| i.modifiers.shift) {
                action = SearchBarAction::Prev;
            } else {
                action = SearchBarAction::Next;
            }
        }

        // Handle Escape inside the text field.
        if input == ListInput::Takes
            && response.lost_focus()
            && ui.input(|i| i.key_pressed(Key::Escape))
        {
            action = SearchBarAction::Close;
        }

        // A bar with the keyboard takes the focus, so the user can type at
        // once. One without it gives up what a click on the field just asked
        // for, or typed text would reach it.
        match input {
            ListInput::Takes if !response.has_focus() => response.request_focus(),
            ListInput::Leaves if response.has_focus() => response.surrender_focus(),
            ListInput::Takes | ListInput::Leaves => {}
        }

        // Match counter. Asked again, as the field may just have been edited.
        let (report, changes_in) = bar_report(&mut view_state.search_state, now);
        bar_changes_in = changes_in;
        ui.label(report.counter);

        let prev_response = icon_button(ui, ChromeIcon::ChevronLeft, "Previous match");
        if prev_response.clicked() {
            action = SearchBarAction::Prev;
        }
        let next_response = icon_button(ui, ChromeIcon::ChevronRight, "Next match");
        if next_response.clicked() {
            action = SearchBarAction::Next;
        }
        let shape = ChromeShape::of(chrome_theme(ui.ctx()).profile);
        let close_response = card_close_button(ui, shape, "Close search").on_hover_text("Close");
        if close_response.clicked() {
            action = SearchBarAction::Close;
        }
        if prev_response.hovered() || next_response.hovered() || close_response.hovered() {
            safety = SearchOverlaySafety::TooltipMayEscape;
        }
    });

    (action, safety, bar_changes_in)
}

/// Row 2 of the search bar: the Regex/match-case toggles and the error
/// label. Extracted from [`show_search_bar`] for the same reason as
/// [`show_search_bar_row_1`].
///
/// Returns the paint-safety classification of the match-case checkbox (the
/// only tooltip-bearing control in this row). `Regex` has no
/// tooltip and deliberately does not contribute.
fn show_search_bar_row_2(ui: &mut Ui, view_state: &mut ViewState) -> SearchOverlaySafety {
    let mut safety = SearchOverlaySafety::Bounded;

    ui.horizontal(|ui| {
        ui.checkbox(&mut view_state.search_state.regex_mode, "Regex")
            .clickable();
        let case_response = ui
            .checkbox(&mut view_state.search_state.case_sensitive, "Aa")
            .clickable()
            .on_hover_text("Match case");
        if case_response.hovered() {
            safety = SearchOverlaySafety::TooltipMayEscape;
        }
        if let Some(error) = view_state.search_state.query_error() {
            let error_color = ui.visuals().error_fg_color;
            ui.colored_label(error_color, error.to_string());
        }
        // Below the counter and not after it, which would make the bar wider
        // than a narrow pane.
        match view_state.search_state.bar.shown.searched {
            SearchedRows::All => {}
            SearchedRows::NewestOnly => {
                ui.label(OLDER_ROWS_NOT_SEARCHED);
            }
        }
    });

    safety
}

/// Show the search overlay bar and return what it drew this frame.
///
/// The overlay is rendered as a floating `egui::Area` at the top-right
/// corner of `terminal_rect`.  It handles its own keyboard input (Enter,
/// Shift+Enter, Escape) so the caller does not need to intercept those keys
/// separately. `input` says whether this bar has the keyboard: with
/// `ListInput::Leaves` it is drawn and answers the pointer only.
///
/// The function also updates `view_state.search_state.query` in response to
/// text-field input, but does NOT run the actual search — that is handled by
/// the caller so it can be deferred or run on a changed-query signal.
///
/// Returns a [`SearchBarFrame`] carrying the triggered
/// [`SearchBarAction`], the bar's actual paint bounds, and whether those
/// bounds are safe to treat as complete this frame -- see
/// [`SearchOverlaySafety`].
pub fn show_search_bar(
    ui: &mut Ui,
    view_state: &mut ViewState,
    terminal_rect: Rect,
    pane_id: PaneId,
    input: ListInput,
) -> SearchBarFrame {
    // Anchor the search bar to the top-right corner of the pane's terminal area.
    // Use pivot(RIGHT_TOP) so that fixed_pos refers to the Area's right-top corner,
    // not its top-left.  Do NOT use .anchor() — it overrides fixed_pos and positions
    // relative to the full window rect, ignoring pane boundaries.
    let anchor_pos = Pos2::new(terminal_rect.right() - 4.0, terminal_rect.top() + 4.0);

    let mut action = SearchBarAction::None;
    // OR-accumulated across every tooltip-bearing control:
    // Prev, Next, Close, and the "Aa" match-case checkbox. `Regex` has no
    // tooltip and deliberately does not contribute.
    let mut safety = SearchOverlaySafety::Bounded;
    let mut changes_in = None;

    // Constructed once so the shadow margin used below to compute
    // `paint_rect` is the exact same `Shadow` value the frame paints with,
    // not a second, possibly-drifted copy (`Frame` is `Copy`, so capturing
    // it here and reusing it inside the closure costs nothing).
    let popup_frame = Frame::popup(ui.style());

    let area_response = Area::new(PaneSurface::SearchBar.area_id(pane_id))
        .order(Order::Foreground)
        .pivot(Align2::RIGHT_TOP)
        .fixed_pos(anchor_pos)
        .interactable(true)
        .show(ui.ctx(), |ui| {
            popup_frame
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.set_min_width(260.0);
                    let (row_1_action, row_1_safety, row_1_changes_in) =
                        show_search_bar_row_1(ui, view_state, input);
                    changes_in = row_1_changes_in;
                    action = row_1_action;
                    safety = safety.combine(row_1_safety);
                    safety = safety.combine(show_search_bar_row_2(ui, view_state));
                })
                .response
                .rect
        });

    // Also allow Escape at the window level (in case the text field doesn't have focus).
    if input == ListInput::Takes
        && action == SearchBarAction::None
        && ui.input(|i| i.key_pressed(Key::Escape))
    {
        action = SearchBarAction::Close;
    }

    // Where the frame was drawn, not the area's own rect. An area with a
    // right-hand pivot places its content using the size it had last frame,
    // but reports a rect built from this frame's size.
    let drawn = area_response.inner;
    let paint_rect = expand_by_shadow_margin(drawn, popup_frame.shadow);

    // The two differ when the size changed, which normally leaves the bar out
    // of place until another frame, and egui does not ask for one.
    if is_out_of_place(
        drawn,
        area_response.response.rect,
        ui.ctx().pixels_per_point(),
    ) {
        changes_in = Some(std::time::Duration::ZERO);
    }

    SearchBarFrame {
        action,
        paint_rect,
        safety,
        changes_in,
    }
}

// ---------------------------------------------------------------------------
//  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::chrome_style::apply_chrome;
    use crate::gui::search_engine::{
        CaseMatching, CompiledQuery, MATCH_CAP, MatchSpan, QueryError, QuerySyntax, ScanOutcome,
        SearchQuery, SearchResults, SearchText, Uninterrupted,
    };
    use crate::gui::test_support::{accessible_rect, natural_widths};
    use freminal_common::gui_theme::StyleProfile;
    use freminal_common::themes::CATPPUCCIN_MOCHA;
    use std::sync::Arc;
    use std::time::Duration;

    use proptest::prelude::*;
    use proptest::test_runner::{RngAlgorithm, TestRng, TestRunner};

    use crate::gui::search_worker::carry_span;

    use crate::gui::search_worker::WorkerSlot;
    use freminal_common::buffer_states::cluster_table::{
        ClusterLookup, ClusterTable, ClusterTableView,
    };
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::buffer_states::tchar::TChar;
    use freminal_terminal_emulator::{
        ReflowGeneration, ReflowRemap,
        io::SearchCorpus,
        snapshot::{BufferExtent, OutputGeneration},
    };

    fn literal(text: &str) -> SearchQuery {
        SearchQuery {
            text: text.to_owned(),
            syntax: QuerySyntax::Literal,
            case: CaseMatching::Insensitive,
        }
    }

    fn exact(text: &str) -> SearchQuery {
        SearchQuery {
            case: CaseMatching::Sensitive,
            ..literal(text)
        }
    }

    fn pattern(text: &str) -> SearchQuery {
        SearchQuery {
            syntax: QuerySyntax::Regex,
            ..literal(text)
        }
    }

    fn exact_pattern(text: &str) -> SearchQuery {
        SearchQuery {
            case: CaseMatching::Sensitive,
            ..pattern(text)
        }
    }

    /// Extract, compile and scan in one step, as the first search of a corpus
    /// does.
    fn run_search(
        query: &SearchQuery,
        chars: &[TChar],
        widths: &[u8],
        clusters: &impl ClusterLookup,
        first_row: RowNumber,
    ) -> (Vec<MatchSpan>, Option<QueryError>) {
        let text = SearchText::extract(chars, widths, clusters, first_row);
        match CompiledQuery::new(query.clone()) {
            Ok(compiled) => match text.scan(&compiled, &mut Uninterrupted) {
                ScanOutcome::Finished(results) => (results.matches, None),
                ScanOutcome::Abandoned => panic!("nothing abandons the scan"),
            },
            Err(error) => (Vec::new(), Some(error)),
        }
    }

    /// The extent of a one-row buffer.
    const ONE_ROW: BufferExtent = BufferExtent {
        row_base: RowNumber::ZERO,
        total_rows: 1,
    };

    /// Hand `search` a corpus of one row reading `row`, and wait for it to be
    /// searched.
    fn search_row(search: &mut SearchState, row: &str) {
        let chars = make_chars(&[row]);
        let corpus = SearchCorpus {
            extent: ONE_ROW,
            output_generation: OutputGeneration::ZERO,
            cut_cost: Duration::ZERO,
            reflow: ReflowGeneration::ZERO,
            widths: natural_widths(&chars),
            chars,
            clusters: ClusterTableView::default(),
        };
        let _ = search.step_corpus(
            Some(corpus),
            ONE_ROW,
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            0.0,
        );
        search.settle(ReflowGeneration::ZERO);
    }

    /// Build a `Vec<TChar>` from a slice of row strings.
    fn make_chars(rows: &[&str]) -> Vec<TChar> {
        let mut chars = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            for c in row.chars() {
                chars.push(TChar::from(c));
            }
            if i + 1 < rows.len() {
                chars.push(TChar::NewLine);
            }
        }
        chars
    }

    // ── The binary search against a walk of every match ───────────────────

    /// The columns of the random matches' grid.
    const COLUMNS: usize = 80;

    /// The first row number of the alternate screen.
    const ALTERNATE_FIRST: u64 = 1 << 63;

    /// A runner that generates the same cases on every run.
    fn reproducible(cases: u32) -> TestRunner {
        TestRunner::new_with_rng(
            ProptestConfig::with_cases(cases),
            TestRng::deterministic_rng(RngAlgorithm::ChaCha),
        )
    }

    /// Matches in document order, several often sharing a row, some ending in
    /// the last column; `gaps` are the rows between one match and the next.
    fn spans_from(first: u64, matches: &[(usize, usize, usize)]) -> Vec<MatchSpan> {
        let mut row = RowNumber::new(first);
        let mut col = 0;
        matches
            .iter()
            .map(|&(gap, skip, len)| {
                if gap > 0 || col + skip >= COLUMNS {
                    row = row.saturating_add(gap.max(1));
                    col = 0;
                }
                let col_start = col + skip;
                let col_end = (col_start + len).min(COLUMNS - 1);
                col = col_end + 1;
                MatchSpan {
                    row,
                    col_start,
                    col_end,
                }
            })
            .collect()
    }

    fn matches_strategy() -> impl Strategy<Value = Vec<(usize, usize, usize)>> {
        prop::collection::vec(
            (
                prop_oneof![3 => Just(0_usize), 2 => Just(1), 1 => 2..6_usize],
                prop_oneof![4 => 0..12_usize, 1 => Just(COLUMNS - 1)],
                0..10_usize,
            ),
            0..60,
        )
    }

    #[test]
    fn highlights_by_binary_search_are_the_highlights_of_a_full_walk() {
        let alternate = ALTERNATE_FIRST;
        assert_eq!(RowNumber::new(alternate), RowNumber::ALTERNATE_BASE);
        let bases = [0, 1_000, alternate];
        let strategy = (
            0..bases.len(),
            matches_strategy(),
            // Matches of the other screen after primary ones.
            prop::option::weighted(0.2, matches_strategy()),
            0..bases.len(),
            0..80_usize,
            0..14_usize,
            0..64_usize,
        );
        // Windows seen: with no matches, with none visible among some, with
        // the current match visible and not, and cut off at each end.
        let seen = std::cell::RefCell::new([0_usize; 6]);
        reproducible(20_000)
            .run(
                &strategy,
                |(base, matches, others, window_base, offset, term_height, current)| {
                    let mut spans = spans_from(bases[base], &matches);
                    if base < 2
                        && let Some(others) = others
                    {
                        spans.extend(spans_from(alternate, &others));
                    }
                    let state = SearchState {
                        matches: spans,
                        current_match: current,
                        ..SearchState::default()
                    };
                    // From before the first match to past the last, mostly on
                    // the screen the matches are on.
                    let window_base = if window_base == 0 {
                        bases[window_base]
                    } else {
                        bases[base]
                    };
                    let start = RowNumber::new(window_base).saturating_add(offset);
                    let start = start.checked_offset(-10).unwrap_or(start);

                    let walked = matches_to_highlights_by_walking(&state, start, term_height);
                    prop_assert_eq!(&matches_to_highlights(&state, start, term_height), &walked);

                    let mut seen = seen.borrow_mut();
                    let shown_current = walked.iter().any(|h| h.is_current);
                    let rows: Vec<_> = state.matches.iter().map(|m| m.row).collect();
                    seen[0] += usize::from(rows.is_empty());
                    seen[1] += usize::from(!rows.is_empty() && walked.is_empty());
                    seen[2] += usize::from(shown_current);
                    seen[3] += usize::from(!walked.is_empty() && !shown_current);
                    seen[4] += usize::from(!walked.is_empty() && rows[0] < start);
                    seen[5] += usize::from(
                        !walked.is_empty()
                            && rows
                                .last()
                                .is_some_and(|&row| row >= start.saturating_add(term_height)),
                    );
                    Ok(())
                },
            )
            .unwrap_or_else(|e| panic!("{e}"));
        let seen = seen.into_inner();
        assert!(seen.iter().all(|&count| count > 100), "{seen:?}");
    }

    /// What the binary search relies on: whatever splices do to matches, those
    /// that survive stay in order. Any splice at all, merged or not, on either
    /// screen, including ones no store could produce.
    #[test]
    fn splices_keep_matches_in_document_order() {
        let alternate = ALTERNATE_FIRST;
        // Against zero and the boundary between the screens, where a move can
        // leave a namespace.
        let bases = [0, 1_000, alternate - 30, alternate];
        let splice = (0..bases.len(), 0..60_u64, 0..8_usize, 0..8_usize, 0..90_u64);
        let strategy = (
            0..bases.len(),
            matches_strategy(),
            prop::option::weighted(0.3, matches_strategy()),
            prop::collection::vec(splice, 1..12),
        );
        reproducible(5_000)
            .run(&strategy, |(base, matches, others, splices)| {
                let mut spans = spans_from(bases[base], &matches);
                if base < 2
                    && let Some(others) = others
                {
                    spans.extend(spans_from(alternate, &others));
                }
                let stages: Vec<_> = splices
                    .iter()
                    .map(|&(base, at, removed, inserted, old_end)| {
                        ReflowRemap::splice(
                            RowNumber::new(bases[base] + at),
                            removed,
                            inserted,
                            RowNumber::new(bases[base] + old_end),
                        )
                    })
                    .collect();
                let mut merged = ReflowRemap::default();
                for stage in &stages {
                    merged.chain(stage.clone());
                }
                for carried in [
                    spans
                        .iter()
                        .filter_map(|&span| carry_span(&stages, span))
                        .collect::<Vec<_>>(),
                    spans
                        .iter()
                        .filter_map(|&span| carry_span([&merged], span))
                        .collect(),
                ] {
                    prop_assert!(
                        carried.is_sorted_by_key(|m| (m.row, m.col_start)),
                        "{carried:?}"
                    );
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "search matches are in row order")]
    fn highlights_refuse_matches_out_of_row_order() {
        let at = |row| MatchSpan {
            row: RowNumber::new(row),
            col_start: 0,
            col_end: 0,
        };
        let state = SearchState {
            matches: vec![at(5), at(3)],
            ..SearchState::default()
        };
        let _ = matches_to_highlights(&state, RowNumber::ZERO, 10);
    }

    // ── What the bar keeps saying after an edit ──────────────────────────

    /// An open search whose answer for `query`, `rows` matches, has been
    /// shown.
    fn answered(query: &str, rows: usize) -> SearchState {
        let mut search = SearchState {
            is_open: true,
            query: query.to_owned(),
            ..SearchState::default()
        };
        answer(&mut search, rows);
        let _ = bar_report(&mut search, 0.0);
        search
    }

    fn answer(search: &mut SearchState, matches: usize) {
        let span = MatchSpan {
            row: RowNumber::ZERO,
            col_start: 0,
            col_end: 0,
        };
        search.replace_matches(vec![span; matches]);
    }

    /// Edit the query, as a key in the field does before the search thread is
    /// told.
    fn edit(search: &mut SearchState, query: &str) {
        query.clone_into(&mut search.query);
    }

    fn says(search: &mut SearchState, now: f64) -> (String, BarTint) {
        let (report, _) = bar_report(search, now);
        (report.counter, report.tint)
    }

    fn plain(counter: &str) -> (String, BarTint) {
        (counter.to_owned(), BarTint::Plain)
    }

    fn found_none() -> (String, BarTint) {
        ("No matches".to_owned(), BarTint::NoMatch)
    }

    #[test]
    fn an_edit_is_held_until_the_limit_and_no_longer() {
        let mut search = answered("a", 2);
        edit(&mut search, "ab");
        let (report, changes_in) = bar_report(&mut search, 10.0);
        assert_eq!(report.counter, "1/2");
        assert_eq!(
            changes_in,
            Some(std::time::Duration::from_secs_f64(EDIT_HOLD_SECONDS))
        );
        assert_eq!(says(&mut search, 10.0 + 0.199), plain("1/2"));
        let (report, changes_in) = bar_report(&mut search, 10.0 + 0.201);
        assert_eq!(report.counter, SEARCHING);
        assert_eq!(changes_in, None);
    }

    #[test]
    fn keys_typed_during_the_hold_do_not_extend_it() {
        let mut search = answered("a", 2);
        edit(&mut search, "ab");
        assert_eq!(says(&mut search, 10.0), plain("1/2"));
        edit(&mut search, "abc");
        assert_eq!(says(&mut search, 10.15), plain("1/2"));
        edit(&mut search, "abcd");
        assert_eq!(says(&mut search, 10.21), plain(SEARCHING));
    }

    #[test]
    fn a_held_no_matches_does_not_return_once_searching_was_said() {
        let mut search = answered("zz", 0);
        assert_eq!(search.bar.shown.counter, "No matches");
        edit(&mut search, "zzz");
        assert_eq!(says(&mut search, 10.0), found_none(), "held");
        assert_eq!(says(&mut search, 10.3), plain(SEARCHING));
        edit(&mut search, "zzzz");
        assert_eq!(says(&mut search, 10.31), plain(SEARCHING));
    }

    #[test]
    fn a_held_count_gives_way_to_the_new_answer_at_once() {
        let mut search = answered("a", 2);
        edit(&mut search, "ab");
        assert_eq!(says(&mut search, 10.0), plain("1/2"));
        answer(&mut search, 0);
        assert_eq!(says(&mut search, 10.01), found_none());
        // The next edit starts a hold of its own.
        edit(&mut search, "a");
        assert_eq!(says(&mut search, 11.0), found_none());
    }

    #[test]
    fn a_cleared_query_leaves_nothing_to_hold() {
        let mut search = answered("zz", 0);
        edit(&mut search, "");
        assert_eq!(says(&mut search, 10.0), plain(""));
        edit(&mut search, "y");
        assert_eq!(says(&mut search, 10.01), plain(""));
    }

    #[test]
    fn a_broken_pattern_typed_after_a_good_query_never_says_no_matches() {
        let mut search = answered("a", 2);
        search.regex_mode = true;
        answer(&mut search, 2);
        let _ = bar_report(&mut search, 9.0);
        edit(&mut search, "a(");
        for now in [10.0, 10.1, 10.3] {
            assert_ne!(says(&mut search, now).0, "No matches", "at {now}");
        }
        search.reject_query(QueryError::PatternTooLarge);
        assert_eq!(says(&mut search, 10.4), (String::new(), BarTint::NoMatch));
    }

    #[test]
    fn an_unavailable_search_is_said_at_once() {
        let mut search = answered("a", 2);
        edit(&mut search, "ab");
        search.status = SearchStatus::Unavailable;
        assert_eq!(says(&mut search, 10.0), plain("Search unavailable"));
    }

    #[test]
    fn the_bar_asks_for_a_frame_when_the_hold_ends() {
        let mut bar = Bar::new(roomy_pane(), 1.0);
        bar.settle();
        edit(&mut bar.view_state.search_state, "ab");
        bar.time = 10.0;
        assert_eq!(
            bar.draw().frame.changes_in,
            Some(std::time::Duration::from_secs_f64(EDIT_HOLD_SECONDS))
        );
    }

    // ── Where the bar paints, and when it asks to be drawn again ─────────

    const WINDOW: egui::Vec2 = egui::vec2(1200.0, 600.0);

    /// A pane with free window space on every side, so that the window clips
    /// nothing the bar paints.
    fn roomy_pane() -> Rect {
        Rect::from_min_max(Pos2::new(100.0, 100.0), Pos2::new(900.0, 500.0))
    }

    /// A search bar drawn frame after frame, its query answered with two
    /// matches.
    struct Bar {
        ctx: egui::Context,
        view_state: ViewState,
        pane: Rect,
        pixels_per_point: f32,
        time: f64,
    }

    /// One frame of the bar: what it reported, and what it really painted.
    struct Drawn {
        frame: SearchBarFrame,
        painted: Rect,
        texts: Vec<String>,
        /// The role, name and place of each named accessible node.
        nodes: Vec<(egui::accesskit::Role, String, Rect)>,
    }

    impl Bar {
        fn new(pane: Rect, pixels_per_point: f32) -> Self {
            let mut view_state = ViewState::new();
            view_state.search_state = answered("a", 2);
            Self {
                ctx: egui::Context::default(),
                view_state,
                pane,
                pixels_per_point,
                time: 0.0,
            }
        }

        fn draw(&mut self) -> Drawn {
            self.draw_with(Vec::new())
        }

        fn draw_with(&mut self, events: Vec<egui::Event>) -> Drawn {
            let mut input = egui::RawInput {
                events,
                time: Some(self.time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, WINDOW)),
                ..egui::RawInput::default()
            };
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(self.pixels_per_point);
            self.time += 0.1;

            let Self {
                ctx,
                view_state,
                pane,
                ..
            } = self;
            let mut frame = None;
            let mut output = ctx.run_ui(input, |ui| {
                frame = Some(show_search_bar(
                    ui,
                    view_state,
                    *pane,
                    PaneId::first(),
                    ListInput::Takes,
                ));
            });
            // Nothing is painted, so the glyph atlas uploads are thrown away.
            output.textures_delta.clear();
            let mut texts = Vec::new();
            for clipped in &output.shapes {
                collect_texts(&clipped.shape, &mut texts);
            }
            let tree = output.platform_output.accesskit_update.take();
            let nodes = tree
                .into_iter()
                .flat_map(|tree| tree.nodes)
                .filter_map(|(_, node)| {
                    let name = node.label()?.to_owned();
                    Some((node.role(), name, accessible_rect(&node)?))
                })
                .collect();
            let painted = output
                .shapes
                .iter()
                .map(|clipped| {
                    clipped
                        .shape
                        .visual_bounding_rect()
                        .intersect(clipped.clip_rect)
                })
                .filter(Rect::is_positive)
                .fold(Rect::NOTHING, Rect::union);
            Drawn {
                frame: frame.expect("the bar was drawn"),
                painted,
                texts,
                nodes,
            }
        }

        /// Draw until the bar has its size and has faded in: the last of six
        /// frames is 0.5 s after the first, and the fade takes egui's
        /// `animation_time`, 0.2 s.
        fn settle(&mut self) -> Drawn {
            for _ in 0..5 {
                self.draw();
            }
            self.draw()
        }

        /// The right-hand edge of the popup frame, found from what was
        /// painted: its shadow is the rightmost thing.
        fn frame_right(&self, drawn: &Drawn) -> f32 {
            let shadow = Frame::popup(&self.ctx.global_style()).shadow;
            drawn.painted.max.x - shadow.margin().right
        }
    }

    const PROFILES: [StyleProfile; 2] = [StyleProfile::Modern, StyleProfile::Retro];

    /// A settled bar dressed as the app dresses it.
    fn dressed_bar(profile: StyleProfile) -> Bar {
        let mut bar = Bar::new(roomy_pane(), 1.0);
        let _fonts = crate::gui::fonts::ChromeFonts::without_system_fonts(&bar.ctx, None);
        apply_chrome(&bar.ctx, &profile.defaults(), &CATPPUCCIN_MOCHA, 1.0);
        bar.ctx.enable_accesskit();
        bar.settle();
        bar
    }

    /// Where the button assistive technology calls `name` is.
    fn named(drawn: &Drawn, name: &str) -> Rect {
        let found = drawn
            .nodes
            .iter()
            .filter(|(role, named, _)| *role == egui::accesskit::Role::Button && named == name)
            .collect::<Vec<_>>();
        assert_eq!(found.len(), 1, "{name:?} in {:?}", drawn.nodes);
        found[0].2
    }

    const BUTTONS: [(&str, SearchBarAction); 3] = [
        ("Previous match", SearchBarAction::Prev),
        ("Next match", SearchBarAction::Next),
        ("Close search", SearchBarAction::Close),
    ];

    #[test]
    fn each_button_has_a_name_and_a_click_on_it_does_what_it_says() {
        for profile in PROFILES {
            for (name, action) in BUTTONS {
                let mut bar = dressed_bar(profile);
                let at = named(&bar.draw(), name).center();
                let button = |pressed| egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                let case = format!("{profile:?} {name}");
                let over = bar.draw_with(vec![egui::Event::PointerMoved(at)]);
                assert_eq!(over.frame.action, SearchBarAction::None, "{case}");
                // The tooltip may be outside the bar.
                let over = bar.draw();
                assert_eq!(
                    over.frame.safety,
                    SearchOverlaySafety::TooltipMayEscape,
                    "{case}"
                );
                let down = bar.draw_with(vec![button(true)]);
                assert_eq!(down.frame.action, SearchBarAction::None, "{case}");
                let up = bar.draw_with(vec![button(false)]);
                assert_eq!(up.frame.action, action, "{case}");
            }
        }
    }

    #[test]
    fn each_button_keeps_its_tooltip() {
        for profile in PROFILES {
            for (name, tip) in [
                ("Previous match", "Previous match"),
                ("Next match", "Next match"),
                ("Close search", "Close"),
            ] {
                let mut bar = dressed_bar(profile);
                let drawn = bar.draw();
                assert!(!drawn.texts.iter().any(|text| text == tip), "setup");
                let at = named(&drawn, name).center();
                bar.draw_with(vec![egui::Event::PointerMoved(at)]);
                for _ in 0..15 {
                    bar.draw();
                }
                let texts = bar.draw().texts;
                assert!(
                    texts.iter().any(|text| text == tip),
                    "{profile:?} {texts:?}"
                );
            }
        }
    }

    #[test]
    fn the_buttons_are_in_order_and_inside_the_bar() {
        for profile in PROFILES {
            let drawn = dressed_bar(profile).draw();
            let [prev, next, close] = BUTTONS.map(|(name, _)| named(&drawn, name));
            assert!(prev.right() < next.left() && next.right() < close.left());
            let arrows = [ChromeIcon::ChevronLeft, ChromeIcon::ChevronRight].map(ChromeIcon::glyph);
            let mut shown = drawn.texts.clone();
            shown.retain(|text| arrows.contains(text));
            assert_eq!(shown, arrows, "{profile:?}");
            assert!(drawn.frame.paint_rect.contains_rect(close), "{profile:?}");
        }
    }

    /// The buttons used to be the letters `<`, `>` and `X`.
    #[test]
    fn the_icons_take_no_more_width_than_the_letters_did() {
        for profile in PROFILES {
            let bar = dressed_bar(profile);
            let mut letters = 0.0;
            bar.ctx
                .run_ui(egui::RawInput::default(), |ui| {
                    letters = ["<", ">", "X"]
                        .map(|text| ui.button(text).rect.width())
                        .iter()
                        .sum();
                })
                .drop_without_applying_deltas();
            let drawn = dressed_bar(profile).draw();
            let icons: f32 = BUTTONS
                .iter()
                .map(|(name, _)| named(&drawn, name).width())
                .sum();
            assert!(icons <= letters, "{profile:?}: {icons} over {letters}");
        }
    }

    fn assert_covers_paint(drawn: &Drawn, what: &str) {
        assert!(drawn.painted.is_positive(), "{what}: nothing painted");
        assert!(
            drawn
                .frame
                .paint_rect
                .expand(0.05)
                .contains_rect(drawn.painted),
            "{what}: painted {:?} outside {:?}",
            drawn.painted,
            drawn.frame.paint_rect
        );
    }

    #[derive(Debug, Clone, Copy)]
    enum Width {
        Grows,
        Shrinks,
    }

    /// Changes of the counter that change the width of the bar: the matches
    /// before and after.
    const RESIZES: [(usize, usize, Width); 3] = [
        // "1/2" to "1/90000".
        (2, 90_000, Width::Grows),
        // "1/90000" to "1/2".
        (90_000, 2, Width::Shrinks),
        // "No matches" to "1/90000".
        (0, 90_000, Width::Shrinks),
    ];

    const SCALES: [f32; 2] = [1.0, 1.5];

    #[test]
    fn a_settled_bar_paints_only_inside_its_paint_rect() {
        for scale in SCALES {
            let mut bar = Bar::new(roomy_pane(), scale);
            let drawn = bar.settle();
            assert_covers_paint(&drawn, &format!("at {scale}"));
        }
    }

    #[test]
    fn a_bar_changing_width_paints_only_inside_its_paint_rect() {
        for scale in SCALES {
            for (from, to, width) in RESIZES {
                let what = format!("{from} to {to} matches at {scale}");
                let mut bar = Bar::new(roomy_pane(), scale);
                answer(&mut bar.view_state.search_state, from);
                let before = bar.settle();
                answer(&mut bar.view_state.search_state, to);
                let resizing = bar.draw();
                let after = bar.draw();

                let change = after.painted.width() - before.painted.width();
                match width {
                    Width::Grows => assert!(change > 1.0, "{what}: {change}"),
                    Width::Shrinks => assert!(change < -1.0, "{what}: {change}"),
                }
                assert_covers_paint(&resizing, &what);
                assert_covers_paint(&after, &what);
            }
        }
    }

    #[test]
    fn a_bar_changing_width_asks_for_one_frame_to_move_back_into_place() {
        for scale in SCALES {
            for (from, to, _) in RESIZES {
                let what = format!("{from} to {to} matches at {scale}");
                let mut bar = Bar::new(roomy_pane(), scale);
                answer(&mut bar.view_state.search_state, from);
                bar.settle();
                answer(&mut bar.view_state.search_state, to);
                let anchor = bar.pane.right() - 4.0;
                let pixel = 1.0 / scale;

                let resizing = bar.draw();
                assert_eq!(resizing.frame.changes_in, Some(Duration::ZERO), "{what}");
                assert!(
                    (bar.frame_right(&resizing) - anchor).abs() > pixel,
                    "{what}: the bar was not out of place"
                );

                let after = bar.draw();
                let right = bar.frame_right(&after);
                assert!(
                    (right - anchor).abs() <= pixel,
                    "{what}: {right} not at {anchor}"
                );
                assert_eq!(after.frame.changes_in, None, "{what}");
            }
        }
    }

    #[test]
    fn a_bar_is_out_of_place_only_by_more_than_a_physical_pixel() {
        let reported = Rect::from_min_size(Pos2::new(100.0, 50.0), egui::vec2(300.0, 60.0));
        for scale in [1.0, 2.0] {
            let pixel = 1.0 / scale;
            let moved =
                |by: egui::Vec2| is_out_of_place(reported.translate(by * pixel), reported, scale);
            assert!(!moved(egui::Vec2::ZERO), "identical at {scale}");
            for axis in [egui::Vec2::X, egui::Vec2::Y] {
                for direction in [1.0, -1.0] {
                    let along = axis * direction;
                    assert!(!moved(along * 0.5), "half a pixel {along:?} at {scale}");
                    assert!(moved(along * 1.5), "1.5 pixels {along:?} at {scale}");
                }
            }
            let larger = Rect::from_min_size(reported.min, egui::vec2(400.0, 90.0));
            assert!(
                !is_out_of_place(larger, reported, scale),
                "same corner, other size at {scale}"
            );
        }
    }

    #[test]
    fn a_settled_bar_asks_for_no_frame() {
        let panes = [
            roomy_pane(),
            Rect::from_min_max(Pos2::new(100.3, 100.7), Pos2::new(900.55, 500.2)),
            // Narrower than the bar, at the window's left edge.
            Rect::from_min_max(Pos2::new(0.0, 100.0), Pos2::new(150.0, 500.0)),
            Rect::from_min_max(Pos2::new(0.0, 0.3), Pos2::new(150.7, 500.0)),
        ];
        for pane in panes {
            for scale in [1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.25] {
                for matches in [0, 2, 90_000] {
                    let mut bar = Bar::new(pane, scale);
                    answer(&mut bar.view_state.search_state, matches);
                    bar.settle();
                    for index in 0..30 {
                        assert_eq!(
                            bar.draw().frame.changes_in,
                            None,
                            "{matches} matches in {pane:?} at {scale}, frame {index}"
                        );
                    }
                }
            }
        }
    }

    // ── SearchOverlaySafety::combine ─────────────────────────────────────

    /// Compact truth table for `combine`'s two-source OR-toward-unbounded
    /// rule. `Bounded`/`Bounded` and the two mixed cases are already
    /// exercised indirectly wherever `combine` is called (`show_search_bar`,
    /// `SearchDamageState::finish_overlay_frame`'s settling test); this pins
    /// all four cells explicitly, including `TooltipMayEscape`/
    /// `TooltipMayEscape`, which no caller's test sequence happens to hit
    /// (both operands unbounded at once is otherwise untested).
    #[test]
    fn combine_truth_table() {
        use SearchOverlaySafety::{Bounded, TooltipMayEscape};

        assert_eq!(Bounded.combine(Bounded), Bounded);
        assert_eq!(Bounded.combine(TooltipMayEscape), TooltipMayEscape);
        assert_eq!(TooltipMayEscape.combine(Bounded), TooltipMayEscape);
        assert_eq!(TooltipMayEscape.combine(TooltipMayEscape), TooltipMayEscape);
    }

    // ── The bar's counter and field ─────────────────────────────────────────

    fn compile_error(text: &str) -> QueryError {
        CompiledQuery::new(pattern(text)).expect_err("the pattern must be refused")
    }

    #[test]
    fn the_counter_is_blank_for_a_rejected_query_and_not_otherwise() {
        let mut search = SearchState {
            is_open: true,
            query: "(foo".to_owned(),
            regex_mode: true,
            ..SearchState::default()
        };
        assert_eq!(match_counter(&search), "", "not searched yet");
        search.reject_query(compile_error("(foo"));
        assert_eq!(match_counter(&search), "");
        search.query.push('b');
        assert_eq!(match_counter(&search), "", "edited, not tried yet");

        search.query = "foo".to_owned();
        search.replace_matches(Vec::new());
        assert_eq!(match_counter(&search), "No matches");

        let span = MatchSpan {
            row: RowNumber::ZERO,
            col_start: 0,
            col_end: 2,
        };
        search.replace_matches(vec![span, span]);
        assert_eq!(match_counter(&search), "1/2");
    }

    #[test]
    fn the_counter_marks_a_capped_total_with_a_plus() {
        let open = || SearchState {
            is_open: true,
            query: "a".to_owned(),
            ..SearchState::default()
        };
        let mut search = open();
        search_row(&mut search, &"a".repeat(MATCH_CAP));
        assert_eq!(match_counter(&search), "1/100000");

        let mut search = open();
        search_row(&mut search, &"a".repeat(MATCH_CAP + 1));
        assert_eq!(match_counter(&search), "1/100000+");

        search.close();
        assert_eq!(search.match_total, MatchTotal::Exact);
    }

    /// Every pairing of the two limits, with and without matches, as drawn.
    #[test]
    fn the_bar_says_when_older_rows_were_not_searched() {
        use MatchTotal::{Capped, Exact};
        use SearchedRows::{All, NewestOnly};
        let span = MatchSpan {
            row: RowNumber::ZERO,
            col_start: 0,
            col_end: 0,
        };
        let ctx = egui::Context::default();
        let mut view_state = ViewState::new();
        view_state.search_state.is_open = true;
        view_state.search_state.query = "a".to_owned();
        for (found, total, searched, counter) in [
            (0, Exact, All, "No matches"),
            (0, Exact, NewestOnly, "No matches"),
            (2, Exact, All, "1/2"),
            (2, Exact, NewestOnly, "1/2"),
            (2, Capped, All, "1/2+"),
            (2, Capped, NewestOnly, "1/2+"),
        ] {
            view_state.search_state.accept_results(SearchResults {
                matches: vec![span; found],
                total,
                searched,
            });
            let mut bar = Vec::new();
            // The first frame of a new area only measures it.
            for _ in 0..3 {
                bar = frame(&ctx, &mut view_state, Vec::new());
            }
            let shown = |text: &str| bar.iter().any(|painted| painted == text);
            assert!(shown(counter), "{bar:?}");
            assert_eq!(
                shown(OLDER_ROWS_NOT_SEARCHED),
                searched == NewestOnly,
                "{bar:?}"
            );
        }

        // Nothing is counted for an empty query, so there is nothing to add.
        view_state.search_state.query.clear();
        view_state.search_state.accept_results(SearchResults {
            searched: NewestOnly,
            ..SearchResults::default()
        });
        let bar = frame(&ctx, &mut view_state, Vec::new());
        assert!(!bar.iter().any(|text| text == OLDER_ROWS_NOT_SEARCHED));
    }

    /// Whatever drops the results drops what was said of them.
    #[test]
    fn a_note_on_older_rows_goes_with_its_results() {
        let drops: [fn(&mut SearchState); 3] =
            [SearchState::close, SearchState::drop_matches, |search| {
                search.replace_matches(Vec::new());
            }];
        for drop in drops {
            let mut search = SearchState {
                is_open: true,
                query: "a".to_owned(),
                ..SearchState::default()
            };
            search.accept_results(SearchResults {
                searched: SearchedRows::NewestOnly,
                ..SearchResults::default()
            });
            assert_eq!(search.searched_rows, SearchedRows::NewestOnly);
            drop(&mut search);
            assert_eq!(search.searched_rows, SearchedRows::All);
        }
    }

    /// Draw the search bar once, delivering `events` to it. Returns the texts
    /// it painted.
    fn frame(
        ctx: &egui::Context,
        view_state: &mut ViewState,
        events: Vec<egui::Event>,
    ) -> Vec<String> {
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let input = egui::RawInput {
            screen_rect: Some(rect),
            events,
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let _ = show_search_bar(ui, view_state, rect, PaneId::first(), ListInput::Takes);
        });
        // Nothing is painted, so the glyph atlas uploads are thrown away.
        output.textures_delta.clear();
        let mut texts = Vec::new();
        for clipped in output.shapes {
            collect_texts(&clipped.shape, &mut texts);
        }
        texts
    }

    fn collect_texts(shape: &egui::Shape, texts: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => texts.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_texts(shape, texts);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn pasting_an_over_long_query_truncates_it() {
        let ctx = egui::Context::default();
        let mut view_state = ViewState::new();
        view_state.search_state.is_open = true;
        // The first frames measure the new area and give the field focus.
        for _ in 0..3 {
            frame(&ctx, &mut view_state, Vec::new());
        }

        let pasted = "\u{E9}".repeat(QUERY_CHAR_LIMIT + 10);
        frame(&ctx, &mut view_state, vec![egui::Event::Paste(pasted)]);

        assert_eq!(
            view_state.search_state.query,
            "\u{E9}".repeat(QUERY_CHAR_LIMIT)
        );
    }

    // ── run_search: substring ──────────────────────────────────────────────

    #[test]
    fn search_empty_query_returns_no_matches() {
        let chars = make_chars(&["hello world"]);
        let (matches, err) = run_search(
            &literal(""),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert_eq!(matches, []);
        assert!(err.is_none());
    }

    #[test]
    fn search_single_match_on_first_row() {
        let chars = make_chars(&["hello world"]);
        let (matches, err) = run_search(
            &literal("hello"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].row, RowNumber::new(0));
        assert_eq!(matches[0].col_start, 0);
        assert_eq!(matches[0].col_end, 4); // "hello" = cols 0-4
    }

    #[test]
    fn search_match_in_middle_of_row() {
        let chars = make_chars(&["abc foo bar"]);
        let (matches, err) = run_search(
            &literal("foo"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].col_start, 4);
        assert_eq!(matches[0].col_end, 6);
    }

    #[test]
    fn search_multiple_matches_same_row() {
        let chars = make_chars(&["abcabc"]);
        let (matches, err) = run_search(
            &literal("abc"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].col_start, 0);
        assert_eq!(matches[1].col_start, 3);
    }

    #[test]
    fn search_matches_across_rows() {
        let chars = make_chars(&["foo bar", "baz foo"]);
        let (matches, err) = run_search(
            &literal("foo"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].row, RowNumber::new(0));
        assert_eq!(matches[1].row, RowNumber::new(1));
    }

    #[test]
    fn search_case_insensitive() {
        let chars = make_chars(&["Hello WORLD"]);
        let (matches, err) = run_search(
            &literal("hello"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].col_end, 4);
    }

    #[test]
    fn search_no_match_returns_empty() {
        let chars = make_chars(&["hello world"]);
        let (matches, err) = run_search(
            &literal("xyz"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert_eq!(matches, []);
    }

    #[test]
    fn search_after_wide_char_uses_display_columns() {
        // U+4E16 (世) and U+754C (界) are each 2 display columns wide.
        // "世界hi" → display columns: 世=0-1, 界=2-3, h=4, i=5
        let chars = make_chars(&["世界hi"]);
        let (matches, err) = run_search(
            &literal("hi"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].col_start, 4);
        assert_eq!(matches[0].col_end, 5);
    }

    // ── run_search: regex ──────────────────────────────────────────────────

    #[test]
    fn search_regex_basic_match() {
        let chars = make_chars(&["foo123bar"]);
        let (matches, err) = run_search(
            &pattern(r"\d+"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].col_start, 3);
        assert_eq!(matches[0].col_end, 5); // "123" = cols 3-5
    }

    #[test]
    fn search_invalid_regex_returns_error() {
        let chars = make_chars(&["hello"]);
        let (matches, err) = run_search(
            &pattern(r"[invalid"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert_eq!(matches, []);
        assert!(err.is_some());
    }

    #[test]
    fn search_regex_no_match_returns_empty() {
        let chars = make_chars(&["hello"]);
        let (matches, err) = run_search(
            &pattern(r"\d+"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert_eq!(matches, []);
    }

    // ── run_search: case sensitivity ───────────────────────────────────────

    #[test]
    fn search_case_sensitive_substring_rejects_different_case() {
        let chars = make_chars(&["Hello WORLD"]);
        let (matches, err) = run_search(
            &exact("hello"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert!(
            matches.is_empty(),
            "case-sensitive search for 'hello' must not match 'Hello'"
        );
    }

    #[test]
    fn search_case_sensitive_substring_matches_exact_case() {
        let chars = make_chars(&["Hello hello HELLO"]);
        let (matches, err) = run_search(
            &exact("hello"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert_eq!(matches.len(), 1, "exactly one case-sensitive match");
        assert_eq!(matches[0].col_start, 6);
    }

    #[test]
    fn search_case_insensitive_regex_matches_mixed_case() {
        let chars = make_chars(&["FOO bar Baz"]);
        let (matches, err) = run_search(
            &pattern("foo"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].col_start, 0);
    }

    #[test]
    fn search_case_sensitive_regex_rejects_different_case() {
        let chars = make_chars(&["FOO bar"]);
        let (matches, err) = run_search(
            &exact_pattern("foo"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert!(
            matches.is_empty(),
            "case-sensitive regex must not match uppercase"
        );
    }

    // ── SearchState navigation ─────────────────────────────────────────────

    #[test]
    fn next_match_wraps_around() {
        let mut state = SearchState {
            matches: vec![
                MatchSpan {
                    row: RowNumber::new(0),
                    col_start: 0,
                    col_end: 2,
                },
                MatchSpan {
                    row: RowNumber::new(1),
                    col_start: 0,
                    col_end: 2,
                },
            ],
            current_match: 1,
            ..SearchState::default()
        };
        state.next_match();
        assert_eq!(state.current_match, 0, "should wrap to 0");
    }

    #[test]
    fn prev_match_wraps_around() {
        let mut state = SearchState {
            matches: vec![
                MatchSpan {
                    row: RowNumber::new(0),
                    col_start: 0,
                    col_end: 2,
                },
                MatchSpan {
                    row: RowNumber::new(1),
                    col_start: 0,
                    col_end: 2,
                },
            ],
            ..SearchState::default()
        };
        state.prev_match();
        assert_eq!(state.current_match, 1, "should wrap to last");
    }

    #[test]
    fn next_match_no_op_when_empty() {
        let mut state = SearchState::default();
        state.next_match();
        assert_eq!(state.current_match, 0);
    }

    #[test]
    fn prev_match_no_op_when_empty() {
        let mut state = SearchState::default();
        state.prev_match();
        assert_eq!(state.current_match, 0);
    }

    #[test]
    fn needs_refresh_true_when_query_changed() {
        let state = SearchState {
            query: "foo".to_string(),
            last_known_extent: Some(ONE_ROW),
            ..SearchState::default()
        };
        assert!(state.needs_refresh());
    }

    #[test]
    fn needs_refresh_false_after_mark_fresh() {
        let mut state = SearchState {
            query: "foo".to_string(),
            last_known_extent: Some(ONE_ROW),
            ..SearchState::default()
        };
        state.mark_fresh();
        assert!(!state.needs_refresh());
    }

    #[test]
    fn needs_refresh_true_when_no_cached_buffer() {
        let state = SearchState {
            query: "foo".to_string(),
            last_searched_query: "foo".to_string(),
            ..SearchState::default()
        };
        // No corpus yet → always needs refresh.
        assert!(state.needs_refresh());
    }

    #[test]
    fn close_resets_state() {
        let mut state = SearchState {
            is_open: true,
            query: "foo".to_string(),
            matches: vec![MatchSpan {
                row: RowNumber::new(0),
                col_start: 0,
                col_end: 2,
            }],
            current_match: 0,
            regex_mode: true,
            case_sensitive: false,
            last_searched_query: "foo".to_string(),
            last_searched_regex: true,
            last_searched_case_sensitive: false,
            last_known_extent: Some(BufferExtent {
                row_base: RowNumber::new(3),
                total_rows: 10,
            }),
            buffer_request_state: crate::gui::view_state::BufferRequestState::Idle,
            searched_extent: Some(BufferExtent {
                row_base: RowNumber::new(3),
                total_rows: 10,
            }),
            last_corpus_request_at: Some(1.5),
            ..SearchState::default()
        };
        state.close();
        assert!(!state.is_open);
        assert_eq!(state.matches, []);
        assert_eq!(state.current_match, 0);
        assert_eq!(state.last_searched_query, "");
        assert!(!state.last_searched_regex);
        assert!(!state.last_searched_case_sensitive);
        assert!(matches!(state.worker, WorkerSlot::NotStarted));
        assert_eq!(state.last_known_extent, None);
        assert_eq!(state.searched_extent, None);
        // Kept: it is what spaces the next open's request from this one.
        assert_eq!(state.last_corpus_request_at, Some(1.5));
        assert_eq!(
            state.buffer_request_state,
            crate::gui::view_state::BufferRequestState::Idle
        );
    }

    // ── matches_to_highlights ──────────────────────────────────────────────

    #[test]
    fn highlights_marks_current_match() {
        let state = SearchState {
            matches: vec![
                MatchSpan {
                    row: RowNumber::new(0),
                    col_start: 0,
                    col_end: 2,
                },
                MatchSpan {
                    row: RowNumber::new(1),
                    col_start: 0,
                    col_end: 2,
                },
            ],
            current_match: 1,
            ..SearchState::default()
        };
        // Both matches are within the visible window [0, 10).
        let highlights = matches_to_highlights(&state, RowNumber::new(0), 10);
        assert_eq!(highlights.len(), 2);
        assert!(!highlights[0].is_current);
        assert!(highlights[1].is_current);
    }

    #[test]
    fn highlights_filters_to_visible_window() {
        let state = SearchState {
            matches: vec![
                MatchSpan {
                    row: RowNumber::new(5),
                    col_start: 0,
                    col_end: 2,
                },
                MatchSpan {
                    row: RowNumber::new(15),
                    col_start: 0,
                    col_end: 3,
                },
                MatchSpan {
                    row: RowNumber::new(25),
                    col_start: 1,
                    col_end: 4,
                },
            ],
            current_match: 1,
            ..SearchState::default()
        };
        // Visible window: rows [10, 20). Only match at row 15 is visible.
        let highlights = matches_to_highlights(&state, RowNumber::new(10), 10);
        assert_eq!(highlights.len(), 1);
        assert_eq!(highlights[0].row, 5); // 15 - 10 = screen row 5
        assert!(highlights[0].is_current); // match index 1 is current
    }

    #[test]
    fn highlights_converts_absolute_to_screen_relative() {
        let state = SearchState {
            matches: vec![MatchSpan {
                row: RowNumber::new(100),
                col_start: 3,
                col_end: 7,
            }],
            current_match: 0,
            ..SearchState::default()
        };
        // Visible window starts at row 90, height 24.
        let highlights = matches_to_highlights(&state, RowNumber::new(90), 24);
        assert_eq!(highlights.len(), 1);
        assert_eq!(highlights[0].row, 10); // 100 - 90 = screen row 10
        assert_eq!(highlights[0].col_start, 3);
        assert_eq!(highlights[0].col_end, 7);
    }

    // ── Logical match rows across eviction ───────────────────

    fn match_at(row: u64) -> MatchSpan {
        MatchSpan {
            row: RowNumber::new(row),
            col_start: 0,
            col_end: 2,
        }
    }

    #[test]
    fn run_search_numbers_rows_from_the_corpus_base() {
        let chars = make_chars(&["alpha", "needle", "beta", "needle"]);
        let (matches, err) = run_search(
            &literal("needle"),
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::new(40),
        );
        assert!(err.is_none());
        let rows: Vec<RowNumber> = matches.iter().map(|m| m.row).collect();
        assert_eq!(rows, vec![RowNumber::new(41), RowNumber::new(43)]);
    }

    /// Run a case-sensitive substring search over `chars` with explicit
    /// stored widths and return each match's `(col_start, col_end)`.
    fn columns_of(
        query: &str,
        chars: &[TChar],
        widths: &[u8],
        clusters: &impl ClusterLookup,
    ) -> Vec<(usize, usize)> {
        let (found, err) = run_search(&exact(query), chars, widths, clusters, RowNumber::ZERO);
        assert!(err.is_none());
        found.iter().map(|m| (m.col_start, m.col_end)).collect()
    }

    /// A match after a wide cell starts two columns in, not one.
    #[test]
    fn match_after_a_wide_cell_is_shifted_by_its_two_columns() {
        let chars = make_chars(&["中x"]);
        assert_eq!(
            columns_of("x", &chars, &[2, 1], &ClusterTable::new()),
            [(2, 2)]
        );
    }

    /// A cell carrying an attached zero-width mark occupies the one column
    /// the buffer gave it, so a match after it starts at column 1.
    #[test]
    fn match_after_a_cell_with_an_attached_mark_uses_one_column() {
        let mut table = ClusterTable::new();
        let chars = vec![
            TChar::from_cluster("e\u{301}", &mut table),
            TChar::Ascii(b'x'),
        ];
        let view: ClusterTableView = table.view();
        assert_eq!(columns_of("x", &chars, &[1, 1], &view), [(1, 1)]);
        // Matching only the base letter still highlights the whole cell.
        assert_eq!(columns_of("e", &chars, &[1, 1], &view), [(0, 0)]);
    }

    /// A cell whose bytes are not valid UTF-8 still occupies its stored
    /// columns, so a match after it is not shifted left. The damaged cell
    /// reads as U+FFFD.
    #[test]
    fn match_after_an_undecodable_cell_keeps_its_column() {
        use freminal_common::buffer_states::tchar::TCHAR_MAX_UTF8_LEN;
        let chars = vec![
            TChar::Ascii(b'a'),
            TChar::Utf8([0xFF; TCHAR_MAX_UTF8_LEN], 1),
            TChar::Ascii(b'x'),
        ];
        let none = ClusterTable::new();
        assert_eq!(columns_of("x", &chars, &[1, 1, 1], &none), [(2, 2)]);
        // A stored span of two for the damaged cell shifts it by two.
        assert_eq!(columns_of("x", &chars, &[1, 2, 1], &none), [(3, 3)]);
        // The damaged cell is searchable as the replacement character.
        assert_eq!(columns_of("\u{FFFD}", &chars, &[1, 2, 1], &none), [(1, 2)]);
    }

    /// A match that spans a wide cell counts both of its columns, whether the
    /// wide cell is the whole match, its start or its end.
    #[test]
    fn match_spanning_a_wide_cell_counts_two_columns_for_it() {
        let chars = make_chars(&["a中b"]);
        let widths = [1, 2, 1];
        let none = ClusterTable::new();
        assert_eq!(columns_of("中", &chars, &widths, &none), [(1, 2)]);
        assert_eq!(columns_of("a中", &chars, &widths, &none), [(0, 2)]);
        assert_eq!(columns_of("中b", &chars, &widths, &none), [(1, 3)]);
        assert_eq!(columns_of("a中b", &chars, &widths, &none), [(0, 3)]);
    }

    /// The stored span, not the character's own width, decides the columns:
    /// a narrow character stored as two columns pushes its successors right.
    #[test]
    fn stored_widths_override_the_characters_own_width() {
        let chars = make_chars(&["ab"]);
        assert_eq!(
            columns_of("b", &chars, &[2, 1], &ClusterTable::new()),
            [(2, 2)]
        );
    }

    /// Widths stay aligned across row separators: a wide cell on an earlier
    /// row does not shift matches on a later one.
    #[test]
    fn widths_stay_aligned_across_rows() {
        let chars = make_chars(&["中x", "yx"]);
        let widths = natural_widths(&chars);
        assert_eq!(widths, [2, 1, 0, 1, 1]);
        let (found, _) = run_search(
            &exact("x"),
            &chars,
            &widths,
            &ClusterTable::new(),
            RowNumber::ZERO,
        );
        let spans: Vec<(usize, usize, usize)> = found
            .iter()
            .map(|m| {
                (
                    m.row.rows_after(RowNumber::ZERO).unwrap(),
                    m.col_start,
                    m.col_end,
                )
            })
            .collect();
        assert_eq!(spans, [(0, 2, 2), (1, 1, 1)]);
    }

    /// Selection copy and search, end to end through a real emulator, see
    /// every code point of a cell: a mark attached to its base, an Indic vowel
    /// sign, and a ZWJ emoji (a cluster-table cell) all come back whole, and a
    /// search for the whole cell matches it at its own columns.
    #[test]
    fn selection_and_search_text_keep_every_code_point_of_a_cell() {
        use freminal_terminal_emulator::interface::TerminalEmulator;
        use freminal_terminal_emulator::io::SelectionShape;

        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}";
        let line = format!("ae\u{0301}\u{0915}\u{093F}{family}b");
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(20, 5, 8, 16);
        emu.handle_incoming_data(line.as_bytes());

        let corpus = emu.internal.handler.search_corpus(0);
        let row = corpus.extent.row_base;
        assert_eq!(
            emu.extract_selection_text(row, 0, row, 19, SelectionShape::Linear),
            line,
            "stream selection"
        );
        assert_eq!(
            emu.extract_selection_text(row, 0, row, 19, SelectionShape::Block),
            line,
            "block selection"
        );

        for needle in ["e\u{0301}", "\u{0915}\u{093F}", family] {
            let (found, err) = run_search(
                &exact(needle),
                &corpus.chars,
                &corpus.widths,
                &corpus.clusters,
                corpus.extent.row_base,
            );
            assert!(err.is_none());
            assert_eq!(found.len(), 1, "{needle:?} is found whole");
        }
        let (found, _) = run_search(
            &exact(family),
            &corpus.chars,
            &corpus.widths,
            &corpus.clusters,
            corpus.extent.row_base,
        );
        assert_eq!(
            (found[0].col_start, found[0].col_end),
            (3, 4),
            "the family emoji spans its two columns after a, e+acute, ka+i"
        );
    }

    /// A grapheme held in the cluster table is searched by its text, resolved
    /// through the corpus's table, and keeps the column its recorded width
    /// gives it. Without the table the cell is only U+FFFD.
    #[test]
    fn run_search_resolves_cluster_cells_through_the_corpus_table() {
        let mut table = ClusterTable::new();
        let text = "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}";
        let chars = vec![
            TChar::Ascii(b'a'),
            TChar::from_cluster(text, &mut table),
            TChar::Ascii(b'b'),
        ];
        let view: ClusterTableView = table.view();

        let (found, err) = run_search(
            &literal("b"),
            &chars,
            &natural_widths(&chars),
            &view,
            RowNumber::ZERO,
        );
        assert!(err.is_none());
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].col_start, found[0].col_end), (2, 2));

        let (found, _) = run_search(
            &exact(text),
            &chars,
            &natural_widths(&chars),
            &view,
            RowNumber::ZERO,
        );
        assert_eq!(found.len(), 1, "the cluster's own text is searchable");
        assert_eq!((found[0].col_start, found[0].col_end), (1, 1));

        let (found, _) = run_search(
            &exact(text),
            &chars,
            &natural_widths(&chars),
            &ClusterTableView::default(),
            RowNumber::ZERO,
        );
        assert!(found.is_empty(), "an unresolvable cluster is not its text");
    }

    /// A match is stored by stable row number, so converting it for a window
    /// that has slid (rows evicted) lands on the same text, not the same
    /// screen row.
    #[test]
    fn highlights_follow_their_text_as_the_window_slides() {
        let state = SearchState {
            matches: vec![match_at(105)],
            ..SearchState::default()
        };
        let before = matches_to_highlights(&state, RowNumber::new(100), 10);
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].row, 5);

        // Three rows evicted: the window's first row is now number 103.
        let after = matches_to_highlights(&state, RowNumber::new(103), 10);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].row, 2, "same text, three screen rows higher");
    }

    #[test]
    fn highlights_omit_a_match_whose_row_is_above_the_window() {
        let state = SearchState {
            matches: vec![match_at(105)],
            ..SearchState::default()
        };
        assert_eq!(
            matches_to_highlights(&state, RowNumber::new(106), 10).len(),
            0
        );
    }

    #[test]
    fn highlights_omit_a_match_in_the_other_screens_namespace() {
        let state = SearchState {
            matches: vec![match_at(105)],
            ..SearchState::default()
        };
        assert_eq!(
            matches_to_highlights(&state, RowNumber::ALTERNATE_BASE, 10).len(),
            0
        );
    }

    fn scroll_snapshot(row_base: u64) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.row_base = RowNumber::new(row_base);
        snap.total_rows = 100;
        snap.term_height = 10;
        snap.max_scroll_offset = 90;
        snap
    }

    #[test]
    fn scroll_to_match_resolves_the_logical_row_against_the_snapshot() {
        // Match on row number 130; with base 100 that is retained index 30.
        let mut vs = ViewState::new();
        vs.search_state.matches = vec![match_at(130)];

        let snap_a = scroll_snapshot(100);
        let offset_a = scroll_to_match(&mut vs, &snap_a);

        // The same match after 10 rows were evicted is retained index 20, so
        // the scroll offset needed to centre it differs by exactly 10.
        let snap_b = scroll_snapshot(110);
        let offset_b = scroll_to_match(&mut vs, &snap_b);
        assert_eq!(offset_a, Some(65), "index 30 centred: start 25, max 90");
        assert_eq!(offset_b, Some(75), "index 20 centred: start 15, max 90");
    }

    #[test]
    fn scroll_to_match_does_nothing_for_an_evicted_match() {
        let mut vs = ViewState::new();
        vs.search_state.matches = vec![match_at(95)];
        vs.scroll_offset = 7;
        let snap = scroll_snapshot(100);
        assert_eq!(scroll_to_match(&mut vs, &snap), None);
        assert_eq!(vs.scroll_offset, 7, "the view must not move");
    }

    /// End to end against a real emulator at scrollback capacity: the search
    /// finds the same logical row before and after eviction, the corpus
    /// goes stale even though `total_rows` is frozen, and the match still
    /// resolves to the text it was found on.
    #[test]
    fn search_survives_eviction_at_capacity() {
        use freminal_terminal_emulator::interface::TerminalEmulator;

        let (mut emu, _rx) = TerminalEmulator::new_headless(Some(10));
        let _ = emu.set_win_size(20, 5, 8, 16);
        // Fill the buffer to capacity (10 scrollback + 5 visible rows), then
        // write the needle so it is one of the newest rows and outlives the
        // evictions below.
        while emu.internal.handler.buffer().rows().len() < 15 {
            emu.handle_incoming_data(b"filler\r\n");
        }
        emu.handle_incoming_data(b"needle\r\n");
        let corpus_a = emu.internal.handler.search_corpus(0);
        let (found_a, _) = run_search(
            &literal("needle"),
            &corpus_a.chars,
            &natural_widths(&corpus_a.chars),
            &corpus_a.clusters,
            corpus_a.extent.row_base,
        );
        assert_eq!(found_a.len(), 1);
        let row = found_a[0].row;

        let mut state = SearchState {
            last_known_extent: Some(corpus_a.extent),
            matches: found_a,
            ..SearchState::default()
        };

        // Two more lines at capacity: two rows evicted, total_rows frozen.
        emu.handle_incoming_data(b"later one\r\nlater two\r\n");
        let snap = emu.build_snapshot();
        assert_eq!(
            snap.total_rows, corpus_a.extent.total_rows,
            "total_rows is frozen"
        );
        assert!(snap.row_base > RowNumber::ZERO, "setup: rows were evicted");
        assert!(
            state.corpus_is_stale(snap.extent(), OutputGeneration::ZERO),
            "the corpus must be reported stale at capacity"
        );

        // A refreshed corpus finds the very same logical row ...
        let corpus_b = emu.internal.handler.search_corpus(0);
        assert_eq!(corpus_b.extent, snap.extent());
        let (found_b, _) = run_search(
            &literal("needle"),
            &corpus_b.chars,
            &natural_widths(&corpus_b.chars),
            &corpus_b.clusters,
            corpus_b.extent.row_base,
        );
        assert_eq!(found_b.len(), 1);
        assert_eq!(found_b[0].row, row, "the match stays on its text");
        // ... which now sits two retained rows higher.
        let index_a = row.rows_after(corpus_a.extent.row_base);
        assert_eq!(
            snap.retained_index_of(row),
            index_a.and_then(|i| i.checked_sub(2))
        );
        state.last_known_extent = Some(corpus_b.extent);
        assert!(!state.corpus_is_stale(snap.extent(), OutputGeneration::ZERO));
    }

    // ── expand_by_shadow_margin ──────────────────────────────

    /// An asymmetric shadow -- distinct `offset` on each axis, non-zero
    /// `blur` and `spread` -- so all four margins (`left`, `right`, `top`,
    /// `bottom`) are proven independently against `epaint::Shadow::margin`'s
    /// own formula, rather than only a symmetric default that a guessed
    /// constant could accidentally match.
    #[test]
    fn expand_by_shadow_margin_uses_all_four_asymmetric_margins() {
        let shadow = Shadow {
            offset: [3, -2],
            blur: 4,
            spread: 1,
            color: Color32::BLACK,
        };
        // left = spread + 0.5*blur - offset_x = 1 + 2 - 3 = 0
        // right = spread + 0.5*blur + offset_x = 1 + 2 + 3 = 6
        // top = spread + 0.5*blur - offset_y = 1 + 2 - (-2) = 5
        // bottom = spread + 0.5*blur + offset_y = 1 + 2 + (-2) = 1
        let area_rect = Rect::from_min_max(Pos2::new(100.0, 100.0), Pos2::new(200.0, 150.0));

        let expanded = expand_by_shadow_margin(area_rect, shadow);

        assert_eq!(expanded.min.x.to_bits(), 100.0_f32.to_bits(), "left margin");
        assert_eq!(
            expanded.max.x.to_bits(),
            206.0_f32.to_bits(),
            "right margin"
        );
        assert_eq!(expanded.min.y.to_bits(), 95.0_f32.to_bits(), "top margin");
        assert_eq!(
            expanded.max.y.to_bits(),
            151.0_f32.to_bits(),
            "bottom margin"
        );
    }

    /// The default popup shadow is offset down and right by more than half
    /// its blur, so its left and top margins are negative. Those sides stay
    /// at the frame's edge.
    #[test]
    fn expand_by_shadow_margin_never_shrinks_the_frame() {
        let shadow = Shadow {
            offset: [6, 10],
            blur: 8,
            spread: 0,
            color: Color32::BLACK,
        };
        let frame_rect = Rect::from_min_max(Pos2::new(100.0, 100.0), Pos2::new(200.0, 150.0));

        let expanded = expand_by_shadow_margin(frame_rect, shadow);

        assert_eq!(
            expanded,
            Rect::from_min_max(Pos2::new(100.0, 100.0), Pos2::new(210.0, 164.0))
        );
    }

    /// A zero shadow (no offset, no blur, no spread) must expand by
    /// nothing on every side -- the degenerate case that would hide a sign
    /// error if it were the only case tested.
    #[test]
    fn expand_by_shadow_margin_zero_shadow_is_a_no_op() {
        let area_rect = Rect::from_min_max(Pos2::new(10.0, 20.0), Pos2::new(30.0, 40.0));

        let expanded = expand_by_shadow_margin(area_rect, Shadow::NONE);

        assert_eq!(expanded, area_rect);
    }

    // ── jump-to-command with logical row numbers ───────────

    /// A snapshot of `total_rows` rows, numbered from `base`, `term_height`
    /// visible, scrolled `scroll_offset` rows back, carrying `marks` as its
    /// prompt rows.
    fn jump_snap(
        base: u64,
        total_rows: usize,
        term_height: usize,
        scroll_offset: usize,
        marks: &[u64],
    ) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.row_base = RowNumber::new(base);
        snap.total_rows = total_rows;
        snap.term_height = term_height;
        snap.scroll_offset = scroll_offset;
        snap.max_scroll_offset = total_rows - term_height;
        snap.prompt_rows = Arc::from(
            marks
                .iter()
                .copied()
                .map(RowNumber::new)
                .collect::<Vec<_>>(),
        );
        snap
    }

    #[test]
    fn jump_to_prev_command_resolves_marks_against_the_row_base() {
        // 100 rows numbered 1000..1100, 10 visible, live bottom: window top is
        // index 90. Marks at numbers 1020 / 1050 are indices 20 / 50.
        let snap = jump_snap(1000, 100, 10, 0, &[1020, 1050]);
        let mut vs = ViewState::new();

        let new_offset = jump_to_prev_command(&mut vs, &snap);

        // Highest mark above the window is index 50 -> offset 90 - 50 = 40.
        assert_eq!(new_offset, Some(40));
        assert_eq!(vs.scroll_offset, 40);
    }

    #[test]
    fn jump_to_next_command_resolves_marks_against_the_row_base() {
        // Scrolled back 60 rows: window top is index 30.
        let snap = jump_snap(1000, 100, 10, 60, &[1020, 1050, 1070]);
        let mut vs = ViewState::new();

        let new_offset = jump_to_next_command(&mut vs, &snap);

        // Lowest mark below the window top (index 30) is index 50.
        assert_eq!(new_offset, Some(40));
    }

    #[test]
    fn jump_to_prev_command_skips_a_lingering_evicted_mark() {
        // The mark at number 500 was evicted (below the base of 1000) but a
        // stale entry can linger behind a retained one; it must not be treated
        // as row 0.
        let snap = jump_snap(1000, 100, 10, 0, &[1050, 500]);
        let mut vs = ViewState::new();

        assert_eq!(jump_to_prev_command(&mut vs, &snap), Some(40));
    }

    #[test]
    fn jump_to_prev_command_with_only_evicted_marks_does_nothing() {
        let snap = jump_snap(1000, 100, 10, 0, &[10, 20]);
        let mut vs = ViewState::new();

        assert_eq!(jump_to_prev_command(&mut vs, &snap), None);
    }

    #[test]
    fn jump_to_next_command_with_only_evicted_marks_does_nothing() {
        let snap = jump_snap(1000, 100, 10, 60, &[10, 20]);
        let mut vs = ViewState::new();

        assert_eq!(jump_to_next_command(&mut vs, &snap), None);
    }
    /// Search finds the text of a block once, however many rows the block
    /// covers, and the match starts at the block's top-left cell.
    #[test]
    fn run_search_finds_the_text_of_a_block_once_at_its_top_left_cell() {
        use freminal_terminal_emulator::interface::TerminalEmulator;

        let mut emu = TerminalEmulator::dummy_for_bench();
        emu.handle_incoming_data(b"ab\x1b]66;s=3:w=1;Q\x07cd");
        let snap = emu.build_snapshot();
        let (found, err) = run_search(
            &literal("Q"),
            &snap.visible_chars,
            &snap.visible_widths,
            &snap.clusters,
            snap.row_base,
        );
        assert!(err.is_none());
        assert_eq!(found.len(), 1, "once, not once per row of the block");
        assert_eq!(found[0].col_start, 2);
    }
}
