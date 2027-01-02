// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The glyph atlas as the GPU sees it, against the foreground instances drawn
//! from it.
//!
//! A pane builds foreground instances against the CPU atlas, and the GPU
//! samples a texture that is updated only when a frame is painted: by a full
//! upload after a grow or a clear, otherwise by the dirty rectangles the atlas
//! recorded. A cursor-only frame draws the instances the last rebuild
//! uploaded, unchanged. This model keeps a texture and an instance buffer
//! updated by exactly those rules from the real atlas and render state, and
//! checks that every instance drawn samples, from the GPU texture, the pixels
//! it sampled from the CPU atlas when it was built.

use super::text_sizing_damage_stress_tests::{Rng, exerciser_bytes};
use conv2::ConvUtil;

use super::*;
use crate::gui::atlas::GlyphAtlas;
use crate::gui::frame_damage::{PaneDamageInput, decide_frame_damage};
use crate::gui::renderer::PaneFrameDamage;
use crate::gui::terminal::widget::RebuildBranch;
use crate::gui::test_support::ShowHarness;
use freminal_windowing::FrameDamage;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

const FG_INSTANCE_FLOATS: usize = 13;

/// The offsets of an instance's atlas rectangle: `u0, v0, u1, v1`.
const UV: std::ops::Range<usize> = 4..8;

/// What the GPU holds.
struct GpuModel {
    size: u32,
    texture: Vec<u8>,
    instances: Vec<f32>,
    /// For each instance, a hash of the CPU atlas pixels it was built against.
    expected: Vec<u64>,
}

/// How a frame was painted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Paint {
    /// Every buffer is uploaded from the CPU copy.
    Full,
    /// Only the atlas is synchronised; the instances are the last upload's.
    CursorOnly,
}

/// A hash of the pixels of `uv` in a texture of `size` pixels square.
fn rect_hash(pixels: &[u8], size: u32, uv: &[f32]) -> u64 {
    let edge = |v: f32| -> usize {
        (v * f32::from(u16::try_from(size).unwrap_or(u16::MAX)))
            .round()
            .approx_as::<usize>()
            .unwrap_or(0)
    };
    let (x0, y0, x1, y1) = (edge(uv[0]), edge(uv[1]), edge(uv[2]), edge(uv[3]));
    let stride = usize::try_from(size).unwrap_or(0) * 4;
    let mut hasher = DefaultHasher::new();
    for y in y0..y1 {
        let line = y * stride;
        if let Some(row) = pixels.get(line + x0 * 4..line + x1 * 4) {
            row.hash(&mut hasher);
        } else {
            u8::MAX.hash(&mut hasher);
        }
    }
    hasher.finish()
}

impl GpuModel {
    fn new() -> Self {
        Self {
            size: 0,
            texture: Vec::new(),
            instances: Vec::new(),
            expected: Vec::new(),
        }
    }

    /// The atlas upload a paint issues: everything after a grow or a clear,
    /// otherwise the dirty rectangles in the order they were recorded.
    fn sync_atlas(&mut self, atlas: &mut GlyphAtlas) {
        if atlas.needs_full_reupload() {
            self.size = atlas.size();
            self.texture = atlas.pixels().to_vec();
            drop(atlas.take_dirty_rects());
            return;
        }
        let stride = usize::try_from(atlas.size()).unwrap_or(0) * 4;
        for rect in atlas.take_dirty_rects() {
            let (x, y) = (
                usize::try_from(rect.x).unwrap_or(0),
                usize::try_from(rect.y).unwrap_or(0),
            );
            let (w, h) = (
                usize::try_from(rect.width).unwrap_or(0),
                usize::try_from(rect.height).unwrap_or(0),
            );
            for row in y..y + h {
                let range = row * stride + x * 4..row * stride + (x + w) * 4;
                if let (Some(dst), Some(src)) = (
                    self.texture.get_mut(range.clone()),
                    atlas.pixels().get(range),
                ) {
                    dst.copy_from_slice(src);
                }
            }
        }
    }

    /// Paint one frame and report the first instance that does not sample its
    /// own glyph.
    fn paint(&mut self, rs: &mut RenderState, how: Paint) -> Result<(), String> {
        self.sync_atlas(&mut rs.atlas);
        if how == Paint::Full {
            self.instances.clone_from(&rs.fg_instances);
            self.expected = self
                .instances
                .as_chunks::<FG_INSTANCE_FLOATS>()
                .0
                .iter()
                .map(|i| rect_hash(rs.atlas.pixels(), rs.atlas.size(), &i[UV]))
                .collect();
        } else if rs.fg_instances.len() != self.instances.len() {
            return Err(format!(
                "a cursor-only frame counts {} instance floats but the GPU buffer holds {}",
                rs.fg_instances.len(),
                self.instances.len()
            ));
        }
        for (index, instance) in self
            .instances
            .as_chunks::<FG_INSTANCE_FLOATS>()
            .0
            .iter()
            .enumerate()
        {
            let seen = rect_hash(&self.texture, self.size, &instance[UV]);
            if seen != self.expected[index] {
                return Err(format!(
                    "{how:?}: instance {index} at {:?} uv {:?} samples other pixels than it was built against \
                     (texture {} px, atlas {} px, layout epoch {})",
                    &instance[0..2],
                    &instance[UV],
                    self.size,
                    rs.atlas.size(),
                    rs.atlas.layout_epoch(),
                ));
            }
        }
        Ok(())
    }
}

