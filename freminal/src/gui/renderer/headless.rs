// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Headless GL driver for the recording harness.
//!
//! This module drives [`TerminalRenderer`] directly, **below** the GUI event
//! layer. It does not reproduce `App::update`, event triage, damage
//! decisions (`gui/frame_damage.rs`), or pointer handling
//! (`gui/pointer_motion.rs`). Its numbers are therefore **per-frame GL cost
//! given that a frame is drawn** — they say nothing about *how often* a
//! frame is drawn, which for event-driven workloads is the dominant term.
//!
//! Pointer motion is the case where this distinction matters most, and it
//! is worth being precise about what this module does *not* do: it never
//! executes the pointer-event path and measures no CPU time. It records GL
//! calls after a frame has already been selected for drawing. The cost of
//! the pointer decision itself is measured separately by
//! `freminal/benches/pane_resolution_bench.rs`.
//!
//! What makes pointer motion a worst case in practice is the **rate** at
//! which compositors deliver events — macOS delivers motion even to
//! unfocused windows, and Wayland is comparably chatty — multiplied by
//! whether each event causes a repaint. This module can price the repaint.
//! It cannot supply the rate, and nothing here should be fused with a rate
//! into a single CPU figure.
//!
//! One might expect the driver to construct `RenderState`. It cannot: `RenderState`'s fields are `pub(super)` within
//! `gui::terminal`, unreachable from here, and it exposes no accessor for
//! its `TerminalRenderer`/`GlyphAtlas`. This module constructs
//! [`TerminalRenderer`] and [`GlyphAtlas`] directly instead — the same thing
//! `freminal/benches/render_loop_bench.rs` already does headlessly.

use std::collections::HashMap;

use conv2::{ConvUtil, ValueFrom};

use super::gl_facade::Gl;
use super::gl_facade::recording::GlCall;
use super::gpu::{
    CursorOnlyDrawInputs, FrameDrawInputs, PaneBackground, SceneImages, TerminalRenderer,
};
use super::image_geometry::{
    CellGrid, ImageDrawEntry, ImageLayerRanges, ImageVertsInput, ScreenRows, build_image_verts,
};
use super::image_palette::ImagePalette;
use super::toast_pass::{ToastQuad, ToastRenderer};
use super::toast_text_pass::{ToastTextRenderer, ToastTextRun};
use super::vertex::{
    BackgroundBuild, BackgroundFrame, CursorBlinkPhase, CursorDrawParams, ExtraCursorDraw,
    FgRenderOptions, ListedBackgrounds, build_background_instances_listed, build_cursor_verts_only,
    build_foreground_instances,
};
use crate::gui::atlas::GlyphAtlas;
use crate::gui::colors::cursor_f;
use crate::gui::font_manager::FontManager;
use crate::gui::ligature_shaping::LigatureShaping;
use crate::gui::renderer::extra_cursor_look::{
    ExtraCursorCellLook, ExtraCursorCover, extra_cursor_cell_look,
};
use crate::gui::renderer::{ExtraCursorTextOverrides, ExtraCursorTextRun, cell_effective_fg};
use crate::gui::shaping::{ShapedLine, ShapingCache, VisibleContent, VisibleRowKeys};
use crate::gui::terminal::cursor_appearance::CursorAppearance;
use freminal_common::buffer_states::buffer_type::BufferType;
use freminal_common::buffer_states::cluster_table::ClusterTableView;
use freminal_common::buffer_states::cursor::{ReverseVideo, StateColors};
use freminal_common::buffer_states::fonts::{FontDecorationFlags, FontDecorations};
use freminal_common::buffer_states::format_tag::FormatTag;
use freminal_common::buffer_states::modes::decscnm::ScreenInversion;
use freminal_common::buffer_states::multi_cursor::{ExtraCursors, ResolvedExtraCursorColor};
use freminal_common::buffer_states::multicell_span::MulticellSpan;
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_common::buffer_states::tchar::TChar;
use freminal_common::buffer_states::text_sizing::{ExplicitWidth, TextScale, TextSizing};
use freminal_common::colors::TransparentBackgroundColors;
use freminal_common::colors::{ColorPalette, DynamicColorOverrides, ResolvedColors, TerminalColor};
use freminal_common::config::BackgroundImageMode;
use freminal_common::cursor::CursorVisualStyle;
use freminal_common::themes::CATPPUCCIN_MOCHA;
use freminal_terminal_emulator::{
    AnimationControl, ImageLayer, ImagePixelFormat, ImageSizeMode, ImageUsageHint, InlineImage,
    PlacementInstance, PlacementSize, PlacementsGeneration, ResolvedPlacement, RowClip,
    io::SelectionShape,
};
use std::sync::Arc;

/// Deterministic cell content for a synthetic grid, plus a single
/// full-span format tag.
///
/// The content is generated from the cell coordinates, never randomly, so
/// that a given [`SyntheticFrame`] produces a byte-identical call log on
/// every run. That reproducibility is what makes the exact-count
/// workload assertions possible at all — a randomised grid would force the
/// assertions down to ranges, and a range wide enough to be stable is
/// usually wide enough to miss the regression it was meant to catch.
///
/// The explicit (non-default) background colour of the cell a frame marks
/// with [`SyntheticFrame::with_explicit_background_cell`].
pub const EXPLICIT_BACKGROUND: TerminalColor = TerminalColor::Blue;

/// Shape the frame's synthetic grid through `shaping`, unkeyed and with
/// ligatures off, one entry per row.
fn shape_synthetic_grid(
    shaping: &mut ShapingCache,
    font_manager: &mut FontManager,
    frame: &SyntheticFrame,
    cell_width: f32,
) -> Vec<Arc<ShapedLine>> {
    let (mut chars, mut widths, mut tags) = synthetic_grid(
        frame.cols,
        frame.rows,
        frame.reversed_cell,
        frame.explicit_background_cell,
    );
    if frame.glyph_pattern == GlyphPattern::OnePerRow {
        apply_one_glyph_per_row(&mut chars, frame.cols);
    }
    if let Some((col, row)) = frame.faint_cell
        && col < frame.cols
        && row < frame.rows
    {
        let mut faint = FontDecorationFlags::empty();
        faint.insert(FontDecorations::Faint);
        decorate_range(&mut tags, row * (frame.cols + 1) + col, 1, faint);
    }
    if let Some(run) = frame.decorated_run
        && run.row < frame.rows
        && run.col < frame.cols
    {
        let len = run.len.min(frame.cols - run.col);
        decorate_range(
            &mut tags,
            run.row * (frame.cols + 1) + run.col,
            len,
            run.decorations,
        );
    }
    let spans = frame
        .double_block
        .map(|(at, text)| place_double_block(&mut chars, &mut widths, &mut tags, frame, at, text))
        .unwrap_or_default();
    shaping.shape_visible(
        &VisibleContent {
            chars: &chars,
            widths: &widths,
            tags: &tags,
            clusters: &ClusterTableView::default(),
            term_width: frame.cols,
            line_widths: &[],
            // No epochs, so every line is hashed; the block slices are
            // addressed by row from the first row.
            row_keys: VisibleRowKeys::none().with_multicells(&spans),
        },
        font_manager,
        cell_width,
        LigatureShaping::Disabled,
    )
}

