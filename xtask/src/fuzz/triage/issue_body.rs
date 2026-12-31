// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask fuzz-issue-body` -- the text the nightly workflow posts: the
//! tracking-issue body, and the details appended to the run summary.
//!
//! GitHub refuses an issue body over 65,536 characters. The body is built
//! here, not in shell, so the size limit is a property of one function rather
//! than of several `echo`s that each add a line after the last check: the
//! text that must close the body is reserved first, and fragments are added
//! whole, only while they fit. The output never exceeds `--max-bytes` bytes
//! (so never that many characters either).
//!
//! The block of listed names is what later runs dedupe against, so it is the
//! one thing that is never shortened or left out. When the body cannot hold
//! everything, parts are dropped in a fixed order (see [`Degrade`]) and, if
//! even the names do not fit, the command fails and prints nothing.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use clap::{Args, ValueEnum};
use color_eyre::{
    eyre::{bail, ensure, Context},
    Result,
};

use super::{
    list::{parse_findings, Finding},
    read_capped,
    render::REPLAY_DIR_NAME,
};
use crate::fuzz::{resolve_against, FuzzContext};

/// The most new findings the issue body lists by name.
const MAX_LISTED: usize = 200;

/// The default `--max-bytes`: GitHub's limit is 65,536 characters; this leaves
/// a wide margin.
const DEFAULT_MAX_BYTES: u32 = 60_000;

/// The longest run URL kept.
const MAX_URL_BYTES: usize = 512;

/// The most rows read from the findings table.
const MAX_TABLE_ROWS: usize = 64;

/// The most targets named in the worker warning, and the longest name.
const MAX_DETECTOR_TARGETS: usize = 64;
const MAX_DETECTOR_TARGET_LEN: usize = 64;

/// The sentence after the left-out count.
const LEFT_OUT_TAIL: &str = " finding(s) have no details here (not replayed, or over the size \
     limit); see the `replay/` and `worker-logs/` directories in the `fuzz-nightly-findings` \
     artifact.";

/// The closing sentence of the issue body.
const ARTIFACT_NOTE: &str = "The finding inputs are attached to the run as the \
     `fuzz-nightly-findings` artifact; per target, `worker-logs/` holds the output of fork jobs \
     that failed and the report of each slow unit, and `replay/` the output of the replay of each \
     finding.";

/// Which text to print.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum BodyPart {
    /// The tracking-issue body: counts, the listed names, the replay
    /// fragments of the new findings.
    Body,
    /// What the run summary gets after its table: the worker warning and the
    /// replay fragments of every finding.
    Details,
}

/// Arguments of `cargo xtask fuzz-issue-body`.
#[derive(Clone, Debug, Args)]
pub struct FuzzIssueBodyArgs {
    /// Which text to print.
    #[arg(long, value_enum, value_name = "PART")]
    pub part: BodyPart,

    /// File listing every finding of this run, one `<target>/<name>` per line.
    #[arg(long, value_name = "FILE")]
    pub names: PathBuf,

    /// File listing the findings the tracking issue has not been told about,
    /// in order. Needed for `--part body`.
    #[arg(long, value_name = "FILE", required_if_eq("part", "body"))]
    pub new: Option<PathBuf>,

    /// The workflow's findings table: a header and `| <target> | <count> |`
    /// rows.
    #[arg(long, value_name = "FILE")]
    pub findings_table: Option<PathBuf>,

    /// The URL of the workflow run. Needed for `--part body`.
    #[arg(long, value_name = "URL", required_if_eq("part", "body"))]
    pub run_url: Option<String>,

    /// File naming the targets whose fork jobs did not run through the
    /// worker, one per line.
    #[arg(long, value_name = "FILE")]
    pub detector: Option<PathBuf>,

    /// Directory holding the crash artifacts (`<DIR>/<target>/replay/<name>.md`
    /// are the fragments).
    #[arg(
        long,
        value_name = "DIR",
        env = "FREMINAL_FUZZ_ARTIFACTS_DIR",
        default_value = "fuzz/artifacts"
    )]
    pub artifacts_root: PathBuf,

    /// The most bytes printed. The output is never longer.
    #[arg(
        long,
        value_name = "N",
        default_value_t = DEFAULT_MAX_BYTES,
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub max_bytes: u32,
}

