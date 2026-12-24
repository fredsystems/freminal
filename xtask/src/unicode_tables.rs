// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask unicode-tables`: regenerate the committed Unicode width and
//! variation tables (`freminal-common/src/buffer_states/unicode_cells/tables.rs`)
//! from the vendored Unicode data under `freminal-common/data/`.
//!
//! The generator is a pure function from the text of three data files to the
//! text of the generated module, which carries six tables ([`generate`]); the
//! file IO lives in [`unicode_tables`]. A drift test regenerates in memory and
//! asserts byte equality with the committed module, so the tables can never
//! silently fall out of step with the data.
//!
//! The width rules are the kitty text-sizing protocol's, applied literally in
//! this priority order (the first rule that matches decides):
//!
//! 1. regional indicators (`1F1E6..1F1FF`): width 2;
//! 2. East Asian Width `W` or `F`: width 2;
//! 3. the CJK ideograph ranges, unless East Asian Width is `A`: width 2;
//! 4. `Basic_Emoji` code points not followed by `FE0F`, the leading code point
//!    of `RGI_Emoji_Modifier_Sequence` / `RGI_Emoji_Tag_Sequence` entries and
//!    every code point of `RGI_Emoji_Flag_Sequence` entries: width 2;
//! 5. General Category `Mn`, `Mc`, `Me`, `Cf`, and the emoji modifiers (the
//!    second code point of `RGI_Emoji_Modifier_Sequence` entries): width 0;
//! 6. everything else: width 1.
//!
//! A sixth table, `LETTER_OR_NUMBER`, is not about width: it lists the code
//! points of General Category L or N, which a double-click counts as word
//! characters.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};

/// Highest Unicode code point.
const MAX_CODE_POINT: u32 = 0x0010_FFFF;

/// The Unicode version the vendored data files carry.
pub const UNICODE_VERSION: (u8, u8, u8) = (17, 0, 0);

/// Directory (relative to the workspace root) holding the vendored data files
/// of Unicode major version `major`.
///
/// Derived from [`UNICODE_VERSION`], so an upgrade changes the version in one
/// place.
fn data_dir(major: u8) -> String {
    format!("freminal-common/data/unicode-{major}")
}

/// The generated module (relative to the workspace root).
const OUTPUT_PATH: &str = "freminal-common/src/buffer_states/unicode_cells/tables.rs";

/// Regional indicator symbols (flag letters).
const REGIONAL_INDICATORS: (u32, u32) = (0x1F1E6, 0x1F1FF);

/// The CJK ideograph ranges that are width 2 unless East Asian Width is `A`.
const CJK_RANGES: [(u32, u32); 5] = [
    (0x3400, 0x4DBF),
    (0x4E00, 0x9FFF),
    (0xF900, 0xFAFF),
    (0x20000, 0x2FFFD),
    (0x30000, 0x3FFFD),
];

/// The variation selector that requests text presentation.
const VS16: u32 = 0xFE0F;

/// The text of the vendored data files the generator reads, and the Unicode
/// version they carry.
pub struct UnicodeInputs {
    /// `EastAsianWidth.txt`.
    pub east_asian_width: String,
    /// `DerivedGeneralCategory.txt`.
    pub general_category: String,
    /// `emoji-sequences.txt`.
    pub emoji_sequences: String,
    /// The Unicode version of the data, emitted into the generated module.
    pub version: (u8, u8, u8),
}

/// A sorted, non-overlapping, coalesced set of inclusive code point ranges.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ranges(Vec<(u32, u32)>);

impl Ranges {
    /// Build a set from ranges in any order, merging overlapping and adjacent ones.
    fn from_unsorted(mut ranges: Vec<(u32, u32)>) -> Self {
        ranges.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (lo, hi) in ranges {
            match merged.last_mut() {
                Some(last) if lo <= last.1.saturating_add(1) => last.1 = last.1.max(hi),
                _ => merged.push((lo, hi)),
            }
        }
        Self(merged)
    }

    /// The set containing exactly the listed ranges.
    fn of(ranges: &[(u32, u32)]) -> Self {
        Self::from_unsorted(ranges.to_vec())
    }

    /// Every code point in `self` or `other`.
    fn union(&self, other: &Self) -> Self {
        let mut all = self.0.clone();
        all.extend_from_slice(&other.0);
        Self::from_unsorted(all)
    }

