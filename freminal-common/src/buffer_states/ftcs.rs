// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! OSC 133 — `FinalTerm` / semantic-prompt (FTCS) markers.
//!
//! These types represent the markers that shells emit to delineate prompt,
//! command, and output regions:
//!
//! - `OSC 133 ; A [; aid=<id>] [; k=<kind>] ST` — Prompt start
//! - `OSC 133 ; N [; aid=<id>] [; k=<kind>] ST` — Like `A`, but first closes the
//!   innermost open command with the same `aid`
//! - `OSC 133 ; B [; aid=<id>] ST` (or `I`) — Prompt end / command input start
//! - `OSC 133 ; C [; aid=<id>] ST` — Command end / output start (pre-execution)
//! - `OSC 133 ; D [; exitcode] [; aid=<id>] [; err=<value>] ST` — Command finished
//! - `OSC 133 ; P ; k=<kind> ST` — Prompt property
//! - `OSC 133 ; L ST` — Fresh line
//! - `OSC 133 ; k ; ... ST` — A prompt-rewriting sentinel with no terminal meaning
//!
//! Markers from any emitter are parsed by [`parse_ftcs_params`]. Each `A`, `N`,
//! `B`, `I`, `C` and `D` carries a [`MarkerKey`] whose [`MarkerOrigin`] says
//! whether freminal's own shell integration emitted it: an `aid=` starting with
//! `freminal-` marks freminal's markers. The older form
//! `freminal=1;fid=<id>` is still accepted as freminal's, for one version.
//! Unknown options are ignored.

use std::fmt;

use crate::key_value::{KeyValueItem, KeyValueSeparator, tokenize};

use super::prompt_click::{ClickEventRows, CursorKeySet, PromptClickRequest};

/// Longest program-supplied identifier (`aid=` or `fid=` value) a marker may
/// carry, in bytes.
///
/// The identifier is stored in every command block, so it is capped: a marker
/// whose identifier is longer is dropped whole.
pub const MAX_FTCS_AID_LEN: usize = 128;

/// The prefix of an `aid=` value that marks a marker as freminal's own.
const FREMINAL_AID_PREFIX: &str = "freminal-";

/// The kind of prompt annotated by a `k=<kind>` option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    /// `i` — Initial / primary prompt (PS1).
    Initial,
    /// `c` — Continuation prompt.
    Continuation,
    /// `s` — Secondary prompt (PS2).
    Secondary,
    /// `r` — Right-aligned prompt (RPROMPT).
    Right,
}

impl PromptKind {
    /// The kind a `k=` value names; any unknown value is [`Self::Initial`].
    #[must_use]
    pub fn from_value(value: &str) -> Self {
        match value {
            "c" => Self::Continuation,
            "s" => Self::Secondary,
            "r" => Self::Right,
            _ => Self::Initial,
        }
    }
}

impl fmt::Display for PromptKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Initial => write!(f, "i"),
            Self::Continuation => write!(f, "c"),
            Self::Secondary => write!(f, "s"),
            Self::Right => write!(f, "r"),
        }
    }
}

/// Whether a marker came from freminal's own shell integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerOrigin {
    /// Emitted by freminal's shell integration.
    Freminal,
    /// Emitted by any other program or shell integration.
    Foreign,
}

/// Whether freminal's own shell integration has emitted a marker in a pane.
///
/// Until it has, markers from other emitters drive command blocks; from then
/// on, only freminal's own markers do, so two integrations running at once do
/// not produce duplicate blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShellIntegrationPresence {
    /// No marker of freminal's own shell integration has been seen.
    #[default]
    NotSeen,
    /// freminal's own shell integration has emitted a marker.
    Active,
}

/// Who emitted a marker and the application identifier it carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerKey {
    /// Whether freminal's own shell integration emitted the marker.
    pub origin: MarkerOrigin,
    /// The application identifier (`aid=`, or the legacy `fid=`), if any.
    /// Always `Some` for [`MarkerOrigin::Freminal`]. At most
    /// [`MAX_FTCS_AID_LEN`] bytes.
    pub aid: Option<String>,
}

impl MarkerKey {
    /// A key for a marker freminal's own shell integration emitted.
    #[must_use]
    pub fn freminal(aid: impl Into<String>) -> Self {
        Self {
            origin: MarkerOrigin::Freminal,
            aid: Some(aid.into()),
        }
    }

    /// A key for a marker some other emitter sent.
    #[must_use]
    pub const fn foreign(aid: Option<String>) -> Self {
        Self {
            origin: MarkerOrigin::Foreign,
            aid,
        }
    }
}

/// How a finished command ended, from the `D` marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishStatus {
    /// The command reported an exit code (`0` = success).
    Code(i32),
    /// The marker carried no usable exit code (the positional code is absent
    /// or not a number) and no `err=` option.
    NoCode,
    /// The marker's `err=` option said the command failed, with a numeric
    /// value (which may be `0`: any non-empty `err=` is a failure).
    Failed(i32),
    /// The marker's `err=` option said the command failed, with a value that
    /// is not a number (`err=CANCEL`).
    FailedNoCode,
}

impl From<Option<i32>> for FinishStatus {
    /// A plain exit code, or none: what a `D` without `err=` reports.
    fn from(code: Option<i32>) -> Self {
        code.map_or(Self::NoCode, Self::Code)
    }
}

impl FinishStatus {
    /// The number to show as the command's exit code, if the marker had one.
    #[must_use]
    pub const fn exit_code(self) -> Option<i32> {
        match self {
            Self::Code(code) | Self::Failed(code) => Some(code),
            Self::NoCode | Self::FailedNoCode => None,
        }
    }
}

/// A single FTCS marker.
///
/// The `P`, `L` and `k` markers carry no key: they are informational and have
/// no effect on command blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FtcsMarker {
    /// `A` — Prompt start.
    PromptStart {
        /// Who emitted the marker and its identifier.
        key: MarkerKey,
        /// The kind of prompt that follows (`k=`, default initial).
        kind: PromptKind,
        /// What the shell wants a click in the prompt to do (`click_events=`
        /// or `cl=`), if it asked.
        click: Option<PromptClickRequest>,
    },

    /// `N` — Like `A`, but first implicitly closes the innermost open command
    /// with the matching identifier.
    NewCommand {
        /// Who emitted the marker and its identifier.
        key: MarkerKey,
        /// The kind of prompt that follows (`k=`, default initial).
        kind: PromptKind,
        /// What the shell wants a click in the prompt to do (`click_events=`
        /// or `cl=`), if it asked.
        click: Option<PromptClickRequest>,
    },

    /// `B` or `I` — Prompt end / command input start.
    CommandStart {
        /// Who emitted the marker and its identifier.
        key: MarkerKey,
    },

    /// `C` — Command end / output start.  The shell is about to execute the
    /// command; everything after this until `D` is command output.
    OutputStart {
        /// Who emitted the marker and its identifier.
        key: MarkerKey,
    },

    /// `D` — Command finished.
    CommandFinished {
        /// Who emitted the marker and its identifier.
        key: MarkerKey,
        /// How the command ended.
        status: FinishStatus,
    },

    /// `P` — Prompt property.  Annotates the kind of prompt that follows.
    PromptProperty(PromptKind),

    /// `L` — Fresh line.
    FreshLine,

    /// `k` — A prompt-rewriting sentinel some shell integrations emit.  It has
    /// no terminal semantics.
    KittyPromptMark,
}

