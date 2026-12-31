// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::sync::Arc;

use conv2::{ApproxFrom as _, ConvUtil as _};
use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::buffer_states::url_detection::UrlDetection;
use freminal_common::config::PaneTitleBar;
use freminal_common::pty_write::FreminalTerminalSize;
use freminal_common::term_name::{TermName, TermPlatform};
use freminal_common::terminal_size::{DEFAULT_HEIGHT, DEFAULT_WIDTH};
use freminal_terminal_emulator::io::InputEvent;
use tracing::{error, warn};

use super::effective_theme::EffectiveTheme;
use super::geometry_interop;
use super::layout_ops::{LayoutPaneSpawn, send_startup_command};
use super::pane_grid::{PaneGridMetrics, TitleBarPresence, focused_pane_title_bar};
use super::pane_preset::{PresetForPane, previewing};
use super::pane_spawn_site::{PaneSpawnSite, pane_spawn_choice};
use super::restored_session::LayoutOpening;
use super::settings_dispatch::option_as_alt_for;
use super::spawn_error::describe_spawn_error;
use super::tab_groups::TabGroupId;
use super::window::PerWindowState;
use super::{FreminalGui, panes, pty, tabs};

/// The PTY size of a `cols` x `rows` grid of `cell_width` x `cell_height`
/// pixel cells.
///
/// The pixel size is columns x cell width by rows x cell height, the same as
/// `CSI 14 t` reports and every later resize sends. It is `0` (unknown) on an
/// axis whose cell size is zero, that is, before the font has been measured.
pub(super) fn terminal_size_for_grid(
    cols: usize,
    rows: usize,
    cell_width: u32,
    cell_height: u32,
) -> FreminalTerminalSize {
    let cell_width = cell_width.value_as::<usize>().unwrap_or(0);
    let cell_height = cell_height.value_as::<usize>().unwrap_or(0);
    FreminalTerminalSize {
        width: cols,
        height: rows,
        pixel_width: cols.saturating_mul(cell_width),
        pixel_height: rows.saturating_mul(cell_height),
    }
}

/// The [`pty::SpawnSize`] of a `cols` x `rows` grid of `cell_width` x
/// `cell_height` pixel cells: the PTY size of [`terminal_size_for_grid`] with the
/// cell size it was measured at, unchanged.
///
/// The cell size is carried as given rather than recovered from the PTY's pixel
/// size, so the pane's last-sent cell size is exactly the value every later
/// frame compares against.
pub(super) fn spawn_size_for_grid(
    cols: usize,
    rows: usize,
    cell_width: u32,
    cell_height: u32,
) -> pty::SpawnSize {
    pty::SpawnSize {
        terminal: terminal_size_for_grid(cols, rows, cell_width, cell_height),
        cell_px: (
            cell_width.value_as::<usize>().unwrap_or(0),
            cell_height.value_as::<usize>().unwrap_or(0),
        ),
    }
}

/// Whether the focused pane of `win` has a title bar now, as the last frame's
/// area lays the current panes out under `setting`. Before a frame has been
/// drawn it has none.
fn current_title_bar(win: &PerWindowState, setting: PaneTitleBar) -> TitleBarPresence {
    let tab = win.tabs.active_tab();
    // The display scale is the window's, and any pane of the tab that has been
    // drawn has published it. The focused one may not have been: it may have
    // been split off since the last frame.
    let drawn = || {
        tab.pane_tree
            .iter_panes()
            .ok()?
            .into_iter()
            .find_map(|pane| win.published.pane_pointer_report_inputs(pane.id))
    };
    let (Some(central_rect), Some(inputs)) = (win.published.cached_central_rect(), drawn()) else {
        return TitleBarPresence::Absent;
    };
    let ppp = inputs.pixels_per_point;
    let (cell_w, cell_h) = win.terminal_widget.cell_size();
    let logical = |physical: u32| f32::approx_from(physical).unwrap_or(0.0) / ppp;
    focused_pane_title_bar(
        tab,
        geometry_interop::rect_from_egui(central_rect),
        &PaneGridMetrics {
            logical_char_w: logical(cell_w),
            logical_char_h: logical(cell_h),
            // The gutter narrows the grid, not the bar.
            gutter_inset_logical: 0.0,
            pane_title_bar: setting,
        },
    )
}

/// The columns and rows to start a split's new pane at, from the focused
/// pane's last sent grid `last`, when that pane has `current` of a title bar.
///
/// The new pane gets half of the split axis. Its rows are those it will have
/// under the title bar `setting` gives a pane of a split tab; a bar is not
/// taken off when that would leave less than one row. Never smaller than 1x1.
fn split_grid_estimate(
    last: (usize, usize),
    direction: panes::SplitDirection,
    setting: PaneTitleBar,
    current: TitleBarPresence,
) -> (usize, usize) {
    let (cols, rows) = last;
    let bar_now = match current {
        TitleBarPresence::Shown => 1,
        TitleBarPresence::Absent => 0,
    };
    let new_bar = match setting {
        PaneTitleBar::Split => 1,
        PaneTitleBar::Never => 0,
    };
    let focused_rows = rows.saturating_add(bar_now);
    let (new_cols, new_rows) = match direction {
        panes::SplitDirection::Horizontal => (cols / 2, focused_rows),
        panes::SplitDirection::Vertical => (cols, focused_rows / 2),
    };
    // A pane too short for a bar and a row has no bar, and keeps one row.
    (new_cols.max(1), new_rows.saturating_sub(new_bar).max(1))
}

/// Where a newly spawned tab is put in the tab strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabPlacement {
    /// After the last tab, in no group.
    End,
    /// After the last tab of the group.
    EndOfGroup(TabGroupId),
}

/// What a newly spawned tab is opened with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NewTabContent<'a> {
    /// The configured shell, with no preset.
    Plain,
    /// The preset of this name.
    Preset(&'a str),
}

/// The pane spawned for a layout leaf, and what is to be typed into it.
pub(super) struct LeafPane {
    pub(super) pane: panes::Pane,
    pub(super) command: Option<String>,
}

impl FreminalGui {
    /// The state every new pane is seeded with before its PTY thread starts:
    /// the configured URL detection, cursor style, host capabilities,
    /// file-transfer password, background transparency and word characters,
    /// and `theme`, its window's effective palette and colour scheme.
    pub(super) fn pane_initial_state(&self, theme: EffectiveTheme) -> pty::PtyTabInitialState {
        pty::PtyTabInitialState {
            theme: theme.palette,
            url_detection: UrlDetection::from_config(&self.config.ui),
            cursor_style: freminal_common::cursor::CursorVisualStyle::from_config(
                &self.config.cursor.shape,
                self.config.cursor.blink,
            ),
            host_capabilities: super::host_capabilities::host_capabilities(
                &self.config,
                self.osc99_daemon.get(),
                self.clipboard_backend.get(),
            ),
            file_transfer_password: self.config.security.kitty_file_transfer_password.clone(),
            background_transparency: super::host_capabilities::background_transparency(
                &self.config,
            ),
            color_scheme: theme.color_scheme,
            word_characters: Arc::new(self.config.selection.word_rule()),
        }
    }

    /// The theme a window with the OS preference `os_preference` shows, which
    /// its new panes start with: the configured one, or the one being
    /// previewed. A pane's preset still has the last word.
    pub(super) fn shown_theme(&self, os_preference: ColorScheme) -> EffectiveTheme {
        previewing(
            EffectiveTheme::resolve(&self.config, os_preference),
            self.preview_theme.as_ref(),
            os_preference,
        )
    }

