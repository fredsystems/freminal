// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The platform base directories freminal stores its files under.
//!
//! This keeps the behaviour of the `directories` crate's `BaseDirs`, which the
//! `dirs` crate replaces: the same locations on every platform, and `None`
//! under the same conditions. `directories` resolved every directory at once,
//! so it returned `None` unless the home directory (Linux/BSD, macOS) or the
//! profile, roaming and local application-data folders (Windows) could all be
//! found; callers depend on that single "cannot be determined" answer, so
//! [`BaseDirs::new`] reproduces it rather than failing per directory.
//!
//! Only the directories freminal reads are kept, each on the platforms that
//! read it.

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "openbsd",
    target_os = "netbsd"
))]
use std::path::Path;
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "openbsd",
    target_os = "netbsd"
))]
use std::path::PathBuf;

/// The base directories of the current user, resolved together.
#[derive(Debug, Clone)]
pub struct BaseDirs {
    /// The home directory.
    #[cfg(target_os = "macos")]
    home_dir: PathBuf,
    /// Per-user data (the roaming application-data folder on Windows).
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    data_dir: PathBuf,
    /// Per-user local data (the local application-data folder).
    #[cfg(target_os = "windows")]
    data_local_dir: PathBuf,
    /// Per-user configuration.
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    config_dir: PathBuf,
    /// Per-user state (`$XDG_STATE_HOME`).
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    state_dir: Option<PathBuf>,
}

impl BaseDirs {
    /// Resolve the base directories, or `None` when the platform cannot
    /// determine them (no home directory; on Windows, a missing known folder).
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub fn new() -> Option<Self> {
        #[cfg(target_os = "macos")]
        {
            let home_dir = dirs::home_dir()?;
            // `dirs` derives this from the same home directory, so it is
            // always present when the home directory is and cannot change
            // the `None` gate above.
            let data_dir = dirs::data_dir()?;
            Some(Self { home_dir, data_dir })
        }
        #[cfg(target_os = "windows")]
        {
            // All three folders must resolve; the profile folder itself is
            // not otherwise read.
            dirs::home_dir()?;
            let data_dir = dirs::data_dir()?;
            let data_local_dir = dirs::data_local_dir()?;
            Some(Self {
                data_dir,
                data_local_dir,
            })
        }
    }

    /// Resolve the base directories, or `None` when the platform cannot
    /// determine them (no home directory).
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    pub fn new() -> Option<Self> {
        dirs::home_dir()?;
        // `dirs` computes this from `$XDG_CONFIG_HOME` or the same home
        // directory, so it is present whenever the home directory is and
        // cannot change the `None` gate above.
        let config_dir = dirs::config_dir()?;
        Some(Self {
            config_dir,
            state_dir: dirs::state_dir(),
        })
    }

    /// Resolve the base directories; platforms freminal has no locations for
    /// resolve to `None` exactly when the home directory is unknown.
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd"
    )))]
    pub fn new() -> Option<Self> {
        dirs::home_dir()?;
        Some(Self {})
    }

    /// The home directory.
    #[cfg(target_os = "macos")]
    pub fn home_dir(&self) -> &Path {
        &self.home_dir
    }

    /// The per-user data directory.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The per-user local data directory.
    #[cfg(target_os = "windows")]
    pub fn data_local_dir(&self) -> &Path {
        &self.data_local_dir
    }

    /// The per-user configuration directory.
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// The per-user state directory.
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    pub fn state_dir(&self) -> Option<&Path> {
        self.state_dir.as_deref()
    }
}
