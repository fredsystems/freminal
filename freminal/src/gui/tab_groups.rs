// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tab groups.
//!
//! A tab group is a named, coloured run of contiguous tabs in one window.
//! Collapsing a group hides its tabs behind a single chip in the tab bar.
//!
//! This module holds the group model, the pure decision helpers that work on
//! a window's group membership (one `Option<TabGroupId>` per tab, in tab
//! order), and the group operations of [`TabManager`].
//!
//! `TabManager` keeps these invariants after every operation:
//!
//! - every group's tabs are contiguous;
//! - no group is empty;
//! - no tab names a group that does not exist;
//! - the active tab is not in a collapsed group;
//! - group ids are unique.

use std::num::NonZeroU64;
use std::ops::Range;

use freminal_common::tab_group::{GroupCollapse, TabGroupColor};

use super::tabs::{RejectedTab, Tab, TabError, TabManager};

/// A unique, monotonically increasing identifier for each tab group.
///
/// Like [`super::tabs::TabId`], it identifies a group across reorders and
/// closes without relying on positions, which shift as tabs move.
///
/// The id is stored as its raw value plus one in a [`NonZeroU64`], so
/// `Option<TabGroupId>` is the size of a `u64`: every tab carries one in the
/// tab-bar sample that is compared each frame. [`TabGroupId::raw`] returns the
/// original value, and the first id is 0.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabGroupId(NonZeroU64);

impl std::fmt::Debug for TabGroupId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("TabGroupId").field(&self.raw()).finish()
    }
}

impl TabGroupId {
    /// The initial `TabGroupId`, used for the first group (id 0).
    #[must_use]
    pub const fn first() -> Self {
        Self::from_raw(0)
    }

    /// Create a `TabGroupId` from a raw counter value.
    ///
    /// Used by the tab manager to allocate ids from its own counter. The
    /// stored value is `n + 1`, saturating: `u64::MAX` is stored as itself, so
    /// it shares an id with `u64::MAX - 1`. A counter cannot reach either.
    #[must_use]
    pub(super) const fn from_raw(n: u64) -> Self {
        match NonZeroU64::new(n.saturating_add(1)) {
            Some(stored) => Self(stored),
            None => Self(NonZeroU64::MIN),
        }
    }

    /// Return the raw numeric value of this `TabGroupId`.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0.get() - 1
    }
}

/// A named, coloured run of contiguous tabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabGroup {
    /// Unique identifier for this group.
    pub id: TabGroupId,

    /// The group's name, shown on its chip.  `None` for an unnamed group.
    pub name: Option<String>,

    /// The group's colour.
    pub color: TabGroupColor,

    /// Whether the group's tabs are shown or hidden.
    pub collapse: GroupCollapse,
}

impl TabGroup {
    /// Create an unnamed, expanded group.
    #[must_use]
    pub const fn new(id: TabGroupId, color: TabGroupColor) -> Self {
        Self {
            id,
            name: None,
            color,
            collapse: GroupCollapse::Expanded,
        }
    }
}

/// A group to rebuild over a run of tabs that are already open, as when a
/// saved layout is applied.
#[derive(Debug, Clone)]
pub struct RestoredGroup {
    /// The tabs the group holds, by index.
    pub tabs: Range<usize>,

    /// The group's name.
    pub name: Option<String>,

    /// The group's colour.
    pub color: TabGroupColor,

    /// Whether the group is wanted collapsed. The active tab is never hidden:
    /// a group that holds it stays expanded.
    pub collapse: GroupCollapse,
}

/// Which way the keyboard moves the active tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepDirection {
    /// Towards the first tab.
    Left,
    /// Towards the last tab.
    Right,
}

/// What moving a tab one step with the keyboard does, given its groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardStep {
    /// There is nothing to do: the tab is at the end of the strip.
    Unchanged,
    /// The tab swaps places with its neighbour.
    Swap,
    /// The tab stays where it is and joins its neighbour's group.
    Join(TabGroupId),
    /// The tab stays where it is and leaves its own group.
    Leave,
    /// The tab, alone in its group, moves to index `to`, past a whole
    /// neighbouring group.
    JumpPast {
        /// The index the tab ends up at.
        to: usize,
    },
}

/// What [`TabManager::move_active_left`] or [`TabManager::move_active_right`]
/// did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabMove {
    /// The tab changed position.
    Moved,
    /// The tab joined a neighbouring group and kept its position.
    Joined,
    /// The tab left its group and kept its position.
    Left,
    /// Nothing changed.
    Unchanged,
}

/// Whether every group's tabs form one unbroken run in `members`.
#[must_use]
pub fn is_contiguous(members: &[Option<TabGroupId>]) -> bool {
    let mut finished: Vec<TabGroupId> = Vec::new();
    let mut current: Option<TabGroupId> = None;
    for &member in members {
        if member == current {
            continue;
        }
        if let Some(previous) = current {
            finished.push(previous);
        }
        if let Some(id) = member
            && finished.contains(&id)
        {
            return false;
        }
        current = member;
    }
    true
}

/// The group a dragged tab belongs to after it is dropped between `left` and
/// `right`, the groups of its new neighbours.
///
/// Dropped inside a group (both neighbours in the same group), the tab joins
/// it. Otherwise it keeps `own` if a neighbour is in that group, and is
/// ungrouped if not.
#[must_use]
pub fn drop_membership(
    left: Option<TabGroupId>,
    right: Option<TabGroupId>,
    own: Option<TabGroupId>,
) -> Option<TabGroupId> {
    match (left, right) {
        (Some(l), Some(r)) if l == r => Some(l),
        _ if own.is_some() && (own == left || own == right) => own,
        _ => None,
    }
}

/// The group the tab at `from` belongs to after it is moved to index `to`,
/// given `group_at`, the group of the tab at each index before the move.
///
/// This is the one rule a move applies and a drag previews: the tab's new
/// neighbours are the tabs at `to - 1` and `to` of the list without it, and
/// [`drop_membership`] decides from them. An index with no tab counts as
/// ungrouped.
#[must_use]
pub fn membership_after_move(
    group_at: impl Fn(usize) -> Option<TabGroupId>,
    from: usize,
    to: usize,
) -> Option<TabGroupId> {
    // Index `i` of the list with the moved tab taken out.
    let without = |i: usize| group_at(if i < from { i } else { i + 1 });
    let left = to.checked_sub(1).and_then(without);
    drop_membership(left, without(to), group_at(from))
}

/// Where a block of tabs lands when it is put at position `at` of `others`,
/// the groups of the tabs that are not in the block, in order.
///
/// `at` counts the tabs before the block. A position between two tabs of one
/// group would split it, so it snaps to the nearer end of that group's run; a
/// position equally far from both ends goes to the start. Any other position,
/// at a group's edge, between ungrouped tabs, or at either end of the list,
/// is kept. A position past the end counts as the end.
#[must_use]
pub fn snap_to_group_boundary(others: &[Option<TabGroupId>], at: usize) -> usize {
    let at = at.min(others.len());
    let (Some(Some(before)), Some(after)) = (
        at.checked_sub(1).and_then(|i| others.get(i)).copied(),
        others.get(at).copied(),
    ) else {
        return at;
    };
    if after != Some(before) {
        return at;
    }
    let start = others[..at]
        .iter()
        .rposition(|g| *g != Some(before))
        .map_or(0, |i| i + 1);
    let end = others[at..]
        .iter()
        .position(|g| *g != Some(before))
        .map_or(others.len(), |i| at + i);
    if at - start <= end - at { start } else { end }
}

/// What moving the tab at `index` one step in `direction` does.
///
/// `members` holds the group of every tab in tab order and must be
/// contiguous.
#[must_use]
pub fn keyboard_step(
    members: &[Option<TabGroupId>],
    index: usize,
    direction: StepDirection,
) -> KeyboardStep {
    let Some(own) = members.get(index).copied() else {
        return KeyboardStep::Unchanged;
    };
    let neighbour_index = match direction {
        StepDirection::Left => index.checked_sub(1),
        StepDirection::Right => index.checked_add(1),
    };
    let Some(neighbour) = neighbour_index.and_then(|i| members.get(i).copied()) else {
        return KeyboardStep::Unchanged;
    };

    match (own, neighbour) {
        (None, None) => KeyboardStep::Swap,
        (None, Some(other)) => KeyboardStep::Join(other),
        (Some(group), neighbour) => {
            if neighbour == Some(group) {
                return KeyboardStep::Swap;
            }
            let members_in_group = members.iter().filter(|m| **m == Some(group)).count();
            if members_in_group > 1 {
                return KeyboardStep::Leave;
            }
            // Alone in its group: swap with an ungrouped neighbour, jump a
            // neighbouring group's whole run.
            neighbour.map_or(KeyboardStep::Swap, |other| {
                let edge = match direction {
                    StepDirection::Left => members.iter().position(|m| *m == Some(other)),
                    StepDirection::Right => members.iter().rposition(|m| *m == Some(other)),
                };
                KeyboardStep::JumpPast {
                    to: edge.unwrap_or(index),
                }
            })
        }
    }
}

