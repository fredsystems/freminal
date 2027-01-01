//! What `find_hints` and `presences` must answer, judged on the second reading
//! of the snapshot ([`Screen`]).
//!
//! No violation says what a cell or an address holds: that is the program's
//! output.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ops::Range;
use std::sync::Arc;

use freminal_buffer::hint_detect::HintKind;
use freminal_buffer::row::RowJoin;
use freminal_buffer::url_detect::{MAX_ROW_SCAN_BYTES, MAX_WRAPPED_LINE_SCAN_BYTES};
use freminal_common::buffer_states::url::Url;
use freminal_terminal_emulator::hints::{
    HintCells, HintContent, HintPresence, HintSearch, HintTarget, HintTargetKind, HintTargets,
    MAX_HINT_ADDRESS_BYTES, MAX_HINT_SCAN_BYTES, MAX_HINT_TARGETS,
};

use crate::hint_targets::screen::{Cell, Row, Screen};

/// What is wrong with an answer. `target` is its index among those checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Violation {
    /// More targets than the limit.
    TooMany { found: usize },
    /// A target with no cells or no text.
    Empty { target: usize },
    /// A row of a target that is not in the window.
    OutsideWindow { target: usize },
    /// Columns that do not begin and end with cells of their row.
    NotCells { target: usize },
    /// Rows that are not one line: not neighbours, not soft-wrapped, or with
    /// columns left out at the wrap.
    BrokenLine { target: usize },
    /// A target that begins before the one before it ends: out of order, or
    /// sharing a cell with it.
    Order { target: usize },
    /// A text that is not that of the cells.
    Text { target: usize },
    /// A detected target that is not what its kind says.
    Kind { target: usize },
    /// A detected target on a link, or a link target with a cell that does not
    /// have the link it gives.
    Link { target: usize },
    /// A link target that begins or ends with a blank cell.
    BlankEdge { target: usize },
    /// A target that may go on past the top or the bottom of the window.
    CutOff { target: usize },
    /// Not one answer for each target.
    Answers { asked: usize, answered: usize },
    /// `Shown` of a target whose text or link is not there.
    ShownButNot { target: usize },
    /// `Gone` of a target that is there unchanged.
    GoneButThere { target: usize },
    /// A run of linked text that no target covers, from its first cell of text
    /// to its last. `row` is a window row.
    LinkMissed { row: usize, column: usize },
    /// A number or a dotted quad between blanks that no target is on.
    WordMissed { row: usize, column: usize },
    /// `Complete` although something was left out.
    SaidComplete,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

/// What a target was on when it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    /// The text of its cells.
    pub text: Vec<u8>,
    /// Where in that text its own can start: the places that begin in the first
    /// cell and end in the last one.
    pub offsets: Vec<usize>,
}

/// The cells a target's columns are now, row by row, or why there are none.
fn cells_of<'a>(
    screen: &Screen<'a>,
    target: &HintTarget,
    index: usize,
) -> Result<Vec<(usize, Vec<Cell<'a>>)>, Violation> {
    target
        .cells
        .iter()
        .map(|held| {
            let at = screen
                .row_of(held.row)
                .ok_or(Violation::OutsideWindow { target: index })?;
            let cells: &[Cell<'a>] = screen.rows.get(at).map_or(&[], |row| row.cells.as_slice());
            let from = cells.partition_point(|cell| cell.column < held.columns.start);
            let to = cells.partition_point(|cell| cell.column < held.columns.end);
            let covered = cells.get(from..to).unwrap_or_default();
            let fits = covered
                .first()
                .is_some_and(|cell| cell.column == held.columns.start)
                && covered.last().is_some_and(|c| c.end() == held.columns.end);
            if fits {
                Ok((at, covered.to_vec()))
            } else {
                Err(Violation::NotCells { target: index })
            }
        })
        .collect()
}

/// Whether the text of `upper` runs straight on into that of the soft-wrapped
/// row `lower`, with no blank between them.
///
/// Columns left at the end of `upper` part the two, unless they are too few for
/// the cell that wrapped: a wide glyph or a block moves whole when it does not
/// fit. A blank moves nothing.
fn joins(upper: &Row<'_>, lower: &Row<'_>) -> bool {
    let gap = upper.wrap_column.saturating_sub(upper.used());
    gap == 0
        || lower
            .cells
            .first()
            .is_some_and(|cell| gap < cell.width && *cell.text != *b" ")
}

/// Whether the text of the cells on several rows is one stretch of one line.
fn is_one_line(screen: &Screen<'_>, rows: &[(usize, Vec<Cell<'_>>)]) -> bool {
    rows.windows(2).all(|pair| {
        let [(upper, above), (lower, below)] = pair else {
            return true;
        };
        let (Some(first), Some(second)) = (screen.rows.get(*upper), screen.rows.get(*lower)) else {
            return false;
        };
        *lower == upper + 1
            && second.join == RowJoin::ContinueLogicalLine
            && above.last().is_some_and(|cell| cell.end() == first.used())
            && below.first().is_some_and(|cell| cell.column == 0)
            && joins(first, second)
    })
}

