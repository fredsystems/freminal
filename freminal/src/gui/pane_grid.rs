// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Pane layout and character-grid arithmetic for one tab.
//!
//! Given a tab and the rectangle available to it, this module answers two
//! questions without touching egui or any GUI state: where each pane sits
//! (and how much of that is border), and how many columns and rows of text
//! each pane's interior holds. The active tab's render path and any caller
//! that needs a tab's grids without rendering it share these functions, so
//! the two can never disagree about a pane's size.
//!
//! Everything here is a pure function over
//! [`freminal_common::geometry::Rect`].

use std::ops::ControlFlow;

use conv2::ConvUtil;
use freminal_common::geometry::{Rect, point};
use freminal_terminal_emulator::interface::MIN_COLUMNS;
use tracing::error;

use super::panes::{Pane, PaneId};
use super::tabs::Tab;

/// Width, in logical pixels, of the border drawn between adjacent panes.
pub(super) const PANE_BORDER_WIDTH: f32 = 1.0;

/// Cell count used when a pane dimension does not convert to a column or row count.
const FALLBACK_CELLS: usize = 10;

/// Whether a tab's pane tree holds one pane or several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PaneMultiplicity {
    /// The tree is a single leaf: nothing is shared, so nothing is shrunk.
    Single,
    /// The tree holds more than one leaf: interior pane edges share a border.
    Multiple,
}

impl PaneMultiplicity {
    /// The multiplicity of a tree holding `count` panes.
    const fn from_count(count: usize) -> Self {
        if count > 1 {
            Self::Multiple
        } else {
            Self::Single
        }
    }
}

/// Where a tab's panes sit inside the rectangle available to the tab.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TabPaneLayout {
    /// Each visible pane and its rectangle, in depth-first tree order. Under
    /// zoom this is the zoomed pane alone, covering the whole rectangle.
    pub(super) panes: Vec<(PaneId, Rect)>,
    /// Width, in logical pixels, of the border between adjacent panes. Zero
    /// when the tab holds a single pane or one pane is zoomed.
    pub(super) border_width: f32,
    /// Whether the tab's tree holds one pane or several. A zoomed pane in a
    /// multi-pane tree is still [`PaneMultiplicity::Multiple`]; only
    /// `border_width` is zero there.
    pub(super) multiplicity: PaneMultiplicity,
}

/// The border width and multiplicity of `tab`'s layout: the part of a
/// [`TabPaneLayout`] that does not need the pane rectangles.
fn tab_layout_shape(tab: &Tab) -> (f32, PaneMultiplicity) {
    let multiplicity = PaneMultiplicity::from_count(tab.pane_tree.pane_count().unwrap_or(1));
    let border_width = match (tab.zoomed_pane, multiplicity) {
        (Some(_), _) | (None, PaneMultiplicity::Single) => 0.0,
        (None, PaneMultiplicity::Multiple) => PANE_BORDER_WIDTH,
    };
    (border_width, multiplicity)
}

/// Call `visit` with each visible pane of `tab` and its rectangle inside
/// `central_rect`, in layout order, stopping at the first
/// [`ControlFlow::Break`], whose value is returned.
///
/// A zoomed pane is visited alone, covering `central_rect`. An empty tree (a
/// bug elsewhere) visits nothing. Nothing is allocated.
///
/// Each visit carries the pane itself so a caller that needs it does not
/// search the tree again. It is `None` only when the tab's zoom names a pane
/// the tree no longer holds, which the layout reports all the same.
fn try_for_each_pane_rect<B>(
    tab: &Tab,
    central_rect: Rect,
    mut visit: impl FnMut(PaneId, Option<&Pane>, Rect) -> ControlFlow<B>,
) -> ControlFlow<B> {
    if let Some(zoomed_id) = tab.zoomed_pane {
        return visit(zoomed_id, tab.pane_tree.find(zoomed_id), central_rect);
    }
    tab.pane_tree
        .try_for_each_layout(central_rect, |pane, rect| visit(pane.id, Some(pane), rect))
        .unwrap_or(ControlFlow::Continue(()))
}

