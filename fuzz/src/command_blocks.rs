//! The command-block oracle of `terminal_state`: what must hold of the
//! snapshot's OSC 133 command blocks after any byte stream.
//!
//! The blocks are built from program output, so a program that sends OSC 133
//! markers in any order, with any `aid`, under a reset or an alternate-screen
//! switch, steers them. [`check_command_blocks`] is pure: it reads the
//! snapshot's slice and the buffer's scrollback limit, and names the first
//! rule a block set breaks.
//!
//! The oracle does not check that a block's row boundaries run in order. Each
//! marker records the cursor's row when it arrives, and a program may move the
//! cursor between markers, so a block can legitimately end above where it
//! started. The consumers (fold ranges, command history) already skip an empty
//! or reversed range.

use freminal_common::buffer_states::command_block::{
    CommandBlock, CommandBlockId, MAX_REPORTED_CWD_BYTES,
};
use freminal_common::buffer_states::ftcs::{MAX_FTCS_AID_LEN, MarkerOrigin};

/// Which rule a set of command blocks broke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandBlockViolation {
    /// More blocks than the buffer's cap.
    OverCap {
        /// Blocks held.
        len: usize,
        /// The cap (the scrollback limit).
        cap: usize,
    },
    /// An open block from another emitter sits beside a block from freminal's
    /// own shell integration, which the presence latch rules out.
    OpenForeignBesideFreminal {
        /// The open foreign block.
        id: CommandBlockId,
    },
    /// An `aid` longer than the parser's cap.
    AidTooLong {
        /// The block.
        id: CommandBlockId,
        /// The identifier's length in bytes.
        len: usize,
    },
    /// A working directory longer than the terminal keeps.
    CwdTooLong {
        /// The block.
        id: CommandBlockId,
        /// The path's length in bytes.
        len: usize,
    },
    /// Ids do not strictly increase along the slice.
    IdsNotIncreasing {
        /// The earlier block's id.
        previous: CommandBlockId,
        /// The id after it, which is not greater.
        id: CommandBlockId,
    },
}

