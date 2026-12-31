// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask fuzz-triage` -- replay the findings of a fuzz run once, on
//! their own, and write what each one shows.
//!
//! A fork-mode run (`--on-crash keep-going`) finds crashes without keeping the
//! cause. This replays each finding artifact the way `fuzz-replay` runs a
//! regression (one input, no fork, the same limits) and writes, per finding,
//! `<artifacts>/<target>/replay/<name>.log` (the output, capped) and
//! `<artifacts>/<target>/replay/<name>.md` (a markdown fragment stating the
//! outcome and quoting the panic and backtrace).
//!
//! One finding failing never stops the others. The command fails only when the
//! list cannot be read, the artifacts directory is missing, a target does not
//! build or a result cannot be written. The pieces:
//!
//! * [`list`] -- parsing and validating the findings list;
//! * [`outcome`] -- how a replay ended and how that reads;
//! * [`excerpt`] -- cutting the useful part out of untrusted output;
//! * [`paths`] -- hiding the runner's directories in a report;
//! * [`render`] -- the markdown fragment;
//! * [`select`] -- which findings get one of the limited replays;
//! * [`issue_body`] -- the issue body and run-summary text built from the
//!   fragments (`fuzz-issue-body`).

mod excerpt;
mod issue_body;
mod list;
mod outcome;
mod paths;
mod render;
mod select;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use clap::Args;
use color_eyre::{
    eyre::{ensure, Context},
    Result,
};

#[cfg(test)]
pub use self::issue_body::BodyPart;
pub use self::issue_body::{fuzz_issue_body, FuzzIssueBodyArgs};
use self::{
    list::{parse_findings, Finding},
    outcome::{classify_replay, timed_outcome, Outcome},
    paths::{PathRedaction, ARTIFACTS_PLACEHOLDER, CARGO_PLACEHOLDER, TMP_PLACEHOLDER},
    render::{render_fragment, FragmentInput, REPLAY_DIR_NAME},
    select::select_for_replay,
};
use super::{
    args::replay_args,
    artifacts::FindingKind,
    build_targets,
    counted::FuzzBinary,
    exit::run_captured,
    require_tools, resolve_against,
    sandbox::{ensure_inputs_visible, Sandbox},
    worker::log_dir_of,
    FuzzContext,
};

/// How much of a replay's output is kept: its last bytes, where a panic is.
const REPLAY_LOG_LIMIT: usize = 1024 * 1024;

/// The longest a single replay may run before it is killed.
///
/// libFuzzer's own `-timeout` (25 s, `INPUT_TIMEOUT_SECS` in `args.rs`) ends a
/// slow input from inside the process; this is the outer limit for a process
/// that is stuck where that cannot fire. It is twice the inner one plus a
/// margin, so it never ends a replay libFuzzer would have ended itself.
const REPLAY_WALL_LIMIT: Duration = Duration::from_secs(60);

/// The most bytes read from a fork-job log (the worker keeps at most 256 KiB).
const WORKER_LOG_READ_LIMIT: u64 = 1024 * 1024;

/// Arguments of `cargo xtask fuzz-triage`.
#[derive(Clone, Debug, Args)]
pub struct FuzzTriageArgs {
    /// File listing the findings to replay, one `<target>/<name>` per line.
    #[arg(long, value_name = "FILE")]
    pub names: PathBuf,

    /// File listing findings to replay before the others (the ones nobody has
    /// been told about yet), one `<target>/<name>` per line. Within the
    /// findings named here, and within the rest, replays go round-robin over
    /// the targets.
    #[arg(long, value_name = "FILE")]
    pub first: Option<PathBuf>,

    /// Directory holding the crash artifacts (`<DIR>/<target>/<name>`); results
    /// are written beside them.
    #[arg(
        long,
        value_name = "DIR",
        env = "FREMINAL_FUZZ_ARTIFACTS_DIR",
        default_value = "fuzz/artifacts"
    )]
    pub artifacts_root: PathBuf,

    /// How to isolate the fuzz process.
    #[arg(long, value_enum, default_value_t = Sandbox::Bwrap)]
    pub sandbox: Sandbox,

    /// The most findings replayed; the rest are listed as not replayed.
    #[arg(
        long,
        value_name = "N",
        default_value_t = 50,
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub max_findings: u32,

    /// Seconds after which no further replay is started.
    #[arg(
        long,
        value_name = "SECS",
        default_value_t = 300,
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    pub time_budget: u64,
}