/// Lay out `tab`'s visible panes inside `central_rect`.
///
/// A zoomed pane fills `central_rect` alone with no border. Otherwise the
/// pane tree divides `central_rect` between its leaves, with a
/// [`PANE_BORDER_WIDTH`] border when there is more than one of them. An empty
/// tree (a bug elsewhere) yields no panes.
pub(super) fn tab_pane_layout(tab: &Tab, central_rect: Rect) -> TabPaneLayout {
    let (border_width, multiplicity) = tab_layout_shape(tab);
    let mut panes = Vec::with_capacity(tab.pane_tree.pane_count().unwrap_or(1));
    // The visitor never breaks, so the walk always completes.
    let _ = try_for_each_pane_rect(tab, central_rect, |id, _, rect| {
        panes.push((id, rect));
        ControlFlow::<()>::Continue(())
    });
    TabPaneLayout {
        panes,
        border_width,
        multiplicity,
    }
}

/// The interior of `pane_rect` once room is left for the borders.
///
/// Each edge of the pane that is interior (not flush with `central_rect`) is
/// shared with a neighbour and gives up half of `border_width`, so the gap
/// between two neighbours totals `border_width`. A single-pane tab has no
/// shared edges and returns `pane_rect` unchanged.
pub(super) fn pane_content_rect(
    pane_rect: Rect,
    central_rect: Rect,
    multiplicity: PaneMultiplicity,
    border_width: f32,
) -> Rect {
    match multiplicity {
        PaneMultiplicity::Single => pane_rect,
        PaneMultiplicity::Multiple => {
            let half = border_width / 2.0;
            let shrink_left = if pane_rect.min.x > central_rect.min.x {
                half
            } else {
                0.0
            };
            let shrink_right = if pane_rect.max.x < central_rect.max.x {
                half
            } else {
                0.0
            };
            let shrink_top = if pane_rect.min.y > central_rect.min.y {
                half
            } else {
                0.0
            };
            let shrink_bottom = if pane_rect.max.y < central_rect.max.y {
                half
            } else {
                0.0
            };
            Rect::from_min_max(
                point(pane_rect.min.x + shrink_left, pane_rect.min.y + shrink_top),
                point(
                    pane_rect.max.x - shrink_right,
                    pane_rect.max.y - shrink_bottom,
                ),
            )
        }
    }
}

/// The cell and gutter sizes a pane's character grid is measured in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PaneGridMetrics {
    /// Width of one terminal cell, in logical pixels.
    pub(super) logical_char_w: f32,
    /// Height of one terminal cell, in logical pixels.
    pub(super) logical_char_h: f32,
    /// Width, in logical pixels, of the command-block gutter that shifts the
    /// terminal grid right inside each pane. Zero when there is no gutter.
    pub(super) gutter_inset_logical: f32,
}

/// A pane's size in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PaneGrid {
    /// Number of columns; always at least [`MIN_COLUMNS`].
    pub(super) cols: usize,
    /// Number of rows; always at least 1.
    pub(super) rows: usize,
}

/// How many columns and rows of text fit inside `content_rect`.
///
/// The gutter inset is taken off the width first so the column count matches
/// the cell grid the widget actually draws (it shifts its terminal rect right
/// by the same inset). A dimension whose quotient does not convert to a count
/// (a zero or non-finite cell size, or a negative height) falls back to 10.
///
/// There is always at least one row, and at least [`MIN_COLUMNS`] columns: in
/// fewer, text the pane already holds would be lost for good. A pane narrower
/// than that shows only the part of the grid that fits.
pub(super) fn pane_grid(content_rect: Rect, metrics: &PaneGridMetrics) -> PaneGrid {
    let content_width = (content_rect.width() - metrics.gutter_inset_logical).max(0.0);
    let cols = (content_width / metrics.logical_char_w)
        .floor()
        .approx_as::<usize>()
        .unwrap_or_else(|e| {
            error!("Failed to calculate pane width chars: {e}");
            FALLBACK_CELLS
        })
        .max(MIN_COLUMNS);
    let rows = (content_rect.height() / metrics.logical_char_h)
        .floor()
        .approx_as::<usize>()
        .unwrap_or_else(|e| {
            error!("Failed to calculate pane height chars: {e}");
            FALLBACK_CELLS
        })
        .max(1);
    PaneGrid { cols, rows }
}

