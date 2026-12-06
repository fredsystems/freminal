// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Where freminal differs from the golden vectors, and what it does instead.
//!
//! Every vector not named here must match its expected bytes. A vector named here
//! is pinned to what freminal produces today, so a change that moves it, even to
//! another wrong answer, is seen. The lists shrink as the encoder is fixed: a fix
//! removes its entries, and the ratchet fails until it does.

/// A vector freminal gets wrong today, with the finding that explains why.
#[derive(Clone, Copy, Debug)]
pub struct KnownDeviation {
    pub id: &'static str,
    pub tag: &'static str,
    pub today_bytes: &'static [u8],
}

/// A vector whose correct bytes are an open question, pinned to today's output.
#[derive(Clone, Copy, Debug)]
pub struct OpenQuestion {
    pub id: &'static str,
    pub question: &'static str,
    pub candidates: &'static str,
    pub today_bytes: &'static [u8],
}

/// A vector where the specification permits a policy, and freminal's is pinned.
#[derive(Clone, Copy, Debug)]
pub struct AcceptedDivergence {
    pub id: &'static str,
    pub policy: &'static str,
    pub today_bytes: &'static [u8],
}

/// A vector the GUI cannot express at all, asserted to lower to nothing it can send.
#[derive(Clone, Copy, Debug)]
pub struct UnrepresentableKey {
    pub id: &'static str,
    pub tag: &'static str,
}

const fn known(id: &'static str, tag: &'static str, today_bytes: &'static [u8]) -> KnownDeviation {
    KnownDeviation {
        id,
        tag,
        today_bytes,
    }
}

const fn open(
    id: &'static str,
    question: &'static str,
    candidates: &'static str,
    today_bytes: &'static [u8],
) -> OpenQuestion {
    OpenQuestion {
        id,
        question,
        candidates,
        today_bytes,
    }
}

const fn accepted(
    id: &'static str,
    policy: &'static str,
    today_bytes: &'static [u8],
) -> AcceptedDivergence {
    AcceptedDivergence {
        id,
        policy,
        today_bytes,
    }
}

const fn unrepresentable(id: &'static str, tag: &'static str) -> UnrepresentableKey {
    UnrepresentableKey { id, tag }
}

/// The open questions an `OPEN` entry may name, each with what is undecided. The
/// label is the one `OPEN` entries carry; one question was resolved and has no entry.
pub const OPEN_QUESTIONS: [(&str, &str); 16] = [
    (
        "Q1",
        "legacy Ctrl+`-` and other unlisted punctuation: the key itself (spec, kitty) or 0x1F (xterm)",
    ),
    (
        "Q2",
        "legacy Ctrl+Shift+digit or punctuation: a C0 byte (spec's table, kitty) or `CSI u` with modifier 6 (spec's legacy rule)",
    ),
    ("Q3", "a text key's release under flag 2 without flag 8"),
    ("Q4", "application keypad (DECKPAM) with NumLock on"),
    (
        "Q6",
        "flag 2 alone on functional keys: legacy (today) or non-legacy, as kitty treats it",
    ),
    ("Q7", "a pure-text event under flag 8 without flag 16"),
    (
        "Q8",
        "omitting the base-layout key when it equals the key (kitty omits it)",
    ),
    ("Q9", "Ctrl+Backspace with DECBKM set"),
    (
        "Q10",
        "modified F3: `CSI 13;m ~` (spec, kitty) or `CSI 1;m R` (xterm)",
    ),
    ("Q11", "Shift+Tab under flag 1 (kitty sends `CSI 9;2 u`)"),
    ("Q12", "a lock key's own event carrying its lock bit"),
    (
        "Q13",
        "legacy F13 to F35, media, print and pause keys: a policy (kitty sends `CSI u`, the spec allows ignoring them)",
    ),
    ("Q14", "modified Enter, Tab and Backspace under flag 1"),
    (
        "Q15",
        "a lone Ctrl+V: the paste shortcut consumes it, or the key reaches the application under the active encoding",
    ),
    (
        "Q16",
        "the exact bytes xterm sends for a modified application-keypad key, which were not recorded",
    ),
    (
        "Q17",
        "the code xterm reports for Ctrl+Shift+a under modifyOtherKeys level 2: 65 or 97, unverified",
    ),
];