/// Show `snap` and paint the frame the way the window would. Answers how it
/// was painted, or `None` when nothing was presented.
fn frame(
    harness: &mut ShowHarness,
    gpu: &mut GpuModel,
    snap: &TerminalSnapshot,
) -> Result<Option<Paint>, String> {
    harness.show_frame(snap, Vec::new());
    // What the paint callback uploads follows the branch the rebuild took; the
    // final damage, which overlay merges may have widened, only decides
    // whether anything is presented.
    let damage = harness.cache.last_frame_cursor_damage.clone();
    let how = match harness.rebuild_branch() {
        RebuildBranch::CursorOnly => Paint::CursorOnly,
        RebuildBranch::Other => Paint::Full,
    };
    let frame_damage = decide_frame_damage(
        false,
        false,
        &[PaneDamageInput {
            bell_active: false,
            cursor_damage: damage,
            search_overlay_rects: Vec::new(),
        }],
    );
    if matches!(frame_damage, FrameDamage::None) {
        return Ok(None);
    }
    let mut rs = harness
        .render_state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    gpu.paint(&mut rs, how)?;
    Ok(Some(how))
}

/// Each instance's geometry, colour and the pixels its atlas rectangle holds
/// now, in a stable order.
fn placed(rs: &RenderState) -> Vec<(Vec<u32>, u64)> {
    let mut all: Vec<(Vec<u32>, u64)> = rs
        .fg_instances
        .as_chunks::<FG_INSTANCE_FLOATS>()
        .0
        .iter()
        .map(|i| {
            (
                i[0..4]
                    .iter()
                    .chain(&i[8..FG_INSTANCE_FLOATS])
                    .map(|f| f.to_bits())
                    .collect(),
                rect_hash(rs.atlas.pixels(), rs.atlas.size(), &i[UV]),
            )
        })
        .collect();
    all.sort();
    all
}

/// The instances on screen, against what a rebuild from nothing of the same
/// snapshot draws: the same glyphs in the same places with the same colours,
/// each sampling the same pixels of the atlas as it stands now.
fn incremental_matches_fresh(
    harness: &mut ShowHarness,
    snap: &TerminalSnapshot,
) -> Result<(), String> {
    let shown = placed(&harness.render_state.lock().unwrap());
    harness.cache.invalidate_content();
    harness.show_frame(snap, Vec::new());
    let fresh = placed(&harness.render_state.lock().unwrap());
    if shown == fresh {
        return Ok(());
    }
    let describe = |only: Vec<&(Vec<u32>, u64)>| -> Vec<(Vec<f32>, u64)> {
        only.iter()
            .map(|(g, h)| (g.iter().map(|b| f32::from_bits(*b)).collect(), *h))
            .collect()
    };
    Err(format!(
        "{} instances shown, {} on a fresh build; shown only: {:?}; fresh only: {:?}",
        shown.len(),
        fresh.len(),
        describe(
            shown
                .iter()
                .filter(|i| !fresh.contains(i))
                .take(4)
                .collect()
        ),
        describe(
            fresh
                .iter()
                .filter(|i| !shown.contains(i))
                .take(4)
                .collect()
        ),
    ))
}

/// The first page of the exerciser: from its first clear to its second.
fn first_page() -> Vec<u8> {
    let bytes = exerciser_bytes();
    let clear = b"\x1b[H\x1b[2J";
    let at = |from: usize| {
        bytes[from..]
            .windows(clear.len())
            .position(|w| w == clear)
            .map(|p| p + from)
    };
    let start = at(0).unwrap_or(0);
    let end = at(start + 1).unwrap_or(bytes.len());
    bytes[start..end].to_vec()
}

/// Warm the atlas with the whole exerciser, then land the first page again in
/// a few coalesced snapshots, as a re-run of it does.
fn run(seed: u64, first: u32, largest: u32) -> Result<(), String> {
    let mut rng = Rng(seed);
    let mut harness = ShowHarness::new();
    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(first, largest);
    let mut gpu = GpuModel::new();
    let mut snap = harness.feed(b"");
    frame(&mut harness, &mut gpu, &snap)?;
    let all = exerciser_bytes();
    let mut at = 0;
    while at < all.len() {
        let end = (at + 60 + rng.below(340)).min(all.len());
        snap = harness.feed(&all[at..end]);
        frame(&mut harness, &mut gpu, &snap).map_err(|m| format!("warm-up at byte {at}: {m}"))?;
        incremental_matches_fresh(&mut harness, &snap)
            .map_err(|m| format!("warm-up at byte {at}: {m}"))?;
        at = end;
    }
    let page = first_page();
    for round in 0..3 {
        let pieces = 1 + rng.below(3);
        let step = page.len().div_ceil(pieces);
        for chunk in page.chunks(step) {
            snap = harness.feed(chunk);
        }
        frame(&mut harness, &mut gpu, &snap).map_err(|m| {
            format!("re-run {round} (seed {seed:#x}, atlas {first}..{largest}): {m}")
        })?;
        incremental_matches_fresh(&mut harness, &snap).map_err(|m| {
            format!("re-run {round} (seed {seed:#x}, atlas {first}..{largest}): {m}")
        })?;
        // Some cursor-only frames follow, as the glide does.
        for _ in 0..3 {
            frame(&mut harness, &mut gpu, &snap)
                .map_err(|m| format!("after re-run {round} (seed {seed:#x}): {m}"))?;
        }
    }
    Ok(())
}

