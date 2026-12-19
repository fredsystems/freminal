// Copyright (C) 2026 Fred Clausen
//
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Shell-history seeding for the Quick Command History Palette.
//!
//! At pane spawn time, freminal reads the user's existing shell history file
//! and pre-populates a per-pane "history seed" so the palette presents a
//! merged view of (a) historical commands from prior sessions and (b) live
//! commands captured via OSC 133 D in the current session.
//!
//! ## Data flow
//!
//! ```text
//! spawn_pty_tab
//!   ├── resolves the shell program (--shell / layout override / $SHELL)
//!   ├── creates an Arc<ArcSwap<SeededHistory>> initialised with seq=0,
//!   │   entries=[] ("history seed")
//!   ├── spawns a background loader thread that:
//!   │     1. detects the shell kind from the program path
//!   │     2. resolves the history file path (HISTFILE env or default)
//!   │     3. reads + parses the file
//!   │     4. caps at HISTORY_SEED_CAP and CAS-publishes with seq=0
//!   └── returns the slot in TabChannels
//!
//! Pane.history_seed = channels.history_seed (clone of Arc)
//!
//! Later, when the shell-integration scripts emit
//! `OSC 1338 ; HISTFILE=<path> ST`, the GUI thread compares the snapshot's
//! `shell_histfile` against `Pane.shell_histfile_last_seen` and, on
//! change, calls `spawn_loader_with_path(path, seq=1)`.  Sequence-tagged
//! ArcSwap CAS guarantees the OSC-driven load (seq=1) always wins over
//! the env-derived load (seq=0) regardless of arrival order.
//!
//! Palette
//!   ├── reads slot.load_full() — Arc<SeededHistory>
//!   ├── if entries non-empty, presents seed entries (no timestamps/exit
//!   │   codes)
//!   ├── interleaves Pane.recent_commands (live, with timestamps/exit
//!   │   codes)
//!   └── if entries empty, just shows live commands
//! ```
//!
//! ## Privacy considerations
//!
//! This module reads commands that the user already chose to save to their
//! shell history file.  No new information is exposed -- the palette
//! surfaces what `bash`/`zsh`/`fish` themselves would surface via their
//! own history-search builtins.  `HISTIGNORE` / `HIST_IGNORE_*` rules are
//! transitively respected (we read the saved file; the shell already
//! filtered before writing).
//!
//! ## Known limitations
//!
//! - **Runtime `HISTFILE` overrides set in user `.bashrc` / `.zshrc` /
//!   `config.fish` are visible to freminal _only when shell-integration
//!   is enabled_** (the integration scripts emit OSC 1338 to report the
//!   shell-evaluated value).  Without shell-integration, the env-derived
//!   load is the only signal.
//! - **`exec`-ing a different shell mid-pane** does not trigger a re-load
//!   of the new shell's history.  Acceptable; documented.
//! - **Non-shell programs** (e.g. spawning `python` directly) have no
//!   history file to read -- the seed remains empty.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use arc_swap::ArcSwap;
use freminal_windowing::{RepaintProxy, WindowId};
use tracing::{debug, trace, warn};

use super::history_file_reader::{HistoryReadError, SymlinkPolicy, read_history_file};

/// Maximum number of history entries loaded into the seed per pane.
///
/// Chosen to comfortably cover typical `$HISTSIZE` / `$SAVEHIST` defaults
/// (bash 500, zsh 1000, fish 256-2048) while keeping the in-memory footprint
/// trivial (~tens of KB per pane).  Power users with huge history files get
/// the most recent 1000 entries.
pub const HISTORY_SEED_CAP: usize = 1000;

/// Sequence number for the env-derived (parent-environment HISTFILE)
/// loader spawned at pane construction time.
///
/// Ranks below [`SEED_SEQ_OSC`] so an OSC 1338 reload always wins.
pub const SEED_SEQ_ENV: u32 = 0;

/// Sequence number for the OSC 1338-derived loader spawned when the
/// shell-integration scripts report the shell-evaluated HISTFILE.
///
/// Ranks above [`SEED_SEQ_ENV`] so a late-arriving env-derived load
/// (slow stat / read) cannot overwrite the more authoritative
/// shell-reported value.
pub const SEED_SEQ_OSC: u32 = 1;

/// A snapshot of loaded shell-history entries plus the sequence number of
/// the loader that produced them.
///
/// Stored in [`SharedSeededHistory`] (an `Arc<ArcSwap<SeededHistory>>`) so
/// that:
///
/// - the GUI thread can read entries lock-free via `slot.load_full()`,
/// - background loaders can publish a new value via CAS that succeeds only
///   when the incoming `seq >= current.seq`, ensuring an OSC 1338-derived
///   load (seq=1) always wins over an env-derived load (seq=0) regardless
///   of which background thread finishes first.
#[derive(Debug, Default)]
pub struct SeededHistory {
    /// Sequence number of the loader that produced these entries.
    /// Higher values dominate lower values during CAS publication.
    pub seq: u32,
    /// Loaded entries (oldest first).  Empty when no loader has populated
    /// the slot yet, when the resolved history file does not exist, or
    /// when the file parsed to zero entries.
    pub entries: Arc<Vec<String>>,
}

/// Type alias for the per-pane history-seed slot shared between the
/// background loader threads and the GUI thread.
pub type SharedSeededHistory = Arc<ArcSwap<SeededHistory>>;

/// Construct a fresh, empty [`SharedSeededHistory`] with `seq=0` and no
/// entries.  Suitable for `TabChannels` initialisation.
#[must_use]
pub fn new_seeded_history() -> SharedSeededHistory {
    Arc::new(ArcSwap::from_pointee(SeededHistory::default()))
}

/// Publish `entries` to `slot` under sequence number `seq`, keeping the
/// existing slot value untouched if its sequence number is already
/// `>= seq` (i.e. a higher-priority loader has already won the race).
///
/// Implemented as an `ArcSwap::rcu` loop so we tolerate concurrent
/// updates from another loader.
fn publish_seeded(slot: &SharedSeededHistory, seq: u32, entries: Vec<String>) {
    let arc_entries = Arc::new(entries);
    slot.rcu(|current| {
        if current.seq > seq {
            // A higher-priority loader has already published; preserve it.
            Arc::clone(current)
        } else {
            Arc::new(SeededHistory {
                seq,
                entries: Arc::clone(&arc_entries),
            })
        }
    });
}

/// The shell kind detected from a program path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    /// GNU Bash. History file: `$HISTFILE` or `~/.bash_history`.
    Bash,
    /// Z shell. History file: `$HISTFILE` or `~/.zsh_history`.
    Zsh,
    /// Friendly Interactive Shell. History file:
    /// `~/.local/share/fish/fish_history` (or `$XDG_DATA_HOME/fish/...`).
    Fish,
    /// Any other program (`sh`, `dash`, `python`, custom binaries, ...).
    /// No history loading is attempted.
    Other,
}

/// Classify a program path by its file name (case-sensitive on Unix).
///
/// Symlink resolution is intentionally NOT performed -- `/usr/bin/sh` is
/// often a symlink to `bash` or `dash`, and users expect `--shell sh` to
/// mean "POSIX sh" not "interactive bash with history loading".  Only the
/// basename of the explicit path is consulted.
#[must_use]
pub fn detect_shell_kind(program: &Path) -> ShellKind {
    let Some(name) = program.file_name().and_then(|n| n.to_str()) else {
        return ShellKind::Other;
    };
    match name {
        "bash" => ShellKind::Bash,
        "zsh" => ShellKind::Zsh,
        "fish" => ShellKind::Fish,
        _ => ShellKind::Other,
    }
}

