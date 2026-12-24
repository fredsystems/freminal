//! The input decoding of the `string_caps` target: a short spec expanded into
//! the bytes the target feeds the emulator.
//!
//! It lives here, and not in the target binary, so the unit tests that pin
//! what each committed seed means decode with the very code the target runs.
//! [`Spec::decode`] turns the raw input into a [`Spec`]; the target feeds the
//! opener, then [`Spec::takes`] pieces cut from [`Spec::piece`], then the
//! terminator.

use freminal_terminal_emulator::ansi_components::apc::MAX_APC_BYTES;
use freminal_terminal_emulator::ansi_components::csi::MAX_CSI_BYTES;
use freminal_terminal_emulator::ansi_components::dcs::MAX_DCS_BYTES;
use freminal_terminal_emulator::ansi_components::osc::{
    MAX_OSC_BYTES, MAX_OSC_CLIPBOARD_BYTES, MAX_OSC_COLOR_CONTROL_BYTES,
    MAX_OSC_FILE_TRANSFER_BYTES, MAX_OSC_KITTY_CLIPBOARD_BYTES, MAX_OSC_LARGE_BYTES,
    MAX_OSC_TEXT_SIZING_BYTES,
};

/// Bytes fed to the emulator per call, and the size of the one piece built.
pub const PIECE_LEN: usize = 64 * 1024;

/// The most body bytes fed for an introducer whose cap is far above the rest.
///
/// That is the two 64 MiB caps. Parsing is linear, but in the instrumented
/// fuzz build a byte costs on the order of 20,000 instructions through the
/// emulator (about 20 G for 1 MiB of ESC-dense body, a few seconds), so a
/// 64 MiB feed would run far past the per-input timeout.
pub const LARGE_CAP_FED: usize = 1024 * 1024;

/// A body length at or above this value of the length field lands near the cap.
pub const NEAR_CAP_FROM: u16 = 0x8000;

/// How far either side of the cap a near-cap length may fall, in bytes.
pub const NEAR_CAP_SPAN: usize = 16;

/// What opens a string and which cap bounds it.
#[derive(Debug)]
pub struct Kind {
    /// The bytes that open the string, counted in the body length.
    pub open: &'static [u8],
    /// The cap on the accumulated body, in bytes.
    pub cap: usize,
}

/// The introducers a spec can pick.
pub const KINDS: [Kind; 14] = [
    Kind {
        open: b"\x1b_G",
        cap: MAX_APC_BYTES,
    },
    Kind {
        open: b"\x1b_X",
        cap: MAX_APC_BYTES,
    },
    Kind {
        open: b"\x1b]2;",
        cap: MAX_OSC_BYTES,
    },
    Kind {
        open: b"\x1b]52;c;",
        cap: MAX_OSC_CLIPBOARD_BYTES,
    },
    Kind {
        open: b"\x1b]1337;File=inline=1:",
        cap: MAX_OSC_LARGE_BYTES,
    },
    Kind {
        open: b"\x1bPq",
        cap: MAX_DCS_BYTES,
    },
    Kind {
        open: b"\x1bPtmux;",
        cap: MAX_DCS_BYTES,
    },
    Kind {
        open: b"\x1bP1;1|",
        cap: MAX_DCS_BYTES,
    },
    Kind {
        open: b"\x1b[",
        cap: MAX_CSI_BYTES,
    },
    Kind {
        open: b"\x1b]0;",
        cap: MAX_OSC_BYTES,
    },
    Kind {
        open: b"\x1b]66;s=2;",
        cap: MAX_OSC_TEXT_SIZING_BYTES,
    },
    Kind {
        open: b"\x1b]5113;",
        cap: MAX_OSC_FILE_TRANSFER_BYTES,
    },
    Kind {
        open: b"\x1b]5522;",
        cap: MAX_OSC_KITTY_CLIPBOARD_BYTES,
    },
    Kind {
        open: b"\x1b]21;",
        cap: MAX_OSC_COLOR_CONTROL_BYTES,
    },
];

/// The introducer family of a string, which decides what BEL does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StringFamily {
    /// An OSC string, which BEL terminates.
    Osc,
    /// Any other string (DCS, APC, PM, SOS), which only `ESC \` terminates.
    Other,
}

/// How the string ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminator {
    /// Nothing: the string stays open.
    None,
    /// `ESC \`.
    St,
    /// BEL for an OSC, `ESC \` for everything else.
    Bel,
    /// CAN, which aborts the string.
    Can,
}

