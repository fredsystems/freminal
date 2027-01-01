// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tab model and manager for multi-terminal support.
//!
//! Each `Tab` owns a [`PaneTree`] containing one or more terminal panes.
//! The single-pane case (no splits) is a tree with one leaf — functionally
//! identical to the pre-pane `Tab`.
//!
//! `TabManager` provides an API for creating, closing, switching, and
//! reordering tabs.  It is owned exclusively by `FreminalGui` and never
//! shared with the PTY thread.

use std::borrow::Cow;

use freminal_common::config::TabTitlePolicy;

use super::font_zoom::FontZoom;
use super::panes::{Pane, PaneId, PaneTree};
use super::tab_groups::{
    KeyboardStep, StepDirection, TabGroup, TabGroupId, TabMove, keyboard_step,
    membership_after_move,
};

/// A unique, monotonically increasing identifier for each tab.
///
/// Used to track tab identity across reorders and closes without relying
/// on vector indices, which shift when tabs are removed or moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(u64);

impl TabId {
    /// The initial `TabId` used for the first tab (id 0).
    #[must_use]
    pub const fn first() -> Self {
        Self(0)
    }

    /// Create a `TabId` with an explicit numeric offset.
    ///
    /// Used when constructing a pre-defined set of tabs from a saved layout
    /// where tab identifiers must match a known sequence.
    #[must_use]
    pub const fn offset(n: u64) -> Self {
        Self(n)
    }

    /// Return the raw numeric value of this `TabId`.
    ///
    /// Used by the FREC v2 recording layer to emit tab identifiers as
    /// `u32` values. Callers must convert with `try_from` / `unwrap_or`
    /// to handle the (practically impossible) overflow case.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// A single terminal tab.
///
/// Each tab owns a [`PaneTree`] of one or more terminal panes. The
/// `active_pane` field tracks which pane has keyboard focus.
/// When no splits exist the tree is a single leaf — zero overhead
/// compared to the pre-pane model.
pub struct Tab {
    /// Unique identifier for this tab.
    pub id: TabId,

    /// The pane tree holding all terminal panes in this tab.
    pub pane_tree: PaneTree,

    /// The pane that currently has keyboard focus.
    pub active_pane: PaneId,

    /// When set, this pane is zoomed (occupies the entire tab area)
    /// and the rest of the tree is hidden but preserved.
    pub zoomed_pane: Option<PaneId>,

    /// The font zoom of every pane in this tab. There is one factor per tab
    /// because a window draws all its panes at one font size: with a factor per
    /// pane, each focus change would resize and reflow every pane.
    pub font_zoom: FontZoom,

    /// User-assigned tab name.
    ///
    /// When `Some`, this is combined with the shell-asserted OSC title
    /// according to the configured [`TabTitlePolicy`] (see
    /// [`Tab::display_name`]).  Set via `KeyAction::RenameTab` or a
    /// double-click on the tab label, and persisted in layouts.  Under the
    /// `OscWins` policy a shell-asserted OSC 0/2 title clears this field
    /// so shell-driven titles become authoritative; under every other
    /// policy it persists until the user clears it (empty rename or the
    /// "Clear Custom Name" context-menu entry).
    pub custom_name: Option<String>,

    /// Set when an unfocused tab has received a `CommandFinishedEvent`.
    /// The tab bar will surface this as a visual indicator
    /// (badge / dot).
    ///
    /// Cleared by [`TabManager::switch_to`], [`TabManager::next_tab`], and
    /// [`TabManager::prev_tab`] when the tab becomes active again.
    pub has_pending_event: bool,

    /// When `true`, keyboard input directed at the active pane is also
    /// fanned out to every other leaf pane in this tab.
    ///
    /// Mouse events, resize events, and per-pane window commands are never
    /// broadcast.  The flag is per-tab (not per-pane) and defaults to
    /// `false`.  Toggled via `KeyAction::ToggleBroadcastInput` or
    /// [`Tab::toggle_broadcast`].
    pub broadcast_input: bool,

    /// The group this tab belongs to, if any.
    ///
    /// A group's tabs are always contiguous in the window's tab order;
    /// `TabManager` maintains that.
    group: Option<TabGroupId>,
}

impl Tab {
    /// The group this tab belongs to, if any.
    #[must_use]
    pub const fn group(&self) -> Option<TabGroupId> {
        self.group
    }

    /// Set the group this tab belongs to, with none of the checks that keep a
    /// group contiguous and non-empty, that name an existing group, and that
    /// keep the active tab shown.
    ///
    /// Only for the group operations of `TabManager` and the code that builds
    /// a window's tabs, which restore those invariants themselves.
    pub(super) const fn set_group_unchecked(&mut self, group: Option<TabGroupId>) {
        self.group = group;
    }

    /// Create a new tab containing a single pane.
    #[must_use]
    pub fn new(id: TabId, pane: Pane) -> Self {
        let pane_id = pane.id;
        Self {
            id,
            pane_tree: PaneTree::new(pane),
            active_pane: pane_id,
            zoomed_pane: None,
            font_zoom: FontZoom::default(),
            custom_name: None,
            has_pending_event: false,
            broadcast_input: false,
            group: None,
        }
    }

    /// Toggle whether keyboard input is broadcast to all panes in this tab.
    ///
    /// Returns the new state of the flag.
    pub const fn toggle_broadcast(&mut self) -> bool {
        self.broadcast_input = !self.broadcast_input;
        self.broadcast_input
    }

    /// Zoom the active pane, or un-zoom it if it is the zoomed one.
    ///
    /// A tab with a single pane has nothing to hide, so it is left unzoomed.
    ///
    /// No size is sent or forgotten here: the frame that draws the new layout
    /// sends each pane whose grid differs from the one it was last told.
    pub fn toggle_zoom(&mut self) {
        let zoom = self.has_several_panes() && self.zoomed_pane != Some(self.active_pane);
        self.zoomed_pane = zoom.then_some(self.active_pane);
    }

    /// Un-zoom if the zoom no longer hides anything: the zoomed pane has left
    /// the tree, or it is the only pane left.
    ///
    /// Call this after closing a pane.
    pub fn end_zoom_that_hides_nothing(&mut self) {
        let Some(zoomed) = self.zoomed_pane else {
            return;
        };
        if self.pane_tree.find(zoomed).is_none() || !self.has_several_panes() {
            self.zoomed_pane = None;
        }
    }

    fn has_several_panes(&self) -> bool {
        self.pane_tree.pane_count().is_ok_and(|count| count > 1)
    }

    /// Return the name to display for this tab under the given title policy.
    ///
    /// Combines the user-assigned `custom_name` with the shell-asserted OSC
    /// title (the active pane's `title`) according to `policy`:
    ///
    /// - [`TabTitlePolicy::Prefix`]: when both exist, `"{custom}{sep}{osc}"`;
    ///   otherwise whichever is present.
    /// - [`TabTitlePolicy::Suffix`]: when both exist, `"{osc}{sep}{custom}"`;
    ///   otherwise whichever is present.
    /// - [`TabTitlePolicy::CustomWins`]: custom if present, else osc.
    /// - [`TabTitlePolicy::OscWins`]: osc if present, else custom.
    ///
    /// Returns an empty string if neither a custom name nor an OSC title is
    /// available (the UI layer substitutes a `"Shell"` placeholder).
    #[must_use]
    pub fn display_name(&self, policy: TabTitlePolicy, separator: &str) -> Cow<'_, str> {
        self.display_name_for(self.active_pane(), policy, separator)
    }

