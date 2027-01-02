// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::hash::{Hash as _, Hasher as _};

use freminal_common::args::Args;
use freminal_common::config::StartupConfig;
use tracing::{error, warn};

use super::FreminalGui;
use super::restored_session::ClosingSave;
use super::session_backup::SessionFile;
use super::window;

/// Where the first window's tabs come from.
///
/// One decision, shared by the check that gates spawning a default pane and by
/// the code that loads the layout, so the two cannot disagree.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum StartupSource<'a> {
    /// The layout named by `--layout`.  The trailing command-line arguments are
    /// the layout's positionals (`$1`, `$2`), never a command.
    ExplicitLayout {
        /// The `--layout` value: a library name or a path.
        name: &'a str,
        /// The trailing arguments, in order.
        positionals: &'a [String],
    },
    /// The layout named by `[startup] layout` in the configuration.  It has no
    /// positionals.
    ConfiguredLayout(&'a str),
    /// The saved session at this path.
    SessionRestore(&'a std::path::Path),
    /// A single default pane, which runs the command-line command if there is
    /// one.
    DefaultPane,
}

/// Whether the session is auto-saved for this launch.
///
/// A launch with a command on the command line (`freminal -- vim foo`) runs a
/// one-shot program that is not meaningfully restorable, so it is not saved.
/// `--layout` positionals are not a command: `--layout dev a b` saves exactly
/// like `--layout dev`.
#[must_use]
pub(super) fn session_autosave_applies(args: &Args) -> bool {
    args.startup_command().is_none()
}

/// Decide where the first window's tabs come from.
///
/// An explicit `--layout` always applies.  A command on the command line (no
/// `--layout`) means the user asked for that program, so it skips the
/// configured layout and session restore alike and gets the default pane.
/// Otherwise the configured layout applies, then the saved session when
/// `restore_last_session` is on and `--working-directory` was not given.
///
/// `saved_session` is the path of the saved session file when it exists.
#[must_use]
pub(super) fn startup_source<'a>(
    args: &'a Args,
    startup: &'a StartupConfig,
    saved_session: Option<&'a std::path::Path>,
) -> StartupSource<'a> {
    if let Some(name) = args.layout.as_deref() {
        return StartupSource::ExplicitLayout {
            name,
            positionals: args.layout_positionals(),
        };
    }
    if args.startup_command().is_some() {
        return StartupSource::DefaultPane;
    }
    if let Some(name) = startup.layout.as_deref() {
        return StartupSource::ConfiguredLayout(name);
    }
    if !startup.restore_last_session || args.working_directory.is_some() {
        return StartupSource::DefaultPane;
    }
    saved_session.map_or(StartupSource::DefaultPane, StartupSource::SessionRestore)
}

/// How often the background timer asks the GUI to re-evaluate the session for
/// auto-save.  The check is cheap when nothing changed (build + hash + compare,
/// no write), so a tight-ish minute keeps the on-disk session fresh without
/// being chatty.  Not user-configurable by design — see the module docs on
/// `last_session_fingerprint`.
pub(super) const SESSION_AUTOSAVE_INTERVAL: std::time::Duration = std::time::Duration::from_mins(1);

/// The name of the session file in the layout library directory.
const LAST_SESSION_FILE: &str = "last_session.toml";

/// Whether a layout saved by the user may be called `file_name`.
///
/// Not the session file's name: the save would replace the last session, and
/// the next auto-save would replace the layout. Case is ignored because some
/// file systems ignore it.
pub(super) const fn layout_file_name(file_name: &str) -> LayoutFileName {
    if file_name.eq_ignore_ascii_case(LAST_SESSION_FILE) {
        LayoutFileName::UsedByAutoSave
    } else {
        LayoutFileName::Free
    }
}

/// See [`layout_file_name`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LayoutFileName {
    Free,
    UsedByAutoSave,
}

impl FreminalGui {
    /// Return the path used for auto-save/restore of the last session: a
    /// file in the layout library directory, `None` when there is none.
    pub(super) fn last_session_path(&self) -> Option<std::path::PathBuf> {
        self.layout_library_dir
            .as_deref()
            .map(|d| d.join(LAST_SESSION_FILE))
    }

    /// Write the current ephemeral UI window state (currently just the
    /// Settings window geometry) to `window_state.toml`.  Failures are
    /// logged but never fatal — the worst case is that the settings window
    /// reopens at its default size and position next time.
    pub(super) fn persist_window_state(&self) {
        let Some(path) = self.window_state_path.as_deref() else {
            tracing::debug!("persist_window_state: no window state path");
            return;
        };
        if let Err(e) = self.window_state.save(path) {
            tracing::warn!(
                "persist_window_state: failed to save {}: {e}",
                path.display()
            );
        }
    }

    /// Populate `self.window_state.main_windows` from the currently-open
    /// terminal windows' tracked geometry (`last_known_size` /
    /// `last_known_position`).  The settings window is excluded.
    ///
    /// If `prioritize` is `Some(id)`, that window's geometry is placed
    /// first so it seeds the primary window on the next launch.  Used
    /// when a window is closing — the closing window is the one the user
    /// most recently interacted with, so its geometry is the best seed.
    ///
    /// Windows with no tracked geometry (e.g. freshly created, never
    /// resized on a platform where seeding is unavailable) are skipped.
    pub(super) fn snapshot_main_window_geometry(
        &mut self,
        prioritize: Option<freminal_windowing::WindowId>,
    ) {
        let settings_id = self.settings_window_id;
        let terminal_entry = |wid: freminal_windowing::WindowId, win: &window::PerWindowState| {
            if Some(wid) == settings_id {
                return None;
            }
            let size = win.last_known_size;
            let position = win.last_known_position;
            if size.is_none() && position.is_none() {
                return None;
            }
            Some(freminal_common::window_state::WindowGeometry { size, position })
        };

        let mut main_windows = Vec::with_capacity(self.windows.len());
        if let Some(first_id) = prioritize
            && let Some(win) = self.windows.get(&first_id)
            && let Some(geom) = terminal_entry(first_id, win)
        {
            main_windows.push(geom);
        }
        for (wid, win) in &self.windows {
            if prioritize == Some(*wid) {
                continue;
            }
            if let Some(geom) = terminal_entry(*wid, win) {
                main_windows.push(geom);
            }
        }
        self.window_state.main_windows = main_windows;
    }

