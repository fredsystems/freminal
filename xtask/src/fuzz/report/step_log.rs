// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask fuzz-report --step-log <file>`: judge a nightly run while it is
//! going.
//!
//! The file is a copy of what the fuzz step printed, both of its streams. It
//! opens a target with `::group::fuzz <t> (<N> min)` and closes it with
//! `::endgroup::`, and no line has a time, so the only times are those of
//! libFuzzer's stats lines and the first of them stands for loading.
//!
//! Besides the printed report, two lists are written for the job to act on:
//! the targets that were not fuzzed, and those whose fuzzing is in doubt. A
//! line holds no figures, so that the same problem gives the same line every
//! night, and starts with the target's name.
//!
//! The log holds whatever the fuzzed code printed. A group counts only for a
//! target of the fuzz crate that has had none yet, and nothing inside a group
//! opens another. Output that printed both a line closing its group and one
//! opening a group for a target still to run would not be told from the job's
//! own.
//!
//! Coverage after loading is compared with the highest each target had in any
//! of the earlier logs given, so that a fall is still seen on the nights after
//! it.
//!
//! The command fails when the report cannot be made: the log cannot be read or
//! holds no target, or a list cannot be written. What the report says does not
//! change the exit code.

use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use color_eyre::{
    eyre::{ensure, Context},
    Result,
};

use super::{
    super::FuzzContext, loaded_cov, lost_more_than_a_tenth, parse_findings, parse_group_header,
    parse_run, parse_stat, place, render_table, strip_ansi, time_flags, FuzzReportArgs, Run,
    Target, TimeFlag,
};

/// The report of one step log.
#[derive(Debug, PartialEq, Eq)]
struct Judgement {
    markdown: String,
    not_fuzzed: Vec<String>,
    doubtful: Vec<String>,
}

/// The earlier runs that coverage is compared with, and why each other log
/// given was not used.
#[derive(Debug, Default)]
struct Earlier {
    runs: Vec<Run>,
    unused: Vec<String>,
}

impl Earlier {
    /// Read downloaded logs.
    fn read(paths: &[PathBuf]) -> Self {
        let mut earlier = Self::default();
        for path in paths {
            match read_run(path) {
                Ok(run) => earlier.runs.push(run),
                Err(why) => earlier.unused.push(why),
            }
        }
        earlier
    }

    /// The highest coverage after loading that target `name` had in any of the
    /// runs, and that run; of equal figures, the run given last. A run in which
    /// it had no figure, or 0, has nothing to offer.
    fn highest(&self, name: &str) -> Option<(u64, &Run)> {
        self.runs
            .iter()
            .filter_map(|run| {
                let cov = loaded_cov(run, name).filter(|&cov| cov > 0)?;
                Some((cov, run))
            })
            .max_by_key(|&(cov, _)| cov)
    }

    /// Whether the coverage of `name` in `run` is more than a tenth below the
    /// highest of the earlier figures.
    fn lost(&self, run: &Run, name: &str) -> bool {
        self.highest(name)
            .zip(loaded_cov(run, name))
            .is_some_and(|((before, _), now)| lost_more_than_a_tenth(before, now))
    }

    /// What the report says about coverage, for the targets that were fuzzed.
    fn report(&self, run: &Run, expected: &[String]) -> String {
        let mut out = String::new();
        if self.runs.is_empty() {
            let why = if self.unused.is_empty() {
                "no earlier log was given".to_owned()
            } else {
                self.unused.join("; ")
            };
            let _ = writeln!(out, "\nCoverage was not compared: {why}.");
            return out;
        }
        for why in &self.unused {
            let _ = writeln!(out, "\nEarlier log not used: {why}.");
        }
        let here = place(run);
        for (target, _) in fuzzed(run, expected) {
            let name = &target.name;
            let Some(((before, then), now)) = self.highest(name).zip(loaded_cov(run, name)) else {
                let _ = writeln!(
                    out,
                    "\n**Not compared:** `{name}` has no coverage figure in any earlier log."
                );
                continue;
            };
            if lost_more_than_a_tenth(before, now) {
                let _ = writeln!(
                    out,
                    "\n**Coverage fell:** `{name}` loaded with cov {now} in {here}, more than a \
                     tenth below its highest earlier figure, {before} in {}.",
                    place(then),
                );
            }
        }
        out
    }
}

