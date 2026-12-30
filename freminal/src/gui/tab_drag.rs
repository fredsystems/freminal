// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The model of a tab that is being dragged along the tab strip.
//!
//! The tab bar drags tabs the way a browser does. The picked-up tab floats and
//! follows the pointer horizontally, clamped to the strip, and the slot it came
//! from is an empty gap. When the floating tab's centre crosses into a
//! neighbouring slot, that neighbour moves into the gap, so the gap is always
//! under the floating tab. Releasing drops the tab into the gap.
//!
//! Everything here is pure: it works on x positions, slot indices and the
//! frozen geometry of the strip, and draws nothing. Drawing is left to the tab
//! bar.
//!
//! # Slots and the crossing rule
//!
//! The strip shows a run of tabs of one width, `pitch` apart. Slot `i` of the
//! run is the span from its centre minus half a pitch to its centre plus half a
//! pitch. The gap moves from slot `i` to slot `i + 1` when the floating tab's
//! centre passes the midpoint between the two slot centres, which is the
//! boundary between their spans. A tab is thus never moved by a pointer that is
//! still over it: the centre of the floating tab, not the pointer, decides.
//!
//! # Runs with group chips
//!
//! A strip with groups shows chips among its tabs, and a chip is not as wide as
//! a tab. Its run is frozen as a list of [`FrozenEntry`] instead of a pitch:
//! each chip keeps the width it had at pickup. The floating tab then takes a
//! slot among the other entries, the gap, and the rule is the same one applied
//! to uneven widths: the gap moves past an entry when the floating tab's centre
//! passes the midpoint between the centres the floating tab would have on
//! either side of that entry. With every entry a tab this is exactly the
//! uniform rule above, which a strip with no groups keeps using without a list.
//!
//! The drop maps the gap to the index of the tab list the dragged tab ends at,
//! see [`TabDrag::drop_index`]; the tab list decides its group from its new
//! neighbours.

use std::ops::Range;

use conv2::ConvUtil;

use super::tab_groups::TabGroupId;
use super::tab_strip_entries::{StripEntries, StripEntry};
use super::tabs::{TabId, TabManager};
use freminal_common::tab_group::GroupCollapse;

/// How long a neighbour takes to slide into the gap, in seconds.
pub(super) const TAB_SLIDE_SECONDS: f32 = 0.1;

/// Where the slots of the shown run are: a left edge, a tab width and the
/// distance from one slot's left edge to the next (the width plus the gap
/// between tabs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Slots {
    /// The left edge of slot 0.
    pub(super) left: f32,
    /// The width of a tab.
    pub(super) width: f32,
    /// The distance between the left edges of neighbouring slots.
    pub(super) pitch: f32,
}

impl Slots {
    /// The left edge of slot `slot`.
    pub(super) fn slot_left(self, slot: usize) -> f32 {
        self.pitch
            .mul_add(slot.approx_as::<f32>().unwrap_or(f32::MAX), self.left)
    }

    /// The width of a strip of `run_len` slots, from the left edge of the
    /// first to the right edge of the last.
    pub(super) fn strip_width(self, run_len: usize) -> f32 {
        run_len.checked_sub(1).map_or(0.0, |last| {
            self.pitch
                .mul_add(last.approx_as::<f32>().unwrap_or(f32::MAX), self.width)
        })
    }
}

/// One entry of a frozen run that has chips among its tabs.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum FrozenEntry {
    /// A group's chip.
    Chip {
        /// The group the chip stands for.
        group: TabGroupId,
        /// Whether the group's tabs were hidden behind the chip.
        collapse: GroupCollapse,
        /// The width the chip was drawn at, held for the whole drag.
        width: f32,
        /// The indices of the group's tabs in the whole tab list.
        tabs: Range<usize>,
    },
    /// A tab that was shown.
    Tab {
        /// The tab's id: the drag follows the tab, not its position.
        id: TabId,
        /// The tab's index in the whole tab list.
        index: usize,
        /// The group the tab was in.
        group: Option<TabGroupId>,
    },
}

impl FrozenEntry {
    /// The group the entry belongs to: a chip's, or the tab's own if it has
    /// one.
    const fn group(&self) -> Option<TabGroupId> {
        match self {
            Self::Chip { group, .. } => Some(*group),
            Self::Tab { group, .. } => *group,
        }
    }

    /// The width of the entry in a run whose tabs are `tab_width` wide.
    const fn width(&self, tab_width: f32) -> f32 {
        match self {
            Self::Chip { width, .. } => *width,
            Self::Tab { .. } => tab_width,
        }
    }

    /// The index of the tab list a tab dropped just before this entry goes
    /// before: a tab's own index, or the first tab of a chip's group.
    const fn start(&self) -> usize {
        match self {
            Self::Chip { tabs, .. } => tabs.start,
            Self::Tab { index, .. } => *index,
        }
    }

    /// The index of the tab list a tab dropped just after this entry goes
    /// before. A tab's tabs end after it, and so do the hidden tabs of a
    /// collapsed chip; an expanded chip is followed by the tabs it leads, so a
    /// drop after it is a drop before them.
    const fn end(&self) -> usize {
        match self {
            Self::Chip {
                collapse: GroupCollapse::Collapsed,
                tabs,
                ..
            } => tabs.end,
            Self::Chip { tabs, .. } => tabs.start,
            Self::Tab { index, .. } => *index + 1,
        }
    }

    /// Whether this entry is still what the strip shows as `now`, with the
    /// window's tabs `tabs`. A tab is the same while it has the same id at the
    /// same index; a chip while it is the same group, in the same collapse
    /// state, within `tolerance` of its width, over the same tabs of the list.
    /// A tab's group is part of what it is.
    fn is_still(&self, now: Option<StripEntry>, tabs: &TabManager, tolerance: f32) -> bool {
        match (self, now) {
            (Self::Tab { id, index, group }, Some(StripEntry::Tab { index: now, .. })) => {
                *index == now
                    && tabs
                        .iter()
                        .nth(now)
                        .is_some_and(|tab| tab.id == *id && tab.group() == *group)
            }
            (
                Self::Chip {
                    group,
                    collapse,
                    width,
                    tabs: range,
                },
                Some(StripEntry::Chip {
                    group: now,
                    summary,
                    width: now_width,
                    ..
                }),
            ) => {
                let now_collapse = if summary.is_some() {
                    GroupCollapse::Collapsed
                } else {
                    GroupCollapse::Expanded
                };
                *group == now
                    && *collapse == now_collapse
                    && (*width - now_width).abs() <= tolerance
                    && tabs.group_tab_indices(now).as_ref() == Some(range)
            }
            _ => false,
        }
    }
}

/// What a drag's run is frozen as.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum DragGeometry {
    /// Every entry of the run is a tab, so [`TabDrag::slots`] and
    /// [`TabDrag::run`] are all there is to it. A strip with no groups is
    /// always this, and it allocates nothing.
    Tabs,
    /// The run has chips among its tabs: its entries, with the position of the
    /// dragged tab among them.
    Items {
        /// The entries of the run at pickup, in order, dragged tab included.
        entries: Vec<FrozenEntry>,
        /// The dragged tab's position in `entries`.
        from_pos: usize,
    },
    /// A group's chip is dragged, with the group's shown tabs: the entries of
    /// the run, and the block of them that floats.
    Block {
        /// The entries of the run at pickup, in order, the block included.
        entries: Vec<FrozenEntry>,
        /// The positions in `entries` of the block: the chip, and the tabs
        /// that are shown behind it, none while the group is collapsed.
        lifted: Range<usize>,
        /// The group the chip stands for.
        group: TabGroupId,
        /// The indices of the group's tabs in the whole tab list, hidden ones
        /// included.
        tabs: Range<usize>,
    },
}

/// Whether a group's chip may be picked up.
///
/// A block of the chip and its shown tabs is lifted whole, so an expanded
/// group is only lifted when every one of its tabs is in the shown run. A
/// collapsed group is its chip alone and always is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChipGrab {
    /// The chip can be picked up.
    Allowed,
    /// The chip stays where it is; a click on it still works.
    Refused,
}

/// Whether the chip entry `chip` of the run `visible` of `entries` may be
/// picked up. Any entry that is not a chip is refused.
pub(super) fn chip_grab(
    entries: &StripEntries,
    visible: &Range<usize>,
    chip: StripEntry,
    tabs: &TabManager,
) -> ChipGrab {
    let StripEntry::Chip { group, summary, .. } = chip else {
        return ChipGrab::Refused;
    };
    if summary.is_some() {
        return ChipGrab::Allowed;
    }
    match tabs.group_tab_indices(group) {
        Some(range)
            if entries.is_drawn(range.start, visible)
                && entries.is_drawn(range.end.saturating_sub(1), visible) =>
        {
            ChipGrab::Allowed
        }
        _ => ChipGrab::Refused,
    }
}