/// Whether `question` is one an `OPEN` entry may name.
pub fn is_open_question(question: &str) -> bool {
    OPEN_QUESTIONS.iter().any(|(label, _)| *label == question)
}

/// The tags a list entry may carry, each with what it stands for: the encoder
/// audit findings (`B`), the findings added while building this table (`N`) and
/// the labels for work routed from elsewhere.
pub const ALLOWED_TAGS: [(&str, &str); 27] = [
    (
        "B1",
        "Alt and Super never apply to text keys, because text arrives as a text event",
    ),
    ("B2", "modified Enter is dropped entirely"),
    (
        "B3",
        "Enter, Tab, Backspace and Escape carry no modifiers; Shift+Tab sends HT instead of `CSI Z`",
    ),
    (
        "B4",
        "key identity comes from typed text: wrong codes for non-ASCII and shifted symbols, Caps Lock read as Shift, repeat reported as press",
    ),
    (
        "B5",
        "the flag-4 shifted key is always emitted, and the base-layout key is faked",
    ),
    ("B6", "Ctrl+key hard-codes modifier 5"),
    (
        "B7",
        "Ctrl+digit and Ctrl+punctuation emit raw C0 bytes under flag 1, or are dropped",
    ),
    (
        "B8",
        "unmodified F1 to F4 and DECCKM arrows keep SS3 under flags 1 and 8",
    ),
    (
        "B9",
        "Enter, Tab and Backspace emit release and repeat without flag 8",
    ),
    ("B10", "flag 2 alone is inert"),
    (
        "B11",
        "keypad regressions from the raw-key intercept: NumLock-off navigation and text-producing keypad keys",
    ),
    ("B12", "F13 to F35 are unreachable from the GUI"),
    ("B13", "legacy modified F3 is sent as `CSI 1;m R`"),
    (
        "B14",
        "modifier-key events likely carry stale modifier bits on Wayland",
    ),
    (
        "B15",
        "double alternate-screen entry loses the main screen's keyboard stack",
    ),
    ("B16", "the release path reconstructs inputs lossily"),
    (
        "N1",
        "Ctrl+J maps to the line-feed input, which bypasses the kitty path and sends `\n` under every flag",
    ),
    (
        "N2",
        "the encoder returns press bytes for a release or repeat without flag 2",
    ),
    (
        "N3",
        "lock and modifier codepoints are encoded under flag 1; they report only under flag 8",
    ),
    (
        "N4",
        "Menu has the legacy encoding `CSI 29 ~` but freminal sends nothing without a kitty flag",
    ),
    (
        "N5",
        "the GUI drops Ctrl+Escape, Ctrl+Enter, Ctrl+Shift+X and other Ctrl keys with no control mapping",
    ),
    (
        "N6",
        "associated text holds the whole text event; the spec forbids control codes in it and treats a multi-character commit as one text event",
    ),
    (
        "KEYPAD-MODIFIER",
        "the application keypad sends `SS3 <final>` with no modifier parameter, as xterm adds, and VT52 keypad keys need `ESC ? <final>`",
    ),
    (
        "MOK-ALT",
        "under modifyOtherKeys xterm sends some Alt+letter combinations as `CSI 27;mod;code ~`; freminal always uses the ESC prefix",
    ),
    (
        "TEXT-MULTICHAR",
        "a multi-character text commit is sent as one `CSI u` per character, repeating the whole text on each",
    ),
    (
        "LOCK-STATE",
        "Caps Lock and Num Lock bits are not reported, because winit exposes no lock state",
    ),
    (
        "MISSING-KEYS",
        "keys the GUI cannot send: hyper, meta, ISO level 3 and 5 shifts and six media keys",
    ),
];

/// Whether `tag` is one a list entry may carry.
pub fn is_allowed_tag(tag: &str) -> bool {
    ALLOWED_TAGS.iter().any(|(label, _)| *label == tag)
}

