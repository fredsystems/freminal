// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Golden vectors for key encoding, with a ratchet on the deviations.
//!
//! Each vector is a key event (or an encoder call), the terminal modes it is made
//! under, and the bytes the kitty keyboard protocol specification, xterm's
//! `ctlseqs` or kitty's recorded behaviour give for it. The harness feeds every
//! vector through the same path the GUI takes today and compares the bytes.
//!
//! The ratchet is what makes the table useful while the encoder is still being
//! fixed:
//!
//! - a vector that is not in a list must match its expected bytes;
//! - a vector in `KNOWN_DEVIATIONS` must still mismatch and must still produce
//!   exactly the bytes pinned for it, so a fix has to delete its entry and a
//!   change that is still wrong is noticed;
//! - a vector in `OPEN` or `ACCEPTED_DIVERGENCES` has no single right answer, so
//!   only the bytes it produces today are pinned;
//! - a vector in `UNREPRESENTABLE` must still be something the GUI cannot send.
//!
//! The failures of one run are collected and reported together.

use std::collections::HashMap;

#[path = "kitty_keyboard_vectors/deviations.rs"]
mod deviations;
#[path = "kitty_keyboard_vectors/encoder.rs"]
mod encoder;
#[path = "kitty_keyboard_vectors/lowering.rs"]
mod lowering;
#[path = "kitty_keyboard_vectors/model.rs"]
mod model;
#[path = "kitty_keyboard_vectors/vectors.rs"]
mod vectors;

use deviations::{
    ACCEPTED_DIVERGENCES, AcceptedDivergence, KNOWN_DEVIATIONS, KnownDeviation, OPEN, OpenQuestion,
    UNREPRESENTABLE, UnrepresentableKey, is_allowed_tag, is_open_question,
};
use model::{Expect, Outcome, Vector};

/// The four lists the ratchet reads.
struct Lists<'a> {
    known: &'a [KnownDeviation],
    open: &'a [OpenQuestion],
    accepted: &'a [AcceptedDivergence],
    unrepresentable: &'a [UnrepresentableKey],
}

/// The lists the repository ships.
const SHIPPED: Lists<'static> = Lists {
    known: KNOWN_DEVIATIONS,
    open: OPEN,
    accepted: ACCEPTED_DIVERGENCES,
    unrepresentable: UNREPRESENTABLE,
};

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

/// An empty modifier field (`;;`) inside a CSI sequence means the same as `1`, so it
/// is compared as `;1;`. A sequence runs from `ESC [` to its final byte (0x40 to
/// 0x7E); `;;` anywhere else, such as in plain text, is left alone.
fn normalise(bytes: &[u8]) -> Vec<u8> {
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
            "{id}: lowers to {} but is not in UNREPRESENTABLE",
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
            "{id}: in KNOWN_DEVIATIONS but lowers to {}; move it to UNREPRESENTABLE or remove it",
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
            "{id}: in {list} but lowers to {}",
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
            "{}: in UNREPRESENTABLE but now lowers to {}; remove its entry and check the bytes",
            vector.id,
            outcome.describe()
        ));
    }
}

/// Run every vector through what the GUI sends today and compare it with the
/// lists. Returns every failure.
fn check(vectors: &[Vector], lists: &Lists<'_>) -> Vec<String> {
    check_with(vectors, lists, lowering::run)
}

