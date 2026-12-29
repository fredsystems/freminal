// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Insert mode writes a run of clusters with one shift of the row, and drops
//! the clusters a full line would push off it. The result must be what writing
//! the clusters one at a time gives; this compares the two.

use freminal_buffer::buffer::Buffer;

use super::oracles::OracleFailure;

/// Everything on the screen showing that a write can change. The placement
/// store's generation stamps come from a process-wide counter and are left
/// out.
fn state(buffer: &Buffer) -> Vec<String> {
    let mut state = vec![format!(
        "{:?} {:?} {:?}",
        buffer.cursor(),
        buffer.wrap_state(),
        buffer.cursor_row_number()
    )];
    state.extend(buffer.rows().iter().map(|row| format!("{row:?}")));
    state.extend(buffer.placements().iter().map(|placement| {
        let placement = format!("{placement:?}");
        placement
            .split(", revision:")
            .next()
            .unwrap_or_default()
            .to_owned()
    }));
    state
}

/// Hold the buffer a write was grouped on to the one it was made on a cluster
/// at a time.
///
/// # Errors
/// Returns the first line of the two states that differs: the cursor's, then
/// one per row, then one per placement.
pub(super) fn check_same_writes(grouped: &Buffer, singly: &Buffer) -> Result<(), OracleFailure> {
    let (grouped, singly) = (state(grouped), state(singly));
    if grouped == singly {
        return Ok(());
    }
    let line = grouped
        .iter()
        .zip(&singly)
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| grouped.len().min(singly.len()));
    Err(OracleFailure::InsertGroupingDiffers { line })
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::tchar::TChar;

    use super::*;

    fn holding(text: &str) -> Buffer {
        let mut buffer = Buffer::new(10, 2);
        buffer.insert_text(&text.bytes().map(TChar::Ascii).collect::<Vec<_>>());
        buffer
    }

    #[test]
    fn buffers_written_alike_pass() {
        assert_eq!(check_same_writes(&holding("ab"), &holding("ab")), Ok(()));
    }

    #[test]
    fn a_cell_that_differs_is_reported() {
        // The same cursor, one cell apart.
        assert_eq!(
            check_same_writes(&holding("ab"), &holding("ac")),
            Err(OracleFailure::InsertGroupingDiffers { line: 1 })
        );
    }

    #[test]
    fn a_cursor_that_differs_is_reported() {
        assert_eq!(
            check_same_writes(&holding("ab"), &holding("abc")),
            Err(OracleFailure::InsertGroupingDiffers { line: 0 })
        );
    }
}
