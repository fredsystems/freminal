// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What became of the panes restored from the last session, and whether the
//! save made as the last window closes may replace the session file.
//!
//! A shell that starts and exits at once (a broken startup file, for example)
//! closes every restored pane, then the window. Saving at that moment would
//! replace the user's whole arrangement with the one pane that closed last.
//! See [`RestoredSession::closing_save`] for exactly when that save is skipped.
//!
//! When some of them go this way and a save does go ahead, the file is copied
//! first; see [`RestoredSession::take_unused_ends`].

use std::collections::HashSet;

use super::pane_exit::ChildInput;
use super::panes::PaneId;

/// Where a layout being opened was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LayoutSource {
    /// The auto-saved session file, which auto-save writes back to.
    LastSession,
    /// Any other layout file; auto-save never writes to it.
    Library,
}

/// Who asked for the panes of a layout being opened. Which file the layout was
/// read from ([`LayoutSource`]) does not say: the session file is also one the
/// user can open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LayoutOpening {
    /// The user opened the layout, from a menu, a list, the command line or
    /// their config.
    Requested,
    /// freminal restored the last session by itself as it started.
    StartupRestore,
}

/// Whether the save made as the last window closes goes ahead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClosingSave {
    /// Save the session.
    Write,
    /// Leave the session file as it is.
    Skip,
}

/// The panes restored from the last session during this run.
#[derive(Debug)]
pub(super) struct RestoredSession {
    /// Whether any pane was restored, and the restored panes whose program has
    /// not ended by itself. A pane the user closed stays in the set for good.
    /// `None` until a pane is restored.
    not_ended: Option<HashSet<PaneId>>,
    /// Whether any pane whose program has ended ever received input.
    input: ChildInput,
    /// The restored panes that no copy of the session file made since holds.
    uncopied: HashSet<PaneId>,
    /// How many of [`Self::uncopied`] ended without input since the last call
    /// to [`Self::take_unused_ends`].
    unused_ends: usize,
}

impl RestoredSession {
    pub(super) fn new() -> Self {
        Self {
            not_ended: None,
            input: ChildInput::Never,
            uncopied: HashSet::new(),
            unused_ends: 0,
        }
    }

    /// Record panes restored from the session file.
    pub(super) fn add_panes(&mut self, panes: impl IntoIterator<Item = PaneId>) {
        for pane in panes {
            self.not_ended.get_or_insert_default().insert(pane);
            self.uncopied.insert(pane);
        }
    }

    /// Record that the program of `pane`, restored or not, ended by itself,
    /// having received `input`. Recording the same pane again changes nothing.
    pub(super) fn note_ended(&mut self, pane: PaneId, input: ChildInput) {
        if let Some(not_ended) = &mut self.not_ended {
            not_ended.remove(&pane);
        }
        let uncopied = self.uncopied.remove(&pane);
        match input {
            ChildInput::Received => self.input = ChildInput::Received,
            ChildInput::Never if uncopied => self.unused_ends += 1,
            ChildInput::Never => {}
        }
    }

    /// Record that the session file was copied, so its copy holds every pane
    /// restored so far. Copying again as they end one by one would only add
    /// copies with fewer panes, and push the complete one out.
    pub(super) fn note_copied(&mut self) {
        self.uncopied.clear();
        self.unused_ends = 0;
    }

    /// How many restored panes that no copy holds ended without input since the
    /// last call.
    ///
    /// The next save leaves these panes out, or saves them without their
    /// folder if they are held open, though the user did not close them.
    pub(super) const fn take_unused_ends(&mut self) -> usize {
        std::mem::replace(&mut self.unused_ends, 0)
    }

