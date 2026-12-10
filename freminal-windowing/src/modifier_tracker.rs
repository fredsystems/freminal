// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Live keyboard-modifier state for one window, mirrored from winit.
//!
//! # Why this exists
//!
//! `freminal-windowing` intercepts two narrow classes of keyboard event
//! *before* handing them to `egui-winit` — the Wayland paste work-around and
//! the blocked-key routing (both in [`crate::event_loop`]). Both need
//! to know which modifiers are held **at the moment the intercepted key
//! arrives**.
//!
//! Up to egui 0.35.0 that state was readable from `egui-winit`'s
//! `State::egui_input().modifiers`. egui 0.36.0 removed `RawInput::modifiers`
//! (egui#8336, "Remove `Modifiers` from `RawInput` and make it a
//! `egui::Event`") and moved the running state into a **private** field on
//! `egui_winit::State`, with no accessor. The remaining egui-side reader,
//! `Context::input(|i| i.modifiers)`, is not a substitute: it only advances
//! when a pass runs, so between passes it reports the modifier state of the
//! *previous* frame. A `Ctrl` press and the `V` that follows it can both
//! arrive inside one frame interval, which would make the paste intercept miss
//! the `Ctrl` and fall through to egui as a literal `v`.
//!
//! So this tracker mirrors the state itself, from the same winit events
//! `egui-winit` uses, applying the same rules.
//!
//! # Invariant
//!
//! [`ModifierTracker::current`] returns the modifiers implied by the most
//! recent `WindowEvent::ModifiersChanged` this window has received, and is
//! reset to "nothing held" by `WindowEvent::Focused(false)`. It is updated by
//! [`ModifierTracker::on_window_event`], which
//! `EguiState::on_window_event` calls on every event before forwarding that
//! event to `egui-winit`.
//!
//! **What makes a read correct is event ordering across calls, not within
//! one.** `event_loop::window_event` reads `EguiState::modifiers` from its
//! interception paths *before* it reaches the `on_window_event` forwarding
//! call for the event it is currently handling. That is fine, because the
//! events involved are different ones: modifier state changes arrive as their
//! own `ModifiersChanged` event, which **no interception path claims**, so it
//! always reaches `on_window_event` — and therefore this tracker — during an
//! earlier `window_event` call than the `KeyboardInput` that later reads the
//! result. The `KeyboardInput` event being intercepted does not itself carry
//! modifier state.
//!
//! The corollary is the thing to preserve: **if a future interception path
//! ever early-returns on `ModifiersChanged` or `Focused` without forwarding
//! it, this tracker goes stale and the paste / blocked-key intercepts start
//! misreading modifiers.** Intercepts that consume other event kinds are
//! unaffected.
//!
//! The focus reset mirrors `egui-winit` 0.36.1's own (`lib.rs`, the
//! `WindowEvent::Focused` arm): without it, alt-tabbing away while holding a
//! modifier leaves it stuck down, because the release arrives at whichever
//! window has focus by then — not this one.
//!
//! # Per-side state
//!
//! [`SideModifierTracker`] is a second, independent tracker that answers a
//! different question: *which side* of each modifier is held. winit reports
//! per-side state (`Modifiers::lalt_state()` and friends) only on macOS (and
//! Orbital); on X11, Wayland and Windows it is always unknown, and winit's own
//! documentation says it is not a source of truth. So the per-side state is
//! tracked from the physical key events themselves, with the aggregate
//! `ModifiersChanged` used only to *clear* state that a key event could not
//! (a release that happened outside the window). The transition function,
//! [`next_sides`], is pure over plain data so every rule is unit-testable
//! without a winit `KeyEvent`, which cannot be constructed outside winit.
//!
//! Hyper and Meta are tracked the same way but have no aggregate to reconcile
//! against: winit's modifier state has no such modifiers, so they are known
//! only from their own key events. They clear on release and on focus loss,
//! and a `ModifiersChanged` never touches them.

use winit::event::{Modifiers, WindowEvent};
use winit::keyboard::{
    Key, KeyCode, KeyLocation, ModifiersKeyState, ModifiersState, NamedKey, PhysicalKey,
};

use crate::key_record::{KeyRepeat, KeyTransition};

/// Mirror of `egui-winit`'s private running modifier state for one window.
///
/// See the module documentation for why this duplication exists and what
/// invariant it maintains.
#[derive(Debug, Clone, Copy, Default)]
pub struct ModifierTracker {
    modifiers: egui::Modifiers,
}

impl ModifierTracker {
    /// The modifiers currently held, as of the last
    /// [`WindowEvent::ModifiersChanged`] (or "none" since the last focus loss).
    pub(crate) const fn current(self) -> egui::Modifiers {
        self.modifiers
    }

    /// Update the tracked state from a window event.
    ///
    /// Ignores every event except [`WindowEvent::ModifiersChanged`] and
    /// [`WindowEvent::Focused`]; safe (and intended) to call unconditionally
    /// for every event the window receives.
    pub(crate) fn on_window_event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = to_egui_modifiers(modifiers.state());
            }
            // See the module doc: dropping the state on focus loss prevents a
            // modifier held across an alt-tab from sticking down forever.
            WindowEvent::Focused(false) => self.modifiers = egui::Modifiers::default(),
            _ => {}
        }
    }
}

/// Map a winit [`ModifiersState`] to [`egui::Modifiers`].
///
/// Mirrors `egui-winit` 0.36.1's `WindowEvent::ModifiersChanged` arm exactly,
/// including the platform split on `command`: on macOS the "command" modifier
/// is the Super/⌘ key (and `mac_cmd` is set alongside it), everywhere else it
/// is Ctrl.
fn to_egui_modifiers(state: ModifiersState) -> egui::Modifiers {
    let ctrl = state.control_key();
    let super_ = state.super_key();

    egui::Modifiers {
        alt: state.alt_key(),
        ctrl,
        shift: state.shift_key(),
        mac_cmd: cfg!(target_os = "macos") && super_,
        command: if cfg!(target_os = "macos") {
            super_
        } else {
            ctrl
        },
    }
}