/// The text of the whole logical line that a target is on, as far as the window
/// has it, with a blank wherever two rows do not join.
struct LogicalLine<'a> {
    text: Vec<u8>,
    /// Each cell of it: where its text is, its window row, and itself.
    cells: Vec<(Range<usize>, usize, Cell<'a>)>,
    /// The window rows it is on.
    rows: Range<usize>,
    /// Whether it goes on above the window, and below it.
    cut_above: bool,
    cut_below: bool,
    /// Where its first and its last blank are.
    first_blank: Option<usize>,
    last_blank: Option<usize>,
}

impl<'a> LogicalLine<'a> {
    /// The line that the window row `at` is on.
    fn of(screen: &Screen<'a>, at: usize) -> Self {
        let continues = |row: usize| {
            screen
                .rows
                .get(row)
                .is_some_and(|row| row.join == RowJoin::ContinueLogicalLine)
        };
        let mut first = at;
        while first > 0 && continues(first) {
            first -= 1;
        }
        let mut end = at + 1;
        while continues(end) {
            end += 1;
        }
        let mut text = Vec::new();
        let mut cells = Vec::new();
        let mut upper: Option<&Row<'a>> = None;
        for (row_at, row) in screen.rows.iter().enumerate().take(end).skip(first) {
            if upper.is_some_and(|upper| !joins(upper, row)) {
                text.push(b' ');
            }
            upper = Some(row);
            for cell in &row.cells {
                let start = text.len();
                text.extend_from_slice(cell.text);
                cells.push((start..text.len(), row_at, *cell));
            }
        }
        let first_blank = text.iter().position(|&byte| byte == b' ');
        let last_blank = text.iter().rposition(|&byte| byte == b' ');
        Self {
            text,
            cells,
            rows: first..end,
            first_blank,
            last_blank,
            cut_above: first == 0 && continues(0),
            cut_below: end == screen.rows.len() && screen.below == RowJoin::ContinueLogicalLine,
        }
    }

    /// Which of its cells is at `column` of the window row `row`.
    fn index_of(&self, row: usize, column: usize) -> Option<usize> {
        self.cells
            .binary_search_by_key(&(row, column), |(_, at, cell)| (*at, cell.column))
            .ok()
    }

    /// Whether nothing of the text at `bytes` can lie outside the window: on
    /// each side that the line goes on past, a blank separates it from the
    /// edge.
    fn is_whole(&self, bytes: &Range<usize>) -> bool {
        (!self.cut_above || self.first_blank.is_some_and(|at| at < bytes.start))
            && (!self.cut_below || self.last_blank.is_some_and(|at| at >= bytes.end))
    }

