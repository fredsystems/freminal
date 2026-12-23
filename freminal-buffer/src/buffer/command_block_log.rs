// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The buffer's OSC 133 command blocks, with a change generation.
//!
//! Every terminal snapshot carries the command blocks as an
//! `Arc<[CommandBlock]>`. Building that slice clones every block, and each
//! block owns heap `String`s (the marker key's `aid`, `cwd`), so it costs O(blocks)
//! allocations -- about 330 us at the 10 000-block cap -- whether or not a
//! block changed, and blocks change only on OSC 133 events and when pruned.
//! [`CommandBlockLog`] therefore stamps a [`CommandBlocksGeneration`] on every
//! mutation, so a snapshot builder can keep the slice it built and reuse it
//! until the generation moves.
//!
//! The stamp is only trustworthy if no mutation can bypass it, so the log
//! hands out **no** `DerefMut`: reads go through `Deref<Target = VecDeque<_>>`
//! and every mutation is one of the explicit methods below, each of which
//! advances the generation. Adding a mutator that forgets to do so is the one
//! way to break the cache, which is why the surface is deliberately small.
//! It would also break `Buffer::drop_alternate_marks`, which skips its scan
//! for alternate-screen marks while the generation is unchanged since its
//! [`CommandBlockLog::checkpoint`]: such a mutator could leave alternate marks
//! behind on the primary screen (caught only by a debug assertion).

use std::collections::VecDeque;
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, Ordering};

use freminal_common::buffer_states::{command_block::CommandBlock, row_number::RowNumber};

/// What a row remap does with one block: see
/// [`CommandBlockLog::remap_rows_from`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::buffer) enum BlockRemap {
    /// The block stays, with whatever row fields the remap rewrote.
    Keep,
    /// The block's anchor row cannot be translated: remove the block.
    Drop,
}

/// The highest row number a block names, in any of its row fields.
fn extent(block: &CommandBlock) -> RowNumber {
    [
        block.command_start_row,
        block.output_start_row,
        block.end_row,
    ]
    .into_iter()
    .flatten()
    .fold(block.prompt_start_row, RowNumber::max)
}

/// The row fields of a block, to see whether a remap changed any.
const fn row_fields(block: &CommandBlock) -> [Option<RowNumber>; 4] {
    [
        Some(block.prompt_start_row),
        block.command_start_row,
        block.output_start_row,
        block.end_row,
    ]
}

/// Source of generation values.
///
/// Process-global, not per-log, so two different logs -- a fresh `Buffer`
/// replacing an old one, say -- can never produce the same generation for
/// different contents. A cache keyed on a per-log counter would be fooled by
/// a replacement log that happened to reach the same count.
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Identifies one state of a `CommandBlockLog`'s contents.
///
/// Equal generations from the same log (or a clone of it) mean identical
/// contents. Generations are otherwise opaque: they are not ordered and say
/// nothing about how much changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandBlocksGeneration(u64);

impl CommandBlocksGeneration {
    fn next() -> Self {
        Self(NEXT_GENERATION.fetch_add(1, Ordering::Relaxed))
    }
}

/// Command blocks, oldest first, plus the generation of their contents.
/// See the module docs.
#[derive(Debug, Clone)]
pub(in crate::buffer) struct CommandBlockLog {
    blocks: VecDeque<CommandBlock>,
    generation: CommandBlocksGeneration,
    /// The generation at which the owner last vouched for some property of
    /// the contents (see [`Self::checkpoint`]). `None` until it has.
    checkpoint: Option<CommandBlocksGeneration>,
    /// How many of `blocks` are open (not finished). Maintained by every mutator.
    open_count: usize,
    /// Index-parallel to `blocks`: an upper bound on the highest row number
    /// named by that block or any block before it (the running maximum of
    /// [`extent`]). It is non-decreasing, so a remap that only touches rows
    /// from some number on finds the first block it can affect by binary
    /// search instead of visiting every block. Blocks are not ordered by the
    /// rows they name (a cursor that moved up starts a block above an older
    /// one, and a block's end can land well below its start), which is why
    /// the maximum is kept rather than assumed. Removing the oldest block
    /// leaves the bound as it was, which stays an upper bound.
    reach: VecDeque<RowNumber>,
}

impl CommandBlockLog {
    /// An empty log with a fresh generation.
    pub(in crate::buffer) fn new() -> Self {
        Self {
            blocks: VecDeque::new(),
            generation: CommandBlocksGeneration::next(),
            checkpoint: None,
            open_count: 0,
            reach: VecDeque::new(),
        }
    }