/// Whether a target's binary can be run.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TargetBuild {
    /// Built; this is the binary.
    Ready(FuzzBinary),
    /// The build failed.
    Failed,
}

/// What a replay run needs besides the findings.
#[derive(Debug, Clone, Copy)]
struct ReplayContext<'a> {
    /// The artifacts root: `<root>/<target>/<name>` are the inputs.
    artifacts_root: &'a Path,
    /// How replay processes are isolated.
    sandbox: Sandbox,
    /// Replays are not started once this much time has passed.
    time_budget: Duration,
    /// The most findings replayed, for the message about the rest.
    max_findings: usize,
    /// A replay still running after this long is killed.
    replay_limit: Duration,
    /// Directories hidden in what is reported.
    paths: &'a PathRedaction,
}

/// A replayed finding's captured output.
struct ReplayLog {
    /// The last bytes of the output.
    bytes: Vec<u8>,
    /// How many earlier bytes were discarded.
    dropped: u64,
}

impl ReplayLog {
    /// The file contents: the output, led by a note when bytes were dropped.
    fn file_contents(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.bytes.len() + 128);
        if self.dropped > 0 {
            out.extend_from_slice(
                format!(
                    "[xtask: the first {} byte(s) of the output were dropped; the last {} follow]\n",
                    self.dropped,
                    self.bytes.len()
                )
                .as_bytes(),
            );
        }
        out.extend_from_slice(&self.bytes);
        out
    }
}

/// The result for one finding.
struct Triaged {
    /// The finding.
    finding: Finding,
    /// What happened.
    outcome: Outcome,
}

/// Everything a run produced.
struct TriageRun {
    /// One result per finding, in the order the findings were given.
    results: Vec<Triaged>,
    /// How many results could not be written.
    write_failures: usize,
}

/// Read `path` as text, at most `limit` bytes; `None` when it is not a readable
/// file.
fn read_capped(path: &Path, limit: u64) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Replay `input` with `binary`.
fn replay(
    context: &ReplayContext<'_>,
    binary: &FuzzBinary,
    input: &Path,
) -> (Outcome, Option<ReplayLog>) {
    let run = ensure_inputs_visible(context.sandbox, &[&binary.path, input]).and_then(|()| {
        run_captured(
            context.sandbox,
            binary,
            &replay_args(&[input.to_owned()]),
            REPLAY_LOG_LIMIT,
            context.replay_limit,
        )
    });
    match run {
        Ok(captured) => {
            let outcome = captured.killed_after.map_or_else(
                || classify_replay(captured.status),
                |limit| {
                    Outcome::ReplayFailed(format!(
                        "did not exit within {} s; killed",
                        limit.as_secs()
                    ))
                },
            );
            let log = ReplayLog {
                bytes: captured.output,
                dropped: captured.dropped,
            };
            (outcome, Some(log))
        }
        Err(err) => (
            Outcome::ReplayFailed(format!("the replay could not be run: {err:#}")),
            None,
        ),
    }
}

/// Decide the outcome of `finding` and, when it was replayed, capture its log.
fn triage_one(
    context: &ReplayContext<'_>,
    builds: &BTreeMap<String, TargetBuild>,
    started: Instant,
    finding: &Finding,
) -> (Outcome, Option<ReplayLog>) {
    let Some(TargetBuild::Ready(binary)) = builds.get(&finding.target) else {
        return (
            Outcome::NotReplayed("the target did not build".to_owned()),
            None,
        );
    };
    if started.elapsed() >= context.time_budget {
        return (
            Outcome::NotReplayed(format!(
                "the time budget of {} s ran out",
                context.time_budget.as_secs()
            )),
            None,
        );
    }
    let input = context
        .artifacts_root
        .join(&finding.target)
        .join(&finding.name);
    if !input.is_file() {
        return (
            Outcome::ReplayFailed("the artifact file is missing".to_owned()),
            None,
        );
    }
    let (outcome, log) = replay(context, binary, &input);
    if finding.kind == FindingKind::SlowUnit && outcome == Outcome::NotReproduced {
        // The borrow of `log` ends with this statement, so it can be returned.
        let timed = timed_outcome(
            &log.as_ref()
                .map(|log| String::from_utf8_lossy(&log.bytes))
                .unwrap_or_default(),
        );
        return (timed, log);
    }
    (outcome, log)
}