/// Resolve the history file path for the given shell kind, consulting an
/// environment lookup closure.
///
/// Falls back to per-shell default paths if the shell's documented `HISTFILE`
/// env var is unset.  Returns `None` for [`ShellKind::Other`] or when
/// `$HOME` is unset and no default can be constructed.
#[must_use]
pub fn resolve_history_path(
    kind: ShellKind,
    get_env: &dyn Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    match kind {
        ShellKind::Bash => {
            if let Some(path) = get_env("HISTFILE").filter(|s| !s.is_empty()) {
                return Some(PathBuf::from(path));
            }
            get_env("HOME").map(|h| PathBuf::from(h).join(".bash_history"))
        }
        ShellKind::Zsh => {
            if let Some(path) = get_env("HISTFILE").filter(|s| !s.is_empty()) {
                return Some(PathBuf::from(path));
            }
            get_env("HOME").map(|h| PathBuf::from(h).join(".zsh_history"))
        }
        ShellKind::Fish => {
            // Fish does not honor HISTFILE; it uses XDG_DATA_HOME with a
            // hard-coded subdirectory.  Default session name is "fish".
            let base = get_env("XDG_DATA_HOME")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    get_env("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
                })?;
            Some(base.join("fish").join("fish_history"))
        }
        ShellKind::Other => None,
    }
}

/// Parse a bash history file.
///
/// Each line is one command.  Lines starting with `#` are treated as
/// `HISTTIMEFORMAT` timestamps and skipped.  Empty lines are skipped.
/// Multi-line commands stored via `cmdhist` / `lithist` are NOT reassembled
/// (bash stores them as one logical line with literal `\n` characters or
/// as separate physical lines depending on shopts -- we present them as
/// the user's file presents them, which matches what bash itself would
/// recall).
#[must_use]
pub fn parse_bash_history(content: &str) -> Vec<String> {
    content
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(ToOwned::to_owned)
        .collect()
}

