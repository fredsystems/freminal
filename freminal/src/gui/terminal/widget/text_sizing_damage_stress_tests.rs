// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A seeded stress model of the damage a pane reports against the surface a
//! window presents it on.
//!
//! The terminal emulator is fed random PTY-sized chunks of a byte stream
//! (the text sizing exerciser, or a generated mix of page clears, scroll
//! regions, margins, line insert and delete, scrolling, sized blocks and
//! cursor moves). The pane renders only some of the snapshots those chunks
//! produce, so several are skipped between two frames, and the real `show`
//! path reports the damage of each frame it renders.
//!
//! That damage is then applied to a model of the window's back buffers
//! exactly as the presenting layer applies it: each presented frame is
//! painted into one of several buffers, only inside the union of its own
//! damage and the damage of the frames that buffer missed (its age), a frame
//! with no damage is not presented at all, a failed swap makes the next frame
//! a full one, and a buffer whose age is not known is repainted in full. After
//! every frame the buffer on screen must equal a full repaint of the snapshot
//! just shown, pixel for pixel. The pixels are a stand-in for the rendered
//! cells: one value per screen row (its text, its sized blocks, its line
//! width and its selected columns) and the cursor quad on top of that.
//!
//! The model cannot see anything below that granularity (a glyph's own
//! pixels), the GPU side (instance buffers, atlas and texture uploads), or a
//! driver that reports a buffer age that is not true.

use super::text_sizing_page_damage_tests::{RowSig, rows_of};
use super::*;
use crate::gui::colors::cursor_f;
use crate::gui::frame_damage::{PaneDamageInput, decide_frame_damage};
use crate::gui::renderer::CURSOR_QUAD_FLOATS;
use crate::gui::test_support::ShowHarness;
use crate::gui::view_state::LogicalCell;
use freminal_windowing::{DamageHistory, DamageRect, FrameDamage};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// Seeds a default `cargo test` runs for each combination of [`Knobs`].
const DEFAULT_SEEDS: u64 = 1;
/// The environment variable that overrides [`DEFAULT_SEEDS`]: how many seeds
/// every combination of knobs runs (a deep sweep raises it).
const CASES_VAR: &str = "FREMINAL_DAMAGE_STRESS_CASES";
/// Steps (frames the pane renders, or tries to) in one case. Each case pays
/// for a fresh glyph atlas, so a few long cases cost less than many short
/// ones.
const STEPS_PER_CASE: usize = 120;
/// The exerciser's bytes, with every control byte written as `\xNN`.
const EXERCISER: &str = include_str!("text_sizing_exerciser.escaped.txt");

/// The number of seeds to run for each combination of knobs.
fn seeds_per_combination() -> u64 {
    std::env::var(CASES_VAR)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_SEEDS)
}

/// The exerciser script's output, decoded.
pub(super) fn exerciser_bytes() -> Vec<u8> {
    let raw = EXERCISER.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let b = raw[i];
        if b == b'\n' || b == b'\r' {
            i += 1;
        } else if b == b'\\' && raw.get(i + 1) == Some(&b'x') {
            let hex = std::str::from_utf8(&raw[i + 2..i + 4]).unwrap_or("00");
            out.push(u8::from_str_radix(hex, 16).unwrap_or(0));
            i += 4;
        } else {
            out.push(b);
            i += 1;
        }
    }
    out
}

