// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A narrow, hidden seam that exists only so benchmarks can time the
//! per-pane dirty decision, `evaluate_frame_dirty_state`, on a frame that
//! changed nothing and on a frame whose only change is the background image's
//! style.
//!
//! The decision takes borrowed per-frame state whose types (`FrameDirtyContext`,
//! `PaneRenderCache`, `RenderState`, `FoldLayout`) are crate-private, so a
//! bench target cannot build them. This module is a child of `frame_dirty`, so
//! it can see them without any being widened. It is a child of `frame_dirty`
//! rather than of `terminal` because everything the decision reads is visible
//! from there: nothing in this file needs a widget-private type.
//!
//! [`DirtyFrame::new`] builds the snapshot, the render cache, the render state
//! and the fold layout once, from plain numbers. [`DirtyFrame::evaluate`] then
//! calls the real function and nothing else, so a benchmark through this seam
//! times exactly what a frame runs, with no decision logic copied.
//!
//! # Inputs a version without the background-image style ignores
//!
//! [`DirtyFrameScenario::recorded_image_opacity`] and
//! [`DirtyFrameScenario::drawn_image_opacity`] describe the background image
//! style the render cache last recorded and the one this frame draws with. A
//! version of the decision that predates that style has no such comparison, so
//! a mirror of this seam built there accepts both fields and ignores them;
//! the "image style changed" scenario is then just another steady frame there.
//! The grid size is honoured everywhere.
//!
//! [`DirtyFrameScenario::image`] says whether the pane has a background image
//! at all. The decision compares the image style only for a pane that has one,
//! so a scenario whose two opacities differ reports a content change only with
//! [`BenchImage::Configured`]; with [`BenchImage::Absent`] the opacities are
//! never compared. A version of the decision that predates image support has no
//! such notion, so a mirror of this seam built there accepts the field and
//! ignores it.
//!
//! Not part of the supported API: the module is `#[doc(hidden)]` and its
//! contents may change whenever a benchmark needs them to.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::Rect;
use freminal_common::config::{BackgroundImageMode, CommandBlocksConfig};
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use super::{
    BackgroundImagePresence, BackgroundImageStyle, CursorFrameInputs, FrameDirtyContext,
    FrameDirtyGeometry, VertexRebuild, evaluate_frame_dirty_state,
};
use crate::gui::renderer::gpu::WindowFill;
use crate::gui::renderer::vertex::ListedBackgrounds;
use crate::gui::renderer::{
    CursorBlinkPhase, CursorImageColors, CursorVertRange, WindowPostRenderer,
};
use crate::gui::terminal::cursor_appearance::{CursorAppearance, CursorFocus};
use crate::gui::terminal::widget::{FoldLayout, PaneRenderCache, RenderState, new_render_state};
use crate::gui::view_state::ViewState;

/// The plain description of one settled frame.
#[derive(Debug, Clone, Copy)]
pub struct DirtyFrameScenario {
    /// Terminal width in columns.
    pub cols: usize,
    /// Terminal height in rows.
    pub rows: usize,
    /// The background image opacity the render cache recorded at the last full
    /// rebuild.
    pub recorded_image_opacity: f32,
    /// The background image opacity this frame draws with. Equal to
    /// [`Self::recorded_image_opacity`] for a frame that changed nothing.
    pub drawn_image_opacity: f32,
    /// Whether the pane has a background image. The two opacities above only
    /// matter for a pane that has one.
    pub image: BenchImage,
}

/// Whether the benchmarked pane has a background image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenchImage {
    /// No background image: the common case.
    Absent,
    /// A background image is configured.
    Configured,
}

impl BenchImage {
    /// The presence the render state records for this choice.
    const fn presence(self) -> BackgroundImagePresence {
        match self {
            Self::Absent => BackgroundImagePresence::Absent,
            Self::Configured => BackgroundImagePresence::Configured,
        }
    }
}

/// Which vertex-rebuild path the decision chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebuildPath {
    /// Only the cursor quad is patched.
    CursorOnly,
    /// A full rebuild whose damage is bounded.
    Bounded,
    /// Not a fast path: the full-rebuild triggers are consulted by the caller.
    ReevaluateFullRebuild,
}

/// Whether the decision saw the rendered content change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentVerdict {
    /// Nothing that bakes into the vertex buffers changed.
    Unchanged,
    /// Something that bakes into the vertex buffers changed.
    Changed,
}

/// The parts of the decision's outcome a benchmark can observe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirtyFrameVerdict {
    /// The rebuild path chosen.
    pub rebuild: RebuildPath,
    /// Whether the content-change observation fired.
    pub content: ContentVerdict,
}

/// One pane's frame state, built once, evaluated repeatedly.
pub struct DirtyFrame {
    /// The snapshot being rendered.
    snap: TerminalSnapshot,
    /// The previous-frame values the decision diffs against.
    cache: PaneRenderCache,
    /// A render state that has already been built once.
    render_state: Arc<Mutex<RenderState>>,
    /// The pane's view state (cursor animation, selection, search).
    view_state: ViewState,
    /// The fold layout of `snap`; no folds.
    layout: FoldLayout,
    /// Command-block configuration, for the gutter hover test.
    command_blocks_config: CommandBlocksConfig,
    /// The background image style this frame draws with.
    drawn_image: BackgroundImageStyle,
}