/// Give `len` entries from `index` the decoration set `decorations`, keeping
/// their colours: every tag overlapping the range is split so only the
/// entries inside it carry the decorations (replacing, not merging with, what
/// the tag had).
fn decorate_range(
    tags: &mut Vec<FormatTag>,
    index: usize,
    len: usize,
    decorations: FontDecorationFlags,
) {
    let end = index + len;
    let mut out = Vec::with_capacity(tags.len() + 2);
    for whole in tags.drain(..) {
        let pieces = [
            (
                whole.start,
                whole.end.min(index),
                whole.attributes.decorations(),
            ),
            (whole.start.max(index), whole.end.min(end), decorations),
            (
                whole.start.max(end),
                whole.end,
                whole.attributes.decorations(),
            ),
        ];
        for (start, stop, font_decorations) in
            pieces.into_iter().filter(|(start, stop, _)| start < stop)
        {
            let mut piece = FormatTag {
                start,
                end: stop,
                ..whole.clone()
            };
            piece.attributes.set_decorations(font_decorations);
            out.push(piece);
        }
    }
    *tags = out;
}

/// Fill every row of the grid with one letter, a different one per row (the
/// alphabet cycling every 26 rows), so a row's glyph is shared by no other row.
fn apply_one_glyph_per_row(chars: &mut [TChar], cols: usize) {
    for (row, line) in chars.chunks_mut(cols + 1).enumerate() {
        let letter = b'a' + u8::try_from(row % 26).unwrap_or(0);
        for ch in line.iter_mut().filter(|ch| matches!(ch, TChar::Ascii(_))) {
            *ch = TChar::Ascii(letter);
        }
    }
}

/// Turn the two-by-two cells at `(col, row)` into one double-size block of
/// `text`: the top row's two cells become one entry of two columns holding it, the
/// lower row's a blank one, and each carries its slice of the block. Returns
/// the slices. The cells' own formats are replaced by a plain tag on the block's
/// entries; every other tag is kept, moved to where its cells now are.
fn place_double_block(
    chars: &mut Vec<TChar>,
    widths: &mut Vec<u8>,
    tags: &mut Vec<FormatTag>,
    frame: &SyntheticFrame,
    (col, row): (u16, u16),
    text: DoubleBlockText,
) -> Vec<MulticellSpan> {
    let text = match text {
        DoubleBlockText::X => TChar::Ascii(b'X'),
        DoubleBlockText::Blank => TChar::Space,
    };
    let (col, row) = (usize::from(col), usize::from(row));
    if col + 2 > frame.cols || row + 2 > frame.rows {
        return Vec::new();
    }
    let stride = frame.cols + 1;
    // The lower row first, so the top row's offset is still where it was.
    for (r, ch) in [(row + 1, TChar::Space), (row, text)] {
        let at = r * stride + col;
        chars.splice(at..at + 2, [ch]);
        widths.splice(at..at + 2, [2]);
    }
    // Each row lost the entry after its block's: where each block entry now is.
    let block_entries = [row * stride + col, (row + 1) * stride + col - 1];
    let removed = [row * stride + col + 1, (row + 1) * stride + col + 1];
    *tags = rebase_tags(tags, &removed, &block_entries);
    let sizing = TextSizing {
        scale: TextScale::clamped(2),
        width: ExplicitWidth::clamped(1),
        ..TextSizing::default()
    };
    [0u8, 1]
        .into_iter()
        .map(|dy| MulticellSpan {
            row: RowNumber::new(u64::try_from(row).unwrap_or(0) + u64::from(dy)),
            col,
            columns: 2,
            dy,
            sizing,
            text,
        })
        .collect()
}

/// The tags of a grid from which the entries at `removed` (indices in the old
/// grid) were taken out and the `block_entries` (indices in the new one)
/// added: every tag keeps what it formatted, moved to where that now is, and
/// the block entries alone get the plain format.
fn rebase_tags(old: &[FormatTag], removed: &[usize], block_entries: &[usize]) -> Vec<FormatTag> {
    let moved = |index: usize| index - removed.iter().filter(|&&gone| gone < index).count();
    let mut tags: Vec<FormatTag> = Vec::new();
    for tag in old {
        let (mut start, end) = (moved(tag.start), moved(tag.end));
        // What the tag covers, less the block entries.
        while start < end {
            if block_entries.contains(&start) {
                start += 1;
                continue;
            }
            let stop = (start..end)
                .find(|index| block_entries.contains(index))
                .unwrap_or(end);
            tags.push(FormatTag {
                start,
                end: stop,
                ..tag.clone()
            });
            start = stop;
        }
    }
    for &entry in block_entries {
        tags.push(FormatTag {
            start: entry,
            end: entry + 1,
            colors: StateColors::default().with_reverse_video(ReverseVideo::Off),
            ..FormatTag::default()
        });
    }
    tags.sort_by_key(|tag| tag.start);
    tags
}

/// `reversed_cell` is the `(col, row)` of one cell drawn with SGR 7
/// (reverse video) and `explicit_background_cell` of one cell drawn with the
/// explicit background [`EXPLICIT_BACKGROUND`]; every other cell has the
/// default format. They let a pixel test place a double-reversal cell (SGR 7
/// under DECSCNM) or an explicit-background cell in a known position.
fn synthetic_grid(
    cols: usize,
    rows: usize,
    reversed_cell: Option<(usize, usize)>,
    explicit_background_cell: Option<(usize, usize)>,
) -> (Vec<TChar>, Vec<u8>, Vec<FormatTag>) {
    let mut chars = Vec::with_capacity(rows * (cols + 1));
    // The column span of each entry: one column per ASCII cell, none for the
    // row separator.
    let mut widths = Vec::with_capacity(rows * (cols + 1));
    for row in 0..rows {
        for col in 0..cols {
            let offset = u8::try_from((col + row) % 26).unwrap_or(0);
            chars.push(TChar::Ascii(b'a' + offset));
            widths.push(1);
        }
        chars.push(TChar::NewLine);
        widths.push(0);
    }
    let total = chars.len();
    let span = |start: usize, end: usize, colors: StateColors| FormatTag {
        start,
        end,
        colors,
        ..FormatTag::default()
    };
    let plain = StateColors::default().with_reverse_video(ReverseVideo::Off);

    let position =
        |(col, row): (usize, usize)| (col < cols && row < rows).then_some(row * (cols + 1) + col);
    let reversed_at = reversed_cell.and_then(position);
    let explicit_at = explicit_background_cell.and_then(position);
    let mut marked: Vec<usize> = reversed_at.into_iter().chain(explicit_at).collect();
    marked.sort_unstable();
    marked.dedup();

    let mut tags = Vec::new();
    let mut next = 0;
    for at in marked {
        // A cell marked both ways carries both: SGR 7 over an explicit
        // background.
        let mut colors = plain;
        if reversed_at == Some(at) {
            colors = colors.with_reverse_video(ReverseVideo::On);
        }
        if explicit_at == Some(at) {
            colors = colors.with_background_color(EXPLICIT_BACKGROUND);
        }
        if next < at {
            tags.push(span(next, at, plain));
        }
        tags.push(span(at, at + 1, colors));
        next = at + 1;
    }
    if next < total {
        tags.push(span(next, total, plain));
    }
    (chars, widths, tags)
}

/// The colours every synthetic frame resolves against: the Mocha theme with
/// no palette or dynamic overrides.
fn synthetic_colors() -> ResolvedColors {
    ResolvedColors::resolve(
        &CATPPUCCIN_MOCHA,
        &ColorPalette::default(),
        &DynamicColorOverrides::default(),
    )
}

