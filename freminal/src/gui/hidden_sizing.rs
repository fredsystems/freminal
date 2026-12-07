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
//!   once (the first laid-out frame sizes every hidden pane immediately; any
//!   later change settles first);
//! - which panes can be targeted at all.
//!
//! Panes whose font is zoomed away from the active tab's are not targeted: the
//! font manager measures one size at a time, so their cell size is unknown
//! here. They keep resizing on first show.
//!
//! Nothing here is drawn, so nothing here triggers damage. A hidden pane's
//! resize completes when its PTY thread publishes a snapshot, which already
//! wakes the window.

use std::time::Instant;

use freminal_common::geometry::Rect;
use freminal_terminal_emulator::io::InputEvent;
use tracing::error;

use super::hidden_resize::{
    HiddenPaneTarget, HiddenResizeScheduler, RetargetUrgency, TabRecency, batch_limit,
};
use super::pane_grid::{PaneGrid, PaneGridMetrics, tab_pane_grids};
use super::panes::PaneId;
use super::tabs::{TabId, TabManager};

/// The font sizes a frame's cell metrics were measured at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FontSizes {
    /// The configured base font size, to which each pane's zoom is applied.
    pub(super) base: f32,
    /// The active pane's effective size: the one the frame's cell metrics
    /// belong to.
    pub(super) active: f32,
}

/// Everything a frame's grid arithmetic depends on besides which panes exist.
///
/// A change here means the window or its cells changed size, so every hidden
/// pane's grid is moving. The values are compared exactly: they are the same
/// numbers from one frame to the next unless something really changed.
#[derive(Debug, Clone, Copy, PartialEq)]
struct HiddenGeometry {
    /// The rectangle the tab's panes are laid out in.
    central_rect: Rect,
    /// The cell and gutter sizes the grids are measured in.
    metrics: PaneGridMetrics,
    /// The font sizes those metrics belong to.
    fonts: FontSizes,
}

/// What [`HiddenSizing`] knows about the hidden panes' targets so far.
#[derive(Debug, Clone, PartialEq)]
enum HiddenLayoutState {
    /// No frame has computed targets yet; the next one sizes every hidden pane
    /// at once.
    NeverLaidOut,
    /// What the last retarget was given.
    Targeted {
        /// The geometry the targets were computed from.
        geometry: HiddenGeometry,
        /// The targets themselves.
        key: Vec<(TabId, PaneId, PaneGrid)>,
    },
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
}

impl HiddenSizing {
    /// Hidden-pane sizing for a window, batching as many panes at once as
    /// this machine allows.
    pub(super) fn new() -> Self {
        Self {
            scheduler: HiddenResizeScheduler::new(batch_limit()),
            recency: TabRecency::default(),
            laid_out: HiddenLayoutState::NeverLaidOut,
        }
    }

    /// Run one frame of hidden-pane sizing.
    ///
    /// Call once per frame after the active tab's panes have been laid out
    /// and sent their live resizes. `central_rect` and `metrics` are the ones
    /// that frame used, `cell_px` is the cell size in physical pixels (sent
    /// with each resize), and `fonts` says which font size those metrics
    /// belong to.
    ///
    /// Returns the instant the window must wake by itself, if any.
    pub(super) fn frame(
        &mut self,
        tabs: &mut TabManager,
        now: Instant,
        central_rect: Rect,
        metrics: &PaneGridMetrics,
        cell_px: (usize, usize),
        fonts: FontSizes,
    ) -> Option<Instant> {
        let active_tab = tabs.active_tab().id;
        self.recency.shown(active_tab);
        self.scheduler.promote(active_tab);

        let geometry = HiddenGeometry {
            central_rect,
            metrics: *metrics,
            fonts,
        };
        let targets = hidden_targets(tabs, active_tab, central_rect, metrics, fonts);
        self.retarget_if_changed(tabs, now, geometry, targets);

        let step = {
            let tabs: &TabManager = tabs;
            self.scheduler
                .poll(now, |pane| observed_grid(tabs, pane), &self.recency)
        };

        for (pane_id, grid) in step.dispatch {
            if let Err(e) = send_resize(tabs, pane_id, grid, cell_px) {
                error!("Failed to send hidden-pane resize event for {pane_id}: {e}");
                // A pane that cannot be sent to would only hold its slot until
                // the in-flight timeout.
                self.scheduler.forget(pane_id);
            }
        }
        step.next_wake
    }

