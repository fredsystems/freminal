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
//! Tab groups: a layout that resolves has, in every window, tabs that name
//! only declared groups, every declared group holding at least one tab, and
//! each group's tabs in one unbroken run. `validate` is what enforces this, so
//! the check is an oracle on it, beyond the parse and round trip.
//!
//! Invariant asserted: a parsed layout serialises, the output re-parses, and
//! the re-serialised document is byte-identical to the first. A layout that
//! resolves also has, in every window, only declared tab groups, each holding
//! at least one tab, with each group's tabs in one unbroken run (the group
//! oracle above). Beyond that, the target does not panic, hang or run out of
//! memory.

#![no_main]

use std::collections::HashSet;
use std::path::Path;

use freminal_common::layout::{Layout, ResolvedWindow};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(layout) = Layout::from_str_content(Path::new("fuzz-layout.toml"), text) else {
        return;
    };

    let _ = layout.validate();
    if let Ok(resolved) = layout.resolve() {
        for window in &resolved.windows {
            assert_groups_well_formed(window);
        }
    }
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

/// Assert the group rules `validate` promises for a window that resolved.
fn assert_groups_well_formed(window: &ResolvedWindow) {
    let declared: HashSet<&str> = window.tab_groups.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(
        declared.len(),
        window.tab_groups.len(),
        "a group id is repeated in a window that validated"
    );

    let mut finished: HashSet<&str> = HashSet::new();
    let mut current: Option<&str> = None;
    for tab in &window.tabs {
        let member = tab.group.as_deref();
        if let Some(id) = member {
            assert!(
                declared.contains(id),
                "a tab names the undeclared group {id:?}"
            );
        }
        if member != current {
            if let Some(previous) = current {
                finished.insert(previous);
            }
            if let Some(id) = member {
                assert!(
                    !finished.contains(id),
                    "the tabs of group {id:?} are not contiguous"
                );
            }
            current = member;
        }
    }

    for group in &window.tab_groups {
        assert!(
            window
                .tabs
                .iter()
                .any(|t| t.group.as_deref() == Some(group.id.as_str())),
            "group {:?} has no tabs",
            group.id
        );
    }
}
