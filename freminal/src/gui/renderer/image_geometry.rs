// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Image quad geometry: the pixel rectangle and texture window of every image
//! the snapshot lists, and of every Unicode placeholder run.
//!
//! The snapshot carries images as a sparse list of
//! [`ResolvedPlacement`]s (origin cell, size in cells, crop, clip, offset) and
//! as [`PlaceholderRun`]s (cells of text that show tiles of an image through a
//! virtual placement). [`build_image_verts`] turns each entry into one textured
//! quad, in pixels of the pane's cell grid, and records the draw order.
//!
//! Everything here is pure CPU math, testable without a GL context.
//!
//! # Rows
//!
//! An entry names its origin by a stable [`RowNumber`]. It is translated to a
//! snapshot row, then to a screen row, by the same mapping the text uses ([`ScreenRows`]), so an image lands on the screen row its origin
//! row's text lands on whatever folds, scrolled-off rendered rows or extra
//! window rows are in play. An entry may start above the window or reach past
//! its bottom: its top is computed from the screen row of the rows it does
//! show (negative when it starts above the screen) and the quad is clipped.
//!
//! A fold between an entry's rows splits it on screen. The quad covers only the
//! contiguous run of screen rows its rows map to, starting from the first row
//! that is shown: the part below a fold is not drawn. That is a known
//! limitation; the rows below a fold are hidden behind its placeholder line
//! anyway, and no listed image is cut across a fold in practice.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use conv2::{ApproxFrom, ValueFrom};
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_terminal_emulator::{
    ImageLayer, ImageSizeMode, InlineImage, MAX_PLACEMENT_EXTENT, PlaceholderRun,
    ResolvedPlacement, SourceCrop,
};
use tracing::error;

use super::vertex::{IMG_VERTEX_FLOATS, VERTS_PER_QUAD, gl_f32, gl_f32_u32};

/// The `z` placeholder runs are drawn at: under text, over the lowest
/// layer's placements.
const RUN_Z_INDEX: i32 = -1;

/// The largest column magnitude the origin of an entry is taken at. A
/// relative placement can sit far left of column 0; anything this far out is
/// off the grid either way, and clamping keeps the pixel math finite.
const ORIGIN_COL_LIMIT: i64 = 1 << 20;

/// One entry in the authoritative image draw order.
///
/// Carries both the placement instance id (identifying the vertex slab in the
/// image VBO) and the underlying image id (which, with the active screen,
/// forms the `ImageKey` into the GPU texture cache in `gpu.rs`'s
/// `image_textures` map): texture upload and lookup are keyed by screen and
/// `image_id` (the pixel data, which several placements may share), while the
/// instance tells placements of one image apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageDrawEntry {
    /// The placement-instance id: the placement, or the virtual placement a
    /// placeholder run names.
    pub instance_id: u64,
    /// The underlying image id: which GPU texture to bind.
    pub image_id: u64,
    /// The pass the entry is drawn in, relative to cell backgrounds and text.
    pub layer: ImageLayer,
}

/// The contiguous index ranges of the draw order, one per [`ImageLayer`].
///
/// The draw order is sorted by `z`, and a layer is a band of `z`, so each
/// layer's entries are contiguous and the layers follow one another:
/// `below_background`, then `below_text`, then `above_text`, together covering
/// every index of the draw order exactly once. An empty layer is an empty
/// range, and its pass is not drawn.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImageLayerRanges {
    /// Entries drawn under cell backgrounds.
    pub below_background: Range<usize>,
    /// Entries drawn over cell backgrounds and under text.
    pub below_text: Range<usize>,
    /// Entries drawn over text.
    pub above_text: Range<usize>,
}

impl ImageLayerRanges {
    /// No entries in any layer.
    pub const EMPTY: Self = Self {
        below_background: 0..0,
        below_text: 0..0,
        above_text: 0..0,
    };

    /// The ranges of a draw order already sorted by layer (as
    /// [`build_image_verts`] leaves it).
    #[must_use]
    pub fn of_sorted(draw_order: &[ImageDrawEntry]) -> Self {
        let count = |layer: ImageLayer| draw_order.iter().filter(|e| e.layer == layer).count();
        let below_background_end = count(ImageLayer::BelowBackground);
        let below_text_end = below_background_end + count(ImageLayer::BelowText);
        Self {
            below_background: 0..below_background_end,
            below_text: below_background_end..below_text_end,
            above_text: below_text_end..draw_order.len(),
        }
    }
}

/// How a snapshot row maps to a screen row.
///
/// The window is the span of snapshot rows the snapshot describes, starting at
/// the row numbered `window_start`. `screen_row_of` is the GUI's
/// snapshot-to-screen mapping for text: it takes a snapshot row (negative for
/// a row above the window) and answers its signed screen row (negative above
/// the top of the screen), or `None` for a row a fold hides.
pub struct ScreenRows<'a> {
    /// The row number of the window's first row.
    pub window_start: RowNumber,
    /// How many rows the window has (`term_height + window_extra_rows`).
    pub window_rows: usize,
    /// The snapshot-to-screen row mapping.
    pub screen_row_of: &'a dyn Fn(i64) -> Option<i64>,
}

/// The pane's cell grid and the pixel size of a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellGrid {
    /// Columns of the grid.
    pub cols: usize,
    /// Screen rows of the grid.
    pub rows: usize,
    /// Cell width in physical pixels.
    pub cell_width: u32,
    /// Cell height in physical pixels.
    pub cell_height: u32,
}

/// Everything [`build_image_verts`] reads.
pub struct ImageVertsInput<'a> {
    /// The snapshot's resolved placements.
    pub placements: &'a [ResolvedPlacement],
    /// The snapshot's Unicode placeholder runs.
    pub runs: &'a [PlaceholderRun],
    /// The images the entries name, by image id.
    pub images: &'a HashMap<u64, Arc<InlineImage>>,
    /// The snapshot-to-screen row mapping.
    pub rows: &'a ScreenRows<'a>,
    /// The pane's cell grid.
    pub grid: CellGrid,
}

/// An axis-aligned rectangle, in pixels or in texture coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rect {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Rect {
    const fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    /// The whole texture.
    const FULL_TEXTURE: Self = Self::new(0.0, 0.0, 1.0, 1.0);

    /// A rectangle that bounds nothing.
    const UNBOUNDED: Self = Self::new(
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
        f32::INFINITY,
        f32::INFINITY,
    );

    /// The part of `self` inside `bounds`, or `None` when it is empty.
    fn intersection(self, bounds: Self) -> Option<Self> {
        let rect = Self::new(
            self.x0.max(bounds.x0),
            self.y0.max(bounds.y0),
            self.x1.min(bounds.x1),
            self.y1.min(bounds.y1),
        );
        (rect.x1 > rect.x0 && rect.y1 > rect.y0).then_some(rect)
    }

    const fn translated(self, dx: f32, dy: f32) -> Self {
        Self::new(self.x0 + dx, self.y0 + dy, self.x1 + dx, self.y1 + dy)
    }
}

/// A textured rectangle: where it is drawn and the window of the texture it
/// shows.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Quad {
    pos: Rect,
    uv: Rect,
}

impl Quad {
    /// The part of the quad inside `bounds`, with the texture window cut in
    /// proportion. `None` when nothing is left.
    fn clipped(self, bounds: Rect) -> Option<Self> {
        let pos = self.pos.intersection(bounds)?;
        let width = self.pos.x1 - self.pos.x0;
        let height = self.pos.y1 - self.pos.y0;
        let lerp = |from: f32, to: f32, t: f32| (to - from).mul_add(t, from);
        let u_at = |x: f32| lerp(self.uv.x0, self.uv.x1, (x - self.pos.x0) / width);
        let v_at = |y: f32| lerp(self.uv.y0, self.uv.y1, (y - self.pos.y0) / height);
        Some(Self {
            pos,
            uv: Rect::new(u_at(pos.x0), v_at(pos.y0), u_at(pos.x1), v_at(pos.y1)),
        })
    }

    const fn translated(self, dx: f32, dy: f32) -> Self {
        Self {
            pos: self.pos.translated(dx, dy),
            uv: self.uv,
        }
    }

    /// The six vertices (two triangles) of the quad, `[x, y, u, v]` each.
    const fn vertices(self) -> [f32; IMG_VERTEX_FLOATS * VERTS_PER_QUAD] {
        let Rect { x0, y0, x1, y1 } = self.pos;
        let Rect {
            x0: u0,
            y0: v0,
            x1: u1,
            y1: v1,
        } = self.uv;
        [
            x0, y0, u0, v0, x1, y0, u1, v0, x0, y1, u0, v1, // Triangle 1
            x1, y0, u1, v0, x1, y1, u1, v1, x0, y1, u0, v1, // Triangle 2
        ]
    }
}

