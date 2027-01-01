// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! [`ReflowLog`] — a bounded record of recent reflows and row drops, for
//! consumers that hold row numbers outside the emulator.
//!
//! Three things change what a stored row number means. A width change
//! renumbers every buffer row. A resize of the primary screen that drops the
//! blank rows below the cursor removes rows from the bottom, and the next rows
//! written take their numbers. Scrolling that moves rows through the middle of
//! the store (a scroll region that starts on the first row, unscroll) shifts
//! the numbers of the rows below the splice. The buffer translates the row
//! numbers it owns itself, but the GUI keeps row anchors of its own (a
//! selection, for one) that have to follow the text through any of them:
//! through a reflow to the row that holds the same text, through a drop by
//! going away when their row did, through a splice by moving with their row.
//! The GUI reads only the latest published snapshot and may skip any number
//! of them, so a single "the last change" would lose changes it never saw.
//! Instead the emulator keeps the last few, each stamped with a
//! [`ReflowGeneration`], and a snapshot carries the log while it holds
//! entries (see below). A consumer remembers the newest generation it has
//! applied and asks [`crate::snapshot::TerminalSnapshot::reflow_since`] for the
//! stages it has missed; [`ReflowLog::since`] is the emulator-side entry point
//! that answers it.
//!
//! A snapshot carries the log only while it holds entries, together with the
//! newest generation on its own; an empty log (the steady state) costs a
//! snapshot nothing, not even a reference-count increment.
//!
//! The log is bounded on the emulator side even if no consumer ever
//! acknowledges anything, so a consumer that stops reading cannot make it grow
//! past a fixed size: at most [`MAX_REFLOW_LOG_ENTRIES`] entries, each of at
//! most [`MAX_REFLOW_ENTRY_STAGES`] stages, which also bounds the stages a
//! consumer applies for one snapshot. Two things keep to that bound when the
//! program in the terminal controls the stream of scrolls:
//!
//! - On overflow the oldest two adjacent entries that hold only splices are
//!   folded into one, wherever they sit, so a resize entry is not pushed out
//!   by scrolling; with no such pair the oldest entry is dropped.
//! - A fold or a chain that would take an entry past the stage cap does not
//!   happen. A batch that alone holds more stages than the cap is not stored
//!   at all, and the log is invalidated instead.
//!
//! A consumer that falls further behind than the log reaches, or that sits
//! inside a folded span, is told so ([`ReflowSince::Gap`]) and must drop its
//! anchors rather than translate them through an incomplete chain.
//!
//! # The generation a search corpus was cut at
//!
//! A search corpus is numbered in the generation it was cut at, and its
//! consumer needs that generation as a boundary between two entries to carry
//! its rows forward. A flood publishes more snapshots between two frames than
//! the log has entries, so folding would swallow it, again for every corpus
//! cut while the flood lasts. Cutting a corpus therefore marks the generation
//! ([`ReflowLog::mark_corpus`]), and the two entries that meet at the newest
//! mark are never folded together. The mark changes no bound: entries past the
//! limit are still shed, by folding another pair or else by dropping the
//! oldest, and [`ReflowLog::prune_through`] drops acknowledged entries whether
//! or not a mark is among them.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use freminal_buffer::buffer::ReflowRemap;

/// The most entries a [`ReflowLog`] keeps.
///
/// When another arrives, two adjacent splice-only entries are folded into one
/// if the result fits [`MAX_REFLOW_ENTRY_STAGES`], and otherwise the oldest
/// entry is dropped, whether or not anyone has consumed it.
pub const MAX_REFLOW_LOG_ENTRIES: usize = 8;

/// The most stages one entry of a [`ReflowLog`] holds.
///
/// Splices merge only when they compose into one, so a stream that alternates
/// scrolls and unscrolls adds a stage per operation, and the stream is the
/// program's to choose. Without a cap, folding entries (each fold copies the
/// entry) would grow one entry without bound and cost quadratic time.
///
/// 256 is far above what a real batch records: a run of scrolls is a single
/// stage, and a screenful redrawn by alternating scroll and unscroll adds a
/// few dozen. It is small enough that a consumer applies at most
/// `MAX_REFLOW_ENTRY_STAGES * MAX_REFLOW_LOG_ENTRIES` (2048) stages per
/// anchor for a snapshot, and the log holds that many at most (roughly
/// 200 KiB). A stream that needs more than this in one entry makes lagging
/// consumers drop their anchors, which is the documented safe failure.
pub const MAX_REFLOW_ENTRY_STAGES: usize = 256;

/// The ordinal of a reflow in a [`ReflowLog`].
///
/// Generations only increase and are never reused, not even across
/// [`ReflowLog::invalidate`]. [`Self::ZERO`] means "no reflow yet".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ReflowGeneration(u64);

impl ReflowGeneration {
    /// Before the first reflow.
    pub const ZERO: Self = Self(0);

    /// The generation after this one. Saturates at the largest value, which
    /// no real run reaches.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// The newest generation that a consumer may have seen: it has been handed to
/// a snapshot, or a search corpus has been cut at it.
///
/// It lives inside the log, behind an atomic, because the log is shared with
/// snapshots through an `Arc` and marking a generation published must not
/// unshare it: a mutation through `Arc::make_mut` on every snapshot build
/// would copy the log each time. Only the thread that owns the emulator
/// writes or reads it for a decision, so relaxed ordering is enough; the
/// value a snapshot's copy of the log shows is never consulted.
#[derive(Debug, Default)]
struct PublishedMark(AtomicU64);

impl PublishedMark {
    fn get(&self) -> ReflowGeneration {
        ReflowGeneration(self.0.load(Ordering::Relaxed))
    }

    fn set(&self, generation: ReflowGeneration) {
        self.0.store(generation.0, Ordering::Relaxed);
    }
}

impl Clone for PublishedMark {
    fn clone(&self) -> Self {
        Self(AtomicU64::new(self.0.load(Ordering::Relaxed)))
    }
}

/// The generation the newest search corpus was cut at, [`ReflowGeneration::ZERO`]
/// before the first.
///
/// Behind an atomic for the same reason as [`PublishedMark`], and written and
/// read only by the thread that owns the emulator.
#[derive(Debug, Default)]
struct CorpusMark(AtomicU64);

impl CorpusMark {
    fn get(&self) -> ReflowGeneration {
        ReflowGeneration(self.0.load(Ordering::Relaxed))
    }

    fn set(&self, generation: ReflowGeneration) {
        self.0.store(generation.0, Ordering::Relaxed);
    }
}

impl Clone for CorpusMark {
    fn clone(&self) -> Self {
        Self(AtomicU64::new(self.0.load(Ordering::Relaxed)))
    }
}

/// One entry of a [`ReflowLog`]: its generation and its row translation (a
/// reflow, blank rows dropped from the bottom, or rows moved by a splice).
///
/// An entry translates row numbers of the generation it starts after into
/// those of its own generation. That is the generation before it unless
/// entries were folded together on overflow, which widens the span.
#[derive(Debug, Clone)]
pub struct ReflowEntry {
    generation: ReflowGeneration,
    start: ReflowGeneration,
    remap: Arc<ReflowRemap>,
}

impl ReflowEntry {
    /// The generation this reflow was recorded at.
    #[must_use]
    pub const fn generation(&self) -> ReflowGeneration {
        self.generation
    }

    /// The generation whose row numbers this entry translates from. A
    /// consumer that has applied exactly this generation can apply the entry.
    #[must_use]
    pub const fn start(&self) -> ReflowGeneration {
        self.start
    }

    /// How the resize moved every row.
    #[must_use]
    pub fn remap(&self) -> &ReflowRemap {
        &self.remap
    }
}

/// What a consumer that has applied reflows up to some generation still has
/// to apply. See [`ReflowLog::since`].
#[derive(Debug, Clone)]
pub enum ReflowSince<'a> {
    /// Nothing newer than what the consumer has applied.
    Current,
    /// The reflows the consumer has missed, oldest first. Apply them in
    /// order: each stage translates the output of the one before.
    Stages(Vec<&'a ReflowRemap>),
    /// At least one missed reflow is no longer in the log, or the row numbers
    /// were reset outright. Anchors cannot be carried forward.
    Gap,
}

/// A bounded log of recent reflows. See the module documentation.
///
/// Invariants:
///
/// - It never holds more than [`MAX_REFLOW_LOG_ENTRIES`] entries, each of at
///   most [`MAX_REFLOW_ENTRY_STAGES`] stages, however few are acknowledged.
/// - Entries are ordered oldest first and end at [`Self::latest`]; each one
///   starts at the generation the one before it ends at (a folded entry
///   starts earlier than the one generation before its own).
/// - Generations are never reused.
#[derive(Debug, Clone, Default)]
pub struct ReflowLog {
    latest: ReflowGeneration,
    entries: VecDeque<ReflowEntry>,
    published: PublishedMark,
    corpus: CorpusMark,
}

impl ReflowLog {
    /// The generation of the newest reflow recorded, or invalidated past;
    /// [`ReflowGeneration::ZERO`] if there has been none.
    #[must_use]
    pub const fn latest(&self) -> ReflowGeneration {
        self.latest
    }

    /// The generation of the oldest reflow still held, if any.
    #[must_use]
    pub fn oldest_generation(&self) -> Option<ReflowGeneration> {
        self.entries.front().map(ReflowEntry::generation)
    }