    /// Whether to save the session as the last window closes, given the panes
    /// still in it and, for each whose program has ended, its input.
    ///
    /// The save is skipped only when all of these hold:
    ///
    /// - a pane was restored from the session file during this run;
    /// - the program of every restored pane, and of every pane still open,
    ///   ended by itself, rather than the user closing the pane;
    /// - no pane whose program ended ever received input ([`ChildInput`]).
    ///
    /// Skipping wrongly costs the changes since the last timed save. Saving
    /// wrongly costs the session.
    pub(super) fn closing_save(
        &self,
        open: impl IntoIterator<Item = (PaneId, Option<ChildInput>)>,
    ) -> ClosingSave {
        let Some(not_ended) = &self.not_ended else {
            return ClosingSave::Write;
        };
        if self.input == ChildInput::Received {
            return ClosingSave::Write;
        }
        let mut waiting = not_ended.clone();
        for (pane, ended) in open {
            if ended != Some(ChildInput::Never) {
                return ClosingSave::Write;
            }
            waiting.remove(&pane);
        }
        if waiting.is_empty() {
            ClosingSave::Skip
        } else {
            ClosingSave::Write
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::panes::PaneIdGenerator;

    /// Two panes to restore and one opened later.
    fn ids() -> [PaneId; 3] {
        let mut ids = PaneIdGenerator::new(1);
        [ids.next_id(), ids.next_id(), ids.next_id()]
    }

    fn restored(panes: &[PaneId]) -> RestoredSession {
        let mut session = RestoredSession::new();
        session.add_panes(panes.iter().copied());
        session
    }

    #[test]
    fn every_restored_pane_ending_unused_skips_the_save() {
        let [a, b, ..] = ids();
        let mut session = restored(&[a, b]);
        session.note_ended(b, ChildInput::Never);
        session.note_ended(a, ChildInput::Never);
        // The last pane is still in its window as the window closes.
        assert_eq!(
            session.closing_save([(a, Some(ChildInput::Never))]),
            ClosingSave::Skip
        );
    }

    /// A pane held open after its program ended is judged by how it ended,
    /// whether or not its end was recorded yet.
    #[test]
    fn an_open_pane_that_ended_counts_as_ended() {
        let [a, ..] = ids();
        assert_eq!(
            restored(&[a]).closing_save([(a, Some(ChildInput::Never))]),
            ClosingSave::Skip
        );
        assert_eq!(
            restored(&[a]).closing_save([(a, Some(ChildInput::Received))]),
            ClosingSave::Write
        );
    }

    #[test]
    fn only_restored_panes_that_ended_unused_are_counted_and_once() {
        let [a, b, new] = ids();
        let mut session = restored(&[a, b]);
        session.note_ended(a, ChildInput::Never);
        session.note_ended(a, ChildInput::Never);
        session.note_ended(b, ChildInput::Received);
        session.note_ended(new, ChildInput::Never);
        assert_eq!(session.take_unused_ends(), 1);
        assert_eq!(session.take_unused_ends(), 0, "taken");
    }

    #[test]
    fn panes_held_by_a_copy_are_not_counted_until_restored_again() {
        let [a, b, new] = ids();
        let mut session = restored(&[a, b]);
        session.note_copied();
        session.note_ended(a, ChildInput::Never);
        assert_eq!(session.take_unused_ends(), 0);
        session.add_panes([new]);
        session.note_ended(new, ChildInput::Never);
        assert_eq!(session.take_unused_ends(), 1);
    }

    #[test]
    fn a_run_that_restored_nothing_always_saves() {
        let [a, ..] = ids();
        let mut session = restored(&[]);
        session.note_ended(a, ChildInput::Never);
        assert_eq!(
            session.closing_save([(a, Some(ChildInput::Never))]),
            ClosingSave::Write
        );
    }

    #[test]
    fn a_pane_that_received_input_saves() {
        let [a, b, new] = ids();
        for used in [a, b, new] {
            let mut session = restored(&[a, b]);
            for pane in [a, b, new] {
                let input = if pane == used {
                    ChildInput::Received
                } else {
                    ChildInput::Never
                };
                session.note_ended(pane, input);
            }
            assert_eq!(session.closing_save([]), ClosingSave::Write, "{used:?}");
        }
    }

    #[test]
    fn a_restored_pane_the_user_closed_saves() {
        let [a, b, ..] = ids();
        let mut session = restored(&[a, b]);
        session.note_ended(a, ChildInput::Never);
        assert_eq!(
            session.closing_save([(a, Some(ChildInput::Never))]),
            ClosingSave::Write
        );
    }

    #[test]
    fn a_pane_still_running_as_the_window_closes_saves() {
        let [a, _, new] = ids();
        let mut session = restored(&[a]);
        session.note_ended(a, ChildInput::Never);
        assert_eq!(session.closing_save([(new, None)]), ClosingSave::Write);
        assert_eq!(restored(&[a]).closing_save([(a, None)]), ClosingSave::Write);
    }
}
