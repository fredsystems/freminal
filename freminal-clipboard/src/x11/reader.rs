//! Reading another client's selection.
//!
//! Each read runs on its own short-lived thread with its own connection and
//! requestor window, so the main thread never waits for a selection owner and
//! a read that stalls strands only itself. The thread asks the owner to
//! convert the selection (`ConvertSelection`), waits for the answer, reads the
//! property it was written to, and follows an `INCR` series when the owner
//! sends one.
//!
//! Every wait is bounded by [`Deadlines`] and every byte by [`READ_CAP`], so an
//! owner can neither hold the thread for ever nor make it allocate without
//! limit.

use std::os::fd::AsFd;
use std::sync::Arc;
use std::time::Instant;

use x11rb::connection::Connection;
use x11rb::errors::{ConnectionError, ReplyError};
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, EventMask, Property, Window};
use x11rb::rust_connection::RustConnection;
use x11rb::{CURRENT_TIME, NONE};

use super::conn::{Failure, HiddenWindow, Interning, intern_all, open_hidden_window};
use super::targets::{Decoding, MAX_LISTED_TARGETS, TEXT_READ_ATTEMPTS, listing, plan_mime_read};
use super::wait::{Deadlines, next_within};
use crate::fd_wait::wait_readable;
use crate::read_limits::{READ_CAP, READ_STALL_TIMEOUT, READ_TOTAL_TIMEOUT};
use crate::{BackendFailure, ClipboardError, MimeType, ReadOutcome, SelectionKind};

/// How many 4-byte words one `GetProperty` reads: 1 MiB. A property is read in
/// pieces so one reply never has to hold a whole large selection.
const PIECE_WORDS: u32 = 256 * 1024;

/// What a read asks for.
pub enum ReadWhat {
    /// The selection as text, as the arboard backend read it.
    Text,
    /// The formats the selection is offered in.
    List,
    /// The bytes of one format.
    Mime(MimeType),
}

/// Why a read stopped before it had an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// A deadline passed.
    TimedOut,
    /// The connection or a request failed.
    Failed,
}

impl From<Failure> for Stop {
    fn from(_: Failure) -> Self {
        Self::Failed
    }
}

impl From<ConnectionError> for Stop {
    fn from(error: ConnectionError) -> Self {
        tracing::debug!(%error, "X11 clipboard read connection error");
        Self::Failed
    }
}

impl From<ReplyError> for Stop {
    fn from(error: ReplyError) -> Self {
        tracing::debug!(%error, "X11 clipboard read request failed");
        Self::Failed
    }
}

/// A property as read: its type, its bytes (at most the cap asked for), and
/// whether more was there.
struct PropertyValue {
    type_: Atom,
    bytes: Vec<u8>,
    truncated: bool,
}

/// What converting the selection to one target produced.
enum Fetched {
    /// The owner refused, or there is no owner.
    Refused,
    /// The data, cut at the read cap when `truncated`.
    Data { bytes: Vec<u8>, truncated: bool },
}

/// One read's connection and clocks.
struct Session {
    conn: RustConnection,
    window: Window,
    selection: Atom,
    targets: Atom,
    incr: Atom,
    property: Atom,
    clocks: Deadlines,
}

impl Session {
    fn open(kind: SelectionKind) -> Result<Self, Failure> {
        let HiddenWindow { conn, window } = open_hidden_window(EventMask::PROPERTY_CHANGE)?;
        let [clipboard, targets, incr, property] = intern_all(
            &conn,
            ["CLIPBOARD", "TARGETS", "INCR", "FREMINAL_CLIPBOARD_READ"],
            Interning::Create,
        )?;
        let selection = match kind {
            SelectionKind::Clipboard => clipboard,
            SelectionKind::Primary => AtomEnum::PRIMARY.into(),
        };
        Ok(Self {
            conn,
            window,
            selection,
            targets,
            incr,
            property,
            clocks: Deadlines::new(Instant::now(), READ_STALL_TIMEOUT, READ_TOTAL_TIMEOUT),
        })
    }

    /// The next event, waiting for one within the clocks. The clocks are
    /// checked before each event is taken, so a stream of unrelated events
    /// cannot keep a read alive past its total limit.
    fn next_event(&self) -> Result<Event, Stop> {
        next_within(
            &self.clocks,
            Instant::now,
            || Ok(self.conn.poll_for_event()?),
            |wait| {
                self.conn.flush()?;
                wait_readable(self.conn.stream().as_fd(), wait)
                    .map(drop)
                    .map_err(|errno| {
                        tracing::debug!(
                            %errno,
                            "X11 clipboard read could not wait on its connection"
                        );
                        Stop::Failed
                    })
            },
        )?
        .ok_or(Stop::TimedOut)
    }

