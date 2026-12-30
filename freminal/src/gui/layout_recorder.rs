// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Keeping a recording's picture of each window's tabs and panes up to date.
//!
//! The layout changes in many places, some outside a normal frame, so no one of
//! them writes an event. Instead [`LayoutRecorder`] compares a window's live
//! layout with the last one it recorded and writes the whole window when they
//! differ. A reader replaces its tree for that window with the one in the event.
//!
//! The same builder, [`build_window_snapshot`], produces the tree in a
//! recording's header, so the two cannot describe a window differently.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use freminal_terminal_emulator::recording::{
    EventPayload, EventQueued, PaneNodeSnapshot, PaneTreeSnapshot, RecordingHandle, TabSnapshot,
    WindowSnapshot,
};

use super::panes::PaneId;
use super::tabs::TabManager;

/// A live window, borrowed for as long as it takes to compare or record it.
#[derive(Clone, Copy)]
pub(super) struct LiveWindow<'a> {
    /// The window's id within the recording.
    pub(super) window_id: u32,
    /// The window's tabs and their pane trees.
    pub(super) tabs: &'a TabManager,
    /// The window's size in pixels when it was last known.
    pub(super) size: Option<[u32; 2]>,
    /// The window's position when it was last known.
    pub(super) position: Option<[i32; 2]>,
}

/// A tab or pane id as a recording stores it. An id too large for the format
/// becomes `u32::MAX`.
pub(super) fn recording_id(raw: u64) -> u32 {
    u32::try_from(raw).unwrap_or(u32::MAX)
}

