// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Per-pane, per-frame dirty-tracking decision extracted from `show`.
//!
//! [`evaluate_frame_dirty_state`] decides, for one pane in one frame, which
//! vertex-rebuild path [`FreminalTerminalWidget::show`](super::widget::FreminalTerminalWidget::show)
//! should take: the cheap cursor-only patch, or a re-evaluation of the full
//! rebuild triggers. It lives in its own module because leaving it in `widget.rs` made that
//! file the largest GUI file by a wide margin. Everything is `pub(super)`
//! so `widget.rs` can still call into this sibling module.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use conv2::ConvUtil;
use egui::Rect;
use freminal_common::buffer_states::fonts::FontDecorationFlags;
use freminal_common::colors::{ColorSetting, CursorColors};
use freminal_terminal_emulator::io::SelectionShape;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use crate::gui::colors::{cursor_f, rgb_to_f32};
use crate::gui::renderer::extra_cursor_look::ExtraCursorCover;
use crate::gui::renderer::gpu::WindowFill;
use crate::gui::renderer::vertex::{ListedBackgrounds, cell_effective_bg_undimmed};
use crate::gui::renderer::{
    CursorBlinkPhase, CursorBlockExtent, CursorDrawParams, CursorImageColors, CursorVertRange,
    ExtraCursorTextColor, ExtraCursorTextRun, cell_effective_fg, cursor_appearance_is_drawn,
    snapshot_cursor_block,
};
use crate::gui::view_state::{ImageAnimationTick, LogicalCell, ViewState};

use super::cursor_appearance::{CursorAppearance, CursorFocus};
use super::widget::{
    FoldLayout, PaneRenderCache, RenderState, compute_command_block_hover_rows,
    image_pixels_changed,
};

#[doc(hidden)]
pub mod dirty_bench;
pub(super) mod extra_cursors;

use extra_cursors::{RowCellColors, TextOverrideChange, extra_cursors_changed};

/// Per-`*_changed` dirty-tracking observations computed once per frame by
/// [`evaluate_frame_dirty_state`].
///
/// Each field is an independent, simultaneously-observable signal — more
/// than one commonly fires together in the same frame (e.g. a fold toggle
/// alongside a selection change) — so per `freminal-state-representation`'s
/// exemption for independent simultaneous signals these stay plain `bool`
/// fields rather than becoming a single enum. Only the *derived*
/// vertex-rebuild decision ([`VertexRebuild`]) is an enum, because that
/// value selects between mutually-exclusive code paths.
// Bools are independent, simultaneously-observable dirty-tracking signals
// (the `freminal-state-representation` exemption for independent
// simultaneous signals) — not a state machine, so an enum would add noise
// without improving clarity.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy)]
pub(super) struct FrameDirtyObservations {
    /// Whether the rendered text content, theme, dimensions, or fold layout
    /// changed since the last full rebuild.
    pub(super) content_changed: bool,
    /// Whether the normalised selection changed since the last full rebuild.
    pub(super) selection_changed: bool,
    /// Whether the search match count or current-match index changed since
    /// the last full rebuild.
    pub(super) search_changed: bool,
    /// Whether the command-block gutter hover-tint range changed since the
    /// last full rebuild.
    pub(super) hover_changed: bool,
    /// Whether any visible animated image advanced to a new frame this tick.
    pub(super) image_frame_changed: bool,
    /// Whether any visible image's selected-frame pixel buffer was mutated
    /// in place since the last full rebuild (e.g. a Kitty `a=c` animation
    /// compose) without any accompanying cell or `run_mode` change.
    pub(super) image_pixels_changed: bool,
    /// Whether a visible palette-indexed image was uploaded under cursor
    /// colours that are no longer the pane's. False whenever no visible image
    /// is palette-indexed, so a pane without one keeps its cursor-only path.
    pub(super) indexed_image_colors_changed: bool,
    /// Whether text-blink visibility (slow or fast phase) changed since the
    /// last full rebuild.
    pub(super) text_blink_changed: bool,
    /// Whether the text any cursor recolours (an extra cursor's, or the main
    /// cursor's `cursor_text`) differs from what the foreground on screen was
    /// built with.
    pub(super) text_overrides_changed: bool,
}

/// Which vertex-rebuild path [`FreminalTerminalWidget::show`] should take
/// this frame, as decided by [`evaluate_frame_dirty_state`].
///
/// This is a switch on *what check runs next*, not a full description of
/// what ultimately happens: `CursorOnly` fully determines the frame (patch
/// the cursor quad, nothing else). `ReevaluateFullRebuild` means the cheap
/// fast path does not apply — the caller must independently check
/// [`FrameDirtyObservations`] (and whether the decoration buffer is empty)
/// to decide between a full vertex rebuild and reusing the previous frame's
/// GPU buffers completely unchanged. Preserving this shape (rather than
/// collapsing to a `CursorOnly`/`Full` binary) matters: not every
/// non-cursor-only frame triggers a full rebuild — the common steady-state
/// frame (nothing changed at all) takes neither branch.
///
/// [`Self::Bounded`] means **"full vertex rebuild, bounded
/// damage"**, not a bounded rebuild: the caller still runs the exact same
/// full-rebuild code as [`Self::ReevaluateFullRebuild`] (`upload_verts`
/// stays a whole-buffer write because no instance buffer has a fixed
/// per-row stride; a fixed-stride relayout was measured and refuted,
/// see `Documents/DESIGN_DECISIONS.md`, "Performance Parity and the
/// `RowStore`"), but it may report
/// [`crate::gui::renderer::PaneFrameDamage::Region`] instead of `Full` for
/// the frame's damage, because the caller already knows content changed
/// only within a known set of rows and no other full-repaint-forcing
/// trigger fired. This variant is not called `Rows` because the damage bound
/// no longer comes only from rows (`selection_changed`, `hover_changed` and
/// `search_changed` contribute too). This is produced when the content change is
/// attributable *purely* to some combination of [`ChangedRows::Rows`],
/// `selection_changed`, `hover_changed`, and `search_changed` — including
/// [`ChangedRows::None`] with only a selection, hover, and/or search change
/// and no row change at all. `ChangedRows::All`, `theme_changed`,
/// `resolved_colors_changed`, `screen_inversion_changed`, `dims_changed`, `folds_changed`, and every other independently-global
/// trigger (`text_blink_changed`, `image_frame_changed`,
/// `image_pixels_changed`, `indexed_image_colors_changed`) still yield [`Self::ReevaluateFullRebuild`]
/// (the exhaustive audit of genuinely-global triggers in
/// `Documents/DESIGN_DECISIONS.md`, "Damage Model"; image pixel mutation
/// has no known row extent and must stay unbounded until one exists).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VertexRebuild {
    /// Patch just the cursor quad in the existing decoration buffer
    /// ([`build_cursor_verts_only`]) — no re-shaping, no full rebuild.
    CursorOnly,
    /// Not the cursor-only fast path; content changed, but the change is
    /// provably bounded — to the window rows named by
    /// [`DirtyTrackingOutcome::changed_rows`], to the
    /// current/previous selection's screen-row span, to
    /// the current/previous command-block hover span, or
    /// any combination of the three — and no other full-repaint trigger
    /// fired. The caller runs the exact same full rebuild as
    /// [`Self::ReevaluateFullRebuild`] but may report a bounded
    /// [`crate::gui::renderer::PaneFrameDamage::Region`] for it instead of
    /// `Full`. Carries no payload of its own — deliberately, so this enum
    /// stays `Copy` — the changed-row list lives on the outcome and the
    /// selection/hover spans live on the render cache, precisely so this
    /// decision and any other reader can see them without a second copy.
    Bounded,
    /// Not the cursor-only fast path; the full-rebuild trigger flags must
    /// still be checked by the caller.
    ReevaluateFullRebuild,
}

/// Which window rows differ from the last full vertex rebuild's rendered
/// content, as computed by [`diff_row_epochs`].
///
/// The asymmetry that governs every branch of this type (and of
/// [`diff_row_epochs`]) is deliberate: **over-reporting costs one needless
/// repaint of a row that did not actually change; under-reporting is
/// silent visual corruption** (a stale glyph left on screen with no event
/// left to correct it). Every conservative branch — recorded here as
/// [`Self::All`] — is chosen on that basis rather than by guessing.
///
/// This is a named type per `freminal-state-representation` rather than a
/// bare `Vec<usize>`: `None` and `All` are not degenerate lists, they are
/// distinct answers to "what changed" that a caller must not confuse with
/// "exactly zero/all rows, coincidentally".
///
/// [`Self::any`] is consumed to fold this into `content_changed`.
/// [`Self::Rows`] (or [`Self::None`] alongside a selection, hover, and/or
/// search change) is also consumed
/// directly, via [`DirtyTrackingOutcome::changed_rows`]: when
/// the only content trigger this frame is [`Self::Rows`] and/or
/// `selection_changed` and/or `hover_changed` and/or `search_changed`,
/// [`evaluate_frame_dirty_state`] selects [`VertexRebuild::Bounded`], and
/// the caller reads `changed_rows` off the same outcome to build a bounded
/// [`crate::gui::renderer::PaneFrameDamage::Region`] instead of `Full`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ChangedRows {
    /// No row's rendered content differs from the last full rebuild.
    None,
    /// Exactly these window-row indices differ from the last full rebuild.
    /// Ascending order, no duplicates.
    Rows(Vec<usize>),
    /// Treat the whole pane as changed. Reached when there is no
    /// previous-epoch baseline to diff against (the first-ever rebuild, or
    /// `PaneRenderCache::invalidate_content` cleared it), or when the epoch
    /// vector's length no longer matches this frame's window (the visible
    /// row count changed) — in both cases a per-row diff is not meaningful,
    /// so the conservative whole-pane answer is returned instead of
    /// guessing at a partial one.
    All,
}

impl ChangedRows {
    /// Whether any row changed at all — `true` for a non-empty
    /// [`Self::Rows`] (by construction, see [`diff_row_epochs`]) and for
    /// [`Self::All`].
    pub(super) const fn any(&self) -> bool {
        !matches!(self, Self::None)
    }

    /// The literal changed-row count for a [`VertexRebuild::Bounded`]
    /// frame, as recorded by the live render-work profiler:
    /// [`Self::Rows`]'s length, or `0` for [`Self::None`] (a
    /// selection/hover/search-only bounded frame with no row-epoch change
    /// at all — see `crate::gui::renderer::profiling::RenderWorkClass::Bounded`'s
    /// zero-bucket doc, which keeps that case distinct from
    /// `RenderWorkClass::Reuse` precisely because it still took the
    /// bounded path).
    ///
    /// [`Self::All`] means "treat the whole pane as changed", so it must
    /// never be bucketed as the *zero* changed-row bucket -- that would
    /// record the largest possible rebuild as the smallest. It never reaches
    /// this call site in practice (`evaluate_frame_dirty_state`'s
    /// `bounded_change` provably excludes it before [`VertexRebuild::Bounded`]
    /// is ever selected), so debug builds assert that; release builds map it
    /// to `usize::MAX`, which lands in the largest histogram bucket
    /// (`ChangedRowBucket::MoreThanSixtyFour`) instead of corrupting the
    /// zero bucket. A wrong profiling count is a cosmetic defect in a
    /// `#[cfg(feature = "frame-profiling")]` diagnostic, not a rendering
    /// correctness bug, so release does not panic.
    ///
    /// Feature-gated (its only caller, `widget.rs`'s live-profiling call
    /// site, is) rather than left compiled-but-unused in a default build.
    #[cfg(feature = "frame-profiling")]
    pub(super) const fn bounded_row_count(&self) -> usize {
        debug_assert!(
            !matches!(self, Self::All),
            "ChangedRows::All must not reach a Bounded rebuild"
        );
        match self {
            Self::Rows(rows) => rows.len(),
            Self::None => 0,
            Self::All => usize::MAX,
        }
    }
}

/// Compare this frame's per-row content epochs against the epochs recorded
/// at the last full vertex rebuild, producing the minimal set of window
/// rows whose rendered content actually changed.
///
/// See [`ChangedRows`] for the asymmetry that governs the conservative
/// branches below: over-reporting is cheap (one needless repaint),
/// under-reporting is a correctness bug (silent visual corruption), so
/// every branch that cannot prove "these specific rows" falls back to
/// [`ChangedRows::All`] rather than guessing.
fn diff_row_epochs(previous: Option<&Arc<[u64]>>, current: &Arc<[u64]>) -> ChangedRows {
    let Some(previous) = previous else {
        // No baseline recorded yet: the first-ever rebuild, or
        // `invalidate_content` cleared it. There is nothing to diff
        // against, so treat everything as changed rather than assuming
        // "nothing changed".
        return ChangedRows::All;
    };
    if previous.len() != current.len() {
        // The window's row count no longer matches the baseline (a resize
        // or a fold-layout change altered the flattened window height).
        // `dims_changed`/`folds_changed` already force a full rebuild in
        // this case in practice, but this keeps the function correct
        // standalone rather than relying on that coincidence.
        return ChangedRows::All;
    }
    let changed: Vec<usize> = previous
        .iter()
        .zip(current.iter())
        .enumerate()
        .filter_map(|(i, (prev, cur))| (prev != cur).then_some(i))
        .collect();
    if changed.is_empty() {
        ChangedRows::None
    } else {
        ChangedRows::Rows(changed)
    }
}

/// Everything [`evaluate_frame_dirty_state`] computes that the rest of
/// [`FreminalTerminalWidget::show`] needs afterward: the selected
/// vertex-rebuild path, the individual damage observations, and the derived
/// cursor/selection/search/image state shared by the cursor-only and
/// full-rebuild branches (and, for a few fields, by the post-branch
/// animation bookkeeping that runs after both).
pub(super) struct DirtyTrackingOutcome {
    /// Which vertex-rebuild path to take this frame.
    pub(super) rebuild: VertexRebuild,
    /// The individual `*_changed` observations the decision was derived
    /// from.
    pub(super) observations: FrameDirtyObservations,
    /// Exactly which window rows differ from the last full vertex rebuild,
    /// as computed by [`diff_row_epochs`]. `observations.content_changed`
    /// collapses this (and the theme/dims/folds triggers) to a `bool`; this
    /// field keeps the row-level detail so the caller can build
    /// [`crate::gui::renderer::PaneFrameDamage::Region`] from it instead of
    /// forcing a full-pane repaint for a bounded set of changed rows.
    ///
    /// This is [`ChangedRows::Rows`] or [`ChangedRows::None`]
    /// (the latter when a selection-only and/or hover-only change
    /// is the sole trigger) whenever [`Self::rebuild`]
    /// is [`VertexRebuild::Bounded`] — that variant is selected below
    /// precisely because this field is one of those two shapes and no
    /// other full-repaint trigger fired — so the caller may read it
    /// unconditionally in that branch, alongside the selection's and
    /// hover's screen-row spans, to build the damage union.
    pub(super) changed_rows: ChangedRows,
    /// The normalised selection for this frame (stable logical rows), after
    /// eviction clamping and the content-change auto-clear rule have been
    /// applied.
    pub(super) current_selection: Option<(LogicalCell, LogicalCell)>,
    /// The selection translated into snapshot-row space, clamped to the
    /// flattened window, for the renderer.
    pub(super) screen_selection: Option<(usize, usize, usize, usize)>,
    /// Fingerprint of this frame's search-highlight state (cached for next
    /// frame's comparison). See `SearchState::render_epoch`.
    pub(super) search_epoch: u64,
    /// Command-block gutter hover-tint row range this frame.
    ///
    /// Despite the name inherited from `compute_command_block_hover_rows`'s
    /// doc, this is already **screen**-row space, not rendered-row space:
    /// that function's own final step calls `layout.rendered_to_screen`
    /// before returning, because its result is consumed
    /// directly as an index into the screen-indexed `rendered_shaped_lines`
    /// array at the `widget.rs` call site — the same array `selection`'s
    /// already-screen-space `screen_selection_rendered` indexes. So unlike
    /// selection's `previous_selection` (logical-row space, needing a genuine
    /// per-frame translation and therefore a dedicated screen-space
    /// companion field), this value needs no further conversion to be
    /// unioned into [`build_bounded_damage`]'s row set, and needs no second
    /// field either.
    pub(super) command_block_hover_rows: Option<(usize, usize)>,
    /// Whether blink, position, visibility, color, or trail state changed.
    /// The bounded-damage caller uses this same signal rather than duplicating
    /// the cursor-change predicate.
    pub(super) cursor_state_changed: bool,
    /// The blink phase this frame's cursor is drawn with and that the next
    /// frame diffs against: the caller's raw phase for a
    /// [`CursorFocus::Focused`] cursor, and a constant
    /// [`CursorBlinkPhase::On`] for any other focus (see
    /// [`effective_cursor_blink_phase`]). The caller feeds this into the draw
    /// params and stores it in `PaneRenderCache::previous_cursor_blink_phase`.
    pub(super) cursor_blink_phase: CursorBlinkPhase,
    /// How the cursor is drawn this frame: the caller's resolved appearance
    /// (DECTCEM, echo-off, pane/window focus, style) with fold/off-screen
    /// visibility folded in -- a cursor hidden behind a fold is
    /// [`CursorAppearance::Hidden`].
    pub(super) cursor_appearance: CursorAppearance,
    /// Horizontal scale factor for the cursor quad (`2.0` on a
    /// DECDWL/DECDHL row, `1.0` otherwise).
    pub(super) cursor_x_scale: f32,
    /// Whether the cursor-trail animation is still interpolating; drives a
    /// repaint request after the branch below runs.
    pub(super) cursor_animating: bool,
    /// The text the main cursor recolours this frame (OSC 21 `cursor_text`),
    /// decided after the trail glide advanced: `None` while the cursor glides.
    /// The caller draws the foreground with it and stores it as the next
    /// frame's baseline.
    pub(super) cursor_text: Option<CursorTextRecolour>,
    /// This frame's Kitty animated-image playback tick result.
    pub(super) image_anim_tick: ImageAnimationTick,
}

/// The blink phase a cursor is actually drawn with, given the raw blink-clock
/// phase and the cursor's focus.
///
/// Only a [`CursorFocus::Focused`] cursor honours its blink cycle. Every other
/// appearance is steady (`Hollow`, or `Solid` forced to a steady style by
/// `resolve_cursor_appearance`), so the phase is pinned to
/// [`CursorBlinkPhase::On`]. That pin is what stops a blink flip from
/// registering as a cursor-state change -- and therefore a cursor-only frame
/// and a repaint -- for a cursor that does not blink.
#[must_use]
pub(super) const fn effective_cursor_blink_phase(
    raw: CursorBlinkPhase,
    focus: CursorFocus,
) -> CursorBlinkPhase {
    match focus {
        CursorFocus::Focused => raw,
        CursorFocus::InactivePane | CursorFocus::UnfocusedWindow => CursorBlinkPhase::On,
    }
}

/// The cell extent of a cursor quad that was actually drawn, in physical
/// pixels relative to the terminal viewport's top-left (top-left origin).
///
/// This is the same space [`PaneDamageRect::from_cursor_cells`] takes its
/// `cursor_cells` in. Every cursor shape (block, underline, bar, hollow) is
/// drawn inside this one cell-sized box, so it is the extent a later frame must
/// repaint to erase the cursor, regardless of the shape.
///
/// [`PaneDamageRect::from_cursor_cells`]: crate::gui::renderer::PaneDamageRect::from_cursor_cells
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CursorQuadRect {
    /// Left edge, in physical pixels.
    pub(super) x: f32,
    /// Top edge, in physical pixels.
    pub(super) y: f32,
    /// Width, in physical pixels (the cell width times the row's x scale).
    pub(super) width: f32,
    /// Height, in physical pixels (one cell).
    pub(super) height: f32,
}

impl CursorQuadRect {
    /// The cell extent `params` is drawn in.
    ///
    /// The origin comes from [`CursorDrawParams::pixel_origin`], the same
    /// formula the quad builders anchor their geometry on, so the rect and the
    /// pixels cannot drift apart. The width is scaled by `x_scale` so a
    /// DECDWL/DECDHL row's magnified cursor is fully covered.
    ///
    /// `pane` is the viewport's `(width, height)` in the same pixels. Only
    /// the part of the cursor inside the pane is drawn, so only that part is
    /// damage: a magnified cursor at the right edge or a block reaching below
    /// the last row would otherwise name pixels of the chrome or of the
    /// sibling pane beside it.
    #[must_use]
    pub(super) fn of(
        params: &CursorDrawParams,
        cell_width: u32,
        cell_height: u32,
        pane: (f32, f32),
    ) -> Self {
        let (x, y, width, height) = params.drawn_rect(cell_width, cell_height);
        let (left, top) = (x.max(0.0), y.max(0.0));
        let right = (x + width).min(pane.0);
        let bottom = (y + height).min(pane.1);
        Self {
            x: left,
            y: top,
            width: (right - left).max(0.0),
            height: (bottom - top).max(0.0),
        }
    }

    /// The quad `params` was drawn as, or `None` when the builder emitted no
    /// cursor geometry (`range.len == 0`: hidden, or a blinking cursor in its
    /// off phase).
    ///
    /// "Drawn" is decided by the builder's own output rather than by
    /// re-deriving the appearance and blink predicate, so this can never
    /// disagree with what is in the decoration buffer.
    #[must_use]
    pub(super) fn drawn(
        params: &CursorDrawParams,
        cell_width: u32,
        cell_height: u32,
        range: CursorVertRange,
        pane: (f32, f32),
    ) -> Option<Self> {
        // A lock puts no geometry in the decoration buffer, but it is on screen
        // where the cursor would be, so it is the quad drawn.
        (range.len > 0 || params.appearance == CursorAppearance::Locked)
            .then(|| Self::of(params, cell_width, cell_height, pane))
    }

    /// This rect as the `(x, y, width, height)` tuple
    /// [`PaneDamageRect::from_cursor_cells`] takes.
    ///
    /// [`PaneDamageRect::from_cursor_cells`]: crate::gui::renderer::PaneDamageRect::from_cursor_cells
    #[must_use]
    pub(super) const fn as_damage_cell(self) -> (f32, f32, f32, f32) {
        (self.x, self.y, self.width, self.height)
    }
}

/// The cursor as it was drawn on one frame: every value the *next* frame's
/// cursor-change detection (`cursor_state_changed`) and focus-regain
/// re-anchor (`blink_anchor_action`) compare against.
#[derive(Debug, Clone)]
pub(super) struct DrawnCursor {
    /// The quad on screen after this frame, or `None` when nothing is drawn
    /// (hidden, or blink-off). On a frame that redrew no cursor geometry this
    /// is the previous frame's quad, which is still what is on screen.
    pub(super) quad: Option<CursorQuadRect>,
    /// The effective blink phase ([`DirtyTrackingOutcome::cursor_blink_phase`]).
    pub(super) blink_phase: CursorBlinkPhase,
    /// The pane/window focus the cursor was drawn with.
    pub(super) focus: CursorFocus,
    /// The cursor position in the snapshot.
    pub(super) pos: freminal_common::buffer_states::cursor::CursorPos,
    /// How the cursor was drawn ([`DirtyTrackingOutcome::cursor_appearance`]).
    pub(super) appearance: CursorAppearance,
    /// The cursor and cursor-text colour settings in the snapshot.
    pub(super) colors: CursorColors,
    /// The top-left corner of the cursor's own cell in physical pixels, not
    /// clamped to the pane, when a cursor is drawn: where a lock's glyph is
    /// painted, whatever part of its extent reaches past the pane's edge.
    pub(super) origin: Option<(f32, f32)>,
}

/// Whether a frame drew the cursor, and if so what it drew.
///
/// The cursor baselines in [`PaneRenderCache`] describe what is *on screen*,
/// so they may only advance on a frame that actually drew. A `skip_draw` frame
/// (synchronized-update deferral) runs no dirty evaluation and draws nothing;
/// recording its cursor would make the next frame's comparison believe a
/// cursor move or focus change had already been presented, leaving the old
/// cursor on screen.
#[derive(Debug, Clone)]
pub(super) enum CursorFrame {
    /// The frame drew; these are the values to diff the next frame against.
    Drawn(DrawnCursor),
    /// The frame was skipped; the baselines keep describing the last drawn one.
    Skipped,
}

impl PaneRenderCache {
    /// Advance every cursor baseline the next frame diffs against, but only
    /// for a [`CursorFrame::Drawn`] frame. See [`CursorFrame`].
    ///
    /// The baselines include the on-screen cursor quad
    /// ([`DrawnCursor::quad`]): a drawn frame that drew no cursor records
    /// `None`, while a skipped frame leaves the last drawn quad in place.
    ///
    /// `previous_cursor_focus` is deliberately held back on a skipped frame
    /// too: the blink re-anchor fires on a non-`Focused` -> `Focused`
    /// transition of it, and that must still be observed on the first *drawn*
    /// frame after a regain that happened while skipped, where the regained
    /// cursor first becomes visible.
    pub(super) const fn record_cursor_frame(&mut self, frame: CursorFrame) {
        let CursorFrame::Drawn(drawn) = frame else {
            return;
        };
        self.previous_cursor_blink_phase = drawn.blink_phase;
        self.previous_cursor_focus = drawn.focus;
        self.previous_cursor_pos = drawn.pos;
        self.previous_cursor_quad = drawn.quad;
        self.previous_cursor_origin = drawn.origin;
        self.previous_cursor_appearance = drawn.appearance;
        self.previous_cursor_colors = drawn.colors;
    }
}

/// How the background image is drawn behind a pane: its opacity and fit mode.
///
/// Both are copied from config, never computed, so "unchanged" means
/// bit-identical. The renderer reads them from [`RenderState`], where only a
/// full rebuild refreshes them; [`evaluate_frame_dirty_state`] compares this
/// frame's value with the one the last full rebuild recorded
/// ([`PaneRenderCache::previous_bg_image`]) so an idle pane still takes that
/// rebuild when the user changes either.
#[derive(Debug, Clone, Copy)]
pub(super) struct BackgroundImageStyle {
    /// Image opacity (`0.0..=1.0`).
    pub(super) opacity: f32,
    /// How the image is fitted to the viewport.
    pub(super) mode: freminal_common::config::BackgroundImageMode,
}

impl BackgroundImageStyle {
    /// Whether `other` draws identically: same opacity bits and the same mode.
    pub(super) fn same_as(self, other: Self) -> bool {
        self.opacity.to_bits() == other.opacity.to_bits() && self.mode == other.mode
    }
}

/// Whether a pane has a background image that its renderer may draw, or has
/// an image operation queued that it has yet to apply.
///
/// The opacity and fit mode only reach the screen through an image, so a pane
/// with none has nothing for a style change to repaint. `Absent` is the one
/// state that means *no texture exists and no image operation is queued*, which
/// is what lets the dirty decision skip all image bookkeeping for it.
///
/// Written by exactly two places. [`RenderState::set_pending_bg_image`], which
/// every config apply, new window and new tab goes through, sets
/// [`Self::Configured`] for a load and [`Self::Clearing`] for a clear, at the
/// moment the operation is *queued*. [`RenderState::take_pending_bg_image`],
/// which the paint callback uses to consume the queued operation, settles a
/// consumed clear to [`Self::Absent`]. A clear therefore never reads as
/// `Absent` while it is still queued: the pane's texture may still be on screen
/// and the queued clear must still force the rebuild that repaints without it.
/// A load that later fails leaves the pane `Configured` with no texture, which
/// only costs the style comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum BackgroundImagePresence {
    /// No image was ever queued for this pane, or the last clear was applied.
    #[default]
    Absent,
    /// An image load was queued for this pane and no clear has followed.
    Configured,
    /// A clear was queued and the paint callback has not applied it yet.
    Clearing,
}

/// What the command-block gutter strip and the duration labels are drawn
/// with: the effective gutter inset and the label threshold, or no label at
/// all.
///
/// Both overlays are painted by the plain egui painter every frame, outside
/// the vertex buffers, so no content signal covers a config change to either.
/// [`PaneRenderCache::previous_command_block_overlay_style`] holds the value
/// the pane last drew with; a difference damages the pane's own rect.
///
/// Fields are the *effective* drawn state rather than raw config: the inset is
/// already zero when command blocks are disabled or the gutter is off, and a
/// duration label exists only when labels are enabled and command blocks are
/// on, which is why neither is a bare `bool` here. Floats are held as bits
/// because the values are copied from config, never computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CommandBlockOverlayStyle {
    /// Bits of the gutter inset in logical points (zero when no gutter).
    gutter_inset_bits: u32,
    /// Bits of the duration-label threshold in seconds, or `None` when no
    /// label is drawn.
    duration_threshold_bits: Option<u32>,
}

impl CommandBlockOverlayStyle {
    /// The style a pane draws with this frame.
    pub(super) fn of(
        gutter_inset: f32,
        config: &freminal_common::config::CommandBlocksConfig,
    ) -> Self {
        Self {
            gutter_inset_bits: gutter_inset.to_bits(),
            duration_threshold_bits: (config.enabled && config.show_duration)
                .then_some(config.duration_threshold_secs.to_bits()),
        }
    }
}