    /// Asks the owner to convert the selection to `target` and returns what
    /// it wrote, following an `INCR` series.
    fn convert(&mut self, target: Atom) -> Result<Fetched, Stop> {
        // The property is cleared first so a stale value cannot be mistaken
        // for the answer.
        self.conn.delete_property(self.window, self.property)?;
        self.conn.convert_selection(
            self.window,
            self.selection,
            target,
            self.property,
            CURRENT_TIME,
        )?;
        self.conn.flush()?;
        self.clocks.progress(Instant::now());
        loop {
            let Event::SelectionNotify(notify) = self.next_event()? else {
                continue;
            };
            let ours = (notify.requestor, notify.selection, notify.target)
                == (self.window, self.selection, target);
            if !ours {
                continue;
            }
            self.clocks.progress(Instant::now());
            if notify.property == NONE {
                return Ok(Fetched::Refused);
            }
            return self.collect();
        }
    }

    /// Reads the converted data from the property: in one piece, or as the
    /// series the owner announced.
    fn collect(&mut self) -> Result<Fetched, Stop> {
        let first = self.fetch(READ_CAP)?;
        if first.type_ == NONE {
            return Ok(Fetched::Refused);
        }
        if first.type_ != self.incr {
            return Ok(Fetched::Data {
                bytes: first.bytes,
                truncated: first.truncated,
            });
        }
        // Reading the announcement deleted it, which is what starts the series.
        let mut bytes: Vec<u8> = Vec::new();
        loop {
            self.next_new_value()?;
            let piece = self.fetch(READ_CAP.saturating_sub(bytes.len()))?;
            self.clocks.progress(Instant::now());
            if piece.truncated {
                bytes.extend_from_slice(&piece.bytes);
                return Ok(Fetched::Data {
                    bytes,
                    truncated: true,
                });
            }
            if piece.bytes.is_empty() {
                return Ok(Fetched::Data {
                    bytes,
                    truncated: false,
                });
            }
            bytes.extend_from_slice(&piece.bytes);
        }
    }

    /// Waits for the owner to write a new value to our property.
    fn next_new_value(&self) -> Result<(), Stop> {
        loop {
            if let Event::PropertyNotify(notify) = self.next_event()?
                && notify.window == self.window
                && notify.atom == self.property
                && notify.state == Property::NEW_VALUE
            {
                return Ok(());
            }
        }
    }

    /// Reads at most `cap` bytes of the property, then deletes it. Deleting is
    /// what tells an `INCR` owner to send the next piece.
    fn fetch(&self, cap: usize) -> Result<PropertyValue, Stop> {
        let head = self
            .conn
            .get_property(false, self.window, self.property, AtomEnum::ANY, 0, 0)?
            .reply()?;
        let total = usize::try_from(head.bytes_after).unwrap_or(usize::MAX);
        let (wanted, truncated) = read_budget(total, cap);
        let mut bytes: Vec<u8> = Vec::new();
        let mut offset: u32 = 0;
        while bytes.len() < wanted {
            let words = u32::try_from(wanted.saturating_sub(bytes.len()).div_ceil(4))
                .unwrap_or(PIECE_WORDS)
                .min(PIECE_WORDS);
            let piece = self
                .conn
                .get_property(
                    false,
                    self.window,
                    self.property,
                    AtomEnum::ANY,
                    offset,
                    words,
                )?
                .reply()?;
            if piece.value.is_empty() {
                break;
            }
            bytes.extend_from_slice(&piece.value);
            offset = offset.saturating_add(words);
        }
        bytes.truncate(wanted);
        self.conn.delete_property(self.window, self.property)?;
        self.conn.flush()?;
        Ok(PropertyValue {
            type_: head.type_,
            bytes,
            truncated,
        })
    }

    /// The names the selection's owner lists under `TARGETS`, or `None` when
    /// it refuses to list them (including when nobody owns the selection).
    fn target_names(&mut self) -> Result<Option<Vec<String>>, Stop> {
        let targets = self.targets;
        let Fetched::Data { bytes, .. } = self.convert(targets)? else {
            return Ok(None);
        };
        let cookies = parse_atoms(&bytes, MAX_LISTED_TARGETS)
            .into_iter()
            .map(|atom| self.conn.get_atom_name(atom))
            .collect::<Result<Vec<_>, _>>()?;
        // An atom the server does not know answers with an error: skipped.
        Ok(Some(
            cookies
                .into_iter()
                .filter_map(|cookie| cookie.reply().ok())
                .map(|reply| String::from_utf8_lossy(&reply.name).into_owned())
                .collect(),
        ))
    }

