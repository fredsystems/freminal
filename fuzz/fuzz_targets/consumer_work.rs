//! The consumers of terminal state, called directly over content whose size one
//! mutation doubles.
//!
//! An input is decoded by `freminal_fuzz::consumer_work::input`: a grid size,
//! then operations that write text, links and control sequences into a
//! headless emulator, scroll it, resize it, or let it idle. After every step
//! the visible lines are shaped as the GUI shapes them and the buffer is
//! searched, over the bundled fonts only.
//!
//! Asserted after every step:
//!
//! - the lines from the shaping cache kept across steps, keyed by row and
//!   content epoch, equal those from a new cache with no keys;
//! - the search engine's matches equal those of a simple search over the same
//!   cells;
//! - the counted work of each is at most a fixed amount plus a multiple of
//!   what it reads;
//! - compressed scrollback blocks, and the hyperlink text held outside them,
//!   are each at most a fixed amount plus a multiple of the bytes that built
//!   them.
//!
//! Asserted once, after the last step, as it changes the state: the counted
//! work of a batch of line feeds at the bottom margin is at most a fixed
//! amount plus a multiple of the grid's cells for each, with a higher bound
//! for an input that sent sized text.
//!
//! Not seen by the work counter: bulk byte operations such as the `memcmp`
//! that compares two links. The work of building a snapshot is not counted
//! here; `terminal_state` counts it.
//!
//! Hermetic: no files are read or written beyond the work counter's own and the
//! system font scan the font manager makes when it is built.

#![no_main]

use std::cell::RefCell;

use freminal_fuzz::consumer_work::session::Session;
use freminal_fuzz::work::Counting;
use libfuzzer_sys::fuzz_target;

thread_local! {
    /// The fonts and the work counter, set up by the first input.
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

fuzz_target!(|data: &[u8]| {
    SESSION.with_borrow_mut(|session| {
        let session = session.get_or_insert_with(|| {
            Session::new(Counting::start()).unwrap_or_else(|error| panic!("{error}"))
        });
        let result = session.run(data);
        assert!(
            result.is_ok(),
            "{}",
            result.map_or_else(|failure| failure.to_string(), |()| String::new())
        );
    });
});
