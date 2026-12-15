// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::path::PathBuf;

use clap::Parser;

/// Freminal — a modern terminal emulator written in Rust
///
/// [`Args::default`] is the command line with nothing set: every field at the
/// value parsing `freminal` with no arguments produces.
#[derive(Parser, Debug, Clone, Default, PartialEq, Eq)]
#[command(name = "freminal", version, about)]
pub struct Args {
    /// Shell to run (overrides config file and default shell)
    #[arg(long)]
    pub shell: Option<String>,

    /// Show all debug output (disables default log filtering)
    #[arg(long = "show-all-debug")]
    pub show_all_debug: bool,

    /// **Deprecated and ignored.** Kept so existing command lines still work.
    ///
    /// Freminal always writes a log file, so this flag changes nothing (the
    /// value, `true` or `false`, is accepted and ignored, and freminal logs a
    /// warning when it is given). Log files go to the platform log directory:
    /// `$XDG_STATE_HOME/freminal/` on Linux and BSD (usually
    /// `~/.local/state/freminal/`), `~/Library/Logs/Freminal/` on macOS and
    /// `%LOCALAPPDATA%\Freminal\logs\` on Windows. They rotate daily
    /// (`freminal.YYYY-MM-DD.log`) and the seven most recent are kept. If no log
    /// directory is available or the file cannot be created, logs go to the
    /// console only. The file's log level is `level` in the `[logging]`
    /// section of the config file (default `info`).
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

    /// Keep the first pane open after its program exits.
    ///
    /// The pane keeps its final output and shows a dim
    /// `[process exited with status N]` line (or the signal that ended the
    /// program); any key or paste then closes it. No shell is started in its
    /// place. Applies to the first pane only: new tabs, splits and windows close
    /// when their program exits. Launchers that follow xdg-terminal-exec pass
    /// it for desktop entries that ask to keep the terminal open.
    #[arg(long = "hold")]
    pub hold: bool,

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
    /// Positional arguments after `--layout` are passed to the layout as `$1`,
    /// `$2`, etc.; they are not a command, and every pane runs its own shell or
    /// the layout's `command`.  Use `--var` to pass named variables.  Cannot be
    /// combined with `-e`, since a layout has no single command pane.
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
    /// program in the first pane and that pane closes when it terminates
    /// (`--hold` keeps it open). New tabs, splits and windows open your shell,
    /// not this program. With `--layout`, these trailing arguments are the
    /// layout's `$1`, `$2` instead.
    ///
    /// Examples:
    ///
    /// `freminal yazi`
    ///
    /// `freminal -- nvim -u NONE file.txt`
    ///
    /// `freminal htop`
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
        conflicts_with_all = ["command", "layout"]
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

    /// The command given on the command line, when there is one.
    ///
    /// This is the single answer to "did the user ask for a program": it is
    /// `Some` only when [`Args::command`] is non-empty and `--layout` was not
    /// given, because with `--layout` the trailing arguments are the layout's
    /// positionals (see [`Args::layout_positionals`]), not a program.  The
    /// first element is the program.  Only the startup pane runs it.
    #[must_use]
    pub fn startup_command(&self) -> Option<&[String]> {
        if self.command.is_empty() || self.layout.is_some() {
            None
        } else {
            Some(&self.command)
        }
    }

    /// The trailing arguments passed to the `--layout` layout as `$1`, `$2`,
    /// in order; empty when `--layout` was not given (a configured
    /// `[startup] layout` gets no positionals).
    #[must_use]
    pub fn layout_positionals(&self) -> &[String] {
        if self.layout.is_some() {
            &self.command
        } else {
            &[]
        }
    }

    /// The directory the first tab should start in, or `None` for the
    /// default (the home directory).
    ///
    /// A `--working-directory` that `usable` accepts wins. Otherwise a
    /// command ([`Args::startup_command`]; not `--layout` positionals)
    /// inherits `launch_dir`, the directory freminal was started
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
        self.startup_command()?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `Args::default()` is the no-flag command line, including after the
    /// post-processing the binary applies, so a caller that wants "no
    /// arguments" without going through clap gets the same value.
    #[test]
    fn default_equals_parsing_no_arguments() {
        let parsed = Args::parse_from(["freminal"]);
        assert_eq!(Args::default(), parsed);
        assert_eq!(Args::default(), parsed.with_execute_folded());
    }
}