/// Which group the reader is inside.
#[derive(Clone, Copy)]
enum Group {
    Outside,
    /// The index of the target in the run.
    Target(usize),
    /// A group whose lines belong to no target.
    Ignored,
}

/// Read a step log. Only `expected` names are targets.
fn parse_step_log(name: &str, log: &str, expected: &[String]) -> Run {
    let mut run = Run {
        name: name.to_owned(),
        ..Run::default()
    };
    let mut group = Group::Outside;
    for raw in log.lines() {
        let text = strip_ansi(raw);
        let text = text.trim_end();
        // A process that was killed can leave a line unfinished, which the
        // closing line then ends.
        if text.ends_with("::endgroup::") {
            group = Group::Outside;
            continue;
        }
        match group {
            Group::Outside => {
                let Some(header) = text.strip_prefix("::group::") else {
                    continue;
                };
                let new = parse_group_header(header).filter(|(name, _)| {
                    expected.contains(name) && run.targets.iter().all(|t| &t.name != name)
                });
                group = new.map_or(Group::Ignored, |(name, planned_min)| {
                    run.targets.push(Target {
                        name,
                        planned_min,
                        ..Target::default()
                    });
                    Group::Target(run.targets.len() - 1)
                });
            }
            // Only the stats and the findings: the lines that time a downloaded
            // log would all be at the same moment here.
            Group::Target(at) => {
                if let Some(target) = run.targets.get_mut(at) {
                    if let Some(stat) = parse_stat(text) {
                        target.stats.push(stat);
                    } else if let Some(count) = parse_findings(text, &target.name) {
                        target.findings = Some(count);
                    }
                }
            }
            Group::Ignored => {}
        }
    }
    run
}

/// The targets of `expected` that were fuzzed, each with its time flag.
fn fuzzed<'a>(
    run: &'a Run,
    expected: &'a [String],
) -> impl Iterator<Item = (&'a Target, Option<TimeFlag>)> {
    expected.iter().filter_map(|name| {
        let target = run.targets.iter().find(|t| &t.name == name)?;
        let flag = TimeFlag::of(target);
        if flag.and_then(TimeFlag::not_fuzzed).is_some() {
            return None;
        }
        Some((target, flag))
    })
}

/// The lines for the targets that were not fuzzed: never started by the job,
/// without a finished job, or without an execution.
fn not_fuzzed(run: &Run, expected: &[String]) -> Vec<String> {
    expected
        .iter()
        .filter_map(|name| {
            let Some(target) = run.targets.iter().find(|t| &t.name == name) else {
                return Some(format!("{name} was never started"));
            };
            let why = TimeFlag::of(target).and_then(TimeFlag::not_fuzzed)?;
            Some(format!("{name} {why}"))
        })
        .collect()
}

/// The lines for the fuzzed targets that are in doubt. A target has one line: a
/// loss of coverage comes before what is wrong with its time.
fn doubtful(run: &Run, earlier: &Earlier, expected: &[String]) -> Vec<String> {
    fuzzed(run, expected)
        .filter_map(|(target, flag)| {
            let name = &target.name;
            if earlier.lost(run, name) {
                return Some(format!("{name} lost coverage since an earlier run"));
            }
            match flag? {
                TimeFlag::NoJob | TimeFlag::NoExecutions { .. } => None,
                TimeFlag::EndedEarly { .. } => {
                    Some(format!("{name} ended well before its planned time"))
                }
                TimeFlag::MostlyLoading { .. } => {
                    Some(format!("{name} spent most of its run loading its corpus"))
                }
            }
        })
        .collect()
}

