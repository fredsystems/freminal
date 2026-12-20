//! Selection sources the guest owns: what is offered, the local copy kept for
//! each selection on each seat, and serving the compositor's `send` requests.
//!
//! When another client pastes, the compositor passes the guest the write end
//! of a pipe and a MIME type. The text is written on a short-lived thread, so
//! the main thread never waits for a slow or absent reader.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use smithay_client_toolkit::data_device_manager::WritePipe;
use smithay_client_toolkit::data_device_manager::data_source::CopyPasteSource;
use smithay_client_toolkit::primary_selection::selection::PrimarySelectionSource;
use wayland_client::protocol::wl_data_source::WlDataSource;
use wayland_protocols::wp::primary_selection::zv1::client::zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1;

use crate::formats::utf8_to_latin1;
use crate::thread_slots::ThreadSlots;
use crate::{ClipboardContent, MimeType, SelectionKind};

/// The MIME types a copy offers, in the order they are advertised. Every one
/// is a UTF-8 spelling of plain text that pasting clients commonly ask for:
/// the MIME form with an explicit charset, the X11 atom `UTF8_STRING` that
/// bridges use, and the bare MIME form.
///
/// The X11 atoms `STRING` and `TEXT` are deliberately not offered. ICCCM
/// section 2.6.2 defines `STRING` as ISO Latin-1, and leaves the encoding of
/// `TEXT` to the owner, signalled by the type of the reply's property, which a
/// Wayland pipe cannot carry. The text is served as UTF-8, so offering it
/// under either name would mislabel the bytes.
pub const OFFERED_MIME_TYPES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

/// How long a send may make no progress before it is abandoned. It bounds a
/// reader that never reads: without it the send thread would wait on a full
/// pipe forever.
pub const SEND_STALL_TIMEOUT: Duration = Duration::from_secs(2);

/// The most `freminal-clip-send` threads alive at once. Every paste from
/// another client starts one, and a thread lives until its reader has taken
/// the text or the stall timeout has passed, so a client that issues requests
/// faster than that, or never reads, would otherwise pile threads up without
/// limit. Sixteen is far beyond any real paste concurrency; a request over the
/// cap is answered with an empty paste.
pub const MAX_SEND_THREADS: usize = 16;

/// Every name a copy of `content` is advertised under.
///
/// When the content has a plain-text form, the [`OFFERED_MIME_TYPES`]
/// spellings come first, in their own order, so a text copy is advertised
/// exactly as it always was. The content's own entries and aliases follow,
/// each name once.
pub fn offered_names(content: &ClipboardContent) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if content.text_plain().is_some() {
        names.extend(OFFERED_MIME_TYPES.iter().map(|name| (*name).to_owned()));
    }
    for mime in content.offered_types() {
        if !names.iter().any(|name| name == mime.as_str()) {
            names.push(mime.as_str().to_owned());
        }
    }
    names
}

/// What a send request is answered with, decided without touching the bytes.
///
/// The decision is cheap and made on the calling thread; the `STRING`
/// conversion walks the whole text, so it waits in [`Self::Latin1`] for the
/// send thread to do it.
pub enum ServePlan {
    /// These bytes, as stored.
    Bytes(Arc<[u8]>),
    /// This UTF-8 text converted to ISO Latin-1, if every character fits.
    Latin1(Arc<[u8]>),
}

impl ServePlan {
    /// The bytes to write, or `None` when the text has a character Latin-1
    /// cannot carry. Does the conversion a [`Self::Latin1`] plan holds back.
    pub fn into_bytes(self) -> Option<Arc<[u8]>> {
        match self {
            Self::Bytes(bytes) => Some(bytes),
            Self::Latin1(text) => utf8_to_latin1(&text).map(Arc::from),
        }
    }
}

/// The plan for a `send` request of `mime`, or `None` when that name is not one
/// `content` was advertised under.
///
/// A spelling of plain text is answered with the content's plain-text form,
/// whichever spelling it was stored under; any other name with its own entry,
/// or the entry its alias points at.
///
/// `STRING` is ISO Latin-1: the text is converted, and when it has a
/// character Latin-1 cannot carry the request is refused (`None`) rather than
/// answered with UTF-8 bytes the name does not describe. Every other spelling
/// of text is served as UTF-8, as stored.
///
/// The `STRING` conversion is not done here: [`ServePlan::Latin1`] holds it
/// back for the caller to run (see [`ServePlan::into_bytes`]).
pub fn plan_to_serve(content: &ClipboardContent, mime: &str) -> Option<ServePlan> {
    if !offered_names(content).iter().any(|name| name == mime) {
        return None;
    }
    let name = MimeType::new(mime).ok()?;
    if name.is_text_plain_spelling() {
        let text = Arc::clone(content.text_plain()?);
        if mime == "STRING" {
            return Some(ServePlan::Latin1(text));
        }
        Some(ServePlan::Bytes(text))
    } else {
        content.bytes_for(&name).cloned().map(ServePlan::Bytes)
    }
}

/// The protocol object behind a copy, kept so the selection stays ours and so
/// dropping it releases it.
pub enum SourceObject {
    /// A `wl_data_source` for the clipboard.
    Clipboard(CopyPasteSource),
    /// A `zwp_primary_selection_source_v1` for PRIMARY.
    Primary(PrimarySelectionSource),
}

impl SourceObject {
    /// Whether this is the clipboard source `source` refers to.
    pub fn is_clipboard(&self, source: &WlDataSource) -> bool {
        matches!(self, Self::Clipboard(held) if held.inner() == source)
    }

    /// Whether this is the PRIMARY source `source` refers to.
    pub fn is_primary(&self, source: &ZwpPrimarySelectionSourceV1) -> bool {
        matches!(self, Self::Primary(held) if held.inner() == source)
    }
}

