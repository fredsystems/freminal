// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use egui;
use freminal_common::config::TabTitlePolicy;
use freminal_common::keybindings::KeyAction;
use std::borrow::Cow;

use tracing::debug;

use super::chrome_damage::{
    PasswordIndicator, RecordingDot, TabActivity, TabBarPopup, TabBarSample, TabBarTooltip,
    TabBellDot,
};
use super::hover_cursor::HoverAffordance;
use super::icons::ChromeIcon;
use super::tab_strip_layout::{
    OVERFLOW_MENU_MAX_WIDTH, TAB_MAX_WIDTH, TAB_MIN_WIDTH, TabStripLayout, layout_tab_strip,
};
use super::tabs::{Tab, TabId, TabManager};
use super::terminal::cursor_appearance::EchoState;
use super::window::PerWindowState;
use super::{TabBarAction, TabBarOutput};

/// How the tab strip is drawn this frame: which tabs are shown and how wide
/// each one is.
#[derive(Debug, Clone)]
struct TabStripPlan {
    /// Which tabs are shown, and which are left out.
    layout: TabStripLayout,
    /// The outer width of every shown tab, in points: the frame, the status
    /// icons, the label and the close button together. The gap between tabs
    /// is not part of it.
    tab_width: f32,
}

/// Whether the drag of a tab ended this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabDragEnd {
    /// The pointer was released over the tab: the caller resolves the drop.
    Ended,
    /// No drag ended on the tab this frame.
    Continuing,
}

/// What the user did to one tab this frame.
struct TabInteraction {
    /// The action the tab asks for, if any.
    action: TabBarAction,
    /// Whether the tab's right-click menu is open.
    popup: TabBarPopup,
    /// Whether the pointer is over the tab's label, which carries a tooltip.
    tooltip: TabBarTooltip,
    /// Whether a drag of the tab ended.
    drag: TabDragEnd,
}

impl TabInteraction {
    /// Nothing happened to the tab.
    const fn idle() -> Self {
        Self {
            action: TabBarAction::None,
            popup: TabBarPopup::Closed,
            tooltip: TabBarTooltip::Idle,
            drag: TabDragEnd::Continuing,
        }
    }
}

/// Which tab is drawn and in what state, besides the tab itself.
#[derive(Clone, Copy)]
struct TabFacts {
    /// The tab's index in the whole tab list.
    index: usize,
    /// How many tabs the window has.
    count: usize,
    /// Whether it is the active tab.
    activity: TabActivity,
    /// Whether its foreground process has switched terminal echo off.
    echo: EchoState,
}

/// The tab bar's editing and dragging state, which a tab reads and writes.
struct TabEditState<'a> {
    /// The tab being renamed, if any.
    renaming: Option<TabId>,
    /// The text of the rename editor.
    rename_buffer: &'a mut String,
    /// The tab being dragged, if any.
    dragging_tab: &'a mut Option<usize>,
}

/// What a tab's title and width are drawn from; the same for every tab of the
/// frame.
struct TabLabelStyle<'a> {
    /// How the custom name and the shell title combine.
    policy: TabTitlePolicy,
    /// The text between the two names when they combine.
    separator: &'a str,
    /// The outer width of the tab, in points.
    width: f32,
}

/// The zoom entries of the "Window" menu, in menu order. Each one is the
/// zoom `KeyAction` the zoom keys dispatch, so the menu adds no zoom code
/// path of its own.
const ZOOM_MENU_ENTRIES: [(&str, KeyAction); 3] = [
    ("Zoom In", KeyAction::ZoomIn),
    ("Zoom Out", KeyAction::ZoomOut),
    ("Reset Zoom", KeyAction::ZoomReset),
];