/// Write the log and fragment of one finding under its target's `replay/`.
fn write_results(
    context: &ReplayContext<'_>,
    finding: &Finding,
    log: Option<&ReplayLog>,
    fragment: &str,
) -> io::Result<()> {
    let dir = context
        .artifacts_root
        .join(&finding.target)
        .join(REPLAY_DIR_NAME);
    fs::create_dir_all(&dir)?;
    let log_file = dir.join(format!("{}.log", finding.name));
    match log {
        Some(log) => fs::write(&log_file, log.file_contents())?,
        // A stale log from an earlier run would contradict the fragment.
        None => match fs::remove_file(&log_file) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        },
    }
    fs::write(dir.join(format!("{}.md", finding.name)), fragment)
}

impl TriageRun {
    /// Write the log and fragment of `finding` and add its result.
    fn record(
        &mut self,
        context: &ReplayContext<'_>,
        finding: &Finding,
        outcome: Outcome,
        log: Option<&ReplayLog>,
    ) {
        let worker_log = read_capped(
            &log_dir_of(&context.artifacts_root.join(&finding.target))
                .join(format!("{}.log", finding.name)),
            WORKER_LOG_READ_LIMIT,
        );
        let replay_text = log.map(|log| String::from_utf8_lossy(&log.bytes).into_owned());
        let fragment = render_fragment(&FragmentInput {
            finding,
            outcome: &outcome,
            replay_log: replay_text.as_deref(),
            worker_log: worker_log.as_deref(),
            paths: context.paths,
        });
        if let Err(err) = write_results(context, finding, log, &fragment) {
            tracing::error!(
                "could not write the results for `{}`: {err}",
                finding.label()
            );
            self.write_failures += 1;
        }
        tracing::info!("`{}`: {}", finding.label(), outcome.sentence(finding.kind));
        self.results.push(Triaged {
            finding: finding.clone(),
            outcome,
        });
    }
}

/// Triage `within` (replayed, subject to the time budget) and `over_cap`
/// (reported as not replayed).
fn triage(
    context: &ReplayContext<'_>,
    builds: &BTreeMap<String, TargetBuild>,
    within: &[Finding],
    over_cap: &[Finding],
) -> TriageRun {
    let started = Instant::now();
    let mut run = TriageRun {
        results: Vec::new(),
        write_failures: 0,
    };
    for finding in within {
        let (outcome, log) = triage_one(context, builds, started, finding);
        run.record(context, finding, outcome, log.as_ref());
    }
    for finding in over_cap {
        let outcome = Outcome::NotReplayed(format!(
            "more than {} findings were listed",
            context.max_findings
        ));
        run.record(context, finding, outcome, None);
    }
    run
}

/// Print the `finding  outcome` table.
fn print_table(results: &[Triaged]) {
    let width = results
        .iter()
        .map(|triaged| triaged.finding.label().len())
        .max()
        .unwrap_or(0);
    println!("\nfuzz-triage summary");
    for triaged in results {
        println!(
            "{:<width$}  {}",
            triaged.finding.label(),
            triaged.outcome.short()
        );
    }
}

