// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What can be picked from the screen: the links, and the addresses, hashes and
//! numbers detected in the text, of one [`TerminalSnapshot`].
//!
//! [`find_hints`] reads the window once. The rows of a soft-wrapped line are
//! searched as one text, so that a target may run from one row into the next.
//! Targets are held by [`RowNumber`], so [`presences`] can ask a later
//! snapshot whether they are still where they were.
//!
//! The text is chosen by whatever writes to the terminal. The work is linear in
//! the cells of the window, and the bytes searched, the number of targets and
//! the bytes of link addresses compared all have limits. What a limit leaves
//! out is reported as [`HintSearch::Incomplete`].

use std::ops::Range;
use std::sync::Arc;

use freminal_buffer::hint_detect::{HintKind, find_hints_bytes};
use freminal_buffer::row::RowJoin;
use freminal_buffer::url_detect::{MAX_ROW_SCAN_BYTES, MAX_WRAPPED_LINE_SCAN_BYTES};
use freminal_common::buffer_states::{
    format_tag::FormatTag, row_number::RowNumber, tchar::TChar, url::Url,
};

use crate::snapshot::TerminalSnapshot;

#[cfg(test)]
mod tests;

/// The most text of one window that is searched, links included, in bytes.
///
/// A window of 400 by 100 ASCII cells is 40,000 bytes. One cell can hold a text
/// sizing block with 4,096 bytes of text, so without a limit the text of the
/// links of a window could reach 160 MB.
pub const MAX_HINT_SCAN_BYTES: usize = 262_144;

/// The most targets of one window, links included.
///
/// A limit on bytes does not limit the number of short targets. This one is far
/// above the number that can be labelled, because some targets are not labelled
/// after all, and it lets a screen packed with numbers still be counted exactly.
pub const MAX_HINT_TARGETS: usize = 4_096;

/// The most that one call may read of addresses that are equal but held as
/// separate copies, in bytes of address and id.
///
/// Two cells of one link usually share one copy, and telling that costs
/// nothing. The last pair of copies found equal is remembered, so comparing the
/// same two again straight after reads nothing either. That is how a plain URL,
/// which is a new copy each time its line is searched again, costs its length
/// once for all the cells of a target, and how two copies that take turns cost
/// it once. A program can send the address again for every cell, and then each
/// comparison reads all of it. The sender chooses both the length of the address
/// and how often it is sent, so without a limit the reads of one window could
/// reach hundreds of megabytes. The comparison that passes the limit is the last
/// one that reads anything.
pub const MAX_HINT_ADDRESS_BYTES: usize = 8 * 1024 * 1024;

/// Whether the text of a link's cells is its address.
///
/// It tells a URL that was cut off by the edge of the window from a link whose
/// address is whole, and nothing else: see [`HintTargetKind::Link`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkText {
    /// The text is the address, byte for byte.
    SameAsAddress,
    /// The text says something else, so it does not show where the link goes.
    DiffersFromAddress,
}

/// What a [`HintTarget`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintTargetKind {
    /// A link, declared by the program or detected as a URL.
    ///
    /// Nothing here says whether its text is its address, so that nobody can
    /// open it on the strength of that. The program chooses the text of the
    /// cells, and what the user sees can differ from it: concealed text, a
    /// colour equal to its background, a letter that only looks like another,
    /// a row that is folded away or covered, an image over it. The address has
    /// to be shown to the user before it is opened.
    Link,
    /// Something detected in the text.
    Detected(HintKind),
}

/// What picking a target gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HintContent {
    /// The address of a link, shared with the snapshot. A copy per target would
    /// cost 160 MB for 20,000 cells of one long link.
    Address(Arc<Url>),
    /// The text of a detected target.
    Text(String),
}

/// The cells of one row that a target is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintCells {
    /// The row.
    pub row: RowNumber,
    /// The columns, half open.
    pub columns: Range<usize>,
}

/// Whether a target is still where it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintPresence {
    /// Every cell of it is in the window with the same text and the same link.
    Shown,
    /// It is not.
    Gone,
}

/// One thing on screen that can be picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintTarget {
    /// What it is.
    pub kind: HintTargetKind,
    /// What picking it gives.
    pub content: HintContent,
    /// Its text on screen.
    pub shown: String,
    /// Where it is: one entry for each row, from the top.
    pub cells: Vec<HintCells>,
    /// Where `shown` starts in the text of `cells`, in bytes. A text sizing
    /// block is one cell that can hold a target and other text.
    offset: usize,
    /// The length of the text of `cells`, in bytes. Without it, text added
    /// after `shown` in its last cell, such as a combining mark, would go
    /// unnoticed.
    cell_bytes: usize,
}

