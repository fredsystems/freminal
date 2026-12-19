// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Codepoint coverage index over the system font database.
//!
//! Answering "which installed face can draw this codepoint?" by opening and
//! parsing every face for every query is far too slow on a host with hundreds
//! of fonts. This module parses each face's character map once, up front, and
//! keeps only the covered codepoint ranges, so a query becomes one binary
//! search per face over a few small arrays and never touches the filesystem.
//!
//! The build also records the families whose printable ASCII characters share
//! one advance, which the font picker uses to list fonts the fontdb monospace
//! flag misses.
//!
//! The index stores *where* a face lives (path and collection index), not the
//! face's bytes: the caller loads the matching face lazily, only for the one
//! face that won the lookup.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Instant;

use arc_swap::ArcSwapOption;
use conv2::ValueFrom;
use fontdb::{Database, Source};

/// Largest valid Unicode scalar value, as a `u32`.
///
/// A malformed `cmap` can name codepoints far above this; they can never be
/// looked up through a `char`, so they are dropped while building.
const MAX_CODEPOINT: u32 = 0x0010_FFFF;

/// First codepoint of the block a symbol cmap's characters sit in. swash maps
/// U+0000..=U+00FF onto U+F000..=U+F0FF for such a cmap.
const SYMBOL_BLOCK_START: u32 = 0xF000;

/// Last codepoint of the low block ([`SYMBOL_BLOCK_START`] without its offset)
/// that swash aliases to a symbol cmap's U+F0xx entries.
const SYMBOL_ALIAS_MAX: u32 = 0x00FF;

/// The printable ASCII range, U+0020..=U+007E, whose advances decide whether a
/// face lays out its text on a uniform cell grid.
const PRINTABLE_ASCII: std::ops::RangeInclusive<u32> = 0x20..=0x7E;

/// How many printable ASCII characters (of the 95 in [`PRINTABLE_ASCII`]) a
/// face must map, all with one advance, to count as a uniform-advance face.
const MIN_UNIFORM_ASCII_CHARS: usize = 90;

/// Where a face can be loaded from: the file that holds it and its index
/// inside that file (non-zero only for font collections).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FaceLocator {
    /// Path of the font file, shared between every face of one collection.
    pub path: Arc<Path>,
    /// Index of the face within the file.
    pub index: u32,
}

/// One face and the codepoints its character map covers.
#[derive(Debug)]
struct IndexedFace {
    locator: FaceLocator,
    /// Inclusive `(start, end)` codepoint ranges. Sorted by `start`,
    /// non-overlapping and never adjacent, so the list is already coalesced
    /// and a binary search on it is valid.
    ranges: Box<[(u32, u32)]>,
}

impl IndexedFace {
    /// Whether `cp` falls inside one of this face's ranges.
    fn covers(&self, cp: u32) -> bool {
        // First range whose end reaches `cp`; `cp` is covered only if that
        // range also starts at or before it.
        let idx = self.ranges.partition_point(|&(_, end)| end < cp);
        self.ranges.get(idx).is_some_and(|&(start, _)| start <= cp)
    }
}

/// Accumulates codepoints into coalesced inclusive ranges.
///
/// `swash` enumerates a character map in table order, which is ascending for
/// the common subtable formats but is not guaranteed to be. Consecutive
/// codepoints are folded into a run as they arrive (so memory stays
/// proportional to the number of runs, not the number of codepoints), and any
/// out-of-order run is merged by [`Self::finish`].
#[derive(Debug, Default)]
struct RangeCollector {
    runs: Vec<(u32, u32)>,
    current: Option<(u32, u32)>,
}

impl RangeCollector {
    fn push(&mut self, cp: u32) {
        if cp > MAX_CODEPOINT {
            return;
        }
        match self.current {
            Some((start, end)) if cp == end.saturating_add(1) => {
                self.current = Some((start, cp));
            }
            Some((_, end)) if cp == end => {}
            Some(run) => {
                self.runs.push(run);
                self.current = Some((cp, cp));
            }
            None => self.current = Some((cp, cp)),
        }
    }

    /// Take over every run of `other`, to be merged with this collector's by
    /// [`Self::finish`].
    fn extend(&mut self, other: Self) {
        self.runs.extend(other.runs);
        self.runs.extend(other.current);
    }

    /// Sort the runs and merge any that overlap or touch.
    fn finish(mut self) -> Box<[(u32, u32)]> {
        if let Some(run) = self.current.take() {
            self.runs.push(run);
        }
        self.runs.sort_unstable();

        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(self.runs.len());
        for (start, end) in self.runs {
            match merged.last_mut() {
                Some((_, last_end)) if start <= last_end.saturating_add(1) => {
                    *last_end = (*last_end).max(end);
                }
                _ => merged.push((start, end)),
            }
        }
        merged.into_boxed_slice()
    }
}

/// The printable ASCII characters a face's character map lists directly.
///
/// swash's `Charmap::map` answers U+0000..=U+00FF through an alias onto the
/// U+F000 block for a symbol cmap, and its `enumerate` never lists that alias.
/// A symbol-encoded face draws no text with those characters, so only the ones
/// `enumerate` lists count as mapped. Bit `n` is set when code point `n` was
/// listed; every printable ASCII code point is below 128.
#[derive(Debug, Default, Clone, Copy)]
struct DirectAscii(u128);

