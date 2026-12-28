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
//!
//! # What a pane that is not drawn can hold
//!
//! A pane asks for a corpus only while it is drawn, so hiding it adds nothing
//! to what was already on its way. Figures are for rows of 124 columns, at
//! 10,000 rows and ten times that at 100,000.
//!
//! **Corpora**, each a copy of the whole buffer at 17 bytes a cell and a row
//! separator, about 21 MB and 211 MB:
//!
//! - the unread reply here, for a request in flight when the pane was hidden,
//!   until it is shown again;
//! - the corpus its search thread is extracting;
//! - a corpus handed to that thread and not yet taken.
//!
//! The thread finishes without the pane being drawn, and then holds no corpus,
//! so what stays is the reply alone. Until then there are at most two at once:
//! no corpus is asked for while one waits. A renumbering of the rows lifts that
//! rule, since the waiting one is to be thrown away, and then there can be all
//! three.
//!
//! **Extracted text**, one, kept by the thread while search stays open, built
//! from a corpus after the text before it is dropped. It is a byte of text a
//! cell and 16 bytes a row, about 1.4 MB, for plain ASCII. A row with any other
//! cell also takes 16 bytes a cell, so a buffer of such rows comes to about
//! 25 MB, more where cells hold long clusters.
//!
//! **Matches**, 24 bytes each and at most `MATCH_CAP` of them: 2.4 MB, and as
//! much again for an answer not yet taken up.
//!
//! So 21 MB and 211 MB are the reply's part of the total, not the whole of it.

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
    /// How many replies were sent, and how many of those were replaced unread.
    #[cfg(test)]
    counts: std::cell::Cell<(usize, usize)>,
}

/// The two ends of the hand-off for one pane.
#[must_use]
pub fn search_reply_channel() -> (SearchReplySender, Receiver<SearchCorpus>) {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let unread = rx.clone();
    let sender = SearchReplySender {
        tx,
        unread,
        #[cfg(test)]
        counts: std::cell::Cell::default(),
    };
    (sender, rx)
}

impl SearchReplySender {
    /// Leave `corpus` for the GUI, replacing a reply it has not read yet.
    pub fn send(&self, corpus: SearchCorpus) {
        let mut corpus = corpus;
        // This is the only sender, so once the slot has been emptied (here or
        // by the GUI) the next attempt succeeds: the loop runs at most twice.
        while let Err(TrySendError::Full(rejected)) = self.tx.try_send(corpus) {
            let replaced = self.unread.try_recv();
            #[cfg(test)]
            if replaced.is_ok() {
                let (sent, dropped) = self.counts.get();
                self.counts.set((sent, dropped + 1));
            }
            drop(replaced);
            corpus = rejected;
        }
        #[cfg(test)]
        {
            let (sent, dropped) = self.counts.get();
            self.counts.set((sent + 1, dropped));
        }
    }
}

/// Take the newest reply for `search`, on a frame that draws its pane.
///
/// A reply that arrives after search closed answers nothing. Its cost is noted
/// and it is thrown away rather than left in the channel, where it would keep a
/// copy of the whole scrollback alive until search was next opened.
#[must_use]
pub fn take_reply(rx: &Receiver<SearchCorpus>, search: &mut SearchState) -> Option<SearchCorpus> {
    let reply = rx.try_iter().last()?;
    if search.is_open {
        return Some(reply);
    }
    search.note_reply_after_close(&reply);
    None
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
        let taken = take_reply(&rx, &mut open_search()).expect("a reply is waiting");
        assert_eq!(taken.chars, newer.chars);
    }

    #[test]
    fn a_reply_is_taken_once() {
        let (tx, rx) = search_reply_channel();
        tx.send(corpus("text"));

        assert!(take_reply(&rx, &mut open_search()).is_some());
        assert!(take_reply(&rx, &mut open_search()).is_none());
    }

    #[test]
    fn a_reply_after_search_closed_is_thrown_away() {
        let (tx, rx) = search_reply_channel();
        tx.send(corpus("text"));

        assert!(take_reply(&rx, &mut SearchState::default()).is_none());
        assert_eq!(rx.len(), 0, "the channel must not keep the corpus");
    }

    #[test]
    fn sending_after_the_gui_end_is_gone_returns() {
        let (tx, rx) = search_reply_channel();
        drop(rx);
        tx.send(corpus("older"));
        tx.send(corpus("newer"));
    }

    /// A pane that is never drawn reads nothing. However many replies are
    /// sent, all but the newest are dropped as they are replaced.
    #[test]
    fn replies_to_a_pane_that_never_draws_keep_one_corpus_alive() {
        let (tx, rx) = search_reply_channel();
        let newest = corpus("newest");
        for _ in 0..50 {
            tx.send(corpus("older"));
        }
        tx.send(newest.clone());

        let (sent, dropped) = tx.counts.get();
        assert_eq!((sent, dropped), (51, 50));
        assert_eq!(rx.len(), sent - dropped);
        assert_eq!(rx.try_recv().expect("a reply").chars, newest.chars);
    }

    /// The figure the module documentation gives for what a reply holds.
    #[test]
    fn a_corpus_takes_17_bytes_an_entry() {
        let corpus = corpus("text");
        assert_eq!(corpus.chars.len(), corpus.widths.len());
        assert_eq!(
            std::mem::size_of_val(&corpus.chars[0]) + std::mem::size_of_val(&corpus.widths[0]),
            17
        );
    }
}
