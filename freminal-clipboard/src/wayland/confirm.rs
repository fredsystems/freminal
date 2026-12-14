//! Confirmation that the compositor accepted a copy, as a pure state machine.
//!
//! A compositor may drop a `set_selection` request silently: Mutter ignores
//! one whose serial is older than its latest input event, and sends the
//! requesting client nothing, not even `cancelled`. The guest would then keep
//! a local copy, and answer pastes from it, for a selection it does not own.
//!
//! Requests on a connection are handled in order, and compositors announce an
//! accepted selection to the setter's data devices before they answer a
//! `wl_display.sync` sent after the request (wlroots does, verified live on
//! sway). That ordering is how compositors behave, not something the protocol
//! writes down. Relying on it, a sync that completes with no `selection`
//! event for that seat and kind means the request was rejected.
//!
//! A `selection` event the compositor sent before it handled the request, but
//! that the guest had not yet dispatched, would look like the answer. A second
//! sync sent just before the request is a barrier against that: an event
//! sent before the compositor handled the request arrives before the
//! barrier's completion, and only an event after it can be the answer. This
//! module holds the bookkeeping for the barrier and the confirming sync and
//! nothing else: it is keyed by an opaque seat id and fed plain values, so it
//! holds no Wayland object and is tested without a display.
//!
//! Two cases are not decidable, and in both the copy is kept. The compositor
//! sends no selection to a client whose keyboard has left, so a keyboard leave
//! before the confirming sync makes the missing event mean nothing. And a
//! missing event is evidence only from a data device that has been seen to
//! receive selection events at all: on a compositor that never announced one
//! to this device (the ordering above is verified on sway only), every copy
//! would otherwise be judged rejected and the clipboard would stop working.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::SelectionKind;

/// Identifies one copy's confirmation, so a sync that answers an older copy
/// is told apart from the one that answers the newest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Generation(u64);

/// What is known about a copy still waiting for its confirming sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingState {
    /// The barrier sync has not completed: a `selection` event now predates
    /// the request and says nothing about it.
    BeforeBarrier,
    /// The barrier completed and nothing has been seen since: a `selection`
    /// event now answers the request.
    Listening,
    /// A `selection` event for the seat and kind arrived while listening.
    Accepted,
    /// The seat's keyboard left, so a missing event proves nothing.
    Inconclusive,
}

/// One copy awaiting its confirming sync.
#[derive(Debug, Clone, Copy)]
struct Pending {
    generation: Generation,
    state: PendingState,
}

/// What a completed confirming sync says about the copy it was issued for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The compositor announced the selection: the copy is ours.
    Accepted,
    /// The sync completed with no selection event after the request: the
    /// compositor dropped it and the copy must be released.
    Rejected,
    /// The keyboard left in the meantime, or the barrier never completed
    /// first; nothing can be concluded and the copy is kept.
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
    /// Seats whose clipboard data device has received a `selection` event.
    clipboard_heard: HashSet<Seat>,
    /// Seats whose primary-selection device has received a `selection` event.
    primary_heard: HashSet<Seat>,
}