    /// Whether the log holds no entries: nothing has been reflowed, or every
    /// reflow has been acknowledged. [`Self::latest`] is unaffected.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The reflows still held, oldest first.
    pub fn entries(&self) -> impl ExactSizeIterator<Item = &ReflowEntry> {
        self.entries.iter()
    }

    /// Note that the newest generation has been handed to a snapshot, or that
    /// a search corpus has been cut at it, so that no later translation may
    /// join it: a consumer may have applied it, or may hold rows numbered in
    /// it. Takes `&self`: the log is shared with snapshots and must stay
    /// shared.
    pub fn mark_published(&self) {
        self.published.set(self.latest);
    }

    /// Note that a search corpus has been cut at the newest generation, which
    /// folding then keeps as a boundary between entries until a later corpus
    /// is cut. Takes `&self`, as [`Self::mark_published`] does.
    pub fn mark_corpus(&self) {
        self.corpus.set(self.latest);
    }

    /// Record a row translation as a new generation, returning the
    /// generation it was stamped with.
    ///
    /// When the log exceeds [`MAX_REFLOW_LOG_ENTRIES`] the oldest pair of
    /// adjacent splice-only entries is folded into one when the result stays
    /// within [`MAX_REFLOW_ENTRY_STAGES`], because rows that only moved can be
    /// translated through the combined span; with no such pair the oldest
    /// entry is dropped. Either way a consumer that falls behind the log
    /// gets a [`ReflowSince::Gap`], never a partial chain.
    ///
    /// A remap that alone holds more than [`MAX_REFLOW_ENTRY_STAGES`] stages
    /// is not stored: the log is invalidated and the generation that
    /// invalidation consumed is returned. Storing it would let one batch put
    /// an unbounded number of stages in front of every consumer, and keeping
    /// the older entries would be pointless, since a consumer at any
    /// generation before this one cannot be carried across it and so gets a
    /// gap whether they are held or not. Dropping them also frees their memory.
    pub fn push(&mut self, remap: ReflowRemap) -> ReflowGeneration {
        if remap.stage_count() > MAX_REFLOW_ENTRY_STAGES {
            self.invalidate();
            return self.latest;
        }
        let start = self.latest;
        self.latest = self.latest.next();
        self.entries.push_back(ReflowEntry {
            generation: self.latest,
            start,
            remap: Arc::new(remap),
        });
        while self.entries.len() > MAX_REFLOW_LOG_ENTRIES {
            self.shed_oldest();
        }
        self.latest
    }

    /// Record a row translation that follows everything recorded so far.
    ///
    /// If the newest entry has not been published yet
    /// ([`Self::mark_published`]), no consumer can have seen it, so the
    /// translation is chained onto it and the generation does not change.
    /// This keeps a burst of translations within one batch of output to one
    /// entry. Otherwise, and when chaining would take the entry past
    /// [`MAX_REFLOW_ENTRY_STAGES`], it is a new generation, as [`Self::push`].
    pub fn record(&mut self, remap: ReflowRemap) -> ReflowGeneration {
        let published = self.published.get();
        if let Some(newest) = self.entries.back_mut()
            && newest.generation > published
            && newest.remap.stage_count_after_chain(&remap) <= MAX_REFLOW_ENTRY_STAGES
        {
            Arc::make_mut(&mut newest.remap).chain(remap);
            return self.latest;
        }
        self.push(remap)
    }

    /// Make room by folding the oldest adjacent pair of splice-only entries
    /// whose combined stages fit [`MAX_REFLOW_ENTRY_STAGES`] and which do not
    /// meet at the generation of the newest search corpus, wherever the pair
    /// sits, or by dropping the oldest entry when there is none.
    ///
    /// The folded entry keeps the older one's start and the newer one's
    /// generation, so the entries stay ordered and contiguous and a consumer
    /// whose applied generation falls inside the pair gets a gap. Each side
    /// is copied only if a snapshot still shares it.
    fn shed_oldest(&mut self) {
        let corpus = self.corpus.get();
        let pair = (0..self.entries.len().saturating_sub(1)).find(|&index| {
            matches!(
                (self.entries.get(index), self.entries.get(index + 1)),
                (Some(older), Some(newer))
                    if older.generation != corpus
                        && older.remap.is_splice_only()
                        && newer.remap.is_splice_only()
                        && older.remap.stage_count_after_chain(&newer.remap)
                            <= MAX_REFLOW_ENTRY_STAGES
            )
        });
        let Some(index) = pair else {
            self.entries.pop_front();
            return;
        };
        let Some(newer) = self.entries.remove(index + 1) else {
            return;
        };
        if let Some(older) = self.entries.get_mut(index) {
            Arc::make_mut(&mut older.remap).chain(Arc::unwrap_or_clone(newer.remap));
            older.generation = newer.generation;
        }
    }

    /// Forget every entry and advance [`Self::latest`], for a reset that
    /// discards the row numbers altogether. A consumer that had applied
    /// everything before it now sees a [`ReflowSince::Gap`].
    pub fn invalidate(&mut self) {
        self.entries.clear();
        self.latest = self.latest.next();
    }

    /// Drop every entry with a generation at or below `generation`: the
    /// consumer has applied them. [`Self::latest`] is unchanged.
    pub fn prune_through(&mut self, generation: ReflowGeneration) {
        while self
            .entries
            .front()
            .is_some_and(|entry| entry.generation <= generation)
        {
            self.entries.pop_front();
        }
    }