/// One selection we own: the source that announced it and the content behind
/// it.
struct Held<S> {
    source: S,
    content: Arc<ClipboardContent>,
}

/// The selections we currently own, one per seat and kind, each with its
/// local copy.
///
/// A copy is announced on one seat's data device, so it is that seat's: a
/// copy made on one seat leaves the sources the others hold alone, and a
/// paste is answered only from the seat it reads (see `reading_seat` in
/// the seat module).
///
/// The seat id and the source are generic so the bookkeeping is plain logic
/// that tests can run without a compositor. Whether a source named by an
/// event is the one held is decided by a caller-supplied predicate, for the
/// same reason.
pub struct OwnedSelections<Seat, S> {
    clipboard: BTreeMap<Seat, Held<S>>,
    primary: BTreeMap<Seat, Held<S>>,
}

impl<Seat, S> Default for OwnedSelections<Seat, S> {
    fn default() -> Self {
        Self {
            clipboard: BTreeMap::new(),
            primary: BTreeMap::new(),
        }
    }
}

impl<Seat: Copy + Ord, S> OwnedSelections<Seat, S> {
    const fn slot(&self, kind: SelectionKind) -> &BTreeMap<Seat, Held<S>> {
        match kind {
            SelectionKind::Clipboard => &self.clipboard,
            SelectionKind::Primary => &self.primary,
        }
    }

    const fn slot_mut(&mut self, kind: SelectionKind) -> &mut BTreeMap<Seat, Held<S>> {
        match kind {
            SelectionKind::Clipboard => &mut self.clipboard,
            SelectionKind::Primary => &mut self.primary,
        }
    }

    /// Makes `source` the owner of `kind` on `seat`, with `content` as its
    /// local copy, and hands back the source it displaced from that seat. The
    /// other seats' copies are untouched. The caller drops the displaced
    /// source only after the new one has been announced to the compositor, so
    /// the displaced source is never the live selection when it is destroyed.
    pub fn replace(
        &mut self,
        seat: Seat,
        kind: SelectionKind,
        source: S,
        content: Arc<ClipboardContent>,
    ) -> Option<S> {
        self.slot_mut(kind)
            .insert(seat, Held { source, content })
            .map(|displaced| displaced.source)
    }

    /// Gives up the selection for `kind` on every seat, whatever sources hold
    /// it: another writer owns it now, so no local copy of it may answer a
    /// paste any longer. Returns the dropped sources.
    pub fn release_kind(&mut self, kind: SelectionKind) -> Vec<S> {
        std::mem::take(self.slot_mut(kind))
            .into_values()
            .map(|held| held.source)
            .collect()
    }

    /// Gives up the selection for `kind` on `seat` only, as when the
    /// compositor never accepted the copy. The other kind and the other seats
    /// are untouched. Returns the dropped source, if any.
    pub fn release(&mut self, seat: Seat, kind: SelectionKind) -> Option<S> {
        self.slot_mut(kind).remove(&seat).map(|held| held.source)
    }

    /// Gives up both kinds of selection `seat` holds, as when the seat or its
    /// keyboard goes away. Returns the dropped sources.
    pub fn release_seat(&mut self, seat: Seat) -> Vec<S> {
        [&mut self.clipboard, &mut self.primary]
            .into_iter()
            .filter_map(|slot| slot.remove(&seat))
            .map(|held| held.source)
            .collect()
    }

    /// Drops the selection for `kind`, and its local copy, on whichever seat
    /// holds a source that satisfies `is_current`. A cancellation naming any
    /// other source (an older one that was replaced) leaves the newer copies
    /// alone. Returns the dropped source, if any.
    pub fn cancel(
        &mut self,
        kind: SelectionKind,
        mut is_current: impl FnMut(&S) -> bool,
    ) -> Option<S> {
        let slot = self.slot_mut(kind);
        let seat = slot
            .iter()
            .find(|(_, held)| is_current(&held.source))
            .map(|(seat, _)| *seat)?;
        slot.remove(&seat).map(|held| held.source)
    }

    /// The content to serve for `kind`, if a source held for it, on any seat,
    /// satisfies `is_current`. A request addressed to a source that is no
    /// longer held is answered with nothing rather than with a newer
    /// selection's content.
    pub fn content_if_current(
        &self,
        kind: SelectionKind,
        mut is_current: impl FnMut(&S) -> bool,
    ) -> Option<Arc<ClipboardContent>> {
        self.slot(kind)
            .values()
            .find(|held| is_current(&held.source))
            .map(|held| Arc::clone(&held.content))
    }

    /// The content `seat` currently owns for `kind`, whichever source
    /// announced it.
    pub fn own_content(&self, seat: Seat, kind: SelectionKind) -> Option<Arc<ClipboardContent>> {
        self.slot(kind)
            .get(&seat)
            .map(|held| Arc::clone(&held.content))
    }

    /// The plain text `seat` currently owns for `kind`: the plain-text form
    /// of its content, when there is one and it is valid UTF-8.
    pub fn own_text(&self, seat: Seat, kind: SelectionKind) -> Option<Arc<str>> {
        self.own_content(seat, kind)
            .and_then(|content| content.text_plain_str().map(Arc::from))
    }

    /// The seats that own a copy of `kind`, lowest first.
    pub fn seats_owning(&self, kind: SelectionKind) -> impl Iterator<Item = Seat> + '_ {
        self.slot(kind).keys().copied()
    }
}

/// How a send ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// Every byte was written and the pipe closed.
    Complete,
    /// The reader closed its end before everything was written.
    ReaderClosed,
    /// The reader stopped taking data for the whole stall timeout.
    Stalled,
    /// The pipe could not be prepared or written for another reason.
    Failed(io::ErrorKind),
}

