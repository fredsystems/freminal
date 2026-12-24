// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use core::fmt;
use core::hash::{Hash, Hasher};

use crate::buffer_states::cell_width::CellWidth;
use crate::buffer_states::cluster_table::{ClusterLookup, ClusterTable, MulticellRefusal};
use crate::buffer_states::error::TCharError;
use crate::buffer_states::unicode_cells;

/// Maximum byte length of a UTF-8 grapheme that `TChar` stores inline in the
/// `Utf8` variant.
///
/// 14 bytes keeps `TChar` at 16 bytes: the variant tag, 14 inline bytes and a
/// length byte fill the 16 bytes exactly. Every Unicode scalar (at most 4
/// bytes) and most grapheme clusters fit. A longer cluster is held in the
/// `Cluster` variant. A kitty placeholder (U+10EEEE, 4 bytes) followed by three
/// diacritics is up to 16 bytes, because some diacritics (`U+10A0F`, `U+10A38`,
/// `U+1D185..U+1D244`) are 4 bytes each; such a placeholder is a `Cluster`.
pub const TCHAR_MAX_UTF8_LEN: usize = 14;

/// Number of low bits of a [`ClusterId`] that hold the slot index.
///
/// The table's entry cap
/// ([`MAX_CLUSTER_TABLE_ENTRIES`](crate::buffer_states::cluster_table::MAX_CLUSTER_TABLE_ENTRIES),
/// 65,536) never needs more than 16 bits, so nothing is lost by this width.
const CLUSTER_INDEX_BITS: u32 = 16;

/// Number of bits of a [`ClusterId`] that hold the slot generation, directly
/// above the index.
const CLUSTER_GENERATION_BITS: u32 = 13;

/// Bit position of the width field: the index and generation bits fill
/// everything below it.
const CLUSTER_WIDTH_SHIFT: u32 = 29;

const _: () = assert!(CLUSTER_INDEX_BITS + CLUSTER_GENERATION_BITS == CLUSTER_WIDTH_SHIFT);

/// Largest slot index a [`ClusterId`] can hold.
pub(crate) const CLUSTER_MAX_INDEX: u32 = (1 << CLUSTER_INDEX_BITS) - 1;

/// Number of distinct slot indices a [`ClusterId`] can address.
pub(crate) const CLUSTER_SLOT_COUNT: usize = 1 << CLUSTER_INDEX_BITS;

/// Largest slot generation a [`ClusterId`] can hold.
pub(crate) const CLUSTER_MAX_GENERATION: u32 = (1 << CLUSTER_GENERATION_BITS) - 1;

/// The smallest value of the width bits of a [`ClusterId`] that records a
/// double-width cluster. The bits hold the column count (1 or 2); the field
/// keeps its three bits so ids already serialised keep their meaning, and any
/// value of 2 or more reads as double width.
const CLUSTER_DOUBLE_WIDTH_BITS: u32 = 2;

/// A handle to one entry of a [`ClusterTable`].
///
/// The low 16 bits are the slot index in the table. The next 13 bits are the
/// slot's generation: a slot whose entry was freed and reused carries a higher
/// generation, so an id held from before the reuse no longer matches the slot
/// and resolves to nothing instead of to the new text. The top three bits are
/// the cluster's natural width under the terminal's width rules
/// ([`unicode_cells::natural_width`], the width a cell holding the cluster
/// gets from segmentation), recorded when the entry was interned so that
/// [`TChar::natural_width`] needs no table. A cell's stored width, not this
/// field, is what a row lays out.
///
/// An id only has meaning relative to the table that issued it; resolve it
/// through that table or a view of it. An id that names no entry, or names a
/// slot of a different generation, resolves to U+FFFD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClusterId(u32);

impl ClusterId {
    /// Pack a slot index, a slot generation and a natural width. `None` when
    /// the index does not fit 16 bits or the generation does not fit 13.
    pub(crate) fn new(index: u32, generation: u32, width: CellWidth) -> Option<Self> {
        if index > CLUSTER_MAX_INDEX || generation > CLUSTER_MAX_GENERATION {
            return None;
        }
        let width_bits = u32::try_from(width.columns()).ok()?;
        Some(Self(
            (width_bits << CLUSTER_WIDTH_SHIFT) | (generation << CLUSTER_INDEX_BITS) | index,
        ))
    }

    /// Rebuild an id from the `u32` returned by [`Self::raw`].
    ///
    /// Any `u32` is accepted: an id that names no entry is not an error here,
    /// it simply fails to resolve.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// The packed `u32` (index, generation and width), for serialisation.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// The slot index of the entry.
    #[must_use]
    pub fn index(self) -> usize {
        // A `u32` always fits `usize` on every supported target; saturate
        // rather than panic if it ever did not (the lookup then misses).
        usize::try_from(self.0 & CLUSTER_MAX_INDEX).unwrap_or(usize::MAX)
    }

    /// The generation of the slot at the time the entry was interned.
    #[must_use]
    pub const fn generation(self) -> u32 {
        (self.0 >> CLUSTER_INDEX_BITS) & CLUSTER_MAX_GENERATION
    }

    /// The natural width recorded at intern time.
    #[must_use]
    pub const fn width(self) -> CellWidth {
        if self.0 >> CLUSTER_WIDTH_SHIFT >= CLUSTER_DOUBLE_WIDTH_BITS {
            CellWidth::Double
        } else {
            CellWidth::Single
        }
    }
}

/// The text a [`TChar::Cluster`] resolves to when its id names no entry.
const REPLACEMENT_CHARACTER: &str = "\u{FFFD}";

/// A single terminal character.
///
/// Common characters are stored inline (no heap allocation): `Ascii`, `Space`,
/// `NewLine`, and `Utf8` for a grapheme of up to [`TCHAR_MAX_UTF8_LEN`] bytes.
/// A longer grapheme cluster is held in the pane's [`ClusterTable`] and the
/// `Cluster` variant carries only its [`ClusterId`], so the enum is `Copy` and
/// 16 bytes. Text is obtained with [`TChar::as_bytes_with`] or
/// [`TChar::display_with`], which take the table (or a view of it).
///
/// The variant is canonical by length: a grapheme of at most
/// [`TCHAR_MAX_UTF8_LEN`] bytes is never a `Cluster`, and a longer one is never
/// a `Utf8`. Because the table deduplicates, two `Cluster` cells of one table
/// are equal exactly when their text is equal.
#[derive(Debug, Clone, Copy, Eq)]
pub enum TChar {
    Ascii(u8),
    /// Inline UTF-8 bytes: `([u8; 14], len)`. Only the first `len` bytes
    /// are meaningful; the rest are zero-filled padding.
    Utf8([u8; TCHAR_MAX_UTF8_LEN], u8),
    /// A grapheme cluster longer than [`TCHAR_MAX_UTF8_LEN`] bytes, held in the
    /// pane's [`ClusterTable`].
    Cluster(ClusterId),
    Space,
    NewLine,
}

impl TChar {
    /// Whether this is a blank for trimming a selected line: a [`Self::Space`],
    /// or the `Ascii` byte for a space, which the buffer also stores as a
    /// distinct value.
    ///
    /// The GUI's line selection and the emulator's whole-line resolution both
    /// call this, so the two cannot disagree about where a line's text ends.
    #[must_use]
    pub const fn is_selection_blank(&self) -> bool {
        matches!(self, Self::Space | Self::Ascii(b' '))
    }

    #[must_use]
    pub const fn new_from_single_char(c: u8) -> Self {
        match c {
            32 => Self::Space,
            10 => Self::NewLine,
            _ => Self::Ascii(c),
        }
    }

    /// The U+FFFD substitute for text that cannot be stored.
    fn replacement() -> Self {
        Self::from('\u{FFFD}')
    }