/// What a drop does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DragDrop {
    /// Move the dragged tab so that it ends at index `to`.
    Tab {
        /// The tab's final index.
        to: usize,
    },
    /// Move `group`'s tabs as a block so that the first ends at index `to`.
    Group {
        /// The group that was dragged.
        group: TabGroupId,
        /// The final index of the group's first tab.
        to: usize,
    },
}

impl DragGeometry {
    /// Freeze the run `visible` of `entries`, in which tab `from` is dragged.
    ///
    /// A strip without groups freezes to [`Self::Tabs`]. `None` if the strip
    /// does not draw tab `from` in the run.
    pub(super) fn freeze(
        entries: &StripEntries,
        visible: &Range<usize>,
        from: usize,
        tabs: &TabManager,
    ) -> Option<Self> {
        if !entries.has_groups() {
            return Some(Self::Tabs);
        }
        let frozen = freeze_run(entries, visible, tabs)?;
        let from_pos = frozen
            .iter()
            .position(|entry| matches!(entry, FrozenEntry::Tab { index, .. } if *index == from))?;
        Some(Self::Items {
            entries: frozen,
            from_pos,
        })
    }

    /// Freeze the run `visible` of `entries`, in which the chip of `group` is
    /// dragged with its shown tabs. `None` if the run does not hold the chip,
    /// or if the group is expanded and some of its tabs are not in the run.
    pub(super) fn freeze_block(
        entries: &StripEntries,
        visible: &Range<usize>,
        group: TabGroupId,
        tabs: &TabManager,
    ) -> Option<Self> {
        let frozen = freeze_run(entries, visible, tabs)?;
        let range = tabs.group_tab_indices(group)?;
        let chip = frozen
            .iter()
            .position(|entry| matches!(entry, FrozenEntry::Chip { group: g, .. } if *g == group))?;
        let collapsed = matches!(
            frozen.get(chip)?,
            FrozenEntry::Chip {
                collapse: GroupCollapse::Collapsed,
                ..
            }
        );
        let shown = if collapsed {
            0
        } else {
            frozen
                .get(chip + 1..)
                .unwrap_or_default()
                .iter()
                .take_while(
                    |entry| matches!(entry, FrozenEntry::Tab { group: g, .. } if *g == Some(group)),
                )
                .count()
        };
        if !collapsed && shown != range.len() {
            return None;
        }
        Some(Self::Block {
            entries: frozen,
            lifted: chip..chip + 1 + shown,
            group,
            tabs: range,
        })
    }
}

/// The entries `visible` of `entries`, frozen. `None` if one is not there, or
/// is a tab or a chip the window no longer has.
fn freeze_run(
    entries: &StripEntries,
    visible: &Range<usize>,
    tabs: &TabManager,
) -> Option<Vec<FrozenEntry>> {
    visible
        .clone()
        .map(|item| match entries.entry(item)? {
            StripEntry::Chip {
                group,
                summary,
                width,
                ..
            } => {
                let collapse = if summary.is_some() {
                    GroupCollapse::Collapsed
                } else {
                    GroupCollapse::Expanded
                };
                Some(FrozenEntry::Chip {
                    group,
                    collapse,
                    width,
                    tabs: tabs.group_tab_indices(group)?,
                })
            }
            StripEntry::Tab { index, .. } => {
                let tab = tabs.iter().nth(index)?;
                Some(FrozenEntry::Tab {
                    id: tab.id,
                    index,
                    group: tab.group(),
                })
            }
        })
        .collect()
}

/// A tab picked up by the pointer, and the geometry the drag is frozen to.
///
/// The run and the slot geometry are those of the frame the tab was picked up
/// in. They stay fixed for the whole drag, so the slots do not move under the
/// pointer; a strip that no longer matches them cancels the drag instead.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TabDrag {
    /// The dragged tab's index in the whole tab list.
    pub(super) from: usize,
    /// The pointer's x minus the tab's left edge at pickup, so the tab does
    /// not jump under the pointer.
    pub(super) grab_offset: f32,
    /// The entries the strip showed at pickup, as indices into the strip's
    /// entries. With [`DragGeometry::Tabs`] an entry is a tab, so these are
    /// indices into the whole tab list.
    pub(super) run: Range<usize>,
    /// With [`DragGeometry::Tabs`], the id of each tab of the run at pickup,
    /// in order; empty otherwise, when the entries carry the ids. The dragged
    /// tab is the one at [`Self::start_slot`]. An index names a position, and
    /// tabs move under it (one before the run is closed, the list is reordered
    /// by a shortcut), so the drag follows the ids: it goes on only while the
    /// tabs at the run's indices are these.
    pub(super) run_ids: Vec<TabId>,
    /// The slots of the run at pickup. With [`DragGeometry::Items`] only the
    /// left edge, the tab width and the gap between entries are meaningful.
    pub(super) slots: Slots,
    /// What the run was frozen as.
    pub(super) geometry: DragGeometry,
    /// The height of a tab at pickup.
    pub(super) height: f32,
    /// The last x the pointer was seen at, kept for the frames on which the
    /// pointer is outside the window and egui reports no position.
    pub(super) pointer_x: f32,
}

/// Whether the press of a cancelled drag is still down.
///
/// A drag cancelled while the primary button is held (Escape, or a strip that
/// changed under it) leaves the rest of the press behind: the motion and the
/// release that follow are not the terminal's. The bar owns the pointer until
/// the button comes up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum CancelledPress {
    /// A drag was cancelled and the button is still down.
    Held,
    /// No cancelled press is down.
    #[default]
    Clear,
}

/// Where a drag's floating tab is, and the slot the gap is in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct DragPlacement {
    /// The left edge of the floating tab, held inside the strip.
    pub(super) floating_left: f32,
    /// The slot the gap is in, counted from the first slot of the run.
    pub(super) gap: usize,
}

/// The left edge of each entry of a run for one position of the gap.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum EntryLefts {
    /// A run of tabs: an entry's slot follows from the slot rule, and nothing
    /// is stored.
    Uniform {
        /// The slots of the run.
        slots: Slots,
        /// The slot the dragged tab started in.
        from_pos: usize,
        /// The slot the gap is in.
        gap: usize,
    },
    /// A run with chips: the left edge of each entry, in run order.
    Items(Vec<f32>),
    /// A run with a lifted block: the left edge of each entry in run order,
    /// the block's own at the slot the gap is in, and the left edge of each
    /// slot, in order from the left.
    Block {
        /// The left edge of each entry, in run order.
        lefts: Vec<f32>,
        /// The left edge of each slot: every entry outside the block, and the
        /// block's own slot.
        slots: Vec<f32>,
    },
}

impl EntryLefts {
    /// The left edge of the entry at position `run_pos` of the run.
    pub(super) fn of(&self, run_pos: usize) -> f32 {
        match self {
            Self::Uniform {
                slots,
                from_pos,
                gap,
            } => slots.slot_left(slot_of(run_pos, *from_pos, *gap)),
            Self::Items(lefts) | Self::Block { lefts, .. } => {
                lefts.get(run_pos).copied().unwrap_or(0.0)
            }
        }
    }

    /// Call `visit` with the left edge of every slot of a run of `run_len`
    /// but the first, in order from the left: where the strip's dividers are,
    /// each half a gap to the left of one.
    pub(super) fn for_each_slot_after_the_first(&self, run_len: usize, mut visit: impl FnMut(f32)) {
        match self {
            Self::Uniform { slots, .. } => {
                for slot in 1..run_len {
                    visit(slots.slot_left(slot));
                }
            }
            Self::Items(lefts) => {
                // Every entry holds one slot, and the dragged tab's own sits
                // at the gap: the entries' left edges are the slots' edges.
                let mut slot_lefts = lefts.clone();
                slot_lefts.sort_by(f32::total_cmp);
                for left in slot_lefts.into_iter().skip(1) {
                    visit(left);
                }
            }
            Self::Block { slots, .. } => {
                for left in slots.iter().skip(1) {
                    visit(*left);
                }
            }
        }
    }
}

impl TabDrag {
    /// The slot the dragged tab started in: its position in the run.
    pub(super) const fn start_slot(&self) -> usize {
        match &self.geometry {
            DragGeometry::Tabs => self.from.saturating_sub(self.run.start),
            DragGeometry::Items { from_pos, .. } => *from_pos,
            DragGeometry::Block { lifted, .. } => lifted.start,
        }
    }

    /// Whether the tab at `index` of the whole list floats with the pointer.
    pub(super) fn carries_tab(&self, index: usize) -> bool {
        match &self.geometry {
            DragGeometry::Block { tabs, .. } => tabs.contains(&index),
            DragGeometry::Tabs | DragGeometry::Items { .. } => index == self.from,
        }
    }