    /// The shell a new pane starts: its `own` (a layout leaf's or preset's),
    /// else `--shell`, else the `[shell] path` configured now. `None` starts
    /// the platform default.
    ///
    /// `--shell` holds for the whole run, while the config is read on each
    /// call so that a changed `[shell] path` reaches the panes opened later.
    /// An empty configured path is the same as none.
    pub(super) fn pane_shell<'a>(&'a self, own: Option<&'a str>) -> Option<&'a str> {
        own.or(self.args.shell.as_deref())
            .or_else(|| self.config.shell_path().filter(|path| !path.is_empty()))
    }

    /// Say that the preset `name`, which the config does not have, was left
    /// out of what `title` says happened.
    pub(super) fn push_missing_preset_toast(&self, title: impl Into<String>, name: &str) {
        self.push_error_toast(title, Some(format!("Preset '{name}' is not configured.")));
    }

    /// Spawn a new PTY-backed tab and add it to the tab manager.
    ///
    /// Uses the stored `Args` and `Config` to configure the new terminal.
    /// Logs an error and does nothing if the PTY fails to start.
    pub(super) fn spawn_new_tab(&self, win: &mut PerWindowState) {
        self.spawn_tab_placed(win, TabPlacement::End);
    }

    /// Spawn a new PTY-backed tab exactly as [`Self::spawn_new_tab`] does and
    /// put it where `placement` says. The new tab becomes the active tab.
    ///
    /// A tab placed in a group that no longer exists is kept as a plain new
    /// tab at the end: the shell is already running.
    pub(super) fn spawn_tab_placed(&self, win: &mut PerWindowState, placement: TabPlacement) {
        self.spawn_tab(win, placement, NewTabContent::Plain);
    }

    /// Open a new tab with the preset `name`, placed and started in the
    /// directory [`Self::spawn_new_tab`] would use, and type the preset's
    /// command into its shell. Requests the frame that shows the tab.
    pub(super) fn open_preset_tab(&self, win: &mut PerWindowState, name: &str) {
        self.spawn_tab(win, TabPlacement::End, NewTabContent::Preset(name));
        win.follow_up.request();
    }

    /// The one new-tab spawn behind [`Self::spawn_tab_placed`] and
    /// [`Self::open_preset_tab`].
    fn spawn_tab(
        &self,
        win: &mut PerWindowState,
        placement: TabPlacement,
        content: NewTabContent<'_>,
    ) {
        let preset_name = match content {
            NewTabContent::Plain => None,
            NewTabContent::Preset(name) => Some(name),
        };
        let PresetForPane {
            preset,
            launch,
            unconfigured,
        } = PresetForPane::look_up(preset_name, &self.config, None);
        let theme = preset.theme(self.shown_theme(win.os_color_scheme));

        let (cell_w, cell_h) = win.terminal_widget.cell_size();
        let (last_cols, last_rows) = win
            .tabs
            .active_tab()
            .active_pane()
            .map_or((0, 0), |p| p.view_state.last_sent_size);
        let initial_size = if last_cols > 0 && last_rows > 0 {
            spawn_size_for_grid(last_cols, last_rows, cell_w, cell_h)
        } else {
            spawn_size_for_grid(
                usize::from(DEFAULT_WIDTH),
                usize::from(DEFAULT_HEIGHT),
                cell_w,
                cell_h,
            )
        };

        let pane_id = self
            .pane_id_gen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next_id();

        let pane_cwd = win.tabs.active_tab().active_pane().and_then(|p| {
            super::platform::resolve_spawn_cwd(p.arc_swap.load().cwd.as_deref(), p.child_pid)
        });
        let cwd_path = pane_cwd.as_deref().map(std::path::Path::new);

        match pty::spawn_pty_tab(
            &self.args,
            self.config.scrollback.limit,
            self.pane_initial_state(theme),
            &win.repaint_handle,
            initial_size,
            pty::PtyTabConfig {
                spawn: pane_spawn_choice(PaneSpawnSite::NewTab, &self.args),
                cwd: cwd_path,
                shell_override: self.pane_shell(launch.shell()),
                extra_env: launch.extra_env(),
                term: TermName::resolve(
                    &self.config.shell,
                    TermPlatform::current(),
                    launch.extra_env(),
                ),
                recording_swap: self.recording_swap.clone(),
                recording_pane_id: pane_id.raw().try_into().unwrap_or(u32::MAX),
                term_program: pty::term_program_from_config(&self.config.shell_integration),
                sudo_terminfo: pty::sudo_terminfo_from_config(&self.config.shell_integration),
            },
        ) {
            Ok(channels) => {
                let id = win.tabs.next_tab_id();
                let pane = panes::Pane::from_channels(
                    pane_id,
                    channels,
                    Arc::clone(&win.window_post),
                    "Terminal".to_owned(),
                    preset,
                );
                if let Some(command) = launch.startup_command(LayoutOpening::Requested) {
                    send_startup_command(&pane.input_tx, pane.id, command);
                }
                let tab = tabs::Tab::new(id, pane);
                match placement {
                    TabPlacement::End => win.tabs.add_tab(tab),
                    TabPlacement::EndOfGroup(group) => {
                        if let Err(rejected) = win.tabs.add_tab_to_group_end(tab, group) {
                            warn!("The group for the new tab is gone; adding it ungrouped");
                            win.tabs.add_tab(*rejected.tab);
                        }
                    }
                }
                if let Some(name) = unconfigured {
                    warn!(
                        "A new tab names a preset that is not configured; opening it without one"
                    );
                    self.push_missing_preset_toast("New tab opened without its preset", name);
                }
            }
            Err(e) => {
                error!("Failed to spawn new tab: {e:#}");
                self.push_error_toast(
                    "Failed to open new tab",
                    Some(describe_spawn_error(&e).detail),
                );
            }
        }
    }

    /// Compute the initial PTY size for a new split pane, halving along the
    /// split axis based on the active pane's current dimensions and allowing
    /// for the title bar the new pane will have.
    pub(super) fn initial_size_for_split(
        win: &PerWindowState,
        direction: panes::SplitDirection,
        setting: PaneTitleBar,
    ) -> pty::SpawnSize {
        let (cell_w, cell_h) = win.terminal_widget.cell_size();
        let (last_cols, last_rows) = win
            .tabs
            .active_tab()
            .active_pane()
            .map_or((0, 0), |p| p.view_state.last_sent_size);
        if last_cols > 0 && last_rows > 0 {
            let current = current_title_bar(win, setting);
            let (cols, rows) =
                split_grid_estimate((last_cols, last_rows), direction, setting, current);
            spawn_size_for_grid(cols, rows, cell_w, cell_h)
        } else {
            spawn_size_for_grid(
                usize::from(DEFAULT_WIDTH),
                usize::from(DEFAULT_HEIGHT),
                cell_w,
                cell_h,
            )
        }
    }

