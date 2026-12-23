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
//! The text of a record is written by whatever program runs in the terminal,
//! so it is sanitised before it is stored in a notice and cut to a bounded
//! length.

use std::sync::Arc;
use std::time::{Duration, Instant};

use freminal_common::buffer_states::program_status::{BlockedKind, ProgramStatusId, ReportedState};
use freminal_common::buffer_states::unicode_cells::graphemes;
use freminal_common::config::ProgramStatusUrgency;
use freminal_terminal_emulator::snapshot::ProgramStatusEntry;

use crate::gui::program_status_badge::sanitize_for_display;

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
        match setting {
            ProgramStatusUrgency::Off => false,
            ProgramStatusUrgency::Blocked => matches!(self.state, NoticeState::Blocked(_)),
            ProgramStatusUrgency::BlockedOrError => {
                matches!(self.state, NoticeState::Blocked(_) | NoticeState::Error)
            }
        }
    }
}

/// Tracks one pane's program-status records between looks and decides when a
/// change deserves a notice.
#[derive(Debug, Default)]
pub struct ProgramStatusWatch {
    last: Option<Arc<[ProgramStatusEntry]>>,
    seen: Vec<(Option<ProgramStatusId>, StateClass)>,
    last_fire: Option<Instant>,
}

impl ProgramStatusWatch {
    /// Look at the pane's current records.
    ///
    /// Returns the notice to raise, if any. Transitions seen while the pane is
    /// `Watched` are consumed without a notice, and a transition dropped by the
    /// rate limit is not replayed.
    pub fn observe(
        &mut self,
        entries: &Arc<[ProgramStatusEntry]>,
        attention: PaneAttention,
        now: Instant,
    ) -> Option<ProgramStatusNotice> {
        if self
            .last
            .as_ref()
            .is_some_and(|last| Arc::ptr_eq(last, entries))
        {
            return None;
        }
        self.last = Some(Arc::clone(entries));

        let current: Vec<(Option<ProgramStatusId>, StateClass)> = entries
            .iter()
            .map(|entry| (entry.id.clone(), StateClass::of(entry.state)))
            .collect();

        // The best transition: highest rank, then the newest report.
        let mut best: Option<(u8, u64, &ProgramStatusEntry)> = None;
        for (entry, (id, class)) in entries.iter().zip(&current) {
            let Some(rank) = class.rank() else { continue };
            let previous = self
                .seen
                .iter()
                .find(|(seen_id, _)| seen_id == id)
                .map(|(_, seen_class)| *seen_class);
            if previous == Some(*class) {
                continue;
            }
            let better = best.is_none_or(|(best_rank, best_updated, _)| {
                (rank, entry.updated) > (best_rank, best_updated)
            });
            if better {
                best = Some((rank, entry.updated, entry));
            }
        }

        self.seen = current;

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

    #[test]
    fn first_look_with_blocked_record_fires() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let notice = watch.observe(
            &records(vec![entry(None, blocked(None), 1)]),
            PaneAttention::Unwatched,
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
            base,
        );
        let notice = watch.observe(
            &records(vec![entry(None, blocked(Some(BlockedKind::Permission)), 2)]),
            PaneAttention::Unwatched,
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
                    base,
                )
                .is_none()
        );
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, blocked(None), 2)]),
                    PaneAttention::Unwatched,
                    at(base, 1),
                )
                .is_some()
        );
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, WORKING, 3)]),
                    PaneAttention::Unwatched,
                    at(base, 20),
                )
                .is_none()
        );
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, blocked(None), 4)]),
                    PaneAttention::Unwatched,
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
                base,
            );
            assert_eq!(notice.map(|n| n.state), Some(expected));

            let mut working = ProgramStatusWatch::default();
            let _ = working.observe(
                &records(vec![entry(None, WORKING, 1)]),
                PaneAttention::Unwatched,
                base,
            );
            let notice = working.observe(
                &records(vec![entry(None, state, 2)]),
                PaneAttention::Unwatched,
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
                    base,
                )
                .is_some()
        );
        assert!(
            watch
                .observe(&records(vec![]), PaneAttention::Unwatched, at(base, 20))
                .is_none()
        );
        assert!(
            watch
                .observe(
                    &records(vec![entry(None, ReportedState::Done, 2)]),
                    PaneAttention::Unwatched,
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
        assert!(watch.observe(&same, PaneAttention::Watched, base).is_none());
        let copy = records(vec![entry(None, blocked(None), 1)]);
        assert!(
            watch
                .observe(&copy, PaneAttention::Unwatched, at(base, 60))
                .is_none()
        );
    }

    #[test]
    fn same_arc_returns_none() {
        let base = Instant::now();
        let mut watch = ProgramStatusWatch::default();
        let list = records(vec![entry(None, blocked(None), 1)]);
        assert!(watch.observe(&list, PaneAttention::Watched, base).is_none());
        // Even if the pane is now unwatched, the same Arc is not looked at.
        assert!(
            watch
                .observe(&list, PaneAttention::Unwatched, at(base, 60))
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
                .observe(&both(), PaneAttention::Unwatched, at(base, 1))
                .is_none()
        );
        assert!(
            watch
                .observe(&both(), PaneAttention::Unwatched, at(base, 60))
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
