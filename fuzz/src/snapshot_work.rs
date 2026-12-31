//! The work oracle of `terminal_state`: how much code one snapshot may run.
//!
//! A snapshot reads what the terminal holds, so its work should grow with that
//! and no faster. [`check_snapshot_work`] compares the counted work with
//! [`work_limit`] of [`held`].
//!
//! The limit is a backstop, not a budget. It is far above what any input is
//! known to need, so it says nothing about a snapshot that is merely slower than
//! it should be; it catches work that grows with the square of what is held.

use freminal_terminal_emulator::snapshot::TerminalSnapshot;

/// Work allowed whatever the terminal holds.
const FIXED_WORK: u64 = 2_000_000;

/// Work allowed for each item held.
const WORK_PER_ITEM: u64 = 1_000;

/// A snapshot that ran more code than its state accounts for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExcessWork {
    /// The work counted.
    pub counted: u64,
    /// The most allowed.
    pub limit: u64,
    /// How many items the terminal held.
    pub held: usize,
}

/// How much `snapshot` had to read: the cells of the screen, the bytes of text
/// in the visible window, and every row of the buffer.
#[must_use]
pub fn held(snapshot: &TerminalSnapshot) -> usize {
    let cells = snapshot.term_width.saturating_mul(snapshot.term_height);
    let text: usize = snapshot
        .visible_chars
        .iter()
        .map(|cell| cell.as_bytes_with(&snapshot.clusters).len())
        .sum();
    cells
        .saturating_add(text)
        .saturating_add(snapshot.total_rows)
}

/// The most work a snapshot of `held` items may do.
#[must_use]
pub fn work_limit(held: usize) -> u64 {
    let held = u64::try_from(held).unwrap_or(u64::MAX);
    FIXED_WORK.saturating_add(held.saturating_mul(WORK_PER_ITEM))
}

/// Check the `counted` work of a snapshot of `held` items.
///
/// # Errors
///
/// Returns [`ExcessWork`] when `counted` is over the limit.
pub fn check_snapshot_work(counted: u64, held: usize) -> Result<(), ExcessWork> {
    let limit = work_limit(held);
    if counted <= limit {
        Ok(())
    } else {
        Err(ExcessWork {
            counted,
            limit,
            held,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_terminal_emulator::interface::TerminalEmulator;

    #[test]
    fn the_limit_itself_passes_and_one_more_fails() {
        let limit = 2_000_000 + 10 * 1_000;
        assert_eq!(check_snapshot_work(limit, 10), Ok(()));
        assert_eq!(
            check_snapshot_work(limit + 1, 10),
            Err(ExcessWork {
                counted: limit + 1,
                limit,
                held: 10
            })
        );
    }

    #[test]
    fn a_limit_past_the_largest_number_allows_everything() {
        assert_eq!(work_limit(usize::MAX), u64::MAX);
        assert_eq!(check_snapshot_work(u64::MAX, usize::MAX), Ok(()));
    }

    #[test]
    fn held_counts_the_grid_the_text_and_every_row() {
        let (mut emulator, _replies) = TerminalEmulator::new_headless(None);
        emulator.set_win_size(20, 5, 8, 16).unwrap();
        let empty = emulator.build_snapshot();
        emulator.handle_incoming_data("\u{e9}\u{e9}ab".as_bytes());
        let text = emulator.build_snapshot();
        assert_eq!(text.total_rows, empty.total_rows);
        // Two two-byte letters and two one-byte ones, in place of nothing.
        assert_eq!(held(&text), held(&empty) + 6);
        assert!(held(&empty) >= 20 * 5 + empty.total_rows);
    }
}