/// The cursor draw parameters for a synthetic frame in the theme's cursor
/// color: a steady solid block, a steady hollow block (an unfocused pane), or
/// nothing when the frame hides it.
///
/// The position is the frame's [`SyntheticFrame::cursor_position_centicells`]
/// (the cell origin by default). Public so a pixel test can derive the quad
/// the renderer really draws from the very parameters the renderer draws
/// with, rather than from a copy of them.
#[must_use]
pub fn synthetic_cursor(frame: &SyntheticFrame) -> CursorDrawParams {
    let appearance = match frame.cursor {
        CursorPresence::Shown => CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
        CursorPresence::Hollow => CursorAppearance::Hollow,
        CursorPresence::Hidden => CursorAppearance::Hidden,
    };
    let (col_centi, row_centi) = frame.cursor_position_centicells;
    CursorDrawParams {
        appearance,
        col: f32::from(col_centi) / 100.0,
        row: f32::from(row_centi) / 100.0,
        color: cursor_f(
            &CATPPUCCIN_MOCHA,
            freminal_common::colors::ColorSetting::Default,
        ),
        x_scale: 1.0,
        blink_on: CursorBlinkPhase::On,
        block: None,
        extras: frame
            .extra_runs
            .iter()
            .flatten()
            .map(|run| ExtraCursorDraw {
                appearance: CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
                row: f32::from(run.row),
                col: f32::from(run.col),
                cells: usize::from(run.cells),
                color: synthetic_extra_look(frame).quad,
                x_scale: 1.0,
                blink_on: CursorBlinkPhase::On,
            })
            .collect(),
    }
}

/// What a frame's extra cursors look like: the production colour table over
/// the frame's shared pair, for a steady solid block on a cell of default
/// colours (the synthetic grid's own cells).
///
/// Going through the same function a real frame uses is what lets the pixel
/// harness check the colour table's result on screen rather than a copy of it.
fn synthetic_extra_look(frame: &SyntheticFrame) -> ExtraCursorCellLook {
    let (text, cursor) = frame.extra_colors;
    let colors = synthetic_colors();
    extra_cursor_cell_look(
        &ExtraCursors {
            runs: Box::new([]),
            text,
            cursor,
        },
        ExtraCursorCover::of(&CursorAppearance::Solid(
            CursorVisualStyle::BlockCursorSteady,
        )),
        cursor_f(
            &CATPPUCCIN_MOCHA,
            freminal_common::colors::ColorSetting::Default,
        ),
        || {
            cell_effective_fg(
                &StateColors::default(),
                FontDecorationFlags::empty(),
                frame.screen_inversion,
                &colors,
            )
        },
    )
}

/// The text the frame's extra cursors recolour, by screen row.
fn synthetic_extra_text(frame: &SyntheticFrame) -> ExtraCursorTextOverrides {
    let Some(color) = synthetic_extra_look(frame).text else {
        return ExtraCursorTextOverrides::default();
    };
    ExtraCursorTextOverrides::new(
        frame
            .extra_runs
            .iter()
            .flatten()
            .map(|run| ExtraCursorTextRun {
                row: usize::from(run.row),
                left: usize::from(run.col),
                right: usize::from(run.col)
                    .saturating_add(usize::from(run.cells).saturating_sub(1)),
                color,
            })
            .collect(),
    )
}

/// What a synthetic double-size block holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoubleBlockText {
    /// An `X`.
    X,
    /// No text.
    Blank,
}

/// Which letters a synthetic frame's grid is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphPattern {
    /// The alphabet shifted by one letter per row: every row holds nearly the
    /// same glyphs.
    Shifted,
    /// One letter per row, a different one on every row: a row's glyph is
    /// shared by no other row, so an atlas without room for all of them
    /// leaves out whole rows, not parts of every row.
    OnePerRow,
}

/// Whether the synthetic frame includes a visible cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorPresence {
    /// The cursor is drawn as a solid steady block (the focused pane).
    Shown,
    /// The cursor is drawn as a steady hollow block (a non-focused pane).
    Hollow,
    /// The cursor is not drawn.
    Hidden,
}

/// Whether the synthetic frame includes a toast overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastPresence {
    /// A toast is present and drawn on top of the terminal content.
    Present,
    /// No toast is drawn.
    Absent,
}

/// The row number of the grid's first row in a synthetic frame: far enough
/// from row 0 that a placement can start above the grid.
const GRID_FIRST_ROW: u64 = 1_000_000;

/// How many images one [`SyntheticFrame`] can carry.
pub const MAX_SYNTHETIC_IMAGES: usize = 6;

/// A solid-colour image placed over a rectangle of cells of a synthetic
/// frame, drawn through the real image path (placement, geometry, texture
/// upload and layered pass).
///
/// Every pixel the image covers reads back as exactly [`Self::rgba`] when it
/// is opaque. [`Self::stretched`] is a single pixel stretched over its cells;
/// a native-size image has a real pixel size and is drawn at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntheticImage {
    /// The placement's `z`; it decides the layer
    /// ([`ImageLayer::from_z`]) and the order within it.
    pub z_index: i32,
    /// `(col, row)` of the top-left cell.
    pub origin: (usize, usize),
    /// `(cols, rows)` the image covers: the placement's stored footprint.
    pub span: (u32, u32),
    /// The image's colour, straight (non-premultiplied) RGBA.
    pub rgba: [u8; 4],
    /// The image's pixel size `(width, height)`.
    pub source_px: (u32, u32),
    /// How the image fills its span.
    pub mode: ImageSizeMode,
    /// How many rows of the placement lie above the first row of the grid: its
    /// origin row is that many rows before [`Self::origin`]'s row, in the
    /// scrollback, as an image taller than the screen has after it scrolled.
    pub rows_above_grid: u32,
}

impl SyntheticImage {
    /// A single pixel stretched over `span` cells.
    #[must_use]
    pub const fn stretched(
        z_index: i32,
        origin: (usize, usize),
        span: (u32, u32),
        rgba: [u8; 4],
    ) -> Self {
        Self {
            z_index,
            origin,
            span,
            rgba,
            source_px: (1, 1),
            mode: ImageSizeMode::ExplicitCells,
            rows_above_grid: 0,
        }
    }

    /// The image's pixels: [`Self::rgba`] repeated over `source_px`, held to
    /// at least one pixel.
    fn pixel_data(&self) -> Vec<u8> {
        let pixels = usize::value_from(self.source_px.0.max(1))
            .unwrap_or(1)
            .saturating_mul(usize::value_from(self.source_px.1.max(1)).unwrap_or(1));
        self.rgba.repeat(pixels)
    }
}

/// How many extra-cursor runs one [`SyntheticFrame`] can carry.
pub const MAX_SYNTHETIC_EXTRA_RUNS: usize = 4;

/// A horizontal run of extra cursors on a synthetic frame, drawn as steady
/// solid blocks in the main cursor's colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntheticExtraRun {
    /// Column of the run's first cell.
    pub col: u16,
    /// Row of the run.
    pub row: u16,
    /// Number of cells in the run (at least one).
    pub cells: u16,
}