/// A cursor-only rebuild that overlay damage widens to a region in the same
/// frame: a block finishing recolours its gutter strip and adds a duration
/// label while only the cursor moves, so the final damage is `Region` but the
/// paint callback still takes the cursor-only upload.
fn cursor_only_frame_with_overlay_damage(first: u32, largest: u32) -> Result<(), String> {
    let mut harness = ShowHarness::new();
    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(first, largest);
    harness.gutter_inset = 12.0;
    harness.command_blocks.show_duration = true;
    harness.command_blocks.duration_threshold_secs = 0.0;
    let mut gpu = GpuModel::new();
    let mark = "aid=freminal-t1";
    let mut snap = harness.feed(b"");
    frame(&mut harness, &mut gpu, &snap)?;
    snap = harness.feed(&first_page());
    frame(&mut harness, &mut gpu, &snap)?;
    let start = format!(
        "\x1b[H\x1b]133;A;{mark}\x07$ ls\x1b]133;B;{mark}\x07\r\n\x1b]133;C;{mark}\x07out\r\n"
    );
    snap = harness.feed(start.as_bytes());
    frame(&mut harness, &mut gpu, &snap)?;
    // Settle: nothing new, so the next frame's only changes are the ones fed.
    snap = harness.feed(b"");
    frame(&mut harness, &mut gpu, &snap)?;
    snap = harness.feed(b"");
    frame(&mut harness, &mut gpu, &snap)?;

    // The block finishes and the cursor moves, with no cell written.
    let finish = format!("\x1b]133;D;0;{mark}\x07\x1b[3;7H");
    snap = harness.feed(finish.as_bytes());
    let painted = frame(&mut harness, &mut gpu, &snap)?;
    if painted != Some(Paint::CursorOnly) {
        return Err(format!(
            "premise: the widened frame was painted {painted:?}, not cursor-only"
        ));
    }
    if harness.rebuild_branch() != RebuildBranch::CursorOnly {
        return Err(format!(
            "premise: the frame took {:?}, not the cursor-only branch",
            harness.rebuild_branch()
        ));
    }
    if !matches!(
        harness.cache.last_frame_cursor_damage,
        PaneFrameDamage::Region(_)
    ) {
        return Err(format!(
            "premise: the final damage is {:?}, not a region",
            harness.cache.last_frame_cursor_damage
        ));
    }
    incremental_matches_fresh(&mut harness, &snap)?;
    // And the frames after it, as the glide does.
    for _ in 0..2 {
        frame(&mut harness, &mut gpu, &snap)?;
    }
    Ok(())
}

#[test]
fn a_cursor_only_rebuild_widened_by_overlay_damage_paints_cursor_only_at_production_sizes() {
    if let Err(message) = cursor_only_frame_with_overlay_damage(1024, 4096) {
        panic!("{message}");
    }
}

#[test]
fn a_cursor_only_rebuild_widened_by_overlay_damage_paints_cursor_only_in_a_small_atlas() {
    for (first, largest) in [(64, 256), (128, 512), (256, 1024)] {
        if let Err(message) = cursor_only_frame_with_overlay_damage(first, largest) {
            panic!("{message}");
        }
    }
}

#[test]
fn instances_sample_their_own_glyph_from_the_gpu_atlas_at_production_sizes() {
    assert_own_glyphs(1024, 4096);
}

/// The eight seeds on an atlas that starts at `first` and may grow to `largest`.
fn assert_own_glyphs(first: u32, largest: u32) {
    for seed in 1..=8_u64 {
        if let Err(message) = run(seed, first, largest) {
            panic!("{message}");
        }
    }
}

// One test a size, because they are slow and run in parallel.

#[test]
fn instances_sample_their_own_glyph_from_a_gpu_atlas_of_up_to_256() {
    assert_own_glyphs(64, 256);
}

#[test]
fn instances_sample_their_own_glyph_from_a_gpu_atlas_of_up_to_512() {
    assert_own_glyphs(128, 512);
}

#[test]
fn instances_sample_their_own_glyph_from_a_gpu_atlas_of_up_to_1024() {
    assert_own_glyphs(256, 1024);
}
