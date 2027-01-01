// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the version files and the published advisories must agree on while a
//! release is being prepared. Pure functions: nothing is read or written.

use std::collections::{BTreeMap, BTreeSet};

use semver::Version;
use serde_json::Value;

use super::range::VersionRange;
use crate::changelog::schema::ReleasedVersion;

/// The package name of freminal in an advisory's vulnerabilities.
const PACKAGE: &str = "freminal";

/// What the `patched_versions` of one vulnerability holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Patched<'a> {
    /// Null, missing or blank text.
    Empty,
    /// Some text.
    Set(&'a str),
    /// Not text at all.
    Malformed,
}

fn patched(vulnerability: &Value) -> Patched<'_> {
    match vulnerability.get("patched_versions") {
        None | Some(Value::Null) => Patched::Empty,
        Some(Value::String(text)) if text.trim().is_empty() => Patched::Empty,
        Some(Value::String(text)) => Patched::Set(text),
        Some(_) => Patched::Malformed,
    }
}

/// The vulnerabilities of an advisory; none when it has no such array.
fn vulnerabilities(advisory: &Value) -> &[Value] {
    advisory
        .get("vulnerabilities")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// What is wrong, split by whether it is about an advisory that the version
/// being released names. Only those say that writing its patched version would
/// be wrong.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Problems {
    /// Problems with an id the version being released names.
    pub blocking: Vec<String>,
    /// Every other problem.
    pub other: Vec<String>,
}

impl Problems {
    /// Every problem, the blocking ones first.
    #[must_use]
    pub fn into_all(self) -> Vec<String> {
        let mut all = self.blocking;
        all.extend(self.other);
        all
    }
}

/// The index, among the vulnerabilities of `advisory`, of the only one for
/// freminal; otherwise how many there are.
///
/// # Errors
///
/// Returns the count when it is not one.
pub fn our_vulnerability(advisory: &Value) -> Result<usize, usize> {
    let ours: Vec<usize> = vulnerabilities(advisory)
        .iter()
        .enumerate()
        .filter(|(_, vulnerability)| {
            vulnerability
                .pointer("/package/name")
                .and_then(Value::as_str)
                == Some(PACKAGE)
        })
        .map(|(index, _)| index)
        .collect();
    match ours.as_slice() {
        [index] => Ok(*index),
        _ => Err(ours.len()),
    }
}

/// What the version files say about advisories.
#[derive(Debug, Default)]
struct Named<'a> {
    /// The ids the version being released names in an entry.
    now: BTreeSet<&'a str>,
    /// The ids earlier versions name in an entry, each with those versions.
    before: BTreeMap<&'a str, Vec<&'a str>>,
    /// The ids the version being released lists as unfixed.
    unfixed: BTreeSet<&'a str>,
}

fn named<'a>(files: &'a [ReleasedVersion], newest: &Version) -> Named<'a> {
    let mut named = Named::default();
    let newest = newest.to_string();
    for file in files {
        let ids = file
            .entry
            .iter()
            .flat_map(|entry| entry.advisories.iter().map(String::as_str));
        if file.version == newest {
            named.now.extend(ids);
            named.unfixed.extend(
                file.unfixed_advisories
                    .iter()
                    .map(|advisory| advisory.id.as_str()),
            );
        } else {
            for id in ids {
                let versions = named.before.entry(id).or_default();
                if !versions.contains(&file.version.as_str()) {
                    versions.push(&file.version);
                }
            }
        }
    }
    named
}

/// The freminal vulnerability of the advisory `id`, or the problem when there
/// is not exactly one.
fn ours<'a>(id: &str, advisory: &'a Value) -> Result<&'a Value, String> {
    our_vulnerability(advisory)
        .map(|index| &vulnerabilities(advisory)[index])
        .map_err(|found| {
            format!(
                "{id} must have exactly one vulnerability for the package `{PACKAGE}`, \
                 found {found}"
            )
        })
}