/// Describe one window as a recording stores it.
///
/// `cwd_fn` is asked for the working directory of every pane.
pub(super) fn build_window_snapshot<C>(window: LiveWindow<'_>, cwd_fn: C) -> WindowSnapshot
where
    C: Fn(PaneId) -> Option<String>,
{
    let LiveWindow {
        window_id,
        tabs: live_tabs,
        size,
        position,
    } = window;

    let active_tab_idx = live_tabs.active_index();
    let mut tabs = Vec::with_capacity(live_tabs.tab_count());
    let mut active_tab: u32 = 0;

    for (idx, tab) in live_tabs.iter().enumerate() {
        let tab_id = recording_id(tab.id.raw());
        if idx == active_tab_idx {
            active_tab = tab_id;
        }

        // A tree is never empty outside its own methods. If one is, a single
        // empty leaf keeps the recording well-formed.
        let pane_tree = tab
            .pane_tree
            .to_recording_snapshot(&cwd_fn, |_| None)
            .unwrap_or_else(|| {
                tracing::warn!("recording: tab {tab_id} has empty pane tree");
                PaneTreeSnapshot {
                    node: PaneNodeSnapshot::Leaf {
                        pane_id: 0,
                        cols: 0,
                        rows: 0,
                        cwd: None,
                        shell: None,
                        title: String::new(),
                    },
                }
            });

        tabs.push(TabSnapshot {
            tab_id,
            window_id,
            pane_tree,
            active_pane: recording_id(tab.active_pane.raw()),
            zoomed_pane: tab.zoomed_pane.map(|id| recording_id(id.raw())),
        });
    }

    WindowSnapshot {
        window_id,
        position: position.map(<(i32, i32)>::from),
        size: size.map_or((0, 0), <(u32, u32)>::from),
        tabs,
        active_tab,
    }
}

/// Whether `live` still has the layout `recorded` describes.
///
/// Compared: the order and ids of the tabs, the active tab, each tab's active
/// and zoomed pane, and each tab's split tree (shape, direction, ratio and pane
/// ids). Not compared, so a change to one alone records nothing: titles, pane
/// sizes, directories, shells, and the window's size and position.
///
/// Nothing is allocated here: it runs far more often than the layout changes.
fn layout_matches(recorded: &WindowSnapshot, live: &TabManager) -> bool {
    let WindowSnapshot {
        window_id: _,
        position: _,
        size: _,
        tabs,
        active_tab,
    } = recorded;

    tabs.len() == live.tab_count()
        && *active_tab == recording_id(live.active_tab().id.raw())
        && live.iter().zip(tabs).all(|(tab, recorded_tab)| {
            let TabSnapshot {
                tab_id,
                window_id: _,
                pane_tree,
                active_pane,
                zoomed_pane,
            } = recorded_tab;

            *tab_id == recording_id(tab.id.raw())
                && *active_pane == recording_id(tab.active_pane.raw())
                && *zoomed_pane == tab.zoomed_pane.map(|id| recording_id(id.raw()))
                && tab.pane_tree.matches_recording_snapshot(pane_tree)
        })
}

/// Every pane id of `window`, tab by tab, each tree first child first.
fn pane_ids(window: &WindowSnapshot) -> Vec<u32> {
    fn walk(node: &PaneNodeSnapshot, out: &mut Vec<u32>) {
        match node {
            PaneNodeSnapshot::Leaf { pane_id, .. } => out.push(*pane_id),
            PaneNodeSnapshot::Split { first, second, .. } => {
                walk(first, out);
                walk(second, out);
            }
        }
    }

    let mut out = Vec::new();
    for tab in &window.tabs {
        walk(&tab.pane_tree.node, &mut out);
    }
    out
}

/// The last layout recorded for each window, keyed by recording window id.
///
/// Holds layouts only. It must never store a [`RecordingHandle`] or a clone of
/// one: stopping a recording waits until every handle is gone.
#[derive(Debug, Default)]
pub(super) struct LayoutRecorder {
    /// The last layout that reached the writer's queue, per window.
    windows: HashMap<u32, WindowSnapshot>,
}

impl LayoutRecorder {
    /// Record `window`'s layout if it differs from the one held for it, or if
    /// none is held, then a [`EventPayload::PaneClose`] for every pane that is
    /// no longer in any of its tabs.
    ///
    /// A layout the queue had no room for is not held, so the next call writes
    /// it, and the `PaneClose` events with it.
    pub(super) fn record_window(&mut self, recording: &RecordingHandle, window: LiveWindow<'_>) {
        self.record_window_with(window, |payload| recording.try_emit(payload));
    }

    /// [`Self::record_window`] for the last time a window can be seen: each
    /// event waits for room in a full queue until `deadline`, since no later
    /// call will write what is dropped here.
    pub(super) fn record_window_by(
        &mut self,
        recording: &RecordingHandle,
        window: LiveWindow<'_>,
        deadline: Instant,
    ) {
        self.record_window_with(window, |payload| recording.emit_by(payload, deadline));
    }

    /// Drop what is held for a window that has closed. Its `WindowClose` event
    /// covers its panes.
    pub(super) fn forget_window(&mut self, window_id: u32) {
        self.windows.remove(&window_id);
    }

    /// Whether a layout is held for `window_id`.
    #[cfg(test)]
    pub(super) fn holds(&self, window_id: u32) -> bool {
        self.windows.contains_key(&window_id)
    }

    /// [`Self::record_window`] over any queue.
    fn record_window_with(
        &mut self,
        window: LiveWindow<'_>,
        mut emit: impl FnMut(EventPayload) -> EventQueued,
    ) {
        if self
            .windows
            .get(&window.window_id)
            .is_some_and(|recorded| layout_matches(recorded, window.tabs))
        {
            return;
        }

        // No directories: reading one costs a `/proc` read per pane.
        let current = build_window_snapshot(window, |_| None);
        let queued = emit(EventPayload::WindowLayout {
            window: current.clone(),
        });
        match queued {
            EventQueued::Dropped => return,
            EventQueued::Queued => {}
        }

        let remaining: HashSet<u32> = pane_ids(&current).into_iter().collect();
        let Some(previous) = self.windows.insert(window.window_id, current) else {
            return;
        };
        for pane_id in pane_ids(&previous) {
            if !remaining.contains(&pane_id) {
                // A drop here is counted in the file's footer, and the layout
                // already queued no longer names the pane.
                let _ = emit(EventPayload::PaneClose { pane_id });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use freminal_terminal_emulator::recording::{
        RecordingMetadata, RecordingSplitDirection, TopologySnapshot, parse_recording,
        start_failing_recording, start_recording,
    };
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;

    use super::*;
    use crate::gui::panes::{MoveDirection, Pane, PaneIdGenerator, SplitDirection};
    use crate::gui::tabs::{Tab, TabId};
    use crate::gui::test_support::{pane_with_input_rx, publish_program_status};
    use crate::recording_exit::recording_test_lock;

    const WINDOW: u32 = 7;

    fn pane_id(n: u64) -> PaneId {
        PaneIdGenerator::new(n).next_id()
    }

    fn pane(n: u64) -> Pane {
        pane_with_input_rx(pane_id(n), TerminalSnapshot::empty()).0
    }

    /// One tab (id 0) holding pane 1.
    fn one_pane() -> TabManager {
        TabManager::new(Tab::new(TabId::first(), pane(1)))
    }

    /// Split `target` in the tab at `tab`, adding pane `new`.
    fn split(tabs: &mut TabManager, tab: usize, target: u64, direction: SplitDirection, new: u64) {
        tabs.tabs[tab]
            .pane_tree
            .split_with_id(pane_id(target), direction, pane(new))
            .unwrap();
    }

    /// Tab 0 split side by side into panes 1 and 2; tab 1 holding pane 3.
    /// Tab 0 is active.
    fn two_tabs() -> TabManager {
        let mut tabs = one_pane();
        split(&mut tabs, 0, 1, SplitDirection::Horizontal, 2);
        tabs.add_tab(Tab::new(TabId::offset(1), pane(3)));
        tabs.switch_to(0).unwrap();
        tabs
    }

    fn live(window_id: u32, tabs: &TabManager) -> LiveWindow<'_> {
        LiveWindow {
            window_id,
            tabs,
            size: Some([800, 600]),
            position: Some([10, 20]),
        }
    }

    fn metadata() -> RecordingMetadata {
        RecordingMetadata {
            freminal_version: "test".to_string(),
            created_at: 0,
            term: "xterm-256color".to_string(),
            initial_topology: TopologySnapshot { windows: vec![] },
            scrollback_limit: 10_000,
        }
    }

    /// Run `body` against a real recording and return the events in the file.
    fn recorded(body: impl FnOnce(&RecordingHandle)) -> Vec<EventPayload> {
        let _lock = recording_test_lock();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("layout.frec");
        let (handle, mut join) = start_recording(&path, metadata(), 64).unwrap();
        body(&handle);
        drop(handle);
        join.join();
        parse_recording(&path)
            .unwrap()
            .events
            .into_iter()
            .map(|event| event.payload)
            .collect()
    }

    /// A handle whose writer has exited, so it queues nothing.
    fn dead_recording() -> RecordingHandle {
        let (handle, mut join) = start_failing_recording(metadata(), 16).unwrap();
        join.join();
        handle
    }

    fn leaf_sized(id: u32, cols: u32, rows: u32) -> PaneNodeSnapshot {
        PaneNodeSnapshot::Leaf {
            pane_id: id,
            cols,
            rows,
            cwd: None,
            shell: None,
            title: format!("pane-Pane({id})"),
        }
    }

    fn leaf(id: u32) -> PaneNodeSnapshot {
        leaf_sized(id, 0, 0)
    }

    fn side_by_side(
        ratio: f32,
        first: PaneNodeSnapshot,
        second: PaneNodeSnapshot,
    ) -> PaneNodeSnapshot {
        PaneNodeSnapshot::Split {
            direction: RecordingSplitDirection::Horizontal,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    fn stacked(first: PaneNodeSnapshot, second: PaneNodeSnapshot) -> PaneNodeSnapshot {
        PaneNodeSnapshot::Split {
            direction: RecordingSplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    fn tab(id: u32, node: PaneNodeSnapshot, active: u32, zoomed: Option<u32>) -> TabSnapshot {
        TabSnapshot {
            tab_id: id,
            window_id: WINDOW,
            pane_tree: PaneTreeSnapshot { node },
            active_pane: active,
            zoomed_pane: zoomed,
        }
    }

    fn window(tabs: Vec<TabSnapshot>, active_tab: u32) -> WindowSnapshot {
        WindowSnapshot {
            window_id: WINDOW,
            position: Some((10, 20)),
            size: (800, 600),
            tabs,
            active_tab,
        }
    }

    fn layout(window: WindowSnapshot) -> EventPayload {
        EventPayload::WindowLayout { window }
    }

    fn closed(pane_id: u32) -> EventPayload {
        EventPayload::PaneClose { pane_id }
    }

    /// The tab holding panes 1 and 2 side by side, as [`two_tabs`] builds it.
    fn first_tab() -> TabSnapshot {
        tab(0, side_by_side(0.5, leaf(1), leaf(2)), 1, None)
    }

    fn second_tab() -> TabSnapshot {
        tab(1, leaf(3), 3, None)
    }

    /// Record `tabs`, apply `change`, record again, and return what the second
    /// call wrote. A third call is made to show nothing more follows.
    fn events_for(mut tabs: TabManager, change: impl FnOnce(&mut TabManager)) -> Vec<EventPayload> {
        let mut events = recorded(|handle| {
            let mut recorder = LayoutRecorder::default();
            recorder.record_window(handle, live(WINDOW, &tabs));
            change(&mut tabs);
            recorder.record_window(handle, live(WINDOW, &tabs));
            recorder.record_window(handle, live(WINDOW, &tabs));
        });
        events.split_off(1)
    }

    #[test]
    fn the_first_call_for_a_window_records_its_layout() {
        let mut tabs = two_tabs();
        tabs.tabs[0].active_pane = pane_id(2);
        tabs.tabs[0].zoomed_pane = Some(pane_id(2));

        let events = recorded(|handle| {
            LayoutRecorder::default().record_window(handle, live(WINDOW, &tabs));
        });

        assert_eq!(
            events,
            vec![layout(window(
                vec![
                    tab(0, side_by_side(0.5, leaf(1), leaf(2)), 2, Some(2)),
                    second_tab(),
                ],
                0,
            ))]
        );
    }

    #[test]
    fn an_unchanged_layout_is_recorded_once() {
        assert_eq!(events_for(two_tabs(), |_| {}), vec![]);
    }

    #[test]
    fn a_split_is_recorded() {
        let events = events_for(two_tabs(), |tabs| {
            split(tabs, 0, 2, SplitDirection::Vertical, 4);
        });

        let tree = side_by_side(0.5, leaf(1), stacked(leaf(2), leaf(4)));
        assert_eq!(
            events,
            vec![layout(window(vec![tab(0, tree, 1, None), second_tab()], 0))]
        );
    }

    #[test]
    fn a_moved_divider_is_recorded() {
        let events = events_for(two_tabs(), |tabs| {
            tabs.tabs[0]
                .pane_tree
                .resize_split(pane_id(1), SplitDirection::Horizontal, 0.25)
                .unwrap();
        });

        let tree = side_by_side(0.75, leaf(1), leaf(2));
        assert_eq!(
            events,
            vec![layout(window(vec![tab(0, tree, 1, None), second_tab()], 0))]
        );
    }

    #[test]
    fn a_focus_change_is_recorded() {
        let events = events_for(two_tabs(), |tabs| tabs.tabs[0].active_pane = pane_id(2));

        let tree = side_by_side(0.5, leaf(1), leaf(2));
        assert_eq!(
            events,
            vec![layout(window(vec![tab(0, tree, 2, None), second_tab()], 0))]
        );
    }

    #[test]
    fn zooming_a_pane_is_recorded() {
        let events = events_for(two_tabs(), |tabs| {
            tabs.tabs[0].zoomed_pane = Some(pane_id(1));
        });

        let tree = side_by_side(0.5, leaf(1), leaf(2));
        assert_eq!(
            events,
            vec![layout(window(
                vec![tab(0, tree, 1, Some(1)), second_tab()],
                0
            ))]
        );
    }

    #[test]
    fn unzooming_a_pane_is_recorded() {
        let mut tabs = two_tabs();
        tabs.tabs[0].zoomed_pane = Some(pane_id(1));

        let events = events_for(tabs, |tabs| tabs.tabs[0].zoomed_pane = None);

        assert_eq!(
            events,
            vec![layout(window(vec![first_tab(), second_tab()], 0))]
        );
    }

    #[test]
    fn a_tab_added_behind_the_active_one_is_recorded() {
        let events = events_for(two_tabs(), |tabs| {
            tabs.add_tab(Tab::new(TabId::offset(2), pane(4)));
            tabs.switch_to(0).unwrap();
        });

        assert_eq!(
            events,
            vec![layout(window(
                vec![first_tab(), second_tab(), tab(2, leaf(4), 4, None)],
                0,
            ))]
        );
    }

    #[test]
    fn closing_a_tab_that_is_not_active_is_recorded() {
        let events = events_for(two_tabs(), |tabs| {
            tabs.close_tab(1).unwrap();
        });

        assert_eq!(
            events,
            vec![layout(window(vec![first_tab()], 0)), closed(3)]
        );
    }

    #[test]
    fn switching_tabs_is_recorded() {
        let events = events_for(two_tabs(), |tabs| tabs.switch_to(1).unwrap());

        assert_eq!(
            events,
            vec![layout(window(vec![first_tab(), second_tab()], 1))]
        );
    }

    #[test]
    fn reordering_tabs_is_recorded() {
        let events = events_for(two_tabs(), |tabs| tabs.move_tab(1, 0).unwrap());

        assert_eq!(
            events,
            vec![layout(window(vec![second_tab(), first_tab()], 0))]
        );
    }

    #[test]
    fn a_pane_under_a_new_tab_id_is_recorded() {
        let events = events_for(two_tabs(), |tabs| {
            tabs.tabs[1] = Tab::new(TabId::offset(5), pane(3));
        });

        assert_eq!(
            events,
            vec![layout(window(
                vec![first_tab(), tab(5, leaf(3), 3, None)],
                0
            ))]
        );
    }

    #[test]
    fn swapping_two_panes_is_recorded() {
        let events = events_for(two_tabs(), |tabs| {
            tabs.tabs[0]
                .pane_tree
                .move_pane(pane_id(1), MoveDirection::Right)
                .unwrap();
        });

        let tree = side_by_side(0.5, leaf(2), leaf(1));
        assert_eq!(
            events,
            vec![layout(window(vec![tab(0, tree, 1, None), second_tab()], 0))]
        );
    }

    #[test]
    fn the_same_panes_split_the_other_way_are_recorded() {
        let events = events_for(two_tabs(), |tabs| {
            tabs.tabs[0] = Tab::new(TabId::first(), pane(1));
            split(tabs, 0, 1, SplitDirection::Vertical, 2);
        });

        let tree = stacked(leaf(1), leaf(2));
        assert_eq!(
            events,
            vec![layout(window(vec![tab(0, tree, 1, None), second_tab()], 0))]
        );
    }

    #[test]
    fn titles_pane_sizes_and_window_geometry_record_nothing() {
        let mut tabs = two_tabs();
        let events = recorded(|handle| {
            let mut recorder = LayoutRecorder::default();
            recorder.record_window(handle, live(WINDOW, &tabs));

            let changed = tabs.tabs[0].pane_tree.find_mut(pane_id(1)).unwrap();
            changed.title = "renamed".to_owned();
            changed.view_state.record_sent_size((90, 30), (8, 16));
            let mut published = TerminalSnapshot::empty();
            published.term_width = 100;
            published.height = 40;
            changed.arc_swap.store(std::sync::Arc::new(published));
            publish_program_status(changed, Vec::new());
            tabs.tabs[1].custom_name = Some("named".to_owned());

            recorder.record_window(
                handle,
                LiveWindow {
                    window_id: WINDOW,
                    tabs: &tabs,
                    size: Some([1024, 768]),
                    position: None,
                },
            );
        });

        assert_eq!(
            events,
            vec![layout(window(vec![first_tab(), second_tab()], 0))]
        );
    }

    #[test]
    fn closing_a_pane_records_the_layout_then_the_close() {
        let events = events_for(two_tabs(), |tabs| {
            tabs.tabs[0].pane_tree.close(pane_id(2)).unwrap();
        });

        assert_eq!(
            events,
            vec![
                layout(window(vec![tab(0, leaf(1), 1, None), second_tab()], 0)),
                closed(2),
            ]
        );
    }

    #[test]
    fn closing_a_tab_of_two_panes_records_both_closes_in_tree_order() {
        let events = events_for(two_tabs(), |tabs| {
            tabs.close_tab(0).unwrap();
        });

        assert_eq!(
            events,
            vec![layout(window(vec![second_tab()], 1)), closed(1), closed(2)]
        );
    }

    #[test]
    fn a_pane_moved_within_the_tree_is_not_closed() {
        let mut tabs = two_tabs();
        split(&mut tabs, 0, 2, SplitDirection::Vertical, 4);

        let events = events_for(tabs, |tabs| {
            tabs.tabs[0]
                .pane_tree
                .move_pane(pane_id(1), MoveDirection::Right)
                .unwrap();
        });

        assert!(
            matches!(events.as_slice(), [EventPayload::WindowLayout { .. }]),
            "{events:?}"
        );
    }

    #[test]
    fn a_pane_moved_to_another_tab_is_not_closed() {
        let events = events_for(two_tabs(), |tabs| {
            let moved = tabs.tabs[0].pane_tree.close(pane_id(2)).unwrap();
            tabs.tabs[1]
                .pane_tree
                .split_with_id(pane_id(3), SplitDirection::Horizontal, moved.closed_pane)
                .unwrap();
        });

        assert_eq!(
            events,
            vec![layout(window(
                vec![
                    tab(0, leaf(1), 1, None),
                    tab(1, side_by_side(0.5, leaf(3), leaf(2)), 3, None),
                ],
                0,
            ))]
        );
    }

    #[test]
    fn a_layout_that_could_not_be_queued_is_written_by_a_later_call() {
        let mut tabs = two_tabs();
        let dead = {
            let _lock = recording_test_lock();
            dead_recording()
        };

        let events = recorded(|handle| {
            let mut recorder = LayoutRecorder::default();
            recorder.record_window(handle, live(WINDOW, &tabs));
            tabs.tabs[0].pane_tree.close(pane_id(2)).unwrap();
            recorder.record_window(&dead, live(WINDOW, &tabs));
            recorder.record_window(handle, live(WINDOW, &tabs));
        });

        assert_eq!(
            events,
            vec![
                layout(window(vec![first_tab(), second_tab()], 0)),
                layout(window(vec![tab(0, leaf(1), 1, None), second_tab()], 0)),
                closed(2),
            ]
        );
    }

    #[test]
    fn no_pane_close_is_offered_until_the_layout_is_queued() {
        let mut tabs = two_tabs();
        let mut recorder = LayoutRecorder::default();
        let mut offered = Vec::new();
        let mut call = |tabs: &TabManager, answer: EventQueued| {
            offered.clear();
            recorder.record_window_with(live(WINDOW, tabs), |payload| {
                offered.push(payload);
                answer
            });
            offered.clone()
        };

        call(&tabs, EventQueued::Queued);
        tabs.tabs[0].pane_tree.close(pane_id(2)).unwrap();
        let after = window(vec![tab(0, leaf(1), 1, None), second_tab()], 0);

        assert_eq!(
            call(&tabs, EventQueued::Dropped),
            vec![layout(after.clone())]
        );
        assert_eq!(
            call(&tabs, EventQueued::Queued),
            vec![layout(after), closed(2)]
        );
        assert_eq!(call(&tabs, EventQueued::Queued), vec![]);
    }

    #[test]
    fn a_first_layout_that_could_not_be_queued_is_offered_again() {
        let tabs = one_pane();
        let mut recorder = LayoutRecorder::default();
        let mut offered = Vec::new();

        for answer in [EventQueued::Dropped, EventQueued::Queued] {
            recorder.record_window_with(live(WINDOW, &tabs), |payload| {
                offered.push(payload);
                answer
            });
        }

        let expected = layout(window(vec![tab(0, leaf(1), 1, None)], 0));
        assert_eq!(offered, vec![expected.clone(), expected]);
    }

    #[test]
    fn a_forgotten_window_is_recorded_again_without_pane_closes() {
        let mut tabs = two_tabs();
        let events = recorded(|handle| {
            let mut recorder = LayoutRecorder::default();
            recorder.record_window(handle, live(WINDOW, &tabs));
            recorder.forget_window(WINDOW);
            tabs.tabs[0].pane_tree.close(pane_id(2)).unwrap();
            recorder.record_window(handle, live(WINDOW, &tabs));
        });

        assert_eq!(
            events,
            vec![
                layout(window(vec![first_tab(), second_tab()], 0)),
                layout(window(vec![tab(0, leaf(1), 1, None), second_tab()], 0)),
            ]
        );
    }

    #[test]
    fn each_window_is_compared_with_its_own_layout() {
        let first = one_pane();
        let second = TabManager::new(Tab::new(TabId::first(), pane(2)));

        let events = recorded(|handle| {
            let mut recorder = LayoutRecorder::default();
            for _ in 0..2 {
                recorder.record_window(handle, live(1, &first));
                recorder.record_window(handle, live(2, &second));
            }
        });

        let ids: Vec<u32> = events
            .iter()
            .map(|event| match event {
                EventPayload::WindowLayout { window } => window.window_id,
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(ids, vec![1, 2]);
    }

    #[test]
    fn a_leaf_holds_the_size_last_sent_and_else_the_published_one() {
        let mut tabs = one_pane();
        split(&mut tabs, 0, 1, SplitDirection::Horizontal, 2);
        for n in [1, 2] {
            let target = tabs.tabs[0].pane_tree.find(pane_id(n)).unwrap();
            let mut published = TerminalSnapshot::empty();
            published.term_width = 100;
            published.height = 40;
            target.arc_swap.store(std::sync::Arc::new(published));
        }
        tabs.tabs[0]
            .pane_tree
            .find_mut(pane_id(1))
            .unwrap()
            .view_state
            .record_sent_size((90, 30), (8, 16));

        let snapshot = build_window_snapshot(live(WINDOW, &tabs), |_| None);

        assert_eq!(
            snapshot.tabs[0].pane_tree.node,
            side_by_side(0.5, leaf_sized(1, 90, 30), leaf_sized(2, 100, 40))
        );
    }

    #[test]
    fn a_nested_window_is_described_in_full() {
        let mut tabs = one_pane();
        split(&mut tabs, 0, 1, SplitDirection::Horizontal, 2);
        split(&mut tabs, 0, 2, SplitDirection::Vertical, 3);
        tabs.tabs[0].active_pane = pane_id(3);

        let snapshot = build_window_snapshot(live(WINDOW, &tabs), |id| {
            (id == pane_id(2)).then(|| "/srv".to_owned())
        });

        let text = |s: &str| s.to_owned();
        assert_eq!(
            snapshot,
            WindowSnapshot {
                window_id: 7,
                position: Some((10, 20)),
                size: (800, 600),
                tabs: vec![TabSnapshot {
                    tab_id: 0,
                    window_id: 7,
                    pane_tree: PaneTreeSnapshot {
                        node: PaneNodeSnapshot::Split {
                            direction: RecordingSplitDirection::Horizontal,
                            ratio: 0.5,
                            first: Box::new(PaneNodeSnapshot::Leaf {
                                pane_id: 1,
                                cols: 0,
                                rows: 0,
                                cwd: None,
                                shell: None,
                                title: text("pane-Pane(1)"),
                            }),
                            second: Box::new(PaneNodeSnapshot::Split {
                                direction: RecordingSplitDirection::Vertical,
                                ratio: 0.5,
                                first: Box::new(PaneNodeSnapshot::Leaf {
                                    pane_id: 2,
                                    cols: 0,
                                    rows: 0,
                                    cwd: Some(text("/srv")),
                                    shell: None,
                                    title: text("pane-Pane(2)"),
                                }),
                                second: Box::new(PaneNodeSnapshot::Leaf {
                                    pane_id: 3,
                                    cols: 0,
                                    rows: 0,
                                    cwd: None,
                                    shell: None,
                                    title: text("pane-Pane(3)"),
                                }),
                            }),
                        },
                    },
                    active_pane: 3,
                    zoomed_pane: None,
                }],
                active_tab: 0,
            }
        );
    }

    #[test]
    fn an_id_too_large_for_a_recording_saturates() {
        assert_eq!(recording_id(u64::from(u32::MAX) - 1), u32::MAX - 1);
        assert_eq!(recording_id(u64::from(u32::MAX) + 1), u32::MAX);
    }
}