    /// Spawn a new PTY-backed pane and insert it into the active tab's pane tree,
    /// splitting the currently focused pane.
    ///
    /// The focused pane becomes the `first` child of the new split; the new pane
    /// becomes the `second` child. Focus is transferred to the new pane after
    /// insertion. The split ratio starts at 0.5 (equal halves).
    ///
    /// Does nothing in playback mode (no PTY to spawn).
    // The mutex guard for `pane_id_gen` must stay alive across the `split` call
    // because `id_gen` borrows from it. Clippy cannot see through the borrow and
    // suggests an impossible inline form; suppressed here with justification.
    #[allow(clippy::significant_drop_tightening)]
    pub(super) fn spawn_split_pane(
        &self,
        win: &mut PerWindowState,
        direction: panes::SplitDirection,
    ) {
        // The new pane takes the focused pane's preset, read from the config
        // as it is now. No command is typed: a split is a second shell, not a
        // second run of what the preset starts.
        let preset_name = win
            .tabs
            .active_tab()
            .active_pane()
            .and_then(|pane| pane.preset.name());
        // A preset removed since the focused pane took it is not reported: the
        // pane being split already shows the global settings.
        let PresetForPane { preset, launch, .. } =
            PresetForPane::look_up(preset_name, &self.config, None);
        let theme = preset.theme(self.shown_theme(win.os_color_scheme));

        let initial_size =
            Self::initial_size_for_split(win, direction, self.config.tabs.pane_title_bar);

        // Pre-allocate pane id so it can be threaded into recording.
        let new_pane_id = self
            .pane_id_gen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next_id();

        // Read CWD from the focused pane so the new split inherits it.
        let pane_cwd = win.tabs.active_tab().active_pane().and_then(|p| {
            super::platform::resolve_spawn_cwd(p.arc_swap.load().cwd.as_deref(), p.child_pid)
        });
        let cwd_path = pane_cwd.as_deref().map(std::path::Path::new);

        // Spawn the new PTY before touching `win.tabs` so there is no borrow conflict.
        let channels = match pty::spawn_pty_tab(
            &self.args,
            self.config.scrollback.limit,
            self.pane_initial_state(theme),
            &win.repaint_handle,
            initial_size,
            pty::PtyTabConfig {
                spawn: pane_spawn_choice(PaneSpawnSite::Split, &self.args),
                cwd: cwd_path,
                shell_override: self.pane_shell(launch.shell()),
                extra_env: launch.extra_env(),
                term: TermName::resolve(
                    &self.config.shell,
                    TermPlatform::current(),
                    launch.extra_env(),
                ),
                recording_swap: self.recording_swap.clone(),
                recording_pane_id: new_pane_id.raw().try_into().unwrap_or(u32::MAX),
                term_program: pty::term_program_from_config(&self.config.shell_integration),
                sudo_terminfo: pty::sudo_terminfo_from_config(&self.config.shell_integration),
            },
        ) {
            Ok(ch) => ch,
            Err(e) => {
                error!("Failed to spawn split pane: {e:#}");
                self.push_error_toast(
                    "Failed to split pane",
                    Some(describe_spawn_error(&e).detail),
                );
                return;
            }
        };

        // Read the focused pane id before mutably borrowing the tab.
        let target_id = win.tabs.active_tab().active_pane;

        // Insert the new pane into the tree.
        let new_pane_id = {
            let tab = win.tabs.active_tab_mut();
            let new_pane = panes::Pane::from_channels(
                new_pane_id,
                channels,
                Arc::clone(&win.window_post),
                "Terminal".to_owned(),
                preset,
            );
            match tab.pane_tree.split_with_id(target_id, direction, new_pane) {
                Ok(id) => id,
                Err(e) => {
                    error!("Failed to insert split pane into tree: {e}");
                    return;
                }
            }
        };
        let tab = win.tabs.active_tab_mut();

        // Transfer terminal focus from the old pane to the new one so
        // applications that track focus (DEC mode 1004) see the transition.
        if let Some(old_pane) = tab.pane_tree.find(target_id)
            && let Err(e) = old_pane.input_tx.send(InputEvent::FocusChange(false))
        {
            error!("Failed to send FocusChange(false) to previous pane {target_id}: {e}");
        }

        // Move keyboard focus to the newly created pane. A zoom is on the pane
        // that was split, and would hide the one now taking the keys.
        tab.zoomed_pane = None;
        tab.active_pane = new_pane_id;

        if let Some(new_pane) = tab.pane_tree.find(new_pane_id) {
            if let Err(e) = new_pane.input_tx.send(InputEvent::FocusChange(true)) {
                error!("Failed to send FocusChange(true) to new pane {new_pane_id}: {e}");
            }

            // Propagate any active background image to the new pane.
            let new_bg_path = self.config.ui.background_image.clone();
            if new_bg_path.is_some()
                && let Ok(mut rs) = new_pane.render_state.lock()
            {
                rs.set_pending_bg_image(new_bg_path);
            }
        }
    }

    /// Spawn a new OS window with its own PTY tab.
    ///
    /// Called when the `NewWindow` key action fires or the "Window → New Window"
    /// menu is clicked.  The actual window creation is deferred to the windowing
    /// crate; `on_window_created()` will set up the `PerWindowState` when the
    /// window is ready.
    pub(super) fn spawn_new_window(&self, handle: &freminal_windowing::WindowHandle<'_>) {
        handle.create_window(freminal_windowing::WindowConfig {
            title: "Freminal".to_owned(),
            inner_size: None,
            position: None,
            monitor: None,
            transparent: true,
            icon: self.icon.clone(),
            app_id: Some(self.args.window_app_id().to_owned()),
            option_as_alt: option_as_alt_for(self.config.keyboard.macos_option_as_alt),
        });
    }

    // ── Layout application ───────────────────────────────────────

    /// Spawn a PTY-backed `Pane` for a resolved layout leaf, with the leaf's
    /// preset.
    ///
    /// Returns `None` and logs an error if the PTY cannot be spawned.
    #[allow(clippy::significant_drop_tightening)]
    pub(super) fn spawn_pane_from_leaf(
        &self,
        leaf: &freminal_common::layout::ResolvedLeaf,
        spawn: LayoutPaneSpawn<'_>,
        site: PaneSpawnSite,
    ) -> Option<LeafPane> {
        let pane_id = self
            .pane_id_gen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next_id();

        // A layout directory is only used if it passes a bounded existence
        // check; otherwise the pane starts in the default directory rather
        // than failing to spawn.
        let cwd = leaf
            .directory
            .as_deref()
            .filter(|dir| match super::platform::check_spawn_directory(dir) {
                Ok(()) => true,
                Err(reason) => {
                    warn!(
                        "layout: pane '{}' directory unusable ({reason}); using the default directory",
                        leaf.id
                    );
                    tracing::debug!(
                        "layout: pane '{}' rejected directory {:?}",
                        leaf.id,
                        dir.chars().take(128).flat_map(char::escape_debug).collect::<String>()
                    );
                    false
                }
            })
            .map(std::path::Path::new);
        let PresetForPane {
            preset,
            launch,
            unconfigured,
        } = PresetForPane::look_up(leaf.preset.as_deref(), &self.config, Some(leaf));

        let channels = match pty::spawn_pty_tab(
            &self.args,
            self.config.scrollback.limit,
            self.pane_initial_state(preset.theme(spawn.theme.clone())),
            spawn.repaint_handle,
            spawn.initial_size.clone(),
            pty::PtyTabConfig {
                spawn: pane_spawn_choice(site, &self.args),
                cwd,
                shell_override: self.pane_shell(launch.shell()),
                extra_env: launch.extra_env(),
                term: TermName::resolve(
                    &self.config.shell,
                    TermPlatform::current(),
                    launch.extra_env(),
                ),
                recording_swap: self.recording_swap.clone(),
                recording_pane_id: pane_id.raw().try_into().unwrap_or(u32::MAX),
                term_program: pty::term_program_from_config(&self.config.shell_integration),
                sudo_terminfo: pty::sudo_terminfo_from_config(&self.config.shell_integration),
            },
        ) {
            Ok(ch) => ch,
            Err(e) => {
                error!("layout: failed to spawn pane '{}': {e:#}", leaf.id);
                let detail = describe_spawn_error(&e).detail;
                if let Ok(mut last) = self.last_layout_spawn_error.try_borrow_mut() {
                    *last = Some(detail.clone());
                }
                self.push_error_toast(
                    format!("Layout pane '{}' failed to start", leaf.id),
                    Some(detail),
                );
                return None;
            }
        };

        if let Some(name) = unconfigured {
            warn!(
                "layout: pane '{}' names preset '{name}', which is not configured; \
                 opening it without one",
                leaf.id
            );
            self.push_missing_preset_toast(
                format!("Layout pane '{}' opened without its preset", leaf.id),
                name,
            );
        }

        let command = launch.startup_command(spawn.opening).map(ToOwned::to_owned);
        let pane = panes::Pane::from_channels(
            pane_id,
            channels,
            Arc::clone(spawn.window_post),
            leaf.title.clone().unwrap_or_else(|| "Terminal".to_owned()),
            preset,
        );
        Some(LeafPane { pane, command })
    }
}

