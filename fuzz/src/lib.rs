//! Shared helpers for the freminal fuzz targets.
//!
//! The fuzz targets themselves live in `fuzz_targets/`. This library only holds
//! logic that more than one target needs, so it is written once, and logic
//! that needs unit tests (the fuzz binaries are `test = false`).

pub mod host_media;

/// The terminal widths, in columns, a header byte selects.
///
/// Edge sizes sit next to the usual ones: the narrowest grids (1 to 5), the
/// classic 80 and 132, and 256 and 300, which a bare byte could never reach.
/// 11 is one past 10, the width the right-margin seeds were written for.
pub const COLUMN_SIZES: [usize; 15] = [1, 2, 3, 4, 5, 8, 10, 11, 20, 40, 80, 132, 200, 256, 300];

/// The terminal heights, in rows, a header byte selects.
pub const ROW_SIZES: [usize; 11] = [1, 2, 3, 4, 5, 8, 10, 24, 40, 50, 120];

/// The grid size, in cells, that a pair of header bytes selects.
///
/// Each byte indexes its table modulo the table length, so every byte value
/// is valid and byte `n` below the table length selects entry `n`.
#[must_use]
pub fn grid_size(cols_byte: u8, rows_byte: u8) -> (usize, usize) {
    (
        COLUMN_SIZES[usize::from(cols_byte) % COLUMN_SIZES.len()],
        ROW_SIZES[usize::from(rows_byte) % ROW_SIZES.len()],
    )
}

/// How many chunks apart snapshots are built, so that an input of
/// `chunk_count` chunks yields at most `max_snapshots` evenly spaced
/// snapshots (plus the one after the last chunk).
///
/// A snapshot is built after chunk `index` when `index + 1` is a multiple of
/// this spacing. The spacing is at least 1.
#[must_use]
pub fn snapshot_spacing(chunk_count: usize, max_snapshots: usize) -> usize {
    chunk_count.div_ceil(max_snapshots.max(1)).max(1)
}

/// Split `data` into consecutive, non-empty chunks whose lengths are derived
/// from `seed`.
///
/// The split is a pure function of `(seed, scale, data.len())`, so a crashing
/// input reproduces exactly. The top six bits of `seed` pick the maximum chunk
/// length (`1..=64`, times `scale`); a small linear congruential generator
/// seeded with `seed` picks each individual length. Concatenating the returned
/// chunks always yields `data`.
///
/// Feeding the chunks to a stateful consumer one after another exercises its
/// chunk-boundary and resumption paths, which a single whole-input call never
/// reaches.
#[must_use]
pub fn split_chunks(seed: u8, scale: usize, data: &[u8]) -> Vec<&[u8]> {
    let max_len = (1 + usize::from(seed >> 2)).saturating_mul(scale.max(1));
    let mut state = u32::from(seed);
    let mut rest = data;
    let mut chunks = Vec::new();

    while !rest.is_empty() {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        // The high bits of an LCG are the best distributed.
        let draw = usize::try_from(state >> 16).unwrap_or(0);
        let len = (1 + draw % max_len).min(rest.len());
        let (head, tail) = rest.split_at(len);
        chunks.push(head);
        rest = tail;
    }

    chunks
}

#[cfg(test)]
mod tests {
    use super::{COLUMN_SIZES, ROW_SIZES, grid_size, snapshot_spacing, split_chunks};

    #[test]
    fn size_tables_hold_the_edge_sizes_and_are_sorted() {
        for width in [1, 2, 3, 4, 5, 8, 10, 11, 20, 40, 80, 132, 200, 256, 300] {
            assert!(COLUMN_SIZES.contains(&width), "{width}");
        }
        for height in [1, 2, 3, 4, 5, 8, 10, 24, 40, 50, 120] {
            assert!(ROW_SIZES.contains(&height), "{height}");
        }
        assert!(COLUMN_SIZES.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(ROW_SIZES.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn grid_size_reaches_every_table_entry_and_the_widths_a_byte_could_not() {
        let widths: Vec<usize> = (0..=u8::MAX).map(|b| grid_size(b, 0).0).collect();
        let heights: Vec<usize> = (0..=u8::MAX).map(|b| grid_size(0, b).1).collect();
        for width in COLUMN_SIZES {
            assert!(widths.contains(&width), "{width}");
        }
        for height in ROW_SIZES {
            assert!(heights.contains(&height), "{height}");
        }
        // The old `1 + byte % 300` mapping stopped at 256.
        assert_eq!(widths.iter().max(), Some(&300));
    }

    #[test]
    fn grid_size_byte_below_table_length_selects_that_entry() {
        assert_eq!(grid_size(0, 0), (1, 1));
        assert_eq!(grid_size(1, 1), (2, 2));
        assert_eq!(grid_size(10, 7), (80, 24));
        assert_eq!(grid_size(14, 10), (300, 120));
        // Wraps instead of failing.
        assert_eq!(grid_size(15, 11), (1, 1));
        assert_eq!(
            grid_size(u8::MAX, u8::MAX),
            (
                COLUMN_SIZES[usize::from(u8::MAX) % COLUMN_SIZES.len()],
                ROW_SIZES[usize::from(u8::MAX) % ROW_SIZES.len()]
            )
        );
    }

    #[test]
    fn snapshot_spacing_caps_the_snapshots_and_includes_the_last() {
        for chunk_count in [0usize, 1, 2, 15, 16, 17, 100, 5_000, 13_107] {
            for max in [1usize, 4, 16] {
                let spacing = snapshot_spacing(chunk_count, max);
                assert!(spacing >= 1);
                let built = (0..chunk_count)
                    .filter(|index| (index + 1) % spacing == 0)
                    .count();
                assert!(built <= max, "{chunk_count} chunks, max {max}: {built}");
            }
        }
    }

    #[test]
    fn snapshot_spacing_is_one_for_few_chunks_and_grows_with_many() {
        assert_eq!(snapshot_spacing(0, 16), 1);
        assert_eq!(snapshot_spacing(16, 16), 1);
        assert_eq!(snapshot_spacing(17, 16), 2);
        assert_eq!(snapshot_spacing(1_600, 16), 100);
        assert_eq!(snapshot_spacing(10, 0), 10);
    }

    #[test]
    fn chunks_concatenate_back_to_the_input() {
        let data: Vec<u8> = (0..=255).collect();
        for seed in [0u8, 1, 3, 64, 200, 255] {
            for scale in [1usize, 4] {
                let chunks = split_chunks(seed, scale, &data);
                assert!(chunks.iter().all(|c| !c.is_empty()));
                assert_eq!(chunks.concat(), data);
            }
        }
    }

    #[test]
    fn empty_input_yields_no_chunks() {
        let expected: Vec<&[u8]> = Vec::new();
        assert_eq!(split_chunks(7, 1, &[]), expected);
    }

    #[test]
    fn split_is_deterministic() {
        let data = [0u8; 100];
        assert_eq!(split_chunks(42, 2, &data), split_chunks(42, 2, &data));
    }
}