/// Call `visit` with the character grid of every visible pane of `tab` laid
/// out in `central_rect`, in layout order, stopping at the first
/// [`ControlFlow::Break`], whose value is returned.
///
/// [`tab_pane_grids`] is built on this, so a caller that only compares the
/// grids (one that runs every frame and usually finds them unchanged) sees
/// exactly the ones it would have collected, without allocating.
///
/// Each visit carries the pane too (see [`try_for_each_pane_rect`]).
pub(super) fn try_for_each_pane_grid<B>(
    tab: &Tab,
    central_rect: Rect,
    metrics: &PaneGridMetrics,
    mut visit: impl FnMut(PaneId, Option<&Pane>, PaneGrid) -> ControlFlow<B>,
) -> ControlFlow<B> {
    let (border_width, multiplicity) = tab_layout_shape(tab);
    try_for_each_pane_rect(tab, central_rect, |id, pane, pane_rect| {
        let content_rect = pane_content_rect(pane_rect, central_rect, multiplicity, border_width);
        visit(id, pane, pane_grid(content_rect, metrics))
    })
}

/// The character grid of every visible pane of `tab` laid out in
/// `central_rect`, in layout order.
#[cfg(test)]
pub(super) fn tab_pane_grids(
    tab: &Tab,
    central_rect: Rect,
    metrics: &PaneGridMetrics,
) -> Vec<(PaneId, PaneGrid)> {
    let mut grids = Vec::new();
    // The visitor never breaks, so the walk always completes.
    let _ = try_for_each_pane_grid(tab, central_rect, metrics, |id, _, grid| {
        grids.push((id, grid));
        ControlFlow::<()>::Continue(())
    });
    grids
}

