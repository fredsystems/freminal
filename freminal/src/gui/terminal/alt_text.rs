// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Alt as the `ESC` prefix key for typed text.
//!
//! Whether the modifiers held with typed text act as the Alt prefix is decided
//! here, from pure inputs: the held modifiers and the host platform. The
//! key event builder reads the decision to drop the modifiers that composed
//! the text, and the key encoder adds the `ESC` prefix (while `?1036` is set).
//! The platform is a parameter, not a `cfg`, so every platform's rule is tested
//! on every platform.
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
//! itself, so on macOS this module reads them from the per-side modifier state
//! the window recorded for the same key event ([`SideModifiers`]), not from
//! egui's modifiers: `Event::Text` carries none, and the ones carried over from
//! the last `Event::Key` can be stale. The two agree as long as macOS reports
//! the Option side in the key event's flags. The side comes from the window's
//! per-side tracker, which on macOS takes sides from the Option key's own event
//! and from winit's left/right state; a held Option with no side reported
//! ([`ModifierSide::Unknown`]) is held but matches only the `Both` policy.
//!
//! Every other platform ignores the policy and the sides and uses egui's
//! modifiers: Alt is the prefix unless Ctrl is held (Windows reports `AltGr`
//! as Ctrl+Alt).

use egui::Modifiers;
use freminal_common::config::MacosOptionAsAlt;
use freminal_windowing::{ModifierSide, SideModifiers};

/// The platform whose Alt / Option rules apply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HostPlatform {
    MacOs,
    Other,
}

