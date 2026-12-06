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
//! is `b`, Option+Shift+B is `B`). This module adds the prefix under exactly
//! that condition, so the two never disagree: when winit rewrote the event the
//! text is the base character and gets the prefix; when it did not, the text
//! is composed (`∫`) and is sent as typed. A held Option side that cannot be
//! compared with a `Left` or `Right` policy ([`ModifierSide::Unknown`]) is not
//! a match.
//!
//! Every other platform ignores the policy and treats Alt as the prefix.

use std::borrow::Cow;

use egui::Modifiers;
use freminal_common::buffer_states::modes::meta_sends_escape::MetaSendsEscape;
use freminal_common::config::MacosOptionAsAlt;
use freminal_terminal_emulator::input::{TerminalInput, collect_alt_text, collect_text};
use freminal_windowing::ModifierSide;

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
enum TextModifier {
    /// Alt is held and acts as the prefix key.
    AltPrefix,
    /// The text is typed as it is: no Alt, or not Alt as far as text goes.
    Plain,
}

/// Classify held Option for typed text under `policy`.
///
/// Alt is already known to be held. [`MacosOptionAsAlt::Both`] needs nothing
/// more; `Left` and `Right` need the held side to be that side (or both).
/// [`ModifierSide::Unknown`] and [`ModifierSide::None`] name no side, so they
/// match neither.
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

/// Classify `mods` for typed text.
///
/// Ctrl+Alt is never a prefix: on Windows `AltGr` arrives as Ctrl+Alt and the
/// text it types must reach the application as typed. (On Linux `AltGr` is not
/// Alt at all.) On macOS Option is the prefix only when `policy` names the
/// held Option side and Command is not held, which is when winit rewrites the
/// key event to its base character; Ctrl is excluded above for the same
/// reason. Other platforms ignore `policy` and `alt_side`.
const fn text_modifier(
    mods: Modifiers,
    platform: HostPlatform,
    policy: MacosOptionAsAlt,
    alt_side: ModifierSide,
) -> TextModifier {
    if !mods.alt || mods.ctrl {
        return TextModifier::Plain;
    }
    match platform {
        HostPlatform::MacOs if mods.mac_cmd => TextModifier::Plain,
        HostPlatform::MacOs => option_modifier(policy, alt_side),
        HostPlatform::Other => TextModifier::AltPrefix,
    }
}