    /// How many reach bounds are kept: one per block.
    #[cfg(test)]
    pub(in crate::buffer) fn reach_len(&self) -> usize {
        self.reach.len()
    }

    /// The reach bound of the block at `index`.
    #[cfg(test)]
    pub(in crate::buffer) fn reach_at(&self, index: usize) -> RowNumber {
        self.reach[index]
    }

    /// Recompute `reach` for the blocks from `from` on, from the entry before.
    fn rebuild_reach_from(&mut self, from: usize) {
        self.reach.truncate(from);
        let mut running = self.reach.back().copied();
        for block in self.blocks.range(from..) {
            let top = running.map_or_else(|| extent(block), |r| r.max(extent(block)));
            self.reach.push_back(top);
            running = Some(top);
        }
    }

    /// The generation of the current contents.
    pub(in crate::buffer) const fn generation(&self) -> CommandBlocksGeneration {
        self.generation
    }

    /// Record that the current contents are known to have some property the
    /// caller cares about (for the buffer: no block holds an alternate-screen
    /// row number). The log does not know what the property is.
    ///
    /// Any later mutation advances the generation, so
    /// [`Self::changed_since_checkpoint`] reports it and the caller must
    /// re-establish the property by inspection. This makes "has anything
    /// changed since I last checked" an O(1) question, which the mutators'
    /// generation stamp already answers.
    pub(in crate::buffer) const fn checkpoint(&mut self) {
        self.checkpoint = Some(self.generation);
    }

    /// Whether the contents differ from those at the last
    /// [`Self::checkpoint`]. `true` if there has never been one.
    pub(in crate::buffer) fn changed_since_checkpoint(&self) -> bool {
        self.checkpoint != Some(self.generation)
    }

    fn touch(&mut self) {
        self.generation = CommandBlocksGeneration::next();
    }

    /// How many blocks are open (not finished). Exact, and O(1): it lets
    /// a caller that is looking for an open block skip the scan when there
    /// are none, which is the usual state at a shell prompt.
    pub(in crate::buffer) const fn open_count(&self) -> usize {
        self.open_count
    }

    const fn is_open(block: &CommandBlock) -> bool {
        block.is_open()
    }

    fn recount_open(&self) -> usize {
        self.blocks.iter().filter(|b| Self::is_open(b)).count()
    }

    /// Debug-build check that the maintained count matches the contents.
    fn assert_open_count(&self) {
        debug_assert_eq!(
            self.open_count,
            self.recount_open(),
            "open block count drifted"
        );
    }

    /// Adjust the count for one block whose openness went from `was_open` to
    /// the block's current state.
    const fn account(&mut self, was_open: bool, now_open: bool) {
        match (was_open, now_open) {
            (true, false) => self.open_count = self.open_count.saturating_sub(1),
            (false, true) => self.open_count = self.open_count.saturating_add(1),
            _ => {}
        }
    }

    /// Append a block as the newest.
    pub(in crate::buffer) fn push_back(&mut self, block: CommandBlock) {
        self.account(false, Self::is_open(&block));
        let top = self
            .reach
            .back()
            .copied()
            .map_or_else(|| extent(&block), |r| r.max(extent(&block)));
        self.reach.push_back(top);
        self.blocks.push_back(block);
        self.touch();
        self.assert_open_count();
    }

    /// Remove and return the oldest block. The generation only advances when
    /// a block was actually removed.
    pub(in crate::buffer) fn pop_front(&mut self) -> Option<CommandBlock> {
        let popped = self.blocks.pop_front();
        if let Some(block) = &popped {
            self.reach.pop_front();
            self.account(Self::is_open(block), false);
            self.touch();
        }
        self.assert_open_count();
        popped
    }

    /// Remove every block. The generation only advances when there was
    /// something to remove.
    pub(in crate::buffer) fn clear(&mut self) {
        if !self.blocks.is_empty() {
            self.blocks.clear();
            self.reach.clear();
            self.touch();
        }
        self.open_count = 0;
        self.assert_open_count();
    }

    /// Keep only the blocks for which `keep` returns `true`, letting it edit
    /// the blocks it keeps.
    ///
    /// The generation always advances: `keep` may rewrite a surviving block's
    /// row fields (reflow, ED 2, leaving the alternate screen), and a closure
    /// that edits cannot be told apart from one that does not. Every caller is
    /// a rare structural event, so over-reporting costs one rebuild.
    pub(in crate::buffer) fn retain_mut(&mut self, keep: impl FnMut(&mut CommandBlock) -> bool) {
        self.blocks.retain_mut(keep);
        self.touch();
        self.open_count = self.recount_open();
        self.rebuild_reach_from(0);
    }