impl HostPlatform {
    /// The platform this binary runs on.
    pub(super) const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::MacOs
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

/// Classify the held modifiers for typed text.
///
/// Off macOS the rule reads egui's `mods`: Alt without Ctrl is the prefix.
/// Ctrl+Alt is never a prefix because on Windows `AltGr` arrives as Ctrl+Alt
/// and the text it types must reach the application as typed. (On Linux
/// `AltGr` is not Alt at all.)
///
/// On macOS Option composes, so the rule mirrors winit's: the prefix applies
/// only when Option is held, neither Control nor Command is held, and `policy`
/// names the held Option side, all read from `sides`, the state recorded for
/// the key event the text belongs to. An [`ModifierSide::Unknown`] Control or
/// Command counts as held, as it does in winit's aggregate flags.
pub(super) const fn text_modifier(
    mods: Modifiers,
    platform: HostPlatform,
    policy: MacosOptionAsAlt,
    sides: SideModifiers,
) -> TextModifier {
    match platform {
        HostPlatform::Other => {
            if mods.alt && !mods.ctrl {
                TextModifier::AltPrefix
            } else {
                TextModifier::Plain
            }
        }
        HostPlatform::MacOs => {
            if !sides.alt.is_held() || sides.control.is_held() || sides.super_key.is_held() {
                TextModifier::Plain
            } else {
                option_modifier(policy, sides.alt)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALT: Modifiers = Modifiers {
        alt: true,
        ..Modifiers::NONE
    };
    const CTRL_ALT: Modifiers = Modifiers {
        alt: true,
        ctrl: true,
        ..Modifiers::NONE
    };
    const SHIFT_ALT: Modifiers = Modifiers {
        alt: true,
        shift: true,
        ..Modifiers::NONE
    };
    const CMD_ALT: Modifiers = Modifiers {
        alt: true,
        mac_cmd: true,
        command: true,
        ..Modifiers::NONE
    };
    const CTRL_CMD_ALT: Modifiers = Modifiers {
        alt: true,
        ctrl: true,
        mac_cmd: true,
        command: true,
        ..Modifiers::NONE
    };
    const SHIFT: Modifiers = Modifiers {
        shift: true,
        ..Modifiers::NONE
    };

    const ALL_POLICIES: [MacosOptionAsAlt; 4] = [
        MacosOptionAsAlt::None,
        MacosOptionAsAlt::Left,
        MacosOptionAsAlt::Right,
        MacosOptionAsAlt::Both,
    ];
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

    /// The classification on macOS under `policy` for `sides`.
    fn macos(mods: Modifiers, policy: MacosOptionAsAlt, sides: SideModifiers) -> TextModifier {
        text_modifier(mods, HostPlatform::MacOs, policy, sides)
    }

    /// Assert every `(policy, per-side state, egui modifiers, expected)` row
    /// on macOS. The per-side state decides; the egui modifiers are there to
    /// show that they do not.
    fn assert_macos_rows(rows: &[(MacosOptionAsAlt, SideModifiers, Modifiers, TextModifier)]) {
        for &(policy, sides, mods, expected) in rows {
            assert_eq!(
                macos(mods, policy, sides),
                expected,
                "{policy:?} {sides:?} {mods:?}"
            );
        }
    }

    #[test]
    fn alt_is_the_prefix_off_macos() {
        assert_eq!(
            text_modifier(
                ALT,
                HostPlatform::Other,
                MacosOptionAsAlt::None,
                SideModifiers::default()
            ),
            TextModifier::AltPrefix
        );
    }

    #[test]
    fn text_without_alt_is_never_the_prefix() {
        for platform in [HostPlatform::Other, HostPlatform::MacOs] {
            assert_eq!(
                text_modifier(
                    Modifiers::NONE,
                    platform,
                    MacosOptionAsAlt::Both,
                    SideModifiers::default()
                ),
                TextModifier::Plain,
                "{platform:?}"
            );
        }
    }

    #[test]
    fn shifted_alt_is_still_the_prefix_off_macos() {
        assert_eq!(
            text_modifier(
                SHIFT_ALT,
                HostPlatform::Other,
                MacosOptionAsAlt::None,
                SideModifiers::default()
            ),
            TextModifier::AltPrefix
        );
    }

    #[test]
    fn altgr_as_ctrl_alt_is_never_the_prefix() {
        // Windows reports AltGr as Ctrl+Alt; the text it types is not an Alt
        // chord. On macOS the same holds when Control is held with Option,
        // even under the policy that treats Option as Alt.
        assert_eq!(
            text_modifier(
                CTRL_ALT,
                HostPlatform::Other,
                MacosOptionAsAlt::None,
                SideModifiers::default()
            ),
            TextModifier::Plain
        );
        assert_eq!(
            macos(
                CTRL_ALT,
                MacosOptionAsAlt::Both,
                option_with(ModifierSide::Left, ModifierSide::Left, ModifierSide::None)
            ),
            TextModifier::Plain
        );
    }

    #[test]
    fn option_on_macos_is_plain_under_the_default_policy() {
        // Under the default `none` policy Option composes characters on
        // macOS, whichever Option key is held.
        for side in ALL_SIDES {
            assert_eq!(
                macos(ALT, MacosOptionAsAlt::None, option(side)),
                TextModifier::Plain,
                "{side:?}"
            );
        }
    }

    #[test]
    fn macos_policy_selects_the_option_side_that_acts_as_alt() {
        use MacosOptionAsAlt as P;
        use ModifierSide as S;
        use TextModifier::{AltPrefix, Plain};
        assert_macos_rows(&[
            // policy none: never.
            (P::None, option(S::None), Modifiers::NONE, Plain),
            (P::None, option(S::Left), ALT, Plain),
            (P::None, option(S::Right), ALT, Plain),
            (P::None, option(S::Both), ALT, Plain),
            (P::None, option(S::Unknown), ALT, Plain),
            // policy left.
            (P::Left, option(S::None), Modifiers::NONE, Plain),
            (P::Left, option(S::Left), ALT, AltPrefix),
            (P::Left, option(S::Right), ALT, Plain),
            (P::Left, option(S::Both), ALT, AltPrefix),
            (P::Left, option(S::Unknown), ALT, Plain),
            // policy right.
            (P::Right, option(S::None), Modifiers::NONE, Plain),
            (P::Right, option(S::Left), ALT, Plain),
            (P::Right, option(S::Right), ALT, AltPrefix),
            (P::Right, option(S::Both), ALT, AltPrefix),
            (P::Right, option(S::Unknown), ALT, Plain),
            // policy both: any held Option, side known or not.
            (P::Both, option(S::None), Modifiers::NONE, Plain),
            (P::Both, option(S::Left), ALT, AltPrefix),
            (P::Both, option(S::Right), ALT, AltPrefix),
            (P::Both, option(S::Both), ALT, AltPrefix),
            (P::Both, option(S::Unknown), ALT, AltPrefix),
        ]);
    }

    #[test]
    fn macos_control_or_command_on_any_side_blocks_the_prefix() {
        use MacosOptionAsAlt as P;
        use ModifierSide as S;
        use TextModifier::Plain;
        assert_macos_rows(&[
            // Control held on any side blocks the prefix.
            (
                P::Both,
                option_with(S::Left, S::Left, S::None),
                CTRL_ALT,
                Plain,
            ),
            (
                P::Both,
                option_with(S::Left, S::Right, S::None),
                CTRL_ALT,
                Plain,
            ),
            (
                P::Both,
                option_with(S::Left, S::Both, S::None),
                CTRL_ALT,
                Plain,
            ),
            (
                P::Both,
                option_with(S::Left, S::Unknown, S::None),
                CTRL_ALT,
                Plain,
            ),
            (
                P::Left,
                option_with(S::Left, S::Left, S::None),
                CTRL_ALT,
                Plain,
            ),
            // Command held on any side blocks the prefix.
            (
                P::Both,
                option_with(S::Left, S::None, S::Left),
                CMD_ALT,
                Plain,
            ),
            (
                P::Both,
                option_with(S::Left, S::None, S::Right),
                CMD_ALT,
                Plain,
            ),
            (
                P::Both,
                option_with(S::Left, S::None, S::Both),
                CMD_ALT,
                Plain,
            ),
            (
                P::Both,
                option_with(S::Left, S::None, S::Unknown),
                CMD_ALT,
                Plain,
            ),
            (
                P::Left,
                option_with(S::Left, S::None, S::Left),
                CMD_ALT,
                Plain,
            ),
            (
                P::Both,
                option_with(S::Left, S::Left, S::Left),
                CTRL_CMD_ALT,
                Plain,
            ),
        ]);
    }

    #[test]
    fn macos_shift_is_not_option_and_the_sides_win_over_egui_modifiers() {
        use MacosOptionAsAlt as P;
        use ModifierSide as S;
        use TextModifier::{AltPrefix, Plain};
        assert_macos_rows(&[
            // Shift alone is not Option; Shift with Option keeps the prefix.
            (P::Both, SideModifiers::default(), SHIFT, Plain),
            (P::Both, option(S::Left), SHIFT_ALT, AltPrefix),
            (P::Left, option(S::Left), SHIFT_ALT, AltPrefix),
            (P::Left, option(S::Right), SHIFT_ALT, Plain),
            // The per-side state wins over egui's modifiers: stale egui
            // modifiers cannot add or remove the prefix.
            (P::Both, option(S::Left), Modifiers::NONE, AltPrefix),
            (P::Both, option(S::None), ALT, Plain),
            (P::Both, option(S::Left), CTRL_ALT, AltPrefix),
            (P::Both, option(S::Left), CMD_ALT, AltPrefix),
            (P::Both, option_with(S::Left, S::Left, S::None), ALT, Plain),
            (P::Both, option_with(S::Left, S::None, S::Left), ALT, Plain),
            (P::Left, option(S::Right), ALT, Plain),
            (P::Left, option(S::Left), SHIFT, AltPrefix),
        ]);
    }

    #[test]
    fn other_platform_table_uses_egui_modifiers_and_ignores_policy_and_sides() {
        use ModifierSide as S;
        use TextModifier::{AltPrefix, Plain};
        // (per-side state, egui modifiers, expected) for every policy: off
        // macOS the rule is prefix iff Alt is held and Ctrl is not. Cmd
        // (`mac_cmd`) is not part of that rule and does not block it.
        let rows: &[(SideModifiers, Modifiers, TextModifier)] = &[
            (SideModifiers::default(), ALT, AltPrefix),
            (SideModifiers::default(), SHIFT_ALT, AltPrefix),
            (SideModifiers::default(), CMD_ALT, AltPrefix),
            (SideModifiers::default(), CTRL_ALT, Plain),
            (SideModifiers::default(), CTRL_CMD_ALT, Plain),
            (SideModifiers::default(), SHIFT, Plain),
            (SideModifiers::default(), Modifiers::NONE, Plain),
            // Sides that say otherwise change nothing.
            (option(S::Left), Modifiers::NONE, Plain),
            (option(S::Unknown), Modifiers::NONE, Plain),
            (option(S::Right), ALT, AltPrefix),
            (option_with(S::Left, S::Left, S::Left), ALT, AltPrefix),
            (option_with(S::Left, S::Left, S::Left), CTRL_ALT, Plain),
            (option_with(S::None, S::None, S::Left), CMD_ALT, AltPrefix),
        ];
        for policy in ALL_POLICIES {
            for &(sides, mods, expected) in rows {
                assert_eq!(
                    text_modifier(mods, HostPlatform::Other, policy, sides),
                    expected,
                    "{policy:?} {sides:?} {mods:?}"
                );
            }
        }
    }

    #[test]
    fn left_option_under_left_policy_is_alt() {
        assert_eq!(
            macos(ALT, MacosOptionAsAlt::Left, option(ModifierSide::Left)),
            TextModifier::AltPrefix
        );
    }

    #[test]
    fn shifted_left_option_under_left_policy_is_alt() {
        // winit hands over "B" for Option+Shift+b once it rewrites the event.
        assert_eq!(
            macos(
                SHIFT_ALT,
                MacosOptionAsAlt::Left,
                option(ModifierSide::Left)
            ),
            TextModifier::AltPrefix
        );
    }

    #[test]
    fn the_other_option_key_composes_text() {
        for (policy, side) in [
            (MacosOptionAsAlt::Left, ModifierSide::Right),
            (MacosOptionAsAlt::Right, ModifierSide::Left),
        ] {
            assert_eq!(
                macos(ALT, policy, option(side)),
                TextModifier::Plain,
                "{policy:?} {side:?}"
            );
        }
    }

    #[test]
    fn unknown_side_is_alt_under_both_but_not_under_a_single_side_policy() {
        let unknown = option(ModifierSide::Unknown);
        assert_eq!(
            macos(ALT, MacosOptionAsAlt::Both, unknown),
            TextModifier::AltPrefix
        );
        for policy in [MacosOptionAsAlt::Left, MacosOptionAsAlt::Right] {
            assert_eq!(
                macos(ALT, policy, unknown),
                TextModifier::Plain,
                "{policy:?}"
            );
        }
    }

    #[test]
    fn unknown_control_or_command_blocks_the_macos_prefix() {
        // winit's aggregate Control / Command flags are set whatever side is
        // known, so an unknown side still blocks.
        for blocked in [
            option_with(
                ModifierSide::Left,
                ModifierSide::Unknown,
                ModifierSide::None,
            ),
            option_with(
                ModifierSide::Left,
                ModifierSide::None,
                ModifierSide::Unknown,
            ),
        ] {
            assert_eq!(
                macos(ALT, MacosOptionAsAlt::Both, blocked),
                TextModifier::Plain,
                "{blocked:?}"
            );
        }
    }

    #[test]
    fn stale_egui_modifiers_do_not_make_text_alt_on_macos() {
        // The last key event left Alt in egui's modifiers, but the record for
        // this text says no Option is held: the text is plain.
        assert_eq!(
            macos(ALT, MacosOptionAsAlt::Both, SideModifiers::default()),
            TextModifier::Plain
        );
    }
}