/// Every problem between `files` and the `published` advisories, each naming
/// its advisory. `newest` is the version being released: the file in `files`
/// with that version is the one it names, and every other file is an earlier
/// release.
#[must_use]
pub fn problems(files: &[ReleasedVersion], published: &[Value], newest: &Version) -> Problems {
    let mut problems = Vec::new();
    let mut blocking = Vec::new();

    let mut by_id: BTreeMap<&str, &Value> = BTreeMap::new();
    for advisory in published {
        match advisory.get("ghsa_id").and_then(Value::as_str) {
            Some(id) => {
                by_id.insert(id, advisory);
            }
            None => problems.push("a published advisory has no `ghsa_id`".to_owned()),
        }
    }

    let named = named(files, newest);

    for id in by_id.keys() {
        if !named.now.contains(id) && !named.before.contains_key(id) && !named.unfixed.contains(id)
        {
            problems.push(format!(
                "{id} is published, but no version file names it in `advisories` and \
                 v{newest} does not list it in `unfixed_advisories`: in \
                 changelog/v{newest}.toml, name it in the `advisories` of the entry that \
                 fixes it, or list it in `unfixed_advisories`; or, if an earlier release \
                 fixed it, name it in that version's file in `changelog/`. An id in a \
                 `changelog.d/` fragment does not count until it is in a version file"
            ));
        }
    }

    for id in &named.now {
        if let Some(earlier) = named.before.get(id) {
            let earlier: Vec<String> = earlier
                .iter()
                .map(|version| format!("changelog/v{version}.toml"))
                .collect();
            blocking.push(format!(
                "{id} is named by changelog/v{newest}.toml and also by {}; \
                 an advisory is fixed by one release",
                earlier.join(", ")
            ));
            continue;
        }
        match by_id.get(id) {
            Some(advisory) => blocking.extend(fixed_now_problems(id, advisory, newest)),
            None => blocking.push(format!(
                "{id} is named by v{newest} but is not a published advisory"
            )),
        }
    }

    for (id, named_by) in &named.before {
        if named.now.contains(id) {
            continue;
        }
        match by_id.get(id) {
            Some(advisory) => problems.extend(earlier_problem(id, advisory, named_by)),
            None => problems.push(format!(
                "{id} is named by an earlier version but is not a published advisory"
            )),
        }
    }

    for id in &named.unfixed {
        let found_in = if named.now.contains(id) {
            &mut blocking
        } else {
            &mut problems
        };
        match by_id.get(id) {
            Some(advisory) => found_in.extend(unfixed_problem(id, advisory, newest)),
            None => found_in.push(format!(
                "{id} is listed as unfixed by v{newest} but is not a published advisory"
            )),
        }
    }

    Problems {
        blocking,
        other: problems,
    }
}

/// The problem of an advisory that the earlier versions `named_by` say they
/// fix. Its patched version may be a pre-release of one of them, but not later
/// than the first.
fn earlier_problem(id: &str, advisory: &Value, named_by: &[&str]) -> Option<String> {
    let vulnerability = match ours(id, advisory) {
        Ok(vulnerability) => vulnerability,
        Err(problem) => return Some(problem),
    };
    let Patched::Set(text) = patched(vulnerability) else {
        return Some(format!(
            "{id} is named by an earlier version but still has no patched version"
        ));
    };
    let Ok(patched_in) = Version::parse(text) else {
        return Some(format!(
            "{id} has the patched version {text:?}, which is not a SemVer version"
        ));
    };
    // A file whose version does not parse is refused before the rules run.
    let first = named_by
        .iter()
        .filter_map(|version| Version::parse(version).ok())
        .min_by(Version::cmp_precedence)?;
    patched_in.cmp_precedence(&first).is_gt().then(|| {
        format!("{id} has the patched version {text}, later than v{first}, which names it")
    })
}

/// The problem of an advisory that `newest` says it does not fix. It must have
/// no patched version, and its range must not stop before `newest`: otherwise
/// it tells the users of that version that they are safe. A range that only
/// starts later is right to say so.
fn unfixed_problem(id: &str, advisory: &Value, newest: &Version) -> Option<String> {
    let vulnerability = match ours(id, advisory) {
        Ok(vulnerability) => vulnerability,
        Err(problem) => return Some(problem),
    };
    if patched(vulnerability) != Patched::Empty {
        return Some(format!(
            "{id} is listed as unfixed by v{newest} but has a patched version"
        ));
    }
    let (text, range) = match vulnerable_range(id, vulnerability) {
        Ok(found) => found,
        Err(problem) => return Some(problem),
    };
    range.ends_before(newest).then(|| {
        format!(
            "{id} has the vulnerable range {text:?}, which stops before v{newest} \
             although v{newest} lists it as not fixing it: extend the affected range on \
             GitHub to include {newest}, or, if the fix is in fact in this release, name \
             the id in the `advisories` of the entry that fixes it instead of \
             `unfixed_advisories`"
        )
    })
}

