// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use freminal_common::buffer_states::url_detection::UrlDetection;
use freminal_common::config::Config;
use freminal_common::send_or_log;
use freminal_terminal_emulator::io::InputEvent;
use freminal_windowing::WindowId;
use tracing::{error, warn};

use super::FreminalGui;
use super::follow_up_frame::RepaintSink;
use super::fonts::{ChromeFonts, SettingsFonts};
use super::host_capabilities::background_transparency;
use super::ligature_shaping::LigatureShaping;
use super::menu_bar_visibility::{MenuBarSessionOverride, MenuBarVisibility};
use super::osc99::{Osc99Filter, Osc99Registry};
use super::pane_preset::ThemePush;
use super::panes::Pane;
use super::settings::SettingsAction;
use super::visual_preview::{
    self, FONT_PREVIEW_DEBOUNCE, FontPreview, PATH_PREVIEW_DEBOUNCE, PreviewTrigger,
    PreviewedTheme, VisualPreview, VisualPreviewDiff,
};
use super::window::{PerWindowState, ThemeResend};

/// The windowing layer's Option-as-Alt setting for the configured
/// `[keyboard] macos_option_as_alt` policy.
///
/// The windowing crate owns its own enum so it needs no config types; this is
/// the one place the two are tied together. It is used when a terminal window
/// is created, on every config apply, and by the Reload Config action, so a
/// change to the policy reaches windows that are already open.
pub(super) const fn option_as_alt_for(
    policy: freminal_common::config::MacosOptionAsAlt,
) -> freminal_windowing::OptionAsAlt {
    use freminal_common::config::MacosOptionAsAlt;
    use freminal_windowing::OptionAsAlt;
    match policy {
        MacosOptionAsAlt::None => OptionAsAlt::None,
        MacosOptionAsAlt::Left => OptionAsAlt::OnlyLeft,
        MacosOptionAsAlt::Right => OptionAsAlt::OnlyRight,
        MacosOptionAsAlt::Both => OptionAsAlt::Both,
    }
}

/// The repaint requests a preview change makes, so that a test can run one
/// without an event loop.
pub(super) trait PreviewRepaintSink: RepaintSink {
    /// Ask for a repaint of `window_id` once `delay` has passed.
    fn request_repaint_after(&self, window_id: WindowId, delay: Duration);
}

impl PreviewRepaintSink for freminal_windowing::WindowHandle<'_> {
    fn request_repaint_after(&self, window_id: WindowId, delay: Duration) {
        // Inherent method of the same name: this delegates, it does not recurse.
        Self::request_repaint_after(self, window_id, delay);
    }
}

/// Whether a theme preview change sent the panes a theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThemePanes {
    /// Panes were sent a theme, so the windows need a repaint.
    Sent,
    /// Nothing was sent.
    Untouched,
}

/// Why Reload Config has nothing to do: no config file was given with
/// `--config`, and none of the normal config layers exists.
pub(super) const NO_CONFIG_FILE: &str = "No config file was found.";

/// Every window in `windows`, followed by `current` when there is one.
///
/// `update()` removes the window it is rendering from `FreminalGui::windows`
/// for the duration of the frame, so a fan-out run from inside that frame
/// (Reload Config) walks the map and must add that window itself or its panes
/// miss the change. Works for `&W` and `&mut W` items alike. `current` must
/// not also be in `windows`, or it would be visited twice.
fn with_current<W>(
    windows: impl IntoIterator<Item = W>,
    current: Option<W>,
) -> impl Iterator<Item = W> {
    windows.into_iter().chain(current)
}

/// What became of an `osc99_filters` change handed to
/// [`install_osc99_filter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Osc99FilterInstall {
    /// The registry took the filter.
    Applied,
    /// The registry was busy: the filter waits in the pending slot for
    /// [`apply_pending_osc99_filter`].
    Deferred,
    /// The registry and the pending slot were both busy, so the change is
    /// lost until the setting changes again. Nothing holds the slot across a
    /// call, so this does not happen in practice.
    Dropped,
}

/// Install `filter` as the registry's user filter, or park it in `pending`
/// (replacing any older parked filter: only the latest change matters) when
/// the registry is busy. A successful install also clears `pending`, so an
/// older parked filter can never overwrite a newer one.
fn install_osc99_filter(
    registry: &RefCell<Osc99Registry>,
    pending: &RefCell<Option<Osc99Filter>>,
    filter: Osc99Filter,
) -> Osc99FilterInstall {
    if let Ok(mut registry) = registry.try_borrow_mut() {
        registry.set_filter(filter);
        if let Ok(mut pending) = pending.try_borrow_mut() {
            *pending = None;
        }
        return Osc99FilterInstall::Applied;
    }
    pending
        .try_borrow_mut()
        .map_or(Osc99FilterInstall::Dropped, |mut pending| {
            *pending = Some(filter);
            Osc99FilterInstall::Deferred
        })
}

/// Install the filter parked by [`install_osc99_filter`], if there is one and
/// the registry is free now. A busy registry leaves it parked for the next
/// attempt.
pub(super) fn apply_pending_osc99_filter(
    registry: &RefCell<Osc99Registry>,
    pending: &RefCell<Option<Osc99Filter>>,
) {
    let (Ok(mut registry), Ok(mut pending)) = (registry.try_borrow_mut(), pending.try_borrow_mut())
    else {
        return;
    };
    if let Some(filter) = pending.take() {
        registry.set_filter(filter);
    }
}

impl FreminalGui {
    /// Recompile the OSC 99 user filter when `new_cfg` changes
    /// `[notifications] osc99_filters`, logging each invalid rule.
    ///
    /// Compares against `self.config`, so it must run before `self.config`
    /// is replaced. A busy registry parks the filter, and the next frame's
    /// [`apply_pending_osc99_filter`] installs it, so the change is not lost.
    fn apply_osc99_filters(&self, new_cfg: &Config) {
        if new_cfg.notifications.osc99_filters == self.config.notifications.osc99_filters {
            return;
        }
        let filter =
            super::osc99::Osc99Filter::compile_logged(&new_cfg.notifications.osc99_filters);
        match install_osc99_filter(&self.osc99_registry, &self.pending_osc99_filter, filter) {
            Osc99FilterInstall::Applied => {}
            Osc99FilterInstall::Deferred => {
                warn!("OSC 99 registry busy; osc99_filters change deferred to the next frame");
            }
            Osc99FilterInstall::Dropped => {
                warn!("OSC 99 registry and pending filter busy; osc99_filters change not applied");
            }
        }
    }

    /// The Option-as-Alt setting each terminal window in `self.windows` should
    /// have under the configured `[keyboard] macos_option_as_alt`.
    ///
    /// The settings window is left out: its text fields must keep composing
    /// characters. The map holds terminal windows only, so the filter is
    /// defensive, matching the one `update()` applies to the same id.
    fn option_as_alt_updates(&self) -> Vec<(WindowId, freminal_windowing::OptionAsAlt)> {
        let value = option_as_alt_for(self.config.keyboard.macos_option_as_alt);
        self.windows
            .keys()
            .copied()
            .filter(|&wid| Some(wid) != self.settings_window_id)
            .map(|wid| (wid, value))
            .collect()
    }

    /// Replace `self.config` with `new_cfg` and broadcast every derived
    /// state change — theme, font, keybindings, URL detection, background
    /// image, shader source, opacity, and theme-mode updates — to every
    /// pane in every window.
    ///
    /// Called from both the Settings "Apply" path (`SettingsAction::Applied`)
    /// and the "Reload Config" menu action.  A single
    /// definition keeps the two paths in lock-step; any new config-derived
    /// side-effect only needs to be added here.
    ///
    /// The caller is responsible for having already produced `new_cfg`
    /// (either from the settings draft or by re-reading `config.toml`).
    ///
    /// `current` is the window being rendered, when the caller runs inside a
    /// terminal window's `update()` (Reload Config): that window is out of
    /// `self.windows` for the frame, so every per-window change below visits it
    /// in addition to the map. Pass `None` when no window is out of the map
    /// (the Settings window's Apply).
    ///
    /// That same out-of-map window is the caller's job for the Option-as-Alt
    /// setting on the OS window, exactly as it is for the repaint requests
    /// below: this only reaches the windows in the map, and `PerWindowState`
    /// does not know its own `WindowId`.
    pub(super) fn apply_new_config(
        &mut self,
        new_cfg: Config,
        handle: &freminal_windowing::WindowHandle<'_>,
        current: Option<&mut PerWindowState>,
    ) {
        self.apply_config_state(new_cfg, current);

        // `self.config` is the new config now, so this is the new policy.
        for (wid, value) in self.option_as_alt_updates() {
            handle.set_option_as_alt(wid, value);
        }

        // Request repaint on all terminal windows so changes are visible.
        // The theme reaches the terminal chrome via the PTY round-trip
        // (snap.theme), so an immediate repaint may re-read a stale snapshot;
        // a short follow-up repaint guarantees the restyle lands even on an
        // idle terminal.
        for &wid in self.windows.keys() {
            handle.request_repaint(wid);
            handle.request_repaint_after(wid, std::time::Duration::from_millis(50));
        }
    }

    /// [`Self::apply_new_config`] without the repaint requests: replace
    /// `self.config` with `new_cfg` and broadcast every derived state change.
    ///
    /// Split out because the repaint half needs a live event loop
    /// (`WindowHandle`) and nothing else here does, which is what lets a test
    /// drive the whole broadcast against real panes.
    #[allow(clippy::too_many_lines)] // Broadcasts 7 distinct config dimensions.
    fn apply_config_state(&mut self, new_cfg: Config, mut current: Option<&mut PerWindowState>) {
        // The theme is being committed: drop the live preview override so
        // chrome styling returns to the snapshot's theme (which now carries the
        // committed theme via the broadcast below). Keeping the override pinned
        // would break per-window Auto-mode (OS dark/light) theming, which the
        // global override cannot represent.
        //
        // A preview may have changed a pane whose committed palette is the one
        // it had before, so its end is a reason to push on its own.
        let preview_showing = self.preview_theme.take();
        let presets_changed = new_cfg.presets != self.config.presets;

        // Apply theme and preset changes to all windows.
        for win in with_current(self.windows.values_mut(), current.as_deref_mut()) {
            // Compared by palette, not by name: a custom theme can change its
            // colours under the name it had.
            let before = win.effective_theme(&self.config);
            let after = win.effective_theme(&new_cfg);
            let resend = if preview_showing.is_some()
                || presets_changed
                || before.palette != after.palette
                || before.color_scheme != after.color_scheme
            {
                ThemeResend::EveryPane
            } else {
                ThemeResend::ChangedPanes
            };
            win.commit_presets_and_theme(&new_cfg, &self.config, resend);
        }

        // Apply font changes to all windows.
        for win in with_current(self.windows.values_mut(), current.as_deref_mut()) {
            let font_changed = win.terminal_widget.apply_config_changes_no_ctx(&new_cfg);
            if font_changed {
                win.invalidate_all_pane_atlases();
            }
        }

        self.binding_map = new_cfg.build_binding_map().unwrap_or_else(|e| {
            error!("Failed to rebuild binding map after config apply: {e}. Using defaults.");
            freminal_common::keybindings::BindingMap::default()
        });

        // Broadcast auto URL detection toggle to all panes when changed.
        if new_cfg.ui.auto_detect_urls != self.config.ui.auto_detect_urls {
            let detection = UrlDetection::from_config(&new_cfg.ui);
            for win in with_current(self.windows.values(), current.as_deref()) {
                for tab in &win.tabs {
                    match tab.pane_tree.iter_panes() {
                        Ok(panes) => {
                            for pane in panes {
                                send_or_log!(
                                    pane.input_tx,
                                    InputEvent::AutoDetectUrls(detection),
                                    "Failed to send AutoDetectUrls to PTY thread"
                                );
                            }
                        }
                        Err(e) => {
                            error!(
                                "iter_panes() failed on tab during auto URL \
                                 apply: {e}; skipping this tab"
                            );
                        }
                    }
                }
            }
        }

        // Broadcast the double-click word rule to all panes when either key
        // changed. One `Arc` is shared by every pane, so each pane's buffer
        // and snapshots hold the same rule.
        if new_cfg.selection.word_characters != self.config.selection.word_characters
            || new_cfg.selection.word_characters_forward
                != self.config.selection.word_characters_forward
        {
            let rule = Arc::new(new_cfg.selection.word_rule());
            for win in with_current(self.windows.values(), current.as_deref()) {
                for tab in &win.tabs {
                    match tab.pane_tree.iter_panes() {
                        Ok(panes) => {
                            for pane in panes {
                                send_or_log!(
                                    pane.input_tx,
                                    InputEvent::WordCharactersChange(Arc::clone(&rule)),
                                    "Failed to send WordCharactersChange to PTY thread"
                                );
                            }
                        }
                        Err(e) => {
                            error!(
                                "iter_panes() failed on tab during word characters \
                                 apply: {e}; skipping this tab"
                            );
                        }
                    }
                }
            }
        }

        // Broadcast cursor shape/blink changes to all panes.
        // Like the initial pane-spawn seed, this only supplies the value in
        // effect until a running program's own DECSCUSR / `XTCBlink`
        // request overrides it, exactly as on a real terminal.
        if new_cfg.cursor.shape != self.config.cursor.shape
            || new_cfg.cursor.blink != self.config.cursor.blink
        {
            let style = freminal_common::cursor::CursorVisualStyle::from_config(
                &new_cfg.cursor.shape,
                new_cfg.cursor.blink,
            );
            for win in with_current(self.windows.values(), current.as_deref()) {
                for tab in &win.tabs {
                    match tab.pane_tree.iter_panes() {
                        Ok(panes) => {
                            for pane in panes {
                                send_or_log!(
                                    pane.input_tx,
                                    InputEvent::CursorConfigChange(style.clone()),
                                    "Failed to send CursorConfigChange to PTY thread"
                                );
                            }
                        }
                        Err(e) => {
                            error!(
                                "iter_panes() failed on tab during cursor config \
                                 apply: {e}; skipping this tab"
                            );
                        }
                    }
                }
            }
        }

        // Broadcast the background transparency settings to all panes when
        // they changed (Reload Config; an Apply that was previewed already
        // delivered the opacity).
        let transparency = background_transparency(&new_cfg);
        if transparency != background_transparency(&self.config) {
            for win in with_current(self.windows.values(), current.as_deref()) {
                win.send_background_transparency(transparency);
            }
        }

        // Broadcast host-dependent capability changes to all panes, e.g. when the OSC 99 routing gains or loses a system leg.
        self.broadcast_config_host_capabilities(
            &self.config,
            &new_cfg,
            self.osc99_daemon.get(),
            current.as_deref(),
        );

        self.apply_osc99_filters(&new_cfg);

        // A configured menu bar visibility that differs from the live one
        // (reload from disk, or an Apply that was not previewed) replaces the
        // session-only `ToggleMenuBar` override, like a Settings preview of it.
        if new_cfg.ui.hide_menu_bar != self.config.ui.hide_menu_bar {
            self.menu_bar_override = MenuBarSessionOverride::FollowConfig;
        }

        self.config = new_cfg;
        self.mark_settings_fonts_due();

        // Routing may now use the system leg: have the notification service
        // up before the next OSC 99 is routed, not at the next frame.
        // Only Linux/BSD has a notification service to start.
        #[cfg(all(unix, not(target_os = "macos")))]
        self.ensure_notification_service_started();

        // Adopt the persisted chrome style profile. A previewed
        // profile may have set `gui_theme` ephemerally; on Apply we re-derive it
        // from the now-saved config so it persists. On a cancelled preview, the
        // saved config still carries the original profile, so this also reverts
        // an un-applied preview to the persisted value.
        self.gui_theme = self.config.chrome.profile.defaults();

        // Keep the previewer's "currently applied" baseline in sync with the
        // just-committed config. Every draft edit before
        // Apply already flows through `apply_visual_preview` via
        // `SettingsAction::Preview`, so this is normally a no-op; it matters
        // when a config changes without going through that flow at all --
        // e.g. "Reload Config", which also calls this function.
        self.applied_preview = VisualPreview::from_config(&self.config);

        // Discard any pending font-preview debounce stash and re-baseline it
        // to the just-committed font. `font_manager`
        // already reflects `new_cfg.font` for real via
        // `apply_config_changes_no_ctx` above; without this, a stash left
        // over from an in-progress edit could settle later (via the
        // scheduled `request_repaint_after` wake) and silently overwrite the
        // just-committed font with a stale, uncommitted value.
        self.font_preview_debounce
            .apply_immediately(self.applied_preview.font.clone());

        // Same re-baselining for the background-image-path and shader-path
        // debounce holders, and reset the shader error
        // route back to the default (toast): whatever compile result the
        // committed shader below produces is a real, committed failure, not
        // a live-preview one, regardless of what was being previewed a
        // moment ago.
        self.background_image_preview_debounce
            .apply_immediately(self.applied_preview.background_image_path.clone());
        self.shader_preview_debounce
            .apply_immediately(self.applied_preview.shader_path.clone());
        self.shader_error_route = visual_preview::ShaderErrorRoute::default();

        // Rebuild the paste-guard pattern cache from the new config and report
        // any patterns that fail to compile (skipped at match time).
        let invalid = self.paste_guard.rebuild(&self.config.paste_guard);
        for (pattern, err) in invalid {
            error!("Paste guard: ignoring invalid pattern `{pattern}`: {err}");
            self.push_error_toast(
                "Invalid paste-guard pattern",
                Some(format!("`{pattern}` — {err}")),
            );
        }

        // Apply background image to all panes in all windows.
        let new_bg_path = self.config.ui.background_image.clone();
        for win in with_current(self.windows.values(), current.as_deref()) {
            for tab in &win.tabs {
                match tab.pane_tree.iter_panes() {
                    Ok(panes) => {
                        for pane in panes {
                            if let Ok(mut rs) = pane.render_state.lock() {
                                rs.set_pending_bg_image(new_bg_path.clone());
                            }
                        }
                    }
                    Err(e) => {
                        error!(
                            "iter_panes() failed on tab during background \
                             image apply: {e}; skipping this tab"
                        );
                    }
                }
            }
        }

        // Apply shader changes to all windows.
        let has_shader_path = self.config.shader.path.is_some();
        if !has_shader_path {
            for win in with_current(self.windows.values(), current.as_deref()) {
                if let Ok(mut wpr) = win.window_post.lock() {
                    wpr.request_shader_clear();
                }
            }
        } else if let Some(ref p) = self.config.shader.path {
            match std::fs::read_to_string(p) {
                Ok(src) => {
                    for win in with_current(self.windows.values(), current.as_deref()) {
                        if let Ok(mut wpr) = win.window_post.lock() {
                            wpr.pending_shader = Some(Some(src.clone()));
                        }
                    }
                }
                Err(e) => {
                    error!(
                        "Failed to read shader file '{}': {e}; keeping current shader",
                        p.display()
                    );
                }
            }
        }

        // A changed theme mode can change the effective colour scheme; each
        // pane reports an actual change if its application asked (`?2031`).
        for win in with_current(self.windows.values(), current.as_deref()) {
            win.send_color_scheme(self.config.theme.mode);
        }
    }

    /// The config files startup loaded, in the order it applied them: the
    /// `--config` file, or the system, user and `FREMINAL_CONFIG` files that
    /// existed then. Empty when startup used only the defaults.
    pub(super) fn config_layers(&self) -> &[std::path::PathBuf] {
        &self.config_layers
    }

    /// Log what loading a config warned about, and show each in a toast so
    /// that an interactive reload makes it visible.
    fn report_config_warnings(&self, warnings: &[String]) {
        for warning in warnings {
            warn!("{warning}");
            self.push_info_toast("Config warning", Some(warning.clone()));
        }
    }

    /// Re-read the config files from disk and apply every change live.
    ///
    /// Invoked by the "Reload Config" menu entry and the `reload_config`
    /// action.  The reload reads exactly the files startup loaded, in the same
    /// order (see [`Self::config_layers`]).  When startup loaded none this is
    /// a no-op with a user-visible toast.  Parse errors are logged and a toast
    /// is shown; `self.config` is left unchanged.
    ///
    /// `current` is the window the reload was triggered from; see
    /// [`Self::apply_new_config`].
    pub(super) fn reload_config_from_disk(
        &mut self,
        handle: &freminal_windowing::WindowHandle<'_>,
        current: Option<&mut PerWindowState>,
    ) {
        let layers = self.config_layers().to_vec();
        if layers.is_empty() {
            self.push_error_toast("Reload Config", Some(NO_CONFIG_FILE.to_string()));
            return;
        }
        let sources = layers
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let (new_cfg, config_warnings) = match freminal_common::config::load_config_layers(&layers)
        {
            Ok(loaded) => loaded,
            Err(e) => {
                error!("Reload Config: failed to load {sources}: {e}");
                self.push_error_toast("Reload Config failed", Some(e.to_string()));
                return;
            }
        };
        self.apply_new_config(new_cfg, handle, current);
        // Re-sync the Settings modal's draft so opening Settings after a
        // reload shows the now-live values, not a stale draft.
        self.settings_modal.sync_from_config(&self.config);
        // The reload came from a terminal window, but it just overwrote the
        // draft an open Settings window is showing; that window gets no frame
        // of its own from a reload.
        if let Some(settings_window_id) = self.settings_window_id {
            handle.request_repaint(settings_window_id);
        }
        self.report_config_warnings(&config_warnings);
        self.route_freminal_toast(
            freminal_common::config::FreminalToastCategory::ConfigReload,
            crate::gui::toast::ToastKind::Info,
            "Config reloaded",
            Some(format!("From {sources}")),
            crate::gui::toast::ToastPlacement::WINDOW_CENTERED,
        );
    }