/// One row of the findings table.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TableRow {
    /// The fuzz target.
    target: String,
    /// How many findings it has this run, as digits.
    count: String,
}

/// What may be dropped from a body that does not fit, from the first to go.
/// A level means everything at or before it is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Degrade {
    /// Nothing is dropped.
    Nothing,
    /// The `### Details` section: fragments and the left-out line.
    Details,
    /// The closing sentence about the artifact.
    ArtifactNote,
    /// The worker warning.
    Warning,
    /// The per-target table.
    Table,
}

/// Every level, from the one that drops nothing to the one that drops most.
const DEGRADE_LEVELS: [Degrade; 5] = [
    Degrade::Nothing,
    Degrade::Details,
    Degrade::ArtifactNote,
    Degrade::Warning,
    Degrade::Table,
];

/// What the issue body is rendered from.
struct BodyInput<'a> {
    /// The run's URL, already cleaned.
    run_url: &'a str,
    /// How many finding lines the run produced.
    names_total: usize,
    /// The valid new findings, in order.
    new: &'a [Finding],
    /// How many new-finding lines were not valid.
    new_invalid: usize,
    /// The findings table.
    table: &'a [TableRow],
    /// The targets named by the worker warning.
    detector: &'a [String],
}

/// The pieces of an issue body, each ending the way it appears in the body.
struct BodyParts {
    /// The counts and the run URL.
    intro: String,
    /// The per-target table and the blank line after it.
    table: String,
    /// The block of listed names, which dedupe depends on.
    listed: String,
    /// The note about names the list left out, or nothing.
    omitted: String,
    /// The worker warning, or nothing.
    warning: String,
}

/// Where a fragment is read from.
type FragmentSource<'a> = &'a dyn Fn(&Finding, usize) -> Option<String>;

/// The sentence of the worker warning after its label.
fn warning_sentence(targets: &[String]) -> String {
    format!(
        "no fork job ran through the xtask worker for: {}. Fork-job crash logs were not kept; \
         libFuzzer may have stopped re-running argv[0] for fork jobs.",
        targets.join(", ")
    )
}

/// The target names in a detector file: the lines of lowercase letters,
/// digits and `_`, at most [`MAX_DETECTOR_TARGETS`] of them.
fn parse_detector(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| {
            !line.is_empty()
                && line.len() <= MAX_DETECTOR_TARGET_LEN
                && line
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
        .take(MAX_DETECTOR_TARGETS)
        .map(str::to_owned)
        .collect()
}

/// The rows of the findings table: the two header lines are skipped, and a
/// row whose target or count has an unexpected shape is ignored.
fn parse_table(text: &str) -> Vec<TableRow> {
    text.lines()
        .skip(2)
        .filter_map(|line| {
            let mut cells = line.split('|').skip(1);
            let target: String = cells.next()?.chars().filter(|c| *c != ' ').collect();
            let count: String = cells.next()?.chars().filter(|c| *c != ' ').collect();
            let target_ok = !target.is_empty()
                && target
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            let count_ok =
                !count.is_empty() && count.len() <= 9 && count.chars().all(|c| c.is_ascii_digit());
            (target_ok && count_ok).then_some(TableRow { target, count })
        })
        .take(MAX_TABLE_ROWS)
        .collect()
}

/// `url` as one line of at most [`MAX_URL_BYTES`] bytes with no control
/// characters.
fn clean_url(url: &str) -> String {
    let mut out = String::new();
    for c in url.trim().chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > MAX_URL_BYTES {
            break;
        }
        out.push(c);
    }
    out
}

/// How many non-blank lines `text` has.
fn count_lines(text: &str) -> usize {
    text.lines().filter(|line| !line.trim().is_empty()).count()
}

/// The left-out sentence for `count` findings.
fn left_out_line(count: usize) -> String {
    format!("{count}{LEFT_OUT_TAIL}")
}

