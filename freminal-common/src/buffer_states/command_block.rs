// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Command-block storage types backing OSC 133 (FinalTerm/FTCS) shell
//! integration.
//!
//! A `CommandBlock` represents one user command's full lifecycle as derived
//! from `OSC 133 A` (prompt start), `B` (command input start), `C` (output
//! start), and `D` (command finished with optional exit code).  Blocks are
//! stored on the buffer alongside `prompt_rows` and surfaced through the
//! terminal snapshot.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use super::ftcs::{FinishStatus, MarkerKey};
use super::row_number::RowNumber;

/// Longest working directory a program may report, in bytes, whichever escape
/// sequence reports it.
///
/// Every command block names the directory its prompt was drawn in, so a long
/// path is kept for as long as the blocks are. 4096 is Linux's `PATH_MAX`, and
/// the limit file transfer has for a path; macOS allows 1024. A longer path is
/// refused. It is never shortened to fit: a shortened path names a different
/// directory, which is worse than naming none.
pub const MAX_REPORTED_CWD_BYTES: usize = 4096;

/// Process-global monotonic counter for allocating `CommandBlockId` values.
static NEXT_BLOCK_ID: AtomicU64 = AtomicU64::new(1);

/// Stable identifier for a `CommandBlock`, monotonically increasing for the life of the process.
///
/// Used by GUI view state to remember per-block UI state (fold/collapse, selection highlight)
/// across re-renders, and to correlate notification events with rendered blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CommandBlockId(pub u64);

impl CommandBlockId {
    /// Allocate the next monotonic id.  Process-global counter.
    #[must_use]
    pub fn next() -> Self {
        Self(NEXT_BLOCK_ID.fetch_add(1, Ordering::Relaxed))
    }
}

impl fmt::Display for CommandBlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// Lifecycle/status of a `CommandBlock`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandStatus {
    /// Command has started (OSC 133 A received) but no `D` yet.
    Running,
    /// Finished with exit code 0.
    Success,
    /// Finished with a non-zero exit code (carries the code).
    Failure(i32),
    /// Finished but no exit code was provided in the `D` marker.
    Unknown,
    /// The shell reported the command failed (`err=` on the `D` marker) with
    /// a value that is not a number, so there is no code to show.
    FailedWithoutCode,
}

impl fmt::Display for CommandStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Running => write!(f, "Running"),
            Self::Success => write!(f, "Success"),
            Self::Failure(code) => write!(f, "Failure({code})"),
            Self::Unknown => write!(f, "Unknown"),
            Self::FailedWithoutCode => write!(f, "Failed"),
        }
    }
}

/// Whether the shell said outright that a finished command failed.
///
/// Kept apart from [`CommandBlock::exit_code`], which stays "the number to
/// show": a `D` with `err=0` is a failure that has the code `0`, and one with
/// `err=CANCEL` is a failure with no code, neither of which the code alone can
/// say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FinishVerdict {
    /// The outcome follows from [`CommandBlock::exit_code`]: `0` is success,
    /// another number a failure, and no number is unknown.
    #[default]
    FromExitCode,
    /// The shell reported failure through `err=`.
    ReportedFailure,
}

/// A single shell command's full lifecycle.
#[derive(Debug, Clone)]
pub struct CommandBlock {
    /// Stable identifier, monotonically increasing for the life of the process.
    pub id: CommandBlockId,

    /// Which emitter opened the block and the application identifier its
    /// `A` marker carried.  Used to match the `B`, `C` and `D` markers that
    /// follow, rather than relying on "most-recent-open" heuristics.
    pub key: MarkerKey,

    /// Row of `OSC 133 A` (prompt start), as a stable [`RowNumber`] that
    /// survives scrollback eviction.  Convert to a retained
    /// index with the snapshot's `retained_index_of`; a number below the
    /// snapshot's `row_base` has been evicted.
    pub prompt_start_row: RowNumber,

    /// Row of `OSC 133 B` (end of prompt, start of user input).  May equal
    /// `prompt_start_row` for single-line prompts.  `None` until `B` is
    /// received.
    pub command_start_row: Option<RowNumber>,

    /// Row of `OSC 133 C` (output start / command executing).  `None` until
    /// `C` is received.
    pub output_start_row: Option<RowNumber>,

