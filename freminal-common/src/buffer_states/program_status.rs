// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Program Status Protocol (OSC 7501) types and limits.
//!
//! A program reports what it is doing (idle, working, blocked on the user,
//! done, failed) with `OSC 7501 ; key=value(:key=value)* ST`, and the terminal
//! keeps one record per `id`. This module owns the validated vocabulary of that
//! protocol: the identifiers, the state and its state-dependent details, the
//! two kinds of command, and the hard limits of the specification's "Limits"
//! table. The wire parser lives in the terminal-emulator crate.
//!
//! Specification: the Program Status Protocol, revision 0.4
//! (<https://www.superlogical.com/rex/docs/build/program-status>).
//!
//! Every constructor validates, so a value of one of these types is known to
//! satisfy the grammar: an [`ProgramStatusId`] cannot hold an empty segment and
//! a [`ProgramStatusApp`] cannot exceed 32 bytes.

use std::fmt;

/// Whole sequence, `OSC` through `ST`, in bytes (spec, Limits table).
pub const MAX_PROGRAM_STATUS_SEQUENCE_BYTES: usize = 4096;

/// Bytes of framing around an OSC body: `ESC ]` before it, `ESC \` after it.
pub const PROGRAM_STATUS_FRAMING_BYTES: usize = 4;

/// Longest key, in bytes (spec, Limits table).
pub const MAX_PROGRAM_STATUS_KEY_BYTES: usize = 16;

/// Longest `msg` value as sent (base64), in bytes (spec, Limits table). The
/// spec requires checking the encoded size before decoding.
pub const MAX_PROGRAM_STATUS_MSG_ENCODED_BYTES: usize = 2732;

/// Longest `msg` after base64 decoding, in bytes (spec, Limits table).
pub const MAX_PROGRAM_STATUS_MSG_DECODED_BYTES: usize = 2048;

/// Longest `title` value as sent (base64), in bytes (spec, Limits table).
pub const MAX_PROGRAM_STATUS_TITLE_ENCODED_BYTES: usize = 256;

/// Longest `title` after base64 decoding, in bytes (spec, Limits table).
pub const MAX_PROGRAM_STATUS_TITLE_DECODED_BYTES: usize = 192;

/// Longest `app` value, in bytes (spec, Limits table).
pub const MAX_PROGRAM_STATUS_APP_BYTES: usize = 32;

/// Longest `id` in total, separators included, in bytes (spec, Limits table).
pub const MAX_PROGRAM_STATUS_ID_BYTES: usize = 128;

/// Longest single `id` segment, in bytes (spec, Limits table).
pub const MAX_PROGRAM_STATUS_ID_SEGMENT_BYTES: usize = 32;

/// Deepest `id`, in segments (spec, Limits table).
pub const MAX_PROGRAM_STATUS_ID_DEPTH: usize = 8;

/// Records a terminal stores (spec, Limits table; the spec requires at least
/// 64). Past this the least recently updated record is evicted.
pub const MAX_PROGRAM_STATUS_RECORDS: usize = 256;

/// Whether `byte` is in `[A-Za-z0-9_.+-]`, the character set of an `id`
/// segment and of `app`.
const fn is_name_byte(byte: u8) -> bool {
    matches!(byte, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'+' | b'-')
}

/// A validated record id: `segment ("/" segment)*`, each segment
/// `[A-Za-z0-9_.+-]{1,32}`, at most 8 segments and 128 bytes in all.
///
/// The root record has no id, so this type never represents it; reports for
/// the root carry `None`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProgramStatusId(String);

