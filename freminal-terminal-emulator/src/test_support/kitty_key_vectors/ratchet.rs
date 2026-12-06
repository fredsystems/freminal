// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The ratchet: lists of known deviations from the golden vectors, and the check
//! that holds a table of vectors to them.
//!
//! Every vector not named in a list must match its expected bytes. A vector named
//! in one is pinned to what the implementation produces, so a change that moves
//! it, even to another wrong answer, is seen. The lists shrink as the
//! implementation is fixed: a fix removes its entries, and the ratchet fails until
//! it does.
//!
//! - a vector that is not in a list must match its expected bytes;
//! - a vector in `known` must still mismatch and must still produce exactly the
//!   bytes pinned for it;
//! - a vector in `open` or `accepted` has no single right answer, so only the
//!   bytes it produces are pinned;
//! - a vector in `unrepresentable` must still be something the implementation
//!   cannot be given.
//!
//! The failures of one run are collected and reported together.

use std::collections::HashMap;

use super::model::{Expect, Outcome, Vector};

/// A vector the implementation gets wrong, with the finding that explains why.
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

/// A vector the implementation cannot be given at all.
#[derive(Clone, Copy, Debug)]
pub struct UnrepresentableKey {
    pub id: &'static str,
    pub tag: &'static str,
}

#[must_use]
pub const fn known(
    id: &'static str,
    tag: &'static str,
    today_bytes: &'static [u8],
) -> KnownDeviation {
    KnownDeviation {
        id,
        tag,
        today_bytes,
    }
}

#[must_use]
pub const fn open(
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

#[must_use]
pub const fn accepted(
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

#[must_use]
pub const fn unrepresentable(id: &'static str, tag: &'static str) -> UnrepresentableKey {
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

/// Whether `question` is one an `open` entry may name.
#[must_use]
pub fn is_open_question(question: &str) -> bool {
    OPEN_QUESTIONS.iter().any(|(label, _)| *label == question)
}

/// The tags a list entry may carry, each with what it stands for: the encoder
/// audit findings (`B`), the findings added while building this table (`N`) and
/// the labels for work routed from elsewhere.
pub const ALLOWED_TAGS: [(&str, &str); 28] = [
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
    (
        "LEGACY-CSI-U",
        "a functional key with no legacy encoding (F13 to F35, media, Print Screen, Pause) is sent as `CSI u` at flags 0, following the spec's legacy rule that keys not described in its legacy section use the `CSI u` encoding; the GUI sends nothing",
    ),
];

/// Whether `tag` is one a list entry may carry.
#[must_use]
pub fn is_allowed_tag(tag: &str) -> bool {
    ALLOWED_TAGS.iter().any(|(label, _)| *label == tag)
}

/// The four lists the ratchet reads.
#[derive(Clone, Copy, Debug)]
pub struct Lists<'a> {
    /// Vectors that are wrong and pinned to the bytes they produce.
    pub known: &'a [KnownDeviation],
    /// Vectors whose right answer is an open question.
    pub open: &'a [OpenQuestion],
    /// Vectors where the specification permits a policy.
    pub accepted: &'a [AcceptedDivergence],
    /// Vectors the implementation cannot be given.
    pub unrepresentable: &'a [UnrepresentableKey],
}

/// A vector's entry in one of the lists.
#[derive(Clone, Copy)]
enum Listing<'a> {
    Known(&'a KnownDeviation),
    Open(&'a OpenQuestion),
    Accepted(&'a AcceptedDivergence),
    Unrepresentable,
}

impl Listing<'_> {
    const fn list_name(&self) -> &'static str {
        match self {
            Self::Known(_) => "KNOWN_DEVIATIONS",
            Self::Open(_) => "OPEN",
            Self::Accepted(_) => "ACCEPTED_DIVERGENCES",
            Self::Unrepresentable => "UNREPRESENTABLE",
        }
    }
}

/// Rewrite an empty modifier field (`;;`) inside a CSI sequence as `;1;`.
///
/// The two mean the same, so they are compared as one. A sequence runs from
/// `ESC [` to its final byte (0x40 to 0x7E); `;;` anywhere else, such as in plain
/// text, is left alone.
#[must_use]
pub fn normalise(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut in_csi = false;
    for (index, &byte) in bytes.iter().enumerate() {
        out.push(byte);
        if in_csi {
            if (0x40..=0x7e).contains(&byte) {
                in_csi = false;
            } else if byte == b';' && bytes.get(index + 1) == Some(&b';') {
                out.push(b'1');
            }
        } else if byte == b'[' && index > 0 && bytes.get(index - 1) == Some(&0x1b) {
            in_csi = true;
        }
    }
    out
}

fn shown(bytes: &[u8]) -> String {
    format!("`{}`", bytes.escape_ascii())
}

/// Index the vectors by id, recording every duplicate.
fn index_vectors<'a>(
    vectors: &'a [Vector],
    failures: &mut Vec<String>,
) -> HashMap<&'a str, &'a Vector> {
    let mut index = HashMap::new();
    for vector in vectors {
        if index.insert(vector.id.as_str(), vector).is_some() {
            failures.push(format!("{}: the id appears twice in the table", vector.id));
        }
    }
    index
}

/// Add one list entry, checking that the vector exists, is listed only once and has
/// a known tag.
fn register<'a>(
    listing: Listing<'a>,
    id: &'static str,
    tag: Option<&'static str>,
    index: &HashMap<&str, &Vector>,
    registry: &mut HashMap<&'a str, Listing<'a>>,
    failures: &mut Vec<String>,
) {
    if !index.contains_key(id) {
        failures.push(format!(
            "{id}: listed in {} but not in the table",
            listing.list_name()
        ));
    }
    if let Some(tag) = tag
        && !is_allowed_tag(tag)
    {
        failures.push(format!(
            "{id}: the tag `{tag}` in {} is not a known finding label",
            listing.list_name()
        ));
    }
    if let Some(previous) = registry.insert(id, listing) {
        failures.push(format!(
            "{id}: listed in {} and in {}; a vector belongs to one list",
            previous.list_name(),
            listing.list_name()
        ));
    }
}

