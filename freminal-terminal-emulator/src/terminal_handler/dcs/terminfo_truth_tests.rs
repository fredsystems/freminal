// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The table of truth: `res/freminal.ti` against what freminal actually does.
//!
//! The terminfo entry makes claims the code must back: XTGETTCAP answers
//! (`lookup_termcap` in `dcs.rs`) and key sequences (`KeyEvent::encode`).  These
//! tests parse the entry and fail when either side drifts.

use std::collections::BTreeMap;

use freminal_common::buffer_states::modes::{
    application_escape_key::ApplicationEscapeKey, decanm::Decanm, decbkm::Decbkm, decckm::Decckm,
    keypad::KeypadMode, lnm::Lnm, meta_sends_escape::MetaSendsEscape, s8c1t::S8c1t,
};
use freminal_common::terminfo_source::{FREMINAL_TI, parse_terminfo_entry};

use super::TerminalHandler;
use crate::input::{
    EncodeModes, FocusReport, FunctionKeyNumber, FunctionalKey, KeyEvent, KeyEventType, KeyId,
    KeyModifiers, KeypadKey, TerminalInputPayload,
};

/// The `TERM` handed to `lookup_termcap` where the test is not about `TN`.
const TEST_TERM: &str = "xterm-freminal";

const DCS_SOURCE: &str = include_str!("../dcs.rs");

/// The terminfo capability a termcap alias names.
const TERMCAP_ALIASES: [(&str, &str); 4] = [
    ("Co", "colors"),
    ("ut", "bce"),
    ("SF", "indn"),
    ("SR", "rin"), // codespell:ignore rin
];

/// Names `lookup_termcap` answers that are not capabilities of the entry.
const XTGETTCAP_ONLY: [(&str, &str); 4] = [
    (
        "TN",
        "the terminal name is the value of $TERM, not a terminfo capability",
    ),
    (
        "RGB",
        "xterm's termcap flag; the terminfo string form is unverified, so the entry omits it",
    ),
    (
        "query-os-name",
        "kitty/foot extension, not a terminfo capability",
    ),
    (
        "query-os_name",
        "spelling alias of query-os-name, not a terminfo capability",
    ),
];

/// Capabilities that the entry declares and XTGETTCAP does not
/// answer, because no known client queries them over XTGETTCAP. Every
/// name starting with `k` (key capabilities) is covered by
/// `is_key_capability` instead of being listed here.
const TERMINFO_ONLY: &[&str] = &[
    "am", "ccc", "hs", "mc5i", "mir", "msgr", "npc", "xenl", "AX", "XF", "cols", "it", "lines",
    "pairs", "acsc", "bel", "blink", "bold", "cbt", "civis", "clear", "cnorm", "cr", "csr", "cub",
    "cub1", "cud", "cud1", "cuf", "cuf1", "cup", "cuu", "cuu1", "cvvis", "dch", "dch1", "dim",
    "dl", "dl1", "dsl", "ech", "ed", "el", "el1", "flash", "fsl", "home", "hpa", "ht", "hts",
    "ich", "il", "il1", "ind", "initc", "invis", "nel", "oc", "op", "rc", "rep", "rev", "ri",
    "ritm", "rmacs", "rmam", "rmcup", "rmir", "rmso", "rmul", "rs1", "sc", "setab", "setaf", "sgr",
    "sgr0", "sitm", "smacs", "smam", "smcup", "smir", "smso", "smul", "tbc", "tsl", "u6", "u7",
    "u8", "u9", "vpa", "BD", "BE", "Cr", "Cs", "E3", "PE", "PS", "Sync", "XM", "XR", "fd", "fe",
    "rmxx", "smxx",
];

/// Capabilities deliberately absent from the entry.
const NOT_IN_ENTRY: [(&str, &str); 10] = [
    ("km", "Alt sends no 8th bit and there is no ?1034"),
    ("ich1", "no reference entry declares it"),
    ("RGB", "string form unverified"),
    ("xm", "mouse report template unverified"),
    ("RV", "secondary DA reply template unverified"),
    ("is2", "initialisation string unverified"),
    ("rs2", "reset string unverified"),
    ("smglp", "DECSLRM argument handling unverified"),
    ("smglr", "DECSLRM argument handling unverified"),
    ("smgrp", "DECSLRM argument handling unverified"),
];