#[cfg(test)]
mod tests {
    use super::terminal_size_for_grid;
    use crate::gui::effective_theme::EffectiveTheme;
    use crate::gui::host_capabilities::host_capabilities;
    use crate::gui::test_support::gui_with_windows;
    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::buffer_states::url_detection::UrlDetection;
    use freminal_common::buffer_states::word_characters::WordCharacterSet;
    use freminal_common::config::{
        Config, CursorShapeConfig, FileTransferPassword, KittyFileTransferPolicy, ThemeMode,
    };
    use freminal_common::cursor::CursorVisualStyle;

    /// Every configured value a pane is seeded with is taken from the config
    /// and the given theme: each one here differs from its default.
    #[test]
    fn the_pane_seed_carries_every_configured_value() {
        let mut config = Config::default();
        config.theme.mode = ThemeMode::Light;
        config.theme.light_name = "solarized-light".to_owned();
        config.ui.auto_detect_urls = !config.ui.auto_detect_urls;
        config.ui.background_opacity = 0.4;
        config.ui.transparent_background_colors = vec!["#00ff00".to_owned()];
        config.cursor.shape = CursorShapeConfig::Bar;
        config.cursor.blink = false;
        config.security.kitty_file_transfer = KittyFileTransferPolicy::Ask;
        // Only has to come out as it went in; it opens nothing.
        let fixture = format!("test-fixture-{}", std::process::id());
        config.security.kitty_file_transfer_password = FileTransferPassword::new(fixture.clone());
        config.selection.word_characters = WordCharacterSet::new(":,");
        let (gui, _) = gui_with_windows(&config, &[1]);

        let theme = EffectiveTheme::resolve(&config, ColorScheme::Dark);
        let seed = gui.pane_initial_state(theme);

        assert_eq!(seed.theme.name, "Solarized Light");
        assert_eq!(seed.color_scheme, ColorScheme::Light);
        assert_eq!(seed.url_detection, UrlDetection::from_config(&config.ui));
        assert_eq!(
            seed.cursor_style,
            CursorVisualStyle::VerticalLineCursorSteady
        );
        let capabilities = |config: &Config| {
            host_capabilities(config, gui.osc99_daemon.get(), gui.clipboard_backend.get())
        };
        assert_ne!(
            capabilities(&config),
            capabilities(&Config::default()),
            "setup: the capabilities differ from the default ones"
        );
        assert_eq!(seed.host_capabilities, capabilities(&config));
        assert_eq!(
            seed.file_transfer_password
                .as_ref()
                .map(FileTransferPassword::expose),
            Some(fixture.as_str())
        );
        assert!((seed.background_transparency.window_opacity - 0.4).abs() < f32::EPSILON);
        assert!(!seed.background_transparency.configured.is_empty());
        assert_eq!(*seed.word_characters, config.selection.word_rule());
        assert_ne!(
            *seed.word_characters,
            Config::default().selection.word_rule()
        );
    }

    #[test]
    fn grid_size_is_cells_times_cell_size() {
        let size = terminal_size_for_grid(100, 40, 9, 17);
        assert_eq!((size.width, size.height), (100, 40));
        assert_eq!(size.pixel_width, 900, "columns x cell width");
        assert_eq!(size.pixel_height, 680, "rows x cell height");
    }

    #[test]
    fn grid_pixel_size_is_unknown_without_a_cell_size() {
        let size = terminal_size_for_grid(100, 40, 0, 0);
        assert_eq!((size.width, size.height), (100, 40));
        assert_eq!((size.pixel_width, size.pixel_height), (0, 0));

        // Each axis is judged on its own cell dimension.
        let size = terminal_size_for_grid(100, 40, 9, 0);
        assert_eq!((size.pixel_width, size.pixel_height), (900, 0));
    }

    #[test]
    fn grid_pixel_size_saturates_instead_of_overflowing() {
        let size = terminal_size_for_grid(usize::MAX, 1, 2, 1);
        assert_eq!(size.pixel_width, usize::MAX);
    }

    // ── the size a split's new pane starts at ────────

    use super::{TitleBarPresence, split_grid_estimate};
    use crate::gui::panes::SplitDirection::{Horizontal, Vertical};
    use freminal_common::config::PaneTitleBar::{Never, Split};

    #[test]
    fn a_split_without_title_bars_halves_the_split_axis() {
        let absent = TitleBarPresence::Absent;
        assert_eq!(
            split_grid_estimate((81, 31), Horizontal, Never, absent),
            (40, 31)
        );
        assert_eq!(
            split_grid_estimate((81, 31), Vertical, Never, absent),
            (81, 15)
        );
    }

    /// A lone pane of 30 rows: beside it the new pane has 30 rows, one of them
    /// its bar; below it, 15 rows, one of them its bar.
    #[test]
    fn the_first_split_allows_for_the_new_title_bar() {
        let absent = TitleBarPresence::Absent;
        assert_eq!(
            split_grid_estimate((80, 30), Horizontal, Split, absent),
            (40, 29)
        );
        assert_eq!(
            split_grid_estimate((80, 30), Vertical, Split, absent),
            (80, 14)
        );
    }

    /// A pane with a bar over 29 rows is 30 rows high.
    #[test]
    fn splitting_a_pane_that_has_a_bar_counts_the_bar_as_room() {
        let shown = TitleBarPresence::Shown;
        assert_eq!(
            split_grid_estimate((80, 29), Horizontal, Split, shown),
            (40, 29)
        );
        assert_eq!(
            split_grid_estimate((80, 29), Vertical, Split, shown),
            (80, 14)
        );
        // The bar goes away with the setting, so its row is terminal again.
        assert_eq!(
            split_grid_estimate((80, 29), Horizontal, Never, shown),
            (40, 30)
        );
        assert_eq!(
            split_grid_estimate((80, 29), Vertical, Never, shown),
            (80, 15)
        );
    }

    #[test]
    fn a_tiny_split_is_never_below_one_by_one() {
        let absent = TitleBarPresence::Absent;
        for direction in [Horizontal, Vertical] {
            assert_eq!(
                split_grid_estimate((1, 1), direction, Split, absent),
                (1, 1)
            );
        }
        // Two rows stacked: one each, which has no room for a bar.
        assert_eq!(
            split_grid_estimate((80, 2), Vertical, Split, absent),
            (80, 1)
        );
        // Four rows stacked: two each, the bar and one row.
        assert_eq!(
            split_grid_estimate((80, 4), Vertical, Split, absent),
            (80, 1)
        );
        assert_eq!(
            split_grid_estimate((80, 6), Vertical, Split, absent),
            (80, 2)
        );
    }
}