    /// Hand `targets` to the scheduler when they differ from the last set.
    ///
    /// The first call is applied immediately (startup sizing: the chrome
    /// heights are unknown before the first frame, so hidden tabs are sized on
    /// the first laid-out frame, before any switch is possible). A change of
    /// `geometry` waits for the size to settle. A change of the targets alone
    /// (a tab switched, opened or closed) replaces the waiting set but keeps
    /// the scheduler's current eligibility, so panes already waiting are not
    /// delayed by it.
    fn retarget_if_changed(
        &mut self,
        tabs: &TabManager,
        now: Instant,
        geometry: HiddenGeometry,
        targets: Vec<HiddenPaneTarget>,
    ) {
        let key: Vec<(TabId, PaneId, PaneGrid)> =
            targets.iter().map(|t| (t.tab, t.pane, t.target)).collect();

        let urgency = match &self.laid_out {
            HiddenLayoutState::NeverLaidOut => RetargetUrgency::Immediate,
            HiddenLayoutState::Targeted {
                geometry: previous, ..
            } if *previous != geometry => RetargetUrgency::Settle,
            HiddenLayoutState::Targeted { key: previous, .. } if *previous != key => {
                RetargetUrgency::KeepEligibility
            }
            HiddenLayoutState::Targeted { .. } => return,
        };

        self.scheduler.retarget(now, targets, urgency);
        self.laid_out = HiddenLayoutState::Targeted { geometry, key };
        self.recency
            .retain(|tab| tabs.iter().any(|live| live.id == tab));
    }
}

/// Whether two effective font sizes are the same size.
fn same_font_size(a: f32, b: f32) -> bool {
    (a - b).abs() < f32::EPSILON
}