impl ProgramStatusId {
    /// Parse and validate an id. Returns `None` for anything that does not
    /// match the grammar or exceeds a limit: an empty id, an empty segment
    /// (`a//b`, a leading or trailing `/`), a segment over 32 bytes, more than
    /// 8 segments, more than 128 bytes, or a byte outside the segment set.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty() || bytes.len() > MAX_PROGRAM_STATUS_ID_BYTES {
            return None;
        }

        let mut depth = 0_usize;
        for segment in bytes.split(|&b| b == b'/') {
            depth += 1;
            if depth > MAX_PROGRAM_STATUS_ID_DEPTH
                || segment.is_empty()
                || segment.len() > MAX_PROGRAM_STATUS_ID_SEGMENT_BYTES
                || !segment.iter().copied().all(is_name_byte)
            {
                return None;
            }
        }

        // Every byte passed `is_name_byte` or is `/`, so this is ASCII.
        String::from_utf8(bytes.to_vec()).ok().map(Self)
    }

    /// The id as text, segments joined by `/`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The segments, outermost first.
    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }

    /// Every ancestor id, nearest first: `a/b/c` yields `a/b` then `a`. The
    /// root record is the ancestor of all of them and is not yielded.
    pub fn ancestors(&self) -> impl Iterator<Item = &str> {
        self.0.rmatch_indices('/').map(|(index, _)| {
            // `index` is the byte offset of an ASCII `/`, so it is a char
            // boundary; the fallback is unreachable.
            self.0.get(..index).unwrap_or_default()
        })
    }

    /// Whether this id is strictly beneath `ancestor`: `build/test` is a
    /// descendant of `build`, but `build` is not a descendant of itself and
    /// `buildx` is not a descendant of `build`.
    #[must_use]
    pub fn is_descendant_of(&self, ancestor: &Self) -> bool {
        self.0
            .strip_prefix(ancestor.0.as_str())
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

impl fmt::Display for ProgramStatusId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A validated `app` value: `[A-Za-z0-9_.+-]{1,32}`, the stable identifier of
/// a program (`cargo`, `terraform`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProgramStatusApp(String);

impl ProgramStatusApp {
    /// Parse and validate an app identifier. Returns `None` when empty, over
    /// 32 bytes, or containing a byte outside `[A-Za-z0-9_.+-]`.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty()
            || bytes.len() > MAX_PROGRAM_STATUS_APP_BYTES
            || !bytes.iter().copied().all(is_name_byte)
        {
            return None;
        }

        // Every byte passed `is_name_byte`, so this is ASCII.
        String::from_utf8(bytes.to_vec()).ok().map(Self)
    }

    /// The identifier as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProgramStatusApp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a blocked program is waiting for (`kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockedKind {
    /// Approval to do something.
    Permission,
    /// The user must type an answer.
    Question,
    /// A login, token, or credential.
    Auth,
}

impl BlockedKind {
    /// Parse a `kind` value. An unrecognised value is `None`, which the spec
    /// treats as absent.
    #[must_use]
    pub const fn parse(value: &[u8]) -> Option<Self> {
        match value {
            b"permission" => Some(Self::Permission),
            b"question" => Some(Self::Question),
            b"auth" => Some(Self::Auth),
            _ => None,
        }
    }
}

/// How far along a `working` or `blocked` program is (`progress`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Progress {
    /// Busy with no percentage to report. This is also what an absent or
    /// unusable `progress` value means.
    Indeterminate,
    /// A percentage, `0..=100`. Build it with [`Progress::from_percent`].
    Percent(u8),
}

impl Progress {
    /// The highest percentage.
    pub const MAX_PERCENT: u8 = 100;

    /// A percentage progress, or `None` above 100.
    #[must_use]
    pub const fn from_percent(percent: u8) -> Option<Self> {
        if percent <= Self::MAX_PERCENT {
            Some(Self::Percent(percent))
        } else {
            None
        }
    }
}

/// The state a report asks for. `kind` and `progress` exist only on the states
/// the spec allows them on, so a report cannot carry a `kind` on `done`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReportedState {
    /// At rest, waiting for the user's next instruction.
    Idle,
    /// Running.
    Working {
        /// How far along it is.
        progress: Progress,
    },
    /// Cannot continue until the user does something.
    Blocked {
        /// What it is waiting for, when the report said.
        kind: Option<BlockedKind>,
        /// How far along it is.
        progress: Progress,
    },
    /// Finished a piece of work the user has not seen yet.
    Done,
    /// Failed and stopped.
    Error,
}