/// Run every vector through `run` and compare it with the lists. Returns every
/// failure.
fn check_with(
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

fn report(failures: &[String]) -> String {
    format!(
        "{} golden-vector failure(s):\n  {}",
        failures.len(),
        failures.join("\n  ")
    )
}

/// The rows the golden-vector table is made of. Every one must appear.
const TABLE_ROWS: &[&str] = &[
    "A01", "A04", "A05", "A07", "A09", "A10", "A11", "A12", "A13", "A14", "A15", "A16", "A17",
    "A19", "A21", "A22", "A25", "A26", "A27", "A28", "A30", "A31", "A32", "A34", "A35", "A36",
    "A37", "A38", "A39", "A41", "A42", "A44", "A46", "A47", "A48", "A49", "A50", "A51", "A52",
    "A53", "A54", "A56", "A57", "A58", "A59", "A60", "A61", "A62", "A63", "A64", "A66", "C01",
    "C03", "C04", "C08", "C10", "C18", "C19", "C20", "C21", "C26", "C27", "C28", "E00", "E01",
    "E02", "E03", "E04", "E05", "E07", "E08", "E09", "E10", "E12", "E13", "E14", "E15", "E16",
    "F01", "F03", "F04", "F05", "F06", "F07", "F08", "F09", "F11", "F12", "F13", "F14", "F15",
    "F17", "F19", "N01", "N02", "N03", "N04", "N05", "N06", "N07", "N08", "N09", "N10", "N11",
    "N13", "N14", "N15", "P01", "P02", "P03", "P04", "P05", "P07", "P08", "P10", "P11", "P12",
    "P13", "P14", "P15", "P16", "P17", "P18", "M01", "M02", "M03", "M05", "M08", "M09", "M10",
    "L01", "L02", "Y01", "Y02", "Y03", "Y04", "Y06", "U01", "U02", "U03", "U04", "U05", "U06",
    "U07", "U08", "U10", "U11", "U12", "U13", "U14", "U15", "U16", "R01", "R02", "R03", "R04",
    "R05", "R07", "X01", "X02", "X03", "X04", "X05", "X06", "X07", "X08", "X09", "X11", "O01",
    "O03", "O04", "O05", "O06",
];

/// The table row an id belongs to: the leading letters and digits.
fn row_of(id: &str) -> &str {
    id.split(['.', '/']).next().unwrap_or(id)
}

#[test]
fn every_vector_matches_or_is_a_listed_deviation() {
    let failures = check(&vectors::all_vectors(), &SHIPPED);
    assert!(failures.is_empty(), "{}", report(&failures));
}

/// The lists for the key-event encoder. Its accepted policies are the shipped
/// ones: the bytes they pin are the encoder's too.
const ENCODER_SHIPPED: Lists<'static> = Lists {
    known: encoder::ENCODER_DEVIATIONS,
    open: encoder::ENCODER_OPEN,
    accepted: ACCEPTED_DIVERGENCES,
    unrepresentable: encoder::ENCODER_UNREPRESENTABLE,
};

#[test]
fn every_key_vector_matches_or_is_a_listed_encoder_deviation() {
    let key_vectors = encoder::key_vectors(vectors::all_vectors());
    let failures = check_with(&key_vectors, &ENCODER_SHIPPED, encoder::run);
    assert!(failures.is_empty(), "{}", report(&failures));
}

#[test]
fn every_expected_row_appears_in_the_table() {
    let table = vectors::all_vectors();
    let present: std::collections::HashSet<&str> = table.iter().map(|v| row_of(&v.id)).collect();
    let missing: Vec<&&str> = TABLE_ROWS
        .iter()
        .filter(|row| !present.contains(**row))
        .collect();
    assert!(missing.is_empty(), "rows with no vector: {missing:?}");
}

#[test]
fn the_table_has_no_unexpected_row() {
    let table = vectors::all_vectors();
    let extra: std::collections::BTreeSet<&str> = table
        .iter()
        .map(|v| row_of(&v.id))
        .filter(|row| !TABLE_ROWS.contains(row))
        .collect();
    assert!(extra.is_empty(), "rows not expected: {extra:?}");
}

#[test]
fn every_tag_and_question_label_has_a_meaning_and_is_unique() {
    let tags: Vec<(&str, &str)> = deviations::ALLOWED_TAGS.to_vec();
    let questions: Vec<(&str, &str)> = deviations::OPEN_QUESTIONS.to_vec();
    for (kind, table) in [("tag", tags), ("question", questions)] {
        let mut seen = std::collections::HashSet::new();
        for (label, meaning) in table {
            assert!(
                !meaning.trim().is_empty(),
                "the {kind} `{label}` has no meaning"
            );
            assert!(seen.insert(label), "the {kind} `{label}` appears twice");
        }
    }
}

mod harness {
    //! The ratchet and the normaliser, tested on small fake tables so that a change to
    //! the shipped lists cannot hide a defect in the harness.