fn is_key_capability(name: &str) -> bool {
    name.starts_with('k')
}

/// The names `lookup_termcap` answers, read from its match arms so that
/// a newly added arm cannot escape the table-of-truth test.
///
/// The scan only understands one-line arms (`"a" | "b" => value,`). The match
/// body is checked line by line so an arm in any other shape fails loudly
/// instead of being skipped: a line holding `=>` must be a whole arm, and no
/// line may start a pattern without finishing it or continue one.
fn xtgettcap_answered_names() -> Vec<&'static str> {
    let Some(start) = DCS_SOURCE.find("fn lookup_termcap<'a>(name: &str") else {
        panic!("lookup_termcap not found");
    };
    let function = &DCS_SOURCE[start..];
    let Some(open) = function.find("match name {") else {
        panic!("lookup_termcap has no `match name {{`");
    };
    let body = &function[open + "match name {".len()..];
    let Some(end) = body.find("_ => None,") else {
        panic!("lookup_termcap has no fallback arm");
    };

    let mut names = Vec::new();
    for line in body[..end].lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let Some((patterns, _value)) = line.split_once("=>") else {
            panic!("match arm the scan does not understand (no `=>` on its line): {line:?}");
        };
        assert!(
            !line.ends_with("=>") && !line.ends_with('|'),
            "multi-line match arm the scan does not understand: {line:?}"
        );
        for pattern in patterns.split('|') {
            let pattern = pattern.trim();
            let Some(name) = pattern
                .strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"'))
            else {
                panic!("match arm pattern the scan does not understand: {pattern:?} in {line:?}");
            };
            assert!(
                !name.contains('"') && !name.is_empty(),
                "unsupported pattern {pattern:?} in {line:?}"
            );
            names.push(name);
        }
    }
    names
}

fn freminal_entry() -> BTreeMap<String, String> {
    parse_terminfo_entry(FREMINAL_TI, "xterm-freminal").1
}

#[test]
fn terminfo_header_names_are_a_phrase() {
    let (names, _) = parse_terminfo_entry(FREMINAL_TI, "xterm-freminal");
    assert_eq!(
        names.split('|').collect::<Vec<_>>(),
        ["xterm-freminal", "freminal", "Freminal terminal emulator"]
    );
}

#[test]
fn xtgettcap_answers_match_the_terminfo_entry() {
    let entry = freminal_entry();
    let answered = xtgettcap_answered_names();
    assert!(answered.len() > 20, "scan of lookup_termcap failed");

    for (name, reason) in XTGETTCAP_ONLY {
        assert!(
            answered.contains(&name),
            "{name} is listed as XTGETTCAP-only but is not answered ({reason})"
        );
        assert!(
            !entry.contains_key(name),
            "{name} is listed as XTGETTCAP-only but the entry declares it ({reason})"
        );
    }

    for name in answered {
        if XTGETTCAP_ONLY.iter().any(|(only, _)| *only == name) {
            continue;
        }
        let terminfo_name = TERMCAP_ALIASES
            .iter()
            .find(|(alias, _)| *alias == name)
            .map_or(name, |(_, terminfo)| *terminfo);
        assert_eq!(
            entry.get(terminfo_name).map(String::as_str),
            TerminalHandler::lookup_termcap(name, TEST_TERM),
            "XTGETTCAP {name} disagrees with {terminfo_name} in res/freminal.ti"
        );
    }
}

#[test]
fn terminfo_entry_capabilities_are_answered_identically_or_terminfo_only() {
    let entry = freminal_entry();

    for (name, value) in &entry {
        let mut candidates = vec![name.as_str()];
        candidates.extend(
            TERMCAP_ALIASES
                .iter()
                .filter(|(_, terminfo)| terminfo == name)
                .map(|(alias, _)| *alias),
        );
        let answers = candidates
            .iter()
            .filter_map(|candidate| TerminalHandler::lookup_termcap(candidate, TEST_TERM))
            .collect::<Vec<_>>();

        if answers.is_empty() {
            assert!(
                is_key_capability(name) || TERMINFO_ONLY.contains(&name.as_str()),
                "{name} is in res/freminal.ti but neither answered by XTGETTCAP nor \
                 listed in TERMINFO_ONLY"
            );
        } else {
            for answer in answers {
                assert_eq!(answer, value, "{name} in res/freminal.ti disagrees");
            }
        }
    }

    for name in TERMINFO_ONLY.iter().copied() {
        assert!(entry.contains_key(name), "stale TERMINFO_ONLY name {name}");
        assert_eq!(
            TerminalHandler::lookup_termcap(name, TEST_TERM),
            None,
            "{name} is answered by XTGETTCAP, so it is not terminfo-only"
        );
    }
}