impl TabManager {
    /// All groups in this window, in creation order.
    #[must_use]
    pub fn groups(&self) -> &[TabGroup] {
        &self.groups
    }

    /// The group with the given id, if it exists.
    #[must_use]
    pub fn group(&self, id: TabGroupId) -> Option<&TabGroup> {
        self.groups.iter().find(|g| g.id == id)
    }

    /// The range of tab indices holding the group's tabs.
    ///
    /// `None` if the group has no tabs.
    #[must_use]
    pub fn group_tab_indices(&self, id: TabGroupId) -> Option<Range<usize>> {
        let start = self.tabs.iter().position(|t| t.group() == Some(id))?;
        let last = self.tabs.iter().rposition(|t| t.group() == Some(id))?;
        Some(start..last + 1)
    }

    /// Put the tab at `index` in a new group, which is returned.
    ///
    /// A tab that is in a group leaves it first. The new group is expanded,
    /// unnamed, and takes the colour the window's groups use least; ties go
    /// to the earliest colour in [`TabGroupColor::ALL`].
    ///
    /// # Errors
    ///
    /// Returns `TabError::IndexOutOfBounds` if `index >= tab_count()`.
    pub fn create_group_from_tab(&mut self, index: usize) -> Result<TabGroupId, TabError> {
        self.check_index(index)?;
        let position = self.ungroup_tab(index);

        let id = TabGroupId::from_raw(self.next_group_id);
        self.next_group_id = self.next_group_id.saturating_add(1);
        let color = self.least_used_color();
        self.groups.push(TabGroup::new(id, color));
        self.tabs[position].set_group_unchecked(Some(id));
        Ok(id)
    }

    /// Put the tabs in `group.tabs` in a new group, which is returned.
    ///
    /// The id is fresh, so it cannot collide with a group the window already
    /// has. The name is trimmed and an empty name is none, as in
    /// [`TabManager::set_group_name`]. A group that is wanted collapsed
    /// starts expanded if it holds the active tab, so the active tab is
    /// never hidden; set the active tab before restoring groups.
    ///
    /// # Errors
    ///
    /// Returns `TabError::InvalidGroupRange` if the range is empty, runs past
    /// the last tab, or holds a tab that is already in a group. Nothing
    /// changes then.
    pub fn restore_group(&mut self, group: RestoredGroup) -> Result<TabGroupId, TabError> {
        let RestoredGroup {
            tabs,
            name,
            color,
            collapse,
        } = group;
        let invalid = TabError::InvalidGroupRange {
            start: tabs.start,
            end: tabs.end,
            count: self.tabs.len(),
        };
        let Some(members) = self.tabs.get(tabs.clone()).filter(|m| !m.is_empty()) else {
            return Err(invalid);
        };
        if members.iter().any(|t| t.group().is_some()) {
            return Err(invalid);
        }

        let id = TabGroupId::from_raw(self.next_group_id);
        self.next_group_id = self.next_group_id.saturating_add(1);
        let holds_active = tabs.contains(&self.active);
        let collapse = if holds_active {
            GroupCollapse::Expanded
        } else {
            collapse
        };
        let mut restored = TabGroup::new(id, color);
        restored.name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
        restored.collapse = collapse;
        self.groups.push(restored);
        for tab in &mut self.tabs[tabs] {
            tab.set_group_unchecked(Some(id));
        }
        Ok(id)
    }

    /// Move the tab at `index` to the end of group `id` and put it in the group.
    ///
    /// A tab leaves the group it was in, and a group that empties is deleted.
    /// A collapsed target group expands. A tab already in the group stays put.
    ///
    /// # Errors
    ///
    /// Returns `TabError::IndexOutOfBounds` if `index >= tab_count()`, and
    /// `TabError::UnknownGroup` if there is no group `id`.
    pub fn add_tab_to_group(&mut self, index: usize, id: TabGroupId) -> Result<(), TabError> {
        self.check_index(index)?;
        let run = self.run_of(id)?;
        if self.tabs[index].group() == Some(id) {
            return Ok(());
        }

        let to = if index < run.start {
            run.end - 1
        } else {
            run.end
        };
        self.relocate(index, to);
        self.tabs[to].set_group_unchecked(Some(id));
        self.prune_empty_groups();
        self.expand_group(id);
        Ok(())
    }

    /// Take the tab at `index` out of its group.
    ///
    /// A tab at either edge of its group's run stays where it is. A tab in the
    /// middle moves to just after the run, so the group stays contiguous. A
    /// group that empties is deleted. A tab in no group is left alone.
    ///
    /// # Errors
    ///
    /// Returns `TabError::IndexOutOfBounds` if `index >= tab_count()`.
    pub fn remove_tab_from_group(&mut self, index: usize) -> Result<(), TabError> {
        self.check_index(index)?;
        self.ungroup_tab(index);
        Ok(())
    }

    /// Dissolve group `id`: its tabs stay where they are and are ungrouped.
    ///
    /// # Errors
    ///
    /// Returns `TabError::UnknownGroup` if there is no group `id`.
    pub fn ungroup(&mut self, id: TabGroupId) -> Result<(), TabError> {
        if self.group(id).is_none() {
            return Err(TabError::UnknownGroup(id));
        }
        for tab in &mut self.tabs {
            if tab.group() == Some(id) {
                tab.set_group_unchecked(None);
            }
        }
        self.groups.retain(|g| g.id != id);
        Ok(())
    }

    /// Name group `id`. The name is trimmed, and an empty name clears it.
    ///
    /// # Errors
    ///
    /// Returns `TabError::UnknownGroup` if there is no group `id`.
    pub fn set_group_name(&mut self, id: TabGroupId, name: Option<String>) -> Result<(), TabError> {
        let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
        self.group_mut(id)?.name = name;
        Ok(())
    }

    /// Colour group `id`.
    ///
    /// # Errors
    ///
    /// Returns `TabError::UnknownGroup` if there is no group `id`.
    pub fn set_group_color(
        &mut self,
        id: TabGroupId,
        color: TabGroupColor,
    ) -> Result<(), TabError> {
        self.group_mut(id)?.color = color;
        Ok(())
    }

    fn group_mut(&mut self, id: TabGroupId) -> Result<&mut TabGroup, TabError> {
        self.groups
            .iter_mut()
            .find(|g| g.id == id)
            .ok_or(TabError::UnknownGroup(id))
    }

    /// Collapse or expand group `id`.
    ///
    /// Collapsing the group that holds the active tab first activates the
    /// nearest tab outside it that is shown: to the right first, then to the
    /// left. Expanding always succeeds.
    ///
    /// # Errors
    ///
    /// Returns `TabError::UnknownGroup` if there is no group `id`, and
    /// `TabError::NoTabOutsideGroup` if collapsing would leave no tab to
    /// activate. Nothing changes in either case.
    pub fn set_group_collapse(
        &mut self,
        id: TabGroupId,
        collapse: GroupCollapse,
    ) -> Result<(), TabError> {
        self.run_of(id)?;
        if collapse == GroupCollapse::Collapsed && self.tabs[self.active].group() == Some(id) {
            let target = self.tab_to_show_instead_of_group(id)?;
            self.active = target;
            self.tabs[target].has_pending_event = false;
        }
        if let Some(group) = self.groups.iter_mut().find(|g| g.id == id) {
            group.collapse = collapse;
        }
        Ok(())
    }

    /// The tab to activate when group `id` collapses around the active tab:
    /// the nearest tab outside it that is shown, to the right first, then to
    /// the left.
    ///
    /// # Errors
    ///
    /// Returns `TabError::UnknownGroup` if there is no group `id`, and
    /// `TabError::NoTabOutsideGroup` if every tab outside it is hidden or
    /// there are none, so collapsing the group could not be done.
    pub fn tab_to_show_instead_of_group(&self, id: TabGroupId) -> Result<usize, TabError> {
        let run = self.run_of(id)?;
        (run.end..self.tabs.len())
            .chain((0..run.start).rev())
            .find(|&i| !self.is_hidden(i))
            .ok_or(TabError::NoTabOutsideGroup)
    }

    /// Flip group `id` between collapsed and expanded, returning the new state.
    ///
    /// # Errors
    ///
    /// The errors of [`TabManager::set_group_collapse`].
    pub fn toggle_group_collapse(&mut self, id: TabGroupId) -> Result<GroupCollapse, TabError> {
        let current = self.group(id).ok_or(TabError::UnknownGroup(id))?.collapse;
        let next = match current {
            GroupCollapse::Expanded => GroupCollapse::Collapsed,
            GroupCollapse::Collapsed => GroupCollapse::Expanded,
        };
        self.set_group_collapse(id, next)?;
        Ok(next)
    }