/// Which physical side(s) of one modifier key are held.
///
/// A named enum rather than a pair of flags because the "held, side not
/// observed" case ([`ModifierSide::Unknown`]) has no representation as two
/// independent booleans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModifierSide {
    /// Neither side is held.
    #[default]
    None,
    /// Only the left key is held.
    Left,
    /// Only the right key is held.
    Right,
    /// Both keys are held.
    Both,
    /// The modifier is held according to the aggregate modifier state, but
    /// no key event named a side (for example a modifier already held when
    /// the window gained focus on Wayland). Counts as held.
    Unknown,
}

impl ModifierSide {
    /// Whether the modifier is held at all. [`ModifierSide::Unknown`] counts
    /// as held: the aggregate said so, only the side is missing.
    #[must_use]
    pub const fn is_held(self) -> bool {
        !matches!(self, Self::None)
    }

    const fn from_side(side: KeySide) -> Self {
        match side {
            KeySide::Left => Self::Left,
            KeySide::Right => Self::Right,
        }
    }

    /// The state after a press of `side` (`None` when no event named one).
    ///
    /// An observed side replaces [`ModifierSide::Unknown`]: on Windows the
    /// aggregate `ModifiersChanged` can arrive before the key's own event,
    /// and the key event must then refine the unknown side, not add a second
    /// one.
    const fn pressed(self, side: Option<KeySide>) -> Self {
        match (self, side) {
            (Self::None | Self::Unknown, Some(side)) => Self::from_side(side),
            (Self::Left, Some(KeySide::Right)) | (Self::Right, Some(KeySide::Left)) => Self::Both,
            (Self::None, None) => Self::Unknown,
            (held, _) => held,
        }
    }

    /// The state after a release of `side` (`None` when no event named one).
    ///
    /// Releasing an observed side while the held side is only known as
    /// [`ModifierSide::Unknown`] clears it: the unobserved key is most likely
    /// the one just released, and if the aggregate says another key is still
    /// down the next `ModifiersChanged` restores `Unknown`.
    const fn released(self, side: Option<KeySide>) -> Self {
        match (self, side) {
            (Self::None | Self::Unknown, Some(_))
            | (Self::Left, Some(KeySide::Left))
            | (Self::Right, Some(KeySide::Right))
            | (Self::Unknown, None) => Self::None,
            (Self::Both, Some(KeySide::Left)) => Self::Right,
            (Self::Both, Some(KeySide::Right)) => Self::Left,
            (held, _) => held,
        }
    }
}

/// Per-side state of the modifiers a keyboard protocol distinguishes.
///
/// Shift, Control, Alt and Super are also reported by winit's aggregate
/// modifier state, which reconciles them. Hyper and Meta are not: winit's
/// aggregate has no such modifiers, so they are known only from their own key
/// events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SideModifiers {
    /// Shift keys.
    pub shift: ModifierSide,
    /// Control keys.
    pub control: ModifierSide,
    /// Alt (Option) keys. `AltGraph` is not Alt and is never tracked here.
    pub alt: ModifierSide,
    /// Super (Windows, Command) keys.
    pub super_key: ModifierSide,
    /// Hyper keys. Tracked from key events only; the aggregate never reports
    /// them, so a modifier-state change neither sets nor clears this.
    pub hyper: ModifierSide,
    /// Meta keys. Tracked from key events only, like [`Self::hyper`].
    pub meta: ModifierSide,
}

impl SideModifiers {
    const fn get(self, kind: SideKind) -> ModifierSide {
        match kind {
            SideKind::Shift => self.shift,
            SideKind::Control => self.control,
            SideKind::Alt => self.alt,
            SideKind::Super => self.super_key,
            SideKind::Hyper => self.hyper,
            SideKind::Meta => self.meta,
        }
    }

    const fn with(mut self, kind: SideKind, side: ModifierSide) -> Self {
        match kind {
            SideKind::Shift => self.shift = side,
            SideKind::Control => self.control = side,
            SideKind::Alt => self.alt = side,
            SideKind::Super => self.super_key = side,
            SideKind::Hyper => self.hyper = side,
            SideKind::Meta => self.meta = side,
        }
        self
    }
}

/// One side of a modifier, as named by a key event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeySide {
    Left,
    Right,
}

/// The modifiers the side tracker follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SideKind {
    Shift,
    Control,
    Alt,
    Super,
    Hyper,
    Meta,
}

impl SideKind {
    const ALL: [Self; 6] = [
        Self::Shift,
        Self::Control,
        Self::Alt,
        Self::Super,
        Self::Hyper,
        Self::Meta,
    ];

    /// Classify by the logical key, not the physical code, so a remapped key
    /// follows what it acts as. `AltGraph` is deliberately not [`Self::Alt`]:
    /// on Windows and X11 the aggregate Alt and Control are both false while
    /// `AltGr` is held, so tracking it as Alt would be reconciled away at once.
    const fn of_logical_key(key: &Key) -> Option<Self> {
        match key {
            Key::Named(NamedKey::Shift) => Some(Self::Shift),
            Key::Named(NamedKey::Control) => Some(Self::Control),
            Key::Named(NamedKey::Alt) => Some(Self::Alt),
            Key::Named(NamedKey::Super) => Some(Self::Super),
            Key::Named(NamedKey::Hyper) => Some(Self::Hyper),
            Key::Named(NamedKey::Meta) => Some(Self::Meta),
            _ => None,
        }
    }

    /// Whether `aggregate` says this modifier is held, or `None` when the
    /// aggregate does not report this modifier at all (Hyper and Meta): there
    /// is then nothing to reconcile the tracked state against.
    fn held_in_aggregate(self, aggregate: ModifiersState) -> Option<bool> {
        match self {
            Self::Shift => Some(aggregate.shift_key()),
            Self::Control => Some(aggregate.control_key()),
            Self::Alt => Some(aggregate.alt_key()),
            Self::Super => Some(aggregate.super_key()),
            Self::Hyper | Self::Meta => None,
        }
    }

