// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! How the replay of one finding ended, and how that reads in a report.

use std::process::ExitStatus;

use super::super::{
    artifacts::FindingKind,
    exit::{classify_exit, finding_description, terminating_signal, RunEnd},
};

/// What a finding's replay showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    /// The replay ended with a libFuzzer finding code.
    Reproduced {
        /// What the code means: `crash`, `timeout` or `out-of-memory`.
        what: &'static str,
        /// The exit code.
        code: i32,
    },
    /// The input ran cleanly when replayed on its own.
    NotReproduced,
    /// A slow unit that ran cleanly: how long the replay took. Running cleanly
    /// is expected of it, so the time is what there is to report.
    Timed {
        /// The duration libFuzzer printed, in milliseconds.
        millis: u64,
    },
    /// The replay could not be judged: the process was killed, ended in an
    /// unexpected way, or the artifact is gone.
    ReplayFailed(String),
    /// No replay was attempted.
    NotReplayed(String),
}

/// Judge a finished replay from its exit status.
pub(super) fn classify_replay(status: ExitStatus) -> Outcome {
    match (status.code(), terminating_signal(status)) {
        (None, Some(signal)) => Outcome::ReplayFailed(format!("killed by signal {signal}")),
        (code, _) => match classify_exit(code) {
            RunEnd::Clean => Outcome::NotReproduced,
            RunEnd::Findings(code) => Outcome::Reproduced {
                what: finding_description(code),
                code,
            },
            RunEnd::InfraFailure(why) => Outcome::ReplayFailed(why),
        },
    }
}

/// The duration in a line libFuzzer prints after running one input file:
/// `Executed <path> in <N> ms`.
///
/// The line is untrusted text. The path may itself contain spaces and ` in `,
/// so the number is taken from the end, and only ASCII digits are accepted.
fn executed_millis(line: &str) -> Option<u64> {
    let (_, digits) = line
        .strip_prefix("Executed ")?
        .strip_suffix(" ms")?
        .rsplit_once(" in ")?;
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The outcome of a slow unit whose replay ended cleanly with `output`: the
/// duration on the last `Executed` line.
pub(super) fn timed_outcome(output: &str) -> Outcome {
    output.lines().rev().find_map(executed_millis).map_or_else(
        || Outcome::ReplayFailed("the replay printed no duration".to_owned()),
        |millis| Outcome::Timed { millis },
    )
}

/// `millis` as seconds with one decimal, rounded half up.
fn seconds(millis: u64) -> String {
    let tenths = millis / 100 + u64::from(millis % 100 >= 50);
    format!("{}.{} s", tenths / 10, tenths % 10)
}

/// What a finding of `kind` is expected to replay as. A slow unit is expected
/// to run cleanly, so any finding code differs from how it was found.
const fn expected_description(kind: FindingKind) -> Option<&'static str> {
    match kind {
        // `LeakSanitizer` reports leaks through libFuzzer's error exit code.
        FindingKind::Crash | FindingKind::Leak => Some("crash"),
        FindingKind::Oom => Some("out-of-memory"),
        FindingKind::Timeout => Some("timeout"),
        FindingKind::SlowUnit => None,
    }
}

/// How an artifact of `kind` is described in a report.
const fn found_as(kind: FindingKind) -> &'static str {
    match kind {
        FindingKind::Crash => "crash",
        FindingKind::Oom => "out-of-memory",
        FindingKind::Timeout => "timeout",
        FindingKind::Leak => "leak",
        FindingKind::SlowUnit => "slow unit",
    }
}

impl Outcome {
    /// The sentence that states the outcome, for the artifact of `kind`.
    ///
    /// No text from the replay's output goes in: the reasons are fixed or built
    /// from numbers.
    pub(super) fn sentence(&self, kind: FindingKind) -> String {
        match self {
            Self::Reproduced { what, code } => {
                let differs = expected_description(kind) != Some(*what);
                if differs {
                    format!(
                        "reproduced as {what} (exit code {code}; found as {})",
                        found_as(kind)
                    )
                } else {
                    format!("reproduced as {what} (exit code {code})")
                }
            }
            Self::NotReproduced => {
                "did not reproduce: the input ran cleanly when replayed on its own (exit code 0)"
                    .to_owned()
            }
            Self::Timed { millis } => {
                format!("ran in {} when replayed on its own", seconds(*millis))
            }
            Self::ReplayFailed(why) => format!("replay failed: {why}"),
            Self::NotReplayed(why) => format!("not replayed: {why}"),
        }
    }

