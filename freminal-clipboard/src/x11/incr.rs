//! Sending a large selection in pieces (ICCCM section 2.7.2, `INCR`).
//!
//! A selection too big for one property is sent as a series: the requestor
//! is told the type is `INCR`, then deletes the property each time it has
//! taken a piece and the owner writes the next, until a zero-length piece
//! ends the transfer. This module holds the arithmetic and the per-transfer
//! state; the owner thread does the protocol requests.

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use x11rb::protocol::xproto::{Atom, Window};

/// The largest piece of a transfer, in bytes. A single property write above
/// this is never made, however large the server's request limit is: a piece
/// the requestor can take quickly keeps its deletes, and so the transfer,
/// moving.
pub const MAX_CHUNK: usize = 256 * 1024;

/// The smallest piece, so a server that reports a tiny request limit still
/// makes progress.
const MIN_CHUNK: usize = 256;

/// Room kept for a `ChangeProperty` request's own header and padding.
const REQUEST_OVERHEAD: usize = 64;

/// How long a transfer may go without its requestor deleting the property
/// before it is abandoned, so a requestor that stops reading, or whose window
/// is gone, does not hold a transfer slot for ever.
pub const SEND_STALL_TIMEOUT: Duration = Duration::from_secs(2);

/// The most transfers in progress at once. A requestor starts one with a
/// single request, and a transfer lives until the requestor finishes or
/// stalls, so without a cap a client issuing requests could pile up buffers
/// and state without limit. A request over the cap is refused.
pub const MAX_INCR_SENDS: usize = 8;

/// The size of one piece, and so the largest selection sent in one property,
/// for a server whose largest request is `max_request_bytes`.
pub fn chunk_size(max_request_bytes: usize) -> usize {
    max_request_bytes
        .saturating_sub(REQUEST_OVERHEAD)
        .clamp(MIN_CHUNK, MAX_CHUNK)
}

/// Whether `len` bytes are sent as a series: only when they do not fit in one
/// piece.
pub const fn needs_incr(len: usize, chunk: usize) -> bool {
    len > chunk
}