/// A description of one synthetic frame to drive through the headless
/// renderer.
///
/// Carries only the inputs that affect what gets drawn; it holds no cell
/// content itself (that is constructed by part B).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntheticFrame {
    /// Number of terminal columns to render.
    pub cols: usize,
    /// Number of terminal rows to render.
    pub rows: usize,
    /// Whether this frame draws a cursor.
    pub cursor: CursorPresence,
    /// Whether this frame draws a toast overlay.
    pub toast: ToastPresence,
    /// The OSC 11 pane base fill as 8-bit `[r, g, b]`, or
    /// `None` for no override (the theme's background, no fill drawn).
    pub base_fill: Option<[u8; 3]>,
    /// Extra pixels `(right, bottom)` added to the viewport beyond the cell
    /// grid, modelling the sub-cell remainder a real pane's `terminal_rect`
    /// has to the right of and below its last cell. Defaults to `(0, 0)`.
    pub remainder_px: (u32, u32),
    /// Whether the screen is in reverse video (DECSCNM). When
    /// [`ScreenInversion::Reversed`] the pane's base fill is the resolved
    /// foreground, derived exactly as a real pane derives it; the explicit
    /// [`Self::base_fill`] override is ignored.
    pub screen_inversion: ScreenInversion,
    /// `(col, row)` of one cell drawn with SGR 7, or `None` for none.
    pub reversed_cell: Option<(usize, usize)>,
    /// `(col, row)` of one cell drawn with the explicit background
    /// [`EXPLICIT_BACKGROUND`], or `None` for none.
    pub explicit_background_cell: Option<(usize, usize)>,
    /// The pane's background opacity as a percentage (`100` is opaque), the
    /// `background_opacity` config value scaled by 100 so the frame stays
    /// `Eq`. Defaults to `100`.
    pub opacity_percent: u8,
    /// The cursor's `(col, row)` visual position in hundredths of a cell,
    /// so a frame can place it at a fractional, trail-animated position
    /// while staying `Eq`. Defaults to `(0, 0)`, the cell origin.
    pub cursor_position_centicells: (u16, u16),
    /// The images placed over the grid, in the order they were added. Image
    /// `n` (counting from zero) has image id `n + 1`.
    pub images: [Option<SyntheticImage>; MAX_SYNTHETIC_IMAGES],
    /// The extra-cursor runs drawn after the main cursor, in the order they
    /// were added.
    pub extra_runs: [Option<SyntheticExtraRun>; MAX_SYNTHETIC_EXTRA_RUNS],
    /// The `(col, row)` of a double-size block covering two columns by two
    /// rows, if any, and what it holds. It replaces the grid's own cells
    /// there, and the grid's reversed and explicit-background marks do not
    /// combine with it.
    pub double_block: Option<((u16, u16), DoubleBlockText)>,
    /// The extra cursors' shared colour pair, `(text, cursor)` (the protocol's
    /// `30` and `40`). Defaults to both unset: the main cursor's colours.
    pub extra_colors: (ResolvedExtraCursorColor, ResolvedExtraCursorColor),
    /// Which letters the grid is made of. Defaults to
    /// [`GlyphPattern::Shifted`].
    pub glyph_pattern: GlyphPattern,
    /// The backgrounds a program listed as transparent. Defaults to none.
    pub transparent_colors: TransparentBackgroundColors,
    /// `(col, row)` of one cell drawn faint (SGR 2), or `None` for none.
    pub faint_cell: Option<(usize, usize)>,
    /// A run of cells drawn with a decoration set, or `None` for none.
    pub decorated_run: Option<DecoratedRun>,
}

/// A run of `len` cells starting at `(col, row)` on one row, all drawn with
/// `decorations` (and otherwise the default format).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecoratedRun {
    /// Column of the run's first cell.
    pub col: usize,
    /// Row of the run.
    pub row: usize,
    /// Number of cells in the run; clipped to the row's end.
    pub len: usize,
    /// The decorations every cell of the run carries.
    pub decorations: FontDecorationFlags,
}

impl SyntheticFrame {
    /// Draw the cell at `(col, row)` faint (SGR 2).
    #[must_use]
    pub const fn with_faint_cell(self, col: usize, row: usize) -> Self {
        Self {
            faint_cell: Some((col, row)),
            ..self
        }
    }

    /// Draw `len` cells from `(col, row)` with `decorations`.
    #[must_use]
    pub const fn with_decorated_run(
        self,
        col: usize,
        row: usize,
        len: usize,
        decorations: FontDecorationFlags,
    ) -> Self {
        Self {
            decorated_run: Some(DecoratedRun {
                col,
                row,
                len,
                decorations,
            }),
            ..self
        }
    }

    /// List the backgrounds drawn with their own opacity.
    #[must_use]
    pub const fn with_transparent_colors(
        self,
        transparent_colors: TransparentBackgroundColors,
    ) -> Self {
        Self {
            transparent_colors,
            ..self
        }
    }

    /// Make the grid of the given letter pattern.
    #[must_use]
    pub const fn with_glyph_pattern(self, glyph_pattern: GlyphPattern) -> Self {
        Self {
            glyph_pattern,
            ..self
        }
    }

