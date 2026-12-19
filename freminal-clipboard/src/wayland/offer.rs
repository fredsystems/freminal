//! Pasting: choosing what to read, reading it without blocking the main
//! thread, and the queue that hands finished reads back.
//!
//! A paste is either served from the local copy (when this process owns the
//! selection) or read from the compositor's current offer. The offer's data
//! arrives through a pipe whose write end the compositor passes to the
//! selection's owner, so the owner may be slow, or may never write at all.
//! The read therefore happens on a short-lived thread with a size cap, a
//! no-progress timeout and a total deadline, and its result goes into a
//! [`CompletionQueue`] that the main thread drains.

use std::fmt;
use std::io::{self, PipeReader, Read};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use smithay_client_toolkit::data_device_manager::data_offer::{self, SelectionOffer};
use smithay_client_toolkit::primary_selection::offer::PrimarySelectionOffer;

use crate::completion::CompletionQueue;
use crate::read_limits::{READ_CAP, READ_STALL_TIMEOUT, READ_TOTAL_TIMEOUT};
use crate::{
    BackendFailure, ClipboardError, CompletedRead, MimeType, ReadOutcome, ReadToken, SelectionKind,
    TEXT_PLAIN_READ_ORDER,
};

/// The MIME types a paste accepts, most preferred first. The first one the
/// offer carries is read; an offer with none of them is treated as empty,
/// because there is no text in it that can be decoded.
///
/// The X11 atoms `TEXT` and `STRING` are accepted last: bridges to X11
/// clients still offer only those. `STRING` is decoded as ISO Latin-1, which
/// is what ICCCM section 2.6.2 defines it to be; every other type, `TEXT`
/// included, is decoded as UTF-8 (see [`TextEncoding`]).
pub const PREFERRED_MIME_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "TEXT",
    "STRING",
];

/// How the bytes read for one MIME type are turned into text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEncoding {
    /// UTF-8, with invalid sequences replaced by U+FFFD. This matches what
    /// other Wayland clipboard libraries do.
    ///
    /// It is also the decode for `TEXT`. ICCCM section 2.6.2 makes `TEXT` the
    /// owner's choice of encoding, identified by the type of the reply
    /// property; over a Wayland pipe that type is lost. Wayland owners, and
    /// `XWayland` bridges (which map `UTF8_STRING` to the UTF-8 MIME type), that
    /// offer `TEXT` write UTF-8 in practice, so UTF-8 with replacement is the
    /// decode.
    Utf8,
    /// ISO-8859-1, the encoding ICCCM section 2.6.2 defines for `STRING`:
    /// every byte is the character with the same code point.
    Latin1,
}

impl TextEncoding {
    /// The encoding the data of `mime` is in.
    pub fn for_mime(mime: &str) -> Self {
        match mime {
            "STRING" => Self::Latin1,
            _ => Self::Utf8,
        }
    }

    /// Decodes `bytes`. Latin-1 cannot fail, and UTF-8 never does: it
    /// replaces what it cannot read.
    fn decode(self, bytes: &[u8]) -> String {
        match self {
            Self::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Self::Latin1 => bytes.iter().copied().map(char::from).collect(),
        }
    }
}

/// How much of the pipe one `read` call takes.
const READ_CHUNK: usize = 64 * 1024;

/// The first of [`PREFERRED_MIME_TYPES`] that `offered` carries, as the offer
/// spells it, or `None` when it carries none of them.
///
/// Matching is exact, the same as the compositor's own matching of the type
/// sent in `receive`.
pub fn choose_mime(offered: &[String]) -> Option<&str> {
    PREFERRED_MIME_TYPES.iter().find_map(|wanted| {
        offered
            .iter()
            .map(String::as_str)
            .find(|candidate| candidate == wanted)
    })
}

/// How the bytes of a MIME read are delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadFormat {
    /// The bytes as the owner wrote them: any format that is not text.
    Raw,
    /// A spelling of plain text: decoded as the encoding says and delivered as
    /// UTF-8, so a Latin-1 `STRING` and a UTF-8 `text/plain` look alike to the
    /// caller.
    Text(TextEncoding),
}

/// What a MIME read of a foreign offer resolves to: the name to ask the owner
/// for, and how to deliver what it writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MimeReadPlan {
    /// The name as the offer spells it.
    pub name: String,
    /// How to deliver the bytes.
    pub format: ReadFormat,
}

/// Chooses what to ask the owner of an offer carrying `offered` for, to
/// answer a read of `wanted`.
///
/// A spelling of plain text takes the first of [`TEXT_PLAIN_READ_ORDER`] the
/// offer carries. Any other name must be offered under exactly that name.
/// `None` when the offer cannot answer the read.
pub fn plan_mime_read(wanted: &MimeType, offered: &[String]) -> Option<MimeReadPlan> {
    if wanted.is_text_plain_spelling() {
        return TEXT_PLAIN_READ_ORDER.iter().find_map(|spelling| {
            offered
                .iter()
                .find(|name| name.as_str() == *spelling)
                .map(|name| MimeReadPlan {
                    name: name.clone(),
                    format: ReadFormat::Text(TextEncoding::for_mime(name)),
                })
        });
    }
    offered
        .iter()
        .find(|name| name.as_str() == wanted.as_str())
        .map(|name| MimeReadPlan {
            name: name.clone(),
            format: ReadFormat::Raw,
        })
}