/// Judge a step log against the fuzz crate's targets and the earlier runs.
fn judge(name: &str, log: &str, expected: &[String], earlier: &Earlier) -> Result<Judgement> {
    let run = parse_step_log(name, log, expected);
    ensure!(
        !run.targets.is_empty(),
        "{name} holds no group of a fuzz target"
    );
    let mut markdown = format!("## {name}\n\n{}", render_table(&run));
    for missing in expected {
        if run.targets.iter().all(|t| &t.name != missing) {
            let _ = writeln!(
                markdown,
                "\n**Never started:** `{missing}` has no group in {name}."
            );
        }
    }
    markdown.push_str(&time_flags(&run));
    markdown.push_str(&earlier.report(&run, expected));
    Ok(Judgement {
        markdown,
        not_fuzzed: not_fuzzed(&run, expected),
        doubtful: doubtful(&run, earlier, expected),
    })
}

/// The file name of `path`, to call its log by.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// The run in the downloaded log at `path`, or why it cannot be used.
fn read_run(path: &Path) -> std::result::Result<Run, String> {
    let bytes = fs::read(path)
        .map_err(|error| format!("{} could not be read ({error})", path.display()))?;
    let run = parse_run(&file_name(path), &String::from_utf8_lossy(&bytes));
    if run.targets.is_empty() {
        return Err(format!("{} holds no fuzz target", path.display()));
    }
    Ok(run)
}

/// Write a list, one line each; the file is empty when there is nothing.
fn write_list(path: Option<&Path>, lines: &[String]) -> Result<()> {
    let Some(path) = path else {
        return Ok(());
    };
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    fs::write(path, text).wrap_err_with(|| format!("failed to write {}", path.display()))
}

/// Judge the log at `path`, write the lists `args` asks for and give the report.
fn report_on(path: &Path, args: &FuzzReportArgs, expected: &[String]) -> Result<String> {
    let bytes = fs::read(path).wrap_err_with(|| format!("failed to read {}", path.display()))?;
    let judgement = judge(
        &file_name(path),
        &String::from_utf8_lossy(&bytes),
        expected,
        &Earlier::read(&args.previous),
    )?;
    write_list(args.not_fuzzed.as_deref(), &judgement.not_fuzzed)?;
    write_list(args.doubtful.as_deref(), &judgement.doubtful)?;
    Ok(judgement.markdown)
}

