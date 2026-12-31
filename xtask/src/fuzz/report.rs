// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask fuzz-report`: summarise downloaded nightly fuzz logs.
//!
//! The nightly workflow's log (`gh run view <id> --log`) holds everything
//! needed to tune `fuzz/nightly-plan.txt`: how long each target really ran,
//! how its coverage grew, how long the corpus took to pull, build and push.
//! This module reads such logs and prints a markdown table per run. It never
//! touches the network: downloading the log is the caller's job.
//!
//! Every log line is `<job>\t<step>\t<timestamp> <text>`, with ANSI colour
//! codes in the text. A target is the span from `##[group]fuzz <t> (<N> min)`
//! to `##[endgroup]`; libFuzzer's fork mode prints a `#<execs>: cov: ...
//! time: <T>s` line per finished job. The pull and push steps run from their
//! `##[group]Run ...` line to the next group line.
//!
//! In libFuzzer's fork mode one process runs the whole corpus once before any
//! job starts, and each job then takes a small sample of it, so more jobs do
//! not shorten loading. A target's loading time is the time to its "starting to
//! fuzz in" line, or to its first stats line when the log has no such line, and
//! the report says which. A target is named, once for each log, when:
//!
//! * it has no stats line: it finished no job, and nothing shows that it fuzzed;
//! * its last stats line counts no execution: every fork job died, and it was
//!   not fuzzed;
//! * its last stats line is before three quarters of the planned time (the
//!   minutes in the group header, which the workflow has already scaled): it
//!   ended early;
//! * otherwise, it loaded for more than half of the run, taken as the longer of
//!   the planned time and the last stats line's time.
//!
//! A target the job never started has no group in the log, so a single log does
//! not name it.
//!
//! Given several logs, each target's coverage right after loading (the `cov`
//! of its first stats line, printed when the first fork job ends) is compared
//! with that of the log given before, and a fall of more than a tenth is
//! flagged: a pulled corpus that no longer reaches the code it did. A target
//! that had the figure and now prints none, or is not in the newer log at all,
//! is named too.
//!
//! All of these are text in the report and do not change the exit code.
//!
//! `--step-log` judges a run that is still going, from the fuzz step's own
//! output: see `step_log`.
//!
//! All arithmetic is integer: durations are whole seconds, shares are whole
//! percents and exec/s is total executions over the last reported time.

mod step_log;

use std::{fmt::Write as _, fs, path::PathBuf};

use clap::Args;
use color_eyre::{eyre::Context, Result};

/// Arguments of `cargo xtask fuzz-report`.
#[derive(Clone, Debug, Args)]
pub struct FuzzReportArgs {
    /// Nightly logs (`gh run view <id> --log` output), oldest first.
    #[arg(required_unless_present = "step_log", value_name = "LOG")]
    pub logs: Vec<PathBuf>,

    /// The fuzz step's own output, to judge the run it belongs to.
    #[arg(long, value_name = "FILE", conflicts_with = "logs")]
    pub step_log: Option<PathBuf>,

    /// Write one line here for each target that was not fuzzed.
    #[arg(
        long,
        value_name = "FILE",
        requires = "step_log",
        conflicts_with = "logs"
    )]
    pub not_fuzzed: Option<PathBuf>,

    /// Write one line here for each target whose fuzzing is in doubt.
    #[arg(
        long,
        value_name = "FILE",
        requires = "step_log",
        conflicts_with = "logs"
    )]
    pub doubtful: Option<PathBuf>,

    /// An earlier run's downloaded log, to compare coverage with; repeatable.
    #[arg(
        long,
        value_name = "FILE",
        requires = "step_log",
        conflicts_with = "logs"
    )]
    pub previous: Vec<PathBuf>,
}

/// One `#<execs>: cov: ... time: <T>s` line of a fork-mode run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stat {
    execs: u64,
    cov: u64,
    ft: u64,
    time: u64,
}

/// One `fuzz <target> (<N> min)` group.
#[derive(Debug, Default, PartialEq, Eq)]
struct Target {
    name: String,
    planned_min: u64,
    /// Seconds from the group start to the start of fuzzing: the build.
    build: Option<u64>,
    /// Seconds from the start of fuzzing to the end of the group.
    actual: Option<u64>,
    /// Seconds from the start of fuzzing until libFuzzer has loaded the
    /// corpus and starts its workers.
    load: Option<u64>,
    stats: Vec<Stat>,
    findings: Option<u64>,
    fuzz_start: Option<u64>,
    group_start: u64,
}

/// The push step's minimisation of one target's corpus.
#[derive(Debug, PartialEq, Eq)]
struct Minimised {
    name: String,
    before: u64,
    after: Option<u64>,
}

/// Everything read from one log.
#[derive(Debug, Default, PartialEq, Eq)]
struct Run {
    name: String,
    date: String,
    started: Option<u64>,
    ended: Option<u64>,
    scale: Option<u64>,
    pull: Option<u64>,
    push: Option<u64>,
    targets: Vec<Target>,
    minimised: Vec<Minimised>,
}

/// Which part of the log the parser is inside.
#[derive(Clone, Copy)]
enum Section {
    Outside,
    Pull(u64),
    Push(u64),
    Target,
}