    /// Build a `TChar` from one grapheme cluster, choosing the variant by
    /// length: `Ascii` / `Space` / `NewLine` for one byte, `Utf8` for up to
    /// [`TCHAR_MAX_UTF8_LEN`] bytes, and above that `Cluster`, interned in
    /// `table`. An empty string has no character to represent and yields
    /// `Space`.
    ///
    /// When `table` refuses the cluster (too long for an entry, or the table
    /// is full) the result is U+FFFD as an inline `Utf8`, and a debug event
    /// records the byte length only.
    #[must_use]
    pub fn from_cluster(s: &str, table: &mut ClusterTable) -> Self {
        let bytes = s.as_bytes();
        match bytes.len() {
            0 => Self::Space,
            1 => Self::new_from_single_char(bytes[0]),
            len if len <= TCHAR_MAX_UTF8_LEN => {
                let mut buf = [0u8; TCHAR_MAX_UTF8_LEN];
                buf[..len].copy_from_slice(bytes);
                // `len` is at most `TCHAR_MAX_UTF8_LEN` (14), so `u8::try_from` always succeeds.
                Self::Utf8(buf, u8::try_from(len).unwrap_or(0))
            }
            len => table.intern(s).map_or_else(
                || {
                    tracing::debug!(
                        bytes = len,
                        "grapheme cluster not stored in the cluster table; substituting U+FFFD"
                    );
                    Self::replacement()
                },
                Self::Cluster,
            ),
        }
    }

    /// Build a `TChar` for the text of a text sizing block.
    ///
    /// Text that fits inline is stored exactly as [`Self::from_cluster`] stores
    /// it (an empty string is `Space`). Longer text is interned in `table`
    /// under the multicell caps ([`ClusterTable::intern_multicell`]).
    ///
    /// `None` when `table` refuses the text, for either reason. A caller that
    /// must draw the block anyway when only room is lacking uses
    /// [`Self::from_block_text`].
    #[must_use]
    pub fn from_multicell_text(s: &str, table: &mut ClusterTable) -> Option<Self> {
        Self::try_from_multicell_text(s, table).ok()
    }

    /// Build a `TChar` for the text of a text sizing block that is being
    /// placed.
    ///
    /// As [`Self::from_multicell_text`], except that when `table` refuses the
    /// text for want of room the result is U+FFFD as an inline `Utf8`, the
    /// substitute a long grapheme cluster gets, so the block keeps its size and
    /// shows a replacement character. A debug event records the byte length
    /// only.
    ///
    /// `None` when the text itself cannot be a block's (it is longer than
    /// [`MAX_MULTICELL_TEXT_BYTES`](crate::buffer_states::cluster_table::MAX_MULTICELL_TEXT_BYTES)):
    /// the caller discards the sequence, as no room would have helped.
    #[must_use]
    pub fn from_block_text(s: &str, table: &mut ClusterTable) -> Option<Self> {
        match Self::try_from_multicell_text(s, table) {
            Ok(text) => Some(text),
            Err(MulticellRefusal::Text) => None,
            Err(MulticellRefusal::Room) => {
                tracing::debug!(
                    bytes = s.len(),
                    "block text not stored in the cluster table; substituting U+FFFD"
                );
                Some(Self::replacement())
            }
        }
    }

    fn try_from_multicell_text(
        s: &str,
        table: &mut ClusterTable,
    ) -> Result<Self, MulticellRefusal> {
        let bytes = s.as_bytes();
        match bytes.len() {
            0 => Ok(Self::Space),
            1 => Ok(Self::new_from_single_char(bytes[0])),
            len if len <= TCHAR_MAX_UTF8_LEN => {
                let mut buf = [0u8; TCHAR_MAX_UTF8_LEN];
                buf[..len].copy_from_slice(bytes);
                // `len` is at most `TCHAR_MAX_UTF8_LEN` (14), so `u8::try_from` always succeeds.
                Ok(Self::Utf8(buf, u8::try_from(len).unwrap_or(0)))
            }
            _ => table.try_intern_multicell(s).map(Self::Cluster),
        }
    }

    /// The UTF-8 bytes of this character, resolving a `Cluster` through
    /// `table`, or a single-byte slice for the other variants.
    ///
    /// A `Cluster` whose id is not in `table` yields the three bytes of
    /// U+FFFD, so the result is always valid text for a text variant.
    #[must_use]
    pub fn as_bytes_with<'a>(&'a self, table: &'a (impl ClusterLookup + ?Sized)) -> &'a [u8] {
        match self {
            Self::Ascii(c) => core::slice::from_ref(c),
            Self::Utf8(buf, len) => &buf[..usize::from(*len)],
            Self::Cluster(id) => table
                .cluster_str(*id)
                .unwrap_or(REPLACEMENT_CHARACTER)
                .as_bytes(),
            Self::Space => b" ",
            Self::NewLine => b"\n",
        }
    }

    /// The first code point of this character's text, or `None` for
    /// [`Self::NewLine`], which is a line break rather than text.
    ///
    /// A `Cluster` is resolved through `table`; an id the table does not
    /// know, and inline bytes that are not valid UTF-8, yield U+FFFD, as
    /// [`Self::as_bytes_with`] does.
    #[must_use]
    pub fn first_char_with(&self, table: &(impl ClusterLookup + ?Sized)) -> Option<char> {
        match self {
            Self::Ascii(b) => Some(char::from(*b)),
            Self::Space => Some(' '),
            Self::NewLine => None,
            Self::Utf8(..) | Self::Cluster(_) => Some(
                std::str::from_utf8(self.as_bytes_with(table))
                    .ok()
                    .and_then(|text| text.chars().next())
                    .unwrap_or(char::REPLACEMENT_CHARACTER),
            ),
        }
    }

