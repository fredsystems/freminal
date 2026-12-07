// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Alt as the `ESC` prefix key for typed text.
//!
//! Whether `Event::Text` becomes `ESC` followed by the text is decided here,
//! from pure inputs: the held modifiers, the host platform and `?1036`. The
//! platform is a parameter, not a `cfg`, so every platform's rule is tested on
//! every platform.
//!
//! On macOS Option composes characters (Option+B types `∫`), so it is the
//! prefix only for the Option keys the `macos_option_as_alt` policy names. The
//! windowing layer applies the same policy to the platform through winit's
//! `WindowExtMacOS::set_option_as_alt`: for a named Option key, and with
//! neither Control nor Command held, winit rewrites the key event so that its
//! text is the base character with Shift applied and Option dropped (Option+B
//! is `b`, Option+Shift+B is `B`). This module adds the prefix under that
//! condition: when winit rewrote the event the text is the base character and
//! gets the prefix; when it did not, the text is composed (`∫`) and is sent as
//! typed.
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

use std::borrow::Cow;

use egui::Modifiers;
use freminal_common::buffer_states::modes::meta_sends_escape::MetaSendsEscape;
use freminal_common::config::MacosOptionAsAlt;
use freminal_terminal_emulator::input::{TerminalInput, collect_alt_text, collect_text};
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

