// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The golden vectors: key events, modes and the bytes the specifications give.
//!
//! The table is organised like the findings it records. Every vector has an id of
//! the form `ROW/key/flags/mode`, where `ROW` names the row of the table.
//! Expected bytes come from the kitty keyboard protocol specification, from xterm's
//! `ctlseqs` for the legacy encodings, and from kitty's behaviour, recorded as data
//! only, where the specification is silent.

use crate::input::{KeyEventMeta, KeyEventType, KeyModifiers, TerminalInput};

use super::model::{
    Expect, Key, KeyEvent, Keypad, Media, Modes, ModifierKey, Mods, Named, Side, Source, TextKey,
    Vector,
};

const NONE: Mods = Mods::NONE;
const S: Mods = Mods::SHIFT;
const A: Mods = Mods::ALT;
const C: Mods = Mods::CTRL;
const U: Mods = Mods::SUPER;
const CAPS: Mods = Mods::CAPS;
const NUM: Mods = Mods::NUM;

const BASE: Modes = Modes::DEFAULT;

/// Flag values the table names.
const REPORT_EVENTS: u32 = 2;
const REPORT_ALT: u32 = 4;
const REPORT_ALL: u32 = 8;
const REPORT_TEXT: u32 = 16;

/// Every vector in the table, in table order.
#[must_use]
pub fn all_vectors() -> Vec<Vector> {
    let mut out = Vec::new();
    text_keys(&mut out);
    ctrl_letters_and_punctuation(&mut out);
    ctrl_shifted_and_alt(&mut out);
    enter_tab_backspace_escape(&mut out);
    enter_family_events(&mut out);
    function_keys(&mut out);
    navigation_keys(&mut out);
    keypad_keys(&mut out);
    modifier_lock_media_keys(&mut out);
    non_ascii_and_ime(&mut out);
    releases_and_flag_combinations(&mut out);
    modify_other_keys(&mut out);
    encoder_direct(&mut out);
    out
}

// ---------------------------------------------------------------------------
// Construction helpers
// ---------------------------------------------------------------------------

/// `f` followed by the flag bits set, for example `f1|4`; `f0` for none.
fn flag_label(flags: u32) -> String {
    if flags == 0 {
        return "f0".to_owned();
    }
    let parts: Vec<String> = [1_u32, REPORT_EVENTS, REPORT_ALT, REPORT_ALL, REPORT_TEXT]
        .iter()
        .filter(|bit| flags & **bit != 0)
        .map(u32::to_string)
        .collect();
    format!("f{}", parts.join("|"))
}

fn bytes(expected: &[u8]) -> Expect {
    Expect::Bytes(expected.to_vec())
}

/// `ESC [ code u`.
fn csi_u(code: u32) -> Expect {
    Expect::Bytes(format!("\x1b[{code}u").into_bytes())
}

/// `ESC [ code ; param u`.
fn csi_u_mod(code: u32, param: u16) -> Expect {
    Expect::Bytes(format!("\x1b[{code};{param}u").into_bytes())
}

/// `ESC [ code ; param : event u`.
fn csi_u_event(code: u32, param: u16, event: u8) -> Expect {
    Expect::Bytes(format!("\x1b[{code};{param}:{event}u").into_bytes())
}

/// `ESC [ 1 ; param final`.
fn csi_final_mod(param: u16, last: char) -> Expect {
    Expect::Bytes(format!("\x1b[1;{param}{last}").into_bytes())
}

/// `ESC [ 1 ; param : event final`.
fn csi_final_event(param: u16, last: char, event: u8) -> Expect {
    Expect::Bytes(format!("\x1b[1;{param}:{event}{last}").into_bytes())
}

/// `ESC [ code ; param ~`.
fn csi_tilde_mod(code: u32, param: u16) -> Expect {
    Expect::Bytes(format!("\x1b[{code};{param}~").into_bytes())
}

/// The US QWERTY character a key produces with Shift.
const fn us_shifted(c: char) -> char {
    match c {
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        '`' => '~',
        other => other.to_ascii_uppercase(),
    }
}

/// A key on a US QWERTY layout, by the character it types without Shift.
const fn us(c: char) -> Key {
    Key::Text(TextKey {
        unshifted: c,
        shifted: us_shifted(c),
        physical: c,
    })
}

const fn letter_a() -> Key {
    us('a')
}

const fn named(key: Named) -> Key {
    Key::Named(key)
}

const fn press(key: Key, mods: Mods) -> KeyEvent {
    KeyEvent::press(key, mods)
}

fn add(
    out: &mut Vec<Vector>,
    id: String,
    event: KeyEvent,
    modes: Modes,
    expected: Expect,
    source: Source,
) {
    out.push(Vector::key(id, event, modes, expected, source));
}

/// One vector per kitty flag value, sharing everything else. The id is
/// `row/<flags>`.
fn each_flags(
    out: &mut Vec<Vector>,
    row: &str,
    flags: &[u32],
    event: KeyEvent,
    modes: Modes,
    expected: &Expect,
    source: Source,
) {
    for &flag in flags {
        add(
            out,
            format!("{row}/{}", flag_label(flag)),
            event,
            modes.flags(flag),
            expected.clone(),
            source,
        );
    }
}

/// A vector whose expected bytes are an open question.
fn add_open(out: &mut Vec<Vector>, id: String, event: KeyEvent, modes: Modes, source: Source) {
    add(out, id, event, modes, Expect::Undecided, source);
}

const fn release_meta() -> KeyEventMeta {
    KeyEventMeta {
        event_type: KeyEventType::Release,
        associated_text: None,
    }
}

/// One row of the table as data: the vectors it expands to are one per flag value.
#[derive(Clone, Copy)]
struct Row {
    id: &'static str,
    event: KeyEvent,
    modes: Modes,
    flags: &'static [u32],
    /// `None` for a row whose answer is an open question or a policy.
    expected: Option<&'static [u8]>,
    source: Source,
}

const fn row(
    id: &'static str,
    event: KeyEvent,
    flags: &'static [u32],
    expected: &'static [u8],
    source: Source,
) -> Row {
    Row {
        id,
        event,
        modes: BASE,
        flags,
        expected: Some(expected),
        source,
    }
}

/// Expand rows into vectors, one per flag value, with the id `row/<flags>`.
fn expand(out: &mut Vec<Vector>, rows: &[Row]) {
    for row in rows {
        let expected = row.expected.map_or(Expect::Undecided, bytes);
        each_flags(
            out, row.id, row.flags, row.event, row.modes, &expected, row.source,
        );
    }
}

// ---------------------------------------------------------------------------
// Text keys
// ---------------------------------------------------------------------------

const KEY_A: Key = us('a');
const A_TEXT: KeyEvent = press(KEY_A, NONE).text("a");
const SHIFT_A_TEXT: KeyEvent = press(KEY_A, S).text("A");
const CTRL_A: KeyEvent = press(KEY_A, C);
const CTRL_SHIFT_A: KeyEvent = press(KEY_A, C.with(S));
const ALT_A_TEXT: KeyEvent = press(KEY_A, A).text("a");
const ALT_SHIFT_A_TEXT: KeyEvent = press(KEY_A, A.with(S)).text("A");
const CTRL_ALT_A: KeyEvent = press(KEY_A, C.with(A));

const SPEC: Source = Source::Spec;
const SPEC_KITTY: Source = Source::SpecAndKitty;
const SPEC_XTERM: Source = Source::SpecAndXterm;
const KITTY: Source = Source::KittyTieBreak;

const TEXT_PLAIN: &[Row] = &[
    row("A01", A_TEXT, &[0, 1, 2, 4], b"a", SPEC),
    row("A04", A_TEXT, &[8, 4 | 8], b"\x1b[97u", SPEC),
    row("A05", A_TEXT, &[8 | 16], b"\x1b[97;;97u", SPEC),
    row("A07", SHIFT_A_TEXT, &[0, 1, 1 | 4], b"A", SPEC),
    row("A09", SHIFT_A_TEXT, &[8], b"\x1b[97;2u", SPEC),
    row("A10", SHIFT_A_TEXT, &[8 | 16], b"\x1b[97;2;65u", SPEC),
    row("A11", SHIFT_A_TEXT, &[4 | 8], b"\x1b[97:65;2u", SPEC_KITTY),
    row(
        "A12",
        SHIFT_A_TEXT,
        &[4 | 8 | 16],
        b"\x1b[97:65;2;65u",
        SPEC_KITTY,
    ),
    row(
        "A13",
        SHIFT_A_TEXT.repeat(),
        &[2 | 8],
        b"\x1b[97;2:2u",
        SPEC,
    ),
    row("A14", A_TEXT.repeat(), &[2 | 8], b"\x1b[97;1:2u", SPEC),
    row("A15", A_TEXT.release(), &[2 | 8], b"\x1b[97;1:3u", SPEC),
    row("A16", A_TEXT.repeat(), &[1 | 2], b"a", SPEC_KITTY),
    // A text key's release is reported only under flag 2; without it nothing is sent.
    row("A19/gui", A_TEXT.release(), &[8, 1], b"", KITTY),
    // A text key's release is reported as an escape code under flag 2, as the spec's
    // event-type flag says and kitty does.
    row("A17", A_TEXT.release(), &[1 | 2, 2], b"\x1b[97;1:3u", KITTY),
];