    /// The bytes this character holds inline, or `None` for a `Cluster`,
    /// whose text lives in a [`ClusterTable`].
    #[must_use]
    pub fn inline_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Ascii(c) => Some(core::slice::from_ref(c)),
            Self::Utf8(buf, len) => Some(&buf[..usize::from(*len)]),
            Self::Cluster(_) => None,
            Self::Space => Some(b" "),
            Self::NewLine => Some(b"\n"),
        }
    }

    /// A [`fmt::Display`] adapter that resolves a `Cluster` through `table`.
    ///
    /// Control bytes print as `0x..`, matching the diagnostic rendering the
    /// type has always had; an unresolvable cluster prints U+FFFD, never its id.
    #[must_use]
    pub fn display_with<'a>(
        &'a self,
        table: &'a (impl ClusterLookup + ?Sized),
    ) -> impl fmt::Display + 'a {
        TCharDisplay { ch: self, table }
    }

    /// The width this character gets when it is the only text of a cell and
    /// the application has chosen nothing: the width of its first code point
    /// under the terminal's width rules, with the variation-selector and
    /// spacing-mark effects of the code points after it
    /// ([`unicode_cells::natural_width`]).
    ///
    /// Needs no table: a `Cluster` carries its natural width in its id. An
    /// inline `Utf8` whose bytes are not valid UTF-8 is [`CellWidth::Single`].
    /// `NewLine` is not a cell (the buffer turns it into a line break), so it
    /// is given [`CellWidth::Single`] only to keep the function total.
    #[must_use]
    pub fn natural_width(&self) -> CellWidth {
        match self {
            Self::Ascii(_) | Self::Space | Self::NewLine => CellWidth::Single,
            Self::Utf8(buf, len) => std::str::from_utf8(&buf[..usize::from(*len)])
                .map_or(CellWidth::Single, unicode_cells::natural_width),
            Self::Cluster(id) => id.width(),
        }
    }

    /// Create a new `TChar` from a byte slice: `Utf8` for up to
    /// [`TCHAR_MAX_UTF8_LEN`] bytes, `Cluster` (interned in `table`) for the
    /// rest of the accepted range.
    ///
    /// A slice of at most [`TCHAR_MAX_UTF8_LEN`] bytes is not UTF-8 validated;
    /// that is assumed to have happened before this function is called. A
    /// longer slice must be held as a `str`, so it is validated here.
    ///
    /// A slice that [`Self::from_cluster`] cannot store (longer than
    /// [`MAX_CLUSTER_BYTES`](crate::buffer_states::cluster_table::MAX_CLUSTER_BYTES),
    /// or the table is full) becomes U+FFFD rather than an error.
    ///
    /// Test support, available with the `test-utils` feature: the terminal
    /// builds its characters with the segmenter in `unicode_cells`, and nothing
    /// in production calls this.
    ///
    /// # Errors
    /// Returns an error if the slice is empty, or is longer than
    /// [`TCHAR_MAX_UTF8_LEN`] bytes and not valid UTF-8.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn new_from_many_chars(v: &[u8], table: &mut ClusterTable) -> Result<Self, TCharError> {
        if v.len() > TCHAR_MAX_UTF8_LEN {
            return Ok(Self::from_cluster(std::str::from_utf8(v)?, table));
        }
        Self::from_inline_bytes(v)
    }

    /// Create a `Utf8` `TChar` from at most [`TCHAR_MAX_UTF8_LEN`] bytes, with
    /// no table.
    ///
    /// This is the constructor for a serialised inline character: it never
    /// produces a `Cluster`, and does not validate UTF-8.
    ///
    /// # Errors
    /// Returns an error if the slice is empty or longer than
    /// [`TCHAR_MAX_UTF8_LEN`] bytes.
    pub fn from_inline_bytes(v: &[u8]) -> Result<Self, TCharError> {
        if v.is_empty() {
            return Err(TCharError::EmptyTChar);
        }
        if v.len() > TCHAR_MAX_UTF8_LEN {
            return Err(TCharError::TooLong(v.len()));
        }
        let mut buf = [0u8; TCHAR_MAX_UTF8_LEN];
        buf[..v.len()].copy_from_slice(v);
        // Length already bounded by the check above
        // (TCHAR_MAX_UTF8_LEN = 14), so `u8::try_from` always succeeds.
        let len_u8 = u8::try_from(v.len()).unwrap_or(0);
        Ok(Self::Utf8(buf, len_u8))
    }

    /// Append a `Utf8` `TChar` for at most [`TCHAR_MAX_UTF8_LEN`] bytes to
    /// `out`, with no table.
    ///
    /// Equivalent to `out.push(TChar::from_inline_bytes(v)?)`, but the inline
    /// buffer is filled in the vector's own storage. Building the value on the
    /// stack first and then moving it in reads the 16-byte value back with wide
    /// loads right after the bytes were written with narrow stores, which the
    /// CPU cannot forward; that stall dominated converting text to `TChar`s.
    ///
    /// # Errors
    /// Returns an error, leaving `out` unchanged, if the slice is empty or
    /// longer than [`TCHAR_MAX_UTF8_LEN`] bytes.
    pub fn push_inline_bytes(out: &mut Vec<Self>, v: &[u8]) -> Result<(), TCharError> {
        if v.is_empty() {
            return Err(TCharError::EmptyTChar);
        }
        if v.len() > TCHAR_MAX_UTF8_LEN {
            return Err(TCharError::TooLong(v.len()));
        }
        // Length already bounded by the check above
        // (TCHAR_MAX_UTF8_LEN = 14), so `u8::try_from` always succeeds.
        let len_u8 = u8::try_from(v.len()).unwrap_or(0);
        out.push(Self::Utf8([0u8; TCHAR_MAX_UTF8_LEN], len_u8));
        if let Some(Self::Utf8(buf, _)) = out.last_mut() {
            buf[..v.len()].copy_from_slice(v);
        }
        Ok(())
    }

    /// Append the `TChar` for one grapheme cluster to `out`, choosing the
    /// variant as [`Self::from_cluster`] does but writing a `Utf8` character in
    /// place (see [`Self::push_inline_bytes`]).
    ///
    /// Infallible: a cluster the table cannot hold is stored as U+FFFD by
    /// [`Self::from_cluster`].
    #[cfg(any(test, feature = "test-utils"))]
    fn push_grapheme(out: &mut Vec<Self>, g: &str, table: &mut ClusterTable) {
        let bytes = g.as_bytes();
        if let [b] = bytes {
            out.push(Self::new_from_single_char(*b));
            return;
        }
        if (2..=TCHAR_MAX_UTF8_LEN).contains(&bytes.len())
            && Self::push_inline_bytes(out, bytes).is_ok()
        {
            return;
        }
        out.push(Self::from_cluster(g, table));
    }

    #[must_use]
    pub const fn to_u8(&self) -> u8 {
        match self {
            Self::Ascii(c) => *c,
            _ => 0,
        }
    }

    /// Convert a byte slice to a vector of `TChar`s by splitting on
    /// grapheme cluster boundaries. Clusters longer than
    /// [`TCHAR_MAX_UTF8_LEN`] are interned in `table`.
    ///
    /// Test support, available with the `test-utils` feature: this segments by
    /// pure UAX #29, without the terminal rules (discarded code points,
    /// zero-width attachment, the cell byte cap). The terminal segments with
    /// `unicode_cells::Segmenter`, and nothing in production calls this.
    ///
    /// A cluster longer than
    /// [`MAX_CLUSTER_BYTES`](crate::buffer_states::cluster_table::MAX_CLUSTER_BYTES),
    /// or one the full table refuses, is stored as U+FFFD.
    ///
    /// # Errors
    /// Returns an error if the slice is not valid UTF-8. That check is the
    /// only way this can fail; use [`Self::from_str_lossy`] when the text is
    /// already a `str`.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn from_vec(v: &[u8], table: &mut ClusterTable) -> Result<Vec<Self>, TCharError> {
        Ok(Self::from_str_lossy(std::str::from_utf8(v)?, table))
    }

    /// Convert a string to a vector of `TChar` by splitting on grapheme
    /// cluster boundaries, without ever failing.
    ///
    /// Test support, available with the `test-utils` feature: this segments by
    /// pure UAX #29, without the terminal rules (discarded code points,
    /// zero-width attachment, the cell byte cap). The terminal segments with
    /// `unicode_cells::Segmenter`, and nothing in production calls this.
    ///
    /// A grapheme longer than
    /// [`MAX_CLUSTER_BYTES`](crate::buffer_states::cluster_table::MAX_CLUSTER_BYTES),
    /// or one a full table refuses, is stored as U+FFFD (the one cell) and the
    /// rest of the string is converted normally.
    #[must_use]
    #[cfg(any(test, feature = "test-utils"))]
    pub fn from_str_lossy(s: &str, table: &mut ClusterTable) -> Vec<Self> {
        // Fast path: if the string is pure ASCII, each byte is one grapheme.
        if s.is_ascii() {
            return s.bytes().map(Self::new_from_single_char).collect();
        }

        let graphemes = unicode_cells::graphemes(s);
        let mut out = Vec::with_capacity(graphemes.size_hint().0);
        for g in graphemes {
            Self::push_grapheme(&mut out, g, table);
        }
        out
    }
}

/// The adapter behind [`TChar::display_with`].
struct TCharDisplay<'a, T: ?Sized> {
    ch: &'a TChar,
    table: &'a T,
}

impl<T: ClusterLookup + ?Sized> fmt::Display for TCharDisplay<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.ch {
            TChar::Ascii(c) => match c {
                0x00..=0x1F => write!(f, "0x{c:02X}"),
                _ => write!(f, "{}", char::from(*c)),
            },
            TChar::Utf8(buf, len) => {
                let bytes = &buf[..usize::from(*len)];
                write!(f, "{}", std::str::from_utf8(bytes).unwrap_or(""))
            }
            TChar::Cluster(id) => {
                f.write_str(self.table.cluster_str(*id).unwrap_or(REPLACEMENT_CHARACTER))
            }
            TChar::Space => write!(f, " "),
            TChar::NewLine => writeln!(f),
        }
    }
}