#[test]
fn terminfo_entry_omits_unimplemented_and_unverified_capabilities() {
    let entry = freminal_entry();
    for (name, reason) in NOT_IN_ENTRY {
        assert!(!entry.contains_key(name), "{name} must stay out: {reason}");
    }

    assert_eq!(
        entry.get("acsc").map(String::as_str),
        Some("``aaffggiijjkkllmmnnooppqqrrssttuuvvwwxxyyzz{{||}}~~"),
        "acsc must equal infocmp -x xterm-256color"
    );
}

/// SGR 8 conceals text, so the entry declares `invis` and the conceal part of
/// `sgr`, with the values xterm-256color has.
#[test]
fn terminfo_entry_declares_conceal() {
    let entry = freminal_entry();
    assert_eq!(
        entry.get("invis").map(String::as_str),
        Some("\x1b[8m"),
        "invis must be SGR 8"
    );
    let sgr = entry.get("sgr").map_or("", String::as_str);
    assert!(
        sgr.ends_with("%?%p7%t;8%;m"),
        "sgr must set SGR 8 from parameter 7, last, as xterm-256color does: {sgr}"
    );
}

/// Key capabilities the entry declares that the key encoder does not send, so
/// the table-of-truth check leaves them unasserted. Each needs a reason; a name
/// that stops being declared, or that becomes checkable, fails the test.
const DECLARED_NOT_SENT: [(&str, &str); 1] = [(
    "kmous",
    "not a key: the mouse-report prefix, produced by the mouse encoder rather than the \
     keyboard encoder",
)];

/// The bytes of an encoder payload.
fn payload_bytes(payload: TerminalInputPayload) -> Vec<u8> {
    match payload {
        TerminalInputPayload::Single(b) => vec![b],
        TerminalInputPayload::Many(bs) => bs.to_vec(),
        TerminalInputPayload::Owned(bs) => bs,
    }
}

/// The modes a key is encoded under: the defaults, except the two the key
/// capabilities depend on.
const fn encode_modes(decckm: Decckm, keypad: KeypadMode) -> EncodeModes {
    EncodeModes {
        cursor_key_app_mode: decckm,
        keypad_app_mode: keypad,
        modify_other_keys: 0,
        application_escape_key: ApplicationEscapeKey::Reset,
        backarrow_sends_bs: Decbkm::BackarrowSendsDel,
        line_feed_mode: Lnm::LineFeed,
        s8c1t: S8c1t::SevenBit,
        kitty_keyboard_flags: 0,
        meta_sends_escape: MetaSendsEscape::Set,
        vt52: Decanm::Ansi,
    }
}

/// The bytes `KeyEvent::encode` gives for a press of `key` with `held`
/// modifiers under the modes `under`.
fn key_bytes(key: FunctionalKey, held: KeyModifiers, under: &EncodeModes) -> Vec<u8> {
    let event = KeyEvent {
        key: KeyId::Functional(key),
        mods: held,
        event: KeyEventType::Press,
        text: None,
    };
    payload_bytes(event.encode(under))
}

/// Modifiers for the xterm parameter `n` (`n = 1 + shift + 2 * alt + 4 * ctrl`).
fn modifiers_for_param(n: u8) -> KeyModifiers {
    let bits = n - 1;
    KeyModifiers {
        shift: bits & 1 != 0,
        alt: bits & 2 != 0,
        ctrl: bits & 4 != 0,
        ..KeyModifiers::NONE
    }
}

/// Capability name to the bytes the encoder sends for it.
type KeyCapabilities = BTreeMap<String, Vec<u8>>;