/// Writes `data` to `fd` and closes it, giving up when no byte can be written
/// for `stall`.
///
/// The descriptor is the write end of a pipe that the peer created. A reader
/// that wants to poll its end may have created the pipe with `pipe2` and
/// `O_NONBLOCK`, in which case the write end is non-blocking too, and a plain
/// blocking `write_all` fails partway with `EAGAIN` once the pipe fills. The
/// two ends are separate open file descriptions, so this function cannot tell
/// from the reader which it got. It therefore makes the descriptor
/// non-blocking itself, so it behaves the same either way, and waits for
/// writability with `poll`, bounded by the stall timeout. Polling rather than
/// merely clearing the flag is what bounds a reader that never reads: a
/// blocking write to a full pipe nobody drains would park the thread forever.
/// The stall clock restarts after every write that makes progress, so a slow
/// but live reader is never cut off.
pub fn write_with_stall_timeout(fd: OwnedFd, data: &[u8], stall: Duration) -> SendOutcome {
    if let Err(errno) = set_nonblocking(&fd) {
        return SendOutcome::Failed(io::Error::from(errno).kind());
    }
    // The file owns the descriptor from here and closes it on every return.
    let mut file = File::from(fd);
    let mut remaining = data;
    let mut last_progress = Instant::now();
    while !remaining.is_empty() {
        let Some(wait) = stall
            .checked_sub(last_progress.elapsed())
            .filter(|wait| !wait.is_zero())
        else {
            return SendOutcome::Stalled;
        };
        match wait_writable(&file, wait) {
            Ok(()) => {}
            Err(errno) => return SendOutcome::Failed(io::Error::from(errno).kind()),
        }
        match file.write(remaining) {
            Ok(0) => return SendOutcome::Failed(io::ErrorKind::WriteZero),
            Ok(written) => {
                remaining = remaining.get(written..).unwrap_or_default();
                last_progress = Instant::now();
            }
            // Not writable after all, or interrupted: wait again. The stall
            // deadline above still applies, so this cannot spin forever.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                return SendOutcome::ReaderClosed;
            }
            Err(error) => return SendOutcome::Failed(error.kind()),
        }
    }
    SendOutcome::Complete
}

/// Sets `O_NONBLOCK` on `fd`, if it is not set already.
fn set_nonblocking(fd: &OwnedFd) -> Result<(), Errno> {
    let flags = OFlag::from_bits_truncate(fcntl(fd, FcntlArg::F_GETFL)?);
    if !flags.contains(OFlag::O_NONBLOCK) {
        fcntl(fd, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK))?;
    }
    Ok(())
}

/// Waits up to `wait` for `file` to be writable. Returning without it being
/// so (a timeout) is fine: the caller's write then reports `WouldBlock` and
/// the stall deadline decides.
fn wait_writable(file: &File, wait: Duration) -> Result<(), Errno> {
    let timeout = PollTimeout::try_from(wait).unwrap_or(PollTimeout::MAX);
    let mut fds = [PollFd::new(file.as_fd(), PollFlags::POLLOUT)];
    match poll(&mut fds, timeout) {
        Ok(_) | Err(Errno::EINTR) => Ok(()),
        Err(errno) => Err(errno),
    }
}