/// The spawn sites each entry point passes, observed through the spawns the
/// entry points make. Each spawns a real child (a plain shell), so this is
/// Unix only.
///
/// Every spawn names an existing working directory: with none, the child
/// starts in `$HOME`, which does not exist in a build sandbox, and the spawn
/// fails.
#[cfg(test)]
#[cfg(unix)]
mod spawn_site_tests {
    use super::{
        PaneSpawnSite, PaneTitleBar, TitleBarPresence, current_title_bar, panes,
        spawn_size_for_grid,
    };
    use crate::gui::FreminalGui;
    use crate::gui::effective_theme::EffectiveTheme;
    use crate::gui::layout_ops::{LayoutPaneSpawn, PendingLayoutWindow};
    use crate::gui::pane_exit::PaneExitPolicy;
    use crate::gui::pane_preset::PanePreset;
    use crate::gui::pane_preset::test_support::{ask_shell, private_shell, with_presets};
    use crate::gui::pty::spawn_recorder::{self, RecordedProgram, RecordedSpawn};
    use crate::gui::published_frame_state::PanePointerReportInputs;
    use crate::gui::renderer::WindowPostRenderer;
    use crate::gui::restored_session::{LayoutOpening, LayoutSource};
    use crate::gui::test_support::{RecordingSink, gui_with_windows};
    use crate::gui::window::PerWindowState;
    use freminal_common::args::Args;
    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::config::{Config, load_config_layers};
    use freminal_common::layout::ResolvedLeaf;
    use freminal_common::layout::{ResolvedNode, ResolvedTab, ResolvedWindow};
    use freminal_common::preset::{Preset, PresetEnv};
    use freminal_common::themes::{CATPPUCCIN_MOCHA, DRACULA, NORD, ThemePalette};
    use freminal_windowing::WindowId;
    use std::sync::{Arc, Mutex, OnceLock};

    /// A GUI started with `freminal --shell /bin/sh --hold btop` and its one
    /// window of one tab.
    ///
    /// The command line makes every spawn site tell apart: only the startup
    /// pane runs `btop` and is held, so any other site that wrongly took the
    /// startup choice would record a different spawn. `--shell` points the
    /// panes the tests really spawn at a plain shell.
    fn gui_with_one_window() -> (FreminalGui, PerWindowState) {
        use clap::Parser as _;
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        gui.args = Args::parse_from(["freminal", "--shell", "/bin/sh", "--hold", "btop"])
            .with_execute_folded();
        let win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("the fixture window");
        // New tabs and splits start in the active pane's directory.
        if let Some(pane) = win.tabs.active_tab().active_pane() {
            let mut snapshot = (**pane.arc_swap.load()).clone();
            snapshot.cwd = Some(EXISTING_DIRECTORY.to_owned());
            pane.arc_swap.store(Arc::new(snapshot));
        }
        (gui, win)
    }

    /// A directory that exists wherever the tests run.
    const EXISTING_DIRECTORY: &str = "/";

    /// What a pane that opens the shell and closes with its child records.
    const SHELL_AND_CLOSE: RecordedSpawn = RecordedSpawn {
        program: RecordedProgram::Shell,
        exit_policy: PaneExitPolicy::Close,
    };

    /// Replace the app's config with what reading a file holding `toml`
    /// gives, which is what a reload does: no command-line flag is applied.
    fn reload(gui: &mut FreminalGui, toml: &str) {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("config.toml");
        std::fs::write(&file, toml).expect("write the config");
        let (config, _) = load_config_layers(&[file]).expect("the config loads");
        gui.config = config;
    }

    /// Reload a config whose `[shell] path` is `shell`.
    fn reload_with_shell(gui: &mut FreminalGui, shell: &str) {
        reload(gui, &format!("version = 1\n[shell]\npath = \"{shell}\"\n"));
    }

    /// An app started without `--shell`, and its one window.
    fn gui_without_cli_shell() -> (FreminalGui, PerWindowState) {
        use clap::Parser as _;
        let (mut gui, win) = gui_with_one_window();
        gui.args = Args::parse_from(["freminal"]);
        (gui, win)
    }

    /// A layout leaf with no shell of its own.
    fn leaf_without_shell(preset: Option<&str>) -> ResolvedLeaf {
        ResolvedLeaf {
            id: "main".to_owned(),
            directory: Some(EXISTING_DIRECTORY.to_owned()),
            command: None,
            shell: None,
            env: freminal_common::preset::PresetEnv::default(),
            preset: preset.map(str::to_owned),
            title: None,
            active: true,
        }
    }

    /// Open a new tab, a split and a layout pane, and check that each one's
    /// shell was started as `shell`.
    fn assert_every_new_pane_starts(gui: &FreminalGui, win: &mut PerWindowState, shell: &str) {
        gui.spawn_new_tab(win);
        assert_eq!(win.tabs.tab_count(), 2, "the tab was added");
        assert_eq!(started_as(split_of(win)), shell, "new tab");

        gui.spawn_split_pane(win, panes::SplitDirection::Horizontal);
        assert_eq!(win.tabs.active_tab().pane_tree.pane_count().ok(), Some(2));
        assert_eq!(started_as(split_of(win)), shell, "split");

        let leaf = leaf_pane(gui, &leaf_without_shell(None));
        assert_eq!(started_as(&leaf), shell, "layout pane");
        assert_eq!(
            leaf.shell_program.as_deref(),
            Some(std::path::Path::new(shell)),
            "the history loader is told the same shell"
        );
    }