impl DirtyFrame {
    /// A pane whose render cache describes exactly `scenario`'s snapshot, so
    /// that evaluating it reports no change except what the scenario's image
    /// opacities differ by.
    #[must_use]
    pub fn new(scenario: DirtyFrameScenario) -> Self {
        let view_state = ViewState::new();

        let mut snap = TerminalSnapshot::empty();
        snap.term_width = scenario.cols;
        snap.term_height = scenario.rows;
        snap.total_rows = scenario.rows;
        snap.row_epochs = (1_u64..).take(scenario.rows).collect();

        let image = |opacity| BackgroundImageStyle {
            opacity,
            mode: BackgroundImageMode::Cover,
        };
        let appearance = solid_cursor();

        // The cache a full rebuild of `snap` leaves behind, written field by
        // field because the render cache has no constructor that settles it.
        let mut cache = PaneRenderCache::new();
        cache.previous_theme = Some(snap.theme.clone());
        cache.previous_resolved_colors = Some(Arc::clone(&snap.resolved_colors));
        cache.previous_transparent_background_colors = Some(ListedBackgrounds::effective_colors(
            &snap.transparent_background_colors,
            1.0,
        ));
        cache.previous_screen_inversion = Some(snap.screen_inversion);
        cache.previous_window_fill = Some(window_fill(&snap));
        cache.previous_bg_image = Some(image(scenario.recorded_image_opacity));
        cache.previous_term_width = snap.term_width;
        cache.previous_term_height = snap.term_height;
        cache.previous_fold_epoch = 0;
        cache.last_rendered_visible = Some(Arc::clone(&snap.visible_chars));
        cache.last_rendered_reflow = snap.reflow_latest;
        cache.last_rendered_row_epochs = Some(Arc::clone(&snap.row_epochs));
        cache.previous_selection = None;
        cache.previous_selection_screen_rows = None;
        cache.previous_search_epoch = view_state.search_state.render_epoch();
        cache.previous_command_block_hover_rows = None;
        cache.previous_cursor_blink_phase = CursorBlinkPhase::from_blink_on(true);
        cache.previous_cursor_pos = snap.cursor_pos;
        cache.previous_cursor_appearance = appearance;
        cache.previous_cursor_colors = snap.cursor_colors;
        cache.last_rebuild_cursor_colors = Some(CursorImageColors::of(
            &snap.theme,
            &snap.resolved_colors,
            snap.cursor_colors,
        ));
        cache.previous_text_blink_slow_visible = true;
        cache.previous_text_blink_fast_visible = true;

        let render_state = new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new())));
        {
            let mut rs = render_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            rs.cursor_vert_range = Some(CursorVertRange { start: 0, len: 1 });
            rs.bg_image_presence = scenario.image.presence();
        }

        let layout = FoldLayout::new(&snap, &view_state.folded_blocks);

        Self {
            snap,
            cache,
            render_state,
            view_state,
            layout,
            command_blocks_config: CommandBlocksConfig::default(),
            drawn_image: image(scenario.drawn_image_opacity),
        }
    }

    /// Run the real dirty decision once for this frame, with a focused, solid,
    /// non-trailing cursor that has not moved.
    pub fn evaluate(&mut self) -> DirtyFrameVerdict {
        let pane_rect = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        let outcome = evaluate_frame_dirty_state(
            &FrameDirtyContext {
                snap: &self.snap,
                cache: &self.cache,
                render_state: &self.render_state,
                layout: &self.layout,
                fold_epoch: 0,
                command_blocks_config: &self.command_blocks_config,
                window_fill: window_fill(&self.snap),
                bg_image: self.drawn_image,
            },
            &mut self.view_state,
            FrameDirtyGeometry {
                pane_rect,
                terminal_rect: pane_rect,
                gutter_inset: 0.0,
                logical_cell_h: 10.0,
            },
            CursorFrameInputs {
                blink: CursorBlinkPhase::from_blink_on(true),
                appearance: solid_cursor(),
                extra_follow_appearance: solid_cursor(),
                extra_text: super::extra_cursors::TextOverrideChange::Unchanged,
                focus: CursorFocus::Focused,
                trail_enabled: false,
                trail_duration: Duration::from_secs(10),
            },
        );
        DirtyFrameVerdict {
            rebuild: match outcome.rebuild {
                VertexRebuild::CursorOnly => RebuildPath::CursorOnly,
                VertexRebuild::Bounded => RebuildPath::Bounded,
                VertexRebuild::ReevaluateFullRebuild => RebuildPath::ReevaluateFullRebuild,
            },
            content: if outcome.observations.content_changed {
                ContentVerdict::Changed
            } else {
                ContentVerdict::Unchanged
            },
        }
    }
}