fn expect(expected: &mut KeyCapabilities, name: &str, bytes: Vec<u8>) {
    let previous = expected.insert(name.to_string(), bytes);
    assert!(previous.is_none(), "{name} is checked twice");
}

/// The modes for every key but the application-mode ones.
const NORMAL: EncodeModes = encode_modes(Decckm::Ansi, KeypadMode::Numeric);
/// The modes `smkx` selects: application cursor keys and application keypad.
const APPLICATION: EncodeModes = encode_modes(Decckm::Application, KeypadMode::Application);

/// The modified editing and cursor keys: the bare `kXXX` name is Shift (param 2)
/// and `kXXX3` to `kXXX7` are params 3 to 7.  Shift+Down and Shift+Up are also
/// the scroll-forward (`kind`) and scroll-reverse (`kri`) keys.
fn add_modified_families(expected: &mut KeyCapabilities) {
    let families: [(&str, FunctionalKey); 10] = [
        ("kDC", FunctionalKey::Delete),
        ("kDN", FunctionalKey::Down),
        ("kEND", FunctionalKey::End),
        ("kHOM", FunctionalKey::Home),
        ("kIC", FunctionalKey::Insert),
        ("kLFT", FunctionalKey::Left),
        ("kNXT", FunctionalKey::PageDown),
        ("kPRV", FunctionalKey::PageUp),
        ("kRIT", FunctionalKey::Right),
        ("kUP", FunctionalKey::Up),
    ];
    for (prefix, key) in families {
        for n in 2_u8..=7 {
            let name = if n == 2 {
                prefix.to_string()
            } else {
                format!("{prefix}{n}")
            };
            expect(
                expected,
                &name,
                key_bytes(key, modifiers_for_param(n), &NORMAL),
            );
        }
    }

    let shift = modifiers_for_param(2);
    for (name, key) in [("kind", FunctionalKey::Down), ("kri", FunctionalKey::Up)] {
        expect(expected, name, key_bytes(key, shift, &NORMAL));
    }
}

/// The unmodified editing keys, Shift+Tab, backspace, focus reports, keypad
/// Enter, and the cursor and home/end keys.  The latter, and keypad Enter, are
/// declared as the application-mode (`smkx`) sequences, so the encoder is asked
/// in application cursor and keypad mode.
fn add_plain_keys(expected: &mut KeyCapabilities) {
    let none = KeyModifiers::NONE;
    for (name, key, mods) in [
        ("kich1", FunctionalKey::Insert, none),
        ("kdch1", FunctionalKey::Delete, none),
        ("kpp", FunctionalKey::PageUp, none),
        ("knp", FunctionalKey::PageDown, none),
        ("kbs", FunctionalKey::Backspace, none),
        ("kcbt", FunctionalKey::Tab, modifiers_for_param(2)),
    ] {
        expect(expected, name, key_bytes(key, mods, &NORMAL));
    }
    // A focus report is not a key event: it is the one `k*` capability that
    // `FocusReport` encodes.
    for (name, report) in [("kxIN", FocusReport::Gained), ("kxOUT", FocusReport::Lost)] {
        expect(
            expected,
            name,
            payload_bytes(report.encode(S8c1t::SevenBit)),
        );
    }
    for (name, key) in [
        ("khome", FunctionalKey::Home),
        ("kend", FunctionalKey::End),
        ("kcuu1", FunctionalKey::Up),
        ("kcud1", FunctionalKey::Down),
        ("kcuf1", FunctionalKey::Right),
        ("kcub1", FunctionalKey::Left),
        ("kent", FunctionalKey::Keypad(KeypadKey::Enter)),
    ] {
        expect(expected, name, key_bytes(key, none, &APPLICATION));
    }
}

/// `F1` to `F35` as a function key.
fn function(number: u8) -> FunctionalKey {
    FunctionalKey::F(FunctionKeyNumber::new(number).expect("a function key number in 1..=35"))
}