/// `cargo xtask fuzz-report <log>...`, or `--step-log <file>`.
pub fn fuzz_report(args: &FuzzReportArgs) -> Result<()> {
    if let Some(path) = &args.step_log {
        return step_log::report(path, args);
    }
    let mut runs = Vec::new();
    for path in &args.logs {
        let bytes =
            fs::read(path).wrap_err_with(|| format!("failed to read {}", path.display()))?;
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        runs.push(parse_run(&name, &String::from_utf8_lossy(&bytes)));
    }
    print!("{}", render_report(&runs));
    Ok(())
}

/// Every run's markdown, each followed by its targets that finished no job,
/// ended early or mostly loaded, and the falls in coverage since the run
/// before it.
fn render_report(runs: &[Run]) -> String {
    let mut out = String::new();
    let mut previous: Option<&Run> = None;
    for run in runs {
        out.push_str(&render_run(run));
        out.push_str(&time_flags(run));
        if let Some(previous) = previous {
            out.push_str(&coverage_falls(previous, run));
        }
        out.push('\n');
        previous = Some(run);
    }
    out
}

/// How long a target took to load its corpus, and how the log shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Loading {
    /// To libFuzzer's "starting to fuzz in" line.
    Timed(u64),
    /// To the first stats line, which also waits for a job to finish.
    ToFirstStats(u64),
}

impl Loading {
    /// The loading of `target`, whose first stats line is `first`.
    fn of(target: &Target, first: &Stat) -> Self {
        target
            .load
            .map_or(Self::ToFirstStats(first.time), Self::Timed)
    }

    const fn secs(self) -> u64 {
        match self {
            Self::Timed(secs) | Self::ToFirstStats(secs) => secs,
        }
    }

    fn phrase(self) -> String {
        match self {
            Self::Timed(secs) => format!("loaded for {secs} s"),
            Self::ToFirstStats(secs) => format!("printed its first stats line after {secs} s"),
        }
    }
}

/// What is wrong with the time a target had.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimeFlag {
    /// No stats line: it finished no job.
    NoJob,
    /// Stats lines that count no execution, the last of them at `time`.
    NoExecutions { time: u64 },
    /// Its last stats line is well short of the planned time.
    EndedEarly {
        last: Stat,
        loading: Loading,
        planned: u64,
    },
    /// Loading took more than half of the run.
    MostlyLoading {
        loading: Loading,
        total: u64,
        after: u64,
    },
}

impl TimeFlag {
    /// The one flag of `target`, or `None` when its time was well spent.
    fn of(target: &Target) -> Option<Self> {
        let Some((first, &last)) = target.stats.first().zip(target.stats.last()) else {
            return Some(Self::NoJob);
        };
        if last.execs == 0 {
            return Some(Self::NoExecutions { time: last.time });
        }
        let loading = Loading::of(target, first);
        let planned = target.planned_min.saturating_mul(60);
        if last.time.saturating_mul(4) < planned.saturating_mul(3) {
            return Some(Self::EndedEarly {
                last,
                loading,
                planned,
            });
        }
        let total = last.time.max(planned);
        if loading.secs().saturating_mul(2) <= total {
            return None;
        }
        // Loading runs no job, so every execution counted is after it. A first
        // stats line already counts the executions of the job that printed it.
        let after = match loading {
            Loading::Timed(_) => last.execs,
            Loading::ToFirstStats(_) => last.execs.saturating_sub(first.execs),
        };
        Some(Self::MostlyLoading {
            loading,
            total,
            after,
        })
    }

    /// What to say of a target that was not fuzzed at all, if that is the flag.
    const fn not_fuzzed(self) -> Option<&'static str> {
        match self {
            Self::NoJob => Some("finished no job"),
            Self::NoExecutions { .. } => Some("executed nothing"),
            Self::EndedEarly { .. } | Self::MostlyLoading { .. } => None,
        }
    }
}

/// `<log> (<date>)`, or the log's name alone when it has no date.
fn place(run: &Run) -> String {
    if run.date.is_empty() {
        run.name.clone()
    } else {
        format!("{} ({})", run.name, run.date)
    }
}

/// A line for every target of `run` that finished no job or executed nothing,
/// that ended well before its planned time, or else that spent more than half of its run loading.
fn time_flags(run: &Run) -> String {
    let mut out = String::new();
    let place = place(run);
    for target in &run.targets {
        let name = &target.name;
        let _ = match TimeFlag::of(target) {
            None => Ok(()),
            Some(TimeFlag::NoJob) => writeln!(
                out,
                "\n**No stats line:** `{name}` in {place} finished no job, so nothing shows that \
                 it fuzzed.",
            ),
            Some(TimeFlag::NoExecutions { time }) => writeln!(
                out,
                "\n**Executed nothing:** `{name}` in {place} counted no execution up to its last \
                 stats line at {time} s, so it was not fuzzed.",
            ),
            Some(TimeFlag::EndedEarly {
                last,
                loading,
                planned,
            }) => writeln!(
                out,
                "\n**Ended early:** `{name}` in {place} printed its last stats line at {} s of the \
                 {planned} s planned, with {} executions; it {}.",
                last.time,
                last.execs,
                loading.phrase(),
            ),
            Some(TimeFlag::MostlyLoading {
                loading,
                total,
                after,
            }) => writeln!(
                out,
                "\n**Mostly loading:** `{name}` in {place} {} of {total} s, with {after} \
                 executions after it.",
                loading.phrase(),
            ),
        };
    }
    out
}

