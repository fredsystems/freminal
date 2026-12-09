// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Whether a pane is in the tab its window currently shows.
//!
//! The GUI thread owns the tab layout; the PTY consumer thread decides whether
//! a snapshot it has just published is worth a frame. A pane in a background
//! tab is not drawn, so a frame woken only by that pane's plain output runs the
//! whole egui pass and resolves to nothing. The consumer therefore needs to know
//! whether its pane is on screen, without asking the GUI.
//!
//! [`PaneVisibilityHandle`] is the shared cell: the GUI writes it once per
//! frame ([`sync`]) and the consumer reads it when it publishes. The value is
//! only a scheduling hint. A stale `Shown` costs one frame that the old
//! behaviour would have run anyway; a stale `Hidden` is corrected by the frame
//! that follows the tab switch, which loads the latest snapshot whatever woke
//! it. Nothing else is published through the cell, so `Relaxed` ordering is
//! sufficient on both sides.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use super::tabs::TabManager;

/// Whether a pane's tab is the one its window is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneVisibility {
    /// The pane is in the shown tab. Its output wakes the GUI as usual.
    Shown,
    /// The pane is in a background tab. Plain output need not wake the GUI.
    Hidden,
}

impl PaneVisibility {
    const SHOWN_RAW: u8 = 0;
    const HIDDEN_RAW: u8 = 1;

    const fn to_raw(self) -> u8 {
        match self {
            Self::Shown => Self::SHOWN_RAW,
            Self::Hidden => Self::HIDDEN_RAW,
        }
    }

    /// Decode a stored value. Anything unrecognised is `Shown`, the state that
    /// wakes the GUI.
    const fn from_raw(raw: u8) -> Self {
        match raw {
            Self::HIDDEN_RAW => Self::Hidden,
            _ => Self::Shown,
        }
    }
}

/// The cell shared by a pane and its PTY consumer thread.
///
/// Starts `Shown`: until the GUI has placed the pane, waking as before is the
/// safe answer. A pane created in a background tab is set `Hidden` by the end
/// of the next frame.
#[derive(Debug, Clone)]
pub struct PaneVisibilityHandle(Arc<AtomicU8>);

impl PaneVisibilityHandle {
    /// A new handle holding `visibility`.
    #[must_use]
    pub fn new(visibility: PaneVisibility) -> Self {
        Self(Arc::new(AtomicU8::new(visibility.to_raw())))
    }

    /// Record the pane's visibility.
    pub fn set(&self, visibility: PaneVisibility) {
        self.0.store(visibility.to_raw(), Ordering::Relaxed);
    }

    /// The pane's most recently recorded visibility.
    #[must_use]
    pub fn get(&self) -> PaneVisibility {
        PaneVisibility::from_raw(self.0.load(Ordering::Relaxed))
    }
}

impl Default for PaneVisibilityHandle {
    fn default() -> Self {
        Self::new(PaneVisibility::Shown)
    }
}

/// Record every pane's visibility from the tab layout: the active tab's panes
/// are `Shown` and every other tab's are `Hidden`.
///
/// Panes of the active tab that the frame does not draw (those behind a zoomed
/// pane) stay `Shown`: they are only a tab away from being visible and the
/// distinction buys nothing.
pub fn sync(tabs: &TabManager) {
    let active = tabs.active_index();
    for (index, tab) in tabs.iter().enumerate() {
        let visibility = if index == active {
            PaneVisibility::Shown
        } else {
            PaneVisibility::Hidden
        };
        if let Ok(panes) = tab.pane_tree.iter_panes() {
            for pane in panes {
                pane.visibility.set(visibility);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::app_impl::window_bench::detached_pane;
    use crate::gui::panes::PaneId;
    use crate::gui::tabs::{Tab, TabId};

    fn tab(id: u64) -> Tab {
        let (pane, _input_rx) = detached_pane(PaneId::first());
        Tab::new(TabId::offset(id), pane)
    }

    fn visibility_of(tabs: &TabManager, index: usize) -> PaneVisibility {
        tabs.iter()
            .nth(index)
            .and_then(|t| t.active_pane())
            .map(|p| p.visibility.get())
            .expect("tab and pane exist")
    }

    #[test]
    fn a_new_handle_is_shown() {
        assert_eq!(PaneVisibilityHandle::default().get(), PaneVisibility::Shown);
    }

    #[test]
    fn a_handle_round_trips_both_states_and_clones_share_the_cell() {
        let handle = PaneVisibilityHandle::default();
        let other = handle.clone();
        handle.set(PaneVisibility::Hidden);
        assert_eq!(other.get(), PaneVisibility::Hidden);
        other.set(PaneVisibility::Shown);
        assert_eq!(handle.get(), PaneVisibility::Shown);
    }

    #[test]
    fn an_unrecognised_raw_value_decodes_as_shown() {
        assert_eq!(PaneVisibility::from_raw(200), PaneVisibility::Shown);
    }

    #[test]
    fn sync_shows_the_active_tab_and_hides_the_rest() {
        let mut tabs = TabManager::new(tab(0));
        tabs.add_tab(tab(1));
        tabs.add_tab(tab(2));
        tabs.switch_to(1).expect("tab 1 exists");

        sync(&tabs);

        assert_eq!(visibility_of(&tabs, 0), PaneVisibility::Hidden);
        assert_eq!(visibility_of(&tabs, 1), PaneVisibility::Shown);
        assert_eq!(visibility_of(&tabs, 2), PaneVisibility::Hidden);
    }

    #[test]
    fn sync_after_a_tab_switch_moves_the_shown_tab() {
        let mut tabs = TabManager::new(tab(0));
        tabs.add_tab(tab(1));
        sync(&tabs);
        assert_eq!(visibility_of(&tabs, 0), PaneVisibility::Hidden);
        assert_eq!(visibility_of(&tabs, 1), PaneVisibility::Shown);

        tabs.switch_to(0).expect("tab 0 exists");
        sync(&tabs);

        assert_eq!(visibility_of(&tabs, 0), PaneVisibility::Shown);
        assert_eq!(visibility_of(&tabs, 1), PaneVisibility::Hidden);
    }
}