    /// Auto-save the current session to `last_session.toml`, but only if it
    /// differs from what was last written.
    ///
    /// Runs regardless of `restore_last_session` so the on-disk session stays
    /// fresh; the flag only controls whether the saved session is reapplied on
    /// next launch.  Invoked from two places:
    /// * the periodic background timer (every [`SESSION_AUTOSAVE_INTERVAL`]),
    ///   and
    /// * window close / shutdown.
    ///
    /// Because both paths converge here, most shutdown saves are no-ops: the
    /// timer has usually already persisted the current state, so the on-disk
    /// fingerprint matches and we skip the write entirely.  That deliberately
    /// makes the shutdown write non-load-bearing — the resilience win is that
    /// we no longer depend on a synchronous write surviving a hostile teardown.
    ///
    /// Never writes a session without windows, nor over a session file that
    /// needs a copy and could not be copied.
    ///
    /// Skips saving when the user launched with an ad-hoc command
    /// (`freminal -- vim foo`; see [`session_autosave_applies`]): those panes
    /// run a one-shot program and are not meaningfully restorable.  Failures
    /// are logged but never fatal.
    ///
    /// `extra_win` is threaded straight through to [`Self::build_layout`]: it
    /// is the window that was removed from `self.windows` for the duration
    /// of the current `update()` frame (see `build_layout`'s doc comment),
    /// so passing it here is what lets a save taken *during* that window's
    /// own frame still capture that window (`QuitAll`, which
    /// must snapshot the complete topology before any window closes).
    pub(super) fn maybe_auto_save_session(&mut self, extra_win: Option<&window::PerWindowState>) {
        if !session_autosave_applies(&self.args) {
            return;
        }

        let Some(path) = self.last_session_path() else {
            error!("maybe_auto_save_session: cannot determine layout library path");
            return;
        };

        self.note_ended_panes();

        // Build the session layout and serialize it in memory so we can
        // fingerprint the exact bytes we would write.  No disk read-back: the
        // fingerprint compares against the last value *we* wrote this run.
        let layout = self.build_layout("Last Session", extra_win);
        if layout.windows.is_empty() {
            // No window could be opened. A session without windows restores
            // nothing, so saving it would only destroy the one on disk.
            tracing::debug!("no open window to save; keeping the saved session");
            return;
        }
        let toml_str = match layout.to_toml_string() {
            Ok(s) => s,
            Err(e) => {
                error!("maybe_auto_save_session: serialize failed: {e}");
                return;
            }
        };

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        toml_str.hash(&mut hasher);
        let fingerprint = hasher.finish();

        if self.last_session_fingerprint == Some(fingerprint) {
            // Nothing changed since the last write — skip the I/O entirely.
            tracing::trace!("session unchanged since last save; skipping write");
            return;
        }

        if let Some(parent) = path.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            error!("maybe_auto_save_session: cannot create layout library dir: {e}");
            return;
        }

        // Asked here rather than as it happens: if every restored pane goes, no
        // save follows and nothing needs copying.
        if self.restored_session.take_unused_ends() + self.take_waiting_session_windows() > 0 {
            self.request_session_copy();
        }
        if self.copy_session_if_needed() == SessionFile::MustStay {
            return;
        }