    /// Diff `next` against [`FreminalGui::applied_preview`] (the previewable
    /// state most recently pushed to the running app) and perform only the
    /// work each changed field needs, then store `next` as the new applied
    /// state.
    ///
    /// This is the single applier for `SettingsAction::Preview` — both
    /// "preview a change" and "revert by re-previewing the committed config"
    /// go through here, since [`VisualPreview`] carries no distinction
    /// between the two. See `visual_preview`'s module doc for why that
    /// unification is the point. `trigger` is where the distinction matters:
    /// the debounced fields must apply immediately and bypass the debounce
    /// entirely on a revert, and the theme cannot be reverted by previewing
    /// the committed one, because each window has its own (see
    /// [`Self::change_preview_theme`]). Every other field here applies
    /// immediately regardless of `trigger`.
    ///
    /// The per-field decision of *what* changed is the pure
    /// [`VisualPreview::diff_from`]; each `apply_preview_*` helper below only
    /// carries out the side effects its changed field(s) imply.
    fn apply_visual_preview(
        &mut self,
        next: &VisualPreview,
        trigger: PreviewTrigger,
        handle: &impl PreviewRepaintSink,
        mut current: Option<&mut PerWindowState>,
    ) {
        let diff = next.diff_from(&self.applied_preview);

        if self.change_preview_theme(&diff, trigger, current.as_deref_mut()) == ThemePanes::Sent {
            self.schedule_pty_roundtrip_repaint(handle);
        }
        self.apply_preview_background_opacity(&diff, handle, current.as_deref());
        self.apply_preview_transparent_background_colors(&diff, handle, current.as_deref());
        self.apply_preview_profile(&diff, handle);
        self.apply_preview_cursor(&diff, next, handle, current.as_deref_mut());
        self.apply_preview_ligatures(&diff, handle);
        self.apply_preview_background_image(&diff, handle);
        self.apply_preview_hide_menu_bar(&diff, handle);
        self.apply_preview_gutter(&diff, handle);
        self.apply_preview_tab_bar_position(&diff, handle);
        self.apply_preview_pane_title_bar(&diff, handle);
        self.apply_preview_progress_enabled(&diff, handle, current.as_deref_mut());

        match trigger {
            PreviewTrigger::Edit => {
                self.apply_preview_font_debounced(&diff, next, handle, current.as_deref_mut());
                self.apply_preview_background_image_path_debounced(
                    &diff,
                    next,
                    handle,
                    current.as_deref(),
                );
                self.apply_preview_shader_path_debounced(&diff, next, handle, current.as_deref());
            }
            PreviewTrigger::Revert => {
                self.apply_preview_font_immediate(next, handle, current.as_deref_mut());
                self.apply_preview_background_image_path_immediate(
                    next,
                    handle,
                    current.as_deref(),
                );
                self.apply_preview_shader_path_immediate(next, handle, current.as_deref());
            }
        }

        self.applied_preview = next.clone();
    }

    /// End a Settings session: put every live preview back to the committed
    /// config, drop the session-scoped preview state, and release the window
    /// that owned the session, waking it if it asks about the edit.
    ///
    /// Every close path must run this, whichever way the session ended:
    /// Apply/OK, Cancel, the Settings window's own close button, closing the
    /// terminal window that owns Settings, and that window's Discard
    /// prompt. Several of those paths never render another Settings frame,
    /// so the revert `SettingsAction::Preview` that `show_standalone` emits
    /// on Cancel is not enough on its own. Without this, a Discard left the
    /// discarded previews written into `self.config` (opacity, gutter, tab
    /// bar position and so on), where the next Settings session would load
    /// them into its draft and a later Apply would save them.
    ///
    /// Reverting unconditionally is safe and cheap. After Apply the
    /// committed preview is what was just applied, and after Cancel the
    /// revert has already run; either way `apply_visual_preview` finds
    /// nothing left to change, and the debounced fields compare against
    /// their own baselines (see `debounced_revert_needs_push`).
    pub(super) fn end_settings_session(
        &mut self,
        handle: &impl PreviewRepaintSink,
        current: Option<&mut PerWindowState>,
    ) {
        let committed = self.settings_modal.committed_preview().clone();
        self.apply_visual_preview(&committed, PreviewTrigger::Revert, handle, current);
        // Drop the live chrome preview override. After Apply the committed
        // theme flows via the snapshot; after a revert the broadcast above
        // restored it. Clearing also re-enables per-window Auto-mode
        // theming, which a pinned global override cannot represent.
        self.preview_theme = None;
        // Reset the shader-error route unconditionally. The shader revert
        // can legitimately skip the push that would reset it (its early
        // return when the debounce baseline already matches the committed
        // path), which used to leave `SettingsStatus` stuck with the window
        // gone, silently dropping a later hot-reload compile error. See
        // `shader_error_route_on_settings_close`.
        self.shader_error_route = visual_preview::shader_error_route_on_settings_close();
        // The window that asks whether to lose the edit withdraws the question
        // in its next pass, and an idle window has none coming.
        if let Some(owner) = self.settings_owner.take()
            && self
                .windows
                .get(&owner)
                .is_some_and(|win| win.consent.has_window_close())
        {
            handle.request_repaint(owner);
        }
        // Shown as a reload shows its config warnings; the save logged it.
        if let Some(warning) = self.settings_modal.take_closing_warning() {
            self.push_info_toast("Config warning", Some(warning));
            self.request_repaint_all_windows(handle);
        }
    }

    /// End a session whose unsaved edits were discarded by closing `owner`,
    /// from inside `owner`'s frame. The window is out of `self.windows` for
    /// that frame, and stays open if a later prompt is cancelled, so the
    /// previews are reverted in it too and it is owed a frame.
    pub(super) fn discard_settings_from(
        &mut self,
        owner: &mut PerWindowState,
        handle: &impl PreviewRepaintSink,
    ) {
        self.end_settings_session(handle, Some(owner));
        owner.follow_up.request();
    }

    /// Request an immediate repaint plus a short follow-up on every window.
    ///
    /// Shared by every preview change whose effect only becomes visible
    /// after a PTY round trip (`InputEvent::ThemeChange`,
    /// `InputEvent::CursorConfigChange`): the PTY thread schedules its own
    /// repaint after rebuilding the snapshot, but a quiet terminal (no
    /// cursor blink, no output) would otherwise only refresh on the next
    /// external event (mouseover). The 50ms follow-up guarantees the GUI
    /// re-reads the updated snapshot even when idle.
    fn schedule_pty_roundtrip_repaint(&self, handle: &impl PreviewRepaintSink) {
        for &wid in self.windows.keys() {
            handle.request_repaint(wid);
            handle.request_repaint_after(wid, std::time::Duration::from_millis(50));
        }
    }

    /// Request an immediate repaint on every window.
    ///
    /// Used for preview changes applied entirely GUI-side (no PTY round
    /// trip), where a single repaint is enough to make the change visible.
    fn request_repaint_all_windows(&self, handle: &impl PreviewRepaintSink) {
        for &wid in self.windows.keys() {
            handle.request_repaint(wid);
        }
    }

    /// Preview a theme change, or end the theme preview.
    ///
    /// An edit drives chrome styling immediately via `preview_theme` and
    /// sends each window's theme to its panes, so the terminal buffer
    /// re-themes too. An edit that goes back to what is committed, with
    /// nothing pointed at, is a revert.
    ///
    /// A revert gives each window back its own effective theme. It goes by
    /// whether a preview is showing, not by `diff`, which is empty when the
    /// committed theme was the last one previewed.
    fn change_preview_theme(
        &mut self,
        diff: &VisualPreviewDiff,
        trigger: PreviewTrigger,
        current: Option<&mut PerWindowState>,
    ) -> ThemePanes {
        let trigger = match &diff.theme {
            Some(theme) if *theme == PreviewedTheme::from_config(&self.config) => {
                PreviewTrigger::Revert
            }
            _ => trigger,
        };
        match trigger {
            PreviewTrigger::Edit => {
                let Some(theme) = &diff.theme else {
                    return ThemePanes::Untouched;
                };
                // Drive chrome styling from this preview immediately and
                // deterministically (the per-frame style hook reads
                // `self.preview_theme`), independent of the PTY round-trip.
                self.preview_theme = Some(theme.clone());
                self.push_theme_preview(theme, current.as_deref());
            }
            PreviewTrigger::Revert => {
                if self.preview_theme.take().is_none() {
                    return ThemePanes::Untouched;
                }
                for win in with_current(self.windows.values_mut(), current) {
                    win.send_theme(&ThemePush::Effective(win.effective_theme(&self.config)));
                    win.invalidate_theme_caches();
                }
            }
        }
        ThemePanes::Sent
    }

    /// Send what is previewed to the panes of every window, so the terminal
    /// *buffer* re-themes too (its renderer reads the snapshot's theme, set on
    /// the PTY side). A pane whose preset sets the theme for its window's
    /// committed colour scheme keeps it.
    fn push_theme_preview(&self, preview: &PreviewedTheme, current: Option<&PerWindowState>) {
        for win in with_current(self.windows.values(), current) {
            win.send_theme(&ThemePush::Preview {
                palette: preview.palette(win.os_color_scheme).clone(),
                scheme: win.color_scheme(self.config.theme.mode),
            });
        }
    }

    /// Preview a window background opacity change: the GUI redraws with it
    /// and every pane is told, so a transparent colour that follows the window
    /// answers a query with the previewed value. A revert is a preview of the
    /// committed value and takes the same path.
    fn apply_preview_background_opacity(
        &mut self,
        diff: &VisualPreviewDiff,
        handle: &impl PreviewRepaintSink,
        current: Option<&PerWindowState>,
    ) {
        let Some(opacity) = diff.background_opacity else {
            return;
        };
        self.config.ui.background_opacity = opacity;
        let transparency = background_transparency(&self.config);
        for win in with_current(self.windows.values(), current) {
            win.send_background_transparency(transparency);
        }
        self.request_repaint_all_windows(handle);
    }

    /// Preview a change to the configured transparent background colours:
    /// the list is written to the live config and every pane is told, so the
    /// renderer and a bare-key `OSC 21` reset both see it. A revert is a
    /// preview of the committed list and takes the same path.
    ///
    /// Nothing is sent when the edit leaves the resolved colours unchanged
    /// (whitespace, or an entry that is skipped anyway).
    fn apply_preview_transparent_background_colors(
        &mut self,
        diff: &VisualPreviewDiff,
        handle: &impl PreviewRepaintSink,
        current: Option<&PerWindowState>,
    ) {
        let Some(colors) = &diff.transparent_background_colors else {
            return;
        };
        let before = background_transparency(&self.config);
        self.config
            .ui
            .transparent_background_colors
            .clone_from(colors);
        let transparency = background_transparency(&self.config);
        if transparency == before {
            return;
        }
        for win in with_current(self.windows.values(), current) {
            win.send_background_transparency(transparency);
        }
        self.request_repaint_all_windows(handle);
    }

    /// Preview a chrome style profile change (GUI-side only).
    fn apply_preview_profile(
        &mut self,
        diff: &VisualPreviewDiff,
        handle: &impl PreviewRepaintSink,
    ) {
        let Some(profile) = diff.profile else {
            return;
        };
        // Live chrome re-style: update the runtime GuiTheme the per-frame
        // style hook reads. Not persisted here (Apply does that via
        // `apply_new_config`). The style_cache keys on GuiTheme, so the next
        // frame rebuilds and re-applies the visuals across all chrome.
        self.gui_theme = profile.defaults();
        self.request_repaint_all_windows(handle);
    }

    /// Preview cursor shape/blink (broadcast to every pane, same as Apply)
    /// and cursor trail/duration and unfocused-cursor style (GUI-side,
    /// per-window `terminal_widget` state).
    fn apply_preview_cursor(
        &mut self,
        diff: &VisualPreviewDiff,
        next: &VisualPreview,
        handle: &impl PreviewRepaintSink,
        mut current: Option<&mut PerWindowState>,
    ) {
        if diff.cursor_shape.is_some() || diff.cursor_blink.is_some() {
            // Like the initial pane-spawn seed and `apply_new_config`, this
            // only supplies the value in effect until a running program's
            // own DECSCUSR / XTCBlink request overrides it.
            let style = freminal_common::cursor::CursorVisualStyle::from_config(
                &next.cursor.shape,
                next.cursor.blink,
            );
            for win in with_current(self.windows.values(), current.as_deref()) {
                for tab in &win.tabs {
                    match tab.pane_tree.iter_panes() {
                        Ok(panes) => {
                            for pane in panes {
                                send_or_log!(
                                    pane.input_tx,
                                    InputEvent::CursorConfigChange(style.clone()),
                                    "Failed to send cursor preview to PTY thread"
                                );
                            }
                        }
                        Err(e) => {
                            error!(
                                "iter_panes() failed on tab during cursor \
                                 preview: {e}; skipping this tab"
                            );
                        }
                    }
                }
            }
            self.schedule_pty_roundtrip_repaint(handle);
        }

        if diff.cursor_trail.is_some() || diff.cursor_trail_duration_ms.is_some() {
            for win in with_current(self.windows.values_mut(), current.as_deref_mut()) {
                win.terminal_widget
                    .set_cursor_trail_preview(next.cursor.trail, next.cursor.trail_duration_ms);
            }
            self.request_repaint_all_windows(handle);
        }

        // Unfocused-cursor style: GUI-side, cached on each
        // window's `terminal_widget`. The blink-wake gate in `app_impl.rs`
        // reads the committed config, which is fine: a non-focused cursor
        // never blinks, so it never asks for a blink wake.
        if let Some(style) = diff.cursor_unfocused_style {
            for win in with_current(self.windows.values_mut(), current) {
                win.terminal_widget
                    .set_unfocused_cursor_style_preview(style);
            }
            self.request_repaint_all_windows(handle);
        }
    }

    /// The ligature mode `pane` is drawn in: the one toggled for it by hand,
    /// or else its preset's, or else the global one, committed or being
    /// previewed.
    pub(super) fn pane_ligatures(&self, pane: &Pane) -> LigatureShaping {
        pane.ligature_toggle
            .shown(pane.preset.ligatures(self.applied_preview.ligatures))
    }

    /// Preview the ligature mode. Nothing is stored here: each pane asks
    /// [`Self::pane_ligatures`] when it is drawn, so the windows only need a
    /// frame.
    fn apply_preview_ligatures(&self, diff: &VisualPreviewDiff, handle: &impl PreviewRepaintSink) {
        if diff.ligatures.is_some() {
            self.request_repaint_all_windows(handle);
        }
    }

    /// Preview background image opacity/mode (GUI-side only, read directly
    /// from `self.config` at render time).
    fn apply_preview_background_image(
        &mut self,
        diff: &VisualPreviewDiff,
        handle: &impl PreviewRepaintSink,
    ) {
        let changed =
            diff.background_image_opacity.is_some() || diff.background_image_mode.is_some();
        if let Some(opacity) = diff.background_image_opacity {
            self.config.ui.background_image_opacity = opacity;
        }
        if let Some(mode) = diff.background_image_mode {
            self.config.ui.background_image_mode = mode;
        }
        if changed {
            self.request_repaint_all_windows(handle);
        }
    }

    /// Preview the "hide menu bar" setting (GUI-side chrome layout only, read
    /// from `self.config` at render time). A change also clears the
    /// session-only `ToggleMenuBar` override so the setting is visible.
    fn apply_preview_hide_menu_bar(
        &mut self,
        diff: &VisualPreviewDiff,
        handle: &impl PreviewRepaintSink,
    ) {
        let Some(hidden) = diff.hide_menu_bar else {
            return;
        };
        self.set_configured_menu_bar(if hidden {
            MenuBarVisibility::Hidden
        } else {
            MenuBarVisibility::Shown
        });
        self.request_repaint_all_windows(handle);
    }

    /// Preview the command-block gutter position (GUI-side write).
    ///
    /// Unlike every other GUI-side preview field, this changes the
    /// terminal's usable width: `GutterPosition::total_inset_px()` feeds
    /// `pane_width_chars` in the per-pane resize computation in
    /// `app_impl.rs`. No resize is hand-rolled here -- the existing
    /// reactive resize detection there already re-derives `pane_width_chars`
    /// from `self.config.command_blocks.gutter` every frame and sends
    /// `InputEvent::Resize` on a mismatch, exactly as a font-size change
    /// does for cell-size changes (see `apply_font_zoom`'s doc). A repaint
    /// is all that is needed to make that detection run, including on
    /// revert -- `PreviewTrigger::Revert` restores the committed gutter
    /// through this same helper, so the PTY resize back happens
    /// automatically too.
    fn apply_preview_gutter(&mut self, diff: &VisualPreviewDiff, handle: &impl PreviewRepaintSink) {
        let Some(gutter) = diff.gutter else {
            return;
        };
        self.config.command_blocks.gutter = gutter;
        self.request_repaint_all_windows(handle);
    }

    /// Preview the OSC 9;4 progress-bar display toggle (GUI-side only, a
    /// per-window widget toggle `show()` reads each frame).
    fn apply_preview_progress_enabled(
        &mut self,
        diff: &VisualPreviewDiff,
        handle: &impl PreviewRepaintSink,
        current: Option<&mut PerWindowState>,
    ) {
        let Some(enabled) = diff.progress_enabled else {
            return;
        };
        for win in with_current(self.windows.values_mut(), current) {
            win.terminal_widget.set_progress_enabled_preview(enabled);
        }
        self.request_repaint_all_windows(handle);
    }

    /// Preview the tab bar position (GUI-side chrome layout only, read
    /// directly from `self.config` at render time).
    fn apply_preview_tab_bar_position(
        &mut self,
        diff: &VisualPreviewDiff,
        handle: &impl PreviewRepaintSink,
    ) {
        let Some(position) = diff.tab_bar_position else {
            return;
        };
        self.config.tabs.position = position;
        self.request_repaint_all_windows(handle);
    }

    /// Preview which panes have a title bar (GUI-side write). A revert is a
    /// preview of the committed value and takes the same path.
    fn apply_preview_pane_title_bar(
        &mut self,
        diff: &VisualPreviewDiff,
        handle: &impl PreviewRepaintSink,
    ) {
        let Some(pane_title_bar) = diff.pane_title_bar else {
            return;
        };
        self.config.tabs.pane_title_bar = pane_title_bar;
        self.request_repaint_all_windows(handle);
    }

    /// Preview an in-progress edit to the font family/size/line-height
    /// triplet through the time-based debounce.
    ///
    /// Unlike every other `apply_preview_*` helper, this does not act on
    /// `diff` directly beyond checking whether *anything* font-related
    /// changed -- the whole point of debouncing is to *not* redo a font
    /// rebuild on every intermediate slider/keystroke value. The changed
    /// snapshot is instead fed to `self.font_preview_debounce`, which only
    /// returns a value once it has settled (unchanged for
    /// [`FONT_PREVIEW_DEBOUNCE`]). See [`super::visual_preview::DebouncedPreview`].
    fn apply_preview_font_debounced(
        &mut self,
        diff: &VisualPreviewDiff,
        next: &VisualPreview,
        handle: &impl PreviewRepaintSink,
        current: Option<&mut PerWindowState>,
    ) {
        let font_changed = diff.font_family.is_some()
            || diff.font_size.is_some()
            || diff.font_line_height.is_some();
        if !font_changed {
            return;
        }

        let now = std::time::Instant::now();
        let previous_applied = self.font_preview_debounce.applied().clone();
        if let Some(settled) =
            self.font_preview_debounce
                .note(next.font.clone(), now, FONT_PREVIEW_DEBOUNCE)
        {
            self.apply_settled_font_preview(&previous_applied, &settled, handle, current);
        } else if let Some(settings_window_id) = self.settings_window_id {
            // A stable draft produces no further `SettingsAction::Preview`
            // on its own, so the debounce would otherwise never get a
            // chance to actually apply once the user stops editing.
            // `tick_visual_preview_debounces` (run from
            // `finish_settings_frame` on every settings-window frame) checks
            // on this wake whether the stash has settled.
            handle.request_repaint_after(settings_window_id, FONT_PREVIEW_DEBOUNCE);
        }
    }

    /// Check whether any stashed debounced-preview value (font, background
    /// image path, or shader path) has settled, without a new
    /// `SettingsAction::Preview` having arrived this frame.
    ///
    /// Called on every settings-window frame (through
    /// [`Self::finish_settings_frame`]) regardless of what `SettingsAction`
    /// (if any) that frame produced -- see the doc on
    /// [`Self::apply_preview_font_debounced`] for why this is the only path
    /// that ever applies a settled value once the user stops editing. Named
    /// generically because the font, background-image and shader debounce
    /// holders all need the exact same per-frame poll.
    fn tick_visual_preview_debounces(
        &mut self,
        handle: &impl PreviewRepaintSink,
        now: std::time::Instant,
    ) {
        let previous_applied = self.font_preview_debounce.applied().clone();
        if let Some(settled) = self.font_preview_debounce.poll(now, FONT_PREVIEW_DEBOUNCE) {
            self.apply_settled_font_preview(&previous_applied, &settled, handle, None);
        }

        if let Some(settled) = self
            .background_image_preview_debounce
            .poll(now, PATH_PREVIEW_DEBOUNCE)
        {
            self.push_background_image_to_all_panes(settled.as_ref(), handle, None);
        }

        if let Some(settled) = self
            .shader_preview_debounce
            .poll(now, PATH_PREVIEW_DEBOUNCE)
        {
            self.push_shader_to_all_windows(settled, PreviewTrigger::Edit, handle, None);
        }
    }

    /// Give a newly created Settings window its chrome fonts. The window has
    /// its own egui context, so the terminal windows' registrations do not
    /// reach it.
    pub(super) fn register_settings_fonts(&mut self, ctx: &egui::Context) {
        // Test builds skip the system-font lookup, so that a test does not
        // depend on which fonts the host has installed.
        #[cfg(test)]
        let build = ChromeFonts::without_system_fonts;
        #[cfg(not(test))]
        let build = ChromeFonts::new;
        let fonts = build(ctx, self.config.font.family.as_deref());
        self.settings_fonts = Some(SettingsFonts::new(fonts));
    }