impl<Seat> Default for PendingConfirmations<Seat> {
    fn default() -> Self {
        Self {
            next: 0,
            clipboard: HashMap::new(),
            primary: HashMap::new(),
            clipboard_heard: HashSet::new(),
            primary_heard: HashSet::new(),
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

    const fn heard_mut(&mut self, kind: SelectionKind) -> &mut HashSet<Seat> {
        match kind {
            SelectionKind::Clipboard => &mut self.clipboard_heard,
            SelectionKind::Primary => &mut self.primary_heard,
        }
    }

    /// The data device of `kind` on `seat` received a `selection` event, with
    /// or without an offer. From then on a missing answer to a copy on that
    /// device is evidence of a rejection.
    pub fn selection_heard(&mut self, seat: Seat, kind: SelectionKind) {
        self.heard_mut(kind).insert(seat);
    }

    /// A copy of `kind` is about to be requested on `seat`. Starts its
    /// confirmation, replacing any older one for the same seat and kind: the
    /// older copy is gone, so its syncs are [`Verdict::Stale`] when they
    /// complete. The barrier sync is sent after this and before the request.
    pub fn copied(&mut self, seat: Seat, kind: SelectionKind) -> Generation {
        let generation = Generation(self.next);
        self.next = self.next.wrapping_add(1);
        self.slot_mut(kind).insert(
            seat,
            Pending {
                generation,
                state: PendingState::BeforeBarrier,
            },
        );
        generation
    }

    /// The barrier sync of `generation` completed: every event the compositor
    /// sent before it handled the request has been seen, so a `selection`
    /// event from now on can be its answer. A barrier of any other generation
    /// is ignored; it belongs to a copy that was replaced.
    pub fn barrier_done(&mut self, seat: Seat, kind: SelectionKind, generation: Generation) {
        if let Some(pending) = self.slot_mut(kind).get_mut(&seat)
            && pending.generation == generation
            && pending.state == PendingState::BeforeBarrier
        {
            pending.state = PendingState::Listening;
        }
    }

    /// The compositor announced a selection of `kind` on `seat`. A copy of
    /// that seat and kind that is listening is accepted; before its barrier
    /// the event predates the request and is ignored.
    pub fn selection_seen(&mut self, seat: Seat, kind: SelectionKind) {
        self.selection_heard(seat, kind);
        if let Some(pending) = self.slot_mut(kind).get_mut(&seat)
            && pending.state == PendingState::Listening
        {
            pending.state = PendingState::Accepted;
        }
    }

    /// The keyboard of `seat` left. Every copy of that seat still undecided
    /// becomes inconclusive; one already accepted stays accepted.
    pub fn keyboard_left(&mut self, seat: Seat) {
        for slot in [&mut self.clipboard, &mut self.primary] {
            if let Some(pending) = slot.get_mut(&seat)
                && matches!(
                    pending.state,
                    PendingState::BeforeBarrier | PendingState::Listening
                )
            {
                pending.state = PendingState::Inconclusive;
            }
        }
    }

    /// The confirming sync issued for `generation` completed. Removes the
    /// confirmation and says what it concluded; a generation that is not the
    /// one pending (or none pending) is [`Verdict::Stale`] and changes
    /// nothing. A sync completing before its own barrier cannot happen when
    /// requests are answered in order; if it does, nothing is concluded. A
    /// missing answer rejects only on a device that has received a selection
    /// event before; otherwise it is [`Verdict::Inconclusive`].
    pub fn sync_done(
        &mut self,
        seat: Seat,
        kind: SelectionKind,
        generation: Generation,
    ) -> Verdict {
        let heard = self.heard_mut(kind).contains(&seat);
        let slot = self.slot_mut(kind);
        match slot.get(&seat) {
            Some(pending) if pending.generation == generation => {}
            _ => return Verdict::Stale,
        }
        match slot.remove(&seat).map(|pending| pending.state) {
            Some(PendingState::Accepted) => Verdict::Accepted,
            Some(PendingState::Listening) if heard => Verdict::Rejected,
            // Without a selection event ever heard on this device, a missing
            // answer while listening proves nothing either.
            Some(
                PendingState::Listening | PendingState::BeforeBarrier | PendingState::Inconclusive,
            ) => Verdict::Inconclusive,
            None => Verdict::Stale,
        }
    }

    /// `seat` or its keyboard went away: its confirmations are dropped, and
    /// their syncs, when they complete, are [`Verdict::Stale`].
    pub fn forget_seat(&mut self, seat: Seat) {
        self.clipboard.remove(&seat);
        self.primary.remove(&seat);
        self.clipboard_heard.remove(&seat);
        self.primary_heard.remove(&seat);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIP: SelectionKind = SelectionKind::Clipboard;
    const PRIM: SelectionKind = SelectionKind::Primary;

    /// Seat ids are opaque to the machine; plain integers stand in for them.
    type Confirmations = PendingConfirmations<u8>;

    /// A copy whose barrier has completed, so it is listening, on a device
    /// that has already received a selection event (an empty one, as a
    /// compositor sends on keyboard focus), so a missing answer is evidence.
    fn listening(pending: &mut Confirmations, seat: u8, kind: SelectionKind) -> Generation {
        pending.selection_heard(seat, kind);
        let generation = pending.copied(seat, kind);
        pending.barrier_done(seat, kind, generation);
        generation
    }

    #[test]
    fn a_selection_event_between_barrier_and_sync_accepts_the_copy() {
        let mut pending = Confirmations::default();
        let generation = listening(&mut pending, 1, CLIP);
        pending.selection_seen(1, CLIP);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Accepted);
    }

    #[test]
    fn no_selection_event_after_the_barrier_rejects_the_copy() {
        let mut pending = Confirmations::default();
        let generation = listening(&mut pending, 1, CLIP);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Rejected);
    }

    #[test]
    fn a_device_that_never_heard_a_selection_keeps_the_copy() {
        let mut pending = Confirmations::default();
        let generation = pending.copied(1, CLIP);
        pending.barrier_done(1, CLIP, generation);
        assert_eq!(
            pending.sync_done(1, CLIP, generation),
            Verdict::Inconclusive
        );
    }

    #[test]
    fn hearing_one_kind_is_not_evidence_for_the_other() {
        let mut pending = Confirmations::default();
        pending.selection_heard(1, PRIM);
        let generation = pending.copied(1, CLIP);
        pending.barrier_done(1, CLIP, generation);
        assert_eq!(
            pending.sync_done(1, CLIP, generation),
            Verdict::Inconclusive
        );
    }

    #[test]
    fn forgetting_a_seat_forgets_that_it_heard_selections() {
        let mut pending = Confirmations::default();
        pending.selection_heard(1, CLIP);
        pending.forget_seat(1);
        let generation = pending.copied(1, CLIP);
        pending.barrier_done(1, CLIP, generation);
        assert_eq!(
            pending.sync_done(1, CLIP, generation),
            Verdict::Inconclusive
        );
    }

    #[test]
    fn a_selection_event_before_the_barrier_does_not_accept() {
        let mut pending = Confirmations::default();
        let generation = pending.copied(1, CLIP);
        // An older selection, sent before the compositor handled the request.
        pending.selection_seen(1, CLIP);
        pending.barrier_done(1, CLIP, generation);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Rejected);
    }