    /// Whether the chip of `group` floats with the pointer.
    pub(super) fn carries_chip(&self, group: TabGroupId) -> bool {
        matches!(&self.geometry, DragGeometry::Block { group: lifted, .. } if *lifted == group)
    }

    /// The width of what floats with the pointer: a tab, or a lifted block.
    fn floating_width(&self) -> f32 {
        match &self.geometry {
            DragGeometry::Tabs | DragGeometry::Items { .. } => self.slots.width,
            DragGeometry::Block {
                entries, lifted, ..
            } => block_width(entries, lifted, self.slots.width, self.spacing()),
        }
    }

    /// The gap between neighbouring entries of the run.
    fn spacing(&self) -> f32 {
        self.slots.pitch - self.slots.width
    }

    /// The width of the strip of the run, from the left edge of the first
    /// slot to the right edge of the last.
    pub(super) fn strip_width(&self) -> f32 {
        match &self.geometry {
            DragGeometry::Tabs => self.slots.strip_width(self.run.len()),
            DragGeometry::Items { entries, .. } | DragGeometry::Block { entries, .. } => {
                let gap = self.spacing();
                let widths: f32 = entries
                    .iter()
                    .map(|entry| entry.width(self.slots.width))
                    .sum();
                gap.mul_add(
                    entries
                        .len()
                        .saturating_sub(1)
                        .approx_as::<f32>()
                        .unwrap_or(f32::MAX),
                    widths,
                )
            }
        }
    }

    /// Where the floating tab is and where the gap is, for the pointer's last
    /// x, with the strip's first slot at `strip_left`.
    ///
    /// The strip spans [`Self::strip_width`] from `strip_left`, which is how
    /// this derives its right edge. The caller must have allocated the strip
    /// at exactly that width, as the strip draw does, so a change to how the
    /// strip is allocated has to change both. The left edge the drag froze at
    /// pickup is `self.slots.left`; the strip draws from where the layout puts
    /// it now, so it passes that.
    pub(super) fn placement(&self, strip_left: f32) -> DragPlacement {
        let slots = Slots {
            left: strip_left,
            ..self.slots
        };
        let floating = floating_left(
            self.pointer_x,
            self.grab_offset,
            strip_left,
            strip_left + self.strip_width(),
            self.floating_width(),
        );
        let centre = floating + self.floating_width() / 2.0;
        let gap = match &self.geometry {
            DragGeometry::Tabs => gap_slot(centre, slots, self.run.len()),
            DragGeometry::Items { entries, from_pos } => {
                item_gap(entries, *from_pos, slots, centre)
            }
            DragGeometry::Block {
                entries, lifted, ..
            } => block_gap(entries, lifted, slots, centre),
        };
        DragPlacement {
            floating_left: floating,
            gap,
        }
    }

    /// Where every entry of the run sits while the gap is in slot `gap`: the
    /// entries around the gap, and the dragged tab's own entry at the gap
    /// itself. `slots` has the strip's current left edge.
    pub(super) fn lefts(&self, slots: Slots, gap: usize) -> EntryLefts {
        match &self.geometry {
            DragGeometry::Tabs => EntryLefts::Uniform {
                slots,
                from_pos: self.start_slot(),
                gap,
            },
            DragGeometry::Items { entries, from_pos } => {
                EntryLefts::Items(item_lefts(entries, *from_pos, gap, slots))
            }
            DragGeometry::Block {
                entries, lifted, ..
            } => block_lefts(entries, lifted, gap, slots),
        }
    }

    /// The index of the tab list the dragged tab ends at when it is dropped
    /// with the gap in slot `gap`: the `to` of a reorder. `None` when that is
    /// where it already is, so nothing is sent.
    ///
    /// The list decides the dragged tab's group from the tabs next to its new
    /// place.
    pub(super) fn drop_index(&self, gap: usize) -> Option<usize> {
        match &self.geometry {
            DragGeometry::Tabs => (gap != self.start_slot()).then_some(self.run.start + gap),
            DragGeometry::Items { entries, from_pos } => drop_index_among(entries, *from_pos, gap),
            DragGeometry::Block { .. } => None,
        }
    }

    /// What dropping with the gap in slot `gap` asks for, or `None` when that
    /// leaves the dragged tab, or group, where it is.
    pub(super) fn drop_of(&self, gap: usize) -> Option<DragDrop> {
        match &self.geometry {
            DragGeometry::Block {
                entries,
                lifted,
                group,
                tabs,
            } => block_drop(entries, lifted, tabs, gap)
                .map(|to| DragDrop::Group { group: *group, to }),
            DragGeometry::Tabs | DragGeometry::Items { .. } => {
                self.drop_index(gap).map(|to| DragDrop::Tab { to })
            }
        }
    }

    /// Whether the strip still shows what the drag froze, entry by entry:
    /// the same tabs, and the same chips of the same groups, widths and
    /// collapse states. A drag of [`DragGeometry::Tabs`] has nothing but the
    /// run's tabs to compare, which the caller does by id.
    pub(super) fn follows(
        &self,
        entries: &StripEntries,
        tabs: &TabManager,
        tolerance: f32,
    ) -> bool {
        let (DragGeometry::Items {
            entries: frozen, ..
        }
        | DragGeometry::Block {
            entries: frozen, ..
        }) = &self.geometry
        else {
            return true;
        };
        frozen.len() == self.run.len()
            && frozen.iter().enumerate().all(|(pos, entry)| {
                entry.is_still(entries.entry(self.run.start + pos), tabs, tolerance)
            })
    }
}

/// The slot the gap is in, for a run of `entries` whose dragged tab is at
/// `from_pos`, given the x of the floating tab's centre.
///
/// The floating tab's slot is a tab wide, `slots.width`; the entries are
/// `slots.pitch - slots.width` apart. Its centre when the gap is in slot `n` is
/// the one it has after the `n` entries (the dragged tab's own excluded) that
/// come before it, and the gap moves on past an entry when the floating
/// centre reaches the midpoint between that centre and the next.
///
/// The one exception is the gap right after the expanded chip of a group the
/// dragged tab is not in, which is skipped.
pub(super) fn item_gap(
    entries: &[FrozenEntry],
    from_pos: usize,
    slots: Slots,
    floating_centre: f32,
) -> usize {
    let spacing = slots.pitch - slots.width;
    let mut centre = slots.left + slots.width / 2.0;
    let mut gap: usize = 0;
    let others = || {
        entries
            .iter()
            .enumerate()
            .filter(|(pos, _)| *pos != from_pos)
            .map(|(_, entry)| entry)
    };
    for entry in others() {
        let step = entry.width(slots.width) + spacing;
        if floating_centre >= centre + step / 2.0 {
            centre += step;
            gap += 1;
        } else {
            break;
        }
    }
    // The gap right after the expanded chip of a group the dragged tab is not
    // in is not offered: a tab dropped there would be placed before the chip,
    // outside the group, while the gap is drawn inside the group's run. The
    // nearer allowed gap is before the chip, or after the group's first tab.
    let dragged_group = entries.get(from_pos).and_then(FrozenEntry::group);
    let after_foreign_chip = gap
        .checked_sub(1)
        .and_then(|before| others().nth(before))
        .is_some_and(|entry| {
            matches!(
                entry,
                FrozenEntry::Chip {
                    group,
                    collapse: GroupCollapse::Expanded,
                    ..
                } if Some(group) != dragged_group.as_ref()
            )
        });
    if !after_foreign_chip {
        return gap;
    }
    // The floating centre of the allowed gap before the chip is a step of the
    // chip left of `centre`; that of the gap after it is a step of the next
    // entry right of it. The floating centre goes to the nearer.
    let step_of = |entry: &FrozenEntry| entry.width(slots.width) + spacing;
    let before_step = others().nth(gap - 1).map_or(0.0, step_of);
    match others().nth(gap).map(step_of) {
        Some(after_step) if floating_centre >= centre + (after_step - before_step) / 2.0 => gap + 1,
        _ => gap - 1,
    }
}

/// How far right of the strip's left edge the entry at `from_pos` sits when
/// nothing has moved: the width of the entries before it, and the `spacing`
/// after each.
pub(super) fn items_lead(
    entries: &[FrozenEntry],
    from_pos: usize,
    tab_width: f32,
    spacing: f32,
) -> f32 {
    entries
        .iter()
        .take(from_pos)
        .map(|entry| entry.width(tab_width) + spacing)
        .sum()
}

