//! Fuzz the kitty graphics host media (`t=f`, `t=t`, `t=s`) end to end, with
//! host-media transmission allowed, against a private fixture.
//!
//! `terminal_state` runs with the default capabilities, which refuse these
//! media, so it only ever reaches the refusal path. This target allows them
//! (`KittyFileTransmission::Allowed`) so the file-window and shared-memory
//! limits are reached: the whole emulator runs, including `a=T` placement of
//! whatever image the read yields.
//!
//! The input is not a byte stream. It is decoded into a handful of
//! transmission commands (medium, which fixture entry, the `S`, `O`, `s` and
//! `v` keys at full width) and the harness builds each escape sequence itself;
//! see `freminal_fuzz::host_media` for the layout. That is what makes the
//! target safe to run outside a sandbox: every path and shared-memory name is
//! inside a per-iteration private directory and name prefix, so a `t=t`
//! deletion or a `t=s` unlink can only ever remove fixture entries, and the
//! fixture is removed when the iteration ends. Nothing here depends on
//! `--sandbox bwrap`, which the required CI replay does not use.
//!
//! It deliberately does **not** forward arbitrary bytes, so path traversal,
//! symlink and interior-`..` name handling are not fuzzed here; those are
//! covered by unit tests, and by `terminal_state` for the refusal path.
//!
//! An input whose first byte has its top bit set is a session instead: it picks
//! the policy (`ask` for half the values, `deny` and `allow` for the rest) and
//! runs operations against a fake GUI that answers each consent request in the
//! order the input chooses: allow once, allow for the pane, deny, "not asked",
//! late, for a request that is not waiting, never (it lapses), by a policy
//! change, a reset or the program ending. See `freminal_fuzz::host_media`.
//!
//! Invariants asserted after every operation of a session: nothing is read or
//! stored before an allow; at most one request waits and the output is held
//! exactly while it does; every request is settled once and only a waiting one
//! is withdrawn; every refusal is the failed-open reply byte for byte, never
//! `EBUSY`, and `q=` silences it; one refusal notice per pane and none for a
//! query; no path in any window command's `Debug`; the program ending leaves no
//! held output. A legacy input asserts only "does not panic, hang or run out of
//! memory".

#![no_main]

use freminal_fuzz::host_media::run_input;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    run_input(data);
});