fn build_registry<'a>(
    lists: &Lists<'a>,
    index: &HashMap<&str, &Vector>,
    failures: &mut Vec<String>,
) -> HashMap<&'a str, Listing<'a>> {
    let mut registry = HashMap::new();
    for entry in lists.known {
        register(
            Listing::Known(entry),
            entry.id,
            Some(entry.tag),
            index,
            &mut registry,
            failures,
        );
    }
    for entry in lists.open {
        if !is_open_question(entry.question) {
            failures.push(format!(
                "{}: the question `{}` in OPEN is not an open question (Q5, the empty modifier field, was resolved)",
                entry.id, entry.question
            ));
        }
        register(
            Listing::Open(entry),
            entry.id,
            None,
            index,
            &mut registry,
            failures,
        );
    }
    for entry in lists.accepted {
        register(
            Listing::Accepted(entry),
            entry.id,
            None,
            index,
            &mut registry,
            failures,
        );
    }
    for entry in lists.unrepresentable {
        register(
            Listing::Unrepresentable,
            entry.id,
            Some(entry.tag),
            index,
            &mut registry,
            failures,
        );
    }
    registry
}

/// Check a vector that is in no list: it must match.
fn check_unlisted(vector: &Vector, outcome: &Outcome, failures: &mut Vec<String>) {
    let id = &vector.id;
    let Some(actual) = outcome.bytes() else {
        failures.push(format!(
            "{id}: produces {} but is not in UNREPRESENTABLE",
            outcome.describe()
        ));
        return;
    };
    match &vector.expected {
        Expect::Undecided => failures.push(format!(
            "{id}: has no single expected answer but is in neither OPEN nor ACCEPTED_DIVERGENCES"
        )),
        Expect::Bytes(expected) if normalise(actual) != normalise(expected) => {
            failures.push(format!(
                "{id}: expected {} ({}), got {} under [{}]; fix the encoder, or add it to \
                 KNOWN_DEVIATIONS with its finding tag",
                shown(expected),
                vector.source.label(),
                outcome.describe(),
                vector.modes.describe()
            ));
        }
        Expect::Bytes(_) => {}
    }
}

/// Check a vector in `KNOWN_DEVIATIONS`: still wrong, and wrong in the pinned way.
fn check_known(
    vector: &Vector,
    entry: &KnownDeviation,
    outcome: &Outcome,
    failures: &mut Vec<String>,
) {
    let id = &vector.id;
    let Some(actual) = outcome.bytes() else {
        failures.push(format!(
            "{id}: in KNOWN_DEVIATIONS but produces {}; move it to UNREPRESENTABLE or remove it",
            outcome.describe()
        ));
        return;
    };
    let Expect::Bytes(expected) = &vector.expected else {
        failures.push(format!(
            "{id}: in KNOWN_DEVIATIONS but has no expected bytes; it belongs in OPEN"
        ));
        return;
    };
    if normalise(actual) == normalise(expected) {
        failures.push(format!(
            "{id}: now matches its expected bytes {}; remove its KNOWN_DEVIATIONS entry ({})",
            shown(expected),
            entry.tag
        ));
    } else if normalise(actual) != normalise(entry.today_bytes) {
        failures.push(format!(
            "{id}: still deviates ({}) but the bytes changed: pinned {}, now {}; \
             update today_bytes if the new output is also wrong",
            entry.tag,
            shown(entry.today_bytes),
            outcome.describe()
        ));
    }
}

