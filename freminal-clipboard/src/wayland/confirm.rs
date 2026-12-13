//! Confirmation that the compositor accepted a copy, as a pure state machine.
//!
//! A compositor may drop a `set_selection` request silently: Mutter ignores
//! one whose serial is older than its latest input event, and sends the
//! requesting client nothing, not even `cancelled`. The guest would then keep
//! a local copy, and answer pastes from it, for a selection it does not own.
//!
//! Requests on a connection are handled in order, and when the compositor
//! accepts a selection it announces it to the requesting client's data devices
//! before it reaches a `wl_display.sync` sent after the request. So a sync
//! that completes with no `selection` event for that seat and kind means the
//! request was rejected. This module holds the bookkeeping for that and
//! nothing else: it is keyed by an opaque seat id and fed plain values, so it
//! holds no Wayland object and is tested without a display.
//!
//! One case is not decidable. The compositor sends no selection to a client
//! whose keyboard has left, so a keyboard leave inside the window makes the
//! missing event mean nothing, and the copy is kept.

use std::collections::HashMap;
use std::hash::Hash;

use crate::SelectionKind;

/// Identifies one copy's confirmation, so a sync that answers an older copy
/// is told apart from the one that answers the newest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Generation(u64);

/// What is known about a copy still waiting for its sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingState {
    /// Neither a `selection` event nor a keyboard leave has been seen.
    Awaiting,
    /// A `selection` event for the seat and kind arrived: accepted.
    Accepted,
    /// The seat's keyboard left, so a missing event proves nothing.
    Inconclusive,
}

/// One copy awaiting its sync.
#[derive(Debug, Clone, Copy)]
struct Pending {
    generation: Generation,
    state: PendingState,
}

/// What a completed sync says about the copy it was issued for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The compositor announced the selection: the copy is ours.
    Accepted,
    /// The sync completed with no selection event: the compositor dropped the
    /// request and the copy must be released.
    Rejected,
    /// The keyboard left in the meantime; nothing can be concluded and the
    /// copy is kept.
    Inconclusive,
    /// A newer copy replaced this one, the seat is gone, or the sync was
    /// already answered. Nothing changes.
    Stale,
}

/// The copies awaiting confirmation: at most one per seat and kind.
pub struct PendingConfirmations<Seat> {
    next: u64,
    clipboard: HashMap<Seat, Pending>,
    primary: HashMap<Seat, Pending>,
}

impl<Seat> Default for PendingConfirmations<Seat> {
    fn default() -> Self {
        Self {
            next: 0,
            clipboard: HashMap::new(),
            primary: HashMap::new(),
        }
    }
}

impl<Seat: Copy + Eq + Hash> PendingConfirmations<Seat> {
    const fn slot_mut(&mut self, kind: SelectionKind) -> &mut HashMap<Seat, Pending> {
        match kind {
            SelectionKind::Clipboard => &mut self.clipboard,
            SelectionKind::Primary => &mut self.primary,
        }
    }

    /// A copy of `kind` was requested on `seat`. Starts its confirmation,
    /// replacing any older one for the same seat and kind: the older copy is
    /// gone, so its sync is [`Verdict::Stale`] when it completes.
    pub fn copied(&mut self, seat: Seat, kind: SelectionKind) -> Generation {
        let generation = Generation(self.next);
        self.next = self.next.wrapping_add(1);
        self.slot_mut(kind).insert(
            seat,
            Pending {
                generation,
                state: PendingState::Awaiting,
            },
        );
        generation
    }

    /// The compositor announced a selection of `kind` on `seat`. A copy
    /// waiting for that seat and kind is accepted.
    pub fn selection_seen(&mut self, seat: Seat, kind: SelectionKind) {
        if let Some(pending) = self.slot_mut(kind).get_mut(&seat) {
            pending.state = PendingState::Accepted;
        }
    }

    /// The keyboard of `seat` left. Every copy of that seat still undecided
    /// becomes inconclusive; one already accepted stays accepted.
    pub fn keyboard_left(&mut self, seat: Seat) {
        for slot in [&mut self.clipboard, &mut self.primary] {
            if let Some(pending) = slot.get_mut(&seat)
                && pending.state == PendingState::Awaiting
            {
                pending.state = PendingState::Inconclusive;
            }
        }
    }

    /// The sync issued for `generation` completed. Removes the confirmation
    /// and says what it concluded; a generation that is not the one pending
    /// (or none pending) is [`Verdict::Stale`] and changes nothing.
    pub fn sync_done(
        &mut self,
        seat: Seat,
        kind: SelectionKind,
        generation: Generation,
    ) -> Verdict {
        let slot = self.slot_mut(kind);
        match slot.get(&seat) {
            Some(pending) if pending.generation == generation => {}
            _ => return Verdict::Stale,
        }
        match slot.remove(&seat).map(|pending| pending.state) {
            Some(PendingState::Accepted) => Verdict::Accepted,
            Some(PendingState::Awaiting) => Verdict::Rejected,
            Some(PendingState::Inconclusive) => Verdict::Inconclusive,
            None => Verdict::Stale,
        }
    }