    fn read_text(&mut self) -> Result<ReadOutcome, Stop> {
        let names = TEXT_READ_ATTEMPTS.map(|(name, _)| name);
        let atoms = intern_all(&self.conn, names, Interning::ExistingOnly)?;
        for (atom, (name, decoding)) in atoms.into_iter().zip(TEXT_READ_ATTEMPTS) {
            // A name the server has never seen cannot be what anyone offers.
            if atom == NONE {
                continue;
            }
            match self.convert(atom)? {
                Fetched::Refused => {}
                Fetched::Data { bytes, truncated } => {
                    tracing::debug!(
                        target = name,
                        bytes = bytes.len(),
                        "X11 clipboard text read"
                    );
                    return Ok(text_outcome(bytes, truncated, decoding));
                }
            }
        }
        Ok(ReadOutcome::Empty)
    }

    fn read_list(&mut self) -> Result<ReadOutcome, Stop> {
        let formats = self
            .target_names()?
            .map_or_else(Vec::new, |names| listing(&names));
        tracing::debug!(types = formats.len(), "X11 clipboard listed formats");
        Ok(ReadOutcome::MimeList(formats))
    }

    fn read_mime(&mut self, wanted: &MimeType) -> Result<ReadOutcome, Stop> {
        let Some(names) = self.target_names()? else {
            return Ok(ReadOutcome::Empty);
        };
        let Some(plan) = plan_mime_read(wanted, &names) else {
            return Ok(ReadOutcome::Empty);
        };
        let [atom] = intern_all(&self.conn, [plan.name.as_str()], Interning::Create)?;
        match self.convert(atom)? {
            Fetched::Refused => Ok(ReadOutcome::Empty),
            Fetched::Data { bytes, truncated } => {
                tracing::debug!(bytes = bytes.len(), truncated, "X11 clipboard format read");
                Ok(mime_outcome(bytes, truncated, plan.decoding))
            }
        }
    }
}

/// How much of a property of `total` bytes is read under `cap`, and whether
/// the rest is dropped. Data exactly at the cap is whole; one byte past it is
/// cut.
const fn read_budget(total: usize, cap: usize) -> (usize, bool) {
    if total > cap {
        (cap, true)
    } else {
        (total, false)
    }
}

/// The 32-bit atoms in a `TARGETS` property, at most `limit` of them. A
/// trailing partial word is ignored.
fn parse_atoms(bytes: &[u8], limit: usize) -> Vec<Atom> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .take(limit)
        .copied()
        .map(u32::from_ne_bytes)
        .collect()
}

/// The outcome of a text read of `bytes`.
///
/// Text over the cap keeps its prefix, cut where a strict UTF-8 character
/// would otherwise be split; the text that does not decode is a conversion
/// failure, as it was with arboard.
fn text_outcome(mut bytes: Vec<u8>, truncated: bool, decoding: Decoding) -> ReadOutcome {
    if truncated {
        tracing::warn!(
            cap = READ_CAP,
            "X11 clipboard read hit the size cap; the excess was dropped"
        );
        if decoding == Decoding::Utf8Strict
            && let Err(error) = std::str::from_utf8(&bytes)
        {
            bytes.truncate(error.valid_up_to());
        }
    }
    decoding.decode(bytes).map_or(
        ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::ConversionFailure)),
        ReadOutcome::Text,
    )
}

/// The outcome of a read of one format. Data over the cap is a failure, not a
/// prefix: half of an image is not a smaller image.
fn mime_outcome(bytes: Vec<u8>, truncated: bool, decoding: Option<Decoding>) -> ReadOutcome {
    if truncated {
        tracing::warn!(cap = READ_CAP, "X11 clipboard read hit the size cap");
        return ReadOutcome::Failed(ClipboardError::TooLarge);
    }
    if bytes.is_empty() {
        return ReadOutcome::Empty;
    }
    match decoding {
        None => ReadOutcome::Bytes(Arc::from(bytes)),
        Some(decoding) => decoding.decode(bytes).map_or(
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::ConversionFailure)),
            |text| ReadOutcome::Bytes(Arc::from(text.into_bytes())),
        ),
    }
}

