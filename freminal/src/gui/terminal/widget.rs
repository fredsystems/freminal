// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The `FreminalTerminalWidget` egui widget and GPU render state.

use crate::gui::chrome_paint::drop_prompt::{DropPromptTrace, drop_prompt};
use crate::gui::hints::{HintsGeometry, HintsMode, PointerClaim, PointerDismissal};
use crate::gui::renderer::gpu::WindowFill;
use crate::gui::select_list::ListInput;
use crate::gui::window_overlay::{KeyboardOwner, OverlayState, PaneSurface, TerminalHold};
use crate::gui::{
    folding::{RenderedRow, RowMap, compute_fold_ranges},
    font_fallback_index::FallbackIndexHandle,
    fonts::ChromeFonts,
    mouse::PreviousMouseState,
    panes::copy_request::{CopyDestination, CopyNotice, SelectionAfterCopy},
    pointer_motion::PaneHoverTargets,
    published_frame_state::PanePointerReportInputs,
    shaping::{ShapedLine, VisibleContent, VisibleRowKeys},
    view_state::{LogicalCell, ViewState},
};

use crossbeam_channel::{Receiver, Sender};
use freminal_common::{
    buffer_states::{
        buffer_type::BufferType, command_block::CommandStatus, modes::decscnm::ScreenInversion,
        pointer_shape::PointerShape, progress::ProgressState, row_number::RowNumber, tchar::TChar,
        url::Url,
    },
    colors::{ColorSetting, CursorColors, ResolvedColors, TransparentBackgroundColors},
    config::{Config, MacosOptionAsAlt, UnfocusedCursorStyle},
    selection_policy::{MiddleClickPaste, PrimaryOnSelect},
    send_or_log,
    themes::SharedTheme,
};
use freminal_terminal_emulator::{
    InlineImage, LineWidth, ReflowGeneration,
    io::{END_OF_ROW, InputEvent, SearchCorpus, SelectionShape},
    snapshot::{ImageKey, TerminalSnapshot},
};

use egui::{self, Color32, Context, CursorIcon, Pos2, Rect, Ui};

use super::password_lock;

use super::{
    super::{
        atlas::GlyphAtlas,
        font_manager::FontManager,
        frame_drain::WindowFocus,
        ligature_shaping::LigatureShaping,
        renderer::{
            BackgroundFrame, CellGrid, CursorBlinkPhase, CursorDrawParams, CursorImageColors,
            CursorOnlyDrawInputs, CursorVertRange, FgRenderOptions, FrameDrawInputs, GlRetireQueue,
            ImageDrawEntry, ImageLayerRanges, ImagePalette, ImagePaletteColors, ImageVertsInput,
            MatchHighlight, PaneBackground, SceneImages, ScreenRows, TerminalRenderer,
            WindowPostRenderer, build_cursor_verts_only, build_foreground_instances,
            build_image_verts,
            gl_facade::Gl,
            rows_with_blocks, selected_block_rows, snapshot_cursor_block,
            vertex::{BackgroundBuild, ListedBackgrounds, build_background_instances_listed},
        },
        search::{
            SearchBarAction, matches_to_highlights, scroll_to_match_and_send, show_search_bar,
        },
        search_reply::take_reply,
    },
    alt_text::HostPlatform,
    coords::{encode_egui_mouse_pos_as_usize, flat_index_for_cell, running_block_extent},
    cursor_appearance::{
        CursorAppearance, CursorAppearanceInputs, CursorFocus, CursorVisibility, EchoState,
        ExtraCursorAppearances,
    },
    cursor_blink::{ActivationBlinkReset, CursorStateInputs, frame_cursor_state},
    frame_dirty::{
        BackgroundImagePresence, BackgroundImageStyle, CommandBlockOverlayStyle, CursorFrame,
        CursorFrameInputs, CursorQuadRect, CursorTextRecolour, DrawnCursor, FrameDirtyContext,
        FrameDirtyGeometry, FrameDirtyObservations, VertexRebuild, cursor_text_damage_rows,
        effective_cursor_blink_phase, evaluate_frame_dirty_state,
        extra_cursors::{
            DrawnExtras, ExtraCursorBaseline, ExtraCursorFrame, ExtraCursorFrameInputs, ExtraQuads,
            build_extra_cursor_frame, extra_cursor_quads, with_extra_cursor_damage,
        },
        main_cursor_color,
    },
    held_keys::{HeldKeys, RawKeyQueue},
    input::{
        InputCarryState, PaneFocus, ResetRefusal, WriteInputParams, scroll_overlay_passthrough,
        write_input_to_terminal,
    },
    key_identity::KeyIdentityTable,
    middle_click::{MiddleClickPasteRequest, MiddleClickPolicy},
    primary_selection::{PrimarySelectionPolicy, PrimarySupport, publish_settled_selection},
    prompt_click::PromptClickPolicy,
};

use conv2::{ApproxFrom, ConvUtil};
use egui_glow::CallbackFn;
use std::sync::{Arc, Mutex};

// Live render-work profiling is entirely absent from a default
// build -- no field, no branch -- see `RenderState::live_profile` and its
// call sites below, all gated on the same feature.
#[cfg(feature = "frame-profiling")]
use super::super::renderer::profiling::{
    LiveRenderProfile, PaneFrameToken, RawRebuildDecision, ReevaluatedRebuild, UploadByteCounts,
    resolve_render_work_class,
};
// Asynchronous terminal GPU upload/draw timing is entirely
// absent from a default build -- see `gui::renderer::gpu_profiling`'s doc.
#[cfg(feature = "gpu-profiling")]
use super::super::renderer::gpu_profiling::LOG_TARGET as GPU_TIMING_LOG_TARGET;
use std::time::Duration;
use tracing::error;

#[doc(hidden)]
pub mod damage_bench;

// ─── Fold-placeholder helpers ────────────────────────────────────

/// Format the placeholder text shown on a collapsed fold-row.
///
/// Examples (assuming `width_cols` is generous):
///
/// - `format_placeholder_text(1, 80)` → `"▶ 1 line hidden — click to unfold"`
/// - `format_placeholder_text(7, 80)` → `"▶ 7 lines hidden — click to unfold"`
///
/// When `width_cols` cannot fit the full string, the result is truncated
/// to `width_cols.saturating_sub(1)` characters and an ellipsis (`…`) is
/// appended.  When `width_cols` is too small to fit even the minimal
/// `"▶ N lines…"` form, the helper falls back to `"▶…"` (or `""` if the
/// width is zero).
/// Patch the cursor's geometry into `deco_verts` for a cursor-only frame
/// (content, selection, and everything else unchanged; only the cursor's
/// appearance, blink state, position, or color changed since the last frame).
///
/// `range` is the [`CursorVertRange`] recorded by the most recent full rebuild
/// (or the previous cursor-only patch): the exact float range the cursor
/// occupies in `deco_verts`. [`build_background_instances_listed`] always emits the
/// cursor as the **final** region of the decoration buffer, so everything
/// before `range.start` is non-cursor decoration (underlines, selection,
/// search and hover quads) that this function must never touch.
///
/// `cursor_verts` is the freshly-built cursor geometry for *this* frame from
/// [`build_cursor_verts_only`]. Its length is not fixed: empty when nothing
/// should be drawn (hidden, or blink-off), `CURSOR_QUAD_FLOATS` for a solid
/// cursor, or four times that for a hollow one.
///
/// The patch truncates `deco_verts` to `range.start` and appends
/// `cursor_verts`. Hiding the cursor is therefore just a truncate, and a
/// cursor whose length changed between frames (solid -> hollow, hidden ->
/// visible) needs no special case. Making the buffer's length vary is safe
/// because the GPU upload path always uploads `deco_verts` at its current
/// length and draws that many vertices rather than assuming a fixed-size
/// reserved tail.
///
/// Returns the new [`CursorVertRange`], which the caller must store: it is
/// what the next patch truncates to. Deriving it from anything but the
/// geometry actually written is a known corruption class (a stale
/// offset overwrites the bottom-row selection quad).
///
/// `range` is `Option` because the render state stores it that way
/// (`RenderState::cursor_vert_range`: `None` until the first rebuild). A
/// cursor-only frame is never selected for a never-built render state
/// (`evaluate_frame_dirty_state` vetoes it), so `None` cannot reach here; it
/// is handled defensively by appending after whatever is present. The
/// caller stores the returned range as `Some`.
///
/// A `range.start` beyond the end of `deco_verts` cannot be produced by the
/// bookkeeping; it is clamped to the buffer's length rather than panicking,
/// so the cursor is appended after whatever is present.
#[must_use]
fn patch_cursor_only_deco_verts(
    deco_verts: &mut Vec<f32>,
    range: Option<CursorVertRange>,
    cursor_verts: &[f32],
) -> CursorVertRange {
    let start = range.map_or(deco_verts.len(), |r| r.start.min(deco_verts.len()));
    deco_verts.truncate(start);
    deco_verts.extend_from_slice(cursor_verts);
    CursorVertRange {
        start,
        len: cursor_verts.len(),
    }
}

/// Scissor a GPU draw to the windowing-published present region, run
/// `draw`, then restore GL scissor state to what egui expects (disabled)
/// before returning.
///
/// Both of the paint callback's arms — cursor-only and full-draw — call
/// this with the *same* `region` read, rather than each reading (or
/// ignoring) `PresentRegion` independently. See the call sites in `show`'s
/// paint callback for why the region scissored to is the windowing-published
/// one, not either arm's own damage rect: on a stale back buffer the
/// published region can be a union covering more than either arm's own
/// declared damage, and scissoring to a narrower rect would silently skip
/// repainting pixels the union says still need it.
///
/// [`freminal_windowing::PresentRegion::Full`] means the windowing layer
/// could not prove a smaller region was safe (or the surface doesn't
/// support partial present at all) — the whole grid must be redrawn, so
/// `draw` runs with no scissor applied.
fn draw_scissored_to_present_region<R>(
    gl: &Gl<'_>,
    region: freminal_windowing::PresentRegion,
    draw: impl FnOnce() -> R,
) -> R {
    let applied_scissor = match region {
        freminal_windowing::PresentRegion::Region(d) => {
            unsafe {
                gl.enable(glow::SCISSOR_TEST);
                gl.scissor(d.x, d.y, d.width, d.height);
            }
            true
        }
        freminal_windowing::PresentRegion::Full => false,
    };
    let result = draw();
    if applied_scissor {
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
        }
    }
    result
}

/// Format the fold-placeholder text for a collapsed command block.
///
/// See the render path (`show`) for how this is used.
#[must_use]
pub fn format_placeholder_text(hidden_rows: usize, width_cols: usize) -> String {
    let suffix = if hidden_rows == 1 { "line" } else { "lines" };
    let full = format!("▶ {hidden_rows} {suffix} hidden — click to unfold");

    if width_cols == 0 {
        return String::new();
    }

    // Count *characters* (not bytes) to compare against terminal columns.
    // This is a rough match: wide chars actually take 2 cols, but the
    // placeholder string is overwhelmingly ASCII so the over-approximation
    // is acceptable for truncation purposes.
    if full.chars().count() <= width_cols {
        return full;
    }

    if width_cols < 2 {
        return "▶".to_string();
    }

    // Take `width_cols - 1` chars, then append the ellipsis.
    let kept: String = full.chars().take(width_cols.saturating_sub(1)).collect();
    format!("{kept}…")
}

/// Hit-test a pointer position against a list of fold-placeholder rects.
///
/// Returns the `CommandBlockId` of the first rect that contains `pos`, or
/// `None` if the pointer is not over any placeholder.  Rects are checked
/// in insertion order; placeholder rows do not overlap by construction
/// (each occupies one rendered row), so order does not matter for
/// correctness — but it is well-defined for testability.
#[must_use]
pub fn hit_test_placeholder(
    rects: &[(
        Rect,
        freminal_common::buffer_states::command_block::CommandBlockId,
    )],
    pos: Pos2,
) -> Option<freminal_common::buffer_states::command_block::CommandBlockId> {
    rects
        .iter()
        .find(|(rect, _)| rect.contains(pos))
        .map(|(_, id)| *id)
}

/// Fold-aware window layout for one frame.
///
/// Centralises the coordinate math shared by the renderer and every overlay
/// that maps between buffer rows, snapshot rows, rendered rows, and on-screen
/// rows. Computed once from a snapshot plus the GUI-local folded-block set so
/// the renderer, gutter, duration labels, hover, and hit-tests all agree.
///
/// Coordinate spaces:
/// - **buffer row**: absolute index into the scrollback buffer.
/// - **snapshot row** `[0, snap_rows)`: index into `visible_chars` etc. The
///   window covers `term_height + window_extra_rows` rows starting at
///   `flat_window_start`.
/// - **rendered row** `[0, rendered_row_count)`: snapshot rows with folded
///   ranges collapsed to placeholders.
/// - **screen row** `[0, term_height)`: rendered rows with the top
///   `render_skip` rows scrolled off (bottom-anchored so the live bottom is
///   pinned).
pub(in crate::gui) struct FoldLayout {
    /// Buffer-absolute index of the first snapshot row.
    pub(in crate::gui) flat_window_start: usize,
    /// Snapshot → rendered row mapping with folds collapsed.
    pub(super) row_map: RowMap,
    /// Rendered rows scrolled off the top so the bottom `term_height` rendered
    /// rows fill the screen.
    render_skip: usize,
}

impl FoldLayout {
    /// A layout from its parts, so a test in a sibling module can build one
    /// with folds and a scroll skip without a snapshot full of command blocks.
    #[cfg(test)]
    pub(super) const fn from_parts(
        flat_window_start: usize,
        row_map: RowMap,
        render_skip: usize,
    ) -> Self {
        Self {
            flat_window_start,
            row_map,
            render_skip,
        }
    }

    /// Build the layout for `snap` given the folded-block set.
    pub(super) fn new(
        snap: &TerminalSnapshot,
        folded_blocks: &std::collections::HashSet<
            freminal_common::buffer_states::command_block::CommandBlockId,
        >,
    ) -> Self {
        let raw_fold_ranges =
            compute_fold_ranges(&snap.command_blocks, snap.row_base, folded_blocks);
        let flat_window_start =
            super::coords::visible_window_start(snap).saturating_sub(snap.window_extra_rows);
        let snap_rows = snap.term_height.saturating_add(snap.window_extra_rows);
        let fold_ranges =
            crate::gui::folding::translate_ranges_to_snapshot(&raw_fold_ranges, flat_window_start);
        let row_map = RowMap::new(snap_rows, &fold_ranges);
        let render_skip = row_map
            .rendered_row_count()
            .saturating_sub(snap.term_height);
        Self {
            flat_window_start,
            row_map,
            render_skip,
        }
    }

    /// The content keys of `snap`'s rows, for the shaping cache.
    ///
    /// Snapshot row `i` is the buffer row `flat_window_start + i`, numbered
    /// logically (never by screen position), and carries the content epoch
    /// the buffer stamped it with. A row whose key is unchanged since the
    /// shaping cache last saw it is reused without hashing its characters.
    pub(super) fn row_keys<'a>(&self, snap: &'a TerminalSnapshot) -> VisibleRowKeys<'a> {
        VisibleRowKeys::new(snap.row_number_at(self.flat_window_start), &snap.row_epochs)
            .with_multicells(snap.multicells())
    }

    /// Map a rendered row to an on-screen row, or `None` if it is scrolled off
    /// the top of the screen (above the bottom-anchored window).
    pub(super) const fn rendered_to_screen(&self, rendered_row: usize) -> Option<usize> {
        rendered_row.checked_sub(self.render_skip)
    }

    /// What the row drawn at `screen_row` is, by an identity the fold layout
    /// and the scroll offset do not change: the buffer row's logical number,
    /// or the folded block a placeholder line stands for. `None` past the
    /// last rendered row.
    pub(super) fn left_out_row(
        &self,
        snap: &TerminalSnapshot,
        screen_row: usize,
    ) -> Option<LeftOutRow> {
        match self
            .row_map
            .rendered_to_snapshot(self.screen_to_rendered(screen_row))?
        {
            RenderedRow::Snapshot(row) => Some(LeftOutRow::Row(
                snap.row_number_at(self.flat_window_start.saturating_add(row)),
            )),
            RenderedRow::Placeholder(range) => Some(LeftOutRow::Fold(range.command_block_id)),
        }
    }

    /// Map an on-screen row to its rendered row.
    const fn screen_to_rendered(&self, screen_row: usize) -> usize {
        screen_row.saturating_add(self.render_skip)
    }

    /// Map a snapshot row to its signed on-screen row: the same fold,
    /// scrolled-off-row and extra-row translation as
    /// [`Self::rendered_to_screen`] applied to
    /// [`RowMap::snapshot_to_rendered`], except that a row scrolled off the
    /// top answers a negative screen row instead of `None`.
    ///
    /// `None` is a row a fold hides. A negative `snap_row` is a row above the
    /// snapshot window; folds never reach above it, so such a row sits that
    /// many rendered rows above the first rendered row. Anything positioned
    /// from a row (an image whose top is above the screen) needs where the row
    /// is even when it is not visible.
    pub(in crate::gui) fn snapshot_to_screen(&self, snap_row: i64) -> Option<i64> {
        let rendered = if snap_row < 0 {
            snap_row
        } else {
            let in_window = snap_row.value_as::<usize>().ok()?;
            self.row_map
                .snapshot_to_rendered(in_window)?
                .value_as::<i64>()
                .ok()?
        };
        let skipped = self.render_skip.value_as::<i64>().ok()?;
        Some(rendered.saturating_sub(skipped))
    }
}

/// Build the image quads of one pane from the snapshot's placement list and
/// placeholder runs, placed through the layout's snapshot-to-screen row
/// mapping so each image lands on the screen row its origin row's text does.
fn build_pane_image_verts(
    snap: &TerminalSnapshot,
    layout: &FoldLayout,
    (cell_width, cell_height): (u32, u32),
    verts: &mut Vec<f32>,
    draw_order: &mut Vec<ImageDrawEntry>,
) -> ImageLayerRanges {
    let screen_row_of = |snap_row: i64| layout.snapshot_to_screen(snap_row);
    let rows = ScreenRows {
        window_start: snap.row_number_at(layout.flat_window_start),
        window_rows: snap.term_height.saturating_add(snap.window_extra_rows),
        screen_row_of: &screen_row_of,
    };
    build_image_verts(
        &ImageVertsInput {
            placements: snap.image_placements(),
            runs: snap.image_placeholder_runs(),
            images: snap.images(),
            rows: &rows,
            grid: CellGrid {
                cols: snap.term_width,
                rows: snap.term_height,
                cell_width,
                cell_height,
            },
        },
        verts,
        draw_order,
    )
}

/// Resolve a pointer position in the command-block gutter to the
/// `CommandBlockId` of the block whose rendered row range the pointer is
/// over, accounting for folds.
///
/// `pos` is a logical-point position; only its `y` is used (the gutter
/// spans the full pane height to the left of `terminal_rect`).  Returns
/// `None` when the row maps to a fold placeholder for no block, or to a
/// row not covered by any block.  Mirrors the fold-aware row mapping the
/// renderer uses so the hit-test agrees with what is painted.
fn gutter_block_id_at_pos(
    pos: Pos2,
    snap: &TerminalSnapshot,
    view_state: &ViewState,
    terminal_rect: Rect,
    logical_cell_h: f32,
) -> Option<freminal_common::buffer_states::command_block::CommandBlockId> {
    if logical_cell_h <= 0.0 {
        return None;
    }
    // Screen row under the pointer (relative to the terminal area top), then
    // its rendered row in the bottom-anchored layout.
    let screen_row = ((pos.y - terminal_rect.min.y) / logical_cell_h)
        .floor()
        .approx_as::<usize>()
        .ok()?;

    // Build the same fold-aware layout the renderer uses this frame.
    let layout = FoldLayout::new(snap, &view_state.folded_blocks);
    let rendered_row = layout.screen_to_rendered(screen_row);
    // Running blocks extend only to the cursor's row (last output line so far),
    // not the bottom of the pane.
    let running_extent = super::coords::running_block_extent(snap);

    match layout.row_map.rendered_to_snapshot(rendered_row) {
        // A live snapshot row → containment hit-test against the blocks.
        Some(RenderedRow::Snapshot(snap_row)) => {
            let buffer_row = layout.flat_window_start + snap_row;
            crate::gui::command_blocks::gutter_block_for_row(
                &snap.command_blocks,
                snap.row_base,
                buffer_row,
                running_extent,
            )
            .map(|b| b.id)
        }
        // A fold placeholder → the folded block itself.
        Some(RenderedRow::Placeholder(range)) => Some(range.command_block_id),
        None => None,
    }
}

/// Compute the **screen**-row span (inclusive) of the command block whose
/// gutter the pointer is currently hovering, for the hover-tint overlay.
///
/// Despite the name, the returned span is screen-row space, not
/// rendered-row space: the final step below converts through
/// `layout.rendered_to_screen` before returning, because the caller
/// consumes the result directly as an index into the screen-indexed
/// `rendered_shaped_lines` array at the `widget.rs` call site
/// -- the same array `screen_selection_rendered` indexes.
///
/// The **gutter strip is the sole hover trigger**: hovering a cell in
/// the terminal output area does nothing block-related, so the tint no longer
/// fires during text selection, mouse-tracking apps, or passive cursor motion.
/// Returns `None` when the feature is off, the gutter is disabled
/// (`gutter_inset == 0`), the alternate screen is active, there are no blocks,
/// the pointer is not over the gutter, or the hovered block is entirely inside
/// a fold.  The result must be recomputed before the vertex-rebuild decision so
/// a hover-only change can invalidate the cached background instances.
#[allow(clippy::too_many_arguments)]
pub(super) fn compute_command_block_hover_rows(
    snap: &TerminalSnapshot,
    view_state: &ViewState,
    command_blocks_config: &freminal_common::config::CommandBlocksConfig,
    layout: &FoldLayout,
    pane_rect: Rect,
    terminal_rect: Rect,
    gutter_inset: f32,
    logical_cell_h: f32,
) -> Option<(usize, usize)> {
    if !crate::gui::command_blocks::command_block_overlays_visible(
        command_blocks_config.enabled,
        snap.active_screen,
        !snap.command_blocks.is_empty(),
    ) {
        return None;
    }
    // No gutter (feature off / `gutter = "off"`) means no hover trigger.
    if gutter_inset <= 0.0 || logical_cell_h <= 0.0 {
        return None;
    }

    // The gutter strip is the only hover surface: the pointer must be in the
    // reserved inset, left of the terminal rect.
    let mouse_position = view_state.mouse_position?;
    if mouse_position.x < pane_rect.min.x
        || mouse_position.x >= terminal_rect.min.x
        || mouse_position.y < terminal_rect.min.y
        || mouse_position.y >= terminal_rect.max.y
    {
        return None;
    }

    let win_start = layout.flat_window_start;
    let snap_rows = snap.term_height.saturating_add(snap.window_extra_rows);

    // Map y → screen row → rendered row → buffer row (live rows only; a
    // placeholder resolves to the folded block via its first row).
    let screen_row = ((mouse_position.y - terminal_rect.min.y) / logical_cell_h)
        .floor()
        .approx_as::<usize>()
        .ok()?;
    let rendered_row = layout.screen_to_rendered(screen_row);
    let buffer_row = match layout.row_map.rendered_to_snapshot(rendered_row) {
        Some(RenderedRow::Snapshot(r)) => win_start + r,
        Some(RenderedRow::Placeholder(range)) => win_start + range.start_row,
        None => return None,
    };
    // Find the block containing this absolute row.  A running block (no
    // `end_row`) extends to the live bottom so its gutter is hoverable.
    let running_extent =
        super::coords::visible_window_start(snap) + snap.term_height.saturating_sub(1);
    let block = crate::gui::command_blocks::gutter_block_for_row(
        &snap.command_blocks,
        snap.row_base,
        buffer_row,
        running_extent,
    )?;
    // The block stores logical row numbers; resolve them to buffer indices.
    let block_rows = crate::gui::command_blocks::BlockRows::resolve(block, snap.row_base)?;
    let start = block_rows.command_start?;
    let end = block_rows.end.unwrap_or(running_extent);
    // Clip [start, end] to the flattened window, then convert each endpoint
    // into screen-row space.  If the entire block sits inside a fold or is
    // scrolled off the top, None.
    let win_end = win_start + snap_rows;
    if end < win_start || start >= win_end {
        return None;
    }
    let s_snap = start.saturating_sub(win_start);
    let e_snap = end
        .saturating_sub(win_start)
        .min(snap_rows.saturating_sub(1));
    let s_screen = layout.rendered_to_screen(layout.row_map.snapshot_to_rendered(s_snap)?)?;
    let e_screen = layout.rendered_to_screen(layout.row_map.snapshot_to_rendered(e_snap)?)?;
    Some((s_screen.min(e_screen), s_screen.max(e_screen)))
}

/// Resolve the (column, row) cell under the pointer for URL-hover purposes,
/// or `None` when the pointer is not actually over this pane.
///
/// Every pane in a split runs `write_input_to_terminal` against the same
/// window-wide event queue, so `view_state.mouse_position` can hold a
/// position that belongs to a sibling pane rather than this one (a URL on a
/// pane's top row got "stuck" hovered when the pointer
/// moved into the pane stacked above it). Requiring containment here --
/// not just a `Some`/`None` check on `mouse_position` -- is what stops a
/// stale out-of-pane position from resolving, via
/// `encode_egui_mouse_pos_as_usize`'s edge clamp, to this pane's row/column
/// 0 and reviving a stale cached URL. Mirrors the equivalent guard in
/// `compute_command_block_hover_rows` for the sibling gutter-hover feature.
pub(super) fn cell_under_pointer_for_url_hover(
    mouse_position: Option<Pos2>,
    terminal_rect: Rect,
    character_size: (f32, f32),
) -> Option<(usize, usize)> {
    let pos = mouse_position?;
    if !terminal_rect.contains(pos) {
        return None;
    }
    Some(encode_egui_mouse_pos_as_usize(
        pos,
        character_size,
        terminal_rect.min,
    ))
}

/// Outcome of a scrollbar render+interaction pass. `new_offset` is the
/// scroll offset the user dragged to (if any). `rendered` is whether the
/// thumb was actually painted this frame. `hovered` is the
/// window-exit-corrected hover state (`latest_pos().is_some() &&
/// interact_pos() over the hit rect`) — the SAME signal the thumb's painted
/// alpha uses, so the paint and the damage decision can never drift a frame
/// apart on window-exit.
pub(super) struct ScrollbarOutcome {
    pub(super) new_offset: Option<usize>,
    pub(super) rendered: bool,
    pub(super) hovered: bool,
    /// The scrollbar's exact hit rect this frame ([`scrollbar_hit_rect`]),
    /// or `None` when the thumb was not rendered at all — mirrors
    /// `rendered`, since there is nothing to hover/drag when the scrollbar
    /// is not shown. Published verbatim into
    /// `PanePointerReportInputs::scrollbar_hit_rect` so the out-of-frame
    /// pointer-motion predicate can compare it across the previous and
    /// current pointer position without recomputing scrollbar geometry.
    pub(super) hit_rect: Option<egui::Rect>,
    /// The thumb rect actually painted this frame, or `None` when the thumb
    /// was not rendered. Compared across frames so a thumb that moves or
    /// resizes while the rows stay put still triggers a repaint.
    pub(super) thumb_rect: Option<egui::Rect>,
}

impl ScrollbarOutcome {
    /// The outcome for a frame where the thumb was not rendered at all
    /// (scrolled to the live bottom, or a degenerate zero-height viewport).
    const fn not_rendered() -> Self {
        Self {
            new_offset: None,
            rendered: false,
            hovered: false,
            hit_rect: None,
            thumb_rect: None,
        }
    }
}

/// The scrollbar's exact clickable/hoverable hit rect for a pane, computed
/// from the pane's viewport rect alone.
///
/// Single source of truth for this geometry, replacing the
/// constants (`SCROLLBAR_WIDTH`/`SCROLLBAR_MARGIN`/`HIT_TEST_PADDING`) that
/// were previously hand-copied between `show()`'s scrollbar pre-check and
/// [`handle_scrollbar`] itself — the two could not drift apart by
/// construction before this extraction only because nobody had yet changed
/// one without the other.
pub(super) fn scrollbar_hit_rect(viewport: egui::Rect) -> egui::Rect {
    const SCROLLBAR_WIDTH: f32 = 6.0;
    const SCROLLBAR_MARGIN: f32 = 2.0;
    // Wider hit-test area so the narrow pill is easy to grab.
    const HIT_TEST_PADDING: f32 = 6.0;

    let track_right = viewport.right() - SCROLLBAR_MARGIN;
    let track_left = track_right - SCROLLBAR_WIDTH;

    egui::Rect::from_min_max(
        egui::pos2(track_left - HIT_TEST_PADDING, viewport.top()),
        egui::pos2(track_right + HIT_TEST_PADDING, viewport.bottom()),
    )
}
///
/// The scrollbar is shown when the user is actively scrolled back
/// (`scroll_offset > 0`).  It disappears at the live bottom.
///
/// Supports click-to-position and drag-to-scroll.  Returns a
/// [`ScrollbarOutcome`] describing the new `scroll_offset` (if the user
/// interacted with the scrollbar), whether the thumb was rendered this
/// frame, and whether it was hovered.
pub(super) fn handle_scrollbar(
    scroll_offset: usize,
    max_scroll_offset: usize,
    ui: &Ui,
    dragging: &mut bool,
) -> ScrollbarOutcome {
    const SCROLLBAR_WIDTH: f32 = 6.0;
    const SCROLLBAR_MARGIN: f32 = 2.0;
    const MIN_THUMB_HEIGHT: f32 = 12.0;

    // Only show when scrolled back into history — but keep rendering
    // while the user is mid-drag so the scrollbar doesn't vanish when
    // they drag to the bottom.
    if !*dragging && (scroll_offset == 0 || max_scroll_offset == 0) {
        return ScrollbarOutcome::not_rendered();
    }
    if max_scroll_offset == 0 {
        *dragging = false;
        return ScrollbarOutcome::not_rendered();
    }

    let painter = ui.painter();

    // ── Dimensions ───────────────────────────────────────────────────────
    let viewport = ui.max_rect();
    let track_top = viewport.top();
    let track_bottom = viewport.bottom();
    let track_height = track_bottom - track_top;
    if track_height <= 0.0 {
        return ScrollbarOutcome::not_rendered();
    }

    let track_right = viewport.right() - SCROLLBAR_MARGIN;
    let track_left = track_right - SCROLLBAR_WIDTH;

    // ── Thumb geometry ───────────────────────────────────────────────────
    let max_f = max_scroll_offset.approx_as::<f32>().unwrap_or(0.0);
    let total = max_f + track_height;
    let thumb_fraction = (track_height / total).clamp(0.05, 1.0);
    let thumb_height = (track_height * thumb_fraction)
        .max(MIN_THUMB_HEIGHT)
        .min(track_height);

    // Position: scroll_offset 0 = bottom, max = top.
    let scrollable_track = track_height - thumb_height;
    let position_fraction = scroll_offset.approx_as::<f32>().unwrap_or(0.0) / max_f;
    let thumb_top = scrollable_track.mul_add(1.0 - position_fraction, track_top);

    let thumb_rect = Rect::from_min_max(
        Pos2::new(track_left, thumb_top),
        Pos2::new(track_right, thumb_top + thumb_height),
    );

    // ── Mouse interaction ────────────────────────────────────────────────
    // Single source of truth for the hit-test rect — see
    // `scrollbar_hit_rect`'s doc.
    let hit_rect = scrollbar_hit_rect(viewport);

    let new_offset = ui.input(|i| {
        let ptr = &i.pointer;
        let primary_down = ptr.primary_down();
        let ptr_pos = ptr.interact_pos();

        if !primary_down {
            *dragging = false;
            return None;
        }

        if let Some(pos) = ptr_pos {
            // Start drag if clicking within the hit-test area.
            if !*dragging && ptr.primary_pressed() && hit_rect.contains(pos) {
                *dragging = true;
            }

            if *dragging {
                // Map pointer Y to scroll_offset.
                // Centre the thumb on the pointer position.
                let thumb_centre_y = pos.y;
                let thumb_top_y = thumb_centre_y - thumb_height / 2.0;
                let clamped_top = thumb_top_y.clamp(track_top, track_top + scrollable_track);
                let frac = if scrollable_track > 0.0 {
                    1.0 - (clamped_top - track_top) / scrollable_track
                } else {
                    0.0
                };
                let new_off = (frac * max_f).round();
                // Clamp to valid range.
                let clamped = new_off
                    .approx_as::<usize>()
                    .unwrap_or(0)
                    .min(max_scroll_offset);
                return Some(clamped);
            }
        }

        None
    });

    // ── Appearance ───────────────────────────────────────────────────────
    // `interact_pos()` lags `latest_pos()` by one frame on window-exit
    // (egui's documented `Event::PointerGone` behavior — `latest_pos` clears
    // immediately, `interact_pos` not until the next frame). Fold in
    // `pointer_in_window` (`latest_pos().is_some()`) so the PAINTED alpha and
    // the returned hover state both use the SAME same-frame-corrected signal.
    // Sourcing the paint and the damage decision (see the call site's
    // `scrollbar_damage_decision`) from one consistent signal is what keeps
    // the thumb's hover alpha from getting stuck one frame on window-exit —
    // mirroring how the command-block gutter drives both its tint and
    // its damage from the single non-lagged `view_state.mouse_position`.
    let effectively_hovered = ui.input(|i| {
        i.pointer.latest_pos().is_some()
            && i.pointer
                .interact_pos()
                .is_some_and(|pos| hit_rect.contains(pos))
    });
    let alpha = if *dragging {
        220
    } else if effectively_hovered {
        200
    } else {
        150
    };
    let color = Color32::from_rgba_premultiplied(200, 200, 200, alpha);
    let rounding = SCROLLBAR_WIDTH / 2.0;

    painter.rect_filled(thumb_rect, rounding, color);

    ScrollbarOutcome {
        new_offset,
        rendered: true,
        hovered: effectively_hovered,
        hit_rect: Some(hit_rect),
        thumb_rect: Some(thumb_rect),
    }
}

/// Decide whether the command-block gutter's hover-tint state changed
/// enough to need a repaint, and what the new cached hover state should be.
///
/// This is the pure decision logic factored out of the gutter hover block
/// so it is unit-testable without a live `egui::Ui`/`Context`.
///
/// `hovered` is the raw `Response::hovered()` for this frame's gutter
/// interact region. `pointer_in_window` is whether the pointer currently
/// has *any* position in this window
/// (`PointerState::latest_pos().is_some()`). `was_hovering` is the cached
/// state from the previous frame (`ViewState::pointer_in_gutter_last_frame`
/// or equivalent).
///
/// `hovered()` is keyed off egui's `interact_pos()`, which lags
/// `latest_pos()` by one frame specifically when the pointer leaves the OS
/// window (egui's own documented behavior around `Event::PointerGone`:
/// `latest_pos` clears to `None` immediately, but `interact_pos` is not
/// cleared until the next frame). A naive `hovered != was_hovering` edge
/// check would therefore read stale-`true` on the exact frame the pointer
/// leaves the window, evaluate `true != true` = no change, and fail to
/// schedule the very repaint needed to observe the real (cleared) state on
/// a later frame -- since nothing else is guaranteed to wake a frame,
/// the hover tint could get stuck indefinitely. Folding in
/// `pointer_in_window` (cleared same-frame on window-exit) closes that gap:
/// a pointer that has left the window is treated as "not hovering"
/// immediately, without waiting for `interact_pos()`'s one-frame lag to
/// catch up.
///
/// Returns `(needs_repaint, new_cached_state)`.
const fn gutter_hover_repaint_decision(
    hovered: bool,
    pointer_in_window: bool,
    was_hovering: bool,
) -> (bool, bool) {
    let effectively_hovered = hovered && pointer_in_window;
    (effectively_hovered != was_hovering, effectively_hovered)
}

/// Snapshot of the scrollbar's render-visibility + effective-hover state for
/// a single frame, used by [`scrollbar_damage_decision`].
///
/// Bundled into a named struct (rather than passed as loose bool
/// parameters) both reads more clearly at the two call sites (this frame's
/// observed state vs. the previous frame's cached state) and keeps
/// `scrollbar_damage_decision` under clippy's bool-parameter-count limit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ScrollbarDamageState {
    /// Whether the thumb was rendered (shown) this frame.
    pub(super) rendered: bool,
    /// Whether the thumb was hovered this frame. MUST already fold in
    /// `pointer_in_window` (`hovered && latest_pos().is_some()`) to avoid
    /// the `interact_pos()` one-frame window-exit lag that the gutter
    /// hover also guards against.
    pub(super) effectively_hovered: bool,
    /// The thumb rect painted this frame, `None` when not rendered.
    pub(super) thumb: Option<egui::Rect>,
}

/// What the scrollbar thumb's change since the previous frame needs presented,
/// decided by [`scrollbar_damage_decision`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum ScrollbarDamage {
    /// Nothing the thumb paints changed.
    Unchanged,
    /// Only the thumb's own rect changed (it moved or resized while shown both
    /// frames, with its hover state the same): the pixels that changed lie
    /// within `old` and `new`.
    ThumbMoved { old: egui::Rect, new: egui::Rect },
    /// The thumb appeared, vanished or changed alpha, or a rect needed to
    /// bound a move is missing: present everything.
    Full,
}

/// Decide what the scrollbar's change needs presented this frame, given this
/// frame's observed [`ScrollbarDamageState`] and the previous frame's cached
/// state. Any change also needs a repaint scheduled, since nothing else is
/// guaranteed to wake a frame.
///
/// A thumb that moves or resizes while shown both frames, with the same hover
/// state (for example a scrolled-back view that keeps its rows while output
/// grows the scrollback), changes pixels only inside its old and its new
/// rect: the rows and their damage are unchanged, yet the old thumb pixels
/// must be erased and the new ones drawn. That is bounded damage
/// (`ThumbMoved`); the caller converts both rects to framebuffer pixels with
/// the same transform the gutter and progress-bar damage use, and falls back
/// to `Full` when either does not convert.
///
/// A rendered->not-rendered transition, a not-rendered->rendered one and a
/// hover-alpha change stay `Full`. Their extent is also the thumb's rect, but
/// they are the pointer-exit and drag-release paths whose full clear is what
/// keeps a ghosted thumb from being left behind, and bounding them is left to
/// a change that can pixel-check those paths.
fn scrollbar_damage_decision(
    current: ScrollbarDamageState,
    previous: ScrollbarDamageState,
) -> ScrollbarDamage {
    let visibility_changed = current.rendered != previous.rendered;
    let hover_changed =
        current.rendered && (current.effectively_hovered != previous.effectively_hovered);
    if visibility_changed || hover_changed {
        return ScrollbarDamage::Full;
    }
    if !current.rendered || current.thumb == previous.thumb {
        return ScrollbarDamage::Unchanged;
    }
    match (previous.thumb, current.thumb) {
        (Some(old), Some(new)) => ScrollbarDamage::ThumbMoved { old, new },
        // Rendered, yet a frame has no rect: the extent cannot be bounded.
        _ => ScrollbarDamage::Full,
    }
}

/// Merge a thumb move into `damage`: the old and the new thumb rect, each
/// converted to framebuffer pixels by `to_damage_rect`, are added to the
/// pane's region damage. The scissored clear, the draw and the present all
/// read the one region, so the cells under the old thumb are redrawn and the
/// new thumb is painted over them. A rect that does not convert makes the
/// pane `Full`, as [`merge_region_damage`] does for any unprovable bound.
fn merge_thumb_move_damage(
    damage: crate::gui::renderer::PaneFrameDamage,
    old: egui::Rect,
    new: egui::Rect,
    to_damage_rect: impl Fn(egui::Rect) -> Option<crate::gui::renderer::PaneDamageRect>,
) -> crate::gui::renderer::PaneFrameDamage {
    let with_old = merge_region_damage(damage, to_damage_rect(old));
    merge_region_damage(with_old, to_damage_rect(new))
}

/// Duration of the visual bell flash overlay.
const BELL_FLASH_DURATION: Duration = Duration::from_millis(150);

/// Maximum alpha for the bell flash overlay (0–255).
const BELL_FLASH_MAX_ALPHA: u8 = 60;

/// Steady-state alpha for the persistent bell overlay shown when the
/// window is unfocused and a bell has fired (0–255).
const BELL_PERSISTENT_ALPHA: u8 = 30;

/// Outcome of evaluating whether a visual bell overlay should still be
/// shown, computed by the pure [`bell_flash_outcome`] decision function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BellFlashOutcome {
    /// Window is unfocused: paint a persistent, non-fading overlay at the
    /// given alpha and keep `bell_since` set. Self-heals (re-evaluated as
    /// `Fading`/`Cleared`) the moment the window is next found focused.
    Persistent { alpha: u8 },
    /// Window is focused and the flash duration has not yet elapsed: paint
    /// a fading overlay at the given alpha and keep `bell_since` set so the
    /// fade continues next frame.
    Fading { alpha: u8 },
    /// Window is focused and the flash duration has elapsed: clear
    /// `bell_since`, nothing more to paint.
    Cleared,
}

/// Pure mapping from a [`BellFlashOutcome`] to the repaint delay
/// [`paint_bell_flash`] needs, factored out so the
/// delay-selection logic is unit-testable without a live `egui::Ui` — see
/// [`paint_bell_flash`]'s doc for why the delay is returned rather than
/// requested on the `Context` directly.
const fn bell_flash_repaint_delay(outcome: BellFlashOutcome) -> Option<std::time::Duration> {
    match outcome {
        BellFlashOutcome::Fading { .. } => Some(std::time::Duration::from_millis(16)),
        BellFlashOutcome::Persistent { .. } | BellFlashOutcome::Cleared => None,
    }
}

/// Pure decision logic for [`paint_bell_flash`], factored out so it is
/// unit-testable without a live `egui::Ui`/`Context`.
///
/// `window_focused` must be the OS window's *current* focus state — see the
/// caller-discipline note on [`paint_bell_flash`] for why this must never be
/// a per-pane cached flag.
fn bell_flash_outcome(window_focused: bool, elapsed: Duration) -> BellFlashOutcome {
    if !window_focused {
        return BellFlashOutcome::Persistent {
            alpha: BELL_PERSISTENT_ALPHA,
        };
    }

    // Focused: if the flash duration has elapsed the bell either fired
    // while unfocused (the user just alt-tabbed back) or the fade-out
    // already completed — either way, clear immediately.
    if elapsed >= BELL_FLASH_DURATION {
        return BellFlashOutcome::Cleared;
    }

    // Linear fade from BELL_FLASH_MAX_ALPHA → 0 over the flash duration.
    let progress = elapsed.as_secs_f32() / BELL_FLASH_DURATION.as_secs_f32();
    let alpha_f = f32::from(BELL_FLASH_MAX_ALPHA) * (1.0 - progress);
    let alpha: u8 = alpha_f.approx_as::<u8>().unwrap_or(0);
    BellFlashOutcome::Fading { alpha }
}

/// The premultiplied overlay colour for one frame of the visual bell.
///
/// A [`ColorSetting::Fixed`] colour tints the flash; each channel is scaled
/// by `alpha / 255` with integer division (truncating), which is exact at
/// the alpha extremes. [`ColorSetting::Default`] and
/// [`ColorSetting::Dynamic`] keep the white flash.
fn bell_overlay_color(setting: ColorSetting, alpha: u8) -> Color32 {
    match setting {
        ColorSetting::Fixed((r, g, b)) => {
            let scale = |channel: u8| -> u8 {
                let scaled = u16::from(channel) * u16::from(alpha) / 255;
                u8::try_from(scaled).unwrap_or(u8::MAX)
            };
            Color32::from_rgba_premultiplied(scale(r), scale(g), scale(b), alpha)
        }
        ColorSetting::Default | ColorSetting::Dynamic => {
            Color32::from_rgba_premultiplied(alpha, alpha, alpha, alpha)
        }
    }
}

/// Paint a semi-transparent overlay for the visual bell (white unless the
/// application set a colour, see [`bell_overlay_color`]).
///
/// **Focused window:** a brief flash that fades from [`BELL_FLASH_MAX_ALPHA`]
/// to 0 over [`BELL_FLASH_DURATION`] milliseconds. Once elapsed,
/// `view_state.bell_since` is cleared.
///
/// **Unfocused window:** a persistent subtle overlay at
/// [`BELL_PERSISTENT_ALPHA`] that remains until the window regains focus.
/// When focus returns the flash duration will have long since elapsed, so
/// `bell_since` is cleared on the first focused frame (no fade).
///
/// Focus is read live from `ui.ctx().input(|i| i.focused)` every frame
/// rather than from any per-pane cached flag. This function runs for every
/// rendered pane (active or not, in the active tab or a background one), so
/// the focus check must reflect the OS window's *current* focus state
/// unconditionally -- a value that is only updated while a given pane
/// happens to be the active one would go stale for every other pane and
/// get permanently stuck on the "unfocused, non-fading, no-repaint" branch
/// below (regression fixed here: a bell firing in a background/inactive
/// pane, or a newly created split/tab that never itself received a real
/// focus transition, would flash once and then never clear).
///
/// Returns the repaint delay this call needs: `Some(16ms)`
/// while a fade is in progress (so the fade continues smoothly next frame),
/// `None` for the static persistent overlay and the cleared case. THE
/// CALLER MUST FOLD THE RETURNED DELAY INTO THE PANE'S [`PaneRenderCache`]
/// via `PaneRenderCache::request_repaint_after` — this function deliberately
/// does NOT call `ui.ctx().request_repaint_after()` itself, because that
/// would be invisible to `effective_repaint_delay`'s suppressed-pointer
/// substitution (in `freminal-windowing`) and would be silently downgraded
/// to the much longer fallback interval while the mouse is moving over
/// terminal content.
fn paint_bell_flash(
    ui: &Ui,
    terminal_rect: Rect,
    view_state: &mut ViewState,
    bell_color: ColorSetting,
) -> Option<std::time::Duration> {
    let since = view_state.bell_since?;

    let window_focused = ui.ctx().input(|i| i.focused);
    let outcome = bell_flash_outcome(window_focused, since.elapsed());
    match outcome {
        BellFlashOutcome::Persistent { alpha } => {
            // No repaint request — the overlay is static and doesn't need
            // continuous redraws while the window is in the background.
            let overlay_color = bell_overlay_color(bell_color, alpha);
            ui.painter().rect_filled(terminal_rect, 0.0, overlay_color);
        }
        BellFlashOutcome::Fading { alpha } => {
            let overlay_color = bell_overlay_color(bell_color, alpha);
            ui.painter().rect_filled(terminal_rect, 0.0, overlay_color);
        }
        BellFlashOutcome::Cleared => {
            view_state.bell_since = None;
        }
    }
    bell_flash_repaint_delay(outcome)
}

/// Context menu action produced by the right-click popup.
///
/// These actions are dispatched after `render_context_menu` returns because
/// some (e.g. Copy) need clipboard channel access that is threaded through
/// the caller.
enum ContextMenuAction {
    Copy,
    Paste,
    SelectAll,
    OpenUrl(String),
    /// Copy the URL string to the clipboard. Distinct from `Copy` (which
    /// copies the current selection) and from `OpenUrl` (which launches the
    /// browser). Surfaced only when the right-click cell is inside an
    /// OSC 8 hyperlink.
    CopyUrl(String),
    NewTerminal,
    /// Copy the output range `[start_row, end_row]` of the command block
    /// the right-click occurred inside, full-width per row.
    CopyCommandOutput {
        start_row: RowNumber,
        end_row: RowNumber,
    },
}

/// Where the context menu sends what is chosen in it.
#[derive(Clone, Copy)]
struct ContextMenuSends<'a> {
    input_tx: &'a Sender<InputEvent>,
    primary_selection: PrimarySelectionPolicy,
}

/// Render the right-click context menu when `view_state.context_menu_pos`
/// is `Some`.
///
/// The menu is drawn as an `egui::Area` at the pixel position captured when
/// the right-click occurred. Items are:
///
/// - **Copy** (enabled only when a selection exists)
/// - **Paste**
/// - **Select All**
/// - **New Terminal** (opens a new tab)
/// - **Open URL** (shown only when the right-clicked cell is inside a URL span)
///
/// When the user clicks outside the popup or picks an item, the menu closes
/// and the relevant `ViewState` fields are cleared.
///
/// Actions that require full GUI state (e.g. spawning a new tab) are pushed
/// onto `deferred_actions` so the caller can dispatch them after this returns.
fn render_context_menu(
    ui: &Ui,
    snap: &TerminalSnapshot,
    view_state: &mut ViewState,
    sends: ContextMenuSends<'_>,
    deferred_actions: &mut Vec<freminal_common::keybindings::KeyAction>,
    copied: &mut bool,
    hold: TerminalHold,
) {
    let Some(menu_pos) = view_state.context_menu_pos else {
        return;
    };

    let mut action: Option<ContextMenuAction> = None;

    let area_id = ui.scope_id().with("terminal_context_menu");

    // Always render the Area so that egui tracks its bounds and interaction
    // state. The `InnerResponse.response` gives us `clicked_elsewhere()`
    // which uses egui's own layer-aware hit testing — far more reliable
    // than manually checking `area_rect` from memory.
    let area_response =
        render_context_menu_area(ui, snap, view_state, menu_pos, area_id, &mut action, hold);

    // Choosing an entry closes the menu, and so does a click outside it.
    // egui's `clicked_elsewhere()` checks `any_click` (which fires on pointer
    // release, not press), so the opening right-click press does not dismiss
    // the menu in its own frame.
    let close = action.is_some() || area_response.response.clicked_elsewhere();

    dispatch_context_menu_action(
        action,
        ui,
        view_state,
        snap,
        sends.input_tx,
        deferred_actions,
        copied,
        sends.primary_selection,
    );

    if close {
        view_state.context_menu_cell = None;
        view_state.context_menu_pos = None;
    }
}

/// Draw the popup area with menu buttons.
///
/// Returns the outer `InnerResponse` from `Area::show()` so the caller can
/// use `response.clicked_elsewhere()` for dismiss detection.
///
/// While the terminal is held the entries are disabled, so that the keys and
/// clicks meant for what holds it do not run one of them as well.
///
/// Separated from [`render_context_menu`] to stay within the 100-line
/// function limit.
fn render_context_menu_area(
    ui: &Ui,
    snap: &TerminalSnapshot,
    view_state: &ViewState,
    menu_pos: Pos2,
    area_id: egui::Id,
    action: &mut Option<ContextMenuAction>,
    hold: TerminalHold,
) -> egui::InnerResponse<()> {
    let has_selection = view_state.selection.has_selection();

    // The right-clicked cell is stored as a logical row, so it keeps pointing
    // at the clicked text even if the menu stays open while rows are evicted.
    // Resolve it against this frame's snapshot; a cell whose row has since
    // been evicted resolves to nothing and offers no URL / command entries.
    let context_cell = view_state
        .context_menu_cell
        .and_then(|cell| cell.resolve(snap));

    // Look up whether the right-clicked cell sits inside a URL span.
    let url_under_cursor = context_cell.and_then(|cell| {
        super::coords::url_at_cell(
            cell.row,
            cell.col,
            &snap.visible_chars,
            &snap.visible_widths,
            &snap.visible_tags,
            super::coords::visible_window_start(snap),
            &snap.row_offsets,
        )
    });

    // Look up whether the right-clicked cell sits inside a completed
    // OSC 133 command block.  Returns `(start_row, end_row)` of the
    // block's output region if the click was inside a block with a
    // captured C marker and a recorded D marker.
    let command_output_range = context_cell.and_then(|cell| {
        let block = super::input::find_block_containing_row(snap, cell.row)?;
        let (start, end) = super::input::block_output_range(block, snap.row_base)?;
        // The menu action carries stable row numbers, not indices.
        Some((snap.row_number_at(start), snap.row_number_at(end)))
    });

    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(menu_pos)
        .interactable(true)
        .constrain(true)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(120.0);

                // Apply egui's menu styling so items render as borderless
                // rows (transparent until hovered) rather than boxed buttons,
                // matching the menu-bar dropdowns. egui applies this
                // automatically inside `menu_button`/`context_menu`, but this
                // popup is hand-rolled via `Area` + `Frame::popup`, so it must
                // be applied explicitly here.
                egui::containers::menu::menu_style(ui.style_mut());

                if hold != TerminalHold::Free {
                    ui.disable();
                }

                // Copy — disabled when no text is selected.
                if ui
                    .add_enabled(has_selection, egui::Button::new("Copy"))
                    .clicked()
                {
                    *action = Some(ContextMenuAction::Copy);
                }

                if ui.button("Paste").clicked() {
                    *action = Some(ContextMenuAction::Paste);
                }

                ui.separator();

                if ui.button("Select All").clicked() {
                    *action = Some(ContextMenuAction::SelectAll);
                }

                ui.separator();

                if ui.button("New Terminal").clicked() {
                    *action = Some(ContextMenuAction::NewTerminal);
                }

                // "Open URL" — only shown when the clicked cell is a URL.
                if let Some(ref url) = url_under_cursor {
                    ui.separator();
                    let label = format!("Open {}", truncate_url(url, 40));
                    // A target the allow-list would refuse is shown disabled
                    // rather than offered and silently ignored.
                    let openable = matches!(
                        crate::gui::link_open::classify_link(url),
                        crate::gui::link_open::LinkOpenDecision::Open
                    );
                    if ui.add_enabled(openable, egui::Button::new(label)).clicked() {
                        *action = Some(ContextMenuAction::OpenUrl(url.clone()));
                    }
                    if ui.button("Copy URL").clicked() {
                        *action = Some(ContextMenuAction::CopyUrl(url.clone()));
                    }
                }

                // "Copy Command Output" — only shown when the clicked
                // cell is inside a completed OSC 133 command block
                // (`OutputStart` and `CommandFinished` markers both
                // recorded).  Running and incomplete blocks suppress
                // the entry entirely.
                if let Some((start_row, end_row)) = command_output_range {
                    ui.separator();
                    if ui.button("Copy Command Output").clicked() {
                        *action = Some(ContextMenuAction::CopyCommandOutput { start_row, end_row });
                    }
                }
            });
        })
}

/// Truncate a URL for display in the context menu, keeping at most `max_len`
/// characters and appending an ellipsis if truncated.
///
/// Uses `char_indices` to find a safe byte boundary so multi-byte UTF-8
/// URLs are never split mid-character.
fn truncate_url(url: &str, max_len: usize) -> String {
    if url.chars().count() <= max_len {
        url.to_string()
    } else {
        let byte_end = url
            .char_indices()
            .nth(max_len)
            .map_or(url.len(), |(idx, _)| idx);
        let mut s = url[..byte_end].to_string();
        s.push('…');
        s
    }
}

/// Execute the action chosen from the context menu.
///
/// Separated from [`render_context_menu`] to stay within the 100-line
/// function limit.
///
/// Actions that require full GUI state (e.g. `NewTerminal`) are pushed onto
/// `deferred_actions` rather than executed directly, because this function
/// does not have access to `FreminalGui` or `TabManager`.
// The eight parameters are cohesive context-menu-dispatch state (mirrors the
// existing `too_many_arguments` allowance on `compute_command_block_hover_rows`
// above); splitting them into a struct would not meaningfully improve clarity.
#[allow(clippy::too_many_arguments)]
fn dispatch_context_menu_action(
    action: Option<ContextMenuAction>,
    ui: &Ui,
    view_state: &mut ViewState,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
    deferred_actions: &mut Vec<freminal_common::keybindings::KeyAction>,
    copied: &mut bool,
    primary_selection: PrimarySelectionPolicy,
) {
    let Some(action) = action else {
        return;
    };

    match action {
        ContextMenuAction::Copy if let Some((start, end)) = view_state.selection.normalised() => {
            if let Err(e) = input_tx.send(InputEvent::ExtractSelection {
                start_row: start.row,
                start_col: start.col,
                end_row: end.row,
                end_col: end.col,
                reflow: view_state.applied_reflow,
                shape: view_state.selection.shape,
            }) {
                error!("Context menu: failed to send ExtractSelection: {e}");
            } else {
                // Completed by a later frame's non-blocking receive.
                view_state.copy_request.begin(
                    CopyDestination::Clipboard,
                    SelectionAfterCopy::ClearIfUnchanged(view_state.selection.clone()),
                    std::time::Instant::now(),
                );
            }
        }
        ContextMenuAction::Copy => {}
        ContextMenuAction::Paste => {
            // Ask the windowing layer to read the system clipboard and inject
            // the content as an Event::Paste, which our existing handler in
            // input.rs already processes (including bracketed paste mode).
            // The read can finish a few frames later.
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        }
        ContextMenuAction::SelectAll => {
            // Select from the first visible cell to the last visible cell.
            view_state.selection.select_all(snap);
            publish_settled_selection(primary_selection, view_state, input_tx);
        }
        ContextMenuAction::OpenUrl(url) => {
            crate::gui::link_open::open_link(url);
        }
        ContextMenuAction::CopyUrl(url) => {
            ui.ctx().copy_text(url);
            *copied = true;
        }
        ContextMenuAction::NewTerminal => {
            deferred_actions.push(freminal_common::keybindings::KeyAction::NewTab);
        }
        ContextMenuAction::CopyCommandOutput { start_row, end_row } => {
            // Every row whole: the range ends at the end of its last row, which
            // may be wider than the screen.
            if let Err(e) = input_tx.send(InputEvent::ExtractSelection {
                start_row,
                start_col: 0,
                end_row,
                end_col: END_OF_ROW,
                reflow: view_state.applied_reflow,
                shape: SelectionShape::Linear,
            }) {
                error!("Context menu Copy Command Output: failed to send ExtractSelection: {e}");
            } else {
                // Completed by a later frame's non-blocking receive; the
                // selection is not part of this copy and is left alone.
                view_state.copy_request.begin(
                    CopyDestination::Clipboard,
                    SelectionAfterCopy::Keep,
                    std::time::Instant::now(),
                );
            }
        }
    }
}

/// Represents a pending GPU-side resource update that must be applied inside a
/// `PaintCallback` (which has access to the GL context).
///
/// - [`PendingGpuOp::Load`] — load or replace the resource with the given value.
/// - [`PendingGpuOp::Clear`] — destroy / reset the resource.
///
/// The outer `Option<PendingGpuOp<T>>` on the field indicates *whether* a change
/// is pending at all (`None` = no pending change this frame).
#[derive(Debug, Clone)]
pub(super) enum PendingGpuOp<T> {
    /// Load or replace the resource with this value.
    Load(T),
    /// Destroy / reset the resource.
    Clear,
}

/// GPU resources shared between the main thread (vertex building) and the
/// egui `PaintCallback` closure (draw calls).
///
/// ## Threading invariant
///
/// Despite the `Arc<Mutex<…>>` wrapper, `RenderState` is **GUI-thread-only**.
/// It is never accessed from the PTY processing thread, the OS PTY reader
/// thread, or any other background thread. The `Mutex` is not here to
/// coordinate between threads — it exists purely for **interior mutability**:
///
/// - egui's `PaintCallback` requires captures to be `Send + Sync + 'static`,
///   which forces ownership via `Arc`.
/// - The vertex-building code (before the callback fires) and the draw code
///   (inside the callback) both need `&mut` access to the same buffers.
/// - Rust cannot prove the two accesses are disjoint through an `Arc`, so
///   the `Mutex` provides the runtime `&mut` path.
///
/// In practice the lock is always uncontended: both the vertex builder and
/// the paint callback run sequentially on the GUI thread within a single
/// frame. If a second thread ever tries to lock this `Mutex`, that is a bug.
pub struct RenderState {
    pub(super) renderer: TerminalRenderer,
    pub(super) atlas: GlyphAtlas,
    /// Per-cell instanced background data (col, row, r, g, b, a per cell).
    pub(super) bg_instances: Vec<f32>,
    /// Decoration vertex data (underlines, strikethrough, cursor, selection).
    pub(super) deco_verts: Vec<f32>,
    pub(super) fg_instances: Vec<f32>,
    /// Pre-built image vertex data (one quad per unique inline image).
    pub(super) image_verts: Vec<f32>,
    /// Authoritative `(z_index, id)` draw order for the quads in
    /// `image_verts`, computed by [`build_image_verts`].
    /// `draw_images` iterates this SAME list so the vertex slab order and the
    /// draw order can never drift apart. Retained (not recomputed) on the
    /// cursor-only fast path, alongside `image_verts` and `snap_images`.
    pub(super) image_draw_order: Vec<ImageDrawEntry>,
    /// The ranges of [`Self::image_draw_order`] the three image passes draw,
    /// computed with it and retained with it.
    pub(super) image_layers: ImageLayerRanges,
    /// Snapshot image map from the last full rebuild, cloned into `RenderState`
    /// so the `PaintCallback` closure (`Send`+`Sync`) can pass it to `draw_with_verts`.
    /// The values are the snapshot's own shared images (cloning the map clones
    /// handles, not frames) and are never altered here: the frame an animated
    /// image is showing lives in [`Self::selected_pixels`].
    pub(super) snap_images: std::collections::HashMap<u64, Arc<InlineImage>>,
    /// For each animated image in [`Self::snap_images`], the pixel buffer of
    /// the frame the GUI-side playback clock selected at the last full
    /// rebuild. An image without an entry (a still image, or one whose
    /// selected frame no longer exists) shows its own `pixels`. Texture upload
    /// and [`build_image_pixel_ptrs`] both resolve an image's pixels through
    /// this map, so a frame change is seen as a changed pixel buffer exactly as
    /// before, while the shared image data stays as the snapshot built it.
    pub(super) selected_pixels: std::collections::HashMap<u64, Arc<[u8]>>,
    /// The screen [`Self::snap_images`] belongs to (the snapshot's active
    /// screen at the last full rebuild). The renderer keys its image
    /// textures by screen and id, and cursor-only frames, which never upload
    /// textures, bind the textures of this screen.
    pub(super) snap_images_screen: BufferType,
    /// The pane's colours as of the last full rebuild, which palette-indexed
    /// images in [`Self::snap_images`] resolve through at texture upload,
    /// with a generation that advances exactly when they change (see
    /// [`ImagePalette`]).
    ///
    /// Updated by the full-rebuild block alongside `snap_images` and, like
    /// it, retained for cursor-only frames (which never upload image
    /// textures). The block compares the new colours with the current ones
    /// exactly, so a rebuild that changed no colour leaves every indexed
    /// texture current.
    /// A colour change that reaches an indexed image therefore always arrives
    /// through a full rebuild: theme and resolved-colour changes already force
    /// one, and a cursor-colour change does too whenever an indexed image is
    /// visible (`indexed_image_colors_changed`).
    pub(super) image_palette: ImagePalette,
    /// The exact float range (not byte range) the cursor occupies in
    /// `deco_verts`; always the buffer's final region.  Set after every full
    /// vertex rebuild from [`build_background_instances_listed`]'s return value, and
    /// updated by every cursor-only patch, so cursor-only frames can replace
    /// just this region whatever its length (0, solid, or hollow).
    ///
    /// `None` means no rebuild has ever populated this render state: the
    /// "never built" signal, one of the genuinely
    /// global damage triggers. It is deliberately NOT inferred from
    /// `deco_verts.is_empty()`: a plain-shell pane has no underline,
    /// selection, or search quads, so a blink-off (or DECTCEM-hidden)
    /// cursor legitimately leaves `deco_verts` empty on a built pane, and
    /// reading that as "never built" turns every blink-on frame into a full
    /// rebuild and a `Full` present.
    pub(super) cursor_vert_range: Option<CursorVertRange>,
    /// Cell dimensions in physical pixels, for the instanced background shader.
    pub(super) cell_width_px: f32,
    pub(super) cell_height_px: f32,
    /// How many floats at the end of [`Self::bg_instances`] are cells drawn
    /// with a listed transparent opacity (see
    /// [`BackgroundBuild::listed_floats`]); `0` when none are. Set by the
    /// full-rebuild block with `bg_instances` and, like it, retained for
    /// cursor-only frames.
    pub(super) listed_bg_floats: usize,
    /// The opacity (0.0–1.0) the base fill is drawn with: the window's
    /// background opacity, or the opacity listed for the pane's default
    /// background colour.
    pub(super) bg_opacity: f32,
    /// The base fill: the pane's resolved default background as `[r, g, b]`
    /// in `0.0..=1.0`, or `None` when it equals the window fill's colour
    /// (nothing is drawn underneath the cells then).
    ///
    /// Set by the full-rebuild block alongside [`Self::bg_opacity`] and, like
    /// it, retained for cursor-only frames so they redraw the same fill.
    pub(super) base_fill: Option<[f32; 3]>,
    /// Background image opacity (0.0–1.0).
    pub(super) bg_image_opacity: f32,
    /// Background image fit mode.
    pub(super) bg_image_mode: freminal_common::config::BackgroundImageMode,
    /// Shared window-level post-processing renderer.
    ///
    /// All panes in the session share one `WindowPostRenderer` (via `Arc<Mutex<…>>`).
    /// When a user GLSL shader is active, this pane's `PaintCallback` renders its
    /// terminal content into the window FBO.  A window-level `PaintCallback` registered
    /// after the pane loop applies the post pass to egui's framebuffer.
    ///
    /// As with [`RenderState`], the `Arc<Mutex<…>>` here provides interior
    /// mutability for `PaintCallback` captures — not cross-thread
    /// synchronisation. `WindowPostRenderer` is only ever touched on the
    /// GUI thread.
    pub(super) window_post: Arc<Mutex<WindowPostRenderer>>,
    /// Pending background image load/clear to apply on the next `PaintCallback`.
    ///
    /// `Some(PendingGpuOp::Load(path))` → load the image at `path`.
    /// `Some(PendingGpuOp::Clear)` → clear the current image.
    /// `None` → no pending change this frame.
    pub(super) pending_bg_image: Option<PendingGpuOp<std::path::PathBuf>>,
    /// Whether this pane has a background image to draw, which is what makes
    /// its opacity and fit mode matter, or has an image operation queued.
    /// Written only by [`Self::set_pending_bg_image`] and
    /// [`Self::take_pending_bg_image`]; read by the dirty decision, which skips
    /// all image bookkeeping for a [`BackgroundImagePresence::Absent`] pane.
    pub(super) bg_image_presence: BackgroundImagePresence,
    /// Live, feature-gated render-work profile for this pane (`show()` and this pane's
    /// `PaintCallback` both feed it). Both need to reach the SAME instance --
    /// `show()` computes the raw/resolved classification and starts a
    /// fresh token every call; the paint callback finalizes it -- and
    /// `RenderState` is already the `Arc<Mutex<...>>` both share (see
    /// this struct's own threading-invariant doc above). Entirely absent
    /// from a default build.
    #[cfg(feature = "frame-profiling")]
    pub(super) live_profile: LiveRenderProfile,
    /// The window's retired-renderer queue, cloned from
    /// `window_post` at construction.
    ///
    /// `Drop` has no GL context, so [`Drop for RenderState`](#impl-Drop-for-RenderState)
    /// moves `renderer` into this queue instead of destroying it; the window
    /// drains the queue where its context is current. See
    /// `gui::renderer::retire` for the design and invariants.
    retire_queue: GlRetireQueue,
}

/// Retire this pane's GL objects when the pane's render state is discarded.
///
/// Runs when the **last** `Arc<Mutex<RenderState>>` clone is dropped. The
/// pane's paint callback captures a clone, so a renderer an in-flight paint
/// callback is still drawing through is never retired early; it is retired
/// only after the frame that used it has been painted and its callbacks
/// released. Touches no GL (see [`GlRetireQueue::retire`]).
impl Drop for RenderState {
    fn drop(&mut self) {
        self.retire_queue.retire(std::mem::take(&mut self.renderer));
    }
}

impl RenderState {
    /// What the last full rebuild left the pane drawing underneath its cells.
    pub(in crate::gui) const fn background(&self) -> PaneBackground {
        PaneBackground {
            opacity: self.bg_opacity,
            base_fill: self.base_fill,
        }
    }

    /// Clear the glyph atlas, forcing all glyphs to be re-rasterised on
    /// the next frame.
    ///
    /// Called when the font or its metrics change (family, size, DPI) so
    /// that stale glyph textures are discarded.
    pub fn clear_atlas(&mut self) {
        self.atlas.clear();
    }

    /// The atlas's layout epoch, which every clear advances, for tests that
    /// count atlas rebuilds.
    #[cfg(test)]
    pub(in crate::gui) const fn atlas_layout_epoch(&self) -> u64 {
        self.atlas.layout_epoch()
    }

    /// Where the last full rebuild put each glyph of the pane's text, as
    /// `[x, y, width, height]`, for tests of what a pane drew. The atlas
    /// coordinates are left out: they follow the order of allocation.
    #[cfg(test)]
    pub(in crate::gui) fn glyph_quads(&self) -> Vec<[f32; 4]> {
        self.fg_instances
            .as_chunks::<{ crate::gui::renderer::vertex::FG_INSTANCE_FLOATS }>()
            .0
            .iter()
            .map(|instance| [instance[0], instance[1], instance[2], instance[3]])
            .collect()
    }

    /// The background the paint callback fills the pane with, or `None` when it
    /// leaves the window's own to show, for tests of what a pane drew. Those
    /// run a real shell, which the tests have on Unix only.
    #[cfg(all(test, unix))]
    pub(in crate::gui) const fn background_fill(&self) -> Option<[f32; 3]> {
        self.base_fill
    }

    /// Schedule a background image load on the next `PaintCallback`.
    ///
    /// `path = Some(p)` → load the image at `p`.
    /// `path = None` → clear the current image.
    ///
    /// Also records the pane's image presence (`bg_image_presence`): a load is
    /// `Configured`, a clear is `Clearing` until `take_pending_bg_image`
    /// applies it. A queued clear is never `Absent`, because the texture it
    /// removes may still be on screen.
    pub fn set_pending_bg_image(&mut self, path: Option<std::path::PathBuf>) {
        self.bg_image_presence = if path.is_some() {
            BackgroundImagePresence::Configured
        } else {
            BackgroundImagePresence::Clearing
        };
        self.pending_bg_image = Some(path.map_or(PendingGpuOp::Clear, PendingGpuOp::Load));
    }

    /// Consume the queued background image operation, as the paint callback
    /// does just before it applies it to the renderer.
    ///
    /// Taking a clear settles the pane to [`BackgroundImagePresence::Absent`]:
    /// from here no texture exists and nothing is queued. A pane that is not
    /// `Clearing` is left as it is (a load, or a clear that a later load already
    /// replaced).
    pub(super) fn take_pending_bg_image(&mut self) -> Option<PendingGpuOp<std::path::PathBuf>> {
        let pending = self.pending_bg_image.take();
        if matches!(pending, Some(PendingGpuOp::Clear))
            && self.bg_image_presence == BackgroundImagePresence::Clearing
        {
            self.bg_image_presence = BackgroundImagePresence::Absent;
        }
        pending
    }
}

/// Create a new [`RenderState`] with default (empty) values.
///
/// Used when constructing new panes — each pane needs its own GPU render
/// state since `PaintCallback` closures capture the `Arc<Mutex<RenderState>>`
/// and execute asynchronously during egui's paint phase.
///
/// `window_post` is the shared window-level post-processing renderer.
/// All panes in the same session share one instance.
#[must_use]
pub fn new_render_state(window_post: Arc<Mutex<WindowPostRenderer>>) -> Arc<Mutex<RenderState>> {
    // Take the window's retire queue handle once, here, so `Drop` never has to
    // lock `window_post` (which could be held, or the pane dropped from inside
    // a lock scope).
    let retire_queue = window_post
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retire_queue();
    Arc::new(Mutex::new(RenderState {
        renderer: TerminalRenderer::new(),
        atlas: GlyphAtlas::default(),
        bg_instances: Vec::new(),
        listed_bg_floats: 0,
        deco_verts: Vec::new(),
        fg_instances: Vec::new(),
        image_verts: Vec::new(),
        image_draw_order: Vec::new(),
        image_layers: ImageLayerRanges::EMPTY,
        snap_images: std::collections::HashMap::new(),
        selected_pixels: std::collections::HashMap::new(),
        snap_images_screen: BufferType::Primary,
        image_palette: ImagePalette::default(),
        cursor_vert_range: None,
        cell_width_px: 0.0,
        cell_height_px: 0.0,
        bg_opacity: 1.0,
        base_fill: None,
        bg_image_opacity: 0.5,
        bg_image_mode: freminal_common::config::BackgroundImageMode::Cover,
        window_post,
        pending_bg_image: None,
        bg_image_presence: BackgroundImagePresence::Absent,
        #[cfg(feature = "frame-profiling")]
        live_profile: LiveRenderProfile::new(),
        retire_queue,
    }))
}

/// Emit the live render-work profile's periodic flush
/// summary, if (and only if) `profile` currently has one pending.
///
/// Two call sites in [`FreminalTerminalWidget::show`] invoke this: right
/// after `show()`'s own [`LiveRenderProfile::start`] call (which may have
/// just finalized a stale, superseded token as unpainted and crossed a
/// [`LiveRenderProfile::FLUSH_EVERY`] boundary doing so), and inside the
/// pane's `PaintCallback` right after [`LiveRenderProfile::complete`]
/// (the normal case, where the boundary is crossed by a painted
/// completion). [`LiveRenderProfile::take_flush_signal`] is the single
/// stateful, one-shot source of truth both share, so whichever call site
/// happens to run first after a crossing consumes the signal and actually
/// logs; the other observes nothing pending and logs nothing -- this
/// helper exists precisely so that "check the signal, and log if it's
/// set" is written once rather than duplicated at both call sites (and so
/// the two can never drift into logging the same boundary twice or
/// checking it with different field sets).
///
/// The line also carries real upload-byte totals: the overall
/// total, the per-buffer-category breakdown [`LiveRenderProfile::upload_totals`]
/// owns, and the per-resolved-class byte distribution
/// [`LiveRenderProfile::class_upload_totals`] owns -- dividing the latter
/// by the matching `resolved_*` count above gives an average
/// bytes-per-frame figure per class, which is the reconciliation this
/// pair of fields exists to make possible.
#[cfg(feature = "frame-profiling")]
fn maybe_log_live_render_profile_flush(
    profile: &mut LiveRenderProfile,
    pane_id: crate::gui::panes::PaneId,
) {
    if !profile.take_flush_signal() {
        return;
    }
    let uploads = profile.upload_totals();
    let class_bytes = profile.class_upload_totals();
    tracing::debug!(
        target: LiveRenderProfile::LOG_TARGET,
        pane_id = ?pane_id,
        painted = profile.painted_count(),
        unpainted = profile.unpainted_count(),
        observations = profile.observation_count(),
        raw_cursor_only = profile.raw_counts().cursor_only,
        raw_bounded = profile.raw_counts().bounded,
        raw_reevaluate_full_rebuild = profile.raw_counts().reevaluate_full_rebuild,
        resolved_reuse = profile.class_counts().reuse,
        resolved_cursor_only = profile.class_counts().cursor_only,
        resolved_bounded = profile.class_counts().bounded,
        resolved_full = profile.class_counts().full,
        changed_row_histogram = ?profile.row_bucket_counts(),
        upload_bytes_total = uploads.total(),
        upload_bytes_background_instance_vbo = uploads.background_instance_vbo_bytes,
        upload_bytes_foreground_instance_vbo = uploads.foreground_instance_vbo_bytes,
        upload_bytes_decoration_vbo = uploads.decoration_vbo_bytes,
        upload_bytes_image_vertex_vbo = uploads.image_vertex_vbo_bytes,
        upload_bytes_background_quad_vbo = uploads.background_quad_vbo_bytes,
        upload_bytes_image_texture = uploads.image_texture_bytes,
        upload_bytes_atlas_full = uploads.atlas_full_bytes,
        upload_bytes_atlas_subrect = uploads.atlas_subrect_bytes,
        upload_bytes_by_class_reuse = class_bytes.reuse,
        upload_bytes_by_class_cursor_only = class_bytes.cursor_only,
        upload_bytes_by_class_bounded = class_bytes.bounded,
        upload_bytes_by_class_full = class_bytes.full,
        "live render-work profile: cumulative raw \
         VertexRebuild decisions vs. resolved render-work class, the \
         changed-row histogram, and real per-buffer-category and \
         per-resolved-class upload-byte totals, for this pane since its \
         RenderState was created -- flushed every \
         LiveRenderProfile::FLUSH_EVERY finalized observations, whichever \
         of `start`'s stale-token sweep or the paint callback's \
         `complete` happened to cross the boundary"
    );
}

/// Which rebuild branch a frame took, as the paint callback sees it: the
/// cursor-only upload, or anything else.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RebuildBranch {
    /// Only the cursor quad was rebuilt; the foreground is the last upload's.
    CursorOnly,
    /// The foreground was rebuilt or reused through the ordinary path.
    Other,
}

/// Per-pane dirty-tracking cache for the terminal render pipeline.
///
/// Each pane needs its own set of "previous frame" state to support
/// incremental rendering optimisations (cursor-only fast path, content
/// change detection via `Arc::ptr_eq`, theme/selection/blink tracking).
///
/// This struct is stored on [`Pane`](super::super::panes::Pane) alongside
/// the per-pane `Arc<Mutex<RenderState>>`.
// Bools are inherently boolean dirty-tracking flags (cursor blink on/off,
// cursor shown/hidden, text blink visible, overlay open) — enums would add
// noise without improving clarity.
#[allow(clippy::struct_excessive_bools)]
pub struct PaneRenderCache {
    /// Mouse state from the most recently rendered frame.
    pub(super) previous_mouse_state: Option<PreviousMouseState>,
    /// Last scroll amount processed.
    pub(super) previous_scroll_amount: f32,
    /// The effective cursor blink phase from the most recently rendered
    /// frame (already pinned to `On` for a non-focused cursor, as
    /// `evaluate_frame_dirty_state` returns it).
    pub(super) previous_cursor_blink_phase: CursorBlinkPhase,
    /// The cursor's pane/window focus from the most recently rendered frame.
    /// A non-`Focused` -> `Focused` transition re-anchors the blink clock so
    /// the regained cursor starts in its visible half (see
    /// [`blink_anchor_action`](super::cursor_blink)). Initialised to `Focused`
    /// so the first frame never counts as a regain: a freshly-created pane is anchored by the
    /// activation reset (`cursor_blink_reset_pending`) instead.
    pub(super) previous_cursor_focus: CursorFocus,
    /// Cursor position from the most recently rendered frame.
    pub(super) previous_cursor_pos: freminal_common::buffer_states::cursor::CursorPos,
    /// The pixel rect of the cursor quad on screen after the most recently
    /// drawn frame, or `None` when that frame drew no cursor (hidden, or a
    /// blinking cursor in its off phase). Advances only on a drawn frame, never
    /// on `skip_draw`, and is the extent the *next* frame must repaint when the
    /// cursor moves or disappears.
    pub(super) previous_cursor_quad: Option<CursorQuadRect>,
    /// The unclamped top-left of the cursor's own cell as of the last frame
    /// that drew one; see [`DrawnCursor::origin`].
    pub(super) previous_cursor_origin: Option<(f32, f32)>,
    /// How the cursor was drawn in the most recently rendered frame
    /// (visibility and focus-driven shape together: a hidden-to-hollow or
    /// solid-to-hollow switch is a change even when the cursor did not move).
    pub(super) previous_cursor_appearance: CursorAppearance,
    /// Cursor color override from the most recently rendered frame.
    pub(super) previous_cursor_colors: CursorColors,
    /// The main cursor's text recolouring after the most recently drawn frame:
    /// exactly what the foreground instances on screen were built with for the
    /// cell under the cursor, `None` when no text was recoloured. Advances with
    /// the extra cursors' baseline, so a frame that did not redraw the cursor
    /// tail leaves it describing what is still on screen.
    pub(super) previous_cursor_text: Option<CursorTextRecolour>,
    /// The extra cursors on screen after the most recently drawn frame: the
    /// snapshot allocation, how they were drawn, and one rect per drawn run.
    /// Advances with the other cursor baselines, only on a frame that drew.
    pub(super) previous_extra_cursors: ExtraCursorBaseline,
    /// The `visible_chars` arc from the last full vertex rebuild.
    ///
    /// This is **not** the primary content-change signal
    /// any more — that is [`Self::last_rendered_row_epochs`]. Its one
    /// surviving use is the selection auto-clear's confirmation comparison
    /// in `frame_dirty.rs`: a byte-value comparison against
    /// `snap.visible_chars` that deliberately stays chars-only (not
    /// epoch-based), so an SGR-only repaint (a program redrawing identical
    /// text in a different colour) does not clear the user's selection. See
    /// that call site's comment for the full rationale.
    pub(super) last_rendered_visible: Option<Arc<Vec<TChar>>>,
    /// The newest reflow generation the last full vertex rebuild's snapshot
    /// carried, recorded wherever [`Self::last_rendered_visible`] is.
    ///
    /// A snapshot whose generation differs has had its rows re-wrapped since
    /// this pane last drew: its visible text moved, and the selection was
    /// translated to follow it. The selection auto-clear in `frame_dirty.rs`
    /// reads it to tell that apart from the text being rewritten.
    pub(super) last_rendered_reflow: ReflowGeneration,
    /// Per-row content epochs from the last full vertex rebuild, parallel to
    /// [`freminal_terminal_emulator::snapshot::TerminalSnapshot::row_epochs`].
    ///
    /// This is the baseline `diff_row_epochs` (`frame_dirty.rs`) diffs the
    /// current frame's epochs against to compute
    /// [`super::frame_dirty::ChangedRows`] — the primary content-change
    /// signal. It replaces the two `Arc::ptr_eq` tests
    /// that used to run against `last_rendered_visible` and the
    /// now-deleted `last_rendered_line_widths`: the epoch already folds in
    /// merged characters, merged format tags, and each row's `LineWidth`,
    /// so a separate line-width pointer test has nothing left to catch.
    pub(super) last_rendered_row_epochs: Option<Arc<[u64]>>,
    /// Progress in rebuilding rows the glyph atlas had no room for.
    pub(super) atlas_shortfall: AtlasShortfall,
    /// Theme from the last full vertex rebuild.  When this changes,
    /// we must force a full rebuild so foreground/background vertex colors
    /// are re-resolved against the new palette.
    pub(super) previous_theme: Option<SharedTheme>,
    /// The `Arc<ResolvedColors>` from the last full vertex rebuild.  The PTY
    /// side keeps the same `Arc` until a content colour (OSC 4 palette, OSC
    /// 10/11/17/19 dynamic colour, or a theme change) actually changes, so a
    /// pointer inequality means every baked vertex colour of this pane is
    /// stale and a full rebuild is required.  `None` before the first
    /// rebuild or after [`Self::invalidate_theme_cache`].
    pub(super) previous_resolved_colors: Option<Arc<ResolvedColors>>,
    /// The resolved transparent background colours from the last full vertex
    /// rebuild.  Each cell's alpha is baked per instance from this list, so
    /// any difference means every cell of this pane is stale and a full
    /// rebuild is required.  `None` before the first rebuild or after
    /// [`Self::invalidate_theme_cache`].
    pub(super) previous_transparent_background_colors: Option<TransparentBackgroundColors>,
    /// The DECSCNM display mode from the last full vertex rebuild.  The mode
    /// is composed into every baked vertex colour (`effective_fg` /
    /// `effective_bg`), so a change means every vertex of this pane is stale
    /// and a full rebuild is required.  `None` before the first rebuild or
    /// after [`Self::invalidate_theme_cache`].
    pub(super) previous_screen_inversion: Option<ScreenInversion>,
    /// The window fill from the last full vertex rebuild. The rebuild is what
    /// decides the base fill from it (`RenderState::base_fill` and
    /// `RenderState::bg_opacity`), so a change requires a full rebuild even
    /// when no vertex depends on it.  `None` before the first rebuild or
    /// after [`Self::invalidate_theme_cache`].
    pub(super) previous_window_fill: Option<WindowFill>,
    /// The background image's opacity and fit mode from the last full vertex
    /// rebuild -- the values [`RenderState::bg_image_opacity`] and
    /// [`RenderState::bg_image_mode`] currently hold, which only a rebuild
    /// refreshes. A difference means the renderer is drawing a stale style, so
    /// the pane must rebuild (and repaint) even when nothing else changed.
    /// `None` before the first rebuild.
    pub(super) previous_bg_image: Option<BackgroundImageStyle>,
    /// What the command-block gutter strip and duration labels were drawn with
    /// on the last frame this pane ran `show`. They are painted by the plain
    /// egui painter outside the vertex buffers, so a config change to either
    /// is invisible to every content signal; a difference here damages the
    /// pane's own rect. `None` before the first frame.
    pub(super) previous_command_block_overlay_style: Option<CommandBlockOverlayStyle>,
    /// The normalised selection from the last full vertex rebuild, used to
    /// detect selection changes that require a full rebuild. Logical row
    /// numbers, so it is stable across eviction and scrolling.
    pub(super) previous_selection: Option<(LogicalCell, LogicalCell)>,
    /// The selection in snapshot-row space at the last full vertex rebuild:
    /// `(start_col, start_row, end_col, end_row)` relative to the flattened
    /// window, as `DirtyTrackingOutcome::screen_selection` reports it.
    ///
    /// [`Self::previous_selection`] is stable under eviction, so it cannot
    /// notice a selection that stayed attached to its text while the window
    /// slid beneath it and the highlight therefore moved on screen. Comparing
    /// this window-relative form can. Updated in lockstep with
    /// [`Self::previous_selection`] and reset everywhere it is.
    pub(super) previous_screen_selection: Option<(usize, usize, usize, usize)>,
    /// The screen-row span (inclusive, `(min, max)`) the selection occupied
    /// at the last full vertex rebuild, in **screen**-row space, not
    /// logical-row space.
    ///
    /// [`Self::previous_selection`] holds logical row numbers and
    /// `DirtyTrackingOutcome::screen_selection` is snapshot-row space, so a
    /// bounded-damage union built by naively comparing the two would be
    /// comparing coordinates from two different spaces. Translating the old
    /// selection with *this* frame's `win_start` is also wrong whenever the
    /// window moved between frames — new output pushing rows into
    /// scrollback moves the window without setting `scroll_changed`, so
    /// there is no reliable signal that the translation would even need
    /// correcting.  The question a bounded-damage rebuild must answer is
    /// "where on screen was the old highlight painted", which is inherently
    /// a screen-space question — so the answer is stored in screen space
    /// once, here, and needs no translation and no window-movement guard
    /// when read back.
    ///
    /// Updated in lockstep with [`Self::previous_selection`] — see that
    /// field's call site in `show()` — so it only advances on a frame that
    /// actually ran the full rebuild body; a frame that reused the previous
    /// frame's vertices unchanged leaves both fields alone. Reset to `None`
    /// everywhere [`Self::previous_selection`] is reset to `None`, so the
    /// two fields can never disagree about whether a previous selection was
    /// recorded at all.
    pub(super) previous_selection_screen_rows: Option<(usize, usize)>,
    /// Text blink slow-visibility from the most recently rendered frame.
    pub(super) previous_text_blink_slow_visible: bool,
    /// Text blink fast-visibility from the most recently rendered frame.
    pub(super) previous_text_blink_fast_visible: bool,
    /// What held terminal input back on the previous frame, before its
    /// one-frame tail: an open overlay (modal dialog or dropdown menu) or an
    /// active pane-border drag-to-resize.
    ///
    /// Held for one extra frame so the click that dismisses a menu, or
    /// releases a divider, does not reach the terminal on the frame the
    /// cause goes away. An overlay that closes holds that frame alone, and
    /// leaves nothing here.
    ///
    /// A pane that was in a background tab keeps the value from the last
    /// frame it was shown, so its first frame back may hold input back for
    /// one frame, the same as its pointer and normal key input.
    previous_live_suppression: InputSuppression,
    /// The egui frame the pane was last drawn in. See
    /// [`Self::note_drawn_in`].
    drawn_in_frame: Option<u64>,
    /// The button press that left hints mode, while it lasts.
    hints_dismissal: PointerDismissal,
    /// Whether terminal input was held back on the most recent frame `show`
    /// ran, as `show` decided it (including the one-frame tail).
    ///
    /// Written only by [`Self::advance_input_suppression`] and
    /// [`Self::hold_input_for_this_frame`]. The raw-key drain runs after
    /// `show`, by which point the latch above already describes the current
    /// frame, so it reads this instead of recomputing the decision.
    input_suppression: InputSuppression,
    /// Whether one of the pane's own surfaces was open when the most recent
    /// `show` took the frame's input.
    ///
    /// Written by every `show`. The raw-key drain runs after `show`, which may
    /// have closed the surface, so the pane's `ViewState` alone no longer says
    /// who had the keyboard.
    surfaces_at_input: OwnSurfaces,
    /// Fingerprint of the search-highlight state from the most recently
    /// rendered frame (see `SearchState::render_epoch`).
    pub(super) previous_search_epoch: u64,
    /// The terminal cell `(col, row)` the mouse was hovering over in the
    /// previous frame.
    pub(super) previous_hover_cell: Option<(usize, usize)>,
    /// The command-block hover-tint row range from the previous frame,
    /// compared against this frame's [`super::frame_dirty::DirtyTrackingOutcome::command_block_hover_rows`]
    /// to detect a hover change (different range, or appearing/disappearing),
    /// which forces a vertex rebuild so the tint is baked into the
    /// background VBO.
    ///
    /// Despite its name, this is already **screen**-row space:
    /// [`super::frame_dirty::compute_command_block_hover_rows`]'s final step
    /// calls `FoldLayout::rendered_to_screen` before returning. So unlike
    /// selection -- whose [`Self::previous_selection`] is in logical-row space and
    /// needed a dedicated screen-space companion -- this field is unioned
    /// straight into [`build_bounded_damage`] with no conversion and no
    /// second field.
    pub(super) previous_command_block_hover_rows: Option<(usize, usize)>,
    /// Cached URL from the most recent URL hover lookup.
    pub(super) cached_hovered_url: Option<Arc<Url>>,
    /// Pointer identity of the `visible_chars` `Arc` used for the last URL
    /// hover lookup.
    pub(super) hover_snap_ptr: usize,
    /// The `row_epochs` `Arc` this pane observed on the previous frame
    ///
    /// The PTY thread only publishes a new `Arc<TerminalSnapshot>` when real
    /// output arrives (~a few times/sec under a settled full-screen TUI), but
    /// the GUI reads the currently-published snapshot on *every* frame
    /// (~60fps). Comparing the current `row_epochs` `Arc` against this field
    /// tells us whether *this* frame is the first observation of a
    /// genuinely-new snapshot. It gates the content-driven 16ms repaint
    /// scheduling in `app_impl` so an already-drawn snapshot does not
    /// perpetually re-arm a 60fps wake for pixels that are not changing.
    ///
    /// This used to compare `visible_chars` `Arc` pointers instead. It
    /// now uses `row_epochs` because the pointer test reported
    /// "new" for a byte-identical re-flatten in a fresh `Arc` — a cursor-blink
    /// repaint, for example, allocates a fresh `Arc<Vec<TChar>>` with
    /// unchanged bytes — which re-armed a 16ms wake for pixels that were not
    /// changing. Comparing epochs suppresses that too: two `Arc`s with
    /// content-equal `row_epochs` are treated as the same observation even
    /// when they are different allocations.
    ///
    /// A skipped (`skip_draw`) frame does not corrupt this baseline: repaint
    /// *scheduling* is not the vertex-rebuild trigger. The rebuild decision
    /// uses [`Self::last_rendered_row_epochs`], which only advances on an
    /// actual full rebuild, so a skipped frame updating this field cannot
    /// cause a change to be lost — every `build_snapshot` is independently
    /// paired with its own `request_repaint_after` (see the comment at this
    /// field's call site in `app_impl.rs`).
    ///
    /// Distinct from [`Self::last_rendered_row_epochs`], which tracks the last
    /// *full rebuild* (conditionally updated inside the render path); this
    /// tracks the last *observation* (updated unconditionally every frame,
    /// before the widget draws). An owned `Arc` (not a bare address) is stored
    /// to avoid the ABA hazard of a freed allocation reusing an old address.
    pub(super) last_observed_row_epochs: Option<Arc<[u64]>>,
    /// Per-pane shaping cache for text layout.
    pub(crate) shaping_cache: crate::gui::shaping::ShapingCache,
    /// The ligature mode the pane's rows were last shaped in, `None` before
    /// the first frame. See [`Self::follow_ligature_mode`].
    shaped_ligatures: Option<LigatureShaping>,
    /// Whether the user is currently dragging the scrollbar thumb.
    pub(super) scrollbar_dragging: bool,
    /// Whether the pointer was over the command-block gutter hit zone on the
    /// previous frame.  Used to request one extra repaint on the frame the
    /// pointer leaves the gutter so the hover-tint clearing frame is drawn.
    pub(super) pointer_in_gutter_last_frame: bool,
    /// Whether the scrollbar thumb was hovered on the previous frame (using
    /// the `hovered && pointer_in_window` shape to avoid the
    /// `interact_pos()` one-frame window-exit lag). Drives a one-frame
    /// hover-alpha clearing repaint + Full damage, since the thumb is painted
    /// on the plain egui painter outside the per-pane VBO damage tracking.
    pub(super) scrollbar_was_hovered_last_frame: bool,
    /// Whether the scrollbar thumb was rendered at all on the previous frame.
    /// A rendered->not-rendered transition (e.g. scrolled to bottom) must
    /// force one Full clear to erase the previously-painted thumb pixels; a
    /// hover-only latch misses the common visible-but-unhovered vanish case.
    pub(super) scrollbar_was_rendered_last_frame: bool,
    /// The scrollbar thumb rect painted on the previous frame (`None` when it
    /// was not rendered). A thumb that moves while the rows stay put leaves
    /// the per-pane damage empty, so the move itself must force the repaint.
    pub(super) scrollbar_thumb_last_frame: Option<egui::Rect>,
    /// Terminal width (columns) from the last full vertex rebuild.  When this
    /// changes (window resize), the cell-instance VBOs still contain vertices
    /// for the old column count; drawing them into a smaller viewport leaves
    /// stale glyph slivers in the right-edge slop region.  We force a full
    /// rebuild whenever the dimensions change.
    pub(super) previous_term_width: usize,
    /// Terminal height (rows) from the last full vertex rebuild.  See
    /// `previous_term_width` for rationale.
    pub(super) previous_term_height: usize,
    /// Hash of the sorted fold-range list from the last full vertex rebuild.
    ///
    /// When the user folds or unfolds a command block, the rendered row
    /// layout shifts (folded ranges collapse to a single placeholder row).
    /// The cached vertex buffers still encode the *previous* layout, so we
    /// must force a full rebuild when this epoch changes.
    pub(super) previous_fold_epoch: u64,
    /// Per-frame list of fold-placeholder click targets in window/logical
    /// pixel coordinates, paired with the `CommandBlockId` to unfold when
    /// the user clicks them.
    ///
    /// Rebuilt every frame inside the render path (cheap — at most one
    /// entry per folded block) and consumed by [`super::input::write_input_to_terminal`]
    /// to convert clicks on placeholder rows into `view_state.unfold()`
    /// calls.  Empty when no folds are active.
    pub(super) placeholder_hit_rects: Vec<(
        Rect,
        freminal_common::buffer_states::command_block::CommandBlockId,
    )>,
    /// Pointer identity of each visible image's *selected-frame* pixel
    /// buffer, as of the last full vertex rebuild.
    ///
    /// Maps image (screen and id) -> `Arc::as_ptr(..).addr()` of whichever `Arc<[u8]>`
    /// was uploaded to the GPU (root `pixels` for still images, the
    /// GUI-selected animation frame for animated images — see
    /// `build_image_pixel_ptrs`). A store-only pixel mutation that changes no
    /// cell and no `run_mode` (e.g. a Kitty `a=c` animation compose) still swaps in a new `Arc` for the affected frame, so
    /// comparing this map against the current snapshot's pixel pointers
    /// detects the change and forces a full rebuild + texture re-upload even
    /// though `content_changed`/`image_frame_changed` stay false.
    pub(super) last_rendered_image_pixel_ptrs: std::collections::HashMap<ImageKey, usize>,
    /// The cursor and cursor-text colours that the last full rebuild resolved
    /// palette-indexed images against, or `None` before the first rebuild (and
    /// after [`Self::invalidate_content`]).
    ///
    /// Recorded only by the full-rebuild block, never by the cursor-only path:
    /// the cursor-only path advances `previous_cursor_colors` every
    /// frame, so comparing against that would lose the difference between the
    /// colours the image texture was last uploaded under and the colours now.
    /// Compared in `evaluate_frame_dirty_state` to decide whether a visible
    /// indexed image has gone stale.
    pub(super) last_rebuild_cursor_colors: Option<CursorImageColors>,
    /// Damage report for the frame just rendered.
    ///
    /// Records which render path this pane took, so the per-window
    /// aggregation in `app_impl` can decide whether the whole frame was a
    /// pure cursor-only update (skip-clear + partial present) or must clear
    /// and present fully. See [`PaneFrameDamage`] for the three cases. Any
    /// pane with a visible cursor -- the active pane's solid one or an
    /// inactive pane's hollow one -- can produce a cursor rect when only its
    /// cursor changed; a pane whose content and cursor are both unchanged
    /// reports [`PaneFrameDamage::Unchanged`] and never forces a full frame.
    ///
    /// Set every frame by [`FreminalTerminalWidget::show`].
    ///
    /// [`PaneFrameDamage`]: crate::gui::renderer::PaneFrameDamage
    /// [`PaneFrameDamage::Unchanged`]: crate::gui::renderer::PaneFrameDamage::Unchanged
    pub(crate) last_frame_cursor_damage: crate::gui::renderer::PaneFrameDamage,
    /// Which rebuild branch the last frame took. Unlike
    /// [`Self::last_frame_cursor_damage`], later merges never change it, so
    /// it says what the paint callback uploads when the damage was widened
    /// after the cursor-only decision. Recorded for tests only.
    #[cfg(test)]
    pub(crate) last_frame_rebuild_branch: RebuildBranch,
    /// Repaint delay this pane's `show()` needs, folded to the shortest across
    /// every in-frame requester. Drained by `central_body` after `show()`
    /// returns and folded into `shortest_repaint_delay`, so the need is visible
    /// in `App::take_terminal_requested_delay`. Requesting a
    /// repaint directly on the `Context` here would be invisible to
    /// `effective_repaint_delay`'s suppressed-pointer substitution and would be
    /// silently downgraded to the fallback interval.
    pub(crate) pending_repaint_delay: Option<std::time::Duration>,
    /// Where this pane drew the prompt for files held over it, and what of the
    /// screen that changed this frame. Noted on every frame by
    /// [`FreminalTerminalWidget::show`]; read when the window's damage is
    /// decided.
    pub(in crate::gui) drop_prompt: DropPromptTrace,
    /// This frame's geometry and input-suppression snapshot for the
    /// out-of-frame immediate PTY mouse-report path. Set
    /// unconditionally, every frame `show()` runs, immediately after
    /// `terminal_rect` and `InputSuppressors` are computed — this is the
    /// *only* place `terminal_rect` (and therefore the pane's terminal-rect
    /// origin, `terminal_rect.min`) is computed; nothing else may re-derive
    /// it. `app_impl` lifts this into
    /// [`crate::gui::published_frame_state::PublishedFrameState`] right
    /// after `show()` returns, the same way it drains
    /// [`Self::pending_repaint_delay`], so a caller can read a
    /// pane's terminal-rect origin from outside a frame via
    /// `PublishedFrameState::pane_terminal_origin`, which derives it from
    /// this same published snapshot rather than a second, parallel field —
    /// an earlier revision of this seam kept a dedicated
    /// `terminal_rect_origin` field here too, which was
    /// removed as a redundant, driftable copy of `terminal_rect.min`.
    /// Holds a stale (previous frame's) value before the first `show()`
    /// call and between frames; callers needing "is this fresh" semantics
    /// must go through the published type's own per-frame rebuild
    /// discipline rather than this field directly.
    pub(in crate::gui) pointer_report_inputs: PanePointerReportInputs,
    /// The hover-sensitive targets this pane's cursor-icon resolution used
    /// this frame (gutter strip, fold placeholder rows, OSC 22 shape),
    /// refreshed in `show()` next to `pointer_report_inputs` and lifted by
    /// `app_impl` into `PublishedFrameState` for the out-of-frame
    /// pointer-motion gate.
    pub(in crate::gui) hover_targets: PaneHoverTargets,
    /// Cross-frame search-overlay damage state: the
    /// highlight rows and popup paint bounds the search overlay actually
    /// drew, so a bounded rebuild can union the old/new extents into its
    /// damage instead of forcing `Full` while search is open. See
    /// [`super::search_damage::SearchDamageState`] for the full invariant.
    pub(super) search_damage: super::search_damage::SearchDamageState,
    /// The OSC 9;4 progress bar's `(state, percent)` fingerprint as of the
    /// most recently rendered frame, or `None` when the bar was not drawn
    /// (progress inactive, or `progress_enabled` off). Compared against the current frame's fingerprint in `show()` to
    /// decide whether the bar's fixed-geometry damage rect needs merging
    /// into [`Self::last_frame_cursor_damage`]; see `merge_region_damage`.
    pub(super) previous_progress: Option<(ProgressState, u8)>,
    /// The command-block gutter strips and duration labels as last painted.
    /// Their colour and text follow the command blocks, which change with no
    /// cell changing, so each strip or label that differs from this frame's is
    /// damaged at its own rectangle.
    pub(super) gutter_strips: super::plain_overlay_paint::GutterStrips,
    /// See [`Self::gutter_strips`].
    pub(super) duration_labels: super::plain_overlay_paint::DurationLabels,
}

/// Whether terminal input is held back for a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum InputSuppression {
    /// Something other than the terminal owns input this frame, or closed in
    /// it, or did on the previous frame and its dismissing click is still
    /// settling.
    Suppressed,
    /// Input goes to the terminal.
    Accepting,
}

/// Whether any of a pane's own surfaces is open: its search bar, command
/// history or right-click menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnSurfaces {
    Open,
    Closed,
}

impl OwnSurfaces {
    const fn of(view_state: &ViewState) -> Self {
        if view_state.search_state.is_open
            || view_state.command_history.is_open
            || view_state.hints.is_open()
            || view_state.context_menu_pos.is_some()
        {
            Self::Open
        } else {
            Self::Closed
        }
    }
}

impl PaneRenderCache {
    /// Decide whether terminal input is held back this frame, record it, and
    /// advance the one-frame release tail.
    ///
    /// `live` is whether an overlay is open or a pane-border drag is active
    /// right now. Input is held back while it is, and for one further frame
    /// after it ends, so the click that releases a divider or dismisses a
    /// menu does not reach the terminal.
    const fn advance_input_suppression(&mut self, live: InputSuppression) -> InputSuppression {
        self.input_suppression = match (live, self.previous_live_suppression) {
            (InputSuppression::Accepting, InputSuppression::Accepting) => {
                InputSuppression::Accepting
            }
            _ => InputSuppression::Suppressed,
        };
        self.previous_live_suppression = live;
        self.input_suppression
    }

    /// Note that the pane is drawn in the egui frame numbered `frame`, and
    /// say whether it was off screen before it.
    ///
    /// The release tail is for the frame straight after the one that held
    /// input back. A pane that was not drawn in the frame before this one (it
    /// was on another tab, or behind a zoomed pane) has no release left to
    /// settle, and would lose the first key typed back in it. Every pass of
    /// one frame has the same number.
    fn note_drawn_in(&mut self, frame: u64) -> PaneAbsence {
        let absence = if self
            .drawn_in_frame
            .is_some_and(|last| frame > last.saturating_add(1))
        {
            self.previous_live_suppression = InputSuppression::Accepting;
            PaneAbsence::Returned
        } else {
            PaneAbsence::Continuous
        };
        self.drawn_in_frame = Some(frame);
        absence
    }

    /// Hold terminal input back in this frame alone, for an overlay that has
    /// closed in it, and record that. The frame is the release tail: none is
    /// left for the next one.
    const fn hold_input_for_this_frame(&mut self) -> InputSuppression {
        self.input_suppression = InputSuppression::Suppressed;
        self.previous_live_suppression = InputSuppression::Accepting;
        self.input_suppression
    }

    /// Whether queued raw keys must be dropped rather than sent: the pane's
    /// input suppression as `show` decided it this frame, or one of the pane's
    /// own surfaces (search, command history, context menu) owning the
    /// keyboard, either as `show` took the frame's input or now.
    pub(in crate::gui) const fn raw_key_suppression(
        &self,
        view_state: &ViewState,
    ) -> InputSuppression {
        match (self.surfaces_at_input, OwnSurfaces::of(view_state)) {
            (OwnSurfaces::Closed, OwnSurfaces::Closed) => self.input_suppression,
            _ => InputSuppression::Suppressed,
        }
    }

    /// Create a new cache with default initial values.
    #[must_use]
    pub fn new() -> Self {
        Self {
            previous_mouse_state: None,
            previous_scroll_amount: 0.0,
            previous_cursor_blink_phase: CursorBlinkPhase::On,
            previous_cursor_focus: CursorFocus::Focused,
            previous_cursor_pos: freminal_common::buffer_states::cursor::CursorPos::default(),
            previous_cursor_quad: None,
            previous_cursor_origin: None,
            previous_cursor_appearance: CursorAppearance::Hidden,
            previous_cursor_colors: CursorColors::default(),
            previous_cursor_text: None,
            previous_extra_cursors: ExtraCursorBaseline::none(),
            last_rendered_visible: None,
            last_rendered_reflow: ReflowGeneration::ZERO,
            last_rendered_row_epochs: None,
            atlas_shortfall: AtlasShortfall::None,
            previous_theme: None,
            previous_resolved_colors: None,
            previous_transparent_background_colors: None,
            previous_screen_inversion: None,
            previous_window_fill: None,
            previous_bg_image: None,
            previous_command_block_overlay_style: None,
            previous_selection: None,
            previous_screen_selection: None,
            previous_selection_screen_rows: None,
            previous_text_blink_slow_visible: true,
            previous_text_blink_fast_visible: true,
            previous_live_suppression: InputSuppression::Accepting,
            drawn_in_frame: None,
            hints_dismissal: PointerDismissal::Idle,
            input_suppression: InputSuppression::Accepting,
            surfaces_at_input: OwnSurfaces::Closed,
            previous_search_epoch: 0,
            previous_hover_cell: None,
            previous_command_block_hover_rows: None,
            cached_hovered_url: None,
            hover_snap_ptr: 0,
            last_observed_row_epochs: None,
            shaping_cache: crate::gui::shaping::ShapingCache::new(),
            shaped_ligatures: None,
            scrollbar_dragging: false,
            pointer_in_gutter_last_frame: false,
            scrollbar_was_hovered_last_frame: false,
            scrollbar_was_rendered_last_frame: false,
            scrollbar_thumb_last_frame: None,
            previous_term_width: 0,
            previous_term_height: 0,
            previous_fold_epoch: 0,
            placeholder_hit_rects: Vec::new(),
            last_rendered_image_pixel_ptrs: std::collections::HashMap::new(),
            last_rebuild_cursor_colors: None,
            last_frame_cursor_damage: crate::gui::renderer::PaneFrameDamage::Unchanged,
            #[cfg(test)]
            last_frame_rebuild_branch: RebuildBranch::Other,
            pending_repaint_delay: None,
            drop_prompt: DropPromptTrace::default(),
            pointer_report_inputs: PanePointerReportInputs::default(),
            hover_targets: PaneHoverTargets::default(),
            search_damage: super::search_damage::SearchDamageState::new(),
            previous_progress: None,
            gutter_strips: super::plain_overlay_paint::GutterStrips::default(),
            duration_labels: super::plain_overlay_paint::DurationLabels::default(),
        }
    }

    /// Whether a URL-hover tooltip is currently displayed for this pane.
    /// `cached_hovered_url` is `pub(super)` (render-pipeline internal); this
    /// narrow accessor lets `app_impl.rs`'s chrome-damage aggregation know
    /// the `Order::Tooltip` URL tooltip is on screen — TAIL chrome that must
    /// force `ChromeDamage::Changed`, which composes into
    /// `FrameDamage::Full` (see `compose_with_chrome_damage`), so a frame
    /// with the tooltip visible is never presented `Partial`. The
    /// accessor is used rather than widening the field's visibility.
    #[must_use]
    pub(crate) const fn hover_tooltip_active(&self) -> bool {
        self.cached_hovered_url.is_some()
    }

    /// This pane's search-overlay safety classification this frame -- see [`crate::gui::search::SearchOverlaySafety`]. Mirrors
    /// [`Self::hover_tooltip_active`]'s narrow-accessor pattern:
    /// `search_damage` stays `pub(super)` (render-pipeline internal), and
    /// `app_impl.rs`'s chrome-damage aggregation reads only this
    /// classification, not the state.
    #[must_use]
    pub(crate) const fn search_overlay_safety(&self) -> crate::gui::search::SearchOverlaySafety {
        self.search_damage.safety()
    }

    /// This pane's search-overlay popup damage rects this frame, for `frame_damage::PaneDamageInput::search_overlay_rects`.
    #[must_use]
    pub(crate) fn search_overlay_damage_rects(&self) -> &[crate::gui::renderer::PaneDamageRect] {
        self.search_damage.overlay_damage_rects()
    }

    /// Record that this pane observed `row_epochs` this frame and report
    /// whether it is the first observation of a genuinely-new snapshot.
    ///
    /// Returns `true` only when `row_epochs` differs (element-for-element)
    /// from the one observed on the previous call — i.e. the PTY thread
    /// published a snapshot with genuinely different content since last
    /// frame. Returns `false` when the same published snapshot is being
    /// re-read (the ~14 idle frames between real updates under a settled
    /// full-screen TUI) AND when a fresh `Arc` carries content-identical
    /// `row_epochs` (e.g. a cursor-blink repaint's byte-identical re-flatten;
    /// see this field's doc comment).
    ///
    /// Always updates the stored `Arc` (a cheap refcount bump), so it must be
    /// called exactly once per pane per frame, before the pane is drawn. Only
    /// the scheduler's cursor-blink wake diagnostic reads the result: content
    /// changes get their frame from the PTY thread's own wake.
    /// `last_observed_row_epochs` is `pub(super)` (render-pipeline internal);
    /// this narrow accessor lets `app_impl.rs`'s repaint scheduler consult it
    /// without widening the field's visibility,
    /// mirroring [`Self::hover_tooltip_active`].
    pub(crate) fn observe_row_epochs(&mut self, row_epochs: &Arc<[u64]>) -> bool {
        let is_new = self
            .last_observed_row_epochs
            .as_ref()
            .is_none_or(|prev| *prev != *row_epochs);
        self.last_observed_row_epochs = Some(Arc::clone(row_epochs));
        is_new
    }

    /// Note the ligature mode this frame shapes in, and drop everything shaped
    /// when the rows were shaped in another one.
    ///
    /// The shaping cache reuses a row's shaped line whatever the mode, so
    /// without this the old glyphs would stay on screen.
    fn follow_ligature_mode(&mut self, ligatures: LigatureShaping) {
        if self.shaped_ligatures != Some(ligatures) {
            self.invalidate_content();
            self.shaped_ligatures = Some(ligatures);
        }
    }

    /// Invalidate the cached theme pointer so the next frame forces a full
    /// vertex rebuild with the new palette colors.
    pub fn invalidate_theme_cache(&mut self) {
        self.previous_theme = None;
        self.previous_resolved_colors = None;
        self.previous_transparent_background_colors = None;
        self.previous_screen_inversion = None;
        self.previous_window_fill = None;
    }

    /// Force a full vertex rebuild on the next frame by clearing the recorded
    /// row epochs, and with them everything shaped or uploaded from them.
    ///
    /// The text last drawn (`last_rendered_visible`) and its reflow
    /// generation are kept: how the text is drawn changes, not what it says,
    /// and the selection auto-clear compares against them. Forgetting them
    /// would discard the selection over text nobody rewrote.
    pub fn invalidate_content(&mut self) {
        self.last_rendered_row_epochs = None;
        self.atlas_shortfall = AtlasShortfall::None;
        self.shaping_cache.clear();
        self.last_rendered_image_pixel_ptrs.clear();
        self.last_rebuild_cursor_colors = None;
    }

    /// Record that some in-frame animation (bell flash, cursor trail,
    /// animated image, gutter hover clear, scrollbar damage) needs another
    /// repaint after `delay`, folding to the shortest delay requested so far
    /// this frame.
    ///
    /// Every in-frame repaint need must be routed through this method rather
    /// than calling `ui.ctx().request_repaint_after()` directly — see the
    /// doc comment on [`Self::pending_repaint_delay`] for why a direct
    /// `Context` call is invisible to `effective_repaint_delay`'s
    /// suppressed-pointer substitution.
    pub(crate) fn request_repaint_after(&mut self, delay: std::time::Duration) {
        self.pending_repaint_delay = Some(
            self.pending_repaint_delay
                .map_or(delay, |prev| prev.min(delay)),
        );
    }

    /// Drain and return the repaint delay accumulated this frame via
    /// [`Self::request_repaint_after`], if any. Called once per frame by
    /// `app_impl`'s `central_body` after `show()` returns, so a stale delay
    /// from a previous frame is never re-folded into the next frame's
    /// aggregate.
    pub(crate) const fn take_pending_repaint_delay(&mut self) -> Option<std::time::Duration> {
        self.pending_repaint_delay.take()
    }
}

impl Default for PaneRenderCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Build a map of image (on `screen`, by id) -> pointer address of the
/// currently-*selected* frame's pixel buffer, for every image in `images`,
/// which is `screen`'s image map.
///
/// The key carries the screen so that a switch to the other screen changes the
/// map even when an image of the same id happens to share a pixel buffer
/// address (an allocation reused): the pane must repaint on a switch.
///
/// This mirrors exactly which `Arc<[u8]>` the full-rebuild path uploads to
/// the GPU (see [`selected_frame_pixels`], which fills
/// `RenderState::selected_pixels`): for an animated image, the selected frame
/// (per `selected`, the GUI-side wall-clock playback cursor) via
/// [`InlineImage::frame_pixels`], falling back to the root `pixels` if that
/// frame no longer exists; for a still image, the root `pixels` directly.
///
/// Used to detect store-level pixel mutations (e.g. a Kitty `a=c` animation
/// compose) that change no cell and no `run_mode` — so none of
/// the other full-rebuild triggers (`content_changed`, `image_frame_changed`,
/// ...) would otherwise fire, and the GPU texture would go stale forever.
fn build_image_pixel_ptrs(
    screen: BufferType,
    images: &std::collections::HashMap<u64, Arc<InlineImage>>,
    selected: impl Fn(u64) -> u32,
) -> std::collections::HashMap<ImageKey, usize> {
    images
        .iter()
        .map(|(id, img)| {
            (
                ImageKey::new(screen, *id),
                selected_pixel_ptr(*id, img, &selected),
            )
        })
        .collect()
}

/// Collect, into `out` (cleared first), the pixel buffer of the frame each
/// animated image in `images` is currently showing, per `selected` (the
/// GUI-side wall-clock playback cursor, by image id).
///
/// The snapshot's images are shared and stay as they were built; this map is
/// the GUI's own record of which frame each one shows. A still image, or an
/// animated one whose selected frame no longer exists, has no entry and shows
/// its own `pixels`.
fn selected_frame_pixels(
    images: &std::collections::HashMap<u64, Arc<InlineImage>>,
    selected: impl Fn(u64) -> u32,
    out: &mut std::collections::HashMap<u64, Arc<[u8]>>,
) {
    out.clear();
    for (id, img) in images {
        if img.is_animated()
            && let Some(px) = img.frame_pixels(selected(*id))
        {
            out.insert(*id, Arc::clone(px));
        }
    }
}

/// The address of the pixel buffer `img` is drawn from: the single definition
/// of "which pixels, and which pointer" shared by [`build_image_pixel_ptrs`]
/// (which records it) and [`image_pixels_changed`] (which compares it), so the
/// two cannot drift.
///
/// For an animated image it is the frame `selected` names for `id`, falling
/// back to the root `pixels` if that frame no longer exists; for a still image
/// it is the root `pixels`.
fn selected_pixel_ptr(id: u64, img: &InlineImage, selected: &impl Fn(u64) -> u32) -> usize {
    let px = if img.is_animated() {
        img.frame_pixels(selected(id)).unwrap_or(&img.pixels)
    } else {
        &img.pixels
    };
    Arc::as_ptr(px).addr()
}

/// Returns `true` if the selected-frame pixel `Arc` pointer for any image in
/// `images` differs from what is recorded in `prev` (including images that
/// appeared or disappeared since `prev` was captured).
///
/// Equal to `build_image_pixel_ptrs(images, selected) != *prev`, but compares
/// in place and allocates nothing: this runs every frame, usually over an empty
/// image store. The two maps are equal exactly when they have the same number
/// of entries and every image's pointer equals the recorded one for its id.
///
/// See [`selected_pixel_ptr`] for exactly which pixel buffer is compared per
/// image.
pub(super) fn image_pixels_changed(
    screen: BufferType,
    images: &std::collections::HashMap<u64, Arc<InlineImage>>,
    selected: impl Fn(u64) -> u32,
    prev: &std::collections::HashMap<ImageKey, usize>,
) -> bool {
    images.len() != prev.len()
        || images.iter().any(|(id, img)| {
            prev.get(&ImageKey::new(screen, *id)) != Some(&selected_pixel_ptr(*id, img, &selected))
        })
}

/// Pixel geometry shared by every row-range rect a [`build_bounded_damage`]
/// call may emit. Grouped into one `Copy` struct so that function (and its
/// per-run helper) stay under clippy's `too_many_arguments` threshold —
/// mirrors `frame_dirty::FrameDirtyGeometry`'s precedent for the same reason.
#[derive(Clone, Copy)]
struct RowDamageGeometry {
    /// Row height in physical pixels (matches `row_h_f` at the `show` call
    /// site).
    row_h_f: f32,
    /// Terminal viewport width in physical pixels (`terminal_rect.width() *
    /// ppp`) — a row-range rect always spans the full width, since a content
    /// change on a row is not itself localised to a column range.
    viewport_width_px: f32,
    /// The terminal viewport's top-left corner, physical pixels, top-left
    /// origin — the same `vp_left_px`/`vp_top_px` the cursor-only arm
    /// derives (hoisted to the `show` call site so both
    /// arms share one computation).
    vp_left_px: f32,
    /// See [`Self::vp_left_px`].
    vp_top_px: f32,
    /// The full framebuffer height in physical pixels, needed for the
    /// top-left-to-bottom-left origin flip (see
    /// [`crate::gui::renderer::PaneDamageRect::from_cursor_cells`]).
    fb_height_px: i32,
}

/// Build the [`crate::gui::renderer::PaneDamageRect`] rect for one contiguous
/// run of on-screen rows `[run_start, run_end]` (inclusive), or `None` if the
/// run degenerates to nothing under `from_cursor_cells`' clamping.
///
/// Reuses [`crate::gui::renderer::PaneDamageRect::from_cursor_cells`] for the
/// coordinate transform rather than
/// hand-rolling a second Y-flip / outward-rounding / framebuffer-clamp —
/// that function already consumes top-left-origin, viewport-relative
/// physical pixels and does exactly this conversion for the cursor's own
/// rect.
fn row_run_damage(
    run_start: usize,
    run_end: usize,
    geometry: RowDamageGeometry,
) -> Option<crate::gui::renderer::PaneDamageRect> {
    let start_f = run_start.approx_as::<f32>().unwrap_or(0.0);
    let run_len = run_end.saturating_sub(run_start).saturating_add(1);
    let len_f = run_len.approx_as::<f32>().unwrap_or(0.0);
    let cell = (
        0.0,
        start_f * geometry.row_h_f,
        geometry.viewport_width_px,
        len_f * geometry.row_h_f,
    );
    crate::gui::renderer::PaneDamageRect::from_cursor_cells(
        geometry.vp_left_px,
        geometry.vp_top_px,
        geometry.fb_height_px,
        &[cell],
    )
}

/// Build the [`crate::gui::renderer::PaneDamageRect`] rect for a pane's OWN
/// full rebuild (avoiding the multi-pane fan-out).
/// `decide_frame_damage` does `rects.clear(); break;` the moment any pane
/// reports [`crate::gui::renderer::PaneFrameDamage::Full`], discarding rects
/// already collected from every other pane -- so in a split, one pane
/// needing a full rebuild was forcing a full clear + present of every
/// provably-`Unchanged` sibling and all chrome. Reporting this pane's own
/// bounds instead of escalating the whole frame to `Full` stops the fan-out
/// at the source; `decide_frame_damage` itself is unchanged.
///
/// Returns `None` -- which the caller turns into
/// [`crate::gui::renderer::PaneFrameDamage::Full`] -- when the pane's own
/// bounds are degenerate: zero/negative extent, or a rect that clamps away
/// entirely against the framebuffer. A pane whose own bounds cannot be
/// established genuinely cannot bound its damage, and `Full` is the correct,
/// safe fallback there.
///
/// `pane_rect`, not `terminal_rect`, is the pane's own bounds: a full pane
/// rebuild also repaints the command-block gutter strip and the scrollbar,
/// both of which live inside `pane_rect` but outside `terminal_rect`.
///
/// Reuses [`crate::gui::renderer::PaneDamageRect::from_cursor_cells`] rather
/// than a second hand-rolled transform. This is
/// the first caller whose rect can extend LEFT of the viewport origin
/// `vp_left_px`/`vp_top_px` measure from -- the cell offset below is
/// negative whenever the gutter is enabled -- but `from_cursor_cells`
/// already adds the offset before clamping left/top to 0, so no second
/// Y-flip transform is needed.
fn full_pane_rebuild_damage_rect(
    pane_rect: egui::Rect,
    terminal_rect: egui::Rect,
    ppp: f32,
    vp_left_px: f32,
    vp_top_px: f32,
    fb_height_px: i32,
) -> Option<crate::gui::renderer::PaneDamageRect> {
    rect_damage_relative_to_terminal(
        pane_rect,
        terminal_rect,
        ppp,
        vp_left_px,
        vp_top_px,
        fb_height_px,
    )
}

/// Shared coordinate transform behind [`full_pane_rebuild_damage_rect`] and
/// the search-overlay popup-rect conversion (see `show`'s
/// search-overlay block): convert a rect in the same logical-point space as
/// `terminal_rect` -- which may extend outside it, as both a pane's own
/// gutter-inclusive bounds and a floating popup anchored elsewhere in the
/// pane do -- into a [`crate::gui::renderer::PaneDamageRect`] rect, relative
/// to the viewport origin `vp_left_px`/`vp_top_px` already measure from.
/// Reusing one function for both callers is what stops them silently
/// drifting apart on the exact conversion (the
/// same reasoning behind hoisting `vp_left_px`/`vp_top_px`/`fb_height_px`
/// themselves into [`viewport_framebuffer_geometry`]).
///
/// Returns `None` for a degenerate (zero/negative extent) or unconvertible
/// (fully clamped away) rect -- checked explicitly ahead of
/// `PaneDamageRect::from_cursor_cells`, which pads every cell outward by 1px
/// on every side before clamping, so a genuinely zero-width or zero-height
/// cell would NOT naturally come out `None` there (it would come out a
/// spurious ~2px-wide sliver instead). Only a fully out-of-framebuffer rect
/// degenerates inside `from_cursor_cells` itself. Catching zero/negative
/// extent here is what actually delivers "zero or negative width/height
/// falls back to the caller's unbounded case" rather than relying on
/// padding to do it by accident.
fn rect_damage_relative_to_terminal(
    rect: egui::Rect,
    terminal_rect: egui::Rect,
    ppp: f32,
    vp_left_px: f32,
    vp_top_px: f32,
    fb_height_px: i32,
) -> Option<crate::gui::renderer::PaneDamageRect> {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return None;
    }
    let cell = (
        (rect.min.x - terminal_rect.min.x) * ppp,
        (rect.min.y - terminal_rect.min.y) * ppp,
        rect.width() * ppp,
        rect.height() * ppp,
    );
    crate::gui::renderer::PaneDamageRect::from_cursor_cells(
        vp_left_px,
        vp_top_px,
        fb_height_px,
        &[cell],
    )
}

/// Height, in physical pixels, of the OSC 9;4 progress indicator bar
/// painted across each pane's top edge. Thin enough
/// not to compete visually with the first row of terminal content, while
/// still reading clearly at typical DPI scales.
const PROGRESS_BAR_HEIGHT_PX: f32 = 3.0;

/// The OSC 9;4 progress bar's full-width track rect for a pane, in logical
/// points, anchored to `pane_rect`'s top edge.
///
/// Spans the pane's ENTIRE width -- including the command-block gutter
/// strip, if any -- not just the cell grid (`terminal_rect`), matching
/// Ghostty's "a progress bar on top of each split" placement (the
/// reference behavior this `ConEmu`-style OSC 9;4 extension is modelled
/// on; see <https://ghostty.org/docs/vt/osc/conemu>).
fn progress_bar_track_rect(pane_rect: egui::Rect, height_logical: f32) -> egui::Rect {
    egui::Rect::from_min_max(
        pane_rect.min,
        egui::pos2(pane_rect.max.x, pane_rect.min.y + height_logical),
    )
}

/// The filled (determinate) portion of `track_rect` for `percent` (0-100),
/// left-anchored.
///
/// Pure geometry, extracted so the percent -> pixel-width conversion --
/// the obvious `as`-cast trap here, per `freminal-numeric-conversions` --
/// is directly unit-tested rather than only reachable through a render
/// pass. `percent` is clamped and converted via the lossless `f32::from`
/// (not a cast) before the width multiplication.
fn progress_fill_rect(track_rect: egui::Rect, percent: u8) -> egui::Rect {
    let percent_f = f32::from(percent.min(100)) / 100.0;
    let fill_width = track_rect.width() * percent_f;
    egui::Rect::from_min_max(
        track_rect.min,
        egui::pos2(track_rect.min.x + fill_width, track_rect.max.y),
    )
}

/// Merge one rect of plain-painter damage into this frame's already-decided
/// `PaneFrameDamage`. Called for the OSC 9;4 progress bar (when its
/// active/state/percent fingerprint changed since the last frame) and for the
/// command-block overlay style (when the gutter or duration-label config
/// changed) -- see the call sites in `show()`. The doc below describes the
/// progress bar; the overlay-style rect is the pane's own rect, whose extent
/// is likewise complete (see `show()`).
///
/// **Classification (`freminal-damage-model` skill, section 1):
/// BOUNDABLE-NOW.** Unlike terminal content, the bar's rect is a FIXED,
/// pane-relative extent that depends only on `pane_rect` -- never on
/// scroll position, folds, or the bar's own state/percent. So the instant
/// a fingerprint change is detected, the complete old-and-new extent is
/// already known: old and new are literally the same rect (only the fill
/// color/width *within* it changes, never the rect's own bounds), so no
/// separate erase-the-old-extent step is needed the way selection/hover/
/// search damage need one.
///
/// This safety is a **cross-file coupling**, not something this function
/// (or `dims_changed`) enforces on its own: `dims_changed` is defined in
/// CELL counts, so a pane-border drag that moves `pane_rect` by less than
/// one cell's worth of pixels changes the bar's on-screen rect without
/// flipping `dims_changed`. What actually keeps that case safe today is
/// three other mechanisms: (1) interactive pane-border dragging forces
/// `PaneFrameDamage::Full` via the pointer/border-drag `force_full` path in
/// `app_impl.rs`; (2) window resize and pixels-per-point changes force
/// `Full` via the chrome `size_changed` / `ppp_changed` signals; and (3)
/// theme changes are covered by the separate `theme_changed` global damage
/// category. If any of those three were changed or removed, a stale or
/// ghosted progress bar could reappear here with no test catching it.
///
/// `bar_rect` is `None` only when the viewport-relative geometry
/// conversion itself degenerated (e.g. a zero-height viewport). Per the
/// damage model's complete-bound rule (section 6), that is an
/// unprovable-bound case, not a "nothing to report" one, so it escalates
/// to `Full` rather than silently reporting no damage for a bar that DID
/// change.
fn merge_region_damage(
    damage: crate::gui::renderer::PaneFrameDamage,
    bar_rect: Option<crate::gui::renderer::PaneDamageRect>,
) -> crate::gui::renderer::PaneFrameDamage {
    use crate::gui::renderer::PaneFrameDamage;
    let Some(bar_rect) = bar_rect else {
        return PaneFrameDamage::Full;
    };
    match damage {
        PaneFrameDamage::Full | PaneFrameDamage::CursorOnly(None) => damage,
        PaneFrameDamage::Unchanged => PaneFrameDamage::Region(vec![bar_rect]),
        PaneFrameDamage::CursorOnly(Some(r)) => PaneFrameDamage::Region(vec![r, bar_rect]),
        PaneFrameDamage::Region(mut rects) => {
            rects.push(bar_rect);
            PaneFrameDamage::Region(rects)
        }
    }
}

/// Merge the pane's own rect into `damage` when the command-block overlay
/// style (gutter inset, duration-label setting) differs from the one the pane
/// last drew with, and leave `damage` untouched when it does not.
///
/// A named decision so the "change presents, steady state adds nothing" pair
/// is tested without a live egui `Ui`. `pane_rect` is a closure so the
/// viewport geometry is only computed on the rare frame that needs it.
/// `previous` is `None` on a pane's first frame, which counts as a change: the
/// first frame is a full rebuild anyway, so this over-reports nothing real.
fn merge_overlay_style_damage(
    damage: crate::gui::renderer::PaneFrameDamage,
    previous: Option<CommandBlockOverlayStyle>,
    current: CommandBlockOverlayStyle,
    pane_rect: impl FnOnce() -> Option<crate::gui::renderer::PaneDamageRect>,
) -> crate::gui::renderer::PaneFrameDamage {
    if previous == Some(current) {
        damage
    } else {
        merge_region_damage(damage, pane_rect())
    }
}

/// Compute the terminal viewport's top-left corner in physical framebuffer
/// pixels, plus the framebuffer height, from egui's own screen rect and
/// `ppp`. Shared by the cursor-only/bounded-damage full-rebuild arms
/// (hoisted out of the cursor-only arm) and the search-overlay popup-rect conversion
/// (computed again here because that block runs outside the
/// `!snap.skip_draw` guard the first computation lives inside) so a second
/// hand-rolled version cannot drift from the first.
fn viewport_framebuffer_geometry(ui: &Ui, terminal_rect: egui::Rect, ppp: f32) -> (f32, f32, i32) {
    let vp_left_px = terminal_rect.min.x * ppp;
    let vp_top_px = terminal_rect.min.y * ppp;
    let screen_h_logical = ui
        .ctx()
        .input(|i| i.raw.screen_rect.map_or(0.0, |r| r.max.y));
    let fb_height_px: i32 = (screen_h_logical * ppp)
        .ceil()
        .approx_as_by::<i32, conv2::RoundToNearest>()
        .unwrap_or(0);
    (vp_left_px, vp_top_px, fb_height_px)
}

/// Whether -- and how -- a frame's full vertex rebuild can report bounded
/// damage.
///
/// Decided before the rebuild body runs, because the body is byte-for-byte
/// the same either way: [`VertexRebuild::Bounded`] means "full rebuild,
/// bounded *damage*", never a bounded rebuild. The vertex upload stays
/// whole-buffer because no instance buffer has a fixed per-row stride; a
/// fixed-stride relayout was measured and refuted (see
/// `Documents/DESIGN_DECISIONS.md`, "Performance Parity and the `RowStore`").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FullRebuildDamage {
    /// Content changed only within known bounds -- the frame's
    /// `changed_rows` row list, the current/previous
    /// selection's screen-row span, the current/previous
    /// command-block hover span, or any combination of
    /// the three -- and no other full-repaint trigger fired. The cursor's
    /// previous and current drawn quads join those row runs as cell-sized
    /// rects of their own, never as rows. Build
    /// [`crate::gui::renderer::PaneFrameDamage::Region`] from it once the
    /// rebuild completes (or fall back to `Full` if every contributing row
    /// maps to nothing, e.g. collapsed inside a fold).
    Bounded,
    /// No bound is available; report
    /// [`crate::gui::renderer::PaneFrameDamage::Full`].
    Full,
}

/// Whether this pane's [`RenderState`] has ever completed a vertex rebuild.
///
/// Derived from `RenderState::cursor_vert_range` being unset -- NOT from
/// `deco_verts` being empty, see that field's doc. It is a named enum rather
/// than a `bool` (`freminal-state-representation`) because it is an input to
/// [`decide_full_rebuild`], where a bare `true`/`false` argument would not say
/// which way round it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PriorVertexState {
    /// No rebuild has ever stored a cursor range: nothing on screen for a
    /// reuse to preserve (a genuinely-global trigger).
    NeverBuilt,
    /// At least one rebuild has run, so the pane's GPU buffers are reusable.
    Built,
}

impl PriorVertexState {
    /// Read the prior state off a pane's [`RenderState`].
    pub(super) fn of(render_state: &Mutex<RenderState>) -> Self {
        let never_built = render_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cursor_vert_range
            .is_none();
        if never_built {
            Self::NeverBuilt
        } else {
            Self::Built
        }
    }
}

/// Resolve a frame's [`VertexRebuild`] decision into whether -- and how -- the
/// full rebuild runs (`None` means the existing GPU buffers are reused
/// unchanged, or, for [`VertexRebuild::CursorOnly`], that the cursor-only
/// patch path runs instead).
///
/// This is a real branching decision (six independent triggers plus the
/// never-built veto, behind a three-way switch), which is why it has a named
/// home instead of living inline in `show()`: the inline form needs a live
/// egui `Ui` and so could not be tested, and the property worth pinning
/// (a pane-wide trigger rebuilds THIS pane, see [`pane_damage_for_full_rebuild`])
/// was therefore unpinned.
///
/// [`VertexRebuild::ReevaluateFullRebuild`] rebuilds in full when any
/// observation fired or the pane was never built. Pane-wide triggers
/// (`theme_changed`, `resolved_colors_changed`, `screen_inversion_changed`,
/// `dims_changed`, `folds_changed`) arrive here already folded into
/// `observations.content_changed`.
pub(super) const fn decide_full_rebuild(
    rebuild: VertexRebuild,
    observations: FrameDirtyObservations,
    prior: PriorVertexState,
) -> Option<FullRebuildDamage> {
    match rebuild {
        VertexRebuild::CursorOnly => None,
        VertexRebuild::Bounded => Some(FullRebuildDamage::Bounded),
        VertexRebuild::ReevaluateFullRebuild => {
            // `prior` is the "never built" signal (a genuinely-global trigger). NOT `deco_verts.is_empty()` -- see
            // `RenderState::cursor_vert_range`.
            if observations.content_changed
                || observations.selection_changed
                || observations.text_blink_changed
                || observations.search_changed
                || observations.hover_changed
                || observations.image_frame_changed
                || observations.image_pixels_changed
                || observations.indexed_image_colors_changed
                || matches!(prior, PriorVertexState::NeverBuilt)
            {
                Some(FullRebuildDamage::Full)
            } else {
                None
            }
        }
    }
}

/// The pane-level damage a [`FullRebuildDamage::Full`] frame reports.
///
/// The pane's OWN rect (`Region`), not [`crate::gui::renderer::PaneFrameDamage::Full`]:
/// `decide_frame_damage` returns `Full` for the whole window the moment any
/// pane reports `Full`, discarding every sibling's bounded damage. `pane_rect_damage` is `None` only when the pane's own
/// bounds are degenerate (see [`full_pane_rebuild_damage_rect`]), in which
/// case `Full` is the correct, safe fallback.
///
/// Extracted from `show()` so the property can be tested without a live egui
/// `Ui`.
pub(super) fn pane_damage_for_full_rebuild(
    pane_rect_damage: Option<crate::gui::renderer::PaneDamageRect>,
) -> crate::gui::renderer::PaneFrameDamage {
    pane_rect_damage.map_or(crate::gui::renderer::PaneFrameDamage::Full, |d| {
        crate::gui::renderer::PaneFrameDamage::Region(vec![d])
    })
}

/// The pane-level damage of a frame that rebuilt only the cursor quad.
///
/// `current` is the quad about to be drawn; `previous` is the quad actually
/// drawn last frame (`PaneRenderCache::previous_cursor_quad`). The result is
/// one union rect over both, in the viewport-relative pixel space
/// [`crate::gui::renderer::PaneDamageRect::from_cursor_cells`] takes.
///
/// The previous quad is used because it is the pixels really on screen: it is
/// at the animated (glide) position rather than the real cursor cell, it is
/// already in post-fold, post-extra-rows screen space, and it carries the
/// x-scale of the row it was drawn on. It is added on every frame, whether or
/// not the real cursor position moved, so a glide step that leaves the real
/// position unchanged still repaints the pixels the last step covered. There
/// is no previous quad when nothing was drawn last frame (hidden, or blink
/// off), and then there is nothing to erase.
///
/// The current cell is included even when nothing is drawn this frame (hidden
/// or blink-off) on purpose: an empty cell list would resolve to
/// `CursorOnly(None)` (degenerate, a whole-window `Full`), and the over-report
/// of one cell is harmless.
///
/// Extracted from `show()` so the damage decision can be tested without a
/// live egui `Ui`.
pub(super) fn cursor_only_damage(
    current: CursorQuadRect,
    previous: Option<CursorQuadRect>,
    vp_left_px: f32,
    vp_top_px: f32,
    fb_height_px: i32,
) -> crate::gui::renderer::PaneFrameDamage {
    let current_cell = current.as_damage_cell();
    // Stack storage: `current` first, then `previous` when one was drawn. With
    // no previous quad the placeholder second slot is left out of the slice.
    let pair = [
        current_cell,
        previous.map_or(current_cell, CursorQuadRect::as_damage_cell),
    ];
    let cells: &[(f32, f32, f32, f32)] = previous.map_or(&pair[..1], |_| &pair[..]);
    crate::gui::renderer::PaneFrameDamage::CursorOnly(
        crate::gui::renderer::PaneDamageRect::from_cursor_cells(
            vp_left_px,
            vp_top_px,
            fb_height_px,
            cells,
        ),
    )
}

/// [`cursor_only_damage`] when the cursor tail also holds extra cursors.
///
/// `extras` carries one rect per run drawn last frame (the pixels to erase)
/// and per run drawn this frame, and only when what they draw changed (see
/// [`ExtraQuads::changed_since`]). Each run, and each of the main cursor's two
/// quads, is its own rect: the result is a `Region`, never the box spanning
/// them, so a far-away extra costs only its own pixels. A rect that does not
/// resolve cannot be bounded, so the result is `Full` rather than dropping it.
/// `viewport` is `(vp_left_px, vp_top_px, fb_height_px)`.
///
/// `Region` is sound on the cursor-only path: damage only decides the clip,
/// clear and present of the frame, and the aggregator turns it into the same
/// scissor rects `CursorOnly` yields; the vertex patch is chosen separately.
///
/// Damage classification (`freminal-damage-model`): BOUNDABLE-NOW. With no
/// extras this is exactly [`cursor_only_damage`]'s allocation-free path.
pub(super) fn cursor_only_damage_with_extras(
    current: CursorQuadRect,
    previous: Option<CursorQuadRect>,
    extras: ExtraQuads<'_>,
    (vp_left_px, vp_top_px, fb_height_px): (f32, f32, i32),
) -> crate::gui::renderer::PaneFrameDamage {
    use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};

    if extras.is_empty() {
        return cursor_only_damage(current, previous, vp_left_px, vp_top_px, fb_height_px);
    }
    let main = std::iter::once(current.as_damage_cell())
        .chain(previous.map(CursorQuadRect::as_damage_cell));
    let mut rects = Vec::with_capacity(2 + extras.previous.len() + extras.current.len());
    for cell in main.chain(extras.cells()) {
        let Some(rect) =
            PaneDamageRect::from_cursor_cells(vp_left_px, vp_top_px, fb_height_px, &[cell])
        else {
            return PaneFrameDamage::Full;
        };
        rects.push(rect);
    }
    PaneFrameDamage::Region(rects)
}

/// The current/previous screen-row span for each of [`build_bounded_damage`]'s
/// selection and hover union sources. Every field is already screen-row
/// space -- see the hover fields' doc comments for why no
/// further conversion happens inside [`build_bounded_damage`] itself.
///
/// The search fields differ in shape from selection/hover:
/// search matches are not necessarily contiguous, so they are borrowed
/// slices of individual rows rather than a single `(start, end)` span. They
/// are still already screen-row space, sorted, and deduplicated --
/// `PaneRenderCache::search_damage` derives them from `search_highlights`
/// at the `show` call site (already snapshot -> rendered -> screen
/// translated) rather than re-translating `MatchSpan`s a second time.
///
/// Grouped into one `Copy` struct (mirroring `RowDamageGeometry`'s
/// precedent) so adding the hover pair and the search
/// pair did not push [`build_bounded_damage`] over
/// clippy's `too_many_arguments` threshold. Slice references are `Copy`, so
/// this stays `Copy` despite the added lifetime.
#[derive(Clone, Copy)]
struct BoundedDamageSpans<'a> {
    /// The screen rows whose text the cursors recolour differently from what
    /// is on screen: the rows of the old and the new extra-cursor overrides
    /// (`ExtraCursorBaseline::text_damage_rows`) and of the main cursor's cell
    /// when its text colour changed (`cursor_text_damage_rows`), sorted and
    /// deduplicated. Empty when the recoloured text is unchanged.
    text_override_rows: &'a [usize],
    /// The screen rows this build drew that a settled atlas shortfall had left
    /// out: nothing else says their pixels changed. Empty unless an earlier
    /// build settled short.
    revived_rows: &'a [usize],
    /// This frame's selection highlight (derived from
    /// `screen_selection_rendered` at the call site).
    current_selection: Option<(usize, usize)>,
    /// Last frame's selection highlight
    /// ([`PaneRenderCache::previous_selection_screen_rows`]).
    previous_selection: Option<(usize, usize)>,
    /// This frame's command-block hover tint (`command_block_hover_rows_early`
    /// -- see [`super::frame_dirty::compute_command_block_hover_rows`]'s doc
    /// for why no further conversion is needed here, unlike the selection
    /// field above).
    current_hover: Option<(usize, usize)>,
    /// Last frame's command-block hover tint
    /// ([`PaneRenderCache::previous_command_block_hover_rows`], already
    /// screen-space).
    previous_hover: Option<(usize, usize)>,
    /// This frame's search-highlight screen rows, sorted and
    /// deduplicated.
    current_search_rows: &'a [usize],
    /// The search-highlight screen rows from the last full rebuild
    /// ([`super::search_damage::SearchDamageState::replace_highlight_rows`]'s
    /// return value), sorted and deduplicated.
    previous_search_rows: &'a [usize],
    /// The quad the cursor is drawn as this frame, when cursor state changed
    /// and a cursor is drawn at all. It is a pixel rect, not a row: the
    /// cursor is painted at its trail-animated fractional position, which
    /// need not sit on the real cursor row, so a row-shaped bound would both
    /// miss the drawn pixels and over-report a full-width band.
    current_cursor_quad: Option<CursorQuadRect>,
    /// The quad left on screen by the last drawn frame, when cursor state
    /// changed and that frame drew a cursor. Repainting it erases the old
    /// cursor.
    previous_cursor_quad: Option<CursorQuadRect>,
}

/// Whether an empty bounded-damage row union should fall
/// back to [`crate::gui::renderer::PaneFrameDamage::Full`] or
/// [`crate::gui::renderer::PaneFrameDamage::Unchanged`].
///
/// [`Self::Unchanged`] is correct only when search is the *sole* bounded
/// source this frame -- `selection_changed` and `hover_changed` are false
/// and `changed_rows` is [`super::frame_dirty::ChangedRows::None`] -- and
/// its own old/current highlight-row union came out empty too: a query
/// with no visible matches before or after still changes the floating
/// search-bar popup, which the caller unions in separately (via
/// `frame_damage::PaneDamageInput::search_overlay_rects`), so the terminal
/// band genuinely contributed nothing this frame and `Unchanged` is the
/// accurate answer, not a fallback.
///
/// Selection, hover, and row sources keep the existing [`Self::Full`]
/// fallback: an empty union there means their own extent collapsed
/// entirely behind a fold (see [`build_bounded_damage`]'s doc), which is a
/// genuine "cannot bound this" case, not "nothing changed" -- reporting
/// `Unchanged` there would be silent visual corruption.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmptyBoundedDamage {
    /// Fall back to `PaneFrameDamage::Full`.
    Full,
    /// Fall back to `PaneFrameDamage::Unchanged` -- correct only when
    /// search and/or the cursors' recoloured text are the only bounded
    /// sources and their own row union is empty.
    Unchanged,
}

/// The [`EmptyBoundedDamage`] fallback for a [`FullRebuildDamage::Bounded`]
/// frame: `Unchanged` only when search and/or the cursors' recoloured text
/// are the only bounded sources this frame (no selection, hover or row
/// change), otherwise `Full` (see [`EmptyBoundedDamage`] for why).
///
/// The recoloured text qualifies for the same reason an empty search does: its
/// rows are screen rows of cells that are on screen (a recoloured cell off
/// screen or inside a fold is dropped when the recolouring is built), so when
/// the union is empty no recoloured cell is visible and no pixel changed.
/// Damage classification (`freminal-damage-model`): BOUNDABLE-NOW, never
/// `Full`.
///
/// A named decision rather than an inline condition so every combination is
/// unit-tested.
const fn empty_bounded_fallback(
    observations: FrameDirtyObservations,
    changed_rows: &super::frame_dirty::ChangedRows,
) -> EmptyBoundedDamage {
    if (observations.search_changed || observations.text_overrides_changed)
        && !observations.selection_changed
        && !observations.hover_changed
        && !changed_rows.any()
    {
        EmptyBoundedDamage::Unchanged
    } else {
        EmptyBoundedDamage::Full
    }
}

/// Build a [`crate::gui::renderer::PaneFrameDamage::Region`] from every
/// bounded damage source a [`VertexRebuild::Bounded`] outcome may carry,
/// falling back to `empty_fallback` when no bound can be established.
///
/// Seven row sources (and two lists of screen rows: the extra-cursor text
/// recolouring, `spans.text_override_rows`, and the rows this build drew that
/// a settled atlas shortfall had left out, `spans.revived_rows`) are unioned into one row
/// set before any row rect is built; the cursor's two quads then join the
/// result as rects of their own:
///
/// - `changed_rows` -- the window rows named by
///   [`super::frame_dirty::ChangedRows::Rows`], translated snapshot ->
///   rendered -> screen.
/// - `spans.current_selection` / `spans.previous_selection` -- the selection highlight's current and previous frame
///   extent, both already in screen-row space. Erasing the *old* highlight
///   matters as much as drawing the *new* one: a selection that shrank or
///   was cleared still left pixels on screen that only these rows will
///   repaint.
/// - `spans.current_hover` / `spans.previous_hover` --
///   the command-block hover tint's current and previous frame extent,
///   also both already in screen-row space, for the same
///   erase-the-old/draw-the-new reason as selection: moving the hover
///   between two blocks (or off a block entirely) must repaint the
///   previously-tinted rows or the stale tint lingers with no later event
///   to correct it.
/// - `spans.current_search_rows` / `spans.previous_search_rows` -- the search-match tint's current and previous frame rows,
///   for the same erase-the-old/draw-the-new reason as selection and
///   hover.
///
/// The cursor is deliberately not a row source:
///
/// - `spans.current_cursor_quad` / `spans.previous_cursor_quad` -- the quads
///   the cursor is drawn as this frame and was drawn as last frame, when
///   cursor state changed. Both are needed to draw the new cursor and erase
///   the old one. Each becomes its own cell-sized rect (the outward-rounded
///   pixel extent of the quad, up to 2x2 cells at a fractional trail
///   position), never a full-width row: the cursor is painted at the
///   animated position rather than the real cursor row, and a full-width row
///   per cursor move over-reports. A quad whose rect does not resolve
///   (degenerate, or clamped away by the framebuffer) cannot be bounded, so
///   the result is `Full` rather than silently dropping the cursor.
///
/// `evaluate_frame_dirty_state` selects [`VertexRebuild::Bounded`] only when
/// `changed_rows` is [`super::frame_dirty::ChangedRows::Rows`] or
/// [`super::frame_dirty::ChangedRows::None`] — never
/// [`super::frame_dirty::ChangedRows::All`] — but the `All` arm below falls
/// back to `Full` (unconditionally, not `empty_fallback` -- an unbounded
/// input is not the same shape as an empty one) rather than panicking on
/// that unreachable-in-practice shape, per the panic-free-production rule.
///
/// Snapshot rows that map to nothing (collapsed inside a fold) contribute no
/// rect via `row_map.snapshot_to_rendered` / `layout.rendered_to_screen`
/// returning `None`. If every source's row does — the whole change is
/// hidden behind folds — the result is `empty_fallback`, not an empty
/// `Region`: an empty region would be a third way of spelling "nothing
/// changed", and `decide_frame_damage` already carries one dead
/// `RequestedWithNoRects` variant from the last time that shape existed.
/// This is the ONLY place `empty_fallback` is read —
/// once `screen_rows` (below) is non-empty, every subsequent fallback (rows
/// that survived the union but produced no convertible rect) stays `Full`
/// unconditionally, per that field's own doc comment.
///
/// All seven row sources are merged into one sorted, deduplicated row set
/// **before** run-merging runs, so overlapping sources (e.g. a changed row
/// that sits inside the selection, or a hover span that overlaps either)
/// collapse into one rect rather than several overlapping ones. Contiguous
/// on-screen rows are merged into a single rect (a run) rather than
/// emitted one rect per row, so a block of adjacent rows costs one
/// [`crate::gui::renderer::PaneDamageRect`] rather than many — but
/// non-contiguous rows (e.g. rows 3 and 40) stay separate rects rather
/// than collapsing to their bounding box, which is the entire reason
/// `PaneFrameDamage::Region` carries a `Vec` instead of one rect (a single bbox would present the rows between them
/// too).
fn build_bounded_damage(
    changed_rows: &super::frame_dirty::ChangedRows,
    spans: BoundedDamageSpans<'_>,
    row_map: &RowMap,
    layout: &FoldLayout,
    geometry: RowDamageGeometry,
    empty_fallback: EmptyBoundedDamage,
) -> crate::gui::renderer::PaneFrameDamage {
    let mut screen_rows: Vec<usize> = match changed_rows {
        super::frame_dirty::ChangedRows::Rows(rows) => rows
            .iter()
            .filter_map(|&snap_row| {
                let rendered = row_map.snapshot_to_rendered(snap_row)?;
                layout.rendered_to_screen(rendered)
            })
            .collect(),
        super::frame_dirty::ChangedRows::None => Vec::new(),
        super::frame_dirty::ChangedRows::All => {
            return crate::gui::renderer::PaneFrameDamage::Full;
        }
    };

    if let Some((start, end)) = spans.current_selection {
        screen_rows.extend(start..=end);
    }
    if let Some((start, end)) = spans.previous_selection {
        screen_rows.extend(start..=end);
    }
    if let Some((start, end)) = spans.current_hover {
        screen_rows.extend(start..=end);
    }
    if let Some((start, end)) = spans.previous_hover {
        screen_rows.extend(start..=end);
    }
    screen_rows.extend_from_slice(spans.current_search_rows);
    screen_rows.extend_from_slice(spans.previous_search_rows);
    screen_rows.extend_from_slice(spans.text_override_rows);
    screen_rows.extend_from_slice(spans.revived_rows);

    // One rect per drawn cursor quad (previous and current stay separate, so
    // a long glide is not widened to the box spanning both). A quad that
    // does not resolve to a rect is the unresolvable-cursor-bound case: it
    // must escalate rather than be dropped, or stale cursor pixels would
    // survive.
    //
    // Damage-model classification of that `Full`: it is the audited GLOBAL
    // "degenerate/unresolvable cursor damage" category, the same one
    // `CursorOnly(None)` belongs to. The cursor bound cannot be established,
    // so no smaller complete extent exists, and dropping it would
    // under-report (stale pixels). In practice it is unreachable for an
    // on-screen pane: a drawn quad lies inside the viewport, and therefore
    // inside the framebuffer.
    //
    // The rects are written straight into the result below (no intermediate
    // collection), so the outer `Option` of `resolve` carries "did not
    // resolve" and the inner one "no quad was drawn".
    let resolve = |quad: Option<CursorQuadRect>| {
        quad.map_or(Some(None), |quad| {
            crate::gui::renderer::PaneDamageRect::from_cursor_cells(
                geometry.vp_left_px,
                geometry.vp_top_px,
                geometry.fb_height_px,
                &[quad.as_damage_cell()],
            )
            .map(Some)
        })
    };
    let Some(previous_rect) = resolve(spans.previous_cursor_quad) else {
        return crate::gui::renderer::PaneFrameDamage::Full;
    };
    let Some(current_rect) = resolve(spans.current_cursor_quad) else {
        return crate::gui::renderer::PaneFrameDamage::Full;
    };
    let cursor_rect_count =
        usize::from(previous_rect.is_some()) + usize::from(current_rect.is_some());

    // Merge all seven row sources into one sorted, deduplicated set BEFORE
    // run-merging, so a row contributed by more than one source (e.g. a
    // changed row inside the selection, or a hover span overlapping either)
    // collapses to a single entry rather than emitting overlapping rects
    // for it.
    screen_rows.sort_unstable();
    screen_rows.dedup();

    let Some(&first) = screen_rows.first() else {
        // No row source named a row: the cursor quads, if any, are the whole
        // bound. With none either, nothing row-shaped changed and the
        // caller's fallback decides.
        return if cursor_rect_count == 0 {
            match empty_fallback {
                EmptyBoundedDamage::Full => crate::gui::renderer::PaneFrameDamage::Full,
                EmptyBoundedDamage::Unchanged => crate::gui::renderer::PaneFrameDamage::Unchanged,
            }
        } else {
            let mut rects = Vec::with_capacity(cursor_rect_count);
            rects.extend(previous_rect);
            rects.extend(current_rect);
            crate::gui::renderer::PaneFrameDamage::Region(rects)
        };
    };

    // Worst case every surviving row is its own run, plus the cursor rects.
    let mut rects = Vec::with_capacity(screen_rows.len() + cursor_rect_count);
    let mut run_start = first;
    let mut run_end = first;
    for &row in &screen_rows[1..] {
        // A gap closes the run in progress and starts a new one; a
        // contiguous row simply extends it. Either way `row` becomes the
        // run's new end.
        if row != run_end + 1 {
            rects.extend(row_run_damage(run_start, run_end, geometry));
            run_start = row;
        }
        run_end = row;
    }
    rects.extend(row_run_damage(run_start, run_end, geometry));

    if rects.is_empty() {
        // Deliberately unconditional `Full`, not `empty_fallback`: reaching
        // here means `screen_rows` named real rows (the check above already
        // returned for the truly-empty case) that then ALL collapsed inside
        // a fold. That is "cannot bound this", the same shape `empty_fallback
        // == Full` documents for selection/hover/row sources, not "search
        // changed nothing" -- so it must not be read as `Unchanged` even
        // when `empty_fallback` is `Unchanged`.
        crate::gui::renderer::PaneFrameDamage::Full
    } else {
        rects.extend(previous_rect);
        rects.extend(current_rect);
        crate::gui::renderer::PaneFrameDamage::Region(rects)
    }
}

/// The egui widget that owns and drives the terminal render pipeline.
///
/// `FreminalTerminalWidget` holds shared resources that are common across all
/// panes: the [`FontManager`] (font metrics, shaping) and global config state
/// (cursor trail, progress bar).
///
/// Per-pane GPU state (`RenderState`) and render cache state
/// (`PaneRenderCache`, including dirty tracking and per-line shaped glyph
/// runs) live on each [`Pane`](super::super::panes::Pane) instance. On each
/// call to `show`, the widget:
///
/// 1. Detects content changes via `Arc` pointer comparison (per-pane cache).
/// 2. Re-shapes only dirty lines using the pane's shaping cache.
/// 3. Rebuilds GPU vertex buffers in the pane's `RenderState`.
/// 4. Submits a `PaintCallback` to egui that executes the GL draw calls.
/// 5. Processes keyboard, mouse, scroll, and focus input and forwards them
///    to the PTY thread via `input_tx`.
pub struct FreminalTerminalWidget {
    /// How an address that a pane asks to have opened is opened.
    pub(in crate::gui) links: crate::gui::link_open::LinkRoute,
    /// Shared font manager — metrics, rasterisation, fallback chain.
    pub(super) font_manager: FontManager,
    /// Hot-reloadable single-bool feature toggles cached from config,
    /// grouped into their own type to keep this struct's own field count
    /// under clippy's `struct_excessive_bools` threshold (a fourth
    /// independent bool -- `progress_enabled` -- would
    /// otherwise trip it). See [`WidgetDisplayToggles`]'s own doc for why
    /// each field is still correctly a `bool`, not an enum.
    toggles: WidgetDisplayToggles,
    /// Duration of the cursor trail animation.
    cursor_trail_duration: Duration,
    /// How a cursor is drawn when its pane or window is not focused (config
    /// `[cursor] unfocused_style`). Cached like `cursor_trail_duration` so
    /// `show()` reads it each frame without touching the config.
    unfocused_cursor_style: UnfocusedCursorStyle,
    /// Which macOS Option keys act as the Alt prefix key for typed text
    /// (config `[keyboard] macos_option_as_alt`). Cached like
    /// `unfocused_cursor_style` and handed to the input path each frame.
    macos_option_as_alt: MacosOptionAsAlt,
    /// Whether a finished selection is also published as the PRIMARY
    /// selection (config `[selection] primary_on_select`). Cached like
    /// `macos_option_as_alt`.
    primary_on_select: PrimaryOnSelect,
    /// Whether a middle-click pastes the PRIMARY selection (config
    /// `[selection] middle_click_paste`). Cached like `macos_option_as_alt`.
    middle_click_paste: MiddleClickPaste,
    /// Whether a click on a shell prompt may move the shell's cursor (config
    /// `[shell_integration] click_to_move_cursor`). Cached like
    /// `macos_option_as_alt` and handed to the input path each frame.
    prompt_click: PromptClickPolicy,
    /// Whether the clipboard can set PRIMARY on this window, refreshed by the
    /// app each frame from the windowing layer. [`PrimarySupport::Unavailable`]
    /// until the first answer.
    primary_support: PrimarySupport,
    /// This window's egui chrome fonts (menu bar and the rest of its chrome):
    /// the `FontDefinitions` registered with its context and the family they
    /// were built for. The Settings window has its own context and its own
    /// copy. Built at construction and rebuilt only when the family changes --
    /// the definitions do not depend on the font size.
    chrome_fonts: ChromeFonts,
    /// Set by `apply_config_changes_no_ctx` when the font family changed but
    /// no egui context was available to register the new fonts, and by
    /// `mark_egui_fonts_dirty`. Cleared on the next frame when the terminal
    /// window calls `flush_egui_fonts_if_dirty`.
    egui_fonts_dirty: bool,
    /// The window's key identities and per-event modifier state for the
    /// current `update` pass, parallel to the pass's `RawInput::events`.
    ///
    /// The window owns one widget and every pane of it is shown from the
    /// same `update` pass, so the widget is where the shared, read-only table
    /// meets the per-pane input path without widening `show`'s parameters.
    /// `set_key_identities` replaces it at the top of every pass, before any
    /// pane is shown, and the active pane takes it out in `show`, so `show`
    /// never reads a previous pass's table.
    key_identities: KeyIdentityTable,
    /// The keys that are down whose press no program saw
    /// (`InputCarryState`).
    ///
    /// It belongs to the window, not to a pane: what takes a press can change
    /// which pane is active, and the rest of the keystroke then reaches the
    /// new active pane, which never saw the press. Every pane's input path
    /// reads this one record.
    held_keys: HeldKeys,
}

/// Hot-reloadable feature toggles [`FreminalTerminalWidget`] caches from
/// config and reads every frame in `show()`.
///
/// Each `bool` field is independently a TOML config toggle -- one of the
/// three cases `freminal-state-representation` names as still correctly a
/// `bool` rather than an enum -- so grouping them here is purely to keep
/// [`FreminalTerminalWidget`]'s own field count under clippy's
/// `struct_excessive_bools` limit; it carries no combined meaning of its own
/// (unlike, say, `PaneRenderCache`'s bools, which are genuinely per-pane
/// dirty-tracking flags and are grouped under an explicit
/// `#[allow(clippy::struct_excessive_bools)]` instead).
#[derive(Debug, Clone, Copy)]
struct WidgetDisplayToggles {
    /// Whether cursor trail animation is enabled (cursor glides to new position).
    cursor_trail: bool,
    /// Whether the per-pane OSC 9;4 progress indicator is drawn
    /// (`config.progress.enabled`). Gates display
    /// only -- recognition/parsing of OSC 9;4 always happens regardless of
    /// this flag (see [`freminal_common::config::ProgressConfig`]'s doc).
    progress_enabled: bool,
}

/// Compute a pane's terminal-rect origin: the top-left corner of the cell
/// grid, after the command-block gutter (if any) shifts it right by
/// `gutter_inset` logical points off `pane_rect`'s left edge.
///
/// This is a small pure extraction of the first component of the
/// `terminal_rect` computation inside [`FreminalTerminalWidget::show`] (see
/// the call site there), done **solely** so a unit test can exercise the
/// exact computation `show` uses without driving a full `show()` call
/// (which needs a live `Ui`, GPU-backed `RenderState`, and PTY channels —
/// not practical to construct in a unit test). `show` and the test below
/// are the only two callers; no *third* call site may
/// re-derive this from `cached_central_rect` + a gutter inset
/// independently — see `PublishedFrameState::pane_terminal_origin`'s doc.
fn terminal_rect_origin(
    pane_rect: egui::Rect,
    gutter_inset: f32,
) -> freminal_common::geometry::Point {
    freminal_common::geometry::point(pane_rect.min.x + gutter_inset, pane_rect.min.y)
}

/// What one pane's [`FreminalTerminalWidget::show`] hands back to the window's
/// pane loop.
#[derive(Debug)]
pub struct PaneShowOutcome {
    /// A primary press landed inside this pane's terminal rect, so an inactive
    /// pane is focused by it.
    ///
    /// The same signal as `WriteInputResult::left_mouse_button_pressed`, kept
    /// a named `bool` for the reason given there: it is an independent
    /// simultaneous signal, not a state of a larger concept.
    pub left_clicked: bool,
    /// Whether a middle press the terminal kept asks for the PRIMARY selection
    /// to be pasted into this pane.
    pub middle_click_paste: MiddleClickPasteRequest,
    /// Whether a link was copied to the system clipboard from the context menu
    /// this frame. Selection copies are completed by the window's per-frame
    /// poll, not here.
    pub copy_notice: CopyNotice,
    /// Actions the frame's input queued for the window to apply once the pane
    /// loop is done.
    pub deferred_actions: Vec<freminal_common::keybindings::KeyAction>,
    /// Whether a Reset Terminal key was pressed after the pane's program had
    /// exited, so nothing was sent.
    pub reset_refused: ResetRefusal,
    /// The address hints mode asks to have opened.
    pub open_address: Option<String>,
}

impl FreminalTerminalWidget {
    /// Create a new `FreminalTerminalWidget`, loading fonts and initialising
    /// shared rendering resources from the provided config.
    ///
    /// # Errors
    ///
    /// Propagates any [`crate::gui::font_manager::FontManagerError`] from
    /// [`FontManager::new`].  Such errors indicate build-time packaging or
    /// memory corruption issues and should be treated as fatal by the binary
    /// (e.g. log and exit from `main()`).
    pub fn new(
        ctx: &Context,
        config: &Config,
        fallback_index: FallbackIndexHandle,
    ) -> Result<Self, crate::gui::font_manager::FontManagerError> {
        let chrome_fonts = ChromeFonts::new(ctx, config.font.family.as_deref());
        let font_manager = FontManager::new(config, ctx.pixels_per_point())?;
        Ok(Self::with_font_manager(
            config,
            fallback_index,
            chrome_fonts,
            font_manager,
        ))
    }

    /// [`Self::new`] over a [`FontManager`] and chrome fonts built without
    /// any system-font access, for tests that do not need the installed fonts.
    ///
    /// # Errors
    ///
    /// The same as [`Self::new`].
    #[cfg(test)]
    pub(in crate::gui) fn new_for_tests(
        ctx: &Context,
        config: &Config,
        fallback_index: FallbackIndexHandle,
    ) -> Result<Self, crate::gui::font_manager::FontManagerError> {
        let chrome_fonts = ChromeFonts::without_system_fonts(ctx, config.font.family.as_deref());
        let font_manager = FontManager::new_for_tests(config, ctx.pixels_per_point())?;
        Ok(Self::with_font_manager(
            config,
            fallback_index,
            chrome_fonts,
            font_manager,
        ))
    }

    /// Build the widget around already-constructed chrome fonts and
    /// `FontManager`.
    fn with_font_manager(
        config: &Config,
        fallback_index: FallbackIndexHandle,
        chrome_fonts: ChromeFonts,
        mut font_manager: FontManager,
    ) -> Self {
        font_manager.set_fallback_index(fallback_index);

        Self {
            links: crate::gui::link_open::LinkRoute::default(),
            font_manager,
            toggles: WidgetDisplayToggles {
                cursor_trail: config.cursor.trail,
                progress_enabled: config.progress.enabled,
            },
            cursor_trail_duration: Duration::from_millis(u64::from(
                config.cursor.trail_duration_ms,
            )),
            unfocused_cursor_style: config.cursor.unfocused_style,
            macos_option_as_alt: config.keyboard.macos_option_as_alt,
            primary_on_select: PrimaryOnSelect::from_config(&config.selection),
            middle_click_paste: MiddleClickPaste::from_config(&config.selection),
            prompt_click: PromptClickPolicy::from_config(&config.shell_integration),
            primary_support: PrimarySupport::default(),
            chrome_fonts,
            egui_fonts_dirty: false,
            key_identities: KeyIdentityTable::default(),
            held_keys: HeldKeys::default(),
        }
    }

    /// Record whether the clipboard can set PRIMARY. The app calls this each
    /// frame, before the panes are shown, with the windowing layer's answer.
    pub(in crate::gui) const fn set_primary_support(&mut self, support: PrimarySupport) {
        self.primary_support = support;
    }

    /// Whether a selection that settles is published as PRIMARY: the cached
    /// config choice together with the cached clipboard support.
    pub(in crate::gui) const fn primary_selection_policy(&self) -> PrimarySelectionPolicy {
        PrimarySelectionPolicy {
            on_select: self.primary_on_select,
            support: self.primary_support,
        }
    }

    /// Whether a middle press the terminal keeps pastes the PRIMARY selection:
    /// the cached config choice together with the cached clipboard support.
    pub(in crate::gui) const fn middle_click_policy(&self) -> MiddleClickPolicy {
        MiddleClickPolicy {
            paste: self.middle_click_paste,
            support: self.primary_support,
        }
    }

    /// Install this pass's key identities for every pane shown during it.
    ///
    /// Called once at the top of each window `update` pass, before any pane
    /// is shown; the active pane takes it in `show`.
    pub(in crate::gui) fn set_key_identities(&mut self, table: KeyIdentityTable) {
        // A shortcut hands the keyboard on for the rest of its own pass only.
        // Its text has been taken by now, if the window types it.
        drop(self.held_keys.take_carried_text());
        self.key_identities = table;
    }

    /// The window's queue of keys egui never sees, paired with the record of
    /// held keys that its other keys are judged by.
    pub(in crate::gui) const fn raw_key_queue<'a>(
        &'a mut self,
        pending: &'a mut Vec<freminal_windowing::RawKeyEvent>,
    ) -> RawKeyQueue<'a> {
        RawKeyQueue::new(pending, &mut self.held_keys)
    }

    /// The text typed after a shortcut handed the keyboard on in the last
    /// frame, for this one to type.
    pub(in crate::gui) fn take_carried_text(&mut self) -> Vec<String> {
        self.held_keys.take_carried_text()
    }

    /// The table installed for the current pass, so a test can check what a
    /// pass handed to the widget.
    #[cfg(test)]
    pub(in crate::gui) const fn key_identities(&self) -> &KeyIdentityTable {
        &self.key_identities
    }

    /// Where the widget's chrome fonts look for installed fonts.
    #[cfg(test)]
    pub(in crate::gui) const fn chrome_font_source(&self) -> crate::gui::fonts::FontSource {
        self.chrome_fonts.font_source()
    }

    /// Where the widget's terminal fonts look for installed fonts.
    #[cfg(test)]
    pub(in crate::gui) const fn terminal_font_source(&self) -> crate::gui::fonts::FontSource {
        self.font_manager.font_source()
    }

    /// Returns the authoritative cell size in integer pixels `(width, height)`.
    ///
    /// Computed once from swash font metrics and updated on font change.
    #[must_use]
    pub const fn cell_size(&self) -> (u32, u32) {
        self.font_manager.cell_size()
    }

    /// The cell size `size_pt` would give, in integer pixels `(width, height)`,
    /// without switching the widget's font to it. `None` when the primary face
    /// cannot be measured. Delegates to [`FontManager::cell_size_at`].
    #[must_use]
    pub fn cell_size_at(&self, size_pt: f32) -> Option<(u32, u32)> {
        match self.font_manager.cell_size_at(size_pt) {
            Ok(size) => Some(size),
            Err(e) => {
                tracing::debug!("Cell size at {size_pt}pt could not be measured: {e}");
                None
            }
        }
    }

    /// Return a sorted, deduplicated list of the family names the font picker
    /// offers, as decided by [`FontManager::enumerate_monospace_families`].
    #[must_use]
    pub fn monospace_families(&self) -> Vec<String> {
        self.font_manager.enumerate_monospace_families()
    }

    /// Mutable access to this window's shared `FontManager`, for main-thread
    /// shaping/measuring outside the terminal grid (e.g. the toast overlay).
    /// Shaping must never happen inside a `PaintCallback`
    /// (`FontManager` is `!Sync`); this is called on the GUI thread.
    pub(crate) const fn font_manager_mut(&mut self) -> &mut FontManager {
        &mut self.font_manager
    }

    /// If the egui chrome fonts were marked dirty by a no-ctx config change,
    /// bring them in line with `config` now and clear the flag. When the
    /// family is already the one in place (a size-only change, or a preview
    /// that did not touch the family) nothing is rebuilt or re-registered.
    pub fn flush_egui_fonts_if_dirty(&mut self, ctx: &egui::Context, config: &Config) {
        if self.egui_fonts_dirty {
            self.egui_fonts_dirty = false;
            self.chrome_fonts.update(ctx, config.font.family.as_deref());
        }
    }

    /// Synchronise the font manager's `pixels_per_point` with the current
    /// display scale factor.  If the value changed (e.g. the window moved to a
    /// monitor with a different DPI), cell metrics are recomputed and the
    /// shared shaping cache is invalidated.
    ///
    /// Returns `true` if the scale factor changed. When this returns `true`
    /// the caller must clear each pane's `RenderState::atlas` and
    /// `PaneRenderCache::invalidate_content()` so that all panes force a
    /// full vertex rebuild on the next frame.
    ///
    /// **Must be called before [`Self::cell_size`] each frame** so that resize
    /// calculations in `FreminalGui::ui()` use up-to-date metrics.
    pub fn sync_pixels_per_point(&mut self, ppp: f32) -> bool {
        self.font_manager
            .update_pixels_per_point(ppp)
            .unwrap_or_else(|e| {
                error!("fatal: font manager could not recompute metrics for pixels_per_point change: {e}");
                crate::recording_exit::exit_fatally(1);
            })
    }

    /// Render the terminal for one egui frame and process all pending input.
    ///
    /// - `snap` — the latest terminal snapshot from the PTY thread (lock-free).
    /// - `ligatures` — the mode this pane's text is shaped in.
    /// - `view_state` — GUI-local scroll, selection, blink, and focus state.
    /// - `render_state` — per-pane GPU resources (renderer, atlas, vertex buffers).
    /// - `cache` — per-pane dirty-tracking cache for incremental rendering.
    /// - `input_tx` — channel to send keyboard/resize/focus events to the PTY.
    /// - `search_buffer_rx` — receives full-buffer search content from the PTY thread.
    /// - `hold` — suppresses terminal input while a modal or menu dropdown is
    ///   visible, and in the frame an overlay closes.
    /// - `border_drag_active` — suppresses terminal input and clears any
    ///   phantom selection while a pane-border drag-to-resize is in
    ///   progress. The invisible drag-sensor rect geometrically overlaps
    ///   the adjacent pane's `terminal_rect`, so without this the same
    ///   press+drag would also start/extend a real text selection there.
    /// - `window_fill` — what lies beneath the pane: the colour and opacity the
    ///   window's chrome filled the panel with.
    /// - `bg_image_opacity` — background image opacity (`0.0`–`1.0`) from config.
    /// - `bg_image_mode` — background image fit mode from config.
    /// - `binding_map` — user key-binding map; bound combos are intercepted before PTY dispatch.
    /// - `is_active_pane` — whether this pane is the active pane of its tab.
    /// - `window_focus` — whether the OS window has input focus; together
    ///   with `is_active_pane` it decides whether the cursor is drawn as a
    ///   focused (solid) or an unfocused (config-styled) cursor.
    /// - `key_broadcast_targets` — the other panes that receive keyboard input
    ///   when broadcast mode is active, each encoded under its own modes; empty
    ///   when broadcast is off or this is not the active pane.
    /// - `pane_life` — the pane's life state. Input meant for the child (keys,
    ///   text, dropped files) goes through its `gate_input`, so a held pane
    ///   (child ended) is marked to close instead of being sent anything.
    ///
    /// Returns a `PaneShowOutcome`. Its `reset_refused` is
    /// `ResetRefusal::PaneHeld` iff a Reset Terminal key was pressed in this
    /// pane after its program had exited (nothing was sent). `middle_click_paste` is
    /// `MiddleClickPasteRequest::Requested` iff a middle press inside this
    /// pane's terminal rect asked for the PRIMARY selection to be pasted (the
    /// caller focuses the pane if needed and starts the read). `copy_notice`
    /// is `CopyNotice::Copied` iff a link was copied to the
    /// system clipboard from the context menu this frame, and `CopyNotice::None`
    /// otherwise. Selection copies are asynchronous and are completed (and
    /// their toasts raised) by the window's per-frame poll of every pane,
    /// not by this method.
    // Inherently large: the main per-frame terminal widget handler — processes input, handles
    // blink/scroll/mouse, and orchestrates layout. Each section is tightly coupled.
    #[allow(clippy::too_many_lines)]
    // All parameters are required: each pane needs its own render state, cache, channels, and
    // view state; there is no sensible grouping that reduces the count without hiding the intent.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::gui) fn show(
        &mut self,
        ui: &mut Ui,
        snap: &TerminalSnapshot,
        ligatures: LigatureShaping,
        view_state: &mut ViewState,
        render_state: &Arc<Mutex<RenderState>>,
        cache: &mut PaneRenderCache,
        input_tx: &Sender<InputEvent>,
        search_buffer_rx: &Receiver<SearchCorpus>,
        hold: TerminalHold,
        border_drag_active: bool,
        window_fill: WindowFill,
        bg_image_opacity: f32,
        bg_image_mode: freminal_common::config::BackgroundImageMode,
        command_blocks_config: &freminal_common::config::CommandBlocksConfig,
        gutter_inset_logical: f32,
        binding_map: &freminal_common::keybindings::BindingMap,
        is_echo_off: bool,
        is_active_pane: bool,
        window_focus: WindowFocus,
        pane_id: crate::gui::panes::PaneId,
        recording_ctx: Option<&freminal_terminal_emulator::recording::RecordingContext<'_>>,
        key_broadcast_targets: &[super::key_input::BroadcastTarget],
        present_region: &Arc<Mutex<freminal_windowing::PresentRegion>>,
        split_border_hover: SplitBorderHover,
        pane_life: &mut crate::gui::panes::PaneLife,
        keyboard: KeyboardOwner,
    ) -> PaneShowOutcome {
        // `sync_pixels_per_point()` has already been called by
        // `FreminalGui::ui()` before this method, so font metrics are
        // up-to-date.  We just read `ppp` for logical-pixel conversions.
        let ppp = ui.ctx().pixels_per_point();
        // Before anything reads what the cache holds of the shaped rows.
        cache.follow_ligature_mode(ligatures);
        // Whether a selection settled this frame is also published as PRIMARY.
        let primary_selection = self.primary_selection_policy();

        let (cell_w, cell_h) = self.font_manager.cell_size();
        // Physical pixel dimensions (for vertex building / OpenGL renderer).
        let cell_w_f = f32::approx_from(cell_w).unwrap_or(0.0);
        let row_h_f = f32::approx_from(cell_h).unwrap_or(0.0);

        // Logical point dimensions (for egui layout, mouse hit-testing, scroll).
        let logical_cell_w = cell_w_f / ppp;
        let logical_cell_h = row_h_f / ppp;

        // Suppress input in the frame an overlay closes, so that what
        // dismissed it (a click, a key) does not reach the terminal, and for
        // one extra frame after a menu closes or a pane-border drag-to-resize
        // ends, so that the drag-release-click does not leak through.
        let absence = cache.note_drawn_in(ui.ctx().cumulative_frame_nr());
        // A pane that is not the focused one, or was off screen, has left
        // hints mode. A mode still opening was asked for since it was drawn:
        // one asked for before the pane left is dropped before the panes are
        // drawn.
        if !is_active_pane
            || absence == PaneAbsence::Returned && matches!(view_state.hints, HintsMode::Open(_))
        {
            view_state.hints.close();
        }
        let search_input = keyboard.input_of(pane_id, PaneSurface::SearchBar);
        let hints_input = keyboard.input_of(pane_id, PaneSurface::Hints);
        // The pointer leaves hints mode, and that gesture does nothing else.
        let pointer_claim = cache.hints_dismissal.read(
            ui.ctx(),
            &mut view_state.hints,
            ui.available_rect_before_wrap(),
            pane_id,
            hints_input,
        );
        // A turn of the wheel is over in its frame; a press holds the pane
        // until it is released.
        let hold_now = match (pointer_claim, hold) {
            (PointerClaim::Wheel, TerminalHold::Free) => TerminalHold::HeldForThisFrame,
            _ => hold,
        };
        let suppression = match (
            hold_now,
            border_drag_active || pointer_claim == PointerClaim::Pressed,
        ) {
            (TerminalHold::Free, false) => {
                cache.advance_input_suppression(InputSuppression::Accepting)
            }
            (TerminalHold::HeldForThisFrame, false) => cache.hold_input_for_this_frame(),
            (TerminalHold::Held, _) | (_, true) => {
                cache.advance_input_suppression(InputSuppression::Suppressed)
            }
        };
        let suppress_input = suppression == InputSuppression::Suppressed;
        let ui_overlay_open = hold != TerminalHold::Free;

        // Claim the full available space.
        let available = ui.available_size();
        ui.set_min_size(available);

        // Claim keyboard focus for the terminal area so egui does not use
        // Tab / arrow keys for its own widget-focus cycling.  This is a
        // terminal emulator — ALL keyboard input belongs to the PTY.
        //
        // When the settings modal is open (or was open last frame) we
        // release focus so that Tab and arrow keys work normally inside the
        // modal's egui widgets, and so the dismiss-click is not forwarded.
        //
        // Also release focus when the right-click context menu or the search
        // overlay is open so that egui can deliver events to those widgets.
        let context_menu_open = view_state.context_menu_pos.is_some();
        let search_open = view_state.search_state.is_open;
        let command_history_open = view_state.command_history.is_open;
        // Hints mode has no widget of its own to focus. The terminal's focus
        // keeps egui from moving focus with Tab or the arrows under it.
        let surface_has_focus =
            (search_open || command_history_open) && hints_input == ListInput::Leaves;
        // Recorded before anything below can close one of them.
        cache.surfaces_at_input = OwnSurfaces::of(view_state);
        if !suppress_input && !context_menu_open && !surface_has_focus && is_active_pane {
            let terminal_id = ui.scope_id().with("terminal_focus");
            let focus_rect = ui.available_rect_before_wrap();
            let response = ui.interact(
                focus_rect,
                terminal_id,
                egui::Sense::focusable_noninteractive(),
            );
            if !response.has_focus() {
                response.request_focus();
            }
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    terminal_id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                );
            });
        }

        // Compute the terminal area rect BEFORE processing input events.
        // Pointer events from `input.raw.events` are in window coordinates,
        // so `encode_egui_mouse_pos_as_usize` must subtract the rect's min
        // corner to get terminal-grid-relative coordinates.  The full rect
        // is also used to reject pointer events outside the terminal area
        // (e.g. clicks on the tab bar).
        //
        // The command-block gutter (if enabled) reserves `gutter_inset_logical`
        // points on the LEFT edge.  That total inset is the painted strip
        // width PLUS a padding gap, so `terminal_rect` is shifted right by the
        // whole inset (keeping the cell grid, mouse hit-testing — which
        // subtracts `terminal_rect.min` — and the PTY column count in agreement;
        // `app_impl` computes the column count from the identical inset).  The
        // painted `gutter_rect` is only the strip width; the remaining padding
        // is left blank so glyphs are not flush against the status bar.
        let pane_rect = ui.available_rect_before_wrap();
        let gutter_inset = gutter_inset_logical.max(0.0);
        let gutter_strip_w = if gutter_inset > 0.0 {
            command_blocks_config.gutter.width_px() / ppp
        } else {
            0.0
        };
        let gutter_rect = egui::Rect::from_min_max(
            pane_rect.min,
            egui::pos2(pane_rect.min.x + gutter_strip_w, pane_rect.max.y),
        );
        let terminal_origin = terminal_rect_origin(pane_rect, gutter_inset);
        let terminal_rect = egui::Rect::from_min_max(
            crate::gui::geometry_interop::point_to_egui(terminal_origin),
            pane_rect.max,
        );

        // Keep the gutter hover-tint live.  This works together with the
        // `hover_changed` cache invalidation below; both are required:
        //
        //   1. WAKING A FRAME on cursor motion.  The windowing layer's
        //      cursor-move fast path (idle-CPU optimization) only
        //      schedules a repaint when egui itself reports `repaint` — i.e.
        //      when an egui-tracked interactive region's hover state changes.
        //      Registering the gutter as a `Sense::click()` region makes egui
        //      report that on enter/leave, so the frame runs and the hover
        //      recompute happens.
        //   2. REBUILDING THE VBO (the `hover_changed` term, further below):
        //      the hover tint is baked into the background instance buffer,
        //      which is otherwise only rebuilt on content/selection/search
        //      changes.  Without `hover_changed` the woken frame would reuse
        //      stale vertices and show nothing.
        //
        // The click itself is still handled by the pre-check that follows; this
        // response is only used for the repaint wake-up and the hand cursor.
        // We also force one repaint on the frame the pointer leaves so the
        // clearing frame is guaranteed.
        let mut gutter_hovered = false;
        let mut gutter_strip: Option<Rect> = None;
        if gutter_inset > 0.0
            && command_blocks_config.enabled
            && snap.active_screen == BufferType::Primary
        {
            let gutter_hit_rect = egui::Rect::from_min_max(
                pane_rect.min,
                egui::pos2(terminal_rect.min.x, pane_rect.max.y),
            );
            gutter_strip = Some(gutter_hit_rect);
            let gutter_response = ui.interact(
                gutter_hit_rect,
                ui.scope_id().with(("command_block_gutter", pane_id)),
                egui::Sense::click(),
            );
            let hovered = gutter_response.hovered();
            // See `gutter_hover_repaint_decision` for why `latest_pos()` is
            // folded in alongside `hovered()` here: it detects a
            // pointer-left-the-window exit in the same frame it happens,
            // instead of one frame late (egui's documented `interact_pos()`
            // lag around `Event::PointerGone`).
            let pointer_in_window = ui.ctx().input(|i| i.pointer.latest_pos().is_some());
            let (needs_repaint, effectively_hovered) = gutter_hover_repaint_decision(
                hovered,
                pointer_in_window,
                cache.pointer_in_gutter_last_frame,
            );
            // Recorded rather than applied here: every cursor-icon write in
            // this frame is resolved once, at the end of `show`, by
            // `PointerHover`. Setting it at this point had no visible effect
            // at all, because the URL / OSC-22 block below unconditionally
            // overwrote `output.cursor_icon` a few hundred lines later.
            gutter_hovered = effectively_hovered;
            if needs_repaint {
                // 16ms, not `Duration::ZERO`: scheduling is
                // unchanged either way (`clamp_repaint_delay` already floors
                // any delay, including a bare `request_repaint()`, at
                // `MIN_REPAINT_INTERVAL` = 16ms), so this value is
                // scheduling-equivalent to zero.
                cache.request_repaint_after(std::time::Duration::from_millis(16));
            }
            cache.pointer_in_gutter_last_frame = effectively_hovered;
        } else if cache.pointer_in_gutter_last_frame {
            // Feature toggled off / alt-screen entered while we were hovering:
            // draw one clearing frame. See the comment above for why 16ms,
            // not zero, is used here (settle-check discriminating power, not
            // this frame's outcome).
            cache.request_repaint_after(std::time::Duration::from_millis(16));
            cache.pointer_in_gutter_last_frame = false;
        }

        // ── Scrollbar pre-check ──────────────────────────────────────────
        // Detect if the user is clicking or starting a drag on the scrollbar
        // BEFORE processing terminal input, so the click is not forwarded
        // to the PTY as a terminal mouse event.
        {
            let scrollbar_hit = ui.input(|i| {
                let ptr = &i.pointer;
                if !ptr.primary_pressed() {
                    return false;
                }
                // The shared `scrollbar_hit_rect` helper is now
                // the single source of truth for this geometry — no more
                // hand-copied constants to keep in sync with
                // `handle_scrollbar`.
                ptr.interact_pos()
                    .is_some_and(|pos| scrollbar_hit_rect(ui.max_rect()).contains(pos))
            });
            if scrollbar_hit && snap.scroll_offset > 0 && pointer_claim == PointerClaim::Free {
                cache.scrollbar_dragging = true;
            }
        }

        // ── Command-block gutter pre-check ────────────────────────────────
        // Intercept primary clicks that land in the reserved gutter inset
        // (left of `terminal_rect`) BEFORE they reach `write_input_to_terminal`
        // — gutter positions are outside `terminal_rect`, so they would
        // otherwise be dropped entirely (no fold, no focus).  A click on a
        // FINISHED block toggles its fold; a click on a RUNNING block is a
        // no-op fold but still focuses the pane.  Hovering the gutter is
        // handled later (it feeds the same hover-tint overlay as the cell
        // grid).  Suppressed on the alternate screen.
        let mut left_mouse_button_pressed_gutter = false;
        if gutter_inset > 0.0
            && command_blocks_config.enabled
            && snap.active_screen == BufferType::Primary
            && !snap.command_blocks.is_empty()
            && !suppress_input
            && !context_menu_open
            && !view_state.search_state.is_open
            && !view_state.command_history.is_open
            && !view_state.hints.is_open()
        {
            let gutter_press_pos = ui.input(|i| {
                let ptr = &i.pointer;
                if ptr.primary_pressed() {
                    ptr.interact_pos()
                } else {
                    None
                }
            });
            // The hit zone is the whole inset region [pane left, terminal
            // left), i.e. the painted strip plus the padding gap — a more
            // forgiving target than the 4px strip alone.
            if let Some(pos) = gutter_press_pos
                && pos.x >= pane_rect.min.x
                && pos.x < terminal_rect.min.x
                && pos.y >= terminal_rect.min.y
                && pos.y < terminal_rect.max.y
                && let Some(block_id) =
                    gutter_block_id_at_pos(pos, snap, view_state, terminal_rect, logical_cell_h)
            {
                // Focus the pane regardless of fold outcome.
                left_mouse_button_pressed_gutter = true;
                // Only finished blocks can fold (running blocks have no
                // `end_row`).
                if let Some(block) = snap.command_blocks.iter().find(|b| b.id == block_id)
                    && crate::gui::command_blocks::block_is_foldable(block)
                {
                    view_state.toggle_fold(block_id);
                    super::input::resend_scroll_window(snap, view_state, input_tx);
                }
            }
        }

        // When a modal dialog (e.g. the settings window) or the right-click
        // context menu is open, or the modal closed in this frame, or a menu
        // or a border drag ended in the last one, do NOT forward
        // keyboard/mouse events to the PTY.
        // For the context menu, suppression ensures that clicking a
        // menu button (e.g. Copy) is delivered to egui's Area widget instead
        // of being consumed by `write_input_to_terminal` as a terminal click.
        let mut deferred_actions = Vec::new();
        // A gutter click never reaches `write_input_to_terminal` (it is outside
        // `terminal_rect`), so its click-to-focus intent is carried here.
        let mut left_mouse_button_pressed = left_mouse_button_pressed_gutter;
        // A middle press the terminal kept this frame (it asks the caller to
        // paste PRIMARY into this pane).
        let mut middle_click_paste = MiddleClickPasteRequest::NotRequested;
        // A Reset Terminal key this pane refused because its program exited.
        let mut reset_refused = ResetRefusal::NotRefused;
        // Set to `true` iff a link is copied to the system clipboard from the
        // context menu this frame (selection copies complete elsewhere).
        let mut copied_to_clipboard = false;

        // A copy requested here registers itself on `view_state.copy_request`
        // when it sends its request and is completed by the window's frame
        // (`poll_all_panes`), which polls every pane whether or not it is
        // drawn.
        let pane_focus_now = if is_active_pane {
            PaneFocus::Active
        } else {
            PaneFocus::Inactive
        };
        let suppressors = InputSuppressors {
            modal_or_drag: suppress_input,
            context_menu: context_menu_open,
            search_overlay: view_state.search_state.is_open,
            command_history: view_state.command_history.is_open,
            hints: PaneSurface::Hints.state(view_state),
            scrollbar_drag: cache.scrollbar_dragging,
        };

        // The window installed one table for the whole pass and every pane is
        // shown from it, but only the active pane's input path reads key
        // identities. The active pane takes the table out of the widget, so
        // a `show` that no `set_key_identities` preceded finds it empty
        // instead of reading a previous pass's records.
        let key_identities = if is_active_pane {
            std::mem::take(&mut self.key_identities)
        } else {
            KeyIdentityTable::default()
        };
        // The keys queued past egui are taken after this frame's input, and
        // need to know where in it focus was lost.
        if is_active_pane {
            ui.input(|input_state| {
                self.held_keys.note_focus_loss(&input_state.raw.events);
            });
        }

        if suppressors.any() {
            let request_scroll_repaint = if suppressors.scroll_passes_through(pane_focus_now) {
                let result = ui.input(|input_state| {
                    scroll_overlay_passthrough(
                        input_state,
                        snap,
                        input_tx,
                        view_state,
                        logical_cell_h,
                        cache.previous_scroll_amount,
                        &key_identities,
                    )
                });
                cache.previous_scroll_amount = result.carry;
                // Ctrl + wheel zooms even with the search overlay open.
                deferred_actions.extend(result.deferred_actions);
                result.scrolled
            } else {
                cache.previous_scroll_amount = 0.0;
                // Wheel events are not read while suppressed, so a zoom
                // gesture cannot continue across the gap.
                view_state.zoom_wheel.reset();
                false
            };
            // Must be outside the `ui.input` closure above. Routed through the
            // cache's in-frame repaint aggregate rather than a bare egui
            // request: `update()` folds it into the frame's requested delay,
            // which the windowing layer honours even while it substitutes its
            // own delay for pointer motion. The 16ms is the frame budget
            // every delayed repaint is floored to anyway.
            if request_scroll_repaint {
                cache.request_repaint_after(std::time::Duration::from_millis(16));
            }

            // The frame's keys are not the program's, but their repeats and
            // releases can arrive once the terminal is free, so the keys that
            // go down now are remembered. Only the active pane's input is the
            // window's keyboard input.
            if is_active_pane {
                ui.input(|input_state| {
                    self.held_keys
                        .withhold_frame(&input_state.raw.events, &key_identities);
                });
            }
            cache.previous_mouse_state = None;
            // The same holds for a press the Shift override took: its release
            // will not reach this path either, and a record that outlived its
            // gesture would swallow the next click of that button.
            view_state.override_presses.clear();
            // And a release the pane reported a press for will not arrive, so
            // the child is sent that release now rather than being left with
            // a button held down.
            super::pty_mouse_report::release_forgotten_presses(
                view_state, snap, input_tx, *pane_life,
            );
            if border_drag_active {
                // A pane-border drag geometrically overlaps the adjacent
                // pane's `terminal_rect`; the same press+drag would
                // otherwise start and extend a phantom text selection
                // here. Fully clear it rather than
                // finalize-and-keep, since the gesture was a resize, not
                // a selection.
                view_state.selection.clear();
            } else {
                // Route through `finalize_interrupted_drag`
                // instead of bluntly clearing `is_selecting`. An in-progress drag
                // interrupted here (modal/menu/search/command-history opening,
                // scrollbar-drag starting, or a split-pane-boundary release that
                // never reaches this pane's `write_input_to_terminal` call) would
                // otherwise strand `anchor`/`end` with `is_selecting = false`,
                // making the next primary press see a stale `has_selection()`
                // and clear instead of starting a new drag. Finalizing collapses
                // a not-yet-dragged point selection (clears everything) or keeps
                // a real range as a completed selection, matching what a normal
                // mouse-release would have done.
                let was_dragging = view_state.selection.is_selecting;
                view_state.selection.finalize_interrupted_drag();
                // This runs on every suppressed frame; only the frame that
                // ends a drag settles a selection. A selection kept from an
                // earlier frame was published then.
                if was_dragging {
                    publish_settled_selection(primary_selection, view_state, input_tx);
                }
            }
        } else {
            let repeat_characters = snap.repeat_keys;
            let result = ui.input(|input_state| {
                write_input_to_terminal(WriteInputParams {
                    input: input_state,
                    snap,
                    input_tx,
                    view_state,
                    pane_life,
                    character_size_x: logical_cell_w,
                    character_size_y: logical_cell_h,
                    pixels_per_point: ppp,
                    terminal_rect,
                    repeat_characters,
                    binding_map,
                    pane_focus: pane_focus_now,
                    recording_ctx,
                    placeholder_rects: &cache.placeholder_hit_rects,
                    key_broadcast_targets,
                    key_identities: &key_identities,
                    macos_option_as_alt: self.macos_option_as_alt,
                    host_platform: HostPlatform::CURRENT,
                    primary_selection,
                    middle_click: self.middle_click_policy(),
                    prompt_click: self.prompt_click,
                    now: std::time::Instant::now(),
                    carry: InputCarryState {
                        last_reported_mouse_pos: cache.previous_mouse_state.clone(),
                        scroll_amount: cache.previous_scroll_amount,
                        held_keys: std::mem::take(&mut self.held_keys),
                    },
                })
            });
            left_mouse_button_pressed |= result.left_mouse_button_pressed;
            middle_click_paste = result.middle_click_paste;
            cache.previous_mouse_state = result.carry.last_reported_mouse_pos;
            cache.previous_scroll_amount = result.carry.scroll_amount;
            self.held_keys = result.carry.held_keys;
            // Text typed after the shortcut waits for the next frame, which
            // must not wait for the next key.
            if self.held_keys.has_handed_on() {
                cache.request_repaint_after(std::time::Duration::from_millis(16));
            }
            deferred_actions = result.deferred_actions;
            reset_refused = result.reset_refused;
        }

        // Blink state must be computed here — cannot call `ui.input` inside
        // the `Arc<CallbackFn>` closure (it must be `Send + Sync`).
        let time = ui.input(|i| i.time);

        // The blink phase is derived relative to the activation anchor (if
        // set), else the global wall clock. The anchor is (re)set by the GUI
        // at the single point where the active pane or active tab changes (see
        // `reset_blink_anchor_on_activation` in `app_impl`), so a
        // freshly-activated OR freshly-revealed pane starts in the visible
        // ("on") half regardless of the global cycle — no cursor-appear lag on
        // pane switch or tab switch. The anchor is captured lazily on the
        // first render after activation, when a valid `time` is available.
        //
        // A focus regain re-anchors the blink exactly as an activation reset
        // does, so the regained (now solid) cursor starts visible. The whole
        // derivation (focus, appearance, anchor, raw phase) is
        // `frame_cursor_state`, which is unit-tested.
        let frame_cursor = frame_cursor_state(&CursorStateInputs {
            pane_focus: pane_focus_now,
            window_focus,
            previous_focus: cache.previous_cursor_focus,
            activation_reset: ActivationBlinkReset::from_bool(
                view_state.cursor_blink_reset_pending,
            ),
            snapshot_visible: CursorVisibility::from_bool(snap.show_cursor),
            echo: EchoState::from_echo_off(is_echo_off),
            style: &snap.cursor_visual_style,
            unfocused_style: self.unfocused_cursor_style,
            time,
            anchor: view_state.cursor_blink_anchor,
        });
        view_state.cursor_blink_anchor = frame_cursor.anchor;
        // `frame_cursor_state` consumes any pending activation reset.
        view_state.cursor_blink_reset_pending = false;
        let cursor_focus_now = frame_cursor.focus;
        let raw_cursor_blink = frame_cursor.raw_blink;

        // Search: request the full buffer from the PTY thread when needed,
        // and let the search thread work on it. The reply is taken even while
        // search is closed, so a late one is not kept and its cost is known.
        // Nothing here waits for the search.
        let reply = take_reply(search_buffer_rx, &mut view_state.search_state);
        if view_state.search_state.is_open {
            // Corpus exchange. `step_corpus` accepts whatever the PTY thread
            // has sent (matches are stable row numbers, so a slightly old
            // corpus is correct for the rows it holds) and asks for a fresh one
            // only when the buffer has changed since and the last request is
            // old enough. At scrollback capacity the extent advances with every
            // evicted row, so a reply that must equal the live extent is never
            // accepted.
            match view_state.search_state.step_corpus(
                reply,
                snap.extent(),
                snap.output_generation,
                view_state.applied_reflow,
                time,
            ) {
                crate::gui::view_state::CorpusRequest::Send => {
                    if let Err(e) = input_tx.send(InputEvent::RequestSearchBuffer) {
                        error!("Failed to request search buffer from PTY: {e}");
                        view_state.search_state.corpus_request_failed();
                    }
                }
                // The corpus is stale but the throttle holds the request back.
                // Nothing else wakes an idle window, so ask for the frame that
                // makes the trailing request.
                crate::gui::view_state::CorpusRequest::RetryAfter(remaining) => {
                    cache.request_repaint_after(remaining);
                }
                crate::gui::view_state::CorpusRequest::NotNeeded => {}
            }

            view_state
                .search_state
                .advance_search(view_state.applied_reflow);
        }

        // Cursor-only state captured before the PaintCallback closure (which
        // requires `Send + Sync + 'static`).  `is_cursor_only` is moved into
        // the closure below. The decoration data itself (including the
        // patched-in cursor quad) lives in `RenderState::deco_verts` and is
        // read fresh by the closure — it is not captured here, so it always
        // reflects whatever was last written to it.
        let mut is_cursor_only = false;
        // A frame that draws nothing (skipped, or reusing the last upload)
        // leaves no branch from an earlier frame behind.
        #[cfg(test)]
        {
            cache.last_frame_rebuild_branch = RebuildBranch::Other;
        }

        // How the cursor is drawn. Hidden when the terminal has hidden it
        // (DECTCEM ?25l); otherwise solid when focused, and styled by
        // `[cursor] unfocused_style` when the pane or window is not focused.
        // At a password prompt (echo off) whatever would be drawn becomes
        // `Locked`: the pane paints a lock glyph in its place.
        let mut cursor_appearance = frame_cursor.appearance;

        // ── Command-block folding ─────────────────────────────
        //
        // Compute the per-frame fold-range list from the snapshot's
        // `command_blocks` and the GUI-local `folded_blocks` set, then build
        // a `RowMap` that translates between snapshot-row space (what the
        // PTY/buffer produced) and rendered-row space (what we actually paint,
        // with folded ranges collapsed to single placeholder rows).
        //
        // A folded range collapses to a placeholder row at its slot.
        // `compute_fold_ranges` produces ranges in **buffer-absolute** row
        // space (because `CommandBlock` row fields are buffer-absolute).
        // `RowMap` works in **snapshot-row** space `[0, term_height)`.
        // Translate before constructing the map; otherwise ranges with
        // `start_row >= term_height` are silently dropped and the fold
        // becomes a visual no-op.
        // Fold-aware window layout for this frame: with command-block folds in
        // view the PTY flattens `window_extra_rows` extra rows ABOVE the normal
        // visible window so the screen can be filled after collapsing folds
        // (see `TerminalSnapshot::window_extra_rows`).  `FoldLayout` centralises
        // the buffer/snapshot/rendered/screen row mapping; the renderer paints
        // the bottom `term_height` rendered rows so the live bottom is pinned.
        // When no fold is in view (`window_extra_rows == 0`) `render_skip == 0`
        // and rendering is identical to the unfolded path.
        let layout = FoldLayout::new(snap, &view_state.folded_blocks);
        let flat_window_start = layout.flat_window_start;
        let render_skip = layout.render_skip;
        let row_map = &layout.row_map;
        // Hints mode searches, follows the screen and reads its keys here,
        // where the frame's row layout is known.
        let mut hints_frame =
            crate::gui::hints::advance(ui, &mut view_state.hints, snap, &layout, hints_input);
        if let Some(text) = hints_frame.copy.take() {
            ui.ctx().copy_text(text);
            copied_to_clipboard = true;
        }
        let open_address = hints_frame.open.take();
        // Per-frame epoch: a stable hash of the sorted, non-overlapping ranges
        // list (plus the bottom-anchor skip).  When the user folds or unfolds a
        // block — or scrolls such that the visible fold span changes — this
        // changes, and we use it below to invalidate the vertex cache (the
        // rendered row layout has shifted).
        let fold_epoch: u64 = {
            use std::hash::{Hash, Hasher};
            let mut h = rustc_hash::FxHasher::default();
            for r in row_map.ranges() {
                r.command_block_id.hash(&mut h);
                r.start_row.hash(&mut h);
                r.end_row.hash(&mut h);
            }
            render_skip.hash(&mut h);
            h.finish()
        };

        // One live-profiling observation begins per `show()`
        // call, once the raw/resolved rebuild outcome for THIS frame is
        // known below. `LiveRenderProfile::start` is given that raw/resolved
        // classification directly and retains it internally, so only the
        // resulting token needs to be carried forward to the paint
        // callback -- see `LiveRenderProfile::complete`'s doc for why it
        // takes back only the token and uploads, not the classification a
        // second time.
        //
        // Stays `None` on a `skip_draw` frame and permanently on a
        // non-`frame-profiling` build. `skip_draw` is deliberately NOT
        // classified into an observation of its own: `evaluate_frame_dirty_state`
        // never runs on such a frame, so there is no `VertexRebuild`
        // decision to mirror into a `RawRebuildDecision` -- the pane's
        // `PaintCallback` (still registered unconditionally below) simply
        // redraws whatever GPU buffers already exist, which is not CPU
        // render work this profiler measures. This is the "explicitly
        // justified" alternative to starting a token for every `show()`
        // call: forcing a classification here would misrepresent a frame
        // where no rebuild decision was made at all. Whenever a token IS
        // started below, the very same `show()` call unconditionally
        // registers the matching `PaintCallback` a token could complete
        // (see the registration further down) -- so a started token is
        // never orphaned by construction; the only way it goes unpainted
        // is the genuine `FrameDamage::None` case `LiveRenderProfile`'s
        // module doc describes, which this state machine already handles.
        #[cfg(feature = "frame-profiling")]
        let mut profiling_token: Option<PaneFrameToken> = None;

        // The cursor as drawn this frame, recorded into the cache's baselines
        // once at the end of `show()`. `Skipped` on a `skip_draw` frame, where
        // no dirty evaluation (and no draw) ran and so every cursor baseline is
        // left describing the last frame that did draw.
        let bg_image_style = BackgroundImageStyle {
            opacity: bg_image_opacity,
            mode: bg_image_mode,
        };
        let cursor_frame = if snap.skip_draw {
            CursorFrame::Skipped
        } else {
            // See `evaluate_frame_dirty_state`'s doc for the full rationale
            // behind every flag and translation computed here; this call
            // site only destructures the result back into the same local
            // names the two branches below (and the post-branch animation
            // bookkeeping) already expect.
            // How each shape of extra cursor is drawn: the main cursor's
            // inputs minus its visibility (DECTCEM and echo-off hide only the
            // main cursor).
            let extra_appearances = ExtraCursorAppearances::resolve(&CursorAppearanceInputs {
                snapshot_visible: CursorVisibility::from_bool(snap.show_cursor),
                echo: EchoState::from_echo_off(is_echo_off),
                focus: cursor_focus_now,
                style: snap.cursor_visual_style.clone(),
                unfocused_style: self.unfocused_cursor_style,
            });
            // The extras this frame draws and the text they recolour, built
            // before the dirty decision because a change in the recoloured
            // text is one of its inputs. The cursor colour and the effective
            // blink phase are the ones the main cursor is drawn with.
            let cursor_color = main_cursor_color(snap);
            let effective_blink = effective_cursor_blink_phase(raw_cursor_blink, cursor_focus_now);
            let extra_frame = build_extra_cursor_frame(&ExtraCursorFrameInputs {
                snap,
                layout: &layout,
                appearances: &extra_appearances,
                main_color: cursor_color,
                blink_on: effective_blink,
            });
            let dirty = evaluate_frame_dirty_state(
                &FrameDirtyContext {
                    snap,
                    cache,
                    render_state,
                    layout: &layout,
                    fold_epoch,
                    command_blocks_config,
                    window_fill,
                    bg_image: bg_image_style,
                },
                view_state,
                FrameDirtyGeometry {
                    pane_rect,
                    terminal_rect,
                    gutter_inset,
                    logical_cell_h,
                },
                CursorFrameInputs {
                    blink: raw_cursor_blink,
                    appearance: cursor_appearance.clone(),
                    extra_follow_appearance: extra_appearances.follow_main().clone(),
                    extra_text: cache.previous_extra_cursors.text_change(&extra_frame.text),
                    focus: cursor_focus_now,
                    trail_enabled: self.toggles.cursor_trail,
                    trail_duration: self.cursor_trail_duration,
                },
            );
            // The text under the main cursor, recoloured by `cursor_text`
            // while the cursor is a solid block settled on its cell: the same
            // seam as the extras' text, with a baseline of its own. Decided in
            // `evaluate_frame_dirty_state`, after the trail glide advanced.
            let cursor_text_now = dirty.cursor_text;
            let current_selection = dirty.current_selection;
            let screen_selection = dirty.screen_selection;
            let search_epoch = dirty.search_epoch;
            let command_block_hover_rows_early = dirty.command_block_hover_rows;
            let cursor_state_changed = dirty.cursor_state_changed;
            cursor_appearance = dirty.cursor_appearance;
            let cursor_x_scale = dirty.cursor_x_scale;
            // Draw params shared by the cursor-only and full-rebuild paths.
            // `col`/`row` are the trail-animated visual coordinates, and the
            // cursor's pixel origin (for the damage rect below) is derived
            // from these same params via `pixel_origin`. `appearance` is the
            // focus-resolved appearance with fold/off-screen visibility
            // already applied, and `blink_on` is the focus-pinned phase
            // `evaluate_frame_dirty_state` derived from the raw one.
            // The extras ride in the same cursor tail as the main cursor, one
            // draw run per drawn run; `extra_quads` is the extent of each,
            // for this frame's damage and the next frame's baseline.
            let ExtraCursorFrame {
                draws: extra_draws,
                text: extra_text,
            } = extra_frame;
            let extra_quads = extra_cursor_quads(&extra_draws, cell_w, cell_h);
            // The rows whose recoloured text differs from what is on screen
            // (empty when it does not).
            let mut extra_text_rows = cache.previous_extra_cursors.text_damage_rows(&extra_text);
            // The main cursor's recoloured cell, old and new, joins them.
            extra_text_rows.extend(cursor_text_damage_rows(
                cache.previous_cursor_text,
                cursor_text_now,
            ));
            extra_text_rows.sort_unstable();
            extra_text_rows.dedup();
            // What the foreground pass recolours: the extras' text plus the
            // main cursor's, which yields to an extra on the same cell.
            let fg_text =
                cursor_text_now.map(|text| extra_text.with_run_unless_covered(text.run()));
            let cursor_draw = CursorDrawParams {
                appearance: cursor_appearance.clone(),
                col: view_state.cursor_visual_col,
                row: view_state.cursor_visual_row,
                color: cursor_color,
                x_scale: cursor_x_scale,
                blink_on: dirty.cursor_blink_phase,
                // A lock covers the cells its glyph spans; an ordinary
                // cursor, the text sizing block it is on.
                block: if cursor_appearance == CursorAppearance::Locked {
                    Some(password_lock::lock_extent(
                        ui.painter(),
                        logical_cell_h,
                        (cell_w_f, row_h_f),
                        ppp,
                    ))
                } else {
                    snapshot_cursor_block(snap)
                },
                extras: extra_draws,
            };
            // The extras on screen after this frame, set by whichever arm below
            // redrew the cursor tail. `None` when no arm did, so the baseline
            // keeps describing what is still on screen.
            let mut extras_redrawn: Option<DrawnExtras> = None;
            let cursor_animating = dirty.cursor_animating;
            let anim_tick = dirty.image_anim_tick;
            // The cursor quad on screen after this frame. The no-op reuse
            // branch redraws nothing, so the previous quad stays on screen;
            // each arm that rebuilds cursor geometry overwrites this with what
            // it actually emitted.
            let mut drawn_quad = cache.previous_cursor_quad;

            // Default: this pane rendered no change (the no-op reuse branch).
            // The cursor-only and full-rebuild branches below overwrite this
            // with the appropriate `PaneFrameDamage`.
            cache.last_frame_cursor_damage = crate::gui::renderer::PaneFrameDamage::Unchanged;

            // Hoisted out of the cursor-only arm (it is shared with the bounded-damage arm):
            // the bounded-damage full-rebuild arm below needs the same
            // viewport-to-framebuffer-pixel conversion to build its
            // `PaneFrameDamage::Region` rects, and computing it twice risked
            // the two arms silently drifting apart on the exact conversion.
            // `viewport_framebuffer_geometry` is also reused, recomputed,
            // by the search-overlay popup-rect conversion further below,
            // which runs outside this `!snap.skip_draw`
            // block and so cannot see this local binding.
            let (vp_left_px, vp_top_px, fb_height_px) =
                viewport_framebuffer_geometry(ui, terminal_rect, ppp);
            // The viewport's own size, which bounds every cursor damage rect.
            let pane_px = (terminal_rect.width() * ppp, terminal_rect.height() * ppp);

            // Avoiding the multi-pane fan-out: this pane's own
            // rect, so a full rebuild below can report bounded damage
            // instead of escalating the whole frame to `Full`. See
            // `full_pane_rebuild_damage_rect`'s doc comment for why.
            let pane_rect_damage = full_pane_rebuild_damage_rect(
                pane_rect,
                terminal_rect,
                ppp,
                vp_left_px,
                vp_top_px,
                fb_height_px,
            );

            // Whether -- and how -- this frame's full rebuild (if any) can
            // report bounded damage, decided BEFORE the (identical either
            // way) rebuild body runs below. `VertexRebuild::Bounded` means
            // "full rebuild, bounded *damage*": the rebuild
            // itself never changes shape or becomes partial -- the vertex
            // upload stays whole-buffer because no instance buffer has a
            // fixed per-row stride (a fixed-stride relayout was measured
            // and refuted; see `Documents/DESIGN_DECISIONS.md`,
            // "Performance Parity and the `RowStore`").
            let full_rebuild = decide_full_rebuild(
                dirty.rebuild,
                dirty.observations,
                PriorVertexState::of(render_state),
            );

            // The raw `VertexRebuild` decision and its
            // resolved render-work class are both known now -- before
            // either candidate branch below runs -- so record them into a
            // fresh profile token here. `ChangedRows::bounded_row_count`
            // supplies `VertexRebuild::Bounded`'s row count (including the
            // `ChangedRows::None` zero case); `full_rebuild`'s `Some`/`None`
            // resolution supplies `ReevaluateFullRebuild`'s outcome.
            // Profiling reads these already-computed decisions; it does
            // not recompute or influence them.
            #[cfg(feature = "frame-profiling")]
            {
                let raw = match dirty.rebuild {
                    VertexRebuild::CursorOnly => RawRebuildDecision::CursorOnly,
                    VertexRebuild::Bounded => RawRebuildDecision::Bounded {
                        changed_row_count: dirty.changed_rows.bounded_row_count(),
                    },
                    VertexRebuild::ReevaluateFullRebuild => {
                        RawRebuildDecision::ReevaluateFullRebuild {
                            resolved: if matches!(full_rebuild, Some(FullRebuildDamage::Full)) {
                                ReevaluatedRebuild::Full
                            } else {
                                ReevaluatedRebuild::Reuse
                            },
                        }
                    }
                };
                let class = resolve_render_work_class(raw);
                let mut guard = render_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let token = guard.live_profile.start(raw, class);
                // The stale-token sweep inside `start` above may have just
                // finalized a PREVIOUS token as unpainted and crossed a
                // `FLUSH_EVERY` boundary doing so -- check here, not only
                // from the paint callback's `complete` call site below, or
                // that boundary is lost forever (see `LiveRenderProfile::take_flush_signal`'s doc).
                maybe_log_live_render_profile_flush(&mut guard.live_profile, pane_id);
                drop(guard);
                profiling_token = Some(token);
            }

            if matches!(dirty.rebuild, VertexRebuild::CursorOnly) {
                // Fast path: build just the cursor quad and stash it.
                let cursor_verts = build_cursor_verts_only(cell_w, cell_h, &cursor_draw);
                is_cursor_only = true;
                #[cfg(test)]
                {
                    cache.last_frame_rebuild_branch = RebuildBranch::CursorOnly;
                }

                // The frame-damage rect: the region that actually changed
                // this frame, so the windowing layer can skip the full clear
                // and present only this rect. It is the union of the quad
                // drawn last frame (its pixels are erased or replaced, and
                // the glyph under it revealed) and the quad drawn now. The
                // previous quad is taken from what was actually drawn, not
                // re-derived from the real cursor position, so a glide step
                // that leaves the real position unchanged still repaints
                // the pixels the last step covered.
                //
                // The extras join it as their own rects, one per run drawn
                // last frame (erased) and per run drawn now, but only when
                // what they draw changed: an unchanged extra is already
                // correct on screen.
                cache.last_frame_cursor_damage = cursor_only_damage_with_extras(
                    CursorQuadRect::of(&cursor_draw, cell_w, cell_h, pane_px),
                    cache.previous_cursor_quad,
                    ExtraQuads::changed_since(
                        &extra_quads,
                        &snap.extra_cursors,
                        extra_appearances.follow_main(),
                        &cache.previous_extra_cursors,
                    ),
                    (vp_left_px, vp_top_px, fb_height_px),
                );
                // The foreground is not rebuilt here, which is sound because
                // `extra_text` equals the baseline's: a frame whose recoloured
                // text differs is never cursor-only.
                extras_redrawn = Some(DrawnExtras {
                    quads: extra_quads,
                    text: extra_text,
                });
                cache.previous_cursor_text = cursor_text_now;

                let mut rs = render_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                // We replace the cursor geometry in the CPU copy so that the
                // GPU upload sees the current cursor, and record its new
                // range for the next cursor-only patch.
                // (`None` cannot reach here -- see
                // `patch_cursor_only_deco_verts`.)
                let range = rs.cursor_vert_range;
                let patched =
                    patch_cursor_only_deco_verts(&mut rs.deco_verts, range, &cursor_verts);
                rs.cursor_vert_range = Some(patched);
                drop(rs);
                drawn_quad = CursorQuadRect::drawn(&cursor_draw, cell_w, cell_h, patched, pane_px);
            } else if let Some(full_rebuild_damage) = full_rebuild {
                // Full rebuild path: the whole pane changed, so the frame
                // must clear + present fully -- or, when the change is
                // bounded to known rows, a smaller region.
                // `cache.last_frame_cursor_damage` is assigned once, at the
                // end of this branch, once `full_rebuild_damage` (decided
                // above, before this identical-either-way rebuild ran) can
                // be turned into the actual `PaneFrameDamage`.
                {
                    #[cfg(feature = "frame-profiling")]
                    let shaping_timer = freminal_windowing::frame_times::time(
                        freminal_windowing::frame_times::AppPhase::Shaping,
                    );
                    let shaped_lines = cache.shaping_cache.shape_visible(
                        &VisibleContent {
                            chars: &snap.visible_chars,
                            widths: &snap.visible_widths,
                            tags: &snap.visible_tags,
                            clusters: &snap.clusters,
                            term_width: snap.term_width,
                            line_widths: &snap.visible_line_widths,
                            // The fold placeholders below are built after this
                            // call, so none of them is ever keyed.
                            row_keys: layout.row_keys(snap),
                        },
                        &mut self.font_manager,
                        cell_w_f,
                        ligatures,
                    );
                    #[cfg(feature = "frame-profiling")]
                    drop(shaping_timer);

                    // ── Apply folding to shaped_lines ─────────────────────────
                    //
                    // The renderer iterates `shaped_lines` by enumerated index
                    // and treats that index as the screen row.  When folds are
                    // active, the rendered row layout differs from the snapshot
                    // row layout: each folded range collapses to a single
                    // *placeholder* row.  Build a new Vec sized to
                    // `rendered_row_count`, mapping each rendered row index back
                    // to its snapshot row (or to a blank placeholder).
                    //
                    // Each placeholder row carries a shaped line of
                    // `"▶ {N} lines hidden — click to unfold"` rendered in a
                    // dim foreground colour (BrightBlack from the active
                    // palette).  Per-placeholder hit rects are recorded into
                    // `cache.placeholder_hit_rects` so the input handler can
                    // turn primary clicks on those rows into `view_state.unfold()`.
                    cache.placeholder_hit_rects.clear();
                    let rendered_shaped_lines: Vec<Arc<ShapedLine>> = if row_map.ranges().is_empty()
                        && render_skip == 0
                        && snap.window_extra_rows == 0
                    {
                        // No folds and no extra rows: snapshot rows == screen rows.
                        shaped_lines
                    } else {
                        let empty_placeholder = Arc::new(ShapedLine {
                            runs: Vec::new(),
                            line_width: LineWidth::Normal,
                        });
                        let dim_fg = freminal_common::colors::TerminalColor::BrightBlack;
                        // Paint exactly the bottom `term_height` rendered rows
                        // (screen rows). `render_skip` rendered rows are scrolled
                        // off the top so the live bottom stays pinned.
                        let mut out: Vec<Arc<ShapedLine>> = Vec::with_capacity(snap.term_height);
                        for screen in 0..snap.term_height {
                            let rendered = layout.screen_to_rendered(screen);
                            match row_map.rendered_to_snapshot(rendered) {
                                Some(RenderedRow::Snapshot(snap_row)) => {
                                    out.push(
                                        shaped_lines
                                            .get(snap_row)
                                            .cloned()
                                            .unwrap_or_else(|| Arc::clone(&empty_placeholder)),
                                    );
                                }
                                Some(RenderedRow::Placeholder(range)) => {
                                    let text = format_placeholder_text(
                                        range.block_total_rows,
                                        snap.term_width,
                                    );
                                    let shaped = crate::gui::shaping::shape_placeholder_line(
                                        &text,
                                        dim_fg,
                                        &mut self.font_manager,
                                        cell_w_f,
                                        ligatures,
                                    );
                                    out.push(Arc::new(shaped));

                                    // Record the placeholder's hit rect in
                                    // logical pixel coordinates (screen row) so the
                                    // input handler (which sees pointer positions in
                                    // window coordinates) can hit-test against it
                                    // directly.
                                    let screen_f = screen.approx_as::<f32>().unwrap_or(0.0);
                                    let row_top =
                                        screen_f.mul_add(logical_cell_h, terminal_rect.min.y);
                                    let rect = Rect::from_min_size(
                                        egui::pos2(terminal_rect.min.x, row_top),
                                        egui::vec2(terminal_rect.width(), logical_cell_h),
                                    );
                                    cache
                                        .placeholder_hit_rects
                                        .push((rect, range.command_block_id));
                                }
                                None => {
                                    out.push(Arc::clone(&empty_placeholder));
                                }
                            }
                        }
                        out
                    };

                    // Build search match highlights from the current search state.
                    // Only matches within the flattened window are included, with
                    // rows converted from logical row numbers to snapshot-relative.
                    let snap_rows = snap.term_height.saturating_add(snap.window_extra_rows);
                    let search_highlights_snap: Vec<MatchHighlight> = matches_to_highlights(
                        &view_state.search_state,
                        snap.row_number_at(flat_window_start),
                        snap_rows,
                    );
                    // Translate from snapshot-row space to screen-row space and
                    // drop highlights inside folded ranges or scrolled off the top.
                    let search_highlights: Vec<MatchHighlight> =
                        if row_map.ranges().is_empty() && render_skip == 0 {
                            search_highlights_snap
                        } else {
                            search_highlights_snap
                                .into_iter()
                                .filter_map(|h| {
                                    let rendered = row_map.snapshot_to_rendered(h.row)?;
                                    let screen = layout.rendered_to_screen(rendered)?;
                                    Some(MatchHighlight { row: screen, ..h })
                                })
                                .collect()
                        };

                    // This frame's search-highlight screen rows,
                    // for `build_bounded_damage`'s union with
                    // `changed_rows`/selection/hover. Derived from
                    // `search_highlights` above -- already snapshot ->
                    // rendered -> screen translated -- rather than
                    // re-translating `MatchSpan`s a second time. Sorted and
                    // deduplicated so a broad search costs at most one entry
                    // per visible row, regardless of full-buffer match count.
                    let mut current_search_screen_rows: Vec<usize> =
                        search_highlights.iter().map(|h| h.row).collect();
                    current_search_screen_rows.sort_unstable();
                    current_search_screen_rows.dedup();

                    // Translate the selection's row indices from snapshot to
                    // bottom-anchored screen space.  If either endpoint sits inside
                    // a folded range or is scrolled off the top, drop the selection
                    // for this frame (it will reappear when the user unfolds /
                    // scrolls back).
                    let screen_selection_rendered =
                        if row_map.ranges().is_empty() && render_skip == 0 {
                            screen_selection
                        } else {
                            screen_selection.and_then(|(sc, sr, ec, er)| {
                                let sr_s =
                                    layout.rendered_to_screen(row_map.snapshot_to_rendered(sr)?)?;
                                let er_s =
                                    layout.rendered_to_screen(row_map.snapshot_to_rendered(er)?)?;
                                Some((sc, sr_s, ec, er_s))
                            })
                        };

                    // This frame's selection screen-row span (inclusive),
                    // for the union-with-selection extension of
                    // `build_bounded_damage`. Derived from
                    // `screen_selection_rendered` above rather than
                    // re-translating `screen_selection` a second time --
                    // that value already performed the identical snapshot
                    // -> rendered -> screen translation, and a second
                    // hand-rolled translation is how these go wrong.
                    //
                    // A text sizing block the selection covers any cell of is
                    // selected whole: its slices are painted as selected and
                    // its rows outside the selection's own rows are in the
                    // span, so they are repainted too (and, kept as the
                    // previous frame's rows, cleared when the selection moves
                    // away). Without a selection or a block this is empty.
                    let selected_blocks = if screen_selection_rendered.is_some() {
                        selected_block_rows(
                            snap.multicells(),
                            snap.row_number_at(flat_window_start),
                            screen_selection,
                            view_state.selection.shape,
                            |snap_row| {
                                if row_map.ranges().is_empty() && render_skip == 0 {
                                    Some(snap_row)
                                } else {
                                    layout
                                        .rendered_to_screen(row_map.snapshot_to_rendered(snap_row)?)
                                }
                            },
                        )
                    } else {
                        Vec::new()
                    };
                    let current_selection_screen_rows =
                        screen_selection_rendered.map(|(_, sr_s, _, er_s)| {
                            rows_with_blocks((sr_s.min(er_s), sr_s.max(er_s)), &selected_blocks)
                        });

                    // ── Command-block hover-row range (current frame) ──
                    //
                    // Determine which OSC 133 block (if any) the mouse is
                    // hovering over and compute its rendered-row span.  The
                    // result is passed into `BackgroundFrame` so the tint
                    // is drawn alongside selection / search highlights in
                    // the same vertex batch.  Disabled when the feature is
                    // off, when the alternate screen is active (command
                    // blocks describe primary-screen rows and must not tint
                    // a full-screen TUI), or when no blocks exist.
                    //
                    // The sole trigger is hovering the command-block gutter
                    // strip.
                    // `command_block_hover_rows` was computed earlier (before the
                    // vertex-rebuild decision) so a hover-only change can force a
                    // rebuild; reuse it here.
                    let command_block_hover_rows = command_block_hover_rows_early;

                    // Acquire the lock early so all vertex builders can write
                    // directly into the persistent `RenderState` Vecs, reusing
                    // their heap allocations (clear+extend pattern) instead of
                    // allocating fresh Vecs every frame.
                    let mut rs = render_state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    // Reborrow through `&mut *rs` so the borrow checker can see
                    // disjoint field accesses (MutexGuard's DerefMut is opaque).
                    let rs_ref: &mut RenderState = &mut rs;

                    // `cursor_range` is the authoritative answer for where the
                    // cursor sits in `deco_verts` (always the final region). It
                    // MUST be stored as returned rather than re-derived from
                    // `cursor_appearance`, which ignores the blink phase and
                    // the cursor's variable length.
                    #[cfg(feature = "frame-profiling")]
                    let vertex_timer = freminal_windowing::frame_times::time(
                        freminal_windowing::frame_times::AppPhase::VertexBuild,
                    );
                    // One decision per frame: the listed colours matter only in
                    // a translucent window with a non-empty list.
                    let listed = ListedBackgrounds::gate(
                        &snap.transparent_background_colors,
                        window_fill.opacity,
                    );
                    let BackgroundBuild {
                        cursor: cursor_range,
                        listed_floats,
                    } = build_background_instances_listed(
                        &BackgroundFrame {
                            shaped_lines: &rendered_shaped_lines,
                            cell_width: cell_w,
                            cell_height: cell_h,
                            ascent: self.font_manager.ascent(),
                            underline_offset: self.font_manager.underline_offset(),
                            strikeout_offset: self.font_manager.strikeout_offset(),
                            stroke_size: self.font_manager.stroke_size(),
                            cursor: &cursor_draw,
                            selection: screen_selection_rendered,
                            selection_shape: view_state.selection.shape,
                            selected_blocks: &selected_blocks,
                            match_highlights: &search_highlights,
                            command_block_hover_rows,
                            term_width_cols: snap.term_width,
                            colors: &snap.resolved_colors,
                            // DECSCNM (whole-screen reverse video)
                            // composes with per-cell SGR-7 by XOR inside the
                            // vertex builders via `effective_fg`/`effective_bg`.
                            screen_inversion: snap.screen_inversion,
                        },
                        listed,
                        &mut rs_ref.bg_instances,
                        &mut rs_ref.deco_verts,
                    );
                    rs_ref.listed_bg_floats = listed_floats;

                    let fg_opts = FgRenderOptions {
                        selection: screen_selection_rendered,
                        selection_shape: view_state.selection.shape,
                        selected_blocks: &selected_blocks,
                        text_blink_slow_visible: view_state.text_blink_slow_visible,
                        text_blink_fast_visible: view_state.text_blink_fast_visible,
                        // See the matching `BackgroundFrame`
                        // construction above for the XOR-compose rationale.
                        screen_inversion: snap.screen_inversion,
                        // With nothing recoloured the pass is unchanged.
                        extra_text: fg_text
                            .as_ref()
                            .or_else(|| (!extra_text.is_empty()).then_some(&extra_text)),
                        term_width_cols: snap.term_width,
                    };
                    let rows_left_out = build_foreground_instances(
                        &rendered_shaped_lines,
                        &mut rs_ref.atlas,
                        &self.font_manager,
                        cell_h,
                        self.font_manager.ascent(),
                        &fg_opts,
                        &snap.resolved_colors,
                        &mut rs_ref.fg_instances,
                    );
                    #[cfg(feature = "frame-profiling")]
                    drop(vertex_timer);
                    // The atlas the foreground instances were just built
                    // against: a cursor-only frame later draws these instances
                    // unchanged, so an epoch that differs from the one logged
                    // at that draw means the instances no longer sample what
                    // they were built from.
                    #[cfg(feature = "frame-profiling")]
                    tracing::debug!(
                        target: "freminal::pane_build",
                        pane = ?pane_id,
                        fg_floats = rs_ref.fg_instances.len(),
                        atlas_epoch = rs_ref.atlas.layout_epoch(),
                        atlas_size = rs_ref.atlas.size(),
                        rows_left_out = ?rows_left_out,
                        "pane vertices rebuilt"
                    );
                    rs_ref.image_layers = build_pane_image_verts(
                        snap,
                        &layout,
                        (cell_w, cell_h),
                        &mut rs_ref.image_verts,
                        &mut rs_ref.image_draw_order,
                    );
                    // Clone the image map into RenderState so the PaintCallback
                    // (which must be Send+Sync+'static) can pass it to the renderer.
                    rs_ref.snap_images.clone_from(snap.images());
                    rs_ref.snap_images_screen = snap.active_screen;
                    // The colours palette-indexed images resolve through at
                    // upload. Built here, once per full rebuild, so a
                    // direct-colour pane pays one small copy and compare per
                    // rebuild and nothing per frame. Replaced (and the
                    // generation bumped) only when they differ exactly.
                    let cursor_colors = CursorImageColors::of(
                        &snap.theme,
                        &snap.resolved_colors,
                        snap.cursor_colors,
                    );
                    rs_ref
                        .image_palette
                        .replace_if_changed(ImagePaletteColors::new(
                            &snap.resolved_colors,
                            cursor_colors,
                        ));
                    // Record the frame each animated image is showing, chosen
                    // by the GUI-side wall-clock playback clock, beside the
                    // shared images rather than in them.
                    // `build_pane_image_verts` above only reads
                    // frame-invariant display dims, so only the texture-upload
                    // path needs the selected frame.
                    let RenderState {
                        snap_images,
                        selected_pixels,
                        ..
                    } = &mut *rs_ref;
                    selected_frame_pixels(
                        snap_images,
                        |id| view_state.selected_frame(snap.active_screen, id),
                        selected_pixels,
                    );
                    rs_ref.cursor_vert_range = Some(cursor_range);
                    drawn_quad =
                        CursorQuadRect::drawn(&cursor_draw, cell_w, cell_h, cursor_range, pane_px);
                    rs_ref.cell_width_px = f32::approx_from(cell_w).unwrap_or(0.0);
                    rs_ref.cell_height_px = f32::approx_from(cell_h).unwrap_or(0.0);
                    // The base fill's opacity is the window's, or the one a
                    // program listed for the pane's default background colour.
                    let pane_background = PaneBackground::resolve(
                        window_fill.color,
                        &snap.resolved_colors,
                        snap.screen_inversion,
                        window_fill.opacity,
                        listed,
                    );
                    rs_ref.bg_opacity = pane_background.opacity;
                    rs_ref.base_fill = pane_background.base_fill;
                    rs_ref.bg_image_opacity = bg_image_opacity;
                    rs_ref.bg_image_mode = bg_image_mode;
                    drop(rs);
                    cache.previous_bg_image = Some(bg_image_style);

                    // Remember what we just rendered: `visible_chars` for the
                    // selection auto-clear's chars-only confirmation comparison
                    // (`frame_dirty.rs`), and `row_epochs` as the baseline the
                    // next frame's `diff_row_epochs` diffs against -- the
                    // primary content-change signal.
                    cache.last_rendered_visible = Some(Arc::clone(&snap.visible_chars));
                    cache.last_rendered_reflow = snap.reflow_latest;
                    let rebuild_cause = RebuildCause::of(&cache.atlas_shortfall, &snap.row_epochs);
                    cache.last_rendered_row_epochs = Some(Arc::clone(&snap.row_epochs));
                    // Rows an earlier build settled without room for that this
                    // one drew: nothing else says their pixels changed, so
                    // the bounded damage below names them. Empty (no
                    // allocation, no per-row work) unless a build settled
                    // short.
                    let revived_rows: Vec<usize> = {
                        let remembered = cache.atlas_shortfall.left_out(snap);
                        if remembered.is_empty() {
                            Vec::new()
                        } else {
                            (0..snap.term_height)
                                .filter(|screen| !rows_left_out.contains(screen))
                                .filter(|&screen| {
                                    layout
                                        .left_out_row(snap, screen)
                                        .is_some_and(|row| remembered.contains(&row))
                                })
                                .collect()
                        }
                    };
                    let (shortfall, response) = cache.atlas_shortfall.after_build(
                        rows_left_out.len(),
                        rebuild_cause,
                        &snap.row_epochs,
                        || LeftOutRows {
                            rows: rows_left_out
                                .iter()
                                .filter_map(|&screen| layout.left_out_row(snap, screen))
                                .collect(),
                            reflow: snap.reflow_latest,
                        },
                    );
                    cache.atlas_shortfall = shortfall;
                    if response == ShortfallResponse::Retry {
                        // Rows that lost a glyph to the atlas are recorded as
                        // never rendered, so the next frame rebuilds those
                        // rows (and only those) and asks for that frame. The
                        // build counts screen rows, which a fold or a scroll
                        // offset shifts from snapshot rows; a row with no
                        // snapshot row of its own sends the whole pane round
                        // again.
                        let marks = RetryMarks::of(&rows_left_out, |screen| {
                            match row_map.rendered_to_snapshot(layout.screen_to_rendered(screen)) {
                                Some(RenderedRow::Snapshot(row)) => Some(row),
                                _ => None,
                            }
                        });
                        cache.last_rendered_row_epochs = match marks {
                            RetryMarks::Rows(rows) => {
                                let mut epochs = snap.row_epochs.to_vec();
                                for row in rows {
                                    if let Some(epoch) = epochs.get_mut(row) {
                                        *epoch = RENDERED_NOTHING_EPOCH;
                                    }
                                }
                                Some(Arc::from(epochs))
                            }
                            RetryMarks::WholePane => None,
                        };
                        cache.request_repaint_after(std::time::Duration::from_millis(16));
                    }
                    cache.previous_theme = Some(snap.theme.clone());
                    cache.previous_resolved_colors = Some(Arc::clone(&snap.resolved_colors));
                    // The effective list, as `frame_dirty` compares it.
                    cache.previous_transparent_background_colors =
                        Some(ListedBackgrounds::effective_colors(
                            &snap.transparent_background_colors,
                            window_fill.opacity,
                        ));
                    cache.previous_screen_inversion = Some(snap.screen_inversion);
                    cache.previous_window_fill = Some(window_fill);
                    // Captured BEFORE the overwrite below so the damage
                    // build a few lines down can still see where THIS
                    // frame's selection was painted last time
                    // -- `previous_selection` and
                    // `previous_selection_screen_rows` are updated in
                    // lockstep here, inside the rebuild body, so both only
                    // advance on a frame that actually drew.
                    let previous_selection_screen_rows = cache.previous_selection_screen_rows;
                    cache.previous_selection = current_selection;
                    cache.previous_screen_selection = screen_selection;
                    cache.previous_selection_screen_rows = current_selection_screen_rows;
                    cache.previous_text_blink_slow_visible = view_state.text_blink_slow_visible;
                    cache.previous_text_blink_fast_visible = view_state.text_blink_fast_visible;
                    cache.previous_search_epoch = search_epoch;
                    // Same capture-before-overwrite shape as selection above.
                    // No screen-space companion field is
                    // needed here: this value is already screen-space, so
                    // there is nothing to keep in lockstep and no pair that
                    // could drift apart.
                    let previous_hover_screen_rows = cache.previous_command_block_hover_rows;
                    cache.previous_command_block_hover_rows = command_block_hover_rows_early;
                    // Same capture-before-overwrite shape as selection/hover
                    // above: only advances the search-overlay
                    // highlight-row baseline on a frame that actually ran
                    // this rebuild body, so a skipped frame cannot advance
                    // it. `replace_highlight_rows` sorts/dedups internally,
                    // so `previous_search_screen_rows` is guaranteed sorted
                    // and deduplicated even though `current_search_screen_rows`
                    // (above) already was.
                    let previous_search_screen_rows = cache
                        .search_damage
                        .replace_highlight_rows(current_search_screen_rows.clone());
                    cache.previous_term_width = snap.term_width;
                    cache.previous_term_height = snap.term_height;
                    cache.previous_fold_epoch = fold_epoch;
                    // Record exactly which selected-frame pixel buffers were just
                    // uploaded, so the next frame's
                    // `image_pixels_changed` comparison is against fresh state —
                    // otherwise a one-off pixel mutation would pin the pane in
                    // the full-rebuild path forever.
                    cache.last_rendered_image_pixel_ptrs =
                        build_image_pixel_ptrs(snap.active_screen, snap.images(), |id| {
                            view_state.selected_frame(snap.active_screen, id)
                        });
                    // The cursor colours the indexed-image textures resolve
                    // under as of this rebuild; see the field's doc for why
                    // only this block records it.
                    cache.last_rebuild_cursor_colors = Some(cursor_colors);

                    cache.last_frame_cursor_damage = match full_rebuild_damage {
                        // Report this pane's OWN rect
                        // rather than escalating the whole frame to `Full`,
                        // so a busy pane in a split no longer forces a full
                        // clear + present of every sibling. `pane_rect_damage`
                        // is `None` only when the pane's own bounds are
                        // degenerate, in which case `Full` is the correct,
                        // safe fallback.
                        FullRebuildDamage::Full => pane_damage_for_full_rebuild(pane_rect_damage),
                        FullRebuildDamage::Bounded => {
                            // `Unchanged` is the accurate
                            // terminal-band contribution -- not a fallback --
                            // only when search is the SOLE bounded source
                            // this frame and its own highlight-row union
                            // comes out empty too (no visible matches before
                            // or after). The floating popup's own damage is
                            // unioned in separately, at the per-pane-frame
                            // level (see the search-overlay block below).
                            // Selection/hover/row sources keep the existing
                            // `Full` fallback -- see `EmptyBoundedDamage`'s
                            // doc comment.
                            let empty_fallback =
                                empty_bounded_fallback(dirty.observations, &dirty.changed_rows);
                            let bounded = build_bounded_damage(
                                &dirty.changed_rows,
                                BoundedDamageSpans {
                                    text_override_rows: &extra_text_rows,
                                    revived_rows: &revived_rows,
                                    current_selection: current_selection_screen_rows,
                                    previous_selection: previous_selection_screen_rows,
                                    current_hover: command_block_hover_rows_early,
                                    previous_hover: previous_hover_screen_rows,
                                    current_search_rows: &current_search_screen_rows,
                                    previous_search_rows: &previous_search_screen_rows,
                                    // The cursor's quads contribute only when
                                    // cursor state changed; otherwise
                                    // search-only empty damage must remain
                                    // `Unchanged`.
                                    current_cursor_quad: cursor_state_changed
                                        .then_some(drawn_quad)
                                        .flatten(),
                                    previous_cursor_quad: cursor_state_changed
                                        .then_some(cache.previous_cursor_quad)
                                        .flatten(),
                                },
                                row_map,
                                &layout,
                                RowDamageGeometry {
                                    row_h_f,
                                    viewport_width_px: terminal_rect.width() * ppp,
                                    vp_left_px,
                                    vp_top_px,
                                    fb_height_px,
                                },
                                empty_fallback,
                            );
                            // The extras' old and new runs join the bound
                            // when they changed, as the main cursor's quads do.
                            with_extra_cursor_damage(
                                bounded,
                                if cursor_state_changed {
                                    ExtraQuads {
                                        current: &extra_quads,
                                        previous: &cache.previous_extra_cursors.quads,
                                    }
                                } else {
                                    ExtraQuads::NONE
                                },
                                vp_left_px,
                                vp_top_px,
                                fb_height_px,
                            )
                        }
                    };
                    extras_redrawn = Some(DrawnExtras {
                        quads: extra_quads,
                        text: extra_text,
                    });
                    cache.previous_cursor_text = cursor_text_now;
                }
            }
            // else: neither path applies (content unchanged, cursor
            // unchanged, selection unchanged, buffers not empty) -- simply
            // re-draw the existing VBO data, no CPU work at all.

            // Drive the cursor trail animation: request a repaint on the next
            // frame so the interpolation continues smoothly until it completes.
            // Folded into `cache`, not requested on the
            // `Context` directly — see `PaneRenderCache::request_repaint_after`.
            if cursor_animating {
                cache.request_repaint_after(std::time::Duration::from_millis(16));
            }

            // Drive animated image playback: request a repaint when the next
            // frame is due so animations keep advancing while otherwise idle.
            if let Some(due) = anim_tick.next_due {
                cache.request_repaint_after(due);
            }

            // Everything above has consumed the prior baselines (damage reads
            // the previous cursor quad), so it is now safe to replace them with
            // what this frame drew. The extras' baseline moves only when an arm
            // redrew the cursor tail, like the main cursor's quad above.
            if let Some(DrawnExtras { quads, text }) = extras_redrawn {
                cache.previous_extra_cursors = ExtraCursorBaseline {
                    cursors: Arc::clone(&snap.extra_cursors),
                    appearance: extra_appearances.follow_main().clone(),
                    quads,
                    text,
                };
            }
            CursorFrame::Drawn(DrawnCursor {
                blink_phase: dirty.cursor_blink_phase,
                focus: cursor_focus_now,
                pos: snap.cursor_pos,
                appearance: cursor_appearance,
                colors: snap.cursor_colors,
                quad: drawn_quad,
                origin: drawn_quad.map(|_| cursor_draw.pixel_origin(cell_w, cell_h)),
            })
        };

        // Update per-frame cursor state for the next frame's comparison. A
        // skipped frame drew nothing, so it leaves every baseline untouched.
        cache.record_cursor_frame(cursor_frame);

        // Allocate the exact terminal rect (in logical points for egui).
        let desired_size = egui::Vec2::new(
            snap.term_width.approx_as::<f32>().unwrap_or(0.0) * logical_cell_w,
            snap.height.approx_as::<f32>().unwrap_or(0.0) * logical_cell_h,
        );
        let (_rect, _response) = ui.allocate_exact_size(desired_size, egui::Sense::hover());
        // Use the terminal area (the full pane minus the command-block gutter
        // strip on the left) as the PaintCallback rect.  The cell-content
        // vertex coordinates are computed relative to (0,0) in physical pixels,
        // so the GL viewport origin must be the terminal rect's left edge —
        // otherwise column 0 would render under the gutter strip.  The right
        // and bottom edges are unchanged, so the post-process shader still
        // covers the full cell area (any sub-cell padding at the right/bottom).
        // The gutter slice itself is painted separately by egui below.
        let rect = terminal_rect;

        // Hand off the draw call to egui's paint phase via PaintCallback.
        // The closure must be `Send + Sync + 'static`, so only `Arc<Mutex<…>>`
        // data (not `FontManager`) may be captured here.  `is_cursor_only` is
        // captured by value (bool is Copy). The decoration vertex data itself
        // is read from `RenderState::deco_verts` inside the closure, not
        // captured separately.
        let render_state_for_cb = Arc::clone(render_state);
        // Authoritative present region: the windowing layer publishes
        // this just before this callback runs. The cursor-only scissor
        // reads it directly, rather than scissoring to this pane's own
        // narrower cursor-damage rect — see the scissor call site below for
        // why that distinction matters.
        let present_region_cb = Arc::clone(present_region);
        #[cfg(feature = "frame-profiling")]
        let pane_id_for_cb = pane_id;
        // The MutexGuard inside the callback intentionally lives through
        // `draw_with_verts` because the renderer and atlas are refs into it.
        #[allow(clippy::significant_drop_tightening)]
        ui.painter().add(egui::PaintCallback {
            rect,
            callback: Arc::new(CallbackFn::new(move |info, painter| {
                // The callback's whole CPU time, including its early return;
                // it nests inside the windowing layer's paint phase.
                #[cfg(feature = "frame-profiling")]
                let _callback_timer = freminal_windowing::frame_times::time(
                    freminal_windowing::frame_times::AppPhase::PaintCallback,
                );
                let gl = &Gl::real(painter.gl());
                let vp = info.viewport_in_pixels();
                let mut rs = render_state_for_cb
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                // A failed init is latched (`should_attempt_init` turns false):
                // it is reported once, through the window's `last_error`
                // channel, rather than retried and re-logged every frame.
                if rs.renderer.should_attempt_init()
                    && let Err(e) = rs.renderer.init(gl)
                {
                    error!("GL init failed: {e}");
                    rs.window_post
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .last_error = Some(format!("Terminal renderer init failed: {e}"));
                }
                if !rs.renderer.initialized() {
                    return;
                }

                // Apply any pending background image changes that arrived from
                // the config-apply path (these need a GL context).
                if let Some(pending) = rs.take_pending_bg_image() {
                    match pending {
                        PendingGpuOp::Load(ref path)
                            if let Err(e) = rs.renderer.update_background_image(gl, path) =>
                        {
                            error!("Failed to load background image: {e}");
                        }
                        PendingGpuOp::Load(_) => {}
                        PendingGpuOp::Clear => rs.renderer.clear_background_image(gl),
                    }
                }

                // Determine the render target framebuffer.
                //
                // When a window-level post-processing shader is active, each pane
                // renders into the shared window FBO (so the shader can composite the
                // full window).  When inactive, panes render directly to egui's FBO.
                let wpr_fbo = {
                    let wpr = rs
                        .window_post
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if wpr.is_active() { wpr.fbo() } else { None }
                };

                // If the window FBO is active, explicitly bind it now.
                // egui has already set viewport/scissor for this pane's sub-rect,
                // which persists across FBO binds.  After drawing, draw_with_verts
                // restores the binding to `restore_fbo` (egui's FBO) so egui
                // state is clean after the callback.
                if wpr_fbo.is_some() {
                    unsafe {
                        gl.bind_framebuffer(glow::FRAMEBUFFER, wpr_fbo);
                    }
                }
                // The restore-FBO is always egui's intermediate FBO, regardless
                // of which FBO we rendered into.
                let restore_fbo = painter.intermediate_fbo();

                // Scissor the GPU redraw to what the windowing layer
                // published as this frame's present region, NOT to
                // this pane's own damage rect (the earlier design for
                // the cursor-only arm). The rest of the framebuffer already
                // holds the previous frame's contents, but on a stale
                // (`buffer_age() > 1`) back buffer the windowing layer's
                // region can be a union covering MORE than just this arm's
                // own declared damage (e.g. a previous frame's cursor
                // position this buffer never received) — scissoring to a
                // narrower rect would silently skip repainting pixels the
                // union says still need it. `PresentRegion::Region` is
                // physical framebuffer pixels, bottom-left origin — the same
                // convention as `glScissor`.
                //
                // Both the cursor-only and full-draw arms below read this
                // *same* value: a full draw that scissored nothing
                // could redraw pixels the clear deliberately skipped over,
                // which then blend against stale (rather than cleared)
                // content when `background_opacity < 1.0`. One region now
                // governs the clip, the clear, and the present for either
                // arm — see `draw_scissored_to_present_region`.
                //
                // egui disables `SCISSOR_TEST` after painting all
                // primitives, and this callback is self-contained, so
                // `draw_scissored_to_present_region` enables it before the
                // draw and disables it again afterwards, leaving GL scissor
                // state as egui expects.
                //
                // `PresentRegion::Full` means the windowing layer could not
                // prove a smaller region was safe (or the surface doesn't
                // support partial present at all) — the whole grid must be
                // redrawn, so neither arm scissors in that case.
                let region = *present_region_cb
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                // The region this draw is scissored to and what it draws from,
                // read at paint time, to set beside the frame's own damage.
                #[cfg(feature = "frame-profiling")]
                tracing::debug!(
                    target: "freminal::pane_paint",
                    pane = ?pane_id_for_cb,
                    cursor_only = is_cursor_only,
                    region = ?region,
                    deco_floats = rs.deco_verts.len(),
                    fg_floats = rs.fg_instances.len(),
                    bg_floats = rs.bg_instances.len(),
                    atlas_epoch = rs.atlas.layout_epoch(),
                    "pane paint"
                );

                // Exactly the uploads the draw call below
                // issues, assigned exactly once inside whichever arm runs.
                // Declared here (rather than a default-initialized `let
                // mut`) so a future arm added without an assignment fails
                // to compile instead of silently finalizing with a stale
                // value. Entirely absent from a default build -- see
                // `DrawUploadCounts`'s doc in `gui::renderer::gpu`.
                #[cfg(feature = "frame-profiling")]
                let frame_uploads: UploadByteCounts;

                let cw = rs.cell_width_px;
                let ch = rs.cell_height_px;
                let background = rs.background();
                let bg_image_opacity = rs.bg_image_opacity;
                let bg_image_mode = rs.bg_image_mode;
                // Split borrow: renderer + atlas are disjoint from the
                // scalar fields, the vertex buffers, and image_draw_order.
                let rs_ref: &mut RenderState = &mut rs;
                let renderer = &mut rs_ref.renderer;
                let atlas = &mut rs_ref.atlas;

                if is_cursor_only {
                    // Cursor-only fast path: bg/fg/image are unchanged and
                    // simply redrawn from the last full rebuild's slot.
                    // `deco_verts` (underline/strike/search/hover/selection/
                    // cursor quads) DOES change every such frame (the cursor
                    // moved/blinked), so it is always fully re-uploaded via a
                    // safe orphan-then-write into its own double-buffer slot
                    // — never patched live with `glBufferSubData` into a
                    // buffer a pending GPU read may still be using.
                    let cursor_only_inputs = CursorOnlyDrawInputs {
                        // The full, current decoration data — already
                        // patched in place with the cursor quad above.
                        deco_verts: &rs_ref.deco_verts,
                        bg_inst_total_floats: rs_ref.bg_instances.len(),
                        listed_bg_floats: rs_ref.listed_bg_floats,
                        fg_total_floats: rs_ref.fg_instances.len(),
                        image_total_floats: rs_ref.image_verts.len(),
                        // Reuse the draw order retained from the last full
                        // rebuild — the cursor-only path does not recompute
                        // image state, so this is the same list
                        // `draw_images` used to emit `rs_ref.image_verts`
                        // last time.
                        image_draw_order: &rs_ref.image_draw_order,
                        image_layers: &rs_ref.image_layers,
                        active_screen: rs_ref.snap_images_screen,
                        viewport_width: vp.width_px,
                        viewport_height: vp.height_px,
                        cell_width: cw,
                        cell_height: ch,
                        background,
                        bg_image_opacity,
                        bg_image_mode,
                    };

                    // The `frame-profiling` arm captures
                    // `draw_with_cursor_only_update`'s returned upload-byte
                    // measurement (dropping the closure body's trailing
                    // semicolon makes it the closure's — and so
                    // `draw_scissored_to_present_region`'s — return
                    // value); the default arm issues the identical call
                    // and discards its (unconditionally computed, but
                    // here-unused) return, exactly as before profiling
                    // existed.
                    #[cfg(feature = "frame-profiling")]
                    {
                        frame_uploads = draw_scissored_to_present_region(gl, region, || {
                            renderer.draw_with_cursor_only_update(
                                gl,
                                atlas,
                                cursor_only_inputs,
                                restore_fbo,
                            )
                        });
                    }
                    #[cfg(not(feature = "frame-profiling"))]
                    draw_scissored_to_present_region(gl, region, || {
                        renderer.draw_with_cursor_only_update(
                            gl,
                            atlas,
                            cursor_only_inputs,
                            restore_fbo,
                        );
                    });
                } else {
                    // Full draw path: the vertex slices are passed by
                    // reference (no cloning) alongside the mutable
                    // renderer and atlas.
                    // See the `is_cursor_only` arm above for
                    // why the two cfg arms differ only in whether the
                    // closure's return value is bound.
                    #[cfg(feature = "frame-profiling")]
                    {
                        frame_uploads = draw_scissored_to_present_region(gl, region, || {
                            renderer.draw_with_verts(
                                gl,
                                atlas,
                                FrameDrawInputs {
                                    bg_instances: &rs_ref.bg_instances,
                                    listed_bg_floats: rs_ref.listed_bg_floats,
                                    deco_verts: &rs_ref.deco_verts,
                                    fg_instances: &rs_ref.fg_instances,
                                    image_verts: &rs_ref.image_verts,
                                    image_draw_order: &rs_ref.image_draw_order,
                                    image_layers: &rs_ref.image_layers,
                                    images: SceneImages {
                                        snap_images: &rs_ref.snap_images,
                                        selected_pixels: &rs_ref.selected_pixels,
                                    },
                                    active_screen: rs_ref.snap_images_screen,
                                    image_colors: &rs_ref.image_palette,
                                    viewport_width: vp.width_px,
                                    viewport_height: vp.height_px,
                                    cell_width: cw,
                                    cell_height: ch,
                                    background,
                                    bg_image_opacity,
                                    bg_image_mode,
                                },
                                restore_fbo,
                            )
                        });
                    }
                    #[cfg(not(feature = "frame-profiling"))]
                    draw_scissored_to_present_region(gl, region, || {
                        renderer.draw_with_verts(
                            gl,
                            atlas,
                            FrameDrawInputs {
                                bg_instances: &rs_ref.bg_instances,
                                listed_bg_floats: rs_ref.listed_bg_floats,
                                deco_verts: &rs_ref.deco_verts,
                                fg_instances: &rs_ref.fg_instances,
                                image_verts: &rs_ref.image_verts,
                                image_draw_order: &rs_ref.image_draw_order,
                                image_layers: &rs_ref.image_layers,
                                images: SceneImages {
                                    snap_images: &rs_ref.snap_images,
                                    selected_pixels: &rs_ref.selected_pixels,
                                },
                                active_screen: rs_ref.snap_images_screen,
                                image_colors: &rs_ref.image_palette,
                                viewport_width: vp.width_px,
                                viewport_height: vp.height_px,
                                cell_width: cw,
                                cell_height: ch,
                                background,
                                bg_image_opacity,
                                bg_image_mode,
                            },
                            restore_fbo,
                        );
                    });
                }

                // Finalize this frame's live-profiling
                // observation now that the actual GL draw above has run.
                // `complete` takes back only the token and the upload
                // counts -- the raw/resolved classification was already
                // recorded by `start` above, against this exact token, so
                // it cannot be reported differently here. `frame_uploads`
                // is exactly what the draw call issued: real
                // per-buffer/per-texture byte counts, not an estimate from
                // any buffer's length. `profiling_token` is `None` on a
                // `skip_draw` frame (no rebuild decision was made, so
                // there is nothing to finalize) and permanently on a
                // non-`frame-profiling` build; a callback that is never
                // invoked at all (this closure's body never runs) leaves
                // its token pending, and the NEXT `show()` call's
                // `LiveRenderProfile::start` finalizes it as unpainted --
                // see that type's module doc.
                #[cfg(feature = "frame-profiling")]
                if let Some(token) = profiling_token {
                    rs.live_profile.complete(token, frame_uploads);
                    // Also checked right after `start()` above -- see that
                    // call site's comment for why a boundary crossed by
                    // the stale-token sweep inside `start` would otherwise
                    // never be logged. `maybe_log_live_render_profile_flush`
                    // itself only actually logs once per crossed boundary
                    // (`LiveRenderProfile::take_flush_signal` consumes the
                    // signal), so calling it from both sites cannot
                    // produce a duplicate log line.
                    maybe_log_live_render_profile_flush(&mut rs.live_profile, pane_id);
                }

                // Log this pane's asynchronous GPU upload/draw
                // timing flush, if one is due. Independent of
                // `frame-profiling`/`profiling_token` -- GPU timing samples
                // are issued and polled unconditionally by the draw call
                // above whenever `gpu-profiling` is enabled, regardless of
                // whether this frame also carried a live-render-work
                // observation.
                #[cfg(feature = "gpu-profiling")]
                if let Some(report) = rs.renderer.take_gpu_timing_flush() {
                    tracing::debug!(
                        target: GPU_TIMING_LOG_TARGET,
                        pane_id = ?pane_id,
                        renderer = %report.renderer_string,
                        capability = ?report.capability,
                        upload_ns_total = report.upload_ns_total,
                        upload_sample_count = report.upload_sample_count,
                        draw_ns_total = report.draw_ns_total,
                        draw_sample_count = report.draw_sample_count,
                        last_latency_frames = report.last_latency_frames,
                        dropped_sample_count = report.dropped_sample_count,
                        unavailable_sample_count = report.unavailable_sample_count,
                        "terminal GPU timing flush"
                    );
                }
            })),
        });

        // ── Scrollbar (visual + interactive) ─────────────────────────
        let scrollbar_outcome = handle_scrollbar(
            snap.scroll_offset,
            snap.max_scroll_offset,
            ui,
            &mut cache.scrollbar_dragging,
        );
        if pointer_claim != PointerClaim::Free {
            cache.scrollbar_dragging = false;
        }
        if let Some(new_offset) = scrollbar_outcome.new_offset
            && pointer_claim == PointerClaim::Free
        {
            view_state.scroll_offset = new_offset;
            let _ = input_tx.try_send(super::input::scroll_event(
                snap,
                &view_state.folded_blocks,
                new_offset,
            ));
        }

        // Publish this frame's geometry + suppressor
        // snapshot for the out-of-frame immediate PTY mouse-report path AND
        // the out-of-frame pointer-motion repaint predicate. `app_impl`
        // lifts this into `PublishedFrameState` immediately after `show()`
        // returns.
        //
        // Deliberately published HERE, after `handle_scrollbar` runs, not
        // back where `suppressors` was built (the original site,
        // before terminal-input processing): `cache.scrollbar_dragging` is
        // mutated BY `handle_scrollbar` (release detection, drag-continue),
        // so reading it before that call published a stale snapshot — a
        // drag that ended earlier this same frame would still publish
        // `scrollbar_drag: true`. Reading it here, after the mutation, is
        // this frame's true value. `scrollbar_hit_rect` is `None` unless
        // the thumb actually rendered this frame (`ScrollbarOutcome`'s own
        // doc). Every other field (`terminal_rect`/`cell_size`/`ppp`/the
        // four non-scrollbar suppressors) is unchanged by anything between
        // the old and new publish sites, so moving this later changes
        // nothing about them.
        // Publish the hover-sensitive targets the cursor-icon resolution
        // below resolves against, from the same sources it reads: the gutter
        // strip rect registered for gutter hover, the fold placeholder hit
        // rects, and the snapshot's OSC 22 shape. The out-of-frame gate asks
        // this description whether the target under the pointer changed, so a
        // target the resolver knows about is covered without a second list.
        // Describes the targets only; the icon is still written once, below.
        cache.hover_targets.refresh(
            gutter_strip.map(crate::gui::geometry_interop::rect_from_egui),
            cache
                .placeholder_hit_rects
                .iter()
                .map(|(rect, _)| crate::gui::geometry_interop::rect_from_egui(*rect)),
            snap.pointer_shape,
        );

        cache.pointer_report_inputs = PanePointerReportInputs {
            terminal_rect,
            cell_size: egui::vec2(logical_cell_w, logical_cell_h),
            pixels_per_point: ppp,
            // Hints mode holds the whole pane, as a modal does.
            modal_or_drag: suppressors.modal_or_drag || suppressors.hints == OverlayState::Open,
            context_menu: suppressors.context_menu,
            search_overlay: suppressors.search_overlay,
            command_history: suppressors.command_history,
            scrollbar_drag: cache.scrollbar_dragging,
            scrollbar_hit_rect: scrollbar_outcome.hit_rect,
        };

        // Like the gutter hover: the scrollbar thumb is painted on
        // the plain egui painter (alpha varies with hover), outside per-pane VBO
        // damage. A hover-alpha change or a rendered->not-rendered vanish must
        // force one Full clear or a Partial present (driven by an unrelated
        // pane's cursor blink) would leave a stale/ghosted thumb.
        // `scrollbar_outcome.hovered` is already the window-exit-corrected
        // signal (the same one the thumb's alpha was painted with), so the
        // paint and this damage decision can never drift a frame apart.
        let current_scrollbar_state = ScrollbarDamageState {
            rendered: scrollbar_outcome.rendered,
            effectively_hovered: scrollbar_outcome.hovered,
            thumb: scrollbar_outcome.thumb_rect,
        };
        let previous_scrollbar_state = ScrollbarDamageState {
            rendered: cache.scrollbar_was_rendered_last_frame,
            effectively_hovered: cache.scrollbar_was_hovered_last_frame,
            thumb: cache.scrollbar_thumb_last_frame,
        };
        let scrollbar_damage =
            scrollbar_damage_decision(current_scrollbar_state, previous_scrollbar_state);
        if scrollbar_damage != ScrollbarDamage::Unchanged {
            // 16ms, not `Duration::ZERO` — see the
            // gutter-hover comment above: scheduling is unchanged (already
            // floored at 16ms by `clamp_repaint_delay`), so this value is
            // scheduling-equivalent to zero.
            cache.request_repaint_after(std::time::Duration::from_millis(16));
        }
        match scrollbar_damage {
            ScrollbarDamage::Unchanged => {}
            ScrollbarDamage::Full => {
                cache.last_frame_cursor_damage = crate::gui::renderer::PaneFrameDamage::Full;
            }
            ScrollbarDamage::ThumbMoved { old, new } => {
                let (vp_left_px, vp_top_px, fb_height_px) =
                    viewport_framebuffer_geometry(ui, terminal_rect, ppp);
                let damage = std::mem::take(&mut cache.last_frame_cursor_damage);
                cache.last_frame_cursor_damage =
                    merge_thumb_move_damage(damage, old, new, |rect| {
                        rect_damage_relative_to_terminal(
                            rect,
                            terminal_rect,
                            ppp,
                            vp_left_px,
                            vp_top_px,
                            fb_height_px,
                        )
                    });
            }
        }
        cache.scrollbar_was_rendered_last_frame = scrollbar_outcome.rendered;
        cache.scrollbar_was_hovered_last_frame = scrollbar_outcome.hovered;
        cache.scrollbar_thumb_last_frame = scrollbar_outcome.thumb_rect;

        // ── Visual bell flash overlay ────────────────────────────────
        // Fold the returned delay into `cache` — see
        // `paint_bell_flash`'s doc comment for why it does not request the
        // repaint on the `Context` directly.
        if let Some(delay) = paint_bell_flash(ui, rect, view_state, snap.visual_bell) {
            cache.request_repaint_after(delay);
        }

        // ── Password-prompt lock indicator ───────────────────────────
        // While echo is off the pane's cursor resolves to
        // `CursorAppearance::Locked`: the renderer draws nothing for it and the
        // lock is painted here, at the rectangle recorded as the cursor's
        // drawn quad. That rectangle is the cursor's own (scroll, fold and
        // visibility resolved, glide position included) and is what the pane's
        // damage is derived from, so the lock needs no position or damage of
        // its own. The quad persists across frames that skip a draw.
        if cache.previous_cursor_appearance == CursorAppearance::Locked
            && let Some((x, y)) = cache.previous_cursor_origin
        {
            let lock_pos = egui::pos2(terminal_rect.min.x + x / ppp, terminal_rect.min.y + y / ppp);
            password_lock::paint_lock(ui, lock_pos, logical_cell_h);
        }

        // ── Command-block status gutter ──────────────────────────────
        // Fill the reserved left strip (`gutter_rect`) with a per-row
        // status color: each visible rendered row maps back to a buffer
        // row; if a command block contains that row, the gutter cell is
        // painted with the block's status color (green = success,
        // red = failure, yellow = running, white = unknown).  Rows in no
        // block render the terminal background (empty gutter).
        //
        // Suppressed on the alternate screen for the same reason the
        // overlays are: the stored blocks describe primary-screen rows.
        // The 4px strip is OUTSIDE the cell grid (`terminal_rect` was
        // shifted right by the inset), so it never overlaps glyph cells.
        cache.gutter_strips.begin_frame(if gutter_inset > 0.0 {
            snap.term_height
        } else {
            0
        });
        if gutter_inset > 0.0
            && command_blocks_config.enabled
            && snap.active_screen == BufferType::Primary
            && !snap.command_blocks.is_empty()
        {
            let win_start = flat_window_start;
            // Running blocks extend only to the cursor's row (the last line of
            // output produced so far), not the bottom of the pane.
            let running_extent = running_block_extent(snap);
            // Iterate on-screen rows (bottom-anchored); map each back through
            // rendered → snapshot → buffer.
            for screen_row_idx in 0..snap.term_height {
                let rendered_row = layout.screen_to_rendered(screen_row_idx);
                // Resolve each rendered row to a status color.  Snapshot
                // rows map back to a buffer row and use row containment;
                // fold placeholders are colored (desaturated) by the
                // folded block's own status, looked up by id.
                let resolved: Option<(CommandStatus, bool)> =
                    match row_map.rendered_to_snapshot(rendered_row) {
                        Some(RenderedRow::Snapshot(snap_row)) => {
                            let buffer_row = win_start + snap_row;
                            crate::gui::command_blocks::gutter_status_for_row(
                                &snap.command_blocks,
                                snap.row_base,
                                buffer_row,
                                running_extent,
                            )
                            .map(|s| (s, false))
                        }
                        Some(RenderedRow::Placeholder(range)) => snap
                            .command_blocks
                            .iter()
                            .find(|b| b.id == range.command_block_id)
                            .map(|b| (b.status(), true)),
                        None => None,
                    };
                let Some((status, desaturate)) = resolved else {
                    continue;
                };
                let (cr, cg, cb) = snap.theme.gutter_color_for(status);
                let color = if desaturate {
                    // Half-alpha for folded placeholder rows so a collapsed
                    // block still shows its status, muted.
                    egui::Color32::from_rgba_unmultiplied(cr, cg, cb, 128)
                } else {
                    egui::Color32::from_rgb(cr, cg, cb)
                };
                let screen_f = screen_row_idx.approx_as::<f32>().unwrap_or(0.0);
                let y0 = screen_f.mul_add(logical_cell_h, terminal_rect.min.y);
                let row_rect = egui::Rect::from_min_max(
                    egui::pos2(gutter_rect.min.x, y0),
                    egui::pos2(gutter_rect.max.x, y0 + logical_cell_h),
                );
                ui.painter().rect_filled(row_rect, 0.0, color);
                cache.gutter_strips.paint(screen_row_idx, color);
            }
        }

        // Damage (BOUNDABLE-NOW): a strip's colour follows its block's status,
        // which changes (a command finishing, a block scrolling under another)
        // with no cell changing, so no content signal covers it. Every row
        // whose painted colour differs from the last frame's, appearing or
        // vanishing included, is damaged at its own strip. With the gutter off
        // the pane's overlay-style change already damages the whole pane, and a
        // zero-width strip has no rectangle to name.
        let (vp_left_px, vp_top_px, fb_height_px) =
            viewport_framebuffer_geometry(ui, terminal_rect, ppp);
        let mut damage_overlay_rect = |rect: egui::Rect| {
            let damage = std::mem::take(&mut cache.last_frame_cursor_damage);
            cache.last_frame_cursor_damage = merge_region_damage(
                damage,
                rect_damage_relative_to_terminal(
                    rect,
                    terminal_rect,
                    ppp,
                    vp_left_px,
                    vp_top_px,
                    fb_height_px,
                ),
            );
        };
        if gutter_inset > 0.0 {
            cache.gutter_strips.end_frame(|row| {
                let top = row
                    .approx_as::<f32>()
                    .unwrap_or(0.0)
                    .mul_add(logical_cell_h, terminal_rect.min.y);
                damage_overlay_rect(egui::Rect::from_min_max(
                    egui::pos2(gutter_rect.min.x, top),
                    egui::pos2(gutter_rect.max.x, top + logical_cell_h),
                ));
            });
        } else {
            cache.gutter_strips.end_frame(|_| {});
        }

        // ── Command-block duration label (gutter-anchored) ─────
        // For each finished block whose duration meets the configured
        // threshold, paint a compact duration label as a floating layer
        // immediately RIGHT of the gutter strip, anchored to the block's
        // LAST visible rendered row.  Anchoring to the last on-screen row
        // (rather than the first) keeps the label visible:
        // the first row scrolls off almost immediately for any command
        // that produces output, whereas the gutter follows the block.
        //
        // Requires the gutter to be present (`gutter_inset > 0`) — the
        // label is positioned against it.  Running blocks (no duration)
        // are skipped.  Suppressed on the alternate screen for the usual
        // reason (stored blocks describe primary-screen rows).
        cache.duration_labels.begin_frame();
        if command_blocks_config.show_duration
            && gutter_inset > 0.0
            && crate::gui::command_blocks::command_block_overlays_visible(
                command_blocks_config.enabled,
                snap.active_screen,
                !snap.command_blocks.is_empty(),
            )
        {
            let threshold = command_blocks_config.duration_threshold();
            let win_start = flat_window_start;
            let win_end = win_start + snap.term_height.saturating_add(snap.window_extra_rows);
            let running_extent = running_block_extent(snap);
            // Drawn on the terminal surface, so it follows the pane's resolved
            // foreground (OSC 10 override or theme) to stay legible on an
            // OSC 11 background.
            let (fg_r, fg_g, fg_b) = snap.resolved_colors.foreground;
            // Muted: ~60% alpha so the label reads without overpowering
            // the underlying cell content.
            let label_color = egui::Color32::from_rgba_unmultiplied(fg_r, fg_g, fg_b, 153);
            let font_id = egui::FontId::monospace(logical_cell_h * 0.75);
            // Floating layer (option a): anchored just inside the cell grid,
            // immediately right of the gutter inset, on the block's last
            // visible row.  It overlays the first cells of that row — a small
            // muted label on the block's bottom line, which follows the block
            // as it scrolls (unlike the old first-row placement).
            let label_x = terminal_rect.min.x + 2.0;
            for block in snap.command_blocks.iter() {
                // `duration()` measures from command-execution start
                // (`executed_at`/OSC 133 C), excluding the user's typing time
                // at the prompt — so instant commands no longer report
                // multi-second durations.  `None` while the block is running.
                let Some(elapsed) = block.duration() else {
                    continue;
                };
                if elapsed < threshold {
                    continue;
                }
                // Anchor on the block's LAST visible row so the label follows
                // the block as it scrolls (see `duration_label_anchor_row`).
                let Some(last_visible_buffer_row) =
                    crate::gui::command_blocks::duration_label_anchor_row(
                        block,
                        snap.row_base,
                        win_start,
                        win_end,
                        running_extent,
                    )
                else {
                    continue; // block entirely outside the viewport
                };
                let snap_row = last_visible_buffer_row.saturating_sub(win_start);
                let Some(screen_row) = row_map
                    .snapshot_to_rendered(snap_row)
                    .and_then(|rendered| layout.rendered_to_screen(rendered))
                else {
                    continue; // last row hidden inside a fold or scrolled off
                };
                let screen_f = screen_row.approx_as::<f32>().unwrap_or(0.0);
                let y = screen_f.mul_add(logical_cell_h, terminal_rect.min.y);
                let pos = egui::pos2(label_x, y);
                let galley = ui.painter().layout_no_wrap(
                    crate::gui::command_blocks::format_command_duration(elapsed),
                    font_id.clone(),
                    label_color,
                );
                let ink = galley
                    .rect
                    .union(galley.mesh_bounds)
                    .translate(pos.to_vec2());
                cache.duration_labels.paint(
                    galley.text(),
                    label_color,
                    ink,
                    &mut damage_overlay_rect,
                );
                ui.painter().galley(pos, galley, label_color);
            }
        }
        // A label that was painted last frame and is not now is damaged where
        // it was.
        cache.duration_labels.end_frame(&mut damage_overlay_rect);

        // ── OSC 9;4 progress indicator ─────────
        // Ghostty-style: a thin bar across the pane's TOP edge, drawn only
        // when the config gate is on and the snapshot reports active
        // progress. Unlike the gutter/duration-label overlays above, this
        // is not tied to command blocks or gated on the primary screen --
        // Ghostty renders it "on top of each split" unconditionally.
        let progress_state = snap.progress.state();
        let progress_active =
            self.toggles.progress_enabled && progress_state != ProgressState::Inactive;
        if progress_active {
            let bar_height_logical = PROGRESS_BAR_HEIGHT_PX / ppp;
            let track_rect = progress_bar_track_rect(pane_rect, bar_height_logical);
            let (r, g, b) = snap.theme.progress_color_for(progress_state);
            let fill_color = egui::Color32::from_rgb(r, g, b);
            if matches!(progress_state, ProgressState::Indeterminate) {
                // Indeterminate: paint a full-width bar with NO marching/
                // marquee animation. A real animated sweep would need a
                // continuously re-armed repaint request and its own
                // moving-extent damage handling -- `merge_region_damage`
                // below relies on the bar's rect being fixed across frames,
                // which a moving sweep would break. Deliberately not
                // supported.
                ui.painter().rect_filled(track_rect, 0.0, fill_color);
            } else {
                // Determinate states (InProgress/Error/Paused): a dim
                // translucent track plus an opaque fill sized to
                // `percent()`, left-anchored.
                let track_color = egui::Color32::from_rgba_unmultiplied(r, g, b, 70);
                ui.painter().rect_filled(track_rect, 0.0, track_color);
                let fill_rect = progress_fill_rect(track_rect, snap.progress.percent());
                ui.painter().rect_filled(fill_rect, 0.0, fill_color);
            }
        }

        // Damage (BOUNDABLE-NOW, see
        // `merge_region_damage`'s doc): only touch
        // `cache.last_frame_cursor_damage` when the bar's active/state/
        // percent fingerprint actually changed since the last frame. An
        // unchanged fingerprint means the previously-presented frame
        // already has the correct pixels here, so there is nothing new to
        // bound -- the same changed-vs-static split the gutter-hover and
        // scrollbar decisions above already use for their own
        // plain-painter overlays.
        let current_progress_fingerprint =
            progress_active.then_some((progress_state, snap.progress.percent()));
        if current_progress_fingerprint != cache.previous_progress {
            let bar_height_logical = PROGRESS_BAR_HEIGHT_PX / ppp;
            let track_rect = progress_bar_track_rect(pane_rect, bar_height_logical);
            let (vp_left_px, vp_top_px, fb_height_px) =
                viewport_framebuffer_geometry(ui, terminal_rect, ppp);
            let bar_damage_rect = rect_damage_relative_to_terminal(
                track_rect,
                terminal_rect,
                ppp,
                vp_left_px,
                vp_top_px,
                fb_height_px,
            );
            let damage = std::mem::take(&mut cache.last_frame_cursor_damage);
            cache.last_frame_cursor_damage = merge_region_damage(damage, bar_damage_rect);
        }
        cache.previous_progress = current_progress_fingerprint;

        // Damage (BOUNDABLE-NOW): the command-block gutter strip and duration
        // labels are painted by the plain egui painter every frame, outside the
        // vertex buffers, and the gutter inset also shifts `terminal_rect`
        // (where the cell grid is drawn). A change to either -- gutter on/off
        // or a label setting -- that does not also change the column count
        // trips no content signal, so the pane would stay `Unchanged` and the
        // new layout would never be presented. Both old and new pixels lie
        // inside this pane's own `pane_rect` (the strip and labels are within
        // it, and the cell grid is drawn within it before and after), so that
        // rect is the complete bound; siblings and chrome are unaffected.
        let overlay_style = CommandBlockOverlayStyle::of(gutter_inset, command_blocks_config);
        let damage = std::mem::take(&mut cache.last_frame_cursor_damage);
        cache.last_frame_cursor_damage = merge_overlay_style_damage(
            damage,
            cache.previous_command_block_overlay_style,
            overlay_style,
            || {
                let (vp_left_px, vp_top_px, fb_height_px) =
                    viewport_framebuffer_geometry(ui, terminal_rect, ppp);
                full_pane_rebuild_damage_rect(
                    pane_rect,
                    terminal_rect,
                    ppp,
                    vp_left_px,
                    vp_top_px,
                    fb_height_px,
                )
            },
        );
        cache.previous_command_block_overlay_style = Some(overlay_style);

        // One line per pane per frame: what this pane reported as damage and
        // how far its content moved since the pane last rendered. The newest
        // row epoch only grows, so two consecutive lines whose epochs differ
        // by more than one content change show that snapshots were skipped
        // between the frames. Off in default builds.
        #[cfg(feature = "frame-profiling")]
        if tracing::enabled!(target: "freminal::pane_damage", tracing::Level::DEBUG) {
            tracing::debug!(
                target: "freminal::pane_damage",
                pane = ?pane_id,
                damage = ?cache.last_frame_cursor_damage,
                cursor_only = is_cursor_only,
                newest_row_epoch = snap.row_epochs.iter().copied().max().unwrap_or(0),
                rendered_row_epochs_len = cache.last_rendered_row_epochs.as_ref().map_or(0, |e| e.len()),
                cursor_quad = ?cache.previous_cursor_quad,
                cursor_visual = ?(view_state.cursor_visual_col, view_state.cursor_visual_row),
                "pane damage"
            );
        }

        // What the pane's buffers hold right after this frame's arm ran, next
        // to what the pane believes it drew and the inputs that decide
        // whether a cursor is drawn at all: the snapshot's cursor position and
        // visibility, the effective blink phase and focus, the arm that ran,
        // and every cursor-coloured quad actually in the decoration buffer.
        // A disagreement between `cursor_quad` above and `cursor_coloured`
        // here is the bug this line exists to catch. Off in default builds.
        #[cfg(feature = "frame-profiling")]
        if tracing::enabled!(target: "freminal::pane_buffers", tracing::Level::DEBUG) {
            let buffers = {
                let rs = render_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                pane_diagnostics::buffers_summary(&rs, main_cursor_color(snap))
            };
            tracing::debug!(
                target: "freminal::pane_buffers",
                pane = ?pane_id,
                arm = if is_cursor_only { "cursor_only" } else { "other" },
                snapshot_cursor = ?snap.cursor_pos,
                show_cursor = snap.show_cursor,
                snapshot_style = ?snap.cursor_visual_style,
                blink_phase = ?cache.previous_cursor_blink_phase,
                focus = ?cache.previous_cursor_focus,
                buffers = %buffers,
                "pane buffers"
            );
        }

        crate::gui::hints::draw(
            ui,
            &mut view_state.hints,
            &hints_frame,
            snap,
            &layout,
            HintsGeometry {
                terminal_rect,
                cell: egui::vec2(logical_cell_w, logical_cell_h),
                pane_rect,
            },
        );

        // ── Search overlay ───────────────────────────────────────────
        // Draw the bar and submit an edited query (outside the !snap.skip_draw
        // block to ensure it fires even on identical content frames). Also update
        // the cross-frame search-overlay damage state
        // unconditionally, every frame the widget runs -- not gated on
        // whether a full rebuild happened -- because the bar's own
        // caret/hover/text content can change independently of any
        // terminal-content rebuild.
        let mut search_popup_rect: Option<crate::gui::renderer::PaneDamageRect> = None;
        let mut search_popup_safety = crate::gui::search::SearchOverlaySafety::Bounded;
        if view_state.search_state.is_open {
            let bar_frame = show_search_bar(ui, view_state, terminal_rect, pane_id, search_input);
            // Through the cache, not the `Context`: ignored pointer motion
            // would otherwise put the frame off.
            if let Some(wait) = bar_frame.changes_in {
                cache.request_repaint_after(wait);
            }
            match bar_frame.action {
                SearchBarAction::Next => {
                    view_state.search_state.next_match();
                    scroll_to_match_and_send(view_state, snap, input_tx);
                }
                SearchBarAction::Prev => {
                    view_state.search_state.prev_match();
                    scroll_to_match_and_send(view_state, snap, input_tx);
                }
                SearchBarAction::Close => {
                    view_state.search_state.close();
                }
                SearchBarAction::None => {}
            }
            // The bar may have just edited the query. Sent now, the search
            // thread's wake brings the frame that shows the result.
            view_state.search_state.submit_query();

            // Convert the bar's shadow-expanded logical paint rect into a
            // `PaneDamageRect`, relative to `terminal_rect` -- the search
            // block runs outside the `!snap.skip_draw` guard that
            // `vp_left_px`/`vp_top_px`/`fb_height_px` were originally
            // computed inside, so they are recomputed here via the shared
            // `viewport_framebuffer_geometry` helper rather than a second
            // hand-rolled version.
            let (search_vp_left_px, search_vp_top_px, search_fb_height_px) =
                viewport_framebuffer_geometry(ui, terminal_rect, ppp);
            match rect_damage_relative_to_terminal(
                bar_frame.paint_rect,
                terminal_rect,
                ppp,
                search_vp_left_px,
                search_vp_top_px,
                search_fb_height_px,
            ) {
                Some(rect) => {
                    search_popup_rect = Some(rect);
                    search_popup_safety = bar_frame.safety;
                }
                None => {
                    // A degenerate/unconvertible current popup rect is an
                    // unbounded safety case for this frame,
                    // not a silently-dropped one.
                    search_popup_safety = crate::gui::search::SearchOverlaySafety::TooltipMayEscape;
                }
            }
        }
        cache
            .search_damage
            .finish_overlay_frame(search_popup_rect, search_popup_safety);

        // ── URL hover detection ───────────────────────────────────────
        //
        // Four gates to minimise work:
        //   1. has_urls — skip everything when no URLs exist (common case).
        //   2. Cell-or-content change — skip URL lookup when the mouse is
        //      still over the same terminal cell AND the snapshot content has
        //      not changed (i.e. the underlying text is identical).
        //   3. Icon-change — skip `output_mut(cursor_icon)` when the icon
        //      has not changed.
        //   4. Click detection always runs against the cached URL so that
        //      Ctrl+click works even when the mouse has not moved.
        if snap.has_urls {
            if let Some((col, row)) = cell_under_pointer_for_url_hover(
                view_state.mouse_position,
                terminal_rect,
                (logical_cell_w, logical_cell_h),
            ) {
                let cell = (col, row);
                let cell_changed = cache.previous_hover_cell != Some(cell);
                // Pointer identity comparison for the snapshot's char buffer.
                // `.addr()` is the explicit, non-`as`-cast form for extracting
                // the pointer's address as a `usize` (stable since Rust 1.84).
                let snap_ptr = Arc::as_ptr(&snap.visible_chars).addr();
                let content_changed_under_mouse = snap_ptr != cache.hover_snap_ptr;
                cache.previous_hover_cell = Some(cell);
                cache.hover_snap_ptr = snap_ptr;

                if cell_changed || content_changed_under_mouse {
                    // Translate the mouse's rendered row to a snapshot row
                    // (folding-aware).  When the mouse hovers over a fold
                    // placeholder row, there is no underlying text to match
                    // against a URL — clear the cache.  When `row` is past
                    // the bottom of the rendered viewport, `rendered_to_snapshot`
                    // returns None and we likewise clear.
                    let snap_row =
                        match row_map.rendered_to_snapshot(layout.screen_to_rendered(row)) {
                            Some(RenderedRow::Snapshot(r)) => Some(r),
                            Some(RenderedRow::Placeholder(_)) | None => None,
                        };
                    cache.cached_hovered_url = snap_row.and_then(|snap_row| {
                        // Recompute the hovered URL: convert the mouse's
                        // display-column position to a flat index into
                        // `visible_chars`, using the O(1) row-offset table.
                        let flat_idx = flat_index_for_cell(
                            &snap.visible_chars,
                            &snap.visible_widths,
                            snap_row,
                            col,
                            &snap.row_offsets,
                        );

                        flat_idx.and_then(|idx| {
                            snap.url_tag_indices
                                .iter()
                                .filter_map(|&ti| snap.visible_tags.get(ti))
                                .find(|tag| tag.start <= idx && idx < tag.end)
                                .and_then(|tag| tag.url.clone())
                        })
                    });
                }

                // Tooltip: show the target URL at the pointer so the user
                // can verify before Ctrl+clicking. Suppressed while the
                // user is actively dragging out a selection so it does
                // not visually fight the selection rectangle.
                if !view_state.selection.is_selecting
                    && let Some(url) = &cache.cached_hovered_url
                {
                    let url_text = url.url.clone();
                    egui::Tooltip::always_open(
                        ui.ctx().clone(),
                        ui.layer_id(),
                        egui::Id::unique("freminal_url_hover_tooltip"),
                        egui::PopupAnchor::Pointer,
                    )
                    .show(|ui| {
                        ui.label(&url_text);
                        // Same pure rule the context menu uses to disable
                        // "Open URL", so both entry points agree.
                        let openable = matches!(
                            crate::gui::link_open::classify_link(&url_text),
                            crate::gui::link_open::LinkOpenDecision::Open
                        );
                        ui.weak(if !openable {
                            "Opening this link is blocked by policy"
                        } else if cfg!(target_os = "macos") {
                            "Cmd+click to open"
                        } else {
                            "Ctrl+click to open"
                        });
                    });
                }

                // Ctrl+click (Cmd+click on macOS) opens the URL.
                if let Some(url) = &cache.cached_hovered_url {
                    let clicked = ui.input(|i| {
                        i.pointer.button_clicked(egui::PointerButton::Primary)
                            && (i.modifiers.ctrl || i.modifiers.mac_cmd)
                    });
                    if clicked && pointer_claim == PointerClaim::Free {
                        crate::gui::link_open::open_link(url.url.clone());
                    }
                }
            } else {
                // Mouse left the terminal area, or is over a
                // sibling pane and never actually entered this one. Only the
                // URL-hover cache is cleared here; the icon itself is
                // resolved once below.
                cache.previous_hover_cell = None;
                cache.cached_hovered_url = None;
            }
        } else {
            // No URLs in the visible window, so nothing can be URL-hovered.
            cache.previous_hover_cell = None;
            cache.cached_hovered_url = None;
        }

        // ── Cursor icon ──────────────────────────────────────────────
        //
        // Every source that wants a say in the pointer shape is gathered here
        // and resolved by one explicit precedence rule, then written exactly
        // once. This replaces four independent unconditional writes whose
        // relative outcome was decided purely by which one happened to run
        // last in `show` -- which silently discarded the command-block
        // gutter's pointing-hand entirely.
        //
        // The write is unconditional because egui resets
        // `output.cursor_icon` to `Default` at the start of every frame.
        let placeholder_hovered = !cache.placeholder_hit_rects.is_empty()
            && view_state.mouse_position.is_some_and(|pos| {
                hit_test_placeholder(&cache.placeholder_hit_rects, pos).is_some()
            });

        // Under hints mode a press only leaves it, so nothing of the pane's
        // is offered as clickable.
        let clickable = !view_state.hints.is_open();
        let pointer_hover = PointerHover {
            command_block_gutter: clickable && gutter_hovered,
            fold_placeholder: clickable && placeholder_hovered,
            url: clickable && cache.cached_hovered_url.is_some(),
        };

        // Only the pane the pointer is actually over may set the icon.
        //
        // `output.cursor_icon` is a single window-wide field, and every pane
        // runs this code every frame. Writing unconditionally therefore means
        // the last pane to render decides the cursor for the entire window,
        // clobbering whatever the pane under the pointer resolved. That made
        // gutter and URL hover appear to work only in whichever pane happened
        // to render last (the bottom of a vertical split), and it also
        // overwrote the cursors egui sets for its own chrome -- the I-beam
        // over a text field, resize arrows over a splitter -- because a pane
        // would stamp its own icon over them after they were set.
        //
        // `rect_contains_pointer` respects layer and clip rect, so a modal
        // drawn above the pane correctly keeps its own cursor. Split-border
        // sensors are not a separate layer -- they overlap the pane
        // geometrically -- so they are excluded explicitly.
        //
        // While an overlay is open (a modal, a menu, a tab drag) the pane
        // suppresses its own input, so a hand or I-beam from it would
        // advertise an action that cannot happen; and an overlay with no
        // layer of its own (a tab being dragged over the pane) would have its
        // cursor overwritten here. The pane abstains and the overlay's owner
        // keeps the icon it set.
        if !ui_overlay_open
            && ui.rect_contains_pointer(pane_rect)
            && split_border_hover == SplitBorderHover::Clear
        {
            let resolved_icon = cursor_icon_for(pointer_hover.resolve(), snap.pointer_shape);
            ui.ctx().output_mut(|output| {
                output.cursor_icon = resolved_icon;
            });
        }

        // ── Drag-and-drop ────────────────────────────────────────────
        cache
            .drop_prompt
            .note(handle_file_drop(ui, terminal_rect, input_tx, pane_life));

        // ── Right-click context menu ─────────────────────────────────
        render_context_menu(
            ui,
            snap,
            view_state,
            ContextMenuSends {
                input_tx,
                primary_selection,
            },
            &mut deferred_actions,
            &mut copied_to_clipboard,
            hold,
        );

        let copy_notice = if copied_to_clipboard {
            CopyNotice::Copied
        } else {
            CopyNotice::None
        };

        PaneShowOutcome {
            left_clicked: left_mouse_button_pressed,
            middle_click_paste,
            copy_notice,
            deferred_actions,
            reset_refused,
            open_address,
        }
    }

    /// Apply config changes that can be hot-reloaded at runtime.
    ///
    /// Called when the user clicks "Apply" in the settings modal. Updates the
    /// font and the cached config values from `new_config`.
    /// Returns `true` if the font config changed, meaning the caller must
    /// clear each pane's `RenderState::atlas` and
    /// `PaneRenderCache::invalidate_content()`.
    ///
    /// Note: this does NOT send a Resize event. When the font changes, the cell
    /// size changes too, and the normal resize detection in `FreminalGui::ui()`
    /// will detect the mismatch between `available_pixels / new_cell_size` and
    /// `view_state.last_sent_size` on the very next frame and send the correct
    /// `InputEvent::Resize` with proper character dimensions.
    pub fn apply_config_changes(&mut self, ctx: &egui::Context, new_config: &Config) -> bool {
        let pixels_per_point = ctx.pixels_per_point();
        let rebuild_result = self
            .font_manager
            .rebuild(new_config, pixels_per_point)
            .unwrap_or_else(|e| {
                error!("fatal: font manager rebuild failed during config apply: {e}");
                crate::recording_exit::exit_fatally(1);
            });
        self.toggles = WidgetDisplayToggles {
            cursor_trail: new_config.cursor.trail,
            progress_enabled: new_config.progress.enabled,
        };
        self.cursor_trail_duration =
            Duration::from_millis(u64::from(new_config.cursor.trail_duration_ms));
        self.unfocused_cursor_style = new_config.cursor.unfocused_style;
        self.macos_option_as_alt = new_config.keyboard.macos_option_as_alt;
        self.primary_on_select = PrimaryOnSelect::from_config(&new_config.selection);
        self.middle_click_paste = MiddleClickPaste::from_config(&new_config.selection);
        self.prompt_click = PromptClickPolicy::from_config(&new_config.shell_integration);

        // Keep this window's egui chrome fonts (menu bar and the rest of its
        // chrome) on the configured family. They are rebuilt for a new family,
        // or for the same one whose font could not be read last time; the size
        // does not enter the chrome definitions.
        self.chrome_fonts
            .update(ctx, new_config.font.family.as_deref());
        rebuild_result.font_changed()
    }

    /// Apply config changes without an egui context.
    ///
    /// Used when the standalone settings window applies changes — the settings
    /// window's egui context is separate from terminal windows, so we cannot
    /// register chrome fonts here.  The font manager rebuild uses the
    /// last-known `pixels_per_point`.  Each terminal window will pick up the
    /// egui chrome font update on its next frame via `flush_egui_fonts_if_dirty`.
    pub fn apply_config_changes_no_ctx(&mut self, new_config: &Config) -> bool {
        let pixels_per_point = self.font_manager.pixels_per_point();
        let rebuild_result = self
            .font_manager
            .rebuild(new_config, pixels_per_point)
            .unwrap_or_else(|e| {
                error!("fatal: font manager rebuild failed during config apply (no-ctx): {e}");
                crate::recording_exit::exit_fatally(1);
            });
        self.toggles = WidgetDisplayToggles {
            cursor_trail: new_config.cursor.trail,
            progress_enabled: new_config.progress.enabled,
        };
        self.cursor_trail_duration =
            Duration::from_millis(u64::from(new_config.cursor.trail_duration_ms));
        self.unfocused_cursor_style = new_config.cursor.unfocused_style;
        self.macos_option_as_alt = new_config.keyboard.macos_option_as_alt;
        self.primary_on_select = PrimaryOnSelect::from_config(&new_config.selection);
        self.middle_click_paste = MiddleClickPaste::from_config(&new_config.selection);
        self.prompt_click = PromptClickPolicy::from_config(&new_config.shell_integration);

        // Mark egui chrome fonts as needing update — will be applied on the
        // next frame when this window's update() runs with a real ctx. Only a
        // family that differs from the one the chrome fonts were built for
        // needs it, or the same one whose font could not be read last time;
        // the size does not enter the chrome definitions.
        if self
            .chrome_fonts
            .needs_update(new_config.font.family.as_deref())
        {
            self.egui_fonts_dirty = true;
        }
        rebuild_result.font_changed()
    }

    /// Apply a font zoom by setting the font manager to `effective_size`.
    ///
    /// Clears the shared shaping cache if the size actually changed.
    /// Returns `true` if the font size changed. When this returns `true`,
    /// the caller must clear each pane's `RenderState::atlas` and
    /// `PaneRenderCache::invalidate_content()` so that all panes force a
    /// full vertex rebuild on the next frame.
    ///
    /// The resize event to the PTY is handled automatically by the existing
    /// resize-detection logic in the render loop (it compares
    /// `available_pixels / cell_size` against `view_state.last_sent_size`).
    pub fn apply_font_zoom(&mut self, effective_size: f32) -> bool {
        self.font_manager
            .set_font_size(effective_size)
            .unwrap_or_else(|e| {
                error!("fatal: font manager could not apply font zoom: {e}");
                crate::recording_exit::exit_fatally(1);
            })
    }

    /// Live-preview an expensive font change (family and/or line height) via
    /// a full [`FontManager::rebuild`].
    ///
    /// Callers reserve this for changes that actually touch family or line
    /// height -- a size-only change should go through the cheaper
    /// [`Self::apply_font_zoom`] instead, exactly as the zoom actions do (the
    /// zoom keys, the Window menu entries and Ctrl + wheel all dispatch the
    /// same zoom `KeyAction`s). `FontManager::rebuild` reads only `config.font.family` /
    /// `config.font.size` / `config.font.line_height`, so it is safe to
    /// build a throwaway [`Config`] carrying just those three values rather
    /// than threading the caller's real (uncommitted) config through here.
    ///
    /// Returns `true` if any font-related state was invalidated, in which
    /// case the caller must clear each pane's `RenderState::atlas` and
    /// `PaneRenderCache::invalidate_content()`. As with
    /// [`Self::apply_config_changes`], no resize event is sent here -- the
    /// normal resize-detection logic notices the character-dimension
    /// mismatch on the next frame and sends the correct
    /// `InputEvent::Resize` on its own.
    pub fn apply_font_preview_rebuild(
        &mut self,
        family: Option<&str>,
        size: f32,
        line_height: f32,
    ) -> bool {
        let pixels_per_point = self.font_manager.pixels_per_point();
        let mut synthetic_config = Config::default();
        synthetic_config.font.family = family.map(str::to_owned);
        synthetic_config.font.size = size;
        synthetic_config.font.line_height = line_height;
        self.font_manager
            .rebuild(&synthetic_config, pixels_per_point)
            .unwrap_or_else(|e| {
                error!("fatal: font manager rebuild failed during font preview: {e}");
                crate::recording_exit::exit_fatally(1);
            })
            .font_changed()
    }

    /// Schedule the egui chrome fonts to be brought in line with the GUI's
    /// config on this window's next frame (see
    /// [`Self::flush_egui_fonts_if_dirty`]); that rebuilds them only if the
    /// family differs.
    ///
    /// Used by the Settings font preview, which writes the previewed font
    /// into the GUI's config directly; without this the chrome would keep
    /// the old font until the next family change.
    pub const fn mark_egui_fonts_dirty(&mut self) {
        self.egui_fonts_dirty = true;
    }

    /// Live-preview the OSC 9;4 progress-bar display toggle.
    ///
    /// Only flips the cached toggle `show()` reads each frame. No atlas
    /// invalidation is needed: the bar is a plain painter overlay, and
    /// flipping the toggle while a bar is active changes the bar's damage
    /// fingerprint, so `show()` reports a bounded damage region for it on
    /// the next frame. Returns `true` when the value actually changed.
    pub const fn set_progress_enabled_preview(&mut self, enabled: bool) -> bool {
        if self.toggles.progress_enabled == enabled {
            return false;
        }
        self.toggles.progress_enabled = enabled;
        true
    }

    /// Live-preview the cursor trail toggle and its duration.
    ///
    /// Both are GUI-side render parameters `show()` reads each frame
    /// (`CursorFrameInputs::trail_enabled` / `CursorFrameInputs::trail_duration`)
    /// -- there is no PTY round trip and no glyph shaping is affected, so no
    /// atlas invalidation is needed either.
    pub fn set_cursor_trail_preview(&mut self, trail: bool, duration_ms: u32) {
        self.toggles.cursor_trail = trail;
        self.cursor_trail_duration = Duration::from_millis(u64::from(duration_ms));
    }

    /// Live-preview the unfocused-cursor style.
    ///
    /// A GUI-side render parameter `show()` reads each frame (it resolves
    /// the inactive-pane / unfocused-window cursor appearance from this
    /// cached value) -- no PTY round trip, no shaping, no atlas
    /// invalidation.
    pub const fn set_unfocused_cursor_style_preview(&mut self, style: UnfocusedCursorStyle) {
        self.unfocused_cursor_style = style;
    }
}

#[cfg(test)]
mod visual_preview_tests {
    //! Tests for the cheap, GUI-side preview setters used by
    //! `apply_visual_preview`: `set_cursor_trail_preview` and
    //! `set_progress_enabled_preview`. They avoid the full
    //! `apply_config_changes[_no_ctx]` path, so they need their own
    //! coverage that the cached toggles actually change (or correctly
    //! report no change).
    //!
    //! Also covers `apply_font_preview_rebuild`, the
    //! expensive counterpart applied only once the debounce in
    //! `visual_preview::DebouncedPreview` settles.

    use super::FreminalTerminalWidget;
    use freminal_common::config::Config;
    use std::time::Duration;

    fn widget() -> FreminalTerminalWidget {
        let ctx = egui::Context::default();
        FreminalTerminalWidget::new_for_tests(
            &ctx,
            &Config::default(),
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .expect("widget construction must succeed with the bundled default font")
    }

    #[test]
    fn set_progress_enabled_preview_updates_toggle_and_reports_change() {
        let mut widget = widget();
        assert!(
            widget.toggles.progress_enabled,
            "default config enables the progress bar"
        );

        assert!(
            !widget.set_progress_enabled_preview(true),
            "setting to the already-active value must report no change"
        );
        assert!(widget.toggles.progress_enabled);

        assert!(
            widget.set_progress_enabled_preview(false),
            "setting to a different value must report a change"
        );
        assert!(!widget.toggles.progress_enabled);
    }

    #[test]
    fn set_cursor_trail_preview_updates_toggle_and_duration() {
        let mut widget = widget();

        widget.set_cursor_trail_preview(true, 250);
        assert!(widget.toggles.cursor_trail);
        assert_eq!(widget.cursor_trail_duration, Duration::from_millis(250));

        widget.set_cursor_trail_preview(false, 400);
        assert!(!widget.toggles.cursor_trail);
        assert_eq!(widget.cursor_trail_duration, Duration::from_millis(400));
    }

    #[test]
    fn set_unfocused_cursor_style_preview_updates_cached_style() {
        use freminal_common::config::UnfocusedCursorStyle;

        let mut widget = widget();
        assert_eq!(
            widget.unfocused_cursor_style,
            Config::default().cursor.unfocused_style
        );

        widget.set_unfocused_cursor_style_preview(UnfocusedCursorStyle::Hidden);
        assert_eq!(widget.unfocused_cursor_style, UnfocusedCursorStyle::Hidden);

        widget.set_unfocused_cursor_style_preview(UnfocusedCursorStyle::Unchanged);
        assert_eq!(
            widget.unfocused_cursor_style,
            UnfocusedCursorStyle::Unchanged
        );

        widget.set_unfocused_cursor_style_preview(UnfocusedCursorStyle::Hollow);
        assert_eq!(widget.unfocused_cursor_style, UnfocusedCursorStyle::Hollow);
    }

    #[test]
    fn apply_font_preview_rebuild_reports_change_on_size_only() {
        let mut widget = widget();
        let default_size = Config::default().font.size;

        assert!(
            !widget.apply_font_preview_rebuild(
                None,
                default_size,
                Config::default().font.line_height
            ),
            "re-applying the already-active values must report no change"
        );

        assert!(
            widget.apply_font_preview_rebuild(
                None,
                default_size + 4.0,
                Config::default().font.line_height
            ),
            "a genuine size change must report a change"
        );
    }

    #[test]
    fn apply_font_preview_rebuild_reports_change_on_line_height_only() {
        let mut widget = widget();
        let default = Config::default().font;

        assert!(
            widget.apply_font_preview_rebuild(None, default.size, default.line_height + 0.2),
            "a genuine line-height change must report a change"
        );
    }
}

/// Whether the pointer is over a pane-split drag sensor this frame.
///
/// The sensor rects are built and hit-tested in `app_impl`, which sets the
/// resize cursor before any pane renders. They are deliberately wider than
/// the 1px border line they straddle, which means the pointer sits
/// *geometrically inside* one of the two adjacent panes while *logically*
/// over chrome. A pane must therefore abstain from writing the cursor icon
/// here, or it overwrites the resize arrow for all but the hairline sliver
/// that falls between the two pane rects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitBorderHover {
    /// Pointer is over a split-border drag sensor; that chrome owns the icon.
    Over,
    /// Pointer is not over any split border.
    Clear,
}

/// What the mouse pointer is over, for the purpose of choosing a cursor icon.
///
/// Variants are listed in **descending precedence**: when several apply at
/// once, the earliest wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum PointerTarget {
    /// The command-block gutter strip down the left edge of the pane. A
    /// clickable chrome affordance that sits outside the terminal grid, so it
    /// outranks anything the application asks for.
    CommandBlockGutter,
    /// A collapsed command-block fold placeholder row. Also chrome, also
    /// clickable, and drawn over the grid.
    FoldPlaceholder,
    /// A hyperlink in the terminal grid.
    Url,
    /// Ordinary terminal content -- the application's OSC 22 pointer shape
    /// applies, which is `Default` when it has not set one.
    TerminalContent,
}

/// Which cursor-icon sources are active this frame.
///
/// These are independent simultaneous observations -- the pointer can be over
/// a fold placeholder that happens to contain a URL -- so a set of bools is
/// the right representation. The *precedence* between them, which is the part
/// that was previously implicit and wrong, lives in [`Self::resolve`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::gui) struct PointerHover {
    /// Pointer is over the command-block gutter strip.
    pub(in crate::gui) command_block_gutter: bool,
    /// Pointer is over a collapsed fold placeholder row.
    pub(in crate::gui) fold_placeholder: bool,
    /// Pointer is over a hyperlink.
    pub(in crate::gui) url: bool,
}

impl PointerHover {
    /// Reduce the active sources to the single highest-precedence target.
    pub(in crate::gui) const fn resolve(self) -> PointerTarget {
        if self.command_block_gutter {
            PointerTarget::CommandBlockGutter
        } else if self.fold_placeholder {
            PointerTarget::FoldPlaceholder
        } else if self.url {
            PointerTarget::Url
        } else {
            PointerTarget::TerminalContent
        }
    }
}

/// The cursor icon for a resolved [`PointerTarget`].
///
/// Chrome affordances all use the pointing hand; only ordinary terminal
/// content defers to the application's OSC 22 shape.
pub(in crate::gui) const fn cursor_icon_for(
    target: PointerTarget,
    osc22_shape: PointerShape,
) -> CursorIcon {
    match target {
        PointerTarget::CommandBlockGutter | PointerTarget::FoldPlaceholder | PointerTarget::Url => {
            CursorIcon::PointingHand
        }
        PointerTarget::TerminalContent => pointer_shape_to_cursor_icon(osc22_shape),
    }
}

/// Convert a [`PointerShape`] to the corresponding [`CursorIcon`].
///
/// Every shape maps to the egui icon of the same name, except
/// [`PointerShape::Pointer`], which maps to [`CursorIcon::PointingHand`]. The
/// match is exhaustive, so adding a shape forces a decision here.
const fn pointer_shape_to_cursor_icon(shape: PointerShape) -> CursorIcon {
    match shape {
        PointerShape::Default => CursorIcon::Default,
        PointerShape::Text => CursorIcon::Text,
        PointerShape::VerticalText => CursorIcon::VerticalText,
        PointerShape::Pointer => CursorIcon::PointingHand,
        PointerShape::Help => CursorIcon::Help,
        PointerShape::Progress => CursorIcon::Progress,
        PointerShape::Wait => CursorIcon::Wait,
        PointerShape::Cell => CursorIcon::Cell,
        PointerShape::Crosshair => CursorIcon::Crosshair,
        PointerShape::Move => CursorIcon::Move,
        PointerShape::NoDrop => CursorIcon::NoDrop,
        PointerShape::NotAllowed => CursorIcon::NotAllowed,
        PointerShape::Grab => CursorIcon::Grab,
        PointerShape::Grabbing => CursorIcon::Grabbing,
        PointerShape::Alias => CursorIcon::Alias,
        PointerShape::Copy => CursorIcon::Copy,
        PointerShape::ResizeHorizontal => CursorIcon::ResizeHorizontal,
        PointerShape::ResizeVertical => CursorIcon::ResizeVertical,
        PointerShape::ResizeNeSw => CursorIcon::ResizeNeSw,
        PointerShape::ResizeNwSe => CursorIcon::ResizeNwSe,
        PointerShape::ResizeEast => CursorIcon::ResizeEast,
        PointerShape::ResizeSouthEast => CursorIcon::ResizeSouthEast,
        PointerShape::ResizeSouth => CursorIcon::ResizeSouth,
        PointerShape::ResizeSouthWest => CursorIcon::ResizeSouthWest,
        PointerShape::ResizeWest => CursorIcon::ResizeWest,
        PointerShape::ResizeNorthWest => CursorIcon::ResizeNorthWest,
        PointerShape::ResizeNorth => CursorIcon::ResizeNorth,
        PointerShape::ResizeNorthEast => CursorIcon::ResizeNorthEast,
        PointerShape::ZoomIn => CursorIcon::ZoomIn,
        PointerShape::ZoomOut => CursorIcon::ZoomOut,
    }
}

/// POSIX shell-escape a file path for safe pasting into a terminal.
///
/// Wraps the path in single quotes and escapes any embedded single quotes
/// with the `'\''` idiom.  The result is safe to paste into `sh`, `bash`,
/// `zsh`, and `fish`.
fn shell_escape_path(path: &std::path::Path) -> String {
    let s = path.to_string_lossy();
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Build the PTY payload for a set of dropped file paths: each path
/// shell-escaped, space-separated, with a trailing space so the shell treats
/// the insertion as a finished argument list the user can keep typing after.
///
/// Returns an empty string when there is nothing to send, which the caller
/// uses as the "don't write to the PTY at all" signal.
///
/// **Empty paths are skipped.** egui 0.36 changed `dropped_files` to a
/// `Vec<Arc<dyn DroppedFile>>` whose `path()` returns a plain `&Path`, where
/// the pre-0.36 API had an `Option<PathBuf>` that this code gated on. On native
/// that `Option` was always `Some` (`egui-winit` fills it straight from the
/// winit event), but skipping empties preserves the old gate's behaviour for
/// any source that cannot supply a real filesystem path — without it such an
/// entry would shell-escape to a literal `''` and inject an empty argument into
/// the user's command line.
///
/// Split out of [`handle_file_drop`] so the assembly step that carries the
/// behaviour worth pinning (escaping, separator placement, the trailing space,
/// and the empty-path skip) is testable on plain paths; the gate that decides
/// whether the payload is sent at all is tested through `handle_file_drop`
/// itself, run on an `egui::Context` with a dropped file.
fn dropped_files_payload<'a>(paths: impl IntoIterator<Item = &'a std::path::Path>) -> String {
    let mut payload = String::new();
    for path in paths {
        if path.as_os_str().is_empty() {
            continue;
        }
        // Guarded on `payload`, not on the loop index: with empty paths
        // skipped, an index-based check would emit a leading separator
        // whenever the first entry was the one skipped.
        if !payload.is_empty() {
            payload.push(' ');
        }
        payload.push_str(&shell_escape_path(path));
    }
    if !payload.is_empty() {
        payload.push(' ');
    }
    payload
}

/// Handle file drag-and-drop events on the terminal area.
///
/// **Drop:** Shell-escapes each dropped file path and sends the result as
/// keyboard input to the PTY (space-separated, with a trailing space). The
/// payload assembly itself lives in [`dropped_files_payload`], which is where
/// its behaviour is tested.
///
/// **Hover:** Draws [`drop_prompt`] while files are being dragged over the
/// terminal area, and returns the area it was drawn over.
fn handle_file_drop(
    ui: &Ui,
    terminal_rect: Rect,
    input_tx: &Sender<InputEvent>,
    pane_life: &mut crate::gui::panes::PaneLife,
) -> Option<Rect> {
    // Only handle drops/hovers when the pointer is over the terminal area.
    // `raw.dropped_files` / `raw.hovered_files` are window-global, so without
    // this gate a drop on the menu bar or settings modal would inject paths.
    let pointer_over_terminal = ui.ctx().input(|i| {
        i.pointer
            .hover_pos()
            .is_some_and(|p| terminal_rect.contains(p))
    });

    // ── Drop handling ────────────────────────────────────────────────
    let dropped_files = ui.ctx().input(|i| i.raw.dropped_files.clone());
    if pointer_over_terminal && !dropped_files.is_empty() {
        let payload = dropped_files_payload(dropped_files.iter().map(|file| file.path()));
        // Dropped paths are input meant for the program: a held pane closes
        // instead of receiving them.
        if !payload.is_empty() && pane_life.gate_input() == crate::gui::panes::PaneInputGate::Send {
            send_or_log!(
                input_tx,
                InputEvent::Key(payload.into_bytes()),
                "Failed to send dropped file paths to PTY"
            );
        }
    }

    // ── Hover overlay ────────────────────────────────────────────────
    let hovered_files = ui.ctx().input(|i| i.raw.hovered_files.clone());
    if pointer_over_terminal && !hovered_files.is_empty() {
        drop_prompt(ui, terminal_rect);
        Some(terminal_rect)
    } else {
        None
    }
}

#[cfg(test)]
mod gutter_hover_repaint_decision_tests {
    //! Tests for [`gutter_hover_repaint_decision`], the pure decision
    //! function behind the command-block gutter's hover-tint repaint
    //! logic. Covers the steady-state / enter / leave-within-window cases
    //! plus the critical regression case: a same-frame pointer-left-window
    //! exit must be detected immediately via `pointer_in_window`, without
    //! waiting for `hovered()`'s one-frame `interact_pos()` lag to catch up
    //! (see the function doc comment for the full egui behavior citation).

    use super::gutter_hover_repaint_decision;

    #[test]
    fn steady_hover_no_change() {
        assert_eq!(
            gutter_hover_repaint_decision(true, true, true),
            (false, true)
        );
    }

    #[test]
    fn steady_not_hovering_no_change() {
        assert_eq!(
            gutter_hover_repaint_decision(false, true, false),
            (false, false)
        );
    }

    #[test]
    fn enter_transition_fires_and_now_hovering() {
        assert_eq!(
            gutter_hover_repaint_decision(true, true, false),
            (true, true)
        );
    }

    #[test]
    fn leave_within_window_transition_fires_and_now_not_hovering() {
        // Pointer is still inside the window, but has moved off the
        // gutter's interact rect.
        assert_eq!(
            gutter_hover_repaint_decision(false, true, true),
            (true, false)
        );
    }

    #[test]
    fn pointer_left_window_fires_immediately_despite_stale_hovered() {
        // Regression guard: `hovered` is stale-`true` here (simulating
        // egui's one-frame `interact_pos()` lag on `Event::PointerGone`),
        // but `pointer_in_window` correctly reports `false` in the same
        // frame the cursor left the OS window. The decision must fire the
        // repaint immediately and clear the cached hover state -- it must
        // NOT require a follow-up frame to observe the real state, since
        // nothing else is guaranteed to wake one.
        assert_eq!(
            gutter_hover_repaint_decision(true, false, true),
            (true, false)
        );
    }

    #[test]
    fn steady_state_after_window_exit_settled_no_more_repaints() {
        assert_eq!(
            gutter_hover_repaint_decision(false, false, false),
            (false, false)
        );
    }
}
#[cfg(test)]
mod scrollbar_damage_decision_tests {
    //! Tests for [`scrollbar_damage_decision`], the pure decision function
    //! behind the scrollbar thumb's repaint and present-region forcing
    //! (mirroring the gutter hover fix), and for [`merge_thumb_move_damage`],
    //! which turns a thumb move into bounded pane damage. Covers the
    //! rendered<->not-rendered vanish/appear transitions, the hover-alpha
    //! change while rendered, the thumb moving or resizing while shown, and
    //! the steady-state no-op cases — including the case where hover *would*
    //! differ but the thumb isn't rendered at all, which must be ignored
    //! (governed only by visibility).

    use super::{
        ScrollbarDamage, ScrollbarDamageState, handle_scrollbar, merge_thumb_move_damage,
        rect_damage_relative_to_terminal, scrollbar_damage_decision,
    };
    use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};

    /// A fixed thumb rect used by states that do not care about its position.
    fn thumb_at(top: f32) -> egui::Rect {
        egui::Rect::from_min_max(egui::pos2(90.0, top), egui::pos2(96.0, top + 20.0))
    }

    /// Test-only shorthand for building a [`ScrollbarDamageState`]. A rendered
    /// state gets a fixed thumb so existing cases keep the thumb constant.
    fn state(rendered: bool, effectively_hovered: bool) -> ScrollbarDamageState {
        ScrollbarDamageState {
            rendered,
            effectively_hovered,
            thumb: rendered.then(|| thumb_at(10.0)),
        }
    }

    /// Test-only: a rendered, unhovered state with the thumb at `top`.
    fn state_with_thumb(top: f32) -> ScrollbarDamageState {
        ScrollbarDamageState {
            rendered: true,
            effectively_hovered: false,
            thumb: Some(thumb_at(top)),
        }
    }

    #[test]
    fn thumb_moved_with_same_visibility_and_hover_is_bounded_by_both_rects() {
        assert_eq!(
            scrollbar_damage_decision(state_with_thumb(40.0), state_with_thumb(10.0)),
            ScrollbarDamage::ThumbMoved {
                old: thumb_at(10.0),
                new: thumb_at(40.0),
            }
        );
    }

    #[test]
    fn thumb_moved_while_hovered_both_frames_is_still_bounded() {
        let hovered = |top: f32| ScrollbarDamageState {
            effectively_hovered: true,
            ..state_with_thumb(top)
        };
        assert_eq!(
            scrollbar_damage_decision(hovered(40.0), hovered(10.0)),
            ScrollbarDamage::ThumbMoved {
                old: thumb_at(10.0),
                new: thumb_at(40.0),
            }
        );
    }

    #[test]
    fn thumb_moved_while_hover_changes_is_full() {
        let hovered = ScrollbarDamageState {
            effectively_hovered: true,
            ..state_with_thumb(40.0)
        };
        assert_eq!(
            scrollbar_damage_decision(hovered, state_with_thumb(10.0)),
            ScrollbarDamage::Full
        );
    }

    #[test]
    fn a_rendered_frame_without_a_rect_cannot_be_bounded() {
        let missing = ScrollbarDamageState {
            rendered: true,
            effectively_hovered: false,
            thumb: None,
        };
        assert_eq!(
            scrollbar_damage_decision(missing, state_with_thumb(10.0)),
            ScrollbarDamage::Full
        );
        assert_eq!(
            scrollbar_damage_decision(state_with_thumb(10.0), missing),
            ScrollbarDamage::Full
        );
    }

    #[test]
    fn identical_thumb_no_damage() {
        assert_eq!(
            scrollbar_damage_decision(state_with_thumb(10.0), state_with_thumb(10.0)),
            ScrollbarDamage::Unchanged
        );
    }

    #[test]
    fn not_rendered_both_frames_ignores_thumb() {
        let hidden_a = ScrollbarDamageState {
            rendered: false,
            effectively_hovered: false,
            thumb: Some(thumb_at(10.0)),
        };
        let hidden_b = ScrollbarDamageState {
            rendered: false,
            effectively_hovered: false,
            thumb: Some(thumb_at(70.0)),
        };
        assert_eq!(
            scrollbar_damage_decision(hidden_a, hidden_b),
            ScrollbarDamage::Unchanged
        );
    }

    /// Run `handle_scrollbar` once in a fresh context and return the painted
    /// thumb rect.
    fn thumb_for(scroll_offset: usize, max_scroll_offset: usize) -> Option<egui::Rect> {
        let ctx = egui::Context::default();
        let mut thumb = None;
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut dragging = false;
            thumb =
                handle_scrollbar(scroll_offset, max_scroll_offset, ui, &mut dragging).thumb_rect;
        });
        output.drop_without_applying_deltas();
        thumb
    }

    #[test]
    fn growing_scrollback_at_a_held_offset_moves_the_thumb() {
        // A view held on the same rows while output arrives: the offset and
        // the maximum grow together, so the thumb changes though the rows
        // do not.
        let before = thumb_for(50, 100);
        let after = thumb_for(60, 200);
        assert!(before.is_some() && after.is_some());
        assert_ne!(before, after, "thumb must differ so the repaint fires");
    }

    #[test]
    fn rendered_to_not_rendered_is_full() {
        // Scrolled to bottom: thumb was visible last frame, gone this frame.
        assert_eq!(
            scrollbar_damage_decision(state(false, false), state(true, false)),
            ScrollbarDamage::Full
        );
    }

    #[test]
    fn not_rendered_to_rendered_is_full() {
        // Scrolled back into history: thumb appears this frame.
        assert_eq!(
            scrollbar_damage_decision(state(true, false), state(false, false)),
            ScrollbarDamage::Full
        );
    }

    #[test]
    fn hover_enter_while_rendered_is_full() {
        assert_eq!(
            scrollbar_damage_decision(state(true, true), state(true, false)),
            ScrollbarDamage::Full
        );
    }

    #[test]
    fn hover_leave_while_rendered_is_full() {
        assert_eq!(
            scrollbar_damage_decision(state(true, false), state(true, true)),
            ScrollbarDamage::Full
        );
    }

    #[test]
    fn steady_visible_unhovered_no_damage() {
        assert_eq!(
            scrollbar_damage_decision(state(true, false), state(true, false)),
            ScrollbarDamage::Unchanged
        );
    }

    #[test]
    fn steady_visible_hovered_no_damage() {
        assert_eq!(
            scrollbar_damage_decision(state(true, true), state(true, true)),
            ScrollbarDamage::Unchanged
        );
    }

    #[test]
    fn steady_hidden_no_damage() {
        assert_eq!(
            scrollbar_damage_decision(state(false, false), state(false, false)),
            ScrollbarDamage::Unchanged
        );
    }

    #[test]
    fn hover_change_while_not_rendered_is_ignored() {
        // Not rendered both frames, "hover" bit differs -- irrelevant since
        // visibility governs when the thumb isn't rendered at all.
        assert_eq!(
            scrollbar_damage_decision(state(false, true), state(false, false)),
            ScrollbarDamage::Unchanged
        );
        assert_eq!(
            scrollbar_damage_decision(state(false, false), state(false, true)),
            ScrollbarDamage::Unchanged
        );
    }

    /// The rect conversion the pane uses, for a pane whose viewport starts at
    /// the framebuffer's top-left corner and is 200 physical pixels tall.
    fn convert(rect: egui::Rect) -> Option<PaneDamageRect> {
        let terminal = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        rect_damage_relative_to_terminal(rect, terminal, 2.0, 0.0, 0.0, 200)
    }

    /// Whether `outer` covers every pixel of `inner`.
    fn covers(outer: PaneDamageRect, inner: PaneDamageRect) -> bool {
        outer.x <= inner.x
            && outer.y <= inner.y
            && outer.x + outer.width >= inner.x + inner.width
            && outer.y + outer.height >= inner.y + inner.height
    }

    #[test]
    fn a_thumb_move_into_an_unchanged_pane_damages_both_rects() {
        let old = convert(thumb_at(10.0)).expect("the old thumb converts");
        let new = convert(thumb_at(60.0)).expect("the new thumb converts");

        let merged = merge_thumb_move_damage(
            PaneFrameDamage::Unchanged,
            thumb_at(10.0),
            thumb_at(60.0),
            convert,
        );

        // The old rect is there so the cells and background under the old
        // thumb are redrawn, the new one so the thumb is painted.
        assert_eq!(merged, PaneFrameDamage::Region(vec![old, new]));
        assert!(covers(old, old) && !covers(old, new));
    }

    #[test]
    fn a_thumb_move_keeps_the_rects_the_pane_already_had() {
        let existing = PaneDamageRect {
            x: 1,
            y: 2,
            width: 3,
            height: 4,
        };
        let old = convert(thumb_at(10.0)).expect("the old thumb converts");
        let new = convert(thumb_at(60.0)).expect("the new thumb converts");

        let merged = merge_thumb_move_damage(
            PaneFrameDamage::Region(vec![existing]),
            thumb_at(10.0),
            thumb_at(60.0),
            convert,
        );

        assert_eq!(merged, PaneFrameDamage::Region(vec![existing, old, new]));
    }

    #[test]
    fn a_thumb_move_with_an_unconvertible_rect_is_full() {
        let degenerate = egui::Rect::from_min_max(egui::pos2(90.0, 10.0), egui::pos2(90.0, 10.0));

        let old_bad = merge_thumb_move_damage(
            PaneFrameDamage::Unchanged,
            degenerate,
            thumb_at(60.0),
            convert,
        );
        let new_bad = merge_thumb_move_damage(
            PaneFrameDamage::Unchanged,
            thumb_at(10.0),
            degenerate,
            convert,
        );

        assert_eq!(old_bad, PaneFrameDamage::Full);
        assert_eq!(new_bad, PaneFrameDamage::Full);
    }

    #[test]
    fn a_thumb_move_never_narrows_a_full_pane() {
        let merged = merge_thumb_move_damage(
            PaneFrameDamage::Full,
            thumb_at(10.0),
            thumb_at(60.0),
            convert,
        );

        assert_eq!(merged, PaneFrameDamage::Full);
    }
}

#[cfg(test)]
mod bell_flash_tests {
    //! Tests for [`bell_flash_outcome`], the pure decision function behind
    //! [`paint_bell_flash`]. Covers the fade/clear/persistent boundaries and
    //! guards the regression where a bell overlay got stuck forever: the
    //! overlay must clear once focused and the flash duration has elapsed,
    //! *regardless* of how the caller learned `window_focused` — the fix
    //! removed the only source of staleness (a per-pane cached flag) by
    //! deleting `ViewState::window_focused` entirely and requiring callers
    //! to pass a live-queried value instead.

    use super::{
        BELL_FLASH_DURATION, BELL_FLASH_MAX_ALPHA, BELL_PERSISTENT_ALPHA, BellFlashOutcome,
        bell_flash_outcome, bell_flash_repaint_delay, bell_overlay_color,
    };
    use egui::Color32;
    use freminal_common::colors::ColorSetting;
    use std::time::Duration;

    #[test]
    fn default_and_dynamic_bell_colour_is_the_white_flash() {
        for setting in [ColorSetting::Default, ColorSetting::Dynamic] {
            for alpha in [0u8, 128, 255] {
                assert_eq!(
                    bell_overlay_color(setting, alpha),
                    Color32::from_rgba_premultiplied(alpha, alpha, alpha, alpha)
                );
            }
        }
    }

    #[test]
    fn fixed_bell_colour_is_premultiplied_by_alpha() {
        let red = ColorSetting::Fixed((255, 0, 0));
        assert_eq!(
            bell_overlay_color(red, 255),
            Color32::from_rgba_premultiplied(255, 0, 0, 255)
        );
        assert_eq!(
            bell_overlay_color(red, 128),
            Color32::from_rgba_premultiplied(128, 0, 0, 128)
        );
        assert_eq!(
            bell_overlay_color(ColorSetting::Fixed((0, 0, 0)), 77),
            Color32::from_rgba_premultiplied(0, 0, 0, 77)
        );
    }

    #[test]
    fn fixed_bell_colour_rounding_truncates() {
        // 100 * 100 / 255 = 39.2 -> 39; 200 * 100 / 255 = 78.4 -> 78.
        assert_eq!(
            bell_overlay_color(ColorSetting::Fixed((100, 200, 255)), 100),
            Color32::from_rgba_premultiplied(39, 78, 100, 100)
        );
    }

    #[test]
    fn focused_fresh_bell_fades_from_max_alpha() {
        let outcome = bell_flash_outcome(true, Duration::from_millis(0));
        assert_eq!(
            outcome,
            BellFlashOutcome::Fading {
                alpha: BELL_FLASH_MAX_ALPHA
            }
        );
    }

    #[test]
    fn focused_partway_through_fade_has_reduced_alpha() {
        let half = BELL_FLASH_DURATION / 2;
        let BellFlashOutcome::Fading { alpha } = bell_flash_outcome(true, half) else {
            panic!("expected Fading at the halfway point");
        };
        assert!(
            alpha > 0 && alpha < BELL_FLASH_MAX_ALPHA,
            "alpha {alpha} should be strictly between 0 and max at the halfway point"
        );
    }

    #[test]
    fn focused_exactly_at_duration_clears() {
        // Regression guard: this is the boundary that must actually clear.
        // A stuck bell would show as this never returning `Cleared`.
        assert_eq!(
            bell_flash_outcome(true, BELL_FLASH_DURATION),
            BellFlashOutcome::Cleared
        );
    }

    #[test]
    fn focused_past_duration_clears() {
        assert_eq!(
            bell_flash_outcome(true, BELL_FLASH_DURATION + Duration::from_secs(1)),
            BellFlashOutcome::Cleared
        );
        // Also true for a bell that has been "stuck" for a long time (e.g.
        // the pre-fix scenario of an entire session) — once the caller
        // passes the correct live `window_focused = true`, it clears
        // immediately rather than requiring a fresh focus *transition*.
        assert_eq!(
            bell_flash_outcome(true, Duration::from_hours(1)),
            BellFlashOutcome::Cleared
        );
    }

    #[test]
    fn unfocused_is_persistent_regardless_of_elapsed() {
        assert_eq!(
            bell_flash_outcome(false, Duration::from_millis(0)),
            BellFlashOutcome::Persistent {
                alpha: BELL_PERSISTENT_ALPHA
            }
        );
        assert_eq!(
            bell_flash_outcome(false, Duration::from_hours(1)),
            BellFlashOutcome::Persistent {
                alpha: BELL_PERSISTENT_ALPHA
            }
        );
    }

    // ── `bell_flash_repaint_delay` ────────────────────────
    // `paint_bell_flash` itself needs a live `egui::Ui` and cannot be driven
    // headlessly, so its delay-selection logic is factored into this pure
    // function and pinned directly here.

    #[test]
    fn fading_outcome_wants_a_16ms_repaint() {
        assert_eq!(
            bell_flash_repaint_delay(BellFlashOutcome::Fading {
                alpha: BELL_FLASH_MAX_ALPHA
            }),
            Some(Duration::from_millis(16))
        );
    }

    #[test]
    fn persistent_outcome_wants_no_repaint() {
        assert_eq!(
            bell_flash_repaint_delay(BellFlashOutcome::Persistent {
                alpha: BELL_PERSISTENT_ALPHA
            }),
            None
        );
    }

    #[test]
    fn cleared_outcome_wants_no_repaint() {
        assert_eq!(bell_flash_repaint_delay(BellFlashOutcome::Cleared), None);
    }
}

#[cfg(test)]
mod patch_cursor_only_deco_verts_tests {
    //! Tests for [`patch_cursor_only_deco_verts`], the cursor-only
    //! decoration-buffer patch, and the [`CursorVertRange`] bookkeeping that
    //! drives it.
    //!
    //! The cursor's length is not fixed (0 floats hidden / blink-off,
    //! `CURSOR_QUAD_FLOATS` solid, `4 * CURSOR_QUAD_FLOATS` hollow), so the
    //! patch truncates to the recorded cursor start and appends. The
    //! integration-style tests here use the real vertex builders as the
    //! reference: after every patch, `deco_verts` must be bit-identical to a
    //! from-scratch full rebuild with the same cursor params. That is the
    //! invariant whose violation was a past corruption bug (stale offset bookkeeping
    //! overwriting the bottom row's selection quad).

    use super::{CursorVertRange, patch_cursor_only_deco_verts};
    use crate::gui::renderer::{
        BackgroundFrame, CURSOR_QUAD_FLOATS, CursorBlinkPhase, CursorDrawParams,
        build_background_instances, build_cursor_verts_only,
    };
    use crate::gui::terminal::cursor_appearance::CursorAppearance;
    use crate::gui::{colors::cursor_f, shaping::ShapedLine};
    use freminal_common::{
        buffer_states::modes::decscnm::ScreenInversion,
        colors::{ColorPalette, DynamicColorOverrides, ResolvedColors},
        cursor::CursorVisualStyle,
        themes::CATPPUCCIN_MOCHA,
    };
    use freminal_terminal_emulator::LineWidth;
    use freminal_terminal_emulator::io::SelectionShape;
    use std::sync::Arc;

    const CELL_W: u32 = 8;
    const CELL_H: u32 = 16;

    fn params(appearance: CursorAppearance, blink_on: CursorBlinkPhase) -> CursorDrawParams {
        CursorDrawParams {
            appearance,
            col: 2.0,
            row: 1.0,
            color: cursor_f(
                &CATPPUCCIN_MOCHA,
                freminal_common::colors::ColorSetting::Default,
            ),
            x_scale: 1.0,
            blink_on,
            block: None,
            extras: Vec::new(),
        }
    }

    fn solid() -> CursorDrawParams {
        params(
            CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
            CursorBlinkPhase::On,
        )
    }

    fn hollow() -> CursorDrawParams {
        params(CursorAppearance::Hollow, CursorBlinkPhase::On)
    }

    fn hidden() -> CursorDrawParams {
        params(CursorAppearance::Hidden, CursorBlinkPhase::On)
    }

    /// A blinking cursor caught in its off phase: nothing is drawn.
    fn blink_off() -> CursorDrawParams {
        params(
            CursorAppearance::Solid(CursorVisualStyle::BlockCursorBlink),
            CursorBlinkPhase::Off,
        )
    }

    /// A from-scratch full rebuild over a two-row screen whose rows are both
    /// selected, so `deco` has non-cursor quads (the bottom row's selection
    /// quad is the last one before the cursor, the quad that bug corrupted).
    fn full_rebuild(cursor: &CursorDrawParams) -> (Vec<f32>, CursorVertRange) {
        full_rebuild_with_selection(cursor, Some((0, 0, 2, 1)))
    }

    /// A from-scratch full rebuild of a plain-shell screen: no selection,
    /// underline, or search quads, so the cursor is the ONLY content of
    /// `deco_verts` (empty whenever it is blink-off or hidden).
    fn plain_shell_rebuild(cursor: &CursorDrawParams) -> (Vec<f32>, CursorVertRange) {
        full_rebuild_with_selection(cursor, None)
    }

    fn full_rebuild_with_selection(
        cursor: &CursorDrawParams,
        selection: Option<(usize, usize, usize, usize)>,
    ) -> (Vec<f32>, CursorVertRange) {
        let line = Arc::new(ShapedLine {
            runs: Vec::new(),
            line_width: LineWidth::Normal,
        });
        let lines = [Arc::clone(&line), line];
        let mut instances = Vec::new();
        let mut deco = Vec::new();
        let range = build_background_instances(
            &BackgroundFrame {
                shaped_lines: &lines,
                cell_width: CELL_W,
                cell_height: CELL_H,
                ascent: 14.0,
                underline_offset: 13.0,
                strikeout_offset: 8.0,
                stroke_size: 1.0,
                cursor,
                selection,
                selection_shape: SelectionShape::Linear,
                selected_blocks: &[],
                match_highlights: &[],
                command_block_hover_rows: None,
                term_width_cols: 0,
                colors: &ResolvedColors::resolve(
                    &CATPPUCCIN_MOCHA,
                    &ColorPalette::default(),
                    &DynamicColorOverrides::default(),
                ),
                screen_inversion: ScreenInversion::Normal,
            },
            &mut instances,
            &mut deco,
        );
        (deco, range)
    }

    fn bits(v: &[f32]) -> Vec<u32> {
        v.iter().map(|f| f.to_bits()).collect()
    }

    /// Apply a cursor-only frame the way the widget does and return the new
    /// stored range.
    fn cursor_only_frame(
        deco: &mut Vec<f32>,
        range: CursorVertRange,
        cursor: &CursorDrawParams,
    ) -> CursorVertRange {
        let verts = build_cursor_verts_only(CELL_W, CELL_H, cursor);
        patch_cursor_only_deco_verts(deco, Some(range), &verts)
    }

    /// Assert the patched state is bit-identical to a full rebuild, that the
    /// recorded range matches the rebuild's, and that the cursor is the final
    /// region of the buffer.
    fn assert_matches_full_rebuild(
        deco: &[f32],
        range: CursorVertRange,
        cursor: &CursorDrawParams,
        label: &str,
    ) {
        let (expected, expected_range) = full_rebuild(cursor);
        assert_eq!(bits(deco), bits(&expected), "{label}: deco_verts differ");
        assert_eq!(range, expected_range, "{label}: stored range differs");
        assert_eq!(
            range.start + range.len,
            deco.len(),
            "{label}: the cursor must be the final region of deco_verts"
        );
    }

    /// Replaces the old `hides_cursor_by_zeroing_a_reserved_region`: hiding
    /// is now a truncate. Nothing is zeroed in place and the non-cursor prefix
    /// is untouched.
    #[test]
    fn hiding_the_cursor_truncates_to_the_range_start() {
        let mut deco = vec![1.0; CURSOR_QUAD_FLOATS]; // selection quad, say
        deco.extend(vec![9.0; CURSOR_QUAD_FLOATS]); // solid cursor
        let range = CursorVertRange {
            start: CURSOR_QUAD_FLOATS,
            len: CURSOR_QUAD_FLOATS,
        };

        let new_range = patch_cursor_only_deco_verts(&mut deco, Some(range), &[]);

        assert_eq!(
            new_range,
            CursorVertRange {
                start: CURSOR_QUAD_FLOATS,
                len: 0
            }
        );
        assert_eq!(deco, vec![1.0; CURSOR_QUAD_FLOATS], "cursor must be gone");
    }

    /// Replaces the old `overwrites_a_reserved_region_in_place` and
    /// `appends_cursor_quad_when_no_tail_was_reserved`: one path now covers
    /// both, so the same-length replace and the zero-length append are
    /// asserted together, and so is a length-changing replace (solid -> hollow)
    /// the old in-place overwrite could not express.
    #[test]
    fn replaces_the_cursor_region_whatever_its_old_and_new_length() {
        let prefix = vec![1.0; CURSOR_QUAD_FLOATS];
        let solid_quad = vec![9.0; CURSOR_QUAD_FLOATS];
        let hollow_quads = vec![7.0; 4 * CURSOR_QUAD_FLOATS];
        let start = prefix.len();

        // (old cursor floats, new cursor floats)
        let cases: [(&[f32], &[f32]); 4] = [
            (&solid_quad, &solid_quad),   // same length, new content below
            (&[], &solid_quad),           // append (old: no reserved tail)
            (&solid_quad, &hollow_quads), // grow
            (&hollow_quads, &solid_quad), // shrink
        ];
        for (old, new) in cases {
            let mut deco = prefix.clone();
            deco.extend_from_slice(old);
            let range = CursorVertRange {
                start,
                len: old.len(),
            };

            let new_range = patch_cursor_only_deco_verts(&mut deco, Some(range), new);

            assert_eq!(
                new_range,
                CursorVertRange {
                    start,
                    len: new.len()
                }
            );
            assert_eq!(deco[..start], prefix[..], "prefix must be untouched");
            assert_eq!(deco[start..], *new, "cursor region must be the new floats");
        }
    }

    /// Replaces the old `no_reserved_tail_and_cursor_hidden_is_a_no_op`:
    /// hiding an already-hidden cursor changes nothing and keeps the range.
    #[test]
    fn hiding_an_already_hidden_cursor_is_a_no_op() {
        let mut deco = vec![1.0; CURSOR_QUAD_FLOATS];
        let original = deco.clone();
        let range = CursorVertRange {
            start: deco.len(),
            len: 0,
        };

        let new_range = patch_cursor_only_deco_verts(&mut deco, Some(range), &[]);

        assert_eq!(deco, original);
        assert_eq!(new_range, range);
    }

    /// A start past the end cannot come from the bookkeeping; it is clamped
    /// to the buffer length instead of panicking or leaving a gap.
    #[test]
    fn out_of_range_start_is_clamped_to_the_buffer_length() {
        let mut deco = vec![1.0; CURSOR_QUAD_FLOATS];
        let range = CursorVertRange {
            start: CURSOR_QUAD_FLOATS * 10,
            len: CURSOR_QUAD_FLOATS,
        };
        let cursor = vec![9.0; CURSOR_QUAD_FLOATS];

        let new_range = patch_cursor_only_deco_verts(&mut deco, Some(range), &cursor);

        assert_eq!(
            new_range,
            CursorVertRange {
                start: CURSOR_QUAD_FLOATS,
                len: CURSOR_QUAD_FLOATS
            }
        );
        assert_eq!(deco.len(), CURSOR_QUAD_FLOATS * 2);
        assert_eq!(deco[CURSOR_QUAD_FLOATS..], cursor[..]);
    }

    /// Consecutive cursor-only frames of changing length (solid -> hollow ->
    /// hidden -> solid -> blink-off -> hollow) leave `deco_verts` identical to
    /// a full rebuild after every step, with the cursor always last.
    #[test]
    fn consecutive_cursor_only_frames_match_a_full_rebuild_each_time() {
        let (mut deco, mut range) = full_rebuild(&solid());
        assert_matches_full_rebuild(&deco, range, &solid(), "initial solid rebuild");
        assert_eq!(range.len, CURSOR_QUAD_FLOATS);

        let steps = [
            ("solid -> hollow", hollow(), 4 * CURSOR_QUAD_FLOATS),
            ("hollow -> hidden", hidden(), 0),
            ("hidden -> solid", solid(), CURSOR_QUAD_FLOATS),
            ("solid -> blink-off", blink_off(), 0),
            ("blink-off -> hollow", hollow(), 4 * CURSOR_QUAD_FLOATS),
            ("hollow -> solid", solid(), CURSOR_QUAD_FLOATS),
        ];
        for (label, cursor, expected_len) in steps {
            range = cursor_only_frame(&mut deco, range, &cursor);
            assert_eq!(range.len, expected_len, "{label}: cursor length");
            assert_matches_full_rebuild(&deco, range, &cursor, label);
        }
    }

    /// The same chain, but the cursor moves between frames too: position is
    /// part of the cursor floats, not of the range.
    #[test]
    fn cursor_only_frames_track_a_moving_cursor() {
        let (mut deco, mut range) = full_rebuild(&solid());
        let mut moved = hollow();
        moved.col = 5.0;
        moved.row = 0.0;

        range = cursor_only_frame(&mut deco, range, &moved);

        assert_matches_full_rebuild(&deco, range, &moved, "moved hollow");
    }

    /// Regression: a full rebuild lands between cursor-only
    /// frames of differing lengths. The rebuild's blink-off cursor has length
    /// 0, so the stored range must be `{ start: len, len: 0 }`; a later
    /// cursor-only patch must append after it and never overwrite the bottom
    /// row's selection quad (the last non-cursor quad).
    #[test]
    fn full_rebuild_between_cursor_only_frames_of_different_lengths() {
        let (prefix, _) = full_rebuild(&hidden());
        assert_eq!(
            prefix.len(),
            2 * CURSOR_QUAD_FLOATS,
            "fixture: one selection quad per row"
        );
        let bottom_row_quad = prefix[CURSOR_QUAD_FLOATS..].to_vec();

        // Full rebuild with a visible cursor, then a hollow cursor-only patch
        // (4x the length of the rebuild's cursor).
        let (mut deco, mut range) = full_rebuild(&solid());
        range = cursor_only_frame(&mut deco, range, &hollow());
        assert_matches_full_rebuild(&deco, range, &hollow(), "hollow cursor-only");

        // A full rebuild now runs on the cursor's blink-off phase: the cursor
        // has length 0 and the tail of deco is the bottom-row selection quad.
        let (rebuilt, rebuilt_range) = full_rebuild(&blink_off());
        deco = rebuilt;
        range = rebuilt_range;
        assert_eq!(
            range,
            CursorVertRange {
                start: deco.len(),
                len: 0
            }
        );
        assert_eq!(deco[CURSOR_QUAD_FLOATS..], bottom_row_quad[..]);

        // Cursor-only frame with the solid cursor visible again.
        range = cursor_only_frame(&mut deco, range, &solid());

        assert_eq!(
            deco[..prefix.len()],
            prefix[..],
            "non-cursor quads must be untouched"
        );
        assert_eq!(
            deco[CURSOR_QUAD_FLOATS..prefix.len()],
            bottom_row_quad[..],
            "the bottom-row selection quad must survive"
        );
        assert_matches_full_rebuild(&deco, range, &solid(), "solid after blink-off rebuild");

        // And back to hollow, then hidden, off the same bookkeeping.
        range = cursor_only_frame(&mut deco, range, &hollow());
        assert_matches_full_rebuild(&deco, range, &hollow(), "hollow after solid");
        range = cursor_only_frame(&mut deco, range, &hidden());
        assert_matches_full_rebuild(&deco, range, &hidden(), "hidden after hollow");
    }

    /// Regression for the "empty prefix" defect: on a plain-shell pane the
    /// cursor is the only decoration, so a blink-off patch leaves `deco_verts`
    /// EMPTY. The stored range must stay `Some` (the render state is still
    /// built -- only the buffer is empty), and each blink-on / blink-off
    /// patch must equal a from-scratch rebuild, however many times it
    /// repeats.
    #[test]
    fn blink_cycles_on_an_empty_prefix_match_a_full_rebuild_each_time() {
        let (mut deco, range) = plain_shell_rebuild(&solid());
        let mut stored: Option<CursorVertRange> = Some(range);
        assert_eq!(range.start, 0, "fixture: the cursor is the whole buffer");

        for cycle in 0..3 {
            for (label, cursor) in [("blink-off", blink_off()), ("blink-on", solid())] {
                let verts = build_cursor_verts_only(CELL_W, CELL_H, &cursor);
                stored = Some(patch_cursor_only_deco_verts(&mut deco, stored, &verts));

                let (expected, expected_range) = plain_shell_rebuild(&cursor);
                let label = format!("cycle {cycle} {label}");
                assert_eq!(bits(&deco), bits(&expected), "{label}: deco_verts differ");
                assert_eq!(
                    stored,
                    Some(expected_range),
                    "{label}: stored range must stay Some and match the rebuild"
                );
            }
        }
        // The blink-off half really did empty the buffer, so this exercises
        // the case a `deco_verts.is_empty()` "never built" test misreads.
        let verts = build_cursor_verts_only(CELL_W, CELL_H, &blink_off());
        stored = Some(patch_cursor_only_deco_verts(&mut deco, stored, &verts));
        assert_eq!(deco, Vec::<f32>::new());
        assert_eq!(stored, Some(CursorVertRange { start: 0, len: 0 }));
    }

    /// Defensive `None` handling (never selected in practice): the cursor is
    /// appended after whatever is present and the returned range describes it.
    #[test]
    fn patching_with_no_recorded_range_appends_after_existing_data() {
        let mut deco = vec![1.0; CURSOR_QUAD_FLOATS];
        let cursor = vec![9.0; CURSOR_QUAD_FLOATS];

        let range = patch_cursor_only_deco_verts(&mut deco, None, &cursor);

        assert_eq!(
            range,
            CursorVertRange {
                start: CURSOR_QUAD_FLOATS,
                len: CURSOR_QUAD_FLOATS
            }
        );
        assert_eq!(deco.len(), 2 * CURSOR_QUAD_FLOATS);
    }
}

#[cfg(test)]
mod render_state_tests {
    use super::*;

    /// Verify that an empty `RenderState` has empty vertex buffers.
    ///
    /// This confirms that `skip_draw` leaves the existing (initially empty)
    /// vertex buffers untouched rather than calling the vertex-build path.
    #[test]
    fn skip_draw_leaves_verts_empty() {
        let rs = RenderState {
            renderer: TerminalRenderer::new(),
            atlas: GlyphAtlas::default(),
            bg_instances: Vec::new(),
            listed_bg_floats: 0,
            deco_verts: Vec::new(),
            fg_instances: Vec::new(),
            cursor_vert_range: None,
            image_verts: Vec::new(),
            image_draw_order: Vec::new(),
            image_layers: ImageLayerRanges::EMPTY,
            snap_images: std::collections::HashMap::new(),
            selected_pixels: std::collections::HashMap::new(),
            snap_images_screen: BufferType::Primary,
            image_palette: ImagePalette::default(),
            cell_width_px: 0.0,
            cell_height_px: 0.0,
            bg_opacity: 1.0,
            base_fill: None,
            bg_image_opacity: 0.5,
            bg_image_mode: freminal_common::config::BackgroundImageMode::Cover,
            window_post: Arc::new(Mutex::new(WindowPostRenderer::new())),
            pending_bg_image: None,
            bg_image_presence: BackgroundImagePresence::Absent,
            #[cfg(feature = "frame-profiling")]
            live_profile: LiveRenderProfile::new(),
            retire_queue: GlRetireQueue::new(),
        };
        assert!(rs.bg_instances.is_empty(), "bg_instances should be empty");
        assert!(rs.deco_verts.is_empty(), "deco_verts should be empty");
        assert!(rs.fg_instances.is_empty(), "fg_instances should be empty");
    }

    /// Verify that `FontManager::cell_size()` returns non-zero dimensions for
    /// the default config (bundled `CaskaydiaCove` Nerd Font).
    #[test]
    fn cell_size_from_font_manager_is_nonzero() {
        let config = freminal_common::config::Config::default();
        let fm = FontManager::new_for_tests(&config, 1.0).unwrap();
        let (w, h) = fm.cell_size();
        assert!(w > 0, "cell_width must be non-zero, got {w}");
        assert!(h > 0, "cell_height must be non-zero, got {h}");
    }

    #[test]
    fn truncate_url_no_truncation_when_short() {
        let url = "https://example.com";
        let result = super::truncate_url(url, 40);
        assert_eq!(result, url);
    }

    #[test]
    fn truncate_url_truncates_long_ascii() {
        let url = "https://example.com/very/long/path/that/exceeds/the/limit";
        let result = super::truncate_url(url, 20);
        assert_eq!(result.chars().count(), 21); // 20 chars + ellipsis
        assert!(result.ends_with('…'));
        assert!(result.starts_with("https://example.com/"));
    }

    #[test]
    fn truncate_url_safe_with_multibyte_utf8() {
        // Each char here is multi-byte in UTF-8 (3 bytes each for CJK).
        let url = "https://例え.jp/パス/テスト";
        // Should not panic when truncation falls on a multi-byte boundary.
        let result = super::truncate_url(url, 12);
        assert!(result.ends_with('…'));
        assert_eq!(result.chars().count(), 13); // 12 chars + ellipsis
    }

    #[test]
    fn truncate_url_exact_boundary() {
        let url = "abcde";
        // Exactly at the limit — no truncation.
        assert_eq!(super::truncate_url(url, 5), "abcde");
        // One over — truncates.
        assert_eq!(super::truncate_url(url, 4), "abcd…");
    }

    #[test]
    fn observe_row_epochs_reports_new_only_on_genuine_change() {
        // The repaint scheduler
        // gates the content-driven 16ms wake on this returning `true` only
        // when a genuinely-new snapshot is observed. Re-observing the SAME
        // `Arc` (the idle frames between real PTY updates) must return
        // `false` so the wake is not re-armed.
        let mut cache = PaneRenderCache::new();
        let epochs_a: Arc<[u64]> = Arc::from([1_u64, 2]);
        let epochs_b: Arc<[u64]> = Arc::from([3_u64, 4]);

        // First ever observation of any snapshot is new.
        assert!(
            cache.observe_row_epochs(&epochs_a),
            "first observation of a snapshot must report new"
        );
        // Re-observing the SAME Arc is NOT new (the idle re-read case).
        assert!(
            !cache.observe_row_epochs(&epochs_a),
            "re-observing the same Arc must report not-new"
        );
        assert!(
            !cache.observe_row_epochs(&epochs_a),
            "still not-new on a third re-read of the same Arc"
        );
        // A different allocation with different epoch values is new again.
        assert!(
            cache.observe_row_epochs(&epochs_b),
            "observing row_epochs with different values must report new"
        );
        assert!(
            !cache.observe_row_epochs(&epochs_b),
            "re-observing the new row_epochs must then report not-new"
        );
        // A value-identical but distinct allocation is NOT "new" — this is
        // the fix over the old `Arc::ptr_eq`-based `visible_chars` test:
        // comparing epoch *values* (not pointer identity) suppresses the
        // spurious repaint a byte-identical re-flatten in a fresh Arc used
        // to cause (e.g. a cursor-blink repaint).
        let epochs_b_clone_values: Arc<[u64]> = Arc::from([3_u64, 4]);
        assert!(
            !cache.observe_row_epochs(&epochs_b_clone_values),
            "a distinct allocation with identical epoch values is NOT a new \
             observation"
        );
    }
}

/// `RenderState::live_profile`'s token lifecycle through the
/// exact `Arc<Mutex<RenderState>>` API `show()` and the pane `PaintCallback`
/// share — a fresh, GL-context-free `RenderState` locked twice (once per
/// side), never a real rendered frame.
#[cfg(all(test, feature = "frame-profiling"))]
mod live_profiling_tests {
    use super::*;
    use crate::gui::renderer::profiling::{PaneFrameOutcome, RenderWorkClass};

    /// A freshly constructed pane's `live_profile` starts with no pending
    /// token and zero observations — mirrors a pane's very first `show()`
    /// call.
    #[test]
    fn fresh_render_state_has_no_pending_profiling_token() {
        let render_state = new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new())));
        let rs = render_state.lock().unwrap();
        assert_eq!(rs.live_profile.pending(), None);
        assert_eq!(rs.live_profile.observation_count(), 0);
        drop(rs);
    }

    /// End-to-end token lifecycle through the SAME `Arc<Mutex<RenderState>>`
    /// `show()` and the paint callback share: `show()`'s side resolves the
    /// raw decision into a class via [`resolve_render_work_class`] (the
    /// same mapping the `widget.rs` call site uses) and starts a token;
    /// the paint callback's side re-locks later and finalizes that SAME
    /// token with all-zero uploads -- this test is exercising the token
    /// lifecycle itself, not upload-byte attribution, so a zero
    /// [`UploadByteCounts`] is simply the input, not a placeholder; see
    /// `render_state_level_wiring_of_a_real_upload_byte_counts_value`
    /// below for the case that pins non-zero attribution
    /// flowing through the same API.
    #[test]
    fn token_lifecycle_through_the_render_state_shared_by_show_and_the_paint_callback() {
        let render_state = new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new())));

        // `show()`'s side: the raw decision and resolved class are known
        // up front and supplied directly to `start`.
        let raw = RawRebuildDecision::Bounded {
            changed_row_count: 5,
        };
        let class = resolve_render_work_class(raw);
        let token = render_state.lock().unwrap().live_profile.start(raw, class);

        // The paint callback's side: a later, separate lock, finalizing
        // the token `show()` started above with only the token and the
        // upload counts -- the classification is not supplied again (it
        // cannot disagree with what `start` already recorded).
        let finalized = render_state
            .lock()
            .unwrap()
            .live_profile
            .complete(token, UploadByteCounts::default());
        assert!(finalized);

        let rs = render_state.lock().unwrap();
        assert_eq!(rs.live_profile.pending(), None);
        assert_eq!(rs.live_profile.painted_count(), 1);
        assert_eq!(rs.live_profile.raw_counts().bounded, 1);
        assert_eq!(rs.live_profile.class_counts().bounded, 1);
        assert_eq!(rs.live_profile.row_bucket_counts().five_to_eight, 1);
        assert_eq!(rs.live_profile.upload_totals().total(), 0);
        drop(rs);
    }

    /// A pane whose paint callback never runs this frame (the
    /// `FrameDamage::None` case `LiveRenderProfile`'s module doc
    /// describes) leaves its token pending until the SAME pane's next
    /// `show()` call starts a new one — exactly what a skipped paint
    /// callback looks like from `RenderState`'s side, without needing an
    /// actual skipped GL frame. The superseded token's classification
    /// must survive into the finalized
    /// unpainted record and the cumulative raw/resolved totals.
    #[test]
    fn an_uninvoked_callback_leaves_its_token_finalized_as_unpainted_by_the_next_start() {
        let render_state = new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new())));

        let raw = RawRebuildDecision::ReevaluateFullRebuild {
            resolved: ReevaluatedRebuild::Reuse,
        };
        let class = RenderWorkClass::Reuse;
        let first_token = render_state.lock().unwrap().live_profile.start(raw, class);
        // The pane's next `show()` call begins a new observation before
        // the first one's paint callback ever completed it.
        let _second_token = render_state
            .lock()
            .unwrap()
            .live_profile
            .start(RawRebuildDecision::CursorOnly, RenderWorkClass::CursorOnly);

        let rs = render_state.lock().unwrap();
        assert_eq!(rs.live_profile.unpainted_count(), 1);
        assert_eq!(rs.live_profile.raw_counts().reevaluate_full_rebuild, 1);
        assert_eq!(rs.live_profile.class_counts().reuse, 1);
        assert_eq!(rs.live_profile.upload_totals().total(), 0);
        let records: Vec<_> = rs.live_profile.records().copied().collect();
        drop(rs);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].token, first_token);
        assert_eq!(
            records[0].outcome,
            PaneFrameOutcome::Unpainted { raw, class }
        );
    }

    /// Regression test: the flush signal a boundary
    /// crossing latches is observable through the SAME
    /// `Arc<Mutex<RenderState>>` API `show()` and the paint callback
    /// share, regardless of which side's finalization crosses it --
    /// mirrors `maybe_log_live_render_profile_flush`'s two call sites in
    /// `show()` without needing a real rendered frame.
    #[test]
    fn flush_signal_crossed_by_a_stale_token_sweep_is_observable_through_render_state() {
        let render_state = new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new())));

        for _ in 0..(LiveRenderProfile::FLUSH_EVERY - 1) {
            let token = render_state
                .lock()
                .unwrap()
                .live_profile
                .start(RawRebuildDecision::CursorOnly, RenderWorkClass::CursorOnly);
            render_state
                .lock()
                .unwrap()
                .live_profile
                .complete(token, UploadByteCounts::default());
        }
        assert!(
            !render_state
                .lock()
                .unwrap()
                .live_profile
                .take_flush_signal()
        );

        // The 120th observation is finalized by a superseding `start()`
        // call (`show()`'s side), not by `complete()` (the paint
        // callback's side).
        let _stale_120th = render_state
            .lock()
            .unwrap()
            .live_profile
            .start(RawRebuildDecision::CursorOnly, RenderWorkClass::CursorOnly);
        let _next_token = render_state
            .lock()
            .unwrap()
            .live_profile
            .start(RawRebuildDecision::CursorOnly, RenderWorkClass::CursorOnly);

        assert!(
            render_state
                .lock()
                .unwrap()
                .live_profile
                .take_flush_signal(),
            "the boundary crossed by the stale-token sweep inside `start` \
             must be observable through the same RenderState the paint \
             callback would otherwise check"
        );
        assert!(
            !render_state
                .lock()
                .unwrap()
                .live_profile
                .take_flush_signal()
        );
    }

    /// A real, non-zero, multi-category [`UploadByteCounts`]
    /// completed through the SAME `Arc<Mutex<RenderState>>` API `show()`
    /// and the pane's paint callback share must reach both
    /// `upload_totals()` (the per-buffer-category breakdown) and
    /// `class_upload_totals()` (the per-resolved-class breakdown) intact
    /// -- proving the `RenderState`-level plumbing the
    /// production call site (`FreminalTerminalWidget::show`'s paint
    /// callback) relies on, independent of any real GL draw.
    #[test]
    fn render_state_level_wiring_of_a_real_upload_byte_counts_value() {
        let render_state = new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new())));

        let raw = RawRebuildDecision::ReevaluateFullRebuild {
            resolved: ReevaluatedRebuild::Full,
        };
        let class = resolve_render_work_class(raw);
        assert_eq!(class, RenderWorkClass::Full);
        let token = render_state.lock().unwrap().live_profile.start(raw, class);

        let uploads = UploadByteCounts {
            background_instance_vbo_bytes: 100,
            foreground_instance_vbo_bytes: 200,
            decoration_vbo_bytes: 24,
            image_vertex_vbo_bytes: 96,
            background_quad_vbo_bytes: 144,
            image_texture_bytes: 64,
            atlas_full_bytes: 4096,
            atlas_subrect_bytes: 0,
        };
        let finalized = render_state
            .lock()
            .unwrap()
            .live_profile
            .complete(token, uploads);
        assert!(finalized);

        let rs = render_state.lock().unwrap();
        assert_eq!(rs.live_profile.upload_totals(), uploads);
        assert_eq!(rs.live_profile.upload_totals().total(), uploads.total());
        assert_eq!(rs.live_profile.class_upload_totals().full, uploads.total());
        assert_eq!(rs.live_profile.class_upload_totals().reuse, 0);
        assert_eq!(rs.live_profile.class_upload_totals().bounded, 0);
        assert_eq!(rs.live_profile.class_upload_totals().cursor_only, 0);
        drop(rs);
    }
}

#[cfg(test)]
mod image_pixels_changed_tests {
    //! Regression coverage for a Kitty `a=c` animation compose
    //! overwrites an existing frame's pixels in place (a new
    //! `Arc<[u8]>`) without changing any cell or `run_mode`, so neither
    //! `content_changed` nor `image_frame_changed` fires and the full-rebuild
    //! path (the only path that refreshes `snap_images` and drives
    //! `sync_image_textures`) never runs. `image_pixels_changed` /
    //! `build_image_pixel_ptrs` are the pure, GUI-free predicate that catches
    //! this by comparing selected-frame pixel `Arc` pointers across frames.
    use super::*;
    use freminal_terminal_emulator::{
        AnimationControl, AnimationRunMode, ImageFrame, ImageUsageHint,
    };

    /// Build a 1x1-pixel `InlineImage`. `frame_pixels` (frames 2..N) share
    /// `id`'s allocation unless overridden by the caller after construction.
    fn still_image(id: u64) -> InlineImage {
        InlineImage {
            id,
            pixels: Arc::from(vec![0u8; 4]),
            pixel_format: freminal_terminal_emulator::ImagePixelFormat::Rgba8,
            width_px: 1,
            height_px: 1,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl {
                run_mode: AnimationRunMode::Running,
                loop_count: 1,
                ..AnimationControl::default()
            },
            usage_hint: ImageUsageHint::Persistent,
        }
    }

    /// Build a 2-frame animated `InlineImage` (root frame 1 + one extra
    /// frame 2), each frame getting its own fresh `Arc` allocation.
    fn animated_image(id: u64) -> InlineImage {
        InlineImage {
            frames: vec![ImageFrame {
                pixels: Arc::from(vec![0u8; 4]),
                gap_ms: 40,
                usage_hint: ImageUsageHint::Persistent,
            }],
            ..still_image(id)
        }
    }

    #[test]
    fn unchanged_still_image_is_not_flagged() {
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(still_image(1)));

        let prev = build_image_pixel_ptrs(BufferType::Primary, &images, |_| 1);

        assert!(
            !image_pixels_changed(BufferType::Primary, &images, |_| 1, &prev),
            "identical pixel pointers across frames must not trigger a rebuild"
        );
    }

    #[test]
    fn still_image_pixel_replacement_is_flagged() {
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(still_image(1)));
        let prev = build_image_pixel_ptrs(BufferType::Primary, &images, |_| 1);

        // Simulate a store-level mutation that replaces the root pixel
        // buffer with a new allocation (same id, new `Arc`).
        images.insert(1, Arc::new(still_image(1)));

        assert!(
            image_pixels_changed(BufferType::Primary, &images, |_| 1, &prev),
            "a new pixel Arc for the same image id must trigger a rebuild"
        );
    }

    #[test]
    fn animation_compose_on_non_root_frame_is_flagged() {
        // Frame 2 is the currently-selected/displayed frame (mirrors an
        // animation whose playback clock has advanced to frame 2).
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(animated_image(1)));
        let prev = build_image_pixel_ptrs(BufferType::Primary, &images, |_| 2);

        // `a=c` compose: overwrite frame 2's pixels with a new `Arc`,
        // in place, without touching any cell or `run_mode`.
        {
            let img = Arc::make_mut(images.get_mut(&1).unwrap());
            img.frames[0].pixels = Arc::from(vec![255u8; 4]);
        }

        assert!(
            image_pixels_changed(BufferType::Primary, &images, |_| 2, &prev),
            "compose replacing the selected frame's pixels must trigger a rebuild"
        );
    }

    #[test]
    fn animation_compose_on_unselected_frame_is_not_flagged() {
        // Frame 1 (root) is currently selected/displayed; the compose below
        // targets frame 2, which is not currently visible.
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(animated_image(1)));
        let prev = build_image_pixel_ptrs(BufferType::Primary, &images, |_| 1);

        {
            let img = Arc::make_mut(images.get_mut(&1).unwrap());
            img.frames[0].pixels = Arc::from(vec![255u8; 4]);
        }

        assert!(
            !image_pixels_changed(BufferType::Primary, &images, |_| 1, &prev),
            "a mutation to a frame that isn't currently selected must not force a rebuild"
        );
    }

    /// The in-place comparison equals building the pointer map and comparing
    /// it, for every shape of difference between two frames' image stores.
    #[test]
    fn the_allocation_free_check_agrees_with_building_the_map() {
        type Images = std::collections::HashMap<u64, Arc<InlineImage>>;
        let store = |ids: &[u64]| -> Images {
            ids.iter()
                .map(|id| (*id, Arc::new(still_image(*id))))
                .collect()
        };
        let agrees = |what: &str,
                      images: &Images,
                      selected: u32,
                      prev: &std::collections::HashMap<ImageKey, usize>,
                      expected: bool| {
            let full = build_image_pixel_ptrs(BufferType::Primary, images, |_| selected) != *prev;
            let direct = image_pixels_changed(BufferType::Primary, images, |_| selected, prev);
            assert_eq!(direct, full, "{what}: direct vs full");
            assert_eq!(direct, expected, "{what}: expected verdict");
        };

        let empty = store(&[]);
        let empty_prev = build_image_pixel_ptrs(BufferType::Primary, &empty, |_| 1);
        agrees("empty/empty", &empty, 1, &empty_prev, false);

        let two = store(&[1, 2]);
        let two_prev = build_image_pixel_ptrs(BufferType::Primary, &two, |_| 1);
        agrees("same set", &two, 1, &two_prev, false);

        let mut changed_pointer = store(&[1, 2]);
        changed_pointer.insert(2, Arc::new(still_image(2)));
        agrees("changed pointer", &changed_pointer, 1, &two_prev, true);

        agrees("added image", &store(&[1, 2, 3]), 1, &two_prev, true);
        agrees("added to empty", &two, 1, &empty_prev, true);
        agrees("removed image", &store(&[1]), 1, &two_prev, true);
        agrees("removed to empty", &empty, 1, &two_prev, true);

        // Same size, different id: the pointers cannot be matched by id.
        let mut swapped: Images = std::collections::HashMap::new();
        swapped.insert(1, two[&1].clone());
        swapped.insert(3, two[&2].clone());
        agrees("same size, different id", &swapped, 1, &two_prev, true);

        // An animated image whose selected frame changes: same store, same
        // id, but the pointer follows the playback cursor.
        let mut animated: Images = std::collections::HashMap::new();
        animated.insert(1, Arc::new(animated_image(1)));
        let animated_prev = build_image_pixel_ptrs(BufferType::Primary, &animated, |_| 1);
        agrees("animated, same frame", &animated, 1, &animated_prev, false);
        agrees(
            "animated, frame advanced",
            &animated,
            2,
            &animated_prev,
            true,
        );
        agrees(
            "animated, missing frame falls back",
            &animated,
            9,
            &animated_prev,
            false,
        );
    }

    #[test]
    fn a_screen_switch_to_a_same_id_image_sharing_its_pixels_is_flagged() {
        // The same id on the other screen, even with the very same pixel
        // buffer (an allocation reused), is a different image: the pane has to
        // repaint when the screen changes.
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(still_image(1)));
        let prev = build_image_pixel_ptrs(BufferType::Primary, &images, |_| 1);

        assert!(
            image_pixels_changed(BufferType::Alternate, &images, |_| 1, &prev),
            "the same id and pixels on the other screen must trigger a rebuild"
        );
        assert!(
            !image_pixels_changed(BufferType::Primary, &images, |_| 1, &prev),
            "and the original screen still compares equal"
        );
    }

    #[test]
    fn the_selected_frame_swap_leaves_the_shared_image_untouched() {
        let shared = Arc::new(animated_image(1));
        let root_before = Arc::clone(&shared.pixels);
        let frame_two = Arc::clone(&shared.frames[0].pixels);
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::clone(&shared));

        let mut selected_pixels = std::collections::HashMap::new();
        selected_frame_pixels(&images, |_| 2, &mut selected_pixels);

        assert!(
            Arc::ptr_eq(&selected_pixels[&1], &frame_two),
            "the selected frame's buffer is recorded beside the image"
        );
        assert!(
            Arc::ptr_eq(&images[&1], &shared),
            "the image map still holds the snapshot's own image"
        );
        assert!(
            Arc::ptr_eq(&shared.pixels, &root_before),
            "the shared image's root pixels are not overwritten"
        );
        assert!(
            Arc::ptr_eq(&shared.frames[0].pixels, &frame_two),
            "and neither are its frames"
        );
    }

    #[test]
    fn a_still_image_or_a_missing_frame_has_no_selected_entry() {
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(still_image(1)));
        images.insert(2, Arc::new(animated_image(2)));
        let mut selected_pixels = std::collections::HashMap::new();
        // Stale entries from the previous rebuild are dropped.
        selected_pixels.insert(9, Arc::<[u8]>::from(vec![0u8; 4]));

        selected_frame_pixels(&images, |_| 99, &mut selected_pixels);

        assert!(selected_pixels.is_empty());
    }

    #[test]
    fn selected_pixels_agree_with_the_pixel_pointers_that_drive_damage() {
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(animated_image(1)));
        let mut selected_pixels = std::collections::HashMap::new();

        for frame in [1, 2] {
            selected_frame_pixels(&images, |_| frame, &mut selected_pixels);
            let ptrs = build_image_pixel_ptrs(BufferType::Primary, &images, |_| frame);
            let uploaded = selected_pixels
                .get(&1)
                .unwrap_or_else(|| &images[&1].pixels);
            assert_eq!(
                ptrs[&ImageKey::new(BufferType::Primary, 1)],
                Arc::as_ptr(uploaded).addr(),
                "frame {frame}: the buffer uploaded is the one compared for damage"
            );
        }
    }

    #[test]
    fn new_and_removed_image_ids_are_flagged() {
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(still_image(1)));
        let prev = build_image_pixel_ptrs(BufferType::Primary, &images, |_| 1);

        // A new image id appears.
        images.insert(2, Arc::new(still_image(2)));
        assert!(
            image_pixels_changed(BufferType::Primary, &images, |_| 1, &prev),
            "an added image id must trigger a rebuild"
        );

        // The original id disappears, leaving only the new one.
        images.remove(&1);
        assert!(
            image_pixels_changed(BufferType::Primary, &images, |_| 1, &prev),
            "a removed image id must trigger a rebuild"
        );
    }
}

#[cfg(test)]
mod build_bounded_damage_tests {
    //! [`build_bounded_damage`] unions the changed-row list with the
    //! selection's and the command-block hover's current/previous
    //! screen-row spans. These
    //! tests exercise that union directly, at the pure-function level,
    //! rather than through the full `show()` pipeline (which needs a GL
    //! context). A no-fold, no-scroll-skip `FoldLayout`/`RowMap` pair is
    //! used throughout so snapshot row == rendered row == screen row,
    //! isolating the union/merge logic from the row-translation logic
    //! the row-translation tests already cover.
    use super::*;
    use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};
    use crate::gui::terminal::frame_dirty::ChangedRows;

    /// A `RowMap`/`FoldLayout` pair with no folds and no scroll-skip, so
    /// `row_map.snapshot_to_rendered` and `layout.rendered_to_screen`
    /// together act as the identity function over `[0, row_count)`.
    fn identity_layout(row_count: usize) -> FoldLayout {
        FoldLayout {
            flat_window_start: 0,
            row_map: RowMap::new(row_count, &[]),
            render_skip: 0,
        }
    }

    /// [`BoundedDamageSpans`] with every source empty/`None`, so each test
    /// below only needs to name the one or two sources it actually
    /// exercises rather than repeating every empty source at every call
    /// site.
    const fn no_spans() -> BoundedDamageSpans<'static> {
        BoundedDamageSpans {
            text_override_rows: &[],
            revived_rows: &[],
            current_selection: None,
            previous_selection: None,
            current_hover: None,
            previous_hover: None,
            current_search_rows: &[],
            previous_search_rows: &[],
            current_cursor_quad: None,
            previous_cursor_quad: None,
        }
    }

    /// A drawn cursor quad at the given fractional pixel extent (relative to
    /// the viewport's top-left, top-left origin).
    const fn quad((x, y, width, height): (f32, f32, f32, f32)) -> CursorQuadRect {
        CursorQuadRect {
            x,
            y,
            width,
            height,
        }
    }

    /// The rect the cursor quad `(x, y, width, height)` must damage under
    /// [`geometry`], worked out from the literal pixel extent through the
    /// sanctioned transform rather than through [`build_bounded_damage`].
    fn expected_cursor_rect(cell: (f32, f32, f32, f32)) -> PaneDamageRect {
        PaneDamageRect::from_cursor_cells(0.0, 0.0, 200, &[cell])
            .expect("the literal quad lies inside the framebuffer")
    }

    /// A cursor mid-glide at fractional positions, previously drawn around
    /// row 2.4 / column 3.6 and now around row 3.7 / column 3.2.
    const PREVIOUS_QUAD: (f32, f32, f32, f32) = (35.6, 24.4, 10.0, 10.0);
    /// See [`PREVIOUS_QUAD`].
    const CURRENT_QUAD: (f32, f32, f32, f32) = (32.2, 36.8, 10.0, 10.0);

    /// Fixed geometry shared by every test: 10px-tall rows, a 100px-wide
    /// viewport, and a 200px-tall framebuffer (20 rows) with the viewport
    /// pinned to the framebuffer's top-left origin. Rows used by the tests
    /// below are chosen away from row 0 and the last row so the 1px safety
    /// pad in `PaneDamageRect::from_cursor_cells` never gets clamped away --
    /// that clamping is `PaneDamageRect`'s own concern (covered by its own
    /// tests / the pixel harness), not this union logic's.
    fn geometry() -> RowDamageGeometry {
        RowDamageGeometry {
            row_h_f: 10.0,
            viewport_width_px: 100.0,
            vp_left_px: 0.0,
            vp_top_px: 0.0,
            fb_height_px: 200,
        }
    }

    /// The exact `PaneDamageRect` `row_run_damage` produces for on-screen rows
    /// `[start, end]` inclusive under [`geometry`] -- worked out once here
    /// and reused by every assertion below, rather than re-deriving the
    /// same arithmetic at each call site.
    fn expected_run(start: usize, end: usize) -> PaneDamageRect {
        let top: i32 = (start * 10).approx_as().unwrap_or(0);
        let bottom: i32 = ((end + 1) * 10).approx_as().unwrap_or(0);
        PaneDamageRect {
            x: 0,
            y: 200 - (bottom + 1),
            width: 101,
            height: (bottom + 1) - (top - 1),
        }
    }

    /// A selection-only change (no row change) must still produce bounded
    /// damage, and that damage must cover BOTH the current selection's rows
    /// (the new highlight) and the previous selection's rows (erasing the
    /// old one) -- the old-rows half is what a shrinking or moving
    /// selection needs to avoid leaving a stale highlight on screen. Uses
    /// two non-adjacent single-row spans so the result is provably two
    /// separate rects, not a bounding box spanning the rows between them
    /// (still load-bearing here).
    #[test]
    fn selection_only_change_damages_both_current_and_previous_rows() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            BoundedDamageSpans {
                current_selection: Some((2, 2)),
                previous_selection: Some((5, 5)),
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_run(2, 2), expected_run(5, 5)]),
            "damage must name both the new selection's row (2) and the old \
             selection's row (5) as two separate, non-contiguous rects"
        );
    }

    /// A change in the text the extra cursors recolour, with no row, selection,
    /// hover or search change, is bounded to exactly the rows named: the old
    /// rows (erasing the old colours) and the new, never the whole pane.
    #[test]
    fn a_text_recolouring_change_damages_only_its_rows() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            BoundedDamageSpans {
                text_override_rows: &[2, 7],
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_run(2, 2), expected_run(7, 7)]),
            "bounded to the two named rows, as separate rects"
        );
    }

    /// Rows an earlier build left out for want of atlas room, drawn by this
    /// one, are damaged on their own: no row changed, so nothing else names
    /// them. Rows beside a changed row merge into its run.
    #[test]
    fn revived_rows_are_damaged_without_a_changed_row() {
        let layout = identity_layout(20);

        let alone = build_bounded_damage(
            &ChangedRows::None,
            BoundedDamageSpans {
                revived_rows: &[4, 9],
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );
        assert_eq!(
            alone,
            PaneFrameDamage::Region(vec![expected_run(4, 4), expected_run(9, 9)])
        );

        let beside = build_bounded_damage(
            &ChangedRows::Rows(vec![3]),
            BoundedDamageSpans {
                revived_rows: &[4],
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );
        assert_eq!(beside, PaneFrameDamage::Region(vec![expected_run(3, 4)]));
    }

    /// A selection that stays attached to its text while the
    /// window slides beneath it (eviction at scrollback capacity) is painted
    /// on different screen rows each frame. The bounded damage must cover
    /// both extents -- the rows the highlight left AND the rows it moved to --
    /// even though no row changed and the selection itself did not. Here the
    /// highlight moves from rows 3..=4 to rows 2..=3; the union is one merged
    /// run over rows 2..=4, so the old bottom row (4) is repainted too.
    #[test]
    fn a_selection_slid_by_eviction_damages_the_old_and_the_new_rows() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            BoundedDamageSpans {
                current_selection: Some((2, 3)),
                previous_selection: Some((3, 4)),
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_run(2, 4)]),
            "the vacated row 4 and the newly covered row 2 must both be damaged"
        );
    }

    /// The clearing case: the current selection is `None` (nothing to
    /// draw this frame) but a previous selection was recorded. The union
    /// must still damage the previous selection's rows -- if it did not,
    /// the just-cleared highlight's pixels would never be repainted and
    /// would linger on screen forever (nothing else would ever touch
    /// those rows again).
    #[test]
    fn cleared_selection_still_damages_the_previous_rows() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            BoundedDamageSpans {
                previous_selection: Some((1, 3)),
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_run(1, 3)]),
            "clearing the selection (current None, previous Some) must \
             still damage the rows the now-erased highlight occupied"
        );
    }

    /// Overlapping sources -- a changed row that falls inside the current
    /// selection's span -- must merge into ONE rect, not two overlapping
    /// ones. This is the reason the three sources are combined into a
    /// single sorted, deduplicated row set before any run-merging runs:
    /// merging per-source first (row list -> one set of rects, selection ->
    /// another) would double-present the overlap, which is wasted work at
    /// best and, if a future change made a rect's bounds sensitive to which
    /// source produced it, a duplicate-rect correctness hazard at worst.
    #[test]
    fn a_changed_row_inside_the_selection_merges_into_one_rect() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::Rows(vec![3]),
            BoundedDamageSpans {
                current_selection: Some((2, 4)),
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_run(2, 4)]),
            "row 3 sits inside the selection's [2, 4] span, so the union \
             must merge to exactly one rect spanning [2, 4] -- two \
             separate (and here, overlapping) rects would be a bug"
        );
    }

    // ── command-block hover spans ─────────────────────────

    /// A hover-only change (no row change, no selection change) must still
    /// produce bounded damage, and that damage must cover BOTH the current
    /// hover's rows (drawing the new tint) and the previous hover's rows
    /// (erasing the old one) -- the old-rows half is what moving the hover
    /// from one command block to another needs to avoid leaving a stale
    /// tint on the block the pointer just left. Uses two non-adjacent
    /// single-row spans so the result is provably two separate rects, not
    /// a bounding box spanning the rows between them (still load-bearing here).
    #[test]
    fn hover_only_change_damages_both_current_and_previous_rows() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            BoundedDamageSpans {
                current_hover: Some((2, 2)),
                previous_hover: Some((5, 5)),
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_run(2, 2), expected_run(5, 5)]),
            "damage must name both the new hover's row (2) and the old \
             hover's row (5) as two separate, non-contiguous rects"
        );
    }

    /// The clearing case: the current hover is `None` (the pointer left the
    /// gutter, or left the block entirely) but a previous hover was
    /// recorded. The union must still damage the previous hover's rows --
    /// if it did not, the just-cleared tint's pixels would never be
    /// repainted and would linger on screen forever (nothing else would
    /// ever touch those rows again).
    #[test]
    fn cleared_hover_still_damages_the_previous_rows() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            BoundedDamageSpans {
                previous_hover: Some((1, 3)),
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_run(1, 3)]),
            "clearing the hover (current None, previous Some) must still \
             damage the rows the now-erased tint occupied"
        );
    }

    /// Overlapping sources -- a changed row that falls inside the current
    /// hover's span -- must merge into ONE rect, not two overlapping ones.
    /// Same reasoning as the selection/changed-row overlap above: merging
    /// per-source first would double-present the overlap.
    #[test]
    fn a_changed_row_inside_the_hover_merges_into_one_rect() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::Rows(vec![3]),
            BoundedDamageSpans {
                current_hover: Some((2, 4)),
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_run(2, 4)]),
            "row 3 sits inside the hover's [2, 4] span, so the union must \
             merge to exactly one rect spanning [2, 4] -- two separate \
             (and here, overlapping) rects would be a bug"
        );
    }

    /// Overlapping sources across two *different* sources -- a hover span
    /// that overlaps the current selection's span -- must also merge into
    /// ONE rect. This is the cross-source case:
    /// selection and hover are independent sources that can legitimately
    /// highlight the same rows at once (selecting text inside the block
    /// the pointer is hovering), and the union must not double-present
    /// that overlap either.
    #[test]
    fn a_hover_span_overlapping_the_selection_merges_into_one_rect() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            BoundedDamageSpans {
                current_selection: Some((2, 4)),
                current_hover: Some((3, 6)),
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_run(2, 6)]),
            "the selection's [2, 4] and the hover's [3, 6] overlap on rows \
             3-4, so the union must merge to exactly one rect spanning \
             [2, 6] -- two separate (and here, overlapping) rects would be \
             a bug"
        );
    }

    // ── Search-highlight rows ─────────────────────────────

    /// A search-only change (no row change, no selection, no hover) must
    /// still produce bounded damage, covering BOTH the current highlight
    /// rows (drawing the new tint) and the previous ones (erasing the old
    /// one) -- mirrors `selection_only_change_damages_both_current_and_previous_rows`
    /// and `hover_only_change_damages_both_current_and_previous_rows`.
    #[test]
    fn search_only_change_damages_both_current_and_previous_rows() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            BoundedDamageSpans {
                current_search_rows: &[2],
                previous_search_rows: &[5],
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_run(2, 2), expected_run(5, 5)]),
            "damage must name both the new search highlight's row (2) and \
             the old highlight's row (5) as two separate, non-contiguous \
             rects"
        );
    }

    /// Overlapping sources -- a search row that falls inside a changed
    /// row's run -- must merge into ONE rect, same reasoning as the
    /// selection/hover overlap tests above.
    #[test]
    fn a_search_row_inside_a_changed_run_merges_into_one_rect() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::Rows(vec![2, 3, 4]),
            BoundedDamageSpans {
                current_search_rows: &[3],
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_run(2, 4)]),
            "search row 3 sits inside the changed run [2, 4], so the union \
             must merge to exactly one rect"
        );
    }

    /// The load-bearing case for the `EmptyBoundedDamage`
    /// parameter: search is the sole bounded source, and its own
    /// current/previous highlight-row union is empty (no visible matches
    /// before or after -- e.g. a query edit that still matches nothing).
    /// The terminal-band contribution must be `Unchanged`, not `Full`: the
    /// popup's own damage is unioned in separately at the per-pane-frame
    /// level, so escalating the terminal band to `Full` here would be
    /// pure waste, not correctness.
    #[test]
    fn search_only_change_with_no_visible_matches_reports_unchanged() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            no_spans(),
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Unchanged,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Unchanged,
            "a search-only frame with no visible matches before or after \
             must report Unchanged, not Full"
        );
    }

    /// The control for the test above: with nothing at all bound (the
    /// shape selection/hover/row sources hit when their own extent
    /// collapses behind a fold), `EmptyBoundedDamage::Full` must still
    /// yield `Full` -- proving the enum threads through correctly in both
    /// directions, not just the new one.
    #[test]
    fn nothing_bound_with_full_empty_fallback_reports_full() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            no_spans(),
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        assert_eq!(damage, PaneFrameDamage::Full);
    }

    // ── Cursor quad rects ────────────────────────────────────────────────

    /// A mid-glide frame: a content row changed (10) while the cursor moved
    /// between two fractional positions on rows 2-4. The result is the row
    /// run for the content row, then one cell-sized rect for the quad drawn
    /// last frame and one for the quad drawn this frame. No full-width rect
    /// may cover the rows only the cursor touched: the cursor is painted at
    /// the animated position, and a full-width band per cursor move would
    /// over-report (and miss the drawn pixels when the real row differs).
    #[test]
    fn mid_glide_frame_carries_both_quad_rects_and_no_full_width_cursor_row() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::Rows(vec![10]),
            BoundedDamageSpans {
                previous_cursor_quad: Some(quad(PREVIOUS_QUAD)),
                current_cursor_quad: Some(quad(CURRENT_QUAD)),
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Full,
        );

        let previous = expected_cursor_rect(PREVIOUS_QUAD);
        let current = expected_cursor_rect(CURRENT_QUAD);
        // Worked by hand for the previous quad: x 35.6..45.6 and y 24.4..34.4
        // round outward to 35..46 / 24..35 and gain the 1px pad, giving a
        // 13x13 rect whose bottom-left y is 200 - 36.
        assert_eq!(
            previous,
            PaneDamageRect {
                x: 34,
                y: 164,
                width: 13,
                height: 13,
            }
        );
        let PaneFrameDamage::Region(rects) = &damage else {
            panic!("expected a Region, got {damage:?}");
        };
        assert_eq!(
            rects,
            &vec![expected_run(10, 10), previous, current],
            "the content row's run, then the previous and current quads as \
             two separate rects"
        );
        let full_width: Vec<_> = rects.iter().filter(|r| r.width == 101).collect();
        assert_eq!(
            full_width,
            vec![&expected_run(10, 10)],
            "only the changed row may span the viewport; rows 2-4 are \
             touched by the cursor alone and must not be widened to full rows"
        );
    }

    /// With no row source at all the cursor quads are the whole bound:
    /// `Region` of exactly the previous and current rects, even though the
    /// empty-row fallback would otherwise have said `Unchanged`.
    #[test]
    fn cursor_quads_alone_bound_the_frame_even_when_the_fallback_is_unchanged() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            BoundedDamageSpans {
                previous_cursor_quad: Some(quad(PREVIOUS_QUAD)),
                current_cursor_quad: Some(quad(CURRENT_QUAD)),
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Unchanged,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![
                expected_cursor_rect(PREVIOUS_QUAD),
                expected_cursor_rect(CURRENT_QUAD),
            ])
        );
    }

    /// Search-only empty damage stays `Unchanged` when the cursor state did
    /// not change (both quads are `None`, which is what the caller passes
    /// when `cursor_state_changed` is false).
    #[test]
    fn no_cursor_quads_leave_search_only_empty_damage_unchanged() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            no_spans(),
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Unchanged,
        );

        assert_eq!(damage, PaneFrameDamage::Unchanged);
    }

    /// A cursor that just appeared (nothing was drawn last frame) damages
    /// only the current quad; there is no previous rect to invent.
    #[test]
    fn a_newly_visible_cursor_damages_only_its_current_quad() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            BoundedDamageSpans {
                previous_cursor_quad: None,
                current_cursor_quad: Some(quad(CURRENT_QUAD)),
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Unchanged,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_cursor_rect(CURRENT_QUAD)])
        );
    }

    /// A cursor that just disappeared (hidden, or blinked off) damages only
    /// the quad it left on screen, which is what erases it.
    #[test]
    fn a_newly_hidden_cursor_damages_only_its_previous_quad() {
        let layout = identity_layout(20);

        let damage = build_bounded_damage(
            &ChangedRows::None,
            BoundedDamageSpans {
                previous_cursor_quad: Some(quad(PREVIOUS_QUAD)),
                current_cursor_quad: None,
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            geometry(),
            EmptyBoundedDamage::Unchanged,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![expected_cursor_rect(PREVIOUS_QUAD)])
        );
    }

    /// A drawn quad whose rect does not resolve (here entirely below the
    /// framebuffer) cannot be bounded and must escalate to `Full`, with or
    /// without other bounded sources; dropping it would leave stale cursor
    /// pixels on screen.
    #[test]
    fn an_unresolvable_cursor_quad_escalates_to_full() {
        let layout = identity_layout(20);
        let off_screen = quad((0.0, 1000.0, 10.0, 10.0));

        for (changed_rows, current, previous) in [
            (ChangedRows::None, Some(off_screen), None),
            (ChangedRows::None, None, Some(off_screen)),
            (
                ChangedRows::Rows(vec![10]),
                Some(quad(CURRENT_QUAD)),
                Some(off_screen),
            ),
        ] {
            let damage = build_bounded_damage(
                &changed_rows,
                BoundedDamageSpans {
                    current_cursor_quad: current,
                    previous_cursor_quad: previous,
                    ..no_spans()
                },
                &layout.row_map,
                &layout,
                geometry(),
                EmptyBoundedDamage::Unchanged,
            );

            assert_eq!(damage, PaneFrameDamage::Full);
        }
    }

    /// A changed row plus both cursor quads, on a larger pane than the shared
    /// [`geometry`] (20px rows, 800px-wide viewport, 1000px framebuffer),
    /// yields the row's run followed by the previous then the current cursor
    /// rect, in that order. Every expected rect is worked out from literal
    /// pixel extents through `PaneDamageRect::from_cursor_cells`, not through
    /// [`build_bounded_damage`].
    #[test]
    fn a_changed_row_with_both_cursor_quads_yields_the_run_then_previous_then_current() {
        let layout = identity_layout(50);
        let large_geometry = RowDamageGeometry {
            row_h_f: 20.0,
            viewport_width_px: 800.0,
            vp_left_px: 0.0,
            vp_top_px: 0.0,
            fb_height_px: 1000,
        };
        let previous = (35.6, 44.4, 10.0, 20.0);
        let current = (32.2, 56.8, 10.0, 20.0);
        let expected_rect = |cell: (f32, f32, f32, f32)| {
            PaneDamageRect::from_cursor_cells(0.0, 0.0, 1000, &[cell])
                .expect("the literal extent lies inside the framebuffer")
        };

        let damage = build_bounded_damage(
            &ChangedRows::Rows(vec![30]),
            BoundedDamageSpans {
                previous_cursor_quad: Some(quad(previous)),
                current_cursor_quad: Some(quad(current)),
                ..no_spans()
            },
            &layout.row_map,
            &layout,
            large_geometry,
            EmptyBoundedDamage::Full,
        );

        assert_eq!(
            damage,
            PaneFrameDamage::Region(vec![
                expected_rect((0.0, 600.0, 800.0, 20.0)),
                expected_rect(previous),
                expected_rect(current),
            ])
        );
    }
}

#[cfg(all(test, target_os = "linux", feature = "gl-pixel"))]
mod cursor_trail_pixel_harness_tests;

#[cfg(all(test, target_os = "linux", feature = "gl-pixel"))]
mod atlas_shortfall_pixel_harness_tests;

#[cfg(test)]
mod overlay_paint_damage_tests;

#[cfg(test)]
mod password_lock_damage_tests;

#[cfg(test)]
mod search_frame_tests;

#[cfg(test)]
mod text_sizing_page_damage_tests;

#[cfg(test)]
mod text_sizing_damage_stress_tests;

#[cfg(test)]
mod cursor_only_damage_tests {
    //! [`cursor_only_damage`] is the whole damage decision of a cursor-only
    //! frame. Expected rects are worked out from literal pixel extents, never
    //! through the function under test.
    use super::*;
    use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};

    /// Framebuffer height shared by every test, in physical pixels.
    const FB_HEIGHT: i32 = 200;

    const fn quad((x, y, width, height): (f32, f32, f32, f32)) -> CursorQuadRect {
        CursorQuadRect {
            x,
            y,
            width,
            height,
        }
    }

    /// The rect a frame must report for `cells`, via the sanctioned transform
    /// applied to literal pixel extents.
    fn expected(cells: &[(f32, f32, f32, f32)]) -> PaneDamageRect {
        PaneDamageRect::from_cursor_cells(0.0, 0.0, FB_HEIGHT, cells)
            .expect("the literal cells lie inside the framebuffer")
    }

    /// The damage rect carried by a cursor-only report.
    fn rect_of(damage: PaneFrameDamage) -> PaneDamageRect {
        match damage {
            PaneFrameDamage::CursorOnly(Some(rect)) => rect,
            other => panic!("expected CursorOnly(Some(_)), got {other:?}"),
        }
    }

    /// Whether `rect` (bottom-left origin) covers the top-left-origin pixel
    /// extent `(x, y, width, height)`.
    fn covers(rect: PaneDamageRect, (x, y, width, height): (f32, f32, f32, f32)) -> bool {
        let to_f32 = |value: i32| -> f32 {
            value
                .approx_as::<f32>()
                .expect("a test pixel extent converts to f32")
        };
        let fb_height = to_f32(FB_HEIGHT);
        let gl_bottom = fb_height - (y + height);
        let gl_top = fb_height - y;
        let left = to_f32(rect.x);
        let right = to_f32(rect.x + rect.width);
        let bottom = to_f32(rect.y);
        let top = to_f32(rect.y + rect.height);
        left <= x && right >= x + width && bottom <= gl_bottom && top >= gl_top
    }

    /// A glide step: the real cursor cell did not change, but the drawn quad
    /// moved to a new fractional position. The report must cover the quad
    /// drawn last frame as well as the new one.
    #[test]
    fn steady_glide_frame_covers_the_previous_drawn_quad() {
        let previous = (35.6, 24.4, 10.0, 10.0);
        let current = (32.2, 36.8, 10.0, 10.0);

        let damage = cursor_only_damage(quad(current), Some(quad(previous)), 0.0, 0.0, FB_HEIGHT);
        let rect = rect_of(damage);

        assert_eq!(rect, expected(&[current, previous]));
        assert!(
            covers(rect, previous),
            "previous quad pixels must be damaged"
        );
        assert!(covers(rect, current), "current quad pixels must be damaged");
        assert_ne!(
            rect,
            expected(&[current]),
            "the previous quad must widen the rect beyond the current quad"
        );
    }

    /// A steady glide on a tall framebuffer: the report is exactly the union of
    /// the current cell then the previous cell, and with no previous quad it is
    /// exactly the current cell alone. Both expectations are computed on the
    /// literal tuples, not through `cursor_only_damage`.
    #[test]
    fn steady_glide_matches_literal_cell_union_on_tall_framebuffer() {
        const TALL_FB_HEIGHT: i32 = 1000;
        let previous = (35.6, 44.4, 10.0, 20.0);
        let current = (32.2, 56.8, 10.0, 20.0);

        let with_previous = cursor_only_damage(
            quad(current),
            Some(quad(previous)),
            0.0,
            0.0,
            TALL_FB_HEIGHT,
        );
        assert_eq!(
            with_previous,
            PaneFrameDamage::CursorOnly(PaneDamageRect::from_cursor_cells(
                0.0,
                0.0,
                TALL_FB_HEIGHT,
                &[current, previous]
            ))
        );

        let without_previous = cursor_only_damage(quad(current), None, 0.0, 0.0, TALL_FB_HEIGHT);
        assert_eq!(
            without_previous,
            PaneFrameDamage::CursorOnly(PaneDamageRect::from_cursor_cells(
                0.0,
                0.0,
                TALL_FB_HEIGHT,
                &[current]
            ))
        );
    }

    /// Nothing was drawn last frame (hidden or blinked off): only the current
    /// quad is damaged.
    #[test]
    fn no_previous_quad_damages_only_the_current_quad() {
        let current = (32.2, 36.8, 10.0, 10.0);

        let damage = cursor_only_damage(quad(current), None, 0.0, 0.0, FB_HEIGHT);

        assert_eq!(rect_of(damage), expected(&[current]));
    }

    /// A previous quad drawn on a double-width row is twice the cell width and
    /// must be covered in full, not at the current row's width.
    #[test]
    fn double_width_previous_quad_is_fully_covered() {
        let previous = (40.0, 24.0, 20.0, 10.0);
        let current = (10.0, 24.0, 10.0, 10.0);

        let damage = cursor_only_damage(quad(current), Some(quad(previous)), 0.0, 0.0, FB_HEIGHT);
        let rect = rect_of(damage);

        assert!(
            covers(rect, previous),
            "the 2x-wide previous quad must be covered"
        );
        assert!(covers(rect, current));
        assert_eq!(rect, expected(&[current, previous]));
    }

    /// The viewport origin shifts the quads into framebuffer space.
    #[test]
    fn viewport_origin_offsets_both_quads() {
        let previous = (5.0, 4.0, 10.0, 10.0);
        let current = (25.0, 14.0, 10.0, 10.0);

        let damage = cursor_only_damage(quad(current), Some(quad(previous)), 50.0, 30.0, FB_HEIGHT);

        let shift = |(x, y, w, h): (f32, f32, f32, f32)| (x + 50.0, y + 30.0, w, h);
        assert_eq!(
            rect_of(damage),
            expected(&[shift(current), shift(previous)])
        );
    }

    /// With no extras on either side the damage is [`cursor_only_damage`]'s,
    /// exactly.
    #[test]
    fn no_extras_is_the_plain_cursor_only_damage() {
        let previous = (35.6, 24.4, 10.0, 10.0);
        let current = (32.2, 36.8, 10.0, 10.0);
        assert_eq!(
            cursor_only_damage_with_extras(
                quad(current),
                Some(quad(previous)),
                ExtraQuads::NONE,
                (0.0, 0.0, FB_HEIGHT),
            ),
            cursor_only_damage(quad(current), Some(quad(previous)), 0.0, 0.0, FB_HEIGHT)
        );
    }

    /// The rects of a `Region` report.
    fn rects_of(damage: PaneFrameDamage) -> Vec<PaneDamageRect> {
        match damage {
            PaneFrameDamage::Region(rects) => rects,
            other => panic!("expected Region(_), got {other:?}"),
        }
    }

    /// The damage of a changed extra is one rect per main quad and per old and
    /// new run, never the box spanning them: the pixels between the main
    /// cursor and the runs are not damaged.
    #[test]
    fn extras_add_only_their_old_and_new_runs() {
        let main = (10.0, 10.0, 10.0, 10.0);
        let old_run = (60.0, 50.0, 30.0, 10.0);
        let new_run = (60.0, 90.0, 40.0, 10.0);

        let damage = cursor_only_damage_with_extras(
            quad(main),
            Some(quad(main)),
            ExtraQuads {
                current: &[quad(new_run)],
                previous: &[quad(old_run)],
            },
            (0.0, 0.0, FB_HEIGHT),
        );
        let rects = rects_of(damage);

        assert_eq!(
            rects,
            vec![
                expected(&[main]),
                expected(&[main]),
                expected(&[old_run]),
                expected(&[new_run]),
            ]
        );
        assert!(rects.iter().any(|r| covers(*r, old_run)), "old run erased");
        assert!(rects.iter().any(|r| covers(*r, new_run)), "new run painted");
        // The gap between the main cursor and the runs is in no rect.
        let gap = (30.0, 30.0, 10.0, 10.0);
        assert!(!rects.iter().any(|r| covers(*r, gap)));
    }

    /// A blinking main cursor next to a far-away extra that did not change
    /// damages only the main cursor's own cells: the extra is not in it.
    #[test]
    fn a_far_unchanged_extra_does_not_widen_a_main_cursor_blink() {
        use crate::gui::renderer::ExtraCursorTextOverrides;
        use crate::gui::terminal::cursor_appearance::CursorAppearance;
        use freminal_common::buffer_states::multi_cursor::{
            ExtraCursorRun, ExtraCursorShape, ExtraCursors, ResolvedExtraCursorColor,
        };

        let main = (10.0, 10.0, 10.0, 10.0);
        let far_extra = (140.0, 170.0, 30.0, 10.0);

        let cursors = Arc::new(ExtraCursors {
            runs: vec![ExtraCursorRun {
                row: 8,
                left: 14,
                right: 16,
                shape: ExtraCursorShape::Block,
            }]
            .into_boxed_slice(),
            text: ResolvedExtraCursorColor::Unset,
            cursor: ResolvedExtraCursorColor::Unset,
        });
        let appearance = CursorAppearance::Hollow;
        let baseline = ExtraCursorBaseline {
            cursors: Arc::clone(&cursors),
            appearance: appearance.clone(),
            quads: vec![quad(far_extra)],
            text: ExtraCursorTextOverrides::default(),
        };
        // The extra is drawn exactly as before: the same allocation, the same
        // follow-main appearance and the same rects.
        let current = [quad(far_extra)];
        let extras = ExtraQuads::changed_since(&current, &cursors, &appearance, &baseline);
        assert!(extras.is_empty(), "an unchanged extra is left out");

        let damage = cursor_only_damage_with_extras(
            quad(main),
            Some(quad(main)),
            extras,
            (0.0, 0.0, FB_HEIGHT),
        );
        let rect = rect_of(damage);
        assert_eq!(rect, expected(&[main, main]));
        assert!(
            !covers(rect, far_extra),
            "the unchanged extra is not damaged"
        );
    }

    /// With the main cursor hidden last frame and this one, the extras still
    /// resolve a rect (the damage is never the degenerate `CursorOnly(None)`).
    #[test]
    fn extras_without_a_previous_main_quad_still_resolve() {
        let main = (10.0, 10.0, 10.0, 10.0);
        let run = (40.0, 40.0, 20.0, 10.0);
        let damage = cursor_only_damage_with_extras(
            quad(main),
            None,
            ExtraQuads {
                current: &[quad(run)],
                previous: &[],
            },
            (0.0, 0.0, FB_HEIGHT),
        );
        assert_eq!(rects_of(damage), vec![expected(&[main]), expected(&[run])]);
    }

    /// A run that cannot be bounded escalates to `Full` rather than vanishing.
    #[test]
    fn an_unresolvable_extra_escalates_to_full() {
        let main = (10.0, 10.0, 10.0, 10.0);
        let damage = cursor_only_damage_with_extras(
            quad(main),
            None,
            ExtraQuads {
                current: &[quad((10.0, 10.0, 10.0, 10.0))],
                previous: &[],
            },
            (0.0, 0.0, 0),
        );
        assert_eq!(damage, PaneFrameDamage::Full);
    }
}

#[cfg(test)]
mod full_pane_rebuild_damage_rect_tests {
    //! [`full_pane_rebuild_damage_rect`] builds
    //! the damage rect a full pane rebuild reports instead of escalating to
    //! `PaneFrameDamage::Full`. These tests exercise it directly at the
    //! pure-function level rather than through the full `show()` pipeline
    //! (which needs a GL context).
    use super::*;

    /// Physical scale factor shared by every test below.
    const PPP: f32 = 2.0;
    /// A framebuffer tall enough that a 50-logical-point-tall pane (100
    /// physical pixels) plus `from_cursor_cells`' 1px outward safety pad
    /// never clips against the bottom edge, so the tests exercising
    /// ordinary (non-clamped) geometry see un-clamped values.
    const TALL_FB_HEIGHT_PX: i32 = 300;
    /// A deliberately short framebuffer, used only by the framebuffer-clamp
    /// test below to put a pane rect entirely below the bottom edge.
    const SHORT_FB_HEIGHT_PX: i32 = 100;

    /// The pane-rect damage must be built from the WHOLE pane rect, not
    /// `terminal_rect` -- i.e. it must extend left of the terminal area
    /// when a gutter inset is present. This is the whole reason
    /// `full_pane_rebuild_damage_rect` takes `pane_rect` as a distinct
    /// parameter from `terminal_rect` rather than reusing `terminal_rect`
    /// alone (a full pane rebuild also repaints the command-block gutter
    /// strip and the scrollbar, both of which live inside `pane_rect` but
    /// outside `terminal_rect`). If this regressed to using `terminal_rect`'s
    /// bounds instead, the emitted rect's left edge would sit at the
    /// gutter's right edge instead of the pane's own left edge, and this
    /// assertion would fail.
    #[test]
    fn pane_rect_damage_extends_left_of_terminal_rect_when_a_gutter_inset_is_present() {
        // A 20-logical-point gutter inset: `terminal_rect` starts 20 points
        // right of `pane_rect`, matching `terminal_rect_origin`'s
        // `pane_rect.min.x + gutter_inset` convention.
        let pane_rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 50.0));
        let terminal_rect =
            egui::Rect::from_min_max(egui::pos2(20.0, 0.0), egui::pos2(100.0, 50.0));
        // `vp_left_px`/`vp_top_px` are `terminal_rect.min * ppp`, exactly as
        // computed at the `show` call site.
        let vp_left_px = terminal_rect.min.x * PPP;
        let vp_top_px = terminal_rect.min.y * PPP;

        let damage = full_pane_rebuild_damage_rect(
            pane_rect,
            terminal_rect,
            PPP,
            vp_left_px,
            vp_top_px,
            TALL_FB_HEIGHT_PX,
        )
        .expect("a well-formed pane rect must yield damage");

        // The pane's left edge is at physical x=0 (pane_rect.min.x=0 * ppp),
        // strictly left of the terminal viewport's own left edge at
        // physical x=40 (20.0 * 2.0) -- i.e. the gutter strip's width is
        // included.
        assert_eq!(
            damage.x, 0,
            "the damage rect must start at the PANE's left edge (physical \
             x=0), not the terminal viewport's left edge (physical x=40) -- \
             otherwise the gutter strip would never be repainted by a full \
             pane rebuild"
        );
        // Full pane width/height in physical pixels (100 * 2.0 = 200, 50 *
        // 2.0 = 100), plus the 1px safety pad `from_cursor_cells` always
        // applies outward on the left/top edge only (there is no separate
        // clamp on the right/bottom edges beyond the framebuffer's own
        // bounds, which `TALL_FB_HEIGHT_PX` is chosen not to hit here).
        assert_eq!(damage.width, 201);
        assert_eq!(damage.height, 101);
    }

    /// The ordinary case with no gutter (`pane_rect == terminal_rect`):
    /// behaves exactly like damaging the terminal viewport's own full
    /// bounds, with no leftward extension.
    #[test]
    fn pane_rect_damage_matches_terminal_rect_when_no_gutter_is_present() {
        let rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 50.0));
        let vp_left_px = rect.min.x * PPP;
        let vp_top_px = rect.min.y * PPP;

        let damage = full_pane_rebuild_damage_rect(
            rect,
            rect,
            PPP,
            vp_left_px,
            vp_top_px,
            TALL_FB_HEIGHT_PX,
        )
        .expect("a well-formed pane rect must yield damage");

        assert_eq!(damage.x, 0);
        assert_eq!(damage.width, 201);
        assert_eq!(damage.height, 101);
    }

    /// A degenerate pane rect (zero width) falls back to `None` -- which
    /// the `show` call site turns into `PaneFrameDamage::Full` -- rather
    /// than emitting a zero-area `Region`. A pane whose own bounds cannot
    /// be established genuinely cannot bound its damage.
    #[test]
    fn degenerate_zero_width_pane_rect_yields_none() {
        let pane_rect = egui::Rect::from_min_max(egui::pos2(10.0, 0.0), egui::pos2(10.0, 50.0));
        let vp_left_px = pane_rect.min.x * PPP;
        let vp_top_px = pane_rect.min.y * PPP;

        let damage = full_pane_rebuild_damage_rect(
            pane_rect,
            pane_rect,
            PPP,
            vp_left_px,
            vp_top_px,
            TALL_FB_HEIGHT_PX,
        );

        assert_eq!(
            damage, None,
            "a zero-width pane rect must yield None (-> Full at the call \
             site), never a zero-area Region"
        );
    }

    /// A degenerate pane rect (negative height, e.g. an inverted rect from
    /// an upstream bug) also falls back to `None`.
    #[test]
    fn degenerate_negative_extent_pane_rect_yields_none() {
        // `max.y < min.y` makes `height()` negative.
        let pane_rect = egui::Rect::from_min_max(egui::pos2(0.0, 50.0), egui::pos2(100.0, 0.0));
        let vp_left_px = pane_rect.min.x * PPP;
        let vp_top_px = 0.0;

        let damage = full_pane_rebuild_damage_rect(
            pane_rect,
            pane_rect,
            PPP,
            vp_left_px,
            vp_top_px,
            TALL_FB_HEIGHT_PX,
        );

        assert_eq!(
            damage, None,
            "a negative-extent pane rect must yield None (-> Full at the \
             call site)"
        );
    }

    /// A pane rect that lies entirely off the bottom of the framebuffer
    /// clamps away to nothing and also yields `None` -- the framebuffer
    /// clamp is the other degenerate case named in the design
    /// (`from_cursor_cells`' own bounds check), distinct from a
    /// zero/negative logical extent.
    #[test]
    fn pane_rect_clamped_entirely_off_the_framebuffer_yields_none() {
        let pane_rect = egui::Rect::from_min_max(egui::pos2(0.0, 200.0), egui::pos2(100.0, 250.0));
        let vp_left_px = pane_rect.min.x * PPP;
        let vp_top_px = pane_rect.min.y * PPP;

        let damage = full_pane_rebuild_damage_rect(
            pane_rect,
            pane_rect,
            PPP,
            vp_left_px,
            vp_top_px,
            SHORT_FB_HEIGHT_PX,
        );

        assert_eq!(
            damage, None,
            "a pane rect entirely below the framebuffer must clamp away to \
             nothing (-> Full at the call site), not emit a degenerate rect"
        );
    }
}

/// The two full-rebuild damage decisions `show()` used to make
/// inline ([`decide_full_rebuild`] and [`pane_damage_for_full_rebuild`]),
/// which needed a live egui `Ui` and so were untested. The end-to-end
/// "OSC 4 in one pane of two" test lives in `frame_dirty.rs`, next to the
/// fixtures it builds on.
#[cfg(test)]
mod full_rebuild_decision_tests {
    use super::*;
    use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};

    fn rect() -> PaneDamageRect {
        PaneDamageRect {
            x: 10,
            y: 20,
            width: 300,
            height: 200,
        }
    }

    /// No observation fired.
    fn quiet() -> FrameDirtyObservations {
        FrameDirtyObservations {
            content_changed: false,
            selection_changed: false,
            search_changed: false,
            hover_changed: false,
            image_frame_changed: false,
            image_pixels_changed: false,
            indexed_image_colors_changed: false,
            text_blink_changed: false,
            text_overrides_changed: false,
        }
    }

    /// Every combination of the five inputs of [`empty_bounded_fallback`]:
    /// `Unchanged` exactly when search and/or recoloured text changed and
    /// nothing else did.
    #[test]
    fn empty_bounded_fallback_is_unchanged_only_for_search_and_text_alone() {
        use super::super::frame_dirty::ChangedRows;
        for bits in 0u8..32 {
            let search = bits & 1 != 0;
            let selection = bits & 2 != 0;
            let hover = bits & 4 != 0;
            let rows = bits & 8 != 0;
            let text = bits & 16 != 0;
            let observations = FrameDirtyObservations {
                search_changed: search,
                selection_changed: selection,
                hover_changed: hover,
                text_overrides_changed: text,
                ..quiet()
            };
            let changed_rows = if rows {
                ChangedRows::Rows(vec![0])
            } else {
                ChangedRows::None
            };
            let expected = if (search || text) && !selection && !hover && !rows {
                EmptyBoundedDamage::Unchanged
            } else {
                EmptyBoundedDamage::Full
            };
            assert_eq!(
                empty_bounded_fallback(observations, &changed_rows),
                expected,
                "search={search} selection={selection} hover={hover} rows={rows} text={text}"
            );
        }
    }

    #[test]
    fn a_full_rebuild_with_a_pane_rect_reports_that_region() {
        assert_eq!(
            pane_damage_for_full_rebuild(Some(rect())),
            PaneFrameDamage::Region(vec![rect()])
        );
    }

    #[test]
    fn a_full_rebuild_with_degenerate_pane_bounds_falls_back_to_full() {
        assert_eq!(pane_damage_for_full_rebuild(None), PaneFrameDamage::Full);
    }

    #[test]
    fn cursor_only_never_runs_the_full_rebuild() {
        // Even with every observation firing and the pane never built: the
        // `CursorOnly` outcome already excluded those, so it fully
        // determines the frame.
        let all = FrameDirtyObservations {
            content_changed: true,
            selection_changed: true,
            search_changed: true,
            hover_changed: true,
            image_frame_changed: true,
            image_pixels_changed: true,
            indexed_image_colors_changed: true,
            text_blink_changed: true,
            text_overrides_changed: true,
        };
        assert_eq!(
            decide_full_rebuild(VertexRebuild::CursorOnly, all, PriorVertexState::NeverBuilt),
            None
        );
    }

    #[test]
    fn bounded_is_a_bounded_full_rebuild() {
        assert_eq!(
            decide_full_rebuild(VertexRebuild::Bounded, quiet(), PriorVertexState::Built),
            Some(FullRebuildDamage::Bounded)
        );
    }

    #[test]
    fn reevaluate_with_nothing_changed_on_a_built_pane_reuses_the_buffers() {
        assert_eq!(
            decide_full_rebuild(
                VertexRebuild::ReevaluateFullRebuild,
                quiet(),
                PriorVertexState::Built
            ),
            None
        );
    }

    #[test]
    fn reevaluate_on_a_never_built_pane_is_a_full_rebuild() {
        assert_eq!(
            decide_full_rebuild(
                VertexRebuild::ReevaluateFullRebuild,
                quiet(),
                PriorVertexState::NeverBuilt
            ),
            Some(FullRebuildDamage::Full)
        );
    }

    #[test]
    fn reevaluate_rebuilds_in_full_for_each_trigger_individually() {
        let triggers: [(&str, FrameDirtyObservations); 8] = [
            (
                "content_changed",
                FrameDirtyObservations {
                    content_changed: true,
                    ..quiet()
                },
            ),
            (
                "selection_changed",
                FrameDirtyObservations {
                    selection_changed: true,
                    ..quiet()
                },
            ),
            (
                "search_changed",
                FrameDirtyObservations {
                    search_changed: true,
                    ..quiet()
                },
            ),
            (
                "hover_changed",
                FrameDirtyObservations {
                    hover_changed: true,
                    ..quiet()
                },
            ),
            (
                "image_frame_changed",
                FrameDirtyObservations {
                    image_frame_changed: true,
                    ..quiet()
                },
            ),
            (
                "image_pixels_changed",
                FrameDirtyObservations {
                    image_pixels_changed: true,
                    ..quiet()
                },
            ),
            (
                "indexed_image_colors_changed",
                FrameDirtyObservations {
                    indexed_image_colors_changed: true,
                    ..quiet()
                },
            ),
            (
                "text_blink_changed",
                FrameDirtyObservations {
                    text_blink_changed: true,
                    ..quiet()
                },
            ),
        ];
        for (name, observations) in triggers {
            assert_eq!(
                decide_full_rebuild(
                    VertexRebuild::ReevaluateFullRebuild,
                    observations,
                    PriorVertexState::Built
                ),
                Some(FullRebuildDamage::Full),
                "{name} alone must force a full rebuild"
            );
        }
    }

    #[test]
    fn prior_vertex_state_tracks_the_cursor_vert_range() {
        let render_state = new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new())));
        assert_eq!(
            PriorVertexState::of(&render_state),
            PriorVertexState::NeverBuilt
        );
        // A built pane with an EMPTY cursor range (blink-off, no decoration
        // quads) is still built: emptiness is not the signal.
        render_state.lock().unwrap().cursor_vert_range = Some(CursorVertRange { start: 0, len: 0 });
        assert_eq!(PriorVertexState::of(&render_state), PriorVertexState::Built);
    }
}

#[cfg(test)]
mod progress_bar_geometry_tests {
    //! [`progress_bar_track_rect`], [`progress_fill_rect`],
    //! and [`merge_region_damage`] exercised directly at the pure-function
    //! level, mirroring `full_pane_rebuild_damage_rect_tests` above.
    use super::*;
    use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};

    // ── progress_bar_track_rect ──────────────────────────────────────────

    /// The track spans the pane's FULL width (including any gutter strip
    /// to its left), anchored to the pane's top edge, with the given
    /// height -- not the terminal cell grid's width, and not centered.
    #[test]
    fn track_rect_spans_full_pane_width_at_the_top_edge() {
        let pane_rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(200.0, 100.0));

        let track = progress_bar_track_rect(pane_rect, 3.0);

        assert_eq!(track.min, egui::pos2(0.0, 0.0));
        assert_eq!(track.max, egui::pos2(200.0, 3.0));
    }

    /// A gutter-shifted pane (nonzero `pane_rect.min.x`) still has the
    /// track start at the pane's own left edge, not the terminal viewport's
    /// -- mirroring `full_pane_rebuild_damage_rect`'s use of `pane_rect`
    /// rather than `terminal_rect` for the same reason (the bar spans the
    /// gutter strip too).
    #[test]
    fn track_rect_starts_at_the_panes_own_left_edge() {
        let pane_rect = egui::Rect::from_min_max(egui::pos2(50.0, 10.0), egui::pos2(250.0, 110.0));

        let track = progress_bar_track_rect(pane_rect, 4.0);

        assert_eq!(track.min, egui::pos2(50.0, 10.0));
        assert_eq!(track.max, egui::pos2(250.0, 14.0));
    }

    // ── progress_fill_rect ───────────────────────────────────────────────

    /// 0% fills nothing: the fill rect collapses to a zero-width sliver at
    /// the track's left edge.
    #[test]
    fn fill_rect_at_zero_percent_has_zero_width() {
        let track = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(200.0, 3.0));

        let fill = progress_fill_rect(track, 0);

        assert_eq!(fill.min, track.min);
        assert!(fill.width().abs() < f32::EPSILON);
        assert!((fill.height() - track.height()).abs() < f32::EPSILON);
    }

    /// 100% fills the entire track width.
    #[test]
    fn fill_rect_at_100_percent_matches_the_full_track_width() {
        let track = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(200.0, 3.0));

        let fill = progress_fill_rect(track, 100);

        assert_eq!(fill.min, track.min);
        assert!((fill.max.x - track.max.x).abs() < f32::EPSILON);
        assert!((fill.height() - track.height()).abs() < f32::EPSILON);
    }

    /// An intermediate percentage fills exactly that fraction of the
    /// track's width, left-anchored -- the core percent -> pixel-width
    /// conversion this function exists to isolate for direct testing.
    #[test]
    fn fill_rect_at_50_percent_is_half_the_track_width() {
        let track = egui::Rect::from_min_max(egui::pos2(10.0, 0.0), egui::pos2(210.0, 3.0));

        let fill = progress_fill_rect(track, 50);

        assert!((fill.min.x - 10.0).abs() < f32::EPSILON);
        assert!((fill.width() - 100.0).abs() < f32::EPSILON);
    }

    /// A `percent` above 100 (should never occur -- `ProgressReport` already
    /// clamps at parse time -- but this is a pure function with no way to
    /// enforce that at the type level) is clamped rather than overflowing
    /// the track's own bounds.
    #[test]
    fn fill_rect_clamps_percent_above_100() {
        let track = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(200.0, 3.0));

        let fill = progress_fill_rect(track, 255);

        assert!((fill.max.x - track.max.x).abs() < f32::EPSILON);
    }

    // ── merge_region_damage ────────────────────────────────────────────

    fn dr(x: i32) -> PaneDamageRect {
        PaneDamageRect {
            x,
            y: 0,
            width: 10,
            height: 3,
        }
    }

    /// Merging into `Unchanged` (the common case: nothing else changed
    /// this frame besides the progress bar) produces a `Region` containing
    /// exactly the bar's rect.
    #[test]
    fn merge_into_unchanged_yields_region_with_only_the_bar_rect() {
        let result = merge_region_damage(PaneFrameDamage::Unchanged, Some(dr(1)));
        assert_eq!(result, PaneFrameDamage::Region(vec![dr(1)]));
    }

    /// Merging into an existing `CursorOnly(Some(rect))` (e.g. the cursor
    /// also moved this frame) upgrades to `Region` carrying BOTH rects, in
    /// order -- neither is dropped.
    #[test]
    fn merge_into_cursor_only_preserves_both_rects() {
        let result = merge_region_damage(PaneFrameDamage::CursorOnly(Some(dr(5))), Some(dr(1)));
        assert_eq!(result, PaneFrameDamage::Region(vec![dr(5), dr(1)]));
    }

    /// Merging into an existing `Region(rects)` (e.g. a bounded content
    /// rebuild ran this same frame) appends the bar's rect rather than
    /// replacing the existing ones.
    #[test]
    fn merge_into_region_appends_the_bar_rect() {
        let result = merge_region_damage(PaneFrameDamage::Region(vec![dr(3), dr(7)]), Some(dr(1)));
        assert_eq!(result, PaneFrameDamage::Region(vec![dr(3), dr(7), dr(1)]));
    }

    /// `Full` is left untouched -- it already covers the bar's rect, and
    /// downgrading it would be a correctness regression, not an
    /// optimization.
    #[test]
    fn merge_into_full_stays_full() {
        let result = merge_region_damage(PaneFrameDamage::Full, Some(dr(1)));
        assert_eq!(result, PaneFrameDamage::Full);
    }

    /// A degenerate `CursorOnly(None)` (already Full-equivalent once
    /// aggregated) is left as-is rather than being "fixed up" into
    /// something boundable -- it already forces `Full` at aggregation
    /// regardless of what this function does with it.
    #[test]
    fn merge_into_cursor_only_none_is_left_unchanged() {
        let result = merge_region_damage(PaneFrameDamage::CursorOnly(None), Some(dr(1)));
        assert_eq!(result, PaneFrameDamage::CursorOnly(None));
    }

    /// A `None` bar rect (the geometry conversion itself degenerated) means
    /// the bar's extent cannot be bounded, so the whole pane escalates to
    /// `Full` regardless of what damage was already decided -- the
    /// complete-bound rule (`freminal-damage-model` section 6): an
    /// unprovable bound must over-report, never silently drop the change.
    #[test]
    fn merge_with_no_bar_rect_escalates_to_full() {
        assert_eq!(
            merge_region_damage(PaneFrameDamage::Unchanged, None),
            PaneFrameDamage::Full
        );
        assert_eq!(
            merge_region_damage(PaneFrameDamage::Region(vec![dr(3)]), None),
            PaneFrameDamage::Full
        );
    }
}

#[cfg(test)]
mod command_block_overlay_damage_tests {
    //! The command-block gutter strip and duration labels are painted by the
    //! plain egui painter outside the vertex buffers, so a config change to
    //! either trips no content signal. [`CommandBlockOverlayStyle`] and
    //! [`merge_overlay_style_damage`] are what make that change reach a
    //! presented frame, and what keep an unchanged frame quiet.
    use super::*;
    use crate::gui::frame_damage::{PaneDamageInput, decide_frame_damage};
    use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};
    use freminal_common::config::CommandBlocksConfig;
    use std::cell::Cell;

    /// A gutter inset of the order the default `Left` gutter produces.
    const INSET: f32 = 6.0;

    fn pane_rect() -> PaneDamageRect {
        PaneDamageRect {
            x: 0,
            y: 0,
            width: 400,
            height: 300,
        }
    }

    fn config(show_duration: bool, threshold: f32) -> CommandBlocksConfig {
        CommandBlocksConfig {
            show_duration,
            duration_threshold_secs: threshold,
            ..CommandBlocksConfig::default()
        }
    }

    #[test]
    fn identical_inputs_give_the_same_style() {
        assert_eq!(
            CommandBlockOverlayStyle::of(INSET, &config(true, 2.0)),
            CommandBlockOverlayStyle::of(INSET, &config(true, 2.0))
        );
    }

    #[test]
    fn the_gutter_being_on_or_off_is_part_of_the_style() {
        assert_ne!(
            CommandBlockOverlayStyle::of(INSET, &config(true, 2.0)),
            CommandBlockOverlayStyle::of(0.0, &config(true, 2.0))
        );
    }

    #[test]
    fn showing_duration_labels_is_part_of_the_style() {
        assert_ne!(
            CommandBlockOverlayStyle::of(INSET, &config(true, 2.0)),
            CommandBlockOverlayStyle::of(INSET, &config(false, 2.0))
        );
    }

    #[test]
    fn the_duration_threshold_is_part_of_the_style_while_labels_are_shown() {
        assert_ne!(
            CommandBlockOverlayStyle::of(INSET, &config(true, 2.0)),
            CommandBlockOverlayStyle::of(INSET, &config(true, 5.0))
        );
    }

    /// With labels off no label can be drawn, so editing the threshold
    /// changes no pixel and must not damage the pane.
    #[test]
    fn the_threshold_is_irrelevant_while_labels_are_hidden() {
        assert_eq!(
            CommandBlockOverlayStyle::of(INSET, &config(false, 2.0)),
            CommandBlockOverlayStyle::of(INSET, &config(false, 5.0))
        );
    }

    /// Labels need command blocks: with the master switch off none is drawn
    /// whatever the label settings say.
    #[test]
    fn labels_are_not_drawn_while_command_blocks_are_disabled() {
        let disabled = |show_duration, threshold| CommandBlocksConfig {
            enabled: false,
            ..config(show_duration, threshold)
        };
        assert_eq!(
            CommandBlockOverlayStyle::of(0.0, &disabled(true, 2.0)),
            CommandBlockOverlayStyle::of(0.0, &disabled(false, 9.0))
        );
    }

    #[test]
    fn a_changed_style_merges_the_panes_own_rect_into_an_unchanged_pane() {
        let previous = CommandBlockOverlayStyle::of(0.0, &config(true, 2.0));
        let current = CommandBlockOverlayStyle::of(INSET, &config(true, 2.0));

        let merged =
            merge_overlay_style_damage(PaneFrameDamage::Unchanged, Some(previous), current, || {
                Some(pane_rect())
            });

        assert_eq!(merged, PaneFrameDamage::Region(vec![pane_rect()]));
    }

    #[test]
    fn an_unchanged_style_adds_no_damage_and_computes_no_geometry() {
        let style = CommandBlockOverlayStyle::of(INSET, &config(true, 2.0));
        let geometry_requested = Cell::new(false);

        let merged =
            merge_overlay_style_damage(PaneFrameDamage::Unchanged, Some(style), style, || {
                geometry_requested.set(true);
                Some(pane_rect())
            });

        assert_eq!(merged, PaneFrameDamage::Unchanged);
        assert!(
            !geometry_requested.get(),
            "a steady-state frame must not pay for the pane geometry"
        );
    }

    #[test]
    fn a_change_never_downgrades_damage_the_pane_already_reported() {
        let previous = CommandBlockOverlayStyle::of(0.0, &config(true, 2.0));
        let current = CommandBlockOverlayStyle::of(INSET, &config(true, 2.0));

        assert_eq!(
            merge_overlay_style_damage(PaneFrameDamage::Full, Some(previous), current, || Some(
                pane_rect()
            )),
            PaneFrameDamage::Full
        );
    }

    #[test]
    fn a_degenerate_pane_rect_escalates_to_full() {
        let previous = CommandBlockOverlayStyle::of(0.0, &config(true, 2.0));
        let current = CommandBlockOverlayStyle::of(INSET, &config(true, 2.0));

        assert_eq!(
            merge_overlay_style_damage(PaneFrameDamage::Unchanged, Some(previous), current, || {
                None
            }),
            PaneFrameDamage::Full
        );
    }

    /// The whole frame, as the terminal-wide decision sees it: an idle pane
    /// whose gutter was just toggled presents exactly that pane's rect, and
    /// the next idle frame presents nothing.
    #[test]
    fn a_gutter_toggle_in_an_idle_pane_presents_the_pane_then_goes_quiet() {
        let off = CommandBlockOverlayStyle::of(0.0, &config(true, 2.0));
        let on = CommandBlockOverlayStyle::of(INSET, &config(true, 2.0));
        let frame = |damage| {
            decide_frame_damage(
                false,
                false,
                &[PaneDamageInput {
                    bell_active: false,
                    cursor_damage: damage,
                    search_overlay_rects: Vec::new(),
                }],
            )
        };

        let toggled = frame(merge_overlay_style_damage(
            PaneFrameDamage::Unchanged,
            Some(off),
            on,
            || Some(pane_rect()),
        ));
        assert!(
            matches!(&toggled, freminal_windowing::FrameDamage::Partial(rects) if rects.len() == 1),
            "the toggle frame must present the pane's rect, got {toggled:?}"
        );

        let steady = frame(merge_overlay_style_damage(
            PaneFrameDamage::Unchanged,
            Some(on),
            on,
            || Some(pane_rect()),
        ));
        assert!(
            matches!(steady, freminal_windowing::FrameDamage::None),
            "the next idle frame must present nothing, got {steady:?}"
        );
    }
}

#[cfg(test)]
mod gutter_hover_trigger_tests {
    //! The gutter strip is the sole hover trigger; hovering output
    //! cells does not tint a command block.
    use super::*;
    use freminal_common::buffer_states::command_block::{CommandBlock, CommandBlockId};
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::config::{CommandBlocksConfig, GutterPosition};
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use std::time::SystemTime;

    /// A snapshot with a single finished block spanning screen rows 1..=3,
    /// `term_height` rows tall, scrolled to the live bottom (so
    /// `win_start == 0`).
    fn snapshot_with_block(term_height: usize) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.term_width = 80;
        snap.term_height = term_height;
        snap.total_rows = term_height; // win_start = total - height - 0 = 0
        snap.scroll_offset = 0;
        let block = CommandBlock {
            id: CommandBlockId::next(),
            key: MarkerKey::freminal("t"),
            prompt_start_row: RowNumber::new(1),
            command_start_row: Some(RowNumber::new(1)),
            output_start_row: Some(RowNumber::new(2)),
            end_row: Some(RowNumber::new(3)),
            exit_code: Some(0),
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH),
            verdict: freminal_common::buffer_states::command_block::FinishVerdict::FromExitCode,
        };
        snap.command_blocks = std::sync::Arc::from(vec![block]);
        snap
    }

    /// Geometry: 10px logical cells, gutter inset 8px, pane top-left at (0,0).
    /// Terminal rect therefore starts at x=8.  Row 2 spans y in [20,30).
    fn geometry() -> (Rect, Rect, f32, f32) {
        let cell_h = 10.0_f32;
        let inset = 8.0_f32;
        let pane_rect = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(808.0, 500.0));
        let terminal_rect = Rect::from_min_max(egui::pos2(inset, 0.0), egui::pos2(808.0, 500.0));
        (pane_rect, terminal_rect, inset, cell_h)
    }

    #[test]
    fn hovering_gutter_row_tints_the_block() {
        let snap = snapshot_with_block(24);
        let (pane_rect, terminal_rect, inset, cell_h) = geometry();
        let cfg = CommandBlocksConfig::default();
        let mut vs = ViewState::new();
        // Pointer in the gutter (x=4, inside [0,8)), at row 2 (y=25 -> row 2).
        vs.mouse_position = Some(egui::pos2(4.0, 25.0));
        let layout = FoldLayout::new(&snap, &vs.folded_blocks);

        let rows = compute_command_block_hover_rows(
            &snap,
            &vs,
            &cfg,
            &layout,
            pane_rect,
            terminal_rect,
            inset,
            cell_h,
        );
        // Block spans command_start_row..=end_row = rows 1..=3.
        assert_eq!(rows, Some((1, 3)), "gutter hover must tint the block");
    }

    #[test]
    fn hovering_output_cell_does_not_tint() {
        let snap = snapshot_with_block(24);
        let (pane_rect, terminal_rect, inset, cell_h) = geometry();
        let cfg = CommandBlocksConfig::default();
        let mut vs = ViewState::new();
        // Pointer over a terminal cell well inside the block's rows (x=100,
        // which is >= terminal_rect.min.x=8), row 2.
        vs.mouse_position = Some(egui::pos2(100.0, 25.0));
        let layout = FoldLayout::new(&snap, &vs.folded_blocks);

        let rows = compute_command_block_hover_rows(
            &snap,
            &vs,
            &cfg,
            &layout,
            pane_rect,
            terminal_rect,
            inset,
            cell_h,
        );
        assert_eq!(rows, None, "hovering output cells must not tint a block");
    }

    #[test]
    fn gutter_off_disables_hover() {
        let snap = snapshot_with_block(24);
        let (pane_rect, terminal_rect, _inset, cell_h) = geometry();
        let cfg = CommandBlocksConfig {
            gutter: GutterPosition::Off,
            ..CommandBlocksConfig::default()
        };
        let mut vs = ViewState::new();
        vs.mouse_position = Some(egui::pos2(4.0, 25.0));
        let layout = FoldLayout::new(&snap, &vs.folded_blocks);

        // gutter_inset == 0 when the gutter is off.
        let rows = compute_command_block_hover_rows(
            &snap,
            &vs,
            &cfg,
            &layout,
            pane_rect,
            terminal_rect,
            0.0,
            cell_h,
        );
        assert_eq!(rows, None, "gutter = off disables the hover trigger");
    }

    #[test]
    fn no_pointer_no_tint() {
        let snap = snapshot_with_block(24);
        let (pane_rect, terminal_rect, inset, cell_h) = geometry();
        let cfg = CommandBlocksConfig::default();
        let vs = ViewState::new(); // mouse_position == None
        let layout = FoldLayout::new(&snap, &vs.folded_blocks);

        let rows = compute_command_block_hover_rows(
            &snap,
            &vs,
            &cfg,
            &layout,
            pane_rect,
            terminal_rect,
            inset,
            cell_h,
        );
        assert_eq!(rows, None);
    }
}

#[cfg(test)]
mod image_row_mapping_tests {
    //! Images are placed through the same snapshot-to-screen row mapping as
    //! text: a fold above an image and extra window rows both move the screen
    //! row the text of the image's origin row lands on, and the image follows.
    use super::*;
    use freminal_common::buffer_states::command_block::{CommandBlock, CommandBlockId};
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_terminal_emulator::{
        AnimationControl, ImageLayer, ImagePixelFormat, ImageSizeMode, ImageUsageHint,
        PlaceholderRun, PlacementInstance, PlacementSize, PlacementsGeneration, ResolvedPlacement,
        RowClip,
    };
    use std::collections::{HashMap, HashSet};
    use std::time::SystemTime;

    const CELL_W: u32 = 8;
    const CELL_H: u32 = 16;
    const EPS: f32 = 1e-4;

    /// A 6-row snapshot over a 20-row buffer at the live bottom with four
    /// extra window rows (the window is buffer rows 10..20), a finished block
    /// whose output is buffer rows 14..=16, and image 7 in the image map.
    fn snapshot_with_block() -> (TerminalSnapshot, CommandBlockId) {
        let mut snap = TerminalSnapshot::empty();
        snap.term_width = 80;
        snap.term_height = 6;
        snap.total_rows = 20;
        snap.window_extra_rows = 4;
        let id = CommandBlockId::next();
        let block = CommandBlock {
            id,
            key: MarkerKey::freminal("t"),
            prompt_start_row: RowNumber::new(13),
            command_start_row: Some(RowNumber::new(13)),
            output_start_row: Some(RowNumber::new(14)),
            end_row: Some(RowNumber::new(16)),
            exit_code: Some(0),
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH),
            verdict: freminal_common::buffer_states::command_block::FinishVerdict::FromExitCode,
        };
        snap.command_blocks = Arc::from(vec![block]);
        let image = InlineImage {
            id: 7,
            pixels: Arc::from(vec![0u8; 4]),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: CELL_W,
            height_px: CELL_H * 2,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        };
        snap.images = Some(Arc::new(HashMap::from([(7, Arc::new(image))])));
        (snap, id)
    }

    /// A one-column placement of image 7, `rows` rows tall, whose origin is
    /// buffer row `origin_row`.
    fn placement_at(origin_row: u64, rows: u32) -> ResolvedPlacement {
        ResolvedPlacement {
            instance: PlacementInstance::new(),
            image_id: 7,
            layer: ImageLayer::from_z(0),
            z_index: 0,
            origin_row: RowNumber::new(origin_row),
            origin_col: 0,
            size: PlacementSize {
                cols: 1,
                rows,
                mode: ImageSizeMode::ExplicitCells,
            },
            source_crop: None,
            subcell_offset: None,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        }
    }

    /// The vertices the pane builds for `snap` under `layout`.
    fn pane_verts(snap: &TerminalSnapshot, layout: &FoldLayout) -> Vec<f32> {
        let mut verts = Vec::new();
        let mut draw_order = Vec::new();
        build_pane_image_verts(snap, layout, (CELL_W, CELL_H), &mut verts, &mut draw_order);
        verts
    }

    /// `[y0, y1]` of the first quad of `verts` (vertex 0's `y`, vertex 4's `y`).
    fn first_quad_y(verts: &[f32]) -> [f32; 2] {
        [verts[1], verts[17]]
    }

    fn assert_near(got: [f32; 2], want: [f32; 2]) {
        for (g, w) in got.iter().zip(want.iter()) {
            assert!((g - w).abs() < EPS, "got {got:?}, want {want:?}");
        }
    }

    /// The screen row the text of snapshot row `snap_row` is drawn on, by the
    /// mapping the shaped lines, search highlights and selection use.
    fn text_screen_row(layout: &FoldLayout, snap_row: usize) -> usize {
        layout
            .rendered_to_screen(layout.row_map.snapshot_to_rendered(snap_row).unwrap())
            .unwrap()
    }

    #[test]
    fn an_image_below_a_fold_with_extra_rows_is_on_the_screen_row_of_its_origin_text() {
        let (mut snap, block) = snapshot_with_block();
        // Buffer row 18 is snapshot row 8 (the window starts at row 10).
        snap.image_placements = Some(Arc::from(vec![placement_at(18, 1)]));
        let folded = HashSet::from([block]);
        let layout = FoldLayout::new(&snap, &folded);
        assert_eq!(layout.flat_window_start, 10);
        assert_eq!(
            layout.row_map.ranges().len(),
            1,
            "setup: the block is folded"
        );

        let row = text_screen_row(&layout, 8);
        assert_eq!(row, 4, "setup: fold and extra rows move the text to row 4");
        let top = f32::approx_from(row).unwrap() * f32::approx_from(CELL_H).unwrap();
        // The raw snapshot index (8) would put the image at y = 128.
        assert_near(first_quad_y(&pane_verts(&snap, &layout)), [top, top + 16.0]);
    }

    #[test]
    fn an_image_scrolled_partly_above_the_screen_by_extra_rows_is_clipped_to_the_screen() {
        let (mut snap, block) = snapshot_with_block();
        // Buffer rows 11 and 12 are snapshot rows 1 and 2: screen rows -1 and 0.
        snap.image_placements = Some(Arc::from(vec![placement_at(11, 2)]));
        let folded = HashSet::from([block]);
        let layout = FoldLayout::new(&snap, &folded);
        assert_eq!(layout.snapshot_to_screen(1), Some(-1), "setup");

        let verts = pane_verts(&snap, &layout);
        assert_near(first_quad_y(&verts), [0.0, 16.0]);
        // The second of its two rows: the lower half of the texture.
        assert!((verts[3] - 0.5).abs() < EPS && (verts[19] - 1.0).abs() < EPS);
    }

    #[test]
    fn an_image_without_folds_or_extra_rows_is_at_its_snapshot_row() {
        let (mut snap, _) = snapshot_with_block();
        snap.window_extra_rows = 0;
        // The window is buffer rows 14..20; row 15 is snapshot and screen row 1.
        snap.image_placements = Some(Arc::from(vec![placement_at(15, 1)]));
        let layout = FoldLayout::new(&snap, &HashSet::new());
        assert_near(first_quad_y(&pane_verts(&snap, &layout)), [16.0, 32.0]);
    }

    #[test]
    fn a_placeholder_run_follows_the_same_row_mapping() {
        let (mut snap, block) = snapshot_with_block();
        snap.image_placeholder_runs = Some(Arc::from(vec![PlaceholderRun {
            image_id: 7,
            virtual_instance: PlacementInstance::new(),
            origin_row: RowNumber::new(18),
            origin_col: 0,
            len: 1,
            tile_row: 0,
            tile_col: 0,
            virtual_size: (1, 2),
        }]));
        let folded = HashSet::from([block]);
        let layout = FoldLayout::new(&snap, &folded);
        // The first tile row of a 1x2 virtual placement of a 1x2 image: the top
        // half of the texture, on the screen row of the run's text (row 4).
        let verts = pane_verts(&snap, &layout);
        assert_near(first_quad_y(&verts), [64.0, 80.0]);
        assert!((verts[3]).abs() < EPS && (verts[19] - 0.5).abs() < EPS);
    }

    #[test]
    fn a_row_hidden_by_a_fold_has_no_screen_row() {
        let (snap, block) = snapshot_with_block();
        let folded = HashSet::from([block]);
        let layout = FoldLayout::new(&snap, &folded);
        // The fold covers snapshot rows 4..=6 and shows one placeholder row at
        // rendered row 4 (screen row 2 after two rows scroll off the top).
        assert_eq!(layout.snapshot_to_screen(5), None);
        assert_eq!(layout.snapshot_to_screen(3), Some(1));
        assert_eq!(layout.snapshot_to_screen(7), Some(3));
        assert_eq!(layout.snapshot_to_screen(-2), Some(-4));
    }
}

/// Whether a pane was drawn in the frame before this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaneAbsence {
    Continuous,
    /// It was on another tab, or behind a zoomed pane.
    Returned,
}

/// The reasons pane input can be suppressed on a given frame.
///
/// Several can hold simultaneously (a modal open *and* a scrollbar drag in
/// flight), and no combination is illegal, so this is the documented case
/// where a set of independent bool signals is the correct representation
/// rather than a single enum (`freminal-state-representation`).
///
/// Grouping them gives the suppression rule one place to live. It was
/// previously spelled out twice -- once to decide whether to suppress, once
/// to decide what may still get through -- which meant the two lists had to
/// be kept in sync by hand.
// Each field is a separate, independently-observed condition, and every
// combination of them is legal and meaningful -- which is exactly the case
// `freminal-state-representation` names as the correct use of bools rather
// than an enum. Collapsing them into a state machine would assert an ordering
// and mutual exclusion that does not exist (a modal can be open while a
// scrollbar drag is in flight). `SearchState` carries the same allow for the
// same reason.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy)]
pub(super) struct InputSuppressors {
    /// A modal/menu overlay or pane-border drag, including the deliberate
    /// one-frame release tail that stops a dismiss-click leaking through.
    pub(super) modal_or_drag: bool,
    /// The right-click context menu is open.
    pub(super) context_menu: bool,
    /// The find-in-scrollback overlay is open.
    pub(super) search_overlay: bool,
    /// The command-history palette is open.
    pub(super) command_history: bool,
    /// Hints mode is open.
    pub(super) hints: OverlayState,
    /// A scrollbar drag is in progress.
    pub(super) scrollbar_drag: bool,
}

impl InputSuppressors {
    /// Whether anything at all is suppressing pane input this frame.
    pub(super) const fn any(self) -> bool {
        self.modal_or_drag
            || self.context_menu
            || self.search_overlay
            || self.command_history
            || matches!(self.hints, OverlayState::Open)
            || self.scrollbar_drag
    }

    /// Whether mouse-wheel events should still reach the pane despite
    /// suppression.
    ///
    /// True only when the search overlay is the *sole* reason input is
    /// suppressed, and only for the active pane. Search finds matches in this
    /// pane's scrollback, so swallowing the wheel leaves those matches
    /// unreachable -- the user cannot look at what they just found. Every
    /// other suppressor keeps the wheel blocked: a context menu or palette has
    /// its own scrollable content, a scrollbar drag is already driving the
    /// offset, and a modal's dismiss-click tail must not move the view.
    ///
    /// Note this governs *whether* wheel events are read at all; what they are
    /// then allowed to do is further restricted in
    /// [`super::input::scroll_overlay_passthrough`] (primary screen only, no
    /// PTY writes, no mouse-tracking reports).
    pub(super) const fn scroll_passes_through(self, pane_focus: PaneFocus) -> bool {
        self.search_overlay
            && matches!(pane_focus, PaneFocus::Active)
            && !self.modal_or_drag
            && !self.context_menu
            && !self.command_history
            && matches!(self.hints, OverlayState::Closed)
            && !self.scrollbar_drag
    }
}

#[cfg(test)]
mod url_hover_pane_bounds_tests {
    //! A URL on a pane's top row must not stay "hovered" once
    //! the pointer moves into a sibling pane stacked above it. Every pane
    //! runs against the same window-wide `PointerMoved` queue, so
    //! `view_state.mouse_position` alone cannot be trusted to mean "over
    //! this pane" -- containment must be checked explicitly.
    use super::*;

    /// 10px logical cells, pane/terminal rect both `(0,0)-(100,100)` (no
    /// gutter inset, unlike the command-block tests above).
    fn terminal_rect() -> Rect {
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0))
    }

    #[test]
    fn pointer_inside_rect_resolves_to_a_cell() {
        let rect = terminal_rect();
        // (25, 35) -> column 2, row 3 at 10px cells.
        let pos = egui::pos2(25.0, 35.0);
        assert_eq!(
            cell_under_pointer_for_url_hover(Some(pos), rect, (10.0, 10.0)),
            Some((2, 3))
        );
    }

    #[test]
    fn pointer_above_the_pane_is_rejected_not_clamped_to_row_zero() {
        let rect = terminal_rect();
        // A position belonging to a sibling pane stacked above this one:
        // above `rect.min.y`. This used to clamp to row 0
        // instead of being rejected outright.
        let pos = egui::pos2(25.0, -40.0);
        assert_eq!(
            cell_under_pointer_for_url_hover(Some(pos), rect, (10.0, 10.0)),
            None
        );
    }

    #[test]
    fn pointer_left_of_the_pane_is_rejected_not_clamped_to_column_zero() {
        let rect = terminal_rect();
        let pos = egui::pos2(-40.0, 25.0);
        assert_eq!(
            cell_under_pointer_for_url_hover(Some(pos), rect, (10.0, 10.0)),
            None
        );
    }

    #[test]
    fn pointer_below_or_right_of_the_pane_is_rejected() {
        let rect = terminal_rect();
        assert_eq!(
            cell_under_pointer_for_url_hover(Some(egui::pos2(25.0, 500.0)), rect, (10.0, 10.0)),
            None
        );
        assert_eq!(
            cell_under_pointer_for_url_hover(Some(egui::pos2(500.0, 25.0)), rect, (10.0, 10.0)),
            None
        );
    }

    #[test]
    fn no_mouse_position_is_rejected() {
        let rect = terminal_rect();
        assert_eq!(
            cell_under_pointer_for_url_hover(None, rect, (10.0, 10.0)),
            None
        );
    }
}

#[cfg(test)]
mod pointer_target_tests {
    use super::{
        CursorIcon, PointerHover, PointerShape, PointerTarget, cursor_icon_for,
        pointer_shape_to_cursor_icon,
    };

    /// Nothing hovered.
    const NONE: PointerHover = PointerHover {
        command_block_gutter: false,
        fold_placeholder: false,
        url: false,
    };

    #[test]
    fn nothing_hovered_defers_to_the_application_shape() {
        assert_eq!(NONE.resolve(), PointerTarget::TerminalContent);
        assert_eq!(
            cursor_icon_for(NONE.resolve(), PointerShape::Crosshair),
            CursorIcon::Crosshair,
            "ordinary terminal content must honour the OSC 22 shape"
        );
    }

    /// The regression: hovering the gutter must actually produce a pointing
    /// hand, even though the application has set its own OSC 22 shape. This
    /// previously lost to the URL/OSC-22 write that ran later in `show`.
    #[test]
    fn gutter_hover_beats_the_application_shape() {
        let hover = PointerHover {
            command_block_gutter: true,
            ..NONE
        };
        assert_eq!(hover.resolve(), PointerTarget::CommandBlockGutter);
        assert_eq!(
            cursor_icon_for(hover.resolve(), PointerShape::Text),
            CursorIcon::PointingHand
        );
    }

    /// Precedence is total and deterministic, not last-writer-wins.
    #[test]
    fn precedence_is_gutter_then_placeholder_then_url() {
        let all = PointerHover {
            command_block_gutter: true,
            fold_placeholder: true,
            url: true,
        };
        assert_eq!(all.resolve(), PointerTarget::CommandBlockGutter);

        let no_gutter = PointerHover {
            command_block_gutter: false,
            ..all
        };
        assert_eq!(no_gutter.resolve(), PointerTarget::FoldPlaceholder);

        let url_only = PointerHover { url: true, ..NONE };
        assert_eq!(url_only.resolve(), PointerTarget::Url);
    }

    /// Every chrome affordance uses the same icon, so which one wins is not
    /// visually observable -- but the rule must still be defined.
    #[test]
    fn all_chrome_targets_use_the_pointing_hand() {
        for target in [
            PointerTarget::CommandBlockGutter,
            PointerTarget::FoldPlaceholder,
            PointerTarget::Url,
        ] {
            assert_eq!(
                cursor_icon_for(target, PointerShape::Wait),
                CursorIcon::PointingHand,
                "{target:?} must not defer to the application shape"
            );
        }
    }

    /// Terminal content maps straight through the OSC 22 table.
    #[test]
    fn terminal_content_matches_the_osc22_table() {
        for shape in [
            PointerShape::Default,
            PointerShape::Text,
            PointerShape::Wait,
            PointerShape::Grab,
            PointerShape::NotAllowed,
        ] {
            assert_eq!(
                cursor_icon_for(PointerTarget::TerminalContent, shape),
                pointer_shape_to_cursor_icon(shape)
            );
        }
    }

    #[test]
    fn pointer_shape_to_cursor_icon_maps_each_shape_explicitly() {
        for (shape, icon) in [
            (PointerShape::Default, CursorIcon::Default),
            (PointerShape::Pointer, CursorIcon::PointingHand),
            (PointerShape::Text, CursorIcon::Text),
            (PointerShape::Help, CursorIcon::Help),
            (PointerShape::Wait, CursorIcon::Wait),
            (PointerShape::Grab, CursorIcon::Grab),
            (PointerShape::ResizeHorizontal, CursorIcon::ResizeHorizontal),
            (PointerShape::ResizeVertical, CursorIcon::ResizeVertical),
            (PointerShape::NotAllowed, CursorIcon::NotAllowed),
            (PointerShape::ZoomIn, CursorIcon::ZoomIn),
            (PointerShape::ZoomOut, CursorIcon::ZoomOut),
        ] {
            assert_eq!(pointer_shape_to_cursor_icon(shape), icon, "shape {shape:?}");
        }
    }
}

#[cfg(test)]
mod input_suppressors_tests {
    use super::{InputSuppressors, PaneFocus};

    /// Nothing suppressing.
    const CLEAR: InputSuppressors = InputSuppressors {
        modal_or_drag: false,
        context_menu: false,
        search_overlay: false,
        command_history: false,
        hints: crate::gui::window_overlay::OverlayState::Closed,
        scrollbar_drag: false,
    };

    #[test]
    fn hints_mode_suppresses_and_stops_the_wheel_under_a_search_bar() {
        let hints = InputSuppressors {
            hints: crate::gui::window_overlay::OverlayState::Open,
            ..CLEAR
        };
        assert!(hints.any());
        let under_search = InputSuppressors {
            search_overlay: true,
            ..hints
        };
        assert!(!under_search.scroll_passes_through(PaneFocus::Active));
    }

    #[test]
    fn any_is_false_only_when_every_suppressor_is_clear() {
        assert!(!CLEAR.any());
        assert!(
            InputSuppressors {
                modal_or_drag: true,
                ..CLEAR
            }
            .any()
        );
        assert!(
            InputSuppressors {
                context_menu: true,
                ..CLEAR
            }
            .any()
        );
        assert!(
            InputSuppressors {
                search_overlay: true,
                ..CLEAR
            }
            .any()
        );
        assert!(
            InputSuppressors {
                command_history: true,
                ..CLEAR
            }
            .any()
        );
        assert!(
            InputSuppressors {
                scrollbar_drag: true,
                ..CLEAR
            }
            .any()
        );
    }

    /// The reported case: with only the search overlay open, the wheel must
    /// still reach the active pane so the user can look at the matches.
    #[test]
    fn scroll_passes_through_for_search_overlay_on_the_active_pane() {
        let s = InputSuppressors {
            search_overlay: true,
            ..CLEAR
        };
        assert!(s.any(), "search must still suppress everything else");
        assert!(s.scroll_passes_through(PaneFocus::Active));
    }

    /// Scroll targets the active pane only, matching `write_input_to_terminal`.
    #[test]
    fn scroll_does_not_pass_through_on_an_inactive_pane() {
        let s = InputSuppressors {
            search_overlay: true,
            ..CLEAR
        };
        assert!(!s.scroll_passes_through(PaneFocus::Inactive));
    }

    /// Any other suppressor present alongside search keeps the wheel blocked.
    #[test]
    fn any_other_suppressor_blocks_scroll_even_with_search_open() {
        for s in [
            InputSuppressors {
                search_overlay: true,
                modal_or_drag: true,
                ..CLEAR
            },
            InputSuppressors {
                search_overlay: true,
                context_menu: true,
                ..CLEAR
            },
            InputSuppressors {
                search_overlay: true,
                command_history: true,
                ..CLEAR
            },
            InputSuppressors {
                search_overlay: true,
                scrollbar_drag: true,
                ..CLEAR
            },
        ] {
            assert!(
                !s.scroll_passes_through(PaneFocus::Active),
                "search must not re-enable scroll while {s:?} also suppresses"
            );
        }
    }

    /// Overlays other than search keep the old behaviour: fully blocked.
    #[test]
    fn non_search_suppressors_never_pass_scroll_through() {
        for s in [
            InputSuppressors {
                modal_or_drag: true,
                ..CLEAR
            },
            InputSuppressors {
                context_menu: true,
                ..CLEAR
            },
            InputSuppressors {
                command_history: true,
                ..CLEAR
            },
            InputSuppressors {
                scrollbar_drag: true,
                ..CLEAR
            },
        ] {
            assert!(!s.scroll_passes_through(PaneFocus::Active));
        }
    }
}

#[cfg(test)]
mod overlay_suppress_input_tests {
    use super::{InputSuppression, PaneRenderCache};
    use crate::gui::view_state::ViewState;

    const LIVE: InputSuppression = InputSuppression::Suppressed;
    const IDLE: InputSuppression = InputSuppression::Accepting;

    /// A frame's suppression as `show` decides it (`live` is whether an
    /// overlay is open or a border drag is active), for a pane with no
    /// overlay of its own.
    fn frame(cache: &mut PaneRenderCache, live: InputSuppression) -> InputSuppression {
        cache.advance_input_suppression(live);
        cache.raw_key_suppression(&ViewState::new())
    }

    #[test]
    fn raw_keys_are_held_back_in_the_frame_after_a_menu_closes_and_flow_after() {
        let mut cache = PaneRenderCache::new();
        assert_eq!(frame(&mut cache, IDLE), InputSuppression::Accepting);
        assert_eq!(frame(&mut cache, LIVE), InputSuppression::Suppressed);
        // The menu is already gone, but the dismissing click is still
        // settling.
        assert_eq!(frame(&mut cache, IDLE), InputSuppression::Suppressed);
        assert_eq!(frame(&mut cache, IDLE), InputSuppression::Accepting);
    }

    #[test]
    fn raw_keys_are_held_back_on_the_frame_a_border_drag_ends() {
        let mut cache = PaneRenderCache::new();
        assert_eq!(frame(&mut cache, LIVE), InputSuppression::Suppressed);
        assert_eq!(frame(&mut cache, LIVE), InputSuppression::Suppressed);
        assert_eq!(frame(&mut cache, IDLE), InputSuppression::Suppressed);
        assert_eq!(frame(&mut cache, IDLE), InputSuppression::Accepting);
    }

    #[test]
    fn a_pane_overlay_holds_raw_keys_back_whatever_the_frame_decided() {
        let mut cache = PaneRenderCache::new();
        cache.advance_input_suppression(IDLE);
        let mut view_state = ViewState::new();
        view_state.search_state.is_open = true;
        assert_eq!(
            cache.raw_key_suppression(&view_state),
            InputSuppression::Suppressed
        );
    }

    /// A fresh cache does not suppress input.
    #[test]
    fn initial_state_does_not_suppress() {
        let mut cache = PaneRenderCache::new();
        assert_eq!(frame(&mut cache, IDLE), InputSuppression::Accepting);
    }

    #[test]
    fn a_hold_for_one_frame_leaves_no_tail() {
        let mut cache = PaneRenderCache::new();
        assert_eq!(frame(&mut cache, LIVE), InputSuppression::Suppressed);
        assert_eq!(
            cache.hold_input_for_this_frame(),
            InputSuppression::Suppressed
        );
        assert_eq!(
            cache.raw_key_suppression(&ViewState::new()),
            InputSuppression::Suppressed
        );
        assert_eq!(frame(&mut cache, IDLE), InputSuppression::Accepting);
    }

    #[test]
    fn typing_is_held_for_the_frame_after_a_border_drag_ends() {
        let mut harness = crate::gui::test_support::ShowHarness::new();
        let snap = harness.feed(b"");
        harness.show_frame(&snap, Vec::new());

        harness.border_drag = LIVE;
        harness.show_frame(&snap, Vec::new());
        harness.border_drag = IDLE;
        harness.show_frame(&snap, vec![egui::Event::Text("a".to_owned())]);
        harness.show_frame(&snap, vec![egui::Event::Text("b".to_owned())]);

        let typed: Vec<u8> = harness
            .input_rx
            .try_iter()
            .filter_map(|event| match event {
                freminal_terminal_emulator::io::InputEvent::Key(bytes) => Some(bytes),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(typed, b"b");
    }

    /// A live suppression cause alone (no tail from an earlier frame) is
    /// enough to hold input back.
    #[test]
    fn a_live_cause_alone_suppresses_input() {
        let mut cache = PaneRenderCache::new();
        assert_eq!(
            cache.advance_input_suppression(LIVE),
            InputSuppression::Suppressed
        );
    }

    /// Root cause: a pane-border drag sensor sits geometrically
    /// inside the adjacent pane's `terminal_rect`, so the same press+drag
    /// also starts/extends a phantom text selection in that pane.
    ///
    /// This locks in that the border-drag suppression branch fully CLEARS
    /// the phantom selection (`SelectionState::clear`) rather than
    /// finalizing-and-keeping it (`SelectionState::finalize_interrupted_drag`,
    /// used for every OTHER suppression cause). Finalizing would keep a
    /// real anchor != end range as a "completed" selection — which is
    /// exactly the bug: the phantom selection painted during a divider
    /// drag would survive the drag ending instead of disappearing.
    #[test]
    fn border_drag_clears_phantom_selection() {
        use crate::gui::view_state::{LogicalCell, SelectionState};
        use freminal_common::buffer_states::row_number::RowNumber;

        // Build a phantom in-progress selection exactly as described in
        // the root-cause diagnostic: one endpoint pinned at the mouse-down
        // anchor, the other tracking the drag, `is_selecting = true`.
        let make_phantom = || SelectionState {
            anchor: Some(LogicalCell {
                col: 2,
                row: RowNumber::new(3),
            }),
            end: Some(LogicalCell {
                col: 9,
                row: RowNumber::new(3),
            }),
            is_selecting: true,
            ..SelectionState::default()
        };

        // Contrast case: on every OTHER suppression cause, the existing
        // `finalize_interrupted_drag()` KEEPS a real range as a completed
        // selection (only `is_selecting` is cleared).
        let mut finalized = make_phantom();
        finalized.finalize_interrupted_drag();
        assert!(
            finalized.has_selection(),
            "finalize_interrupted_drag must KEEP a real anchor != end range"
        );
        assert!(!finalized.is_selecting, "drag flag must be cleared");
        assert_eq!(
            finalized.anchor,
            Some(LogicalCell {
                col: 2,
                row: RowNumber::new(3)
            })
        );
        assert_eq!(
            finalized.end,
            Some(LogicalCell {
                col: 9,
                row: RowNumber::new(3)
            })
        );

        // Fix under test: when the suppression cause is a border drag, the
        // widget must call `clear()` instead, fully discarding the phantom
        // rather than keeping it as a "completed" selection.
        let mut cleared = make_phantom();
        cleared.clear();
        assert!(
            !cleared.has_selection(),
            "border-drag suppression must fully clear the phantom selection"
        );
        assert!(!cleared.is_selecting);
        assert_eq!(cleared.anchor, None);
        assert_eq!(cleared.end, None);
    }
}

#[cfg(test)]
mod shell_escape_tests {
    use std::path::Path;

    use super::{dropped_files_payload, shell_escape_path};

    #[test]
    fn simple_path() {
        let result = shell_escape_path(Path::new("/home/user/file.txt"));
        assert_eq!(result, "'/home/user/file.txt'");
    }

    #[test]
    fn path_with_spaces() {
        let result = shell_escape_path(Path::new("/home/user/my file.txt"));
        assert_eq!(result, "'/home/user/my file.txt'");
    }

    #[test]
    fn path_with_single_quote() {
        let result = shell_escape_path(Path::new("/home/user/it's a file"));
        assert_eq!(result, "'/home/user/it'\\''s a file'");
    }

    #[test]
    fn path_with_multiple_single_quotes() {
        let result = shell_escape_path(Path::new("a'b'c"));
        assert_eq!(result, "'a'\\''b'\\''c'");
    }

    #[test]
    fn path_with_special_chars() {
        let result = shell_escape_path(Path::new("/home/user/$var & (parens)"));
        assert_eq!(result, "'/home/user/$var & (parens)'");
    }

    #[test]
    fn empty_path() {
        let result = shell_escape_path(Path::new(""));
        assert_eq!(result, "''");
    }

    // ── `dropped_files_payload` ──────────────────────────────────────

    fn payload_of(paths: &[&str]) -> String {
        dropped_files_payload(paths.iter().map(Path::new))
    }

    #[test]
    fn payload_for_no_files_is_empty() {
        assert_eq!(payload_of(&[]), "");
    }

    /// The trailing space is deliberate: it leaves the shell's argument
    /// finished so the user can keep typing after the drop.
    #[test]
    fn payload_for_one_file_is_escaped_with_a_trailing_space() {
        assert_eq!(payload_of(&["/tmp/a.txt"]), "'/tmp/a.txt' ");
    }

    #[test]
    fn payload_separates_multiple_files_with_single_spaces() {
        assert_eq!(
            payload_of(&["/tmp/a.txt", "/tmp/b c.txt"]),
            "'/tmp/a.txt' '/tmp/b c.txt' "
        );
    }

    #[test]
    fn payload_escapes_each_path_independently() {
        assert_eq!(
            payload_of(&["it's", "$plain"]),
            "'it'\\''s' '$plain' ",
            "quote escaping must apply per path, not to the joined string"
        );
    }

    /// egui 0.36 replaced the `Option<PathBuf>` this code used to gate on with
    /// a plain `&Path`. An empty path must be skipped, not escaped to `''`,
    /// which would inject an empty argument into the user's command line.
    #[test]
    fn payload_skips_empty_paths() {
        assert_eq!(payload_of(&[""]), "", "a lone empty path sends nothing");
        assert_eq!(payload_of(&["", ""]), "");
    }

    /// Regression guard for the separator placement: the space is emitted
    /// based on what has already been written, so a skipped *first* entry
    /// must not leave a leading space.
    #[test]
    fn payload_does_not_emit_a_leading_space_when_the_first_path_is_skipped() {
        assert_eq!(payload_of(&["", "/tmp/a.txt"]), "'/tmp/a.txt' ");
    }

    #[test]
    fn payload_skips_an_empty_path_between_two_real_ones() {
        assert_eq!(
            payload_of(&["/tmp/a.txt", "", "/tmp/b.txt"]),
            "'/tmp/a.txt' '/tmp/b.txt' "
        );
    }
}

#[cfg(test)]
mod placeholder_tests {
    use super::{format_placeholder_text, hit_test_placeholder};
    use egui::{Pos2, Rect, pos2, vec2};
    use freminal_common::buffer_states::command_block::CommandBlockId;

    #[test]
    fn format_singular() {
        assert_eq!(
            format_placeholder_text(1, 80),
            "▶ 1 line hidden — click to unfold"
        );
    }

    #[test]
    fn format_plural() {
        assert_eq!(
            format_placeholder_text(7, 80),
            "▶ 7 lines hidden — click to unfold"
        );
    }

    #[test]
    fn format_zero_is_plural() {
        assert_eq!(
            format_placeholder_text(0, 80),
            "▶ 0 lines hidden — click to unfold"
        );
    }

    #[test]
    fn format_truncates_when_narrow() {
        let result = format_placeholder_text(123, 10);
        // 10 chars total, last is the ellipsis
        assert_eq!(result.chars().count(), 10);
        assert!(result.ends_with('…'));
    }

    #[test]
    fn format_falls_back_when_very_narrow() {
        assert_eq!(format_placeholder_text(5, 1), "▶");
    }

    #[test]
    fn format_empty_when_zero_width() {
        assert_eq!(format_placeholder_text(5, 0), "");
    }

    #[test]
    fn hit_test_inside() {
        let id = CommandBlockId(42);
        let rects = vec![(Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 20.0)), id)];
        assert_eq!(hit_test_placeholder(&rects, pos2(50.0, 10.0)), Some(id));
    }

    #[test]
    fn hit_test_outside() {
        let id = CommandBlockId(42);
        let rects = vec![(Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 20.0)), id)];
        assert_eq!(hit_test_placeholder(&rects, pos2(200.0, 200.0)), None);
    }

    #[test]
    fn hit_test_empty_list() {
        assert_eq!(hit_test_placeholder(&[], Pos2::new(10.0, 10.0)), None);
    }

    #[test]
    fn hit_test_multiple_rects_returns_first_containing() {
        let id_a = CommandBlockId(1);
        let id_b = CommandBlockId(2);
        let rects = vec![
            (Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 20.0)), id_a),
            (
                Rect::from_min_size(pos2(0.0, 40.0), vec2(100.0, 20.0)),
                id_b,
            ),
        ];
        assert_eq!(hit_test_placeholder(&rects, pos2(50.0, 50.0)), Some(id_b));
        assert_eq!(hit_test_placeholder(&rects, pos2(50.0, 10.0)), Some(id_a));
    }
}

#[cfg(test)]
mod pane_render_cache_repaint_delay_tests {
    //! [`PaneRenderCache::request_repaint_after`] /
    //! [`PaneRenderCache::take_pending_repaint_delay`] — the per-pane
    //! aggregation seam every in-frame repaint requester now folds through,
    //! instead of calling `ui.ctx().request_repaint_after()` directly.

    use super::PaneRenderCache;
    use std::time::Duration;

    #[test]
    fn no_request_drains_to_none() {
        let mut cache = PaneRenderCache::new();
        assert_eq!(cache.take_pending_repaint_delay(), None);
    }

    #[test]
    fn single_request_is_returned_unchanged() {
        let mut cache = PaneRenderCache::new();
        cache.request_repaint_after(Duration::from_millis(16));
        assert_eq!(
            cache.take_pending_repaint_delay(),
            Some(Duration::from_millis(16))
        );
    }

    #[test]
    fn repeated_requests_fold_to_the_minimum_regardless_of_order() {
        let mut cache = PaneRenderCache::new();
        cache.request_repaint_after(Duration::from_millis(250));
        cache.request_repaint_after(Duration::from_millis(16));
        cache.request_repaint_after(Duration::from_millis(100));
        assert_eq!(
            cache.take_pending_repaint_delay(),
            Some(Duration::from_millis(16))
        );

        // Order must not matter — smallest-wins either way.
        let mut cache = PaneRenderCache::new();
        cache.request_repaint_after(Duration::from_millis(16));
        cache.request_repaint_after(Duration::from_millis(250));
        assert_eq!(
            cache.take_pending_repaint_delay(),
            Some(Duration::from_millis(16))
        );
    }

    #[test]
    fn take_drains_the_cache_so_a_stale_delay_never_survives_into_the_next_frame() {
        let mut cache = PaneRenderCache::new();
        cache.request_repaint_after(Duration::from_millis(16));
        assert_eq!(
            cache.take_pending_repaint_delay(),
            Some(Duration::from_millis(16))
        );
        // Second drain (as if a new frame started with no new requests):
        // must be `None`, not the previous frame's value.
        assert_eq!(cache.take_pending_repaint_delay(), None);
    }
}

#[cfg(test)]
mod terminal_rect_origin_tests {
    //! Proves
    //! `PublishedFrameState::pane_terminal_origin` — which now derives its
    //! answer from `PanePointerReportInputs.terminal_rect.min` rather than
    //! a second, parallel `pane_terminal_origins` map (removed as a
    //! redundant, driftable copy once `PanePointerReportInputs` already
    //! carried the identical `terminal_rect`) — agrees with what
    //! `FreminalTerminalWidget::show` itself computes for `terminal_rect`,
    //! for the *same* frame's geometry.
    //!
    //! `show()` cannot be driven directly in a unit test — it needs a live
    //! `Ui`, a GL-context-backed `RenderState`, and PTY channels. So this
    //! pins the invariant one level down, at `terminal_rect_origin`: the
    //! pure helper `show()` calls to build `terminal_rect.min` (see the
    //! call site a few hundred lines above `impl FreminalTerminalWidget`).
    //! The test below reconstructs `terminal_rect` the *exact* way `show()`
    //! does — `egui::Rect::from_min_max(point_to_egui(terminal_rect_origin(..)), pane_rect.max)`
    //! — publishes it as `PanePointerReportInputs` the same way `app_impl`
    //! lifts `cache.pointer_report_inputs`, and asserts
    //! `pane_terminal_origin` returns exactly that rect's `.min` corner. A
    //! test that instead re-derived the origin independently (e.g. straight
    //! from `pane_rect.min.x + gutter_inset` inline, without going through
    //! `terminal_rect_origin`) would pass even if `show()`'s real
    //! `terminal_rect` construction silently drifted from this helper — see
    //! the prohibition on that in the helper's own doc comment.

    use super::terminal_rect_origin;
    use crate::gui::geometry_interop::{point_from_egui, point_to_egui};
    use crate::gui::panes::PaneIdGenerator;
    use crate::gui::published_frame_state::{PanePointerReportInputs, PublishedFrameState};

    /// Fixed geometry mirroring the crate doc's example: a pane whose
    /// top-left is not at the window origin (200, 50), an 808x500 available
    /// area, and a non-zero command-block gutter inset (18 logical points —
    /// larger than a single gutter test's 8px, to make a copy-paste-only
    /// "origin == `pane_rect.min`" bug visible).
    fn fixture() -> (egui::Rect, f32) {
        let pane_rect =
            egui::Rect::from_min_max(egui::pos2(200.0, 50.0), egui::pos2(1008.0, 550.0));
        let gutter_inset = 18.0_f32;
        (pane_rect, gutter_inset)
    }

    /// The `PanePointerReportInputs` `show()` would publish for a given
    /// `terminal_rect` — only `terminal_rect` matters for this test; the
    /// rest are placeholders matching `PanePointerReportInputs::default`'s
    /// "no suppressors, unity scale" shape.
    fn report_inputs_for(terminal_rect: egui::Rect) -> PanePointerReportInputs {
        PanePointerReportInputs {
            terminal_rect,
            ..PanePointerReportInputs::default()
        }
    }

    /// The published origin must equal `terminal_rect.min` as `show()`
    /// constructs it — reconstructed here verbatim from the same helper.
    #[test]
    fn published_origin_matches_terminal_rect_min_as_show_constructs_it() {
        let (pane_rect, gutter_inset) = fixture();

        // Exactly what `show()` does: compute the origin via the shared
        // helper, then build `terminal_rect` from it.
        let terminal_origin = terminal_rect_origin(pane_rect, gutter_inset);
        let terminal_rect = egui::Rect::from_min_max(point_to_egui(terminal_origin), pane_rect.max);

        // Exactly what `app_impl` does right after `show()` returns: lift
        // the pane's `PanePointerReportInputs` (carrying that same
        // `terminal_rect`) into `PublishedFrameState`.
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_id = id_gen.next_id();
        let mut published = PublishedFrameState::new();
        published.publish_pane_pointer_report_inputs(pane_id, report_inputs_for(terminal_rect));

        assert_eq!(
            published.pane_terminal_origin(pane_id),
            Some(point_from_egui(terminal_rect.min)),
            "the origin pane_terminal_origin returns must equal the min corner of the \
             exact terminal_rect show() builds this frame"
        );
        // Sanity: the gutter inset must actually have moved the origin off
        // the pane's left edge, so this test could not pass by accident if
        // the inset were silently dropped.
        assert!((terminal_rect.min.x - pane_rect.min.x - gutter_inset).abs() < f32::EPSILON);
        assert!((terminal_rect.min.y - pane_rect.min.y).abs() < f32::EPSILON);
    }

    /// A zero gutter inset (no command-block gutter, or an alt-screen
    /// frame) leaves the origin at the pane's own top-left corner.
    #[test]
    fn zero_gutter_inset_origin_is_pane_top_left() {
        let (pane_rect, _) = fixture();
        let origin = terminal_rect_origin(pane_rect, 0.0);
        assert_eq!(point_to_egui(origin), pane_rect.min);
    }
}

#[cfg(test)]
mod pane_cursor_focus_geometry_tests {
    //! What each pane's cursor looks like once focus is wired in.
    //!
    //! `FreminalTerminalWidget::show` needs a live egui `Ui` and a GL context,
    //! so it cannot be driven from a unit test. These tests instead drive the
    //! narrowest seam that still runs the real code on both sides of the wiring
    //! `show()` performs: [`frame_cursor_state`] (the very function `show()`
    //! calls to derive focus and appearance) produces the appearance that
    //! becomes the [`CursorDrawParams`] [`build_cursor_verts_only`] -- the
    //! builder the cursor-only path uses, and which emits identical geometry to
    //! the full-rebuild path for identical params -- turns into quads. The
    //! focus pinning of the blink phase is the one piece of `show()` that is
    //! not reachable from here.

    use crate::gui::colors::cursor_f;
    use crate::gui::frame_drain::WindowFocus;
    use crate::gui::renderer::{
        CURSOR_QUAD_FLOATS, CursorBlinkPhase, CursorDrawParams, build_cursor_verts_only,
    };
    use crate::gui::terminal::cursor_appearance::{CursorFocus, CursorVisibility, EchoState};
    use crate::gui::terminal::input::PaneFocus;
    use crate::gui::terminal::prompt_click::PromptClickPolicy;
    use freminal_common::config::{Config, MacosOptionAsAlt, UnfocusedCursorStyle};
    use freminal_common::cursor::CursorVisualStyle;
    use freminal_common::selection_policy::{MiddleClickPaste, PrimaryOnSelect};
    use freminal_common::themes::CATPPUCCIN_MOCHA;

    use super::FreminalTerminalWidget;
    use crate::gui::terminal::cursor_blink::{
        ActivationBlinkReset, CursorStateInputs, frame_cursor_state,
    };

    /// The cursor floats a pane would emit, resolved exactly as `show()`
    /// resolves them from its pane focus, window focus, and DECTCEM state.
    fn cursor_floats(
        pane: PaneFocus,
        window: WindowFocus,
        visibility: CursorVisibility,
        unfocused_style: UnfocusedCursorStyle,
    ) -> Vec<f32> {
        let style = CursorVisualStyle::BlockCursorSteady;
        let state = frame_cursor_state(&CursorStateInputs {
            pane_focus: pane,
            window_focus: window,
            previous_focus: CursorFocus::Focused,
            activation_reset: ActivationBlinkReset::NotPending,
            snapshot_visible: visibility,
            echo: EchoState::Normal,
            style: &style,
            unfocused_style,
            time: 0.0,
            anchor: None,
        });
        let params = CursorDrawParams {
            appearance: state.appearance,
            col: 3.0,
            row: 1.0,
            color: cursor_f(
                &CATPPUCCIN_MOCHA,
                freminal_common::colors::ColorSetting::Default,
            ),
            x_scale: 1.0,
            blink_on: CursorBlinkPhase::On,
            block: None,
            extras: Vec::new(),
        };
        build_cursor_verts_only(8, 16, &params)
    }

    #[test]
    fn active_pane_in_a_focused_window_emits_one_solid_quad() {
        let floats = cursor_floats(
            PaneFocus::Active,
            WindowFocus::Focused,
            CursorVisibility::Shown,
            UnfocusedCursorStyle::Hollow,
        );
        assert_eq!(floats.len(), CURSOR_QUAD_FLOATS);
    }

    #[test]
    fn inactive_pane_emits_four_hollow_border_quads() {
        let floats = cursor_floats(
            PaneFocus::Inactive,
            WindowFocus::Focused,
            CursorVisibility::Shown,
            UnfocusedCursorStyle::Hollow,
        );
        assert_eq!(floats.len(), 4 * CURSOR_QUAD_FLOATS);
    }

    #[test]
    fn active_pane_in_an_unfocused_window_emits_hollow_quads() {
        let floats = cursor_floats(
            PaneFocus::Active,
            WindowFocus::Unfocused,
            CursorVisibility::Shown,
            UnfocusedCursorStyle::Hollow,
        );
        assert_eq!(floats.len(), 4 * CURSOR_QUAD_FLOATS);
    }

    #[test]
    fn unchanged_style_keeps_a_single_quad_for_an_inactive_pane() {
        let floats = cursor_floats(
            PaneFocus::Inactive,
            WindowFocus::Focused,
            CursorVisibility::Shown,
            UnfocusedCursorStyle::Unchanged,
        );
        assert_eq!(floats.len(), CURSOR_QUAD_FLOATS);
    }

    #[test]
    fn hidden_style_emits_nothing_for_an_inactive_pane() {
        let floats = cursor_floats(
            PaneFocus::Inactive,
            WindowFocus::Focused,
            CursorVisibility::Shown,
            UnfocusedCursorStyle::Hidden,
        );
        assert_eq!(floats, Vec::<f32>::new());
    }

    /// DECTCEM-off wins over every focus state: a hidden cursor is never
    /// resurrected as a hollow one by the pane losing focus.
    #[test]
    fn dectcem_off_emits_nothing_in_any_focus_state() {
        for (pane, window) in [
            (PaneFocus::Active, WindowFocus::Focused),
            (PaneFocus::Inactive, WindowFocus::Focused),
            (PaneFocus::Active, WindowFocus::Unfocused),
            (PaneFocus::Inactive, WindowFocus::Unfocused),
        ] {
            let floats = cursor_floats(
                pane,
                window,
                CursorVisibility::Hidden,
                UnfocusedCursorStyle::Hollow,
            );
            assert_eq!(floats, Vec::<f32>::new(), "{pane:?} / {window:?}");
        }
    }

    #[test]
    fn unfocused_cursor_style_is_cached_at_construction_and_on_config_apply() {
        let ctx = egui::Context::default();
        let mut widget = FreminalTerminalWidget::new_for_tests(
            &ctx,
            &Config::default(),
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .expect("widget construction must succeed with the bundled default font");
        assert_eq!(
            widget.unfocused_cursor_style,
            Config::default().cursor.unfocused_style,
            "construction must cache the configured style"
        );

        let mut new_config = Config::default();
        new_config.cursor.unfocused_style = UnfocusedCursorStyle::Hidden;
        widget.apply_config_changes_no_ctx(&new_config);

        assert_eq!(widget.unfocused_cursor_style, UnfocusedCursorStyle::Hidden);
    }

    #[test]
    fn macos_option_as_alt_is_cached_at_construction_and_on_every_config_apply() {
        let ctx = egui::Context::default();
        let mut configured = Config::default();
        configured.keyboard.macos_option_as_alt = MacosOptionAsAlt::Left;
        let mut widget = FreminalTerminalWidget::new_for_tests(
            &ctx,
            &configured,
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .expect("widget construction must succeed with the bundled default font");
        assert_eq!(
            widget.macos_option_as_alt,
            MacosOptionAsAlt::Left,
            "construction must cache the configured policy"
        );

        let mut right = configured;
        right.keyboard.macos_option_as_alt = MacosOptionAsAlt::Right;
        widget.apply_config_changes_no_ctx(&right);
        assert_eq!(widget.macos_option_as_alt, MacosOptionAsAlt::Right);

        let mut both = right.clone();
        both.keyboard.macos_option_as_alt = MacosOptionAsAlt::Both;
        widget.apply_config_changes(&ctx, &both);
        assert_eq!(widget.macos_option_as_alt, MacosOptionAsAlt::Both);
    }

    #[test]
    fn selection_policies_are_cached_at_construction_and_on_every_config_apply() {
        let ctx = egui::Context::default();
        let mut configured = Config::default();
        configured.selection.primary_on_select = false;
        let mut widget = FreminalTerminalWidget::new_for_tests(
            &ctx,
            &configured,
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .expect("widget construction must succeed with the bundled default font");
        assert_eq!(
            widget.primary_on_select,
            PrimaryOnSelect::Disabled,
            "construction must cache the configured primary_on_select"
        );
        assert_eq!(
            widget.middle_click_paste,
            MiddleClickPaste::Enabled,
            "an untouched key keeps its default"
        );

        let mut paste_off = configured;
        paste_off.selection.middle_click_paste = false;
        widget.apply_config_changes_no_ctx(&paste_off);
        assert_eq!(widget.primary_on_select, PrimaryOnSelect::Disabled);
        assert_eq!(widget.middle_click_paste, MiddleClickPaste::Disabled);

        let mut both_on = paste_off.clone();
        both_on.selection.primary_on_select = true;
        both_on.selection.middle_click_paste = true;
        widget.apply_config_changes(&ctx, &both_on);
        assert_eq!(widget.primary_on_select, PrimaryOnSelect::Enabled);
        assert_eq!(widget.middle_click_paste, MiddleClickPaste::Enabled);
    }

    #[test]
    fn the_prompt_click_policy_is_cached_at_construction_and_on_every_config_apply() {
        let ctx = egui::Context::default();
        let mut configured = Config::default();
        configured.shell_integration.click_to_move_cursor = false;
        let mut widget = FreminalTerminalWidget::new_for_tests(
            &ctx,
            &configured,
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .expect("widget construction must succeed with the bundled default font");
        assert_eq!(widget.prompt_click, PromptClickPolicy::Disabled);

        let mut on = configured.clone();
        on.shell_integration.click_to_move_cursor = true;
        widget.apply_config_changes_no_ctx(&on);
        assert_eq!(widget.prompt_click, PromptClickPolicy::Enabled);

        widget.apply_config_changes(&ctx, &configured);
        assert_eq!(widget.prompt_click, PromptClickPolicy::Disabled);
    }

    #[test]
    fn size_only_config_change_does_not_mark_the_chrome_fonts_dirty() {
        let ctx = egui::Context::default();
        let old_config = Config::default();
        let mut widget = FreminalTerminalWidget::new_for_tests(
            &ctx,
            &old_config,
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .expect("widget construction must succeed with the bundled default font");

        let mut resized = old_config.clone();
        resized.font.size = old_config.font.size + 2.0;
        widget.apply_config_changes_no_ctx(&resized);

        assert!(
            !widget.egui_fonts_dirty,
            "a size-only change must not schedule a chrome font rebuild"
        );
    }

    #[test]
    fn family_config_change_marks_the_chrome_fonts_dirty_and_flush_rebuilds_them() {
        // The family is a font file path, which is read directly and never
        // resolved against the installed system fonts.
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let path = dir.path().join("Chosen.ttf");
        std::fs::write(
            &path,
            include_bytes!("../../../../res/CaskaydiaCoveNerdFont-Regular.ttf"),
        )
        .expect("write temp font");
        let family = path.to_str().expect("utf-8 temp path");

        let ctx = egui::Context::default();
        let old_config = Config::default();
        let mut widget = FreminalTerminalWidget::new_for_tests(
            &ctx,
            &old_config,
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .expect("widget construction must succeed with the bundled default font");

        let mut renamed = old_config;
        renamed.font.family = Some(family.to_owned());
        widget.apply_config_changes_no_ctx(&renamed);
        assert!(widget.egui_fonts_dirty, "a family change must be flushed");

        widget.flush_egui_fonts_if_dirty(&ctx, &renamed);
        assert!(!widget.egui_fonts_dirty);
        assert_eq!(widget.chrome_fonts.family(), Some(family));
    }

    #[test]
    fn flushing_a_size_preview_keeps_the_chrome_font_definitions() {
        let ctx = egui::Context::default();
        let config = Config::default();
        let mut widget = FreminalTerminalWidget::new_for_tests(
            &ctx,
            &config,
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .expect("widget construction must succeed with the bundled default font");
        let registered = |ctx: &egui::Context| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
            // The pass is only run to apply pending font changes; nothing paints it.
            output.textures_delta.clear();
            ctx.fonts(|fonts| fonts.definitions().clone())
        };

        // Put an extra face into the context, as anything else registering
        // fonts would; a rebuild of the chrome fonts would overwrite it.
        let mut marked = egui::FontDefinitions::default();
        marked.font_data.insert(
            "marker".to_owned(),
            egui::FontData::from_static(include_bytes!(
                "../../../../res/CaskaydiaCoveNerdFont-Regular.ttf"
            ))
            .into(),
        );
        ctx.set_fonts(marked);
        assert!(registered(&ctx).font_data.contains_key("marker"));

        let mut previewed = config.clone();
        previewed.font.size = config.font.size + 2.0;
        widget.mark_egui_fonts_dirty();
        widget.flush_egui_fonts_if_dirty(&ctx, &previewed);

        assert!(
            registered(&ctx).font_data.contains_key("marker"),
            "a size-only flush must not re-register the chrome font definitions"
        );
    }
}

#[cfg(test)]
mod production_constructor_tests {
    use super::FreminalTerminalWidget;
    use crate::gui::font_fallback_index::FallbackIndexHandle;
    use crate::gui::fonts::FontSource;
    use freminal_common::config::Config;

    /// This calls the production constructor, so it reads the installed fonts
    /// on purpose. The family is a font file, read by its path, so the
    /// outcome does not depend on what is installed.
    #[test]
    fn the_production_widget_uses_the_configured_font_for_the_chrome_and_the_terminal() {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let path = dir.path().join("Chosen.ttf");
        std::fs::write(
            &path,
            include_bytes!("../../../../res/CaskaydiaCoveNerdFont-Regular.ttf"),
        )
        .expect("write temp font");
        let mut config = Config::default();
        config.font.family = Some(path.to_str().expect("utf-8 temp path").to_owned());
        let ctx = egui::Context::default();

        let widget = FreminalTerminalWidget::new(&ctx, &config, FallbackIndexHandle::empty())
            .expect("widget construction must succeed");

        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        // The pass is only run to apply pending font changes; nothing paints it.
        output.textures_delta.clear();
        let definitions = ctx.fonts(|fonts| fonts.definitions().clone());
        let first = |family: egui::FontFamily| {
            definitions
                .families
                .get(&family)
                .and_then(|faces| faces.first())
                .map(String::as_str)
        };
        assert_eq!(first(egui::FontFamily::Monospace), Some("user-primary"));
        assert_eq!(
            first(egui::FontFamily::Proportional),
            Some("freminal-chrome-regular")
        );
        assert_eq!(widget.chrome_font_source(), FontSource::Host);
        assert_eq!(
            widget.font_manager.active_family(),
            config.font.family.as_deref(),
            "the terminal fonts"
        );
    }
}

/// What `show` records and reports across frames, driven through `show`
/// itself in a headless egui pass over real emulator snapshots.
///
/// The harness never runs the paint callback, so none of this covers what is
/// drawn: it covers which render arm a frame takes, the cursor quad each arm
/// leaves as the baseline for the next frame, and the pane damage each arm
/// reports. Expected quads and rects are worked out from literal cell
/// coordinates, never through the code under test.
#[cfg(test)]
mod show_frame_tests {
    use super::*;
    use crate::gui::ligature_shaping::LigatureShaping;
    use crate::gui::live_window::Live;
    use crate::gui::panes::PaneId;
    use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};
    use crate::gui::terminal::key_identity::KeyIdentityTable;
    use crate::gui::test_support::ShowHarness;
    use crate::gui::view_state::SelectionState;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_terminal_emulator::ReflowGeneration;
    use freminal_windowing::{
        EmittedEvents, EventIndex, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition, ModifierSide,
        SideModifiers,
    };
    use winit::keyboard::{KeyCode, KeyLocation, NamedKey, PhysicalKey};

    /// Touches the bottom row so the buffer holds every row of the grid, then
    /// puts the cursor on the third row, fourth column (zero-based `(3, 2)`).
    /// A buffer only grows rows down to the cursor, so without the first move
    /// a later cursor move to a lower row would add rows and change the
    /// snapshot's row epochs by itself.
    const GRID_WITH_CURSOR_AT_3_2: &[u8] = b"\x1b[12;1H\x1b[3;4H";

    /// The quad a steady block cursor at `(col, row)` is drawn as.
    fn quad_at(harness: &ShowHarness, col: u16, row: u16) -> CursorQuadRect {
        let (cell_w, cell_h) = harness.cell_size_f32();
        CursorQuadRect {
            x: f32::from(col) * cell_w,
            y: f32::from(row) * cell_h,
            width: cell_w,
            height: cell_h,
        }
    }

    /// The damage rect for `cells` (top-left origin, viewport-relative), under
    /// the viewport the last frame published.
    fn rect_of(harness: &ShowHarness, cells: &[(f32, f32, f32, f32)]) -> PaneDamageRect {
        let terminal_rect = harness.cache.pointer_report_inputs.terminal_rect;
        PaneDamageRect::from_cursor_cells(
            terminal_rect.min.x,
            terminal_rect.min.y,
            harness.framebuffer_height_px(),
            cells,
        )
        .expect("the literal cells lie inside the framebuffer")
    }

    /// The rect of the cell a quad covers.
    fn cell_rect(harness: &ShowHarness, quad: CursorQuadRect) -> PaneDamageRect {
        rect_of(harness, &[quad.as_damage_cell()])
    }

    /// The full-width rect of one screen row.
    fn row_rect(harness: &ShowHarness, row: u16) -> PaneDamageRect {
        let (_, cell_h) = harness.cell_size_f32();
        let width = harness.cache.pointer_report_inputs.terminal_rect.width();
        rect_of(harness, &[(0.0, f32::from(row) * cell_h, width, cell_h)])
    }

    /// Show a first frame with the cursor at `(3, 2)`, which takes the full
    /// rebuild arm because nothing was built yet. Returns its snapshot.
    fn first_frame(harness: &mut ShowHarness) -> TerminalSnapshot {
        let snap = harness.feed(GRID_WITH_CURSOR_AT_3_2);
        harness.show_frame(&snap, Vec::new());
        snap
    }

    #[test]
    fn first_frame_full_rebuild_records_the_drawn_cursor_quad() {
        let mut harness = ShowHarness::new();
        assert_eq!(harness.cache.previous_cursor_quad, None);

        first_frame(&mut harness);

        assert_eq!(
            harness.cache.previous_cursor_quad,
            Some(quad_at(&harness, 3, 2)),
            "the full rebuild must record the quad it just emitted"
        );
        assert_ne!(
            harness.cache.last_frame_cursor_damage,
            PaneFrameDamage::Unchanged,
            "a first frame has everything to draw"
        );
    }

    #[test]
    fn unchanged_frame_reuses_the_previous_quad_and_reports_no_damage() {
        let mut harness = ShowHarness::new();
        let snap = first_frame(&mut harness);
        let drawn = Some(quad_at(&harness, 3, 2));
        assert_eq!(harness.cache.previous_cursor_quad, drawn);

        harness.show_frame(&snap, Vec::new());

        assert_eq!(
            harness.cache.previous_cursor_quad, drawn,
            "a frame that redraws nothing leaves the quad on screen as the baseline"
        );
        assert_eq!(
            harness.cache.last_frame_cursor_damage,
            PaneFrameDamage::Unchanged
        );
    }

    #[test]
    fn cursor_only_frame_records_the_new_quad_and_damages_both() {
        let mut harness = ShowHarness::new();
        let before = first_frame(&mut harness);
        let old = quad_at(&harness, 3, 2);

        // Moving the cursor must not touch any row's content epoch, or this
        // is not a cursor-only frame.
        let after = harness.feed(b"\x1b[6;8H");
        assert_eq!(
            *after.row_epochs, *before.row_epochs,
            "a bare cursor move must leave every row epoch unchanged"
        );

        harness.show_frame(&after, Vec::new());

        let new = quad_at(&harness, 7, 5);
        assert_eq!(harness.cache.previous_cursor_quad, Some(new));
        assert_eq!(
            harness.cache.last_frame_cursor_damage,
            PaneFrameDamage::CursorOnly(Some(rect_of(
                &harness,
                &[new.as_damage_cell(), old.as_damage_cell()]
            )))
        );
    }

    #[test]
    fn content_change_with_a_moved_cursor_damages_the_row_and_both_quads() {
        let mut harness = ShowHarness::new();
        first_frame(&mut harness);
        let old = quad_at(&harness, 3, 2);

        // Text on row 5 moves the cursor to `(1, 5)`.
        let snap = harness.feed(b"\x1b[6;1Hx");
        harness.show_frame(&snap, Vec::new());

        let new = quad_at(&harness, 1, 5);
        assert_eq!(
            harness.cache.previous_cursor_quad,
            Some(new),
            "the full rebuild must record the fresh quad"
        );
        assert_eq!(
            harness.cache.last_frame_cursor_damage,
            PaneFrameDamage::Region(vec![
                row_rect(&harness, 5),
                cell_rect(&harness, old),
                cell_rect(&harness, new),
            ]),
            "a moved cursor adds its previous and current quads to the changed row"
        );
    }

    #[test]
    fn content_change_with_a_still_cursor_damages_only_the_row() {
        let mut harness = ShowHarness::new();
        first_frame(&mut harness);
        let still = quad_at(&harness, 3, 2);

        // Text on row 5, then back to where the cursor was.
        let snap = harness.feed(b"\x1b[6;1Hx\x1b[3;4H");
        harness.show_frame(&snap, Vec::new());

        assert_eq!(harness.cache.previous_cursor_quad, Some(still));
        assert_eq!(
            harness.cache.last_frame_cursor_damage,
            PaneFrameDamage::Region(vec![row_rect(&harness, 5)]),
            "an unchanged cursor contributes no quad to a content-only change"
        );
    }

    fn arrow_up_with_super_record() -> KeyRecord {
        let key = winit::keyboard::Key::Named(NamedKey::ArrowUp);
        KeyRecord {
            physical_key: PhysicalKey::Code(KeyCode::ArrowUp),
            location: KeyLocation::Standard,
            key_without_modifiers: key.clone(),
            logical_key: key,
            text: None,
            text_with_all_modifiers: None,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides: SideModifiers {
                super_key: ModifierSide::Left,
                ..SideModifiers::default()
            },
            emitted: EmittedEvents {
                key: Some(EventIndex::new(0)),
                ..EmittedEvents::default()
            },
            queued_at: EventIndex::new(0),
        }
    }

    fn arrow_up_events() -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key: egui::Key::ArrowUp,
            physical_key: Some(egui::Key::ArrowUp),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    /// The key bytes the pane has sent to the PTY since the last call.
    fn sent_keys(harness: &ShowHarness) -> Vec<Vec<u8>> {
        harness
            .input_rx
            .try_iter()
            .filter_map(|event| match event {
                InputEvent::Key(bytes) | InputEvent::KeyReport(bytes) => Some(bytes),
                _ => None,
            })
            .collect()
    }

    /// The table the widget holds reaches the pane's input path through
    /// `show`: the same Up arrow encodes with Super held under a table built
    /// from a Super record, and plain under an empty one.
    #[test]
    fn show_hands_the_key_identity_table_to_the_input_path() {
        let mut harness = ShowHarness::new();
        let snap = first_frame(&mut harness);
        let _ = sent_keys(&harness);

        let events = arrow_up_events();
        let mut pending = vec![arrow_up_with_super_record()];
        let mut window_sides = SideModifiers::default();
        let table = KeyIdentityTable::resolve_pass(&events, &mut pending, &mut window_sides);
        harness.widget.set_key_identities(table);
        harness.show_frame(&snap, events);
        assert_eq!(
            sent_keys(&harness),
            vec![b"\x1b[1;9A".to_vec()],
            "the record's Super state must reach the encoder"
        );

        harness
            .widget
            .set_key_identities(KeyIdentityTable::default());
        harness.show_frame(&snap, arrow_up_events());
        assert_eq!(sent_keys(&harness), vec![b"\x1b[A".to_vec()]);
    }

    /// Every pane of a window is shown from the one table the pass installed.
    /// An inactive pane must not take it: the active pane may be shown after
    /// it, and still reads the Super record.
    #[test]
    fn an_inactive_pane_leaves_the_table_for_the_active_one_shown_after_it() {
        use crate::gui::terminal::input::PaneFocus;

        let mut harness = ShowHarness::new();
        let snap = first_frame(&mut harness);
        let _ = sent_keys(&harness);

        let events = arrow_up_events();
        let mut pending = vec![arrow_up_with_super_record()];
        let mut window_sides = SideModifiers::default();
        let table = KeyIdentityTable::resolve_pass(&events, &mut pending, &mut window_sides);
        harness.widget.set_key_identities(table);

        harness.show_frame_as(&snap, events.clone(), PaneFocus::Inactive);
        assert_eq!(
            sent_keys(&harness),
            Vec::<Vec<u8>>::new(),
            "an inactive pane sends no key"
        );
        assert!(
            !harness.widget.key_identities().is_empty(),
            "an inactive pane does not take the table"
        );

        harness.show_frame_as(&snap, events, PaneFocus::Active);
        assert_eq!(
            sent_keys(&harness),
            vec![b"\x1b[1;9A".to_vec()],
            "the active pane still reads the Super record"
        );
        assert!(harness.widget.key_identities().is_empty());
    }

    /// The record of the `Ctrl+Shift+H` key (the default binding for
    /// "focus pane left") going `transition`, with its egui key event at 0.
    fn ctrl_shift_h_record(transition: KeyTransition) -> KeyRecord {
        let held = SideModifiers {
            control: ModifierSide::Left,
            shift: ModifierSide::Left,
            ..SideModifiers::default()
        };
        KeyRecord {
            physical_key: PhysicalKey::Code(KeyCode::KeyH),
            location: KeyLocation::Standard,
            logical_key: winit::keyboard::Key::Character("H".into()),
            key_without_modifiers: winit::keyboard::Key::Character("h".into()),
            text: None,
            text_with_all_modifiers: None,
            transition,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides: held,
            emitted: EmittedEvents {
                key: Some(EventIndex::new(0)),
                ..EmittedEvents::default()
            },
            queued_at: EventIndex::new(0),
        }
    }

    fn ctrl_shift_h_events(pressed: bool) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key: egui::Key::H,
            physical_key: Some(egui::Key::H),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers {
                ctrl: true,
                shift: true,
                command: true,
                ..egui::Modifiers::NONE
            },
        }]
    }

    /// Show one pass of the window whose key record is `record` over `events`.
    fn show_pass(
        harness: &mut ShowHarness,
        snap: &TerminalSnapshot,
        events: Vec<egui::Event>,
        record: KeyRecord,
    ) {
        let mut pending = vec![record];
        let mut window_sides = SideModifiers::default();
        let table = KeyIdentityTable::resolve_pass(&events, &mut pending, &mut window_sides);
        harness.widget.set_key_identities(table);
        harness.show_frame(snap, events);
    }

    /// 32 distinct characters, so a column identifies its character.
    const ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz012345";

    /// Line `n` of the fixture text: 36 characters, one row at 40 columns and
    /// two at 20.
    fn fixture_line(n: usize) -> String {
        format!("L{n:03}{ALPHABET}")
    }

    /// 30 fixture lines, so the first ones are scrollback in a 12-row grid.
    fn thirty_lines() -> Vec<u8> {
        (0..30)
            .flat_map(|n| format!("{}\r\n", fixture_line(n)).into_bytes())
            .collect()
    }

    /// Character `idx` of fixture line `n`.
    fn char_of(n: usize, idx: usize) -> String {
        fixture_line(n)
            .chars()
            .nth(idx)
            .map(String::from)
            .unwrap_or_default()
    }

    /// Hold a committed selection from character 3 of line 20 to character 20
    /// of line 22, in the rows `snap` numbers. The pane's anchors are up to
    /// date with `snap`.
    fn select_lines_20_to_22(harness: &mut ShowHarness, snap: &TerminalSnapshot) {
        harness.view_state.applied_reflow = snap.reflow_latest;
        let anchor = LogicalCell {
            row: harness.row_starting_with(snap, "L020"),
            col: 3,
        };
        let end = LogicalCell {
            row: harness.row_starting_with(snap, "L022"),
            col: 20,
        };
        harness.view_state.selection = SelectionState {
            anchor: Some(anchor),
            end: Some(end),
            ..SelectionState::default()
        };
    }

    /// A width-changing reflow moves the visible text without rewriting it.
    /// The selection was translated onto its text, so the first frame drawn
    /// after the reflow must not discard it as stale, and it is still on the
    /// text it covered.
    #[test]
    fn a_committed_selection_survives_the_first_frame_after_a_reflow() {
        let mut harness = ShowHarness::new();
        let snap = harness.feed(&thirty_lines());
        harness.show_frame(&snap, Vec::new());
        select_lines_20_to_22(&mut harness, &snap);
        harness.follow_reflow(&snap);
        harness.show_frame(&snap, Vec::new());
        assert!(
            harness.view_state.selection.has_selection(),
            "fixture: a selection survives a frame with nothing changed"
        );

        let narrow = harness.resize_to_cols(20);
        harness.follow_reflow(&narrow);
        harness.show_frame(&narrow, Vec::new());

        let selection = harness.view_state.selection.clone();
        assert!(selection.has_selection(), "the reflow did not clear it");
        let (anchor, end) = (
            selection.anchor.expect("anchor kept"),
            selection.end.expect("end kept"),
        );
        assert_eq!(harness.text_at(anchor), char_of(20, 3));
        assert_eq!(harness.text_at(end), char_of(22, 20));
        assert_eq!(
            harness.cache.last_rendered_reflow, narrow.reflow_latest,
            "the frame that drew the reflowed text records its generation"
        );

        // The exemption covers that one frame: text rewritten afterwards
        // clears the selection as it always did.
        let rewritten = harness.feed(b"\x1b[1;1HXXXX");
        harness.show_frame(&rewritten, Vec::new());
        assert!(
            !harness.view_state.selection.has_selection(),
            "a rewrite after the reflow frame still clears the selection"
        );
    }

    /// What [`select_the_arrow`] puts on screen, and the same row rewritten.
    const ARROW: &[u8] = b"->\r\n";
    const REWRITTEN_ARROW: &[u8] = b"\x1b[H=>\r\n";

    /// A committed selection over the two cells of the top row of `snap`.
    fn select_the_arrow(view_state: &mut ViewState, snap: &TerminalSnapshot) {
        let row = snap.row_number_at(0);
        view_state.selection = SelectionState {
            anchor: Some(LogicalCell { row, col: 0 }),
            end: Some(LogicalCell { row, col: 1 }),
            ..SelectionState::default()
        };
    }

    /// The focused pane of a window, drawn showing [`ARROW`] with it selected,
    /// and the emulator that printed it.
    fn window_with_selected_arrow() -> (Live, PaneId, ShowHarness) {
        let mut live = Live::new(1);
        let id = live.focused();
        let mut program = ShowHarness::new();
        let snap = Arc::new(program.feed(ARROW));
        live.pane_mut(id).arc_swap.store(Arc::clone(&snap));
        live.settle();
        select_the_arrow(&mut live.pane_mut(id).view_state, &snap);
        live.frame(Vec::new());
        assert!(
            live.pane(id).view_state.selection.has_selection(),
            "fixture: a selection survives a frame with nothing changed"
        );
        (live, id, program)
    }

    /// Changing the ligature mode draws the same text with other glyphs.
    #[test]
    fn a_ligature_change_keeps_the_selection_and_draws_the_new_mode() {
        let mut harness = ShowHarness::new();
        harness.ligatures = LigatureShaping::Enabled;
        let snap = harness.feed(ARROW);
        harness.show_frame(&snap, Vec::new());
        select_the_arrow(&mut harness.view_state, &snap);
        harness.show_frame(&snap, Vec::new());
        let ligated = harness.render_state.lock().unwrap().glyph_quads();

        harness.ligatures = LigatureShaping::Disabled;
        harness.show_frame(&snap, Vec::new());

        assert!(harness.view_state.selection.has_selection());
        assert_ne!(
            harness.render_state.lock().unwrap().glyph_quads(),
            ligated,
            "the row is shaped again in the new mode"
        );
    }

    #[test]
    fn a_ligature_change_with_rewritten_text_clears_the_selection() {
        let mut harness = ShowHarness::new();
        harness.ligatures = LigatureShaping::Enabled;
        let snap = harness.feed(ARROW);
        harness.show_frame(&snap, Vec::new());
        select_the_arrow(&mut harness.view_state, &snap);
        harness.show_frame(&snap, Vec::new());
        assert!(harness.view_state.selection.has_selection(), "setup");

        harness.ligatures = LigatureShaping::Disabled;
        let rewritten = harness.feed(REWRITTEN_ARROW);
        harness.show_frame(&rewritten, Vec::new());

        assert!(!harness.view_state.selection.has_selection());
    }

    /// A font change clears every pane's atlas and cached content.
    #[test]
    fn invalidating_every_atlas_keeps_the_selection_and_rebuilds() {
        let (mut live, id, _program) = window_with_selected_arrow();
        let drawn = live.glyph_quads(id);

        live.win.invalidate_all_pane_atlases();
        live.frame(Vec::new());

        let pane = live.pane(id);
        assert!(pane.view_state.selection.has_selection());
        assert!(
            matches!(
                pane.render_cache.last_frame_cursor_damage,
                PaneFrameDamage::Region(_) | PaneFrameDamage::Full
            ),
            "{:?}",
            pane.render_cache.last_frame_cursor_damage
        );
        assert_eq!(
            pane.render_cache.last_frame_rebuild_branch,
            RebuildBranch::Other
        );
        assert_eq!(live.glyph_quads(id), drawn);
    }

    #[test]
    fn invalidating_every_atlas_with_rewritten_text_clears_the_selection() {
        let (mut live, id, mut program) = window_with_selected_arrow();

        live.win.invalidate_all_pane_atlases();
        let rewritten = Arc::new(program.feed(REWRITTEN_ARROW));
        live.pane_mut(id).arc_swap.store(rewritten);
        live.frame(Vec::new());

        assert!(!live.pane(id).view_state.selection.has_selection());
    }

    /// The context menu's Copy tags its request with the pane's applied
    /// reflow generation, as the other copy paths do.
    #[test]
    fn context_menu_copy_tags_the_request_with_the_applied_generation() {
        let applied = ReflowGeneration::ZERO.next();
        let mut view_state = ViewState::new();
        view_state.applied_reflow = applied;
        view_state.selection = SelectionState {
            anchor: Some(LogicalCell {
                col: 0,
                row: RowNumber::new(1),
            }),
            end: Some(LogicalCell {
                col: 4,
                row: RowNumber::new(2),
            }),
            ..SelectionState::default()
        };
        let snap = TerminalSnapshot::empty();
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut copied = false;

        let ctx = egui::Context::default();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            dispatch_context_menu_action(
                Some(ContextMenuAction::Copy),
                ui,
                &mut view_state,
                &snap,
                &tx,
                &mut Vec::new(),
                &mut copied,
                PrimarySelectionPolicy::DISABLED,
            );
        });
        output.drop_without_applying_deltas();

        let sent: Vec<InputEvent> = rx.try_iter().collect();
        assert!(
            matches!(
                sent.as_slice(),
                [InputEvent::ExtractSelection { reflow, .. }] if *reflow == applied
            ),
            "one request tagged with the applied generation: {sent:?}"
        );
    }

    /// The middle-click policy the widget hands the input path joins the cached
    /// config choice with the cached clipboard support, and starts unsupported.
    #[test]
    fn the_middle_click_policy_joins_the_config_choice_and_the_clipboard_support() {
        let ctx = egui::Context::default();
        let mut widget = FreminalTerminalWidget::new_for_tests(
            &ctx,
            &Config::default(),
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .expect("widget construction must succeed with the bundled default font");

        assert_eq!(
            widget.middle_click_policy(),
            MiddleClickPolicy {
                paste: MiddleClickPaste::Enabled,
                support: PrimarySupport::Unavailable,
            },
            "nothing is pasted before the first support answer"
        );

        widget.set_primary_support(PrimarySupport::Available);
        assert_eq!(
            widget.middle_click_policy().support,
            PrimarySupport::Available
        );

        let mut off = Config::default();
        off.selection.middle_click_paste = false;
        widget.apply_config_changes_no_ctx(&off);
        assert_eq!(
            widget.middle_click_policy().paste,
            MiddleClickPaste::Disabled,
            "the config off wins over a supported clipboard"
        );
    }

    /// The widget starts with PRIMARY unavailable, and the policy it hands the
    /// input paths joins the cached config choice with the cached support.
    #[test]
    fn the_primary_policy_joins_the_config_choice_and_the_clipboard_support() {
        let ctx = egui::Context::default();
        let mut widget = FreminalTerminalWidget::new_for_tests(
            &ctx,
            &Config::default(),
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .expect("widget construction must succeed with the bundled default font");

        assert_eq!(
            widget.primary_selection_policy(),
            PrimarySelectionPolicy {
                on_select: PrimaryOnSelect::Enabled,
                support: PrimarySupport::Unavailable,
            },
            "nothing is published before the first support answer"
        );
        assert!(!widget.primary_selection_policy().publishes());

        widget.set_primary_support(PrimarySupport::Available);
        assert!(widget.primary_selection_policy().publishes());

        let mut off = Config::default();
        off.selection.primary_on_select = false;
        widget.apply_config_changes_no_ctx(&off);
        assert!(
            !widget.primary_selection_policy().publishes(),
            "the config off wins over a supported clipboard"
        );
    }

    /// The extractions the pane has sent to the PTY since the last call.
    fn extractions_sent(harness: &ShowHarness) -> usize {
        harness
            .input_rx
            .try_iter()
            .filter(|event| matches!(event, InputEvent::ExtractSelection { .. }))
            .count()
    }

    /// Hold a drag in progress from character 3 of line 20 to character 20 of
    /// line 22 (a real range), and mark the pane as suppressed for the next
    /// frame the way a modal closing last frame does.
    fn interrupt_a_drag(harness: &mut ShowHarness, snap: &TerminalSnapshot) {
        select_lines_20_to_22(harness, snap);
        harness.follow_reflow(snap);
        harness.view_state.selection.is_selecting = true;
        harness.cache.previous_live_suppression = InputSuppression::Suppressed;
    }

    /// A drag interrupted by an overlay keeps its range, and that settled
    /// selection is published once, not again on each frame the overlay
    /// keeps the pane suppressed.
    #[test]
    fn an_interrupted_drag_publishes_once() {
        let mut harness = ShowHarness::new();
        harness
            .widget
            .set_primary_support(PrimarySupport::Available);
        let snap = harness.feed(&thirty_lines());
        harness.show_frame(&snap, Vec::new());
        let _ = extractions_sent(&harness);

        interrupt_a_drag(&mut harness, &snap);
        harness.show_frame(&snap, Vec::new());

        assert_eq!(
            extractions_sent(&harness),
            1,
            "the interrupted drag settles"
        );
        assert!(harness.view_state.copy_request.is_in_flight());
        assert!(harness.view_state.selection.has_selection(), "range kept");
        assert!(!harness.view_state.selection.is_selecting);

        // The overlay is still up: the pane is suppressed again, and the
        // kept selection is not published a second time.
        harness.cache.previous_live_suppression = InputSuppression::Suppressed;
        harness.show_frame(&snap, Vec::new());
        assert_eq!(extractions_sent(&harness), 0);
    }

    #[test]
    fn an_interrupted_drag_publishes_nothing_when_primary_is_off_or_unavailable() {
        // PRIMARY unavailable (the widget's starting state).
        let mut harness = ShowHarness::new();
        let snap = harness.feed(&thirty_lines());
        harness.show_frame(&snap, Vec::new());
        let _ = extractions_sent(&harness);
        interrupt_a_drag(&mut harness, &snap);
        harness.show_frame(&snap, Vec::new());
        assert_eq!(extractions_sent(&harness), 0, "unavailable");
        assert!(harness.view_state.selection.has_selection());

        // PRIMARY available, config off.
        let mut off = Config::default();
        off.selection.primary_on_select = false;
        let mut harness = ShowHarness::new();
        harness.widget.apply_config_changes_no_ctx(&off);
        harness
            .widget
            .set_primary_support(PrimarySupport::Available);
        let snap = harness.feed(&thirty_lines());
        harness.show_frame(&snap, Vec::new());
        let _ = extractions_sent(&harness);
        interrupt_a_drag(&mut harness, &snap);
        harness.show_frame(&snap, Vec::new());
        assert_eq!(extractions_sent(&harness), 0, "config off");
        assert!(harness.view_state.selection.has_selection());
    }

    /// A press the Shift override took has no release that can reach a
    /// suppressed pane, so the frame that suppresses it forgets the press.
    #[test]
    fn a_suppressed_frame_forgets_the_presses_the_override_holds() {
        let mut harness = ShowHarness::new();
        let snap = harness.feed(&thirty_lines());
        harness.show_frame(&snap, Vec::new());
        harness
            .view_state
            .override_presses
            .record(egui::PointerButton::Primary);
        harness
            .view_state
            .override_presses
            .record(egui::PointerButton::Middle);

        // An unsuppressed frame leaves them alone.
        harness.show_frame(&snap, Vec::new());
        assert!(harness.view_state.override_presses.is_active());

        harness.cache.previous_live_suppression = InputSuppression::Suppressed;
        harness.show_frame(&snap, Vec::new());
        assert!(!harness.view_state.override_presses.is_active());
    }

    /// The pointer reports the pane has sent to the PTY since the last call.
    fn pointer_reports_sent(harness: &ShowHarness) -> Vec<Vec<u8>> {
        harness
            .input_rx
            .try_iter()
            .filter_map(|event| match event {
                InputEvent::PointerInput(bytes) => Some(bytes),
                _ => None,
            })
            .collect()
    }

    /// A press the pane reported has no release that can reach a suppressed
    /// pane either, so the frame that suppresses it sends the program the
    /// release now, at the last position it was told, and stops owing it.
    #[test]
    fn a_suppressed_frame_releases_the_presses_the_pane_reported() {
        use crate::gui::mouse::FreminalMousePosition;
        use crate::gui::terminal::reported_presses::{PressReport, ReportedPresses};

        let mut harness = ShowHarness::new();
        let mut bytes = b"\x1b[?1002h\x1b[?1006h".to_vec();
        bytes.extend(thirty_lines());
        let snap = harness.feed(&bytes);
        harness.show_frame(&snap, Vec::new());
        harness
            .view_state
            .reported_presses
            .note_press(egui::PointerButton::Primary, PressReport::Reported);
        harness
            .view_state
            .immediate_mouse_report
            .note_sent(FreminalMousePosition::new(2, 4));
        // The pointer left the pane while the press was held: presence loss
        // clears the hover baseline but not where the program last saw it.
        harness.view_state.immediate_mouse_report.reset();
        let _ = pointer_reports_sent(&harness);

        // An unsuppressed frame leaves it alone.
        harness.show_frame(&snap, Vec::new());
        assert_ne!(
            harness.view_state.reported_presses,
            ReportedPresses::default()
        );
        assert_eq!(pointer_reports_sent(&harness), Vec::<Vec<u8>>::new());

        harness.cache.previous_live_suppression = InputSuppression::Suppressed;
        harness.show_frame(&snap, Vec::new());
        assert_eq!(
            harness.view_state.reported_presses,
            ReportedPresses::default()
        );
        assert_eq!(
            pointer_reports_sent(&harness),
            vec![b"\x1b[<0;3;5m".to_vec()]
        );

        // Suppressed again: the record is gone, so nothing is sent twice.
        harness.show_frame(&snap, Vec::new());
        assert_eq!(pointer_reports_sent(&harness), Vec::<Vec<u8>>::new());
    }

    /// A drag that never moved collapses when interrupted: nothing to publish.
    #[test]
    fn an_interrupted_point_selection_publishes_nothing() {
        let mut harness = ShowHarness::new();
        harness
            .widget
            .set_primary_support(PrimarySupport::Available);
        let snap = harness.feed(&thirty_lines());
        harness.show_frame(&snap, Vec::new());
        let _ = extractions_sent(&harness);

        interrupt_a_drag(&mut harness, &snap);
        harness.view_state.selection.end = harness.view_state.selection.anchor;
        harness.show_frame(&snap, Vec::new());

        assert_eq!(extractions_sent(&harness), 0);
        assert!(!harness.view_state.selection.has_selection());
        assert!(!harness.view_state.copy_request.is_in_flight());
    }

    /// Run the context menu's Select All over the harness's pane.
    fn context_menu_select_all(
        harness: &mut ShowHarness,
        snap: &TerminalSnapshot,
        policy: PrimarySelectionPolicy,
    ) -> Vec<InputEvent> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut copied = false;
        let output = harness.ctx.run_ui(egui::RawInput::default(), |ui| {
            dispatch_context_menu_action(
                Some(ContextMenuAction::SelectAll),
                ui,
                &mut harness.view_state,
                snap,
                &tx,
                &mut Vec::new(),
                &mut copied,
                policy,
            );
        });
        output.drop_without_applying_deltas();
        rx.try_iter().collect()
    }

    #[test]
    fn the_context_menus_select_all_publishes_once() {
        let mut harness = ShowHarness::new();
        let snap = harness.feed(&thirty_lines());
        let policy = PrimarySelectionPolicy {
            on_select: PrimaryOnSelect::Enabled,
            support: PrimarySupport::Available,
        };

        let sent = context_menu_select_all(&mut harness, &snap, policy);

        assert!(
            matches!(sent.as_slice(), [InputEvent::ExtractSelection { .. }]),
            "one extraction: {sent:?}"
        );
        assert!(harness.view_state.copy_request.is_in_flight());
        assert!(harness.view_state.selection.has_selection());
    }

    #[test]
    fn the_context_menus_select_all_publishes_nothing_when_off_or_unavailable() {
        for policy in [
            PrimarySelectionPolicy {
                on_select: PrimaryOnSelect::Disabled,
                support: PrimarySupport::Available,
            },
            PrimarySelectionPolicy {
                on_select: PrimaryOnSelect::Enabled,
                support: PrimarySupport::Unavailable,
            },
        ] {
            let mut harness = ShowHarness::new();
            let snap = harness.feed(&thirty_lines());

            let sent = context_menu_select_all(&mut harness, &snap, policy);

            assert!(sent.is_empty(), "{policy:?}: {sent:?}");
            assert!(
                harness.view_state.selection.has_selection(),
                "still selected"
            );
        }
    }

    /// Without a reflow, text rewritten under a committed selection clears it.
    #[test]
    fn a_rewrite_without_a_reflow_still_clears_a_committed_selection() {
        let mut harness = ShowHarness::new();
        let snap = harness.feed(&thirty_lines());
        harness.show_frame(&snap, Vec::new());
        select_lines_20_to_22(&mut harness, &snap);
        harness.follow_reflow(&snap);
        harness.show_frame(&snap, Vec::new());
        assert!(harness.view_state.selection.has_selection(), "fixture");

        let rewritten = harness.feed(b"\x1b[1;1HXXXX");
        harness.follow_reflow(&rewritten);
        harness.show_frame(&rewritten, Vec::new());

        assert!(!harness.view_state.selection.has_selection());
    }

    /// A binding press that changes the active pane leaves the release to
    /// reach the pane that became active. The bound-key list is the window's,
    /// so that pane, which never saw the press, still does not forward the
    /// release (under kitty flag 2 a release is otherwise reported).
    #[test]
    fn a_bound_keys_release_is_not_forwarded_by_the_pane_that_became_active() {
        let mut harness = ShowHarness::new();
        let _ = first_frame(&mut harness);
        let snap = harness.feed(b"\x1b[=2;1u");
        assert_eq!(snap.kitty_keyboard_flags, 2);
        let _ = sent_keys(&harness);

        // Pane 1: the press is a binding; nothing is sent.
        show_pass(
            &mut harness,
            &snap,
            ctrl_shift_h_events(true),
            ctrl_shift_h_record(KeyTransition::Press),
        );
        assert_eq!(sent_keys(&harness), Vec::<Vec<u8>>::new());

        // The binding made another pane active: its own cache, the window's
        // widget.
        harness.cache = crate::gui::terminal::PaneRenderCache::new();
        show_pass(
            &mut harness,
            &snap,
            ctrl_shift_h_events(false),
            ctrl_shift_h_record(KeyTransition::Release),
        );
        assert_eq!(
            sent_keys(&harness),
            Vec::<Vec<u8>>::new(),
            "pane 2 must not forward the release of a key pane 1 consumed"
        );
    }

    /// The bound-key list does not swallow other keys: the release of a key
    /// whose press was not a binding is still forwarded under flag 2, by
    /// whichever pane is active.
    #[test]
    fn the_release_of_an_unbound_key_is_forwarded_by_another_pane() {
        let mut harness = ShowHarness::new();
        let _ = first_frame(&mut harness);
        let snap = harness.feed(b"\x1b[=2;1u");
        let _ = sent_keys(&harness);

        show_pass(
            &mut harness,
            &snap,
            ctrl_shift_h_events(true),
            ctrl_shift_h_record(KeyTransition::Press),
        );
        harness.cache = crate::gui::terminal::PaneRenderCache::new();

        // The release of a different key.
        let mut release = ctrl_shift_h_record(KeyTransition::Release);
        release.physical_key = PhysicalKey::Code(KeyCode::ArrowUp);
        release.logical_key = winit::keyboard::Key::Named(NamedKey::ArrowUp);
        release.key_without_modifiers = release.logical_key.clone();
        let events = vec![egui::Event::Key {
            key: egui::Key::ArrowUp,
            physical_key: Some(egui::Key::ArrowUp),
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }];
        show_pass(&mut harness, &snap, events, release);
        assert_eq!(sent_keys(&harness).len(), 1);
    }

    /// Losing window focus forgets the bound keys: the release of a key held
    /// while the window lost focus goes to another window.
    #[test]
    fn window_focus_loss_clears_the_window_bound_keys() {
        let mut harness = ShowHarness::new();
        let _ = first_frame(&mut harness);
        let snap = harness.feed(b"\x1b[=2;1u");

        show_pass(
            &mut harness,
            &snap,
            ctrl_shift_h_events(true),
            ctrl_shift_h_record(KeyTransition::Press),
        );
        assert_eq!(
            harness.widget.held_keys.bound_keys(),
            [PhysicalKey::Code(KeyCode::KeyH)]
        );

        harness.show_frame(&snap, vec![egui::Event::WindowFocused(false)]);
        assert_eq!(
            harness.widget.held_keys.bound_keys(),
            Vec::<PhysicalKey>::new()
        );
    }

    /// A second `show` with no `set_key_identities` between the two (no
    /// `resolve_key_pass` for the second pass) must not read the first
    /// pass's table: the same Up arrow, with no Super record, is plain.
    #[test]
    fn a_second_show_without_a_new_table_sees_an_empty_one() {
        let mut harness = ShowHarness::new();
        let snap = first_frame(&mut harness);
        let _ = sent_keys(&harness);

        let events = arrow_up_events();
        let mut pending = vec![arrow_up_with_super_record()];
        let mut window_sides = SideModifiers::default();
        let table = KeyIdentityTable::resolve_pass(&events, &mut pending, &mut window_sides);
        harness.widget.set_key_identities(table);
        assert!(!harness.widget.key_identities().is_empty());

        harness.show_frame(&snap, events);
        assert_eq!(sent_keys(&harness), vec![b"\x1b[1;9A".to_vec()]);
        assert!(
            harness.widget.key_identities().is_empty(),
            "the active pane took the table out of the widget"
        );

        // No `set_key_identities` here: the Super record is gone, so the
        // arrow is described from egui alone.
        harness.show_frame(&snap, arrow_up_events());
        assert_eq!(sent_keys(&harness), vec![b"\x1b[A".to_vec()]);
    }

    #[test]
    fn the_menu_copies_a_wider_history_row_of_command_output_whole() {
        let (mut emulator, replies) =
            freminal_terminal_emulator::interface::TerminalEmulator::new_headless(None);
        drop(replies);
        emulator.handle_resize_event(132, 6, 8, 16);
        emulator.handle_incoming_data(
            format!(
                "\x1b]133;A\x07\x1b]133;B\x07\x1b]133;C\x07{}\x1b]133;D;0\x07{}",
                "o".repeat(95),
                "\r\n".repeat(60)
            )
            .as_bytes(),
        );
        emulator.handle_incoming_data(b"\x1b[?40h\x1b[?3l");
        emulator.set_requested_scroll_offset(usize::MAX);
        let snap = emulator.build_snapshot();
        let block = snap.command_blocks.iter().next().expect("a block");
        let (start, end) =
            super::super::input::block_output_range(block, snap.row_base).expect("output");

        let mut view_state = ViewState::new();
        view_state.applied_reflow = snap.reflow_latest;
        let (tx, rx) = crossbeam_channel::unbounded();
        let frame = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
            dispatch_context_menu_action(
                Some(ContextMenuAction::CopyCommandOutput {
                    start_row: snap.row_number_at(start),
                    end_row: snap.row_number_at(end),
                }),
                ui,
                &mut view_state,
                &snap,
                &tx,
                &mut Vec::new(),
                &mut false,
                PrimarySelectionPolicy {
                    on_select: freminal_common::selection_policy::PrimaryOnSelect::Disabled,
                    support: PrimarySupport::Available,
                },
            );
        });
        frame.drop_without_applying_deltas();

        let copies: Vec<String> = rx
            .try_iter()
            .filter_map(|event| match event {
                InputEvent::ExtractSelection {
                    start_row,
                    start_col,
                    end_row,
                    end_col,
                    reflow,
                    shape,
                } => Some(emulator.extract_selection_text_since(
                    reflow, start_row, start_col, end_row, end_col, shape,
                )),
                _ => None,
            })
            .collect();
        assert_eq!(copies, ["o".repeat(95)]);
    }
}

/// A pane paints its own background wherever the window behind it is another
/// colour, whatever theme each of them has.
#[cfg(test)]
mod pane_window_fill_tests {
    use super::*;
    use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};
    use crate::gui::test_support::ShowHarness;
    use freminal_common::colors::{ColorPalette, DynamicColorOverrides};
    use freminal_common::themes::{CATPPUCCIN_LATTE, CATPPUCCIN_MOCHA, ThemePalette};

    /// `snap` as the PTY thread publishes it after its theme became `theme`:
    /// the same content with that theme's colours.
    fn themed(snap: &TerminalSnapshot, theme: &'static ThemePalette) -> TerminalSnapshot {
        let mut themed = snap.clone();
        themed.theme = theme.into();
        themed.resolved_colors = Arc::new(ResolvedColors::resolve(
            theme,
            &ColorPalette::default(),
            &DynamicColorOverrides::default(),
        ));
        themed
    }

    fn window_of(theme: &ThemePalette, opacity: f32) -> WindowFill {
        WindowFill {
            color: theme.background,
            opacity,
        }
    }

    /// The base fill the last full rebuild left for the paint callback.
    fn base_fill(harness: &ShowHarness) -> Option<[f32; 3]> {
        harness.render_state.lock().unwrap().base_fill
    }

    fn fill_of(theme: &ThemePalette) -> [f32; 3] {
        <[u8; 3]>::from(theme.background).map(|channel| f32::from(channel) / 255.0)
    }

    fn assert_damages_the_pane_only(harness: &ShowHarness) {
        let terminal_rect = harness.cache.pointer_report_inputs.terminal_rect;
        let pane = PaneDamageRect::from_cursor_cells(
            terminal_rect.min.x,
            terminal_rect.min.y,
            harness.framebuffer_height_px(),
            &[(0.0, 0.0, terminal_rect.width(), terminal_rect.height())],
        )
        .expect("the pane lies inside the framebuffer");
        assert_eq!(
            harness.cache.last_frame_cursor_damage,
            PaneFrameDamage::Region(vec![pane])
        );
    }

    /// The window changes theme a frame or more before the pane's snapshot
    /// does: the pane keeps its old background meanwhile, and leaves no fill
    /// behind once the snapshot has the new one.
    #[test]
    fn a_window_theme_change_ahead_of_the_snapshot_leaves_no_stale_fill() {
        let mut harness = ShowHarness::new();
        let old = harness.feed(b"text");
        harness.show_frame(&old, Vec::new());
        assert_eq!(base_fill(&harness), None, "premise: the pane matches");

        harness.window_fill = window_of(&CATPPUCCIN_LATTE, 1.0);
        harness.show_frame(&old, Vec::new());

        assert_eq!(base_fill(&harness), Some(fill_of(&CATPPUCCIN_MOCHA)));
        assert_damages_the_pane_only(&harness);

        harness.show_frame(&old, Vec::new());
        assert_eq!(
            harness.cache.last_frame_cursor_damage,
            PaneFrameDamage::Unchanged,
            "an unchanged window fill damages nothing"
        );

        let new = themed(&old, &CATPPUCCIN_LATTE);
        harness.show_frame(&new, Vec::new());

        assert_eq!(base_fill(&harness), None);
        assert_damages_the_pane_only(&harness);
    }

    /// The pane's opacity follows the window fill too.
    #[test]
    fn the_base_fill_is_drawn_at_the_window_opacity() {
        let mut harness = ShowHarness::new();
        harness.window_fill = window_of(&CATPPUCCIN_LATTE, 0.5);
        let snap = harness.feed(b"text");

        harness.show_frame(&snap, Vec::new());

        assert_eq!(base_fill(&harness), Some(fill_of(&CATPPUCCIN_MOCHA)));
        let opacity = harness.render_state.lock().unwrap().bg_opacity;
        assert_eq!(opacity.to_bits(), 0.5_f32.to_bits());
    }

    /// What the real `show` decides, drawn over the window fill and read back.
    #[cfg(all(target_os = "linux", feature = "gl-pixel"))]
    mod pixels {
        use super::*;
        use crate::gui::renderer::headless::{CursorPresence, SyntheticFrame};
        use crate::gui::renderer::pixel_harness::PanelFill;
        use crate::gui::renderer::pixel_harness::tests::capture_over_panel_or_skip;
        use conv2::ConvUtil;
        use freminal_common::themes::NORD;

        fn byte(unit: f32) -> u8 {
            (unit * 255.0).round().approx_as::<u8>().unwrap()
        }

        /// The premultiplied RGBA8 of `theme`'s background at `percent`.
        fn background_at(theme: &ThemePalette, percent: u8) -> [u8; 4] {
            let (r, g, b) = theme.background;
            let scale =
                |c: u8| u8::try_from((u32::from(c) * u32::from(percent) + 50) / 100).unwrap();
            [scale(r), scale(g), scale(b), scale(255)]
        }

        /// The background pixel of a pane whose theme is `pane`, in a window
        /// whose theme is `window`, or `None` without a GL context.
        fn pane_pixel(
            pane: &'static ThemePalette,
            window: &ThemePalette,
            percent: u8,
        ) -> Option<[u8; 4]> {
            let mut harness = ShowHarness::new();
            harness.window_fill = window_of(window, f32::from(percent) / 100.0);
            let snap = themed(&harness.feed(b""), pane);
            harness.show_frame(&snap, Vec::new());

            let (fill, opacity) = {
                let state = harness.render_state.lock().unwrap();
                (state.base_fill.map(|rgb| rgb.map(byte)), state.bg_opacity)
            };
            let frame = SyntheticFrame::new(20, 6)
                .with_cursor(CursorPresence::Hidden)
                .with_opacity_percent((opacity * 100.0).round().approx_as::<u8>().unwrap())
                .with_base_fill(fill);
            let panel = PanelFill {
                rgb: window.background,
                opacity_percent: percent,
            };
            let captured = capture_over_panel_or_skip(&frame, panel, "pane-window-fill")?;
            Some(captured.pixel(1, 1).expect("pixel inside the frame"))
        }

        #[test]
        fn panes_of_different_themes_over_one_window_fill_each_show_their_own_background() {
            for window in [&CATPPUCCIN_MOCHA, &CATPPUCCIN_LATTE] {
                for percent in [100, 50] {
                    for pane in [&CATPPUCCIN_MOCHA, &CATPPUCCIN_LATTE, &NORD] {
                        let Some(actual) = pane_pixel(pane, window, percent) else {
                            return;
                        };
                        let expected = background_at(pane, percent);
                        assert!(
                            actual
                                .iter()
                                .zip(expected)
                                .all(|(&a, e)| a.abs_diff(e) <= 1),
                            "{} pane in a {} window at {percent}%: expected {expected:?}, \
                             got {actual:?}",
                            pane.name,
                            window.name
                        );
                    }
                }
            }
        }
    }
}

/// A file dropped on a pane is input meant for the program: it is typed into a
/// running pane and closes a held one, which receives nothing.
#[cfg(test)]
mod file_drop_gate_tests {
    use super::*;
    use crate::gui::panes::PaneLife;

    /// A dropped file that only has a path, as a native integration reports one.
    #[derive(Debug)]
    struct DroppedPath(std::path::PathBuf);

    impl egui::DroppedFile for DroppedPath {
        fn path(&self) -> &std::path::Path {
            &self.0
        }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            Err(String::from("not readable in tests"))
        }
    }

    /// Drop one file on a terminal area under the pointer and run
    /// `handle_file_drop` for a pane in `life`; return what the pane's PTY
    /// thread was sent and the pane's life afterwards.
    fn drop_file_on_pane(life: PaneLife) -> (Vec<InputEvent>, PaneLife) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut life = life;
        let terminal_rect = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0));

        let mut input = egui::RawInput::default();
        input
            .events
            .push(egui::Event::PointerMoved(egui::pos2(50.0, 50.0)));
        input
            .dropped_files
            .push(std::sync::Arc::new(DroppedPath(std::path::PathBuf::from(
                "/tmp/a file.txt",
            ))));
        let ctx = egui::Context::default();
        let output = ctx.run_ui(input, |ui| {
            handle_file_drop(ui, terminal_rect, &tx, &mut life);
        });
        output.drop_without_applying_deltas();

        (rx.try_iter().collect(), life)
    }

    #[test]
    fn a_dropped_file_is_typed_into_a_running_pane() {
        let (sent, life) = drop_file_on_pane(PaneLife::Running);
        assert!(
            matches!(sent.as_slice(), [InputEvent::Key(b)] if !b.is_empty()),
            "the escaped path is sent: {sent:?}"
        );
        assert_eq!(life, PaneLife::Running);
    }

    #[test]
    fn a_dropped_file_closes_a_held_pane_and_sends_nothing() {
        let (sent, life) = drop_file_on_pane(PaneLife::Held);
        assert!(sent.is_empty(), "nothing is sent: {sent:?}");
        assert_eq!(life, PaneLife::CloseRequested);
    }

    #[test]
    fn the_hover_label_is_in_the_typeface_of_the_chrome_style() {
        use freminal_common::gui_theme::StyleProfile;

        for (profile, family) in [
            (StyleProfile::Modern, egui::FontFamily::Proportional),
            (StyleProfile::Retro, egui::FontFamily::Monospace),
        ] {
            let ctx = egui::Context::default();
            ctx.all_styles_mut(|style| {
                crate::gui::chrome_style::apply_chrome_spacing(style, &profile.defaults());
            });
            let (tx, _rx) = crossbeam_channel::unbounded();
            let mut life = PaneLife::Running;
            let area = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0));
            let input = egui::RawInput {
                events: vec![egui::Event::PointerMoved(area.center())],
                hovered_files: vec![egui::HoveredFile::default()],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                handle_file_drop(ui, area, &tx, &mut life);
            });
            let families: Vec<_> = std::mem::take(&mut output.shapes)
                .into_iter()
                .filter_map(|clipped| match clipped.shape {
                    egui::Shape::Text(text) => Some(text),
                    _ => None,
                })
                .filter(|text| text.galley.text() == "Drop files here")
                .map(|text| text.galley.job.sections[0].format.font_id.family.clone())
                .collect();
            output.drop_without_applying_deltas();
            assert_eq!(families, [family], "{profile:?}");
        }
    }

    /// The prompt's text is read over whatever the program drew, so it has to
    /// be on an opaque fill of its own.
    #[test]
    fn the_hover_label_is_on_an_opaque_card_in_the_themes_colours() {
        use crate::gui::chrome_style::build_visuals;
        use crate::gui::colors::rgb_to_color32;
        use freminal_common::gui_theme::StyleProfile;
        use freminal_common::themes::{CATPPUCCIN_LATTE, CATPPUCCIN_MOCHA};

        fn fills(shape: egui::Shape, into: &mut Vec<Color32>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.into_iter().for_each(|s| fills(s, into)),
                egui::Shape::Rect(rect) => into.push(rect.fill),
                _ => {}
            }
        }

        for theme in [&CATPPUCCIN_MOCHA, &CATPPUCCIN_LATTE] {
            let ctx = egui::Context::default();
            ctx.all_styles_mut(|style| {
                style.visuals = build_visuals(&StyleProfile::Modern.defaults(), theme, 0.3);
            });
            let (tx, _rx) = crossbeam_channel::unbounded();
            let mut life = PaneLife::Running;
            let area = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0));
            let input = egui::RawInput {
                events: vec![egui::Event::PointerMoved(area.center())],
                hovered_files: vec![egui::HoveredFile::default()],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                handle_file_drop(ui, area, &tx, &mut life);
            });
            let mut drawn = Vec::new();
            for clipped in std::mem::take(&mut output.shapes) {
                fills(clipped.shape, &mut drawn);
            }
            output.drop_without_applying_deltas();
            let card = rgb_to_color32(theme.background);
            assert_eq!(drawn.last(), Some(&card), "{}: {drawn:?}", theme.slug);
        }
    }
}

/// The shaping cache's content keys, built the way `show` builds them, against
/// a real emulator.
///
/// A key stands in for hashing a line's characters, so the one thing that must
/// never happen is two lines with the same key holding different content. These
/// tests drive the public emulator path through edits, identical rewrites,
/// scrolls, folds, reflows, screen switches and font and ligature changes, and
/// check both that rule and that the keyed lookup produces exactly what the
/// hash-only lookup does.
#[cfg(test)]
mod keyed_shaping_tests {
    use super::*;
    use crate::gui::font_manager::FontManager;
    use crate::gui::ligature_shaping::LigatureShaping;
    use crate::gui::shaping::{ShapingCache, VisibleContent};
    use crate::gui::test_support::test_font_manager;
    use freminal_common::buffer_states::cluster_table::ClusterLookup;
    use freminal_terminal_emulator::interface::TerminalEmulator;
    use std::collections::HashMap;

    /// One thing that happens to the pane between two frames.
    enum Step {
        /// The program writes these bytes.
        Feed(Vec<u8>),
        /// The window changes size, which reflows.
        Resize(usize, usize),
        /// The user scrolls back `offset` rows with `extra` fold rows above.
        Scroll { offset: usize, extra: usize },
        /// The font changes: every cached line is dropped and the cell size
        /// changes.
        FontChange,
        /// The ligature setting changes: every cached line is dropped.
        Ligatures(LigatureShaping),
    }

    /// What a line renders as, for every input the shaping cache hashes: each
    /// character with its width and format, and the line width attribute.
    fn fingerprints(snap: &TerminalSnapshot) -> Vec<String> {
        let mut lines = Vec::new();
        let mut parts: Vec<String> = Vec::new();
        let mut line_index = 0;
        for (i, ch) in snap.visible_chars.iter().enumerate() {
            if matches!(ch, TChar::NewLine) {
                parts.push(format!("{:?}", snap.visible_line_widths.get(line_index)));
                lines.push(std::mem::take(&mut parts).join(""));
                line_index += 1;
                continue;
            }
            let text = match ch {
                TChar::Cluster(id) => format!("{:?}", snap.clusters.cluster_str(*id)),
                other => format!("{other:?}"),
            };
            let format = snap
                .visible_tags
                .iter()
                .find(|tag| tag.start <= i && i < tag.end)
                .map(|tag| {
                    format!(
                        "{:?}{:?}{:?}{:?}{:?}",
                        tag.colors,
                        tag.attributes.font_weight(),
                        tag.attributes.decorations(),
                        tag.url,
                        tag.attributes.blink()
                    )
                });
            parts.push(format!("[{text}|{}|{format:?}]", snap.visible_widths[i]));
        }
        parts.push(format!("{:?}", snap.visible_line_widths.get(line_index)));
        lines.push(parts.join(""));
        lines
    }

    /// A pane under test: an emulator and two shaping caches fed the same
    /// frames, one keyed as `show` keys it and one that hashes every line.
    struct Scene {
        emulator: TerminalEmulator,
        font_manager: FontManager,
        cell_w: f32,
        ligatures: LigatureShaping,
        keyed: ShapingCache,
        hashed: ShapingCache,
        /// What each `(row number, epoch)` key has been seen to hold.
        seen: HashMap<(u64, u64), String>,
    }

    impl Scene {
        fn new() -> Self {
            let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
            emulator.handle_resize_event(40, 8, 8, 16);
            let font_manager = test_font_manager();
            let cell_w = conv2::ConvUtil::approx_as::<f32>(font_manager.cell_width()).unwrap();
            Self {
                emulator,
                font_manager,
                cell_w,
                ligatures: LigatureShaping::Disabled,
                keyed: ShapingCache::new(),
                hashed: ShapingCache::new(),
                seen: HashMap::new(),
            }
        }

        /// Apply `step`, then shape the pane's frame both ways and check them.
        fn run(&mut self, step: Step, label: &str) {
            match step {
                Step::Feed(bytes) => self.emulator.handle_incoming_data(&bytes),
                Step::Resize(width, height) => {
                    self.emulator.handle_resize_event(width, height, 8, 16);
                }
                Step::Scroll { offset, extra } => {
                    self.emulator.set_requested_scroll_window(offset, extra);
                }
                Step::FontChange => {
                    self.keyed.clear();
                    self.hashed.clear();
                    self.cell_w += 1.0;
                }
                Step::Ligatures(ligatures) => {
                    self.keyed.clear();
                    self.hashed.clear();
                    self.ligatures = ligatures;
                }
            }
            let snap = self.emulator.build_snapshot();
            let layout = FoldLayout::new(&snap, &std::collections::HashSet::new());

            let keys = layout.row_keys(&snap);
            let first_row = snap.row_number_at(layout.flat_window_start).get();
            let content = fingerprints(&snap);
            assert_eq!(
                content.len(),
                snap.row_epochs.len(),
                "{label}: one epoch per line"
            );
            for (i, (line, &epoch)) in content.iter().zip(snap.row_epochs.iter()).enumerate() {
                let key = (first_row + u64::try_from(i).unwrap(), epoch);
                let previous = self.seen.insert(key, line.clone());
                if let Some(previous) = previous {
                    assert_eq!(
                        previous, *line,
                        "{label}: line {i} kept key {key:?} but its content changed"
                    );
                }
            }

            let keyed = self.keyed.shape_visible(
                &VisibleContent {
                    chars: &snap.visible_chars,
                    widths: &snap.visible_widths,
                    tags: &snap.visible_tags,
                    clusters: &snap.clusters,
                    term_width: snap.term_width,
                    line_widths: &snap.visible_line_widths,
                    row_keys: keys,
                },
                &mut self.font_manager,
                self.cell_w,
                self.ligatures,
            );
            let hashed = self.hashed.shape_visible(
                &VisibleContent {
                    chars: &snap.visible_chars,
                    widths: &snap.visible_widths,
                    tags: &snap.visible_tags,
                    clusters: &snap.clusters,
                    term_width: snap.term_width,
                    line_widths: &snap.visible_line_widths,
                    row_keys: VisibleRowKeys::none(),
                },
                &mut self.font_manager,
                self.cell_w,
                self.ligatures,
            );
            assert_eq!(
                format!("{keyed:?}"),
                format!("{hashed:?}"),
                "{label}: the keyed lookup shaped something the hash lookup did not"
            );
        }
    }

    fn lines(from: usize, to: usize) -> Step {
        let mut text = Vec::new();
        for n in from..to {
            text.extend_from_slice(format!("line {n:03} the quick brown fox\r\n").as_bytes());
        }
        Step::Feed(text)
    }

    fn feed(bytes: &str) -> Step {
        Step::Feed(bytes.as_bytes().to_vec())
    }

    #[test]
    fn a_key_never_names_two_contents_and_the_keyed_path_matches_the_hash_path() {
        let mut scene = Scene::new();
        scene.run(lines(0, 30), "fill and scroll");
        scene.run(feed("\x1b[3;1H\x1b[1mBOLD\x1b[0m"), "bold edit");
        scene.run(feed("\x1b[3;1H\x1b[1mBOLD\x1b[0m"), "identical rewrite");
        scene.run(feed("\x1b[5;1HX\x1b[31mred\x1b[0m"), "colour edit");
        scene.run(feed("\x1b[2;1H\x1b#6dbl"), "double width line");
        scene.run(
            feed("\x1b[4;1He\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{4e2d}"),
            "cluster and wide cell",
        );
        scene.run(
            Step::Scroll {
                offset: 5,
                extra: 0,
            },
            "scrolled back",
        );
        scene.run(
            Step::Scroll {
                offset: 3,
                extra: 2,
            },
            "scrolled back with fold rows",
        );
        scene.run(lines(30, 40), "output while scrolled back");
        scene.run(Step::Resize(20, 8), "narrower reflow");
        scene.run(Step::Resize(60, 10), "wider reflow");
        scene.run(
            feed("\x1b[?1049halt screen\x1b[2;1Hrow two"),
            "alternate screen",
        );
        scene.run(feed("\x1b[?1049l"), "back to primary");
        scene.run(feed("\x1b[2J"), "erase display");
        scene.run(Step::FontChange, "font change");
        scene.run(lines(40, 45), "after the font change");
        scene.run(Step::Ligatures(LigatureShaping::Enabled), "ligatures on");
        scene.run(feed("a -> b => c != d\r\n"), "ligature text");
        scene.run(lines(45, 70), "scroll with ligatures");
        scene.run(feed("\x1b[1;1H\x1b[0K"), "erase to end of line");

        let stats = scene.keyed.stats();
        assert!(
            stats.keyed_hits > 0,
            "the keyed lookup never took the keyed path: {stats:?}"
        );
        assert_eq!(
            scene.hashed.stats().keyed_hits,
            0,
            "the hash-only lookup has no keys to hit"
        );
    }

    #[test]
    fn an_identical_rewrite_keeps_every_key_and_is_all_keyed_hits() {
        let mut scene = Scene::new();
        scene.run(lines(0, 5), "fill");
        scene.run(feed("\x1b[3;1Hline 002 the quick brown fox"), "rewrite");
        scene.keyed.reset_stats();
        scene.run(
            feed("\x1b[3;1Hline 002 the quick brown fox"),
            "rewrite again",
        );
        let stats = scene.keyed.stats();
        assert_eq!(stats.misses, 0, "{stats:?}");
        assert_eq!(stats.hits, stats.keyed_hits, "{stats:?}");
        assert!(stats.keyed_hits > 0, "{stats:?}");
    }

    #[test]
    fn an_edit_changes_the_edited_rows_key_and_no_other() {
        let mut scene = Scene::new();
        scene.run(lines(0, 5), "fill");
        let before = scene.emulator.build_snapshot();
        scene.run(feed("\x1b[3;1HZ"), "edit one row");
        let after = scene.emulator.build_snapshot();
        let changed: Vec<usize> = before
            .row_epochs
            .iter()
            .zip(after.row_epochs.iter())
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(row, _)| row)
            .collect();
        assert_eq!(changed, vec![2], "only the edited row takes a new epoch");
    }
}

mod atlas_shortfall;
#[cfg(feature = "frame-profiling")]
mod pane_diagnostics;
use atlas_shortfall::{
    AtlasShortfall, LeftOutRow, LeftOutRows, RENDERED_NOTHING_EPOCH, RebuildCause, RetryMarks,
    ShortfallResponse,
};

#[cfg(test)]
mod atlas_gpu_texture_tests;

#[cfg(test)]
mod atlas_shortfall_rebuild_tests;

#[cfg(test)]
mod pending_history_image_tests {
    use freminal_terminal_emulator::interface::TerminalEmulator;

    use super::{FoldLayout, build_pane_image_verts};
    /// Floats per image vertex: position, then texture coordinate.
    const IMG_VERTEX_FLOATS: usize = 4;

    /// The x of the rightmost vertex drawn, and how many vertices there are,
    /// for the view at the top of the history.
    fn rightmost(emulator: &mut TerminalEmulator) -> (f32, usize) {
        emulator.set_requested_scroll_offset(usize::MAX);
        let snap = emulator.build_snapshot();
        let layout = FoldLayout::new(&snap, &std::collections::HashSet::new());
        let mut verts = Vec::new();
        let mut draw_order = Vec::new();
        let _ = build_pane_image_verts(&snap, &layout, (8, 16), &mut verts, &mut draw_order);
        let max = verts
            .as_chunks::<IMG_VERTEX_FLOATS>()
            .0
            .iter()
            .map(|vertex| vertex[0])
            .fold(0.0_f32, f32::max);
        (max, verts.len() / IMG_VERTEX_FLOATS)
    }

    #[test]
    fn images_and_placeholders_on_wider_history_rows_stop_at_the_pane_edge() {
        // A placement 90 columns wide, and 20 placeholder cells from column 70.
        let placement = "\x1b_Ga=T,f=24,s=1,v=1,c=90,r=1,q=2,C=1;AAAA\x1b\\".to_owned();
        let placeholders = format!(
            "\x1b_Ga=T,f=24,s=1,v=1,c=20,r=1,i=42,U=1,q=2;AAAA\x1b\\\
             \x1b[71G\x1b[38;5;42m{}\x1b[39m",
            "\u{10EEEE}".repeat(20)
        );
        for (kind, content) in [("placement", placement), ("placeholders", placeholders)] {
            let (mut emulator, replies) = TerminalEmulator::new_headless(None);
            drop(replies);
            emulator.handle_resize_event(100, 6, 8, 16);
            emulator.handle_incoming_data(b"\x1b[?40h");
            emulator.handle_incoming_data(content.as_bytes());
            emulator.handle_incoming_data("\r\n".repeat(10).as_bytes());
            let (wide, drawn) = rightmost(&mut emulator);
            assert!(drawn > 0 && wide > 640.0, "{kind} setup: {wide}");

            emulator.handle_incoming_data(b"\x1b[?3l");

            let (narrow, drawn) = rightmost(&mut emulator);
            assert!(drawn > 0, "{kind}");
            assert!((narrow - 640.0).abs() < 0.5, "{kind}: {narrow}");
        }
    }
}