/// Check that a vector with no single right answer still produces `pinned`. `note`
/// says why there is no single answer, for the failure message.
fn check_pinned(
    vector: &Vector,
    list: &str,
    note: &str,
    pinned: &[u8],
    outcome: &Outcome,
    failures: &mut Vec<String>,
) {
    let id = &vector.id;
    let Some(actual) = outcome.bytes() else {
        failures.push(format!(
            "{id}: in {list} but produces {}",
            outcome.describe()
        ));
        return;
    };
    if normalise(actual) != normalise(pinned) {
        failures.push(format!(
            "{id}: in {list} ({note}) and its bytes changed: pinned {}, now {} under [{}]",
            shown(pinned),
            outcome.describe(),
            vector.modes.describe()
        ));
    }
}

/// A vector in `OPEN` or `ACCEPTED_DIVERGENCES` has no single right answer, so it
/// must not carry expected bytes: a row with bytes would let the table claim an
/// answer the list says does not exist.
fn check_has_no_expected_bytes(vector: &Vector, list: &str, failures: &mut Vec<String>) {
    if matches!(vector.expected, Expect::Bytes(_)) {
        failures.push(format!(
            "{}: in {list} but has expected bytes; make the row Expect::Undecided, or \
             take it out of {list}",
            vector.id
        ));
    }
}

/// Check a vector in `UNREPRESENTABLE`: the GUI still cannot send it.
fn check_unrepresentable(vector: &Vector, outcome: &Outcome, failures: &mut Vec<String>) {
    if !matches!(outcome, Outcome::Unrepresentable(_)) {
        failures.push(format!(
            "{}: in UNREPRESENTABLE but now produces {}; remove its entry and check the bytes",
            vector.id,
            outcome.describe()
        ));
    }
}

/// Run every vector through `run` and compare it with the lists. Returns every
/// failure.
pub fn check_with(
    vectors: &[Vector],
    lists: &Lists<'_>,
    run: impl Fn(&Vector) -> Outcome,
) -> Vec<String> {
    let mut failures = Vec::new();
    let index = index_vectors(vectors, &mut failures);
    let registry = build_registry(lists, &index, &mut failures);
    for vector in vectors {
        let outcome = run(vector);
        match registry.get(vector.id.as_str()) {
            None => check_unlisted(vector, &outcome, &mut failures),
            Some(Listing::Known(entry)) => check_known(vector, entry, &outcome, &mut failures),
            Some(Listing::Open(entry)) => {
                check_has_no_expected_bytes(vector, "OPEN", &mut failures);
                check_pinned(
                    vector,
                    "OPEN",
                    &format!("{}: {}", entry.question, entry.candidates),
                    entry.today_bytes,
                    &outcome,
                    &mut failures,
                );
            }
            Some(Listing::Accepted(entry)) => {
                check_has_no_expected_bytes(vector, "ACCEPTED_DIVERGENCES", &mut failures);
                check_pinned(
                    vector,
                    "ACCEPTED_DIVERGENCES",
                    entry.policy,
                    entry.today_bytes,
                    &outcome,
                    &mut failures,
                );
            }
            Some(Listing::Unrepresentable) => {
                check_unrepresentable(vector, &outcome, &mut failures);
            }
        }
    }
    failures
}

#[must_use]
pub fn report(failures: &[String]) -> String {
    format!(
        "{} golden-vector failure(s):\n  {}",
        failures.len(),
        failures.join("\n  ")
    )
}

/// Problems with the two label tables: a label with no meaning, or one that
/// appears twice. Empty when both tables are sound.
#[must_use]
pub fn label_problems() -> Vec<String> {
    let mut problems = Vec::new();
    for (kind, table) in [
        ("tag", ALLOWED_TAGS.as_slice()),
        ("question", OPEN_QUESTIONS.as_slice()),
    ] {
        let mut seen = std::collections::HashSet::new();
        for (label, meaning) in table {
            if meaning.trim().is_empty() {
                problems.push(format!("the {kind} `{label}` has no meaning"));
            }
            if !seen.insert(label) {
                problems.push(format!("the {kind} `{label}` appears twice"));
            }
        }
    }
    problems
}
