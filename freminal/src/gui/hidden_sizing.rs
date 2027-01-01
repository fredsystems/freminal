// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Keeping the panes of hidden tabs at their real size.
//!
//! Only the active tab is laid out each frame, so a pane in another tab keeps
//! whatever size it was spawned with and reflows the first time its tab is
//! shown, which is a visible flash. [`HiddenSizing`] closes that gap: once per
//! frame it computes the grid every hidden pane *would* have if its tab were
//! shown now (using the same functions as the active tab, so the two cannot
//! disagree) and hands those targets to a [`HiddenResizeScheduler`], which
//! decides when each pane is actually sent its resize.
//!
//! The glue owns three things the scheduler deliberately does not know about:
//!
//! - which tab is shown, and in what order tabs were shown, so recently used
//!   tabs are resized first and a tab that is switched to leaves the queue
//!   (the active pane loop resizes it live on that same frame);
//! - whether a size change should wait for the drag to settle or be applied at
//!   once (the first frame whose layout matches the one before it sizes every
//!   hidden pane immediately; any later change settles first);
//! - which panes can be targeted at all, and how many may be resized at once
//!   across every window of the application.
//!
//! A hidden pane whose grid is already right but whose cell pixel size changed
//! (a font or display scale change that left the column and row counts alone)
//! is sent that size at once, outside the batch: its grid does not move, so
//! there is no reflow to spread out, and the PTY thread still has to re-derive
//! what every placed image covers from the cell size.
//!
//! A tab is drawn at its own font zoom, so a hidden tab zoomed away
//! from the shown tab's size has a different cell size. [`CellSizes`] measures
//! it (the font manager answers for any size without switching to it), and the
//! tab's grid is computed with that size, which is also the cell size its
//! resize carries. A tab whose size cannot be measured is not targeted and
//! resizes on first show.
//!
//! Nothing here is drawn, so nothing here triggers damage. A hidden pane's
//! resize completes when its PTY thread publishes a snapshot, which already
//! wakes the window.
//!
//! [`size_window_panes`] is the one entry point a frame uses: it resizes the
//! shown tab's panes and then runs [`HiddenSizing`], from one geometry, so the
//! two halves cannot disagree about a pane's size or about which one runs first.

use std::ops::ControlFlow;
use std::time::Instant;

use conv2::ApproxFrom;
use freminal_common::geometry::Rect;
use freminal_terminal_emulator::io::InputEvent;
use tracing::debug;

use super::hidden_resize::{
    HiddenPaneTarget, HiddenResizeScheduler, RetargetUrgency, SETTLE_DELAY, TabRecency, batch_limit,
};
use super::pane_grid::{
    PaneGrid, PaneGridMetrics, TabPaneLayout, pane_grid, pane_rects, try_for_each_pane_grid,
};
use super::panes::PaneId;
use super::tabs::{TabId, TabManager};
use super::view_state::PaneSizeChange;

/// The font sizes a frame's cell metrics were measured at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FontSizes {
    /// The configured base font size, to which each tab's zoom is applied.
    pub(super) base: f32,
    /// The shown tab's effective size: the one the frame's cell metrics
    /// belong to.
    pub(super) active: f32,
}

/// The cell pixel sizes of a frame: the shown tab's, and a way to measure
/// another font size's.
///
/// A hidden tab zoomed away from the shown tab's font size is laid out at its
/// own cell size, which the font manager can report for any size without
/// switching to it.
#[derive(Clone, Copy)]
pub(super) struct CellSizes<'a> {
    /// The cell size in physical pixels at the shown tab's font size: the one
    /// [`HiddenGeometry::metrics`] was derived from.
    pub(super) active: (usize, usize),
    /// The display scale factor that turns physical cell pixels into the
    /// logical sizes the grids are measured in.
    pub(super) pixels_per_point: f32,
    /// The cell size in physical pixels at a font size in points; `None` when
    /// that size cannot be measured.
    measure: &'a dyn Fn(f32) -> Option<(usize, usize)>,
}

impl<'a> CellSizes<'a> {
    /// The cell sizes of a frame whose shown tab has cells of `active` pixels
    /// at `pixels_per_point`, and in which `measure` gives the cell size, in
    /// physical pixels, of any other font size in points.
    pub(super) fn new(
        active: (usize, usize),
        pixels_per_point: f32,
        measure: &'a dyn Fn(f32) -> Option<(usize, usize)>,
    ) -> Self {
        Self {
            active,
            pixels_per_point,
            measure,
        }
    }

    /// The cell pixel size and grid metrics of a tab drawn at `tab_font`, a
    /// font size other than the shown tab's, given the frame's `metrics` at
    /// that size. `None` when the size cannot be measured or its cells cannot
    /// measure a grid.
    ///
    /// The gutter and the title-bar setting do not depend on the font, so they
    /// are carried over; a title bar is one cell of this size high.
    fn measure_other(
        &self,
        tab_font: f32,
        metrics: PaneGridMetrics,
    ) -> Option<((usize, usize), PaneGridMetrics)> {
        let px = (self.measure)(tab_font)?;
        let logical =
            |physical: usize| f32::approx_from(physical).unwrap_or(0.0) / self.pixels_per_point;
        let zoomed = PaneGridMetrics {
            logical_char_w: logical(px.0),
            logical_char_h: logical(px.1),
            gutter_inset_logical: metrics.gutter_inset_logical,
            pane_title_bar: metrics.pane_title_bar,
        };
        metrics_can_measure_a_grid(&zoomed).then_some((px, zoomed))
    }
}

/// Everything a frame's grid arithmetic depends on besides which panes exist.
///
/// A change here means the window or its cells changed size, so every hidden
/// pane's grid is moving. The values are compared exactly: they are the same
/// numbers from one frame to the next unless something really changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct HiddenGeometry {
    /// The rectangle the tab's panes are laid out in.
    pub(super) central_rect: Rect,
    /// The cell and gutter sizes the grids are measured in.
    pub(super) metrics: PaneGridMetrics,
    /// The font sizes those metrics belong to.
    pub(super) fonts: FontSizes,
}

/// A hidden tab measured at a font size other than the shown tab's, with the
/// cell pixel size that size gives.
///
/// Only such tabs are listed: every other hidden tab's cells are the shown
/// tab's, which the steady-state check compares on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ZoomedTab {
    /// The tab.
    tab: TabId,
    /// The cell pixel size at the tab's font size.
    cell_px: (usize, usize),
}

/// Every hidden pane's target, and the cell sizes of the hidden tabs that are
/// not measured at the shown tab's.
///
/// Two values are equal exactly when sizing the panes would send the same
/// grids at the same cell sizes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct HiddenTargets {
    /// One target per pane, tabs in order.
    panes: Vec<HiddenPaneTarget>,
    /// The tabs in `panes` that have their own cell size, in tab order.
    zoomed: Vec<ZoomedTab>,
}

impl HiddenTargets {
    /// The cell pixel size `pane`'s resize carries: its tab's own when that
    /// tab is measured at another font size, else `active`. `None` when `pane`
    /// is not targeted.
    fn cell_px_of(&self, pane: PaneId, active: (usize, usize)) -> Option<(usize, usize)> {
        let tab = self.panes.iter().find(|target| target.pane == pane)?.tab;
        Some(self.cell_px_of_tab(tab, active))
    }

    /// The cell pixel size of `tab`'s panes: its own when it is measured at
    /// another font size, else `active`.
    fn cell_px_of_tab(&self, tab: TabId, active: (usize, usize)) -> (usize, usize) {
        self.zoomed
            .iter()
            .find(|zoomed| zoomed.tab == tab)
            .map_or(active, |zoomed| zoomed.cell_px)
    }
}

/// What [`HiddenSizing`] knows about the hidden panes' targets so far.
#[derive(Debug, Clone, PartialEq)]
enum HiddenLayoutState {
    /// No frame has run yet.
    NeverLaidOut,
    /// One or more frames have run but none has yet repeated the layout of the
    /// frame before it. The first frame can lay out before a restored window
    /// geometry or a tiling window manager's resize has applied, so its
    /// layout is not trusted until a second frame agrees with it.
    FirstSeen {
        /// The geometry of the latest frame.
        geometry: HiddenGeometry,
        /// When the first frame ran; bounds how long to wait for agreement.
        since: Instant,
    },
    /// What the last retarget was given.
    Targeted {
        /// The geometry the targets were computed from.
        geometry: HiddenGeometry,
        /// The targets themselves, each with the grid last sent to its pane.
        key: HiddenTargets,
    },
}

/// What a frame does with the targets it just computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayoutDecision {
    /// The scheduler already has these targets.
    Keep,
    /// The layout has not been confirmed stable; remember `geometry` and look
    /// again next frame.
    AwaitStableLayout {
        /// When the first frame ran, carried forward.
        since: Instant,
    },
    /// Hand the targets to the scheduler with this urgency.
    Retarget(RetargetUrgency),
}

/// A window's hidden-pane sizing: the scheduler, the order tabs were shown in,
/// and the targets it was last given.
///
/// Invariant: the scheduler is retargeted only when the hidden-pane targets
/// change, and only a change of geometry (the sizes themselves moving) restarts
/// the settle wait; a change in which panes are hidden, with the geometry
/// unchanged, replaces the waiting set without delaying it.
#[derive(Debug, Clone)]
pub(super) struct HiddenSizing {
    /// Decides when each hidden pane is sent its resize.
    scheduler: HiddenResizeScheduler,
    /// Tabs in most-recently-shown order.
    recency: TabRecency,
    /// The targets the scheduler was last given.
    laid_out: HiddenLayoutState,
    /// Most hidden panes that may be resizing at once across every window of
    /// the application; at least 1.
    batch_limit: usize,
    /// The cell pixel size the cell-size pass last ran with; `None` before its
    /// first run.
    cell_pass_px: Option<(usize, usize)>,
}

impl HiddenSizing {
    /// Hidden-pane sizing for a window, batching as many panes at once as
    /// this machine allows.
    pub(super) fn new() -> Self {
        Self::with_batch_limit(batch_limit())
    }

    /// Hidden-pane sizing that allows `batch_limit` panes (at least 1) to be
    /// resizing at once across the application.
    fn with_batch_limit(batch_limit: usize) -> Self {
        Self {
            scheduler: HiddenResizeScheduler::new(),
            recency: TabRecency::default(),
            laid_out: HiddenLayoutState::NeverLaidOut,
            batch_limit: batch_limit.max(1),
            cell_pass_px: None,
        }
    }

    /// Number of this window's hidden panes sent a resize and not yet
    /// finished. Other windows count it against the shared batch.
    pub(super) fn in_flight_len(&self) -> usize {
        self.scheduler.in_flight_len()
    }

    /// Release the batch slot of every in-flight resize that has finished or
    /// timed out, without a frame: no retarget, no dispatch.
    ///
    /// The batch is shared by every window of the application, and a resize
    /// is released only by the window it was sent from, which does it in its
    /// frame. A window that receives no frames (hidden, on another workspace)
    /// would hold its slots until it is shown, stalling hidden-pane sizing in
    /// the windows that are drawn; its frameless pass calls this instead.
    /// Targets and new dispatches wait for the window's next frame: a window
    /// that is not drawn shows nothing whose size could be stale.
    pub(super) fn release_finished(&mut self, tabs: &TabManager, now: Instant) {
        self.scheduler
            .complete_in_flight(now, &|pane| observed_grid(tabs, pane));
    }

    /// Whether any frame has run since this was created.
    #[cfg(test)]
    pub(super) fn has_laid_out(&self) -> bool {
        self.laid_out != HiddenLayoutState::NeverLaidOut
    }