const TEXT_MODIFIED: &[Row] = &[
    row("A21", CTRL_A, &[0], b"\x01", SPEC_XTERM),
    // Flag 2 alone is the non-legacy family, as kitty treats it.
    row("A21", CTRL_A, &[2], b"\x1b[97;5u", KITTY),
    row("A22", CTRL_A, &[1, 8, 1 | 4], b"\x1b[97;5u", SPEC),
    row("A25/R", CTRL_A.repeat(), &[1 | 2], b"\x1b[97;5:2u", SPEC),
    row("A25/L", CTRL_A.release(), &[1 | 2], b"\x1b[97;5:3u", SPEC),
    row("A26", CTRL_SHIFT_A, &[0], b"\x1b[97;6u", SPEC_KITTY),
    row("A27", CTRL_SHIFT_A, &[1, 8], b"\x1b[97;6u", SPEC),
    row("A28", CTRL_SHIFT_A, &[1 | 4], b"\x1b[97:65;6u", SPEC_KITTY),
    // Flag 4 alone leaves Ctrl+Shift+a on the legacy `CSI u` fallback, which carries
    // no alternate keys: "only if a key event was already going to be represented as
    // an escape code due to one of the other enhancements will this enhancement
    // affect it".
    row("A28", CTRL_SHIFT_A, &[4], b"\x1b[97;6u", SPEC),
    row("A30", ALT_A_TEXT, &[0], b"\x1ba", SPEC_XTERM),
    row("A31", ALT_A_TEXT, &[1, 1 | 4], b"\x1b[97;3u", SPEC),
    row("A32", ALT_A_TEXT, &[8, 4 | 8], b"\x1b[97;3u", SPEC),
    row("A34", ALT_SHIFT_A_TEXT, &[0], b"\x1bA", SPEC),
    row("A35", ALT_SHIFT_A_TEXT, &[1], b"\x1b[97;4u", SPEC),
    row("A36", ALT_SHIFT_A_TEXT, &[1 | 4], b"\x1b[97:65;4u", SPEC),
    row("A37", CTRL_ALT_A, &[0], b"\x1b\x01", SPEC_KITTY),
    row("A38", CTRL_ALT_A, &[1, 8], b"\x1b[97;7u", SPEC),
    row(
        "A39",
        press(KEY_A, U).text("a"),
        &[0, 1, 8],
        b"\x1b[97;9u",
        SPEC_KITTY,
    ),
    row(
        "A41",
        press(KEY_A, U.with(S)).text("A"),
        &[1],
        b"\x1b[97;10u",
        SPEC,
    ),
];

/// Hyper and Meta held, and lock-key states, on a text key.
const TEXT_HYPER_META_LOCK: &[Row] = &[
    row(
        "A42/H",
        press(KEY_A, Mods::HYPER).text("a"),
        &[1],
        b"\x1b[97;17u",
        SPEC,
    ),
    row(
        "A42/M",
        press(KEY_A, Mods::META).text("a"),
        &[1],
        b"\x1b[97;33u",
        SPEC,
    ),
    row("A44", press(KEY_A, CAPS).text("A"), &[0, 1], b"A", SPEC),
    row(
        "A46",
        press(KEY_A, CAPS).text("A"),
        &[8],
        b"\x1b[97;65u",
        SPEC_KITTY,
    ),
    row(
        "A47",
        press(KEY_A, CAPS).text("A"),
        &[8 | 16],
        b"\x1b[97;65;65u",
        SPEC_KITTY,
    ),
    row(
        "A48",
        press(KEY_A, CAPS.with(S)).text("a"),
        &[8],
        b"\x1b[97;66u",
        SPEC,
    ),
    row(
        "A49",
        press(KEY_A, CAPS.with(C)),
        &[1],
        b"\x1b[97;69u",
        SPEC_KITTY,
    ),
];

const KEY_ONE: Key = us('1');
const SPACE: Key = us(' ');
/// A QWERTZ plus key: unshifted, and where a US layout has a closing bracket.
const QWERTZ_PLUS: Key = Key::Text(TextKey {
    unshifted: '+',
    shifted: '*',
    physical: ']',
});

const TEXT_SHIFTED_SYMBOLS: &[Row] = &[
    row("A50", press(KEY_ONE, S).text("!"), &[0, 1], b"!", SPEC),
    row(
        "A51",
        press(KEY_ONE, S).text("!"),
        &[8],
        b"\x1b[49;2u",
        SPEC,
    ),
    row(
        "A52",
        press(KEY_ONE, S).text("!"),
        &[8 | 16],
        b"\x1b[49;2;33u",
        SPEC,
    ),
    row(
        "A53",
        press(KEY_ONE, S).text("!"),
        &[4 | 8],
        b"\x1b[49:33;2u",
        SPEC,
    ),
    row(
        "A54",
        press(us(';'), S).text(":"),
        &[8],
        b"\x1b[59;2u",
        SPEC,
    ),
    // Ctrl+Shift+= on a US layout, and Ctrl+plus on a QWERTZ layout.
    row(
        "A56",
        press(us('='), C.with(S)),
        &[1 | 4],
        b"\x1b[61:43;6u",
        SPEC,
    ),
    // The key at the US `]` position reports that base-layout key under flag 4
    // (spec, "Key codes": the base layout key is the PC-101 key at the same position).
    row(
        "A57",
        press(QWERTZ_PLUS, C),
        &[1 | 4],
        b"\x1b[43::93;5u",
        SPEC,
    ),
    row("A58", press(SPACE, NONE).text(" "), &[0, 1], b" ", SPEC),
    row("A59", press(SPACE, NONE).text(" "), &[8], b"\x1b[32u", SPEC),
    row("A60", press(SPACE, S).text(" "), &[8], b"\x1b[32;2u", SPEC),
    row("A61", press(SPACE, A).text(" "), &[0], b"\x1b ", SPEC),
    row("A62", press(SPACE, C.with(A)), &[0], b"\x1b\x00", SPEC),
    row("A63", press(SPACE, C), &[0], b"\x00", SPEC),
    row("A64", press(SPACE, C), &[1], b"\x1b[32;5u", SPEC_KITTY),
    row("A66", press(SPACE, C.with(S)), &[1], b"\x1b[32;6u", SPEC),
];

fn text_keys(out: &mut Vec<Vector>) {
    expand(out, TEXT_PLAIN);
    expand(out, TEXT_MODIFIED);
    expand(out, TEXT_HYPER_META_LOCK);
    expand(out, TEXT_SHIFTED_SYMBOLS);
}

// ---------------------------------------------------------------------------
// Ctrl mapping
// ---------------------------------------------------------------------------

/// The unshifted code point of a key, as the kitty encodings number it.
fn code_of(c: char) -> u32 {
    u32::from(c)
}

/// Ctrl plus one key under flags 0, 1 and 8: `legacy` for flag 0 and the `CSI u`
/// form with the unshifted code point for the escape-code flags.
fn ctrl_key_rows(out: &mut Vec<Vector>, row: &str, key: char, legacy: &[u8], source: Source) {
    let event = press(us(key), C);
    let label = format!("{row}.{key}");
    each_flags(out, &label, &[0], event, BASE, &bytes(legacy), source);
    each_flags(
        out,
        &label,
        &[1, 8],
        event,
        BASE,
        &csi_u_mod(code_of(key), 5),
        source,
    );
}

/// A lone Ctrl+V under flags 0, 1 and 8. The paste shortcut may consume the key or
/// let it through as Ctrl+V, so there is no single expected answer.
fn ctrl_v_rows(out: &mut Vec<Vector>) {
    let event = press(us('v'), C);
    for flag in [0, 1, 8] {
        add_open(
            out,
            format!("C01.v/{}", flag_label(flag)),
            event,
            BASE.flags(flag),
            Source::SpecVsKitty,
        );
    }
}