/// A quad with its place in the draw order.
struct DrawnQuad {
    z_index: i32,
    image_id: u64,
    instance: u64,
    quad: Quad,
}

/// The pixel size of one cell.
#[derive(Debug, Clone, Copy)]
struct CellPixels {
    width: f32,
    height: f32,
}

impl CellPixels {
    fn of(grid: CellGrid) -> Self {
        Self {
            width: gl_f32_u32(grid.cell_width),
            height: gl_f32_u32(grid.cell_height),
        }
    }
}

/// Write the image vertex data into the caller-supplied `verts` buffer and the
/// matching draw order into `draw_order`; both are cleared first so their heap
/// allocations are reused across frames.
///
/// One quad is emitted per listed placement and per placeholder run, in
/// `(z, image id, instance)` order (runs at `z = -1`): equal `z` puts the
/// lower image id below the higher one, and one image's placements are told
/// apart by instance. `draw_order[n]` names the image of vertex slab `n`, so
/// the draw loop and the vertex data share this one order. An entry whose
/// image is not in `images`, that lies wholly off the grid, or that a fold
/// hides, emits nothing.
///
/// Emits `IMG_VERTEX_FLOATS` floats per vertex, `VERTS_PER_QUAD` vertices per
/// quad.
///
/// Returns the index ranges of the three layers within `draw_order` (see
/// [`ImageLayerRanges`]); a placeholder run is always in the layer under text.
pub fn build_image_verts(
    input: &ImageVertsInput<'_>,
    verts: &mut Vec<f32>,
    draw_order: &mut Vec<ImageDrawEntry>,
) -> ImageLayerRanges {
    // Reuse existing heap allocation: clear but keep capacity.
    verts.clear();
    draw_order.clear();

    if (input.placements.is_empty() && input.runs.is_empty()) || input.images.is_empty() {
        return ImageLayerRanges::EMPTY;
    }

    let mut drawn: Vec<DrawnQuad> = Vec::with_capacity(input.placements.len() + input.runs.len());
    for placement in input.placements {
        if let Some(image) = input.images.get(&placement.image_id)
            && let Some(quad) = placement_quad(placement, image, input)
        {
            drawn.push(DrawnQuad {
                z_index: placement.z_index,
                image_id: placement.image_id,
                instance: placement.instance.get(),
                quad,
            });
        }
    }
    for run in input.runs {
        if let Some(image) = input.images.get(&run.image_id)
            && let Some(quad) = run_quad(run, image, input)
        {
            drawn.push(DrawnQuad {
                z_index: RUN_Z_INDEX,
                image_id: run.image_id,
                instance: run.virtual_instance.get(),
                quad,
            });
        }
    }

    // A stable sort: quads of one run's virtual placement share a key and keep
    // the order the snapshot listed them in.
    drawn.sort_by_key(|d| (d.z_index, d.image_id, d.instance));

    verts.reserve(drawn.len() * VERTS_PER_QUAD * IMG_VERTEX_FLOATS);
    for d in &drawn {
        draw_order.push(ImageDrawEntry {
            instance_id: d.instance,
            image_id: d.image_id,
            layer: ImageLayer::from_z(d.z_index),
        });
        verts.extend_from_slice(&d.quad.vertices());
    }
    ImageLayerRanges::of_sorted(draw_order)
}

// ---------------------------------------------------------------------------
//  Placements
// ---------------------------------------------------------------------------

/// The quad of one listed placement, in pane pixels and clipped to the grid.
fn placement_quad(
    placement: &ResolvedPlacement,
    image: &InlineImage,
    input: &ImageVertsInput<'_>,
) -> Option<Quad> {
    let rows = placement.size.rows;
    if rows == 0 || placement.clip.covers_all_of(rows) {
        return None;
    }
    let cell = CellPixels::of(input.grid);
    let local = local_quad(placement, image, input.grid, cell)?;

    // The rows of the placement's rectangle that are still shown, in snapshot
    // rows; the contiguous stretch of them the screen shows decides where the
    // placement's top is.
    let origin_row = signed_row_offset(input.rows.window_start, placement.origin_row)?;
    let shown_top = origin_row.saturating_add(i64::from(placement.clip.top));
    let shown_bottom =
        origin_row.saturating_add(i64::from(rows.saturating_sub(placement.clip.bottom)));
    let run = screen_run(input.rows, shown_top, shown_bottom)?;
    let origin_screen_row = run
        .screen_top
        .saturating_sub(run.top.saturating_sub(origin_row));

    let origin_x = gl_f32_i64(
        placement
            .origin_col
            .clamp(-ORIGIN_COL_LIMIT, ORIGIN_COL_LIMIT),
    ) * cell.width;
    let origin_y = gl_f32_i64(origin_screen_row) * cell.height;
    local.translated(origin_x, origin_y).clipped(
        run.window(cell)
            .intersection(grid_bounds(input.grid, cell))?,
    )
}

/// The quad of a placement relative to its own origin (the top-left of its
/// first cell), after its row clip and sub-cell offset.
fn local_quad(
    placement: &ResolvedPlacement,
    image: &InlineImage,
    grid: CellGrid,
    cell: CellPixels,
) -> Option<Quad> {
    let (dest, uv) = destination_and_source(placement, image, cell);
    let cut = shown_window(placement, cell);
    let quad = Quad { pos: dest, uv }.clipped(cut)?;

    let (dx, dy) = placement.subcell_offset.map_or((0.0, 0.0), |offset| {
        // The resolving handler already keeps the offset inside the cell; keep
        // it there here too, so a quad built from other input cannot spill a
        // whole cell.
        (
            gl_f32_u32(offset.x.min(grid.cell_width.saturating_sub(1))),
            gl_f32_u32(offset.y.min(grid.cell_height.saturating_sub(1))),
        )
    });
    Some(quad.translated(dx, dy))
}

/// The rectangle the image is drawn into, relative to the placement's origin,
/// and the window of the texture it shows.
///
/// The mode says how the source (the crop, or the whole image) fills the
/// placement:
///
/// - `ExplicitCells` stretches it over `cols x rows` cells.
/// - `ExplicitRows` draws it `rows` cells tall and as wide as its aspect ratio
///   makes it; `ExplicitColumns` draws it `cols` cells wide and as tall as its
///   aspect ratio makes it. The other axis is anchored at the origin and may
///   cover a fraction of a cell more than it, which is what the placement's
///   cells round up to.
/// - `NativePixels` draws it at its own pixel size: a crop at the crop's size
///   and an image at its own.
///
/// The footprint the placement stores (`size.cols`, `size.rows`) is the same
/// rectangle in cells: the terminal re-derives it from the image's pixel size
/// and the cell size whenever the cell size changes, so the draw, the clip,
/// the damage and the list all describe one extent. Two cases are left where
/// the picture is larger than the stored extent, and [`shown_window`] decides
/// them: a count cut to the placement cap (the picture is clipped at the cap),
/// and a frame drawn before the terminal has applied a new cell size.
///
/// A source with no size (a zero-sized crop or image) falls back to the
/// placement's cells in every mode but `ExplicitCells`, which needs none.
fn destination_and_source(
    placement: &ResolvedPlacement,
    image: &InlineImage,
    cell: CellPixels,
) -> (Rect, Rect) {
    let cells = Rect::new(
        0.0,
        0.0,
        gl_f32_u32(placement.size.cols) * cell.width,
        gl_f32_u32(placement.size.rows) * cell.height,
    );
    let uv = source_window(placement.source_crop, image);
    let (source_width, source_height) = match placement.source_crop {
        Some(crop) if crop.width > 0 && crop.height > 0 => (crop.width, crop.height),
        _ => (image.width_px, image.height_px),
    };
    let source = (source_width > 0 && source_height > 0)
        .then(|| (gl_f32_u32(source_width), gl_f32_u32(source_height)));
    let dest = match (placement.size.mode, source) {
        (ImageSizeMode::ExplicitRows, Some((width, height))) => {
            let drawn_height = cells.y1;
            Rect::new(0.0, 0.0, drawn_height * width / height, drawn_height)
        }
        (ImageSizeMode::ExplicitColumns, Some((width, height))) => {
            let drawn_width = cells.x1;
            Rect::new(0.0, 0.0, drawn_width, drawn_width * height / width)
        }
        (ImageSizeMode::NativePixels, Some((width, height))) => Rect::new(0.0, 0.0, width, height),
        (ImageSizeMode::ExplicitCells, _) | (_, None) => cells,
    };
    (dest, uv)
}

