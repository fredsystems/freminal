// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Alt as the `ESC` prefix key for typed text, on macOS.
//!
//! Whether the modifiers held with typed text act as the Alt prefix is decided
//! on macOS here, from pure inputs: the `macos_option_as_alt` policy and the
//! per-side modifier state. The key event builder reads the decision to drop the
//! modifiers that composed the text, and the key encoder adds the `ESC` prefix
//! (while `?1036` is set). The platform rule is not a `cfg`, so it is tested on
//! every platform.
//!
//! On macOS Option composes characters (Option+B types `∫`), so it is the
//! prefix only for the Option keys the `macos_option_as_alt` policy names. The
//! windowing layer applies the same policy to the platform through winit's
//! `WindowExtMacOS::set_option_as_alt`: for a named Option key, and with
//! neither Control nor Command held, winit rewrites the key event so that its
//! text is the base character with Shift applied and Option dropped (Option+B
//! is `b`, Option+Shift+B is `B`). This module reports Option as Alt under
//! that condition: when winit rewrote the event the text is the base character
//! and Alt stays held; when it did not, the text is composed (`∫`) and is sent
//! as typed.
//!
//! winit reads Option, Control and Command from the flags of the key event
//! itself, so this module reads them from the per-side modifier state the window
//! recorded for the same key event ([`SideModifiers`]), not from egui's
//! modifiers: `Event::Text` carries none, and the ones carried over from the
//! last `Event::Key` can be stale. The two agree as long as macOS reports the
//! Option side in the key event's flags. The side comes from the window's
//! per-side tracker, which on macOS takes sides from the Option key's own event
//! and from winit's left/right state; a held Option with no side reported
//! ([`ModifierSide::Unknown`]) is held but matches only the `Both` policy.
//!
//! Every other platform ignores the policy and the sides. On Windows the key
//! event builder drops Ctrl and Alt when together they composed the text, because
//! Windows reports `AltGr` as Ctrl+Alt. On Linux and the BSDs `AltGr` is its own
//! key and Ctrl and Alt never compose text, so the builder keeps both.

use freminal_common::config::MacosOptionAsAlt;
use freminal_windowing::{ModifierSide, SideModifiers};

/// The platform whose Alt / Option rules apply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HostPlatform {
    /// Windows, which reports `AltGr` as Ctrl+Alt.
    Windows,
    /// macOS, where Option composes characters.
    MacOs,
    /// Linux and the BSDs, where `AltGr` is a key of its own.
    Other,
}

impl HostPlatform {
    /// The platform this binary runs on.
    pub(super) const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::MacOs
    } else if cfg!(target_os = "windows") {
        Self::Windows
    } else {
        Self::Other
    };
}

/// What the held modifiers make of the text typed with them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TextModifier {
    /// Alt is held and acts as the prefix key.
    AltPrefix,
    /// The text is typed as it is: no Alt, or not Alt as far as text goes.
    Plain,
}

/// Classify held Option for typed text under `policy`.
///
/// Option is already known to be held. [`MacosOptionAsAlt::Both`] needs
/// nothing more; `Left` and `Right` need the held side to be that side (or
/// both). [`ModifierSide::Unknown`] and [`ModifierSide::None`] name no side,
/// so they match neither.
const fn option_modifier(policy: MacosOptionAsAlt, alt_side: ModifierSide) -> TextModifier {
    match (policy, alt_side) {
        (MacosOptionAsAlt::Both, _)
        | (MacosOptionAsAlt::Left, ModifierSide::Left | ModifierSide::Both)
        | (MacosOptionAsAlt::Right, ModifierSide::Right | ModifierSide::Both) => {
            TextModifier::AltPrefix
        }
        _ => TextModifier::Plain,
    }
}

