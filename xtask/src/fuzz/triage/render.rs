// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The markdown fragment that reports one finding.
//!
//! A fragment is later concatenated into an issue body, so it is small (an
//! excerpt is capped) and self-contained: a level-4 heading, the outcome, and
//! at most one fenced block, which is an excerpt or, for a timed slow unit,
//! the command that runs the input again. Text from a log only ever appears
//! inside an excerpt's fence, which is built so the text cannot end it; the one
//! other thing taken from a log is a duration, as a number.

use super::{
    super::{
        counted::BuildKind,
        worker::{slow_unit_reports, LOG_DIR_NAME},
    },
    excerpt::{extract, fenced, Excerpt, ExcerptKind},
    list::Finding,
    outcome::Outcome,
    paths::PathRedaction,
};

/// The directory, inside a target's artifacts directory, holding replay results.
pub(super) const REPLAY_DIR_NAME: &str = "replay";

/// What a fragment is rendered from.
#[derive(Debug, Clone, Copy)]
pub(super) struct FragmentInput<'a> {
    /// The finding the fragment reports.
    pub(super) finding: &'a Finding,
    /// How its replay ended.
    pub(super) outcome: &'a Outcome,
    /// The replay's captured output, when it ran.
    pub(super) replay_log: Option<&'a str>,
    /// The log of the fork job that found it, when one was kept.
    pub(super) worker_log: Option<&'a str>,
    /// Directories to hide in everything quoted or stated.
    pub(super) paths: &'a PathRedaction,
}

/// Where the replay log of `finding` lives, relative to the artifacts root.
///
/// The path names a file inside the uploaded artifact, so it uses `/` on every
/// platform rather than the separator of the machine that wrote the report.
pub(super) fn replay_log_path(finding: &Finding) -> String {
    format!("{}/{REPLAY_DIR_NAME}/{}.log", finding.target, finding.name)
}

/// Where the fork-job log of `finding` lives, relative to the artifacts root,
/// written with `/` like [`replay_log_path`].
pub(super) fn worker_log_path(finding: &Finding) -> String {
    format!("{}/{LOG_DIR_NAME}/{}.log", finding.target, finding.name)
}

/// `label:` followed by the excerpt in a fence, as a markdown block.
fn quoted(label: &str, excerpt: &Excerpt) -> String {
    format!("{label}:\n\n{}", fenced(&excerpt.text))
}

/// The block quoting the fork-job log, with `label` as its introduction, or
/// `empty` when the log holds no text.
fn worker_block(
    finding: &Finding,
    log: &str,
    label: &str,
    empty: &str,
    paths: &PathRedaction,
) -> String {
    extract(log, &worker_log_path(finding), paths)
        .map_or_else(|| empty.to_owned(), |excerpt| quoted(label, &excerpt))
}

/// The block for a replay that reproduced the finding.
fn reproduced_blocks(input: &FragmentInput<'_>) -> Vec<String> {
    let finding = input.finding;
    let mut blocks = Vec::new();
    let replay = input
        .replay_log
        .and_then(|log| extract(log, &replay_log_path(finding), input.paths));
    blocks.push(replay.map_or_else(
        || "The replay produced no output.".to_owned(),
        |excerpt| {
            let label = match excerpt.kind {
                ExcerptKind::Panic => "Panic and backtrace from the replay",
                ExcerptKind::ErrorBlock | ExcerptKind::Tail => "Replay output",
            };
            quoted(label, &excerpt)
        },
    ));
    if input.worker_log.is_some() {
        blocks.push(format!(
            "The fork job that found it kept its own log: `{}` in the run's artifact.",
            worker_log_path(finding)
        ));
    }
    blocks
}

/// The blocks for a slow unit that ran cleanly: the duration the fuzz run saw,
/// why the two may differ, and how to run the input again.
///
/// The command holds only the validated target and artifact names, never text
/// from a log.
fn timed_blocks(input: &FragmentInput<'_>) -> Vec<String> {
    let finding = input.finding;
    let build = BuildKind::of(&finding.target);
    let found = input.worker_log.and_then(|log| {
        slow_unit_reports(log)
            .into_iter()
            .find(|report| report.name == finding.name)
    });
    vec![
        found.map_or_else(
            || "The duration in the fuzz run was not kept.".to_owned(),
            |report| format!("Found at {} s in the fuzz run.", report.secs),
        ),
        "Wall time depends on the load of the machine, so the two can differ.".to_owned(),
        format!(
            "Run the input again, with the finding in `fuzz/artifacts/` and `<host-triple>` \
             replaced by the output of `rustc -vV | sed -n 's/^host: //p'`:\n\n\
             ```bash\n\
             {prefix}{target_dir}/<host-triple>/release/{target} fuzz/artifacts/{target}/{name}\n\
             ```",
            prefix = build.command_prefix(),
            target_dir = build.target_dir(),
            target = finding.target,
            name = finding.name,
        ),
    ]
}