/// Whether everything in the window was searched and reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintSearch {
    /// Nothing was left out.
    Complete,
    /// A limit, or the rule of one target for each cell, left something out.
    Incomplete,
}

/// The targets of one window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintTargets {
    /// The targets, from the top of the window down.
    pub targets: Vec<HintTarget>,
    /// Whether anything was left out.
    pub search: HintSearch,
}

/// The targets on the screen that `snapshot` shows, extra fold rows included.
///
/// A cell belongs to one target. A detected match that shares a cell with a
/// link is part of the link, and one that shares a cell with an earlier match
/// is left out. A target that may continue past the top or the bottom of the
/// window, or beyond what is shown of a row of another width than the screen,
/// is left out, so that part of something is never picked; a link whose
/// text is not its address is kept, because its address is whole. The target
/// of a link begins and ends with text: the blank cells at either end of a
/// link are no part of it.
#[must_use]
pub fn find_hints(snapshot: &TerminalSnapshot) -> HintTargets {
    let window = Window::of(snapshot);
    // Filled from the bottom up, so that a limit keeps what is nearest the
    // bottom, and reversed at the end.
    let mut targets = Vec::new();
    let mut search = HintSearch::Complete;
    let mut budget = MAX_HINT_SCAN_BYTES;
    let mut addresses = AddressBudget::new();
    let mut line = Line::default();
    let mut candidates = Vec::new();

    let mut end = window.rows();
    while end > 0 {
        let rows = window.line_start(end - 1)..end;
        end = rows.start;

        let Some(size) = window.line_bytes(rows.clone()) else {
            search = HintSearch::Incomplete;
            continue;
        };
        let Some(rest) = budget.checked_sub(size) else {
            search = HintSearch::Incomplete;
            break;
        };
        budget = rest;

        line.read(&window, rows.clone());
        candidates.clear();
        line.find(
            window.ends(&rows),
            &mut addresses,
            &mut candidates,
            &mut search,
        );
        // The links of this line were not all told apart, so none of its
        // targets can be trusted.
        if addresses.is_spent() {
            search = HintSearch::Incomplete;
            break;
        }
        // Only what can be kept is built, and one more to show that the limit
        // was passed.
        let room = (MAX_HINT_TARGETS + 1).saturating_sub(targets.len());
        targets.extend(
            candidates
                .iter()
                .rev()
                .take(room)
                .filter_map(|candidate| line.target(&window, candidate)),
        );

        if targets.len() > MAX_HINT_TARGETS {
            targets.truncate(MAX_HINT_TARGETS);
            search = HintSearch::Incomplete;
            break;
        }
    }

    targets.reverse();
    HintTargets { targets, search }
}

/// Whether each of `targets` is still in the window of `snapshot`, unchanged:
/// one answer for each, in their order.
///
/// Reads no row but those the targets are on. The targets share one
/// [`MAX_HINT_ADDRESS_BYTES`], and one that needs more than is left of it is
/// [`HintPresence::Gone`].
#[must_use]
pub fn presences<'t>(
    targets: impl IntoIterator<Item = &'t HintTarget>,
    snapshot: &TerminalSnapshot,
) -> Vec<HintPresence> {
    let window = Window::of(snapshot);
    let mut addresses = AddressBudget::new();
    targets
        .into_iter()
        .map(|target| {
            if target.is_in(&window, &mut addresses) {
                HintPresence::Shown
            } else {
                HintPresence::Gone
            }
        })
        .collect()
}

impl HintTarget {
    fn is_in(&self, window: &Window<'_>, addresses: &mut AddressBudget) -> bool {
        let address = match &self.content {
            HintContent::Address(url) => Some(url),
            HintContent::Text(_) => None,
        };
        let mut text = Vec::with_capacity(self.cell_bytes);
        for cells in &self.cells {
            let Some(row) = window.row_of(cells.row) else {
                return false;
            };
            // The column up to which the target's cells have been matched. A
            // cell that now straddles either end of them breaks the chain.
            let mut matched = cells.columns.start;
            for cell in window.cells(row) {
                if cell.column >= cells.columns.end {
                    break;
                }
                if cell.column < cells.columns.start {
                    continue;
                }
                let same_link = match (address, cell.link) {
                    (Some(held), Some(link)) => addresses.same_link(held, link),
                    (None, None) => true,
                    _ => false,
                };
                if cell.column != matched || !same_link {
                    return false;
                }
                // A program can put a block of thousands of bytes in every
                // cell the target was on, and this is asked for every new
                // snapshot. So nothing is read past the length it had.
                let bytes = window.bytes(cell.text);
                if bytes.len() > self.cell_bytes.saturating_sub(text.len()) {
                    return false;
                }
                #[cfg(test)]
                record_work(|work| work.cell_bytes_read += bytes.len());
                text.extend_from_slice(bytes);
                matched += cell.width;
            }
            if matched != cells.columns.end {
                return false;
            }
        }
        text.len() == self.cell_bytes
            && text
                .get(self.offset..)
                .is_some_and(|rest| rest.starts_with(self.shown.as_bytes()))
    }
}

