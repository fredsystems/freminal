// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A narrow, hidden seam that exists only so benchmarks can time the
//! per-frame damage decision.
//!
//! The decision is three crate-private functions: `build_bounded_damage`
//! (a content-changing frame), `cursor_only_damage` (a content-unchanged
//! cursor frame) and `frame_damage::decide_frame_damage` (the terminal-wide
//! aggregation). A bench target is a separate crate and cannot name them, and
//! their own argument types (`BoundedDamageSpans`, `RowDamageGeometry`,
//! `CursorQuadRect`, `FoldLayout`) are private too.
//!
//! This module is a child of `widget`, so it can see those items without any
//! of them being widened. Every function here only converts plain inputs and
//! calls the real function: no decision logic is copied, so a benchmark
//! through this seam times exactly what a frame runs. The inputs are plain
//! pixel numbers and row lists on purpose. They stay the same when the
//! internals change shape, which is what lets a before/after benchmark build
//! this same seam on two versions of the decision and compare them like for
//! like.
//!
//! Not part of the supported API: the module is `#[doc(hidden)]` and its
//! contents may change whenever a benchmark needs them to.

use super::{
    BoundedDamageSpans, EmptyBoundedDamage, FoldLayout, RowDamageGeometry, RowMap,
    build_bounded_damage, cursor_only_damage,
};
use crate::gui::frame_damage::{PaneDamageInput, decide_frame_damage};
use crate::gui::renderer::PaneFrameDamage;
use crate::gui::terminal::frame_dirty::{ChangedRows, CursorQuadRect};

/// A drawn cursor quad: physical pixels, relative to the viewport's top-left
/// corner, top-left origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CursorQuadPx {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

