// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask advisories apply`: writing a released version to the
//! `patched_versions` of the advisories it fixes.
//!
//! Nothing else of an advisory is ever changed. Because the API replaces the
//! whole `vulnerabilities` array, the array is sent back as it was read with
//! that one field set, and the advisory is read again to prove that nothing
//! else moved.
//!
//! An edit someone else makes between the read and the write is not detected as
//! one: an edit to `vulnerabilities` is overwritten, and an edit to another
//! field is reported as a change made by the write. The API has no conditional
//! write to prevent it with.

use std::{collections::BTreeSet, fmt, path::Path};

use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};
use semver::Version;
use serde_json::{Map, Value};

use super::{
    api::{AdvisoryApi, Release},
    read_tree, rules, Tree,
};

/// The one field that changes with every write.
const TIMESTAMP: &str = "updated_at";

/// The only fields of an advisory that are printed, all of them public once it
/// is published. The log is public, so any other field is only named.
const PRINTED_FIELDS: [&str; 21] = [
    "ghsa_id",
    "cve_id",
    "url",
    "html_url",
    "summary",
    "description",
    "severity",
    "identifiers",
    "state",
    "created_at",
    "updated_at",
    "published_at",
    "closed_at",
    "withdrawn_at",
    "vulnerabilities",
    "cvss",
    "cvss_severities",
    "cwes",
    "cwe_ids",
    "credits",
    "credits_detailed",
];

/// Which advisories a run wrote, and which already had the version.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Summary {
    version: String,
    written: Vec<String>,
    skipped: Vec<String>,
}

impl Summary {
    /// Log what was done.
    pub fn log(&self) {
        tracing::info!("advisories: {self}");
    }

    /// What was written and what already had the version.
    fn lists(&self) -> String {
        format!(
            "patched version {}: written to: {}; already set on: {}",
            self.version,
            listed(&self.written),
            listed(&self.skipped)
        )
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.written.is_empty() && self.skipped.is_empty() {
            return write!(
                f,
                "v{} names no advisory; nothing was written",
                self.version
            );
        }
        f.write_str(&self.lists())
    }
}

fn listed(ids: &[String]) -> String {
    if ids.is_empty() {
        "none".to_owned()
    } else {
        ids.join(", ")
    }
}

/// Set the patched version `requested` on the advisories that version names.
///
/// # Errors
///
/// Returns why nothing was written, why the run stopped partway, or, after
/// every write, the problems that did not hold them back.
pub fn apply(root: &Path, api: &dyn AdvisoryApi, requested: &str) -> Result<Summary> {
    let (tree, version) = released_tree(root, requested)?;

    let published = api.published()?;
    let problems = rules::problems(&tree.files, &published, &version);
    if !problems.blocking.is_empty() {
        let all = problems.into_all();
        bail!(
            "advisories: nothing was written; {} problem(s):\n{}",
            all.len(),
            all.join("\n")
        );
    }

    require_release(api, &version)?;

    let text = version.to_string();
    let ids: Vec<String> = tree
        .files
        .iter()
        .filter(|file| file.version == text)
        .flat_map(|file| &file.entry)
        .flat_map(|entry| entry.advisories.iter().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let mut summary = Summary {
        version: text,
        ..Summary::default()
    };
    for (index, id) in ids.iter().enumerate() {
        match apply_one(api, id, &version) {
            Ok(Done::Written) => summary.written.push(id.clone()),
            Ok(Done::Skipped) => {
                tracing::info!("advisories: {id} already has the patched version {version}");
                summary.skipped.push(id.clone());
            }
            Err(failure) => return Err(failure.report(id, &summary, &ids[index + 1..])),
        }
    }

    if !problems.other.is_empty() {
        bail!(
            "advisories: {summary}. {} other problem(s) remain:\n{}",
            problems.other.len(),
            problems.other.join("\n")
        );
    }
    Ok(summary)
}

/// The tree at `root`, when `requested` is the release it is at. Makes no
/// request.
fn released_tree(root: &Path, requested: &str) -> Result<(Tree, Version)> {
    let version = Version::parse(requested.strip_prefix('v').unwrap_or(requested))
        .wrap_err_with(|| format!("version {requested:?} is not valid SemVer"))?;
    let tree = read_tree(root)?;
    if version != tree.newest {
        bail!(
            "version {version} is not the newest version file, v{}",
            tree.newest
        );
    }
    if tree.workspace != version {
        bail!(
            "the workspace is at {}, which is not release {version}; \
             apply runs on the tree of the release itself",
            tree.workspace
        );
    }
    Ok((tree, version))
}

/// Fail unless the release of `version` is out: a version that is not cannot be
/// named as the patched one.
fn require_release(api: &dyn AdvisoryApi, version: &Version) -> Result<()> {
    let tag = format!("v{version}");
    let why = match api.release_is_published(&tag) {
        Ok(Release::Published) => return Ok(()),
        Ok(Release::Draft) => format!("the release {tag} is still a draft"),
        Ok(Release::OtherTag(other)) => {
            format!("asking for the release {tag} returned the one of {other}")
        }
        Err(error) => format!("the release {tag} is not known to be published: {error:#}"),
    };
    bail!("advisories: nothing was written: {why}")
}

/// What happened to one advisory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Done {
    Written,
    Skipped,
}