    /// Add `tab` right after the end of group `id`, put it in the group, and
    /// make it active.
    ///
    /// The group expands, and the id counter advances past the tab's id as
    /// [`TabManager::add_tab`] does.
    ///
    /// # Errors
    ///
    /// Returns `TabError::UnknownGroup` if there is no group `id`. The tab is
    /// handed back in the [`RejectedTab`], not dropped, so a freshly spawned
    /// shell is not torn down.
    pub fn add_tab_to_group_end(
        &mut self,
        mut tab: Tab,
        id: TabGroupId,
    ) -> Result<(), RejectedTab> {
        let run = match self.run_of(id) {
            Ok(run) => run,
            Err(error) => {
                return Err(RejectedTab {
                    error,
                    tab: Box::new(tab),
                });
            }
        };
        self.next_id = self.next_id.max(tab.id.raw().saturating_add(1));
        tab.set_group_unchecked(Some(id));
        self.tabs.insert(run.end, tab);
        self.active = run.end;
        self.expand_group(id);
        Ok(())
    }

    /// Move group `id`'s tabs, hidden ones included, as one block so that the
    /// first of them is at index `to` afterwards: `to` is a final index, as
    /// in [`TabManager::move_tab`], and counts the tabs before the block once
    /// it is out of the way, so it is at most the number of tabs outside the
    /// group.
    ///
    /// A block never lands inside another group. A `to` that would split one
    /// snaps to the nearer end of that group's run (see
    /// [`snap_to_group_boundary`]), so a drop never fails for where it is.
    /// The tabs' own groups and collapse states do not change, and the active
    /// tab stays the tab it was. A move that leaves the block where it is,
    /// whether asked for or reached by snapping, does nothing and is `Ok`.
    ///
    /// # Errors
    ///
    /// Returns `TabError::UnknownGroup` if there is no group `id` with tabs,
    /// and `TabError::IndexOutOfBounds` if `to` is more than the number of
    /// tabs outside the group.
    pub fn move_group(&mut self, id: TabGroupId, to: usize) -> Result<(), TabError> {
        let run = self.run_of(id)?;
        let outside = self.tabs.len() - run.len();
        if to > outside {
            return Err(TabError::IndexOutOfBounds {
                index: to,
                count: self.tabs.len(),
            });
        }
        let others: Vec<Option<TabGroupId>> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| !run.contains(i))
            .map(|(_, tab)| tab.group())
            .collect();
        let at = snap_to_group_boundary(&others, to);
        if at == run.start {
            return Ok(());
        }
        let active = self.tabs[self.active].id;
        let block: Vec<Tab> = self.tabs.drain(run).collect();
        self.tabs.splice(at..at, block);
        self.active = self
            .tabs
            .iter()
            .position(|tab| tab.id == active)
            .unwrap_or(self.active);
        Ok(())
    }

    /// Whether the tab at `index` is hidden in a collapsed group.
    pub(super) fn is_hidden(&self, index: usize) -> bool {
        self.tabs
            .get(index)
            .and_then(super::tabs::Tab::group)
            .and_then(|g| self.group(g))
            .is_some_and(|g| g.collapse == GroupCollapse::Collapsed)
    }

    /// Expand group `id`. Does nothing if there is no such group.
    pub(super) fn expand_group(&mut self, id: TabGroupId) {
        if let Some(group) = self.groups.iter_mut().find(|g| g.id == id) {
            group.collapse = GroupCollapse::Expanded;
        }
    }

    /// Expand the active tab's group if it is collapsed.
    pub(super) fn reveal_active(&mut self) {
        if let Some(group) = self.tabs[self.active].group() {
            self.expand_group(group);
        }
    }

    /// Delete every group that has no tabs.
    pub(super) fn prune_empty_groups(&mut self) {
        let tabs = &self.tabs;
        self.groups
            .retain(|g| tabs.iter().any(|t| t.group() == Some(g.id)));
    }

    const fn check_index(&self, index: usize) -> Result<(), TabError> {
        if index >= self.tabs.len() {
            return Err(TabError::IndexOutOfBounds {
                index,
                count: self.tabs.len(),
            });
        }
        Ok(())
    }

    /// The tabs of group `id`, or `UnknownGroup` if it is not a group with tabs.
    fn run_of(&self, id: TabGroupId) -> Result<Range<usize>, TabError> {
        if self.group(id).is_none() {
            return Err(TabError::UnknownGroup(id));
        }
        self.group_tab_indices(id).ok_or(TabError::UnknownGroup(id))
    }

    /// Take the tab at `index` out of its group, returning where the tab is
    /// afterwards. See [`TabManager::remove_tab_from_group`].
    fn ungroup_tab(&mut self, index: usize) -> usize {
        let Some(id) = self.tabs[index].group() else {
            return index;
        };
        let run = self.group_tab_indices(id).unwrap_or(index..index + 1);
        let at_edge = index == run.start || index + 1 == run.end;
        let position = if at_edge {
            index
        } else {
            let to = run.end - 1;
            self.relocate(index, to);
            to
        };
        self.tabs[position].set_group_unchecked(None);
        self.prune_empty_groups();
        position
    }

    /// The colour the fewest groups use, the earliest in
    /// [`TabGroupColor::ALL`] on a tie.
    fn least_used_color(&self) -> TabGroupColor {
        TabGroupColor::ALL
            .into_iter()
            .min_by_key(|&c| self.groups.iter().filter(|g| g.color == c).count())
            .unwrap_or_default()
    }
}

/// Helpers shared by the tests of this module and of `tabs`.
#[cfg(test)]
pub(super) mod test_support {
    use super::*;
    use crate::gui::panes::PaneId;

    /// A tab with the given id and no group, backed by a detached pane.
    pub(in crate::gui) fn dummy_tab(id: u64) -> Tab {
        let (pane, _input_rx) = crate::gui::app_impl::window_bench::detached_pane(PaneId::first());
        Tab::new(crate::gui::tabs::TabId::offset(id), pane)
    }

    /// A manager whose tab `i` is in group `layout[i]` (a raw group id).
    ///
    /// Groups get colours in order of first appearance, are expanded, and the
    /// first tab is active.
    pub(in crate::gui) fn manager_with(layout: &[Option<u64>]) -> TabManager {
        let mut tabs = layout.iter().enumerate().map(|(i, group)| {
            let mut tab = dummy_tab(u64::try_from(i).unwrap_or(0));
            tab.set_group_unchecked(group.map(TabGroupId::from_raw));
            tab
        });
        let first = tabs.next().expect("layout has at least one tab");
        let mut manager = TabManager::new(first);
        for tab in tabs {
            manager.add_tab(tab);
        }
        manager.active = 0;

        let mut next = 0;
        for raw in layout.iter().flatten() {
            if manager.group(TabGroupId::from_raw(*raw)).is_none() {
                let color = TabGroupColor::ALL
                    .get(manager.groups.len())
                    .copied()
                    .unwrap_or_default();
                manager
                    .groups
                    .push(TabGroup::new(TabGroupId::from_raw(*raw), color));
            }
            next = next.max(raw + 1);
        }
        manager.next_group_id = next;
        manager
    }

    /// The raw group id of every tab, in tab order.
    pub(in crate::gui) fn members(manager: &TabManager) -> Vec<Option<u64>> {
        manager
            .iter()
            .map(|t| t.group().map(TabGroupId::raw))
            .collect()
    }

    /// The raw tab id of every tab, in tab order.
    pub(in crate::gui) fn tab_ids(manager: &TabManager) -> Vec<u64> {
        manager.iter().map(|t| t.id.raw()).collect()
    }

    /// Collapse group `raw` directly, with no change to the active tab.
    pub(in crate::gui) fn force_collapse(manager: &mut TabManager, raw: u64) {
        if let Some(group) = manager
            .groups
            .iter_mut()
            .find(|g| g.id == TabGroupId::from_raw(raw))
        {
            group.collapse = GroupCollapse::Collapsed;
        }
    }

