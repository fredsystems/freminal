// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Per-window classification of the input that arrived since the last frame.

/// What kind of input a window has received since its last frame ran.
///
/// The classification only ever moves toward [`Self::RealInput`] until a frame
/// consumes it with [`Self::take`]: once anything that genuinely needs a frame
/// has been recorded, a later suppressed pointer motion cannot downgrade it.
/// That monotonicity is the invariant this type exists to enforce. The
/// previous representation was a bare flag that every pointer event
/// *assigned*, so a key press followed by one suppressed `CursorMoved` before
/// the frame ran was misread as "only suppressed motion", and the key's
/// immediate follow-up frame was replaced by a 500ms wake.
///
/// The consumer is the frame's repaint-delay decision: egui asks for an
/// immediate repaint whenever its event queue is non-empty, and only a window
/// whose queue holds nothing but suppressed pointer motion may override that
/// request (see `effective_repaint_delay` in the event loop).
///
/// A real event that schedules no frame itself (a window move, a modifier
/// change) still leaves [`Self::RealInput`] recorded until the next frame
/// runs, so the first frame of continuous suppressed pointer motion after it
/// is not substituted and costs one extra frame. That is acceptable: it is a
/// single frame at the frame floor, and recording only events that schedule a
/// frame would make this classification depend on every event's scheduling
/// decision rather than on the input kind alone.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum InputSinceFrame {
    /// No input has arrived since the last frame.
    #[default]
    Nothing,
    /// Pointer motion the app classified as needing no frame is the only
    /// input since the last frame.
    SuppressedPointerOnly,
    /// At least one event that needs a frame has arrived since the last frame.
    RealInput,
}

impl InputSinceFrame {
    /// Record a `CursorMoved` the app classified as needing no frame.
    ///
    /// Leaves [`Self::RealInput`] untouched.
    pub const fn record_suppressed_pointer(&mut self) {
        if matches!(self, Self::Nothing) {
            *self = Self::SuppressedPointerOnly;
        }
    }

    /// Record input that needs a frame: a key press, a click, a scheduled
    /// pointer event, an injected paste, or a raw key.
    pub const fn record_real_input(&mut self) {
        *self = Self::RealInput;
    }

    /// Consume the classification at the point a frame reads it, resetting to
    /// [`Self::Nothing`] for the next frame.
    pub const fn take(&mut self) -> Self {
        std::mem::replace(self, Self::Nothing)
    }
}

#[cfg(test)]
mod tests {
    use super::InputSinceFrame;

    #[test]
    fn starts_with_nothing() {
        assert_eq!(InputSinceFrame::default(), InputSinceFrame::Nothing);
    }

    #[test]
    fn suppressed_motion_alone_is_suppressed_pointer_only() {
        let mut input = InputSinceFrame::default();
        input.record_suppressed_pointer();
        assert_eq!(input, InputSinceFrame::SuppressedPointerOnly);
        // More suppressed motion changes nothing.
        input.record_suppressed_pointer();
        assert_eq!(input, InputSinceFrame::SuppressedPointerOnly);
    }

    #[test]
    fn real_input_then_suppressed_motion_stays_real_input() {
        // A key press whose frame has not yet run, followed by suppressed
        // pointer motion, must still be treated as real input.
        let mut input = InputSinceFrame::default();
        input.record_real_input();
        input.record_suppressed_pointer();
        assert_eq!(input, InputSinceFrame::RealInput);
    }

    #[test]
    fn suppressed_motion_then_real_input_becomes_real_input() {
        let mut input = InputSinceFrame::default();
        input.record_suppressed_pointer();
        input.record_real_input();
        assert_eq!(input, InputSinceFrame::RealInput);
    }

    #[test]
    fn take_returns_the_classification_and_resets_to_nothing() {
        let mut input = InputSinceFrame::default();
        input.record_real_input();
        assert_eq!(input.take(), InputSinceFrame::RealInput);
        assert_eq!(input, InputSinceFrame::Nothing);

        input.record_suppressed_pointer();
        assert_eq!(input.take(), InputSinceFrame::SuppressedPointerOnly);
        assert_eq!(input, InputSinceFrame::Nothing);

        assert_eq!(input.take(), InputSinceFrame::Nothing);
    }

    #[test]
    fn suppressed_motion_after_a_take_starts_a_fresh_classification() {
        let mut input = InputSinceFrame::default();
        input.record_real_input();
        let _ = input.take();
        input.record_suppressed_pointer();
        assert_eq!(input, InputSinceFrame::SuppressedPointerOnly);
    }
}
