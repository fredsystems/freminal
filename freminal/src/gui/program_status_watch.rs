// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which program-status changes are worth interrupting the user for, and what
//! the interruption says.
//!
//! One [`ProgramStatusWatch`] belongs to one pane. Each time the pane's
//! program-status records change it is shown them and answers with at most one
//! [`ProgramStatusNotice`]. A notice is produced only for a *transition* into
//! `blocked`, `done` or `error` (a repeat report of the same state is not one),
//! only while the user is not looking at the pane, and at most once per
//! [`PROGRAM_STATUS_NOTIFY_INTERVAL`]. A transition that is not announced is
//! dropped, never deferred.
//!
//! Only a notice that would show something counts: the caller says which
//! states are [`Liveness::Live`] on this look, and a transition into a
//! [`Liveness::Silent`] state is consumed without ranking against the others
//! or using up the rate limit.
//!
//! The text of a record is written by whatever program runs in the terminal,
//! so it is sanitised before it is stored in a notice and cut to a bounded
//! length.

use std::cell::RefCell;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use freminal_common::buffer_states::program_status::{BlockedKind, ProgramStatusId, ReportedState};
use freminal_common::buffer_states::unicode_cells::graphemes;
use freminal_common::buffer_states::window_manipulation::NotificationKind;
use freminal_common::config::{NotificationRouting, NotificationsConfig, ProgramStatusUrgency};
use freminal_notify::PlainSink;
use freminal_terminal_emulator::snapshot::ProgramStatusEntry;
use freminal_windowing::WindowId;

use crate::gui::frame_drain::{WindowFocus, osc99_pane_state};
use crate::gui::notifications::{NotificationRequest, NotificationRouter};
use crate::gui::osc99::{PaneKeyboardFocus, TabActivity, WindowMinimized};
use crate::gui::program_status_badge::sanitize_for_display;
use crate::gui::tabs::{Tab, TabManager};
use crate::gui::toast::ToastStack;

/// The shortest time between two notices from one pane.
pub const PROGRAM_STATUS_NOTIFY_INTERVAL: Duration = Duration::from_secs(10);

/// The most characters of a record's text a notice body carries, the ellipsis
/// of a cut text included.
pub const NOTICE_TEXT_MAX_CHARS: usize = 200;

/// Whether the user is looking at a pane right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneAttention {
    /// The pane is on screen in a focused window and is the active pane.
    Watched,
    /// The user is not looking at the pane.
    Unwatched,
}

/// What marks the place a long text was cut.
const ELLIPSIS: char = '…';

/// A record's state reduced to what decides whether it is a transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StateClass {
    Blocked(Option<BlockedKind>),
    Done,
    Error,
    Other,
}

impl StateClass {
    const fn of(state: ReportedState) -> Self {
        match state {
            ReportedState::Blocked { kind, .. } => Self::Blocked(kind),
            ReportedState::Done => Self::Done,
            ReportedState::Error => Self::Error,
            ReportedState::Idle | ReportedState::Working { .. } => Self::Other,
        }
    }

    /// How a transition into this class ranks against another; larger wins.
    /// `Other` never announces, so it has no rank.
    const fn rank(self) -> Option<u8> {
        match self {
            Self::Blocked(_) => Some(3),
            Self::Error => Some(2),
            Self::Done => Some(1),
            Self::Other => None,
        }
    }
}

/// The state a notice announces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeState {
    /// A program cannot continue until the user does something.
    Blocked(Option<BlockedKind>),
    /// A program finished.
    Done,
    /// A program failed.
    Error,
}

impl NoticeState {
    /// Whether a notice in this state should also ask the window manager for
    /// attention, under the user's `setting`.
    #[must_use]
    pub const fn wants_attention(self, setting: ProgramStatusUrgency) -> bool {
        match setting {
            ProgramStatusUrgency::Off => false,
            ProgramStatusUrgency::Blocked => matches!(self, Self::Blocked(_)),
            ProgramStatusUrgency::BlockedOrError => {
                matches!(self, Self::Blocked(_) | Self::Error)
            }
        }
    }
}

/// Whether a notice in some state would show the user anything on this look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    /// A notice would be routed or would ask for attention.
    Live,
    /// A notice would do neither, so a transition into the state is not
    /// worth announcing.
    Silent,
}

/// Which notice states are [`Liveness::Live`] on one look at a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveStates {
    /// Transitions into `blocked`, of any kind.
    pub blocked: Liveness,
    /// Transitions into `done`.
    pub done: Liveness,
    /// Transitions into `error`.
    pub error: Liveness,
}

impl LiveStates {
    /// Whether a transition into `class` is live. A class that never
    /// announces is silent.
    const fn of(self, class: StateClass) -> Liveness {
        match class {
            StateClass::Blocked(_) => self.blocked,
            StateClass::Done => self.done,
            StateClass::Error => self.error,
            StateClass::Other => Liveness::Silent,
        }
    }

    /// The live states for a window in the given focus and minimised state
    /// under `config`.
    ///
    /// A state is live when its notice would be routed somewhere (the
    /// notification system is enabled and the state's routing is not
    /// disabled), or when it asks for the user's attention under
    /// `config.program_status_attention` and the window is out of sight.
    pub(super) fn for_window(
        config: &NotificationsConfig,
        window_focus: WindowFocus,
        window_minimized: WindowMinimized,
    ) -> Self {
        let out_of_sight = window_out_of_sight(window_focus, window_minimized);
        let live = |routing: NotificationRouting, state: NoticeState| {
            let routed = config.enabled && routing != NotificationRouting::Disabled;
            let nudges = out_of_sight && state.wants_attention(config.program_status_attention);
            if routed || nudges {
                Liveness::Live
            } else {
                Liveness::Silent
            }
        };
        Self {
            blocked: live(config.routing_program_blocked, NoticeState::Blocked(None)),
            done: live(config.routing_program_done, NoticeState::Done),
            error: live(config.routing_program_error, NoticeState::Error),
        }
    }
}

/// Whether the user cannot see the window: it is unfocused or minimised.
const fn window_out_of_sight(window_focus: WindowFocus, window_minimized: WindowMinimized) -> bool {
    matches!(window_focus, WindowFocus::Unfocused)
        || matches!(window_minimized, WindowMinimized::Minimized)
}

/// The window a drain runs for, and what the user can see of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSight {
    /// Which window it is.
    pub window_id: WindowId,
    /// Whether the window has the keyboard focus.
    pub focus: WindowFocus,
    /// Whether the window is minimised.
    pub minimized: WindowMinimized,
}

/// What to tell the user about one transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramStatusNotice {
    /// The state that was entered.
    pub state: NoticeState,
    app: Option<String>,
    title: Option<String>,
    msg: Option<String>,
}

/// Sanitised text, or `None` when nothing is left of it.
fn clean(text: Option<&str>) -> Option<String> {
    text.map(sanitize_for_display)
        .filter(|cleaned| !cleaned.is_empty())
}

/// `text` cut to at most [`NOTICE_TEXT_MAX_CHARS`] characters, at a grapheme
/// boundary, with an ellipsis when something was removed.
fn truncate_text(text: &str) -> String {
    if text.chars().count() <= NOTICE_TEXT_MAX_CHARS {
        return text.to_owned();
    }

    let mut kept = String::new();
    let mut used = 0_usize;
    for cluster in graphemes(text) {
        let next = used + cluster.chars().count();
        // One character is reserved for the ellipsis.
        if next + 1 > NOTICE_TEXT_MAX_CHARS {
            break;
        }
        kept.push_str(cluster);
        used = next;
    }
    kept.push(ELLIPSIS);
    kept
}

