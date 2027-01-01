// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! ANSI/VT terminal emulator library for the Freminal terminal emulator.
//!
//! This crate owns the ANSI parser (`FreminalAnsiParser`), terminal state
//! machine (`TerminalState`), and handler (`TerminalHandler`) that together
//! drive buffer mutations. It produces [`snapshot::TerminalSnapshot`] values for the GUI
//! via [`interface::TerminalEmulator::build_snapshot`].
//!
//! The crate does **not** render, interact with egui, or hold GUI state.
//! All terminal input events arrive through a `crossbeam_channel` and all
//! PTY write-backs go through a `Sender<PtyWrite>`.
//!
//! Key types:
//! - [`interface::TerminalEmulator`] — top-level owner; wraps `TerminalState` and manages
//!   snapshot publishing
//! - [`snapshot::TerminalSnapshot`] — immutable view of terminal state shared
//!   lock-free with the GUI via `ArcSwap`
//! - [`io::InputEvent`] — keyboard, resize, and focus events sent from the GUI
//! - [`io::WindowCommand`] — viewport and report commands sent to the GUI

pub mod ansi;
pub mod ansi_components;
mod draw_hold;
pub mod error;

pub mod hints;
pub mod input;
pub mod interface;
pub mod io;
// Exposed under `test-utils` so the GUI crate's tests can assert what a code
// path does and does not log with the same capture helper.
#[cfg(any(test, feature = "test-utils"))]
pub mod log_capture;
pub mod recording;
pub mod reflow_log;
pub mod snapshot;
pub mod state;
pub mod terminal_handler;
#[cfg(any(test, feature = "test-utils"))]
pub mod test_support;

#[macro_use]
extern crate tracing;

// Re-export image types so the `freminal` binary crate can use them without
// taking a direct dependency on `freminal-buffer`.
pub use freminal_buffer::image_store::{
    AnimationControl, AnimationRunMode, ImageFrame, ImagePixelFormat, ImageProtocol, ImageSizeMode,
    InlineImage, SourceCrop, SubCellOffset, next_placement_instance_id,
};

// The placement model's public types, re-exported the same way.
pub use freminal_buffer::placement_store::{
    BELOW_BACKGROUND_Z_THRESHOLD, ImageLayer, InsertOutcome, MAX_PLACEMENT_EXTENT,
    MAX_PLACEMENTS_PER_SCREEN, MAX_RELATIVE_PLACEMENT_DEPTH, MAX_VIRTUAL_PLACEMENTS_PER_SCREEN,
    PlaceholderRun, Placement, PlacementAnchor, PlacementError, PlacementInstance, PlacementKey,
    PlacementSize, PlacementStore, PlacementsGeneration, ResolvedPlacement, RowClip,
    VirtualInsertOutcome, VirtualPlacement,
};

// The row translation a reflow produces, and the bounded log of recent ones
// every snapshot carries, so the GUI can follow its row anchors through a
// reflow without depending on `freminal-buffer` directly.
pub use freminal_buffer::buffer::{
    HistoryWrap, MappedCell, ReflowRemap, UnitCell, UnitExtent, UnitText,
};

// The cursor wrap state the snapshot publishes, re-exported so the GUI need
// not depend on `freminal-buffer`.
pub use freminal_buffer::buffer::WrapState;
pub use reflow_log::{
    MAX_REFLOW_LOG_ENTRIES, ReflowEntry, ReflowGeneration, ReflowLog, ReflowSince,
};

// The usage hint stored on images and frames; re-exported alongside them.
pub use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;

// Re-export `LineWidth` for the renderer to apply DECDWL / DECDHL scaling, and
// `RowJoin` for the per-row soft-wrap state a snapshot carries.
pub use freminal_buffer::row::{LineWidth, RowJoin};

/// The URL schemes auto-detection recognises; the GUI link allow-list tests
/// itself against this so the two cannot drift.
pub use freminal_buffer::url_detect::AUTO_DETECT_SCHEMES;

/// Git describe output for the current build.
///
/// Typical values: `v0.7.0-3-gabc1234` (commits past a tag) or `v0.7.0` (on
/// a tag), or `unknown` when `git describe` failed at build time (e.g. a
/// shallow clone with no tags).  Emitted by this crate's `build.rs` so the
/// binary crate can display it in the About dialog without needing its own
/// build script.
pub const GIT_DESCRIBE: &str = env!("VERGEN_GIT_DESCRIBE");