/// Parse a zsh history file.
///
/// Supports both the plain format (one command per line) and the extended
/// format (`: <timestamp>:<duration>;<command>`) selected by
/// `setopt extended_history`.
///
/// Multi-line commands are reassembled.  zsh stores a multi-line command
/// as several physical lines where every line except the last ends with
/// an unescaped backslash; without reassembly, each continuation line
/// would appear in the palette as a phantom entry the user does not
/// recognise.  Continuations are joined with a single space so the
/// reassembled command displays compactly and is suitable to re-inject
/// at the prompt verbatim (matching the wezterm / iTerm2 Recall
/// convention).
#[must_use]
pub fn parse_zsh_history(content: &str) -> Vec<String> {
    // Phase 1: collapse trailing-backslash continuations into single
    // logical lines.
    let mut logical_lines: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    for line in content.lines() {
        if let Some(stripped) = line.strip_suffix('\\') {
            // Continuation marker.  Drop the trailing backslash and any
            // whitespace immediately before it so the joined form does
            // not carry a stray space at the seam.
            let part = stripped.trim_end();
            match current.as_mut() {
                Some(buf) => {
                    buf.push(' ');
                    buf.push_str(part);
                }
                None => current = Some(part.to_owned()),
            }
        } else {
            let combined = current.take().map_or_else(
                || line.to_owned(),
                |mut buf| {
                    buf.push(' ');
                    buf.push_str(line.trim_start());
                    buf
                },
            );
            logical_lines.push(combined);
        }
    }
    if let Some(buf) = current {
        // File ended mid-continuation; salvage what we have so the user
        // still sees the start of the command.
        logical_lines.push(buf);
    }

    // Phase 2: parse each logical line according to format.
    logical_lines
        .into_iter()
        .filter(|line| !line.is_empty())
        .filter_map(|line| {
            if line.starts_with(": ") {
                // Extended format: ": <ts>:<dur>;<cmd>" -- everything after
                // the first ";" is the command.
                line.split_once(';').map(|(_, cmd)| cmd.to_owned())
            } else {
                Some(line)
            }
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Parse a fish history file.
///
/// Fish stores history as a sequence of YAML-like blocks:
///
/// ```text
/// - cmd: ls -la
///   when: 1700000000
///   paths:
///     - /tmp
/// - cmd: cat foo
///   when: 1700000010
/// ```
///
/// We only extract `cmd:` lines.  Embedded escape sequences in the cmd
/// value (`\\n`, `\\\\`) are decoded to their literal characters.  The
/// `paths:` and `when:` fields are ignored.
#[must_use]
pub fn parse_fish_history(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("- cmd: ") {
            out.push(decode_fish_cmd(rest));
        }
    }
    out
}

/// Decode fish's history-file escape sequences in a `cmd:` value.
///
/// Fish escapes `\n`, `\r`, `\t`, `\\` in the on-disk form to keep each
/// block on its own line.  We expand them back.  Unknown escapes are
/// passed through literally.
fn decode_fish_cmd(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut iter = s.chars();
    while let Some(c) = iter.next() {
        if c == '\\' {
            match iter.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') | None => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Load the shell history for the given program path, returning at most
/// [`HISTORY_SEED_CAP`] of the most-recent entries.
///
/// Synchronous; intended to be invoked from [`spawn_loader`]'s background
/// thread, not from the GUI thread.  Returns an empty vec on any failure
/// (unrecognised shell, missing file, permission denied, parse error) --
/// failures are logged at `debug!`/`warn!` level but never surfaced to the
/// user, because shell history is a best-effort convenience.
///
/// Emits a single `debug!` line per invocation summarising what was loaded
/// (path, source of the path, file size, mtime age, parsed-vs-capped entry
/// counts) so that misbehaving palettes (wrong file, stale file, drastic
/// reassembly collapse) can be diagnosed with `RUST_LOG=debug` without
/// inflating the default INFO log level on every pane spawn.
#[must_use]
pub fn load_for_program(program: &Path, get_env: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let kind = detect_shell_kind(program);
    if matches!(kind, ShellKind::Other) {
        trace!("shell_history: program={program:?} detected=Other; skipping seed");
        return Vec::new();
    }
    let histfile_env = get_env("HISTFILE").filter(|s| !s.is_empty());
    let xdg_data_env = get_env("XDG_DATA_HOME").filter(|s| !s.is_empty());
    let Some(path) = resolve_history_path(kind, get_env) else {
        warn!(
            "shell_history: could not resolve history path for {kind:?} \
             (program={program:?}, $HOME unset?)"
        );
        return Vec::new();
    };
    // Which input determined the chosen path?  Useful when the user
    // expected `$HISTFILE` to be honoured but freminal was launched
    // without it (set in .zshrc, not exported globally) and silently
    // fell back to the default location.
    let path_source = match kind {
        ShellKind::Bash | ShellKind::Zsh => {
            if histfile_env.is_some() {
                "$HISTFILE"
            } else {
                "default $HOME"
            }
        }
        ShellKind::Fish => {
            if xdg_data_env.is_some() {
                "$XDG_DATA_HOME"
            } else {
                "default $HOME"
            }
        }
        ShellKind::Other => "n/a",
    };
    // The path comes from the user's own environment, so it is trusted:
    // symlinked dotfiles are followed.  The read is still size-capped and
    // limited to regular files.
    let bytes = match read_history_file(&path, SymlinkPolicy::Follow) {
        Ok(b) => b,
        Err(HistoryReadError::NotFound) => {
            trace!(
                "shell_history: {kind:?} no history file at {path:?} \
                 (source={path_source}); first-time shell?"
            );
            return Vec::new();
        }
        Err(e) => {
            warn!("shell_history: failed to read {path:?} (source={path_source}): {e}");
            return Vec::new();
        }
    };
    // mtime age in seconds; helps diagnose "history looks stale" reports
    // (e.g. zsh without `INC_APPEND_HISTORY` only writes on shell exit, so
    // a long-running zsh has a hours-old history file even mid-session).
    let mtime_age = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map_or_else(|| "?".to_owned(), |d| format!("{}s", d.as_secs()));
    // Shell history files are not guaranteed to be valid UTF-8.  zsh in
    // particular stores command bytes >= 0x80 in a "metafied" encoding,
    // and bash will faithfully record whatever bytes the user typed
    // (Latin-1, Shift-JIS, paste residue, etc.).  Strict
    // `read_to_string` rejects the entire file on a single stray byte,
    // which produced the `stream did not contain valid UTF-8` warning
    // at pane spawn time.  Lossy decoding preserves all valid UTF-8 and
    // substitutes U+FFFD for invalid sequences -- acceptable for a
    // best-effort palette seed.
    let content = String::from_utf8_lossy(&bytes).into_owned();
    let raw_line_count = content.lines().count();
    let mut entries = match kind {
        ShellKind::Bash => parse_bash_history(&content),
        ShellKind::Zsh => parse_zsh_history(&content),
        ShellKind::Fish => parse_fish_history(&content),
        ShellKind::Other => Vec::new(),
    };
    let parsed_count = entries.len();
    // Keep only the last HISTORY_SEED_CAP entries.
    let len = entries.len();
    if len > HISTORY_SEED_CAP {
        entries.drain(..len - HISTORY_SEED_CAP);
    }
    debug!(
        "shell_history: {kind:?} loaded {final_count} entries from {path:?} \
         (source={path_source}, bytes={bytes_len}, raw_lines={raw_line_count}, \
         parsed={parsed_count}, cap={cap}, mtime_age={mtime_age})",
        final_count = entries.len(),
        bytes_len = bytes.len(),
        cap = HISTORY_SEED_CAP,
    );
    entries
}

/// A wake for the history loaders: asks the window that owns the pane to
/// repaint, so the palette it may have open shows what the loader published.
///
/// `handle` is the window's repaint handle, which is filled in by its first
/// frame. A loader that finishes before then has nothing to wake: that first
/// frame reads the slot itself.
pub fn repaint_wake(
    handle: Arc<OnceLock<(RepaintProxy, WindowId)>>,
) -> impl FnOnce() + Send + 'static {
    move || {
        if let Some((proxy, window_id)) = handle.get() {
            proxy.request_repaint(*window_id);
        }
    }
}

/// Spawn a background thread that loads the shell history and publishes the
/// result into `slot` under [`SEED_SEQ_ENV`].
///
/// The thread is named `freminal-history-loader` for diagnostic visibility.
/// Uses parent-environment `$HISTFILE` (or default per shell kind) to
/// resolve the path; supersede via [`spawn_loader_with_path`] when the
/// shell-integration scripts emit `OSC 1338`.
///
/// `wake` runs on the loader thread right after the publication, so a window
/// that is open on the palette (which reads the slot without owning a frame
/// trigger of its own) gets a frame to show the loaded entries; see
/// [`repaint_wake`].
///
/// Cost: one thread per pane spawn, exits within milliseconds for typical
/// history-file sizes.  Loader does not hold any GUI-side locks; the only
/// shared state is the `ArcSwap` slot.
pub fn spawn_loader<S: ::std::hash::BuildHasher + Send + 'static>(
    program: PathBuf,
    env_snapshot: HashMap<String, String, S>,
    slot: SharedSeededHistory,
    wake: impl FnOnce() + Send + 'static,
) {
    let builder = std::thread::Builder::new().name("freminal-history-loader".to_string());
    if let Err(e) = builder.spawn(move || {
        let entries = load_for_program(&program, &|key| env_snapshot.get(key).cloned());
        publish_seeded(&slot, SEED_SEQ_ENV, entries);
        wake();
    }) {
        warn!("shell_history: failed to spawn loader thread: {e}");
    }
}

/// Spawn a background thread that loads shell history from an explicit
/// `path` and publishes the result into `slot` under [`SEED_SEQ_OSC`].
///
/// Used when the shell-integration scripts report `HISTFILE` via
/// `OSC 1338`.  Skips environment-based resolution.  The path is untrusted
/// (it arrives in terminal output), so it is only read when its basename is
/// a known history file name (`.bash_history`, `.zsh_history`, `.zhistory`,
/// `.histfile`, `fish_history`, ...), and never through a symlink; see
/// `load_from_path`.  [`detect_shell_kind`] on `program` picks the parser
/// when the shell is bash, zsh or fish, otherwise the basename does.
///
/// Sequence-tagged CAS guarantees an `spawn_loader_with_path` publication
/// always wins over a concurrent [`spawn_loader`] publication on the same
/// slot, regardless of arrival order.
///
/// `wake` runs right after the publication, as for [`spawn_loader`].
pub fn spawn_loader_with_path(
    program: PathBuf,
    path: PathBuf,
    slot: SharedSeededHistory,
    wake: impl FnOnce() + Send + 'static,
) {
    let builder = std::thread::Builder::new().name("freminal-history-loader-osc".to_string());
    if let Err(e) = builder.spawn(move || {
        let entries = load_from_path(&program, &path);
        publish_seeded(&slot, SEED_SEQ_OSC, entries);
        wake();
    }) {
        warn!("shell_history: failed to spawn OSC-driven loader thread: {e}");
    }
}

/// Load shell history from an explicit `path` reported over `OSC 1338`,
/// returning at most [`HISTORY_SEED_CAP`] entries.
///
/// The path comes from terminal output and is therefore untrusted, so no log
/// line names it; each reports only its length.  Four defences apply, in
/// order:
///
/// 0. The path must be absolute.  A relative path would resolve against
///    whatever the GUI process's working directory happens to be, not the
///    shell's, so it is skipped without being touched.
/// 1. The path's basename must be on the history-file allow-list
///    ([`parser_kind_from_path`]) **regardless of the pane's shell**;
///    otherwise nothing is read.  Without this, an application could name
///    any readable file and have its lines offered as commands.
/// 2. The parser is the shell's own kind when the program is bash, zsh or
///    fish, and the basename's kind otherwise.
/// 3. The read goes through [`read_history_file`] with
///    [`SymlinkPolicy::Refuse`]: bounded, regular files only, and no
///    symlink in the final component.
fn load_from_path(program: &Path, path: &Path) -> Vec<String> {
    if !path.is_absolute() {
        trace!(
            "shell_history: OSC-driven load: path ({path_len} bytes) is not an absolute path \
             (program={program:?}); skipping",
            path_len = path.as_os_str().len(),
        );
        return Vec::new();
    }
    let path_kind = parser_kind_from_path(path);
    if matches!(path_kind, ShellKind::Other) {
        trace!(
            "shell_history: OSC-driven load: basename of path ({path_len} bytes) is not a known \
             history file name (program={program:?}); skipping",
            path_len = path.as_os_str().len(),
        );
        return Vec::new();
    }
    let kind = match detect_shell_kind(program) {
        ShellKind::Other => path_kind,
        k => k,
    };
    let bytes = match read_history_file(path, SymlinkPolicy::Refuse) {
        Ok(b) => b,
        Err(HistoryReadError::NotFound) => {
            trace!(
                "shell_history: OSC-driven load: no file at path ({} bytes) ({kind:?})",
                path.as_os_str().len()
            );
            return Vec::new();
        }
        Err(e) => {
            warn!(
                "shell_history: OSC-driven load: refused to read path ({} bytes) ({kind:?}): {e}",
                path.as_os_str().len()
            );
            return Vec::new();
        }
    };
    let mtime_age = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map_or_else(|| "?".to_owned(), |d| format!("{}s", d.as_secs()));
    let content = String::from_utf8_lossy(&bytes).into_owned();
    let raw_line_count = content.lines().count();
    let mut entries = match kind {
        ShellKind::Bash => parse_bash_history(&content),
        ShellKind::Zsh => parse_zsh_history(&content),
        ShellKind::Fish => parse_fish_history(&content),
        ShellKind::Other => Vec::new(),
    };
    let parsed_count = entries.len();
    let len = entries.len();
    if len > HISTORY_SEED_CAP {
        entries.drain(..len - HISTORY_SEED_CAP);
    }
    debug!(
        "shell_history: OSC-driven {kind:?} load: {final_count} entries from path ({path_len} bytes) \
         (program={program:?}, bytes={bytes_len}, raw_lines={raw_line_count}, \
         parsed={parsed_count}, cap={cap}, mtime_age={mtime_age})",
        final_count = entries.len(),
        path_len = path.as_os_str().len(),
        bytes_len = bytes.len(),
        cap = HISTORY_SEED_CAP,
    );
    entries
}

/// Parser kind for an `OSC 1338`-reported history path, chosen by its
/// basename.  This is the allow-list of file names freminal will read on a
/// terminal-supplied path; unknown basenames yield `Other`, which suppresses
/// the load entirely.
fn parser_kind_from_path(path: &Path) -> ShellKind {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return ShellKind::Other;
    };
    match name {
        ".bash_history" | "bash_history" => ShellKind::Bash,
        // `.zhistory`: prezto's default `HISTFILE`
        // (`${ZDOTDIR:-$HOME}/.zhistory`).
        // `.histfile`: zsh's own `zsh-newuser-install` default `HISTFILE`
        // (`~/.histfile`).
        ".zsh_history" | "zsh_history" | ".zhistory" | ".histfile" => ShellKind::Zsh,
        "fish_history" => ShellKind::Fish,
        _ => ShellKind::Other,
    }
}

/// Outcome of comparing a snapshot's `shell_histfile` against the last
/// value observed for a pane.
///
/// Surfaced so the GUI's per-frame detector is a thin wrapper over a
/// pure function we can exhaustively test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OscReloadDecision {
    /// `snapshot_path == last_seen`; no action.  This is the steady-state
    /// branch hit on every frame after the first OSC arrival.
    NoChange,
    /// The snapshot reports a new HISTFILE but the pane has no resolved
    /// shell program -- a positional `command` was launched, or the
    /// shell could not be resolved at spawn time.  No loader spawned;
    /// the caller still updates `last_seen` so the no-op branch is
    /// taken next frame.
    NoProgramAvailable {
        /// The new HISTFILE the snapshot reports.  Untrusted terminal
        /// output: a log may show its length, never the path.
        new_path: PathBuf,
    },
    /// HISTFILE changed (including the initial `None -> Some` transition)
    /// and a shell program is available; the caller should spawn an
    /// OSC-priority loader with these arguments.
    SpawnLoad {
        /// The pane's resolved shell program (used to pick the parser).
        program: PathBuf,
        /// The new HISTFILE the snapshot reports.
        path: PathBuf,
    },
    /// The snapshot's HISTFILE differs from `last_seen` (it cleared from
    /// `Some` back to `None`).  No loader spawned; the caller still
    /// updates `last_seen` so subsequent transitions are detected.
    Cleared,
}

/// Decide whether a per-frame OSC 1338 reload should fire for a pane.
///
/// Pure -- no I/O, no thread spawning -- so the caller (`app_impl::draw`)
/// can be a thin wrapper.  See [`OscReloadDecision`] for the four outcomes.
#[must_use]
pub fn classify_osc_reload(
    program: Option<&Path>,
    snapshot_path: Option<&Path>,
    last_seen: Option<&Path>,
) -> OscReloadDecision {
    if snapshot_path == last_seen {
        return OscReloadDecision::NoChange;
    }
    snapshot_path.map_or(OscReloadDecision::Cleared, |new_path| {
        program.map_or_else(
            || OscReloadDecision::NoProgramAvailable {
                new_path: new_path.to_path_buf(),
            },
            |prog| OscReloadDecision::SpawnLoad {
                program: prog.to_path_buf(),
                path: new_path.to_path_buf(),
            },
        )
    })
}

/// Log the outcome of [`classify_osc_reload`] for a pane.
///
/// The HISTFILE path arrived in terminal output, which is untrusted, so only
/// its length is logged.  The program comes from freminal's own configuration
/// and may be shown.
pub fn log_osc_reload_decision(pane_id: impl std::fmt::Display, decision: &OscReloadDecision) {
    match decision {
        OscReloadDecision::NoChange => {}
        OscReloadDecision::SpawnLoad { program, path } => {
            tracing::debug!(
                "shell_history: pane {pane_id} OSC 1338 reload \
                 (program={program:?}, path_len={})",
                path.as_os_str().len()
            );
        }
        OscReloadDecision::NoProgramAvailable { new_path } => {
            tracing::trace!(
                "shell_history: pane {pane_id} OSC 1338 received but no \
                 resolved shell program (path_len={}); skipping reload",
                new_path.as_os_str().len()
            );
        }
        OscReloadDecision::Cleared => {
            tracing::trace!(
                "shell_history: pane {pane_id} OSC 1338 HISTFILE cleared; \
                 leaving existing seed in place"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(map: &[(&str, &str)]) -> HashMap<String, String> {
        map.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn lookup(map: &HashMap<String, String>) -> impl Fn(&str) -> Option<String> + '_ {
        move |k| map.get(k).cloned()
    }

    // ---------- detect_shell_kind ----------

    #[test]
    fn detect_bash_zsh_fish_by_basename() {
        assert_eq!(detect_shell_kind(Path::new("/bin/bash")), ShellKind::Bash);
        assert_eq!(
            detect_shell_kind(Path::new("/usr/local/bin/zsh")),
            ShellKind::Zsh
        );
        assert_eq!(
            detect_shell_kind(Path::new("/etc/profiles/per-user/fred/bin/fish")),
            ShellKind::Fish
        );
    }

    #[test]
    fn detect_other_for_unknown_shells() {
        assert_eq!(detect_shell_kind(Path::new("/bin/sh")), ShellKind::Other);
        assert_eq!(
            detect_shell_kind(Path::new("/usr/bin/python")),
            ShellKind::Other
        );
        assert_eq!(detect_shell_kind(Path::new("/bin/dash")), ShellKind::Other);
    }

    #[test]
    fn detect_other_when_no_filename() {
        assert_eq!(detect_shell_kind(Path::new("/")), ShellKind::Other);
        assert_eq!(detect_shell_kind(Path::new("")), ShellKind::Other);
    }

    // ---------- resolve_history_path ----------

    #[test]
    fn bash_uses_histfile_env_when_set() {
        let e = env(&[("HISTFILE", "/custom/bash_hist"), ("HOME", "/home/u")]);
        let p = resolve_history_path(ShellKind::Bash, &lookup(&e)).unwrap();
        assert_eq!(p, PathBuf::from("/custom/bash_hist"));
    }

    #[test]
    fn bash_falls_back_to_home_dot_bash_history() {
        let e = env(&[("HOME", "/home/u")]);
        let p = resolve_history_path(ShellKind::Bash, &lookup(&e)).unwrap();
        assert_eq!(p, PathBuf::from("/home/u/.bash_history"));
    }

    #[test]
    fn bash_returns_none_when_no_home_and_no_histfile() {
        let e = env(&[]);
        assert!(resolve_history_path(ShellKind::Bash, &lookup(&e)).is_none());
    }

    #[test]
    fn bash_ignores_empty_histfile() {
        let e = env(&[("HISTFILE", ""), ("HOME", "/h")]);
        let p = resolve_history_path(ShellKind::Bash, &lookup(&e)).unwrap();
        assert_eq!(p, PathBuf::from("/h/.bash_history"));
    }

    #[test]
    fn zsh_uses_histfile_env_when_set() {
        let e = env(&[("HISTFILE", "/zhist"), ("HOME", "/h")]);
        let p = resolve_history_path(ShellKind::Zsh, &lookup(&e)).unwrap();
        assert_eq!(p, PathBuf::from("/zhist"));
    }

    #[test]
    fn zsh_falls_back_to_home_dot_zsh_history() {
        let e = env(&[("HOME", "/h")]);
        let p = resolve_history_path(ShellKind::Zsh, &lookup(&e)).unwrap();
        assert_eq!(p, PathBuf::from("/h/.zsh_history"));
    }

    #[test]
    fn fish_uses_xdg_data_home_when_set() {
        let e = env(&[("XDG_DATA_HOME", "/xdg"), ("HOME", "/h")]);
        let p = resolve_history_path(ShellKind::Fish, &lookup(&e)).unwrap();
        assert_eq!(p, PathBuf::from("/xdg/fish/fish_history"));
    }

    #[test]
    fn fish_falls_back_to_home_local_share() {
        let e = env(&[("HOME", "/h")]);
        let p = resolve_history_path(ShellKind::Fish, &lookup(&e)).unwrap();
        assert_eq!(p, PathBuf::from("/h/.local/share/fish/fish_history"));
    }

    #[test]
    fn fish_ignores_empty_xdg_data_home() {
        let e = env(&[("XDG_DATA_HOME", ""), ("HOME", "/h")]);
        let p = resolve_history_path(ShellKind::Fish, &lookup(&e)).unwrap();
        assert_eq!(p, PathBuf::from("/h/.local/share/fish/fish_history"));
    }

    #[test]
    fn other_shell_kind_returns_none() {
        let e = env(&[("HOME", "/h"), ("HISTFILE", "/x")]);
        assert!(resolve_history_path(ShellKind::Other, &lookup(&e)).is_none());
    }

    // ---------- parse_bash_history ----------

    #[test]
    fn bash_plain_one_command_per_line() {
        let content = "ls\ncat foo\necho hi\n";
        assert_eq!(
            parse_bash_history(content),
            vec!["ls", "cat foo", "echo hi"]
        );
    }

    #[test]
    fn bash_skips_timestamp_comment_lines() {
        let content = "#1700000000\nls\n#1700000005\ncat foo\n";
        assert_eq!(parse_bash_history(content), vec!["ls", "cat foo"]);
    }

    #[test]
    fn bash_skips_empty_lines() {
        let content = "\nls\n\n\ncat foo\n\n";
        assert_eq!(parse_bash_history(content), vec!["ls", "cat foo"]);
    }

    #[test]
    fn bash_empty_input_yields_empty_vec() {
        assert_eq!(parse_bash_history(""), [] as [String; 0]);
        assert_eq!(parse_bash_history("\n\n\n"), [] as [String; 0]);
    }

    // ---------- parse_zsh_history ----------

    #[test]
    fn zsh_plain_format() {
        let content = "ls\ncat foo\n";
        assert_eq!(parse_zsh_history(content), vec!["ls", "cat foo"]);
    }

    #[test]
    fn zsh_extended_format() {
        let content = ": 1700000000:0;ls\n: 1700000005:2;cat foo\n";
        assert_eq!(parse_zsh_history(content), vec!["ls", "cat foo"]);
    }

    #[test]
    fn zsh_extended_with_semicolons_in_command() {
        let content = ": 1700000000:0;echo hi; echo bye\n";
        // Split on first `;` only -- the rest of the command is preserved.
        assert_eq!(parse_zsh_history(content), vec!["echo hi; echo bye"]);
    }

    #[test]
    fn zsh_mixed_plain_and_extended() {
        let content = ": 1700000000:0;ls\nplain command\n: 1700000005:0;echo done\n";
        assert_eq!(
            parse_zsh_history(content),
            vec!["ls", "plain command", "echo done"]
        );
    }

    #[test]
    fn zsh_skips_empty_lines() {
        let content = "\n: 1700000000:0;ls\n\n";
        assert_eq!(parse_zsh_history(content), vec!["ls"]);
    }

    #[test]
    fn zsh_extended_with_empty_command_is_dropped() {
        // ": <ts>:<dur>;" with no command after the semicolon
        let content = ": 1700000000:0;\n: 1700000005:0;real cmd\n";
        assert_eq!(parse_zsh_history(content), vec!["real cmd"]);
    }

    #[test]
    fn zsh_multi_line_command_reassembled_in_extended_format() {
        // zsh stores `echo first \<NL>second` as two physical lines where
        // the first ends with an unescaped backslash.  Without reassembly
        // `second` shows up as a phantom history entry.
        let content = ": 1700000000:0;echo first \\\nsecond\n";
        assert_eq!(parse_zsh_history(content), vec!["echo first second"]);
    }

    #[test]
    fn zsh_multi_line_command_three_lines_reassembled() {
        // Chained continuations: every line except the last ends with
        // a backslash.  All three pieces should collapse into one entry
        // joined by single spaces.
        let content = ": 1700000000:0;for i in 1 2 3\\\ndo echo $i\\\ndone\n";
        assert_eq!(
            parse_zsh_history(content),
            vec!["for i in 1 2 3 do echo $i done"]
        );
    }

    #[test]
    fn zsh_multi_line_command_eof_mid_continuation_salvaged() {
        // File ends with a trailing-backslash line and no follow-up.
        // Rather than discard the partial command, salvage what we have
        // so the user still sees the start in the palette.
        let content = ": 1700000000:0;echo unfinished\\\n";
        assert_eq!(parse_zsh_history(content), vec!["echo unfinished"]);
    }

    #[test]
    fn zsh_multi_line_continuation_leading_whitespace_trimmed() {
        // Continuation lines indented for readability should not carry
        // their leading whitespace into the reassembled command.
        let content = ": 1700000000:0;echo first\\\n  indented_part\n";
        assert_eq!(parse_zsh_history(content), vec!["echo first indented_part"]);
    }

    // ---------- parse_fish_history ----------

    #[test]
    fn fish_basic_cmd_blocks() {
        let content = "- cmd: ls -la\n  when: 1700000000\n- cmd: cat foo\n  when: 1700000010\n";
        assert_eq!(parse_fish_history(content), vec!["ls -la", "cat foo"]);
    }

    #[test]
    fn fish_with_paths_ignored() {
        let content = "- cmd: ls\n  when: 1700000000\n  paths:\n    - /tmp\n    - /home\n- cmd: cat\n  when: 1700000001\n";
        assert_eq!(parse_fish_history(content), vec!["ls", "cat"]);
    }

    #[test]
    fn fish_decodes_newline_escapes() {
        let content = "- cmd: echo a\\nb\n  when: 1\n";
        assert_eq!(parse_fish_history(content), vec!["echo a\nb"]);
    }

    #[test]
    fn fish_decodes_tab_and_backslash_escapes() {
        let content = "- cmd: printf a\\tb\\\\c\n  when: 1\n";
        assert_eq!(parse_fish_history(content), vec!["printf a\tb\\c"]);
    }

    #[test]
    fn fish_passes_through_unknown_escapes() {
        let content = "- cmd: echo \\q\n  when: 1\n";
        assert_eq!(parse_fish_history(content), vec!["echo \\q"]);
    }

    #[test]
    fn fish_trailing_backslash_preserved() {
        let content = "- cmd: foo\\\n  when: 1\n";
        assert_eq!(parse_fish_history(content), vec!["foo\\"]);
    }

    #[test]
    fn fish_empty_input_yields_empty_vec() {
        assert_eq!(parse_fish_history(""), [] as [String; 0]);
    }

    // ---------- load_for_program (end-to-end via TempDir) ----------

    #[test]
    fn load_for_program_reads_bash_history() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let hist = tmp.path().join(".bash_history");
        std::fs::write(&hist, "ls\necho hi\n").expect("write");
        let e = env(&[("HOME", tmp.path().to_str().expect("utf8"))]);
        let v = load_for_program(Path::new("/bin/bash"), &lookup(&e));
        assert_eq!(v, vec!["ls", "echo hi"]);
    }

    #[test]
    fn load_for_program_reads_zsh_with_histfile_env() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let hist = tmp.path().join("custom_zhist");
        std::fs::write(&hist, ": 1700000000:0;cd /tmp\nls\n").expect("write");
        let e = env(&[("HISTFILE", hist.to_str().expect("utf8"))]);
        let v = load_for_program(Path::new("/usr/bin/zsh"), &lookup(&e));
        assert_eq!(v, vec!["cd /tmp", "ls"]);
    }

    #[test]
    fn load_for_program_reads_fish_history() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let fish_dir = tmp.path().join("fish");
        std::fs::create_dir_all(&fish_dir).expect("mkdir");
        let hist = fish_dir.join("fish_history");
        std::fs::write(&hist, "- cmd: ls\n  when: 1\n- cmd: cat foo\n  when: 2\n").expect("write");
        let e = env(&[("XDG_DATA_HOME", tmp.path().to_str().expect("utf8"))]);
        let v = load_for_program(Path::new("/usr/bin/fish"), &lookup(&e));
        assert_eq!(v, vec!["ls", "cat foo"]);
    }

    #[test]
    fn load_for_program_returns_empty_for_other_shell() {
        let e = env(&[("HOME", "/anything")]);
        assert_eq!(
            load_for_program(Path::new("/bin/sh"), &lookup(&e)),
            [] as [String; 0]
        );
        assert_eq!(
            load_for_program(Path::new("/usr/bin/python"), &lookup(&e)),
            [] as [String; 0]
        );
    }

    #[test]
    fn load_for_program_returns_empty_when_file_missing() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        // No history file created.
        let e = env(&[("HOME", tmp.path().to_str().expect("utf8"))]);
        let v = load_for_program(Path::new("/bin/bash"), &lookup(&e));
        assert_eq!(v, [] as [String; 0]);
    }

    #[test]
    fn load_for_program_caps_at_history_seed_cap() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let hist = tmp.path().join(".bash_history");
        // Write 1500 lines; expect only the last 1000.
        let mut content = String::new();
        for i in 0..1500 {
            use std::fmt::Write as _;
            writeln!(content, "cmd_{i}").expect("write to String");
        }
        std::fs::write(&hist, &content).expect("write");
        let e = env(&[("HOME", tmp.path().to_str().expect("utf8"))]);
        let v = load_for_program(Path::new("/bin/bash"), &lookup(&e));
        assert_eq!(v.len(), HISTORY_SEED_CAP);
        // The first kept entry is cmd_500 (1500 - 1000 = 500).
        assert_eq!(v.first().map(String::as_str), Some("cmd_500"));
        assert_eq!(v.last().map(String::as_str), Some("cmd_1499"));
    }

    #[test]
    fn load_for_program_returns_empty_when_home_unset_for_bash() {
        let e = env(&[]);
        assert_eq!(
            load_for_program(Path::new("/bin/bash"), &lookup(&e)),
            [] as [String; 0]
        );
    }

    #[test]
    fn load_for_program_zsh_history_with_invalid_utf8_bytes_is_lossy_not_dropped() {
        // Regression for the warning observed at pane spawn:
        //
        //   shell_history: failed to read "~/.zsh_history":
        //     stream did not contain valid UTF-8
        //
        // zsh stores metafied bytes for any byte >= 0x80 (and bash will
        // faithfully record arbitrary bytes the user typed).  A strict
        // `read_to_string` rejects the entire file on the first stray
        // byte, dropping every valid entry above and below.  We now
        // decode lossily so valid entries survive; the offending bytes
        // become U+FFFD inside their own entry.
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let hist = tmp.path().join("zhist_with_bad_bytes");
        // Three zsh-extended-format entries: valid, invalid byte, valid.
        // 0xC3 0x28 is an invalid UTF-8 continuation sequence.
        let mut bytes: Vec<u8> = Vec::new();
        bytes.extend_from_slice(b": 1700000000:0;echo first\n");
        bytes.extend_from_slice(b": 1700000001:0;echo ");
        bytes.push(0xC3);
        bytes.push(0x28);
        bytes.extend_from_slice(b"middle\n");
        bytes.extend_from_slice(b": 1700000002:0;echo last\n");
        std::fs::write(&hist, &bytes).expect("write");
        let e = env(&[("HISTFILE", hist.to_str().expect("utf8"))]);
        let v = load_for_program(Path::new("/usr/bin/zsh"), &lookup(&e));
        // First and last entries must survive verbatim; middle entry
        // exists in some U+FFFD-substituted form (we don't assert its
        // exact text -- the point is the file no longer drops to []).
        assert_eq!(v.first().map(String::as_str), Some("echo first"));
        assert_eq!(v.last().map(String::as_str), Some("echo last"));
        assert_eq!(v.len(), 3, "all three entries should load, got {v:?}");
    }

    // ---------- spawn_loader (end-to-end) ----------

    /// A wake closure for a loader, plus the receiver that observes it.
    fn completion_signal() -> (
        impl FnOnce() + Send + 'static,
        std::sync::mpsc::Receiver<()>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        (
            move || {
                let _ = tx.send(());
            },
            rx,
        )
    }

    /// Block until the loader has published.  The wake runs after the
    /// publication; if the thread fails to spawn or panics, the closure and
    /// its sender are dropped, so `recv` returns an error instead of
    /// hanging.  No deadline is needed, and a wall-clock one would only make
    /// the test fail on a loaded machine where the thread is slow to run.
    fn wait_for_loader(rx: &std::sync::mpsc::Receiver<()>) {
        rx.recv()
            .expect("the loader thread exited without publishing");
    }

    #[test]
    fn spawn_loader_populates_slot() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let hist = tmp.path().join(".bash_history");
        std::fs::write(&hist, "alpha\nbeta\n").expect("write");
        let env_snapshot: HashMap<String, String> = std::iter::once((
            "HOME".to_owned(),
            tmp.path().to_str().expect("utf8").to_owned(),
        ))
        .collect();
        let slot: SharedSeededHistory = new_seeded_history();
        let (wake, done) = completion_signal();
        spawn_loader(
            PathBuf::from("/bin/bash"),
            env_snapshot,
            Arc::clone(&slot),
            wake,
        );
        wait_for_loader(&done);
        let loaded = slot.load_full();
        assert_eq!(loaded.seq, SEED_SEQ_ENV);
        assert_eq!(
            loaded.entries.as_ref(),
            &vec!["alpha".to_owned(), "beta".to_owned()]
        );
    }

    #[test]
    fn spawn_loader_populates_empty_for_unknown_shell() {
        let env_snapshot: HashMap<String, String> = HashMap::new();
        let slot: SharedSeededHistory = new_seeded_history();
        // The initial slot is already empty at the env sequence, so an
        // empty result would pass even if the loader never ran.  Seed it
        // with a stale entry so only the loader's own empty publication
        // can make the assertions below hold.
        publish_seeded(&slot, SEED_SEQ_ENV, vec!["stale".to_owned()]);
        let (wake, done) = completion_signal();
        spawn_loader(
            PathBuf::from("/usr/bin/python"),
            env_snapshot,
            Arc::clone(&slot),
            wake,
        );
        wait_for_loader(&done);
        let loaded = slot.load_full();
        assert_eq!(loaded.seq, SEED_SEQ_ENV);
        assert!(loaded.entries.is_empty());
    }

    // ---------- wake after publication ----------

    /// The wake must run after the slot holds the loaded entries: a window
    /// woken before the publication would redraw the palette still empty and
    /// then have nothing to make it draw again.
    #[test]
    fn spawn_loader_wakes_after_publishing() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join(".bash_history"), "alpha\n").expect("write");
        let env_snapshot: HashMap<String, String> = std::iter::once((
            "HOME".to_owned(),
            tmp.path().to_str().expect("utf8").to_owned(),
        ))
        .collect();
        let slot: SharedSeededHistory = new_seeded_history();
        let seen_by_wake = Arc::clone(&slot);
        let (tx, rx) = std::sync::mpsc::channel();
        spawn_loader(
            PathBuf::from("/bin/bash"),
            env_snapshot,
            Arc::clone(&slot),
            move || {
                let _ = tx.send(seen_by_wake.load_full());
            },
        );
        let at_wake = rx.recv().expect("the loader must call its wake");
        assert_eq!(at_wake.entries.as_ref(), &vec!["alpha".to_owned()]);
    }

    #[test]
    fn spawn_loader_wakes_even_when_it_loads_nothing() {
        // A shell with no history still publishes (empty) and wakes: the
        // palette may have been opened while the load was in flight.
        let slot: SharedSeededHistory = new_seeded_history();
        let (tx, rx) = std::sync::mpsc::channel();
        spawn_loader(
            PathBuf::from("/usr/bin/python"),
            HashMap::<String, String>::new(),
            slot,
            move || {
                let _ = tx.send(());
            },
        );
        rx.recv().expect("the loader must call its wake");
    }

    #[test]
    fn spawn_loader_with_path_wakes_after_publishing() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let hist = tmp.path().join(".bash_history");
        std::fs::write(&hist, "from-osc\n").expect("write");
        let slot: SharedSeededHistory = new_seeded_history();
        let seen_by_wake = Arc::clone(&slot);
        let (tx, rx) = std::sync::mpsc::channel();
        spawn_loader_with_path(
            PathBuf::from("/bin/bash"),
            hist,
            Arc::clone(&slot),
            move || {
                let _ = tx.send(seen_by_wake.load_full());
            },
        );
        let at_wake = rx.recv().expect("the loader must call its wake");
        assert_eq!(at_wake.seq, SEED_SEQ_OSC);
        assert_eq!(at_wake.entries.as_ref(), &vec!["from-osc".to_owned()]);
    }

    /// A loader that finishes before the window's first frame has no proxy to
    /// wake; it must neither panic nor block (the first frame reads the slot).
    #[test]
    fn repaint_wake_without_a_proxy_is_a_no_op() {
        let handle = Arc::new(std::sync::OnceLock::new());
        let wake = repaint_wake(handle);
        wake();
    }

    // ---------- spawn_loader_with_path (OSC 1338-driven) ----------

    #[test]
    fn spawn_loader_with_path_uses_explicit_path_and_publishes_at_seq_osc() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let hist = tmp.path().join(".bash_history");
        std::fs::write(&hist, "from-osc-only\n").expect("write");
        let slot: SharedSeededHistory = new_seeded_history();
        let (wake, done) = completion_signal();
        spawn_loader_with_path(PathBuf::from("/bin/bash"), hist, Arc::clone(&slot), wake);
        wait_for_loader(&done);
        let loaded = slot.load_full();
        assert_eq!(loaded.seq, SEED_SEQ_OSC);
        assert_eq!(loaded.entries.as_ref(), &vec!["from-osc-only".to_owned()]);
    }

    #[test]
    fn spawn_loader_with_path_overrides_earlier_env_load() {
        // Simulate the OSC arriving after the env-derived load: the
        // env loader publishes seq=0 first, then the OSC loader
        // publishes seq=1.  After both, we expect seq=1's entries.
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let env_hist = tmp.path().join(".bash_history");
        std::fs::write(&env_hist, "env-entry\n").expect("write");
        let osc_dir = tmp.path().join("osc");
        std::fs::create_dir(&osc_dir).expect("mkdir");
        let osc_hist = osc_dir.join(".bash_history");
        std::fs::write(&osc_hist, "osc-entry\n").expect("write");
        let slot: SharedSeededHistory = new_seeded_history();

        // Env load first.
        let env_snapshot: HashMap<String, String> = std::iter::once((
            "HOME".to_owned(),
            tmp.path().to_str().expect("utf8").to_owned(),
        ))
        .collect();
        let (env_wake, env_done) = completion_signal();
        spawn_loader(
            PathBuf::from("/bin/bash"),
            env_snapshot,
            Arc::clone(&slot),
            env_wake,
        );
        wait_for_loader(&env_done);

        // OSC load second.
        let (osc_wake, osc_done) = completion_signal();
        spawn_loader_with_path(
            PathBuf::from("/bin/bash"),
            osc_hist,
            Arc::clone(&slot),
            osc_wake,
        );
        wait_for_loader(&osc_done);
        let loaded = slot.load_full();
        assert_eq!(loaded.seq, SEED_SEQ_OSC);
        assert_eq!(loaded.entries.as_ref(), &vec!["osc-entry".to_owned()]);
    }

    #[test]
    fn spawn_loader_with_path_does_not_lose_to_late_env_load() {
        // The contract: even if the env-derived loader finishes _after_
        // the OSC loader, the OSC value must remain (CAS rejects the
        // stale env publication).  We exercise this by publishing the
        // OSC value first, then directly calling the env-publication
        // helper and observing the slot state afterwards.
        let osc_entries = vec!["osc-entry".to_owned()];
        let env_entries = vec!["stale-env-entry".to_owned()];
        let slot: SharedSeededHistory = new_seeded_history();
        publish_seeded(&slot, SEED_SEQ_OSC, osc_entries.clone());
        publish_seeded(&slot, SEED_SEQ_ENV, env_entries);
        let loaded = slot.load_full();
        assert_eq!(loaded.seq, SEED_SEQ_OSC);
        assert_eq!(loaded.entries.as_ref(), &osc_entries);
    }

    #[test]
    fn publish_seeded_same_seq_overwrites() {
        // Same-priority publication is allowed (the second loader's
        // result is at least as fresh as the first).
        let slot: SharedSeededHistory = new_seeded_history();
        publish_seeded(&slot, SEED_SEQ_ENV, vec!["first".to_owned()]);
        publish_seeded(&slot, SEED_SEQ_ENV, vec!["second".to_owned()]);
        let loaded = slot.load_full();
        assert_eq!(loaded.seq, SEED_SEQ_ENV);
        assert_eq!(loaded.entries.as_ref(), &vec!["second".to_owned()]);
    }

    // ---------- parser_kind_from_path ----------

    #[test]
    fn parser_kind_from_path_recognises_known_basenames() {
        assert_eq!(
            parser_kind_from_path(Path::new("/x/.bash_history")),
            ShellKind::Bash
        );
        assert_eq!(
            parser_kind_from_path(Path::new("/x/.zsh_history")),
            ShellKind::Zsh
        );
        assert_eq!(
            parser_kind_from_path(Path::new("/x/fish_history")),
            ShellKind::Fish
        );
        assert_eq!(
            parser_kind_from_path(Path::new("/x/.zhistory")),
            ShellKind::Zsh
        );
        assert_eq!(
            parser_kind_from_path(Path::new("/x/.histfile")),
            ShellKind::Zsh
        );
    }

    #[test]
    fn parser_kind_from_path_returns_other_for_unknown() {
        assert_eq!(
            parser_kind_from_path(Path::new("/x/random_file")),
            ShellKind::Other
        );
        assert_eq!(parser_kind_from_path(Path::new("/")), ShellKind::Other);
    }

    #[test]
    fn spawn_loader_with_path_uses_basename_when_program_is_other() {
        // Program is unrecognised (`/bin/sh`) but the path's basename
        // hints at zsh -- the OSC loader should still parse it.
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let hist = tmp.path().join(".zsh_history");
        std::fs::write(&hist, ": 1700000000:0;ls\n").expect("write");
        let slot: SharedSeededHistory = new_seeded_history();
        let (wake, done) = completion_signal();
        spawn_loader_with_path(PathBuf::from("/bin/sh"), hist, Arc::clone(&slot), wake);
        wait_for_loader(&done);
        let loaded = slot.load_full();
        assert_eq!(loaded.entries.as_ref(), &vec!["ls".to_owned()]);
    }

    // ---------- load_from_path hardening ----------

    #[test]
    fn osc_load_normal_zsh_history_still_loads() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let hist = tmp.path().join(".zsh_history");
        std::fs::write(&hist, ": 1700000000:0;ls\necho hi\n").expect("write");
        let v = load_from_path(Path::new("/bin/zsh"), &hist);
        assert_eq!(v, vec!["ls", "echo hi"]);
    }

    #[cfg(unix)]
    #[test]
    fn osc_load_refuses_a_relative_path() {
        use std::path::Component;

        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let hist = tmp.path().join(".zsh_history");
        std::fs::write(&hist, ": 1700000000:0;ls\n").expect("write");
        // Control: the absolute path loads.
        assert_eq!(load_from_path(Path::new("/bin/zsh"), &hist), vec!["ls"]);

        // The same file named relative to the process's working directory
        // (`../../tmp/...`), so it would be read if relativity were allowed.
        let cwd = std::env::current_dir().expect("cwd");
        let mut relative = PathBuf::new();
        for _ in cwd
            .components()
            .filter(|c| matches!(c, Component::Normal(_)))
        {
            relative.push("..");
        }
        relative.push(hist.strip_prefix("/").unwrap_or(&hist));
        assert!(relative.is_relative());
        assert!(
            relative.is_file(),
            "test setup: {relative:?} must resolve to the history file"
        );
        assert_eq!(
            load_from_path(Path::new("/bin/zsh"), &relative),
            [] as [String; 0]
        );
        // A bare file name is relative too.
        assert_eq!(
            load_from_path(Path::new("/bin/zsh"), Path::new(".zsh_history")),
            [] as [String; 0]
        );
    }

    #[test]
    fn osc_load_accepts_zhistory_and_histfile_for_zsh() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        for name in [".zhistory", ".histfile"] {
            let hist = tmp.path().join(name);
            std::fs::write(&hist, ": 1700000000:0;from-osc\n").expect("write");
            let v = load_from_path(Path::new("/bin/zsh"), &hist);
            assert_eq!(v, vec!["from-osc"], "{name} must load");
        }
    }

    #[test]
    fn osc_load_refuses_non_history_basename_even_for_a_known_shell() {
        // A readable file that is not a history file (an SSH key, say) must
        // not become palette entries just because the pane runs zsh.
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let secret = tmp.path().join("id_ed25519");
        std::fs::write(&secret, "not-a-history-file\nsecret material\n").expect("write");
        for program in ["/bin/zsh", "/bin/bash", "/usr/bin/fish", "/bin/sh"] {
            assert_eq!(
                load_from_path(Path::new(program), &secret),
                [] as [String; 0],
                "program {program}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn osc_load_dev_zero_yields_nothing() {
        // Basename `zero` is not allow-listed, so this is refused before any
        // read; the unbounded-allocation trigger from the advisory.
        assert_eq!(
            load_from_path(Path::new("/bin/zsh"), Path::new("/dev/zero")),
            [] as [String; 0]
        );
    }

    #[cfg(unix)]
    #[test]
    fn osc_load_fifo_with_allowed_basename_yields_nothing_without_hanging() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let fifo = tmp.path().join(".zsh_history");
        // mkfifo is part of coreutils on every supported unix; a missing or
        // failing one must fail this test loudly rather than skip it.
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo must be installed (coreutils) to test FIFO handling");
        assert!(status.success(), "mkfifo {fifo:?} failed: {status}");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(load_from_path(Path::new("/bin/zsh"), &fifo));
        });
        let v = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("OSC load of a FIFO must not block");
        assert_eq!(v, [] as [String; 0]);
    }

    #[cfg(unix)]
    #[test]
    fn osc_load_refuses_symlink_with_allowed_basename() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let target = tmp.path().join("id_ed25519");
        std::fs::write(&target, "secret line\n").expect("write");
        let link = tmp.path().join(".zsh_history");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        assert_eq!(
            load_from_path(Path::new("/bin/zsh"), &link),
            [] as [String; 0]
        );
    }

    #[cfg(unix)]
    #[test]
    fn env_load_follows_symlinked_history_file() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let target = tmp.path().join("real_history");
        std::fs::write(&target, "ls\n").expect("write");
        let link = tmp.path().join(".bash_history");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        let e = env(&[("HOME", tmp.path().to_str().expect("utf8"))]);
        assert_eq!(
            load_for_program(Path::new("/bin/bash"), &lookup(&e)),
            ["ls"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn env_load_of_dev_zero_histfile_yields_nothing() {
        let e = env(&[("HISTFILE", "/dev/zero")]);
        assert_eq!(
            load_for_program(Path::new("/bin/zsh"), &lookup(&e)),
            [] as [String; 0]
        );
    }

    #[test]
    fn osc_reload_decisions_log_path_lengths_not_paths() {
        let path = PathBuf::from("/tmp/SECRETSECRET_history");
        let decisions = [
            (
                OscReloadDecision::SpawnLoad {
                    program: PathBuf::from("/bin/zsh"),
                    path: path.clone(),
                },
                "OSC 1338 reload",
            ),
            (
                OscReloadDecision::NoProgramAvailable { new_path: path },
                "no resolved shell program",
            ),
            (OscReloadDecision::Cleared, "HISTFILE cleared"),
        ];
        for (decision, expected) in &decisions {
            let logged = freminal_terminal_emulator::log_capture::capture(|| {
                log_osc_reload_decision(7, decision);
            });
            assert!(
                logged.iter().any(|(_, text)| text.contains(expected)),
                "{decision:?} should log {expected:?}: {logged:?}"
            );
            for (level, text) in &logged {
                assert!(
                    !text.contains("SECRET"),
                    "the path leaked into a {level} log line: {text}"
                );
            }
        }
    }

    // ---------- classify_osc_reload ----------

    #[test]
    fn classify_osc_reload_no_change_when_paths_equal_some() {
        let p = PathBuf::from("/h/.zsh_history");
        let d = classify_osc_reload(
            Some(Path::new("/bin/zsh")),
            Some(p.as_path()),
            Some(p.as_path()),
        );
        assert_eq!(d, OscReloadDecision::NoChange);
    }

    #[test]
    fn classify_osc_reload_no_change_when_both_none() {
        let d = classify_osc_reload(Some(Path::new("/bin/zsh")), None, None);
        assert_eq!(d, OscReloadDecision::NoChange);
    }

    #[test]
    fn classify_osc_reload_spawn_on_initial_some_with_program() {
        let prog = PathBuf::from("/bin/zsh");
        let path = PathBuf::from("/h/.zsh_history");
        let d = classify_osc_reload(Some(prog.as_path()), Some(path.as_path()), None);
        assert_eq!(
            d,
            OscReloadDecision::SpawnLoad {
                program: prog,
                path,
            }
        );
    }

    #[test]
    fn classify_osc_reload_spawn_on_path_change_with_program() {
        let prog = PathBuf::from("/bin/zsh");
        let old = PathBuf::from("/h/.zsh_history");
        let new = PathBuf::from("/custom/zhist");
        let d = classify_osc_reload(
            Some(prog.as_path()),
            Some(new.as_path()),
            Some(old.as_path()),
        );
        assert_eq!(
            d,
            OscReloadDecision::SpawnLoad {
                program: prog,
                path: new,
            }
        );
    }

    #[test]
    fn classify_osc_reload_no_program_when_program_unset() {
        let path = PathBuf::from("/h/.zsh_history");
        let d = classify_osc_reload(None, Some(path.as_path()), None);
        assert_eq!(d, OscReloadDecision::NoProgramAvailable { new_path: path });
    }

    #[test]
    fn classify_osc_reload_cleared_when_some_to_none() {
        let old = PathBuf::from("/h/.zsh_history");
        let d = classify_osc_reload(Some(Path::new("/bin/zsh")), None, Some(old.as_path()));
        assert_eq!(d, OscReloadDecision::Cleared);
    }

    // ---------- terminal-supplied paths never reach the log ----------

    const MARKER: &str = "SECRETSECRET";

    /// Run `load_from_path` for `path`, returning its captured log lines.
    fn logs_of_osc_load(path: &Path) -> Vec<freminal_terminal_emulator::log_capture::Captured> {
        freminal_terminal_emulator::log_capture::capture(|| {
            let _ = load_from_path(Path::new("/bin/bash"), path);
        })
    }

    fn assert_marker_free_and_logged(
        logged: &[freminal_terminal_emulator::log_capture::Captured],
        expected_message: &str,
    ) {
        for (level, text) in logged {
            assert!(
                !text.contains(MARKER),
                "the path leaked into a {level} log line: {text}"
            );
        }
        assert!(
            logged
                .iter()
                .any(|(_, text)| text.contains(expected_message)),
            "no log line says {expected_message:?}: {logged:?}"
        );
    }

    #[test]
    fn osc_load_of_a_missing_file_does_not_log_the_path() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = tmp.path().join(MARKER).join(".bash_history");
        assert_marker_free_and_logged(&logs_of_osc_load(&path), "no file at path");
    }

    #[test]
    fn osc_load_of_a_refused_file_does_not_log_the_path() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        // A directory with an allow-listed name is not a regular file, so the
        // read is refused.
        let path = tmp.path().join(MARKER).join(".bash_history");
        std::fs::create_dir_all(&path).expect("mkdir");
        assert_marker_free_and_logged(&logs_of_osc_load(&path), "refused to read path");
    }

    #[test]
    fn osc_load_of_a_skipped_path_does_not_log_the_path() {
        let relative = PathBuf::from(format!("{MARKER}/.bash_history"));
        assert_marker_free_and_logged(&logs_of_osc_load(&relative), "is not an absolute path");

        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let unknown = tmp.path().join(MARKER).join("not_a_history_file");
        assert_marker_free_and_logged(&logs_of_osc_load(&unknown), "is not a known");
    }

    #[test]
    fn osc_load_of_a_readable_file_does_not_log_the_path() {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let dir = tmp.path().join(MARKER);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join(".bash_history");
        std::fs::write(&path, "ls\n").expect("write");
        assert_marker_free_and_logged(&logs_of_osc_load(&path), "entries from path");
    }
}