/// The window of the texture a source crop (or the whole image) shows.
fn source_window(crop: Option<SourceCrop>, image: &InlineImage) -> Rect {
    match crop {
        Some(crop) if image.width_px > 0 && image.height_px > 0 => {
            let width = gl_f32_u32(image.width_px);
            let height = gl_f32_u32(image.height_px);
            Rect::new(
                gl_f32_u32(crop.x) / width,
                gl_f32_u32(crop.y) / height,
                gl_f32_u32(crop.x.saturating_add(crop.width)) / width,
                gl_f32_u32(crop.y.saturating_add(crop.height)) / height,
            )
        }
        _ => Rect::FULL_TEXTURE,
    }
}

/// The part of the placement's rectangle that may be drawn, relative to its
/// origin: what a scroll left showing, and what the placement cap left.
///
/// - The rows cut from the top and the bottom by a scroll are outside it.
/// - A count the terminal cut to [`MAX_PLACEMENT_EXTENT`] bounds the picture:
///   an axis the terminal derived from the aspect ratio (the columns of an
///   `ExplicitRows` placement, the rows of an `ExplicitColumns` one) can come to
///   more cells than the cap, and what lies past the stored count is neither
///   damaged nor listed. The picture is cut there, in proportion, so what shows
///   is the part nearest the origin at its own scale, never squashed. An axis
///   below the cap is never cut: a derived count is the picture's size rounded
///   up, so the picture always fits it.
///
/// Every other side is unbounded, which leaves one case where a quad is larger
/// than its stored extent: a frame drawn just before a new cell size has
/// reached the terminal, which still holds the extent it derived for the old
/// one. That frame is left whole rather than trimmed to a stale count; the next
/// snapshot carries the new extent.
fn shown_window(placement: &ResolvedPlacement, cell: CellPixels) -> Rect {
    let clip = placement.clip;
    let mut window = Rect::UNBOUNDED;
    if clip.top > 0 {
        window.y0 = gl_f32_u32(clip.top) * cell.height;
    }
    if clip.bottom > 0 {
        window.y1 = gl_f32_u32(placement.size.rows.saturating_sub(clip.bottom)) * cell.height;
    }
    if placement.size.rows >= MAX_PLACEMENT_EXTENT {
        window.y1 = window.y1.min(gl_f32_u32(placement.size.rows) * cell.height);
    }
    if placement.size.cols >= MAX_PLACEMENT_EXTENT {
        window.x1 = gl_f32_u32(placement.size.cols) * cell.width;
    }
    window
}

// ---------------------------------------------------------------------------
//  Placeholder runs
// ---------------------------------------------------------------------------

/// The quad of one run of placeholder cells, in pane pixels and clipped to the
/// grid.
///
/// The image is fitted into the virtual placement's rectangle (`virtual_size`
/// cells) the way a "contain" fit does: scaled by the smaller of the two axis
/// ratios and centred, so a non-square image is letterboxed. The run covers
/// its tiles' slice of that rectangle, and shows the part of the fitted image
/// that falls inside it; a run inside the letterbox band shows nothing. The
/// whole image is fitted, whatever crop a placement of it carries.
fn run_quad(
    run: &PlaceholderRun,
    image: &InlineImage,
    input: &ImageVertsInput<'_>,
) -> Option<Quad> {
    let window_rows = i64::value_from(input.rows.window_rows).ok()?;
    let row = signed_row_offset(input.rows.window_start, run.origin_row)?;
    if !(0..window_rows).contains(&row) {
        return None;
    }
    let screen_row = (input.rows.screen_row_of)(row)?;

    let cell = CellPixels::of(input.grid);
    let fitted = contain_fit(image, run.virtual_size, cell)?;
    let tile = Rect::new(
        gl_f32_u32(run.tile_col) * cell.width,
        gl_f32_u32(run.tile_row) * cell.height,
        gl_f32_u32(run.tile_col.saturating_add(run.len)) * cell.width,
        gl_f32_u32(run.tile_row.saturating_add(1)) * cell.height,
    );
    let shown = tile.intersection(fitted)?;

    // The run's cells sit at its origin; its slice of the virtual rectangle
    // starts at the tile's top-left, so the shown part is offset from there.
    let origin_x = gl_f32_u32(run.origin_col) * cell.width;
    let origin_y = gl_f32_i64(screen_row) * cell.height;
    let width = fitted.x1 - fitted.x0;
    let height = fitted.y1 - fitted.y0;
    Quad {
        pos: shown.translated(origin_x - tile.x0, origin_y - tile.y0),
        uv: Rect::new(
            (shown.x0 - fitted.x0) / width,
            (shown.y0 - fitted.y0) / height,
            (shown.x1 - fitted.x0) / width,
            (shown.y1 - fitted.y0) / height,
        ),
    }
    .clipped(grid_bounds(input.grid, cell))
}

/// The rectangle of the whole image fitted and centred in a virtual placement
/// of `size` cells, relative to the virtual placement's top-left. `None` when
/// either has no area.
fn contain_fit(image: &InlineImage, size: (u32, u32), cell: CellPixels) -> Option<Rect> {
    if image.width_px == 0 || image.height_px == 0 || size.0 == 0 || size.1 == 0 {
        return None;
    }
    let virtual_width = gl_f32_u32(size.0) * cell.width;
    let virtual_height = gl_f32_u32(size.1) * cell.height;
    let image_width = gl_f32_u32(image.width_px);
    let image_height = gl_f32_u32(image.height_px);
    let scale = (virtual_width / image_width).min(virtual_height / image_height);
    let fitted_width = image_width * scale;
    let fitted_height = image_height * scale;
    let x = (virtual_width - fitted_width) / 2.0;
    let y = (virtual_height - fitted_height) / 2.0;
    Some(Rect::new(x, y, x + fitted_width, y + fitted_height))
}

// ---------------------------------------------------------------------------
//  Rows
// ---------------------------------------------------------------------------

/// The stretch of screen rows an entry's rows map to, from its first shown
/// row on.
///
/// Snapshot rows `top..bottom` (either end may lie outside the window) map to
/// screen rows `screen_top..` one for one.
struct ScreenRun {
    /// The first snapshot row of the stretch (negative above the window).
    top: i64,
    /// The screen row of `top`.
    screen_top: i64,
    /// The screen row the stretch is cut at when rows above it were hidden by a
    /// fold.
    top_cut: Option<i64>,
    /// The screen row the stretch is cut at when rows below it were hidden by
    /// a fold.
    bottom_cut: Option<i64>,
}

impl ScreenRun {
    /// The pixel window the stretch confines the entry to: unbounded except
    /// where a fold cut it.
    fn window(&self, cell: CellPixels) -> Rect {
        let mut window = Rect::UNBOUNDED;
        if let Some(row) = self.top_cut {
            window.y0 = gl_f32_i64(row) * cell.height;
        }
        if let Some(row) = self.bottom_cut {
            window.y1 = gl_f32_i64(row) * cell.height;
        }
        window
    }
}

/// The contiguous stretch of screen rows the snapshot rows `top..bottom` map
/// to, or `None` when none of them is shown.
///
/// The stretch begins at the first row inside the window the mapping shows and
/// ends at the first row it hides or maps out of sequence. Rows above the
/// window, and rows past its bottom, follow the window's first and last row
/// one for one: the window ends where the screen ends, so they are off the
/// screen and only the clip cares where they would have been.
fn screen_run(rows: &ScreenRows<'_>, top: i64, bottom: i64) -> Option<ScreenRun> {
    let window_rows = i64::value_from(rows.window_rows).ok()?;
    let first = top.max(0);
    let last = bottom.min(window_rows);
    let (start, start_screen) =
        (first..last).find_map(|row| (rows.screen_row_of)(row).map(|screen| (row, screen)))?;

    let mut end = start + 1;
    while end < last && (rows.screen_row_of)(end) == Some(start_screen + (end - start)) {
        end += 1;
    }

    let (run_top, screen_top) = if start == 0 && top < 0 {
        (top, start_screen + top)
    } else {
        (start, start_screen)
    };
    let run_bottom = if end == window_rows && bottom > window_rows {
        bottom
    } else {
        end
    };
    Some(ScreenRun {
        top: run_top,
        screen_top,
        top_cut: (run_top > top).then_some(screen_top),
        bottom_cut: (run_bottom < bottom).then_some(screen_top + (run_bottom - run_top)),
    })
}

/// How many rows `row` is below `window_start`: negative when it is above. `None`
/// when the two are in different row namespaces (the other screen's) or the
/// distance does not fit.
fn signed_row_offset(window_start: RowNumber, row: RowNumber) -> Option<i64> {
    row.rows_after(window_start).map_or_else(
        || {
            window_start
                .rows_after(row)
                .and_then(|above| i64::value_from(above).ok())
                .map(|above| -above)
        },
        |below| i64::value_from(below).ok(),
    )
}