/// The fill of the benchmarked window, whose own theme is the pane's: opaque,
/// in `snap`'s background colour.
fn window_fill(snap: &TerminalSnapshot) -> WindowFill {
    WindowFill {
        color: snap.theme.background,
        opacity: 1.0,
    }
}

/// The appearance of an ordinary focused, visible cursor: the default DECSCUSR
/// style drawn solid.
fn solid_cursor() -> CursorAppearance {
    CursorAppearance::Solid(freminal_common::cursor::CursorVisualStyle::default())
}

#[cfg(test)]
mod tests {
    //! The wrapper must report exactly what the real function reports for the
    //! same state, so the seam cannot drift from production.
    use super::*;

    const fn scenario(recorded: f32, drawn: f32, image: BenchImage) -> DirtyFrameScenario {
        DirtyFrameScenario {
            cols: 80,
            rows: 50,
            recorded_image_opacity: recorded,
            drawn_image_opacity: drawn,
            image,
        }
    }

    /// The real function called directly on the fixture's own state.
    fn direct(frame: &mut DirtyFrame) -> (VertexRebuild, bool) {
        let pane_rect = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        let outcome = evaluate_frame_dirty_state(
            &FrameDirtyContext {
                snap: &frame.snap,
                cache: &frame.cache,
                render_state: &frame.render_state,
                layout: &frame.layout,
                fold_epoch: 0,
                command_blocks_config: &frame.command_blocks_config,
                window_fill: window_fill(&frame.snap),
                bg_image: frame.drawn_image,
            },
            &mut frame.view_state,
            FrameDirtyGeometry {
                pane_rect,
                terminal_rect: pane_rect,
                gutter_inset: 0.0,
                logical_cell_h: 10.0,
            },
            CursorFrameInputs {
                blink: CursorBlinkPhase::from_blink_on(true),
                appearance: solid_cursor(),
                extra_follow_appearance: solid_cursor(),
                extra_text: super::super::extra_cursors::TextOverrideChange::Unchanged,
                focus: CursorFocus::Focused,
                trail_enabled: false,
                trail_duration: Duration::from_secs(10),
            },
        );
        (outcome.rebuild, outcome.observations.content_changed)
    }

    #[test]
    fn a_steady_frame_reports_no_change_and_matches_the_direct_call() {
        let mut frame = DirtyFrame::new(scenario(0.5, 0.5, BenchImage::Absent));

        let via_seam = frame.evaluate();
        let (rebuild, content_changed) = direct(&mut frame);

        assert_eq!(
            via_seam,
            DirtyFrameVerdict {
                rebuild: RebuildPath::ReevaluateFullRebuild,
                content: ContentVerdict::Unchanged,
            }
        );
        assert_eq!(rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(!content_changed);
    }

    /// The image-style input reaches the decision: a differing opacity is
    /// reported as a content change, which a steady frame never is.
    #[test]
    fn a_background_image_style_change_is_a_content_change_and_matches_the_direct_call() {
        let mut frame = DirtyFrame::new(scenario(0.5, 0.8, BenchImage::Configured));

        let via_seam = frame.evaluate();
        let (rebuild, content_changed) = direct(&mut frame);

        assert_eq!(
            via_seam,
            DirtyFrameVerdict {
                rebuild: RebuildPath::ReevaluateFullRebuild,
                content: ContentVerdict::Changed,
            }
        );
        assert_eq!(rebuild, VertexRebuild::ReevaluateFullRebuild);
        assert!(content_changed);
    }

    /// The grid size feeds the epoch list, so the decision diffs one epoch per
    /// row and a settled grid of any size stays settled.
    #[test]
    fn a_settled_frame_stays_unchanged_for_any_grid_size() {
        for (cols, rows) in [(1, 1), (80, 24), (200, 100)] {
            let mut frame = DirtyFrame::new(DirtyFrameScenario {
                cols,
                rows,
                recorded_image_opacity: 0.5,
                drawn_image_opacity: 0.5,
                image: BenchImage::Absent,
            });

            assert_eq!(frame.evaluate().content, ContentVerdict::Unchanged);
            assert_eq!(frame.snap.row_epochs.len(), rows);
        }
    }

    /// The image field reaches the render state the decision reads: the same
    /// differing opacities are a content change only with an image.
    #[test]
    fn the_image_field_decides_whether_a_differing_style_is_compared() {
        let mut without = DirtyFrame::new(scenario(0.5, 0.8, BenchImage::Absent));
        let mut with = DirtyFrame::new(scenario(0.5, 0.8, BenchImage::Configured));

        assert_eq!(without.evaluate().content, ContentVerdict::Unchanged);
        assert!(!direct(&mut without).1);
        assert_eq!(with.evaluate().content, ContentVerdict::Changed);
        assert!(direct(&mut with).1);
    }

    /// A steady frame is steady whether or not the pane has an image.
    #[test]
    fn a_steady_frame_is_unchanged_with_or_without_an_image() {
        for image in [BenchImage::Absent, BenchImage::Configured] {
            let mut frame = DirtyFrame::new(scenario(0.5, 0.5, image));

            assert_eq!(frame.evaluate().content, ContentVerdict::Unchanged);
        }
    }
}