/// Compute this frame's dirty-tracking decision: which vertex-rebuild path
/// [`FreminalTerminalWidget::show`] should take, plus every derived
/// observation the two candidate branches (and the post-branch animation
/// bookkeeping) need.
///
/// This is `show`'s largest near-pure block. `cache` is read-only here —
/// nothing is written back into it; the caller does that once the branch it
/// selects has actually run. The only non-freminal touch is locking
/// `render_state` to check whether it has ever been built.
///
/// Mutates `view_state` in three ways, in this order (preserved exactly,
/// since later reads in this same function depend on the earlier writes):
/// clearing the selection when content genuinely changed (and no selection
/// is in progress or was just committed), resetting the one-frame
/// `selection_committed_this_frame` edge flag, and advancing the cursor
/// trail / image animation clocks.
/// The borrowed per-frame state [`evaluate_frame_dirty_state`] reads.
///
/// Grouped so the function stays under clippy's `too_many_arguments`
/// threshold without a suppression. Every field is `Copy` (shared
/// references and a `u64`), so the struct destructures by value at the top
/// of the function and the body reads exactly as it did inline.
#[derive(Clone, Copy)]
pub(super) struct FrameDirtyContext<'a> {
    /// The snapshot being rendered this frame.
    pub(super) snap: &'a TerminalSnapshot,
    /// Previous-frame values this decision diffs against. Read-only here.
    pub(super) cache: &'a PaneRenderCache,
    /// Locked only to test whether the render state has ever been built
    /// (`cursor_vert_range` is `Some`).
    pub(super) render_state: &'a Arc<Mutex<RenderState>>,
    /// Command-block fold layout for this frame.
    pub(super) layout: &'a FoldLayout,
    /// Fold-layout generation counter, diffed against the cache.
    pub(super) fold_epoch: u64,
    /// Command-block config, for the gutter hover-row test.
    pub(super) command_blocks_config: &'a freminal_common::config::CommandBlocksConfig,
    /// What lies beneath the pane. Its opacity selects the pane base colour
    /// that decides which cell backgrounds are baked, so a change stales
    /// every vertex of the pane; its colour decides whether the pane paints a
    /// base fill, which only a full rebuild refreshes.
    pub(super) window_fill: WindowFill,
    /// The background image's opacity and fit mode this frame.
    pub(super) bg_image: BackgroundImageStyle,
}

/// Pixel geometry [`evaluate_frame_dirty_state`] needs to translate the
/// selection into screen coordinates.
#[derive(Clone, Copy)]
pub(super) struct FrameDirtyGeometry {
    /// The pane's full rect, including the command-block gutter.
    pub(super) pane_rect: Rect,
    /// The terminal band's rect, i.e. `pane_rect` minus the gutter inset.
    pub(super) terminal_rect: Rect,
    /// Total gutter inset in logical points.
    pub(super) gutter_inset: f32,
    /// Logical (not physical) cell height.
    pub(super) logical_cell_h: f32,
}

/// Cursor-related inputs for one frame.
///
/// A blink phase, a resolved appearance, a trail toggle, and a duration --
/// but they are *parameters*, and a positional bool list is the case
/// `freminal-state-representation` rule 1 forbids outright. Naming them as
/// fields is what makes the call site readable.
#[derive(Clone)]
pub(super) struct CursorFrameInputs {
    /// The raw blink-clock phase. [`evaluate_frame_dirty_state`] reduces it to
    /// the *effective* phase via [`effective_cursor_blink_phase`]: only a
    /// focused cursor honours the blink cycle, so for any other focus the
    /// phase is pinned to [`CursorBlinkPhase::On`] and blink flips do not
    /// register as cursor-state changes for a steady cursor.
    pub(super) blink: CursorBlinkPhase,
    /// How the cursor should be drawn this frame, before fold/off-screen
    /// visibility is applied. Reduced to [`CursorAppearance::Hidden`] inside
    /// the function when the cursor row is not on screen, and returned in
    /// [`DirtyTrackingOutcome`].
    pub(super) appearance: CursorAppearance,
    /// How an extra cursor that follows the main cursor's shape is drawn this
    /// frame (`ExtraCursorAppearances::follow_main`). Unlike `appearance` it
    /// ignores the main cursor's visibility, so it changes with the main style
    /// and the focus even while the main cursor is hidden; it is what tells
    /// the extras apart from one frame to the next besides their own runs.
    pub(super) extra_follow_appearance: CursorAppearance,
    /// Whether the text the extras recolour differs from what the foreground
    /// instances on screen were built with. A difference forces a foreground
    /// rebuild (bounded to the affected rows), since the cursor-only path never
    /// touches the foreground.
    pub(super) extra_text: TextOverrideChange,
    /// The combined pane/window focus. Only a [`CursorFocus::Focused`] cursor
    /// animates its trail; any other focus snaps the cursor to its target.
    pub(super) focus: CursorFocus,
    /// Whether the cursor-trail animation is enabled by config.
    pub(super) trail_enabled: bool,
    /// How long a cursor-trail animation runs.
    pub(super) trail_duration: Duration,
}

/// Decide, for one pane in one frame, what has changed since the previous
/// frame and therefore what must be rebuilt.
///
/// It folds the per-frame dirty
/// observations ([`FrameDirtyObservations`]) against the cached previous-frame
/// values and yields a [`DirtyTrackingOutcome`] saying which vertex buffers
/// need rebuilding ([`VertexRebuild`]), whether the cursor is drawn, and what
/// repaint the pane wants next.
///
/// Pure with respect to egui: it takes already-sampled inputs
/// ([`FrameDirtyContext`], [`FrameDirtyGeometry`], [`CursorFrameInputs`])
/// rather than a `Ui`, which is what makes the decision unit-testable — it was
/// previously an inline block inside `show` and reachable only by rendering a
/// live frame.
///
// `too_many_lines` is genuine: the length comes from the block being
// extracted, which this does not shorten. The argument count was NOT
// inherited -- the block was inline and took no parameters at all, so the
// extraction introduced the signature -- and it is fixed by grouping above
// rather than suppressed.
#[allow(clippy::too_many_lines)]
pub(super) fn evaluate_frame_dirty_state(
    ctx: &FrameDirtyContext<'_>,
    view_state: &mut ViewState,
    geometry: FrameDirtyGeometry,
    cursor: CursorFrameInputs,
) -> DirtyTrackingOutcome {
    let &FrameDirtyContext {
        snap,
        cache,
        render_state,
        layout,
        fold_epoch,
        command_blocks_config,
        window_fill,
        bg_image,
    } = ctx;
    let FrameDirtyGeometry {
        pane_rect,
        terminal_rect,
        gutter_inset,
        logical_cell_h,
    } = geometry;
    let CursorFrameInputs {
        blink: raw_cursor_blink,
        appearance: mut cursor_appearance,
        extra_follow_appearance,
        extra_text,
        focus: cursor_focus,
        trail_enabled: cursor_trail,
        trail_duration: cursor_trail_duration,
    } = cursor;

    // Pin the phase for a cursor that does not blink, BEFORE any change
    // detection: this is the only thing stopping a blink flip from
    // retriggering `cursor_state_changed` for a hollow or steady cursor.
    let cursor_blink_phase = effective_cursor_blink_phase(raw_cursor_blink, cursor_focus);

    let row_map = &layout.row_map;

    // ── History: why this used to be an `Arc::ptr_eq` test ──────────
    //
    // Content changes were once detected via `Arc::ptr_eq`
    // against `cache.last_rendered_visible` / `cache.last_rendered_line_widths`
    // rather than the snapshot's own `content_changed` flag. The reason was that `content_changed` is a **sticky bool**
    // baked into the published snapshot at build time: it cannot survive
    // the ~14 unrendered snapshots the PTY thread publishes between the GUI
    // frames that actually get drawn. Re-reading the SAME published `Arc`
    // on each of those idle frames read a stale `true` and forced a full
    // vertex rebuild every frame — a ~60fps rebuild for a screen changing a
    // few times/sec.
    //
    // `Arc::ptr_eq` "fixed" the staleness (a settled screen re-observes the
    // same allocation and correctly reports "unchanged") but introduced its
    // own defect, confirmed by measurement: `flatten_visible`
    // allocates a fresh `Arc` on *every* re-flatten, including one that
    // reproduces byte-identical content (e.g. a cursor-blink repaint, or a
    // TUI redrawing an unchanged line by idiom). Pointer inequality then
    // reports "changed" for a frame that changed nothing, forcing a full
    // rebuild — roughly 350x the bytes for roughly 1.08x the calls versus a
    // cursor-only frame.
    //
    // The fix is not a better predicate over the same two types (a sticky
    // bool, an allocation pointer) — it is a third type that is neither: a
    // per-row content epoch (`TerminalSnapshot::row_epochs`), a globally-monotonic stamp bumped only when a row's
    // *merged* content actually differs from what it replaced. It is
    // level-triggered like the pointer test (so it survives unrendered
    // snapshots, unlike the bool) but does not bump on a byte-identical
    // re-flatten (so it does not false-positive on a fresh allocation,
    // unlike the pointer test). `diff_row_epochs` below is that comparison.
    //
    // Also force a full rebuild when the theme palette changes, since
    // foreground/background colors are baked into the vertex buffers.
    let theme_changed = cache
        .previous_theme
        .as_ref()
        .is_none_or(|prev| *prev != snap.theme);
    // Terminal-content colours (OSC 4 palette, OSC 10/11/17/19 dynamic
    // colours) are baked per-vertex exactly as the theme is, so a change in
    // the resolved set stales every vertex of THIS pane. Detection is by
    // pointer: the PTY side (`ColorState`) keeps handing out the
    // same `Arc<ResolvedColors>` until a content colour actually changes, so
    // `Arc::ptr_eq` is both cheap and free of false positives. A fresh `Arc`
    // with byte-identical contents WOULD count as a change -- that is
    // acceptable (it only costs one redundant rebuild) and the PTY side never
    // produces it.
    //
    // Damage classification (`freminal-damage-model`): BOUNDABLE-NOW at pane
    // level -- the complete extent is "every vertex of this pane", i.e. the
    // pane's own rect, which is already known at the decision point (same
    // shape as `theme_changed`). It therefore takes the pane full-rebuild
    // path, which reports `PaneFrameDamage::Region(pane rect)` via
    // `full_pane_rebuild_damage_rect` (`widget.rs`). It must NOT make the
    // pane report `PaneFrameDamage::Full`, and it must not affect sibling
    // panes or chrome (the colours are per-pane state, not shared).
    let resolved_colors_changed = cache
        .previous_resolved_colors
        .as_ref()
        .is_none_or(|prev| !Arc::ptr_eq(prev, &snap.resolved_colors));
    // The transparent background colour list (OSC 21
    // `transparent_background_color1..7` over the configured list) decides the
    // alpha baked into every cell instance, so a change stales every cell of
    // THIS pane. The list is a small `Copy` value, so it is compared by value
    // against the baseline the last full rebuild recorded. The list that
    // counts is the effective one: in an opaque window the colours are drawn
    // like every other background, so a change to the list alone is not a
    // change to the pane. The opacity crossing 1 is a rebuild of its own
    // (`window_fill_changed`).
    //
    // Damage classification (`freminal-damage-model`): BOUNDABLE-NOW at pane
    // level, same shape as `resolved_colors_changed`: the pane's own rect is
    // the complete extent, so the pane full-rebuild path reports
    // `PaneFrameDamage::Region(pane rect)`, never `Full`, and siblings and
    // chrome are untouched.
    let transparent_colors_changed = cache.previous_transparent_background_colors
        != Some(ListedBackgrounds::effective_colors(
            &snap.transparent_background_colors,
            window_fill.opacity,
        ));
    // DECSCNM (`CSI ? 5 h/l`) is composed into every baked vertex colour
    // (`effective_fg` / `effective_bg`), so toggling it stales every vertex of
    // THIS pane even though no row content, theme or palette changed. Without
    // this term a bare `?5h` left the pane in its old colours until something
    // else forced a rebuild.
    //
    // Damage classification (`freminal-damage-model`): BOUNDABLE-NOW at pane
    // level -- the complete extent is "every vertex of this pane", i.e. the
    // pane's own rect, already known at the decision point (same shape as
    // `resolved_colors_changed`). It takes the pane full-rebuild path, which
    // reports `PaneFrameDamage::Region(pane rect)` via
    // `full_pane_rebuild_damage_rect` (`widget.rs`), not
    // `PaneFrameDamage::Full`; siblings and chrome are unaffected.
    let screen_inversion_changed = cache.previous_screen_inversion != Some(snap.screen_inversion);
    // The pane's stored `RenderState.bg_opacity` is the alpha of the base
    // fill (`PaneBackground::opacity`) and `RenderState.base_fill` is its
    // colour, or none when the pane's default background is the colour
    // beneath it. The full-rebuild block is what refreshes both, so a change
    // to the window fill must take that path, even when nothing about the
    // pane itself changed. Cell backgrounds depend on the opacity too when a
    // program listed transparent background colours: the window opacity and
    // the gate (translucent window, non-empty list) are baked into each listed
    // instance's alpha, so this same trigger rebuilds those instances. The
    // opacity is compared by bits: it is copied from config, never computed,
    // so equal means bit-identical.
    //
    // Damage classification (`freminal-damage-model`): BOUNDABLE-NOW at pane
    // level, same shape as `screen_inversion_changed`: the pane full-rebuild
    // path reports `PaneFrameDamage::Region(pane rect)`, never `Full`.
    let window_fill_changed = cache.previous_window_fill.is_none_or(|previous| {
        previous.color != window_fill.color
            || previous.opacity.to_bits() != window_fill.opacity.to_bits()
    });
    // The background image: either its opacity/fit mode differs from what the
    // last full rebuild handed the renderer, or a new image (load or clear) is
    // queued and only the paint callback consumes it. Both reach the screen
    // only if this pane repaints, and an idle pane would otherwise report
    // nothing changed -> `FrameDamage::None` -> no paint callback at all.
    //
    // Damage classification (`freminal-damage-model`): BOUNDABLE-NOW at pane
    // level. The image is drawn inside this pane's terminal viewport and
    // nowhere else, so the complete extent -- old and new, which are the same
    // rect -- is the pane's own rect, already known at the decision point
    // (same shape as `window_fill_changed`). It takes the pane full-rebuild
    // path, which reports `PaneFrameDamage::Region(pane rect)`, never `Full`;
    // siblings and chrome are untouched. A window-level post-process shader
    // that recomposites every pane is its own global trigger and already
    // forces `Full`.
    //
    // Everything about the image is gated on the pane's presence, read under
    // the one lock that answers "never built" below. `Absent` means no texture
    // exists and no image operation is queued (see
    // [`BackgroundImagePresence`]), so the pending-op flag and the style
    // comparison are skipped. A queued clear leaves `Absent` for `Clearing`
    // until the paint callback applies it, so it is still read here, and still
    // rebuilds the pane that must repaint without the image. A queued op is
    // consumed by the next paint callback, so the flag reads true for exactly
    // one drawn frame and adds no idle repaint.
    //
    // A missing style baseline reports a change whatever the presence: it means
    // no rebuild has recorded a style yet.
    let (never_built, bg_image_presence, bg_image_load_pending) = {
        let rs = render_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let presence = rs.bg_image_presence;
        let pending = match presence {
            BackgroundImagePresence::Absent => false,
            BackgroundImagePresence::Configured | BackgroundImagePresence::Clearing => {
                rs.pending_bg_image.is_some()
            }
        };
        (rs.cursor_vert_range.is_none(), presence, pending)
    };
    let bg_image_changed = match bg_image_presence {
        BackgroundImagePresence::Absent => cache.previous_bg_image.is_none(),
        BackgroundImagePresence::Configured | BackgroundImagePresence::Clearing => {
            bg_image_load_pending
                || cache
                    .previous_bg_image
                    .is_none_or(|previous| !previous.same_as(bg_image))
        }
    };
    // Detect terminal grid resize (cols or rows changed).  The cell
    // background and foreground instance VBOs hold per-cell vertices
    // that encode column indices and pixel positions based on the
    // terminal width at build time; drawing them into a viewport sized
    // for a different column count leaves stale glyph slivers at the
    // right edge.  Force a full rebuild on resize.
    let dims_changed = snap.term_width != cache.previous_term_width
        || snap.term_height != cache.previous_term_height;
    // Force a rebuild when the fold-range set changes (user folded or
    // unfolded a command block): the rendered row layout shifts, so
    // the cached background/foreground vertex buffers are stale even
    // if `visible_chars` is byte-identical.
    let folds_changed = fold_epoch != cache.previous_fold_epoch;
    // The primary content-change signal: diff this frame's
    // per-row epochs against the epochs recorded at the last full rebuild.
    // `theme_changed`, `resolved_colors_changed`, `screen_inversion_changed`,
    // `dims_changed` and `folds_changed` stay separate ORs because they are pane-wide triggers,
    // not row-level content — deliberately NOT folded into `rows_changed`
    // itself.
    let rows_changed = diff_row_epochs(cache.last_rendered_row_epochs.as_ref(), &snap.row_epochs);
    let content_changed = theme_changed
        || resolved_colors_changed
        || transparent_colors_changed
        || screen_inversion_changed
        || window_fill_changed
        || bg_image_changed
        || dims_changed
        || folds_changed
        || rows_changed.any();

    // Apply the eviction rules to the stored selection first:
    // an evicted endpoint clamps to the oldest retained row, a selection with
    // nothing left (or in another screen's row namespace) is cleared. The
    // content-change auto-clear below is a separate rule and is unchanged.
    view_state.selection.reconcile(snap);

    // Clear the selection when actual terminal text content changes so
    // stale highlights don't linger over shifted text. We use
    // `rows_changed.any()` here (rather than the old `snap.content_changed`)
    // as the cheap pre-filter, then confirm against a chars-only comparison
    // before actually discarding anything — see below for why the
    // confirmation step still exists and still deliberately ignores the
    // epoch.
    //
    // We also exclude scroll events (`scroll_changed`) — when the
    // visible window moves (user scrolling, new PTY output moving the live
    // bottom, or the view returning to the bottom), the flat content changes
    // but the underlying buffer text at the selected rows has not mutated.
    // Selection coordinates are stable logical row numbers, so they remain
    // valid across scroll offset changes.
    //
    // Eviction: at scrollback capacity
    // `enforce_scrollback_limit` drops rows from the top of the buffer and
    // every retained index shifts down. A selection stored as retained
    // indices used to drift onto different text (or freeze while
    // `total_rows` stayed constant); stored as `RowNumber`s it stays on its
    // text, and `SelectionState::reconcile` (called just above this block)
    // clamps an endpoint whose own row was evicted to the oldest retained
    // row, or clears the selection when nothing of it remains. Nothing here
    // compensates for eviction any more.
    //
    // We also exclude a snapshot carrying a reflow this pane has not drawn
    // yet (`reflow_latest` against `last_rendered_reflow`). A width
    // change re-wraps the rows, so the visible text differs from the last
    // rendered frame even though no text was rewritten, and the selection
    // was already translated onto its text by `follow_reflow`. A chars
    // comparison cannot tell a re-wrap from a rewrite, so the generation is
    // what says which one this is.
    //
    // We also exclude frames where a selection was just finalized by
    // a mouse release (`selection_committed_this_frame`). Input is
    // processed before this auto-clear runs each frame, so by the
    // time we get here `selection.is_selecting` is already `false`
    // for a just-completed selection. Without this flag, PTY output
    // that arrives on the same frame as the release would set
    // `rows_changed.any()` and immediately wipe the just-committed
    // selection.
    //
    // The pre-filter used to be the sticky `snap.content_changed`
    // bool, which is edge-triggered per *snapshot build* while the GUI
    // renders only a subset of the snapshots the PTY thread produces. A
    // change that reverted before the next rendered frame -- a prompt
    // clearing and rewriting its own line, say -- therefore arrived as
    // `content_changed = true` on a snapshot whose text was identical to
    // what this pane already drew:
    //
    //     snapshot A: text X                  -> rendered
    //     snapshot B: text Y, changed = true  -> never rendered
    //     snapshot C: text X, changed = true  -> rendered (Y != X at build C)
    //
    // Acting on that wiped selections for no reason, intermittently, whenever
    // a mouse release happened to land across such a flicker. The
    // confirmation comparison below existed to catch exactly this, and it
    // still does — `rows_changed` inherits the same false-positive shape
    // (it is level-triggered against the last *rendered* frame, so it
    // reports "changed" whenever the PTY-side content differs from what
    // this pane drew, even if it later reverts before the *next* rendered
    // frame) and needs the same backstop.
    //
    // The confirmation stays a **chars-only** comparison. The epoch
    // deliberately folds in format tags and `LineWidth`, so switching this
    // to the epoch alone would start clearing the user's selection on an
    // SGR-only repaint -- a program redrawing identical text in a
    // different colour. Selection is about where text *is*, not how it
    // looks. `rows_changed` replaces `snap.content_changed` purely as the
    // cheap pre-filter it always was; the confirmation's job and mechanism
    // are unchanged.
    //
    // Evaluated last so the O(visible_chars) comparison only runs on the rare
    // frame where every cheap condition already passed.
    // `has_selection()` first: with nothing selected the clear is a no-op, so
    // this skips the comparison below on every frame of continuous PTY output.
    // Equivalent, not merely cheaper -- a degenerate selection (`anchor ==
    // end` on a plain click, a unit of blanks, or `end == None`) reports
    // `false` here and `clear()` would have done nothing to it either, so a
    // later primary press still starts a fresh drag rather than being consumed
    // dismissing a phantom. A one-cell unit that holds text (a one-letter
    // word) reports `true` and is cleared like any other selection.
    if view_state.selection.has_selection()
        && rows_changed.any()
        && !snap.scroll_changed
        && snap.reflow_latest == cache.last_rendered_reflow
        && !view_state.selection.is_selecting
        && !view_state.selection_committed_this_frame
        && cache
            .last_rendered_visible
            .as_ref()
            .is_none_or(|prev| prev.as_ref() != snap.visible_chars.as_ref())
    {
        view_state.selection.clear();
    }
    // Reset the per-frame edge flag unconditionally so it does not
    // persist into subsequent frames.
    view_state.selection_committed_this_frame = false;

    // The selection's logical extent this frame (stable row numbers).
    let current_selection = view_state.selection.normalised();

    // Check whether search highlight state has changed since last frame.
    // Compares a fingerprint of everything that determines the highlight
    // geometry, not just the match count and focused index -- see
    // `SearchState::render_epoch`.
    let search_epoch = view_state.search_state.render_epoch();
    let search_changed = search_epoch != cache.previous_search_epoch;

    // Convert the selection's retained-index coordinates to snapshot-row
    // space for the renderer.  `win_start` is the flattened window top
    // (it includes the fold extra rows); the snapshot covers `snap_rows`
    // rows.  Selection rows are later mapped snapshot → rendered →
    // screen alongside the shaped lines.
    let win_start = layout.flat_window_start;
    let snap_rows = snap.term_height.saturating_add(snap.window_extra_rows);

    // Compute the command-block hover-row range NOW (before the
    // vertex-rebuild decision) so a hover-only change — which does not
    // touch text content, selection, or search — still forces a full
    // rebuild.  The hover tint is baked into the background instance
    // VBO, so without this a hover change would be invisible until some
    // other event (PTY output, fold) invalidated the cache.
    let command_block_hover_rows_early = compute_command_block_hover_rows(
        snap,
        view_state,
        command_blocks_config,
        layout,
        pane_rect,
        terminal_rect,
        gutter_inset,
        logical_cell_h,
    );
    let hover_changed = command_block_hover_rows_early != cache.previous_command_block_hover_rows;

    let screen_selection = view_state.selection.resolved(snap).and_then(|(s, e)| {
        // Clamp the selection to the flattened window.  If both start
        // and end are outside the window, there is nothing to
        // highlight on screen.
        let win_end = win_start + snap_rows;
        if e.row < win_start || s.row >= win_end {
            return None; // entirely outside visible window
        }
        let s_row = s.row.saturating_sub(win_start);
        let e_row = e
            .row
            .saturating_sub(win_start)
            .min(snap_rows.saturating_sub(1));

        let shape = view_state.selection.shape;

        // For linear selections, when the start row is above the
        // visible window the selection begins at column 0 of the first
        // visible row.  Block selections always preserve the original
        // column bounds regardless of row clamping.
        let s_col = if shape == SelectionShape::Linear && s.row < win_start {
            0
        } else {
            s.col
        };
        // Similarly, linear selections that extend below the window
        // run to the last column.  Block selections keep their column.
        let e_col = if shape == SelectionShape::Linear && e.row >= win_end {
            snap.term_width.saturating_sub(1)
        } else {
            e.col
        };
        Some((s_col, s_row, e_col, e_row))
    });

    // Has the selection changed since the last rebuild? Two comparisons, and
    // both are needed:
    //
    // - the logical one, which sees any edit to the selection itself;
    // - the window-relative one, which sees a selection that did NOT change
    //   but moved on screen because the window slid under it. Logical row
    //   numbers do not change when rows are evicted at scrollback capacity
    //   (or when the view scrolls), but the retained indices -- and so the
    //   screen rows the highlight is painted on -- do. If neither the
    //   content epochs nor the logical selection differ (a highlight over
    //   rows whose content is identical frame to frame, such as blank rows),
    //   nothing else would notice that the old rows must be repainted and
    //   the new ones painted. Over-reporting here costs a bounded rebuild;
    //   under-reporting leaves a stale highlight on screen.
    let selection_changed = current_selection != cache.previous_selection
        || screen_selection != cache.previous_screen_selection;

    // ── Cursor trail animation ─────────────────────────────────────
    // Update the animated cursor position.  When trail is enabled, the
    // visual position glides from the previous location to the new one.
    // When disabled, it snaps instantly.
    //
    // The animation target is in **rendered-row** space — when a fold
    // collapses rows above the cursor, the cursor's rendered row index
    // is less than `snap.cursor_pos.y`.  If the cursor's snapshot row
    // is *inside* a folded range (which shouldn't happen normally
    // because the prompt is never folded, but is defensible against
    // races) we suppress the cursor for this frame.
    // The cursor row is reported relative to the *normal* visible
    // window top; shift it into snapshot-row space (the flattened
    // window has `window_extra_rows` extra rows above it), map through
    // the fold collapse, then to the bottom-anchored screen row.
    let cursor_snap_row = snap.cursor_pos.y.saturating_add(snap.window_extra_rows);
    let cursor_screen_row = row_map
        .snapshot_to_rendered(cursor_snap_row)
        .and_then(|rendered| layout.rendered_to_screen(rendered));
    let cursor_visible = cursor_screen_row.is_some();
    // If the cursor's snapshot row is hidden behind a fold (or scrolled
    // off the top), suppress it for this frame.  AND-ing here means the
    // cursor-only fast path and the full rebuild path agree on
    // visibility.
    if !cursor_visible {
        cursor_appearance = CursorAppearance::Hidden;
    }
    let target_col = snap.cursor_pos.x.approx_as::<f32>().unwrap_or(0.0);
    let target_row = cursor_screen_row
        .unwrap_or(snap.cursor_pos.y)
        .approx_as::<f32>()
        .unwrap_or(0.0);
    // The visual position before this frame's update is the one the last
    // drawn frame put on screen: it only changes inside this function, and a
    // skipped frame runs no dirty evaluation. The glide's final step snaps the
    // visual position onto the target and reports "not animating", while the
    // real position did not move that frame, so the real-position comparison
    // below cannot see that the quad drawn last frame was up to a snap
    // threshold short. Exact comparison is intended: any movement of the
    // visual position, however small, needs the quad redrawn.
    let previous_visual_col = view_state.cursor_visual_col;
    let previous_visual_row = view_state.cursor_visual_row;
    // Only a focused cursor glides. An inactive pane or unfocused window draws
    // a steady cursor, so a trail toward it would just keep waking the repaint
    // scheduler for an animation nobody is watching.
    let cursor_animating = match cursor_focus {
        CursorFocus::Focused => view_state.update_cursor_animation(
            target_col,
            target_row,
            cursor_trail,
            cursor_trail_duration,
        ),
        CursorFocus::InactivePane | CursorFocus::UnfocusedWindow => {
            view_state.snap_cursor_animation(target_col, target_row)
        }
    };

    // The text under the main cursor (OSC 21 `cursor_text`), decided here, after
    // the glide has advanced, so it sees the same visual position the cursor
    // quad is drawn at: while the cursor glides toward a new cell the glyph at
    // the target must not be recoloured, because the block is not over it yet.
    // `snapshot_cursor_block` is read only when a `cursor_text` is set; with the
    // default setting nothing is recoloured whatever the block is.
    let cursor_text_now = main_cursor_text_recolour(&CursorTextInputs {
        snap,
        layout,
        appearance: &cursor_appearance,
        blink: cursor_blink_phase,
        block: if snap.cursor_colors.text == ColorSetting::Default {
            None
        } else {
            snapshot_cursor_block(snap)
        },
        glide: CursorGlide::of(cursor_animating),
    });
    let cursor_text = cursor_text_change(cache.previous_cursor_text, cursor_text_now);

    // For double-width / double-height rows (DECDWL / DECDHL), the cursor
    // x-position is scaled by the row's horizontal scale factor so it aligns
    // with the magnified glyphs. The cursor's pixel origin is NOT computed
    // here: the caller derives it from the `CursorDrawParams` it builds from
    // this outcome (`CursorDrawParams::pixel_origin`), the same call the
    // quad builders use, so damage and draw share one formula.
    let cursor_row_lw = snap
        .visible_line_widths
        .get(cursor_snap_row)
        .copied()
        .unwrap_or(freminal_terminal_emulator::LineWidth::Normal);
    let cursor_x_scale = if cursor_row_lw.is_double_width() {
        2.0
    } else {
        1.0
    };

    // ── Kitty animated image playback ─────────────────
    // Advance the GUI-side wall-clock frame selector for every
    // animated image visible in this snapshot. A frame change forces
    // the full-rebuild path below (via `image_frame_changed`) so the
    // cloned `snap_images` picks up the newly-selected frame's pixels
    // before `sync_image_textures` runs.
    let anim_tick = view_state.tick_image_animations(snap.active_screen, snap.images());
    let image_frame_changed = !anim_tick.changed.is_empty();

    // ── Store-level image pixel mutation detection ────
    // A Kitty `a=c` animation compose overwrites an existing frame's
    // pixels in place (a new `Arc<[u8]>` for that frame) without
    // touching any cell or `run_mode`, so `content_changed` and
    // `image_frame_changed` both stay false and the full-rebuild path
    // (the only path that refreshes `snap_images` and therefore
    // drives `sync_image_textures`) never runs. Compare the
    // currently-selected-frame pixel pointer for every visible image
    // against what was actually uploaded last frame to catch this
    // case (and any other store-only pixel mutation) directly.
    //
    // This is recomputed unconditionally every frame (cheap — a
    // `HashMap` build over visible images, typically empty) and the
    // cache is refreshed only when a full rebuild actually runs (see
    // below), so the comparison always reflects what the GPU last
    // saw.
    let image_pixels_changed = image_pixels_changed(
        snap.active_screen,
        snap.images(),
        |id| view_state.selected_frame(snap.active_screen, id),
        &cache.last_rendered_image_pixel_ptrs,
    );

    // ── Palette-indexed image recolour ────────────────
    // A palette-indexed image resolves indices 252 and 253 to the cursor and
    // cursor-text colours when its texture is uploaded. The cursor colour
    // (OSC 12) is carried separately from the resolved content colours, so a
    // change to it takes no content trigger: without this signal it would
    // run the cursor-only path, which never uploads image textures, and the
    // image would keep its old colours. Theme and resolved-colour (OSC 4, 10,
    // 11, 17, 19) changes reach the image through `content_changed` already.
    //
    // The comparison is against the colours as of the last FULL rebuild
    // (`last_rebuild_cursor_colors`), not the previous frame's, because the
    // cursor-only path advances the previous-frame baselines and would hide
    // the difference. It is gated on a visible indexed image so every pane
    // without one pays only an empty-or-RGBA scan of its visible images and
    // keeps the cursor-only path for any cursor-colour change.
    //
    // Damage classification (`freminal-damage-model`): BOUNDABLE-WITH-WORK.
    // The complete extent is the quads of the indexed images, but their
    // placement rects are not available at this decision point as damage
    // rects, so bounding them needs geometry nobody has built. It takes the
    // pane full-rebuild path (reported as the pane's own region, never
    // `PaneFrameDamage::Full`) because OSC 12 is rare and the signal only
    // fires while an indexed image is on screen, which makes the over-report
    // cheap.
    // The colour comparison is a few bytes and usually equal, so it runs
    // first and the image scan only when the cursor colours did change.
    let indexed_image_colors_changed = cache.last_rebuild_cursor_colors
        != Some(CursorImageColors::of(
            &snap.theme,
            &snap.resolved_colors,
            snap.cursor_colors,
        ))
        && snap
            .images()
            .values()
            .any(|img| img.pixel_format.is_indexed());

    // Determine whether we can take the cursor-only fast path.
    //
    // Cursor-only: content has not changed, the selection has not
    // changed, but the cursor blink state or position has changed
    // since the last frame.  We only need to patch the cursor quad
    // in the background VBO — no re-shaping and no full vertex
    // rebuild required.
    //
    // When cursor trail is animating, we also enter the cursor-only
    // path so the visual position is updated each frame.
    //
    // An appearance change covers a visibility change AND a focus-driven
    // shape change (solid <-> hollow) whose visibility and position are
    // constant: without it the stale quad would be presented.
    //
    // The extra cursors live in the same tail of the decoration buffer, so a
    // change to them takes the same path: their runs or colours (a new
    // snapshot allocation), or how they are drawn (focus, the main style).
    // Damage classification (`freminal-damage-model`): BOUNDABLE-NOW, the old
    // and new runs' extents are both known where the damage is built.
    let cursor_state_changed = cursor_blink_phase != cache.previous_cursor_blink_phase
        || extra_cursors_changed(
            &snap.extra_cursors,
            &extra_follow_appearance,
            &cache.previous_extra_cursors,
        )
        || snap.cursor_pos != cache.previous_cursor_pos
        || cursor_appearance != cache.previous_cursor_appearance
        || snap.cursor_colors.cursor != cache.previous_cursor_colors.cursor
        || cursor_animating
        || view_state.cursor_visual_col.to_bits() != previous_visual_col.to_bits()
        || view_state.cursor_visual_row.to_bits() != previous_visual_row.to_bits();

    // The extras recolour the text under a solid block, and that colour is
    // baked into the foreground instances like any glyph colour. When it
    // differs from what was baked (a colour set, a run moved, a blink phase
    // hiding or showing a recolouring block) the foreground must be rebuilt;
    // the cursor-only path would leave the old colours on screen.
    //
    // Damage classification (`freminal-damage-model`): BOUNDABLE-NOW. The
    // complete extent is the screen rows the old and the new overrides sit on
    // (`ExtraCursorBaseline::text_damage_rows`), both known at the call site.
    // It is folded into the bounded rebuild as one more row source, never
    // `Full`.
    //
    // The text under the main cursor (OSC 21 `cursor_text`) joins it. Its
    // recolouring is computed for this frame and compared with the last drawn
    // frame's (`cursor_text_change`), so a text setting over a cursor that is
    // not a solid block, is blinking off, hidden, or in an unfocused pane
    // changes nothing and the cursor stays on the cursor-only path. Damage
    // classification (`freminal-damage-model`): BOUNDABLE-NOW, the old and the
    // new recoloured cells are both known here and the rebuild is bounded to
    // their rows (`cursor_text_damage_rows`), never `Full`.
    let text_overrides_changed =
        extra_text == TextOverrideChange::Changed || cursor_text == TextOverrideChange::Changed;

    // A text-blink visibility change requires rebuilding the foreground
    // vertex buffer (glyphs are included or excluded per run).  This is
    // a separate trigger from cursor-only so it always goes through the
    // full rebuild path.
    let text_blink_changed = snap.has_blinking_text
        && (view_state.text_blink_slow_visible != cache.previous_text_blink_slow_visible
            || view_state.text_blink_fast_visible != cache.previous_text_blink_fast_visible);

    // A pane whose render state was never built has nothing on screen to
    // preserve, so neither bounded path (cursor-only or row-bounded) may
    // claim the rest of the pane is intact. This is one of the
    // genuinely-global triggers. Read once and shared by both
    // decisions below rather than re-locking.
    //
    // The signal is `cursor_vert_range` being unset, NOT `deco_verts` being
    // empty: a built pane with no underline/selection/search quads has an
    // empty `deco_verts` whenever its cursor is blink-off or hidden, and
    // treating that as "never built" would turn every blink-on frame into a
    // full rebuild and a `Full` present.
    //
    // `never_built` itself is read near the top of this function, in the same
    // lock that answers whether a background-image load is pending.

    let cursor_only = !content_changed
        && !selection_changed
        && !text_blink_changed
        && !search_changed
        && !hover_changed
        && !image_frame_changed
        && !image_pixels_changed
        && !indexed_image_colors_changed
        && !text_overrides_changed
        && cursor_state_changed
        && !never_built;

    // A full rebuild whose damage is provably bounded, rather
    // than the whole pane. `content_changed` ORs six independent triggers
    // together (`theme_changed`, `resolved_colors_changed`,
    // `screen_inversion_changed`, `dims_changed`, `folds_changed`,
    // `rows_changed.any()`); this frame's damage can only be named as a
    // known set of rows when `rows_changed` is not `ChangedRows::All` (a
    // `ChangedRows::All` answer -- no baseline, or a window-size change --
    // is not a row list at all, so there is nothing to bound to) and none
    // of the other full-repaint triggers this decision already checks
    // for `cursor_only` fired either. Those are exactly the audited
    // boundary of genuinely-global triggers, minus these three:
    // `selection_changed`, `hover_changed`, and `search_changed`
    // are folded INTO the bound rather than vetoing it (each one's
    // screen-row extent is known at the decision point -- `hover_changed`'s
    // extent is classified BOUNDABLE-NOW, and the possible
    // gutter-escape hazard was investigated and
    // disproved: the hover tint is baked into the
    // background instance buffer inside `terminal_rect`, same as selection,
    // not painted over the gutter strip; `search_changed`'s screen-row
    // extent is the union of `PaneRenderCache::search_damage`'s previous
    // highlight rows and this frame's current ones, derived from
    // `search_highlights` at the `widget.rs` call site rather than
    // re-translating `MatchSpan`s a second time -- and the caller unions
    // all three into `changed_rows` rather than treating any of them as
    // full-repaint-forcing). `image_frame_changed`,
    // `image_pixels_changed` and `indexed_image_colors_changed` are
    // explicitly excluded.
    // `text_blink_changed` has no per-row bitmap. Both stay full-repaint
    // triggers here, deliberately.
    //
    // `ChangedRows::None` combined with `selection_changed`, `hover_changed`,
    // and/or `search_changed` alone is a genuine, common case this bound now
    // covers: a selection-only, hover-only, or search-only change (extending,
    // shrinking, or clearing a selection; moving the hover between command
    // blocks; editing a search query with no row-epoch change at all) has no
    // changed row at all, but its damage is still fully bounded to that
    // source's screen-row span -- see `(rows_changed.any() ||
    // selection_changed || hover_changed || search_changed)` below. A
    // search-only change whose old/new highlight-row union is itself empty
    // (no visible matches before or after) is a further special case: see
    // `build_bounded_damage`'s `EmptyBoundedDamage` parameter in `widget.rs`
    // for why that reports `Unchanged`, not `Full`.
    //
    // `never_built` is included for the same reason it vetoes
    // `cursor_only`: with no previously-built render state there is
    // nothing on screen for a bounded region to leave intact. In the normal
    // flow that case already implies `ChangedRows::All` (a fresh
    // `PaneRenderCache` starts with no epoch baseline), but that is an
    // invariant spanning two independently-maintained structures --
    // `RenderState` (GL-side, shared with the paint callback) and
    // `PaneRenderCache` (frame-decision side), both held per pane -- so it
    // is asserted here rather than relied upon.
    let bounded_change = !matches!(rows_changed, ChangedRows::All)
        && !never_built
        && !theme_changed
        && !resolved_colors_changed
        && !transparent_colors_changed
        && !screen_inversion_changed
        && !window_fill_changed
        && !bg_image_changed
        && !dims_changed
        && !folds_changed
        && !text_blink_changed
        && !image_frame_changed
        && !image_pixels_changed
        && !indexed_image_colors_changed
        && (rows_changed.any()
            || selection_changed
            || hover_changed
            || search_changed
            || text_overrides_changed);

    DirtyTrackingOutcome {
        rebuild: if cursor_only {
            VertexRebuild::CursorOnly
        } else if bounded_change {
            VertexRebuild::Bounded
        } else {
            VertexRebuild::ReevaluateFullRebuild
        },
        observations: FrameDirtyObservations {
            content_changed,
            selection_changed,
            search_changed,
            hover_changed,
            image_frame_changed,
            image_pixels_changed,
            indexed_image_colors_changed,
            text_blink_changed,
            text_overrides_changed,
        },
        changed_rows: rows_changed,
        current_selection,
        screen_selection,
        search_epoch,
        command_block_hover_rows: command_block_hover_rows_early,
        cursor_state_changed,
        cursor_blink_phase,
        cursor_appearance,
        cursor_x_scale,
        cursor_animating,
        cursor_text: cursor_text_now,
        image_anim_tick: anim_tick,
    }
}