impl Terminator {
    #[must_use]
    pub const fn from_byte(byte: u8) -> Self {
        match byte % 4 {
            0 => Self::None,
            1 => Self::St,
            2 => Self::Bel,
            _ => Self::Can,
        }
    }

    /// The bytes to feed, given the string's introducer family.
    #[must_use]
    pub const fn bytes(self, family: StringFamily) -> &'static [u8] {
        match self {
            Self::None => b"",
            Self::Bel if matches!(family, StringFamily::Osc) => b"\x07",
            Self::St | Self::Bel => b"\x1b\\",
            Self::Can => b"\x18",
        }
    }

    /// Whether the string is closed normally, so the parser must be idle.
    #[must_use]
    pub const fn closes(self) -> bool {
        matches!(self, Self::St | Self::Bel)
    }
}

/// The body length (opener included) a length field selects for `cap`.
///
/// Below `NEAR_CAP_FROM` the length is `cap * field / NEAR_CAP_FROM`, so the
/// field spreads it evenly from nothing up to just under the cap. The product
/// is formed before the division, otherwise a cap smaller than `NEAR_CAP_FROM`
/// (the 16 KiB and 4 KiB OSC caps) would round the factor to zero and every
/// such field would feed only the opener. A field at or above `NEAR_CAP_FROM`
/// lands within `NEAR_CAP_SPAN` bytes either side of the cap.
#[must_use]
pub fn body_len(field: u16, cap: usize) -> usize {
    if field < NEAR_CAP_FROM {
        cap.saturating_mul(usize::from(field)) / usize::from(NEAR_CAP_FROM)
    } else {
        let offset = usize::from(field - NEAR_CAP_FROM) % (2 * NEAR_CAP_SPAN + 1);
        (cap + offset).saturating_sub(NEAR_CAP_SPAN)
    }
}

/// A decoded `string_caps` input.
#[derive(Debug, Clone, Copy)]
pub struct Spec<'a> {
    /// The index into [`KINDS`] of the introducer.
    pub kind_index: usize,
    /// The introducer and its cap.
    pub kind: &'static Kind,
    /// How the string ends.
    pub terminator: Terminator,
    /// The body length to feed, the opener included.
    pub wanted: usize,
    /// The block the body repeats; `A` when the input gave none.
    pub block: &'a [u8],
}

impl<'a> Spec<'a> {
    /// Decode a raw input: byte 0 the introducer, byte 1 the terminator, bytes
    /// 2 and 3 the length field, byte 4 the block length, the rest the block.
    ///
    /// `None` for an input shorter than five bytes.
    #[must_use]
    pub fn decode(data: &'a [u8]) -> Option<Self> {
        let [kind, terminator, len_lo, len_hi, block_len, rest @ ..] = data else {
            return None;
        };
        let kind_index = usize::from(*kind) % KINDS.len();
        let kind = KINDS.get(kind_index)?;
        let terminator = Terminator::from_byte(*terminator);
        let fed_cap = if kind.cap > MAX_OSC_CLIPBOARD_BYTES {
            LARGE_CAP_FED
        } else {
            kind.cap
        };
        let wanted = body_len(u16::from_le_bytes([*len_lo, *len_hi]), fed_cap);
        let block_len = 1 + usize::from(*block_len) % 64;
        let block: &[u8] = rest.get(..block_len).unwrap_or(rest);
        let block: &[u8] = if block.is_empty() { b"A" } else { block };
        Some(Self {
            kind_index,
            kind,
            terminator,
            wanted,
            block,
        })
    }

    /// Whether the introducer is an OSC.
    #[must_use]
    pub fn is_osc(&self) -> bool {
        self.kind.open.starts_with(b"\x1b]")
    }

