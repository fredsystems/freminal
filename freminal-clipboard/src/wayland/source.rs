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

use crate::SelectionKind;
use crate::thread_slots::ThreadSlots;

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

/// Whether `mime` is one of the types a copy offers.
pub fn is_offered(mime: &str) -> bool {
    OFFERED_MIME_TYPES.contains(&mime)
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

/// One selection we own: the source that announced it and the text behind it.
struct Held<S> {
    source: S,
    text: Arc<str>,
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

    /// Makes `source` the owner of `kind` on `seat`, with `text` as its local
    /// copy, and hands back the source it displaced from that seat. The other
    /// seats' copies are untouched. The caller drops the displaced source only
    /// after the new one has been announced to the compositor, so the
    /// displaced source is never the live selection when it is destroyed.
    pub fn replace(
        &mut self,
        seat: Seat,
        kind: SelectionKind,
        source: S,
        text: Arc<str>,
    ) -> Option<S> {
        self.slot_mut(kind)
            .insert(seat, Held { source, text })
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

    /// The text to serve for `kind`, if a source held for it, on any seat,
    /// satisfies `is_current`. A request addressed to a source that is no
    /// longer held is answered with nothing rather than with a newer
    /// selection's text.
    pub fn text_if_current(
        &self,
        kind: SelectionKind,
        mut is_current: impl FnMut(&S) -> bool,
    ) -> Option<Arc<str>> {
        self.slot(kind)
            .values()
            .find(|held| is_current(&held.source))
            .map(|held| Arc::clone(&held.text))
    }

    /// The text `seat` currently owns for `kind`, whichever source announced
    /// it.
    pub fn own_text(&self, seat: Seat, kind: SelectionKind) -> Option<Arc<str>> {
        self.slot(kind)
            .get(&seat)
            .map(|held| Arc::clone(&held.text))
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
/// `text` is what the source behind the request holds, or `None` when it is
/// no longer held. A MIME type that was not offered, no text, or no free place
/// under `slots` closes the pipe without writing, which the reader sees as an
/// empty paste.
///
/// The pipe's file descriptor is duplicated and `pipe` dropped here, on the
/// calling thread: the toolkit's pipe wrapper is registered for an event
/// loop's readiness handling and must not be written to or dropped from
/// another thread. The duplicate and a share of the text go to a short-lived
/// thread, which writes them and closes the duplicate.
pub fn serve(
    kind: SelectionKind,
    mime: &str,
    text: Option<Arc<str>>,
    pipe: WritePipe,
    slots: &ThreadSlots,
) {
    let Some(text) = text.filter(|_| is_offered(mime)) else {
        tracing::debug!(?kind, mime, "guest clipboard refused a send request");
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
            let bytes = text.len();
            let outcome = write_with_stall_timeout(fd, text.as_bytes(), SEND_STALL_TIMEOUT);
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

    // -- mime list ---------------------------------------------------------

    #[test]
    fn every_offered_type_is_recognised_and_others_are_not() {
        for mime in OFFERED_MIME_TYPES {
            assert!(is_offered(mime), "{mime}");
        }
        assert!(!is_offered("text/html"));
        assert!(!is_offered("image/png"));
        assert!(!is_offered(""));
        // Matching is exact: MIME types are not case-folded here.
        assert!(!is_offered("utf8_string"));
    }

    #[test]
    fn offered_types_are_the_three_utf8_spellings() {
        assert_eq!(OFFERED_MIME_TYPES[0], "text/plain;charset=utf-8");
        assert_eq!(
            OFFERED_MIME_TYPES,
            ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
        );
        // Latin-1 and owner-chosen encodings are not claimed for UTF-8 bytes.
        assert!(!OFFERED_MIME_TYPES.contains(&"STRING"));
        assert!(!OFFERED_MIME_TYPES.contains(&"TEXT"));
        assert!(!is_offered("STRING"));
        assert!(!is_offered("TEXT"));
    }

    // -- local copies ------------------------------------------------------

    fn text(value: &str) -> Arc<str> {
        Arc::from(value)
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
            store.text_if_current(CLIP, |held| *held == 10).as_deref(),
            Some("on one")
        );
        assert_eq!(
            store.text_if_current(CLIP, |held| *held == 20).as_deref(),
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
            store.text_if_current(CLIP, |held| *held == 2).as_deref(),
            Some("new")
        );
        assert_eq!(store.text_if_current(CLIP, |held| *held == 1), None);
        assert_eq!(store.text_if_current(PRIM, |_| true), None);
    }

    #[test]
    fn text_is_served_for_a_source_held_on_any_seat() {
        let mut store = Store::default();
        store.replace(1, CLIP, 10, text("one"));
        store.replace(2, CLIP, 20, text("two"));
        assert_eq!(
            store.text_if_current(CLIP, |held| *held == 20).as_deref(),
            Some("two")
        );
        assert_eq!(
            store.text_if_current(CLIP, |held| *held == 10).as_deref(),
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
    fn wait_until_full(fd: &OwnedFd) {
        let give_up = Instant::now() + Duration::from_secs(10);
        loop {
            let mut fds = [PollFd::new(fd.as_fd(), PollFlags::POLLOUT)];
            poll(&mut fds, PollTimeout::ZERO).expect("poll");
            let writable = fds[0]
                .revents()
                .is_some_and(|events| events.contains(PollFlags::POLLOUT));
            if !writable {
                return;
            }
            assert!(Instant::now() < give_up, "the pipe never filled");
            thread::sleep(Duration::from_millis(1));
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
        let deadline = Instant::now() + Duration::from_secs(10);
        while slots.active() != expected && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(slots.active(), expected);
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