/// The addresses compared in one call.
struct AddressBudget {
    /// What is left of [`MAX_HINT_ADDRESS_BYTES`], or `None` once it has been
    /// passed.
    left: Option<usize>,
    /// The pair of copies found equal last, by where its two copies are, the
    /// lower first. Every copy outlives the call, so no other can take its
    /// place.
    last_equal: Option<(usize, usize)>,
}

impl AddressBudget {
    const fn new() -> Self {
        Self {
            left: Some(MAX_HINT_ADDRESS_BYTES),
            last_equal: None,
        }
    }

    const fn is_spent(&self) -> bool {
        self.left.is_none()
    }

    /// Whether two cells have the same link. Once the budget is spent no more
    /// text is read: only cells that share a copy do, or whose two copies are
    /// the pair found equal last before it was spent.
    ///
    /// The pointers are compared first, and then with the pair found equal last.
    /// Comparing two copies that differ reads no text, as their digests tell
    /// them apart; comparing two that are equal reads the whole of one, and that
    /// is what is charged.
    fn same_link(&mut self, a: &Arc<Url>, b: &Arc<Url>) -> bool {
        if Arc::ptr_eq(a, b) {
            return true;
        }
        let (a_at, b_at) = (Arc::as_ptr(a).addr(), Arc::as_ptr(b).addr());
        let pair = (a_at.min(b_at), a_at.max(b_at));
        if self.last_equal == Some(pair) {
            return true;
        }
        let Some(left) = self.left else {
            return false;
        };
        if a != b {
            return false;
        }
        let read = a.url.len() + a.id.as_ref().map_or(0, String::len);
        #[cfg(test)]
        record_work(|work| work.address_bytes_read += read);
        self.left = left.checked_sub(read);
        if !self.is_spent() {
            self.last_equal = Some(pair);
        }
        !self.is_spent()
    }
}

/// How much work was done, for tests that bound it.
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default)]
struct HintWork {
    /// Bytes of addresses read to find two copies equal.
    address_bytes_read: usize,
    /// Bytes of cell text read by [`presences`].
    cell_bytes_read: usize,
    /// Targets built by [`find_hints`].
    targets_built: usize,
}

#[cfg(test)]
thread_local! {
    static HINT_WORK: std::cell::Cell<HintWork> = const {
        std::cell::Cell::new(HintWork {
            address_bytes_read: 0,
            cell_bytes_read: 0,
            targets_built: 0,
        })
    };
}

#[cfg(test)]
fn record_work(record: impl FnOnce(&mut HintWork)) {
    let mut work = HINT_WORK.get();
    record(&mut work);
    HINT_WORK.set(work);
}

/// Whether a line goes on past one side of the window.
#[derive(Debug, Clone, Copy)]
enum LineEnd {
    Whole,
    CutOff,
}

/// The two sides of a line.
#[derive(Debug, Clone, Copy)]
struct LineEnds {
    above: LineEnd,
    below: LineEnd,
}

/// One cell of a window row.
struct WindowCell<'a> {
    /// Its first column.
    column: usize,
    /// The columns it covers.
    width: usize,
    /// Its text. On the top row of a text sizing block this is the block's
    /// text, and on its other rows a blank.
    text: &'a TChar,
    link: Option<&'a Arc<Url>>,
}

/// The rows of a snapshot.
struct Window<'a> {
    snapshot: &'a TerminalSnapshot,
    /// The retained index of the window's first row. The window ends
    /// `scroll_offset` rows above the newest row, however many rows it holds.
    first: usize,
}

impl<'a> Window<'a> {
    fn of(snapshot: &'a TerminalSnapshot) -> Self {
        let first = snapshot
            .total_rows
            .saturating_sub(snapshot.scroll_offset)
            .saturating_sub(snapshot.row_offsets.len());
        Self { snapshot, first }
    }

