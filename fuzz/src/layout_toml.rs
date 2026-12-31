//! The `layout_toml` target's committed seeds, through its parser and the
//! resolution it goes on to.

use std::collections::HashMap;
use std::path::Path;

use freminal_common::layout::{Layout, ResolvedNode};

/// The seeds that are there to be refused, each named after its fault. The
/// first five do not parse; the others parse and do not resolve.
const REFUSED: &[(&str, &str)] = &[
    ("duplicate_pane_ids", "duplicate pane id"),
    // A string, then values of the wrong type, for a pane's environment.
    ("env_as_string", "invalid type: string, expected a map"),
    (
        "env_wrong_types",
        "invalid type: integer, expected a string",
    ),
    (
        "missing_position_and_dangling_parent",
        "has a parent but no 'position'",
    ),
    ("parent_cycle", "cycle detected"),
    ("tab_groups_interleaved", "are not contiguous"),
    // The same two faults for the layout's variables.
    (
        "variables_as_string",
        "invalid type: string, expected a map",
    ),
    (
        "variables_wrong_types",
        "invalid type: integer, expected a string",
    ),
    ("wrong_types", "expected u32"),
];

/// Parse `bytes` as the target does.
fn parse(bytes: &[u8]) -> Result<Layout, String> {
    let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
    Layout::from_str_content(Path::new("seed.toml"), text).map_err(|error| format!("{error:?}"))
}

#[test]
fn every_seed_resolves_unless_it_is_meant_not_to() {
    crate::corpus_files::assert_refusals("layout_toml", REFUSED, |bytes| {
        parse(bytes)?
            .resolve()
            .map(drop)
            .map_err(|error| format!("{error:?}"))
    });
}

/// The seed named for substitution names something to substitute, and it is
/// substituted. The target itself does not substitute, since that reads the
/// process environment.
#[test]
fn the_substitution_seed_has_its_variables_applied() {
    let seeds = crate::corpus_files::seeds("layout_toml");
    let seed = seeds
        .iter()
        .find(|(name, _)| name == "documented_env_substitution")
        .expect("the seed is committed");
    let resolved = parse(&seed.1)
        .expect("the seed parses")
        .apply_variables(&["/project".to_owned()], &HashMap::new())
        .resolve()
        .expect("the seed resolves");
    let root = resolved
        .windows
        .first()
        .and_then(|window| window.tabs.first())
        .and_then(|tab| tab.root.as_ref());
    let Some(ResolvedNode::Leaf(pane)) = root else {
        panic!("the seed has one pane, not {root:?}");
    };
    // An unset environment variable is left as written.
    let profile = std::env::var("AWS_PROFILE").unwrap_or_else(|_| "$ENV{AWS_PROFILE}".to_owned());
    assert_eq!(pane.directory.as_deref(), Some("/project"));
    let value = |name: &str| pane.env.vars().get(name).map(String::as_str);
    assert_eq!(value("PROJECT_ROOT"), Some("/project"));
    assert_eq!(value("AWS_PROFILE"), Some(profile.as_str()));
}