/// The fragments of `candidates` that fit in `budget` bytes, each after a
/// blank line, and how many that is. A fragment is added whole or not at all.
fn fill_details(
    candidates: &[Finding],
    budget: usize,
    fragment: FragmentSource<'_>,
) -> (String, usize) {
    let mut text = String::new();
    let mut included = 0_usize;
    for finding in candidates {
        let remaining = budget.saturating_sub(text.len());
        // A blank line and the shortest fragment, `x\n`.
        if remaining < 3 {
            break;
        }
        // The blank line before the fragment takes one byte of what is left.
        let Some(mut body) = fragment(finding, remaining - 1) else {
            continue;
        };
        if body.is_empty() {
            continue;
        }
        if !body.ends_with('\n') {
            body.push('\n');
        }
        if 1 + body.len() > remaining {
            continue;
        }
        text.push('\n');
        text.push_str(&body);
        included += 1;
    }
    (text, included)
}

impl BodyParts {
    fn new(input: &BodyInput<'_>) -> Self {
        let listed_count = input.new.len().min(MAX_LISTED);
        let listed_names = input.new.get(..listed_count).unwrap_or_default();
        let omitted_count = input.new.len() - listed_names.len();

        let intro = format!(
            "The nightly fuzz run found {} new finding(s) ({} finding file(s) in total this \
             run).\n\nRun: {}\n\n",
            input.new.len(),
            input.names_total,
            input.run_url
        );
        let mut table =
            String::from("| target | new findings | findings this run |\n| --- | --- | --- |\n");
        table.extend(input.table.iter().map(|row| {
            let new_here = input
                .new
                .iter()
                .filter(|finding| finding.target == row.target)
                .count();
            format!("| {} | {new_here} | {} |\n", row.target, row.count)
        }));
        table.push('\n');

        let mut listed = String::from(
            "New findings (`<target>/<basename>`; later runs skip names listed here):\n\n```text\n",
        );
        for finding in listed_names {
            listed.push_str(&finding.label());
            listed.push('\n');
        }
        listed.push_str("```\n");

        let omitted = if omitted_count > 0 {
            format!(
                "\n{omitted_count} more new finding(s) are not listed (the list is capped at \
                 {MAX_LISTED}); they are not recorded here, so a later run will report them \
                 again.\n"
            )
        } else {
            String::new()
        };
        let warning = if input.detector.is_empty() {
            String::new()
        } else {
            format!("\nWarning: {}\n", warning_sentence(input.detector))
        };
        Self {
            intro,
            table,
            listed,
            omitted,
            warning,
        }
    }

    /// The body at `level`, with `details` (fragments, each after a blank
    /// line) and a left-out sentence for `left_out` findings when the details
    /// section is kept.
    fn assemble(&self, level: Degrade, details: &str, left_out: usize) -> String {
        let mut out = String::with_capacity(self.listed.len() + details.len() + 2048);
        out.push_str(&self.intro);
        if level < Degrade::Table {
            out.push_str(&self.table);
        }
        out.push_str(&self.listed);
        out.push_str(&self.omitted);
        if level < Degrade::Warning {
            out.push_str(&self.warning);
        }
        if level < Degrade::Details {
            out.push_str("\n### Details\n");
            out.push_str(details);
            if left_out > 0 {
                out.push('\n');
                out.push_str(&left_out_line(left_out));
                out.push('\n');
            }
        }
        if level < Degrade::ArtifactNote {
            out.push('\n');
            out.push_str(ARTIFACT_NOTE);
            out.push('\n');
        }
        out
    }
}

/// The issue body for `input`: at most `max_bytes` bytes.
///
/// The text that closes the body is accounted for before any fragment is
/// added. If the body cannot hold even the listed names, it is an error.
fn render_body(
    input: &BodyInput<'_>,
    max_bytes: usize,
    fragment: FragmentSource<'_>,
) -> Result<String> {
    let parts = BodyParts::new(input);
    let candidates = input
        .new
        .get(..input.new.len().min(MAX_LISTED))
        .unwrap_or_default();
    let reserved_left_out = candidates.len() + input.new_invalid;
    for level in DEGRADE_LEVELS {
        let fixed = parts.assemble(level, "", reserved_left_out).len();
        if fixed > max_bytes {
            continue;
        }
        let (details, included) = if level == Degrade::Nothing {
            fill_details(candidates, max_bytes - fixed, fragment)
        } else {
            (String::new(), 0)
        };
        let left_out = input.new_invalid + (candidates.len() - included);
        let body = parts.assemble(level, &details, left_out);
        ensure!(
            body.len() <= max_bytes,
            "internal error: the issue body is {} bytes, over the limit of {max_bytes}",
            body.len()
        );
        return Ok(body);
    }
    bail!("the listed names alone do not fit in {max_bytes} bytes")
}