    #[test]
    fn a_sync_before_its_barrier_is_inconclusive() {
        let mut pending = Confirmations::default();
        let generation = pending.copied(1, CLIP);
        assert_eq!(
            pending.sync_done(1, CLIP, generation),
            Verdict::Inconclusive
        );
    }

    #[test]
    fn a_stale_barrier_does_not_open_listening_for_a_newer_copy() {
        let mut pending = Confirmations::default();
        let older = pending.copied(1, CLIP);
        let newer = pending.copied(1, CLIP);
        pending.barrier_done(1, CLIP, older);
        // The newer copy is still before its own barrier, so this event is
        // not its answer.
        pending.selection_seen(1, CLIP);
        pending.barrier_done(1, CLIP, newer);
        assert_eq!(pending.sync_done(1, CLIP, newer), Verdict::Rejected);
    }

    #[test]
    fn a_keyboard_leave_before_the_barrier_is_inconclusive() {
        let mut pending = Confirmations::default();
        let generation = pending.copied(1, CLIP);
        pending.keyboard_left(1);
        pending.barrier_done(1, CLIP, generation);
        pending.selection_seen(1, CLIP);
        assert_eq!(
            pending.sync_done(1, CLIP, generation),
            Verdict::Inconclusive
        );
    }

    #[test]
    fn a_keyboard_leave_while_listening_is_inconclusive() {
        let mut pending = Confirmations::default();
        let generation = listening(&mut pending, 1, CLIP);
        pending.keyboard_left(1);
        assert_eq!(
            pending.sync_done(1, CLIP, generation),
            Verdict::Inconclusive
        );
    }