/// The pane's cell grid in pixels: the area an image may draw into.
fn grid_bounds(grid: CellGrid, cell: CellPixels) -> Rect {
    Rect::new(
        0.0,
        0.0,
        gl_f32(grid.cols) * cell.width,
        gl_f32(grid.rows) * cell.height,
    )
}

/// Convert an `i64` to `f32` for pixel math, `0.0` when it cannot be
/// approximated (the callers' values are row and column counts).
fn gl_f32_i64(val: i64) -> f32 {
    f32::approx_from(val).unwrap_or_else(|_| {
        error!("gl_f32_i64: i64 {val} cannot be approximated as f32");
        0.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_terminal_emulator::{
        AnimationControl, ImageLayer, ImagePixelFormat, ImageUsageHint, PlacementInstance,
        PlacementSize, PlacementsGeneration, RowClip, SubCellOffset,
    };

    const CELL_W: u32 = 8;
    const CELL_H: u32 = 16;
    const EPS: f32 = 1e-4;

    /// The row number of the first row of every test window.
    fn window_start() -> RowNumber {
        RowNumber::new(100)
    }

    /// An 80x4 grid of 8x16 cells (640x64 pixels).
    const GRID: CellGrid = CellGrid {
        cols: 80,
        rows: 4,
        cell_width: CELL_W,
        cell_height: CELL_H,
    };

    fn image(id: u64, width: u32, height: u32) -> InlineImage {
        InlineImage {
            id,
            pixels: Arc::from(vec![0u8; 4]),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: width,
            height_px: height,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        }
    }

    fn images(list: &[InlineImage]) -> HashMap<u64, Arc<InlineImage>> {
        list.iter().map(|i| (i.id, Arc::new(i.clone()))).collect()
    }

    /// A placement of image `image_id` whose origin is `row` rows below the
    /// window's first row (negative: above it) at column `col`, `cols x rows`
    /// cells, explicitly sized, unclipped, no crop or offset, `z = 0`.
    fn placement(
        image_id: u64,
        (row, col): (i64, i64),
        (cols, rows): (u32, u32),
    ) -> ResolvedPlacement {
        ResolvedPlacement {
            instance: PlacementInstance::new(),
            image_id,
            layer: ImageLayer::from_z(0),
            z_index: 0,
            origin_row: window_start().offset(row),
            origin_col: col,
            size: PlacementSize {
                cols,
                rows,
                mode: ImageSizeMode::ExplicitCells,
            },
            source_crop: None,
            subcell_offset: None,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        }
    }

    /// A run of `len` cells of image `image_id` at `row` below the window's
    /// first row and column `col`, showing tile row `tile_row` from tile column
    /// `tile_col` on, of a `virtual_size` virtual placement.
    fn run(
        image_id: u64,
        (row, col): (u64, u32),
        len: u32,
        (tile_row, tile_col): (u32, u32),
        virtual_size: (u32, u32),
    ) -> PlaceholderRun {
        PlaceholderRun {
            image_id,
            virtual_instance: PlacementInstance::new(),
            origin_row: window_start().saturating_add(usize::try_from(row).unwrap()),
            origin_col: col,
            len,
            tile_row,
            tile_col,
            virtual_size,
        }
    }

    /// Build the vertices of `placements` and `runs` over a window of
    /// `window_rows` rows mapped to the screen by `screen_row_of`, on `grid`.
    fn build_with(
        placements: &[ResolvedPlacement],
        runs: &[PlaceholderRun],
        images: &HashMap<u64, Arc<InlineImage>>,
        window_rows: usize,
        screen_row_of: &dyn Fn(i64) -> Option<i64>,
        grid: CellGrid,
    ) -> (Vec<f32>, Vec<ImageDrawEntry>) {
        let rows = ScreenRows {
            window_start: window_start(),
            window_rows,
            screen_row_of,
        };
        let mut verts = Vec::new();
        let mut draw_order = Vec::new();
        build_image_verts(
            &ImageVertsInput {
                placements,
                runs,
                images,
                rows: &rows,
                grid,
            },
            &mut verts,
            &mut draw_order,
        );
        (verts, draw_order)
    }

    /// Build with a window equal to the grid and snapshot rows equal to screen
    /// rows.
    fn build(
        placements: &[ResolvedPlacement],
        runs: &[PlaceholderRun],
        images: &HashMap<u64, Arc<InlineImage>>,
    ) -> (Vec<f32>, Vec<ImageDrawEntry>) {
        build_with(placements, runs, images, GRID.rows, &Some, GRID)
    }

    /// The pixel rectangle and texture window of quad `n`:
    /// `([x0, y0, x1, y1], [u0, v0, u1, v1])`.
    fn quad_at(verts: &[f32], n: usize) -> ([f32; 4], [f32; 4]) {
        let base = n * VERTS_PER_QUAD * IMG_VERTEX_FLOATS;
        let vertex = |i: usize| &verts[base + i * IMG_VERTEX_FLOATS..][..IMG_VERTEX_FLOATS];
        let (top_left, bottom_right) = (vertex(0), vertex(4));
        (
            [top_left[0], top_left[1], bottom_right[0], bottom_right[1]],
            [top_left[2], top_left[3], bottom_right[2], bottom_right[3]],
        )
    }

    /// Assert that quad 0 has exactly the rectangle `pos` and window `uv`, and
    /// that it is the only quad.
    #[track_caller]
    fn assert_one_quad(verts: &[f32], pos: [f32; 4], uv: [f32; 4]) {
        assert_eq!(
            verts.len(),
            VERTS_PER_QUAD * IMG_VERTEX_FLOATS,
            "exactly one quad"
        );
        let (got_pos, got_uv) = quad_at(verts, 0);
        for (name, got, want) in [("pos", got_pos, pos), ("uv", got_uv, uv)] {
            for (g, w) in got.iter().zip(want.iter()) {
                assert!((g - w).abs() < EPS, "{name}: got {got:?}, want {want:?}");
            }
        }
    }

    // ── explicit and native sizes ──────────────────────────────────────────

    #[test]
    fn an_explicit_size_fills_its_cells_at_its_origin() {
        let p = placement(1, (1, 2), (3, 2));
        let (verts, order) = build(&[p], &[], &images(&[image(1, 100, 100)]));
        assert_one_quad(&verts, [16.0, 16.0, 40.0, 48.0], [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(
            order,
            vec![ImageDrawEntry {
                instance_id: p.instance.get(),
                image_id: 1,
                layer: ImageLayer::AboveText,
            }]
        );
    }

    #[test]
    fn an_explicit_size_stretches_the_crop_over_its_cells() {
        let mut p = placement(1, (0, 0), (1, 1));
        p.source_crop = Some(SourceCrop {
            x: 25,
            y: 25,
            width: 50,
            height: 50,
        });
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 100)]));
        assert_one_quad(&verts, [0.0, 0.0, 8.0, 16.0], [0.25, 0.25, 0.75, 0.75]);
    }

    #[test]
    fn a_native_size_draws_the_image_at_its_pixel_size() {
        let mut p = placement(1, (1, 1), (3, 1));
        p.size.mode = ImageSizeMode::NativePixels;
        let (verts, _) = build(&[p], &[], &images(&[image(1, 20, 10)]));
        // Not stretched to the 24x16 cells: 20x10 pixels from the origin.
        assert_one_quad(&verts, [8.0, 16.0, 28.0, 26.0], [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn a_native_size_with_a_crop_draws_the_crop_at_its_pixel_size() {
        let mut p = placement(1, (0, 0), (7, 2));
        p.size.mode = ImageSizeMode::NativePixels;
        p.source_crop = Some(SourceCrop {
            x: 10,
            y: 10,
            width: 50,
            height: 30,
        });
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 100)]));
        assert_one_quad(&verts, [0.0, 0.0, 50.0, 30.0], [0.1, 0.1, 0.6, 0.4]);
    }

    // ── one-axis sizes ─────────────────────────────────────────────────────

    #[test]
    fn explicit_rows_draw_the_image_that_tall_at_its_aspect_ratio() {
        let mut p = placement(1, (0, 0), (8, 2));
        p.size.mode = ImageSizeMode::ExplicitRows;
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 50)]));
        // 2 rows = 32 px tall; a 2:1 image is 64 px wide (8 cells), not
        // stretched to anything else.
        assert_one_quad(&verts, [0.0, 0.0, 64.0, 32.0], [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn explicit_columns_draw_the_image_that_wide_at_its_aspect_ratio() {
        let mut p = placement(1, (1, 2), (4, 1));
        p.size.mode = ImageSizeMode::ExplicitColumns;
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 50)]));
        // 4 columns = 32 px wide; a 2:1 image is 16 px tall, anchored at the
        // origin cell (column 2, row 1).
        assert_one_quad(&verts, [16.0, 16.0, 48.0, 32.0], [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn explicit_rows_use_the_aspect_ratio_of_the_crop() {
        let mut p = placement(1, (0, 0), (1, 2));
        p.size.mode = ImageSizeMode::ExplicitRows;
        p.source_crop = Some(SourceCrop {
            x: 0,
            y: 0,
            width: 20,
            height: 40,
        });
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 100)]));
        // The 20x40 crop, not the square image, sets the ratio: 32 px tall,
        // 16 px wide.
        assert_one_quad(&verts, [0.0, 0.0, 16.0, 32.0], [0.0, 0.0, 0.2, 0.4]);
    }

    #[test]
    fn explicit_columns_use_the_aspect_ratio_of_the_crop() {
        let mut p = placement(1, (0, 0), (2, 1));
        p.size.mode = ImageSizeMode::ExplicitColumns;
        p.source_crop = Some(SourceCrop {
            x: 50,
            y: 50,
            width: 50,
            height: 25,
        });
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 100)]));
        assert_one_quad(&verts, [0.0, 0.0, 16.0, 8.0], [0.5, 0.5, 1.0, 0.75]);
    }

    #[test]
    fn a_row_clip_of_explicit_rows_cuts_the_aspect_correct_quad() {
        let mut p = placement(1, (0, 0), (1, 4));
        p.size.mode = ImageSizeMode::ExplicitRows;
        p.clip = RowClip { top: 2, bottom: 0 };
        let (verts, _) = build(&[p], &[], &images(&[image(1, 8, 64)]));
        // 4 rows = 64 px tall, 8 px wide; the top two rows are cut.
        assert_one_quad(&verts, [0.0, 32.0, 8.0, 64.0], [0.0, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn a_one_axis_size_is_clipped_at_the_grid_edge() {
        let mut p = placement(1, (0, 78), (8, 2));
        p.size.mode = ImageSizeMode::ExplicitRows;
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 50)]));
        // 64 px wide from x = 624: 16 px remain inside the 640 px grid.
        assert_one_quad(&verts, [624.0, 0.0, 640.0, 32.0], [0.0, 0.0, 0.25, 1.0]);
    }

    /// A scrolled-back view of rows wider than the pane lists placements and
    /// runs past the pane's edge.
    #[test]
    fn nothing_past_the_grid_edge_is_drawn() {
        let wide = placement(1, (0, 78), (90, 2));
        let (verts, _) = build(&[wide], &[], &images(&[image(1, 8, 16)]));
        assert_eq!(quad_at(&verts, 0).0, [624.0, 0.0, 640.0, 32.0]);

        let past = placement(1, (0, 85), (4, 2));
        let past_run = run(1, (1, 90), 3, (0, 0), (3, 1));
        let (verts, draw_order) = build(&[past], &[past_run], &images(&[image(1, 24, 16)]));
        assert!(verts.is_empty() && draw_order.is_empty(), "{verts:?}");
    }

    #[test]
    fn a_one_axis_size_with_an_image_of_no_size_falls_back_to_the_cells() {
        let mut rows = placement(1, (0, 0), (2, 1));
        rows.size.mode = ImageSizeMode::ExplicitRows;
        let (verts, _) = build(&[rows], &[], &images(&[image(1, 0, 0)]));
        assert_one_quad(&verts, [0.0, 0.0, 16.0, 16.0], [0.0, 0.0, 1.0, 1.0]);

        let mut columns = placement(1, (0, 0), (2, 1));
        columns.size.mode = ImageSizeMode::ExplicitColumns;
        let (verts, _) = build(&[columns], &[], &images(&[image(1, 0, 0)]));
        assert_one_quad(&verts, [0.0, 0.0, 16.0, 16.0], [0.0, 0.0, 1.0, 1.0]);
    }

    // ── a count cut to the placement cap ───────────────────────────────────

    /// Whether `got` is `want` to a relative 1e-4 (the cap's pixel coordinates
    /// are in the hundreds of thousands, past what an absolute `EPS` can hold).
    #[track_caller]
    fn assert_rect(name: &str, got: Rect, want: [f32; 4]) {
        for (g, w) in [got.x0, got.y0, got.x1, got.y1].iter().zip(want.iter()) {
            assert!(
                (g - w).abs() <= 1e-4 * w.abs().max(1.0),
                "{name}: got {got:?}, want {want:?}"
            );
        }
    }

    fn local(p: &ResolvedPlacement, image: &InlineImage) -> Quad {
        local_quad(p, image, GRID, CellPixels::of(GRID)).expect("a quad")
    }

    /// A 1 x 10000 px image given `c = 10` on 8 x 16 cells is 80 px wide and
    /// 800 000 px tall: 50 000 rows, of which the terminal stores the cap. The
    /// quad stops at the stored rows, and what shows is the top of the image
    /// at its own scale.
    #[test]
    fn a_derived_row_count_cut_to_the_cap_clips_the_quad_at_the_stored_rows() {
        let mut p = placement(1, (0, 0), (10, MAX_PLACEMENT_EXTENT));
        p.size.mode = ImageSizeMode::ExplicitColumns;

        let quad = local(&p, &image(1, 1, 10_000));

        assert_rect("pos", quad.pos, [0.0, 0.0, 80.0, 160_000.0]);
        // 160 000 of 800 000 px: the top fifth of the image, full width.
        assert_rect("uv", quad.uv, [0.0, 0.0, 1.0, 0.2]);
    }

    /// The columns of an `ExplicitRows` placement are derived the same way: a
    /// 10000 x 1 px image given `r = 2` is 32 px tall and 320 000 px wide.
    #[test]
    fn a_derived_column_count_cut_to_the_cap_clips_the_quad_at_the_stored_columns() {
        let mut p = placement(1, (0, 0), (MAX_PLACEMENT_EXTENT, 2));
        p.size.mode = ImageSizeMode::ExplicitRows;

        let quad = local(&p, &image(1, 10_000, 1));

        assert_rect("pos", quad.pos, [0.0, 0.0, 80_000.0, 32.0]);
        assert_rect("uv", quad.uv, [0.0, 0.0, 0.25, 1.0]);
    }

    /// The Y offset moves the clipped quad down by part of a cell, into the row
    /// below the stored ones, which the damage marks count.
    #[test]
    fn a_clipped_quad_spills_into_the_row_below_by_its_y_offset() {
        let mut p = placement(1, (0, 0), (10, MAX_PLACEMENT_EXTENT));
        p.size.mode = ImageSizeMode::ExplicitColumns;
        p.subcell_offset = Some(SubCellOffset { x: 0, y: 5 });

        let quad = local(&p, &image(1, 1, 10_000));

        assert_rect("pos", quad.pos, [0.0, 5.0, 80.0, 160_005.0]);
    }

    /// A derived count that comes to exactly the cap is not cut: the whole
    /// picture is drawn.
    #[test]
    fn a_derived_count_of_exactly_the_cap_draws_the_whole_picture() {
        let mut p = placement(1, (0, 0), (20, MAX_PLACEMENT_EXTENT));
        p.size.mode = ImageSizeMode::ExplicitColumns;

        // 20 columns of 8 px: 160 px wide, 160 000 px tall for a 1 x 1000 image.
        let quad = local(&p, &image(1, 1, 1000));

        assert_rect("pos", quad.pos, [0.0, 0.0, 160.0, 160_000.0]);
        assert_rect("uv", quad.uv, [0.0, 0.0, 1.0, 1.0]);
    }

    /// Below the cap a one-axis placement draws exactly its picture: the derived
    /// count is the picture rounded up, so the stored extent never cuts it.
    #[test]
    fn a_one_axis_size_below_the_cap_is_not_cut() {
        let mut columns = placement(1, (0, 0), (1, 4));
        columns.size.mode = ImageSizeMode::ExplicitColumns;
        let quad = local(&columns, &image(1, 8, 60));
        // 8 px wide, 60 px tall: 4 rows cover it with 4 px to spare.
        assert_rect("columns pos", quad.pos, [0.0, 0.0, 8.0, 60.0]);
        assert_rect("columns uv", quad.uv, [0.0, 0.0, 1.0, 1.0]);

        let mut rows = placement(1, (0, 0), (3, 2));
        rows.size.mode = ImageSizeMode::ExplicitRows;
        let quad = local(&rows, &image(1, 20, 32));
        // 32 px tall, 20 px wide: 3 columns cover it.
        assert_rect("rows pos", quad.pos, [0.0, 0.0, 20.0, 32.0]);
        assert_rect("rows uv", quad.uv, [0.0, 0.0, 1.0, 1.0]);
    }

    /// The same through a real terminal: a 1 x 10000 px image put with `c=10`
    /// is stored as 10 x 10 000 cells, and the quad built from that placement
    /// ends at its last stored row.
    #[test]
    fn a_real_put_with_a_cut_derived_axis_agrees_with_its_quad() {
        use freminal_terminal_emulator::interface::TerminalEmulator;

        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(20, 5, 8, 16);
        // 40 000 zero bytes: 13 333 whole groups of three and one byte over.
        let payload = format!("{}AA==", "AAAA".repeat(13_333));
        let put = format!("\x1b_Ga=T,f=32,s=1,v=10000,c=10,i=1,q=2;{payload}\x1b\\");
        emu.handle_incoming_data(put.as_bytes());

        let snap = emu.build_snapshot();
        let placement = snap.image_placements()[0];
        assert_eq!(
            (placement.size.cols, placement.size.rows),
            (10, MAX_PLACEMENT_EXTENT),
            "the client's c is kept; the derived rows are cut to the cap"
        );
        assert_eq!(placement.size.mode, ImageSizeMode::ExplicitColumns);
        let image = snap.images().get(&placement.image_id).expect("the image");
        let quad = local_quad(&placement, image, GRID, CellPixels::of(GRID)).expect("a quad");

        assert_rect("pos", quad.pos, [0.0, 0.0, 80.0, 160_000.0]);
        assert_rect("uv", quad.uv, [0.0, 0.0, 1.0, 0.2]);
    }

    // ── row clip and offset ────────────────────────────────────────────────

    #[test]
    fn a_row_clip_cuts_rows_from_the_top_and_bottom() {
        let mut p = placement(1, (0, 0), (2, 4));
        p.clip = RowClip { top: 1, bottom: 1 };
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 100)]));
        // Rows 1 and 2 of 4 remain: the middle half of the image.
        assert_one_quad(&verts, [0.0, 16.0, 16.0, 48.0], [0.0, 0.25, 1.0, 0.75]);
    }

    #[test]
    fn a_row_clip_of_a_native_size_cuts_pixels_one_to_one() {
        let mut p = placement(1, (0, 0), (1, 4));
        p.size.mode = ImageSizeMode::NativePixels;
        p.clip = RowClip { top: 2, bottom: 0 };
        let (verts, _) = build(&[p], &[], &images(&[image(1, 8, 64)]));
        assert_one_quad(&verts, [0.0, 32.0, 8.0, 64.0], [0.0, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn a_placement_clipped_away_entirely_draws_nothing() {
        let mut p = placement(1, (0, 0), (1, 2));
        p.clip = RowClip { top: 1, bottom: 1 };
        let (verts, order) = build(&[p], &[], &images(&[image(1, 8, 32)]));
        assert_eq!(verts, Vec::<f32>::new());
        assert_eq!(order, Vec::<ImageDrawEntry>::new());
    }

    #[test]
    fn a_sub_cell_offset_translates_the_quad() {
        let mut p = placement(1, (0, 0), (1, 1));
        p.subcell_offset = Some(SubCellOffset { x: 3, y: 5 });
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 100)]));
        assert_one_quad(&verts, [3.0, 5.0, 11.0, 21.0], [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn a_sub_cell_offset_past_the_cell_is_kept_inside_it() {
        let mut p = placement(1, (0, 0), (1, 1));
        p.subcell_offset = Some(SubCellOffset { x: 100, y: 100 });
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 100)]));
        let (pos, _) = quad_at(&verts, 0);
        assert!((pos[0] - 7.0).abs() < EPS, "x clamps to cell width - 1");
        assert!((pos[1] - 15.0).abs() < EPS, "y clamps to cell height - 1");
    }

    // ── grid clip ──────────────────────────────────────────────────────────

    #[test]
    fn a_placement_is_clipped_at_the_right_edge_and_its_window_cut_with_it() {
        let p = placement(1, (0, 78), (4, 1));
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 100)]));
        // 4 cells = 32 px from x = 624; 16 px remain inside the 640 px grid.
        assert_one_quad(&verts, [624.0, 0.0, 640.0, 16.0], [0.0, 0.0, 0.5, 1.0]);
    }

    #[test]
    fn a_placement_is_clipped_at_the_bottom_edge_and_its_window_cut_with_it() {
        let p = placement(1, (3, 0), (1, 2));
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 100)]));
        assert_one_quad(&verts, [0.0, 48.0, 8.0, 64.0], [0.0, 0.0, 1.0, 0.5]);
    }

    #[test]
    fn a_placement_starting_above_the_window_shows_the_rows_inside_it() {
        let p = placement(1, (-2, 0), (1, 4));
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 100)]));
        // Rows 2 and 3 of the placement are on screen rows 0 and 1.
        assert_one_quad(&verts, [0.0, 0.0, 8.0, 32.0], [0.0, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn a_placement_wholly_off_the_grid_draws_nothing() {
        let above = placement(1, (-3, 0), (1, 2));
        let right = placement(1, (0, 80), (1, 1));
        let below = placement(1, (4, 0), (1, 1));
        let (verts, order) = build(&[above, right, below], &[], &images(&[image(1, 8, 16)]));
        assert_eq!(verts, Vec::<f32>::new());
        assert_eq!(order, Vec::<ImageDrawEntry>::new());
    }

    #[test]
    fn a_placement_left_of_column_zero_is_clipped() {
        let p = placement(1, (0, -1), (3, 1));
        let (verts, _) = build(&[p], &[], &images(&[image(1, 100, 100)]));
        // One of three cells is left of the grid: a third of the window is cut.
        let third = 1.0 / 3.0;
        assert_one_quad(&verts, [0.0, 0.0, 16.0, 16.0], [third, 0.0, 1.0, 1.0]);
    }

    // ── row mapping ────────────────────────────────────────────────────────

    /// The mapping of a window with the snapshot rows `fold` collapsed into one
    /// placeholder row, then `skip` rendered rows scrolled off the top.
    fn fold_mapping(fold: std::ops::RangeInclusive<i64>, skip: i64) -> impl Fn(i64) -> Option<i64> {
        move |row| {
            if fold.contains(&row) {
                return None;
            }
            let hidden = i64::try_from(fold.clone().count()).unwrap();
            let rendered = if row > *fold.end() {
                row - hidden + 1
            } else {
                row
            };
            Some(rendered - skip)
        }
    }

    #[test]
    fn an_image_below_a_fold_lands_on_the_screen_row_of_its_origin_text() {
        // Snapshot rows 2..=4 collapse into one placeholder row, so row 6 is
        // rendered row 4, not 6.
        let map = fold_mapping(2..=4, 0);
        let p = placement(1, (6, 0), (1, 1));
        let grid = CellGrid { rows: 8, ..GRID };
        let (verts, _) = build_with(&[p], &[], &images(&[image(1, 8, 16)]), 10, &map, grid);
        assert_eq!(
            map(6),
            Some(4),
            "setup: the text of row 6 is on screen row 4"
        );
        assert_one_quad(&verts, [0.0, 64.0, 8.0, 80.0], [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn an_image_with_extra_window_rows_lands_where_its_text_does() {
        // Two extra rows above the screen: snapshot row 3 is screen row 1.
        let p = placement(1, (3, 0), (1, 1));
        let grid = CellGrid { rows: 6, ..GRID };
        let (verts, _) = build_with(
            &[p],
            &[],
            &images(&[image(1, 8, 16)]),
            8,
            &|row| Some(row - 2),
            grid,
        );
        assert_one_quad(&verts, [0.0, 16.0, 8.0, 32.0], [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn an_image_scrolled_partly_off_the_top_by_extra_rows_is_clipped() {
        // Snapshot rows 0 and 1 are above the screen; the image covers rows 0..4.
        let p = placement(1, (0, 0), (1, 4));
        let grid = CellGrid { rows: 6, ..GRID };
        let (verts, _) = build_with(
            &[p],
            &[],
            &images(&[image(1, 8, 64)]),
            8,
            &|row| Some(row - 2),
            grid,
        );
        // Rows 2 and 3 of the placement are on screen rows 0 and 1.
        assert_one_quad(&verts, [0.0, 0.0, 8.0, 32.0], [0.0, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn a_fold_inside_an_image_shows_only_the_rows_above_it() {
        // The image covers snapshot rows 1..=3; rows 2..=4 are folded away.
        let map = fold_mapping(2..=4, 0);
        let p = placement(1, (1, 0), (1, 3));
        let grid = CellGrid { rows: 8, ..GRID };
        let (verts, _) = build_with(&[p], &[], &images(&[image(1, 8, 48)]), 10, &map, grid);
        // Only the first of its three rows is drawn.
        assert_one_quad(&verts, [0.0, 16.0, 8.0, 32.0], [0.0, 0.0, 1.0, 1.0 / 3.0]);
    }

    #[test]
    fn an_image_origin_hidden_by_a_fold_shows_the_rows_below_the_fold() {
        // The image covers snapshot rows 3..=5; rows 2..=4 are folded away, so
        // only row 5 (the third image row) is shown, on rendered row 3.
        let map = fold_mapping(2..=4, 0);
        let p = placement(1, (3, 0), (1, 3));
        let grid = CellGrid { rows: 8, ..GRID };
        let (verts, _) = build_with(&[p], &[], &images(&[image(1, 8, 48)]), 10, &map, grid);
        assert_one_quad(&verts, [0.0, 48.0, 8.0, 64.0], [0.0, 2.0 / 3.0, 1.0, 1.0]);
    }

    #[test]
    fn an_image_entirely_inside_a_fold_draws_nothing() {
        let map = fold_mapping(2..=4, 0);
        let p = placement(1, (3, 0), (1, 1));
        let grid = CellGrid { rows: 8, ..GRID };
        let (verts, _) = build_with(&[p], &[], &images(&[image(1, 8, 16)]), 10, &map, grid);
        assert_eq!(verts, Vec::<f32>::new());
    }

    // ── placeholder runs ───────────────────────────────────────────────────

    /// 8x8 cells so a 2x3 virtual placement is 16x24 pixels.
    const SQUARE_CELLS: CellGrid = CellGrid {
        cols: 80,
        rows: 6,
        cell_width: 8,
        cell_height: 8,
    };

    #[test]
    fn a_non_square_image_is_letterboxed_and_centred_in_its_virtual_rectangle() {
        // A 100x50 image in a 2x2 virtual placement of 8x16 cells (16x32 px):
        // scaled by 0.16 to 16x8 and centred, 12 px down.
        let r = run(1, (0, 0), 2, (0, 0), (2, 2));
        let (verts, _) = build(&[], &[r], &images(&[image(1, 100, 50)]));
        // The first tile row (y 0..16) holds the top 4 px of the fitted image's
        // band: y 12..16, which is the top half of the image.
        assert_one_quad(&verts, [0.0, 12.0, 16.0, 16.0], [0.0, 0.0, 1.0, 0.5]);
    }

    #[test]
    fn a_run_in_the_letterbox_band_draws_nothing() {
        // 100x50 in a 2x3 virtual placement of 8x16 cells (16x48 px): fitted
        // to 16x8 at y 20..28, which only the middle tile row touches.
        let top = run(1, (0, 0), 2, (0, 0), (2, 3));
        let middle = run(1, (1, 0), 2, (1, 0), (2, 3));
        let bottom = run(1, (2, 0), 2, (2, 0), (2, 3));
        let grid = CellGrid { rows: 4, ..GRID };
        let (verts, _) = build_with(
            &[],
            &[top, middle, bottom],
            &images(&[image(1, 100, 50)]),
            4,
            &Some,
            grid,
        );
        // Only the middle row's run draws: y 20..28 is its 4..12.
        assert_one_quad(&verts, [0.0, 20.0, 16.0, 28.0], [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn a_two_by_three_block_of_runs_reassembles_the_fitted_image() {
        // A square 100x100 image in a 2x3 virtual placement of 8x8 cells (16x24
        // px): fitted to 16x16 at y 4..20. Each tile row is one run of two
        // cells; together their windows tile the whole image.
        let runs = [
            run(1, (0, 0), 2, (0, 0), (2, 3)),
            run(1, (1, 0), 2, (1, 0), (2, 3)),
            run(1, (2, 0), 2, (2, 0), (2, 3)),
        ];
        let (verts, _) = build_with(
            &[],
            &runs,
            &images(&[image(1, 100, 100)]),
            6,
            &Some,
            SQUARE_CELLS,
        );
        assert_eq!(verts.len(), 3 * VERTS_PER_QUAD * IMG_VERTEX_FLOATS);

        let quads: Vec<_> = (0..3).map(|n| quad_at(&verts, n)).collect();
        let near = |a: f32, b: f32| (a - b).abs() < EPS;
        // On screen: contiguous rows 4..8, 8..16, 16..20 of the pane.
        assert!(near(quads[0].0[1], 4.0) && near(quads[0].0[3], 8.0));
        assert!(near(quads[1].0[1], 8.0) && near(quads[1].0[3], 16.0));
        assert!(near(quads[2].0[1], 16.0) && near(quads[2].0[3], 20.0));
        // In the image: 0..0.25, 0.25..0.75, 0.75..1.
        assert!(near(quads[0].1[1], 0.0) && near(quads[0].1[3], 0.25));
        assert!(near(quads[1].1[1], 0.25) && near(quads[1].1[3], 0.75));
        assert!(near(quads[2].1[1], 0.75) && near(quads[2].1[3], 1.0));
        for quad in &quads {
            assert!(near(quad.1[0], 0.0) && near(quad.1[2], 1.0), "full width");
        }
    }

    #[test]
    fn runs_side_by_side_reassemble_the_fitted_image_across_columns() {
        // Two one-cell runs of tile columns 0 and 1 of a square image in a 2x2
        // virtual placement of 8x8 cells: fitted 16x16, one cell column each.
        let left = run(1, (0, 0), 1, (0, 0), (2, 2));
        let right = run(1, (0, 1), 1, (0, 1), (2, 2));
        let (verts, _) = build_with(
            &[],
            &[left, right],
            &images(&[image(1, 50, 50)]),
            6,
            &Some,
            SQUARE_CELLS,
        );
        let (l_pos, l_uv) = quad_at(&verts, 0);
        let (r_pos, r_uv) = quad_at(&verts, 1);
        assert!((l_pos[2] - r_pos[0]).abs() < EPS, "adjacent on screen");
        assert!((l_uv[0]).abs() < EPS && (l_uv[2] - 0.5).abs() < EPS);
        assert!((r_uv[0] - 0.5).abs() < EPS && (r_uv[2] - 1.0).abs() < EPS);
        assert!(
            (l_uv[3] - 0.5).abs() < EPS,
            "the first tile row is the top half"
        );
    }

    #[test]
    fn a_run_is_placed_at_its_own_cells_and_clipped_to_the_grid() {
        // A one-cell run at row 1, column 79 of a 2x1 virtual placement of
        // square tiles, tile column 1 (the right half), so it shows the right
        // half of a 16x8 stretch of image at x 632..640.
        let r = run(1, (1, 79), 1, (0, 1), (2, 1));
        let (verts, _) = build_with(
            &[],
            &[r],
            &images(&[image(1, 100, 50)]),
            6,
            &Some,
            SQUARE_CELLS,
        );
        assert_one_quad(&verts, [632.0, 8.0, 640.0, 16.0], [0.5, 0.0, 1.0, 1.0]);

        // Past the grid's right edge nothing is left.
        let off = run(1, (1, 80), 1, (0, 1), (2, 1));
        let (verts, _) = build_with(
            &[],
            &[off],
            &images(&[image(1, 100, 50)]),
            6,
            &Some,
            SQUARE_CELLS,
        );
        assert_eq!(verts, Vec::<f32>::new());
    }

    #[test]
    fn a_run_follows_the_row_mapping_and_a_run_on_a_hidden_row_draws_nothing() {
        let map = fold_mapping(2..=4, 0);
        let on_row_6 = run(1, (6, 0), 1, (0, 0), (1, 1));
        let hidden = run(1, (3, 0), 1, (0, 0), (1, 1));
        let grid = CellGrid { rows: 8, ..GRID };
        let (verts, _) = build_with(
            &[],
            &[hidden, on_row_6],
            &images(&[image(1, 8, 16)]),
            10,
            &map,
            grid,
        );
        assert_one_quad(&verts, [0.0, 64.0, 8.0, 80.0], [0.0, 0.0, 1.0, 1.0]);
    }

    // ── order ──────────────────────────────────────────────────────────────

    fn instances(order: &[ImageDrawEntry]) -> Vec<u64> {
        order.iter().map(|e| e.instance_id).collect()
    }

    #[test]
    fn a_higher_z_is_drawn_after_a_lower_one() {
        let mut high = placement(1, (0, 0), (1, 1));
        high.z_index = 5;
        let mut low = placement(2, (0, 2), (1, 1));
        low.z_index = 1;
        let (_, order) = build(
            &[high, low],
            &[],
            &images(&[image(1, 8, 16), image(2, 8, 16)]),
        );
        assert_eq!(
            instances(&order),
            vec![low.instance.get(), high.instance.get()]
        );
    }

    #[test]
    fn equal_z_is_ordered_by_image_id_then_instance() {
        // Created (and so instanced) in this order: image 3, image 1, image 1.
        let three = placement(3, (0, 0), (1, 1));
        let one_older = placement(1, (0, 2), (1, 1));
        let one_newer = placement(1, (0, 4), (1, 1));
        let (verts, order) = build(
            &[three, one_newer, one_older],
            &[],
            &images(&[image(1, 8, 16), image(3, 8, 16)]),
        );
        assert_eq!(
            instances(&order),
            vec![
                one_older.instance.get(),
                one_newer.instance.get(),
                three.instance.get()
            ],
            "the lower image id is lower; one image's placements go by instance"
        );
        assert_eq!(
            order.iter().map(|e| e.image_id).collect::<Vec<_>>(),
            vec![1, 1, 3]
        );
        // The vertex slabs follow the draw order: the older placement of
        // image 1 sits at column 2 (x 16).
        assert!((quad_at(&verts, 0).0[0] - 16.0).abs() < EPS);
        assert!((quad_at(&verts, 1).0[0] - 32.0).abs() < EPS);
        assert!((quad_at(&verts, 2).0[0] - 0.0).abs() < EPS);
    }

    #[test]
    fn runs_are_drawn_between_the_lowest_placements_and_the_non_negative_ones() {
        let mut lowest = placement(1, (0, 0), (1, 1));
        lowest.z_index = -2;
        let mut above = placement(1, (0, 2), (1, 1));
        above.z_index = 0;
        let r = run(2, (0, 4), 1, (0, 0), (1, 1));
        let (_, order) = build(
            &[above, lowest],
            &[r],
            &images(&[image(1, 8, 16), image(2, 8, 16)]),
        );
        assert_eq!(
            instances(&order),
            vec![
                lowest.instance.get(),
                r.virtual_instance.get(),
                above.instance.get()
            ]
        );
    }

    #[test]
    fn two_placements_of_one_image_stay_two_quads() {
        let a = placement(5, (0, 0), (1, 1));
        let b = placement(5, (0, 2), (2, 1));
        let (verts, order) = build(&[a, b], &[], &images(&[image(5, 100, 100)]));
        assert_eq!(order.len(), 2);
        assert_ne!(order[0].instance_id, order[1].instance_id);
        assert!(order.iter().all(|e| e.image_id == 5));
        assert_eq!(verts.len(), 2 * VERTS_PER_QUAD * IMG_VERTEX_FLOATS);
    }

    // ── degenerate input ───────────────────────────────────────────────────

    #[test]
    fn empty_input_clears_stale_output() {
        let rows = ScreenRows {
            window_start: window_start(),
            window_rows: 4,
            screen_row_of: &Some,
        };
        let mut verts = vec![1.0; 24];
        let mut draw_order = vec![ImageDrawEntry {
            instance_id: 99,
            image_id: 99,
            layer: ImageLayer::AboveText,
        }];
        let ranges = build_image_verts(
            &ImageVertsInput {
                placements: &[],
                runs: &[],
                images: &HashMap::new(),
                rows: &rows,
                grid: GRID,
            },
            &mut verts,
            &mut draw_order,
        );
        assert_eq!(verts, Vec::<f32>::new());
        assert_eq!(draw_order, Vec::<ImageDrawEntry>::new());
        assert_eq!(ranges, ImageLayerRanges::EMPTY);
    }

    #[test]
    fn an_entry_whose_image_is_missing_is_skipped() {
        let p = placement(1, (0, 0), (1, 1));
        let r = run(2, (1, 0), 1, (0, 0), (1, 1));
        let (verts, order) = build(&[p], &[r], &images(&[image(3, 8, 16)]));
        assert_eq!(verts, Vec::<f32>::new());
        assert_eq!(order, Vec::<ImageDrawEntry>::new());
    }

    #[test]
    fn a_row_of_the_other_screen_is_not_drawn() {
        let mut p = placement(1, (0, 0), (1, 1));
        p.origin_row = RowNumber::ALTERNATE_BASE;
        let (verts, _) = build(&[p], &[], &images(&[image(1, 8, 16)]));
        assert_eq!(verts, Vec::<f32>::new());
    }

    // ── layer ranges ───────────────────────────────────────────────────────

    /// A placement of image `image_id` one cell wide at `col` of row 0, at
    /// `z`.
    fn placement_at_z(image_id: u64, col: i64, z: i32) -> ResolvedPlacement {
        let mut p = placement(image_id, (0, col), (1, 1));
        p.z_index = z;
        p.layer = ImageLayer::from_z(z);
        p
    }

    /// The draw order and its layer ranges for `placements` and `runs`, all
    /// of image 1 (or the run's image).
    fn build_ranges(
        placements: &[ResolvedPlacement],
        runs: &[PlaceholderRun],
    ) -> (Vec<ImageDrawEntry>, ImageLayerRanges) {
        let images = images(&[image(1, 8, 16), image(2, 8, 16)]);
        let screen_row_of: &dyn Fn(i64) -> Option<i64> = &Some;
        let rows = ScreenRows {
            window_start: window_start(),
            window_rows: 4,
            screen_row_of,
        };
        let mut verts = Vec::new();
        let mut order = Vec::new();
        let ranges = build_image_verts(
            &ImageVertsInput {
                placements,
                runs,
                images: &images,
                rows: &rows,
                grid: GRID,
            },
            &mut verts,
            &mut order,
        );
        (order, ranges)
    }

    #[test]
    fn no_entries_leave_every_layer_range_empty() {
        let (order, ranges) = build_ranges(&[], &[]);
        assert_eq!(order.len(), 0);
        assert_eq!(ranges, ImageLayerRanges::EMPTY);
    }

    #[test]
    fn the_layers_partition_a_mixed_draw_order_at_their_z_boundaries() {
        let placements = [
            placement_at_z(1, 0, i32::MAX),
            placement_at_z(1, 1, 0),
            placement_at_z(1, 2, -1),
            placement_at_z(1, 3, -1_073_741_824),
            placement_at_z(1, 4, -1_073_741_825),
            placement_at_z(1, 5, i32::MIN),
        ];
        let (order, ranges) = build_ranges(&placements, &[]);
        assert_eq!(
            ranges.below_background,
            0..2,
            "i32::MIN and the one below the threshold"
        );
        assert_eq!(ranges.below_text, 2..4, "the threshold itself and -1");
        assert_eq!(ranges.above_text, 4..6, "0 and i32::MAX");
        let layers: Vec<ImageLayer> = order.iter().map(|e| e.layer).collect();
        assert_eq!(
            layers,
            vec![
                ImageLayer::BelowBackground,
                ImageLayer::BelowBackground,
                ImageLayer::BelowText,
                ImageLayer::BelowText,
                ImageLayer::AboveText,
                ImageLayer::AboveText,
            ]
        );
    }

    #[test]
    fn an_empty_layer_is_an_empty_range_between_its_neighbours() {
        let placements = [
            placement_at_z(1, 0, -2_000_000_000),
            placement_at_z(1, 1, 3),
        ];
        let (_, ranges) = build_ranges(&placements, &[]);
        assert_eq!(ranges.below_background, 0..1);
        assert_eq!(ranges.below_text, 1..1);
        assert_eq!(ranges.above_text, 1..2);
    }

    #[test]
    fn placeholder_runs_are_in_the_layer_under_text() {
        let placements = [placement_at_z(1, 0, -5), placement_at_z(1, 1, 0)];
        let runs = [run(2, (1, 0), 3, (0, 0), (3, 1))];
        let (order, ranges) = build_ranges(&placements, &runs);
        assert_eq!(ranges.below_background, 0..0);
        assert_eq!(ranges.below_text, 0..2, "the z = -5 placement and the run");
        assert_eq!(ranges.above_text, 2..3);
        assert_eq!(order[1].layer, ImageLayer::BelowText);
        assert_eq!(
            order[1].image_id, 2,
            "the run, at z = -1, sorts after z = -5"
        );
    }

    #[test]
    fn a_run_follows_a_below_background_placement_in_the_layer_under_text() {
        let placements = [placement_at_z(1, 0, i32::MIN)];
        let runs = [run(2, (1, 0), 1, (0, 0), (1, 1))];
        let (_, ranges) = build_ranges(&placements, &runs);
        assert_eq!(ranges.below_background, 0..1);
        assert_eq!(ranges.below_text, 1..2);
        assert_eq!(ranges.above_text, 2..2);
    }

    #[test]
    fn of_sorted_counts_each_layer_of_a_sorted_order() {
        let entry = |layer| ImageDrawEntry {
            instance_id: 0,
            image_id: 0,
            layer,
        };
        let order = [
            entry(ImageLayer::BelowText),
            entry(ImageLayer::BelowText),
            entry(ImageLayer::BelowText),
            entry(ImageLayer::AboveText),
        ];
        let ranges = ImageLayerRanges::of_sorted(&order);
        assert_eq!(ranges.below_background, 0..0);
        assert_eq!(ranges.below_text, 0..3);
        assert_eq!(ranges.above_text, 3..4);
    }
}