        match Self::atomic_write(&path, &toml_str) {
            Ok(()) => {
                self.last_session_fingerprint = Some(fingerprint);
                tracing::info!("Session auto-saved to {}", path.display());
            }
            Err(e) => {
                error!(
                    "maybe_auto_save_session: failed to write {}: {e}",
                    path.display()
                );
            }
        }
    }

    /// Record the panes whose program has just ended. A hidden window, or one
    /// drawn after this save, has not been polled yet, and its dead pane would
    /// be saved without its folder before a copy was asked for.
    fn note_ended_panes(&mut self) {
        for win in self.windows.values_mut() {
            for tab in win.tabs.iter_mut() {
                let Ok(panes) = tab.pane_tree.iter_panes_mut() else {
                    continue;
                };
                for pane in panes {
                    // Its window closes the pane at its next pass.
                    let _ = pane.poll_exit();
                    if let Some(input) = pane.ended {
                        self.restored_session.note_ended(pane.id, input);
                    }
                }
            }
        }
    }

    /// Whether the save made as the last window closes goes ahead; see
    /// [`RestoredSession::closing_save`](super::restored_session::RestoredSession::closing_save).
    pub(super) fn closing_save(&self) -> ClosingSave {
        let open = self
            .windows
            .values()
            .flat_map(|win| win.tabs.iter())
            .filter_map(|tab| tab.pane_tree.iter_panes().ok())
            .flatten()
            .map(|pane| (pane.id, pane.ended));
        let save = self.restored_session.closing_save(open);
        if save == ClosingSave::Skip {
            tracing::info!("every restored pane ended without input; keeping the saved session");
        }
        save
    }

    /// Spawn the background thread that periodically asks `update()` to
    /// re-evaluate the session for auto-save.
    ///
    /// The GUI event loop sleeps on `ControlFlow::Wait` at idle, so a timer
    /// living on the GUI thread (a per-frame elapsed check) would never fire
    /// without traffic.  Instead we mirror the PTY consumer pattern: a
    /// dedicated thread sleeps for [`SESSION_AUTOSAVE_INTERVAL`], flips the
    /// shared `session_save_due` flag, and pokes the window's
    /// [`RepaintProxy`](freminal_windowing::RepaintProxy) to wake the loop.
    /// `update()` observes the flag and calls
    /// [`Self::maybe_auto_save_session`].
    ///
    /// The thread holds only an `Arc<OnceLock<(RepaintProxy, WindowId)>>` and
    /// an `Arc<AtomicBool>` — no GUI state — so it cannot violate the
    /// single-threaded GUI invariant.  It runs for the life of the process
    /// (the proxy clone keeps the loop reachable); on process exit it is torn
    /// down with everything else.
    pub(super) fn spawn_session_autosave_timer(
        &self,
        repaint_handle: std::sync::Arc<
            std::sync::OnceLock<(
                freminal_windowing::RepaintProxy,
                freminal_windowing::WindowId,
            )>,
        >,
    ) {
        use std::sync::atomic::Ordering;

        let due = std::sync::Arc::clone(&self.session_save_due);
        std::thread::Builder::new()
            .name("session-autosave".to_owned())
            .spawn(move || {
                loop {
                    std::thread::sleep(SESSION_AUTOSAVE_INTERVAL);
                    due.store(true, Ordering::Relaxed);
                    // Wake the event loop so `update()` runs and sees the flag.
                    // If the handle is not yet initialised (first window still
                    // coming up), skip this tick's wake — the next one will
                    // catch it, and the flag is already latched.
                    if let Some((proxy, wid)) = repaint_handle.get() {
                        proxy.request_repaint(*wid);
                    }
                }
            })
            .map_or_else(
                |e| error!("failed to spawn session-autosave timer: {e}"),
                |_handle| (),
            );
    }

    /// If the background timer has requested it, re-evaluate and auto-save the
    /// session.  Called once near the top of each `update()`; cheap when the
    /// flag is clear.
    ///
    /// While the user is being asked about loading a layout read from the
    /// session file, a due save waits, and runs on the first call after the
    /// answer. Should a pane of that layout then fail to start, the file is
    /// copied before a save replaces it; a save made while the question waits
    /// would already have replaced what the user chose to load, and the copy
    /// would be of the wrong session. The saves made on quit and window close
    /// do not wait.
    pub(super) fn poll_session_autosave(&mut self) {
        if self
            .windows
            .values()
            .any(|win| win.consent.holds_session_layout())
        {
            return;
        }
        if self
            .session_save_due
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            self.maybe_auto_save_session(None);
        }
    }

    /// Resolve the path of a `--layout` or `startup.layout` name-or-path
    /// string against the layout library directory. See
    /// [`freminal_common::layout::resolve_layout_reference`].
    pub(super) fn resolve_startup_layout_path(&self, name_or_path: &str) -> std::path::PathBuf {
        freminal_common::layout::resolve_layout_reference(
            name_or_path,
            self.layout_library_dir.as_deref(),
        )
    }

    /// Whether the first window will immediately have its tabs replaced by
    /// a layout or session-restore apply.
    ///
    /// When this returns `true`, spawning a default PTY before window
    /// creation is wasteful: the pre-spawned tab would be dropped the
    /// moment `apply_layout` runs.  Callers use this to gate whether to
    /// spawn a default PTY at all for the first window.
    pub(super) fn will_layout_or_restore_apply(&self) -> bool {
        let saved_session = self.saved_session_path();
        !matches!(
            startup_source(&self.args, &self.config.startup, saved_session.as_deref()),
            StartupSource::DefaultPane
        )
    }

    /// The saved session file's path, when the file exists.
    pub(super) fn saved_session_path(&self) -> Option<std::path::PathBuf> {
        self.last_session_path().filter(|p| p.exists())
    }

    /// The directory the first window's default tab starts in, or `None` for
    /// the home directory. See [`freminal_common::args::Args::resolve_initial_cwd`].
    ///
    /// `--working-directory` goes through the same bounded check as layout
    /// directories, so a dead network mount cannot stall startup.
    pub(super) fn first_tab_cwd(&self) -> Option<std::path::PathBuf> {
        self.args
            .resolve_initial_cwd(std::env::current_dir().ok(), |dir| {
                match dir.to_str().map(super::platform::check_spawn_directory) {
                    Some(Ok(())) => true,
                    Some(Err(reason)) => {
                        warn!(
                            "--working-directory {} unusable ({reason}); ignoring it",
                            dir.display()
                        );
                        false
                    }
                    None => {
                        warn!(
                            "--working-directory {} is not valid UTF-8; ignoring it",
                            dir.display()
                        );
                        false
                    }
                }
            })
    }

    /// Make `--working-directory` the directory of every pane in a startup
    /// layout that does not name its own. A pane's own `directory` wins, and
    /// each pane's directory is still checked when it spawns.
    pub(super) fn apply_cli_working_directory(
        &self,
        layout: &mut freminal_common::layout::ResolvedLayout,
    ) {
        let Some(dir) = self.args.working_directory.as_deref() else {
            return;
        };
        if let Some(dir_str) = dir.to_str() {
            layout.fill_default_directory(dir_str);
        } else {
            warn!(
                "--working-directory {} is not valid UTF-8; layout panes use their default",
                dir.display()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::args::Args;
    use freminal_common::config::{Config, StartupConfig};

    use super::{StartupSource, session_autosave_applies, startup_source};
    use crate::gui::test_support::{gui_with_layout_library, gui_with_windows};

    fn restoring_config() -> Config {
        let mut config = Config::default();
        config.startup.restore_last_session = true;
        config.startup.layout = None;
        config
    }

    #[test]
    fn working_directory_skips_session_restore() {
        let (mut gui, _) = gui_with_windows(&restoring_config(), &[]);
        gui.args.working_directory = Some("/tmp".into());
        assert!(!gui.will_layout_or_restore_apply());
    }

    #[test]
    fn command_skips_session_restore() {
        let (mut gui, _) = gui_with_windows(&restoring_config(), &[]);
        gui.args.command = vec!["btop".to_owned()];
        assert!(!gui.will_layout_or_restore_apply());
    }

    #[test]
    fn unusable_working_directory_still_skips_session_restore() {
        let (mut gui, _) = gui_with_windows(&restoring_config(), &[]);
        gui.args.working_directory = Some("/nonexistent/freminal-test".into());
        assert!(!gui.will_layout_or_restore_apply());
    }

    #[test]
    fn first_tab_cwd_uses_usable_working_directory() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let (mut gui, _) = gui_with_windows(&Config::default(), &[]);
        gui.args.working_directory = Some(dir.path().to_path_buf());
        assert_eq!(gui.first_tab_cwd().as_deref(), Some(dir.path()));
    }

    #[test]
    fn first_tab_cwd_command_falls_back_to_launch_dir() {
        let (mut gui, _) = gui_with_windows(&Config::default(), &[]);
        gui.args.working_directory = Some("/nonexistent/freminal-test".into());
        gui.args.command = vec!["nvim".to_owned(), "notes.md".to_owned()];
        assert_eq!(gui.first_tab_cwd(), std::env::current_dir().ok());
    }

    #[test]
    fn first_tab_cwd_shell_falls_back_to_default() {
        let (mut gui, _) = gui_with_windows(&Config::default(), &[]);
        gui.args.working_directory = Some("/nonexistent/freminal-test".into());
        assert_eq!(gui.first_tab_cwd(), None);
    }

    #[test]
    fn startup_layout_panes_without_directory_get_working_directory() {
        const LAYOUT: &str = r#"
[layout]
name = "Two"

[[tabs]]

  [[tabs.panes]]
  id = "root"
  split = "vertical"

  [[tabs.panes]]
  id = "own"
  parent = "root"
  position = "first"
  directory = "/own"

  [[tabs.panes]]
  id = "none"
  parent = "root"
  position = "second"
"#;
        let mut layout = freminal_common::layout::Layout::from_str_content(
            std::path::Path::new("two.toml"),
            LAYOUT,
        )
        .expect("parse")
        .resolve()
        .expect("resolve");
        let (mut gui, _) = gui_with_windows(&Config::default(), &[]);
        gui.args.working_directory = Some("/cli".into());
        gui.apply_cli_working_directory(&mut layout);

        let Some(freminal_common::layout::ResolvedNode::Split { first, second, .. }) =
            &layout.windows[0].tabs[0].root
        else {
            panic!("expected a split root");
        };
        let dir = |node: &freminal_common::layout::ResolvedNode| match node {
            freminal_common::layout::ResolvedNode::Leaf(l) => l.directory.clone(),
            freminal_common::layout::ResolvedNode::Split { .. } => panic!("expected a leaf"),
        };
        assert_eq!(dir(first).as_deref(), Some("/own"));
        assert_eq!(dir(second).as_deref(), Some("/cli"));
    }

    #[test]
    fn explicit_layout_applies_with_working_directory() {
        let (mut gui, _) = gui_with_windows(&restoring_config(), &[]);
        gui.args.working_directory = Some("/tmp".into());
        gui.args.layout = Some("dev".to_owned());
        assert!(gui.will_layout_or_restore_apply());
    }

    fn parsed_args(argv: &[&str]) -> Args {
        use clap::Parser as _;
        Args::parse_from(argv).with_execute_folded()
    }

    /// A `[startup]` section with `layout` (if any) and session restore on.
    fn startup_restoring(layout: Option<&str>) -> StartupConfig {
        StartupConfig {
            layout: layout.map(str::to_owned),
            restore_last_session: true,
        }
    }

    /// A `[startup]` section with `layout` (if any) and session restore off.
    fn startup_not_restoring(layout: Option<&str>) -> StartupConfig {
        StartupConfig {
            layout: layout.map(str::to_owned),
            restore_last_session: false,
        }
    }

    const SAVED: &str = "/saved/last_session.toml";

    fn saved_session() -> &'static std::path::Path {
        std::path::Path::new(SAVED)
    }

    #[test]
    fn command_with_configured_layout_skips_the_layout() {
        let args = parsed_args(&["freminal", "-e", "btop"]);
        let startup = startup_restoring(Some("dev"));
        assert_eq!(
            startup_source(&args, &startup, Some(saved_session())),
            StartupSource::DefaultPane
        );
    }

    #[test]
    fn positional_command_with_configured_layout_skips_the_layout() {
        let args = parsed_args(&["freminal", "btop"]);
        let startup = startup_not_restoring(Some("dev"));
        assert_eq!(
            startup_source(&args, &startup, None),
            StartupSource::DefaultPane
        );
    }

    #[test]
    fn explicit_layout_takes_the_trailing_arguments_as_positionals() {
        let args = parsed_args(&["freminal", "--layout", "dev", "a", "b"]);
        let startup = startup_restoring(Some("configured"));
        assert_eq!(
            startup_source(&args, &startup, Some(saved_session())),
            StartupSource::ExplicitLayout {
                name: "dev",
                positionals: &["a".to_owned(), "b".to_owned()],
            }
        );
    }

    #[test]
    fn explicit_layout_without_trailing_arguments_has_no_positionals() {
        let args = parsed_args(&["freminal", "--layout", "dev"]);
        let startup = startup_not_restoring(None);
        assert_eq!(
            startup_source(&args, &startup, None),
            StartupSource::ExplicitLayout {
                name: "dev",
                positionals: &[],
            }
        );
    }

    #[test]
    fn explicit_layout_source_is_chosen_with_working_directory() {
        let args = parsed_args(&["freminal", "--layout", "dev", "--working-directory", "/tmp"]);
        let startup = startup_restoring(None);
        assert!(matches!(
            startup_source(&args, &startup, Some(saved_session())),
            StartupSource::ExplicitLayout { name: "dev", .. }
        ));
    }

    #[test]
    fn configured_layout_applies_without_a_command() {
        let args = parsed_args(&["freminal"]);
        let startup = startup_restoring(Some("dev"));
        assert_eq!(
            startup_source(&args, &startup, Some(saved_session())),
            StartupSource::ConfiguredLayout("dev")
        );
    }

    #[test]
    fn configured_layout_applies_with_working_directory() {
        let args = parsed_args(&["freminal", "--working-directory", "/tmp"]);
        let startup = startup_restoring(Some("dev"));
        assert_eq!(
            startup_source(&args, &startup, None),
            StartupSource::ConfiguredLayout("dev")
        );
    }

    #[test]
    fn saved_session_restores_when_enabled_and_nothing_overrides_it() {
        let args = parsed_args(&["freminal"]);
        let startup = startup_restoring(None);
        assert_eq!(
            startup_source(&args, &startup, Some(saved_session())),
            StartupSource::SessionRestore(saved_session())
        );
    }

    #[test]
    fn missing_saved_session_gives_the_default_pane() {
        let args = parsed_args(&["freminal"]);
        let startup = startup_restoring(None);
        assert_eq!(
            startup_source(&args, &startup, None),
            StartupSource::DefaultPane
        );
    }

    #[test]
    fn disabled_restore_gives_the_default_pane() {
        let args = parsed_args(&["freminal"]);
        let startup = startup_not_restoring(None);
        assert_eq!(
            startup_source(&args, &startup, Some(saved_session())),
            StartupSource::DefaultPane
        );
    }

    #[test]
    fn command_and_working_directory_each_skip_session_restore() {
        let startup = startup_restoring(None);
        for argv in [
            &["freminal", "btop"][..],
            &["freminal", "--working-directory", "/tmp"][..],
        ] {
            let args = parsed_args(argv);
            assert_eq!(
                startup_source(&args, &startup, Some(saved_session())),
                StartupSource::DefaultPane,
                "{argv:?}"
            );
        }
    }

    #[test]
    fn command_skips_configured_layout() {
        let mut config = restoring_config();
        config.startup.layout = Some("dev".to_owned());
        let (mut gui, _) = gui_with_windows(&config, &[]);
        gui.args.command = vec!["btop".to_owned()];
        assert!(!gui.will_layout_or_restore_apply());
    }

    #[test]
    fn configured_layout_applies_without_a_command_through_the_gui_check() {
        let mut config = restoring_config();
        config.startup.layout = Some("dev".to_owned());
        let (gui, _) = gui_with_windows(&config, &[]);
        assert!(gui.will_layout_or_restore_apply());
    }

    #[test]
    fn the_session_file_lives_in_the_injected_layout_library() {
        let (gui, _, dir) = gui_with_layout_library(&restoring_config(), &[]);
        assert_eq!(
            gui.last_session_path(),
            Some(dir.path().join("last_session.toml"))
        );
        // No file yet: nothing to restore.
        assert_eq!(gui.saved_session_path(), None);
        assert!(!gui.will_layout_or_restore_apply());
    }

    #[test]
    fn a_saved_session_in_the_injected_library_is_restored() {
        let (gui, _, dir) = gui_with_layout_library(&restoring_config(), &[]);
        let session = dir.path().join("last_session.toml");
        std::fs::write(&session, "").expect("write the session file");
        assert_eq!(gui.saved_session_path(), Some(session));
        assert!(gui.will_layout_or_restore_apply());
    }

    #[test]
    fn without_a_layout_library_no_session_is_saved_or_restored() {
        let (mut gui, _) = gui_with_windows(&restoring_config(), &[1]);
        assert_eq!(gui.last_session_path(), None);
        assert_eq!(gui.saved_session_path(), None);
        assert!(!gui.will_layout_or_restore_apply());
        // Auto-save has nowhere to write, so it records no fingerprint.
        gui.maybe_auto_save_session(None);
        assert_eq!(gui.last_session_fingerprint, None);
    }

    #[test]
    fn auto_save_writes_the_session_into_the_injected_library() {
        let (mut gui, _, dir) = gui_with_layout_library(&restoring_config(), &[1]);
        gui.maybe_auto_save_session(None);
        let session = dir.path().join("last_session.toml");
        assert!(session.is_file(), "the session is saved in the library");
        assert!(gui.last_session_fingerprint.is_some());
    }

    #[test]
    fn a_startup_layout_name_resolves_in_the_injected_library() {
        let (gui, _, dir) = gui_with_layout_library(&Config::default(), &[]);
        let dev = dir.path().join("dev.toml");
        std::fs::write(&dev, "[layout]\nname = \"Dev\"\n").expect("write the layout");
        assert_eq!(gui.resolve_startup_layout_path("dev"), dev);
        // Without a library a bare name stays a bare path.
        let (gui, _) = gui_with_windows(&Config::default(), &[]);
        assert_eq!(
            gui.resolve_startup_layout_path("dev"),
            std::path::PathBuf::from("dev")
        );
    }

    #[test]
    fn command_launch_does_not_autosave_the_session() {
        assert!(!session_autosave_applies(&parsed_args(&[
            "freminal", "btop"
        ])));
        assert!(!session_autosave_applies(&parsed_args(&[
            "freminal", "-e", "btop"
        ])));
    }

    #[test]
    fn plain_and_layout_launches_autosave_the_session() {
        assert!(session_autosave_applies(&parsed_args(&["freminal"])));
        assert!(session_autosave_applies(&parsed_args(&[
            "freminal", "--layout", "dev"
        ])));
        // The trailing arguments are the layout's positionals, not a command.
        assert!(session_autosave_applies(&parsed_args(&[
            "freminal", "--layout", "dev", "a", "b"
        ])));
    }
}