    /// The text of the link `url` around the cell `at`: that of the
    /// neighbouring cells that have it, with no blank between rows.
    fn link_around(&self, at: usize, url: &Arc<Url>) -> Range<usize> {
        let has = |index: usize| {
            self.cells
                .get(index)
                .filter(|(_, _, cell)| cell.link.is_some_and(|link| link == url))
                .map(|(bytes, _, _)| bytes.clone())
        };
        let Some(mut run) = has(at) else {
            return 0..0;
        };
        for index in (0..at).rev() {
            match has(index) {
                Some(bytes) if bytes.end == run.start => run.start = bytes.start,
                _ => break,
            }
        }
        for index in at + 1.. {
            match has(index) {
                Some(bytes) if bytes.start == run.end => run.end = bytes.end,
                _ => break,
            }
        }
        run
    }
}

/// Whether a target that was found may go on past the window, which no target
/// may but one kind of link.
///
/// A detected target has to be whole. So has a link whose text is its address,
/// judged on all the neighbouring cells that have the link, blank ones too:
/// what is left of a cut off address looks like an address. A link whose text
/// is something else is kept although it is cut off, since its address is
/// whole, so nothing is asked of it. Only what was found is judged here: not
/// that everything whole is found.
fn may_be_cut_off(
    line: &LogicalLine<'_>,
    target: &HintTarget,
    offsets: &[usize],
    row: usize,
) -> bool {
    let column = target.cells.first().map_or(0, |held| held.columns.start);
    let Some(at) = line.index_of(row, column) else {
        return false;
    };
    match &target.content {
        HintContent::Address(url) => {
            let run = line.link_around(at, url);
            line.text.get(run.clone()) == Some(url.url.as_bytes()) && !line.is_whole(&run)
        }
        HintContent::Text(_) => {
            let base = line.cells.get(at).map_or(0, |(bytes, _, _)| bytes.start);
            !offsets.iter().any(|&offset| {
                let start = base + offset;
                line.is_whole(&(start..start + target.shown.len()))
            })
        }
    }
}

fn is_blank(cell: Option<&Cell<'_>>) -> bool {
    cell.is_some_and(|cell| cell.text.iter().all(|&byte| byte == b' '))
}