/// Classify the held modifiers for typed text on macOS.
///
/// Option composes, so the rule mirrors winit's: the prefix applies only when
/// Option is held, neither Control nor Command is held, and `policy` names the
/// held Option side, all read from `sides`, the state recorded for the key event
/// the text belongs to. An [`ModifierSide::Unknown`] Control or Command counts
/// as held, as it does in winit's aggregate flags.
pub(super) const fn text_modifier(policy: MacosOptionAsAlt, sides: SideModifiers) -> TextModifier {
    if !sides.alt.is_held() || sides.control.is_held() || sides.super_key.is_held() {
        TextModifier::Plain
    } else {
        option_modifier(policy, sides.alt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_SIDES: [ModifierSide; 5] = [
        ModifierSide::None,
        ModifierSide::Left,
        ModifierSide::Right,
        ModifierSide::Both,
        ModifierSide::Unknown,
    ];

    /// Per-side state with only Option held, on `alt`.
    const fn option(alt: ModifierSide) -> SideModifiers {
        option_with(alt, ModifierSide::None, ModifierSide::None)
    }

    /// Per-side state with Option on `alt`, Control on `control` and Command
    /// on `command`.
    const fn option_with(
        alt: ModifierSide,
        control: ModifierSide,
        command: ModifierSide,
    ) -> SideModifiers {
        SideModifiers {
            shift: ModifierSide::None,
            control,
            alt,
            super_key: command,
            hyper: ModifierSide::None,
            meta: ModifierSide::None,
        }
    }

    /// Assert every `(policy, per-side state, expected)` row.
    fn assert_rows(rows: &[(MacosOptionAsAlt, SideModifiers, TextModifier)]) {
        for &(policy, sides, expected) in rows {
            assert_eq!(
                text_modifier(policy, sides),
                expected,
                "{policy:?} {sides:?}"
            );
        }
    }

    #[test]
    fn text_without_option_is_never_the_prefix() {
        for policy in [
            MacosOptionAsAlt::None,
            MacosOptionAsAlt::Left,
            MacosOptionAsAlt::Right,
            MacosOptionAsAlt::Both,
        ] {
            assert_eq!(
                text_modifier(policy, SideModifiers::default()),
                TextModifier::Plain,
                "{policy:?}"
            );
        }
    }

    #[test]
    fn option_is_plain_under_the_default_policy() {
        // Under the default `none` policy Option composes characters on
        // macOS, whichever Option key is held.
        for side in ALL_SIDES {
            assert_eq!(
                text_modifier(MacosOptionAsAlt::None, option(side)),
                TextModifier::Plain,
                "{side:?}"
            );
        }
    }

    #[test]
    fn the_policy_selects_the_option_side_that_acts_as_alt() {
        use MacosOptionAsAlt as P;
        use ModifierSide as S;
        use TextModifier::{AltPrefix, Plain};
        assert_rows(&[
            // policy none: never.
            (P::None, option(S::None), Plain),
            (P::None, option(S::Left), Plain),
            (P::None, option(S::Right), Plain),
            (P::None, option(S::Both), Plain),
            (P::None, option(S::Unknown), Plain),
            // policy left.
            (P::Left, option(S::None), Plain),
            (P::Left, option(S::Left), AltPrefix),
            (P::Left, option(S::Right), Plain),
            (P::Left, option(S::Both), AltPrefix),
            (P::Left, option(S::Unknown), Plain),
            // policy right.
            (P::Right, option(S::None), Plain),
            (P::Right, option(S::Left), Plain),
            (P::Right, option(S::Right), AltPrefix),
            (P::Right, option(S::Both), AltPrefix),
            (P::Right, option(S::Unknown), Plain),
            // policy both: any held Option, side known or not.
            (P::Both, option(S::None), Plain),
            (P::Both, option(S::Left), AltPrefix),
            (P::Both, option(S::Right), AltPrefix),
            (P::Both, option(S::Both), AltPrefix),
            (P::Both, option(S::Unknown), AltPrefix),
        ]);
    }

    #[test]
    fn control_or_command_on_any_side_blocks_the_prefix() {
        use MacosOptionAsAlt as P;
        use ModifierSide as S;
        use TextModifier::Plain;
        assert_rows(&[
            // Control held on any side blocks the prefix.
            (P::Both, option_with(S::Left, S::Left, S::None), Plain),
            (P::Both, option_with(S::Left, S::Right, S::None), Plain),
            (P::Both, option_with(S::Left, S::Both, S::None), Plain),
            (P::Both, option_with(S::Left, S::Unknown, S::None), Plain),
            (P::Left, option_with(S::Left, S::Left, S::None), Plain),
            // Command held on any side blocks the prefix.
            (P::Both, option_with(S::Left, S::None, S::Left), Plain),
            (P::Both, option_with(S::Left, S::None, S::Right), Plain),
            (P::Both, option_with(S::Left, S::None, S::Both), Plain),
            (P::Both, option_with(S::Left, S::None, S::Unknown), Plain),
            (P::Left, option_with(S::Left, S::None, S::Left), Plain),
            (P::Both, option_with(S::Left, S::Left, S::Left), Plain),
        ]);
    }

    #[test]
    fn shift_does_not_change_the_decision() {
        // winit hands over "B" for Option+Shift+b once it rewrites the event.
        let shifted_left_option = SideModifiers {
            shift: ModifierSide::Left,
            ..option(ModifierSide::Left)
        };
        assert_eq!(
            text_modifier(MacosOptionAsAlt::Left, shifted_left_option),
            TextModifier::AltPrefix
        );
        let shifted_right_option = SideModifiers {
            shift: ModifierSide::Left,
            ..option(ModifierSide::Right)
        };
        assert_eq!(
            text_modifier(MacosOptionAsAlt::Left, shifted_right_option),
            TextModifier::Plain
        );
    }

    #[test]
    fn the_other_option_key_composes_text() {
        for (policy, side) in [
            (MacosOptionAsAlt::Left, ModifierSide::Right),
            (MacosOptionAsAlt::Right, ModifierSide::Left),
        ] {
            assert_eq!(
                text_modifier(policy, option(side)),
                TextModifier::Plain,
                "{policy:?} {side:?}"
            );
        }
    }

    #[test]
    fn unknown_side_is_alt_under_both_but_not_under_a_single_side_policy() {
        let unknown = option(ModifierSide::Unknown);
        assert_eq!(
            text_modifier(MacosOptionAsAlt::Both, unknown),
            TextModifier::AltPrefix
        );
        for policy in [MacosOptionAsAlt::Left, MacosOptionAsAlt::Right] {
            assert_eq!(
                text_modifier(policy, unknown),
                TextModifier::Plain,
                "{policy:?}"
            );
        }
    }
}