/// `cargo xtask fuzz-report --step-log <file>`
pub(super) fn report(path: &Path, args: &FuzzReportArgs) -> Result<()> {
    let expected = FuzzContext::discover()?.targets;
    print!("{}", report_on(path, args, &expected)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::Parser;

    use super::*;

    fn names(targets: &[&str]) -> Vec<String> {
        targets.iter().map(|name| (*name).to_owned()).collect()
    }

    fn stat(execs: u64, cov: u64, time: u64) -> String {
        format!(
            "#{execs}: cov: {cov} ft: 102552 corp: 3323 exec/s: 13 oom/timeout/crash: 0/0/0 \
             time: {time}s job: 2 dft_time: 0"
        )
    }

    /// One target's group as the step prints it, without its closing line.
    /// The stats are executions, coverage and time.
    fn open(name: &str, planned: u64, stats: &[(u64, u64, u64)]) -> String {
        let mut log = format!(
            "::group::fuzz {name} ({planned} min)\n\
             \u{1b}[32m INFO\u{1b}[0m xtask::fuzz: fuzzing `{name}` for {}s\n\
             INFO: -fork=8: 3323 seed inputs, starting to fuzz in /tmp/x\n",
            planned * 60
        );
        for &(execs, cov, time) in stats {
            log.push_str(&stat(execs, cov, time));
            log.push('\n');
        }
        log
    }

    fn group(name: &str, planned: u64, stats: &[(u64, u64, u64)]) -> String {
        format!("{}::endgroup::\n", open(name, planned, stats))
    }

    const HEALTHY: [(u64, u64, u64); 2] = [(20_671, 1000, 2), (36_442_919, 1100, 307)];

    /// A group with nothing wrong.
    fn healthy(name: &str) -> String {
        group(name, 5, &HEALTHY)
    }

    /// An earlier run's downloaded log, with each target's coverage.
    fn downloaded(targets: &[(&str, u64)]) -> String {
        let line =
            |text: &str| format!("Fuzz all targets\tUNKNOWN STEP\t2026-12-13T01:00:00.0Z {text}\n");
        targets
            .iter()
            .map(|(name, cov)| {
                line(&format!("##[group]fuzz {name} (5 min)"))
                    + &line(&stat(1, *cov, 2))
                    + &line("##[endgroup]")
            })
            .collect()
    }

    fn earlier(targets: &[(&str, u64)]) -> Earlier {
        runs(&[("previous.log", targets)])
    }

    /// Earlier runs, each a log's name and its targets' coverage.
    fn runs(logs: &[(&str, &[(&str, u64)])]) -> Earlier {
        Earlier {
            runs: logs
                .iter()
                .map(|(name, targets)| parse_run(name, &downloaded(targets)))
                .collect(),
            unused: vec![],
        }
    }

    /// The not-fuzzed and doubtful lists of `log`.
    fn lists(log: &str, expected: &[&str], previous: &Earlier) -> (Vec<String>, Vec<String>) {
        let judgement = judge("step.log", log, &names(expected), previous).unwrap();
        (judgement.not_fuzzed, judgement.doubtful)
    }

    const NONE: &[&str] = &[];

    fn none_given() -> Earlier {
        Earlier::default()
    }

    #[test]
    fn a_healthy_run_names_nothing() {
        let log = healthy("a") + &healthy("b");
        let judgement = judge("step.log", &log, &names(&["a", "b"]), &none_given()).unwrap();
        assert_eq!(judgement.not_fuzzed, NONE);
        assert_eq!(judgement.doubtful, NONE);
        assert!(
            judgement.markdown.contains("| a | 5 | - | - | 1000→1100 |"),
            "{}",
            judgement.markdown
        );
        assert!(!judgement.markdown.contains("Outside fuzzing"));
    }

    #[test]
    fn a_target_never_started_or_without_a_job_is_not_fuzzed() {
        // `b` has a group and no stats line; `c` has no group.
        let log = healthy("a") + &group("b", 5, &[]);
        let judgement = judge(
            "step.log",
            &log,
            &names(&["a", "b", "c"]),
            &earlier(&[("b", 1000), ("c", 1000)]),
        )
        .unwrap();
        assert_eq!(
            judgement.not_fuzzed,
            ["b finished no job", "c was never started"]
        );
        assert_eq!(judgement.doubtful, NONE);
        assert!(
            judgement
                .markdown
                .contains("**Never started:** `c` has no group in step.log."),
            "{}",
            judgement.markdown
        );
        assert!(judgement
            .markdown
            .contains("**No stats line:** `b` in step.log finished"));
    }

    #[test]
    fn the_two_rehearsals_that_only_loaded_are_in_doubt() {
        for stats in [
            &[(80, 25_723, 224), (1164, 25_741, 241)][..],
            &[(75, 25_730, 286)][..],
        ] {
            let log = group("consumer_work", 4, stats);
            let (not_fuzzed, doubtful) = lists(&log, &["consumer_work"], &none_given());
            assert_eq!(not_fuzzed, NONE);
            assert_eq!(
                doubtful,
                ["consumer_work spent most of its run loading its corpus"]
            );
        }
    }

    #[test]
    fn the_plan_is_the_scaled_one_in_the_group_line() {
        // 50 s of a plan of 20 minutes, and of one scaled down to 1.
        let stats = [(9, 1000, 2), (900, 1000, 50)];
        assert_eq!(
            lists(&group("a", 20, &stats), &["a"], &none_given()).1,
            ["a ended well before its planned time"]
        );
        assert_eq!(lists(&group("a", 1, &stats), &["a"], &none_given()).1, NONE);
    }

    #[test]
    fn a_log_cut_off_inside_a_group_is_judged_by_what_it_holds() {
        let log = healthy("a") + &open("b", 20, &[(500, 1000, 40)]);
        let (not_fuzzed, doubtful) = lists(&log, &["a", "b", "c"], &none_given());
        assert_eq!(not_fuzzed, ["c was never started"]);
        assert_eq!(doubtful, ["b ended well before its planned time"]);
    }

    #[test]
    fn a_closing_line_that_ends_an_unfinished_line_still_closes_the_group() {
        let log = format!(
            "{}#99: cov::endgroup::\n{}",
            open("a", 5, &[]),
            healthy("b")
        );
        let (not_fuzzed, doubtful) = lists(&log, &["a", "b"], &none_given());
        assert_eq!(not_fuzzed, ["a finished no job"]);
        assert_eq!(doubtful, NONE);
    }

    #[test]
    fn output_inside_a_group_cannot_add_or_replace_a_target() {
        let forged = [
            "::group::fuzz b (5 min)".to_owned(),
            "::group::fuzz a (500 min)".to_owned(),
            stat(1, 1100, 300),
        ]
        .join("\n");
        let log = format!("{}{forged}\n::endgroup::\n", open("a", 5, &[]));
        // The stats line is `a`'s, and nothing started `b`.
        let (not_fuzzed, doubtful) = lists(&log, &["a", "b"], &none_given());
        assert_eq!(not_fuzzed, ["b was never started"]);
        assert_eq!(doubtful, ["a spent most of its run loading its corpus"]);
    }

    #[test]
    fn a_second_group_and_a_group_of_no_target_change_nothing() {
        let log = group("a", 5, &[])
            + &healthy("a")
            + &healthy("zzz")
            + &healthy("`x`")
            + &stat(1, 1000, 300);
        let run = parse_step_log("step.log", &log, &names(&["a"]));
        assert_eq!(run.targets.len(), 1);
        assert_eq!(run.targets[0].stats, []);
    }

    #[test]
    fn crash_lines_change_neither_list() {
        let crash = "==12==ERROR: AddressSanitizer: heap-buffer-overflow\n\
                     #0 0x55d in main\n\
                     #512\tNEW    cov: 1 ft: 2 corp: 3/4b exec/s: 5 rss: 6Mb\n\
                     artifact_prefix='x/'; Test unit written to x/crash-0123\n\
                     INFO xtask::fuzz: `a`: 3 new finding(s) (crash: 3) in x\n\
                     ::error::fuzz run for a failed (infrastructure)\n";
        let log = format!("{}{crash}::endgroup::\n", open("a", 5, &HEALTHY));
        let (not_fuzzed, doubtful) = lists(&log, &["a"], &none_given());
        assert_eq!(not_fuzzed, NONE);
        assert_eq!(doubtful, NONE);
        let run = parse_step_log("step.log", &log, &names(&["a"]));
        assert_eq!(run.targets[0].stats.len(), 2);
        assert_eq!(run.targets[0].findings, Some(3));
    }

    #[test]
    fn a_target_that_executed_nothing_was_not_fuzzed() {
        let zero = |name: &str| group(name, 5, &[(0, 0, 2), (0, 0, 301)]);
        let previous = earlier(&[("a", 1000), ("b", 1000)]);
        let log = zero("a") + &healthy("b");
        let judgement = judge("step.log", &log, &names(&["a", "b"]), &previous).unwrap();
        // Its coverage of 0 is not a second complaint.
        assert_eq!(judgement.not_fuzzed, ["a executed nothing"]);
        assert_eq!(judgement.doubtful, NONE);
        assert!(judgement
            .markdown
            .contains("**Executed nothing:** `a` in step.log"));
        assert!(!judgement.markdown.contains("Coverage fell"));

        let (not_fuzzed, doubtful) = lists(&(zero("a") + &zero("b")), &["a", "b"], &previous);
        assert_eq!(not_fuzzed, ["a executed nothing", "b executed nothing"]);
        assert_eq!(doubtful, NONE);
    }

    #[test]
    fn a_fall_in_coverage_since_an_earlier_run_is_in_doubt_and_said_once() {
        let log = healthy("a") + &healthy("b") + &group("c", 20, &[(1, 500, 40)]);
        let previous = earlier(&[("a", 2000), ("b", 1111), ("c", 1000)]);
        let judgement = judge("step.log", &log, &names(&["a", "b", "c"]), &previous).unwrap();
        // `b` lost just under a tenth; `c` also ended early, and has one line.
        assert_eq!(
            judgement.doubtful,
            [
                "a lost coverage since an earlier run",
                "c lost coverage since an earlier run"
            ]
        );
        // A step log has no date, so none is printed after its name.
        assert!(
            judgement.markdown.contains(
                "**Coverage fell:** `a` loaded with cov 1000 in step.log, more than a tenth below \
                 its highest earlier figure, 2000 in previous.log (2026-12-13)."
            ),
            "{}",
            judgement.markdown
        );
        assert!(judgement.markdown.contains("**Ended early:** `c`"));
        assert!(!judgement.markdown.contains("not compared"));
    }

    #[test]
    fn the_highest_figure_of_any_earlier_run_is_the_one_compared_with() {
        // The fall is three runs old, and the later runs have the low figure, no
        // figure for `a`, or 0.
        let previous = runs(&[
            ("run-1.log", &[("a", 2000), ("b", 1000)]),
            ("run-2.log", &[("a", 1000), ("b", 1000)]),
            ("run-3.log", &[("b", 0), ("e", 0)]),
            ("run-4.log", &[("a", 0), ("b", 1000)]),
        ]);
        let log = healthy("a") + &healthy("b") + &healthy("d") + &healthy("e");
        let judgement = judge("step.log", &log, &names(&["a", "b", "d", "e"]), &previous).unwrap();
        assert_eq!(judgement.doubtful, ["a lost coverage since an earlier run"]);
        assert!(
            judgement.markdown.contains("2000 in run-1.log"),
            "{}",
            judgement.markdown
        );
        assert!(judgement
            .markdown
            .contains("**Not compared:** `d` has no coverage figure in any earlier log."));
        assert!(!judgement.markdown.contains("`b` has no coverage"));
        // Only ever 0 is no figure.
        assert!(judgement.markdown.contains("**Not compared:** `e`"));
        // Of equal figures the run given last.
        assert_eq!(previous.highest("b").unwrap().1.name, "run-4.log");
        assert!(previous.highest("d").is_none());
    }

    #[test]
    fn an_earlier_log_that_cannot_be_used_is_said_and_is_no_error() {
        let dir = tempfile::tempdir().unwrap();
        let garbage = dir.path().join("garbage.log");
        fs::write(&garbage, b"\xff not a log\n::group::fuzz a (5 min)\n").unwrap();
        let good = dir.path().join("good.log");
        fs::write(&good, downloaded(&[("a", 2000)])).unwrap();
        let missing = dir.path().join("missing.log");
        let folder = dir.path().to_path_buf();
        for (paths, why) in [
            (vec![], "no earlier log was given"),
            (vec![missing.clone()], "missing.log could not be read"),
            (vec![folder], "could not be read"),
            (vec![garbage.clone()], "garbage.log holds no fuzz target"),
        ] {
            let previous = Earlier::read(&paths);
            let judgement = judge("step.log", &healthy("a"), &names(&["a"]), &previous).unwrap();
            assert_eq!(judgement.doubtful, NONE);
            assert!(
                judgement.markdown.contains("Coverage was not compared: ")
                    && judgement.markdown.contains(why),
                "{why}: {}",
                judgement.markdown
            );
        }
        // Among several, the ones that can be used are.
        let previous = Earlier::read(&[missing, good, garbage]);
        let judgement = judge("step.log", &healthy("a"), &names(&["a"]), &previous).unwrap();
        assert_eq!(judgement.doubtful, ["a lost coverage since an earlier run"]);
        for said in [
            "missing.log could not be read",
            "garbage.log holds no fuzz target",
        ] {
            assert!(judgement
                .markdown
                .lines()
                .any(|line| line.starts_with("Earlier log not used: ") && line.contains(said)));
        }
        assert!(!judgement.markdown.contains("Coverage was not compared"));
    }

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        args: FuzzReportArgs,
    }

    fn parse(args: &[&str]) -> std::result::Result<FuzzReportArgs, clap::Error> {
        Cli::try_parse_from([&["x"], args].concat()).map(|cli| cli.args)
    }

    #[test]
    fn the_new_options_need_a_step_log_and_logs_are_needed_without_one() {
        assert!(parse(&["--step-log", "s"]).is_ok());
        assert!(parse(&["a.log", "b.log"]).is_ok());
        let repeated = parse(&["--step-log", "s", "--previous", "a", "--previous", "b"]).unwrap();
        assert_eq!(repeated.previous, [PathBuf::from("a"), PathBuf::from("b")]);
        assert!(parse(&[]).is_err());
        assert!(parse(&["--step-log", "s", "a.log"]).is_err());
        for option in ["--not-fuzzed", "--doubtful", "--previous"] {
            assert!(parse(&[option, "f", "a.log"]).is_err(), "{option}");
            assert!(parse(&[option, "f"]).is_err(), "{option}");
        }
    }

    /// The arguments for a step log holding `log` in `dir`, with both lists.
    fn files(dir: &Path, log: &str) -> (PathBuf, FuzzReportArgs) {
        let step = dir.join("step.log");
        fs::write(&step, log).unwrap();
        let args = FuzzReportArgs {
            logs: vec![],
            step_log: Some(step.clone()),
            not_fuzzed: Some(dir.join("not-fuzzed.txt")),
            doubtful: Some(dir.join("doubtful.txt")),
            previous: vec![],
        };
        (step, args)
    }

    #[test]
    fn both_lists_are_written_even_when_empty() {
        let dir = tempfile::tempdir().unwrap();
        let (step, args) = files(dir.path(), &healthy("a"));
        report_on(&step, &args, &names(&["a"])).unwrap();
        for list in ["not-fuzzed.txt", "doubtful.txt"] {
            assert_eq!(fs::read_to_string(dir.path().join(list)).unwrap(), "");
        }
        report_on(&step, &args, &names(&["a", "b", "c"])).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("not-fuzzed.txt")).unwrap(),
            "b was never started\nc was never started\n"
        );
    }

    #[test]
    fn a_log_with_no_target_or_that_cannot_be_read_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        for log in ["", "garbage\n", "::group::fuzz zzz (5 min)\n::endgroup::\n"] {
            let (step, args) = files(dir.path(), log);
            assert!(report_on(&step, &args, &names(&["a"])).is_err(), "{log:?}");
            assert!(!dir.path().join("doubtful.txt").exists());
        }
        let (_, args) = files(dir.path(), &healthy("a"));
        assert!(report_on(&dir.path().join("none"), &args, &names(&["a"])).is_err());
    }

    #[test]
    fn a_list_that_cannot_be_written_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let (step, mut args) = files(dir.path(), &healthy("a"));
        args.doubtful = Some(dir.path().to_path_buf());
        assert!(report_on(&step, &args, &names(&["a"])).is_err());
    }
}