/// The formats to list for `names`, with every spelling of plain text
/// reported as `text/plain`. A name that is not a valid [`MimeType`] is
/// skipped, and each name appears once, in first-seen order.
pub fn fold_for_listing<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<MimeType> {
    let mut listed: Vec<MimeType> = Vec::new();
    for name in names {
        let Ok(mime) = MimeType::new(name) else {
            continue;
        };
        let mime = if mime.is_text_plain_spelling() {
            MimeType::text_plain()
        } else {
            mime
        };
        if !listed.contains(&mime) {
            listed.push(mime);
        }
    }
    listed
}

/// What a paste request resolves to, before anything is sent.
#[derive(Clone, PartialEq, Eq)]
pub enum PastePlan {
    /// This process owns the selection: its local copy is the answer, with no
    /// round trip to the compositor.
    Local(Arc<str>),
    /// There is no offer, or it carries no text type: nothing to paste.
    Nothing,
    /// Read the offer in this MIME type.
    Receive(String),
}

// Hand-written so that logging a plan never prints clipboard content.
impl fmt::Debug for PastePlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local(text) => write!(f, "Local(<{} bytes>)", text.len()),
            Self::Nothing => f.write_str("Nothing"),
            Self::Receive(mime) => f.debug_tuple("Receive").field(mime).finish(),
        }
    }
}

/// Decides how to answer a paste.
///
/// `own` is the local copy held for the selection, `offered` the MIME types
/// of its current offer (`None` when there is no offer). The local copy wins
/// whenever one is held, even though the offer would also name this process:
/// a copy made a moment ago may not have come back as an offer yet.
///
/// The one residual race is a `cancelled` event that is already on the
/// socket, so the copy is still held here although another client has taken
/// the selection. The windowing layer dispatches the guest's queue before
/// every clipboard operation, which keeps the window to events still in
/// flight; it is not closed further.
pub fn plan_paste(own: Option<Arc<str>>, offered: Option<&[String]>) -> PastePlan {
    if let Some(text) = own {
        return PastePlan::Local(text);
    }
    offered
        .and_then(choose_mime)
        .map_or(PastePlan::Nothing, |mime| {
            PastePlan::Receive(mime.to_owned())
        })
}

/// The compositor's current offer for one selection, whichever protocol it
/// came from.
pub enum CurrentOffer {
    /// The offer behind the clipboard, a `wl_data_offer`.
    Clipboard(SelectionOffer),
    /// The offer behind PRIMARY, a `zwp_primary_selection_offer_v1`.
    Primary(PrimarySelectionOffer),
}

impl CurrentOffer {
    /// The MIME types the offer carries.
    pub fn mime_types(&self) -> Vec<String> {
        match self {
            Self::Clipboard(offer) => offer.with_mime_types(<[String]>::to_vec),
            Self::Primary(offer) => offer.with_mime_types(<[String]>::to_vec),
        }
    }

    /// Asks the selection's owner to write the data in `mime` to `writer`.
    /// The request is only queued; the caller flushes the connection.
    fn receive_to_fd(&self, mime: String, writer: OwnedFd) {
        match self {
            Self::Clipboard(offer) => data_offer::receive_to_fd(offer.inner(), mime, writer),
            Self::Primary(offer) => offer.receive_to_fd(mime, writer),
        }
    }
}

/// Opens a pipe and asks the owner of `offer` to write `mime` into it,
/// returning the read end.
///
/// # Errors
///
/// [`BackendFailure::Other`] (as [`ClipboardError::Backend`]) when the pipe
/// cannot be created, for example because the process is out of descriptors.
pub fn begin_receive(offer: &CurrentOffer, mime: &str) -> Result<PipeReader, ClipboardError> {
    let (reader, writer) = io::pipe().map_err(|error| {
        tracing::warn!(%error, "guest clipboard could not create a read pipe");
        ClipboardError::Backend(BackendFailure::Other)
    })?;
    // The write end is handed to the compositor request and closed on this
    // side as soon as it is sent, so the reader sees end of file when the
    // owner closes its copy.
    offer.receive_to_fd(mime.to_owned(), writer.into());
    Ok(reader)
}

/// Why [`read_limited`] stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadEnd {
    /// The writer closed its end: everything it sent was read.
    Complete,
    /// The cap was reached with more still to come. The prefix was kept.
    Capped,
    /// No byte arrived for the whole stall timeout, or the read as a whole
    /// ran past its total deadline.
    TimedOut,
    /// The pipe could not be waited on or read.
    Failed(io::ErrorKind),
}

/// What [`read_limited`] read and why it stopped.
#[derive(Clone, PartialEq, Eq)]
pub struct ReadResult {
    /// The bytes received before the read stopped.
    pub bytes: Vec<u8>,
    /// Why it stopped.
    pub end: ReadEnd,
}

// Hand-written so that logging a result never prints clipboard content.
impl fmt::Debug for ReadResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadResult")
            .field("bytes", &format_args!("<{} bytes>", self.bytes.len()))
            .field("end", &self.end)
            .finish()
    }
}

impl ReadResult {
    /// The outcome to report for this read.
    ///
    /// Text is decoded as `encoding` says. A capped read delivers its prefix
    /// (a UTF-8 cut may fall inside a character, which then decodes to a
    /// replacement character; Latin-1 has no such cut). A read that ends with
    /// no bytes is [`ReadOutcome::Empty`]. A timed-out or failed read discards
    /// what it had: a paste of half a selection is worse than none.
    pub fn into_outcome(self, encoding: TextEncoding) -> ReadOutcome {
        match self.end {
            ReadEnd::Complete | ReadEnd::Capped if self.bytes.is_empty() => ReadOutcome::Empty,
            ReadEnd::Complete | ReadEnd::Capped => ReadOutcome::Text(encoding.decode(&self.bytes)),
            ReadEnd::TimedOut => ReadOutcome::Failed(ClipboardError::TimedOut),
            ReadEnd::Failed(_) => {
                ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Other))
            }
        }
    }
}

