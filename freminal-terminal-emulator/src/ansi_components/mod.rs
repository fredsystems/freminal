// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

pub mod apc;
pub mod csi;
pub mod csi_commands;
pub(crate) mod csi_dispatch;
pub(crate) mod csi_key;
pub mod dcs;
pub mod discard_string;
pub mod osc;
#[cfg(test)]
mod osc_bulk_tests;
pub mod osc_clipboard;
pub mod osc_color_control;
pub mod osc_colors;
pub mod osc_file_transfer;
pub mod osc_iterm2;
pub mod osc_kitty_clipboard;
pub mod osc_notify;
pub mod osc_pointer_shape;
pub mod osc_program_status;
pub mod osc_shell_info;
mod osc_skipped;
pub mod osc_text_sizing;
pub mod standard;
pub mod tracer;