impl From<u8> for TChar {
    fn from(c: u8) -> Self {
        Self::new_from_single_char(c)
    }
}

impl From<char> for TChar {
    fn from(c: char) -> Self {
        if c.is_ascii() {
            // single-byte fast path; `is_ascii()` guarantees `c as u32 <= 127`
            // so `u8::try_from` always succeeds.
            Self::new_from_single_char(u8::try_from(u32::from(c)).unwrap_or(0))
        } else {
            // non-ASCII: encode as UTF-8 scalar into the inline buffer
            let mut buf = [0u8; TCHAR_MAX_UTF8_LEN];
            let s = c.encode_utf8(&mut buf[..4]); // max 4 bytes for a single scalar
            let len = s.len();
            // `len` is at most 4 (UTF-8 scalar), so `u8::try_from` always succeeds.
            let len_u8 = u8::try_from(len).unwrap_or(0);
            Self::Utf8(buf, len_u8)
        }
    }
}

impl PartialEq<u8> for TChar {
    fn eq(&self, other: &u8) -> bool {
        match self {
            Self::Ascii(c) => c == other,
            Self::Space => *other == 32,
            Self::NewLine => *other == 10,
            Self::Utf8(..) | Self::Cluster(_) => false,
        }
    }
}

/// Compares the bytes a `Utf8` character holds inline. A `Cluster` never
/// equals a byte vector: its text is in a table this comparison cannot see.
impl PartialEq<Vec<u8>> for TChar {
    fn eq(&self, other: &Vec<u8>) -> bool {
        match self {
            Self::Utf8(buf, len) => &buf[..usize::from(*len)] == other.as_slice(),
            _ => false,
        }
    }
}

impl PartialEq<Self> for TChar {
    fn eq(&self, other: &Self) -> bool {
        match self {
            Self::Ascii(c) => match other {
                Self::Ascii(o) => c == o,
                _ => false,
            },
            Self::Utf8(buf, len) => match other {
                Self::Utf8(obuf, olen) => {
                    len == olen && buf[..usize::from(*len)] == obuf[..usize::from(*len)]
                }
                _ => false,
            },
            Self::Cluster(id) => match other {
                Self::Cluster(o) => id == o,
                _ => false,
            },
            Self::Space => matches!(other, Self::Space),
            Self::NewLine => matches!(other, Self::NewLine),
        }
    }
}

impl Hash for TChar {
    fn hash<H: Hasher>(&self, state: &mut H) {
        core::mem::discriminant(self).hash(state);
        match self {
            Self::Ascii(c) => c.hash(state),
            Self::Utf8(buf, len) => buf[..usize::from(*len)].hash(state),
            Self::Cluster(id) => id.hash(state),
            Self::Space | Self::NewLine => {}
        }
    }
}