#[cfg(test)]
// The geometry here is chosen so every value is exactly representable; an
// epsilon would hide a real arithmetic change.
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;
    use crate::gui::app_impl::window_bench::detached_pane;
    use crate::gui::panes::{PaneIdGenerator, SplitDirection};
    use crate::gui::tabs::TabId;
    use crate::gui::test_support::tab_with_input_rx;

    fn rect(min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Rect {
        Rect::from_min_max(point(min_x, min_y), point(max_x, max_y))
    }

    const METRICS: PaneGridMetrics = PaneGridMetrics {
        logical_char_w: 10.0,
        logical_char_h: 20.0,
        gutter_inset_logical: 0.0,
    };

    /// A tab holding one pane, and the id of that pane.
    fn single_pane_tab(ids: &mut PaneIdGenerator) -> (Tab, PaneId) {
        let id = ids.next_id();
        let (tab, _rx) = tab_with_input_rx(TabId::first(), id);
        (tab, id)
    }

    /// A tab with its first pane split once, side by side. Returns the tab
    /// and the (left, right) pane ids.
    fn side_by_side_tab(ids: &mut PaneIdGenerator) -> (Tab, PaneId, PaneId) {
        let (mut tab, left) = single_pane_tab(ids);
        let right = ids.next_id();
        tab.pane_tree
            .split_with_id(left, SplitDirection::Horizontal, detached_pane(right).0)
            .unwrap();
        (tab, left, right)
    }

    // ── PaneMultiplicity ─────────────────────────────────────────────

    #[test]
    fn multiplicity_is_single_for_zero_and_one_pane() {
        assert_eq!(PaneMultiplicity::from_count(0), PaneMultiplicity::Single);
        assert_eq!(PaneMultiplicity::from_count(1), PaneMultiplicity::Single);
    }

    #[test]
    fn multiplicity_is_multiple_for_two_or_more_panes() {
        assert_eq!(PaneMultiplicity::from_count(2), PaneMultiplicity::Multiple);
        assert_eq!(PaneMultiplicity::from_count(7), PaneMultiplicity::Multiple);
    }

    // ── tab_pane_layout ──────────────────────────────────────────────

    #[test]
    fn single_pane_fills_the_rect_with_no_border() {
        let mut ids = PaneIdGenerator::new(0);
        let (tab, id) = single_pane_tab(&mut ids);
        let central = rect(0.0, 0.0, 800.0, 600.0);

        let layout = tab_pane_layout(&tab, central);

        assert_eq!(layout.panes, vec![(id, central)]);
        assert_eq!(layout.border_width, 0.0);
        assert_eq!(layout.multiplicity, PaneMultiplicity::Single);
    }

    #[test]
    fn split_tab_lays_out_both_panes_with_a_border() {
        let mut ids = PaneIdGenerator::new(0);
        let (tab, left, right) = side_by_side_tab(&mut ids);
        let central = rect(0.0, 0.0, 800.0, 600.0);

        let layout = tab_pane_layout(&tab, central);

        assert_eq!(
            layout.panes,
            vec![
                (left, rect(0.0, 0.0, 400.0, 600.0)),
                (right, rect(400.0, 0.0, 800.0, 600.0)),
            ]
        );
        assert_eq!(layout.border_width, PANE_BORDER_WIDTH);
        assert_eq!(layout.multiplicity, PaneMultiplicity::Multiple);
    }

    #[test]
    fn zoomed_pane_fills_the_rect_alone_with_no_border() {
        let mut ids = PaneIdGenerator::new(0);
        let (mut tab, _left, right) = side_by_side_tab(&mut ids);
        tab.zoomed_pane = Some(right);
        let central = rect(10.0, 20.0, 810.0, 620.0);

        let layout = tab_pane_layout(&tab, central);

        assert_eq!(layout.panes, vec![(right, central)]);
        assert_eq!(layout.border_width, 0.0);
        assert_eq!(
            layout.multiplicity,
            PaneMultiplicity::Multiple,
            "zoom hides the borders but the tree still holds several panes"
        );
    }

    // ── pane_content_rect ────────────────────────────────────────────

    #[test]
    fn single_multiplicity_returns_the_pane_rect_unchanged() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let pane = rect(100.0, 100.0, 400.0, 300.0);

        assert_eq!(
            pane_content_rect(pane, central, PaneMultiplicity::Single, 1.0),
            pane
        );
    }

    #[test]
    fn left_pane_shrinks_only_its_interior_right_edge() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let left = rect(0.0, 0.0, 400.0, 600.0);

        assert_eq!(
            pane_content_rect(left, central, PaneMultiplicity::Multiple, 2.0),
            rect(0.0, 0.0, 399.0, 600.0)
        );
    }

    #[test]
    fn right_pane_shrinks_only_its_interior_left_edge() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let right = rect(400.0, 0.0, 800.0, 600.0);

        assert_eq!(
            pane_content_rect(right, central, PaneMultiplicity::Multiple, 2.0),
            rect(401.0, 0.0, 800.0, 600.0)
        );
    }

    #[test]
    fn interior_pane_shrinks_every_edge_that_is_not_flush_with_the_rect() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let middle = rect(100.0, 100.0, 700.0, 500.0);

        assert_eq!(
            pane_content_rect(middle, central, PaneMultiplicity::Multiple, 2.0),
            rect(101.0, 101.0, 699.0, 499.0)
        );
    }

    #[test]
    fn top_and_bottom_neighbours_each_give_up_half_the_border() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let top = rect(0.0, 0.0, 800.0, 300.0);
        let bottom = rect(0.0, 300.0, 800.0, 600.0);

        assert_eq!(
            pane_content_rect(top, central, PaneMultiplicity::Multiple, 1.0),
            rect(0.0, 0.0, 800.0, 299.5)
        );
        assert_eq!(
            pane_content_rect(bottom, central, PaneMultiplicity::Multiple, 1.0),
            rect(0.0, 300.5, 800.0, 600.0)
        );
    }

    #[test]
    fn zero_border_width_leaves_a_multiple_pane_unshrunk() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let right = rect(400.0, 0.0, 800.0, 600.0);

        assert_eq!(
            pane_content_rect(right, central, PaneMultiplicity::Multiple, 0.0),
            right
        );
    }

    // ── pane_grid ────────────────────────────────────────────────────

    #[test]
    fn grid_is_the_floored_quotient_of_the_rect_by_the_cell_size() {
        let grid = pane_grid(rect(0.0, 0.0, 805.0, 619.0), &METRICS);

        assert_eq!(grid, PaneGrid { cols: 80, rows: 30 });
    }

    #[test]
    fn gutter_inset_is_removed_from_the_width_only() {
        let metrics = PaneGridMetrics {
            gutter_inset_logical: 25.0,
            ..METRICS
        };

        let grid = pane_grid(rect(0.0, 0.0, 800.0, 600.0), &metrics);

        assert_eq!(grid, PaneGrid { cols: 77, rows: 30 });
    }

    #[test]
    fn gutter_wider_than_the_pane_leaves_two_columns() {
        let metrics = PaneGridMetrics {
            gutter_inset_logical: 500.0,
            ..METRICS
        };

        let grid = pane_grid(rect(0.0, 0.0, 100.0, 600.0), &metrics);

        assert_eq!(grid.cols, 2);
        assert_eq!(grid.rows, 30);
    }

    #[test]
    fn columns_are_never_fewer_than_two() {
        // No width, less than one cell, less than two, and a negative width.
        for max_x in [50.0, 59.0, 69.0, 10.0] {
            let grid = pane_grid(rect(50.0, 0.0, max_x, 600.0), &METRICS);
            assert_eq!(grid.cols, 2, "right edge at {max_x}");
        }
    }

    #[test]
    fn rows_are_never_fewer_than_one() {
        assert_eq!(pane_grid(rect(0.0, 0.0, 800.0, 0.0), &METRICS).rows, 1);
        assert_eq!(pane_grid(rect(0.0, 0.0, 800.0, 19.0), &METRICS).rows, 1);
    }

    #[test]
    fn negative_height_falls_back_to_ten_rows() {
        // A negative quotient does not convert to a count, so the fallback
        // applies; it is not clamped up from zero.
        assert_eq!(pane_grid(rect(0.0, 50.0, 800.0, 10.0), &METRICS).rows, 10);
    }

    #[test]
    fn zero_cell_size_falls_back_to_ten_columns_and_rows() {
        let metrics = PaneGridMetrics {
            logical_char_w: 0.0,
            logical_char_h: 0.0,
            gutter_inset_logical: 0.0,
        };

        let grid = pane_grid(rect(0.0, 0.0, 800.0, 600.0), &metrics);

        assert_eq!(grid, PaneGrid { cols: 10, rows: 10 });
    }

    #[test]
    fn zero_cell_size_over_an_empty_rect_falls_back_to_ten_columns_and_rows() {
        // 0.0 / 0.0 is NaN, which does not convert either.
        let metrics = PaneGridMetrics {
            logical_char_w: 0.0,
            logical_char_h: 0.0,
            gutter_inset_logical: 0.0,
        };

        let grid = pane_grid(rect(0.0, 0.0, 0.0, 0.0), &metrics);

        assert_eq!(grid, PaneGrid { cols: 10, rows: 10 });
    }

    // ── tab_pane_grids ───────────────────────────────────────────────

    #[test]
    fn single_pane_tab_grid_covers_the_whole_rect() {
        let mut ids = PaneIdGenerator::new(0);
        let (tab, id) = single_pane_tab(&mut ids);

        let grids = tab_pane_grids(&tab, rect(0.0, 0.0, 800.0, 600.0), &METRICS);

        assert_eq!(grids, vec![(id, PaneGrid { cols: 80, rows: 30 })]);
    }

    #[test]
    fn split_tab_grids_agree_with_the_per_pane_path() {
        let mut ids = PaneIdGenerator::new(0);
        let (tab, left, right) = side_by_side_tab(&mut ids);
        let central = rect(0.0, 0.0, 805.0, 600.0);
        let metrics = PaneGridMetrics {
            gutter_inset_logical: 15.0,
            ..METRICS
        };

        let grids = tab_pane_grids(&tab, central, &metrics);

        let layout = tab_pane_layout(&tab, central);
        let expected: Vec<(PaneId, PaneGrid)> = layout
            .panes
            .iter()
            .map(|(id, pane_rect)| {
                let content = pane_content_rect(
                    *pane_rect,
                    central,
                    layout.multiplicity,
                    layout.border_width,
                );
                (*id, pane_grid(content, &metrics))
            })
            .collect();
        assert_eq!(grids, expected);
        assert_eq!(
            grids.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![left, right]
        );
        // Left pane: 402.5 wide, 0.5 given to the border, 15 to the gutter.
        // Right pane: 402.5 wide, 0.5 given to the border, 15 to the gutter.
        assert_eq!(grids[0].1.cols, 38);
        assert_eq!(grids[1].1.cols, 38);
    }

    #[test]
    fn zoomed_tab_grid_is_the_zoomed_pane_at_full_size() {
        let mut ids = PaneIdGenerator::new(0);
        let (mut tab, _left, right) = side_by_side_tab(&mut ids);
        tab.zoomed_pane = Some(right);

        let grids = tab_pane_grids(&tab, rect(0.0, 0.0, 800.0, 600.0), &METRICS);

        assert_eq!(grids, vec![(right, PaneGrid { cols: 80, rows: 30 })]);
    }
    #[test]
    fn the_grid_visitor_stops_at_the_first_break_and_returns_its_value() {
        let mut ids = PaneIdGenerator::new(0);
        let (tab, left, right) = side_by_side_tab(&mut ids);
        let central = rect(0.0, 0.0, 800.0, 600.0);

        let mut visited = Vec::new();
        let flow = try_for_each_pane_grid(&tab, central, &METRICS, |id, _, _| {
            visited.push(id);
            ControlFlow::Break(id)
        });
        assert_eq!(flow, ControlFlow::Break(left));
        assert_eq!(visited, vec![left], "the second pane was not visited");

        let mut all = Vec::new();
        let flow = try_for_each_pane_grid(&tab, central, &METRICS, |id, _, grid| {
            all.push((id, grid));
            ControlFlow::<()>::Continue(())
        });
        assert_eq!(flow, ControlFlow::Continue(()));
        assert_eq!(
            all.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![left, right]
        );
    }

    #[test]
    fn the_grid_visitor_agrees_with_the_collected_layout_for_split_zoomed_and_single_tabs() {
        let central = rect(0.0, 0.0, 805.0, 600.0);
        let metrics = PaneGridMetrics {
            gutter_inset_logical: 15.0,
            ..METRICS
        };
        let mut ids = PaneIdGenerator::new(0);
        let (split, _, right) = side_by_side_tab(&mut ids);
        let mut zoomed = side_by_side_tab(&mut ids).0;
        zoomed.zoomed_pane = Some(right);
        let (single, _) = single_pane_tab(&mut ids);

        for tab in [&split, &zoomed, &single] {
            let layout = tab_pane_layout(tab, central);
            let expected: Vec<(PaneId, PaneGrid)> = layout
                .panes
                .iter()
                .map(|(id, pane_rect)| {
                    let content = pane_content_rect(
                        *pane_rect,
                        central,
                        layout.multiplicity,
                        layout.border_width,
                    );
                    (*id, pane_grid(content, &metrics))
                })
                .collect();
            let mut visited = Vec::new();
            let _ = try_for_each_pane_grid(tab, central, &metrics, |id, _, grid| {
                visited.push((id, grid));
                ControlFlow::<()>::Continue(())
            });
            assert_eq!(visited, expected);
        }
    }

    /// A split has a least share of its parent and no least width in cells, so
    /// nested narrow splits can leave a pane less than one cell wide.
    #[test]
    fn every_pane_of_nested_splits_keeps_two_columns_at_any_ratio_and_width() {
        let metrics = PaneGridMetrics {
            gutter_inset_logical: 6.0,
            ..METRICS
        };
        let mut under_one_cell = 0;
        for ratio in [0.0, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0] {
            // A new split starts at one half.
            let delta = ratio - 0.5;
            let mut ids = PaneIdGenerator::new(0);
            let (mut tab, first, second) = side_by_side_tab(&mut ids);
            tab.pane_tree
                .resize_split(first, SplitDirection::Horizontal, delta)
                .unwrap();
            // Split both halves again, so that a narrow share of a narrow
            // share exists whichever side the ratio favours.
            for pane in [first, second] {
                tab.pane_tree
                    .split_with_id(
                        pane,
                        SplitDirection::Horizontal,
                        detached_pane(ids.next_id()).0,
                    )
                    .unwrap();
                tab.pane_tree
                    .resize_split(pane, SplitDirection::Horizontal, delta)
                    .unwrap();
            }

            for width in [0.0, 1.0, 9.0, 50.0, 200.0, 800.0, 3840.0] {
                let central = rect(0.0, 0.0, width, 600.0);
                let layout = tab_pane_layout(&tab, central);
                assert_eq!(layout.panes.len(), 4);
                for (id, pane) in layout.panes {
                    let content =
                        pane_content_rect(pane, central, layout.multiplicity, layout.border_width);
                    let grid = pane_grid(content, &metrics);
                    assert!(grid.cols >= 2, "{id}: ratio {ratio}, window {width}");
                    if width >= 800.0 && content.width() - 6.0 < METRICS.logical_char_w {
                        under_one_cell += 1;
                    }
                }
            }
        }
        assert!(
            under_one_cell > 0,
            "fixture: an ordinary window can hold a pane under one cell wide"
        );
    }
}