/// The target of every targetable pane in every tab but `active_tab`.
fn hidden_targets(
    tabs: &TabManager,
    active_tab: TabId,
    central_rect: Rect,
    metrics: &PaneGridMetrics,
    fonts: FontSizes,
) -> Vec<HiddenPaneTarget> {
    let mut targets = Vec::new();
    for tab in tabs.iter().filter(|tab| tab.id != active_tab) {
        for (pane_id, target) in tab_pane_grids(tab, central_rect, metrics) {
            let Some(pane) = tab.pane_tree.find(pane_id) else {
                continue;
            };
            let effective = pane.view_state.effective_font_size(fonts.base);
            if !same_font_size(effective, fonts.active) {
                continue;
            }
            let (cols, rows) = pane.view_state.last_sent_size;
            targets.push(HiddenPaneTarget {
                tab: tab.id,
                pane: pane_id,
                target,
                last_sent: ((cols, rows) != (0, 0)).then_some(PaneGrid { cols, rows }),
            });
        }
    }
    targets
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
    pane.view_state.last_sent_size = (grid.cols, grid.rows);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use crossbeam_channel::Receiver;
    use freminal_common::geometry::point;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;

    use super::*;
    use crate::gui::hidden_resize::{IN_FLIGHT_TIMEOUT, SETTLE_DELAY};
    use crate::gui::panes::{Pane, PaneIdGenerator};
    use crate::gui::test_support::window_of;

    /// 10 × 20 logical pixels per cell, so a 800 × 600 rect is 80 × 30.
    const METRICS: PaneGridMetrics = PaneGridMetrics {
        logical_char_w: 10.0,
        logical_char_h: 20.0,
        gutter_inset_logical: 0.0,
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
                sizing: HiddenSizing {
                    scheduler: HiddenResizeScheduler::new(batch),
                    recency: TabRecency::default(),
                    laid_out: HiddenLayoutState::NeverLaidOut,
                },
                base: Instant::now(),
            }
        }

        fn at(&self, ms: u64) -> Instant {
            self.base + Duration::from_millis(ms)
        }

        fn pane(&self, index: usize) -> &Pane {
            self.tabs
                .iter()
                .nth(index)
                .and_then(|tab| tab.pane_tree.find(self.pane_ids[index]))
                .unwrap()
        }

        fn pane_mut(&mut self, index: usize) -> &mut Pane {
            let id = self.pane_ids[index];
            self.tabs
                .iter_mut()
                .nth(index)
                .and_then(|tab| tab.pane_tree.find_mut(id))
                .unwrap()
        }

        /// What the active pane loop does each frame: resize the active
        /// tab's panes whose grid differs from the last one sent.
        fn active_loop(&mut self, central_rect: Rect) {
            let grids = tab_pane_grids(self.tabs.active_tab(), central_rect, &METRICS);
            for (id, grid) in grids {
                let pane = self.tabs.active_tab_mut().pane_tree.find_mut(id).unwrap();
                if (grid.cols, grid.rows) != pane.view_state.last_sent_size {
                    pane.input_tx
                        .send(InputEvent::Resize(
                            grid.cols, grid.rows, CELL_PX.0, CELL_PX.1,
                        ))
                        .unwrap();
                    pane.view_state.last_sent_size = (grid.cols, grid.rows);
                }
            }
        }

        /// One frame at `ms` after the base instant: the active loop, then
        /// hidden-pane sizing.
        fn frame(&mut self, ms: u64, central_rect: Rect) -> Option<Instant> {
            self.active_loop(central_rect);
            let now = self.at(ms);
            self.sizing
                .frame(&mut self.tabs, now, central_rect, &METRICS, CELL_PX, FONTS)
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
                        assert_eq!((w, h), CELL_PX, "cell size is sent with every resize");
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
    }

    #[test]
    fn first_frame_sizes_every_hidden_pane_in_batches() {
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

        let found = f.pump(0, rect);
        assert_eq!(
            found.iter().filter(|(i, _)| *i != 0).collect::<Vec<_>>(),
            vec![&(1, (80, 30))],
            "one pane in flight, the other waiting"
        );
        assert!(f.is_pending(2), "tab 2 is still queued");

        f.tabs.switch_to(2).unwrap();
        f.frame(1, rect);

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

        let first = f.pump(0, rect);
        f.finish(&first);
        assert!(f.is_pending(2) && f.is_pending(3) && f.is_pending(4));

        // The slot has freed and a tab is switched to on the same frame: the
        // next pane goes at once, with no settle wait.
        f.tabs.switch_to(4).unwrap();
        let found: Vec<Resized> = f
            .pump(1, rect)
            .into_iter()
            .filter(|(i, _)| *i != 4)
            .collect();
        assert_eq!(found, vec![(2, (80, 30))]);
        f.finish(&found);

        let (remaining, ms) = f.run_to_idle(2, rect);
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
    fn a_zoomed_hidden_pane_is_not_targeted() {
        let mut f = Fixture::new(3, 8);
        f.pane_mut(1).view_state.zoom_delta = 4.0;

        let (all, _) = f.run_to_idle(0, central(800.0));

        assert_eq!(all, vec![(2, (80, 30))], "only the unzoomed pane is sized");
        assert!(!f.is_pending(1));
        assert_eq!(f.last_sent(1), (0, 0), "the zoomed pane is left alone");
    }

    #[test]
    fn a_closed_tab_leaves_the_queue() {
        let mut f = Fixture::new(3, 1);
        f.pump(0, central(800.0));
        assert!(f.is_pending(2));

        f.tabs.close_tab(2).unwrap();
        f.frame(1, central(800.0));

        assert!(!f.is_pending(2));
        assert_eq!(f.sizing.scheduler.waiting_len(), 0);
    }

    #[test]
    fn a_closed_pane_in_flight_is_forgotten() {
        let mut f = Fixture::new(3, 1);
        f.pump(0, central(800.0));
        assert_eq!(f.sizing.scheduler.in_flight_len(), 1);

        f.tabs.close_tab(1).unwrap();
        let closed = f.pane_ids.remove(1);
        f.drain();
        f.frame(1, central(800.0));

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
        let wake = f.frame(0, central(800.0));
        assert_eq!(wake, Some(f.at(0) + IN_FLIGHT_TIMEOUT));
    }

    #[test]
    fn a_window_with_one_tab_has_nothing_to_do() {
        let mut f = Fixture::new(1, 8);
        assert_eq!(f.frame(0, central(800.0)), None);
        assert!(f.drain().iter().all(|(i, _)| *i == 0));
        assert_eq!(f.sizing.scheduler.waiting_len(), 0);
    }

    #[test]
    fn an_idle_window_requests_no_wake() {
        let mut f = Fixture::new(2, 8);
        let (_, ms) = f.run_to_idle(0, central(800.0));
        assert_eq!(f.frame(ms + 1, central(800.0)), None);
    }
}