    /// [`Self::display_name`] for a caller that has already resolved this
    /// tab's active pane (`pane` must be [`Self::active_pane`]), so a pass
    /// that also needs the pane for something else walks the tree once.
    #[must_use]
    pub fn display_name_for<'a>(
        &'a self,
        pane: Option<&'a Pane>,
        policy: TabTitlePolicy,
        separator: &str,
    ) -> Cow<'a, str> {
        // The OSC title lives on the active pane. An unresolved active pane
        // is a programming bug; treat it as an empty OSC title.
        let osc = pane.map(|p| p.title.as_str()).filter(|t| !t.is_empty());
        let custom = self.custom_name.as_deref().filter(|c| !c.is_empty());

        match (custom, osc) {
            // Both present: combining policies join them; the "wins" policies
            // pick a single side.
            (Some(c), Some(o)) => match policy {
                TabTitlePolicy::Prefix => Cow::Owned(format!("{c}{separator}{o}")),
                TabTitlePolicy::Suffix => Cow::Owned(format!("{o}{separator}{c}")),
                TabTitlePolicy::CustomWins => Cow::Borrowed(c),
                TabTitlePolicy::OscWins => Cow::Borrowed(o),
            },
            // Only one side present: every policy degrades to that side.
            (Some(c), None) => Cow::Borrowed(c),
            (None, Some(o)) => Cow::Borrowed(o),
            (None, None) => Cow::Borrowed(""),
        }
    }

    /// Return a reference to the currently active pane, if it exists.
    ///
    /// Returns `None` if `active_pane` is not in the tree. Callers that hold
    /// the structural invariant (every `Tab` always has a valid active pane)
    /// should treat `None` as a programming bug and log/skip rather than
    /// panic.
    #[must_use]
    pub fn active_pane(&self) -> Option<&Pane> {
        self.pane_tree.find(self.active_pane)
    }

    /// Return a mutable reference to the currently active pane, if it exists.
    ///
    /// See [`Self::active_pane`] for the semantics of `None`.
    #[must_use]
    pub fn active_pane_mut(&mut self) -> Option<&mut Pane> {
        let id = self.active_pane;
        self.pane_tree.find_mut(id)
    }

    /// React to a shell-asserted OSC 0/2 title under the given policy.
    ///
    /// Under [`TabTitlePolicy::OscWins`] a freshly-asserted shell title
    /// clears any user-pinned `custom_name` so shell-driven titles become
    /// authoritative.  Under every other policy the custom name persists and
    /// the policy decides how the two combine at render time.
    ///
    /// `shell_set_title` indicates whether the shell asserted a title this
    /// frame.  Returns `true` if `custom_name` was cleared.
    pub fn apply_osc_title_policy(
        &mut self,
        policy: TabTitlePolicy,
        shell_set_title: bool,
    ) -> bool {
        if policy == TabTitlePolicy::OscWins && shell_set_title && self.custom_name.is_some() {
            self.custom_name = None;
            true
        } else {
            false
        }
    }
}

impl std::fmt::Debug for Tab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tab")
            .field("id", &self.id)
            .field("active_pane", &self.active_pane)
            .field("zoomed_pane", &self.zoomed_pane)
            .field("font_zoom", &self.font_zoom)
            .field("custom_name", &self.custom_name)
            .field("broadcast_input", &self.broadcast_input)
            .field("group", &self.group)
            .finish_non_exhaustive()
    }
}

/// Error type for `TabManager` operations.
#[derive(Debug, thiserror::Error)]
pub enum TabError {
    /// The requested tab index is out of bounds.
    #[error("tab index {index} is out of bounds (have {count} tabs)")]
    IndexOutOfBounds {
        /// The invalid index that was requested.
        index: usize,
        /// The number of tabs currently open.
        count: usize,
    },

    /// Attempted to close the last remaining tab.
    #[error("cannot close the last tab")]
    CannotCloseLastTab,

    /// The source and destination indices for a move are equal.
    #[error("source and destination indices are equal ({index})")]
    MoveToSelf {
        /// The index that was both source and destination.
        index: usize,
    },

    /// No tab group has the given id.
    #[error("no tab group with id {}", .0.raw())]
    UnknownGroup(TabGroupId),

    /// Collapsing the group would leave no visible tab to activate.
    #[error("no tab outside the group could be made active")]
    NoTabOutsideGroup,

    /// The tabs `start..end` cannot form a group: the range is empty, runs
    /// past the last tab, or includes a tab that is already in a group.
    #[error("tabs {start}..{end} cannot form a group (have {count} tabs)")]
    InvalidGroupRange {
        /// The first tab of the range.
        start: usize,
        /// One past the last tab of the range.
        end: usize,
        /// The number of tabs currently open.
        count: usize,
    },
}

/// A tab a `TabManager` refused to take, returned to the caller with the
/// reason.
///
/// Dropping a `Tab` tears down its panes, which for a freshly spawned tab
/// means killing its shell, so the manager hands the tab back instead.
#[derive(Debug)]
pub struct RejectedTab {
    /// Why the tab was refused.
    pub error: TabError,

    /// The tab, unchanged.
    pub tab: Box<Tab>,
}

/// Manages a collection of terminal tabs.
///
/// Owns a `Vec<Tab>` and tracks the currently active tab index.
/// All mutations go through `TabManager` methods so invariants are
/// enforced in one place.
#[derive(Debug)]
pub struct TabManager {
    /// All open tabs, in display order.
    pub(super) tabs: Vec<Tab>,

    /// Index of the currently active (visible) tab.
    pub(super) active: usize,

    /// Counter for generating unique `TabId` values.
    pub(super) next_id: u64,

    /// The window's tab groups, in creation order. The order they appear in
    /// the tab strip follows the tabs, not this list.
    pub(super) groups: Vec<TabGroup>,

    /// Counter for generating unique `TabGroupId` values.
    pub(super) next_group_id: u64,
}

impl TabManager {
    /// Create a new `TabManager` with a single initial tab.
    #[must_use]
    pub fn new(initial: Tab) -> Self {
        // `next_id` must never collide with an id already in use. The initial
        // tab is normally `TabId::first()` (0), but a layout restore can seed
        // it with an arbitrary offset id, so derive the counter from the
        // initial tab's id rather than assuming 0.
        let next_id = initial.id.0.saturating_add(1);
        Self {
            tabs: vec![initial],
            active: 0,
            next_id,
            groups: Vec::new(),
            next_group_id: 0,
        }
    }

    /// Allocate the next unique `TabId`.
    ///
    /// Uses saturating arithmetic so the counter can never overflow and wrap
    /// back to a low, already-issued id. Exhausting the full `u64` id space is
    /// physically unreachable (it would require `u64::MAX` live tabs), so the
    /// saturation point is a safety floor, not an expected condition.
    pub const fn next_tab_id(&mut self) -> TabId {
        let id = TabId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Return a reference to the currently active tab.
    #[must_use]
    pub fn active_tab(&self) -> &Tab {
        // SAFETY: `active` is always kept in bounds by all mutating methods.
        // This index is maintained as an invariant — if it were ever out of
        // bounds, that would be a bug in TabManager, not a runtime condition
        // the caller should handle.  We use indexing (not `.get()`) to make
        // the invariant visible.
        &self.tabs[self.active]
    }

    /// Return a mutable reference to the currently active tab.
    #[must_use]
    pub fn active_tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// Return the index of the currently active tab.
    #[must_use]
    pub const fn active_index(&self) -> usize {
        self.active
    }

    /// Return the number of open tabs.
    #[must_use]
    pub const fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// Return an iterator over all tabs (in display order).
    pub fn iter(&self) -> std::slice::Iter<'_, Tab> {
        self.tabs.iter()
    }