    /// Have the Settings window, if it has fonts, compare them with the config
    /// at the end of its next frame.
    const fn mark_settings_fonts_due(&mut self) {
        if let Some(fonts) = self.settings_fonts.as_mut() {
            fonts.mark_due();
        }
    }

    /// The end of a Settings window frame, after its action was handled:
    /// apply any debounced preview that has settled by `now`, then bring the
    /// window's chrome fonts in line with the config, so that a font that
    /// settles in this frame is picked up in this frame.
    pub(super) fn finish_settings_frame(
        &mut self,
        ctx: &egui::Context,
        handle: &impl PreviewRepaintSink,
        now: std::time::Instant,
    ) {
        self.tick_visual_preview_debounces(handle, now);
        self.refresh_settings_fonts(ctx);
    }

    /// Refresh the Settings window's chrome fonts from the config, unless the
    /// session has just ended and the window closes in this same frame.
    fn refresh_settings_fonts(&mut self, ctx: &egui::Context) {
        if !self.settings_modal.is_open {
            return;
        }
        if let Some(fonts) = self.settings_fonts.as_mut() {
            fonts.refresh(ctx, self.config.font.family.as_deref());
        }
    }

    /// Revert the font family/size/line-height triplet immediately, bypassing
    /// the debounce entirely and discarding any pending stash.
    ///
    /// Used only for [`PreviewTrigger::Revert`]: closing Settings without
    /// applying must not leave a previewed font lingering for the debounce
    /// window, and a stash left over from a cancelled edit must never
    /// surface later via the scheduled wake.
    fn apply_preview_font_immediate(
        &mut self,
        next: &VisualPreview,
        handle: &impl PreviewRepaintSink,
        mut current: Option<&mut PerWindowState>,
    ) {
        // Restore the committed font in `self.config` before the early
        // return below: the per-frame zoom sync reads `config.font.size`, so
        // the config must hold the committed value even when nothing needs
        // pushing to the font manager.
        self.write_font_preview_into_config(&next.font, current.as_deref_mut());
        let previous_applied = self.font_preview_debounce.applied().clone();
        let had_pending = self.font_preview_debounce.is_pending();
        self.font_preview_debounce
            .apply_immediately(next.font.clone());

        if !visual_preview::debounced_revert_needs_push(&previous_applied, &next.font, had_pending)
        {
            // The font was never previewed away from what's already live;
            // nothing to do.
            return;
        }

        // Always route through the full rebuild path on revert: this is a
        // rare, one-shot event (closing Settings without applying), so
        // correctness -- always landing on the right family/size/line-height
        // regardless of which subset drifted during the cancelled preview --
        // matters more than reusing the cheaper `set_font_size` path here.
        for win in with_current(self.windows.values_mut(), current) {
            let changed = win.terminal_widget.apply_font_preview_rebuild(
                next.font.family.as_deref(),
                next.font.size,
                next.font.line_height,
            );
            if changed {
                win.invalidate_all_pane_atlases();
            }
        }
        self.request_repaint_all_windows(handle);
    }

    /// Make a font preview the value in `self.config.font`, and mark every
    /// window's egui chrome fonts dirty when the family or size changed.
    ///
    /// The per-frame font zoom sync in `app_impl.rs` re-applies
    /// `config.font.size` to each window's font manager, so a preview held
    /// only in the font manager would be undone on the next terminal frame.
    /// Marking dirty only schedules a check: the next frame's flush rebuilds
    /// the chrome fonts when the family differs and does nothing otherwise
    /// (see [`FontPreview::write_into`]).
    fn write_font_preview_into_config(
        &mut self,
        font: &FontPreview,
        current: Option<&mut PerWindowState>,
    ) {
        if font.write_into(&mut self.config.font) {
            self.mark_settings_fonts_due();
            for win in with_current(self.windows.values_mut(), current) {
                win.terminal_widget.mark_egui_fonts_dirty();
            }
        }
    }

    /// Apply a settled font-preview value to every window's `FontManager`,
    /// choosing the cheaper `set_font_size` path when only the size changed
    /// and reserving the full `rebuild` for a family or line-height change.
    fn apply_settled_font_preview(
        &mut self,
        previous: &FontPreview,
        settled: &FontPreview,
        handle: &impl PreviewRepaintSink,
        mut current: Option<&mut PerWindowState>,
    ) {
        self.write_font_preview_into_config(settled, current.as_deref_mut());
        let needs_rebuild = settled.family != previous.family
            || (settled.line_height - previous.line_height).abs() > f32::EPSILON;
        for win in with_current(self.windows.values_mut(), current) {
            let changed = if needs_rebuild {
                win.terminal_widget.apply_font_preview_rebuild(
                    settled.family.as_deref(),
                    settled.size,
                    settled.line_height,
                )
            } else {
                win.terminal_widget.apply_font_zoom(settled.size)
            };
            if changed {
                win.invalidate_all_pane_atlases();
            }
        }
        self.request_repaint_all_windows(handle);
    }

    /// Preview an in-progress edit to the background image path
    /// through the same generic time-based debounce as the font
    /// fields.
    ///
    /// The path is a text field with real filesystem I/O and a GPU texture
    /// decode/upload behind it (`RenderState::set_pending_bg_image`,
    /// consumed inside a `PaintCallback`), so redoing that on every
    /// keystroke would be wasteful and can spam decode-failure logs for a
    /// path that is still being typed. Reuses
    /// [`super::visual_preview::DebouncedPreview`] unchanged rather than a
    /// second bespoke debounce -- see [`Self::background_image_preview_debounce`]'s
    /// doc.
    fn apply_preview_background_image_path_debounced(
        &mut self,
        diff: &VisualPreviewDiff,
        next: &VisualPreview,
        handle: &impl PreviewRepaintSink,
        current: Option<&PerWindowState>,
    ) {
        if diff.background_image_path.is_none() {
            return;
        }

        let now = std::time::Instant::now();
        if let Some(settled) = self.background_image_preview_debounce.note(
            next.background_image_path.clone(),
            now,
            PATH_PREVIEW_DEBOUNCE,
        ) {
            self.push_background_image_to_all_panes(settled.as_ref(), handle, current);
        } else if let Some(settings_window_id) = self.settings_window_id {
            // Mirrors `apply_preview_font_debounced`'s wake: a stable draft
            // produces no further `SettingsAction::Preview` on its own, so
            // `tick_visual_preview_debounces` needs this scheduled wake to
            // ever apply a settled value once the user stops editing.
            handle.request_repaint_after(settings_window_id, PATH_PREVIEW_DEBOUNCE);
        }
    }

    /// Revert the background image path immediately, bypassing the debounce
    /// entirely and discarding any pending stash.
    ///
    /// Used only for [`PreviewTrigger::Revert`] -- same shape as
    /// [`Self::apply_preview_font_immediate`].
    fn apply_preview_background_image_path_immediate(
        &mut self,
        next: &VisualPreview,
        handle: &impl PreviewRepaintSink,
        current: Option<&PerWindowState>,
    ) {
        let previous_applied = self.background_image_preview_debounce.applied().clone();
        let had_pending = self.background_image_preview_debounce.is_pending();
        self.background_image_preview_debounce
            .apply_immediately(next.background_image_path.clone());

        if !visual_preview::debounced_revert_needs_push(
            &previous_applied,
            &next.background_image_path,
            had_pending,
        ) {
            // The path was never previewed away from what's already live;
            // nothing to do.
            return;
        }
        self.push_background_image_to_all_panes(
            next.background_image_path.as_ref(),
            handle,
            current,
        );
    }

    /// Push a settled (or reverted) background image path to every pane in
    /// every window.
    ///
    /// Mirrors the per-pane loop `apply_new_config` already runs on Apply --
    /// same `RenderState::set_pending_bg_image` call, same per-tab error
    /// handling -- so a settled preview and a committed change go through
    /// identical GPU-side plumbing. `self.config.ui.background_image` is
    /// kept in sync too, so a pane spawned while the preview is still in
    /// effect (a new tab, a new split) seeds from the previewed value rather
    /// than a stale committed one.
    fn push_background_image_to_all_panes(
        &mut self,
        path: Option<&std::path::PathBuf>,
        handle: &impl PreviewRepaintSink,
        current: Option<&PerWindowState>,
    ) {
        self.config.ui.background_image = path.cloned();
        for win in with_current(self.windows.values(), current) {
            for tab in &win.tabs {
                match tab.pane_tree.iter_panes() {
                    Ok(panes) => {
                        for pane in panes {
                            if let Ok(mut rs) = pane.render_state.lock() {
                                rs.set_pending_bg_image(path.cloned());
                            }
                        }
                    }
                    Err(e) => {
                        error!(
                            "iter_panes() failed on tab during background \
                             image preview: {e}; skipping this tab"
                        );
                    }
                }
            }
        }
        self.request_repaint_all_windows(handle);
    }

    /// Preview an in-progress edit to the shader path
    /// through the same generic time-based debounce as the background image
    /// path.
    ///
    /// A shader path is backed by a GLSL compile that can additionally
    /// fail -- see [`visual_preview::ShaderErrorRoute`] and
    /// [`Self::push_shader_to_all_windows`] for how a compile failure
    /// discovered later (inside the `PaintCallback`, on the render thread)
    /// is routed away from the terminal windows' toast stack while this
    /// preview is still a live edit.
    fn apply_preview_shader_path_debounced(
        &mut self,
        diff: &VisualPreviewDiff,
        next: &VisualPreview,
        handle: &impl PreviewRepaintSink,
        current: Option<&PerWindowState>,
    ) {
        if diff.shader_path.is_none() {
            return;
        }

        let now = std::time::Instant::now();
        if let Some(settled) =
            self.shader_preview_debounce
                .note(next.shader_path.clone(), now, PATH_PREVIEW_DEBOUNCE)
        {
            self.push_shader_to_all_windows(settled, PreviewTrigger::Edit, handle, current);
        } else if let Some(settings_window_id) = self.settings_window_id {
            handle.request_repaint_after(settings_window_id, PATH_PREVIEW_DEBOUNCE);
        }
    }

    /// Revert the shader path immediately, bypassing the debounce entirely
    /// and discarding any pending stash.
    ///
    /// Used only for [`PreviewTrigger::Revert`] -- same shape as
    /// [`Self::apply_preview_font_immediate`]. Routed through
    /// [`Self::push_shader_to_all_windows`] with
    /// [`PreviewTrigger::Revert`] so a (very unlikely) compile failure while
    /// reverting to the committed shader still lands on the toast: the
    /// Settings window is closing at this point, so its own status message
    /// would never be seen.
    fn apply_preview_shader_path_immediate(
        &mut self,
        next: &VisualPreview,
        handle: &impl PreviewRepaintSink,
        current: Option<&PerWindowState>,
    ) {
        let previous_applied = self.shader_preview_debounce.applied().clone();
        let had_pending = self.shader_preview_debounce.is_pending();
        self.shader_preview_debounce
            .apply_immediately(next.shader_path.clone());

        if !visual_preview::debounced_revert_needs_push(
            &previous_applied,
            &next.shader_path,
            had_pending,
        ) {
            // The shader path was never previewed away from what's already
            // live; nothing to do. Note this early return does NOT reset
            // `shader_error_route` -- that reset is unconditional at the
            // `app_impl.rs` settings-window close site, independent of whether this function
            // pushes anything.
            return;
        }
        self.push_shader_to_all_windows(
            next.shader_path.clone(),
            PreviewTrigger::Revert,
            handle,
            current,
        );
    }

    /// Push a settled (or reverted) shader path to every window's
    /// `WindowPostRenderer`, reading the file from disk if a path is set.
    ///
    /// A missing or unreadable file degrades gracefully: the read failure is
    /// logged here and no `pending_shader` write happens at all, leaving
    /// whatever shader is already active (or inactive) untouched --
    /// identical to `apply_new_config`'s handling of a bad committed path.
    /// A *compile* failure (a readable file with invalid GLSL) is a
    /// different failure surfaced later, asynchronously, inside the
    /// `PaintCallback` on the render thread; `origin` decides where that
    /// later failure is routed by updating [`FreminalGui::shader_error_route`]
    /// via [`visual_preview::shader_error_route_for`] here, before the
    /// render thread ever gets a chance to observe it.
    fn push_shader_to_all_windows(
        &mut self,
        path: Option<std::path::PathBuf>,
        origin: PreviewTrigger,
        handle: &impl PreviewRepaintSink,
        current: Option<&PerWindowState>,
    ) {
        self.config.shader.path.clone_from(&path);
        let Some(p) = path else {
            for win in with_current(self.windows.values(), current) {
                if let Ok(mut wpr) = win.window_post.lock() {
                    wpr.request_shader_clear();
                }
            }
            self.shader_error_route = visual_preview::shader_error_route_for(origin);
            self.request_repaint_all_windows(handle);
            return;
        };
        match std::fs::read_to_string(&p) {
            Ok(src) => {
                for win in with_current(self.windows.values(), current) {
                    if let Ok(mut wpr) = win.window_post.lock() {
                        wpr.pending_shader = Some(Some(src.clone()));
                    }
                }
                self.shader_error_route = visual_preview::shader_error_route_for(origin);
            }
            Err(e) => {
                error!(
                    "Failed to read shader file '{}' during preview: {e}; \
                     keeping current shader",
                    p.display()
                );
            }
        }
        self.request_repaint_all_windows(handle);
    }

    /// Handle a `SettingsAction` from the standalone settings window.
    ///
    /// Unlike the inline modal path (which operates on a single `win`), this
    /// applies changes across ALL terminal windows in `self.windows`.
    // One branch per SettingsAction variant; each branch carries the
    // broadcast logic for that action class.  Splitting would scatter
    // related per-variant handlers across opaque helpers.
    pub(super) fn handle_settings_action(
        &mut self,
        action: &SettingsAction,
        handle: &freminal_windowing::WindowHandle<'_>,
        _settings_window_id: freminal_windowing::WindowId,
    ) {
        match action {
            SettingsAction::Applied => {
                let new_cfg = self.settings_modal.applied_config().clone();
                // The Settings window's frame has no terminal window out of the
                // map (it returns before `update()` removes one), so every
                // window is in `self.windows`.
                self.apply_new_config(new_cfg, handle, None);
            }
            SettingsAction::Preview(next, trigger) => {
                self.apply_visual_preview(next, *trigger, handle, None);
            }
            SettingsAction::TestNotification => {
                // Route a sample notification through the draft `[notifications]`
                // config so the user sees exactly what their current (unsaved)
                // settings produce.  The Settings window is focused when the
                // button is clicked, so route as focused.
                let config = self.settings_modal.draft_notifications().clone();
                let request = crate::gui::notifications::NotificationRequest::sample();
                // The draft config decides whether the system leg is wanted, and
                // the button ignores its master switch, so the notification
                // service starts for the test even while `enabled` is off.
                let system_notifications = self.system_notify_sink(
                    &config,
                    super::host_capabilities::PlainNotifyEntry::SettingsTest,
                );
                if let Ok(mut toasts) = self.toasts.try_borrow_mut() {
                    crate::gui::notifications::NotificationRouter::route_test(
                        &request,
                        &config,
                        true,
                        &mut toasts,
                        &system_notifications,
                    );
                }
            }
            SettingsAction::TestPaste => {
                // Open the paste prompt with sample content using the draft
                // `[paste_guard]` config, so the user previews exactly what
                // their current (unsaved) settings produce. Routed to the
                // terminal window that owns the Settings window.
                const SAMPLE: &str = "echo first line\nsudo rm -rf /tmp/example\necho third line";
                let cfg = self.settings_modal.draft_paste_guard().clone();
                let guard = crate::gui::paste_guard::PasteGuard::new(&cfg);
                let analysis = guard.analyze(SAMPLE, &cfg);
                if analysis.is_safe() {
                    self.push_info_toast(
                        "Test Paste",
                        Some(
                            "With these settings the sample paste would NOT be \
                             intercepted."
                                .to_owned(),
                        ),
                    );
                } else if let Some(owner) = self.settings_owner
                    && let Some(win) = self.windows.get_mut(&owner)
                {
                    // Test Paste is a preview only; target the window's active
                    // pane so a confirm would route there like a real paste.
                    let tab = win.tabs.active_tab();
                    let target = crate::gui::paste_guard::PasteTarget {
                        tab_id: tab.id,
                        pane_id: tab.active_pane,
                    };
                    win.consent
                        .open_paste(crate::gui::consent::PastePrompt::new(
                            SAMPLE.to_owned(),
                            analysis,
                            target,
                        ));
                    handle.request_repaint(owner);
                } else {
                    self.push_error_toast(
                        "Test Paste",
                        Some("No terminal window available to show the dialog.".to_owned()),
                    );
                }
            }
            SettingsAction::None => {}
            SettingsAction::DeleteLayout(path) => self.delete_layout(path),
        }
    }