fn text_of(rows: &[(usize, Vec<Cell<'_>>)]) -> Vec<u8> {
    rows.iter()
        .flat_map(|(_, cells)| cells)
        .flat_map(|cell| cell.text.iter().copied())
        .collect()
}

/// Where `shown` is in `text` so that it begins in the first cell, of `first`
/// bytes, and ends in the last, of `last` bytes.
///
/// A target need not be all of its cells' text: a text sizing block is one cell
/// that can hold a target and other text, and a cell can hold combining marks
/// after the last character of one.
fn offsets_of(text: &[u8], shown: &[u8], first: usize, last: usize) -> Vec<usize> {
    let lowest_end = text.len().saturating_sub(last) + 1;
    (lowest_end.saturating_sub(shown.len())..first)
        .filter(|&at| text.get(at..).is_some_and(|rest| rest.starts_with(shown)))
        .collect()
}

/// Whether `shown` is what a target of `kind` can be.
fn is_of_kind(kind: HintKind, shown: &str) -> bool {
    match kind {
        HintKind::Ipv4 => shown.parse::<Ipv4Addr>().is_ok(),
        HintKind::Ipv6 => {
            let (address, zone) = shown
                .split_once('%')
                .map_or((shown, None), |(address, zone)| (address, Some(zone)));
            address.parse::<Ipv6Addr>().is_ok() && zone.is_none_or(|zone| !zone.is_empty())
        }
        HintKind::Hash => {
            (7..=64).contains(&shown.len())
                && shown.bytes().all(|byte| byte.is_ascii_hexdigit())
                && shown.bytes().any(|byte| byte.is_ascii_digit())
                && shown.bytes().any(|byte| byte.is_ascii_alphabetic())
                && !(shown.bytes().any(|byte| byte.is_ascii_lowercase())
                    && shown.bytes().any(|byte| byte.is_ascii_uppercase()))
        }
        HintKind::Number => {
            (4..=64).contains(&shown.len()) && shown.bytes().all(|byte| byte.is_ascii_digit())
        }
    }
}

/// A target that passed on its own: what it was on, and where it starts and
/// ends, each as a window row and a column.
struct Checked {
    origin: Origin,
    start: (usize, usize),
    end: (usize, usize),
}

/// Check one target against the screen it was found on. `line` is the last
/// logical line read, kept because many targets are on one line.
fn check_target<'a>(
    screen: &Screen<'a>,
    line: &mut Option<LogicalLine<'a>>,
    target: &HintTarget,
    index: usize,
) -> Result<Checked, Violation> {
    let shown = target.shown.as_bytes();
    if target.cells.is_empty() || shown.is_empty() {
        return Err(Violation::Empty { target: index });
    }
    let rows = cells_of(screen, target, index)?;
    if !is_one_line(screen, &rows) {
        return Err(Violation::BrokenLine { target: index });
    }
    let cells = || rows.iter().flat_map(|(_, cells)| cells);
    let text = text_of(&rows);
    let first = cells().next().map_or(0, |cell| cell.text.len());
    let last = cells().last().map_or(0, |cell| cell.text.len());
    let offsets = offsets_of(&text, shown, first, last);
    match (target.kind, &target.content) {
        (HintTargetKind::Link, HintContent::Address(address)) => {
            if text != shown {
                return Err(Violation::Text { target: index });
            }
            if !cells().all(|cell| cell.link.is_some_and(|link| link == address)) {
                return Err(Violation::Link { target: index });
            }
            if is_blank(cells().next()) || is_blank(cells().last()) {
                return Err(Violation::BlankEdge { target: index });
            }
        }
        (HintTargetKind::Detected(kind), HintContent::Text(picked)) => {
            if offsets.is_empty() || *picked != target.shown {
                return Err(Violation::Text { target: index });
            }
            if !is_of_kind(kind, &target.shown) {
                return Err(Violation::Kind { target: index });
            }
            if cells().any(|cell| cell.link.is_some()) {
                return Err(Violation::Link { target: index });
            }
        }
        _ => return Err(Violation::Kind { target: index }),
    }
    let top = rows.first().map_or(0, |(row, _)| *row);
    if line.as_ref().is_none_or(|line| !line.rows.contains(&top)) {
        *line = Some(LogicalLine::of(screen, top));
    }
    if line
        .as_ref()
        .is_some_and(|line| may_be_cut_off(line, target, &offsets, top))
    {
        return Err(Violation::CutOff { target: index });
    }
    let start = rows.first().map_or((0, 0), |(row, _)| {
        (*row, target.cells.first().map_or(0, |c| c.columns.start))
    });
    let end = rows.last().map_or((0, 0), |(row, _)| {
        (*row, target.cells.last().map_or(0, |c| c.columns.end))
    });
    Ok(Checked {
        origin: Origin { text, offsets },
        start,
        end,
    })
}

/// Check what was found on `screen`.
///
/// There are at most [`MAX_HINT_TARGETS`] targets, from the top down, in the
/// window, sharing no cell, each with the text of its cells, what its kind says
/// and the link it gives. No link begins or ends with a blank, and nothing
/// found may go on past the window.
///
/// # Errors
///
/// The first [`Violation`].
pub fn check_found(screen: &Screen<'_>, targets: &[HintTarget]) -> Result<Vec<Origin>, Violation> {
    if targets.len() > MAX_HINT_TARGETS {
        return Err(Violation::TooMany {
            found: targets.len(),
        });
    }
    let mut origins = Vec::with_capacity(targets.len());
    let mut ended = (0, 0);
    let mut line = None;
    for (index, target) in targets.iter().enumerate() {
        let Checked { origin, start, end } = check_target(screen, &mut line, target, index)?;
        if start < ended {
            return Err(Violation::Order { target: index });
        }
        ended = end;
        origins.push(origin);
    }
    Ok(origins)
}

/// What one call can be charged for comparing copies of equal addresses, as it
/// remembers only the pair it found equal last.
///
/// Fed every comparison the call can make, in the order it makes them, this is
/// never under what the call reads: leaving comparisons out can only bring two
/// of the same pair together, never part them.
#[derive(Default)]
struct Copies {
    last: Option<(usize, usize)>,
    read: usize,
}

impl Copies {
    /// Count the comparing of `a` with `b`, if they are copies of one address.
    fn compare(&mut self, a: &Arc<Url>, b: &Arc<Url>) {
        if Arc::ptr_eq(a, b) || a != b {
            return;
        }
        let (a_at, b_at) = (Arc::as_ptr(a).addr(), Arc::as_ptr(b).addr());
        let pair = (a_at.min(b_at), a_at.max(b_at));
        if self.last != Some(pair) {
            self.last = Some(pair);
            let bytes = a.url.len() + a.id.as_ref().map_or(0, String::len);
            self.read = self.read.saturating_add(bytes);
        }
    }

    const fn can_pass_the_limit(&self) -> bool {
        self.read > MAX_HINT_ADDRESS_BYTES
    }
}

/// Whether one call for `targets` on `screen` could have read more of equal
/// addresses than the limit.
///
/// The copy each target holds is compared with the one of every cell in the
/// columns it was on, whether or not those are still its cells: the call reads
/// the addresses of cells before it finds that they no longer fit.
fn address_limit_reachable(screen: &Screen<'_>, targets: &[HintTarget]) -> bool {
    let mut copies = Copies::default();
    for target in targets {
        let HintContent::Address(url) = &target.content else {
            continue;
        };
        for held in &target.cells {
            let Some(row) = screen.row_of(held.row).and_then(|at| screen.rows.get(at)) else {
                continue;
            };
            for cell in &row.cells {
                if held.columns.contains(&cell.column)
                    && let Some(link) = cell.link
                {
                    copies.compare(url, link);
                }
            }
        }
    }
    copies.can_pass_the_limit()
}

/// Check the answers of `presences` for `targets` on `screen`.
///
/// `Shown` needs the same cells with the same link, as much text in them as
/// before and the target's own where it was. `Gone` is wrong when the cells,
/// their link and all of their text are as they were, unless the limit on
/// address bytes can have been met. Between the two, where only text of those
/// cells outside the target changed, either answer is right.
///
/// # Errors
///
/// The first [`Violation`].
pub fn check_presences(
    screen: &Screen<'_>,
    targets: &[HintTarget],
    origins: &[Origin],
    answers: &[HintPresence],
) -> Result<(), Violation> {
    if answers.len() != targets.len() || origins.len() != targets.len() {
        return Err(Violation::Answers {
            asked: targets.len(),
            answered: answers.len(),
        });
    }
    let limited = address_limit_reachable(screen, targets);
    for (index, ((target, origin), &answer)) in targets.iter().zip(origins).zip(answers).enumerate()
    {
        let now = cells_of(screen, target, index).ok().filter(|rows| {
            rows.iter()
                .flat_map(|(_, cells)| cells)
                .all(|cell| match &target.content {
                    HintContent::Address(url) => cell.link.is_some_and(|link| link == url),
                    HintContent::Text(_) => cell.link.is_none(),
                })
        });
        let text = now.as_deref().map(text_of);
        let same_target = text.as_ref().is_some_and(|text| {
            text.len() == origin.text.len()
                && origin.offsets.iter().any(|&at| {
                    text.get(at..)
                        .is_some_and(|rest| rest.starts_with(target.shown.as_bytes()))
                })
        });
        let unchanged = text.as_ref() == Some(&origin.text);
        match answer {
            HintPresence::Shown if !same_target => {
                return Err(Violation::ShownButNot { target: index });
            }
            HintPresence::Gone if unchanged && !limited => {
                return Err(Violation::GoneButThere { target: index });
            }
            HintPresence::Shown | HintPresence::Gone => {}
        }
    }
    Ok(())
}

/// The lines of the window, the lowest first: the first row of each, and its
/// bytes, or `None` when the limit on a row or a line keeps it from being
/// searched.
fn lines_from_the_bottom(screen: &Screen<'_>) -> Vec<(usize, Option<usize>)> {
    let mut lines = Vec::new();
    let mut bytes = 0_usize;
    let mut too_long = false;
    for (at, row) in screen.rows.iter().enumerate().rev() {
        let of_row: usize = row.cells.iter().map(|cell| cell.text.len()).sum();
        too_long |= of_row > MAX_ROW_SCAN_BYTES;
        bytes = bytes.saturating_add(of_row);
        if at == 0 || row.join != RowJoin::ContinueLogicalLine {
            let within = !too_long && bytes <= MAX_WRAPPED_LINE_SCAN_BYTES;
            lines.push((at, within.then_some(bytes)));
            bytes = 0;
            too_long = false;
        }
    }
    lines
}

/// Something that has to be found: where it starts and ends, each as a window
/// row and a column.
struct Expected {
    start: (usize, usize),
    end: (usize, usize),
}

impl Expected {
    /// Of the cells `first` to `last` of `line`.
    fn of(line: &LogicalLine<'_>, first: usize, last: usize) -> Option<Self> {
        let (_, start_row, start) = line.cells.get(first)?;
        let (_, end_row, end) = line.cells.get(last)?;
        Some(Self {
            start: (*start_row, start.column),
            end: (*end_row, end.end()),
        })
    }
}

/// The links of `line` that a target has to cover: each run of neighbouring
/// cells with one link, from its first cell of text to its last, unless it is
/// its own address and may be cut off.
fn expected_links(line: &LogicalLine<'_>) -> Vec<Expected> {
    let mut expected = Vec::new();
    let mut at = 0;
    while let Some((bytes, _, cell)) = line.cells.get(at) {
        let Some(url) = cell.link else {
            at += 1;
            continue;
        };
        let run = line.link_around(at, url);
        let first = at;
        while line
            .cells
            .get(at)
            .is_some_and(|(cell, _, _)| cell.start >= bytes.start && cell.end <= run.end)
        {
            at += 1;
        }
        if line.text.get(run.clone()) == Some(url.url.as_bytes()) && !line.is_whole(&run) {
            continue;
        }
        let covered = line.cells.get(first..at).unwrap_or_default();
        let has_text = |(_, _, cell): &(Range<usize>, usize, Cell<'_>)| !is_blank(Some(cell));
        if let (Some(from), Some(to)) = (
            covered.iter().position(has_text),
            covered.iter().rposition(has_text),
        ) {
            expected.extend(Expected::of(line, first + from, first + to));
        }
    }
    expected
}

/// Whether a word that stands alone can only be one thing, and is one.
fn is_plain_target(word: &[u8]) -> bool {
    let number = (4..=64).contains(&word.len()) && word.iter().all(u8::is_ascii_digit);
    number || std::str::from_utf8(word).is_ok_and(|word| word.parse::<Ipv4Addr>().is_ok())
}

/// The numbers and dotted quads of `line` that stand between blanks, whole, on
/// cells without a link: those a target has to be on, and whether one of them
/// shares a cell with an earlier one, which leaves it out.
///
/// A word that shares its first cell with other text before it, as a text
/// sizing block can hold, is not asked for: an earlier match may have the cell.
fn expected_words<'l>(line: &'l LogicalLine<'_>) -> (Vec<(Expected, &'l [u8])>, bool) {
    let mut expected = Vec::new();
    let mut dropped = false;
    // The cell after the last one of the words asked for.
    let mut claimed = 0;
    let mut start = 0;
    for word in line.text.split(|&byte| byte == b' ') {
        let bytes = start..start + word.len();
        start = bytes.end + 1;
        if !is_plain_target(word) || !line.is_whole(&bytes) {
            continue;
        }
        let first = line
            .cells
            .partition_point(|(cell, _, _)| cell.end <= bytes.start);
        let end = line
            .cells
            .partition_point(|(cell, _, _)| cell.start < bytes.end);
        let covered = line.cells.get(first..end).unwrap_or_default();
        if covered.iter().any(|(_, _, cell)| cell.link.is_some()) {
            continue;
        }
        if first < claimed {
            dropped = true;
            continue;
        }
        let clean = covered.first().is_some_and(|(cell, _, _)| {
            line.text
                .get(cell.start..bytes.start)
                .is_some_and(|before| before.iter().all(|&byte| byte == b' '))
        });
        if clean && let Some(at) = Expected::of(line, first, end.saturating_sub(1)) {
            claimed = end;
            expected.push((at, word));
        }
    }
    (expected, dropped)
}

