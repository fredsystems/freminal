// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Pane layout and character-grid arithmetic for one tab.
//!
//! Given a tab and the rectangle available to it, this module answers, without
//! touching egui or any GUI state: where each pane sits, how much of that is
//! border and title bar, and how many columns and rows of text the rest of
//! each pane holds. The active tab's render path and any caller that needs a
//! tab's grids without rendering it share these functions, so the two can
//! never disagree about a pane's size. Nothing else computes a pane's title
//! bar or content rectangle.
//!
//! Everything here is a pure function over
//! [`freminal_common::geometry::Rect`].

use std::ops::ControlFlow;

use conv2::{ConvUtil, FloatError};
use freminal_common::config::PaneTitleBar;
use freminal_common::geometry::{Rect, point};
use freminal_terminal_emulator::interface::MIN_COLUMNS;
use tracing::error;

use super::panes::{Pane, PaneId};
use super::tabs::Tab;

/// Width, in logical pixels, of the border drawn between adjacent panes.
pub(super) const PANE_BORDER_WIDTH: f32 = 1.0;

/// Cell count used when a pane dimension does not convert to a column or row count.
const FALLBACK_CELLS: usize = 10;

/// How far short of a whole number of cells an extent may divide and still
/// hold that many, in cells.
///
/// A cell and a pane are both physical pixels divided by the display scale in
/// `f32`, so a pane holding exactly `n` cells can divide to just under `n`.
/// At window coordinates of several thousand logical pixels `f32` values are
/// spaced under 0.001 px apart, so the error of the few operations involved is
/// a few thousandths of a pixel, under 0.001 of any real cell. An extent one
/// physical pixel short of `n` cells is short by far more than this, and a
/// cell that overhangs its pane by 0.001 of itself cannot be seen.
const WHOLE_CELL_TOLERANCE: f32 = 0.001;

/// Rows a pane must hold, inside its borders, before it gives one to a title
/// bar: the bar and one row of terminal.
const MIN_ROWS_FOR_TITLE_BAR: f32 = 2.0;

/// Whether a tab draws borders between its panes.
///
/// This is also the first condition for a pane title bar: only a tab that
/// draws borders has bars.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum PaneBorders {
    /// One pane is shown, so it has no neighbour: the tab holds a single pane,
    /// or one pane is zoomed.
    Hidden,
    /// Several panes are shown, with a border between neighbours.
    Drawn {
        /// Width of the border, in logical pixels.
        width: f32,
    },
}

impl PaneBorders {
    /// The borders `tab` draws.
    fn of(tab: &Tab) -> Self {
        if tab.zoomed_pane.is_none() && tab.pane_tree.pane_count().unwrap_or(1) > 1 {
            Self::Drawn {
                width: PANE_BORDER_WIDTH,
            }
        } else {
            Self::Hidden
        }
    }

    /// Width, in logical pixels, of the border between adjacent panes; zero
    /// when none is drawn.
    pub(super) const fn width(self) -> f32 {
        match self {
            Self::Hidden => 0.0,
            Self::Drawn { width } => width,
        }
    }
}

/// Where a tab's panes sit inside the rectangle available to the tab.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TabPaneLayout {
    /// Each visible pane and its rectangle, in depth-first tree order. Under
    /// zoom this is the zoomed pane alone, covering the whole rectangle.
    pub(super) panes: Vec<(PaneId, Rect)>,
    /// The borders between those panes.
    pub(super) borders: PaneBorders,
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
    let mut panes = Vec::with_capacity(tab.pane_tree.pane_count().unwrap_or(1));
    // The visitor never breaks, so the walk always completes.
    let _ = try_for_each_pane_rect(tab, central_rect, |id, _, rect| {
        panes.push((id, rect));
        ControlFlow::<()>::Continue(())
    });
    TabPaneLayout {
        panes,
        borders: PaneBorders::of(tab),
    }
}

/// The two parts of a pane's interior, inside its borders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PaneRects {
    /// The title bar, one cell high across the top; `None` when the pane has
    /// none.
    pub(super) title_bar: Option<Rect>,
    /// The rest, which the terminal draws into and its grid is measured from.
    pub(super) content: Rect,
}

