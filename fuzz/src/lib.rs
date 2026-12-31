//! Shared helpers for the freminal fuzz targets.
//!
//! The fuzz targets themselves live in `fuzz_targets/`. This library only holds
//! logic that more than one target needs, so it is written once, and logic
//! that needs unit tests (the fuzz binaries are `test = false`).

#![forbid(unsafe_code)]

pub mod ansi_parser;
pub mod color_control;
pub mod command_blocks;
pub mod compact_row;
#[cfg(test)]
mod config_toml;
#[cfg(feature = "gui")]
pub mod consumer_work;
pub mod file_transfer_session;
pub mod frec_blocks;
pub mod gui_reply;
pub mod host_media;
pub mod kitty_clipboard_session;
#[cfg(test)]
mod kitty_graphics_parse;
#[cfg(test)]
mod layout_toml;
mod log_spellings;
pub mod multicell_ops;
pub mod osc99_parse;
pub mod presentation_state;
pub mod rsync_delta;
pub mod sgr_attributes;
#[cfg(test)]
mod sixel_parse;
pub mod snapshot_work;
pub mod string_caps;
#[cfg(test)]
mod string_caps_osc52;
pub mod work;

use freminal_common::buffer_states::osc_terminator::OscTerminator;

/// Reading the seed and regression directories in tests: an unreadable
/// directory, entry or file fails the test with its path, rather than
/// becoming an empty input that counts as seen.
#[cfg(test)]
pub(crate) mod corpus_files {
    use std::fs::DirEntry;
    use std::path::Path;

    /// Every entry of `dir`.
    pub fn entries(dir: &Path) -> Vec<DirEntry> {
        std::fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
            .map(|entry| {
                entry.unwrap_or_else(|error| {
                    panic!("cannot read an entry of {}: {error}", dir.display())
                })
            })
            .collect()
    }

    /// The name and bytes of every seed of `target`, by name. A target with
    /// none fails the test, so a check over its seeds cannot pass on nothing.
    pub fn seeds(target: &str) -> Vec<(String, Vec<u8>)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("seeds")
            .join(target);
        let mut seeds: Vec<(String, Vec<u8>)> = entries(&dir)
            .into_iter()
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                (name, read(&entry.path()))
            })
            .collect();
        assert!(!seeds.is_empty(), "no seed in {}", dir.display());
        seeds.sort();
        seeds
    }

    /// Run every seed of `target` through `decode` and hold the refusals to
    /// `wanted`: the seeds that are there to be refused, by name, each with a
    /// part of the error that shows it is refused for that reason.
    pub fn assert_refusals(
        target: &str,
        wanted: &[(&str, &str)],
        decode: impl Fn(&[u8]) -> Result<(), String>,
    ) {
        let refused: Vec<(String, String)> = seeds(target)
            .into_iter()
            .filter_map(|(name, bytes)| decode(&bytes).err().map(|error| (name, error)))
            .collect();
        let names: Vec<&str> = refused.iter().map(|(name, _)| name.as_str()).collect();
        let wanted_names: Vec<&str> = wanted.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, wanted_names, "{refused:#?}");
        for ((name, error), (_, part)) in refused.iter().zip(wanted) {
            assert!(error.contains(part), "{name}: {error} lacks {part}");
        }
    }

    /// The bytes of the file at `path`.
    pub fn read(path: &Path) -> Vec<u8> {
        std::fs::read(path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
    }
}

/// The terminal widths, in columns, a header byte selects.
///
/// Edge sizes sit next to the usual ones: the narrowest grids (1 to 5), the
/// classic 80 and 132, and 256 and 300, which a bare byte could never reach.
/// 11 is one past 10, the width the right-margin seeds were written for.
///
/// A resize stops at two columns, so in a target that sizes an emulator the
/// entry 1 gives two; only a buffer built with it has one. It stays, because
/// taking it out would change the width every saved input asks for.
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