    /// The side a physical key code names for this modifier, if it is one of
    /// this modifier's own keys. Hyper and Meta have a single physical code
    /// each, which names no side; their side comes from the key location.
    const fn side_of_code(self, code: KeyCode) -> Option<KeySide> {
        match (self, code) {
            (Self::Shift, KeyCode::ShiftLeft)
            | (Self::Control, KeyCode::ControlLeft)
            | (Self::Alt, KeyCode::AltLeft)
            | (Self::Super, KeyCode::SuperLeft) => Some(KeySide::Left),
            (Self::Shift, KeyCode::ShiftRight)
            | (Self::Control, KeyCode::ControlRight)
            | (Self::Alt, KeyCode::AltRight)
            | (Self::Super, KeyCode::SuperRight) => Some(KeySide::Right),
            _ => None,
        }
    }

    /// The side of a modifier key event: the physical code when it names one,
    /// else the key location (the code is `Unidentified` on some platforms).
    const fn side_of_key(
        self,
        physical_key: PhysicalKey,
        location: KeyLocation,
    ) -> Option<KeySide> {
        let from_code = match physical_key {
            PhysicalKey::Code(code) => self.side_of_code(code),
            PhysicalKey::Unidentified(_) => None,
        };
        match (from_code, location) {
            (Some(side), _) => Some(side),
            (None, KeyLocation::Left) => Some(KeySide::Left),
            (None, KeyLocation::Right) => Some(KeySide::Right),
            (None, _) => None,
        }
    }
}

/// Whether the platform reports per-side modifier state at all.
///
/// A report with no side named for a held modifier means different things
/// depending on the platform, so the two cases cannot share one value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformSides {
    /// The platform does not report sides (X11, Wayland, Windows): winit's
    /// per-side state is always unknown and carries no information.
    NotReported,
    /// The platform reports sides on every event (macOS). A held modifier
    /// with [`ModifierSide::None`] here genuinely has no side the platform
    /// can name.
    Reported(SideModifiers),
}

/// An input to the per-side tracker, as plain data.
///
/// The winit-to-input conversion is the only part that touches winit event
/// types; [`next_sides`] never does.
#[derive(Debug, Clone, Copy)]
pub enum SideTrackerEvent<'a> {
    /// A `KeyboardInput` about to be (or just) forwarded to egui-winit.
    /// Synthetic events are included: on X11 and Windows the synthetic
    /// presses at focus-in are the only way to learn a modifier already held.
    Key {
        logical_key: &'a Key,
        physical_key: PhysicalKey,
        location: KeyLocation,
        transition: KeyTransition,
        repeat: KeyRepeat,
    },
    /// A `ModifiersChanged`: the aggregate state, plus the per-side state the
    /// platform itself reports, if it reports any.
    ModifiersChanged {
        aggregate: ModifiersState,
        platform: PlatformSides,
    },
    /// The window lost focus.
    FocusLost,
}

/// The per-side state after `event`, given the state before it.
///
/// - A key event sets (press) or clears (release) that key's side; a repeat
///   changes nothing; a key that is not Shift, Control, Alt, Super, Hyper or
///   Meta changes nothing.
/// - `ModifiersChanged` clears a modifier whose aggregate is false (a release
///   that happened outside the window), never invents a side, marks a
///   modifier held with no known side as [`ModifierSide::Unknown`], and where
///   the platform reports pressed sides (macOS) takes them. A reporting
///   platform is authoritative: a held modifier it names no side for becomes
///   `Unknown` rather than keeping the side it carried. Hyper and Meta are
///   not in the aggregate, so it leaves them exactly as they are.
/// - Focus loss clears everything; focus gain is not an input at all.
pub fn next_sides(current: SideModifiers, event: &SideTrackerEvent<'_>) -> SideModifiers {
    match *event {
        SideTrackerEvent::Key {
            logical_key,
            physical_key,
            location,
            transition,
            repeat,
        } => {
            if repeat == KeyRepeat::Repeat {
                return current;
            }
            let Some(kind) = SideKind::of_logical_key(logical_key) else {
                return current;
            };
            let side = kind.side_of_key(physical_key, location);
            let before = current.get(kind);
            let after = match transition {
                KeyTransition::Press => before.pressed(side),
                KeyTransition::Release => before.released(side),
            };
            current.with(kind, after)
        }
        SideTrackerEvent::ModifiersChanged {
            aggregate,
            platform,
        } => SideKind::ALL.iter().fold(current, |sides, &kind| {
            let Some(held) = kind.held_in_aggregate(aggregate) else {
                return sides;
            };
            let before = sides.get(kind);
            let after = if held {
                match platform {
                    PlatformSides::Reported(reported) => match reported.get(kind) {
                        side @ (ModifierSide::Left | ModifierSide::Right | ModifierSide::Both) => {
                            side
                        }
                        ModifierSide::None | ModifierSide::Unknown => ModifierSide::Unknown,
                    },
                    PlatformSides::NotReported => match before {
                        ModifierSide::None => ModifierSide::Unknown,
                        held => held,
                    },
                }
            } else {
                ModifierSide::None
            };
            sides.with(kind, after)
        }),
        SideTrackerEvent::FocusLost => SideModifiers::default(),
    }
}

/// Running per-side modifier state for one window.
///
/// A thin holder around [`next_sides`]; see the module documentation.
#[derive(Debug, Clone, Copy, Default)]
pub struct SideModifierTracker {
    sides: SideModifiers,
}

impl SideModifierTracker {
    /// Apply `event` and return the state after it.
    pub(crate) fn apply(&mut self, event: &SideTrackerEvent<'_>) -> SideModifiers {
        self.sides = next_sides(self.sides, event);
        self.sides
    }
}

/// Convert the window events that affect per-side state without being key
/// events (`ModifiersChanged`, focus loss) into tracker input. Every other
/// event, and focus gain, is not an input.
pub fn side_event_from_window_event(event: &WindowEvent) -> Option<SideTrackerEvent<'static>> {
    match event {
        WindowEvent::ModifiersChanged(modifiers) => Some(SideTrackerEvent::ModifiersChanged {
            aggregate: modifiers.state(),
            platform: platform_sides(*modifiers),
        }),
        WindowEvent::Focused(false) => Some(SideTrackerEvent::FocusLost),
        _ => None,
    }
}

