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
//! The writer's output is deterministic: `env` and `[layout.variables]` are
//! ordered maps, so their keys are always written in sorted order. Two layouts
//! holding the same entries therefore serialise to byte-identical documents,
//! and the comparison is exact, with nothing normalised.
//!
//! Invariant asserted: a parsed layout serialises, the output re-parses, and
//! the re-serialised document is byte-identical to the first. Beyond that, the
//! target does not panic, hang or run out of memory.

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
        first, second,
        "layout changed across a round trip\nfirst:\n{first}\nsecond:\n{second}"
    );
});