    /// Construct a frame of the given size with a visible cursor and no
    /// toast.
    #[must_use]
    pub const fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            cursor: CursorPresence::Shown,
            toast: ToastPresence::Absent,
            base_fill: None,
            remainder_px: (0, 0),
            screen_inversion: ScreenInversion::Normal,
            reversed_cell: None,
            explicit_background_cell: None,
            opacity_percent: 100,
            cursor_position_centicells: (0, 0),
            images: [None; MAX_SYNTHETIC_IMAGES],
            extra_runs: [None; MAX_SYNTHETIC_EXTRA_RUNS],
            double_block: None,
            extra_colors: (
                ResolvedExtraCursorColor::Unset,
                ResolvedExtraCursorColor::Unset,
            ),
            glyph_pattern: GlyphPattern::Shifted,
            transparent_colors: TransparentBackgroundColors::empty(),
            faint_cell: None,
            decorated_run: None,
        }
    }

    /// Draw a double-size `X` over the two-by-two cells at `(col, row)`.
    #[must_use]
    pub const fn with_double_block(self, col: u16, row: u16) -> Self {
        Self {
            double_block: Some(((col, row), DoubleBlockText::X)),
            ..self
        }
    }

    /// Replace the two-by-two cells at `(col, row)` with a double-size block
    /// of no text: the same cells are taken out of the grid as
    /// [`Self::with_double_block`] takes, and nothing is drawn in them.
    #[must_use]
    pub const fn with_blank_double_block(self, col: u16, row: u16) -> Self {
        Self {
            double_block: Some(((col, row), DoubleBlockText::Blank)),
            ..self
        }
    }

    /// Set the extra cursors' shared colour pair.
    #[must_use]
    pub const fn with_extra_colors(
        self,
        text: ResolvedExtraCursorColor,
        cursor: ResolvedExtraCursorColor,
    ) -> Self {
        Self {
            extra_colors: (text, cursor),
            ..self
        }
    }

    /// Add a run of `cells` extra cursors starting at `(col, row)`. Ignored
    /// when the frame already carries [`MAX_SYNTHETIC_EXTRA_RUNS`] runs.
    #[must_use]
    pub fn with_extra_run(mut self, col: u16, row: u16, cells: u16) -> Self {
        if let Some(slot) = self.extra_runs.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(SyntheticExtraRun { col, row, cells });
        }
        self
    }

    /// Place a solid-colour image over the grid. Ignored when the frame
    /// already carries [`MAX_SYNTHETIC_IMAGES`] images.
    #[must_use]
    pub fn with_image(mut self, image: SyntheticImage) -> Self {
        if let Some(slot) = self.images.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(image);
        }
        self
    }

    /// Place the cursor at `(col, row)`, each in hundredths of a cell
    /// (`250` is two and a half cells).
    #[must_use]
    pub const fn with_cursor_at_centicells(self, col: u16, row: u16) -> Self {
        Self {
            cursor_position_centicells: (col, row),
            ..self
        }
    }

    /// Override the cursor presence.
    #[must_use]
    pub const fn with_cursor(self, cursor: CursorPresence) -> Self {
        Self { cursor, ..self }
    }

    /// Override the toast presence.
    #[must_use]
    pub const fn with_toast(self, toast: ToastPresence) -> Self {
        Self { toast, ..self }
    }

    /// Override the pane base fill (the OSC 11 default-background override).
    #[must_use]
    pub const fn with_base_fill(self, base_fill: Option<[u8; 3]>) -> Self {
        Self { base_fill, ..self }
    }

    /// Add a sub-cell remainder strip `(right, bottom)` px to the viewport.
    #[must_use]
    pub const fn with_remainder(self, remainder_px: (u32, u32)) -> Self {
        Self {
            remainder_px,
            ..self
        }
    }

    /// Set DECSCNM (whole-screen reverse video).
    #[must_use]
    pub const fn with_screen_inversion(self, screen_inversion: ScreenInversion) -> Self {
        Self {
            screen_inversion,
            ..self
        }
    }

    /// Draw the cell at `(col, row)` with SGR 7 (reverse video).
    #[must_use]
    pub const fn with_reversed_cell(self, col: usize, row: usize) -> Self {
        Self {
            reversed_cell: Some((col, row)),
            ..self
        }
    }

    /// Draw the cell at `(col, row)` with the explicit background
    /// [`EXPLICIT_BACKGROUND`].
    #[must_use]
    pub const fn with_explicit_background_cell(self, col: usize, row: usize) -> Self {
        Self {
            explicit_background_cell: Some((col, row)),
            ..self
        }
    }

    /// Set the pane's background opacity, as a percentage (`100` is opaque).
    #[must_use]
    pub const fn with_opacity_percent(self, opacity_percent: u8) -> Self {
        Self {
            opacity_percent,
            ..self
        }
    }

    /// The [`PaneBackground`] this frame draws with. Under
    /// DECSCNM the base fill is derived as a real pane derives it
    /// ([`PaneBackground::base_fill_for`]); otherwise it is the frame's
    /// explicit override (if any) normalised to `0.0..=1.0`.
    fn pane_background(&self) -> PaneBackground {
        let opacity = self.opacity();
        let base_fill = match self.screen_inversion {
            ScreenInversion::Reversed => PaneBackground::base_fill_for(
                CATPPUCCIN_MOCHA.background,
                &synthetic_colors(),
                self.screen_inversion,
            ),
            ScreenInversion::Normal => self.base_fill.map(PaneBackground::fill_channels),
        };
        let listed = self.listed_backgrounds();
        if matches!(listed, ListedBackgrounds::Opaque) {
            return PaneBackground { opacity, base_fill };
        }
        // The listed colours apply: derive the fill as a real pane does, from
        // the effective default background.
        let effective = match self.screen_inversion {
            ScreenInversion::Reversed => {
                synthetic_colors().rgb(freminal_common::colors::TerminalColor::Default)
            }
            ScreenInversion::Normal => self
                .base_fill
                .map_or(CATPPUCCIN_MOCHA.background, <(u8, u8, u8)>::from),
        };
        PaneBackground::for_effective_background(
            CATPPUCCIN_MOCHA.background,
            effective,
            opacity,
            listed,
        )
    }

    /// Whether, and which, listed colours this frame draws with their own
    /// opacity.
    fn listed_backgrounds(&self) -> ListedBackgrounds<'_> {
        ListedBackgrounds::gate(&self.transparent_colors, self.opacity())
    }

    /// The background opacity in `0.0..=1.0`.
    fn opacity(&self) -> f32 {
        f32::from(self.opacity_percent) / 100.0
    }
}

/// What a frame's images become: the textures' source images, the vertex data
/// of their quads and the draw order and layer ranges over them, built by the
/// same [`build_image_verts`] a real pane uses.
#[derive(Default)]
struct ImageScene {
    images: HashMap<u64, Arc<InlineImage>>,
    verts: Vec<f32>,
    draw_order: Vec<ImageDrawEntry>,
    layers: ImageLayerRanges,
}

impl ImageScene {
    /// The images of this scene as the renderer draws them, each showing its
    /// own pixels except where `selected_pixels` names another buffer.
    const fn draw_images<'a>(
        &'a self,
        selected_pixels: &'a HashMap<u64, Arc<[u8]>>,
    ) -> SceneImages<'a> {
        SceneImages {
            snap_images: &self.images,
            selected_pixels,
        }
    }

    /// The scene of `frame`'s images on cells of `cell_px` pixels.
    fn of(frame: &SyntheticFrame, cell_px: (u32, u32)) -> Self {
        let mut images = HashMap::new();
        let mut placements = Vec::new();
        for (index, image) in frame.images.iter().flatten().enumerate() {
            let image_id = index.value_as::<u64>().unwrap_or(0) + 1;
            images.insert(
                image_id,
                Arc::new(InlineImage {
                    id: image_id,
                    pixels: Arc::from(image.pixel_data()),
                    pixel_format: ImagePixelFormat::Rgba8,
                    width_px: image.source_px.0,
                    height_px: image.source_px.1,
                    frames: Vec::new(),
                    root_gap_ms: 0,
                    animation: AnimationControl::default(),
                    usage_hint: ImageUsageHint::Persistent,
                }),
            );
            placements.push(ResolvedPlacement {
                instance: PlacementInstance::new(),
                image_id,
                layer: ImageLayer::from_z(image.z_index),
                z_index: image.z_index,
                origin_row: RowNumber::new(
                    GRID_FIRST_ROW
                        .saturating_add(image.origin.1.value_as::<u64>().unwrap_or(0))
                        .saturating_sub(u64::from(image.rows_above_grid)),
                ),
                origin_col: image.origin.0.value_as::<i64>().unwrap_or(0),
                size: PlacementSize {
                    cols: image.span.0,
                    rows: image.span.1,
                    mode: image.mode,
                },
                source_crop: None,
                subcell_offset: None,
                clip: RowClip::default(),
                revision: PlacementsGeneration::default(),
            });
        }

        let screen_row_of: &dyn Fn(i64) -> Option<i64> = &Some;
        let rows = ScreenRows {
            window_start: RowNumber::new(GRID_FIRST_ROW),
            window_rows: frame.rows,
            screen_row_of,
        };
        let mut verts = Vec::new();
        let mut draw_order = Vec::new();
        let layers = build_image_verts(
            &ImageVertsInput {
                placements: &placements,
                runs: &[],
                images: &images,
                rows: &rows,
                grid: CellGrid {
                    cols: frame.cols,
                    rows: frame.rows,
                    cell_width: cell_px.0,
                    cell_height: cell_px.1,
                },
            },
            &mut verts,
            &mut draw_order,
        );
        Self {
            images,
            verts,
            draw_order,
            layers,
        }
    }
}