    /// Row of `OSC 133 D` (command finished).  `None` while the command is
    /// still running.
    pub end_row: Option<RowNumber>,

    /// Exit code from `OSC 133 D ; <code>`.  `None` if not yet finished or
    /// if the shell omitted the code.
    pub exit_code: Option<i32>,

    /// Whether the shell reported failure outright, rather than leaving it to
    /// [`Self::exit_code`].  See [`FinishVerdict`].
    pub verdict: FinishVerdict,

    /// Working directory the program had reported when the prompt started, at
    /// most [`MAX_REPORTED_CWD_BYTES`] bytes.
    ///
    /// Shared, not owned: consecutive blocks usually name the same directory,
    /// and every snapshot clones the blocks.
    pub cwd: Option<Arc<str>>,

    /// Wall-clock timestamp of prompt start (`OSC 133 A`).
    ///
    /// This is when the prompt was drawn, NOT when the command began
    /// executing — the interval between this and [`Self::executed_at`] is the
    /// time the user spent typing the command (and reading the previous
    /// output).  Do not use this for command-duration display; use
    /// [`Self::duration`], which measures from `executed_at`.
    pub started_at: SystemTime,

    /// Wall-clock timestamp of command execution start (`OSC 133 C`), if
    /// known.  `None` until `C` is received (or if the shell omits it).
    ///
    /// This is the anchor for command duration: the user's typing/thinking
    /// time at the prompt (`started_at` -> `executed_at`) is excluded.
    pub executed_at: Option<SystemTime>,

    /// Wall-clock timestamp of command-finished (`OSC 133 D`), if known.
    pub finished_at: Option<SystemTime>,
}

impl CommandBlock {
    /// Construct a fresh block at the given prompt row, with the given cwd and
    /// marker key, started right now (`SystemTime::now()`).
    /// Allocates a new `CommandBlockId`.
    #[must_use]
    pub fn new_running(prompt_start_row: RowNumber, cwd: Option<Arc<str>>, key: MarkerKey) -> Self {
        Self {
            id: CommandBlockId::next(),
            key,
            prompt_start_row,
            command_start_row: None,
            output_start_row: None,
            end_row: None,
            exit_code: None,
            verdict: FinishVerdict::FromExitCode,
            cwd,
            started_at: SystemTime::now(),
            executed_at: None,
            finished_at: None,
        }
    }

    /// Record how the block finished, from the `D` marker's status.  Sets
    /// `exit_code` and `verdict`; leaves the finish time and row to the caller.
    pub const fn record_finish(&mut self, status: FinishStatus) {
        self.exit_code = status.exit_code();
        self.verdict = match status {
            FinishStatus::Code(_) | FinishStatus::NoCode => FinishVerdict::FromExitCode,
            FinishStatus::Failed(_) | FinishStatus::FailedNoCode => FinishVerdict::ReportedFailure,
        };
    }

    /// Status derived from `finished_at`, `verdict` and `exit_code`.
    ///
    /// - `finished_at` is `None` ⇒ [`CommandStatus::Running`]
    /// - `verdict` is [`FinishVerdict::ReportedFailure`] ⇒ `Failure(n)` when
    ///   there is a code `n` (even `0`), else [`CommandStatus::FailedWithoutCode`]
    /// - `exit_code == Some(0)` ⇒ [`CommandStatus::Success`]
    /// - `exit_code == Some(n)` where `n != 0` ⇒ `Failure(n)`
    /// - no `exit_code` ⇒ [`CommandStatus::Unknown`]
    #[must_use]
    pub const fn status(&self) -> CommandStatus {
        match (self.finished_at, self.verdict, self.exit_code) {
            (None, _, _) => CommandStatus::Running,
            (Some(_), FinishVerdict::FromExitCode, Some(0)) => CommandStatus::Success,
            (Some(_), _, Some(n)) => CommandStatus::Failure(n),
            (Some(_), FinishVerdict::ReportedFailure, None) => CommandStatus::FailedWithoutCode,
            (Some(_), FinishVerdict::FromExitCode, None) => CommandStatus::Unknown,
        }
    }