pub const KNOWN_DEVIATIONS: &[KnownDeviation] = &[
    known("A11/f4|8", "B5", b"\x1b[97:65:97;2u"),
    known("A12/f4|8|16", "B5", b"\x1b[97:65:97;2;65u"),
    known("A13/f2|8", "B4", b"\x1b[97;2u"),
    known("A14/f2|8", "B4", b"\x1b[97u"),
    known("A26/f0", "B6", b"\x01"),
    known("A27/f1", "B6", b"\x1b[97;5u"),
    known("A27/f8", "B6", b"\x1b[97;5u"),
    known("A28/f1|4", "B6", b"\x1b[97;5u"),
    known("A28/f4", "B6", b"\x01"),
    known("A31/f1", "B1", b"a"),
    known("A31/f1|4", "B1", b"a"),
    known("A32/f8", "B1", b"\x1b[97u"),
    known("A32/f4|8", "B1", b"\x1b[97u"),
    known("A35/f1", "B1", b"A"),
    known("A36/f1|4", "B1", b"A"),
    known("A37/f0", "B6", b"\x01"),
    known("A38/f1", "B6", b"\x1b[97;5u"),
    known("A38/f8", "B6", b"\x1b[97;5u"),
    known("A39/f0", "B1", b"a"),
    known("A39/f1", "B1", b"a"),
    known("A39/f8", "B1", b"\x1b[97u"),
    known("A41/f1", "B1", b"A"),
    known("A46/f8", "B4", b"\x1b[97;2u"),
    known("A47/f8|16", "B4", b"\x1b[97;2;65u"),
    known("A48/f8", "B4", b"\x1b[97u"),
    known("A49/f1", "LOCK-STATE", b"\x1b[97;5u"),
    known("A51/f8", "B4", b"\x1b[33u"),
    known("A52/f8|16", "B4", b"\x1b[33;1;33u"),
    known("A53/f4|8", "B4", b"\x1b[33u"),
    known("A54/f8", "B4", b"\x1b[58u"),
    known("A56/f1|4", "B7", b""),
    known("A57/f1|4", "B7", b""),
    known("A60/f8", "B4", b"\x1b[32u"),
    known("A62/f0", "B6", b"\x00"),
    known("A66/f1", "B6", b"\x1b[32;5u"),
    known("C03.j/f1", "N1", b"\n"),
    known("C03.j/f8", "N1", b"\n"),
    known("C08.0/f0", "B7", b""),
    known("C08.0/f1", "B7", b""),
    known("C08.0/f8", "B7", b""),
    known("C08.1/f0", "B7", b""),
    known("C08.1/f1", "B7", b""),
    known("C08.1/f8", "B7", b""),
    known("C08.9/f0", "B7", b""),
    known("C08.9/f1", "B7", b""),
    known("C08.9/f8", "B7", b""),
    known("C10.2/f1", "B7", b"\x00"),
    known("C10.2/f8", "B7", b"\x1b[0u"),
    known("C10.3/f1", "B7", b"\x1b"),
    known("C10.3/f8", "B7", b"\x1b[27u"),
    known("C10.4/f1", "B7", b"\x1c"),
    known("C10.4/f8", "B7", b"\x1b[28u"),
    known("C10.5/f1", "B7", b"\x1d"),
    known("C10.5/f8", "B7", b"\x1b[29u"),
    known("C10.6/f1", "B7", b"\x1e"),
    known("C10.6/f8", "B7", b"\x1b[30u"),
    known("C10.7/f1", "B7", b"\x1f"),
    known("C10.7/f8", "B7", b"\x1b[31u"),
    known("C10.8/f1", "B7", b"\x7f"),
    known("C10.8/f8", "B7", b"\x1b[127u"),
    known("C18.//f1", "B7", b"\x1f"),
    known("C18.//f8", "B7", b"\x1b[31u"),
    known("C19.-/f1", "B7", b"\x1f"),
    known("C19.-/f8", "B7", b"\x1b[31u"),
    known("C20.=/f0", "B7", b""),
    known("C20.=/f1", "B7", b""),
    known("C20.=/f8", "B7", b""),
    known("C20.;/f0", "B7", b""),
    known("C20.;/f1", "B7", b""),
    known("C20.;/f8", "B7", b""),
    known("C20.'/f0", "B7", b""),
    known("C20.'/f1", "B7", b""),
    known("C20.'/f8", "B7", b""),
    known("C20.,/f0", "B7", b""),
    known("C20.,/f1", "B7", b""),
    known("C20.,/f8", "B7", b""),
    known("C20../f0", "B7", b""),
    known("C20../f1", "B7", b""),
    known("C20../f8", "B7", b""),
    known("C20.`/f0", "B7", b""),
    known("C20.`/f1", "B7", b""),
    known("C20.`/f8", "B7", b""),
    known("C21.//f1", "B7", b""),
    known("C21.//f8", "B7", b""),
    known("C21.2/f1", "B7", b"\x00"),
    known("C21.2/f8", "B7", b"\x1b[0u"),
    known("C21.6/f1", "B7", b"\x1e"),
    known("C21.6/f8", "B7", b"\x1b[30u"),
    known("C21.-/f1", "B7", b"\x1f"),
    known("C21.-/f8", "B7", b"\x1b[31u"),
    known("C21.`/f1", "B7", b""),
    known("C21.`/f8", "B7", b""),
    known("C26/f0", "B6", b"\x1b"),
    known("C26/f1", "B6", b"\x1b[91;5u"),
    known("C26/f8", "B6", b"\x1b[91;5u"),
    known("C27/f0", "B6", b"\x18"),
    known("C27/f1", "B6", b"\x1b[120;5u"),
    known("C27/f8", "B6", b"\x1b[120;5u"),
    known("E00.Enter.C/f0", "B2", b""),
    known("E00.Enter.C/f8", "B2", b""),
    known("E00.Enter.A/f0", "B2", b""),
    known("E00.Enter.A/f8", "B2", b""),
    known("E00.Enter.S/f0", "B2", b""),
    known("E00.Enter.S/f8", "B2", b""),
    known("E00.Enter.C+S/f0", "B2", b""),
    known("E00.Enter.C+S/f8", "B2", b""),
    known("E00.Enter.A+S/f0", "B2", b""),
    known("E00.Enter.A+S/f8", "B2", b""),
    known("E00.Enter.C+A/f0", "B2", b""),
    known("E00.Enter.C+A/f8", "B2", b""),
    known("E00.Escape.C/f0", "N5", b""),
    known("E00.Escape.C/f8", "N5", b""),
    known("E00.Escape.C/f1", "N5", b""),
    known("E00.Escape.A/f0", "B3", b"\x1b"),
    known("E00.Escape.A/f8", "B3", b"\x1b[27u"),
    known("E00.Escape.A/f1", "B3", b"\x1b[27u"),
    known("E00.Escape.S/f8", "B3", b"\x1b[27u"),
    known("E00.Escape.S/f1", "B3", b"\x1b[27u"),
    known("E00.Escape.C+S/f0", "N5", b""),
    known("E00.Escape.C+S/f8", "N5", b""),
    known("E00.Escape.C+S/f1", "N5", b""),
    known("E00.Escape.A+S/f0", "B3", b"\x1b"),
    known("E00.Escape.A+S/f8", "B3", b"\x1b[27u"),
    known("E00.Escape.A+S/f1", "B3", b"\x1b[27u"),
    known("E00.Escape.C+A/f0", "N5", b""),
    known("E00.Escape.C+A/f8", "N5", b""),
    known("E00.Escape.C+A/f1", "N5", b""),
    known("E00.Backspace.C/f0", "B3", b"\x7f"),
    known("E00.Backspace.C/f8", "B3", b"\x1b[127u"),
    known("E00.Backspace.A/f0", "B3", b"\x7f"),
    known("E00.Backspace.A/f8", "B3", b"\x1b[127u"),
    known("E00.Backspace.S/f8", "B3", b"\x1b[127u"),
    known("E00.Backspace.C+S/f0", "B3", b"\x7f"),
    known("E00.Backspace.C+S/f8", "B3", b"\x1b[127u"),
    known("E00.Backspace.A+S/f0", "B3", b"\x7f"),
    known("E00.Backspace.A+S/f8", "B3", b"\x1b[127u"),
    known("E00.Backspace.C+A/f0", "B3", b"\x7f"),
    known("E00.Backspace.C+A/f8", "B3", b"\x1b[127u"),
    known("E00.Tab.C/f8", "B3", b"\x1b[9u"),
    known("E00.Tab.A/f0", "B3", b"\t"),
    known("E00.Tab.A/f8", "B3", b"\x1b[9u"),
    known("E00.Tab.S/f0", "B3", b"\t"),
    known("E00.Tab.S/f8", "B3", b"\x1b[9u"),
    known("E00.Tab.C+S/f0", "B3", b"\t"),
    known("E00.Tab.C+S/f8", "B3", b"\x1b[9u"),
    known("E00.Tab.A+S/f0", "B3", b"\t"),
    known("E00.Tab.A+S/f8", "B3", b"\x1b[9u"),
    known("E00.Tab.C+A/f0", "B3", b"\t"),
    known("E00.Tab.C+A/f8", "B3", b"\x1b[9u"),
    known("E02/f1|2", "B9", b"\x1b[13;1:2u"),
    known("E03/f1|2", "B9", b"\x1b[13;1:3u"),
    known("E07.Tab.E02/f1|2", "B9", b"\x1b[9;1:2u"),
    known("E07.Tab.E03/f1|2", "B9", b"\x1b[9;1:3u"),
    known("E07.Backspace.E02/f1|2", "B9", b"\x1b[127;1:2u"),
    known("E07.Backspace.E03/f1|2", "B9", b"\x1b[127;1:3u"),
    known("E09/f2|8", "B16", b"\x1b[13;1:3u"),
    known("F03.F1/f1", "B8", b"\x1bOP"),
    known("F03.F1/f8", "B8", b"\x1bOP"),
    known("F03.F1/f1|2", "B8", b"\x1bOP"),
    known("F03.F2/f1", "B8", b"\x1bOQ"),
    known("F03.F2/f8", "B8", b"\x1bOQ"),
    known("F03.F2/f1|2", "B8", b"\x1bOQ"),
    known("F03.F4/f1", "B8", b"\x1bOS"),
    known("F03.F4/f8", "B8", b"\x1bOS"),
    known("F03.F4/f1|2", "B8", b"\x1bOS"),
    known("F15.F13/f1", "B12", b""),
    known("F15.F13/f8", "B12", b""),
    known("F15.F20/f1", "B12", b""),
    known("F15.F20/f8", "B12", b""),
    known("F15.F35/f1", "B12", b""),
    known("F15.F35/f8", "B12", b""),
    known("F17.S+F13/f1", "B12", b""),
    known("F17.F13/L/f1|2", "B12", b""),
    known("N04.Up/f1", "B8", b"\x1bOA"),
    known("N04.Up/f8", "B8", b"\x1bOA"),
    known("N04.Up/f1|2", "B8", b"\x1bOA"),
    known("N04.Down/f1", "B8", b"\x1bOB"),
    known("N04.Down/f8", "B8", b"\x1bOB"),
    known("N04.Down/f1|2", "B8", b"\x1bOB"),
    known("N04.Right/f1", "B8", b"\x1bOC"),
    known("N04.Right/f8", "B8", b"\x1bOC"),
    known("N04.Right/f1|2", "B8", b"\x1bOC"),
    known("N04.Left/f1", "B8", b"\x1bOD"),
    known("N04.Left/f8", "B8", b"\x1bOD"),
    known("N04.Left/f1|2", "B8", b"\x1bOD"),
    known("N08.Home/f1", "B8", b"\x1bOH"),
    known("N08.Home/f8", "B8", b"\x1bOH"),
    known("N08.End/f1", "B8", b"\x1bOF"),
    known("N08.End/f8", "B8", b"\x1bOF"),
    known("P03/f1", "B11", b"\x1b[57404u"),
    known("P05/f8", "LOCK-STATE", b"\x1b[57404u"),
    known("P18/f0", "KEYPAD-MODIFIER", b"\x1bOu"),
    known("P04/f0", "B11", b"5"),
    known("P10/ansi/f0", "B11", b"8"),
    known("P10/dk/f0", "B11", b"8"),
    known("P11/f1", "B11", b"\x1b[57407u"),
    known("P11/f8", "B11", b"\x1b[57407u"),
    known("P12.Home/f1", "B11", b"\x1b[57406u"),
    known("P12.End/f1", "B11", b"\x1b[57400u"),
    known("P12.PageUp/f1", "B11", b"\x1b[57408u"),
    known("P12.PageDown/f1", "B11", b"\x1b[57402u"),
    known("P12.Insert/f1", "B11", b"\x1b[57399u"),
    known("P12.Delete/f1", "B11", b"\x1b[57409u"),
    known("P13/f0", "B11", b"."),
    known("Y06.Menu/f0", "N4", b""),
    known("Y06.S+Menu/f0", "N4", b""),
    known("U05/f4|8", "B4", b"\x1b[233;2u"),
    known("U06/f4|8", "B5", b"\x1b[233u"),
    known("U07/f1|4", "B4", b"\x1b[99;5u"),
    known("U08/f4|8/f4|8", "B5", b"\x1b[1089u"),
    known("U12/f8|16", "B4", b"\x1b[20320;1;20320u"),
    known("U14/f8|16", "B4", b"\x1b[128512;1;128512u"),
    known(
        "U15/f8|16",
        "TEXT-MULTICHAR",
        b"\x1b[97;1;97:98u\x1b[98;1;97:98u",
    ),
    known("U16/f1", "B1", b"\xc3\xa9"),
    known("R01/f2|8", "B16", b"\x1b[97;1:3u"),
    known("R02/f2|8", "B16", b""),
    known("R03/f2|8", "B16", b"\x1b[97;1:3u"),
    known("R04/f1|2", "B16", b"\x1b[97;5:3u"),
    known("X01/f1|2|4|8|16", "B5", b"\x1b[97:65:97;2;65u"),
    known("X02/f1|2|4|8|16", "B4", b"\x1b[97;1;97u"),
    known("X04/f1|2|4|8|16", "B4", b"\x1b[33;1;33u"),
    known("X07/f1|2|4|8|16", "B8", b"\x1bOP"),
    known("X08/f1|2|4|8|16", "B1", b"\x1b[97;1;97u"),
    known("O03/f0", "MOK-ALT", b"\t"),
    known("O04/f0", "B3", b"\t"),
    known("O06/f0", "MOK-ALT", b"\x1ba"),
    known("A19/enc/f8", "N2", b"\x1b[97u"),
    known("A19/enc/f1", "N2", b"\x1b[97u"),
    known("E04/enc/f1", "B9", b"\x1b[13u"),
    known("E04/enc/f8", "B9", b"\x1b[13u"),
    known("E07.Tab.E04/enc/f1", "B9", b"\x1b[9u"),
    known("E07.Tab.E04/enc/f8", "B9", b"\x1b[9u"),
    known("E07.Backspace.E04/enc/f1", "B9", b"\x1b[127u"),
    known("E07.Backspace.E04/enc/f8", "B9", b"\x1b[127u"),
    known("L02/enc.CapsLock/f1", "N3", b"\x1b[57358u"),
    known("L02/enc.ScrollLock/f1", "N3", b"\x1b[57359u"),
    known("L02/enc.NumLock/f1", "N3", b"\x1b[57360u"),
    known("L02/enc.LeftShift/f1", "N3", b"\x1b[57441u"),
];

