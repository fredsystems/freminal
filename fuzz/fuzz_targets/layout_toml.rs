//! Fuzz saved-layout TOML parsing and the pure layout operations built on it.
//!
//! Layout files are user-authored TOML. Valid UTF-8 input is parsed with
//! `Layout::from_str_content`; a successful parse is then validated
//! (`validate`), resolved into a pane tree (`resolve`, which also validates)
//! and re-serialised (`to_toml_string`). Non-UTF-8 input is skipped.
//!
//! Deliberately NOT called: `apply_variables`, which expands `$ENV{NAME}` and
//! `~` from the process environment, and `from_file` / `save_to_file`, which
//! touch the filesystem. `resolve` and the others are pure.
//!
//! Round trip: a layout that parsed must serialise (`to_toml_string`), the
//! output must parse again, and serialising that second layout must give the
//! same document. `Layout` is not `PartialEq`, so the two documents are
//! compared. `resolve` returns a new structure and leaves the `Layout` alone,
//! so the round trip is on the parsed layout, whether or not it validates.
//!
//! One exception, made explicitly: `env` and `[layout.variables]` are
//! `HashMap`s, so the order their keys are written in is unspecified and
//! differs between two maps holding the same entries. Key order inside a TOML
//! table carries no meaning, so the comparison sorts the lines of each table
//! (`canonical`). Nothing else is normalised. Sorting also reorders the lines
//! inside a multi-line value (a string or an array), which can only make two
//! different documents compare equal, never the reverse: it weakens the check
//! for those values and cannot cause a false failure.
//!
//! Invariant asserted: a parsed layout serialises, the output re-parses, and
//! the re-serialised document equals the first up to key order within a table.
//! Beyond that, the target does not panic, hang or run out of memory.

#![no_main]

use std::path::Path;

use freminal_common::layout::Layout;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(layout) = Layout::from_str_content(Path::new("fuzz-layout.toml"), text) else {
        return;
    };

    let _ = layout.validate();
    let _ = layout.resolve();
    let _ = layout.display_name();

    let first = layout.to_toml_string();
    assert!(
        first.is_ok(),
        "a layout that parsed failed to serialise: {first:?}"
    );
    let Ok(first) = first else {
        return;
    };
    let reparsed = Layout::from_str_content(Path::new("fuzz-layout-round-trip.toml"), &first);
    assert!(
        reparsed.is_ok(),
        "serialised layout failed to parse: {reparsed:?}\n{first}"
    );
    let Ok(reparsed) = reparsed else {
        return;
    };
    let second = reparsed.to_toml_string();
    assert!(
        second.is_ok(),
        "a re-parsed layout failed to serialise: {second:?}"
    );
    let Ok(second) = second else {
        return;
    };
    assert_eq!(
        canonical(&first),
        canonical(&second),
        "layout changed across a round trip\nfirst:\n{first}\nsecond:\n{second}"
    );
});

/// The document's lines grouped by table (a group starts at each line that
/// begins with `[`), with the lines inside each group sorted: key order within
/// a TOML table is not significant, and the writer's order for a `HashMap` is
/// not stable.
fn canonical(document: &str) -> Vec<Vec<&str>> {
    let mut tables: Vec<Vec<&str>> = vec![Vec::new()];
    for line in document.lines() {
        if line.starts_with('[') {
            tables.push(vec![line]);
        } else if let Some(table) = tables.last_mut() {
            table.push(line);
        }
    }
    for table in &mut tables {
        table.sort_unstable();
    }
    tables
}