    fn rows(&self) -> usize {
        self.snapshot.row_offsets.len()
    }

    fn row_number(&self, row: usize) -> RowNumber {
        self.snapshot.row_number_at(self.first.saturating_add(row))
    }

    fn row_of(&self, number: RowNumber) -> Option<usize> {
        self.snapshot
            .retained_index_of(number)?
            .checked_sub(self.first)
            .filter(|&row| row < self.rows())
    }

    fn continues_above(&self, row: usize) -> bool {
        self.snapshot.row_joins.get(row) == Some(&RowJoin::ContinueLogicalLine)
    }

    /// Whether `row` is of another width than the screen, so that the window
    /// does not show where its text goes on.
    fn is_of_another_width(&self, row: usize) -> bool {
        self.snapshot
            .rows_of_other_widths
            .binary_search(&row)
            .is_ok()
    }

    /// Whether the text of `row` follows on from the text shown above it.
    fn joins_above(&self, row: usize) -> bool {
        self.continues_above(row) && !(row > 0 && self.is_of_another_width(row - 1))
    }

    /// Whether the text of `row` fills it to the edge of the screen.
    fn reaches_the_edge(&self, row: usize) -> bool {
        let width = match self.snapshot.visible_line_widths.get(row) {
            Some(line) if line.is_double_width() => (self.snapshot.term_width / 2).max(1),
            _ => self.snapshot.term_width,
        };
        self.cells(row)
            .last()
            .is_some_and(|cell| cell.column + cell.width >= width)
    }

    /// The first row of the line that `row` is on, within the window.
    fn line_start(&self, mut row: usize) -> usize {
        while row > 0 && self.joins_above(row) {
            row -= 1;
        }
        row
    }

    fn ends(&self, line: &Range<usize>) -> LineEnds {
        // A line starts at a continuation row only at the top of the window,
        // or below a row of another width.
        let above = if self.continues_above(line.start) {
            LineEnd::CutOff
        } else {
            LineEnd::Whole
        };
        let continued = if line.end == self.rows() {
            self.snapshot.join_below_window == RowJoin::ContinueLogicalLine
        } else {
            self.continues_above(line.end)
        };
        // A row wider than the screen can go on past its edge without
        // wrapping.
        let cut = line
            .end
            .checked_sub(1)
            .is_some_and(|last| self.is_of_another_width(last) && self.reaches_the_edge(last));
        let below = if continued || cut {
            LineEnd::CutOff
        } else {
            LineEnd::Whole
        };
        LineEnds { above, below }
    }

    /// Where the entries of `row` are in the flattened characters, without the
    /// separator that follows every row but the last.
    fn span(&self, row: usize) -> Range<usize> {
        let offsets = &self.snapshot.row_offsets;
        let len = self.snapshot.visible_chars.len();
        let start = offsets.get(row).copied().unwrap_or(len);
        let end = offsets
            .get(row.saturating_add(1))
            .map_or(len, |next| next.saturating_sub(1));
        start..end.max(start)
    }

    fn chars(&self, row: usize) -> &'a [TChar] {
        self.snapshot
            .visible_chars
            .get(self.span(row))
            .unwrap_or_default()
    }

    fn bytes(&self, text: &'a TChar) -> &'a [u8] {
        text.as_bytes_with(&self.snapshot.clusters)
    }

    /// The cells of `row`, from the left.
    fn cells(&self, row: usize) -> impl Iterator<Item = WindowCell<'a>> {
        let span = self.span(row);
        let widths = self
            .snapshot
            .visible_widths
            .get(span.clone())
            .unwrap_or_default();
        let tags: &'a [FormatTag] = &self.snapshot.visible_tags;
        // The tags are sorted and do not overlap, so after finding the first
        // one the rest follow the cells.
        let mut tag = tags.partition_point(|tag| tag.end <= span.start);
        let mut column = 0;
        self.chars(row)
            .iter()
            .zip(widths)
            .zip(span)
            .map(move |((text, &width), index)| {
                while tags.get(tag).is_some_and(|tag| tag.end <= index) {
                    tag += 1;
                }
                let link = tags
                    .get(tag)
                    .filter(|tag| tag.start <= index)
                    .and_then(|tag| tag.url.as_ref());
                let cell = WindowCell {
                    column,
                    width: usize::from(width).max(1),
                    text,
                    link,
                };
                column += cell.width;
                cell
            })
    }

    /// The length of the text of the line on `rows`, or `None` when the line or
    /// one of its rows is too long to be searched.
    ///
    /// Only the lengths of the texts are looked at.
    fn line_bytes(&self, rows: Range<usize>) -> Option<usize> {
        let mut line = 0_usize;
        for row in rows {
            let bytes: usize = self.chars(row).iter().map(|c| self.bytes(c).len()).sum();
            if bytes > MAX_ROW_SCAN_BYTES {
                return None;
            }
            line = line.saturating_add(bytes);
        }
        (line <= MAX_WRAPPED_LINE_SCAN_BYTES).then_some(line)
    }
}