    /// Run one frame of hidden-pane sizing.
    ///
    /// Call once per frame after the active tab's panes have been laid out
    /// and sent their live resizes ([`size_window_panes`] does both, in that
    /// order). `geometry` is what that frame used: its
    /// central rect, its cell metrics and the font size those metrics belong
    /// to. `cells` carries the cell size in physical pixels (sent with each
    /// resize) and measures the cell size of any other font size.
    /// `other_windows_in_flight` is the number of hidden panes the
    /// application's other windows have in flight: the batch is shared, so
    /// this window may only fill what they leave free.
    ///
    /// A window with one tab has no hidden pane, so when the scheduler also
    /// has nothing waiting or in flight the frame has no work and returns at
    /// once, before the recency, scheduler and layout steps. While any resize
    /// is still tracked (the last hidden tab was just closed, say) the frame
    /// runs in full, so the scheduler forgets the closed panes and frees their
    /// slots; it is idle only after that.
    ///
    /// Returns the instant the window must wake by itself, if any.
    pub(super) fn frame(
        &mut self,
        tabs: &mut TabManager,
        now: Instant,
        geometry: HiddenGeometry,
        cells: CellSizes<'_>,
        other_windows_in_flight: usize,
    ) -> Option<Instant> {
        if tabs.tab_count() == 1 && self.scheduler.is_idle() {
            self.forget_targets();
            return None;
        }

        let active_tab = tabs.active_tab().id;
        self.recency.shown(active_tab);
        self.scheduler.promote(active_tab);

        // Cell sizes that are not finite and positive cannot measure a grid
        // (the grid function would log a fallback for every pane): leave the
        // targets as they were and let in-flight resizes finish.
        let layout_wake = if metrics_can_measure_a_grid(&geometry.metrics) {
            if self.nothing_to_retarget(tabs, active_tab, geometry, cells) {
                None
            } else {
                let targets = hidden_targets(tabs, active_tab, geometry, cells);
                let decision = self.decide(now, geometry, &targets);
                self.resend_changed_cell_sizes(tabs, &targets, decision, cells.active);
                self.apply_layout_decision(tabs, now, geometry, targets, decision)
            }
        } else {
            None
        };

        // Finish what has finished before counting free slots, so a slot
        // freed this frame is used this frame: nothing wakes the window for
        // a dispatch that waits for the next one.
        self.release_finished(tabs, now);
        let in_use = self
            .scheduler
            .in_flight_len()
            .saturating_add(other_windows_in_flight);
        let free_slots = self.batch_limit.saturating_sub(in_use);

        let step = {
            let tabs: &TabManager = tabs;
            self.scheduler.poll(
                now,
                free_slots,
                |pane| observed_grid(tabs, pane),
                &self.recency,
            )
        };

        for (pane_id, grid) in step.dispatch {
            let cell_px = self.cell_px_of(pane_id, cells.active);
            if let Err(e) = send_resize(tabs, pane_id, grid, cell_px) {
                // A send only fails when the channel is disconnected: the
                // pane's program has ended. The dead-pane drain reaps it,
                // unless the user chose to keep the window.
                debug!("Hidden-pane resize for {pane_id} not sent, its channel is closed: {e}");
                // A pane that cannot be sent to would only hold its slot until
                // the in-flight timeout.
                self.scheduler.forget(pane_id);
            }
        }

        match (step.next_wake, layout_wake) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Drop what the last retarget recorded, as a window with no hidden pane
    /// has no targets: the next frame that has hidden panes lays out as a
    /// window's first does, waiting for a second frame with the same geometry
    /// before it trusts the layout.
    ///
    /// Without this, the targets of tabs that have since closed, and the
    /// geometry from before the window stopped running the layout step, would
    /// be compared against when a tab opens later. The recency order is left
    /// alone: it only ranks tabs, and ids of closed tabs are never reused.
    fn forget_targets(&mut self) {
        if !matches!(self.laid_out, HiddenLayoutState::NeverLaidOut) {
            self.laid_out = HiddenLayoutState::NeverLaidOut;
            self.cell_pass_px = None;
        }
    }

    /// Whether this frame has nothing for the layout step to do: the steady
    /// state of every frame after the targets were last handed over.
    ///
    /// True exactly when the slow path (`hidden_targets`, [`Self::decide`],
    /// `resend_changed_cell_sizes`, [`Self::apply_layout_decision`]) would
    /// decide [`LayoutDecision::Keep`] and find nothing to re-send: the
    /// targets were handed over ([`HiddenLayoutState::Targeted`]) from this
    /// same `geometry`, the cell pixel size is the one the cell-size pass last
    /// ran with, and every target the tabs produce now equals, in order, the
    /// one that was handed over. The comparison walks the same targets the slow
    /// path builds, through the same function, but compares each as it is
    /// produced instead of collecting them, so the frame allocates no target
    /// list, no key, and no layout.
    ///
    /// Inputs of the slow path's answer, and where each is compared:
    ///
    /// - the central rect, the metrics and both font sizes: `geometry` equality;
    /// - the shown tab's cell pixel size: against `cell_pass_px`; a hidden
    ///   tab's own cell size is part of the stored targets ([`HiddenTargets`]), and
    ///   the walk produces it for each such tab, so it is compared too;
    /// - which tabs and panes exist, their order and their count: the walk
    ///   must produce exactly the stored targets, no more and no fewer;
    /// - each tab's zoomed pane, split ratios and font zoom: they shape the
    ///   targets the walk produces (a tab whose font size differs gets its own
    ///   cell size, and its panes' grids move with the layout);
    /// - each pane's last-sent grid: part of the target, so part of the compare.
    ///
    /// Anything that differs falls back to the slow path, which makes the
    /// decision; this answer is only ever an early `Keep`.
    fn nothing_to_retarget(
        &self,
        tabs: &TabManager,
        active_tab: TabId,
        geometry: HiddenGeometry,
        cells: CellSizes<'_>,
    ) -> bool {
        let HiddenLayoutState::Targeted {
            geometry: previous,
            key,
        } = &self.laid_out
        else {
            return false;
        };
        if *previous != geometry || self.cell_pass_px != Some(cells.active) {
            return false;
        }
        let mut stored_zoomed = key.zoomed.iter();
        let mut stored = key.panes.iter();
        let walk = for_each_hidden_target(
            tabs,
            active_tab,
            geometry,
            cells,
            |zoomed| {
                if stored_zoomed.next() == Some(&zoomed) {
                    ControlFlow::Continue(())
                } else {
                    ControlFlow::Break(())
                }
            },
            |target| {
                if stored.next() == Some(&target) {
                    ControlFlow::Continue(())
                } else {
                    ControlFlow::Break(())
                }
            },
        );
        walk.is_continue() && stored.next().is_none() && stored_zoomed.next().is_none()
    }

    /// Send each hidden pane in `targets` whose grid is already the target but
    /// whose last-sent cell pixel size is not its tab's.
    ///
    /// The scheduler works in grids, so a pane that only needs the new cell size
    /// never reaches it. The comparison and the record are the active pane loop's
    /// own ([`Pane::send_size_if_changed`](super::panes::Pane::send_size_if_changed)),
    /// so the two cannot disagree about what has been sent. A pane whose grid still
    /// has to change is left to the scheduler, which sends the cell size with it.
    ///
    /// This is on the steady-state path, so it runs only when something it
    /// depends on may have changed: the shown tab's cell size differs from the
    /// last run's, or the layout `decision` is not [`LayoutDecision::Keep`]. A pane's cell
    /// size only goes stale when the cell size changes or when the pane becomes
    /// a target, and the second always changes the targets, which `decide`
    /// reports as a retarget (and the frames before the layout is trusted are
    /// not `Keep` either). A geometry change with identical targets runs the
    /// pass without need, which costs one scan and never misses a pane. A send
    /// that fails (a dead pane) is not retried until one of those changes; the
    /// dead-pane drain reaps the pane.
    fn resend_changed_cell_sizes(
        &mut self,
        tabs: &mut TabManager,
        targets: &HiddenTargets,
        decision: LayoutDecision,
        active_cell_px: (usize, usize),
    ) {
        if decision == LayoutDecision::Keep && self.cell_pass_px == Some(active_cell_px) {
            return;
        }
        self.cell_pass_px = Some(active_cell_px);
        for target in &targets.panes {
            if target.last_sent != Some(target.target) {
                continue;
            }
            // The target names its tab, so only that tab's tree is searched.
            let Some(pane) = tabs
                .iter_mut()
                .find(|tab| tab.id == target.tab)
                .and_then(|tab| tab.pane_tree.find_mut(target.pane))
            else {
                continue;
            };
            let grid = (target.target.cols, target.target.rows);
            let cell_px = targets.cell_px_of_tab(target.tab, active_cell_px);
            if pane.send_size_if_changed(grid, cell_px) == PaneSizeChange::CellSizeOnly {
                debug!(
                    "Hidden pane {} re-sent its cell size {cell_px:?}, its grid unchanged",
                    target.pane
                );
            }
        }
    }

    /// Act on `decision`, made by [`Self::decide`] for `targets`: hand them to
    /// the scheduler when they differ from the last set.
    ///
    /// Startup sizing: the chrome heights are unknown before the first frame
    /// and the first frame's layout may still move, so hidden tabs are sized
    /// on the first frame whose geometry equals the frame before it (normally
    /// the second), before any switch is possible. If `SETTLE_DELAY` passes
    /// without two such frames the ordinary settle path takes over. After
    /// that, a change of `geometry` waits for the size to settle, and a change
    /// of the targets alone (a tab switched, opened or closed, or a pane's
    /// last-sent grid reset) replaces the waiting set but keeps the
    /// scheduler's current eligibility, so panes already waiting are not
    /// delayed by it.
    ///
    /// Returns the instant to wake at when startup sizing is still waiting
    /// for a second frame and there are panes to size, so that frame happens
    /// without something else having to request it.
    fn apply_layout_decision(
        &mut self,
        tabs: &TabManager,
        now: Instant,
        geometry: HiddenGeometry,
        targets: HiddenTargets,
        decision: LayoutDecision,
    ) -> Option<Instant> {
        match decision {
            LayoutDecision::Keep => None,
            LayoutDecision::AwaitStableLayout { since } => {
                let wake = (!targets.panes.is_empty()).then_some(now);
                self.laid_out = HiddenLayoutState::FirstSeen { geometry, since };
                wake
            }
            LayoutDecision::Retarget(urgency) => {
                self.scheduler.retarget(now, targets.panes.clone(), urgency);
                self.laid_out = HiddenLayoutState::Targeted {
                    geometry,
                    key: targets,
                };
                self.recency
                    .retain(|tab| tabs.iter().any(|live| live.id == tab));
                None
            }
        }
    }

    /// The cell pixel size `pane`'s resize carries: its tab's own cell size
    /// when the targets last handed over measured the tab at another font
    /// size, else `active`.
    fn cell_px_of(&self, pane: PaneId, active: (usize, usize)) -> (usize, usize) {
        let HiddenLayoutState::Targeted { key, .. } = &self.laid_out else {
            return active;
        };
        key.cell_px_of(pane, active).unwrap_or(active)
    }

    /// What to do with `targets` computed from `geometry` at `now`.
    fn decide(
        &self,
        now: Instant,
        geometry: HiddenGeometry,
        targets: &HiddenTargets,
    ) -> LayoutDecision {
        match &self.laid_out {
            HiddenLayoutState::NeverLaidOut => LayoutDecision::AwaitStableLayout { since: now },
            HiddenLayoutState::FirstSeen {
                geometry: previous,
                since,
            } => {
                if *previous == geometry {
                    LayoutDecision::Retarget(RetargetUrgency::Immediate)
                } else if now.saturating_duration_since(*since) >= SETTLE_DELAY {
                    LayoutDecision::Retarget(RetargetUrgency::Settle)
                } else {
                    LayoutDecision::AwaitStableLayout { since: *since }
                }
            }
            HiddenLayoutState::Targeted {
                geometry: previous, ..
            } if *previous != geometry => LayoutDecision::Retarget(RetargetUrgency::Settle),
            HiddenLayoutState::Targeted { key, .. } if key != targets => {
                LayoutDecision::Retarget(RetargetUrgency::KeepEligibility)
            }
            HiddenLayoutState::Targeted { .. } => LayoutDecision::Keep,
        }
    }
}

/// Whether the cell metrics can measure a grid: both cell sizes finite and
/// positive.
fn metrics_can_measure_a_grid(metrics: &PaneGridMetrics) -> bool {
    [metrics.logical_char_w, metrics.logical_char_h]
        .iter()
        .all(|size| size.is_finite() && *size > 0.0)
}

/// Whether two effective font sizes are the same size.
fn same_font_size(a: f32, b: f32) -> bool {
    (a - b).abs() < f32::EPSILON
}

/// The target of every pane in every tab but `active_tab`, and the cell size
/// of each tab that is not measured at the shown tab's font size.
///
/// A tab's cells are measured at the size it is drawn at: the base size with
/// the tab's font zoom.
fn hidden_targets(
    tabs: &TabManager,
    active_tab: TabId,
    geometry: HiddenGeometry,
    cells: CellSizes<'_>,
) -> HiddenTargets {
    let mut targets = HiddenTargets::default();
    // The visitors never break, so the walk always completes.
    let _ = for_each_hidden_target(
        tabs,
        active_tab,
        geometry,
        cells,
        |zoomed| {
            targets.zoomed.push(zoomed);
            ControlFlow::<()>::Continue(())
        },
        |target| {
            targets.panes.push(target);
            ControlFlow::<()>::Continue(())
        },
    );
    targets
}

/// Call `visit_zoomed` with each tab [`hidden_targets`] lists as measured at
/// another font size, just before `visit_pane` is called with each of its
/// panes' targets, and `visit_pane` with every pane [`hidden_targets`] lists,
/// in the same order, stopping at the first call that breaks.
///
/// This is the one place the targets are computed: [`hidden_targets`]
/// collects them and the steady-state check compares them as they are
/// produced, so the two cannot disagree about which panes are targeted or
/// what their grids are. The walk allocates nothing: the layout is visited
/// rather than collected, and a tab at the shown size needs no measurement. A
/// tab whose font size cannot be measured is skipped.
///
/// The tab's cell size goes to its own visitor, not into each pane's target,
/// so the per-pane work of a steady frame is the same whatever the tabs' zoom.
fn for_each_hidden_target<B>(
    tabs: &TabManager,
    active_tab: TabId,
    geometry: HiddenGeometry,
    cells: CellSizes<'_>,
    mut visit_zoomed: impl FnMut(ZoomedTab) -> ControlFlow<B>,
    mut visit_pane: impl FnMut(HiddenPaneTarget) -> ControlFlow<B>,
) -> ControlFlow<B> {
    let HiddenGeometry {
        central_rect,
        metrics,
        fonts,
    } = geometry;
    for tab in tabs.iter().filter(|tab| tab.id != active_tab) {
        let tab_font = tab.font_zoom.effective_size(fonts.base);
        let zoomed;
        let tab_metrics = if same_font_size(tab_font, fonts.active) {
            &metrics
        } else if let Some((cell_px, measured)) = cells.measure_other(tab_font, metrics) {
            visit_zoomed(ZoomedTab {
                tab: tab.id,
                cell_px,
            })?;
            zoomed = measured;
            &zoomed
        } else {
            continue;
        };
        let tab_id = tab.id;
        try_for_each_pane_grid(tab, central_rect, tab_metrics, |pane_id, pane, target| {
            let Some(pane) = pane else {
                return ControlFlow::Continue(());
            };
            let (cols, rows) = pane.view_state.last_sent_size;
            visit_pane(HiddenPaneTarget {
                tab: tab_id,
                pane: pane_id,
                target,
                last_sent: ((cols, rows) != (0, 0)).then_some(PaneGrid { cols, rows }),
            })
        })?;
    }
    ControlFlow::Continue(())
}

/// The grid `pane`'s latest published snapshot reports; `None` when the pane
/// no longer exists in any tab.
fn observed_grid(tabs: &TabManager, pane: PaneId) -> Option<PaneGrid> {
    let pane = tabs.iter().find_map(|tab| tab.pane_tree.find(pane))?;
    let snapshot = pane.arc_swap.load();
    Some(PaneGrid {
        cols: snapshot.term_width,
        rows: snapshot.term_height,
    })
}

/// Send `pane_id` a resize to `grid` and record it as the pane's last sent
/// size. A failed send leaves the recorded size alone and is returned for the
/// caller to log. A pane that no longer exists is skipped: the scheduler
/// drops it on its next poll.
fn send_resize(
    tabs: &mut TabManager,
    pane_id: PaneId,
    grid: PaneGrid,
    cell_px: (usize, usize),
) -> Result<(), crossbeam_channel::SendError<InputEvent>> {
    let Some(pane) = tabs
        .iter_mut()
        .find_map(|tab| tab.pane_tree.find_mut(pane_id))
    else {
        return Ok(());
    };
    pane.input_tx.send(InputEvent::Resize(
        grid.cols, grid.rows, cell_px.0, cell_px.1,
    ))?;
    pane.view_state
        .record_sent_size((grid.cols, grid.rows), cell_px);
    Ok(())
}

/// Whether a sizing pass changed the character grid of any shown pane.
///
/// A cell pixel size change on an unchanged grid is not a grid change: it
/// reflows nothing, and the resize overlay is not shown for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActiveGridChange {
    /// At least one shown pane was sent a different column or row count.
    Changed,
    /// Every shown pane kept its column and row counts.
    Unchanged,
}