/// The interior of `pane_rect` once room is left for the borders.
///
/// Each edge of the pane that is interior (not flush with `central_rect`) is
/// shared with a neighbour and gives up half of the border's width, so the gap
/// between two neighbours totals that width. With no borders drawn this is
/// `pane_rect` unchanged.
fn pane_interior(pane_rect: Rect, central_rect: Rect, borders: PaneBorders) -> Rect {
    let PaneBorders::Drawn { width } = borders else {
        return pane_rect;
    };
    let half = width / 2.0;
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

/// The title bar and content rectangles of the pane at `pane_rect`, in a tab
/// laid out in `central_rect` with `borders`.
///
/// A pane has a title bar when `metrics` asks for one, the tab draws borders,
/// and the interior holds at least two whole rows. The bar is one cell high at
/// the top of the interior and as wide as it, and the content is the rest, so
/// the two tile the interior. Otherwise the content is the whole interior.
pub(super) fn pane_rects(
    pane_rect: Rect,
    central_rect: Rect,
    borders: PaneBorders,
    metrics: &PaneGridMetrics,
) -> PaneRects {
    let interior = pane_interior(pane_rect, central_rect, borders);
    let has_bar = metrics.pane_title_bar == PaneTitleBar::Split
        && matches!(borders, PaneBorders::Drawn { .. })
        && {
            // Not floored: a quotient is at least a whole number exactly when
            // its floor is, and this runs for every pane of every frame. A
            // cell of no height divides to infinity.
            let rows = forgiven_cells(interior.height(), metrics.logical_char_h);
            rows.is_finite() && rows >= MIN_ROWS_FOR_TITLE_BAR
        };
    if !has_bar {
        return PaneRects {
            title_bar: None,
            content: interior,
        };
    }
    let split_y = interior.min.y + metrics.logical_char_h;
    PaneRects {
        title_bar: Some(Rect::from_min_max(
            interior.min,
            point(interior.max.x, split_y),
        )),
        content: Rect::from_min_max(point(interior.min.x, split_y), interior.max),
    }
}

/// The part of the window a pane colours with its own background: its
/// `content`, and the window's margin beside it.
///
/// `central_rect` is the rectangle the tab is laid out in and `panel_rect` the
/// one the window paints, which is larger by the margin. An edge of `content`
/// that is an edge of `central_rect` has margin beyond it and moves out to
/// `panel_rect`'s. Any other edge stays: what is beyond it is a border or the
/// pane's title bar, which keep the window's colours, and so does the margin
/// beside those.
pub(super) fn pane_surround(content: Rect, central_rect: Rect, panel_rect: Rect) -> Rect {
    // Exact, as `pane_interior` compares: a flush edge is a copy of the
    // rectangle's own.
    let outward = |edge: f32, central: f32, panel: f32| {
        if edge.to_bits() == central.to_bits() {
            panel
        } else {
            edge
        }
    };
    Rect::from_min_max(
        point(
            outward(content.min.x, central_rect.min.x, panel_rect.min.x),
            outward(content.min.y, central_rect.min.y, panel_rect.min.y),
        ),
        point(
            outward(content.max.x, central_rect.max.x, panel_rect.max.x),
            outward(content.max.y, central_rect.max.y, panel_rect.max.y),
        ),
    )
}

/// Whether a pane has a title bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TitleBarPresence {
    /// The pane's top row is its title bar.
    Shown,
    /// The terminal has the whole interior.
    Absent,
}

/// Whether the focused pane of `tab`, laid out in `central_rect`, has a title
/// bar. A focused pane the layout does not show has none.
pub(super) fn focused_pane_title_bar(
    tab: &Tab,
    central_rect: Rect,
    metrics: &PaneGridMetrics,
) -> TitleBarPresence {
    let layout = tab_pane_layout(tab, central_rect);
    let has_bar = layout.panes.iter().any(|&(id, pane_rect)| {
        id == tab.active_pane
            && pane_rects(pane_rect, central_rect, layout.borders, metrics)
                .title_bar
                .is_some()
    });
    if has_bar {
        TitleBarPresence::Shown
    } else {
        TitleBarPresence::Absent
    }
}