/// The `cov` of the first stats line of target `name` in `run`.
fn loaded_cov(run: &Run, name: &str) -> Option<u64> {
    let target = run.targets.iter().find(|target| target.name == name)?;
    target.stats.first().map(|stat| stat.cov)
}

/// Whether `now` is more than a tenth below `before`.
const fn lost_more_than_a_tenth(before: u64, now: u64) -> bool {
    before.saturating_sub(now).saturating_mul(10) > before
}

/// A line for every target of `run` whose coverage after loading is more than
/// a tenth below what it was in `previous`, or that had the figure there and
/// has none in `run`; then one for every target with the figure in `previous`
/// that `run` does not hold at all. A target without the figure in `previous`
/// is left out.
fn coverage_falls(previous: &Run, run: &Run) -> String {
    let mut out = String::new();
    let (then, here) = (place(previous), place(run));
    for target in &run.targets {
        let Some(before) = loaded_cov(previous, &target.name) else {
            continue;
        };
        let Some(now) = loaded_cov(run, &target.name) else {
            let _ = writeln!(
                out,
                "\n**No coverage figure:** `{}` loaded with cov {before} in {then} and printed \
                 none in {here}.",
                target.name,
            );
            continue;
        };
        if lost_more_than_a_tenth(before, now) {
            let _ = writeln!(
                out,
                "\n**Coverage fell:** `{}` loaded with cov {before} in {then} and {now} in \
                 {here}, more than a tenth less.",
                target.name,
            );
        }
    }
    // Removed or renamed, or the run stopped before it: not a crash by itself.
    for target in &previous.targets {
        if run.targets.iter().any(|now| now.name == target.name) {
            continue;
        }
        if let Some(before) = loaded_cov(previous, &target.name) {
            let _ = writeln!(
                out,
                "\nNot in {here}: `{}`, which loaded with cov {before} in {then}.",
                target.name,
            );
        }
    }
    out
}

/// Remove ANSI colour sequences: `ESC [ ... <letter>`, and the same written
/// out as the three characters `^[[` that `gh run view --log` leaves in place
/// of the ESC byte.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let introducer = if c == '\u{1b}' {
            Some(1)
        } else if rest.starts_with("^[[") {
            Some(3)
        } else {
            None
        };
        if let Some(len) = introducer {
            let body = rest.get(len..).unwrap_or_default();
            let end = body
                .find(|ch: char| ch.is_ascii_alphabetic())
                .map_or(body.len(), |at| at + 1);
            rest = body.get(end..).unwrap_or_default();
        } else {
            out.push(c);
            rest = rest.get(c.len_utf8()..).unwrap_or_default();
        }
    }
    out
}

/// Seconds since the Unix epoch of `YYYY-MM-DDTHH:MM:SS...`; fractions ignored.
fn timestamp_secs(ts: &str) -> Option<u64> {
    let field = |from: usize, to: usize| -> Option<i64> { ts.get(from..to)?.parse().ok() };
    let (year, month, day) = (field(0, 4)?, field(5, 7)?, field(8, 10)?);
    let (hour, minute, second) = (field(11, 13)?, field(14, 16)?, field(17, 19)?);
    // Days from civil (proleptic Gregorian), after H. Hinnant.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    u64::try_from(days * 86_400 + hour * 3_600 + minute * 60 + second).ok()
}

/// Split a log line into its time and its ANSI-free text.
fn parse_line(raw: &str) -> Option<(u64, String, &str)> {
    let rest = raw.splitn(3, '\t').nth(2)?.trim_start_matches('\u{feff}');
    let (ts, text) = rest.split_once(' ').unwrap_or((rest, ""));
    Some((timestamp_secs(ts)?, strip_ansi(text), ts))
}