impl ProgramStatusNotice {
    fn new(state: NoticeState, entry: &ProgramStatusEntry) -> Self {
        Self {
            state,
            app: entry.app.as_ref().map(|app| app.as_str().to_owned()),
            title: clean(entry.title.as_deref()),
            msg: clean(entry.msg.as_deref()),
        }
    }

    /// The notification title: the program and what it is doing.
    #[must_use]
    pub fn summary(&self) -> String {
        let phrase = match self.state {
            NoticeState::Blocked(Some(BlockedKind::Permission)) => "waiting for permission",
            NoticeState::Blocked(Some(BlockedKind::Question)) => "has a question",
            NoticeState::Blocked(Some(BlockedKind::Auth)) => "waiting to sign in",
            NoticeState::Blocked(None) => "waiting for you",
            NoticeState::Done => "done",
            NoticeState::Error => "failed",
        };
        let app = self.app.as_deref().unwrap_or("A program");
        format!("{app}: {phrase}")
    }

    /// The notification body: what the program said, then where it is.
    /// `tab_position` and `pane_position` are 1-based.
    #[must_use]
    pub fn body(&self, tab_position: usize, pane_position: usize) -> String {
        let place = format!("In tab {tab_position}, pane {pane_position}");
        let said = match (self.title.as_deref(), self.msg.as_deref()) {
            (Some(title), Some(msg)) => Some(format!("{title} — {msg}")),
            (Some(only), None) | (None, Some(only)) => Some(only.to_owned()),
            (None, None) => None,
        };
        match said {
            Some(said) => format!("{}\n{place}", truncate_text(&said)),
            None => place,
        }
    }

    /// Whether this notice should also ask the window manager for attention,
    /// under the user's `setting`.
    #[must_use]
    pub const fn wants_attention(&self, setting: ProgramStatusUrgency) -> bool {
        self.state.wants_attention(setting)
    }
}

/// Proof that every pane's program-status records were loaded this frame, by
/// [`refresh_program_status`].
///
/// It carries nothing: its only purpose is to be asked for. The tab bar's
/// badges read the records a watch holds ([`ProgramStatusWatch::records`]),
/// and that read takes a `&ProgramStatusLook`, so a badge cannot be computed
/// in a pass that did not load the records first. The constructor is private
/// to this module and the type is neither `Clone`, `Copy` nor `Default`, so
/// the proof cannot be made up or duplicated; callers hold it only for the
/// pass that made it and never store it.
#[derive(Debug)]
pub struct ProgramStatusLook(());

/// Tracks one pane's program-status records between looks and decides when a
/// change deserves a notice.
///
/// Two lists are held. `loaded` is the pane's records as the frame's
/// [`refresh_program_status`] found them, which is what the tab bar's badge
/// reads. `last` is the list [`Self::observe`] last looked at, so a `loaded`
/// list that is not `last` is one the watch has not looked at yet.
#[derive(Debug, Default)]
pub struct ProgramStatusWatch {
    loaded: Option<Arc<[ProgramStatusEntry]>>,
    last: Option<Arc<[ProgramStatusEntry]>>,
    seen: Vec<(Option<ProgramStatusId>, StateClass)>,
    last_fire: Option<Instant>,
}

impl ProgramStatusWatch {
    /// Keep `current` as the loaded records. A list that is the one already
    /// held is not stored again, so a steady frame changes no reference count.
    fn load(&mut self, current: &Arc<[ProgramStatusEntry]>) {
        if self
            .loaded
            .as_ref()
            .is_none_or(|held| !Arc::ptr_eq(held, current))
        {
            self.loaded = Some(Arc::clone(current));
        }
    }

    /// The records this frame's [`refresh_program_status`] loaded, shared, or
    /// `None` for a pane that was never refreshed, which has no records.
    #[must_use]
    pub const fn shared_records(
        &self,
        _look: &ProgramStatusLook,
    ) -> Option<&Arc<[ProgramStatusEntry]>> {
        self.loaded.as_ref()
    }

    /// The records this frame's [`refresh_program_status`] loaded. A pane that
    /// was never refreshed (a new one) has none, which is a fact about the
    /// pane, not a fallback: nothing is loaded here.
    #[must_use]
    pub fn records(&self, look: &ProgramStatusLook) -> &[ProgramStatusEntry] {
        self.shared_records(look)
            .map_or(&[][..], |records| &records[..])
    }

    /// Whether the loaded records are not yet what the last
    /// [`Self::observe`] saw, so a look at them would find something new. A
    /// pane that was never refreshed has nothing to look at.
    #[must_use]
    pub fn has_unseen(&self) -> bool {
        self.loaded
            .as_ref()
            .is_some_and(|loaded| !self.has_seen(loaded))
    }

    /// Whether `entries` is the very list the last [`Self::observe`] saw, so a
    /// look at it would find nothing new.
    #[must_use]
    pub fn has_seen(&self, entries: &Arc<[ProgramStatusEntry]>) -> bool {
        self.last
            .as_ref()
            .is_some_and(|last| Arc::ptr_eq(last, entries))
    }

    /// [`Self::observe`] on the loaded records, or `None` when there is
    /// nothing new in them. The `look` is the proof that they are this
    /// frame's.
    pub fn observe_loaded(
        &mut self,
        _look: &ProgramStatusLook,
        attention: PaneAttention,
        live: LiveStates,
        now: Instant,
    ) -> Option<ProgramStatusNotice> {
        if !self.has_unseen() {
            return None;
        }
        let loaded = self.loaded.clone()?;
        self.observe(&loaded, attention, live, now)
    }

    /// The class the record `id` had at the last look.
    ///
    /// Records keep their order, so the record after the one just matched is
    /// expected at `cursor`, the next slot of the last look. Only when it is
    /// not there is `seen` searched, and a hit moves `cursor` to just past it,
    /// so a record inserted, removed or evicted shifts every later record
    /// without making each of them search. A record that was not there at the
    /// last look leaves `cursor` where it was.
    fn previous_class(
        &self,
        cursor: &mut usize,
        id: Option<&ProgramStatusId>,
    ) -> Option<StateClass> {
        if let Some((seen_id, class)) = self.seen.get(*cursor)
            && seen_id.as_ref() == id
        {
            *cursor = cursor.saturating_add(1);
            return Some(*class);
        }
        let found = self
            .seen
            .iter()
            .position(|(seen_id, _)| seen_id.as_ref() == id)?;
        *cursor = found.saturating_add(1);
        self.seen.get(found).map(|(_, class)| *class)
    }

    /// Record `entries` as what the last look saw, reusing the buffer and
    /// cloning an id only where it differs from the one already held.
    fn remember(&mut self, entries: &[ProgramStatusEntry]) {
        self.seen.truncate(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            let class = StateClass::of(entry.state);
            match self.seen.get_mut(index) {
                Some(slot) => {
                    if slot.0 != entry.id {
                        slot.0.clone_from(&entry.id);
                    }
                    slot.1 = class;
                }
                None => self.seen.push((entry.id.clone(), class)),
            }
        }
    }