fn ctrl_letters_and_punctuation(out: &mut Vec<Vector>) {
    for letter in 'a'..='z' {
        let code = u8::try_from(letter).unwrap_or(0) & 0x1f;
        if letter == 'v' {
            ctrl_v_rows(out);
            continue;
        }
        let row = if letter == 'j' { "C03" } else { "C01" };
        ctrl_key_rows(out, row, letter, &[code], Source::SpecAndXterm);
    }
    for (key, legacy) in [
        ('[', &b"\x1b"[..]),
        ('\\', &b"\x1c"[..]),
        (']', &b"\x1d"[..]),
        (' ', &b"\x00"[..]),
    ] {
        ctrl_key_rows(out, "C04", key, legacy, Source::SpecAndXterm);
    }
    for key in ['0', '1', '9'] {
        let mut digit = [0_u8; 4];
        let text = key.encode_utf8(&mut digit);
        ctrl_key_rows(out, "C08", key, text.as_bytes(), Source::SpecAndKitty);
    }
    for (key, legacy) in [
        ('2', 0x00_u8),
        ('3', 0x1b),
        ('4', 0x1c),
        ('5', 0x1d),
        ('6', 0x1e),
        ('7', 0x1f),
        ('8', 0x7f),
    ] {
        ctrl_key_rows(out, "C10", key, &[legacy], Source::SpecAndXterm);
    }
    ctrl_key_rows(out, "C18", '/', &[0x1f], Source::SpecAndXterm);
    ctrl_minus(out);
    for key in ['=', ';', '\'', ',', '.', '`'] {
        let mut text = [0_u8; 4];
        let literal = key.encode_utf8(&mut text);
        ctrl_key_rows(out, "C20", key, literal.as_bytes(), Source::SpecAndKitty);
    }
}

/// Ctrl+minus: the spec's Ctrl table has no row for it, so the legacy byte is
/// the key itself.
fn ctrl_minus(out: &mut Vec<Vector>) {
    let event = press(us('-'), C);
    each_flags(
        out,
        "C19.-",
        &[0],
        event,
        BASE,
        &bytes(b"-"),
        Source::SpecAndKitty,
    );
    each_flags(
        out,
        "C19.-",
        &[1, 8],
        event,
        BASE,
        &csi_u_mod(code_of('-'), 5),
        Source::Spec,
    );
}

fn ctrl_shifted_and_alt(out: &mut Vec<Vector>) {
    // Ctrl+Shift with a digit or punctuation key is no row of the spec's Ctrl
    // table, so every flag reports the unshifted key with modifier 6.
    for key in ['/', '2', '6', '-', '`'] {
        let event = press(us(key), C.with(S));
        let label = format!("C21.{key}");
        each_flags(
            out,
            &label,
            &[0, 1, 8],
            event,
            BASE,
            &csi_u_mod(code_of(key), 6),
            Source::Spec,
        );
    }
    let ctrl_alt_bracket = press(us('['), C.with(A));
    each_flags(
        out,
        "C26",
        &[0],
        ctrl_alt_bracket,
        BASE,
        &bytes(b"\x1b\x1b"),
        Source::Spec,
    );
    each_flags(
        out,
        "C26",
        &[1, 8],
        ctrl_alt_bracket,
        BASE,
        &csi_u_mod(91, 7),
        Source::Spec,
    );
    let ctrl_shift_x = press(us('x'), C.with(S));
    each_flags(
        out,
        "C27",
        &[0, 1, 8],
        ctrl_shift_x,
        BASE,
        &csi_u_mod(120, 6),
        Source::Spec,
    );
    // Ctrl+C and Ctrl+X arrive as the clipboard events Copy and Cut.
    for (key, legacy, code) in [('c', 0x03_u8, 99_u32), ('x', 0x18, 120)] {
        let event = press(us(key), C);
        let label = format!("C28.{key}");
        each_flags(
            out,
            &label,
            &[0],
            event,
            BASE,
            &bytes(&[legacy]),
            Source::SpecAndXterm,
        );
        each_flags(
            out,
            &label,
            &[1, 8],
            event,
            BASE,
            &csi_u_mod(code, 5),
            Source::Spec,
        );
    }
}

// ---------------------------------------------------------------------------
// Enter, Tab, Backspace and Escape
// ---------------------------------------------------------------------------