/// The number that follows `key` in `text`, if any.
fn number_after(text: &str, key: &str) -> Option<u64> {
    let tail = text.split_once(key)?.1.trim_start();
    tail.split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// A fork-mode stats line: `#<execs>: cov: C ft: F corp: N exec/s: E ... time: Ts`.
fn parse_stat(text: &str) -> Option<Stat> {
    let execs = text.strip_prefix('#')?.split(':').next()?.parse().ok()?;
    Some(Stat {
        execs,
        cov: number_after(text, " cov: ")?,
        ft: number_after(text, " ft: ")?,
        time: number_after(text, " time: ")?,
    })
}

/// Whether `name` may be a target's: lower-case letters, digits and
/// underscores. A name is printed into the report and the lists, so nothing else
/// is taken from a log.
fn is_target_name(name: &str) -> bool {
    let allowed = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_';
    !name.is_empty() && name.bytes().all(allowed)
}

/// `fuzz <name> (<N> min)` after the group marker. A name that is not
/// [`is_target_name`] makes this no target group.
fn parse_group_header(header: &str) -> Option<(String, u64)> {
    let rest = header.strip_prefix("fuzz ")?;
    let (name, tail) = rest.split_once(" (")?;
    if !is_target_name(name) {
        return None;
    }
    Some((name.to_owned(), number_after(tail, "")?))
}

/// The findings count a `` `<target>`: ... `` summary line reports.
fn parse_findings(text: &str, target: &str) -> Option<u64> {
    let tail = text.split_once(&format!("`{target}`: "))?.1;
    if tail.starts_with("no new findings") {
        Some(0)
    } else if tail.contains("new finding(s)") {
        number_after(tail, "")
    } else {
        None
    }
}

/// The corpus step a line of a `Run` group names: the echoed script (or the
/// single-line group header of an older log) holds the command itself.
fn corpus_step(text: &str, start: u64) -> Option<Section> {
    if text.contains("cargo xtask fuzz-corpus pull") {
        Some(Section::Pull(start))
    } else if text.contains("cargo xtask fuzz-corpus push") {
        Some(Section::Push(start))
    } else {
        None
    }
}

/// Read one log.
fn parse_run(name: &str, log: &str) -> Run {
    let mut run = Run {
        name: name.to_owned(),
        ..Run::default()
    };
    let mut section = Section::Outside;
    // Start of the `Run` group being read, while it is open: its script says
    // which step it is, and a step's time runs to the next group.
    let mut run_group: Option<u64> = None;
    let mut last_secs = 0;
    for raw in log.lines() {
        let Some((secs, text, ts)) = parse_line(raw) else {
            continue;
        };
        if run.started.is_none() {
            run.started = Some(secs);
            ts.get(..10).unwrap_or_default().clone_into(&mut run.date);
        }
        last_secs = secs;
        if let Some(header) = text.strip_prefix("##[group]") {
            match section {
                Section::Pull(start) => run.pull = Some(secs.saturating_sub(start)),
                Section::Push(start) => run.push = Some(secs.saturating_sub(start)),
                Section::Outside | Section::Target => {}
            }
            run_group = header.starts_with("Run ").then_some(secs);
            section = if let Some(step) = corpus_step(header, secs) {
                step
            } else if let Some((name, planned_min)) = parse_group_header(header) {
                run.targets.push(Target {
                    name,
                    planned_min,
                    group_start: secs,
                    ..Target::default()
                });
                Section::Target
            } else {
                Section::Outside
            };
        } else if text == "##[endgroup]" {
            run_group = None;
            if let (Section::Target, Some(target)) = (section, run.targets.last_mut()) {
                target.actual = Some(secs.saturating_sub(target.fuzz_start.unwrap_or(secs)));
                section = Section::Outside;
            }
        } else if let Some(scale) = text.trim().strip_prefix("SCALE: ") {
            run.scale = scale.parse().ok();
        } else if let Some(entry) = text.split_once("minimising corpus of `") {
            let name = entry.1.split('`').next().unwrap_or_default();
            run.minimised.push(Minimised {
                name: name.to_owned(),
                before: number_after(entry.1, "(").unwrap_or(0),
                after: None,
            });
        } else if text.starts_with("MERGE-OUTER: ") && text.contains(" new files with ") {
            if let Some(entry) = run.minimised.last_mut() {
                entry.after = number_after(&text, "MERGE-OUTER: ");
            }
        } else if let (Section::Target, Some(target)) = (section, run.targets.last_mut()) {
            read_target_line(target, secs, &text);
        } else if let Some(step) = run_group.and_then(|start| corpus_step(&text, start)) {
            section = step;
        }
    }
    run.ended = Some(last_secs);
    if let Section::Pull(start) = section {
        run.pull = Some(last_secs.saturating_sub(start));
    } else if let Section::Push(start) = section {
        run.push = Some(last_secs.saturating_sub(start));
    }
    run
}

/// One line inside a target's group.
fn read_target_line(target: &mut Target, secs: u64, text: &str) {
    if text.contains(&format!("fuzzing `{}` for ", target.name)) {
        target.fuzz_start = Some(secs);
        target.build = Some(secs.saturating_sub(target.group_start));
    } else if text.contains("starting to fuzz in") {
        target.load = target.fuzz_start.map(|start| secs.saturating_sub(start));
    } else if let Some(stat) = parse_stat(text) {
        target.stats.push(stat);
    } else if let Some(count) = parse_findings(text, &target.name) {
        target.findings = Some(count);
    }
}

/// Seconds as minutes, rounded to one decimal.
fn minutes(secs: u64) -> String {
    let tenths = (secs * 10 + 30) / 60;
    format!("{}.{}", tenths / 10, tenths % 10)
}

/// The share of the growth of `value` that fell in the last quarter of the run.
fn last_quarter(stats: &[Stat], value: fn(&Stat) -> u64) -> Option<u64> {
    let (first, last) = (stats.first()?, stats.last()?);
    let total = value(last).saturating_sub(value(first));
    if total == 0 {
        return None;
    }
    let threshold = last.time * 3 / 4;
    let base = stats
        .iter()
        .rev()
        .find(|stat| stat.time <= threshold)
        .unwrap_or(first);
    Some(value(last).saturating_sub(value(base)) * 100 / total)
}

/// `a→b` of a counter, or `-` without data.
fn span(stats: &[Stat], value: fn(&Stat) -> u64) -> String {
    stats.first().zip(stats.last()).map_or_else(
        || "-".to_owned(),
        |(first, last)| format!("{}→{}", value(first), value(last)),
    )
}

/// A whole-number cell, or `-`.
fn cell(value: Option<u64>) -> String {
    value.map_or_else(|| "-".to_owned(), |v| v.to_string())
}

/// The table of a run's targets, one row each.
fn render_table(run: &Run) -> String {
    let mut out = String::from(
        "| target | plan min | actual min | build min | cov | ft | last ¼ cov % | last ¼ ft % \
         | exec/s | corpus before→after | findings |\n\
         | --- | ---: | ---: | ---: | --- | --- | ---: | ---: | ---: | --- | ---: |\n",
    );
    for target in &run.targets {
        let corpus = run
            .minimised
            .iter()
            .find(|entry| entry.name == target.name)
            .map_or_else(
                || "-".to_owned(),
                |entry| format!("{}→{}", entry.before, cell(entry.after)),
            );
        let exec_rate = target
            .stats
            .last()
            .filter(|stat| stat.time > 0)
            .map(|stat| stat.execs / stat.time);
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            target.name,
            target.planned_min,
            target.actual.map_or_else(|| "-".to_owned(), minutes),
            target.build.map_or_else(|| "-".to_owned(), minutes),
            span(&target.stats, |s| s.cov),
            span(&target.stats, |s| s.ft),
            cell(last_quarter(&target.stats, |s| s.cov)),
            cell(last_quarter(&target.stats, |s| s.ft)),
            cell(exec_rate),
            corpus,
            cell(target.findings),
        );
    }
    out
}

