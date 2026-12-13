//! Keyboard focus and input-serial tracking, as a pure state machine.
//!
//! A compositor accepts a new selection only when it carries the serial of a
//! recent input event and the client holds keyboard focus. This module keeps
//! that bookkeeping and nothing else. It is keyed by an opaque seat id and
//! fed plain values, so it holds no Wayland object and is tested without a
//! display. It also decides which seat a read goes to, since that is the same
//! question of which seat counts right now.

use std::collections::HashMap;
use std::hash::Hash;

use crate::ClipboardError;

/// Whether a seat's keyboard currently has the application's focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum FocusState {
    /// The keyboard is focused on one of the application's surfaces.
    Focused,
    /// The keyboard is focused elsewhere, or the seat has no keyboard.
    #[default]
    Unfocused,
}

/// What is known about one seat.
#[derive(Debug, Clone, Copy, Default)]
struct SeatRecord {
    focus: FocusState,
    /// The serial of the latest keyboard enter, key, modifiers or button
    /// event, or `None` before the first such event.
    serial: Option<u32>,
}

/// Per-seat focus and serial records, plus which seat saw input last.
#[derive(Debug)]
pub struct SeatTracker<Id> {
    seats: HashMap<Id, SeatRecord>,
    /// The seat that most recently produced a serial-carrying event.
    latest: Option<Id>,
}

impl<Id> Default for SeatTracker<Id> {
    fn default() -> Self {
        Self {
            seats: HashMap::new(),
            latest: None,
        }
    }
}

impl<Id: Clone + Eq + Hash> SeatTracker<Id> {
    /// Starts tracking `seat`. Does nothing if it is already tracked.
    pub fn add_seat(&mut self, seat: Id) {
        self.seats.entry(seat).or_default();
    }

    /// Stops tracking `seat`, forgetting any serial it supplied.
    pub fn remove_seat(&mut self, seat: &Id) {
        self.seats.remove(seat);
        if self.latest.as_ref() == Some(seat) {
            self.latest = None;
        }
    }

    /// The seat's keyboard entered one of our surfaces.
    ///
    /// The enter serial is recorded and the seat becomes the latest one, so a
    /// copy made before any key press still has a serial to use.
    pub fn keyboard_entered(&mut self, seat: &Id, serial: u32) {
        let Some(record) = self.seats.get_mut(seat) else {
            return;
        };
        record.focus = FocusState::Focused;
        record.serial = Some(serial);
        self.latest = Some(seat.clone());
    }

    /// The seat's keyboard left our surfaces, or the seat lost its keyboard.
    pub fn keyboard_left(&mut self, seat: &Id) {
        if let Some(record) = self.seats.get_mut(seat) {
            record.focus = FocusState::Unfocused;
        }
    }

    /// The seat delivered a key, modifiers or button event carrying `serial`.
    pub fn input(&mut self, seat: &Id, serial: u32) {
        let Some(record) = self.seats.get_mut(seat) else {
            return;
        };
        record.serial = Some(serial);
        self.latest = Some(seat.clone());
    }

    /// Decides whether a copy may be made now, and with what.
    ///
    /// Returns the seat to create the data device selection on and the serial
    /// to present with it.
    ///
    /// # Errors
    ///
    /// [`ClipboardError::NoSerial`] when no seat has produced a serial yet,
    /// or the latest seat's keyboard no longer has focus: the compositor
    /// would refuse the selection either way.
    pub fn copy_authority(&self) -> Result<(Id, u32), ClipboardError> {
        let seat = self.latest.as_ref().ok_or(ClipboardError::NoSerial)?;
        let record = self.seats.get(seat).ok_or(ClipboardError::NoSerial)?;
        match (record.focus, record.serial) {
            (FocusState::Focused, Some(serial)) => Ok((seat.clone(), serial)),
            _ => Err(ClipboardError::NoSerial),
        }
    }
}