/// Why a reply written back to the application was rejected by
/// [`check_reply_bytes`] or [`check_reply_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyViolation {
    /// The reply does not start with a CSI, OSC, DCS or APC introducer (7-bit
    /// or 8-bit), and is not the VT52 `ESC / Z`.
    Unframed,
    /// A string reply (OSC, DCS, APC) does not end with its string terminator.
    Unterminated,
    /// A control byte inside the body: CR, LF, NUL, DEL, or any C0, which
    /// includes an ESC or BEL that is not the framing.
    ForbiddenByte {
        /// Index of the byte in the reply.
        offset: usize,
        /// The byte.
        byte: u8,
    },
    /// The body is not valid UTF-8, so a byte in `0x80..=0x9F` could be a C1
    /// control rather than part of a character.
    NotUtf8,
    /// The reply is a `DCS tmux;` passthrough envelope. tmux reads the outer
    /// terminal's replies as key input and never unwraps one.
    TmuxFraming,
    /// The body holds a Unicode control character (`Cc`), such as a C1 code
    /// point. Only [`check_reply_text`] looks for these.
    ControlCharacter {
        /// The character.
        ch: char,
    },
    /// A CSI reply is not parameter bytes (`0x30..=0x3F`), then intermediate
    /// bytes (`0x20..=0x2F`), then exactly one final byte (`0x40..=0x7E`) that
    /// ends the reply.
    MalformedCsi {
        /// Index in the reply of the first byte that breaks that shape: a
        /// byte that cannot appear there, the first byte after the final
        /// byte, or the reply's length when the final byte is missing.
        offset: usize,
    },
    /// An OSC reply ends with a different terminator than its query's: BEL
    /// where the query ended with ST, ST where it ended with BEL, or BEL for a
    /// report that is not a reply to a query. Only
    /// [`check_osc_reply_terminator`] and [`check_unrequested_bel`] look for
    /// this.
    WrongTerminator,
}

/// What a reply's introducer opens.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Introducer {
    Csi,
    Osc,
    Dcs,
    Apc,
}

/// The body of a well-framed reply, and the index in `reply` where it starts.
///
/// A reply is one sequence: `ESC [ ... final` (CSI, no terminator; its shape
/// is checked by [`check_reply_bytes`], not here),
/// `ESC ] ... ST`, `ESC P ... ST`, `ESC _ ... ST`, the same with the 8-bit
/// introducers `0x9B`, `0x9D`, `0x90`, `0x9F` and terminator `0x9C`, the VT52
/// `ESC / Z`, or nothing (an empty ENQ answer). An OSC may end in BEL instead
/// of ST. No handler writes two sequences in one reply: every framing
/// function (`write_csi_response` and its siblings) writes exactly one.
fn reply_body(reply: &[u8]) -> Result<(usize, &[u8]), ReplyViolation> {
    if reply.is_empty() || reply == b"\x1b/Z" {
        return Ok((reply.len(), &[]));
    }
    let (introducer, eight_bit, rest) = match reply {
        [0x1b, b'[', rest @ ..] => (Introducer::Csi, false, rest),
        [0x1b, b']', rest @ ..] => (Introducer::Osc, false, rest),
        [0x1b, b'P', rest @ ..] => (Introducer::Dcs, false, rest),
        [0x1b, b'_', rest @ ..] => (Introducer::Apc, false, rest),
        [0x9b, rest @ ..] => (Introducer::Csi, true, rest),
        [0x9d, rest @ ..] => (Introducer::Osc, true, rest),
        [0x90, rest @ ..] => (Introducer::Dcs, true, rest),
        [0x9f, rest @ ..] => (Introducer::Apc, true, rest),
        _ => return Err(ReplyViolation::Unframed),
    };
    let start = reply.len() - rest.len();
    let body = if introducer == Introducer::Csi {
        rest
    } else if eight_bit {
        // An OSC reply ends with the terminator the query used, so an 8-bit
        // OSC reply may end in BEL as well as 0x9C.
        rest.strip_suffix(&[0x9c])
            .or_else(|| {
                (introducer == Introducer::Osc)
                    .then(|| rest.strip_suffix(&[0x07]))
                    .flatten()
            })
            .ok_or(ReplyViolation::Unterminated)?
    } else if let Some(body) = rest.strip_suffix(b"\x1b\\") {
        body
    } else if introducer == Introducer::Osc {
        rest.strip_suffix(&[0x07])
            .ok_or(ReplyViolation::Unterminated)?
    } else {
        return Err(ReplyViolation::Unterminated);
    };
    Ok((start, body))
}

