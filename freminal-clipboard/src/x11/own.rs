//! The copies this process holds, readable from any thread.
//!
//! The owner thread is the only writer. A read answers from here when this
//! process owns the selection, so pasting our own copy needs no round trip
//! through the X server.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::{ClipboardContent, SelectionKind};

#[derive(Default)]
struct Held {
    clipboard: Option<Arc<ClipboardContent>>,
    primary: Option<Arc<ClipboardContent>>,
}

impl Held {
    const fn slot(&mut self, kind: SelectionKind) -> &mut Option<Arc<ClipboardContent>> {
        match kind {
            SelectionKind::Clipboard => &mut self.clipboard,
            SelectionKind::Primary => &mut self.primary,
        }
    }
}

/// The content this process currently owns, per selection.
#[derive(Default)]
pub struct OwnState {
    held: Mutex<Held>,
}

impl OwnState {
    /// The content owned for `kind`, if any.
    pub fn get(&self, kind: SelectionKind) -> Option<Arc<ClipboardContent>> {
        self.lock().slot(kind).clone()
    }

    /// Records that `kind` is owned with `content`, or no longer owned.
    pub fn set(&self, kind: SelectionKind, content: Option<Arc<ClipboardContent>>) {
        *self.lock().slot(kind) = content;
    }

    /// Records that nothing is owned.
    pub fn clear(&self) {
        *self.lock() = Held::default();
    }

    /// Setting a slot is one assignment, so a panic on another thread while it
    /// held the lock leaves the state intact and a poisoned lock is recovered.
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_selection_holds_its_own_content() {
        let state = OwnState::default();
        assert!(state.get(SelectionKind::Clipboard).is_none());
        let text = Arc::new(ClipboardContent::from_text("hi"));
        state.set(SelectionKind::Clipboard, Some(Arc::clone(&text)));
        assert_eq!(state.get(SelectionKind::Clipboard), Some(text));
        assert!(state.get(SelectionKind::Primary).is_none());
    }

    #[test]
    fn setting_none_and_clearing_release_the_content() {
        let state = OwnState::default();
        let text = Arc::new(ClipboardContent::from_text("hi"));
        state.set(SelectionKind::Clipboard, Some(Arc::clone(&text)));
        state.set(SelectionKind::Primary, Some(text));
        state.set(SelectionKind::Clipboard, None);
        assert!(state.get(SelectionKind::Clipboard).is_none());
        assert!(state.get(SelectionKind::Primary).is_some());
        state.clear();
        assert!(state.get(SelectionKind::Primary).is_none());
    }
}