/// What protects the saved session from being replaced by less than it held.
#[cfg(test)]
mod protection_tests {
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use freminal_common::config::Config;
    use freminal_common::layout::{Layout, LayoutSummary};
    use freminal_notify::PlainSink;
    use freminal_windowing::{App as _, WindowId};

    use crate::gui::FreminalGui;
    use crate::gui::frame_drain::DeadPaneOutcome;
    use crate::gui::layout_ops::PendingLayoutWindow;
    use crate::gui::pane_exit::{ChildInput, PaneDeath};
    use crate::gui::panes::{PaneId, PaneLife};
    use crate::gui::restored_session::{LayoutOpening, LayoutSource};
    use crate::gui::test_support::{RecordingSink, gui_with_layout_library, pane_mut};

    const SAVED: &str = "bad = = but the user's";

    fn session_in(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("last_session.toml")
    }

    fn copies(dir: &tempfile::TempDir) -> Vec<PathBuf> {
        std::fs::read_dir(dir.path())
            .expect("list the library")
            .map(|entry| entry.expect("an entry").path())
            .filter(|path| path.extension().is_some_and(|e| e == "bak"))
            .collect()
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).expect("read the file")
    }

    /// An app with a session file on disk and `tab_counts` windows, every pane
    /// of which was restored from it.
    fn restored(tab_counts: &[u64]) -> (FreminalGui, Vec<Vec<PaneId>>, tempfile::TempDir) {
        let (mut gui, panes, dir) = gui_with_layout_library(&Config::default(), tab_counts);
        std::fs::write(session_in(&dir), SAVED).expect("write the session");
        let ids: Vec<Vec<PaneId>> = panes
            .iter()
            .map(|window| window.iter().map(|(id, _)| *id).collect())
            .collect();
        gui.restored_session
            .add_panes(ids.iter().flatten().copied());
        (gui, ids, dir)
    }

    /// A restored or library window the system has not opened.
    fn waiting_window(source: LayoutSource) -> PendingLayoutWindow {
        let layout = "[[windows]]\n[[windows.tabs]]\n[[windows.tabs.panes]]\nid = \"a\"\n";
        let resolved = Layout::from_str_content(Path::new("test.toml"), layout)
            .and_then(|layout| layout.resolve())
            .expect("resolves");
        PendingLayoutWindow::new(
            resolved.windows[0].clone(),
            source,
            LayoutOpening::Requested,
        )
    }

    /// End the program of `pane` in window `window`, which closes the pane at
    /// the next pass.
    fn end(gui: &mut FreminalGui, window: u64, pane: PaneId, input: ChildInput) {
        let pane = pane_mut(gui, WindowId::for_test(window), pane);
        pane.ended = Some(input);
        pane.life = PaneLife::CloseRequested;
    }

    /// Run a pass of window `window` and, if it asks to be closed, close it.
    fn pass(gui: &mut FreminalGui, window: u64) {
        let id = WindowId::for_test(window);
        let sink = RecordingSink::default();
        let outcome =
            gui.run_frameless_pass(id, None, &sink, Instant::now(), |_| PlainSink::nowhere());
        if outcome == DeadPaneOutcome::CloseWindow {
            assert!(gui.on_close_requested(id), "the window closes");
        }
    }

    #[test]
    fn a_session_without_windows_is_never_saved() {
        let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[]);
        gui.maybe_auto_save_session(None);
        assert!(!session_in(&dir).exists(), "nothing is written");

        std::fs::write(session_in(&dir), SAVED).expect("write the session");
        gui.maybe_auto_save_session(None);
        assert_eq!(read(&session_in(&dir)), SAVED);
        assert_eq!(gui.last_session_fingerprint, None);
    }

    #[test]
    fn restored_shells_that_all_exit_at_once_leave_the_session_alone() {
        let (mut gui, ids, dir) = restored(&[3]);
        for id in &ids[0] {
            end(&mut gui, 1, *id, ChildInput::Never);
        }
        pass(&mut gui, 1);
        assert!(gui.windows.is_empty(), "the window closed");
        assert_eq!(read(&session_in(&dir)), SAVED);
    }

    #[test]
    fn restored_shells_that_exit_one_by_one_leave_the_session_alone() {
        let (mut gui, ids, dir) = restored(&[2, 1]);
        for (window, id) in [(1, ids[0][1]), (2, ids[1][0]), (1, ids[0][0])] {
            end(&mut gui, window, id, ChildInput::Never);
            pass(&mut gui, window);
        }
        assert!(gui.windows.is_empty(), "both windows closed");
        assert_eq!(read(&session_in(&dir)), SAVED);
        assert_eq!(copies(&dir).len(), 0, "nothing was replaced");
    }

    #[test]
    fn a_restored_pane_that_was_used_then_exited_is_saved() {
        for used in 0..2 {
            let (mut gui, ids, dir) = restored(&[2]);
            for (n, id) in ids[0].iter().enumerate() {
                let input = if n == used {
                    ChildInput::Received
                } else {
                    ChildInput::Never
                };
                end(&mut gui, 1, *id, input);
            }
            pass(&mut gui, 1);
            assert!(gui.windows.is_empty(), "the window closed");
            assert_ne!(read(&session_in(&dir)), SAVED, "pane {used} was used");
        }
    }

    /// One window's shell dies unused while the other window lives on. The
    /// healthy window is saved, whether the user closes it or exits its shell,
    /// and a copy keeps the dead one.
    #[test]
    fn a_healthy_window_is_saved_after_another_died() {
        for exits in [None, Some(ChildInput::Received)] {
            let (mut gui, ids, dir) = restored(&[1, 2]);
            end(&mut gui, 1, ids[0][0], ChildInput::Never);
            pass(&mut gui, 1);
            assert_eq!(gui.windows.len(), 1, "the healthy window stays");
            assert_eq!(read(&session_in(&dir)), SAVED, "nothing is saved yet");

            if let Some(input) = exits {
                for id in &ids[1] {
                    end(&mut gui, 2, *id, input);
                }
                pass(&mut gui, 2);
            } else {
                assert!(gui.on_close_requested(WindowId::for_test(2)));
            }
            assert!(gui.windows.is_empty());
            assert_ne!(read(&session_in(&dir)), SAVED, "{exits:?}");
            assert_eq!(read(&copies(&dir)[0]), SAVED, "{exits:?}");
        }
    }

    /// Panes of a layout opened by name are not restored panes, so a layout
    /// whose programs all end by design is saved.
    #[test]
    fn a_layout_whose_programs_all_end_is_saved() {
        let (mut gui, panes, dir) = gui_with_layout_library(&Config::default(), &[2]);
        std::fs::write(session_in(&dir), SAVED).expect("write the session");
        for (id, _) in &panes[0] {
            end(&mut gui, 1, *id, ChildInput::Never);
        }
        pass(&mut gui, 1);
        assert_ne!(read(&session_in(&dir)), SAVED);
    }

    #[test]
    fn an_unreadable_session_is_copied_before_the_save_replaces_it() {
        let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[1]);
        std::fs::write(session_in(&dir), SAVED).expect("write the session");
        assert!(gui.resolve_startup_layout_or_session().is_none());
        assert!(copies(&dir).is_empty(), "nothing to replace it yet");

        gui.maybe_auto_save_session(None);

        assert_ne!(read(&session_in(&dir)), SAVED, "the save went ahead");
        let copies = copies(&dir);
        assert_eq!(copies.len(), 1);
        assert_eq!(read(&copies[0]), SAVED);
        let (title, detail) = gui.toasts.borrow().last_drawn_text();
        assert_eq!(title, "Error: Last session is incomplete");
        let name = copies[0].file_name().unwrap().to_str().unwrap();
        assert!(detail.contains(name), "the whole name is drawn: {detail:?}");
    }

    /// The user is told at the first frame, not a minute later.
    #[test]
    fn the_next_frame_with_a_window_makes_the_copy() {
        let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[]);
        std::fs::write(session_in(&dir), SAVED).expect("write the session");
        gui.request_session_copy();
        gui.poll_session_copy();
        assert!(copies(&dir).is_empty(), "no window, so no save to come");

        let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[1]);
        std::fs::write(session_in(&dir), SAVED).expect("write the session");
        gui.request_session_copy();
        gui.poll_session_copy();
        gui.poll_session_copy();
        assert_eq!(copies(&dir).len(), 1);
        assert_eq!(gui.toasts.borrow().len(), 1, "told once");
    }

    /// While the copy cannot be made, no save replaces the file, and the user
    /// is told once rather than every minute.
    ///
    /// The file is a link to a folder: it cannot be read, so not copied, but
    /// saving over it would succeed, so only the failed copy holds a save back.
    #[cfg(unix)]
    #[test]
    fn a_session_that_cannot_be_copied_is_not_replaced() {
        let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[1]);
        let elsewhere = tempfile::tempdir().expect("tempdir");
        std::os::unix::fs::symlink(elsewhere.path(), session_in(&dir)).expect("link");
        gui.request_session_copy();
        gui.poll_session_copy();
        gui.poll_session_copy();
        gui.maybe_auto_save_session(None);
        assert!(session_in(&dir).is_symlink(), "the file was not replaced");
        assert_eq!(gui.last_session_fingerprint, None);
        assert_eq!(gui.toasts.borrow().len(), 1, "told once");
        let (title, detail) = gui.toasts.borrow().last_drawn_text();
        assert_eq!(title, "Error: Session is not being saved");
        assert!(detail.contains("last_session.toml"), "{detail:?}");

        // Once it can be copied, the next save does both.
        std::fs::remove_file(session_in(&dir)).expect("remove the link");
        std::fs::write(session_in(&dir), SAVED).expect("write the session");
        gui.maybe_auto_save_session(None);
        assert_eq!(copies(&dir).len(), 1);
        assert_ne!(read(&session_in(&dir)), SAVED);
    }

    /// The session opened from the Layouts menu, by a relative path or through
    /// a link is still the file auto-save replaces.
    #[test]
    fn the_session_file_is_recognised_however_it_is_reached() {
        let (gui, _, dir) = gui_with_layout_library(&Config::default(), &[1]);
        std::fs::write(session_in(&dir), SAVED).expect("write the session");
        std::fs::write(dir.path().join("dev.toml"), SAVED).expect("write a layout");
        std::fs::create_dir(dir.path().join("sub")).expect("create a folder");
        let same = [
            session_in(&dir),
            dir.path().join("sub").join("..").join("last_session.toml"),
        ];
        for path in same {
            assert_eq!(gui.layout_source(&path), LayoutSource::LastSession);
        }
        #[cfg(unix)]
        {
            let link = dir.path().join("link.toml");
            std::os::unix::fs::symlink(session_in(&dir), &link).expect("link");
            assert_eq!(gui.layout_source(&link), LayoutSource::LastSession);
        }
        for other in ["dev.toml", "missing.toml"] {
            let path = dir.path().join(other);
            assert_eq!(gui.layout_source(&path), LayoutSource::Library, "{other}");
        }
    }

    #[test]
    fn an_unreadable_session_opened_from_the_menu_is_copied() {
        let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[1]);
        std::fs::write(session_in(&dir), SAVED).expect("write the session");
        gui.queue_layout_load_in(
            WindowId::for_test(1),
            &LayoutSummary {
                path: session_in(&dir),
                name: "Last Session".to_owned(),
                description: None,
            },
        );
        gui.maybe_auto_save_session(None);
        assert_eq!(copies(&dir).len(), 1);
        assert_eq!(read(&copies(&dir)[0]), SAVED);
    }

    /// Some restored panes end unused while others live on: the save goes
    /// ahead without them, after a copy that still has them.
    #[test]
    fn restored_panes_that_ended_unused_are_kept_in_a_copy() {
        let (mut gui, ids, dir) = restored(&[2]);
        end(&mut gui, 1, ids[0][0], ChildInput::Never);
        pass(&mut gui, 1);
        gui.poll_session_copy();
        assert_eq!(copies(&dir).len(), 0, "only a save makes the copy");

        gui.maybe_auto_save_session(None);
        assert_ne!(read(&session_in(&dir)), SAVED, "the save went ahead");
        assert_eq!(copies(&dir).len(), 1);
        assert_eq!(read(&copies(&dir)[0]), SAVED);

        // Later saves lose nothing more, so they copy nothing.
        gui.last_session_fingerprint = None;
        gui.maybe_auto_save_session(None);
        assert_eq!(copies(&dir).len(), 1);
    }

    /// Shells that exit in different minutes, with a save after each, use one
    /// copy: the first, which holds them all.
    #[test]
    fn panes_that_end_one_after_another_make_one_copy() {
        let (mut gui, ids, dir) = restored(&[8]);
        for id in &ids[0][..7] {
            end(&mut gui, 1, *id, ChildInput::Never);
            pass(&mut gui, 1);
            gui.last_session_fingerprint = None;
            gui.maybe_auto_save_session(None);
        }
        assert_eq!(copies(&dir).len(), 1);
        assert_eq!(read(&copies(&dir)[0]), SAVED);
    }

    /// A copy already made for another reason holds the waiting window too.
    /// It is made between saves, as soon as a window can show the message.
    #[test]
    fn a_waiting_window_asks_for_no_second_copy() {
        let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[1]);
        std::fs::write(session_in(&dir), SAVED).expect("write the session");
        gui.pending_layout_windows
            .push_back(waiting_window(LayoutSource::LastSession));
        gui.request_session_copy();
        gui.poll_session_copy();
        assert_eq!(copies(&dir).len(), 1, "copied between saves");

        gui.maybe_auto_save_session(None);
        assert_ne!(read(&session_in(&dir)), SAVED, "the first save replaced it");
        gui.last_session_fingerprint = None;
        gui.maybe_auto_save_session(None);
        assert_eq!(copies(&dir).len(), 1);
        assert_eq!(gui.toasts.borrow().len(), 1);
    }

    /// Finding nothing to copy is not a copy: panes restored earlier are still
    /// kept if they go later.
    #[test]
    fn a_missing_file_does_not_count_as_copied() {
        let (mut gui, ids, dir) = restored(&[2]);
        std::fs::remove_file(session_in(&dir)).expect("delete the session");
        gui.request_session_copy();
        gui.maybe_auto_save_session(None);
        assert_eq!(copies(&dir).len(), 0);
        std::fs::write(session_in(&dir), SAVED).expect("write the session again");

        end(&mut gui, 1, ids[0][0], ChildInput::Never);
        pass(&mut gui, 1);
        gui.maybe_auto_save_session(None);
        assert_eq!(copies(&dir).len(), 1);
    }

    /// The program ended but its window has not run since, as when it is
    /// hidden. The copy is made by the very save that finds out.
    #[test]
    fn a_save_notices_a_pane_that_has_just_ended() {
        let (mut gui, ids, dir) = restored(&[2]);
        let (death_tx, death_rx) = crossbeam_channel::bounded(1);
        pane_mut(&mut gui, WindowId::for_test(1), ids[0][0]).pty_dead_rx = death_rx;
        death_tx
            .send(PaneDeath::Closed(ChildInput::Never))
            .expect("send the death");
        gui.maybe_auto_save_session(None);
        assert_eq!(copies(&dir).len(), 1);

        // The pane still closes when its window next runs.
        pass(&mut gui, 1);
        assert_eq!(gui.windows[&WindowId::for_test(1)].tabs.tab_count(), 1);
    }

    /// The same for a pane held open after its shell exited: it is saved
    /// without the folder its shell was in.
    #[test]
    fn a_restored_pane_held_open_after_its_shell_exited_makes_a_copy() {
        let (mut gui, ids, dir) = restored(&[1]);
        let pane = pane_mut(&mut gui, WindowId::for_test(1), ids[0][0]);
        pane.ended = Some(ChildInput::Never);
        pane.life = PaneLife::Held;
        pass(&mut gui, 1);
        pass(&mut gui, 1);
        assert_eq!(gui.windows.len(), 1, "held open");
        gui.maybe_auto_save_session(None);
        assert_eq!(read(&copies(&dir)[0]), SAVED);
    }

    #[test]
    fn a_restored_pane_that_ended_after_use_makes_no_copy() {
        let (mut gui, ids, dir) = restored(&[2]);
        end(&mut gui, 1, ids[0][0], ChildInput::Received);
        pass(&mut gui, 1);
        gui.maybe_auto_save_session(None);
        assert_ne!(read(&session_in(&dir)), SAVED, "the save went ahead");
        assert_eq!(copies(&dir).len(), 0);
    }

    /// The system refused to open a restored window, so it still waits when the
    /// session is saved without it.
    #[test]
    fn a_restored_window_that_never_opened_is_kept_in_a_copy() {
        for (source, expected) in [(LayoutSource::LastSession, 1), (LayoutSource::Library, 0)] {
            let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[1]);
            std::fs::write(session_in(&dir), SAVED).expect("write the session");
            gui.pending_layout_windows.push_back(waiting_window(source));

            gui.maybe_auto_save_session(None);
            assert_ne!(read(&session_in(&dir)), SAVED, "the save went ahead");
            assert_eq!(copies(&dir).len(), expected, "{source:?}");

            // It goes on waiting, and later saves copy nothing more.
            gui.last_session_fingerprint = None;
            gui.maybe_auto_save_session(None);
            assert_eq!(copies(&dir).len(), expected, "{source:?}");
        }
    }

    #[test]
    fn another_layout_that_cannot_be_read_makes_no_copy() {
        let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[1]);
        std::fs::write(session_in(&dir), SAVED).expect("write the session");
        std::fs::write(dir.path().join("dev.toml"), "bad = =").expect("write a layout");
        gui.args.layout = Some("dev".to_owned());
        assert!(gui.resolve_startup_layout_or_session().is_none());
        gui.maybe_auto_save_session(None);
        assert_eq!(copies(&dir).len(), 0);
    }

    /// Restores that start real shells, so Unix only.
    #[cfg(unix)]
    mod restores {
        use std::sync::{Arc, Mutex, OnceLock};

        use freminal_common::buffer_states::modes::theme::ColorScheme;
        use freminal_common::preset::Preset;

        use super::*;
        use crate::gui::pane_preset::test_support::{private_shell, with_presets};
        use crate::gui::renderer::WindowPostRenderer;

        /// A session of two panes side by side, the second running `shell`.
        fn two_panes(shell: &str) -> String {
            format!(
                r#"
[[windows]]
[[windows.tabs]]
[[windows.tabs.panes]]
id = "root"
split = "vertical"
[[windows.tabs.panes]]
id = "a"
parent = "root"
position = "first"
directory = "/"
shell = "/bin/sh"
[[windows.tabs.panes]]
id = "b"
parent = "root"
position = "second"
directory = "/"
shell = "{shell}"
"#
            )
        }

        /// Start with `session` as the saved session and restore it. Returns
        /// the startup commands the restore asks for.
        fn restore(
            config: &Config,
            session: &str,
        ) -> (FreminalGui, Vec<(PaneId, String)>, tempfile::TempDir) {
            use clap::Parser as _;
            let (mut gui, _, dir) = gui_with_layout_library(config, &[]);
            // A pane that names no shell must not run `$SHELL` and the startup
            // files of whoever runs the tests.
            gui.args = freminal_common::args::Args::parse_from(["freminal", "--shell", "/bin/sh"]);
            std::fs::write(session_in(&dir), session).expect("write the session");
            let resolved = gui
                .resolve_startup_layout_or_session()
                .expect("the session resolves");
            for window in &resolved.layout.windows {
                gui.pending_layout_windows
                    .push_back(PendingLayoutWindow::new(
                        window.clone(),
                        resolved.source,
                        resolved.opening,
                    ));
            }
            let commands = gui
                .build_window_from_pending_layout(
                    WindowId::for_test(1),
                    &egui::Context::default(),
                    None,
                    (800, 600),
                    ColorScheme::Dark,
                    Some((
                        Arc::new(OnceLock::new()),
                        Arc::new(Mutex::new(WindowPostRenderer::new())),
                    )),
                )
                .unwrap_or_default();
            (gui, commands, dir)
        }

        /// Start with `session` as the saved session, restore it, and save.
        fn restore_and_save(session: &str) -> (FreminalGui, tempfile::TempDir) {
            let (mut gui, _, dir) = restore(&Config::default(), session);
            gui.maybe_auto_save_session(None);
            (gui, dir)
        }

        /// A config whose preset `work` starts `shell` and types `exit`.
        fn work_preset(shell: &str) -> Config {
            let preset = Preset {
                shell: Some(shell.to_owned()),
                command: Some("exit".to_owned()),
                ..Preset::default()
            };
            with_presets(Config::default(), &[("work", preset)])
        }

        fn restored_panes(gui: &FreminalGui) -> Vec<&crate::gui::panes::Pane> {
            gui.windows[&WindowId::for_test(1)]
                .tabs
                .active_tab()
                .pane_tree
                .iter_panes()
                .expect("panes")
        }

        /// Run passes until the window has closed itself.
        fn pass_until_closed(gui: &mut FreminalGui) {
            let deadline = Instant::now() + std::time::Duration::from_secs(20);
            while !gui.windows.is_empty() {
                assert!(Instant::now() < deadline, "the pane never ended");
                std::thread::sleep(std::time::Duration::from_millis(5));
                pass(gui, 1);
            }
        }

        /// A name that no preset has is kept too, so that the preset comes
        /// back with the config.
        #[test]
        fn a_saved_session_restores_each_panes_preset_and_types_nothing() {
            let (_shell_dir, shell) = private_shell();
            let config = work_preset(&shell);
            let session = two_panes("/bin/sh")
                .replacen("shell = \"/bin/sh\"", "preset = \"work\"", 1)
                .replace("shell = \"/bin/sh\"", "preset = \"nowhere\"");
            let (mut gui, _, dir) = restore(&config, &session);
            gui.maybe_auto_save_session(None);
            let saved = read(&session_in(&dir));
            assert_ne!(saved, session, "the save went ahead");

            let (gui, commands, _dir) = restore(&config, &saved);

            assert_eq!(commands, Vec::new());
            let panes = restored_panes(&gui);
            let presets: Vec<_> = panes.iter().map(|pane| pane.preset.name()).collect();
            assert_eq!(presets, [Some("work"), Some("nowhere")]);
            assert_eq!(
                panes[0].shell_program.as_deref(),
                Some(Path::new(&shell)),
                "the preset still supplies the shell"
            );
        }

        /// A restored preset pane is not sent the preset's command, so a
        /// shell that ends by itself has had no input and the session stays.
        #[test]
        fn a_restored_preset_pane_has_had_no_input() {
            let (_shell_dir, shell) = private_shell();
            let session = "[[windows]]\n[[windows.tabs]]\n[[windows.tabs.panes]]\n\
                           id = \"a\"\ndirectory = \"/\"\npreset = \"work\"\n";
            let (mut gui, commands, dir) = restore(&work_preset(&shell), session);
            assert_eq!(commands, Vec::new());
            gui.inject_layout_commands(&commands);
            let pid = restored_panes(&gui)[0].child_pid.expect("a child");

            let killed = std::process::Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status()
                .expect("run kill");
            assert!(killed.success());
            pass_until_closed(&mut gui);

            assert_eq!(read(&session_in(&dir)), session);
            assert_eq!(copies(&dir), Vec::<PathBuf>::new());
        }

        /// The counterpart: had the preset's command been typed, the pane
        /// would have had input and the save would replace the session.
        #[test]
        fn a_restored_preset_pane_that_is_typed_into_is_saved() {
            let (_shell_dir, shell) = private_shell();
            let session = "[[windows]]\n[[windows.tabs]]\n[[windows.tabs.panes]]\n\
                           id = \"a\"\ndirectory = \"/\"\npreset = \"work\"\n";
            let (mut gui, _, dir) = restore(&work_preset(&shell), session);
            let id = restored_panes(&gui)[0].id;

            gui.inject_layout_commands(&[(id, "exit".to_owned())]);
            pass_until_closed(&mut gui);

            assert_ne!(read(&session_in(&dir)), session);
        }

        /// A preset pane in a session file.
        const PRESET_SESSION: &str = "[[windows]]\n[[windows.tabs]]\n[[windows.tabs.panes]]\n\
                                      id = \"a\"\ndirectory = \"/\"\npreset = \"work\"\n";

        /// Opening the session file yourself asks for its panes, so a preset's
        /// command is typed, although auto-save owns the file.
        #[test]
        fn the_session_file_opened_from_the_menu_types_the_presets_command() {
            let (_shell_dir, shell) = private_shell();
            let (mut gui, _, dir) = gui_with_layout_library(&work_preset(&shell), &[1]);
            std::fs::write(session_in(&dir), PRESET_SESSION).expect("write the session");

            gui.queue_layout_load_in(
                WindowId::for_test(1),
                &LayoutSummary {
                    path: session_in(&dir),
                    name: "Last Session".to_owned(),
                    description: None,
                },
            );
            let queued = gui.pending_load_layout.take().expect("it is queued");
            assert_eq!(queued.source, LayoutSource::LastSession);
            let commands = gui.apply_layout_to_window(
                &queued.layout.windows[0],
                queued.source,
                queued.opening,
                WindowId::for_test(1),
            );

            let commands: Vec<&str> = commands.iter().map(|(_, c)| c.as_str()).collect();
            assert_eq!(commands, ["exit"]);
        }

        /// The same for the session file named with `--layout`.
        #[test]
        fn the_session_file_named_on_the_command_line_types_the_presets_command() {
            use clap::Parser as _;
            let (_shell_dir, shell) = private_shell();
            let (mut gui, _, dir) = gui_with_layout_library(&work_preset(&shell), &[]);
            std::fs::write(session_in(&dir), PRESET_SESSION).expect("write the session");
            let path = session_in(&dir);
            gui.args = freminal_common::args::Args::parse_from([
                "freminal",
                "--layout",
                path.to_str().expect("a UTF-8 path"),
            ]);

            let resolved = gui
                .resolve_startup_layout_or_session()
                .expect("the layout resolves");
            assert_eq!(resolved.source, LayoutSource::LastSession);
            for window in &resolved.layout.windows {
                gui.pending_layout_windows
                    .push_back(PendingLayoutWindow::new(
                        window.clone(),
                        resolved.source,
                        resolved.opening,
                    ));
            }
            let commands = gui
                .build_window_from_pending_layout(
                    WindowId::for_test(1),
                    &egui::Context::default(),
                    None,
                    (800, 600),
                    ColorScheme::Dark,
                    Some((
                        Arc::new(OnceLock::new()),
                        Arc::new(Mutex::new(WindowPostRenderer::new())),
                    )),
                )
                .expect("the window was built");

            let commands: Vec<&str> = commands.iter().map(|(_, c)| c.as_str()).collect();
            assert_eq!(commands, ["exit"]);
        }

        #[test]
        fn a_pane_that_cannot_start_keeps_a_copy_of_the_session() {
            let session = two_panes("/nonexistent/freminal-test-shell");
            let (_gui, dir) = restore_and_save(&session);
            let copies = copies(&dir);
            assert_eq!(copies.len(), 1);
            assert_eq!(read(&copies[0]), session);
            assert_ne!(read(&session_in(&dir)), session, "the save went ahead");
        }

        /// The same session opened from the Layouts menu into a window that is
        /// already open.
        #[test]
        fn a_pane_that_cannot_start_from_the_menu_keeps_a_copy() {
            for (shell, expected) in [("/nonexistent/freminal-test-shell", 1), ("/bin/sh", 0)] {
                let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[1]);
                std::fs::write(session_in(&dir), two_panes(shell)).expect("write the session");
                gui.queue_layout_load_in(
                    WindowId::for_test(1),
                    &LayoutSummary {
                        path: session_in(&dir),
                        name: "Last Session".to_owned(),
                        description: None,
                    },
                );
                let queued = gui.pending_load_layout.take().expect("it is queued");
                gui.apply_layout_to_window(
                    &queued.layout.windows[0],
                    queued.source,
                    queued.opening,
                    WindowId::for_test(1),
                );
                gui.maybe_auto_save_session(None);
                assert_eq!(copies(&dir).len(), expected, "{shell}");
            }
        }

        #[test]
        fn a_complete_restore_makes_no_copy() {
            let session = two_panes("/bin/sh");
            let (_gui, dir) = restore_and_save(&session);
            assert_eq!(copies(&dir).len(), 0);
            assert_ne!(read(&session_in(&dir)), session, "the save went ahead");
        }

        #[test]
        fn a_session_none_of_whose_panes_start_is_left_alone() {
            let session = two_panes("/nonexistent/freminal-test-shell")
                .replace("/bin/sh", "/nonexistent/freminal-test-shell");
            let (gui, dir) = restore_and_save(&session);
            assert!(gui.windows.is_empty(), "no window opened");
            assert_eq!(read(&session_in(&dir)), session);
            assert!(copies(&dir).is_empty(), "nothing replaces it");
        }

        /// The panes a restore builds are the ones the closing save asks about.
        #[test]
        fn the_panes_a_restore_builds_are_the_restored_ones() {
            let (mut gui, dir) = restore_and_save(&two_panes("/bin/sh"));
            std::fs::write(session_in(&dir), SAVED).expect("rewrite the session");
            let ids: Vec<PaneId> = gui.windows[&WindowId::for_test(1)]
                .tabs
                .active_tab()
                .pane_tree
                .iter_panes()
                .expect("panes")
                .iter()
                .map(|pane| pane.id)
                .collect();
            assert_eq!(ids.len(), 2);
            for id in ids {
                end(&mut gui, 1, id, ChildInput::Never);
            }
            pass(&mut gui, 1);
            assert!(gui.windows.is_empty(), "the window closed");
            assert_eq!(read(&session_in(&dir)), SAVED);
        }
    }
}