pub const OPEN: &[OpenQuestion] = &[
    open(
        "A17/f1|2",
        "Q3",
        "the release as `CSI 97;1:3 u` (spec) or nothing (kitty)",
        b"\x1b[97;1:3u",
    ),
    open(
        "A17/f2",
        "Q3",
        "the release as `CSI 97;1:3 u` (spec) or nothing (kitty)",
        b"",
    ),
    open(
        "C19.-/f0",
        "Q1",
        "`-` (spec and kitty) or 0x1F (xterm)",
        b"\x1f",
    ),
    open(
        "C21.//f0",
        "Q2",
        "a C0 byte (spec table, kitty) or `CSI <key>;6 u` (spec legacy rule)",
        b"",
    ),
    open(
        "C21.2/f0",
        "Q2",
        "a C0 byte (spec table, kitty) or `CSI <key>;6 u` (spec legacy rule)",
        b"\x00",
    ),
    open(
        "C21.6/f0",
        "Q2",
        "a C0 byte (spec table, kitty) or `CSI <key>;6 u` (spec legacy rule)",
        b"\x1e",
    ),
    open(
        "C21.-/f0",
        "Q2",
        "a C0 byte (spec table, kitty) or `CSI <key>;6 u` (spec legacy rule)",
        b"\x1f",
    ),
    open(
        "C21.`/f0",
        "Q2",
        "a C0 byte (spec table, kitty) or `CSI <key>;6 u` (spec legacy rule)",
        b"",
    ),
    open(
        "E00.Enter.C/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"",
    ),
    open(
        "E00.Enter.A/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"",
    ),
    open(
        "E00.Enter.S/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"",
    ),
    open(
        "E00.Enter.C+S/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"",
    ),
    open(
        "E00.Enter.A+S/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"",
    ),
    open(
        "E00.Enter.C+A/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"",
    ),
    open(
        "E00.Backspace.C/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"\x7f",
    ),
    open(
        "E00.Backspace.A/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"\x7f",
    ),
    open(
        "E00.Backspace.S/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"\x7f",
    ),
    open(
        "E00.Backspace.C+S/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"\x7f",
    ),
    open(
        "E00.Backspace.A+S/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"\x7f",
    ),
    open(
        "E00.Backspace.C+A/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"\x7f",
    ),
    open(
        "E00.Tab.C/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"\t",
    ),
    open(
        "E00.Tab.A/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"\t",
    ),
    open(
        "E00.Tab.S/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"\t",
    ),
    open(
        "E00.Tab.C+S/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"\t",
    ),
    open(
        "E00.Tab.A+S/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"\t",
    ),
    open(
        "E00.Tab.C+A/f1",
        "Q14",
        "`CSI <key>;<mods> u` (kitty) or the legacy bytes unchanged (spec)",
        b"\t",
    ),
    open(
        "E13/f0",
        "Q9",
        "0x08 (DECBKM alone) or 0x7F (Ctrl inverts the DECBKM choice); not settled",
        b"\x08",
    ),
    open(
        "F07/f0",
        "Q10",
        "`CSI 13;2 ~` (spec, kitty) or `CSI 1;2 R` (xterm)",
        b"\x1b[1;2R",
    ),
    open(
        "F13/P/f2",
        "Q6",
        "flag 2 alone treated as legacy (SS3 press, nothing on release) or as non-legacy (`CSI P`, `CSI 1;1:3 P`), as kitty does",
        b"\x1bOP",
    ),
    open(
        "F13/L/f2",
        "Q6",
        "flag 2 alone treated as legacy (SS3 press, nothing on release) or as non-legacy (`CSI P`, `CSI 1;1:3 P`), as kitty does",
        b"",
    ),
    open(
        "N05.Up/f2",
        "Q6",
        "SS3 under DECCKM, as legacy (today) or `CSI <final>`, as kitty does for flag 2 alone",
        b"\x1bOA",
    ),
    open(
        "N05.Down/f2",
        "Q6",
        "SS3 under DECCKM, as legacy (today) or `CSI <final>`, as kitty does for flag 2 alone",
        b"\x1bOB",
    ),
    open(
        "N05.Right/f2",
        "Q6",
        "SS3 under DECCKM, as legacy (today) or `CSI <final>`, as kitty does for flag 2 alone",
        b"\x1bOC",
    ),
    open(
        "N05.Left/f2",
        "Q6",
        "SS3 under DECCKM, as legacy (today) or `CSI <final>`, as kitty does for flag 2 alone",
        b"\x1bOD",
    ),
    open(
        "P02/f0/kp",
        "Q4",
        "`SS3 u` (application keypad) or `5` (NumLock overrides the application keypad, xterm)",
        b"\x1bOu",
    ),
    open(
        "P17.C+KP5/f0/kp",
        "Q16",
        "xterm adds a modifier parameter to application keypad keys; the exact form was not recorded",
        b"\x1bOu",
    ),
    open(
        "P17.S+KPEnter/f0/kp",
        "Q16",
        "xterm adds a modifier parameter to application keypad keys; the exact form was not recorded",
        b"\x1bOM",
    ),
    open(
        "L01/CapsLock/f8",
        "Q12",
        "`CSI 57358;65 u` (the lock bit set) or `CSI 57358 u`",
        b"",
    ),
    open(
        "U13/f8",
        "Q7",
        "`CSI 20320 u` (today), a key-number-0 form, or the text bytes",
        b"\x1b[20320u",
    ),
    open(
        "O05/f0",
        "Q17",
        "`CSI 27;6;65 ~` or `CSI 27;6;97 ~`; the code xterm reports was not verified",
        b"\x1b[27;5;97~",
    ),
    open(
        "C01.v/f0",
        "Q15",
        "the paste shortcut consumes Ctrl+V (today) or the key reaches the application as Ctrl+V under the active encoding",
        b"",
    ),
    open(
        "C01.v/f1",
        "Q15",
        "the paste shortcut consumes Ctrl+V (today) or the key reaches the application as Ctrl+V under the active encoding",
        b"",
    ),
    open(
        "C01.v/f8",
        "Q15",
        "the paste shortcut consumes Ctrl+V (today) or the key reaches the application as Ctrl+V under the active encoding",
        b"",
    ),
];