    /// Look at the pane's current records.
    ///
    /// Returns the notice to raise, if any. Only a transition into a state
    /// `live` calls [`Liveness::Live`] ranks, can fire or uses up the rate
    /// limit; a transition into a [`Liveness::Silent`] state is consumed and
    /// never replayed. Transitions seen while the pane is `Watched` are
    /// consumed without a notice, and a transition dropped by the rate limit
    /// is not replayed.
    pub fn observe(
        &mut self,
        entries: &Arc<[ProgramStatusEntry]>,
        attention: PaneAttention,
        live: LiveStates,
        now: Instant,
    ) -> Option<ProgramStatusNotice> {
        if self.has_seen(entries) {
            return None;
        }
        self.last = Some(Arc::clone(entries));

        // The best transition: highest rank, then the newest report.
        let mut best: Option<(u8, u64, &ProgramStatusEntry)> = None;
        let mut cursor = 0_usize;
        for entry in entries.iter() {
            let class = StateClass::of(entry.state);
            // Looked up for every record, announcing or not, so the cursor
            // follows the list.
            let previous = self.previous_class(&mut cursor, entry.id.as_ref());
            let Some(rank) = class.rank() else { continue };
            if live.of(class) == Liveness::Silent || previous == Some(class) {
                continue;
            }
            let better = best.is_none_or(|(best_rank, best_updated, _)| {
                (rank, entry.updated) > (best_rank, best_updated)
            });
            if better {
                best = Some((rank, entry.updated, entry));
            }
        }

        self.remember(entries);

        if attention == PaneAttention::Watched {
            return None;
        }
        let (_, _, entry) = best?;

        if self.last_fire.is_some_and(|fired| {
            now.saturating_duration_since(fired) < PROGRAM_STATUS_NOTIFY_INTERVAL
        }) {
            return None;
        }
        let state = match StateClass::of(entry.state) {
            StateClass::Blocked(kind) => NoticeState::Blocked(kind),
            StateClass::Done => NoticeState::Done,
            StateClass::Error => NoticeState::Error,
            StateClass::Other => return None,
        };
        self.last_fire = Some(now);
        Some(ProgramStatusNotice::new(state, entry))
    }
}

/// Whether the drain asks the window manager for the user's attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProgramStatusAttentionRequest {
    /// A notice fired that the user asked to be nudged about, and the window
    /// is out of the user's sight.
    Requested,
    /// No attention request is due.
    NotNeeded,
}

/// Load every pane's program-status records into its watch, once per pass over
/// a window, and return the proof that it was done.
///
/// This is the only place the records are loaded from the panes' snapshots.
/// The tab bar's badges and [`drain_program_status_attention`] both read what
/// this loaded, so one frame costs one snapshot load per pane however many
/// readers there are, and they all see the same records.
///
/// A steady frame costs one snapshot load and one pointer comparison per pane,
/// with no reference-count change and no allocation: a list already held is
/// not stored again.
///
/// The records are as published when this runs. A pane that publishes later in
/// the same frame is read on the next frame, which its publish wakes, as every
/// publish does.
pub fn refresh_program_status(tabs: &mut TabManager) -> ProgramStatusLook {
    for tab in tabs.iter_mut() {
        load_tab(tab);
    }
    ProgramStatusLook(())
}

/// [`refresh_program_status`] for one tab that is not in a window, for tests
/// that build a lone tab.
#[cfg(test)]
pub fn refresh_tab_program_status(tab: &mut Tab) -> ProgramStatusLook {
    load_tab(tab);
    ProgramStatusLook(())
}

/// Load every pane of `tab` into its watch.
fn load_tab(tab: &mut Tab) {
    // A tree that cannot be walked has no panes, so there is nothing to load.
    let _ = tab.pane_tree.try_for_each_pane_mut(|pane| {
        let snap = pane.arc_swap.load();
        pane.view_state
            .program_status_watch
            .load(&snap.program_status);
        ControlFlow::<()>::Continue(())
    });
}

/// Whether any pane of `tab` has loaded records its watch has not looked at
/// yet. Visits every pane without allocating and without loading anything.
fn tab_changed(tab: &Tab) -> bool {
    matches!(
        tab.pane_tree.try_for_each_pane(|pane| {
            if pane.view_state.program_status_watch.has_unseen() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        }),
        Ok(ControlFlow::Break(()))
    )
}

/// Whether any pane's records changed since its watch last looked.
fn any_pane_changed(tabs: &TabManager) -> bool {
    tabs.iter().any(tab_changed)
}

