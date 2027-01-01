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
use freminal_common::buffer_states::url::Url;
use freminal_terminal_emulator::hints::{
    HintContent, HintPresence, HintTarget, HintTargetKind, MAX_HINT_ADDRESS_BYTES, MAX_HINT_TARGETS,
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

/// Whether one call for `targets` could have read more of equal addresses than
/// the limit: every cell of every link, each a copy of its own.
fn address_limit_reachable(targets: &[HintTarget]) -> bool {
    let most: usize = targets
        .iter()
        .map(|target| {
            let HintContent::Address(url) = &target.content else {
                return 0;
            };
            let columns: usize = target.cells.iter().map(|c| c.columns.len()).sum();
            columns.saturating_mul(url.url.len() + url.id.as_ref().map_or(0, String::len))
        })
        .fold(0, usize::saturating_add);
    most > MAX_HINT_ADDRESS_BYTES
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
    let limited = address_limit_reachable(targets);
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