    /// Return a mutable iterator over all tabs (in display order).
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Tab> {
        self.tabs.iter_mut()
    }

    /// Add a new tab at the end and switch to it.
    ///
    /// The id-allocation counter is advanced past the added tab's id when
    /// necessary. Tabs built outside `next_tab_id` (e.g. layout restore, which
    /// assigns `TabId::offset(i)`) carry ids the counter has not yet seen;
    /// without this, a subsequently spawned tab could be handed a duplicate id,
    /// which then causes two tabs to match a single `renaming_tab` id and both
    /// render the rename editor (keystrokes doubled across two tabs).
    pub fn add_tab(&mut self, tab: Tab) {
        self.next_id = self.next_id.max(tab.id.0.saturating_add(1));
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
    }

    /// Close the tab at `index`, returning the removed `Tab`.
    ///
    /// # Errors
    ///
    /// Returns `TabError::IndexOutOfBounds` if `index >= tab_count()`.
    /// Returns `TabError::CannotCloseLastTab` if only one tab remains.
    pub fn close_tab(&mut self, index: usize) -> Result<Tab, TabError> {
        if index >= self.tabs.len() {
            return Err(TabError::IndexOutOfBounds {
                index,
                count: self.tabs.len(),
            });
        }

        if self.tabs.len() == 1 {
            return Err(TabError::CannotCloseLastTab);
        }

        let removed = self.tabs.remove(index);
        self.prune_empty_groups();

        if self.active == index {
            // The active tab was closed. The new active tab is the nearest one
            // that is shown: to the right of the removed position first (the
            // natural successor when no groups are collapsed), then to the
            // left. When every remaining tab is hidden in a collapsed group,
            // take the natural successor and show its group.
            let len = self.tabs.len();
            let shown = (index..len)
                .chain((0..index).rev())
                .find(|&i| !self.is_hidden(i));
            if let Some(shown) = shown {
                self.active = shown;
            } else {
                self.active = index.min(len - 1);
                if let Some(group) = self.tabs[self.active].group {
                    self.expand_group(group);
                }
            }
        } else if self.active > index {
            // A tab before the active one was removed — shift left.
            self.active -= 1;
        }
        // If active < index, no adjustment needed.

        Ok(removed)
    }

    /// Switch to the tab at `index`, showing its group if it is collapsed.
    ///
    /// This is the user-facing activation.
    ///
    /// # Errors
    ///
    /// Returns `TabError::IndexOutOfBounds` if `index >= tab_count()`.
    pub fn switch_to(&mut self, index: usize) -> Result<(), TabError> {
        self.switch_to_without_reveal(index)?;
        if let Some(group) = self.tabs[self.active].group {
            self.expand_group(group);
        }
        Ok(())
    }

    /// Switch to the tab at `index` without showing its group.
    ///
    /// Only for a caller that switches temporarily to operate on a background
    /// tab and then restores the visible one. The active tab may be in a
    /// collapsed group until it does.
    ///
    /// # Errors
    ///
    /// Returns `TabError::IndexOutOfBounds` if `index >= tab_count()`.
    pub fn switch_to_without_reveal(&mut self, index: usize) -> Result<(), TabError> {
        if index >= self.tabs.len() {
            return Err(TabError::IndexOutOfBounds {
                index,
                count: self.tabs.len(),
            });
        }
        self.active = index;
        // Clear the pending-event badge when a tab is focused. The user has
        // observed the event by switching to the tab.
        self.tabs[self.active].has_pending_event = false;
        Ok(())
    }

    /// Switch to the next shown tab (wrapping around to the first).
    ///
    /// Tabs in a collapsed group are skipped.
    pub fn next_tab(&mut self) {
        let len = self.tabs.len();
        let target = (1..=len)
            .map(|step| (self.active + step) % len)
            .find(|&i| !self.is_hidden(i));
        if let Some(target) = target {
            self.active = target;
        }
        self.tabs[self.active].has_pending_event = false;
    }

    /// Switch to the previous shown tab (wrapping around to the last).
    ///
    /// Tabs in a collapsed group are skipped.
    pub fn prev_tab(&mut self) {
        let len = self.tabs.len();
        let target = (1..=len)
            .map(|step| (self.active + len - step % len) % len)
            .find(|&i| !self.is_hidden(i));
        if let Some(target) = target {
            self.active = target;
        }
        self.tabs[self.active].has_pending_event = false;
    }

    /// Move a tab from `from` to `to` in display order.
    ///
    /// The active tab index is updated to follow the moved tab if it was
    /// the active one, or adjusted if another tab moved past it.
    ///
    /// # Errors
    ///
    /// Returns `TabError::IndexOutOfBounds` if either index is invalid.
    /// Returns `TabError::MoveToSelf` if `from == to`.
    pub fn move_tab(&mut self, from: usize, to: usize) -> Result<(), TabError> {
        let count = self.tabs.len();

        if from >= count {
            return Err(TabError::IndexOutOfBounds { index: from, count });
        }
        if to >= count {
            return Err(TabError::IndexOutOfBounds { index: to, count });
        }
        if from == to {
            return Err(TabError::MoveToSelf { index: from });
        }

        // The moved tab takes its group from where it lands.
        let group = self.group_after_move(from, to);
        self.relocate(from, to);
        self.tabs[to].group = group;
        self.prune_empty_groups();
        self.reveal_active();

        Ok(())
    }

    /// The group the tab at `from` is in after [`Self::move_tab`] moves it to
    /// `to`. A drag asks this to show where a tab will land, so the preview
    /// and the move share one rule.
    #[must_use]
    pub(super) fn group_after_move(&self, from: usize, to: usize) -> Option<TabGroupId> {
        membership_after_move(|i| self.tabs.get(i).and_then(|t| t.group), from, to)
    }

    /// Move the tab at `from` to position `to`, with no change to groups.
    ///
    /// The active index follows the moved tab or adjusts for the shift. Both
    /// indices must be in bounds.
    pub(super) fn relocate(&mut self, from: usize, to: usize) {
        if from == to {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);

        // Update active index to follow the moved tab or adjust for shifts.
        if self.active == from {
            self.active = to;
        } else if from < self.active && self.active <= to {
            // Tab moved right past the active one — active shifts left.
            self.active -= 1;
        } else if to <= self.active && self.active < from {
            // Tab moved left past the active one — active shifts right.
            self.active += 1;
        }
    }

    /// Move the active tab one position to the left, or in or out of a group.
    ///
    /// Within a group the tab swaps with its neighbour; at the group's edge it
    /// leaves the group without moving. An ungrouped tab next to a group joins
    /// it without moving. A tab alone in its group jumps over a neighbouring
    /// group. At the first tab nothing happens.
    pub fn move_active_left(&mut self) -> TabMove {
        self.move_active(StepDirection::Left)
    }

