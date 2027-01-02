// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The private compositor session the live Wayland tests run in.
//!
//! Each of those tests is a binary of its own that `cargo xtask test-wayland`
//! starts against a headless sway; this is what they share.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Set by `cargo xtask test-wayland` to the path of the private runtime
/// directory that holds its sway socket. Absent means "skip".
pub const GATE: &str = "FREMINAL_WAYLAND_TEST";

/// Variables that could point a child at some other session. They are
/// removed from every process the test starts.
pub const FOREIGN_SESSION_VARS: [&str; 5] = [
    "DISPLAY",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "WAYLAND_SOCKET",
    "I3SOCK",
];

/// The compositor session the test was given, checked to be the private one.
pub struct Session {
    /// The private runtime directory.
    pub runtime_dir: PathBuf,
    /// The name of sway's socket in it.
    pub display: String,
}

impl Session {
    /// Reads and verifies the environment, refusing anything that could
    /// reach a session other than the xtask's private one.
    pub fn from_env(gate_value: &OsStr) -> Result<Self, String> {
        let runtime_dir = PathBuf::from(gate_value);
        let xdg = std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| "XDG_RUNTIME_DIR is not set".to_owned())?;
        if Path::new(&xdg) != runtime_dir {
            return Err(format!(
                "XDG_RUNTIME_DIR ({}) is not the private runtime directory the \
                 gate names ({}); refusing to touch another session",
                Path::new(&xdg).display(),
                runtime_dir.display()
            ));
        }
        for var in FOREIGN_SESSION_VARS {
            if std::env::var_os(var).is_some() {
                return Err(format!(
                    "{var} is set; refusing to run where it could reach another session"
                ));
            }
        }
        let display = std::env::var("WAYLAND_DISPLAY")
            .map_err(|_| "WAYLAND_DISPLAY is not set to a socket name".to_owned())?;
        if display.is_empty() || display.contains('/') {
            return Err(format!(
                "WAYLAND_DISPLAY ({display:?}) must be a bare socket name inside the \
                 private runtime directory"
            ));
        }
        if !runtime_dir.join(&display).exists() {
            return Err(format!(
                "{} does not exist; sway is not serving this session",
                runtime_dir.join(&display).display()
            ));
        }
        Ok(Self {
            runtime_dir,
            display,
        })
    }
}
