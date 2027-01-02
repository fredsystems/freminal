//! The model behind the `kitty_clipboard_session` fuzz target.
//!
//! It holds a structured operation language, the `OSC 5522` packet builders,
//! a fake GUI that drives a headless emulator, the ledger of what was asked
//! and what was written back, and the oracles that judge the two.
//!
//! # Why the input is structured
//!
//! A byte stream would rarely produce a well-formed write followed by the
//! right consent answer, and the oracle could never know which request a
//! status answers. So the fuzz input is decoded into [`Op`]s ([`decode_ops`]);
//! the harness builds every escape sequence itself and keeps a `Ledger` of
//! every request. [`Op::Raw`] feeds fuzzer bytes as they are, so the parser's
//! error paths interleave with the structured ones.
//!
//! # What the oracles hold the emulator to
//!
//! Specification: <https://sw.kovidgoyal.net/kitty/clipboard/>.
//!
//! - **One terminal status per request** (`check_terminal_statuses`): after
//!   quiescence a request has exactly one `DONE` or error status, never two,
//!   except where the protocol says otherwise (`Exemption`):
//!   - a read that is invalid (nothing decodable in its payload) is ignored;
//!   - a write the harness never ended, one replaced by a new `type=write`
//!     (the old one is not answered), and one dropped by RIS get no reply;
//!   - after an error, write packets are ignored until the next `type=write`,
//!     so a write that failed still gets exactly one status, however many
//!     packets follow;
//!   - a GUI answer for a read nobody is waiting for must be ignored;
//!   - the reply queue drops a status only when it is full, and counts each
//!     drop (`dropped_replies`); no more statuses may be missing than were
//!     counted.
//! - **Framing and layout** (`check_framing`): every written packet is one
//!   well-framed reply; an `OSC 5522` packet has the documented key order, its
//!   `DATA` chunks carry at most 4096 raw bytes, padded, and a tagged read
//!   reply is `OK`, `DATA`*, `DONE` or one error status.
//! - **Caps** (`check_caps`), **payload-free logs** (`check_no_payload`)
//!   and **bounded work** (`check_bounded`).
//!
//! # Requests without an `id`
//!
//! Replies to a request whose `id` sanitises to nothing carry no `id`, so they
//! cannot be matched one to one. They are checked by count, not by order:
//! reads are not answered in request order (a second read gets `EBUSY` while
//! the first waits for its prompt), and writes are answered when the fake GUI
//! chooses to.
//!
//! # Raw bytes cannot disturb the accounting
//!
//! Every `id=` key is broken in [`Op::Raw`] bytes, so a packet the raw bytes
//! provoke never echoes a harness `id`. Each raw feed ends with CAN (which
//! aborts a half-fed string) and `ESC <` twice (which leaves VT52 mode even
//! when the raw bytes end inside a cursor address), so the parser is back in
//! ANSI ground state for the next structured operation. A marker is then
//! printed as ordinary text, which no log may hold either.
//! Every spelling of a marker is broken in the raw bytes too, in every shape
//! the terminal shows them in: the log trace's rendering (a control byte's hex
//! digits count), the bytes with controls removed (a string body drops them),
//! and hex-decoded names. The terminal logs and carries bytes it could not
//! parse, and a line or command echoing what the fuzzer typed holds no payload
//! even when it happens to spell a marker.
//! A raw feed can still end, replace or abort a write the harness left open,
//! so those writes are exempt (`Exemption::RawInput`), and untagged replies
//! are then only bounded from below.

mod ledger;
mod ops;
mod oracles;
mod packets;
mod session;
#[cfg(test)]
mod test_support;

pub use ops::{LogCapture, Op, decode_input, decode_ops, paste_seed};
pub use oracles::OracleFailure;
pub use session::Session;