impl super::FreminalGui {
    /// Create a `Button` with the shortcut label for `action` from the active
    /// binding map, using platform-canonical modifier symbols.
    fn menu_button_for(&self, label: &str, action: KeyAction) -> egui::Button<'_> {
        let btn = egui::Button::new(label);
        if let Some(combo) = self.binding_map.combo_for(action) {
            btn.shortcut_text(combo.display_platform())
        } else {
            btn
        }
    }
    /// The recording dot the menu bar draws right now. The single definition:
    /// the bar draws the dot from it and the chrome-damage sample diffs it, so
    /// the two cannot disagree about what was drawn.
    pub(super) fn recording_dot(&self) -> RecordingDot {
        if self.is_recording() {
            RecordingDot::Shown
        } else {
            RecordingDot::Hidden
        }
    }

    /// Show the top menu bar.
    ///
    /// Contains a "Freminal" menu with Settings and Quit entries, a "Tab"
    /// menu with tab management actions.
    ///
    /// Returns `(action, any_menu_open)` — the second element is `true`
    /// when any dropdown menu is currently expanded, so the caller can
    /// suppress terminal input and prevent the dismiss-click from leaking
    /// through to the PTY.
    pub(super) fn show_menu_bar(
        &mut self,
        ui: &mut egui::Ui,
        win: &mut PerWindowState,
        window_id: super::WindowId,
    ) -> (TabBarAction, bool) {
        let mut menu_action = TabBarAction::None;
        let mut any_menu_open = false;
        // egui's default `MenuBar` style (`egui::menu_style`) sets
        // `button_padding = (2.0, 0.0)`, leaving the top-level menu items with
        // no vertical breathing room — the bar feels cramped. Override the
        // bar's button style to keep the menu look (transparent inactive fill,
        // no widget strokes) while restoring vertical padding so the items have
        // comfortable space above and below the label, like a traditional menu.
        let bar_style = |style: &mut egui::Style| {
            egui::containers::menu::menu_style(style);
            // Restore vertical (and a little horizontal) padding on the
            // top-level bar buttons.
            style.spacing.button_padding = egui::vec2(8.0, 6.0);
        };
        egui::MenuBar::new().style(bar_style).ui(ui, |ui| {
            self.show_menu_bar_contents(ui, win, window_id, &mut menu_action, &mut any_menu_open);
        });
        (menu_action, any_menu_open)
    }

    /// Populate the menu bar with all top-level menus plus right-aligned
    /// status indicators. Extracted from `show_menu_bar` to keep the entry
    /// point under clippy's `too_many_lines` threshold.
    fn show_menu_bar_contents(
        &mut self,
        ui: &mut egui::Ui,
        win: &mut PerWindowState,
        window_id: super::WindowId,
        menu_action: &mut TabBarAction,
        any_menu_open: &mut bool,
    ) {
        let freminal_resp = ui.menu_button("Freminal", |ui| {
            self.show_freminal_menu(ui, win, window_id);
        });
        if freminal_resp.inner.is_some() {
            *any_menu_open = true;
        }

        let edit_resp = ui.menu_button("Edit", |ui| {
            self.show_edit_menu(ui, win);
        });
        if edit_resp.inner.is_some() {
            *any_menu_open = true;
        }

        let tab_resp = ui.menu_button("Tab", |ui| {
            *menu_action = self.show_tab_menu(ui, win);
        });
        if tab_resp.inner.is_some() {
            *any_menu_open = true;
        }

        let pane_resp = ui.menu_button("Pane", |ui| {
            self.show_pane_menu(ui, win);
        });
        if pane_resp.inner.is_some() {
            *any_menu_open = true;
        }

        let window_resp = ui.menu_button("Window", |ui| {
            self.show_window_menu(ui, win);
        });
        if window_resp.inner.is_some() {
            *any_menu_open = true;
        }

        let layout_resp = ui.menu_button("Layouts", |ui| {
            self.show_layouts_menu(ui, win, window_id);
        });
        if layout_resp.inner.is_some() {
            *any_menu_open = true;
        }

        let session_resp = ui.menu_button("Session", |ui| {
            self.show_session_menu(ui, win);
        });
        if session_resp.inner.is_some() {
            *any_menu_open = true;
        }

        let help_resp = ui.menu_button("Help", |ui| {
            self.show_help_menu(ui);
        });
        if help_resp.inner.is_some() {
            *any_menu_open = true;
        }

        // Right-aligned status indicators (recording state, password lock).
        // The password-prompt lock indicator is shown in the menu bar
        // (which is always visible) so it works regardless of tab bar
        // visibility. The REC indicator shares the same right-aligned
        // layout.
        let show_lock = self.config.security.password_indicator
            && win
                .tabs
                .active_tab()
                .active_pane()
                .is_some_and(|p| p.echo_off.load(std::sync::atomic::Ordering::Relaxed));
        let show_rec = self.recording_dot() == RecordingDot::Shown;

        if show_lock || show_rec {
            // Semantic indicator colors come from the centralized themed
            // Visuals: the lock is a "warning"-class indicator
            // (palette yellow), the REC dot an "error"-class indicator
            // (palette red).  No hard-coded hues — they follow the active theme.
            let warn_color = ui.visuals().warn_fg_color;
            let error_color = ui.visuals().error_fg_color;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if show_lock {
                    ui.label(ChromeIcon::Lock.rich_text_colored(warn_color));
                }
                if show_rec {
                    // Recording dot + "REC" label; kept short so it does not
                    // crowd the menu bar. The dot is a bundled icon; "REC" stays
                    // plain text.
                    ui.label(
                        ChromeIcon::RecordDot
                            .rich_text_colored(error_color)
                            .strong(),
                    );
                    ui.label(egui::RichText::new("REC").color(error_color).strong());
                }
            });
        }
    }

    /// Render the "Window" dropdown menu contents: "New Window", then the
    /// zoom entries.
    ///
    /// The zoom entries only enqueue their `KeyAction` onto
    /// `win.pending_menu_actions`; `dispatch_menu_action` forwards it to the
    /// deferred-action pipeline, so a click is applied by exactly the code the
    /// zoom keys and Ctrl + wheel reach, to the active pane, with its
    /// follow-up frame request.
    fn show_window_menu(&self, ui: &mut egui::Ui, win: &mut PerWindowState) {
        if ui
            .add(self.menu_button_for("New Window", KeyAction::NewWindow))
            .clicked()
        {
            win.lifecycle_requests.request_new_window();
            ui.close();
        }
        ui.separator();
        for (label, action) in ZOOM_MENU_ENTRIES {
            if ui.add(self.menu_button_for(label, action)).clicked() {
                win.pending_menu_actions.push(action);
                ui.close();
            }
        }
    }

    /// Render the "Layouts" dropdown menu contents.
    fn show_layouts_menu(
        &mut self,
        ui: &mut egui::Ui,
        _win: &mut PerWindowState,
        _window_id: super::WindowId,
    ) {
        if ui
            .add(self.menu_button_for("Save Layout", KeyAction::SaveLayout))
            .clicked()
        {
            // Open the floating name-entry prompt (rendered in update() via
            // show_save_layout_prompt) and close the dropdown.
            self.pending_save_layout = Some(String::new());
            self.save_layout_prompt_just_opened = true;
            ui.close();
        }

        if !self.discovered_layouts.is_empty() {
            ui.separator();
            // Clone to avoid holding an immutable borrow of `self` while
            // the loop body needs `&mut self`.
            let layouts = self.discovered_layouts.clone();
            for summary in &layouts {
                if ui.button(&summary.name).clicked() {
                    match freminal_common::layout::Layout::from_file(&summary.path).and_then(|l| {
                        l.apply_variables(&[], &std::collections::HashMap::new())
                            .resolve()
                    }) {
                        Ok(resolved) => {
                            self.pending_load_layout = Some(resolved);
                            self.route_freminal_toast(
                                freminal_common::config::FreminalToastCategory::Layout,
                                crate::gui::toast::ToastKind::Info,
                                "Layout loaded",
                                Some(summary.name.clone()),
                                crate::gui::toast::ToastPlacement::WINDOW_CENTERED,
                            );
                        }
                        Err(e) => {
                            tracing::error!("Failed to load layout '{}': {e}", summary.name);
                            self.push_error_toast(
                                "Failed to load layout",
                                Some(format!("{}: {e}", summary.name)),
                            );
                        }
                    }
                    ui.close();
                }
            }
        }
    }

    /// Render the "Freminal" dropdown menu contents.
    fn show_freminal_menu(
        &mut self,
        ui: &mut egui::Ui,
        win: &mut PerWindowState,
        window_id: super::WindowId,
    ) {
        if ui
            .add(self.menu_button_for("Settings...", KeyAction::OpenSettings))
            .clicked()
        {
            if self.settings_window_id.is_some() {
                // Settings window already exists — focus it.
                self.pending_focus_settings = true;
            } else if !self.settings_modal.is_open && !self.pending_settings_window {
                let families = win.terminal_widget.monospace_families();
                self.settings_modal
                    .open(&self.config, families, win.os_dark_mode);
                self.settings_owner = Some(window_id);
                self.pending_settings_window = true;
            }
            ui.close();
        }

        ui.separator();

        if ui.button("Quit").clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }

        if ui
            .add(self.menu_button_for("Quit All", KeyAction::QuitAll))
            .clicked()
        {
            debug!("QuitAll: requested via menu on window {window_id:?}");
            win.lifecycle_requests.request_quit_all();
            ui.close();
        }
    }

    /// Render the "Edit" dropdown menu contents.
    ///
    /// Each item enqueues a `KeyAction` onto `win.pending_menu_actions`,
    /// which is drained in `update()` after the menu bar finishes rendering.
    /// See `FreminalGui::dispatch_menu_action` for the receiving side.
    fn show_edit_menu(&self, ui: &mut egui::Ui, win: &mut PerWindowState) {
        if ui
            .add(self.menu_button_for("Copy", KeyAction::Copy))
            .clicked()
        {
            win.pending_menu_actions.push(KeyAction::Copy);
            ui.close();
        }
        if ui
            .add(self.menu_button_for("Paste", KeyAction::Paste))
            .clicked()
        {
            win.pending_menu_actions.push(KeyAction::Paste);
            ui.close();
        }
        if ui
            .add(self.menu_button_for("Select All", KeyAction::SelectAll))
            .clicked()
        {
            win.pending_menu_actions.push(KeyAction::SelectAll);
            ui.close();
        }
        ui.separator();
        if ui
            .add(self.menu_button_for("Find...", KeyAction::OpenSearch))
            .clicked()
        {
            win.pending_menu_actions.push(KeyAction::OpenSearch);
            ui.close();
        }
    }

    /// Render the "Help" dropdown menu contents.
    ///
    /// Contains three entries:
    /// - "About Freminal" — opens the in-app About dialog
    /// - "Report Issue..." — opens the GitHub issue tracker in the user's
    ///   default browser
    /// - "Keybindings..." — opens the Settings Modal focused on the
    ///   Keybindings tab
    ///
    /// None of these items have keyboard shortcuts, so they use plain
    /// `ui.button(...)` rather than `menu_button_for`.
    fn show_help_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("About Freminal").clicked() {
            self.about_window_open = true;
            ui.close();
        }
        ui.separator();
        if ui.button("Report Issue...").clicked() {
            let url = "https://github.com/fredsystems/freminal/issues/new";
            if let Err(e) = open::that(url) {
                tracing::error!("Failed to open issue tracker URL '{url}': {e}");
                self.push_error_toast("Failed to open issue tracker", Some(format!("{e}")));
            }
            ui.close();
        }
        if ui.button("Keybindings...").clicked() {
            self.pending_open_keybindings = true;
            ui.close();
        }
        ui.separator();
        if ui.button("Show Welcome...").clicked() {
            self.welcome.open();
            ui.close();
        }
    }

    /// Render the "Session" dropdown menu contents.
    ///
    /// Contains recording controls.  The toggle label reflects current
    /// state: "Start Recording" when idle, "Stop Recording" when active.
    /// When a recording is in progress, the destination path is shown as
    /// a dimmed, non-interactive line below the toggle so the user can
    /// see where the file is being written.
    fn show_session_menu(&mut self, ui: &mut egui::Ui, win: &mut PerWindowState) {
        let recording = self.is_recording();
        let label = if recording {
            "Stop Recording"
        } else {
            "Start Recording"
        };
        if ui
            .add(self.menu_button_for(label, KeyAction::ToggleRecording))
            .clicked()
        {
            self.toggle_recording();
            ui.close();
        }

        if recording && let Some(path) = self.recording_path.as_ref() {
            ui.separator();
            ui.add_enabled(
                false,
                egui::Label::new(
                    egui::RichText::new(format!("Recording to: {}", path.display()))
                        .small()
                        .weak(),
                ),
            );
        }

        ui.separator();
        // Re-reads `config.toml` from disk and applies every change live.
        // See `FreminalGui::reload_config_from_disk` for behaviour, including
        // the no-op toast when no config path is associated with the session.
        let reload_enabled = self.config_path.is_some();
        let reload_resp = ui.add_enabled(
            reload_enabled,
            self.menu_button_for("Reload Config", KeyAction::ReloadConfig),
        );
        if reload_resp.clicked() {
            win.pending_menu_actions.push(KeyAction::ReloadConfig);
            ui.close();
        }
        if !reload_enabled {
            reload_resp.on_disabled_hover_text("No config file is associated with this session.");
        }
    }

    /// Show the "About Freminal" floating dialog.
    ///
    /// Rendered every frame when `about_window_open` is `true`.  Displays
    /// the package version, the git-describe string (build hash), a short
    /// description, and a Close button.  The dialog is anchored to the
    /// window center and is neither resizable nor collapsible.
    pub(super) fn show_about_window(&mut self, ctx: &egui::Context) {
        if !self.about_window_open {
            return;
        }

        let mut open = true;
        egui::Window::new("About Freminal")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(4.0);
                    ui.heading("Freminal");
                    ui.add_space(2.0);
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.label(format!(
                        "Build {}",
                        freminal_terminal_emulator::GIT_DESCRIBE
                    ));
                    ui.add_space(6.0);
                    ui.label("A modern terminal emulator written in Rust.");
                    ui.add_space(2.0);
                    ui.label("Licensed under the MIT License.");
                    ui.add_space(2.0);
                    // Attribution for vendored code and bundled fonts/assets
                    // lives in ATTRIBUTIONS.md (the single source of truth);
                    // link to it rather than duplicating license text here.
                    // A hyperlink opens the system browser and needs no
                    // keyboard focus, so it does not affect modal input
                    // suppression (the About window is already registered in
                    // `ui_overlay_open`).
                    ui.hyperlink_to(
                        "Third-party attributions",
                        "https://github.com/fredsystems/freminal/blob/main/ATTRIBUTIONS.md",
                    )
                    .clickable();
                    ui.add_space(10.0);
                    if ui.button("Close").clicked() {
                        self.about_window_open = false;
                    }
                });
            });

        // Honor the window's own close button (the `X` in the title bar).
        if !open {
            self.about_window_open = false;
        }
    }

    /// Render the "Tab" dropdown menu contents.
    ///
    /// Returns a `TabBarAction` if the user clicked a tab management item.
    fn show_tab_menu(&self, ui: &mut egui::Ui, win: &PerWindowState) -> TabBarAction {
        if ui
            .add(self.menu_button_for("New Tab", KeyAction::NewTab))
            .clicked()
        {
            ui.close();
            return TabBarAction::NewTab;
        }

        let active = win.tabs.active_index();
        let can_close = win.tabs.tab_count() > 1;
        if ui
            .add_enabled(
                can_close,
                self.menu_button_for("Close Tab", KeyAction::CloseTab),
            )
            .clicked()
        {
            ui.close();
            return TabBarAction::Close(active);
        }

        ui.separator();

        if ui
            .add(self.menu_button_for("Next Tab", KeyAction::NextTab))
            .clicked()
        {
            let next = (active + 1) % win.tabs.tab_count();
            ui.close();
            return TabBarAction::SwitchTo(next);
        }

        if ui
            .add(self.menu_button_for("Previous Tab", KeyAction::PrevTab))
            .clicked()
        {
            let count = win.tabs.tab_count();
            let prev = if active == 0 { count - 1 } else { active - 1 };
            ui.close();
            return TabBarAction::SwitchTo(prev);
        }

        TabBarAction::None
    }

    /// Render the "Pane" dropdown menu contents.
    ///
    /// Extracted from `show_menu_bar` to keep that function under the
    /// `too_many_lines` clippy limit.
    pub(super) fn show_pane_menu(&self, ui: &mut egui::Ui, win: &mut PerWindowState) {
        if ui
            .add(self.menu_button_for("Split Vertical (Left | Right)", KeyAction::SplitVertical))
            .clicked()
        {
            self.spawn_split_pane(win, super::panes::SplitDirection::Horizontal);
            ui.close();
        }
        if ui
            .add(self.menu_button_for(
                "Split Horizontal (Top / Bottom)",
                KeyAction::SplitHorizontal,
            ))
            .clicked()
        {
            self.spawn_split_pane(win, super::panes::SplitDirection::Vertical);
            ui.close();
        }

        ui.separator();

        let can_close_pane = win.tabs.active_tab().pane_tree.pane_count().unwrap_or(1) > 1;

        if ui
            .add_enabled(
                can_close_pane,
                self.menu_button_for("Close Pane", KeyAction::ClosePane),
            )
            .clicked()
        {
            win.pending_close_pane = true;
            ui.close();
        }

        let is_zoomed = win.tabs.active_tab().zoomed_pane.is_some();
        let zoom_label = if is_zoomed {
            "Un-Zoom Pane"
        } else {
            "Zoom Pane"
        };
        let can_zoom = win.tabs.active_tab().pane_tree.pane_count().unwrap_or(1) > 1;

        if ui
            .add_enabled(
                can_zoom,
                self.menu_button_for(zoom_label, KeyAction::ZoomPane),
            )
            .clicked()
        {
            let tab = win.tabs.active_tab_mut();
            let current = tab.active_pane;
            if tab.zoomed_pane == Some(current) {
                tab.zoomed_pane = None;
            } else {
                tab.zoomed_pane = Some(current);
            }
            ui.close();
        }
    }

    /// Render the tab bar between the menu bar and the terminal area.
    ///
    /// Shows one button per visible tab (the active tab filled with the
    /// accent colour), a close button (x) on each tab when more than one tab
    /// is open, and a "+" button at the end to create new tabs. Tabs are
    /// separated by thin vertical dividers.
    ///
    /// Every shown tab is exactly [`Self::tab_strip_plan`]'s width, so a long
    /// title is cut with an ellipsis inside its tab instead of pushing the
    /// tabs after it, and the "+" button, out of the bar. Tabs that do not fit
    /// even at the minimum width are not drawn in the strip; they are listed,
    /// with every other tab, in the overflow menu that follows the strip.
    ///
    /// When `win.renaming_tab` matches a tab, that tab's label is replaced
    /// with a `TextEdit` bound to `win.rename_buffer`.  Enter commits,
    /// Escape cancels, and loss of focus also cancels (matches most
    /// file-manager rename UX).
    ///
    /// Returns what the user did (if anything), whether a popup the bar
    /// opened (a tab's right-click menu or the overflow menu) is expanded this
    /// frame, and whether the pointer is over a widget that carries a tooltip
    /// (a tab's label or the overflow button).
    pub(super) fn show_tab_bar(&self, win: &mut PerWindowState, ui: &mut egui::Ui) -> TabBarOutput {
        // Which tabs are drawn, and how wide. When tabs overflow, the room of
        // the overflow button is taken out of the strip.
        let count = win.tabs.tab_count();
        let plan = Self::tab_strip_plan_with_overflow(
            ui,
            count,
            win.tabs.active_index(),
            win.tab_strip_start,
        );
        let visible = plan.layout.visible();
        Self::cancel_stale_drag(ui, win, &visible);

        // Compute the render order for this frame. When a tab is being
        // dragged, the source tab "floats" to the slot nearest the current
        // pointer position so the user sees a live preview of the reorder.
        // When no drag is active, render in natural order.
        //
        // The preview uses last frame's tab rects (stable between frames
        // unless the window resizes) because rects for the current frame
        // aren't known until AFTER rendering. One frame of lag at the start
        // of a drag is imperceptible.
        let pointer_x = ui.input(|i| i.pointer.latest_pos()).map(|pos| pos.x);
        let preview_order = Self::preview_tab_order(
            count,
            &visible,
            win.dragging_tab,
            &win.last_tab_rects,
            pointer_x,
        );

        // Render position of the dragged tab (index into `preview_order`),
        // used on `drag_stopped` to decide whether the reorder was a no-op.
        // Captured before rendering because `show_single_tab` clears
        // `dragging_tab` on `drag_stopped`.
        let drag_source: Option<usize> = win.dragging_tab;
        let source_render_pos =
            drag_source.and_then(|from| preview_order.iter().position(|&i| i == from));

        let output = ui
            .horizontal(|ui| {
                let row_id = ui.scope_id();
                let active = win.tabs.active_index();
                let renaming = win.renaming_tab;
                let mut action = TabBarAction::None;
                let mut popup = TabBarPopup::Closed;
                let mut tooltip = TabBarTooltip::Idle;
                let mut current_rects: Vec<(usize, egui::Rect)> = Vec::with_capacity(visible.len());
                let mut drag_end = TabDragEnd::Continuing;
                let style = TabLabelStyle {
                    policy: self.config.tab_title.policy,
                    separator: &self.config.tab_title.separator,
                    width: plan.tab_width,
                };

                // Render the visible tabs in the preview order. The source tab
                // (while being dragged) renders at its preview slot, dimmed; all
                // other tabs appear at their shifted positions so the user sees
                // where the drop will land. Tabs outside the visible run keep
                // their places and are not drawn.
                let shown = preview_order.get(visible.clone()).unwrap_or_default();
                for (run_pos, &orig_idx) in shown.iter().enumerate() {
                    if run_pos > 0 {
                        Self::tab_separator(ui);
                    }

                    let Some(tab) = win.tabs.iter().nth(orig_idx) else {
                        continue;
                    };

                    let facts = self.tab_facts(tab, orig_idx, active, count);
                    let mut edit = TabEditState {
                        renaming,
                        rename_buffer: &mut win.rename_buffer,
                        dragging_tab: &mut win.dragging_tab,
                    };

                    // Each tab draws under an id of its own, so that its
                    // widgets (and a menu open on it) keep their identity
                    // whatever is drawn before it: the probes that size the
                    // buttons, the tabs the strip leaves out, an overflow
                    // button that appears.
                    let tab_scope = egui::UiBuilder::new().scope_id(row_id.with(("tab", tab.id)));
                    let (interaction, tab_rect) = ui
                        .scope_builder(tab_scope, |ui| {
                            Self::show_single_tab(ui, tab, facts, &mut edit, &style)
                        })
                        .inner;
                    current_rects.push((orig_idx, tab_rect));
                    popup = popup.either(interaction.popup);
                    tooltip = tooltip.either(interaction.tooltip);
                    if interaction.drag == TabDragEnd::Ended {
                        drag_end = TabDragEnd::Ended;
                    }
                    if !matches!(interaction.action, TabBarAction::None) {
                        action = interaction.action;
                    }
                }

                // The overflow button (when tabs overflow) and the "+" button,
                // under an id of their own for the same reason.
                let end_scope = egui::UiBuilder::new().scope_id(row_id.with("tab_strip_end"));
                let end = ui
                    .scope_builder(end_scope, |ui| {
                        self.show_strip_end(ui, &win.tabs, &plan.layout)
                    })
                    .inner;
                popup = popup.either(end.popup);
                tooltip = tooltip.either(end.tooltip);
                if !matches!(end.action, TabBarAction::None) {
                    action = end.action;
                }

                // On drag release: dispatch Reorder if the preview position
                // differs from the source tab's original position. The source
                // `from` was captured at top-of-frame (before `show_single_tab`
                // cleared `dragging_tab`); `to` is the preview position we
                // rendered the source at this frame. Both are indices into the
                // whole tab list, not into the visible run.
                if drag_end == TabDragEnd::Ended
                    && let Some(from) = drag_source
                    && let Some(to) = source_render_pos
                    && from != to
                {
                    action = TabBarAction::Reorder { from, to };
                }

                // Stash rects for next frame's preview computation — but ONLY
                // when this frame rendered in natural order (no drag was active
                // at the start of the frame). During a drag, `last_tab_rects`
                // must stay frozen at the natural pre-drag layout so
                // slot-decision boundaries don't move under the pointer.
                // Refreshing mid-drag causes oscillation with differently-sized
                // tabs: the ghost shifts a rect under the pointer, which flips
                // the decision, which shifts the rect back.
                //
                // We key off `drag_source` (captured at top-of-frame) rather
                // than `win.dragging_tab` (which may have been set mid-render
                // by `show_single_tab` on the drag-start frame). This ensures
                // the drag-start frame's natural-order rects are captured for
                // the drag to use.
                if drag_source.is_none() {
                    win.last_tab_rects = current_rects;
                }

                TabBarOutput {
                    action,
                    popup,
                    tooltip,
                }
            })
            .inner;

        // Remember where the run of shown tabs began, so that the next frame
        // keeps it there while it still holds the active tab. Frozen during a
        // drag, like the rects the drag decides slots from: the run the drag
        // began with is the run the drop is resolved against.
        if drag_source.is_none() {
            win.tab_strip_start = visible.start;
        }
        output
    }

    /// The state tab `index` of `count` is drawn in, `active` being the
    /// window's active tab.
    fn tab_facts(&self, tab: &Tab, index: usize, active: usize, count: usize) -> TabFacts {
        let activity = if index == active {
            TabActivity::Active
        } else {
            TabActivity::Background
        };
        let indicator = PasswordIndicator::from_config(self.config.security.password_indicator);
        TabFacts {
            index,
            count,
            activity,
            echo: TabBarSample::lock_of(tab, indicator),
        }
    }

    /// End a drag that cannot continue: Escape was pressed, the dragged tab is
    /// not among the shown tabs (the strip changed under the drag), or the
    /// primary button is no longer held. A drag whose release was missed (the
    /// button was let go outside the window) would otherwise leave a tab
    /// floating after the pointer.
    ///
    /// The frame in which the button is released still counts as held: that
    /// frame resolves the drop.
    fn cancel_stale_drag(
        ui: &egui::Ui,
        win: &mut PerWindowState,
        visible: &std::ops::Range<usize>,
    ) {
        let Some(dragged) = win.dragging_tab else {
            return;
        };
        let escaped = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let held = ui.input(|i| i.pointer.primary_down() || i.pointer.primary_released());
        if escaped || !held || !visible.contains(&dragged) {
            win.dragging_tab = None;
        }
    }

    /// The gap between one shown tab and the next, and between the last tab
    /// and the "+" button: the item spacing after the tab, the separator, and
    /// the item spacing after the separator.
    ///
    /// [`Self::tab_separator`] draws the separator one item-spacing wide, so
    /// the gap is known exactly from the live spacing.
    fn tab_strip_gap(ui: &egui::Ui) -> f32 {
        3.0 * ui.spacing().item_spacing.x
    }

    /// Draw the divider between tabs, one item-spacing wide so that
    /// [`Self::tab_strip_gap`] is exact. (egui's own separator width is a
    /// fixed constant that does not follow the spacing.)
    fn tab_separator(ui: &mut egui::Ui) {
        let width = ui.spacing().item_spacing.x;
        ui.add(egui::Separator::default().spacing(width));
    }

    /// The width the "+" button takes, measured by laying out an identical
    /// button in a hidden sizing pass. Nothing is allocated in `ui` and
    /// nothing is drawn or made interactive.
    fn plus_button_width(ui: &mut egui::Ui) -> f32 {
        let builder = egui::UiBuilder::new()
            .id_salt("tab_plus_probe")
            .layout(egui::Layout::left_to_right(egui::Align::Center))
            .sizing_pass()
            .invisible();
        let mut probe = ui.new_child(builder);
        probe.button("+").rect.width()
    }

    /// The width the overflow button takes, measured like
    /// [`Self::plus_button_width`]: the button is the one
    /// [`Self::show_overflow_menu`] draws.
    fn overflow_button_width(ui: &mut egui::Ui) -> f32 {
        let builder = egui::UiBuilder::new()
            .id_salt("tab_overflow_probe")
            .layout(egui::Layout::left_to_right(egui::Align::Center))
            .sizing_pass()
            .invisible();
        let mut probe = ui.new_child(builder);
        probe
            .button(ChromeIcon::ChevronDown.rich_text())
            .rect
            .width()
    }

    /// [`Self::tab_strip_plan`] with room kept for the overflow button when
    /// the tabs overflow.
    ///
    /// The tabs are planned with no reserve first. Only when some do not fit
    /// is the button's width, and the gap that separates it from the last
    /// tab, taken out of the strip and the tabs planned again. Fewer tabs
    /// never fit in less room, so a plan that overflowed still overflows.
    fn tab_strip_plan_with_overflow(
        ui: &mut egui::Ui,
        count: usize,
        active: usize,
        start_hint: usize,
    ) -> TabStripPlan {
        let plan = Self::tab_strip_plan(ui, count, active, start_hint, 0.0);
        if !plan.layout.has_overflow() {
            return plan;
        }
        let reserve = Self::overflow_button_width(ui) + Self::tab_strip_gap(ui);
        Self::tab_strip_plan(ui, count, active, start_hint, reserve)
    }

    /// Draw what follows the last shown tab: a divider, the overflow button
    /// and a second divider when `layout` leaves tabs out, and the "+" button.
    ///
    /// Both buttons sit outside the tab strip, so they are always reachable.
    /// Returns the action the user took on either, whether the overflow menu
    /// is open, and whether the pointer is over the overflow button.
    fn show_strip_end(
        &self,
        ui: &mut egui::Ui,
        tabs: &TabManager,
        layout: &TabStripLayout,
    ) -> TabBarOutput {
        let mut output = TabBarOutput {
            action: TabBarAction::None,
            popup: TabBarPopup::Closed,
            tooltip: TabBarTooltip::Idle,
        };

        Self::tab_separator(ui);
        if layout.has_overflow() {
            output = self.show_overflow_menu(ui, tabs);
            Self::tab_separator(ui);
        }

        // "+" button to create a new tab.
        if ui.button("+").clicked() {
            output.action = TabBarAction::NewTab;
        }
        output
    }

    /// Draw the overflow button and, while it is open, its menu: one entry for
    /// every tab, in tab order, so a tab the strip leaves out is still
    /// reachable.
    ///
    /// Choosing an entry returns `SwitchTo` its tab, which makes the tab the
    /// active one and so a shown one. The button is a menu button, so it
    /// shows the chrome's pointing hand like the other buttons. The button
    /// carries a tooltip, so hovering it reports one that may show.
    fn show_overflow_menu(&self, ui: &mut egui::Ui, tabs: &TabManager) -> TabBarOutput {
        let menu = ui.menu_button(ChromeIcon::ChevronDown.rich_text(), |ui| {
            Self::show_overflow_entries(
                ui,
                tabs,
                self.config.tab_title.policy,
                &self.config.tab_title.separator,
            )
        });
        let mut tooltip = if menu.response.hovered() {
            TabBarTooltip::MayShow
        } else {
            TabBarTooltip::Idle
        };
        menu.response.on_hover_text("All tabs");
        let mut action = TabBarAction::None;
        // `Some` on every frame the menu is drawn, the closing frame included.
        let popup = if let Some((entry_action, entry_tooltip)) = menu.inner {
            action = entry_action;
            tooltip = tooltip.either(entry_tooltip);
            TabBarPopup::Open
        } else {
            TabBarPopup::Closed
        };
        TabBarOutput {
            action,
            popup,
            tooltip,
        }
    }

    /// The entries of the overflow menu.
    ///
    /// Each entry shows the tab's name as its label does (a placeholder for
    /// an empty one). The menu is as wide as its widest entry, but never
    /// narrower than a tab ([`TAB_MAX_WIDTH`]), never wider than
    /// [`OVERFLOW_MENU_MAX_WIDTH`] and never wider than the screen. Every
    /// entry fills that width, and a name is cut at its end only when it does
    /// not fit in it; the full name of a cut entry shows on hover. The active
    /// tab's entry is drawn selected, and a background tab with an
    /// unacknowledged bell has the bell icon in front of its name. Choosing
    /// the entry of a background tab returns `SwitchTo` it and closes the
    /// menu; choosing the active tab's only closes the menu. The entries
    /// scroll when they do not all fit between the menu and the bottom of the
    /// screen.
    ///
    /// Returns the action chosen and whether the pointer is over an entry
    /// that carries a tooltip.
    fn show_overflow_entries(
        ui: &mut egui::Ui,
        tabs: &TabManager,
        policy: TabTitlePolicy,
        separator: &str,
    ) -> (TabBarAction, TabBarTooltip) {
        let natural = Self::overflow_entry_widths(ui, tabs, policy, separator);
        let widest = natural.iter().copied().fold(0.0, f32::max);
        // What the menu's frame takes of the screen beside its entries.
        let stroke = ui.visuals().window_stroke.width;
        let frame_width = ui.spacing().menu_margin.sum().x + stroke + stroke;
        let on_screen = (ui.ctx().content_rect().width() - frame_width).max(0.0);
        ui.set_width(
            widest
                .clamp(TAB_MAX_WIDTH, OVERFLOW_MENU_MAX_WIDTH)
                .min(on_screen),
        );
        // The entries scroll when they do not all fit between the menu's top
        // and the bottom of the screen, so every tab stays reachable with
        // many tabs on a short window.
        let room_below = ui.ctx().content_rect().bottom()
            - ui.next_widget_position().y
            - ui.spacing().menu_margin.sum().y;
        let max_height = room_below.max(ui.spacing().interact_size.y);
        egui::ScrollArea::vertical()
            .max_height(max_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                Self::show_overflow_entry_list(ui, tabs, &natural, policy, separator)
            })
            .inner
    }

    /// The name an entry (or tab) shows: the display name under `policy`, or a
    /// placeholder for an empty one.
    fn tab_label_text<'a>(tab: &'a Tab, policy: TabTitlePolicy, separator: &str) -> Cow<'a, str> {
        let resolved = tab.display_name(policy, separator);
        if resolved.is_empty() {
            Cow::Borrowed("Shell")
        } else {
            resolved
        }
    }

    /// The atoms of an overflow-menu entry: the bell icon for a belled tab,
    /// then `label`, which a caller marks as the atom that shrinks (or not).
    fn overflow_entry_atoms<'a>(
        ui: &egui::Ui,
        bell: TabBellDot,
        label: egui::Atom<'a>,
    ) -> egui::Atoms<'a> {
        let mut atoms = egui::Atoms::default();
        if bell == TabBellDot::Shown {
            let warn_color = ui.visuals().warn_fg_color;
            atoms.push_right(ChromeIcon::Bell.rich_text_colored(warn_color));
        }
        atoms.push_right(label);
        atoms
    }

    /// The width each tab's overflow-menu entry would take if its name were
    /// never cut, measured by laying the entries out in a hidden sizing pass.
    /// Nothing is allocated in `ui` and nothing is drawn.
    fn overflow_entry_widths(
        ui: &mut egui::Ui,
        tabs: &TabManager,
        policy: TabTitlePolicy,
        separator: &str,
    ) -> Vec<f32> {
        let active = tabs.active_index();
        // The probe has room for an entry twice the menu's maximum, so that an
        // entry the maximum cuts still measures wider than the maximum.
        let room = egui::Rect::from_min_size(
            ui.next_widget_position(),
            egui::vec2(2.0 * OVERFLOW_MENU_MAX_WIDTH, ui.spacing().interact_size.y),
        );
        let builder = egui::UiBuilder::new()
            .id_salt("tab_overflow_entry_probe")
            .max_rect(room)
            .layout(egui::Layout::left_to_right(egui::Align::Center))
            .sizing_pass()
            .invisible();
        let mut probe = ui.new_child(builder);
        tabs.iter()
            .enumerate()
            .map(|(index, tab)| {
                let activity = if index == active {
                    TabActivity::Active
                } else {
                    TabActivity::Background
                };
                let label = Self::tab_label_text(tab, policy, separator);
                // Never cut: no atom shrinks and the text does not wrap. The
                // grow atom is there too, as it takes a gap beside the name.
                let mut atoms = Self::overflow_entry_atoms(
                    &probe,
                    TabBellDot::of(tab, activity),
                    egui::Atom::from(label.as_ref()),
                );
                atoms.push_right(egui::Atom::grow());
                let entry = egui::Button::selectable(activity == TabActivity::Active, atoms)
                    .wrap_mode(egui::TextWrapMode::Extend);
                probe.add(entry).rect.width()
            })
            .collect()
    }

    /// The entries themselves, for [`Self::show_overflow_entries`]. `natural`
    /// is each entry's uncut width.
    fn show_overflow_entry_list(
        ui: &mut egui::Ui,
        tabs: &TabManager,
        natural: &[f32],
        policy: TabTitlePolicy,
        separator: &str,
    ) -> (TabBarAction, TabBarTooltip) {
        let mut action = TabBarAction::None;
        let mut tooltip = TabBarTooltip::Idle;
        let active = tabs.active_index();
        for (index, tab) in tabs.iter().enumerate() {
            let activity = if index == active {
                TabActivity::Active
            } else {
                TabActivity::Background
            };
            let label = Self::tab_label_text(tab, policy, separator);

            // The name is the atom that shrinks, so it is the one that is cut.
            let mut atoms = Self::overflow_entry_atoms(
                ui,
                TabBellDot::of(tab, activity),
                egui::AtomExt::atom_shrink(label.as_ref(), true),
            );
            atoms.push_right(egui::Atom::grow());

            let entry = egui::Button::selectable(activity == TabActivity::Active, atoms).truncate();
            let response = ui.add(entry);
            if response.clicked() {
                if activity == TabActivity::Background {
                    action = TabBarAction::SwitchTo(index);
                }
                ui.close();
            }
            // A name that was cut shows in full on hover; one that fits needs
            // no tooltip.
            let was_cut = natural
                .get(index)
                .is_some_and(|width| *width > response.rect.width() + 0.5);
            if was_cut {
                if response.hovered() {
                    tooltip = TabBarTooltip::MayShow;
                }
                response.on_hover_text(label.as_ref());
            }
        }
        (action, tooltip)
    }

    /// Lay the tab strip out for `count` tabs in the width `ui` has left.
    ///
    /// The strip is what remains of the bar after the "+" button and
    /// `reserve` (the room for a button that is drawn beside it). Each shown
    /// tab, with its gap, takes an equal share held between the tab width
    /// bounds; the gap is added to the bounds and taken off the result, so
    /// `n` tabs and their gaps fill the strip exactly.
    fn tab_strip_plan(
        ui: &mut egui::Ui,
        count: usize,
        active: usize,
        start_hint: usize,
        reserve: f32,
    ) -> TabStripPlan {
        let gap = Self::tab_strip_gap(ui);
        let strip = ui.available_width() - Self::plus_button_width(ui) - reserve;
        let layout = layout_tab_strip(
            strip,
            count,
            active,
            start_hint,
            TAB_MIN_WIDTH + gap,
            TAB_MAX_WIDTH + gap,
        );
        let tab_width = layout.tab_width() - gap;
        TabStripPlan { layout, tab_width }
    }

    /// The order the tabs are drawn in while one is being dragged.
    ///
    /// Without a drag (or without a pointer, or with rects that say nothing
    /// about the visible run) it is the natural order. Otherwise the dragged
    /// tab moves to the slot of the visible run its pointer is over, decided
    /// by the other tabs alone: its slot is the number of other shown tabs
    /// whose centre lies left of the pointer. The tab therefore stays where
    /// it is while the pointer is over it, and moves one slot only once the
    /// pointer crosses a neighbour's centre. Tabs outside the visible run,
    /// and the dragged tab when it is one of them, keep their places. `rects`
    /// pairs each tab's index with the rect it was drawn in, in strip order.
    ///
    /// Positions in the result are indices into the whole tab list, which is
    /// what `TabBarAction::Reorder` carries.
    fn preview_tab_order(
        count: usize,
        visible: &std::ops::Range<usize>,
        dragged: Option<usize>,
        rects: &[(usize, egui::Rect)],
        pointer_x: Option<f32>,
    ) -> Vec<usize> {
        let mut order: Vec<usize> = (0..count).collect();
        let (Some(from), Some(pointer_x)) = (dragged, pointer_x) else {
            return order;
        };
        // The dragged tab's own rect is left out: it is where the tab was
        // picked up, and counting it would move the tab while the pointer is
        // still over it.
        let other_rects: Vec<&egui::Rect> = rects
            .iter()
            .filter(|(index, _)| visible.contains(index) && *index != from)
            .map(|(_, rect)| rect)
            .collect();
        if !visible.contains(&from) || other_rects.is_empty() {
            return order;
        }

        // The target slot is how many of the other tabs the pointer is past.
        let target_slot = other_rects
            .iter()
            .filter(|rect| rect.center().x < pointer_x)
            .count();

        // The visible run's indices, with `from` extracted and reinserted at
        // the slot (clamped to a valid insertion index after removal).
        let mut run: Vec<usize> = visible.clone().filter(|&i| i != from).collect();
        let insert_at = target_slot.min(run.len());
        run.insert(insert_at, from);
        if let Some(slots) = order.get_mut(visible.clone())
            && slots.len() == run.len()
        {
            slots.copy_from_slice(&run);
        }
        order
    }

    /// Build the [`egui::Frame`] for a single tab.
    ///
    /// The frame owns the tab's entire visual (fill, border, corner radius) and
    /// — critically — has **constant geometry across every state**. Every tab,
    /// whether active, inactive, hovered, or dragged, uses the same
    /// `inner_margin` and the same `stroke` width, so hovering or activating a
    /// tab never changes its size and therefore never reflows the tab bar (or
    /// the terminal buffer below it). Only the *colors* change between states.
    ///
    /// Colors come from the active theme's [`ChromeRole`] palette so the tab
    /// bar follows the selected theme + profile — no hard-coded hues:
    ///
    /// - **active**: the saturated `Accent` fill with an `Accent`-colored
    ///   border, so the focused tab pops.
    /// - **hovered (inactive)**: the `SurfaceHover` fill with a `Border` stroke.
    /// - **inactive**: the `SurfaceVariant` fill with a `Border` stroke, so
    ///   non-active tabs always carry a visible outline in every theme.
    /// - **being-dragged**: a translucent ghost over the inactive look.
    /// - **bell-active (inactive)**: a warm tint blended toward the palette
    ///   warning color so an unacked bell reads as attention-worthy.
    // The four bools each describe an independent, orthogonal tab state
    // (active / hovered / being-dragged / bell). They are not a closed set of
    // mutually-exclusive variants, so an enum would not model them.
    #[allow(clippy::fn_params_excessive_bools)]
    fn tab_frame(
        ui: &egui::Ui,
        is_active: bool,
        is_hovered: bool,
        is_being_dragged: bool,
        has_bell: bool,
    ) -> egui::Frame {
        let v = ui.visuals();
        let corner = v.menu_corner_radius;
        let stroke_width = v.widgets.inactive.bg_stroke.width.max(1.0);

        // Fill + border colors per state, read from the themed `Visuals`
        // (built from the active palette's `ChromeRole`s in `chrome_style.rs`):
        //   Accent          = selection.bg_fill
        //   OnAccent border = selection.stroke.color
        //   SurfaceVariant  = widgets.inactive.bg_fill
        //   SurfaceHover    = widgets.hovered.bg_fill
        //   Border          = widgets.inactive.bg_stroke.color
        // Geometry is identical in all cases — only colors change.
        let (fill, border) = if is_active {
            (v.selection.bg_fill, v.selection.stroke.color)
        } else if is_hovered {
            (
                v.widgets.hovered.bg_fill,
                v.widgets.inactive.bg_stroke.color,
            )
        } else {
            (
                v.widgets.inactive.bg_fill,
                v.widgets.inactive.bg_stroke.color,
            )
        };
        let warn = v.warn_fg_color;

        // Blend toward the warning color for an unacked bell on an inactive tab.
        let fill = if has_bell && !is_active {
            egui::Color32::from_rgb(
                u8::midpoint(fill.r(), warn.r()),
                u8::midpoint(fill.g(), warn.g()),
                u8::midpoint(fill.b(), warn.b()),
            )
        } else {
            fill
        };

        // Dragged tabs render as a translucent ghost so the pickup is visible.
        let fill = if is_being_dragged {
            egui::Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), 96)
        } else {
            fill
        };

        egui::Frame::NONE
            .fill(fill)
            .stroke(egui::Stroke::new(stroke_width, border))
            .corner_radius(corner)
            // Uniform padding for every state keeps the tab a constant height,
            // so the label is vertically centered and hover never reflows.
            .inner_margin(egui::Margin::symmetric(8, 4))
    }

    /// Render the inline rename editor for a tab and return the resulting
    /// [`TabBarAction`].  Commit on Enter, cancel on Escape or focus loss.
    ///
    /// The editor is `width` wide, the room the tab gives its content, so the
    /// tab keeps its width while it is renamed.
    fn show_tab_rename_editor(
        ui: &mut egui::Ui,
        tab_id: super::tabs::TabId,
        index: usize,
        rename_buffer: &mut String,
        width: f32,
    ) -> TabBarAction {
        let edit_id = egui::Id::unique(("tab_rename", tab_id));
        let edit = egui::TextEdit::singleline(rename_buffer)
            .id(edit_id)
            .desired_width(width);
        let response = ui.add(edit);
        // Auto-focus on the first frame the editor appears.
        if !response.has_focus() && !response.lost_focus() {
            response.request_focus();
        }
        let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if enter {
            TabBarAction::CommitRename(index, rename_buffer.clone())
        } else if escape || response.lost_focus() {
            TabBarAction::CancelRename
        } else {
            TabBarAction::None
        }
    }

    /// Render a tab's label as a frameless button that fills the room the
    /// tab leaves for it, and handle what the user does to it: a click
    /// switches to the tab, a double-click starts a rename, a drag picks the
    /// tab up, and the right-click menu offers rename and clearing the custom
    /// name.
    ///
    /// A label wider than the room is cut at its end with an ellipsis. The
    /// button senses clicks and drags, so the whole label area is the tab's
    /// grab handle and shows the chrome's pointing hand.
    ///
    /// `*dragging_tab` is set when a drag starts; when it stops
    /// the interaction reports [`TabDragEnd::Ended`] and `*dragging_tab` is
    /// cleared, and the caller (`show_tab_bar`) resolves the drop.
    ///
    /// Returns what the user did, and the button's response, for the caller's
    /// tooltip and hover state.
    fn show_tab_label(
        ui: &mut egui::Ui,
        tab: &Tab,
        index: usize,
        activity: TabActivity,
        label: egui::RichText,
        dragging_tab: &mut Option<usize>,
    ) -> (TabInteraction, egui::Response) {
        let mut interaction = TabInteraction::idle();

        // Frameless button: the tab frame owns the visual, so the button must
        // not draw its own background/border (that is what made non-active
        // tabs borderless and grew the bar on hover). It senses click_and_drag
        // so the tab can be picked up and dragged. It takes all the room that
        // is left (the grow atom keeps the text at the start), and truncates
        // the text with an ellipsis when that room is too small for it.
        let room = egui::vec2(ui.available_width().max(0.0), 0.0);
        let response = ui.add(
            egui::Button::new((label, egui::Atom::grow()))
                .frame(false)
                .truncate()
                .min_size(room)
                .sense(egui::Sense::click_and_drag()),
        );
        if response.double_clicked() {
            interaction.action = TabBarAction::BeginRename(index);
        } else if response.clicked() && activity == TabActivity::Background {
            interaction.action = TabBarAction::SwitchTo(index);
        }
        if response.drag_started() {
            *dragging_tab = Some(index);
        }
        if response.drag_stopped() {
            // Signal the caller that a drag ended this frame. The actual drop
            // resolution (source vs. preview position) is handled in
            // `show_tab_bar` using the preview-order state captured at top of
            // frame.
            interaction.drag = TabDragEnd::Ended;
            *dragging_tab = None;
        }

        // Right-click context menu. "Clear Custom Name" is only offered when
        // the tab has a user-assigned custom name.
        //
        // `context_menu` returns `Some` on every frame the menu is drawn, the
        // frame it closes included, like a menu-bar dropdown's `inner`.
        let menu = response.context_menu(|ui| {
            if ui.button("Rename Tab\u{2026}").clicked() {
                interaction.action = TabBarAction::BeginRename(index);
                ui.close();
            }
            if tab.custom_name.is_some() && ui.button("Clear Custom Name").clicked() {
                interaction.action = TabBarAction::ClearCustomName(index);
                ui.close();
            }
        });
        if menu.is_some() {
            interaction.popup = TabBarPopup::Open;
        }

        (interaction, response)
    }

    /// Lay `add_contents` out in the room `ui` has left, and keep it inside
    /// that room: what does not fit across the row is clipped, and the row
    /// takes no more width than it was given.
    ///
    /// A tab uses this so that a tab full of icons stays exactly as wide as
    /// the strip plan says, however little room its label has left.
    fn show_clipped_row<R>(
        ui: &mut egui::Ui,
        layout: egui::Layout,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        let room = ui.available_rect_before_wrap();
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(layout));
        let clip = ui.clip_rect();
        row.set_clip_rect(egui::Rect::from_x_y_ranges(
            room.x_range().intersection(clip.x_range()),
            clip.y_range(),
        ));
        let inner = add_contents(&mut row);
        let used = row.min_rect();
        ui.allocate_rect(
            egui::Rect::from_x_y_ranges(
                used.x_range().intersection(room.x_range()),
                used.y_range(),
            ),
            egui::Sense::hover(),
        );
        inner
    }

    /// Render a single tab element with label, optional close button,
    /// and a distinct background color for the active tab.
    ///
    /// The tab is exactly `style.width` wide in every state (active, hovered,
    /// dragged, bell, renaming, any number of status icons), so the bar never
    /// reflows. The close button sits at the tab's right edge, then the status
    /// icons and the label share what is left; a long label is cut with an
    /// ellipsis, and hovering it shows the full name. When the status icons
    /// leave the label no room, they are clipped to the tab instead of
    /// widening it.
    ///
    /// Inactive tabs with an unacknowledged bell are drawn with an amber
    /// text color and a warm-tinted background to make them more prominent.
    ///
    /// A lock icon is prepended to the label when `facts.echo` is
    /// [`EchoState::EchoOff`], indicating that the foreground process has
    /// disabled terminal echo (i.e. a password prompt such as `sudo` or `ssh`
    /// is waiting for input).
    ///
    /// When `edit.renaming` is this tab, the label is replaced by a
    /// `TextEdit` bound to `edit.rename_buffer`.  Enter returns
    /// `CommitRename`; Escape returns `CancelRename`; losing focus also
    /// cancels to avoid leaving the window in a stuck-edit state.
    ///
    /// A double-click on the label returns `BeginRename(index)`.
    ///
    /// A mouse drag on the label sets `*edit.dragging_tab = Some(index)`; on
    /// release the interaction reports [`TabDragEnd::Ended`] so the caller can
    /// dispatch the reorder action. The caller (`show_tab_bar`) owns the
    /// preview-order logic and decides the final destination slot.
    /// While the tab is the one being dragged, it is rendered with a
    /// distinct fill so the user can see which tab they picked up.
    ///
    /// Returns what the user did plus the screen rect of the tab so the
    /// caller can hit-test drop targets.
    fn show_single_tab(
        ui: &mut egui::Ui,
        tab: &Tab,
        facts: TabFacts,
        edit: &mut TabEditState<'_>,
        style: &TabLabelStyle<'_>,
    ) -> (TabInteraction, egui::Rect) {
        let TabFacts {
            index,
            count,
            activity,
            echo,
        } = facts;
        let is_active = activity == TabActivity::Active;
        let is_renaming = edit.renaming == Some(tab.id);
        let is_being_dragged = *edit.dragging_tab == Some(index);
        let mut interaction = TabInteraction::idle();
        // Resolve the tab label under the configured title policy, combining
        // the user-assigned custom name with the shell-asserted OSC title.
        // An empty result falls back to a "Shell" placeholder.
        let resolved = tab.display_name(style.policy, style.separator);
        let label = if resolved.is_empty() {
            "Shell"
        } else {
            resolved.as_ref()
        };

        let has_bell = TabBellDot::of(tab, activity) == TabBellDot::Shown;

        // Two-phase frame: lay the content out first (so we know the tab's
        // hover state and final size), then style + paint the frame around it.
        // This keeps the tab geometry constant across active/inactive/hover
        // states — the frame's fill/stroke change but its margins and stroke
        // width never do — so hovering or activating a tab never reflows the
        // tab bar (bug: tab bar grew on hover) and the label stays vertically
        // centered. The frame is begun in its final geometry so the content
        // starts where the painted frame will put it.
        let frame = Self::tab_frame(ui, is_active, false, is_being_dragged, has_bell);
        let content_width = (style.width - frame.total_margin().sum().x).max(0.0);
        let mut prepared = frame.begin(ui);

        let mut tab_hovered = false;
        {
            let ui = &mut prepared.content_ui;
            ui.set_width(content_width);
            // The close button is placed first, at the right edge; the rest of
            // the row is laid out in the room it leaves. The row is centered
            // vertically within the constant-height frame so the label sits
            // in the middle regardless of active/inactive state.
            Self::show_clipped_row(ui, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if is_renaming {
                    interaction.action = Self::show_tab_rename_editor(
                        ui,
                        tab.id,
                        index,
                        edit.rename_buffer,
                        content_width,
                    );
                    return;
                }
                // Show close button when more than one tab is open.
                if count > 1 && ui.small_button(ChromeIcon::Close.rich_text()).clicked() {
                    interaction.action = TabBarAction::Close(index);
                }
                Self::show_clipped_row(
                    ui,
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        // Status indicators, drawn as bundled icon glyphs ahead
                        // of the label (palette-tinted, monospace family so they
                        // resolve from the bundled Nerd Font rather than the
                        // proportional UI font). Order: broadcast, lock, bell.
                        let warn_color = ui.visuals().warn_fg_color;
                        // Text color: legible OnAccent over the active tab's
                        // accent fill; otherwise the normal/bell color.
                        let label_color = if is_active {
                            ui.visuals().selection.stroke.color
                        } else if has_bell {
                            warn_color
                        } else {
                            ui.visuals().widgets.inactive.fg_stroke.color
                        };
                        if tab.broadcast_input {
                            // Broadcast indicator: tab is broadcasting
                            // keyboard input to all its panes.
                            ui.label(ChromeIcon::Broadcast.rich_text_colored(label_color));
                        }
                        if echo == EchoState::EchoOff {
                            // Echo disabled (password prompt active).
                            ui.label(ChromeIcon::LockKey.rich_text_colored(warn_color));
                        }
                        if has_bell {
                            // Unacknowledged bell on a non-focused tab.
                            ui.label(ChromeIcon::Bell.rich_text_colored(warn_color));
                        }

                        // The status indicators are separate icon glyphs, not
                        // embedded in the label string: the label uses the
                        // proportional UI font, which carries no Nerd Font icon
                        // glyphs.
                        let rich_label = egui::RichText::new(label).size(13.0).color(label_color);
                        let (label_interaction, response) = Self::show_tab_label(
                            ui,
                            tab,
                            index,
                            activity,
                            rich_label,
                            edit.dragging_tab,
                        );
                        if !matches!(label_interaction.action, TabBarAction::None) {
                            interaction.action = label_interaction.action;
                        }
                        interaction.popup = interaction.popup.either(label_interaction.popup);
                        interaction.drag = label_interaction.drag;
                        if response.hovered() {
                            tab_hovered = true;
                            // The label carries a tooltip, shown once the
                            // pointer has rested on it.
                            interaction.tooltip = TabBarTooltip::MayShow;
                        }
                        // The full name, for both title kinds, whether or not the
                        // label was cut.
                        response.on_hover_text(label);
                    },
                );
            });
        }

        // Whole-tab hover (covers the padding around the label), so the hover
        // highlight tracks the entire tab rect, not just the label glyphs.
        let outer_rect = prepared.frame.widget_rect(prepared.content_ui.min_rect());
        if ui.rect_contains_pointer(outer_rect) {
            tab_hovered = true;
        }

        // Now that the content is laid out and hover is known, apply the
        // state-dependent fill/stroke and paint the frame behind the content.
        prepared.frame = Self::tab_frame(ui, is_active, tab_hovered, is_being_dragged, has_bell);
        prepared.paint(ui);
        let frame_response = prepared.allocate_space(ui);

        (interaction, frame_response.rect)
    }

    /// Show the floating "Save Layout" name-entry prompt.
    ///
    /// Rendered every frame when `pending_save_layout` is `Some`.  Returns
    /// `true` exactly once — on the frame when the user confirms the save —
    /// which the caller should use to dispatch `KeyAction::SaveLayout`.
    ///
    /// The prompt is dismissed (setting `pending_save_layout` back to `None`)
    /// on both Save and Cancel.
    pub(super) fn show_save_layout_prompt(&mut self, ctx: &egui::Context) -> bool {
        if self.pending_save_layout.is_none() {
            return false;
        }

        let mut confirmed = false;
        let mut cancelled = false;

        egui::Window::new("Save Layout")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label("Enter a name for this layout:");
                ui.add_space(4.0);

                let mut name_buf = self.pending_save_layout.clone().unwrap_or_default();
                let response = ui.add(
                    egui::TextEdit::singleline(&mut name_buf)
                        .hint_text("e.g. dev, work, personal")
                        .desired_width(240.0),
                );
                // Request focus only on the first frame so the user can start
                // typing immediately, but clicking elsewhere (e.g. the Save or
                // Cancel button) is not overridden on subsequent frames.
                if self.save_layout_prompt_just_opened {
                    response.request_focus();
                    self.save_layout_prompt_just_opened = false;
                }
                self.pending_save_layout = Some(name_buf.clone());

                let can_save = !name_buf.is_empty();
                // Confirm on Enter (whether focus was lost by Enter or not).
                let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(can_save, egui::Button::new("Save"))
                        .clicked()
                        || (enter_pressed && can_save)
                    {
                        confirmed = true;
                    }
                    if ui.button("Cancel").clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        cancelled = true;
                    }
                });
            });

        if confirmed || cancelled {
            self.pending_save_layout = if confirmed {
                // Leave the name in place so `dispatch_deferred_action` can
                // read it via `pending_save_layout.take()`.
                self.pending_save_layout.clone()
            } else {
                None
            };
        }

        confirmed
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::config::Config;
    use freminal_common::keybindings::KeyAction;
    use freminal_windowing::WindowId;

    use super::ZOOM_MENU_ENTRIES;
    use crate::gui::FreminalGui;
    use crate::gui::TabBarAction;
    use crate::gui::chrome_damage::{TabBarPopup, TabBarTooltip};
    use crate::gui::follow_up_frame::FollowUpFrame;
    use crate::gui::icons::ChromeIcon;
    use crate::gui::tab_strip_layout::{OVERFLOW_MENU_MAX_WIDTH, TAB_MAX_WIDTH, TAB_MIN_WIDTH};
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::window::PerWindowState;

    fn window_id() -> WindowId {
        WindowId::for_test(1)
    }

    /// Focusable entries drawn before the zoom entries ("New Window"), so
    /// the keyboard focus order is it first, then the zoom entries.
    const NEW_WINDOW_FOCUS_STEPS: usize = 1;

    /// An app with one single-tab window, taken out of the app's map the way
    /// `update()` holds it for the frame.
    fn app_with_window() -> (FreminalGui, PerWindowState) {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let win = gui.windows.remove(&window_id()).expect("window 1 exists");
        (gui, win)
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Draw the "Window" menu contents for one frame under `events`.
    fn frame(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        events: Vec<egui::Event>,
    ) {
        let raw_input = egui::RawInput {
            events,
            ..Default::default()
        };
        let output = ctx.run_ui(raw_input, |ui| {
            gui.show_window_menu(ui, win);
        });
        output.drop_without_applying_deltas();
    }

    /// Activate the `index`th zoom entry (0 = Zoom In) the way a keyboard
    /// user would: Tab to it, then Enter. `show_window_menu` is the real
    /// production menu code.
    fn click_zoom_entry(gui: &FreminalGui, win: &mut PerWindowState, index: usize) {
        let ctx = egui::Context::default();
        frame(&ctx, gui, win, Vec::new());
        for _ in 0..=(NEW_WINDOW_FOCUS_STEPS + index) {
            frame(&ctx, gui, win, vec![key(egui::Key::Tab)]);
        }
        frame(&ctx, gui, win, vec![key(egui::Key::Enter)]);
    }

    /// A title far longer than any tab can hold, with no break points.
    const LONG_TITLE: &str =
        "/home/someone/projects/a/very/deeply/nested/directory/tree/that/keeps/going/and/going";

    /// Height of the test screen. The bar is one row tall; the rest is room
    /// for a menu that hangs from it.
    const SCREEN_HEIGHT: f32 = 600.0;

    /// Tolerance when comparing laid-out widths, in points.
    const EPS: f32 = 0.01;

    /// An app and a window with one tab per entry of `titles`, each tab's
    /// shell-asserted title set to its entry.
    fn bar_window(titles: &[&str]) -> (FreminalGui, PerWindowState) {
        let count = u64::try_from(titles.len()).expect("a small tab count");
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[count]);
        let mut win = gui.windows.remove(&window_id()).expect("window 1 exists");
        for (tab, title) in win.tabs.iter_mut().zip(titles) {
            tab.active_pane_mut().expect("an active pane").title = (*title).to_owned();
        }
        (gui, win)
    }

    /// What one drawn frame of the tab bar showed.
    struct BarFrame {
        action: TabBarAction,
        /// Whether a popup the bar opened was expanded.
        popup: TabBarPopup,
        /// Whether the pointer was over a widget with a tooltip.
        tooltip: TabBarTooltip,
        /// Right edge of everything the bar drew: the "+" button's edge.
        drawn_right: f32,
        /// Right edge of the room the bar was given.
        panel_right: f32,
        /// The text of every text shape the frame painted, as displayed (a
        /// truncated label reads with its ellipsis).
        texts: Vec<String>,
        /// Each text shape's text and the rect it covers.
        text_rects: Vec<(String, egui::Rect)>,
        /// The same, for the text shapes that show at least in part: those
        /// whose rect meets the clip rect they are painted under.
        shown_text_rects: Vec<(String, egui::Rect)>,
        /// Every rectangle painted, in paint order.
        rects: Vec<egui::Rect>,
        /// How many filled rectangles were painted in the selection colour.
        selected_fills: usize,
    }

    /// Collect the displayed text of the text shapes in `shape`.
    fn collect_texts(shape: &egui::epaint::Shape, texts: &mut Vec<String>) {
        match shape {
            egui::epaint::Shape::Text(text) => {
                let rows: Vec<String> = text.galley.rows.iter().map(|row| row.text()).collect();
                texts.push(rows.join("\n"));
            }
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_texts(inner, texts);
                }
            }
            _ => {}
        }
    }

    /// Collect each text shape's text with the rect it covers.
    fn collect_text_rects(
        shape: &egui::epaint::Shape,
        clip: egui::Rect,
        all: &mut Vec<(String, egui::Rect)>,
        shown: &mut Vec<(String, egui::Rect)>,
    ) {
        match shape {
            egui::epaint::Shape::Text(text) => {
                let rows: Vec<String> = text.galley.rows.iter().map(|row| row.text()).collect();
                let rect = text.visual_bounding_rect();
                all.push((rows.join("\n"), rect));
                if clip.intersects(rect) {
                    shown.push((rows.join("\n"), rect));
                }
            }
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_text_rects(inner, clip, all, shown);
                }
            }
            _ => {}
        }
    }

    /// Collect the rect of every rectangle in `shape`.
    fn collect_rects(shape: &egui::epaint::Shape, out: &mut Vec<egui::Rect>) {
        match shape {
            egui::epaint::Shape::Rect(rect) => out.push(rect.rect),
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_rects(inner, out);
                }
            }
            _ => {}
        }
    }

    /// Count the filled rectangles in `shape` painted with `fill`.
    fn count_fills(shape: &egui::epaint::Shape, fill: egui::Color32) -> usize {
        match shape {
            egui::epaint::Shape::Rect(rect) => usize::from(rect.fill == fill),
            egui::epaint::Shape::Vec(shapes) => {
                shapes.iter().map(|inner| count_fills(inner, fill)).sum()
            }
            _ => 0,
        }
    }

    /// Draw the real tab bar for one frame on a `width` wide screen.
    fn bar_frame(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
        events: Vec<egui::Event>,
    ) -> BarFrame {
        bar_frame_on(ctx, gui, win, egui::vec2(width, SCREEN_HEIGHT), events)
    }

    /// Draw the real tab bar for one frame on a screen of the given size.
    fn bar_frame_on(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        screen: egui::Vec2,
        events: Vec<egui::Event>,
    ) -> BarFrame {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
            events,
            ..Default::default()
        };
        let mut frame = None;
        let output = ctx.run_ui(raw_input, |ui| {
            let output = gui.show_tab_bar(win, ui);
            frame = Some(BarFrame {
                action: output.action,
                popup: output.popup,
                tooltip: output.tooltip,
                drawn_right: ui.min_rect().right(),
                panel_right: ui.max_rect().right(),
                texts: Vec::new(),
                text_rects: Vec::new(),
                shown_text_rects: Vec::new(),
                rects: Vec::new(),
                selected_fills: 0,
            });
        });
        let selection = ctx.global_style().visuals.selection.bg_fill;
        let mut texts = Vec::new();
        let mut text_rects = Vec::new();
        let mut shown_text_rects = Vec::new();
        let mut rects = Vec::new();
        let mut selected_fills = 0;
        for clipped in &output.shapes {
            collect_texts(&clipped.shape, &mut texts);
            collect_text_rects(
                &clipped.shape,
                clipped.clip_rect,
                &mut text_rects,
                &mut shown_text_rects,
            );
            collect_rects(&clipped.shape, &mut rects);
            selected_fills += count_fills(&clipped.shape, selection);
        }
        output.drop_without_applying_deltas();
        let mut frame = frame.expect("the frame ran");
        frame.texts = texts;
        frame.text_rects = text_rects;
        frame.shown_text_rects = shown_text_rects;
        frame.rects = rects;
        frame.selected_fills = selected_fills;
        frame
    }

    /// Draw a first frame on a `width` wide screen, so tab rects are known.
    fn first_frame(gui: &FreminalGui, win: &mut PerWindowState, width: f32) -> egui::Context {
        let ctx = egui::Context::default();
        bar_frame(&ctx, gui, win, width, Vec::new());
        ctx
    }

    fn tab_rect(win: &PerWindowState, index: usize) -> egui::Rect {
        win.last_tab_rects
            .iter()
            .find_map(|(i, rect)| (*i == index).then_some(*rect))
            .unwrap_or_else(|| panic!("tab {index} was not drawn"))
    }

    fn drawn_indices(win: &PerWindowState) -> Vec<usize> {
        win.last_tab_rects.iter().map(|(i, _)| *i).collect()
    }

    fn pointer_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn secondary_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Move the pointer to `pos`, press, and release, one frame each (egui
    /// needs the pointer over a widget a frame before it can click it).
    fn click_at(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
        pos: egui::Pos2,
    ) -> TabBarAction {
        click_on(ctx, gui, win, egui::vec2(width, SCREEN_HEIGHT), pos)
    }

    /// [`click_at`] on a screen of any size.
    fn click_on(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        screen: egui::Vec2,
        pos: egui::Pos2,
    ) -> TabBarAction {
        bar_frame_on(ctx, gui, win, screen, vec![egui::Event::PointerMoved(pos)]);
        bar_frame_on(ctx, gui, win, screen, vec![pointer_button(pos, true)]);
        bar_frame_on(ctx, gui, win, screen, vec![pointer_button(pos, false)]).action
    }

    #[test]
    fn long_osc_title_and_long_custom_name_make_tabs_of_the_same_bounded_width() {
        let (gui, mut win) = bar_window(&[LONG_TITLE, "tab", "tab"]);
        // Tab 2 has a long custom name over a short shell title.
        win.tabs.iter_mut().nth(2).expect("tab 2").custom_name = Some(LONG_TITLE.to_owned());
        let _ctx = first_frame(&gui, &mut win, 1400.0);

        let widths: Vec<f32> = (0..3).map(|i| tab_rect(&win, i).width()).collect();
        for width in &widths {
            assert!(
                (width - TAB_MAX_WIDTH).abs() < EPS,
                "every tab is the maximum width, got {widths:?}"
            );
        }
    }

    #[test]
    fn a_long_label_is_cut_with_an_ellipsis_and_a_short_one_is_not() {
        let (gui, mut win) = bar_window(&[LONG_TITLE, "short"]);
        win.tabs.iter_mut().nth(1).expect("tab 1").custom_name = Some("named".to_owned());
        let ctx = egui::Context::default();
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());

        let cut: Vec<&String> = frame
            .texts
            .iter()
            .filter(|text| text.starts_with("/home/someone"))
            .collect();
        assert_eq!(
            cut.len(),
            1,
            "one label shows the long title: {frame:?}",
            frame = frame.texts
        );
        assert!(cut[0].ends_with('\u{2026}'), "cut at the end: {}", cut[0]);
        assert!(cut[0].len() < LONG_TITLE.len());
        assert!(
            frame.texts.iter().any(|text| text == "named: short"),
            "a title that fits is shown whole: {:?}",
            frame.texts
        );
    }

    #[test]
    fn hovering_a_tab_shows_its_full_name_for_both_title_kinds() {
        for (osc, custom) in [(LONG_TITLE, None), ("tab", Some(LONG_TITLE))] {
            let (gui, mut win) = bar_window(&[osc, "other"]);
            win.tabs.iter_mut().next().expect("tab 0").custom_name = custom.map(str::to_owned);
            let ctx = egui::Context::default();
            ctx.global_style_mut(|style| {
                style.interaction.tooltip_delay = 0.0;
                style.interaction.show_tooltips_only_when_still = false;
            });
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let full = win
                .tabs
                .iter()
                .next()
                .expect("tab 0")
                .display_name(gui.config.tab_title.policy, &gui.config.tab_title.separator)
                .into_owned();

            let rest = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            // The tooltip may wrap a long name over several rows.
            let shown = |frame: &BarFrame| {
                frame
                    .texts
                    .iter()
                    .filter(|t| t.replace('\n', "") == full)
                    .count()
            };
            assert_eq!(shown(&rest), 0, "the full name only fits in the tooltip");

            let over = tab_rect(&win, 0).center();
            bar_frame(
                &ctx,
                &gui,
                &mut win,
                1400.0,
                vec![egui::Event::PointerMoved(over)],
            );
            // A tooltip's area is laid out invisibly first, so give it frames.
            let mut hovered = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            for _ in 0..4 {
                hovered = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            }
            assert_eq!(shown(&hovered), 1, "the tooltip shows {full:?}");
        }
    }

    #[test]
    fn a_short_title_tab_is_as_wide_as_the_layout_says() {
        let (gui, mut win) = bar_window(&["a", "b"]);
        let _ctx = first_frame(&gui, &mut win, 1400.0);
        assert!((tab_rect(&win, 0).width() - TAB_MAX_WIDTH).abs() < EPS);
        assert!((tab_rect(&win, 1).width() - TAB_MAX_WIDTH).abs() < EPS);
    }

    #[test]
    fn tabs_share_the_bar_equally_and_fill_it_between_the_bounds() {
        let (gui, mut win) = bar_window(&["one", LONG_TITLE, "three"]);
        let ctx = egui::Context::default();
        let frame = bar_frame(&ctx, &gui, &mut win, 600.0, Vec::new());

        let widths: Vec<f32> = (0..3).map(|i| tab_rect(&win, i).width()).collect();
        assert!(widths[0] > TAB_MIN_WIDTH && widths[0] < TAB_MAX_WIDTH);
        assert!(widths.iter().all(|w| (w - widths[0]).abs() < EPS));
        // The tabs, their gaps and the "+" button use exactly the bar.
        assert!(
            (frame.drawn_right - frame.panel_right).abs() < 0.5,
            "drawn to {} of {}",
            frame.drawn_right,
            frame.panel_right
        );
    }

    #[test]
    fn a_tab_keeps_its_width_in_every_state() {
        let (gui, mut win) = bar_window(&["one", LONG_TITLE, "three"]);
        win.tabs.iter_mut().next().expect("tab 0").broadcast_input = true;
        let ctx = first_frame(&gui, &mut win, 600.0);
        let natural = tab_rect(&win, 1).width();

        // Hovered.
        let over = tab_rect(&win, 1).center();
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            600.0,
            vec![egui::Event::PointerMoved(over)],
        );
        bar_frame(&ctx, &gui, &mut win, 600.0, Vec::new());
        assert!((tab_rect(&win, 1).width() - natural).abs() < EPS, "hovered");

        // Active, with a bell, and being renamed.
        win.tabs
            .iter_mut()
            .nth(1)
            .expect("tab 1")
            .active_pane_mut()
            .expect("pane")
            .bell_active = true;
        win.tabs.switch_to(1).expect("switch");
        bar_frame(&ctx, &gui, &mut win, 600.0, Vec::new());
        assert!((tab_rect(&win, 1).width() - natural).abs() < EPS, "active");
        let id = win.tabs.iter().nth(1).expect("tab 1").id;
        win.renaming_tab = Some(id);
        win.rename_buffer = LONG_TITLE.to_owned();
        bar_frame(&ctx, &gui, &mut win, 600.0, Vec::new());
        bar_frame(&ctx, &gui, &mut win, 600.0, Vec::new());
        assert!(
            (tab_rect(&win, 1).width() - natural).abs() < EPS,
            "renaming"
        );
    }

    #[test]
    fn the_plus_button_stays_inside_the_panel_with_many_tabs() {
        for active in [0, 12, 29] {
            let titles = vec![LONG_TITLE; 30];
            let (gui, mut win) = bar_window(&titles);
            win.tabs.switch_to(active).expect("switch");
            let ctx = egui::Context::default();
            let frame = bar_frame(&ctx, &gui, &mut win, 800.0, Vec::new());

            assert!(
                frame.drawn_right <= frame.panel_right + 0.5,
                "active {active}: drawn to {} of {}",
                frame.drawn_right,
                frame.panel_right
            );
            let drawn = drawn_indices(&win);
            assert!(!drawn.is_empty() && drawn.len() < 30, "only a run is drawn");
            assert!(
                drawn.contains(&active),
                "the active tab is drawn: {drawn:?}"
            );
            assert!(
                drawn.windows(2).all(|pair| pair[1] == pair[0] + 1),
                "the drawn tabs are one run: {drawn:?}"
            );
            for index in &drawn {
                assert!(tab_rect(&win, *index).width() >= TAB_MIN_WIDTH - EPS);
            }
        }
    }

    #[test]
    fn the_plus_button_is_clickable_beside_a_full_strip() {
        let titles = vec![LONG_TITLE; 30];
        let (gui, mut win) = bar_window(&titles);
        let ctx = egui::Context::default();
        let frame = bar_frame(&ctx, &gui, &mut win, 800.0, Vec::new());
        let last = *drawn_indices(&win).last().expect("a drawn tab");
        // Just inside the bar's right edge, which is the "+" button's.
        let plus = egui::pos2(frame.drawn_right - 4.0, tab_rect(&win, last).center().y);
        let action = click_at(&ctx, &gui, &mut win, 800.0, plus);
        assert!(matches!(action, TabBarAction::NewTab));
    }

    #[test]
    fn hovering_a_tab_label_reports_a_tooltip_that_may_show() {
        let (gui, mut win) = numbered_window(3);
        let ctx = egui::Context::default();
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(idle.tooltip, TabBarTooltip::Idle, "no pointer: no tooltip");

        // The pointer over a label (a tooltip carries every tab's full name).
        // egui needs the pointer over a widget a frame before it hovers it.
        let label = tab_rect(&win, 1).center() - egui::vec2(20.0, 0.0);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::PointerMoved(label)],
        );
        let hovered = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(hovered.tooltip, TabBarTooltip::MayShow, "over the label");

        // The pointer away from every tab.
        // Right of everything the bar draws, at the bottom of the screen.
        let away = egui::pos2(hovered.panel_right - 2.0, SCREEN_HEIGHT - 5.0);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::PointerMoved(away)],
        );
        let left = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(left.tooltip, TabBarTooltip::Idle, "pointer away");
    }

    #[test]
    fn hovering_the_overflow_button_reports_a_tooltip_that_may_show() {
        let (gui, mut win) = numbered_window(10);
        let ctx = egui::Context::default();
        let before = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(before.tooltip, TabBarTooltip::Idle);
        let button = overflow_button(&before).expect("the overflow button");

        bar_frame(
            &ctx,
            &gui,
            &mut win,
            NARROW,
            vec![egui::Event::PointerMoved(button.center())],
        );
        let hovered = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(hovered.tooltip, TabBarTooltip::MayShow);
    }

    #[test]
    fn a_tab_context_menu_is_reported_as_an_open_bar_popup_while_it_is_open() {
        let (gui, mut win) = bar_window(&["one", "two"]);
        let ctx = egui::Context::default();
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(idle.popup, TabBarPopup::Closed, "no menu before a click");

        // Secondary-click the second tab's label.
        let label = tab_rect(&win, 1).center() - egui::vec2(20.0, 0.0);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::PointerMoved(label)],
        );
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![secondary_button(label, true)],
        );
        let opened = bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![secondary_button(label, false)],
        );
        assert_eq!(opened.popup, TabBarPopup::Open, "the menu is open");
        let still = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(still.popup, TabBarPopup::Open, "and stays open");

        // Escape closes it: the frame that draws it closing may still report
        // it, and the next one must not.
        bar_frame(&ctx, &gui, &mut win, 1400.0, vec![key(egui::Key::Escape)]);
        let closed = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(closed.popup, TabBarPopup::Closed, "the menu closed");
    }

    /// Titles `tab-00`, `tab-01`, ... for `count` tabs.
    fn numbered_titles(count: usize) -> Vec<String> {
        (0..count).map(|i| format!("tab-{i:02}")).collect()
    }

    /// An app and a window with `count` numbered tabs.
    fn numbered_window(count: usize) -> (FreminalGui, PerWindowState) {
        let titles = numbered_titles(count);
        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        bar_window(&titles)
    }

    /// The rect of the first text shape that reads exactly `text`.
    fn text_rect(frame: &BarFrame, text: &str) -> Option<egui::Rect> {
        frame
            .text_rects
            .iter()
            .find_map(|(shown, rect)| (shown == text).then_some(*rect))
    }

    /// The rect of the overflow button, which shows the chevron glyph.
    fn overflow_button(frame: &BarFrame) -> Option<egui::Rect> {
        text_rect(frame, &ChromeIcon::ChevronDown.glyph())
    }

    /// How many text shapes read exactly `text`.
    fn shown(frame: &BarFrame, text: &str) -> usize {
        frame.texts.iter().filter(|shown| *shown == text).count()
    }

    /// Run idle frames until a popup has settled: it is laid out invisibly
    /// first, and a selected entry fades its fill in over several frames.
    fn settle(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
    ) -> BarFrame {
        settle_on(ctx, gui, win, egui::vec2(width, SCREEN_HEIGHT))
    }

    /// [`settle`] on a screen of any size.
    fn settle_on(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        screen: egui::Vec2,
    ) -> BarFrame {
        let mut frame = bar_frame_on(ctx, gui, win, screen, Vec::new());
        for _ in 0..15 {
            frame = bar_frame_on(ctx, gui, win, screen, Vec::new());
        }
        frame
    }

    /// Click the overflow button and let the menu settle.
    fn open_overflow_menu(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
    ) -> BarFrame {
        let before = bar_frame(ctx, gui, win, width, Vec::new());
        let button = overflow_button(&before).expect("the overflow button is drawn");
        click_at(ctx, gui, win, width, button.center());
        settle(ctx, gui, win, width)
    }

    /// Ten tabs on a bar too narrow for them.
    const NARROW: f32 = 520.0;

    #[test]
    fn the_overflow_button_appears_exactly_when_tabs_overflow() {
        let chevron = ChromeIcon::ChevronDown.glyph();
        for count in [2, 6] {
            for width in (300..=1500).step_by(50) {
                let width = u16::try_from(width).map(f32::from).expect("a small width");
                let (gui, mut win) = numbered_window(count);
                let ctx = egui::Context::default();
                let frame = bar_frame(&ctx, &gui, &mut win, width, Vec::new());
                let overflowing = drawn_indices(&win).len() < count;
                assert_eq!(
                    shown(&frame, &chevron) == 1,
                    overflowing,
                    "{count} tabs in {width}: drawn {:?}",
                    drawn_indices(&win)
                );
            }
        }
    }

    #[test]
    fn there_is_no_overflow_button_with_few_tabs() {
        let (gui, mut win) = numbered_window(3);
        let ctx = egui::Context::default();
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(drawn_indices(&win), vec![0, 1, 2]);
        assert!(overflow_button(&frame).is_none());
    }

    #[test]
    fn the_plus_and_overflow_buttons_stay_inside_the_panel() {
        for width in [NARROW, 640.0, 800.0] {
            for active in [0, 5, 9] {
                let (gui, mut win) = numbered_window(10);
                win.tabs.switch_to(active).expect("switch");
                let ctx = egui::Context::default();
                let frame = bar_frame(&ctx, &gui, &mut win, width, Vec::new());
                let overflow = overflow_button(&frame).expect("tabs overflow");
                let last = *drawn_indices(&win).last().expect("a drawn tab");

                assert!(
                    frame.drawn_right <= frame.panel_right + 0.5,
                    "\"+\" drawn to {} of {}",
                    frame.drawn_right,
                    frame.panel_right
                );
                assert!(overflow.right() < frame.drawn_right, "before the \"+\"");
                assert!(
                    tab_rect(&win, last).right() < overflow.left(),
                    "the overflow button follows the last tab"
                );
            }
        }
    }

    #[test]
    fn opening_the_overflow_menu_reports_an_open_bar_popup() {
        let (gui, mut win) = numbered_window(10);
        let ctx = egui::Context::default();
        let idle = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(idle.popup, TabBarPopup::Closed, "closed before the click");

        let open = open_overflow_menu(&ctx, &gui, &mut win, NARROW);
        assert_eq!(open.popup, TabBarPopup::Open, "open after the click");

        bar_frame(&ctx, &gui, &mut win, NARROW, vec![key(egui::Key::Escape)]);
        let closed = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(closed.popup, TabBarPopup::Closed, "closed after Escape");
    }

    #[test]
    fn the_overflow_menu_lists_every_tab_and_marks_the_active_and_belled_ones() {
        let (gui, mut win) = numbered_window(10);
        // Tab 9 is active, so the run is 6..10 or so; tab 0 is left out.
        win.tabs.switch_to(9).expect("switch");
        win.tabs
            .iter_mut()
            .next()
            .expect("tab 0")
            .active_pane_mut()
            .expect("pane")
            .bell_active = true;
        let ctx = egui::Context::default();
        let before = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert!(
            !drawn_indices(&win).contains(&0),
            "tab 0 is left out of the strip"
        );
        let bell = ChromeIcon::Bell.glyph();
        assert_eq!(shown(&before, &bell), 0, "no bell is drawn in the strip");

        let open = open_overflow_menu(&ctx, &gui, &mut win, NARROW);

        // Every tab's name is one more text on screen than before.
        for (index, title) in numbered_titles(10).iter().enumerate() {
            assert_eq!(
                shown(&open, title),
                shown(&before, title) + 1,
                "the menu has one entry for tab {index}"
            );
        }
        // The belled, left-out tab has the bell icon, once.
        assert_eq!(shown(&open, &bell), 1, "one bell, in the menu");
        // The active tab's entry is the one selected rectangle the menu adds.
        assert_eq!(
            open.selected_fills,
            before.selected_fills + 1,
            "the active tab's entry is drawn selected"
        );
    }

    #[test]
    fn a_long_name_is_cut_in_its_menu_entry() {
        let titles = [LONG_TITLE; 10];
        let (gui, mut win) = bar_window(&titles);
        let ctx = egui::Context::default();
        let before = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        let open = open_overflow_menu(&ctx, &gui, &mut win, NARROW);
        let cut = |frame: &BarFrame| {
            frame
                .texts
                .iter()
                .filter(|text| text.starts_with("/home/someone") && text.ends_with('\u{2026}'))
                .count()
        };
        assert_eq!(cut(&open), cut(&before) + 10, "every entry is cut");
        assert_eq!(shown(&open, LONG_TITLE), 0, "no entry shows the whole name");
    }

    #[test]
    fn choosing_an_entry_switches_to_its_tab_and_makes_it_visible() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(0).expect("switch");
        let ctx = egui::Context::default();
        let before = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        let left_out = (0..10)
            .find(|i| !drawn_indices(&win).contains(i))
            .expect("a tab is left out");
        let open = open_overflow_menu(&ctx, &gui, &mut win, NARROW);
        let title = format!("tab-{left_out:02}");
        assert_eq!(shown(&before, &title), 0, "only the menu names it");
        let entry = text_rect(&open, &title).expect("the menu lists the tab");

        let action = click_at(&ctx, &gui, &mut win, NARROW, entry.center());
        assert!(
            matches!(action, TabBarAction::SwitchTo(i) if i == left_out),
            "the entry asks to switch to tab {left_out}"
        );

        // The action is applied the way the frame does, and asks for a frame.
        assert_eq!(
            win.follow_up,
            FollowUpFrame::NotNeeded,
            "setup: idle window"
        );
        gui.dispatch_tab_bar_action(action, &mut win);
        assert_eq!(win.follow_up.take(), FollowUpFrame::Needed);
        assert_eq!(win.tabs.active_index(), left_out);

        let after = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert!(drawn_indices(&win).contains(&left_out), "the tab is shown");
        assert_eq!(after.popup, TabBarPopup::Closed, "the menu closed");
    }

    #[test]
    fn choosing_the_active_entry_only_closes_the_menu() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(0).expect("switch");
        let ctx = egui::Context::default();
        let open = open_overflow_menu(&ctx, &gui, &mut win, NARROW);
        // Tab 0 is active and also shown, so its name is on the bar twice.
        let entries: Vec<egui::Rect> = open
            .text_rects
            .iter()
            .filter(|(text, _)| text == "tab-00")
            .map(|(_, rect)| *rect)
            .collect();
        let entry = entries.last().expect("the menu entry of tab 0");

        let action = click_at(&ctx, &gui, &mut win, NARROW, entry.center());
        assert!(matches!(action, TabBarAction::None));
        assert_eq!(win.tabs.active_index(), 0);
        let after = settle(&ctx, &gui, &mut win, NARROW);
        assert_eq!(after.popup, TabBarPopup::Closed);
    }

    #[test]
    fn a_keyboard_style_switch_to_a_left_out_tab_shows_it() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(0).expect("switch");
        let ctx = egui::Context::default();
        bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert!(
            !drawn_indices(&win).contains(&9),
            "setup: tab 9 is left out"
        );

        win.tabs.switch_to(9).expect("switch");
        let frame = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert!(drawn_indices(&win).contains(&9), "tab 9 is drawn");
        assert_eq!(shown(&frame, "tab-09"), 1);
        assert!(overflow_button(&frame).is_some(), "the others are listed");
    }

    #[test]
    fn choosing_a_shown_tab_in_an_offset_run_keeps_the_strip_still() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(5).expect("switch");
        let ctx = first_frame(&gui, &mut win, NARROW);
        assert_eq!(drawn_indices(&win), vec![3, 4, 5], "setup: an offset run");
        let rect_of_4 = tab_rect(&win, 4);
        let target = rect_of_4.center() - egui::vec2(20.0, 0.0);

        let action = click_at(&ctx, &gui, &mut win, NARROW, target);
        assert!(matches!(action, TabBarAction::SwitchTo(4)));
        gui.dispatch_tab_bar_action(action, &mut win);
        assert_eq!(win.tabs.active_index(), 4);

        bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(drawn_indices(&win), vec![3, 4, 5], "the run did not move");
        assert_eq!(
            tab_rect(&win, 4),
            rect_of_4,
            "nor did the tab under the pointer"
        );
    }

    #[test]
    fn a_double_click_in_an_offset_run_renames_the_tab_clicked() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(5).expect("switch");
        let ctx = first_frame(&gui, &mut win, NARROW);
        let target = tab_rect(&win, 4).center() - egui::vec2(20.0, 0.0);

        // The first click switches to the tab, which is applied before the
        // second click lands, as the window does.
        let first = click_at(&ctx, &gui, &mut win, NARROW, target);
        gui.dispatch_tab_bar_action(first, &mut win);
        bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(
            drawn_indices(&win),
            vec![3, 4, 5],
            "the strip stays put between the two clicks"
        );
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            NARROW,
            vec![pointer_button(target, true)],
        );
        let second = bar_frame(
            &ctx,
            &gui,
            &mut win,
            NARROW,
            vec![pointer_button(target, false)],
        )
        .action;
        assert!(
            matches!(second, TabBarAction::BeginRename(4)),
            "the double click renames the tab under the pointer"
        );
    }

    #[test]
    fn the_run_moves_by_the_least_when_the_active_tab_leaves_it() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(5).expect("switch");
        let ctx = first_frame(&gui, &mut win, NARROW);
        assert_eq!(drawn_indices(&win), vec![3, 4, 5]);

        win.tabs.switch_to(6).expect("switch");
        bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(drawn_indices(&win), vec![4, 5, 6], "one step right");

        win.tabs.switch_to(2).expect("switch");
        bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(drawn_indices(&win), vec![2, 3, 4], "left to the active tab");
    }

    /// Spreading a tab's status icons over a bar too narrow for them: broadcast,
    /// password lock and bell on one background tab.
    fn tab_with_every_status_icon(win: &mut PerWindowState, index: usize) {
        let tab = win.tabs.iter_mut().nth(index).expect("the tab");
        tab.broadcast_input = true;
        let pane = tab.active_pane_mut().expect("a pane");
        pane.bell_active = true;
        pane.echo_off
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// A window of three tabs whose middle tab shows every status icon, drawn
    /// on a bar `width` wide with spacing so roomy that the icons and the
    /// close button take more of a minimum-width tab than the label leaves.
    fn roomy_bar_with_loaded_tab(width: f32) -> (PerWindowState, BarFrame) {
        let (gui, mut win) = numbered_window(3);
        tab_with_every_status_icon(&mut win, 1);
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| {
            style.spacing.item_spacing.x = 40.0;
            style.spacing.button_padding.x = 14.0;
        });
        let frame = bar_frame(&ctx, &gui, &mut win, width, Vec::new());
        (win, frame)
    }

    #[test]
    fn a_tab_with_every_status_icon_is_no_wider_than_the_plan() {
        // Every icon is drawn when the bar is far wider than the tabs need.
        let (_, wide) = roomy_bar_with_loaded_tab(3000.0);
        for icon in [ChromeIcon::Broadcast, ChromeIcon::LockKey, ChromeIcon::Bell] {
            assert_eq!(shown(&wide, &icon.glyph()), 1, "{icon:?} is drawn");
        }

        // From the narrowest bar that holds all three tabs, where each is at
        // its minimum width and the icons leave the label no room, upwards:
        // the icons are clipped instead of widening the tab.
        for width in [900.0, 960.0, 1100.0, 1400.0] {
            let (win, frame) = roomy_bar_with_loaded_tab(width);
            assert_eq!(drawn_indices(&win), vec![0, 1, 2], "{width}: every tab");
            let widths: Vec<f32> = (0..3).map(|i| tab_rect(&win, i).width()).collect();
            assert!(
                widths.iter().all(|w| (w - widths[0]).abs() < EPS),
                "{width}: every tab has the plan's width, got {widths:?}"
            );
            assert!(
                frame.drawn_right <= frame.panel_right + 0.5,
                "{width}: drawn to {} of {}",
                frame.drawn_right,
                frame.panel_right
            );
        }
    }

    #[test]
    fn a_drag_of_a_tab_the_strip_does_not_show_is_cancelled() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(0).expect("switch");
        let ctx = first_frame(&gui, &mut win, NARROW);
        assert!(
            !drawn_indices(&win).contains(&9),
            "setup: tab 9 is left out"
        );

        // The button is held, so only the missing tab can cancel the drag.
        let pos = egui::pos2(5.0, 5.0);
        win.dragging_tab = Some(9);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            NARROW,
            vec![pointer_button(pos, true)],
        );
        assert_eq!(win.dragging_tab, None);
    }

    #[test]
    fn a_drag_whose_button_is_no_longer_held_is_cancelled() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(0).expect("switch");
        let ctx = first_frame(&gui, &mut win, NARROW);
        let pos = egui::pos2(5.0, 5.0);

        // A shown tab, the button held: the drag goes on.
        win.dragging_tab = Some(1);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            NARROW,
            vec![pointer_button(pos, true)],
        );
        assert_eq!(win.dragging_tab, Some(1), "held: still dragging");

        // The release was missed (let go outside the window): nothing is held.
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            NARROW,
            vec![pointer_button(pos, false)],
        );
        win.dragging_tab = Some(1);
        bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(win.dragging_tab, None, "not held: cancelled");
    }

    #[test]
    fn a_tab_menu_stays_open_when_the_overflow_button_appears() {
        let (gui, mut win) = numbered_window(4);
        let wide = 1400.0;
        let ctx = first_frame(&gui, &mut win, wide);
        assert_eq!(drawn_indices(&win), vec![0, 1, 2, 3], "setup: no overflow");

        // Right-click the active tab's label.
        let label = tab_rect(&win, 3).center() - egui::vec2(20.0, 0.0);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            wide,
            vec![egui::Event::PointerMoved(label)],
        );
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            wide,
            vec![secondary_button(label, true)],
        );
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            wide,
            vec![secondary_button(label, false)],
        );
        let open = settle(&ctx, &gui, &mut win, wide);
        assert_eq!(open.popup, TabBarPopup::Open, "setup: the menu is open");

        // The window narrows until the tabs overflow and the overflow button
        // is drawn; tab 3 is still shown.
        let narrow = bar_frame(&ctx, &gui, &mut win, 520.0, Vec::new());
        assert!(overflow_button(&narrow).is_some(), "the tabs overflow");
        assert!(drawn_indices(&win).contains(&3), "tab 3 is still shown");
        assert_eq!(
            narrow.popup,
            TabBarPopup::Open,
            "the menu of tab 3 stays open"
        );
    }

    /// Height of a screen too short for the overflow menu of many tabs.
    const SHORT_SCREEN_HEIGHT: f32 = 160.0;

    /// A name too long for a tab and for the old menu, but well inside the
    /// menu's maximum: 40 characters.
    const MEDIUM_TITLE: &str = "projects/freminal/some/medium/dir/tree/x";

    /// A name longer than the menu's maximum, which has no break points.
    const HUGE_TITLE: &str = "/home/someone/projects/a/very/deeply/nested/directory/tree/that/keeps/going/and/going/and/going/on/and/on/and/on/forever/and/ever/and/ever/amen";

    /// Ten tabs on a narrow bar, tab 3's name set to `title`; the menu open.
    fn open_menu_with_title(
        title: &str,
        screen: egui::Vec2,
    ) -> (FreminalGui, PerWindowState, egui::Context, BarFrame) {
        let (gui, mut win) = numbered_window(10);
        win.tabs
            .iter_mut()
            .nth(3)
            .expect("tab 3")
            .active_pane_mut()
            .expect("a pane")
            .title = title.to_owned();
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let before = bar_frame_on(&ctx, &gui, &mut win, screen, Vec::new());
        let button = overflow_button(&before).expect("the overflow button");
        click_on(&ctx, &gui, &mut win, screen, button.center());
        let open = settle_on(&ctx, &gui, &mut win, screen);
        (gui, win, ctx, open)
    }

    /// The rect of every entry of the open menu: the rectangles painted below
    /// the bar that are one row high.
    fn entry_rects(frame: &BarFrame) -> Vec<egui::Rect> {
        frame
            .rects
            .iter()
            .filter(|rect| rect.top() > 30.0 && rect.height() < 40.0)
            .copied()
            .collect()
    }

    #[test]
    fn a_name_longer_than_a_tab_but_inside_the_menu_maximum_is_shown_whole() {
        assert_eq!(MEDIUM_TITLE.chars().count(), 40);
        let screen = egui::vec2(NARROW, SCREEN_HEIGHT);
        let (_gui, _win, _ctx, open) = open_menu_with_title(MEDIUM_TITLE, screen);
        assert_eq!(
            shown(&open, MEDIUM_TITLE),
            1,
            "the menu entry shows all of it, with no ellipsis: {:?}",
            open.texts
        );
    }

    #[test]
    fn a_name_longer_than_the_menu_maximum_is_cut_and_shows_in_full_on_hover() {
        let screen = egui::vec2(900.0, SCREEN_HEIGHT);
        let (gui, mut win, ctx, open) = open_menu_with_title(HUGE_TITLE, screen);
        let cut = open
            .shown_text_rects
            .iter()
            .find(|(text, rect)| {
                text.starts_with("/home/someone") && text.ends_with('\u{2026}') && rect.top() > 30.0
            })
            .map(|(_, rect)| *rect)
            .expect("the entry is cut at its end");
        assert_eq!(shown(&open, HUGE_TITLE), 0, "no entry shows all of it");
        // The cut entry is no wider than the maximum.
        let widest = entry_rects(&open)
            .iter()
            .map(egui::Rect::width)
            .fold(0.0, f32::max);
        assert!(
            widest <= OVERFLOW_MENU_MAX_WIDTH + 0.5,
            "the menu is {widest} wide"
        );

        // Hovering it shows the whole name, and reports a tooltip.
        bar_frame_on(
            &ctx,
            &gui,
            &mut win,
            screen,
            vec![egui::Event::PointerMoved(cut.center())],
        );
        let mut hovered = bar_frame_on(&ctx, &gui, &mut win, screen, Vec::new());
        for _ in 0..4 {
            hovered = bar_frame_on(&ctx, &gui, &mut win, screen, Vec::new());
        }
        assert_eq!(hovered.tooltip, TabBarTooltip::MayShow);
        let tooltip: usize = hovered
            .texts
            .iter()
            .filter(|text| text.replace('\n', "") == HUGE_TITLE)
            .count();
        assert_eq!(tooltip, 1, "the tooltip shows the full name");
    }

    #[test]
    fn an_entry_that_is_not_cut_has_no_tooltip() {
        let screen = egui::vec2(NARROW, SCREEN_HEIGHT);
        let (gui, mut win, ctx, open) = open_menu_with_title(MEDIUM_TITLE, screen);
        let whole = open
            .shown_text_rects
            .iter()
            .find(|(text, rect)| text == MEDIUM_TITLE && rect.top() > 30.0)
            .map(|(_, rect)| *rect)
            .expect("the whole name is in the menu");
        bar_frame_on(
            &ctx,
            &gui,
            &mut win,
            screen,
            vec![egui::Event::PointerMoved(whole.center())],
        );
        let mut hovered = bar_frame_on(&ctx, &gui, &mut win, screen, Vec::new());
        for _ in 0..4 {
            hovered = bar_frame_on(&ctx, &gui, &mut win, screen, Vec::new());
        }
        assert_eq!(hovered.tooltip, TabBarTooltip::Idle, "no tooltip to raise");
        assert_eq!(shown(&hovered, MEDIUM_TITLE), 1, "and none is drawn");
    }

    #[test]
    fn every_entry_fills_the_menu_and_the_menu_is_as_wide_as_its_widest_name() {
        let screen = egui::vec2(NARROW, SCREEN_HEIGHT);
        let (_gui, _win, _ctx, open) = open_menu_with_title(MEDIUM_TITLE, screen);
        let entries = entry_rects(&open);
        assert_eq!(entries.len(), 10, "one entry per tab");
        let first = entries[0];
        for rect in &entries {
            assert!(
                (rect.width() - first.width()).abs() < EPS,
                "every entry is {} wide, got {}",
                first.width(),
                rect.width()
            );
            assert!((rect.left() - first.left()).abs() < EPS, "and they align");
        }
        assert!(
            first.width() > TAB_MAX_WIDTH + 1.0,
            "wider than a tab, since the widest name needs it: {}",
            first.width()
        );
    }

    #[test]
    fn the_menu_is_no_wider_than_a_narrow_screen() {
        let screen = egui::vec2(300.0, SCREEN_HEIGHT);
        let (_gui, _win, _ctx, open) = open_menu_with_title(HUGE_TITLE, screen);
        let entries = entry_rects(&open);
        assert_eq!(entries.len(), 10);
        for rect in &entries {
            assert!(
                rect.left() >= -EPS && rect.right() <= screen.x + EPS,
                "an entry spans {}..{} of a {} wide screen",
                rect.left(),
                rect.right(),
                screen.x
            );
        }
    }

    #[test]
    fn the_overflow_menu_scrolls_so_that_the_last_tab_is_reachable() {
        let (gui, mut win) = numbered_window(30);
        win.tabs.switch_to(0).expect("switch");
        let screen = egui::vec2(NARROW, SHORT_SCREEN_HEIGHT);
        let ctx = egui::Context::default();
        let before = bar_frame_on(&ctx, &gui, &mut win, screen, Vec::new());
        let button = overflow_button(&before).expect("the overflow button");
        click_on(&ctx, &gui, &mut win, screen, button.center());
        let open = settle_on(&ctx, &gui, &mut win, screen);
        assert_eq!(open.popup, TabBarPopup::Open);

        // The entries are clipped to a menu that fits the screen, so the last
        // is not shown yet.
        let below_bar = button.bottom();
        let last = "tab-29";
        let entry = |frame: &BarFrame| {
            frame
                .shown_text_rects
                .iter()
                .find(|(text, rect)| text == last && rect.top() > below_bar)
                .map(|(_, rect)| *rect)
        };
        assert!(entry(&open).is_none(), "the last entry starts out of view");
        let first_entry = open
            .shown_text_rects
            .iter()
            .find(|(text, rect)| text == "tab-01" && rect.top() > below_bar)
            .map(|(_, rect)| *rect)
            .expect("an entry is in view");
        assert!(first_entry.bottom() <= screen.y, "the menu is on screen");

        // Scroll with the pointer over the menu until the last entry shows.
        let over = first_entry.center();
        bar_frame_on(
            &ctx,
            &gui,
            &mut win,
            screen,
            vec![egui::Event::PointerMoved(over)],
        );
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -10_000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        };
        bar_frame_on(&ctx, &gui, &mut win, screen, vec![wheel]);
        let scrolled = settle_on(&ctx, &gui, &mut win, screen);
        let last_entry = entry(&scrolled).expect("the last entry scrolled into view");
        assert!(last_entry.bottom() <= screen.y, "and it is on screen");

        let action = click_on(&ctx, &gui, &mut win, screen, last_entry.center());
        assert!(
            matches!(action, TabBarAction::SwitchTo(29)),
            "choosing it switches to the last tab"
        );
    }

    #[test]
    fn the_close_button_is_clickable_on_a_truncated_tab() {
        let (gui, mut win) = bar_window(&[LONG_TITLE, LONG_TITLE]);
        let ctx = first_frame(&gui, &mut win, 1400.0);
        let rect = tab_rect(&win, 1);
        // The close button hugs the right edge, inside the frame margin.
        let close = egui::pos2(rect.right() - 20.0, rect.center().y);
        let action = click_at(&ctx, &gui, &mut win, 1400.0, close);
        assert!(
            matches!(action, TabBarAction::Close(1)),
            "the close button of the second tab closes it"
        );
    }

    #[test]
    fn clicking_a_truncated_label_switches_to_its_tab() {
        let (gui, mut win) = bar_window(&[LONG_TITLE, LONG_TITLE]);
        win.tabs.switch_to(1).expect("switch");
        let ctx = first_frame(&gui, &mut win, 1400.0);
        let rect = tab_rect(&win, 0);
        let action = click_at(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            rect.center() - egui::vec2(20.0, 0.0),
        );
        assert!(matches!(action, TabBarAction::SwitchTo(0)));
    }

    /// Run a drag of the tab `from` to `to_x`, returning the action of the
    /// release frame.
    fn drag_tab(
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
        from: usize,
        to_x: f32,
    ) -> TabBarAction {
        let ctx = first_frame(gui, win, width);
        let start = tab_rect(win, from).center() - egui::vec2(20.0, 0.0);
        let y = start.y;
        bar_frame(
            &ctx,
            gui,
            win,
            width,
            vec![egui::Event::PointerMoved(start)],
        );
        bar_frame(&ctx, gui, win, width, vec![pointer_button(start, true)]);
        let end = egui::pos2(to_x, y);
        bar_frame(&ctx, gui, win, width, vec![egui::Event::PointerMoved(end)]);
        bar_frame(&ctx, gui, win, width, vec![egui::Event::PointerMoved(end)]);
        bar_frame(&ctx, gui, win, width, vec![pointer_button(end, false)]).action
    }

    #[test]
    fn dragging_within_an_offset_visible_run_reorders_by_whole_list_index() {
        let titles = vec![LONG_TITLE; 10];

        // Active tab 5 puts the visible run at 3..6.
        let (gui, mut win) = bar_window(&titles);
        win.tabs.switch_to(5).expect("switch");
        let ctx = first_frame(&gui, &mut win, 520.0);
        assert_eq!(drawn_indices(&win), vec![3, 4, 5]);
        let left_of_run = tab_rect(&win, 3).left() + 4.0;
        drop(ctx);
        let action = drag_tab(&gui, &mut win, 520.0, 5, left_of_run);
        assert!(
            matches!(action, TabBarAction::Reorder { from: 5, to: 3 }),
            "dragged to the first visible slot"
        );

        let (gui, mut win) = bar_window(&titles);
        win.tabs.switch_to(5).expect("switch");
        let ctx = first_frame(&gui, &mut win, 520.0);
        let right_of_run = tab_rect(&win, 5).right() - 4.0;
        drop(ctx);
        let action = drag_tab(&gui, &mut win, 520.0, 3, right_of_run);
        assert!(
            matches!(action, TabBarAction::Reorder { from: 3, to: 5 }),
            "dragged to the last visible slot"
        );
    }

    fn rect_at(x: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(x, 0.0), egui::vec2(100.0, 20.0))
    }

    /// Rects of tabs 3, 4 and 5, 100 wide, 10 apart.
    fn run_rects() -> Vec<(usize, egui::Rect)> {
        vec![(3, rect_at(0.0)), (4, rect_at(110.0)), (5, rect_at(220.0))]
    }

    #[test]
    fn preview_order_is_natural_without_a_drag_or_a_pointer() {
        let natural: Vec<usize> = (0..8).collect();
        let run = 3..6;
        let order = |dragged, pointer| {
            FreminalGui::preview_tab_order(8, &run, dragged, &run_rects(), pointer)
        };
        assert_eq!(order(None, Some(10.0)), natural);
        assert_eq!(order(Some(4), None), natural);
    }

    #[test]
    fn preview_order_moves_the_dragged_tab_within_the_run_only() {
        let run = 3..6;
        let order = |dragged, x| {
            FreminalGui::preview_tab_order(8, &run, Some(dragged), &run_rects(), Some(x))
        };
        // Left of the first centre: the first slot of the run.
        assert_eq!(order(5, 10.0), vec![0, 1, 2, 5, 3, 4, 6, 7]);
        // Between the first and second centres: the second slot.
        assert_eq!(order(5, 80.0), vec![0, 1, 2, 3, 5, 4, 6, 7]);
        // Past every centre: the end of the run, not the end of the list.
        assert_eq!(order(3, 900.0), vec![0, 1, 2, 4, 5, 3, 6, 7]);
    }

    #[test]
    fn preview_order_keeps_the_dragged_tab_in_place_while_the_pointer_is_over_it() {
        let run = 3..6;
        let natural: Vec<usize> = (0..8).collect();
        let order = |dragged, x| {
            FreminalGui::preview_tab_order(8, &run, Some(dragged), &run_rects(), Some(x))
        };
        // Rects span 0..100, 110..210 and 220..320, with centres 50, 160 and
        // 270. Every pointer position over a tab, in either half of it, leaves
        // the order alone for that tab.
        for (dragged, left_half, right_half) in
            [(3, 10.0, 90.0), (4, 120.0, 200.0), (5, 230.0, 310.0)]
        {
            assert_eq!(order(dragged, left_half), natural, "left half of {dragged}");
            assert_eq!(
                order(dragged, right_half),
                natural,
                "right half of {dragged}"
            );
        }
    }

    #[test]
    fn preview_order_moves_one_slot_only_after_crossing_a_neighbours_centre() {
        let run = 3..6;
        let order = |dragged, x| {
            FreminalGui::preview_tab_order(8, &run, Some(dragged), &run_rects(), Some(x))
        };
        // Tab 4 dragged right: tab 5's centre is at 270.
        assert_eq!(order(4, 269.0), vec![0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(order(4, 271.0), vec![0, 1, 2, 3, 5, 4, 6, 7]);
        // Tab 4 dragged left: tab 3's centre is at 50.
        assert_eq!(order(4, 51.0), vec![0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(order(4, 49.0), vec![0, 1, 2, 4, 3, 5, 6, 7]);
        // Past both neighbours' centres it moves two slots.
        assert_eq!(order(3, 271.0), vec![0, 1, 2, 4, 5, 3, 6, 7]);
        assert_eq!(order(5, 49.0), vec![0, 1, 2, 5, 3, 4, 6, 7]);
    }

    #[test]
    fn preview_order_ignores_a_dragged_tab_outside_the_run_and_stale_rects() {
        let run = 3..6;
        let natural: Vec<usize> = (0..8).collect();
        assert_eq!(
            FreminalGui::preview_tab_order(8, &run, Some(1), &run_rects(), Some(10.0)),
            natural,
            "a hidden tab cannot be dragged"
        );
        // Rects of tabs that left the run say nothing about it.
        let stale = vec![(0, rect_at(0.0)), (1, rect_at(110.0))];
        assert_eq!(
            FreminalGui::preview_tab_order(8, &run, Some(4), &stale, Some(10.0)),
            natural
        );
    }

    #[test]
    fn window_menu_lists_the_zoom_entries_in_order() {
        let labels: Vec<_> = ZOOM_MENU_ENTRIES.iter().map(|(label, _)| *label).collect();
        assert_eq!(labels, ["Zoom In", "Zoom Out", "Reset Zoom"]);
        let actions: Vec<_> = ZOOM_MENU_ENTRIES
            .iter()
            .map(|(_, action)| *action)
            .collect();
        assert_eq!(
            actions,
            [KeyAction::ZoomIn, KeyAction::ZoomOut, KeyAction::ZoomReset]
        );
    }

    #[test]
    fn each_zoom_entry_queues_its_action_and_zooms_the_active_pane_with_a_frame() {
        let (mut gui, mut win) = app_with_window();
        let base = gui.config.font.size;

        // Zoom in first so Zoom Out and Reset Zoom have something to undo.
        for (index, expected_size) in [(0, base + 1.0), (1, base), (0, base + 1.0), (2, base)] {
            let (_, action) = ZOOM_MENU_ENTRIES[index];
            click_zoom_entry(&gui, &mut win, index);
            assert_eq!(
                win.pending_menu_actions,
                vec![action],
                "clicking the entry queues exactly its action"
            );

            // Drain the queue the way `update()` does, then apply the
            // deferred actions the way the post-draw step does.
            let mut deferred = Vec::new();
            for queued in std::mem::take(&mut win.pending_menu_actions) {
                FreminalGui::dispatch_menu_action(&mut win, queued, &mut deferred);
            }
            assert_eq!(
                deferred,
                vec![action],
                "{action:?} goes to the deferred path"
            );
            assert_eq!(
                win.follow_up,
                FollowUpFrame::NotNeeded,
                "setup: idle window"
            );
            for queued in deferred {
                gui.apply_deferred_action(queued, &mut win, window_id());
            }
            assert_eq!(
                win.follow_up.take(),
                FollowUpFrame::Needed,
                "{action:?} requests the frame that shows it"
            );
            let effective = win
                .tabs
                .active_tab()
                .active_pane()
                .map(|pane| pane.view_state.effective_font_size(base));
            assert_eq!(effective, Some(expected_size), "{action:?}");
        }
    }
}