impl CursorQuadPx {
    /// The decision's own quad type for this plain description.
    const fn to_rect(self) -> CursorQuadRect {
        CursorQuadRect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

/// The viewport the damage decision works in. The viewport sits at the
/// framebuffer's top-left origin.
#[derive(Debug, Clone, Copy)]
pub struct DamageGeometryPx {
    /// Cell width in physical pixels. The current decision does not read it
    /// (the cursor quads carry their own widths); it is part of the stable
    /// input so an older version of the decision that derives cells from it
    /// can be benchmarked with the same inputs.
    pub cell_width: f32,
    /// Cell height (the row height) in physical pixels.
    pub cell_height: f32,
    /// Viewport width in physical pixels.
    pub viewport_width: f32,
    /// Framebuffer height in physical pixels. The row count comes from the
    /// [`BenchLayout`].
    pub fb_height: i32,
}

impl DamageGeometryPx {
    /// The row-run geometry the bounded decision takes.
    const fn row_geometry(self) -> RowDamageGeometry {
        RowDamageGeometry {
            row_h_f: self.cell_height,
            viewport_width_px: self.viewport_width,
            vp_left_px: 0.0,
            vp_top_px: 0.0,
            fb_height_px: self.fb_height,
        }
    }
}

/// The row translation a bounded decision runs against.
pub struct BenchLayout {
    /// The real fold layout the decision consults.
    layout: FoldLayout,
}

impl BenchLayout {
    /// A layout with no folds and no extra rows, so snapshot row, rendered row
    /// and screen row are the same number for `0..rows`.
    #[must_use]
    pub fn identity(rows: usize) -> Self {
        Self {
            layout: FoldLayout {
                flat_window_start: 0,
                row_map: RowMap::new(rows, &[]),
                render_skip: 0,
            },
        }
    }
}

/// The pane damage of a content-changing frame: `changed_rows` (screen rows,
/// with the identity layout) plus the cursor quad drawn last frame and the one
/// drawn now.
///
/// No selection, hover or search source is set, and an empty union falls back
/// to `Full`. An empty `changed_rows` is the "no rows changed" case, not the
/// "every row changed" one.
#[must_use]
pub fn bounded_frame(
    changed_rows: &[usize],
    previous_cursor: Option<CursorQuadPx>,
    current_cursor: Option<CursorQuadPx>,
    geometry: DamageGeometryPx,
    layout: &BenchLayout,
) -> PaneFrameDamage {
    let changed = if changed_rows.is_empty() {
        ChangedRows::None
    } else {
        ChangedRows::Rows(changed_rows.to_vec())
    };
    build_bounded_damage(
        &changed,
        BoundedDamageSpans {
            text_override_rows: &[],
            revived_rows: &[],
            current_selection: None,
            previous_selection: None,
            current_hover: None,
            previous_hover: None,
            current_search_rows: &[],
            previous_search_rows: &[],
            current_cursor_quad: current_cursor.map(CursorQuadPx::to_rect),
            previous_cursor_quad: previous_cursor.map(CursorQuadPx::to_rect),
        },
        &layout.layout.row_map,
        &layout.layout,
        geometry.row_geometry(),
        EmptyBoundedDamage::Full,
    )
}

/// The pane damage of a frame that rebuilt only the cursor quad: the quad
/// drawn now unioned with the one drawn last frame, if any.
#[must_use]
pub fn cursor_only_frame(
    previous_cursor: Option<CursorQuadPx>,
    current_cursor: CursorQuadPx,
    geometry: DamageGeometryPx,
) -> PaneFrameDamage {
    cursor_only_damage(
        current_cursor.to_rect(),
        previous_cursor.map(CursorQuadPx::to_rect),
        0.0,
        0.0,
        geometry.fb_height,
    )
}

/// The terminal-wide damage of a frame from each pane's own damage.
///
/// No bell, no search overlay, no forced-full and no toast: only the pane
/// damage drives the result.
#[must_use]
pub fn aggregate(per_pane: &[PaneFrameDamage]) -> freminal_windowing::FrameDamage {
    let inputs: Vec<PaneDamageInput> = per_pane
        .iter()
        .map(|damage| PaneDamageInput {
            bell_active: false,
            cursor_damage: damage.clone(),
            search_overlay_rects: Vec::new(),
        })
        .collect();
    decide_frame_damage(false, false, &inputs)
}

#[cfg(test)]
mod tests {
    //! Each wrapper must return exactly what the real function returns for the
    //! equivalent inputs, so the seam cannot drift from production.
    use super::*;
    use crate::gui::renderer::PaneDamageRect;
    use freminal_windowing::{DamageRect, FrameDamage};

    const ROWS: usize = 50;

    const PREVIOUS: CursorQuadPx = CursorQuadPx {
        x: 35.6,
        y: 44.4,
        width: 10.0,
        height: 20.0,
    };
    const CURRENT: CursorQuadPx = CursorQuadPx {
        x: 32.2,
        y: 56.8,
        width: 10.0,
        height: 20.0,
    };

    const fn geometry() -> DamageGeometryPx {
        DamageGeometryPx {
            cell_width: 10.0,
            cell_height: 20.0,
            viewport_width: 800.0,
            fb_height: 1000,
        }
    }

    /// The direct call for a bounded frame, built from the private types.
    fn direct_bounded(
        changed: &ChangedRows,
        previous: Option<CursorQuadPx>,
        current: Option<CursorQuadPx>,
    ) -> PaneFrameDamage {
        let layout = FoldLayout {
            flat_window_start: 0,
            row_map: RowMap::new(ROWS, &[]),
            render_skip: 0,
        };
        build_bounded_damage(
            changed,
            BoundedDamageSpans {
                text_override_rows: &[],
                revived_rows: &[],
                current_selection: None,
                previous_selection: None,
                current_hover: None,
                previous_hover: None,
                current_search_rows: &[],
                previous_search_rows: &[],
                current_cursor_quad: current.map(CursorQuadPx::to_rect),
                previous_cursor_quad: previous.map(CursorQuadPx::to_rect),
            },
            &layout.row_map,
            &layout,
            RowDamageGeometry {
                row_h_f: 20.0,
                viewport_width_px: 800.0,
                vp_left_px: 0.0,
                vp_top_px: 0.0,
                fb_height_px: 1000,
            },
            EmptyBoundedDamage::Full,
        )
    }

    #[test]
    fn bounded_frame_matches_the_direct_call_for_rows_and_cursor_move() {
        let layout = BenchLayout::identity(ROWS);

        let via_seam = bounded_frame(&[30], Some(PREVIOUS), Some(CURRENT), geometry(), &layout);

        assert_eq!(
            via_seam,
            direct_bounded(&ChangedRows::Rows(vec![30]), Some(PREVIOUS), Some(CURRENT))
        );
        assert!(matches!(via_seam, PaneFrameDamage::Region(_)));
    }

    #[test]
    fn bounded_frame_matches_the_direct_call_for_scattered_rows() {
        let layout = BenchLayout::identity(ROWS);
        let rows: Vec<usize> = (0..ROWS).step_by(3).collect();

        let via_seam = bounded_frame(&rows, Some(PREVIOUS), Some(CURRENT), geometry(), &layout);

        assert_eq!(
            via_seam,
            direct_bounded(&ChangedRows::Rows(rows), Some(PREVIOUS), Some(CURRENT))
        );
    }

    /// No changed rows is `ChangedRows::None`, so the cursor quads alone bound
    /// the frame.
    #[test]
    fn bounded_frame_with_no_rows_matches_changed_rows_none() {
        let layout = BenchLayout::identity(ROWS);

        let via_seam = bounded_frame(&[], Some(PREVIOUS), Some(CURRENT), geometry(), &layout);

        assert_eq!(
            via_seam,
            direct_bounded(&ChangedRows::None, Some(PREVIOUS), Some(CURRENT))
        );
        assert!(matches!(via_seam, PaneFrameDamage::Region(_)));
    }

    /// Nothing named at all falls back to `Full`, not to an empty region.
    #[test]
    fn bounded_frame_with_nothing_changed_is_full() {
        let layout = BenchLayout::identity(ROWS);

        let via_seam = bounded_frame(&[], None, None, geometry(), &layout);

        assert_eq!(via_seam, direct_bounded(&ChangedRows::None, None, None));
        assert_eq!(via_seam, PaneFrameDamage::Full);
    }

    #[test]
    fn cursor_only_frame_matches_the_direct_call() {
        let via_seam = cursor_only_frame(Some(PREVIOUS), CURRENT, geometry());

        assert_eq!(
            via_seam,
            cursor_only_damage(CURRENT.to_rect(), Some(PREVIOUS.to_rect()), 0.0, 0.0, 1000)
        );
        assert!(matches!(via_seam, PaneFrameDamage::CursorOnly(Some(_))));
    }

    #[test]
    fn cursor_only_frame_without_a_previous_quad_matches_the_direct_call() {
        let via_seam = cursor_only_frame(None, CURRENT, geometry());

        assert_eq!(
            via_seam,
            cursor_only_damage(CURRENT.to_rect(), None, 0.0, 0.0, 1000)
        );
    }

    #[test]
    fn aggregate_of_unchanged_panes_is_none() {
        let panes = vec![PaneFrameDamage::Unchanged; 4];

        assert!(matches!(aggregate(&panes), FrameDamage::None));
    }

    #[test]
    fn aggregate_matches_decide_frame_damage_for_mixed_panes() {
        let layout = BenchLayout::identity(ROWS);
        let glide = cursor_only_frame(Some(PREVIOUS), CURRENT, geometry());
        let bounded = bounded_frame(&[30], Some(PREVIOUS), Some(CURRENT), geometry(), &layout);
        let panes = vec![glide, bounded, PaneFrameDamage::Unchanged];

        let via_seam = aggregate(&panes);

        let inputs: Vec<PaneDamageInput> = panes
            .iter()
            .map(|damage| PaneDamageInput {
                bell_active: false,
                cursor_damage: damage.clone(),
                search_overlay_rects: Vec::new(),
            })
            .collect();
        let direct = decide_frame_damage(false, false, &inputs);
        let (FrameDamage::Partial(seam_rects), FrameDamage::Partial(direct_rects)) =
            (via_seam, direct)
        else {
            panic!("a mixed bounded frame must aggregate to partial damage");
        };
        assert_eq!(seam_rects, direct_rects);
    }

    /// A pane that cannot be bounded forces the whole frame to `Full`, as the
    /// production aggregation does.
    #[test]
    fn aggregate_with_a_full_pane_is_full() {
        let panes = vec![
            PaneFrameDamage::CursorOnly(Some(PaneDamageRect {
                x: 0,
                y: 0,
                width: 10,
                height: 20,
            })),
            PaneFrameDamage::Full,
        ];

        assert!(matches!(aggregate(&panes), FrameDamage::Full));
    }

    /// The rect type the aggregation emits is the windowing one.
    #[test]
    fn aggregate_of_a_cursor_only_pane_reports_that_rect() {
        let rect = PaneDamageRect {
            x: 4,
            y: 8,
            width: 12,
            height: 24,
        };

        let FrameDamage::Partial(rects) = aggregate(&[PaneFrameDamage::CursorOnly(Some(rect))])
        else {
            panic!("a bounded cursor pane must aggregate to partial damage");
        };

        assert_eq!(
            rects,
            vec![DamageRect {
                x: 4,
                y: 8,
                width: 12,
                height: 24,
            }]
        );
    }
}