/// The markdown fragment for one finding.
pub(super) fn render_fragment(input: &FragmentInput<'_>) -> String {
    let finding = input.finding;
    let mut blocks = vec![
        format!("#### `{}`", finding.label()),
        format!(
            "**Replay:** {}.",
            input.paths.apply(&input.outcome.sentence(finding.kind))
        ),
    ];
    match input.outcome {
        Outcome::Reproduced { .. } => blocks.extend(reproduced_blocks(input)),
        Outcome::Timed { .. } => blocks.extend(timed_blocks(input)),
        Outcome::NotReproduced => blocks.push(input.worker_log.map_or_else(
            || "No fork-job log was kept for this finding.".to_owned(),
            |log| {
                worker_block(
                    finding,
                    log,
                    "Output of the fork job that found it (the replay did not crash)",
                    "The fork-job log that was kept for this finding is empty.",
                    input.paths,
                )
            },
        )),
        Outcome::ReplayFailed(_) | Outcome::NotReplayed(_) => {
            if let Some(log) = input.worker_log {
                blocks.push(worker_block(
                    finding,
                    log,
                    "Output of the fork job that found it",
                    "The fork-job log that was kept for this finding is empty.",
                    input.paths,
                ));
            }
        }
    }
    let mut fragment = blocks.join("\n\n");
    fragment.push('\n');
    fragment
}

#[cfg(test)]
mod tests {
    use super::super::super::artifacts::FindingKind;
    use super::*;

    fn finding(kind: FindingKind, name: &str) -> Finding {
        Finding {
            target: "terminal_state".to_owned(),
            name: name.to_owned(),
            kind,
        }
    }

    const PANIC: &str = "thread '<unnamed>' panicked at src/x.rs:1:2:\nboom\n\
                         stack backtrace:\n   0: demo::f\n\
                         ==1== ERROR: libFuzzer: deadly signal\n    #0 0x1 (/bin+0x1)\n";

    fn crashed() -> Outcome {
        Outcome::Reproduced {
            what: "crash",
            code: 77,
        }
    }

    #[test]
    fn a_reproduced_crash_quotes_the_panic_and_backtrace() {
        let f = finding(FindingKind::Crash, "crash-aa");
        let out = render_fragment(&FragmentInput {
            finding: &f,
            outcome: &crashed(),
            replay_log: Some(PANIC),
            worker_log: None,
            paths: &PathRedaction::none(),
        });
        assert_eq!(
            out,
            "#### `terminal_state/crash-aa`\n\n\
             **Replay:** reproduced as crash (exit code 77).\n\n\
             Panic and backtrace from the replay:\n\n\
             ```text\n\
             thread '<unnamed>' panicked at src/x.rs:1:2:\n\
             boom\n\
             stack backtrace:\n   0: demo::f\n\
             ==1== ERROR: libFuzzer: deadly signal\n\
             ```\n"
        );
    }

    #[test]
    fn a_reproduced_finding_without_a_panic_quotes_the_replay_output() {
        let f = finding(FindingKind::Oom, "oom-aa");
        let out = render_fragment(&FragmentInput {
            finding: &f,
            outcome: &Outcome::Reproduced {
                what: "out-of-memory",
                code: 71,
            },
            replay_log: Some("==1== ERROR: libFuzzer: out-of-memory\n"),
            worker_log: None,
            paths: &PathRedaction::none(),
        });
        assert!(
            out.contains("Replay output:\n\n```text\n==1== ERROR: libFuzzer"),
            "{out}"
        );
        assert!(!out.contains("Panic and backtrace"), "{out}");
    }

    #[test]
    fn a_reproduced_finding_points_at_the_worker_log_when_one_exists() {
        let f = finding(FindingKind::Crash, "crash-aa");
        let out = render_fragment(&FragmentInput {
            finding: &f,
            outcome: &crashed(),
            replay_log: Some(PANIC),
            worker_log: Some("job output"),
            paths: &PathRedaction::none(),
        });
        assert!(
            out.contains("`terminal_state/worker-logs/crash-aa.log`"),
            "{out}"
        );
        assert!(!out.contains("job output"), "{out}");
    }

    #[test]
    fn a_reproduced_finding_with_no_output_says_so() {
        let f = finding(FindingKind::Crash, "crash-aa");
        for replay_log in [None, Some(""), Some("\u{1b}[0m")] {
            let out = render_fragment(&FragmentInput {
                finding: &f,
                outcome: &crashed(),
                replay_log,
                worker_log: None,
                paths: &PathRedaction::none(),
            });
            assert!(out.contains("The replay produced no output."), "{out}");
            assert!(!out.contains("```"), "{out}");
        }
    }