    use super::{Lists, check, normalise};
    use crate::lowering::run;
    use crate::model::{Expect, Key, KeyEvent, Modes, Mods, Outcome, Source, Vector};
    use freminal_terminal_emulator::input::{KeyEventMeta, TerminalInput};

    use crate::deviations::{AcceptedDivergence, KnownDeviation, OpenQuestion, UnrepresentableKey};

    /// A vector that sends `a` as plain text: the encoder produces `a`.
    fn sends_a(id: &str, expected: &[u8]) -> Vector {
        Vector::encoder(
            id,
            TerminalInput::Ascii(b'a'),
            KeyEventMeta::PRESS,
            Modes::DEFAULT,
            Expect::Bytes(expected.to_vec()),
            Source::Spec,
        )
    }

    /// A key event the GUI cannot send: Hyper has no source.
    fn hyper_key(id: &str) -> Vector {
        Vector::key(
            id,
            KeyEvent::press(Key::PureText, Mods::HYPER).text("a"),
            Modes::DEFAULT,
            Expect::Bytes(b"a".to_vec()),
            Source::Spec,
        )
    }

    const NO_LISTS: Lists<'static> = Lists {
        known: &[],
        open: &[],
        accepted: &[],
        unrepresentable: &[],
    };

    const fn known(id: &'static str, tag: &'static str, today: &'static [u8]) -> KnownDeviation {
        KnownDeviation {
            id,
            tag,
            today_bytes: today,
        }
    }

    const fn no_failures() -> Vec<String> {
        Vec::new()
    }

    fn failures_with(vectors: &[Vector], lists: &Lists<'_>) -> String {
        check(vectors, lists).join("\n")
    }

    #[test]
    fn an_empty_modifier_field_is_compared_as_one() {
        assert_eq!(normalise(b"\x1b[97;;97u"), b"\x1b[97;1;97u");
        assert_eq!(normalise(b"\x1b[97;1;97u"), b"\x1b[97;1;97u");
        assert_eq!(normalise(b"\x1b[0;;20320u"), b"\x1b[0;1;20320u");
    }

    #[test]
    fn consecutive_empty_fields_are_each_normalised_inside_a_sequence() {
        assert_eq!(normalise(b"\x1b[1;;;2u"), b"\x1b[1;1;1;2u");
        assert_eq!(normalise(b""), b"");
    }

    #[test]
    fn a_double_semicolon_outside_a_sequence_is_left_alone() {
        assert_eq!(normalise(b"a;;b"), b"a;;b");
        // After the sequence's final byte the text is plain again.
        assert_eq!(
            normalise(b"\x1b[97;;97u;;x\x1b[1;;2~"),
            b"\x1b[97;1;97u;;x\x1b[1;1;2~"
        );
        // An `[` that does not follow ESC does not start a sequence.
        assert_eq!(normalise(b"[1;;2"), b"[1;;2");
    }

    #[test]
    fn a_matching_vector_in_no_list_passes() {
        assert_eq!(check(&[sends_a("T1", b"a")], &NO_LISTS), no_failures());
    }

    #[test]
    fn an_unlisted_mismatch_fails_and_names_the_vector() {
        let report = failures_with(&[sends_a("T1", b"b")], &NO_LISTS);
        assert!(report.contains("T1"), "{report}");
        assert!(report.contains("KNOWN_DEVIATIONS"), "{report}");
    }

    #[test]
    fn a_listed_deviation_that_still_mismatches_passes() {
        let known = [known("T1", "B1", b"a")];
        let lists = Lists {
            known: &known,
            ..NO_LISTS
        };
        assert_eq!(check(&[sends_a("T1", b"b")], &lists), no_failures());
    }

    #[test]
    fn a_listed_deviation_that_now_matches_must_be_removed() {
        let known = [known("T1", "B1", b"x")];
        let lists = Lists {
            known: &known,
            ..NO_LISTS
        };
        let report = failures_with(&[sends_a("T1", b"a")], &lists);
        assert!(
            report.contains("remove its KNOWN_DEVIATIONS entry"),
            "{report}"
        );
    }

    #[test]
    fn a_listed_deviation_whose_bytes_change_is_reported() {
        let known = [known("T1", "B1", b"x")];
        let lists = Lists {
            known: &known,
            ..NO_LISTS
        };
        let report = failures_with(&[sends_a("T1", b"b")], &lists);
        assert!(report.contains("the bytes changed"), "{report}");
    }

    #[test]
    fn an_open_vector_is_pinned_to_its_bytes() {
        let open = [OpenQuestion {
            id: "T1",
            question: "Qx",
            candidates: "a or b",
            today_bytes: b"z",
        }];
        let lists = Lists {
            open: &open,
            ..NO_LISTS
        };
        let mut open_vector = sends_a("T1", b"ignored");
        open_vector.expected = Expect::Undecided;
        let report = failures_with(&[open_vector], &lists);
        assert!(report.contains("its bytes changed"), "{report}");
    }

    #[test]
    fn an_open_or_accepted_vector_with_expected_bytes_fails() {
        let open = [OpenQuestion {
            id: "T1",
            question: "Qx",
            candidates: "",
            today_bytes: b"a",
        }];
        let accepted = [AcceptedDivergence {
            id: "T2",
            policy: "p",
            today_bytes: b"a",
        }];
        let lists = Lists {
            open: &open,
            accepted: &accepted,
            ..NO_LISTS
        };
        let report = failures_with(&[sends_a("T1", b"a"), sends_a("T2", b"a")], &lists);
        assert!(
            report.contains("T1: in OPEN but has expected bytes"),
            "{report}"
        );
        assert!(
            report.contains("T2: in ACCEPTED_DIVERGENCES but has expected bytes"),
            "{report}"
        );
    }

    #[test]
    fn an_open_or_accepted_vector_without_expected_bytes_passes() {
        let open = [OpenQuestion {
            id: "T1",
            question: "Q1",
            candidates: "",
            today_bytes: b"a",
        }];
        let lists = Lists {
            open: &open,
            ..NO_LISTS
        };
        let mut vector = sends_a("T1", b"ignored");
        vector.expected = Expect::Undecided;
        assert_eq!(check(&[vector], &lists), no_failures());
    }

    #[test]
    fn an_accepted_divergence_is_pinned_to_its_bytes() {
        let accepted = [AcceptedDivergence {
            id: "T1",
            policy: "p",
            today_bytes: b"a",
        }];
        let lists = Lists {
            accepted: &accepted,
            ..NO_LISTS
        };
        let mut vector = sends_a("T1", b"ignored");
        vector.expected = Expect::Undecided;
        assert_eq!(check(&[vector], &lists), no_failures());
    }

    #[test]
    fn an_undecided_vector_in_no_list_fails() {
        let mut vector = sends_a("T1", b"a");
        vector.expected = Expect::Undecided;
        let report = failures_with(&[vector], &NO_LISTS);
        assert!(
            report.contains("neither OPEN nor ACCEPTED_DIVERGENCES"),
            "{report}"
        );
    }

    #[test]
    fn a_listed_id_that_is_not_in_the_table_fails() {
        let known = [known("missing", "B1", b"a")];
        let lists = Lists {
            known: &known,
            ..NO_LISTS
        };
        let report = failures_with(&[sends_a("T1", b"a")], &lists);
        assert!(
            report.contains("missing: listed in KNOWN_DEVIATIONS but not in the table"),
            "{report}"
        );
    }

    #[test]
    fn a_duplicate_vector_id_fails() {
        let report = failures_with(&[sends_a("T1", b"a"), sends_a("T1", b"a")], &NO_LISTS);
        assert!(report.contains("T1: the id appears twice"), "{report}");
    }

    #[test]
    fn an_unknown_tag_fails() {
        let known = [known("T1", "B99", b"a")];
        let lists = Lists {
            known: &known,
            ..NO_LISTS
        };
        let report = failures_with(&[sends_a("T1", b"b")], &lists);
        assert!(report.contains("`B99`"), "{report}");
    }

    #[test]
    fn an_unknown_question_id_fails() {
        let open = [
            OpenQuestion {
                id: "T1",
                question: "Q5",
                candidates: "",
                today_bytes: b"a",
            },
            OpenQuestion {
                id: "T2",
                question: "Q18",
                candidates: "",
                today_bytes: b"a",
            },
            OpenQuestion {
                id: "T3",
                question: "Q6",
                candidates: "",
                today_bytes: b"a",
            },
        ];
        let lists = Lists {
            open: &open,
            ..NO_LISTS
        };
        let vectors: Vec<Vector> = ["T1", "T2", "T3"]
            .into_iter()
            .map(|id| {
                let mut vector = sends_a(id, b"a");
                vector.expected = Expect::Undecided;
                vector
            })
            .collect();
        let report = failures_with(&vectors, &lists);
        assert_eq!(report.lines().count(), 2, "{report}");
        assert!(report.contains("T1: the question `Q5`"), "{report}");
        assert!(report.contains("T2: the question `Q18`"), "{report}");
    }

    #[test]
    fn a_vector_in_two_lists_fails() {
        let known = [known("T1", "B1", b"a")];
        let open = [OpenQuestion {
            id: "T1",
            question: "Qx",
            candidates: "",
            today_bytes: b"a",
        }];
        let lists = Lists {
            known: &known,
            open: &open,
            ..NO_LISTS
        };
        let report = failures_with(&[sends_a("T1", b"b")], &lists);
        assert!(report.contains("a vector belongs to one list"), "{report}");
    }

    #[test]
    fn an_unrepresentable_vector_must_be_listed() {
        let report = failures_with(&[hyper_key("T1")], &NO_LISTS);
        assert!(report.contains("not in UNREPRESENTABLE"), "{report}");
    }

    #[test]
    fn a_listed_unrepresentable_vector_passes_and_a_representable_one_fails() {
        let listed = [
            UnrepresentableKey {
                id: "T1",
                tag: "MISSING-KEYS",
            },
            UnrepresentableKey {
                id: "T2",
                tag: "MISSING-KEYS",
            },
        ];
        let lists = Lists {
            unrepresentable: &listed,
            ..NO_LISTS
        };
        let report = failures_with(&[hyper_key("T1"), sends_a("T2", b"a")], &lists);
        assert!(!report.contains("T1"), "{report}");
        assert!(
            report.contains("T2: in UNREPRESENTABLE but now lowers"),
            "{report}"
        );
    }

    #[test]
    fn all_failures_are_reported_together() {
        let report = failures_with(
            &[
                sends_a("T1", b"b"),
                sends_a("T2", b"c"),
                sends_a("T3", b"d"),
            ],
            &NO_LISTS,
        );
        assert_eq!(report.lines().count(), 3, "{report}");
    }

    /// What the lowering produces for a US-layout key with `mods` held.
    fn lowered_bytes(key: char, mods: Mods, text: &'static str, flags: u32) -> Outcome {
        let key = Key::Text(crate::model::TextKey {
            unshifted: key,
            shifted: key.to_ascii_uppercase(),
            physical: key,
        });
        let vector = Vector::key(
            "probe",
            KeyEvent::press(key, mods).text(text),
            Modes::DEFAULT.flags(flags),
            Expect::Undecided,
            Source::Spec,
        );
        run(&vector)
    }

    #[test]
    fn ctrl_j_is_a_line_feed_under_every_flag() {
        for flags in [0, 1, 8] {
            assert_eq!(
                lowered_bytes('j', Mods::CTRL, "", flags),
                Outcome::Bytes(b"\n".to_vec()),
                "flags {flags}"
            );
        }
    }

    #[test]
    fn a_lone_ctrl_v_is_consumed_as_paste() {
        assert!(matches!(
            lowered_bytes('v', Mods::CTRL, "", 0),
            Outcome::Dropped(_)
        ));
    }

    #[test]
    fn super_does_not_suppress_text_on_the_host() {
        assert_eq!(
            lowered_bytes('a', Mods::SUPER, "a", 0),
            Outcome::Bytes(b"a".to_vec())
        );
    }

    #[test]
    fn alt_text_gets_the_escape_prefix_only_without_a_kitty_flag() {
        assert_eq!(
            lowered_bytes('a', Mods::ALT, "a", 0),
            Outcome::Bytes(b"\x1ba".to_vec())
        );
        assert_eq!(
            lowered_bytes('a', Mods::ALT, "a", 1),
            Outcome::Bytes(b"a".to_vec())
        );
    }
}
