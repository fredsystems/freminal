// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Golden vectors for key encoding, with a ratchet on the deviations, run at the
//! encoder level.
//!
//! Each vector is a key event (or an encoder call), the terminal modes it is made
//! under, and the bytes the kitty keyboard protocol specification, xterm's
//! `ctlseqs` or kitty's recorded behaviour give for it. The table, the ratchet and
//! the vocabulary live in `freminal_terminal_emulator::test_support`, so the GUI
//! crate can run the same vectors through its real key path against lists of its
//! own. This harness runs them against the encoder:
//!
//! - every key vector goes to `KeyEvent::encode`, against the encoder's lists;
//! - every vector that calls `TerminalInput::to_payload` directly runs against its
//!   own list.
//!
//! The ratchet is what makes the table useful while the encoder is still being
//! fixed:
//!
//! - a vector that is not in a list must match its expected bytes;
//! - a vector in a deviations list must still mismatch and must still produce
//!   exactly the bytes pinned for it, so a fix has to delete its entry and a
//!   change that is still wrong is noticed;
//! - a vector in an open or accepted list has no single right answer, so only the
//!   bytes it produces today are pinned;
//! - a vector in an unrepresentable list must still be something that cannot be
//!   given to the encoder.
//!
//! The failures of one run are collected and reported together.

use freminal_terminal_emulator::test_support::kitty_key_vectors::{
    ratchet::{Lists, OPEN_QUESTIONS, check_with, label_problems, report},
    vectors,
};

#[path = "kitty_keyboard_vectors/encoder.rs"]
mod encoder;

/// The lists for the key-event encoder.
const ENCODER_SHIPPED: Lists<'static> = Lists {
    known: encoder::ENCODER_DEVIATIONS,
    open: encoder::ENCODER_OPEN,
    accepted: encoder::ENCODER_ACCEPTED,
    unrepresentable: encoder::ENCODER_UNREPRESENTABLE,
    questions: &OPEN_QUESTIONS,
};

/// The lists for the vectors that call the encoder directly.
const DIRECT_SHIPPED: Lists<'static> = Lists {
    known: encoder::DIRECT_DEVIATIONS,
    open: &[],
    accepted: &[],
    unrepresentable: &[],
    questions: &OPEN_QUESTIONS,
};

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
    "O03", "O04", "O05", "O06", "O07", "O08",
];

/// The table row an id belongs to: the leading letters and digits.
fn row_of(id: &str) -> &str {
    id.split(['.', '/']).next().unwrap_or(id)
}

#[test]
fn every_key_vector_matches_or_is_a_listed_encoder_deviation() {
    let key_vectors = encoder::key_vectors(vectors::all_vectors());
    let failures = check_with(&key_vectors, &ENCODER_SHIPPED, encoder::run);
    assert!(failures.is_empty(), "{}", report(&failures));
}

#[test]
fn every_direct_vector_matches_or_is_a_listed_deviation() {
    let direct = encoder::direct_vectors(vectors::all_vectors());
    let failures = check_with(&direct, &DIRECT_SHIPPED, encoder::run_direct);
    assert!(failures.is_empty(), "{}", report(&failures));
}

#[test]
fn every_vector_is_run_by_exactly_one_runner() {
    let all = vectors::all_vectors();
    let total = all.len();
    let keys = encoder::key_vectors(all.clone()).len();
    let direct = encoder::direct_vectors(all).len();
    assert_eq!(keys + direct, total);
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
    let problems = label_problems();
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

mod harness {
    //! The ratchet and the normaliser, tested on small fake tables so that a change to
    //! the shipped lists cannot hide a defect in the harness.

    use super::encoder::run_direct;
    use freminal_terminal_emulator::input::{KeyEventMeta, TerminalInput};
    use freminal_terminal_emulator::test_support::kitty_key_vectors::model::{
        Expect, Key, KeyEvent, Modes, Mods, Source, Vector,
    };
    use freminal_terminal_emulator::test_support::kitty_key_vectors::ratchet::{
        AcceptedDivergence, KnownDeviation, Lists, OpenQuestion, UnrepresentableKey, check_with,
        normalise,
    };

    /// Run `vectors` through the direct runner: a key event has no direct call and
    /// is unrepresentable there, which is what the unrepresentable tests need.
    fn check(vectors: &[Vector], lists: &Lists<'_>) -> Vec<String> {
        check_with(vectors, lists, run_direct)
    }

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

    /// A key event the direct runner cannot be given.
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
        questions: &[("QT", "a question for the ratchet's own tests")],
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
            question: "QT",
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
                question: "Q7",
                candidates: "",
                today_bytes: b"a",
            },
            OpenQuestion {
                id: "T4",
                question: "QT",
                candidates: "",
                today_bytes: b"a",
            },
        ];
        let lists = Lists {
            open: &open,
            ..NO_LISTS
        };
        let vectors: Vec<Vector> = ["T1", "T2", "T3", "T4"]
            .into_iter()
            .map(|id| {
                let mut vector = sends_a(id, b"a");
                vector.expected = Expect::Undecided;
                vector
            })
            .collect();
        let report = failures_with(&vectors, &lists);
        assert_eq!(report.lines().count(), 3, "{report}");
        assert!(report.contains("T1: the question `Q5`"), "{report}");
        assert!(report.contains("T2: the question `Q18`"), "{report}");
        assert!(report.contains("T3: the question `Q7`"), "{report}");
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
            report.contains("T2: in UNREPRESENTABLE but now produces"),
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
}