/// The lower bound on the transfer's size the `INCR` property announces.
pub fn size_hint(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

/// One transfer in progress.
pub struct IncrSend {
    requestor: Window,
    property: Atom,
    type_: Atom,
    data: Arc<[u8]>,
    chunk: usize,
    offset: usize,
    last_activity: Instant,
}

impl IncrSend {
    /// A transfer of `data` to `property` on `requestor`, typed `type_`, in
    /// pieces of `chunk` bytes, started at `now`.
    pub fn new(
        requestor: Window,
        property: Atom,
        type_: Atom,
        data: Arc<[u8]>,
        chunk: usize,
        now: Instant,
    ) -> Self {
        Self {
            requestor,
            property,
            type_,
            data,
            chunk: chunk.max(1),
            offset: 0,
            last_activity: now,
        }
    }

    /// The window receiving the transfer.
    pub const fn requestor(&self) -> Window {
        self.requestor
    }

    /// The type each piece is written with.
    pub const fn type_(&self) -> Atom {
        self.type_
    }

    /// Whether this is the transfer to `property` on `requestor`.
    pub const fn is_for(&self, requestor: Window, property: Atom) -> bool {
        self.requestor == requestor && self.property == property
    }

    /// The bytes of the next piece, as a range of the data, taken at `now`.
    /// An empty range is the zero-length piece that ends the transfer.
    pub fn next_range(&mut self, now: Instant) -> Range<usize> {
        self.last_activity = now;
        let start = self.offset;
        let end = start.saturating_add(self.chunk).min(self.data.len());
        self.offset = end;
        start..end
    }

    /// The piece for `range`; empty if the range is not inside the data.
    pub fn piece(&self, range: Range<usize>) -> &[u8] {
        self.data.get(range).unwrap_or_default()
    }

    /// When this transfer is abandoned if its requestor does nothing.
    pub fn stall_deadline(&self) -> Instant {
        self.last_activity + SEND_STALL_TIMEOUT
    }

    /// Whether the requestor has done nothing for the stall timeout at `now`.
    pub fn is_stalled(&self, now: Instant) -> bool {
        now >= self.stall_deadline()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transfer(len: usize, chunk: usize) -> IncrSend {
        IncrSend::new(1, 2, 3, Arc::from(vec![7_u8; len]), chunk, Instant::now())
    }

    /// Drives a transfer to its end, returning the piece lengths including the
    /// final zero-length one.
    fn lengths(mut send: IncrSend) -> Vec<usize> {
        let now = Instant::now();
        let mut lengths = Vec::new();
        loop {
            let range = send.next_range(now);
            lengths.push(send.piece(range.clone()).len());
            if range.is_empty() {
                return lengths;
            }
        }
    }

    #[test]
    fn the_chunk_follows_the_server_limit_up_to_the_ceiling() {
        assert_eq!(chunk_size(MAX_CHUNK + REQUEST_OVERHEAD), MAX_CHUNK);
        assert_eq!(chunk_size(MAX_CHUNK + REQUEST_OVERHEAD - 1), MAX_CHUNK - 1);
        assert_eq!(chunk_size(usize::MAX), MAX_CHUNK);
        assert_eq!(chunk_size(4_000), 4_000 - REQUEST_OVERHEAD);
    }

    #[test]
    fn the_chunk_has_a_floor() {
        assert_eq!(chunk_size(0), MIN_CHUNK);
        assert_eq!(chunk_size(REQUEST_OVERHEAD), MIN_CHUNK);
    }

    #[test]
    fn a_selection_is_incr_only_past_one_chunk() {
        let chunk = 1_000;
        assert!(!needs_incr(0, chunk));
        assert!(!needs_incr(chunk - 1, chunk));
        assert!(!needs_incr(chunk, chunk), "exactly one chunk fits");
        assert!(needs_incr(chunk + 1, chunk), "one past needs a series");
    }

    #[test]
    fn the_size_hint_saturates() {
        assert_eq!(size_hint(5), 5);
        assert_eq!(size_hint(usize::MAX), u32::MAX);
    }

    #[test]
    fn pieces_cover_the_data_and_end_with_an_empty_one() {
        assert_eq!(lengths(transfer(10, 4)), [4, 4, 2, 0]);
    }

    #[test]
    fn an_exact_multiple_still_ends_with_an_empty_piece() {
        assert_eq!(lengths(transfer(8, 4)), [4, 4, 0]);
    }

    #[test]
    fn one_past_the_chunk_is_two_pieces_and_the_end() {
        assert_eq!(lengths(transfer(5, 4)), [4, 1, 0]);
    }

    #[test]
    fn an_empty_transfer_is_only_the_end() {
        assert_eq!(lengths(transfer(0, 4)), [0]);
    }

    #[test]
    fn the_end_is_stable_when_asked_again() {
        let mut send = transfer(3, 4);
        let now = Instant::now();
        assert_eq!(send.next_range(now), 0..3);
        assert!(send.next_range(now).is_empty());
        assert!(send.next_range(now).is_empty());
    }

    #[test]
    fn a_zero_chunk_is_made_one_so_the_transfer_ends() {
        assert_eq!(lengths(transfer(2, 0)), [1, 1, 0]);
    }

    #[test]
    fn a_transfer_stalls_after_the_timeout_and_progress_resets_it() {
        let start = Instant::now();
        let mut send = IncrSend::new(1, 2, 3, Arc::from(vec![0_u8; 10]), 4, start);
        assert!(!send.is_stalled(start));
        assert!(
            !send.is_stalled(start + SEND_STALL_TIMEOUT.saturating_sub(Duration::from_millis(1)))
        );
        assert!(send.is_stalled(start + SEND_STALL_TIMEOUT));
        let later = start + SEND_STALL_TIMEOUT;
        send.next_range(later);
        assert!(!send.is_stalled(later));
        assert_eq!(send.stall_deadline(), later + SEND_STALL_TIMEOUT);
    }

    #[test]
    fn a_transfer_is_identified_by_requestor_and_property() {
        let send = transfer(1, 1);
        assert!(send.is_for(1, 2));
        assert!(!send.is_for(1, 9));
        assert!(!send.is_for(9, 2));
        assert_eq!(send.type_(), 3);
        assert_eq!(send.requestor(), 1);
    }
}