/// The per-side state winit itself reports. Only macOS populates it; on every
/// other platform winit documents it as always unknown, so it is not read.
/// The branch is `cfg!`, not `#[cfg]`, so it type-checks on every target.
fn platform_sides(modifiers: Modifiers) -> PlatformSides {
    if cfg!(target_os = "macos") {
        PlatformSides::Reported(SideModifiers {
            shift: pressed_pair(modifiers.lshift_state(), modifiers.rshift_state()),
            control: pressed_pair(modifiers.lcontrol_state(), modifiers.rcontrol_state()),
            alt: pressed_pair(modifiers.lalt_state(), modifiers.ralt_state()),
            super_key: pressed_pair(modifiers.lsuper_state(), modifiers.rsuper_state()),
            // winit reports no per-side state for Hyper or Meta.
            ..SideModifiers::default()
        })
    } else {
        PlatformSides::NotReported
    }
}

/// Map winit's left/right key states to the sides it says are pressed.
const fn pressed_pair(left: ModifiersKeyState, right: ModifiersKeyState) -> ModifierSide {
    match (left, right) {
        (ModifiersKeyState::Pressed, ModifiersKeyState::Pressed) => ModifierSide::Both,
        (ModifiersKeyState::Pressed, ModifiersKeyState::Unknown) => ModifierSide::Left,
        (ModifiersKeyState::Unknown, ModifiersKeyState::Pressed) => ModifierSide::Right,
        (ModifiersKeyState::Unknown, ModifiersKeyState::Unknown) => ModifierSide::None,
    }
}

#[cfg(test)]
mod tests {
    use super::{ModifierTracker, to_egui_modifiers};
    use winit::event::WindowEvent;
    use winit::keyboard::ModifiersState;

    // `ModifiersState` is a bitflags type, so the named constants compose
    // directly at each call site (`CONTROL | SHIFT`). A `state(ctrl, shift,
    // alt, super_)` helper taking four bools would read worse and is
    // forbidden outright -- see the `state-representation` skill on bool
    // parameters.

    fn modifiers_changed(state: ModifiersState) -> WindowEvent {
        WindowEvent::ModifiersChanged(state.into())
    }

    #[test]
    fn empty_state_maps_to_no_modifiers() {
        let m = to_egui_modifiers(ModifiersState::empty());
        assert!(!m.alt);
        assert!(!m.ctrl);
        assert!(!m.shift);
        assert!(!m.mac_cmd);
        assert!(!m.command);
    }

    #[test]
    fn each_plain_modifier_maps_one_to_one() {
        assert!(to_egui_modifiers(ModifiersState::CONTROL).ctrl);
        assert!(to_egui_modifiers(ModifiersState::SHIFT).shift);
        assert!(to_egui_modifiers(ModifiersState::ALT).alt);
    }

    /// The `command` mapping is the whole reason this is a named function
    /// rather than five inline field assignments: it is Ctrl off-macOS and
    /// Super on macOS, and the paste intercept reads `command`.
    #[test]
    fn command_follows_the_platform_convention() {
        let ctrl_only = to_egui_modifiers(ModifiersState::CONTROL);
        let super_only = to_egui_modifiers(ModifiersState::SUPER);

        if cfg!(target_os = "macos") {
            assert!(!ctrl_only.command, "on macOS Ctrl is not `command`");
            assert!(super_only.command, "on macOS Super is `command`");
            assert!(super_only.mac_cmd, "on macOS Super also sets `mac_cmd`");
        } else {
            assert!(ctrl_only.command, "off macOS Ctrl is `command`");
            assert!(!super_only.command, "off macOS Super is not `command`");
            assert!(!super_only.mac_cmd, "`mac_cmd` is macOS-only");
        }
    }

    #[test]
    fn tracker_starts_with_nothing_held() {
        let m = ModifierTracker::default().current();
        assert!(!m.ctrl);
        assert!(!m.shift);
        assert!(!m.alt);
    }

    #[test]
    fn tracker_adopts_the_latest_modifiers_changed() {
        let mut tracker = ModifierTracker::default();

        tracker.on_window_event(&modifiers_changed(
            ModifiersState::CONTROL | ModifiersState::SHIFT,
        ));
        assert!(tracker.current().ctrl);
        assert!(tracker.current().shift);

        // A later event fully replaces the state — it is not merged.
        tracker.on_window_event(&modifiers_changed(ModifiersState::ALT));
        assert!(!tracker.current().ctrl);
        assert!(!tracker.current().shift);
        assert!(tracker.current().alt);
    }

    #[test]
    fn losing_focus_clears_held_modifiers() {
        let mut tracker = ModifierTracker::default();
        tracker.on_window_event(&modifiers_changed(ModifiersState::CONTROL));
        assert!(tracker.current().ctrl);

        tracker.on_window_event(&WindowEvent::Focused(false));
        assert!(
            !tracker.current().ctrl,
            "a modifier held across a focus loss must not stick down"
        );
    }

    #[test]
    fn gaining_focus_does_not_clear_held_modifiers() {
        let mut tracker = ModifierTracker::default();
        tracker.on_window_event(&modifiers_changed(ModifiersState::CONTROL));

        tracker.on_window_event(&WindowEvent::Focused(true));
        assert!(
            tracker.current().ctrl,
            "only focus LOSS resets; `Focused(true)` must leave the state alone"
        );
    }