/// Check that the OSC reply `reply` ends with `expected`: BEL for
/// [`OscTerminator::Bel`], and either string terminator (`ESC \` or the C1
/// byte `0x9C`, never BEL) for [`OscTerminator::St`].
///
/// This is the query-aware half of the terminator rule: [`check_reply_bytes`]
/// accepts either terminator on any OSC reply because it cannot know the
/// query. Use this where the expected terminator is known: a reply the
/// emulator was handed a terminator for, or a report that always ends with ST.
///
/// # Errors
/// [`ReplyViolation::Unframed`] when `reply` is not an OSC sequence, the
/// framing violation [`check_reply_bytes`] finds, or
/// [`ReplyViolation::WrongTerminator`].
pub fn check_osc_reply_terminator(
    reply: &[u8],
    expected: OscTerminator,
) -> Result<(), ReplyViolation> {
    if !(reply.starts_with(b"\x1b]") || reply.starts_with(&[0x9d])) {
        return Err(ReplyViolation::Unframed);
    }
    check_reply_bytes(reply)?;
    let ends_with_bel = reply.last() == Some(&0x07);
    match (expected, ends_with_bel) {
        (OscTerminator::Bel, true) | (OscTerminator::St, false) => Ok(()),
        (OscTerminator::Bel, false) | (OscTerminator::St, true) => {
            Err(ReplyViolation::WrongTerminator)
        }
    }
}

/// Whether a BEL byte has been fed to the emulator so far in a run.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BelFed {
    /// No BEL has been fed since the run began.
    #[default]
    Not,
    /// A BEL was fed, in this chunk or an earlier one.
    Yes,
}

impl BelFed {
    /// The state after `chunk` is fed: [`BelFed::Yes`] once any chunk held a
    /// BEL, and it stays so.
    #[must_use]
    pub fn after(self, chunk: &[u8]) -> Self {
        if self == Self::Yes || chunk.contains(&0x07) {
            Self::Yes
        } else {
            Self::Not
        }
    }
}

/// Check that an OSC reply does not end with BEL unless a BEL has been fed.
///
/// A reply to an OSC query ends with the query's terminator, so a BEL-ended
/// reply needs a BEL somewhere in the input. The rule counts every chunk since
/// the run began, not just the chunk that produced the reply, because the
/// reply can be written well after its BEL arrived: inside `DCS tmux;` the BEL
/// is body and the wrapped query is answered when the DCS ends, which may be a
/// later chunk, and input held back behind a partly applied file-transfer
/// packet is parsed later too. With no BEL fed at any point, a BEL-ended OSC
/// reply cannot be a copy of a query's terminator, so the rule has no false
/// positive; it only goes quiet once the input has held a BEL. This is
/// deliberately not a count: one query (such as `OSC 4` with several indices)
/// writes several replies. Replies that are not OSC are not looked at.
///
/// # Errors
/// [`ReplyViolation::WrongTerminator`] when the reply ends with BEL and `bel`
/// is [`BelFed::Not`].
pub fn check_unrequested_bel(bel: BelFed, reply: &[u8]) -> Result<(), ReplyViolation> {
    let is_osc = reply.starts_with(b"\x1b]") || reply.starts_with(&[0x9d]);
    if is_osc && reply.last() == Some(&0x07) && bel == BelFed::Not {
        return Err(ReplyViolation::WrongTerminator);
    }
    Ok(())
}

