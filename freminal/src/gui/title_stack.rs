// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by a MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Window labels: the bounded title stack for `CSI 22 ; Ps t` /
//! `CSI 23 ; Ps t`, and the label a pane starts with.
//!
//! A terminal application may push the current labels any number of times,
//! and each label can be up to the OSC payload limit.  An unbounded stack is
//! therefore a memory-exhaustion vector, so the stack
//! has a fixed maximum depth and drops the **oldest** entry when full.
//!
//! The depth and overflow policy follow the reference implementations:
//!
//! - xterm: `ptyx.h` defines `MAX_SAVED_TITLES 10`, and `misc.c`
//!   `xtermPushTitle` stores titles in a ring buffer -- once 10 are stored,
//!   a push overwrites the oldest slot.
//! - kitty: `window.py` uses `self.title_stack = deque(maxlen=10)`, where
//!   `append` on a full deque drops the oldest entry.
//!
//! Each entry holds the icon name, the window title, or both, as the push's
//! `Ps` selected (xterm ctlseqs: 0 both, 1 icon name, 2 window title).  A pop
//! always removes the newest entry; a requested label the entry did not save
//! is taken from the nearest older entry that did, and is absent if none did
//! (xterm `misc.c` `xtermPopTitle`, its `TryHigher` fallback).

use std::collections::VecDeque;

use freminal_common::buffer_states::window_manipulation::TitleStackTarget;

/// Maximum number of entries retained on the stack (xterm `MAX_SAVED_TITLES`,
/// kitty `deque(maxlen=10)`).
pub const MAX_TITLE_STACK_DEPTH: usize = 10;

/// The label a window, and so each pane's icon name, starts with before an
/// application sets one.  xterm starts both from its program name; freminal's
/// window opens with this title.
pub const DEFAULT_WINDOW_LABEL: &str = "Freminal";

/// One title-stack entry: the labels one push saved.  A label the push's
/// `Ps` did not select is `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SavedLabels {
    icon_name: Option<String>,
    window_title: Option<String>,
}

/// The labels a pop restores.  A label is `None` when the pop's `Ps` did not
/// request it, or when no entry on the stack saved it; the caller leaves that
/// label unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoredLabels {
    /// The icon name to restore, if any.
    pub icon_name: Option<String>,
    /// The window title to restore, if any.
    pub window_title: Option<String>,
}

/// A LIFO stack of saved window labels, bounded to [`MAX_TITLE_STACK_DEPTH`]
/// entries.
///
/// Pushing onto a full stack discards the oldest entry, so the stack always
/// holds the most recent [`MAX_TITLE_STACK_DEPTH`] entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TitleStack {
    entries: VecDeque<SavedLabels>,
}