    /// The reflows a consumer that has applied everything up to and including
    /// `applied` still has to apply.
    #[must_use]
    pub fn since(&self, applied: ReflowGeneration) -> ReflowSince<'_> {
        if applied >= self.latest {
            return ReflowSince::Current;
        }
        // Each entry starts where the one before it ends, so the missed
        // chain is complete exactly when the first entry the consumer has not
        // applied starts at the generation it has. An entry folded on
        // overflow spans several generations: a consumer inside the span (or
        // before it) cannot be carried across and gets a gap.
        let mut missed = self
            .entries
            .iter()
            .filter(|entry| entry.generation > applied)
            .peekable();
        match missed.peek() {
            Some(first) if first.start == applied => {
                ReflowSince::Stages(missed.map(ReflowEntry::remap).collect())
            }
            _ => ReflowSince::Gap,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use conv2::ValueFrom;

    fn gen_of(n: u64) -> ReflowGeneration {
        (0..n).fold(ReflowGeneration::ZERO, |g, _| g.next())
    }

    #[test]
    fn default_log_is_empty_and_at_zero() {
        let log = ReflowLog::default();
        assert_eq!(log.latest(), ReflowGeneration::ZERO);
        assert_eq!(log.entries().len(), 0);
        assert_eq!(log.oldest_generation(), None);
    }

    #[test]
    fn is_empty_tracks_whether_entries_are_held() {
        let mut log = ReflowLog::default();
        assert!(log.is_empty(), "a default log holds nothing");

        let latest = log.push(ReflowRemap::default());
        assert!(!log.is_empty(), "a pushed reflow is held");

        log.prune_through(latest);
        assert!(log.is_empty(), "acknowledging everything empties the log");
        assert_eq!(log.latest(), latest, "pruning does not move latest");

        log.push(ReflowRemap::default());
        assert!(!log.is_empty());
        let before_invalidate = log.latest();
        log.invalidate();
        assert!(log.is_empty(), "invalidate forgets every entry");
        assert!(
            log.latest() > before_invalidate,
            "invalidate advances latest"
        );
    }

    #[test]
    fn generation_next_increments_and_saturates() {
        assert!(ReflowGeneration::ZERO.next() > ReflowGeneration::ZERO);
        let max = ReflowGeneration(u64::MAX);
        assert_eq!(max.next(), max);
    }

    #[test]
    fn push_stamps_increasing_generations() {
        let mut log = ReflowLog::default();
        let first = log.push(ReflowRemap::default());
        let second = log.push(ReflowRemap::default());
        assert_eq!(first, gen_of(1));
        assert_eq!(second, gen_of(2));
        assert_eq!(log.latest(), second);
        let held: Vec<_> = log.entries().map(ReflowEntry::generation).collect();
        assert_eq!(held, vec![first, second], "oldest first");
    }

    #[test]
    fn push_beyond_the_cap_drops_the_oldest() {
        let mut log = ReflowLog::default();
        for _ in 0..(MAX_REFLOW_LOG_ENTRIES + 3) {
            log.push(ReflowRemap::default());
        }
        assert_eq!(log.entries().len(), MAX_REFLOW_LOG_ENTRIES);
        assert_eq!(log.latest(), gen_of(11));
        assert_eq!(log.oldest_generation(), Some(gen_of(4)));
    }

    #[test]
    fn since_is_up_to_date_when_nothing_is_newer() {
        let mut log = ReflowLog::default();
        assert!(matches!(
            log.since(ReflowGeneration::ZERO),
            ReflowSince::Current
        ));
        let latest = log.push(ReflowRemap::default());
        assert!(matches!(log.since(latest), ReflowSince::Current));
        assert!(matches!(log.since(latest.next()), ReflowSince::Current));
    }

    #[test]
    fn since_returns_the_missed_stages_oldest_first() {
        let mut log = ReflowLog::default();
        for _ in 0..3 {
            log.push(ReflowRemap::default());
        }
        let ReflowSince::Stages(all) = log.since(ReflowGeneration::ZERO) else {
            panic!("a consumer at zero has missed three reflows");
        };
        assert_eq!(all.len(), 3);
        // The stages are the log's own, in the log's order.
        for (stage, entry) in all.iter().zip(log.entries()) {
            assert!(std::ptr::eq(*stage, entry.remap()));
        }

        let ReflowSince::Stages(tail) = log.since(gen_of(2)) else {
            panic!("a consumer at two has missed one reflow");
        };
        assert_eq!(tail.len(), 1);
    }

    #[test]
    fn since_reports_a_gap_after_overflow() {
        let mut log = ReflowLog::default();
        for _ in 0..=MAX_REFLOW_LOG_ENTRIES {
            log.push(ReflowRemap::default());
        }
        // Generation 1 fell off the log; a consumer at zero missed it.
        assert!(matches!(
            log.since(ReflowGeneration::ZERO),
            ReflowSince::Gap
        ));
        // A consumer at one needs generations 2.., all still held.
        assert!(matches!(log.since(gen_of(1)), ReflowSince::Stages(_)));
    }

    #[test]
    fn since_reports_a_gap_after_invalidate() {
        let mut log = ReflowLog::default();
        let applied = log.push(ReflowRemap::default());
        log.invalidate();
        assert!(matches!(log.since(applied), ReflowSince::Gap));
        assert!(matches!(
            log.since(ReflowGeneration::ZERO),
            ReflowSince::Gap
        ));
    }

    #[test]
    fn since_after_invalidate_is_up_to_date_for_a_consumer_at_latest() {
        let mut log = ReflowLog::default();
        log.push(ReflowRemap::default());
        log.invalidate();
        assert!(matches!(log.since(log.latest()), ReflowSince::Current));
    }

    #[test]
    fn a_reflow_after_invalidate_is_reachable_from_the_invalidated_generation() {
        let mut log = ReflowLog::default();
        log.push(ReflowRemap::default());
        log.invalidate();
        let after_invalidate = log.latest();
        log.push(ReflowRemap::default());
        let ReflowSince::Stages(stages) = log.since(after_invalidate) else {
            panic!("the one reflow after the reset is held");
        };
        assert_eq!(stages.len(), 1);
        // A consumer from before the reset still sees the gap.
        assert!(matches!(log.since(gen_of(1)), ReflowSince::Gap));
    }

    #[test]
    fn generations_are_never_reused_after_invalidate() {
        let mut log = ReflowLog::default();
        let before = log.push(ReflowRemap::default());
        log.invalidate();
        let after = log.push(ReflowRemap::default());
        assert!(after > before);
        assert_eq!(after, gen_of(3), "invalidate consumed one generation");
    }

    #[test]
    fn prune_through_keeps_the_newer_entries() {
        let mut log = ReflowLog::default();
        for _ in 0..4 {
            log.push(ReflowRemap::default());
        }
        log.prune_through(gen_of(2));
        let held: Vec<_> = log.entries().map(ReflowEntry::generation).collect();
        assert_eq!(held, vec![gen_of(3), gen_of(4)]);
        assert_eq!(log.latest(), gen_of(4), "pruning does not move latest");

        log.prune_through(gen_of(100));
        assert_eq!(log.entries().len(), 0);
        assert_eq!(log.latest(), gen_of(4));
        assert!(matches!(log.since(gen_of(4)), ReflowSince::Current));
    }

    #[test]
    fn prune_through_zero_removes_nothing() {
        let mut log = ReflowLog::default();
        log.push(ReflowRemap::default());
        log.prune_through(ReflowGeneration::ZERO);
        assert_eq!(log.entries().len(), 1);
    }

    // ── Recording by the emulator ───────────────────────────────────────────

    use crate::interface::TerminalEmulator;
    use crate::io::SelectionShape;
    use crate::snapshot::TerminalSnapshot;
    use freminal_buffer::buffer::{HistoryWrap, MappedCell};
    use freminal_common::buffer_states::row_number::RowNumber;

    /// 32 distinct characters, so a column identifies its character.
    const ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz012345";

    /// Line `n` of the fixture text: `L` and a three-digit number, then the
    /// alphabet. 36 characters, so it fits a 40-column terminal in one row and
    /// wraps into two at 20 columns.
    fn fixture_line(n: usize) -> String {
        format!("L{n:03}{ALPHABET}")
    }

    /// A headless emulator `width` columns wide holding 100 fixture lines,
    /// the oldest in scrollback.
    fn emulator_with_lines(width: usize) -> TerminalEmulator {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(width, 10, 8, 16);
        for n in 0..100 {
            emu.handle_incoming_data(format!("{}\r\n", fixture_line(n)).as_bytes());
        }
        emu
    }

    /// The row holding the first piece of fixture line 42, found by its text.
    ///
    /// Not row 42: the emulator starts as a 100-row grid and the first resize
    /// reflows it, which advances the row base to 1, so line `n` sits at row
    /// `n + 1`. Searching by text keeps the tests independent of that offset.
    fn row_of_line_42(emu: &TerminalEmulator) -> RowNumber {
        (0..300)
            .map(RowNumber::new)
            .find(|&row| {
                emu.extract_selection_text(row, 0, row, 3, SelectionShape::Linear) == "L042"
            })
            .unwrap_or(RowNumber::ZERO)
    }

    /// The single reflow `snapshot`'s log holds beyond `applied`.
    fn only_stage_since(snapshot: &TerminalSnapshot, applied: ReflowGeneration) -> &ReflowRemap {
        let ReflowSince::Stages(stages) = snapshot.reflow_since(applied) else {
            panic!("expected exactly one reflow since {applied:?}");
        };
        assert_eq!(stages.len(), 1, "exactly one reflow since {applied:?}");
        stages[0]
    }

    /// How many reflows `snapshot` carries: none when it carries no log.
    fn held_entries(snapshot: &TerminalSnapshot) -> usize {
        snapshot
            .reflow_log
            .as_ref()
            .map_or(0, |log| log.entries().len())
    }

    /// The text of the one cell at `(row, col)` in the emulator's buffer.
    fn cell_text(emu: &TerminalEmulator, row: RowNumber, col: usize) -> String {
        emu.extract_selection_text(row, col, row, col, SelectionShape::Linear)
    }

    #[test]
    fn narrowing_resize_records_one_entry_that_maps_a_cell_to_where_its_text_went() {
        let mut emu = emulator_with_lines(40);
        let before = emu.build_snapshot().reflow_latest;

        // Column 3 holds the last digit of the line number, so it differs
        // between neighbouring lines; column 30 is in the part that wraps.
        let old_row = row_of_line_42(&emu);
        let expected = |col: usize| {
            fixture_line(42)
                .chars()
                .nth(col)
                .map(String::from)
                .unwrap_or_default()
        };
        assert_eq!(expected(3), "2", "fixture");
        assert_eq!(cell_text(&emu, old_row, 3), "2", "fixture");
        assert_eq!(cell_text(&emu, old_row, 30), expected(30), "fixture");

        emu.handle_resize_event(20, 10, 8, 16);
        let snapshot = emu.build_snapshot();
        assert_eq!(snapshot.reflow_latest, before.next());
        let stage = only_stage_since(&snapshot, before);

        let (digit_row, digit_col) = stage
            .map_cell(old_row, 3)
            .unwrap_or((RowNumber::ZERO, usize::MAX));
        assert_eq!(digit_col, 3, "the first piece keeps its columns");
        assert_eq!(
            cell_text(&emu, digit_row, digit_col),
            "2",
            "the mapping landed on line 42, not its neighbour"
        );

        let (new_row, new_col) = stage
            .map_cell(old_row, 30)
            .unwrap_or((RowNumber::ZERO, usize::MAX));
        assert_eq!(
            new_row,
            digit_row.saturating_add(1),
            "column 30 moved to the second piece"
        );
        assert_eq!(
            new_col, 10,
            "column 30 is the 11th cell of the second piece"
        );
        assert_eq!(cell_text(&emu, new_row, new_col), expected(30));
    }

    #[test]
    fn widening_resize_records_one_entry_that_maps_a_cell_to_where_its_text_went() {
        let mut emu = emulator_with_lines(20);
        let before = emu.build_snapshot().reflow_latest;

        // At 20 columns line 42 is two rows; column 5 of the second piece is
        // column 25 of the line.
        let first_piece = row_of_line_42(&emu);
        let old_row = first_piece.saturating_add(1);
        let old_col = 5;
        let expected = fixture_line(42)
            .chars()
            .nth(25)
            .map(String::from)
            .unwrap_or_default();
        assert_eq!(cell_text(&emu, old_row, old_col), expected, "fixture");

        emu.handle_resize_event(40, 10, 8, 16);
        let snapshot = emu.build_snapshot();
        assert_eq!(snapshot.reflow_latest, before.next());
        let stage = only_stage_since(&snapshot, before);

        let (new_row, new_col) = stage
            .map_cell(old_row, old_col)
            .unwrap_or((RowNumber::ZERO, usize::MAX));
        assert_eq!(new_col, 25, "the line is one row again");
        assert_eq!(cell_text(&emu, new_row, new_col), expected);
        assert_eq!(
            emu.extract_selection_text(new_row, 0, new_row, 3, SelectionShape::Linear),
            "L042",
            "the mapping landed on line 42, not its neighbour"
        );
    }

    /// A height-only resize that has no blank rows to drop leaves no entry.
    #[test]
    fn height_only_resize_records_nothing() {
        let mut emu = emulator_with_lines(40);
        let before = emu.build_snapshot().reflow_latest;

        emu.handle_resize_event(40, 14, 8, 16);
        emu.handle_resize_event(40, 6, 8, 16);

        let snapshot = emu.build_snapshot();
        assert_eq!(snapshot.reflow_latest, before);
        assert!(matches!(
            snapshot.reflow_since(before),
            ReflowSince::Current
        ));
    }

    /// The emulator after `clear` and a prompt on the top screen row, with the
    /// rows under it blank. Returns it with the prompt's row and the last row
    /// of the screen, nine below it (a blank one, which a shrink drops first).
    fn cleared_screen_with_a_prompt() -> (TerminalEmulator, RowNumber, RowNumber) {
        let mut emu = emulator_with_lines(40);
        emu.handle_incoming_data(b"\x1b[2J\x1b[Hprompt");
        let prompt = (0..400)
            .map(RowNumber::new)
            .find(|&row| {
                emu.extract_selection_text(row, 0, row, 5, SelectionShape::Linear) == "prompt"
            })
            .unwrap_or(RowNumber::ZERO);
        assert_ne!(prompt, RowNumber::ZERO, "fixture: the prompt is on a row");
        (emu, prompt, prompt.saturating_add(9))
    }

    #[test]
    fn height_only_resize_that_drops_rows_records_a_truncation() {
        let (mut emu, prompt, blank) = cleared_screen_with_a_prompt();
        let before = emu.build_snapshot().reflow_latest;

        emu.handle_resize_event(40, 6, 8, 16);

        let snapshot = emu.build_snapshot();
        assert_eq!(snapshot.reflow_latest, before.next());
        let stage = only_stage_since(&snapshot, before);
        assert_eq!(stage.follow_cell(prompt, 2), MappedCell::At(prompt, 2));
        assert_eq!(
            stage.follow_cell(blank, 2),
            MappedCell::Gone,
            "a dropped row's number goes to the next row written"
        );
    }

    #[test]
    fn a_request_whose_corner_is_on_a_dropped_row_extracts_nothing() {
        let (mut emu, prompt, blank) = cleared_screen_with_a_prompt();
        let before = emu.build_snapshot().reflow_latest;
        let request = |emu: &TerminalEmulator, end: RowNumber| {
            emu.extract_selection_text_since(before, prompt, 0, end, 5, SelectionShape::Linear)
        };
        assert_eq!(request(&emu, prompt), "prompt", "fixture");

        emu.handle_resize_event(40, 6, 8, 16);
        // New output fills the numbers the dropped rows had.
        emu.handle_incoming_data(b"\r\nnew1\r\nnew2\r\nnew3\r\nnew4");

        assert_eq!(
            request(&emu, blank),
            "",
            "the copy must not take the text now on the dropped row's number"
        );
        assert_eq!(
            request(&emu, prompt),
            "prompt",
            "a request on rows that were kept is unaffected"
        );
    }

    #[test]
    fn deccolm_records_nothing_until_the_history_is_wrapped() {
        let mut emu = emulator_with_lines(40);
        let before = emu.build_snapshot().reflow_latest;

        emu.handle_incoming_data(b"\x1b[?3h");
        let wide = emu.build_snapshot();
        assert_eq!(wide.term_width, 132);
        assert_eq!(wide.reflow_latest, before, "no history row was touched");

        emu.handle_incoming_data(b"\x1b[?3l\x1b[?3h");
        assert_eq!(emu.build_snapshot().reflow_latest, before);

        assert_eq!(emu.wrap_pending_history(), HistoryWrap::Wrapped);
        let wrapped = emu.build_snapshot();
        assert_eq!(wrapped.reflow_latest, before.next());
        let _ = only_stage_since(&wrapped, before);
        assert_eq!(emu.wrap_pending_history(), HistoryWrap::NotNeeded);
    }

    #[test]
    fn full_reset_invalidates_the_log() {
        let mut emu = emulator_with_lines(40);
        let initial = emu.build_snapshot().reflow_latest;
        emu.handle_resize_event(20, 10, 8, 16);
        let reflowed = emu.build_snapshot().reflow_latest;
        assert!(reflowed > initial);

        emu.handle_incoming_data(b"\x1bc");
        let snapshot = emu.build_snapshot();
        assert!(snapshot.reflow_latest > reflowed);
        assert!(snapshot.reflow_log.is_none());
        assert!(matches!(snapshot.reflow_since(reflowed), ReflowSince::Gap));
        assert!(matches!(snapshot.reflow_since(initial), ReflowSince::Gap));
    }

    #[test]
    fn snapshots_without_a_reflow_between_share_the_log() {
        let mut emu = emulator_with_lines(40);
        emu.handle_resize_event(20, 10, 8, 16);
        let first = emu.build_snapshot();
        emu.handle_incoming_data(b"more output\r\n");
        let second = emu.build_snapshot();
        let (Some(first_log), Some(second_log)) = (&first.reflow_log, &second.reflow_log) else {
            panic!("a reflow is in the log until it is acknowledged");
        };
        assert!(Arc::ptr_eq(first_log, second_log));

        // A reflow replaces the log for later snapshots and leaves the earlier
        // snapshot's untouched.
        let held = held_entries(&first);
        emu.handle_resize_event(30, 10, 8, 16);
        let third = emu.build_snapshot();
        let Some(third_log) = &third.reflow_log else {
            panic!("a reflow is in the log until it is acknowledged");
        };
        assert!(!Arc::ptr_eq(first_log, third_log));
        assert_eq!(held_entries(&first), held);
        assert_eq!(held_entries(&third), held + 1);
    }

    #[test]
    fn a_snapshot_carries_no_log_while_it_is_empty() {
        // The fixture's first resize reflows the initial grid; acknowledging
        // it empties the log, which is the steady state.
        let mut emu = emulator_with_lines(40);
        let latest = emu.build_snapshot().reflow_latest;
        emu.internal.handler.acknowledge_reflow(latest);
        let steady = emu.build_snapshot();
        assert!(steady.reflow_log.is_none(), "everything was acknowledged");
        assert_eq!(steady.reflow_latest, latest);
        assert!(matches!(steady.reflow_since(latest), ReflowSince::Current));

        // A snapshot of a terminal that never reflowed is at generation zero
        // with no log either.
        let (mut fresh, _rx) = TerminalEmulator::new_headless(None);
        let fresh = fresh.build_snapshot();
        assert!(fresh.reflow_log.is_none());
        assert_eq!(fresh.reflow_latest, ReflowGeneration::ZERO);
    }

    #[test]
    fn a_reflow_makes_the_snapshot_carry_the_log_and_acknowledging_it_drops_it_again() {
        let mut emu = emulator_with_lines(40);
        let before = emu.build_snapshot().reflow_latest;
        emu.internal.handler.acknowledge_reflow(before);
        assert!(emu.build_snapshot().reflow_log.is_none(), "fixture");

        emu.handle_resize_event(20, 10, 8, 16);
        let reflowed = emu.build_snapshot();
        assert_eq!(held_entries(&reflowed), 1);
        assert_eq!(reflowed.reflow_latest, before.next());
        let _ = only_stage_since(&reflowed, before);

        emu.internal
            .handler
            .acknowledge_reflow(reflowed.reflow_latest);
        let acknowledged = emu.build_snapshot();
        assert!(
            acknowledged.reflow_log.is_none(),
            "everything was acknowledged"
        );
        assert_eq!(
            acknowledged.reflow_latest, reflowed.reflow_latest,
            "acknowledging does not move the latest generation"
        );
        assert!(matches!(
            acknowledged.reflow_since(reflowed.reflow_latest),
            ReflowSince::Current
        ));
        assert!(
            matches!(acknowledged.reflow_since(before), ReflowSince::Gap),
            "a consumer behind the latest, with nothing to translate through, has a gap"
        );
    }

    #[test]
    fn reflow_since_answers_current_stages_and_gap() {
        let mut emu = emulator_with_lines(40);
        let initial = emu.build_snapshot().reflow_latest;
        emu.handle_resize_event(20, 10, 8, 16);
        emu.handle_resize_event(30, 10, 8, 16);
        let snapshot = emu.build_snapshot();

        assert!(matches!(
            snapshot.reflow_since(snapshot.reflow_latest),
            ReflowSince::Current
        ));
        assert!(matches!(
            snapshot.reflow_since(snapshot.reflow_latest.next()),
            ReflowSince::Current
        ));
        let ReflowSince::Stages(all) = snapshot.reflow_since(initial) else {
            panic!("both reflows are held");
        };
        assert_eq!(all.len(), 2);
        let ReflowSince::Stages(tail) = snapshot.reflow_since(initial.next()) else {
            panic!("the second reflow is held");
        };
        assert_eq!(tail.len(), 1);

        // A reset discards the log and leaves nothing to translate through.
        emu.handle_incoming_data(b"\x1bc");
        let reset = emu.build_snapshot();
        assert!(reset.reflow_log.is_none());
        assert!(matches!(
            reset.reflow_since(snapshot.reflow_latest),
            ReflowSince::Gap
        ));
        assert!(matches!(
            reset.reflow_since(reset.reflow_latest),
            ReflowSince::Current
        ));
    }

    #[test]
    fn the_emulator_keeps_at_most_the_cap_without_acknowledgement() {
        let mut emu = emulator_with_lines(40);
        for i in 0..(MAX_REFLOW_LOG_ENTRIES * 2) {
            emu.handle_resize_event(20 + (i % 2) * 10, 10, 8, 16);
        }
        let snapshot = emu.build_snapshot();
        assert_eq!(held_entries(&snapshot), MAX_REFLOW_LOG_ENTRIES);
        assert!(matches!(
            snapshot.reflow_since(ReflowGeneration::ZERO),
            ReflowSince::Gap
        ));
    }

    #[test]
    fn acknowledging_prunes_through_the_generation_and_keeps_the_rest() {
        let mut emu = emulator_with_lines(40);
        let initial = emu.build_snapshot();
        let before = initial.reflow_latest;
        emu.handle_resize_event(20, 10, 8, 16);
        emu.handle_resize_event(30, 10, 8, 16);
        let both = emu.build_snapshot();
        assert_eq!(both.reflow_latest, before.next().next());

        emu.internal.handler.acknowledge_reflow(before.next());
        let pruned = emu.build_snapshot();
        let held: Vec<_> = pruned
            .reflow_log
            .iter()
            .flat_map(|log| log.entries())
            .map(ReflowEntry::generation)
            .collect();
        assert_eq!(held, vec![before.next().next()]);
        // The earlier snapshot still holds everything it did.
        assert_eq!(held_entries(&both), held_entries(&initial) + 2);
    }

    // ── Copy requests that outlive a reflow ─────────────────────────────────

    /// The whole of fixture line 42 in the 40-column fixture, as a request
    /// formed before a reflow names it: `row`, columns 0 to 35.
    fn line_42_request(emu: &TerminalEmulator, reflow: ReflowGeneration, row: RowNumber) -> String {
        emu.extract_selection_text_since(reflow, row, 0, row, 35, SelectionShape::Linear)
    }

    #[test]
    fn a_request_tagged_before_a_narrowing_reflow_still_extracts_its_text() {
        let mut emu = emulator_with_lines(40);
        let before = emu.build_snapshot().reflow_latest;
        let row = row_of_line_42(&emu);
        assert_eq!(
            line_42_request(&emu, before, row),
            fixture_line(42),
            "fixture"
        );

        emu.handle_resize_event(20, 10, 8, 16);

        let text = line_42_request(&emu, before, row);
        // The line is two rows now; whether the extraction marks the wrap is
        // not what is under test.
        assert_eq!(
            text.replace('\n', ""),
            fixture_line(42),
            "the old row numbers are carried through the reflow"
        );
    }

    #[test]
    fn the_generation_tag_decides_whether_a_request_is_translated() {
        let mut emu = emulator_with_lines(40);
        let before = emu.build_snapshot().reflow_latest;
        let row = row_of_line_42(&emu);
        emu.handle_resize_event(20, 10, 8, 16);
        let after = emu.build_snapshot().reflow_latest;
        assert!(after > before);

        // The same row numbers tagged as already current are taken at face
        // value, which at 20 columns is a different piece of text.
        assert_eq!(
            line_42_request(&emu, after, row),
            emu.extract_selection_text(row, 0, row, 35, SelectionShape::Linear),
            "a current tag is the plain extraction"
        );
        assert_ne!(
            line_42_request(&emu, after, row).replace('\n', ""),
            fixture_line(42)
        );
        assert_eq!(
            line_42_request(&emu, before, row).replace('\n', ""),
            fixture_line(42)
        );
    }

    #[test]
    fn a_request_older_than_the_log_extracts_nothing() {
        let mut emu = emulator_with_lines(40);
        let before = emu.build_snapshot().reflow_latest;
        let row = row_of_line_42(&emu);
        for i in 0..=MAX_REFLOW_LOG_ENTRIES {
            emu.handle_resize_event(20 + (i % 2) * 10, 10, 8, 16);
        }
        let snapshot = emu.build_snapshot();
        assert!(matches!(snapshot.reflow_since(before), ReflowSince::Gap));

        assert_eq!(line_42_request(&emu, before, row), "");
    }

    #[test]
    fn a_request_older_than_a_full_reset_extracts_nothing() {
        let mut emu = emulator_with_lines(40);
        let before = emu.build_snapshot().reflow_latest;
        let row = row_of_line_42(&emu);
        emu.handle_incoming_data(b"\x1bc");

        assert_eq!(line_42_request(&emu, before, row), "");
    }

    #[test]
    fn a_request_whose_corner_was_evicted_before_the_reflow_extracts_nothing() {
        let mut emu = emulator_with_lines(40);
        let before = emu.build_snapshot().reflow_latest;
        let row = row_of_line_42(&emu);
        // Row 0 is below the buffer's first row: the first resize advanced it.
        let evicted = RowNumber::ZERO;
        assert!(
            !emu.extract_selection_text_since(before, evicted, 0, row, 35, SelectionShape::Linear)
                .is_empty(),
            "fixture: an unreflowed request clamps to the buffer"
        );

        emu.handle_resize_event(20, 10, 8, 16);

        assert_eq!(
            emu.extract_selection_text_since(before, evicted, 0, row, 35, SelectionShape::Linear),
            ""
        );
    }

    /// A request from fixture line 42 to a row far past the buffer's last row
    /// (the end corner Select All leaves in a young terminal), tagged before
    /// `resize_to` reflows the buffer, still extracts every character the
    /// unreflowed request did. Whether the extraction marks wraps is not under
    /// test.
    fn assert_past_end_request_survives(width: usize, resize_to: usize) {
        let mut emu = emulator_with_lines(width);
        let before = emu.build_snapshot().reflow_latest;
        let row = row_of_line_42(&emu);
        let past_the_end = RowNumber::new(5_000);
        let request = |emu: &TerminalEmulator| {
            emu.extract_selection_text_since(
                before,
                row,
                0,
                past_the_end,
                width - 1,
                SelectionShape::Linear,
            )
            .replace('\n', "")
        };
        let unreflowed = request(&emu);
        assert!(
            unreflowed.starts_with("L042"),
            "fixture: the request clamps to the buffer"
        );

        emu.handle_resize_event(resize_to, 10, 8, 16);

        assert_eq!(request(&emu), unreflowed);
    }

    #[test]
    fn a_request_ending_past_the_last_row_survives_a_narrowing_reflow() {
        assert_past_end_request_survives(40, 20);
    }

    #[test]
    fn a_request_ending_past_the_last_row_survives_a_widening_reflow() {
        assert_past_end_request_survives(20, 40);
    }

    #[test]
    fn a_block_request_is_carried_through_a_widening_reflow() {
        let mut emu = emulator_with_lines(20);
        let before = emu.build_snapshot().reflow_latest;
        // At 20 columns line 42 is two rows; its first piece starts with `L042`.
        let first_piece = row_of_line_42(&emu);
        let request = |emu: &TerminalEmulator, reflow| {
            emu.extract_selection_text_since(
                reflow,
                first_piece,
                0,
                first_piece,
                3,
                SelectionShape::Block,
            )
        };
        assert_eq!(request(&emu, before), "L042", "fixture");

        emu.handle_resize_event(40, 10, 8, 16);

        assert_eq!(request(&emu, before), "L042");
        assert_ne!(
            emu.extract_selection_text(first_piece, 0, first_piece, 3, SelectionShape::Block),
            "L042",
            "the untranslated numbers name other text after the reflow"
        );
    }

    // ── Row renumbering by scrolling ────────────────────────────────────────

    /// A 20x10 emulator with scrollback, `STATUS` on the last screen row and
    /// a scroll region over the rows above it, the cursor on the region's
    /// bottom row. A line feed there scrolls a line into the scrollback and
    /// moves the status line's row number up by one.
    ///
    /// Returns the emulator with the log emptied and everything published.
    fn status_line_emulator() -> (TerminalEmulator, RowNumber) {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(20, 10, 8, 16);
        for n in 0..30 {
            emu.handle_incoming_data(format!("line {n:02}\r\n").as_bytes());
        }
        emu.handle_incoming_data(b"\x1b[10;1HSTATUS\x1b[1;9r\x1b[9;1H");
        let latest = emu.build_snapshot().reflow_latest;
        emu.internal.handler.acknowledge_reflow(latest);
        let row = row_of_status(&emu);
        (emu, row)
    }

    /// The row currently holding the text `STATUS`, found by its text.
    fn row_of_status(emu: &TerminalEmulator) -> RowNumber {
        (0..400)
            .map(RowNumber::new)
            .find(|&row| {
                emu.extract_selection_text(row, 0, row, 5, SelectionShape::Linear) == "STATUS"
            })
            .unwrap_or(RowNumber::ZERO)
    }

    /// Carry a cell through every stage, oldest first.
    fn carry(stages: &[&ReflowRemap], row: RowNumber, col: usize) -> Option<(RowNumber, usize)> {
        stages.iter().try_fold((row, col), |(row, col), stage| {
            match stage.follow_cell(row, col) {
                MappedCell::At(row, col) => Some((row, col)),
                MappedCell::Gone => None,
            }
        })
    }

    /// Scroll the region by `lines` lines in one batch.
    fn scroll_region(emu: &mut TerminalEmulator, lines: usize) {
        emu.handle_incoming_data("\n".repeat(lines).as_bytes());
    }

    #[test]
    fn a_batch_that_scrolls_many_times_records_one_entry_that_follows_the_status_line() {
        let (mut emu, status) = status_line_emulator();
        assert_ne!(status, RowNumber::ZERO, "fixture: the status line is found");
        let before = emu.build_snapshot().reflow_latest;

        scroll_region(&mut emu, 5);

        let snapshot = emu.build_snapshot();
        assert_eq!(snapshot.reflow_latest, before.next());
        assert_eq!(held_entries(&snapshot), 1);
        let stage = only_stage_since(&snapshot, before);
        let (row, col) = stage
            .map_cell(status, 2)
            .unwrap_or((RowNumber::ZERO, usize::MAX));
        assert_eq!((row, col), (status.saturating_add(5), 2));
        assert_eq!(row_of_status(&emu), row, "the text is where the stage says");
    }

    #[test]
    fn a_translation_recorded_before_any_snapshot_is_chained_into_the_same_entry() {
        let (mut emu, status) = status_line_emulator();
        let before = emu.build_snapshot().reflow_latest;

        scroll_region(&mut emu, 2);
        scroll_region(&mut emu, 3);

        let snapshot = emu.build_snapshot();
        assert_eq!(
            snapshot.reflow_latest,
            before.next(),
            "the second batch did not start a generation"
        );
        assert_eq!(held_entries(&snapshot), 1);
        let stage = only_stage_since(&snapshot, before);
        assert_eq!(
            stage.map_cell(status, 0),
            Some((status.saturating_add(5), 0)),
            "both batches' moves apply, in order"
        );
    }

    #[test]
    fn a_translation_after_a_snapshot_is_a_new_generation() {
        let (mut emu, status) = status_line_emulator();
        let before = emu.build_snapshot().reflow_latest;

        scroll_region(&mut emu, 2);
        let first = emu.build_snapshot();
        scroll_region(&mut emu, 3);
        let second = emu.build_snapshot();

        assert_eq!(first.reflow_latest, before.next());
        assert_eq!(second.reflow_latest, before.next().next());
        assert_eq!(held_entries(&first), 1, "the published entry is untouched");
        assert_eq!(held_entries(&second), 2);
        let ReflowSince::Stages(stages) = second.reflow_since(before) else {
            panic!("both entries are held");
        };
        assert_eq!(stages.len(), 2);
        assert_eq!(
            carry(&stages, status, 0),
            Some((status.saturating_add(5), 0))
        );
        let ReflowSince::Stages(tail) = second.reflow_since(first.reflow_latest) else {
            panic!("a consumer that applied the first entry needs the second");
        };
        assert_eq!(
            carry(&tail, status.saturating_add(2), 0),
            Some((status.saturating_add(5), 0))
        );
    }

    #[test]
    fn building_snapshots_does_not_unshare_the_log() {
        let (mut emu, _status) = status_line_emulator();
        scroll_region(&mut emu, 1);
        let first = emu.build_snapshot();
        let second = emu.build_snapshot();
        let (Some(first_log), Some(second_log)) = (&first.reflow_log, &second.reflow_log) else {
            panic!("the entry is held until it is acknowledged");
        };
        assert!(Arc::ptr_eq(first_log, second_log));
    }

    /// Nine published single-line scrolls from a log that starts empty, so the
    /// ninth overflows the cap.
    fn nine_published_scrolls(emu: &mut TerminalEmulator) {
        for _ in 0..=MAX_REFLOW_LOG_ENTRIES {
            scroll_region(emu, 1);
            let _ = emu.build_snapshot();
        }
    }

    #[test]
    fn overflowing_splice_only_entries_fold_instead_of_dropping() {
        let (mut emu, status) = status_line_emulator();
        let start = emu.build_snapshot().reflow_latest;

        nine_published_scrolls(&mut emu);

        let snapshot = emu.build_snapshot();
        assert_eq!(held_entries(&snapshot), MAX_REFLOW_LOG_ENTRIES);
        // Folding keeps the newest generation and the number of entries at the
        // cap; the oldest entry now spans two generations.
        assert_eq!(
            snapshot.reflow_latest,
            (0..=MAX_REFLOW_LOG_ENTRIES).fold(start, |g, _| g.next())
        );

        // A consumer at the folded entry's start is carried through all of it.
        let ReflowSince::Stages(stages) = snapshot.reflow_since(start) else {
            panic!("a consumer at the start of the folded entry is not behind a gap");
        };
        assert_eq!(stages.len(), MAX_REFLOW_LOG_ENTRIES);
        let moved = status.saturating_add(MAX_REFLOW_LOG_ENTRIES + 1);
        assert_eq!(carry(&stages, status, 3), Some((moved, 3)));
        assert_eq!(row_of_status(&emu), moved);

        // A consumer strictly inside the folded span, or before it, cannot be
        // carried across.
        assert!(matches!(
            snapshot.reflow_since(start.next()),
            ReflowSince::Gap
        ));
        assert!(matches!(
            snapshot.reflow_since(ReflowGeneration::ZERO),
            ReflowSince::Gap
        ));
        // One that applied the folded entry's end needs only the later ones.
        let ReflowSince::Stages(tail) = snapshot.reflow_since(start.next().next()) else {
            panic!("the entries after the folded one are held");
        };
        assert_eq!(tail.len(), MAX_REFLOW_LOG_ENTRIES - 1);
    }

    #[test]
    fn overflow_folds_the_splices_after_a_reflow_entry_and_keeps_the_reflow() {
        let (mut emu, _status) = status_line_emulator();
        let start = emu.build_snapshot().reflow_latest;
        emu.handle_resize_event(10, 10, 8, 16);
        let _ = emu.build_snapshot();
        // A resize may move the margins; set the region and cursor again.
        emu.handle_incoming_data(b"\x1b[1;9r\x1b[9;1H");
        // The resize entry and eight scrolls: nine entries, one over the cap.
        for _ in 0..MAX_REFLOW_LOG_ENTRIES {
            scroll_region(&mut emu, 1);
            let _ = emu.build_snapshot();
        }

        let snapshot = emu.build_snapshot();
        assert_eq!(held_entries(&snapshot), MAX_REFLOW_LOG_ENTRIES);
        let ReflowSince::Stages(stages) = snapshot.reflow_since(start) else {
            panic!("the reflow is still held, so a consumer before it is carried across");
        };
        assert_eq!(stages.len(), MAX_REFLOW_LOG_ENTRIES);
        let first = snapshot
            .reflow_log
            .as_ref()
            .and_then(|log| log.entries().next().map(ReflowEntry::generation));
        assert_eq!(first, Some(start.next()), "the reflow entry is the oldest");
        assert!(
            matches!(snapshot.reflow_since(start.next()), ReflowSince::Stages(_)),
            "a consumer past the reflow still gets the scrolls"
        );
    }

    #[test]
    fn a_request_tagged_before_a_scroll_is_carried_through_it() {
        let (mut emu, status) = status_line_emulator();
        let before = emu.build_snapshot().reflow_latest;
        let request = |emu: &TerminalEmulator| {
            emu.extract_selection_text_since(before, status, 0, status, 5, SelectionShape::Linear)
        };
        assert_eq!(request(&emu), "STATUS", "fixture");

        scroll_region(&mut emu, 4);

        assert_eq!(request(&emu), "STATUS", "the old row number is translated");
        assert_ne!(
            emu.extract_selection_text(status, 0, status, 5, SelectionShape::Linear),
            "STATUS",
            "the untranslated number now names other text"
        );
    }

    #[test]
    fn acknowledging_nothing_new_leaves_the_log_shared() {
        let mut emu = emulator_with_lines(40);
        emu.handle_resize_event(20, 10, 8, 16);
        let first = emu.build_snapshot();
        emu.internal
            .handler
            .acknowledge_reflow(ReflowGeneration::ZERO);
        let second = emu.build_snapshot();
        let (Some(first_log), Some(second_log)) = (&first.reflow_log, &second.reflow_log) else {
            panic!("the unacknowledged reflow is still in the log");
        };
        assert!(Arc::ptr_eq(first_log, second_log));
    }

    // ── The stage cap, folding anywhere, and mixed batches ──────────────────

    use freminal_common::buffer_states::terminal_output::TerminalOutput;

    /// A remap of `n` splice stages that never compose into one another (an
    /// insert, a remove, an insert...), so it holds exactly `n` stages.
    fn splice_stages(n: usize) -> ReflowRemap {
        let mut remap = ReflowRemap::default();
        for i in 0..n {
            remap.chain(if i % 2 == 0 {
                ReflowRemap::splice(RowNumber::new(5), 0, 1, RowNumber::new(20))
            } else {
                ReflowRemap::splice(RowNumber::new(5), 1, 0, RowNumber::new(21))
            });
        }
        remap
    }

    /// The stage count of every entry of `log`, oldest first.
    fn entry_stages(log: &ReflowLog) -> Vec<usize> {
        log.entries()
            .map(|entry| entry.remap().stage_count())
            .collect()
    }

    /// Stages held by all of `log`'s entries.
    fn total_stages(log: &ReflowLog) -> usize {
        entry_stages(log).iter().sum()
    }

    #[test]
    fn the_test_remaps_hold_the_stages_they_claim() {
        for n in [0, 1, 2, 7, 128, 256] {
            assert_eq!(splice_stages(n).stage_count(), n);
        }
        assert!(splice_stages(3).is_splice_only());
    }

    #[test]
    fn stage_count_after_chain_matches_what_chain_leaves() {
        let composing = ReflowRemap::splice(RowNumber::new(5), 0, 1, RowNumber::new(20));
        let next = ReflowRemap::splice(RowNumber::new(6), 0, 1, RowNumber::new(21));
        let mut chained = composing;
        assert_eq!(chained.stage_count_after_chain(&next), 1, "they compose");
        chained.chain(next);
        assert_eq!(chained.stage_count(), 1);

        for (a, b) in [(0, 5), (3, 0), (4, 4), (255, 1)] {
            let mut left = splice_stages(a);
            let right = splice_stages(b);
            let predicted = left.stage_count_after_chain(&right);
            left.chain(right);
            assert_eq!(left.stage_count(), predicted, "{a} then {b}");
        }
    }

    #[test]
    fn a_remap_of_exactly_the_stage_cap_is_stored() {
        let mut log = ReflowLog::default();
        let generation = log.push(splice_stages(MAX_REFLOW_ENTRY_STAGES));
        assert_eq!(generation, gen_of(1));
        assert_eq!(entry_stages(&log), vec![MAX_REFLOW_ENTRY_STAGES]);
    }

    #[test]
    fn a_remap_one_past_the_stage_cap_invalidates_the_log_instead_of_being_stored() {
        let mut log = ReflowLog::default();
        let before = log.push(splice_stages(2));
        log.push(splice_stages(3));

        let generation = log.push(splice_stages(MAX_REFLOW_ENTRY_STAGES + 1));

        assert!(log.is_empty(), "nothing is stored, and the old entries go");
        assert_eq!(generation, log.latest());
        assert_eq!(generation, gen_of(3), "the invalidation took a generation");
        assert!(matches!(log.since(before), ReflowSince::Gap));
        assert!(matches!(log.since(generation), ReflowSince::Current));

        // The log works afterwards, from the invalidated generation.
        log.push(splice_stages(1));
        assert!(matches!(log.since(generation), ReflowSince::Stages(_)));
    }

    #[test]
    fn a_record_larger_than_the_stage_cap_invalidates_even_onto_an_unpublished_entry() {
        let mut log = ReflowLog::default();
        log.record(splice_stages(1));
        log.record(splice_stages(MAX_REFLOW_ENTRY_STAGES + 1));
        assert!(log.is_empty());
        assert_eq!(log.latest(), gen_of(2));
    }

    #[test]
    fn chaining_up_to_exactly_the_stage_cap_stays_one_generation() {
        let mut log = ReflowLog::default();
        log.record(splice_stages(MAX_REFLOW_ENTRY_STAGES - 1));
        let generation = log.record(splice_stages(1));
        assert_eq!(generation, gen_of(1), "no new generation");
        assert_eq!(entry_stages(&log), vec![MAX_REFLOW_ENTRY_STAGES]);
    }

    #[test]
    fn chaining_one_past_the_stage_cap_starts_a_new_generation() {
        let mut log = ReflowLog::default();
        log.record(splice_stages(MAX_REFLOW_ENTRY_STAGES));
        let generation = log.record(splice_stages(1));
        assert_eq!(generation, gen_of(2));
        assert_eq!(entry_stages(&log), vec![MAX_REFLOW_ENTRY_STAGES, 1]);
        let ReflowSince::Stages(stages) = log.since(ReflowGeneration::ZERO) else {
            panic!("both entries are held");
        };
        assert_eq!(stages.len(), 2);
    }

    /// Nine entries of `each` stages pushed one after another: one over the
    /// entry limit, so the log has to fold or drop.
    fn nine_entries_of(each: usize) -> ReflowLog {
        let mut log = ReflowLog::default();
        for _ in 0..=MAX_REFLOW_LOG_ENTRIES {
            log.push(splice_stages(each));
        }
        log
    }

    #[test]
    fn a_fold_that_lands_exactly_on_the_stage_cap_happens() {
        let log = nine_entries_of(MAX_REFLOW_ENTRY_STAGES / 2);

        assert_eq!(log.entries().len(), MAX_REFLOW_LOG_ENTRIES);
        assert_eq!(
            log.entries().next().map(ReflowEntry::generation),
            Some(gen_of(2))
        );
        assert_eq!(entry_stages(&log)[0], MAX_REFLOW_ENTRY_STAGES);
        assert!(matches!(
            log.since(ReflowGeneration::ZERO),
            ReflowSince::Stages(_)
        ));
        assert!(matches!(log.since(gen_of(1)), ReflowSince::Gap), "inside");
    }

    #[test]
    fn a_fold_one_past_the_stage_cap_drops_the_oldest_instead() {
        let log = nine_entries_of(MAX_REFLOW_ENTRY_STAGES / 2 + 1);

        assert_eq!(log.entries().len(), MAX_REFLOW_LOG_ENTRIES);
        assert_eq!(
            log.entries().next().map(ReflowEntry::generation),
            Some(gen_of(2))
        );
        assert!(
            entry_stages(&log)
                .iter()
                .all(|&stages| stages == MAX_REFLOW_ENTRY_STAGES / 2 + 1),
            "nothing was folded"
        );
        assert!(matches!(
            log.since(ReflowGeneration::ZERO),
            ReflowSince::Gap
        ));
        assert!(matches!(log.since(gen_of(1)), ReflowSince::Stages(_)));
    }

    #[test]
    fn a_splice_only_pair_is_folded_even_when_it_is_not_the_oldest() {
        let mut log = ReflowLog::default();
        // A reflow entry (not splice-only), then splices.
        log.push(ReflowRemap::default());
        for _ in 0..(2 * MAX_REFLOW_LOG_ENTRIES) {
            log.push(splice_stages(1));
        }

        assert_eq!(log.entries().len(), MAX_REFLOW_LOG_ENTRIES);
        let first = log.entries().next();
        assert_eq!(first.map(ReflowEntry::generation), Some(gen_of(1)));
        assert_eq!(first.map(ReflowEntry::start), Some(ReflowGeneration::ZERO));
        assert_eq!(
            first.map(|entry| entry.remap().stage_count()),
            Some(0),
            "the reflow entry is intact"
        );
        // A consumer from before the reflow is carried through everything.
        let ReflowSince::Stages(stages) = log.since(ReflowGeneration::ZERO) else {
            panic!("the reflow is held, and the splices after it were folded, not dropped");
        };
        assert_eq!(stages.len(), MAX_REFLOW_LOG_ENTRIES);
        assert_eq!(
            stages
                .iter()
                .map(|stage| stage.stage_count())
                .sum::<usize>(),
            2 * MAX_REFLOW_LOG_ENTRIES
        );
    }

    #[test]
    fn entries_stay_contiguous_after_a_fold_away_from_the_front() {
        let mut log = ReflowLog::default();
        log.push(ReflowRemap::default());
        for _ in 0..(2 * MAX_REFLOW_LOG_ENTRIES) {
            log.push(splice_stages(1));
        }
        let mut end = ReflowGeneration::ZERO;
        for entry in log.entries() {
            assert_eq!(entry.start(), end, "each entry starts where one ended");
            assert!(entry.generation() > entry.start());
            end = entry.generation();
        }
        assert_eq!(end, log.latest());
    }

    #[test]
    fn a_consumer_inside_a_fold_away_from_the_front_gets_a_gap() {
        let mut log = ReflowLog::default();
        log.push(ReflowRemap::default());
        for _ in 0..(2 * MAX_REFLOW_LOG_ENTRIES) {
            log.push(splice_stages(1));
        }
        let Some(folded) = log
            .entries()
            .find(|entry| entry.generation() > entry.start().next())
        else {
            panic!("sixteen splices over seven slots must have folded");
        };
        let (start, end) = (folded.start(), folded.generation());
        let inside = start.next();

        assert!(matches!(log.since(inside), ReflowSince::Gap));
        assert!(matches!(log.since(start), ReflowSince::Stages(_)));
        assert!(
            matches!(
                log.since(end),
                ReflowSince::Stages(_) | ReflowSince::Current
            ),
            "a consumer past the fold is unaffected"
        );
    }

    #[test]
    fn acknowledging_a_generation_a_fold_swallowed_keeps_the_fold_and_the_gap() {
        let mut log = ReflowLog::default();
        log.push(ReflowRemap::default());
        for _ in 0..(2 * MAX_REFLOW_LOG_ENTRIES) {
            log.push(splice_stages(1));
        }
        let Some(folded) = log
            .entries()
            .find(|entry| entry.generation() > entry.start().next())
        else {
            panic!("sixteen splices over seven slots must have folded");
        };
        let (start, end) = (folded.start(), folded.generation());
        let swallowed = start.next();
        let held_before = log.entries().len();

        log.prune_through(swallowed);

        // Everything at or below the swallowed generation went; the fold spans
        // past it and stays, and the consumer, inside it, still has a gap.
        assert!(log.entries().all(|entry| entry.generation() > swallowed));
        assert!(log.entries().any(|entry| entry.generation() == end));
        assert!(log.entries().len() <= held_before);
        assert!(matches!(log.since(swallowed), ReflowSince::Gap));
        assert_eq!(log.latest(), gen_of(17), "the reflow and sixteen splices");
    }

    #[test]
    fn generation_arithmetic_at_the_top_of_the_range_does_not_panic() {
        // Reaching the top takes 2^64 reflows, one per batch at most, so no
        // real run gets there; the saturating `next` and the plain
        // comparisons in `since` are checked here only so that they cannot
        // panic or wrap.
        let mut log = ReflowLog {
            latest: ReflowGeneration(u64::MAX - 1),
            ..ReflowLog::default()
        };
        log.push(splice_stages(1));
        log.push(splice_stages(1));
        assert_eq!(log.latest(), ReflowGeneration(u64::MAX));
        assert!(matches!(log.since(log.latest()), ReflowSince::Current));
        let _ = log.since(ReflowGeneration(u64::MAX - 1));
        log.invalidate();
        assert_eq!(log.latest(), ReflowGeneration(u64::MAX));
        log.prune_through(ReflowGeneration(u64::MAX));
        assert!(log.is_empty());
    }

    /// The emulator's reflow log, to look at its entries.
    fn handler_log(emu: &TerminalEmulator) -> &ReflowLog {
        emu.internal.handler.reflow_log()
    }

    #[test]
    fn a_resize_after_an_unpublished_scroll_entry_is_its_own_entry() {
        let (mut emu, _status) = status_line_emulator();
        let before = emu.build_snapshot().reflow_latest;

        scroll_region(&mut emu, 2);
        emu.handle_resize_event(10, 10, 8, 16);

        let log = handler_log(&emu);
        assert_eq!(log.latest(), before.next().next(), "two generations");
        let kinds: Vec<bool> = log
            .entries()
            .map(|entry| entry.remap().is_splice_only())
            .collect();
        assert_eq!(kinds, vec![true, false], "the scroll, then the resize");
    }

    #[test]
    fn a_scroll_after_an_unpublished_resize_entry_chains_into_it_and_is_not_foldable() {
        let (mut emu, _status) = status_line_emulator();
        let before = emu.build_snapshot().reflow_latest;

        emu.handle_resize_event(10, 10, 8, 16);
        emu.handle_incoming_data(b"\x1b[1;9r\x1b[9;1H");
        scroll_region(&mut emu, 2);

        let log = handler_log(&emu);
        assert_eq!(log.latest(), before.next(), "chained, no new generation");
        assert_eq!(log.entries().len(), 1);
        assert!(
            log.entries().all(|entry| !entry.remap().is_splice_only()),
            "a resize stage is in the entry"
        );
        let stages = entry_stages(log)[0];
        assert!(stages >= 2, "the reflow and the splice: {stages}");

        // Overflow with that entry at the front: scrolls fold among
        // themselves and the resize entry survives.
        for _ in 0..(2 * MAX_REFLOW_LOG_ENTRIES) {
            scroll_region(&mut emu, 1);
            let _ = emu.build_snapshot();
        }
        let snapshot = emu.build_snapshot();
        assert_eq!(held_entries(&snapshot), MAX_REFLOW_LOG_ENTRIES);
        let first = snapshot
            .reflow_log
            .as_ref()
            .and_then(|log| log.entries().next());
        assert_eq!(first.map(ReflowEntry::generation), Some(before.next()));
        assert_eq!(
            first.map(|entry| entry.remap().is_splice_only()),
            Some(false)
        );
        assert!(matches!(
            snapshot.reflow_since(before),
            ReflowSince::Stages(_)
        ));
    }

    #[test]
    fn a_resize_inside_a_batch_takes_the_pending_scroll_into_its_entry() {
        let (mut emu, _status) = status_line_emulator();
        let before = emu.build_snapshot().reflow_latest;

        // Two scrolls the batch-end record has not taken yet.
        emu.internal
            .handler
            .process_outputs(&[TerminalOutput::Newline, TerminalOutput::Newline]);
        assert_eq!(handler_log(&emu).latest(), before, "nothing recorded yet");

        emu.handle_resize_event(10, 10, 8, 16);

        let log = handler_log(&emu);
        assert_eq!(log.latest(), before.next(), "one entry for both");
        assert_eq!(log.entries().len(), 1);
        assert!(log.entries().all(|entry| !entry.remap().is_splice_only()));
        assert!(entry_stages(log)[0] >= 2, "the splice and the reflow");
    }

    /// A 40x24 emulator with scrollback and a scroll region over rows 1 to
    /// 23, the cursor on its last row, the log emptied and published.
    fn hostile_emulator() -> TerminalEmulator {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(40, 24, 8, 16);
        for n in 0..60 {
            emu.handle_incoming_data(format!("line {n:02}\r\n").as_bytes());
        }
        emu.handle_incoming_data(b"\x1b[1;23r\x1b[23;1H");
        let latest = emu.build_snapshot().reflow_latest;
        emu.internal.handler.acknowledge_reflow(latest);
        emu
    }

    #[test]
    fn alternating_scrolls_and_unscrolls_add_stages_that_do_not_merge() {
        let mut emu = hostile_emulator();
        emu.handle_incoming_data("\n\x1b[+T".repeat(20).as_bytes());
        let stages = entry_stages(handler_log(&emu));
        assert_eq!(stages.len(), 1);
        assert!(
            stages[0] >= 20,
            "each scroll/unscroll pair leaves stages: {}",
            stages[0]
        );
    }

    #[test]
    fn a_hostile_stream_without_acknowledgement_keeps_the_log_within_its_bound() {
        let mut emu = hostile_emulator();
        let before = emu.build_snapshot().reflow_latest;
        let bound = MAX_REFLOW_ENTRY_STAGES * MAX_REFLOW_LOG_ENTRIES;
        let mut worst_entry = 0;
        let mut worst_total = 0;

        // Sixty pairs per batch is about a hundred stages: under the entry
        // cap alone, over it once two batches fold. Every batch is published
        // and nothing is acknowledged.
        for _ in 0..300 {
            emu.handle_incoming_data("\n\x1b[+T".repeat(60).as_bytes());
            let _ = emu.build_snapshot();
            let log = handler_log(&emu);
            assert!(log.entries().len() <= MAX_REFLOW_LOG_ENTRIES);
            worst_entry = worst_entry.max(entry_stages(log).into_iter().max().unwrap_or(0));
            worst_total = worst_total.max(total_stages(log));
        }

        assert!(worst_entry <= MAX_REFLOW_ENTRY_STAGES, "{worst_entry}");
        assert!(worst_total <= bound, "{worst_total} > {bound}");
        assert!(
            matches!(emu.build_snapshot().reflow_since(before), ReflowSince::Gap),
            "a consumer that never read is told to drop its anchors"
        );
    }

    #[test]
    fn one_batch_with_more_stages_than_an_entry_may_hold_invalidates_the_log() {
        let mut emu = hostile_emulator();
        let before = emu.build_snapshot().reflow_latest;
        emu.handle_incoming_data("\n\x1b[+T".repeat(MAX_REFLOW_ENTRY_STAGES * 2).as_bytes());

        let snapshot = emu.build_snapshot();
        assert!(snapshot.reflow_log.is_none(), "nothing is stored");
        assert!(snapshot.reflow_latest > before);
        assert!(matches!(snapshot.reflow_since(before), ReflowSince::Gap));
    }

    /// A log of `count` published single-splice entries, with a corpus cut
    /// after entry `mark`.
    fn log_marked_after(mark: usize, count: usize) -> ReflowLog {
        let mut log = ReflowLog::default();
        for n in 0..count {
            if n == mark {
                log.mark_corpus();
            }
            log.push(splice_stages(1));
        }
        log
    }

    /// Whether a consumer at `generation` can still be carried forward.
    fn is_boundary(log: &ReflowLog, generation: ReflowGeneration) -> bool {
        matches!(log.since(generation), ReflowSince::Stages(_))
    }

    #[test]
    fn folding_keeps_the_marked_generation_wherever_it_sits() {
        // Without a mark, each of these is folded away by this many entries.
        let count = 2 * MAX_REFLOW_LOG_ENTRIES;
        for mark in 1..MAX_REFLOW_LOG_ENTRIES {
            let generation = gen_of(u64::value_from(mark).unwrap_or(0));
            assert!(
                !is_boundary(&log_marked_after(count, count), generation),
                "fixture: {mark} is folded when unmarked"
            );
            let log = log_marked_after(mark, count);
            assert!(is_boundary(&log, generation), "mark at {mark}");
            assert_eq!(log.entries().len(), MAX_REFLOW_LOG_ENTRIES);
        }
    }

    #[test]
    fn only_the_newest_mark_is_kept() {
        let mut log = log_marked_after(1, 2);
        log.mark_corpus();
        for _ in 0..2 * MAX_REFLOW_LOG_ENTRIES {
            log.push(splice_stages(1));
        }
        assert!(is_boundary(&log, gen_of(2)), "the newer mark");
        assert!(!is_boundary(&log, gen_of(1)), "the replaced one");
    }

    #[test]
    fn a_marked_log_keeps_both_bounds() {
        // Entries too large to fold with each other, so that shedding has to
        // drop the oldest.
        let mut log = ReflowLog::default();
        for _ in 0..3 * MAX_REFLOW_LOG_ENTRIES {
            log.mark_corpus();
            log.push(splice_stages(MAX_REFLOW_ENTRY_STAGES));
            assert!(log.entries().len() <= MAX_REFLOW_LOG_ENTRIES);
            assert!(
                log.entries()
                    .all(|entry| entry.remap().stage_count() <= MAX_REFLOW_ENTRY_STAGES)
            );
        }
    }

    #[test]
    fn the_oldest_entry_is_dropped_when_only_the_marked_pair_could_fold() {
        let mut log = ReflowLog::default();
        // A pair that folds, behind entries that fold with nothing.
        log.push(splice_stages(1));
        log.mark_corpus();
        log.push(splice_stages(1));
        for _ in 0..MAX_REFLOW_LOG_ENTRIES - 1 {
            log.push(splice_stages(MAX_REFLOW_ENTRY_STAGES));
        }
        assert_eq!(log.entries().len(), MAX_REFLOW_LOG_ENTRIES);
        assert!(!is_boundary(&log, ReflowGeneration::ZERO), "dropped");
        assert!(
            is_boundary(&log, gen_of(1)),
            "the marked generation remains"
        );
    }

    #[test]
    fn pruning_drops_acknowledged_entries_whether_or_not_they_are_marked() {
        let log = log_marked_after(2, 4);
        for through in 1..=4 {
            let mut log = log.clone();
            log.prune_through(gen_of(through));
            assert!(
                log.entries()
                    .all(|entry| entry.generation() > gen_of(through)),
                "through {through}"
            );
            assert_eq!(
                log.entries().len(),
                4 - usize::value_from(through).unwrap_or(0)
            );
        }
    }
}