    /// Assert every invariant a manager keeps after an operation.
    pub(in crate::gui) fn assert_invariants(manager: &TabManager) {
        let members: Vec<Option<TabGroupId>> =
            manager.iter().map(super::super::tabs::Tab::group).collect();
        assert!(is_contiguous(&members), "a group is not contiguous");

        for group in manager.groups() {
            assert!(members.contains(&Some(group.id)), "a group is empty");
        }
        for (i, group) in manager.groups().iter().enumerate() {
            assert!(
                !manager.groups()[..i].iter().any(|o| o.id == group.id),
                "a group id is repeated"
            );
        }
        for id in members.iter().flatten() {
            assert!(manager.group(*id).is_some(), "a tab names an unknown group");
        }

        assert!(manager.active_index() < manager.tab_count());
        assert!(
            !manager.is_hidden(manager.active_index()),
            "the active tab is hidden in a collapsed group"
        );

        let ids = tab_ids(manager);
        for (i, id) in ids.iter().enumerate() {
            assert!(!ids[..i].contains(id), "a tab id is repeated");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{
        assert_invariants, dummy_tab, force_collapse, manager_with, members, tab_ids,
    };
    use super::*;

    fn g(n: u64) -> TabGroupId {
        TabGroupId::from_raw(n)
    }

    fn active_id(manager: &TabManager) -> u64 {
        manager.active_tab().id.raw()
    }

    // ---- model ----

    #[test]
    fn new_group_is_unnamed_and_expanded() {
        let group = TabGroup::new(g(3), TabGroupColor::Blue);
        assert_eq!(group.id.raw(), 3);
        assert_eq!(group.name, None);
        assert_eq!(group.color, TabGroupColor::Blue);
        assert_eq!(group.collapse, GroupCollapse::Expanded);
    }

    #[test]
    fn first_id_is_zero() {
        assert_eq!(TabGroupId::first().raw(), 0);
    }

    #[test]
    fn raw_round_trips_and_debug_shows_the_raw_value() {
        for n in [0, 1, 7, u64::MAX - 2] {
            assert_eq!(TabGroupId::from_raw(n).raw(), n);
        }
        assert_eq!(format!("{:?}", g(5)), "TabGroupId(5)");
    }

    #[test]
    fn the_largest_raw_value_saturates_without_panicking() {
        // `u64::MAX` cannot be stored plus one, so it shares an id with
        // `u64::MAX - 1`.
        assert_eq!(TabGroupId::from_raw(u64::MAX).raw(), u64::MAX - 1);
        assert_eq!(g(u64::MAX), g(u64::MAX - 1));
        assert_ne!(g(u64::MAX - 2), g(u64::MAX - 1));
    }

    #[test]
    fn an_optional_group_id_is_the_size_of_a_u64() {
        // The id is carried per tab in the tab-bar sample that is compared
        // every frame, so it must not grow that sample.
        assert_eq!(
            std::mem::size_of::<Option<TabGroupId>>(),
            std::mem::size_of::<u64>()
        );
    }

    // ---- pure helpers ----

    #[test]
    fn is_contiguous_accepts_runs_and_rejects_split_groups() {
        let (a, b) = (Some(g(0)), Some(g(1)));
        assert!(is_contiguous(&[]));
        assert!(is_contiguous(&[None, None]));
        assert!(is_contiguous(&[a, a, None, b, b]));
        assert!(is_contiguous(&[None, a, b, None]));
        assert!(!is_contiguous(&[a, None, a]));
        assert!(!is_contiguous(&[a, b, a]));
        assert!(!is_contiguous(&[a, a, b, None, b]));
    }

    #[test]
    fn membership_after_move_applies_the_drop_rule_to_the_neighbours_left_behind() {
        let (a, b) = (Some(g(0)), Some(g(1)));
        // Tabs 0 to 5: none, a, a, b, b, none.
        let groups = [None, a, a, b, b, None];
        let after =
            |from, to| membership_after_move(|i| groups.get(i).copied().flatten(), from, to);

        // Within its own group, and onto its edge, a tab keeps it.
        assert_eq!(after(1, 2), a);
        assert_eq!(after(2, 1), a);
        // Into the middle of another group, it joins that group.
        assert_eq!(after(1, 3), b);
        assert_eq!(after(0, 3), b);
        assert_eq!(after(5, 4), b);
        // Past the other group's end, beside an ungrouped tab, it leaves.
        assert_eq!(after(1, 4), None);
        assert_eq!(after(3, 5), None);
        // At the ends of the list there is one neighbour.
        assert_eq!(after(2, 0), None);
        assert_eq!(after(1, 5), None);
    }

    #[test]
    fn membership_after_move_matches_moving_the_list_and_reading_the_neighbours() {
        let options = [None, Some(g(0)), Some(g(1))];
        for len in 2..=6_u32 {
            for code in 0..3_usize.pow(len) {
                let layout: Vec<Option<TabGroupId>> = (0..len)
                    .map(|i| options[(code / 3_usize.pow(i)) % 3])
                    .collect();
                let len = layout.len();
                for from in 0..len {
                    for to in (0..len).filter(|to| *to != from) {
                        // The computation a move used to make on the moved list.
                        let mut moved = layout.clone();
                        let tab = moved.remove(from);
                        moved.insert(to, tab);
                        let left = to
                            .checked_sub(1)
                            .and_then(|i| moved.get(i))
                            .copied()
                            .flatten();
                        let right = moved.get(to + 1).copied().flatten();
                        let want = drop_membership(left, right, moved[to]);

                        let got =
                            membership_after_move(|i| layout.get(i).copied().flatten(), from, to);
                        assert_eq!(got, want, "{layout:?}: {from} -> {to}");
                    }
                }
            }
        }
    }

    #[test]
    fn drop_between_two_tabs_of_one_group_joins_it() {
        let (a, b) = (Some(g(0)), Some(g(1)));
        assert_eq!(drop_membership(a, a, None), a);
        assert_eq!(drop_membership(a, a, b), a);
        assert_eq!(drop_membership(a, a, a), a);
    }

    #[test]
    fn drop_keeps_own_group_next_to_it_and_otherwise_ungroups() {
        let (a, b) = (Some(g(0)), Some(g(1)));
        // A neighbour is in the tab's own group: keep it.
        assert_eq!(drop_membership(a, None, a), a);
        assert_eq!(drop_membership(None, a, a), a);
        assert_eq!(drop_membership(a, b, a), a);
        assert_eq!(drop_membership(b, a, a), a);
        // No neighbour is in it: ungroup.
        assert_eq!(drop_membership(b, None, a), None);
        assert_eq!(drop_membership(a, b, None), None);
        assert_eq!(drop_membership(None, None, a), None);
        assert_eq!(drop_membership(None, None, None), None);
        assert_eq!(drop_membership(a, None, None), None);
    }

    #[test]
    fn keyboard_step_at_the_strip_end_or_out_of_range_does_nothing() {
        let a = Some(g(0));
        assert_eq!(
            keyboard_step(&[None, a], 0, StepDirection::Left),
            KeyboardStep::Unchanged
        );
        assert_eq!(
            keyboard_step(&[None, a], 1, StepDirection::Right),
            KeyboardStep::Unchanged
        );
        assert_eq!(
            keyboard_step(&[a, a], 0, StepDirection::Left),
            KeyboardStep::Unchanged
        );
        assert_eq!(
            keyboard_step(&[None], 4, StepDirection::Right),
            KeyboardStep::Unchanged
        );
        assert_eq!(
            keyboard_step(&[], 0, StepDirection::Left),
            KeyboardStep::Unchanged
        );
    }

    #[test]
    fn keyboard_step_ungrouped_tabs() {
        let a = Some(g(0));
        let m = [None, None, a, a];
        assert_eq!(
            keyboard_step(&m, 0, StepDirection::Right),
            KeyboardStep::Swap
        );
        assert_eq!(
            keyboard_step(&m, 1, StepDirection::Left),
            KeyboardStep::Swap
        );
        assert_eq!(
            keyboard_step(&m, 1, StepDirection::Right),
            KeyboardStep::Join(g(0))
        );
        let m = [a, a, None];
        assert_eq!(
            keyboard_step(&m, 2, StepDirection::Left),
            KeyboardStep::Join(g(0))
        );
    }

    #[test]
    fn keyboard_step_in_a_group_of_several() {
        let (a, b) = (Some(g(0)), Some(g(1)));
        let m = [None, a, a, a, b];
        // Inside the run: swap.
        assert_eq!(
            keyboard_step(&m, 2, StepDirection::Left),
            KeyboardStep::Swap
        );
        assert_eq!(
            keyboard_step(&m, 2, StepDirection::Right),
            KeyboardStep::Swap
        );
        // At an edge: leave, next to an ungrouped tab or another group.
        assert_eq!(
            keyboard_step(&m, 1, StepDirection::Left),
            KeyboardStep::Leave
        );
        assert_eq!(
            keyboard_step(&m, 3, StepDirection::Right),
            KeyboardStep::Leave
        );
    }

    #[test]
    fn keyboard_step_alone_in_a_group() {
        let (a, b) = (Some(g(0)), Some(g(1)));
        // Next to an ungrouped tab: swap.
        let m = [None, a, None];
        assert_eq!(
            keyboard_step(&m, 1, StepDirection::Left),
            KeyboardStep::Swap
        );
        assert_eq!(
            keyboard_step(&m, 1, StepDirection::Right),
            KeyboardStep::Swap
        );
        // Next to a group: jump past its whole run.
        let c = Some(g(2));
        let m = [b, b, b, a, c, c];
        assert_eq!(
            keyboard_step(&m, 3, StepDirection::Left),
            KeyboardStep::JumpPast { to: 0 }
        );
        assert_eq!(
            keyboard_step(&m, 3, StepDirection::Right),
            KeyboardStep::JumpPast { to: 5 }
        );
    }

    // ---- creating groups ----

    #[test]
    fn create_group_is_unnamed_expanded_and_takes_the_first_colour() {
        let mut m = manager_with(&[None, None, None]);
        let id = m.create_group_from_tab(1).unwrap();
        assert_eq!(members(&m), [None, Some(id.raw()), None]);
        let group = m.group(id).unwrap();
        assert_eq!(group.name, None);
        assert_eq!(group.collapse, GroupCollapse::Expanded);
        assert_eq!(group.color, TabGroupColor::Red);
        assert_invariants(&m);
    }

    #[test]
    fn create_group_picks_the_least_used_colour_with_ties_to_the_earliest() {
        let mut m = manager_with(&[None; 10]);
        let mut colors = Vec::new();
        for i in 0..8 {
            let id = m.create_group_from_tab(i).unwrap();
            colors.push(m.group(id).unwrap().color);
        }
        assert_eq!(colors, TabGroupColor::ALL);

        // Every colour is used once; a ninth goes back to the first.
        let id = m.create_group_from_tab(8).unwrap();
        assert_eq!(m.group(id).unwrap().color, TabGroupColor::Red);

        // Recolouring changes what counts as used: Red is now used three
        // times and Green not at all.
        let second = m.groups()[1].id;
        m.set_group_color(second, TabGroupColor::Red).unwrap();
        let id = m.create_group_from_tab(9).unwrap();
        assert_eq!(m.group(id).unwrap().color, TabGroupColor::Green);
        assert_invariants(&m);
    }

    #[test]
    fn create_group_ids_are_never_reused() {
        let mut m = manager_with(&[None, None]);
        let a = m.create_group_from_tab(0).unwrap();
        m.ungroup(a).unwrap();
        let b = m.create_group_from_tab(0).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn create_group_from_a_grouped_tab_leaves_the_old_group_first() {
        // Edge tab: stays in place.
        let mut m = manager_with(&[Some(0), Some(0), Some(0)]);
        let id = m.create_group_from_tab(2).unwrap();
        assert_eq!(members(&m), [Some(0), Some(0), Some(id.raw())]);
        assert_invariants(&m);

        // Middle tab: moves past the run, then forms its own group.
        let mut m = manager_with(&[Some(0), Some(0), Some(0), None]);
        let id = m.create_group_from_tab(1).unwrap();
        assert_eq!(tab_ids(&m), [0, 2, 1, 3]);
        assert_eq!(members(&m), [Some(0), Some(0), Some(id.raw()), None]);
        assert_invariants(&m);
    }

    #[test]
    fn create_group_from_the_only_tab_of_a_group_replaces_the_group() {
        let mut m = manager_with(&[Some(0), None]);
        let id = m.create_group_from_tab(0).unwrap();
        assert_ne!(id, g(0));
        assert!(m.group(g(0)).is_none());
        assert_eq!(m.groups().len(), 1);
        assert_invariants(&m);
    }

    #[test]
    fn create_group_out_of_bounds_is_an_error() {
        let mut m = manager_with(&[None, None]);
        assert!(matches!(
            m.create_group_from_tab(2),
            Err(TabError::IndexOutOfBounds { index: 2, count: 2 })
        ));
        assert_eq!(m.groups(), []);
    }

    // ---- restore_group ----

    fn restored(tabs: Range<usize>, collapse: GroupCollapse) -> RestoredGroup {
        RestoredGroup {
            tabs,
            name: Some("  work ".to_owned()),
            color: TabGroupColor::Cyan,
            collapse,
        }
    }

    #[test]
    fn restore_group_groups_the_range_with_its_name_colour_and_collapse() {
        let mut m = manager_with(&[None, None, None, None]);
        let id = m
            .restore_group(restored(1..3, GroupCollapse::Collapsed))
            .unwrap();
        assert_eq!(members(&m), [None, Some(id.raw()), Some(id.raw()), None]);
        let group = m.group(id).unwrap();
        assert_eq!(group.name.as_deref(), Some("work"));
        assert_eq!(group.color, TabGroupColor::Cyan);
        assert_eq!(group.collapse, GroupCollapse::Collapsed);
        assert_invariants(&m);
    }

    #[test]
    fn restore_group_ids_are_fresh_beside_existing_groups() {
        let mut m = manager_with(&[Some(0), None, None]);
        let id = m
            .restore_group(restored(1..3, GroupCollapse::Expanded))
            .unwrap();
        assert_ne!(id, g(0));
        assert_eq!(m.groups().len(), 2);
        assert_invariants(&m);
    }

    #[test]
    fn restore_group_keeps_the_group_with_the_active_tab_expanded() {
        let mut m = manager_with(&[None, None, None]);
        m.active = 2;
        let id = m
            .restore_group(restored(1..3, GroupCollapse::Collapsed))
            .unwrap();
        assert_eq!(m.group(id).unwrap().collapse, GroupCollapse::Expanded);
        assert_invariants(&m);
    }

    #[test]
    fn restore_group_with_an_empty_name_is_unnamed() {
        let mut m = manager_with(&[None, None]);
        let mut spec = restored(1..2, GroupCollapse::Expanded);
        spec.name = Some("   ".to_owned());
        let id = m.restore_group(spec).unwrap();
        assert_eq!(m.group(id).unwrap().name, None);
    }

    #[test]
    fn restore_group_rejects_an_empty_out_of_range_or_overlapping_range() {
        let mut m = manager_with(&[None, Some(0), None]);
        let before = members(&m);
        for range in [1..1, 2..5, 3..4, 0..2] {
            assert!(
                matches!(
                    m.restore_group(restored(range, GroupCollapse::Expanded)),
                    Err(TabError::InvalidGroupRange { count: 3, .. })
                ),
                "the range is invalid"
            );
        }
        assert_eq!(members(&m), before);
        assert_eq!(m.groups().len(), 1);
    }

    // ---- queries ----

    #[test]
    fn group_lookup_and_indices() {
        let m = manager_with(&[None, Some(0), Some(0), Some(1)]);
        assert_eq!(m.groups().len(), 2);
        assert_eq!(m.group(g(1)).unwrap().id, g(1));
        assert!(m.group(g(9)).is_none());
        assert_eq!(m.group_tab_indices(g(0)), Some(1..3));
        assert_eq!(m.group_tab_indices(g(1)), Some(3..4));
        assert_eq!(m.group_tab_indices(g(9)), None);
    }

    // ---- add_tab_to_group ----

    #[test]
    fn add_tab_before_the_run_moves_it_to_the_end_of_the_run() {
        let mut m = manager_with(&[None, None, Some(0), Some(0), None]);
        m.add_tab_to_group(0, g(0)).unwrap();
        assert_eq!(tab_ids(&m), [1, 2, 3, 0, 4]);
        assert_eq!(members(&m), [None, Some(0), Some(0), Some(0), None]);
        assert_invariants(&m);
    }

    #[test]
    fn add_tab_after_the_run_moves_it_to_the_end_of_the_run() {
        let mut m = manager_with(&[Some(0), Some(0), None, None, None]);
        m.add_tab_to_group(4, g(0)).unwrap();
        assert_eq!(tab_ids(&m), [0, 1, 4, 2, 3]);
        assert_eq!(members(&m), [Some(0), Some(0), Some(0), None, None]);
        assert_invariants(&m);
    }

    #[test]
    fn add_the_tab_just_after_the_run_keeps_its_place() {
        let mut m = manager_with(&[Some(0), None, None]);
        m.add_tab_to_group(1, g(0)).unwrap();
        assert_eq!(tab_ids(&m), [0, 1, 2]);
        assert_eq!(members(&m), [Some(0), Some(0), None]);
    }

    #[test]
    fn add_tab_from_another_group_deletes_the_group_it_empties() {
        let mut m = manager_with(&[Some(0), Some(1), Some(2), Some(2)]);
        m.add_tab_to_group(0, g(2)).unwrap();
        assert!(m.group(g(0)).is_none());
        assert_eq!(members(&m), [Some(1), Some(2), Some(2), Some(2)]);
        assert_invariants(&m);
    }

    #[test]
    fn add_tab_from_the_middle_of_another_group_keeps_that_group_whole() {
        let mut m = manager_with(&[Some(0), Some(0), Some(0), Some(1)]);
        m.add_tab_to_group(1, g(1)).unwrap();
        assert_eq!(tab_ids(&m), [0, 2, 3, 1]);
        assert_eq!(members(&m), [Some(0), Some(0), Some(1), Some(1)]);
        assert_invariants(&m);
    }

    #[test]
    fn add_tab_expands_a_collapsed_group() {
        let mut m = manager_with(&[None, Some(0), None]);
        force_collapse(&mut m, 0);
        m.add_tab_to_group(2, g(0)).unwrap();
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Expanded);
        assert_invariants(&m);
    }

    #[test]
    fn add_tab_to_its_own_group_changes_nothing() {
        let mut m = manager_with(&[Some(0), Some(0), Some(0)]);
        force_collapse(&mut m, 0);
        m.add_tab_to_group(0, g(0)).unwrap();
        assert_eq!(tab_ids(&m), [0, 1, 2]);
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Collapsed);
    }

    #[test]
    fn add_tab_errors() {
        let mut m = manager_with(&[None, Some(0)]);
        assert!(matches!(
            m.add_tab_to_group(5, g(0)),
            Err(TabError::IndexOutOfBounds { index: 5, count: 2 })
        ));
        assert!(matches!(
            m.add_tab_to_group(0, g(7)),
            Err(TabError::UnknownGroup(id)) if id == g(7)
        ));
        assert_eq!(members(&m), [None, Some(0)]);
    }

    // ---- remove_tab_from_group ----

    #[test]
    fn remove_an_edge_tab_leaves_it_in_place() {
        let mut m = manager_with(&[Some(0), Some(0), Some(0)]);
        m.remove_tab_from_group(0).unwrap();
        assert_eq!(members(&m), [None, Some(0), Some(0)]);
        m.remove_tab_from_group(2).unwrap();
        assert_eq!(members(&m), [None, Some(0), None]);
        assert_eq!(tab_ids(&m), [0, 1, 2]);
        assert_invariants(&m);
    }

    #[test]
    fn remove_a_middle_tab_moves_it_just_after_the_run() {
        let mut m = manager_with(&[None, Some(0), Some(0), Some(0), None]);
        m.remove_tab_from_group(2).unwrap();
        assert_eq!(tab_ids(&m), [0, 1, 3, 2, 4]);
        assert_eq!(members(&m), [None, Some(0), Some(0), None, None]);
        assert_invariants(&m);
    }

    #[test]
    fn remove_the_last_tab_deletes_the_group() {
        let mut m = manager_with(&[None, Some(0)]);
        m.remove_tab_from_group(1).unwrap();
        assert_eq!(m.groups(), []);
        assert_invariants(&m);
    }

    #[test]
    fn remove_an_ungrouped_tab_is_ok_and_changes_nothing() {
        let mut m = manager_with(&[None, Some(0)]);
        m.remove_tab_from_group(0).unwrap();
        assert_eq!(members(&m), [None, Some(0)]);
    }

    #[test]
    fn remove_out_of_bounds_is_an_error() {
        let mut m = manager_with(&[None]);
        assert!(matches!(
            m.remove_tab_from_group(1),
            Err(TabError::IndexOutOfBounds { index: 1, count: 1 })
        ));
    }

    #[test]
    fn removing_the_active_middle_tab_keeps_it_active() {
        let mut m = manager_with(&[Some(0), Some(0), Some(0), None]);
        m.active = 1;
        m.remove_tab_from_group(1).unwrap();
        assert_eq!(active_id(&m), 1);
        assert_invariants(&m);
    }

    // ---- ungroup, name, colour ----

    #[test]
    fn ungroup_clears_every_member_and_deletes_the_group() {
        let mut m = manager_with(&[Some(0), Some(0), Some(1)]);
        m.ungroup(g(0)).unwrap();
        assert_eq!(members(&m), [None, None, Some(1)]);
        assert!(m.group(g(0)).is_none());
        assert_invariants(&m);
    }

    #[test]
    fn ungroup_an_unknown_group_is_an_error_and_changes_nothing() {
        let mut m = manager_with(&[Some(0)]);
        assert!(matches!(
            m.ungroup(g(4)),
            Err(TabError::UnknownGroup(id)) if id == g(4)
        ));
        assert_eq!(members(&m), [Some(0)]);
    }

    #[test]
    fn group_names_are_trimmed_and_empty_clears() {
        let mut m = manager_with(&[Some(0)]);
        m.set_group_name(g(0), Some("  work  ".to_owned())).unwrap();
        assert_eq!(m.group(g(0)).unwrap().name.as_deref(), Some("work"));
        m.set_group_name(g(0), Some("   ".to_owned())).unwrap();
        assert_eq!(m.group(g(0)).unwrap().name, None);
        m.set_group_name(g(0), Some("x".to_owned())).unwrap();
        m.set_group_name(g(0), None).unwrap();
        assert_eq!(m.group(g(0)).unwrap().name, None);
        assert!(matches!(
            m.set_group_name(g(5), Some("x".to_owned())),
            Err(TabError::UnknownGroup(_))
        ));
    }

    #[test]
    fn group_colour_is_set() {
        let mut m = manager_with(&[Some(0)]);
        m.set_group_color(g(0), TabGroupColor::Orange).unwrap();
        assert_eq!(m.group(g(0)).unwrap().color, TabGroupColor::Orange);
        assert!(matches!(
            m.set_group_color(g(5), TabGroupColor::Cyan),
            Err(TabError::UnknownGroup(_))
        ));
    }

    // ---- collapse ----

    #[test]
    fn collapsing_the_active_group_activates_the_nearest_tab_to_the_right() {
        let mut m = manager_with(&[None, Some(0), Some(0), None, None]);
        m.active = 2;
        m.set_group_collapse(g(0), GroupCollapse::Collapsed)
            .unwrap();
        assert_eq!(m.active_index(), 3);
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Collapsed);
        assert_invariants(&m);
    }