impl TitleStack {
    /// Create an empty stack.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: VecDeque::new(),
        }
    }

    /// Push the labels `target` selects, dropping the oldest entry if the
    /// stack is full.
    pub fn push(&mut self, target: TitleStackTarget, icon_name: &str, window_title: &str) {
        if self.entries.len() >= MAX_TITLE_STACK_DEPTH {
            self.entries.pop_front();
        }
        self.entries.push_back(SavedLabels {
            icon_name: target.includes_icon_name().then(|| icon_name.to_owned()),
            window_title: target
                .includes_window_title()
                .then(|| window_title.to_owned()),
        });
    }

    /// Pop the newest entry and return the labels `target` requests, or
    /// `None` if the stack is empty.
    ///
    /// A requested label the popped entry did not save comes from the nearest
    /// older entry that saved it, as xterm's `xtermPopTitle` does.
    pub fn pop(&mut self, target: TitleStackTarget) -> Option<RestoredLabels> {
        let entry = self.entries.pop_back()?;
        let icon_name = if target.includes_icon_name() {
            entry.icon_name.or_else(|| {
                self.entries
                    .iter()
                    .rev()
                    .find_map(|older| older.icon_name.clone())
            })
        } else {
            None
        };
        let window_title = if target.includes_window_title() {
            entry.window_title.or_else(|| {
                self.entries
                    .iter()
                    .rev()
                    .find_map(|older| older.window_title.clone())
            })
        } else {
            None
        };
        Some(RestoredLabels {
            icon_name,
            window_title,
        })
    }

    /// Number of entries currently stored (never exceeds
    /// [`MAX_TITLE_STACK_DEPTH`]).
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// `true` if no entries are stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(text: &str) -> RestoredLabels {
        RestoredLabels {
            icon_name: None,
            window_title: Some(text.to_owned()),
        }
    }

    #[test]
    fn new_stack_is_empty() {
        let mut stack = TitleStack::new();
        assert!(stack.is_empty());
        assert_eq!(stack.len(), 0);
        assert_eq!(stack.pop(TitleStackTarget::Both), None);
    }

    #[test]
    fn push_pop_is_lifo_below_the_limit() {
        let mut stack = TitleStack::default();
        stack.push(TitleStackTarget::WindowTitle, "", "a");
        stack.push(TitleStackTarget::WindowTitle, "", "b");
        assert_eq!(stack.len(), 2);
        assert!(!stack.is_empty());
        assert_eq!(stack.pop(TitleStackTarget::WindowTitle), Some(title("b")));
        assert_eq!(stack.pop(TitleStackTarget::WindowTitle), Some(title("a")));
        assert_eq!(stack.pop(TitleStackTarget::WindowTitle), None);
    }

    #[test]
    fn thousands_of_pushes_stay_at_the_depth_limit() {
        let mut stack = TitleStack::new();
        for i in 0..5000 {
            stack.push(TitleStackTarget::Both, "icon", &format!("title-{i}"));
            assert!(stack.len() <= MAX_TITLE_STACK_DEPTH);
        }
        assert_eq!(stack.len(), MAX_TITLE_STACK_DEPTH);
    }

    #[test]
    fn overflow_keeps_the_newest_titles_in_lifo_order() {
        let mut stack = TitleStack::new();
        for i in 0..5000 {
            stack.push(TitleStackTarget::WindowTitle, "", &format!("title-{i}"));
        }
        for i in (4990..5000).rev() {
            assert_eq!(
                stack.pop(TitleStackTarget::WindowTitle),
                Some(title(&format!("title-{i}")))
            );
        }
        assert_eq!(stack.pop(TitleStackTarget::WindowTitle), None);
        assert!(stack.is_empty());
    }

    #[test]
    fn push_saves_only_the_selected_labels() {
        let mut stack = TitleStack::new();
        stack.push(TitleStackTarget::IconName, "icon", "title");
        assert_eq!(
            stack.pop(TitleStackTarget::Both),
            Some(RestoredLabels {
                icon_name: Some("icon".to_owned()),
                window_title: None,
            })
        );

        stack.push(TitleStackTarget::Both, "icon", "title");
        assert_eq!(
            stack.pop(TitleStackTarget::IconName),
            Some(RestoredLabels {
                icon_name: Some("icon".to_owned()),
                window_title: None,
            })
        );
        assert!(
            stack.is_empty(),
            "a pop removes the entry whatever it restores"
        );
    }

    #[test]
    fn missing_label_comes_from_the_nearest_older_entry() {
        let mut stack = TitleStack::new();
        stack.push(TitleStackTarget::Both, "icon-0", "title-0");
        stack.push(TitleStackTarget::WindowTitle, "unused", "title-1");
        stack.push(TitleStackTarget::IconName, "icon-2", "unused");
        assert_eq!(
            stack.pop(TitleStackTarget::Both),
            Some(RestoredLabels {
                icon_name: Some("icon-2".to_owned()),
                window_title: Some("title-1".to_owned()),
            })
        );
        assert_eq!(
            stack.pop(TitleStackTarget::Both),
            Some(RestoredLabels {
                icon_name: Some("icon-0".to_owned()),
                window_title: Some("title-1".to_owned()),
            })
        );
        assert_eq!(stack.len(), 1);
    }
}