/// What a pane's rectangles and character grid are measured with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PaneGridMetrics {
    /// Width of one terminal cell, in logical pixels.
    pub(super) logical_char_w: f32,
    /// Height of one terminal cell, in logical pixels.
    pub(super) logical_char_h: f32,
    /// Width, in logical pixels, of the command-block gutter that shifts the
    /// terminal grid right inside each pane. Zero when there is no gutter.
    pub(super) gutter_inset_logical: f32,
    /// Whether panes are given title bars, each one cell high.
    pub(super) pane_title_bar: PaneTitleBar,
}

/// A pane's size in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PaneGrid {
    /// Number of columns; always at least [`MIN_COLUMNS`].
    pub(super) cols: usize,
    /// Number of rows; always at least 1.
    pub(super) rows: usize,
}

/// The number of cells of size `cell` that fit in `extent`, before any part
/// cell is dropped, forgiving a shortfall of [`WHOLE_CELL_TOLERANCE`] cells.
fn forgiven_cells(extent: f32, cell: f32) -> f32 {
    let quotient = extent / cell;
    // A negative quotient is left alone so the tolerance cannot turn it into
    // a count.
    if quotient < 0.0 {
        quotient
    } else {
        quotient + WHOLE_CELL_TOLERANCE
    }
}

/// How many whole cells of size `cell` fit in `extent`, as
/// [`forgiven_cells`] counts them. Columns and rows are both counted here.
///
/// An error for a quotient that is not a count: non-finite or negative.
fn whole_cells(extent: f32, cell: f32) -> Result<usize, FloatError<f32>> {
    forgiven_cells(extent, cell).floor().approx_as::<usize>()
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
    let cols = whole_cells(content_width, metrics.logical_char_w)
        .unwrap_or_else(|e| {
            error!("Failed to calculate pane width chars: {e}");
            FALLBACK_CELLS
        })
        .max(MIN_COLUMNS);
    let rows = whole_cells(content_rect.height(), metrics.logical_char_h)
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
    let borders = PaneBorders::of(tab);
    try_for_each_pane_rect(tab, central_rect, |id, pane, pane_rect| {
        let rects = pane_rects(pane_rect, central_rect, borders, metrics);
        visit(id, pane, pane_grid(rects.content, metrics))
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
        pane_title_bar: PaneTitleBar::Never,
    };

    /// [`METRICS`] with title bars asked for.
    const BARS: PaneGridMetrics = PaneGridMetrics {
        pane_title_bar: PaneTitleBar::Split,
        ..METRICS
    };

    const ONE_PIXEL: PaneBorders = PaneBorders::Drawn { width: 1.0 };
    const TWO_PIXELS: PaneBorders = PaneBorders::Drawn { width: 2.0 };

    /// The content of a pane with no title bar asked for.
    fn barless_content(pane: Rect, central: Rect, borders: PaneBorders) -> Rect {
        let rects = pane_rects(pane, central, borders, &METRICS);
        assert_eq!(rects.title_bar, None);
        rects.content
    }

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

    // ── tab_pane_layout ──────────────────────────────────────────────

    #[test]
    fn single_pane_fills_the_rect_with_no_border() {
        let mut ids = PaneIdGenerator::new(0);
        let (tab, id) = single_pane_tab(&mut ids);
        let central = rect(0.0, 0.0, 800.0, 600.0);

        let layout = tab_pane_layout(&tab, central);

        assert_eq!(layout.panes, vec![(id, central)]);
        assert_eq!(layout.borders, PaneBorders::Hidden);
        assert_eq!(layout.borders.width(), 0.0);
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
        assert_eq!(
            layout.borders,
            PaneBorders::Drawn {
                width: PANE_BORDER_WIDTH
            }
        );
        assert_eq!(layout.borders.width(), PANE_BORDER_WIDTH);
    }

    #[test]
    fn zoomed_pane_fills_the_rect_alone_with_no_border() {
        let mut ids = PaneIdGenerator::new(0);
        let (mut tab, _left, right) = side_by_side_tab(&mut ids);
        tab.zoomed_pane = Some(right);
        let central = rect(10.0, 20.0, 810.0, 620.0);

        let layout = tab_pane_layout(&tab, central);

        assert_eq!(layout.panes, vec![(right, central)]);
        assert_eq!(layout.borders, PaneBorders::Hidden);
    }

    // ── pane_surround ────────────────────────────────────────────────

    const PANEL: Rect = Rect::from_min_max(point(0.0, 30.0), point(816.0, 646.0));
    const INSIDE_PANEL: Rect = Rect::from_min_max(point(8.0, 38.0), point(808.0, 638.0));

    #[test]
    fn a_lone_pane_is_surrounded_to_every_edge_of_the_panel() {
        assert_eq!(pane_surround(INSIDE_PANEL, INSIDE_PANEL, PANEL), PANEL);
    }

    #[test]
    fn a_pane_in_a_split_reaches_out_only_where_it_has_no_neighbour() {
        let right = rect(400.5, 38.0, 808.0, 638.0);
        assert_eq!(
            pane_surround(right, INSIDE_PANEL, PANEL),
            rect(400.5, 30.0, 816.0, 646.0)
        );

        let top = rect(8.0, 38.0, 808.0, 337.5);
        assert_eq!(
            pane_surround(top, INSIDE_PANEL, PANEL),
            rect(0.0, 30.0, 816.0, 337.5)
        );
    }

    #[test]
    fn a_pane_with_neighbours_all_round_is_its_own_surround() {
        let middle = rect(200.5, 200.5, 399.5, 399.5);

        assert_eq!(pane_surround(middle, INSIDE_PANEL, PANEL), middle);
    }

    /// The bar is the window's, and so is the margin above and beside it.
    #[test]
    fn the_margin_beside_a_title_bar_is_not_the_panes() {
        let pane = rect(8.0, 38.0, 408.0, 638.0);
        let rects = pane_rects(pane, INSIDE_PANEL, ONE_PIXEL, &BARS);
        let bar = rects.title_bar.expect("there is room for a bar");

        let surround = pane_surround(rects.content, INSIDE_PANEL, PANEL);

        assert_eq!(surround.min.y, bar.max.y);
        assert_eq!((surround.min.x, surround.max.y), (0.0, 646.0));
        assert_eq!(surround.max.x, bar.max.x);
    }

    // ── pane_rects: borders ──────────────────────────────────────────

    #[test]
    fn hidden_borders_leave_the_pane_rect_unchanged() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let pane = rect(100.0, 100.0, 400.0, 300.0);

        assert_eq!(barless_content(pane, central, PaneBorders::Hidden), pane);
    }

    #[test]
    fn left_pane_shrinks_only_its_interior_right_edge() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let left = rect(0.0, 0.0, 400.0, 600.0);

        assert_eq!(
            barless_content(left, central, TWO_PIXELS),
            rect(0.0, 0.0, 399.0, 600.0)
        );
    }

    #[test]
    fn right_pane_shrinks_only_its_interior_left_edge() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let right = rect(400.0, 0.0, 800.0, 600.0);

        assert_eq!(
            barless_content(right, central, TWO_PIXELS),
            rect(401.0, 0.0, 800.0, 600.0)
        );
    }

    #[test]
    fn interior_pane_shrinks_every_edge_that_is_not_flush_with_the_rect() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let middle = rect(100.0, 100.0, 700.0, 500.0);

        assert_eq!(
            barless_content(middle, central, TWO_PIXELS),
            rect(101.0, 101.0, 699.0, 499.0)
        );
    }

    #[test]
    fn top_and_bottom_neighbours_each_give_up_half_the_border() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let top = rect(0.0, 0.0, 800.0, 300.0);
        let bottom = rect(0.0, 300.0, 800.0, 600.0);

        assert_eq!(
            barless_content(top, central, ONE_PIXEL),
            rect(0.0, 0.0, 800.0, 299.5)
        );
        assert_eq!(
            barless_content(bottom, central, ONE_PIXEL),
            rect(0.0, 300.5, 800.0, 600.0)
        );
    }

    // ── pane_rects: title bar ────────────────────────────────────────

    /// The rects of every pane of `tab` in `central`, in layout order.
    fn rects_of(tab: &Tab, central: Rect, metrics: &PaneGridMetrics) -> Vec<PaneRects> {
        let layout = tab_pane_layout(tab, central);
        layout
            .panes
            .iter()
            .map(|&(_, pane)| pane_rects(pane, central, layout.borders, metrics))
            .collect()
    }

    /// A tab with its first pane split once, one above the other.
    fn stacked_tab(ids: &mut PaneIdGenerator) -> Tab {
        let (mut tab, top) = single_pane_tab(ids);
        tab.pane_tree
            .split_with_id(
                top,
                SplitDirection::Vertical,
                detached_pane(ids.next_id()).0,
            )
            .unwrap();
        tab
    }

    #[test]
    fn side_by_side_panes_each_give_their_top_row_to_a_bar() {
        let (tab, _, _) = side_by_side_tab(&mut PaneIdGenerator::new(0));

        // 800 wide is two panes of 400; half of the 1 px border comes off each
        // side of the divide. One row is 20.
        assert_eq!(
            rects_of(&tab, rect(0.0, 0.0, 800.0, 600.0), &BARS),
            vec![
                PaneRects {
                    title_bar: Some(rect(0.0, 0.0, 399.5, 20.0)),
                    content: rect(0.0, 20.0, 399.5, 600.0),
                },
                PaneRects {
                    title_bar: Some(rect(400.5, 0.0, 800.0, 20.0)),
                    content: rect(400.5, 20.0, 800.0, 600.0),
                },
            ]
        );
    }

    #[test]
    fn stacked_panes_each_give_their_top_row_to_a_bar() {
        let tab = stacked_tab(&mut PaneIdGenerator::new(0));

        // 600 high is two panes of 300; the lower one starts half a border
        // below the divide and its bar starts there.
        assert_eq!(
            rects_of(&tab, rect(0.0, 0.0, 800.0, 600.0), &BARS),
            vec![
                PaneRects {
                    title_bar: Some(rect(0.0, 0.0, 800.0, 20.0)),
                    content: rect(0.0, 20.0, 800.0, 299.5),
                },
                PaneRects {
                    title_bar: Some(rect(0.0, 300.5, 800.0, 320.5)),
                    content: rect(0.0, 320.5, 800.0, 600.0),
                },
            ]
        );
    }

    #[test]
    fn no_bar_when_the_setting_is_never_for_a_lone_pane_or_under_zoom() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let mut ids = PaneIdGenerator::new(0);
        let (split, _, right) = side_by_side_tab(&mut ids);
        let (lone, _) = single_pane_tab(&mut ids);
        let mut zoomed = side_by_side_tab(&mut ids).0;
        zoomed.zoomed_pane = Some(right);

        assert_eq!(
            rects_of(&split, central, &METRICS),
            vec![
                PaneRects {
                    title_bar: None,
                    content: rect(0.0, 0.0, 399.5, 600.0),
                },
                PaneRects {
                    title_bar: None,
                    content: rect(400.5, 0.0, 800.0, 600.0),
                },
            ],
            "setting never"
        );
        let whole = vec![PaneRects {
            title_bar: None,
            content: central,
        }];
        assert_eq!(rects_of(&lone, central, &BARS), whole, "lone pane");
        assert_eq!(rects_of(&zoomed, central, &BARS), whole, "zoomed pane");
    }

    #[test]
    fn a_bar_needs_room_for_itself_and_one_row() {
        let (tab, _, _) = side_by_side_tab(&mut PaneIdGenerator::new(0));
        let rows_of = |height: f32| -> Vec<(bool, usize)> {
            rects_of(&tab, rect(0.0, 0.0, 800.0, height), &BARS)
                .into_iter()
                .map(|rects| {
                    (
                        rects.title_bar.is_some(),
                        pane_grid(rects.content, &BARS).rows,
                    )
                })
                .collect()
        };

        // Rows are 20 high. 39 holds one: no bar, one row of terminal.
        assert_eq!(rows_of(39.0), vec![(false, 1); 2]);
        // 40 holds two: the bar and one row.
        assert_eq!(rows_of(40.0), vec![(true, 1); 2]);
        // Short of two by the whole tolerance, which is still forgiven.
        assert_eq!(rows_of(39.98), vec![(true, 1); 2]);
        // Shorter than a row, and nothing at all: a bar here would leave a
        // negative height, which the grid answers with ten rows.
        assert_eq!(rows_of(15.0), vec![(false, 1); 2]);
        assert_eq!(rows_of(0.0), vec![(false, 1); 2]);
        assert_eq!(
            rects_of(&tab, rect(0.0, 0.0, 800.0, 39.0), &BARS)[0].content,
            rect(0.0, 0.0, 399.5, 39.0),
            "a pane too short for a bar keeps its whole interior"
        );

        // At a scale of 1.25 an 11 px cell is 8.8. A central rect from 4 px
        // to 26 px holds two, and divides to 1.9999998.
        let cell = 11.0 / 1.25;
        let central = rect(0.0, 4.0 / 1.25, 800.0, 26.0 / 1.25);
        assert!(central.height() / cell < 2.0, "the case rounds short");
        let metrics = PaneGridMetrics {
            logical_char_h: cell,
            ..BARS
        };
        for rects in rects_of(&tab, central, &metrics) {
            assert!(rects.title_bar.is_some(), "two cells, rounded short");
            assert_eq!(pane_grid(rects.content, &metrics).rows, 1);
        }
    }

    #[test]
    fn cell_heights_that_measure_nothing_give_no_bar() {
        let (tab, _, _) = side_by_side_tab(&mut PaneIdGenerator::new(0));
        for height in [0.0, -20.0, f32::NAN, f32::INFINITY] {
            let metrics = PaneGridMetrics {
                logical_char_h: height,
                ..BARS
            };
            for rects in rects_of(&tab, rect(0.0, 0.0, 800.0, 600.0), &metrics) {
                assert_eq!(rects.title_bar, None, "cell height {height}");
            }
        }
    }

    #[test]
    fn the_focused_pane_has_a_bar_exactly_when_its_rects_do() {
        let central = rect(0.0, 0.0, 800.0, 300.0);
        let mut ids = PaneIdGenerator::new(0);
        let (mut tab, top) = single_pane_tab(&mut ids);
        assert_eq!(
            focused_pane_title_bar(&tab, central, &BARS),
            TitleBarPresence::Absent,
            "lone pane"
        );
        let bottom = ids.next_id();
        tab.pane_tree
            .split_with_id(top, SplitDirection::Vertical, detached_pane(bottom).0)
            .unwrap();
        // Shrink the top pane to its least share of 300, under two rows of 20.
        // The bottom pane has the rest.
        tab.pane_tree
            .resize_split(top, SplitDirection::Vertical, -0.45)
            .unwrap();

        tab.active_pane = top;
        assert_eq!(
            focused_pane_title_bar(&tab, central, &BARS),
            TitleBarPresence::Absent,
            "the focused pane is too short, whatever its neighbour has"
        );
        tab.active_pane = bottom;
        assert_eq!(
            focused_pane_title_bar(&tab, central, &BARS),
            TitleBarPresence::Shown
        );
        assert_eq!(
            focused_pane_title_bar(&tab, central, &METRICS),
            TitleBarPresence::Absent,
            "setting never"
        );
        tab.zoomed_pane = Some(bottom);
        assert_eq!(
            focused_pane_title_bar(&tab, central, &BARS),
            TitleBarPresence::Absent,
            "zoomed"
        );
    }

    // ── whole cells ──────────────────────────────────────────────────

    /// A pane holding an exact number of cells, at a display scale and an
    /// offset that are not whole, must count all of them; one physical pixel
    /// less must not.
    #[test]
    fn whole_cells_survive_the_display_scale_and_one_pixel_less_does_not() {
        let mut short_without_tolerance = 0;
        for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0, 4.0 / 3.0] {
            for cell_px in [7_u16, 9, 11, 13, 17, 23, 31] {
                for count in [2_u16, 3, 10, 24, 43, 80, 200] {
                    for offset_px in [1_u16, 3, 38, 517, 2999] {
                        let cell = f32::from(cell_px) / scale;
                        let min = f32::from(offset_px) / scale;
                        let exact_px = offset_px + cell_px * count;
                        let extent = f32::from(exact_px) / scale - min;
                        let context = format!(
                            "scale {scale}, cell {cell_px}, count {count}, offset {offset_px}"
                        );

                        assert_eq!(
                            whole_cells(extent, cell).unwrap(),
                            usize::from(count),
                            "{context}"
                        );
                        let less = f32::from(exact_px - 1) / scale - min;
                        assert_eq!(
                            whole_cells(less, cell).unwrap(),
                            usize::from(count - 1),
                            "one pixel less: {context}"
                        );
                        if (extent / cell).floor() < f32::from(count) {
                            short_without_tolerance += 1;
                        }
                    }
                }
            }
        }
        assert!(
            short_without_tolerance > 0,
            "fixture: the plain floor loses a cell somewhere in this range"
        );
    }

    /// The columns and the rows of a grid are counted the same way. At a scale
    /// of 1.25 an 11 px cell is 8.8, and 110 px starting at 53 px divides to
    /// 9.999999.
    #[test]
    fn a_grid_counts_exact_cells_in_both_directions() {
        let metrics = PaneGridMetrics {
            logical_char_w: 11.0 / 1.25,
            logical_char_h: 11.0 / 1.25,
            ..METRICS
        };
        let start = 53.0 / 1.25;
        let end = 163.0 / 1.25;

        assert_eq!(
            pane_grid(rect(start, start, end, end), &metrics),
            PaneGrid { cols: 10, rows: 10 }
        );
    }

    #[test]
    fn a_quotient_that_is_not_a_count_is_an_error() {
        for (extent, cell) in [
            (-0.5, 20.0),
            (-0.001, 20.0),
            (20.0, -20.0),
            (20.0, 0.0),
            (0.0, 0.0),
            (f32::INFINITY, 20.0),
            (f32::NAN, 20.0),
        ] {
            assert!(whole_cells(extent, cell).is_err(), "{extent} / {cell}");
        }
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
            ..METRICS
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
            ..METRICS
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
                let content = barless_content(*pane_rect, central, layout.borders);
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
                    let content = barless_content(*pane_rect, central, layout.borders);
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
                    let content = barless_content(pane, central, layout.borders);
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

    // ── rows of a tab, and the whole window ──────────────────────────

    #[test]
    fn split_tab_rows_are_one_fewer_with_a_bar() {
        let central = rect(0.0, 0.0, 800.0, 600.0);
        let mut ids = PaneIdGenerator::new(0);
        let side_by_side = side_by_side_tab(&mut ids).0;
        let stacked = stacked_tab(&mut ids);
        let rows = |tab: &Tab, metrics: &PaneGridMetrics| -> Vec<usize> {
            tab_pane_grids(tab, central, metrics)
                .into_iter()
                .map(|(_, grid)| grid.rows)
                .collect()
        };

        // 600 / 20 = 30 rows, one of them the bar.
        assert_eq!(rows(&side_by_side, &METRICS), vec![30, 30]);
        assert_eq!(rows(&side_by_side, &BARS), vec![29, 29]);
        // Each stacked pane is 299.5 inside the border: 14 rows, or 279.5
        // under the bar: 13.
        assert_eq!(rows(&stacked, &METRICS), vec![14, 14]);
        assert_eq!(rows(&stacked, &BARS), vec![13, 13]);
    }

    /// The resize readout is the whole central rect: no bar comes off it, and
    /// an exact number of cells is not reported one short.
    #[test]
    fn the_whole_window_grid_has_no_bar_and_keeps_every_exact_row() {
        // At a scale of 1.25 an 11 px cell is 8.8. A central rect from 53 px
        // to 163 px holds 10 of them, and divides to 9.999999.
        let metrics = PaneGridMetrics {
            logical_char_w: 11.0 / 1.25,
            logical_char_h: 11.0 / 1.25,
            ..BARS
        };
        let central = rect(0.0, 53.0 / 1.25, 880.0 / 1.25, 163.0 / 1.25);

        assert_eq!(
            pane_grid(central, &metrics),
            PaneGrid { cols: 80, rows: 10 }
        );
    }
}