/// Show every pane's program-status records to its watch and route the
/// notices that result, as one pass over every tab and pane of a window.
///
/// The user counts as looking at a pane only when it is the active pane of the
/// active tab of a focused, non-minimised window; every other pane, a visible
/// split neighbour included, is unwatched. A notice goes through
/// [`NotificationRouter::route`], so `[notifications] enabled` and the
/// `routing_program_*` keys decide what is shown. The attention hint does not
/// depend on `enabled`: it is [`ProgramStatusAttentionRequest::Requested`]
/// when a notice fired that `config.program_status_attention` wants a hint
/// for, and the window is unfocused or minimised.
///
/// Positions in a notice's body are 1-based: the tab's index in the window and
/// the pane's place in the tab's tree order.
///
/// Only a notice that would show something counts (see [`LiveStates`]): a
/// transition into a state that neither routes anywhere nor asks for attention
/// is consumed without using up the rate limit.
///
/// `system_notifications` is called at most once, and only when there is a
/// notification to route. The toast stack is borrowed before any record is
/// looked at: if it is busy, nothing is observed this pass, so the same
/// transitions are seen on the next one. The tabs are separate objects, so
/// holding the borrow across the walk is harmless; routing runs after it.
/// Only tabs with a changed pane are walked with a collected pane list.
///
/// The records are the ones `look` proves were loaded this pass: the drain
/// loads no snapshot itself.
pub(super) fn drain_program_status_attention(
    tabs: &mut TabManager,
    look: &ProgramStatusLook,
    sight: WindowSight,
    config: &NotificationsConfig,
    now: Instant,
    toasts: &RefCell<ToastStack>,
    system_notifications: impl FnOnce() -> PlainSink,
) -> ProgramStatusAttentionRequest {
    let WindowSight {
        window_id,
        focus: window_focus,
        minimized: window_minimized,
    } = sight;
    if !any_pane_changed(tabs) {
        return ProgramStatusAttentionRequest::NotNeeded;
    }

    let Ok(mut toasts) = toasts.try_borrow_mut() else {
        tracing::debug!("program-status pass skipped: the toast stack is busy");
        return ProgramStatusAttentionRequest::NotNeeded;
    };

    let live = LiveStates::for_window(config, window_focus, window_minimized);
    let active_tab = tabs.active_index();
    let mut requests: Vec<NotificationRequest> = Vec::new();
    let mut wants_attention = false;

    for (tab_index, tab) in tabs.iter_mut().enumerate() {
        if !tab_changed(tab) {
            continue;
        }
        let tab_activity = if tab_index == active_tab {
            TabActivity::Active
        } else {
            TabActivity::Background
        };
        let tab_active_pane = tab.active_pane;
        let tab_zoomed_pane = tab.zoomed_pane;
        let Ok(panes) = tab.pane_tree.iter_panes_mut() else {
            continue;
        };
        for (pane_index, pane) in panes.into_iter().enumerate() {
            let state = osc99_pane_state(
                window_focus,
                window_minimized,
                tab_activity,
                tab_active_pane,
                tab_zoomed_pane,
                pane.id,
            );
            let attention = if state.focus == PaneKeyboardFocus::Focused
                && window_minimized == WindowMinimized::Restored
            {
                PaneAttention::Watched
            } else {
                PaneAttention::Unwatched
            };
            let Some(notice) = pane
                .view_state
                .program_status_watch
                .observe_loaded(look, attention, live, now)
            else {
                continue;
            };
            if notice.wants_attention(config.program_status_attention) {
                wants_attention = true;
            }
            let kind = match notice.state {
                NoticeState::Blocked(_) => NotificationKind::ProgramBlocked,
                NoticeState::Done => NotificationKind::ProgramDone,
                NoticeState::Error => NotificationKind::ProgramError,
            };
            requests.push(NotificationRequest {
                kind,
                source: None,
                title: Some(notice.summary()),
                body: notice.body(tab_index.saturating_add(1), pane_index.saturating_add(1)),
                origin: Some((window_id, pane.id)),
            });
        }
    }

    if !requests.is_empty() {
        let system = system_notifications();
        for request in &requests {
            NotificationRouter::route(
                request,
                config,
                window_focus.is_focused(),
                &mut toasts,
                &system,
            );
        }
    }

    if wants_attention && window_out_of_sight(window_focus, window_minimized) {
        ProgramStatusAttentionRequest::Requested
    } else {
        ProgramStatusAttentionRequest::NotNeeded
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::program_status::{ProgramStatusApp, Progress};

    fn entry(id: Option<&str>, state: ReportedState, updated: u64) -> ProgramStatusEntry {
        ProgramStatusEntry {
            id: id.and_then(|id| ProgramStatusId::parse(id.as_bytes())),
            state,
            app: ProgramStatusApp::parse(b"cargo"),
            title: None,
            msg: None,
            updated,
        }
    }

    fn blocked(kind: Option<BlockedKind>) -> ReportedState {
        ReportedState::Blocked {
            kind,
            progress: Progress::Indeterminate,
        }
    }

    const WORKING: ReportedState = ReportedState::Working {
        progress: Progress::Indeterminate,
    };

    fn records(list: Vec<ProgramStatusEntry>) -> Arc<[ProgramStatusEntry]> {
        Arc::from(list)
    }

    fn at(base: Instant, secs: u64) -> Instant {
        base + Duration::from_secs(secs)
    }

    const ALL_LIVE: LiveStates = LiveStates {
        blocked: Liveness::Live,
        done: Liveness::Live,
        error: Liveness::Live,
    };

    #[test]
    fn a_silent_done_does_not_use_up_the_rate_limit_for_a_live_blocked() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let only_blocked = LiveStates {
            done: Liveness::Silent,
            ..ALL_LIVE
        };
        assert!(
            watch
                .observe(
                    &records(vec![entry(Some("d"), ReportedState::Done, 1)]),
                    PaneAttention::Unwatched,
                    only_blocked,
                    base,
                )
                .is_none()
        );
        let notice = watch.observe(
            &records(vec![
                entry(Some("d"), ReportedState::Done, 1),
                entry(Some("b"), blocked(None), 2),
            ]),
            PaneAttention::Unwatched,
            only_blocked,
            at(base, 3),
        );
        assert_eq!(notice.map(|n| n.state), Some(NoticeState::Blocked(None)));
    }

    #[test]
    fn a_live_error_beats_a_silent_blocked_in_one_look() {
        let mut watch = ProgramStatusWatch::default();
        let notice = watch.observe(
            &records(vec![
                entry(Some("b"), blocked(None), 9),
                entry(Some("e"), ReportedState::Error, 1),
            ]),
            PaneAttention::Unwatched,
            LiveStates {
                blocked: Liveness::Silent,
                ..ALL_LIVE
            },
            Instant::now(),
        );
        assert_eq!(notice.map(|n| n.state), Some(NoticeState::Error));
    }

    #[test]
    fn only_silent_transitions_return_nothing_and_leave_the_rate_limit_alone() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let none_live = LiveStates {
            blocked: Liveness::Silent,
            done: Liveness::Silent,
            error: Liveness::Silent,
        };
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, blocked(None), 1)]),
                    PaneAttention::Unwatched,
                    none_live,
                    base,
                )
                .is_none()
        );
        assert_eq!(watch.last_fire, None);
    }

    #[test]
    fn a_silent_transition_is_consumed_and_never_replayed() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let silent_blocked = LiveStates {
            blocked: Liveness::Silent,
            ..ALL_LIVE
        };
        let _ = watch.observe(
            &records(vec![entry(None, blocked(None), 1)]),
            PaneAttention::Unwatched,
            silent_blocked,
            base,
        );
        // The same state again, now live: it is not a transition any more.
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, blocked(None), 2)]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    at(base, 60),
                )
                .is_none()
        );
    }

    #[test]
    fn records_are_matched_by_id_after_one_in_the_middle_is_removed() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let _ = watch.observe(
            &records(vec![
                entry(Some("a"), blocked(None), 1),
                entry(Some("b"), blocked(None), 2),
                entry(Some("c"), blocked(None), 3),
            ]),
            PaneAttention::Unwatched,
            ALL_LIVE,
            base,
        );
        // `b` is gone, so `c` moved to index 1: it is still the same record.
        assert!(
            watch
                .observe(
                    &records(vec![
                        entry(Some("a"), blocked(None), 1),
                        entry(Some("c"), blocked(None), 3),
                    ]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    at(base, 60),
                )
                .is_none()
        );
        assert_eq!(watch.seen.len(), 2);
    }

    /// A watch that has looked at `first`, then looks at `second` and says
    /// what it would announce.
    fn second_look(
        first: Vec<ProgramStatusEntry>,
        second: Vec<ProgramStatusEntry>,
    ) -> Option<NoticeState> {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let _ = watch.observe(&records(first), PaneAttention::Unwatched, ALL_LIVE, base);
        watch
            .observe(
                &records(second),
                PaneAttention::Unwatched,
                ALL_LIVE,
                at(base, 60),
            )
            .map(|notice| notice.state)
    }

    fn done(id: &str) -> ProgramStatusEntry {
        entry(Some(id), ReportedState::Done, 1)
    }

    #[test]
    fn a_front_eviction_and_a_push_shift_every_record_without_false_transitions() {
        let first = vec![done("a"), entry(Some("b"), WORKING, 1), done("c")];
        // `a` is evicted and `d` pushed: `b` and `c` moved up one place.
        let unchanged = vec![
            entry(Some("b"), WORKING, 2),
            done("c"),
            entry(Some("d"), WORKING, 3),
        ];
        assert_eq!(second_look(first.clone(), unchanged), None);

        let transition = vec![
            entry(Some("b"), blocked(None), 2),
            done("c"),
            entry(Some("d"), WORKING, 3),
        ];
        assert_eq!(
            second_look(first, transition),
            Some(NoticeState::Blocked(None))
        );
    }

    #[test]
    fn a_middle_removal_keeps_the_records_after_it_matched() {
        let first = vec![done("a"), entry(Some("b"), WORKING, 1), done("c")];
        assert_eq!(second_look(first.clone(), vec![done("a"), done("c")]), None);
        assert_eq!(
            second_look(first, vec![done("a"), entry(Some("c"), blocked(None), 2)]),
            Some(NoticeState::Blocked(None))
        );
    }

    #[test]
    fn an_insertion_at_the_end_or_in_the_middle_announces_only_the_new_record() {
        let first = vec![done("a"), done("c")];
        assert_eq!(
            second_look(first.clone(), vec![done("a"), done("c"), done("n")]),
            Some(NoticeState::Done),
            "the new record is a transition, the others are not"
        );
        assert_eq!(
            second_look(
                first.clone(),
                vec![done("a"), done("c"), entry(Some("n"), WORKING, 2)]
            ),
            None
        );
        assert_eq!(
            second_look(
                first,
                vec![done("a"), entry(Some("x"), WORKING, 2), done("c")]
            ),
            None
        );
    }

    #[test]
    fn the_seen_buffer_is_reused_across_changes() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let list = |updated| records(vec![entry(Some("a"), WORKING, updated)]);
        let _ = watch.observe(&list(1), PaneAttention::Unwatched, ALL_LIVE, base);
        let held = watch.seen.as_ptr();
        let _ = watch.observe(&list(2), PaneAttention::Unwatched, ALL_LIVE, at(base, 1));
        assert_eq!(watch.seen.as_ptr(), held);
    }

    #[test]
    fn first_look_with_blocked_record_fires() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let notice = watch.observe(
            &records(vec![entry(None, blocked(None), 1)]),
            PaneAttention::Unwatched,
            ALL_LIVE,
            base,
        );
        assert_eq!(notice.map(|n| n.state), Some(NoticeState::Blocked(None)));
    }

    #[test]
    fn repeat_in_same_state_does_not_fire() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let kind = Some(BlockedKind::Question);
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, blocked(kind), 1)]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    base,
                )
                .is_some()
        );
        let mut again = entry(None, blocked(kind), 5);
        again.msg = Some("new text".to_owned());
        assert!(
            watch
                .observe(
                    &records(vec![again]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    at(base, 60)
                )
                .is_none()
        );
    }

    #[test]
    fn kind_change_fires() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let _ = watch.observe(
            &records(vec![entry(None, blocked(Some(BlockedKind::Question)), 1)]),
            PaneAttention::Unwatched,
            ALL_LIVE,
            base,
        );
        let notice = watch.observe(
            &records(vec![entry(None, blocked(Some(BlockedKind::Permission)), 2)]),
            PaneAttention::Unwatched,
            ALL_LIVE,
            at(base, 30),
        );
        assert_eq!(
            notice.map(|n| n.state),
            Some(NoticeState::Blocked(Some(BlockedKind::Permission)))
        );
    }

    #[test]
    fn working_to_blocked_fires_and_blocked_working_blocked_fires_again() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, WORKING, 1)]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    base,
                )
                .is_none()
        );
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, blocked(None), 2)]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    at(base, 1),
                )
                .is_some()
        );
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, WORKING, 3)]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    at(base, 20),
                )
                .is_none()
        );
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, blocked(None), 4)]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    at(base, 40),
                )
                .is_some()
        );
    }

    #[test]
    fn done_and_error_fire_from_absent_and_from_working() {
        let base = Instant::now();
        for (state, expected) in [
            (ReportedState::Done, NoticeState::Done),
            (ReportedState::Error, NoticeState::Error),
        ] {
            let mut absent = ProgramStatusWatch::default();
            let notice = absent.observe(
                &records(vec![entry(None, state, 1)]),
                PaneAttention::Unwatched,
                ALL_LIVE,
                base,
            );
            assert_eq!(notice.map(|n| n.state), Some(expected));

            let mut working = ProgramStatusWatch::default();
            let _ = working.observe(
                &records(vec![entry(None, WORKING, 1)]),
                PaneAttention::Unwatched,
                ALL_LIVE,
                base,
            );
            let notice = working.observe(
                &records(vec![entry(None, state, 2)]),
                PaneAttention::Unwatched,
                ALL_LIVE,
                at(base, 1),
            );
            assert_eq!(notice.map(|n| n.state), Some(expected));
        }
    }

    #[test]
    fn cleared_record_then_same_state_is_a_transition() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, ReportedState::Done, 1)]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    base,
                )
                .is_some()
        );
        assert!(
            watch
                .observe(
                    &records(vec![]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    at(base, 20)
                )
                .is_none()
        );
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, ReportedState::Done, 2)]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    at(base, 40),
                )
                .is_some()
        );
    }

    #[test]
    fn transition_while_watched_never_fires_later() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let same = records(vec![entry(None, blocked(None), 1)]);
        assert!(
            watch
                .observe(&same, PaneAttention::Watched, ALL_LIVE, base)
                .is_none()
        );
        let copy = records(vec![entry(None, blocked(None), 1)]);
        assert!(
            watch
                .observe(&copy, PaneAttention::Unwatched, ALL_LIVE, at(base, 60))
                .is_none()
        );
    }

    #[test]
    fn same_arc_returns_none() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let list = records(vec![entry(None, blocked(None), 1)]);
        assert!(
            watch
                .observe(&list, PaneAttention::Watched, ALL_LIVE, base)
                .is_none()
        );
        // Even if the pane is now unwatched, the same Arc is not looked at.
        assert!(
            watch
                .observe(&list, PaneAttention::Unwatched, ALL_LIVE, at(base, 60))
                .is_none()
        );
    }

    #[test]
    fn rate_limit_boundary() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        assert!(
            watch
                .observe(
                    &records(vec![entry(Some("a"), blocked(None), 1)]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    base,
                )
                .is_some()
        );
        let just_before = base
            + (PROGRAM_STATUS_NOTIFY_INTERVAL
                .checked_sub(Duration::from_nanos(1))
                .unwrap_or_default());
        assert!(
            watch
                .observe(
                    &records(vec![
                        entry(Some("a"), blocked(None), 1),
                        entry(Some("b"), blocked(None), 2),
                    ]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    just_before,
                )
                .is_none()
        );
        let exactly = base + PROGRAM_STATUS_NOTIFY_INTERVAL;
        assert!(
            watch
                .observe(
                    &records(vec![
                        entry(Some("a"), blocked(None), 1),
                        entry(Some("b"), blocked(None), 2),
                        entry(Some("c"), blocked(None), 3),
                    ]),
                    PaneAttention::Unwatched,
                    ALL_LIVE,
                    exactly,
                )
                .is_some()
        );
    }

    #[test]
    fn dropped_transition_is_not_replayed() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let _ = watch.observe(
            &records(vec![entry(Some("a"), blocked(None), 1)]),
            PaneAttention::Unwatched,
            ALL_LIVE,
            base,
        );
        let both = || {
            records(vec![
                entry(Some("a"), blocked(None), 1),
                entry(Some("b"), blocked(None), 2),
            ])
        };
        assert!(
            watch
                .observe(&both(), PaneAttention::Unwatched, ALL_LIVE, at(base, 1))
                .is_none()
        );
        assert!(
            watch
                .observe(&both(), PaneAttention::Unwatched, ALL_LIVE, at(base, 60))
                .is_none()
        );
    }

    #[test]
    fn in_look_priority() {
        let base = Instant::now();

        let mut watch = ProgramStatusWatch::default();
        let notice = watch.observe(
            &records(vec![
                entry(Some("d"), ReportedState::Done, 9),
                entry(Some("e"), ReportedState::Error, 8),
                entry(Some("b"), blocked(None), 1),
            ]),
            PaneAttention::Unwatched,
            ALL_LIVE,
            base,
        );
        assert_eq!(notice.map(|n| n.state), Some(NoticeState::Blocked(None)));

        let mut watch = ProgramStatusWatch::default();
        let notice = watch.observe(
            &records(vec![
                entry(Some("d"), ReportedState::Done, 9),
                entry(Some("e"), ReportedState::Error, 1),
            ]),
            PaneAttention::Unwatched,
            ALL_LIVE,
            base,
        );
        assert_eq!(notice.map(|n| n.state), Some(NoticeState::Error));

        let mut watch = ProgramStatusWatch::default();
        let notice = watch.observe(
            &records(vec![
                entry(Some("x"), blocked(Some(BlockedKind::Question)), 1),
                entry(Some("y"), blocked(Some(BlockedKind::Auth)), 7),
                entry(Some("z"), blocked(Some(BlockedKind::Permission)), 3),
            ]),
            PaneAttention::Unwatched,
            ALL_LIVE,
            base,
        );
        assert_eq!(
            notice.map(|n| n.state),
            Some(NoticeState::Blocked(Some(BlockedKind::Auth)))
        );
    }

    fn notice(state: NoticeState, app: Option<&str>) -> ProgramStatusNotice {
        ProgramStatusNotice {
            state,
            app: app.map(str::to_owned),
            title: None,
            msg: None,
        }
    }

    #[test]
    fn summary_for_every_state() {
        let cases = [
            (
                NoticeState::Blocked(Some(BlockedKind::Permission)),
                "waiting for permission",
            ),
            (
                NoticeState::Blocked(Some(BlockedKind::Question)),
                "has a question",
            ),
            (
                NoticeState::Blocked(Some(BlockedKind::Auth)),
                "waiting to sign in",
            ),
            (NoticeState::Blocked(None), "waiting for you"),
            (NoticeState::Done, "done"),
            (NoticeState::Error, "failed"),
        ];
        for (state, phrase) in cases {
            assert_eq!(
                notice(state, Some("cargo")).summary(),
                format!("cargo: {phrase}")
            );
            assert_eq!(
                notice(state, None).summary(),
                format!("A program: {phrase}")
            );
        }
    }

    fn with_text(title: Option<&str>, msg: Option<&str>) -> ProgramStatusNotice {
        let mut e = entry(None, ReportedState::Done, 1);
        e.title = title.map(str::to_owned);
        e.msg = msg.map(str::to_owned);
        ProgramStatusNotice::new(NoticeState::Done, &e)
    }

    #[test]
    fn body_variants() {
        assert_eq!(
            with_text(Some("Build"), Some("ok")).body(2, 3),
            "Build — ok\nIn tab 2, pane 3"
        );
        assert_eq!(
            with_text(Some("Build"), None).body(1, 1),
            "Build\nIn tab 1, pane 1"
        );
        assert_eq!(
            with_text(None, Some("ok")).body(1, 1),
            "ok\nIn tab 1, pane 1"
        );
        assert_eq!(with_text(None, None).body(4, 5), "In tab 4, pane 5");
    }

    #[test]
    fn text_is_sanitised() {
        let n = with_text(Some("a\u{202E}b\u{7}c"), Some("\u{202E}"));
        assert_eq!(n.title.as_deref(), Some("abc"));
        assert_eq!(n.msg, None);
        assert_eq!(n.body(1, 1), "abc\nIn tab 1, pane 1");
    }

    #[test]
    fn long_text_is_cut_at_a_grapheme_boundary() {
        let family = "👨\u{200D}👩\u{200D}👧";
        let text = format!("{}{family} and more text", "a".repeat(199));
        let n = with_text(None, Some(&text));
        let body = n.body(1, 1);
        let first = body.lines().next().unwrap_or_default();
        assert!(first.chars().count() <= NOTICE_TEXT_MAX_CHARS);
        assert!(first.ends_with('…'));
        assert_eq!(first, format!("{}…", "a".repeat(199)));
    }

    #[test]
    fn exactly_max_chars_is_not_cut() {
        let text = "b".repeat(NOTICE_TEXT_MAX_CHARS);
        let n = with_text(None, Some(&text));
        assert_eq!(n.body(1, 1), format!("{text}\nIn tab 1, pane 1"));

        let over = "b".repeat(NOTICE_TEXT_MAX_CHARS + 1);
        let cut = truncate_text(&over);
        assert_eq!(cut.chars().count(), NOTICE_TEXT_MAX_CHARS);
        assert!(cut.ends_with('…'));
    }

    // ── the drain ───────────────────────────────────────────

    use crate::gui::app_impl::window_bench::detached_pane;
    use crate::gui::panes::{PaneId, PaneIdGenerator, SplitDirection};
    use crate::gui::tabs::{Tab, TabId};
    use crate::gui::test_support::publish_program_status;
    use freminal_common::config::NotificationRouting;
    use freminal_notify::PlainNotification;

    /// A window of one tab per entry of `panes_per_tab`, each holding that many
    /// panes. The first tab is active and the first pane of every tab is its
    /// active pane. Returns the pane ids in tab order, then tree order.
    fn window(panes_per_tab: &[usize]) -> (TabManager, Vec<Vec<PaneId>>) {
        let mut ids = PaneIdGenerator::new(0);
        let mut tabs: Option<TabManager> = None;
        let mut all = Vec::new();
        for (index, &count) in panes_per_tab.iter().enumerate() {
            let tab_id = TabId::offset(u64::try_from(index).unwrap_or(0));
            let first = ids.next_id();
            let mut tab = Tab::new(tab_id, detached_pane(first).0);
            let mut pane_ids = vec![first];
            for _ in 1..count {
                let next = ids.next_id();
                let last = *pane_ids.last().unwrap_or(&first);
                tab.pane_tree
                    .split_with_id(last, SplitDirection::Horizontal, detached_pane(next).0)
                    .expect("split");
                pane_ids.push(next);
            }
            tab.active_pane = first;
            all.push(pane_ids);
            match tabs.as_mut() {
                None => tabs = Some(TabManager::new(tab)),
                Some(existing) => existing.add_tab(tab),
            }
        }
        let mut tabs = tabs.expect("at least one tab");
        tabs.switch_to(0).expect("the first tab exists");
        (tabs, all)
    }

    fn publish(tabs: &mut TabManager, tab: usize, pane: PaneId, list: Vec<ProgramStatusEntry>) {
        let target = tabs
            .iter_mut()
            .nth(tab)
            .and_then(|t| t.pane_tree.find_mut(pane))
            .expect("pane exists");
        publish_program_status(target, list);
    }

    fn enabled() -> NotificationsConfig {
        NotificationsConfig {
            enabled: true,
            ..NotificationsConfig::default()
        }
    }

    struct Outcome {
        request: ProgramStatusAttentionRequest,
        system: Vec<PlainNotification>,
        toasts: usize,
        /// Which pane the newest toast is about.
        toast_origin: Option<(WindowId, PaneId)>,
        sink_made: bool,
    }

    fn run(
        tabs: &mut TabManager,
        focus: WindowFocus,
        minimized: WindowMinimized,
        config: &NotificationsConfig,
        now: Instant,
    ) -> Outcome {
        let toasts = RefCell::new(ToastStack::default());
        let (sink, recorder) = PlainSink::recording();
        let made = std::cell::Cell::new(0_u32);
        let look = refresh_program_status(tabs);
        let request = drain_program_status_attention(
            tabs,
            &look,
            WindowSight {
                window_id: WindowId::for_test(1),
                focus,
                minimized,
            },
            config,
            now,
            &toasts,
            || {
                made.set(made.get() + 1);
                sink.clone()
            },
        );
        Outcome {
            request,
            system: recorder.taken(),
            toasts: toasts.borrow().len(),
            toast_origin: toasts.borrow().last_placement().and_then(|p| p.origin),
            sink_made: made.get() > 0,
        }
    }

    fn unfocused(tabs: &mut TabManager, config: &NotificationsConfig, now: Instant) -> Outcome {
        run(
            tabs,
            WindowFocus::Unfocused,
            WindowMinimized::Restored,
            config,
            now,
        )
    }

    #[test]
    fn a_blocked_pane_of_an_unfocused_window_notifies_and_requests_attention() {
        let (mut tabs, ids) = window(&[1]);
        let mut record = entry(None, blocked(Some(BlockedKind::Question)), 1);
        record.title = Some("Build".to_owned());
        record.msg = Some("ok?".to_owned());
        publish(&mut tabs, 0, ids[0][0], vec![record]);

        let out = unfocused(&mut tabs, &enabled(), Instant::now());

        assert_eq!(out.request, ProgramStatusAttentionRequest::Requested);
        assert_eq!(out.system.len(), 1);
        assert_eq!(out.system[0].summary, "cargo: has a question");
        assert_eq!(out.system[0].body, "Build — ok?\nIn tab 1, pane 1");
        assert_eq!(out.toasts, 0, "system_when_unfocused is system only");
    }

    #[test]
    fn a_notice_toast_says_which_pane_it_is_about() {
        let (mut tabs, ids) = window(&[2]);
        publish(&mut tabs, 0, ids[0][1], vec![entry(None, blocked(None), 1)]);
        let config = NotificationsConfig {
            routing_program_blocked: NotificationRouting::Toast,
            ..enabled()
        };

        let out = unfocused(&mut tabs, &config, Instant::now());

        assert_eq!(out.toasts, 1);
        assert_eq!(out.toast_origin, Some((WindowId::for_test(1), ids[0][1])));
    }

    #[test]
    fn a_split_neighbour_in_a_focused_window_is_unwatched() {
        let (mut tabs, ids) = window(&[2]);
        publish(&mut tabs, 0, ids[0][1], vec![entry(None, blocked(None), 1)]);

        let out = run(
            &mut tabs,
            WindowFocus::Focused,
            WindowMinimized::Restored,
            &enabled(),
            Instant::now(),
        );

        assert_eq!(out.toasts, 1, "the focused window shows the toast leg");
        assert_eq!(out.system.len(), 0);
        assert_eq!(out.request, ProgramStatusAttentionRequest::NotNeeded);
    }

    #[test]
    fn the_focused_pane_of_a_focused_window_does_not_fire() {
        let (mut tabs, ids) = window(&[2]);
        publish(&mut tabs, 0, ids[0][0], vec![entry(None, blocked(None), 1)]);

        let out = run(
            &mut tabs,
            WindowFocus::Focused,
            WindowMinimized::Restored,
            &enabled(),
            Instant::now(),
        );

        assert_eq!(out.toasts, 0);
        assert_eq!(out.system.len(), 0);
        assert_eq!(out.request, ProgramStatusAttentionRequest::NotNeeded);
    }

    #[test]
    fn a_minimised_window_does_not_count_as_looking() {
        let (mut tabs, ids) = window(&[1]);
        publish(&mut tabs, 0, ids[0][0], vec![entry(None, blocked(None), 1)]);

        let out = run(
            &mut tabs,
            WindowFocus::Focused,
            WindowMinimized::Minimized,
            &enabled(),
            Instant::now(),
        );

        assert_eq!(out.toasts, 1);
        assert_eq!(out.request, ProgramStatusAttentionRequest::Requested);
    }

    #[test]
    fn a_pane_of_a_background_tab_is_unwatched() {
        let (mut tabs, ids) = window(&[1, 1]);
        publish(&mut tabs, 1, ids[1][0], vec![entry(None, blocked(None), 1)]);

        let out = run(
            &mut tabs,
            WindowFocus::Focused,
            WindowMinimized::Restored,
            &enabled(),
            Instant::now(),
        );

        assert_eq!(out.toasts, 1);
    }

    #[test]
    fn a_repeat_report_of_the_same_state_does_not_notify_again() {
        let (mut tabs, ids) = window(&[1]);
        let base = Instant::now();
        publish(&mut tabs, 0, ids[0][0], vec![entry(None, blocked(None), 1)]);
        assert_eq!(unfocused(&mut tabs, &enabled(), base).system.len(), 1);

        publish(&mut tabs, 0, ids[0][0], vec![entry(None, blocked(None), 9)]);
        let out = unfocused(&mut tabs, &enabled(), at(base, 60));

        assert_eq!(out.system.len(), 0);
        assert_eq!(out.request, ProgramStatusAttentionRequest::NotNeeded);
    }

    #[test]
    fn blocked_replaces_a_dropped_error_in_one_look() {
        let (mut tabs, ids) = window(&[1]);
        publish(
            &mut tabs,
            0,
            ids[0][0],
            vec![
                entry(Some("e"), ReportedState::Error, 9),
                entry(Some("b"), blocked(None), 1),
            ],
        );

        let out = unfocused(&mut tabs, &enabled(), Instant::now());

        assert_eq!(out.system.len(), 1);
        assert_eq!(out.system[0].summary, "cargo: waiting for you");
    }

    #[test]
    fn disabled_notifications_route_nothing_but_still_request_attention() {
        let (mut tabs, ids) = window(&[1]);
        publish(&mut tabs, 0, ids[0][0], vec![entry(None, blocked(None), 1)]);

        let out = unfocused(
            &mut tabs,
            &NotificationsConfig {
                enabled: false,
                ..NotificationsConfig::default()
            },
            Instant::now(),
        );

        assert_eq!(out.system.len(), 0);
        assert_eq!(out.toasts, 0);
        assert_eq!(out.request, ProgramStatusAttentionRequest::Requested);
    }

    #[test]
    fn attention_off_requests_nothing_but_still_notifies() {
        let (mut tabs, ids) = window(&[1]);
        publish(&mut tabs, 0, ids[0][0], vec![entry(None, blocked(None), 1)]);
        let config = NotificationsConfig {
            program_status_attention: ProgramStatusUrgency::Off,
            ..enabled()
        };

        let out = unfocused(&mut tabs, &config, Instant::now());

        assert_eq!(out.request, ProgramStatusAttentionRequest::NotNeeded);
        assert_eq!(out.system.len(), 1);
    }

    #[test]
    fn the_rate_limit_is_shared_with_the_attention_hint() {
        let (mut tabs, ids) = window(&[1]);
        let base = Instant::now();
        publish(
            &mut tabs,
            0,
            ids[0][0],
            vec![entry(Some("a"), blocked(None), 1)],
        );
        let first = unfocused(&mut tabs, &enabled(), base);
        assert_eq!(first.request, ProgramStatusAttentionRequest::Requested);

        publish(
            &mut tabs,
            0,
            ids[0][0],
            vec![
                entry(Some("a"), blocked(None), 1),
                entry(Some("b"), blocked(None), 2),
            ],
        );
        let second = unfocused(&mut tabs, &enabled(), at(base, 5));

        assert_eq!(second.system.len(), 0);
        assert_eq!(second.request, ProgramStatusAttentionRequest::NotNeeded);
    }

    #[test]
    fn a_done_transition_routes_nothing_by_default() {
        let (mut tabs, ids) = window(&[1]);
        publish(
            &mut tabs,
            0,
            ids[0][0],
            vec![entry(None, ReportedState::Done, 1)],
        );
        assert_eq!(
            enabled().routing_program_done,
            NotificationRouting::Disabled
        );

        let out = unfocused(&mut tabs, &enabled(), Instant::now());

        assert_eq!(out.system.len(), 0);
        assert_eq!(out.toasts, 0);
        assert_eq!(out.request, ProgramStatusAttentionRequest::NotNeeded);
    }

    #[test]
    fn positions_are_one_based_in_tab_and_tree_order() {
        let (mut tabs, ids) = window(&[1, 2]);
        publish(&mut tabs, 1, ids[1][1], vec![entry(None, blocked(None), 1)]);

        let out = unfocused(&mut tabs, &enabled(), Instant::now());

        assert_eq!(out.system.len(), 1);
        assert_eq!(out.system[0].body, "In tab 2, pane 2");
    }

    #[test]
    fn nothing_changed_makes_no_sink_and_no_request() {
        let (mut tabs, ids) = window(&[2]);
        publish(&mut tabs, 0, ids[0][0], vec![entry(None, WORKING, 1)]);
        let base = Instant::now();
        let first = unfocused(&mut tabs, &enabled(), base);
        assert!(!first.sink_made);

        let again = unfocused(&mut tabs, &enabled(), at(base, 60));

        assert!(!again.sink_made);
        assert_eq!(again.request, ProgramStatusAttentionRequest::NotNeeded);
        assert!(!any_pane_changed(&tabs));
    }

    #[test]
    fn a_silent_done_does_not_delay_a_blocked_record_under_the_default_config() {
        let (mut tabs, ids) = window(&[1]);
        let base = Instant::now();
        let config = NotificationsConfig::default();
        assert!(!config.enabled, "the shipped default routes nothing");

        publish(
            &mut tabs,
            0,
            ids[0][0],
            vec![entry(Some("d"), ReportedState::Done, 1)],
        );
        let first = unfocused(&mut tabs, &config, base);
        assert_eq!(first.request, ProgramStatusAttentionRequest::NotNeeded);

        publish(
            &mut tabs,
            0,
            ids[0][0],
            vec![
                entry(Some("d"), ReportedState::Done, 1),
                entry(Some("b"), blocked(None), 2),
            ],
        );
        let second = unfocused(&mut tabs, &config, at(base, 3));

        assert_eq!(second.request, ProgramStatusAttentionRequest::Requested);
    }

    #[test]
    fn a_busy_toast_stack_observes_nothing_and_the_next_pass_still_fires() {
        let (mut tabs, ids) = window(&[1]);
        publish(&mut tabs, 0, ids[0][0], vec![entry(None, blocked(None), 1)]);
        let toasts = RefCell::new(ToastStack::default());
        let (sink, recorder) = PlainSink::recording();
        let base = Instant::now();
        let config = enabled();
        let pass = |tabs: &mut TabManager, when: Instant| {
            let look = refresh_program_status(tabs);
            drain_program_status_attention(
                tabs,
                &look,
                WindowSight {
                    window_id: WindowId::for_test(1),
                    focus: WindowFocus::Unfocused,
                    minimized: WindowMinimized::Restored,
                },
                &config,
                when,
                &toasts,
                || sink.clone(),
            )
        };

        let held = toasts.borrow_mut();
        assert_eq!(
            pass(&mut tabs, base),
            ProgramStatusAttentionRequest::NotNeeded
        );
        drop(held);
        assert!(any_pane_changed(&tabs), "the records were not looked at");
        assert_eq!(recorder.taken().len(), 0);

        assert_eq!(
            pass(&mut tabs, at(base, 1)),
            ProgramStatusAttentionRequest::Requested
        );
        assert_eq!(recorder.taken().len(), 1);
    }

    #[test]
    fn only_a_tab_with_a_changed_pane_is_looked_at() {
        let (mut tabs, ids) = window(&[1, 1]);
        // A pane that has never been looked at counts as changed.
        let _ = unfocused(&mut tabs, &enabled(), Instant::now());
        publish(&mut tabs, 1, ids[1][0], vec![entry(None, blocked(None), 1)]);
        let _look = refresh_program_status(&mut tabs);
        let tab_changed_flags: Vec<bool> = tabs.iter().map(tab_changed).collect();
        assert_eq!(tab_changed_flags, [false, true]);
    }

    #[test]
    fn a_publish_is_not_seen_until_the_next_refresh() {
        let (mut tabs, ids) = window(&[1]);
        let _ = unfocused(&mut tabs, &enabled(), Instant::now());
        assert!(!any_pane_changed(&tabs));

        publish(&mut tabs, 0, ids[0][0], vec![entry(None, blocked(None), 1)]);
        assert!(
            !any_pane_changed(&tabs),
            "the watch reads what was loaded, not the snapshot"
        );

        let _look = refresh_program_status(&mut tabs);
        assert!(any_pane_changed(&tabs));
    }

    #[test]
    fn a_steady_refresh_keeps_the_stored_records_and_their_reference_count() {
        let (mut tabs, ids) = window(&[2]);
        publish(&mut tabs, 0, ids[0][1], vec![entry(None, WORKING, 1)]);
        let _ = refresh_program_status(&mut tabs);

        let held = |tabs: &TabManager| {
            tabs.iter()
                .next()
                .and_then(|tab| tab.pane_tree.find(ids[0][1]))
                .and_then(|pane| pane.view_state.program_status_watch.loaded.clone())
        };
        let before = held(&tabs).expect("the pane was refreshed");
        // The clone just taken counts once; measure around it.
        let count = Arc::strong_count(&before);

        let _ = refresh_program_status(&mut tabs);
        let _ = refresh_program_status(&mut tabs);

        let after = held(&tabs).expect("the pane was refreshed");
        assert!(Arc::ptr_eq(&before, &after));
        assert_eq!(Arc::strong_count(&after), count + 1, "only `after` is new");
    }

    #[test]
    fn a_pane_never_refreshed_has_no_records_and_nothing_unseen() {
        let (mut tabs, _) = window(&[1]);
        let look = refresh_program_status(&mut tabs);
        let fresh = ProgramStatusWatch::default();
        assert_eq!(fresh.records(&look), []);
        assert!(fresh.shared_records(&look).is_none());
        assert!(!fresh.has_unseen());
    }

    #[test]
    fn a_focus_gain_in_the_frame_a_blocked_record_arrives_only_resets() {
        use crate::gui::frame_drain::{AttentionOnFocus, AttentionRequest, FrameAttention};

        let (mut tabs, ids) = window(&[2]);
        publish(&mut tabs, 0, ids[0][1], vec![entry(None, blocked(None), 1)]);

        // The frame sees the focus first; the drain runs with it.
        let out = run(
            &mut tabs,
            WindowFocus::Focused,
            WindowMinimized::Restored,
            &enabled(),
            Instant::now(),
        );
        assert_eq!(
            out.request,
            ProgramStatusAttentionRequest::NotNeeded,
            "a focused, restored window is never asked for attention"
        );

        assert_eq!(
            FrameAttention::decide(WindowFocus::Unfocused, WindowFocus::Focused, out.request),
            FrameAttention {
                reset: AttentionOnFocus::Clear,
                request: AttentionRequest::Nothing,
            }
        );
    }

    #[test]
    fn a_blocked_record_while_unfocused_requests_without_a_reset() {
        use crate::gui::frame_drain::{AttentionOnFocus, AttentionRequest, FrameAttention};

        let (mut tabs, ids) = window(&[1]);
        publish(&mut tabs, 0, ids[0][0], vec![entry(None, blocked(None), 1)]);

        let out = unfocused(&mut tabs, &enabled(), Instant::now());

        assert_eq!(
            FrameAttention::decide(WindowFocus::Unfocused, WindowFocus::Unfocused, out.request),
            FrameAttention {
                reset: AttentionOnFocus::Keep,
                request: AttentionRequest::Informational,
            }
        );
    }

    #[test]
    fn wants_attention_truth_table() {
        let blocked = notice(NoticeState::Blocked(None), None);
        let error = notice(NoticeState::Error, None);
        let done = notice(NoticeState::Done, None);

        assert!(blocked.wants_attention(ProgramStatusUrgency::Blocked));
        assert!(!error.wants_attention(ProgramStatusUrgency::Blocked));
        assert!(!done.wants_attention(ProgramStatusUrgency::Blocked));

        assert!(blocked.wants_attention(ProgramStatusUrgency::BlockedOrError));
        assert!(error.wants_attention(ProgramStatusUrgency::BlockedOrError));
        assert!(!done.wants_attention(ProgramStatusUrgency::BlockedOrError));

        assert!(!blocked.wants_attention(ProgramStatusUrgency::Off));
        assert!(!error.wants_attention(ProgramStatusUrgency::Off));
        assert!(!done.wants_attention(ProgramStatusUrgency::Off));
    }
}