impl DirectAscii {
    /// Note that `enumerate` listed `cp` with a real glyph. Code points
    /// outside [`PRINTABLE_ASCII`] are ignored.
    fn record(&mut self, cp: u32) {
        if PRINTABLE_ASCII.contains(&cp) {
            self.0 |= 1_u128 << cp;
        }
    }

    /// Whether `cp` was recorded.
    const fn contains(&self, cp: u32) -> bool {
        cp < u128::BITS && self.0 & (1_u128 << cp) != 0
    }
}

/// Whether `font` lays out its printable ASCII text on one uniform advance.
///
/// True when the face maps at least [`MIN_UNIFORM_ASCII_CHARS`] of the
/// characters in [`PRINTABLE_ASCII`] and every mapped one has the same,
/// non-zero advance. Terminal-suitable fonts that carry wide icon glyphs (the
/// Nerd Font variants) clear the `post` table's fixed-pitch flag even though
/// their text cells are uniform, so the flag alone misses them.
///
/// A character counts as mapped only if `direct` holds it, that is, only if
/// the character map lists it itself, so a symbol-encoded face (whose low code
/// points are merely aliased) never qualifies.
///
/// Advances are read in unscaled font units for the default instance, where
/// they are integers, so equality is exact. The scan stops at the first
/// differing (or non-positive) advance, and as soon as so many characters are
/// unmapped that [`MIN_UNIFORM_ASCII_CHARS`] can no longer be reached, which
/// keeps the cost low for proportional faces and for faces with little ASCII,
/// which never reach the character map at all.
fn has_uniform_ascii_advances(font: swash::FontRef<'_>, direct: &DirectAscii) -> bool {
    let charmap = font.charmap();
    let metrics = font.glyph_metrics(&[]);
    let mut reference: Option<f32> = None;
    let mut mapped = 0_usize;
    let mut unmapped = 0_usize;
    let total = usize_from_u32(PRINTABLE_ASCII.end() - PRINTABLE_ASCII.start() + 1);
    let max_unmapped = total.saturating_sub(MIN_UNIFORM_ASCII_CHARS);

    for cp in PRINTABLE_ASCII {
        if !direct.contains(cp) {
            unmapped += 1;
            if unmapped > max_unmapped {
                return false;
            }
            continue;
        }
        // Listed directly, so the lookup returns that entry's glyph.
        let glyph = charmap.map(cp);
        let advance = metrics.advance_width(glyph);
        // Written so that NaN fails too.
        if advance.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            return false;
        }
        // Bit comparison: the values are whole font units, and it keeps the
        // exact-equality intent explicit without a float `==`.
        match reference {
            None => reference = Some(advance),
            Some(first) if first.to_bits() != advance.to_bits() => return false,
            Some(_) => {}
        }
        mapped += 1;
    }

    mapped >= MIN_UNIFORM_ASCII_CHARS
}

/// Coverage index over every file-backed face of a font database.
///
/// Faces are kept in the database's iteration order, and a lookup returns the
/// first face that covers the codepoint, so the answer is the same face a
/// linear walk over the database would have chosen.
///
/// While building, the index also records the family names of the faces whose
/// printable ASCII characters share one advance (see
/// [`Self::has_uniform_ascii`]).
#[derive(Debug, Default)]
pub struct FallbackIndex {
    faces: Vec<IndexedFace>,
    uniform_ascii_families: HashSet<Box<str>>,
}

impl FallbackIndex {
    /// Parse the character map of every file-backed face in `db`.
    ///
    /// Faces with a purely in-memory source are skipped, as are faces whose
    /// file can no longer be read or whose data does not parse, and faces whose
    /// character map is empty (a truncated file can parse yet map nothing).
    /// None of these can ever win a lookup, and the unreadable ones could not
    /// be loaded later from a [`FaceLocator`] anyway.
    #[must_use]
    pub fn build(db: &Database) -> Self {
        let mut faces: Vec<IndexedFace> = Vec::new();
        let mut uniform_ascii_families: HashSet<Box<str>> = HashSet::new();
        // Faces of one collection are adjacent and share a path; reuse the
        // allocation instead of making one `Arc` per face.
        let mut last_path: Option<Arc<Path>> = None;

        for info in db.faces() {
            let path = match &info.source {
                Source::File(path) | Source::SharedFile(path, _) => path,
                Source::Binary(_) => continue,
            };
            let face_index = info.index;

            let parsed = db
                .with_face_data(info.id, |data, index| {
                    let font = swash::FontRef::from_index(data, usize_from_u32(index))?;
                    let charmap = font.charmap();
                    let mut collector = RangeCollector::default();
                    // The low codepoints a symbol cmap aliases to, collected
                    // apart so they do not break up the ascending run being
                    // built from the enumeration.
                    let mut aliases = RangeCollector::default();
                    let mut direct = DirectAscii::default();
                    charmap.enumerate(|cp, glyph| {
                        // Glyph 0 is `.notdef`: the codepoint is not covered.
                        if glyph == 0 {
                            return;
                        }
                        collector.push(cp);
                        direct.record(cp);
                        // For a symbol (platform 3, encoding 0) cmap, swash's
                        // `Charmap::map` falls back from U+0000..=U+00FF to
                        // U+F000..=U+F0FF when the direct lookup misses, but
                        // `enumerate` lists only the U+F0xx entries. Ask swash
                        // whether the alias applies, so the index agrees with
                        // `map` and a font without a symbol cmap is unaffected.
                        if let Some(low) = cp.checked_sub(SYMBOL_BLOCK_START)
                            && low <= SYMBOL_ALIAS_MAX
                            && charmap.map(low) != 0
                        {
                            aliases.push(low);
                        }
                    });
                    collector.extend(aliases);
                    Some((
                        collector.finish(),
                        has_uniform_ascii_advances(font, &direct),
                    ))
                })
                .flatten();

            let Some((ranges, uniform_ascii)) = parsed.filter(|(r, _)| !r.is_empty()) else {
                tracing::debug!(face_index, "skipping font face that could not be indexed");
                continue;
            };

            if uniform_ascii {
                uniform_ascii_families.extend(
                    info.families
                        .iter()
                        .map(|(name, _language)| Box::<str>::from(name.as_str())),
                );
            }

            let shared_path = match &last_path {
                Some(existing) if **existing == **path => Arc::clone(existing),
                _ => Arc::from(path.as_path()),
            };
            last_path = Some(Arc::clone(&shared_path));

            faces.push(IndexedFace {
                locator: FaceLocator {
                    path: shared_path,
                    index: face_index,
                },
                ranges,
            });
        }

        Self {
            faces,
            uniform_ascii_families,
        }
    }