    #[test]
    fn collapsing_falls_back_to_the_left() {
        let mut m = manager_with(&[None, None, Some(0), Some(0)]);
        m.active = 3;
        m.set_group_collapse(g(0), GroupCollapse::Collapsed)
            .unwrap();
        assert_eq!(m.active_index(), 1);
        assert_invariants(&m);
    }

    #[test]
    fn collapsing_skips_tabs_in_other_collapsed_groups() {
        let mut m = manager_with(&[None, Some(0), Some(1), Some(1), None]);
        force_collapse(&mut m, 1);
        m.active = 1;
        m.set_group_collapse(g(0), GroupCollapse::Collapsed)
            .unwrap();
        assert_eq!(m.active_index(), 4);
        assert_invariants(&m);

        // With the right side hidden and nothing beyond it, go left.
        let mut m = manager_with(&[None, Some(0), Some(1)]);
        force_collapse(&mut m, 1);
        m.active = 1;
        m.set_group_collapse(g(0), GroupCollapse::Collapsed)
            .unwrap();
        assert_eq!(m.active_index(), 0);
        assert_invariants(&m);
    }

    #[test]
    fn collapsing_a_group_that_holds_every_visible_tab_fails_and_changes_nothing() {
        let mut m = manager_with(&[Some(0), Some(0)]);
        assert!(matches!(
            m.set_group_collapse(g(0), GroupCollapse::Collapsed),
            Err(TabError::NoTabOutsideGroup)
        ));
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Expanded);
        assert_eq!(m.active_index(), 0);

