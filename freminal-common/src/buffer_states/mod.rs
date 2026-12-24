// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Terminal cell state types shared across the workspace.
//!
//! This module re-exports submodules for every category of terminal state:
//! character format, cursor, colors, SGR, DEC modes, OSC handlers, and output
//! command enums.

/// DECSACE's selection of which cells a rectangular attribute change touches.
pub mod attribute_change_extent;
/// Which of the two terminal buffers is currently active.
pub mod buffer_type;
/// `CellWidth` and `WidthSource` — the column span of a cell and where it came from.
pub mod cell_width;
pub mod charset;
/// `ClusterTable` — the per-pane store of grapheme clusters too long to hold inline.
pub mod cluster_table;
/// Colour-stack slot selectors (`XTPUSHCOLORS` / `XTPOPCOLORS`).
pub mod color_stack;
/// `CommandBlock` — a single shell command's full lifecycle from OSC 133 markers.
pub mod command_block;
/// Protocol consent request types (what a program asks, caps, the user's answer).
pub mod consent;
/// Cursor state types: position, colors, decorations, and reverse-video.
pub mod cursor;
/// Error types for terminal cell and character operations.
pub mod error;
pub mod file_transfer;
/// Font weight, decoration, and blink-state types.
pub mod fonts;
/// `FormatTag` — a half-open `[start, end)` range with its associated format.
pub mod format_tag;
pub mod ftcs;
/// Typed packets of the kitty clipboard protocol (`OSC 5522`).
pub mod kitty_clipboard;
/// Kitty graphics protocol types and helpers.
pub mod kitty_graphics;
/// Soft-wrap line join metadata.
pub mod line_wrap;
/// `Mode` and `SetMode` — generic set/reset mode command types.
pub mod mode;
/// Typed DEC private mode enums (one module per mode number).
pub mod modes;
/// Typed commands of the kitty multiple-cursors protocol.
pub mod multi_cursor;
/// `MulticellSpan` — one row's slice of a text sizing block, as a snapshot carries it.
pub mod multicell_span;
/// OSC parameter types and inline-image data.
pub mod osc;
pub mod osc99_notification;
/// OSC 4 / 104 / 10-19 / 110-119 colour-control request types.
pub mod osc_color;
pub mod osc_color_control;
pub mod osc_notify_99;
pub mod pointer_shape;
pub mod program_status;
pub mod progress;
pub mod row_number;
/// Sixel graphics types.
pub mod sixel;
/// `TChar` — a single terminal character with optional wide-character metadata.
pub mod tchar;
/// `TerminalOutput` — the parsed command enum produced by the ANSI parser.
pub mod terminal_output;
/// `TerminalSections` — a scrollback/visible pair of slices.
pub mod terminal_sections;
/// `TextAttributes` — a cell's weight, decorations and blink state packed into three bytes.
pub mod text_attributes;
/// Typed values of the kitty text sizing protocol (OSC 66).
pub mod text_sizing;
/// Unicode width tables and the cell-level Unicode decisions built on them.
pub mod unicode_cells;
/// Unicode virtual placement helpers for the Kitty graphics protocol.
pub mod unicode_placeholder;
/// `Url` — an OSC 8 hyperlink URL with optional ID.
pub mod url;
/// `WindowManipulation` — window-level commands (resize, title, report queries).
pub mod window_manipulation;
/// What a double-click counts as a word character: the configured sets and the
/// per-cell rule built on them.
pub mod word_characters;
/// `wrap_gap_joins` — whether columns left unwritten before a soft wrap belong to the line.
pub mod wrap_gap;
/// XTSAVE / XTRESTORE (`CSI ? Pm s` / `CSI ? Pm r`) mode selection types.
pub mod xtsave;
/// XTSMGRAPHICS (`CSI ? Pi ; Pa ; Pv S`) item and action types.
pub mod xtsmgraphics;