    /// Delete the layout file at `path` and re-discover the layout library,
    /// so the Layouts menu and the Settings picker stop listing it.
    fn delete_layout(&mut self, path: &std::path::Path) {
        if let Err(e) = std::fs::remove_file(path) {
            error!("Failed to delete layout file '{}': {e}", path.display());
        }
        // Refresh the layout list regardless (file may already be gone).
        self.discovered_layouts = self
            .layout_library_dir
            .as_deref()
            .map(freminal_common::layout::discover_layouts)
            .unwrap_or_default();
        self.settings_modal.discovered_layouts = self.discovered_layouts.clone();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::buffer_states::osc99_notification::{
        Notification99Data, NotificationOccasion, NotificationUrgency, Osc99ActivationFocus,
        Osc99ActivationReporting, Osc99CloseReporting, Osc99Expiry, Osc99Sound,
    };
    use freminal_common::buffer_states::word_characters::{WordCharacterSet, WordCharacters};

    use super::{
        Osc99FilterInstall, PreviewTrigger, PreviewedTheme, ThemePanes, VisualPreview,
        apply_pending_osc99_filter, install_osc99_filter, option_as_alt_for, with_current,
    };
    use crate::gui::osc99::{Osc99Filter, Osc99FilterVerdict, Osc99Registry};

    /// A filter that drops every notification.
    fn drop_all() -> Osc99Filter {
        let (filter, errors) = Osc99Filter::compile(&["all".to_owned()]);
        assert_eq!(errors, Vec::new());
        filter
    }

    fn verdict(registry: &RefCell<Osc99Registry>) -> Osc99FilterVerdict {
        let data = Notification99Data {
            id: None,
            title: "Title".to_owned(),
            body: None,
            icon_data: None,
            icon_names: Vec::new(),
            icon_cache_key: None,
            buttons: Vec::new(),
            activation_reporting: Osc99ActivationReporting::Silent,
            activation_focus: Osc99ActivationFocus::Focus,
            close_reporting: Osc99CloseReporting::Silent,
            urgency: NotificationUrgency::Normal,
            occasion: NotificationOccasion::Always,
            sound: Osc99Sound::System,
            app_name: None,
            notification_types: Vec::new(),
            expiry: Osc99Expiry::OsDefault,
        };
        registry.borrow().filter_verdict(&data)
    }

    #[test]
    fn a_free_registry_takes_the_filter_at_once_and_clears_the_pending_slot() {
        let registry = RefCell::new(Osc99Registry::default());
        let pending = RefCell::new(Some(Osc99Filter::default()));

        let outcome = install_osc99_filter(&registry, &pending, drop_all());

        assert_eq!(outcome, Osc99FilterInstall::Applied);
        assert_eq!(verdict(&registry), Osc99FilterVerdict::Drop);
        assert!(pending.borrow().is_none());
    }

    #[test]
    fn a_busy_registry_parks_the_filter_and_a_later_attempt_applies_it() {
        let registry = RefCell::new(Osc99Registry::default());
        let pending = RefCell::new(None);

        let held = registry.borrow_mut();
        let outcome = install_osc99_filter(&registry, &pending, drop_all());
        assert_eq!(outcome, Osc99FilterInstall::Deferred);
        // Still busy: the retry leaves the filter parked.
        apply_pending_osc99_filter(&registry, &pending);
        assert!(pending.borrow().is_some(), "a busy retry keeps it parked");
        drop(held);

        assert_eq!(
            verdict(&registry),
            Osc99FilterVerdict::Keep,
            "not applied while busy"
        );
        apply_pending_osc99_filter(&registry, &pending);
        assert_eq!(verdict(&registry), Osc99FilterVerdict::Drop);
        assert!(pending.borrow().is_none(), "the parked filter is consumed");
    }

    #[test]
    fn only_the_latest_deferred_filter_is_applied() {
        let registry = RefCell::new(Osc99Registry::default());
        let pending = RefCell::new(None);

        let held = registry.borrow_mut();
        install_osc99_filter(&registry, &pending, drop_all());
        install_osc99_filter(&registry, &pending, Osc99Filter::default());
        drop(held);
        apply_pending_osc99_filter(&registry, &pending);

        assert_eq!(verdict(&registry), Osc99FilterVerdict::Keep);
    }

    #[test]
    fn a_direct_install_after_a_deferral_beats_the_stale_parked_filter() {
        let registry = RefCell::new(Osc99Registry::default());
        let pending = RefCell::new(None);

        let held = registry.borrow_mut();
        install_osc99_filter(&registry, &pending, drop_all());
        drop(held);
        // The setting changed again while nothing was busy.
        install_osc99_filter(&registry, &pending, Osc99Filter::default());
        apply_pending_osc99_filter(&registry, &pending);

        assert_eq!(verdict(&registry), Osc99FilterVerdict::Keep);
    }

    #[test]
    fn a_busy_registry_and_pending_slot_drop_the_change() {
        let registry = RefCell::new(Osc99Registry::default());
        let pending = RefCell::new(None);

        let _held_registry = registry.borrow_mut();
        let _held_pending = pending.borrow_mut();
        assert_eq!(
            install_osc99_filter(&registry, &pending, drop_all()),
            Osc99FilterInstall::Dropped
        );
    }

    #[test]
    fn applying_with_nothing_parked_changes_nothing() {
        let registry = RefCell::new(Osc99Registry::default());
        let pending = RefCell::new(None);

        apply_pending_osc99_filter(&registry, &pending);

        assert_eq!(verdict(&registry), Osc99FilterVerdict::Keep);
    }

    #[test]
    fn each_configured_option_policy_maps_to_its_windowing_setting() {
        use freminal_common::config::MacosOptionAsAlt;
        use freminal_windowing::OptionAsAlt;

        assert_eq!(option_as_alt_for(MacosOptionAsAlt::None), OptionAsAlt::None);
        assert_eq!(
            option_as_alt_for(MacosOptionAsAlt::Left),
            OptionAsAlt::OnlyLeft
        );
        assert_eq!(
            option_as_alt_for(MacosOptionAsAlt::Right),
            OptionAsAlt::OnlyRight
        );
        assert_eq!(option_as_alt_for(MacosOptionAsAlt::Both), OptionAsAlt::Both);
    }

    #[test]
    fn option_as_alt_updates_cover_every_window_in_the_map_with_the_new_policy() {
        use std::collections::HashSet;

        use freminal_common::config::MacosOptionAsAlt;
        use freminal_windowing::OptionAsAlt;

        use crate::gui::test_support::gui_with_windows;

        let (mut gui, _windows) = gui_with_windows(&Config::default(), &[1, 1, 2]);
        let mut new = Config::default();
        new.keyboard.macos_option_as_alt = MacosOptionAsAlt::Right;

        gui.apply_config_state(new, None);

        let updates = gui.option_as_alt_updates();
        assert_eq!(updates.len(), 3, "one entry per window, no duplicates");
        let ids: HashSet<_> = updates.iter().map(|&(wid, _)| wid).collect();
        let expected: HashSet<_> = (1..=3).map(WindowId::for_test).collect();
        assert_eq!(ids, expected);
        assert!(
            updates
                .iter()
                .all(|&(_, value)| value == OptionAsAlt::OnlyRight),
            "every window gets the new policy: {updates:?}"
        );
    }

    #[test]
    fn option_as_alt_updates_never_include_the_settings_window() {
        use std::collections::HashSet;

        use crate::gui::test_support::gui_with_windows;

        let (mut gui, _windows) = gui_with_windows(&Config::default(), &[1, 1]);
        gui.settings_window_id = Some(WindowId::for_test(2));

        let ids: HashSet<_> = gui
            .option_as_alt_updates()
            .into_iter()
            .map(|(wid, _)| wid)
            .collect();

        assert_eq!(ids, HashSet::from([WindowId::for_test(1)]));
    }

    #[test]
    fn with_current_visits_the_in_flight_window_once_after_the_map() {
        let mut in_map = [1_u32, 2];
        let mut in_flight = 3_u32;

        let mut visited = Vec::new();
        for win in with_current(in_map.iter_mut(), Some(&mut in_flight)) {
            visited.push(*win);
            *win += 10;
        }

        assert_eq!(visited, [1, 2, 3], "every window, in-flight one last, once");
        assert_eq!(in_map, [11, 12], "mapped windows were mutable");
        assert_eq!(in_flight, 13, "the in-flight window was mutable");
    }

    #[test]
    fn with_current_without_an_in_flight_window_visits_only_the_map() {
        let in_map = [1_u32, 2];

        let visited: Vec<u32> = with_current(in_map.iter(), None).copied().collect();

        assert_eq!(visited, [1, 2]);
    }

    #[test]
    fn with_current_visits_the_in_flight_window_when_the_map_is_empty() {
        let in_flight = 7_u32;

        let visited: Vec<u32> = with_current(std::iter::empty(), Some(&in_flight))
            .copied()
            .collect();

        assert_eq!(visited, [7], "the only window is the in-flight one");
    }

    // ── Preset themes under reload, apply and preview ──────

    use std::sync::Arc;

    use crate::gui::follow_up_frame::FollowUpFrame;
    use crate::gui::ligature_shaping::LigatureShaping;
    use crate::gui::live_window::Live;
    use crate::gui::pane_preset::test_support::{give_preset, looks, theme_events, with_presets};
    use crate::gui::settings::{SettingsAction, SettingsModal, SettingsTab};
    use crate::gui::settings_theme::tests::{prompt_button, the_control};
    use crate::gui::test_support::RecordingSink;
    use crate::gui::test_support::ShowHarness;
    use freminal_common::config::ConfigLayerCandidates;
    use freminal_common::config::CursorShapeConfig;
    use freminal_common::config::PaneTitleBar;
    use freminal_common::config::ThemeMode;
    use freminal_common::custom_theme::{CustomTheme, ThemeColor};
    use freminal_common::preset::Preset;
    use freminal_common::themes::{self, SharedTheme};
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;

    fn preset_config(mode: ThemeMode, presets: &[(&str, Preset)]) -> Config {
        let mut config = Config::default();
        config.theme.mode = mode;
        with_presets(config, presets)
    }

    fn both_and_dark_only() -> [(&'static str, Preset); 2] {
        [
            (
                "both",
                looks(Some("dracula"), Some("solarized-light"), None),
            ),
            ("dark-only", looks(Some("dracula"), None, None)),
        ]
    }

    /// One window of three tabs: a pane with both preset themes, one without
    /// a preset, and one whose preset sets only the dark theme. The window's
    /// OS preference is light.
    fn three_looks(
        mode: ThemeMode,
    ) -> (
        crate::gui::FreminalGui,
        Vec<crossbeam_channel::Receiver<InputEvent>>,
    ) {
        let config = preset_config(mode, &both_and_dark_only());
        let (mut gui, mut windows) = gui_with_windows(&config, &[3]);
        let panes = windows.remove(0);
        give_preset(&mut gui, WindowId::for_test(1), panes[0].0, "both");
        give_preset(&mut gui, WindowId::for_test(1), panes[2].0, "dark-only");
        (gui, panes.into_iter().map(|(_, rx)| rx).collect())
    }

    fn seen(panes: &[crossbeam_channel::Receiver<InputEvent>]) -> Vec<Vec<String>> {
        panes.iter().map(theme_events).collect()
    }

    #[test]
    fn a_dark_to_light_apply_gives_each_pane_its_light_palette_then_the_scheme() {
        let (mut gui, panes) = three_looks(ThemeMode::Dark);

        gui.apply_config_state(preset_config(ThemeMode::Light, &both_and_dark_only()), None);

        assert_eq!(
            seen(&panes),
            [
                ["theme Solarized Light", "scheme Light"],
                ["theme Catppuccin Latte", "scheme Light"],
                ["theme Catppuccin Latte", "scheme Light"],
            ]
        );
    }

    #[test]
    fn a_scheme_change_between_equal_global_slugs_still_moves_preset_panes() {
        let same_slugs = |mode| {
            let mut config = preset_config(mode, &both_and_dark_only());
            config.theme.light_name.clone_from(&config.theme.dark_name);
            config
        };
        let config = same_slugs(ThemeMode::Dark);
        let (mut gui, mut windows) = gui_with_windows(&config, &[1]);
        let (pane, rx) = windows.remove(0).remove(0);
        give_preset(&mut gui, WindowId::for_test(1), pane, "both");

        gui.apply_config_state(same_slugs(ThemeMode::Light), None);

        assert_eq!(theme_events(&rx), ["theme Solarized Light", "scheme Light"]);
    }

    #[test]
    fn a_reload_that_edits_removes_and_restores_a_preset_reaches_its_panes() {
        let (mut gui, panes) = three_looks(ThemeMode::Dark);
        let themes_of = |panes: &[crossbeam_channel::Receiver<InputEvent>]| -> Vec<Vec<String>> {
            seen(panes)
                .into_iter()
                .map(|events| {
                    events
                        .into_iter()
                        .filter(|event| event.starts_with("theme"))
                        .collect()
                })
                .collect()
        };

        let edited = [
            ("both", looks(Some("nord"), None, None)),
            ("dark-only", looks(Some("dracula"), None, None)),
        ];
        gui.apply_config_state(preset_config(ThemeMode::Dark, &edited), None);
        assert_eq!(
            themes_of(&panes),
            [
                ["theme Nord"],
                ["theme Catppuccin Mocha"],
                ["theme Dracula"]
            ]
        );

        gui.apply_config_state(preset_config(ThemeMode::Dark, &[]), None);
        assert_eq!(themes_of(&panes), [["theme Catppuccin Mocha"]; 3]);

        gui.apply_config_state(preset_config(ThemeMode::Dark, &edited), None);
        assert_eq!(
            themes_of(&panes),
            [
                ["theme Nord"],
                ["theme Catppuccin Mocha"],
                ["theme Dracula"]
            ]
        );
    }

    /// Preview the theme `slug` the way an edit in Settings does.
    fn preview(gui: &mut crate::gui::FreminalGui, slug: &str) -> ThemePanes {
        let next = shown_everywhere(&gui.applied_preview, slug);
        change_theme(gui, next, PreviewTrigger::Edit)
    }

    /// `preview` as a draft that names `slug` for both preferences has it.
    fn shown_everywhere(preview: &VisualPreview, slug: &str) -> VisualPreview {
        let PreviewedTheme::Configured { mode, .. } = preview.theme else {
            panic!("a drafted theme to change");
        };
        let palette = SharedTheme::from(themes::by_slug(slug).expect("a built-in theme"));
        VisualPreview {
            theme: PreviewedTheme::Configured {
                mode,
                dark_os: palette.clone(),
                light_os: palette,
            },
            ..preview.clone()
        }
    }

    /// End the Settings session without applying, as Cancel does.
    fn cancel(gui: &mut crate::gui::FreminalGui, committed: &VisualPreview) -> ThemePanes {
        change_theme(gui, committed.clone(), PreviewTrigger::Revert)
    }

    fn change_theme(
        gui: &mut crate::gui::FreminalGui,
        next: VisualPreview,
        trigger: PreviewTrigger,
    ) -> ThemePanes {
        let diff = next.diff_from(&gui.applied_preview);
        let outcome = gui.change_preview_theme(&diff, trigger, None);
        gui.applied_preview = next;
        outcome
    }

    /// Two windows in `auto` mode, the first preferring light and the second
    /// dark, each with a pane without a preset and one whose preset sets both
    /// themes. The committed preview is the light window's, as a Settings
    /// window with that preference has it.
    fn two_schemes() -> (
        crate::gui::FreminalGui,
        VisualPreview,
        Vec<Vec<crossbeam_channel::Receiver<InputEvent>>>,
    ) {
        let config = preset_config(ThemeMode::Auto, &both_and_dark_only());
        let (mut gui, windows) = gui_with_windows(&config, &[2, 2]);
        for (n, panes) in (1_u64..).zip(&windows) {
            give_preset(&mut gui, WindowId::for_test(n), panes[1].0, "both");
        }
        if let Some(win) = gui.windows.get_mut(&WindowId::for_test(2)) {
            win.os_color_scheme = ColorScheme::Dark;
        }
        let committed = VisualPreview::from_config(&config);
        gui.applied_preview = committed.clone();
        let panes = windows
            .into_iter()
            .map(|w| w.into_iter().map(|(_, rx)| rx).collect())
            .collect();
        (gui, committed, panes)
    }

    /// What Cancel must send the panes of [`two_schemes`].
    const OWN_THEMES: [[[&str; 1]; 2]; 2] = [
        [["theme Catppuccin Latte"], ["theme Solarized Light"]],
        [["theme Catppuccin Mocha"], ["theme Dracula"]],
    ];

    #[test]
    fn cancel_gives_each_window_its_own_theme_back() {
        let (mut gui, committed, panes) = two_schemes();
        assert_eq!(preview(&mut gui, "nord"), ThemePanes::Sent);
        for window in &panes {
            drop(seen(window));
        }

        assert_eq!(cancel(&mut gui, &committed), ThemePanes::Sent);

        assert!(gui.preview_theme.is_none());
        for (window, expected) in panes.iter().zip(OWN_THEMES) {
            assert_eq!(seen(window), expected);
        }
    }

    fn point_at(gui: &mut crate::gui::FreminalGui, slug: &str) -> ThemePanes {
        let palette = themes::by_slug(slug).expect("a built-in theme");
        let next = gui
            .applied_preview
            .clone()
            .with_pointed_theme(palette.into());
        change_theme(gui, next, PreviewTrigger::Edit)
    }

    #[test]
    fn going_back_to_the_committed_theme_gives_each_window_its_own_at_once() {
        let (mut gui, committed, panes) = two_schemes();
        let _ = preview(&mut gui, "nord");
        for window in &panes {
            drop(seen(window));
        }

        let outcome = change_theme(&mut gui, committed.clone(), PreviewTrigger::Edit);
        assert_eq!(outcome, ThemePanes::Sent);

        assert!(gui.preview_theme.is_none());
        for (window, expected) in panes.iter().zip(OWN_THEMES) {
            assert_eq!(seen(window), expected);
        }
        // Nothing is left for Cancel to restore.
        assert_eq!(cancel(&mut gui, &committed), ThemePanes::Untouched);
    }

    /// Draft the mode `mode`, as the Settings window of [`two_schemes`], which
    /// prefers light, would preview it.
    fn draft_mode(gui: &mut crate::gui::FreminalGui, mode: ThemeMode) -> ThemePanes {
        let mut draft = gui.config.clone();
        draft.theme.mode = mode;
        let next = VisualPreview::from_config(&draft);
        change_theme(gui, next, PreviewTrigger::Edit)
    }

    /// What the light theme, previewed, sends the panes of one window of
    /// [`two_schemes`].
    fn light_preview() -> [Vec<String>; 2] {
        [vec!["theme Catppuccin Latte".to_owned()], vec![]]
    }

    #[test]
    fn choosing_the_mode_that_resolves_to_the_committed_theme_shows_it_in_every_window() {
        let (mut gui, _, panes) = two_schemes();

        assert_eq!(draft_mode(&mut gui, ThemeMode::Light), ThemePanes::Sent);

        for window in &panes {
            assert_eq!(seen(window), light_preview());
        }
    }

    #[test]
    fn choosing_dark_then_light_shows_the_light_theme_in_every_window() {
        let (mut gui, _, panes) = two_schemes();
        let _ = draft_mode(&mut gui, ThemeMode::Dark);
        for window in &panes {
            drop(seen(window));
        }

        assert_eq!(draft_mode(&mut gui, ThemeMode::Light), ThemePanes::Sent);

        for window in &panes {
            assert_eq!(seen(window), light_preview());
        }
    }

    #[test]
    fn going_back_to_the_committed_mode_gives_each_window_its_own_theme() {
        let (mut gui, _, panes) = two_schemes();
        let _ = draft_mode(&mut gui, ThemeMode::Light);
        for window in &panes {
            drop(seen(window));
        }

        assert_eq!(draft_mode(&mut gui, ThemeMode::Auto), ThemePanes::Sent);

        assert!(gui.preview_theme.is_none());
        for (window, expected) in panes.iter().zip(OWN_THEMES) {
            assert_eq!(seen(window), expected);
        }
    }

    #[test]
    fn leaving_a_pointed_theme_goes_back_to_the_drafted_mode() {
        let (mut gui, _, panes) = two_schemes();
        let _ = draft_mode(&mut gui, ThemeMode::Light);
        let drafted = gui.applied_preview.clone();
        let _ = point_at(&mut gui, "nord");
        for window in &panes {
            drop(seen(window));
        }

        let _ = change_theme(&mut gui, drafted, PreviewTrigger::Edit);

        for window in &panes {
            assert_eq!(seen(window), light_preview());
        }
    }

    #[test]
    fn leaving_a_row_of_the_committed_theme_gives_each_window_its_own() {
        let (mut gui, committed, panes) = two_schemes();
        // The light window's committed theme.
        let _ = point_at(&mut gui, "catppuccin-latte");
        for window in &panes {
            drop(seen(window));
        }

        // Only where the theme came from changes.
        let _ = change_theme(&mut gui, committed, PreviewTrigger::Edit);

        for (window, expected) in panes.iter().zip(OWN_THEMES) {
            assert_eq!(seen(window), expected);
        }
    }

    /// Pointing shows the committed theme in every window, the one with the
    /// other preference too, so Cancel has each to restore.
    #[test]
    fn cancel_after_previewing_the_committed_theme_still_restores_each_window() {
        let (mut gui, committed, panes) = two_schemes();
        let _ = preview(&mut gui, "nord");
        for window in &panes {
            drop(seen(window));
        }
        assert_eq!(point_at(&mut gui, "catppuccin-latte"), ThemePanes::Sent);
        for window in &panes {
            assert_eq!(
                seen(window),
                [vec!["theme Catppuccin Latte".to_owned()], vec![]]
            );
        }

        assert_eq!(cancel(&mut gui, &committed), ThemePanes::Sent);

        for (window, expected) in panes.iter().zip(OWN_THEMES) {
            assert_eq!(seen(window), expected);
        }
    }

    /// A custom theme that can be told by its background, `level`.
    fn grey_theme(level: u8) -> CustomTheme {
        let grey = ThemeColor::new(level, level, level);
        CustomTheme {
            foreground: ThemeColor::new(255, 255, 255),
            background: grey,
            ansi: [grey; 16],
            cursor: None,
            cursor_text: None,
            selection_bg: None,
            selection_fg: None,
        }
    }

    /// The background levels of the themes waiting on each of `panes`.
    fn backgrounds(panes: &[crossbeam_channel::Receiver<InputEvent>]) -> Vec<Vec<u8>> {
        panes
            .iter()
            .map(|rx| {
                rx.try_iter()
                    .filter_map(|event| match event {
                        InputEvent::ThemeChange(palette) => Some(palette.background.0),
                        _ => None,
                    })
                    .collect()
            })
            .collect()
    }

    /// The dark theme is the custom theme `global`, the preset `own` sets the
    /// custom theme `mine`, and neither colour of `spare` is used by anything.
    fn custom_config(global: u8, mine: u8, spare: u8) -> Config {
        let mut config =
            preset_config(ThemeMode::Dark, &[("own", looks(Some("mine"), None, None))]);
        for (name, level) in [("global", global), ("mine", mine), ("spare", spare)] {
            config.custom_themes.set(name.to_owned(), grey_theme(level));
        }
        config.theme.dark_name = "global".to_owned();
        config
    }

    /// One window of two panes under [`custom_config`]: the first has no
    /// preset, and the second has `own`.
    fn global_and_own() -> (
        crate::gui::FreminalGui,
        Vec<crossbeam_channel::Receiver<InputEvent>>,
    ) {
        let (mut gui, mut windows) = gui_with_windows(&custom_config(10, 20, 30), &[2]);
        let panes = windows.remove(0);
        give_preset(&mut gui, WindowId::for_test(1), panes[1].0, "own");
        (gui, panes.into_iter().map(|(_, rx)| rx).collect())
    }

    /// Apply and Reload both commit through `apply_config_state`.
    #[test]
    fn new_colours_under_the_same_name_reach_every_pane_that_shows_them() {
        let (mut gui, panes) = global_and_own();

        gui.apply_config_state(custom_config(10, 20, 30), None);
        assert_eq!(backgrounds(&panes), [Vec::<u8>::new(), vec![]]);

        gui.apply_config_state(custom_config(10, 20, 31), None);
        assert_eq!(backgrounds(&panes), [Vec::<u8>::new(), vec![]]);

        // Used by a preset only.
        gui.apply_config_state(custom_config(10, 21, 31), None);
        assert_eq!(backgrounds(&panes), [vec![], vec![21]]);

        gui.apply_config_state(custom_config(11, 21, 31), None);
        assert_eq!(backgrounds(&panes), [vec![11], vec![21]]);
    }

    /// The first window prefers light and the second dark.
    #[test]
    fn a_changed_light_theme_reaches_only_the_windows_that_prefer_light() {
        fn auto_config(light: u8) -> Config {
            let mut config = preset_config(ThemeMode::Auto, &[]);
            for (name, level) in [("night", 10), ("day", light)] {
                config.custom_themes.set(name.to_owned(), grey_theme(level));
            }
            config.theme.dark_name = "night".to_owned();
            config.theme.light_name = "day".to_owned();
            config
        }

        let (mut gui, mut windows) = gui_with_windows(&auto_config(20), &[2, 1]);
        for (id, scheme) in [(1, ColorScheme::Light), (2, ColorScheme::Dark)] {
            gui.windows
                .get_mut(&WindowId::for_test(id))
                .expect("the window")
                .os_color_scheme = scheme;
        }
        let dark: Vec<_> = windows.remove(1).into_iter().map(|(_, rx)| rx).collect();
        let light: Vec<_> = windows.remove(0).into_iter().map(|(_, rx)| rx).collect();

        gui.apply_config_state(auto_config(21), None);

        assert_eq!(backgrounds(&light), [vec![21], vec![21]]);
        assert_eq!(backgrounds(&dark), [Vec::<u8>::new()]);
    }

    /// Draft `edit` over the committed config, as the Settings window does.
    fn draft(gui: &mut crate::gui::FreminalGui, edit: impl FnOnce(&mut Config)) -> ThemePanes {
        let mut draft = gui.config.clone();
        edit(&mut draft);
        change_theme(
            gui,
            VisualPreview::from_config(&draft),
            PreviewTrigger::Edit,
        )
    }

    #[test]
    fn an_edited_colour_previews_and_cancel_restores_it() {
        let (mut gui, panes) = global_and_own();
        let committed = gui.applied_preview.clone();

        let outcome = draft(&mut gui, |config| {
            config
                .custom_themes
                .set("global".to_owned(), grey_theme(12));
        });
        assert_eq!(outcome, ThemePanes::Sent);
        assert_eq!(backgrounds(&panes), [vec![12], vec![]]);
        assert_eq!(gui.shown_theme(ColorScheme::Dark).palette.background.0, 12);

        assert_eq!(cancel(&mut gui, &committed), ThemePanes::Sent);
        assert_eq!(backgrounds(&panes), [vec![10], vec![20]]);
    }

    #[test]
    fn a_theme_drafted_for_the_other_preference_shows_in_its_windows() {
        let (mut gui, committed, panes) = two_schemes();

        // The Settings window prefers light, and the dark theme is drafted.
        let _ = draft(&mut gui, |config| {
            config.theme.dark_name = "nord".to_owned();
        });

        assert_eq!(
            panes.iter().map(|window| seen(window)).collect::<Vec<_>>(),
            [
                [vec!["theme Catppuccin Latte".to_owned()], vec![]],
                [vec!["theme Nord".to_owned()], vec![]],
            ]
        );
        assert_eq!(
            gui.chrome_palette(&gui.windows[&WindowId::for_test(2)])
                .slug,
            "nord"
        );
        let _ = cancel(&mut gui, &committed);
        for (window, expected) in panes.iter().zip(OWN_THEMES) {
            assert_eq!(seen(window), expected);
        }
    }

    /// Tell the window `n` that its operating system now prefers `scheme`.
    fn follow(gui: &mut crate::gui::FreminalGui, n: u64, scheme: ColorScheme) {
        let id = WindowId::for_test(n);
        let mut win = gui.windows.remove(&id).expect("the window");
        gui.follow_os_scheme_in_frame(&mut win, scheme);
        gui.windows.insert(id, win);
    }

    #[test]
    fn an_os_switch_during_a_preview_shows_what_is_drafted_for_it() {
        let (mut gui, _, panes) = two_schemes();
        let _ = draft(&mut gui, |config| {
            config.theme.dark_name = "nord".to_owned();
        });
        for window in &panes {
            drop(seen(window));
        }

        follow(&mut gui, 1, ColorScheme::Dark);

        // The second pane's preset keeps its own theme.
        assert_eq!(
            seen(&panes[0]),
            [
                vec!["theme Nord", "scheme Dark"],
                vec!["theme Dracula", "scheme Dark"]
            ]
        );
    }

    /// The committed mode does not follow the operating system, and the
    /// drafted one does.
    #[test]
    fn a_drafted_auto_mode_follows_an_os_switch() {
        let (mut gui, panes) = three_looks(ThemeMode::Dark);
        let _ = draft(&mut gui, |config| {
            config.theme.mode = ThemeMode::Auto;
            config.theme.light_name = "solarized-light".to_owned();
        });
        drop(seen(&panes));

        follow(&mut gui, 1, ColorScheme::Light);
        assert_eq!(seen(&panes)[1], ["theme Solarized Light", "scheme Dark"]);

        follow(&mut gui, 1, ColorScheme::Dark);
        assert_eq!(seen(&panes)[1], ["theme Catppuccin Mocha", "scheme Dark"]);
    }

    #[test]
    fn cancel_without_a_theme_preview_sends_no_theme() {
        let (mut gui, committed, panes) = two_schemes();

        assert_eq!(cancel(&mut gui, &committed), ThemePanes::Untouched);

        for window in &panes {
            assert_eq!(seen(window), [Vec::<String>::new(), Vec::new()]);
        }
    }

    #[test]
    fn a_preview_skips_panes_whose_preset_sets_the_theme_and_cancel_restores_every_pane() {
        let (mut gui, panes) = three_looks(ThemeMode::Dark);
        let nord = themes::by_slug("nord").expect("a built-in theme");

        let committed = gui.applied_preview.clone();
        let _ = preview(&mut gui, &nord.slug);
        assert_eq!(
            seen(&panes),
            [vec![], vec!["theme Nord".to_owned()], vec![]]
        );

        let _ = cancel(&mut gui, &committed);
        assert_eq!(
            seen(&panes),
            [
                ["theme Dracula"],
                ["theme Catppuccin Mocha"],
                ["theme Dracula"]
            ]
        );
    }

    #[test]
    fn a_theme_pointed_at_is_not_sent_to_a_pane_whose_preset_sets_the_theme() {
        let (mut gui, panes) = three_looks(ThemeMode::Dark);

        let _ = point_at(&mut gui, "nord");

        assert_eq!(
            seen(&panes),
            [vec![], vec!["theme Nord".to_owned()], vec![]]
        );
    }

    /// Draw the Settings window of `gui`, which prefers light, for one frame
    /// holding `events`, and carry out what it asks for as the app does.
    fn settings_frame(
        gui: &mut crate::gui::FreminalGui,
        ctx: &egui::Context,
        clock: &mut f64,
        events: Vec<egui::Event>,
    ) -> Option<egui::accesskit::TreeUpdate> {
        settings_frame_after(gui, ctx, clock, 0.1, events)
    }

    /// [`settings_frame`], `seconds` after the last one.
    fn settings_frame_after(
        gui: &mut crate::gui::FreminalGui,
        ctx: &egui::Context,
        clock: &mut f64,
        seconds: f64,
        events: Vec<egui::Event>,
    ) -> Option<egui::accesskit::TreeUpdate> {
        settings_frame_of(gui, ctx, clock, seconds, events, 4000.0)
    }

    /// [`settings_frame_after`], in a window `height` points high.
    fn settings_frame_of(
        gui: &mut crate::gui::FreminalGui,
        ctx: &egui::Context,
        clock: &mut f64,
        seconds: f64,
        events: Vec<egui::Event>,
        height: f32,
    ) -> Option<egui::accesskit::TreeUpdate> {
        *clock += seconds;
        let input = egui::RawInput {
            time: Some(*clock),
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, height),
            )),
            ..Default::default()
        };
        let mut action = SettingsAction::None;
        let mut output = ctx.run_ui(input, |ui| {
            action = gui.settings_modal.show_standalone(ui.ctx());
        });
        let tree = output.platform_output.accesskit_update.take();
        output.drop_without_applying_deltas();
        match action {
            SettingsAction::Preview(next, trigger) => {
                gui.apply_visual_preview(&next, trigger, &RecordingSink::default(), None);
            }
            SettingsAction::Applied => {
                let applied = gui.settings_modal.applied_config().clone();
                gui.apply_config_state(applied, None);
            }
            _ => {}
        }
        tree
    }

    /// The theme each window draws its chrome with.
    fn chrome(gui: &crate::gui::FreminalGui) -> [std::borrow::Cow<'static, str>; 2] {
        [1, 2].map(|n| {
            gui.chrome_palette(&gui.windows[&WindowId::for_test(n)])
                .name
                .clone()
        })
    }

    /// A Settings window open on the Theme tab over two windows in `auto`
    /// mode, the first preferring light and the second dark.
    struct ThemeSession {
        gui: crate::gui::FreminalGui,
        panes: Vec<crossbeam_channel::Receiver<InputEvent>>,
        ctx: egui::Context,
        /// The time on the clock of the Settings window that is open.
        clock: f64,
        /// When that window was opened: its clock starts at 0.
        opened: f64,
        /// How high the Settings window is.
        height: f32,
        tree: egui::accesskit::TreeUpdate,
        _dir: tempfile::TempDir,
    }

    impl ThemeSession {
        fn open() -> Self {
            Self::open_with(&preset_config(ThemeMode::Auto, &[]))
        }

        fn open_with(config: &Config) -> Self {
            let dir = freminal_common::test_temp::tempdir().expect("tempdir");
            let (mut gui, windows) = gui_with_windows(config, &[1, 1]);
            if let Some(win) = gui.windows.get_mut(&WindowId::for_test(2)) {
                win.os_color_scheme = ColorScheme::Dark;
            }
            let panes: Vec<_> = windows.into_iter().flatten().map(|(_, rx)| rx).collect();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut clock = 0.0;
            gui.settings_modal = SettingsModal::new(Some(dir.path().join("config.toml")));
            gui.settings_modal.open(config, Vec::new());
            gui.settings_modal.set_active_tab(SettingsTab::Theme);
            gui.applied_preview = gui.settings_modal.committed_preview().clone();
            let mut tree = None;
            for _ in 0..3 {
                tree = settings_frame(&mut gui, &ctx, &mut clock, Vec::new()).or(tree);
            }
            Self {
                gui,
                panes,
                ctx,
                clock,
                opened: 0.0,
                height: 4000.0,
                tree: tree.expect("an accessibility tree"),
                _dir: dir,
            }
        }

        /// The time across every Settings window the session has had.
        fn now(&self) -> f64 {
            self.opened + self.clock
        }

        /// End the session if Settings has closed, as the app does.
        fn end_if_closed(&mut self) {
            if !self.gui.settings_modal.is_open {
                self.gui
                    .end_settings_session(&RecordingSink::default(), None);
            }
        }

        /// Open Settings on the Theme tab in a new window, `away` seconds
        /// after the last frame, and draw its first frame.
        fn reopen(&mut self, away: f64) {
            self.opened += self.clock + away;
            self.clock = 0.0;
            self.ctx = egui::Context::default();
            self.ctx.enable_accesskit();
            let config = self.gui.config.clone();
            self.gui
                .settings_modal
                .open_to_tab(&config, Vec::new(), SettingsTab::Theme);
            self.gui.applied_preview = self.gui.settings_modal.committed_preview().clone();
            self.frame_after(0.0, Vec::new());
        }

        fn node(&self, label: &str) -> (egui::accesskit::NodeId, egui::Pos2) {
            let id = the_control(&self.tree, label);
            let place = self.place(id).expect("the control has bounds");
            (id, place)
        }

        /// The middle of the control `id`, if it has a place.
        fn place(&self, id: egui::accesskit::NodeId) -> Option<egui::Pos2> {
            use conv2::ConvUtil;
            let (_, node) = self.tree.nodes.iter().find(|(node_id, _)| *node_id == id)?;
            let bounds = node.bounds()?;
            let mid = |a: f64, b: f64| a.midpoint(b).approx_as::<f32>().expect("finite");
            Some(egui::pos2(
                mid(bounds.x0, bounds.x1),
                mid(bounds.y0, bounds.y1),
            ))
        }

        fn frame_after(&mut self, seconds: f64, events: Vec<egui::Event>) {
            let tree = settings_frame_of(
                &mut self.gui,
                &self.ctx,
                &mut self.clock,
                seconds,
                events,
                self.height,
            );
            if let Some(tree) = tree {
                self.tree = tree;
            }
        }

        /// Move the pointer to `at` and stay there.
        fn hover(&mut self, at: egui::Pos2) {
            // Long enough for a preview held back by the last change.
            for events in [
                vec![egui::Event::PointerMoved(at - egui::vec2(1.0, 0.0))],
                vec![egui::Event::PointerMoved(at)],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ] {
                self.frame_after(0.1, events);
            }
        }

        fn request(&mut self, action: egui::accesskit::Action, label: &str) {
            let request = egui::accesskit::ActionRequest {
                action,
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: self.node(label).0,
                data: None,
            };
            self.frame_after(0.1, vec![egui::Event::AccessKitActionRequest(request)]);
        }

        fn sent(&self) -> Vec<Vec<String>> {
            seen(&self.panes)
        }

        fn key_with(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
            let event = |pressed| egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            };
            self.frame_after(0.1, vec![event(true), event(false)]);
            self.frame_after(0.1, Vec::new());
        }

        fn key(&mut self, key: egui::Key) {
            self.key_with(key, egui::Modifiers::NONE);
        }

        /// What assistive technology calls the control with the focus.
        fn focused(&self) -> &str {
            self.tree
                .nodes
                .iter()
                .find(|(id, _)| *id == self.tree.focus)
                .and_then(|(_, node)| node.label())
                .unwrap_or_default()
        }

        /// Press Tab until the focus is on a control whose name starts with
        /// `name`.
        fn tab_to(&mut self, name: &str) {
            for _ in 0..90 {
                if self.focused().starts_with(name) {
                    return;
                }
                self.key(egui::Key::Tab);
            }
            panic!("Tab never reached {name:?}, last on {:?}", self.focused());
        }
    }

    /// What the two windows of a [`ThemeSession`] are sent for Nord.
    fn nord_everywhere() -> Vec<Vec<String>> {
        vec![vec!["theme Nord".to_owned()]; 2]
    }

    /// How far apart the repeats of a held key come, from the fastest to
    /// slower than a preview waits, and how many of each make three seconds.
    const REPEATS: [(f64, usize); 6] = [
        (0.05, 60),
        (0.1, 30),
        (0.22, 14),
        (0.25, 12),
        (0.3, 10),
        (0.5, 6),
    ];

    /// A key of a held press.
    fn repeated(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// The themes each pane is sent over `times` of doing `again` every `gap`
    /// seconds, a theme sent again not counted.
    fn changes_while_repeating(
        session: &mut ThemeSession,
        (gap, times): (f64, usize),
        mut again: impl FnMut(&mut ThemeSession),
    ) -> Vec<Vec<String>> {
        let mut changes = session.sent();
        for _ in 0..times {
            again(session);
            session.frame_after(gap, Vec::new());
            for (all, new) in changes.iter_mut().zip(session.sent()) {
                all.extend(new);
            }
        }
        for pane in &mut changes {
            pane.retain(|sent| sent.starts_with("theme "));
            pane.dedup();
        }
        changes
    }

    /// Point at Nord, then check that doing `again` at any of [`REPEATS`]
    /// ends the preview once and for all, and that moving the pointer brings
    /// it back.
    fn repeating_ends_the_preview_once(
        ready: impl Fn(&mut ThemeSession),
        again: impl Fn(&mut ThemeSession),
    ) {
        for repeat @ (gap, _) in REPEATS {
            let mut session = ThemeSession::open();
            let row = session.node("Nord, dark theme").1;
            session.hover(row);
            assert_eq!(session.sent(), nord_everywhere(), "{gap}");
            ready(&mut session);

            let changes = changes_while_repeating(&mut session, repeat, &again);

            for pane in &changes {
                assert!(pane.len() <= 1, "{gap}: {changes:?}");
                assert!(!pane.contains(&"theme Nord".to_owned()), "{gap}");
            }
            session.hover(row + egui::vec2(1.0, 0.0));
            assert_eq!(session.sent(), nord_everywhere(), "{gap}");
        }
    }

    #[test]
    fn a_held_apply_does_not_alternate_with_the_theme_pointed_at() {
        repeating_ends_the_preview_once(
            |session| session.request(egui::accesskit::Action::Focus, "Apply"),
            |session| {
                let apply = session.node("Apply").0;
                assert_eq!(session.tree.focus, apply, "every press is on Apply");
                session.frame_after(0.001, vec![repeated(egui::Key::Enter)]);
            },
        );
    }

    /// The background each window draws its chrome with.
    fn chrome_backgrounds(gui: &crate::gui::FreminalGui) -> [(u8, u8, u8); 2] {
        [1, 2].map(|n| {
            gui.chrome_palette(&gui.windows[&WindowId::for_test(n)])
                .background
        })
    }

    #[test]
    fn a_custom_theme_edited_by_keys_reaches_panes_and_chrome_and_discard_takes_it_back() {
        let mut config = preset_config(ThemeMode::Dark, &[]);
        config.custom_themes.set("mine".to_owned(), grey_theme(40));
        config.theme.dark_name = "mine".to_owned();
        let mut session = ThemeSession::open_with(&config);

        session.tab_to("Text, #");
        session.key(egui::Key::ArrowDown);
        session.key(egui::Key::Enter);
        session.tab_to("Background, hex colour");
        session.key_with(egui::Key::A, egui::Modifiers::COMMAND);
        assert_eq!(backgrounds(&session.panes), vec![Vec::<u8>::new(); 2]);

        session.frame_after(0.1, vec![egui::Event::Text("#556677".to_owned())]);
        session.frame_after(0.1, Vec::new());

        assert_eq!(backgrounds(&session.panes), vec![vec![0x55]; 2]);
        assert_eq!(chrome_backgrounds(&session.gui), [(0x55, 0x66, 0x77); 2]);

        session.tab_to("Cancel");
        session.key(egui::Key::Enter);
        session.tab_to("Discard");
        session.key(egui::Key::Enter);

        assert!(!session.gui.settings_modal.is_open);
        assert_eq!(backgrounds(&session.panes), vec![vec![40]; 2]);
        assert_eq!(chrome_backgrounds(&session.gui), [(40, 40, 40); 2]);
    }

    #[test]
    fn a_held_reload_does_not_alternate_with_the_theme_pointed_at() {
        repeating_ends_the_preview_once(
            |_| {},
            |session| {
                // What Reload Config does to the app and to Settings.
                session
                    .gui
                    .apply_config_state(session.gui.config.clone(), None);
                session
                    .gui
                    .settings_modal
                    .sync_from_config(&session.gui.config);
            },
        );
    }

    #[test]
    fn a_save_over_broken_files_is_still_told_after_the_window_closes() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let [path, later] = ["config.toml", "later.toml"].map(|name| dir.path().join(name));
        std::fs::write(&path, "[font\n").expect("write");
        std::fs::write(&later, "[presets.work]\ndark_theme = \"gone\"\n").expect("write");
        let config = preset_config(ThemeMode::Dark, &[]);
        let (mut gui, _) = gui_with_windows(&config, &[1]);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        gui.settings_modal =
            SettingsModal::new(Some(path.clone())).with_layer_candidates(ConfigLayerCandidates {
                system: None,
                user: Some(path),
                freminal_config: Some(later),
            });
        gui.settings_modal.open(&config, Vec::new());
        gui.applied_preview = gui.settings_modal.committed_preview().clone();
        let mut clock = 0.0;
        let mut tree = None;
        for _ in 0..3 {
            tree = settings_frame(&mut gui, &ctx, &mut clock, Vec::new()).or(tree);
        }
        let ok = the_control(&tree.expect("an accessibility tree"), "OK");
        let press = egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: ok,
            data: None,
        });
        let _ = settings_frame(&mut gui, &ctx, &mut clock, vec![press]);
        assert!(!gui.settings_modal.is_open, "setup");

        let sink = RecordingSink::default();
        gui.end_settings_session(&sink, None);

        let toasts = gui.toasts.borrow();
        let (title, detail) = toasts.last_text().expect("a toast");
        assert_eq!(title, "Config warning");
        let detail = detail.expect("a detail");
        assert!(
            detail.starts_with("Saved, but freminal will not start"),
            "{detail}"
        );
        assert!(sink.requests().contains(&WindowId::for_test(1)));
    }

    #[test]
    fn a_theme_named_like_a_built_in_is_reported_as_a_config_warning() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let grey = "\"#808080\"";
        let ansi = [grey; 16].join(", ");
        std::fs::write(
            &path,
            format!(
                "[custom_themes.nord]\nforeground = {grey}\nbackground = {grey}\n\
                 ansi = [{ansi}]\n"
            ),
        )
        .expect("write the config");
        let (_, warnings) =
            freminal_common::config::load_config_layers(&[path]).expect("the config loads");
        assert_eq!(warnings.len(), 1, "setup: {warnings:?}");
        let (gui, _) = gui_with_windows(&preset_config(ThemeMode::Dark, &[]), &[1]);

        gui.report_config_warnings(&warnings);

        assert_eq!(
            gui.toasts.borrow().last_text(),
            Some(("Config warning", Some(warnings[0].as_str())))
        );
    }

    #[test]
    fn renaming_the_theme_pointed_at_ends_the_preview_once() {
        for (gap, times) in REPEATS {
            let mut config = preset_config(ThemeMode::Dark, &[]);
            config.custom_themes.set("mine".to_owned(), grey_theme(40));
            config.theme.dark_name = "nord".to_owned();
            let mut session = ThemeSession::open_with(&config);
            session.request(egui::accesskit::Action::Focus, "Theme name");
            let row = session.node("mine (custom), dark theme").1;
            session.hover(row);
            assert_eq!(backgrounds(&session.panes), vec![vec![40]; 2], "{gap}");

            let mut changes = 0;
            for _ in 0..times {
                session.frame_after(gap, vec![egui::Event::Text("x".to_owned())]);
                for pane in backgrounds(&session.panes) {
                    assert!(!pane.contains(&40), "{gap}: the preview came back");
                    changes += pane.len();
                }
            }

            assert!(changes <= 2, "{gap}: {changes} changes to two panes");
            assert!(
                session.gui.settings_modal.is_dirty(),
                "the theme was renamed"
            );
        }
    }

    #[test]
    fn pointing_in_settings_reaches_every_pane_and_window_and_leaving_undoes_it() {
        let mut session = ThemeSession::open();
        let nord = session.node("Nord, dark theme").1;
        let outside = egui::pos2(1.0, 1.0);
        let own = vec![
            vec!["theme Catppuccin Latte".to_owned()],
            vec!["theme Catppuccin Mocha".to_owned()],
        ];
        assert_eq!(session.sent(), vec![Vec::<String>::new(); 2]);

        session.hover(nord);
        assert_eq!(session.sent(), nord_everywhere());
        assert_eq!(chrome(&session.gui), ["Nord", "Nord"]);

        session.hover(outside);
        assert_eq!(session.sent(), own);
        assert_eq!(
            chrome(&session.gui),
            ["Catppuccin Latte", "Catppuccin Mocha"]
        );

        session.hover(nord);
        assert_eq!(session.sent(), nord_everywhere());
        // Apply, without moving the pointer from the row.
        session.request(egui::accesskit::Action::Click, "Apply");
        // Applying gives each pane its own theme.
        for (pane, own) in session.sent().iter().zip(&own) {
            assert_eq!(pane.first(), own.first());
        }
        assert_eq!(
            chrome(&session.gui),
            ["Catppuccin Latte", "Catppuccin Mocha"]
        );
        // The pointer rests on the row, so nothing is previewed again.
        session.frame_after(0.25, Vec::new());
        session.frame_after(0.25, Vec::new());
        assert_eq!(session.sent(), vec![Vec::<String>::new(); 2]);
        session.hover(nord + egui::vec2(1.0, 0.0));
        assert_eq!(session.sent(), nord_everywhere());
        assert_eq!(chrome(&session.gui), ["Nord", "Nord"]);
    }

    #[test]
    fn a_preview_reaches_a_pane_whose_preset_sets_only_the_other_scheme() {
        let (gui, panes) = three_looks(ThemeMode::Light);
        let nord = themes::by_slug("nord").expect("a built-in theme");

        gui.push_theme_preview(&nord.into(), None);

        assert_eq!(
            seen(&panes),
            [
                vec![],
                vec!["theme Nord".to_owned()],
                vec!["theme Nord".to_owned()]
            ]
        );
    }

    #[test]
    fn a_preview_in_auto_mode_goes_by_each_windows_own_scheme() {
        let (mut gui, panes) = three_looks(ThemeMode::Auto);
        let nord = themes::by_slug("nord").expect("a built-in theme");
        if let Some(win) = gui.windows.get_mut(&WindowId::for_test(1)) {
            win.os_color_scheme = ColorScheme::Dark;
        }

        gui.push_theme_preview(&nord.into(), None);

        assert_eq!(
            seen(&panes),
            [vec![], vec!["theme Nord".to_owned()], vec![]]
        );
    }

    #[test]
    fn applying_after_a_preview_corrects_every_pane_even_one_whose_palette_is_unchanged() {
        let (mut gui, panes) = three_looks(ThemeMode::Dark);
        let nord = themes::by_slug("nord").expect("a built-in theme");
        gui.preview_theme = Some(nord.into());
        gui.push_theme_preview(&nord.into(), None);
        drop(seen(&panes));

        // The applied theme is the one that was committed all along.
        let unchanged = gui.config.clone();
        gui.apply_config_state(unchanged, None);

        assert_eq!(
            seen(&panes),
            [
                ["theme Dracula", "scheme Dark"],
                ["theme Catppuccin Mocha", "scheme Dark"],
                ["theme Dracula", "scheme Dark"],
            ]
        );
    }

    #[test]
    fn applying_an_unchanged_config_without_a_preview_sends_no_theme() {
        let (mut gui, panes) = three_looks(ThemeMode::Dark);

        let unchanged = gui.config.clone();
        gui.apply_config_state(unchanged, None);

        assert_eq!(seen(&panes), [["scheme Dark"]; 3]);
    }

    // ── Host-capability glue of `apply_config_state` ──────

    use crate::gui::host_capabilities::host_capabilities;
    use crate::gui::test_support::gui_with_windows;
    use freminal_common::config::{Config, KittyFileTransmissionPolicy};
    use freminal_common::host_capabilities::HostCapabilities;
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_windowing::WindowId;

    /// A config differing from `Config::default()` in a switch
    /// `host_capabilities` reads, and not in any notification routing (so the
    /// notification service is never wanted, and never started, here).
    fn file_transfer_allowed() -> Config {
        let mut config = Config::default();
        config.security.allow_kitty_file_transfer = KittyFileTransmissionPolicy::Allow;
        config
    }

    /// The `HostCapabilitiesChange` payloads waiting on `rx`; every other
    /// event `apply_config_state` sends (theme mode, cursor) is skipped.
    fn capability_changes(rx: &crossbeam_channel::Receiver<InputEvent>) -> Vec<HostCapabilities> {
        rx.try_iter()
            .filter_map(|event| match event {
                InputEvent::HostCapabilitiesChange(caps) => Some(caps),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn applying_a_capability_change_sends_the_new_capabilities_to_every_pane() {
        let (mut gui, windows) = gui_with_windows(&Config::default(), &[2, 1]);
        let new = file_transfer_allowed();
        let expected = host_capabilities(&new, gui.osc99_daemon.get(), gui.clipboard_backend.get());
        assert_ne!(
            expected,
            host_capabilities(
                &Config::default(),
                gui.osc99_daemon.get(),
                gui.clipboard_backend.get()
            ),
            "setup: the change must alter the capabilities"
        );

        gui.apply_config_state(new, None);

        assert_eq!(
            gui.config.security.allow_kitty_file_transfer,
            KittyFileTransmissionPolicy::Allow,
            "the new config is the one in effect"
        );
        for (pane, rx) in windows.iter().flatten() {
            assert_eq!(capability_changes(rx), vec![expected], "pane {pane:?}");
        }
    }

    #[test]
    fn applying_a_capability_change_reaches_the_in_flight_window_too() {
        let (mut gui, windows) = gui_with_windows(&Config::default(), &[1, 2]);
        let mut in_flight = gui
            .windows
            .remove(&WindowId::for_test(2))
            .expect("window 2 exists");
        let new = file_transfer_allowed();
        let expected = host_capabilities(&new, gui.osc99_daemon.get(), gui.clipboard_backend.get());

        gui.apply_config_state(new, Some(&mut in_flight));

        for (pane, rx) in windows.iter().flatten() {
            assert_eq!(capability_changes(rx), vec![expected], "pane {pane:?}");
        }
    }

    #[test]
    fn applying_a_config_that_changes_no_capability_sends_none() {
        let (mut gui, windows) = gui_with_windows(&Config::default(), &[1]);
        let mut new = Config::default();
        new.cursor.blink = !new.cursor.blink;
        assert_eq!(
            host_capabilities(&new, gui.osc99_daemon.get(), gui.clipboard_backend.get()),
            host_capabilities(
                &Config::default(),
                gui.osc99_daemon.get(),
                gui.clipboard_backend.get()
            ),
            "setup: the change must not alter the capabilities"
        );

        gui.apply_config_state(new, None);

        for (_, rx) in windows.iter().flatten() {
            assert_eq!(capability_changes(rx), Vec::<HostCapabilities>::new());
        }
    }

    #[test]
    fn applying_the_config_already_in_effect_sends_no_capability_change() {
        let (mut gui, windows) = gui_with_windows(&file_transfer_allowed(), &[1]);

        gui.apply_config_state(file_transfer_allowed(), None);

        for (_, rx) in windows.iter().flatten() {
            assert_eq!(capability_changes(rx), Vec::<HostCapabilities>::new());
        }
    }

    // ── Word characters of `apply_config_state` ──────

    /// The `WordCharactersChange` rules waiting on `rx`.
    fn word_rule_changes(
        rx: &crossbeam_channel::Receiver<InputEvent>,
    ) -> Vec<std::sync::Arc<WordCharacters>> {
        rx.try_iter()
            .filter_map(|event| match event {
                InputEvent::WordCharactersChange(rule) => Some(rule),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn applying_a_word_characters_change_sends_one_shared_rule_to_every_pane() {
        let (mut gui, windows) = gui_with_windows(&Config::default(), &[2, 1]);
        let mut new = Config::default();
        new.selection.word_characters = WordCharacterSet::new(":,");
        new.selection.word_characters_forward = WordCharacterSet::new("-");
        let expected = new.selection.word_rule();

        gui.apply_config_state(new, None);

        let mut received = Vec::new();
        for (pane, rx) in windows.iter().flatten() {
            let rules = word_rule_changes(rx);
            assert_eq!(rules.len(), 1, "pane {pane:?}");
            assert_eq!(*rules[0], expected, "pane {pane:?}");
            received.push(rules.into_iter().next().expect("one rule"));
        }
        assert!(
            received
                .windows(2)
                .all(|pair| std::sync::Arc::ptr_eq(&pair[0], &pair[1])),
            "every pane gets the same Arc"
        );
    }

    #[test]
    fn changing_only_the_forward_set_also_sends_the_rule() {
        let (mut gui, windows) = gui_with_windows(&Config::default(), &[1]);
        let mut new = Config::default();
        new.selection.word_characters_forward = WordCharacterSet::new("-");

        gui.apply_config_state(new, None);

        for (_, rx) in windows.iter().flatten() {
            assert_eq!(word_rule_changes(rx).len(), 1);
        }
    }

    #[test]
    fn applying_a_word_characters_change_reaches_the_in_flight_window_too() {
        let (mut gui, windows) = gui_with_windows(&Config::default(), &[1, 2]);
        let mut in_flight = gui
            .windows
            .remove(&WindowId::for_test(2))
            .expect("window 2 exists");
        let mut new = Config::default();
        new.selection.word_characters = WordCharacterSet::empty();

        gui.apply_config_state(new, Some(&mut in_flight));

        for (pane, rx) in windows.iter().flatten() {
            assert_eq!(word_rule_changes(rx).len(), 1, "pane {pane:?}");
        }
    }

    #[test]
    fn a_config_that_leaves_the_word_characters_alone_sends_no_rule() {
        let (mut gui, windows) = gui_with_windows(&Config::default(), &[1]);
        let mut new = Config::default();
        new.cursor.blink = !new.cursor.blink;

        gui.apply_config_state(new, None);

        for (_, rx) in windows.iter().flatten() {
            assert_eq!(word_rule_changes(rx).len(), 0);
        }
    }

    // ── Window background opacity broadcast ──────

    use freminal_common::colors::{BackgroundTransparency, TransparentBackgroundColors};

    /// The window opacities of the `BackgroundTransparencyChange` events
    /// waiting on `rx`.
    fn opacity_changes(rx: &crossbeam_channel::Receiver<InputEvent>) -> Vec<f32> {
        rx.try_iter()
            .filter_map(|event| match event {
                InputEvent::BackgroundTransparencyChange(transparency) => {
                    Some(transparency.window_opacity)
                }
                _ => None,
            })
            .collect()
    }

    fn config_with_opacity(opacity: f32) -> Config {
        let mut config = Config::default();
        config.ui.background_opacity = opacity;
        config
    }

    #[test]
    fn applying_a_new_background_opacity_sends_it_to_every_pane_of_every_window() {
        let (mut gui, windows) = gui_with_windows(&Config::default(), &[2, 1]);

        gui.apply_config_state(config_with_opacity(0.5), None);

        for (pane, rx) in windows.iter().flatten() {
            assert_eq!(opacity_changes(rx), vec![0.5], "pane {pane:?}");
        }
    }

    #[test]
    fn applying_a_new_background_opacity_reaches_the_in_flight_window_too() {
        let (mut gui, windows) = gui_with_windows(&Config::default(), &[1, 2]);
        let mut in_flight = gui
            .windows
            .remove(&WindowId::for_test(2))
            .expect("window 2 exists");

        gui.apply_config_state(config_with_opacity(0.25), Some(&mut in_flight));

        for (pane, rx) in windows.iter().flatten() {
            assert_eq!(opacity_changes(rx), vec![0.25], "pane {pane:?}");
        }
    }

    #[test]
    fn applying_an_unchanged_background_opacity_sends_nothing() {
        let (mut gui, windows) = gui_with_windows(&config_with_opacity(0.5), &[1]);

        gui.apply_config_state(config_with_opacity(0.5), None);

        for (_, rx) in windows.iter().flatten() {
            assert_eq!(opacity_changes(rx), Vec::<f32>::new());
        }
    }

    /// The whole `BackgroundTransparencyChange` values waiting on `rx`.
    fn transparency_changes(
        rx: &crossbeam_channel::Receiver<InputEvent>,
    ) -> Vec<BackgroundTransparency> {
        rx.try_iter()
            .filter_map(|event| match event {
                InputEvent::BackgroundTransparencyChange(transparency) => Some(*transparency),
                _ => None,
            })
            .collect()
    }

    fn config_with_transparent_colors(entries: &[&str]) -> Config {
        let mut config = Config::default();
        config.ui.transparent_background_colors =
            entries.iter().map(|entry| (*entry).to_owned()).collect();
        config
    }

    #[test]
    fn applying_only_new_transparent_background_colors_sends_them_to_every_pane() {
        let (mut gui, windows) = gui_with_windows(&Config::default(), &[2, 1]);
        let new = config_with_transparent_colors(&["red@0.5", "#00ff00@0.3"]);
        let expected = crate::gui::host_capabilities::background_transparency(&new);
        assert!(
            !expected.configured.is_empty(),
            "setup: the new config configures colours"
        );

        gui.apply_config_state(new, None);

        for (pane, rx) in windows.iter().flatten() {
            assert_eq!(transparency_changes(rx), vec![expected], "pane {pane:?}");
        }
    }

    #[test]
    fn applying_unchanged_transparent_background_colors_sends_nothing() {
        let config = config_with_transparent_colors(&["red@0.5"]);
        let (mut gui, windows) = gui_with_windows(&config, &[1]);

        gui.apply_config_state(config_with_transparent_colors(&["red@0.5"]), None);

        for (_, rx) in windows.iter().flatten() {
            assert_eq!(transparency_changes(rx), Vec::new());
        }
    }

    #[test]
    fn a_window_pushes_its_background_opacity_to_every_pane() {
        let (gui, windows) = gui_with_windows(&Config::default(), &[2]);

        for win in gui.windows.values() {
            win.send_background_transparency(BackgroundTransparency {
                window_opacity: 0.3,
                configured: TransparentBackgroundColors::empty(),
            });
        }

        for (pane, rx) in windows.iter().flatten() {
            assert_eq!(opacity_changes(rx), vec![0.3], "pane {pane:?}");
        }
    }

    // ── Shader hand-off of `apply_config_state` ──────

    /// How many windows have a shader change (compile or clear) queued.
    fn windows_with_a_pending_shader(gui: &crate::gui::FreminalGui) -> usize {
        gui.windows
            .values()
            .filter(|win| {
                win.window_post
                    .lock()
                    .expect("the window post renderer lock is not poisoned")
                    .pending_shader
                    .is_some()
            })
            .count()
    }

    #[test]
    fn applying_a_config_with_no_shader_before_or_after_queues_no_shader_change() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1, 1]);
        assert!(
            gui.config.shader.path.is_none(),
            "setup: no shader configured"
        );

        let mut new = Config::default();
        new.cursor.blink = !new.cursor.blink;
        gui.apply_config_state(new, None);

        assert_eq!(
            windows_with_a_pending_shader(&gui),
            0,
            "nothing to clear: a queued clear would make the next frame recompile the \
             passthrough shader and draw the panes into an FBO that is then destroyed"
        );
    }

    #[test]
    fn applying_a_config_with_no_shader_cancels_a_compile_not_yet_consumed() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        for win in gui.windows.values() {
            win.window_post
                .lock()
                .expect("the window post renderer lock is not poisoned")
                .pending_shader = Some(Some("void main() {}".to_owned()));
        }

        gui.apply_config_state(Config::default(), None);

        assert_eq!(
            windows_with_a_pending_shader(&gui),
            0,
            "the shader the user just removed must not compile"
        );
    }

    // ── Session-only menu bar override across a config commit ──────

    use crate::gui::menu_bar_visibility::{MenuBarSessionOverride, MenuBarVisibility};

    fn config_hiding_menu_bar(hidden: bool) -> Config {
        let mut config = Config::default();
        config.ui.hide_menu_bar = hidden;
        config
    }

    #[test]
    fn a_settings_session_opened_after_a_toggle_saves_the_configured_value() {
        let (mut gui, _panes) = gui_with_windows(&config_hiding_menu_bar(false), &[1]);
        gui.toggle_menu_bar();

        let mut modal = SettingsModal::new(None);
        modal.open(&gui.config, Vec::new());
        assert!(
            !modal.applied_config().ui.hide_menu_bar,
            "the draft, which Apply saves, carries the configured value"
        );

        // An unrelated edit and Apply: the toggled state is not committed.
        let mut applied = modal.applied_config().clone();
        applied.ui.background_opacity = 0.5;
        assert!(!applied.ui.hide_menu_bar);
        gui.apply_config_state(applied, None);

        assert!(!gui.config.ui.hide_menu_bar);
        assert_eq!(
            gui.menu_bar_visibility(),
            MenuBarVisibility::Hidden,
            "an Apply that leaves the configured value alone keeps the override"
        );
    }

    #[test]
    fn a_config_commit_with_a_different_value_clears_the_override() {
        let (mut gui, _panes) = gui_with_windows(&config_hiding_menu_bar(false), &[1]);
        gui.toggle_menu_bar();

        gui.apply_config_state(config_hiding_menu_bar(true), None);

        assert_eq!(gui.menu_bar_override, MenuBarSessionOverride::FollowConfig);
        assert_eq!(gui.menu_bar_visibility(), MenuBarVisibility::Hidden);
    }

    #[test]
    fn a_config_commit_with_the_same_value_keeps_the_override() {
        let (mut gui, _panes) = gui_with_windows(&config_hiding_menu_bar(false), &[1]);
        gui.toggle_menu_bar();

        gui.apply_config_state(config_hiding_menu_bar(false), None);

        assert_eq!(
            gui.menu_bar_override,
            MenuBarSessionOverride::Set(MenuBarVisibility::Hidden)
        );
    }
    // ── Ending a session from inside the owner window's frame ──────

    impl super::PreviewRepaintSink for RecordingSink {
        fn request_repaint_after(&self, _: WindowId, _: std::time::Duration) {}
    }

    /// The theme, cursor and background opacity events waiting on `rx`.
    fn appearance_events(rx: &crossbeam_channel::Receiver<InputEvent>) -> Vec<String> {
        rx.try_iter()
            .filter_map(|event| match event {
                InputEvent::ThemeChange(palette) => Some(format!("theme {}", palette.name)),
                InputEvent::CursorConfigChange(style) => Some(format!("cursor {style:?}")),
                InputEvent::BackgroundTransparencyChange(t) => {
                    Some(format!("opacity {}", t.window_opacity))
                }
                _ => None,
            })
            .collect()
    }

    /// Show each tab of `live` in turn and give the glyphs its one pane was
    /// drawn with.
    fn draw_every_tab(live: &mut Live) -> Vec<Vec<[f32; 4]>> {
        (0..live.win.tabs.tab_count())
            .map(|tab| {
                live.win.tabs.switch_to(tab).expect("the tab exists");
                live.settle();
                live.glyph_quads(live.focused())
            })
            .collect()
    }

    /// Discard is answered inside the owner window's frame, when that window
    /// is out of the map. The window stays if a running command's prompt is
    /// then cancelled, so its revert cannot be skipped.
    #[test]
    fn ending_a_session_reverts_the_window_that_is_out_of_the_map() {
        let (mut gui, panes) = three_looks(ThemeMode::Dark);
        let window_id = WindowId::for_test(1);
        let sink = RecordingSink::default();
        gui.settings_modal.open(&gui.config, Vec::new());
        gui.applied_preview = gui.settings_modal.committed_preview().clone();
        let committed = gui.applied_preview.clone();

        let mut next = shown_everywhere(&committed, "nord");
        next.cursor.shape = CursorShapeConfig::Bar;
        next.background_opacity = 0.5;
        next.ligatures = match committed.ligatures {
            LigatureShaping::Enabled => LigatureShaping::Disabled,
            LigatureShaping::Disabled => LigatureShaping::Enabled,
        };
        gui.apply_visual_preview(&next, PreviewTrigger::Edit, &sink, None);

        let owner = gui.windows.remove(&window_id).expect("the owner window");
        let mut live = Live::over(gui, owner);
        let arrow = arrow();
        let ids: Vec<_> = (live.win.tabs.iter()).map(|tab| tab.active_pane).collect();
        for id in ids {
            live.pane_mut(id).arc_swap.store(Arc::clone(&arrow));
        }
        assert_eq!(
            draw_every_tab(&mut live),
            vec![drawn_alone(next.ligatures); 3],
            "setup: the preview is drawn"
        );
        for rx in &panes {
            drop(appearance_events(rx));
        }

        live.gui.discard_settings_from(&mut live.win, &sink);
        assert_eq!(live.win.follow_up, FollowUpFrame::Needed);

        let cursor = format!(
            "cursor {:?}",
            freminal_common::cursor::CursorVisualStyle::from_config(
                &live.gui.config.cursor.shape,
                live.gui.config.cursor.blink,
            )
        );
        let expected = ["Dracula", "Catppuccin Mocha", "Dracula"].map(|theme| {
            vec![
                format!("theme {theme}"),
                "opacity 1".to_owned(),
                cursor.clone(),
            ]
        });
        let seen: Vec<_> = panes.iter().map(appearance_events).collect();
        assert_eq!(seen, expected);
        assert_eq!(
            draw_every_tab(&mut live),
            vec![drawn_alone(committed.ligatures); 3]
        );
    }

    mod ligatures;
    use ligatures::{arrow, drawn_alone};

    // ── The pane title bar preview ──────

    #[test]
    fn previewing_the_pane_title_bar_writes_the_config_and_ending_the_session_reverts_it() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1, 1]);
        let both = [WindowId::for_test(1), WindowId::for_test(2)];
        gui.settings_modal.open(&gui.config, Vec::new());
        gui.applied_preview = gui.settings_modal.committed_preview().clone();
        let next = VisualPreview {
            pane_title_bar: PaneTitleBar::Never,
            ..gui.applied_preview.clone()
        };

        let sink = RecordingSink::default();
        gui.apply_visual_preview(&next, PreviewTrigger::Edit, &sink, None);

        assert_eq!(gui.config.tabs.pane_title_bar, PaneTitleBar::Never);
        let mut repainted = sink.requests();
        repainted.sort_by_key(|id| both.iter().position(|other| other == id));
        assert_eq!(repainted, both);

        let sink = RecordingSink::default();
        gui.end_settings_session(&sink, None);

        assert_eq!(gui.config.tabs.pane_title_bar, PaneTitleBar::Split);
        let mut repainted = sink.requests();
        repainted.sort_by_key(|id| both.iter().position(|other| other == id));
        assert_eq!(repainted, both);
    }

    // ── An OS light/dark change during a theme preview ──────

    /// The window of an `auto` config whose OS preference is dark, previewing
    /// Nord, with a pane without a preset and one whose preset sets both
    /// themes. The events of the preview are drained.
    fn previewing_on_a_dark_desktop() -> (
        crate::gui::FreminalGui,
        egui::Context,
        Vec<crossbeam_channel::Receiver<InputEvent>>,
    ) {
        let config = preset_config(ThemeMode::Auto, &both_and_dark_only());
        let (mut gui, mut windows) = gui_with_windows(&config, &[2]);
        let panes = windows.remove(0);
        let window_id = WindowId::for_test(1);
        give_preset(&mut gui, window_id, panes[1].0, "both");
        gui.settings_modal.open(&gui.config, Vec::new());
        gui.applied_preview = gui.settings_modal.committed_preview().clone();
        let mut win = gui.windows.remove(&window_id).expect("the window");
        win.os_color_scheme = ColorScheme::Dark;
        gui.windows.insert(window_id, win);

        let next = shown_everywhere(&gui.applied_preview, "nord");
        gui.apply_visual_preview(&next, PreviewTrigger::Edit, &RecordingSink::default(), None);
        let ctx = egui::Context::default();
        let _ = chrome_frame(&mut gui, &ctx, None);
        let panes: Vec<_> = panes.into_iter().map(|(_, rx)| rx).collect();
        drop(seen(&panes));
        (gui, ctx, panes)
    }

    /// The chrome steps of one frame of the window, which first sees the OS
    /// preference `change`, if there is one. Returns the colour beneath the
    /// panes.
    fn chrome_frame(
        gui: &mut crate::gui::FreminalGui,
        ctx: &egui::Context,
        change: Option<ColorScheme>,
    ) -> (u8, u8, u8) {
        let window_id = WindowId::for_test(1);
        let mut win = gui.windows.remove(&window_id).expect("the window");
        if let Some(scheme) = change {
            gui.follow_os_scheme_in_frame(&mut win, scheme);
        }
        let frame = gui.style_window_chrome(ctx, &mut win);
        gui.windows.insert(window_id, win);
        frame.window_fill.color
    }

    /// The chrome, and the fill beneath the panes, are those of `theme`.
    fn assert_chrome_is(
        gui: &crate::gui::FreminalGui,
        ctx: &egui::Context,
        fill: (u8, u8, u8),
        theme: &themes::ThemePalette,
    ) {
        assert_eq!(fill, theme.background, "the fill beneath the panes");
        let expected = crate::gui::chrome_style::build_visuals(
            &gui.gui_theme,
            theme,
            gui.config.ui.background_opacity,
        );
        assert!(
            ctx.global_style().visuals == expected,
            "the chrome is not drawn in {}",
            theme.name
        );
    }

    #[test]
    fn an_os_change_during_a_preview_keeps_the_previewed_theme() {
        let (mut gui, ctx, panes) = previewing_on_a_dark_desktop();

        let fill = chrome_frame(&mut gui, &ctx, Some(ColorScheme::Light));

        assert_chrome_is(&gui, &ctx, fill, &themes::NORD);
        assert_eq!(
            seen(&panes),
            [
                ["theme Nord", "scheme Light"],
                ["theme Solarized Light", "scheme Light"],
            ]
        );
        assert_eq!(
            gui.windows[&WindowId::for_test(1)].follow_up,
            FollowUpFrame::Needed
        );
    }

    #[test]
    fn applying_after_an_os_change_shows_the_applied_theme() {
        let (mut gui, ctx, panes) = previewing_on_a_dark_desktop();
        let _ = chrome_frame(&mut gui, &ctx, Some(ColorScheme::Light));
        drop(seen(&panes));

        let mut applied = gui.config.clone();
        applied.theme.mode = ThemeMode::Dark;
        applied.theme.dark_name = "nord".to_owned();
        gui.apply_config_state(applied, None);
        let fill = chrome_frame(&mut gui, &ctx, None);

        assert_chrome_is(&gui, &ctx, fill, &themes::NORD);
        assert_eq!(
            seen(&panes),
            [
                ["theme Nord", "scheme Dark"],
                ["theme Dracula", "scheme Dark"],
            ]
        );
    }

    #[test]
    fn cancelling_after_an_os_change_shows_the_theme_of_the_new_scheme() {
        let (mut gui, ctx, panes) = previewing_on_a_dark_desktop();
        let _ = chrome_frame(&mut gui, &ctx, Some(ColorScheme::Light));
        drop(seen(&panes));

        gui.end_settings_session(&RecordingSink::default(), None);
        let fill = chrome_frame(&mut gui, &ctx, None);

        assert_chrome_is(&gui, &ctx, fill, &themes::CATPPUCCIN_LATTE);
        assert_eq!(
            seen(&panes),
            [["theme Catppuccin Latte"], ["theme Solarized Light"]]
        );
    }

    #[test]
    fn an_os_change_without_a_preview_restyles_in_the_same_frame() {
        let (mut gui, ctx, panes) = previewing_on_a_dark_desktop();
        gui.end_settings_session(&RecordingSink::default(), None);
        let _ = chrome_frame(&mut gui, &ctx, None);
        drop(seen(&panes));

        let fill = chrome_frame(&mut gui, &ctx, Some(ColorScheme::Light));

        assert_chrome_is(&gui, &ctx, fill, &themes::CATPPUCCIN_LATTE);
        assert_eq!(
            seen(&panes),
            [
                ["theme Catppuccin Latte", "scheme Light"],
                ["theme Solarized Light", "scheme Light"],
            ]
        );
        assert_eq!(
            gui.windows[&WindowId::for_test(1)].follow_up,
            FollowUpFrame::Needed
        );
    }

    // ── How often a theme can change ─────────────────────────────────

    /// The most theme changes one second may hold.
    const MOST_PER_SECOND: usize = 5;

    /// What a theme looks like, so that a change of name alone is none.
    type Look = ((u8, u8, u8), (u8, u8, u8), [(u8, u8, u8); 16]);

    fn look(theme: &themes::ThemePalette) -> Look {
        (theme.background, theme.foreground, theme.ansi)
    }

    /// When each pane was given a theme that looked unlike its last.
    #[derive(Default)]
    struct Changes {
        last: Vec<Option<Look>>,
        at: Vec<Vec<f64>>,
    }

    impl Changes {
        /// Take what the panes were sent. `count` is false for changes that
        /// are the user's own, which are followed but not counted.
        fn take(&mut self, session: &ThemeSession, count: Count) {
            self.last.resize(session.panes.len(), None);
            self.at.resize(session.panes.len(), Vec::new());
            for ((pane, last), at) in session.panes.iter().zip(&mut self.last).zip(&mut self.at) {
                for event in pane.try_iter() {
                    let InputEvent::ThemeChange(theme) = event else {
                        continue;
                    };
                    let seen = Some(look(&theme));
                    if *last != seen {
                        *last = seen;
                        if count == Count::Yes {
                            at.push(session.now());
                        }
                    }
                }
            }
        }

        /// The most changes any pane saw within less than a second.
        fn worst(&self) -> usize {
            self.at
                .iter()
                .flat_map(|at| {
                    at.iter().enumerate().map(|(n, &first)| {
                        at[n..]
                            .iter()
                            .take_while(|&&t| t - first < 0.999_999)
                            .count()
                    })
                })
                .max()
                .unwrap_or(0)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Count {
        Yes,
        No,
    }

    /// A session on a custom theme `mine`, not in use, in `mode`.
    fn flash_session(mode: ThemeMode) -> ThemeSession {
        let mut config = preset_config(mode, &[]);
        config.custom_themes.set("mine".to_owned(), grey_theme(200));
        config.theme.dark_name = "nord".to_owned();
        ThemeSession::open_with(&config)
    }

    /// Draw a frame and take what it sent. A change that leaves the same
    /// theme pointed at is an edit of that theme, and is not counted.
    fn counted_frame(
        session: &mut ThemeSession,
        changes: &mut Changes,
        wait: f64,
        events: Vec<egui::Event>,
    ) {
        let pointed = |session: &ThemeSession| {
            session
                .gui
                .settings_modal
                .theme_pointed()
                .map(str::to_owned)
        };
        let before = pointed(session);
        session.frame_after(wait, events);
        let edited = before.is_some() && before == pointed(session);
        let count = if edited { Count::No } else { Count::Yes };
        changes.take(session, count);
    }

    /// Do `again` 8 times, `gap` seconds apart, moving the pointer by a pixel
    /// after each, and return the worst second.
    fn held_with_jitter(
        session: &mut ThemeSession,
        gap: f64,
        rest: egui::Pos2,
        again: &egui::Event,
    ) -> usize {
        let mut changes = Changes::default();
        changes.take(session, Count::No);
        for n in 0..8 {
            counted_frame(session, &mut changes, 0.001, vec![again.clone()]);
            let off = if n % 2 == 0 { 1.0 } else { 0.0 };
            let moved = egui::Event::PointerMoved(rest + egui::vec2(off, 0.0));
            for (wait, events) in [(0.001, Vec::new()), (0.005, vec![moved])] {
                counted_frame(session, &mut changes, wait, events);
            }
            let end = session.clock + gap - 0.007;
            for _ in 0..100 {
                let left = end - session.clock;
                if left <= 0.000_001 {
                    break;
                }
                counted_frame(session, &mut changes, left.min(0.025), Vec::new());
            }
        }
        changes.worst()
    }

    /// Focus `focus`, rest the pointer on `row`, and repeat `again` while the
    /// pointer trembles: the preview starts again after each repeat ends it.
    fn trembling_over(focus: &str, row: &str, again: &egui::Event) {
        // Past what a preview waits to settle, and just past 400 ms.
        for gap in [0.25, 0.45] {
            let mut session = flash_session(ThemeMode::Dark);
            session.request(egui::accesskit::Action::Focus, focus);
            let rest = session.node(row).1;
            session.hover(rest);

            let worst = held_with_jitter(&mut session, gap, rest, again);

            assert!(worst <= MOST_PER_SECOND, "every {gap}: {worst} in a second");
            assert!(worst >= 2, "every {gap}: nothing was previewed");
        }
    }

    #[test]
    fn a_held_apply_and_a_trembling_pointer_stay_under_the_flash_limit() {
        trembling_over("Apply", "Dracula, dark theme", &repeated(egui::Key::Enter));
    }

    #[test]
    fn a_held_choice_and_a_trembling_pointer_stay_under_the_flash_limit() {
        trembling_over(
            "Catppuccin Latte, dark theme",
            "Dracula, dark theme",
            &repeated(egui::Key::Enter),
        );
    }

    #[test]
    fn typing_a_name_and_a_trembling_pointer_stay_under_the_flash_limit() {
        trembling_over(
            "Theme name",
            "mine (custom), dark theme",
            &egui::Event::Text("x".to_owned()),
        );
    }

    #[test]
    fn a_held_move_at_the_end_and_a_trembling_pointer_stay_under_the_flash_limit() {
        // Each is left long enough to settle, so the two take turns.
        for gap in [0.25, 0.45] {
            let mut session = flash_session(ThemeMode::Dark);
            session.request(egui::accesskit::Action::Focus, "mine (custom), light theme");
            let rest = session.node("Dracula, dark theme").1;
            session.hover(rest);
            let mut changes = Changes::default();
            changes.take(&session, Count::No);

            for n in 0..8 {
                let off = if n % 2 == 0 { 1.0 } else { 0.0 };
                let moved = egui::Event::PointerMoved(rest + egui::vec2(off, 0.0));
                for event in [repeated(egui::Key::ArrowDown), moved] {
                    counted_frame(&mut session, &mut changes, 0.001, vec![event]);
                    for _ in 0..10 {
                        counted_frame(&mut session, &mut changes, gap / 10.0, Vec::new());
                    }
                }
            }

            let worst = changes.worst();
            assert!(worst <= MOST_PER_SECOND, "every {gap}: {worst} in a second");
            assert!(worst >= 2, "every {gap}: nothing was previewed");
        }
    }

    #[test]
    fn closing_and_reopening_settings_stays_under_the_flash_limit() {
        let mut session = flash_session(ThemeMode::Dark);
        let mut changes = Changes::default();
        changes.take(&session, Count::No);
        for _ in 0..12 {
            session.reopen(0.0);
            changes.take(&session, Count::Yes);
            let row = session.node("Dracula, dark theme").1;
            // Point at a row and wait for it to be previewed.
            for events in [row - egui::vec2(1.0, 0.0), row].map(egui::Event::PointerMoved) {
                counted_frame(&mut session, &mut changes, 0.001, vec![events]);
            }
            for _ in 0..30 {
                counted_frame(&mut session, &mut changes, 0.025, Vec::new());
                if session.gui.settings_modal.theme_pointed().is_some() {
                    break;
                }
            }
            assert_eq!(session.gui.settings_modal.theme_pointed(), Some("dracula"));
            assert!(session.gui.settings_modal.request_close());
            session.end_if_closed();
            changes.take(&session, Count::Yes);
        }

        let worst = changes.worst();

        assert!(worst <= MOST_PER_SECOND, "{worst} in a second");
    }

    /// A repeatable sequence of numbers (xorshift).
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            let n = u64::try_from(n).expect("a small number");
            usize::try_from(self.0 % n).expect("below a small number")
        }

        fn of<T: Copy>(&mut self, from: &[T]) -> T {
            from[self.below(from.len())]
        }
    }

    /// Every kind of input the Theme tab takes, at random, in a window short
    /// enough to scroll.
    struct Monkey {
        session: ThemeSession,
        random: Random,
        /// Where the pointer is.
        pointer: egui::Pos2,
        /// The key being held.
        key: egui::Key,
        os: ColorScheme,
        os_ctx: egui::Context,
        changes: Changes,
        pace: Pace,
    }

    /// How fast the user of a [`Monkey`] is.
    #[derive(Clone, Copy)]
    enum Pace {
        Easy,
        /// Frames close together, and Settings closed and opened often.
        Hurried,
    }

    /// Whether a control of this name is a row of the theme lists.
    fn is_row(label: &str) -> bool {
        label.ends_with(" theme") && label.contains(", ")
    }

    /// A control of a [`ThemeSession`], and where it is.
    type Control = (egui::accesskit::NodeId, egui::Pos2);

    impl Monkey {
        fn new(seed: u64) -> Self {
            let mode = [ThemeMode::Dark, ThemeMode::Light, ThemeMode::Auto]
                [usize::try_from(seed % 3).expect("below three")];
            let mut session = flash_session(mode);
            let mut changes = Changes::default();
            changes.take(&session, Count::No);
            session.height = 600.0;
            session.frame_after(0.1, Vec::new());
            Self {
                session,
                random: Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
                pointer: egui::pos2(300.0, 300.0),
                key: egui::Key::Enter,
                os: ColorScheme::Dark,
                os_ctx: egui::Context::default(),
                changes,
                pace: if seed % 2 == 0 {
                    Pace::Easy
                } else {
                    Pace::Hurried
                },
            }
        }

        /// What the draft chooses, and looks like without anything pointed at.
        /// A step that changes it is the user's own choice or edit, and what
        /// it sends is not counted.
        fn drafted(&self) -> (ThemeMode, [String; 2], [Look; 2]) {
            let modal = &self.session.gui.settings_modal;
            let looks = [ColorScheme::Light, ColorScheme::Dark]
                .map(|scheme| look(&modal.draft_active_theme(scheme)));
            let theme = &modal.applied_config().theme;
            let names = [theme.effective_dark_name(), &theme.light_name].map(str::to_owned);
            (theme.mode, names, looks)
        }

        fn pointed(&self) -> Option<String> {
            let modal = &self.session.gui.settings_modal;
            modal.theme_pointed().map(str::to_owned)
        }

        /// The controls on screen whose name `wanted` takes, from the top.
        /// The tree's own order differs between toolchains.
        fn on_screen(&self, wanted: impl Fn(&str) -> bool) -> Vec<Control> {
            let mut found: Vec<Control> = self
                .session
                .tree
                .nodes
                .iter()
                .filter(|(_, node)| node.label().is_some_and(&wanted))
                .filter_map(|&(id, _)| Some((id, self.session.place(id)?)))
                .filter(|(_, at)| (0.0..self.session.height).contains(&at.y))
                .collect();
            found.sort_by(|(_, a), (_, b)| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
            found
        }

        /// One of them, at random.
        fn some_control(&mut self, wanted: impl Fn(&str) -> bool) -> Option<Control> {
            let found = self.on_screen(wanted);
            (!found.is_empty()).then(|| found[self.random.below(found.len())])
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let wait = match self.pace {
                Pace::Easy => self
                    .random
                    .of(&[0.008, 0.016, 0.05, 0.1, 0.19, 0.21, 0.25, 0.3, 0.5]),
                Pace::Hurried => self.random.of(&[0.001, 0.008, 0.016, 0.05, 0.21]),
            };
            let before = self.drafted();
            let pointed = self.pointed();
            self.session.frame_after(wait, events);
            // The same theme pointed at before and after is an edit of it,
            // unless the window has closed, which reverts the preview.
            let open = self.session.gui.settings_modal.is_open;
            let edited = open && pointed.is_some() && pointed == self.pointed();
            let count = if edited || before != self.drafted() {
                Count::No
            } else {
                Count::Yes
            };
            self.changes.take(&self.session, count);
            self.end_if_closed();
        }

        fn end_if_closed(&mut self) {
            self.session.end_if_closed();
            self.changes.take(&self.session, Count::Yes);
        }

        fn reopen(&mut self) {
            let away = self.random.of(&[0.0, 0.008, 0.05, 0.3, 0.6, 2.0]);
            self.session.reopen(away);
            self.changes.take(&self.session, Count::Yes);
            // Often the user goes straight back to a theme.
            if self.random.below(2) == 0
                && let Some((_, at)) = self.some_control(is_row)
            {
                self.move_to(at);
                self.move_to(at + egui::vec2(1.0, 0.0));
            }
        }

        /// The terminal window that owns Settings closes, discarding what was
        /// not applied.
        fn discard_from_owner(&mut self) {
            let window_id = WindowId::for_test(1);
            let gui = &mut self.session.gui;
            let mut win = gui.windows.remove(&window_id).expect("the window");
            gui.settings_modal.is_open = false;
            gui.discard_settings_from(&mut win, &RecordingSink::default());
            gui.windows.insert(window_id, win);
            self.changes.take(&self.session, Count::Yes);
        }

        /// Close the window one of the ways a user can.
        fn close(&mut self) {
            use egui::accesskit::Action::Click;
            match self.random.below(5) {
                0 => self.click("OK", Click),
                1 => self.click("Cancel", Click),
                // The window's own close button.
                2 => {
                    let _ = self.session.gui.settings_modal.request_close();
                    self.frame(Vec::new());
                }
                // The owning window closes, with nothing to ask about.
                3 => {
                    self.session.gui.settings_modal.is_open = false;
                    self.end_if_closed();
                }
                _ => self.discard_from_owner(),
            }
        }

        fn move_to(&mut self, at: egui::Pos2) {
            self.pointer = at;
            self.frame(vec![egui::Event::PointerMoved(at)]);
        }

        /// Ask `action` of a control called `label`, if one is on screen:
        /// any one of them, as there are two called Cancel while the prompt
        /// is up.
        fn click(&mut self, label: &str, action: egui::accesskit::Action) {
            if let Some((id, _)) = self.some_control(|found| found == label) {
                self.request(id, action);
            }
        }

        fn request(&mut self, id: egui::accesskit::NodeId, action: egui::accesskit::Action) {
            let request = egui::accesskit::ActionRequest {
                action,
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: id,
                data: None,
            };
            self.frame(vec![egui::Event::AccessKitActionRequest(request)]);
        }

        fn wheel(&mut self) {
            let unit = self
                .random
                .of(&[egui::MouseWheelUnit::Line, egui::MouseWheelUnit::Point]);
            let step = if unit == egui::MouseWheelUnit::Line {
                self.random.of(&[-3.0, -1.0, 1.0, 3.0])
            } else {
                self.random.of(&[-90.0, -20.0, -4.0, 4.0, 20.0, 90.0])
            };
            let phase = self.random.of(&[
                egui::TouchPhase::Start,
                egui::TouchPhase::Move,
                egui::TouchPhase::Move,
                egui::TouchPhase::End,
            ]);
            self.frame(vec![egui::Event::MouseWheel {
                unit,
                delta: egui::vec2(0.0, step),
                phase,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            }]);
        }

        /// Type into whatever box has the focus, or undo there.
        fn type_in_a_box(&mut self) {
            let key = self.random.of(&[egui::Key::Backspace, egui::Key::Z]);
            let modifiers = if key == egui::Key::Z {
                egui::Modifiers::COMMAND
            } else {
                egui::Modifiers::NONE
            };
            let event = if self.random.below(2) == 0 {
                egui::Event::Text("x".to_owned())
            } else {
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }
            };
            self.frame(vec![event]);
        }

        /// Reload Config, as the app and Settings take it.
        fn reload(&mut self) {
            let config = self.session.gui.config.clone();
            let before = self.drafted();
            self.session.gui.apply_config_state(config, None);
            self.session
                .gui
                .settings_modal
                .sync_from_config(&self.session.gui.config);
            let count = if before == self.drafted() {
                Count::Yes
            } else {
                Count::No
            };
            self.changes.take(&self.session, count);
        }

        fn change_os_scheme(&mut self) {
            self.os = match self.os {
                ColorScheme::Dark => ColorScheme::Light,
                ColorScheme::Light => ColorScheme::Dark,
            };
            let window_id = WindowId::for_test(1);
            let gui = &mut self.session.gui;
            let mut win = gui.windows.remove(&window_id).expect("the window");
            gui.follow_os_scheme_in_frame(&mut win, self.os);
            let _ = gui.style_window_chrome(&self.os_ctx, &mut win);
            gui.windows.insert(window_id, win);
            // The system's own change.
            self.changes.take(&self.session, Count::No);
        }

        fn step(&mut self) {
            use egui::accesskit::Action::{Click, Focus};
            if !self.session.gui.settings_modal.is_open {
                self.reopen();
                return;
            }
            if matches!(self.pace, Pace::Hurried) && self.random.below(8) == 0 {
                self.close();
                return;
            }
            match self.random.below(21) {
                // A pointer that trembles.
                0 | 1 => {
                    let off = self.random.of(&[-1.0, 1.0]);
                    self.move_to(self.pointer + egui::vec2(off, 0.0));
                }
                2 => {
                    if let Some((_, at)) = self.some_control(is_row) {
                        self.move_to(at);
                    }
                }
                3 => self.move_to(egui::pos2(880.0, 20.0)),
                4 => self.wheel(),
                // A key held for a while.
                5..=7 => self.frame(vec![repeated(self.key)]),
                8 => {
                    self.key = self.random.of(&[
                        egui::Key::Enter,
                        egui::Key::Space,
                        egui::Key::ArrowUp,
                        egui::Key::ArrowDown,
                        egui::Key::ArrowLeft,
                        egui::Key::ArrowRight,
                        egui::Key::Tab,
                        egui::Key::Home,
                        egui::Key::End,
                        egui::Key::Escape,
                        egui::Key::PageUp,
                        egui::Key::PageDown,
                    ]);
                }
                // Assistive technology moves the focus: to a row, or a button,
                // box, mode or tab.
                9 => {
                    let rows = self.random.below(2) == 0;
                    if let Some((id, _)) = self.some_control(|label| {
                        if rows {
                            is_row(label)
                        } else {
                            [
                                "Apply",
                                "OK",
                                "Cancel",
                                "Reset to Defaults",
                                "Theme name",
                                "Theme",
                                "Font",
                                "Dark",
                                "Light",
                                "Auto (follow OS)",
                            ]
                            .contains(&label)
                        }
                    }) {
                        self.request(id, Focus);
                    }
                }
                10 => self.type_in_a_box(),
                11 => self.click("Apply", Click),
                12 => self.reload(),
                13 => {
                    let label = self.random.of(&[
                        "Dark",
                        "Light",
                        "Auto (follow OS)",
                        "Copy the dark theme",
                        "Delete",
                    ]);
                    self.click(label, Click);
                }
                14 => self.change_os_scheme(),
                15 => self.close(),
                // What the prompt to close offers, while it is up.
                16 => {
                    let label = self.random.of(&["Save", "Discard", "Cancel"]);
                    if let Some(id) = prompt_button(&self.session.tree, label) {
                        self.request(id, Click);
                    }
                }
                // Another tab, and back.
                17 => {
                    let label = self.random.of(&["Font", "Cursor", "UI", "Keybindings"]);
                    self.click(label, Click);
                }
                18 => self.click("Theme", Click),
                19 => self.click("Reset to Defaults", Click),
                _ => self.frame(Vec::new()),
            }
        }
    }

    /// Deliberate changes of theme are the user's own and are not counted: a
    /// step that changes what the draft chooses or looks like (a choice, a
    /// mode, an edit, a copy or a delete), an edit of the theme pointed at, and
    /// the operating system changing its scheme. Everything else a pane is sent
    /// comes from a preview starting, moving or ending. Choosing the theme
    /// already chosen changes nothing, so what it sends is counted.
    ///
    /// `seed` picks the mode by its remainder by three, and the pace by whether
    /// it is even.
    fn random_input_stays_under_the_flash_limit(seed: u64) {
        let mut monkey = Monkey::new(seed);
        for _ in 0..250 {
            monkey.step();
        }

        let worst = monkey.changes.worst();

        assert!(worst <= MOST_PER_SECOND, "seed {seed}: {worst} in a second");
    }

    #[test]
    fn no_input_of_a_hurried_user_in_light_mode_passes_the_flash_limit() {
        random_input_stays_under_the_flash_limit(1);
    }

    #[test]
    fn no_input_of_an_easy_user_in_auto_mode_passes_the_flash_limit() {
        random_input_stays_under_the_flash_limit(2);
    }

    #[test]
    fn no_input_of_a_hurried_user_in_dark_mode_passes_the_flash_limit() {
        random_input_stays_under_the_flash_limit(3);
    }
}