/// Errors from constructing or initializing a [`HeadlessRenderer`].
#[derive(Debug, thiserror::Error)]
pub enum HeadlessDriverError {
    /// Font manager construction failed.
    #[error("font manager init failed: {0}")]
    FontManager(#[from] crate::gui::font_manager::FontManagerError),
    /// Renderer GL initialization failed.
    #[error("renderer GL init failed: {0}")]
    GpuInit(#[from] super::errors::GpuInitError),
}

/// Drives [`TerminalRenderer`] (plus the toast passes) without a GUI event
/// loop, for use with the GL recording facade.
///
/// See the module documentation for what this driver does and does not
/// represent.
pub struct HeadlessRenderer {
    renderer: TerminalRenderer,
    atlas: GlyphAtlas,
    font_manager: FontManager,
    shaping: ShapingCache,
    toast_pill: ToastRenderer,
    toast_text: ToastTextRenderer,
    /// Length (in `f32`s) of the last background instance buffer built, fed
    /// to `build_cursor_verts_only`'s pre-computed-length parameters by part
    /// B so the cursor-only fast path can be exercised without rebuilding
    /// the full frame.
    last_bg_floats: usize,
    /// How many of the last background floats, at the end, are listed-opacity
    /// cells.
    last_listed_bg_floats: usize,
    /// Length (in `f32`s) of the last foreground instance buffer built; see
    /// `last_bg_floats`.
    last_fg_floats: usize,
    /// The last frame's images: their vertex buffer and the draw order and
    /// layer ranges over it; see `last_bg_floats`.
    last_images: ImageScene,
    /// The screen rows the last [`Self::draw_frame`] left without a glyph
    /// because the atlas had no room. Only the Linux pixel tests read it.
    #[cfg(all(test, target_os = "linux", feature = "gl-pixel"))]
    last_left_out: Vec<usize>,
}

impl HeadlessRenderer {
    /// Replace the glyph atlas, so a test can draw with one too small for the
    /// frame and then with one that fits. The new atlas is uploaded in full on
    /// the next draw.
    #[cfg(all(test, target_os = "linux", feature = "gl-pixel"))]
    pub(in crate::gui) fn set_atlas(&mut self, atlas: GlyphAtlas) {
        self.atlas = atlas;
    }

    /// The screen rows the last [`Self::draw_frame`] left without a glyph
    /// because the atlas had no room, in the order the build reported them.
    #[cfg(all(test, target_os = "linux", feature = "gl-pixel"))]
    pub(in crate::gui) fn left_out_rows(&self) -> &[usize] {
        &self.last_left_out
    }

    /// Construct a new headless renderer.
    ///
    /// Touches no GL — only CPU-side state is created here. Call
    /// [`Self::init`] with a [`Gl`] facade before drawing.
    ///
    /// # Errors
    ///
    /// Returns [`HeadlessDriverError::FontManager`] if font loading fails.
    pub fn new() -> Result<Self, HeadlessDriverError> {
        let font_manager = FontManager::new(&freminal_common::config::Config::default(), 1.0)?;
        Ok(Self::with_font_manager(font_manager))
    }

    /// [`Self::new`] over a [`FontManager`] built without the system-font
    /// scan, for tests that do not need the installed fonts.
    ///
    /// # Errors
    ///
    /// Returns [`HeadlessDriverError::FontManager`] if font loading fails.
    #[cfg(test)]
    pub(in crate::gui) fn new_for_tests() -> Result<Self, HeadlessDriverError> {
        let font_manager =
            FontManager::new_for_tests(&freminal_common::config::Config::default(), 1.0)?;
        Ok(Self::with_font_manager(font_manager))
    }

    /// The driver the recording and pixel-capture entry points in this
    /// module and its siblings build.
    ///
    /// Test builds skip the system-font scan: the default config names no
    /// family, so the recorded calls and captured pixels do not depend on it.
    /// Every other build uses [`Self::new`].
    ///
    /// # Errors
    ///
    /// Returns [`HeadlessDriverError::FontManager`] if font loading fails.
    pub(super) fn for_harness() -> Result<Self, HeadlessDriverError> {
        #[cfg(test)]
        {
            Self::new_for_tests()
        }
        #[cfg(not(test))]
        {
            Self::new()
        }
    }

    /// Build the driver around an already-constructed `FontManager`.
    fn with_font_manager(font_manager: FontManager) -> Self {
        Self {
            renderer: TerminalRenderer::new(),
            atlas: GlyphAtlas::default(),
            font_manager,
            shaping: ShapingCache::new(),
            toast_pill: ToastRenderer::new(),
            toast_text: ToastTextRenderer::new(),
            last_bg_floats: 0,
            last_listed_bg_floats: 0,
            last_fg_floats: 0,
            last_images: ImageScene::default(),
            #[cfg(all(test, target_os = "linux", feature = "gl-pixel"))]
            last_left_out: Vec::new(),
        }
    }

    /// Create GPU resources for the terminal renderer and both toast passes.
    ///
    /// This has been verified to succeed against the `Recording` arm of
    /// [`Gl`]: `create_*` calls return `Ok`, compile/link status queries
    /// return `true`, `get_uniform_location` returns `Some`, and
    /// `check_framebuffer_status` returns `FRAMEBUFFER_COMPLETE` — see
    /// `gl_facade::facade`.
    ///
    /// # Errors
    ///
    /// Returns [`HeadlessDriverError::GpuInit`] if any GL resource creation,
    /// shader compilation, or program link fails.
    pub fn init(&mut self, gl: &Gl<'_>) -> Result<(), HeadlessDriverError> {
        self.renderer.init(gl)?;
        self.toast_pill.init(gl)?;
        self.toast_text.init(gl)?;
        Ok(())
    }

    /// The `(width, height)` of one cell in physical pixels at the current
    /// font metrics.
    ///
    /// Public so a pixel test can compute the same pixel extents the renderer
    /// draws at before any GL context exists; like [`Self::new`] it touches no
    /// GL.
    #[must_use]
    pub const fn cell_size_px(&self) -> (u32, u32) {
        (
            self.font_manager.cell_width(),
            self.font_manager.cell_height(),
        )
    }

    /// Pixel dimensions of `frame` at the current font metrics.
    ///
    /// Public because the Phase 2 pixel harness must size its offscreen
    /// pbuffer to match the viewport this driver will render into, and it
    /// has to do so *before* creating the GL context. That ordering works
    /// because [`Self::new`] touches no GL.
    ///
    /// Includes [`SyntheticFrame::remainder_px`]: the viewport is the cell
    /// grid plus the sub-cell remainder strip, as a real pane's is.
    pub fn viewport_px(&self, frame: &SyntheticFrame) -> (i32, i32) {
        let (rem_w, rem_h) = frame.remainder_px;
        let w = frame
            .cols
            .saturating_mul(self.font_manager.cell_width().value_as().unwrap_or(0))
            .saturating_add(rem_w.value_as().unwrap_or(0));
        let h = frame
            .rows
            .saturating_mul(self.font_manager.cell_height().value_as().unwrap_or(0))
            .saturating_add(rem_h.value_as().unwrap_or(0));
        (w.value_as().unwrap_or(0), h.value_as().unwrap_or(0))
    }

    /// Draw one full synthetic frame through `gl`.
    ///
    /// This is the full-rebuild path: shape the grid, build background,
    /// decoration and foreground buffers, then hand them to
    /// [`TerminalRenderer::draw_with_verts`]. The toast overlay is drawn
    /// afterwards when `frame.toast` is [`ToastPresence::Present`].
    pub fn draw_frame(&mut self, gl: &Gl<'_>, frame: &SyntheticFrame) {
        let (vp_w, vp_h) = self.viewport_px(frame);
        // Split borrow: `build_foreground_instances` needs `&mut atlas`
        // alongside `&font_manager`, and `draw_with_verts` needs `&mut
        // atlas` alongside `&mut renderer`. Destructuring gives each field
        // its own borrow instead of cloning the atlas or the font manager,
        // either of which would change what the harness measures.
        let Self {
            renderer,
            atlas,
            font_manager,
            shaping,
            ..
        } = self;

        let cell_width = font_manager.cell_width();
        let cell_height = font_manager.cell_height();
        let ascent = font_manager.ascent();
        let cell_width_f32: f32 = cell_width.value_as().unwrap_or(0.0);
        let cell_height_f32: f32 = cell_height.value_as().unwrap_or(0.0);

        let lines = shape_synthetic_grid(shaping, font_manager, frame, cell_width_f32);

        let cursor = synthetic_cursor(frame);
        let colors = synthetic_colors();
        let (mut bg, mut deco) = (Vec::new(), Vec::new());
        let BackgroundBuild { listed_floats, .. } = build_background_instances_listed(
            &BackgroundFrame {
                shaped_lines: &lines,
                cell_width,
                cell_height,
                ascent,
                underline_offset: font_manager.underline_offset(),
                strikeout_offset: font_manager.strikeout_offset(),
                stroke_size: font_manager.stroke_size(),
                cursor: &cursor,
                selection: None,
                selection_shape: SelectionShape::Linear,
                selected_blocks: &[],
                match_highlights: &[],
                command_block_hover_rows: None,
                term_width_cols: frame.cols,
                colors: &colors,
                screen_inversion: frame.screen_inversion,
            },
            frame.listed_backgrounds(),
            &mut bg,
            &mut deco,
        );

        let mut fg = Vec::new();
        let extra_text = synthetic_extra_text(frame);
        let left_out = build_foreground_instances(
            &lines,
            atlas,
            font_manager,
            cell_height,
            ascent,
            &FgRenderOptions {
                screen_inversion: frame.screen_inversion,
                extra_text: (!extra_text.is_empty()).then_some(&extra_text),
                term_width_cols: frame.cols,
                ..FgRenderOptions::all_visible(None)
            },
            &colors,
            &mut fg,
        );

        let scene = ImageScene::of(frame, (cell_width, cell_height));
        // A synthetic image is never animated, so every image draws its own
        // pixels.
        let no_selected_pixels = HashMap::new();

        renderer.draw_with_verts(
            gl,
            atlas,
            FrameDrawInputs {
                bg_instances: &bg,
                listed_bg_floats: listed_floats,
                deco_verts: &deco,
                fg_instances: &fg,
                image_verts: &scene.verts,
                image_draw_order: &scene.draw_order,
                image_layers: &scene.layers,
                images: scene.draw_images(&no_selected_pixels),
                // A synthetic scene has the one screen.
                active_screen: BufferType::Primary,
                image_colors: &ImagePalette::default(),
                viewport_width: vp_w,
                viewport_height: vp_h,
                cell_width: cell_width_f32,
                cell_height: cell_height_f32,
                background: frame.pane_background(),
                bg_image_opacity: 1.0,
                bg_image_mode: BackgroundImageMode::default(),
            },
            None,
        );

        self.last_bg_floats = bg.len();
        self.last_listed_bg_floats = listed_floats;
        self.last_fg_floats = fg.len();
        self.last_images = scene;
        #[cfg(all(test, target_os = "linux", feature = "gl-pixel"))]
        {
            self.last_left_out = left_out;
        }
        #[cfg(not(all(test, target_os = "linux", feature = "gl-pixel")))]
        drop(left_out);

        if frame.toast == ToastPresence::Present {
            self.draw_toast(gl, vp_w, vp_h);
        }
    }

    /// Draw a single-toast overlay: one pill plus one text run.
    fn draw_toast(&mut self, gl: &Gl<'_>, vp_w: i32, vp_h: i32) {
        let quads = vec![ToastQuad {
            x: 16.0,
            y: 16.0,
            width: 240.0,
            height: 56.0,
            corner_radius: 8.0,
            color_top: [0.15, 0.15, 0.20, 1.0],
            color_bottom: [0.10, 0.10, 0.15, 1.0],
            border_color: [0.35, 0.35, 0.45, 1.0],
            border_width: 1.0,
            accent: [0.40, 0.70, 0.95, 1.0],
            opacity: 1.0,
        }];
        let runs = vec![ToastTextRun {
            text: "headless".to_owned(),
            origin_x: 24.0,
            baseline_y: 40.0,
            size_px: 14.0,
            color: [1.0, 1.0, 1.0, 1.0],
        }];

        let instances = self
            .toast_text
            .build_instances(&runs, &mut self.font_manager);
        self.toast_pill.draw(gl, &quads, vp_w, vp_h);
        self.toast_text.upload_and_draw(gl, &instances, vp_w, vp_h);
    }

    /// Draw one cursor-only frame through `gl`.
    ///
    /// The cursor-only fast path reuses the background, foreground and
    /// image buffers uploaded by the preceding [`Self::draw_frame`], so it
    /// is only meaningful after one has run — the `last_*_floats` values it
    /// passes are that frame's buffer lengths.
    pub fn draw_cursor_only(&mut self, gl: &Gl<'_>, frame: &SyntheticFrame) {
        let (vp_w, vp_h) = self.viewport_px(frame);
        let cell_width = self.font_manager.cell_width();
        let cell_height = self.font_manager.cell_height();
        let cell_width_f32: f32 = cell_width.value_as().unwrap_or(0.0);
        let cell_height_f32: f32 = cell_height.value_as().unwrap_or(0.0);

        let deco = build_cursor_verts_only(cell_width, cell_height, &synthetic_cursor(frame));

        self.renderer.draw_with_cursor_only_update(
            gl,
            &mut self.atlas,
            CursorOnlyDrawInputs {
                deco_verts: &deco,
                bg_inst_total_floats: self.last_bg_floats,
                listed_bg_floats: self.last_listed_bg_floats,
                fg_total_floats: self.last_fg_floats,
                image_total_floats: self.last_images.verts.len(),
                image_draw_order: &self.last_images.draw_order,
                image_layers: &self.last_images.layers,
                active_screen: BufferType::Primary,
                viewport_width: vp_w,
                viewport_height: vp_h,
                cell_width: cell_width_f32,
                cell_height: cell_height_f32,
                background: frame.pane_background(),
                bg_image_opacity: 1.0,
                bg_image_mode: BackgroundImageMode::default(),
            },
            None,
        );
    }
}

/// Drain a recording facade's log, treating a non-recording facade as an
/// empty log.
///
/// `recorded()` returns `None` only for a [`Gl::real`] instance, which this
/// module never constructs — every entry point below builds its own
/// [`Gl::recording`]. The `None` arm is therefore unreachable, and is
/// mapped to an empty log rather than unwrapped, since production code in
/// this crate may not panic.
fn drain(gl: &Gl<'_>) -> Vec<GlCall> {
    gl.recorded().map_or_else(Vec::new, |state| {
        let calls = state.calls();
        state.clear();
        calls
    })
}

/// Record one full frame, **including** the one-time GL initialization.
///
/// Use this to inspect what `init` costs. For per-frame numbers use
/// [`record_steady_state`] instead.
///
/// # Errors
///
/// Propagates font-manager and GL-init failures.
pub fn record_frame(frame: &SyntheticFrame) -> Result<Vec<GlCall>, HeadlessDriverError> {
    let gl = Gl::recording();
    let mut driver = HeadlessRenderer::for_harness()?;
    driver.init(&gl)?;
    driver.draw_frame(&gl, frame);
    Ok(drain(&gl))
}

/// Record `frames` steady-state full frames, **excluding** initialization.
///
/// Initialization is drained and discarded before the measured frames
/// begin, and this is the whole point of the function. One-time GL object
/// creation — six shader programs, their VAOs and VBOs, the glyph-atlas
/// texture — is a large, fixed cost that would otherwise swamp the
/// per-frame figures and make them meaningless at small frame counts.
/// Separating one-time from per-frame cost is exactly the distinction
/// the reporting rests on, and the reason it reports frame rate and
/// per-frame cost as a pair rather than a single total.
///
/// # Errors
///
/// Propagates font-manager and GL-init failures.
pub fn record_steady_state(
    frame: &SyntheticFrame,
    frames: usize,
) -> Result<Vec<GlCall>, HeadlessDriverError> {
    let gl = Gl::recording();
    let mut driver = HeadlessRenderer::for_harness()?;
    driver.init(&gl)?;
    drop(drain(&gl));
    for _ in 0..frames {
        driver.draw_frame(&gl, frame);
    }
    Ok(drain(&gl))
}

/// Record `frames` cursor-only frames, excluding initialization and the
/// priming full frame.
///
/// A cursor-only frame is only meaningful after a full rebuild has
/// uploaded the background, foreground and image buffers it reuses, so one
/// [`HeadlessRenderer::draw_frame`] runs first and is discarded along with
/// initialization.
///
/// # Errors
///
/// Propagates font-manager and GL-init failures.
pub fn record_cursor_only(
    frame: &SyntheticFrame,
    frames: usize,
) -> Result<Vec<GlCall>, HeadlessDriverError> {
    let gl = Gl::recording();
    let mut driver = HeadlessRenderer::for_harness()?;
    driver.init(&gl)?;
    driver.draw_frame(&gl, frame);
    drop(drain(&gl));
    for _ in 0..frames {
        driver.draw_cursor_only(&gl, frame);
    }
    Ok(drain(&gl))
}

#[cfg(test)]
mod tests {
    use super::super::gl_facade::surface::GL_CALL_SURFACE;
    use super::{
        DoubleBlockText, FormatTag, SyntheticFrame, place_double_block, record_frame,
        synthetic_grid,
    };
    use freminal_common::buffer_states::tchar::TChar;

    #[test]
    fn records_a_well_formed_log_for_a_trivial_frame() {
        let calls = record_frame(&SyntheticFrame::new(8, 2)).expect("headless frame records");

        assert!(!calls.is_empty(), "a drawn frame records at least one call");

        let unknown: Vec<&str> = calls
            .iter()
            .map(|call| call.method)
            .filter(|method| !GL_CALL_SURFACE.contains(method))
            .collect();
        assert!(
            unknown.is_empty(),
            "recorded method(s) {unknown:?} are not in the frozen call surface"
        );

        let draws = calls
            .iter()
            .filter(|call| call.method == "draw_arrays_instanced")
            .count();
        assert!(draws > 0, "a frame with content issues instanced draws");

        let programs = calls
            .iter()
            .filter(|call| call.method == "use_program")
            .count();
        assert!(programs > 0, "a frame with content binds a shader program");
    }

    const COLS: usize = 10;
    const ROWS: usize = 5;
    /// The block's top-left cell.
    const AT: (usize, usize) = (4, 1);

    /// The colours of the entry at `index`, which the tags must cover once.
    fn colors_at(tags: &[FormatTag], index: usize) -> super::StateColors {
        let covering: Vec<&FormatTag> = tags
            .iter()
            .filter(|tag| tag.start <= index && index < tag.end)
            .collect();
        assert_eq!(covering.len(), 1, "entry {index} is covered once");
        covering[0].colors
    }

    /// A grid's characters and tags.
    type Marked = (Vec<TChar>, Vec<FormatTag>);

    /// The grid with `reversed` and `explicit` marked, before and after the
    /// block at [`AT`] with `text` is placed over it.
    fn grids(
        reversed: Option<(usize, usize)>,
        explicit: Option<(usize, usize)>,
        text: DoubleBlockText,
    ) -> (Marked, Marked) {
        let (chars, widths, tags) = synthetic_grid(COLS, ROWS, reversed, explicit);
        let before = (chars.clone(), tags.clone());
        let (mut after_chars, mut after_widths, mut after_tags) = (chars, widths, tags);
        let mut frame = SyntheticFrame::new(COLS, ROWS);
        frame.reversed_cell = reversed;
        frame.explicit_background_cell = explicit;
        let spans = place_double_block(
            &mut after_chars,
            &mut after_widths,
            &mut after_tags,
            &frame,
            (u16::try_from(AT.0).unwrap(), u16::try_from(AT.1).unwrap()),
            text,
        );
        assert_eq!(spans.len(), 2);
        (before, (after_chars, after_tags))
    }

    /// Every cell outside the block keeps its character and its format, and
    /// the tags still cover each entry exactly once.
    fn assert_marks_kept(
        reversed: Option<(usize, usize)>,
        explicit: Option<(usize, usize)>,
        text: DoubleBlockText,
    ) {
        let (before, after) = grids(reversed, explicit, text);
        let stride = COLS + 1;
        let in_block = |col: usize, row: usize| {
            (AT.0..AT.0 + 2).contains(&col) && (AT.1..AT.1 + 2).contains(&row)
        };
        for row in 0..ROWS {
            for col in (0..COLS).filter(|&col| !in_block(col, row)) {
                let old = row * stride + col;
                // The block took one entry from each of its two rows.
                let taken_before = [AT.1, AT.1 + 1]
                    .iter()
                    .filter(|&&r| r < row || (r == row && col > AT.0 + 1))
                    .count();
                let new = old - taken_before;
                assert_eq!(after.0[new], before.0[old], "cell ({col}, {row})");
                assert_eq!(
                    colors_at(&after.1, new),
                    colors_at(&before.1, old),
                    "the format of cell ({col}, {row})"
                );
            }
        }
        assert!(
            (0..after.0.len()).all(|index| {
                colors_at(&after.1, index);
                true
            }),
            "every entry is covered"
        );
    }

    #[test]
    fn a_marked_cell_outside_the_double_block_keeps_its_format() {
        // Before the block, on its rows after it, and below it.
        assert_marks_kept(Some((7, 1)), Some((8, 2)), DoubleBlockText::X);
        assert_marks_kept(Some((1, 3)), Some((0, 0)), DoubleBlockText::X);
    }

    #[test]
    fn the_blank_block_keeps_the_same_marks_as_the_x_block() {
        assert_marks_kept(Some((7, 1)), Some((8, 2)), DoubleBlockText::Blank);
        let (_, x) = grids(Some((7, 1)), Some((8, 2)), DoubleBlockText::X);
        let (_, blank) = grids(Some((7, 1)), Some((8, 2)), DoubleBlockText::Blank);
        assert_eq!(x.1, blank.1, "the tags do not depend on the text");
    }

    #[test]
    fn a_mark_on_a_cell_the_block_replaces_is_dropped_with_it() {
        let (_, (_, tags)) = grids(
            Some((AT.0, AT.1)),
            Some((AT.0 + 1, AT.1 + 1)),
            DoubleBlockText::X,
        );
        let plain = super::StateColors::default().with_reverse_video(super::ReverseVideo::Off);
        let stride = COLS + 1;
        assert_eq!(colors_at(&tags, AT.1 * stride + AT.0), plain);
        assert_eq!(colors_at(&tags, (AT.1 + 1) * stride + AT.0 - 1), plain);
    }
}