/// The left edge of every entry of the run, in run order, while the gap is in
/// slot `gap`: the entries other than the dragged one in order, with the
/// dragged tab's own slot, a tab wide, inserted before the `gap`th of them.
/// The dragged tab's entry takes the left edge of that slot.
pub(super) fn item_lefts(
    entries: &[FrozenEntry],
    from_pos: usize,
    gap: usize,
    slots: Slots,
) -> Vec<f32> {
    let spacing = slots.pitch - slots.width;
    let mut lefts = vec![0.0; entries.len()];
    let mut x = slots.left;
    let mut others = entries
        .iter()
        .enumerate()
        .filter(|(pos, _)| *pos != from_pos);
    for slot in 0..entries.len() {
        let (pos, width) = if slot == gap {
            (Some(from_pos), slots.width)
        } else {
            match others.next() {
                Some((pos, entry)) => (Some(pos), entry.width(slots.width)),
                None => (None, 0.0),
            }
        };
        if let Some(left) = pos.and_then(|pos| lefts.get_mut(pos)) {
            *left = x;
        }
        x += width + spacing;
    }
    lefts
}

/// [`TabDrag::drop_index`] for a run of `entries` whose dragged tab is at
/// `from_pos`.
///
/// A tab dropped in the gap in slot `gap` lands before the entry that follows
/// the gap: before a tab, before that tab; before a chip, before the first tab
/// of its group. With no entry after the gap it lands after the last other
/// entry's tabs, a collapsed chip's hidden tabs included. The tab's own
/// removal shifts the index of everything after it down by one.
pub(super) fn drop_index_among(
    entries: &[FrozenEntry],
    from_pos: usize,
    gap: usize,
) -> Option<usize> {
    let FrozenEntry::Tab { index: from, .. } = entries.get(from_pos)? else {
        return None;
    };
    let others = || {
        entries
            .iter()
            .enumerate()
            .filter(|(pos, _)| *pos != from_pos)
            .map(|(_, entry)| entry)
    };
    let before = others().nth(gap).map_or_else(
        || others().next_back().map_or(*from, FrozenEntry::end),
        FrozenEntry::start,
    );
    let to = if before > *from { before - 1 } else { before };
    (to != *from).then_some(to)
}

/// The entries of a run that are not in the lifted block, in order.
fn outside<'a>(
    entries: &'a [FrozenEntry],
    lifted: &'a Range<usize>,
) -> impl DoubleEndedIterator<Item = (usize, &'a FrozenEntry)> + Clone {
    entries
        .iter()
        .enumerate()
        .filter(|(pos, _)| !lifted.contains(pos))
}

/// The width of the lifted block: its entries and the `spacing` between them.
fn block_width(
    entries: &[FrozenEntry],
    lifted: &Range<usize>,
    tab_width: f32,
    spacing: f32,
) -> f32 {
    let widths: f32 = entries
        .get(lifted.clone())
        .unwrap_or_default()
        .iter()
        .map(|entry| entry.width(tab_width))
        .sum();
    spacing.mul_add(
        lifted
            .len()
            .saturating_sub(1)
            .approx_as::<f32>()
            .unwrap_or(f32::MAX),
        widths,
    )
}

/// Whether the lifted block may sit before the entry `point` of `others`, the
/// entries outside it. It may not between two entries of one group, which
/// would split the group; the two ends of the run, and every edge between
/// groups and between ungrouped tabs, are fine.
fn block_may_sit_at(others: &[&FrozenEntry], point: usize) -> bool {
    let Some(before) = point.checked_sub(1).and_then(|i| others.get(i)) else {
        return true;
    };
    let Some(after) = others.get(point) else {
        return true;
    };
    match (before.group(), after.group()) {
        (Some(left), Some(right)) => left != right,
        _ => true,
    }
}

/// The slot the gap is in while a block is lifted, given the x of the
/// floating block's centre.
///
/// The gap is one of the places a block may sit (see [`block_may_sit_at`]),
/// counted from the first entry outside the block, and it is the one whose
/// centre for the block is nearest `floating_centre`; the nearer of two
/// equally near ones is the left. With every entry a tab and no groups that is
/// the midpoint rule of [`gap_slot`].
pub(super) fn block_gap(
    entries: &[FrozenEntry],
    lifted: &Range<usize>,
    slots: Slots,
    floating_centre: f32,
) -> usize {
    let spacing = slots.pitch - slots.width;
    let half = block_width(entries, lifted, slots.width, spacing) / 2.0;
    let others: Vec<&FrozenEntry> = outside(entries, lifted).map(|(_, entry)| entry).collect();
    let mut left = slots.left;
    let mut best = 0;
    let mut best_distance = (floating_centre - (left + half)).abs();
    for (point, entry) in others.iter().enumerate().map(|(i, entry)| (i + 1, entry)) {
        left += entry.width(slots.width) + spacing;
        if !block_may_sit_at(&others, point) {
            continue;
        }
        let distance = (floating_centre - (left + half)).abs();
        if distance < best_distance {
            best = point;
            best_distance = distance;
        }
    }
    best
}

/// Where every entry of the run is while a block is lifted and the gap is in
/// slot `gap`: the entries outside the block in order, with the block's slot
/// before the `gap`th of them, and the block's own entries laid out inside it.
pub(super) fn block_lefts(
    entries: &[FrozenEntry],
    lifted: &Range<usize>,
    gap: usize,
    slots: Slots,
) -> EntryLefts {
    let spacing = slots.pitch - slots.width;
    let width = block_width(entries, lifted, slots.width, spacing);
    let mut lefts = vec![0.0; entries.len()];
    let mut slot_lefts = Vec::with_capacity(entries.len());
    let mut x = slots.left;
    let mut others = outside(entries, lifted);
    for slot in 0..=entries.len().saturating_sub(lifted.len()) {
        if slot == gap {
            slot_lefts.push(x);
            let mut inside = x;
            for pos in lifted.clone() {
                if let (Some(left), Some(entry)) = (lefts.get_mut(pos), entries.get(pos)) {
                    *left = inside;
                    inside += entry.width(slots.width) + spacing;
                }
            }
            x += width + spacing;
        }
        if let Some((pos, entry)) = others.next() {
            slot_lefts.push(x);
            if let Some(left) = lefts.get_mut(pos) {
                *left = x;
            }
            x += entry.width(slots.width) + spacing;
        }
    }
    EntryLefts::Block {
        lefts,
        slots: slot_lefts,
    }
}

/// The final index of the first tab of the lifted group when it is dropped
/// with the gap in slot `gap`, as `move_group` takes it; `None` when that is
/// where the group already is. `tabs` is the group's tabs in the whole list.
///
/// The block lands before the entry that follows the gap, as a tab does (see
/// [`drop_index_among`]), or after the last entry outside it. The index counts
/// the tabs outside the group, so the group's own tabs are not counted when
/// they come first.
pub(super) fn block_drop(
    entries: &[FrozenEntry],
    lifted: &Range<usize>,
    tabs: &Range<usize>,
    gap: usize,
) -> Option<usize> {
    let before = outside(entries, lifted).nth(gap).map_or_else(
        || {
            outside(entries, lifted)
                .next_back()
                .map_or(tabs.start, |(_, entry)| entry.end())
        },
        |(_, entry)| entry.start(),
    );
    let to = if before > tabs.start {
        before.saturating_sub(tabs.len())
    } else {
        before
    };
    (to != tabs.start).then_some(to)
}

/// The left edge of the floating tab: the pointer's x less where the tab was
/// grabbed, held so the tab stays inside the strip, which spans from
/// `strip_left` to `strip_right`.
///
/// A strip narrower than the tab pins the tab to its left edge.
pub(super) fn floating_left(
    pointer_x: f32,
    grab_offset: f32,
    strip_left: f32,
    strip_right: f32,
    tab_width: f32,
) -> f32 {
    let furthest = (strip_right - tab_width).max(strip_left);
    (pointer_x - grab_offset).max(strip_left).min(furthest)
}

/// The slot the gap is in, given the x of the floating tab's centre: the slot
/// whose span holds it, held to the run's `run_len` slots.
///
/// The boundary between two neighbouring slots is the midpoint of their
/// centres, so a one-slot move needs the centre to travel half a pitch.
pub(super) fn gap_slot(floating_centre: f32, slots: Slots, run_len: usize) -> usize {
    let Some(last) = run_len.checked_sub(1) else {
        return 0;
    };
    // The distance from the left edge of slot 0's span, which lies half the
    // gap to the left of the tab.
    let from_span_start = floating_centre - slots.left + (slots.pitch - slots.width) / 2.0;
    if from_span_start.is_nan() || from_span_start <= 0.0 || slots.pitch <= 0.0 {
        return 0;
    }
    (from_span_start / slots.pitch)
        .floor()
        .approx_as::<usize>()
        .unwrap_or(last)
        .min(last)
}

