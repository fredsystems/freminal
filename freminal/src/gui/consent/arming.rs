//! When a protocol prompt may be allowed.
//!
//! A protocol prompt can appear at any moment, including under the user's
//! fingers, and a program can replace the prompt on screen with another. A key
//! pressed or held for something else, or a click aimed at the previous
//! prompt, must not allow a request the user never saw. So a protocol prompt
//! starts disarmed: it cannot be allowed until it has been on screen for
//! [`ARM_DELAY_SECS`] and neither `Enter` nor `Escape` is being held over from
//! before. Denying is always safe, so Deny stays available.

use super::ConsentPromptId;

/// How long a protocol prompt must have been shown before it can be allowed.
pub(super) const ARM_DELAY_SECS: f64 = 0.5;

/// Whether a protocol prompt can be allowed yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Arming {
    /// Allowing is ignored and the allow buttons are disabled.
    Disarmed,
    /// The prompt may be allowed.
    Armed,
}

/// Whether `Enter` or `Escape` is down from before this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeysHeld {
    /// One of them was already down: it was not pressed this frame.
    Held,
    /// Neither was.
    Released,
}

/// Whether a prompt shown for `shown_for` seconds, with `keys`, is armed.
pub(super) fn arming(shown_for: f64, keys: KeysHeld) -> Arming {
    match keys {
        KeysHeld::Released if shown_for >= ARM_DELAY_SECS => Arming::Armed,
        KeysHeld::Released | KeysHeld::Held => Arming::Disarmed,
    }
}

/// Seconds left before a prompt shown for `shown_for` seconds passes the delay.
pub(super) fn delay_remaining(shown_for: f64) -> f64 {
    (ARM_DELAY_SECS - shown_for).max(0.0)
}

/// When the prompt on screen first appeared, so a different prompt starts
/// over.
#[derive(Debug, Default)]
pub(super) struct ArmingClock {
    shown: Option<(ConsentPromptId, f64)>,
}

impl ArmingClock {
    /// Seconds the protocol prompt `id` has been the shown prompt at `now`.
    /// A prompt not seen before starts at zero.
    pub(super) fn shown_for(&mut self, id: ConsentPromptId, now: f64) -> f64 {
        match self.shown {
            Some((shown_id, since)) if shown_id == id => (now - since).max(0.0),
            Some(_) | None => {
                self.shown = Some((id, now));
                0.0
            }
        }
    }

    /// Forget the prompt: the one on screen is not a protocol prompt, so the
    /// next protocol prompt to be shown starts over.
    pub(super) const fn clear(&mut self) {
        self.shown = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompt_is_armed_only_after_the_delay_with_the_keys_released() {
        assert_eq!(arming(0.0, KeysHeld::Released), Arming::Disarmed);
        assert_eq!(
            arming(ARM_DELAY_SECS - 0.001, KeysHeld::Released),
            Arming::Disarmed
        );
        assert_eq!(arming(ARM_DELAY_SECS, KeysHeld::Released), Arming::Armed);
        assert_eq!(arming(10.0, KeysHeld::Held), Arming::Disarmed);
    }

    #[test]
    fn the_remaining_delay_counts_down_to_zero() {
        assert!((delay_remaining(0.0) - ARM_DELAY_SECS).abs() < f64::EPSILON);
        assert!(delay_remaining(ARM_DELAY_SECS).abs() < f64::EPSILON);
        assert!(delay_remaining(ARM_DELAY_SECS * 4.0).abs() < f64::EPSILON);
    }

    #[test]
    fn a_different_prompt_starts_the_clock_over() {
        let mut clock = ArmingClock::default();
        let first = ConsentPromptId::for_test(1);
        let second = ConsentPromptId::for_test(2);
        assert!(clock.shown_for(first, 5.0).abs() < f64::EPSILON);
        assert!((clock.shown_for(first, 5.75) - 0.75).abs() < f64::EPSILON);
        assert!(
            clock.shown_for(second, 5.75).abs() < f64::EPSILON,
            "a replacement is disarmed again"
        );
    }

    #[test]
    fn clearing_starts_the_same_prompt_over() {
        let mut clock = ArmingClock::default();
        let id = ConsentPromptId::for_test(1);
        clock.shown_for(id, 1.0);
        clock.clear();
        assert!(clock.shown_for(id, 9.0).abs() < f64::EPSILON);
    }
}