#[cfg(test)]
mod delete_layout_tests {
    use freminal_common::config::Config;

    use crate::gui::test_support::gui_with_layout_library;

    #[test]
    fn deleting_a_layout_rediscovers_the_injected_library() {
        let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[]);
        let keep = dir.path().join("keep.toml");
        let gone = dir.path().join("gone.toml");
        std::fs::write(&keep, "[layout]\nname = \"Keep\"\n").expect("write keep");
        std::fs::write(&gone, "[layout]\nname = \"Gone\"\n").expect("write gone");

        gui.delete_layout(&gone);

        assert!(!gone.exists());
        let names: Vec<&str> = gui
            .discovered_layouts
            .iter()
            .map(|l| l.name.as_str())
            .collect();
        assert_eq!(names, ["Keep"]);
        assert_eq!(gui.settings_modal.discovered_layouts.len(), 1);
    }
}

/// The Settings window's own chrome fonts.
#[cfg(test)]
mod settings_font_tests {
    #[cfg(unix)]
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use egui::accesskit::{Action, ActionRequest, NodeId, Role, TreeId, TreeUpdate};
    use freminal_common::config::Config;
    use freminal_common::gui_theme::StyleProfile;

    use crate::gui::FreminalGui;
    use crate::gui::chrome_style::apply_chrome_spacing;
    use crate::gui::fonts::{ChromeFonts, SettingsFonts, loaded_user_font};
    use crate::gui::settings::{SettingsAction, SettingsModal};
    use crate::gui::test_support::{RecordingSink, gui_with_windows};
    #[cfg(unix)]
    use crate::gui::visual_preview::{PreviewTrigger, VisualPreview};