/// The details for the run summary: the worker warning, then the fragments of
/// `candidates`. At most `max_bytes` bytes; the fragments are dropped before
/// the warning is.
fn render_details(
    detector: &[String],
    candidates: &[Finding],
    invalid: usize,
    max_bytes: usize,
    fragment: FragmentSource<'_>,
) -> String {
    let warning = if detector.is_empty() {
        String::new()
    } else {
        format!("\n**Warning:** {}\n", warning_sentence(detector))
    };
    let fits = |text: String| {
        if text.len() <= max_bytes {
            text
        } else {
            String::new()
        }
    };
    let reserved_left_out = candidates.len() + invalid;
    if reserved_left_out == 0 {
        return fits(warning);
    }
    let head = "\n### Finding details\n";
    let fixed = warning.len() + head.len() + 2 + left_out_line(reserved_left_out).len();
    if fixed > max_bytes {
        return fits(warning);
    }
    let (details, included) = fill_details(candidates, max_bytes - fixed, fragment);
    let left_out = invalid + (candidates.len() - included);
    let mut out = warning;
    out.push_str(head);
    out.push_str(&details);
    if left_out > 0 {
        out.push('\n');
        out.push_str(&left_out_line(left_out));
        out.push('\n');
    }
    out
}

/// The replay fragment of `finding` under `artifacts_root`, when it is a plain
/// file of at most `max_len` bytes.
fn read_fragment(artifacts_root: &Path, finding: &Finding, max_len: usize) -> Option<String> {
    let path = artifacts_root
        .join(&finding.target)
        .join(REPLAY_DIR_NAME)
        .join(format!("{}.md", finding.name));
    // The directory is written by a run that also executed fuzzed code, so a
    // link is never followed.
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let limit = u64::try_from(max_len).unwrap_or(u64::MAX);
    let text = read_capped(&path, limit.saturating_add(1))?;
    (text.len() <= max_len).then_some(text)
}

/// The contents of `path`, or nothing when it does not exist.
fn read_optional(path: &Path) -> Result<String> {
    match fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(err).wrap_err_with(|| format!("failed to read {}", path.display())),
    }
}