/// Why the run stops at one advisory.
enum Failure {
    /// The fresh copy is not one that may be written.
    Refused(Vec<String>),
    /// It could not be read; nothing was sent for it.
    Unread(color_eyre::Report),
    /// A write was accepted, and reading back shows the advisory unchanged.
    NotVisible,
    /// A write was sent and its result is not known.
    Unverified {
        error: color_eyre::Report,
        before: Value,
    },
    /// The write changed more than the patched version.
    Damaged {
        fields: Vec<String>,
        before: Value,
        rerun: Rerun,
    },
}

/// What a re-run does with an advisory, going by the patched version that was
/// read back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rerun {
    /// It has the new version.
    Skips,
    /// It does not.
    WritesAgain,
}

impl Rerun {
    fn after(advisory: &Value, version: &str) -> Self {
        let patched = rules::our_vulnerability(advisory)
            .ok()
            .and_then(|index| advisory.get("vulnerabilities")?.get(index))
            .and_then(|vulnerability| vulnerability.get("patched_versions"))
            .and_then(Value::as_str);
        if patched == Some(version) {
            Self::Skips
        } else {
            Self::WritesAgain
        }
    }
}

impl Failure {
    /// The message for a run that stopped at `id`.
    fn report(self, id: &str, summary: &Summary, not_reached: &[String]) -> color_eyre::Report {
        let progress = format!("{}; not reached: {}", summary.lists(), listed(not_reached));
        match self {
            Self::Refused(problems) => eyre!(
                "advisories: stopped at {id}, which was not written:\n{}\n{progress}",
                problems.join("\n")
            ),
            Self::Unread(error) => eyre!(
                "advisories: stopped at {id}: {error:#}\n{progress}\n\
                 A re-run continues from {id}."
            ),
            Self::NotVisible => eyre!(
                "advisories: stopped at {id}: the write was accepted but does not show when \
                 the advisory is read back\n{progress}\n\
                 Nothing is known to be damaged. A re-run reads {id} again and writes if the \
                 patched version is still missing."
            ),
            Self::Unverified { error, before } => eyre!(
                "advisories: stopped at {id}, after sending a write to it: {error:#}\n\
                 {progress}\n\
                 A re-run continues from {id}. If GitHub did apply this write, the re-run \
                 skips {id} without comparing it, so compare it by hand with what it was \
                 before:\n{}",
                public_copy(&before)
            ),
            Self::Damaged {
                fields,
                before,
                rerun,
            } => {
                let advice = match rerun {
                    Rerun::Skips => format!(
                        "A re-run will skip {id} and will not find this, so restore the \
                         field(s) by hand."
                    ),
                    Rerun::WritesAgain => format!(
                        "The patched version does not show, so a re-run writes {id} again \
                         and does not compare it with this copy: restore the field(s) by \
                         hand first."
                    ),
                };
                eyre!(
                    "advisories: after writing {id} these differ from what was expected: \
                     {}\n{progress}\n{advice} The advisory before the write:\n{}",
                    fields.join(", "),
                    public_copy(&before)
                )
            }
        }
    }
}

