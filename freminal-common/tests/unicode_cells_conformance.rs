// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Conformance of the `unicode_cells` segmentation loop against the Unicode 17
//! `GraphemeBreakTest.txt` vectors.

use freminal_common::buffer_states::unicode_cells::{
    UNICODE_VERSION, segment_boundaries_uax29_only,
};

/// The number of test lines in the Unicode 17.0.0 file.
const EXPECTED_TEST_LINES: usize = 766;

/// One parsed test line: the text and the byte offset where each cluster starts.
struct Vector {
    line: usize,
    text: String,
    starts: Vec<usize>,
}

/// Parse a `÷` / `×` separated line of hex code points.
fn parse_line(line_number: usize, line: &str) -> Option<Vector> {
    let body = line.split('#').next()?.trim();
    if body.is_empty() {
        return None;
    }
    let mut text = String::new();
    let mut starts = Vec::new();
    let mut pending_break = false;
    for token in body.split_whitespace() {
        match token {
            "÷" => pending_break = true,
            "×" => pending_break = false,
            hex => {
                let cp = u32::from_str_radix(hex, 16)
                    .unwrap_or_else(|e| panic!("line {line_number}: bad code point {hex}: {e}"));
                let c = char::from_u32(cp)
                    .unwrap_or_else(|| panic!("line {line_number}: U+{cp:X} is not a scalar"));
                if pending_break {
                    starts.push(text.len());
                }
                pending_break = false;
                text.push(c);
            }
        }
    }
    Some(Vector {
        line: line_number,
        text,
        starts,
    })
}

fn vectors() -> Vec<Vector> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/data/unicode-17/GraphemeBreakTest.txt"
    );
    let data = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("GraphemeBreakTest.txt is vendored at {path}: {e}"));
    data.lines()
        .enumerate()
        .filter_map(|(i, line)| parse_line(i + 1, line))
        .collect()
}

#[test]
fn segmentation_library_is_unicode_17() {
    assert_eq!(unicode_segmentation::UNICODE_VERSION, (17, 0, 0));
    assert_eq!(UNICODE_VERSION, (17, 0, 0));
}

#[test]
fn every_grapheme_break_vector_is_reproduced() {
    let all = vectors();
    assert_eq!(all.len(), EXPECTED_TEST_LINES, "test lines parsed");
    let failures: Vec<String> = all
        .iter()
        .filter_map(|v| {
            let got = segment_boundaries_uax29_only(&v.text);
            (got != v.starts).then(|| {
                format!(
                    "line {}: text {:?}: expected {:?}, got {:?}",
                    v.line, v.text, v.starts, got
                )
            })
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} vectors failed:\n{}",
        failures.len(),
        all.len(),
        failures.join("\n")
    );
}