impl ReadResult {
    /// The outcome to report for a read of one MIME type.
    ///
    /// Unlike [`ReadResult::into_outcome`] a read that hit the cap fails with
    /// [`ClipboardError::TooLarge`] rather than delivering its prefix: half
    /// of an image is not a smaller image. A read that ends with no bytes is
    /// [`ReadOutcome::Empty`]; timeouts and failures discard what they had.
    pub fn into_bytes_outcome(self, format: ReadFormat) -> ReadOutcome {
        match self.end {
            ReadEnd::Complete if self.bytes.is_empty() => ReadOutcome::Empty,
            ReadEnd::Complete => ReadOutcome::Bytes(match format {
                ReadFormat::Raw => Arc::from(self.bytes),
                ReadFormat::Text(encoding) => Arc::from(encoding.decode(&self.bytes).into_bytes()),
            }),
            ReadEnd::Capped => ReadOutcome::Failed(ClipboardError::TooLarge),
            ReadEnd::TimedOut => ReadOutcome::Failed(ClipboardError::TimedOut),
            ReadEnd::Failed(_) => {
                ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Other))
            }
        }
    }
}

/// Reads `reader` to end of file, keeping at most `cap` bytes and giving up
/// when no byte arrives for `stall` or the whole read takes longer than
/// `total`.
///
/// The wait is a `poll` on the descriptor, so the thread never sits in a read
/// that nothing will satisfy, and the stall clock restarts after every chunk.
/// The total deadline does not: it is what bounds an owner that trickles a
/// byte just inside the stall timeout for ever. When the cap is hit the excess
/// is dropped and the read stops, which closes the caller's end and lets the
/// writer see a broken pipe.
pub fn read_limited<R: Read + AsFd>(
    reader: &mut R,
    cap: usize,
    stall: Duration,
    total: Duration,
) -> ReadResult {
    read_limited_clocked(reader, cap, stall, total, &Instant::now)
}

/// [`read_limited`] with the clock it measures its deadlines against passed
/// in, so a test can decide how much time has passed. The `poll` wait is
/// still real time, but it only decides how often the loop looks again: the
/// deadlines themselves come from `now`.
fn read_limited_clocked<R: Read + AsFd>(
    reader: &mut R,
    cap: usize,
    stall: Duration,
    total: Duration,
    now: &dyn Fn() -> Instant,
) -> ReadResult {
    let mut bytes = Vec::new();
    let mut chunk = vec![0_u8; READ_CHUNK];
    let started = now();
    let mut last_progress = started;
    loop {
        let at = now();
        let Some(wait) = stall
            .checked_sub(at.saturating_duration_since(last_progress))
            .zip(total.checked_sub(at.saturating_duration_since(started)))
            .map(|(stall_left, total_left)| stall_left.min(total_left))
            .filter(|wait| !wait.is_zero())
        else {
            return ReadResult {
                bytes,
                end: ReadEnd::TimedOut,
            };
        };
        match wait_readable(reader.as_fd(), wait) {
            Ok(true) => {}
            // Timed out or interrupted: the deadline above decides.
            Ok(false) => continue,
            Err(errno) => {
                return ReadResult {
                    bytes,
                    end: ReadEnd::Failed(io::Error::from(errno).kind()),
                };
            }
        }
        match reader.read(&mut chunk) {
            Ok(0) => {
                return ReadResult {
                    bytes,
                    end: ReadEnd::Complete,
                };
            }
            Ok(received) => {
                last_progress = now();
                let received = chunk.get(..received).unwrap_or_default();
                let room = cap.saturating_sub(bytes.len());
                if received.len() > room {
                    bytes.extend_from_slice(received.get(..room).unwrap_or_default());
                    return ReadResult {
                        bytes,
                        end: ReadEnd::Capped,
                    };
                }
                bytes.extend_from_slice(received);
            }
            // Not readable after all, or interrupted: wait again. The
            // deadline above still applies, so this cannot spin forever.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => {
                return ReadResult {
                    bytes,
                    end: ReadEnd::Failed(error.kind()),
                };
            }
        }
    }
}

/// Waits up to `wait` for `fd` to have data to read, or to be closed by the
/// writer. Returns whether it is ready; an interrupted wait is not an error.
fn wait_readable(fd: BorrowedFd<'_>, wait: Duration) -> Result<bool, Errno> {
    let timeout = PollTimeout::try_from(wait).unwrap_or(PollTimeout::MAX);
    let mut fds = [PollFd::new(fd, PollFlags::POLLIN)];
    match poll(&mut fds, timeout) {
        Ok(ready) => Ok(ready > 0),
        Err(Errno::EINTR) => Ok(false),
        Err(errno) => Err(errno),
    }
}