    /// The state is sticky: it changes only on `ModifiersChanged` or a focus
    /// loss, and survives any number of intervening events untouched.
    ///
    /// This is as close as a unit test gets to the cross-call ordering in the
    /// module doc — that a `Ctrl` from one `window_event` call is still
    /// readable when a later call handles the `V`. The real sequence cannot be
    /// pinned here, or anywhere: the second event would have to be a
    /// `WindowEvent::KeyboardInput`, and `winit::KeyEvent` has a private
    /// `platform_specific` field so it cannot be constructed outside winit.
    /// Driving `event_loop::window_event` instead needs an `ActiveEventLoop`,
    /// a real window and a GL context — the gap in the GL test harness.
    /// So the guarantee rests on the module doc's argument (modifier state
    /// arrives as its own event, which no interception path claims) plus this
    /// stickiness property, not on an end-to-end test.
    #[test]
    fn unrelated_events_leave_the_state_untouched() {
        let mut tracker = ModifierTracker::default();
        tracker.on_window_event(&modifiers_changed(ModifiersState::CONTROL));

        tracker.on_window_event(&WindowEvent::RedrawRequested);
        tracker.on_window_event(&WindowEvent::CloseRequested);
        tracker.on_window_event(&WindowEvent::Focused(true));
        tracker.on_window_event(&WindowEvent::Occluded(true));
        assert!(
            tracker.current().ctrl,
            "modifier state must persist across unrelated events -- a read \
             from a later `window_event` call still sees it"
        );
    }
}

#[cfg(test)]
mod side_tests {
    use super::{
        ModifierSide, PlatformSides, SideModifierTracker, SideModifiers, SideTrackerEvent,
        next_sides, pressed_pair, side_event_from_window_event,
    };
    use crate::key_record::{KeyRepeat, KeyTransition};
    use winit::event::{Modifiers, WindowEvent};
    use winit::keyboard::{
        Key, KeyCode, KeyLocation, ModifiersKeyState, ModifiersState, NamedKey, NativeKeyCode,
        PhysicalKey, SmolStr,
    };

    fn named(key: NamedKey) -> Key {
        Key::Named(key)
    }