/// Set the patched version on `id`, judged from a copy read now.
fn apply_one(api: &dyn AdvisoryApi, id: &str, version: &Version) -> Result<Done, Failure> {
    let before = api.advisory(id).map_err(Failure::Unread)?;
    let mut problems = rules::fixed_now_problems(id, &before, version);
    if before.get("state").and_then(Value::as_str) != Some("published") {
        problems.push(format!("{id} is not published"));
    }
    if !problems.is_empty() {
        return Err(Failure::Refused(problems));
    }

    let text = version.to_string();
    let Some((after_write, vulnerabilities)) = with_patched_version(&before, &text) else {
        return Ok(Done::Skipped);
    };
    let read_back = api
        .set_vulnerabilities(id, &vulnerabilities)
        .and_then(|()| api.advisory(id));
    let after = match read_back {
        Ok(after) => after,
        Err(error) => return Err(Failure::Unverified { error, before }),
    };
    if differences(&before, &after).is_empty() {
        return Err(Failure::NotVisible);
    }
    let fields = differences(&after_write, &after);
    if fields.is_empty() {
        Ok(Done::Written)
    } else {
        Err(Failure::Damaged {
            fields,
            before,
            rerun: Rerun::after(&after, &text),
        })
    }
}

/// `advisory` as it may be printed in a public log.
fn public_copy(advisory: &Value) -> String {
    let mut shown = Map::new();
    let mut left_out = Vec::new();
    for (name, value) in advisory.as_object().into_iter().flatten() {
        if PRINTED_FIELDS.contains(&name.as_str()) {
            shown.insert(name.clone(), value.clone());
        } else {
            left_out.push(name.as_str());
        }
    }
    let shown = Value::Object(shown);
    if left_out.is_empty() {
        format!("{shown:#}")
    } else {
        format!(
            "{shown:#}\nLeft out because the log is public: {}",
            left_out.join(", ")
        )
    }
}

/// `before` with `version` as the patched version of its freminal
/// vulnerability, and the array to send for that. `None` when it already has
/// it. `before` must have passed the rules for a fixed advisory.
fn with_patched_version(before: &Value, version: &str) -> Option<(Value, Vec<Value>)> {
    let index = rules::our_vulnerability(before).ok()?;
    let mut expected = before.clone();
    let vulnerabilities = expected.get_mut("vulnerabilities")?.as_array_mut()?;
    let ours = vulnerabilities.get_mut(index)?.as_object_mut()?;
    if ours.get("patched_versions").and_then(Value::as_str) == Some(version) {
        return None;
    }
    ours.insert("patched_versions".to_owned(), Value::from(version));
    let sent = vulnerabilities.clone();
    Some((expected, sent))
}

