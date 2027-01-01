//! What hints mode finds on a screen, and whether it is still there later.
//!
//! An input is decoded by `freminal_fuzz::hint_targets::input`: a grid, then
//! operations that write text, targets, links and control sequences into a
//! headless emulator, scroll its view or resize it. After every step
//! `find_hints` runs on the snapshot, and `presences` of the targets found
//! first runs on every later one. No GUI crate is linked.
//!
//! Asserted after every step, against a plain second reading of the snapshot:
//!
//! - targets come from the top down, lie in the window, share no cell, and are
//!   at most `MAX_HINT_TARGETS`;
//! - the text of a target is that of its cells; a detected target is what its
//!   kind says and no cell of it has a link; each cell of a link has the link
//!   whose address picking it gives, and no link begins or ends with a blank;
//! - a detected target, and a link whose text is its address, is parted by a
//!   blank from each edge of the window that its line goes on past. A link with
//!   other text is kept although cut off, so nothing is asked of it;
//! - every target is `Shown` on the snapshot it came from. Later, `Shown` is
//!   never said of other text or another link, and `Gone` is never said of a
//!   target that is still there, unless the separate copies of its address
//!   under its cells can pass the limit on address bytes;
//! - on the lines within the limits on a row, a line and the window, each run
//!   of linked text has a target, and so has each number of 4 to 64 digits and
//!   each dotted quad that stands between blanks on cells without a link. Not
//!   asked for: a link over its own address or a word that may be cut off by
//!   the window, and a word that has other text before it in its first cell,
//!   as in a text sizing block;
//! - `Complete` is not said when a line was over a limit, or when one of those
//!   links and words was left out;
//! - the counted work of each call is at most a fixed amount plus a multiple of
//!   what it reads.
//!
//! **Not covered.**
//!
//! - Whether anything else is found: hashes, IPv6 addresses, detected URLs,
//!   and numbers or dotted quads that touch other text.
//! - A link over its own address, or a number or dotted quad, that may be cut
//!   off by the window, and a number or dotted quad after other text in one
//!   cell.
//! - That `presences` reads nothing of a cell past the length the target's
//!   cells had: the work counter does not see the copy. Tested by
//!   `a_target_whose_cells_grew_is_not_read_to_the_end` in
//!   `freminal-terminal-emulator/src/hints/tests.rs`.
//! - `Incomplete` said with no reason for it.
//! - Anything missing on a screen whose copies of one address can pass the
//!   limit on address bytes.
//! - The cost of comparing long link addresses held as separate copies. The
//!   work counter does not see inside the precompiled standard library. That
//!   cost is held by the limit on address bytes, tested in
//!   `freminal-terminal-emulator/src/hints/tests.rs` by:
//!   - `equal_copies_of_an_address_are_read_up_to_the_limit`
//!   - `one_comparison_over_the_address_limit_ends_the_search`
//!   - `the_address_limit_covers_all_lines_of_a_call`
//!   - `a_target_is_shown_up_to_the_address_limit`
//!   - `the_targets_of_one_call_share_the_address_limit`
//!
//! Hermetic: no files are read or written beyond the work counter's own.

#![no_main]

use std::cell::RefCell;

use freminal_fuzz::hint_targets::session::Session;
use freminal_fuzz::work::Counting;
use libfuzzer_sys::fuzz_target;

thread_local! {
    /// The work counter, set up by the first input.
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

fuzz_target!(|data: &[u8]| {
    SESSION.with_borrow_mut(|session| {
        let session = session.get_or_insert_with(|| Session::new(Counting::start()));
        let result = session.run(data);
        assert!(
            result.is_ok(),
            "{}",
            result.map_or_else(|failure| failure.to_string(), |()| String::new())
        );
    });
});