    /// The text of the sample on the Font tab.
    const SAMPLE: &str = "The quick brown fox";

    /// A face that is neither the bundled terminal one nor egui's own, so that
    /// drawing in it changes the width of the sample.
    const DRAFTED_FACE: &[u8] = include_bytes!("../../../res/IBMPlexSans-Regular.ttf");

    /// A Settings window open on the Font tab, its chrome fonts registered,
    /// with one drafted family on offer.
    struct Session {
        gui: FreminalGui,
        ctx: egui::Context,
        clock: f64,
        tree: Option<TreeUpdate>,
        family: String,
        _dir: tempfile::TempDir,
    }

    impl Session {
        fn open() -> Self {
            let dir = freminal_common::test_temp::tempdir().expect("temp dir");
            let path = dir.path().join("Chosen.ttf");
            std::fs::write(&path, DRAFTED_FACE).expect("write temp font");
            let family = path.to_str().expect("utf-8 temp path").to_owned();

            let config = Config::default();
            let (mut gui, _) = gui_with_windows(&config, &[1]);
            gui.settings_modal = SettingsModal::new(Some(dir.path().join("config.toml")));
            gui.settings_modal.open(&config, vec![family.clone()]);
            gui.applied_preview = gui.settings_modal.committed_preview().clone();

            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            gui.settings_fonts = Some(SettingsFonts::new(ChromeFonts::without_system_fonts(
                &ctx, None,
            )));

            let mut session = Self {
                gui,
                ctx,
                clock: 0.0,
                tree: None,
                family,
                _dir: dir,
            };
            session.settle(Instant::now());
            session
        }

