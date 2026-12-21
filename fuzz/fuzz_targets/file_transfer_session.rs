//! Fuzz whole kitty file-transfer (OSC 5113) sessions against a fake GUI and a
//! private filesystem fixture.
//!
//! Byte 0 chooses whether the execution captures every log line (bit 0) and
//! whether the host has a bypass password configured (bit 1); the rest is
//! decoded into operations (`freminal_fuzz::file_transfer_session::decode_input`):
//! send and receive sessions at every quiet level, with the right, a wrong and
//! a malformed bypass password; `file` commands (every file type, `rsync`,
//! `zlib`, `prm` with setuid, setgid and sticky bits, `mod`, names from a fixed
//! vocabulary including `..`, `~`, absolute and symlinked paths); data in every
//! chunking and compression (text, link targets, real rsync deltas and
//! signatures against a 70 KB file, garbage); `finish` and `cancel`; consent
//! answers in fuzzer order (allow, allow for the session, deny, nobody asked,
//! stale); pumps with an injected clock (including idle expiry); RIS and
//! DECSTR mid-session; a stalled writer; the program ending
//! (`finish_deferred_output`); small listing and signature limits; and raw
//! bytes with every `5113` broken. A headless emulator with
//! `FileTransferPolicy::Ask` runs each operation, the window commands it
//! caused go to a fake GUI, the replies are read, and the paced replies are
//! pumped.
//!
//! The target is hermetic: every path lives in a per-execution directory under
//! the process temp dir, the handler's home is that directory's `root/` and
//! is checked to be so before anything runs, every symbolic link points inside
//! it, a receive consent is denied unless every path it carries is inside it,
//! and the directory is removed at the end. It still writes files, so run it
//! under the default sandbox (do not pass `--sandbox none`): a confinement bug
//! is exactly the bug that would write to the host, and the sandbox is the
//! second line against it.
//!
//! Invariants asserted (`Session::verify`): `outside/` and the fixture's top
//! level are unchanged; no setuid or setgid entry; no staged file and no
//! session once the program has ended; at most one terminal status per
//! session and file, and the statuses a quiet-0 session is owed; at most the
//! per-direction session cap; every packet well framed; no data, name, link
//! target, password, session id or local path in any log line or window
//! command; bytes per pump and work per pump within the documented bounds. A
//! failure prints the kind of oracle failure and an operation index, never a
//! payload. The target does not panic, hang or run out of memory.

#![no_main]

use freminal_fuzz::file_transfer_session::{Session, decode_input};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let (logs, password, scale, ops) = decode_input(data);
    let Some(mut session) = Session::new(password, scale) else {
        return;
    };
    session.run(&ops, logs);
    assert_eq!(session.verify(), Ok(()));
});