/// Check the bytes of one reply the emulator wrote back to the application.
///
/// The reply must be one well-framed sequence (see [`reply_body`]); ESC and
/// BEL may appear only as that framing. The body holds no C0 control and no
/// DEL, and is valid UTF-8, so every byte in `0x80..=0x9F` inside it is a
/// continuation byte and never a C1 control. A `DCS tmux;` envelope is
/// rejected. 8-bit C1 bytes are accepted as the introducer and the terminator
/// only. A CSI body (7- or 8-bit introducer) must also have the ECMA-48
/// shape: zero or more parameter bytes `0x30..=0x3F`, zero or more
/// intermediate bytes `0x20..=0x2F`, then exactly one final byte
/// `0x40..=0x7E`, which is the last byte of the reply; a bare introducer,
/// an unfinished parameter run, a parameter byte after an intermediate and
/// text after the final byte are [`ReplyViolation::MalformedCsi`].
///
/// # Errors
/// Returns the first violation found.
pub fn check_reply_bytes(reply: &[u8]) -> Result<(), ReplyViolation> {
    let (start, body) = reply_body(reply)?;
    if reply.starts_with(b"\x1bP") && body.starts_with(b"tmux;") {
        return Err(ReplyViolation::TmuxFraming);
    }
    if reply.starts_with(&[0x90]) && body.starts_with(b"tmux;") {
        return Err(ReplyViolation::TmuxFraming);
    }
    for (index, &byte) in body.iter().enumerate() {
        if byte < 0x20 || byte == 0x7f {
            return Err(ReplyViolation::ForbiddenByte {
                offset: start + index,
                byte,
            });
        }
    }
    std::str::from_utf8(body).map_err(|_| ReplyViolation::NotUtf8)?;
    if reply.starts_with(b"\x1b[") || reply.starts_with(&[0x9b]) {
        check_csi_shape(start, body)?;
    }
    Ok(())
}

/// Check that a CSI body is parameter bytes, then intermediates, then one
/// final byte that ends it. `start` is the index of the body in the reply.
fn check_csi_shape(start: usize, body: &[u8]) -> Result<(), ReplyViolation> {
    let malformed = |index: usize| ReplyViolation::MalformedCsi {
        offset: start + index,
    };
    let mut in_intermediates = false;
    for (index, &byte) in body.iter().enumerate() {
        match byte {
            0x30..=0x3f if !in_intermediates => {}
            0x20..=0x2f => in_intermediates = true,
            0x40..=0x7e => {
                return if index + 1 == body.len() {
                    Ok(())
                } else {
                    Err(malformed(index + 1))
                };
            }
            _ => return Err(malformed(index)),
        }
    }
    Err(malformed(body.len()))
}

/// [`check_reply_bytes`], and the body holds no Unicode control character.
///
/// For replies that echo text a producer filtered (a title, a selection name,
/// an identifier), where a C1 code point (`U+0080..=U+009F`) that survived
/// would be a bug.
///
/// # Errors
/// Returns the first violation found.
pub fn check_reply_text(reply: &[u8]) -> Result<(), ReplyViolation> {
    check_reply_bytes(reply)?;
    let (_, body) = reply_body(reply)?;
    let text = std::str::from_utf8(body).map_err(|_| ReplyViolation::NotUtf8)?;
    text.chars()
        .find(|ch| ch.is_control())
        .map_or(Ok(()), |ch| Err(ReplyViolation::ControlCharacter { ch }))
}

