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
//! [`PaneVisibilityHandle`] is the shared cell: the GUI writes it ([`sync`])
//! and the consumer reads it when it publishes. A stale `Shown` costs one frame
//! that the old behaviour would have run anyway. A stale `Hidden` would lose a
//! repaint, so the two sides run a store-then-load handshake over two
//! variables: the visibility cell and the pane's snapshot cell.
//!
//! - The consumer stores the new snapshot, and only then loads the visibility.
//!   It reads `Hidden` only to skip the wake for plain output.
//! - The GUI stores `Shown`, and only then loads the snapshot it draws. It syncs
//!   before the frame's first snapshot load (after the dead-pane poll, which can
//!   close the active tab) and again immediately before the pane loop (after the
//!   menu bar and tab bar, which can switch tabs). A tab switched later in the
//!   frame, by a key action, a new tab or a layout load, is recorded by the sync
//!   at the end of the frame, which asks for a follow-up frame whose load comes
//!   after the store.
//!
//!   The force-close dialog's tab close also runs after the pre-loop sync. That is
//!   safe: the frame's pane layout was taken earlier, so the pane loop still
//!   draws the previous tab's panes, and the end-of-frame sync and follow-up
//!   cover the tab it reveals.
//!
//! Both variables are accessed with `SeqCst`, so they sit in one total order. The
//! snapshot cell is an `ArcSwap` with the default strategy, and arc-swap documents
//! under "Atomic orderings" that each concurrently callable operation on it
//! contains at least one `SeqCst` read-write operation, so operations on different
//! instances have a defined global order. (In the 1.9.x implementation `store` is
//! a `SeqCst` swap and `load` reads the pointer with `SeqCst`; the handshake relies
//! on the documented guarantee, not on those details.) If the consumer's load
//! reads `Hidden`, the GUI's `Shown` store comes after that load, so the
//! consumer's snapshot store came before the GUI's snapshot load and the GUI sees
//! the new snapshot. Otherwise the consumer reads `Shown` and wakes. With weaker
//! orderings both sides could miss the other's write and the frame would draw the
//! old snapshot with no wake pending.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use super::follow_up_frame::FollowUpFrame;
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

    /// Record the pane's visibility and return the one it replaces.
    ///
    /// `SeqCst`: the store half of the handshake described in the module doc.
    #[must_use]
    pub fn set(&self, visibility: PaneVisibility) -> PaneVisibility {
        PaneVisibility::from_raw(self.0.swap(visibility.to_raw(), Ordering::SeqCst))
    }

    /// The pane's most recently recorded visibility.
    ///
    /// `SeqCst`: the load half of the handshake described in the module doc.
    /// Call it only after the snapshot it is deciding a wake for is stored.
    #[must_use]
    pub fn get(&self) -> PaneVisibility {
        PaneVisibility::from_raw(self.0.load(Ordering::SeqCst))
    }
}

impl Default for PaneVisibilityHandle {
    fn default() -> Self {
        Self::new(PaneVisibility::Shown)
    }
}

/// Whether a [`sync`] turned any pane from `Hidden` to `Shown`.
///
/// A pane that was `Hidden` may have had a publish whose wake was skipped. The
/// frame that follows the change must therefore load its snapshot after the
/// change was recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncOutcome {
    /// At least one pane went from `Hidden` to `Shown`.
    PaneRevealed,
    /// No pane went from `Hidden` to `Shown`.
    NothingRevealed,
}

/// Record every pane's visibility from the tab layout: the active tab's panes
/// are `Shown` and every other tab's are `Hidden`.
///
/// Panes of the active tab that the frame does not draw (those behind a zoomed
/// pane) stay `Shown`: they are only a tab away from being visible and the
/// distinction buys nothing.
#[must_use]
pub fn sync(tabs: &TabManager) -> SyncOutcome {
    let active = tabs.active_index();
    let mut outcome = SyncOutcome::NothingRevealed;
    for (index, tab) in tabs.iter().enumerate() {
        let visibility = if index == active {
            PaneVisibility::Shown
        } else {
            PaneVisibility::Hidden
        };
        if let Ok(panes) = tab.pane_tree.iter_panes() {
            for pane in panes {
                let previous = pane.visibility.set(visibility);
                if (previous, visibility) == (PaneVisibility::Hidden, PaneVisibility::Shown) {
                    outcome = SyncOutcome::PaneRevealed;
                }
            }
        }
    }
    outcome
}