pub const ACCEPTED_DIVERGENCES: &[AcceptedDivergence] = &[
    accepted(
        "F19.F13/f0",
        "sending F13 and above, or a media key, without a kitty flag is a policy: the spec allows ignoring it, kitty sends `CSI u`",
        b"",
    ),
    accepted(
        "Y02.PlayPause/f0",
        "sending F13 and above, or a media key, without a kitty flag is a policy: the spec allows ignoring it, kitty sends `CSI u`",
        b"",
    ),
    accepted(
        "Y02.Stop/f0",
        "sending F13 and above, or a media key, without a kitty flag is a policy: the spec allows ignoring it, kitty sends `CSI u`",
        b"",
    ),
    accepted(
        "Y02.TrackNext/f0",
        "sending F13 and above, or a media key, without a kitty flag is a policy: the spec allows ignoring it, kitty sends `CSI u`",
        b"",
    ),
    accepted(
        "Y02.TrackPrevious/f0",
        "sending F13 and above, or a media key, without a kitty flag is a policy: the spec allows ignoring it, kitty sends `CSI u`",
        b"",
    ),
    accepted(
        "Y02.VolumeUp/f0",
        "sending F13 and above, or a media key, without a kitty flag is a policy: the spec allows ignoring it, kitty sends `CSI u`",
        b"",
    ),
    accepted(
        "Y02.VolumeDown/f0",
        "sending F13 and above, or a media key, without a kitty flag is a policy: the spec allows ignoring it, kitty sends `CSI u`",
        b"",
    ),
    accepted(
        "Y02.Mute/f0",
        "sending F13 and above, or a media key, without a kitty flag is a policy: the spec allows ignoring it, kitty sends `CSI u`",
        b"",
    ),
];