        // The only tabs outside are hidden in another collapsed group.
        let mut m = manager_with(&[Some(0), Some(1)]);
        force_collapse(&mut m, 1);
        assert!(matches!(
            m.set_group_collapse(g(0), GroupCollapse::Collapsed),
            Err(TabError::NoTabOutsideGroup)
        ));
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Expanded);
    }

    #[test]
    fn collapsing_a_group_without_the_active_tab_keeps_the_active_tab() {
        let mut m = manager_with(&[None, Some(0), Some(0)]);
        m.set_group_collapse(g(0), GroupCollapse::Collapsed)
            .unwrap();
        assert_eq!(m.active_index(), 0);
    }

    #[test]
    fn collapsing_clears_the_pending_event_of_the_new_active_tab() {
        let mut m = manager_with(&[Some(0), None]);
        m.tabs[1].has_pending_event = true;
        m.set_group_collapse(g(0), GroupCollapse::Collapsed)
            .unwrap();
        assert!(!m.tabs[1].has_pending_event);
    }

    #[test]
    fn expanding_always_succeeds() {
        let mut m = manager_with(&[None, Some(0)]);
        force_collapse(&mut m, 0);
        m.set_group_collapse(g(0), GroupCollapse::Expanded).unwrap();
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Expanded);
        // Expanding an expanded group is fine too.
        m.set_group_collapse(g(0), GroupCollapse::Expanded).unwrap();
    }

    #[test]
    fn collapse_of_an_unknown_group_is_an_error() {
        let mut m = manager_with(&[None]);
        assert!(matches!(
            m.set_group_collapse(g(3), GroupCollapse::Collapsed),
            Err(TabError::UnknownGroup(id)) if id == g(3)
        ));
        assert!(matches!(
            m.toggle_group_collapse(g(3)),
            Err(TabError::UnknownGroup(_))
        ));
    }

    #[test]
    fn toggle_flips_and_reports_the_new_state() {
        let mut m = manager_with(&[None, Some(0)]);
        assert_eq!(
            m.toggle_group_collapse(g(0)).unwrap(),
            GroupCollapse::Collapsed
        );
        assert_eq!(
            m.toggle_group_collapse(g(0)).unwrap(),
            GroupCollapse::Expanded
        );
    }

    #[test]
    fn toggle_propagates_no_tab_outside_group() {
        let mut m = manager_with(&[Some(0)]);
        assert!(matches!(
            m.toggle_group_collapse(g(0)),
            Err(TabError::NoTabOutsideGroup)
        ));
    }

    // ---- add_tab_to_group_end ----

    #[test]
    fn new_tab_in_group_goes_after_the_run_and_becomes_active() {
        let mut m = manager_with(&[None, Some(0), Some(0), None]);
        force_collapse(&mut m, 0);
        m.active = 0;
        m.add_tab_to_group_end(dummy_tab(9), g(0)).unwrap();
        assert_eq!(tab_ids(&m), [0, 1, 2, 9, 3]);
        assert_eq!(members(&m), [None, Some(0), Some(0), Some(0), None]);
        assert_eq!(m.active_index(), 3);
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Expanded);
        assert_invariants(&m);
    }

    #[test]
    fn new_tab_in_group_advances_the_id_counter_past_the_tab() {
        let mut m = manager_with(&[Some(0)]);
        m.add_tab_to_group_end(dummy_tab(40), g(0)).unwrap();
        assert_eq!(m.next_tab_id().raw(), 41);
    }

    #[test]
    fn new_tab_in_an_unknown_group_is_an_error() {
        let mut m = manager_with(&[None]);
        let rejected = m.add_tab_to_group_end(dummy_tab(5), g(2)).unwrap_err();
        assert!(matches!(rejected.error, TabError::UnknownGroup(id) if id == g(2)));
        // The tab comes back whole, not dropped, with its id and no group.
        assert_eq!(rejected.tab.id.raw(), 5);
        assert_eq!(rejected.tab.group(), None);
        assert_eq!(m.tab_count(), 1);
        assert_eq!(m.next_tab_id().raw(), 1);
    }

    // ---- switching ----

    #[test]
    fn switch_to_expands_the_target_group() {
        let mut m = manager_with(&[None, Some(0), Some(0)]);
        force_collapse(&mut m, 0);
        m.switch_to(2).unwrap();
        assert_eq!(m.active_index(), 2);
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Expanded);
        assert_invariants(&m);
    }

    #[test]
    fn switch_to_without_reveal_leaves_the_group_collapsed() {
        let mut m = manager_with(&[None, Some(0)]);
        force_collapse(&mut m, 0);
        m.switch_to_without_reveal(1).unwrap();
        assert_eq!(m.active_index(), 1);
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Collapsed);
        assert!(matches!(
            m.switch_to_without_reveal(2),
            Err(TabError::IndexOutOfBounds { index: 2, count: 2 })
        ));
    }

    #[test]
    fn next_and_prev_skip_collapsed_groups_and_wrap() {
        let mut m = manager_with(&[None, Some(0), Some(0), None]);
        force_collapse(&mut m, 0);
        m.next_tab();
        assert_eq!(m.active_index(), 3);
        m.next_tab();
        assert_eq!(m.active_index(), 0);
        m.prev_tab();
        assert_eq!(m.active_index(), 3);
        m.prev_tab();
        assert_eq!(m.active_index(), 0);
        assert_invariants(&m);
    }

    #[test]
    fn next_and_prev_with_one_shown_tab_stay_put() {
        let mut m = manager_with(&[None, Some(0)]);
        force_collapse(&mut m, 0);
        m.next_tab();
        assert_eq!(m.active_index(), 0);
        m.prev_tab();
        assert_eq!(m.active_index(), 0);
    }

    // ---- close_tab ----

    #[test]
    fn closing_the_last_tab_of_a_group_deletes_the_group() {
        let mut m = manager_with(&[None, Some(0), None]);
        m.close_tab(1).unwrap();
        assert_eq!(m.groups(), []);
        assert_invariants(&m);
    }

    #[test]
    fn closing_a_tab_of_a_larger_group_keeps_the_group() {
        let mut m = manager_with(&[Some(0), Some(0), Some(0)]);
        m.close_tab(1).unwrap();
        assert_eq!(m.groups().len(), 1);
        assert_invariants(&m);
    }

    #[test]
    fn closing_the_active_tab_picks_the_nearest_shown_tab_to_the_right() {
        let mut m = manager_with(&[None, None, Some(0), Some(0), None]);
        force_collapse(&mut m, 0);
        m.active = 1;
        m.close_tab(1).unwrap();
        // Tabs 2 and 3 are hidden; the successor is the tab that was 4.
        assert_eq!(active_id(&m), 4);
        assert_invariants(&m);
    }

    #[test]
    fn closing_the_active_tab_falls_back_to_the_left() {
        let mut m = manager_with(&[None, None, Some(0), Some(0)]);
        force_collapse(&mut m, 0);
        m.active = 1;
        m.close_tab(1).unwrap();
        assert_eq!(active_id(&m), 0);
        assert_invariants(&m);
    }

    #[test]
    fn closing_the_active_tab_with_only_hidden_tabs_left_shows_the_successor() {
        let mut m = manager_with(&[None, Some(0), Some(0)]);
        force_collapse(&mut m, 0);
        m.close_tab(0).unwrap();
        assert_eq!(m.active_index(), 0);
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Expanded);
        assert_invariants(&m);

        // The successor is the one at the removed position, or the last.
        let mut m = manager_with(&[Some(0), Some(0), None]);
        force_collapse(&mut m, 0);
        m.active = 2;
        m.close_tab(2).unwrap();
        assert_eq!(m.active_index(), 1);
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Expanded);
        assert_invariants(&m);
    }

    #[test]
    fn closing_a_tab_before_the_active_one_shifts_the_active_index() {
        let mut m = manager_with(&[None, None, None]);
        m.active = 2;
        m.close_tab(0).unwrap();
        assert_eq!(m.active_index(), 1);
        assert_eq!(active_id(&m), 2);
    }

    // ---- move_tab ----

    #[test]
    fn dropping_between_two_tabs_of_a_group_joins_it() {
        let mut m = manager_with(&[None, Some(0), Some(0), None]);
        m.move_tab(0, 1).unwrap();
        assert_eq!(members(&m), [Some(0), Some(0), Some(0), None]);
        assert_invariants(&m);
    }

    #[test]
    fn dropping_a_grouped_tab_next_to_its_group_keeps_membership() {
        let mut m = manager_with(&[Some(0), Some(0), None, None]);
        m.move_tab(0, 1).unwrap();
        assert_eq!(members(&m), [Some(0), Some(0), None, None]);
        // Moved away from the group, the tab leaves it.
        m.move_tab(1, 2).unwrap();
        assert_eq!(members(&m), [Some(0), None, None, None]);
        assert_invariants(&m);
    }

    #[test]
    fn dropping_a_grouped_tab_away_from_its_group_ungroups_it() {
        let mut m = manager_with(&[Some(0), Some(0), None, None]);
        m.move_tab(0, 3).unwrap();
        assert_eq!(members(&m), [Some(0), None, None, None]);
        assert_invariants(&m);
    }

    #[test]
    fn dropping_the_only_tab_of_a_group_away_deletes_the_group() {
        let mut m = manager_with(&[Some(0), None, None]);
        m.move_tab(0, 2).unwrap();
        assert_eq!(m.groups(), []);
        assert_invariants(&m);
    }

    #[test]
    fn dropping_an_ungrouped_tab_next_to_a_group_stays_ungrouped() {
        let mut m = manager_with(&[None, Some(0), Some(0)]);
        m.move_tab(0, 2).unwrap();
        assert_eq!(members(&m), [Some(0), Some(0), None]);
        m.move_tab(2, 0).unwrap();
        assert_eq!(members(&m), [None, Some(0), Some(0)]);
        assert_invariants(&m);
    }

    #[test]
    fn dropping_a_tab_from_one_group_into_another_moves_it_across() {
        let mut m = manager_with(&[Some(0), Some(0), Some(1), Some(1)]);
        m.move_tab(0, 2).unwrap();
        assert_eq!(members(&m), [Some(0), Some(1), Some(1), Some(1)]);
        assert_invariants(&m);
    }

    #[test]
    fn dropping_the_active_tab_into_a_collapsed_group_expands_it() {
        let mut m = manager_with(&[None, Some(0), Some(0)]);
        force_collapse(&mut m, 0);
        m.move_tab(0, 1).unwrap();
        assert_eq!(m.active_index(), 1);
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Expanded);
        assert_invariants(&m);
    }

    // ---- move_active_left / move_active_right ----

    #[test]
    fn keyboard_move_swaps_two_ungrouped_tabs() {
        let mut m = manager_with(&[None, None, None]);
        m.active = 1;
        assert_eq!(m.move_active_left(), TabMove::Moved);
        assert_eq!(tab_ids(&m), [1, 0, 2]);
        assert_eq!(m.active_index(), 0);
        assert_eq!(m.move_active_right(), TabMove::Moved);
        assert_eq!(tab_ids(&m), [0, 1, 2]);
        assert_eq!(m.active_index(), 1);
    }

    #[test]
    fn keyboard_move_at_the_strip_end_does_nothing() {
        let mut m = manager_with(&[None, None]);
        assert_eq!(m.move_active_left(), TabMove::Unchanged);
        m.active = 1;
        assert_eq!(m.move_active_right(), TabMove::Unchanged);
        assert_eq!(tab_ids(&m), [0, 1]);

        // A grouped tab at the strip end does nothing too.
        let mut m = manager_with(&[Some(0), Some(0)]);
        assert_eq!(m.move_active_left(), TabMove::Unchanged);
        assert_eq!(members(&m), [Some(0), Some(0)]);
    }

    #[test]
    fn keyboard_move_swaps_within_a_group() {
        let mut m = manager_with(&[None, Some(0), Some(0), Some(0)]);
        m.active = 2;
        assert_eq!(m.move_active_left(), TabMove::Moved);
        assert_eq!(tab_ids(&m), [0, 2, 1, 3]);
        assert_eq!(members(&m), [None, Some(0), Some(0), Some(0)]);
        assert_eq!(m.move_active_right(), TabMove::Moved);
        assert_eq!(tab_ids(&m), [0, 1, 2, 3]);
        assert_invariants(&m);
    }

    #[test]
    fn keyboard_move_at_a_group_edge_leaves_the_group_in_place() {
        let mut m = manager_with(&[None, Some(0), Some(0)]);
        m.active = 1;
        assert_eq!(m.move_active_left(), TabMove::Left);
        assert_eq!(tab_ids(&m), [0, 1, 2]);
        assert_eq!(members(&m), [None, None, Some(0)]);
        assert_invariants(&m);

        let mut m = manager_with(&[Some(0), Some(0), None]);
        m.active = 1;
        assert_eq!(m.move_active_right(), TabMove::Left);
        assert_eq!(members(&m), [Some(0), None, None]);
        assert_invariants(&m);
    }

    #[test]
    fn keyboard_move_next_to_another_group_leaves_before_joining() {
        let mut m = manager_with(&[Some(0), Some(0), Some(1), Some(1)]);
        m.active = 1;
        assert_eq!(m.move_active_right(), TabMove::Left);
        assert_eq!(members(&m), [Some(0), None, Some(1), Some(1)]);
        assert_eq!(m.move_active_right(), TabMove::Joined);
        assert_eq!(members(&m), [Some(0), Some(1), Some(1), Some(1)]);
        assert_eq!(tab_ids(&m), [0, 1, 2, 3]);
        assert_invariants(&m);
    }

    #[test]
    fn keyboard_move_of_an_ungrouped_tab_joins_a_neighbouring_group_in_place() {
        let mut m = manager_with(&[Some(0), Some(0), None]);
        m.active = 2;
        assert_eq!(m.move_active_left(), TabMove::Joined);
        assert_eq!(tab_ids(&m), [0, 1, 2]);
        assert_eq!(members(&m), [Some(0), Some(0), Some(0)]);
        assert_invariants(&m);

        let mut m = manager_with(&[None, Some(0), Some(0)]);
        assert_eq!(m.move_active_right(), TabMove::Joined);
        assert_eq!(members(&m), [Some(0), Some(0), Some(0)]);
    }

    #[test]
    fn keyboard_move_into_a_collapsed_group_expands_it() {
        let mut m = manager_with(&[None, Some(0), Some(0)]);
        force_collapse(&mut m, 0);
        assert_eq!(m.move_active_right(), TabMove::Joined);
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Expanded);
        assert_invariants(&m);
    }

    #[test]
    fn keyboard_move_of_a_lone_grouped_tab_swaps_with_an_ungrouped_neighbour() {
        let mut m = manager_with(&[None, Some(0), None]);
        m.active = 1;
        assert_eq!(m.move_active_left(), TabMove::Moved);
        assert_eq!(tab_ids(&m), [1, 0, 2]);
        assert_eq!(members(&m), [Some(0), None, None]);
        assert_invariants(&m);
    }

    #[test]
    fn keyboard_move_of_a_lone_grouped_tab_jumps_past_a_whole_group() {
        let mut m = manager_with(&[Some(0), Some(1), Some(1), Some(1), None]);
        assert_eq!(m.move_active_right(), TabMove::Moved);
        assert_eq!(tab_ids(&m), [1, 2, 3, 0, 4]);
        assert_eq!(m.active_index(), 3);
        assert_eq!(members(&m), [Some(1), Some(1), Some(1), Some(0), None]);
        assert_invariants(&m);

        assert_eq!(m.move_active_left(), TabMove::Moved);
        assert_eq!(tab_ids(&m), [0, 1, 2, 3, 4]);
        assert_eq!(m.active_index(), 0);
        assert_invariants(&m);
    }

    #[test]
    fn keyboard_move_past_a_collapsed_group_keeps_it_collapsed() {
        let mut m = manager_with(&[Some(0), Some(1), Some(1)]);
        force_collapse(&mut m, 1);
        assert_eq!(m.move_active_right(), TabMove::Moved);
        assert_eq!(m.group(g(1)).unwrap().collapse, GroupCollapse::Collapsed);
        assert_invariants(&m);
    }

    // ---- move_group ----

    #[test]
    fn a_group_moves_right_as_one_block() {
        let mut m = manager_with(&[None, Some(0), Some(0), None, None]);
        m.move_group(g(0), 3).unwrap();
        assert_eq!(tab_ids(&m), [0, 3, 4, 1, 2]);
        assert_eq!(members(&m), [None, None, None, Some(0), Some(0)]);
        assert_invariants(&m);
    }

    #[test]
    fn a_group_moves_left_as_one_block() {
        let mut m = manager_with(&[None, None, Some(0), Some(0)]);
        m.move_group(g(0), 0).unwrap();
        assert_eq!(tab_ids(&m), [2, 3, 0, 1]);
        assert_eq!(members(&m), [Some(0), Some(0), None, None]);
        assert_invariants(&m);
    }

    #[test]
    fn a_collapsed_group_takes_its_hidden_tabs_along() {
        let mut m = manager_with(&[None, Some(0), Some(0), None, None]);
        force_collapse(&mut m, 0);
        m.move_group(g(0), 2).unwrap();
        assert_eq!(tab_ids(&m), [0, 3, 1, 2, 4]);
        assert_eq!(m.group(g(0)).unwrap().collapse, GroupCollapse::Collapsed);
        assert_invariants(&m);
    }

    #[test]
    fn a_target_inside_another_group_snaps_to_its_nearer_end() {
        let layout = [Some(0), Some(0), None, Some(1), Some(1), Some(1)];
        // Between the first and second tab of group 1: nearer its start.
        let mut m = manager_with(&layout);
        m.move_group(g(0), 2).unwrap();
        assert_eq!(tab_ids(&m), [2, 0, 1, 3, 4, 5]);
        assert_invariants(&m);
        // Between its second and third: nearer its end.
        let mut m = manager_with(&layout);
        m.move_group(g(0), 3).unwrap();
        assert_eq!(tab_ids(&m), [2, 3, 4, 5, 0, 1]);
        assert_invariants(&m);
    }

    #[test]
    fn the_active_tab_stays_the_same_tab_whatever_moves() {
        // Inside the group.
        let mut m = manager_with(&[None, Some(0), Some(0), None]);
        m.switch_to(2).unwrap();
        m.move_group(g(0), 2).unwrap();
        assert_eq!(tab_ids(&m), [0, 3, 1, 2]);
        assert_eq!(active_id(&m), 2);
        assert_eq!(m.active_index(), 3);
        // Outside it.
        let mut m = manager_with(&[None, None, Some(0), Some(0)]);
        m.move_group(g(0), 0).unwrap();
        assert_eq!(active_id(&m), 0);
        assert_eq!(m.active_index(), 2);
    }

    #[test]
    fn leaving_the_group_where_it_is_is_ok_and_changes_nothing() {
        let mut m = manager_with(&[None, Some(0), Some(0), None]);
        m.move_group(g(0), 1).unwrap();
        assert_eq!(tab_ids(&m), [0, 1, 2, 3]);
        // A target that snaps back to where the block is.
        let mut m = manager_with(&[Some(0), None, Some(1), Some(1)]);
        m.move_group(g(0), 2).unwrap();
        assert_eq!(tab_ids(&m), [1, 0, 2, 3]);
        m.move_group(g(0), 2).unwrap();
        assert_eq!(tab_ids(&m), [1, 0, 2, 3]);
    }

    #[test]
    fn moving_a_missing_group_or_to_a_missing_place_is_an_error() {
        let mut m = manager_with(&[None, Some(0), None]);
        assert!(matches!(
            m.move_group(g(7), 0),
            Err(TabError::UnknownGroup(id)) if id == g(7)
        ));
        // Two tabs are outside the group: the block can start at 0, 1 or 2.
        assert!(m.move_group(g(0), 2).is_ok());
        assert!(matches!(
            m.move_group(g(0), 3),
            Err(TabError::IndexOutOfBounds { index: 3, count: 3 })
        ));
        assert_eq!(tab_ids(&m), [0, 2, 1]);
    }

    #[test]
    fn snapping_keeps_group_edges_ungrouped_places_and_both_ends() {
        let others = [None, Some(g(1)), Some(g(1)), Some(g(1)), None];
        for at in [0, 1, 4, 5] {
            assert_eq!(snap_to_group_boundary(&others, at), at);
        }
        assert_eq!(snap_to_group_boundary(&others, 2), 1, "nearer the start");
        assert_eq!(snap_to_group_boundary(&others, 3), 4, "nearer the end");
        assert_eq!(snap_to_group_boundary(&others, 99), 5, "past the end");
        // Between two different groups is an edge of both.
        let two = [Some(g(0)), Some(g(1))];
        assert_eq!(snap_to_group_boundary(&two, 1), 1);
        // A tie goes to the start.
        let even = [Some(g(0)), Some(g(0))];
        assert_eq!(snap_to_group_boundary(&even, 1), 0);
        assert_eq!(snap_to_group_boundary(&[], 0), 0);
    }
}