/// [`sync`], and owe the window a follow-up frame when a pane was revealed.
///
/// A revealed pane may have published while it was `Hidden`, with no wake. A
/// sync that runs after the frame's snapshot load (a tab switched later in the
/// frame) cannot show that publish in this frame; the follow-up frame's load
/// comes after the store and does. A sync before the load needs no frame, but
/// asking for one costs a single extra frame, only when a tab was revealed.
pub(super) fn sync_and_owe_follow_up(tabs: &TabManager, follow_up: &mut FollowUpFrame) {
    if sync(tabs) == SyncOutcome::PaneRevealed {
        follow_up.request();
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
        let _ = handle.set(PaneVisibility::Hidden);
        assert_eq!(other.get(), PaneVisibility::Hidden);
        let _ = other.set(PaneVisibility::Shown);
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

        let _ = sync(&tabs);

        assert_eq!(visibility_of(&tabs, 0), PaneVisibility::Hidden);
        assert_eq!(visibility_of(&tabs, 1), PaneVisibility::Shown);
        assert_eq!(visibility_of(&tabs, 2), PaneVisibility::Hidden);
    }

    #[test]
    fn sync_after_a_tab_switch_moves_the_shown_tab() {
        let mut tabs = TabManager::new(tab(0));
        tabs.add_tab(tab(1));
        let _ = sync(&tabs);
        assert_eq!(visibility_of(&tabs, 0), PaneVisibility::Hidden);
        assert_eq!(visibility_of(&tabs, 1), PaneVisibility::Shown);

        tabs.switch_to(0).expect("tab 0 exists");
        let _ = sync(&tabs);

        assert_eq!(visibility_of(&tabs, 0), PaneVisibility::Shown);
        assert_eq!(visibility_of(&tabs, 1), PaneVisibility::Hidden);
    }

    /// A frame owes a follow-up exactly when a sync revealed a pane: that is a
    /// request after a switch to a hidden tab, and none for a steady frame.
    #[test]
    fn a_follow_up_is_owed_only_when_a_pane_is_revealed() {
        let mut tabs = TabManager::new(tab(0));
        tabs.add_tab(tab(1));
        let mut follow_up = FollowUpFrame::default();

        sync_and_owe_follow_up(&tabs, &mut follow_up);
        assert_eq!(
            follow_up,
            FollowUpFrame::NotNeeded,
            "hiding the background tab owes nothing"
        );
        sync_and_owe_follow_up(&tabs, &mut follow_up);
        assert_eq!(
            follow_up,
            FollowUpFrame::NotNeeded,
            "a steady frame owes nothing"
        );

        tabs.switch_to(0).expect("tab 0 exists");
        sync_and_owe_follow_up(&tabs, &mut follow_up);
        assert_eq!(
            follow_up,
            FollowUpFrame::Needed,
            "switching to a hidden tab owes the frame that loads its snapshot"
        );
    }

    /// `set` reports the state it replaces, which is what `sync` reads to tell
    /// a pane that was revealed from one that was already shown.
    #[test]
    fn set_returns_the_previous_visibility() {
        let handle = PaneVisibilityHandle::default();
        assert_eq!(handle.set(PaneVisibility::Hidden), PaneVisibility::Shown);
        assert_eq!(handle.set(PaneVisibility::Hidden), PaneVisibility::Hidden);
        assert_eq!(handle.set(PaneVisibility::Shown), PaneVisibility::Hidden);
    }

    /// Only a `Hidden` -> `Shown` change is reported: the first sync (panes
    /// start `Shown`, a background tab goes `Hidden`) and a repeat sync reveal
    /// nothing, and hiding a tab is not a reveal.
    #[test]
    fn sync_reports_a_pane_revealed_only_for_hidden_to_shown() {
        let mut tabs = TabManager::new(tab(0));
        tabs.add_tab(tab(1));
        tabs.switch_to(0).expect("tab 0 exists");

        assert_eq!(
            sync(&tabs),
            SyncOutcome::NothingRevealed,
            "tab 1 going Hidden is not a reveal"
        );
        assert_eq!(
            sync(&tabs),
            SyncOutcome::NothingRevealed,
            "a repeat sync changes nothing"
        );

        tabs.switch_to(1).expect("tab 1 exists");
        assert_eq!(
            sync(&tabs),
            SyncOutcome::PaneRevealed,
            "switching to a hidden tab reveals its panes"
        );
        assert_eq!(visibility_of(&tabs, 1), PaneVisibility::Shown);
        assert_eq!(
            sync(&tabs),
            SyncOutcome::NothingRevealed,
            "once recorded, the tab is not revealed again"
        );
    }
}