    fn leaf_pane(gui: &FreminalGui, leaf: &ResolvedLeaf) -> panes::Pane {
        let repaint_handle = Arc::new(OnceLock::new());
        let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));
        let size = spawn_size_for_grid(80, 24, 8, 16);
        gui.spawn_pane_from_leaf(
            leaf,
            LayoutPaneSpawn {
                repaint_handle: &repaint_handle,
                window_post: &window_post,
                initial_size: &size,
                theme: &EffectiveTheme::resolve(&Config::default(), ColorScheme::Dark),
                opening: LayoutOpening::Requested,
            },
            PaneSpawnSite::LayoutPane,
        )
        .expect("the leaf spawned")
        .pane
    }

    /// The program the shell of `pane` was started as.
    fn started_as(pane: &panes::Pane) -> String {
        let answer = ask_shell(&pane.input_tx, &["0"]);
        answer
            .split_once("|0=")
            .map(|(_, program)| program.to_owned())
            .expect("the shell reports its program")
    }

    #[test]
    fn panes_opened_after_a_reload_start_the_new_shell() {
        let (mut gui, mut win) = gui_without_cli_shell();
        let (_old_dir, old) = private_shell();
        let (_new_dir, new) = private_shell();
        reload_with_shell(&mut gui, &old);
        reload_with_shell(&mut gui, &new);

        assert_every_new_pane_starts(&gui, &mut win, &new);
    }

    #[test]
    fn the_cli_shell_still_applies_after_a_reload() {
        let (mut gui, mut win) = gui_with_one_window();
        let (_cli_dir, cli) = private_shell();
        let (_new_dir, new) = private_shell();
        gui.args.shell = Some(cli.clone());
        reload_with_shell(&mut gui, &new);

        assert_every_new_pane_starts(&gui, &mut win, &cli);
    }

    #[test]
    fn a_reload_that_removes_the_shell_returns_to_the_platform_default() {
        let (mut gui, _win) = gui_without_cli_shell();
        reload_with_shell(&mut gui, "/bin/sh");
        assert_eq!(gui.pane_shell(None), Some("/bin/sh"));

        reload(&mut gui, "version = 1\n");
        assert_eq!(gui.pane_shell(None), None);

        reload_with_shell(&mut gui, "");
        assert_eq!(gui.pane_shell(None), None, "an empty path is unset");
    }

    #[test]
    fn a_presets_shell_beats_the_cli_shell_and_the_configured_one() {
        let (mut gui, _win) = gui_with_one_window();
        let (_cli_dir, cli) = private_shell();
        let (_new_dir, new) = private_shell();
        let (_preset_dir, preset_shell) = private_shell();
        gui.args.shell = Some(cli);
        reload_with_shell(&mut gui, &new);
        gui.config = with_presets(
            gui.config.clone(),
            &[(
                "work",
                Preset {
                    shell: Some(preset_shell.clone()),
                    ..Preset::default()
                },
            )],
        );

        let pane = leaf_pane(&gui, &leaf_without_shell(Some("work")));

        assert_eq!(started_as(&pane), preset_shell);
    }

    /// A new tab opens the shell and closes with its child; it does not repeat
    /// the command-line command or hold.
    #[test]
    fn a_new_tab_opens_the_shell_and_closes() {
        let (gui, mut win) = gui_with_one_window();
        drop(spawn_recorder::take());

        gui.spawn_new_tab(&mut win);

        assert_eq!(spawn_recorder::take(), vec![SHELL_AND_CLOSE]);
        assert_eq!(win.tabs.iter().count(), 2, "the tab was added");
    }

    /// A new tab in a collapsed group is spawned as a new tab is, lands last
    /// in the group, shows the group again, and is the tab in view.
    #[test]
    fn a_new_tab_in_a_collapsed_group_expands_it_and_is_last_and_active() {
        use crate::gui::TabBarAction;
        use freminal_common::tab_group::GroupCollapse;

        let (gui, mut win) = gui_with_one_window();
        gui.spawn_new_tab(&mut win);
        let id = win.tabs.create_group_from_tab(0).expect("tab exists");
        win.tabs
            .set_group_collapse(id, GroupCollapse::Collapsed)
            .expect("a tab outside the group is in view");
        drop(spawn_recorder::take());

        gui.dispatch_tab_bar_action(TabBarAction::NewTabInGroup(id), &mut win);

        assert_eq!(spawn_recorder::take(), vec![SHELL_AND_CLOSE]);
        let groups: Vec<_> = win
            .tabs
            .iter()
            .map(super::super::tabs::Tab::group)
            .collect();
        assert_eq!(groups, vec![Some(id), Some(id), None]);
        assert_eq!(win.tabs.active_index(), 1, "the new tab is in view");
        assert_eq!(
            win.tabs.group(id).map(|g| g.collapse),
            Some(GroupCollapse::Expanded)
        );
    }

    /// A tab spawned for a group that vanished in between is kept, as a plain
    /// new tab, rather than dropped with its shell running.
    #[test]
    fn a_new_tab_for_a_vanished_group_stays_as_a_plain_tab() {
        use crate::gui::TabBarAction;
        use crate::gui::tab_groups::TabGroupId;

        let (gui, mut win) = gui_with_one_window();
        let gone = TabGroupId::first();
        assert!(win.tabs.group(gone).is_none(), "setup: no such group");

        gui.dispatch_tab_bar_action(TabBarAction::NewTabInGroup(gone), &mut win);

        assert_eq!(win.tabs.tab_count(), 2);
        assert_eq!(win.tabs.active_index(), 1);
        assert!(win.tabs.iter().all(|t| t.group().is_none()));
    }

    /// A split opens the shell and closes with its child; it does not repeat
    /// the command-line command or hold.
    #[test]
    fn a_split_opens_the_shell_and_closes() {
        let (gui, mut win) = gui_with_one_window();
        drop(spawn_recorder::take());

        gui.spawn_split_pane(&mut win, panes::SplitDirection::Horizontal);

        assert_eq!(spawn_recorder::take(), vec![SHELL_AND_CLOSE]);
        assert_eq!(
            win.tabs.active_tab().pane_tree.pane_count().ok(),
            Some(2),
            "the pane was added"
        );
    }

    /// Zoom the focused pane, as the key binding does.
    fn zoom_focused(win: &mut PerWindowState) -> panes::PaneId {
        let tab = win.tabs.active_tab_mut();
        let focused = tab.active_pane;
        tab.zoomed_pane = Some(focused);
        focused
    }

    /// The new pane is the focused one, so a zoom left on the old pane would
    /// hide it while it takes the keys.
    #[test]
    fn a_split_while_zoomed_ends_the_zoom() {
        let (gui, mut win) = gui_with_one_window();
        let old = zoom_focused(&mut win);

        gui.spawn_split_pane(&mut win, panes::SplitDirection::Horizontal);

        let tab = win.tabs.active_tab();
        assert_ne!(tab.active_pane, old);
        assert_eq!(tab.zoomed_pane, None);
    }

    /// Publish what a drawn frame publishes for the focused pane: a central
    /// area `rows` cells high at a scale of 1, and a last sent grid.
    fn drawn(win: &mut PerWindowState, rows: u16, last_sent: (usize, usize)) {
        let (_, cell_h) = win.terminal_widget.cell_size();
        let height = f32::from(u16::try_from(cell_h).expect("a small cell")) * f32::from(rows);
        win.published
            .publish_cached_central_rect(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, height),
            ));
        let focused = win.tabs.active_tab().active_pane;
        win.published.publish_pane_pointer_report_inputs(
            focused,
            PanePointerReportInputs {
                pixels_per_point: 1.0,
                ..PanePointerReportInputs::default()
            },
        );
        if let Some(pane) = win.tabs.active_tab_mut().pane_tree.find_mut(focused) {
            pane.view_state.last_sent_size = last_sent;
        }
    }

    /// A pane split off in this frame has published nothing, and splitting it
    /// again must still allow for its bar. With 31 rows sent, the first split
    /// gives 32 / 2 - 1 = 15 rows and the second (15 + 1) / 2 - 1 = 7.
    #[test]
    fn a_second_split_before_a_frame_allows_for_the_new_panes_bar() {
        let (gui, mut win) = gui_with_one_window();
        drawn(&mut win, 32, (80, 32));
        let split = panes::SplitDirection::Vertical;

        gui.spawn_split_pane(&mut win, split);
        assert_eq!(split_of(&win).view_state.last_sent_size, (80, 15));

        gui.spawn_split_pane(&mut win, split);
        assert_eq!(split_of(&win).view_state.last_sent_size, (80, 7));
    }

    /// The estimate reads whether the focused pane has a bar from the last
    /// frame's layout. With 29 rows sent, a pane without one gives 29 / 2 - 1
    /// = 13 rows and a pane with one (29 + 1) / 2 - 1 = 14.
    #[test]
    fn a_splits_starting_rows_follow_the_focused_panes_title_bar() {
        let (gui, mut win) = gui_with_one_window();
        let split = panes::SplitDirection::Vertical;
        let rows = |win: &PerWindowState| {
            FreminalGui::initial_size_for_split(win, split, PaneTitleBar::Split)
                .terminal
                .height
        };

        assert_eq!(
            current_title_bar(&win, PaneTitleBar::Split),
            TitleBarPresence::Absent,
            "nothing drawn yet"
        );
        drawn(&mut win, 30, (80, 29));
        assert_eq!(rows(&win), 13, "a lone pane has no bar");

        gui.spawn_split_pane(&mut win, panes::SplitDirection::Horizontal);
        drawn(&mut win, 30, (40, 29));
        assert_eq!(rows(&win), 14, "a split pane has one");

        win.tabs.active_tab_mut().zoomed_pane = Some(win.tabs.active_tab().active_pane);
        drawn(&mut win, 30, (80, 29));
        assert_eq!(rows(&win), 13, "a zoomed pane has none");
    }

    /// The new pane starts at the estimate made with the configured setting,
    /// which is the grid it records as sent: half of 30 rows, less its bar
    /// when panes have one.
    #[test]
    fn a_split_starts_its_pane_at_the_configured_title_bar_setting() {
        for (setting, rows) in [(PaneTitleBar::Split, 14), (PaneTitleBar::Never, 15)] {
            let (mut gui, mut win) = gui_with_one_window();
            gui.config.tabs.pane_title_bar = setting;
            drawn(&mut win, 30, (80, 30));

            gui.spawn_split_pane(&mut win, panes::SplitDirection::Vertical);

            assert_eq!(
                split_of(&win).view_state.last_sent_size,
                (80, rows),
                "{setting:?}"
            );
        }
    }

    #[test]
    fn a_split_that_fails_leaves_the_zoom() {
        let (mut gui, mut win) = gui_with_one_window();
        gui.args.shell = Some("/nonexistent/shell".to_owned());
        let old = zoom_focused(&mut win);

        gui.spawn_split_pane(&mut win, panes::SplitDirection::Horizontal);

        let tab = win.tabs.active_tab();
        assert_eq!(tab.pane_tree.pane_count().ok(), Some(1), "setup: no split");
        assert_eq!(tab.zoomed_pane, Some(old));
    }

    /// A layout leaf spawns with the site its caller names: the startup first
    /// pane is held, any other layout pane is not, and neither runs the
    /// command-line command.
    #[test]
    fn a_layout_leaf_spawns_with_the_site_it_is_given() {
        let (gui, _win) = gui_with_one_window();
        let leaf = ResolvedLeaf {
            id: "main".to_owned(),
            directory: Some(EXISTING_DIRECTORY.to_owned()),
            command: None,
            shell: Some("/bin/sh".to_owned()),
            env: freminal_common::preset::PresetEnv::default(),
            preset: None,
            title: None,
            active: true,
        };
        let repaint_handle = Arc::new(OnceLock::new());
        let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));
        let size = spawn_size_for_grid(80, 24, 8, 16);

        for (site, expected_exit_policy) in [
            (PaneSpawnSite::StartupLayoutFirstPane, PaneExitPolicy::Hold),
            (PaneSpawnSite::LayoutPane, PaneExitPolicy::Close),
        ] {
            drop(spawn_recorder::take());

            let pane = gui.spawn_pane_from_leaf(
                &leaf,
                LayoutPaneSpawn {
                    repaint_handle: &repaint_handle,
                    window_post: &window_post,
                    initial_size: &size,
                    theme: &EffectiveTheme::resolve(&Config::default(), ColorScheme::Dark),
                    opening: LayoutOpening::Requested,
                },
                site,
            );

            assert!(pane.is_some(), "{site:?}: the leaf spawned");
            assert_eq!(
                spawn_recorder::take(),
                vec![RecordedSpawn {
                    program: RecordedProgram::Shell,
                    exit_policy: expected_exit_policy,
                }],
                "{site:?}"
            );
        }
    }

    /// A layout pane whose shell does not exist is not created, raises one
    /// error toast, and records a message naming the shell and the reason.
    #[test]
    fn a_layout_leaf_with_a_missing_shell_records_why() {
        let (gui, _win) = gui_with_one_window();
        let missing = "/nonexistent/freminal-test-shell";
        let leaf = ResolvedLeaf {
            id: "broken".to_owned(),
            directory: Some(EXISTING_DIRECTORY.to_owned()),
            command: None,
            shell: Some(missing.to_owned()),
            env: freminal_common::preset::PresetEnv::default(),
            preset: None,
            title: None,
            active: true,
        };
        let repaint_handle = Arc::new(OnceLock::new());
        let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));
        let size = spawn_size_for_grid(80, 24, 8, 16);

        let pane = gui.spawn_pane_from_leaf(
            &leaf,
            LayoutPaneSpawn {
                repaint_handle: &repaint_handle,
                window_post: &window_post,
                initial_size: &size,
                theme: &EffectiveTheme::resolve(&Config::default(), ColorScheme::Dark),
                opening: LayoutOpening::Requested,
            },
            PaneSpawnSite::LayoutPane,
        );

        assert!(pane.is_none(), "the pane was not created");
        assert_eq!(gui.toasts.borrow().len(), 1, "one error toast");
        let recorded = gui
            .last_layout_spawn_error
            .borrow()
            .clone()
            .expect("the failure is recorded");
        assert!(recorded.contains(missing), "{recorded}");
        assert!(recorded.contains("shell"), "{recorded}");
        assert!(recorded.contains("does not exist"), "{recorded}");
    }

    /// The startup "Failed to start session" panel names the layout pane's
    /// shell that failed and why, and consumes the recorded message.
    #[test]
    fn the_session_failure_panel_shows_the_last_layout_pane_error() {
        let (mut gui, _win) = gui_with_one_window();
        let missing = "/nonexistent/freminal-test-shell";
        let leaf = ResolvedLeaf {
            id: "broken".to_owned(),
            directory: Some(EXISTING_DIRECTORY.to_owned()),
            command: None,
            shell: Some(missing.to_owned()),
            env: freminal_common::preset::PresetEnv::default(),
            preset: None,
            title: None,
            active: true,
        };
        let repaint_handle = Arc::new(OnceLock::new());
        let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));
        let size = spawn_size_for_grid(80, 24, 8, 16);
        let pane = gui.spawn_pane_from_leaf(
            &leaf,
            LayoutPaneSpawn {
                repaint_handle: &repaint_handle,
                window_post: &window_post,
                initial_size: &size,
                theme: &EffectiveTheme::resolve(&Config::default(), ColorScheme::Dark),
                opening: LayoutOpening::Requested,
            },
            PaneSpawnSite::StartupLayoutFirstPane,
        );
        assert!(pane.is_none(), "the pane was not created");

        gui.report_startup_session_failure();

        let (title, detail) = gui.fatal_error.clone().expect("a fatal panel");
        assert_eq!(title, "Failed to start session");
        assert!(detail.contains(missing), "{detail}");
        assert!(detail.contains("does not exist"), "{detail}");
        assert!(gui.last_layout_spawn_error.borrow().is_none(), "consumed");
    }

    /// A preset that starts `shell`, types a command that would leave
    /// `marker` behind, sets a variable and `TERM`, and has its own theme.
    fn split_preset(shell: &str, marker: &std::path::Path) -> Preset {
        Preset {
            dark_theme: Some("dracula".to_owned()),
            light_theme: Some("solarized-light".to_owned()),
            shell: Some(shell.to_owned()),
            command: Some(format!("touch '{}'", marker.display())),
            env: PresetEnv::new(std::collections::BTreeMap::from([
                ("PRESET_VAR".to_owned(), "from-the-preset".to_owned()),
                ("TERM".to_owned(), "xterm-preset".to_owned()),
            ])),
            ..Preset::default()
        }
    }

    fn split_of(win: &PerWindowState) -> &panes::Pane {
        win.tabs
            .active_tab()
            .active_pane()
            .expect("the new pane has focus")
    }

    #[test]
    fn a_split_inherits_the_focused_panes_preset_and_types_no_command() {
        let (mut gui, mut win) = gui_with_one_window();
        let (_shell_dir, shell) = private_shell();
        let marker_dir = tempfile::tempdir().expect("tempdir");
        let marker = marker_dir.path().join("ran");
        gui.config = with_presets(
            gui.config.clone(),
            &[("work", split_preset(&shell, &marker))],
        );
        let preset = PanePreset::named("work", &gui.config);
        let focused = win.tabs.active_tab().active_pane;
        if let Some(pane) = win.tabs.active_tab_mut().pane_tree.find_mut(focused) {
            pane.preset = preset;
        }

        gui.spawn_split_pane(&mut win, panes::SplitDirection::Horizontal);

        let pane = split_of(&win);
        assert_ne!(pane.id, focused);
        assert_eq!(pane.preset.name(), Some("work"));
        assert_eq!(
            pane.shell_program.as_deref(),
            Some(std::path::Path::new(&shell)),
            "the preset's shell beats --shell"
        );
        assert_eq!(
            ask_shell(&pane.input_tx, &["PRESET_VAR"]),
            "TERM=xterm-preset|PRESET_VAR=from-the-preset"
        );
        assert!(!marker.exists(), "a split types no preset command");

        // The window's OS preference is light, and so is the seed palette.
        let expected = EffectiveTheme::resolve(&gui.config, win.os_color_scheme);
        let expected = pane.preset.palette(expected).name.clone();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let snap = pane.arc_swap.load();
            if snap.term_width > 0 {
                assert_eq!(snap.theme.name, expected);
                break;
            }
            assert!(std::time::Instant::now() < deadline, "no snapshot");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_split_of_a_pane_whose_preset_is_gone_uses_the_global_shell() {
        let (gui, mut win) = gui_with_one_window();
        let preset = PanePreset::named("gone", &gui.config);
        let focused = win.tabs.active_tab().active_pane;
        if let Some(pane) = win.tabs.active_tab_mut().pane_tree.find_mut(focused) {
            pane.preset = preset;
        }

        gui.spawn_split_pane(&mut win, panes::SplitDirection::Horizontal);

        let pane = split_of(&win);
        assert_ne!(pane.id, focused);
        assert_eq!(pane.preset.name(), Some("gone"), "the name is kept");
        assert_eq!(
            pane.shell_program.as_deref(),
            Some(std::path::Path::new("/bin/sh")),
            "the --shell of the fixture"
        );
        assert_eq!(gui.toasts.borrow().len(), 0, "no toast for a split");
    }

    // ── Panes opened while a theme is previewed ──────

    /// Wait for the first snapshot `pane` publishes with `theme`. The
    /// placeholder a pane starts with (zero width) does not count.
    fn wait_for_theme(pane: &panes::Pane, theme: &ThemePalette) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let snap = pane.arc_swap.load();
            if snap.term_width > 0 && snap.theme.name == theme.name {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "pane {} shows {}, not {}",
                pane.id,
                snap.theme.name,
                theme.name
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// The first snapshot `pane` publishes must already have `theme`.
    fn assert_starts_in(pane: &panes::Pane, theme: &ThemePalette) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let snap = pane.arc_swap.load();
            if snap.term_width > 0 {
                assert_eq!(snap.theme.name, theme.name, "pane {}", pane.id);
                return;
            }
            assert!(std::time::Instant::now() < deadline, "no snapshot");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Discard the previews, the way a close from inside the window's frame
    /// does.
    fn cancel_preview(gui: &mut FreminalGui, win: &mut PerWindowState) {
        gui.end_settings_session(&RecordingSink::default(), Some(win));
    }

    #[test]
    fn a_theme_built_at_run_time_reaches_a_pane_and_is_freed_when_replaced() {
        let (gui, mut win) = gui_with_one_window();
        gui.spawn_new_tab(&mut win);
        let pane = split_of(&win);
        let mut palette = DRACULA;
        palette.ansi[1] = (1, 2, 3);
        let palette = std::sync::Arc::new(palette);
        let held = std::sync::Arc::downgrade(&palette);

        pane.input_tx
            .send(freminal_terminal_emulator::io::InputEvent::ThemeChange(
                palette.into(),
            ))
            .expect("the pane is running");
        wait_for_theme(pane, &DRACULA);
        assert_eq!(pane.arc_swap.load().resolved_colors.palette[1], (1, 2, 3));
        assert!(held.upgrade().is_some(), "the pane holds the theme");

        pane.input_tx
            .send(freminal_terminal_emulator::io::InputEvent::ThemeChange(
                (&NORD).into(),
            ))
            .expect("the pane is running");
        wait_for_theme(pane, &NORD);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while held.upgrade().is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "a replaced theme is still held"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_tab_opened_during_a_preview_starts_in_it_and_cancel_takes_it_back() {
        let (mut gui, mut win) = gui_with_one_window();
        gui.preview_theme = Some((&NORD).into());

        gui.spawn_new_tab(&mut win);

        assert_starts_in(split_of(&win), &NORD);
        cancel_preview(&mut gui, &mut win);
        wait_for_theme(split_of(&win), &CATPPUCCIN_MOCHA);
    }

    #[test]
    fn a_split_made_during_a_preview_starts_in_it_and_cancel_takes_it_back() {
        let (mut gui, mut win) = gui_with_one_window();
        gui.preview_theme = Some((&NORD).into());

        gui.spawn_split_pane(&mut win, panes::SplitDirection::Horizontal);

        assert_starts_in(split_of(&win), &NORD);
        cancel_preview(&mut gui, &mut win);
        wait_for_theme(split_of(&win), &CATPPUCCIN_MOCHA);
    }

    #[test]
    fn a_preset_tab_opened_during_a_preview_keeps_the_presets_theme() {
        let (mut gui, mut win) = gui_with_one_window();
        let (_shell_dir, shell) = private_shell();
        gui.config = with_presets(
            gui.config.clone(),
            &[(
                "work",
                Preset {
                    dark_theme: Some("dracula".to_owned()),
                    shell: Some(shell),
                    ..Preset::default()
                },
            )],
        );
        gui.preview_theme = Some((&NORD).into());

        gui.open_preset_tab(&mut win, "work");

        assert_starts_in(split_of(&win), &DRACULA);
    }

    /// A layout window of one pane.
    fn one_leaf_window() -> ResolvedWindow {
        ResolvedWindow {
            size: None,
            position: None,
            monitor: None,
            tab_groups: Vec::new(),
            tabs: vec![ResolvedTab {
                title: None,
                custom_name: None,
                root: Some(ResolvedNode::Leaf(leaf_without_shell(None))),
                active: true,
                group: None,
            }],
        }
    }

    #[test]
    fn layout_panes_loaded_during_a_preview_start_in_it_and_cancel_takes_it_back() {
        use clap::Parser as _;
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        // The pane is asked a question, so it must not run `$SHELL`, whose
        // startup files can take any time and discard what was typed early.
        gui.args = Args::parse_from(["freminal", "--shell", "/bin/sh"]);
        gui.preview_theme = Some((&NORD).into());
        let window_id = WindowId::for_test(1);
        let _ = gui.apply_layout_to_window(
            &one_leaf_window(),
            LayoutSource::Library,
            LayoutOpening::Requested,
            window_id,
        );
        let loaded = |gui: &FreminalGui| {
            let win = gui.windows.get(&window_id).expect("the window");
            split_of(win).arc_swap.clone()
        };
        let snapshots = loaded(&gui);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while snapshots.load().term_width == 0 {
            assert!(std::time::Instant::now() < deadline, "no snapshot");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // The load also sends the pane its theme. Once the shell has answered,
        // everything sent before the question has been handled.
        let pane = split_of(&gui.windows[&window_id]);
        let _ = ask_shell(&pane.input_tx, &["0"]);
        wait_for_theme(pane, &NORD);

        gui.end_settings_session(&RecordingSink::default(), None);
        wait_for_theme(split_of(&gui.windows[&window_id]), &CATPPUCCIN_MOCHA);
    }

    #[test]
    fn a_layout_window_opened_during_a_preview_starts_in_it() {
        use clap::Parser as _;
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        // It must not run `$SHELL`, whose startup files are the host's and can
        // take any time.
        gui.args = Args::parse_from(["freminal", "--shell", "/bin/sh"]);
        gui.preview_theme = Some((&NORD).into());
        gui.pending_layout_windows
            .push_back(PendingLayoutWindow::new(
                one_leaf_window(),
                LayoutSource::Library,
                LayoutOpening::Requested,
            ));
        let window_id = WindowId::for_test(2);

        gui.build_window_from_pending_layout(
            window_id,
            &egui::Context::default(),
            None,
            (640, 480),
            ColorScheme::Dark,
            None,
        )
        .expect("the window was built");

        assert_starts_in(split_of(&gui.windows[&window_id]), &NORD);
    }
}