/// The main cursor's text recolouring as drawn on one frame: the cell whose
/// glyphs take the `cursor_text` colour, and that colour resolved.
///
/// One value per drawn frame, kept in [`PaneRenderCache`] beside the extra
/// cursors' baseline, so "what the foreground on screen was built with" is
/// always a value that can be compared with this frame's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CursorTextRecolour {
    /// Screen row of the cell.
    pub(super) row: usize,
    /// Display column of the cursor; a wide glyph under either half is
    /// recoloured whole.
    pub(super) col: usize,
    /// The colour the glyphs are drawn in, RGBA.
    pub(super) color: [f32; 4],
}

impl CursorTextRecolour {
    /// The text override this recolouring is in the foreground pass.
    #[must_use]
    pub(super) const fn run(self) -> ExtraCursorTextRun {
        ExtraCursorTextRun {
            row: self.row,
            left: self.col,
            right: self.col,
            color: ExtraCursorTextColor::Color(self.color),
        }
    }
}

/// Whether the main cursor's trail is still gliding toward its target cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CursorGlide {
    /// The cursor quad is at the target cell.
    Settled,
    /// The quad is between cells, still moving toward the target.
    Gliding,
}

impl CursorGlide {
    /// The glide state `update_cursor_animation` reports: `true` while the
    /// animation is still in progress.
    #[must_use]
    pub(super) const fn of(animating: bool) -> Self {
        if animating {
            Self::Gliding
        } else {
            Self::Settled
        }
    }
}

/// How the main cursor is drawn this frame, as far as its text colour cares.
pub(super) struct CursorTextInputs<'a> {
    /// The snapshot being drawn.
    pub(super) snap: &'a TerminalSnapshot,
    /// The fold layout: snapshot row to rendered row to screen row.
    pub(super) layout: &'a FoldLayout,
    /// How the main cursor is drawn, before row visibility is applied.
    pub(super) appearance: &'a CursorAppearance,
    /// The effective blink phase the cursor is drawn in.
    pub(super) blink: CursorBlinkPhase,
    /// The text sizing block the cursor is drawn over, if any.
    pub(super) block: Option<CursorBlockExtent>,
    /// Whether the cursor quad has reached its target cell.
    pub(super) glide: CursorGlide,
}

/// The main cursor's text recolouring this frame, or `None` when no text is
/// recoloured.
///
/// Mirrors the extra cursors: only a cursor drawn as a solid block, in a phase
/// that shows it, sits over the glyph, so a hollow (unfocused) cursor, a bar,
/// an underline, a blink-off phase, a hidden cursor, a cursor whose row is not
/// on screen, a cursor over a text sizing block, and a cursor still gliding
/// toward its cell (the block is not over the glyph yet) recolour nothing. A fixed
/// `cursor_text` colour is used as is; a dynamic one is the cell's effective
/// background, undimmed, which the reader takes from the snapshot's cells.
#[must_use]
pub(super) fn main_cursor_text_recolour(
    inputs: &CursorTextInputs<'_>,
) -> Option<CursorTextRecolour> {
    let CursorTextInputs {
        snap,
        layout,
        appearance,
        blink,
        block,
        glide,
    } = inputs;
    let setting = snap.cursor_colors.text;
    if setting == ColorSetting::Default
        || *glide == CursorGlide::Gliding
        || block.is_some()
        || ExtraCursorCover::of(appearance) != ExtraCursorCover::SolidBlock
        || !cursor_appearance_is_drawn(appearance, *blink)
    {
        return None;
    }
    let snap_row = snap.cursor_pos.y.saturating_add(snap.window_extra_rows);
    let row = layout
        .row_map
        .snapshot_to_rendered(snap_row)
        .and_then(|rendered| layout.rendered_to_screen(rendered))?;
    let col = snap.cursor_pos.x;
    let color = match setting {
        ColorSetting::Fixed(rgb) => rgb_to_f32(rgb),
        ColorSetting::Default | ColorSetting::Dynamic => {
            let (cell, _) = RowCellColors::new(snap, snap_row).cell(col);
            cell_effective_bg_undimmed(&cell, snap.screen_inversion, &snap.resolved_colors)
        }
    };
    Some(CursorTextRecolour { row, col, color })
}

/// Whether the main cursor's text recolouring differs from what the
/// foreground on screen was built with. Any difference forces a foreground
/// rebuild, since the cursor-only path never touches the foreground.
#[must_use]
pub(super) fn cursor_text_change(
    drawn: Option<CursorTextRecolour>,
    current: Option<CursorTextRecolour>,
) -> TextOverrideChange {
    if drawn == current {
        TextOverrideChange::Unchanged
    } else {
        TextOverrideChange::Changed
    }
}

/// The screen rows whose foreground must be rebuilt because the main cursor's
/// text recolouring changed: the row of the cell recoloured on the last drawn
/// frame and of the one recoloured now, whichever exist, ascending, without
/// duplicates. Empty when nothing changed.
///
/// Damage classification (`freminal-damage-model`): BOUNDABLE-NOW. Both
/// extents are single cells, already screen rows, known at the call site.
#[must_use]
pub(super) fn cursor_text_damage_rows(
    drawn: Option<CursorTextRecolour>,
    current: Option<CursorTextRecolour>,
) -> Vec<usize> {
    if drawn == current {
        return Vec::new();
    }
    let mut rows: Vec<usize> = [drawn, current]
        .into_iter()
        .flatten()
        .map(|text| text.row)
        .collect();
    rows.sort_unstable();
    rows.dedup();
    rows
}

/// The main cursor's colour as `[f32; 4]`. A dynamic cursor takes the
/// effective foreground of the cell it is on, read from the snapshot's cells
/// (the same cell and colour the emulator reports for OSC 12): the head cell
/// of a wide glyph, the default foreground where no cell is stored, SGR 7 and
/// DECSCNM composed, opaque. Computed from the current snapshot on every frame,
/// the cursor-only path included, so it cannot go stale when the cursor moves
/// onto a differently coloured cell.
#[must_use]
pub(super) fn main_cursor_color(snap: &TerminalSnapshot) -> [f32; 4] {
    match snap.cursor_colors.cursor {
        ColorSetting::Dynamic => {
            let snap_row = snap.cursor_pos.y.saturating_add(snap.window_extra_rows);
            let (cell, _) = RowCellColors::new(snap, snap_row).cell(snap.cursor_pos.x);
            cell_effective_fg(
                &cell,
                FontDecorationFlags::empty(),
                snap.screen_inversion,
                &snap.resolved_colors,
            )
        }
        setting @ (ColorSetting::Default | ColorSetting::Fixed(_)) => {
            cursor_f(&snap.theme, setting)
        }
    }
}

#[cfg(test)]
mod evaluate_frame_dirty_state_tests {
    //! Unit tests for [`evaluate_frame_dirty_state`], calling
    //! the real decision function rather than re-implementing its boolean
    //! logic inline. The property that matters most — and the one every
    //! test here is built around — is that [`VertexRebuild::CursorOnly`]
    //! must fire *only* when every content/selection/search/hover/image/
    //! text-blink observation is false, the cursor state genuinely changed,
    //! and the render state has been built (`cursor_vert_range` is `Some`). Getting any of those terms
    //! wrong is a visible rendering bug (a stale frame or a needless full
    //! rebuild every frame), not just a wrong test assertion.
    use super::super::widget::new_render_state;
    use super::extra_cursors::ExtraCursorBaseline;
    use super::*;
    use crate::gui::renderer::{CursorVertRange, ExtraCursorTextOverrides, WindowPostRenderer};
    use crate::gui::terminal::cursor_appearance::{
        CursorAppearanceInputs, CursorVisibility, EchoState, resolve_cursor_appearance,
    };
    use crate::gui::view_state::SearchState;
    use freminal_common::buffer_states::buffer_type::BufferType;
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::modes::decscnm::ScreenInversion;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::colors::ColorSetting;
    use freminal_common::config::CommandBlocksConfig;
    use freminal_common::config::UnfocusedCursorStyle;
    use freminal_common::cursor::CursorVisualStyle;
    use freminal_terminal_emulator::snapshot::{ImageKey, TerminalSnapshot};
    use freminal_terminal_emulator::{
        AnimationControl, AnimationRunMode, ImageFrame, ImageUsageHint, InlineImage,
    };

    /// The appearance of an ordinary focused, visible cursor: the default
    /// DECSCUSR style drawn solid.
    fn solid() -> CursorAppearance {
        CursorAppearance::Solid(CursorVisualStyle::default())
    }

    /// A minimal, deterministic snapshot: a 10x5 grid, cursor at the
    /// origin, no command blocks, no blinking text — chosen so the cursor
    /// is always visible (no folds, no scrolled-off rows) and the
    /// command-block hover lookup always short-circuits to `None`.
    ///
    /// `row_epochs` carries one distinct, non-zero stamp per row (rather
    /// than the all-empty default from `TerminalSnapshot::empty()`) so
    /// tests can mutate a single entry to simulate exactly one row
    /// changing, and so a length mismatch (a resize) is distinguishable
    /// from "no epochs recorded at all".
    ///
    /// Every snapshot shares ONE `Arc<ResolvedColors>` (a per-thread
    /// singleton), because that is what production does: the PTY side
    /// reuses the same `Arc` until a content colour actually changes, and
    /// the resolved-colour trigger compares by pointer. Tests
    /// that build two snapshots to model "the same screen, one frame apart"
    /// must therefore not get two unrelated `Arc`s from
    /// `TerminalSnapshot::empty()`.
    fn base_snapshot() -> TerminalSnapshot {
        thread_local! {
            static SHARED_COLORS: Arc<freminal_common::colors::ResolvedColors> =
                TerminalSnapshot::empty().resolved_colors;
        }
        let mut snap = TerminalSnapshot::empty();
        snap.resolved_colors = SHARED_COLORS.with(Arc::clone);
        snap.term_width = 10;
        snap.term_height = 5;
        snap.total_rows = 5;
        snap.row_epochs = Arc::from(vec![1_u64, 2, 3, 4, 5]);
        snap
    }

    /// The background-image style every settled frame in these tests draws
    /// with: opacity and mode are copied from config, so any fixed value works
    /// as long as the cache and the context agree.
    fn settled_bg_image_style() -> BackgroundImageStyle {
        BackgroundImageStyle {
            opacity: 0.5,
            mode: freminal_common::config::BackgroundImageMode::Cover,
        }
    }

    /// A [`PaneRenderCache`] pre-populated to describe "the last full
    /// rebuild rendered exactly `snap`, with the given cursor-blink phase
    /// and cursor appearance" — i.e. a settled frame where
    /// re-observing the identical `snap` unmodified should report no
    /// changes at all.
    fn settled_cache(
        snap: &TerminalSnapshot,
        cursor_blink_on: bool,
        cursor_appearance: CursorAppearance,
    ) -> PaneRenderCache {
        let mut cache = PaneRenderCache::new();
        cache.previous_theme = Some(snap.theme.clone());
        cache.previous_resolved_colors = Some(Arc::clone(&snap.resolved_colors));
        cache.previous_transparent_background_colors = Some(ListedBackgrounds::effective_colors(
            &snap.transparent_background_colors,
            1.0,
        ));
        cache.previous_screen_inversion = Some(snap.screen_inversion);
        cache.previous_window_fill = Some(settled_window_fill(1.0));
        cache.previous_bg_image = Some(settled_bg_image_style());
        cache.previous_term_width = snap.term_width;
        cache.previous_term_height = snap.term_height;
        cache.previous_fold_epoch = 0;
        cache.last_rendered_visible = Some(Arc::clone(&snap.visible_chars));
        cache.last_rendered_reflow = snap.reflow_latest;
        cache.last_rendered_row_epochs = Some(Arc::clone(&snap.row_epochs));
        cache.previous_selection = None;
        // Must agree with `previous_selection` -- see that
        // field's doc comment. A "settled" cache that disagreed on this
        // pair would be describing a state `show()` itself can never
        // produce (the two are always written together).
        cache.previous_selection_screen_rows = None;
        // These tests drive `ViewState::new()`, whose search state is
        // default-constructed, so a settled cache is one that already agrees
        // with that state's fingerprint.
        cache.previous_search_epoch = SearchState::default().render_epoch();
        cache.previous_command_block_hover_rows = None;
        // Must agree with `previous_command_block_hover_rows` -- see that
        // field's doc comment. A "settled" cache
        // that disagreed on this pair would be describing a state `show()`
        // itself can never produce (the two are always written together).
        cache.previous_cursor_blink_phase = CursorBlinkPhase::from_blink_on(cursor_blink_on);
        cache.previous_cursor_pos = snap.cursor_pos;
        cache.previous_cursor_appearance = cursor_appearance;
        cache.previous_cursor_colors = snap.cursor_colors;
        // The cursor colours the last full rebuild resolved indexed images
        // under, so a settled cache agrees with `snap`'s own.
        cache.last_rebuild_cursor_colors = Some(CursorImageColors::of(
            &snap.theme,
            &snap.resolved_colors,
            snap.cursor_colors,
        ));
        cache.previous_text_blink_slow_visible = true;
        cache.previous_text_blink_fast_visible = true;
        cache
    }