pub const UNREPRESENTABLE: &[UnrepresentableKey] = &[
    unrepresentable("A42/H/f1", "MISSING-KEYS"),
    unrepresentable("A42/M/f1", "MISSING-KEYS"),
    unrepresentable("M09.LHyper/f8", "MISSING-KEYS"),
    unrepresentable("M09.LMeta/f8", "MISSING-KEYS"),
    unrepresentable("M09.RHyper/f8", "MISSING-KEYS"),
    unrepresentable("M09.RMeta/f8", "MISSING-KEYS"),
    unrepresentable("M10.Level3/f8", "MISSING-KEYS"),
    unrepresentable("M10.Level5/f8", "MISSING-KEYS"),
    unrepresentable("Y03.Play/f1", "MISSING-KEYS"),
    unrepresentable("Y03.Play/f8", "MISSING-KEYS"),
    unrepresentable("Y03.Pause/f1", "MISSING-KEYS"),
    unrepresentable("Y03.Pause/f8", "MISSING-KEYS"),
    unrepresentable("Y03.Reverse/f1", "MISSING-KEYS"),
    unrepresentable("Y03.Reverse/f8", "MISSING-KEYS"),
    unrepresentable("Y03.FastForward/f1", "MISSING-KEYS"),
    unrepresentable("Y03.FastForward/f8", "MISSING-KEYS"),
    unrepresentable("Y03.Rewind/f1", "MISSING-KEYS"),
    unrepresentable("Y03.Rewind/f8", "MISSING-KEYS"),
    unrepresentable("Y03.Record/f1", "MISSING-KEYS"),
    unrepresentable("Y03.Record/f8", "MISSING-KEYS"),
];