/// Check that nothing is missing from `found`, as far as this reading can tell,
/// and that it does not say `Complete` when something was left out. The targets
/// of `found` have passed [`check_found`].
///
/// Asked for are the links, and the numbers and dotted quads that stand alone,
/// on the lines within the limits on a row, a line and the window; of more
/// targets than the limit, those from the first one found on. Nothing is asked
/// when the limit on address bytes can have been met. Other detected targets
/// are not asked for, and nothing says here that `Incomplete` needs a reason.
///
/// # Errors
///
/// The first [`Violation`].
pub fn check_complete(screen: &Screen<'_>, found: &HintTargets) -> Result<(), Violation> {
    let place = |held: Option<&HintCells>, column: fn(&HintCells) -> usize| {
        held.and_then(|held| Some((screen.row_of(held.row)?, column(held))))
    };
    let spans: Vec<_> = found
        .targets
        .iter()
        .map(|target| {
            (
                place(target.cells.first(), |held| held.columns.start),
                place(target.cells.last(), |held| held.columns.end),
                target,
            )
        })
        .collect();
    let target_at = |expected: &Expected| {
        let at = spans
            .binary_search_by_key(&Some(expected.start), |(start, _, _)| *start)
            .ok()?;
        spans
            .get(at)
            .filter(|(_, end, _)| *end == Some(expected.end))
            .map(|(_, _, target)| *target)
    };
    // Targets above the first one kept are dropped at the limit.
    let kept_from = (found.targets.len() == MAX_HINT_TARGETS)
        .then(|| spans.first().and_then(|(start, _, _)| *start))
        .flatten();

    let mut left_out = false;
    let mut budget = MAX_HINT_SCAN_BYTES;
    let mut copies = Copies::default();
    let mut missed = None;
    for (first_row, size) in lines_from_the_bottom(screen) {
        let Some(size) = size else {
            left_out = true;
            continue;
        };
        let Some(rest) = budget.checked_sub(size) else {
            left_out = true;
            break;
        };
        budget = rest;
        let line = LogicalLine::of(screen, first_row);
        for pair in line.cells.windows(2) {
            if let [(_, _, a), (_, _, b)] = pair
                && let (Some(a), Some(b)) = (a.link, b.link)
            {
                copies.compare(a, b);
            }
        }
        for link in expected_links(&line) {
            if kept_from.is_some_and(|from| link.start < from) {
                left_out = true;
            } else if target_at(&link).is_none_or(|t| t.kind != HintTargetKind::Link) {
                let (row, column) = link.start;
                missed.get_or_insert(Violation::LinkMissed { row, column });
            }
        }
        let (words, dropped) = expected_words(&line);
        left_out |= dropped;
        for (word, text) in words {
            if kept_from.is_some_and(|from| word.start < from) {
                left_out = true;
            } else if target_at(&word).is_none_or(|t| t.shown.as_bytes() != text) {
                let (row, column) = word.start;
                missed.get_or_insert(Violation::WordMissed { row, column });
            }
        }
    }
    if copies.can_pass_the_limit() {
        return Ok(());
    }
    if let Some(missed) = missed {
        return Err(missed);
    }
    if left_out && found.search == HintSearch::Complete {
        return Err(Violation::SaidComplete);
    }
    Ok(())
}

/// What `presences` reads of `screen` for `targets`: for each, the cells of its
/// rows from the left up to where it ends, and its text.
#[must_use]
pub fn presence_items(screen: &Screen<'_>, targets: &[HintTarget]) -> u64 {
    let items: usize = targets
        .iter()
        .map(|target| {
            let read: usize = target
                .cells
                .iter()
                .filter_map(|held| {
                    let row = screen.rows.get(screen.row_of(held.row)?)?;
                    Some(
                        row.cells
                            .partition_point(|cell| cell.column < held.columns.end),
                    )
                })
                .sum();
            1 + read + target.shown.len()
        })
        .sum();
    u64::try_from(items).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
