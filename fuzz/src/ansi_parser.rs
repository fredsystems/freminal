//! The differential oracle of the `ansi_parser` target: the bulk string scan
//! and the byte-at-a-time reference scan must agree.
//!
//! [`run`] feeds the same chunks to a parser that takes runs of plain string
//! body bytes in one step and to one that handles every byte separately, and
//! requires equal output for every push and the same state at the end. The
//! chunking is fixed per input, so the two parsers always see identical reads;
//! outputs are not compared across different chunkings.
//!
//! A [`Mismatch`] names a position only. The bytes come from untrusted
//! output, so they are never held or printed.

use freminal_common::buffer_states::terminal_output::TerminalOutput;
use freminal_terminal_emulator::ansi::{FreminalAnsiParser, StringScan};

use crate::split_chunks;

/// Where the two scans disagreed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mismatch {
    /// The outputs of the push at this index (counting from 0) differ.
    Output {
        /// Index of the push.
        push: usize,
    },
    /// Every push matched but the parsers ended in different states.
    State,
}

/// Compare the outputs of push number `push` from the two scans.
///
/// # Errors
/// [`Mismatch::Output`] when they differ.
pub fn compare_outputs(
    push: usize,
    bulk: &[TerminalOutput],
    per_byte: &[TerminalOutput],
) -> Result<(), Mismatch> {
    if bulk == per_byte {
        Ok(())
    } else {
        Err(Mismatch::Output { push })
    }
}

/// How many times larger a read may be when the seed's bit 0 is set.
const LARGE_CHUNK_SCALE: usize = 1024;

/// The chunk scale that `seed` selects.
const fn chunk_scale(seed: u8) -> usize {
    if seed & 1 == 1 { LARGE_CHUNK_SCALE } else { 1 }
}

/// Run `payload`, split into chunks by `seed`, through both scans.
///
/// Every output of the bulk parser is also formatted with `Display`, which
/// exercises the formatting code reachable from untrusted bytes.
///
/// # Errors
/// The first [`Mismatch`] found.
pub fn run(seed: u8, payload: &[u8]) -> Result<(), Mismatch> {
    let mut bulk = FreminalAnsiParser::with_string_scan(StringScan::Bulk);
    let mut per_byte = FreminalAnsiParser::with_string_scan(StringScan::PerByte);
    for (push, chunk) in split_chunks(seed, chunk_scale(seed), payload)
        .into_iter()
        .enumerate()
    {
        let bulk_out = bulk.push(chunk);
        let per_byte_out = per_byte.push(chunk);
        for output in &bulk_out {
            let _ = output.to_string();
        }
        compare_outputs(push, &bulk_out, &per_byte_out)?;
    }
    if bulk.same_state_as(&per_byte) {
        Ok(())
    } else {
        Err(Mismatch::State)
    }
}

#[cfg(test)]
mod tests {
    use super::{Mismatch, chunk_scale, compare_outputs, run};
    use freminal_common::buffer_states::terminal_output::TerminalOutput;

    #[test]
    fn equal_outputs_pass() {
        let out = [TerminalOutput::Newline, TerminalOutput::CarriageReturn];
        assert_eq!(compare_outputs(3, &out, &out.clone()), Ok(()));
        assert_eq!(compare_outputs(0, &[], &[]), Ok(()));
    }

    #[test]
    fn differing_outputs_fail_with_the_push_index() {
        let a = [TerminalOutput::Newline];
        let b = [TerminalOutput::CarriageReturn];
        assert_eq!(
            compare_outputs(7, &a, &b),
            Err(Mismatch::Output { push: 7 })
        );
        // A different length differs too.
        assert_eq!(
            compare_outputs(2, &a, &[]),
            Err(Mismatch::Output { push: 2 })
        );
    }

    #[test]
    fn a_long_osc_52_split_across_chunks_agrees() {
        let mut input = b"\x1b]52;c;".to_vec();
        input.extend(std::iter::repeat_n(b'Q', 3000));
        input.extend_from_slice(b"\x1b\\after");
        for seed in [0x00, 0x0f, 0xff] {
            assert_eq!(run(seed, &input), Ok(()), "seed {seed:#04x}");
        }
    }

    #[test]
    fn an_s8c1t_string_ended_by_0x9c_agrees() {
        let mut input = b"\x1b G\x9d2;t\xc5\x9ce\xe0\x9cxt".to_vec();
        input.extend_from_slice(&[0x9c]);
        input.extend_from_slice(b"\x9d2;plain ascii body\x9c");
        for seed in [0x00, 0x0f, 0xff] {
            assert_eq!(run(seed, &input), Ok(()), "seed {seed:#04x}");
        }
    }

    #[test]
    fn a_can_in_the_middle_of_an_osc_agrees() {
        let mut input = b"\x1b]2;".to_vec();
        input.extend(std::iter::repeat_n(b'a', 200));
        input.push(0x18);
        input.extend_from_slice(b"rest\x07\x1b]2;x\x1ay\x07");
        for seed in [0x00, 0x0f, 0xff] {
            assert_eq!(run(seed, &input), Ok(()), "seed {seed:#04x}");
        }
    }

    #[test]
    fn bit_zero_of_the_seed_selects_large_reads() {
        assert_eq!(chunk_scale(0x00), 1);
        assert_eq!(chunk_scale(0xfe), 1);
        assert_eq!(chunk_scale(0x01), 1024);
        let data = vec![0u8; 20_000];
        // Seed 0xff allows reads up to 64 KiB, so 20 000 bytes fit in a few
        // pushes where seed 0xfe needs hundreds.
        let large = crate::split_chunks(0xff, chunk_scale(0xff), &data).len();
        let small = crate::split_chunks(0xfe, chunk_scale(0xfe), &data).len();
        assert!(large < 20, "{large}");
        assert!(small > 200, "{small}");
    }

    #[test]
    fn an_osc_body_over_its_cap_in_one_push_agrees() {
        // A 7501 body of 4093 bytes is one over its cap, and a single 64 KiB
        // read carries all of it.
        let mut input = b"\x1b]7501;".to_vec();
        input.extend(std::iter::repeat_n(b'a', 4093 - 5));
        input.extend_from_slice(b"\x1b\\after");
        assert_eq!(run(0xff, &input), Ok(()));
        assert_eq!(
            crate::split_chunks(0xff, chunk_scale(0xff), &input).len(),
            1,
            "the whole input is one push"
        );
        // And an input cut by the cap in the middle of a long run.
        let mut long = b"\x1b]7501;".to_vec();
        long.extend(std::iter::repeat_n(b'a', 10_000));
        long.push(0x07);
        assert_eq!(run(0xff, &long), Ok(()));
    }

    #[test]
    fn empty_input_agrees() {
        assert_eq!(run(0, &[]), Ok(()));
    }
}