    /// A few words for the summary table.
    pub(super) fn short(&self) -> String {
        match self {
            Self::Reproduced { what, .. } => format!("reproduced ({what})"),
            Self::NotReproduced => "did not reproduce".to_owned(),
            Self::Timed { millis } => format!("ran in {}", seconds(*millis)),
            Self::ReplayFailed(_) => "replay failed".to_owned(),
            Self::NotReplayed(_) => "not replayed".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn status(code: i32) -> ExitStatus {
        use std::os::unix::process::ExitStatusExt;
        // The raw wait status of a normal exit holds the code in bits 8..16.
        ExitStatus::from_raw(code << 8)
    }

    #[cfg(unix)]
    fn signalled(signal: i32) -> ExitStatus {
        use std::os::unix::process::ExitStatusExt;
        ExitStatus::from_raw(signal)
    }

    #[cfg(unix)]
    #[test]
    fn each_exit_is_classified() {
        assert_eq!(classify_replay(status(0)), Outcome::NotReproduced);
        for (code, what) in [(77, "crash"), (70, "timeout"), (71, "out-of-memory")] {
            assert_eq!(
                classify_replay(status(code)),
                Outcome::Reproduced { what, code }
            );
        }
        assert_eq!(
            classify_replay(signalled(9)),
            Outcome::ReplayFailed("killed by signal 9".to_owned())
        );
        let interrupted = classify_replay(status(72));
        assert!(
            matches!(&interrupted, Outcome::ReplayFailed(why) if why.contains("interrupted")),
            "{interrupted:?}"
        );
        for code in [1, 2, 134, 255] {
            let outcome = classify_replay(status(code));
            assert!(
                matches!(&outcome, Outcome::ReplayFailed(why)
                    if why.contains(&format!("unexpected code {code}"))),
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn sentences_state_each_outcome() {
        let crash = Outcome::Reproduced {
            what: "crash",
            code: 77,
        };
        assert_eq!(
            crash.sentence(FindingKind::Crash),
            "reproduced as crash (exit code 77)"
        );
        assert_eq!(
            crash.sentence(FindingKind::Leak),
            "reproduced as crash (exit code 77)"
        );
        assert_eq!(
            crash.sentence(FindingKind::Timeout),
            "reproduced as crash (exit code 77; found as timeout)"
        );
        let oom = Outcome::Reproduced {
            what: "out-of-memory",
            code: 71,
        };
        assert_eq!(
            oom.sentence(FindingKind::Crash),
            "reproduced as out-of-memory (exit code 71; found as crash)"
        );
        assert!(Outcome::NotReproduced
            .sentence(FindingKind::Crash)
            .starts_with("did not reproduce"));
        assert_eq!(
            Outcome::ReplayFailed("the artifact file is missing".to_owned())
                .sentence(FindingKind::Crash),
            "replay failed: the artifact file is missing"
        );
        assert_eq!(
            Outcome::NotReplayed("the target did not build".to_owned())
                .sentence(FindingKind::SlowUnit),
            "not replayed: the target did not build"
        );
    }

    #[test]
    fn a_slow_unit_that_times_out_or_crashes_says_how_it_was_found() {
        for (what, code) in [("timeout", 70), ("crash", 77), ("out-of-memory", 71)] {
            assert_eq!(
                Outcome::Reproduced { what, code }.sentence(FindingKind::SlowUnit),
                format!("reproduced as {what} (exit code {code}; found as slow unit)")
            );
        }
    }

    #[test]
    fn a_duration_reads_in_seconds_with_one_decimal() {
        for (millis, text) in [
            (0, "0.0 s"),
            (49, "0.0 s"),
            (50, "0.1 s"),
            (3_901, "3.9 s"),
            (3_950, "4.0 s"),
            (12_000, "12.0 s"),
            (u64::MAX, "18446744073709551.6 s"),
        ] {
            let timed = Outcome::Timed { millis };
            assert_eq!(timed.short(), format!("ran in {text}"));
            assert_eq!(
                timed.sentence(FindingKind::SlowUnit),
                format!("ran in {text} when replayed on its own")
            );
        }
    }

    #[test]
    fn the_last_executed_line_gives_the_duration() {
        let output = "Executed /a/first in 12 ms\r\n\
                      noise\n\
                      Executed /a dir/in 5 ms/slow-unit-1 in 3901 ms\r\n\
                      *** NOTE: fuzzing was not performed\n";
        assert_eq!(timed_outcome(output), Outcome::Timed { millis: 3901 });
    }

    #[test]
    fn output_without_a_well_formed_duration_is_a_failed_replay() {
        for output in [
            "",
            "fine\n",
            "Executed /a in ms\n",
            "Executed /a in  ms\n",
            "Executed /a in -1 ms\n",
            "Executed /a in +1 ms\n",
            "Executed /a in 1.5 ms\n",
            "Executed /a in 99999999999999999999 ms\n",
            "x Executed /a in 1 ms\n",
            "Executed /a in 1 s\n",
        ] {
            assert_eq!(
                timed_outcome(output),
                Outcome::ReplayFailed("the replay printed no duration".to_owned()),
                "{output:?}"
            );
        }
    }

    #[test]
    fn short_labels_name_the_outcome() {
        assert_eq!(
            Outcome::Reproduced {
                what: "timeout",
                code: 70
            }
            .short(),
            "reproduced (timeout)"
        );
        assert_eq!(Outcome::NotReproduced.short(), "did not reproduce");
        assert_eq!(
            Outcome::ReplayFailed(String::new()).short(),
            "replay failed"
        );
        assert_eq!(Outcome::NotReplayed(String::new()).short(), "not replayed");
    }
}