/// The inputs for text typed with `mods` held.
///
/// `policy` is the macOS Option-as-Alt setting and `sides` the per-side
/// modifier state of the key event the text belongs to. On macOS only `policy`
/// and `sides` are read; elsewhere only `mods` is.
///
/// The Alt prefix is built here, as a [`TerminalInput::AltText`], when Alt
/// applies and `?1036` is set; otherwise the text is collected as plain
/// characters, exactly as it was before Alt was considered. The encoder drops
/// the prefix again while a kitty keyboard flag is active.
pub(super) fn text_inputs(
    text: &str,
    mods: Modifiers,
    platform: HostPlatform,
    policy: MacosOptionAsAlt,
    sides: SideModifiers,
    meta_sends_escape: MetaSendsEscape,
) -> Cow<'static, [TerminalInput]> {
    match (
        text_modifier(mods, platform, policy, sides),
        meta_sends_escape,
    ) {
        (TextModifier::AltPrefix, MetaSendsEscape::Set) => collect_alt_text(text),
        _ => collect_text(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::modes::{
        application_escape_key::ApplicationEscapeKey, decbkm::Decbkm, decckm::Decckm, lnm::Lnm,
        s8c1t::S8c1t,
    };
    use freminal_terminal_emulator::input::{KeyEventMeta, TerminalInputPayload};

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

    /// The bytes sent for `inputs` with the given kitty keyboard flags.
    fn encode(inputs: &[TerminalInput], kitty_flags: u32) -> Vec<u8> {
        inputs
            .iter()
            .flat_map(|input| {
                match input.to_payload(
                    Decckm::Ansi,
                    0,
                    ApplicationEscapeKey::Reset,
                    Decbkm::BackarrowSendsDel,
                    Lnm::LineFeed,
                    kitty_flags,
                    S8c1t::SevenBit,
                    &KeyEventMeta::PRESS,
                ) {
                    TerminalInputPayload::Single(b) => vec![b],
                    TerminalInputPayload::Many(bs) => bs.to_vec(),
                    TerminalInputPayload::Owned(bs) => bs,
                }
            })
            .collect()
    }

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
    const BOTH_META: [MetaSendsEscape; 2] = [MetaSendsEscape::Set, MetaSendsEscape::Reset];

    /// What a table row expects the text to be sent as.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Expect {
        /// `ESC` followed by the text.
        Prefixed,
        /// The text alone.
        Plain,
    }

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
        }
    }

    /// Typed with the default policy and no modifier sides: what every case
    /// that does not depend on the macOS policy uses.
    fn typed(
        text: &str,
        mods: Modifiers,
        platform: HostPlatform,
        meta: MetaSendsEscape,
        kitty_flags: u32,
    ) -> Vec<u8> {
        typed_with(
            text,
            mods,
            platform,
            MacosOptionAsAlt::None,
            SideModifiers::default(),
            meta,
            kitty_flags,
        )
    }

    fn typed_with(
        text: &str,
        mods: Modifiers,
        platform: HostPlatform,
        policy: MacosOptionAsAlt,
        sides: SideModifiers,
        meta: MetaSendsEscape,
        kitty_flags: u32,
    ) -> Vec<u8> {
        encode(
            &text_inputs(text, mods, platform, policy, sides, meta),
            kitty_flags,
        )
    }

    /// On macOS with `?1036` set: `text` as sent for `policy` and `sides`.
    fn macos(
        text: &str,
        mods: Modifiers,
        policy: MacosOptionAsAlt,
        sides: SideModifiers,
    ) -> Vec<u8> {
        typed_with(
            text,
            mods,
            HostPlatform::MacOs,
            policy,
            sides,
            MetaSendsEscape::Set,
            0,
        )
    }

    #[test]
    fn alt_text_gets_an_escape_prefix_while_1036_is_set() {
        assert_eq!(
            typed("b", ALT, HostPlatform::Other, MetaSendsEscape::Set, 0),
            b"\x1bb"
        );
    }

    #[test]
    fn alt_text_is_sent_alone_while_1036_is_reset() {
        assert_eq!(
            typed("b", ALT, HostPlatform::Other, MetaSendsEscape::Reset, 0),
            b"b"
        );
    }

    #[test]
    fn text_without_alt_is_never_prefixed() {
        for meta in [MetaSendsEscape::Set, MetaSendsEscape::Reset] {
            assert_eq!(
                typed("b", Modifiers::NONE, HostPlatform::Other, meta, 0),
                b"b"
            );
        }
    }

    #[test]
    fn shifted_alt_text_keeps_its_case_after_the_prefix() {
        assert_eq!(
            typed("B", SHIFT_ALT, HostPlatform::Other, MetaSendsEscape::Set, 0),
            b"\x1bB"
        );
    }

    #[test]
    fn multi_byte_alt_text_gets_one_prefix() {
        let text = "é\u{1f600}";
        let mut expected = vec![0x1b];
        expected.extend_from_slice(text.as_bytes());
        assert_eq!(
            typed(text, ALT, HostPlatform::Other, MetaSendsEscape::Set, 0),
            expected
        );
    }

    #[test]
    fn alt_prefix_is_one_input_so_it_is_not_repeated_per_byte() {
        let inputs = text_inputs(
            "ab",
            ALT,
            HostPlatform::Other,
            MacosOptionAsAlt::None,
            SideModifiers::default(),
            MetaSendsEscape::Set,
        );
        assert_eq!(inputs.len(), 1);
    }

    #[test]
    fn empty_alt_text_sends_nothing() {
        assert!(
            text_inputs(
                "",
                ALT,
                HostPlatform::Other,
                MacosOptionAsAlt::None,
                SideModifiers::default(),
                MetaSendsEscape::Set,
            )
            .is_empty()
        );
    }

    #[test]
    fn any_kitty_flag_leaves_alt_text_unchanged() {
        // 1 = disambiguate, 2 = event types, 8 = report all keys. Each must
        // encode `Alt+text` exactly as the same text typed without Alt.
        for flags in [1_u32, 2, 4, 8, 16, 1 | 2 | 8, 31] {
            for text in ["b", "é", "ab"] {
                let with_alt = typed(text, ALT, HostPlatform::Other, MetaSendsEscape::Set, flags);
                let without_alt = typed(
                    text,
                    Modifiers::NONE,
                    HostPlatform::Other,
                    MetaSendsEscape::Set,
                    flags,
                );
                assert_eq!(with_alt, without_alt, "text {text:?}, kitty flags {flags}");
                assert!(
                    !with_alt.starts_with(b"\x1b") || without_alt.starts_with(b"\x1b"),
                    "no Alt prefix may appear, text {text:?}, kitty flags {flags}"
                );
            }
        }
    }

    #[test]
    fn altgr_text_is_never_prefixed() {
        // Windows reports AltGr as Ctrl+Alt; the text it types goes through
        // as typed, whatever the mode. On macOS the same holds when Control
        // is held with Option, even under the policy that prefixes Option.
        for meta in BOTH_META {
            assert_eq!(
                typed("@", CTRL_ALT, HostPlatform::Other, meta, 0),
                b"@",
                "Other {meta:?}"
            );
            assert_eq!(
                typed_with(
                    "@",
                    CTRL_ALT,
                    HostPlatform::MacOs,
                    MacosOptionAsAlt::Both,
                    option_with(ModifierSide::Left, ModifierSide::Left, ModifierSide::None),
                    meta,
                    0
                ),
                b"@",
                "MacOs {meta:?}"
            );
        }
    }

    #[test]
    fn option_text_on_macos_is_plain_under_the_default_policy_whatever_1036_says() {
        // Under the default `none` policy Option composes characters on
        // macOS; the composed text is sent as typed, with no prefix, in
        // either `?1036` state and whichever Option key is held.
        for meta in BOTH_META {
            for text in ["\u{222b}", "b"] {
                for side in ALL_SIDES {
                    assert_eq!(
                        typed_with(
                            text,
                            ALT,
                            HostPlatform::MacOs,
                            MacosOptionAsAlt::None,
                            option(side),
                            meta,
                            0
                        ),
                        text.as_bytes(),
                        "{text:?} {side:?} {meta:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn alt_text_off_macos_follows_1036() {
        assert_eq!(
            typed("b", ALT, HostPlatform::Other, MetaSendsEscape::Set, 0),
            b"\x1bb"
        );
        assert_eq!(
            typed("b", ALT, HostPlatform::Other, MetaSendsEscape::Reset, 0),
            b"b"
        );
    }

    /// Assert every `(policy, per-side state, egui modifiers, expected)` row
    /// on macOS. The per-side state decides; the egui modifiers are there to
    /// show that they do not.
    fn assert_macos_rows(rows: &[(MacosOptionAsAlt, SideModifiers, Modifiers, Expect)]) {
        for &(policy, sides, mods, expect) in rows {
            let expected: &[u8] = match expect {
                Expect::Prefixed => b"\x1bb",
                Expect::Plain => b"b",
            };
            assert_eq!(
                macos("b", mods, policy, sides),
                expected,
                "{policy:?} {sides:?} {mods:?}"
            );
            // With `?1036` reset nothing is ever prefixed.
            assert_eq!(
                typed_with(
                    "b",
                    mods,
                    HostPlatform::MacOs,
                    policy,
                    sides,
                    MetaSendsEscape::Reset,
                    0
                ),
                b"b",
                "{policy:?} {sides:?} {mods:?} with ?1036 reset"
            );
        }
    }

    #[test]
    fn macos_policy_selects_the_option_side_that_acts_as_alt() {
        use Expect::{Plain, Prefixed};
        use MacosOptionAsAlt as P;
        use ModifierSide as S;
        assert_macos_rows(&[
            // policy none: never.
            (P::None, option(S::None), Modifiers::NONE, Plain),
            (P::None, option(S::Left), ALT, Plain),
            (P::None, option(S::Right), ALT, Plain),
            (P::None, option(S::Both), ALT, Plain),
            (P::None, option(S::Unknown), ALT, Plain),
            // policy left.
            (P::Left, option(S::None), Modifiers::NONE, Plain),
            (P::Left, option(S::Left), ALT, Prefixed),
            (P::Left, option(S::Right), ALT, Plain),
            (P::Left, option(S::Both), ALT, Prefixed),
            (P::Left, option(S::Unknown), ALT, Plain),
            // policy right.
            (P::Right, option(S::None), Modifiers::NONE, Plain),
            (P::Right, option(S::Left), ALT, Plain),
            (P::Right, option(S::Right), ALT, Prefixed),
            (P::Right, option(S::Both), ALT, Prefixed),
            (P::Right, option(S::Unknown), ALT, Plain),
            // policy both: any held Option, side known or not.
            (P::Both, option(S::None), Modifiers::NONE, Plain),
            (P::Both, option(S::Left), ALT, Prefixed),
            (P::Both, option(S::Right), ALT, Prefixed),
            (P::Both, option(S::Both), ALT, Prefixed),
            (P::Both, option(S::Unknown), ALT, Prefixed),
        ]);
    }

    #[test]
    fn macos_control_or_command_on_any_side_blocks_the_prefix() {
        use Expect::Plain;
        use MacosOptionAsAlt as P;
        use ModifierSide as S;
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
        use Expect::{Plain, Prefixed};
        use MacosOptionAsAlt as P;
        use ModifierSide as S;
        assert_macos_rows(&[
            // Shift alone is not Option; Shift with Option keeps the prefix.
            (P::Both, SideModifiers::default(), SHIFT, Plain),
            (P::Both, option(S::Left), SHIFT_ALT, Prefixed),
            (P::Left, option(S::Left), SHIFT_ALT, Prefixed),
            (P::Left, option(S::Right), SHIFT_ALT, Plain),
            // The per-side state wins over egui's modifiers: stale egui
            // modifiers cannot add or remove the prefix.
            (P::Both, option(S::Left), Modifiers::NONE, Prefixed),
            (P::Both, option(S::None), ALT, Plain),
            (P::Both, option(S::Left), CTRL_ALT, Prefixed),
            (P::Both, option(S::Left), CMD_ALT, Prefixed),
            (P::Both, option_with(S::Left, S::Left, S::None), ALT, Plain),
            (P::Both, option_with(S::Left, S::None, S::Left), ALT, Plain),
            (P::Left, option(S::Right), ALT, Plain),
            (P::Left, option(S::Left), SHIFT, Prefixed),
        ]);
    }

    #[test]
    fn other_platform_table_uses_egui_modifiers_and_ignores_policy_and_sides() {
        use Expect::{Plain, Prefixed};
        use ModifierSide as S;
        // (per-side state, egui modifiers, expected) for every policy: off
        // macOS the rule is prefix iff Alt is held and Ctrl is not. Cmd
        // (`mac_cmd`) is not part of that rule and does not block it.
        let rows: &[(SideModifiers, Modifiers, Expect)] = &[
            (SideModifiers::default(), ALT, Prefixed),
            (SideModifiers::default(), SHIFT_ALT, Prefixed),
            (SideModifiers::default(), CMD_ALT, Prefixed),
            (SideModifiers::default(), CTRL_ALT, Plain),
            (SideModifiers::default(), CTRL_CMD_ALT, Plain),
            (SideModifiers::default(), SHIFT, Plain),
            (SideModifiers::default(), Modifiers::NONE, Plain),
            // Sides that say otherwise change nothing.
            (option(S::Left), Modifiers::NONE, Plain),
            (option(S::Unknown), Modifiers::NONE, Plain),
            (option(S::Right), ALT, Prefixed),
            (option_with(S::Left, S::Left, S::Left), ALT, Prefixed),
            (option_with(S::Left, S::Left, S::Left), CTRL_ALT, Plain),
            (option_with(S::None, S::None, S::Left), CMD_ALT, Prefixed),
        ];
        for policy in ALL_POLICIES {
            for &(sides, mods, expect) in rows {
                for meta in BOTH_META {
                    let expected: &[u8] = match (expect, meta) {
                        (Expect::Prefixed, MetaSendsEscape::Set) => b"\x1bb",
                        _ => b"b",
                    };
                    assert_eq!(
                        typed_with("b", mods, HostPlatform::Other, policy, sides, meta, 0),
                        expected,
                        "{policy:?} {sides:?} {mods:?} {meta:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn left_option_under_left_policy_sends_escape_b() {
        assert_eq!(
            macos("b", ALT, MacosOptionAsAlt::Left, option(ModifierSide::Left)),
            b"\x1bb"
        );
    }

    #[test]
    fn shifted_left_option_under_left_policy_keeps_the_upper_case() {
        // winit hands over "B" for Option+Shift+b once it rewrites the event.
        assert_eq!(
            macos(
                "B",
                SHIFT_ALT,
                MacosOptionAsAlt::Left,
                option(ModifierSide::Left)
            ),
            b"\x1bB"
        );
    }

    #[test]
    fn right_option_under_left_policy_sends_the_composed_text() {
        assert_eq!(
            macos(
                "\u{222b}",
                ALT,
                MacosOptionAsAlt::Left,
                option(ModifierSide::Right)
            ),
            "\u{222b}".as_bytes()
        );
    }

    #[test]
    fn left_option_under_right_policy_sends_the_composed_text() {
        assert_eq!(
            macos(
                "\u{222b}",
                ALT,
                MacosOptionAsAlt::Right,
                option(ModifierSide::Left)
            ),
            "\u{222b}".as_bytes()
        );
    }

    #[test]
    fn unknown_side_prefixes_under_both_but_not_under_a_single_side_policy() {
        let unknown = option(ModifierSide::Unknown);
        assert_eq!(macos("b", ALT, MacosOptionAsAlt::Both, unknown), b"\x1bb");
        for policy in [MacosOptionAsAlt::Left, MacosOptionAsAlt::Right] {
            assert_eq!(
                macos("\u{222b}", ALT, policy, unknown),
                "\u{222b}".as_bytes(),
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
                macos("b", ALT, MacosOptionAsAlt::Both, blocked),
                b"b",
                "{blocked:?}"
            );
        }
    }

    #[test]
    fn stale_egui_modifiers_do_not_make_text_prefixed_on_macos() {
        // The last key event left Alt in egui's modifiers, but the record for
        // this text says no Option is held: the text is plain.
        assert_eq!(
            macos("b", ALT, MacosOptionAsAlt::Both, SideModifiers::default()),
            b"b"
        );
    }

    #[test]
    fn kitty_flags_drop_the_macos_option_prefix() {
        for flags in [1_u32, 2, 4, 8, 16, 1 | 2 | 8, 31] {
            for text in ["b", "B", "ab"] {
                let with_option = typed_with(
                    text,
                    ALT,
                    HostPlatform::MacOs,
                    MacosOptionAsAlt::Left,
                    option(ModifierSide::Left),
                    MetaSendsEscape::Set,
                    flags,
                );
                let without_alt = typed(
                    text,
                    Modifiers::NONE,
                    HostPlatform::MacOs,
                    MetaSendsEscape::Set,
                    flags,
                );
                assert_eq!(
                    with_option, without_alt,
                    "text {text:?}, kitty flags {flags}"
                );
            }
        }
    }
}