    fn press(logical: &Key, code: KeyCode) -> SideTrackerEvent<'_> {
        SideTrackerEvent::Key {
            logical_key: logical,
            physical_key: PhysicalKey::Code(code),
            location: KeyLocation::Standard,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
        }
    }

    fn release(logical: &Key, code: KeyCode) -> SideTrackerEvent<'_> {
        SideTrackerEvent::Key {
            logical_key: logical,
            physical_key: PhysicalKey::Code(code),
            location: KeyLocation::Standard,
            transition: KeyTransition::Release,
            repeat: KeyRepeat::First,
        }
    }

    fn changed(aggregate: ModifiersState) -> SideTrackerEvent<'static> {
        SideTrackerEvent::ModifiersChanged {
            aggregate,
            platform: PlatformSides::NotReported,
        }
    }

    fn reported(aggregate: ModifiersState, sides: SideModifiers) -> SideTrackerEvent<'static> {
        SideTrackerEvent::ModifiersChanged {
            aggregate,
            platform: PlatformSides::Reported(sides),
        }
    }

    fn apply_all(events: &[SideTrackerEvent<'_>]) -> SideModifiers {
        events
            .iter()
            .fold(SideModifiers::default(), |sides, e| next_sides(sides, e))
    }

    #[test]
    fn press_sets_the_named_side_and_release_clears_it() {
        let shift = named(NamedKey::Shift);
        assert_eq!(
            apply_all(&[press(&shift, KeyCode::ShiftLeft)]).shift,
            ModifierSide::Left
        );
        assert_eq!(
            apply_all(&[press(&shift, KeyCode::ShiftRight)]).shift,
            ModifierSide::Right
        );
        assert_eq!(
            apply_all(&[
                press(&shift, KeyCode::ShiftLeft),
                release(&shift, KeyCode::ShiftLeft)
            ])
            .shift,
            ModifierSide::None
        );
    }

    #[test]
    fn both_sides_held_and_released_one_at_a_time() {
        let alt = named(NamedKey::Alt);
        let both = [
            press(&alt, KeyCode::AltLeft),
            press(&alt, KeyCode::AltRight),
        ];
        assert_eq!(apply_all(&both).alt, ModifierSide::Both);

        let left_released = [both[0], both[1], release(&alt, KeyCode::AltLeft)];
        assert_eq!(apply_all(&left_released).alt, ModifierSide::Right);

        let right_released = [both[0], both[1], release(&alt, KeyCode::AltRight)];
        assert_eq!(apply_all(&right_released).alt, ModifierSide::Left);
    }

    #[test]
    fn each_modifier_is_tracked_independently() {
        let ctrl = named(NamedKey::Control);
        let sup = named(NamedKey::Super);
        let sides = apply_all(&[
            press(&ctrl, KeyCode::ControlRight),
            press(&sup, KeyCode::SuperLeft),
        ]);
        assert_eq!(sides.control, ModifierSide::Right);
        assert_eq!(sides.super_key, ModifierSide::Left);
        assert_eq!(sides.shift, ModifierSide::None);
        assert_eq!(sides.alt, ModifierSide::None);
    }

    #[test]
    fn a_repeat_changes_nothing() {
        let shift = named(NamedKey::Shift);
        let repeat = SideTrackerEvent::Key {
            logical_key: &shift,
            physical_key: PhysicalKey::Code(KeyCode::ShiftLeft),
            location: KeyLocation::Left,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::Repeat,
        };
        // A repeat with nothing held does not invent a press...
        assert_eq!(apply_all(&[repeat]).shift, ModifierSide::None);
        // ...and a repeat while held leaves the held state alone.
        let held = apply_all(&[press(&shift, KeyCode::ShiftRight), repeat]);
        assert_eq!(held.shift, ModifierSide::Right);
    }

    #[test]
    fn altgr_is_not_alt() {
        let altgr = named(NamedKey::AltGraph);
        let sides = apply_all(&[press(&altgr, KeyCode::AltRight)]);
        assert_eq!(
            sides,
            SideModifiers::default(),
            "AltGr must not set Alt: the aggregate Alt is false while it is held"
        );
    }

    #[test]
    fn keys_that_are_not_modifiers_change_nothing() {
        let a = Key::Character(SmolStr::new("a"));
        let caps = named(NamedKey::CapsLock);
        assert_eq!(
            apply_all(&[press(&a, KeyCode::KeyA), press(&caps, KeyCode::CapsLock)]),
            SideModifiers::default()
        );
    }

    #[test]
    fn classification_follows_the_logical_key_not_the_physical_code() {
        // A key physically at ShiftLeft that acts as a letter is not Shift.
        let remapped = Key::Character(SmolStr::new("q"));
        assert_eq!(
            apply_all(&[press(&remapped, KeyCode::ShiftLeft)]),
            SideModifiers::default()
        );
        // A key physically at CapsLock that acts as Control is Control; the
        // side then comes from the location.
        let ctrl = named(NamedKey::Control);
        let event = SideTrackerEvent::Key {
            logical_key: &ctrl,
            physical_key: PhysicalKey::Code(KeyCode::CapsLock),
            location: KeyLocation::Left,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
        };
        assert_eq!(apply_all(&[event]).control, ModifierSide::Left);
    }

    #[test]
    fn an_unidentified_physical_code_takes_the_side_from_the_location() {
        let ctrl = named(NamedKey::Control);
        let right = SideTrackerEvent::Key {
            logical_key: &ctrl,
            physical_key: PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
            location: KeyLocation::Right,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
        };
        assert_eq!(apply_all(&[right]).control, ModifierSide::Right);
    }

    #[test]
    fn a_modifier_press_with_no_nameable_side_is_held_with_unknown_side() {
        let sup = named(NamedKey::Super);
        let anonymous = SideTrackerEvent::Key {
            logical_key: &sup,
            physical_key: PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
            location: KeyLocation::Standard,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
        };
        let held = apply_all(&[anonymous]);
        assert_eq!(held.super_key, ModifierSide::Unknown);
        assert!(held.super_key.is_held(), "Unknown counts as held");

        let released = SideTrackerEvent::Key {
            logical_key: &sup,
            physical_key: PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
            location: KeyLocation::Standard,
            transition: KeyTransition::Release,
            repeat: KeyRepeat::First,
        };
        assert_eq!(
            apply_all(&[anonymous, released]).super_key,
            ModifierSide::None
        );
    }

    #[test]
    fn modifiers_changed_clears_only_modifiers_whose_aggregate_is_false() {
        let shift = named(NamedKey::Shift);
        let ctrl = named(NamedKey::Control);
        let sides = apply_all(&[
            press(&shift, KeyCode::ShiftLeft),
            press(&shift, KeyCode::ShiftRight),
            press(&ctrl, KeyCode::ControlLeft),
            // Shift was released while the window was not receiving events.
            changed(ModifiersState::CONTROL),
        ]);
        assert_eq!(sides.shift, ModifierSide::None);
        assert_eq!(sides.control, ModifierSide::Left);
    }

    #[test]
    fn modifiers_changed_never_invents_a_side() {
        // The aggregate says Shift is held but no key event ever named a
        // side: the side stays unobserved, it is not guessed as Left.
        let sides = apply_all(&[changed(ModifiersState::SHIFT)]);
        assert_eq!(sides.shift, ModifierSide::Unknown);
        assert!(sides.shift.is_held());
        assert_eq!(sides.control, ModifierSide::None);
    }

    #[test]
    fn modifiers_changed_leaves_an_observed_side_alone() {
        // X11, Wayland and macOS order a modifier's own key event before its
        // `ModifiersChanged`.
        let super_key = named(NamedKey::Super);
        let sides = apply_all(&[
            press(&super_key, KeyCode::SuperRight),
            changed(ModifiersState::SUPER),
        ]);
        assert_eq!(sides.super_key, ModifierSide::Right);
    }

    #[test]
    fn a_key_event_after_its_modifiers_changed_refines_the_unknown_side() {
        // Windows ordering: the aggregate arrives first. The key event must
        // name the side, not add a second one.
        let alt = named(NamedKey::Alt);
        let sides = apply_all(&[changed(ModifiersState::ALT), press(&alt, KeyCode::AltLeft)]);
        assert_eq!(sides.alt, ModifierSide::Left);
    }

    #[test]
    fn releasing_an_observed_side_over_unknown_clears_until_the_aggregate_restores_it() {
        // Wayland: Super already held at focus-in (side unknown), then the
        // user releases the Left key while another Super key is still down.
        let sup = named(NamedKey::Super);
        let after_release = apply_all(&[
            changed(ModifiersState::SUPER),
            release(&sup, KeyCode::SuperLeft),
        ]);
        assert_eq!(after_release.super_key, ModifierSide::None);

        let restored = apply_all(&[
            changed(ModifiersState::SUPER),
            release(&sup, KeyCode::SuperLeft),
            changed(ModifiersState::SUPER),
        ]);
        assert_eq!(restored.super_key, ModifierSide::Unknown);
    }

    #[test]
    fn stale_aggregates_around_a_modifier_key_event_do_not_disturb_the_recorded_side() {
        // The ordering the audit found on X11: a `ModifiersChanged` carrying
        // the aggregate from *before* the key event can arrive ahead of that
        // key's own event, and the true one after it.
        let shift = named(NamedKey::Shift);
        let mut tracker = SideModifierTracker::default();

        // Press: the stale aggregate (nothing held) arrives first.
        tracker.apply(&changed(ModifiersState::empty()));
        assert_eq!(
            tracker.apply(&press(&shift, KeyCode::ShiftLeft)).shift,
            ModifierSide::Left,
            "the press record shows its own side held despite the stale aggregate"
        );
        // The true aggregate follows and agrees.
        assert_eq!(
            tracker.apply(&changed(ModifiersState::SHIFT)).shift,
            ModifierSide::Left
        );

        // Release: the stale aggregate (still held) arrives first.
        tracker.apply(&changed(ModifiersState::SHIFT));
        assert_eq!(
            tracker.apply(&release(&shift, KeyCode::ShiftLeft)).shift,
            ModifierSide::None,
            "the release record shows the side cleared despite the stale aggregate"
        );
        // The true aggregate follows and agrees.
        assert_eq!(
            tracker.apply(&changed(ModifiersState::empty())).shift,
            ModifierSide::None
        );
    }

    #[test]
    fn platform_reported_sides_overwrite_the_tracked_state_where_pressed() {
        let shift = named(NamedKey::Shift);
        let tracked = apply_all(&[
            press(&shift, KeyCode::ShiftLeft),
            press(&shift, KeyCode::ShiftRight),
        ]);
        assert_eq!(tracked.shift, ModifierSide::Both);

        let platform_says_left = SideModifiers {
            shift: ModifierSide::Left,
            ..SideModifiers::default()
        };
        let overwritten = next_sides(
            tracked,
            &reported(ModifiersState::SHIFT, platform_says_left),
        );
        assert_eq!(overwritten.shift, ModifierSide::Left);

        // A platform that reports nothing does not overwrite.
        let untouched = next_sides(tracked, &changed(ModifiersState::SHIFT));
        assert_eq!(untouched.shift, ModifierSide::Both);

        // The aggregate still wins when it says the modifier is up.
        let cleared = next_sides(
            tracked,
            &reported(ModifiersState::empty(), platform_says_left),
        );
        assert_eq!(cleared.shift, ModifierSide::None);
    }

    #[test]
    fn a_reporting_platform_naming_no_side_for_a_held_modifier_yields_unknown() {
        let alt = named(NamedKey::Alt);
        let tracked = apply_all(&[press(&alt, KeyCode::AltLeft)]);
        assert_eq!(tracked.alt, ModifierSide::Left);

        let after = next_sides(
            tracked,
            &reported(ModifiersState::ALT, SideModifiers::default()),
        );
        assert_eq!(
            after.alt,
            ModifierSide::Unknown,
            "an authoritative report with no side must not keep the tracked side"
        );
    }

    #[test]
    fn a_reporting_platform_still_clears_a_modifier_whose_aggregate_is_up() {
        let alt = named(NamedKey::Alt);
        let tracked = apply_all(&[press(&alt, KeyCode::AltLeft)]);

        let after = next_sides(
            tracked,
            &reported(ModifiersState::empty(), SideModifiers::default()),
        );
        assert_eq!(after.alt, ModifierSide::None);
    }

    #[test]
    fn a_platform_that_reports_nothing_keeps_the_carried_side_for_a_held_modifier() {
        let alt = named(NamedKey::Alt);
        let tracked = apply_all(&[press(&alt, KeyCode::AltLeft)]);

        let kept = next_sides(tracked, &changed(ModifiersState::ALT));
        assert_eq!(kept.alt, ModifierSide::Left);

        let from_none = next_sides(SideModifiers::default(), &changed(ModifiersState::ALT));
        assert_eq!(from_none.alt, ModifierSide::Unknown);
    }

    #[test]
    fn a_focus_synthesized_control_press_is_cleared_by_the_next_empty_aggregate() {
        // A synthetic ControlLeft press at focus-in while AltGr is held, with
        // no aggregate Control; the next `ModifiersChanged` reports none.
        let ctrl = named(NamedKey::Control);
        let sides = apply_all(&[
            press(&ctrl, KeyCode::ControlLeft),
            changed(ModifiersState::empty()),
        ]);
        assert_eq!(sides.control, ModifierSide::None);
    }

    #[test]
    fn platform_reported_sides_fill_in_a_modifier_no_key_event_named() {
        let platform = SideModifiers {
            control: ModifierSide::Right,
            ..SideModifiers::default()
        };
        let sides = next_sides(
            SideModifiers::default(),
            &reported(ModifiersState::CONTROL, platform),
        );
        assert_eq!(sides.control, ModifierSide::Right);
    }

    #[test]
    fn winit_key_states_map_to_the_pressed_sides() {
        use ModifiersKeyState::{Pressed, Unknown};
        assert_eq!(pressed_pair(Pressed, Pressed), ModifierSide::Both);
        assert_eq!(pressed_pair(Pressed, Unknown), ModifierSide::Left);
        assert_eq!(pressed_pair(Unknown, Pressed), ModifierSide::Right);
        assert_eq!(pressed_pair(Unknown, Unknown), ModifierSide::None);
    }

    #[test]
    fn focus_loss_clears_everything() {
        let shift = named(NamedKey::Shift);
        let sup = named(NamedKey::Super);
        let sides = apply_all(&[
            press(&shift, KeyCode::ShiftLeft),
            press(&sup, KeyCode::SuperRight),
            changed(ModifiersState::SHIFT | ModifiersState::SUPER | ModifiersState::ALT),
            SideTrackerEvent::FocusLost,
        ]);
        assert_eq!(sides, SideModifiers::default());
    }

    #[test]
    fn focus_gain_is_not_a_tracker_input() {
        let shift = named(NamedKey::Shift);
        let mut tracker = SideModifierTracker::default();
        tracker.apply(&press(&shift, KeyCode::ShiftLeft));

        assert!(side_event_from_window_event(&WindowEvent::Focused(true)).is_none());
        assert!(side_event_from_window_event(&WindowEvent::RedrawRequested).is_none());
        assert!(matches!(
            side_event_from_window_event(&WindowEvent::Focused(false)),
            Some(SideTrackerEvent::FocusLost)
        ));
        assert_eq!(
            tracker.apply(&changed(ModifiersState::SHIFT)).shift,
            ModifierSide::Left
        );
    }

    #[test]
    fn a_modifiers_changed_window_event_carries_the_aggregate() {
        let event = WindowEvent::ModifiersChanged(Modifiers::from(
            ModifiersState::CONTROL | ModifiersState::ALT,
        ));
        let Some(SideTrackerEvent::ModifiersChanged {
            aggregate,
            platform,
        }) = side_event_from_window_event(&event)
        else {
            unreachable!("a ModifiersChanged window event always converts");
        };
        assert_eq!(aggregate, ModifiersState::CONTROL | ModifiersState::ALT);
        // A `Modifiers` built from an aggregate alone carries no per-side
        // state: where the platform reports sides every one is `None`.
        if cfg!(target_os = "macos") {
            assert_eq!(platform, PlatformSides::Reported(SideModifiers::default()));
        } else {
            assert_eq!(platform, PlatformSides::NotReported);
        }
    }

    #[test]
    fn the_tracker_holds_state_across_applies() {
        let ctrl = named(NamedKey::Control);
        let mut tracker = SideModifierTracker::default();
        assert_eq!(
            tracker.apply(&press(&ctrl, KeyCode::ControlLeft)).control,
            ModifierSide::Left
        );
        assert_eq!(
            tracker.apply(&press(&ctrl, KeyCode::ControlRight)).control,
            ModifierSide::Both
        );
    }

    fn key_at(
        logical: &Key,
        code: KeyCode,
        location: KeyLocation,
        transition: KeyTransition,
    ) -> SideTrackerEvent<'_> {
        SideTrackerEvent::Key {
            logical_key: logical,
            physical_key: PhysicalKey::Code(code),
            location,
            transition,
            repeat: KeyRepeat::First,
        }
    }

    #[test]
    fn hyper_and_meta_presses_are_tracked_by_the_location_of_their_key() {
        let hyper = named(NamedKey::Hyper);
        let meta = named(NamedKey::Meta);
        let sides = apply_all(&[
            key_at(
                &hyper,
                KeyCode::Hyper,
                KeyLocation::Left,
                KeyTransition::Press,
            ),
            key_at(
                &meta,
                KeyCode::Meta,
                KeyLocation::Right,
                KeyTransition::Press,
            ),
        ]);
        assert_eq!(sides.hyper, ModifierSide::Left);
        assert_eq!(sides.meta, ModifierSide::Right);
        assert_eq!(sides.shift, ModifierSide::None);
        assert_eq!(sides.super_key, ModifierSide::None);
    }

    #[test]
    fn a_hyper_press_with_no_location_is_held_with_unknown_side_until_released() {
        let hyper = named(NamedKey::Hyper);
        let press = key_at(
            &hyper,
            KeyCode::Hyper,
            KeyLocation::Standard,
            KeyTransition::Press,
        );
        let release = key_at(
            &hyper,
            KeyCode::Hyper,
            KeyLocation::Standard,
            KeyTransition::Release,
        );
        assert_eq!(apply_all(&[press]).hyper, ModifierSide::Unknown);
        assert_eq!(apply_all(&[press, release]).hyper, ModifierSide::None);
    }

    #[test]
    fn a_hyper_or_meta_release_clears_its_side() {
        let hyper = named(NamedKey::Hyper);
        let meta = named(NamedKey::Meta);
        let both_down = [
            key_at(
                &hyper,
                KeyCode::Hyper,
                KeyLocation::Right,
                KeyTransition::Press,
            ),
            key_at(
                &meta,
                KeyCode::Meta,
                KeyLocation::Left,
                KeyTransition::Press,
            ),
        ];
        let hyper_up = key_at(
            &hyper,
            KeyCode::Hyper,
            KeyLocation::Right,
            KeyTransition::Release,
        );
        let sides = apply_all(&[both_down[0], both_down[1], hyper_up]);
        assert_eq!(sides.hyper, ModifierSide::None);
        assert_eq!(sides.meta, ModifierSide::Left, "Meta is independent");
    }

    #[test]
    fn a_hyper_or_meta_repeat_changes_nothing() {
        let hyper = named(NamedKey::Hyper);
        let repeat = SideTrackerEvent::Key {
            logical_key: &hyper,
            physical_key: PhysicalKey::Code(KeyCode::Hyper),
            location: KeyLocation::Left,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::Repeat,
        };
        assert_eq!(apply_all(&[repeat]).hyper, ModifierSide::None);
        let held = apply_all(&[
            key_at(
                &hyper,
                KeyCode::Hyper,
                KeyLocation::Right,
                KeyTransition::Press,
            ),
            repeat,
        ]);
        assert_eq!(held.hyper, ModifierSide::Right);
    }

    #[test]
    fn modifiers_changed_never_sets_or_clears_hyper_and_meta() {
        let hyper = named(NamedKey::Hyper);
        let meta = named(NamedKey::Meta);
        let held = apply_all(&[
            key_at(
                &hyper,
                KeyCode::Hyper,
                KeyLocation::Left,
                KeyTransition::Press,
            ),
            key_at(
                &meta,
                KeyCode::Meta,
                KeyLocation::Right,
                KeyTransition::Press,
            ),
        ]);
        // An aggregate that names every modifier, and one that names none:
        // neither says anything about Hyper or Meta.
        for aggregate in [ModifiersState::all(), ModifiersState::empty()] {
            let after = next_sides(held, &changed(aggregate));
            assert_eq!(after.hyper, ModifierSide::Left, "{aggregate:?}");
            assert_eq!(after.meta, ModifierSide::Right, "{aggregate:?}");
        }
        // A reporting platform that names no side for them changes nothing.
        let after = next_sides(
            held,
            &reported(ModifiersState::empty(), SideModifiers::default()),
        );
        assert_eq!(after.hyper, ModifierSide::Left);
        assert_eq!(after.meta, ModifierSide::Right);
        // And an aggregate never invents them.
        let invented = apply_all(&[changed(ModifiersState::all())]);
        assert_eq!(invented.hyper, ModifierSide::None);
        assert_eq!(invented.meta, ModifierSide::None);
    }

    #[test]
    fn focus_loss_clears_hyper_and_meta() {
        let hyper = named(NamedKey::Hyper);
        let meta = named(NamedKey::Meta);
        let sides = apply_all(&[
            key_at(
                &hyper,
                KeyCode::Hyper,
                KeyLocation::Left,
                KeyTransition::Press,
            ),
            key_at(
                &meta,
                KeyCode::Meta,
                KeyLocation::Left,
                KeyTransition::Press,
            ),
            SideTrackerEvent::FocusLost,
        ]);
        assert_eq!(sides, SideModifiers::default());
    }

    #[test]
    fn hyper_and_meta_are_classified_by_the_logical_key() {
        // A key physically at the Hyper code that acts as a letter is not Hyper.
        let letter = Key::Character(SmolStr::new("q"));
        assert_eq!(
            apply_all(&[key_at(
                &letter,
                KeyCode::Hyper,
                KeyLocation::Left,
                KeyTransition::Press
            )]),
            SideModifiers::default()
        );
    }

    #[test]
    fn only_none_is_not_held() {
        assert!(!ModifierSide::None.is_held());
        for held in [
            ModifierSide::Left,
            ModifierSide::Right,
            ModifierSide::Both,
            ModifierSide::Unknown,
        ] {
            assert!(held.is_held(), "{held:?} must count as held");
        }
    }
}