    /// Whether a face of `family` maps at least 90 of the 95 printable ASCII
    /// characters (U+0020..=U+007E), all with one non-zero advance.
    ///
    /// `family` must match a name exactly as fontdb reports it. Only faces
    /// that were indexed contribute, so a family known only from in-memory or
    /// unreadable faces is never reported.
    #[must_use]
    pub fn has_uniform_ascii(&self, family: &str) -> bool {
        self.uniform_ascii_families.contains(family)
    }

    /// The first face, in database order, whose character map covers `c`.
    #[must_use]
    pub fn lookup(&self, c: char) -> Option<&FaceLocator> {
        let cp = u32::from(c);
        self.faces
            .iter()
            .find(|face| face.covers(cp))
            .map(|face| &face.locator)
    }

    /// Number of faces that were successfully indexed.
    #[must_use]
    pub const fn face_count(&self) -> usize {
        self.faces.len()
    }
}

/// Shared, lock-free access to a [`FallbackIndex`] that is built in the
/// background.
///
/// Scanning every installed font's character map takes long enough that doing
/// it on start-up would delay the first window, so it runs on its own thread
/// and publishes the finished index with a single atomic store. Until then
/// [`Self::get`] returns `None` and callers keep using their on-demand walk;
/// readers never block and never see a partially built index.
///
/// The index lives only in memory for the life of the process and is never
/// written to disk, so there is no cache to invalidate: a font installed
/// while freminal is running is picked up the next time it starts. The build
/// thread scans its own font database and shares nothing with any window's.
#[derive(Debug, Clone)]
pub struct FallbackIndexHandle {
    slot: Arc<ArcSwapOption<FallbackIndex>>,
}

impl Default for FallbackIndexHandle {
    fn default() -> Self {
        Self::empty()
    }
}

impl FallbackIndexHandle {
    /// A handle that never becomes ready. For tests and benchmarks that need
    /// the "index not built yet" behaviour without a background thread.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            slot: Arc::new(ArcSwapOption::empty()),
        }
    }

    /// A handle that is already ready with `index`. For tests and benchmarks
    /// that need a populated index without scanning the system fonts.
    #[must_use]
    pub fn ready(index: FallbackIndex) -> Self {
        Self {
            slot: Arc::new(ArcSwapOption::from_pointee(index)),
        }
    }

    /// Start building an index of the system fonts on a background thread
    /// and return the handle it will publish into.
    ///
    /// If the thread cannot be spawned the failure is logged and the handle
    /// simply stays empty, which leaves callers on their on-demand walk.
    #[must_use]
    pub fn spawn_system_build() -> Self {
        // The join handle is dropped on purpose: the thread is detached and
        // reports its result only through the handle's slot.
        let (handle, _detached) = Self::spawn_build_with(|| {
            let mut db = Database::new();
            db.load_system_fonts();
            db
        });
        handle
    }

    /// Start a build whose font database comes from `load`, which runs on
    /// the new thread. Returns the handle and the thread's join handle
    /// (`None` if the thread could not be spawned) so a test can wait for
    /// completion deterministically.
    fn spawn_build_with(
        load: impl FnOnce() -> Database + Send + 'static,
    ) -> (Self, Option<JoinHandle<()>>) {
        let handle = Self::empty();
        let slot = Arc::clone(&handle.slot);

        let spawned = std::thread::Builder::new()
            .name("freminal-font-index".to_owned())
            .spawn(move || {
                let started = Instant::now();
                let index = FallbackIndex::build(&load());
                let faces = index.face_count();
                slot.store(Some(Arc::new(index)));
                tracing::info!(elapsed = ?started.elapsed(), faces, "built font fallback index");
            });

        match spawned {
            Ok(join) => (handle, Some(join)),
            Err(error) => {
                tracing::warn!(%error, "could not start the font fallback index thread");
                (handle, None)
            }
        }
    }

    /// The published index, or `None` while it is still being built (or if
    /// it never will be).
    #[must_use]
    pub fn get(&self) -> Option<Arc<FallbackIndex>> {
        self.slot.load_full()
    }
}