// Compile-time assertion: TChar must remain 16 bytes. The `Utf8` variant fills
// it exactly (1 discriminant + 14 inline bytes + 1 length byte); the `Cluster`
// id is four bytes and fits beside the discriminant. If a code change causes
// the layout to grow, this assertion will fail at compile time.
const _: () = assert!(
    core::mem::size_of::<TChar>() == 16,
    "TChar size changed — expected 16 bytes"
);
#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer_states::cluster_table::MAX_CLUSTER_BYTES;

    /// A table to resolve text against in tests that need no cluster.
    fn no_table() -> ClusterTable {
        ClusterTable::new()
    }

    // ── first_char_with ─────────────────────────────────────────────

    #[test]
    fn first_char_covers_every_variant() {
        let mut table = ClusterTable::new();
        let cluster = TChar::from_cluster(
            "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
            &mut table,
        );
        assert!(matches!(cluster, TChar::Cluster(_)));
        assert_eq!(TChar::Ascii(b'a').first_char_with(&table), Some('a'));
        assert_eq!(TChar::Space.first_char_with(&table), Some(' '));
        assert_eq!(TChar::NewLine.first_char_with(&table), None);
        assert_eq!(TChar::from('é').first_char_with(&table), Some('é'));
        assert_eq!(cluster.first_char_with(&table), Some('e'));
    }

    #[test]
    fn first_char_of_an_unknown_cluster_or_invalid_bytes_is_the_replacement() {
        let mut table = ClusterTable::new();
        let cluster = TChar::from_cluster(
            "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
            &mut table,
        );
        assert_eq!(
            cluster.first_char_with(&no_table()),
            Some(char::REPLACEMENT_CHARACTER)
        );
        let mut buf = [0_u8; TCHAR_MAX_UTF8_LEN];
        buf[0] = 0xFF;
        let invalid = TChar::Utf8(buf, 1);
        assert_eq!(
            invalid.first_char_with(&no_table()),
            Some(char::REPLACEMENT_CHARACTER)
        );
    }

    // ── is_selection_blank ──────────────────────────────────────────

    #[test]
    fn selection_blank_is_either_stored_form_of_a_space_and_nothing_else() {
        assert!(TChar::Space.is_selection_blank());
        assert!(TChar::Ascii(b' ').is_selection_blank());
        assert!(!TChar::Ascii(b'a').is_selection_blank());
        assert!(!TChar::Ascii(b'\t').is_selection_blank());
        assert!(!TChar::from('é').is_selection_blank());
        assert!(!TChar::NewLine.is_selection_blank());
    }

    // ── From<char> ──────────────────────────────────────────────────

    #[test]
    fn from_non_ascii_char_creates_utf8() {
        let t = TChar::from('é');
        // 'é' is U+00E9, encoded as 0xC3 0xA9 in UTF-8
        assert!(matches!(t, TChar::Utf8(_, _)));
        assert_eq!(t.as_bytes_with(&no_table()), "é".as_bytes());
    }

    #[test]
    fn from_ascii_char_creates_ascii_variant() {
        let t = TChar::from('A');
        assert_eq!(t, TChar::Ascii(b'A'));
    }

    #[test]
    fn from_space_char_creates_space() {
        let t = TChar::from(' ');
        assert_eq!(t, TChar::Space);
    }

    #[test]
    fn from_newline_char_creates_newline() {
        let t = TChar::from('\n');
        assert_eq!(t, TChar::NewLine);
    }

    // ── natural_width() ─────────────────────────────────────────────

    #[test]
    fn natural_width_ascii_and_space_are_single() {
        assert_eq!(TChar::Ascii(b'A').natural_width(), CellWidth::Single);
        assert_eq!(TChar::Space.natural_width(), CellWidth::Single);
    }

    #[test]
    fn natural_width_newline_is_single() {
        assert_eq!(TChar::NewLine.natural_width(), CellWidth::Single);
    }

    #[test]
    fn natural_width_utf8_ascii_equivalent() {
        let t = TChar::from('A');
        assert_eq!(t.natural_width(), CellWidth::Single);
    }

    #[test]
    fn natural_width_star_unicode() {
        // '★' (U+2605 BLACK STAR) is a single-width character
        let t = TChar::from('★');
        assert!(matches!(t, TChar::Utf8(_, _)));
        assert_eq!(t.natural_width(), CellWidth::Single);
    }

    #[test]
    fn natural_width_wide_cjk_char() {
        // '中' (U+4E2D) is a full-width (2) CJK character
        let t = TChar::from('中');
        assert_eq!(t.natural_width(), CellWidth::Double);
    }

    #[test]
    fn natural_width_applies_the_variation_selector_effect_to_inline_text() {
        // U+2764 is one column; with VS16 the cluster is two, and it fits inline.
        let mut table = ClusterTable::new();
        let t = TChar::from_cluster("\u{2764}\u{FE0F}", &mut table);
        assert!(matches!(t, TChar::Utf8(..)));
        assert_eq!(t.natural_width(), CellWidth::Double);
    }

    #[test]
    fn natural_width_of_invalid_inline_bytes_is_single() {
        let t = TChar::from_inline_bytes(&[0xFF, 0xFE]).unwrap();
        assert_eq!(t.natural_width(), CellWidth::Single);
    }

    // ── to_u8() ─────────────────────────────────────────────────────

    #[test]
    fn to_u8_ascii_returns_byte() {
        assert_eq!(TChar::Ascii(b'Z').to_u8(), b'Z');
    }

    #[test]
    fn to_u8_space_returns_zero() {
        assert_eq!(TChar::Space.to_u8(), 0);
    }

    #[test]
    fn to_u8_newline_returns_zero() {
        assert_eq!(TChar::NewLine.to_u8(), 0);
    }

    #[test]
    fn to_u8_utf8_returns_zero() {
        let t = TChar::from('é');
        assert_eq!(t.to_u8(), 0);
    }

    // ── display_with ────────────────────────────────────────────────

    #[test]
    fn display_control_char() {
        // ASCII 0x01 should display as "0x01"
        let t = TChar::Ascii(0x01);
        assert_eq!(format!("{}", t.display_with(&no_table())), "0x01");
    }

    #[test]
    fn display_printable_ascii() {
        let t = TChar::Ascii(b'H');
        assert_eq!(format!("{}", t.display_with(&no_table())), "H");
    }

    #[test]
    fn display_utf8_char() {
        let t = TChar::from('é');
        assert_eq!(format!("{}", t.display_with(&no_table())), "é");
    }

    #[test]
    fn display_space() {
        let t = TChar::Space;
        assert_eq!(format!("{}", t.display_with(&no_table())), " ");
    }

    #[test]
    fn display_newline() {
        let t = TChar::NewLine;
        assert_eq!(format!("{}", t.display_with(&no_table())), "\n");
    }

    // ── PartialEq<Self> for Utf8 ────────────────────────────────────

    #[test]
    fn partial_eq_same_utf8() {
        let a = TChar::from('é');
        let b = TChar::from('é');
        assert_eq!(a, b);
    }

    #[test]
    fn partial_eq_different_utf8() {
        let a = TChar::from('é');
        let b = TChar::from('ü');
        assert_ne!(a, b);
    }

    #[test]
    fn partial_eq_utf8_vs_ascii_is_false() {
        let a = TChar::from('é');
        let b = TChar::Ascii(b'e');
        assert_ne!(a, b);
    }

    // ── PartialEq<Vec<u8>> ──────────────────────────────────────────

    #[test]
    fn partial_eq_vec_u8_utf8_matching() {
        let t = TChar::from('é');
        let bytes = "é".as_bytes().to_vec();
        assert_eq!(t, bytes);
    }

    #[test]
    fn partial_eq_vec_u8_utf8_non_matching() {
        let t = TChar::from('é');
        let bytes = "ü".as_bytes().to_vec();
        assert_ne!(t, bytes);
    }

    #[test]
    fn partial_eq_vec_u8_ascii_is_false() {
        let t = TChar::Ascii(b'A');
        let bytes = vec![b'A'];
        assert!(t != bytes, "Ascii variant never matches Vec<u8>");
    }

    #[test]
    fn partial_eq_vec_u8_space_is_false() {
        let t = TChar::Space;
        let bytes = vec![b' '];
        assert!(t != bytes, "Space variant never matches Vec<u8>");
    }

    #[test]
    fn partial_eq_vec_u8_newline_is_false() {
        let t = TChar::NewLine;
        let bytes = vec![b'\n'];
        assert!(t != bytes, "NewLine variant never matches Vec<u8>");
    }

    #[test]
    fn partial_eq_vec_u8_cluster_is_false() {
        let mut table = ClusterTable::new();
        let s = cluster_of_len(17);
        let t = TChar::from_cluster(&s, &mut table);
        assert!(t != s.as_bytes().to_vec(), "a Cluster's text is not inline");
    }

    // ── as_bytes_with() / inline_bytes() ────────────────────────────

    #[test]
    fn as_bytes_space() {
        assert_eq!(TChar::Space.as_bytes_with(&no_table()), b" ");
    }

    #[test]
    fn as_bytes_newline() {
        assert_eq!(TChar::NewLine.as_bytes_with(&no_table()), b"\n");
    }

    #[test]
    fn as_bytes_ascii() {
        assert_eq!(TChar::Ascii(b'Z').as_bytes_with(&no_table()), b"Z");
    }

    #[test]
    fn as_bytes_utf8() {
        let t = TChar::from('é');
        assert_eq!(t.as_bytes_with(&no_table()), "é".as_bytes());
    }

    #[test]
    fn inline_bytes_of_inline_variants() {
        assert_eq!(TChar::Ascii(b'Z').inline_bytes(), Some(&b"Z"[..]));
        assert_eq!(TChar::Space.inline_bytes(), Some(&b" "[..]));
        assert_eq!(TChar::NewLine.inline_bytes(), Some(&b"\n"[..]));
        assert_eq!(TChar::from('é').inline_bytes(), Some("é".as_bytes()));
    }

    #[test]
    fn inline_bytes_of_cluster_is_none() {
        let mut table = ClusterTable::new();
        let t = TChar::from_cluster(&cluster_of_len(20), &mut table);
        assert_eq!(t.inline_bytes(), None);
    }

    // ── new_from_many_chars() error paths ───────────────────────────

    #[test]
    fn new_from_many_chars_empty_returns_error() {
        let result = TChar::new_from_many_chars(b"", &mut no_table());
        assert!(result.is_err(), "empty slice should return error");
    }

    #[test]
    fn new_from_many_chars_over_inline_becomes_cluster() {
        let mut table = ClusterTable::new();
        let long = vec![b'a'; TCHAR_MAX_UTF8_LEN + 3];
        let t = TChar::new_from_many_chars(&long, &mut table).unwrap();
        assert!(matches!(t, TChar::Cluster(_)), "17 bytes is a Cluster");
        assert_eq!(t.as_bytes_with(&table), long.as_slice());
    }

    #[test]
    fn new_from_many_chars_max_cluster_len_succeeds() {
        let mut table = ClusterTable::new();
        let data = vec![b'a'; MAX_CLUSTER_BYTES];
        let t = TChar::new_from_many_chars(&data, &mut table).unwrap();
        assert!(matches!(t, TChar::Cluster(_)));
        assert_eq!(t.as_bytes_with(&table), data.as_slice());
    }

    #[test]
    fn new_from_many_chars_over_cluster_cap_is_replacement() {
        let mut table = ClusterTable::new();
        let data = vec![b'a'; MAX_CLUSTER_BYTES + 1];
        let t = TChar::new_from_many_chars(&data, &mut table).unwrap();
        assert_eq!(t, TChar::from('\u{FFFD}'));
        assert!(table.is_empty(), "a refused cluster leaves the table alone");
    }

    // ── from_vec() ──────────────────────────────────────────────────

    #[test]
    fn from_vec_ascii_fast_path() {
        let bytes = b"Hello";
        let tchars = TChar::from_vec(bytes, &mut no_table()).unwrap();
        assert_eq!(tchars.len(), 5);
        assert_eq!(tchars[0], TChar::Ascii(b'H'));
        assert_eq!(tchars[4], TChar::Ascii(b'o'));
    }

    #[test]
    fn from_vec_unicode_path() {
        let bytes = "héllo".as_bytes();
        let tchars = TChar::from_vec(bytes, &mut no_table()).unwrap();
        // 'h', 'é' (2 bytes), 'l', 'l', 'o' → 5 grapheme clusters
        assert_eq!(tchars.len(), 5);
    }

    #[test]
    fn from_vec_space_in_ascii() {
        let bytes = b"a b";
        let tchars = TChar::from_vec(bytes, &mut no_table()).unwrap();
        assert_eq!(tchars[1], TChar::Space);
    }

    #[test]
    fn from_vec_newline_in_ascii() {
        let bytes = b"a\nb";
        let tchars = TChar::from_vec(bytes, &mut no_table()).unwrap();
        assert_eq!(tchars[1], TChar::NewLine);
    }

    #[test]
    fn from_vec_invalid_utf8_returns_err() {
        let bytes = &[0x80, 0x81]; // invalid UTF-8
        let result = TChar::from_vec(bytes, &mut no_table());
        assert!(result.is_err(), "invalid UTF-8 should return error");
    }

    // ── from_str_lossy(): short strings ─────────────────────────────

    #[test]
    fn from_str_lossy_ascii_fast_path() {
        let tchars = TChar::from_str_lossy("Hi!", &mut no_table());
        assert_eq!(tchars.len(), 3);
        assert_eq!(tchars[0], TChar::Ascii(b'H'));
    }

    #[test]
    fn from_str_lossy_unicode_path() {
        let tchars = TChar::from_str_lossy("héllo", &mut no_table());
        assert_eq!(tchars.len(), 5);
    }

    #[test]
    fn from_str_lossy_space() {
        let tchars = TChar::from_str_lossy(" ", &mut no_table());
        assert_eq!(tchars.len(), 1);
        assert_eq!(tchars[0], TChar::Space);
    }

    // ── from_str_lossy() ────────────────────────────────────────────

    #[test]
    fn from_str_lossy_keeps_text_around_an_over_inline_grapheme() {
        let mut table = ClusterTable::new();
        let g = cluster_of_len(40);
        let text = format!("a{g}b");
        let out = TChar::from_str_lossy(&text, &mut table);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], TChar::Ascii(b'a'));
        assert!(matches!(out[1], TChar::Cluster(_)));
        assert_eq!(out[1].as_bytes_with(&table), g.as_bytes());
        assert_eq!(out[2], TChar::Ascii(b'b'));
    }

    #[test]
    fn from_str_lossy_replaces_an_over_cap_grapheme_and_keeps_the_rest() {
        let mut table = ClusterTable::new();
        let g = cluster_of_len(MAX_CLUSTER_BYTES + 1);
        assert!(g.len() > MAX_CLUSTER_BYTES);
        let text = format!("a{g}b");
        let out = TChar::from_str_lossy(&text, &mut table);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], TChar::Ascii(b'a'));
        assert_eq!(out[1], TChar::from('\u{FFFD}'));
        assert_eq!(out[2], TChar::Ascii(b'b'));
    }

    // ── PartialEq<u8>: Utf8 arm returns false ───────────────────────

    #[test]
    fn partial_eq_u8_utf8_is_false() {
        let t = TChar::from('é');
        assert!(!(t == b'e'), "Utf8 variant should never equal a u8");
    }

    #[test]
    fn partial_eq_u8_space_matches_32() {
        assert_eq!(TChar::Space, 32u8);
    }

    #[test]
    fn partial_eq_u8_newline_matches_10() {
        assert_eq!(TChar::NewLine, 10u8);
    }

    #[test]
    fn partial_eq_u8_space_does_not_match_other() {
        assert!(!(TChar::Space == b'A'));
    }

    #[test]
    fn partial_eq_u8_newline_does_not_match_other() {
        assert!(!(TChar::NewLine == b'A'));
    }

    // ── PartialEq<Self>: cross-variant comparisons ───────────────────

    #[test]
    fn partial_eq_self_ascii_vs_space_is_false() {
        assert_ne!(TChar::Ascii(b' '), TChar::Space);
    }

    #[test]
    fn partial_eq_self_space_vs_newline_is_false() {
        assert_ne!(TChar::Space, TChar::NewLine);
    }

    #[test]
    fn partial_eq_self_utf8_vs_space_is_false() {
        let t = TChar::from('é');
        assert_ne!(t, TChar::Space);
    }

    #[test]
    fn partial_eq_self_utf8_different_lengths() {
        // Two Utf8 variants with different lengths should not be equal.
        let a = TChar::new_from_many_chars("é".as_bytes(), &mut no_table()).unwrap();
        let b = TChar::new_from_many_chars("中".as_bytes(), &mut no_table()).unwrap();
        assert_ne!(a, b);
    }

    // ── Cluster ─────────────────────────────────────────────────────

    /// A single grapheme cluster of exactly `len` bytes: a base character
    /// (1-byte `a` for odd lengths, 2-byte `é` for even) followed by U+0301
    /// combining acute accents (2 bytes each).
    fn cluster_of_len(len: usize) -> String {
        let mut s = String::from(if len % 2 == 1 { "a" } else { "\u{00E9}" });
        while s.len() < len {
            s.push('\u{0301}');
        }
        assert_eq!(s.len(), len);
        s
    }

    #[test]
    fn from_cluster_picks_variant_by_length() {
        let mut table = ClusterTable::new();
        assert_eq!(TChar::from_cluster("a", &mut table), TChar::Ascii(b'a'));
        assert_eq!(TChar::from_cluster(" ", &mut table), TChar::Space);
        assert_eq!(TChar::from_cluster("\n", &mut table), TChar::NewLine);
        assert!(matches!(
            TChar::from_cluster("é", &mut table),
            TChar::Utf8(_, 2)
        ));
        let at_limit = cluster_of_len(TCHAR_MAX_UTF8_LEN);
        assert!(matches!(
            TChar::from_cluster(&at_limit, &mut table),
            TChar::Utf8(_, 14)
        ));
        assert!(table.is_empty(), "inline text never touches the table");
        let over = cluster_of_len(TCHAR_MAX_UTF8_LEN + 1);
        assert!(matches!(
            TChar::from_cluster(&over, &mut table),
            TChar::Cluster(_)
        ));
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn multicell_text_that_fits_inline_is_stored_as_ordinary_text_is() {
        let mut table = ClusterTable::new();
        let at_inline_limit = cluster_of_len(TCHAR_MAX_UTF8_LEN);
        for text in ["", "a", " ", "\u{e9}", at_inline_limit.as_str()] {
            let ordinary = TChar::from_cluster(text, &mut ClusterTable::new());
            assert_eq!(
                TChar::from_multicell_text(text, &mut table),
                Some(ordinary),
                "{text:?}"
            );
        }
        assert!(table.is_empty(), "inline text never reaches the table");
    }

    #[test]
    fn multicell_text_over_the_inline_size_is_interned_under_the_multicell_cap() {
        use crate::buffer_states::cluster_table::MAX_MULTICELL_TEXT_BYTES;
        let mut table = ClusterTable::new();

        let over_inline = cluster_of_len(TCHAR_MAX_UTF8_LEN + 1);
        let short = TChar::from_multicell_text(&over_inline, &mut table).unwrap();
        assert!(matches!(short, TChar::Cluster(_)));
        assert_eq!(short.as_bytes_with(&table), over_inline.as_bytes());

        let at_cap = "x".repeat(MAX_MULTICELL_TEXT_BYTES);
        let long = TChar::from_multicell_text(&at_cap, &mut table).unwrap();
        assert_eq!(long.as_bytes_with(&table), at_cap.as_bytes());
        assert_eq!(table.multicell_byte_len(), over_inline.len() + at_cap.len());
        assert_eq!(table.byte_len(), 0);
    }

    #[test]
    fn multicell_text_over_the_cap_is_refused_not_replaced() {
        use crate::buffer_states::cluster_table::MAX_MULTICELL_TEXT_BYTES;
        let mut table = ClusterTable::new();
        let past_cap = "x".repeat(MAX_MULTICELL_TEXT_BYTES + 1);
        assert_eq!(TChar::from_multicell_text(&past_cap, &mut table), None);
        assert!(table.is_empty());
    }

    #[test]
    fn multicell_text_is_refused_when_the_multicell_budget_is_full() {
        use crate::buffer_states::cluster_table::{
            MAX_MULTICELL_TABLE_BYTES, MAX_MULTICELL_TEXT_BYTES,
        };
        let mut table = ClusterTable::new();
        for n in 0..MAX_MULTICELL_TABLE_BYTES / MAX_MULTICELL_TEXT_BYTES {
            let mut text = format!("{n:08}");
            text.push_str(&"y".repeat(MAX_MULTICELL_TEXT_BYTES - text.len()));
            assert!(TChar::from_multicell_text(&text, &mut table).is_some());
        }
        assert_eq!(
            TChar::from_multicell_text(&"z".repeat(64), &mut table),
            None
        );
        // Text that fits inline needs no table room.
        assert_eq!(
            TChar::from_multicell_text("ok", &mut table),
            Some(TChar::Utf8(
                {
                    let mut buf = [0u8; TCHAR_MAX_UTF8_LEN];
                    buf[..2].copy_from_slice(b"ok");
                    buf
                },
                2
            ))
        );
    }

    /// A table whose block-text budget is held in full.
    fn table_with_full_block_budget() -> ClusterTable {
        use crate::buffer_states::cluster_table::{
            MAX_MULTICELL_TABLE_BYTES, MAX_MULTICELL_TEXT_BYTES,
        };
        let mut table = ClusterTable::new();
        for n in 0..MAX_MULTICELL_TABLE_BYTES / MAX_MULTICELL_TEXT_BYTES {
            let mut text = format!("{n:08}");
            text.push_str(&"y".repeat(MAX_MULTICELL_TEXT_BYTES - text.len()));
            assert!(TChar::from_multicell_text(&text, &mut table).is_some());
        }
        table
    }

    #[test]
    fn block_text_the_table_has_no_room_for_is_replaced_not_refused() {
        let mut table = table_with_full_block_budget();
        let replaced = TChar::from_block_text(&"z".repeat(64), &mut table).unwrap();
        assert_eq!(replaced.as_bytes_with(&table), "\u{FFFD}".as_bytes());
        assert!(
            matches!(replaced, TChar::Utf8(..)),
            "the substitute is inline, so it needs no room"
        );
    }

    #[test]
    fn block_text_that_the_table_refuses_for_itself_is_still_refused() {
        use crate::buffer_states::cluster_table::MAX_MULTICELL_TEXT_BYTES;
        let mut table = table_with_full_block_budget();
        let past_cap = "x".repeat(MAX_MULTICELL_TEXT_BYTES + 1);
        assert_eq!(TChar::from_block_text(&past_cap, &mut table), None);
        let mut empty_table = ClusterTable::new();
        assert_eq!(TChar::from_block_text(&past_cap, &mut empty_table), None);
    }

    #[test]
    fn block_text_with_room_is_stored_exactly_as_multicell_text_is() {
        let mut a = ClusterTable::new();
        let mut b = ClusterTable::new();
        for text in ["", "a", "\u{e9}", &"q".repeat(64)] {
            assert_eq!(
                TChar::from_block_text(text, &mut a),
                TChar::from_multicell_text(text, &mut b),
                "{text:?}"
            );
        }
    }

    #[test]
    fn from_cluster_empty_is_space() {
        assert_eq!(TChar::from_cluster("", &mut no_table()), TChar::Space);
    }

    #[test]
    fn cluster_round_trips_through_the_table() {
        let mut table = ClusterTable::new();
        for len in [15usize, 17, 64, 256] {
            let s = cluster_of_len(len);
            let t = TChar::from_cluster(&s, &mut table);
            assert!(matches!(t, TChar::Cluster(_)), "len {len} must be Cluster");
            assert_eq!(t.as_bytes_with(&table), s.as_bytes(), "len {len}");
            assert_eq!(format!("{}", t.display_with(&table)), s, "len {len}");
            assert_eq!(t.as_bytes_with(&table.view()), s.as_bytes(), "len {len}");
            assert_ne!(t, b'a');
        }
    }

    #[test]
    fn cluster_over_entry_cap_becomes_replacement_character() {
        use crate::buffer_states::cluster_table::MAX_CLUSTER_BYTES;
        let mut table = ClusterTable::new();
        let at_cap = TChar::from_cluster(&cluster_of_len(MAX_CLUSTER_BYTES), &mut table);
        assert!(matches!(at_cap, TChar::Cluster(_)));
        let over = TChar::from_cluster(&cluster_of_len(MAX_CLUSTER_BYTES + 1), &mut table);
        assert!(matches!(over, TChar::Utf8(_, 3)));
        assert_eq!(over.as_bytes_with(&table), "\u{FFFD}".as_bytes());
        assert_eq!(table.len(), 1, "the refused cluster is not stored");
    }

    #[test]
    fn same_cluster_twice_is_the_same_tchar() {
        let mut table = ClusterTable::new();
        let s = cluster_of_len(17);
        let a = TChar::from_cluster(&s, &mut table);
        let bytes = table.byte_len();
        let b = TChar::from_cluster(&s, &mut table);
        assert_eq!(a, b);
        assert_eq!(table.byte_len(), bytes);
    }

    #[test]
    fn cluster_copy_equals_original() {
        let mut table = ClusterTable::new();
        let t = TChar::from_cluster(&cluster_of_len(64), &mut table);
        let c = t;
        assert_eq!(t, c);
    }

    #[test]
    fn cluster_natural_width_matches_the_segmentation_width_without_a_table() {
        let mut table = ClusterTable::new();
        let narrow = TChar::from_cluster(&cluster_of_len(64), &mut table);
        assert_eq!(narrow.natural_width(), CellWidth::Single);
        // A wide base followed by marks: still two columns.
        let wide_text = format!("\u{4E2D}{}", "\u{0301}".repeat(8));
        assert!(wide_text.len() > TCHAR_MAX_UTF8_LEN);
        let wide = TChar::from_cluster(&wide_text, &mut table);
        assert_eq!(wide.natural_width(), CellWidth::Double);
    }

    #[test]
    fn cluster_natural_width_is_the_first_code_point_not_the_sum() {
        let mut table = ClusterTable::new();
        // Five wide scalars sum to ten columns, but a cell is at most two.
        let s = "\u{4E2D}".repeat(5);
        assert!(s.len() > TCHAR_MAX_UTF8_LEN);
        let t = TChar::from_cluster(&s, &mut table);
        assert_eq!(t.natural_width(), CellWidth::Double);
    }

    #[test]
    fn cluster_natural_width_applies_the_variation_selector_effect() {
        let mut table = ClusterTable::new();
        let text = format!("\u{2764}\u{FE0F}{}", "\u{0301}".repeat(8));
        assert!(text.len() > TCHAR_MAX_UTF8_LEN);
        let t = TChar::from_cluster(&text, &mut table);
        assert_eq!(t.natural_width(), CellWidth::Double);
    }

    #[test]
    fn cluster_equality_is_by_content() {
        let mut table = ClusterTable::new();
        let a = TChar::from_cluster(&cluster_of_len(17), &mut table);
        let b = TChar::from_cluster(&cluster_of_len(17), &mut table);
        let c = TChar::from_cluster(&cluster_of_len(19), &mut table);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, TChar::Space);
    }

    #[test]
    fn cluster_hash_agrees_with_eq() {
        use std::collections::hash_map::DefaultHasher;
        fn hash_of(t: &TChar) -> u64 {
            let mut h = DefaultHasher::new();
            t.hash(&mut h);
            h.finish()
        }
        let mut table = ClusterTable::new();
        let a = TChar::from_cluster(&cluster_of_len(17), &mut table);
        let b = TChar::from_cluster(&cluster_of_len(17), &mut table);
        assert_eq!(hash_of(&a), hash_of(&b));
        let u1 = TChar::from('é');
        let u2 = TChar::from('é');
        assert_eq!(hash_of(&u1), hash_of(&u2));
    }

    #[test]
    fn unknown_cluster_id_resolves_to_replacement_character() {
        let t = TChar::Cluster(ClusterId::from_raw(12_345));
        let table = ClusterTable::new();
        assert_eq!(t.as_bytes_with(&table), "\u{FFFD}".as_bytes());
        assert_eq!(format!("{}", t.display_with(&table)), "\u{FFFD}");
        assert_eq!(t.as_bytes_with(&table.view()), "\u{FFFD}".as_bytes());
    }

    #[test]
    fn grapheme_constructor_makes_cluster_for_15_and_16_bytes() {
        let mut table = ClusterTable::new();
        for len in [15usize, 16] {
            let s = cluster_of_len(len);
            let t = TChar::new_from_many_chars(s.as_bytes(), &mut table).unwrap();
            assert!(matches!(t, TChar::Cluster(_)), "len {len} must be Cluster");
            assert_eq!(t.as_bytes_with(&table), s.as_bytes());
            let via_string = TChar::from_str_lossy(&s, &mut table);
            assert_eq!(via_string.len(), 1);
            assert_eq!(via_string[0], t);
        }
    }

    #[test]
    fn grapheme_constructor_accepts_17_bytes_as_cluster() {
        let s = cluster_of_len(17);
        let mut table = ClusterTable::new();
        let t = TChar::new_from_many_chars(s.as_bytes(), &mut table).unwrap();
        assert!(matches!(t, TChar::Cluster(_)));
        assert_eq!(t.as_bytes_with(&table), s.as_bytes());
    }

    #[test]
    fn grapheme_constructor_rejects_invalid_utf8_cluster() {
        let bad = [0xFFu8; 15];
        assert!(matches!(
            TChar::new_from_many_chars(&bad, &mut no_table()),
            Err(TCharError::InvalidUtf8(_))
        ));
    }

    #[test]
    fn cluster_id_packs_index_generation_and_width() {
        let id = ClusterId::new(1234, 77, CellWidth::Double).unwrap();
        assert_eq!(id.index(), 1234);
        assert_eq!(id.generation(), 77);
        assert_eq!(id.width(), CellWidth::Double);
        assert_eq!(ClusterId::from_raw(id.raw()), id);
        let narrow = ClusterId::new(1234, 77, CellWidth::Single).unwrap();
        assert_eq!(narrow.width(), CellWidth::Single);
        assert_eq!(narrow.index(), 1234);
        assert_eq!(narrow.generation(), 77);
        assert!(ClusterId::new(CLUSTER_MAX_INDEX, 0, CellWidth::Single).is_some());
        assert!(ClusterId::new(CLUSTER_MAX_INDEX + 1, 0, CellWidth::Single).is_none());
    }

    #[test]
    fn cluster_id_generation_round_trips_and_is_bounded() {
        for generation in [0, 1, 2, 4095, CLUSTER_MAX_GENERATION] {
            let id = ClusterId::new(CLUSTER_MAX_INDEX, generation, CellWidth::Double).unwrap();
            assert_eq!(id.generation(), generation);
            assert_eq!(id.index(), usize::try_from(CLUSTER_MAX_INDEX).unwrap());
            assert_eq!(id.width(), CellWidth::Double);
        }
        assert!(ClusterId::new(0, CLUSTER_MAX_GENERATION + 1, CellWidth::Single).is_none());
    }

    #[test]
    fn cluster_id_generation_changes_the_raw_value() {
        let a = ClusterId::new(9, 0, CellWidth::Single).unwrap();
        let b = ClusterId::new(9, 1, CellWidth::Single).unwrap();
        assert_ne!(a, b);
        assert_ne!(a.raw(), b.raw());
        assert_eq!(a.index(), b.index());
    }

    #[test]
    fn cluster_id_reads_any_raw_width_of_two_or_more_as_double() {
        // A raw id may carry any value in the width bits; none may panic or
        // read as narrower than it is.
        for bits in 0u32..8 {
            let id = ClusterId::from_raw((bits << CLUSTER_WIDTH_SHIFT) | 5);
            let expected = if bits >= 2 {
                CellWidth::Double
            } else {
                CellWidth::Single
            };
            assert_eq!(id.width(), expected, "width bits {bits}");
            assert_eq!(id.index(), 5);
        }
    }

    #[test]
    fn tchar_is_sixteen_bytes() {
        assert_eq!(core::mem::size_of::<TChar>(), 16);
    }

    #[test]
    fn tchar_is_copy() {
        fn assert_copy<T: Copy>() {}
        assert_copy::<TChar>();
    }

    #[test]
    fn push_inline_bytes_matches_from_inline_bytes() {
        for text in ["é", "あ", "e\u{0301}", "\u{1F600}", "a", " ", "\n"] {
            let mut out = vec![TChar::Ascii(b'x')];
            TChar::push_inline_bytes(&mut out, text.as_bytes()).unwrap();
            assert_eq!(out.len(), 2, "{text:?}");
            assert_eq!(out[0], TChar::Ascii(b'x'));
            assert_eq!(
                out[1],
                TChar::from_inline_bytes(text.as_bytes()).unwrap(),
                "{text:?}"
            );
        }
    }

    #[test]
    fn push_inline_bytes_keeps_a_single_byte_payload_as_utf8() {
        let mut out = Vec::new();
        TChar::push_inline_bytes(&mut out, b" ").unwrap();
        assert!(matches!(out[0], TChar::Utf8(_, 1)));
    }

    #[test]
    fn push_inline_bytes_rejects_bad_lengths_and_leaves_the_vector_unchanged() {
        let mut out = vec![TChar::Space];
        assert!(matches!(
            TChar::push_inline_bytes(&mut out, &[]),
            Err(TCharError::EmptyTChar)
        ));
        assert!(matches!(
            TChar::push_inline_bytes(&mut out, &[b'a'; TCHAR_MAX_UTF8_LEN + 1]),
            Err(TCharError::TooLong(n)) if n == TCHAR_MAX_UTF8_LEN + 1
        ));
        assert_eq!(out, vec![TChar::Space]);
        // The longest inline payload is accepted.
        TChar::push_inline_bytes(&mut out, &[b'a'; TCHAR_MAX_UTF8_LEN]).unwrap();
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn push_inline_bytes_zero_pads_the_unused_tail() {
        let mut out = Vec::new();
        TChar::push_inline_bytes(&mut out, "é".as_bytes()).unwrap();
        let TChar::Utf8(buf, len) = out[0] else {
            panic!("expected Utf8");
        };
        assert_eq!(len, 2);
        assert!(buf[2..].iter().all(|&b| b == 0));
    }

    #[test]
    fn grapheme_conversion_agrees_with_per_grapheme_constructors() {
        // One of every variant the grapheme path can produce: single bytes,
        // a wide scalar, a combining cluster, a 14-byte `Utf8`, and 15- and
        // 16-byte `Cluster`s.
        let c14 = format!("\u{00E9}{}", "\u{0301}".repeat(6));
        let c15 = format!("a{}", "\u{0301}".repeat(7));
        let c16 = format!("\u{00E9}{}", "\u{0301}".repeat(7));
        assert_eq!((c14.len(), c15.len(), c16.len()), (14, 15, 16));
        let text = format!("a b\nあ{c14}{c15}{c16}e\u{0301}");

        let mut table = ClusterTable::new();
        let converted = TChar::from_str_lossy(&text, &mut table);

        let mut reference_table = ClusterTable::new();
        let reference: Vec<TChar> = unicode_cells::graphemes(&text)
            .map(|g| TChar::from_cluster(g, &mut reference_table))
            .collect();
        assert_eq!(converted, reference);
        assert!(matches!(converted[5], TChar::Utf8(_, 14)));
        assert!(matches!(converted[6], TChar::Cluster(_)));
        assert!(matches!(converted[7], TChar::Cluster(_)));
        assert_eq!(table.len(), 2);

        // `from_vec` takes the same path for bytes.
        let from_bytes = TChar::from_vec(text.as_bytes(), &mut ClusterTable::new()).unwrap();
        assert_eq!(from_bytes, reference);
    }
}