/// Runs a read to the end on the calling thread, which is a read thread.
pub fn run(kind: SelectionKind, what: &ReadWhat) -> ReadOutcome {
    let mut session = match Session::open(kind) {
        Ok(session) => session,
        Err(failure) => {
            tracing::warn!(%failure, ?kind, "X11 clipboard read could not connect");
            return ReadOutcome::Failed(ClipboardError::Unavailable);
        }
    };
    let result = match what {
        ReadWhat::Text => session.read_text(),
        ReadWhat::List => session.read_list(),
        ReadWhat::Mime(mime) => session.read_mime(mime),
    };
    match result {
        Ok(outcome) => outcome,
        Err(Stop::TimedOut) => {
            tracing::warn!(
                ?kind,
                "X11 clipboard read stalled or ran too long and was abandoned"
            );
            ReadOutcome::Failed(ClipboardError::TimedOut)
        }
        Err(Stop::Failed) => {
            tracing::warn!(?kind, "X11 clipboard read failed");
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Other))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(atoms: &[u32]) -> Vec<u8> {
        atoms.iter().flat_map(|atom| atom.to_ne_bytes()).collect()
    }

    #[test]
    fn atoms_are_parsed_in_order_and_a_partial_word_is_ignored() {
        let mut bytes = words(&[1, 2, 3]);
        bytes.push(9);
        assert_eq!(parse_atoms(&bytes, 10), [1, 2, 3]);
        assert_eq!(parse_atoms(&[], 10), Vec::<Atom>::new());
    }

    #[test]
    fn the_target_list_is_cut_at_the_limit() {
        let all: Vec<u32> = (1..=u32::try_from(MAX_LISTED_TARGETS + 1).expect("small")).collect();
        let bytes = words(&all);
        assert_eq!(
            parse_atoms(&bytes, MAX_LISTED_TARGETS).len(),
            MAX_LISTED_TARGETS
        );
        assert_eq!(
            parse_atoms(&bytes, MAX_LISTED_TARGETS + 1).len(),
            MAX_LISTED_TARGETS + 1
        );
    }

    #[test]
    fn data_at_the_cap_is_whole_and_one_past_it_is_cut() {
        assert_eq!(read_budget(READ_CAP, READ_CAP), (READ_CAP, false));
        assert_eq!(read_budget(READ_CAP + 1, READ_CAP), (READ_CAP, true));
        assert_eq!(read_budget(0, READ_CAP), (0, false));
        assert_eq!(read_budget(usize::MAX, READ_CAP), (READ_CAP, true));
    }

    #[test]
    fn a_series_budget_shrinks_with_what_was_received() {
        // The remaining cap for the next piece of a series.
        let received = READ_CAP - 10;
        assert_eq!(read_budget(10, READ_CAP - received), (10, false));
        assert_eq!(read_budget(11, READ_CAP - received), (10, true));
        assert_eq!(read_budget(1, READ_CAP.saturating_sub(READ_CAP)), (0, true));
    }

    #[test]
    fn text_decodes_as_its_target_says() {
        assert_eq!(
            text_outcome(b"hi".to_vec(), false, Decoding::Utf8Strict),
            ReadOutcome::Text("hi".to_owned())
        );
        assert_eq!(
            text_outcome(vec![0x63, 0xe9], false, Decoding::Latin1),
            ReadOutcome::Text("c\u{e9}".to_owned())
        );
        assert_eq!(
            text_outcome(Vec::new(), false, Decoding::Utf8Strict),
            ReadOutcome::Text(String::new())
        );
    }

    #[test]
    fn invalid_utf8_text_is_a_conversion_failure() {
        assert_eq!(
            text_outcome(vec![b'a', 0xff], false, Decoding::Utf8Strict),
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::ConversionFailure))
        );
    }

    #[test]
    fn text_over_the_cap_keeps_a_prefix_cut_at_a_character() {
        // "é" is two bytes; the cut falls after its first byte.
        let cut = b"ab\xc3".to_vec();
        assert_eq!(
            text_outcome(cut, true, Decoding::Utf8Strict),
            ReadOutcome::Text("ab".to_owned())
        );
        assert_eq!(
            text_outcome(b"abc".to_vec(), true, Decoding::Utf8Strict),
            ReadOutcome::Text("abc".to_owned())
        );
    }

    #[test]
    fn a_format_over_the_cap_fails_and_does_not_deliver_a_prefix() {
        assert_eq!(
            mime_outcome(vec![1, 2, 3], true, None),
            ReadOutcome::Failed(ClipboardError::TooLarge)
        );
    }

    #[test]
    fn a_format_at_the_cap_is_delivered() {
        assert_eq!(
            mime_outcome(vec![1, 2, 3], false, None),
            ReadOutcome::Bytes(Arc::from(&[1_u8, 2, 3][..]))
        );
    }

    #[test]
    fn an_empty_format_is_empty() {
        assert_eq!(mime_outcome(Vec::new(), false, None), ReadOutcome::Empty);
        assert_eq!(
            mime_outcome(Vec::new(), false, Some(Decoding::Latin1)),
            ReadOutcome::Empty
        );
    }

    #[test]
    fn text_formats_are_delivered_as_utf8() {
        assert_eq!(
            mime_outcome(vec![0x63, 0xe9], false, Some(Decoding::Latin1)),
            ReadOutcome::Bytes(Arc::from("c\u{e9}".as_bytes()))
        );
        assert_eq!(
            mime_outcome(vec![b'a', 0xff], false, Some(Decoding::Utf8Lossy)),
            ReadOutcome::Bytes(Arc::from("a\u{fffd}".as_bytes()))
        );
    }
}