/// Write `;aid=<aid>` when `key` carries an identifier.
fn write_aid(f: &mut fmt::Formatter<'_>, key: &MarkerKey) -> fmt::Result {
    key.aid
        .as_ref()
        .map_or(Ok(()), |aid| write!(f, ";aid={aid}"))
}

/// Write `;k=<kind>` unless `kind` is the default.
fn write_kind(f: &mut fmt::Formatter<'_>, kind: PromptKind) -> fmt::Result {
    if kind == PromptKind::Initial {
        Ok(())
    } else {
        write!(f, ";k={kind}")
    }
}

/// Write the option that carries a click request, if there is one.
fn write_click(f: &mut fmt::Formatter<'_>, click: Option<PromptClickRequest>) -> fmt::Result {
    match click {
        None => Ok(()),
        Some(PromptClickRequest::CursorKeys(CursorKeySet::Arrows)) => write!(f, ";cl=line"),
        Some(PromptClickRequest::CursorKeys(CursorKeySet::FreminalPrivate)) => {
            write!(f, ";cl=line;freminal_move_keys=1")
        }
        Some(PromptClickRequest::ClickEvents(ClickEventRows::Absolute)) => {
            write!(f, ";click_events=1")
        }
        Some(PromptClickRequest::ClickEvents(ClickEventRows::PromptRelative)) => {
            write!(f, ";click_events=2")
        }
    }
}

impl fmt::Display for FtcsMarker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PromptStart { key, kind, click } => {
                write!(f, "A")?;
                write_aid(f, key)?;
                write_kind(f, *kind)?;
                write_click(f, *click)
            }
            Self::NewCommand { key, kind, click } => {
                write!(f, "N")?;
                write_aid(f, key)?;
                write_kind(f, *kind)?;
                write_click(f, *click)
            }
            Self::CommandStart { key } => {
                write!(f, "B")?;
                write_aid(f, key)
            }
            Self::OutputStart { key } => {
                write!(f, "C")?;
                write_aid(f, key)
            }
            Self::CommandFinished { key, status } => {
                write!(f, "D")?;
                match status {
                    FinishStatus::Code(code) => write!(f, ";{code}")?,
                    FinishStatus::Failed(code) => write!(f, ";err={code}")?,
                    FinishStatus::FailedNoCode => write!(f, ";err=failed")?,
                    FinishStatus::NoCode => {}
                }
                write_aid(f, key)
            }
            Self::PromptProperty(kind) => write!(f, "P;k={kind}"),
            Self::FreshLine => write!(f, "L"),
            Self::KittyPromptMark => write!(f, "k"),
        }
    }
}

/// The current state of the shell integration state machine.
///
/// Tracks which FTCS region the terminal is currently inside, based on the
/// most recent marker received.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FtcsState {
    /// No FTCS markers have been received yet, or the state machine has been
    /// reset.
    #[default]
    None,

    /// Inside a prompt region (after `A`, before `B`).
    InPrompt,

    /// Inside a command-input region (after `B`, before `C`).
    InCommand,

    /// Inside command output (after `C`, before `D`).
    InOutput,
}

impl fmt::Display for FtcsState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => write!(f, "None"),
            Self::InPrompt => write!(f, "InPrompt"),
            Self::InCommand => write!(f, "InCommand"),
            Self::InOutput => write!(f, "InOutput"),
        }
    }
}

/// The most `;`-separated items an FTCS body is allowed to carry.
///
/// Items past this cap are ignored. Real FTCS markers carry a handful of items
/// (marker, optional exit code, `aid=`, plus kitty's extras such as `cl=` or
/// `click_events=`), so the cap only bounds a hostile or runaway body.
pub const MAX_FTCS_ITEMS: usize = 64;

/// What [`scan_ftcs_body`] harvests from the items of an FTCS body.
#[derive(Debug, Default)]
struct FtcsFields<'a> {
    /// Item 0, when it is a bare, UTF-8 segment.
    marker: Option<&'a str>,
    /// Value of the last `freminal=` pair with a UTF-8 value.
    freminal_tag: Option<&'a str>,
    /// Value of the last `fid=` pair with a UTF-8 value.
    fid: Option<&'a str>,
    /// Raw value of the last `aid=` pair, UTF-8 or not.
    aid: Option<&'a [u8]>,
    /// Value of the last `err=` pair with a UTF-8 value.
    err: Option<&'a str>,
    /// Kind from the last `k=` pair with a UTF-8 value.
    prompt_kind: Option<PromptKind>,
    /// Set when a `cl=` pair with a non-empty UTF-8 value was seen.
    cursor_keys: Option<CursorKeySet>,
    /// Set when a `freminal_move_keys=1` pair was seen.
    move_keys: Option<CursorKeySet>,
    /// Rows mode of the last `click_events=` pair whose value is `1` or `2`.
    click_events: Option<PromptClickRequest>,
    /// Item 1, when it is a bare, UTF-8 segment (the `D` exit code).
    exit_code_text: Option<&'a str>,
}