    /// The bytes that end the string.
    #[must_use]
    pub fn terminator_bytes(&self) -> &'static [u8] {
        let family = if self.is_osc() {
            StringFamily::Osc
        } else {
            StringFamily::Other
        };
        self.terminator.bytes(family)
    }

    /// One piece: the block repeated to [`PIECE_LEN`] bytes. Feeding the
    /// first `take` bytes of it for each `take` of [`Self::takes`] feeds the
    /// body.
    #[must_use]
    pub fn piece(&self) -> Vec<u8> {
        self.block.iter().copied().cycle().take(PIECE_LEN).collect()
    }

    /// The sizes of the pieces that follow the opener, in order: [`PIECE_LEN`]
    /// each and a shorter last one, summing to the body length less the
    /// opener.
    pub fn takes(&self) -> impl Iterator<Item = usize> + use<> {
        let mut remaining = self.wanted.saturating_sub(self.kind.open.len());
        std::iter::from_fn(move || {
            if remaining == 0 {
                return None;
            }
            let take = remaining.min(PIECE_LEN);
            remaining -= take;
            Some(take)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{KINDS, Spec, Terminator};
    use crate::corpus_files::{entries, read};
    use std::path::Path;

    /// File name, kind index, body length, terminator, its bytes, block.
    type Pinned = (
        &'static str,
        usize,
        usize,
        Terminator,
        &'static [u8],
        &'static [u8],
    );

    /// What each committed input decodes to: file name, kind index, body
    /// length (opener included), terminator, terminator bytes, block. Recorded
    /// from the target before its decoding moved into this module, so a change
    /// to what any seed or regression feeds fails here.
    const PINNED: &[Pinned] = &[
        (
            "apc_kitty_at_cap",
            0,
            1_048_576,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x41, 0x41, 0x41, 0x41],
        ),
        (
            "apc_kitty_half_then_cancel",
            0,
            524_288,
            Terminator::Can,
            &[0x18],
            &[0x41, 0x41, 0x41, 0x41],
        ),
        (
            "apc_kitty_just_over_cap",
            0,
            1_048_592,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x41, 0x41, 0x41, 0x41],
        ),
        (
            "apc_kitty_just_under_cap",
            0,
            1_048_560,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x41, 0x41, 0x41, 0x41],
        ),
        (
            "apc_other_over_cap_left_open",
            1,
            1_048_592,
            Terminator::None,
            &[],
            &[0x78],
        ),
        (
            "csi_params_at_cap",
            8,
            65_536,
            Terminator::Can,
            &[0x18],
            &[0x31, 0x3b],
        ),
        (
            "csi_params_just_under_cap",
            8,
            65_520,
            Terminator::Can,
            &[0x18],
            &[0x31, 0x3b],
        ),
        (
            "csi_params_over_cap_then_final",
            8,
            65_552,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x31, 0x3b],
        ),
        (
            "csi_params_with_finals",
            8,
            32_768,
            Terminator::St,
            &[0x1b, 0x5c],
            &[
                0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3b,
            ],
        ),
        (
            "dcs_other_left_open",
            7,
            524_288,
            Terminator::None,
            &[],
            &[0x78],
        ),
        (
            "dcs_sixel_spread",
            5,
            262_144,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x7e],
        ),
        (
            "dcs_tmux_doubled_esc",
            6,
            131_072,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x1b, 0x1b, 0x5b, 0x31, 0x6d],
        ),
        (
            "dcs_tmux_spread",
            6,
            262_144,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x78],
        ),
        (
            "osc1337_file_spread",
            4,
            524_288,
            Terminator::Bel,
            &[0x07],
            &[0x41, 0x41, 0x41, 0x41],
        ),
        (
            "osc21_at_cap",
            13,
            16_386,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x41],
        ),
        (
            "osc21_just_over_cap",
            13,
            16_387,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x41],
        ),
        (
            "osc21_just_under_cap_bel",
            13,
            16_385,
            Terminator::Bel,
            &[0x07],
            &[0x41],
        ),
        (
            "osc21_over_cap_left_open",
            13,
            16_400,
            Terminator::None,
            &[],
            &[0x41],
        ),
        (
            "osc21_spread",
            13,
            8192,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x41],
        ),
        (
            "osc21_transparent_query_bel",
            13,
            2048,
            Terminator::Bel,
            &[0x07],
            b"transparent_background_color2=?;transparent_background_color9=?;",
        ),
        (
            "osc21_transparent_set_spread",
            13,
            4096,
            Terminator::St,
            &[0x1b, 0x5c],
            b"transparent_background_color1=red@0.5;",
        ),
        (
            "osc5113_at_cap",
            11,
            16_386,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x41],
        ),
        (
            "osc5113_just_over_cap",
            11,
            16_387,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x41],
        ),
        (
            "osc5113_just_under_cap_bel",
            11,
            16_385,
            Terminator::Bel,
            &[0x07],
            &[0x41],
        ),
        (
            "osc5113_over_cap_left_open",
            11,
            16_400,
            Terminator::None,
            &[],
            &[0x41],
        ),
        (
            "osc5113_spread",
            11,
            8192,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x41],
        ),
        (
            "osc52_at_cap",
            3,
            1_398_360,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x51, 0x55, 0x46, 0x42],
        ),
        (
            "osc52_base64_within_cap",
            3,
            1_223_565,
            Terminator::Bel,
            &[0x07],
            &[0x51, 0x55, 0x46, 0x42],
        ),
        (
            "osc52_decoded_just_over_write_cap",
            3,
            1_398_359,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x51, 0x55, 0x46, 0x42],
        ),
        (
            "osc52_decoded_just_under_write_cap",
            3,
            1_398_103,
            Terminator::Bel,
            &[0x07],
            &[0x51, 0x55, 0x46, 0x42],
        ),
        (
            "osc52_over_cap",
            3,
            1_398_376,
            Terminator::Bel,
            &[0x07],
            &[0x51, 0x55, 0x46, 0x42],
        ),
        (
            "osc5522_at_cap",
            12,
            65_538,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x41],
        ),
        (
            "osc5522_just_over_cap",
            12,
            65_539,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x41],
        ),
        (
            "osc5522_just_under_cap_bel",
            12,
            65_537,
            Terminator::Bel,
            &[0x07],
            &[0x41],
        ),
        (
            "osc5522_over_cap_left_open",
            12,
            65_552,
            Terminator::None,
            &[],
            &[0x41],
        ),
        (
            "osc5522_spread",
            12,
            32_768,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x41],
        ),
        (
            "osc_icon_title_spread",
            9,
            262_144,
            Terminator::Bel,
            &[0x07],
            &[0x74, 0x69, 0x74, 0x6c, 0x65, 0x20],
        ),
        (
            "osc_title_at_cap_bel",
            2,
            1_048_576,
            Terminator::Bel,
            &[0x07],
            &[0x61, 0x62],
        ),
        (
            "osc_title_block_opens_csi_then_bel",
            2,
            32,
            Terminator::Bel,
            &[0x07],
            &[0x1b, 0x5b, 0x31, 0x32],
        ),
        (
            "osc_title_over_cap_st",
            2,
            1_048_592,
            Terminator::St,
            &[0x1b, 0x5c],
            &[0x61, 0x62],
        ),
        (
            "osc52-invalid-utf8-expands-past-write-cap",
            3,
            995_298,
            Terminator::Bel,
            &[0x07],
            &[0x32],
        ),
    ];

    fn committed_inputs() -> Vec<(String, Vec<u8>)> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        ["seeds/string_caps", "regressions/string_caps"]
            .iter()
            .flat_map(|dir| entries(&root.join(dir)))
            .filter(|entry| entry.file_name() != ".gitkeep")
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    read(&entry.path()),
                )
            })
            .collect()
    }

    #[test]
    fn every_committed_input_decodes_to_its_recorded_spec() {
        let inputs = committed_inputs();
        assert_eq!(inputs.len(), PINNED.len(), "a seed has no pinned entry");
        for (name, data) in &inputs {
            let Some(pinned) = PINNED.iter().find(|row| row.0 == name) else {
                panic!("{name} has no pinned entry");
            };
            let spec = Spec::decode(data).unwrap_or_else(|| panic!("{name} is too short"));
            assert_eq!(spec.kind_index, pinned.1, "{name}: kind");
            assert_eq!(spec.wanted, pinned.2, "{name}: body length");
            assert_eq!(spec.terminator, pinned.3, "{name}: terminator");
            assert_eq!(
                spec.terminator_bytes(),
                pinned.4,
                "{name}: terminator bytes"
            );
            assert_eq!(spec.block, pinned.5, "{name}: block");
        }
    }

    #[test]
    fn the_pieces_add_up_to_the_body_after_the_opener() {
        for (name, data) in committed_inputs() {
            let spec = Spec::decode(&data).unwrap_or_else(|| panic!("{name} is too short"));
            let fed: usize = spec.takes().sum();
            assert_eq!(
                fed,
                spec.wanted.saturating_sub(spec.kind.open.len()),
                "{name}"
            );
            assert_eq!(spec.piece().len(), super::PIECE_LEN, "{name}");
        }
    }

    #[test]
    fn inputs_shorter_than_the_header_do_not_decode() {
        assert!(Spec::decode(&[0, 0, 0, 0]).is_none());
        assert!(Spec::decode(&[]).is_none());
    }

    #[test]
    fn a_kind_byte_wraps_around_the_table() {
        let data = [u8::try_from(KINDS.len()).unwrap_or(0), 0, 0, 0, 0];
        assert_eq!(Spec::decode(&data).map(|spec| spec.kind_index), Some(0));
    }
}