/// The top-level fields, other than the timestamp, that differ between the two
/// copies, those only one of them has included.
fn differences(expected: &Value, actual: &Value) -> Vec<String> {
    let empty = Map::new();
    let expected = expected.as_object().unwrap_or(&empty);
    let actual = actual.as_object().unwrap_or(&empty);
    expected
        .keys()
        .chain(actual.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|key| *key != TIMESTAMP && expected.get(*key) != actual.get(*key))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::BTreeMap, fs};

    use serde_json::json;

    use super::*;

    const ONE: &str = "GHSA-2222-2222-2222";
    const TWO: &str = "GHSA-3333-3333-3333";
    const THREE: &str = "GHSA-4444-4444-4444";
    const OTHER: &str = "GHSA-5555-5555-5555";
    const RANGE: &str = ">= 0.1.1, <= 0.13.4";

    fn advisory_with(id: &str, range: &str, patched: &Value) -> Value {
        json!({
            "ghsa_id": id,
            "state": "published",
            "summary": "A flaw.",
            "cwe_ids": ["CWE-400", "CWE-407"],
            "credits": [{ "login": "someone", "type": "reporter" }],
            "updated_at": "2026-01-01T00:00:00Z",
            "vulnerabilities": [{
                "package": { "ecosystem": "rust", "name": "freminal" },
                "vulnerable_version_range": range,
                "patched_versions": patched,
                "vulnerable_functions": ["f"],
            }],
        })
    }

    fn advisory(id: &str) -> Value {
        advisory_with(id, RANGE, &Value::Null)
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    enum Call {
        List,
        Release(String),
        Read(String),
        Write(String, Value),
    }

    /// What asking for a release returns.
    type Answer = fn() -> Result<Release>;

    /// A way to make a run fail.
    type Breakage = fn(&mut Fake);

    /// A change a write makes beyond what was sent.
    type SideEffect = fn(&mut Value);

    /// An in-memory GitHub that records every call.
    #[derive(Default)]
    struct Fake {
        /// What the list returns.
        list: Vec<Value>,
        /// What reading one advisory returns, and what a write changes.
        stored: RefCell<BTreeMap<String, Value>>,
        calls: RefCell<Vec<Call>>,
        /// What asking for the release returns; published when `None`.
        release: Option<Answer>,
        /// Reading this id fails.
        refuse_read: Option<&'static str>,
        /// The write to this id is refused.
        refuse_write: Option<&'static str>,
        /// Reading this id fails once it has been written.
        lose_read_back: Option<&'static str>,
        /// What else a write does to the advisory.
        side_effect: Option<SideEffect>,
    }

    impl Fake {
        fn new(advisories: &[Value]) -> Self {
            let stored = advisories
                .iter()
                .map(|advisory| {
                    (
                        advisory["ghsa_id"].as_str().unwrap().to_owned(),
                        advisory.clone(),
                    )
                })
                .collect();
            Self {
                list: advisories.to_vec(),
                stored: RefCell::new(stored),
                ..Self::default()
            }
        }

        fn writes(&self) -> Vec<String> {
            self.calls
                .borrow()
                .iter()
                .filter_map(|call| match call {
                    Call::Write(id, _) => Some(id.clone()),
                    Call::List | Call::Release(_) | Call::Read(_) => None,
                })
                .collect()
        }
    }

    impl AdvisoryApi for Fake {
        fn published(&self) -> Result<Vec<Value>> {
            self.calls.borrow_mut().push(Call::List);
            Ok(self.list.clone())
        }

        fn release_is_published(&self, tag: &str) -> Result<Release> {
            self.calls.borrow_mut().push(Call::Release(tag.to_owned()));
            self.release
                .map_or_else(|| Ok(Release::Published), |answer| answer())
        }

        fn advisory(&self, id: &str) -> Result<Value> {
            self.calls.borrow_mut().push(Call::Read(id.to_owned()));
            if self.refuse_read == Some(id) {
                bail!("failed to read advisory {id}: HTTP 500");
            }
            if self.lose_read_back == Some(id) && self.writes().iter().any(|written| written == id)
            {
                bail!("failed to read advisory {id}: HTTP 502");
            }
            Ok(self.stored.borrow()[id].clone())
        }

        fn set_vulnerabilities(&self, id: &str, vulnerabilities: &[Value]) -> Result<()> {
            self.calls
                .borrow_mut()
                .push(Call::Write(id.to_owned(), json!(vulnerabilities)));
            if self.refuse_write == Some(id) {
                bail!("failed to update advisory {id}: HTTP 422");
            }
            let mut stored = self.stored.borrow_mut();
            let advisory = stored.get_mut(id).unwrap();
            advisory["vulnerabilities"] = json!(vulnerabilities);
            advisory["updated_at"] = json!("2026-02-02T00:00:00Z");
            if let Some(side_effect) = self.side_effect {
                side_effect(advisory);
            }
            Ok(())
        }
    }

    /// A repository at `workspace` whose release 0.14.0 fixes `ids`, after a
    /// release 0.13.4 that fixed nothing.
    fn repository_at(workspace: &str, ids: &[&str]) -> tempfile::TempDir {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        fs::write(
            dir.path().join("Cargo.toml"),
            format!("[workspace.package]\nversion = \"{workspace}\"\n"),
        )
        .unwrap();
        fs::create_dir_all(dir.path().join("changelog")).unwrap();
        for (version, fixed) in [("0.13.4", &[][..]), ("0.14.0", ids)] {
            let fixed: Vec<String> = fixed.iter().map(|id| format!("\"{id}\"")).collect();
            fs::write(
                dir.path().join(format!("changelog/v{version}.toml")),
                format!(
                    "version = \"{version}\"\ndate = \"2026-01-01\"\nhighlights = \"H.\"\n\
                     [[entry]]\nkind = \"security\"\narea = \"cli\"\nsummary = \"S.\"\n\
                     advisories = [{}]\n",
                    fixed.join(", ")
                ),
            )
            .unwrap();
        }
        dir
    }

    fn repository(ids: &[&str]) -> tempfile::TempDir {
        repository_at("0.14.0", ids)
    }

    fn run(dir: &tempfile::TempDir, api: &Fake) -> Result<Summary> {
        apply(dir.path(), api, "0.14.0")
    }

    fn failure(dir: &tempfile::TempDir, api: &Fake) -> String {
        run(dir, api).unwrap_err().to_string()
    }

    fn assert_contains(text: &str, expected: &[&str]) {
        for part in expected {
            assert!(text.contains(part), "{part:?} not in: {text}");
        }
    }

    #[test]
    fn only_the_patched_version_of_the_freminal_vulnerability_is_changed() {
        let mut original = advisory(ONE);
        original["vulnerabilities"][0]["added_by_github"] = json!({ "kept": true });
        original["vulnerabilities"].as_array_mut().unwrap().insert(
            0,
            json!({
                "package": { "ecosystem": "rust", "name": "zbus" },
                "vulnerable_version_range": "< 5.0.0",
                "patched_versions": "5.0.0",
                "vulnerable_functions": [],
            }),
        );
        let mut sent = original["vulnerabilities"].clone();
        sent[1]["patched_versions"] = json!("0.14.0");
        let api = Fake::new(std::slice::from_ref(&original));

        let summary = apply(repository(&[ONE]).path(), &api, "v0.14.0").unwrap();

        assert_eq!(summary.written, [ONE]);
        assert_eq!(
            *api.calls.borrow(),
            [
                Call::List,
                Call::Release("v0.14.0".to_owned()),
                Call::Read(ONE.to_owned()),
                Call::Write(ONE.to_owned(), sent),
                Call::Read(ONE.to_owned()),
            ]
        );
    }

    #[test]
    fn an_advisory_that_already_has_the_version_is_not_written() {
        let api = Fake::new(&[advisory_with(ONE, RANGE, &json!("0.14.0"))]);
        let summary = run(&repository(&[ONE]), &api).unwrap();
        assert_eq!(summary.skipped, [ONE]);
        assert_eq!(api.writes(), Vec::<String>::new());
        assert_contains(&summary.to_string(), &["written to: none", ONE]);
    }

    #[test]
    fn a_problem_with_a_named_id_stops_every_write() {
        for (bad, expected) in [
            (
                advisory_with(TWO, RANGE, &json!("0.13.5")),
                "already has the patched",
            ),
            (advisory_with(TWO, ">= 0.1.1", &Value::Null), "open-ended"),
            (
                advisory_with(TWO, "<= 0.14.0", &Value::Null),
                "contains 0.14.0",
            ),
            (advisory(OTHER), "not a published advisory"),
        ] {
            let api = Fake::new(&[advisory(ONE), bad]);
            let error = failure(&repository(&[ONE, TWO]), &api);
            assert_contains(&error, &["nothing was written", TWO, expected]);
            assert_eq!(*api.calls.borrow(), [Call::List], "{expected}");
        }
    }

    #[test]
    fn a_fresh_copy_that_differs_from_the_list_is_judged_by_itself() {
        let mut withdrawn = advisory(TWO);
        withdrawn["state"] = json!("closed");
        for (fresh, expected) in [
            (advisory_with(TWO, ">= 0.1.1", &Value::Null), "open-ended"),
            (withdrawn, "is not published"),
        ] {
            let api = Fake::new(&[advisory(ONE), advisory(TWO), advisory(THREE)]);
            api.stored.borrow_mut().insert(TWO.to_owned(), fresh);
            let error = failure(&repository(&[ONE, TWO, THREE]), &api);
            assert_contains(&error, &[TWO, expected, ONE, "not reached: ", THREE]);
            assert_eq!(api.writes(), [ONE]);
        }
    }

    #[test]
    fn a_refused_write_stops_the_run_and_a_re_run_completes_it() {
        let dir = repository(&[THREE, ONE, TWO]);
        let mut api = Fake::new(&[advisory(ONE), advisory(TWO), advisory(THREE)]);
        api.refuse_write = Some(TWO);

        let error = failure(&dir, &api);
        assert_contains(
            &error,
            &[
                &format!("stopped at {TWO}"),
                "HTTP 422",
                &format!("written to: {ONE}; already set on: none; not reached: {THREE}"),
                "A re-run continues",
            ],
        );
        assert_eq!(api.writes(), [ONE, TWO]);

        api.refuse_write = None;
        api.calls.borrow_mut().clear();
        let summary = run(&dir, &api).unwrap();
        assert_eq!(summary.skipped, [ONE]);
        assert_eq!(summary.written, [TWO, THREE]);
        assert_eq!(api.writes(), [TWO, THREE]);
    }

    #[test]
    fn a_read_back_that_fails_says_a_re_run_will_not_compare() {
        let mut api = Fake::new(&[advisory(ONE), advisory(TWO)]);
        api.lose_read_back = Some(ONE);
        let error = failure(&repository(&[ONE, TWO]), &api);
        assert_contains(
            &error,
            &[
                "HTTP 502",
                "without comparing",
                "CWE-407",
                &format!("not reached: {TWO}"),
            ],
        );
        assert_eq!(api.writes(), [ONE]);
    }

    #[test]
    fn any_other_change_stops_the_run_and_shows_the_advisory_as_it_was() {
        let effects: [(SideEffect, &str); 5] = [
            (|advisory| advisory["credits"] = json!([]), "credits"),
            (
                |advisory| advisory["cwe_ids"] = json!(["CWE-400"]),
                "cwe_ids",
            ),
            (
                |advisory| {
                    advisory["vulnerabilities"][0]["vulnerable_version_range"] = json!("< 1.0.0");
                },
                "vulnerabilities",
            ),
            (|advisory| advisory["new_key"] = Value::Null, "new_key"),
            (
                |advisory| {
                    advisory.as_object_mut().unwrap().remove("summary");
                },
                "summary",
            ),
        ];
        for (effect, field) in effects {
            let mut api = Fake::new(&[advisory(ONE), advisory(TWO)]);
            api.side_effect = Some(effect);
            let error = failure(&repository(&[ONE, TWO]), &api);
            assert_contains(
                &error,
                &[
                    &format!("writing {ONE} these differ from what was expected: {field}\n"),
                    "A re-run will skip",
                    "by hand",
                    "\"login\": \"someone\"",
                    "\"CWE-407\"",
                    RANGE,
                    "\"patched_versions\": null",
                ],
            );
            assert!(!error.contains("Left out"), "{error}");
            assert_eq!(api.writes(), [ONE], "{field}");
        }
    }

    #[test]
    fn a_release_that_is_not_out_stops_the_run_before_any_advisory_is_read() {
        let answers: [(Answer, &str); 3] = [
            (|| Ok(Release::Draft), "still a draft"),
            (
                || Ok(Release::OtherTag("v0.13.4".to_owned())),
                "returned the one of v0.13.4",
            ),
            (|| bail!("HTTP 404"), "HTTP 404"),
        ];
        for (answer, expected) in answers {
            // With an id to write, one already set and none at all.
            for (ids, advisories) in [
                (&[ONE][..], vec![advisory(ONE)]),
                (
                    &[ONE][..],
                    vec![advisory_with(ONE, RANGE, &json!("0.14.0"))],
                ),
                (&[][..], vec![]),
            ] {
                let mut api = Fake::new(&advisories);
                api.release = Some(answer);
                let error = failure(&repository(ids), &api);
                assert_contains(&error, &["nothing was written", "v0.14.0", expected]);
                assert_eq!(
                    *api.calls.borrow(),
                    [Call::List, Call::Release("v0.14.0".to_owned())]
                );
            }
        }
    }

    #[test]
    fn a_read_that_fails_before_a_write_writes_nothing_for_that_id() {
        let mut api = Fake::new(&[advisory(ONE), advisory(TWO), advisory(THREE)]);
        api.refuse_read = Some(TWO);
        let error = failure(&repository(&[ONE, TWO, THREE]), &api);
        assert_contains(
            &error,
            &[
                &format!("stopped at {TWO}"),
                "HTTP 500",
                &format!("written to: {ONE}; already set on: none; not reached: {THREE}"),
                &format!("A re-run continues from {TWO}"),
            ],
        );
        assert_eq!(api.writes(), [ONE]);
    }

    #[test]
    fn a_failure_at_the_first_id_still_lists_what_was_done() {
        let lists = format!("written to: none; already set on: none; not reached: {TWO}");
        let refused: Breakage = |api| {
            api.stored
                .borrow_mut()
                .insert(ONE.to_owned(), advisory_with(ONE, ">= 0.1.1", &Value::Null));
        };
        let cases: [(Breakage, &str, usize); 5] = [
            (refused, "open-ended", 0),
            (|api| api.refuse_read = Some(ONE), "HTTP 500", 0),
            (
                |api| api.refuse_write = Some(ONE),
                "after sending a write",
                1,
            ),
            (
                |api| api.side_effect = Some(forget_the_version),
                "does not show",
                1,
            ),
            (
                |api| api.side_effect = Some(|a| a["credits"] = json!([])),
                "differ from what was expected",
                1,
            ),
        ];
        for (break_it, expected, writes) in cases {
            let mut api = Fake::new(&[advisory(ONE), advisory(TWO)]);
            break_it(&mut api);
            let error = failure(&repository(&[ONE, TWO]), &api);
            assert_contains(&error, &[ONE, expected, &lists]);
            assert!(!error.contains("nothing was written"), "{error}");
            assert!(!error.contains("names no advisory"), "{error}");
            assert_eq!(api.writes().len(), writes, "{expected}");
        }
    }

    /// A write that GitHub accepts and that a read does not show.
    fn forget_the_version(advisory: &mut Value) {
        advisory["vulnerabilities"][0]["patched_versions"] = Value::Null;
    }

    #[test]
    fn a_write_that_does_not_show_is_not_called_damage_and_a_re_run_writes_it() {
        let dir = repository(&[ONE]);
        let mut api = Fake::new(&[advisory(ONE)]);
        api.side_effect = Some(forget_the_version);
        let error = failure(&dir, &api);
        assert_contains(
            &error,
            &[
                "accepted but does not show",
                "Nothing is known to be damaged",
                "writes if the patched version is still missing",
            ],
        );
        for wrong in ["differ from what was expected", "will skip", "\"credits\""] {
            assert!(!error.contains(wrong), "{wrong}: {error}");
        }

        api.side_effect = None;
        assert_eq!(run(&dir, &api).unwrap().written, [ONE]);
    }

    #[test]
    fn a_write_that_does_not_show_and_loses_a_field_says_to_restore_it_first() {
        let mut api = Fake::new(&[advisory(ONE)]);
        api.side_effect = Some(|advisory| {
            forget_the_version(advisory);
            advisory["credits"] = json!([]);
        });
        let error = failure(&repository(&[ONE]), &api);
        assert_contains(
            &error,
            &[
                "credits",
                &format!("a re-run writes {ONE} again"),
                "restore the field(s) by hand first",
                "The advisory before the write:",
                "\"login\": \"someone\"",
            ],
        );
        assert!(!error.contains("will skip"), "{error}");
    }

    #[test]
    fn what_is_printed_of_an_advisory_is_only_its_public_fields() {
        let mut private = advisory(ONE);
        private["collaborating_users"] = json!([{ "login": "secret-user" }]);
        private["collaborating_teams"] = json!([{ "slug": "secret-team" }]);
        private["private_fork"] = json!({ "full_name": "secret-fork" });
        private["a_field_github_adds"] = json!("secret-unknown");
        let effects: [SideEffect; 2] = [
            |advisory| advisory["credits"] = json!([]),
            |advisory| advisory["private_fork"] = json!({ "full_name": "secret-other" }),
        ];
        let damaged = effects.map(|effect| {
            let mut api = Fake::new(std::slice::from_ref(&private));
            api.side_effect = Some(effect);
            failure(&repository(&[ONE]), &api)
        });
        let mut api = Fake::new(std::slice::from_ref(&private));
        api.lose_read_back = Some(ONE);
        let unverified = failure(&repository(&[ONE]), &api);

        assert_contains(&damaged[1], &["expected: private_fork\n"]);
        for error in damaged.iter().chain([&unverified]) {
            assert_contains(
                error,
                &[
                    "CWE-407",
                    "Left out because the log is public: \
                     collaborating_users, collaborating_teams, private_fork, \
                     a_field_github_adds",
                ],
            );
            assert!(!error.contains("secret-"), "{error}");
        }
    }

    #[test]
    fn a_problem_elsewhere_fails_the_run_after_the_writes() {
        let api = Fake::new(&[advisory(ONE), advisory(OTHER)]);
        let error = failure(&repository(&[ONE]), &api);
        assert_contains(
            &error,
            &[
                &format!("written to: {ONE}"),
                OTHER,
                "no version file names",
            ],
        );
        assert_eq!(api.writes(), [ONE]);
    }

    #[test]
    fn a_version_that_names_no_advisory_succeeds_unless_something_else_is_wrong() {
        let api = Fake::new(&[]);
        let summary = run(&repository(&[]), &api).unwrap();
        assert_contains(&summary.to_string(), &["names no advisory"]);

        let api = Fake::new(&[advisory(OTHER)]);
        let error = failure(&repository(&[]), &api);
        assert_contains(&error, &["names no advisory", OTHER]);
        assert_eq!(api.writes(), Vec::<String>::new());
    }

    #[test]
    fn a_version_the_tree_is_not_at_makes_no_request() {
        let api = Fake::new(&[advisory(ONE)]);
        let dir = repository(&[ONE]);
        for (requested, expected) in [
            ("0.13.4", "not the newest"),
            ("9.9.9", "not the newest"),
            ("0.14.0-beta.1", "not the newest"),
            ("next", "not valid SemVer"),
            ("vv0.14.0", "not valid SemVer"),
        ] {
            let error = apply(dir.path(), &api, requested).unwrap_err().to_string();
            assert_contains(&error, &[expected]);
        }
        for workspace in ["0.15.0-beta.1", "0.14.0-beta.1", "0.14.0+build", "0.13.4"] {
            let dir = repository_at(workspace, &[ONE]);
            assert_contains(&failure(&dir, &api), &["is not release 0.14.0"]);
        }
        assert_eq!(*api.calls.borrow(), []);
    }

    /// The whole run through [`GhApi`](super::super::api::GhApi), against a
    /// stub that keeps the advisories in files.
    #[cfg(unix)]
    #[test]
    fn a_run_through_gh_writes_once_and_a_second_run_writes_nothing() {
        use super::super::api::GhApi;

        const STUB: &str = r#"#!/usr/bin/env bash
set -e
dir="$(dirname "$0")"
echo "$*" >> "$dir/log"
case "$*" in
*--paginate*)
  printf '[['
  cat "$dir/GHSA-2222-2222-2222.json"
  printf ','
  cat "$dir/GHSA-3333-3333-3333.json"
  printf ']]'
  ;;
*releases/tags/*)
  printf '{"draft":false,"tag_name":"%s"}' "${2##*/}"
  ;;