    /// Whether the block is still open: no `D` (or implicit close) has
    /// finished it, so `finished_at` is `None`.  This is the same predicate as
    /// `status() == CommandStatus::Running`.  It deliberately does not look at
    /// `end_row`, which is cleared when a block finished on the alternate
    /// screen loses its alternate row number.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.finished_at.is_none()
    }

    /// Whether a command actually executed in this block.
    ///
    /// True iff `OSC 133 C` (output/execution start) was received, i.e.
    /// [`Self::executed_at`] is `Some`.  A block where the user pressed
    /// Ctrl-C at an idle prompt — `OSC 133 A` then `OSC 133 D` with no
    /// intervening `C` — never executed a command and reports `false`.
    ///
    /// This is the signal that distinguishes a real (possibly instant)
    /// command from an aborted prompt: the duration overlay and the
    /// command-finished notification are both suppressed when this is
    /// `false`.
    #[must_use]
    pub const fn executed(&self) -> bool {
        self.executed_at.is_some()
    }

    /// Command execution duration if a command executed and finished; `None`
    /// while still running, if no command executed, or if `SystemTime`
    /// arithmetic fails (clock skew).
    ///
    /// Measured from [`Self::executed_at`] (`OSC 133 C`, command-execution
    /// start) to [`Self::finished_at`] (`OSC 133 D`).  This deliberately
    /// excludes the time the user spent typing the command at the prompt
    /// (`started_at` -> `executed_at`); measuring from `started_at` would
    /// report multi-second durations for instant commands whenever the user
    /// paused at the prompt.
    ///
    /// Returns `None` when no `OSC 133 C` was received ([`Self::executed`] is
    /// `false`): such a block represents a prompt that was aborted (Ctrl-C)
    /// before any command ran, so there is no execution interval to report.
    /// Reporting a duration here would measure prompt-idle time, not command
    /// time.
    #[must_use]
    pub fn duration(&self) -> Option<Duration> {
        let finished = self.finished_at?;
        let executed = self.executed_at?;
        finished.duration_since(executed).ok()
    }

    /// Row range covered by this block: `(start, end)`.  `end` is `None`
    /// while running.  `start` is always `prompt_start_row`.
    #[must_use]
    pub const fn row_range(&self) -> (RowNumber, Option<RowNumber>) {
        (self.prompt_start_row, self.end_row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    // ── CommandBlockId ───────────────────────────────────────────────────

    #[test]
    fn id_next_is_strictly_increasing() {
        let a = CommandBlockId::next();
        let b = CommandBlockId::next();
        let c = CommandBlockId::next();
        assert!(a < b, "expected {a} < {b}");
        assert!(b < c, "expected {b} < {c}");
    }

    #[test]
    fn id_display_formats_with_hash_prefix() {
        assert_eq!(CommandBlockId(1).to_string(), "#1");
        assert_eq!(CommandBlockId(2).to_string(), "#2");
        assert_eq!(CommandBlockId(42).to_string(), "#42");
    }

    // ── CommandStatus Display ────────────────────────────────────────────

    #[test]
    fn status_display_running() {
        assert_eq!(CommandStatus::Running.to_string(), "Running");
    }

    #[test]
    fn status_display_success() {
        assert_eq!(CommandStatus::Success.to_string(), "Success");
    }

    #[test]
    fn status_display_failure() {
        assert_eq!(CommandStatus::Failure(127).to_string(), "Failure(127)");
        assert_eq!(CommandStatus::Failure(1).to_string(), "Failure(1)");
        assert_eq!(CommandStatus::Failure(-1).to_string(), "Failure(-1)");
    }

    #[test]
    fn status_display_unknown() {
        assert_eq!(CommandStatus::Unknown.to_string(), "Unknown");
    }

    // ── CommandBlock::new_running ────────────────────────────────────────

    #[test]
    fn new_running_initializes_fields() {
        let before = SystemTime::now();
        let block = CommandBlock::new_running(
            RowNumber::new(7),
            Some("/home/user".into()),
            MarkerKey::freminal("test-aid"),
        );
        let after = SystemTime::now();

        assert_eq!(block.prompt_start_row, RowNumber::new(7));
        assert_eq!(block.cwd.as_deref(), Some("/home/user"));
        assert_eq!(block.key, MarkerKey::freminal("test-aid"));
        assert!(
            block.started_at >= before && block.started_at <= after,
            "started_at should be recent"
        );
        assert!(block.finished_at.is_none());
        assert!(block.exit_code.is_none());
        assert!(block.command_start_row.is_none());
        assert!(block.output_start_row.is_none());
        assert!(block.end_row.is_none());
    }

    #[test]
    fn new_running_allocates_unique_ids() {
        let b1 = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("aid-a"));
        let b2 = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("aid-b"));
        assert_ne!(b1.id, b2.id, "each block must get a unique id");
    }

    #[test]
    fn new_running_preserves_cwd_none() {
        let block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("aid-c"));
        assert!(block.cwd.is_none());
    }

    #[test]
    fn new_running_stores_key() {
        let block = CommandBlock::new_running(
            RowNumber::ZERO,
            None,
            MarkerKey::freminal("my-correlation-id"),
        );
        assert_eq!(block.key, MarkerKey::freminal("my-correlation-id"));
    }

    // ── status() ────────────────────────────────────────────────────────

    #[test]
    fn status_fresh_block_is_running() {
        let block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        assert_eq!(block.status(), CommandStatus::Running);
    }

    #[test]
    fn status_finished_exit_0_is_success() {
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        block.finished_at = Some(SystemTime::now());
        block.exit_code = Some(0);
        assert_eq!(block.status(), CommandStatus::Success);
    }

    #[test]
    fn status_finished_exit_1_is_failure() {
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        block.finished_at = Some(SystemTime::now());
        block.exit_code = Some(1);
        assert_eq!(block.status(), CommandStatus::Failure(1));
    }

    #[test]
    fn status_finished_exit_negative_is_failure() {
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        block.finished_at = Some(SystemTime::now());
        block.exit_code = Some(-1);
        assert_eq!(block.status(), CommandStatus::Failure(-1));
    }

    #[test]
    fn status_finished_no_exit_code_is_unknown() {
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        block.finished_at = Some(SystemTime::now());
        block.exit_code = None;
        assert_eq!(block.status(), CommandStatus::Unknown);
    }

    // ── record_finish() and the reported-failure verdict ────────────────

    fn finished_with(status: FinishStatus) -> CommandBlock {
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        block.finished_at = Some(SystemTime::now());
        block.record_finish(status);
        block
    }

    #[test]
    fn record_finish_maps_every_status_to_a_command_status() {
        assert_eq!(
            finished_with(FinishStatus::Code(0)).status(),
            CommandStatus::Success
        );
        assert_eq!(
            finished_with(FinishStatus::Code(3)).status(),
            CommandStatus::Failure(3)
        );
        assert_eq!(
            finished_with(FinishStatus::NoCode).status(),
            CommandStatus::Unknown
        );
        assert_eq!(
            finished_with(FinishStatus::Failed(0)).status(),
            CommandStatus::Failure(0)
        );
        assert_eq!(
            finished_with(FinishStatus::Failed(2)).status(),
            CommandStatus::Failure(2)
        );
        assert_eq!(
            finished_with(FinishStatus::FailedNoCode).status(),
            CommandStatus::FailedWithoutCode
        );
    }

    #[test]
    fn record_finish_keeps_exit_code_as_the_number_to_show() {
        assert_eq!(finished_with(FinishStatus::Failed(0)).exit_code, Some(0));
        assert_eq!(finished_with(FinishStatus::FailedNoCode).exit_code, None);
    }

    #[test]
    fn a_running_block_is_running_whatever_its_verdict() {
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        block.record_finish(FinishStatus::FailedNoCode);
        assert_eq!(block.status(), CommandStatus::Running);
    }

    #[test]
    fn failed_without_code_displays_as_failed() {
        assert_eq!(CommandStatus::FailedWithoutCode.to_string(), "Failed");
    }

    // ── is_open() ───────────────────────────────────────────────────────

    #[test]
    fn is_open_follows_finished_at_not_end_row() {
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        assert!(block.is_open());
        // A finished block whose end_row was cleared stays finished.
        block.finished_at = Some(SystemTime::now());
        block.end_row = None;
        assert!(!block.is_open());
        assert_ne!(block.status(), CommandStatus::Running);
        // An end_row alone does not close a block.
        block.finished_at = None;
        block.end_row = Some(RowNumber::new(3));
        assert!(block.is_open());
    }

    // ── duration() ──────────────────────────────────────────────────────

    #[test]
    fn duration_running_is_none() {
        let block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        assert!(block.duration().is_none());
    }

    #[test]
    fn duration_finished_after_start_is_some_positive() {
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        // A command executed (C received) right at prompt start, ran 500ms.
        block.executed_at = Some(block.started_at);
        block.finished_at = Some(block.started_at + Duration::from_millis(500));
        match block.duration() {
            Some(dur) => {
                assert!(dur > Duration::ZERO, "duration should be positive");
                assert_eq!(dur, Duration::from_millis(500));
            }
            None => panic!("expected Some duration but got None"),
        }
    }

    #[test]
    fn duration_clock_skew_is_none() {
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        // Command executed, but finished_at is before executed_at — clock skew.
        block.executed_at = Some(block.started_at);
        block.finished_at = Some(block.started_at - Duration::from_secs(1));
        assert!(
            block.duration().is_none(),
            "clock skew should produce None duration"
        );
    }

    #[test]
    fn duration_measures_from_executed_at_not_started_at() {
        // Regression: an instant command after a long pause at the
        // prompt must report only the execution time (C->D), not the time
        // the user spent typing/reading (A->C->D).
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        // User sat at the prompt for 30 s before the command executed...
        block.executed_at = Some(block.started_at + Duration::from_secs(30));
        // ...and the command itself took 5 ms.
        block.finished_at =
            Some(block.started_at + Duration::from_secs(30) + Duration::from_millis(5));
        match block.duration() {
            Some(dur) => assert_eq!(
                dur,
                Duration::from_millis(5),
                "duration must be C->D (5ms), not A->D"
            ),
            None => panic!("expected Some duration"),
        }
    }

    #[test]
    fn duration_is_none_when_executed_at_missing() {
        // Regression: when no `OSC 133 C` was received
        // (executed_at is None) the prompt was aborted (Ctrl-C) before any
        // command ran.  There is no execution interval, so duration() must
        // report None rather than measuring prompt-idle time from
        // started_at.
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        assert!(block.executed_at.is_none());
        // User idled 30s at the prompt then pressed Ctrl-C.
        block.finished_at = Some(block.started_at + Duration::from_secs(30));
        assert!(
            block.duration().is_none(),
            "an unexecuted (Ctrl-C) block must not report a duration"
        );
    }

    // ── executed() ──────────────────────────────────────────────────────

    #[test]
    fn executed_false_until_output_start_received() {
        // Fresh block: only A received.
        let block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        assert!(!block.executed(), "block with no C marker has not executed");
    }

    #[test]
    fn executed_true_once_executed_at_set() {
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        block.executed_at = Some(block.started_at + Duration::from_secs(1));
        assert!(block.executed(), "block with a C marker has executed");
    }

    #[test]
    fn executed_unaffected_by_finish_without_c() {
        // A -> D with no C (Ctrl-C on idle prompt) stays "not executed".
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        block.finished_at = Some(block.started_at + Duration::from_secs(5));
        block.exit_code = Some(130);
        assert!(
            !block.executed(),
            "finishing without a C marker does not mark a block as executed"
        );
    }

    #[test]
    fn duration_clock_skew_against_executed_at_is_none() {
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f1"));
        block.executed_at = Some(block.started_at + Duration::from_secs(2));
        // finished_at before executed_at — skew relative to the new anchor.
        block.finished_at = Some(block.started_at + Duration::from_secs(1));
        assert!(
            block.duration().is_none(),
            "finished before executed should produce None"
        );
    }

    // ── row_range() ──────────────────────────────────────────────────────

    #[test]
    fn row_range_running_block() {
        let block = CommandBlock::new_running(RowNumber::new(5), None, MarkerKey::freminal("f1"));
        assert_eq!(block.row_range(), (RowNumber::new(5), None));
    }

    #[test]
    fn row_range_finished_block() {
        let mut block =
            CommandBlock::new_running(RowNumber::new(5), None, MarkerKey::freminal("f1"));
        block.end_row = Some(RowNumber::new(12));
        assert_eq!(
            block.row_range(),
            (RowNumber::new(5), Some(RowNumber::new(12)))
        );
    }
}
