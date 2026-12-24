//! Fuzz whole kitty clipboard (OSC 5522) sessions against a fake GUI.
//!
//! The first input byte's low bit chooses whether the execution captures every
//! log line (trace level formats every emulator event, which about doubles the
//! cost), so half the executions check the logs and half run at full speed.
//! The rest is decoded into operations (`freminal_fuzz::kitty_clipboard_session::decode_input`):
//! whole writes (every chunking, `walias`, `id` shape, abort and bad-base64
//! variant), reads and listings, consent answers (allow, allow for the
//! session, deny, nobody asked, a stale id), the GUI's answers to reads and
//! writes, a paste event followed by a read with its password, `?5522`
//! set, reset and query, RIS and DECSTR, a changed read policy, a writer that
//! stops draining and resumes, the paced-reply retry timer, and raw bytes fed
//! as they are. A headless emulator (`KittyClipboardSupport { read_policy:
//! Ask, primary: Available, mime: AnyMime }`) runs each operation, the window
//! commands it caused are taken into the fake GUI's pending lists, the write
//! channel is drained unless the writer is stalled, and the paced replies are
//! pumped. At the end the writer resumes and everything still pending is
//! answered in the order it was asked, until the pump is idle. Data is mostly
//! small, sometimes tens of kilobytes and rarely multi-megabyte, which keeps an
//! execution cheap yet still reaches the chunk and paced-stream limits.
//!
//! The paste passwords the emulator issues come from a seed derived from the
//! whole input (`paste_seed`), not from the operating system, so an input
//! replays byte for byte, paste events included.
//!
//! The target deliberately does not call the OSC 5522 parser or the writers on
//! their own (`kitty_clipboard_parse` and `gui_reply` do), and it never
//! touches the real clipboard: the GUI is a list of pending requests.
//!
//! Invariants asserted (`Session::verify`): one terminal status (`DONE` or an
//! error code) per request, never two, except where the protocol says a
//! request gets none (an invalid read, a write replaced or dropped by RIS, a
//! write the program never ended, a stale GUI answer) and bounded by the
//! replies the queue counts as dropped; every written packet is one
//! well-framed `OSC 5522` reply with the documented key order and chunks of at
//! most 4096 bytes, and a tagged read is `OK`, `DATA`*, `DONE` or one error;
//! the consent, read-type, write-size and write-type caps hold; no log line
//! and no window command's `Debug` output holds a payload, a MIME name, a
//! `name`, a `pw` or an issued paste password, in any spelling; and the bytes
//! written and the window commands per operation are linear in what was fed.
//! A failure prints the kind of oracle failure and the operation index, never
//! payload. The target does not panic, hang or run out of memory, and touches
//! no files, so it is safe under `--sandbox none`.

#![no_main]

use freminal_fuzz::kitty_clipboard_session::Session;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let session = Session::run_input(data);
    assert_eq!(session.verify(), Ok(()));
});