/// Reads `reader` on a short-lived thread named `freminal-clip-read`, decodes
/// it as `encoding`, and pushes the result into `queue`, which also calls the
/// waker.
///
/// # Errors
///
/// [`BackendFailure::Other`] (as [`ClipboardError::Backend`]) when the thread
/// cannot be started. The pipe is closed in that case, and the caller still
/// owes the request a completion.
pub fn spawn_read(
    reader: PipeReader,
    kind: SelectionKind,
    token: ReadToken,
    encoding: TextEncoding,
    queue: Arc<CompletionQueue>,
) -> Result<(), ClipboardError> {
    spawn_read_with(reader, kind, token, queue, move |result| {
        result.into_outcome(encoding)
    })
}

/// [`spawn_read`] for one MIME type: the result is delivered through
/// [`ReadResult::into_bytes_outcome`] with `format`.
///
/// # Errors
///
/// As [`spawn_read`].
pub fn spawn_read_mime(
    reader: PipeReader,
    kind: SelectionKind,
    token: ReadToken,
    format: ReadFormat,
    queue: Arc<CompletionQueue>,
) -> Result<(), ClipboardError> {
    spawn_read_with(reader, kind, token, queue, move |result| {
        result.into_bytes_outcome(format)
    })
}

fn spawn_read_with(
    reader: PipeReader,
    kind: SelectionKind,
    token: ReadToken,
    queue: Arc<CompletionQueue>,
    finish: impl FnOnce(ReadResult) -> ReadOutcome + Send + 'static,
) -> Result<(), ClipboardError> {
    std::thread::Builder::new()
        .name("freminal-clip-read".to_owned())
        .spawn(move || {
            let mut reader = reader;
            let result = read_limited(
                &mut reader,
                READ_CAP,
                READ_STALL_TIMEOUT,
                READ_TOTAL_TIMEOUT,
            );
            // Dropped before the completion is pushed: a capped read must
            // release the pipe as soon as it stops reading.
            drop(reader);
            log_read(kind, &result);
            queue.push(CompletedRead {
                token,
                kind,
                outcome: finish(result),
            });
        })
        .map(drop)
        .map_err(|error| {
            tracing::warn!(%error, ?kind, "guest clipboard could not start a read thread");
            ClipboardError::Backend(BackendFailure::Other)
        })
}