/// The vulnerable range of the advisory `id`, as written and as parsed, or the
/// problem when it is missing or cannot be read.
fn vulnerable_range<'a>(
    id: &str,
    vulnerability: &'a Value,
) -> Result<(&'a str, VersionRange), String> {
    let text = vulnerability
        .get("vulnerable_version_range")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{id} has no vulnerable version range"))?;
    VersionRange::parse(text)
        .map(|range| (text, range))
        .map_err(|error| format!("{id} has a vulnerable range that cannot be read: {error}"))
}

/// The problems of an advisory that `version` says it fixes.
#[must_use]
pub fn fixed_now_problems(id: &str, advisory: &Value, version: &Version) -> Vec<String> {
    let vulnerability = match ours(id, advisory) {
        Ok(vulnerability) => vulnerability,
        Err(problem) => return vec![problem],
    };

    let mut problems = Vec::new();
    match patched(vulnerability) {
        Patched::Empty => {}
        Patched::Set(text) if text == version.to_string() => {}
        Patched::Set(text) => problems.push(format!(
            "{id} already has the patched version {text:?}, not {version}"
        )),
        Patched::Malformed => {
            problems.push(format!("{id} has a `patched_versions` that is not text"));
        }
    }

    match vulnerable_range(id, vulnerability) {
        Ok((text, range)) => {
            if !range.has_upper_bound() {
                problems.push(format!(
                    "{id} has the open-ended vulnerable range {text:?}, \
                     which includes every later version"
                ));
            } else if range.contains(version) {
                problems.push(format!(
                    "{id} has the vulnerable range {text:?}, which contains {version}"
                ));
            }
        }
        Err(problem) => problems.push(problem),
    }
    problems
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ONE: &str = "GHSA-2222-2222-2222";
    const TWO: &str = "GHSA-3333-3333-3333";
    const RANGE: &str = ">= 0.1.1, <= 0.13.4";
    /// A range that still includes the version being released.
    const OPEN: &str = ">= 0.1.1";

    fn vulnerability(package: &str, range: &Value, patched: &Value) -> Value {
        json!({
            "package": { "ecosystem": "rust", "name": package },
            "vulnerable_version_range": range,
            "patched_versions": patched,
            "vulnerable_functions": [],
        })
    }

    fn advisory_with(id: &str, vulnerabilities: &[Value]) -> Value {
        json!({
            "ghsa_id": id,
            "state": "published",
            "summary": "A flaw.",
            "cwe_ids": ["CWE-400"],
            "credits": [],
            "vulnerabilities": vulnerabilities,
        })
    }

    /// An advisory for freminal with this range and patched version.
    fn advisory(id: &str, range: &str, patched: &Value) -> Value {
        advisory_with(id, &[vulnerability(PACKAGE, &json!(range), patched)])
    }

    /// A version file that fixes `fixed` and lists `unfixed`.
    fn file(version: &str, fixed: &[&str], unfixed: &[&str]) -> ReleasedVersion {
        let unfixed: Vec<String> = unfixed
            .iter()
            .map(|id| format!("{{ id = \"{id}\", reason = \"Open.\" }}"))
            .collect();
        let fixed: Vec<String> = fixed.iter().map(|id| format!("\"{id}\"")).collect();
        ReleasedVersion::parse(&format!(
            "version = \"{version}\"\ndate = \"2026-01-01\"\nhighlights = \"H.\"\n\
             unfixed_advisories = [{}]\n\
             [[entry]]\nkind = \"security\"\narea = \"terminal\"\nsummary = \"S.\"\n\
             advisories = [{}]\n",
            unfixed.join(", "),
            fixed.join(", ")
        ))
        .unwrap()
    }

    fn check(files: &[ReleasedVersion], published: &[Value]) -> Vec<String> {
        problems(files, published, &Version::new(0, 14, 0)).into_all()
    }

    fn assert_none(problems: &[String]) {
        assert_eq!(problems, Vec::<String>::new());
    }

    /// Exactly one problem, naming `id` and containing `expected`.
    fn assert_one(problems: &[String], id: &str, expected: &str) {
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains(id), "{problems:?}");
        assert!(problems[0].contains(expected), "{problems:?}");
    }

    /// The problems when the release fixes one advisory with this content.
    fn fixing(published: Value) -> Vec<String> {
        check(&[file("0.14.0", &[ONE], &[])], &[published])
    }

    #[test]
    fn a_published_advisory_must_be_named_or_listed_as_unfixed() {
        let open = [advisory(ONE, RANGE, &Value::Null)];
        assert_one(
            &check(&[file("0.14.0", &[], &[])], &open),
            ONE,
            "no version file names it",
        );
        for advice in [
            "changelog/v0.14.0.toml",
            "name it in the `advisories` of the entry that fixes it",
            "list it in `unfixed_advisories`",
            "if an earlier release fixed it, name it in that version's file in `changelog/`",
            "`changelog.d/` fragment does not count",
        ] {
            assert_one(&check(&[file("0.14.0", &[], &[])], &open), ONE, advice);
        }
        assert_none(&check(&[file("0.14.0", &[ONE], &[])], &open));
        assert_none(&check(
            &[file("0.14.0", &[], &[ONE])],
            &[advisory(ONE, OPEN, &Value::Null)],
        ));
        let fixed = [advisory(ONE, RANGE, &json!("0.13.4"))];
        let files = [file("0.14.0", &[], &[]), file("0.13.4", &[ONE], &[])];
        assert_none(&check(&files, &fixed));
    }

    #[test]
    fn an_unfixed_list_of_an_earlier_version_does_not_cover_an_advisory() {
        let files = [file("0.13.4", &[], &[ONE]), file("0.14.0", &[], &[])];
        assert_one(
            &check(&files, &[advisory(ONE, RANGE, &Value::Null)]),
            ONE,
            "no version file names it",
        );
    }

    #[test]
    fn a_fixed_advisory_may_have_no_patched_version_or_this_one() {
        for patched in [Value::Null, json!(""), json!("  "), json!("0.14.0")] {
            assert_none(&fixing(advisory(ONE, RANGE, &patched)));
        }
        let mut missing = advisory(ONE, RANGE, &Value::Null);
        missing["vulnerabilities"][0]
            .as_object_mut()
            .unwrap()
            .remove("patched_versions");
        assert_none(&fixing(missing));
        assert_none(&fixing(advisory(ONE, "< 0.13.0-beta.2", &Value::Null)));
    }

    #[test]
    fn a_fixed_advisory_must_be_published() {
        assert_one(
            &check(&[file("0.14.0", &[ONE], &[])], &[]),
            ONE,
            "not a published advisory",
        );
    }

    #[test]
    fn a_fixed_advisory_needs_exactly_one_freminal_vulnerability() {
        let ours = vulnerability(PACKAGE, &json!(RANGE), &Value::Null);
        let other = vulnerability("zbus", &json!(">= 1.0.0"), &json!("9.0.0"));
        assert_none(&fixing(advisory_with(ONE, &[other.clone(), ours.clone()])));
        for vulnerabilities in [vec![], vec![other], vec![ours.clone(), ours]] {
            assert_one(
                &fixing(advisory_with(ONE, &vulnerabilities)),
                ONE,
                "exactly one vulnerability",
            );
        }
    }

    #[test]
    fn a_fixed_advisory_may_not_carry_another_patched_version() {
        for patched in ["0.13.5", "v0.14.0", ">= 0.14.0", "0.14.0 "] {
            assert_one(
                &fixing(advisory(ONE, RANGE, &json!(patched))),
                ONE,
                "already has the patched version",
            );
        }
        assert_one(
            &fixing(advisory(ONE, RANGE, &json!(14))),
            ONE,
            "is not text",
        );
    }

    #[test]
    fn a_fixed_advisory_needs_a_closed_range_that_excludes_the_version() {
        for (range, expected) in [
            (json!(">= 0.1.1"), "open-ended"),
            (json!("<= 0.14.0"), "contains 0.14.0"),
            (json!("< 0.15.0"), "contains 0.14.0"),
            (json!("all versions"), "cannot be read"),
            (json!(""), "cannot be read"),
            (Value::Null, "no vulnerable version range"),
        ] {
            let found = fixing(advisory_with(
                ONE,
                &[vulnerability(PACKAGE, &range, &Value::Null)],
            ));
            assert_one(&found, ONE, expected);
        }
    }

    #[test]
    fn an_earlier_versions_advisory_needs_a_patched_version() {
        let files = [file("0.14.0", &[], &[]), file("0.13.4", &[ONE], &[])];
        // Its range is not looked at: only this release's advisories are.
        assert_none(&check(
            &files,
            &[advisory(ONE, ">= 0.1.1", &json!("0.13.4"))],
        ));
        for patched in [Value::Null, json!(" "), json!(7)] {
            assert_one(
                &check(&files, &[advisory(ONE, RANGE, &patched)]),
                ONE,
                "still has no patched version",
            );
        }
        assert_one(&check(&files, &[]), ONE, "not a published advisory");
    }

    #[test]
    fn an_earlier_patched_version_is_semver_and_no_later_than_the_file() {
        let files = [file("0.14.0", &[], &[]), file("0.13.0", &[ONE], &[])];
        let patched_as = |patched: &str| check(&files, &[advisory(ONE, RANGE, &json!(patched))]);
        for right in ["0.13.0", "0.13.0-beta.2", "0.12.9", "0.13.0+build"] {
            assert_none(&patched_as(right));
        }
        for unreadable in ["soon", "v0.13.0", ">= 0.13.0", "0.13"] {
            assert_one(&patched_as(unreadable), ONE, "not a SemVer version");
        }
        for later in ["0.13.1", "0.14.0", "0.13.1-beta.1"] {
            assert_one(&patched_as(later), ONE, "later than v0.13.0");
        }
        // Named by two earlier files, the first release is the limit.
        let twice = [
            file("0.14.0", &[], &[]),
            file("0.13.4", &[ONE], &[]),
            file("0.13.0", &[ONE], &[]),
        ];
        assert_one(
            &check(&twice, &[advisory(ONE, RANGE, &json!("0.13.4"))]),
            ONE,
            "later than v0.13.0",
        );
    }

    #[test]
    fn earlier_and_unfixed_advisories_are_judged_by_the_freminal_vulnerability() {
        let earlier = [file("0.14.0", &[], &[]), file("0.13.4", &[ONE], &[])];
        let unfixed = [file("0.14.0", &[], &[ONE])];
        let ours = |patched: Value| vulnerability(PACKAGE, &json!(RANGE), &patched);
        let other = |patched: Value| vulnerability("zbus", &json!(">= 1.0.0"), &patched);

        for (files, ours_value, other_value) in [
            (&earlier[..], json!("0.13.4"), Value::Null),
            (&earlier[..], json!("0.13.4"), json!("soon")),
            (&unfixed[..], Value::Null, json!("9.0.0")),
        ] {
            let mut ours = ours(ours_value);
            ours["vulnerable_version_range"] = json!(OPEN);
            let published = [advisory_with(ONE, &[other(other_value), ours])];
            assert_none(&check(files, &published));
        }
        for files in [&earlier[..], &unfixed[..]] {
            for vulnerabilities in [
                vec![],
                vec![other(json!("0.13.4"))],
                vec![ours(Value::Null), ours(Value::Null)],
            ] {
                assert_one(
                    &check(files, &[advisory_with(ONE, &vulnerabilities)]),
                    ONE,
                    "exactly one vulnerability",
                );
            }
        }
    }

    #[test]
    fn an_id_named_again_by_the_release_blocks_it() {
        let files = [file("0.14.0", &[ONE], &[]), file("0.13.4", &[ONE], &[])];
        for published in [
            vec![advisory(ONE, RANGE, &Value::Null)],
            vec![advisory(ONE, RANGE, &json!("0.13.4"))],
            vec![],
        ] {
            let found = problems(&files, &published, &Version::new(0, 14, 0));
            assert_one(&found.blocking, ONE, "changelog/v0.14.0.toml");
            assert_one(&found.blocking, ONE, "changelog/v0.13.4.toml");
            assert_none(&found.other);
        }
    }

    #[test]
    fn an_unfixed_advisory_must_be_published_and_unpatched() {
        let files = [file("0.14.0", &[], &[ONE])];
        assert_none(&check(&files, &[advisory(ONE, ">= 0.1.1", &Value::Null)]));
        for patched in [json!("0.13.4"), json!(7)] {
            assert_one(
                &check(&files, &[advisory(ONE, RANGE, &patched)]),
                ONE,
                "has a patched version",
            );
        }
        assert_one(&check(&files, &[]), ONE, "not a published advisory");
    }

    #[test]
    fn only_problems_with_an_id_this_release_names_are_blocking() {
        let files = [
            file("0.14.0", &[ONE], &["GHSA-4444-4444-4444"]),
            file("0.13.4", &[TWO], &[]),
        ];
        let found = problems(
            &files,
            &[
                advisory(ONE, ">= 0.1.1", &Value::Null),
                advisory(TWO, RANGE, &Value::Null),
                advisory("GHSA-5555-5555-5555", RANGE, &Value::Null),
            ],
            &Version::new(0, 14, 0),
        );
        assert_one(&found.blocking, ONE, "open-ended");
        assert_eq!(found.other.len(), 3, "{:?}", found.other);
        assert!(found.other.iter().all(|problem| !problem.contains(ONE)));

        let absent = problems(&files[..1], &[], &Version::new(0, 14, 0));
        assert_one(&absent.blocking, ONE, "not a published advisory");
        assert_one(&absent.other, "GHSA-4444-4444-4444", "listed as unfixed");

        let both = [file("0.14.0", &[ONE], &[ONE])];
        let patched = [advisory(ONE, RANGE, &json!("0.14.0"))];
        let found = problems(&both, &patched, &Version::new(0, 14, 0));
        assert_one(&found.blocking, ONE, "listed as unfixed");
        assert_none(&found.other);
    }

    #[test]
    fn an_unfixed_advisorys_range_must_not_stop_before_the_released_version() {
        let files = [file("0.14.0", &[], &[ONE])];
        let unfixed = |range: Value| {
            let found = vulnerability(PACKAGE, &range, &Value::Null);
            problems(
                &files,
                &[advisory_with(ONE, &[found])],
                &Version::new(0, 14, 0),
            )
        };
        for range in [
            ">= 0.1.1",
            "<= 0.14.0",
            "< 0.15.0",
            "= 0.14.0",
            ">= 0.14.0, < 1.0.0",
            // These only start later: this release's users are safe.
            ">= 0.15.0",
            "> 0.14.0",
            "= 0.15.0",
            ">= 0.15.0-beta.1, < 0.16.0",
        ] {
            assert_none(&unfixed(json!(range)).into_all());
        }
        for range in ["<= 0.13.4", "< 0.14.0", "= 0.13.0", ">= 0.15.0, < 0.14.0"] {
            let found = unfixed(json!(range));
            assert_none(&found.blocking);
            for part in [
                format!("{range:?}"),
                "stops before v0.14.0".to_owned(),
                "lists it as not fixing it".to_owned(),
                "extend the affected range on GitHub to include 0.14.0".to_owned(),
                "in the `advisories` of the entry that fixes it instead of \
                 `unfixed_advisories`"
                    .to_owned(),
            ] {
                assert_one(&found.other, ONE, &part);
            }
        }
        assert_one(
            &unfixed(Value::Null).other,
            ONE,
            "no vulnerable version range",
        );
        for unreadable in ["", "all versions"] {
            assert_one(&unfixed(json!(unreadable)).other, ONE, "cannot be read");
        }
        // A patched version is reported alone.
        assert_one(
            &check(&files, &[advisory(ONE, RANGE, &json!("0.13.4"))]),
            ONE,
            "has a patched version",
        );
    }

    #[test]
    fn every_problem_is_reported_at_once() {
        let files = [file("0.14.0", &[ONE], &[]), file("0.13.4", &[TWO], &[])];
        let found = check(
            &files,
            &[
                advisory(ONE, ">= 0.1.1", &json!("0.1.0")),
                advisory("GHSA-4444-4444-4444", RANGE, &Value::Null),
                json!({ "state": "published" }),
            ],
        );
        for expected in [
            "no `ghsa_id`",
            "GHSA-4444-4444-4444 is published",
            "GHSA-2222-2222-2222 already has the patched version",
            "GHSA-2222-2222-2222 has the open-ended",
            "GHSA-3333-3333-3333 is named by an earlier version",
        ] {
            assert!(
                found.iter().any(|problem| problem.contains(expected)),
                "{expected}: {found:?}"
            );
        }
        assert_eq!(found.len(), 5, "{found:?}");
    }
}