    #[test]
    fn a_replay_that_did_not_reproduce_falls_back_to_the_worker_log() {
        let f = finding(FindingKind::Crash, "crash-aa");
        let out = render_fragment(&FragmentInput {
            finding: &f,
            outcome: &Outcome::NotReproduced,
            replay_log: Some("clean run\n"),
            worker_log: Some(PANIC),
            paths: &PathRedaction::none(),
        });
        assert!(out.contains("**Replay:** did not reproduce"), "{out}");
        assert!(
            out.contains(
                "Output of the fork job that found it (the replay did not crash):\n\n```text\n\
                 thread '<unnamed>' panicked at"
            ),
            "{out}"
        );
        assert!(!out.contains("clean run"), "{out}");
    }

    #[test]
    fn a_replay_that_did_not_reproduce_without_a_worker_log_says_none_was_kept() {
        let f = finding(FindingKind::Crash, "crash-aa");
        let out = render_fragment(&FragmentInput {
            finding: &f,
            outcome: &Outcome::NotReproduced,
            replay_log: Some("clean run\n"),
            worker_log: None,
            paths: &PathRedaction::none(),
        });
        assert!(
            out.contains("No fork-job log was kept for this finding."),
            "{out}"
        );
        assert!(!out.contains("```"), "{out}");
    }

    #[test]
    fn an_empty_worker_log_is_reported_as_empty() {
        let f = finding(FindingKind::Crash, "crash-aa");
        let out = render_fragment(&FragmentInput {
            finding: &f,
            outcome: &Outcome::NotReproduced,
            replay_log: None,
            worker_log: Some("\n"),
            paths: &PathRedaction::none(),
        });
        assert!(out.contains("is empty"), "{out}");
        assert!(!out.contains("```"), "{out}");
    }

    #[test]
    fn failed_and_unreplayed_findings_quote_only_a_worker_log() {
        let f = finding(FindingKind::Crash, "crash-aa");
        let failed = Outcome::ReplayFailed("killed by signal 9".to_owned());
        let skipped = Outcome::NotReplayed("the time budget of 300 s ran out".to_owned());
        for (outcome, sentence) in [
            (&failed, "**Replay:** replay failed: killed by signal 9."),
            (
                &skipped,
                "**Replay:** not replayed: the time budget of 300 s ran out.",
            ),
        ] {
            let without = render_fragment(&FragmentInput {
                finding: &f,
                outcome,
                replay_log: Some("replay text"),
                worker_log: None,
                paths: &PathRedaction::none(),
            });
            assert_eq!(
                without,
                format!("#### `terminal_state/crash-aa`\n\n{sentence}\n")
            );
            let with = render_fragment(&FragmentInput {
                finding: &f,
                outcome,
                replay_log: Some("replay text"),
                worker_log: Some("job text"),
                paths: &PathRedaction::none(),
            });
            assert!(
                with.contains("Output of the fork job that found it:\n\n```text\njob text\n```"),
                "{with}"
            );
            assert!(!with.contains("replay text"), "{with}");
        }
    }

    fn timed_fragment(worker_log: Option<&str>) -> String {
        let f = finding(FindingKind::SlowUnit, "slow-unit-aa");
        render_fragment(&FragmentInput {
            finding: &f,
            outcome: &Outcome::Timed { millis: 3901 },
            replay_log: Some("Executed x in 3901 ms\n"),
            worker_log,
            paths: &PathRedaction::none(),
        })
    }

    #[test]
    fn a_timed_slow_unit_states_both_durations_and_the_command() {
        // Another unit's report is in the same log and is not this one's.
        let log = "Slowest unit: 40 s:\n\
                   Test unit written to /a/slow-unit-bb\n\
                   Slowest unit: 12 s:\n\
                   artifact_prefix='/a/'; Test unit written to /a/slow-unit-aa\n";
        assert_eq!(
            timed_fragment(Some(log)),
            "#### `terminal_state/slow-unit-aa`\n\n\
             **Replay:** ran in 3.9 s when replayed on its own.\n\n\
             Found at 12 s in the fuzz run.\n\n\
             Wall time depends on the load of the machine, so the two can differ.\n\n\
             Run the input again, with the finding in `fuzz/artifacts/` and `<host-triple>` \
             replaced by the output of `rustc -vV | sed -n 's/^host: //p'`:\n\n\
             ```bash\n\
             LLVM_PROFILE_FILE='/tmp/freminal-work-%p%c.profraw' \
             fuzz/target/counted/<host-triple>/release/terminal_state \
             fuzz/artifacts/terminal_state/slow-unit-aa\n\
             ```\n"
        );
    }