/// Logs how a read ended: sizes and the outcome kind only, never the text.
fn log_read(kind: SelectionKind, result: &ReadResult) {
    let bytes = result.bytes.len();
    match result.end {
        ReadEnd::Complete => tracing::debug!(?kind, bytes, "guest clipboard read finished"),
        ReadEnd::Capped => tracing::warn!(
            ?kind,
            cap = READ_CAP,
            "guest clipboard read hit the size cap; the excess was dropped"
        ),
        ReadEnd::TimedOut => tracing::warn!(
            ?kind,
            bytes,
            "guest clipboard read stalled or ran too long and was abandoned"
        ),
        ReadEnd::Failed(error) => {
            tracing::warn!(?kind, bytes, ?error, "guest clipboard read failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{PipeWriter, Write};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use std::thread;

    use super::*;
    use crate::completion::probe::WakeProbe;

    fn mimes(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn text(value: &str) -> Arc<str> {
        Arc::from(value)
    }

    // -- mime choice -------------------------------------------------------

    #[test]
    fn mime_preference_order_is_the_documented_one() {
        assert_eq!(
            PREFERRED_MIME_TYPES,
            [
                "text/plain;charset=utf-8",
                "UTF8_STRING",
                "text/plain",
                "TEXT",
                "STRING"
            ]
        );
    }

    #[test]
    fn the_most_preferred_offered_type_wins_whatever_the_offer_order() {
        let offered = mimes(&[
            "STRING",
            "text/plain",
            "UTF8_STRING",
            "text/plain;charset=utf-8",
        ]);
        assert_eq!(choose_mime(&offered), Some("text/plain;charset=utf-8"));
        let offered = mimes(&["STRING", "TEXT", "text/plain", "UTF8_STRING"]);
        assert_eq!(choose_mime(&offered), Some("UTF8_STRING"));
        let offered = mimes(&["STRING", "TEXT", "text/plain"]);
        assert_eq!(choose_mime(&offered), Some("text/plain"));
    }

    #[test]
    fn the_x11_atoms_are_the_last_resort() {
        assert_eq!(choose_mime(&mimes(&["STRING", "TEXT"])), Some("TEXT"));
        assert_eq!(
            choose_mime(&mimes(&["image/png", "STRING"])),
            Some("STRING")
        );
    }

    #[test]
    fn an_offer_of_only_one_x11_atom_chooses_it() {
        assert_eq!(choose_mime(&mimes(&["STRING"])), Some("STRING"));
        assert_eq!(choose_mime(&mimes(&["TEXT"])), Some("TEXT"));
    }

    #[test]
    fn an_offer_with_no_text_type_has_no_choice() {
        assert_eq!(choose_mime(&mimes(&["image/png", "text/html"])), None);
        assert_eq!(choose_mime(&[]), None);
        // Matching is exact, as the compositor's is.
        assert_eq!(choose_mime(&mimes(&["utf8_string", "TEXT/PLAIN"])), None);
    }

    // -- paste planning ----------------------------------------------------

    #[test]
    fn an_owned_selection_is_answered_from_the_local_copy() {
        let offered = mimes(&["text/plain;charset=utf-8"]);
        assert_eq!(
            plan_paste(Some(text("mine")), Some(&offered)),
            PastePlan::Local(text("mine"))
        );
        // Also before the compositor has echoed our own offer back.
        assert_eq!(
            plan_paste(Some(text("mine")), None),
            PastePlan::Local(text("mine"))
        );
    }

    #[test]
    fn no_offer_and_no_local_copy_is_nothing_to_paste() {
        assert_eq!(plan_paste(None, None), PastePlan::Nothing);
    }

    #[test]
    fn an_offer_with_no_acceptable_type_is_nothing_to_paste() {
        let offered = mimes(&["image/png"]);
        assert_eq!(plan_paste(None, Some(&offered)), PastePlan::Nothing);
    }

    #[test]
    fn a_foreign_offer_is_read_in_the_chosen_type() {
        let offered = mimes(&["TEXT", "UTF8_STRING"]);
        assert_eq!(
            plan_paste(None, Some(&offered)),
            PastePlan::Receive("UTF8_STRING".to_owned())
        );
    }

    // -- MIME reads and listings --------------------------------------------

    fn mime(name: &str) -> MimeType {
        MimeType::new(name).expect("valid mime type")
    }

    fn plan(wanted: &str, offered: &[&str]) -> Option<(String, ReadFormat)> {
        plan_mime_read(&mime(wanted), &mimes(offered)).map(|plan| (plan.name, plan.format))
    }

    #[test]
    fn a_text_read_takes_the_first_spelling_of_the_read_order_the_offer_has() {
        let all = [
            "TEXT",
            "STRING",
            "UTF8_STRING",
            "text/plain",
            "text/plain;charset=utf-8",
        ];
        for (index, expected) in TEXT_PLAIN_READ_ORDER.iter().enumerate() {
            let offered: Vec<&str> = TEXT_PLAIN_READ_ORDER.iter().skip(index).copied().collect();
            let chosen = plan("text/plain", &offered).expect("a spelling is offered");
            assert_eq!(chosen.0, *expected);
        }
        assert_eq!(
            plan("UTF8_STRING", &all).map(|plan| plan.0),
            Some("text/plain;charset=utf-8".to_owned()),
            "any spelling asks for the same text"
        );
    }

    #[test]
    fn a_text_read_decodes_string_as_latin1_and_the_rest_as_utf8() {
        assert_eq!(
            plan("text/plain", &["STRING"]),
            Some(("STRING".to_owned(), ReadFormat::Text(TextEncoding::Latin1)))
        );
        assert_eq!(
            plan("text/plain", &["TEXT"]),
            Some(("TEXT".to_owned(), ReadFormat::Text(TextEncoding::Utf8)))
        );
        let result = ReadResult {
            bytes: vec![0x66, 0xE9],
            end: ReadEnd::Complete,
        };
        assert_eq!(
            result.into_bytes_outcome(ReadFormat::Text(TextEncoding::Latin1)),
            ReadOutcome::Bytes(Arc::from("f\u{e9}".as_bytes()))
        );
    }

    #[test]
    fn a_text_read_of_an_offer_without_text_has_no_plan() {
        assert_eq!(plan("text/plain", &["image/png"]), None);
        // Matching is exact.
        assert_eq!(plan("text/plain", &["TEXT/PLAIN", "utf8_string"]), None);
    }

    #[test]
    fn another_format_is_read_only_under_its_exact_name() {
        assert_eq!(
            plan("image/png", &["text/plain", "image/png"]),
            Some(("image/png".to_owned(), ReadFormat::Raw))
        );
        assert_eq!(plan("image/png", &["image/x-png", "text/plain"]), None);
        assert_eq!(plan("image/png", &["image/PNG"]), None);
    }

    #[test]
    fn listing_folds_every_text_spelling_to_text_plain_once() {
        let listed = fold_for_listing([
            "text/plain;charset=utf-8",
            "UTF8_STRING",
            "STRING",
            "TEXT",
            "text/plain",
            "image/png",
        ]);
        assert_eq!(listed, [mime("text/plain"), mime("image/png")]);
    }

    #[test]
    fn listing_skips_invalid_names_and_keeps_first_seen_order() {
        let long = "a".repeat(crate::MAX_MIME_TYPE_BYTES + 1);
        let listed = fold_for_listing([
            "image/png",
            "",
            "has space",
            long.as_str(),
            "text/html",
            "image/png",
        ]);
        assert_eq!(listed, [mime("image/png"), mime("text/html")]);
        assert_eq!(fold_for_listing([]), Vec::<MimeType>::new());
    }

    /// Reads a pipe holding `len` bytes with a cap of `cap`.
    fn read_len(len: usize, cap: usize) -> ReadResult {
        let (mut reader, writer) = pipe();
        let handle = write_then_close(writer, vec![7_u8; len]);
        let result = read_limited(&mut reader, cap, LONG, LONG);
        drop(reader);
        handle.join().expect("writer");
        result
    }

    #[test]
    fn data_exactly_the_cap_is_delivered_and_one_byte_more_fails_too_large() {
        let at = read_len(100, 100).into_bytes_outcome(ReadFormat::Raw);
        assert_eq!(at, ReadOutcome::Bytes(Arc::from(vec![7_u8; 100])));
        let over = read_len(101, 100).into_bytes_outcome(ReadFormat::Raw);
        assert_eq!(over, ReadOutcome::Failed(ClipboardError::TooLarge));
        // The text spellings are held to the same cap: no prefix either.
        let over_text = read_len(101, 100).into_bytes_outcome(ReadFormat::Text(TextEncoding::Utf8));
        assert_eq!(over_text, ReadOutcome::Failed(ClipboardError::TooLarge));
    }

    #[test]
    fn a_bytes_read_maps_empty_timeouts_and_failures() {
        let result = |bytes: &[u8], end| ReadResult {
            bytes: bytes.to_vec(),
            end,
        };
        assert_eq!(
            result(b"", ReadEnd::Complete).into_bytes_outcome(ReadFormat::Raw),
            ReadOutcome::Empty
        );
        assert_eq!(
            result(b"abc", ReadEnd::TimedOut).into_bytes_outcome(ReadFormat::Raw),
            ReadOutcome::Failed(ClipboardError::TimedOut)
        );
        assert_eq!(
            result(b"abc", ReadEnd::Failed(io::ErrorKind::BrokenPipe))
                .into_bytes_outcome(ReadFormat::Raw),
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Other))
        );
    }

    #[test]
    fn a_mime_read_thread_delivers_raw_bytes_through_the_queue() {
        let (queue, _probe) = counting_queue();
        let (reader, mut writer) = pipe();
        writer.write_all(&[0x89, b'P', 0x00, 0xff]).expect("write");
        drop(writer);
        spawn_read_mime(
            reader,
            SelectionKind::Clipboard,
            ReadToken(4),
            ReadFormat::Raw,
            Arc::clone(&queue),
        )
        .expect("spawn");
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut done = Vec::new();
        while done.is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
            done = queue.take();
        }
        assert_eq!(
            done,
            vec![CompletedRead {
                token: ReadToken(4),
                kind: SelectionKind::Clipboard,
                outcome: ReadOutcome::Bytes(Arc::from(&[0x89, b'P', 0x00, 0xff][..])),
            }]
        );
    }

    // -- the bounded reader ------------------------------------------------

    const LONG: Duration = Duration::from_secs(30);

    fn pipe() -> (PipeReader, PipeWriter) {
        io::pipe().expect("pipe")
    }

    /// Writes `data` in one go on another thread, then closes the pipe.
    fn write_then_close(mut writer: PipeWriter, data: Vec<u8>) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            // The reader may stop early (a capped read), which is a broken
            // pipe here and not an error.
            let _ = writer.write_all(&data);
        })
    }

    #[test]
    fn a_read_runs_to_end_of_file() {
        let (mut reader, writer) = pipe();
        let handle = write_then_close(writer, b"hello world".to_vec());
        let result = read_limited(&mut reader, 1024, LONG, LONG);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::Complete);
        assert_eq!(result.bytes, b"hello world");
    }

    #[test]
    fn a_read_larger_than_one_chunk_arrives_whole() {
        let data: Vec<u8> = (0..(READ_CHUNK * 4 + 123))
            .map(|index| u8::try_from(index % 251).expect("fits"))
            .collect();
        let (mut reader, writer) = pipe();
        let handle = write_then_close(writer, data.clone());
        let result = read_limited(&mut reader, usize::MAX, LONG, LONG);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::Complete);
        assert_eq!(result.bytes, data);
    }

    #[test]
    fn an_empty_pipe_closed_at_once_is_complete_with_no_bytes() {
        let (mut reader, writer) = pipe();
        drop(writer);
        let result = read_limited(&mut reader, 1024, LONG, LONG);
        assert_eq!(result.end, ReadEnd::Complete);
        assert_eq!(result.bytes, Vec::<u8>::new());
        assert_eq!(result.into_outcome(TextEncoding::Utf8), ReadOutcome::Empty);
    }

    #[test]
    fn the_cap_keeps_the_prefix_and_drops_the_excess() {
        let (mut reader, writer) = pipe();
        let handle = write_then_close(writer, b"0123456789abcdefghij".to_vec());
        let result = read_limited(&mut reader, 10, LONG, LONG);
        drop(reader);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::Capped);
        assert_eq!(result.bytes, b"0123456789");
        assert_eq!(
            result.into_outcome(TextEncoding::Utf8),
            ReadOutcome::Text("0123456789".to_owned())
        );
    }

    #[test]
    fn data_exactly_the_size_of_the_cap_is_not_capped() {
        let (mut reader, writer) = pipe();
        let handle = write_then_close(writer, b"0123456789".to_vec());
        let result = read_limited(&mut reader, 10, LONG, LONG);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::Complete);
        assert_eq!(result.bytes, b"0123456789");
    }

    #[test]
    fn a_cap_spanning_several_chunks_still_stops_exactly() {
        let cap = READ_CHUNK * 2 + 5;
        let (mut reader, writer) = pipe();
        let handle = write_then_close(writer, vec![b'x'; cap + READ_CHUNK]);
        let result = read_limited(&mut reader, cap, LONG, LONG);
        drop(reader);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::Capped);
        assert_eq!(result.bytes.len(), cap);
    }

    #[test]
    fn a_writer_that_never_writes_times_out() {
        let (mut reader, writer) = pipe();
        let started = Instant::now();
        let result = read_limited(&mut reader, 1024, Duration::from_millis(100), LONG);
        // The writer is held open for the whole read.
        drop(writer);
        assert_eq!(result.end, ReadEnd::TimedOut);
        assert_eq!(result.bytes, Vec::<u8>::new());
        assert!(started.elapsed() >= Duration::from_millis(100));
        assert_eq!(
            result.into_outcome(TextEncoding::Utf8),
            ReadOutcome::Failed(ClipboardError::TimedOut)
        );
    }

    #[test]
    fn a_stall_after_some_data_times_out_and_discards_it() {
        let (mut reader, mut writer) = pipe();
        writer.write_all(b"abc").expect("write");
        let result = read_limited(&mut reader, 1024, Duration::from_millis(100), LONG);
        drop(writer);
        assert_eq!(result.end, ReadEnd::TimedOut);
        assert_eq!(result.bytes, b"abc");
        assert_eq!(
            result.into_outcome(TextEncoding::Utf8),
            ReadOutcome::Failed(ClipboardError::TimedOut)
        );
    }

    /// A pipe reader that counts what has been taken from it, so the test
    /// can wait for the reader instead of for a clock.
    struct Counting {
        inner: PipeReader,
        taken: Arc<AtomicUsize>,
    }

    impl Read for Counting {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = self.inner.read(buffer)?;
            self.taken.fetch_add(count, Ordering::SeqCst);
            Ok(count)
        }
    }

    impl AsFd for Counting {
        fn as_fd(&self) -> BorrowedFd<'_> {
            self.inner.as_fd()
        }
    }

    #[test]
    fn the_stall_clock_restarts_after_every_chunk() {
        // The clock is the test's. Each pause is shorter than the stall
        // timeout, but together they are longer than it: only a stall clock
        // that restarts on progress lets the read finish. The writer moves
        // the clock on only after the reader has taken the previous chunk,
        // so no host speed changes which side of the stall a pause falls on.
        let stall = Duration::from_millis(600);
        let pause = Duration::from_millis(400);
        let base = Instant::now();
        let offset = Arc::new(Mutex::new(Duration::ZERO));
        let clock_offset = Arc::clone(&offset);
        let clock = move || base + *clock_offset.lock().expect("clock");

        let (inner, mut writer) = pipe();
        let taken = Arc::new(AtomicUsize::new(0));
        let mut reader = Counting {
            inner,
            taken: Arc::clone(&taken),
        };
        let writer_taken = Arc::clone(&taken);
        let handle = thread::spawn(move || {
            let mut written = 0;
            for part in [b"one ", b"two ", b"tri ", b"for."] {
                *offset.lock().expect("clock") += pause;
                writer.write_all(part).expect("write");
                written += part.len();
                // The deadline for the next pause only starts counting once
                // this chunk has been taken. Bounded so a bug fails the test
                // rather than hanging it.
                let give_up = Instant::now() + Duration::from_secs(10);
                while writer_taken.load(Ordering::SeqCst) < written && Instant::now() < give_up {
                    thread::yield_now();
                }
            }
        });
        let result = read_limited_clocked(&mut reader, 1024, stall, LONG, &clock);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::Complete);
        assert_eq!(result.bytes, b"one two tri for.");
    }

    #[test]
    fn without_progress_the_stall_clock_runs_out() {
        // The same clock, with the writer silent past the stall timeout.
        let stall = Duration::from_millis(600);
        let base = Instant::now();
        let ticks = AtomicU32::new(0);
        // Every look at the clock is 300 ms later than the last.
        let clock =
            move || base + Duration::from_millis(300) * ticks.fetch_add(1, Ordering::SeqCst);
        let (mut reader, writer) = pipe();
        let result = read_limited_clocked(&mut reader, 1024, stall, LONG, &clock);
        drop(writer);
        assert_eq!(result.end, ReadEnd::TimedOut);
        assert_eq!(result.bytes, Vec::<u8>::new());
    }

    /// A pipe reader that moves the test's clock on by `step` after every
    /// read that returns data, so time passes only as the reader makes
    /// progress.
    struct Advancing {
        inner: PipeReader,
        offset: Arc<Mutex<Duration>>,
        step: Duration,
    }

    impl Read for Advancing {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = self.inner.read(buffer)?;
            if count > 0 {
                *self.offset.lock().expect("clock") += self.step;
            }
            Ok(count)
        }
    }

    impl AsFd for Advancing {
        fn as_fd(&self) -> BorrowedFd<'_> {
            self.inner.as_fd()
        }
    }

    #[test]
    fn a_steady_trickle_still_ends_at_the_total_deadline() {
        // The clock is the test's and moves on only after a read that returned
        // data. The stall clock is far longer than the whole test, so only the
        // total deadline can end this read, and the host's speed cannot change
        // the outcome: the deadline is reached after a fixed number of reads
        // that each took data. The cap is `usize::MAX` so the byte cap cannot
        // end the read either: a descheduled test thread lets the trickle
        // accumulate in the pipe, and a single read can then return more than
        // any small cap.
        let total = Duration::from_millis(150);
        let base = Instant::now();
        let offset = Arc::new(Mutex::new(Duration::ZERO));
        let clock_offset = Arc::clone(&offset);
        let clock = move || base + *clock_offset.lock().expect("clock");

        let (inner, mut writer) = pipe();
        // Written before the read starts, so the read has data from the start.
        writer.write_all(b"x").expect("first byte");
        let handle = thread::spawn(move || {
            // Keeps the trickle going until the reader is dropped.
            while writer.write_all(b"x").is_ok() {
                thread::sleep(Duration::from_millis(1));
            }
        });
        let mut reader = Advancing {
            inner,
            offset: Arc::clone(&offset),
            step: Duration::from_millis(60),
        };
        let result = read_limited_clocked(&mut reader, usize::MAX, LONG, total, &clock);
        drop(reader);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::TimedOut);
        assert!(!result.bytes.is_empty(), "the trickle was being received");
        assert!(
            *offset.lock().expect("clock") >= total,
            "ended before the total deadline"
        );
        assert_eq!(
            result.into_outcome(TextEncoding::Utf8),
            ReadOutcome::Failed(ClipboardError::TimedOut)
        );
    }

    #[test]
    fn a_read_that_finishes_inside_both_clocks_is_complete() {
        let (mut reader, writer) = pipe();
        let handle = write_then_close(writer, b"quick".to_vec());
        let result = read_limited(&mut reader, 1024, LONG, LONG);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::Complete);
    }

    // -- debug output ------------------------------------------------------

    #[test]
    fn read_result_debug_does_not_print_the_bytes() {
        let result = ReadResult {
            bytes: b"hunter2".to_vec(),
            end: ReadEnd::Complete,
        };
        let shown = format!("{result:?}");
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(!shown.contains("104"), "no byte values either: {shown}");
        assert!(shown.contains("7 bytes"), "reports the length: {shown}");
        assert!(shown.contains("Complete"), "{shown}");
    }

    #[test]
    fn paste_plan_debug_does_not_print_the_local_copy() {
        let shown = format!("{:?}", PastePlan::Local(text("hunter2")));
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains("7 bytes"), "reports the length: {shown}");
        // The MIME type is not clipboard content.
        let shown = format!("{:?}", PastePlan::Receive("UTF8_STRING".to_owned()));
        assert!(shown.contains("UTF8_STRING"), "{shown}");
        assert_eq!(format!("{:?}", PastePlan::Nothing), "Nothing");
    }

    // -- decoding ----------------------------------------------------------

    #[test]
    fn invalid_utf8_is_decoded_lossily() {
        let result = ReadResult {
            bytes: vec![b'a', 0xFF, b'b', 0xC3],
            end: ReadEnd::Complete,
        };
        assert_eq!(
            result.into_outcome(TextEncoding::Utf8),
            ReadOutcome::Text("a\u{FFFD}b\u{FFFD}".to_owned())
        );
    }

    #[test]
    fn only_string_is_decoded_as_latin1() {
        for mime in PREFERRED_MIME_TYPES {
            let expected = if mime == "STRING" {
                TextEncoding::Latin1
            } else {
                TextEncoding::Utf8
            };
            assert_eq!(TextEncoding::for_mime(mime), expected, "{mime}");
        }
    }

    #[test]
    fn latin1_maps_each_byte_to_the_same_code_point() {
        assert_eq!(
            TextEncoding::Latin1.decode(&[0x66, 0xE9, 0xB0]),
            "f\u{e9}\u{b0}"
        );
        let all: Vec<u8> = (0..=u8::MAX).collect();
        let decoded = TextEncoding::Latin1.decode(&all);
        assert_eq!(decoded.chars().count(), 256);
        for (code, character) in (0_u32..).zip(decoded.chars()) {
            assert_eq!(u32::from(character), code);
        }
    }

    #[test]
    fn utf8_decoding_keeps_valid_text_and_replaces_the_rest() {
        assert_eq!(TextEncoding::Utf8.decode(&[0xEE, 0x82, 0xB0]), "\u{e0b0}");
        assert_eq!(TextEncoding::Utf8.decode(&[b'a', 0xFF]), "a\u{FFFD}");
    }

    #[test]
    fn a_latin1_read_yields_its_text_whether_complete_or_capped() {
        for end in [ReadEnd::Complete, ReadEnd::Capped] {
            let result = ReadResult {
                bytes: vec![0x66, 0xE9, 0xB0],
                end,
            };
            assert_eq!(
                result.into_outcome(TextEncoding::Latin1),
                ReadOutcome::Text("f\u{e9}\u{b0}".to_owned()),
                "{end:?}"
            );
        }
        let empty = ReadResult {
            bytes: Vec::new(),
            end: ReadEnd::Complete,
        };
        assert_eq!(empty.into_outcome(TextEncoding::Latin1), ReadOutcome::Empty);
    }

    #[test]
    fn line_endings_are_left_for_the_windowing_layer() {
        let result = ReadResult {
            bytes: b"a\r\nb\rc".to_vec(),
            end: ReadEnd::Complete,
        };
        assert_eq!(
            result.into_outcome(TextEncoding::Utf8),
            ReadOutcome::Text("a\r\nb\rc".to_owned())
        );
    }

    #[test]
    fn a_failed_read_reports_a_typed_failure() {
        let result = ReadResult {
            bytes: b"partial".to_vec(),
            end: ReadEnd::Failed(io::ErrorKind::BrokenPipe),
        };
        assert_eq!(
            result.into_outcome(TextEncoding::Utf8),
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Other))
        );
    }

    // -- the read thread ---------------------------------------------------

    fn counting_queue() -> (Arc<CompletionQueue>, WakeProbe) {
        let (probe, waker) = WakeProbe::new();
        (Arc::new(CompletionQueue::new(waker)), probe)
    }

    #[test]
    fn a_read_thread_delivers_through_the_queue() {
        let (queue, probe) = counting_queue();
        let (reader, mut writer) = pipe();
        writer.write_all(b"pasted").expect("write");
        drop(writer);
        spawn_read(
            reader,
            SelectionKind::Primary,
            ReadToken(11),
            TextEncoding::Utf8,
            Arc::clone(&queue),
        )
        .expect("spawn");
        // The thread is detached: wait for its completion.
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut done = Vec::new();
        while done.is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
            done = queue.take();
        }
        assert_eq!(
            done,
            vec![CompletedRead {
                token: ReadToken(11),
                kind: SelectionKind::Primary,
                outcome: ReadOutcome::Text("pasted".to_owned()),
            }]
        );
        probe.wait_for_wake();
        assert_eq!(probe.count(), 1);
    }
}