    /// Remap the rows of every block that can name a row at or after `floor`,
    /// without visiting the ones that cannot: `remap_block` edits a block's
    /// row fields in place and says whether the block stays.
    ///
    /// A block none of whose fields reaches `floor` is not visited, so
    /// `remap_block` must leave a row below `floor` as it is (a splice that
    /// starts at `floor` does). The cost is O(log blocks) to find the first
    /// block that may be affected plus O(blocks from there on). The generation
    /// advances only if a block was dropped or a row field changed, because a
    /// change makes the snapshot rebuild its copy of every block and this
    /// runs on every line feed in a region that adjoins the scrollback.
    pub(in crate::buffer) fn remap_rows_from(
        &mut self,
        floor: RowNumber,
        mut remap_block: impl FnMut(&mut CommandBlock) -> BlockRemap,
    ) {
        let first = self.reach.partition_point(|&top| top < floor);
        if first >= self.blocks.len() {
            return;
        }
        let mut changed = false;
        let mut open = self.open_count;
        let mut dropped: Vec<usize> = Vec::new();
        for (index, block) in self.blocks.range_mut(first..).enumerate() {
            let before = row_fields(block);
            match remap_block(block) {
                BlockRemap::Keep => changed |= row_fields(block) != before,
                BlockRemap::Drop => {
                    changed = true;
                    if Self::is_open(block) {
                        open = open.saturating_sub(1);
                    }
                    dropped.push(first + index);
                }
            }
        }
        if !changed {
            return;
        }
        if !dropped.is_empty() {
            let tail = self.blocks.split_off(first);
            let kept = tail
                .into_iter()
                .enumerate()
                .filter(|(index, _)| dropped.binary_search(&(first + index)).is_err())
                .map(|(_, block)| block);
            self.blocks.extend(kept);
        }
        self.open_count = open;
        self.touch();
        self.rebuild_reach_from(first);
        self.assert_open_count();
    }

    /// Run `f` on the block at `index`, without visiting the ones before it,
    /// and return its result (`None` if `index` is out of range). The
    /// generation advances up front, because `f` may edit the block, and even
    /// when `index` is out of range. The open count follows whatever `f` does
    /// to the block's `finished_at`: the log hands out no bare `&mut CommandBlock`
    /// so that the count cannot be changed behind its back. Callers are the
    /// OSC 133 marker handlers, which run once per shell prompt cycle.
    pub(in crate::buffer) fn update<R>(
        &mut self,
        index: usize,
        f: impl FnOnce(&mut CommandBlock) -> R,
    ) -> Option<R> {
        self.touch();
        let block = self.blocks.get_mut(index)?;
        let was_open = Self::is_open(block);
        let result = f(block);
        let now_open = Self::is_open(block);
        self.account(was_open, now_open);
        self.rebuild_reach_from(index);
        self.assert_open_count();
        Some(result)
    }

    /// Run `f` on every block from `start` to the newest, with its index,
    /// without walking the ones before it. The generation advances up front,
    /// because `f` may edit any block it visits. A `start` past the end
    /// visits nothing. The open count follows each block's change in
    /// openness, as in [`Self::update`].
    pub(in crate::buffer) fn update_from(
        &mut self,
        start: usize,
        mut f: impl FnMut(usize, &mut CommandBlock),
    ) {
        self.touch();
        let start = start.min(self.blocks.len());
        let mut open = self.open_count;
        for (offset, block) in self.blocks.range_mut(start..).enumerate() {
            let was_open = Self::is_open(block);
            f(start + offset, block);
            match (was_open, Self::is_open(block)) {
                (true, false) => open = open.saturating_sub(1),
                (false, true) => open = open.saturating_add(1),
                _ => {}
            }
        }
        self.open_count = open;
        self.rebuild_reach_from(start);
        self.assert_open_count();
    }
}

impl Deref for CommandBlockLog {
    type Target = VecDeque<CommandBlock>;

    fn deref(&self) -> &Self::Target {
        &self.blocks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::row_number::RowNumber;

    fn block(aid: &str) -> CommandBlock {
        CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal(aid))
    }

