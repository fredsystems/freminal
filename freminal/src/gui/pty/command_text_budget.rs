// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The bound on the command text waiting for the GUI.
//!
//! A finished command's text goes to the GUI with its event, and the GUI takes
//! events only when a window draws a frame, which a hidden or minimised window
//! does not. A program can end commands for as long as it likes meanwhile, so
//! the texts in flight from a pane are bounded, in bytes and in number, not
//! just the text of one batch.
//!
//! The newest text is the one worth having, since the GUI keeps the newest
//! commands, so a text that does not fit takes the place of the oldest waiting.
//! Each waits in a slot that either side empties with one atomic swap, so the
//! GUI never waits for the PTY thread.

use std::collections::VecDeque;
use std::sync::Arc;

use arc_swap::ArcSwapOption;

use crate::gui::panes::RECENT_COMMANDS_CAP;

/// The most command text in flight from one pane.
pub const MAX_COMMAND_TEXT_BYTES_IN_FLIGHT: usize = 256 * 1024;

/// Where one text waits until either side empties it.
type Slot = ArcSwapOption<String>;

/// A slot handed to the GUI, and the length of the text put in it.
#[derive(Debug)]
struct Waiting {
    slot: Arc<Slot>,
    bytes: usize,
}

/// One pane's command text in flight, owned by its PTY thread.
#[derive(Debug, Default)]
pub struct CommandTextBudget {
    /// The slots not yet seen to be empty, oldest first.
    waiting: VecDeque<Waiting>,
}

impl CommandTextBudget {
    /// The bytes waiting.
    #[cfg(test)]
    pub(super) fn held(&self) -> usize {
        self.waiting
            .iter()
            .filter(|waiting| waiting.slot.load().is_some())
            .map(|waiting| waiting.bytes)
            .sum()
    }

    /// `text`, waiting, with as many of the oldest texts withdrawn as it needs
    /// room for. `None` if it is longer than the whole budget.
    pub(super) fn take(&mut self, text: String) -> Option<CommandText> {
        let room = MAX_COMMAND_TEXT_BYTES_IN_FLIGHT.checked_sub(text.len())?;
        self.waiting.retain(|waiting| waiting.slot.load().is_some());
        let mut held: usize = self.waiting.iter().map(|waiting| waiting.bytes).sum();
        // The GUI takes the oldest first, so one it takes meanwhile is one
        // withdrawn here, and its bytes are counted off either way.
        while held > room || self.waiting.len() >= RECENT_COMMANDS_CAP {
            let Some(oldest) = self.waiting.pop_front() else {
                break;
            };
            held -= oldest.bytes;
            oldest.slot.store(None);
        }
        let bytes = text.len();
        let slot = Arc::new(Slot::from_pointee(text));
        self.waiting.push_back(Waiting {
            slot: Arc::clone(&slot),
            bytes,
        });
        Some(CommandText { slot })
    }
}

/// A command's text on its way to the GUI, counted against its pane's
/// `CommandTextBudget` for as long as it waits. A newer command's text can
/// take its place before it is taken.
#[derive(Debug)]
pub struct CommandText {
    slot: Arc<Slot>,
}

impl CommandText {
    /// The text, no longer waiting, or `None` if newer text has taken its
    /// place.
    #[must_use]
    pub fn into_string(self) -> Option<String> {
        self.slot.swap(None).map(Arc::unwrap_or_clone)
    }

    /// The text, if it is still waiting.
    #[cfg(test)]
    pub(super) fn waiting_text(&self) -> Option<Arc<String>> {
        self.slot.load_full()
    }
}

impl Drop for CommandText {
    fn drop(&mut self) {
        self.slot.store(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::panes::RECENT_COMMANDS_CAP;

    /// The bytes allow far more one-byte texts than the GUI keeps commands.
    #[test]
    fn no_more_texts_wait_than_the_gui_keeps_commands() {
        let mut budget = CommandTextBudget::default();
        let texts: Vec<_> = (0..=RECENT_COMMANDS_CAP)
            .filter_map(|_| budget.take("x".to_owned()))
            .collect();
        assert_eq!(budget.held(), RECENT_COMMANDS_CAP);

        let mut texts = texts.into_iter().map(CommandText::into_string);
        assert_eq!(texts.next(), Some(None), "the oldest was withdrawn");
        assert!(texts.all(|text| text.as_deref() == Some("x")));
    }
}
