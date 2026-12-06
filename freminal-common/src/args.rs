// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::path::PathBuf;

use clap::Parser;

/// Freminal — a modern terminal emulator written in Rust
#[derive(Parser, Debug, Clone)]
#[command(name = "freminal", version, about)]
pub struct Args {
    /// Shell to run (overrides config file and default shell)
    #[arg(long)]
    pub shell: Option<String>,

    /// Show all debug output (disables default log filtering)
    #[arg(long = "show-all-debug")]
    pub show_all_debug: bool,

    /// Write logs to a file in the current directory.
    ///
    /// Accepts `--write-logs-to-file`, `--write-logs-to-file=true`, or
    /// `--write-logs-to-file=false`. When the flag is present without a value,
    /// it defaults to true. When the flag is absent, the config file value is
    /// used (falling back to false if not configured).
    #[arg(
        long = "write-logs-to-file",
        value_name = "BOOL",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
    )]
    pub write_logs_to_file: Option<bool>,

    /// Path to a TOML configuration file (overrides default config locations)
    #[arg(long = "config")]
    pub config: Option<PathBuf>,

    /// Hide the menu bar at the top of the window (overrides config file)
    #[arg(long = "hide-menu-bar")]
    pub hide_menu_bar: bool,

    /// Directory the first tab starts in.
    ///
    /// Without this flag the first tab starts in the directory freminal was
    /// launched from when a command is given (so `freminal nvim notes.md`
    /// opens `notes.md` relative to where you ran it), and in your home
    /// directory otherwise. Skips restoring the last session, like a
    /// command does. A startup layout (`--layout` or `startup.layout`) still
    /// applies, and every layout pane without its own `directory` starts
    /// here.
    #[arg(long = "working-directory", value_name = "DIR")]
    pub working_directory: Option<PathBuf>,

    /// Application id of every terminal window (default: `freminal`).
    ///
    /// Sets the Wayland `app_id` and the X11 `WM_CLASS`, which compositors use
    /// for window rules and taskbars use for grouping. Launchers that follow
    /// xdg-terminal-exec pass it so each TUI application gets its own window
    /// class. Has no effect on macOS or Windows.
    #[arg(long = "app-id", value_name = "ID")]
    pub app_id: Option<String>,

    /// Path to write a FREC v2 recording file.
    ///
    /// When specified, all PTY I/O, keyboard/mouse input, and topology events
    /// are recorded to the given file. The file is finalized on clean exit.
    ///
    /// WARNING: a recording contains everything typed and all program
    /// output. Typed input is redacted only while the terminal reports echo
    /// off with canonical mode on (`!ECHO && ICANON`, e.g. sudo or ssh
    /// password prompts); raw-mode prompts (e.g. pinentry-curses, or
    /// readline-based prompts that mute themselves) are not detected, and
    /// redaction is Unix-only (Windows recordings are never redacted).
    /// Redacted events keep their timing, which reveals password length and
    /// inter-key timing. The file is created owner-only (mode 0600) on Unix.
    #[arg(long = "recording-path")]
    pub recording_path: Option<PathBuf>,

    /// Layout to load on startup.
    ///
    /// Can be a bare name (e.g. `dev`) to load
    /// `~/.config/freminal/layouts/dev.toml`, or a full path to a `.toml`
    /// file.  Overrides `startup.layout` in the config file.
    ///
    /// Positional arguments after `--layout` (before `--`) are passed to the
    /// layout as `$1`, `$2`, etc.  Use `--var` to pass named variables.
    ///
    /// Example:
    ///   freminal --layout dev ~/projects/myapp
    #[arg(long = "layout")]
    pub layout: Option<String>,

    /// Override a named variable in the layout.
    ///
    /// Format: `NAME=VALUE`.  Can be repeated for multiple variables.
    ///
    /// Example:
    ///   `freminal --layout dev --var project_dir=~/myapp --var branch=main`
    #[arg(long = "var", value_name = "NAME=VALUE", action = clap::ArgAction::Append)]
    pub layout_vars: Vec<String>,

    /// Program to run instead of the default shell.
    ///
    /// Everything after `--` (or the first non-option argument) is treated as
    /// a command and its arguments. When specified, freminal launches this
    /// program and exits when it terminates.
    ///
    /// Examples:
    ///   freminal yazi
    ///   freminal -- nvim -u NONE file.txt
    ///   freminal htop
    #[arg(trailing_var_arg = true)]
    pub command: Vec<String>,

    /// Program to run, given with `-e` (same effect as a positional command).
    ///
    /// `-e` takes everything after it as the command and its arguments, which
    /// is the convention application launchers, `$TERMINAL` users and
    /// `x-terminal-emulator` callers rely on when opening `Terminal=true`
    /// desktop entries.
    ///
    /// Example:
    ///   freminal -e nvim -u NONE file.txt
    #[arg(
        short = 'e',
        value_name = "COMMAND",
        num_args = 1..,
        allow_hyphen_values = true,
        conflicts_with = "command"
    )]
    pub execute: Vec<String>,
}

/// Application id used for terminal windows when `--app-id` is absent.
pub const DEFAULT_APP_ID: &str = "freminal";

impl Args {
    /// Parse the process arguments, folding `-e COMMAND...` into
    /// [`Args::command`] so the rest of the program only reads one field.
    #[must_use]
    pub fn parse_args() -> Self {
        Self::parse().with_execute_folded()
    }

    /// Fold `-e COMMAND...` into [`Args::command`], leaving
    /// [`Args::execute`] empty.
    #[must_use]
    pub fn with_execute_folded(mut self) -> Self {
        if !self.execute.is_empty() {
            self.command = std::mem::take(&mut self.execute);
        }
        self
    }

    /// The application id for every terminal window: the `--app-id` value,
    /// or [`DEFAULT_APP_ID`] when it is absent, empty or only whitespace (a
    /// launcher passing an empty value must not produce an unnamed window).
    #[must_use]
    pub fn window_app_id(&self) -> &str {
        self.app_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or(DEFAULT_APP_ID)
    }

    /// The directory the first tab should start in, or `None` for the
    /// default (the home directory).
    ///
    /// A `--working-directory` that `usable` accepts wins. Otherwise a
    /// command inherits `launch_dir`, the directory freminal was started
    /// from, as every launcher that `cd`s before running
    /// `<terminal> -e <command>` expects (xdg-terminal-exec, desktop entries
    /// with `Path=`), and a plain shell gets the default, because launchers
    /// and app bundles commonly start freminal from `/`. A rejected
    /// `--working-directory` falls through to the same choice rather than to
    /// the home directory, so a command still starts where it was launched.
    #[must_use]
    pub fn resolve_initial_cwd(
        &self,
        launch_dir: Option<PathBuf>,
        usable: impl Fn(&std::path::Path) -> bool,
    ) -> Option<PathBuf> {
        if let Some(dir) = self.working_directory.as_deref().filter(|d| usable(d)) {
            return Some(dir.to_path_buf());
        }
        if self.command.is_empty() {
            return None;
        }
        launch_dir
    }

    /// Parse the `--var NAME=VALUE` overrides into a `HashMap`.
    ///
    /// Values that do not contain `=` are silently ignored.
    #[must_use]
    pub fn layout_var_map(&self) -> std::collections::HashMap<String, String> {
        self.layout_vars
            .iter()
            .filter_map(|s| {
                let mut parts = s.splitn(2, '=');
                let key = parts.next()?.to_string();
                let val = parts.next()?.to_string();
                Some((key, val))
            })
            .collect()
    }
}