/// The inputs for text typed with `mods` held.
///
/// `policy` is the macOS Option-as-Alt setting and `alt_side` the Alt (Option)
/// side held for the key event the text belongs to; neither matters off macOS.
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
    alt_side: ModifierSide,
    meta_sends_escape: MetaSendsEscape,
) -> Cow<'static, [TerminalInput]> {
    match (
        text_modifier(mods, platform, policy, alt_side),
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

    /// Typed with the default policy and no Alt side: what every case that
    /// does not depend on the macOS policy uses.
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
            ModifierSide::None,
            meta,
            kitty_flags,
        )
    }

    fn typed_with(
        text: &str,
        mods: Modifiers,
        platform: HostPlatform,
        policy: MacosOptionAsAlt,
        alt_side: ModifierSide,
        meta: MetaSendsEscape,
        kitty_flags: u32,
    ) -> Vec<u8> {
        encode(
            &text_inputs(text, mods, platform, policy, alt_side, meta),
            kitty_flags,
        )
    }

    /// On macOS with `?1036` set and Alt held: `text` as sent for `policy`
    /// and `alt_side`.
    fn macos(text: &str, mods: Modifiers, policy: MacosOptionAsAlt, side: ModifierSide) -> Vec<u8> {
        typed_with(
            text,
            mods,
            HostPlatform::MacOs,
            policy,
            side,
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
            ModifierSide::None,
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
                ModifierSide::None,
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
        // as typed, whatever the mode.
        for platform in [HostPlatform::Other, HostPlatform::MacOs] {
            for meta in [MetaSendsEscape::Set, MetaSendsEscape::Reset] {
                assert_eq!(
                    typed("@", CTRL_ALT, platform, meta, 0),
                    b"@",
                    "{platform:?} {meta:?}"
                );
            }
        }
    }

    #[test]
    fn option_text_on_macos_is_plain_whatever_1036_says() {
        // Option composes characters on macOS; the composed text is sent as
        // typed, with no prefix, in either `?1036` state.
        for meta in [MetaSendsEscape::Set, MetaSendsEscape::Reset] {
            for text in ["\u{222b}", "b"] {
                assert_eq!(
                    typed(text, ALT, HostPlatform::MacOs, meta, 0),
                    text.as_bytes(),
                    "{text:?} {meta:?}"
                );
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

    #[test]
    fn macos_matrix_prefixes_exactly_when_the_option_key_is_rewritten() {
        // (name, modifiers, whether Ctrl or Cmd is held). Every set holds Alt.
        let modifier_sets = [
            ("Alt", ALT, false),
            ("Alt+Shift", SHIFT_ALT, false),
            ("Ctrl+Alt", CTRL_ALT, true),
            ("Cmd+Alt", CMD_ALT, true),
            ("Ctrl+Cmd+Alt", CTRL_CMD_ALT, true),
        ];
        for policy in ALL_POLICIES {
            for side in ALL_SIDES {
                // The (policy, side) pairs for which the Option key acts as
                // Alt, written out literally.
                let side_matches = match policy {
                    MacosOptionAsAlt::None => false,
                    MacosOptionAsAlt::Left => {
                        matches!(side, ModifierSide::Left | ModifierSide::Both)
                    }
                    MacosOptionAsAlt::Right => {
                        matches!(side, ModifierSide::Right | ModifierSide::Both)
                    }
                    MacosOptionAsAlt::Both => true,
                };
                for (name, mods, blocked) in modifier_sets {
                    for meta in BOTH_META {
                        let prefixed = side_matches && !blocked && meta == MetaSendsEscape::Set;
                        let expected: &[u8] = if prefixed { b"\x1bb" } else { b"b" };
                        assert_eq!(
                            typed_with("b", mods, HostPlatform::MacOs, policy, side, meta, 0),
                            expected,
                            "{policy:?} {side:?} {name} {meta:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn other_platform_matrix_ignores_policy_and_side() {
        // Off macOS the rule is: prefix iff Alt is held, Ctrl is not, and
        // `?1036` is set. Cmd (`mac_cmd`) is not part of that rule and does
        // not block the prefix there.
        let modifier_sets = [
            ("Alt", ALT, true),
            ("Alt+Shift", SHIFT_ALT, true),
            ("Ctrl+Alt", CTRL_ALT, false),
            ("Cmd+Alt", CMD_ALT, true),
            ("Ctrl+Cmd+Alt", CTRL_CMD_ALT, false),
        ];
        for policy in ALL_POLICIES {
            for side in ALL_SIDES {
                for (name, mods, alt_prefix) in modifier_sets {
                    for meta in BOTH_META {
                        let prefixed = alt_prefix && meta == MetaSendsEscape::Set;
                        let expected: &[u8] = if prefixed { b"\x1bb" } else { b"b" };
                        assert_eq!(
                            typed_with("b", mods, HostPlatform::Other, policy, side, meta, 0),
                            expected,
                            "{policy:?} {side:?} {name} {meta:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn left_option_under_left_policy_sends_escape_b() {
        assert_eq!(
            macos("b", ALT, MacosOptionAsAlt::Left, ModifierSide::Left),
            b"\x1bb"
        );
    }

    #[test]
    fn shifted_left_option_under_left_policy_keeps_the_upper_case() {
        // winit hands over "B" for Option+Shift+b once it rewrites the event.
        assert_eq!(
            macos("B", SHIFT_ALT, MacosOptionAsAlt::Left, ModifierSide::Left),
            b"\x1bB"
        );
    }

    #[test]
    fn right_option_under_left_policy_sends_the_composed_text() {
        assert_eq!(
            macos("\u{222b}", ALT, MacosOptionAsAlt::Left, ModifierSide::Right),
            "\u{222b}".as_bytes()
        );
    }

    #[test]
    fn left_option_under_right_policy_sends_the_composed_text() {
        assert_eq!(
            macos("\u{222b}", ALT, MacosOptionAsAlt::Right, ModifierSide::Left),
            "\u{222b}".as_bytes()
        );
    }

    #[test]
    fn both_policy_prefixes_whichever_option_is_held() {
        for side in [
            ModifierSide::Left,
            ModifierSide::Right,
            ModifierSide::Both,
            ModifierSide::Unknown,
        ] {
            assert_eq!(
                macos("b", ALT, MacosOptionAsAlt::Both, side),
                b"\x1bb",
                "{side:?}"
            );
        }
    }

    #[test]
    fn unknown_side_prefixes_under_both_but_not_under_a_single_side_policy() {
        assert_eq!(
            macos("b", ALT, MacosOptionAsAlt::Both, ModifierSide::Unknown),
            b"\x1bb"
        );
        for policy in [MacosOptionAsAlt::Left, MacosOptionAsAlt::Right] {
            assert_eq!(
                macos("\u{222b}", ALT, policy, ModifierSide::Unknown),
                "\u{222b}".as_bytes(),
                "{policy:?}"
            );
        }
    }

    #[test]
    fn both_options_held_match_either_single_side_policy() {
        for policy in [MacosOptionAsAlt::Left, MacosOptionAsAlt::Right] {
            assert_eq!(
                macos("b", ALT, policy, ModifierSide::Both),
                b"\x1bb",
                "{policy:?}"
            );
        }
    }

    #[test]
    fn command_option_is_never_the_prefix_on_macos() {
        for policy in ALL_POLICIES {
            for side in ALL_SIDES {
                assert_eq!(
                    macos("b", CMD_ALT, policy, side),
                    b"b",
                    "{policy:?} {side:?}"
                );
            }
        }
    }

    #[test]
    fn control_option_is_never_the_prefix_on_macos() {
        for policy in ALL_POLICIES {
            for side in ALL_SIDES {
                assert_eq!(
                    macos("b", CTRL_ALT, policy, side),
                    b"b",
                    "{policy:?} {side:?}"
                );
            }
        }
    }

    #[test]
    fn none_policy_never_prefixes_on_macos() {
        for side in ALL_SIDES {
            assert_eq!(
                macos("\u{222b}", ALT, MacosOptionAsAlt::None, side),
                "\u{222b}".as_bytes(),
                "{side:?}"
            );
        }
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
                    ModifierSide::Left,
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
