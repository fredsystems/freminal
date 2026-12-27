// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The hand-off of a search corpus from a pane's PTY thread to the GUI.
//!
//! The GUI asks for a corpus with `InputEvent::RequestSearchBuffer` and picks
//! the reply up on a later frame. It may never do so: search can close first,
//! and a pane that is not shown is not drawn. More than one request can also
//! be outstanding, because closing search forgets the request in flight. So
//! the PTY thread must never wait for the GUI here. Only the newest corpus is
//! of any use, which is what makes that possible: an unread reply is replaced.

use crossbeam_channel::{Receiver, Sender, TrySendError};
use freminal_terminal_emulator::io::SearchCorpus;

use super::view_state::SearchState;

/// The PTY thread's end of the hand-off. Sending never blocks.
#[derive(Debug)]
pub struct SearchReplySender {
    tx: Sender<SearchCorpus>,
    /// The same one-slot channel the GUI reads, held to empty the slot when
    /// the previous reply is still in it.
    unread: Receiver<SearchCorpus>,
}

/// The two ends of the hand-off for one pane.
#[must_use]
pub fn search_reply_channel() -> (SearchReplySender, Receiver<SearchCorpus>) {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let unread = rx.clone();
    (SearchReplySender { tx, unread }, rx)
}

impl SearchReplySender {
    /// Leave `corpus` for the GUI, replacing a reply it has not read yet.
    pub fn send(&self, corpus: SearchCorpus) {
        let mut corpus = corpus;
        // This is the only sender, so once the slot has been emptied (here or
        // by the GUI) the next attempt succeeds: the loop runs at most twice.
        while let Err(TrySendError::Full(rejected)) = self.tx.try_send(corpus) {
            drop(self.unread.try_recv());
            corpus = rejected;
        }
    }
}

/// Take the newest reply for `search`, on a frame that draws its pane.
///
/// A reply that arrives after search closed answers nothing. It is thrown away
/// rather than left in the channel, where it would keep a copy of the whole
/// scrollback alive until search was next opened.
#[must_use]
pub fn take_reply(rx: &Receiver<SearchCorpus>, search: &SearchState) -> Option<SearchCorpus> {
    rx.try_iter().last().filter(|_| search.is_open)
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_terminal_emulator::interface::TerminalEmulator;

    /// A corpus of an 80x24 terminal that has printed `text`.
    fn corpus(text: &str) -> SearchCorpus {
        let (mut emulator, _write_rx) = TerminalEmulator::new_headless(None);
        emulator.handle_incoming_data(text.as_bytes());
        emulator.internal.handler.search_corpus(0)
    }

    fn open_search() -> SearchState {
        SearchState {
            is_open: true,
            ..SearchState::default()
        }
    }

    #[test]
    fn a_second_reply_replaces_an_unread_first() {
        let (tx, rx) = search_reply_channel();
        let newer = corpus("newer");
        tx.send(corpus("older"));
        tx.send(newer.clone());

        assert_eq!(rx.len(), 1);
        let taken = take_reply(&rx, &open_search()).expect("a reply is waiting");
        assert_eq!(taken.chars, newer.chars);
    }

    #[test]
    fn a_reply_is_taken_once() {
        let (tx, rx) = search_reply_channel();
        tx.send(corpus("text"));

        assert!(take_reply(&rx, &open_search()).is_some());
        assert!(take_reply(&rx, &open_search()).is_none());
    }

    #[test]
    fn a_reply_after_search_closed_is_thrown_away() {
        let (tx, rx) = search_reply_channel();
        tx.send(corpus("text"));

        assert!(take_reply(&rx, &SearchState::default()).is_none());
        assert_eq!(rx.len(), 0, "the channel must not keep the corpus");
    }

    #[test]
    fn sending_after_the_gui_end_is_gone_returns() {
        let (tx, rx) = search_reply_channel();
        drop(rx);
        tx.send(corpus("older"));
        tx.send(corpus("newer"));
    }
}