/// Widen a `u32` face index to the `usize` swash expects.
///
/// Saturates rather than failing: an index too large for `usize` cannot name a
/// real face, and `swash` rejects it the same way it rejects any other
/// out-of-range index.
fn usize_from_u32(index: u32) -> usize {
    usize::value_from(index).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    static CASKAYDIA: &[u8] = include_bytes!("../../../res/CaskaydiaCoveNerdFont-Regular.ttf");
    static EMOJI: &[u8] = include_bytes!("../../../res/NotoColorEmoji.ttf");
    static THAI: &[u8] =
        include_bytes!("../../tests/data/fonts/NotoSansThai/NotoSansThai-Subset.ttf");
    static DEVANAGARI: &[u8] =
        include_bytes!("../../tests/data/fonts/NotoSansDevanagari/NotoSansDevanagari-Subset.ttf");
    static HEBREW: &[u8] =
        include_bytes!("../../tests/data/fonts/NotoSansHebrew/NotoSansHebrew-Subset.ttf");
    static NOTO_SANS: &[u8] = include_bytes!("../../tests/data/fonts/NotoSans/NotoSans-Subset.ttf");
    static ASCII_89: &[u8] =
        include_bytes!("../../tests/data/fonts/CaskaydiaCoveAscii/CaskaydiaCove-Ascii89.ttf");
    static ASCII_90: &[u8] =
        include_bytes!("../../tests/data/fonts/CaskaydiaCoveAscii/CaskaydiaCove-Ascii90.ttf");

    /// Write each `(file name, bytes)` into a fresh temp directory and load
    /// the files into a database in the given order, so every face has a
    /// real `File`/`SharedFile` source and the mmap path of `with_face_data`
    /// is exercised.
    fn database_from_files(files: &[(&str, &[u8])]) -> (tempfile::TempDir, Database, Vec<PathBuf>) {
        let dir = freminal_common::test_temp::tempdir().expect("create temp dir");
        let mut db = Database::new();
        let mut paths = Vec::new();
        for (name, bytes) in files {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).expect("write font file");
            db.load_font_file(&path).expect("load font file");
            paths.push(path);
        }
        (dir, db, paths)
    }

    /// One face's file bytes, read once so the reference check does not touch
    /// the filesystem per codepoint.
    struct ReferenceFace {
        path: PathBuf,
        index: u32,
        bytes: Vec<u8>,
    }

    /// Read every file-backed face of `db`, in database order.
    fn read_reference_faces(db: &Database) -> Vec<ReferenceFace> {
        db.faces()
            .filter_map(|info| {
                let (Source::File(path) | Source::SharedFile(path, _)) = &info.source else {
                    return None;
                };
                // A face whose file is gone keeps its place with no bytes, so
                // it is parsed as "covers nothing", as the index treats it.
                let bytes = db
                    .with_face_data(info.id, |data, _| data.to_vec())
                    .unwrap_or_default();
                Some(ReferenceFace {
                    path: path.clone(),
                    index: info.index,
                    bytes,
                })
            })
            .collect()
    }

    /// Each face's parsed character map, in database order; `None` for a face
    /// that does not parse.
    fn reference_charmaps(
        faces: &[ReferenceFace],
    ) -> Vec<(&ReferenceFace, Option<swash::Charmap<'_>>)> {
        faces
            .iter()
            .map(|face| {
                let charmap = swash::FontRef::from_index(&face.bytes, usize_from_u32(face.index))
                    .map(|font| font.charmap());
                (face, charmap)
            })
            .collect()
    }

    /// Reference answer: the same `charmap().map(c) != 0` check the on-demand
    /// walk uses, applied to each parsed face in database order.
    fn reference_lookup(
        charmaps: &[(&ReferenceFace, Option<swash::Charmap<'_>>)],
        c: char,
    ) -> Option<(PathBuf, u32)> {
        charmaps
            .iter()
            .find(|(_, charmap)| charmap.is_some_and(|m| m.map(c) != 0))
            .map(|(face, _)| (face.path.clone(), face.index))
    }

    fn locate(index: &FallbackIndex, c: char) -> Option<(PathBuf, u32)> {
        index
            .lookup(c)
            .map(|loc| (loc.path.to_path_buf(), loc.index))
    }

    #[test]
    fn empty_database_has_no_faces_and_no_hits() {
        let index = FallbackIndex::build(&Database::new());
        assert_eq!(index.face_count(), 0);
        assert_eq!(index.lookup('A'), None);
        assert_eq!(index.lookup('\u{10FFFF}'), None);
    }

    #[test]
    fn in_memory_faces_are_not_indexed() {
        let mut db = Database::new();
        db.load_font_data(THAI.to_vec());
        assert!(!db.is_empty(), "the font must have loaded");
        let index = FallbackIndex::build(&db);
        assert_eq!(index.face_count(), 0);
        assert_eq!(index.lookup('\u{0E01}'), None);
    }

    #[test]
    fn ranges_are_sorted_disjoint_and_coalesced() {
        let (_dir, db, _paths) = database_from_files(&[
            ("caskaydia.ttf", CASKAYDIA),
            ("thai.ttf", THAI),
            ("hebrew.ttf", HEBREW),
        ]);
        let index = FallbackIndex::build(&db);
        assert_eq!(index.face_count(), 3);
        for face in &index.faces {
            assert!(!face.ranges.is_empty());
            for &(start, end) in &*face.ranges {
                assert!(start <= end, "inverted range {start:#x}..={end:#x}");
            }
            for pair in face.ranges.windows(2) {
                let (_, prev_end) = pair[0];
                let (next_start, _) = pair[1];
                assert!(
                    next_start > prev_end.saturating_add(1),
                    "ranges {:?} and {:?} overlap or touch",
                    pair[0],
                    pair[1]
                );
            }
        }
    }

    #[test]
    fn lookup_agrees_with_charmap_at_range_edges_and_across_planes() {
        let (_dir, db, _paths) = database_from_files(&[
            ("caskaydia.ttf", CASKAYDIA),
            ("emoji.ttf", EMOJI),
            ("thai.ttf", THAI),
            ("devanagari.ttf", DEVANAGARI),
            ("hebrew.ttf", HEBREW),
        ]);
        let index = FallbackIndex::build(&db);
        assert_eq!(index.face_count(), 5);

        // Every edge of every range, plus the codepoint on each side of it.
        let mut sample: Vec<u32> = Vec::new();
        for face in &index.faces {
            for &(start, end) in &*face.ranges {
                sample.extend([start.saturating_sub(1), start, end, end.saturating_add(1)]);
            }
        }
        // And a dense sweep of the BMP and the first supplementary planes.
        sample.extend(0..=0x1_FFFF);
        sample.extend([0x2_0000, 0xE_0001, 0xF_FFFF, MAX_CODEPOINT]);

        let reference_faces = read_reference_faces(&db);
        let charmaps = reference_charmaps(&reference_faces);
        let mut hits = 0_usize;
        for cp in sample {
            let Some(c) = char::from_u32(cp) else {
                continue; // surrogate
            };
            let expected = reference_lookup(&charmaps, c);
            assert_eq!(
                locate(&index, c),
                expected,
                "lookup disagrees with charmap for U+{cp:04X}"
            );
            hits += usize::from(expected.is_some());
        }
        assert!(hits > 1000, "sample should exercise real coverage: {hits}");
    }

    #[test]
    fn first_covering_face_in_database_order_wins() {
        let (_dir, db, paths) =
            database_from_files(&[("first.ttf", CASKAYDIA), ("second.ttf", CASKAYDIA)]);
        let index = FallbackIndex::build(&db);
        assert_eq!(index.face_count(), 2);

        let hit = index.lookup('A').expect("A is covered");
        assert_eq!(&*hit.path, paths[0].as_path());
        assert_eq!(hit.index, 0);
    }

    #[test]
    fn locators_for_the_same_file_compare_equal() {
        let (_dir, db, paths) = database_from_files(&[("caskaydia.ttf", CASKAYDIA)]);
        let a = FallbackIndex::build(&db);
        let b = FallbackIndex::build(&db);
        let locator = a.lookup('A').expect("A is covered");
        assert_eq!(Some(locator), b.lookup('A'));
        assert_eq!(&*locator.path, paths[0].as_path());
    }

    #[test]
    fn uncovered_codepoint_is_none() {
        let (_dir, db, _paths) = database_from_files(&[
            ("caskaydia.ttf", CASKAYDIA),
            ("thai.ttf", THAI),
            ("hebrew.ttf", HEBREW),
        ]);
        let index = FallbackIndex::build(&db);
        // Supplementary private use plane: no bundled font maps it.
        assert_eq!(index.lookup('\u{FFFFF}'), None);
        let reference_faces = read_reference_faces(&db);
        assert_eq!(
            reference_lookup(&reference_charmaps(&reference_faces), '\u{FFFFF}'),
            None
        );
    }

    /// Index three faces, damage the file behind one of them, and check the
    /// other two are unaffected and the damaged one is gone.
    fn assert_damaged_face_is_skipped(damage: impl FnOnce(&Path)) {
        let (_dir, db, paths) = database_from_files(&[
            ("caskaydia.ttf", CASKAYDIA),
            ("thai.ttf", THAI),
            ("hebrew.ttf", HEBREW),
        ]);
        let before = FallbackIndex::build(&db);
        assert_eq!(before.face_count(), 3);
        let victim = paths[1].as_path();
        let probe = before
            .faces
            .iter()
            .find(|f| &*f.locator.path == victim)
            .and_then(|f| f.ranges.first())
            .and_then(|&(start, _)| char::from_u32(start))
            .expect("the victim face has coverage");
        assert_eq!(
            before.lookup(probe).map(|l| &*l.path),
            Some(victim),
            "the probe must resolve to the victim before it is damaged"
        );

        damage(victim);

        let after = FallbackIndex::build(&db);
        assert_eq!(after.face_count(), 2, "the damaged face must be skipped");
        assert_ne!(
            after.lookup(probe).map(|l| &*l.path),
            Some(victim),
            "a skipped face must never be returned"
        );
        let reference_faces = read_reference_faces(&db);
        let charmaps = reference_charmaps(&reference_faces);
        for survivor in [&paths[0], &paths[2]] {
            let first = after
                .faces
                .iter()
                .find(|f| &*f.locator.path == survivor.as_path())
                .and_then(|f| f.ranges.first())
                .and_then(|&(start, _)| char::from_u32(start))
                .expect("a surviving face keeps its coverage");
            assert_eq!(locate(&after, first), reference_lookup(&charmaps, first));
            assert!(after.lookup(first).is_some());
        }
    }

    #[test]
    fn face_overwritten_with_garbage_is_skipped() {
        assert_damaged_face_is_skipped(|path| {
            std::fs::write(path, b"this is not a font at all, only bytes").expect("overwrite");
        });
    }

    #[test]
    fn face_truncated_to_a_stub_is_skipped() {
        assert_damaged_face_is_skipped(|path| {
            std::fs::write(path, &THAI[..8]).expect("truncate");
        });
    }

    #[test]
    fn face_whose_file_vanished_is_skipped() {
        assert_damaged_face_is_skipped(|path| {
            std::fs::remove_file(path).expect("remove");
        });
    }

    #[test]
    fn collector_coalesces_adjacent_and_merges_out_of_order_runs() {
        let mut collector = RangeCollector::default();
        for cp in [10, 11, 12, 12, 30, 31, 5, 6, 13, 20, 0x11_0000, u32::MAX] {
            collector.push(cp);
        }
        // 5..=6 and 10..=13 stay apart (7..=9 is a gap); out-of-range
        // codepoints are dropped.
        assert_eq!(
            &*collector.finish(),
            &[(5, 6), (10, 13), (20, 20), (30, 31)]
        );
    }

    #[test]
    fn collector_merges_overlapping_runs_that_arrive_unsorted() {
        let mut collector = RangeCollector::default();
        for cp in [50, 51, 52, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49] {
            collector.push(cp);
        }
        assert_eq!(&*collector.finish(), &[(40, 52)]);
    }

    #[test]
    fn collector_accepts_the_highest_scalar() {
        let mut collector = RangeCollector::default();
        collector.push(MAX_CODEPOINT - 1);
        collector.push(MAX_CODEPOINT);
        assert_eq!(&*collector.finish(), &[(MAX_CODEPOINT - 1, MAX_CODEPOINT)]);
    }

    #[test]
    fn indexed_face_covers_boundaries_exactly() {
        let face = IndexedFace {
            locator: FaceLocator {
                path: Arc::from(Path::new("/x.ttf")),
                index: 0,
            },
            ranges: vec![(10, 20), (30, 30), (40, 50)].into_boxed_slice(),
        };
        for cp in [10, 15, 20, 30, 40, 50] {
            assert!(face.covers(cp), "{cp} should be covered");
        }
        for cp in [0, 9, 21, 29, 31, 39, 51, MAX_CODEPOINT] {
            assert!(!face.covers(cp), "{cp} should not be covered");
        }
    }

    #[test]
    fn empty_handle_stays_empty() {
        let handle = FallbackIndexHandle::empty();
        let clone = handle.clone();
        assert!(handle.get().is_none());
        assert!(clone.get().is_none());
        assert!(FallbackIndexHandle::default().get().is_none());
    }

    #[test]
    fn ready_handle_returns_the_index_to_every_clone() {
        let (_dir, db, _paths) = database_from_files(&[("thai.ttf", THAI)]);
        let handle = FallbackIndexHandle::ready(FallbackIndex::build(&db));
        let clone = handle.clone();
        let from_original = handle.get().expect("ready handle holds an index");
        let from_clone = clone.get().expect("clones share the slot");
        assert_eq!(from_original.face_count(), 1);
        assert!(Arc::ptr_eq(&from_original, &from_clone));
    }

    #[test]
    fn background_build_publishes_one_index_after_the_thread_finishes() {
        let (dir, db, paths) =
            database_from_files(&[("caskaydia.ttf", CASKAYDIA), ("thai.ttf", THAI)]);
        // The thread owns the database; the temp dir must outlive it.
        let (handle, join) = FallbackIndexHandle::spawn_build_with(move || db);
        join.expect("thread spawned")
            .join()
            .expect("build thread did not panic");

        let first = handle
            .get()
            .expect("index is published once the thread ends");
        let second = handle.get().expect("index stays published");
        assert!(
            Arc::ptr_eq(&first, &second),
            "reads must return the one published index"
        );
        assert_eq!(first.face_count(), 2);
        assert_eq!(
            first.lookup('A').map(|l| &*l.path),
            Some(paths[0].as_path())
        );
        drop(dir);
    }

    /// `font` with its `cmap` replaced by one symbol (platform 3, encoding 0)
    /// format 4 subtable mapping U+F041..=U+F043 to glyphs 1..=3, the layout of
    /// a symbol font whose characters sit in the U+F000 block. The new table is
    /// appended to the file and the table directory pointed at it.
    fn with_symbol_cmap(font: &[u8]) -> Vec<u8> {
        let mut subtable: Vec<u8> = Vec::new();
        let push = |out: &mut Vec<u8>, value: u16| out.extend_from_slice(&value.to_be_bytes());
        // Format, length, language, segCountX2 (two segments), searchRange,
        // entrySelector, rangeShift.
        for value in [4, 32, 0, 4, 4, 1, 0] {
            push(&mut subtable, value);
        }
        // endCode, reservedPad, startCode, idDelta (glyph = code + delta,
        // modulo 65536), idRangeOffset.
        for value in [
            0xF043,
            0xFFFF,
            0,
            0xF041,
            0xFFFF,
            1_u16.wrapping_sub(0xF041),
            1,
            0,
            0,
        ] {
            push(&mut subtable, value);
        }
        assert_eq!(subtable.len(), 32);

        let mut table: Vec<u8> = Vec::new();
        // cmap version 0, one encoding record: platform 3, encoding 0, at 12.
        for value in [0, 1, 3, 0] {
            push(&mut table, value);
        }
        table.extend_from_slice(&12_u32.to_be_bytes());
        table.extend_from_slice(&subtable);

        with_cmap_table(font, &table)
    }

    /// `font` with its `cmap` table replaced by `table`, which is appended to
    /// the file with the table directory pointed at it.
    fn with_cmap_table(font: &[u8], table: &[u8]) -> Vec<u8> {
        let u16_at = |data: &[u8], at: usize| u16::from_be_bytes([data[at], data[at + 1]]);

        let mut out = font.to_vec();
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
        let offset = u32::try_from(out.len()).expect("font fits in u32");
        let length = u32::try_from(table.len()).expect("table fits in u32");
        out.extend_from_slice(table);

        let tables = usize::from(u16_at(font, 4));
        let record = (0..tables)
            .map(|n| 12 + 16 * n)
            .find(|&at| &font[at..at + 4] == b"cmap")
            .expect("the font has a cmap table");
        out[record + 8..record + 12].copy_from_slice(&offset.to_be_bytes());
        out[record + 12..record + 16].copy_from_slice(&length.to_be_bytes());
        out
    }

    /// `font` with its `cmap` replaced by one symbol (platform 3, encoding 0)
    /// format 4 subtable that maps U+F020..=U+F079 to the glyphs `font` maps
    /// U+0020..=U+0079 to. swash aliases the low codepoints onto that block
    /// for a symbol cmap, so `map('A')` still answers while the cmap lists
    /// no printable ASCII.
    fn with_aliased_ascii_symbol_cmap(font: &[u8]) -> Vec<u8> {
        let original = swash::FontRef::from_index(font, 0).expect("font parses");
        let charmap = original.charmap();
        let push = |out: &mut Vec<u8>, value: u16| out.extend_from_slice(&value.to_be_bytes());

        // One single-character segment per codepoint, then the terminator.
        let mut ends: Vec<u16> = Vec::new();
        let mut deltas: Vec<u16> = Vec::new();
        for cp in 0x20_u16..=0x79 {
            let glyph = charmap.map(u32::from(cp));
            assert_ne!(glyph, 0, "fixture: U+{cp:04X} is mapped");
            let code = 0xF000 + cp;
            ends.push(code);
            deltas.push(glyph.wrapping_sub(code));
        }
        let mut starts = ends.clone();
        starts.push(0xFFFF);
        ends.push(0xFFFF);
        deltas.push(1);

        let segments = ends.len();
        let segments_u16 = u16::try_from(segments).expect("segment count fits in u16");
        let entry_selector = segments_u16.ilog2();
        let search_range = 2 * (1_u16 << entry_selector);
        let length = u16::try_from(16 + 8 * segments).expect("subtable length fits in u16");

        let mut subtable: Vec<u8> = Vec::new();
        for value in [
            4,
            length,
            0,
            2 * segments_u16,
            search_range,
            u16::try_from(entry_selector).expect("selector fits in u16"),
            2 * segments_u16 - search_range,
        ] {
            push(&mut subtable, value);
        }
        for end in &ends {
            push(&mut subtable, *end);
        }
        push(&mut subtable, 0); // reservedPad
        for start in &starts {
            push(&mut subtable, *start);
        }
        for delta in &deltas {
            push(&mut subtable, *delta);
        }
        for _ in &ends {
            push(&mut subtable, 0); // idRangeOffset
        }
        assert_eq!(subtable.len(), usize::from(length));

        let mut table: Vec<u8> = Vec::new();
        // cmap version 0, one encoding record: platform 3, encoding 0, at 12.
        for value in [0, 1, 3, 0] {
            push(&mut table, value);
        }
        table.extend_from_slice(&12_u32.to_be_bytes());
        table.extend_from_slice(&subtable);
        with_cmap_table(font, &table)
    }

    #[test]
    fn a_symbol_cmap_font_is_found_through_the_low_codepoints_swash_aliases_to_it() {
        // swash maps U+0000..=U+00FF onto U+F000..=U+F0FF for a symbol cmap
        // when the direct lookup misses, but enumerates only the U+F0xx
        // entries, so the index has to add the aliases itself.
        let symbol_font = with_symbol_cmap(HEBREW);
        let (_dir, db, _paths) = database_from_files(&[("symbol.ttf", &symbol_font)]);
        let index = FallbackIndex::build(&db);
        assert_eq!(index.face_count(), 1);

        let reference_faces = read_reference_faces(&db);
        let charmaps = reference_charmaps(&reference_faces);
        for c in ['A', 'B', 'C', '\u{F041}', '\u{F043}'] {
            assert!(
                reference_lookup(&charmaps, c).is_some(),
                "fixture: swash maps {c:?}"
            );
            assert_eq!(
                locate(&index, c),
                reference_lookup(&charmaps, c),
                "lookup disagrees with charmap for {c:?}"
            );
        }
        for c in ['@', 'D', '\u{F040}', '\u{F044}'] {
            assert_eq!(index.lookup(c), None, "{c:?} is not mapped");
        }
    }

    fn uniform(bytes: &[u8]) -> bool {
        let font = swash::FontRef::from_index(bytes, 0).expect("font parses");
        let mut direct = DirectAscii::default();
        font.charmap().enumerate(|cp, glyph| {
            if glyph != 0 {
                direct.record(cp);
            }
        });
        has_uniform_ascii_advances(font, &direct)
    }

    #[test]
    fn a_non_mono_nerd_font_has_uniform_ascii_advances() {
        assert!(uniform(CASKAYDIA));
    }

    #[test]
    fn a_proportional_font_does_not_have_uniform_ascii_advances() {
        assert!(!uniform(NOTO_SANS));
    }

    #[test]
    fn a_font_mapping_no_ascii_does_not_have_uniform_ascii_advances() {
        assert!(!uniform(HEBREW));
    }

    #[test]
    fn the_uniform_ascii_threshold_is_exactly_ninety_characters() {
        assert!(!uniform(ASCII_89), "89 mapped characters are too few");
        assert!(uniform(ASCII_90), "90 mapped characters are enough");
    }

    /// `font` with every advance width in its `hmtx` long-metrics array set
    /// to zero.
    fn with_zero_advances(font: &[u8]) -> Vec<u8> {
        let u16_at = |data: &[u8], at: usize| u16::from_be_bytes([data[at], data[at + 1]]);
        let u32_at = |data: &[u8], at: usize| {
            u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
        };
        let table_offset = |tag: &[u8; 4]| {
            let tables = usize::from(u16_at(font, 4));
            let record = (0..tables)
                .map(|n| 12 + 16 * n)
                .find(|&at| &font[at..at + 4] == tag)
                .expect("the font has the table");
            usize::try_from(u32_at(font, record + 8)).expect("offset fits in usize")
        };

        let hhea = table_offset(b"hhea");
        let hmtx = table_offset(b"hmtx");
        let metrics = usize::from(u16_at(font, hhea + 34));
        assert!(metrics > 0, "the font has long metrics");

        let mut out = font.to_vec();
        for n in 0..metrics {
            let at = hmtx + 4 * n;
            out[at..at + 2].copy_from_slice(&0_u16.to_be_bytes());
        }
        out
    }

    #[test]
    fn zero_advances_are_not_uniform_ascii_advances() {
        // The same font that qualifies unpatched must stop qualifying once its
        // advances are zero, so "all equal" alone cannot be enough.
        assert!(uniform(ASCII_90), "the unpatched copy must qualify");
        let patched = with_zero_advances(ASCII_90);
        assert_ne!(patched, ASCII_90, "the patch must change the font");
        assert!(!uniform(&patched));
    }

    /// Every family name of the face loaded from the file `source_name`.
    fn family_names(db: &Database, source_name: &str) -> Vec<String> {
        db.faces()
            .find(|face| {
                matches!(&face.source, Source::File(path) | Source::SharedFile(path, _)
                    if path.file_name().is_some_and(|n| n == source_name))
            })
            .map(|face| {
                face.families
                    .iter()
                    .map(|(name, _language)| name.clone())
                    .collect()
            })
            .expect("the face is in the database")
    }

    #[test]
    fn the_index_exposes_families_with_uniform_ascii_advances() {
        let (_dir, db, _paths) =
            database_from_files(&[("caskaydia.ttf", CASKAYDIA), ("noto.ttf", NOTO_SANS)]);
        let uniform_families = family_names(&db, "caskaydia.ttf");
        let proportional_families = family_names(&db, "noto.ttf");
        assert!(
            uniform_families.len() > 1,
            "the face must have several names to prove every name is recorded: {uniform_families:?}"
        );

        let index = FallbackIndex::build(&db);
        assert_eq!(index.face_count(), 2);
        for name in &uniform_families {
            assert!(index.has_uniform_ascii(name), "{name} should be recorded");
        }
        for name in &proportional_families {
            assert!(
                !uniform_families.contains(name) && !index.has_uniform_ascii(name),
                "{name} should not be recorded"
            );
        }
        assert!(!index.has_uniform_ascii("No Such Family"));
    }

    #[test]
    fn a_face_the_index_skips_does_not_contribute_its_family() {
        let mut db = Database::new();
        db.load_font_data(CASKAYDIA.to_vec());
        let family = db
            .faces()
            .next()
            .and_then(|face| face.families.first())
            .map(|(name, _language)| name.clone())
            .expect("the in-memory face has a family name");

        let index = FallbackIndex::build(&db);
        assert_eq!(index.face_count(), 0);
        assert!(!index.has_uniform_ascii(&family));
    }

    #[test]
    fn a_symbol_cmap_font_does_not_have_uniform_ascii_advances() {
        let symbol_font = with_aliased_ascii_symbol_cmap(ASCII_90);
        let original = swash::FontRef::from_index(ASCII_90, 0).expect("font parses");
        let patched = swash::FontRef::from_index(&symbol_font, 0).expect("patched font parses");

        // swash still answers for the low codepoints through its alias, with
        // the glyph the original font maps them to, so the check has to be the
        // thing that refuses the font.
        let glyph = original.charmap().map('A');
        assert_ne!(glyph, 0);
        assert_eq!(patched.charmap().map('A'), glyph);
        let mut listed_ascii = Vec::new();
        patched.charmap().enumerate(|cp, _| {
            if PRINTABLE_ASCII.contains(&cp) {
                listed_ascii.push(cp);
            }
        });
        assert!(listed_ascii.is_empty(), "listed: {listed_ascii:?}");

        assert!(uniform(ASCII_90), "the unpatched font must qualify");
        assert!(!uniform(&symbol_font));
    }

    #[test]
    fn a_symbol_cmap_family_is_not_recorded_but_is_still_found() {
        let symbol_font = with_aliased_ascii_symbol_cmap(ASCII_90);
        let (_dir, db, _paths) = database_from_files(&[("symbol.ttf", &symbol_font)]);
        let families = family_names(&db, "symbol.ttf");
        assert_ne!(families.len(), 0, "fixture: the face has a family name");

        let index = FallbackIndex::build(&db);
        assert_eq!(index.face_count(), 1);
        for name in &families {
            assert!(
                !index.has_uniform_ascii(name),
                "{name} must not be recorded"
            );
        }
        assert!(index.lookup('A').is_some(), "the alias still covers 'A'");
    }
}