/// The modifier columns of the legacy table, with the label used in ids.
const fn legacy_columns() -> [(&'static str, Mods); 7] {
    [
        ("none", NONE),
        ("C", C),
        ("A", A),
        ("S", S),
        ("C+S", C.with(S)),
        ("A+S", A.with(S)),
        ("C+A", C.with(A)),
    ]
}

/// The legacy bytes for each column of [`legacy_columns`], per key.
const fn legacy_bytes(key: Named) -> [&'static [u8]; 7] {
    match key {
        Named::Enter => [b"\r", b"\r", b"\x1b\r", b"\r", b"\r", b"\x1b\r", b"\x1b\r"],
        Named::Escape => [
            b"\x1b",
            b"\x1b",
            b"\x1b\x1b",
            b"\x1b",
            b"\x1b",
            b"\x1b\x1b",
            b"\x1b\x1b",
        ],
        Named::Backspace => [
            b"\x7f",
            b"\x08",
            b"\x1b\x7f",
            b"\x7f",
            b"\x08",
            b"\x1b\x7f",
            b"\x1b\x08",
        ],
        _ => [
            b"\t",
            b"\t",
            b"\x1b\t",
            b"\x1b[Z",
            b"\x1b[Z",
            b"\x1b\x1b[Z",
            b"\x1b\t",
        ],
    }
}

/// The key number the escape-code encodings use for each of the four keys.
const fn nav_code(key: Named) -> u32 {
    match key {
        Named::Enter => 13,
        Named::Escape => 27,
        Named::Backspace => 127,
        _ => 9,
    }
}

fn enter_tab_backspace_escape(out: &mut Vec<Vector>) {
    let keys = [
        (Named::Enter, "Enter"),
        (Named::Escape, "Escape"),
        (Named::Backspace, "Backspace"),
        (Named::Tab, "Tab"),
    ];
    for (key, name) in keys {
        let legacy = legacy_bytes(key);
        for (index, (label, mods)) in legacy_columns().into_iter().enumerate() {
            let event = press(named(key), mods);
            let source = Source::SpecAndXterm;
            each_flags(
                out,
                &format!("E00.{name}.{label}"),
                &[0],
                event,
                BASE,
                &bytes(legacy[index]),
                source,
            );
            if mods == NONE {
                continue;
            }
            let expected = csi_u_mod(nav_code(key), mods.param());
            let row = format!("E00.{name}.{label}");
            each_flags(
                out,
                &row,
                &[8],
                event,
                BASE,
                &expected,
                Source::SpecAndKitty,
            );
            // Modified Enter, Tab and Backspace under flag 1 alone are reported
            // as escape codes, as kitty does: the spec's exception covers only
            // the unmodified keys, which a terminal reset needs.
            let source = if key == Named::Escape {
                Source::SpecAndKitty
            } else {
                Source::KittyTieBreak
            };
            each_flags(out, &row, &[1], event, BASE, &expected, source);
        }
    }
}

fn enter_family_events(out: &mut Vec<Vector>) {
    let enter = press(named(Named::Enter), NONE);
    let tab = press(named(Named::Tab), NONE);
    let backspace = press(named(Named::Backspace), NONE);
    for (name, event, plain) in [
        ("Enter", enter, &b"\r"[..]),
        ("Tab", tab, &b"\t"[..]),
        ("Backspace", backspace, &b"\x7f"[..]),
    ] {
        // Tab and Backspace repeat the Enter rows under their own row, E07.
        let row = |base: &str| {
            if name == "Enter" {
                base.to_owned()
            } else {
                format!("E07.{name}.{base}")
            }
        };
        each_flags(
            out,
            &format!("E01.{name}"),
            &[1 | 2],
            event,
            BASE,
            &bytes(plain),
            Source::Spec,
        );
        // Enter, Tab and Backspace report a repeat or release only under flag 8.
        each_flags(
            out,
            &row("E02"),
            &[1 | 2],
            event.repeat(),
            BASE,
            &bytes(plain),
            Source::KittyTieBreak,
        );
        each_flags(
            out,
            &row("E03"),
            &[1 | 2],
            event.release(),
            BASE,
            &bytes(b""),
            Source::Spec,
        );
        each_flags(
            out,
            &format!("{}/gui", row("E04")),
            &[1, 8],
            event.release(),
            BASE,
            &bytes(b""),
            Source::KittyTieBreak,
        );
    }
    enter_event_types(out, enter);
    enter_misc(out, enter, backspace);
}

fn enter_event_types(out: &mut Vec<Vector>, enter: KeyEvent) {
    for (label, event, expected) in [
        ("P", enter, &b"\x1b[13u"[..]),
        ("R", enter.repeat(), &b"\x1b[13;1:2u"[..]),
        ("L", enter.release(), &b"\x1b[13;1:3u"[..]),
    ] {
        each_flags(
            out,
            &format!("E05/{label}"),
            &[2 | 8],
            event,
            BASE,
            &bytes(expected),
            Source::Spec,
        );
    }
    let escape = press(named(Named::Escape), NONE);
    for (label, event, expected) in [
        ("P", escape, &b"\x1b[27u"[..]),
        ("R", escape.repeat(), &b"\x1b[27;1:2u"[..]),
        ("L", escape.release(), &b"\x1b[27;1:3u"[..]),
    ] {
        each_flags(
            out,
            &format!("E08/{label}"),
            &[1 | 2],
            event,
            BASE,
            &bytes(expected),
            Source::Spec,
        );
    }
    each_flags(
        out,
        "E09",
        &[2 | 8],
        press(named(Named::Enter), S).release(),
        BASE,
        &csi_u_event(13, 2, 3),
        Source::Spec,
    );
}

fn enter_misc(out: &mut Vec<Vector>, enter: KeyEvent, backspace: KeyEvent) {
    let bs_set = BASE.decbkm_set();
    each_flags(
        out,
        "E10",
        &[0, 1],
        backspace,
        bs_set,
        &bytes(b"\x08"),
        Source::SpecAndXterm,
    );
    each_flags(
        out,
        "E12",
        &[8],
        backspace,
        bs_set,
        &csi_u(127),
        Source::SpecAndKitty,
    );
    // The spec: "Backspace and ctrl+Backspace are swapped in some terminals".
    each_flags(
        out,
        "E13",
        &[0],
        press(named(Named::Backspace), C),
        bs_set,
        &bytes(b"\x7f"),
        Source::Spec,
    );
    each_flags(
        out,
        "E14",
        &[0, 1],
        enter,
        BASE.lnm_set(),
        &bytes(b"\r\n"),
        Source::Xterm,
    );
    each_flags(
        out,
        "E15",
        &[0],
        press(named(Named::Escape), NONE),
        BASE.application_escape_key(),
        &bytes(b"\x1b[27;1;27~"),
        Source::Freminal,
    );
    for (label, mods) in [("caps", CAPS), ("num", NUM)] {
        each_flags(
            out,
            &format!("E16/{label}"),
            &[1 | 2],
            press(named(Named::Enter), mods),
            BASE,
            &bytes(b"\r"),
            Source::KittyTieBreak,
        );
    }
}

// ---------------------------------------------------------------------------
// Function keys
// ---------------------------------------------------------------------------

const fn function(n: u8, mods: Mods) -> KeyEvent {
    press(Key::Function(n), mods)
}

fn function_keys(out: &mut Vec<Vector>) {
    for (n, ss3) in [
        (1_u8, &b"\x1bOP"[..]),
        (2, b"\x1bOQ"),
        (3, b"\x1bOR"),
        (4, b"\x1bOS"),
    ] {
        each_flags(
            out,
            &format!("F01.F{n}"),
            &[0],
            function(n, NONE),
            BASE,
            &bytes(ss3),
            Source::SpecAndXterm,
        );
    }
    for (n, csi) in [(1_u8, &b"\x1b[P"[..]), (2, b"\x1b[Q"), (4, b"\x1b[S")] {
        each_flags(
            out,
            &format!("F03.F{n}"),
            &[1, 8, 1 | 2],
            function(n, NONE),
            BASE,
            &bytes(csi),
            Source::Spec,
        );
    }
    each_flags(
        out,
        "F04",
        &[1, 8],
        function(3, NONE),
        BASE,
        &bytes(b"\x1b[13~"),
        Source::Spec,
    );
    let tilde = [
        (5_u8, 15_u32),
        (6, 17),
        (7, 18),
        (8, 19),
        (9, 20),
        (10, 21),
        (11, 23),
        (12, 24),
    ];
    for (n, code) in tilde {
        let expected = bytes(format!("\x1b[{code}~").as_bytes());
        each_flags(
            out,
            &format!("F05.F{n}"),
            &[0, 1, 8],
            function(n, NONE),
            BASE,
            &expected,
            Source::Spec,
        );
    }
    for (n, last) in [(1_u8, 'P'), (2, 'Q'), (4, 'S')] {
        each_flags(
            out,
            &format!("F06.F{n}"),
            &[0],
            function(n, S),
            BASE,
            &csi_final_mod(2, last),
            Source::SpecAndXterm,
        );
    }
    // The spec's modified-letter set has no `R`, so a modified F3 is `CSI 13;m ~`
    // in the legacy encoding too (xterm sends `CSI 1;m R`).
    each_flags(
        out,
        "F07",
        &[0],
        function(3, S),
        BASE,
        &csi_tilde_mod(13, 2),
        Source::SpecVsXterm,
    );
    each_flags(
        out,
        "F08",
        &[1, 8],
        function(3, C),
        BASE,
        &csi_tilde_mod(13, 5),
        Source::Spec,
    );
    function_key_modifier_combinations(out);
    function_key_events(out);
}

fn function_key_modifier_combinations(out: &mut Vec<Vector>) {
    each_flags(
        out,
        "F09.S+F5",
        &[1],
        function(5, S),
        BASE,
        &csi_tilde_mod(15, 2),
        Source::Spec,
    );
    each_flags(
        out,
        "F09.C+S+F12",
        &[1],
        function(12, C.with(S)),
        BASE,
        &csi_tilde_mod(24, 6),
        Source::Spec,
    );
    let all = C.with(A).with(S).with(U);
    each_flags(
        out,
        "F09.C+A+S+U+F5",
        &[1],
        function(5, all),
        BASE,
        &csi_tilde_mod(15, 16),
        Source::Spec,
    );
}

fn function_key_events(out: &mut Vec<Vector>) {
    let f1 = function(1, NONE);
    each_flags(
        out,
        "F11/R",
        &[1 | 2],
        f1.repeat(),
        BASE,
        &bytes(b"\x1b[1;1:2P"),
        Source::Spec,
    );
    each_flags(
        out,
        "F11/L",
        &[1 | 2],
        f1.release(),
        BASE,
        &bytes(b"\x1b[1;1:3P"),
        Source::Spec,
    );
    each_flags(
        out,
        "F12.F3",
        &[1 | 2],
        function(3, NONE).release(),
        BASE,
        &bytes(b"\x1b[13;1:3~"),
        Source::Spec,
    );
    each_flags(
        out,
        "F12.F5",
        &[1 | 2],
        function(5, NONE).release(),
        BASE,
        &bytes(b"\x1b[15;1:3~"),
        Source::Spec,
    );
    // Flag 2 alone is not a legacy encoding for a functional key: it takes the
    // non-legacy form, and reports the release (kitty's behaviour, which the spec
    // leaves open).
    each_flags(
        out,
        "F13/P",
        &[2],
        f1,
        BASE,
        &bytes(b"\x1b[P"),
        Source::KittyTieBreak,
    );
    each_flags(
        out,
        "F13/L",
        &[2],
        f1.release(),
        BASE,
        &csi_final_event(1, 'P', 3),
        Source::KittyTieBreak,
    );
    each_flags(
        out,
        "F14",
        &[4, 16],
        f1,
        BASE,
        &bytes(b"\x1bOP"),
        Source::KittyTieBreak,
    );
    extended_function_keys(out);
}

/// `F13` and above, which have only the `CSI u` form.
fn extended_function_keys(out: &mut Vec<Vector>) {
    for (n, code) in [(13_u8, 57376_u32), (20, 57383), (35, 57398)] {
        each_flags(
            out,
            &format!("F15.F{n}"),
            &[1, 8],
            function(n, NONE),
            BASE,
            &csi_u(code),
            Source::Spec,
        );
    }
    each_flags(
        out,
        "F17.S+F13",
        &[1],
        function(13, S),
        BASE,
        &csi_u_mod(57376, 2),
        Source::Spec,
    );
    each_flags(
        out,
        "F17.F13/L",
        &[1 | 2],
        function(13, NONE).release(),
        BASE,
        &csi_u_event(57376, 1, 3),
        Source::Spec,
    );
    // Without a kitty flag, F13 and above have no legacy form, and the spec's
    // legacy rule sends such a key as `CSI u`.
    each_flags(
        out,
        "F19.F13",
        &[0],
        function(13, NONE),
        BASE,
        &csi_u(57376),
        Source::SpecVsKitty,
    );
}

// ---------------------------------------------------------------------------
// Navigation keys
// ---------------------------------------------------------------------------

const ARROWS: [(Named, char); 4] = [
    (Named::Up, 'A'),
    (Named::Down, 'B'),
    (Named::Right, 'C'),
    (Named::Left, 'D'),
];

/// The flag values that "any" stands for in the navigation rows.
const ANY_FLAGS: [u32; 3] = [0, 1, 8];

/// The mode combinations "any" stands for: DECCKM reset and set.
const fn any_modes() -> [(&'static str, Modes); 2] {
    [("ansi", BASE), ("dk", BASE.decckm_set())]
}

fn navigation_keys(out: &mut Vec<Vector>) {
    arrows_and_home_end(out);
    modified_navigation(out);
    editing_cluster(out);
}

fn arrows_and_home_end(out: &mut Vec<Vector>) {
    for (key, last) in ARROWS {
        let event = press(named(key), NONE);
        let csi = bytes(format!("\x1b[{last}").as_bytes());
        let ss3 = bytes(format!("\x1bO{last}").as_bytes());
        let name = format!("{key:?}");
        each_flags(
            out,
            &format!("N01.{name}"),
            &[0],
            event,
            BASE,
            &csi,
            Source::SpecAndXterm,
        );
        each_flags(
            out,
            &format!("N02.{name}"),
            &[0],
            event,
            BASE.decckm_set(),
            &ss3,
            Source::SpecAndXterm,
        );
        each_flags(
            out,
            &format!("N03.{name}"),
            &[1, 8],
            event,
            BASE,
            &csi,
            Source::Spec,
        );
        each_flags(
            out,
            &format!("N04.{name}"),
            &[1, 8, 1 | 2],
            event,
            BASE.decckm_set(),
            &csi,
            Source::SpecAndKitty,
        );
        // Flag 2 alone is not a legacy encoding: SS3 is not used under DECCKM.
        each_flags(
            out,
            &format!("N05.{name}"),
            &[2],
            event,
            BASE.decckm_set(),
            &csi,
            Source::KittyTieBreak,
        );
        each_flags(
            out,
            &format!("N06.{name}"),
            &[4, 16],
            event,
            BASE.decckm_set(),
            &ss3,
            Source::KittyTieBreak,
        );
    }
    for (key, last) in [(Named::Home, 'H'), (Named::End, 'F')] {
        let event = press(named(key), NONE);
        let csi = bytes(format!("\x1b[{last}").as_bytes());
        let ss3 = bytes(format!("\x1bO{last}").as_bytes());
        let name = format!("{key:?}");
        each_flags(
            out,
            &format!("N07.{name}"),
            &[0],
            event,
            BASE,
            &csi,
            Source::SpecAndXterm,
        );
        each_flags(
            out,
            &format!("N07.{name}/dk"),
            &[0],
            event,
            BASE.decckm_set(),
            &ss3,
            Source::SpecAndXterm,
        );
        each_flags(
            out,
            &format!("N08.{name}"),
            &[1, 8],
            event,
            BASE.decckm_set(),
            &csi,
            Source::Spec,
        );
    }
}

fn modified_navigation(out: &mut Vec<Vector>) {
    for (mode_label, modes) in any_modes() {
        each_flags(
            out,
            &format!("N09/{mode_label}"),
            &ANY_FLAGS,
            press(named(Named::Up), C),
            modes,
            &csi_final_mod(5, 'A'),
            Source::SpecAndXterm,
        );
        for (label, mods, param) in [
            ("S", S, 2_u16),
            ("A", A, 3),
            ("C+S", C.with(S), 6),
            ("U", U, 9),
        ] {
            each_flags(
                out,
                &format!("N10.{label}+Right/{mode_label}"),
                &ANY_FLAGS,
                press(named(Named::Right), mods),
                modes,
                &csi_final_mod(param, 'C'),
                Source::Spec,
            );
        }
        let up = press(named(Named::Up), NONE);
        each_flags(
            out,
            &format!("N11.Up.R/{mode_label}"),
            &[1 | 2],
            up.repeat(),
            modes,
            &csi_final_event(1, 'A', 2),
            Source::Spec,
        );
        each_flags(
            out,
            &format!("N11.Up.L/{mode_label}"),
            &[1 | 2],
            up.release(),
            modes,
            &csi_final_event(1, 'A', 3),
            Source::Spec,
        );
        each_flags(
            out,
            &format!("N11.C+Up.R/{mode_label}"),
            &[1 | 2],
            press(named(Named::Up), C).repeat(),
            modes,
            &csi_final_event(5, 'A', 2),
            Source::Spec,
        );
    }
}

fn editing_cluster(out: &mut Vec<Vector>) {
    let keys = [
        (Named::Insert, 2_u32),
        (Named::Delete, 3),
        (Named::PageUp, 5),
        (Named::PageDown, 6),
    ];
    for (mode_label, modes) in any_modes() {
        for (key, code) in keys {
            let name = format!("{key:?}");
            let expected = bytes(format!("\x1b[{code}~").as_bytes());
            each_flags(
                out,
                &format!("N13.{name}/{mode_label}"),
                &ANY_FLAGS,
                press(named(key), NONE),
                modes,
                &expected,
                Source::Spec,
            );
        }
        each_flags(
            out,
            &format!("N14.S+Delete/{mode_label}"),
            &ANY_FLAGS,
            press(named(Named::Delete), S),
            modes,
            &csi_tilde_mod(3, 2),
            Source::Spec,
        );
        each_flags(
            out,
            &format!("N14.C+PageUp/{mode_label}"),
            &ANY_FLAGS,
            press(named(Named::PageUp), C),
            modes,
            &csi_tilde_mod(5, 5),
            Source::Spec,
        );
        let delete = press(named(Named::Delete), NONE);
        each_flags(
            out,
            &format!("N15.R/{mode_label}"),
            &[1 | 2],
            delete.repeat(),
            modes,
            &bytes(b"\x1b[3;1:2~"),
            Source::Spec,
        );
        each_flags(
            out,
            &format!("N15.L/{mode_label}"),
            &[1 | 2],
            delete.release(),
            modes,
            &bytes(b"\x1b[3;1:3~"),
            Source::Spec,
        );
    }
}

// ---------------------------------------------------------------------------
// Keypad
// ---------------------------------------------------------------------------

const fn keypad(key: Keypad, mods: Mods) -> KeyEvent {
    press(Key::Keypad(key), mods)
}

fn keypad_keys(out: &mut Vec<Vector>) {
    keypad_digits(out);
    keypad_vt52(out);
    keypad_navigation(out);
    keypad_operators(out);
}

fn keypad_digits(out: &mut Vec<Vector>) {
    let five = keypad(Keypad::Digit(5), NUM);
    // A NumLock-on keypad digit carries its text, as winit reports it.
    let five_text = five.text("5");
    each_flags(
        out,
        "P01",
        &[0],
        five_text,
        BASE,
        &bytes(b"5"),
        Source::Spec,
    );
    // NumLock overrides the application keypad: the digit types its character.
    add(
        out,
        "P02/f0/kp".to_owned(),
        five,
        BASE.keypad_application(),
        bytes(b"5"),
        Source::Xterm,
    );
    each_flags(
        out,
        "P03",
        &[1],
        five_text,
        BASE,
        &bytes(b"5"),
        Source::SpecAndKitty,
    );
    each_flags(
        out,
        "P05",
        &[8],
        five,
        BASE,
        &csi_u_mod(57404, 129),
        Source::Spec,
    );
    each_flags(
        out,
        "P07",
        &[1],
        keypad(Keypad::Digit(5), S),
        BASE,
        &csi_u_mod(57404, 2),
        Source::Spec,
    );
    let enter = keypad(Keypad::Enter, NONE);
    each_flags(
        out,
        "P08/numeric",
        &[0],
        enter,
        BASE,
        &bytes(b"\r"),
        Source::SpecAndXterm,
    );
    each_flags(
        out,
        "P08/kp",
        &[0],
        enter,
        BASE.keypad_application(),
        &bytes(b"\x1bOM"),
        Source::SpecAndXterm,
    );
    each_flags(
        out,
        "P08",
        &[1, 8],
        enter,
        BASE,
        &csi_u(57414),
        Source::SpecAndXterm,
    );
    // A modified keypad key under DECKPAM. A digit is a NumLock-on key, so it is encoded as
    // the main-row key, here Ctrl+5. Enter is not: xterm adds the modifier parameter
    // after the `SS3` introducer, `SS3 2 M` for Shift.
    add(
        out,
        "P17.C+KP5/f0/kp".to_owned(),
        keypad(Keypad::Digit(5), C.with(NUM)),
        BASE.keypad_application(),
        bytes(b"\x1d"),
        Source::Xterm,
    );
    add(
        out,
        "P17.S+KPEnter/f0/kp".to_owned(),
        keypad(Keypad::Enter, S),
        BASE.keypad_application(),
        bytes(b"\x1bO2M"),
        Source::Xterm,
    );
}

fn keypad_vt52(out: &mut Vec<Vector>) {
    let five = keypad(Keypad::Digit(5), NUM);
    // VT52 application keypad. A NumLock-on digit still types its character: xterm's
    // `Input()` drops to the numeric keypad for a one-byte keypad string with NumLock set,
    // before any VT52 branch. An operator, whose NumLock state the key does not reveal, is
    // `ESC ? <final>` (xterm ctlseqs, "VT52-Style Function Keys").
    each_flags(
        out,
        "P18",
        &[0],
        five,
        BASE.keypad_application().vt52(),
        &bytes(b"5"),
        Source::Xterm,
    );
    add(
        out,
        "P18.Multiply/f0".to_owned(),
        keypad(Keypad::Multiply, NONE),
        BASE.keypad_application().vt52(),
        bytes(b"\x1b?j"),
        Source::Xterm,
    );
}

fn keypad_navigation(out: &mut Vec<Vector>) {
    // NumLock off: the physical key is the digit key, the meaning is navigation.
    each_flags(
        out,
        "P04",
        &[0],
        keypad(Keypad::Begin, NONE),
        BASE,
        &bytes(b"\x1b[E"),
        Source::Xterm,
    );
    for (label, modes, expected) in [
        ("ansi", BASE, &b"\x1b[A"[..]),
        ("dk", BASE.decckm_set(), &b"\x1bOA"[..]),
    ] {
        each_flags(
            out,
            &format!("P10/{label}"),
            &[0],
            keypad(Keypad::Up, NONE),
            modes,
            &bytes(expected),
            Source::SpecAndKitty,
        );
    }
    each_flags(
        out,
        "P11",
        &[1, 8],
        keypad(Keypad::Up, NONE),
        BASE,
        &csi_u(57419),
        Source::Spec,
    );
    for (key, name, code) in [
        (Keypad::Home, "Home", 57423_u32),
        (Keypad::End, "End", 57424),
        (Keypad::PageUp, "PageUp", 57421),
        (Keypad::PageDown, "PageDown", 57422),
        (Keypad::Insert, "Insert", 57425),
        (Keypad::Delete, "Delete", 57426),
    ] {
        each_flags(
            out,
            &format!("P12.{name}"),
            &[1],
            keypad(key, NONE),
            BASE,
            &csi_u(code),
            Source::Spec,
        );
    }
    each_flags(
        out,
        "P13",
        &[0],
        keypad(Keypad::Delete, NONE),
        BASE,
        &bytes(b"\x1b[3~"),
        Source::SpecAndXterm,
    );
}

fn keypad_operators(out: &mut Vec<Vector>) {
    let operators = [
        (Keypad::Add, "Add", "+", b'k', 57413_u32),
        (Keypad::Subtract, "Subtract", "-", b'm', 57412),
        (Keypad::Multiply, "Multiply", "*", b'j', 57411),
        (Keypad::Divide, "Divide", "/", b'o', 57410),
        (Keypad::Decimal, "Decimal", ".", b'n', 57409),
        (Keypad::Equal, "Equal", "=", b'X', 57415),
        (Keypad::Separator, "Separator", ",", b'l', 57416),
    ];
    for (key, name, plain, application, code) in operators {
        let event = keypad(key, NONE);
        each_flags(
            out,
            &format!("P14.{name}"),
            &[0],
            event,
            BASE,
            &bytes(plain.as_bytes()),
            Source::Spec,
        );
        if key == Keypad::Decimal {
            // Keypad Decimal is a NumLock-on key (NumLock off reports KP_Delete); with
            // NumLock on, xterm's Input() forces keypad_mode to 0 for a one-byte keypad
            // string, so the character is sent even under DECKPAM.
            each_flags(
                out,
                &format!("P15.{name}"),
                &[0],
                event,
                BASE.keypad_application(),
                &bytes(b"."),
                Source::Xterm,
            );
        } else {
            each_flags(
                out,
                &format!("P15.{name}"),
                &[0],
                event,
                BASE.keypad_application(),
                &bytes(&[0x1b, b'O', application]),
                Source::Xterm,
            );
        }
        // A keypad event with no text is a non-text keypad key: an escape code.
        each_flags(
            out,
            &format!("P16.{name}"),
            &[1, 8],
            event,
            BASE,
            &csi_u(code),
            Source::Spec,
        );
        // The same key reported with the text it produces: the text is sent.
        each_flags(
            out,
            &format!("P16.{name}.text"),
            &[1],
            event.text(plain),
            BASE,
            &bytes(plain.as_bytes()),
            Source::Spec,
        );
    }
}

// ---------------------------------------------------------------------------
// Modifier, lock, media and system keys
// ---------------------------------------------------------------------------

const fn modifier_key(key: ModifierKey, side: Side, mods: Mods) -> KeyEvent {
    press(Key::Modifier(key, side), mods)
}

fn modifier_lock_media_keys(out: &mut Vec<Vector>) {
    modifier_keys(out);
    lock_keys(out);
    media_and_system_keys(out);
}

const LEFT_SHIFT: Key = Key::Modifier(ModifierKey::Shift, Side::Left);
const LEFT_CONTROL: Key = Key::Modifier(ModifierKey::Control, Side::Left);

const MODIFIER_KEY_ROWS: &[Row] = &[
    row("M01/L", press(LEFT_SHIFT, S), &[8], b"\x1b[57441;2u", SPEC),
    row(
        "M01/R",
        press(Key::Modifier(ModifierKey::Shift, Side::Right), S),
        &[8],
        b"\x1b[57447;2u",
        SPEC,
    ),
    row("M02", press(LEFT_SHIFT, S), &[0, 1], b"", SPEC),
    row(
        "M03",
        press(LEFT_SHIFT, NONE).release(),
        &[2 | 8],
        b"\x1b[57441;1:3u",
        SPEC,
    ),
    // Both Ctrl keys held, the left one released: Ctrl is still held.
    row(
        "M08",
        press(LEFT_CONTROL, C).release(),
        &[2 | 8],
        b"\x1b[57442;5:3u",
        SPEC,
    ),
];

/// Each modifier key pressed on its own, with the modifier it makes held.
const MODIFIER_PRESS_ROWS: &[(&str, ModifierKey, Side, Mods, &[u8])] = &[
    (
        "M05.LCtrl",
        ModifierKey::Control,
        Side::Left,
        C,
        b"\x1b[57442;5u",
    ),
    (
        "M05.RCtrl",
        ModifierKey::Control,
        Side::Right,
        C,
        b"\x1b[57448;5u",
    ),
    (
        "M05.LAlt",
        ModifierKey::Alt,
        Side::Left,
        A,
        b"\x1b[57443;3u",
    ),
    (
        "M05.RAlt",
        ModifierKey::Alt,
        Side::Right,
        A,
        b"\x1b[57449;3u",
    ),
    (
        "M05.LSuper",
        ModifierKey::Super,
        Side::Left,
        U,
        b"\x1b[57444;9u",
    ),
    (
        "M05.RSuper",
        ModifierKey::Super,
        Side::Right,
        U,
        b"\x1b[57450;9u",
    ),
    (
        "M09.LHyper",
        ModifierKey::Hyper,
        Side::Left,
        Mods::HYPER,
        b"\x1b[57445;17u",
    ),
    (
        "M09.LMeta",
        ModifierKey::Meta,
        Side::Left,
        Mods::META,
        b"\x1b[57446;33u",
    ),
    (
        "M09.RHyper",
        ModifierKey::Hyper,
        Side::Right,
        Mods::HYPER,
        b"\x1b[57451;17u",
    ),
    (
        "M09.RMeta",
        ModifierKey::Meta,
        Side::Right,
        Mods::META,
        b"\x1b[57452;33u",
    ),
    (
        "M10.Level3",
        ModifierKey::IsoLevel3,
        Side::Left,
        NONE,
        b"\x1b[57453u",
    ),
    (
        "M10.Level5",
        ModifierKey::IsoLevel5,
        Side::Left,
        NONE,
        b"\x1b[57454u",
    ),
];

fn modifier_keys(out: &mut Vec<Vector>) {
    expand(out, MODIFIER_KEY_ROWS);
    for (id, key, side, mods, expected) in MODIFIER_PRESS_ROWS {
        let event = modifier_key(*key, *side, *mods);
        each_flags(out, id, &[8], event, BASE, &bytes(expected), SPEC);
    }
}

fn lock_keys(out: &mut Vec<Vector>) {
    // A lock key's own event under flag 8 carries its own lock bit: the spec sets a
    // modifier's bit to the state including the effect of the current event.
    add(
        out,
        "L01/CapsLock/f8".to_owned(),
        press(named(Named::CapsLock), CAPS),
        BASE.flags(8),
        bytes(b"\x1b[57358;65u"),
        Source::Spec,
    );
    for (name, key) in [
        ("CapsLock", Named::CapsLock),
        ("NumLock", Named::NumLock),
        ("ScrollLock", Named::ScrollLock),
    ] {
        each_flags(
            out,
            &format!("L02/gui.{name}"),
            &[1],
            press(named(key), NONE),
            BASE,
            &bytes(b""),
            Source::KittyTieBreak,
        );
    }
}

fn media_and_system_keys(out: &mut Vec<Vector>) {
    let reported = [
        (Media::PlayPause, "PlayPause", 57430_u32),
        (Media::Stop, "Stop", 57432),
        (Media::TrackNext, "TrackNext", 57435),
        (Media::TrackPrevious, "TrackPrevious", 57436),
        (Media::VolumeUp, "VolumeUp", 57439),
        (Media::VolumeDown, "VolumeDown", 57438),
        (Media::Mute, "Mute", 57440),
    ];
    for (key, name, code) in reported {
        let event = press(Key::Media(key), NONE);
        each_flags(
            out,
            &format!("Y01.{name}"),
            &[1, 8],
            event,
            BASE,
            &csi_u(code),
            Source::Spec,
        );
        // Without a kitty flag, a media key has no legacy form, and the spec's
        // legacy rule sends such a key as `CSI u`.
        each_flags(
            out,
            &format!("Y02.{name}"),
            &[0],
            event,
            BASE,
            &csi_u(code),
            Source::SpecVsKitty,
        );
    }
    let unsourced = [
        (Media::Play, "Play", 57428_u32),
        (Media::Pause, "Pause", 57429),
        (Media::Reverse, "Reverse", 57431),
        (Media::FastForward, "FastForward", 57433),
        (Media::Rewind, "Rewind", 57434),
        (Media::Record, "Record", 57437),
    ];
    for (key, name, code) in unsourced {
        each_flags(
            out,
            &format!("Y03.{name}"),
            &[1, 8],
            press(Key::Media(key), NONE),
            BASE,
            &csi_u(code),
            Source::Spec,
        );
    }
    for (key, name, code) in [
        (Named::PrintScreen, "PrintScreen", 57361_u32),
        (Named::Pause, "Pause", 57362),
        (Named::Menu, "Menu", 57363),
    ] {
        each_flags(
            out,
            &format!("Y04.{name}"),
            &[1, 8],
            press(named(key), NONE),
            BASE,
            &csi_u(code),
            Source::Spec,
        );
    }
    let menu = press(named(Named::Menu), NONE);
    each_flags(
        out,
        "Y06.Menu",
        &[0],
        menu,
        BASE,
        &bytes(b"\x1b[29~"),
        Source::SpecAndKitty,
    );
    each_flags(
        out,
        "Y06.S+Menu",
        &[0],
        press(named(Named::Menu), S),
        BASE,
        &csi_tilde_mod(29, 2),
        Source::SpecAndKitty,
    );
}

// ---------------------------------------------------------------------------
// Non-ASCII text and IME
// ---------------------------------------------------------------------------

/// A key that types `unshifted` without Shift and `shifted` with it, at the US
/// QWERTY position `physical`.
const fn layout_key(unshifted: char, shifted: char, physical: char) -> Key {
    Key::Text(TextKey {
        unshifted,
        shifted,
        physical,
    })
}

fn non_ascii_and_ime(out: &mut Vec<Vector>) {
    let e_acute = layout_key('é', 'É', 'e');
    let plain = press(e_acute, NONE).text("é");
    each_flags(
        out,
        "U01",
        &[0, 1],
        plain,
        BASE,
        &bytes("é".as_bytes()),
        Source::Spec,
    );
    each_flags(out, "U02", &[8], plain, BASE, &csi_u(233), Source::Spec);
    each_flags(
        out,
        "U03",
        &[8 | 16],
        plain,
        BASE,
        &bytes(b"\x1b[233;;233u"),
        Source::Spec,
    );
    let shifted = press(e_acute, S).text("É");
    each_flags(
        out,
        "U04",
        &[8],
        shifted,
        BASE,
        &csi_u_mod(233, 2),
        Source::Spec,
    );
    each_flags(
        out,
        "U05",
        &[4 | 8],
        shifted,
        BASE,
        // Shifted key, then the base-layout key `e` (spec, "Key codes").
        &bytes(b"\x1b[233:201:101;2u"),
        Source::Spec,
    );
    let azerty_e_acute = layout_key('é', '2', '2');
    each_flags(
        out,
        "U06",
        &[4 | 8],
        press(azerty_e_acute, NONE).text("é"),
        BASE,
        &bytes(b"\x1b[233::50u"),
        Source::Spec,
    );
    let cyrillic_es = layout_key('с', 'С', 'c');
    each_flags(
        out,
        "U07",
        &[1 | 4],
        press(cyrillic_es, C),
        BASE,
        &bytes(b"\x1b[1089::99;5u"),
        Source::Spec,
    );
    each_flags(
        out,
        "U08/f8",
        &[8],
        press(cyrillic_es, NONE).text("с"),
        BASE,
        &csi_u(1089),
        Source::Spec,
    );
    each_flags(
        out,
        "U08/f4|8",
        &[4 | 8],
        press(cyrillic_es, NONE).text("с"),
        BASE,
        &bytes(b"\x1b[1089::99u"),
        Source::Spec,
    );
    let hiragana_a = layout_key('あ', 'ぁ', 'a');
    each_flags(
        out,
        "U10",
        &[8],
        press(hiragana_a, NONE).text("あ"),
        BASE,
        &csi_u(12354),
        Source::Spec,
    );
    ime_commits(out);
    each_flags(
        out,
        "U16",
        &[1],
        press(e_acute, A).text("é"),
        BASE,
        &bytes(b"\x1b[233;3u"),
        Source::Spec,
    );
}

fn ime_commits(out: &mut Vec<Vector>) {
    let commit = press(Key::PureText, NONE).text("你");
    each_flags(
        out,
        "U11",
        &[0, 1],
        commit,
        BASE,
        &bytes("你".as_bytes()),
        Source::Spec,
    );
    each_flags(
        out,
        "U12",
        &[8 | 16],
        commit,
        BASE,
        &bytes(b"\x1b[0;;20320u"),
        Source::Spec,
    );
    // The spec is silent for flag 8 without flag 16, so kitty's behaviour decides: the
    // text itself.
    each_flags(
        out,
        "U13",
        &[8],
        commit,
        BASE,
        &bytes("你".as_bytes()),
        Source::KittyTieBreak,
    );
    each_flags(
        out,
        "U14",
        &[8 | 16],
        press(Key::PureText, NONE).text("😀"),
        BASE,
        &bytes(b"\x1b[0;;128512u"),
        Source::Spec,
    );
    each_flags(
        out,
        "U15",
        &[8 | 16],
        press(Key::PureText, NONE).text("ab"),
        BASE,
        &bytes(b"\x1b[0;;97:98u"),
        Source::Spec,
    );
}

// ---------------------------------------------------------------------------
// Releases and flag combinations
// ---------------------------------------------------------------------------

fn releases_and_flag_combinations(out: &mut Vec<Vector>) {
    let a = letter_a();
    each_flags(
        out,
        "R01",
        &[2 | 8],
        press(a, A).release(),
        BASE,
        &csi_u_event(97, 3, 3),
        Source::Spec,
    );
    each_flags(
        out,
        "R02",
        &[2 | 8],
        press(us('1'), S).release(),
        BASE,
        &csi_u_event(49, 2, 3),
        Source::Spec,
    );
    each_flags(
        out,
        "R03",
        &[2 | 8],
        press(a, U).release(),
        BASE,
        &csi_u_event(97, 9, 3),
        Source::Spec,
    );
    each_flags(
        out,
        "R04",
        &[1 | 2],
        press(a, C.with(S)).release(),
        BASE,
        &csi_u_event(97, 6, 3),
        Source::Spec,
    );
    each_flags(
        out,
        "R05.S+a",
        &[2 | 8],
        press(a, S).release(),
        BASE,
        &csi_u_event(97, 2, 3),
        Source::Spec,
    );
    each_flags(
        out,
        "R05.Space",
        &[2 | 8],
        press(us(' '), NONE).release(),
        BASE,
        &csi_u_event(32, 1, 3),
        Source::Spec,
    );
    each_flags(
        out,
        "R07",
        &[1 | 2],
        press(named(Named::Up), C).release(),
        BASE,
        &csi_final_event(5, 'A', 3),
        Source::Spec,
    );
    all_flags_combination(out);
}

/// Every kitty flag at once.
const ALL: u32 = 1 | 2 | 4 | 8 | 16;

const ENTER_KEY: Key = Key::Named(Named::Enter);
const UP_KEY: Key = Key::Named(Named::Up);

const ALL_FLAGS_ROWS: &[Row] = &[
    row("X01", SHIFT_A_TEXT, &[ALL], b"\x1b[97:65;2;65u", SPEC),
    row("X02", A_TEXT.repeat(), &[ALL], b"\x1b[97;1:2;97u", SPEC),
    row("X03", CTRL_A, &[ALL], b"\x1b[97;5u", SPEC),
    row(
        "X04",
        press(KEY_ONE, S).text("!"),
        &[ALL],
        b"\x1b[49:33;2;33u",
        SPEC,
    ),
    row("X05/P", press(ENTER_KEY, NONE), &[ALL], b"\x1b[13u", SPEC),
    row(
        "X05/L",
        press(ENTER_KEY, NONE).release(),
        &[ALL],
        b"\x1b[13;1:3u",
        SPEC,
    ),
    row("X06/P", press(UP_KEY, NONE), &[ALL], b"\x1b[A", SPEC),
    row(
        "X06/R",
        press(UP_KEY, NONE).repeat(),
        &[ALL],
        b"\x1b[1;1:2A",
        SPEC,
    ),
    row(
        "X07",
        press(Key::Function(1), NONE),
        &[ALL],
        b"\x1b[P",
        SPEC,
    ),
    row("X08", ALT_A_TEXT, &[ALL], b"\x1b[97;3u", SPEC),
    row("X09/a", A_TEXT, &[1 | 2 | 4], b"a", SPEC),
    row("X09/Up", press(UP_KEY, NONE), &[1 | 2], b"\x1b[A", SPEC),
    row("X11/a", A_TEXT, &[1 | 8], b"\x1b[97u", SPEC),
    row("X11/S+a", SHIFT_A_TEXT, &[8 | 16], b"\x1b[97;2;65u", SPEC),
    row("X11/C+a", CTRL_A, &[8 | 16], b"\x1b[97;5u", SPEC),
];

/// The rows that set every kitty flag at once.
fn all_flags_combination(out: &mut Vec<Vector>) {
    expand(out, ALL_FLAGS_ROWS);
}

// ---------------------------------------------------------------------------
// modifyOtherKeys
// ---------------------------------------------------------------------------

fn modify_other_keys(out: &mut Vec<Vector>) {
    let level2 = BASE.modify_other_keys(2);
    let level1 = BASE.modify_other_keys(1);
    each_flags(
        out,
        "O01.C+a",
        &[0],
        press(letter_a(), C),
        level2,
        &bytes(b"\x1b[27;5;97~"),
        Source::Xterm,
    );
    each_flags(
        out,
        "O01.C+[",
        &[0],
        press(us('['), C),
        level2,
        &bytes(b"\x1b[27;5;91~"),
        Source::Xterm,
    );
    // At level 1 Alt+Tab keeps the ESC prefix: xterm's code drops a bare Alt when
    // Alt and Meta share a modifier, the common keymap.
    each_flags(
        out,
        "O03",
        &[0],
        press(named(Named::Tab), A),
        level1,
        &bytes(b"\x1b\t"),
        Source::Xterm,
    );
    each_flags(
        out,
        "O04",
        &[0],
        press(named(Named::Tab), S),
        level2,
        &bytes(b"\x1b[27;2;9~"),
        Source::Xterm,
    );
    // The code is that of the shifted character.
    each_flags(
        out,
        "O05",
        &[0],
        press(letter_a(), C.with(S)),
        level2,
        &bytes(b"\x1b[27;6;65~"),
        Source::Xterm,
    );
    // At level 1 Alt+a keeps the ESC prefix, as Alt+Tab does.
    each_flags(
        out,
        "O06",
        &[0],
        press(letter_a(), A).text("a"),
        level1,
        &bytes(b"\x1ba"),
        Source::Xterm,
    );
    // At level 2 Alt is a modifier of the sequence.
    each_flags(
        out,
        "O07",
        &[0],
        press(letter_a(), A).text("a"),
        level2,
        &bytes(b"\x1b[27;3;97~"),
        Source::Xterm,
    );
    each_flags(
        out,
        "O08",
        &[0],
        press(named(Named::Tab), A),
        level2,
        &bytes(b"\x1b[27;3;9~"),
        Source::Xterm,
    );
}

// ---------------------------------------------------------------------------
// Encoder-direct
// ---------------------------------------------------------------------------

/// Findings only the encoder can show, because the GUI's call-site guards hide them.
fn encoder_direct(out: &mut Vec<Vector>) {
    // A release or repeat the encoder is asked for without flag 2 must not produce
    // the press bytes: the application would see the key twice.
    for flag in [8, 1] {
        out.push(Vector::encoder(
            format!("A19/enc/{}", flag_label(flag)),
            TerminalInput::Ascii(b'a'),
            release_meta(),
            BASE.flags(flag),
            bytes(b""),
            Source::KittyTieBreak,
        ));
    }
    for (name, input) in [
        ("Enter", TerminalInput::Enter),
        ("Tab", TerminalInput::Tab),
        ("Backspace", TerminalInput::Backspace),
    ] {
        for flag in [1, 8] {
            out.push(Vector::encoder(
                format!(
                    "{}/enc/{}",
                    if name == "Enter" {
                        "E04".to_owned()
                    } else {
                        format!("E07.{name}.E04")
                    },
                    flag_label(flag)
                ),
                input.clone(),
                release_meta(),
                BASE.flags(flag),
                bytes(b""),
                Source::KittyTieBreak,
            ));
        }
    }
    lock_and_modifier_codepoints(out);
    function_key_codepoints(out);
}

/// Lock and modifier keys report only under flag 8, so flag 1 must send nothing.
fn lock_and_modifier_codepoints(out: &mut Vec<Vector>) {
    for (name, code) in [
        ("CapsLock", 57358_u32),
        ("ScrollLock", 57359),
        ("NumLock", 57360),
        ("LeftShift", 57441),
    ] {
        out.push(Vector::encoder(
            format!("L02/enc.{name}/f1"),
            TerminalInput::KittyFunctional {
                codepoint: code,
                mods: KeyModifiers::NONE,
            },
            KeyEventMeta::PRESS,
            BASE.flags(1),
            bytes(b""),
            Source::KittyTieBreak,
        ));
    }
}

/// The function-key code points the encoder gets right, so a fix to the GUI path has
/// a working encoder to land on.
fn function_key_codepoints(out: &mut Vec<Vector>) {
    for (n, code) in [(13_u8, 57376_u32), (20, 57383), (35, 57398)] {
        for flag in [1, 8] {
            out.push(Vector::encoder(
                format!("F15/enc.F{n}/{}", flag_label(flag)),
                TerminalInput::FunctionKey(n, KeyModifiers::NONE),
                KeyEventMeta::PRESS,
                BASE.flags(flag),
                csi_u(code),
                Source::Spec,
            ));
        }
    }
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::NONE
    };
    out.push(Vector::encoder(
        "F17/enc.S+F13/f1",
        TerminalInput::FunctionKey(13, shift),
        KeyEventMeta::PRESS,
        BASE.flags(1),
        csi_u_mod(57376, 2),
        Source::Spec,
    ));
    out.push(Vector::encoder(
        "F17/enc.F13.L/f1|2",
        TerminalInput::FunctionKey(13, KeyModifiers::NONE),
        release_meta(),
        BASE.flags(1 | 2),
        csi_u_event(57376, 1, 3),
        Source::Spec,
    ));
}
