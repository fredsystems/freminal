//! The model behind the `file_transfer_session` fuzz target.
//!
//! It drives whole kitty file-transfer (OSC 5113) sessions against the real
//! handler, a fake GUI and a private filesystem fixture, and judges what
//! happened with oracles. `file_transfer_wire` fuzzes the wire types alone;
//! this target is the stateful one: consent, the session lifecycle, the
//! filesystem effects, the paced replies and the work the jobs do.
//!
//! Specification: <https://sw.kovidgoyal.net/kitty/file-transfer-protocol/>.
//!
//! # Why the input is structured
//!
//! A byte stream would rarely produce a well-formed session followed by the
//! right consent answer, and a path it chose could name any file on the host.
//! So the fuzz input is decoded into [`Op`]s ([`decode_input`]); the harness
//! builds every escape sequence itself, from small indices into fixed
//! vocabularies ([`ops::send_name`], [`ops::receive_name`]). [`Op::Raw`] feeds
//! fuzzer bytes as they are, with every `5113` broken, so a raw byte can never
//! start a session whose paths the harness did not choose.
//!
//! # Hermetic by construction
//!
//! Everything lives in one fresh directory (`fixture`): `root/` is the
//! file-transfer home, `outside/` holds what nothing may change, and every
//! symbolic link in it points inside the fixture. Three rules keep any read
//! or write inside it, with or without the sandbox:
//!
//! - **The home is checked, never assumed.** `set_file_transfer_home` falls
//!   back to the real home for a path it cannot use, so [`Session::new`] asks
//!   the handler where `~` is before running anything, and skips the input if
//!   it is not the fixture's `root/`.
//! - **A receive is only approved inside the fixture.** The fake GUI denies a
//!   receive consent unless every path it carries is inside the fixture, there
//!   is no overflow and no path is reached through a link. Receive names come
//!   from a vocabulary of fixture paths and a few `/nonexistent-freminal-fuzz`
//!   names, so even a read the user never approved (a bypass password) can
//!   only stat paths that are the fixture's or that do not exist: no
//!   resolution touches a real host path that matters.
//! - **Absolute paths outside the fixture are for sends only**, where the
//!   handler refuses them for writes. This is the one place a confinement bug
//!   would write outside the fixture, which is why the target should run under
//!   the default sandbox: defence in depth against exactly that bug.
//!
//! # What the oracles hold the handler to
//!
//! - `outside/` and the fixture's top level are unchanged: names, types,
//!   sizes, modes, contents and link targets.
//! - No entry in `root/` has a setuid or setgid bit: the terminal never sets
//!   them, whatever `prm` asks for.
//! - After the program ends (`finish_deferred_output`) no staged file is left
//!   and no session is live: ending file transfer deletes what it staged.
//! - At most one terminal status per session and file, and the statuses a
//!   quiet-0 session is certainly owed: `CANCELED` for a cancel that ended it,
//!   the refusal for a send the user refused. Terminal for a session is
//!   `CANCELED`, a refusal or `EBUSY`; a receive listing that closes with
//!   `EINVAL:Too many files` (its entry cap) leaves the session live to serve
//!   its data requests. A duplicate session or file id is exempt, since its
//!   statuses cannot be attributed. Silent outcomes owe nothing: a quiet level,
//!   a session past the per-direction cap or idle past the ten-minute expiry,
//!   and RIS, DECSTR and the program ending, none of which reply.
//! - At most `MAX_FT_SESSIONS_PER_DIRECTION` sessions per direction, each direction
//!   checked on its own.
//! - Every written packet that holds `5113` is well framed: printable ASCII,
//!   only keys the kitten knows (it aborts on any other), no padding, an `id`
//!   the harness started, a status with no path in its text (error texts are
//!   fixed), data within one packet.
//! - No log line or window command's `Debug` output holds file data, a name,
//!   a link target, a password, a session id or the fixture's path.
//! - A pump writes at most `MAX_PACED_BYTES_PER_PUMP` plus one packet.
//! - The work a pump or a command does is within the handler's documented
//!   bound for the live sessions (`oracles::WORK_PER_PUMP` and
//!   `WORK_PER_COMMAND`): measured
//!   around every feed as well as every pump, since a command that carries a
//!   packet also runs the entry pump.
//!
//! The target touches no file outside its fixture and removes the fixture at
//! the end of every execution.

mod fixture;
mod ops;
mod oracles;
mod session;

pub use fixture::{Fixture, FixtureScale};
pub use ops::{HostPassword, LogCapture, Op, decode_input};
pub use oracles::OracleFailure;
pub use session::Session;