/// `cargo xtask fuzz-issue-body`
pub fn fuzz_issue_body(args: &FuzzIssueBodyArgs) -> Result<()> {
    use std::io::Write as _;

    let ctx = FuzzContext::discover()?;
    let artifacts_root = resolve_against(&ctx.root, &args.artifacts_root);
    let max_bytes = usize::try_from(args.max_bytes).unwrap_or(usize::MAX);
    let names_text = read_optional(&args.names)?;
    let names = parse_findings(&names_text, &ctx.targets);
    let detector = match &args.detector {
        Some(path) => parse_detector(&read_optional(path)?),
        None => Vec::new(),
    };
    let fragment =
        |finding: &Finding, max_len: usize| read_fragment(&artifacts_root, finding, max_len);

    let text = match args.part {
        BodyPart::Body => {
            let (Some(new_path), Some(run_url)) = (&args.new, &args.run_url) else {
                bail!("--part body needs --new and --run-url");
            };
            let new = parse_findings(&read_optional(new_path)?, &ctx.targets);
            let table = match &args.findings_table {
                Some(path) => parse_table(&read_optional(path)?),
                None => Vec::new(),
            };
            let url = clean_url(run_url);
            render_body(
                &BodyInput {
                    run_url: &url,
                    names_total: count_lines(&names_text),
                    new: &new.findings,
                    new_invalid: new.rejected.len(),
                    table: &table,
                    detector: &detector,
                },
                max_bytes,
                &fragment,
            )?
        }
        BodyPart::Details => render_details(
            &detector,
            &names.findings,
            names.rejected.len(),
            max_bytes,
            &fragment,
        ),
    };
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .wrap_err("failed to write the text")
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            excerpt::{MAX_EXCERPT_BYTES, MAX_EXCERPT_LINES},
            outcome::Outcome,
            render::{render_fragment, FragmentInput},
        },
        *,
    };

    const URL: &str = "https://github.com/o/r/actions/runs/1";

    fn targets() -> Vec<String> {
        vec!["ansi_parser".to_owned(), "terminal_state".to_owned()]
    }

    fn findings(text: &str, targets: &[String]) -> Vec<Finding> {
        let list = parse_findings(text, targets);
        assert!(list.rejected.is_empty(), "{:?}", list.rejected);
        list.findings
    }

    /// `count` lines, the `n`th being `line(n)`.
    fn lines_of(count: usize, line: impl Fn(usize) -> String) -> String {
        (0..count).fold(String::new(), |mut text, n| {
            text.push_str(&line(n));
            text.push('\n');
            text
        })
    }

    fn no_fragments(_: &Finding, _: usize) -> Option<String> {
        None
    }

    fn input<'a>(
        new: &'a [Finding],
        table: &'a [TableRow],
        detector: &'a [String],
    ) -> BodyInput<'a> {
        BodyInput {
            run_url: URL,
            names_total: new.len(),
            new,
            new_invalid: 0,
            table,
            detector,
        }
    }

    #[test]
    fn a_small_body_has_exactly_this_text() {
        let new = findings(
            "ansi_parser/crash-aa\nterminal_state/crash-bb\n",
            &targets(),
        );
        let table = parse_table(
            "| target | findings |\n| --- | --- |\n| ansi_parser | 2 |\n| terminal_state | 1 |\n",
        );
        let detector = vec!["ansi_parser".to_owned(), "terminal_state".to_owned()];
        let fragment = |finding: &Finding, _: usize| {
            (finding.name == "crash-aa").then(|| "#### `ansi_parser/crash-aa`\n\ntext\n".to_owned())
        };
        let mut data = input(&new, &table, &detector);
        data.names_total = 3;
        let body = render_body(&data, 60_000, &fragment).unwrap();
        assert_eq!(
            body,
            "The nightly fuzz run found 2 new finding(s) (3 finding file(s) in total this run).\n\
             \n\
             Run: https://github.com/o/r/actions/runs/1\n\
             \n\
             | target | new findings | findings this run |\n\
             | --- | --- | --- |\n\
             | ansi_parser | 1 | 2 |\n\
             | terminal_state | 1 | 1 |\n\
             \n\
             New findings (`<target>/<basename>`; later runs skip names listed here):\n\
             \n\
             ```text\n\
             ansi_parser/crash-aa\n\
             terminal_state/crash-bb\n\
             ```\n\
             \n\
             Warning: no fork job ran through the xtask worker for: ansi_parser, terminal_state. \
             Fork-job crash logs were not kept; libFuzzer may have stopped re-running argv[0] for \
             fork jobs.\n\
             \n\
             ### Details\n\
             \n\
             #### `ansi_parser/crash-aa`\n\
             \n\
             text\n\
             \n\
             1 finding(s) have no details here (not replayed, or over the size limit); see the \
             `replay/` and `worker-logs/` directories in the `fuzz-nightly-findings` artifact.\n\
             \n\
             The finding inputs are attached to the run as the `fuzz-nightly-findings` artifact; \
             per target, `worker-logs/` holds the output of fork jobs that failed and the report \
             of each slow unit, and `replay/` the output of the replay of each finding.\n"
        );
    }

    #[test]
    fn more_names_than_the_cap_are_noted_and_only_the_cap_is_listed() {
        let text = lines_of(205, |n| format!("ansi_parser/crash-{n:03}"));
        let new = findings(&text, &targets());
        let body = render_body(&input(&new, &[], &[]), 60_000, &no_fragments).unwrap();
        assert!(body.contains("found 205 new finding(s)"), "{body}");
        assert!(body.contains("\nansi_parser/crash-199\n"), "{body}");
        assert!(!body.contains("crash-200"), "{body}");
        assert!(
            body.contains(
                "\n5 more new finding(s) are not listed (the list is capped at 200); they are \
                 not recorded here, so a later run will report them again.\n"
            ),
            "{body}"
        );
    }

    #[test]
    fn a_fragment_that_does_not_fit_is_left_out_whole() {
        let new = findings("ansi_parser/crash-aa\nansi_parser/crash-bb\n", &targets());
        let big = "B".repeat(3000);
        let fragment = |finding: &Finding, _: usize| {
            Some(if finding.name == "crash-aa" {
                format!("{big}\n")
            } else {
                "small\n".to_owned()
            })
        };
        let whole = render_body(&input(&new, &[], &[]), 60_000, &fragment).unwrap();
        assert!(
            whole.contains(&big) && whole.contains("\nsmall\n"),
            "{whole}"
        );
        // A limit between the two sizes drops the big one and keeps the small.
        let limit = whole.len() - 100;
        let cut = render_body(&input(&new, &[], &[]), limit, &fragment).unwrap();
        assert!(cut.len() <= limit);
        assert!(!cut.contains('B'), "no part of a fragment is kept");
        assert!(cut.contains("\nsmall\n"), "{cut}");
        assert!(cut.contains("\n1 finding(s) have no details here"), "{cut}");
    }

    #[test]
    fn a_fragment_of_exactly_the_offered_size_is_included() {
        let new = findings("ansi_parser/crash-aa\n", &targets());
        let fragment = |_: &Finding, offered: usize| Some(format!("{}\n", "x".repeat(offered - 1)));
        let (text, included) = fill_details(&new, 50, &fragment);
        assert_eq!(included, 1);
        assert_eq!(text.len(), 50, "the blank line and the fragment fill it");
    }

    #[test]
    fn invalid_new_lines_are_counted_as_left_out() {
        let new = findings("ansi_parser/crash-aa\n", &targets());
        let mut data = input(&new, &[], &[]);
        data.new_invalid = 2;
        let body = render_body(&data, 60_000, &no_fragments).unwrap();
        assert!(
            body.contains("\n3 finding(s) have no details here"),
            "{body}"
        );
    }

    #[test]
    fn parts_are_dropped_in_order_and_the_names_never_are() {
        let new = findings("ansi_parser/crash-aa\n", &targets());
        let table = parse_table("h\nh\n| ansi_parser | 1 |\n");
        let detector = vec!["ansi_parser".to_owned()];
        let fragment = |_: &Finding, _: usize| Some("frag\n".to_owned());
        let data = input(&new, &table, &detector);
        let parts = BodyParts::new(&data);
        let size = |level| parts.assemble(level, "", 0).len();

        let full = render_body(&data, 60_000, &fragment).unwrap();
        assert!(full.contains("### Details") && full.contains("frag"));

        let no_details = render_body(&data, size(Degrade::Details), &fragment).unwrap();
        assert!(!no_details.contains("### Details") && !no_details.contains("frag"));
        assert!(no_details.contains("fuzz-nightly-findings"));
        assert!(no_details.contains("Warning:") && no_details.contains("| ansi_parser |"));

        let no_note = render_body(&data, size(Degrade::ArtifactNote), &fragment).unwrap();
        assert!(!no_note.contains("fuzz-nightly-findings"));
        assert!(no_note.contains("Warning:"));

        let no_warning = render_body(&data, size(Degrade::Warning), &fragment).unwrap();
        assert!(!no_warning.contains("Warning:") && no_warning.contains("| ansi_parser |"));

        let names_only = render_body(&data, size(Degrade::Table), &fragment).unwrap();
        assert!(!names_only.contains("| ansi_parser |"));
        assert!(names_only.contains("```text\nansi_parser/crash-aa\n```\n"));

        let err = render_body(&data, size(Degrade::Table) - 1, &fragment)
            .unwrap_err()
            .to_string();
        assert!(err.contains("do not fit"), "{err}");
    }

    /// A fragment as large as the real renderer makes one: replay output and
    /// a fork-job log both at the excerpt limits.
    fn maximal_fragment(finding: &Finding) -> String {
        let log = format!(
            "thread 't' panicked at a.rs:1:1:\n{}",
            lines_of(MAX_EXCERPT_LINES * 2, |n| format!("{n:0>150}"))
        );
        assert!(log.len() > MAX_EXCERPT_BYTES);
        render_fragment(&FragmentInput {
            finding,
            outcome: &Outcome::Reproduced {
                what: "crash",
                code: 77,
            },
            replay_log: Some(&log),
            worker_log: Some(&log),
            paths: &super::super::paths::PathRedaction::none(),
        })
    }

    /// 19 targets with the longest names a real tree is likely to have, and
    /// `count` findings of maximum validated length over them.
    fn worst_case(count: usize) -> (Vec<String>, Vec<Finding>) {
        let targets: Vec<String> = (0..19)
            .map(|n| format!("target_with_a_very_long_name_{n:0>10}"))
            .collect();
        let text = lines_of(count, |n| {
            let target = targets.get(n % targets.len()).unwrap();
            format!("{target}/crash-{n:0>122}")
        });
        let found = findings(&text, &targets);
        assert!(found.iter().all(|f| f.name.len() == 128));
        (targets, found)
    }

    #[test]
    fn the_worst_case_body_stays_under_the_cap_with_the_names_intact() {
        let (targets, new) = worst_case(5000);
        let table_text = format!(
            "| target | findings |\n| --- | --- |\n{}",
            lines_of(targets.len(), |n| format!("| {} | 999999 |", targets[n]))
        );
        let table = parse_table(&table_text);
        assert_eq!(table.len(), 19);
        let fragment = |finding: &Finding, max_len: usize| {
            let text = maximal_fragment(finding);
            (text.len() <= max_len).then_some(text)
        };
        let mut data = input(&new, &table, &targets);
        data.names_total = 5000;
        let body = render_body(&data, 60_000, &fragment).unwrap();
        assert!(body.len() <= 60_000, "{}", body.len());
        assert!(body.chars().count() <= body.len());

        // All 200 listed names are there, verbatim and in order.
        let block: Vec<&str> = body
            .split_once("```text\n")
            .unwrap()
            .1
            .split_once("```\n")
            .unwrap()
            .0
            .lines()
            .collect();
        assert_eq!(block.len(), 200);
        for (line, finding) in block.iter().zip(&new) {
            assert_eq!(*line, finding.label());
        }
        // The closing text is there, and some but not all fragments are.
        assert!(body.contains("(the list is capped at 200)"));
        assert!(body.contains("Warning: no fork job"));
        assert!(body.ends_with("the output of the replay of each finding.\n"));
        let included = body.matches("\n#### `").count();
        assert!(included > 0 && included < 200, "{included}");
        let expected = 200 - included;
        assert!(
            body.contains(&format!("\n{expected} finding(s) have no details here")),
            "{expected}"
        );
    }

    #[test]
    fn fragments_that_use_every_byte_offered_still_leave_room_for_the_closing_text() {
        // A fragment that takes every byte it is offered.
        let greedy = |_: &Finding, max_len: usize| {
            let mut text = "g".repeat(max_len.saturating_sub(1));
            text.push('\n');
            Some(text)
        };
        let (_, new) = worst_case(300);
        let detector = vec!["zz".to_owned()];
        let data = input(&new, &[], &detector);
        let body = render_body(&data, 60_000, &greedy).unwrap();
        assert_eq!(
            body.len(),
            60_000,
            "one greedy fragment, filling the budget"
        );
        assert!(body.ends_with("the output of the replay of each finding.\n"));
        assert!(body.contains("\n199 finding(s) have no details here"));

        let out = render_details(&detector, &new, 0, 60_000, &greedy);
        assert!(out.len() <= 60_000, "{}", out.len());
        assert!(out.contains("\n299 finding(s) have no details here"));
    }

    #[test]
    fn the_worst_case_details_stay_under_the_cap() {
        let (targets, all) = worst_case(3000);
        let fragment = |finding: &Finding, max_len: usize| {
            let text = maximal_fragment(finding);
            (text.len() <= max_len).then_some(text)
        };
        let out = render_details(&targets, &all, 7, 60_000, &fragment);
        assert!(out.len() <= 60_000, "{}", out.len());
        assert!(out.starts_with("\n**Warning:** no fork job"));
        let included = out.matches("\n#### `").count();
        assert!(included > 5, "{included}");
        assert!(
            out.contains(&format!(
                "\n{} finding(s) have no details here",
                3007 - included
            )),
            "{out:.200}"
        );
    }

    #[test]
    fn details_have_the_summary_layout_and_degrade_to_the_warning() {
        let all = findings("ansi_parser/crash-aa\nansi_parser/crash-bb\n", &targets());
        let fragment = |finding: &Finding, _: usize| {
            (finding.name == "crash-aa").then(|| "#### `ansi_parser/crash-aa`\n".to_owned())
        };
        let detector = vec!["ansi_parser".to_owned()];
        let out = render_details(&detector, &all, 0, 60_000, &fragment);
        assert_eq!(
            out,
            "\n**Warning:** no fork job ran through the xtask worker for: ansi_parser. \
             Fork-job crash logs were not kept; libFuzzer may have stopped re-running argv[0] for \
             fork jobs.\n\
             \n### Finding details\n\
             \n#### `ansi_parser/crash-aa`\n\
             \n1 finding(s) have no details here (not replayed, or over the size limit); see the \
             `replay/` and `worker-logs/` directories in the `fuzz-nightly-findings` artifact.\n"
        );
        // Too small for the section: only the warning remains; too small for
        // that: nothing.
        let warning_len = render_details(&detector, &[], 0, 60_000, &fragment).len();
        let tight = render_details(&detector, &all, 0, warning_len + 10, &fragment);
        assert_eq!(tight.len(), warning_len);
        assert_eq!(
            render_details(&detector, &all, 0, warning_len - 1, &fragment),
            ""
        );
        // No warning, no findings: nothing.
        assert_eq!(render_details(&[], &[], 0, 60_000, &fragment), "");
        // Findings but no fragments: the section says so.
        let none = render_details(&[], &all, 0, 60_000, &no_fragments);
        assert!(none.starts_with("\n### Finding details\n"), "{none}");
        assert!(
            none.contains("\n2 finding(s) have no details here"),
            "{none}"
        );
    }

    #[test]
    fn the_findings_table_ignores_odd_rows_and_the_detector_keeps_plain_names() {
        let rows = parse_table(
            "| target | findings |\n| --- | --- |\n| ansi_parser | 2 |\n| Bad Name | 1 |\n\
             | x | many |\n| terminal_state | 0 |\nnot a row\n",
        );
        let shown: Vec<(&str, &str)> = rows
            .iter()
            .map(|r| (r.target.as_str(), r.count.as_str()))
            .collect();
        assert_eq!(shown, [("ansi_parser", "2"), ("terminal_state", "0")]);

        let detector = parse_detector("ansi_parser\n\nBad\nwith space\n../x\nterminal_state\n");
        assert_eq!(detector, ["ansi_parser", "terminal_state"]);
        let many = lines_of(100, |n| format!("t{n}"));
        assert_eq!(parse_detector(&many).len(), MAX_DETECTOR_TARGETS);
    }

    #[test]
    fn the_run_url_is_one_short_clean_line() {
        assert_eq!(clean_url("  https://x/y\n"), "https://x/y");
        assert_eq!(
            clean_url("https://x\n# injected\u{1b}[2J"),
            "https://x# injected[2J"
        );
        assert_eq!(clean_url(&"u".repeat(5000)).len(), MAX_URL_BYTES);
    }

    #[cfg(unix)]
    #[test]
    fn only_plain_small_fragment_files_are_read() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let root = dir.path();
        let replay = root.join("ansi_parser").join(REPLAY_DIR_NAME);
        fs::create_dir_all(&replay).unwrap();
        fs::write(replay.join("crash-aa.md"), "fragment\n").unwrap();
        fs::write(replay.join("crash-big.md"), "x".repeat(500)).unwrap();
        fs::write(root.join("secret"), "secret\n").unwrap();
        std::os::unix::fs::symlink(root.join("secret"), replay.join("crash-link.md")).unwrap();
        let find = |name: &str| findings(&format!("ansi_parser/{name}\n"), &targets()).remove(0);

        assert_eq!(
            read_fragment(root, &find("crash-aa"), 100).as_deref(),
            Some("fragment\n")
        );
        assert_eq!(read_fragment(root, &find("crash-big"), 100), None);
        assert_eq!(read_fragment(root, &find("crash-link"), 100), None);
        assert_eq!(read_fragment(root, &find("crash-none"), 100), None);
    }

    #[test]
    fn a_missing_input_file_reads_as_empty() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        assert_eq!(read_optional(&dir.path().join("none")).unwrap(), "");
        let file = dir.path().join("f");
        fs::write(&file, "a\n").unwrap();
        assert_eq!(read_optional(&file).unwrap(), "a\n");
        assert!(read_optional(dir.path()).is_err());
    }
}