        /// One frame as the app runs it: draw, carry out the action, then
        /// finish the frame as of `now`.
        fn frame(
            &mut self,
            events: Vec<egui::Event>,
            now: Instant,
        ) -> Vec<egui::epaint::ClippedShape> {
            self.clock += 0.5;
            let input = egui::RawInput {
                time: Some(self.clock),
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 2000.0),
                )),
                ..Default::default()
            };
            let gui = &mut self.gui;
            let mut output = self.ctx.run_ui(input, |ui| {
                let action = gui.settings_modal.show_standalone(ui.ctx());
                match &action {
                    SettingsAction::Preview(next, trigger) => {
                        gui.apply_visual_preview(next, *trigger, &RecordingSink::default(), None);
                    }
                    SettingsAction::None => {}
                    other => panic!("unexpected action {other:?}"),
                }
                gui.finish_settings_frame(ui.ctx(), &RecordingSink::default(), now);
            });
            let tree = output.platform_output.accesskit_update.take();
            let shapes = std::mem::take(&mut output.shapes);
            output.drop_without_applying_deltas();
            if tree.is_some() {
                self.tree = tree;
            }
            shapes
        }

        /// Draw until egui asks for no more frames of its own, each frame
        /// finishing as of `now`, and give what the last one painted.
        fn settle(&mut self, now: Instant) -> Vec<egui::epaint::ClippedShape> {
            for _ in 0..20 {
                let shapes = self.frame(Vec::new(), now);
                if !self.ctx.has_requested_repaint() {
                    return shapes;
                }
            }
            panic!("the Settings window never stopped asking for frames");
        }

        /// The one node `matches` accepts.
        fn node(&self, matches: impl Fn(&egui::accesskit::Node) -> bool) -> NodeId {
            let tree = self.tree.as_ref().expect("an accessibility tree");
            let found: Vec<NodeId> = tree
                .nodes
                .iter()
                .filter_map(|(id, node)| matches(node).then_some(*id))
                .collect();
            assert_eq!(found.len(), 1, "one matching control");
            found[0]
        }

        fn click(&mut self, target_node: NodeId, now: Instant) {
            let request = ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            };
            self.frame(vec![egui::Event::AccessKitActionRequest(request)], now);
        }

        /// Pick the family whose entry ends with `entry` from the drop-down,
        /// in frames that finish before the edit can settle.
        fn draft_family(&mut self, entry: &str) {
            let before = Instant::now();
            let is_entry = |node: &egui::accesskit::Node| {
                node.role() != Role::ComboBox
                    && node.label().is_some_and(|label| label.ends_with(entry))
            };
            // An accessibility click picks an entry without closing the
            // drop-down, so it may still be open.
            let open = self
                .tree
                .as_ref()
                .is_some_and(|tree| tree.nodes.iter().any(|(_, node)| is_entry(node)));
            if !open {
                let combo = self.node(|node| node.role() == Role::ComboBox);
                self.click(combo, before);
                self.frame(Vec::new(), before);
            }
            let entry = self.node(is_entry);
            self.click(entry, before);
        }

        /// The first frame to finish after the debounce interval.
        fn finish_after_the_debounce(&mut self) {
            self.frame(Vec::new(), Instant::now() + Duration::from_secs(1));
        }
    }

    /// The galley of the painted text starting with `start`.
    fn galley(shapes: &[egui::epaint::ClippedShape], start: &str) -> std::sync::Arc<egui::Galley> {
        fn find(shape: &egui::Shape, start: &str) -> Option<std::sync::Arc<egui::Galley>> {
            match shape {
                egui::Shape::Text(text) if text.galley.text().starts_with(start) => {
                    Some(text.galley.clone())
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, start)),
                _ => None,
            }
        }
        shapes
            .iter()
            .find_map(|clipped| find(&clipped.shape, start))
            .unwrap_or_else(|| panic!("no painted text starts with {start:?}"))
    }

    fn family_of(galley: &egui::Galley) -> &egui::FontFamily {
        &galley.job.sections[0].format.font_id.family
    }

    fn definitions(ctx: &egui::Context) -> egui::FontDefinitions {
        ctx.fonts(|fonts| fonts.definitions().clone())
    }

    /// Whether the user font egui holds is the drafted file.
    fn draws_the_drafted_face(ctx: &egui::Context) -> bool {
        loaded_user_font(ctx).is_some_and(|data| data.font.as_ref().as_ref() == DRAFTED_FACE)
    }

    #[test]
    fn the_settings_window_fonts_read_no_host_fonts_in_a_test() {
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);

        gui.register_settings_fonts(&egui::Context::default());

        assert_eq!(
            gui.settings_fonts.as_ref().map(SettingsFonts::font_source),
            Some(crate::gui::fonts::FontSource::Test)
        );
    }

    #[test]
    fn a_new_settings_window_draws_its_text_in_the_chrome_faces() {
        for (profile, expected) in [
            (StyleProfile::Modern, egui::FontFamily::Proportional),
            (StyleProfile::Retro, egui::FontFamily::Monospace),
        ] {
            let config = Config::default();
            let (mut gui, _) = gui_with_windows(&config, &[1]);
            gui.gui_theme = profile.defaults();
            gui.settings_modal.open(&config, Vec::new());
            let ctx = egui::Context::default();

            gui.register_settings_fonts(&ctx);
            ctx.global_style_mut(|style| apply_chrome_spacing(style, &gui.gui_theme));
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let _ = gui.settings_modal.show_standalone(ui.ctx());
            });
            let shapes = std::mem::take(&mut output.shapes);
            output.drop_without_applying_deltas();

            assert_eq!(
                definitions(&ctx).families[&egui::FontFamily::Proportional][0],
                "freminal-chrome-regular",
                "{profile:?}"
            );
            assert_eq!(
                ctx.global_style().text_styles[&egui::TextStyle::Button].family,
                expected,
                "{profile:?}"
            );
            assert_eq!(
                family_of(&galley(&shapes, "Apply")),
                &expected,
                "{profile:?}"
            );
        }
    }

    #[test]
    fn a_drafted_family_reaches_the_settings_window_once_the_edit_settles() {
        let mut session = Session::open();
        let before = definitions(&session.ctx);
        let default_width = galley(&session.settle(Instant::now()), SAMPLE).size().x;
        let family = session.family.clone();

        // Frames that finish as of a time before the edit cannot settle it,
        // however long they take to draw.
        let unsettled = Instant::now();
        session.draft_family(&family);
        session.settle(unsettled);
        assert_eq!(session.gui.config.font.family, None, "not settled yet");
        assert_eq!(definitions(&session.ctx), before);

        session.finish_after_the_debounce();
        assert_eq!(session.gui.config.font.family.as_ref(), Some(&family));
        assert!(
            session.ctx.has_requested_repaint(),
            "nothing else wakes the Settings window to draw the new face"
        );

        let drawn = session.frame(Vec::new(), Instant::now());
        let sample = galley(&drawn, SAMPLE);
        let faces = &definitions(&session.ctx).families[family_of(&sample)];
        assert_eq!(faces[0], "user-primary");
        assert!(draws_the_drafted_face(&session.ctx));
        assert!(
            (sample.size().x - default_width).abs() > 1.0,
            "the sample is laid out in the drafted face: {} against {default_width}",
            sample.size().x
        );
    }

    #[test]
    fn drafting_back_to_the_committed_family_restores_it() {
        let mut session = Session::open();
        let family = session.family.clone();
        session.draft_family(&family);
        session.finish_after_the_debounce();
        session.settle(Instant::now());
        assert!(draws_the_drafted_face(&session.ctx), "setup");

        session.draft_family("(default \u{2014} bundled)");
        session.finish_after_the_debounce();
        session.settle(Instant::now());

        assert_eq!(session.gui.config.font.family, None);
        assert!(loaded_user_font(&session.ctx).is_none());
    }

    /// Run a pass that draws nothing but the end of a Settings frame, as of
    /// `now`.
    fn finish_pass(gui: &mut FreminalGui, ctx: &egui::Context, now: Instant) {
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            gui.finish_settings_frame(ui.ctx(), &RecordingSink::default(), now);
        });
        output.drop_without_applying_deltas();
    }

    /// Put definitions in `ctx` that a rebuild would replace, and run passes
    /// until they are in place and nothing is left asking for a frame.
    fn mark_definitions(gui: &mut FreminalGui, ctx: &egui::Context) {
        let mut marked = egui::FontDefinitions::default();
        marked.font_data.insert(
            "marker".to_owned(),
            egui::FontData::from_static(DRAFTED_FACE).into(),
        );
        ctx.set_fonts(marked);
        for _ in 0..5 {
            finish_pass(gui, ctx, Instant::now());
        }
        assert_untouched(ctx);
    }

    /// Nothing replaced the definitions of [`mark_definitions`], and no frame
    /// is asked for.
    fn assert_untouched(ctx: &egui::Context) {
        assert!(!ctx.has_requested_repaint(), "no frame is asked for");
        assert!(definitions(ctx).font_data.contains_key("marker"));
    }

    /// A file holding the drafted face, its directory, and its path as a
    /// font family.
    fn font_file() -> (tempfile::TempDir, String) {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let path = dir.path().join("Chosen.ttf");
        std::fs::write(&path, DRAFTED_FACE).expect("write temp font");
        let family = path.to_str().expect("utf-8 temp path").to_owned();
        (dir, family)
    }

    #[test]
    fn a_new_settings_window_has_the_configured_font_in_its_first_pass() {
        let (_dir, family) = font_file();
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        gui.config.font.family = Some(family);
        let ctx = egui::Context::default();

        gui.register_settings_fonts(&ctx);
        let output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.drop_without_applying_deltas();

        assert_eq!(
            definitions(&ctx).families[&egui::FontFamily::Monospace][0],
            "user-primary"
        );
        assert!(draws_the_drafted_face(&ctx));
    }

    #[test]
    fn a_reopened_settings_window_gets_the_family_that_is_now_configured() {
        let mut session = Session::open();
        let family = session.family.clone();
        session.draft_family(&family);
        session.finish_after_the_debounce();
        assert_eq!(session.gui.config.font.family.as_ref(), Some(&family));
        let committed = session.gui.config.clone();
        session.gui.apply_config_state(committed, None);

        let reopened = egui::Context::default();
        session.gui.register_settings_fonts(&reopened);
        let output = reopened.run_ui(egui::RawInput::default(), |_| {});
        output.drop_without_applying_deltas();

        assert_eq!(
            definitions(&reopened).families[&egui::FontFamily::Proportional][0],
            "freminal-chrome-regular"
        );
        assert!(draws_the_drafted_face(&reopened));
    }

    #[test]
    fn a_session_that_has_just_closed_rebuilds_nothing() {
        let (_dir, family) = font_file();
        let config = Config::default();
        let (mut gui, _) = gui_with_windows(&config, &[1]);
        gui.settings_modal.open(&config, Vec::new());
        let ctx = egui::Context::default();
        gui.settings_fonts = Some(SettingsFonts::new(ChromeFonts::without_system_fonts(
            &ctx, None,
        )));
        mark_definitions(&mut gui, &ctx);

        let mut applied = config;
        applied.font.family = Some(family);
        gui.apply_config_state(applied, None);
        gui.settings_modal.is_open = false;
        finish_pass(&mut gui, &ctx, Instant::now());

        assert_untouched(&ctx);
    }

    /// A font file that exists but cannot be read, or `None` for a user (root)
    /// who can read any file.
    #[cfg(unix)]
    fn unreadable_font(dir: &Path) -> Option<PathBuf> {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("Locked.ttf");
        std::fs::write(&path, DRAFTED_FACE).expect("write temp font");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000))
            .expect("lock temp font");
        std::fs::read(&path).is_err().then_some(path)
    }

    /// An open Settings window whose configured font could not be read when
    /// its fonts were registered, and can be now. Frames with no check due
    /// have left it alone, both before and after.
    #[cfg(unix)]
    struct UnlockedFont {
        gui: FreminalGui,
        ctx: egui::Context,
        _dir: tempfile::TempDir,
    }

    #[cfg(unix)]
    impl UnlockedFont {
        /// `None` for a user who can read any file.
        fn open() -> Option<Self> {
            use std::os::unix::fs::PermissionsExt;

            let dir = freminal_common::test_temp::tempdir().expect("temp dir");
            let path = unreadable_font(dir.path())?;
            let family = path.to_str().expect("utf-8 temp path").to_owned();

            let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
            gui.config.font.family = Some(family.clone());
            let config = gui.config.clone();
            gui.settings_modal.open(&config, Vec::new());
            gui.applied_preview = VisualPreview::from_config(&config);
            gui.font_preview_debounce
                .apply_immediately(gui.applied_preview.font.clone());

            let ctx = egui::Context::default();
            gui.settings_fonts = Some(SettingsFonts::new(ChromeFonts::without_system_fonts(
                &ctx,
                Some(&family),
            )));
            mark_definitions(&mut gui, &ctx);

            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
                .expect("unlock temp font");
            finish_pass(&mut gui, &ctx, Instant::now());
            assert_untouched(&ctx);

            Some(Self {
                gui,
                ctx,
                _dir: dir,
            })
        }

        /// Finish a frame as of `now`, which must load the font and ask for
        /// the frame that draws it.
        fn loads_on_the_next_finished_frame(mut self, now: Instant) {
            finish_pass(&mut self.gui, &self.ctx, now);
            assert!(self.ctx.has_requested_repaint());
            finish_pass(&mut self.gui, &self.ctx, now);
            assert!(draws_the_drafted_face(&self.ctx));
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_font_is_tried_again_after_a_whole_config_change() {
        let Some(mut session) = UnlockedFont::open() else {
            return;
        };
        let unchanged = session.gui.config.clone();

        session.gui.apply_config_state(unchanged, None);

        session.loads_on_the_next_finished_frame(Instant::now());
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_font_is_tried_again_after_a_size_preview_settles() {
        let Some(mut session) = UnlockedFont::open() else {
            return;
        };
        let mut resized = session.gui.config.clone();
        resized.font.size += 1.0;

        session.gui.apply_visual_preview(
            &VisualPreview::from_config(&resized),
            PreviewTrigger::Edit,
            &RecordingSink::default(),
            None,
        );

        session.loads_on_the_next_finished_frame(Instant::now() + Duration::from_secs(1));
    }
}