/// The slot the tab at position `run_pos` of the run sits in while tab
/// `from_pos` is dragged and the gap is in slot `gap`.
///
/// The dragged tab itself is in the gap. Every tab between the dragged tab's
/// slot and the gap shifts one slot toward the dragged tab's slot; the others
/// stay.
pub(super) const fn slot_of(run_pos: usize, from_pos: usize, gap: usize) -> usize {
    if run_pos == from_pos {
        gap
    } else if from_pos < run_pos && run_pos <= gap {
        run_pos - 1
    } else if gap <= run_pos && run_pos < from_pos {
        run_pos + 1
    } else {
        run_pos
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Five slots of 100 points, 110 apart, from x = 20.
    const SLOTS: Slots = Slots {
        left: 20.0,
        width: 100.0,
        pitch: 110.0,
    };
    const RUN_LEN: usize = 5;

    /// The x of the floating centre that sits at the boundary after `slot`:
    /// the midpoint of the centres of `slot` and the next one.
    fn boundary_after(slot: usize) -> f32 {
        SLOTS.slot_left(slot) + SLOTS.width / 2.0 + SLOTS.pitch / 2.0
    }

    /// A drag of the tab in slot 2 of [`SLOTS`], grabbed 40 points from its
    /// left edge, with the pointer at `pointer_x`.
    fn drag_with_pointer_at(pointer_x: f32) -> TabDrag {
        TabDrag {
            from: 2,
            grab_offset: 40.0,
            run: 0..RUN_LEN,
            run_ids: Vec::new(),
            slots: SLOTS,
            geometry: DragGeometry::Tabs,
            height: 28.0,
            pointer_x,
        }
    }

    #[test]
    fn the_placement_has_the_gap_under_the_floating_tab() {
        // The pointer is over the tab's own slot, at the grab offset.
        let own = drag_with_pointer_at(SLOTS.slot_left(2) + 40.0).placement(SLOTS.left);
        assert!((own.floating_left - SLOTS.slot_left(2)).abs() < f32::EPSILON);
        assert_eq!(own.gap, 2);

        // Dragged a pitch to the right, the tab is in the next slot.
        let next =
            drag_with_pointer_at(SLOTS.slot_left(2) + 40.0 + SLOTS.pitch).placement(SLOTS.left);
        assert!((next.floating_left - SLOTS.slot_left(3)).abs() < f32::EPSILON);
        assert_eq!(next.gap, 3);
    }

    #[test]
    fn the_placement_holds_the_tab_and_the_gap_inside_the_strip_at_both_ends() {
        let far_left = drag_with_pointer_at(-500.0).placement(SLOTS.left);
        assert!((far_left.floating_left - SLOTS.left).abs() < f32::EPSILON);
        assert_eq!(far_left.gap, 0);

        // The last tab's right edge is the strip's: left + strip width.
        let far_right = drag_with_pointer_at(5000.0).placement(SLOTS.left);
        assert!((far_right.floating_left - SLOTS.slot_left(RUN_LEN - 1)).abs() < f32::EPSILON);
        assert_eq!(far_right.gap, RUN_LEN - 1);
    }

    #[test]
    fn the_placement_follows_the_strip_left_it_is_given() {
        // The strip drawn 80 points right of where the drag froze its slots,
        // more than half a pitch.
        let moved = 80.0;
        let drag = drag_with_pointer_at(SLOTS.slot_left(2) + 40.0);
        let placement = drag.placement(SLOTS.left + moved);
        // The pointer has not moved, so the tab is now 80 points left of its
        // slot, and the gap is where that puts its centre.
        assert!((placement.floating_left - SLOTS.slot_left(2)).abs() < f32::EPSILON);
        assert_eq!(placement.gap, 1);
        // And the far left of the strip is the strip's left, not the frozen one.
        let pinned = drag_with_pointer_at(-500.0).placement(SLOTS.left + moved);
        assert!((pinned.floating_left - (SLOTS.left + moved)).abs() < f32::EPSILON);
    }

    #[test]
    fn slots_are_a_pitch_apart_and_the_strip_ends_at_the_last_tab() {
        assert!((SLOTS.slot_left(0) - 20.0).abs() < f32::EPSILON);
        assert!((SLOTS.slot_left(3) - 350.0).abs() < f32::EPSILON);
        // Four pitches and a width: 4 * 110 + 100.
        assert!((SLOTS.strip_width(RUN_LEN) - 540.0).abs() < f32::EPSILON);
        assert!((SLOTS.strip_width(1) - 100.0).abs() < f32::EPSILON);
        assert!(SLOTS.strip_width(0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_floating_tab_follows_the_pointer_by_the_grab_offset() {
        let left = floating_left(300.0, 40.0, 20.0, 560.0, 100.0);
        assert!((left - 260.0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_floating_tab_is_held_inside_the_strip_at_both_ends() {
        // Far left of the strip: the tab sits at the strip's left edge.
        let left = floating_left(-500.0, 40.0, 20.0, 560.0, 100.0);
        assert!((left - 20.0).abs() < f32::EPSILON, "left end, got {left}");
        // Far right: the tab's right edge is the strip's right edge.
        let right = floating_left(5000.0, 40.0, 20.0, 560.0, 100.0);
        assert!(
            (right - 460.0).abs() < f32::EPSILON,
            "right end, got {right}"
        );
        // Exactly at the limits it is not moved.
        let at_left = floating_left(60.0, 40.0, 20.0, 560.0, 100.0);
        assert!((at_left - 20.0).abs() < f32::EPSILON);
        let at_right = floating_left(500.0, 40.0, 20.0, 560.0, 100.0);
        assert!((at_right - 460.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_strip_narrower_than_the_tab_pins_the_tab_to_its_left_edge() {
        let left = floating_left(100.0, 10.0, 20.0, 70.0, 100.0);
        assert!((left - 20.0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_gap_stays_where_the_tab_started_until_the_centre_crosses_the_midpoint() {
        // Tab 2 is picked up: its own centre and a little either side of it.
        let centre = SLOTS.slot_left(2) + SLOTS.width / 2.0;
        for offset in [-50.0, -10.0, 0.0, 10.0, 50.0] {
            assert_eq!(
                gap_slot(centre + offset, SLOTS, RUN_LEN),
                2,
                "offset {offset}"
            );
        }
        // Just short of each neighbouring boundary it is still slot 2.
        assert_eq!(gap_slot(boundary_after(2) - 0.01, SLOTS, RUN_LEN), 2);
        assert_eq!(gap_slot(boundary_after(1) + 0.01, SLOTS, RUN_LEN), 2);
    }

    #[test]
    fn crossing_one_midpoint_moves_the_gap_one_slot() {
        assert_eq!(gap_slot(boundary_after(2) + 0.01, SLOTS, RUN_LEN), 3);
        assert_eq!(gap_slot(boundary_after(1) - 0.01, SLOTS, RUN_LEN), 1);
        // And the next boundary one more.
        assert_eq!(gap_slot(boundary_after(3) - 0.01, SLOTS, RUN_LEN), 3);
        assert_eq!(gap_slot(boundary_after(3) + 0.01, SLOTS, RUN_LEN), 4);
    }

    /// The neighbour moves once the dragged tab's centre has travelled half a
    /// pitch, which is the neighbour's own left edge when the tabs touch.
    #[test]
    fn the_midpoint_is_half_a_pitch_from_the_slot_centre() {
        let centre = SLOTS.slot_left(2) + SLOTS.width / 2.0;
        assert!((boundary_after(2) - (centre + SLOTS.pitch / 2.0)).abs() < f32::EPSILON);
    }

    #[test]
    fn dragging_past_either_end_of_the_run_keeps_the_gap_in_the_run() {
        assert_eq!(gap_slot(100_000.0, SLOTS, RUN_LEN), RUN_LEN - 1);
        assert_eq!(gap_slot(-100_000.0, SLOTS, RUN_LEN), 0);
        assert_eq!(gap_slot(f32::NAN, SLOTS, RUN_LEN), 0);
        assert_eq!(gap_slot(f32::INFINITY, SLOTS, RUN_LEN), RUN_LEN - 1);
    }

    #[test]
    fn an_empty_or_degenerate_run_has_its_gap_in_slot_zero() {
        assert_eq!(gap_slot(300.0, SLOTS, 0), 0);
        let flat = Slots {
            pitch: 0.0,
            ..SLOTS
        };
        assert_eq!(gap_slot(300.0, flat, RUN_LEN), 0);
    }

    #[test]
    fn a_neighbour_between_the_tab_and_a_gap_to_its_right_shifts_left() {
        // Tab 1 dragged to slot 3: tabs 2 and 3 move into slots 1 and 2.
        let slots: Vec<usize> = (0..RUN_LEN).map(|pos| slot_of(pos, 1, 3)).collect();
        assert_eq!(slots, [0, 3, 1, 2, 4]);
    }

    #[test]
    fn a_neighbour_between_the_tab_and_a_gap_to_its_left_shifts_right() {
        // Tab 3 dragged to slot 1: tabs 1 and 2 move into slots 2 and 3.
        let slots: Vec<usize> = (0..RUN_LEN).map(|pos| slot_of(pos, 3, 1)).collect();
        assert_eq!(slots, [0, 2, 3, 1, 4]);
    }

    #[test]
    fn with_the_gap_where_the_tab_started_nothing_moves() {
        for from in 0..RUN_LEN {
            let slots: Vec<usize> = (0..RUN_LEN).map(|pos| slot_of(pos, from, from)).collect();
            assert_eq!(slots, [0, 1, 2, 3, 4]);
        }
    }

    /// Every tab has a slot of its own, whatever the pickup and the gap.
    #[test]
    fn every_tab_gets_a_slot_of_its_own() {
        for from in 0..RUN_LEN {
            for gap in 0..RUN_LEN {
                let mut taken: Vec<usize> =
                    (0..RUN_LEN).map(|pos| slot_of(pos, from, gap)).collect();
                taken.sort_unstable();
                assert_eq!(taken, [0, 1, 2, 3, 4], "from {from}, gap {gap}");
            }
        }
    }

    #[test]
    fn one_crossing_moves_exactly_one_neighbour_into_the_gap() {
        // Tab 2 dragged right across the boundary to slot 3: only tab 3 moves,
        // into slot 2, the slot tab 2 left.
        let gap = gap_slot(boundary_after(2) + 0.01, SLOTS, RUN_LEN);
        let slots: Vec<usize> = (0..RUN_LEN).map(|pos| slot_of(pos, 2, gap)).collect();
        assert_eq!(slots, [0, 1, 3, 2, 4]);
    }

    #[test]
    fn the_dragged_tabs_position_is_its_index_less_the_run_start() {
        let drag = TabDrag {
            from: 5,
            grab_offset: 10.0,
            run: 3..8,
            run_ids: (3..8).map(TabId::offset).collect(),
            slots: SLOTS,
            geometry: DragGeometry::Tabs,
            height: 30.0,
            pointer_x: 0.0,
        };
        assert_eq!(drag.start_slot(), 2);
    }

    // ── runs with chips ──────────────────────────────────────────────────

    use crate::gui::program_status_watch::refresh_program_status;
    use crate::gui::tab_groups::test_support::{force_collapse, manager_with, members};
    use crate::gui::tab_strip_entries::StripBuffers;
    use freminal_common::themes;

    fn tab(index: usize) -> FrozenEntry {
        FrozenEntry::Tab {
            id: TabId::offset(u64::try_from(index).expect("a small index")),
            index,
            group: None,
        }
    }

    /// A tab shown inside the group `raw`.
    fn member(index: usize, raw: u64) -> FrozenEntry {
        FrozenEntry::Tab {
            id: TabId::offset(u64::try_from(index).expect("a small index")),
            index,
            group: Some(TabGroupId::from_raw(raw)),
        }
    }

    fn chip(raw: u64, collapse: GroupCollapse, width: f32, tabs: Range<usize>) -> FrozenEntry {
        FrozenEntry::Chip {
            group: TabGroupId::from_raw(raw),
            collapse,
            width,
            tabs,
        }
    }

    fn near(got: f32, want: f32) -> bool {
        (got - want).abs() < 0.001
    }

    /// A window whose tab `i` is in group `layout[i]`, with the groups
    /// `collapsed` collapsed, and the strip entries of it with every chip
    /// `chip_width` wide.
    fn entries_of(
        layout: &[Option<u64>],
        collapsed: &[u64],
        chip_width: f32,
    ) -> (TabManager, StripEntries) {
        let mut tabs = manager_with(layout);
        for raw in collapsed {
            force_collapse(&mut tabs, *raw);
        }
        let look = refresh_program_status(&mut tabs);
        let mut entries = StripEntries::build(
            &tabs,
            &look,
            || (&themes::CATPPUCCIN_MOCHA).into(),
            StripBuffers::default,
        );
        entries.measure_chips(10.0, |_| chip_width);
        (tabs, entries)
    }

    /// The tab-and-chip run of the window of [`entries_of`], and a drag of tab
    /// `from` frozen to all of it. Chips are 60 wide, tabs 100, the gap between
    /// entries 10.
    fn frozen_drag(
        layout: &[Option<u64>],
        collapsed: &[u64],
        from: usize,
    ) -> (TabManager, TabDrag) {
        let (tabs, entries) = entries_of(layout, collapsed, 60.0);
        let shown = (0..64).take_while(|i| entries.entry(*i).is_some()).count();
        let run = 0..shown;
        let geometry =
            DragGeometry::freeze(&entries, &run, from, &tabs).expect("the dragged tab is shown");
        let drag = TabDrag {
            from,
            grab_offset: 40.0,
            run,
            run_ids: Vec::new(),
            slots: SLOTS,
            geometry,
            height: 28.0,
            pointer_x: 0.0,
        };
        (tabs, drag)
    }

    /// The groups of the window's tabs after tab `from` is dropped with the
    /// gap in slot `gap`, through the same reorder the bar asks for.
    fn dropped(
        layout: &[Option<u64>],
        collapsed: &[u64],
        from: usize,
        gap: usize,
    ) -> Vec<Option<u64>> {
        let (mut tabs, drag) = frozen_drag(layout, collapsed, from);
        if let Some(to) = drag.drop_index(gap) {
            tabs.move_tab(from, to).expect("a valid move");
        }
        members(&tabs)
    }

    /// Every slot the gap can be in for the run of `drag`.
    fn gaps_of(drag: &TabDrag) -> Range<usize> {
        0..drag.run.len()
    }

    #[test]
    fn with_only_tabs_the_item_gap_is_the_uniform_gap() {
        let entries: Vec<FrozenEntry> = (0..RUN_LEN).map(tab).collect();
        for from_pos in 0..RUN_LEN {
            for step in -20_i16..90 {
                let x = f32::from(step) * 7.3;
                assert_eq!(
                    item_gap(&entries, from_pos, SLOTS, x),
                    gap_slot(x, SLOTS, RUN_LEN),
                    "from {from_pos}, centre {x}"
                );
            }
        }
        assert_eq!(item_gap(&entries, 2, SLOTS, f32::NAN), 0);
        assert_eq!(item_gap(&entries, 2, SLOTS, f32::INFINITY), RUN_LEN - 1);
        assert_eq!(item_gap(&entries, 2, SLOTS, f32::NEG_INFINITY), 0);
    }

    #[test]
    fn with_only_tabs_the_item_lefts_are_the_uniform_slots() {
        let entries: Vec<FrozenEntry> = (0..RUN_LEN).map(tab).collect();
        for from_pos in 0..RUN_LEN {
            for gap in 0..RUN_LEN {
                let lefts = item_lefts(&entries, from_pos, gap, SLOTS);
                for (pos, left) in lefts.iter().enumerate() {
                    assert!(
                        near(*left, SLOTS.slot_left(slot_of(pos, from_pos, gap))),
                        "from {from_pos}, gap {gap}, entry {pos}"
                    );
                }
            }
        }
    }

    /// Tab 0, a 60 wide chip, tab 1 (dragged), tab 2.
    fn chip_run() -> Vec<FrozenEntry> {
        vec![
            tab(0),
            chip(0, GroupCollapse::Expanded, 60.0, 1..3),
            member(1, 0),
            member(2, 0),
        ]
    }

    #[test]
    fn the_gap_crosses_an_entry_at_the_midpoint_of_the_floating_centres_around_it() {
        let entries = chip_run();
        // The floating centre is 70 in slot 0, 180 in slot 1 (after the 100
        // wide tab and a 10 gap), 250 in slot 2 (after the 60 wide chip), and
        // 360 in slot 3. The gap crosses at 125, 215 and 305.
        let gap = |x| item_gap(&entries, 2, SLOTS, x);
        assert_eq!(gap(124.9), 0);
        assert_eq!(gap(125.1), 1);
        assert_eq!(gap(214.9), 1);
        assert_eq!(gap(215.1), 2);
        assert_eq!(gap(304.9), 2);
        assert_eq!(gap(305.1), 3);
        assert_eq!(gap(f32::NAN), 0);
        assert_eq!(gap(f32::INFINITY), 3);
    }

    #[test]
    fn a_chip_takes_its_own_width_in_the_layout_around_the_gap() {
        let entries = chip_run();
        // The gap in slot 1: tab 0, the gap, the chip, tab 2.
        let lefts = item_lefts(&entries, 2, 1, SLOTS);
        assert_eq!(lefts.len(), 4);
        assert!(near(lefts[0], 20.0), "{lefts:?}");
        assert!(near(lefts[2], 130.0), "the dragged tab is in the gap");
        assert!(near(lefts[1], 240.0), "the chip follows the gap");
        assert!(near(lefts[3], 310.0), "tab 2 is a chip's width on");

        // The gap where the dragged tab started: nothing moves.
        let home = item_lefts(&entries, 2, 2, SLOTS);
        assert!(near(home[0], 20.0) && near(home[1], 130.0), "{home:?}");
        assert!(near(home[2], 200.0) && near(home[3], 310.0), "{home:?}");
    }

    #[test]
    fn the_strip_of_a_run_with_chips_is_as_wide_as_its_entries_and_gaps() {
        let (_tabs, drag) = frozen_drag(&[None, Some(0), Some(0), None], &[], 3);
        // Four tabs of 100, a chip of 60, and four gaps of 10.
        assert!(near(drag.strip_width(), 500.0), "{}", drag.strip_width());
        // A run of tabs is a pitch apart, as it always was.
        let plain = drag_with_pointer_at(0.0);
        assert!(near(plain.strip_width(), SLOTS.strip_width(RUN_LEN)));
    }

    #[test]
    fn the_placement_of_a_run_with_chips_keeps_the_floating_tab_in_the_strip() {
        let (_tabs, mut drag) = frozen_drag(&[None, Some(0), Some(0), None], &[], 3);
        drag.pointer_x = -500.0;
        let left = drag.placement(SLOTS.left);
        assert!(near(left.floating_left, SLOTS.left));
        assert_eq!(left.gap, 0);
        drag.pointer_x = 5000.0;
        let right = drag.placement(SLOTS.left);
        // The strip ends at 20 + 500, and the floating tab is 100 wide.
        assert!(near(right.floating_left, 420.0), "{right:?}");
        assert_eq!(right.gap, drag.run.len() - 1);
    }

    #[test]
    fn a_drop_goes_before_the_entry_after_the_gap_and_after_the_last_at_the_end() {
        // t0, chip G (1..3), t1, t2, t3, chip H (4..6, collapsed), t6.
        let run = vec![
            tab(0),
            chip(0, GroupCollapse::Expanded, 60.0, 1..3),
            tab(1),
            tab(2),
            tab(3),
            chip(1, GroupCollapse::Collapsed, 60.0, 4..6),
            tab(6),
        ];
        // Tab 0 dragged; the others are chip G, t1, t2, t3, chip H, t6.
        let from_t0: Vec<Option<usize>> = (0..7).map(|g| drop_index_among(&run, 0, g)).collect();
        assert_eq!(
            from_t0,
            [
                None,    // before chip G: where it is
                None,    // before t1: still before the first of G's tabs
                Some(1), // before t2
                Some(2), // before t3
                Some(3), // before chip H: before its first hidden tab
                Some(5), // before t6: after the hidden tabs
                Some(6), // the end
            ]
        );
        // Tab 3 dragged: just before and just after the collapsed chip.
        assert_eq!(drop_index_among(&run, 4, 4), None, "before chip H");
        assert_eq!(drop_index_among(&run, 4, 5), Some(5), "before t6");
        assert_eq!(drop_index_among(&run, 4, 3), Some(2), "before t2");
        // Tab 6 dragged: after the collapsed chip is where it is.
        assert_eq!(drop_index_among(&run, 6, 6), None, "the end");
        assert_eq!(drop_index_among(&run, 6, 5), Some(4), "before chip H");
        assert_eq!(drop_index_among(&run, 6, 0), Some(0), "the start");
    }

    #[test]
    fn a_drop_before_and_after_an_expanded_chip_are_the_same_index() {
        let run = vec![
            tab(0),
            chip(0, GroupCollapse::Expanded, 60.0, 1..3),
            tab(1),
            tab(2),
            tab(3),
        ];
        // Tab 3 dragged: before chip G and before t1 are both before tab 1.
        assert_eq!(drop_index_among(&run, 4, 1), drop_index_among(&run, 4, 2));
        assert_eq!(drop_index_among(&run, 4, 1), Some(1));
        // An expanded chip last in the run: after it is before its tabs.
        let cut = vec![tab(0), chip(0, GroupCollapse::Expanded, 60.0, 1..3)];
        assert_eq!(drop_index_among(&cut, 0, 1), None);
    }

    #[test]
    fn the_gap_after_an_expanded_chip_is_not_offered_to_a_tab_outside_its_group() {
        // t0, chip G, t1, t2, t3: tab 3 is not in G.
        let entries = vec![
            tab(0),
            chip(0, GroupCollapse::Expanded, 60.0, 1..3),
            tab(1),
            tab(2),
            tab(3),
        ];
        // The others are t0, chip, t1, t2. The gap after the chip is slot 2,
        // whose floating centre is 250 (see the midpoint test above); the
        // slots around it are 1 (before the chip) and 3 (after t1).
        let gaps: Vec<usize> = (0..=40_u8)
            .map(|step| item_gap(&entries, 4, SLOTS, f32::from(step) * 10.0))
            .collect();
        assert!(!gaps.contains(&2), "{gaps:?}");
        assert!(gaps.contains(&1) && gaps.contains(&3), "{gaps:?}");
        // At the chip's own slot the nearer allowed neighbour is taken: their
        // floating centres are 180 (slot 1) and 360 (slot 3), so the midpoint
        // between them is 270, not the skipped slot's own 250.
        assert_eq!(item_gap(&entries, 4, SLOTS, 251.0), 1);
        assert_eq!(item_gap(&entries, 4, SLOTS, 269.0), 1);
        assert_eq!(item_gap(&entries, 4, SLOTS, 271.0), 3);
        // A member of G keeps it: it lands as G's first tab, in G.
        let mut member = entries;
        member[2] = FrozenEntry::Tab {
            id: TabId::offset(1),
            index: 1,
            group: Some(TabGroupId::from_raw(0)),
        };
        assert_eq!(item_gap(&member, 2, SLOTS, 251.0), 2);
    }

    #[test]
    fn a_tab_from_outside_a_group_dragged_across_its_chip_never_has_the_gap_after_it() {
        let (_tabs, drag) = frozen_drag(&[None, Some(0), Some(0), None], &[], 3);
        let placed: Vec<usize> = (0..=60_u8)
            .map(|step| {
                let mut moving = drag.clone();
                moving.pointer_x = f32::from(step) * 8.0;
                moving.placement(0.0).gap
            })
            .collect();
        assert!(!placed.contains(&2), "{placed:?}");
        // Whatever gap is chosen, the drop leaves the tab out of the group,
        // or inside it between two of its tabs.
        for gap in placed {
            let after = dropped(&[None, Some(0), Some(0), None], &[], 3, gap);
            assert!(
                after == [None, None, Some(0), Some(0)]
                    || after == [None, Some(0), Some(0), Some(0)]
                    || after == [None, Some(0), Some(0), None],
                "gap {gap}: {after:?}"
            );
        }
    }

    #[test]
    fn a_drop_with_no_other_entry_or_a_chip_in_hand_changes_nothing() {
        assert_eq!(drop_index_among(&[tab(4)], 0, 0), None);
        let run = chip_run();
        assert_eq!(drop_index_among(&run, 1, 0), None, "a chip is not a tab");
        assert_eq!(drop_index_among(&run, 9, 0), None, "nothing is at 9");
    }

    #[test]
    fn a_tab_dropped_inside_a_group_joins_it() {
        // Tab 3 is ungrouped. The strip reads t0, chip, t1, t2, t3, and the
        // gap before t2 is between the group's two tabs.
        assert_eq!(
            dropped(&[None, Some(0), Some(0), None], &[], 3, 3),
            [None, Some(0), Some(0), Some(0)]
        );
        // An ungrouped tab from before the group joins it just the same.
        assert_eq!(
            dropped(&[None, Some(0), Some(0), Some(0), None], &[], 0, 2),
            [Some(0), Some(0), Some(0), Some(0), None]
        );
    }

    #[test]
    fn a_tab_dropped_at_its_groups_boundary_keeps_its_group() {
        // Tab 1 is the group's. Dropped before t3, past the group's last tab,
        // it still has a tab of its group next to it.
        assert_eq!(
            dropped(&[None, Some(0), Some(0), None], &[], 1, 3),
            [None, Some(0), Some(0), None]
        );
        // Dropped before the group's chip or at the first slot of the group,
        // it is where it was.
        assert_eq!(
            dropped(&[None, Some(0), Some(0), None], &[], 1, 1),
            [None, Some(0), Some(0), None]
        );
    }

    #[test]
    fn a_tab_dropped_with_no_tab_of_its_group_next_to_it_leaves_the_group() {
        // After the last tab of the strip, between two ungrouped tabs.
        assert_eq!(
            dropped(&[None, Some(0), Some(0), None], &[], 1, 4),
            [None, Some(0), None, None]
        );
    }

    #[test]
    fn an_ungrouped_tab_dropped_at_a_groups_boundary_stays_ungrouped() {
        // Tab 3 dropped before the chip, and just after it: the same place,
        // between an ungrouped tab and the group's first tab.
        for gap in [1, 2] {
            assert_eq!(
                dropped(&[None, Some(0), Some(0), None], &[], 3, gap),
                [None, None, Some(0), Some(0)],
                "gap {gap}"
            );
        }
        // After the group's last tab.
        assert_eq!(
            dropped(&[None, Some(0), Some(0), None], &[], 0, 3),
            [Some(0), Some(0), None, None]
        );
    }

    #[test]
    fn a_tab_dropped_next_to_a_collapsed_chip_never_joins_its_group() {
        for from in [0, 3] {
            let (_tabs, drag) = frozen_drag(&[None, Some(0), Some(0), None], &[0], from);
            for gap in gaps_of(&drag) {
                let after = dropped(&[None, Some(0), Some(0), None], &[0], from, gap);
                assert_eq!(
                    after.iter().filter(|g| **g == Some(0)).count(),
                    2,
                    "tab {from} dropped at gap {gap}: {after:?}"
                );
            }
        }
    }

    #[test]
    fn a_drop_where_the_tab_started_sends_nothing() {
        for from in [0, 3] {
            let (_tabs, drag) = frozen_drag(&[None, Some(0), Some(0), None], &[], from);
            assert_eq!(drag.drop_index(drag.start_slot()), None, "tab {from}");
        }
        // A tab among tabs: the slot rule.
        assert_eq!(drag_with_pointer_at(0.0).drop_index(2), None);
        assert_eq!(drag_with_pointer_at(0.0).drop_index(4), Some(4));
    }

    #[test]
    fn a_strip_without_groups_freezes_to_no_list() {
        let mut tabs = manager_with(&[None, None, None]);
        let look = refresh_program_status(&mut tabs);
        let entries = StripEntries::build(
            &tabs,
            &look,
            || (&themes::CATPPUCCIN_MOCHA).into(),
            StripBuffers::default,
        );
        assert_eq!(
            DragGeometry::freeze(&entries, &(0..3), 1, &tabs),
            Some(DragGeometry::Tabs)
        );
    }

    #[test]
    fn a_tab_hidden_in_a_collapsed_group_is_not_frozen_as_dragged() {
        let (tabs, entries) = entries_of(&[None, Some(0), Some(0), None], &[0], 60.0);
        assert_eq!(DragGeometry::freeze(&entries, &(0..3), 1, &tabs), None);
        assert!(DragGeometry::freeze(&entries, &(0..3), 3, &tabs).is_some());
    }

    #[test]
    fn a_run_follows_the_strip_it_was_frozen_from_and_not_a_changed_one() {
        let layout = [None, Some(0), Some(0), None];
        let (mut tabs, drag) = frozen_drag(&layout, &[], 3);
        let now = entries_of(&layout, &[], 60.0);
        assert!(drag.follows(&now.1, &tabs, 0.5), "the same strip");

        // A chip measuring a little differently is within the tolerance, and
        // a lot differently is not.
        let near_width = entries_of(&layout, &[], 60.3);
        assert!(drag.follows(&near_width.1, &tabs, 0.5));
        let wider = entries_of(&layout, &[], 90.0);
        assert!(!drag.follows(&wider.1, &tabs, 0.5), "a rename widened it");

        // A group collapsed under the drag.
        let collapsed = entries_of(&layout, &[0], 60.0);
        assert!(!drag.follows(&collapsed.1, &collapsed.0, 0.5));

        // A group removed under the drag.
        tabs.ungroup(TabGroupId::from_raw(0)).expect("the group");
        let look = refresh_program_status(&mut tabs);
        let gone = StripEntries::build(
            &tabs,
            &look,
            || (&themes::CATPPUCCIN_MOCHA).into(),
            StripBuffers::default,
        );
        assert!(!drag.follows(&gone, &tabs, 0.5));
    }

    #[test]
    fn a_run_does_not_follow_tabs_that_moved_under_it() {
        let layout = [None, Some(0), Some(0), None];
        let (_tabs, drag) = frozen_drag(&layout, &[], 3);
        // Tab 0 was moved to the end under the drag.
        let (mut moved, _) = entries_of(&layout, &[], 60.0);
        moved.move_tab(0, 3).expect("a move");
        let look = refresh_program_status(&mut moved);
        let entries = StripEntries::build(
            &moved,
            &look,
            || (&themes::CATPPUCCIN_MOCHA).into(),
            StripBuffers::default,
        );
        assert!(!drag.follows(&entries, &moved, 0.5));
    }

    #[test]
    fn a_run_of_tabs_has_nothing_to_follow() {
        let tabs = manager_with(&[None, None]);
        let entries = StripEntries::Plain { count: 2 };
        assert!(drag_with_pointer_at(0.0).follows(&entries, &tabs, 0.5));
    }

    /// A run of t0, a chip of group 1 over t1 and t2, t3, t4, with the block
    /// being the chip and its two tabs (positions 1..4).
    fn block_run() -> Vec<FrozenEntry> {
        vec![
            tab(0),
            chip(1, GroupCollapse::Expanded, 40.0, 1..3),
            tab(1),
            tab(2),
            tab(3),
            tab(4),
        ]
    }

    #[test]
    fn a_block_dropped_in_each_gap_asks_for_the_index_of_its_first_tab() {
        let entries = block_run();
        let lifted = 1..4;
        let tabs = 1..3;
        // The gaps are before t0, before t3, before t4, and after t4.
        assert_eq!(block_drop(&entries, &lifted, &tabs, 0), Some(0));
        assert_eq!(block_drop(&entries, &lifted, &tabs, 1), None, "where it is");
        assert_eq!(block_drop(&entries, &lifted, &tabs, 2), Some(2));
        assert_eq!(block_drop(&entries, &lifted, &tabs, 3), Some(3));
        // A gap past the end is the end.
        assert_eq!(block_drop(&entries, &lifted, &tabs, 9), Some(3));
    }

    #[test]
    fn a_collapsed_block_counts_its_hidden_tabs_and_lands_before_another_chip() {
        // t0, the chip of group 1 (hidden t1 and t2), the chip of group 2
        // over t3 and t4 with its tabs.
        let entries = vec![
            tab(0),
            chip(1, GroupCollapse::Collapsed, 40.0, 1..3),
            chip(2, GroupCollapse::Expanded, 40.0, 3..5),
            tab(3),
            tab(4),
        ];
        let lifted = 1..2;
        let tabs = 1..3;
        assert_eq!(block_drop(&entries, &lifted, &tabs, 0), Some(0));
        // Before the other chip is where the block already is.
        assert_eq!(block_drop(&entries, &lifted, &tabs, 1), None);
        // After the last tab: two tabs sit before the block's old place.
        assert_eq!(block_drop(&entries, &lifted, &tabs, 9), Some(3));
    }

    #[test]
    fn a_block_gap_skips_the_places_inside_another_groups_run() {
        // t0, then group 2's chip with t1 and t2, the block (a chip and t3)
        // is group 1.
        let entries = vec![
            tab(0),
            chip(2, GroupCollapse::Expanded, 40.0, 1..3),
            FrozenEntry::Tab {
                id: TabId::offset(1),
                index: 1,
                group: Some(TabGroupId::from_raw(2)),
            },
            FrozenEntry::Tab {
                id: TabId::offset(2),
                index: 2,
                group: Some(TabGroupId::from_raw(2)),
            },
            chip(1, GroupCollapse::Expanded, 40.0, 3..4),
            tab(3),
        ];
        let lifted = 4..6;
        let slots = Slots {
            left: 0.0,
            width: 100.0,
            pitch: 110.0,
        };
        // Floating the block over the middle of group 2's two tabs picks the
        // edge of the group, never the place between them.
        let gap = block_gap(&entries, &lifted, slots, 180.0);
        assert_ne!(gap, 2, "the place between group 2's tabs");
        assert!([0, 1, 3].contains(&gap), "{gap}");
        // Far left is before everything; far right is after everything.
        assert_eq!(block_gap(&entries, &lifted, slots, -500.0), 0);
        assert_eq!(block_gap(&entries, &lifted, slots, 5000.0), 4);
    }

    #[test]
    fn a_block_is_as_wide_as_its_entries_and_the_gaps_between_them() {
        let entries = block_run();
        let width = block_width(&entries, &(1..4), 100.0, 10.0);
        // The chip, two tabs, and two gaps.
        assert!(near(width, 40.0 + 200.0 + 20.0), "{width}");
    }
}