    #[test]
    fn push_back_advances_the_generation() {
        let mut log = CommandBlockLog::new();
        let before = log.generation();
        log.push_back(block("a"));
        assert_ne!(log.generation(), before);
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn pop_front_advances_the_generation_only_when_it_removes_something() {
        let mut log = CommandBlockLog::new();
        let empty = log.generation();
        assert!(log.pop_front().is_none());
        assert_eq!(log.generation(), empty, "nothing removed, nothing changed");

        log.push_back(block("a"));
        let one = log.generation();
        assert!(log.pop_front().is_some());
        assert_ne!(log.generation(), one);
    }

    #[test]
    fn clear_advances_the_generation_only_when_it_removes_something() {
        let mut log = CommandBlockLog::new();
        let empty = log.generation();
        log.clear();
        assert_eq!(log.generation(), empty);

        log.push_back(block("a"));
        let one = log.generation();
        log.clear();
        assert_ne!(log.generation(), one);
        assert!(log.is_empty());
    }

    #[test]
    fn retain_mut_always_advances_the_generation() {
        let mut log = CommandBlockLog::new();
        log.push_back(block("a"));
        let before = log.generation();
        // Keeps everything but edits it: the contents differ, so must the
        // generation.
        log.retain_mut(|b| {
            b.cwd = Some("edited".to_owned());
            true
        });
        assert_ne!(log.generation(), before);
        assert_eq!(log.front().unwrap().cwd.as_deref(), Some("edited"));
    }

    #[test]
    fn update_from_the_start_advances_the_generation() {
        let mut log = CommandBlockLog::new();
        log.push_back(block("a"));
        let before = log.generation();
        log.update_from(0, |_, b| b.exit_code = Some(3));
        assert_ne!(log.generation(), before);
        assert_eq!(log.front().unwrap().exit_code, Some(3));
    }

    #[test]
    fn update_and_update_from_advance_the_generation_and_reach_only_their_blocks() {
        let mut log = CommandBlockLog::new();
        for aid in ["a", "b", "c"] {
            log.push_back(block(aid));
        }

        let before = log.generation();
        assert_eq!(log.update(1, |b| b.exit_code = Some(1)), Some(()));
        assert_ne!(log.generation(), before);
        assert_eq!(log[1].exit_code, Some(1));

        let before = log.generation();
        assert!(log.update(9, |_| ()).is_none());
        assert_ne!(log.generation(), before);

        let before = log.generation();
        let mut visited = Vec::new();
        log.update_from(1, |i, b| {
            visited.push(i);
            b.exit_code = Some(7);
        });
        assert_ne!(log.generation(), before);
        assert_eq!(visited, [1, 2]);
        assert_eq!(log[0].exit_code, None);
        assert_eq!(log[1].exit_code, Some(7));
        assert_eq!(log[2].exit_code, Some(7));

        let before = log.generation();
        log.update_from(99, |_, _| panic!("nothing to visit"));
        assert_ne!(log.generation(), before);
    }

    fn closed(aid: &str) -> CommandBlock {
        let mut b = block(aid);
        b.finished_at = Some(std::time::SystemTime::now());
        b
    }

    #[test]
    fn open_count_follows_push_and_pop() {
        let mut log = CommandBlockLog::new();
        assert_eq!(log.open_count(), 0);
        log.push_back(block("open1"));
        log.push_back(closed("closed"));
        log.push_back(block("open2"));
        assert_eq!(log.open_count(), 2);

        // Oldest is open: popping it drops the count.
        assert!(log.pop_front().is_some());
        assert_eq!(log.open_count(), 1);
        // Oldest is now closed: the count is unchanged.
        assert!(log.pop_front().is_some());
        assert_eq!(log.open_count(), 1);
        assert!(log.pop_front().is_some());
        assert_eq!(log.open_count(), 0);
        assert!(log.pop_front().is_none());
        assert_eq!(log.open_count(), 0);
    }

    #[test]
    fn open_count_is_zero_after_clear() {
        let mut log = CommandBlockLog::new();
        log.push_back(block("a"));
        log.push_back(block("b"));
        assert_eq!(log.open_count(), 2);
        log.clear();
        assert_eq!(log.open_count(), 0);
    }

    #[test]
    fn open_count_is_recounted_by_retain_mut() {
        let mut log = CommandBlockLog::new();
        for aid in ["a", "b", "c"] {
            log.push_back(block(aid));
        }
        log.push_back(closed("d"));
        // Drop two open blocks.
        log.retain_mut(|b| b.key != MarkerKey::freminal("a") && b.key != MarkerKey::freminal("c"));
        assert_eq!(log.len(), 2);
        assert_eq!(log.open_count(), 1);
        // Closing a block from inside the closure is counted too.
        log.retain_mut(|b| {
            b.finished_at = Some(std::time::SystemTime::now());
            true
        });
        assert_eq!(log.open_count(), 0);
    }

    #[test]
    fn open_count_follows_update_closing_and_reopening() {
        let mut log = CommandBlockLog::new();
        log.push_back(block("a"));
        log.push_back(block("b"));
        assert_eq!(log.open_count(), 2);

        log.update(0, |b| b.finished_at = Some(std::time::SystemTime::now()));
        assert_eq!(log.open_count(), 1);
        // Editing without changing openness leaves the count alone.
        log.update(0, |b| b.exit_code = Some(1));
        assert_eq!(log.open_count(), 1);
        log.update(0, |b| b.finished_at = None);
        assert_eq!(log.open_count(), 2);
        // Out of range changes nothing.
        assert!(
            log.update(5, |b| b.finished_at = Some(std::time::SystemTime::now()))
                .is_none()
        );
        assert_eq!(log.open_count(), 2);
    }

    #[test]
    fn open_count_follows_update_from_closing_and_reopening() {
        let mut log = CommandBlockLog::new();
        for aid in ["a", "b", "c"] {
            log.push_back(block(aid));
        }
        log.update_from(1, |_, b| b.finished_at = Some(std::time::SystemTime::now()));
        assert_eq!(log.open_count(), 1);
        log.update_from(0, |_, b| b.finished_at = Some(std::time::SystemTime::now()));
        assert_eq!(log.open_count(), 0);
        log.update_from(0, |i, b| {
            if i != 1 {
                b.finished_at = None;
            }
        });
        assert_eq!(log.open_count(), 2);
        log.update_from(9, |_, _| panic!("nothing to visit"));
        assert_eq!(log.open_count(), 2);
    }

    #[test]
    fn a_log_has_changed_since_checkpoint_until_one_is_taken() {
        let mut log = CommandBlockLog::new();
        assert!(log.changed_since_checkpoint(), "no checkpoint yet");
        log.checkpoint();
        assert!(!log.changed_since_checkpoint());
    }

    #[test]
    fn every_mutation_invalidates_the_checkpoint() {
        let mut log = CommandBlockLog::new();
        log.push_back(block("a"));

        log.checkpoint();
        log.push_back(block("b"));
        assert!(log.changed_since_checkpoint(), "push_back");

        log.checkpoint();
        assert!(log.pop_front().is_some());
        assert!(log.changed_since_checkpoint(), "pop_front");

        log.checkpoint();
        log.retain_mut(|_| true);
        assert!(log.changed_since_checkpoint(), "retain_mut");

        log.checkpoint();
        log.update_from(0, |_, _| {});
        assert!(log.changed_since_checkpoint(), "update_from");
        log.checkpoint();
        let _ = log.update(0, |_| ());
        assert!(log.changed_since_checkpoint(), "update");

        log.checkpoint();
        log.clear();
        assert!(log.changed_since_checkpoint(), "clear of a non-empty log");
    }

    #[test]
    fn reads_and_no_op_removals_keep_the_checkpoint() {
        let mut log = CommandBlockLog::new();
        log.checkpoint();
        let _ = (log.len(), log.front(), log.iter().count());
        assert!(log.pop_front().is_none());
        log.clear();
        assert!(!log.changed_since_checkpoint());
    }

    #[test]
    fn reads_do_not_advance_the_generation() {
        let mut log = CommandBlockLog::new();
        log.push_back(block("a"));
        let before = log.generation();
        let _ = (log.len(), log.front(), log.iter().count(), log.is_empty());
        assert_eq!(log.generation(), before);
    }

    #[test]
    fn a_clone_shares_the_generation_until_either_changes() {
        let mut log = CommandBlockLog::new();
        log.push_back(block("a"));
        let mut copy = log.clone();
        assert_eq!(copy.generation(), log.generation());
        copy.push_back(block("b"));
        assert_ne!(copy.generation(), log.generation());
    }

    #[test]
    fn two_logs_never_share_a_generation_for_different_contents() {
        // A replacement log that reaches the same length must not look like
        // the log it replaced.
        let mut a = CommandBlockLog::new();
        let mut b = CommandBlockLog::new();
        a.push_back(block("a"));
        b.push_back(block("b"));
        assert_ne!(a.generation(), b.generation());
        assert_ne!(CommandBlockLog::new().generation(), a.generation());
    }
}