    /// Every code point in `self` and not in `other`.
    fn minus(&self, other: &Self) -> Self {
        let mut out = Vec::new();
        let mut cuts = other.0.iter().peekable();
        for &(lo, hi) in &self.0 {
            let mut start = lo;
            let mut finished = false;
            while let Some(&&(cut_lo, cut_hi)) = cuts.peek() {
                if cut_hi < start {
                    cuts.next();
                    continue;
                }
                if cut_lo > hi {
                    break;
                }
                if cut_lo > start {
                    out.push((start, cut_lo - 1));
                }
                if cut_hi >= hi {
                    finished = true;
                    break;
                }
                start = cut_hi + 1;
                cuts.next();
            }
            if !finished {
                out.push((start, hi));
            }
        }
        Self(out)
    }

    /// The number of ranges.
    pub const fn range_count(&self) -> usize {
        self.0.len()
    }

    /// The number of code points.
    pub fn code_point_count(&self) -> u64 {
        self.0.iter().map(|&(lo, hi)| u64::from(hi - lo) + 1).sum()
    }

    /// The ranges, sorted and coalesced.
    pub fn as_slice(&self) -> &[(u32, u32)] {
        &self.0
    }

    /// Whether `cp` is in the set.
    #[cfg(test)]
    fn contains(&self, cp: u32) -> bool {
        self.0
            .binary_search_by(|&(lo, hi)| {
                if cp < lo {
                    std::cmp::Ordering::Greater
                } else if cp > hi {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .is_ok()
    }
}

/// The six tables the generated module carries.
#[derive(Debug, PartialEq, Eq)]
pub struct Tables {
    /// Code points of display width 0.
    pub width_zero: Ranges,
    /// Code points of display width 2.
    pub width_two: Ranges,
    /// Width-1 emoji bases that a following `FE0F` widens to 2.
    pub emoji_vs16_widens: Ranges,
    /// Width-2 emoji bases that a following `FE0E` narrows to 1.
    pub emoji_vs15_narrows: Ranges,
    /// Code points that are discarded rather than stored.
    pub invalid: Ranges,
    /// Code points of General Category L (letters) or N (numbers).
    pub letter_or_number: Ranges,
}

/// Parse one hexadecimal code point.
fn parse_code_point(text: &str) -> Result<u32> {
    let text = text.trim();
    let cp =
        u32::from_str_radix(text, 16).wrap_err_with(|| format!("invalid code point `{text}`"))?;
    if cp > MAX_CODE_POINT {
        bail!("code point `{text}` is beyond U+10FFFF");
    }
    Ok(cp)
}

/// Parse `XXXX` or `XXXX..YYYY` into an inclusive range.
fn parse_range(text: &str) -> Result<(u32, u32)> {
    let text = text.trim();
    let (lo, hi) = if let Some((lo, hi)) = text.split_once("..") {
        (parse_code_point(lo)?, parse_code_point(hi)?)
    } else {
        let cp = parse_code_point(text)?;
        (cp, cp)
    };
    if lo > hi {
        bail!("range `{text}` is reversed");
    }
    Ok((lo, hi))
}

/// One `range ; value` line of a Unicode property file.
struct PropertyLine {
    range: (u32, u32),
    value: String,
}

/// The lines of a property file such as `EastAsianWidth.txt`.
struct PropertyFile {
    /// Explicit `range ; value` lines.
    explicit: Vec<PropertyLine>,
    /// `# @missing: range; value` default lines.
    missing: Vec<PropertyLine>,
}

impl PropertyFile {
    /// The code points whose explicit value is one of `values`.
    fn explicit_with(&self, values: &[&str]) -> Ranges {
        Ranges::from_unsorted(
            self.explicit
                .iter()
                .filter(|line| values.contains(&line.value.as_str()))
                .map(|line| line.range)
                .collect(),
        )
    }

    /// The code points whose explicit value satisfies `predicate`.
    fn explicit_where(&self, predicate: impl Fn(&str) -> bool) -> Ranges {
        Ranges::from_unsorted(
            self.explicit
                .iter()
                .filter(|line| predicate(&line.value))
                .map(|line| line.range)
                .collect(),
        )
    }

    /// Every code point that has an explicit line.
    fn explicit_all(&self) -> Ranges {
        Ranges::from_unsorted(self.explicit.iter().map(|line| line.range).collect())
    }

    /// The code points whose value is one of `values`, counting the
    /// `@missing` defaults for code points with no explicit line.
    fn with_defaults(&self, values: &[&str]) -> Ranges {
        let defaulted = Ranges::from_unsorted(
            self.missing
                .iter()
                .filter(|line| values.contains(&line.value.as_str()))
                .map(|line| line.range)
                .collect(),
        )
        .minus(&self.explicit_all());
        self.explicit_with(values).union(&defaulted)
    }
}

/// Parse the `range ; value # comment` lines of a Unicode property file.
fn parse_property_file(text: &str) -> Result<PropertyFile> {
    let mut file = PropertyFile {
        explicit: Vec::new(),
        missing: Vec::new(),
    };
    for (number, raw) in text.lines().enumerate() {
        let line = raw.trim();
        let context = || format!("line {}: `{line}`", number + 1);
        if let Some(comment) = line.strip_prefix('#') {
            if let Some(rest) = comment.trim_start().strip_prefix("@missing:") {
                let (range, value) = rest
                    .split_once(';')
                    .ok_or_else(|| eyre!("malformed @missing, {}", context()))?;
                file.missing.push(PropertyLine {
                    range: parse_range(range).wrap_err_with(context)?,
                    value: value.trim().to_owned(),
                });
            }
            continue;
        }
        let data = line.split('#').next().unwrap_or("").trim();
        if data.is_empty() {
            continue;
        }
        let (range, value) = data
            .split_once(';')
            .ok_or_else(|| eyre!("missing `;`, {}", context()))?;
        file.explicit.push(PropertyLine {
            range: parse_range(range).wrap_err_with(context)?,
            value: value.trim().to_owned(),
        });
    }
    Ok(file)
}

/// The sets `emoji-sequences.txt` contributes.
#[derive(Default)]
struct EmojiSets {
    /// `Basic_Emoji` code points not followed by `FE0F`.
    basic_wide: Vec<(u32, u32)>,
    /// `Basic_Emoji` code points that are followed by `FE0F`.
    basic_vs16: Vec<(u32, u32)>,
    /// First code points of `RGI_Emoji_Modifier_Sequence` entries.
    modifier_lead: Vec<(u32, u32)>,
    /// Second code points of `RGI_Emoji_Modifier_Sequence` entries.
    modifier: Vec<(u32, u32)>,
    /// First code points of `RGI_Emoji_Tag_Sequence` entries.
    tag_lead: Vec<(u32, u32)>,
    /// All code points of `RGI_Emoji_Flag_Sequence` entries.
    flag: Vec<(u32, u32)>,
}

/// Parse `emoji-sequences.txt`.
fn parse_emoji_sequences(text: &str) -> Result<EmojiSets> {
    let mut sets = EmojiSets::default();
    for (number, raw) in text.lines().enumerate() {
        let data = raw.split('#').next().unwrap_or("").trim();
        if data.is_empty() {
            continue;
        }
        let context = || format!("line {}: `{}`", number + 1, raw.trim());
        let mut fields = data.split(';');
        let (Some(sequence), Some(kind)) = (fields.next(), fields.next()) else {
            bail!("expected at least two fields, {}", context());
        };
        let tokens: Vec<&str> = sequence.split_whitespace().collect();
        match kind.trim() {
            "Basic_Emoji" => match tokens.as_slice() {
                [only] => sets
                    .basic_wide
                    .push(parse_range(only).wrap_err_with(context)?),
                [base, selector] if parse_code_point(selector).ok() == Some(VS16) => sets
                    .basic_vs16
                    .push(parse_range(base).wrap_err_with(context)?),
                _ => bail!("unexpected Basic_Emoji shape, {}", context()),
            },
            "RGI_Emoji_Modifier_Sequence" => {
                let [lead, modifier] = tokens.as_slice() else {
                    bail!("unexpected modifier sequence shape, {}", context());
                };
                sets.modifier_lead
                    .push(parse_range(lead).wrap_err_with(context)?);
                sets.modifier
                    .push(parse_range(modifier).wrap_err_with(context)?);
            }
            "RGI_Emoji_Tag_Sequence" => {
                let Some(lead) = tokens.first() else {
                    bail!("empty tag sequence, {}", context());
                };
                sets.tag_lead
                    .push(parse_range(lead).wrap_err_with(context)?);
            }
            "RGI_Emoji_Flag_Sequence" => {
                for token in &tokens {
                    sets.flag.push(parse_range(token).wrap_err_with(context)?);
                }
            }
            _ => {}
        }
    }
    Ok(sets)
}

/// The noncharacters: `FDD0..FDEF` and the last two code points of every plane.
fn noncharacters() -> Ranges {
    let mut ranges = vec![(0xFDD0, 0xFDEF)];
    for plane in 0..=16_u32 {
        let base = plane * 0x1_0000;
        ranges.push((base + 0xFFFE, base + 0xFFFF));
    }
    Ranges::from_unsorted(ranges)
}

/// Compute the six tables from the data files.
///
/// # Errors
///
/// Fails when a data file has a line that cannot be parsed.
pub fn compute(inputs: &UnicodeInputs) -> Result<Tables> {
    let east_asian_width =
        parse_property_file(&inputs.east_asian_width).wrap_err("parsing EastAsianWidth.txt")?;
    let general_category = parse_property_file(&inputs.general_category)
        .wrap_err("parsing DerivedGeneralCategory.txt")?;
    let emoji =
        parse_emoji_sequences(&inputs.emoji_sequences).wrap_err("parsing emoji-sequences.txt")?;

    let wide_or_fullwidth = east_asian_width.with_defaults(&["W", "F"]);
    let ambiguous = east_asian_width.with_defaults(&["A"]);
    let cjk = Ranges::of(&CJK_RANGES).minus(&ambiguous);

    let basic_wide = Ranges::from_unsorted(emoji.basic_wide);
    let width_two = Ranges::of(&[REGIONAL_INDICATORS])
        .union(&wide_or_fullwidth)
        .union(&cjk)
        .union(&basic_wide)
        .union(&Ranges::from_unsorted(emoji.modifier_lead))
        .union(&Ranges::from_unsorted(emoji.tag_lead))
        .union(&Ranges::from_unsorted(emoji.flag));

    let marks = general_category
        .explicit_with(&["Mn", "Mc", "Me", "Cf"])
        .union(&Ranges::from_unsorted(emoji.modifier));
    let width_zero = marks.minus(&width_two);

    let invalid = general_category
        .explicit_with(&["Cc", "Cs"])
        .union(&noncharacters());

    // Top-level category L or N, every subcategory. Unassigned code points
    // have no explicit line, so they are never included.
    let letter_or_number = general_category.explicit_where(|value| value.starts_with(['L', 'N']));

    Ok(Tables {
        letter_or_number,
        width_zero,
        width_two,
        emoji_vs16_widens: Ranges::from_unsorted(emoji.basic_vs16),
        emoji_vs15_narrows: basic_wide,
        invalid,
    })
}

/// A code point as a hex literal clippy's `unreadable_literal` accepts: at least
/// four digits, and six-digit values (plane 16) split as `0x0010_FFFE`.
fn hex_literal(cp: u32) -> String {
    if cp > 0x000F_FFFF {
        format!("0x{:04X}_{:04X}", cp >> 16, cp & 0xFFFF)
    } else {
        format!("0x{cp:04X}")
    }
}

/// Append one `pub const` table, one range per line in the layout
/// rustfmt leaves unchanged.
fn write_table(out: &mut String, name: &str, doc: &str, ranges: &Ranges) -> Result<()> {
    writeln!(out)?;
    writeln!(out, "/// {doc}")?;
    writeln!(out, "pub const {name}: &[(u32, u32)] = &[")?;
    for &(lo, hi) in ranges.as_slice() {
        writeln!(out, "    ({}, {}),", hex_literal(lo), hex_literal(hi))?;
    }
    writeln!(out, "];")?;
    Ok(())
}

/// Generate the text of `tables.rs` from the data files.
///
/// # Errors
///
/// Fails when a data file has a line that cannot be parsed.
pub fn generate(inputs: &UnicodeInputs) -> Result<String> {
    let tables = compute(inputs)?;
    let (major, minor, patch) = inputs.version;
    let mut out = String::new();
    writeln!(
        out,
        "// Generated by `cargo xtask unicode-tables` from the Unicode {major}.{minor}.{patch} data in"
    )?;
    writeln!(
        out,
        "// {}/ (EastAsianWidth.txt, DerivedGeneralCategory.txt,",
        data_dir(major)
    )?;
    writeln!(out, "// emoji-sequences.txt). Do not edit by hand.")?;
    writeln!(
        out,
        "// Unicode data © Unicode, Inc., Unicode License v3 (Unicode-3.0); see ATTRIBUTIONS.md."
    )?;
    writeln!(out)?;
    writeln!(
        out,
        "/// The Unicode version the tables were generated from."
    )?;
    writeln!(
        out,
        "pub const UNICODE_VERSION: (u8, u8, u8) = ({major}, {minor}, {patch});"
    )?;
    write_table(
        &mut out,
        "WIDTH_ZERO",
        "Code points of display width 0: marks, format characters and emoji modifiers not already width 2.",
        &tables.width_zero,
    )?;
    write_table(
        &mut out,
        "WIDTH_TWO",
        "Code points of display width 2. Every code point in neither this table nor `WIDTH_ZERO` is width 1.",
        &tables.width_two,
    )?;
    write_table(
        &mut out,
        "EMOJI_VS16_WIDENS",
        "Width-1 emoji bases that a following U+FE0F widens to width 2.",
        &tables.emoji_vs16_widens,
    )?;
    write_table(
        &mut out,
        "EMOJI_VS15_NARROWS",
        "Width-2 emoji bases that a following U+FE0E narrows to width 1.",
        &tables.emoji_vs15_narrows,
    )?;
    write_table(
        &mut out,
        "INVALID",
        "Code points that are discarded rather than stored: controls, surrogates and noncharacters.",
        &tables.invalid,
    )?;
    write_table(
        &mut out,
        "LETTER_OR_NUMBER",
        "Code points of General Category L (letters) or N (numbers): what a double-click counts as a word character besides the configured set.",
        &tables.letter_or_number,
    )?;
    Ok(out)
}

/// The workspace root, found from this crate's manifest directory.
fn workspace_root() -> Result<&'static Path> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| eyre!("could not determine workspace root"))
}

/// Read the vendored data files under `root`.
fn read_inputs(root: &Path) -> Result<UnicodeInputs> {
    let data = root.join(data_dir(UNICODE_VERSION.0));
    let read = |name: &str| {
        let path = data.join(name);
        fs::read_to_string(&path).wrap_err_with(|| format!("reading {}", path.display()))
    };
    Ok(UnicodeInputs {
        east_asian_width: read("EastAsianWidth.txt")?,
        general_category: read("DerivedGeneralCategory.txt")?,
        emoji_sequences: read("emoji-sequences.txt")?,
        version: UNICODE_VERSION,
    })
}

/// The path of the generated module under `root`.
fn output_path(root: &Path) -> PathBuf {
    root.join(OUTPUT_PATH)
}

/// Regenerate `freminal-common/src/buffer_states/unicode_cells/tables.rs`
/// from the vendored Unicode data.
///
/// The file is rewritten only when its bytes change, so a run with nothing to
/// change leaves the git working tree untouched.
pub fn unicode_tables() -> Result<()> {
    let root = workspace_root()?;
    let inputs = read_inputs(root)?;
    let tables = compute(&inputs)?;
    let generated = generate(&inputs)?;

    for (name, ranges) in [
        ("WIDTH_ZERO", &tables.width_zero),
        ("WIDTH_TWO", &tables.width_two),
        ("EMOJI_VS16_WIDENS", &tables.emoji_vs16_widens),
        ("EMOJI_VS15_NARROWS", &tables.emoji_vs15_narrows),
        ("INVALID", &tables.invalid),
        ("LETTER_OR_NUMBER", &tables.letter_or_number),
    ] {
        tracing::info!(
            "{name}: {} ranges, {} code points",
            ranges.range_count(),
            ranges.code_point_count()
        );
    }

    let path = output_path(root);
    if fs::read_to_string(&path).is_ok_and(|existing| existing == generated) {
        tracing::info!("{} is up to date", path.display());
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).wrap_err_with(|| format!("creating {}", parent.display()))?;
    }
    fs::write(&path, generated).wrap_err_with(|| format!("writing {}", path.display()))?;
    tracing::info!("wrote {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EAW: &str = "\
# header comment
# @missing: 0000..10FFFF; N
0041..005A     ; Na # Lu    [26] LATIN CAPITAL LETTER A..LATIN CAPITAL LETTER Z
0300..0302     ; W  # Mn    combining, wide here
2010           ; A  # Pd    HYPHEN
3400           ; A  # Lo    ambiguous inside a CJK range
3401           ; W  # Lo    wide
3FFF           ; N  # Lo    narrow inside a CJK range
FF01..FF03     ; F  # Po    fullwidth
";

    const GC: &str = "\
# @missing: 0000..10FFFF; Unassigned
0000..001F     ; Cc #  [32] <control-0000>..<control-001F>
0300..036F     ; Mn # [112] COMBINING GRAVE ACCENT..COMBINING LATIN SMALL LETTER X
0903           ; Mc #       DEVANAGARI SIGN VISARGA
20DD..20E0     ; Me #   [4] COMBINING ENCLOSING CIRCLE..COMBINING ENCLOSING CIRCLE BACKSLASH
00AD           ; Cf #       SOFT HYPHEN
200B..200F     ; Cf #   [5] ZERO WIDTH SPACE..RIGHT-TO-LEFT MARK
D800..DFFF     ; Cs # [2048] <surrogate-D800>..<surrogate-DFFF>
0041..005A     ; Lu #  [26] LATIN CAPITAL LETTER A..LATIN CAPITAL LETTER Z
05D0           ; Lo #       HEBREW LETTER ALEF
00B2..00B3     ; No #   [2] SUPERSCRIPT TWO..SUPERSCRIPT THREE
2160           ; Nl #       ROMAN NUMERAL ONE
002B           ; Sm #       PLUS SIGN
1F600          ; So #       GRINNING FACE
";

    const EMOJI: &str = "\
# Basic_Emoji
231A..231B    ; Basic_Emoji                  ; watch..hourglass done
23F0          ; Basic_Emoji                  ; alarm clock
2764 FE0F     ; Basic_Emoji                  ; red heart
2766..2767 FE0F ; Basic_Emoji                ; range with selector
261D 1F3FB    ; RGI_Emoji_Modifier_Sequence  ; index pointing up: light skin tone
1F3F4 E0067 E007F; RGI_Emoji_Tag_Sequence    ; flag
1F1E6 1F1E8   ; RGI_Emoji_Flag_Sequence      ; flag: Ascension Island
0023 FE0F 20E3; Emoji_Keycap_Sequence        ; keycap: #
";

    fn inputs(eaw: &str, gc: &str, emoji: &str) -> UnicodeInputs {
        UnicodeInputs {
            east_asian_width: eaw.to_owned(),
            general_category: gc.to_owned(),
            emoji_sequences: emoji.to_owned(),
            version: (17, 0, 0),
        }
    }

    fn tables() -> Tables {
        compute(&inputs(EAW, GC, EMOJI)).expect("tiny inputs parse")
    }

    #[test]
    fn parses_single_code_points_and_ranges() {
        assert_eq!(parse_range("0041").expect("single"), (0x41, 0x41));
        assert_eq!(parse_range("0041..005A ").expect("range"), (0x41, 0x5A));
        assert_eq!(
            parse_range("10FFFE..10FFFF").expect("last plane"),
            (0x10_FFFE, 0x10_FFFF)
        );
        assert!(parse_range("005A..0041").is_err(), "reversed range");
        assert!(parse_range("110000").is_err(), "beyond U+10FFFF");
        assert!(parse_range("zz").is_err(), "not hexadecimal");
    }

    #[test]
    fn comments_blank_lines_and_trailing_comments_are_ignored() {
        let file = parse_property_file("# only\n\n0041 ; Na # trailing ; text\n").expect("parses");
        assert_eq!(file.explicit.len(), 1);
        assert_eq!(file.explicit[0].range, (0x41, 0x41));
        assert_eq!(file.explicit[0].value, "Na");
        assert!(file.missing.is_empty());
    }

    #[test]
    fn missing_lines_are_recorded_separately() {
        let file = parse_property_file("# @missing: 0000..10FFFF; N\n").expect("parses");
        assert!(file.explicit.is_empty());
        assert_eq!(file.missing.len(), 1);
        assert_eq!(file.missing[0].range, (0, 0x10_FFFF));
        assert_eq!(file.missing[0].value, "N");
    }

    #[test]
    fn a_line_without_a_semicolon_is_an_error() {
        assert!(parse_property_file("0041 Na\n").is_err());
    }

    #[test]
    fn ranges_coalesce_adjacent_and_overlapping_inputs() {
        let set = Ranges::from_unsorted(vec![(10, 12), (13, 15), (1, 3), (2, 5), (20, 20)]);
        assert_eq!(set.as_slice(), &[(1, 5), (10, 15), (20, 20)]);
        assert_eq!(set.range_count(), 3);
        assert_eq!(set.code_point_count(), 5 + 6 + 1);
    }

    #[test]
    fn minus_splits_trims_and_removes_ranges() {
        let base = Ranges::of(&[(0, 100)]);
        let cut = Ranges::of(&[(0, 4), (10, 20), (50, 50), (99, 200)]);
        assert_eq!(
            base.minus(&cut).as_slice(),
            &[(5, 9), (21, 49), (51, 98)],
            "interior cuts split, edge cuts trim"
        );
        assert_eq!(
            Ranges::of(&[(5, 6)]).minus(&Ranges::of(&[(0, 9)])),
            Ranges::default(),
            "a fully covered range disappears"
        );
        assert_eq!(
            Ranges::of(&[(5, 6), (10, 12)])
                .minus(&Ranges::of(&[(6, 10)]))
                .as_slice(),
            &[(5, 5), (11, 12)]
        );
    }

    #[test]
    fn east_asian_wide_and_fullwidth_are_width_two() {
        let t = tables();
        assert!(t.width_two.contains(0x3401), "W");
        assert!(t.width_two.contains(0xFF02), "F");
        assert!(!t.width_two.contains(0x41), "Na is not wide");
        assert!(
            !t.width_two.contains(0x2010),
            "A is not wide outside the CJK ranges"
        );
    }

    #[test]
    fn a_wide_mark_is_width_two_not_zero() {
        // 0300..0302 are `W` in the tiny EAW input and `Mn` in the tiny
        // category input: width 2 outranks the mark rule.
        let t = tables();
        assert!(t.width_two.contains(0x0301));
        assert!(!t.width_zero.contains(0x0301));
        assert!(
            t.width_zero.contains(0x0303),
            "an unwide mark is still zero"
        );
    }

    #[test]
    fn the_cjk_ranges_are_width_two_unless_ambiguous() {
        let t = tables();
        assert!(
            t.width_two.contains(0x3400 + 0x10),
            "unlisted code point in a CJK range"
        );
        assert!(
            t.width_two.contains(0x3FFF),
            "N inside a CJK range still widens"
        );
        assert!(
            !t.width_two.contains(0x3400),
            "an A code point in a CJK range is not widened"
        );
        assert!(t.width_two.contains(0x20000), "plane 2");
        assert!(t.width_two.contains(0x30000), "plane 3");
        assert!(!t.width_two.contains(0x2FFFE), "plane 2 stops at 2FFFD");
    }

    #[test]
    fn regional_indicators_are_width_two() {
        let t = tables();
        assert!(t.width_two.contains(0x1F1E6));
        assert!(t.width_two.contains(0x1F1FF));
        assert!(!t.width_two.contains(0x1F1E5));
    }

    #[test]
    fn marks_and_format_characters_are_width_zero() {
        let t = tables();
        for cp in [0x0303, 0x0903, 0x20DD, 0x00AD, 0x200B, 0x200F] {
            assert!(t.width_zero.contains(cp), "{cp:04X} should be width 0");
        }
        assert!(!t.width_zero.contains(0x0041));
        assert!(!t.width_two.contains(0x00AD));
    }

    #[test]
    fn emoji_modifiers_are_zero_unless_wide_by_priority() {
        // The tiny EAW input does not list 1F3FB, so only the mark rule applies.
        let t = tables();
        assert!(t.width_zero.contains(0x1F3FB));
        assert!(!t.width_two.contains(0x1F3FB));
        // With EAW `W` for the modifier, width 2 wins.
        let wide = compute(&inputs("1F3FB..1F3FF ; W # Sk\n", GC, EMOJI)).expect("parses");
        assert!(wide.width_two.contains(0x1F3FB));
        assert!(!wide.width_zero.contains(0x1F3FB));
    }

    #[test]
    fn basic_emoji_without_a_selector_is_wide_and_vs15_narrows() {
        let t = tables();
        for cp in [0x231A, 0x231B, 0x23F0] {
            assert!(t.width_two.contains(cp), "{cp:04X} wide");
            assert!(t.emoji_vs15_narrows.contains(cp), "{cp:04X} narrows");
            assert!(!t.emoji_vs16_widens.contains(cp));
        }
    }

    #[test]
    fn basic_emoji_with_fe0f_goes_to_vs16_not_width_two() {
        let t = tables();
        for cp in [0x2764, 0x2766, 0x2767] {
            assert!(t.emoji_vs16_widens.contains(cp), "{cp:04X} widens");
            assert!(!t.width_two.contains(cp), "{cp:04X} stays narrow");
            assert!(!t.emoji_vs15_narrows.contains(cp));
        }
    }

    #[test]
    fn sequence_leads_and_flags_are_width_two() {
        let t = tables();
        assert!(t.width_two.contains(0x261D), "modifier sequence lead");
        assert!(t.width_two.contains(0x1F3F4), "tag sequence lead");
        assert!(
            !t.width_two.contains(0xE0067),
            "tag characters are not widened"
        );
        assert!(t.width_two.contains(0x1F1E8), "flag code point");
        assert!(!t.width_two.contains(0x23), "keycap bases stay narrow");
        assert!(
            !t.emoji_vs16_widens.contains(0x23),
            "keycap FE0F entries are not Basic_Emoji"
        );
    }

    #[test]
    fn invalid_is_controls_surrogates_and_noncharacters() {
        let t = tables();
        for cp in [
            0x00, 0x1F, 0xD800, 0xDFFF, 0xFDD0, 0xFDEF, 0xFFFE, 0xFFFF, 0x1FFFE, 0x10_FFFF,
        ] {
            assert!(t.invalid.contains(cp), "{cp:04X} invalid");
        }
        for cp in [0x20, 0x41, 0xFDCF, 0xFDF0, 0xFFFD] {
            assert!(!t.invalid.contains(cp), "{cp:04X} valid");
        }
    }

    #[test]
    fn letters_and_numbers_are_in_the_letter_or_number_table() {
        let t = tables();
        for cp in [0x41, 0x5A, 0x05D0, 0xB2, 0xB3, 0x2160] {
            assert!(t.letter_or_number.contains(cp), "{cp:04X} is L or N");
        }
    }

    #[test]
    fn symbols_marks_controls_and_unassigned_are_not_letters_or_numbers() {
        let t = tables();
        for cp in [
            0x2B,
            0x1F600,
            0x0300,
            0x0903,
            0x00AD,
            0x00,
            0xD800,
            0x5A + 1,
            0x4E00,
        ] {
            assert!(!t.letter_or_number.contains(cp), "{cp:04X} is not L or N");
        }
        assert_eq!(
            t.letter_or_number.as_slice(),
            &[
                (0x41, 0x5A),
                (0xB2, 0xB3),
                (0x05D0, 0x05D0),
                (0x2160, 0x2160)
            ]
        );
    }

    #[test]
    fn the_letter_or_number_table_is_emitted() {
        let text = generate(&inputs(EAW, GC, EMOJI)).expect("generates");
        assert!(text.contains("pub const LETTER_OR_NUMBER: &[(u32, u32)] = &["));
        assert!(text.contains("    (0x05D0, 0x05D0),\n"));
    }

    #[test]
    fn missing_defaults_widen_only_code_points_without_an_explicit_line() {
        // Outside the CJK ranges, so only the `@missing` default can widen.
        let eaw = "# @missing: B000..BFFF; W\nB100..B1FF ; N # explicit\n";
        let t = compute(&inputs(eaw, GC, EMOJI)).expect("parses");
        assert!(t.width_two.contains(0xB000));
        assert!(t.width_two.contains(0xBFFF));
        assert!(
            !t.width_two.contains(0xB100),
            "an explicit line overrides the default"
        );
        assert!(!t.width_two.contains(0xB1FF));
        assert!(t.width_two.contains(0xB200));
    }

    #[test]
    fn generated_text_is_one_range_per_line_with_a_header_and_version() {
        let text = generate(&inputs(EAW, GC, EMOJI)).expect("generates");
        assert!(text.starts_with(
            "// Generated by `cargo xtask unicode-tables` from the Unicode 17.0.0 data in\n"
        ));
        assert!(text.contains("pub const UNICODE_VERSION: (u8, u8, u8) = (17, 0, 0);"));
        assert!(text.contains("pub const WIDTH_ZERO: &[(u32, u32)] = &["));
        assert!(text.contains("    (0x00AD, 0x00AD),\n"));
        assert!(text.contains("    (0x1F1E6, 0x1F1FF),\n"));
        assert!(text.ends_with("];\n"));
    }

    #[test]
    fn hex_literals_are_padded_and_plane_sixteen_is_grouped() {
        assert_eq!(hex_literal(0x41), "0x0041");
        assert_eq!(hex_literal(0x1F600), "0x1F600");
        assert_eq!(hex_literal(0xF_FFFF), "0xFFFFF");
        assert_eq!(hex_literal(0x10_0000), "0x0010_0000");
        assert_eq!(hex_literal(0x10_FFFF), "0x0010_FFFF");
    }

    #[test]
    fn the_version_parameter_is_emitted() {
        let mut custom = inputs(EAW, GC, EMOJI);
        custom.version = (18, 1, 2);
        let text = generate(&custom).expect("generates");
        assert!(text.contains("= (18, 1, 2);"));
        assert!(text.contains("Unicode 18.1.2 data"));
        assert!(
            text.contains("// freminal-common/data/unicode-18/ ("),
            "the header names the directory of the version's major number"
        );
    }

    #[test]
    fn the_data_directory_follows_the_unicode_major_version() {
        assert_eq!(
            data_dir(UNICODE_VERSION.0),
            "freminal-common/data/unicode-17"
        );
        assert_eq!(data_dir(18), "freminal-common/data/unicode-18");
    }

    /// The committed `tables.rs` is exactly what the generator produces from
    /// the vendored data files. A failure means the data or the generator
    /// changed without running `cargo xtask unicode-tables`.
    #[test]
    fn committed_tables_match_the_generator() {
        let root = workspace_root().expect("workspace root");
        let generated = generate(&read_inputs(root).expect("vendored data")).expect("generates");
        let committed = fs::read_to_string(output_path(root)).expect("committed tables.rs");
        assert!(
            generated == committed,
            "tables.rs is stale: run `cargo xtask unicode-tables`"
        );
    }

    /// Counts for the real Unicode 17.0.0 data, so a parser or rule regression
    /// that shifts the tables is caught even if the committed file is
    /// regenerated to match.
    #[test]
    fn real_data_table_sizes_are_stable() {
        let root = workspace_root().expect("workspace root");
        let t = compute(&read_inputs(root).expect("vendored data")).expect("computes");
        assert_eq!(t.emoji_vs16_widens.code_point_count(), 207);
        assert_eq!(t.emoji_vs16_widens.range_count(), 116);
        assert_eq!(t.emoji_vs15_narrows.code_point_count(), 1193);
        assert_eq!(t.emoji_vs15_narrows.range_count(), 80);
        assert_eq!(t.letter_or_number.code_point_count(), 147_596);
        assert_eq!(t.letter_or_number.range_count(), 778);
    }
}