/// A cell of a [`Line`].
struct LineCell<'a> {
    /// Where its text is in the line's.
    bytes: Range<usize>,
    /// The window row it is on.
    row: usize,
    column: usize,
    width: usize,
    link: Option<&'a Arc<Url>>,
}

/// What a [`Candidate`] is.
enum Found<'a> {
    Link(&'a Arc<Url>, LinkText),
    Detected(HintKind),
}

/// A target of a [`Line`] that has not been built yet.
struct Candidate<'a> {
    /// The cells it is on.
    cells: Range<usize>,
    /// Its text in the line's.
    bytes: Range<usize>,
    found: Found<'a>,
}

/// One line of the window: its text and the cells it came from. Kept between
/// lines so that the buffers are allocated once.
#[derive(Default)]
struct Line<'a> {
    text: Vec<u8>,
    cells: Vec<LineCell<'a>>,
}

impl<'a> Line<'a> {
    fn read(&mut self, window: &Window<'a>, rows: Range<usize>) {
        self.text.clear();
        self.cells.clear();
        let mut used = 0;
        for row in rows.clone() {
            // The blank belongs to no cell, so it also ends a link.
            if row > rows.start {
                let head = window.cells(row).next().map(|c| (c.width, *c.text));
                if !window.snapshot.joins_over_wrap(row - 1, used, head) {
                    self.text.push(b' ');
                }
            }
            used = 0;
            for cell in window.cells(row) {
                let start = self.text.len();
                self.text.extend_from_slice(window.bytes(cell.text));
                used = cell.column + cell.width;
                self.cells.push(LineCell {
                    bytes: start..self.text.len(),
                    row,
                    column: cell.column,
                    width: cell.width,
                    link: cell.link,
                });
            }
        }
    }