/// What one [`size_window_panes`] pass reports to the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SizingOutcome {
    /// Whether the shown tab's grid moved; the resize overlay's trigger.
    pub(super) grid: ActiveGridChange,
    /// The instant the window must wake by itself for hidden-pane sizing, if
    /// any.
    pub(super) wake: Option<Instant>,
}

/// Size every pane of the window for this frame: the shown tab's panes first,
/// then the panes of the hidden tabs.
///
/// `layout` is the shown tab's layout inside `geometry.central_rect`, the same
/// value the frame then draws from. Each laid-out pane is given the grid its
/// content rect holds at `geometry.metrics` and is sent a resize when that
/// grid or `cells.active` differs from what it was last sent. Then
/// [`HiddenSizing::frame`] sizes the hidden tabs from that same `geometry`.
///
/// Invariant: hidden tabs are sized after the shown tab's panes and from the
/// same geometry, so the two cannot disagree about a pane's grid, and a tab
/// that became active this frame has already been resized live by the time it
/// leaves the hidden queue. The shown tab's resizes are all sent before any of
/// its panes is drawn, and still before the snapshot each pane draws from is
/// loaded in the same frame.
///
/// `other_windows_in_flight` is the number of hidden panes the application's
/// other windows have in flight: the hidden batch is shared by every window.
pub(super) fn size_window_panes(
    tabs: &mut TabManager,
    sizing: &mut HiddenSizing,
    layout: &TabPaneLayout,
    geometry: HiddenGeometry,
    cells: CellSizes<'_>,
    now: Instant,
    other_windows_in_flight: usize,
) -> SizingOutcome {
    let mut grid_change = ActiveGridChange::Unchanged;
    for &(pane_id, pane_rect) in &layout.panes {
        // Measure the character grid of what the borders and any title bar
        // leave of the pane rect.
        let rects = pane_rects(
            pane_rect,
            geometry.central_rect,
            layout.borders,
            &geometry.metrics,
        );
        let PaneGrid { cols, rows } = pane_grid(rects.content, &geometry.metrics);

        let Some(pane) = tabs.active_tab_mut().pane_tree.find_mut(pane_id) else {
            // A dialog earlier in the frame (a forced close) can remove a pane
            // after the layout was taken, so the layout may still name it.
            debug!("Pane {pane_id} was closed after the layout was taken; not sizing it");
            continue;
        };

        // Debounced resize: only send when the char dims or the cell pixel
        // size changed. A new cell size on an unchanged grid is sent too: the
        // PTY thread re-derives what each placed image covers from it. Only
        // a grid change counts toward the resize overlay.
        if pane.send_size_if_changed((cols, rows), cells.active) == PaneSizeChange::Grid {
            grid_change = ActiveGridChange::Changed;
        }
    }

    let wake = sizing.frame(tabs, now, geometry, cells, other_windows_in_flight);
    SizingOutcome {
        grid: grid_change,
        wake,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use crossbeam_channel::Receiver;
    use freminal_common::config::PaneTitleBar;
    use freminal_common::geometry::point;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;

    use super::*;
    use crate::gui::app_impl::window_bench::detached_pane;
    use crate::gui::hidden_resize::{IN_FLIGHT_TIMEOUT, SETTLE_DELAY};
    use crate::gui::pane_grid::{tab_pane_grids, tab_pane_layout};
    use crate::gui::panes::{Pane, PaneIdGenerator, SplitDirection};
    use crate::gui::test_support::{tab_with_input_rx, window_of};

    /// 10 × 20 logical pixels per cell, so a 800 × 600 rect is 80 × 30.
    const METRICS: PaneGridMetrics = PaneGridMetrics {
        logical_char_w: 10.0,
        logical_char_h: 20.0,
        gutter_inset_logical: 0.0,
        pane_title_bar: PaneTitleBar::Never,
    };

    /// The physical cell size sent with each resize; deliberately unlike the
    /// logical size so a mix-up shows.
    const CELL_PX: (usize, usize) = (7, 13);

    const FONTS: FontSizes = FontSizes {
        base: 14.0,
        active: 14.0,
    };

    /// A resize a pane received: its index in the window's tab order and the
    /// grid it was sent.
    type Resized = (usize, (usize, usize));

    fn geometry_of(central_rect: Rect, metrics: PaneGridMetrics) -> HiddenGeometry {
        HiddenGeometry {
            central_rect,
            metrics,
            fonts: FONTS,
        }
    }

    /// The font size of a tab zoomed by [`ZOOM_POINTS`] from [`FONTS`]' base.
    const ZOOMED_FONT: f32 = 28.0;

    /// The zoom that takes [`FONTS`]' base size to [`ZOOMED_FONT`].
    const ZOOM_POINTS: f32 = 14.0;

    /// The physical cell size at [`ZOOMED_FONT`]: twice [`CELL_PX`], as the
    /// font manager would measure for a doubled size.
    const ZOOMED_CELL_PX: (usize, usize) = (14, 26);

    /// The measurement the font manager stands in for: only [`ZOOMED_FONT`] is
    /// measurable, so a tab at any other size is left alone.
    fn measure_zoomed_cells(size: f32) -> Option<(usize, usize)> {
        same_font_size(size, ZOOMED_FONT).then_some(ZOOMED_CELL_PX)
    }

    fn central(width: f32) -> Rect {
        Rect::from_min_max(point(0.0, 0.0), point(width, 600.0))
    }

    /// A window of single-pane tabs with their input receivers; tab 0 is
    /// active. Index `n` is tab `n`, its pane and its receiver.
    struct Fixture {
        tabs: TabManager,
        receivers: Vec<Receiver<InputEvent>>,
        pane_ids: Vec<PaneId>,
        sizing: HiddenSizing,
        base: Instant,
    }

    impl Fixture {
        /// `tab_count` tabs, hidden panes batched `batch` at a time.
        fn new(tab_count: u64, batch: usize) -> Self {
            let mut ids = PaneIdGenerator::new(0);
            let (mut tabs, receivers) = window_of(&mut ids, tab_count);
            tabs.switch_to(0).unwrap();
            let pane_ids = tabs
                .iter()
                .map(|tab| tab.pane_tree.iter_panes().unwrap()[0].id)
                .collect();
            Self {
                tabs,
                receivers,
                pane_ids,
                sizing: HiddenSizing::with_batch_limit(batch),
                base: Instant::now(),
            }
        }

        fn at(&self, ms: u64) -> Instant {
            self.base + Duration::from_millis(ms)
        }

        fn pane(&self, index: usize) -> &Pane {
            let id = self.pane_ids[index];
            self.tabs
                .iter()
                .find_map(|tab| tab.pane_tree.find(id))
                .unwrap()
        }

        fn pane_mut(&mut self, index: usize) -> &mut Pane {
            let id = self.pane_ids[index];
            self.pane_by_id_mut(id)
        }

        /// One frame at `ms` after the base instant: the shown tab's panes,
        /// then hidden-pane sizing, through the function a real frame uses.
        fn frame(&mut self, ms: u64, central_rect: Rect) -> Option<Instant> {
            self.frame_with_others(ms, central_rect, 0)
        }

        /// As [`Self::frame`], with `others` hidden panes in flight in other
        /// windows.
        fn frame_with_others(
            &mut self,
            ms: u64,
            central_rect: Rect,
            others: usize,
        ) -> Option<Instant> {
            self.size(ms, central_rect, CELL_PX, others).wake
        }

        /// One sizing pass at `ms` with the cell pixel size `cell_px`, as the
        /// frame's `central_rect` and [`METRICS`] lay it out.
        fn size(
            &mut self,
            ms: u64,
            central_rect: Rect,
            cell_px: (usize, usize),
            others: usize,
        ) -> SizingOutcome {
            self.size_with(
                ms,
                geometry_of(central_rect, METRICS),
                CellSizes::new(cell_px, 1.0, &measure_zoomed_cells),
                others,
            )
        }

        /// One sizing pass at `ms` with the given geometry and cell sizes, laying
        /// the shown tab out in `geometry.central_rect`.
        fn size_with(
            &mut self,
            ms: u64,
            geometry: HiddenGeometry,
            cells: CellSizes<'_>,
            others: usize,
        ) -> SizingOutcome {
            let layout = tab_pane_layout(self.tabs.active_tab(), geometry.central_rect);
            let now = self.at(ms);
            size_window_panes(
                &mut self.tabs,
                &mut self.sizing,
                &layout,
                geometry,
                cells,
                now,
                others,
            )
        }

        /// Run a frame, then drain every pane's input channel and return the
        /// resizes found, in tab order.
        fn pump(&mut self, ms: u64, central_rect: Rect) -> Vec<Resized> {
            self.frame(ms, central_rect);
            self.drain()
        }

        fn drain(&self) -> Vec<Resized> {
            let mut resized = Vec::new();
            for (index, rx) in self.receivers.iter().enumerate() {
                for event in rx.try_iter() {
                    if let InputEvent::Resize(cols, rows, w, h) = event {
                        assert!(
                            [CELL_PX, ZOOMED_CELL_PX].contains(&(w, h)),
                            "a known cell size is sent with every resize, got {:?}",
                            (w, h)
                        );
                        resized.push((index, (cols, rows)));
                    }
                }
            }
            resized
        }

        /// Publish, for each pane in `resized`, a snapshot at the grid it
        /// was sent: what the PTY thread does once the resize is applied.
        fn finish(&self, resized: &[Resized]) {
            for &(index, (cols, rows)) in resized {
                let mut snapshot = TerminalSnapshot::empty();
                snapshot.term_width = cols;
                snapshot.term_height = rows;
                self.pane(index).arc_swap.store(Arc::new(snapshot));
            }
        }

        /// Pump frames at `ms`, `ms + 1`, ... finishing every resize found,
        /// until a frame finds none and nothing is pending. Returns every
        /// hidden-pane resize in dispatch order and the last frame's time.
        fn run_to_idle(&mut self, mut ms: u64, central_rect: Rect) -> (Vec<Resized>, u64) {
            let mut all = Vec::new();
            for _ in 0..64 {
                let found = self.pump(ms, central_rect);
                self.finish(&found);
                let quiet = found.is_empty()
                    && matches!(self.sizing.laid_out, HiddenLayoutState::Targeted { .. })
                    && self.sizing.scheduler.in_flight_len() == 0
                    && self.sizing.scheduler.waiting_len() == 0;
                all.extend(
                    found
                        .into_iter()
                        .filter(|(i, _)| *i != self.tabs.active_index()),
                );
                if quiet {
                    return (all, ms);
                }
                ms += 1;
            }
            panic!("hidden sizing never went idle");
        }

        fn last_sent(&self, index: usize) -> (usize, usize) {
            self.pane(index).view_state.last_sent_size
        }

        fn is_pending(&self, index: usize) -> bool {
            self.sizing.scheduler.is_pending(self.pane_ids[index])
        }

        /// Split tab `tab_index`'s only pane side by side. Returns the new
        /// pane and the index its input receiver has in `receivers` (resizes
        /// it is sent are reported under that index).
        fn split_tab(&mut self, tab_index: usize) -> (PaneId, usize) {
            let mut ids = PaneIdGenerator::new(1000 + u64::try_from(self.receivers.len()).unwrap());
            let (pane, rx) = detached_pane(ids.next_id());
            let new_id = pane.id;
            let target = self.pane_ids[tab_index];
            self.tabs
                .iter_mut()
                .nth(tab_index)
                .unwrap()
                .pane_tree
                .split_with_id(target, SplitDirection::Horizontal, pane)
                .unwrap();
            self.receivers.push(rx);
            self.pane_ids.push(new_id);
            (new_id, self.receivers.len() - 1)
        }

        /// Open a tab of one pane after the last, keeping the first tab shown.
        /// Returns the new tab's index in `receivers` and in tab order.
        fn open_tab(&mut self) -> usize {
            let index = self.receivers.len();
            let mut ids = PaneIdGenerator::new(2000 + u64::try_from(index).unwrap());
            let pane_id = ids.next_id();
            let (tab, rx) =
                tab_with_input_rx(TabId::offset(u64::try_from(index).unwrap()), pane_id);
            self.tabs.add_tab(tab);
            self.tabs.switch_to(0).unwrap();
            self.receivers.push(rx);
            self.pane_ids.push(pane_id);
            index
        }

        fn pane_by_id_mut(&mut self, id: PaneId) -> &mut Pane {
            self.tabs
                .iter_mut()
                .find_map(|tab| tab.pane_tree.find_mut(id))
                .unwrap()
        }
    }

    fn no_resizes() -> Vec<Resized> {
        Vec::new()
    }

    /// The resizes in `resized` not sent to tab 0, the active tab in the
    /// tests that use this.
    fn hidden_only(resized: Vec<Resized>) -> Vec<Resized> {
        resized.into_iter().filter(|(i, _)| *i != 0).collect()
    }

    /// Pump frames until `in_flight` hidden panes have been sent a resize and
    /// none has finished. Returns the hidden resizes sent and the time of the
    /// last frame.
    fn until_in_flight(f: &mut Fixture, in_flight: usize) -> (Vec<Resized>, u64) {
        let rect = central(800.0);
        for ms in 0..32 {
            let found = hidden_only(f.pump(ms, rect));
            if f.sizing.in_flight_len() == in_flight {
                return (found, ms);
            }
        }
        panic!("hidden sizing never had {in_flight} resizes in flight");
    }

    #[test]
    fn release_finished_frees_a_finished_slot_without_a_frame() {
        let mut f = Fixture::new(4, 2);
        let (sent, ms) = until_in_flight(&mut f, 2);
        assert_eq!(sent.len(), 2);

        f.sizing.release_finished(&f.tabs, f.at(ms + 1));
        assert_eq!(
            f.sizing.in_flight_len(),
            2,
            "nothing has reported the new grid yet"
        );

        f.finish(&sent);
        f.sizing.release_finished(&f.tabs, f.at(ms + 2));

        assert_eq!(f.sizing.in_flight_len(), 0, "the finished slots are free");
        assert_eq!(
            f.drain(),
            no_resizes(),
            "releasing dispatches nothing: the waiting pane waits for a frame"
        );
        assert_eq!(f.sizing.scheduler.waiting_len(), 1);
    }

    #[test]
    fn release_finished_frees_a_timed_out_slot_without_a_frame() {
        let mut f = Fixture::new(4, 2);
        let (_sent, ms) = until_in_flight(&mut f, 2);

        f.sizing
            .release_finished(&f.tabs, f.at(ms) + IN_FLIGHT_TIMEOUT);

        assert_eq!(
            f.sizing.in_flight_len(),
            0,
            "a resize that was never answered does not hold its slot for ever"
        );
    }

    #[test]
    fn startup_sizes_every_hidden_pane_in_batches() {
        let mut f = Fixture::new(6, 2);
        let rect = central(800.0);
        let mut by_frame: Vec<Vec<usize>> = Vec::new();

        for ms in 0..8 {
            let found = f.pump(ms, rect);
            assert!(
                f.sizing.scheduler.in_flight_len() <= 2,
                "never more than the batch size in flight"
            );
            by_frame.push(
                found
                    .iter()
                    .filter(|(i, _)| *i != 0)
                    .map(|(i, _)| *i)
                    .collect(),
            );
            f.finish(&found);
        }

        assert_eq!(
            by_frame
                .into_iter()
                .filter(|b| !b.is_empty())
                .collect::<Vec<_>>(),
            vec![vec![1, 2], vec![3, 4], vec![5]],
            "each frame sends the next batch only after the last one reported"
        );
        for index in 1..6 {
            assert_eq!(f.last_sent(index), (80, 30), "tab {index} is sized");
        }
    }

    #[test]
    fn each_hidden_pane_is_sent_its_startup_size_exactly_once() {
        let mut f = Fixture::new(4, 8);
        let (all, _) = f.run_to_idle(0, central(800.0));
        assert_eq!(all, vec![(1, (80, 30)), (2, (80, 30)), (3, (80, 30))]);
    }

    #[test]
    fn a_settled_resize_reaches_every_hidden_pane() {
        let mut f = Fixture::new(3, 8);
        let (_, ms) = f.run_to_idle(0, central(800.0));
        let start = ms + 1000;

        let wake = f.frame(start, central(1000.0));
        assert_eq!(
            wake,
            Some(f.at(start) + SETTLE_DELAY),
            "the window is woken when the settle wait ends"
        );
        assert!(f.drain().iter().all(|(i, _)| *i == 0));

        f.frame(start + 149, central(1000.0));
        assert!(
            f.drain().iter().all(|(i, _)| *i == 0),
            "nothing is sent before the size has settled"
        );

        let found = f.pump(start + 150, central(1000.0));
        let hidden: Vec<Resized> = found.into_iter().filter(|(i, _)| *i != 0).collect();
        assert_eq!(hidden, vec![(1, (100, 30)), (2, (100, 30))]);
        f.finish(&hidden);
        f.frame(start + 151, central(1000.0));
        assert_eq!(f.last_sent(1), (100, 30));
        assert_eq!(f.last_sent(2), (100, 30));
    }

    #[test]
    fn a_drag_sends_each_hidden_pane_one_resize() {
        let mut f = Fixture::new(4, 8);
        let (_, ms) = f.run_to_idle(0, central(800.0));
        let start = ms + 1000;

        // Forty frames 10 ms apart, each a different width: every one is
        // inside the settle window of the one before.
        for step in 0..40_u16 {
            let at = start + u64::from(step) * 10;
            let found = f.pump(at, central(f32::from(800 + 10 * step)));
            assert!(
                found.iter().all(|(i, _)| *i == 0),
                "no hidden pane is resized while the window is still being dragged"
            );
        }

        let last = central(f32::from(800_u16 + 10 * 39));
        let settled = start + 39 * 10 + u64::try_from(SETTLE_DELAY.as_millis()).unwrap();
        let (all, _) = f.run_to_idle(settled, last);
        assert_eq!(
            all,
            vec![(1, (119, 30)), (2, (119, 30)), (3, (119, 30))],
            "one resize per hidden pane, to the final size"
        );
    }

    #[test]
    fn a_steady_frame_does_not_restart_the_settle_wait() {
        let mut f = Fixture::new(2, 8);
        let (_, ms) = f.run_to_idle(0, central(800.0));
        let start = ms + 1000;

        f.frame(start, central(1000.0));
        // The same size on every later frame must not push the deadline out.
        f.frame(start + 40, central(1000.0));
        f.frame(start + 100, central(1000.0));
        assert!(f.drain().iter().all(|(i, _)| *i == 0));

        let found = f.pump(start + 150, central(1000.0));
        assert!(
            found.contains(&(1, (100, 30))),
            "the deadline set by the first change still holds"
        );
    }

    #[test]
    fn switching_to_a_queued_tab_removes_it_from_the_queue() {
        let mut f = Fixture::new(3, 1);
        let rect = central(800.0);

        // The first frame only records the layout; the second sizes.
        f.pump(0, rect);
        let found = f.pump(1, rect);
        assert_eq!(
            found.iter().filter(|(i, _)| *i != 0).collect::<Vec<_>>(),
            vec![&(1, (80, 30))],
            "one pane in flight, the other waiting"
        );
        assert!(f.is_pending(2), "tab 2 is still queued");

        f.tabs.switch_to(2).unwrap();
        f.frame(2, rect);

        assert!(!f.is_pending(2), "the active tab is no longer scheduled");
        assert_eq!(
            f.drain(),
            vec![(2, (80, 30))],
            "its only resize is the active loop's, sent once"
        );
        assert_eq!(f.sizing.scheduler.waiting_len(), 0);
    }

    #[test]
    fn a_tab_switch_during_startup_batching_does_not_delay_the_remaining_panes() {
        let mut f = Fixture::new(5, 1);
        let rect = central(800.0);

        f.pump(0, rect);
        let first = f.pump(1, rect);
        f.finish(&first);
        assert!(f.is_pending(2) && f.is_pending(3) && f.is_pending(4));

        // The slot has freed and a tab is switched to on the same frame: the
        // next pane goes at once, with no settle wait.
        f.tabs.switch_to(4).unwrap();
        let found: Vec<Resized> = f
            .pump(2, rect)
            .into_iter()
            .filter(|(i, _)| *i != 4)
            .collect();
        assert_eq!(found, vec![(2, (80, 30))]);
        f.finish(&found);

        let (remaining, ms) = f.run_to_idle(3, rect);
        assert_eq!(remaining, vec![(3, (80, 30))]);
        assert!(
            ms < u64::try_from(SETTLE_DELAY.as_millis()).unwrap(),
            "startup finished without waiting out a settle delay"
        );
    }

    #[test]
    fn switching_tabs_inside_the_settle_window_does_not_move_the_deadline() {
        let mut f = Fixture::new(3, 8);
        let (_, ms) = f.run_to_idle(0, central(800.0));
        let start = ms + 1000;

        // The last frame of a drag.
        f.frame(start, central(1000.0));
        f.drain();

        f.tabs.switch_to(1).unwrap();
        f.frame(start + 100, central(1000.0));
        let wake = f.frame(start + 149, central(1000.0));
        assert!(
            f.drain().iter().all(|(i, _)| *i == 1),
            "only the active tab's own resize is sent before the deadline"
        );
        assert_eq!(
            wake,
            Some(f.at(start) + SETTLE_DELAY),
            "the switch did not push the deadline out"
        );

        let found = f.pump(start + 150, central(1000.0));
        let hidden: Vec<Resized> = found.into_iter().filter(|(i, _)| *i != 1).collect();
        // Tab 0 was live when the drag ended, so it is already at the final
        // size; only tab 2 is left.
        assert_eq!(hidden, vec![(2, (100, 30))]);
    }

    #[test]
    fn a_geometry_change_after_a_tab_switch_still_settles() {
        let mut f = Fixture::new(3, 8);
        let (_, ms) = f.run_to_idle(0, central(800.0));
        let start = ms + 1000;

        f.tabs.switch_to(1).unwrap();
        f.frame(start, central(800.0));
        f.drain();

        // The window then changes size: hidden panes wait for it to settle.
        let wake = f.frame(start + 10, central(1000.0));
        assert_eq!(wake, Some(f.at(start + 10) + SETTLE_DELAY));
        f.frame(start + 159, central(1000.0));
        assert!(f.drain().iter().all(|(i, _)| *i == 1));

        let found = f.pump(start + 160, central(1000.0));
        let hidden: Vec<Resized> = found.into_iter().filter(|(i, _)| *i != 1).collect();
        assert_eq!(hidden, vec![(0, (100, 30)), (2, (100, 30))]);
    }

    #[test]
    fn switching_to_an_already_sized_tab_needs_no_resize() {
        let mut f = Fixture::new(2, 8);
        let rect = central(800.0);
        let (_, ms) = f.run_to_idle(0, rect);
        assert_eq!(f.last_sent(1), (80, 30));

        f.tabs.switch_to(1).unwrap();
        let live = tab_pane_grids(f.tabs.active_tab(), rect, &METRICS);
        assert_eq!(
            live.iter()
                .map(|(_, g)| (g.cols, g.rows))
                .collect::<Vec<_>>(),
            vec![f.last_sent(1)],
            "the grid the active loop would compute is the one already sent"
        );

        let found = f.pump(ms + 1, rect);
        assert!(found.is_empty(), "showing the tab sends nothing");
    }

    #[test]
    fn a_hidden_tab_whose_font_size_cannot_be_measured_is_not_targeted() {
        let mut f = Fixture::new(3, 8);
        // 14 + 4 is a size the test measurement does not answer for.
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, 4.0);

        let (all, _) = f.run_to_idle(0, central(800.0));

        assert_eq!(
            all,
            vec![(2, (80, 30))],
            "only the measurable pane is sized"
        );
        assert!(!f.is_pending(1));
        assert_eq!(
            f.last_sent(1),
            (0, 0),
            "the unmeasurable pane is left alone"
        );
    }

    #[test]
    fn a_closed_tab_leaves_the_queue() {
        let mut f = Fixture::new(3, 1);
        f.pump(0, central(800.0));
        f.pump(1, central(800.0));
        assert!(f.is_pending(2));

        f.tabs.close_tab(2).unwrap();
        f.frame(2, central(800.0));

        assert!(!f.is_pending(2));
        assert_eq!(f.sizing.scheduler.waiting_len(), 0);
    }

    #[test]
    fn a_closed_pane_in_flight_is_forgotten() {
        let mut f = Fixture::new(3, 1);
        f.pump(0, central(800.0));
        f.pump(1, central(800.0));
        assert_eq!(f.sizing.scheduler.in_flight_len(), 1);

        f.tabs.close_tab(1).unwrap();
        let closed = f.pane_ids.remove(1);
        f.drain();
        f.frame(2, central(800.0));

        assert!(
            !f.sizing.scheduler.is_pending(closed),
            "a pane that no longer exists is dropped"
        );
        // Its slot went to the next waiting pane (the original third tab;
        // receivers keep their original indexes).
        assert_eq!(f.drain(), vec![(2, (80, 30))]);
        assert_eq!(f.sizing.scheduler.in_flight_len(), 1);
    }

    #[test]
    fn a_pane_that_cannot_be_sent_to_is_forgotten() {
        let mut f = Fixture::new(2, 1);
        // Drop pane 1's receiver: its channel is now closed.
        drop(std::mem::replace(
            &mut f.receivers[1],
            crossbeam_channel::unbounded().1,
        ));

        f.frame(0, central(800.0));
        f.frame(1, central(800.0));

        assert!(!f.is_pending(1), "the failed pane does not hold a slot");
        assert_eq!(f.last_sent(1), (0, 0), "nothing was recorded as sent");
    }

    #[test]
    fn recently_shown_tabs_are_resized_first() {
        let mut f = Fixture::new(4, 1);
        let rect = central(800.0);
        let (_, ms) = f.run_to_idle(0, rect);

        // Show tab 2, then tab 3.
        f.tabs.switch_to(2).unwrap();
        f.frame(ms + 1, rect);
        f.tabs.switch_to(3).unwrap();
        f.frame(ms + 2, rect);
        f.drain();

        let start = ms + 1000;
        f.frame(start, central(1000.0));
        let (all, _) = f.run_to_idle(start + 150, central(1000.0));

        assert_eq!(
            all.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            vec![2, 0, 1],
            "tabs are served most recently shown first, never-shown last"
        );
    }

    #[test]
    fn the_wake_is_the_in_flight_timeout_while_a_resize_is_outstanding() {
        let mut f = Fixture::new(2, 8);
        f.frame(0, central(800.0));
        let wake = f.frame(1, central(800.0));
        assert_eq!(wake, Some(f.at(1) + IN_FLIGHT_TIMEOUT));
    }

    #[test]
    fn a_window_with_one_tab_has_nothing_to_do() {
        let mut f = Fixture::new(1, 8);
        assert_eq!(f.frame(0, central(800.0)), None);
        assert!(f.drain().iter().all(|(i, _)| *i == 0));
        assert_eq!(f.sizing.scheduler.waiting_len(), 0);
    }

    #[test]
    fn a_window_with_no_hidden_pane_and_no_work_skips_hidden_sizing() {
        let mut f = Fixture::new(1, 8);
        for ms in 0..4 {
            assert_eq!(f.frame(ms, central(800.0)), None);
        }

        assert!(
            !f.sizing.has_laid_out(),
            "the layout step did not run, so nothing was recorded"
        );
        assert_eq!(
            f.sizing.recency.rank(f.tabs.active_tab().id),
            None,
            "the recency step did not run"
        );
        assert!(f.sizing.scheduler.is_idle());
    }

    #[test]
    fn closing_the_last_hidden_tab_drops_what_the_layout_step_recorded() {
        let mut f = Fixture::new(2, 8);
        f.run_to_idle(0, central(800.0));
        assert!(f.sizing.has_laid_out());

        f.tabs.close_tab(1).unwrap();
        assert_eq!(f.frame(100, central(800.0)), None);

        assert!(
            !f.sizing.has_laid_out(),
            "the closed tab's targets are not kept for a tab opened later"
        );
        assert_eq!(f.sizing.cell_pass_px, None);
    }

    #[test]
    fn work_in_flight_when_the_last_hidden_tab_closes_is_released() {
        let mut f = Fixture::new(3, 1);
        f.pump(0, central(800.0));
        f.pump(1, central(800.0));
        assert_eq!(f.sizing.in_flight_len(), 1);
        assert!(f.is_pending(2), "one more pane waits for the slot");

        // Both hidden tabs close, the one in flight and the one waiting.
        f.tabs.close_tab(2).unwrap();
        f.tabs.close_tab(1).unwrap();
        assert_eq!(f.tabs.tab_count(), 1);
        f.drain();
        f.frame(2, central(800.0));

        assert_eq!(
            f.sizing.in_flight_len(),
            0,
            "the closed pane's slot is free"
        );
        assert!(f.sizing.scheduler.is_idle(), "nothing is left tracked");

        f.frame(3, central(800.0));
        assert!(f.sizing.scheduler.is_idle());
        assert_eq!(f.drain(), no_resizes());
    }

    #[test]
    fn a_tab_opened_after_hidden_sizing_was_skipped_is_sized() {
        let mut f = Fixture::new(1, 8);
        for ms in 0..4 {
            f.frame(ms, central(800.0));
        }
        assert!(!f.sizing.has_laid_out());

        let opened = f.open_tab();
        let (resized, _) = f.run_to_idle(10, central(800.0));

        assert_eq!(resized, vec![(opened, (80, 30))]);
        assert!(f.sizing.has_laid_out());
        assert_eq!(f.last_sent(opened), (80, 30));
    }

    #[test]
    fn a_tab_opened_after_the_last_hidden_tab_closed_is_sized() {
        let mut f = Fixture::new(2, 8);
        f.run_to_idle(0, central(800.0));
        f.tabs.close_tab(1).unwrap();
        for ms in 100..104 {
            f.frame(ms, central(800.0));
        }

        let opened = f.open_tab();
        let (resized, _) = f.run_to_idle(110, central(800.0));

        assert_eq!(resized, vec![(opened, (80, 30))]);
    }

    #[test]
    fn an_idle_window_requests_no_wake() {
        let mut f = Fixture::new(2, 8);
        let (_, ms) = f.run_to_idle(0, central(800.0));
        assert_eq!(f.frame(ms + 1, central(800.0)), None);
    }

    // ── a tab is measured at its own font zoom ────────────────────────

    #[test]
    fn a_split_hidden_tab_whose_font_size_cannot_be_measured_is_not_targeted_at_all() {
        let mut f = Fixture::new(2, 8);
        let (sibling, _) = f.split_tab(1);
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, 4.0);

        let (all, _) = f.run_to_idle(0, central(800.0));

        assert_eq!(all, no_resizes(), "no pane of the tab is sized");
        assert!(!f.is_pending(1));
        assert!(!f.sizing.scheduler.is_pending(sibling));
        assert_eq!(f.last_sent(1), (0, 0));
    }

    #[test]
    fn a_hidden_split_tab_is_sized_at_its_zoom_whichever_pane_is_active() {
        let rect = central(800.0);
        for active in [0, 1] {
            let mut f = Fixture::new(2, 8);
            let (sibling, sibling_index) = f.split_tab(1);
            let panes = [f.pane_ids[1], sibling];
            let tab = tab_mut(&mut f, 1);
            tab.active_pane = panes[active];
            tab.font_zoom.adjust(FONTS.base, ZOOM_POINTS);

            f.frame(0, rect);
            f.frame(1, rect);

            let expected: Vec<(PaneId, PaneGrid)> = tab_pane_grids(
                f.tabs.iter().nth(1).unwrap(),
                rect,
                &PaneGridMetrics {
                    logical_char_w: 14.0,
                    logical_char_h: 26.0,
                    ..METRICS
                },
            );
            assert_eq!(expected.len(), 2);
            let sent = drain_with_cells(&f);
            for (id, grid) in expected {
                let index = if id == sibling { sibling_index } else { 1 };
                let of_pane: Vec<_> = sent
                    .iter()
                    .filter(|(i, _)| *i == index)
                    .map(|(_, resize)| *resize)
                    .collect();
                assert_eq!(
                    of_pane,
                    vec![(grid.cols, grid.rows, ZOOMED_CELL_PX.0, ZOOMED_CELL_PX.1)],
                    "active pane {active}, pane {id}"
                );
            }
        }
    }

    // ── a hidden tab with its own font zoom is sized at its own cells ──

    /// Every resize each pane received since the last drain, with the cell
    /// size it carried, for the pane at `index`.
    fn resizes_of(f: &Fixture, index: usize) -> Vec<(usize, usize, usize, usize)> {
        drain_with_cells(f)
            .into_iter()
            .filter(|(i, _)| *i == index)
            .map(|(_, resize)| resize)
            .collect()
    }

    /// The grid `rect` holds at the zoomed tab's cells.
    fn zoomed_grid(rect: Rect) -> PaneGrid {
        pane_grid(
            rect,
            &PaneGridMetrics {
                logical_char_w: 14.0,
                logical_char_h: 26.0,
                gutter_inset_logical: 0.0,
                pane_title_bar: PaneTitleBar::Never,
            },
        )
    }

    #[test]
    fn a_zoomed_hidden_tab_is_sized_at_its_own_cells() {
        let rect = central(800.0);
        let mut f = Fixture::new(3, 8);
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, ZOOM_POINTS);

        f.run_to_idle(0, rect);

        let zoomed = zoomed_grid(rect);
        assert_ne!(
            (zoomed.cols, zoomed.rows),
            (80, 30),
            "the zoomed grid differs from the shown size's"
        );
        assert_eq!(f.last_sent(1), (zoomed.cols, zoomed.rows));
        assert_eq!(f.pane(1).view_state.last_sent_cell_px, ZOOMED_CELL_PX);
        assert_eq!(f.last_sent(2), (80, 30), "an unzoomed tab keeps its grid");
        assert_eq!(f.pane(2).view_state.last_sent_cell_px, CELL_PX);
    }

    #[test]
    fn a_zoomed_hidden_tab_is_sent_its_grid_and_cell_size_together() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, ZOOM_POINTS);

        f.frame(0, rect);
        f.frame(1, rect);

        let zoomed = zoomed_grid(rect);
        assert_eq!(
            resizes_of(&f, 1),
            vec![(zoomed.cols, zoomed.rows, ZOOMED_CELL_PX.0, ZOOMED_CELL_PX.1)]
        );
    }

    #[test]
    fn a_zoomed_hidden_tab_shown_for_the_first_time_is_not_resized() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, ZOOM_POINTS);
        let (_, ms) = f.run_to_idle(0, rect);
        drop(drain_with_cells(&f));

        // The tab is shown: the frame measures it at its own size, as the
        // font manager now does after switching to it.
        f.tabs.switch_to(1).unwrap();
        let shown = HiddenGeometry {
            central_rect: rect,
            metrics: PaneGridMetrics {
                logical_char_w: 14.0,
                logical_char_h: 26.0,
                gutter_inset_logical: 0.0,
                pane_title_bar: PaneTitleBar::Never,
            },
            fonts: FontSizes {
                base: FONTS.base,
                active: ZOOMED_FONT,
            },
        };
        let cells = CellSizes::new(ZOOMED_CELL_PX, 1.0, &measure_zoomed_cells);
        let outcome = f.size_with(ms + 1, shown, cells, 0);

        assert_eq!(
            outcome.grid,
            ActiveGridChange::Unchanged,
            "the live pass finds the grid it was already sent"
        );
        assert_eq!(
            drain_with_cells(&f),
            Vec::new(),
            "no resize for the shown tab, and none for the tab it replaced"
        );
    }

    #[test]
    fn an_unzoomed_hidden_tab_is_sized_at_its_own_cells_while_a_zoomed_tab_is_shown() {
        // The shown tab is the zoomed one: an unzoomed hidden tab is the one
        // measured at another size.
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        tab_mut(&mut f, 0).font_zoom.adjust(FONTS.base, ZOOM_POINTS);
        let zoomed_shown = HiddenGeometry {
            central_rect: rect,
            metrics: PaneGridMetrics {
                logical_char_w: 14.0,
                logical_char_h: 26.0,
                gutter_inset_logical: 0.0,
                pane_title_bar: PaneTitleBar::Never,
            },
            fonts: FontSizes {
                base: FONTS.base,
                active: ZOOMED_FONT,
            },
        };
        // The base size is the one the test measurement answers for here.
        let measure_base = |size: f32| same_font_size(size, FONTS.base).then_some(CELL_PX);
        let cells = CellSizes::new(ZOOMED_CELL_PX, 1.0, &measure_base);

        f.size_with(0, zoomed_shown, cells, 0);
        f.size_with(1, zoomed_shown, cells, 0);

        // CELL_PX at scale 1 is 7 x 13 logical, not METRICS' 10 x 20.
        let expected = pane_grid(
            rect,
            &PaneGridMetrics {
                logical_char_w: 7.0,
                logical_char_h: 13.0,
                gutter_inset_logical: 0.0,
                pane_title_bar: PaneTitleBar::Never,
            },
        );
        assert_eq!(
            resizes_of(&f, 1),
            vec![(expected.cols, expected.rows, CELL_PX.0, CELL_PX.1)],
            "the hidden tab is sized at the base size's cells"
        );
    }

    #[test]
    fn a_zoomed_hidden_tabs_cell_pixels_and_gutter_follow_the_scale_and_the_geometry() {
        // 28 points measures 14 x 26 physical pixels; at scale 2 that is
        // 7 x 13 logical, with the gutter taken off the width first.
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, ZOOM_POINTS);
        let metrics = PaneGridMetrics {
            gutter_inset_logical: 30.0,
            ..METRICS
        };
        let geometry = geometry_of(rect, metrics);
        let cells = CellSizes::new(CELL_PX, 2.0, &measure_zoomed_cells);

        f.size_with(0, geometry, cells, 0);
        f.size_with(1, geometry, cells, 0);

        let expected = pane_grid(
            rect,
            &PaneGridMetrics {
                logical_char_w: 7.0,
                logical_char_h: 13.0,
                gutter_inset_logical: 30.0,
                pane_title_bar: PaneTitleBar::Never,
            },
        );
        assert_eq!(
            resizes_of(&f, 1),
            vec![(expected.cols, expected.rows, 14, 26)]
        );
    }

    #[test]
    fn a_zoomed_hidden_tabs_changed_cell_size_is_sent_with_an_unchanged_grid() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, ZOOM_POINTS);
        let (_, ms) = f.run_to_idle(0, rect);
        drop(drain_with_cells(&f));

        // The same grid at one more physical pixel of width and height per
        // cell, at a scale that leaves the logical size alone.
        let wider = |size: f32| same_font_size(size, ZOOMED_FONT).then_some((28, 52));
        let now = f.at(ms + 1);
        f.sizing.frame(
            &mut f.tabs,
            now,
            geometry_of(rect, METRICS),
            CellSizes::new(CELL_PX, 2.0, &wider),
            0,
        );

        let zoomed = zoomed_grid(rect);
        assert_eq!(
            resizes_of(&f, 1),
            vec![(zoomed.cols, zoomed.rows, 28, 52)],
            "the cell size alone changed, and the pane is told"
        );
        assert_eq!(f.pane(1).view_state.last_sent_cell_px, (28, 52));
    }

    #[test]
    fn a_zoomed_hidden_tab_sends_nothing_once_sized() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, ZOOM_POINTS);
        let (_, ms) = f.run_to_idle(0, rect);
        drop(drain_with_cells(&f));

        for step in 1..=5 {
            f.frame(ms + step, rect);
        }

        assert_eq!(drain_with_cells(&f), Vec::new());
    }

    #[test]
    fn the_steady_check_holds_with_a_zoomed_hidden_tab() {
        let rect = central(800.0);
        let mut f = settled_split_tabs(rect);
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, ZOOM_POINTS);
        f.run_to_idle(100, rect);
        assert!(steady_check(&f, geometry_of(rect, METRICS), CELL_PX));
    }

    #[test]
    fn the_steady_check_fails_when_a_zoomed_hidden_tabs_cell_size_changes() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, ZOOM_POINTS);
        f.run_to_idle(0, rect);
        let geometry = geometry_of(rect, METRICS);

        let same = CellSizes::new(CELL_PX, 1.0, &measure_zoomed_cells);
        assert!(
            f.sizing
                .nothing_to_retarget(&f.tabs, f.tabs.active_tab().id, geometry, same)
        );

        // The same logical cell, so the same grids, from twice the pixels at
        // twice the scale: only the cell size the resize carries differs.
        let denser = |size: f32| same_font_size(size, ZOOMED_FONT).then_some((28, 52));
        let changed = CellSizes::new(CELL_PX, 2.0, &denser);
        assert!(
            !f.sizing
                .nothing_to_retarget(&f.tabs, f.tabs.active_tab().id, geometry, changed),
            "a hidden tab's own cell size is part of the steady-state key"
        );
    }

    #[test]
    fn a_zoomed_hidden_tab_with_unusable_cells_is_not_targeted() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, ZOOM_POINTS);
        let zero = |_: f32| Some((0, 0));
        let geometry = geometry_of(rect, METRICS);
        let cells = CellSizes::new(CELL_PX, 1.0, &zero);

        f.size_with(0, geometry, cells, 0);
        f.size_with(1, geometry, cells, 0);

        assert_eq!(resizes_of(&f, 1), Vec::new());
        assert!(!f.is_pending(1));
    }

    // ── the batch is shared across windows ────────────────────────────

    #[test]
    fn two_windows_never_exceed_one_shared_batch() {
        let rect = central(800.0);
        let mut a = Fixture::new(6, 3);
        let mut b = Fixture::new(6, 3);
        let mut peak = 0;

        for ms in 0..60 {
            a.frame_with_others(ms, rect, b.sizing.in_flight_len());
            let from_a = a.drain();
            b.frame_with_others(ms, rect, a.sizing.in_flight_len());
            let from_b = b.drain();

            let together = a.sizing.in_flight_len() + b.sizing.in_flight_len();
            assert!(together <= 3, "{together} in flight across both windows");
            peak = peak.max(together);
            a.finish(&from_a);
            b.finish(&from_b);
        }

        assert_eq!(peak, 3, "the shared budget is used in full");
        for index in 1..6 {
            assert_eq!(a.last_sent(index), (80, 30), "window a, tab {index}");
            assert_eq!(b.last_sent(index), (80, 30), "window b, tab {index}");
        }
    }

    #[test]
    fn a_window_sends_only_what_other_windows_leave_free() {
        let rect = central(800.0);
        let mut f = Fixture::new(4, 2);
        f.frame_with_others(0, rect, 0);

        f.frame_with_others(1, rect, 2);
        assert_eq!(
            hidden_only(f.drain()),
            no_resizes(),
            "other windows hold the whole batch"
        );

        f.frame_with_others(2, rect, 1);
        assert_eq!(
            hidden_only(f.drain()).len(),
            1,
            "one slot is left for this window"
        );

        f.frame_with_others(3, rect, 1);
        assert_eq!(
            hidden_only(f.drain()),
            no_resizes(),
            "its own in-flight pane now uses that slot"
        );
        assert_eq!(f.sizing.in_flight_len(), 1);
    }

    #[test]
    fn a_zero_batch_limit_still_sends_one_pane_at_a_time() {
        let rect = central(800.0);
        let mut f = Fixture::new(4, 0);
        f.frame(0, rect);
        f.frame(1, rect);
        assert_eq!(hidden_only(f.drain()).len(), 1);
        assert_eq!(f.sizing.in_flight_len(), 1);
    }

    // ── startup sizing waits for a stable layout ──────────────────────

    #[test]
    fn the_first_frame_sends_nothing_and_asks_to_be_woken_at_once() {
        let mut f = Fixture::new(3, 8);
        let wake = f.frame(0, central(800.0));

        assert_eq!(hidden_only(f.drain()), no_resizes());
        assert_eq!(wake, Some(f.at(0)), "the confirming frame is requested");
        assert!(f.sizing.has_laid_out());
    }

    #[test]
    fn a_first_frame_layout_that_changes_on_frame_two_is_sized_at_the_final_grid() {
        let mut f = Fixture::new(3, 8);

        // Frame 1 lays out before a window geometry applies; frame 2 differs.
        assert_eq!(hidden_only(f.pump(0, central(800.0))), no_resizes());
        assert_eq!(hidden_only(f.pump(10, central(1000.0))), no_resizes());

        // Frame 3 agrees with frame 2.
        let found = hidden_only(f.pump(20, central(1000.0)));
        assert_eq!(
            found,
            vec![(1, (100, 30)), (2, (100, 30))],
            "only the confirmed grid is sent, never the frame-1 one"
        );
        f.finish(&found);
        let (rest, _) = f.run_to_idle(21, central(1000.0));
        assert!(
            rest.is_empty(),
            "each hidden pane is sent exactly one resize"
        );
    }

    #[test]
    fn a_layout_that_never_stabilises_is_sized_by_the_settle_path() {
        let mut f = Fixture::new(4, 8);

        // A different width every 10 ms for 400 ms: no two frames agree.
        for step in 0..40_u16 {
            let at = u64::from(step) * 10;
            let found = hidden_only(f.pump(at, central(f32::from(800 + 10 * step))));
            assert!(found.is_empty(), "nothing is sent while the layout moves");
        }

        let last = central(f32::from(800_u16 + 10 * 39));
        let settled = 39 * 10 + u64::try_from(SETTLE_DELAY.as_millis()).unwrap();
        let (all, _) = f.run_to_idle(settled, last);
        assert_eq!(
            all,
            vec![(1, (119, 30)), (2, (119, 30)), (3, (119, 30))],
            "every hidden pane is sized once, after the settle, at the final grid"
        );
    }

    #[test]
    fn a_layout_still_changing_when_the_settle_delay_ends_is_sized_through_the_settle_path() {
        let mut f = Fixture::new(2, 8);
        f.frame(0, central(800.0));
        // Still inside the delay: a changed layout is not sized yet.
        f.frame(149, central(900.0));
        assert_eq!(hidden_only(f.drain()), no_resizes());

        // At the delay the layout is retargeted through the settle path, so
        // nothing is sent until a further settle delay has passed.
        let wake = f.frame(150, central(1000.0));
        assert_eq!(hidden_only(f.drain()), no_resizes());
        assert_eq!(wake, Some(f.at(150) + SETTLE_DELAY));
        let found = hidden_only(f.pump(150 + 150, central(1000.0)));
        assert_eq!(found, vec![(1, (100, 30))]);
    }

    // ── a reset last-sent grid is sent again ──────────────────────────

    #[test]
    fn a_reset_last_sent_size_with_an_unchanged_target_is_sent_once_more() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        let (_, ms) = f.run_to_idle(0, rect);
        assert_eq!(f.last_sent(1), (80, 30));

        f.pane_mut(1).view_state.last_sent_size = (0, 0);
        let found = hidden_only(f.pump(ms + 1, rect));
        assert_eq!(found, vec![(1, (80, 30))], "the reset pane is re-sent");
        f.finish(&found);

        let (again, _) = f.run_to_idle(ms + 2, rect);
        assert!(again.is_empty(), "and only once");
        assert_eq!(f.last_sent(1), (80, 30));
    }

    // ── a changed cell pixel size is sent to a hidden pane ────────────

    /// A different cell pixel size from [`CELL_PX`], as after a font or display
    /// scale change.
    const OTHER_CELL_PX: (usize, usize) = (9, 17);

    /// One frame at `ms` with the hidden-pane pass given `cell_px` (the active
    /// loop is not run: it is the active tab's own business).
    fn frame_at_cell(f: &mut Fixture, ms: u64, rect: Rect, cell_px: (usize, usize)) {
        let now = f.at(ms);
        f.sizing.frame(
            &mut f.tabs,
            now,
            geometry_of(rect, METRICS),
            CellSizes::new(cell_px, 1.0, &measure_zoomed_cells),
            0,
        );
    }

    /// Every resize each pane received, with the cell size it carried, in tab
    /// order.
    fn drain_with_cells(f: &Fixture) -> Vec<(usize, (usize, usize, usize, usize))> {
        let mut resized = Vec::new();
        for (index, rx) in f.receivers.iter().enumerate() {
            for event in rx.try_iter() {
                if let InputEvent::Resize(cols, rows, w, h) = event {
                    resized.push((index, (cols, rows, w, h)));
                }
            }
        }
        resized
    }

    #[test]
    fn a_cell_size_only_change_is_sent_to_a_hidden_pane() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        let (_, ms) = f.run_to_idle(0, rect);
        assert_eq!(f.pane(1).view_state.last_sent_cell_px, CELL_PX);
        drop(drain_with_cells(&f));

        frame_at_cell(&mut f, ms + 1, rect, OTHER_CELL_PX);

        assert_eq!(
            drain_with_cells(&f),
            vec![(1, (80, 30, OTHER_CELL_PX.0, OTHER_CELL_PX.1))],
            "the hidden pane is re-sent its grid at the new cell size, and the \
             active pane is left to the active loop"
        );
        assert_eq!(f.pane(1).view_state.last_sent_cell_px, OTHER_CELL_PX);
        assert_eq!(f.last_sent(1), (80, 30));
    }

    #[test]
    fn an_unchanged_grid_and_cell_size_send_nothing_to_a_hidden_pane() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        let (_, ms) = f.run_to_idle(0, rect);
        drop(drain_with_cells(&f));

        for step in 1..=5 {
            frame_at_cell(&mut f, ms + step, rect, CELL_PX);
        }

        assert_eq!(drain_with_cells(&f), Vec::new());
    }

    #[test]
    fn a_cell_size_change_is_sent_once_not_every_frame() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        let (_, ms) = f.run_to_idle(0, rect);
        drop(drain_with_cells(&f));

        for step in 1..=5 {
            frame_at_cell(&mut f, ms + step, rect, OTHER_CELL_PX);
        }

        assert_eq!(drain_with_cells(&f).len(), 1);
    }

    #[test]
    fn a_grid_and_cell_size_change_together_is_one_resize_from_the_scheduler() {
        let mut f = Fixture::new(2, 8);
        let (_, mut ms) = f.run_to_idle(0, central(800.0));
        drop(drain_with_cells(&f));

        // A wider window and a new cell size in the same frames: the grid
        // moves, so the scheduler (after its settle) sends the pane once, at
        // the new cell size; the cell-only pass leaves it alone.
        let wider = central(900.0);
        let mut found = Vec::new();
        for _ in 0..64 {
            ms += 1;
            frame_at_cell(&mut f, ms, wider, OTHER_CELL_PX);
            let resized = drain_with_cells(&f);
            for &(index, (cols, rows, ..)) in &resized {
                let mut snapshot = TerminalSnapshot::empty();
                snapshot.term_width = cols;
                snapshot.term_height = rows;
                f.pane(index).arc_swap.store(Arc::new(snapshot));
            }
            found.extend(resized);
            ms += 10;
        }

        assert_eq!(found, vec![(1, (90, 30, OTHER_CELL_PX.0, OTHER_CELL_PX.1))]);
    }

    #[test]
    fn a_hidden_pane_spawned_at_the_target_grid_and_cell_is_sent_nothing() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        // What `Pane::from_channels` seeds from the spawn: the grid and the
        // cell size the pane was spawned at.
        f.pane_mut(1).view_state.record_sent_size((80, 30), CELL_PX);

        let (all, ms) = f.run_to_idle(0, rect);
        frame_at_cell(&mut f, ms + 1, rect, CELL_PX);

        assert!(all.is_empty(), "no hidden resize on the first frames");
        assert_eq!(drain_with_cells(&f), Vec::new());
    }

    // ── the cell-size pass only runs when its inputs changed ──────────

    #[test]
    fn an_unchanged_frame_does_not_revisit_the_hidden_panes_cell_sizes() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        let (_, ms) = f.run_to_idle(0, rect);
        frame_at_cell(&mut f, ms + 1, rect, OTHER_CELL_PX);
        drop(drain_with_cells(&f));

        // A stale cell size the pass would fix, planted without changing the
        // cell size or any target: the frame has nothing new to look at, so
        // the pass leaves the pane alone.
        f.pane_mut(1).view_state.last_sent_cell_px = CELL_PX;
        frame_at_cell(&mut f, ms + 2, rect, OTHER_CELL_PX);

        assert_eq!(drain_with_cells(&f), Vec::new());
    }

    #[test]
    fn the_first_frame_sends_a_changed_cell_size_before_the_layout_is_trusted() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        // Spawned at the grid it will be targeted at, on an older cell size.
        f.pane_mut(1).view_state.record_sent_size((80, 30), CELL_PX);

        // The very first frame, which only waits for a second frame to agree
        // with it, still brings the pane's cell size up to date.
        frame_at_cell(&mut f, 0, rect, OTHER_CELL_PX);

        assert_eq!(
            drain_with_cells(&f),
            vec![(1, (80, 30, OTHER_CELL_PX.0, OTHER_CELL_PX.1))]
        );
    }

    #[test]
    fn a_pane_that_becomes_a_target_with_a_stale_cell_size_is_sent_it() {
        let rect = central(800.0);
        let mut f = Fixture::new(3, 8);
        // Tab 1 is zoomed away from the shown font size, so it is not
        // targeted. Its pane was last sent its grid at the old cell size.
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, 4.0);
        f.pane_mut(1).view_state.record_sent_size((80, 30), CELL_PX);
        let (_, ms) = f.run_to_idle(0, rect);
        frame_at_cell(&mut f, ms + 1, rect, OTHER_CELL_PX);
        drop(drain_with_cells(&f));
        assert_eq!(f.pane(1).view_state.last_sent_cell_px, CELL_PX);

        // Unzoomed, with the cell size the same as the frame before: the pane
        // becomes a target and has never been sent this cell size.
        tab_mut(&mut f, 1).font_zoom.reset();
        frame_at_cell(&mut f, ms + 2, rect, OTHER_CELL_PX);

        assert_eq!(
            drain_with_cells(&f),
            vec![(1, (80, 30, OTHER_CELL_PX.0, OTHER_CELL_PX.1))]
        );
    }

    #[test]
    fn a_pane_added_after_a_cell_size_change_is_not_sent_a_redundant_resize() {
        let rect = central(800.0);
        let mut f = Fixture::new(2, 8);
        let (_, ms) = f.run_to_idle(0, rect);
        frame_at_cell(&mut f, ms + 1, rect, OTHER_CELL_PX);
        drop(drain_with_cells(&f));

        // A pane split into the hidden tab now, spawned at the current grid
        // and cell size, as `Pane::from_channels` seeds it.
        let (new_id, _) = f.split_tab(1);
        let grid = tab_pane_grids(f.tabs.iter().nth(1).unwrap(), rect, &METRICS)
            .into_iter()
            .find(|(id, _)| *id == new_id)
            .map(|(_, grid)| (grid.cols, grid.rows))
            .unwrap();
        f.pane_by_id_mut(new_id)
            .view_state
            .record_sent_size(grid, OTHER_CELL_PX);
        frame_at_cell(&mut f, ms + 2, rect, OTHER_CELL_PX);

        let to_new_pane: Vec<_> = drain_with_cells(&f)
            .into_iter()
            .filter(|(index, _)| *index == f.receivers.len() - 1)
            .collect();
        assert_eq!(to_new_pane, Vec::new());
    }

    // ── cell metrics that cannot measure a grid ───────────────────────

    fn frame_with_metrics(f: &mut Fixture, ms: u64, metrics: &PaneGridMetrics) -> Option<Instant> {
        let now = f.at(ms);
        f.sizing.frame(
            &mut f.tabs,
            now,
            geometry_of(central(800.0), *metrics),
            CellSizes::new(CELL_PX, 1.0, &measure_zoomed_cells),
            0,
        )
    }

    #[test]
    fn unusable_cell_metrics_target_nothing() {
        for size in [f32::NAN, f32::INFINITY, 0.0, -10.0] {
            for bad in [
                PaneGridMetrics {
                    logical_char_w: size,
                    ..METRICS
                },
                PaneGridMetrics {
                    logical_char_h: size,
                    ..METRICS
                },
            ] {
                let mut f = Fixture::new(3, 8);
                let wake = frame_with_metrics(&mut f, 0, &bad);

                assert_eq!(wake, None, "{size}: nothing to wake for");
                assert!(!f.sizing.has_laid_out(), "{size}: no layout was recorded");
                assert_eq!(hidden_only(f.drain()), no_resizes());
                assert_eq!(f.sizing.scheduler.waiting_len(), 0);
            }
        }
    }

    #[test]
    fn unusable_cell_metrics_still_poll_the_scheduler() {
        let rect = central(800.0);
        let mut f = Fixture::new(3, 1);
        f.pump(0, rect);
        let first = f.pump(1, rect);
        assert_eq!(hidden_only(first.clone()), vec![(1, (80, 30))]);
        f.finish(&first);

        let bad = PaneGridMetrics {
            logical_char_w: f32::NAN,
            ..METRICS
        };
        frame_with_metrics(&mut f, 2, &bad);

        assert_eq!(
            hidden_only(f.drain()),
            vec![(2, (80, 30))],
            "the finished pane's slot went to the next waiting pane"
        );
        assert_eq!(f.sizing.in_flight_len(), 1);
    }

    // ── one pass sizes the shown tab, then the hidden ones ────────────

    /// Two tabs, each split side by side; tab 0 is shown. The receivers of
    /// the panes are, in order: tab 0, tab 1, tab 0's sibling, tab 1's
    /// sibling.
    fn two_split_tabs() -> Fixture {
        let mut f = Fixture::new(2, 8);
        f.split_tab(0);
        f.split_tab(1);
        f
    }

    /// The resize every pane of tab `tab_index` would be sent for a window
    /// laid out in `rect`, computed from the layout functions alone, in
    /// receiver order.
    fn expected_grids(f: &Fixture, tab_index: usize, rect: Rect) -> Vec<Resized> {
        let tab = f.tabs.iter().nth(tab_index).unwrap();
        let mut grids: Vec<Resized> = tab_pane_grids(tab, rect, &METRICS)
            .into_iter()
            .map(|(id, grid)| {
                let index = f.pane_ids.iter().position(|p| *p == id).unwrap();
                (index, (grid.cols, grid.rows))
            })
            .collect();
        grids.sort_unstable();
        grids
    }

    #[test]
    fn a_pass_resizes_every_shown_pane_and_then_sizes_the_hidden_tab_to_the_same_grids() {
        let mut f = two_split_tabs();
        let rect = central(1000.0);
        let shown = expected_grids(&f, 0, rect);
        let hidden = expected_grids(&f, 1, rect);
        assert_eq!(shown, vec![(0, (49, 30)), (2, (49, 30))]);
        assert_eq!(hidden, vec![(1, (49, 30)), (3, (49, 30))]);

        f.size(0, rect, CELL_PX, 0);
        assert_eq!(
            f.drain(),
            shown,
            "the first pass resizes both shown panes, and no hidden pane yet"
        );

        f.size(1, rect, CELL_PX, 0);
        assert_eq!(
            f.drain(),
            hidden,
            "the confirming pass sizes the hidden tab and no shown pane again"
        );
    }

    #[test]
    fn hidden_tabs_are_sized_from_the_central_rect_not_the_shown_tabs_pane_rects() {
        let mut f = Fixture::new(2, 8);
        // The shown tab is split, so each of its panes is half the central
        // rect; the hidden tab is a single pane and fills the whole rect.
        f.split_tab(0);
        let rect = central(1000.0);

        f.size(0, rect, CELL_PX, 0);
        f.size(1, rect, CELL_PX, 0);

        assert_eq!(
            f.drain(),
            vec![(0, (49, 30)), (1, (100, 30)), (2, (49, 30))],
            "the hidden pane's grid is the whole central rect's, not half of it"
        );
        assert_eq!(f.last_sent(1), (100, 30));
        assert_eq!(
            expected_grids(&f, 1, rect),
            vec![(1, (100, 30))],
            "which is what showing the tab would measure"
        );
    }

    #[test]
    fn a_tab_shown_after_a_pass_needs_no_resize_in_any_of_its_panes() {
        let mut f = two_split_tabs();
        let rect = central(1000.0);
        f.size(0, rect, CELL_PX, 0);
        f.size(1, rect, CELL_PX, 0);
        f.drain();

        f.tabs.switch_to(1).unwrap();
        let outcome = f.size(2, rect, CELL_PX, 0);

        assert_eq!(f.drain(), no_resizes(), "both of its panes were pre-sized");
        assert_eq!(
            outcome.grid,
            ActiveGridChange::Unchanged,
            "so showing it is not a grid change"
        );
    }

    #[test]
    fn the_layout_is_trusted_on_the_first_pass_that_repeats_the_one_before() {
        /// The resizes found in tab 1's two panes (receivers 1 and 3).
        fn hidden_tab(resized: Vec<Resized>) -> Vec<Resized> {
            resized
                .into_iter()
                .filter(|(index, _)| matches!(index, 1 | 3))
                .collect()
        }

        let mut f = two_split_tabs();

        let first = f.size(0, central(800.0), CELL_PX, 0);
        assert_eq!(
            first.wake,
            Some(f.at(0)),
            "the confirming pass is requested"
        );
        assert_eq!(hidden_tab(f.drain()), no_resizes());

        // The second pass lays out differently, as a window manager's resize
        // landing after the first frame would: it is not trusted either.
        f.size(10, central(1000.0), CELL_PX, 0);
        assert_eq!(hidden_tab(f.drain()), no_resizes());

        // The third repeats the second, so the hidden tab is sized now, to
        // the grids of the layout that was confirmed.
        f.size(20, central(1000.0), CELL_PX, 0);
        assert_eq!(
            hidden_tab(f.drain()),
            expected_grids(&f, 1, central(1000.0)),
            "never the grids of the unconfirmed first layout"
        );
    }

    #[test]
    fn the_grid_outcome_reports_a_changed_grid_but_not_a_changed_cell_size() {
        let mut f = Fixture::new(1, 8);
        let rect = central(800.0);

        assert_eq!(
            f.size(0, rect, CELL_PX, 0).grid,
            ActiveGridChange::Changed,
            "the first pane size is a grid change"
        );
        assert_eq!(
            f.size(1, rect, CELL_PX, 0).grid,
            ActiveGridChange::Unchanged,
            "nothing moved"
        );
        assert_eq!(
            f.size(2, rect, OTHER_CELL_PX, 0).grid,
            ActiveGridChange::Unchanged,
            "a new cell size on the same grid is sent but is not a grid change"
        );
        assert_eq!(
            drain_with_cells(&f).last(),
            Some(&(0, (80, 30, OTHER_CELL_PX.0, OTHER_CELL_PX.1))),
            "the cell size reached the pane"
        );
        assert_eq!(
            f.size(3, central(1000.0), OTHER_CELL_PX, 0).grid,
            ActiveGridChange::Changed,
            "a wider window is a grid change"
        );
    }

    // ── pane title bars ───────────────────────────────────────────────

    /// [`METRICS`] with title bars asked for.
    const BARS: PaneGridMetrics = PaneGridMetrics {
        pane_title_bar: PaneTitleBar::Split,
        ..METRICS
    };

    /// One sizing pass at `ms` with `metrics` at the shown font size.
    fn size_at(f: &mut Fixture, ms: u64, rect: Rect, metrics: PaneGridMetrics) -> SizingOutcome {
        let cells = CellSizes::new(CELL_PX, 1.0, &measure_zoomed_cells);
        f.size_with(ms, geometry_of(rect, metrics), cells, 0)
    }

    /// Each split pane is 499.5 wide (49 columns of 10) and 600 high: 30 rows
    /// of 20, one of which is the bar.
    #[test]
    fn a_split_tab_sized_while_hidden_with_bars_needs_no_resize_when_shown() {
        let mut f = two_split_tabs();
        let rect = central(1000.0);

        size_at(&mut f, 0, rect, BARS);
        assert_eq!(f.drain(), vec![(0, (49, 29)), (2, (49, 29))], "shown");
        size_at(&mut f, 1, rect, BARS);
        assert_eq!(f.drain(), vec![(1, (49, 29)), (3, (49, 29))], "hidden");

        f.tabs.switch_to(1).unwrap();
        let outcome = size_at(&mut f, 2, rect, BARS);

        assert_eq!(f.drain(), no_resizes(), "showing the tab sends nothing");
        assert_eq!(outcome.grid, ActiveGridChange::Unchanged);
    }

    #[test]
    fn changing_the_title_bar_setting_resizes_shown_panes_and_retargets_hidden_ones() {
        let mut f = two_split_tabs();
        let rect = central(1000.0);
        size_at(&mut f, 0, rect, METRICS);
        size_at(&mut f, 1, rect, METRICS);
        let sized = f.drain();
        assert_eq!(
            sized,
            vec![(0, (49, 30)), (1, (49, 30)), (2, (49, 30)), (3, (49, 30))]
        );
        f.finish(&sized);

        let outcome = size_at(&mut f, 1000, rect, BARS);
        assert_eq!(outcome.grid, ActiveGridChange::Changed);
        assert_eq!(f.drain(), vec![(0, (49, 29)), (2, (49, 29))]);
        assert_eq!(
            outcome.wake,
            Some(f.at(1000) + SETTLE_DELAY),
            "the hidden panes' new targets wait for the change to settle"
        );

        size_at(&mut f, 1150, rect, BARS);
        assert_eq!(f.drain(), vec![(1, (49, 29)), (3, (49, 29))]);
    }

    /// The hidden tab's cells are 14 x 26 and the shown tab's 10 x 20. Each of
    /// its panes is 499.5 x 596: 35 columns, and (596 - 26) / 26 = 21 rows. A
    /// bar of the shown tab's height would leave (596 - 20) / 26 = 22.
    #[test]
    fn a_zoomed_hidden_tabs_title_bar_is_its_own_cell_high() {
        let rect = Rect::from_min_max(point(0.0, 0.0), point(1000.0, 596.0));
        let mut f = Fixture::new(2, 8);
        f.split_tab(1);
        tab_mut(&mut f, 1).font_zoom.adjust(FONTS.base, ZOOM_POINTS);

        size_at(&mut f, 0, rect, BARS);
        size_at(&mut f, 1, rect, BARS);

        let (cell_w, cell_h) = ZOOMED_CELL_PX;
        let hidden: Vec<_> = drain_with_cells(&f)
            .into_iter()
            .filter(|(index, _)| *index != 0)
            .collect();
        assert_eq!(
            hidden,
            vec![(1, (35, 21, cell_w, cell_h)), (2, (35, 21, cell_w, cell_h))]
        );
    }

    // ── a closed channel is logged quietly ────────────────────────────

    /// Collects what a `tracing` subscriber writes.
    #[derive(Clone, Default)]
    struct LogBuffer(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for LogBuffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Everything logged while `run` executes, at any level.
    fn logged(run: impl FnOnce()) -> String {
        let buffer = LogBuffer::default();
        let writer = buffer.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::TRACE)
            .finish();
        tracing::subscriber::with_default(subscriber, run);
        let bytes = buffer.0.lock().unwrap().clone();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[test]
    fn a_disconnected_pane_is_logged_at_debug_not_error() {
        let mut f = Fixture::new(2, 1);
        drop(std::mem::replace(
            &mut f.receivers[1],
            crossbeam_channel::unbounded().1,
        ));

        let log = logged(|| {
            f.frame(0, central(800.0));
            f.frame(1, central(800.0));
        });

        assert!(log.contains("DEBUG"), "logged at debug: {log:?}");
        assert!(log.contains("channel is closed"), "says why: {log:?}");
        assert!(!log.contains("ERROR"), "not an error: {log:?}");
    }
    // ── the steady-state check ────────────────────────────────────────

    /// Three tabs, each split side by side, sized to idle in `rect`: the state
    /// every steady frame starts from. Tab 0 is shown.
    fn settled_split_tabs(rect: Rect) -> Fixture {
        let mut f = Fixture::new(3, 8);
        for tab in 0..3 {
            f.split_tab(tab);
        }
        f.run_to_idle(0, rect);
        f
    }

    /// What the slow path does with a frame of `geometry` and `cell_px`:
    /// whether it keeps the targets it has and re-sends no cell size, decided
    /// by the real [`HiddenSizing::decide`] over the collected targets.
    fn slow_path_keeps(f: &Fixture, geometry: HiddenGeometry, cell_px: (usize, usize)) -> bool {
        let cells = CellSizes::new(cell_px, 1.0, &measure_zoomed_cells);
        let targets = hidden_targets(&f.tabs, f.tabs.active_tab().id, geometry, cells);
        f.sizing.decide(f.at(0), geometry, &targets) == LayoutDecision::Keep
            && f.sizing.cell_pass_px == Some(cell_px)
    }

    /// The steady-state check's answer for `geometry` and `cell_px`, which must
    /// be the slow path's.
    fn steady_check(f: &Fixture, geometry: HiddenGeometry, cell_px: (usize, usize)) -> bool {
        let cells = CellSizes::new(cell_px, 1.0, &measure_zoomed_cells);
        let fast = f
            .sizing
            .nothing_to_retarget(&f.tabs, f.tabs.active_tab().id, geometry, cells);
        assert_eq!(
            fast,
            slow_path_keeps(f, geometry, cell_px),
            "the steady-state check disagrees with the slow path"
        );
        fast
    }

    #[test]
    fn the_steady_check_holds_for_an_unchanged_frame() {
        let rect = central(800.0);
        let f = settled_split_tabs(rect);
        assert!(steady_check(&f, geometry_of(rect, METRICS), CELL_PX));
    }

    #[test]
    fn the_steady_check_fails_before_any_targets_were_handed_over() {
        let rect = central(800.0);
        let mut f = Fixture::new(3, 8);
        assert!(!steady_check(&f, geometry_of(rect, METRICS), CELL_PX));
        // One frame is not enough: the layout is not yet trusted.
        f.frame(0, rect);
        assert!(!steady_check(&f, geometry_of(rect, METRICS), CELL_PX));
    }

    #[test]
    fn the_steady_check_fails_when_any_geometry_input_or_the_cell_size_changes() {
        let rect = central(800.0);
        let f = settled_split_tabs(rect);
        let same = geometry_of(rect, METRICS);
        let cases = [
            (
                "central rect",
                HiddenGeometry {
                    central_rect: central(1000.0),
                    ..same
                },
                CELL_PX,
            ),
            (
                "cell width",
                HiddenGeometry {
                    metrics: PaneGridMetrics {
                        logical_char_w: 9.0,
                        ..METRICS
                    },
                    ..same
                },
                CELL_PX,
            ),
            (
                "cell height",
                HiddenGeometry {
                    metrics: PaneGridMetrics {
                        logical_char_h: 21.0,
                        ..METRICS
                    },
                    ..same
                },
                CELL_PX,
            ),
            (
                "gutter inset",
                HiddenGeometry {
                    metrics: PaneGridMetrics {
                        gutter_inset_logical: 4.0,
                        ..METRICS
                    },
                    ..same
                },
                CELL_PX,
            ),
            (
                "base font size",
                HiddenGeometry {
                    fonts: FontSizes {
                        base: 15.0,
                        ..FONTS
                    },
                    ..same
                },
                CELL_PX,
            ),
            (
                "active font size",
                HiddenGeometry {
                    fonts: FontSizes {
                        active: 15.0,
                        ..FONTS
                    },
                    ..same
                },
                CELL_PX,
            ),
            ("cell pixel size", same, (CELL_PX.0 + 1, CELL_PX.1)),
        ];
        for (what, geometry, cell_px) in cases {
            assert!(
                !steady_check(&f, geometry, cell_px),
                "a changed {what} must leave the steady state"
            );
        }
    }

    /// Whether the steady-state check holds after `change`, which runs on a
    /// settled window of three split tabs (tab 0 shown) before the check.
    fn steady_after(change: impl FnOnce(&mut Fixture)) -> bool {
        let rect = central(800.0);
        let mut f = settled_split_tabs(rect);
        change(&mut f);
        steady_check(&f, geometry_of(rect, METRICS), CELL_PX)
    }

    /// The tab at `index`, mutably.
    fn tab_mut(f: &mut Fixture, index: usize) -> &mut crate::gui::tabs::Tab {
        f.tabs.iter_mut().nth(index).unwrap()
    }

    #[test]
    fn the_steady_check_fails_when_the_tabs_or_panes_change() {
        // Pane ids by index: 0..=2 are tab 0..=2's first panes, 3..=5 their
        // siblings.
        type Change = fn(&mut Fixture);
        let cases: [(&str, Change); 7] = [
            ("a hidden tab closed", |f| {
                f.tabs.close_tab(2).unwrap();
            }),
            ("a tab opened", |f| {
                let id = PaneIdGenerator::new(5000).next_id();
                let (tab, _rx) = crate::gui::test_support::tab_with_input_rx(TabId::offset(50), id);
                f.tabs.add_tab(tab);
            }),
            ("hidden tabs reordered", |f| {
                f.tabs.move_tab(1, 2).unwrap();
            }),
            ("a hidden pane split", |f| {
                f.split_tab(1);
            }),
            ("a hidden pane closed", |f| {
                let id = f.pane_ids[4];
                tab_mut(f, 1).pane_tree.close(id).unwrap();
            }),
            ("another tab shown", |f| {
                f.tabs.switch_to(1).unwrap();
            }),
            ("the last tab shown", |f| {
                f.tabs.switch_to(2).unwrap();
            }),
        ];
        for (what, change) in cases {
            assert!(!steady_after(change), "{what} must leave the steady state");
        }
    }

    #[test]
    fn the_steady_check_fails_when_a_hidden_tabs_layout_or_font_changes() {
        type Change = fn(&mut Fixture);
        let cases: [(&str, Change); 4] = [
            ("a hidden tab's split ratio", |f| {
                let id = f.pane_ids[1];
                tab_mut(f, 1)
                    .pane_tree
                    .resize_split(id, SplitDirection::Horizontal, 0.1)
                    .unwrap();
            }),
            ("a hidden tab zoomed on a pane", |f| {
                let id = f.pane_ids[1];
                tab_mut(f, 1).zoomed_pane = Some(id);
            }),
            ("a hidden tab's font zoom", |f| {
                tab_mut(f, 1).font_zoom.adjust(FONTS.base, 4.0);
            }),
            ("a hidden pane's last-sent grid", |f| {
                f.pane_mut(4).view_state.last_sent_size = (0, 0);
            }),
        ];
        for (what, change) in cases {
            assert!(!steady_after(change), "{what} must leave the steady state");
        }
    }

    #[test]
    fn the_steady_check_holds_when_only_the_shown_tab_changes() {
        // The shown tab is not a target: its own layout and zoom are the
        // active pane loop's business.
        assert!(steady_after(|f| {
            let id = f.pane_ids[0];
            tab_mut(f, 0)
                .pane_tree
                .resize_split(id, SplitDirection::Horizontal, 0.1)
                .unwrap();
        }));
        assert!(steady_after(|f| {
            let id = f.pane_ids[0];
            tab_mut(f, 0).zoomed_pane = Some(id);
        }));
    }

    #[test]
    fn a_split_ratio_change_in_a_hidden_tab_is_sized_after_steady_frames() {
        let rect = central(800.0);
        let mut f = settled_split_tabs(rect);
        let ms = 100;
        // Steady frames take the early-out path and send nothing.
        for n in 0..3 {
            assert_eq!(hidden_only(f.pump(ms + n, rect)), no_resizes());
        }

        let before = expected_grids(&f, 1, rect);
        let id = f.pane_ids[1];
        tab_mut(&mut f, 1)
            .pane_tree
            .resize_split(id, SplitDirection::Horizontal, 0.1)
            .unwrap();
        let expected = expected_grids(&f, 1, rect);
        assert_ne!(expected, before, "the ratio change moved the grids");

        let (mut sent, _) = f.run_to_idle(ms + 10, rect);
        sent.sort_unstable();
        assert_eq!(sent, expected, "the hidden tab's panes were re-sized");
    }
}