/// Walk the items of an FTCS `body` once, harvesting what the markers need.
///
/// Positions count every non-empty item, so item 0 is the marker and item 1 is
/// the candidate exit code. Key-value items may appear in any order; unknown
/// pairs and bare items past position 1 are ignored. A `fid`, `freminal`, `k`
/// or `err` value that is not valid UTF-8 behaves like a missing value: the
/// item is skipped. The `aid` value is kept raw so the caller can reject a
/// marker whose identifier is not UTF-8. Items past [`MAX_FTCS_ITEMS`] are
/// ignored.
fn scan_ftcs_body(body: &[u8]) -> FtcsFields<'_> {
    let mut fields = FtcsFields::default();

    for (position, item) in tokenize(body, KeyValueSeparator::Semicolon, MAX_FTCS_ITEMS).enumerate()
    {
        let Ok(item) = item else {
            break;
        };
        match (position, item) {
            (0, KeyValueItem::Bare(text)) => fields.marker = std::str::from_utf8(text).ok(),
            (1, KeyValueItem::Bare(text)) => fields.exit_code_text = std::str::from_utf8(text).ok(),
            (_, KeyValueItem::Pair { key, value }) if position > 0 => {
                if key == b"aid" {
                    fields.aid = Some(value);
                    continue;
                }
                let Ok(value) = std::str::from_utf8(value) else {
                    continue;
                };
                match key {
                    b"freminal" => fields.freminal_tag = Some(value),
                    b"fid" => fields.fid = Some(value),
                    b"err" => fields.err = Some(value),
                    b"k" => fields.prompt_kind = Some(PromptKind::from_value(value)),
                    b"cl" if !value.is_empty() => {
                        fields.cursor_keys = Some(CursorKeySet::Arrows);
                    }
                    // Only `1` asks; any other value is ignored, so it does
                    // not cancel an earlier `1`.
                    b"freminal_move_keys" if value == "1" => {
                        fields.move_keys = Some(CursorKeySet::FreminalPrivate);
                    }
                    b"click_events" => match value {
                        "1" => {
                            fields.click_events =
                                Some(PromptClickRequest::ClickEvents(ClickEventRows::Absolute));
                        }
                        "2" => {
                            fields.click_events = Some(PromptClickRequest::ClickEvents(
                                ClickEventRows::PromptRelative,
                            ));
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            // A pair as the marker, or a bare item past position 1: ignored.
            _ => {}
        }
    }

    fields
}

/// Derive the [`MarkerKey`] of an `A`/`N`/`B`/`I`/`C`/`D` marker.
///
/// Returns `None` when the marker must be dropped: an `aid=` or legacy `fid=`
/// value that is not UTF-8 (`aid` only) or longer than [`MAX_FTCS_AID_LEN`].
fn marker_key(fields: &FtcsFields<'_>) -> Option<MarkerKey> {
    let aid = match fields.aid {
        Some(raw) => {
            let text = std::str::from_utf8(raw).ok()?;
            if text.len() > MAX_FTCS_AID_LEN {
                return None;
            }
            Some(text)
        }
        None => None,
    };

    if let Some(aid) = aid
        && aid.starts_with(FREMINAL_AID_PREFIX)
    {
        return Some(MarkerKey::freminal(aid));
    }

    // The older form, accepted for one version: `freminal=1` plus a `fid=`.
    if fields.freminal_tag == Some("1")
        && let Some(fid) = fields.fid
    {
        if fid.len() > MAX_FTCS_AID_LEN {
            return None;
        }
        return Some(MarkerKey::freminal(fid));
    }

    Some(MarkerKey::foreign(
        aid.filter(|aid| !aid.is_empty()).map(str::to_owned),
    ))
}

/// Whether the options name a marker as freminal's own, by the same rule
/// [`marker_key`] applies.
fn own_marker(fields: &FtcsFields<'_>) -> bool {
    marker_key(fields).is_some_and(|key| key.origin == MarkerOrigin::Freminal)
}

/// The status a `D` marker reports, following the semantic-prompts proposal.
///
/// An `err=` option takes precedence over the positional code: an empty value
/// means success, and any non-empty value (including `0`) means the command
/// failed, with the value as its code when it is a number. Without `err=`,
/// item 1 is the code when it parses as an `i32`, and a missing or
/// non-numeric one gives no code.
fn finish_status(fields: &FtcsFields<'_>) -> FinishStatus {
    match fields.err {
        Some("") => FinishStatus::Code(0),
        Some(err) => err
            .parse::<i32>()
            .map_or(FinishStatus::FailedNoCode, FinishStatus::Failed),
        None => fields
            .exit_code_text
            .and_then(|s| s.parse::<i32>().ok())
            .map_or(FinishStatus::NoCode, FinishStatus::Code),
    }
}

/// Parse an FTCS marker from the body that follows `OSC 133 ;`.
///
/// `body` is the raw, `;`-separated item list after the `133;` prefix. For
/// example:
/// - `OSC 133 ; A ; aid=freminal-42 ST` → `body = b"A;aid=freminal-42"`
/// - `OSC 133 ; D ; 0 ; aid=freminal-42 ST` → `body = b"D;0;aid=freminal-42"`
/// - `OSC 133 ; P ; k=i ST`                  → `body = b"P;k=i"`
///
/// The body is split with the shared `key=value` tokenizer
/// ([`crate::key_value`]), at most [`MAX_FTCS_ITEMS`] items; empty items
/// (`A;;aid=x`) are skipped and do not shift positions. The marker letter is
/// item 0 and must be a bare item.
///
/// For `A`, `N`, `B`, `I`, `C` and `D` the marker's [`MarkerKey`] is derived
/// from the options: an `aid=` starting with `freminal-` is freminal's own; so
/// is the older `freminal=1` plus `fid=<id>` form, which is accepted for one
/// version (the `aid=` wins when both are present); anything else is foreign,
/// keeping its `aid` if it had one. A `D` takes its status from `err=` when
/// present (any non-empty value is a failure), otherwise from item 1.
///
/// Returns `None` for unrecognised markers, empty bodies, and markers whose
/// `aid=` is not UTF-8 or whose identifier is longer than [`MAX_FTCS_AID_LEN`].
/// Unknown options are ignored.
#[must_use]
pub fn parse_ftcs_params(body: &[u8]) -> Option<FtcsMarker> {
    let fields = scan_ftcs_body(body);
    let kind = || fields.prompt_kind.unwrap_or(PromptKind::Initial);
    // A shell that handles clicks itself wins over one that asks for keys.
    // The private key set is honoured only on freminal's own marker.
    let click = fields.click_events.or_else(|| {
        let set = match (fields.cursor_keys, fields.move_keys) {
            (Some(_), Some(private)) if own_marker(&fields) => private,
            (Some(arrows), _) => arrows,
            (None, _) => return None,
        };
        Some(PromptClickRequest::CursorKeys(set))
    });

    match fields.marker? {
        "A" => Some(FtcsMarker::PromptStart {
            key: marker_key(&fields)?,
            kind: kind(),
            click,
        }),
        "N" => Some(FtcsMarker::NewCommand {
            key: marker_key(&fields)?,
            kind: kind(),
            click,
        }),
        "B" | "I" => Some(FtcsMarker::CommandStart {
            key: marker_key(&fields)?,
        }),
        "C" => Some(FtcsMarker::OutputStart {
            key: marker_key(&fields)?,
        }),
        "D" => Some(FtcsMarker::CommandFinished {
            key: marker_key(&fields)?,
            status: finish_status(&fields),
        }),
        "P" => Some(FtcsMarker::PromptProperty(kind())),
        "L" => Some(FtcsMarker::FreshLine),
        "k" => Some(FtcsMarker::KittyPromptMark),
        _ => None,
    }
}

/// Whether the first item of `body` is an FTCS marker letter freminal knows
/// about.
///
/// Distinguishes the two reasons [`parse_ftcs_params`] returns `None`:
///
/// - A **known** marker (`A`/`B`/`C`/`D`/`P`/`N`/`I`/`L`/`k`) returning `None`
///   was dropped because its identifier was not UTF-8 or was over
///   [`MAX_FTCS_AID_LEN`]. That is expected and not an unhandled sequence.
/// - An **unknown** marker (any other letter, e.g. `Z`) or an empty body means
///   freminal does not recognise the sequence at all, and the caller should log
///   it so the unhandled surface can be audited.
///
/// This is intentionally a separate, allocation-free classifier rather than a
/// richer return type on [`parse_ftcs_params`], so the "should I act on this?"
/// decision (the `Option`) and the "should I log this as unhandled?" decision
/// stay independent.
#[must_use]
pub fn is_known_ftcs_marker(body: &[u8]) -> bool {
    matches!(
        tokenize(body, KeyValueSeparator::Semicolon, MAX_FTCS_ITEMS).next(),
        Some(Ok(KeyValueItem::Bare(
            b"A" | b"B" | b"C" | b"D" | b"P" | b"N" | b"I" | b"L" | b"k"
        )))
    )
}

/// Whether `body` starts a new primary shell prompt: its first item is the
/// bare marker `A` or `N` and its last `k=` option is `i` or absent.
///
/// A secondary, continuation or right-hand prompt (`k=s`, `k=c`, `k=r`) is not
/// a new prompt. Items are counted like [`parse_ftcs_params`] counts them, and
/// the identifier is not examined: an `A` whose `aid=` is unusable still
/// starts a prompt.
#[must_use]
pub fn is_primary_prompt_start(body: &[u8]) -> bool {
    let fields = scan_ftcs_body(body);
    matches!(fields.marker, Some("A" | "N"))
        && fields
            .prompt_kind
            .is_none_or(|kind| kind == PromptKind::Initial)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fk(aid: &str) -> MarkerKey {
        MarkerKey::freminal(aid)
    }

    fn foreign(aid: Option<&str>) -> MarkerKey {
        MarkerKey::foreign(aid.map(str::to_owned))
    }

    fn finished(key: MarkerKey, status: FinishStatus) -> FtcsMarker {
        FtcsMarker::CommandFinished { key, status }
    }

    fn start(key: MarkerKey) -> FtcsMarker {
        FtcsMarker::PromptStart {
            key,
            kind: PromptKind::Initial,
            click: None,
        }
    }

    fn start_click(key: MarkerKey, click: PromptClickRequest) -> FtcsMarker {
        FtcsMarker::PromptStart {
            key,
            kind: PromptKind::Initial,
            click: Some(click),
        }
    }

    const KEYS: PromptClickRequest = PromptClickRequest::CursorKeys(CursorKeySet::Arrows);
    const PRIVATE: PromptClickRequest =
        PromptClickRequest::CursorKeys(CursorKeySet::FreminalPrivate);
    const EVENTS_ABS: PromptClickRequest =
        PromptClickRequest::ClickEvents(ClickEventRows::Absolute);
    const EVENTS_REL: PromptClickRequest =
        PromptClickRequest::ClickEvents(ClickEventRows::PromptRelative);

    // ── Constructors and kinds ──────────────────────────────────────────

    #[test]
    fn marker_key_constructors() {
        let key = MarkerKey::freminal("abc");
        assert_eq!(key.origin, MarkerOrigin::Freminal);
        assert_eq!(key.aid.as_deref(), Some("abc"));

        let key = MarkerKey::foreign(None);
        assert_eq!(key.origin, MarkerOrigin::Foreign);
        assert_eq!(key.aid, None);
    }

    #[test]
    fn display_prompt_kind() {
        assert_eq!(PromptKind::Initial.to_string(), "i");
        assert_eq!(PromptKind::Continuation.to_string(), "c");
        assert_eq!(PromptKind::Secondary.to_string(), "s");
        assert_eq!(PromptKind::Right.to_string(), "r");
    }

    // ── Display ─────────────────────────────────────────────────────────

    #[test]
    fn display_every_variant() {
        assert_eq!(
            FtcsMarker::PromptStart {
                key: fk("foo"),
                kind: PromptKind::Initial,
                click: None,
            }
            .to_string(),
            "A;aid=foo"
        );
        assert_eq!(
            FtcsMarker::PromptStart {
                key: fk("foo"),
                kind: PromptKind::Secondary,
                click: None,
            }
            .to_string(),
            "A;aid=foo;k=s"
        );
        assert_eq!(
            FtcsMarker::PromptStart {
                key: foreign(None),
                kind: PromptKind::Initial,
                click: None,
            }
            .to_string(),
            "A"
        );
        assert_eq!(
            FtcsMarker::NewCommand {
                key: fk("foo"),
                kind: PromptKind::Initial,
                click: None,
            }
            .to_string(),
            "N;aid=foo"
        );
        assert_eq!(
            FtcsMarker::CommandStart { key: fk("foo") }.to_string(),
            "B;aid=foo"
        );
        assert_eq!(
            FtcsMarker::OutputStart { key: fk("foo") }.to_string(),
            "C;aid=foo"
        );
        assert_eq!(
            FtcsMarker::CommandFinished {
                key: fk("foo"),
                status: FinishStatus::Code(-1)
            }
            .to_string(),
            "D;-1;aid=foo"
        );
        assert_eq!(
            FtcsMarker::CommandFinished {
                key: fk("foo"),
                status: FinishStatus::NoCode
            }
            .to_string(),
            "D;aid=foo"
        );
        assert_eq!(
            FtcsMarker::CommandFinished {
                key: fk("foo"),
                status: FinishStatus::Failed(0)
            }
            .to_string(),
            "D;err=0;aid=foo"
        );
        assert_eq!(
            FtcsMarker::CommandFinished {
                key: fk("foo"),
                status: FinishStatus::FailedNoCode
            }
            .to_string(),
            "D;err=failed;aid=foo"
        );
        assert_eq!(
            FtcsMarker::PromptProperty(PromptKind::Right).to_string(),
            "P;k=r"
        );
        assert_eq!(FtcsMarker::FreshLine.to_string(), "L");
        assert_eq!(FtcsMarker::KittyPromptMark.to_string(), "k");
    }

    #[test]
    fn display_never_prints_the_legacy_tag() {
        let text = FtcsMarker::OutputStart { key: fk("x") }.to_string();
        assert!(!text.contains("freminal=1"));
        assert!(!text.contains("fid="));
    }

    #[test]
    fn display_round_trips_for_freminal_keys() {
        let markers = [
            FtcsMarker::PromptStart {
                key: fk("freminal-1"),
                kind: PromptKind::Initial,
                click: None,
            },
            FtcsMarker::PromptStart {
                key: fk("freminal-1"),
                kind: PromptKind::Continuation,
                click: None,
            },
            FtcsMarker::NewCommand {
                key: fk("freminal-2"),
                kind: PromptKind::Secondary,
                click: None,
            },
            FtcsMarker::CommandStart {
                key: fk("freminal-3"),
            },
            FtcsMarker::OutputStart {
                key: fk("freminal-4"),
            },
            FtcsMarker::CommandFinished {
                key: fk("freminal-5"),
                status: FinishStatus::Code(42),
            },
            FtcsMarker::CommandFinished {
                key: fk("freminal-6"),
                status: FinishStatus::NoCode,
            },
            FtcsMarker::CommandFinished {
                key: fk("freminal-7"),
                status: FinishStatus::Failed(0),
            },
            FtcsMarker::CommandFinished {
                key: fk("freminal-8"),
                status: FinishStatus::FailedNoCode,
            },
            FtcsMarker::PromptProperty(PromptKind::Secondary),
            FtcsMarker::FreshLine,
            FtcsMarker::KittyPromptMark,
        ];
        for marker in markers {
            let text = marker.to_string();
            assert_eq!(
                parse_ftcs_params(text.as_bytes()),
                Some(marker),
                "round trip of {text}"
            );
        }
    }

    // ── FtcsState Display ───────────────────────────────────────────────

    #[test]
    fn state_display() {
        assert_eq!(FtcsState::None.to_string(), "None");
        assert_eq!(FtcsState::InPrompt.to_string(), "InPrompt");
        assert_eq!(FtcsState::InCommand.to_string(), "InCommand");
        assert_eq!(FtcsState::InOutput.to_string(), "InOutput");
    }

    #[test]
    fn state_default_is_none() {
        assert_eq!(FtcsState::default(), FtcsState::None);
    }

    // ── Key derivation ──────────────────────────────────────────────────

    #[test]
    fn parse_new_form_is_freminal() {
        assert_eq!(
            parse_ftcs_params(b"A;aid=freminal-123"),
            Some(start(fk("freminal-123")))
        );
    }

    #[test]
    fn parse_old_form_is_freminal_with_the_fid() {
        assert_eq!(
            parse_ftcs_params(b"A;freminal=1;fid=9-1"),
            Some(start(fk("9-1")))
        );
    }

    #[test]
    fn parse_both_forms_prefers_the_aid() {
        assert_eq!(
            parse_ftcs_params(b"B;freminal=1;fid=old;aid=freminal-new"),
            Some(FtcsMarker::CommandStart {
                key: fk("freminal-new")
            })
        );
    }

    #[test]
    fn parse_a_without_freminal_tag_is_foreign() {
        assert_eq!(parse_ftcs_params(b"A"), Some(start(foreign(None))));
        assert_eq!(
            parse_ftcs_params(b"A;aid=12345"),
            Some(start(foreign(Some("12345"))))
        );
    }

    #[test]
    fn parse_a_with_wrong_freminal_value_is_foreign() {
        assert_eq!(
            parse_ftcs_params(b"A;freminal=2;fid=foo"),
            Some(start(foreign(None)))
        );
    }

    #[test]
    fn parse_without_fid_is_foreign() {
        assert_eq!(
            parse_ftcs_params(b"A;freminal=1"),
            Some(start(foreign(None)))
        );
        assert_eq!(
            parse_ftcs_params(b"B;freminal=1"),
            Some(FtcsMarker::CommandStart { key: foreign(None) })
        );
        assert_eq!(
            parse_ftcs_params(b"C;freminal=1"),
            Some(FtcsMarker::OutputStart { key: foreign(None) })
        );
        assert_eq!(
            parse_ftcs_params(b"D;0;freminal=1"),
            Some(finished(foreign(None), FinishStatus::Code(0)))
        );
    }

    #[test]
    fn parse_b_and_c_without_freminal_tag_are_foreign() {
        assert_eq!(
            parse_ftcs_params(b"B"),
            Some(FtcsMarker::CommandStart { key: foreign(None) })
        );
        assert_eq!(
            parse_ftcs_params(b"B;aid=12345"),
            Some(FtcsMarker::CommandStart {
                key: foreign(Some("12345"))
            })
        );
        assert_eq!(
            parse_ftcs_params(b"C"),
            Some(FtcsMarker::OutputStart { key: foreign(None) })
        );
    }

    #[test]
    fn parse_d_without_freminal_tag_is_foreign() {
        assert_eq!(
            parse_ftcs_params(b"D;0"),
            Some(finished(foreign(None), FinishStatus::Code(0)))
        );
        assert_eq!(
            parse_ftcs_params(b"D"),
            Some(finished(foreign(None), FinishStatus::NoCode))
        );
        assert_eq!(
            parse_ftcs_params(b"D;0;aid=12345"),
            Some(finished(foreign(Some("12345")), FinishStatus::Code(0)))
        );
    }

    // ── Kitty and fish shapes ───────────────────────────────────────────

    #[test]
    fn parse_kitty_secondary_prompt() {
        assert_eq!(
            parse_ftcs_params(b"A;k=s"),
            Some(FtcsMarker::PromptStart {
                key: foreign(None),
                kind: PromptKind::Secondary,
                click: None,
            })
        );
    }

    #[test]
    fn parse_kitty_prompt_options_other_than_click_are_ignored() {
        assert_eq!(
            parse_ftcs_params(b"A;redraw=0;special_key=1;move-keys=a,b"),
            Some(start(foreign(None)))
        );
        assert_eq!(
            parse_ftcs_params(b"A;redraw=0;click_events=1"),
            Some(start_click(foreign(None), EVENTS_ABS))
        );
    }

    #[test]
    fn parse_kitty_output_start_with_cmdline_url() {
        assert_eq!(
            parse_ftcs_params(b"C;cmdline_url=ls%20-la"),
            Some(FtcsMarker::OutputStart { key: foreign(None) })
        );
    }

    #[test]
    fn parse_d_with_positional_code() {
        assert_eq!(
            parse_ftcs_params(b"D;1"),
            Some(finished(foreign(None), FinishStatus::Code(1)))
        );
    }

    #[test]
    fn parse_fish_sequence() {
        assert_eq!(
            parse_ftcs_params(b"A;click_events=1"),
            Some(start_click(foreign(None), EVENTS_ABS))
        );
        assert_eq!(
            parse_ftcs_params(b"B"),
            Some(FtcsMarker::CommandStart { key: foreign(None) })
        );
        assert_eq!(
            parse_ftcs_params(b"D;0"),
            Some(finished(foreign(None), FinishStatus::Code(0)))
        );
    }

    // ── D status ────────────────────────────────────────────────────────

    #[test]
    fn parse_d_empty_err_is_success() {
        assert_eq!(
            parse_ftcs_params(b"D;0;err="),
            Some(finished(foreign(None), FinishStatus::Code(0)))
        );
        assert_eq!(
            parse_ftcs_params(b"D;0;err=;aid=freminal-1"),
            Some(finished(fk("freminal-1"), FinishStatus::Code(0)))
        );
    }

    #[test]
    fn parse_d_empty_err_overrides_a_failing_positional_code() {
        assert_eq!(
            parse_ftcs_params(b"D;1;err="),
            Some(finished(foreign(None), FinishStatus::Code(0)))
        );
    }

    #[test]
    fn parse_d_non_numeric_err_is_a_failure_with_no_code() {
        assert_eq!(
            parse_ftcs_params(b"D;0;err=CANCEL"),
            Some(finished(foreign(None), FinishStatus::FailedNoCode))
        );
        assert_eq!(
            parse_ftcs_params(b"D;1;err=CANCEL"),
            Some(finished(foreign(None), FinishStatus::FailedNoCode))
        );
        assert_eq!(
            parse_ftcs_params(b"D;;err=CANCEL"),
            Some(finished(foreign(None), FinishStatus::FailedNoCode))
        );
    }

    #[test]
    fn parse_d_err_zero_is_a_failure_with_code_zero() {
        assert_eq!(
            parse_ftcs_params(b"D;0;err=0"),
            Some(finished(foreign(None), FinishStatus::Failed(0)))
        );
    }

    #[test]
    fn parse_d_numeric_err_takes_precedence_over_positional() {
        assert_eq!(
            parse_ftcs_params(b"D;;err=2"),
            Some(finished(foreign(None), FinishStatus::Failed(2)))
        );
        assert_eq!(
            parse_ftcs_params(b"D;0;err=2"),
            Some(finished(foreign(None), FinishStatus::Failed(2)))
        );
    }

    #[test]
    fn parse_d_without_err_uses_the_positional_code() {
        assert_eq!(
            parse_ftcs_params(b"D;3"),
            Some(finished(foreign(None), FinishStatus::Code(3)))
        );
        assert_eq!(
            parse_ftcs_params(b"D"),
            Some(finished(foreign(None), FinishStatus::NoCode))
        );
        // A non-numeric positional code is not an `err=`.
        assert_eq!(
            parse_ftcs_params(b"D;CANCEL"),
            Some(finished(foreign(None), FinishStatus::NoCode))
        );
    }

    #[test]
    fn finish_status_exit_code_is_the_number_to_show() {
        assert_eq!(FinishStatus::Code(3).exit_code(), Some(3));
        assert_eq!(FinishStatus::Failed(0).exit_code(), Some(0));
        assert_eq!(FinishStatus::NoCode.exit_code(), None);
        assert_eq!(FinishStatus::FailedNoCode.exit_code(), None);
    }

    #[test]
    fn parse_d_with_failure_and_missing_codes() {
        assert_eq!(
            parse_ftcs_params(b"D;127;aid=freminal-1"),
            Some(finished(fk("freminal-1"), FinishStatus::Code(127)))
        );
        assert_eq!(
            parse_ftcs_params(b"D;freminal=1;fid=foo"),
            Some(finished(fk("foo"), FinishStatus::NoCode))
        );
    }

    #[test]
    fn parse_d_exit_code_forms() {
        assert_eq!(
            parse_ftcs_params(b"D;007;freminal=1;fid=foo"),
            Some(finished(fk("foo"), FinishStatus::Code(7)))
        );
        assert_eq!(
            parse_ftcs_params(b"D;+5;freminal=1;fid=foo"),
            Some(finished(fk("foo"), FinishStatus::Code(5)))
        );
        assert_eq!(
            parse_ftcs_params(b"D;-1;freminal=1;fid=foo"),
            Some(finished(fk("foo"), FinishStatus::Code(-1)))
        );
        assert_eq!(
            parse_ftcs_params(b"D;abc;freminal=1;fid=foo"),
            Some(finished(fk("foo"), FinishStatus::NoCode))
        );
    }

    #[test]
    fn parse_exit_code_only_taken_from_item_one() {
        assert_eq!(
            parse_ftcs_params(b"D;freminal=1;0;fid=x"),
            Some(finished(fk("x"), FinishStatus::NoCode))
        );
    }

    #[test]
    fn parse_d_empty_field_before_exit_code_keeps_position() {
        assert_eq!(
            parse_ftcs_params(b"D;;7;freminal=1;fid=x"),
            Some(finished(fk("x"), FinishStatus::Code(7)))
        );
    }

    // ── N, I, L, k ──────────────────────────────────────────────────────

    #[test]
    fn parse_new_command_marker() {
        assert_eq!(
            parse_ftcs_params(b"N;aid=x"),
            Some(FtcsMarker::NewCommand {
                key: foreign(Some("x")),
                kind: PromptKind::Initial,
                click: None,
            })
        );
        assert_eq!(
            parse_ftcs_params(b"N;aid=freminal-1;k=c"),
            Some(FtcsMarker::NewCommand {
                key: fk("freminal-1"),
                kind: PromptKind::Continuation,
                click: None,
            })
        );
    }

    #[test]
    fn parse_i_is_command_start() {
        assert_eq!(
            parse_ftcs_params(b"I;aid=x"),
            Some(FtcsMarker::CommandStart {
                key: foreign(Some("x"))
            })
        );
    }

    #[test]
    fn parse_fresh_line_and_kitty_mark() {
        assert_eq!(parse_ftcs_params(b"L"), Some(FtcsMarker::FreshLine));
        assert_eq!(
            parse_ftcs_params(b"k;start_kitty"),
            Some(FtcsMarker::KittyPromptMark)
        );
        assert_eq!(parse_ftcs_params(b"k"), Some(FtcsMarker::KittyPromptMark));
    }

    // ── aid cap and encoding ────────────────────────────────────────────

    #[test]
    fn parse_aid_at_the_cap_is_accepted_and_over_it_is_dropped() {
        let at_cap = "a".repeat(MAX_FTCS_AID_LEN);
        assert_eq!(
            parse_ftcs_params(format!("A;aid={at_cap}").as_bytes()),
            Some(start(foreign(Some(&at_cap))))
        );
        let over = "a".repeat(MAX_FTCS_AID_LEN + 1);
        assert_eq!(parse_ftcs_params(format!("A;aid={over}").as_bytes()), None);
        // Still a known marker, so the caller drops it without a warning.
        assert!(is_known_ftcs_marker(format!("A;aid={over}").as_bytes()));
    }

    #[test]
    fn parse_fid_over_the_cap_is_dropped() {
        let over = "f".repeat(MAX_FTCS_AID_LEN + 1);
        assert_eq!(
            parse_ftcs_params(format!("A;freminal=1;fid={over}").as_bytes()),
            None
        );
        let at_cap = "f".repeat(MAX_FTCS_AID_LEN);
        assert_eq!(
            parse_ftcs_params(format!("A;freminal=1;fid={at_cap}").as_bytes()),
            Some(start(fk(&at_cap)))
        );
    }

    #[test]
    fn parse_non_utf8_aid_drops_the_marker() {
        assert_eq!(parse_ftcs_params(b"A;aid=\xe9"), None);
        assert_eq!(parse_ftcs_params(b"A;aid=\xe9;freminal=1;fid=x"), None);
        for marker in ["A", "B", "C", "D", "N", "I"] {
            let mut body = format!("{marker};aid=").into_bytes();
            body.push(0xe9);
            assert_eq!(parse_ftcs_params(&body), None, "marker {marker}");
        }
    }

    #[test]
    fn parse_non_utf8_fid_counts_as_missing() {
        assert_eq!(
            parse_ftcs_params(b"A;freminal=1;fid=\xe9"),
            Some(start(foreign(None)))
        );
    }

    #[test]
    fn parse_non_utf8_duplicate_value_keeps_the_earlier_valid_one() {
        assert_eq!(
            parse_ftcs_params(b"A;freminal=1;fid=ok;fid=\xff"),
            Some(start(fk("ok")))
        );
    }

    #[test]
    fn parse_duplicate_keys_last_wins() {
        assert_eq!(
            parse_ftcs_params(b"A;freminal=1;fid=one;fid=two"),
            Some(start(fk("two")))
        );
        assert_eq!(
            parse_ftcs_params(b"P;k=c;k=r"),
            Some(FtcsMarker::PromptProperty(PromptKind::Right))
        );
    }

    // ── Option order and unknown options ────────────────────────────────

    #[test]
    fn parse_options_in_any_order() {
        assert_eq!(
            parse_ftcs_params(b"A;cl=m;aid=freminal-1"),
            Some(start_click(fk("freminal-1"), KEYS))
        );
        assert_eq!(
            parse_ftcs_params(b"A;aid=freminal-1;cl=m"),
            Some(start_click(fk("freminal-1"), KEYS))
        );
    }

    #[test]
    fn parse_unknown_options_are_ignored() {
        assert_eq!(
            parse_ftcs_params(b"A;freminal=1;fid=x;zzz=99"),
            Some(start(fk("x")))
        );
        assert_eq!(
            parse_ftcs_params(b"A;cl=m;freminal=1;fid=x;zzz=99"),
            Some(start_click(fk("x"), KEYS))
        );
    }

    // ── Click requests ──────────────────────────────────────────────────

    fn new_command(key: MarkerKey, click: Option<PromptClickRequest>) -> FtcsMarker {
        FtcsMarker::NewCommand {
            key,
            kind: PromptKind::Initial,
            click,
        }
    }

    #[test]
    fn parse_click_each_option_alone() {
        assert_eq!(
            parse_ftcs_params(b"A;cl=line"),
            Some(start_click(foreign(None), KEYS))
        );
        assert_eq!(
            parse_ftcs_params(b"A;click_events=1"),
            Some(start_click(foreign(None), EVENTS_ABS))
        );
        assert_eq!(
            parse_ftcs_params(b"A;click_events=2"),
            Some(start_click(foreign(None), EVENTS_REL))
        );
        assert_eq!(parse_ftcs_params(b"A"), Some(start(foreign(None))));
    }

    #[test]
    fn parse_click_any_non_empty_cl_value_asks_for_keys() {
        for value in ["line", "m", "v", "w", "m,v", "anything", "0"] {
            assert_eq!(
                parse_ftcs_params(format!("A;cl={value}").as_bytes()),
                Some(start_click(foreign(None), KEYS)),
                "cl={value}"
            );
        }
    }

    #[test]
    fn parse_click_events_wins_over_cl_in_either_order() {
        assert_eq!(
            parse_ftcs_params(b"A;cl=line;click_events=2"),
            Some(start_click(foreign(None), EVENTS_REL))
        );
        assert_eq!(
            parse_ftcs_params(b"A;click_events=1;cl=line"),
            Some(start_click(foreign(None), EVENTS_ABS))
        );
    }

    #[test]
    fn parse_click_events_with_an_ignored_value_leaves_cl_in_force() {
        assert_eq!(
            parse_ftcs_params(b"A;cl=line;click_events=0"),
            Some(start_click(foreign(None), KEYS))
        );
        assert_eq!(
            parse_ftcs_params(b"A;click_events=3;cl=line"),
            Some(start_click(foreign(None), KEYS))
        );
    }

    #[test]
    fn parse_click_empty_cl_asks_for_nothing() {
        assert_eq!(parse_ftcs_params(b"A;cl="), Some(start(foreign(None))));
        assert_eq!(
            parse_ftcs_params(b"A;cl=;click_events=1"),
            Some(start_click(foreign(None), EVENTS_ABS))
        );
    }

    #[test]
    fn parse_click_events_other_values_ask_for_nothing() {
        for value in ["0", "3", "x", "", "11", "-1"] {
            assert_eq!(
                parse_ftcs_params(format!("A;click_events={value}").as_bytes()),
                Some(start(foreign(None))),
                "click_events={value:?}"
            );
        }
    }

    #[test]
    fn parse_click_non_utf8_values_ask_for_nothing() {
        assert_eq!(parse_ftcs_params(b"A;cl=\xe9"), Some(start(foreign(None))));
        assert_eq!(
            parse_ftcs_params(b"A;click_events=\xff"),
            Some(start(foreign(None)))
        );
        // A bad later value does not erase a good earlier one.
        assert_eq!(
            parse_ftcs_params(b"A;cl=line;cl=\xe9"),
            Some(start_click(foreign(None), KEYS))
        );
        assert_eq!(
            parse_ftcs_params(b"A;click_events=2;click_events=\xff"),
            Some(start_click(foreign(None), EVENTS_REL))
        );
    }

    #[test]
    fn parse_click_last_valid_pair_wins() {
        assert_eq!(
            parse_ftcs_params(b"A;click_events=1;click_events=2"),
            Some(start_click(foreign(None), EVENTS_REL))
        );
        assert_eq!(
            parse_ftcs_params(b"A;click_events=2;click_events=0"),
            Some(start_click(foreign(None), EVENTS_REL))
        );
    }

    #[test]
    fn parse_click_on_new_command() {
        assert_eq!(
            parse_ftcs_params(b"N;aid=x;click_events=1"),
            Some(new_command(foreign(Some("x")), Some(EVENTS_ABS)))
        );
        assert_eq!(
            parse_ftcs_params(b"N;aid=freminal-2;cl=line"),
            Some(new_command(fk("freminal-2"), Some(KEYS)))
        );
        assert_eq!(
            parse_ftcs_params(b"N;aid=x"),
            Some(new_command(foreign(Some("x")), None))
        );
    }

    #[test]
    fn parse_click_on_a_freminal_marker() {
        assert_eq!(
            parse_ftcs_params(b"A;aid=freminal-1;click_events=2"),
            Some(start_click(fk("freminal-1"), EVENTS_REL))
        );
        assert_eq!(
            parse_ftcs_params(b"A;freminal=1;fid=7;cl=line"),
            Some(start_click(fk("7"), KEYS))
        );
    }

    #[test]
    fn parse_move_keys_on_a_freminal_marker_with_cl() {
        for body in [
            "A;aid=freminal-1;cl=line;freminal_move_keys=1",
            "A;aid=freminal-1;freminal_move_keys=1;cl=line",
            "A;freminal_move_keys=1;cl=line;aid=freminal-1",
        ] {
            assert_eq!(
                parse_ftcs_params(body.as_bytes()),
                Some(start_click(fk("freminal-1"), PRIVATE)),
                "{body}"
            );
        }
        // The older identity form counts as freminal's too.
        assert_eq!(
            parse_ftcs_params(b"A;freminal=1;fid=7;cl=line;freminal_move_keys=1"),
            Some(start_click(fk("7"), PRIVATE))
        );
        assert_eq!(
            parse_ftcs_params(b"N;aid=freminal-2;cl=line;freminal_move_keys=1"),
            Some(new_command(fk("freminal-2"), Some(PRIVATE)))
        );
    }

    #[test]
    fn parse_move_keys_on_a_foreign_marker_is_ignored() {
        assert_eq!(
            parse_ftcs_params(b"A;cl=line;freminal_move_keys=1"),
            Some(start_click(foreign(None), KEYS))
        );
        assert_eq!(
            parse_ftcs_params(b"A;aid=x;cl=line;freminal_move_keys=1"),
            Some(start_click(foreign(Some("x")), KEYS))
        );
        // `freminal=1` without a `fid=` is not freminal's identity.
        assert_eq!(
            parse_ftcs_params(b"A;freminal=1;cl=line;freminal_move_keys=1"),
            Some(start_click(foreign(None), KEYS))
        );
        assert_eq!(
            parse_ftcs_params(b"N;aid=x;cl=line;freminal_move_keys=1"),
            Some(new_command(foreign(Some("x")), Some(KEYS)))
        );
    }

    #[test]
    fn parse_move_keys_alone_asks_for_nothing() {
        assert_eq!(
            parse_ftcs_params(b"A;aid=freminal-1;freminal_move_keys=1"),
            Some(start(fk("freminal-1")))
        );
        assert_eq!(
            parse_ftcs_params(b"A;freminal_move_keys=1"),
            Some(start(foreign(None)))
        );
        // `cl=` with an empty value asks for nothing, so neither does the pair.
        assert_eq!(
            parse_ftcs_params(b"A;aid=freminal-1;cl=;freminal_move_keys=1"),
            Some(start(fk("freminal-1")))
        );
    }

    #[test]
    fn parse_move_keys_loses_to_click_events() {
        assert_eq!(
            parse_ftcs_params(b"A;aid=freminal-1;cl=line;freminal_move_keys=1;click_events=1"),
            Some(start_click(fk("freminal-1"), EVENTS_ABS))
        );
        assert_eq!(
            parse_ftcs_params(b"A;aid=freminal-1;click_events=2;cl=line;freminal_move_keys=1"),
            Some(start_click(fk("freminal-1"), EVENTS_REL))
        );
    }

    #[test]
    fn parse_move_keys_other_values_are_ignored() {
        for value in ["0", "2", "", "x", "11", "-1"] {
            assert_eq!(
                parse_ftcs_params(
                    format!("A;aid=freminal-1;cl=line;freminal_move_keys={value}").as_bytes()
                ),
                Some(start_click(fk("freminal-1"), KEYS)),
                "freminal_move_keys={value:?}"
            );
        }
        assert_eq!(
            parse_ftcs_params(b"A;aid=freminal-1;cl=line;freminal_move_keys=\xff"),
            Some(start_click(fk("freminal-1"), KEYS))
        );
        // A later ignored value does not cancel an earlier `1`.
        assert_eq!(
            parse_ftcs_params(
                b"A;aid=freminal-1;cl=line;freminal_move_keys=1;freminal_move_keys=0"
            ),
            Some(start_click(fk("freminal-1"), PRIVATE))
        );
    }

    #[test]
    fn parse_move_keys_past_the_item_cap_is_ignored() {
        let mut body = b"A;aid=freminal-1;cl=line".to_vec();
        for _ in 0..(MAX_FTCS_ITEMS - 3) {
            body.extend_from_slice(b";x=1");
        }
        body.extend_from_slice(b";freminal_move_keys=1");
        assert_eq!(
            parse_ftcs_params(&body),
            Some(start_click(fk("freminal-1"), KEYS))
        );
    }

    #[test]
    fn display_writes_move_keys_last_and_round_trips() {
        let marker = FtcsMarker::PromptStart {
            key: fk("freminal-1"),
            kind: PromptKind::Secondary,
            click: Some(PRIVATE),
        };
        assert_eq!(
            marker.to_string(),
            "A;aid=freminal-1;k=s;cl=line;freminal_move_keys=1"
        );
        assert_eq!(
            parse_ftcs_params(marker.to_string().as_bytes()),
            Some(marker)
        );
        let marker = new_command(fk("freminal-1"), Some(PRIVATE));
        assert_eq!(
            parse_ftcs_params(marker.to_string().as_bytes()),
            Some(marker)
        );
    }

    #[test]
    fn parse_click_is_not_taken_by_other_markers() {
        assert_eq!(
            parse_ftcs_params(b"B;click_events=1"),
            Some(FtcsMarker::CommandStart { key: foreign(None) })
        );
        assert_eq!(
            parse_ftcs_params(b"C;cl=line"),
            Some(FtcsMarker::OutputStart { key: foreign(None) })
        );
    }

    #[test]
    fn parse_click_with_kind_keeps_both() {
        assert_eq!(
            parse_ftcs_params(b"A;k=s;click_events=1"),
            Some(FtcsMarker::PromptStart {
                key: foreign(None),
                kind: PromptKind::Secondary,
                click: Some(EVENTS_ABS),
            })
        );
    }

    #[test]
    fn parse_click_past_the_item_cap_is_ignored() {
        let mut body = b"A".to_vec();
        for _ in 0..(MAX_FTCS_ITEMS - 1) {
            body.extend_from_slice(b";x=1");
        }
        body.extend_from_slice(b";click_events=1;cl=line");
        assert_eq!(parse_ftcs_params(&body), Some(start(foreign(None))));

        // The last item inside the cap still counts.
        let mut body = b"A".to_vec();
        for _ in 0..(MAX_FTCS_ITEMS - 2) {
            body.extend_from_slice(b";x=1");
        }
        body.extend_from_slice(b";click_events=2");
        assert_eq!(
            parse_ftcs_params(&body),
            Some(start_click(foreign(None), EVENTS_REL))
        );
    }

    #[test]
    fn display_writes_click_requests_after_aid_and_kind() {
        assert_eq!(
            FtcsMarker::PromptStart {
                key: fk("foo"),
                kind: PromptKind::Secondary,
                click: Some(KEYS),
            }
            .to_string(),
            "A;aid=foo;k=s;cl=line"
        );
        assert_eq!(
            start_click(fk("foo"), EVENTS_ABS).to_string(),
            "A;aid=foo;click_events=1"
        );
        assert_eq!(
            new_command(fk("foo"), Some(EVENTS_REL)).to_string(),
            "N;aid=foo;click_events=2"
        );
        assert_eq!(start_click(foreign(None), KEYS).to_string(), "A;cl=line");
    }

    #[test]
    fn display_round_trips_click_requests() {
        for click in [None, Some(KEYS), Some(EVENTS_ABS), Some(EVENTS_REL)] {
            for kind in [PromptKind::Initial, PromptKind::Secondary] {
                for marker in [
                    FtcsMarker::PromptStart {
                        key: fk("freminal-1"),
                        kind,
                        click,
                    },
                    FtcsMarker::NewCommand {
                        key: fk("freminal-2"),
                        kind,
                        click,
                    },
                    FtcsMarker::PromptStart {
                        key: foreign(None),
                        kind,
                        click,
                    },
                ] {
                    let text = marker.to_string();
                    assert_eq!(
                        parse_ftcs_params(text.as_bytes()),
                        Some(marker),
                        "round trip of {text}"
                    );
                }
            }
        }
    }

    #[test]
    fn parse_a_with_empty_fields_between_items() {
        assert_eq!(
            parse_ftcs_params(b"A;;freminal=1;;fid=x"),
            Some(start(fk("x")))
        );
        assert_eq!(
            parse_ftcs_params(b";A;freminal=1;fid=x;"),
            Some(start(fk("x")))
        );
    }

    // ── P marker ────────────────────────────────────────────────────────

    #[test]
    fn parse_prompt_property_kinds() {
        for (body, kind) in [
            (&b"P;k=i"[..], PromptKind::Initial),
            (b"P;k=c", PromptKind::Continuation),
            (b"P;k=s", PromptKind::Secondary),
            (b"P;k=r", PromptKind::Right),
            (b"P", PromptKind::Initial),
            (b"P;k=z", PromptKind::Initial),
            (b"P;x=1", PromptKind::Initial),
        ] {
            assert_eq!(
                parse_ftcs_params(body),
                Some(FtcsMarker::PromptProperty(kind)),
                "body {body:?}"
            );
        }
    }

    // ── Edge cases ──────────────────────────────────────────────────────

    #[test]
    fn parse_empty_and_unknown_bodies_are_none() {
        assert_eq!(parse_ftcs_params(b""), None);
        assert_eq!(parse_ftcs_params(b";;"), None);
        assert_eq!(parse_ftcs_params(b"X"), None);
        assert_eq!(parse_ftcs_params(b"E"), None);
        assert_eq!(parse_ftcs_params(b"a"), None);
        assert_eq!(parse_ftcs_params(b"K"), None);
        assert_eq!(parse_ftcs_params(b"\xe9;freminal=1;fid=x"), None);
        assert_eq!(parse_ftcs_params(b"A=1;freminal=1;fid=x"), None);
    }

    // ── is_primary_prompt_start ─────────────────────────────────────────

    #[test]
    fn primary_prompt_starts_are_recognised() {
        let over = "x".repeat(200);
        for body in [
            "A".to_owned(),
            "A;k=i".to_owned(),
            "N".to_owned(),
            "N;aid=x".to_owned(),
            ";A".to_owned(),
            "A;k=s;k=i".to_owned(),
            format!("A;aid={over}"),
        ] {
            assert!(is_primary_prompt_start(body.as_bytes()), "{body}");
        }
    }

    #[test]
    fn secondary_and_other_markers_are_not_primary_prompt_starts() {
        for body in [
            "A;k=s",
            "A;k=c",
            "A;k=r",
            "N;k=s",
            "A;k=i;k=s",
            "B",
            "D;0",
            "P;k=i",
            "AB",
            "",
        ] {
            assert!(!is_primary_prompt_start(body.as_bytes()), "{body:?}");
        }
    }

    // ── is_known_ftcs_marker ────────────────────────────────────────────

    #[test]
    fn known_ftcs_markers_are_recognised() {
        for m in ["A", "B", "C", "D", "P", "N", "I", "L", "k"] {
            assert!(is_known_ftcs_marker(m.as_bytes()), "{m} should be known");
            assert!(
                is_known_ftcs_marker(format!("{m};aid=12345").as_bytes()),
                "{m} with params should still be known"
            );
        }
    }

    #[test]
    fn unknown_or_empty_ftcs_markers_are_not_known() {
        assert!(!is_known_ftcs_marker(b"Z"));
        assert!(!is_known_ftcs_marker(b"E"));
        assert!(!is_known_ftcs_marker(b"a"));
        assert!(!is_known_ftcs_marker(b"K"));
        assert!(!is_known_ftcs_marker(b""));
        assert!(!is_known_ftcs_marker(b"A=1"));
        assert!(!is_known_ftcs_marker(b"\xe9"));
    }

    // ── Item cap ────────────────────────────────────────────────────────

    #[test]
    fn parse_items_past_the_cap_are_ignored() {
        // Items past the cap never reach the scan, so the identifier that
        // follows is not seen and the marker is foreign.
        let mut body = b"A".to_vec();
        for _ in 0..(MAX_FTCS_ITEMS - 1) {
            body.extend_from_slice(b";x=1");
        }
        body.extend_from_slice(b";freminal=1;fid=x");
        assert_eq!(parse_ftcs_params(&body), Some(start(foreign(None))));

        // Two fewer junk items: both pairs are within the cap.
        let mut body = b"A".to_vec();
        for _ in 0..(MAX_FTCS_ITEMS - 3) {
            body.extend_from_slice(b";x=1");
        }
        body.extend_from_slice(b";freminal=1;fid=x");
        assert_eq!(parse_ftcs_params(&body), Some(start(fk("x"))));
    }
}