/// A small deterministic generator (splitmix64).
pub(super) struct Rng(pub(super) u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..n` (`n` is never 0).
    pub(super) fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n.max(1)).unwrap_or(1)).unwrap_or(0)
    }

    /// True one time in `n`.
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

/// One generated piece of PTY output.
fn generated_op(rng: &mut Rng) -> Vec<u8> {
    const WORDS: [&str; 6] = ["hello", "Pages", "\u{1F600}", "ab", "\u{1F680}x", " "];
    let cup = format!("\x1b[{};{}H", 1 + rng.below(12), 1 + rng.below(40));
    let word = WORDS[rng.below(WORDS.len())];
    let scale = 1 + rng.below(7);
    let top = 1 + rng.below(6);
    let bottom = top + 1 + rng.below(6);
    let count = 1 + rng.below(4);
    let s = match rng.below(30) {
        0 | 1 => format!("{cup}{word}"),
        2 | 3 => format!("{cup}\x1b]66;s={scale};{word}\x07"),
        4 => format!("{cup}\x1b]66;w={scale};{word}\x07"),
        5 => format!(
            "{cup}\x1b]66;s={scale}:w={}:n=1:d={};ab\x07",
            1 + rng.below(4),
            2 + rng.below(3)
        ),
        6 => "\x1b[H\x1b[2J".to_string(),
        7 => "\x1b[r\x1b[?7h\x1b[H\x1b[2J".to_string(),
        8 => format!("{cup}\x1b[{}J", rng.below(3)),
        9 => format!("{cup}\x1b[{}K", rng.below(3)),
        10 => format!("\x1b[{top};{bottom}r{cup}\x1b[{count}S"),
        11 => format!("\x1b[{top};{bottom}r{cup}\x1b[{count}T"),
        12 => format!("\x1b[{top};{bottom}r{cup}\x1b[{count}L\x1b[r"),
        13 => format!("\x1b[{top};{bottom}r{cup}\x1b[{count}M\x1b[r"),
        14 => format!(
            "\x1b[?69h\x1b[{};{}s{cup}{word}\x1b[?69l",
            2 + rng.below(8),
            14 + rng.below(20)
        ),
        15 => format!("{cup}\x1b#{}{word}", 3 + rng.below(4)),
        16 => format!("\x1b[{}A\x1b[{}C", rng.below(5), rng.below(9)),
        17 => cup,
        18 => format!("\x1b[3{}m{word}\x1b[0m", rng.below(8)),
        19 => "\r\n".repeat(1 + rng.below(14)),
        20 => format!("{cup}\x1b[{count}P\x1b[{count}@"),
        21 => format!("{cup}\x1b[{count}X"),
        22 => {
            if rng.one_in(2) {
                "\x1b[?1049h".to_string()
            } else {
                "\x1b[?1049l".to_string()
            }
        }
        24 | 25 => {
            // The cursor left on a block's cell, then the block replaced by a
            // different size with the cursor put back on it.
            let (row, col) = (1 + rng.below(8), 1 + rng.below(30));
            let (first, second) = (1 + rng.below(5), 1 + rng.below(5));
            format!(
                "\x1b[{row};{col}H\x1b]66;s={first};{word}\x07\x1b[{row};{col}H\
                 \x1b[{row};{col}H\x1b]66;s={second};{word}\x07\x1b[{row};{col}H"
            )
        }
        26 => format!("\x1b[?25{}", if rng.one_in(2) { 'l' } else { 'h' }),
        27 => format!("\x1b[{} q", rng.below(7)),
        28 => format!("\x1b7{cup}{word}\x1b8"),
        29 => format!("{cup}\x1b]66;s={scale};{word}\x07\x1b[?25h"),
        _ => format!("{cup}\x1b]66;s={scale};\u{1F600}\x07\x1b[{count}L"),
    };
    s.into_bytes()
}

/// A framebuffer-sized grid of pixel values.
type Pixels = Vec<u32>;

/// The surface and the pane's place on it, top-left origin.
#[derive(Clone, Copy)]
struct Geometry {
    width: usize,
    height: usize,
    pane_x: usize,
    pane_y: usize,
    pane_w: usize,
    cell_h: usize,
    pane_h: usize,
}

/// The hash of anything hashable, never zero.
fn hash_of<T: Hash>(value: &T) -> u32 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    let h = hasher.finish();
    let folded = u32::try_from(h & 0xFFFF_FFFF).unwrap_or(1) ^ u32::try_from(h >> 32).unwrap_or(1);
    folded | 1
}

/// Where the harness's selection lies on each screen row: the columns it
/// highlights, or `None`.
fn selection_per_row(
    harness: &ShowHarness,
    snap: &TerminalSnapshot,
) -> Vec<Option<(usize, usize)>> {
    let start = snap.total_rows.saturating_sub(snap.term_height);
    let mut rows = vec![None; snap.term_height];
    let Some((from, to)) = harness.view_state.selection.normalised() else {
        return rows;
    };
    for (screen, slot) in rows.iter_mut().enumerate().take(snap.height) {
        let row = snap.row_number_at(start + screen);
        if row < from.row || row > to.row {
            continue;
        }
        let low = if row == from.row { from.col } else { 0 };
        let high = if row == to.row { to.col } else { usize::MAX };
        *slot = Some((low, high));
    }
    rows
}

/// A full repaint of `snap`: the pixels the pane shows for it.
fn render(harness: &ShowHarness, snap: &TerminalSnapshot, geo: Geometry) -> Pixels {
    let mut pixels = vec![0_u32; geo.width * geo.height];
    let rows: Vec<RowSig> = rows_of(snap);
    let selection = selection_per_row(harness, snap);
    for (r, sig) in rows.iter().enumerate() {
        let widths = snap
            .visible_line_widths
            .get(r)
            .map(|w| format!("{w:?}"))
            .filter(|w| w != "Normal");
        // A selection draws over cells; a row with no text has none.
        let selected = selection
            .get(r)
            .copied()
            .flatten()
            .filter(|_| !sig.0.is_empty() || !sig.1.is_empty());
        let value = hash_of(&(sig, widths, selected));
        for y in geo.pane_y + r * geo.cell_h..geo.pane_y + (r + 1) * geo.cell_h {
            let line = y * geo.width;
            if y >= geo.height {
                break;
            }
            pixels[line + geo.pane_x..line + geo.pane_x + geo.pane_w].fill(value);
        }
    }
    for quad in deco_quads(harness) {
        cover(
            &mut pixels,
            geo,
            (quad.left, quad.top, quad.right, quad.bottom),
            quad.value,
        );
    }
    pixels
}

/// A decoration quad as drawn: its bounds in pane pixels and a value standing
/// for its colour.
struct DecoQuad {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    value: u32,
}

/// Every quad in the pane's decoration buffer as it is at this moment: the
/// geometry the GPU would draw, whatever the pane's bookkeeping says was drawn.
fn deco_quads(harness: &ShowHarness) -> Vec<DecoQuad> {
    let rs = harness
        .render_state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    rs.deco_verts
        .as_chunks::<CURSOR_QUAD_FLOATS>()
        .0
        .iter()
        .map(|quad| {
            let (vertices, _) = quad.as_chunks::<6>();
            let xs = vertices.iter().map(|v| v[0]);
            let ys = vertices.iter().map(|v| v[1]);
            DecoQuad {
                left: xs.clone().fold(f32::MAX, f32::min),
                right: xs.fold(f32::MIN, f32::max),
                top: ys.clone().fold(f32::MAX, f32::min),
                bottom: ys.fold(f32::MIN, f32::max),
                value: hash_of(&quad[2..6].iter().map(|c| c.to_bits()).collect::<Vec<_>>()),
            }
        })
        .collect()
}

/// Set `value` on every pixel whose centre is inside `bounds` (pane pixels),
/// within the pane's viewport.
fn cover(
    pixels: &mut Pixels,
    geo: Geometry,
    (left, top, right, bottom): (f32, f32, f32, f32),
    value: u32,
) {
    let (vp_left, vp_top) = (f32_of(geo.pane_x), f32_of(geo.pane_y));
    let (pane_right, pane_bottom) = (vp_left + f32_of(geo.pane_w), vp_top + f32_of(geo.pane_h));
    let rows = centred_span(
        geo.pane_y,
        (geo.pane_y + geo.pane_h).min(geo.height),
        |c| c >= vp_top + top,
        |c| c < (vp_top + bottom).min(pane_bottom),
    );
    let columns = centred_span(
        geo.pane_x,
        geo.pane_x + geo.pane_w,
        |c| c >= vp_left + left,
        |c| c < (vp_left + right).min(pane_right),
    );
    for y in rows {
        for pixel in &mut pixels[y * geo.width + columns.start..y * geo.width + columns.end] {
            *pixel ^= value;
        }
    }
}

/// The pixels along one axis in `from..to` whose centre (the pixel index plus
/// one half) satisfies both `after_start` and `before_end`. Both predicates
/// are monotone in the centre (`after_start` goes from false to true,
/// `before_end` from true to false), so each edge is found by bisection
/// instead of by testing every pixel, and the result is exactly the set a
/// pixel-by-pixel test selects.
fn centred_span(
    from: usize,
    to: usize,
    after_start: impl Fn(f32) -> bool,
    before_end: impl Fn(f32) -> bool,
) -> std::ops::Range<usize> {
    // The first index in `from..to` where `holds` is true, or `to`.
    let first = |from: usize, holds: &dyn Fn(usize) -> bool| {
        let (mut low, mut high) = (from, to.max(from));
        while low < high {
            let mid = low + (high - low) / 2;
            if holds(mid) {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        low
    };
    let start = first(from, &|i| after_start(f32_of(i) + 0.5));
    let end = first(start, &|i| !before_end(f32_of(i) + 0.5));
    start..end
}

/// A damage rect (bottom-left origin) as pixel bounds (top-left origin).
fn rect_pixels(r: DamageRect, geo: Geometry) -> Option<(usize, usize, usize, usize)> {
    let x0 = i64::from(r.x).max(0);
    let x1 = (i64::from(r.x) + i64::from(r.width)).min(i64::try_from(geo.width).ok()?);
    let top = i64::try_from(geo.height).ok()? - i64::from(r.y) - i64::from(r.height);
    let bottom = i64::try_from(geo.height).ok()? - i64::from(r.y);
    let (y0, y1) = (top.max(0), bottom.min(i64::try_from(geo.height).ok()?));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some((
        usize::try_from(x0).ok()?,
        usize::try_from(y0).ok()?,
        usize::try_from(x1).ok()?,
        usize::try_from(y1).ok()?,
    ))
}

/// What the window's buffers hold and what is on screen.
struct Surface {
    geo: Geometry,
    buffers: Vec<Pixels>,
    last_presented: Vec<Option<u64>>,
    displayed: Option<usize>,
    presents: u64,
    /// The presenting layer's own record of what was shown and what failed.
    history: DamageHistory,
}

/// How a frame was painted, for a failure message.
#[derive(Debug)]
struct Presented {
    age: u64,
    kind: &'static str,
    /// The buffer the frame was drawn into.
    buffer: usize,
    /// The region repainted, or `None` for the whole surface.
    region: Option<DamageRect>,
}

impl Surface {
    fn new(geo: Geometry, depth: usize) -> Self {
        Self {
            geo,
            buffers: vec![vec![0xDEAD_BEEF; geo.width * geo.height]; depth],
            last_presented: vec![None; depth],
            displayed: None,
            presents: 0,
            history: DamageHistory::new(),
        }
    }

    /// The region a frame with `damage` repaints into a buffer `age` old, or
    /// `None` for a full repaint: what the presenting layer's history says.
    fn region(&self, damage: &FrameDamage, age: u64) -> Option<DamageRect> {
        if matches!(damage, FrameDamage::None | FrameDamage::Full)
            || matches!(damage, FrameDamage::Partial(rects) if rects.is_empty())
        {
            return None;
        }
        let size_px = [
            u32::try_from(self.geo.width).ok()?,
            u32::try_from(self.geo.height).ok()?,
        ];
        self.history
            .redraw_region(damage, u32::try_from(age).ok()?, size_px)
    }

    /// Present one frame. `target` is a full repaint of what the frame shows.
    fn present(
        &mut self,
        rng: &mut Rng,
        damage: FrameDamage,
        target: &Pixels,
        swap_fails: bool,
    ) -> Option<Presented> {
        // A frame after a failed swap is presented even with nothing to show:
        // the frame the swap lost is not on screen yet.
        let damage = if matches!(damage, FrameDamage::None) && self.history.owes_full_present() {
            FrameDamage::Full
        } else {
            damage
        };
        if matches!(damage, FrameDamage::None) {
            return None;
        }
        let depth = self.buffers.len();
        let candidates: Vec<usize> = (0..depth)
            .filter(|&b| depth == 1 || Some(b) != self.displayed)
            .collect();
        let b = candidates[rng.below(candidates.len())];
        let age = self.last_presented[b].map_or(0, |p| self.presents - p);
        let region = self.region(&damage, age);
        let kind = match (&damage, region) {
            (FrameDamage::Full, _) => "full (damage)",
            (_, None) => "full (fallback)",
            _ => "partial",
        };
        match region {
            None => self.buffers[b].copy_from_slice(target),
            Some(r) => {
                if let Some((x0, y0, x1, y1)) = rect_pixels(r, self.geo) {
                    for y in y0..y1 {
                        let line = y * self.geo.width;
                        self.buffers[b][line + x0..line + x1]
                            .copy_from_slice(&target[line + x0..line + x1]);
                    }
                }
            }
        }
        self.history.push(damage);
        let presented = Presented {
            age,
            kind,
            buffer: b,
            region,
        };
        if swap_fails {
            self.history.note_swap_outcome(Some(&Err::<(), ()>(())));
            self.last_presented[b] = None;
        } else {
            self.history.note_swap_outcome(Some(&Ok::<(), ()>(())));
            self.last_presented[b] = Some(self.presents);
            self.displayed = Some(b);
        }
        self.presents += 1;
        Some(presented)
    }

    /// The first pixel where the screen differs from `target`.
    fn first_difference(&self, target: &Pixels) -> Option<(usize, usize)> {
        let screen = &self.buffers[self.displayed?];
        // Equal buffers are the common case: one slice comparison settles it.
        if screen == target {
            return None;
        }
        let at = screen.iter().zip(target).position(|(a, b)| a != b)?;
        Some((at % self.geo.width, at / self.geo.width))
    }
}

/// What a case did, for a failure message.
#[derive(Default)]
struct Trace(Vec<String>);

impl Trace {
    fn note(&mut self, line: String) {
        self.0.push(line);
    }
}

/// The geometry the harness's pane has.
fn geometry_of(harness: &ShowHarness) -> Geometry {
    let rect = harness.cache.pointer_report_inputs.terminal_rect;
    let (_, cell_h) = harness.cell_size_f32();
    let to = |v: f32| {
        usize::try_from(
            v.max(0.0)
                .approx_as_by::<i64, conv2::RoundToZero>()
                .unwrap_or(0),
        )
        .unwrap_or(0)
    };
    Geometry {
        width: to(rect.max.x.ceil()) + 8,
        height: usize::try_from(harness.framebuffer_height_px()).unwrap_or(0),
        pane_x: to(rect.min.x),
        pane_y: to(rect.min.y),
        pane_w: to(rect.width()),
        cell_h: to(cell_h),
        pane_h: to(rect.height()),
    }
}

/// Where a case's output comes from.
#[derive(Clone, Copy, Debug)]
enum SourceKind {
    Generated,
    Exerciser,
}

/// How often a case's swaps fail.
#[derive(Clone, Copy, Debug)]
enum SwapFailures {
    Never,
    /// One swap in this many fails.
    OneIn(usize),
}

impl SwapFailures {
    /// Whether the swap of the frame being presented fails.
    fn fails(self, rng: &mut Rng) -> bool {
        match self {
            Self::Never => false,
            Self::OneIn(n) => rng.one_in(n),
        }
    }
}

/// The settings every case is run under. They are enumerated, not drawn: each
/// combination runs, so none depends on a seed happening to pick it.
#[derive(Clone, Copy, Debug)]
struct Knobs {
    /// The number of back buffers.
    depth: usize,
    source: SourceKind,
    swaps: SwapFailures,
}

impl Knobs {
    /// Every combination: depth 1 to 4, both sources, swaps that never fail
    /// and swaps that sometimes do.
    fn all() -> Vec<Self> {
        let mut all = Vec::new();
        for depth in 1..=4 {
            for source in [SourceKind::Generated, SourceKind::Exerciser] {
                for swaps in [SwapFailures::Never, SwapFailures::OneIn(12)] {
                    all.push(Self {
                        depth,
                        source,
                        swaps,
                    });
                }
            }
        }
        all
    }
}

/// How a case's output is produced.
enum Source {
    Generated,
    Exerciser { bytes: Vec<u8>, at: usize },
}

impl Source {
    /// The next PTY read: a short chunk of output.
    fn chunk(&mut self, rng: &mut Rng) -> Vec<u8> {
        match self {
            Self::Generated => generated_op(rng),
            Self::Exerciser { bytes, at } => {
                let limit = if rng.one_in(8) { 400 } else { 60 };
                let len = 1 + rng.below(limit);
                let end = (*at + len).min(bytes.len());
                let out = bytes[*at..end].to_vec();
                *at = if end >= bytes.len() { 0 } else { end };
                out
            }
        }
    }
}

/// The cursor a case runs with.
#[derive(Clone, Copy)]
enum CursorSetup {
    /// The harness's own: a steady block, no trail.
    SteadyBlock,
    /// A blinking bar with the trail on, as a user's config has it.
    BlinkingBarGliding,
}

impl CursorSetup {
    /// Configure a fresh harness.
    fn apply(self, harness: &mut ShowHarness) {
        if matches!(self, Self::BlinkingBarGliding) {
            // DECSCUSR 5: a blinking bar.
            harness.feed(b"\x1b[5 q");
            harness.widget.toggles.cursor_trail = true;
            harness.widget.cursor_trail_duration = std::time::Duration::from_millis(150);
        }
    }

    /// Make the next frame arrive one display refresh after the last, so the
    /// glide advances by a fixed step rather than by how fast the test runs.
    fn before_frame(self, harness: &mut ShowHarness) {
        if matches!(self, Self::BlinkingBarGliding)
            && harness.view_state.cursor_last_frame.is_some()
        {
            harness.view_state.cursor_last_frame =
                std::time::Instant::now().checked_sub(std::time::Duration::from_millis(16));
        }
    }
}

/// Where the pane's idea of what it drew disagrees with the decoration buffer
/// the GPU draws: the cursor tail must hold geometry exactly when the pane
/// recorded a quad, and nothing else in the buffer may be the cursor's colour.
fn cursor_bookkeeping_problem(harness: &ShowHarness, snap: &TerminalSnapshot) -> Option<String> {
    let rs = harness
        .render_state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let range = rs.cursor_vert_range?;
    let colour = cursor_f(&snap.theme, snap.cursor_colors.cursor);
    let colour_value = hash_of(&colour.iter().map(|c| c.to_bits()).collect::<Vec<_>>());
    let outside: Vec<usize> = rs
        .deco_verts
        .as_chunks::<CURSOR_QUAD_FLOATS>()
        .0
        .iter()
        .enumerate()
        .filter(|(index, quad)| {
            index * CURSOR_QUAD_FLOATS < range.start
                && hash_of(&quad[2..6].iter().map(|c| c.to_bits()).collect::<Vec<_>>())
                    == colour_value
        })
        .map(|(index, _)| index)
        .collect();
    let tail = rs.deco_verts.len().saturating_sub(range.start);
    drop(rs);
    let claimed = harness.cache.previous_cursor_quad.is_some();
    if tail != range.len {
        return Some(format!(
            "cursor range {range:?} but the tail holds {tail} floats"
        ));
    }
    if claimed != (tail > 0) {
        return Some(format!(
            "the pane recorded a drawn cursor quad {:?} but the tail holds {tail} floats",
            harness.cache.previous_cursor_quad
        ));
    }
    if !outside.is_empty() {
        return Some(format!(
            "cursor-coloured quads {outside:?} sit before the cursor tail at {}",
            range.start
        ));
    }
    None
}

/// Run one seeded case. Returns the first mismatch, if any, as a message.
fn run_case(
    seed: u64,
    steps: usize,
    cursor: CursorSetup,
    knobs: Knobs,
) -> Result<CaseStats, String> {
    let mut rng = Rng(seed);
    let mut harness = ShowHarness::new();
    let mut source = match knobs.source {
        SourceKind::Exerciser => Source::Exerciser {
            bytes: exerciser_bytes(),
            at: 0,
        },
        SourceKind::Generated => Source::Generated,
    };
    cursor.apply(&mut harness);
    let depth = knobs.depth;
    let mut trace = Trace::default();
    // The first frame fixes the geometry.
    let first = harness.feed(b"");
    harness.show_frame(&first, Vec::new());
    let geo = geometry_of(&harness);
    let mut surface = Surface::new(geo, depth);
    let mut stats = CaseStats::default();
    let mut snap = first;
    let mut last_rows = rows_of(&snap);
    trace.note(format!("seed {seed:#x} {knobs:?}"));

    for step in 0..steps {
        // Several PTY reads between two frames; sometimes a long run.
        let reads = match rng.below(6) {
            0 => 0,
            1 => 1 + rng.below(50),
            _ => 1 + rng.below(4),
        };
        for _ in 0..reads {
            let chunk = source.chunk(&mut rng);
            snap = harness.feed(&chunk);
        }
        stats.snapshots += reads;
        if reads > 1 {
            stats.skipped += reads - 1;
        }
        stats.longest_skip = stats.longest_skip.max(reads.saturating_sub(1));
        let selection_touched = rng.one_in(5);
        if selection_touched {
            set_selection(&mut harness, &snap, &mut rng);
        }
        cursor.before_frame(&mut harness);
        harness.show_frame(&snap, Vec::new());
        if let Some(problem) = cursor_bookkeeping_problem(&harness, &snap) {
            return Err(format!(
                "seed {seed:#x}: step {step}: {problem}; last steps, newest first: {:#?}",
                trace.0.iter().rev().take(8).collect::<Vec<_>>()
            ));
        }
        stats.note_cursor(&harness);
        let damage = decide_frame_damage(
            false,
            false,
            &[PaneDamageInput {
                bell_active: false,
                cursor_damage: harness.cache.last_frame_cursor_damage.clone(),
                search_overlay_rects: Vec::new(),
            }],
        );
        let kind = match &damage {
            FrameDamage::None => "none",
            FrameDamage::Full => "full",
            FrameDamage::Partial(_) => "partial",
        };
        let target = render(&harness, &snap, geo);
        let prev_rows = std::mem::replace(&mut last_rows, rows_of(&snap));
        let swap_fails = knobs.swaps.fails(&mut rng);
        let presented = surface.present(&mut rng, damage, &target, swap_fails);
        stats.note_presented(presented.as_ref(), swap_fails);
        trace.note(format!(
            "step {step}: selection_touched {selection_touched} now {:?}, reads {reads}, damage {kind}, {presented:?} into buffer {:?} over {:?}, swap_fails {swap_fails}, pane {:?}",
            harness.view_state.selection.normalised(),
            presented.as_ref().map(|p| p.buffer),
            presented.as_ref().and_then(|p| p.region),
            harness.cache.last_frame_cursor_damage
        ));
        // The one frame whose swap failed is not on screen; every other
        // frame, the one after a failed swap included, must be.
        if swap_fails && presented.is_some() {
            stats.unsynced_frames += 1;
            continue;
        }
        if let Some((x, y)) = surface.first_difference(&target) {
            let tail: Vec<&String> = trace.0.iter().rev().take(8).collect();
            let row = (y.saturating_sub(geo.pane_y)) / geo.cell_h.max(1);
            let selection = selection_per_row(&harness, &snap);
            return Err(format!(
                "row {row}: now {:?} widths {:?} selection {:?} quad {:?}; previous rows {:?}; ",
                rows_of(&snap).get(row),
                snap.visible_line_widths.get(row),
                selection.get(row),
                harness.cache.previous_cursor_quad,
                prev_rows.get(row),
            ) + &format!(
                "seed {seed:#x}: after step {step} the screen differs from a full repaint at ({x}, {y}) \
                 (pane rows {}..{}); last steps, newest first: {tail:#?}",
                geo.pane_y,
                geo.pane_y + geo.pane_h,
            ));
        }
    }
    Ok(stats)
}

/// A random selection of the visible text, or none.
fn set_selection(harness: &mut ShowHarness, snap: &TerminalSnapshot, rng: &mut Rng) {
    if rng.one_in(3) {
        harness.view_state.selection.anchor = None;
        harness.view_state.selection.end = None;
        return;
    }
    let start = snap.total_rows.saturating_sub(snap.term_height);
    let cell = |rng: &mut Rng| LogicalCell {
        col: rng.below(40),
        row: snap.row_number_at(start + rng.below(snap.term_height.max(1))),
    };
    harness.view_state.selection.anchor = Some(cell(rng));
    harness.view_state.selection.end = Some(cell(rng));
    harness.view_state.selection.is_selecting = false;
}

/// What a case exercised.
#[derive(Default, Debug, Clone, Copy)]
struct CaseStats {
    frames: usize,
    /// Most snapshots skipped between two frames.
    longest_skip: usize,
    /// Frames drawn with the cursor's blink on and off.
    blink_on_frames: usize,
    blink_off_frames: usize,
    presented: usize,
    snapshots: usize,
    skipped: usize,
    failed_swaps: usize,
    unsynced_frames: usize,
    cursor_drawn: usize,
    cursor_hidden: usize,
    glide_frames: usize,
    /// Presented frames that repainted only a region.
    partial: usize,
    /// The oldest buffer a frame was painted into.
    oldest_age: u64,
}

impl CaseStats {
    /// Fold the stats of another case into these.
    fn add(&mut self, s: Self) {
        self.frames += s.frames;
        self.presented += s.presented;
        self.snapshots += s.snapshots;
        self.skipped += s.skipped;
        self.failed_swaps += s.failed_swaps;
        self.unsynced_frames += s.unsynced_frames;
        self.cursor_drawn += s.cursor_drawn;
        self.cursor_hidden += s.cursor_hidden;
        self.glide_frames += s.glide_frames;
        self.partial += s.partial;
        self.blink_on_frames += s.blink_on_frames;
        self.blink_off_frames += s.blink_off_frames;
        self.longest_skip = self.longest_skip.max(s.longest_skip);
        self.oldest_age = self.oldest_age.max(s.oldest_age);
    }

    /// Count how the frame just shown was presented.
    fn note_presented(&mut self, presented: Option<&Presented>, swap_fails: bool) {
        self.frames += 1;
        if let Some(p) = presented {
            self.presented += 1;
            if p.kind == "partial" {
                self.partial += 1;
            }
            self.oldest_age = self.oldest_age.max(p.age);
            if swap_fails {
                self.failed_swaps += 1;
            }
        }
    }

    /// Count what the cursor did on the frame just shown.
    fn note_cursor(&mut self, harness: &ShowHarness) {
        match harness.cache.previous_cursor_blink_phase {
            CursorBlinkPhase::On => self.blink_on_frames += 1,
            CursorBlinkPhase::Off => self.blink_off_frames += 1,
        }
        if harness.cache.previous_cursor_quad.is_some() {
            self.cursor_drawn += 1;
        } else {
            self.cursor_hidden += 1;
        }
        if harness.view_state.cursor_visual_row.fract() != 0.0 {
            self.glide_frames += 1;
        }
    }
}

/// Run `seeds` seeds under every combination of knobs, and check that each
/// combination reached what it is there to reach: its depth's oldest buffer,
/// failed swaps exactly where the knob allows them, partial repaints, and
/// runs of skipped snapshots, short and long. Returns the stats of every
/// combination.
fn sweep(seeds: u64, cursor: CursorSetup) -> Vec<(Knobs, CaseStats)> {
    let mut all = Vec::new();
    for (index, knobs) in Knobs::all().into_iter().enumerate() {
        let mut total = CaseStats::default();
        for seed in 0..seeds {
            let numbered = u64::try_from(index).unwrap_or(0) * 1_000_003 + seed;
            match run_case(
                numbered.wrapping_mul(0x2545_F491_4F6C_DD1D) | 1,
                STEPS_PER_CASE,
                cursor,
                knobs,
            ) {
                Ok(s) => total.add(s),
                Err(message) => panic!("{message}"),
            }
        }
        assert_reached(knobs, &total, seeds);
        all.push((knobs, total));
    }
    all
}

/// What a combination of knobs must have exercised.
fn assert_reached(knobs: Knobs, s: &CaseStats, seeds: u64) {
    let frames = STEPS_PER_CASE * usize::try_from(seeds).unwrap_or(1);
    assert_eq!(s.frames, frames, "{knobs:?}: {s:?}");
    assert!(s.partial > 0, "{knobs:?} never repainted a region: {s:?}");
    assert!(
        s.longest_skip >= 10,
        "{knobs:?} never skipped a long run of snapshots: {s:?}"
    );
    assert!(
        s.skipped > s.snapshots / 2,
        "{knobs:?} skipped too few snapshots: {s:?}"
    );
    if knobs.depth == 1 {
        assert_eq!(s.oldest_age, 1, "{knobs:?}: {s:?}");
    } else {
        // A buffer comes round at least once per `depth` presents.
        assert!(
            s.oldest_age >= u64::try_from(knobs.depth).unwrap_or(u64::MAX),
            "{knobs:?} never painted into a buffer of its full age: {s:?}"
        );
    }
    match knobs.swaps {
        SwapFailures::Never => {
            assert_eq!(s.failed_swaps + s.unsynced_frames, 0, "{knobs:?}: {s:?}");
        }
        SwapFailures::OneIn(_) => {
            assert!(
                s.failed_swaps > 0 && s.unsynced_frames > 0,
                "{knobs:?} never failed a swap: {s:?}"
            );
        }
    }
}

/// The sum of every combination's stats.
fn total_of(all: &[(Knobs, CaseStats)]) -> CaseStats {
    let mut total = CaseStats::default();
    for (_, s) in all {
        total.add(*s);
    }
    total
}

#[test]
fn a_pane_that_skips_snapshots_never_leaves_a_back_buffer_stale() {
    let all = sweep(seeds_per_combination(), CursorSetup::SteadyBlock);
    let stats = total_of(&all);
    eprintln!("damage stress: {stats:?}");
    assert!(
        stats.cursor_drawn > 0 && stats.cursor_hidden > 0,
        "the cursor was never both drawn and hidden: {stats:?}"
    );
}

/// The pixels a quad covers on the GPU: a pixel is covered when its centre is
/// inside the quad, and only inside the pane's viewport.
fn gpu_coverage(
    pixels: &mut Pixels,
    geo: Geometry,
    quad: crate::gui::terminal::frame_dirty::CursorQuadRect,
) {
    let (vp_left, vp_top) = (f32_of(geo.pane_x), f32_of(geo.pane_y));
    let (left, right) = (vp_left + quad.x, vp_left + quad.x + quad.width);
    let (top, bottom) = (vp_top + quad.y, vp_top + quad.y + quad.height);
    let (pane_right, pane_bottom) = (vp_left + f32_of(geo.pane_w), vp_top + f32_of(geo.pane_h));
    let rows = centred_span(
        geo.pane_y,
        geo.pane_y + geo.pane_h,
        |c| c >= top,
        |c| c < bottom.min(pane_bottom),
    );
    let columns = centred_span(
        geo.pane_x,
        geo.pane_x + geo.pane_w,
        |c| c >= left,
        |c| c < right.min(pane_right),
    );
    for y in rows {
        pixels[y * geo.width + columns.start..y * geo.width + columns.end].fill(0xFFFF_00FF);
    }
}

/// A pixel coordinate as `f32` (surfaces are far smaller than 2^24).
fn f32_of(value: usize) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

/// Steps in one gliding case.
const TRAIL_STEPS: usize = 100;
/// Seeds a default `cargo test` runs for each depth and swap-failure setting
/// of the gliding test; the seed's number also picks the cell size and the
/// pane's offset, so the seeds together walk every value of each.
const DEFAULT_TRAIL_SEEDS: u64 = 60;

/// What a gliding case exercised.
#[derive(Default, Debug, Clone, Copy)]
struct TrailStats {
    steps: usize,
    partial: usize,
    failed_swaps: usize,
    /// Frames whose quad sat on a fractional column or row.
    fractional: usize,
    /// Frames whose quad was a double-width one.
    wide: usize,
    oldest_age: u64,
}

/// A cursor that glides to fractional positions, with the frames it skips and
/// the back buffers it lands on, leaves no pixel of an earlier quad behind.
/// `number` picks the cell size and the pane's offset.
fn run_trail_case(
    seed: u64,
    number: usize,
    depth: usize,
    swaps: SwapFailures,
) -> Result<TrailStats, String> {
    let mut rng = Rng(seed);
    let (cell_w, cell_h) = (8 + number % 6, 14 + number % 10);
    let (cols, rows) = (30, 16);
    let geo = Geometry {
        width: cols * cell_w + 24,
        height: rows * cell_h + 17,
        pane_x: 5 + number % 9,
        pane_y: 3 + number % 7,
        pane_w: cols * cell_w,
        cell_h,
        pane_h: rows * cell_h,
    };
    let fb_height = i32::try_from(geo.height).unwrap_or(0);
    let pane_px = (f32_of(geo.pane_w), f32_of(geo.pane_h));
    let mut surface = Surface::new(geo, depth);
    let mut previous: Option<crate::gui::terminal::frame_dirty::CursorQuadRect> = None;
    let mut trace = Vec::new();
    let mut stats = TrailStats::default();
    for step in 0..TRAIL_STEPS {
        let x_scale = if rng.one_in(6) { 2.0 } else { 1.0 };
        let col = f32_of(rng.below(cols * 100)) / 100.0;
        let row = f32_of(rng.below(rows * 100)) / 100.0;
        stats.steps += 1;
        if col.fract() != 0.0 || row.fract() != 0.0 {
            stats.fractional += 1;
        }
        if x_scale > 1.0 {
            stats.wide += 1;
        }
        let params = CursorDrawParams {
            appearance: CursorAppearance::Solid(
                freminal_common::cursor::CursorVisualStyle::BlockCursorSteady,
            ),
            col,
            row,
            color: [1.0, 1.0, 0.0, 1.0],
            x_scale,
            blink_on: CursorBlinkPhase::On,
            block: None,
            extras: Vec::new(),
        };
        let current = crate::gui::terminal::frame_dirty::CursorQuadRect::of(
            &params,
            u32::try_from(cell_w).unwrap_or(8),
            u32::try_from(cell_h).unwrap_or(16),
            pane_px,
        );
        let damage = decide_frame_damage(
            false,
            false,
            &[PaneDamageInput {
                bell_active: false,
                cursor_damage: cursor_only_damage_with_extras(
                    current,
                    previous,
                    ExtraQuads::NONE,
                    (f32_of(geo.pane_x), f32_of(geo.pane_y), fb_height),
                ),
                search_overlay_rects: Vec::new(),
            }],
        );
        let mut target = vec![0_u32; geo.width * geo.height];
        gpu_coverage(&mut target, geo, current);
        let swap_fails = swaps.fails(&mut rng);
        let presented = surface.present(&mut rng, damage, &target, swap_fails);
        if let Some(p) = &presented {
            stats.oldest_age = stats.oldest_age.max(p.age);
            if p.kind == "partial" {
                stats.partial += 1;
            }
            if swap_fails {
                stats.failed_swaps += 1;
            }
        }
        previous = Some(current);
        trace.push(format!("step {step}: {current:?}"));
        if swap_fails && presented.is_some() {
            continue;
        }
        if let Some((x, y)) = surface.first_difference(&target) {
            return Err(format!(
                "seed {seed:#x}: step {step}: stale or missing pixel at ({x}, {y}); quads, newest first: {:?}",
                trace.iter().rev().take(5).collect::<Vec<_>>()
            ));
        }
    }
    Ok(stats)
}

#[test]
fn a_gliding_cursor_leaves_no_stale_pixel_at_any_buffer_age() {
    let seeds = seeds_per_combination().max(DEFAULT_TRAIL_SEEDS);
    let mut combination = 0_u64;
    for depth in 1..=4 {
        for swaps in [SwapFailures::Never, SwapFailures::OneIn(15)] {
            let mut total = TrailStats::default();
            for number in 0..usize::try_from(seeds).unwrap_or(1) {
                combination += 1;
                match run_trail_case(
                    combination.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
                    number,
                    depth,
                    swaps,
                ) {
                    Ok(s) => {
                        total.steps += s.steps;
                        total.partial += s.partial;
                        total.failed_swaps += s.failed_swaps;
                        total.fractional += s.fractional;
                        total.wide += s.wide;
                        total.oldest_age = total.oldest_age.max(s.oldest_age);
                    }
                    Err(message) => panic!("{message}"),
                }
            }
            eprintln!("gliding stress, depth {depth}, {swaps:?}: {total:?}");
            assert!(
                total.partial > 0 && total.fractional > total.steps / 2 && total.wide > 0,
                "depth {depth}, {swaps:?}: {total:?}"
            );
            if depth == 1 {
                assert_eq!(total.oldest_age, 1, "depth {depth}: {total:?}");
            } else {
                assert!(
                    total.oldest_age >= u64::try_from(depth).unwrap_or(u64::MAX),
                    "depth {depth} never painted into a buffer of its full age: {total:?}"
                );
            }
            match swaps {
                SwapFailures::Never => assert_eq!(total.failed_swaps, 0, "{total:?}"),
                SwapFailures::OneIn(_) => {
                    assert!(total.failed_swaps > 0, "depth {depth}: {total:?}");
                }
            }
        }
    }
}

/// Feed `steps` one frame each and check the screen against a full repaint
/// after every one, on `depth` buffers.
fn replay(depth: usize, steps: &[&str]) -> Result<(), String> {
    let mut rng = Rng(7);
    let mut harness = ShowHarness::new();
    let first = harness.feed(b"");
    harness.show_frame(&first, Vec::new());
    let geo = geometry_of(&harness);
    let mut surface = Surface::new(geo, depth);
    for (step, bytes) in steps.iter().enumerate() {
        let snap = harness.feed(bytes.as_bytes());
        harness.show_frame(&snap, Vec::new());
        let damage = decide_frame_damage(
            false,
            false,
            &[PaneDamageInput {
                bell_active: false,
                cursor_damage: harness.cache.last_frame_cursor_damage.clone(),
                search_overlay_rects: Vec::new(),
            }],
        );
        let target = render(&harness, &snap, geo);
        surface.present(&mut rng, damage, &target, false);
        if let Some((x, y)) = surface.first_difference(&target) {
            return Err(format!(
                "depth {depth}: step {step}: stale or missing pixel at ({x}, {y}); damage {:?}",
                harness.cache.last_frame_cursor_damage
            ));
        }
    }
    Ok(())
}

/// A block cursor sitting on a block keeps its cursor position while the
/// block under it changes size, so the extent the cursor is drawn over
/// changes without the cursor moving. The old, larger quad must be cleared.
#[test]
fn a_cursor_over_a_block_that_shrinks_leaves_no_old_quad_behind() {
    let steps = [
        "\x1b[H\x1b[2J",
        "\x1b[2;5H\x1b]66;s=4;A\x07\x1b[3;6H",
        "\x1b[2;5H\x1b]66;s=1;A\x07\x1b[3;6H",
        "\x1b[2;5H\x1b]66;s=3;A\x07\x1b[4;7H",
        "\x1b[2;5H\x1b]66;s=2;A\x07\x1b[4;7H",
    ];
    for depth in 1..=4 {
        if let Err(message) = replay(depth, &steps) {
            panic!("{message}");
        }
    }
}

/// A blinking bar cursor with the trail on, as a user's config has it, over
/// the same snapshot-skipping frames: the pane's record of what it drew
/// agrees with its decoration buffer, and the screen equals a full repaint of
/// the buffer after every frame.
#[test]
fn a_blinking_gliding_bar_leaves_no_stale_pixel_on_any_back_buffer() {
    let all = sweep(seeds_per_combination(), CursorSetup::BlinkingBarGliding);
    let stats = total_of(&all);
    eprintln!("blinking bar stress: {stats:?}");
    for (knobs, s) in &all {
        assert!(
            s.cursor_drawn > 0
                && s.cursor_hidden > 0
                && s.blink_on_frames > 0
                && s.blink_off_frames > 0
                && s.glide_frames > 0,
            "{knobs:?}: the cursor did not both blink and glide: {s:?}"
        );
    }
}