    /// A fresh, GL-context-free `Arc<Mutex<RenderState>>`. With `built ==
    /// true` it mirrors "a previous full rebuild already ran": a stored
    /// `cursor_vert_range` and a one-float `deco_verts` for the cursor-only
    /// patch path to overwrite. With `false` it is a never-built render
    /// state (`cursor_vert_range == None`).
    ///
    /// Models a pane that has a background image
    /// ([`BackgroundImagePresence::Configured`]), so the style comparison the
    /// tests below pin runs; the no-image pane is built explicitly where a
    /// test is about it.
    ///
    /// The flag is a test-fixture selector only; the production signal is the
    /// `Option` itself (see [`render_state_built_with_empty_deco_verts`] for
    /// why emptiness is not it).
    fn render_state_with_deco_verts(built: bool) -> Arc<Mutex<RenderState>> {
        let rs = new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new())));
        rs.lock().unwrap().bg_image_presence = BackgroundImagePresence::Configured;
        if built {
            let mut guard = rs.lock().unwrap();
            guard.deco_verts.push(0.0);
            guard.cursor_vert_range = Some(CursorVertRange { start: 0, len: 1 });
        }
        rs
    }

    /// A render state that HAS been built but whose `deco_verts` is empty:
    /// the plain-shell pane (no underline/selection/search quads) whose
    /// cursor is currently blink-off or hidden, so the cursor range is
    /// `Some { start: 0, len: 0 }`. Like [`render_state_with_deco_verts`] it
    /// models a pane with a background image.
    fn render_state_built_with_empty_deco_verts() -> Arc<Mutex<RenderState>> {
        let rs = new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new())));
        {
            let mut guard = rs.lock().unwrap();
            guard.bg_image_presence = BackgroundImagePresence::Configured;
            guard.cursor_vert_range = Some(CursorVertRange { start: 0, len: 0 });
        }
        rs
    }

    /// Call `evaluate_frame_dirty_state` with fixed, inert geometry
    /// (irrelevant here because `base_snapshot` has no command blocks, so
    /// the hover lookup short-circuits before touching any of it) and the
    /// given cache/cursor-state inputs.
    fn call(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        cache: &PaneRenderCache,
        render_state: &Arc<Mutex<RenderState>>,
        cursor_blink_on: bool,
        cursor_appearance: CursorAppearance,
    ) -> DirtyTrackingOutcome {
        call_with_trail(
            snap,
            view_state,
            cache,
            render_state,
            cursor_blink_on,
            cursor_appearance,
            TrailProbe {
                focus: CursorFocus::Focused,
                trail_enabled: false,
            },
        )
    }

    /// The focus and trail setting a trail-sensitive test drives.
    #[derive(Clone, Copy)]
    struct TrailProbe {
        focus: CursorFocus,
        trail_enabled: bool,
    }

    /// [`call`] with an explicit focus and cursor-trail setting.
    fn call_with_trail(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        cache: &PaneRenderCache,
        render_state: &Arc<Mutex<RenderState>>,
        cursor_blink_on: bool,
        cursor_appearance: CursorAppearance,
        probe: TrailProbe,
    ) -> DirtyTrackingOutcome {
        call_with_text(
            snap,
            view_state,
            cache,
            render_state,
            (cursor_blink_on, cursor_appearance),
            (probe, TextOverrideChange::Unchanged),
        )
    }

    /// The fill of the window a settled cache was built in: the colour of
    /// [`base_snapshot`]'s theme, at `opacity`.
    fn settled_window_fill(opacity: f32) -> WindowFill {
        WindowFill {
            color: freminal_common::themes::CATPPUCCIN_MOCHA.background,
            opacity,
        }
    }

    /// [`call`] in a window whose background opacity is `bg_opacity`.
    fn call_at_opacity(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        cache: &PaneRenderCache,
        render_state: &Arc<Mutex<RenderState>>,
        bg_opacity: f32,
    ) -> DirtyTrackingOutcome {
        call_with_text_at(
            snap,
            view_state,
            cache,
            render_state,
            (true, solid()),
            (
                TrailProbe {
                    focus: CursorFocus::Focused,
                    trail_enabled: false,
                },
                TextOverrideChange::Unchanged,
            ),
            bg_opacity,
        )
    }

    /// [`call_with_trail`] with the extras' recoloured text reported as
    /// `extra_text`.
    fn call_with_text(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        cache: &PaneRenderCache,
        render_state: &Arc<Mutex<RenderState>>,
        cursor: (bool, CursorAppearance),
        probe: (TrailProbe, TextOverrideChange),
    ) -> DirtyTrackingOutcome {
        call_with_text_at(snap, view_state, cache, render_state, cursor, probe, 1.0)
    }

    /// [`call_with_text`] in a window whose background opacity is
    /// `bg_opacity`.
    fn call_with_text_at(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        cache: &PaneRenderCache,
        render_state: &Arc<Mutex<RenderState>>,
        cursor: (bool, CursorAppearance),
        probe: (TrailProbe, TextOverrideChange),
        bg_opacity: f32,
    ) -> DirtyTrackingOutcome {
        let (cursor_blink_on, cursor_appearance) = cursor;
        let (probe, extra_text) = probe;
        let TrailProbe {
            focus,
            trail_enabled,
        } = probe;
        let layout = FoldLayout::new(snap, &view_state.folded_blocks);
        let command_blocks_config = CommandBlocksConfig::default();
        let pane_rect = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        let terminal_rect = pane_rect;
        evaluate_frame_dirty_state(
            &FrameDirtyContext {
                snap,
                cache,
                render_state,
                layout: &layout,
                fold_epoch: 0,
                command_blocks_config: &command_blocks_config,
                window_fill: settled_window_fill(bg_opacity),
                bg_image: settled_bg_image_style(),
            },
            view_state,
            FrameDirtyGeometry {
                pane_rect,
                terminal_rect,
                gutter_inset: 0.0,
                logical_cell_h: 10.0,
            },
            CursorFrameInputs {
                blink: CursorBlinkPhase::from_blink_on(cursor_blink_on),
                extra_follow_appearance: cursor_appearance.clone(),
                extra_text,
                appearance: cursor_appearance,
                focus,
                trail_enabled,
                // Long enough that a trail started by a test can never
                // finish between two calls, however loaded the machine is.
                trail_duration: Duration::from_secs(10),
            },
        )
    }

    #[test]
    fn settled_frame_with_no_changes_is_not_cursor_only() {
        // Nothing changed at all, not even the cursor: the fast path must
        // NOT fire, because `cursor_state_changed` is false. This is the
        // common steady-state frame that (at the call site) takes neither
        // branch — it re-draws the existing VBO data unchanged.
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(!outcome.observations.content_changed);
        assert!(!outcome.observations.selection_changed);
        assert!(!outcome.observations.search_changed);
        assert!(!outcome.observations.hover_changed);
    }

    /// Regression guard for the always-new-`Arc` problem (see
    /// `Documents/DESIGN_DECISIONS.md`, "Damage Model"): a re-flatten
    /// that produces byte-identical content in a freshly-allocated `Arc`
    /// used to be reported as a content change, forcing a full vertex
    /// rebuild. The per-row content epoch fixed it, and this test — inverted,
    /// not deleted — is now the regression guard for the fix.
    ///
    /// This test isolates the single variable. It starts from a settled
    /// frame, then swaps in a `visible_chars` `Arc` whose *contents* are
    /// equal by value but whose allocation differs, holding every other
    /// input — theme, dimensions, fold epoch, and (crucially) `row_epochs`
    /// — value-identical to the settled cache. That last point is what
    /// "byte-identical" now means under the new mechanism: the merged
    /// bytes did not change, so neither did the per-row epoch stamped from
    /// them. The only thing that changed is the `visible_chars` allocation.
    ///
    /// The upstream cause is unchanged, and still un-fixed by this task
    /// (that is the bandwidth half): in `freminal-buffer`,
    /// `rows_as_tchars_and_tags_incremental` returns the cached `Arc`s
    /// unchanged **only** on its no-op path (`reuse_available` and no row
    /// in the window needed rebuilding). Both the incremental fast path and
    /// the full-merge fallback finish with `Arc::new(chars)`, a fresh
    /// allocation, regardless of whether the merged bytes are identical to
    /// the previous merge. So any dirty row anywhere in the window — a
    /// cursor blink repainting its cell, a row rewritten with the same
    /// text — still produces a new `visible_chars` pointer every time.
    ///
    /// What changed is the *consumption* side: the GUI no longer diffs that
    /// pointer at all. It diffs `TerminalSnapshot::row_epochs` instead, a
    /// per-row monotonic stamp that only bumps when the merged content
    /// actually differs, so a fresh allocation with identical bytes now
    /// correctly reports no change. The proof used here is that the
    /// cursor-only fast path — previously vetoed by the pointer-based
    /// `content_changed` on every such frame — is now reachable: changing
    /// only the cursor-blink phase on top of the byte-identical re-flatten
    /// takes [`VertexRebuild::CursorOnly`], which was impossible before
    /// this fix (see [`re_observing_the_same_arc_reports_no_content_change`]
    /// for the same-`Arc` control, and
    /// [`a_changed_row_epoch_is_reported_as_exactly_that_row`] for the
    /// paired control proving this is not "nothing ever changes").
    ///
    /// What this saves, as measured by the GL recording harness: a full rebuild is ~52 GL
    /// calls and ~200 KB of buffer uploads per frame at 80x24, versus a
    /// cursor-only frame's ~48 calls and under a kilobyte. The waste
    /// avoided is overwhelmingly bandwidth, not call count.
    #[test]
    fn byte_identical_reflatten_in_a_new_arc_is_no_longer_a_content_change() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());

        // Re-flatten: same bytes, new allocation. `row_epochs` is untouched
        // by the clone (same allocation, same values) — that IS what
        // "byte-identical" means under the epoch-based mechanism.
        let mut reflattened = snap.clone();
        reflattened.visible_chars = Arc::new((*snap.visible_chars).clone());

        assert_eq!(
            reflattened.visible_chars, snap.visible_chars,
            "precondition: the re-flatten must be byte-identical"
        );
        assert!(
            !Arc::ptr_eq(&reflattened.visible_chars, &snap.visible_chars),
            "precondition: the re-flatten must be a different allocation"
        );
        assert_eq!(
            reflattened.row_epochs, snap.row_epochs,
            "precondition: byte-identical content means the per-row epoch \
             did not bump either"
        );

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        // Only the cursor-blink phase differs from the settled cache
        // (`true`); everything else -- including the reflattened, freshly
        // allocated `visible_chars` -- matches.
        let outcome = call(
            &reflattened,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert!(
            !outcome.observations.content_changed,
            "FIXED: a byte-identical re-flatten in a fresh `Arc` must not be \
             reported as a content change -- the epoch, not the pointer, is \
             now the signal"
        );
        assert_eq!(
            outcome.rebuild,
            VertexRebuild::CursorOnly,
            "with content genuinely unchanged, a cursor-blink change alone \
             must take the cheap fast path -- previously impossible, since \
             the pointer-based `content_changed` vetoed it on every such \
             frame"
        );
    }

    /// The paired control for the test above: a *genuine* single-row epoch
    /// change (as opposed to a byte-identical re-flatten) is reported as
    /// exactly that row, and does force a content change. Without this,
    /// the fixed behaviour above would be equally consistent with the
    /// degenerate "nothing ever changes" — this proves the epoch diff is
    /// still change-sensitive, not merely permissive.
    #[test]
    fn a_changed_row_epoch_is_reported_as_exactly_that_row() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());

        let mut changed = snap;
        let mut epochs = (*changed.row_epochs).to_vec();
        epochs[2] += 1;
        changed.row_epochs = Arc::from(epochs);

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert_eq!(
            outcome.changed_rows,
            ChangedRows::Rows(vec![2]),
            "exactly row 2 differs, so the changed-row set must name only it"
        );
        assert!(outcome.observations.content_changed);
    }

    /// [`diff_row_epochs`] with no recorded baseline (first rebuild, or
    /// `invalidate_content`) must conservatively report every row changed
    /// rather than guessing "nothing changed".
    #[test]
    fn no_recorded_epochs_reports_every_row_changed() {
        let current: Arc<[u64]> = Arc::from(vec![1_u64, 2, 3]);
        assert_eq!(diff_row_epochs(None, &current), ChangedRows::All);
    }

    /// [`diff_row_epochs`] with a length mismatch (the window's row count
    /// changed) must conservatively report every row changed, since a
    /// per-row index comparison across different lengths is not meaningful.
    #[test]
    fn an_epoch_vector_length_change_reports_every_row_changed() {
        let previous: Arc<[u64]> = Arc::from(vec![1_u64, 2, 3]);
        let current: Arc<[u64]> = Arc::from(vec![1_u64, 2, 3, 4]);
        assert_eq!(diff_row_epochs(Some(&previous), &current), ChangedRows::All);
    }

    /// [`diff_row_epochs`] with identical epoch vectors reports no change.
    #[test]
    fn identical_epochs_report_no_change() {
        let epochs: Arc<[u64]> = Arc::from(vec![1_u64, 2, 3]);
        assert_eq!(diff_row_epochs(Some(&epochs), &epochs), ChangedRows::None);
    }

    // ── ChangedRows::bounded_row_count (live profiling) ─────────────────

    #[cfg(feature = "frame-profiling")]
    #[test]
    fn bounded_row_count_of_rows_is_its_length() {
        assert_eq!(ChangedRows::Rows(vec![2, 5, 9]).bounded_row_count(), 3);
        assert_eq!(ChangedRows::Rows(Vec::new()).bounded_row_count(), 0);
    }

    /// `ChangedRows::None` -- a selection/hover/search-only bounded frame
    /// with no row-epoch change at all -- must resolve to `0`, not be
    /// mistaken for "not bounded at all".
    #[cfg(feature = "frame-profiling")]
    #[test]
    fn bounded_row_count_of_none_is_zero() {
        assert_eq!(ChangedRows::None.bounded_row_count(), 0);
    }

    /// `ChangedRows::All` never reaches this call site in practice (see
    /// the method's doc). Debug builds assert that.
    #[cfg(all(feature = "frame-profiling", debug_assertions))]
    #[test]
    #[should_panic(expected = "ChangedRows::All must not reach a Bounded rebuild")]
    fn bounded_row_count_of_all_asserts_in_debug() {
        let _ = ChangedRows::All.bounded_row_count();
    }

    /// Release builds must not panic, and must never report the whole-pane
    /// case as the zero bucket: it maps to the largest bucket.
    #[cfg(all(feature = "frame-profiling", not(debug_assertions)))]
    #[test]
    fn bounded_row_count_of_all_is_the_largest_bucket_in_release() {
        use crate::gui::renderer::profiling::ChangedRowBucket;
        let count = ChangedRows::All.bounded_row_count();
        assert_eq!(count, usize::MAX);
        assert_eq!(
            ChangedRowBucket::from_count(count),
            ChangedRowBucket::MoreThanSixtyFour
        );
    }

    /// The justification for deleting `last_rendered_line_widths`: a line-width-only change (e.g. a DECDWL/DECDHL toggle) is
    /// folded into the epoch, so it is still caught even when
    /// `visible_chars` stays pointer-identical to what was last rendered —
    /// no separate pointer test is needed.
    #[test]
    fn a_line_width_change_is_caught_by_the_epoch_without_a_separate_pointer_test() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());

        let mut changed = snap.clone();
        let mut epochs = (*changed.row_epochs).to_vec();
        epochs[1] += 1;
        changed.row_epochs = Arc::from(epochs);

        assert!(
            Arc::ptr_eq(&changed.visible_chars, &snap.visible_chars),
            "precondition: visible_chars pointer is unchanged, isolating the \
             epoch as the only differing signal"
        );

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(
            outcome.observations.content_changed,
            "a line-width-only change must still be caught via the epoch, \
             even though visible_chars is pointer-identical"
        );
    }

    /// The selection auto-clear's
    /// confirmation stays a chars-only comparison, so an SGR-only repaint
    /// (identical text, different attributes) must not clear a committed
    /// selection even though the epoch — which deliberately folds in
    /// format tags — reports a change.
    #[test]
    fn an_sgr_only_change_does_not_clear_the_selection() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());

        let mut changed = snap;
        bump_one_row_epoch(&mut changed);
        changed.scroll_changed = false;

        let mut view_state = ViewState::new();
        with_committed_selection(&mut view_state);
        let render_state = render_state_with_deco_verts(true);

        let _ = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(
            view_state.selection.has_selection(),
            "an epoch change unaccompanied by a visible_chars byte change \
             (an SGR-only repaint) must not clear the selection"
        );
    }

    /// The control for the test above: re-observing the *same* `Arc`
    /// correctly reports no content change.
    ///
    /// Without this, the confirmation above would be consistent with
    /// "`content_changed` is simply always true", which would be a
    /// different and much larger bug. Pairing them shows the detection
    /// works and is specifically pointer-sensitive.
    #[test]
    fn re_observing_the_same_arc_reports_no_content_change() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(
            !outcome.observations.content_changed,
            "the same allocation must not be reported as changed"
        );
    }

    #[test]
    fn cursor_blink_change_alone_takes_the_fast_path() {
        // Everything else settled; only the cursor blink phase flipped, and
        // the decoration buffer already has data to patch into. This is
        // exactly the fast path's reason to exist.
        let snap = base_snapshot();
        // Cache remembers blink ON; this frame observes blink OFF.
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly);
    }

    #[test]
    fn cursor_change_on_a_never_built_render_state_forces_full_rebuild() {
        // Same cursor-blink change as above, but no rebuild ever ran
        // (`cursor_vert_range == None`) — there is nothing to patch, so the
        // fast path must not be selected even though every other flag agrees.
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(false);

        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    /// A never-built render state also vetoes the row-bounded path: with
    /// nothing previously built there is nothing on screen for a bounded
    /// region to leave intact.
    #[test]
    fn a_bounded_row_change_on_a_never_built_render_state_forces_full_rebuild() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut changed = snap;
        bump_one_row_epoch(&mut changed);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(false);

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    /// Regression for the "empty prefix trips the never-built gate" defect:
    /// a plain-shell pane has no underline/selection/search quads, so a
    /// built render state's `deco_verts` is EMPTY whenever the cursor is
    /// blink-off or hidden. That is not "never built", so a blink flip must
    /// still take the cursor-only path -- in both directions.
    #[test]
    fn blink_flip_on_a_built_pane_with_empty_deco_verts_stays_cursor_only() {
        let snap = base_snapshot();
        let render_state = render_state_built_with_empty_deco_verts();
        assert_eq!(render_state.lock().unwrap().deco_verts, Vec::<f32>::new());

        // Blink-on -> blink-off.
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );
        assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly);

        // Blink-off -> blink-on.
        let cache = settled_cache(&snap, false, solid());
        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());
        assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly);
    }

    /// The same built-but-empty pane with a cursor that becomes visible
    /// (DECTCEM show after hide) is also a plain cursor-only frame.
    #[test]
    fn cursor_show_on_a_built_pane_with_empty_deco_verts_stays_cursor_only() {
        let snap = base_snapshot();
        let render_state = render_state_built_with_empty_deco_verts();
        let cache = settled_cache(&snap, true, CursorAppearance::Hidden);
        let mut view_state = ViewState::new();

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly);
    }

    /// One extra cursor on the first cell, as a snapshot allocation.
    fn one_extra_cursor() -> Arc<freminal_common::buffer_states::multi_cursor::ExtraCursors> {
        use freminal_common::buffer_states::multi_cursor::{
            ExtraCursorRun, ExtraCursorShape, ExtraCursors, ResolvedExtraCursorColor,
        };
        Arc::new(ExtraCursors {
            runs: Box::new([ExtraCursorRun {
                row: 0,
                left: 0,
                right: 0,
                shape: ExtraCursorShape::Block,
            }]),
            text: ResolvedExtraCursorColor::Unset,
            cursor: ResolvedExtraCursorColor::Unset,
        })
    }

    /// Setting, moving or clearing the extra cursors with nothing else changed
    /// is a cursor-only frame: the extras live in the cursor tail.
    #[test]
    fn a_change_to_the_extra_cursors_alone_takes_the_cursor_only_path() {
        let render_state = render_state_with_deco_verts(true);
        let mut view_state = ViewState::new();

        // None before, one now.
        let mut snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        snap.extra_cursors = one_extra_cursor();
        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());
        assert!(outcome.cursor_state_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly);

        // One before, a different allocation now (the runs moved).
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_extra_cursors = ExtraCursorBaseline {
            cursors: Arc::clone(&snap.extra_cursors),
            appearance: solid(),
            quads: Vec::new(),
            text: ExtraCursorTextOverrides::default(),
        };
        let unchanged = call(&snap, &mut view_state, &cache, &render_state, true, solid());
        assert!(!unchanged.cursor_state_changed);
        assert_ne!(unchanged.rebuild, VertexRebuild::CursorOnly);
        snap.extra_cursors = one_extra_cursor();
        let moved = call(&snap, &mut view_state, &cache, &render_state, true, solid());
        assert_eq!(moved.rebuild, VertexRebuild::CursorOnly);

        // One before, none now.
        snap.extra_cursors =
            Arc::new(freminal_common::buffer_states::multi_cursor::ExtraCursors::empty());
        let cleared = call(&snap, &mut view_state, &cache, &render_state, true, solid());
        assert_eq!(cleared.rebuild, VertexRebuild::CursorOnly);
    }

    /// A change in the text the extras recolour must rebuild the foreground,
    /// which the cursor-only path never does: the frame takes the bounded
    /// rebuild (never a full one) even when nothing else changed, and the
    /// cursor-only path stays as it was when the recoloured text is unchanged.
    #[test]
    fn a_change_in_the_recoloured_text_takes_the_bounded_path_not_cursor_only() {
        let render_state = render_state_with_deco_verts(true);
        let mut view_state = ViewState::new();
        let mut snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        snap.extra_cursors = one_extra_cursor();
        let probe = TrailProbe {
            focus: CursorFocus::Focused,
            trail_enabled: false,
        };

        let unchanged = call_with_text(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            (true, solid()),
            (probe, TextOverrideChange::Unchanged),
        );
        assert_eq!(unchanged.rebuild, VertexRebuild::CursorOnly);

        let changed = call_with_text(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            (true, solid()),
            (probe, TextOverrideChange::Changed),
        );
        assert_eq!(changed.rebuild, VertexRebuild::Bounded);
        assert_eq!(
            changed.changed_rows,
            ChangedRows::None,
            "the rows come from the override baseline, not the row epochs"
        );
    }

    /// A recolouring change with no cursor-state change at all (the colours
    /// moved, the cursor did not) still rebuilds, bounded.
    #[test]
    fn a_recoloured_text_change_alone_is_bounded_even_with_no_cursor_change() {
        let render_state = render_state_with_deco_verts(true);
        let mut view_state = ViewState::new();
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let probe = TrailProbe {
            focus: CursorFocus::Focused,
            trail_enabled: false,
        };

        let outcome = call_with_text(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            (true, solid()),
            (probe, TextOverrideChange::Changed),
        );

        assert!(!outcome.cursor_state_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::Bounded);
    }

    /// The text under the main cursor is baked into the foreground, so a
    /// change of the `cursor_text` setting must rebuild it, bounded, even
    /// though nothing about the cursor itself moved. The cursor-colour
    /// control case below still takes the cursor-only path.
    #[test]
    fn a_cursor_text_colour_change_forces_the_bounded_foreground_rebuild() {
        let render_state = render_state_with_deco_verts(true);
        let mut view_state = ViewState::new();
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());

        let mut recoloured_cursor = snap.clone();
        recoloured_cursor.cursor_colors.cursor = ColorSetting::Fixed((1, 2, 3));
        let control = call(
            &recoloured_cursor,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );
        assert_eq!(control.rebuild, VertexRebuild::CursorOnly);

        for text in [ColorSetting::Fixed((4, 5, 6)), ColorSetting::Dynamic] {
            let mut recoloured_text = snap.clone();
            recoloured_text.cursor_colors.text = text;
            let outcome = call(
                &recoloured_text,
                &mut view_state,
                &cache,
                &render_state,
                true,
                solid(),
            );
            assert!(
                !outcome.cursor_state_changed,
                "{text:?}: the cursor is settled"
            );
            assert_eq!(outcome.rebuild, VertexRebuild::Bounded, "{text:?}");
            assert_eq!(outcome.changed_rows, ChangedRows::None, "{text:?}");
        }
    }

    fn recolour(row: usize, col: usize) -> CursorTextRecolour {
        CursorTextRecolour {
            row,
            col,
            color: [0.1, 0.2, 0.3, 1.0],
        }
    }

    /// The rows a cursor-text change damages are the row recoloured on the
    /// last drawn frame and on this one, and none when nothing changed.
    #[test]
    fn cursor_text_damage_rows_are_the_old_and_new_recoloured_rows() {
        assert_eq!(cursor_text_damage_rows(None, None), Vec::<usize>::new());
        assert!(
            cursor_text_damage_rows(Some(recolour(2, 1)), Some(recolour(2, 1))).is_empty(),
            "an unchanged recolouring damages nothing"
        );
        assert_eq!(cursor_text_damage_rows(None, Some(recolour(3, 0))), vec![3]);
        assert_eq!(cursor_text_damage_rows(Some(recolour(3, 0)), None), vec![3]);
        assert_eq!(
            cursor_text_damage_rows(Some(recolour(2, 0)), Some(recolour(2, 4))),
            vec![2],
            "same row, another column: one row"
        );
        assert_eq!(
            cursor_text_damage_rows(Some(recolour(4, 0)), Some(recolour(1, 0))),
            vec![1, 4],
            "sorted, no duplicates"
        );
    }

    /// An unfocused (hollow) cursor draws no solid block, so a `cursor_text`
    /// setting recolours nothing: moving it between rows stays on the
    /// cursor-only path, and so does a hidden cursor.
    #[test]
    fn a_hollow_or_hidden_cursor_with_a_text_setting_stays_cursor_only() {
        for (appearance, focus) in [
            (CursorAppearance::Hollow, CursorFocus::InactivePane),
            (CursorAppearance::Hidden, CursorFocus::Focused),
        ] {
            let mut snap = base_snapshot();
            snap.cursor_colors.text = ColorSetting::Fixed((4, 5, 6));
            let cache = settled_cache(&snap, true, appearance.clone());
            let mut moved = snap.clone();
            moved.cursor_pos.y = snap.cursor_pos.y.saturating_add(1);
            let render_state = render_state_with_deco_verts(true);
            let mut view_state = ViewState::new();
            let outcome = call_with_text(
                &moved,
                &mut view_state,
                &cache,
                &render_state,
                (true, appearance),
                (
                    TrailProbe {
                        focus,
                        trail_enabled: false,
                    },
                    TextOverrideChange::Unchanged,
                ),
            );
            assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly);
        }
    }

    /// The main cursor's text recolouring is decided by the setting, the
    /// cursor's shape and phase; each combination that draws no solid block
    /// recolours nothing.
    #[test]
    fn main_cursor_text_recolour_needs_a_drawn_solid_block_and_a_setting() {
        let mut snap = base_snapshot();
        let layout = FoldLayout::new(&snap, &std::collections::HashSet::new());
        let recolour_of = |snap: &TerminalSnapshot, appearance: CursorAppearance, on: bool| {
            main_cursor_text_recolour(&CursorTextInputs {
                snap,
                layout: &layout,
                appearance: &appearance,
                blink: CursorBlinkPhase::from_blink_on(on),
                block: None,
                glide: CursorGlide::Settled,
            })
        };
        assert_eq!(recolour_of(&snap, solid(), true), None, "setting Default");
        snap.cursor_colors.text = ColorSetting::Fixed((255, 0, 0));
        let got = recolour_of(&snap, solid(), true).expect("solid block recolours");
        assert_eq!(got.color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!((got.row, got.col), (snap.cursor_pos.y, snap.cursor_pos.x));
        assert_eq!(recolour_of(&snap, CursorAppearance::Hollow, true), None);
        assert_eq!(recolour_of(&snap, CursorAppearance::Hidden, true), None);
        assert_eq!(recolour_of(&snap, CursorAppearance::Locked, true), None);
    }

    /// A cursor still gliding toward its cell is not over the glyph yet, so it
    /// recolours nothing, whatever the setting; settled, it does.
    #[test]
    fn main_cursor_text_recolour_waits_for_the_glide_to_end() {
        let mut snap = base_snapshot();
        snap.cursor_colors.text = ColorSetting::Fixed((255, 0, 0));
        let layout = FoldLayout::new(&snap, &std::collections::HashSet::new());
        let appearance = solid();
        let at = |glide: CursorGlide| {
            main_cursor_text_recolour(&CursorTextInputs {
                snap: &snap,
                layout: &layout,
                appearance: &appearance,
                blink: CursorBlinkPhase::from_blink_on(true),
                block: None,
                glide,
            })
        };
        assert_eq!(at(CursorGlide::Gliding), None);
        assert!(at(CursorGlide::Settled).is_some());
        assert_eq!(CursorGlide::of(true), CursorGlide::Gliding);
        assert_eq!(CursorGlide::of(false), CursorGlide::Settled);
    }

    /// A snapshot whose row 0 holds `widths.len()` cells of `x` with the given
    /// display widths, all drawn in `colors`, then a newline; the cursor is at
    /// column `cursor_x` of row 0.
    fn cursor_cell_snapshot(
        widths: &[u8],
        colors: freminal_common::buffer_states::cursor::StateColors,
        cursor_x: usize,
    ) -> TerminalSnapshot {
        use freminal_common::buffer_states::format_tag::FormatTag;
        use freminal_common::buffer_states::tchar::TChar;
        let mut snap = base_snapshot();
        let mut chars = vec![TChar::Ascii(b'x'); widths.len()];
        let mut all_widths = widths.to_vec();
        chars.push(TChar::NewLine);
        all_widths.push(0);
        let len = chars.len();
        snap.visible_chars = Arc::new(chars);
        snap.visible_widths = Arc::new(all_widths);
        snap.row_offsets = Arc::new(vec![0]);
        snap.visible_tags = Arc::new(vec![FormatTag {
            start: 0,
            end: len,
            colors,
            ..FormatTag::default()
        }]);
        snap.cursor_pos.x = cursor_x;
        snap.cursor_pos.y = 0;
        snap.cursor_colors.cursor = ColorSetting::Dynamic;
        snap
    }

    fn red_cell() -> freminal_common::buffer_states::cursor::StateColors {
        freminal_common::buffer_states::cursor::StateColors::default()
            .with_color(freminal_common::colors::TerminalColor::Red)
    }

    fn rgb_f(rgb: (u8, u8, u8)) -> [f32; 4] {
        rgb_to_f32(rgb)
    }

    /// A dynamic cursor is drawn in the effective foreground of its cell, the
    /// colour the emulator reports for OSC 12.
    #[test]
    fn a_dynamic_cursor_takes_the_effective_foreground_of_its_cell() {
        use freminal_common::buffer_states::cursor::ReverseVideo;
        let snap = cursor_cell_snapshot(&[1, 1], red_cell(), 0);
        let red = snap
            .resolved_colors
            .rgb(freminal_common::colors::TerminalColor::Red);
        assert_eq!(main_cursor_color(&snap), rgb_f(red), "SGR 31");

        let reversed =
            cursor_cell_snapshot(&[1, 1], red_cell().with_reverse_video(ReverseVideo::On), 0);
        let background = reversed.resolved_colors.background;
        assert_eq!(main_cursor_color(&reversed), rgb_f(background), "SGR 7");

        let mut inverted = cursor_cell_snapshot(&[1, 1], red_cell(), 0);
        inverted.screen_inversion = ScreenInversion::Reversed;
        let background = inverted.resolved_colors.background;
        assert_eq!(main_cursor_color(&inverted), rgb_f(background), "DECSCNM");

        let mut both =
            cursor_cell_snapshot(&[1, 1], red_cell().with_reverse_video(ReverseVideo::On), 0);
        both.screen_inversion = ScreenInversion::Reversed;
        let red = both
            .resolved_colors
            .rgb(freminal_common::colors::TerminalColor::Red);
        assert_eq!(main_cursor_color(&both), rgb_f(red), "SGR 7 + DECSCNM");
    }

    /// The continuation half of a wide glyph uses the head cell's colour, and
    /// a cursor past the written cells uses the default foreground.
    #[test]
    fn a_dynamic_cursor_on_a_wide_continuation_or_unwritten_cell() {
        let wide = cursor_cell_snapshot(&[2], red_cell(), 1);
        let red = wide
            .resolved_colors
            .rgb(freminal_common::colors::TerminalColor::Red);
        assert_eq!(main_cursor_color(&wide), rgb_f(red), "continuation");

        let unwritten = cursor_cell_snapshot(&[1], red_cell(), 5);
        let foreground = unwritten.resolved_colors.foreground;
        assert_eq!(
            main_cursor_color(&unwritten),
            rgb_f(foreground),
            "unwritten"
        );
    }

    /// The colour is read from the current snapshot, so the cursor-only path
    /// that moves the cursor onto a differently coloured cell draws the new
    /// colour. A fixed or default cursor ignores the cells.
    #[test]
    fn a_dynamic_cursor_follows_the_cell_it_moves_onto() {
        let mut snap = cursor_cell_snapshot(&[1, 1], red_cell(), 0);
        let on_red = main_cursor_color(&snap);
        let mut tags = (*snap.visible_tags).clone();
        let mut second = tags[0].clone();
        tags[0].end = 1;
        second.start = 1;
        second.colors = freminal_common::buffer_states::cursor::StateColors::default()
            .with_color(freminal_common::colors::TerminalColor::Green);
        tags.push(second);
        snap.visible_tags = Arc::new(tags);
        snap.cursor_pos.x = 1;
        let on_green = main_cursor_color(&snap);
        assert_ne!(on_red, on_green);

        snap.cursor_colors.cursor = ColorSetting::Fixed((1, 2, 3));
        assert_eq!(main_cursor_color(&snap), rgb_f((1, 2, 3)));
    }

    /// A dynamic text colour is the cell's effective background, undimmed, and
    /// a wide glyph is recoloured from either half.
    #[test]
    fn a_dynamic_cursor_text_is_the_cell_background_on_either_half_of_a_wide_glyph() {
        let blue_bg = freminal_common::buffer_states::cursor::StateColors::default()
            .with_background_color(freminal_common::colors::TerminalColor::Blue);
        let layout_snap = cursor_cell_snapshot(&[2], blue_bg, 1);
        let layout = FoldLayout::new(&layout_snap, &std::collections::HashSet::new());
        for x in [0, 1] {
            let mut snap = cursor_cell_snapshot(&[2], blue_bg, x);
            snap.cursor_colors.text = ColorSetting::Dynamic;
            let got = main_cursor_text_recolour(&CursorTextInputs {
                snap: &snap,
                layout: &layout,
                appearance: &solid(),
                blink: CursorBlinkPhase::from_blink_on(true),
                block: None,
                glide: CursorGlide::Settled,
            })
            .expect("a solid block recolours");
            let blue = snap
                .resolved_colors
                .rgb(freminal_common::colors::TerminalColor::Blue);
            assert_eq!(got.color, rgb_f(blue), "column {x}");
            assert_eq!(got.col, x);
            assert!(got.run().left <= x && x <= got.run().right);
        }
    }

    /// A blink-off phase recolours nothing, so the text returns to its own
    /// colour.
    #[test]
    fn a_blink_off_phase_recolours_no_text() {
        let mut snap = cursor_cell_snapshot(&[1], red_cell(), 0);
        snap.cursor_colors.text = ColorSetting::Fixed((9, 9, 9));
        let layout = FoldLayout::new(&snap, &std::collections::HashSet::new());
        let blinking = CursorAppearance::Solid(CursorVisualStyle::BlockCursorBlink);
        let at = |on: bool| {
            main_cursor_text_recolour(&CursorTextInputs {
                snap: &snap,
                layout: &layout,
                appearance: &blinking,
                blink: CursorBlinkPhase::from_blink_on(on),
                block: None,
                glide: CursorGlide::Settled,
            })
        };
        assert!(at(true).is_some());
        assert_eq!(at(false), None);
    }

    /// Foreground, background and decoration instances of row 0 of `snap`
    /// (cells of `x`), the foreground built with `text` as the text overrides.
    fn row_instances(
        snap: &TerminalSnapshot,
        text: Option<&ExtraCursorTextOverrides>,
    ) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
        use crate::gui::atlas::GlyphAtlas;
        use crate::gui::font_manager::FontManager;
        use crate::gui::ligature_shaping::LigatureShaping;
        use crate::gui::renderer::{
            BackgroundFrame, FgRenderOptions, build_background_instances,
            build_foreground_instances,
        };
        use crate::gui::shaping::{ShapingCache, VisibleContent, VisibleRowKeys};
        use freminal_common::buffer_states::cluster_table::ClusterTableView;
        use freminal_common::config::Config;

        let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).expect("test fonts");
        let mut atlas = GlyphAtlas::new(256, 1024);
        let cell_w: f32 = conv2::ConvUtil::approx_as(fm.cell_width()).expect("cell width");
        let cell_h = fm.cell_height();
        let ascent = fm.ascent();
        let chars: Vec<_> = snap
            .visible_chars
            .iter()
            .take_while(|c| !matches!(c, freminal_common::buffer_states::tchar::TChar::NewLine))
            .copied()
            .collect();
        let mut cache = ShapingCache::new();
        let lines = cache.shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &crate::gui::test_support::natural_widths(&chars),
                tags: &snap.visible_tags,
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );
        let mut fg = Vec::new();
        build_foreground_instances(
            &lines,
            &mut atlas,
            &fm,
            cell_h,
            ascent,
            &FgRenderOptions {
                extra_text: text,
                ..FgRenderOptions::all_visible(None)
            },
            &snap.resolved_colors,
            &mut fg,
        );
        let hidden = CursorDrawParams {
            appearance: CursorAppearance::Hidden,
            col: 0.0,
            row: 0.0,
            color: [0.0; 4],
            x_scale: 1.0,
            blink_on: CursorBlinkPhase::Off,
            block: None,
            extras: Vec::new(),
        };
        let (mut bg, mut deco) = (Vec::new(), Vec::new());
        let _cursor_range = build_background_instances(
            &BackgroundFrame {
                shaped_lines: &lines,
                cell_width: 8,
                cell_height: 16,
                ascent: 14.0,
                underline_offset: 13.0,
                strikeout_offset: 8.0,
                stroke_size: 1.0,
                cursor: &hidden,
                selection: None,
                selection_shape: freminal_terminal_emulator::io::SelectionShape::Linear,
                selected_blocks: &[],
                match_highlights: &[],
                command_block_hover_rows: None,
                term_width_cols: 0,
                colors: &snap.resolved_colors,
                screen_inversion: snap.screen_inversion,
            },
            &mut bg,
            &mut deco,
        );
        (fg, bg, deco)
    }

    /// What the frame's foreground pass is given for the main cursor: the same
    /// path `show` takes, from the recolouring to the overrides.
    fn drawn_overrides(snap: &TerminalSnapshot) -> Option<ExtraCursorTextOverrides> {
        let layout = FoldLayout::new(snap, &std::collections::HashSet::new());
        main_cursor_text_recolour(&CursorTextInputs {
            snap,
            layout: &layout,
            appearance: &solid(),
            blink: CursorBlinkPhase::from_blink_on(true),
            block: None,
            glide: CursorGlide::Settled,
        })
        .map(|text| ExtraCursorTextOverrides::default().with_run_unless_covered(text.run()))
    }

    /// The RGBA of glyph `index` of a foreground instance buffer.
    fn fg_glyph_color(instances: &[f32], index: usize) -> &[f32] {
        let at = index * crate::gui::renderer::vertex::FG_INSTANCE_FLOATS + 8;
        &instances[at..at + 4]
    }

    /// With the default `cursor_text`, a focused solid block over SGR 31 text
    /// changes nothing: every instance buffer equals the one built with no
    /// text override at all.
    #[test]
    fn a_default_cursor_text_leaves_every_instance_byte_identical() {
        let mut snap = cursor_cell_snapshot(&[1, 1, 1], red_cell(), 1);
        snap.cursor_colors = CursorColors::default();
        assert_eq!(drawn_overrides(&snap), None, "no recolouring at all");
        let baseline = row_instances(&snap, None);
        let through_the_cursor_path = row_instances(&snap, drawn_overrides(&snap).as_ref());
        assert!(!baseline.0.is_empty(), "premise: glyphs were drawn");
        assert_eq!(through_the_cursor_path, baseline);
    }

    /// A fixed `cursor_text` recolours the cursor cell's glyph and nothing
    /// else: the other glyphs, the backgrounds and the decorations are
    /// identical.
    #[test]
    fn a_fixed_cursor_text_recolours_only_the_cursor_glyph() {
        let mut snap = cursor_cell_snapshot(&[1, 1, 1], red_cell(), 1);
        snap.cursor_colors.text = ColorSetting::Fixed((1, 2, 3));
        let baseline = row_instances(&snap, None);
        let overrides = drawn_overrides(&snap).expect("a solid block recolours");
        let got = row_instances(&snap, Some(&overrides));

        assert_eq!(got.0.len(), baseline.0.len(), "colours only");
        assert_eq!(got.1, baseline.1, "backgrounds");
        assert_eq!(got.2, baseline.2, "decorations");
        assert_ne!(fg_glyph_color(&got.0, 1), fg_glyph_color(&baseline.0, 1));
        assert_eq!(fg_glyph_color(&got.0, 1), rgb_to_f32((1, 2, 3)).as_slice());
        for index in [0, 2] {
            assert_eq!(
                fg_glyph_color(&got.0, index),
                fg_glyph_color(&baseline.0, index),
                "glyph {index} untouched"
            );
        }
        let mut without_colour = got.0;
        let mut baseline_without = baseline.0;
        for buffer in [&mut without_colour, &mut baseline_without] {
            let at = crate::gui::renderer::vertex::FG_INSTANCE_FLOATS + 8;
            buffer[at..at + 4].fill(0.0);
        }
        assert_eq!(without_colour, baseline_without, "only that colour differs");
    }

    /// With no extras before or now, a fresh empty allocation (the snapshot
    /// replaces it whenever the extras are cleared) costs no frame.
    #[test]
    fn a_fresh_empty_extra_cursor_allocation_is_not_a_change() {
        let mut snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        snap.extra_cursors =
            Arc::new(freminal_common::buffer_states::multi_cursor::ExtraCursors::empty());
        let render_state = render_state_with_deco_verts(true);
        let mut view_state = ViewState::new();

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(!outcome.cursor_state_changed);
        assert_ne!(outcome.rebuild, VertexRebuild::CursorOnly);
    }

    /// A built-but-empty render state must not veto the bounded path either.
    #[test]
    fn a_bounded_row_change_on_a_built_pane_with_empty_deco_verts_yields_bounded() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut changed = snap;
        bump_one_row_epoch(&mut changed);
        let mut view_state = ViewState::new();
        let render_state = render_state_built_with_empty_deco_verts();

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::Bounded);
    }

    /// Pins the call-site gate `widget.rs` reads off
    /// [`DirtyTrackingOutcome::cursor_state_changed`]: a cursor move
    /// combined with a single changed row must still select
    /// `VertexRebuild::Bounded` (the row change bounds the rebuild on its
    /// own) AND report `cursor_state_changed = true`, so the caller knows
    /// to include the cursor's current/previous screen row in
    /// `build_bounded_damage`'s union rather than passing `None` for both.
    #[test]
    fn cursor_state_changed_is_true_for_a_moved_cursor_alongside_a_bounded_row_change() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());

        let mut changed = snap;
        bump_one_row_epoch(&mut changed);
        changed.cursor_pos = freminal_common::buffer_states::cursor::CursorPos { x: 3, y: 2 };

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert_eq!(
            outcome.rebuild,
            VertexRebuild::Bounded,
            "a changed row plus a cursor move, with nothing else \
             different, must still take the bounded-damage full rebuild"
        );
        assert!(
            outcome.cursor_state_changed,
            "the cursor's position differs from cache.previous_cursor_pos, \
             so this must be true"
        );
    }

    /// The control for the test above: nothing about the cursor (or
    /// anything else) changed, so `cursor_state_changed` must be false --
    /// the call-site gate must not spuriously include the cursor's row in
    /// a bounded rebuild's damage union when the cursor itself did not
    /// change.
    #[test]
    fn cursor_state_changed_is_false_when_settled() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(
            !outcome.cursor_state_changed,
            "a fully settled frame must report no cursor-state change"
        );
    }

    // ── VertexRebuild::Bounded boundary ────────────────────

    /// The base case `VertexRebuild::Bounded` exists for: exactly one
    /// changed row, nothing else different, must select the bounded-damage
    /// full rebuild rather than `ReevaluateFullRebuild`, and the outcome's
    /// `changed_rows` must still name exactly that row (the caller reads
    /// it unconditionally in the `Bounded` branch to build
    /// `PaneFrameDamage::Region` — see `build_bounded_damage` in
    /// `widget.rs`).
    #[test]
    fn a_single_bounded_row_change_alone_yields_bounded_rebuild() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());

        let mut changed = snap;
        bump_one_row_epoch(&mut changed);

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert_eq!(
            outcome.rebuild,
            VertexRebuild::Bounded,
            "a lone bounded row change (no other trigger) must take the \
             bounded-damage full rebuild, not the unbounded one"
        );
        assert_eq!(
            outcome.changed_rows,
            ChangedRows::Rows(vec![0]),
            "the caller reads changed_rows unconditionally when rebuild is \
             Bounded, so it must still name exactly the row that changed"
        );
    }

    /// A selection-only change -- no row changed at all, only the
    /// selection -- must also select `VertexRebuild::Bounded`, and `changed_rows` legitimately reports `None` in this
    /// case: there is no row list to name, but the frame is still bounded
    /// via the selection's screen-row span alone. This
    /// exact input (no row change, selection changed) used to fall through to
    /// `ReevaluateFullRebuild` -- see the
    /// `selection_change_alongside_a_row_change_now_yields_bounded` and
    /// `selection_change_beats_cursor_change` below for the paired cases
    /// this test's sibling boundary tests still guard.
    #[test]
    fn selection_only_change_alone_yields_bounded_rebuild() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());

        let mut view_state = ViewState::new();
        view_state.selection.anchor = Some(LogicalCell {
            col: 0,
            row: RowNumber::new(0),
        });
        view_state.selection.end = Some(LogicalCell {
            col: 3,
            row: RowNumber::new(0),
        });
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(
            outcome.observations.selection_changed,
            "precondition: the selection must actually be observed as changed"
        );
        assert_eq!(
            outcome.changed_rows,
            ChangedRows::None,
            "precondition: no row changed -- this isolates the \
             selection-only case from the row+selection case below"
        );
        assert_eq!(
            outcome.rebuild,
            VertexRebuild::Bounded,
            "a selection change with no row change must still \
             take the bounded-damage full rebuild -- ChangedRows::None is \
             an acceptable changed_rows value here because the selection's \
             own screen-row span is what bounds the damage"
        );
    }

    /// The clearing case, distinct from the extending/shrinking case above:
    /// a *previously-recorded* selection (`cache.previous_selection` is
    /// `Some`) disappears entirely this frame (`current_selection` is
    /// `None`), with no row change. `selection_changed` still fires
    /// (`current_selection != cache.previous_selection`), so this must
    /// still take `VertexRebuild::Bounded` -- if it silently fell through
    /// to something that skipped the damage bound, the pixels from the
    /// now-gone highlight would never be repainted at all. Matters because
    /// `build_bounded_damage` at the `widget.rs` call site is what actually
    /// discards the stale highlight, by reading
    /// `PaneRenderCache::previous_selection_screen_rows` (still `Some`
    /// going into this frame) even though `current_selection_screen_rows`
    /// comes out `None`.
    #[test]
    fn selection_clear_alone_yields_bounded_rebuild() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_selection = Some((
            LogicalCell {
                col: 0,
                row: RowNumber::new(0),
            },
            LogicalCell {
                col: 3,
                row: RowNumber::new(0),
            },
        ));

        // `ViewState::new()` starts with no selection at all, so
        // `current_selection` is `None` -- this frame observes the
        // selection having been cleared since the cached baseline.
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(
            outcome.observations.selection_changed,
            "precondition: Some -> None must be observed as a selection change"
        );
        assert_eq!(
            outcome.current_selection, None,
            "precondition: this frame's selection is genuinely cleared"
        );
        assert_eq!(
            outcome.changed_rows,
            ChangedRows::None,
            "precondition: no row changed -- isolates the clearing case"
        );
        assert_eq!(
            outcome.rebuild,
            VertexRebuild::Bounded,
            "a selection being cleared (Some -> None) must still take the \
             bounded-damage path so the stale highlight's rows are \
             repainted, not silently reused unchanged"
        );
    }

    // ── Selection across eviction ───────────────────────────

    /// [`base_snapshot`] whose oldest retained row is numbered `base`:
    /// `total_rows` stays 5 (the scrollback-capacity case, where eviction
    /// advances the base and the row count does not move).
    fn snapshot_at_base(base: u64) -> TerminalSnapshot {
        let mut snap = base_snapshot();
        snap.row_base = RowNumber::new(base);
        snap
    }

    /// Select `(col, logical_row)` to `(col, logical_row)`, committed.
    fn select_rows(vs: &mut ViewState, from: (usize, u64), to: (usize, u64)) {
        vs.selection.anchor = Some(LogicalCell {
            col: from.0,
            row: RowNumber::new(from.1),
        });
        vs.selection.end = Some(LogicalCell {
            col: to.0,
            row: RowNumber::new(to.1),
        });
        vs.selection.is_selecting = false;
    }

    /// A cache that has "rendered" `outcome`'s selection, as `show()`'s
    /// rebuild body leaves it.
    fn cache_after(snap: &TerminalSnapshot, outcome: &DirtyTrackingOutcome) -> PaneRenderCache {
        let mut cache = settled_cache(snap, true, solid());
        cache.previous_selection = outcome.current_selection;
        cache.previous_screen_selection = outcome.screen_selection;
        cache
    }

    /// The window slides under a selection
    /// that has NOT changed (same logical rows) -- eviction at scrollback
    /// capacity: `row_base` advances, `total_rows` is frozen, and every
    /// retained index drops by one, so the highlight must move up one screen
    /// row. Row content is held identical (equal epochs) so nothing else can
    /// notice: if `selection_changed` compared only the logical selection the
    /// frame would report no change, take no bounded path, and leave the
    /// highlight painted on the old rows.
    #[test]
    fn selection_moved_on_screen_by_eviction_alone_is_reported_changed_and_bounded() {
        // Rows 102..=103 selected while the base is 100: screen rows 2..=3.
        let snap_a = snapshot_at_base(100);
        let mut view_state = ViewState::new();
        select_rows(&mut view_state, (0, 102), (3, 103));
        let render_state = render_state_with_deco_verts(true);
        let first = call(
            &snap_a,
            &mut view_state,
            &settled_cache(&snap_a, true, solid()),
            &render_state,
            true,
            solid(),
        );
        assert_eq!(first.screen_selection, Some((0, 2, 3, 3)));
        let cache = cache_after(&snap_a, &first);

        // One row evicted: same text, same epochs, base 101 -> screen rows 1..=2.
        let snap_b = snapshot_at_base(101);
        let second = call(
            &snap_b,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert_eq!(
            second.current_selection, first.current_selection,
            "precondition: the logical selection did not change at all -- the \
             selection stayed on its text"
        );
        assert_eq!(
            second.screen_selection,
            Some((0, 1, 3, 2)),
            "the highlight follows the text up one screen row"
        );
        assert_eq!(
            second.changed_rows,
            ChangedRows::None,
            "precondition: no row epoch differs, isolating the window slide"
        );
        assert!(
            second.observations.selection_changed,
            "a selection that moved on screen must be observed as changed"
        );
        assert_eq!(
            second.rebuild,
            VertexRebuild::Bounded,
            "and it must take the bounded rebuild, whose damage unions the \
             old (rows 2..=3) and new (rows 1..=2) screen rows"
        );
    }

    /// The control for the test above: an identical snapshot (no slide) with
    /// the same logical selection is a settled frame, so the added
    /// window-relative comparison does not make every selection frame dirty.
    #[test]
    fn selection_that_did_not_move_is_not_reported_changed() {
        let snap = snapshot_at_base(100);
        let mut view_state = ViewState::new();
        select_rows(&mut view_state, (0, 102), (3, 103));
        let render_state = render_state_with_deco_verts(true);
        let first = call(
            &snap,
            &mut view_state,
            &settled_cache(&snap, true, solid()),
            &render_state,
            true,
            solid(),
        );
        let cache = cache_after(&snap, &first);

        let again = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(!again.observations.selection_changed);
        assert_eq!(again.screen_selection, first.screen_selection);
    }

    /// With content shifting as well (the usual capacity case: every row's
    /// epoch changes as the window slides), the selection stays attached to
    /// the same text. `scroll_changed` models the auto-scroll that moves the
    /// window; the confirmation comparison also sees identical chars here,
    /// so the unchanged content-change auto-clear leaves the selection alone.
    #[test]
    fn selection_stays_on_its_text_when_eviction_shifts_the_window() {
        let snap_a = snapshot_at_base(100);
        let mut view_state = ViewState::new();
        select_rows(&mut view_state, (2, 103), (5, 104));
        let render_state = render_state_with_deco_verts(true);
        let first = call(
            &snap_a,
            &mut view_state,
            &settled_cache(&snap_a, true, solid()),
            &render_state,
            true,
            solid(),
        );
        assert_eq!(first.screen_selection, Some((2, 3, 5, 4)));
        let cache = cache_after(&snap_a, &first);

        // Two rows evicted: base 102, epochs all differ (content shifted).
        let mut snap_b = snapshot_at_base(102);
        snap_b.row_epochs = Arc::from(vec![3_u64, 4, 5, 6, 7]);
        snap_b.scroll_changed = true;
        let second = call(
            &snap_b,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert_eq!(
            second.current_selection, first.current_selection,
            "eviction must not rewrite the stored selection"
        );
        assert_eq!(
            second.screen_selection,
            Some((2, 1, 5, 2)),
            "the same text now sits two screen rows higher"
        );
        assert!(view_state.selection.has_selection());
    }

    /// A view held at the oldest retained row keeps its scroll offset (at the
    /// maximum) while output evicts rows, so no scroll change is reported, yet
    /// the visible text slides: the selected rows are being evicted and the
    /// highlight would sit over different text, so the selection is cleared.
    #[test]
    fn output_sliding_the_text_of_a_view_held_at_the_oldest_row_clears_the_selection() {
        let snap_a = snapshot_at_base(100);
        let mut view_state = ViewState::new();
        select_rows(&mut view_state, (2, 102), (5, 103));
        let render_state = render_state_with_deco_verts(true);
        let first = call(
            &snap_a,
            &mut view_state,
            &settled_cache(&snap_a, true, solid()),
            &render_state,
            true,
            solid(),
        );
        assert!(view_state.selection.has_selection(), "setup: selected");
        let cache = cache_after(&snap_a, &first);

        // One row evicted, the offset unchanged at the maximum, and the rows
        // now hold different text.
        let mut snap_b = snapshot_at_base(101);
        snap_b.row_epochs = Arc::from(vec![2_u64, 3, 4, 5, 6]);
        snap_b.scroll_changed = false;
        snap_b.visible_chars = Arc::new(vec![freminal_common::buffer_states::tchar::TChar::Ascii(
            b'z',
        )]);
        let _ = call(
            &snap_b,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(
            !view_state.selection.has_selection(),
            "the selected text is being evicted from under a held view"
        );
    }

    /// An endpoint whose own row was evicted clamps to the oldest retained
    /// row, at column 0 for a linear selection; the rest of the selection is
    /// kept and still highlights.
    #[test]
    fn evicted_anchor_clamps_to_the_first_retained_row() {
        let snap = snapshot_at_base(103);
        let mut view_state = ViewState::new();
        // Anchor on row 101 (evicted), end on row 104 (screen row 1).
        select_rows(&mut view_state, (6, 101), (2, 104));
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &settled_cache(&snap, true, solid()),
            &render_state,
            true,
            solid(),
        );

        assert_eq!(
            view_state.selection.anchor,
            Some(LogicalCell {
                col: 0,
                row: RowNumber::new(103),
            }),
            "the evicted anchor clamps to column 0 of the oldest retained row"
        );
        assert_eq!(
            view_state.selection.end,
            Some(LogicalCell {
                col: 2,
                row: RowNumber::new(104),
            }),
            "the retained endpoint is untouched"
        );
        assert_eq!(outcome.screen_selection, Some((0, 0, 2, 1)));
    }

    /// When both endpoints have been evicted nothing of the selection is
    /// left, and it is cleared rather than left to highlight unrelated text.
    #[test]
    fn selection_with_both_endpoints_evicted_is_cleared() {
        let snap = snapshot_at_base(110);
        let mut view_state = ViewState::new();
        select_rows(&mut view_state, (1, 101), (4, 105));
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &settled_cache(&snap, true, solid()),
            &render_state,
            true,
            solid(),
        );

        assert!(!view_state.selection.has_selection());
        assert_eq!(view_state.selection.anchor, None);
        assert_eq!(outcome.current_selection, None);
        assert_eq!(outcome.screen_selection, None);
    }

    /// The hover analogue of `selection_clear_alone_yields_bounded_rebuild`:
    /// a previously-recorded hover
    /// (`cache.previous_command_block_hover_rows` is `Some`) disappears
    /// entirely this frame, with no row change and no selection change.
    /// `hover_changed` still fires, so this must still take
    /// `VertexRebuild::Bounded`.
    ///
    /// This is the only hover-only shape `call()`'s fixed geometry
    /// (`gutter_inset: 0.0`) can exercise at this layer: since
    /// `compute_command_block_hover_rows` always observes `None` under that
    /// geometry, only the clearing direction (`Some -> None`) is reachable
    /// here -- the appearing/moving direction (`current_hover_screen_rows`
    /// actually `Some`) is instead covered directly at the
    /// `build_bounded_damage` level in `widget.rs`'s
    /// `hover_only_change_damages_both_current_and_previous_rows`, which
    /// does not need a live geometry to exercise. Together the two tests
    /// cover both directions.
    #[test]
    fn hover_clear_alone_yields_bounded_rebuild() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        // Must agree with `previous_command_block_hover_rows` -- see that
        // field's doc comment.
        cache.previous_command_block_hover_rows = Some((0, 0));

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(
            outcome.observations.hover_changed,
            "precondition: Some -> None must be observed as a hover change"
        );
        assert!(
            !outcome.observations.selection_changed,
            "precondition: no selection changed -- isolates the hover-only \
             case from the selection-only case"
        );
        assert_eq!(
            outcome.changed_rows,
            ChangedRows::None,
            "precondition: no row changed -- isolates the clearing case"
        );
        assert_eq!(
            outcome.rebuild,
            VertexRebuild::Bounded,
            "a hover being cleared (Some -> None) must still \
             take the bounded-damage path so the stale tint's rows are \
             repainted, not silently reused unchanged"
        );
    }

    /// `ChangedRows::All` (no baseline recorded, or a length mismatch) must
    /// never select `VertexRebuild::Bounded` — `All` is not a row list at
    /// all, so there is nothing to bound the damage to, and `bounded_change`
    /// in `evaluate_frame_dirty_state` explicitly excludes it regardless of
    /// what else fired.
    #[test]
    fn changed_rows_all_does_not_yield_bounded_rebuild() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        // No recorded baseline: `diff_row_epochs` conservatively reports
        // every row changed (see `no_recorded_epochs_reports_every_row_changed`).
        cache.last_rendered_row_epochs = None;

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert_eq!(
            outcome.changed_rows,
            ChangedRows::All,
            "precondition: no baseline must report every row changed"
        );
        assert_eq!(
            outcome.rebuild,
            VertexRebuild::ReevaluateFullRebuild,
            "ChangedRows::All must never select VertexRebuild::Bounded -- \
             Bounded requires a nameable bound, and All is not one"
        );
    }

    /// A selection
    /// change alongside a genuine bounded row change now YIELDS
    /// `VertexRebuild::Bounded` rather than veto-ing it, because
    /// `build_bounded_damage` (`widget.rs`) now unions the selection's
    /// current/previous screen-row span into the damage alongside
    /// `changed_rows`, so the highlight is no longer left stale outside the
    /// bound. (This used to veto the bounded path; the boundary was crossed
    /// deliberately.)
    #[test]
    fn selection_change_alongside_a_row_change_now_yields_bounded() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());

        let mut changed = snap;
        bump_one_row_epoch(&mut changed);

        let mut view_state = ViewState::new();
        view_state.selection.anchor = Some(LogicalCell {
            col: 0,
            row: RowNumber::new(0),
        });
        view_state.selection.end = Some(LogicalCell {
            col: 3,
            row: RowNumber::new(0),
        });
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(
            outcome.observations.selection_changed,
            "precondition: the selection must actually be observed as changed"
        );
        assert!(
            matches!(outcome.changed_rows, ChangedRows::Rows(_)),
            "precondition: the row change must be a genuine bounded one, \
             not All, or this test would not isolate the selection boundary"
        );
        assert_eq!(
            outcome.rebuild,
            VertexRebuild::Bounded,
            "selection_changed alongside a genuine bounded row \
             change must now take VertexRebuild::Bounded -- \
             build_bounded_damage unions the selection's screen-row span \
             into the damage, so the highlight is no longer left stale"
        );
    }

    /// A hover change alongside a genuine bounded row change now YIELDS
    /// `VertexRebuild::Bounded` rather than veto-ing it, because
    /// `build_bounded_damage` (`widget.rs`) now unions the hover's
    /// current/previous screen-row span into the damage alongside
    /// `changed_rows`, so the tint is no longer left stale outside the
    /// bound. An earlier analysis feared a gutter-escape hazard (a
    /// hover-bounded frame clipping away the gutter's own repaint); that was
    /// disproved: the hover tint is baked into the background instance
    /// buffer *inside* `terminal_rect`, the same surface selection paints
    /// to, not the gutter strip itself. (This used to veto the bounded
    /// path; the boundary was crossed deliberately.)
    #[test]
    fn hover_change_alongside_a_row_change_now_yields_bounded() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        // `call()`'s fixed geometry (`gutter_inset: 0.0`) makes
        // `compute_command_block_hover_rows` always return `None`, so
        // recording a `Some` here as the previous frame's hover range is
        // what makes it differ from this frame's `None`. Both hover fields
        // are set together -- see their doc comments for why they must
        // never disagree about whether a previous hover was recorded.
        cache.previous_command_block_hover_rows = Some((0, 0));

        let mut changed = snap;
        bump_one_row_epoch(&mut changed);

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(
            outcome.observations.hover_changed,
            "precondition: the hover range must actually be observed as changed"
        );
        assert!(
            matches!(outcome.changed_rows, ChangedRows::Rows(_)),
            "precondition: the row change must be a genuine bounded one, \
             not All, or this test would not isolate the hover boundary"
        );
        assert_eq!(
            outcome.rebuild,
            VertexRebuild::Bounded,
            "hover_changed alongside a genuine bounded row \
             change must now take VertexRebuild::Bounded -- \
             build_bounded_damage unions the hover's screen-row span into \
             the damage, so the tint is no longer left stale"
        );
    }

    /// A search-highlight change alongside a genuine bounded row
    /// change now YIELDS `VertexRebuild::Bounded` rather than veto-ing it,
    /// because `build_bounded_damage` (`widget.rs`) now unions the search
    /// overlay's current/previous highlight-row set into the damage
    /// alongside `changed_rows`, so search-match tinting is no longer left
    /// stale outside the bound. (This used to veto the bounded path; the
    /// boundary was crossed deliberately.)
    #[test]
    fn search_change_alongside_a_row_change_now_yields_bounded() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_search_epoch = cache.previous_search_epoch.wrapping_add(1);

        let mut changed = snap;
        bump_one_row_epoch(&mut changed);

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(
            outcome.observations.search_changed,
            "precondition: the search epoch must actually be observed as changed"
        );
        assert!(
            matches!(outcome.changed_rows, ChangedRows::Rows(_)),
            "precondition: the row change must be a genuine bounded one, \
             not All, or this test would not isolate the search boundary"
        );
        assert_eq!(
            outcome.rebuild,
            VertexRebuild::Bounded,
            "search_changed alongside a genuine bounded row change \
             must now take VertexRebuild::Bounded -- build_bounded_damage \
             unions the search overlay's highlight-row set into the \
             damage, so the tint is no longer left stale"
        );
    }

    /// Image-pixels boundary: a store-level pixel mutation
    /// alongside a genuine bounded row change must still veto
    /// `VertexRebuild::Bounded`.
    ///
    /// Row epochs are sound for image *placement* damage (placing
    /// an image over cells bumps their row's epoch), but they are
    /// **not** sound for image *pixel* damage: an animation
    /// frame advancing, or a Kitty `a=c` compose overwriting a frame's
    /// pixels in place, changes no cell, stamps no new placement, and
    /// bumps no epoch. The image quad's geometry is unchanged; only its
    /// texture contents differ. So `changed_rows` can name a completely
    /// unrelated row while the image itself is invisible to it -- images
    /// must not ride on `changed_rows` until their own bound exists.
    #[test]
    fn image_pixels_change_alongside_a_row_change_still_yields_reevaluate_not_rows() {
        let mut snap = base_snapshot();
        let image = InlineImage {
            id: 1,
            pixels: Arc::from(vec![1u8; 4]),
            pixel_format: freminal_terminal_emulator::ImagePixelFormat::Rgba8,
            width_px: 1,
            height_px: 1,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        };
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(image));
        snap.images = Some(Arc::new(images));
        let cache = settled_cache(&snap, true, solid());

        let mut changed = snap;
        bump_one_row_epoch(&mut changed);

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(
            outcome.observations.image_pixels_changed,
            "precondition: the pixel-mutation detector must actually fire"
        );
        assert!(
            matches!(outcome.changed_rows, ChangedRows::Rows(_)),
            "precondition: the row change must be a genuine bounded one, \
             not All, or this test would not isolate the image boundary"
        );
        assert_eq!(
            outcome.rebuild,
            VertexRebuild::ReevaluateFullRebuild,
            "image_pixels_changed must veto \
             VertexRebuild::Bounded even when the row change is otherwise \
             bounded -- pixel-only image damage bumps no row epoch"
        );
    }

    /// Image-frame boundary: an animated image's frame
    /// advancing alongside a genuine bounded row change must still veto
    /// `VertexRebuild::Bounded`, for the same reason as the pixels test
    /// above -- advancing a frame changes no cell and bumps no row epoch,
    /// so `changed_rows` cannot be trusted to cover it.
    #[test]
    fn image_frame_change_alongside_a_row_change_still_yields_reevaluate_not_rows() {
        let mut snap = base_snapshot();
        let frame2_pixels = Arc::<[u8]>::from(vec![2u8; 4]);
        let frame3_pixels = Arc::<[u8]>::from(vec![3u8; 4]);
        let image = InlineImage {
            id: 1,
            pixels: Arc::from(vec![1u8; 4]),
            pixel_format: freminal_terminal_emulator::ImagePixelFormat::Rgba8,
            width_px: 1,
            height_px: 1,
            frames: vec![
                ImageFrame {
                    pixels: Arc::clone(&frame2_pixels),
                    gap_ms: 40,
                    usage_hint: ImageUsageHint::Persistent,
                },
                ImageFrame {
                    pixels: Arc::clone(&frame3_pixels),
                    gap_ms: 40,
                    usage_hint: ImageUsageHint::Persistent,
                },
            ],
            root_gap_ms: 40,
            animation: AnimationControl {
                run_mode: AnimationRunMode::Running,
                loop_count: 1,
                ..AnimationControl::default()
            },
            usage_hint: ImageUsageHint::Persistent,
        };
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(image));
        snap.images = Some(Arc::new(images));

        let mut cache = settled_cache(&snap, true, solid());
        cache.last_rendered_image_pixel_ptrs.insert(
            ImageKey::new(BufferType::Primary, 1),
            Arc::as_ptr(&frame2_pixels).addr(),
        );

        let mut changed = snap;
        bump_one_row_epoch(&mut changed);

        let mut view_state = ViewState::new();
        view_state.seed_anim_clock_for_test(1, 1, Duration::from_millis(50), 0);
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(
            outcome.observations.image_frame_changed,
            "precondition: the animation tick must actually advance a frame"
        );
        assert!(
            matches!(outcome.changed_rows, ChangedRows::Rows(_)),
            "precondition: the row change must be a genuine bounded one, \
             not All, or this test would not isolate the image boundary"
        );
        assert_eq!(
            outcome.rebuild,
            VertexRebuild::ReevaluateFullRebuild,
            "image_frame_changed must veto \
             VertexRebuild::Bounded even when the row change is otherwise \
             bounded -- frame-advance image damage bumps no row epoch"
        );
    }

    /// `snap` under a theme built at run time: a copy of its own, changed by
    /// `change`, with the same name and slug.
    fn with_owned_theme(
        snap: &TerminalSnapshot,
        change: impl FnOnce(&mut freminal_common::themes::ThemePalette),
    ) -> TerminalSnapshot {
        let mut palette = (*snap.theme).clone();
        change(&mut palette);
        let mut themed = snap.clone();
        themed.theme = Arc::new(palette).into();
        themed
    }

    fn reports_a_content_change(snap: &TerminalSnapshot, cache: &PaneRenderCache) -> bool {
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        call(snap, &mut view_state, cache, &render_state, true, solid())
            .observations
            .content_changed
    }

    #[test]
    fn new_colours_under_the_same_theme_slug_are_a_content_change() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let recoloured = with_owned_theme(&snap, |palette| palette.background = (1, 2, 3));

        assert_eq!(recoloured.theme.slug, snap.theme.slug);
        assert!(reports_a_content_change(&recoloured, &cache));
    }

    #[test]
    fn an_equal_copy_of_the_theme_is_not_a_content_change() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let copied = with_owned_theme(&snap, |_| {});

        assert!(!reports_a_content_change(&copied, &cache));
    }

    #[test]
    fn content_change_beats_cursor_change() {
        // A theme change AND a cursor-blink change happen on the same
        // frame: `content_changed` must veto the fast path even though the
        // cursor state also changed.
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_theme = Some((&freminal_common::themes::DRACULA).into());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.content_changed);
    }

    // ── resolved-colour trigger ────────────────────────────

    /// `snap` with a brand-new `Arc<ResolvedColors>` whose palette[1] differs
    /// from the original, leaving everything else untouched.
    fn with_recoloured_palette(snap: &TerminalSnapshot) -> TerminalSnapshot {
        let mut recoloured = snap.clone();
        let mut colors = (*snap.resolved_colors).clone();
        colors.palette[1] = (1, 2, 3);
        recoloured.resolved_colors = Arc::new(colors);
        recoloured
    }

    #[test]
    fn same_resolved_colors_arc_reports_no_change() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(
            !outcome.observations.content_changed,
            "an unchanged Arc<ResolvedColors> must not register as a content change"
        );
    }

    #[test]
    fn new_resolved_colors_arc_forces_full_rebuild() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let changed = with_recoloured_palette(&snap);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(outcome.observations.content_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn resolved_colors_change_beats_cursor_change() {
        // A palette change AND a cursor-blink change on the same frame:
        // `content_changed` must veto the cursor-only fast path, because the
        // palette is baked into every vertex of the pane.
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let changed = with_recoloured_palette(&snap);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.content_changed);
    }

    #[test]
    fn resolved_colors_change_vetoes_bounded_rebuild() {
        // One changed row would normally be `Bounded` (see
        // `single_changed_row_selects_bounded`-style tests). A simultaneous
        // palette change makes every row stale, so the row list is not a
        // complete extent and the bound must be vetoed.
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_built_with_empty_deco_verts();

        // Control: the row change alone IS bounded, so the veto below is
        // attributable to the colour change and nothing else.
        let mut rows_only = snap.clone();
        bump_one_row_epoch(&mut rows_only);
        let control = call(
            &rows_only,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );
        assert_eq!(control.rebuild, VertexRebuild::Bounded);

        let mut changed = with_recoloured_palette(&snap);
        bump_one_row_epoch(&mut changed);

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.content_changed);
    }

    /// An OSC 4 change in ONE pane of
    /// two must produce damage bounded to THAT pane, not a full-window
    /// repaint. Runs the real chain end to end -- `evaluate_frame_dirty_state`
    /// -> `decide_full_rebuild` -> `pane_damage_for_full_rebuild` ->
    /// `decide_frame_damage` -- for two panes, each with a settled cache.
    #[test]
    fn osc4_change_in_one_of_two_panes_damages_only_that_pane() {
        use super::super::widget::{
            FullRebuildDamage, PriorVertexState, decide_full_rebuild, pane_damage_for_full_rebuild,
        };
        use crate::gui::frame_damage::{PaneDamageInput, decide_frame_damage};
        use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};

        let pane_a_rect = PaneDamageRect {
            x: 0,
            y: 0,
            width: 400,
            height: 300,
        };

        // Both panes were last rendered from the same shared colours.
        let settled = base_snapshot();
        let cache_a = settled_cache(&settled, true, solid());
        let cache_b = settled_cache(&settled, true, solid());
        let render_state_a = render_state_with_deco_verts(true);
        let render_state_b = render_state_with_deco_verts(true);
        let mut view_a = ViewState::new();
        let mut view_b = ViewState::new();

        // Pane A receives a fresh `Arc<ResolvedColors>` (the OSC 4 change);
        // pane B's snapshot is untouched.
        let snap_a = with_recoloured_palette(&settled);
        let outcome_a = call(
            &snap_a,
            &mut view_a,
            &cache_a,
            &render_state_a,
            true,
            solid(),
        );
        let outcome_b = call(
            &settled,
            &mut view_b,
            &cache_b,
            &render_state_b,
            true,
            solid(),
        );

        // Pane A: a pane-wide trigger -> full rebuild -> ITS OWN rect.
        let full_a = decide_full_rebuild(
            outcome_a.rebuild,
            outcome_a.observations,
            PriorVertexState::of(&render_state_a),
        );
        assert_eq!(full_a, Some(FullRebuildDamage::Full));
        let damage_a = pane_damage_for_full_rebuild(Some(pane_a_rect));
        assert_eq!(damage_a, PaneFrameDamage::Region(vec![pane_a_rect]));

        // Pane B: nothing changed, so neither the cursor-only patch nor a
        // full rebuild runs, and `show()` leaves its damage at the default
        // `Unchanged`.
        assert_ne!(outcome_b.rebuild, VertexRebuild::CursorOnly);
        assert_eq!(
            decide_full_rebuild(
                outcome_b.rebuild,
                outcome_b.observations,
                PriorVertexState::of(&render_state_b)
            ),
            None
        );
        let damage_b = PaneFrameDamage::Unchanged;

        let frame = decide_frame_damage(
            false,
            false,
            &[
                PaneDamageInput {
                    bell_active: false,
                    cursor_damage: damage_a,
                    search_overlay_rects: Vec::new(),
                },
                PaneDamageInput {
                    bell_active: false,
                    cursor_damage: damage_b,
                    search_overlay_rects: Vec::new(),
                },
            ],
        );

        match frame {
            freminal_windowing::FrameDamage::Partial(rects) => assert_eq!(
                rects,
                vec![freminal_windowing::DamageRect {
                    x: pane_a_rect.x,
                    y: pane_a_rect.y,
                    width: pane_a_rect.width,
                    height: pane_a_rect.height,
                }],
                "damage must be exactly pane A's rect"
            ),
            other => panic!("expected Partial bounded to pane A, got {other:?}"),
        }
    }

    #[test]
    fn identical_contents_in_a_new_arc_still_count_as_changed() {
        // Pointer semantics: the trigger is `Arc::ptr_eq`, not value
        // equality. The PTY side (`ColorState`) guarantees it reuses the
        // same `Arc` until a content colour really changes, so a fresh
        // allocation is always a real change in production. This pins the
        // pointer semantics so a "cheaper" value comparison is not
        // substituted without noticing it would cost 780 bytes per frame.
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut cloned = snap.clone();
        cloned.resolved_colors = Arc::new((*snap.resolved_colors).clone());
        assert_eq!(*cloned.resolved_colors, *snap.resolved_colors);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &cloned,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(outcome.observations.content_changed);
    }

    #[test]
    fn missing_resolved_colors_baseline_reports_changed() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_resolved_colors = None;
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(outcome.observations.content_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn invalidate_theme_cache_clears_resolved_colors_baseline() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        assert!(cache.previous_resolved_colors.is_some());
        cache.invalidate_theme_cache();
        assert!(cache.previous_resolved_colors.is_none());
        assert!(cache.previous_theme.is_none());
    }

    // ── transparent background colour list trigger ─────────

    /// The window background opacity the translucent-window tests draw at.
    const TRANSLUCENT: f32 = 0.5;

    /// `snap` with slot 1 set to `rgb` at the window-following opacity.
    fn with_transparent_colour(snap: &TerminalSnapshot, rgb: (u8, u8, u8)) -> TerminalSnapshot {
        use freminal_common::colors::{
            TransparentBackgroundColor, TransparentColorIndex, TransparentOpacity,
        };

        let mut changed = snap.clone();
        if let Some(slot) = TransparentColorIndex::new(1) {
            changed.transparent_background_colors = snap.transparent_background_colors.with(
                slot,
                Some(TransparentBackgroundColor {
                    rgb,
                    opacity: TransparentOpacity::Window,
                }),
            );
        }
        changed
    }

    /// [`settled_cache`] for a frame the last full rebuild drew at
    /// [`TRANSLUCENT`] opacity, which is when the list takes part.
    fn settled_translucent_cache(snap: &TerminalSnapshot) -> PaneRenderCache {
        let mut cache = settled_cache(snap, true, solid());
        cache.previous_window_fill = Some(settled_window_fill(TRANSLUCENT));
        cache.previous_transparent_background_colors = Some(ListedBackgrounds::effective_colors(
            &snap.transparent_background_colors,
            TRANSLUCENT,
        ));
        cache
    }

    #[test]
    fn unchanged_transparent_colours_report_no_change() {
        let snap = with_transparent_colour(&base_snapshot(), (1, 2, 3));
        let cache = settled_translucent_cache(&snap);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call_at_opacity(&snap, &mut view_state, &cache, &render_state, TRANSLUCENT);

        assert!(
            !outcome.observations.content_changed,
            "an equal transparent colour list must not register as a content change"
        );
    }

    #[test]
    fn changed_transparent_colours_force_full_rebuild() {
        let snap = base_snapshot();
        let cache = settled_translucent_cache(&snap);
        let changed = with_transparent_colour(&snap, (1, 2, 3));
        assert_ne!(
            changed.transparent_background_colors,
            snap.transparent_background_colors
        );
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call_at_opacity(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            TRANSLUCENT,
        );

        assert!(outcome.observations.content_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    /// In an opaque window the list is not drawn, so changing it rebuilds
    /// nothing.
    #[test]
    fn a_transparent_colours_change_in_an_opaque_window_does_not_rebuild_the_pane() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let changed = with_transparent_colour(&snap, (1, 2, 3));
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call_at_opacity(&changed, &mut view_state, &cache, &render_state, 1.0);

        assert!(!outcome.observations.content_changed);
    }

    /// The opacity crossing below 1 rebuilds a pane that has a list, through
    /// the opacity trigger, even though the list itself did not change.
    #[test]
    fn the_opacity_leaving_one_rebuilds_a_pane_that_has_a_list() {
        let snap = with_transparent_colour(&base_snapshot(), (1, 2, 3));
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call_at_opacity(&snap, &mut view_state, &cache, &render_state, TRANSLUCENT);

        assert!(outcome.observations.content_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn transparent_colours_change_beats_cursor_change() {
        let snap = base_snapshot();
        let cache = settled_translucent_cache(&snap);
        let changed = with_transparent_colour(&snap, (1, 2, 3));
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call_with_text_at(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            (false, solid()),
            (
                TrailProbe {
                    focus: CursorFocus::Focused,
                    trail_enabled: false,
                },
                TextOverrideChange::Unchanged,
            ),
            TRANSLUCENT,
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.content_changed);
    }

    #[test]
    fn transparent_colours_change_vetoes_bounded_rebuild() {
        let snap = base_snapshot();
        let cache = settled_translucent_cache(&snap);
        let mut view_state = ViewState::new();
        let render_state = render_state_built_with_empty_deco_verts();

        let mut rows_only = snap.clone();
        bump_one_row_epoch(&mut rows_only);
        let control = call_at_opacity(
            &rows_only,
            &mut view_state,
            &cache,
            &render_state,
            TRANSLUCENT,
        );
        assert_eq!(control.rebuild, VertexRebuild::Bounded);

        let mut changed = with_transparent_colour(&snap, (1, 2, 3));
        bump_one_row_epoch(&mut changed);
        let outcome = call_at_opacity(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            TRANSLUCENT,
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.content_changed);
    }

    #[test]
    fn missing_transparent_colours_baseline_reports_changed() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_transparent_background_colors = None;
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(outcome.observations.content_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn invalidate_theme_cache_clears_transparent_colours_baseline() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        assert!(cache.previous_transparent_background_colors.is_some());
        cache.invalidate_theme_cache();
        assert!(cache.previous_transparent_background_colors.is_none());
    }

    /// A list change in ONE pane of two rebuilds only that pane; the rect it
    /// damages is the pane's own, by the full-rebuild damage path shared with
    /// every other whole-pane trigger.
    #[test]
    fn transparent_colours_change_in_one_of_two_panes_damages_only_that_pane() {
        use super::super::widget::{FullRebuildDamage, PriorVertexState, decide_full_rebuild};

        let settled = base_snapshot();
        let cache_a = settled_translucent_cache(&settled);
        let cache_b = settled_translucent_cache(&settled);
        let render_state_a = render_state_with_deco_verts(true);
        let render_state_b = render_state_with_deco_verts(true);
        let mut view_a = ViewState::new();
        let mut view_b = ViewState::new();

        let snap_a = with_transparent_colour(&settled, (1, 2, 3));
        let outcome_a =
            call_at_opacity(&snap_a, &mut view_a, &cache_a, &render_state_a, TRANSLUCENT);
        let outcome_b = call_at_opacity(
            &settled,
            &mut view_b,
            &cache_b,
            &render_state_b,
            TRANSLUCENT,
        );

        assert_eq!(
            decide_full_rebuild(
                outcome_a.rebuild,
                outcome_a.observations,
                PriorVertexState::of(&render_state_a),
            ),
            Some(FullRebuildDamage::Full)
        );
        assert!(!outcome_b.observations.content_changed);
        assert_eq!(
            decide_full_rebuild(
                outcome_b.rebuild,
                outcome_b.observations,
                PriorVertexState::of(&render_state_b),
            ),
            None
        );
    }

    // ── screen-inversion (DECSCNM) trigger ──────────────────

    /// `snap` identical except for its `screen_inversion`.
    fn with_screen_inversion(
        snap: &TerminalSnapshot,
        inversion: ScreenInversion,
    ) -> TerminalSnapshot {
        let mut changed = snap.clone();
        changed.screen_inversion = inversion;
        changed
    }

    #[test]
    fn unchanged_screen_inversion_reports_no_change() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(
            !outcome.observations.content_changed,
            "an unchanged screen inversion must not register as a content change"
        );
    }

    /// The DECSCNM bug: `CSI ? 5 h` with no other output changed nothing the
    /// dirty tracker looked at, so the pane kept its old colours.
    #[test]
    fn toggling_screen_inversion_to_reversed_forces_full_rebuild() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let changed = with_screen_inversion(&snap, ScreenInversion::Reversed);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(outcome.observations.content_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn toggling_screen_inversion_back_to_normal_forces_full_rebuild() {
        let reversed = with_screen_inversion(&base_snapshot(), ScreenInversion::Reversed);
        let cache = settled_cache(&reversed, true, solid());
        let normal = with_screen_inversion(&reversed, ScreenInversion::Normal);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &normal,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(outcome.observations.content_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn screen_inversion_change_vetoes_bounded_rebuild() {
        // A single changed row is `Bounded` on its own; a simultaneous
        // DECSCNM toggle recolours every vertex of the pane, so the row list
        // is not a complete extent.
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_built_with_empty_deco_verts();

        let mut rows_only = snap.clone();
        bump_one_row_epoch(&mut rows_only);
        let control = call(
            &rows_only,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );
        assert_eq!(control.rebuild, VertexRebuild::Bounded);

        let mut changed = with_screen_inversion(&snap, ScreenInversion::Reversed);
        bump_one_row_epoch(&mut changed);
        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.content_changed);
    }

    #[test]
    fn screen_inversion_change_beats_cursor_change() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let changed = with_screen_inversion(&snap, ScreenInversion::Reversed);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.content_changed);
    }

    #[test]
    fn missing_screen_inversion_baseline_reports_changed() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_screen_inversion = None;
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(outcome.observations.content_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn invalidate_theme_cache_clears_screen_inversion_baseline() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_screen_inversion = Some(ScreenInversion::Normal);
        cache.invalidate_theme_cache();
        assert!(cache.previous_screen_inversion.is_none());
    }

    #[test]
    fn a_background_opacity_change_forces_full_rebuild() {
        // Opacity picks the pane base colour under DECSCNM, which decides the
        // baked cell backgrounds.
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_window_fill = Some(settled_window_fill(0.5));
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(outcome.observations.content_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn a_background_opacity_change_vetoes_bounded_rebuild() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_window_fill = Some(settled_window_fill(0.5));
        let mut view_state = ViewState::new();
        let render_state = render_state_built_with_empty_deco_verts();
        let mut changed = snap;
        bump_one_row_epoch(&mut changed);

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn missing_background_opacity_baseline_reports_changed() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_window_fill = None;
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(outcome.observations.content_changed);
    }

    /// A settled cache for `snap` that was drawn over a window of another
    /// colour.
    fn settled_cache_over_another_window_colour(snap: &TerminalSnapshot) -> PaneRenderCache {
        let mut cache = settled_cache(snap, true, solid());
        cache.previous_window_fill = Some(WindowFill {
            color: freminal_common::themes::CATPPUCCIN_LATTE.background,
            opacity: 1.0,
        });
        cache
    }

    #[test]
    fn a_window_colour_change_alone_forces_full_rebuild() {
        let snap = base_snapshot();
        let cache = settled_cache_over_another_window_colour(&snap);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(outcome.observations.content_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn a_window_colour_change_vetoes_bounded_rebuild() {
        let snap = base_snapshot();
        let cache = settled_cache_over_another_window_colour(&snap);
        let mut view_state = ViewState::new();
        let render_state = render_state_built_with_empty_deco_verts();
        let mut changed = snap;
        bump_one_row_epoch(&mut changed);

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn invalidate_theme_cache_clears_background_opacity_baseline() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.invalidate_theme_cache();
        assert!(cache.previous_window_fill.is_none());
    }

    // ── Background image style and pending load ──────────────────────────

    /// The style `settled_cache` recorded, with one field changed.
    fn recorded_bg_image_style_differing_in_opacity() -> BackgroundImageStyle {
        BackgroundImageStyle {
            opacity: 0.9,
            ..settled_bg_image_style()
        }
    }

    #[test]
    fn an_unchanged_background_image_with_nothing_pending_reports_no_change() {
        // The no-idle-repaint half: a settled pane whose image style matches
        // what the last rebuild recorded and has nothing queued stays quiet.
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(!outcome.observations.content_changed);
        assert_eq!(
            super::super::widget::decide_full_rebuild(
                outcome.rebuild,
                outcome.observations,
                super::super::widget::PriorVertexState::of(&render_state),
            ),
            None,
            "nothing changed, so the existing buffers are reused untouched"
        );
    }

    #[test]
    fn a_background_image_opacity_change_rebuilds_an_otherwise_idle_pane() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_bg_image = Some(recorded_bg_image_style_differing_in_opacity());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(outcome.observations.content_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn a_background_image_mode_change_rebuilds_an_otherwise_idle_pane() {
        use freminal_common::config::BackgroundImageMode;

        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_bg_image = Some(BackgroundImageStyle {
            mode: BackgroundImageMode::Tile,
            ..settled_bg_image_style()
        });
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(outcome.observations.content_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn a_background_image_change_vetoes_the_cursor_only_fast_path() {
        // The cursor blinked on the same frame the image style changed: the
        // cursor-only patch would redraw with the stale style.
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_bg_image = Some(recorded_bg_image_style_differing_in_opacity());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_ne!(outcome.rebuild, VertexRebuild::CursorOnly);
        assert!(outcome.observations.content_changed);
    }

    #[test]
    fn a_background_image_change_vetoes_a_bounded_rebuild() {
        // One changed row alone is bounded; the image is drawn across the
        // whole pane, so a row list is not a complete extent.
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_bg_image = Some(recorded_bg_image_style_differing_in_opacity());
        let mut view_state = ViewState::new();
        let render_state = render_state_built_with_empty_deco_verts();
        let mut changed = snap;
        bump_one_row_epoch(&mut changed);

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn a_missing_background_image_baseline_reports_changed() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_bg_image = None;
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(outcome.observations.content_changed);
    }

    /// A queued image load or clear is consumed only by the pane's paint
    /// callback, which a frame that reports no damage never runs. So a
    /// pending op must itself make the pane repaint, for both variants.
    #[test]
    fn a_pending_background_image_op_rebuilds_an_otherwise_idle_pane() {
        use super::super::widget::PendingGpuOp;

        for pending in [
            PendingGpuOp::Load(std::path::PathBuf::from("/nonexistent/background.png")),
            PendingGpuOp::Clear,
        ] {
            let snap = base_snapshot();
            let cache = settled_cache(&snap, true, solid());
            let mut view_state = ViewState::new();
            let render_state = render_state_with_deco_verts(true);
            render_state.lock().unwrap().pending_bg_image = Some(pending);

            let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

            assert!(outcome.observations.content_changed);
            assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        }
    }

    /// A built render state for a pane with no background image: what
    /// `new_render_state` returns, marked as built.
    fn render_state_without_image() -> Arc<Mutex<RenderState>> {
        let rs = render_state_with_deco_verts(true);
        rs.lock().unwrap().bg_image_presence = BackgroundImagePresence::Absent;
        rs
    }

    /// The pane's content verdict and rebuild path for `snap` against `cache`.
    fn dirty_verdict(
        snap: &TerminalSnapshot,
        cache: &PaneRenderCache,
        render_state: &Arc<Mutex<RenderState>>,
    ) -> (bool, VertexRebuild) {
        let outcome = call(
            snap,
            &mut ViewState::new(),
            cache,
            render_state,
            true,
            solid(),
        );
        (outcome.observations.content_changed, outcome.rebuild)
    }

    /// Where the shortcut applies (no image) and the style is steady, the
    /// verdict is the one the full comparison gives for the same frame.
    #[test]
    fn a_steady_pane_without_an_image_agrees_with_the_full_comparison() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());

        let shortcut = dirty_verdict(&snap, &cache, &render_state_without_image());
        let full = dirty_verdict(&snap, &cache, &render_state_with_deco_verts(true));

        assert_eq!(shortcut, full);
        assert_eq!(shortcut, (false, VertexRebuild::ReevaluateFullRebuild));
    }

    /// The shortcut is what skips the comparison: with no image a differing
    /// style repaints nothing (it is drawn through the image alone), and the
    /// same differing style on a pane with an image still rebuilds it.
    #[test]
    fn the_style_is_compared_only_for_a_pane_with_an_image() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_bg_image = Some(recorded_bg_image_style_differing_in_opacity());

        let without = dirty_verdict(&snap, &cache, &render_state_without_image());
        let with = dirty_verdict(&snap, &cache, &render_state_with_deco_verts(true));

        assert_eq!(without, (false, VertexRebuild::ReevaluateFullRebuild));
        assert_eq!(with, (true, VertexRebuild::ReevaluateFullRebuild));
    }

    /// Without a recorded style there is nothing to compare against, so the
    /// pane rebuilds whether or not it has an image.
    #[test]
    fn a_missing_style_baseline_rebuilds_a_pane_without_an_image() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_bg_image = None;

        let (changed, _) = dirty_verdict(&snap, &cache, &render_state_without_image());

        assert!(changed);
    }

    /// Configuring an image on a pane that had none, and clearing it again,
    /// each rebuild the pane through the real writer, and the style
    /// comparison is live exactly while the image is.
    #[test]
    fn configuring_and_clearing_an_image_are_each_detected_through_the_real_writer() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        let render_state = new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new())));
        render_state.lock().unwrap().cursor_vert_range = Some(CursorVertRange { start: 0, len: 1 });
        let style_now = settled_bg_image_style();
        let consume_and_record = |cache: &mut PaneRenderCache| {
            // What the paint callback and the full rebuild do afterwards.
            render_state.lock().unwrap().take_pending_bg_image();
            cache.previous_bg_image = Some(style_now);
        };

        // A fresh pane has no image: steady, and the style is not compared.
        assert_eq!(
            render_state.lock().unwrap().bg_image_presence,
            BackgroundImagePresence::Absent
        );
        assert!(!dirty_verdict(&snap, &cache, &render_state).0);
        cache.previous_bg_image = Some(recorded_bg_image_style_differing_in_opacity());
        assert!(!dirty_verdict(&snap, &cache, &render_state).0);

        // none -> configured: detected, even with the recorded style stale.
        render_state
            .lock()
            .unwrap()
            .set_pending_bg_image(Some(std::path::PathBuf::from("/nonexistent/a.png")));
        assert_eq!(
            render_state.lock().unwrap().bg_image_presence,
            BackgroundImagePresence::Configured
        );
        assert!(dirty_verdict(&snap, &cache, &render_state).0);
        consume_and_record(&mut cache);
        assert!(!dirty_verdict(&snap, &cache, &render_state).0);

        // With the image live, a style change is compared and detected.
        cache.previous_bg_image = Some(recorded_bg_image_style_differing_in_opacity());
        assert!(dirty_verdict(&snap, &cache, &render_state).0);
        consume_and_record(&mut cache);

        // configured -> none: detected, then quiet and uncompared again.
        render_state.lock().unwrap().set_pending_bg_image(None);
        assert_eq!(
            render_state.lock().unwrap().bg_image_presence,
            BackgroundImagePresence::Clearing,
            "a queued clear is not Absent while it is still queued"
        );
        assert!(dirty_verdict(&snap, &cache, &render_state).0);
        consume_and_record(&mut cache);
        assert_eq!(
            render_state.lock().unwrap().bg_image_presence,
            BackgroundImagePresence::Absent,
            "applying the clear settles the pane"
        );
        assert!(!dirty_verdict(&snap, &cache, &render_state).0);
        cache.previous_bg_image = Some(recorded_bg_image_style_differing_in_opacity());
        assert!(!dirty_verdict(&snap, &cache, &render_state).0);
    }

    /// A clear that is queued but not yet applied still rebuilds the pane, even
    /// when the frame before it showed no image difference at all: the texture
    /// the clear removes is still on screen until the pane repaints.
    #[test]
    fn a_queued_clear_rebuilds_a_pane_that_still_shows_the_image() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let render_state = render_state_with_deco_verts(true);
        assert!(!dirty_verdict(&snap, &cache, &render_state).0);

        render_state.lock().unwrap().set_pending_bg_image(None);

        let (changed, rebuild) = dirty_verdict(&snap, &cache, &render_state);
        assert!(changed);
        assert_eq!(rebuild, VertexRebuild::ReevaluateFullRebuild);
        // The same clear queued on a pane that has no image: nothing is on
        // screen to remove, and the rebuild is the same one-frame cost.
        let fresh = render_state_without_image();
        fresh.lock().unwrap().set_pending_bg_image(None);
        assert!(dirty_verdict(&snap, &cache, &fresh).0);
    }

    /// A load applied by a frame that evaluated nothing (a skipped draw) and
    /// then replaced by a clear before any evaluation: the texture exists, the
    /// recorded state never saw it, and the clear must still be detected.
    #[test]
    fn a_clear_queued_after_an_unobserved_load_is_still_detected() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let render_state = render_state_without_image();
        {
            let mut rs = render_state.lock().unwrap();
            rs.set_pending_bg_image(Some(std::path::PathBuf::from("/nonexistent/a.png")));
            assert!(rs.take_pending_bg_image().is_some());
            rs.set_pending_bg_image(None);
        }

        assert!(dirty_verdict(&snap, &cache, &render_state).0);
    }

    /// Taking the queued operation settles only a pending clear, and only a
    /// pane that is still clearing.
    #[test]
    fn taking_the_pending_operation_settles_only_a_clear() {
        let mut rs = new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new())));
        let rs = Arc::get_mut(&mut rs).unwrap().get_mut().unwrap();
        assert!(rs.take_pending_bg_image().is_none());
        assert_eq!(rs.bg_image_presence, BackgroundImagePresence::Absent);

        rs.set_pending_bg_image(Some(std::path::PathBuf::from("/nonexistent/a.png")));
        assert!(rs.take_pending_bg_image().is_some());
        assert_eq!(rs.bg_image_presence, BackgroundImagePresence::Configured);

        rs.set_pending_bg_image(None);
        assert_eq!(rs.bg_image_presence, BackgroundImagePresence::Clearing);
        assert!(rs.take_pending_bg_image().is_some());
        assert_eq!(rs.bg_image_presence, BackgroundImagePresence::Absent);

        // A clear replaced by a load before it was taken leaves the load's state.
        rs.set_pending_bg_image(None);
        rs.set_pending_bg_image(Some(std::path::PathBuf::from("/nonexistent/b.png")));
        assert!(rs.take_pending_bg_image().is_some());
        assert_eq!(rs.bg_image_presence, BackgroundImagePresence::Configured);
    }

    /// The trimmed path (no image) and the full path (an image) agree on every
    /// frame that has no image difference, and the full path still reports
    /// the differences the trim does not apply to.
    #[test]
    fn the_trimmed_and_full_paths_agree_where_the_trim_applies() {
        let snap = base_snapshot();
        for baseline in [
            settled_bg_image_style(),
            recorded_bg_image_style_differing_in_opacity(),
        ] {
            let mut cache = settled_cache(&snap, true, solid());
            cache.previous_bg_image = Some(baseline);
            let trimmed = dirty_verdict(&snap, &cache, &render_state_without_image());
            let full = dirty_verdict(&snap, &cache, &render_state_with_deco_verts(true));
            if baseline.same_as(settled_bg_image_style()) {
                assert_eq!(trimmed, full);
            } else {
                // Only the style comparison differs, and only for a pane
                // with no image to draw.
                assert_eq!(trimmed, (false, VertexRebuild::ReevaluateFullRebuild));
                assert_eq!(full, (true, VertexRebuild::ReevaluateFullRebuild));
            }
        }
    }

    /// Runs the real chain for an idle pane whose image opacity changed:
    /// the dirty decision, the rebuild decision, the pane damage and the
    /// terminal-wide frame decision. The frame must present exactly the
    /// pane's own rect -- not `None` (the bug) and not `Full` (which would
    /// over-report and repaint siblings and chrome).
    #[test]
    fn an_image_opacity_change_in_an_idle_pane_presents_that_panes_rect() {
        use super::super::widget::{
            FullRebuildDamage, PriorVertexState, decide_full_rebuild, pane_damage_for_full_rebuild,
        };
        use crate::gui::frame_damage::{PaneDamageInput, compose_with_chrome_damage};
        use crate::gui::renderer::PaneDamageRect;

        let pane_rect = PaneDamageRect {
            x: 0,
            y: 0,
            width: 400,
            height: 300,
        };
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_bg_image = Some(recorded_bg_image_style_differing_in_opacity());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());
        let rebuild = decide_full_rebuild(
            outcome.rebuild,
            outcome.observations,
            PriorVertexState::of(&render_state),
        );
        assert_eq!(rebuild, Some(FullRebuildDamage::Full));

        let frame = crate::gui::frame_damage::decide_frame_damage(
            false,
            false,
            &[PaneDamageInput {
                bell_active: false,
                cursor_damage: pane_damage_for_full_rebuild(Some(pane_rect)),
                search_overlay_rects: Vec::new(),
            }],
        );
        let composed =
            compose_with_chrome_damage(frame, freminal_windowing::ChromeDamage::Unchanged);
        match composed {
            freminal_windowing::FrameDamage::Partial(rects) => assert_eq!(
                rects,
                vec![freminal_windowing::DamageRect {
                    x: pane_rect.x,
                    y: pane_rect.y,
                    width: pane_rect.width,
                    height: pane_rect.height,
                }]
            ),
            other => panic!("expected Partial bounded to the pane, got {other:?}"),
        }
    }

    #[test]
    fn dims_change_beats_cursor_change() {
        // A terminal resize AND a cursor-blink change happen on the same
        // frame: the stale-vertex-slivers hazard means `content_changed`
        // (via `dims_changed`) must veto the fast path.
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        cache.previous_term_width = snap.term_width + 1;
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.content_changed);
    }

    // ── content-changed selection auto-clear ────────────────

    /// Put a committed (not in-progress) selection on `view_state`.
    fn with_committed_selection(view_state: &mut ViewState) {
        view_state.selection.anchor = Some(LogicalCell {
            col: 2,
            row: RowNumber::new(1),
        });
        view_state.selection.end = Some(LogicalCell {
            col: 8,
            row: RowNumber::new(3),
        });
        view_state.selection.is_selecting = false;
        view_state.selection_committed_this_frame = false;
    }

    /// Bump exactly one entry of `snap.row_epochs`, simulating "this row's
    /// rendered content differs from whatever baseline the caller already
    /// captured" without touching `visible_chars` at all. Callers capture
    /// the baseline (typically via `settled_cache`) *before* calling this,
    /// so the bump is visible only to the epoch comparison, not to
    /// whichever `last_rendered_visible` the cache already recorded.
    fn bump_one_row_epoch(snap: &mut TerminalSnapshot) {
        let mut epochs = (*snap.row_epochs).to_vec();
        epochs[0] += 1;
        snap.row_epochs = Arc::from(epochs);
    }

    /// A spurious-clear regression, expressed against the epoch-based
    /// pre-filter that replaced the old sticky `content_changed` bool as
    /// the auto-clear's trigger. `rows_changed` is level-triggered against
    /// the last *rendered* frame, so — like the bool it replaced — a row
    /// epoch that differs does not by itself prove the *rendered* text
    /// moved: a change that reverts before the next rendered frame still
    /// shows up as "changed" here. That must not discard a selection; the
    /// confirmation comparison against `last_rendered_visible` is what actually decides.
    #[test]
    fn spurious_row_epoch_change_does_not_discard_a_selection() {
        let mut snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        // Bump the epoch *after* `settled_cache` captured the baseline, so
        // the pre-filter fires even though `last_rendered_visible` still
        // equals `snap.visible_chars` — the text has demonstrably not
        // moved since.
        bump_one_row_epoch(&mut snap);
        snap.scroll_changed = false;
        let mut view_state = ViewState::new();
        with_committed_selection(&mut view_state);
        let render_state = render_state_with_deco_verts(true);

        let _ = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(
            view_state.selection.has_selection(),
            "a row-epoch change contradicted by identical rendered text must \
             not clear the selection"
        );
    }

    /// The behaviour being preserved: when the text really did move, a stale
    /// highlight would sit over different content, so it is still discarded.
    #[test]
    fn genuine_content_change_still_discards_a_selection() {
        let mut snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        bump_one_row_epoch(&mut snap);
        snap.scroll_changed = false;
        // Last-rendered text differs from the snapshot's.
        cache.last_rendered_visible = Some(Arc::new(vec![
            freminal_common::buffer_states::tchar::TChar::Ascii(b'z'),
        ]));
        let mut view_state = ViewState::new();
        with_committed_selection(&mut view_state);
        let render_state = render_state_with_deco_verts(true);

        let _ = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(
            !view_state.selection.has_selection(),
            "a real content change must still clear the selection"
        );
    }

    /// A one-letter word from a double click is a selection; a real content
    /// change clears it like any other.
    #[test]
    fn genuine_content_change_discards_a_one_cell_unit_holding_text() {
        let mut snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        bump_one_row_epoch(&mut snap);
        snap.scroll_changed = false;
        cache.last_rendered_visible = Some(Arc::new(vec![
            freminal_common::buffer_states::tchar::TChar::Ascii(b'z'),
        ]));
        let mut view_state = ViewState::new();
        let cell = LogicalCell {
            col: 2,
            row: RowNumber::new(1),
        };
        view_state.selection.anchor = Some(cell);
        view_state.selection.end = Some(cell);
        view_state.selection.unit = Some(crate::gui::view_state::SelectionUnit {
            start: cell,
            end: cell,
            text: freminal_terminal_emulator::UnitText::Present,
        });
        assert!(view_state.selection.has_selection(), "setup");
        let render_state = render_state_with_deco_verts(true);

        let _ = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(!view_state.selection.has_selection());
        assert_eq!(view_state.selection.anchor, None);
    }

    /// A pure scroll never invalidates a selection: coordinates are
    /// stable logical row numbers, so the same text is still selected.
    #[test]
    fn scroll_change_does_not_discard_a_selection() {
        let mut snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        bump_one_row_epoch(&mut snap);
        snap.scroll_changed = true;
        cache.last_rendered_visible = Some(Arc::new(vec![
            freminal_common::buffer_states::tchar::TChar::Ascii(b'z'),
        ]));
        let mut view_state = ViewState::new();
        with_committed_selection(&mut view_state);
        let render_state = render_state_with_deco_verts(true);

        let _ = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(view_state.selection.has_selection());
    }

    /// Output landing on the same frame as the mouse
    /// release must not wipe the just-committed selection.
    #[test]
    fn selection_committed_this_frame_survives_a_genuine_content_change() {
        let mut snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        bump_one_row_epoch(&mut snap);
        snap.scroll_changed = false;
        cache.last_rendered_visible = Some(Arc::new(vec![
            freminal_common::buffer_states::tchar::TChar::Ascii(b'z'),
        ]));
        let mut view_state = ViewState::new();
        with_committed_selection(&mut view_state);
        view_state.selection_committed_this_frame = true;
        let render_state = render_state_with_deco_verts(true);

        let _ = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(view_state.selection.has_selection());
    }

    #[test]
    fn search_change_beats_cursor_change() {
        // The search match count changed AND the cursor blinked: the tint
        // is baked into vertices the fast path never touches, so
        // `search_changed` must veto `CursorOnly` -- but
        // it now yields `VertexRebuild::Bounded` rather than
        // `ReevaluateFullRebuild`, because the search overlay's own
        // highlight-row union bounds the damage.
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        // Any value that differs from this frame's epoch stands in for "the
        // search state changed since the last rendered frame".
        cache.previous_search_epoch = cache.previous_search_epoch.wrapping_add(1);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::Bounded);
        assert!(outcome.observations.search_changed);
    }

    /// A selection was made AND the cursor blinked on the same frame. The
    /// highlight is baked into vertices the fast path never touches, so
    /// `selection_changed` must veto `CursorOnly` -- that half of this
    /// test's original purpose is unchanged. What DID change:
    /// `selection_changed` alone no longer forces the *unbounded*
    /// `ReevaluateFullRebuild` -- it now takes `VertexRebuild::Bounded`,
    /// since `build_bounded_damage` can name the selection's screen-row
    /// span. Updated, not renamed: this test's real subject was always
    /// "selection vetoes the cursor-only fast path", and that is still
    /// exactly what it pins -- only the *value* selection now routes to
    /// changed from `ReevaluateFullRebuild` to `Bounded`.
    #[test]
    fn selection_change_beats_cursor_change() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        view_state.selection.anchor = Some(LogicalCell {
            col: 0,
            row: RowNumber::new(0),
        });
        view_state.selection.end = Some(LogicalCell {
            col: 3,
            row: RowNumber::new(0),
        });
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(
            outcome.rebuild,
            VertexRebuild::Bounded,
            "selection vetoes the CursorOnly fast path (unchanged), and \
             takes the bounded-damage path rather than the \
             unbounded ReevaluateFullRebuild it used to fall back to"
        );
        assert!(outcome.observations.selection_changed);
    }

    #[test]
    fn text_blink_change_beats_cursor_change() {
        // Text-blink visibility flipped AND the cursor blinked on the same
        // frame: a blink-phase change re-includes/excludes glyphs in the
        // foreground vertex buffer, so `text_blink_changed` must veto the
        // fast path even though it is a separate trigger from cursor-only.
        let mut snap = base_snapshot();
        snap.has_blinking_text = true;
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        view_state.text_blink_slow_visible = false;
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.text_blink_changed);
    }

    #[test]
    fn image_pixels_change_beats_cursor_change() {
        // A still image is visible whose pixel pointer was never recorded
        // in the cache (as if a store-level pixel mutation replaced it
        // without touching any cell or `run_mode`), AND the cursor
        // blinked: the pixel-mutation detector must veto the fast path
        // even though `image_frame_changed` stays false (the image is not
        // animated).
        let mut snap = base_snapshot();
        let image = InlineImage {
            id: 1,
            pixels: Arc::from(vec![1u8; 4]),
            pixel_format: freminal_terminal_emulator::ImagePixelFormat::Rgba8,
            width_px: 1,
            height_px: 1,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        };
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(image));
        snap.images = Some(Arc::new(images));
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.image_pixels_changed);
        assert!(!outcome.observations.image_frame_changed);
    }

    #[test]
    fn image_frame_change_beats_cursor_change() {
        // An animated image (3 frames, 40ms gap) ticks from frame 1 to
        // frame 2 (a tick takes one step, so a clock 50ms into a 40ms gap
        // advances exactly once) AND the cursor blinked on the same frame.
        // `last_rendered_image_pixel_ptrs` is pre-seeded with frame 2's
        // pixel pointer so the pixel-mutation detector agrees with what
        // the tick lands on and only `image_frame_changed` fires.
        let mut snap = base_snapshot();
        let frame2_pixels = Arc::<[u8]>::from(vec![2u8; 4]);
        let frame3_pixels = Arc::<[u8]>::from(vec![3u8; 4]);
        let image = InlineImage {
            id: 1,
            pixels: Arc::from(vec![1u8; 4]),
            pixel_format: freminal_terminal_emulator::ImagePixelFormat::Rgba8,
            width_px: 1,
            height_px: 1,
            frames: vec![
                ImageFrame {
                    pixels: Arc::clone(&frame2_pixels),
                    gap_ms: 40,
                    usage_hint: ImageUsageHint::Persistent,
                },
                ImageFrame {
                    pixels: Arc::clone(&frame3_pixels),
                    gap_ms: 40,
                    usage_hint: ImageUsageHint::Persistent,
                },
            ],
            root_gap_ms: 40,
            animation: AnimationControl {
                run_mode: AnimationRunMode::Running,
                loop_count: 1,
                ..AnimationControl::default()
            },
            usage_hint: ImageUsageHint::Persistent,
        };
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(image));
        snap.images = Some(Arc::new(images));

        let mut cache = settled_cache(&snap, true, solid());
        cache.last_rendered_image_pixel_ptrs.insert(
            ImageKey::new(BufferType::Primary, 1),
            Arc::as_ptr(&frame2_pixels).addr(),
        );

        let mut view_state = ViewState::new();
        view_state.seed_anim_clock_for_test(1, 1, Duration::from_millis(50), 0);
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.image_frame_changed);
        assert!(!outcome.observations.image_pixels_changed);
    }

    // ── palette-indexed image recolour ─────────────────────

    /// A 1x1 still image in `format`, with one pixel buffer of the matching
    /// size.
    fn still_image(format: freminal_terminal_emulator::ImagePixelFormat) -> InlineImage {
        InlineImage {
            id: 1,
            pixels: Arc::from(vec![5u8; format.bytes_per_pixel()]),
            pixel_format: format,
            width_px: 1,
            height_px: 1,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        }
    }

    /// `base_snapshot` showing one still image in `format`, plus a settled
    /// cache that has already uploaded exactly that image, so nothing but the
    /// test's own change can fire a trigger.
    fn snapshot_and_cache_with_image(
        format: freminal_terminal_emulator::ImagePixelFormat,
    ) -> (TerminalSnapshot, PaneRenderCache) {
        let mut snap = base_snapshot();
        let image = still_image(format);
        let ptr = Arc::as_ptr(&image.pixels).addr();
        let mut images = std::collections::HashMap::new();
        images.insert(1, Arc::new(image));
        snap.images = Some(Arc::new(images));
        let mut cache = settled_cache(&snap, true, solid());
        cache
            .last_rendered_image_pixel_ptrs
            .insert(ImageKey::new(BufferType::Primary, 1), ptr);
        (snap, cache)
    }

    #[test]
    fn a_screen_switch_to_a_same_id_image_sharing_its_pixels_forces_a_full_rebuild() {
        use freminal_terminal_emulator::ImagePixelFormat;

        // The cache has uploaded image 1 of the primary screen. The pane now
        // shows the alternate screen, whose image 1 is (as far as the pixel
        // pointer goes) indistinguishable: the very same buffer. Nothing else
        // changed, so the image signal alone has to carry the repaint.
        let (snap, cache) = snapshot_and_cache_with_image(ImagePixelFormat::Rgba8);
        let render_state = render_state_with_deco_verts(true);

        let mut view_state = ViewState::new();
        let steady = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );
        assert!(
            !steady.observations.image_pixels_changed,
            "precondition: the settled primary screen raises no image signal"
        );

        let mut switched = snap.clone();
        switched.active_screen = BufferType::Alternate;
        let mut view_state = ViewState::new();
        let outcome = call(
            &switched,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.image_pixels_changed);
    }

    #[test]
    fn a_screen_switch_between_same_id_images_with_different_pixels_forces_a_full_rebuild() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (snap, cache) = snapshot_and_cache_with_image(ImagePixelFormat::Rgba8);
        let mut switched = snap;
        switched.active_screen = BufferType::Alternate;
        let mut images = std::collections::HashMap::new();
        images.insert(
            1,
            Arc::new(InlineImage {
                pixels: Arc::from(vec![9u8; 4]),
                ..still_image(ImagePixelFormat::Rgba8)
            }),
        );
        switched.images = Some(Arc::new(images));
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &switched,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
        );

        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(outcome.observations.image_pixels_changed);
    }

    /// `snap` with its OSC 12 cursor colour set, nothing else touched.
    fn with_cursor_colour(snap: &TerminalSnapshot) -> TerminalSnapshot {
        let mut recoloured = snap.clone();
        recoloured.cursor_colors.cursor = ColorSetting::Fixed((1, 2, 3));
        recoloured
    }

    #[test]
    fn a_cursor_colour_change_forces_a_full_rebuild_while_an_indexed_image_is_visible() {
        use super::super::widget::{FullRebuildDamage, PriorVertexState, decide_full_rebuild};
        use freminal_terminal_emulator::ImagePixelFormat;

        for format in [ImagePixelFormat::Indexed8, ImagePixelFormat::IndexedAlpha16] {
            let (snap, cache) = snapshot_and_cache_with_image(format);
            let mut view_state = ViewState::new();
            let render_state = render_state_with_deco_verts(true);

            // Control: a blink alone, with the image visible, is still a
            // cursor-only frame, so the change below is attributable to the
            // colour and nothing else.
            let control = call(
                &snap,
                &mut view_state,
                &cache,
                &render_state,
                false,
                solid(),
            );
            assert_eq!(control.rebuild, VertexRebuild::CursorOnly, "{format:?}");
            assert!(!control.observations.indexed_image_colors_changed);

            let recoloured = with_cursor_colour(&snap);
            let outcome = call(
                &recoloured,
                &mut view_state,
                &cache,
                &render_state,
                true,
                solid(),
            );

            assert!(outcome.cursor_state_changed, "{format:?}");
            assert!(
                outcome.observations.indexed_image_colors_changed,
                "{format:?}"
            );
            assert!(!outcome.observations.content_changed, "{format:?}");
            assert!(!outcome.observations.image_pixels_changed, "{format:?}");
            assert_eq!(
                outcome.rebuild,
                VertexRebuild::ReevaluateFullRebuild,
                "{format:?}: the cursor-only path never uploads image textures"
            );
            assert_eq!(
                decide_full_rebuild(
                    outcome.rebuild,
                    outcome.observations,
                    PriorVertexState::Built
                ),
                Some(FullRebuildDamage::Full),
                "{format:?}: the signal alone must run the full rebuild"
            );
        }
    }

    #[test]
    fn a_cursor_colour_change_stays_cursor_only_without_an_indexed_image() {
        use freminal_terminal_emulator::ImagePixelFormat;

        // No images at all, and a direct-colour image: neither may leave
        // the cursor-only path for an OSC 12 change.
        let (rgba_snap, rgba_cache) = snapshot_and_cache_with_image(ImagePixelFormat::Rgba8);
        let plain_snap = base_snapshot();
        let plain_cache = settled_cache(&plain_snap, true, solid());

        for (name, snap, cache) in [
            ("no images", plain_snap, plain_cache),
            ("rgba image", rgba_snap, rgba_cache),
        ] {
            let recoloured = with_cursor_colour(&snap);
            let mut view_state = ViewState::new();
            let render_state = render_state_with_deco_verts(true);

            let outcome = call(
                &recoloured,
                &mut view_state,
                &cache,
                &render_state,
                true,
                solid(),
            );

            assert!(outcome.cursor_state_changed, "{name}");
            assert!(!outcome.observations.indexed_image_colors_changed, "{name}");
            assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly, "{name}");
        }
    }

    #[test]
    fn a_cursor_colour_change_vetoes_a_bounded_rebuild_while_an_indexed_image_is_visible() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (snap, cache) = snapshot_and_cache_with_image(ImagePixelFormat::Indexed8);
        let mut view_state = ViewState::new();
        let render_state = render_state_built_with_empty_deco_verts();

        // Control: the one changed row alone is bounded.
        let mut rows_only = snap.clone();
        bump_one_row_epoch(&mut rows_only);
        let control = call(
            &rows_only,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );
        assert_eq!(control.rebuild, VertexRebuild::Bounded);

        let mut changed = with_cursor_colour(&snap);
        bump_one_row_epoch(&mut changed);
        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(outcome.observations.indexed_image_colors_changed);
        assert_eq!(
            outcome.rebuild,
            VertexRebuild::ReevaluateFullRebuild,
            "the image quads sit outside the changed row, so the row bound is incomplete"
        );
    }

    #[test]
    fn a_missing_cursor_colour_baseline_counts_as_changed_for_an_indexed_image() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (snap, mut cache) = snapshot_and_cache_with_image(ImagePixelFormat::Indexed8);
        cache.last_rebuild_cursor_colors = None;
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert!(outcome.observations.indexed_image_colors_changed);
    }

    #[test]
    fn invalidating_content_clears_the_cursor_colour_baseline() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());
        assert!(cache.last_rebuild_cursor_colors.is_some());

        cache.invalidate_content();

        assert!(cache.last_rebuild_cursor_colors.is_none());
    }

    #[test]
    fn the_cursor_only_path_does_not_advance_the_indexed_image_baseline() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (snap, mut cache) = snapshot_and_cache_with_image(ImagePixelFormat::Indexed8);
        let baseline = cache.last_rebuild_cursor_colors;
        let recoloured = with_cursor_colour(&snap);

        // The frame is drawn (cursor-only paths record the cursor baselines
        // exactly like this), which moves `previous_cursor_colors`...
        cache.record_cursor_frame(drawn_frame(&recoloured, solid(), CursorFocus::Focused));
        assert_eq!(
            cache.previous_cursor_colors.cursor,
            ColorSetting::Fixed((1, 2, 3))
        );

        // ...but not the colours the image was uploaded under, so the image
        // is still seen as stale on the next frame.
        assert_eq!(cache.last_rebuild_cursor_colors, baseline);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(
            &recoloured,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );
        assert!(
            !outcome.cursor_state_changed,
            "the cursor itself is settled"
        );
        assert!(outcome.observations.indexed_image_colors_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn a_rebuild_that_records_the_new_cursor_colours_settles_the_indexed_image() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (snap, mut cache) = snapshot_and_cache_with_image(ImagePixelFormat::Indexed8);
        let recoloured = with_cursor_colour(&snap);
        // What the full-rebuild block records.
        cache.last_rebuild_cursor_colors = Some(CursorImageColors::of(
            &recoloured.theme,
            &recoloured.resolved_colors,
            recoloured.cursor_colors,
        ));
        cache.previous_cursor_colors = recoloured.cursor_colors;
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &recoloured,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(!outcome.observations.indexed_image_colors_changed);
    }

    #[test]
    fn a_resolved_colour_change_forces_a_full_rebuild_for_an_indexed_image() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (snap, cache) = snapshot_and_cache_with_image(ImagePixelFormat::Indexed8);
        let changed = with_recoloured_palette(&snap);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(
            outcome.observations.content_changed,
            "OSC 4/10/11/17/19 reach an indexed image through the existing trigger"
        );
        assert!(!outcome.observations.indexed_image_colors_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    #[test]
    fn a_theme_change_forces_a_full_rebuild_for_an_indexed_image() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (snap, cache) = snapshot_and_cache_with_image(ImagePixelFormat::Indexed8);
        let mut changed = snap;
        changed.theme = (&freminal_common::themes::CATPPUCCIN_LATTE).into();
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &changed,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(
            outcome.observations.content_changed,
            "a theme switch reaches an indexed image through the existing trigger"
        );
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    /// A focus switch (here: the pane lost focus) changes the cursor's shape
    /// while its visibility and position stay constant. That must still take
    /// the cursor-only rebuild, or the stale solid quad would be presented.
    #[test]
    fn focus_only_change_takes_the_cursor_only_path() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        // `InactivePane` is what resolves to `Hollow`; a `Focused` +
        // `Hollow` pair is one `show()` never produces.
        let outcome = call_with_trail(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            true,
            CursorAppearance::Hollow,
            TrailProbe {
                focus: CursorFocus::InactivePane,
                trail_enabled: false,
            },
        );

        assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly);
        assert!(outcome.cursor_state_changed);
        assert_eq!(outcome.cursor_appearance, CursorAppearance::Hollow);
    }

    /// The reverse switch (hollow back to solid on regaining focus) is also a
    /// cursor-state change.
    #[test]
    fn regaining_focus_takes_the_cursor_only_path() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, CursorAppearance::Hollow);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly);
        assert!(outcome.cursor_state_changed);
        assert_eq!(outcome.cursor_appearance, solid());
    }

    /// A steady hollow cursor is settled: repeating the same appearance with
    /// the same blink phase reports no cursor-state change.
    #[test]
    fn steady_hollow_cursor_does_not_retrigger() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, CursorAppearance::Hollow);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call_with_trail(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            true,
            CursorAppearance::Hollow,
            TrailProbe {
                focus: CursorFocus::InactivePane,
                trail_enabled: false,
            },
        );

        assert!(!outcome.cursor_state_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    /// The blink-phase pin: a non-focused cursor does not blink, so
    /// the raw clock flipping to its off half must NOT register as a cursor
    /// state change -- otherwise a hollow/steady cursor would cost a
    /// cursor-only frame and a repaint every half second. The outcome
    /// reports the pinned phase, which is what the caller draws and caches.
    #[test]
    fn raw_blink_flip_does_not_change_state_for_non_focused_cursors() {
        for focus in [CursorFocus::InactivePane, CursorFocus::UnfocusedWindow] {
            let snap = base_snapshot();
            // The cache holds the pinned `On` phase from the last frame.
            let cache = settled_cache(&snap, true, CursorAppearance::Hollow);
            let mut view_state = ViewState::new();
            let render_state = render_state_with_deco_verts(true);

            let outcome = call_with_trail(
                &snap,
                &mut view_state,
                &cache,
                &render_state,
                // Raw blink clock: off half.
                false,
                CursorAppearance::Hollow,
                TrailProbe {
                    focus,
                    trail_enabled: false,
                },
            );

            assert!(
                !outcome.cursor_state_changed,
                "{focus:?}: a raw blink flip must not be a cursor-state change"
            );
            assert_eq!(outcome.cursor_blink_phase, CursorBlinkPhase::On);
        }
    }

    /// Control for the pin: the very same raw flip against the very same
    /// cache IS a cursor-state change for a focused cursor, which honours its
    /// blink cycle, and the outcome reports the raw (off) phase.
    #[test]
    fn raw_blink_flip_changes_state_for_a_focused_cursor() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call_with_trail(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            false,
            solid(),
            TrailProbe {
                focus: CursorFocus::Focused,
                trail_enabled: false,
            },
        );

        assert!(outcome.cursor_state_changed);
        assert_eq!(outcome.cursor_blink_phase, CursorBlinkPhase::Off);
    }

    /// A pane whose application hid the cursor (DECTCEM off) resolves to
    /// `Hidden` even when unfocused with a hollow preference, and a pane that
    /// already was hidden stays settled -- no cursor-only rebuild.
    #[test]
    fn dectcem_off_inactive_pane_stays_hidden() {
        let snap = base_snapshot();
        let appearance = resolve_cursor_appearance(&CursorAppearanceInputs {
            snapshot_visible: CursorVisibility::Hidden,
            echo: EchoState::Normal,
            focus: CursorFocus::InactivePane,
            style: CursorVisualStyle::default(),
            unfocused_style: UnfocusedCursorStyle::Hollow,
        });
        assert_eq!(appearance, CursorAppearance::Hidden);

        let cache = settled_cache(&snap, true, CursorAppearance::Hidden);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            true,
            appearance,
        );

        assert!(!outcome.cursor_state_changed);
        assert_eq!(outcome.cursor_appearance, CursorAppearance::Hidden);
    }

    /// Fold/off-screen visibility maps ANY visible appearance to `Hidden`,
    /// hollow included, and that is itself a cursor-state change.
    #[test]
    fn hollow_cursor_off_screen_resolves_to_hidden() {
        let mut snap = base_snapshot();
        snap.cursor_pos.y = 50;
        let cache = settled_cache(&snap, true, CursorAppearance::Hollow);
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            true,
            CursorAppearance::Hollow,
        );

        assert_eq!(outcome.cursor_appearance, CursorAppearance::Hidden);
        assert!(outcome.cursor_state_changed);
    }

    /// What `show()` records for a drawn frame whose cursor state is exactly
    /// what [`call_with_trail`] would have been given for `snap`.
    fn drawn_frame(
        snap: &TerminalSnapshot,
        appearance: CursorAppearance,
        focus: CursorFocus,
    ) -> CursorFrame {
        CursorFrame::Drawn(DrawnCursor {
            blink_phase: CursorBlinkPhase::On,
            focus,
            pos: snap.cursor_pos,
            appearance,
            colors: snap.cursor_colors,
            origin: None,
            quad: None,
        })
    }

    /// A cursor move that arrives on a skipped frame must still
    /// be reported by the next frame. The skipped frame draws nothing, so its
    /// cursor must not become the baseline; otherwise the next, otherwise
    /// unchanged, frame sees "no change" and the old cursor stays on screen.
    ///
    /// The skipped frame is modelled by `record_cursor_frame(Skipped)`. The
    /// `show()` wiring that chooses `Skipped` when `snap.skip_draw` is set
    /// needs a live egui `Ui` and GL context and is not covered here.
    #[test]
    fn cursor_move_on_a_skipped_frame_is_still_a_change_on_the_next_frame() {
        let settled = base_snapshot();
        let mut cache = settled_cache(&settled, true, solid());
        let mut moved = base_snapshot();
        moved.cursor_pos.x = 3;
        moved.cursor_pos.y = 2;

        // The skipped frame carried the move; nothing was drawn.
        cache.record_cursor_frame(CursorFrame::Skipped);

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(
            &moved,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(outcome.cursor_state_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly);
        assert!(!outcome.observations.content_changed);
    }

    /// Control for the test above: had the same frame been *drawn*, the move
    /// would have been presented and the next frame is settled. This is what
    /// proves the skipped-frame test is sensitive to the baseline update.
    #[test]
    fn cursor_move_on_a_drawn_frame_is_settled_on_the_next_frame() {
        let settled = base_snapshot();
        let mut cache = settled_cache(&settled, true, solid());
        let mut moved = base_snapshot();
        moved.cursor_pos.x = 3;
        moved.cursor_pos.y = 2;

        cache.record_cursor_frame(drawn_frame(&moved, solid(), CursorFocus::Focused));

        // The drawn frame also left the visual position on the moved cursor.
        let mut view_state = ViewState::new();
        view_state.cursor_visual_col = 3.0;
        view_state.cursor_visual_row = 2.0;
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(
            &moved,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(!outcome.cursor_state_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    /// A focus-driven appearance change (solid -> hollow) on a skipped frame
    /// is likewise still a change on the next frame.
    #[test]
    fn appearance_change_on_a_skipped_frame_is_still_a_change_on_the_next_frame() {
        let snap = base_snapshot();
        let mut cache = settled_cache(&snap, true, solid());

        cache.record_cursor_frame(CursorFrame::Skipped);

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let outcome = call_with_trail(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            true,
            CursorAppearance::Hollow,
            TrailProbe {
                focus: CursorFocus::InactivePane,
                trail_enabled: false,
            },
        );

        assert!(outcome.cursor_state_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly);
        assert_eq!(outcome.cursor_appearance, CursorAppearance::Hollow);
    }

    /// A cursor colour override change on a skipped frame is still a change
    /// on the next frame.
    #[test]
    fn colour_change_on_a_skipped_frame_is_still_a_change_on_the_next_frame() {
        let settled = base_snapshot();
        let mut cache = settled_cache(&settled, true, solid());
        let mut recoloured = base_snapshot();
        recoloured.cursor_colors.cursor = ColorSetting::Fixed((1, 2, 3));

        cache.record_cursor_frame(CursorFrame::Skipped);

        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let outcome = call(
            &recoloured,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
        );

        assert!(outcome.cursor_state_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly);
    }

    /// A drawn frame advances every cursor baseline, and a skipped frame
    /// afterwards changes none of them.
    #[test]
    fn only_a_drawn_frame_advances_the_cursor_baselines() {
        let mut cache = PaneRenderCache::new();
        let mut snap = base_snapshot();
        snap.cursor_pos.x = 4;
        snap.cursor_colors.cursor = ColorSetting::Fixed((9, 8, 7));

        cache.record_cursor_frame(CursorFrame::Drawn(DrawnCursor {
            blink_phase: CursorBlinkPhase::Off,
            focus: CursorFocus::InactivePane,
            pos: snap.cursor_pos,
            appearance: CursorAppearance::Hollow,
            colors: snap.cursor_colors,
            origin: None,
            quad: None,
        }));

        assert_eq!(cache.previous_cursor_blink_phase, CursorBlinkPhase::Off);
        assert_eq!(cache.previous_cursor_focus, CursorFocus::InactivePane);
        assert_eq!(cache.previous_cursor_pos, snap.cursor_pos);
        assert_eq!(cache.previous_cursor_appearance, CursorAppearance::Hollow);
        assert_eq!(
            cache.previous_cursor_colors.cursor,
            ColorSetting::Fixed((9, 8, 7))
        );

        cache.record_cursor_frame(CursorFrame::Skipped);

        assert_eq!(cache.previous_cursor_blink_phase, CursorBlinkPhase::Off);
        assert_eq!(cache.previous_cursor_focus, CursorFocus::InactivePane);
        assert_eq!(cache.previous_cursor_pos, snap.cursor_pos);
        assert_eq!(cache.previous_cursor_appearance, CursorAppearance::Hollow);
        assert_eq!(
            cache.previous_cursor_colors.cursor,
            ColorSetting::Fixed((9, 8, 7))
        );
    }

    /// Draw params for a cursor at a fractional visual position, as a
    /// trail-animated cursor has mid-flight.
    fn quad_params(x_scale: f32) -> CursorDrawParams {
        CursorDrawParams {
            appearance: solid(),
            col: 2.5,
            row: 1.25,
            color: [1.0, 1.0, 1.0, 1.0],
            x_scale,
            blink_on: CursorBlinkPhase::On,
            block: None,
            extras: Vec::new(),
        }
    }

    /// The quad rect is the builders' own pixel origin plus one cell of
    /// extent, at a fractional position.
    #[test]
    fn cursor_quad_rect_of_matches_pixel_origin_and_one_cell() {
        let params = quad_params(1.0);
        let (ox, oy) = params.pixel_origin(10, 20);

        let rect = CursorQuadRect::of(&params, 10, 20, WHOLE_SURFACE);

        assert_eq!(rect.x.to_bits(), ox.to_bits());
        assert_eq!(rect.y.to_bits(), oy.to_bits());
        assert_eq!(rect.x.to_bits(), 25.0_f32.to_bits());
        assert_eq!(rect.y.to_bits(), 25.0_f32.to_bits());
        assert_eq!(rect.width.to_bits(), 10.0_f32.to_bits());
        assert_eq!(rect.height.to_bits(), 20.0_f32.to_bits());
    }

    /// On a double-width row both the origin x and the width double, so the
    /// rect covers the magnified cursor; the y extent is unaffected.
    #[test]
    fn cursor_quad_rect_of_doubles_x_origin_and_width_on_a_double_width_row() {
        let rect = CursorQuadRect::of(&quad_params(2.0), 10, 20, WHOLE_SURFACE);

        assert_eq!(rect.x.to_bits(), 50.0_f32.to_bits());
        assert_eq!(rect.y.to_bits(), 25.0_f32.to_bits());
        assert_eq!(rect.width.to_bits(), 20.0_f32.to_bits());
        assert_eq!(rect.height.to_bits(), 20.0_f32.to_bits());
    }

    /// The draw params of a cursor on a cell of a block four columns wide and
    /// two rows tall whose top-left cell is column 4 of row 6, at cell size
    /// 10 by 20: the block is x 40 to 80, y 120 to 160.
    fn block_params(at: (usize, usize), top_row: f32) -> CursorDrawParams {
        CursorDrawParams {
            appearance: solid(),
            col: f32::from(u8::try_from(4 + at.0).unwrap()),
            row: top_row + f32::from(u8::try_from(at.1).unwrap()),
            color: [1.0, 1.0, 1.0, 1.0],
            x_scale: 1.0,
            blink_on: CursorBlinkPhase::On,
            block: Some(crate::gui::renderer::CursorBlockExtent {
                cells_left: at.0,
                rows_above: at.1,
                columns: 4,
                rows: 2,
            }),
            extras: Vec::new(),
        }
    }

    fn ordinary_params(col: f32, row: f32) -> CursorDrawParams {
        CursorDrawParams {
            col,
            row,
            ..quad_params(1.0)
        }
    }

    /// The rect of a cursor on any cell of a block is the whole block's.
    #[test]
    fn cursor_quad_rect_of_a_block_cell_is_the_whole_block() {
        for at in [(0, 0), (3, 0), (0, 1), (2, 1)] {
            let rect = CursorQuadRect::of(&block_params(at, 6.0), 10, 20, WHOLE_SURFACE);
            assert_eq!(rect.as_damage_cell(), (40.0, 120.0, 40.0, 40.0), "{at:?}");
        }
    }

    /// A pane too large for any test cursor to reach its edge.
    const WHOLE_SURFACE: (f32, f32) = (f32::MAX, f32::MAX);

    /// A cursor reaching past the pane's right or bottom edge damages only the
    /// part inside it, so a split's sibling pane or the chrome beside it is
    /// never named.
    #[test]
    fn cursor_quad_rect_of_a_block_past_the_pane_edges_is_clamped_to_them() {
        // The block is x 40..80, y 120..160; the pane ends at 60 by 150.
        let rect = CursorQuadRect::of(&block_params((0, 0), 6.0), 10, 20, (60.0, 150.0));
        assert_eq!(rect.as_damage_cell(), (40.0, 120.0, 20.0, 30.0));
        // Wholly past an edge it has no extent at all.
        let beyond = CursorQuadRect::of(&block_params((0, 0), 6.0), 10, 20, (30.0, 150.0));
        assert_eq!(beyond.as_damage_cell(), (40.0, 120.0, 0.0, 30.0));
    }

    /// The drawn rect is bounded the same way.
    #[test]
    fn a_drawn_cursor_rect_is_clamped_to_the_pane_too() {
        let params = block_params((0, 0), 6.0);
        let some = CursorVertRange { start: 0, len: 6 };
        let rect = CursorQuadRect::drawn(&params, 10, 20, some, (60.0, 150.0));
        assert_eq!(
            rect.map(CursorQuadRect::as_damage_cell),
            Some((40.0, 120.0, 20.0, 30.0))
        );
    }

    /// A block whose top row is above the pane damages only the part inside it.
    #[test]
    fn cursor_quad_rect_of_a_block_partly_above_the_pane_is_clamped_to_it() {
        let rect = CursorQuadRect::of(&block_params((0, 1), -1.0), 10, 20, WHOLE_SURFACE);
        assert_eq!(rect.as_damage_cell(), (40.0, 0.0, 40.0, 20.0));
    }

    /// Moving the cursor off a block damages the whole block it left, so the
    /// large cursor leaves no residue.
    #[test]
    fn moving_off_a_block_damages_the_whole_previous_block() {
        use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};
        let mut cache = PaneRenderCache::new();
        let range = CursorVertRange { start: 0, len: 6 };
        let on_block = block_params((2, 1), 6.0);
        cache.previous_cursor_quad = CursorQuadRect::drawn(&on_block, 10, 20, range, WHOLE_SURFACE);

        let current = CursorQuadRect::of(&ordinary_params(1.0, 1.0), 10, 20, WHOLE_SURFACE);
        let damage = super::super::widget::cursor_only_damage(
            current,
            cache.previous_cursor_quad,
            0.0,
            0.0,
            800,
        );

        let whole_block = PaneDamageRect::from_cursor_cells(
            0.0,
            0.0,
            800,
            &[current.as_damage_cell(), (40.0, 120.0, 40.0, 40.0)],
        );
        assert_eq!(damage, PaneFrameDamage::CursorOnly(whole_block));
        // One cell of the block would not have covered it.
        let one_cell = PaneDamageRect::from_cursor_cells(
            0.0,
            0.0,
            800,
            &[current.as_damage_cell(), (60.0, 140.0, 10.0, 20.0)],
        );
        assert_ne!(whole_block, one_cell);
    }

    /// Damage for a cursor that stays in its block is that block's rectangle
    /// and no more: bounded, never the pane.
    #[test]
    fn damage_for_a_cursor_on_a_block_is_bounded_to_the_block() {
        use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};
        let rect = CursorQuadRect::of(&block_params((1, 0), 6.0), 10, 20, WHOLE_SURFACE);
        let damage = super::super::widget::cursor_only_damage(rect, Some(rect), 0.0, 0.0, 800);
        let bounded =
            PaneDamageRect::from_cursor_cells(0.0, 0.0, 800, &[(40.0, 120.0, 40.0, 40.0)]);
        assert_eq!(damage, PaneFrameDamage::CursorOnly(bounded));
        assert!(bounded.is_some(), "a rect, not the whole window");
    }

    /// A blinked-off large cursor draws no quad, so nothing is recorded as on
    /// screen to erase; the on phase records the block.
    #[test]
    fn the_blink_phase_decides_whether_the_block_is_recorded() {
        let mut params = block_params((0, 0), 6.0);
        let on = CursorVertRange { start: 0, len: 6 };
        let off = CursorVertRange { start: 0, len: 0 };
        assert_eq!(
            CursorQuadRect::drawn(&params, 10, 20, off, WHOLE_SURFACE),
            None
        );
        params.blink_on = CursorBlinkPhase::On;
        assert_eq!(
            CursorQuadRect::drawn(&params, 10, 20, on, WHOLE_SURFACE)
                .map(CursorQuadRect::as_damage_cell),
            Some((40.0, 120.0, 40.0, 40.0))
        );
    }

    /// A quad is reported only when the builder emitted cursor floats.
    #[test]
    fn cursor_quad_rect_drawn_follows_the_builders_range_length() {
        let params = quad_params(1.0);
        let none = CursorVertRange { start: 7, len: 0 };
        let some = CursorVertRange { start: 7, len: 6 };

        assert_eq!(
            CursorQuadRect::drawn(&params, 10, 20, none, WHOLE_SURFACE),
            None
        );
        assert_eq!(
            CursorQuadRect::drawn(&params, 10, 20, some, WHOLE_SURFACE),
            Some(CursorQuadRect::of(&params, 10, 20, WHOLE_SURFACE))
        );
    }

    /// The damage tuple is `(x, y, width, height)` in that order.
    #[test]
    fn cursor_quad_rect_as_damage_cell_is_x_y_width_height() {
        let rect = CursorQuadRect {
            x: 1.0,
            y: 2.0,
            width: 3.0,
            height: 4.0,
        };

        assert_eq!(rect.as_damage_cell(), (1.0, 2.0, 3.0, 4.0));
    }

    /// A drawn frame records its quad, a skipped frame leaves it, and a drawn
    /// frame with no quad (cursor hidden or blinked off) clears it.
    #[test]
    fn record_cursor_frame_tracks_the_drawn_quad() {
        let mut cache = PaneRenderCache::new();
        let snap = base_snapshot();
        let rect = CursorQuadRect {
            x: 5.0,
            y: 6.0,
            width: 7.0,
            height: 8.0,
        };
        let drawn = |quad| {
            CursorFrame::Drawn(DrawnCursor {
                blink_phase: CursorBlinkPhase::On,
                focus: CursorFocus::Focused,
                pos: snap.cursor_pos,
                appearance: solid(),
                colors: CursorColors::default(),
                origin: None,
                quad,
            })
        };
        assert_eq!(cache.previous_cursor_quad, None);

        cache.record_cursor_frame(drawn(Some(rect)));
        assert_eq!(cache.previous_cursor_quad, Some(rect));

        cache.record_cursor_frame(CursorFrame::Skipped);
        assert_eq!(cache.previous_cursor_quad, Some(rect));

        cache.record_cursor_frame(drawn(None));
        assert_eq!(cache.previous_cursor_quad, None);
    }

    /// Drive two consecutive frames with the trail enabled: the first
    /// observes the cursor at the origin, the second after it moved to
    /// `(3, 2)`. Returns whether the second frame reports a trail in
    /// progress, and the view state for position assertions.
    fn move_cursor_with_trail(focus: CursorFocus) -> (bool, ViewState) {
        let first = base_snapshot();
        let cache = settled_cache(&first, true, solid());
        let mut view_state = ViewState::new();
        let render_state = render_state_with_deco_verts(true);
        let probe = TrailProbe {
            focus,
            trail_enabled: true,
        };

        call_with_trail(
            &first,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
            probe,
        );
        std::thread::sleep(Duration::from_millis(5));

        let mut moved = base_snapshot();
        moved.cursor_pos = freminal_common::buffer_states::cursor::CursorPos { x: 3, y: 2 };
        let outcome = call_with_trail(
            &moved,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
            probe,
        );
        (outcome.cursor_animating, view_state)
    }

    /// Control: a focused pane with the trail enabled still glides toward a
    /// moved cursor (focused behaviour is unchanged).
    #[test]
    fn focused_pane_animates_trail_after_cursor_move() {
        let (animating, view_state) = move_cursor_with_trail(CursorFocus::Focused);

        assert!(animating, "a focused cursor must still glide");
        assert!(
            view_state.cursor_visual_col < 3.0,
            "the visual position must lag the target mid-glide"
        );
    }

    /// An inactive pane draws a steady hollow cursor, so its trail must not
    /// animate (it would only keep waking the repaint scheduler).
    #[test]
    fn inactive_pane_does_not_animate_trail_after_cursor_move() {
        let (animating, view_state) = move_cursor_with_trail(CursorFocus::InactivePane);

        assert!(!animating);
        assert!((view_state.cursor_visual_col - 3.0).abs() < f32::EPSILON);
        assert!((view_state.cursor_visual_row - 2.0).abs() < f32::EPSILON);
    }

    /// An unfocused window likewise stops animating the trail.
    #[test]
    fn unfocused_window_does_not_animate_trail_after_cursor_move() {
        let (animating, view_state) = move_cursor_with_trail(CursorFocus::UnfocusedWindow);

        assert!(!animating);
        assert!((view_state.cursor_visual_col - 3.0).abs() < f32::EPSILON);
        assert!((view_state.cursor_visual_row - 2.0).abs() < f32::EPSILON);
    }

    /// A view state mid-trail whose visual position is `visual_col` columns
    /// from a target equal to the settled cache's cursor (the origin), with
    /// the glide clock running.
    fn trailing_view_state(visual_col: f32) -> ViewState {
        let mut view_state = ViewState::new();
        view_state.cursor_visual_col = visual_col;
        view_state.cursor_visual_row = 0.0;
        view_state.cursor_target_col = 0.0;
        view_state.cursor_target_row = 0.0;
        view_state.cursor_last_frame = Some(std::time::Instant::now());
        view_state
    }

    /// The glide's final frame snaps the visual position onto the target
    /// (it was within 0.01 cell) while the real cursor did not move. The
    /// quad drawn last frame was up to 0.01 cell short, so this frame must
    /// take the cursor-only path and draw the final quad; otherwise the quad
    /// stays short of its target until the cursor next changes.
    #[test]
    fn trail_converging_frame_takes_the_cursor_only_path() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = trailing_view_state(0.005);
        let render_state = render_state_with_deco_verts(true);

        let outcome = call_with_trail(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
            TrailProbe {
                focus: CursorFocus::Focused,
                trail_enabled: true,
            },
        );

        assert!(!outcome.cursor_animating, "the glide ends on this frame");
        assert_eq!(view_state.cursor_visual_col.to_bits(), 0.0_f32.to_bits());
        assert!(outcome.cursor_state_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::CursorOnly);
    }

    /// Once the visual position already equals the target nothing moves, so
    /// the frame reports no cursor change: the converging-frame redraw must
    /// not turn into an endless repaint.
    #[test]
    fn trail_settled_frame_is_not_a_cursor_change() {
        let snap = base_snapshot();
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = trailing_view_state(0.0);
        let render_state = render_state_with_deco_verts(true);

        let outcome = call_with_trail(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
            TrailProbe {
                focus: CursorFocus::Focused,
                trail_enabled: true,
            },
        );

        assert!(!outcome.cursor_animating);
        assert!(!outcome.cursor_state_changed);
        assert_eq!(outcome.rebuild, VertexRebuild::ReevaluateFullRebuild);
    }

    /// The outcome's text recolouring for a `cursor_text` of `Fixed` over a
    /// view state `visual_col` columns short of the cursor, trail enabled.
    fn cursor_text_while_trailing(visual_col: f32) -> (bool, Option<CursorTextRecolour>) {
        let mut snap = base_snapshot();
        snap.cursor_colors.text = ColorSetting::Fixed((9, 9, 9));
        let cache = settled_cache(&snap, true, solid());
        let mut view_state = trailing_view_state(visual_col);
        let render_state = render_state_with_deco_verts(true);
        let outcome = call_with_trail(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
            TrailProbe {
                focus: CursorFocus::Focused,
                trail_enabled: true,
            },
        );
        (outcome.cursor_animating, outcome.cursor_text)
    }

    /// While the trail glides toward the cursor's cell the block is not over
    /// that cell's glyph, so nothing is recoloured; once the glide has ended
    /// (the final snapping frame included) the glyph is.
    #[test]
    fn the_cursor_text_is_recoloured_only_once_the_trail_has_settled() {
        let (animating, text) = cursor_text_while_trailing(0.5);
        assert!(animating);
        assert_eq!(text, None, "no recolour while the block glides");

        let (animating, text) = cursor_text_while_trailing(0.005);
        assert!(!animating, "the glide ends on this frame");
        assert!(text.is_some(), "recoloured on the snapping frame");

        let (animating, text) = cursor_text_while_trailing(0.0);
        assert!(!animating);
        assert!(text.is_some(), "recoloured once settled");
    }

    /// Both transitions change the recoloured text, so the foreground is
    /// rebuilt (bounded) at the start and at the end of a glide.
    #[test]
    fn a_glide_toggles_the_cursor_text_change_signal() {
        let mut snap = base_snapshot();
        snap.cursor_colors.text = ColorSetting::Fixed((9, 9, 9));
        let mut cache = settled_cache(&snap, true, solid());
        let render_state = render_state_with_deco_verts(true);
        let probe = TrailProbe {
            focus: CursorFocus::Focused,
            trail_enabled: true,
        };

        // The last drawn frame recoloured the glyph (settled).
        let (_, settled) = cursor_text_while_trailing(0.0);
        cache.previous_cursor_text = settled;
        let mut view_state = trailing_view_state(0.5);
        let outcome = call_with_trail(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
            probe,
        );
        assert_eq!(outcome.cursor_text, None);
        assert!(
            outcome.observations.text_overrides_changed,
            "the recolour is dropped when the glide starts"
        );

        // The glide's last frame was drawn with no recolour; settling restores it.
        cache.previous_cursor_text = None;
        let mut view_state = trailing_view_state(0.0);
        let outcome = call_with_trail(
            &snap,
            &mut view_state,
            &cache,
            &render_state,
            true,
            solid(),
            probe,
        );
        assert!(outcome.cursor_text.is_some());
        assert!(
            outcome.observations.text_overrides_changed,
            "the recolour returns when the glide ends"
        );
    }

    /// A finished block whose output rows are `output_start..=end` (logical
    /// row numbers, equal to buffer indices because the snapshot's `row_base`
    /// is zero).
    fn finished_block(
        prompt: u64,
        output_start: u64,
        end: u64,
    ) -> freminal_common::buffer_states::command_block::CommandBlock {
        use freminal_common::buffer_states::command_block::{CommandBlock, CommandBlockId};
        use std::time::SystemTime;
        CommandBlock {
            id: CommandBlockId::next(),
            key: MarkerKey::freminal("t"),
            prompt_start_row: RowNumber::new(prompt),
            command_start_row: Some(RowNumber::new(prompt)),
            output_start_row: Some(RowNumber::new(output_start)),
            end_row: Some(RowNumber::new(end)),
            exit_code: Some(0),
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH),
            verdict: freminal_common::buffer_states::command_block::FinishVerdict::FromExitCode,
        }
    }

    /// The cursor quad `show` would draw for `snap` after `block` is folded:
    /// evaluate the frame, build the draw params from the outcome and the
    /// animated position exactly as `show` does, and take the quad's extent
    /// at a 10x20 cell size.
    ///
    /// The `CursorDrawParams` construction mirrors the one in `show()`, because
    /// `show()` cannot run without a live egui `Ui`.
    fn quad_for_snapshot_with_fold(
        mut snap: TerminalSnapshot,
        block: freminal_common::buffer_states::command_block::CommandBlock,
    ) -> CursorQuadRect {
        let mut view_state = ViewState::new();
        view_state.folded_blocks.insert(block.id);
        snap.command_blocks = Arc::from(vec![block]);
        let cache = settled_cache(&snap, true, solid());
        let render_state = render_state_with_deco_verts(true);

        let outcome = call(&snap, &mut view_state, &cache, &render_state, true, solid());

        let params = CursorDrawParams {
            appearance: outcome.cursor_appearance,
            col: view_state.cursor_visual_col,
            row: view_state.cursor_visual_row,
            color: [1.0, 1.0, 1.0, 1.0],
            x_scale: outcome.cursor_x_scale,
            blink_on: outcome.cursor_blink_phase,
            block: None,
            extras: Vec::new(),
        };
        CursorQuadRect::of(&params, 10, 20, WHOLE_SURFACE)
    }

    /// A fold above the cursor shortens the rendered window, so the cursor is
    /// drawn on a higher screen row than `cursor_pos.y`. The drawn quad (the
    /// extent the next frame erases) must sit on that translated row, not the
    /// real one.
    ///
    /// This pins the fold translation of the animated position the recorded
    /// quad is built from. The old untranslated `prev.y` path was removed
    /// structurally, so there is nothing left to exercise there.
    #[test]
    fn cursor_quad_follows_the_fold_translated_screen_row() {
        // Rows 1..=3 are folded into one placeholder, so the 5-row window
        // renders as 3 rows: row 0, the placeholder, and the cursor row.
        let mut snap = base_snapshot();
        snap.total_rows = 5;
        snap.cursor_pos = freminal_common::buffer_states::cursor::CursorPos { x: 0, y: 4 };

        let rect = quad_for_snapshot_with_fold(snap, finished_block(0, 1, 3));

        // Screen row 2 at a 20px cell height; the untranslated row 4 is 80px.
        assert_eq!(rect.y.to_bits(), 40.0_f32.to_bits());
        assert_ne!(
            rect.y.to_bits(),
            80.0_f32.to_bits(),
            "the quad must not sit on the untranslated row"
        );
    }

    /// With extra flattened rows above the window and a fold inside them, the
    /// cursor row is shifted into snapshot space, collapsed through the fold,
    /// and only then mapped to the screen. Skipping the extra-row shift or the
    /// fold translation lands on a different row.
    ///
    /// This pins the fold and extra-rows translation of the animated position
    /// the recorded quad is built from. The old untranslated `prev.y` path was
    /// removed structurally, so there is nothing left to exercise there.
    #[test]
    fn cursor_quad_follows_extra_rows_and_fold_translation() {
        // Buffer rows 0..=19, 5-row window at the bottom (start 15), two extra
        // rows above it (flattened window starts at 13). Buffer rows 13..=16
        // (snapshot rows 0..=3) fold into one placeholder, leaving
        // 7 - 3 = 4 rendered rows, so nothing scrolls off.
        let mut snap = base_snapshot();
        snap.total_rows = 20;
        snap.window_extra_rows = 2;
        snap.cursor_pos = freminal_common::buffer_states::cursor::CursorPos { x: 0, y: 3 };

        let rect = quad_for_snapshot_with_fold(snap, finished_block(13, 13, 16));

        // Cursor snapshot row 5 -> rendered row 2 (placeholder, row 4, row 5).
        // Screen row 2 at a 20px cell height; the untranslated row 3 is 60px.
        assert_eq!(rect.y.to_bits(), 40.0_f32.to_bits());
        assert_ne!(
            rect.y.to_bits(),
            60.0_f32.to_bits(),
            "the quad must not sit on the untranslated row"
        );
    }
}