/// The seat a read of one selection kind goes to.
///
/// `authority` is the seat that may copy now, if any: the seat whose keyboard
/// holds the application's focus, which is the one the user is working on. It
/// is the reading seat even when it has no selection of the kind, because a
/// focused seat's empty selection is the real state of the clipboard and must
/// not be answered from a seat the user is not using. `holders` are the seats
/// that have something for the kind (an owned copy or an offer). With no
/// authority seat (no window is focused) the lowest-numbered holder is read,
/// which is the only seat on virtually every system, and `None` when there is
/// no holder at all.
pub fn reading_seat<Id: Ord>(
    authority: Option<Id>,
    holders: impl IntoIterator<Item = Id>,
) -> Option<Id> {
    authority.or_else(|| holders.into_iter().min())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seat ids are opaque to the tracker; plain integers stand in for them.
    type Tracker = SeatTracker<u8>;

    fn tracker_with(seats: &[u8]) -> Tracker {
        let mut tracker = Tracker::default();
        for seat in seats {
            tracker.add_seat(*seat);
        }
        tracker
    }

    #[test]
    fn copy_before_any_event_has_no_serial() {
        let tracker = tracker_with(&[1]);
        assert_eq!(tracker.copy_authority(), Err(ClipboardError::NoSerial));
    }

    #[test]
    fn keyboard_enter_alone_authorises_a_copy() {
        let mut tracker = tracker_with(&[1]);
        tracker.keyboard_entered(&1, 40);
        assert_eq!(tracker.latest, Some(1));
        assert_eq!(tracker.copy_authority(), Ok((1, 40)));
    }

    #[test]
    fn key_and_modifier_events_replace_the_serial() {
        let mut tracker = tracker_with(&[1]);
        tracker.keyboard_entered(&1, 40);
        tracker.input(&1, 41);
        assert_eq!(tracker.copy_authority(), Ok((1, 41)));
        tracker.input(&1, 45);
        assert_eq!(tracker.copy_authority(), Ok((1, 45)));
    }

    #[test]
    fn leave_clears_focus_and_blocks_a_copy() {
        let mut tracker = tracker_with(&[1]);
        tracker.keyboard_entered(&1, 40);
        tracker.keyboard_left(&1);
        assert_eq!(tracker.seats[&1].focus, FocusState::Unfocused);
        assert_eq!(tracker.copy_authority(), Err(ClipboardError::NoSerial));
    }

    #[test]
    fn refocus_makes_the_copy_possible_again() {
        let mut tracker = tracker_with(&[1]);
        tracker.keyboard_entered(&1, 40);
        tracker.keyboard_left(&1);
        tracker.keyboard_entered(&1, 52);
        assert_eq!(tracker.copy_authority(), Ok((1, 52)));
    }

    #[test]
    fn button_without_focus_does_not_authorise_a_copy() {
        // A pointer press can arrive for a seat whose keyboard is elsewhere.
        let mut tracker = tracker_with(&[1]);
        tracker.input(&1, 7);
        assert_eq!(tracker.latest, Some(1));
        assert_eq!(tracker.copy_authority(), Err(ClipboardError::NoSerial));
    }

    #[test]
    fn latest_seat_follows_the_most_recent_event() {
        let mut tracker = tracker_with(&[1, 2]);
        tracker.keyboard_entered(&1, 10);
        tracker.keyboard_entered(&2, 11);
        assert_eq!(tracker.copy_authority(), Ok((2, 11)));
        tracker.input(&1, 12);
        // Seat 1 is latest and still focused, with its newer serial.
        assert_eq!(tracker.copy_authority(), Ok((1, 12)));
    }

    #[test]
    fn leaving_the_latest_seat_does_not_fall_back_to_another() {
        // The compositor ties a serial to the seat that issued it; borrowing
        // an older seat's serial for a copy would be refused.
        let mut tracker = tracker_with(&[1, 2]);
        tracker.keyboard_entered(&1, 10);
        tracker.keyboard_entered(&2, 11);
        tracker.keyboard_left(&2);
        assert_eq!(tracker.copy_authority(), Err(ClipboardError::NoSerial));
    }

    #[test]
    fn removing_the_latest_seat_forgets_it() {
        let mut tracker = tracker_with(&[1, 2]);
        tracker.keyboard_entered(&1, 10);
        tracker.keyboard_entered(&2, 11);
        tracker.remove_seat(&2);
        assert_eq!(tracker.latest, None);
        assert_eq!(tracker.copy_authority(), Err(ClipboardError::NoSerial));
    }

    #[test]
    fn removing_another_seat_keeps_the_latest() {
        let mut tracker = tracker_with(&[1, 2]);
        tracker.keyboard_entered(&1, 10);
        tracker.remove_seat(&2);
        assert_eq!(tracker.copy_authority(), Ok((1, 10)));
    }

    #[test]
    fn events_for_unknown_seats_are_ignored() {
        let mut tracker = tracker_with(&[1]);
        tracker.keyboard_entered(&9, 3);
        tracker.input(&9, 4);
        tracker.keyboard_left(&9);
        assert_eq!(tracker.latest, None);
        assert_eq!(tracker.copy_authority(), Err(ClipboardError::NoSerial));
    }

    #[test]
    fn adding_a_seat_twice_keeps_its_state() {
        let mut tracker = tracker_with(&[1]);
        tracker.keyboard_entered(&1, 10);
        tracker.add_seat(1);
        assert_eq!(tracker.copy_authority(), Ok((1, 10)));
    }

    // -- the seat a read goes to -------------------------------------------

    #[test]
    fn the_authority_seat_is_read_even_when_it_holds_nothing() {
        // Seat 2 is focused and empty; seat 1 has a selection, but it is not
        // the one the user is working on.
        assert_eq!(reading_seat(Some(2_u8), [1]), Some(2));
        assert_eq!(reading_seat(Some(2_u8), []), Some(2));
    }

    #[test]
    fn the_authority_seat_wins_over_a_lower_holder() {
        assert_eq!(reading_seat(Some(3_u8), [1, 2, 3]), Some(3));
    }

    #[test]
    fn without_an_authority_the_lowest_holder_is_read() {
        assert_eq!(reading_seat(None, [5_u8, 2, 9]), Some(2));
        assert_eq!(reading_seat(None, [4_u8]), Some(4));
    }

    #[test]
    fn without_an_authority_or_a_holder_no_seat_is_read() {
        assert_eq!(reading_seat(None::<u8>, []), None);
    }

    #[test]
    fn a_repeated_holder_does_not_change_the_choice() {
        // A seat with both a copy and an offer is listed twice.
        assert_eq!(reading_seat(None, [3_u8, 1, 1, 3]), Some(1));
    }
}