    /// Move the active tab one position to the right, or in or out of a group.
    ///
    /// See [`TabManager::move_active_left`] for the rules.
    pub fn move_active_right(&mut self) -> TabMove {
        self.move_active(StepDirection::Right)
    }

    fn move_active(&mut self, direction: StepDirection) -> TabMove {
        let members: Vec<Option<TabGroupId>> = self.tabs.iter().map(|t| t.group).collect();
        let from = self.active;
        match keyboard_step(&members, from, direction) {
            KeyboardStep::Unchanged => TabMove::Unchanged,
            KeyboardStep::Swap => {
                let to = match direction {
                    StepDirection::Left => from - 1,
                    StepDirection::Right => from + 1,
                };
                self.relocate(from, to);
                TabMove::Moved
            }
            KeyboardStep::JumpPast { to } => {
                self.relocate(from, to);
                TabMove::Moved
            }
            KeyboardStep::Join(group) => {
                self.tabs[from].group = Some(group);
                self.expand_group(group);
                TabMove::Joined
            }
            KeyboardStep::Leave => {
                self.tabs[from].group = None;
                self.prune_empty_groups();
                TabMove::Left
            }
        }
    }

    /// Close the currently active tab, returning the removed `Tab`.
    ///
    /// # Errors
    ///
    /// Returns `TabError::CannotCloseLastTab` if only one tab remains.
    pub fn close_active_tab(&mut self) -> Result<Tab, TabError> {
        self.close_tab(self.active)
    }
}

impl<'a> IntoIterator for &'a TabManager {
    type Item = &'a Tab;
    type IntoIter = std::slice::Iter<'a, Tab>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Create a dummy `Tab` for testing.
    ///
    /// Uses disconnected channels that will fail on send/recv, which is fine
    /// for testing the `TabManager` data model.
    fn dummy_tab(id: TabId, title: &str) -> Tab {
        let (mut pane, _input_rx) =
            crate::gui::app_impl::window_bench::detached_pane(PaneId::first());
        title.clone_into(&mut pane.title);

        Tab::new(id, pane)
    }

    #[test]
    fn new_tab_has_no_group() {
        assert_eq!(dummy_tab(TabId(0), "Tab 1").group, None);
    }

    #[test]
    fn new_manager_has_one_tab() {
        let tab = dummy_tab(TabId(0), "Tab 1");
        let mgr = TabManager::new(tab);

        assert_eq!(mgr.tab_count(), 1);
        assert_eq!(mgr.active_index(), 0);
        assert_eq!(mgr.active_tab().active_pane().unwrap().title, "Tab 1");
    }

    /// Helper: build a tab with an optional custom name and a pane (OSC)
    /// title, then resolve `display_name` under `policy` with the default
    /// `": "` separator.
    fn name_under(custom: Option<&str>, osc: &str, policy: TabTitlePolicy) -> String {
        let mut tab = dummy_tab(TabId(0), osc);
        tab.custom_name = custom.map(str::to_owned);
        tab.display_name(policy, ": ").into_owned()
    }

    #[test]
    fn new_tab_broadcast_input_defaults_to_false() {
        let tab = dummy_tab(TabId(0), "Tab 1");
        assert!(!tab.broadcast_input);
    }

    #[test]
    fn toggle_broadcast_flips_flag_and_returns_new_state() {
        let mut tab = dummy_tab(TabId(0), "Tab 1");
        assert!(!tab.broadcast_input);

        assert!(tab.toggle_broadcast());
        assert!(tab.broadcast_input);

        assert!(!tab.toggle_broadcast());
        assert!(!tab.broadcast_input);
    }

    /// A tab of two panes, the first active, and both ids.
    fn two_pane_tab() -> (Tab, PaneId, PaneId) {
        let mut tab = dummy_tab(TabId(0), "Tab 1");
        let first = tab.active_pane;
        let second = crate::gui::panes::PaneIdGenerator::new(100).next_id();
        let (pane, _input_rx) = crate::gui::app_impl::window_bench::detached_pane(second);
        tab.pane_tree
            .split_with_id(first, crate::gui::panes::SplitDirection::Horizontal, pane)
            .expect("the split succeeds");
        tab.active_pane = first;
        (tab, first, second)
    }

    #[test]
    fn toggle_zoom_zooms_the_active_pane_then_unzooms_it() {
        let (mut tab, first, _second) = two_pane_tab();

        tab.toggle_zoom();
        assert_eq!(tab.zoomed_pane, Some(first));

        tab.toggle_zoom();
        assert_eq!(tab.zoomed_pane, None);
    }

    #[test]
    fn toggle_zoom_moves_a_zoom_left_on_another_pane_to_the_active_one() {
        let (mut tab, first, second) = two_pane_tab();
        tab.zoomed_pane = Some(first);
        tab.active_pane = second;

        tab.toggle_zoom();

        assert_eq!(tab.zoomed_pane, Some(second));
    }

    #[test]
    fn toggle_zoom_clears_a_zoom_on_a_lone_pane() {
        let mut tab = dummy_tab(TabId(0), "Tab 1");
        tab.zoomed_pane = Some(tab.active_pane);
        // Active differs from zoomed, which would zoom it in a split tab.
        tab.active_pane = crate::gui::panes::PaneIdGenerator::new(100).next_id();

        tab.toggle_zoom();

        assert_eq!(tab.zoomed_pane, None);
    }

    #[test]
    fn a_zoom_on_a_pane_that_is_not_in_the_tree_is_ended() {
        let (mut tab, _first, _second) = two_pane_tab();
        tab.zoomed_pane = Some(crate::gui::panes::PaneIdGenerator::new(500).next_id());

        tab.end_zoom_that_hides_nothing();

        assert_eq!(tab.zoomed_pane, None);
    }

    #[test]
    fn a_zoom_that_hides_a_pane_is_kept() {
        let (mut tab, first, _second) = two_pane_tab();
        tab.zoomed_pane = Some(first);

        tab.end_zoom_that_hides_nothing();

        assert_eq!(tab.zoomed_pane, Some(first));
    }

    #[test]
    fn display_name_defaults_to_pane_title() {
        let tab = dummy_tab(TabId(0), "PaneTitle");
        assert!(tab.custom_name.is_none());
        assert_eq!(tab.display_name(TabTitlePolicy::Prefix, ": "), "PaneTitle");
    }

    #[test]
    fn display_name_prefix_combines_custom_and_osc() {
        assert_eq!(
            name_under(Some("My Custom Tab"), "PaneTitle", TabTitlePolicy::Prefix),
            "My Custom Tab: PaneTitle"
        );
    }

    #[test]
    fn display_name_suffix_combines_osc_then_custom() {
        assert_eq!(
            name_under(Some("My Custom Tab"), "PaneTitle", TabTitlePolicy::Suffix),
            "PaneTitle: My Custom Tab"
        );
    }

    #[test]
    fn display_name_prefix_with_only_custom_returns_custom() {
        assert_eq!(
            name_under(Some("Custom"), "", TabTitlePolicy::Prefix),
            "Custom"
        );
    }

    #[test]
    fn display_name_prefix_with_only_osc_returns_osc() {
        assert_eq!(
            name_under(None, "PaneTitle", TabTitlePolicy::Prefix),
            "PaneTitle"
        );
    }

    #[test]
    fn display_name_prefix_with_neither_returns_empty() {
        assert_eq!(name_under(None, "", TabTitlePolicy::Prefix), "");
    }