/// Print one run as markdown.
fn render_run(run: &Run) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "## {}\n", place(run));
    let _ = writeln!(
        out,
        "Scale {}%, {} targets.\n",
        cell(run.scale),
        run.targets.len()
    );
    out.push_str(&render_table(run));
    let total =
        |field: fn(&Target) -> Option<u64>| -> u64 { run.targets.iter().filter_map(field).sum() };
    let wall = run
        .ended
        .unwrap_or(0)
        .saturating_sub(run.started.unwrap_or(0));
    let _ = write!(
        out,
        "\nOutside fuzzing: pull {} min, builds {} min, corpus load {} min, push {} min. \
         Fuzzing {} min of {} min wall.\n",
        run.pull.map_or_else(|| "-".to_owned(), minutes),
        minutes(total(|t| t.build)),
        minutes(total(|t| t.load)),
        run.push.map_or_else(|| "-".to_owned(), minutes),
        minutes(total(|t| t.actual)),
        minutes(wall),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trimmed nightly log: pull, three targets, push with minimisation.
    const FIXTURE: &str = include_str!("testdata/nightly-run.txt");

    fn target<'a>(run: &'a Run, name: &str) -> &'a Target {
        run.targets.iter().find(|t| t.name == name).unwrap()
    }

    #[test]
    fn a_normal_run_reports_every_figure() {
        let run = parse_run("fixture.log", FIXTURE);
        assert_eq!(run.date, "2026-12-11");
        assert_eq!(run.scale, Some(100));
        assert_eq!(run.targets.len(), 3);
        // Pull step 01:00:37 -> 01:01:01; push step 04:37:55 -> 04:46:41.
        assert_eq!(run.pull, Some(24));
        assert_eq!(run.push, Some(526));
        assert_eq!(minutes(526), "8.8");

        let state = target(&run, "terminal_state");
        assert_eq!(state.planned_min, 50);
        assert_eq!(state.build, Some(26));
        assert_eq!(state.actual, Some(3026));
        assert_eq!(span(&state.stats, |s| s.cov), "20225→21255");
        assert_eq!(span(&state.stats, |s| s.ft), "105537→124387");
        // 1,155,776 executions over 3,022 s.
        let last = state.stats.last().unwrap();
        assert_eq!(last.execs / last.time, 382);
        // Of the 1,030 new edges, 78 came after 75% of the time.
        assert_eq!(last_quarter(&state.stats, |s| s.cov), Some(7));
        assert_eq!(state.findings, Some(0));

        let minimised = run
            .minimised
            .iter()
            .find(|m| m.name == "terminal_state")
            .unwrap();
        assert_eq!((minimised.before, minimised.after), (15049, Some(12605)));
    }

    #[test]
    fn the_rendered_table_has_one_row_per_target_and_the_overhead_line() {
        let text = render_run(&parse_run("fixture.log", FIXTURE));
        assert!(text.contains("| terminal_state | 50 | "), "{text}");
        assert!(
            text.contains("| 20225→21255 | 105537→124387 | 7 | "),
            "{text}"
        );
        assert!(text.contains("| 382 | 15049→12605 | 0 |"), "{text}");
        assert!(text.contains("push 8.8 min"), "{text}");
        assert!(text.contains("corpus load "), "{text}");
        // Header, separator and one row per target.
        assert_eq!(text.lines().filter(|l| l.starts_with("| ")).count(), 2 + 3);
    }

    #[test]
    fn a_target_without_stats_lines_prints_dashes() {
        let log = FIXTURE
            .lines()
            .filter(|line| !(line.contains('#') && line.contains(": cov: ")))
            .collect::<Vec<_>>()
            .join("\n");
        let run = parse_run("no-stats.log", &log);
        let base64 = target(&run, "base64");
        assert_eq!(base64.stats.len(), 0);
        assert_eq!(base64.findings, Some(0));
        let text = render_run(&run);
        assert!(
            text.contains("| base64 | 5 | 5.1 | 0.4 | - | - | - | - | - | 109→109 | 0 |"),
            "{text}"
        );
    }

    /// A log line in the shape `gh run view --log` writes.
    fn log_line(time: &str, text: &str) -> String {
        format!("Fuzz all targets\tUNKNOWN STEP\t2026-12-13T{time}Z {text}\n")
    }

    #[test]
    fn corpus_steps_are_found_by_their_script_when_the_header_is_generic() {
        // The newer workflow opens every multi-line step as `Run set -euo
        // pipefail`; the command is among the echoed script lines.
        let log: String = [
            ("01:00:00.0", "##[group]Run set -euo pipefail"),
            ("01:00:00.0", "^[[36;1mset -euo pipefail^[[0m"),
            (
                "01:00:00.0",
                "^[[36;1mnix develop .#fuzz --command cargo xtask fuzz-corpus pull^[[0m",
            ),
            ("01:00:00.0", "##[endgroup]"),
            ("01:00:30.0", "^[[32m INFO^[[0m cloned the corpus repository"),
            ("01:00:31.0", "##[group]Run set -euo pipefail"),
            ("01:00:31.0", "^[[36;1mfor target in a b c; do^[[0m"),
            ("01:00:31.0", "##[endgroup]"),
            ("01:10:00.0", "##[group]Run set -euo pipefail"),
            (
                "01:10:00.0",
                "^[[36;1mnix develop .#fuzz --command cargo xtask fuzz-corpus push --sandbox none^[[0m",
            ),
            ("01:10:00.0", "##[endgroup]"),
            ("01:15:30.0", "MERGE-OUTER: 9 new files with 1 new features added"),
            ("01:19:00.0", "##[group]Run actions/upload-artifact@v4"),
        ]
        .iter()
        .map(|(time, text)| log_line(time, text))
        .collect();
        let run = parse_run("generic.log", &log);
        assert_eq!(run.pull, Some(31), "pull runs to the next group");
        assert_eq!(run.push, Some(9 * 60), "push runs to the next group");
        assert_eq!(run.targets.len(), 0);
    }

    #[test]
    fn a_fuzz_step_script_that_names_no_corpus_command_is_not_a_corpus_step() {
        let log: String = [
            ("01:00:00.0", "##[group]Run set -euo pipefail"),
            (
                "01:00:00.0",
                "^[[36;1m# corpus: see fuzz-corpus in the README^[[0m",
            ),
            ("01:00:00.0", "##[endgroup]"),
            ("01:05:00.0", "##[group]Run other"),
        ]
        .iter()
        .map(|(time, text)| log_line(time, text))
        .collect();
        let run = parse_run("other.log", &log);
        assert_eq!((run.pull, run.push), (None, None));
    }

    #[test]
    fn a_scaled_run_reports_its_scale_and_shorter_plan() {
        let log = FIXTURE
            .replace("SCALE: 100", "SCALE: 40")
            .replace("fuzz base64 (5 min)", "fuzz base64 (2 min)");
        let run = parse_run("late.log", &log);
        assert_eq!(run.scale, Some(40));
        assert_eq!(target(&run, "base64").planned_min, 2);
        assert!(render_run(&run).contains("Scale 40%"));
    }

    #[test]
    fn colour_codes_are_ignored_and_a_findings_count_is_read() {
        assert_eq!(strip_ansi("\u{1b}[32m INFO\u{1b}[0m x"), " INFO x");
        assert_eq!(strip_ansi("^[[32m INFO^[[0m ^[[2mx^[[0m"), " INFO x");
        assert_eq!(strip_ansi("a^[b [c]"), "a^[b [c]");
        // The fixture is as `gh` writes it, with the caret form; a log with
        // real ESC bytes must read the same.
        assert!(FIXTURE.contains("^[[32m"));
        let escaped = FIXTURE.replace("^[[", "\u{1b}[");
        assert_eq!(
            parse_run("a", FIXTURE).targets,
            parse_run("a", &escaped).targets
        );
        let log = FIXTURE.replace(
            "`terminal_state`: no new findings in",
            "`terminal_state`: 3 new finding(s) (crash: 3) in",
        );
        let run = parse_run("findings.log", &log);
        assert_eq!(target(&run, "terminal_state").findings, Some(3));
    }

    #[test]
    fn timestamps_cross_midnight_and_month_ends() {
        let before = timestamp_secs("2026-12-31T23:59:59.9Z").unwrap();
        assert_eq!(timestamp_secs("2027-01-01T00:00:01.0Z"), Some(before + 2));
        let feb = timestamp_secs("2028-02-28T12:00:00Z").unwrap();
        assert_eq!(
            timestamp_secs("2028-03-01T12:00:00Z"),
            Some(feb + 2 * 86_400)
        );
        assert_eq!(timestamp_secs("not a time"), None);
    }

    /// A run named `name` whose targets loaded with the given coverage; `None`
    /// is a target that printed no stats line.
    fn run_loading(name: &str, targets: &[(&str, Option<u64>)]) -> Run {
        Run {
            name: name.to_owned(),
            date: "2026-01-01".to_owned(),
            targets: targets
                .iter()
                .map(|(target, cov)| Target {
                    name: (*target).to_owned(),
                    stats: cov
                        .iter()
                        .flat_map(|cov| {
                            // A later, higher figure must not be the one read.
                            [*cov, cov + 10_000].map(|cov| Stat {
                                execs: 1,
                                cov,
                                ft: 1,
                                time: 1,
                            })
                        })
                        .collect(),
                    ..Target::default()
                })
                .collect(),
            ..Run::default()
        }
    }

    #[test]
    fn a_fall_of_more_than_a_tenth_is_flagged_with_both_figures_and_runs() {
        let before = run_loading("old.log", &[("t", Some(1000))]);
        let after = run_loading("new.log", &[("t", Some(899))]);

        let text = coverage_falls(&before, &after);

        assert!(
            text.contains(
                "`t` loaded with cov 1000 in old.log (2026-01-01) and 899 in new.log \
                 (2026-01-01)"
            ),
            "{text}"
        );
    }

    #[test]
    fn a_fall_of_a_tenth_or_less_or_a_rise_is_not_flagged() {
        let before = run_loading("old.log", &[("t", Some(1000))]);
        for now in [900, 901, 1000, 2000] {
            let after = run_loading("new.log", &[("t", Some(now))]);
            assert_eq!(coverage_falls(&before, &after), "", "{now}");
        }
    }

    #[test]
    fn a_target_without_a_figure_before_is_not_compared() {
        let full = run_loading("a.log", &[("t", Some(1000))]);
        let silent = run_loading("b.log", &[("t", None)]);
        assert_eq!(coverage_falls(&silent, &full), "");
        assert_eq!(coverage_falls(&silent, &silent), "");
    }

    #[test]
    fn a_target_that_printed_a_figure_before_and_none_now_is_named() {
        let before = run_loading("old.log", &[("t", Some(1000))]);
        let after = run_loading("new.log", &[("t", None)]);

        assert_eq!(
            coverage_falls(&before, &after),
            "\n**No coverage figure:** `t` loaded with cov 1000 in old.log (2026-01-01) and \
             printed none in new.log (2026-01-01).\n"
        );
    }

    #[test]
    fn a_target_missing_from_the_newer_run_is_named_and_not_called_a_fall() {
        let before = run_loading("old.log", &[("t", Some(1000)), ("silent", None)]);
        let after = run_loading("new.log", &[("u", Some(1))]);

        assert_eq!(
            coverage_falls(&before, &after),
            "\nNot in new.log (2026-01-01): `t`, which loaded with cov 1000 in old.log \
             (2026-01-01).\n"
        );
    }

    #[test]
    fn each_log_is_compared_with_the_one_given_before_it() {
        let runs = [
            run_loading("first.log", &[("t", Some(1000))]),
            run_loading("second.log", &[("t", Some(500))]),
            run_loading("third.log", &[("t", Some(490))]),
        ];

        let text = render_report(&runs);

        assert_eq!(text.matches("**Coverage fell:**").count(), 1, "{text}");
        let fall = text.find("**Coverage fell:**").unwrap();
        assert!(fall > text.find("## second.log").unwrap(), "{text}");
        assert!(fall < text.find("## third.log").unwrap(), "{text}");
        // One log alone has nothing to be compared with.
        assert!(!render_report(&runs[1..2]).contains("Coverage fell"));
    }

    #[test]
    fn growth_share_handles_flat_runs() {
        let flat = [
            Stat {
                execs: 1,
                cov: 5,
                ft: 9,
                time: 1,
            },
            Stat {
                execs: 9,
                cov: 5,
                ft: 9,
                time: 100,
            },
        ];
        assert_eq!(last_quarter(&flat, |s| s.cov), None);
        assert_eq!(last_quarter(&[], |s| s.cov), None);
        assert_eq!(span(&[], |s| s.cov), "-");
    }

    /// One target's group: planned for `planned` minutes, with its "starting
    /// to fuzz in" line `load` seconds after it started when given, and stats
    /// lines of the given execution counts and times.
    fn one_target(planned: u64, load: Option<u64>, stats: &[(u64, u64)]) -> Run {
        let header = format!("##[group]fuzz consumer_work ({planned} min)");
        let mut log = log_line("01:00:00.0", &header);
        if let Some(load) = load {
            log.push_str(&log_line("01:00:00.0", "fuzzing `consumer_work` for 240s"));
            log.push_str(&log_line(
                &format!("01:{:02}:{:02}.0", load / 60, load % 60),
                "INFO: -fork=8: 3323 seed inputs, starting to fuzz in /tmp/x",
            ));
        }
        for (execs, time) in stats {
            log.push_str(&log_line(
                "01:30:00.0",
                &format!(
                    "#{execs}: cov: 25723 ft: 102552 corp: 3323 exec/s: 13 \
                     oom/timeout/crash: 0/0/0 time: {time}s job: 2 dft_time: 0"
                ),
            ));
        }
        log.push_str(&log_line("01:30:01.0", "##[endgroup]"));
        parse_run("night.log", &log)
    }

    fn mostly(figures: &str) -> String {
        format!(
            "\n**Mostly loading:** `consumer_work` in night.log (2026-12-13) {figures} executions \
             after it.\n"
        )
    }

    fn early(figures: &str) -> String {
        format!(
            "\n**Ended early:** `consumer_work` in night.log (2026-12-13) printed its last stats \
             line at {figures}.\n"
        )
    }

    #[test]
    fn a_run_that_loaded_for_most_of_its_time_is_named() {
        let run = one_target(4, None, &[(80, 224), (423, 227), (1164, 241)]);
        assert_eq!(
            time_flags(&run),
            mostly("printed its first stats line after 224 s of 241 s, with 1084")
        );
        // Named in the report of one log, with nothing to compare it with.
        assert!(render_report(&[run]).contains("**Mostly loading:**"));
        assert_eq!(
            time_flags(&one_target(4, None, &[(75, 286)])),
            mostly("printed its first stats line after 286 s of 286 s, with 0")
        );
    }

    #[test]
    fn the_loading_time_is_taken_from_its_own_line_when_there_is_one() {
        let run = one_target(4, Some(200), &[(80, 224), (1164, 241)]);
        assert_eq!(
            time_flags(&run),
            mostly("loaded for 200 s of 241 s, with 1164")
        );
        // A late first stats line after a short load is not loading.
        let run = one_target(4, Some(10), &[(80, 224), (1164, 241)]);
        assert_eq!(time_flags(&run), "");
        // Less than half of the plan, though more than half of the last time.
        let run = one_target(4, Some(100), &[(9, 190)]);
        assert_eq!(time_flags(&run), "");
    }

    #[test]
    fn a_run_that_ended_before_its_plan_is_named_once() {
        let run = one_target(20, None, &[(500, 40), (2_000, 50)]);
        assert_eq!(
            time_flags(&run),
            early(
                "50 s of the 1200 s planned, with 2000 executions; it printed its first stats line \
                 after 40 s"
            )
        );
        // After healthy fuzzing.
        let run = one_target(20, Some(5), &[(100, 7), (90_000, 600)]);
        assert_eq!(
            time_flags(&run),
            early("600 s of the 1200 s planned, with 90000 executions; it loaded for 5 s")
        );
        // Loading for most of what it did run changes nothing.
        let text = time_flags(&one_target(20, Some(700), &[(9, 720)]));
        assert_eq!(text.lines().filter(|line| !line.is_empty()).count(), 1);
        assert!(text.contains("**Ended early:**"), "{text}");
    }

    #[test]
    fn three_quarters_of_the_plan_is_not_early() {
        assert_eq!(time_flags(&one_target(4, None, &[(1, 2), (9, 180)])), "");
        assert!(time_flags(&one_target(4, None, &[(1, 2), (9, 179)])).contains("Ended early"));
    }

    #[test]
    fn half_of_the_run_is_not_more_than_half() {
        assert_eq!(time_flags(&one_target(4, Some(120), &[(9, 240)])), "");
        assert_ne!(time_flags(&one_target(4, Some(121), &[(9, 240)])), "");
        // Half is of the last line's time when that is past the plan.
        assert_eq!(time_flags(&one_target(4, Some(150), &[(9, 300)])), "");
    }

    #[test]
    fn a_healthy_run_is_not_named() {
        let run = one_target(5, None, &[(20_671, 2), (54_351, 3), (36_442_919, 307)]);
        assert_eq!(time_flags(&run), "");
        assert_eq!(time_flags(&parse_run("fixture.log", FIXTURE)), "");
        assert_eq!(time_flags(&one_target(1, None, &[(9, 2), (900, 59)])), "");
    }

    #[test]
    fn a_run_with_no_stats_line_is_named_however_long_it_loaded() {
        for load in [None, Some(3), Some(200)] {
            let run = one_target(4, load, &[]);
            assert_eq!(run.targets.len(), 1);
            assert_eq!(
                time_flags(&run),
                "\n**No stats line:** `consumer_work` in night.log (2026-12-13) finished no job, so \
                 nothing shows that it fuzzed.\n",
                "{load:?}"
            );
        }
    }

    #[test]
    fn a_target_that_executed_nothing_is_named() {
        let run = one_target(20, None, &[(0, 2), (0, 601)]);
        assert_eq!(
            time_flags(&run),
            "\n**Executed nothing:** `consumer_work` in night.log (2026-12-13) counted no \
             execution up to its last stats line at 601 s, so it was not fuzzed.\n"
        );
        assert!(render_report(&[run]).contains("**Executed nothing:**"));
        // One job that ran something is enough.
        assert!(!time_flags(&one_target(4, None, &[(0, 2), (9, 240)])).contains("nothing"));
    }

    /// A target whose name the report does not accept would read as never
    /// started every night.
    #[test]
    fn every_fuzz_target_has_a_name_the_report_accepts() {
        let targets = super::super::FuzzContext::discover().unwrap().targets;
        for name in targets {
            assert!(
                is_target_name(&name) && name.len() <= 64,
                "rename fuzz target `{name}`: `fuzz-report` and the nightly job accept only \
                 lower-case letters, digits and `_`, at most 64 of them"
            );
        }
    }

    #[test]
    fn a_group_header_that_is_not_a_target_name_is_no_target() {
        assert_eq!(
            parse_group_header("fuzz frec_v2 (3 min)"),
            Some(("frec_v2".to_owned(), 3))
        );
        for name in ["`x`", "a`b", "a\u{7}b", "A", "a b", "a-b", ""] {
            assert_eq!(
                parse_group_header(&format!("fuzz {name} (3 min)")),
                None,
                "{name:?}"
            );
        }
    }
}
