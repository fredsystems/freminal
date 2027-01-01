// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Shared types and utilities for the Freminal terminal emulator workspace.
//!
//! This crate contains the data structures, enums, and helpers that are shared
//! across the other crates in the workspace (`freminal-buffer`,
//! `freminal-terminal-emulator`, and `freminal`). It has no terminal semantics
//! and no platform-specific dependencies beyond what is needed for type
//! definitions.
//!
//! Key modules:
//! - [`buffer_states`] — terminal cell format, cursor, colors, SGR, modes, and
//!   output types
//! - [`colors`] — terminal color representation and 256-color palette
//! - [`cursor`] — cursor position and visual style types
//! - [`geometry`] — toolkit-agnostic 2D geometry primitives (`Point`,
//!   `Rect`); no egui dependency
//! - [`themes`] — embedded color theme palettes
//! - [`gui_theme`] — toolkit-agnostic GUI styling geometry (radii, strokes,
//!   spacing); no colors, no egui dependency
//! - [`buffer_states::fonts`] — font decoration and weight types
//! - [`host_capabilities`] — host-dependent capability facts sent to the PTY
//!   thread
//! - [`pty_write`] — PTY write command types shared with the emulator

/// Persisted application state, kept outside `config.toml`.
///
/// Holds runtime state (currently just the first-run flag) in a separate
/// file so read-only/managed configs (NixOS home-manager, system-wide
/// installs) still get a writable location for mutable state.
pub mod app_state;
/// CLI argument types.
pub mod args;
pub mod base64;
mod base_dirs;
/// Terminal cell state types: format, cursor, colors, SGR, modes, and output.
pub mod buffer_states;
pub mod colors;
/// Application configuration loaded from TOML and CLI arguments.
pub mod config;
pub mod config_reference;
/// Writing the config file with an owner-only mode where it may hold a secret.
pub(crate) mod config_write;
/// Cursor position and visual style types.
pub mod cursor;
/// Custom themes: colour themes written in the configuration file.
pub mod custom_theme;
pub mod geometry;
pub mod gui_theme;
/// Registry of host-dependent capability facts the PTY thread cannot know by
/// itself (configuration and platform).
pub mod host_capabilities;
pub mod key_value;
pub mod keybindings;
/// Layout file format types, parser, and resolver.
pub mod layout;
/// Cross-crate logging helpers (`send_or_log!` macro).
pub mod logging;
/// The text of a TOML parse error, with no value from the file in it.
mod parse_detail;
/// Presets: named bundles of settings a pane can be opened with.
pub mod preset;
/// PTY write command types shared between the emulator and the OS PTY writer.
pub mod pty_write;
/// PRIMARY-selection policies (select-to-copy, middle-click paste).
pub mod selection_policy;
/// SGR (Select Graphic Rendition) parameter types.
pub mod sgr;
/// The value of one action under `[keybindings]`.
pub mod shortcut_setting;
/// Colours a tab group can take.
pub mod tab_group;
pub mod term_name;
/// Terminal window size type.
pub mod terminal_size;
pub mod terminfo;
/// The terminfo source (`res/freminal.ti`) and its parser, for table-of-truth
/// tests in downstream crates. Absent from production builds.
#[cfg(any(test, feature = "test-utils"))]
pub mod terminfo_source;
/// Temp-file helpers for tests that retry a Windows delete-pending collision.
/// Absent from production builds.
#[cfg(any(test, feature = "test-utils"))]
pub mod test_temp;
/// Embedded color theme palettes.
pub mod themes;
/// Persisted ephemeral UI window geometry (e.g. Settings window).
pub mod window_state;
pub mod windows_path;

#[macro_use]
extern crate tracing;