/// Check the invariants of the snapshot's command blocks.
///
/// `cap` is the buffer's scrollback limit, which bounds the number of blocks.
///
/// - There are at most `cap` blocks.
/// - If any block came from freminal's own integration, no open block came
///   from another emitter: the latch removes them when it turns on, none opens
///   while it is on, and a full reset clears the blocks along with the latch.
/// - No `aid` is longer than [`MAX_FTCS_AID_LEN`].
/// - No working directory is longer than [`MAX_REPORTED_CWD_BYTES`].
/// - Ids strictly increase from the oldest block to the newest.
///
/// # Errors
///
/// The first rule broken, as a [`CommandBlockViolation`].
pub fn check_command_blocks(
    blocks: &[CommandBlock],
    cap: usize,
) -> Result<(), CommandBlockViolation> {
    if blocks.len() > cap {
        return Err(CommandBlockViolation::OverCap {
            len: blocks.len(),
            cap,
        });
    }
    let has_freminal = blocks
        .iter()
        .any(|block| block.key.origin == MarkerOrigin::Freminal);
    let mut previous: Option<CommandBlockId> = None;
    for block in blocks {
        if let Some(previous) = previous
            && block.id <= previous
        {
            return Err(CommandBlockViolation::IdsNotIncreasing {
                previous,
                id: block.id,
            });
        }
        previous = Some(block.id);
        if let Some(aid) = &block.key.aid
            && aid.len() > MAX_FTCS_AID_LEN
        {
            return Err(CommandBlockViolation::AidTooLong {
                id: block.id,
                len: aid.len(),
            });
        }
        if let Some(cwd) = &block.cwd
            && cwd.len() > MAX_REPORTED_CWD_BYTES
        {
            return Err(CommandBlockViolation::CwdTooLong {
                id: block.id,
                len: cwd.len(),
            });
        }
        if has_freminal && block.key.origin == MarkerOrigin::Foreign && block.is_open() {
            return Err(CommandBlockViolation::OpenForeignBesideFreminal { id: block.id });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::row_number::RowNumber;

    fn block(key: MarkerKey) -> CommandBlock {
        CommandBlock::new_running(RowNumber::new(5), None, key)
    }

    fn finished(mut block: CommandBlock) -> CommandBlock {
        block.command_start_row = Some(RowNumber::new(5));
        block.output_start_row = Some(RowNumber::new(6));
        block.end_row = Some(RowNumber::new(9));
        block.finished_at = Some(std::time::SystemTime::now());
        block
    }

    #[test]
    fn finished_foreign_block_without_end_row_beside_freminal_passes() {
        // A block finished on the alternate screen loses its end_row when the
        // screen is left; it is still finished.
        let mut foreign = finished(block(MarkerKey::foreign(None)));
        foreign.end_row = None;
        let blocks = [foreign, block(MarkerKey::freminal("freminal-1"))];
        assert_eq!(check_command_blocks(&blocks, 2), Ok(()));
    }

    #[test]
    fn empty_and_well_formed_blocks_pass() {
        assert_eq!(check_command_blocks(&[], 0), Ok(()));
        let blocks = [
            finished(block(MarkerKey::foreign(Some("sh".into())))),
            finished(block(MarkerKey::freminal("freminal-1"))),
            block(MarkerKey::freminal("freminal-1")),
        ];
        assert_eq!(check_command_blocks(&blocks, 3), Ok(()));
    }

    #[test]
    fn open_foreign_block_alone_passes() {
        let blocks = [block(MarkerKey::foreign(None))];
        assert_eq!(check_command_blocks(&blocks, 1), Ok(()));
    }

    #[test]
    fn more_blocks_than_the_cap_fails() {
        let blocks = [
            block(MarkerKey::foreign(None)),
            block(MarkerKey::foreign(None)),
        ];
        assert_eq!(check_command_blocks(&blocks, 2), Ok(()));
        assert_eq!(
            check_command_blocks(&blocks, 1),
            Err(CommandBlockViolation::OverCap { len: 2, cap: 1 })
        );
    }

    #[test]
    fn open_foreign_beside_freminal_fails() {
        let open_foreign = block(MarkerKey::foreign(Some("sh".into())));
        let id = open_foreign.id;
        let blocks = [open_foreign, block(MarkerKey::freminal("freminal-1"))];
        assert_eq!(
            check_command_blocks(&blocks, 2),
            Err(CommandBlockViolation::OpenForeignBesideFreminal { id })
        );
    }

    #[test]
    fn finished_foreign_beside_freminal_passes() {
        let blocks = [
            finished(block(MarkerKey::foreign(None))),
            block(MarkerKey::freminal("freminal-1")),
        ];
        assert_eq!(check_command_blocks(&blocks, 2), Ok(()));
    }

    #[test]
    fn aid_at_the_cap_passes_and_one_over_fails() {
        let at_cap = block(MarkerKey::foreign(Some("a".repeat(MAX_FTCS_AID_LEN))));
        assert_eq!(check_command_blocks(&[at_cap], 1), Ok(()));
        let over = block(MarkerKey::foreign(Some("a".repeat(MAX_FTCS_AID_LEN + 1))));
        let id = over.id;
        assert_eq!(
            check_command_blocks(&[over], 1),
            Err(CommandBlockViolation::AidTooLong {
                id,
                len: MAX_FTCS_AID_LEN + 1,
            })
        );
    }

    #[test]
    fn cwd_at_the_cap_passes_and_one_over_fails() {
        let mut in_directory = block(MarkerKey::foreign(None));
        in_directory.cwd = Some("d".repeat(MAX_REPORTED_CWD_BYTES).into());
        assert_eq!(check_command_blocks(&[in_directory.clone()], 1), Ok(()));
        in_directory.cwd = Some("d".repeat(MAX_REPORTED_CWD_BYTES + 1).into());
        let id = in_directory.id;
        assert_eq!(
            check_command_blocks(&[in_directory], 1),
            Err(CommandBlockViolation::CwdTooLong {
                id,
                len: MAX_REPORTED_CWD_BYTES + 1,
            })
        );
    }

    #[test]
    fn ids_must_strictly_increase() {
        let first = block(MarkerKey::foreign(None));
        let second = block(MarkerKey::foreign(None));
        assert_eq!(
            check_command_blocks(&[first.clone(), second.clone()], 2),
            Ok(())
        );
        assert_eq!(
            check_command_blocks(&[second.clone(), first.clone()], 2),
            Err(CommandBlockViolation::IdsNotIncreasing {
                previous: second.id,
                id: first.id,
            })
        );
        assert_eq!(
            check_command_blocks(&[first.clone(), first.clone()], 2),
            Err(CommandBlockViolation::IdsNotIncreasing {
                previous: first.id,
                id: first.id,
            })
        );
    }
}