/// One accepted report: either a record to store, or a removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgramStatusReport {
    /// Replace the record addressed by `id` (the root record when `None`).
    Set {
        /// The record addressed; `None` is the root record.
        id: Option<ProgramStatusId>,
        /// The reported state.
        state: ReportedState,
        /// Stable program identifier, when given and valid.
        app: Option<ProgramStatusApp>,
        /// Short human-readable label, decoded and free of control characters.
        title: Option<String>,
        /// One human-readable line, decoded and free of control characters.
        msg: Option<String>,
    },
    /// `state=clear`: remove the record `id` and everything beneath it, or
    /// every record when `id` is `None`.
    Clear {
        /// The record to remove; `None` removes every record.
        id: Option<ProgramStatusId>,
    },
}

/// A fully validated `OSC 7501` sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgramStatusCommand {
    /// `OSC 7501 ; ? ST`: feature detection.
    Query,
    /// A report to apply.
    Report(ProgramStatusReport),
}

/// Formats a command without its free text: only the lengths of `title` and
/// `msg` appear, so the output is safe in a log line.
impl fmt::Display for ProgramStatusCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Query => write!(f, "Query"),
            Self::Report(ProgramStatusReport::Clear { id }) => {
                write!(
                    f,
                    "Clear(id={:?})",
                    id.as_ref().map(ProgramStatusId::as_str)
                )
            }
            Self::Report(ProgramStatusReport::Set {
                id,
                state,
                app,
                title,
                msg,
            }) => write!(
                f,
                "Set(id={:?}, state={state:?}, app={:?}, title_len={:?}, msg_len={:?})",
                id.as_ref().map(ProgramStatusId::as_str),
                app.as_ref().map(ProgramStatusApp::as_str),
                title.as_ref().map(String::len),
                msg.as_ref().map(String::len),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(text: &str) -> ProgramStatusId {
        ProgramStatusId::parse(text.as_bytes()).expect("valid id")
    }

    #[test]
    fn id_accepts_the_segment_character_set() {
        for text in ["a", "A-z_0.9+", "build/test", "a/b/c/d/e/f/g/h"] {
            assert_eq!(id(text).as_str(), text);
        }
    }

    #[test]
    fn id_rejects_bad_shapes() {
        for text in [
            "", "/", "a/", "/a", "a//b", "a b", "a:b", "a,b", "a=b", "a;b", "é", "a/é",
        ] {
            assert_eq!(ProgramStatusId::parse(text.as_bytes()), None, "{text:?}");
        }
    }

    #[test]
    fn id_segment_length_boundary() {
        let at = "s".repeat(MAX_PROGRAM_STATUS_ID_SEGMENT_BYTES);
        assert!(ProgramStatusId::parse(at.as_bytes()).is_some());
        let over = "s".repeat(MAX_PROGRAM_STATUS_ID_SEGMENT_BYTES + 1);
        assert_eq!(ProgramStatusId::parse(over.as_bytes()), None);
    }

    #[test]
    fn id_depth_boundary() {
        let at = ["d"; MAX_PROGRAM_STATUS_ID_DEPTH].join("/");
        assert!(ProgramStatusId::parse(at.as_bytes()).is_some());
        let over = ["d"; MAX_PROGRAM_STATUS_ID_DEPTH + 1].join("/");
        assert_eq!(ProgramStatusId::parse(over.as_bytes()), None);
    }

    #[test]
    fn id_total_length_boundary() {
        // Four 32-byte segments and three separators is 131 bytes: shrink the
        // last segment to land exactly on the cap, then one over it.
        let seg = "s".repeat(MAX_PROGRAM_STATUS_ID_SEGMENT_BYTES);
        let fixed = 3 * (MAX_PROGRAM_STATUS_ID_SEGMENT_BYTES + 1);
        let last = "t".repeat(MAX_PROGRAM_STATUS_ID_BYTES - fixed);
        let at = format!("{seg}/{seg}/{seg}/{last}");
        assert_eq!(at.len(), MAX_PROGRAM_STATUS_ID_BYTES);
        assert!(ProgramStatusId::parse(at.as_bytes()).is_some());
        let over = format!("{at}t");
        assert_eq!(over.len(), MAX_PROGRAM_STATUS_ID_BYTES + 1);
        assert_eq!(ProgramStatusId::parse(over.as_bytes()), None);
    }

    #[test]
    fn id_ancestors_are_nearest_first() {
        let nested = id("a/b/c");
        let ancestors: Vec<&str> = nested.ancestors().collect();
        assert_eq!(ancestors, ["a/b", "a"]);
        assert_eq!(id("a").ancestors().count(), 0);
        assert_eq!(id("a/b/c").segments().collect::<Vec<_>>(), ["a", "b", "c"]);
    }

    #[test]
    fn id_descendant_is_strict_and_segment_aligned() {
        assert!(id("build/test").is_descendant_of(&id("build")));
        assert!(id("a/b/c").is_descendant_of(&id("a")));
        assert!(!id("build").is_descendant_of(&id("build")));
        assert!(!id("buildx").is_descendant_of(&id("build")));
        assert!(!id("build").is_descendant_of(&id("build/test")));
    }

    #[test]
    fn app_accepts_the_name_set_and_rejects_the_rest() {
        let at = "a".repeat(MAX_PROGRAM_STATUS_APP_BYTES);
        assert!(ProgramStatusApp::parse(at.as_bytes()).is_some());
        let over = "a".repeat(MAX_PROGRAM_STATUS_APP_BYTES + 1);
        assert_eq!(ProgramStatusApp::parse(over.as_bytes()), None);
        assert_eq!(
            ProgramStatusApp::parse(b"claude-code_1.0+x").map(|a| a.as_str().to_owned()),
            Some("claude-code_1.0+x".to_owned())
        );
        for bad in [&b""[..], b"a/b", b"a b", b"a,b", b"a=b", "é".as_bytes()] {
            assert_eq!(ProgramStatusApp::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn kind_parses_only_the_three_values() {
        assert_eq!(
            BlockedKind::parse(b"permission"),
            Some(BlockedKind::Permission)
        );
        assert_eq!(BlockedKind::parse(b"question"), Some(BlockedKind::Question));
        assert_eq!(BlockedKind::parse(b"auth"), Some(BlockedKind::Auth));
        for bad in [&b""[..], b"Auth", b"other", b"auth "] {
            assert_eq!(BlockedKind::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn progress_percent_boundary() {
        assert_eq!(Progress::from_percent(0), Some(Progress::Percent(0)));
        assert_eq!(Progress::from_percent(100), Some(Progress::Percent(100)));
        assert_eq!(Progress::from_percent(101), None);
    }

    #[test]
    fn display_omits_free_text() {
        let set = ProgramStatusCommand::Report(ProgramStatusReport::Set {
            id: ProgramStatusId::parse(b"a/b"),
            state: ReportedState::Done,
            app: ProgramStatusApp::parse(b"cargo"),
            title: Some("SECRET-TITLE".to_owned()),
            msg: Some("SECRET-MSG".to_owned()),
        })
        .to_string();
        assert!(!set.contains("SECRET"), "{set}");
        assert!(set.contains("a/b") && set.contains("cargo"), "{set}");
        assert!(set.contains("title_len=Some(12)"), "{set}");
        assert_eq!(ProgramStatusCommand::Query.to_string(), "Query");
        let clear = ProgramStatusCommand::Report(ProgramStatusReport::Clear { id: None });
        assert_eq!(clear.to_string(), "Clear(id=None)");
    }
}