*PATCH*)
  id="${4##*/}"
  cat > "$dir/$id.body"
  cp "$dir/$id.patched" "$dir/$id.json"
  ;;
*)
  id="${2##*/}"
  cat "$dir/$id.json"
  ;;
esac
"#;
        let stub = freminal_common::test_temp::tempdir().unwrap();
        let script = stub.path().join("gh");
        fs::write(&script, STUB).unwrap();
        for id in [ONE, TWO] {
            let patched = advisory_with(id, RANGE, &json!("0.14.0"));
            fs::write(
                stub.path().join(format!("{id}.json")),
                advisory(id).to_string(),
            )
            .unwrap();
            fs::write(
                stub.path().join(format!("{id}.patched")),
                patched.to_string(),
            )
            .unwrap();
        }
        let dir = repository(&[ONE, TWO]);
        let api = GhApi::stubbed(&script);
        let log = stub.path().join("log");

        let first = apply(dir.path(), &api, "0.14.0").unwrap();
        assert_eq!(first.written, [ONE, TWO]);
        let body: Value = serde_json::from_str(
            &fs::read_to_string(stub.path().join(format!("{TWO}.body"))).unwrap(),
        )
        .unwrap();
        assert_eq!(
            body,
            json!({
                "vulnerabilities": advisory_with(TWO, RANGE, &json!("0.14.0"))["vulnerabilities"]
            })
        );
        assert_eq!(
            fs::read_to_string(&log).unwrap().matches("PATCH").count(),
            2
        );

        fs::remove_file(&log).unwrap();
        let second = apply(dir.path(), &api, "0.14.0").unwrap();
        assert_eq!(second.skipped, [ONE, TWO]);
        let calls = fs::read_to_string(&log).unwrap();
        assert_eq!(calls.lines().count(), 4, "{calls}");
        assert_contains(&calls, &["releases/tags/v0.14.0"]);
        assert!(!calls.contains("PATCH"), "{calls}");
    }
}