    #[test]
    fn display_name_custom_wins_prefers_custom() {
        assert_eq!(
            name_under(Some("Custom"), "PaneTitle", TabTitlePolicy::CustomWins),
            "Custom"
        );
        assert_eq!(
            name_under(None, "PaneTitle", TabTitlePolicy::CustomWins),
            "PaneTitle"
        );
        assert_eq!(name_under(None, "", TabTitlePolicy::CustomWins), "");
    }

    #[test]
    fn display_name_osc_wins_prefers_osc() {
        assert_eq!(
            name_under(Some("Custom"), "PaneTitle", TabTitlePolicy::OscWins),
            "PaneTitle"
        );
        assert_eq!(
            name_under(Some("Custom"), "", TabTitlePolicy::OscWins),
            "Custom"
        );
        assert_eq!(name_under(None, "", TabTitlePolicy::OscWins), "");
    }

    #[test]
    fn osc_title_clears_custom_name_only_under_osc_wins() {
        for policy in [
            TabTitlePolicy::Prefix,
            TabTitlePolicy::Suffix,
            TabTitlePolicy::CustomWins,
        ] {
            let mut tab = dummy_tab(TabId(0), "PaneTitle");
            tab.custom_name = Some("Custom".to_owned());
            let cleared = tab.apply_osc_title_policy(policy, true);
            assert!(!cleared, "policy {policy:?} must not clear custom_name");
            assert_eq!(tab.custom_name.as_deref(), Some("Custom"));
        }

        let mut tab = dummy_tab(TabId(0), "PaneTitle");
        tab.custom_name = Some("Custom".to_owned());
        let cleared = tab.apply_osc_title_policy(TabTitlePolicy::OscWins, true);
        assert!(cleared, "OscWins must clear custom_name on a shell title");
        assert!(tab.custom_name.is_none());
    }

    #[test]
    fn osc_title_policy_noop_when_shell_did_not_set_title() {
        let mut tab = dummy_tab(TabId(0), "PaneTitle");
        tab.custom_name = Some("Custom".to_owned());
        // Even under OscWins, no shell title this frame means no clearing.
        let cleared = tab.apply_osc_title_policy(TabTitlePolicy::OscWins, false);
        assert!(!cleared);
        assert_eq!(tab.custom_name.as_deref(), Some("Custom"));
    }

    #[test]
    fn osc_title_policy_noop_when_no_custom_name() {
        let mut tab = dummy_tab(TabId(0), "PaneTitle");
        assert!(tab.custom_name.is_none());
        let cleared = tab.apply_osc_title_policy(TabTitlePolicy::OscWins, true);
        assert!(!cleared);
        assert!(tab.custom_name.is_none());
    }

    #[test]
    fn display_name_empty_custom_name_treated_as_absent() {
        // An empty custom name is treated as "no custom name"; the OSC title
        // (or empty) is used instead.
        assert_eq!(
            name_under(Some(""), "PaneTitle", TabTitlePolicy::Prefix),
            "PaneTitle"
        );
    }

    #[test]
    fn next_tab_id_increments() {
        let tab = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab);

        let id1 = mgr.next_tab_id();
        let id2 = mgr.next_tab_id();
        let id3 = mgr.next_tab_id();