    /// Each run of neighbouring cells with the same link, from the left.
    fn links(&self, addresses: &mut AddressBudget) -> Vec<Candidate<'a>> {
        let mut links = Vec::new();
        let mut at = 0;
        while let Some(first) = self.cells.get(at) {
            let start = at;
            at += 1;
            let Some(url) = first.link else {
                continue;
            };
            let mut last = first;
            while let Some(next) = self.cells.get(at)
                && next.bytes.start == last.bytes.end
                && next
                    .link
                    .zip(last.link)
                    .is_some_and(|(a, b)| addresses.same_link(a, b))
            {
                last = next;
                at += 1;
            }
            let bytes = first.bytes.start..last.bytes.end;
            let text = if self.text_of(&bytes) == url.url.as_bytes() {
                LinkText::SameAsAddress
            } else {
                LinkText::DiffersFromAddress
            };
            links.push(Candidate {
                cells: start..at,
                bytes,
                found: Found::Link(url, text),
            });
        }
        links
    }

    /// Append to `candidates` what the line holds, from the left.
    ///
    /// When `addresses` runs out here, what was appended must not be used: the
    /// links were not all told apart.
    fn find(
        &self,
        ends: LineEnds,
        addresses: &mut AddressBudget,
        candidates: &mut Vec<Candidate<'a>>,
        search: &mut HintSearch,
    ) {
        let links = self.links(addresses);
        // Trimming can leave a match short of an edge that its text runs into,
        // as in `fe80::1:` with the rest of the address on the next row. So a
        // target is whole only when a blank separates it from the edge.
        let first_blank = self.text.iter().position(|&byte| byte == b' ');
        let last_blank = self.text.iter().rposition(|&byte| byte == b' ');
        let cut_off = |bytes: &Range<usize>| {
            let above = matches!(ends.above, LineEnd::CutOff)
                && first_blank.is_none_or(|blank| blank >= bytes.start);
            let below = matches!(ends.below, LineEnd::CutOff)
                && last_blank.is_none_or(|blank| blank < bytes.end);
            above || below
        };

        let mut links = links.into_iter().peekable();
        let mut matches = find_hints_bytes(&self.text).into_iter().peekable();
        // The cells before this one belong to a detected target already.
        let mut claimed = 0;
        // The cell that holds the start of the current match. Matches ascend,
        // so it only moves forward.
        let mut head = 0;

        loop {
            let link_is_next = match (links.peek(), matches.peek()) {
                (Some(link), Some(hint)) => link.bytes.start <= hint.byte_start,
                (link, _) => link.is_some(),
            };
            if link_is_next {
                let Some(link) = links.next() else {
                    break;
                };
                // Nothing to label: the lower rows of a linked block, or a
                // link over spaces.
                let blank = self.text_of(&link.bytes).iter().all(|&byte| byte == b' ');
                let shows_address = matches!(link.found, Found::Link(_, LinkText::SameAsAddress));
                if blank || (shows_address && cut_off(&link.bytes)) {
                    continue;
                }
                candidates.push(self.without_blank_ends(link));
                continue;
            }

            let Some(hint) = matches.next() else {
                break;
            };
            while self
                .cells
                .get(head + 1)
                .is_some_and(|cell| cell.bytes.start <= hint.byte_start)
            {
                head += 1;
            }
            let mut tail = head;
            while self
                .cells
                .get(tail + 1)
                .is_some_and(|cell| cell.bytes.start < hint.byte_end)
            {
                tail += 1;
            }
            let candidate = Candidate {
                cells: head..tail + 1,
                bytes: hint.byte_start..hint.byte_end,
                found: Found::Detected(hint.kind),
            };
            let on_a_link = self
                .cells
                .get(candidate.cells.clone())
                .is_some_and(|cells| cells.iter().any(|cell| cell.link.is_some()));
            if on_a_link || cut_off(&candidate.bytes) {
                continue;
            }
            if candidate.cells.start < claimed {
                *search = HintSearch::Incomplete;
                continue;
            }
            claimed = candidate.cells.end;
            candidates.push(candidate);
        }
    }

    /// `link` without the cells of blanks at its ends, so that nothing marks a
    /// place where the link shows nothing: under a tall block of other text,
    /// say. Blanks inside it stay.
    ///
    /// Whether the text is the address, and whether it is cut off, are judged
    /// before this, on all the cells of the link.
    fn without_blank_ends(&self, link: Candidate<'a>) -> Candidate<'a> {
        let covered = self.cells.get(link.cells.clone()).unwrap_or_default();
        let has_text =
            |cell: &LineCell<'a>| self.text_of(&cell.bytes).iter().any(|&byte| byte != b' ');
        let (Some(first), Some(last)) = (
            covered.iter().position(has_text),
            covered.iter().rposition(has_text),
        ) else {
            return link;
        };
        let bytes = covered.get(first).zip(covered.get(last));
        Candidate {
            cells: link.cells.start + first..link.cells.start + last + 1,
            bytes: bytes.map_or(link.bytes, |(a, b)| a.bytes.start..b.bytes.end),
            found: link.found,
        }
    }

    fn text_of(&self, bytes: &Range<usize>) -> &[u8] {
        self.text.get(bytes.clone()).unwrap_or_default()
    }

    fn target(&self, window: &Window<'_>, candidate: &Candidate<'_>) -> Option<HintTarget> {
        let covered = self.cells.get(candidate.cells.clone())?;
        let (first, last) = (covered.first()?, covered.last()?);
        let mut cells: Vec<HintCells> = Vec::new();
        for cell in covered {
            let row = window.row_number(cell.row);
            let end = cell.column + cell.width;
            match cells.last_mut() {
                Some(held) if held.row == row => held.columns.end = end,
                _ => cells.push(HintCells {
                    row,
                    columns: cell.column..end,
                }),
            }
        }
        let shown = String::from_utf8_lossy(self.text_of(&candidate.bytes)).into_owned();
        let (kind, content) = match candidate.found {
            Found::Link(url, _) => (HintTargetKind::Link, HintContent::Address(Arc::clone(url))),
            Found::Detected(kind) => (
                HintTargetKind::Detected(kind),
                HintContent::Text(shown.clone()),
            ),
        };
        #[cfg(test)]
        record_work(|work| work.targets_built += 1);
        Some(HintTarget {
            kind,
            content,
            shown,
            cells,
            offset: candidate.bytes.start.saturating_sub(first.bytes.start),
            cell_bytes: last.bytes.end.saturating_sub(first.bytes.start),
        })
    }
}