    #[test]
    fn a_keyboard_leave_after_acceptance_keeps_the_acceptance() {
        let mut pending = Confirmations::default();
        let generation = listening(&mut pending, 1, CLIP);
        pending.selection_seen(1, CLIP);
        pending.keyboard_left(1);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Accepted);
    }

    #[test]
    fn a_stale_sync_after_a_newer_copy_changes_nothing() {
        let mut pending = Confirmations::default();
        let older = listening(&mut pending, 1, CLIP);
        let newer = listening(&mut pending, 1, CLIP);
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
        listening(&mut pending, 1, CLIP);
        pending.selection_seen(1, CLIP);
        let newer = listening(&mut pending, 1, CLIP);
        assert_eq!(pending.sync_done(1, CLIP, newer), Verdict::Rejected);
    }

    #[test]
    fn a_sync_is_answered_once() {
        let mut pending = Confirmations::default();
        let generation = listening(&mut pending, 1, CLIP);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Rejected);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Stale);
    }

    #[test]
    fn a_sync_with_nothing_pending_is_stale() {
        let mut pending = Confirmations::default();
        let generation = listening(&mut pending, 1, CLIP);
        pending.forget_seat(1);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Stale);
        let other = listening(&mut pending, 2, CLIP);
        assert_eq!(pending.sync_done(3, CLIP, other), Verdict::Stale);
    }

    #[test]
    fn kinds_are_confirmed_independently() {
        let mut pending = Confirmations::default();
        let clipboard = listening(&mut pending, 1, CLIP);
        let primary = listening(&mut pending, 1, PRIM);
        pending.selection_seen(1, PRIM);
        assert_eq!(pending.sync_done(1, CLIP, clipboard), Verdict::Rejected);
        assert_eq!(pending.sync_done(1, PRIM, primary), Verdict::Accepted);
    }

    #[test]
    fn a_selection_event_for_the_other_kind_does_not_accept() {
        let mut pending = Confirmations::default();
        let generation = listening(&mut pending, 1, CLIP);
        pending.selection_seen(1, PRIM);
        assert_eq!(pending.sync_done(1, CLIP, generation), Verdict::Rejected);
    }

    #[test]
    fn seats_are_confirmed_independently() {
        let mut pending = Confirmations::default();
        let one = listening(&mut pending, 1, CLIP);
        let two = listening(&mut pending, 2, CLIP);
        pending.selection_seen(2, CLIP);
        pending.keyboard_left(1);
        assert_eq!(pending.sync_done(1, CLIP, one), Verdict::Inconclusive);
        assert_eq!(pending.sync_done(2, CLIP, two), Verdict::Accepted);
    }

    #[test]
    fn a_keyboard_leave_covers_both_kinds_of_that_seat() {
        let mut pending = Confirmations::default();
        let clipboard = listening(&mut pending, 1, CLIP);
        let primary = listening(&mut pending, 1, PRIM);
        pending.keyboard_left(1);
        assert_eq!(pending.sync_done(1, CLIP, clipboard), Verdict::Inconclusive);
        assert_eq!(pending.sync_done(1, PRIM, primary), Verdict::Inconclusive);
    }

    #[test]
    fn forgetting_a_seat_drops_both_kinds_and_leaves_other_seats() {
        let mut pending = Confirmations::default();
        let clipboard = listening(&mut pending, 1, CLIP);
        let primary = listening(&mut pending, 1, PRIM);
        let other = listening(&mut pending, 2, CLIP);
        pending.forget_seat(1);
        assert_eq!(pending.sync_done(1, CLIP, clipboard), Verdict::Stale);
        assert_eq!(pending.sync_done(1, PRIM, primary), Verdict::Stale);
        assert_eq!(pending.sync_done(2, CLIP, other), Verdict::Rejected);
    }
}