/// Answers a `send` request for the selection `kind`.
///
/// `content` is what the source behind the request holds, or `None` when it
/// is no longer held. A MIME type that was not offered, no content, or no free
/// place under `slots` closes the pipe without writing, which the reader sees
/// as an empty paste.
///
/// Only the offer check runs on the calling thread; a `STRING` conversion runs
/// on the send thread, after the slot is taken.
///
/// The pipe's file descriptor is duplicated and `pipe` dropped here, on the
/// calling thread: the toolkit's pipe wrapper is registered for an event
/// loop's readiness handling and must not be written to or dropped from
/// another thread. The duplicate and a share of the bytes go to a short-lived
/// thread, which writes them and closes the duplicate.
pub fn serve(
    kind: SelectionKind,
    mime: &str,
    content: Option<Arc<ClipboardContent>>,
    pipe: WritePipe,
    slots: &ThreadSlots,
) {
    let Some(plan) = content.and_then(|content| plan_to_serve(&content, mime)) else {
        // The format name is chosen by a program and is not logged.
        tracing::debug!(?kind, "guest clipboard refused a send request");
        return;
    };
    let fd = match pipe.as_fd().try_clone_to_owned() {
        Ok(fd) => fd,
        Err(error) => {
            tracing::warn!(%error, ?kind, "guest clipboard could not duplicate the send pipe");
            return;
        }
    };
    drop(pipe);
    let Some(slot) = slots.acquire() else {
        // `fd` is dropped on return: the pipe is closed unwritten.
        tracing::debug!(
            ?kind,
            active = slots.active(),
            "guest clipboard has too many sends in flight; answering with nothing"
        );
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("freminal-clip-send".to_owned())
        .spawn(move || {
            // Held until the thread ends, however it ends.
            let _slot = slot;
            // The conversion of `STRING` runs here, with the slot held, and
            // text Latin-1 cannot carry closes the pipe without a write.
            let Some(text) = plan.into_bytes() else {
                tracing::debug!(
                    ?kind,
                    "guest clipboard text does not fit the requested format"
                );
                return;
            };
            let bytes = text.len();
            let outcome = write_with_stall_timeout(fd, &text, SEND_STALL_TIMEOUT);
            match outcome {
                SendOutcome::Failed(error) => {
                    tracing::warn!(?kind, bytes, ?error, "guest clipboard send failed");
                }
                outcome => tracing::debug!(?kind, bytes, ?outcome, "guest clipboard send ended"),
            }
        });
    // On failure the closure, with the duplicate and the slot, was dropped:
    // the pipe is closed and the reader sees an empty paste.
    if let Err(error) = spawned {
        tracing::warn!(%error, ?kind, "guest clipboard could not start a send thread");
    }
}

#[cfg(test)]
mod tests {
    use std::io::{PipeReader, Read};
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    /// What a request for `mime` is served with, conversion included.
    fn bytes_to_serve(content: &ClipboardContent, mime: &str) -> Option<Arc<[u8]>> {
        plan_to_serve(content, mime)?.into_bytes()
    }

    fn pipe() -> (PipeReader, OwnedFd) {
        let (reader, writer) = io::pipe().expect("pipe");
        (reader, OwnedFd::from(writer))
    }

    /// Reads to end of file on another thread.
    fn read_all(mut reader: PipeReader) -> thread::JoinHandle<Vec<u8>> {
        thread::spawn(move || {
            let mut buffer = Vec::new();
            reader.read_to_end(&mut buffer).expect("read");
            buffer
        })
    }

    fn payload(len: usize) -> Vec<u8> {
        (0..len)
            .map(|index| u8::try_from(index % 251).expect("fits"))
            .collect()
    }

    fn is_nonblocking(fd: &OwnedFd) -> bool {
        let flags = OFlag::from_bits_truncate(fcntl(fd, FcntlArg::F_GETFL).expect("getfl"));
        flags.contains(OFlag::O_NONBLOCK)
    }

    // -- offer sets --------------------------------------------------------

    fn mime(name: &str) -> MimeType {
        MimeType::new(name).expect("valid mime type")
    }

    fn entry(name: &str, data: &[u8]) -> (MimeType, Arc<[u8]>) {
        (mime(name), Arc::from(data))
    }

    fn names(content: &ClipboardContent) -> Vec<String> {
        offered_names(content)
    }

    #[test]
    fn a_text_copy_is_offered_under_the_three_utf8_spellings_in_order() {
        assert_eq!(
            OFFERED_MIME_TYPES,
            ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
        );
        let content = ClipboardContent::from_text("hi");
        assert_eq!(names(&content), OFFERED_MIME_TYPES);
        // Latin-1 and owner-chosen encodings are not claimed for UTF-8 bytes.
        assert!(!names(&content).iter().any(|name| name == "STRING"));
        assert!(!names(&content).iter().any(|name| name == "TEXT"));
    }

    #[test]
    fn an_image_only_copy_is_offered_without_any_text_spelling() {
        let content = ClipboardContent {
            entries: vec![entry("image/png", b"png")],
            aliases: vec![(mime("image/x-png"), mime("image/png"))],
        };
        assert_eq!(names(&content), ["image/png", "image/x-png"]);
    }

    #[test]
    fn mixed_content_is_offered_text_first_then_the_rest_once_each() {
        let content = ClipboardContent {
            entries: vec![entry("image/png", b"png"), entry("text/plain", b"hi")],
            aliases: vec![
                (mime("image/x-png"), mime("image/png")),
                (mime("UTF8_STRING"), mime("text/plain")),
            ],
        };
        assert_eq!(
            names(&content),
            [
                "text/plain;charset=utf-8",
                "UTF8_STRING",
                "text/plain",
                "image/png",
                "image/x-png"
            ]
        );
    }

    #[test]
    fn serve_bytes_come_from_an_entry_an_alias_and_a_text_spelling() {
        let content = ClipboardContent {
            entries: vec![entry("image/png", b"png"), entry("text/plain", b"hi")],
            aliases: vec![(mime("image/x-png"), mime("image/png"))],
        };
        let served = |name: &str| bytes_to_serve(&content, name).map(|bytes| bytes.to_vec());
        assert_eq!(served("image/png"), Some(b"png".to_vec()));
        assert_eq!(served("image/x-png"), Some(b"png".to_vec()));
        for spelling in OFFERED_MIME_TYPES {
            assert_eq!(served(spelling), Some(b"hi".to_vec()), "{spelling}");
        }
    }

    #[test]
    fn string_is_served_as_latin1_when_every_character_fits_and_refused_otherwise() {
        let fits = ClipboardContent {
            entries: vec![entry("STRING", "h\u{e9}llo".as_bytes())],
            aliases: Vec::new(),
        };
        assert_eq!(
            bytes_to_serve(&fits, "STRING").map(|bytes| bytes.to_vec()),
            Some(vec![b'h', 0xe9, b'l', b'l', b'o'])
        );
        // The UTF-8 spellings are served as stored.
        assert_eq!(
            bytes_to_serve(&fits, "UTF8_STRING").map(|bytes| bytes.to_vec()),
            Some("h\u{e9}llo".as_bytes().to_vec())
        );
        let wide = ClipboardContent {
            entries: vec![entry("STRING", "price \u{20ac}5".as_bytes())],
            aliases: Vec::new(),
        };
        assert_eq!(bytes_to_serve(&wide, "STRING"), None, "past U+00FF");
        // The decision is made without converting: even text that cannot be
        // converted gets a plan, and the conversion fails only when run.
        assert!(matches!(
            plan_to_serve(&wide, "STRING"),
            Some(ServePlan::Latin1(_))
        ));
        assert!(
            plan_to_serve(&wide, "STRING")
                .and_then(ServePlan::into_bytes)
                .is_none()
        );
        assert!(matches!(
            plan_to_serve(&wide, "UTF8_STRING"),
            Some(ServePlan::Bytes(_))
        ));
        assert_eq!(
            bytes_to_serve(&wide, "text/plain").map(|bytes| bytes.to_vec()),
            Some("price \u{20ac}5".as_bytes().to_vec())
        );
    }

    #[test]
    fn serve_bytes_are_refused_for_a_name_that_was_not_offered() {
        let content = ClipboardContent {
            entries: vec![entry("image/png", b"png"), entry("text/plain", b"hi")],
            aliases: Vec::new(),
        };
        for refused in [
            "text/html",
            "STRING",
            "TEXT",
            "utf8_string",
            "",
            "image/PNG",
        ] {
            assert_eq!(bytes_to_serve(&content, refused), None, "{refused:?}");
        }
    }

    #[test]
    fn serve_bytes_for_an_image_only_copy_never_answer_a_text_request() {
        let content = ClipboardContent {
            entries: vec![entry("image/png", b"png")],
            aliases: Vec::new(),
        };
        assert_eq!(bytes_to_serve(&content, "text/plain"), None);
        assert_eq!(bytes_to_serve(&content, "UTF8_STRING"), None);
    }

    // -- local copies ------------------------------------------------------

    /// Content held under the `STRING` name alone.
    fn string_entry(value: &str) -> Arc<ClipboardContent> {
        Arc::new(ClipboardContent {
            entries: vec![entry("STRING", value.as_bytes())],
            aliases: Vec::new(),
        })
    }

    fn text(value: &str) -> Arc<ClipboardContent> {
        Arc::new(ClipboardContent::from_text(value))
    }

    /// The plain text of the content `content_if_current` found.
    fn served_text(content: Option<Arc<ClipboardContent>>) -> Option<String> {
        content.and_then(|content| content.text_plain_str().map(str::to_owned))
    }

    /// A store keyed by integer seats and holding integer sources.
    type Store = OwnedSelections<u8, u32>;

    const CLIP: SelectionKind = SelectionKind::Clipboard;
    const PRIM: SelectionKind = SelectionKind::Primary;

    #[test]
    fn a_new_store_owns_nothing() {
        let store = Store::default();
        assert_eq!(store.own_text(1, CLIP), None);
        assert_eq!(store.own_text(1, PRIM), None);
        assert_eq!(store.seats_owning(CLIP).next(), None);
    }

    #[test]
    fn replace_stores_the_copy_per_kind() {
        let mut store = Store::default();
        assert_eq!(store.replace(1, CLIP, 1, text("clip")), None);
        assert_eq!(store.replace(1, PRIM, 2, text("prim")), None);
        assert_eq!(store.own_text(1, CLIP).as_deref(), Some("clip"));
        assert_eq!(store.own_text(1, PRIM).as_deref(), Some("prim"));
    }

    #[test]
    fn replace_hands_back_the_displaced_source() {
        let mut store = Store::default();
        store.replace(1, CLIP, 1, text("old"));
        assert_eq!(store.replace(1, CLIP, 2, text("new")), Some(1));
        assert_eq!(store.own_text(1, CLIP).as_deref(), Some("new"));
    }

    #[test]
    fn a_copy_on_one_seat_does_not_answer_another_seats_read() {
        let mut store = Store::default();
        store.replace(2, CLIP, 20, text("on two"));
        assert_eq!(store.own_text(1, CLIP), None);
        assert_eq!(store.own_text(2, CLIP).as_deref(), Some("on two"));
    }

    #[test]
    fn a_copy_on_another_seat_leaves_the_first_seats_source_alive() {
        let mut store = Store::default();
        store.replace(1, CLIP, 10, text("on one"));
        // Seat 2 has no source to displace, and seat 1's is not handed back.
        assert_eq!(store.replace(2, CLIP, 20, text("on two")), None);
        assert_eq!(store.own_text(1, CLIP).as_deref(), Some("on one"));
        assert_eq!(store.own_text(2, CLIP).as_deref(), Some("on two"));
        // Both sources are still current, so each can still be served.
        assert_eq!(
            served_text(store.content_if_current(CLIP, |held| *held == 10)).as_deref(),
            Some("on one")
        );
        assert_eq!(
            served_text(store.content_if_current(CLIP, |held| *held == 20)).as_deref(),
            Some("on two")
        );
    }

    #[test]
    fn replacing_on_one_seat_displaces_only_that_seats_source() {
        let mut store = Store::default();
        store.replace(1, CLIP, 10, text("one"));
        store.replace(2, CLIP, 20, text("two"));
        assert_eq!(store.replace(2, CLIP, 21, text("two again")), Some(20));
        assert_eq!(store.own_text(1, CLIP).as_deref(), Some("one"));
        assert_eq!(store.own_text(2, CLIP).as_deref(), Some("two again"));
    }

    #[test]
    fn a_seat_keeps_one_copy_per_kind() {
        let mut store = Store::default();
        store.replace(1, CLIP, 10, text("clip"));
        store.replace(1, PRIM, 11, text("prim"));
        assert_eq!(store.replace(1, PRIM, 12, text("prim 2")), Some(11));
        assert_eq!(store.own_text(1, CLIP).as_deref(), Some("clip"));
    }

    #[test]
    fn seats_owning_lists_the_seats_with_a_copy_of_the_kind_lowest_first() {
        let mut store = Store::default();
        store.replace(7, CLIP, 1, text("a"));
        store.replace(3, CLIP, 2, text("b"));
        store.replace(5, PRIM, 3, text("c"));
        assert_eq!(store.seats_owning(CLIP).collect::<Vec<_>>(), vec![3, 7]);
        assert_eq!(store.seats_owning(PRIM).collect::<Vec<_>>(), vec![5]);
    }

    #[test]
    fn a_stale_cancel_keeps_the_newer_copy() {
        let mut store = Store::default();
        store.replace(1, CLIP, 1, text("old"));
        store.replace(1, CLIP, 2, text("new"));
        // The compositor cancels the source we replaced.
        assert_eq!(store.cancel(CLIP, |held| *held == 1), None);
        assert_eq!(store.own_text(1, CLIP).as_deref(), Some("new"));
    }

    #[test]
    fn a_stale_cancel_keeps_the_newer_copies_on_every_seat() {
        let mut store = Store::default();
        store.replace(1, CLIP, 10, text("one"));
        store.replace(2, CLIP, 20, text("two"));
        assert_eq!(store.cancel(CLIP, |held| *held == 99), None);
        assert_eq!(store.own_text(1, CLIP).as_deref(), Some("one"));
        assert_eq!(store.own_text(2, CLIP).as_deref(), Some("two"));
    }

    #[test]
    fn cancelling_the_current_source_drops_its_copy() {
        let mut store = Store::default();
        store.replace(1, CLIP, 7, text("mine"));
        assert_eq!(store.cancel(CLIP, |held| *held == 7), Some(7));
        assert_eq!(store.own_text(1, CLIP), None);
    }

    #[test]
    fn cancel_finds_the_source_on_any_seat_and_leaves_the_others() {
        let mut store = Store::default();
        store.replace(1, CLIP, 10, text("one"));
        store.replace(2, CLIP, 20, text("two"));
        store.replace(3, CLIP, 30, text("three"));
        assert_eq!(store.cancel(CLIP, |held| *held == 20), Some(20));
        assert_eq!(store.own_text(1, CLIP).as_deref(), Some("one"));
        assert_eq!(store.own_text(2, CLIP), None);
        assert_eq!(store.own_text(3, CLIP).as_deref(), Some("three"));
    }

    #[test]
    fn cancelling_one_kind_leaves_the_other() {
        let mut store = Store::default();
        store.replace(1, CLIP, 1, text("clip"));
        store.replace(1, PRIM, 2, text("prim"));
        assert_eq!(store.cancel(PRIM, |held| *held == 2), Some(2));
        assert_eq!(store.own_text(1, PRIM), None);
        assert_eq!(store.own_text(1, CLIP).as_deref(), Some("clip"));
    }

    #[test]
    fn release_kind_drops_that_kind_on_every_seat_and_not_the_other_kind() {
        let mut store = Store::default();
        store.replace(1, CLIP, 1, text("clip one"));
        store.replace(2, CLIP, 2, text("clip two"));
        store.replace(1, PRIM, 3, text("prim one"));
        store.replace(2, PRIM, 4, text("prim two"));
        assert_eq!(store.release_kind(CLIP), vec![1, 2]);
        assert_eq!(store.own_text(1, CLIP), None);
        assert_eq!(store.own_text(2, CLIP), None);
        assert_eq!(store.own_text(1, PRIM).as_deref(), Some("prim one"));
        assert_eq!(store.own_text(2, PRIM).as_deref(), Some("prim two"));
        assert_eq!(store.release_kind(CLIP), Vec::<u32>::new());
    }

    #[test]
    fn release_seat_drops_both_kinds_of_that_seat_only() {
        let mut store = Store::default();
        store.replace(1, CLIP, 1, text("clip one"));
        store.replace(1, PRIM, 2, text("prim one"));
        store.replace(2, CLIP, 3, text("clip two"));
        store.replace(2, PRIM, 4, text("prim two"));
        assert_eq!(store.release_seat(1), vec![1, 2]);
        assert_eq!(store.own_text(1, CLIP), None);
        assert_eq!(store.own_text(1, PRIM), None);
        assert_eq!(store.own_text(2, CLIP).as_deref(), Some("clip two"));
        assert_eq!(store.own_text(2, PRIM).as_deref(), Some("prim two"));
        // A seat that holds nothing, or was already released, gives up nothing.
        assert_eq!(store.release_seat(1), Vec::<u32>::new());
        assert_eq!(store.release_seat(9), Vec::<u32>::new());
    }

    #[test]
    fn release_drops_one_kind_on_one_seat_only() {
        let mut store = Store::default();
        store.replace(1, CLIP, 1, text("clip one"));
        store.replace(1, PRIM, 2, text("prim one"));
        store.replace(2, CLIP, 3, text("clip two"));
        assert_eq!(store.release(1, CLIP), Some(1));
        assert_eq!(store.own_text(1, CLIP), None);
        assert_eq!(store.own_text(1, PRIM).as_deref(), Some("prim one"));
        assert_eq!(store.own_text(2, CLIP).as_deref(), Some("clip two"));
        // Nothing held, or already released, gives up nothing.
        assert_eq!(store.release(1, CLIP), None);
        assert_eq!(store.release(9, PRIM), None);
    }

    #[test]
    fn cancel_of_an_empty_kind_does_nothing() {
        let mut store = Store::default();
        assert_eq!(store.cancel(CLIP, |_| true), None);
    }

    #[test]
    fn text_is_served_only_for_the_held_source() {
        let mut store = Store::default();
        store.replace(1, CLIP, 2, text("new"));
        assert_eq!(
            served_text(store.content_if_current(CLIP, |held| *held == 2)).as_deref(),
            Some("new")
        );
        assert_eq!(store.content_if_current(CLIP, |held| *held == 1), None);
        assert_eq!(store.content_if_current(PRIM, |_| true), None);
    }

    #[test]
    fn text_is_served_for_a_source_held_on_any_seat() {
        let mut store = Store::default();
        store.replace(1, CLIP, 10, text("one"));
        store.replace(2, CLIP, 20, text("two"));
        assert_eq!(
            served_text(store.content_if_current(CLIP, |held| *held == 20)).as_deref(),
            Some("two")
        );
        assert_eq!(
            served_text(store.content_if_current(CLIP, |held| *held == 10)).as_deref(),
            Some("one")
        );
    }

    // -- the send writer ---------------------------------------------------

    #[test]
    fn writer_delivers_everything_and_closes_the_pipe() {
        let (reader, writer) = pipe();
        let data = payload(1000);
        let received = read_all(reader);
        let outcome = write_with_stall_timeout(writer, &data, SEND_STALL_TIMEOUT);
        assert_eq!(outcome, SendOutcome::Complete);
        // End of file reaching the reader proves the descriptor was closed.
        assert_eq!(received.join().expect("reader"), data);
    }

    #[test]
    fn writer_sends_an_empty_payload_and_closes() {
        let (reader, writer) = pipe();
        let received = read_all(reader);
        assert_eq!(
            write_with_stall_timeout(writer, &[], SEND_STALL_TIMEOUT),
            SendOutcome::Complete
        );
        assert_eq!(received.join().expect("reader"), Vec::<u8>::new());
    }

    /// The write end is non-blocking, as it is when the peer created the pipe
    /// with `pipe2(O_NONBLOCK)`, and the reader takes nothing until the pipe
    /// is full. The write therefore meets a full pipe and has to wait for
    /// writability; a plain blocking `write_all` fails with `EAGAIN` here.
    /// The reader is released by the test once the pipe is known to be full,
    /// not by a clock, so no host speed changes what the write meets.
    #[test]
    fn writer_survives_a_nonblocking_pipe_with_a_late_reader() {
        let (mut reader, writer) = pipe();
        set_nonblocking(&writer).expect("set non-blocking");
        assert!(is_nonblocking(&writer));
        // Shares the write end's open file description, to see when it fills.
        let probe = writer.try_clone().expect("duplicate");
        let data = payload(4 * 1024 * 1024);
        let expected = data.clone();
        let (release, gate) = mpsc::channel::<()>();
        let received = thread::spawn(move || {
            gate.recv().expect("released");
            let mut buffer = Vec::new();
            let mut chunk = [0_u8; 16 * 1024];
            loop {
                match reader.read(&mut chunk).expect("read") {
                    0 => break,
                    count => buffer.extend_from_slice(chunk.get(..count).expect("in range")),
                }
            }
            buffer
        });
        // Only a bug can reach this bound: a stall needs the reader to take
        // nothing for the whole of it once it has been released.
        let sender =
            thread::spawn(move || write_with_stall_timeout(writer, &data, Duration::from_secs(60)));
        wait_until_full(&probe);
        // The reader sees end of file only when every write end is closed.
        drop(probe);
        release.send(()).expect("release the reader");
        assert_eq!(sender.join().expect("sender"), SendOutcome::Complete);
        assert!(received.join().expect("reader") == expected, "bytes differ");
    }

    /// Waits until a write to `fd` would block because its pipe is full.
    ///
    /// A full pipe is the absence of an event, so this asks the kernel with a
    /// bounded `poll`: while the pipe has room the call returns at once, and
    /// when it stays unwritable for the whole interval the pipe is full.
    fn wait_until_full(fd: &OwnedFd) {
        let give_up = Instant::now() + Duration::from_secs(10);
        loop {
            let mut fds = [PollFd::new(fd.as_fd(), PollFlags::POLLOUT)];
            poll(&mut fds, PollTimeout::from(20_u8)).expect("poll");
            let writable = fds[0]
                .revents()
                .is_some_and(|events| events.contains(PollFlags::POLLOUT));
            if !writable {
                return;
            }
            assert!(Instant::now() < give_up, "the pipe never filled");
        }
    }

    /// The premise of the late-reader test: a plain write to a full
    /// non-blocking pipe fails with `WouldBlock` rather than waiting.
    #[test]
    fn a_plain_write_to_a_full_nonblocking_pipe_would_block() {
        let (_reader, writer) = pipe();
        set_nonblocking(&writer).expect("set non-blocking");
        let mut file = File::from(writer);
        let data = payload(4 * 1024 * 1024);
        let error = file.write_all(&data).expect_err("the pipe fills up");
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn writer_makes_a_blocking_descriptor_non_blocking_itself() {
        // Complete runs against a descriptor that starts blocking: the write
        // must not depend on the reader's choice either way.
        let (reader, writer) = pipe();
        assert!(!is_nonblocking(&writer));
        let data = payload(512 * 1024);
        let received = read_all(reader);
        let outcome = write_with_stall_timeout(writer, &data, Duration::from_secs(5));
        assert_eq!(outcome, SendOutcome::Complete);
        assert!(received.join().expect("reader") == data, "bytes differ");
    }

    #[test]
    fn writer_gives_up_on_a_reader_that_never_reads() {
        // The reader stays open but is never read, so the pipe fills.
        let (_reader, writer) = pipe();
        let data = payload(4 * 1024 * 1024);
        let started = Instant::now();
        let outcome = write_with_stall_timeout(writer, &data, Duration::from_millis(100));
        assert_eq!(outcome, SendOutcome::Stalled);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_reader_that_closes_early_ends_the_write_quietly() {
        let (reader, writer) = pipe();
        drop(reader);
        let data = payload(1000);
        assert_eq!(
            write_with_stall_timeout(writer, &data, SEND_STALL_TIMEOUT),
            SendOutcome::ReaderClosed
        );
    }

    #[test]
    fn a_reader_that_closes_midway_ends_the_write_quietly() {
        let (mut reader, writer) = pipe();
        let data = payload(4 * 1024 * 1024);
        let closer = thread::spawn(move || {
            let mut chunk = [0_u8; 4096];
            let _ = reader.read(&mut chunk).expect("read");
            drop(reader);
        });
        let outcome = write_with_stall_timeout(writer, &data, Duration::from_secs(5));
        closer.join().expect("closer");
        assert_eq!(outcome, SendOutcome::ReaderClosed);
    }

    // -- serving a request -------------------------------------------------

    fn write_pipe() -> (PipeReader, WritePipe) {
        let (reader, writer) = pipe();
        (reader, WritePipe::from(writer))
    }

    fn slots() -> ThreadSlots {
        ThreadSlots::new(MAX_SEND_THREADS)
    }

    /// Waits for `slots` to drop to `expected`: a send thread gives its place
    /// back only after it has closed the pipe, so the reader can see end of
    /// file first.
    fn wait_for_active(slots: &ThreadSlots, expected: usize) {
        assert_eq!(
            slots.wait_for_active(expected, Duration::from_secs(10)),
            expected
        );
    }

    #[test]
    fn serve_writes_the_text_off_the_calling_thread() {
        let (reader, pipe) = write_pipe();
        let received = read_all(reader);
        serve(
            SelectionKind::Clipboard,
            "text/plain;charset=utf-8",
            Some(text("héllo")),
            pipe,
            &slots(),
        );
        assert_eq!(received.join().expect("reader"), "héllo".as_bytes());
    }

    #[test]
    fn serve_converts_string_to_latin1_on_the_send_thread_and_releases_its_slot() {
        let slots = slots();
        let (reader, pipe) = write_pipe();
        let received = read_all(reader);
        serve(
            SelectionKind::Clipboard,
            "STRING",
            Some(string_entry("na\u{ef}ve")),
            pipe,
            &slots,
        );
        assert_eq!(received.join().expect("reader"), b"na\xefve");
        wait_for_active(&slots, 0);
    }

    #[test]
    fn serve_closes_the_pipe_unwritten_for_string_text_latin1_cannot_carry() {
        let slots = slots();
        let (reader, pipe) = write_pipe();
        serve(
            SelectionKind::Clipboard,
            "STRING",
            Some(string_entry("日本")),
            pipe,
            &slots,
        );
        assert_eq!(read_all(reader).join().expect("reader"), Vec::<u8>::new());
        wait_for_active(&slots, 0);
    }

    #[test]
    fn serve_closes_the_pipe_for_a_type_that_was_not_offered() {
        let (reader, pipe) = write_pipe();
        serve(
            SelectionKind::Clipboard,
            "text/html",
            Some(text("x")),
            pipe,
            &slots(),
        );
        assert_eq!(read_all(reader).join().expect("reader"), Vec::<u8>::new());
    }

    #[test]
    fn a_refused_send_logs_none_of_the_requested_type_name() {
        let (reader, pipe) = write_pipe();
        let lines = crate::log_capture::capture(|| {
            serve(
                SelectionKind::Clipboard,
                "x-marker/type",
                Some(text("MARKERDATA")),
                pipe,
                &slots(),
            );
        });
        assert!(
            lines.iter().any(|line| line.contains("refused a send")),
            "the refusal is logged: {lines:?}"
        );
        for line in &lines {
            assert!(!line.contains("x-marker"), "{line}");
            assert!(!line.contains("MARKERDATA"), "{line}");
        }
        assert_eq!(read_all(reader).join().expect("reader"), Vec::<u8>::new());
    }

    #[test]
    fn serve_writes_nothing_for_the_x11_atoms_that_are_not_offered() {
        for mime in ["STRING", "TEXT"] {
            let (reader, pipe) = write_pipe();
            serve(
                SelectionKind::Clipboard,
                mime,
                Some(text("héllo")),
                pipe,
                &slots(),
            );
            assert_eq!(
                read_all(reader).join().expect("reader"),
                Vec::<u8>::new(),
                "{mime}"
            );
        }
    }

    #[test]
    fn serve_closes_the_pipe_when_the_source_is_no_longer_held() {
        let (reader, pipe) = write_pipe();
        serve(SelectionKind::Primary, "UTF8_STRING", None, pipe, &slots());
        assert_eq!(read_all(reader).join().expect("reader"), Vec::<u8>::new());
    }

    #[test]
    fn serve_writes_an_entry_an_alias_and_a_text_spelling() {
        let content = Arc::new(ClipboardContent {
            entries: vec![entry("image/png", b"\x89PNG"), entry("text/plain", b"hi")],
            aliases: vec![(mime("image/x-png"), mime("image/png"))],
        });
        for (name, expected) in [
            ("image/png", &b"\x89PNG"[..]),
            ("image/x-png", b"\x89PNG"),
            ("UTF8_STRING", b"hi"),
        ] {
            let (reader, pipe) = write_pipe();
            let received = read_all(reader);
            serve(
                SelectionKind::Clipboard,
                name,
                Some(Arc::clone(&content)),
                pipe,
                &slots(),
            );
            assert_eq!(received.join().expect("reader"), expected, "{name}");
        }
    }

    #[test]
    fn serve_closes_the_pipe_for_an_unoffered_name_of_mixed_content() {
        let content = Arc::new(ClipboardContent {
            entries: vec![entry("image/png", b"png"), entry("text/plain", b"hi")],
            aliases: Vec::new(),
        });
        let (reader, pipe) = write_pipe();
        serve(
            SelectionKind::Primary,
            "text/html",
            Some(content),
            pipe,
            &slots(),
        );
        assert_eq!(read_all(reader).join().expect("reader"), Vec::<u8>::new());
    }

    // -- the send-thread cap -----------------------------------------------

    #[test]
    fn serve_at_the_cap_starts_no_thread_and_closes_the_pipe() {
        let slots = ThreadSlots::new(2);
        let held = (
            slots.acquire().expect("first"),
            slots.acquire().expect("second"),
        );
        let (reader, pipe) = write_pipe();
        serve(
            SelectionKind::Clipboard,
            "text/plain;charset=utf-8",
            Some(text("never written")),
            pipe,
            &slots,
        );
        // The reader sees end of file with nothing in it: nothing wrote.
        assert_eq!(read_all(reader).join().expect("reader"), Vec::<u8>::new());
        // A thread that had been started would have taken a slot, and
        // returned it by now.
        assert_eq!(slots.active(), 2);
        drop(held);
        assert_eq!(slots.active(), 0);
    }

    #[test]
    fn serve_returns_its_slot_when_the_send_ends() {
        let slots = ThreadSlots::new(3);
        for _ in 0..6 {
            let (reader, pipe) = write_pipe();
            let received = read_all(reader);
            serve(
                SelectionKind::Primary,
                "UTF8_STRING",
                Some(text("abc")),
                pipe,
                &slots,
            );
            assert_eq!(received.join().expect("reader"), b"abc");
            // Reusing one counter six times over a cap of three only works if
            // finished threads give their places back.
            wait_for_active(&slots, 0);
        }
    }
}