        assert_eq!(id1, TabId(1));
        assert_eq!(id2, TabId(2));
        assert_eq!(id3, TabId(3));
    }

    /// Regression: a manager seeded with an initial tab whose id is not 0
    /// (as a layout restore does via `TabId::offset`) must not hand out that
    /// id again. Previously `next_id` was hard-coded to 1, so a first tab with
    /// id 5 would collide with the next spawned tab.
    #[test]
    fn new_manager_seeds_next_id_past_initial_tab_id() {
        let tab = dummy_tab(TabId(5), "Restored");
        let mut mgr = TabManager::new(tab);

        assert_eq!(mgr.next_tab_id(), TabId(6));
    }

    /// Regression: adding a tab whose id was assigned outside `next_tab_id`
    /// (layout restore assigns `TabId::offset(i)`) must advance the counter
    /// past it, so a subsequently spawned tab cannot receive a duplicate id.
    /// A duplicate id caused two tabs to match a single `renaming_tab` value
    /// and both render the rename editor (keystrokes doubled across two tabs).
    #[test]
    fn add_tab_advances_next_id_past_preassigned_ids() {
        // Mimic a 3-tab layout restore: ids 0, 1, 2 assigned by offset,
        // `next_id` still at 1 before this fix.
        let tab0 = dummy_tab(TabId(0), "Tab 0");
        let mut mgr = TabManager::new(tab0);
        mgr.add_tab(dummy_tab(TabId(1), "Tab 1"));
        mgr.add_tab(dummy_tab(TabId(2), "Tab 2"));

        // The next spawned tab must get a fresh, non-colliding id.
        let spawned = mgr.next_tab_id();
        assert_eq!(spawned, TabId(3));

        assert!(
            !mgr.iter().any(|t| t.id == spawned),
            "spawned id {spawned:?} collides with an existing tab id"
        );
    }

    /// Adding a tab with a lower id than the current counter must not rewind
    /// the counter.
    #[test]
    fn add_tab_does_not_rewind_next_id() {
        let tab0 = dummy_tab(TabId(0), "Tab 0");
        let mut mgr = TabManager::new(tab0);
        // Advance the counter well past 0.
        let _ = mgr.next_tab_id(); // 1
        let _ = mgr.next_tab_id(); // 2
        // Add a tab with a small, already-consumed-range id.
        mgr.add_tab(dummy_tab(TabId(1), "Low id"));

        assert_eq!(mgr.next_tab_id(), TabId(3));
    }

    /// Regression: an id counter at `u64::MAX` must saturate rather than
    /// overflow. Overflowing `next_id` would panic in debug and wrap to a low,
    /// already-issued id in release. This is physically unreachable in practice
    /// (it needs `u64::MAX` live tabs) but `TabId::offset` is public, so a
    /// hand-crafted layout could seed the counter near the ceiling.
    #[test]
    fn next_tab_id_saturates_at_u64_max() {
        let tab = dummy_tab(TabId(u64::MAX), "Ceiling");
        let mut mgr = TabManager::new(tab);

        // `new` seeds `next_id` via saturating_add, so it stays at u64::MAX
        // rather than wrapping to 0.
        assert_eq!(mgr.next_tab_id(), TabId(u64::MAX));
        // Further allocations must not wrap/panic; they stay pinned at the max.
        assert_eq!(mgr.next_tab_id(), TabId(u64::MAX));
    }

    #[test]
    fn add_tab_switches_to_new() {
        let tab1 = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab1);

        let tab2 = dummy_tab(TabId(1), "Tab 2");
        mgr.add_tab(tab2);

        assert_eq!(mgr.tab_count(), 2);
        assert_eq!(mgr.active_index(), 1);
        assert_eq!(mgr.active_tab().active_pane().unwrap().title, "Tab 2");
    }

    #[test]
    fn close_tab_removes_and_adjusts_active() {
        let tab1 = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "Tab 2");
        let tab3 = dummy_tab(TabId(2), "Tab 3");
        mgr.add_tab(tab2);
        mgr.add_tab(tab3);
        // active = 2 (Tab 3)

        // Close Tab 3 (active, last).
        let removed = mgr.close_tab(2).unwrap();
        assert_eq!(removed.active_pane().unwrap().title, "Tab 3");
        assert_eq!(mgr.tab_count(), 2);
        assert_eq!(mgr.active_index(), 1); // moved to new last
        assert_eq!(mgr.active_tab().active_pane().unwrap().title, "Tab 2");
    }

    #[test]
    fn close_tab_before_active_shifts_left() {
        let tab1 = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "Tab 2");
        let tab3 = dummy_tab(TabId(2), "Tab 3");
        mgr.add_tab(tab2);
        mgr.add_tab(tab3);
        // active = 2 (Tab 3)

        // Close Tab 1 (before active).
        mgr.close_tab(0).unwrap();
        assert_eq!(mgr.tab_count(), 2);
        assert_eq!(mgr.active_index(), 1); // shifted left
        assert_eq!(mgr.active_tab().active_pane().unwrap().title, "Tab 3");
    }

    #[test]
    fn close_tab_at_active_selects_successor() {
        let tab1 = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "Tab 2");
        let tab3 = dummy_tab(TabId(2), "Tab 3");
        mgr.add_tab(tab2);
        mgr.add_tab(tab3);

        // Switch to Tab 2 (index 1) and close it.
        mgr.switch_to(1).unwrap();
        assert_eq!(mgr.active_tab().active_pane().unwrap().title, "Tab 2");

        mgr.close_tab(1).unwrap();
        assert_eq!(mgr.tab_count(), 2);
        assert_eq!(mgr.active_index(), 1); // successor (Tab 3 slid into slot 1)
        assert_eq!(mgr.active_tab().active_pane().unwrap().title, "Tab 3");
    }

    #[test]
    fn close_last_remaining_tab_fails() {
        let tab = dummy_tab(TabId(0), "Only tab");
        let mut mgr = TabManager::new(tab);

        let err = mgr.close_tab(0).unwrap_err();
        assert!(matches!(err, TabError::CannotCloseLastTab));
    }

    #[test]
    fn close_out_of_bounds_fails() {
        let tab = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab);

        let err = mgr.close_tab(5).unwrap_err();
        assert!(matches!(
            err,
            TabError::IndexOutOfBounds { index: 5, count: 1 }
        ));
    }

    #[test]
    fn switch_to_valid_index() {
        let tab1 = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "Tab 2");
        mgr.add_tab(tab2);

        mgr.switch_to(0).unwrap();
        assert_eq!(mgr.active_index(), 0);
        assert_eq!(mgr.active_tab().active_pane().unwrap().title, "Tab 1");
    }

    #[test]
    fn switch_to_out_of_bounds_fails() {
        let tab = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab);

        let err = mgr.switch_to(3).unwrap_err();
        assert!(matches!(
            err,
            TabError::IndexOutOfBounds { index: 3, count: 1 }
        ));
    }

    #[test]
    fn next_tab_wraps_around() {
        let tab1 = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "Tab 2");
        let tab3 = dummy_tab(TabId(2), "Tab 3");
        mgr.add_tab(tab2);
        mgr.add_tab(tab3);
        // active = 2

        mgr.next_tab();
        assert_eq!(mgr.active_index(), 0); // wrapped

        mgr.next_tab();
        assert_eq!(mgr.active_index(), 1);
    }

    #[test]
    fn prev_tab_wraps_around() {
        let tab1 = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "Tab 2");
        let tab3 = dummy_tab(TabId(2), "Tab 3");
        mgr.add_tab(tab2);
        mgr.add_tab(tab3);

        mgr.switch_to(0).unwrap();
        mgr.prev_tab();
        assert_eq!(mgr.active_index(), 2); // wrapped to last
    }

    #[test]
    fn move_tab_forward() {
        let tab1 = dummy_tab(TabId(0), "A");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "B");
        let tab3 = dummy_tab(TabId(2), "C");
        mgr.add_tab(tab2);
        mgr.add_tab(tab3);
        // [A, B, C], active=2 (C)

        // Move A from 0 to 2.
        mgr.move_tab(0, 2).unwrap();
        let titles: Vec<&str> = mgr
            .iter()
            .map(|t| t.active_pane().unwrap().title.as_str())
            .collect();
        assert_eq!(titles, vec!["B", "C", "A"]);
        // C was at active=2, tab moved right past it → active shifts left.
        assert_eq!(mgr.active_index(), 1);
    }

    #[test]
    fn move_tab_backward() {
        let tab1 = dummy_tab(TabId(0), "A");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "B");
        let tab3 = dummy_tab(TabId(2), "C");
        mgr.add_tab(tab2);
        mgr.add_tab(tab3);

        // Switch to A (index 0).
        mgr.switch_to(0).unwrap();
        // [A, B, C], active=0 (A)

        // Move C from 2 to 0.
        mgr.move_tab(2, 0).unwrap();
        let titles: Vec<&str> = mgr
            .iter()
            .map(|t| t.active_pane().unwrap().title.as_str())
            .collect();
        assert_eq!(titles, vec!["C", "A", "B"]);
        // A was at active=0, tab moved left past it → active shifts right.
        assert_eq!(mgr.active_index(), 1);
    }

    #[test]
    fn move_active_tab() {
        let tab1 = dummy_tab(TabId(0), "A");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "B");
        let tab3 = dummy_tab(TabId(2), "C");
        mgr.add_tab(tab2);
        mgr.add_tab(tab3);

        // Switch to B (index 1) and move it to 0.
        mgr.switch_to(1).unwrap();
        mgr.move_tab(1, 0).unwrap();
        let titles: Vec<&str> = mgr
            .iter()
            .map(|t| t.active_pane().unwrap().title.as_str())
            .collect();
        assert_eq!(titles, vec!["B", "A", "C"]);
        assert_eq!(mgr.active_index(), 0); // followed the moved tab
    }

    #[test]
    fn move_tab_out_of_bounds_fails() {
        let tab = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab);

        let err = mgr.move_tab(0, 5).unwrap_err();
        assert!(matches!(err, TabError::IndexOutOfBounds { index: 5, .. }));

        let err = mgr.move_tab(5, 0).unwrap_err();
        assert!(matches!(err, TabError::IndexOutOfBounds { index: 5, .. }));
    }

    #[test]
    fn move_tab_to_self_fails() {
        let tab1 = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "Tab 2");
        mgr.add_tab(tab2);

        let err = mgr.move_tab(1, 1).unwrap_err();
        assert!(matches!(err, TabError::MoveToSelf { index: 1 }));
    }

    #[test]
    fn move_active_left_at_start_is_noop() {
        let tab1 = dummy_tab(TabId(0), "A");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "B");
        mgr.add_tab(tab2);

        mgr.switch_to(0).unwrap();
        mgr.move_active_left(); // already leftmost

        assert_eq!(mgr.active_index(), 0);
        let titles: Vec<&str> = mgr
            .iter()
            .map(|t| t.active_pane().unwrap().title.as_str())
            .collect();
        assert_eq!(titles, vec!["A", "B"]);
    }

    #[test]
    fn move_active_left_swaps() {
        let tab1 = dummy_tab(TabId(0), "A");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "B");
        mgr.add_tab(tab2);
        // active = 1 (B)

        mgr.move_active_left();
        assert_eq!(mgr.active_index(), 0);
        let titles: Vec<&str> = mgr
            .iter()
            .map(|t| t.active_pane().unwrap().title.as_str())
            .collect();
        assert_eq!(titles, vec!["B", "A"]);
    }

    #[test]
    fn move_active_right_at_end_is_noop() {
        let tab1 = dummy_tab(TabId(0), "A");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "B");
        mgr.add_tab(tab2);
        // active = 1 (B, last)

        mgr.move_active_right(); // already rightmost

        assert_eq!(mgr.active_index(), 1);
        let titles: Vec<&str> = mgr
            .iter()
            .map(|t| t.active_pane().unwrap().title.as_str())
            .collect();
        assert_eq!(titles, vec!["A", "B"]);
    }

    #[test]
    fn move_active_right_swaps() {
        let tab1 = dummy_tab(TabId(0), "A");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "B");
        mgr.add_tab(tab2);

        mgr.switch_to(0).unwrap();
        mgr.move_active_right();
        assert_eq!(mgr.active_index(), 1);
        let titles: Vec<&str> = mgr
            .iter()
            .map(|t| t.active_pane().unwrap().title.as_str())
            .collect();
        assert_eq!(titles, vec!["B", "A"]);
    }

    #[test]
    fn iter_returns_all_tabs_in_order() {
        let tab1 = dummy_tab(TabId(0), "X");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "Y");
        let tab3 = dummy_tab(TabId(2), "Z");
        mgr.add_tab(tab2);
        mgr.add_tab(tab3);

        let titles: Vec<&str> = mgr
            .iter()
            .map(|t| t.active_pane().unwrap().title.as_str())
            .collect();
        assert_eq!(titles, vec!["X", "Y", "Z"]);
    }

    #[test]
    fn active_tab_mut_allows_mutation() {
        let tab = dummy_tab(TabId(0), "Original");
        let mut mgr = TabManager::new(tab);

        mgr.active_tab_mut().active_pane_mut().unwrap().title = "Modified".to_owned();
        assert_eq!(mgr.active_tab().active_pane().unwrap().title, "Modified");
    }

    #[test]
    fn tab_id_equality() {
        assert_eq!(TabId(42), TabId(42));
        assert_ne!(TabId(1), TabId(2));
    }

    #[test]
    fn close_middle_tab_while_active_is_first() {
        let tab1 = dummy_tab(TabId(0), "A");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "B");
        let tab3 = dummy_tab(TabId(2), "C");
        mgr.add_tab(tab2);
        mgr.add_tab(tab3);

        // Switch to first tab.
        mgr.switch_to(0).unwrap();
        assert_eq!(mgr.active_index(), 0);

        // Close middle tab (index 1) — active (0) is before it, no shift.
        mgr.close_tab(1).unwrap();
        assert_eq!(mgr.active_index(), 0);
        assert_eq!(mgr.active_tab().active_pane().unwrap().title, "A");
        assert_eq!(mgr.tab_count(), 2);
    }

    #[test]
    fn single_tab_next_prev_stays() {
        let tab = dummy_tab(TabId(0), "Only");
        let mut mgr = TabManager::new(tab);

        mgr.next_tab();
        assert_eq!(mgr.active_index(), 0);

        mgr.prev_tab();
        assert_eq!(mgr.active_index(), 0);
    }

    #[test]
    fn tab_debug_includes_id_and_active_pane() {
        let tab = dummy_tab(TabId(42), "Debug test");
        let debug = format!("{tab:?}");
        assert!(debug.contains("42"), "Debug output should contain TabId");
        assert!(
            debug.contains("active_pane"),
            "Debug output should contain active_pane field"
        );
    }

    #[test]
    fn tab_error_display_messages() {
        let e1 = TabError::IndexOutOfBounds { index: 5, count: 3 };
        assert!(e1.to_string().contains('5'));
        assert!(e1.to_string().contains('3'));

        let e2 = TabError::CannotCloseLastTab;
        assert!(e2.to_string().contains("last tab"));

        let e3 = TabError::MoveToSelf { index: 2 };
        assert!(e3.to_string().contains('2'));
    }

    // ── Per-tab ViewState isolation ────────────────────────────────

    #[test]
    fn view_state_isolated_across_tab_switch() {
        let tab1 = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "Tab 2");
        mgr.add_tab(tab2);

        // Modify Tab 2's scroll offset.
        mgr.active_tab_mut()
            .active_pane_mut()
            .unwrap()
            .view_state
            .scroll_offset = 42;

        // Switch to Tab 1 — its scroll offset should still be 0 (default).
        mgr.switch_to(0).unwrap();
        assert_eq!(
            mgr.active_tab()
                .active_pane()
                .unwrap()
                .view_state
                .scroll_offset,
            0
        );

        // Switch back to Tab 2 — its scroll offset should still be 42.
        mgr.switch_to(1).unwrap();
        assert_eq!(
            mgr.active_tab()
                .active_pane()
                .unwrap()
                .view_state
                .scroll_offset,
            42
        );
    }

    #[test]
    fn view_state_preserved_after_close() {
        let tab1 = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "Tab 2");
        let tab3 = dummy_tab(TabId(2), "Tab 3");
        mgr.add_tab(tab2);
        mgr.add_tab(tab3);

        // Set distinct scroll offsets.
        mgr.switch_to(0).unwrap();
        mgr.active_tab_mut()
            .active_pane_mut()
            .unwrap()
            .view_state
            .scroll_offset = 10;
        mgr.switch_to(1).unwrap();
        mgr.active_tab_mut()
            .active_pane_mut()
            .unwrap()
            .view_state
            .scroll_offset = 20;
        mgr.switch_to(2).unwrap();
        mgr.active_tab_mut()
            .active_pane_mut()
            .unwrap()
            .view_state
            .scroll_offset = 30;

        // Close Tab 2 (index 1) — Tab 1 and Tab 3 should keep their offsets.
        mgr.close_tab(1).unwrap();
        // After close, Tab 3 slid to index 1 and is still active.
        assert_eq!(
            mgr.active_tab()
                .active_pane()
                .unwrap()
                .view_state
                .scroll_offset,
            30
        );
        mgr.switch_to(0).unwrap();
        assert_eq!(
            mgr.active_tab()
                .active_pane()
                .unwrap()
                .view_state
                .scroll_offset,
            10
        );
    }

    #[test]
    fn view_state_preserved_after_move() {
        let tab1 = dummy_tab(TabId(0), "A");
        let mut mgr = TabManager::new(tab1);
        let tab2 = dummy_tab(TabId(1), "B");
        let tab3 = dummy_tab(TabId(2), "C");
        mgr.add_tab(tab2);
        mgr.add_tab(tab3);

        // Set distinct scroll offsets.
        mgr.switch_to(0).unwrap();
        mgr.active_tab_mut()
            .active_pane_mut()
            .unwrap()
            .view_state
            .scroll_offset = 100;
        mgr.switch_to(1).unwrap();
        mgr.active_tab_mut()
            .active_pane_mut()
            .unwrap()
            .view_state
            .scroll_offset = 200;
        mgr.switch_to(2).unwrap();
        mgr.active_tab_mut()
            .active_pane_mut()
            .unwrap()
            .view_state
            .scroll_offset = 300;

        // Move C (index 2) to index 0.  Order becomes [C, A, B].
        mgr.move_tab(2, 0).unwrap();

        // Verify each tab still has its own scroll offset.
        mgr.switch_to(0).unwrap();
        assert_eq!(mgr.active_tab().active_pane().unwrap().title, "C");
        assert_eq!(
            mgr.active_tab()
                .active_pane()
                .unwrap()
                .view_state
                .scroll_offset,
            300
        );

        mgr.switch_to(1).unwrap();
        assert_eq!(mgr.active_tab().active_pane().unwrap().title, "A");
        assert_eq!(
            mgr.active_tab()
                .active_pane()
                .unwrap()
                .view_state
                .scroll_offset,
            100
        );

        mgr.switch_to(2).unwrap();
        assert_eq!(mgr.active_tab().active_pane().unwrap().title, "B");
        assert_eq!(
            mgr.active_tab()
                .active_pane()
                .unwrap()
                .view_state
                .scroll_offset,
            200
        );
    }

    #[test]
    fn new_tab_starts_with_default_view_state() {
        let tab1 = dummy_tab(TabId(0), "Tab 1");
        let mut mgr = TabManager::new(tab1);

        // Modify Tab 1's view state.
        mgr.active_tab_mut()
            .active_pane_mut()
            .unwrap()
            .view_state
            .scroll_offset = 999;

        // Add a new tab — it should have a fresh ViewState.
        let tab2 = dummy_tab(TabId(1), "Tab 2");
        mgr.add_tab(tab2);
        assert_eq!(
            mgr.active_tab()
                .active_pane()
                .unwrap()
                .view_state
                .scroll_offset,
            0
        );
    }

    mod group_invariants {
        use super::*;
        use crate::gui::tab_groups::test_support::assert_invariants;
        use crate::gui::tab_groups::{RestoredGroup, TabGroupId};
        use freminal_common::tab_group::GroupCollapse;
        use freminal_common::tab_group::TabGroupColor;
        use proptest::prelude::*;
        use proptest::test_runner::{Config, RngAlgorithm, RngSeed};

        /// The most tabs a sequence keeps open, so a case stays small.
        const MAX_TABS: usize = 10;

        /// The fixed seed of the generator, so a failure reproduces.
        const SEED: u64 = 0x5eed_cafe;

        /// How many operations `apply` chooses from.
        const OPERATIONS: usize = 19;

        /// A group chosen by `pick`: an existing one, or one that does not exist.
        fn pick_group(mgr: &TabManager, pick: usize) -> TabGroupId {
            let groups = mgr.groups();
            groups
                .get(pick % (groups.len() + 1))
                .map_or(TabGroupId::from_raw(u64::MAX), |g| g.id)
        }

        /// Apply one operation chosen by `op`. Errors are expected and ignored:
        /// the invariants must hold whether or not the operation succeeds.
        fn apply(mgr: &mut TabManager, op: usize, a: usize, b: usize) {
            let count = mgr.tab_count();
            match op {
                0 if count < MAX_TABS => {
                    let id = mgr.next_tab_id();
                    mgr.add_tab(dummy_tab(id, "added"));
                }
                1 => drop(mgr.close_tab(a % (count + 1))),
                2 => drop(mgr.switch_to(a % (count + 1))),
                3 => mgr.next_tab(),
                4 => mgr.prev_tab(),
                5 => drop(mgr.move_tab(a % (count + 1), b % (count + 1))),
                6 => drop(mgr.move_active_left()),
                7 => drop(mgr.move_active_right()),
                8 => drop(mgr.create_group_from_tab(a % (count + 1))),
                9 => {
                    let group = pick_group(mgr, b);
                    drop(mgr.add_tab_to_group(a % (count + 1), group));
                }
                10 => drop(mgr.remove_tab_from_group(a % (count + 1))),
                11 => {
                    let group = pick_group(mgr, a);
                    drop(mgr.ungroup(group));
                }
                12 => {
                    let group = pick_group(mgr, a);
                    let state = if b.is_multiple_of(2) {
                        GroupCollapse::Collapsed
                    } else {
                        GroupCollapse::Expanded
                    };
                    drop(mgr.set_group_collapse(group, state));
                }
                13 => {
                    let group = pick_group(mgr, a);
                    drop(mgr.toggle_group_collapse(group));
                }
                14 if count < MAX_TABS => {
                    let group = pick_group(mgr, a);
                    let id = mgr.next_tab_id();
                    drop(mgr.add_tab_to_group_end(dummy_tab(id, "grouped"), group));
                }
                15 => {
                    let group = pick_group(mgr, a);
                    drop(mgr.set_group_name(group, Some(format!(" name {b} "))));
                    drop(
                        mgr.set_group_color(
                            group,
                            TabGroupColor::ALL[b % TabGroupColor::ALL.len()],
                        ),
                    );
                }
                16 => {
                    let group = pick_group(mgr, a);
                    let active = mgr.active_tab().id;
                    let before = group_ids(mgr, group);
                    drop(mgr.move_group(group, b % (count + 1)));
                    assert_eq!(
                        group_ids(mgr, group),
                        before,
                        "the block keeps its tabs in order"
                    );
                    assert_eq!(mgr.active_tab().id, active, "the active tab is unchanged");
                }
                17 => {
                    // A range that may be valid, empty, overlap a group or run
                    // past the last tab, with any colour and collapse state.
                    let start = a % (count + 2);
                    let end = start + b % 4;
                    let collapse = if (a + b).is_multiple_of(2) {
                        GroupCollapse::Collapsed
                    } else {
                        GroupCollapse::Expanded
                    };
                    drop(mgr.restore_group(RestoredGroup {
                        tabs: start..end,
                        name: (b.is_multiple_of(3)).then(|| format!("g{a}")),
                        color: TabGroupColor::ALL[b % TabGroupColor::ALL.len()],
                        collapse,
                    }));
                }
                18 => {
                    // A switch that leaves a collapsed group collapsed, then
                    // the switch back that the frame drain makes: the active
                    // tab must be shown again afterwards.
                    let previous = mgr.active_index();
                    drop(mgr.switch_to_without_reveal(a % (count + 1)));
                    drop(mgr.switch_to_without_reveal(previous));
                }
                _ => {}
            }
        }

        /// The ids of group `group`'s tabs, in order.
        fn group_ids(mgr: &TabManager, group: TabGroupId) -> Vec<TabId> {
            mgr.iter()
                .filter(|tab| tab.group == Some(group))
                .map(|tab| tab.id)
                .collect()
        }

        proptest! {
            #![proptest_config(Config {
                cases: 500,
                rng_algorithm: RngAlgorithm::ChaCha,
                rng_seed: RngSeed::Fixed(SEED),
                failure_persistence: None,
                ..Config::default()
            })]

            /// Whatever the user does, groups stay contiguous and non-empty,
            /// no tab names a missing group, the active tab is shown, and ids
            /// stay unique.
            #[test]
            fn invariants_hold_after_every_operation(
                steps in proptest::collection::vec(
                    (0..OPERATIONS, 0usize..17, 0usize..17),
                    40,
                ),
            ) {
                let mut mgr = TabManager::new(dummy_tab(TabId(0), "t0"));
                for _ in 0..3 {
                    let id = mgr.next_tab_id();
                    mgr.add_tab(dummy_tab(id, "t"));
                }
                mgr.switch_to(0).unwrap();
                for (op, a, b) in steps {
                    apply(&mut mgr, op, a, b);
                    assert_invariants(&mgr);
                }
            }
        }
    }
}