/// `cargo xtask fuzz-triage`
pub fn fuzz_triage(args: &FuzzTriageArgs) -> Result<()> {
    let ctx = FuzzContext::discover()?;
    let artifacts_root = resolve_against(&ctx.root, &args.artifacts_root);
    ensure!(
        artifacts_root.is_dir(),
        "artifacts directory not found: {}",
        artifacts_root.display()
    );
    let names = fs::read(&args.names)
        .wrap_err_with(|| format!("failed to read the findings list {}", args.names.display()))?;
    let parsed = parse_findings(&String::from_utf8_lossy(&names), &ctx.targets);
    for rejected in &parsed.rejected {
        tracing::warn!(
            "skipping findings-list line {:?}: {}",
            rejected.line,
            rejected.reason
        );
    }
    if parsed.duplicates > 0 {
        tracing::info!(
            "{} repeated findings-list line(s) ignored",
            parsed.duplicates
        );
    }
    let max_findings = usize::try_from(args.max_findings).unwrap_or(usize::MAX);
    let first: BTreeSet<String> = match &args.first {
        Some(path) => {
            let text = fs::read(path)
                .wrap_err_with(|| format!("failed to read the list {}", path.display()))?;
            parse_findings(&String::from_utf8_lossy(&text), &ctx.targets)
                .findings
                .iter()
                .map(Finding::label)
                .collect()
        }
        None => BTreeSet::new(),
    };
    let selection = select_for_replay(parsed.findings, &first, max_findings);
    if !selection.over_cap.is_empty() {
        tracing::warn!(
            "{} finding(s) beyond the limit of {max_findings} will not be replayed",
            selection.over_cap.len()
        );
    }

    let to_replay: BTreeSet<&str> = selection
        .replay
        .iter()
        .map(|finding| finding.target.as_str())
        .collect();
    let mut builds = BTreeMap::new();
    if !to_replay.is_empty() {
        require_tools(args.sandbox)?;
    }
    for target in to_replay {
        let build = match build_targets(&ctx, Some(target)).and_then(|()| ctx.binary(target)) {
            Ok(binary) => TargetBuild::Ready(binary),
            Err(err) => {
                tracing::error!("`{target}` did not build: {err:#}");
                TargetBuild::Failed
            }
        };
        builds.insert(target.to_owned(), build);
    }

    let home = std::env::var_os("HOME");
    let tmp = std::env::var_os("TMPDIR");
    let cargo_home = std::env::var_os("CARGO_HOME");
    let paths = PathRedaction::new(&ctx.root, home.as_deref().map(Path::new))
        .with(Some(&artifacts_root), ARTIFACTS_PLACEHOLDER)
        .with(tmp.as_deref().map(Path::new), TMP_PLACEHOLDER)
        .with(cargo_home.as_deref().map(Path::new), CARGO_PLACEHOLDER);
    let context = ReplayContext {
        artifacts_root: &artifacts_root,
        sandbox: args.sandbox,
        time_budget: Duration::from_secs(args.time_budget),
        max_findings,
        replay_limit: REPLAY_WALL_LIMIT,
        paths: &paths,
    };
    let run = triage(&context, &builds, &selection.replay, &selection.over_cap);
    print_table(&run.results);

    let failed_builds: Vec<&str> = builds
        .iter()
        .filter(|(_, build)| **build == TargetBuild::Failed)
        .map(|(target, _)| target.as_str())
        .collect();
    ensure!(
        failed_builds.is_empty(),
        "{} target(s) did not build: {}",
        failed_builds.len(),
        failed_builds.join(", ")
    );
    ensure!(
        run.write_failures == 0,
        "could not write the results of {} finding(s)",
        run.write_failures
    );
    Ok(())
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::{super::counted::BuildKind, *};

    /// A fuzz-binary stand-in: `sh` runs the input file as a script, so each
    /// finding's behaviour is the text of its artifact. Nothing freshly written
    /// is ever executed, so there is no exec-while-open race with other tests.
    const SHELL: &str = "/bin/sh";

    /// [`SHELL`] as a binary that counts no work.
    fn shell() -> FuzzBinary {
        FuzzBinary {
            path: PathBuf::from(SHELL),
            build: BuildKind::Plain,
        }
    }

    const CRASH_SCRIPT: &str = "echo \"Running: $0\" >&2\n\
        echo \"thread '<unnamed>' panicked at src/x.rs:1:2:\" >&2\n\
        echo 'index out of bounds' >&2\n\
        echo 'stack backtrace:' >&2\n\
        echo '   0: demo::main' >&2\n\
        echo '==12== ERROR: libFuzzer: deadly signal' >&2\n\
        echo '    #0 0x1 (/bin+0x1)' >&2\n\
        exit 77\n";

    fn finding(name: &str) -> Finding {
        let kind = super::super::artifacts::finding_kind(name).unwrap();
        Finding {
            target: "demo".to_owned(),
            name: name.to_owned(),
            kind,
        }
    }

    fn ready() -> BTreeMap<String, TargetBuild> {
        BTreeMap::from([("demo".to_owned(), TargetBuild::Ready(shell()))])
    }

    fn read(root: &Path, relative: &str) -> String {
        fs::read_to_string(root.join(relative)).unwrap_or_else(|err| panic!("{relative}: {err}"))
    }

    /// Triage a crashing, a clean, a signal-killed, a mismatched-kind, an
    /// out-of-memory and an unexpected-exit finding, plus a missing artifact,
    /// three slow units (one timed, one that times out, one printing no
    /// duration), and a crash and a slow unit over the cap, all in `root/demo`.
    fn stand_in_run(root: &Path) -> TriageRun {
        let demo = root.join("demo");
        fs::create_dir_all(demo.join("worker-logs")).unwrap();
        for (name, script) in [
            ("crash-aaa", CRASH_SCRIPT),
            ("crash-bbb", "echo fine\nexit 0\n"),
            ("crash-ccc", "kill -9 $$\n"),
            ("timeout-ddd", "exit 77\n"),
            ("oom-eee", "echo big >&2\nexit 71\n"),
            ("crash-fff", "exit 3\n"),
            (
                "slow-unit-zzz",
                "echo \"Executed $0 in 3901 ms\" >&2\nexit 0\n",
            ),
            ("slow-unit-hung", "exit 70\n"),
            ("slow-unit-mute", "echo fine\nexit 0\n"),
        ] {
            fs::write(demo.join(name), script).unwrap();
        }
        // The fork job that found the clean one kept a log.
        fs::write(
            demo.join("worker-logs/crash-bbb.log"),
            "thread 't' panicked at lib.rs:9:9:\nfrom the fork job\n",
        )
        .unwrap();
        fs::write(
            demo.join("worker-logs/slow-unit-zzz.log"),
            "Slowest unit: 12 s:\n\
             artifact_prefix='/a/'; Test unit written to /a/slow-unit-zzz\n",
        )
        .unwrap();

        let context = ReplayContext {
            artifacts_root: root,
            sandbox: Sandbox::None,
            time_budget: Duration::from_secs(60),
            max_findings: 10,
            replay_limit: Duration::from_secs(60),
            paths: &PathRedaction::none(),
        };
        let within: Vec<Finding> = [
            "crash-aaa",
            "crash-bbb",
            "crash-ccc",
            "timeout-ddd",
            "oom-eee",
            "crash-fff",
            "crash-missing",
            "slow-unit-zzz",
            "slow-unit-hung",
            "slow-unit-mute",
        ]
        .map(finding)
        .to_vec();
        let over = ["crash-overflow", "slow-unit-overflow"]
            .map(finding)
            .to_vec();
        triage(&context, &ready(), &within, &over)
    }

    #[test]
    fn each_kind_of_replay_gets_its_outcome() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let run = stand_in_run(dir.path());
        assert_eq!(run.write_failures, 0);

        let outcomes: Vec<(String, Outcome)> = run
            .results
            .iter()
            .map(|t| (t.finding.name.clone(), t.outcome.clone()))
            .collect();
        // An exit code that is no libFuzzer finding code is a failed replay.
        let unexpected_exit = outcomes[5].1.clone();
        assert!(
            matches!(&unexpected_exit, Outcome::ReplayFailed(why) if why.contains("unexpected code 3")),
            "{unexpected_exit:?}"
        );
        assert_eq!(
            outcomes,
            vec![
                (
                    "crash-aaa".to_owned(),
                    Outcome::Reproduced {
                        what: "crash",
                        code: 77
                    }
                ),
                ("crash-bbb".to_owned(), Outcome::NotReproduced),
                (
                    "crash-ccc".to_owned(),
                    Outcome::ReplayFailed("killed by signal 9".to_owned())
                ),
                (
                    "timeout-ddd".to_owned(),
                    Outcome::Reproduced {
                        what: "crash",
                        code: 77
                    }
                ),
                (
                    "oom-eee".to_owned(),
                    Outcome::Reproduced {
                        what: "out-of-memory",
                        code: 71
                    }
                ),
                ("crash-fff".to_owned(), unexpected_exit),
                (
                    "crash-missing".to_owned(),
                    Outcome::ReplayFailed("the artifact file is missing".to_owned())
                ),
                ("slow-unit-zzz".to_owned(), Outcome::Timed { millis: 3901 }),
                (
                    "slow-unit-hung".to_owned(),
                    Outcome::Reproduced {
                        what: "timeout",
                        code: 70
                    }
                ),
                (
                    "slow-unit-mute".to_owned(),
                    Outcome::ReplayFailed("the replay printed no duration".to_owned())
                ),
                (
                    "crash-overflow".to_owned(),
                    Outcome::NotReplayed("more than 10 findings were listed".to_owned())
                ),
                (
                    "slow-unit-overflow".to_owned(),
                    Outcome::NotReplayed("more than 10 findings were listed".to_owned())
                ),
            ]
        );
    }

    #[test]
    fn every_outcome_writes_its_log_and_fragment() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let root = dir.path();
        let run = stand_in_run(root);
        assert_eq!(run.results.len(), 12);

        // The crashing replay: log with the panic, fragment quoting it.
        let log = read(root, "demo/replay/crash-aaa.log");
        assert!(log.contains("panicked at src/x.rs:1:2"), "{log}");
        let fragment = read(root, "demo/replay/crash-aaa.md");
        assert!(
            fragment.starts_with("#### `demo/crash-aaa`\n"),
            "{fragment}"
        );
        assert!(
            fragment.contains("**Replay:** reproduced as crash (exit code 77)."),
            "{fragment}"
        );
        assert!(
            fragment.contains(
                "Panic and backtrace from the replay:\n\n```text\n\
                 thread '<unnamed>' panicked at src/x.rs:1:2:\n\
                 index out of bounds\n\
                 stack backtrace:\n   0: demo::main\n\
                 ==12== ERROR: libFuzzer: deadly signal\n```"
            ),
            "{fragment}"
        );
        assert!(!fragment.contains("#0 0x1"), "{fragment}");

        // The clean replay falls back to the fork job's log.
        let fragment = read(root, "demo/replay/crash-bbb.md");
        assert!(
            fragment.contains("**Replay:** did not reproduce"),
            "{fragment}"
        );
        assert!(
            fragment.contains(
                "Output of the fork job that found it (the replay did not crash):\n\n```text\n\
                 thread 't' panicked at lib.rs:9:9:\nfrom the fork job\n```"
            ),
            "{fragment}"
        );
        assert_eq!(read(root, "demo/replay/crash-bbb.log"), "fine\n");

        // The signal-killed replay is reported, not fatal.
        let fragment = read(root, "demo/replay/crash-ccc.md");
        assert!(
            fragment.contains("**Replay:** replay failed: killed by signal 9."),
            "{fragment}"
        );
        assert!(!fragment.contains("```"), "{fragment}");

        // A different kind than the artifact name says is reported as such.
        let fragment = read(root, "demo/replay/timeout-ddd.md");
        assert!(
            fragment.contains("reproduced as crash (exit code 77; found as timeout)"),
            "{fragment}"
        );
        assert!(
            fragment.contains("The replay produced no output."),
            "{fragment}"
        );

        // A timed slow unit keeps its replay log and states both durations.
        assert!(read(root, "demo/replay/slow-unit-zzz.log").contains("in 3901 ms"));
        let fragment = read(root, "demo/replay/slow-unit-zzz.md");
        assert!(
            fragment.contains("**Replay:** ran in 3.9 s when replayed on its own."),
            "{fragment}"
        );
        assert!(
            fragment.contains("Found at 12 s in the fuzz run."),
            "{fragment}"
        );
        let fragment = read(root, "demo/replay/slow-unit-hung.md");
        assert!(
            fragment.contains("reproduced as timeout (exit code 70; found as slow unit)"),
            "{fragment}"
        );

        // Not replayed: no log, a fragment saying why.
        for name in ["crash-overflow", "slow-unit-overflow"] {
            let fragment = read(root, &format!("demo/replay/{name}.md"));
            assert!(
                fragment.contains("not replayed: more than 10 findings were listed."),
                "{fragment}"
            );
            assert!(!root.join(format!("demo/replay/{name}.log")).exists());
        }
        let fragment = read(root, "demo/replay/crash-missing.md");
        assert!(
            fragment.contains("the artifact file is missing"),
            "{fragment}"
        );
    }

    #[test]
    fn a_spent_time_budget_and_a_failed_build_leave_findings_unreplayed() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("demo")).unwrap();
        fs::write(root.join("demo/crash-aaa"), "exit 77\n").unwrap();
        let findings = vec![finding("crash-aaa")];
        let mut context = ReplayContext {
            artifacts_root: root,
            sandbox: Sandbox::None,
            time_budget: Duration::ZERO,
            max_findings: 50,
            replay_limit: Duration::from_secs(60),
            paths: &PathRedaction::none(),
        };
        let run = triage(&context, &ready(), &findings, &[]);
        assert_eq!(
            run.results[0].outcome,
            Outcome::NotReplayed("the time budget of 0 s ran out".to_owned())
        );
        assert!(read(root, "demo/replay/crash-aaa.md").contains("time budget"));
        assert!(!root.join("demo/replay/crash-aaa.log").exists());

        context.time_budget = Duration::from_secs(60);
        let broken = BTreeMap::from([("demo".to_owned(), TargetBuild::Failed)]);
        let run = triage(&context, &broken, &findings, &[]);
        assert_eq!(
            run.results[0].outcome,
            Outcome::NotReplayed("the target did not build".to_owned())
        );
        // A target with no entry at all is the same.
        let run = triage(&context, &BTreeMap::new(), &findings, &[]);
        assert_eq!(
            run.results[0].outcome,
            Outcome::NotReplayed("the target did not build".to_owned())
        );
    }

    #[test]
    fn a_stale_replay_log_does_not_outlive_a_run_that_did_not_replay() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("demo/replay")).unwrap();
        fs::write(root.join("demo/replay/crash-aaa.log"), "old").unwrap();
        let context = ReplayContext {
            artifacts_root: root,
            sandbox: Sandbox::None,
            time_budget: Duration::from_secs(60),
            max_findings: 50,
            replay_limit: Duration::from_secs(60),
            paths: &PathRedaction::none(),
        };
        let run = triage(&context, &ready(), &[finding("crash-aaa")], &[]);
        assert_eq!(run.write_failures, 0);
        assert!(!root.join("demo/replay/crash-aaa.log").exists());
    }

    #[test]
    fn an_unwritable_results_directory_is_counted_not_fatal() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let root = dir.path();
        // `replay` is a file, so nothing can be created under it.
        fs::create_dir_all(root.join("demo")).unwrap();
        fs::write(root.join("demo/replay"), "x").unwrap();
        let context = ReplayContext {
            artifacts_root: root,
            sandbox: Sandbox::None,
            time_budget: Duration::from_secs(60),
            max_findings: 50,
            replay_limit: Duration::from_secs(60),
            paths: &PathRedaction::none(),
        };
        let within = vec![finding("crash-aaa"), finding("crash-bbb")];
        let run = triage(&context, &ready(), &within, &[]);
        assert_eq!(run.write_failures, 2);
        assert_eq!(run.results.len(), 2);
    }

    #[test]
    fn a_dropped_prefix_is_noted_in_the_replay_log_file() {
        let log = ReplayLog {
            bytes: b"tail".to_vec(),
            dropped: 12,
        };
        let text = String::from_utf8(log.file_contents()).unwrap();
        assert!(text.starts_with("[xtask: the first 12 byte(s)"), "{text}");
        assert!(text.ends_with("follow]\ntail"), "{text}");
        let whole = ReplayLog {
            bytes: b"all".to_vec(),
            dropped: 0,
        };
        assert_eq!(whole.file_contents(), b"all");
    }

    #[test]
    fn a_replay_that_never_ends_is_killed_and_reported_as_failed() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("demo")).unwrap();
        // `exec` leaves no child holding the output pipe once `sh` is killed.
        fs::write(root.join("demo/crash-aaa"), "echo begun\nexec sleep 30\n").unwrap();
        let context = ReplayContext {
            artifacts_root: root,
            sandbox: Sandbox::None,
            time_budget: Duration::from_secs(60),
            max_findings: 50,
            replay_limit: Duration::from_secs(1),
            paths: &PathRedaction::none(),
        };
        let run = triage(&context, &ready(), &[finding("crash-aaa")], &[]);
        assert_eq!(
            run.results[0].outcome,
            Outcome::ReplayFailed("did not exit within 1 s; killed".to_owned())
        );
        // What it wrote before is kept.
        assert_eq!(read(root, "demo/replay/crash-aaa.log"), "begun\n");
        assert!(read(root, "demo/replay/crash-aaa.md").contains("did not exit within 1 s"));
    }

    #[test]
    fn the_wall_clock_limit_is_at_least_twice_the_input_timeout() {
        let args = replay_args(&[PathBuf::from("x")]);
        let timeout: u64 = args
            .iter()
            .find_map(|arg| arg.to_str()?.strip_prefix("-timeout=")?.parse().ok())
            .unwrap();
        assert!(REPLAY_WALL_LIMIT.as_secs() >= 2 * timeout, "{timeout}");
    }
}
