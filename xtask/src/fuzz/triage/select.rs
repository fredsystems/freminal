// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which findings get one of the limited replays.
//!
//! A run can find far more than it may replay, and its findings are not equal:
//! one the tracking issue has not been told about is worth a replay, one it
//! already carries is not, and one noisy target must not use every slot while
//! the others get none.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::{super::artifacts::FindingKind, list::Finding};

/// How the findings of a run are shared out.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Selection {
    /// The findings to replay, in the order to replay them, at most the cap.
    pub(super) replay: Vec<Finding>,
    /// Slow units: they cannot fail a replay, so they take no slot, and are
    /// only reported as not replayed.
    pub(super) slow: Vec<Finding>,
    /// Findings left over once the cap was reached.
    pub(super) over_cap: Vec<Finding>,
}

/// `findings` in passes over their targets: the first of each target (targets
/// in the order they first appear), then the second of each, and so on. The
/// order within a target is kept.
fn round_robin(findings: Vec<Finding>) -> Vec<Finding> {
    let mut lanes: Vec<VecDeque<Finding>> = Vec::new();
    let mut lane_of: BTreeMap<String, usize> = BTreeMap::new();
    for finding in findings {
        let next = lanes.len();
        let lane = *lane_of.entry(finding.target.clone()).or_insert(next);
        if lane == next {
            lanes.push(VecDeque::new());
        }
        if let Some(queue) = lanes.get_mut(lane) {
            queue.push_back(finding);
        }
    }
    let mut ordered = Vec::new();
    loop {
        let before = ordered.len();
        ordered.extend(lanes.iter_mut().filter_map(VecDeque::pop_front));
        if ordered.len() == before {
            return ordered;
        }
    }
}

/// Choose at most `max` findings to replay.
///
/// The findings whose label (`<target>/<name>`) is in `first` come before the
/// others; within each of those two groups the choice goes round-robin over
/// the targets.
pub(super) fn select_for_replay(
    findings: Vec<Finding>,
    first: &BTreeSet<String>,
    max: usize,
) -> Selection {
    let (slow, replayable): (Vec<Finding>, Vec<Finding>) = findings
        .into_iter()
        .partition(|finding| finding.kind == FindingKind::SlowUnit);
    let (priority, others): (Vec<Finding>, Vec<Finding>) = replayable
        .into_iter()
        .partition(|finding| first.contains(&finding.label()));
    let mut replay = round_robin(priority);
    replay.extend(round_robin(others));
    let over_cap = replay.split_off(max.min(replay.len()));
    Selection {
        replay,
        slow,
        over_cap,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(target: &str, name: &str) -> Finding {
        Finding {
            target: target.to_owned(),
            name: name.to_owned(),
            kind: super::super::super::artifacts::finding_kind(name).unwrap(),
        }
    }

    fn labels(findings: &[Finding]) -> Vec<String> {
        findings.iter().map(Finding::label).collect()
    }

    fn firsts(labels: &[&str]) -> BTreeSet<String> {
        labels.iter().map(|label| (*label).to_owned()).collect()
    }

    #[test]
    fn targets_take_turns_and_each_keeps_its_own_order() {
        let findings = vec![
            finding("a", "crash-1"),
            finding("a", "crash-2"),
            finding("a", "crash-3"),
            finding("b", "crash-1"),
            finding("c", "crash-1"),
            finding("c", "crash-2"),
        ];
        let picked = select_for_replay(findings, &BTreeSet::new(), 100);
        assert_eq!(
            labels(&picked.replay),
            [
                "a/crash-1",
                "b/crash-1",
                "c/crash-1",
                "a/crash-2",
                "c/crash-2",
                "a/crash-3"
            ]
        );
        assert!(picked.slow.is_empty() && picked.over_cap.is_empty());
    }

    #[test]
    fn a_noisy_target_cannot_take_every_slot() {
        let mut findings: Vec<Finding> = (0..60)
            .map(|n| finding("noisy", &format!("crash-{n:02}")))
            .collect();
        findings.push(finding("quiet", "crash-1"));
        findings.push(finding("other", "oom-1"));
        let picked = select_for_replay(findings, &BTreeSet::new(), 5);
        assert_eq!(
            labels(&picked.replay),
            [
                "noisy/crash-00",
                "quiet/crash-1",
                "other/oom-1",
                "noisy/crash-01",
                "noisy/crash-02"
            ]
        );
        assert_eq!(picked.over_cap.len(), 57);
    }

    #[test]
    fn the_findings_named_first_come_first_and_each_group_round_robins() {
        let findings = vec![
            finding("a", "crash-old1"),
            finding("a", "crash-new1"),
            finding("a", "crash-new2"),
            finding("b", "crash-old2"),
            finding("b", "crash-new3"),
        ];
        let first = firsts(&[
            "a/crash-new1",
            "a/crash-new2",
            "b/crash-new3",
            "c/crash-gone",
        ]);
        let picked = select_for_replay(findings, &first, 4);
        assert_eq!(
            labels(&picked.replay),
            [
                "a/crash-new1",
                "b/crash-new3",
                "a/crash-new2",
                "a/crash-old1"
            ]
        );
        // What the cap cuts is the already-reported finding.
        assert_eq!(labels(&picked.over_cap), ["b/crash-old2"]);
    }

    #[test]
    fn slow_units_take_no_slot_and_are_still_reported() {
        let findings = vec![
            finding("a", "slow-unit-1"),
            finding("a", "crash-1"),
            finding("b", "slow-unit-2"),
            finding("b", "crash-2"),
        ];
        let first = firsts(&["a/slow-unit-1"]);
        let picked = select_for_replay(findings, &first, 2);
        assert_eq!(labels(&picked.replay), ["a/crash-1", "b/crash-2"]);
        assert_eq!(labels(&picked.slow), ["a/slow-unit-1", "b/slow-unit-2"]);
        assert_eq!(labels(&picked.over_cap), Vec::<String>::new());
    }

    #[test]
    fn the_cap_bounds_the_replays_and_nothing_is_lost() {
        let findings: Vec<Finding> = (0..53)
            .map(|n| finding(if n % 2 == 0 { "a" } else { "b" }, &format!("crash-{n}")))
            .collect();
        let picked = select_for_replay(findings.clone(), &BTreeSet::new(), 50);
        assert_eq!(picked.replay.len(), 50);
        assert_eq!(picked.over_cap.len(), 3);
        let mut all = labels(&picked.replay);
        all.extend(labels(&picked.over_cap));
        all.sort();
        let mut expected = labels(&findings);
        expected.sort();
        assert_eq!(all, expected);

        let everything = select_for_replay(findings, &BTreeSet::new(), 1000);
        assert_eq!(
            (everything.replay.len(), everything.over_cap.len()),
            (53, 0)
        );
        let none = select_for_replay(Vec::new(), &BTreeSet::new(), 5);
        assert_eq!(none, Selection::default());
    }
}
