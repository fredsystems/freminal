// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Leaving the alternate screen visits only the command blocks from the first
//! one that can name an alternate row. It must leave what a visit of every
//! block leaves.

use freminal_common::buffer_states::{
    command_block::CommandBlock, ftcs::MarkerKey, row_number::RowNumber, tchar::TChar,
};

use crate::buffer::{Buffer, BufferType};

/// A small deterministic generator (xorshift64*).
struct Rng(u64);

impl Rng {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % bound
    }

    fn size(&mut self, bound: u64) -> usize {
        usize::try_from(self.below(bound)).unwrap()
    }
}

/// The marks and blocks a visit of every one of them leaves.
fn full_scan(buf: &Buffer) -> (Vec<RowNumber>, Vec<CommandBlock>) {
    let mut prompts = buf.prompt_rows().to_vec();
    prompts.retain(|row| !row.is_alternate());
    let mut blocks: Vec<CommandBlock> = buf.command_blocks().iter().cloned().collect();
    blocks.retain_mut(|block| {
        if block.prompt_start_row.is_alternate() {
            return false;
        }
        for field in [
            &mut block.command_start_row,
            &mut block.output_start_row,
            &mut block.end_row,
        ] {
            if field.is_some_and(RowNumber::is_alternate) {
                *field = None;
            }
        }
        true
    });
    (prompts, blocks)
}

/// One thing a program does, on whichever screen is shown.
fn step(buf: &mut Buffer, rng: &mut Rng) {
    // Few keys, so that a mark often acts on a block opened long before.
    let key = MarkerKey::freminal(format!("{}", rng.below(3)));
    match rng.below(12) {
        0 => buf.mark_prompt_row(),
        1 => {
            buf.start_command_block(None, key);
        }
        2 => buf.mark_command_start_row(&key),
        3 => buf.mark_output_start_row(&key),
        4 => {
            let _finished = buf.finish_command_block(Some(0), &key);
        }
        5 | 6 => {
            for _ in 0..=rng.below(5) {
                buf.handle_lf();
            }
        }
        7 => buf.set_cursor_pos(Some(0), Some(rng.size(6))),
        8 => buf.insert_text(&[TChar::Ascii(b'x'); 25]),
        9 => buf.erase_display(),
        10 => buf.erase_scrollback(),
        _ => {
            let width = 8 + rng.size(12);
            buf.set_size(width, 4 + rng.size(4), 0);
        }
    }
}

#[test]
fn leaving_the_alternate_screen_leaves_what_a_full_scan_would() {
    let mut exits_that_dropped = 0;
    for seed in 1..=3000_u64 {
        let mut rng = Rng(seed);
        // A small scrollback, so that the block cap takes the oldest blocks.
        let mut buf = Buffer::new(16, 6).with_scrollback_limit(1 + rng.size(12));
        for number in 0..200 {
            if rng.below(8) == 0 {
                match buf.kind {
                    BufferType::Primary => buf.switch_to_alternate_cleared(),
                    BufferType::Alternate => {
                        let expected = full_scan(&buf);
                        let before = buf.command_blocks().len();
                        buf.drop_alternate_marks();
                        let blocks: Vec<CommandBlock> =
                            buf.command_blocks().iter().cloned().collect();
                        // A block has no `PartialEq`; its debug form has every
                        // field.
                        assert_eq!(
                            format!("{:?}", (buf.prompt_rows(), &blocks)),
                            format!("{expected:?}"),
                            "seed {seed} step {number}"
                        );
                        exits_that_dropped += usize::from(expected.1.len() < before);
                        buf.switch_to_primary();
                    }
                }
            } else {
                step(&mut buf, &mut rng);
            }
        }
    }
    assert!(exits_that_dropped > 1_000, "{exits_that_dropped}");
}