/// `kf1` to `kf12` are the unmodified F1 to F12.  `kf13` to `kf63` follow the
/// terminfo convention: twelve keys per modifier group, in the order Shift,
/// Ctrl, Ctrl+Shift, Alt, then Shift+Alt for the first three.
fn add_function_keys(expected: &mut KeyCapabilities) {
    for number in 1_u8..=12 {
        expect(
            expected,
            &format!("kf{number}"),
            key_bytes(function(number), KeyModifiers::NONE, &NORMAL),
        );
    }

    let group_params = [2_u8, 5, 6, 3, 4];
    for number in 13_u8..=63 {
        let group = usize::from((number - 1) / 12 - 1);
        let function_key = (number - 1) % 12 + 1;
        expect(
            expected,
            &format!("kf{number}"),
            key_bytes(
                function(function_key),
                modifiers_for_param(group_params[group]),
                &NORMAL,
            ),
        );
    }
}

/// Every `k*` capability whose value the encoder can produce, with the bytes it
/// sends.
fn encoder_key_capabilities() -> KeyCapabilities {
    let mut expected = BTreeMap::new();
    add_modified_families(&mut expected);
    add_plain_keys(&mut expected);
    add_function_keys(&mut expected);
    expected
}

#[test]
fn every_key_capability_in_the_entry_is_checked_here_or_declared_not_sent() {
    let entry = freminal_entry();
    let expected = encoder_key_capabilities();

    assert!(
        entry
            .get("smkx")
            .is_some_and(|smkx| smkx.contains("\x1b[?1h") && smkx.contains("\x1b=")),
        "the application-mode key values assume smkx enters application cursor and keypad mode"
    );

    for (name, bytes) in &expected {
        assert_eq!(
            entry.get(name).map(String::as_bytes),
            Some(bytes.as_slice()),
            "{name} in res/freminal.ti differs from what the encoder sends"
        );
    }

    for (name, reason) in DECLARED_NOT_SENT {
        assert!(
            entry.contains_key(name),
            "{name} is listed as declared-not-sent but the entry does not declare it ({reason})"
        );
        assert!(
            !expected.contains_key(name),
            "{name} is checked against the encoder, so it is not declared-not-sent ({reason})"
        );
    }

    for name in entry.keys().filter(|name| is_key_capability(name)) {
        let sets = [
            expected.contains_key(name.as_str()),
            DECLARED_NOT_SENT
                .iter()
                .any(|(declared, _)| declared == name),
        ];
        assert_eq!(
            sets.iter().filter(|member| **member).count(),
            1,
            "{name} is a key capability in res/freminal.ti that must be in exactly one of: \
             checked against the encoder here, DECLARED_NOT_SENT \
             (checked here, declared-not-sent = {sets:?})"
        );
    }
}

#[test]
fn the_function_key_group_arithmetic_matches_the_documented_convention() {
    // Spot checks of the terminfo kf13..kf63 layout the test relies on.
    let expected = encoder_key_capabilities();
    let sends = |name: &str| expected.get(name).map(Vec::as_slice);
    assert_eq!(sends("kf13"), Some(b"\x1b[1;2P".as_slice())); // Shift+F1
    assert_eq!(sends("kf24"), Some(b"\x1b[24;2~".as_slice())); // Shift+F12
    assert_eq!(sends("kf25"), Some(b"\x1b[1;5P".as_slice())); // Ctrl+F1
    assert_eq!(sends("kf37"), Some(b"\x1b[1;6P".as_slice())); // Ctrl+Shift+F1
    assert_eq!(sends("kf49"), Some(b"\x1b[1;3P".as_slice())); // Alt+F1
    assert_eq!(sends("kf61"), Some(b"\x1b[1;4P".as_slice())); // Shift+Alt+F1
    assert_eq!(sends("kf15"), Some(b"\x1b[13;2~".as_slice())); // Shift+F3
    assert_eq!(sends("kf27"), Some(b"\x1b[13;5~".as_slice())); // Ctrl+F3
    assert_eq!(sends("kf39"), Some(b"\x1b[13;6~".as_slice())); // Ctrl+Shift+F3
    assert_eq!(sends("kf51"), Some(b"\x1b[13;3~".as_slice())); // Alt+F3
    assert_eq!(sends("kf63"), Some(b"\x1b[13;4~".as_slice())); // Shift+Alt+F3
    assert_eq!(sends("kf64"), None);
}