    #[test]
    fn a_target_that_counts_nothing_is_run_without_the_variable() {
        let f = Finding {
            target: "ansi_parser".to_owned(),
            name: "slow-unit-aa".to_owned(),
            kind: FindingKind::SlowUnit,
        };
        let out = render_fragment(&FragmentInput {
            finding: &f,
            outcome: &Outcome::Timed { millis: 3901 },
            replay_log: None,
            worker_log: None,
            paths: &PathRedaction::none(),
        });
        assert!(
            out.contains(
                "```bash\nfuzz/target/<host-triple>/release/ansi_parser \
                 fuzz/artifacts/ansi_parser/slow-unit-aa\n```"
            ),
            "{out}"
        );
        assert!(!out.contains("LLVM_PROFILE_FILE"), "{out}");
    }

    #[test]
    fn a_timed_slow_unit_without_a_kept_duration_says_so() {
        for log in [
            None,
            Some(""),
            Some("Slowest unit: 12 s:\nTest unit written to /a/slow-unit-bb\n"),
            Some("Slowest unit: `rm` s:\nTest unit written to /a/slow-unit-aa\n"),
        ] {
            let out = timed_fragment(log);
            assert!(
                out.contains("The duration in the fuzz run was not kept."),
                "{out}"
            );
            assert!(!out.contains("`rm`"), "{out}");
        }
    }

    #[test]
    fn log_text_cannot_end_the_fence_or_inject_markdown() {
        let f = finding(FindingKind::Crash, "crash-aa");
        let hostile = "thread 't' panicked at a.rs:1:1:\n```\n# injected\n[x](http://evil)\n\
                       ````\n<script>x</script>\n\u{1b}[2J";
        let out = render_fragment(&FragmentInput {
            finding: &f,
            outcome: &crashed(),
            replay_log: Some(hostile),
            worker_log: None,
            paths: &PathRedaction::none(),
        });
        // Fence of five: longer than the four-backtick line in the text.
        assert!(out.contains("\n`````text\n"), "{out}");
        assert!(out.trim_end().ends_with("\n`````"), "{out}");
        assert!(!out.contains('\u{1b}'));
        // Everything from the log sits between the fences.
        let (before, rest) = out.split_once("`````text\n").unwrap();
        assert!(!before.contains("injected"), "{before}");
        assert!(rest.contains("# injected"), "{rest}");
    }

    #[test]
    fn a_fragment_stays_small() {
        let f = finding(FindingKind::Crash, "crash-aa");
        let huge = format!("{}\n", "y".repeat(200)).repeat(5000);
        let log = format!("thread 't' panicked at a.rs:1:1:\n{huge}");
        let out = render_fragment(&FragmentInput {
            finding: &f,
            outcome: &crashed(),
            replay_log: Some(&log),
            worker_log: Some(&log),
            paths: &PathRedaction::none(),
        });
        assert!(out.len() < 7000, "{}", out.len());
        let out = render_fragment(&FragmentInput {
            finding: &f,
            outcome: &Outcome::NotReproduced,
            replay_log: None,
            worker_log: Some(&log),
            paths: &PathRedaction::none(),
        });
        assert!(out.len() < 7000, "{}", out.len());
    }

    #[test]
    fn log_paths_are_relative_to_the_artifacts_root() {
        let f = finding(FindingKind::Crash, "crash-aa");
        assert_eq!(replay_log_path(&f), "terminal_state/replay/crash-aa.log");
        assert_eq!(
            worker_log_path(&f),
            "terminal_state/worker-logs/crash-aa.log"
        );
    }

    #[test]
    fn the_runners_directories_are_hidden_in_the_outcome_and_the_quote() {
        let f = finding(FindingKind::Crash, "crash-aa");
        let paths = PathRedaction::new(
            std::path::Path::new("/home/r/work/freminal"),
            Some(std::path::Path::new("/home/r")),
        );
        let failed = Outcome::ReplayFailed(
            "the replay could not be run: fuzz binary not found: \
             /home/r/work/freminal/fuzz/target/x"
                .to_owned(),
        );
        let out = render_fragment(&FragmentInput {
            finding: &f,
            outcome: &failed,
            replay_log: None,
            worker_log: Some("thread 't' panicked at /home/r/work/freminal/a.rs:1:1:\nboom\n"),
            paths: &paths,
        });
        assert!(
            out.contains("fuzz binary not found: <repo>/fuzz/target/x."),
            "{out}"
        );
        assert!(out.contains("panicked at <repo>/a.rs:1:1:"), "{out}");
        assert!(!out.contains("/home/r"), "{out}");
    }
}