    /// `seat` or its keyboard went away: its confirmations are dropped, and
    /// their syncs, when they complete, are [`Verdict::Stale`].
    pub fn forget_seat(&mut self, seat: Seat) {
        self.clipboard.remove(&seat);
        self.primary.remove(&seat);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIP: SelectionKind = SelectionKind::Clipboard;
    const PRIM: SelectionKind = SelectionKind::Primary;

    /// Seat ids are opaque to the machine; plain integers stand in for them.
    type Confirmations = PendingConfirmations<u8>;

    #[test]
    fn a_selection_event_before_the_sync_accepts_the_copy() {
        let mut pending = Confirmations::default();
        let generation = pending.copied(1, CLIP);
        pending.selection_seen(1, CLIP);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Accepted);
    }

    #[test]
    fn no_selection_event_before_the_sync_rejects_the_copy() {
        let mut pending = Confirmations::default();
        let generation = pending.copied(1, CLIP);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Rejected);
    }

    #[test]
    fn a_keyboard_leave_in_the_window_is_inconclusive() {
        let mut pending = Confirmations::default();
        let generation = pending.copied(1, CLIP);
        pending.keyboard_left(1);
        assert_eq!(
            pending.sync_done(1, CLIP, generation),
            Verdict::Inconclusive
        );
    }

    #[test]
    fn a_selection_event_wins_over_a_keyboard_leave_in_either_order() {
        let mut pending = Confirmations::default();
        let before = pending.copied(1, CLIP);
        pending.selection_seen(1, CLIP);
        pending.keyboard_left(1);
        assert_eq!(pending.sync_done(1, CLIP, before), Verdict::Accepted);

        let after = pending.copied(1, CLIP);
        pending.keyboard_left(1);
        pending.selection_seen(1, CLIP);
        assert_eq!(pending.sync_done(1, CLIP, after), Verdict::Accepted);
    }

    #[test]
    fn a_stale_sync_after_a_newer_copy_changes_nothing() {
        let mut pending = Confirmations::default();
        let older = pending.copied(1, CLIP);
        let newer = pending.copied(1, CLIP);
        assert_ne!(older, newer);
        // The older sync completes first and is ignored, even though no
        // selection event was seen: it must not reject the newer copy.
        assert_eq!(pending.sync_done(1, CLIP, older), Verdict::Stale);
        // The newer copy is still pending and decidable.
        pending.selection_seen(1, CLIP);
        assert_eq!(pending.sync_done(1, CLIP, newer), Verdict::Accepted);
    }

    #[test]
    fn a_newer_copy_starts_undecided_whatever_the_older_one_saw() {
        let mut pending = Confirmations::default();
        pending.copied(1, CLIP);
        pending.selection_seen(1, CLIP);
        let newer = pending.copied(1, CLIP);
        assert_eq!(pending.sync_done(1, CLIP, newer), Verdict::Rejected);
    }

    #[test]
    fn a_sync_is_answered_once() {
        let mut pending = Confirmations::default();
        let generation = pending.copied(1, CLIP);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Rejected);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Stale);
    }

    #[test]
    fn a_sync_with_nothing_pending_is_stale() {
        let mut pending = Confirmations::default();
        let generation = pending.copied(1, CLIP);
        pending.forget_seat(1);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Stale);
        let other = pending.copied(2, CLIP);
        assert_eq!(pending.sync_done(3, CLIP, other), Verdict::Stale);
    }

    #[test]
    fn kinds_are_confirmed_independently() {
        let mut pending = Confirmations::default();
        let clipboard = pending.copied(1, CLIP);
        let primary = pending.copied(1, PRIM);
        pending.selection_seen(1, PRIM);
        assert_eq!(pending.sync_done(1, CLIP, clipboard), Verdict::Rejected);
        assert_eq!(pending.sync_done(1, PRIM, primary), Verdict::Accepted);
    }

    #[test]
    fn a_selection_event_for_the_other_kind_does_not_accept() {
        let mut pending = Confirmations::default();
        let generation = pending.copied(1, CLIP);
        pending.selection_seen(1, PRIM);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Rejected);
    }

    #[test]
    fn seats_are_confirmed_independently() {
        let mut pending = Confirmations::default();
        let one = pending.copied(1, CLIP);
        let two = pending.copied(2, CLIP);
        pending.selection_seen(2, CLIP);
        pending.keyboard_left(1);
        assert_eq!(pending.sync_done(1, CLIP, one), Verdict::Inconclusive);
        assert_eq!(pending.sync_done(2, CLIP, two), Verdict::Accepted);
    }

    #[test]
    fn a_keyboard_leave_covers_both_kinds_of_that_seat() {
        let mut pending = Confirmations::default();
        let clipboard = pending.copied(1, CLIP);
        let primary = pending.copied(1, PRIM);
        pending.keyboard_left(1);
        assert_eq!(pending.sync_done(1, CLIP, clipboard), Verdict::Inconclusive);
        assert_eq!(pending.sync_done(1, PRIM, primary), Verdict::Inconclusive);
    }

    #[test]
    fn forgetting_a_seat_drops_both_kinds_and_leaves_other_seats() {
        let mut pending = Confirmations::default();
        let clipboard = pending.copied(1, CLIP);
        let primary = pending.copied(1, PRIM);
        let other = pending.copied(2, CLIP);
        pending.forget_seat(1);
        assert_eq!(pending.sync_done(1, CLIP, clipboard), Verdict::Stale);
        assert_eq!(pending.sync_done(1, PRIM, primary), Verdict::Stale);
        assert_eq!(pending.sync_done(2, CLIP, other), Verdict::Rejected);
    }
}
