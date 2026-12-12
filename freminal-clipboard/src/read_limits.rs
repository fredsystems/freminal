//! The bounds every clipboard read on Linux is held to, whichever backend
//! performs it, so a selection owner cannot make the application allocate
//! without bound or wait on it for ever.

use std::time::Duration;

/// The most bytes a paste reads. Anything past this is dropped and the prefix
/// is delivered, so a selection owner cannot make the application allocate
/// without bound.
pub const READ_CAP: usize = 64 * 1024 * 1024;

/// How long a read may go without receiving a byte before it is abandoned.
/// For a read that arrives in pieces the clock restarts after every chunk, so
/// a slow but live owner is never cut off; a read that returns in one piece
/// (arboard's) has this long to return at all.
pub const READ_STALL_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a read may take in all, however steadily bytes keep arriving. The
/// stall clock alone lets an owner that trickles one byte just inside it hold
/// a read thread, and the paste slot it occupies, indefinitely.
pub const READ_TOTAL_TIMEOUT: Duration = Duration::from_secs(60);