/// The grid size, in cells, that a **legacy** input's header bytes select.
///
/// This is the mapping `terminal_state` used before the size tables, `1 + byte
/// % 300` columns and `1 + byte % 120` rows. Only reproducers committed under
/// it decode with it.
#[must_use]
pub fn legacy_grid_size(cols_byte: u8, rows_byte: u8) -> (usize, usize) {
    (
        1 + usize::from(cols_byte) % 300,
        1 + usize::from(rows_byte) % 120,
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
    use super::{
        COLUMN_SIZES, ROW_SIZES, ReplyViolation, check_reply_bytes, check_reply_text, grid_size,
        legacy_grid_size, snapshot_spacing, split_chunks,
    };

    #[test]
    fn replies_of_every_framing_are_accepted() {
        let accepted: [&[u8]; 14] = [
            b"",
            b"\x1b[?65;1;4;17;18;22c",
            b"\x1b[0n",
            b"\x1b]11;rgb:0000/0000/0000\x1b\\",
            b"\x1b]99;i=1:p=?;a=focus\x07",
            b"\x1bP1+r5443=787465726d\x1b\\",
            b"\x1bP>|XTerm(Freminal 1)\x1b\\",
            b"\x1b_Gi=1;OK\x1b\\",
            b"\x1b/Z",
            // 8-bit framing: C1 introducer and terminator.
            b"\x9b0n",
            b"\x9d11;rgb:00/00/00\x9c",
            b"\x90>|XTerm(Freminal 1)\x9c",
            b"\x9fGi=1;OK\x9c",
            // UTF-8 text, whose continuation bytes sit in 0x80..=0x9F (U+2010
            // ends in 0x90, U+205C in 0x9C), in both framings.
            "\u{1b}]l\u{2010} r\u{e9}sum\u{e9} \u{4e2d}\u{205c}\u{1b}\\".as_bytes(),
        ];
        for reply in accepted {
            assert_eq!(check_reply_bytes(reply), Ok(()), "{reply:?}");
        }
        assert_eq!(check_reply_bytes(b"\x9dl\xe2\x81\x9c\x9c"), Ok(()));
    }

    #[test]
    fn a_reply_must_end_with_the_terminator_it_is_expected_to() {
        use super::check_osc_reply_terminator;
        use freminal_common::buffer_states::osc_terminator::OscTerminator::{Bel, St};

        for ok in [
            (&b"\x1b]11;rgb:00/00/00\x07"[..], Bel),
            (b"\x9d11;rgb:00/00/00\x07", Bel),
            (b"\x1b]11;rgb:00/00/00\x1b\\", St),
            (b"\x9d11;rgb:00/00/00\x9c", St),
        ] {
            assert_eq!(check_osc_reply_terminator(ok.0, ok.1), Ok(()), "{ok:?}");
        }
        // A BEL reply where ST was expected, as for a title report.
        assert_eq!(
            check_osc_reply_terminator(b"\x1b]lhello\x07", St),
            Err(ReplyViolation::WrongTerminator)
        );
        assert_eq!(
            check_osc_reply_terminator(b"\x9dlhello\x07", St),
            Err(ReplyViolation::WrongTerminator)
        );
        // An ST reply where BEL was expected.
        assert_eq!(
            check_osc_reply_terminator(b"\x1b]52;c;\x1b\\", Bel),
            Err(ReplyViolation::WrongTerminator)
        );
        assert_eq!(
            check_osc_reply_terminator(b"\x9d52;c;\x9c", Bel),
            Err(ReplyViolation::WrongTerminator)
        );
        // Not an OSC reply, and a framing violation, are reported as such.
        assert_eq!(
            check_osc_reply_terminator(b"\x1b[0n", St),
            Err(ReplyViolation::Unframed)
        );
        assert_eq!(
            check_osc_reply_terminator(b"\x1b]11;x", St),
            Err(ReplyViolation::Unterminated)
        );
    }

    #[test]
    fn a_bel_osc_reply_needs_a_bel_to_have_been_fed() {
        use super::{BelFed, check_unrequested_bel};

        let bel_reply = b"\x1b]11;rgb:00/00/00\x07";
        let st_reply = b"\x1b]11;rgb:00/00/00\x1b\\";
        let st_only = BelFed::Not.after(b"\x1b]11;?\x1b\\");
        // No BEL was fed, so a BEL-terminated OSC reply is invented.
        assert_eq!(st_only, BelFed::Not);
        assert_eq!(
            check_unrequested_bel(st_only, bel_reply),
            Err(ReplyViolation::WrongTerminator)
        );
        assert_eq!(
            check_unrequested_bel(st_only, b"\x9d11;rgb:00/00/00\x07"),
            Err(ReplyViolation::WrongTerminator)
        );
        // A BEL in the read allows it, and several replies are not counted.
        let with_bel = BelFed::Not.after(b"\x1b]11;?\x07");
        assert_eq!(check_unrequested_bel(with_bel, bel_reply), Ok(()));
        assert_eq!(check_unrequested_bel(with_bel, bel_reply), Ok(()));
        // ST replies and non-OSC replies are not looked at.
        assert_eq!(check_unrequested_bel(st_only, st_reply), Ok(()));
        assert_eq!(check_unrequested_bel(BelFed::Not, b"\x1b[0n"), Ok(()));
    }

    #[test]
    fn a_bel_in_an_earlier_chunk_still_licenses_a_later_bel_reply() {
        use super::{BelFed, check_unrequested_bel};

        // `DCS tmux; ESC ESC ] 11 ; ? BEL` then `ESC \`: the reply is written
        // while the second chunk is handled, which holds no BEL.
        let first = BelFed::Not.after(b"\x1bPtmux;\x1b\x1b]11;?\x07");
        let second = first.after(b"\x1b\\");
        assert_eq!(second, BelFed::Yes, "the flag is not cleared by a chunk");
        assert_eq!(
            check_unrequested_bel(second, b"\x1b]11;rgb:00/00/00\x07"),
            Ok(())
        );
        // A run that never held a BEL is still checked in every chunk.
        let never = BelFed::Not.after(b"abc").after(b"\x1b\\");
        assert_eq!(
            check_unrequested_bel(never, b"\x1b]11;rgb:00/00/00\x07"),
            Err(ReplyViolation::WrongTerminator)
        );
    }

    #[test]
    fn an_osc_reply_may_end_in_bel_in_either_framing_but_other_strings_may_not() {
        // The reply to an OSC query ends with the query's terminator.
        assert_eq!(check_reply_bytes(b"\x1b]11;rgb:00/00/00\x07"), Ok(()));
        assert_eq!(check_reply_bytes(b"\x9d11;rgb:00/00/00\x07"), Ok(()));
        assert_eq!(
            check_reply_bytes(b"\x90>|XTerm\x07"),
            Err(ReplyViolation::Unterminated)
        );
        assert_eq!(
            check_reply_bytes(b"\x9fGi=1;OK\x07"),
            Err(ReplyViolation::Unterminated)
        );
    }

    #[test]
    fn every_forbidden_control_byte_in_a_body_is_rejected_with_its_offset() {
        // ESC and BEL are rejected too: they may only be the framing.
        for byte in (0u8..0x20).chain([0x7f]) {
            let reply = [0x1b, b'[', b'a', byte, b'c'];
            assert_eq!(
                check_reply_bytes(&reply),
                Err(ReplyViolation::ForbiddenByte { offset: 3, byte }),
                "{byte:#04x}"
            );
        }
    }

    #[test]
    fn an_esc_or_bel_in_the_middle_of_a_string_body_is_rejected() {
        assert_eq!(
            check_reply_bytes(b"\x1b]l a\x1bb\x1b\\"),
            Err(ReplyViolation::ForbiddenByte {
                offset: 5,
                byte: 0x1b
            })
        );
        assert_eq!(
            check_reply_bytes(b"\x1b]l a\x07b\x1b\\"),
            Err(ReplyViolation::ForbiddenByte {
                offset: 5,
                byte: 0x07
            })
        );
        // Two sequences in one reply are not a reply: the first ST is a
        // mid-body ESC.
        assert!(matches!(
            check_reply_bytes(b"\x1b]l a\x1b\\\x1b]l b\x1b\\"),
            Err(ReplyViolation::ForbiddenByte { .. })
        ));
        assert!(matches!(
            check_reply_bytes(b"\x1b[0n\x1b[0n"),
            Err(ReplyViolation::ForbiddenByte { .. })
        ));
    }

    #[test]
    fn cr_lf_nul_and_del_are_named_cases_of_the_rule() {
        for byte in [b'\r', b'\n', 0, 0x7f] {
            assert!(matches!(
                check_reply_bytes(&[0x1b, b'[', b'0', byte, b'n']),
                Err(ReplyViolation::ForbiddenByte { offset: 3, .. })
            ));
        }
    }

    #[test]
    fn the_first_violation_wins() {
        assert_eq!(
            check_reply_bytes(b"\x1b[\x01\x7f"),
            Err(ReplyViolation::ForbiddenByte { offset: 2, byte: 1 })
        );
    }

    #[test]
    fn unframed_unterminated_and_mismatched_replies_are_rejected() {
        for reply in [&b"hello"[..], b"\x1b", b"\x1bZ", b"\x9c", b"0n"] {
            assert_eq!(
                check_reply_bytes(reply),
                Err(ReplyViolation::Unframed),
                "{reply:?}"
            );
        }
        for reply in [
            &b"\x1b]11;x"[..],
            b"\x1bP1+r",
            b"\x1b_Gi=1;OK",
            // BEL ends only an OSC, and a 7-bit string needs a 7-bit ST.
            b"\x1bPx\x07",
            b"\x1b]x\x9c",
            b"\x9d11;x\x1b\\",
        ] {
            assert_eq!(
                check_reply_bytes(reply),
                Err(ReplyViolation::Unterminated),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn a_body_that_is_not_utf8_is_rejected() {
        assert_eq!(
            check_reply_bytes(b"\x1b]l \x80\x1b\\"),
            Err(ReplyViolation::NotUtf8)
        );
        assert_eq!(
            check_reply_bytes(b"\x9b\x9bn"),
            Err(ReplyViolation::NotUtf8)
        );
    }

    #[test]
    fn tmux_passthrough_framing_is_rejected_for_dcs_only() {
        assert_eq!(
            check_reply_bytes(b"\x1bPtmux;\x1b\x1b[0n\x1b\\"),
            Err(ReplyViolation::TmuxFraming)
        );
        assert_eq!(
            check_reply_bytes(b"\x90tmux;x\x9c"),
            Err(ReplyViolation::TmuxFraming)
        );
        // The word `tmux` as text, or in another string, is fine.
        assert_eq!(check_reply_bytes(b"\x1b]l tmux; \x1b\\"), Ok(()));
        assert_eq!(check_reply_bytes(b"\x1bPtmux\x1b\\"), Ok(()));
    }

    #[test]
    fn the_text_check_also_rejects_a_unicode_control_character() {
        let c1 = "\u{1b}]l a\u{85}b\u{1b}\\".as_bytes();
        assert_eq!(check_reply_bytes(c1), Ok(()));
        assert_eq!(
            check_reply_text(c1),
            Err(ReplyViolation::ControlCharacter { ch: '\u{85}' })
        );
        assert_eq!(
            check_reply_text("\u{1b}]l r\u{e9}sum\u{e9}\u{1b}\\".as_bytes()),
            Ok(())
        );
        assert_eq!(check_reply_text(b"\x1b[0n"), Ok(()));
        assert_eq!(
            check_reply_text(b"\x1b[\x01"),
            check_reply_bytes(b"\x1b[\x01")
        );
    }

    #[test]
    fn real_csi_replies_of_both_framings_are_accepted() {
        let accepted: [&[u8]; 9] = [
            b"\x1b[?1;2c",
            b"\x1b[?1;2$y",
            b"\x1b[8;24;80t",
            b"\x1b[?31u",
            b"\x1b[>65;0;0c",
            b"\x1b[24;80R",
            // A final byte straight after the introducer, and an intermediate
            // with no parameters.
            b"\x1b[c",
            b"\x1b[$y",
            // The 8-bit introducer.
            b"\x9b?1;2$y",
        ];
        for reply in accepted {
            assert_eq!(check_reply_bytes(reply), Ok(()), "{reply:?}");
            assert_eq!(check_reply_text(reply), Ok(()), "{reply:?}");
        }
        assert_eq!(check_reply_bytes(b"\x9b0n"), Ok(()));
    }

    #[test]
    fn a_csi_with_no_final_byte_is_rejected_at_the_end_of_the_reply() {
        for (reply, offset) in [
            (&b"\x1b["[..], 2),
            (b"\x1b[1;2", 5),
            (b"\x1b[?1;2$", 7),
            (b"\x9b", 1),
            (b"\x9b1;2", 4),
        ] {
            assert_eq!(
                check_reply_bytes(reply),
                Err(ReplyViolation::MalformedCsi { offset }),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn text_after_the_final_byte_of_a_csi_is_rejected_at_its_first_byte() {
        for (reply, offset) in [
            (&b"\x1b[1c trailing"[..], 4),
            (b"\x1b[0nn", 4),
            (b"\x9b0n ", 3),
            // Two finals: the first ends the sequence.
            (b"\x1b[0nc", 4),
        ] {
            assert_eq!(
                check_reply_bytes(reply),
                Err(ReplyViolation::MalformedCsi { offset }),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn a_parameter_byte_after_an_intermediate_in_a_csi_is_rejected() {
        for (reply, offset) in [
            // `$` is an intermediate; `1` after it is a parameter byte again.
            (&b"\x1b[$1y"[..], 3),
            (b"\x1b[?1$2y", 5),
            (b"\x9b$1y", 2),
            // A minus sign is an intermediate, not part of a number.
            (b"\x1b[3;-5;10t", 5),
        ] {
            assert_eq!(
                check_reply_bytes(reply),
                Err(ReplyViolation::MalformedCsi { offset }),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn a_non_ascii_byte_in_a_csi_is_rejected() {
        // Valid UTF-8, so only the CSI shape rule catches it.
        assert_eq!(
            check_reply_bytes("\u{1b}[\u{e9}c".as_bytes()),
            Err(ReplyViolation::MalformedCsi { offset: 2 })
        );
    }

    #[test]
    fn the_csi_shape_rule_does_not_apply_to_string_replies() {
        for reply in [
            &b"\x1b]11;rgb:00/00/00\x1b\\"[..],
            b"\x1bP>|XTerm 1\x1b\\",
            b"\x1b_Gi=1;OK\x1b\\",
            b"\x9d11;x\x9c",
        ] {
            assert_eq!(check_reply_bytes(reply), Ok(()), "{reply:?}");
        }
    }

    #[test]
    fn a_control_byte_in_a_csi_is_still_a_forbidden_byte_first() {
        assert_eq!(
            check_reply_bytes(b"\x1b[0\rn"),
            Err(ReplyViolation::ForbiddenByte {
                offset: 3,
                byte: b'\r'
            })
        );
    }

    #[test]
    fn legacy_grid_size_is_the_pre_table_mapping() {
        assert_eq!(legacy_grid_size(0, 0), (1, 1));
        assert_eq!(legacy_grid_size(0x4f, 0x17), (80, 24));
        assert_eq!(legacy_grid_size(255, 255), (256, 16));
        assert_eq!(legacy_grid_size(0x0a, 0x06), (11, 7));
    }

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
