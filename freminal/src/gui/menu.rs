// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use super::window_overlay::window_layer;
use super::window_overlay::{
    HeldEscape, OverlayCover, WindowOverlay, WithheldKeys, drop_space_of_press, is_typed_text,
    restore_keys, take_held_repeats, take_presses, take_presses_and_text_before,
    withhold_from_menus,
};
use egui;
use freminal_common::config::TabTitlePolicy;
use freminal_common::keybindings::KeyAction;
use freminal_common::themes::{SharedTheme, ThemePalette};
use std::borrow::Cow;

use tracing::debug;

use conv2::ConvUtil;

use super::action_applicability::{ActionApplicability, ClosePaneMenuEntry};
use super::chrome_damage::{
    ChromeSnapshotStart, RecordingDot, TabActivity, TabBadges, TabBarDragState, TabBarPopup,
    TabBarSample, TabBarTooltip, TabBellDot,
};
use super::chrome_paint::badge::{BadgeInk, count_badge};
use super::chrome_paint::close_button::{CloseInk, Reveal, close_button};
use super::chrome_paint::surface::{ChromeShape, SurfaceLook, clipped_row, item_stroke_width};
use super::chrome_paint::tab::{resting_look, tab_text_color};
use super::chrome_preview::GalleryTabState;
use super::chrome_style::ui_font_of;
use super::colors::rgb_to_color32;
use super::hover_cursor::HoverAffordance;
use super::icons::ChromeIcon;
use super::program_status_badge::ProgramStatusBadge;
use super::program_status_watch::ProgramStatusLook;
use super::select_list::focus_before_field;
use super::tab_drag::{
    CancelledPress, ChipGrab, DragDrop, DragGeometry, DragPlacement, EntryLefts, Slots,
    TAB_SLIDE_SECONDS, TabDrag, chip_grab, items_lead,
};
use super::tab_geometry::{
    GROUP_LINE_BAND, GROUP_LINE_RADIUS, GroupLineBuffers, GroupLineSegment, LineEntry, LineFloat,
    LineMember, TabGeometry, group_line_segments,
};
use super::tab_groups::{TabGroup, TabGroupId};
use super::tab_strip_entries::{
    ChipAttention, CollapsedSummary, GroupInk, StripEntries, StripEntry,
};
use super::tab_strip_layout::{TAB_MAX_WIDTH, TabStripLayout, TabWidths};
use super::tabs::{Tab, TabId, TabManager};
use super::terminal::cursor_appearance::EchoState;
use super::window::PerWindowState;
use super::{TabBarAction, TabBarOutput};
use freminal_common::tab_group::GroupCollapse;

/// The title of the "About" dialog.
pub(super) const ABOUT_TITLE: &str = "About Freminal";

/// The title of the prompt for a new layout's name.
pub(super) const SAVE_LAYOUT_TITLE: &str = "Save Layout";

/// How the overflow menu resolves a tab's name.
#[derive(Clone, Copy)]
struct OverflowStyle<'a> {
    /// The configured title policy.
    policy: TabTitlePolicy,
    /// The separator the policy joins a custom name and a title with.
    separator: &'a str,
}

/// What the overflow menu's entries and group headers are drawn from.
#[derive(Clone, Copy)]
struct OverflowLook<'a> {
    /// The proof the program-status badges were read from loaded records.
    status_look: &'a ProgramStatusLook,
    /// The theme the group headers' swatches are drawn in; `None` when the
    /// window has no groups.
    palette: Option<&'a ThemePalette>,
}

/// The side of the colour swatch in a group's header in the overflow menu.
const OVERFLOW_HEADER_SWATCH: f32 = 10.0;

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
    /// The geometry the strip is laid out and drawn in.
    geometry: TabGeometry,
}

/// Whether a tab was picked up this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabPickup {
    /// A drag of the tab started this frame.
    PickedUp,
    /// No drag started on the tab this frame.
    Idle,
}

/// What the user did to one tab this frame.
struct TabInteraction {
    /// The action the tab asks for, if any.
    action: TabBarAction,
    /// Whether the tab's right-click menu is open.
    popup: TabBarPopup,
    /// Whether the pointer is over the tab's label, which carries a tooltip.
    tooltip: TabBarTooltip,
    /// Whether a drag of the tab started.
    pickup: TabPickup,
}

impl TabInteraction {
    /// Nothing happened to the tab.
    const fn idle() -> Self {
        Self {
            action: TabBarAction::None,
            popup: TabBarPopup::Closed,
            tooltip: TabBarTooltip::Idle,
            pickup: TabPickup::Idle,
        }
    }
}

/// What drawing the tabs of the strip came to this frame.
struct StripOutcome {
    /// The action one of the tabs asks for, if any.
    action: TabBarAction,
    /// Whether a tab's right-click menu is open.
    popup: TabBarPopup,
    /// Whether the pointer is over a tab's label.
    tooltip: TabBarTooltip,
    /// The tab picked up this frame, with the rect it was drawn in.
    pickup: Option<(usize, egui::Rect)>,
    /// The group whose chip was picked up this frame, with the rect it was
    /// drawn in.
    chip_pickup: Option<(TabGroupId, egui::Rect)>,
    /// While a tab is dragged, the slot of the run the gap is in this frame:
    /// where the tab would be dropped.
    gap: Option<usize>,
    /// The rect of the chip of the group whose editor is open, when that chip
    /// is drawn: where the editor is anchored.
    editor_anchor: Option<egui::Rect>,
    /// The frames drawn, in paint order, for the group line under them. Left
    /// empty for a window without groups, which has no line to draw.
    line: Vec<LineEntry>,
}

impl StripOutcome {
    /// Nothing happened.
    const fn idle() -> Self {
        Self {
            action: TabBarAction::None,
            popup: TabBarPopup::Closed,
            tooltip: TabBarTooltip::Idle,
            pickup: None,
            chip_pickup: None,
            gap: None,
            editor_anchor: None,
            line: Vec::new(),
        }
    }

    /// Take the window's kept list of line entries to draw the frames into,
    /// emptied, when the strip has groups; a strip without groups leaves it.
    fn take_line_buffer(&mut self, win: &mut PerWindowState, entries: &StripEntries) {
        if entries.has_groups() {
            self.line = std::mem::take(&mut win.group_line_buffers.entries);
            self.line.clear();
        }
    }

    /// Fold in what the user did to one tab; the tab's rect is `rect`.
    fn absorb(&mut self, index: usize, rect: egui::Rect, interaction: TabInteraction) {
        self.popup = self.popup.either(interaction.popup);
        self.tooltip = self.tooltip.either(interaction.tooltip);
        if !matches!(interaction.action, TabBarAction::None) {
            self.action = interaction.action;
        }
        if interaction.pickup == TabPickup::PickedUp {
            self.pickup = Some((index, rect));
        }
    }
}

/// Which tab is drawn and in what state, besides the tab itself.
#[derive(Clone, Copy)]
struct TabFacts<'a> {
    /// The tab's index in the whole tab list.
    index: usize,
    /// How many tabs the window has.
    count: usize,
    /// Whether it is the active tab.
    activity: TabActivity,
    /// Whether its foreground process has switched terminal echo off.
    echo: EchoState,
    /// The badge for its active pane's most urgent program-status record.
    program_status: Option<ProgramStatusBadge>,
    /// The proof that the records the badge was read from were loaded this
    /// frame; the badge's tooltip is read from the same records.
    status_look: &'a ProgramStatusLook,
    /// What the tab's right-click menu offers about groups.
    menu: TabMenuFacts<'a>,
}

/// What the user did to a group's chip this frame.
struct ChipOutcome {
    /// The action the chip asks for, if any.
    action: TabBarAction,
    /// Whether the chip was right-clicked.
    editor: ChipEditor,
    /// Whether a drag of the chip started.
    pickup: TabPickup,
    /// Where the chip was drawn.
    rect: egui::Rect,
}

/// Whether a group chip was asked to open its editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChipEditor {
    /// The chip was right-clicked.
    Requested,
    /// It was not.
    Idle,
}

/// What [`FreminalGui::show_tab_label`] draws a tab's label from.
struct TabLabelFacts<'a> {
    /// The tab's index in the window.
    index: usize,
    /// Whether the tab is the active one or a background tab.
    activity: TabActivity,
    /// What the tab's right-click menu offers about groups.
    menu: TabMenuFacts<'a>,
    /// The tab's kept close-button room, when it answers the pointer as part
    /// of the label.
    slot: Option<egui::Response>,
}

impl<'a> TabLabelFacts<'a> {
    /// The facts for tab `index` of `activity`, with its group `menu` and the
    /// kept close-button room `slot`, if any.
    const fn new(
        index: usize,
        activity: TabActivity,
        menu: TabMenuFacts<'a>,
        slot: Option<egui::Response>,
    ) -> Self {
        Self {
            index,
            activity,
            menu,
            slot,
        }
    }
}

/// What a tab's right-click menu offers about groups.
#[derive(Clone, Copy)]
struct TabMenuFacts<'a> {
    /// Every group of the window; empty when it has none.
    groups: &'a [TabGroup],
    /// The theme the groups' swatches are drawn in; `None` when the window has
    /// no groups.
    palette: Option<&'a freminal_common::themes::ThemePalette>,
}

impl TabMenuFacts<'_> {
    /// A window without groups.
    const NONE: TabMenuFacts<'static> = TabMenuFacts {
        groups: &[],
        palette: None,
    };
}

/// The entries of the strip and the run of them the frame shows.
#[derive(Clone, Copy)]
struct ShownRun<'a> {
    /// Every entry of the strip.
    entries: &'a StripEntries,
    /// The indices of the entries that are shown: a contiguous run.
    visible: &'a std::ops::Range<usize>,
    /// The recorded badges of every tab, by tab index.
    badges: &'a [TabBadges],
}

/// The lifted entries, each at the place it has in the block that floats with
/// its left edge at `floating`.
fn float_together(
    lifted: Vec<(StripEntry, f32)>,
    floating: f32,
) -> impl Iterator<Item = (StripEntry, f32)> {
    let block_left = lifted.first().map_or(floating, |(_, left)| *left);
    lifted
        .into_iter()
        .map(move |(entry, left)| (entry, floating + (left - block_left)))
}

/// What a drag picks up.
#[derive(Debug, Clone, Copy)]
enum Lift {
    /// The tab at this index of the whole list.
    Tab(usize),
    /// A group's chip, with the group's shown tabs.
    Group(TabGroupId),
}

/// What a dragged strip is drawn from, besides the window: the id the strip's
/// widgets are scoped under, how the strip is laid out, and its entries.
#[derive(Clone, Copy)]
struct DragFrame<'a> {
    /// The id every entry's scope is derived from.
    row_id: egui::Id,
    /// The widths of the frame.
    plan: &'a TabStripPlan,
    /// The strip's entries, the run of them shown, and the recorded badges.
    shown: ShownRun<'a>,
}

/// Where a tab sits in its window.
#[derive(Debug, Clone, Copy)]
struct TabPosition {
    /// The tab's index in the whole tab list.
    index: usize,
    /// The index of the window's active tab.
    active: usize,
    /// How many tabs the window has.
    count: usize,
}

/// The size of the text on a chip: the group's name and the count of a
/// collapsed group, which share it so that they cannot drift apart.
const CHIP_TEXT_SIZE: f32 = 13.0;

/// The name of a tab's close button for screen readers.
const CLOSE_TAB: &str = "Close tab";

/// What rounding the places of a chip's items to egui's 1/32 point grid can
/// take from its name's room, in points. See [`super::FreminalGui::show_chip_name`].
const CHIP_NAME_ROUNDING: f32 = 3.0 / 32.0;

/// What a group's chip is drawn from, besides its width.
struct ChipFacts<'a> {
    /// The group's name; `None` for an unnamed group, whose chip is a dot.
    name: Option<&'a str>,
    /// The group's colours.
    ink: GroupInk,
    /// The count and attention mark of a collapsed group.
    summary: Option<CollapsedSummary>,
    /// The geometry the chip's frame has, a tab's.
    geometry: TabGeometry,
}

/// Where the dragged tab lands if it is dropped now, and what to resolve that
/// against.
struct DragLanding<'a> {
    /// The live drag.
    drag: &'a TabDrag,
    /// The slot of the run the drag's gap is in.
    gap: usize,
    /// The window's tabs.
    tabs: &'a TabManager,
    /// The strip's entries, which hold every group's colours.
    entries: &'a StripEntries,
}

/// How wide a chip is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ChipFit {
    /// As wide as its content: how a chip is measured.
    Natural,
    /// Exactly this wide, the content cut to fit: how a chip is drawn.
    Fixed(f32),
}

/// Whether a tab may take the hovered look from the pointer being over it.
///
/// While a tab is dragged, and while the bar owns the pointer after a cancelled
/// drag, the pointer passes over the neighbours: they keep their own look. Only
/// the floating tab is hovered then, which it is by being the floating tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabHover {
    /// The pointer over a background tab gives it the hovered look.
    Allowed,
    /// No tab takes a hovered look from the pointer.
    Withheld,
}

/// The tab bar's editing and dragging state, which a tab reads.
struct TabEditState<'a> {
    /// The tab being renamed, if any.
    renaming: Option<TabId>,
    /// The text of the rename editor.
    rename_buffer: &'a mut String,
    /// The tab drawn as the one being dragged, if any: the floating tab.
    dragged: Option<usize>,
    /// Whether the pointer over a tab gives it the hovered look.
    hover: TabHover,
    /// Whether the rename editor is covered.
    rename_cover: OverlayCover,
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
    /// The geometry the tab's frame has.
    geometry: TabGeometry,
}

/// How far the strip's tab width may differ from the width a drag was frozen
/// at before the drag is cancelled, in points. The width is recomputed every
/// frame from the same inputs, so only a change of the strip exceeds it.
const SAME_WIDTH_TOLERANCE: f32 = 0.5;

/// How much narrower than its uncut width a menu entry must be drawn before its
/// name counts as cut, in points. Layout rounds widths to whole pixels, so an
/// entry that fits can still come out a hair narrower than it measured.
const ENTRY_CUT_TOLERANCE: f32 = 0.5;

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
        lock: EchoState,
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
        let withheld = ui.input_mut(|input| withhold_from_menus(input, win));
        egui::MenuBar::new().style(bar_style).ui(ui, |ui| {
            self.show_menu_bar_contents(
                ui,
                win,
                window_id,
                lock,
                &mut menu_action,
                &mut any_menu_open,
            );
        });
        if any_menu_open {
            ui.input_mut(take_menu_keys);
        }
        ui.input_mut(|input| restore_keys(input, withheld));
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
        lock: EchoState,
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
        // `lock` is the value the frame recorded for damage, not a read of the
        // pane's echo state: what is drawn is then what the record says.
        let show_lock = lock == EchoState::EchoOff;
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

    /// Render the "Window" dropdown menu contents: "New Window", the zoom
    /// entries, then "Command Palette...".
    ///
    /// The zoom entries only enqueue their `KeyAction` onto
    /// `win.pending_menu_actions`; `dispatch_menu_action` forwards it to the
    /// deferred-action pipeline, so a click is applied by exactly the code the
    /// zoom keys and Ctrl + wheel reach, to the active tab, with its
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
        ui.separator();
        let palette = ui.add_enabled(
            self.applies(KeyAction::OpenCommandPalette, win),
            self.menu_button_for("Command Palette...", KeyAction::OpenCommandPalette),
        );
        if palette.clicked() {
            win.pending_menu_actions.push(KeyAction::OpenCommandPalette);
            ui.close();
        }
    }

    /// Render the "Layouts" dropdown menu contents.
    pub(super) fn show_layouts_menu(
        &mut self,
        ui: &mut egui::Ui,
        win: &mut PerWindowState,
        _window_id: super::WindowId,
    ) {
        if ui
            .add(self.menu_button_for("Save Layout", KeyAction::SaveLayout))
            .clicked()
        {
            ui.input_mut(drop_space_of_press);
            self.open_save_layout_prompt();
            ui.close();
        }

        if !self.discovered_layouts.is_empty() {
            ui.separator();
            // Clone to avoid holding an immutable borrow of `self` while
            // the loop body needs `&mut self`.
            let layouts = self.discovered_layouts.clone();
            let list = ui.unique_id();
            for summary in &layouts {
                // Named after the file, as two layouts may share a name.
                let id = list.with(("layout_entry", &summary.path));
                if named_entry(ui, id, |ui| ui.button(&summary.name)).clicked() {
                    self.queue_layout_load(win, summary);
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
                self.settings_modal.open(&self.config, families);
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
        ui.separator();
        if ui
            .add(self.menu_button_for("Reset Terminal", KeyAction::ResetTerminal))
            .clicked()
        {
            win.pending_menu_actions.push(KeyAction::ResetTerminal);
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

    /// Whether the menu entry for `action` is enabled: whether invoking it
    /// now would do something.
    fn applies(&self, action: KeyAction, win: &PerWindowState) -> bool {
        self.action_applicability(action, win) == ActionApplicability::Applies
    }

    /// Render the "Session" dropdown menu contents.
    ///
    /// Contains recording controls.  The toggle label reflects current
    /// state: "Start Recording" when idle, "Stop Recording" when active.
    /// When a recording is in progress, the destination path is shown as
    /// a dimmed, non-interactive line below the toggle so the user can
    /// see where the file is being written.
    pub(super) fn show_session_menu(&mut self, ui: &mut egui::Ui, win: &mut PerWindowState) {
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
            self.request_recording_toggle();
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
        // Re-reads the config files startup read and applies every change
        // live. See `FreminalGui::reload_config_from_disk` for behaviour. The
        // file check runs only while this menu is open.
        let reload_enabled = self.applies(KeyAction::ReloadConfig, win);
        let reload_resp = ui.add_enabled(
            reload_enabled,
            self.menu_button_for("Reload Config", KeyAction::ReloadConfig),
        );
        if reload_resp.clicked() {
            win.pending_menu_actions.push(KeyAction::ReloadConfig);
            ui.close();
        }
        if !reload_enabled {
            reload_resp.on_disabled_hover_text(super::settings_dispatch::NO_CONFIG_FILE);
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
        let layer = window_layer(ABOUT_TITLE);
        egui::Window::new(ABOUT_TITLE)
            .id(layer.id)
            .order(layer.order)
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
    /// "New Tab with Preset..." has none: it queues its `KeyAction` onto
    /// `win.pending_menu_actions`, as the Edit menu's entries do.
    pub(super) fn show_tab_menu(
        &self,
        ui: &mut egui::Ui,
        win: &mut PerWindowState,
    ) -> TabBarAction {
        if ui
            .add(self.menu_button_for("New Tab", KeyAction::NewTab))
            .clicked()
        {
            ui.close();
            return TabBarAction::NewTab;
        }

        if ui
            .add_enabled(
                self.applies(KeyAction::NewTabWithPreset, win),
                self.menu_button_for("New Tab with Preset...", KeyAction::NewTabWithPreset),
            )
            .clicked()
        {
            win.pending_menu_actions.push(KeyAction::NewTabWithPreset);
            ui.close();
        }

        let active = win.tabs.active_index();
        if ui
            .add_enabled(
                self.applies(KeyAction::CloseTab, win),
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
            ui.close();
            return TabBarAction::NextTab;
        }

        if ui
            .add(self.menu_button_for("Previous Tab", KeyAction::PrevTab))
            .clicked()
        {
            ui.close();
            return TabBarAction::PrevTab;
        }

        ui.separator();

        let active_group = win.tabs.active_tab().group();
        if ui
            .add(self.menu_button_for("Add Tab to New Group", KeyAction::AddTabToNewGroup))
            .clicked()
        {
            ui.input_mut(drop_space_of_press);
            ui.close();
            return TabBarAction::AddToNewGroup(active);
        }

        if ui
            .add_enabled(
                self.applies(KeyAction::RemoveTabFromGroup, win),
                self.menu_button_for("Remove Tab from Group", KeyAction::RemoveTabFromGroup),
            )
            .clicked()
        {
            ui.close();
            return TabBarAction::RemoveFromGroup(active);
        }

        let collapse = ui.add_enabled(
            self.applies(KeyAction::ToggleTabGroupCollapsed, win),
            self.menu_button_for("Collapse Tab's Group", KeyAction::ToggleTabGroupCollapsed),
        );
        if let Some(group) = active_group
            && collapse.clicked()
        {
            ui.close();
            return TabBarAction::ToggleGroupCollapsed(group);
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

        if ui
            .add_enabled(
                ClosePaneMenuEntry::of(win) == ClosePaneMenuEntry::Offered,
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

        if ui
            .add_enabled(
                self.applies(KeyAction::ZoomPane, win),
                self.menu_button_for(zoom_label, KeyAction::ZoomPane),
            )
            .clicked()
        {
            win.tabs.active_tab_mut().toggle_zoom();
            ui.close();
        }

        ui.separator();

        if ui
            .add_enabled(
                self.applies(KeyAction::SwitchPreset, win),
                self.menu_button_for("Switch Preset...", KeyAction::SwitchPreset),
            )
            .clicked()
        {
            win.pending_menu_actions.push(KeyAction::SwitchPreset);
            ui.close();
        }
    }

    /// What follows the strip and its menus: a menu left open takes the
    /// frame's `Enter` and `Escape`, the keys kept from the menus are put back,
    /// and the group editor is drawn under its chip. A name the editor commits
    /// becomes `action` unless the strip already asked for one, in which case
    /// the model takes it directly. Returns whether anything is open.
    fn show_after_strip(
        &self,
        ui: &egui::Ui,
        win: &mut PerWindowState,
        mut popup: TabBarPopup,
        withheld: WithheldKeys,
        editor_anchor: Option<egui::Rect>,
        action: &mut TabBarAction,
    ) -> TabBarPopup {
        if popup == TabBarPopup::Open {
            ui.input_mut(take_menu_keys);
        }
        ui.input_mut(|input| restore_keys(input, withheld));
        let editor = self.show_group_editor(ui, win, editor_anchor);
        popup = popup.either(editor.popup);
        editor.fold_into(win, action);
        popup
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
    /// file-manager rename UX). A rename of a tab the strip does not draw
    /// (it moved into the overflow menu, or was closed) is cancelled.
    ///
    /// Dragging a tab works like a browser's. The picked-up tab floats and
    /// follows the pointer horizontally, held inside the strip, and its slot
    /// is an empty gap. A neighbour slides into the gap when the floating
    /// tab's centre crosses the midpoint between the two slots, so the gap is
    /// always under the floating tab (see [`super::tab_drag`]). Releasing the
    /// primary button drops the tab into the gap, wherever the pointer is,
    /// with one [`TabBarAction::Reorder`] unless the gap is where the tab
    /// started; Escape cancels the drag and the tab returns to its slot.
    /// Nothing is reordered while the drag goes on.
    ///
    /// In a window with groups the chips are among the slots, each at the
    /// width it had at pickup, and the gap moves among the places between
    /// them; the drop is a reorder like any other, and the tab list gives the
    /// tab the group of its new neighbours. A chip cannot be dragged, and
    /// stays where it is drawn. A change to the strip's chips (a group made,
    /// removed, collapsed or expanded) cancels the drag, as a change to its
    /// tabs does.
    ///
    /// Returns what the user did (if anything), whether a popup the bar
    /// opened (a tab's right-click menu or the overflow menu) is expanded this
    /// frame, whether the pointer is over a widget that carries a tooltip (a
    /// tab's label or the overflow button), and whether a tab is being
    /// dragged.
    ///
    /// The program-status badges are read from the records `status_look`
    /// proves were loaded this frame.
    pub(super) fn show_tab_bar(
        &self,
        win: &mut PerWindowState,
        ui: &mut egui::Ui,
        status_look: &ProgramStatusLook,
        sampled: ChromeSnapshotStart,
    ) -> TabBarOutput {
        // The strip draws each tab's lock as the frame's sample recorded it, so
        // it cannot show one the record does not hold. Drawing needs the whole
        // window mutably, so the badges are moved out for it. They are put back
        // here, whatever the drawing does, because the next frame compares
        // against them.
        let badges = std::mem::take(&mut win.chrome_tab_bar_sample_mut(sampled).tab_badges);
        let output = self.draw_tab_bar(win, ui, status_look, &badges);
        win.chrome_tab_bar_sample_mut(sampled).tab_badges = badges;
        output
    }

    /// [`Self::show_tab_bar`] with the recorded `badges` in hand, one per tab.
    fn draw_tab_bar(
        &self,
        win: &mut PerWindowState,
        ui: &mut egui::Ui,
        status_look: &ProgramStatusLook,
        badges: &[TabBadges],
    ) -> TabBarOutput {
        // What the strip draws, which entries of it are shown, and how wide
        // the tabs are. When entries overflow, the room of the overflow button
        // is taken out of the strip.
        self.tab_geometry().apply_spacing(ui);
        let (entries, plan) = self.plan_strip(ui, win, status_look);
        let visible = plan.layout.visible();
        Self::cancel_stale_drag(ui, win, &entries, &visible, plan.tab_width);
        Self::cancel_rename_of_undrawn_tab(win, &entries, &visible);

        // Whether the frame starts mid-drag, after the drag was cancelled if
        // it could not go on. The run the drag began with is frozen, so a
        // frame mid-drag leaves the sticky run start alone.
        let mid_drag = win.dragging_tab.is_some();
        let mut dragging = win.dragging_tab.take();
        let released = ui.input(|i| i.pointer.primary_released());
        // The bar's menus draw with a prompt's keys kept out of the input.
        let withheld = ui.input_mut(|input| withhold_from_menus(input, win));
        let shown = ShownRun {
            entries: &entries,
            visible: &visible,
            badges,
        };

        let mut line = Vec::new();
        let row = ui.horizontal(|ui| {
            let row_id = ui.scope_id();
            let strip = match dragging.as_mut() {
                Some(drag) => {
                    let frame = DragFrame {
                        row_id,
                        plan: &plan,
                        shown,
                    };
                    self.show_dragged_strip(ui, win, frame, drag, status_look)
                }
                None => self.show_natural_strip(ui, win, row_id, &plan, shown, status_look),
            };
            let StripOutcome {
                mut action,
                mut popup,
                mut tooltip,
                pickup,
                chip_pickup,
                gap,
                editor_anchor,
                line: strip_line,
            } = strip;
            line = strip_line;

            // The overflow button (when tabs overflow) and the "+" button,
            // under an id of their own for the same reason each tab has
            // one.
            let end_scope = egui::UiBuilder::new().scope_id(row_id.with("tab_strip_end"));
            let end = ui
                .scope_builder(end_scope, |ui| {
                    self.show_strip_end(
                        ui,
                        &win.tabs,
                        &plan.layout,
                        status_look,
                        self.overflow_palette(win, &plan.layout).as_deref(),
                    )
                })
                .inner;
            popup = popup.either(end.popup);
            tooltip = tooltip.either(end.tooltip);
            if !matches!(end.action, TabBarAction::None) {
                action = end.action;
            }
            popup = self.show_after_strip(ui, win, popup, withheld, editor_anchor, &mut action);

            // Resolve the drag. A release drops the tab into the gap, in
            // one reorder with indices into the whole tab list, and does
            // so whether or not the pointer is over the strip.
            match dragging.take() {
                Some(drag) if released => {
                    // The frame that drops the tab still drew the drag
                    // (the drop is only known at its end), so the frame
                    // that draws the tabs in their places must follow,
                    // whether or not the drop reorders anything.
                    ui.ctx().request_repaint();
                    if let Some(gap) = gap {
                        action = Self::drop_action(&drag, gap);
                    }
                }
                Some(drag) => win.dragging_tab = Some(drag),
                None => {
                    // A pickup and a release never share a frame: egui
                    // does not start a drag on a release frame. A later
                    // egui upgrade should re-check this.
                    let lift = pickup
                        .map(|(from, rect)| (Lift::Tab(from), rect))
                        .or_else(|| chip_pickup.map(|(group, rect)| (Lift::Group(group), rect)));
                    if let Some((lift, rect)) = lift {
                        win.dragging_tab =
                            Self::begin_drag(ui, &win.tabs, row_id, &plan, shown, lift, rect);
                    }
                }
            }

            // `Dragging` on every frame that drew the drag: one that began
            // with a drag live (the frame of the drop included, which
            // still draws the floating tab) or that picked a tab up. The
            // frame after the drop then reports `Idle`, the change that
            // makes it present the tabs back in their slots. A frame that
            // cancelled the drag before drawing drew the tabs in place,
            // but while its press is still down it reports the drag too,
            // so the terminal stays out of the rest of the press.
            let drew_drag = mid_drag || win.dragging_tab.is_some();
            if drew_drag {
                // The one writer of the drag's cursor, on every frame of
                // it: the pickup, the frames in between, and the drop
                // (egui no longer calls the label dragged on the frame of
                // the release). The pane abstains while the drag is
                // reported, and a cancelled drag writes nothing.
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
            let owns_pointer = drew_drag || win.cancelled_press == CancelledPress::Held;
            TabBarOutput {
                action,
                popup,
                tooltip,
                drag: if owns_pointer {
                    TabBarDragState::Dragging
                } else {
                    TabBarDragState::Idle
                },
            }
        });
        Self::draw_kept_group_line(ui, win, row.response.rect, line);

        // Remember where the run of shown tabs began, so that the next frame
        // keeps it there while it still holds the active tab.
        if !mid_drag {
            win.tab_strip_start = visible.start;
        }
        // Keep the lists a grouped strip was built in, for the next frame.
        if let Some(buffers) = entries.into_buffers() {
            win.tab_strip_buffers = buffers;
        }
        row.inner
    }

    /// What the strip draws this frame, with its chips measured, and how it is
    /// laid out in the room `ui` has.
    ///
    /// A grouped strip is built in the window's `tab_strip_buffers`, which
    /// are moved into the entries here and moved back by
    /// [`Self::show_tab_bar`] at the end of the frame; a window without
    /// groups leaves them where they are.
    fn plan_strip(
        &self,
        ui: &mut egui::Ui,
        win: &mut PerWindowState,
        status_look: &ProgramStatusLook,
    ) -> (StripEntries, TabStripPlan) {
        let mut spare = std::mem::take(&mut win.tab_strip_buffers);
        let mut entries = {
            let win = &*win;
            StripEntries::build(
                &win.tabs,
                status_look,
                || self.chrome_palette(win),
                || std::mem::take(&mut spare),
            )
        };
        // Whatever the build left (everything, for a window without groups)
        // goes back where it was.
        win.tab_strip_buffers = spare;
        let win = &*win;
        let geometry = self.tab_geometry();
        entries.measure_chips(geometry.gap(ui), |chip| {
            Self::measure_group_chip(ui, geometry, &win.tabs, chip)
        });
        let active_item = entries.item_of_tab(win.tabs.active_index()).unwrap_or(0);
        let plan = Self::tab_strip_plan_with_overflow(
            ui,
            geometry,
            &entries,
            active_item,
            win.tab_strip_start,
        );
        (entries, plan)
    }

    /// The geometry the tab bar is drawn in under the current style profile.
    pub(super) const fn tab_geometry(&self) -> TabGeometry {
        TabGeometry::of(self.gui_theme.profile)
    }

    /// The text and sizing every tab of the frame is drawn with.
    fn tab_label_style(&self, plan: &TabStripPlan) -> TabLabelStyle<'_> {
        TabLabelStyle {
            policy: self.config.tab_title.policy,
            separator: &self.config.tab_title.separator,
            width: plan.tab_width,
            geometry: plan.geometry,
        }
    }

    /// Draw the shown entries, the chips and tabs of `shown` (the strip's
    /// entries and the run of them that is shown), side by side in the
    /// horizontal layout of `ui`, a divider between each two.
    fn show_natural_strip(
        &self,
        ui: &mut egui::Ui,
        win: &mut PerWindowState,
        row_id: egui::Id,
        plan: &TabStripPlan,
        shown: ShownRun<'_>,
        status_look: &ProgramStatusLook,
    ) -> StripOutcome {
        let ShownRun {
            entries,
            visible,
            badges,
        } = shown;
        let count = win.tabs.tab_count();
        let active = win.tabs.active_index();
        let renaming = win.renaming_tab;
        let style = self.tab_label_style(plan);
        let mut outcome = StripOutcome::idle();
        outcome.take_line_buffer(win, entries);
        // The theme the groups' swatches in a tab's menu are drawn in, read
        // only when the window has groups.
        let menu_palette = (!win.tabs.groups().is_empty()).then(|| self.chrome_palette(win));
        // After a cancelled drag the bar owns the pointer until the button
        // comes up, and no tab is hovered by it.
        let hover = match win.cancelled_press {
            CancelledPress::Held => TabHover::Withheld,
            CancelledPress::Clear => TabHover::Allowed,
        };

        for (run_pos, item) in visible.clone().enumerate() {
            if run_pos > 0 {
                Self::tab_separator(ui, plan.geometry);
            }
            match entries.entry(item) {
                Some(StripEntry::Tab { index, ink }) => {
                    let Some(tab) = win.tabs.iter().nth(index) else {
                        continue;
                    };
                    let position = TabPosition {
                        index,
                        active,
                        count,
                    };
                    let mut facts = Self::tab_facts(tab, position, status_look, badges);
                    facts.menu = TabMenuFacts {
                        groups: win.tabs.groups(),
                        palette: menu_palette.as_deref(),
                    };
                    let rename_cover = self.dialog_cover(win, WindowOverlay::TabRenameEditor);
                    let mut edit = TabEditState {
                        renaming,
                        rename_cover,
                        rename_buffer: &mut win.rename_buffer,
                        dragged: None,
                        hover,
                    };
                    let (interaction, rect) =
                        Self::show_strip_tab(ui, row_id, tab, facts, &mut edit, &style, None);
                    outcome.absorb(index, rect, interaction);
                    if entries.has_groups() {
                        outcome.line.push(LineEntry {
                            member: Self::line_member(tab, ink),
                            frame: rect,
                            float: LineFloat::Placed,
                        });
                    }
                }
                Some(chip @ StripEntry::Chip { group, width, .. }) => {
                    if let Some(facts) = Self::chip_facts(&win.tabs, chip, plan.geometry) {
                        let grab = chip_grab(entries, visible, chip, &win.tabs);
                        let shown = Self::show_group_chip(ui, row_id, group, &facts, width, grab);
                        outcome.line.push(Self::chip_line_entry(
                            chip,
                            shown.rect,
                            LineFloat::Placed,
                        ));
                        if !matches!(shown.action, TabBarAction::None) {
                            outcome.action = shown.action;
                        }
                        if shown.pickup == TabPickup::PickedUp {
                            outcome.chip_pickup = Some((group, shown.rect));
                        }
                        if shown.editor == ChipEditor::Requested {
                            let name = facts.name.unwrap_or_default().to_owned();
                            win.open_group_editor(group, &name);
                        }
                        if win.group_editor.as_ref().is_some_and(|e| e.group == group) {
                            outcome.editor_anchor = Some(shown.rect);
                        }
                    }
                }
                None => {}
            }
        }
        outcome
    }

    /// Draw the shown entries while one tab is dragged, at absolute slots.
    ///
    /// The strip's whole rect is allocated once, so that what follows it lays
    /// out exactly as it does when no tab is dragged. Each entry but the
    /// dragged tab sits in its slot, sliding to it over [`TAB_SLIDE_SECONDS`];
    /// the slot the dragged tab left is empty or holds the neighbour that
    /// moved into it. The dragged tab is drawn last, so it is above the
    /// others, at the pointer, held inside the strip.
    ///
    /// Every entry keeps the scope id it has outside a drag, so the label egui
    /// is dragging keeps its widget id and the drag goes on. A chip is only
    /// painted: it takes no clicks while a tab is dragged.
    fn show_dragged_strip(
        &self,
        ui: &mut egui::Ui,
        win: &mut PerWindowState,
        frame: DragFrame<'_>,
        drag: &mut TabDrag,
        status_look: &ProgramStatusLook,
    ) -> StripOutcome {
        let (row_id, plan) = (frame.row_id, frame.plan);
        let ShownRun {
            entries, badges, ..
        } = frame.shown;
        let count = win.tabs.tab_count();
        let active = win.tabs.active_index();
        let renaming = win.renaming_tab;
        let style = self.tab_label_style(plan);
        let run_len = drag.run.len();

        let (_, strip) = ui.allocate_space(egui::vec2(drag.strip_width(), drag.height));
        let slots = Slots {
            left: strip.left(),
            ..drag.slots
        };
        if let Some(pos) = ui.input(|i| i.pointer.latest_pos()) {
            drag.pointer_x = pos.x;
        }
        let DragPlacement {
            floating_left: floating,
            gap,
        } = drag.placement(strip.left());
        let lefts = drag.lefts(slots, gap);
        let size = egui::vec2(slots.width, drag.height);

        Self::draw_strip_dividers(ui, plan.geometry, strip, slots, &lefts, run_len);

        let placements = Self::dragged_placements(ui, &win.tabs, &frame, drag, (&lefts, floating));

        let mut outcome = StripOutcome::idle();
        outcome.take_line_buffer(win, entries);
        outcome.gap = Some(gap);
        for (entry, left) in placements {
            match entry {
                StripEntry::Tab { index, ink } => {
                    let Some(tab) = win.tabs.iter().nth(index) else {
                        continue;
                    };
                    let position = TabPosition {
                        index,
                        active,
                        count,
                    };
                    let facts = Self::tab_facts(tab, position, status_look, badges);
                    let rename_cover = self.dialog_cover(win, WindowOverlay::TabRenameEditor);
                    let mut edit = TabEditState {
                        renaming,
                        rename_cover,
                        rename_buffer: &mut win.rename_buffer,
                        dragged: drag.carries_tab(index).then_some(index),
                        hover: TabHover::Withheld,
                    };
                    let place = egui::Rect::from_min_size(egui::pos2(left, strip.top()), size);
                    let (interaction, rect) = Self::show_strip_tab(
                        ui,
                        row_id,
                        tab,
                        facts,
                        &mut edit,
                        &style,
                        Some(place),
                    );
                    outcome.absorb(index, rect, interaction);
                    if entries.has_groups() {
                        let landing = DragLanding {
                            drag,
                            gap,
                            tabs: &win.tabs,
                            entries,
                        };
                        outcome.line.push(LineEntry {
                            member: Self::dragged_line_member(&landing, (index, tab, ink)),
                            frame: rect,
                            float: Self::line_float(drag, entry),
                        });
                    }
                }
                StripEntry::Chip { group, width, .. } => {
                    let place = egui::Rect::from_min_size(
                        egui::pos2(left, strip.top()),
                        egui::vec2(width, drag.height),
                    );
                    if let Some(rect) =
                        Self::paint_dragged_chip(ui, win, row_id, plan.geometry, entry, place)
                    {
                        let float = Self::line_float(drag, entry);
                        outcome.line.push(Self::chip_line_entry(entry, rect, float));
                        if win.group_editor.as_ref().is_some_and(|e| e.group == group) {
                            outcome.editor_anchor = Some(rect);
                        }
                    }
                }
            }
        }
        outcome
    }

    /// Where each entry of the dragged run goes: its slot, reached by sliding
    /// there, with the lifted tab or block last so that it is drawn above the
    /// others and at `floating`. `lefts` has the slots.
    fn dragged_placements(
        ui: &egui::Ui,
        tabs: &TabManager,
        frame: &DragFrame<'_>,
        drag: &TabDrag,
        (lefts, floating): (&EntryLefts, f32),
    ) -> Vec<(StripEntry, f32)> {
        let run_len = drag.run.len();
        let mut placements: Vec<(StripEntry, f32)> = Vec::with_capacity(run_len);
        let mut lifted = Vec::new();
        for run_pos in 0..run_len {
            let Some(entry) = frame.shown.entries.entry(drag.run.start + run_pos) else {
                continue;
            };
            let slide = match entry {
                StripEntry::Tab { index, .. } if drag.carries_tab(index) => {
                    lifted.push((entry, lefts.of(run_pos)));
                    continue;
                }
                StripEntry::Chip { group, .. } if drag.carries_chip(group) => {
                    lifted.push((entry, lefts.of(run_pos)));
                    continue;
                }
                StripEntry::Tab { index, .. } => {
                    let Some(tab) = tabs.iter().nth(index) else {
                        continue;
                    };
                    frame.row_id.with(("tab_slide", tab.id))
                }
                StripEntry::Chip { group, .. } => frame.row_id.with(("chip_slide", group)),
            };
            let left =
                ui.ctx()
                    .animate_value_with_time(slide, lefts.of(run_pos), TAB_SLIDE_SECONDS);
            placements.push((entry, left));
        }
        placements.extend(float_together(lifted, floating));
        placements
    }

    /// Whether `entry` floats with the pointer while `drag` is live, for the
    /// group line.
    fn line_float(drag: &TabDrag, entry: StripEntry) -> LineFloat {
        let carried = match entry {
            StripEntry::Tab { index, .. } => drag.carries_tab(index),
            StripEntry::Chip { group, .. } => drag.carries_chip(group),
        };
        if carried {
            LineFloat::Floating
        } else {
            LineFloat::Placed
        }
    }

    /// Paint the chip `entry` in `place` while a drag is live. Returns where
    /// it was drawn, or `None` if the window no longer has the group.
    fn paint_dragged_chip(
        ui: &mut egui::Ui,
        win: &PerWindowState,
        row_id: egui::Id,
        geometry: TabGeometry,
        entry: StripEntry,
        place: egui::Rect,
    ) -> Option<egui::Rect> {
        let StripEntry::Chip { group, .. } = entry else {
            return None;
        };
        let facts = Self::chip_facts(&win.tabs, entry, geometry)?;
        Some(Self::paint_chip_at(ui, row_id, group, &facts, place))
    }

    /// Draw one tab under an id of its own, so that its widgets (and a menu
    /// open on it) keep their identity whatever is drawn before it: the probes
    /// that size the buttons, the tabs the strip leaves out, an overflow
    /// button that appears, or the tab moving between the horizontal layout
    /// and a slot of a drag. With `place`, the tab is laid out in that rect.
    fn show_strip_tab(
        ui: &mut egui::Ui,
        row_id: egui::Id,
        tab: &Tab,
        facts: TabFacts<'_>,
        edit: &mut TabEditState<'_>,
        style: &TabLabelStyle<'_>,
        place: Option<egui::Rect>,
    ) -> (TabInteraction, egui::Rect) {
        let scope = egui::UiBuilder::new().scope_id(row_id.with(("tab", tab.id)));
        match place {
            // A tab at a place of its own takes no room in the layout: the
            // strip was allocated whole.
            Some(rect) => {
                let mut tab_ui = ui.new_child(scope.max_rect(rect));
                Self::show_single_tab(&mut tab_ui, tab, facts, edit, style)
            }
            None => {
                ui.scope_builder(scope, |ui| {
                    Self::show_single_tab(ui, tab, facts, edit, style)
                })
                .inner
            }
        }
    }

    /// Paint group `group`'s chip in `place`, which is as wide as the chip, with
    /// no room taken in the layout and no click taken: how a chip is drawn
    /// while a tab is dragged. It is under the id it has outside a drag.
    /// Returns where it was drawn.
    fn paint_chip_at(
        ui: &mut egui::Ui,
        row_id: egui::Id,
        group: TabGroupId,
        facts: &ChipFacts<'_>,
        place: egui::Rect,
    ) -> egui::Rect {
        let scope = egui::UiBuilder::new().scope_id(row_id.with(("group_chip", group)));
        let mut chip_ui = ui.new_child(scope.max_rect(place));
        Self::paint_group_chip(&mut chip_ui, facts, ChipFit::Fixed(place.width())).rect
    }

    /// Draw the dividers between the slots of a dragged strip, where the
    /// horizontal layout draws them: in the middle of the gap between two
    /// entries. `lefts` says where the entries are, and `slots` has the gap.
    fn draw_strip_dividers(
        ui: &egui::Ui,
        geometry: TabGeometry,
        strip: egui::Rect,
        slots: Slots,
        lefts: &EntryLefts,
        run_len: usize,
    ) {
        // Pills have no dividers.
        if geometry.shape() == ChromeShape::Soft {
            return;
        }
        let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
        let half_height = ui.spacing().interact_size.y / 2.0;
        let half_gap = (slots.pitch - slots.width) / 2.0;
        lefts.for_each_slot_after_the_first(run_len, |slot_left| {
            ui.painter().vline(
                slot_left - half_gap,
                (strip.center().y - half_height)..=(strip.center().y + half_height),
                stroke,
            );
        });
    }

    /// What dropping `drag` with the gap in slot `gap` does.
    fn drop_action(drag: &TabDrag, gap: usize) -> TabBarAction {
        match drag.drop_of(gap) {
            Some(DragDrop::Tab { to }) => TabBarAction::Reorder {
                from: drag.from,
                to,
            },
            Some(DragDrop::Group { group, to }) => TabBarAction::MoveGroup { group, to },
            None => TabBarAction::None,
        }
    }

    /// Start a drag of `lift` (a tab, or a group's chip with its shown tabs),
    /// drawn in `rect` in the horizontal layout. `None` if the strip does not
    /// draw it in the run it shows, or the chip is one that is refused.
    ///
    /// The slots are frozen as they are now, a chip at the width it is drawn
    /// at. The slide positions are reset to them, so that no slide left over
    /// from an earlier drag, or from a strip of another width, plays when this
    /// drag starts: an entry is where it is.
    fn begin_drag(
        ui: &egui::Ui,
        tabs: &TabManager,
        row_id: egui::Id,
        plan: &TabStripPlan,
        shown: ShownRun<'_>,
        lift: Lift,
        rect: egui::Rect,
    ) -> Option<TabDrag> {
        let ShownRun {
            entries, visible, ..
        } = shown;
        let (geometry, from) = match lift {
            Lift::Tab(from) => (DragGeometry::freeze(entries, visible, from, tabs)?, from),
            Lift::Group(group) => (
                DragGeometry::freeze_block(entries, visible, group, tabs)?,
                tabs.group_tab_indices(group)?.start,
            ),
        };
        let spacing = plan.geometry.gap(ui);
        let pitch = plan.tab_width + spacing;
        let strip_left = match &geometry {
            DragGeometry::Tabs => {
                let run_pos = from.saturating_sub(visible.start);
                (-pitch).mul_add(run_pos.approx_as::<f32>().unwrap_or(f32::MAX), rect.left())
            }
            DragGeometry::Items {
                entries: frozen,
                from_pos,
            } => rect.left() - items_lead(frozen, *from_pos, plan.tab_width, spacing),
            DragGeometry::Block {
                entries: frozen,
                lifted,
                ..
            } => rect.left() - items_lead(frozen, lifted.start, plan.tab_width, spacing),
        };
        let slots = Slots {
            left: strip_left,
            width: plan.tab_width,
            pitch,
        };
        // The press, not the pointer now: the pointer has already travelled
        // the distance egui waits for before it calls a press a drag.
        let pointer = ui.input(|i| (i.pointer.press_origin(), i.pointer.latest_pos()));
        let press_x = pointer.0.map_or_else(|| rect.center().x, |pos| pos.x);
        let run_ids = match geometry {
            DragGeometry::Tabs => tabs
                .iter()
                .skip(visible.start)
                .take(visible.len())
                .map(|tab| tab.id)
                .collect(),
            DragGeometry::Items { .. } | DragGeometry::Block { .. } => Vec::new(),
        };
        let drag = TabDrag {
            from,
            grab_offset: press_x - rect.left(),
            run: visible.clone(),
            run_ids,
            slots,
            geometry,
            height: rect.height(),
            pointer_x: pointer.1.map_or(press_x, |pos| pos.x),
        };
        let home = drag.lefts(slots, drag.start_slot());
        for run_pos in 0..visible.len() {
            let slide = match entries.entry(visible.start + run_pos) {
                Some(StripEntry::Tab { index, .. }) => tabs
                    .iter()
                    .nth(index)
                    .map(|tab| row_id.with(("tab_slide", tab.id))),
                Some(StripEntry::Chip { group, .. }) => Some(row_id.with(("chip_slide", group))),
                None => None,
            };
            if let Some(slide) = slide {
                ui.ctx()
                    .animate_value_with_time(slide, home.of(run_pos), 0.0);
            }
        }
        Some(drag)
    }

    /// The state tab `index` of `count` is drawn in, `active` being the
    /// window's active tab.
    fn tab_facts<'a>(
        tab: &Tab,
        position: TabPosition,
        status_look: &'a ProgramStatusLook,
        badges: &[TabBadges],
    ) -> TabFacts<'a> {
        let TabPosition {
            index,
            active,
            count,
        } = position;
        let activity = if index == active {
            TabActivity::Active
        } else {
            TabActivity::Background
        };
        TabFacts {
            index,
            count,
            activity,
            echo: badges
                .get(index)
                .map_or(EchoState::Normal, |badge| badge.lock),
            program_status: TabBarSample::program_status_of(tab, status_look),
            status_look,
            menu: TabMenuFacts::NONE,
        }
    }

    /// End a drag that cannot continue: Escape was pressed, the primary button
    /// is no longer held, or the strip changed under the drag. What cancels it
    /// is a change to the run's tabs (their ids: a tab was added, closed or
    /// moved; the drag follows ids, not indices), to its chips (a group was
    /// made, removed, collapsed or expanded, or a chip's width changed), to
    /// the shown range, or to the tab width (the window was resized). A drag
    /// whose release was missed (the
    /// button was let go outside the window) would otherwise leave a tab
    /// floating after the pointer.
    ///
    /// The frame in which the button is released still counts as held: that
    /// frame resolves the drop. A cancelled drag reorders nothing: the tabs are
    /// drawn in their own slots from this frame on. When the button is still
    /// down at the cancel, the press is remembered in `win.cancelled_press`
    /// until it comes up.
    fn cancel_stale_drag(
        ui: &egui::Ui,
        win: &mut PerWindowState,
        entries: &StripEntries,
        visible: &std::ops::Range<usize>,
        tab_width: f32,
    ) {
        let down = ui.input(|i| i.pointer.primary_down());
        if !down {
            win.cancelled_press = CancelledPress::Clear;
        }
        let Some(drag) = &win.dragging_tab else {
            return;
        };
        // A prompt ranks above the drag, so with one open `Escape` is its.
        let escaped = !win.consent.is_open() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        if escaped {
            ui.input_mut(|input| take_presses(input, egui::Key::Escape));
        }
        let held = down || ui.input(|i| i.pointer.primary_released());
        let same_entries = match &drag.geometry {
            // A drag frozen to a run of tabs alone runs over a strip where an
            // entry is a tab. A window that has groups is not one, so a drag
            // that was live when the first group appeared cannot go on.
            DragGeometry::Tabs => {
                !entries.has_groups()
                    && win
                        .tabs
                        .iter()
                        .skip(drag.run.start)
                        .take(drag.run.len())
                        .map(|tab| tab.id)
                        .eq(drag.run_ids.iter().copied())
            }
            // One frozen with chips goes on while each of its entries is
            // still what the strip draws: the same tabs, and the same groups'
            // chips, collapsed or expanded as they were, and no wider.
            DragGeometry::Items { .. } | DragGeometry::Block { .. } => {
                drag.follows(entries, &win.tabs, SAME_WIDTH_TOLERANCE)
            }
        };
        let same_strip = same_entries
            && drag.run == *visible
            && (drag.slots.width - tab_width).abs() <= SAME_WIDTH_TOLERANCE
            && (matches!(drag.geometry, DragGeometry::Block { .. })
                || entries.is_drawn(drag.from, visible));
        if escaped || !held || !same_strip {
            win.dragging_tab = None;
            if down {
                win.cancelled_press = CancelledPress::Held;
            }
        }
    }

    /// Cancel the rename of a tab this frame does not draw: one in the overflow
    /// menu rather than in the strip, or one that no longer exists. Its inline
    /// editor is not drawn, so the rename could not be finished or cancelled,
    /// while a rename in progress keeps keyboard input away from the terminal.
    ///
    /// A tab hidden in a collapsed group is not drawn either. `visible` is the
    /// run of `entries` the frame shows.
    fn cancel_rename_of_undrawn_tab(
        win: &mut PerWindowState,
        entries: &StripEntries,
        visible: &std::ops::Range<usize>,
    ) {
        let Some(renaming) = win.renaming_tab else {
            return;
        };
        let drawn = win
            .tabs
            .iter()
            .position(|tab| tab.id == renaming)
            .is_some_and(|index| entries.is_drawn(index, visible));
        if !drawn {
            win.renaming_tab = None;
            win.rename_buffer.clear();
        }
    }

    /// Close the bar's editors when the tab bar is not drawn this frame (one
    /// tab and `show_single_tab` off): cancel any rename, and close the group
    /// editor, keeping the name typed into it. The editors live in the bar, so
    /// with the bar hidden they could be neither finished nor cancelled, while
    /// they keep keyboard input away from the terminal. No tab is drawn.
    pub(super) fn close_editors_of_hidden_tab_bar(win: &mut PerWindowState) {
        // The group editor lives in the bar too.
        win.close_group_editor();
        if win.renaming_tab.is_some() {
            win.renaming_tab = None;
            win.rename_buffer.clear();
        }
    }

    /// Draw the divider between tabs, one item-spacing wide so that
    /// [`TabGeometry::gap`] is exact. (egui's own separator width is a fixed
    /// constant that does not follow the spacing.) Pills have no divider.
    fn tab_separator(ui: &mut egui::Ui, geometry: TabGeometry) {
        if geometry.shape() == ChromeShape::Soft {
            return;
        }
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
        geometry: TabGeometry,
        entries: &StripEntries,
        active_item: usize,
        start_hint: usize,
    ) -> TabStripPlan {
        let plan = Self::tab_strip_plan(ui, geometry, entries, active_item, start_hint, 0.0);
        if !plan.layout.has_overflow() {
            return plan;
        }
        let reserve = Self::overflow_button_width(ui) + geometry.gap(ui);
        Self::tab_strip_plan(ui, geometry, entries, active_item, start_hint, reserve)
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
        status_look: &ProgramStatusLook,
        palette: Option<&ThemePalette>,
    ) -> TabBarOutput {
        let mut output = TabBarOutput {
            action: TabBarAction::None,
            popup: TabBarPopup::Closed,
            tooltip: TabBarTooltip::Idle,
            drag: TabBarDragState::Idle,
        };

        let geometry = self.tab_geometry();
        Self::tab_separator(ui, geometry);
        if layout.has_overflow() {
            output = self.show_overflow_menu(ui, tabs, status_look, palette);
            Self::tab_separator(ui, geometry);
        }

        // "+" button to create a new tab.
        if ui.button("+").clicked() {
            output.action = TabBarAction::NewTab;
        }
        output
    }

    /// The theme `win`'s chrome is drawn in, and so the colour of the window
    /// fill beneath its panes: the one the Settings window is previewing, or
    /// else the configured one.
    pub(super) fn chrome_palette(&self, win: &PerWindowState) -> SharedTheme {
        self.shown_theme(win.os_color_scheme).palette
    }

    /// The theme the overflow menu draws its group headers' swatches in: only
    /// a window with groups and an overflowing strip needs one.
    fn overflow_palette(
        &self,
        win: &PerWindowState,
        layout: &TabStripLayout,
    ) -> Option<SharedTheme> {
        (layout.has_overflow() && !win.tabs.groups().is_empty()).then(|| self.chrome_palette(win))
    }

    /// Draw the overflow button and, while it is open, its menu: one entry for
    /// every tab, in tab order, so a tab the strip leaves out is still
    /// reachable.
    ///
    /// Choosing an entry returns `SwitchTo` its tab, which makes the tab the
    /// active one and so a shown one. The button is a menu button, so it
    /// shows the chrome's pointing hand like the other buttons. The button
    /// carries a tooltip, so hovering it reports one that may show.
    fn show_overflow_menu(
        &self,
        ui: &mut egui::Ui,
        tabs: &TabManager,
        status_look: &ProgramStatusLook,
        palette: Option<&ThemePalette>,
    ) -> TabBarOutput {
        // Where the button was drawn last frame: the menu opens on the frame
        // of the click, when the button is already on screen, and its entries
        // are sized to the room the button leaves above or below it.
        let button_id = ui.scope_id().with("tab_overflow_button_rect");
        let button = ui.data(|data| data.get_temp::<egui::Rect>(button_id));
        let menu = ui.menu_button(ChromeIcon::ChevronDown.rich_text(), |ui| {
            Self::show_overflow_entries(
                ui,
                tabs,
                button,
                self.config.tab_title.policy,
                &self.config.tab_title.separator,
                status_look,
                palette,
            )
        });
        ui.data_mut(|data| data.insert_temp(button_id, menu.response.rect));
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
            drag: TabBarDragState::Idle,
        }
    }

    /// The entries of the overflow menu.
    ///
    /// Each entry shows the tab's name as its label does (a placeholder for
    /// an empty one). The menu is as wide as its widest entry, but never
    /// narrower than a tab at its widest, never wider than the menu's own
    /// maximum (both from [`TabWidths`]) and never wider than the screen. Every
    /// entry fills that width, and a name is cut at its end only when it does
    /// not fit in it; the full name of a cut entry shows on hover. The active
    /// tab's entry is drawn selected, and a background tab with an
    /// unacknowledged bell has the bell icon in front of its name. Choosing
    /// the entry of a background tab returns `SwitchTo` it and closes the
    /// menu; choosing the active tab's only closes the menu. The entries
    /// scroll when they do not all fit on the screen on the side of `button`
    /// (the overflow button's rect, when it is known) that has more room: the
    /// menu opens below a top bar and above a bottom one.
    ///
    /// Returns the action chosen and whether the pointer is over an entry
    /// that carries a tooltip.
    fn show_overflow_entries(
        ui: &mut egui::Ui,
        tabs: &TabManager,
        button: Option<egui::Rect>,
        policy: TabTitlePolicy,
        separator: &str,
        status_look: &ProgramStatusLook,
        palette: Option<&ThemePalette>,
    ) -> (TabBarAction, TabBarTooltip) {
        let natural = Self::overflow_entry_widths(ui, tabs, policy, separator, status_look);
        let widest = natural.iter().copied().fold(0.0, f32::max);
        let widths = TabWidths::of(ui_font_of(ui.style()));
        // What the menu's frame takes of the screen beside its entries.
        let stroke = ui.visuals().window_stroke.width;
        let frame_width = ui.spacing().menu_margin.sum().x + stroke + stroke;
        let on_screen = (ui.ctx().content_rect().width() - frame_width).max(0.0);
        ui.set_width(
            widest
                .clamp(widths.max, widths.overflow_menu_max)
                .min(on_screen),
        );
        // The entries scroll when they do not all fit on the screen, so every
        // tab stays reachable with many tabs on a short window. The menu
        // opens on the side of the button with more room, whichever side the
        // bar is on; without the button's rect it may have the whole screen.
        let screen = ui.ctx().content_rect();
        let room = button.map_or_else(
            || screen.height(),
            |button| (button.top() - screen.top()).max(screen.bottom() - button.bottom()),
        );
        let frame_height = ui.spacing().menu_margin.sum().y + stroke + stroke;
        // A pixel is kept back, so that rounding the menu to whole pixels
        // cannot push it past the edge of the screen.
        let pixel = 1.0 / ui.ctx().pixels_per_point();
        let max_height = (room - frame_height - pixel).max(ui.spacing().interact_size.y);
        egui::ScrollArea::vertical()
            .max_height(max_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                Self::show_overflow_entry_list(
                    ui,
                    tabs,
                    &natural,
                    OverflowStyle { policy, separator },
                    OverflowLook {
                        status_look,
                        palette,
                    },
                )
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

    /// The colour a program-status badge is drawn in, from the active visuals:
    /// `plain` (the tab's label colour) for working and done, the warning
    /// colour for blocked and the error colour for error.
    fn badge_color(
        ui: &egui::Ui,
        badge: ProgramStatusBadge,
        plain: egui::Color32,
    ) -> egui::Color32 {
        match badge {
            ProgramStatusBadge::Working { .. } | ProgramStatusBadge::Done => plain,
            ProgramStatusBadge::Blocked { .. } => ui.visuals().warn_fg_color,
            ProgramStatusBadge::Error => ui.visuals().error_fg_color,
        }
    }

    /// Draw a tab's program-status badge: its icon, with the percentage beside
    /// it when a working program reported one. Not clickable, so it sets no
    /// cursor; the caller attaches the tooltip to the returned response.
    fn show_program_status_badge(
        ui: &mut egui::Ui,
        badge: ProgramStatusBadge,
        label_color: egui::Color32,
    ) -> egui::Response {
        let color = Self::badge_color(ui, badge, label_color);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.label(badge.icon().rich_text_colored(color));
            if let Some(caption) = badge.caption() {
                ui.label(egui::RichText::new(caption).size(10.0).color(color));
            }
        })
        .response
    }

    /// Draw a tab's status icons ahead of its label, in the order broadcast,
    /// lock, bell, program-status badge. They are bundled icon glyphs,
    /// palette-tinted, in the monospace family so they resolve from the
    /// bundled Nerd Font rather than the proportional UI font. `marks` is the
    /// tab's echo state, bell dot and badge. Returns the badge's response, for
    /// its tooltip.
    ///
    /// The badge sits in the bell's slot, after the bell when both are
    /// present, and is drawn on the active tab too.
    fn show_status_icons(
        ui: &mut egui::Ui,
        tab: &Tab,
        marks: (EchoState, TabBellDot, Option<ProgramStatusBadge>),
        label_color: egui::Color32,
    ) -> Option<egui::Response> {
        let (echo, bell, program_status) = marks;
        let warn_color = ui.visuals().warn_fg_color;
        if tab.broadcast_input {
            // Broadcast indicator: tab is broadcasting keyboard input to all
            // its panes.
            ui.label(ChromeIcon::Broadcast.rich_text_colored(label_color));
        }
        if echo == EchoState::EchoOff {
            // Echo disabled (password prompt active).
            ui.label(ChromeIcon::LockKey.rich_text_colored(warn_color));
        }
        if bell == TabBellDot::Shown {
            // Unacknowledged bell on a non-focused tab.
            ui.label(ChromeIcon::Bell.rich_text_colored(label_color));
        }
        program_status.map(|badge| Self::show_program_status_badge(ui, badge, label_color))
    }

    /// Show `tab`'s program-status tooltip over `badge`, when the tab has a
    /// badge. The text is program supplied: it is built (and sanitised) only
    /// when the tooltip is shown, and drawn as plain text, never as markup.
    fn attach_program_status_tooltip(
        tab: &Tab,
        badge: Option<egui::Response>,
        status_look: &ProgramStatusLook,
    ) {
        let Some(badge) = badge else {
            return;
        };
        badge.on_hover_ui(|ui| {
            if let Some(text) = TabBarSample::program_status_tooltip(tab, status_look) {
                ui.label(egui::RichText::new(text));
            }
        });
    }

    /// The atoms of an overflow-menu entry: the bell icon for a belled tab,
    /// then `label`, which a caller marks as the atom that shrinks (or not).
    fn overflow_entry_atoms<'a>(
        ui: &egui::Ui,
        bell: TabBellDot,
        program_status: Option<ProgramStatusBadge>,
        label: egui::Atom<'a>,
    ) -> egui::Atoms<'a> {
        let mut atoms = egui::Atoms::default();
        if bell == TabBellDot::Shown {
            atoms.push_right(ChromeIcon::Bell.rich_text_colored(ui.visuals().text_color()));
        }
        if let Some(badge) = program_status {
            let color = Self::badge_color(ui, badge, ui.visuals().text_color());
            atoms.push_right(badge.icon().rich_text_colored(color));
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
        status_look: &ProgramStatusLook,
    ) -> Vec<f32> {
        let active = tabs.active_index();
        // The probe has room for an entry twice the menu's maximum, so that an
        // entry the maximum cuts still measures wider than the maximum.
        let widest = TabWidths::of(ui_font_of(ui.style())).overflow_menu_max;
        let room = egui::Rect::from_min_size(
            ui.next_widget_position(),
            egui::vec2(2.0 * widest, ui.spacing().interact_size.y),
        );
        let builder = egui::UiBuilder::new()
            .id_salt("tab_overflow_entry_probe")
            .max_rect(room)
            .layout(egui::Layout::left_to_right(egui::Align::Center))
            .sizing_pass()
            .invisible();
        let mut probe = ui.new_child(builder);
        let indent = probe.spacing().indent;
        let mut widths: Vec<f32> = tabs
            .iter()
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
                    TabBarSample::program_status_of(tab, status_look),
                    egui::Atom::from(label.as_ref()),
                );
                atoms.push_right(egui::Atom::grow());
                let entry = egui::Button::selectable(activity == TabActivity::Active, atoms)
                    .wrap_mode(egui::TextWrapMode::Extend);
                let width = probe.add(entry).rect.width();
                // An entry in a group is indented below its header.
                if tab.group().is_some() {
                    width + indent
                } else {
                    width
                }
            })
            .collect();
        // A window with groups lists a header for each, whose widths follow
        // the tabs'.
        for group in tabs.groups() {
            let text = Self::overflow_header_text(group);
            let header = probe.add(egui::Label::new(text).wrap_mode(egui::TextWrapMode::Extend));
            widths.push(
                header.rect.width() + OVERFLOW_HEADER_SWATCH + probe.spacing().item_spacing.x,
            );
        }
        widths
    }

    /// What a group's header in the overflow menu reads: the group's name, or
    /// "Unnamed <colour> group", and a mark when it is collapsed.
    fn overflow_header_text(group: &TabGroup) -> String {
        let mut text = group.name.as_deref().map_or_else(
            || format!("Unnamed {} group", group.color.label().to_lowercase()),
            str::to_owned,
        );
        if group.collapse == GroupCollapse::Collapsed {
            text.push_str(" (collapsed)");
        }
        text
    }

    /// Draw a group's header: its colour swatch and its name, weak. It is not
    /// clickable and sets no cursor.
    fn show_overflow_group_header(
        ui: &mut egui::Ui,
        group: &TabGroup,
        palette: Option<&ThemePalette>,
    ) {
        ui.horizontal(|ui| {
            if let Some(palette) = palette {
                let (dot, _) = ui.allocate_exact_size(
                    egui::vec2(OVERFLOW_HEADER_SWATCH, OVERFLOW_HEADER_SWATCH),
                    egui::Sense::hover(),
                );
                let fill = rgb_to_color32(palette.tab_group_colors(group.color).fill);
                ui.painter().rect_filled(dot, 2.0, fill);
            }
            ui.add(
                egui::Label::new(egui::RichText::new(Self::overflow_header_text(group)).weak())
                    .truncate()
                    .selectable(false),
            );
        });
    }

    /// The entries themselves, for [`Self::show_overflow_entries`]. `natural`
    /// is each entry's uncut width, indentation included. `style` is how the
    /// names are resolved, `look` what the entries and headers are drawn from.
    ///
    /// A window without groups lists every tab in order. A window with groups
    /// lists each group as a header with its tabs indented below it, in tab
    /// order, then the ungrouped tabs.
    fn show_overflow_entry_list(
        ui: &mut egui::Ui,
        tabs: &TabManager,
        natural: &[f32],
        style: OverflowStyle<'_>,
        look: OverflowLook<'_>,
    ) -> (TabBarAction, TabBarTooltip) {
        let OverflowStyle { policy, separator } = style;
        let OverflowLook {
            status_look,
            palette,
        } = look;
        let mut action = TabBarAction::None;
        let mut tooltip = TabBarTooltip::Idle;
        let active = tabs.active_index();
        let indent = ui.spacing().indent;
        let list = ui.unique_id();
        let mut show_entry = |ui: &mut egui::Ui, index: usize, tab: &Tab| {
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
                TabBarSample::program_status_of(tab, status_look),
                egui::AtomExt::atom_shrink(label.as_ref(), true),
            );
            atoms.push_right(egui::Atom::grow());

            let entry = egui::Button::selectable(activity == TabActivity::Active, atoms).truncate();
            let id = list.with(("overflow_entry", tab.id));
            let response = named_entry(ui, id, |ui| ui.add(entry));
            if response.clicked() {
                if activity == TabActivity::Background {
                    action = TabBarAction::SwitchTo(index);
                }
                ui.close();
            }
            // A name that was cut shows in full on hover; one that fits needs
            // no tooltip.
            let inset = if tab.group().is_some() { indent } else { 0.0 };
            let was_cut = natural
                .get(index)
                .is_some_and(|width| *width > response.rect.width() + inset + ENTRY_CUT_TOLERANCE);
            if was_cut {
                if response.hovered() {
                    tooltip = TabBarTooltip::MayShow;
                }
                response.on_hover_text(label.as_ref());
            }
        };

        if tabs.groups().is_empty() {
            for (index, tab) in tabs.iter().enumerate() {
                show_entry(ui, index, tab);
            }
        } else {
            let mut header_of: Option<TabGroupId> = None;
            for (index, tab) in tabs.iter().enumerate() {
                let Some(id) = tab.group() else {
                    continue;
                };
                if header_of != Some(id) {
                    header_of = Some(id);
                    if let Some(group) = tabs.group(id) {
                        Self::show_overflow_group_header(ui, group, palette);
                    }
                }
                ui.scope(|ui| {
                    ui.visuals_mut().indent_has_left_vline = false;
                    ui.indent(("overflow_group_entry", tab.id), |ui| {
                        show_entry(ui, index, tab);
                    });
                });
            }
            for (index, tab) in tabs.iter().enumerate() {
                if tab.group().is_none() {
                    show_entry(ui, index, tab);
                }
            }
        }
        (action, tooltip)
    }

    /// Lay the tab strip out for `entries` in the width `ui` has left.
    ///
    /// The strip is what remains of the bar after the "+" button and
    /// `reserve` (the room for a button that is drawn beside it). Each shown
    /// tab, with its gap, takes an equal share held between the tab width
    /// bounds; the gap is added to the bounds and taken off the result, so
    /// `n` tabs and their gaps fill the strip exactly. A chip's measured
    /// width carries its gap the same way, so chips fill it exactly too.
    fn tab_strip_plan(
        ui: &mut egui::Ui,
        geometry: TabGeometry,
        entries: &StripEntries,
        active_item: usize,
        start_hint: usize,
        reserve: f32,
    ) -> TabStripPlan {
        let gap = geometry.gap(ui);
        let strip = ui.available_width() - Self::plus_button_width(ui) - reserve;
        let widths = TabWidths::of(ui_font_of(ui.style()));
        let layout = entries.layout(
            strip,
            active_item,
            start_hint,
            widths.min + gap,
            widths.max + gap,
        );
        let tab_width = layout.tab_width() - gap;
        TabStripPlan {
            layout,
            tab_width,
            geometry,
        }
    }

    /// Draw a tab's frame around `label` in `state`, as the bar does, without
    /// the bar's interaction: for the style gallery.
    pub(super) fn gallery_tab(
        ui: &mut egui::Ui,
        geometry: TabGeometry,
        state: GalleryTabState,
        label: &str,
    ) -> egui::Response {
        let (look, bell) = match state {
            GalleryTabState::Active => (SurfaceLook::Selected, TabBellDot::Hidden),
            GalleryTabState::Hovered => (SurfaceLook::Hovered, TabBellDot::Hidden),
            GalleryTabState::Idle => (SurfaceLook::Idle, TabBellDot::Hidden),
            GalleryTabState::Belled => (SurfaceLook::Idle, TabBellDot::Shown),
        };
        let text = tab_text_color(ui, look);
        let close = match state {
            GalleryTabState::Active | GalleryTabState::Hovered => Reveal::Shown,
            GalleryTabState::Idle | GalleryTabState::Belled => Reveal::Reserved,
        };
        let frame = geometry.shape().item_frame(ui, look);
        let ink = CloseInk {
            text,
            under: frame.fill,
        };
        let response = frame
            .show(ui, |ui| {
                ui.set_min_height(ui.spacing().interact_size.y);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(label).size(13.0).color(text));
                    if bell == TabBellDot::Shown {
                        ui.label(ChromeIcon::Bell.rich_text_colored(text));
                    }
                    // The bar's own button: the round target on pills, kept
                    // empty where the tab is not active or hovered.
                    let _ = close_button(ui, geometry.shape(), close, ink, CLOSE_TAB);
                });
            })
            .response;
        if let Some(line) = Self::bell_underline_shape(ui, geometry, response.rect, (look, bell)) {
            ui.painter().add(line);
        }
        response
    }

    /// Draw a group's chip named `name`, in `ink`, as the bar does, without
    /// the bar's interaction: for the style gallery.
    pub(super) fn gallery_chip(
        ui: &mut egui::Ui,
        geometry: TabGeometry,
        ink: GroupInk,
        name: &str,
        summary: Option<CollapsedSummary>,
    ) -> egui::Response {
        let facts = ChipFacts {
            name: Some(name),
            ink,
            summary,
            geometry,
        };
        Self::paint_group_chip(ui, &facts, ChipFit::Natural)
    }

    /// Draw one group as the bar does, without the bar's interaction: its
    /// chip named `name`, then two tabs labelled `labels` (the first active,
    /// the second at rest), with the group line under all three. For the
    /// style gallery.
    pub(super) fn gallery_group(
        ui: &mut egui::Ui,
        geometry: TabGeometry,
        ink: GroupInk,
        name: &str,
        labels: [&str; 2],
    ) -> egui::Response {
        let group = TabGroupId::first();
        let member = Some(LineMember {
            group,
            fill: ink.fill,
        });
        ui.vertical(|ui| {
            geometry.apply_spacing(ui);
            let mut line = Vec::new();
            let row = ui.horizontal(|ui| {
                let chip = Self::gallery_chip(ui, geometry, ink, name, None);
                line.push(LineEntry {
                    member,
                    frame: chip.rect,
                    float: LineFloat::Placed,
                });
                for (state, label) in [
                    (GalleryTabState::Active, labels[0]),
                    (GalleryTabState::Idle, labels[1]),
                ] {
                    let tab = Self::gallery_tab(ui, geometry, state, label);
                    line.push(LineEntry {
                        member,
                        frame: tab.rect,
                        float: LineFloat::Placed,
                    });
                }
            });
            Self::show_group_line(ui, row.response.rect, &line, &mut Vec::new());
        })
        .response
    }

    /// The underline that marks an unseen bell on a background tab whose
    /// frame is `outer`, or `None` for the active tab and a tab without a
    /// bell. The bar's size does not change: the line is inside the tab's
    /// rect, and the group line is under the frame, so the two never meet.
    /// The bar paints it in a slot reserved before the tab's content, so that
    /// the content (the close button's round fill) stays on top of it.
    fn bell_underline_shape(
        ui: &egui::Ui,
        geometry: TabGeometry,
        outer: egui::Rect,
        (look, bell): (SurfaceLook, TabBellDot),
    ) -> Option<egui::Shape> {
        if bell != TabBellDot::Shown || look == SurfaceLook::Selected {
            return None;
        }
        let line = geometry.bell_underline(outer, item_stroke_width(ui));
        Some(egui::Shape::rect_filled(
            line,
            0.0,
            ui.visuals().warn_fg_color,
        ))
    }

    /// The group line a frame carries: the colour of its group, or `None`
    /// for a tab outside every group.
    fn line_member(tab: &Tab, ink: Option<GroupInk>) -> Option<LineMember> {
        Some(LineMember {
            group: tab.group()?,
            fill: ink?.fill,
        })
    }

    /// The group line a frame carries while a drag is live. The dragged tab
    /// takes the colour of the group it will land in, from the rule the drop
    /// applies, and no line when it will land outside every group; every other
    /// frame, and a dragged block, keeps its own group.
    fn dragged_line_member(
        landing: &DragLanding<'_>,
        (index, tab, ink): (usize, &Tab, Option<GroupInk>),
    ) -> Option<LineMember> {
        let own = Self::line_member(tab, ink);
        if !landing.drag.carries_tab(index) {
            return own;
        }
        let Some(DragDrop::Tab { to }) = landing.drag.drop_of(landing.gap) else {
            return own;
        };
        let target = landing.tabs.group_after_move(index, to);
        if target == tab.group() {
            return own;
        }
        let group = target?;
        // The strip knows every group's colours, whether or not the group is
        // in the run that is shown.
        let fill = landing.entries.ink_of(group)?.fill;
        Some(LineMember { group, fill })
    }

    /// The group line entry of the chip `chip`, drawn in `frame`: an expanded
    /// chip starts its group's line, a collapsed one has none and breaks it.
    const fn chip_line_entry(chip: StripEntry, frame: egui::Rect, float: LineFloat) -> LineEntry {
        let member = match chip {
            StripEntry::Chip {
                group,
                ink,
                summary: None,
                ..
            } => Some(LineMember {
                group,
                fill: ink.fill,
            }),
            StripEntry::Chip {
                summary: Some(_), ..
            }
            | StripEntry::Tab { .. } => None,
        };
        LineEntry {
            member,
            frame,
            float,
        }
    }

    /// Draw the group line for `line`, the frames the strip drew in `row`, and
    /// hand the lists it was built in back to the window for the next frame.
    fn draw_kept_group_line(
        ui: &mut egui::Ui,
        win: &mut PerWindowState,
        row: egui::Rect,
        line: Vec<LineEntry>,
    ) {
        let mut segments = std::mem::take(&mut win.group_line_buffers.segments);
        Self::show_group_line(ui, row, &line, &mut segments);
        win.group_line_buffers = GroupLineBuffers {
            entries: line,
            segments,
        };
    }

    /// Reserve the band the group line is drawn in under `row`, the row the
    /// strip drew in, and paint the line for `entries`, the frames the strip
    /// drew: one rounded segment per run of a group.
    ///
    /// The band is reserved whether or not there is a line, so the bar is
    /// the same height with groups and without. It is placed from the row's
    /// own rect, so the layout's item spacing adds nothing to it.
    ///
    /// `segments` is the list the segments are built in, kept by the caller.
    fn show_group_line(
        ui: &mut egui::Ui,
        row: egui::Rect,
        entries: &[LineEntry],
        segments: &mut Vec<GroupLineSegment>,
    ) {
        let band =
            egui::Rect::from_min_size(row.left_bottom(), egui::vec2(row.width(), GROUP_LINE_BAND));
        // Room only: the band is not interactive, so no widget is registered.
        ui.advance_cursor_after_rect(band);
        let radius = egui::CornerRadius::same(GROUP_LINE_RADIUS);
        group_line_segments(entries, segments);
        for GroupLineSegment { rect, fill } in segments.iter().copied() {
            ui.painter().rect_filled(rect, radius, fill);
        }
    }

    /// The bell a tab's frame is marked by. The floating tab is not marked: it
    /// takes the hovered look.
    fn frame_bell(bell: TabBellDot, edit: &TabEditState<'_>, index: usize) -> TabBellDot {
        if edit.dragged == Some(index) {
            TabBellDot::Hidden
        } else {
            bell
        }
    }

    /// Render the inline rename editor for a tab and return the resulting
    /// [`TabBarAction`].  Commit on Enter, cancel on Escape or focus loss.
    ///
    /// The editor is `width` wide, the room the tab gives its content, and no
    /// taller than the tab's row, so the tab, the bar and the terminal below
    /// it keep their size while a tab is renamed. A covered editor is drawn
    /// disabled and asks for nothing.
    fn show_tab_rename_editor(
        ui: &mut egui::Ui,
        tab_id: super::tabs::TabId,
        index: usize,
        rename_buffer: &mut String,
        width: f32,
        cover: OverlayCover,
    ) -> TabBarAction {
        // The editor pads its text as a button does, which is more than the row
        // has room for: take only what is left above and below the text. Whole
        // points, because egui rounds the padding of a frame to them.
        let text_height = ui.text_style_height(&egui::TextStyle::Body);
        let spare = (ui.spacing().interact_size.y - text_height) / 2.0;
        let padding = &mut ui.spacing_mut().button_padding.y;
        *padding = padding.min(spare.floor()).max(0.0);

        let edit_id = egui::Id::unique(("tab_rename", tab_id));
        let edit = egui::TextEdit::singleline(rename_buffer)
            .id(edit_id)
            .desired_width(width);
        // The frames it was covered in leave a mark, for the first one it is
        // free in: the focus it lost to the cover is not the user leaving.
        let covered_mark = edit_id.with("covered");
        if cover == OverlayCover::Covered {
            ui.data_mut(|data| data.insert_temp(covered_mark, cover));
            focus_before_field(ui, edit_id, cover.field_input());
            ui.add_enabled(false, edit);
            return TabBarAction::None;
        }
        let was_covered = ui.data_mut(|data| {
            let marked = data.get_temp::<OverlayCover>(covered_mark).is_some();
            data.remove::<OverlayCover>(covered_mark);
            marked
        });
        let held = ui.input_mut(take_held_repeats);
        // Focus is asked for before the field is drawn, or it does not read
        // what was typed in that frame: when the field is new or has just been
        // uncovered, and when a held Escape took the focus from it. Not when
        // the focus was lost any other way, which cancels the rename.
        let user_left = ui
            .ctx()
            .read_response(edit_id)
            .is_some_and(|previous| previous.lost_focus());
        if was_covered || held == HeldEscape::Repeated || !user_left {
            ui.memory_mut(|memory| memory.request_focus(edit_id));
        }
        let response = ui.add(edit);
        // The field gives up the focus on `Enter`. egui does not call that a
        // loss in the first frame the field had it, so it is asked for here.
        let enter = !response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if enter {
            ui.input_mut(|input| take_presses_and_text_before(input, egui::Key::Enter));
            TabBarAction::CommitRename(index, rename_buffer.clone())
        } else if escape {
            ui.input_mut(|input| take_presses_and_text_before(input, egui::Key::Escape));
            TabBarAction::CancelRename
        } else if response.lost_focus() {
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
    /// A drag that starts on the label is reported as
    /// [`TabPickup::PickedUp`]; the caller (`show_tab_bar`) owns the drag from
    /// there, and resolves the drop and sets the drag's cursor. Hovering the
    /// label, with nothing dragged, keeps the pointing hand every button has.
    ///
    /// Returns what the user did, and the button's response, for the caller's
    /// tooltip and hover state.
    fn show_tab_label(
        ui: &mut egui::Ui,
        tab: &Tab,
        label: egui::RichText,
        facts: TabLabelFacts<'_>,
    ) -> (TabInteraction, egui::Response) {
        let TabLabelFacts {
            index,
            activity,
            menu,
            slot,
        } = facts;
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
        // A tab's kept close-button room is part of the tab: a press there is
        // a press on the label.
        let response = match slot {
            Some(slot) => response.union(slot),
            None => response,
        };
        if response.double_clicked() {
            interaction.action = TabBarAction::BeginRename(index);
        } else if response.clicked() && activity == TabActivity::Background {
            interaction.action = TabBarAction::SwitchTo(index);
        }
        // Only the primary button picks a tab up: egui also reports a drag
        // started by the secondary button, which must stay a context-menu
        // gesture and never reach the bar's drag handling.
        if response.drag_started_by(egui::PointerButton::Primary) {
            interaction.pickup = TabPickup::PickedUp;
        }
        // Right-click context menu. "Clear Custom Name" is only offered when
        // the tab has a user-assigned custom name.
        //
        // `context_menu` returns `Some` on every frame the menu is drawn, the
        // frame it closes included, like a menu-bar dropdown's `inner`.
        let shown_menu = response.context_menu(|ui| {
            if ui.button("Rename Tab\u{2026}").clicked() {
                interaction.action = TabBarAction::BeginRename(index);
                ui.close();
            }
            if tab.custom_name.is_some() && ui.button("Clear Custom Name").clicked() {
                interaction.action = TabBarAction::ClearCustomName(index);
                ui.close();
            }
            if let Some(action) = Self::show_group_menu_entries(ui, tab, index, menu) {
                interaction.action = action;
                ui.close();
            }
        });
        if shown_menu.is_some() {
            interaction.popup = TabBarPopup::Open;
        }

        (interaction, response)
    }

    /// The group entries of a tab's right-click menu: "Add Tab to New Group",
    /// "Add Tab to Group" (a submenu of the other groups, only when there are
    /// any) and "Remove from Group" (only for a grouped tab). Returns the
    /// action of the entry chosen.
    fn show_group_menu_entries(
        ui: &mut egui::Ui,
        tab: &Tab,
        index: usize,
        menu: TabMenuFacts<'_>,
    ) -> Option<TabBarAction> {
        let mut chosen = ui
            .button("Add Tab to New Group")
            .clicked()
            .then_some(TabBarAction::AddToNewGroup(index));
        if let Some(palette) = menu.palette
            && menu.groups.iter().any(|g| Some(g.id) != tab.group())
        {
            ui.menu_button("Add Tab to Group", |ui| {
                for group in menu.groups.iter().filter(|g| Some(g.id) != tab.group()) {
                    let fill = rgb_to_color32(palette.tab_group_colors(group.color).fill);
                    let unnamed = format!("Unnamed {} group", group.color.label().to_lowercase());
                    let name = group.name.as_deref().unwrap_or(&unnamed);
                    let entry = ui
                        .horizontal(|ui| {
                            let (dot, _) = ui
                                .allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                            ui.painter().rect_filled(dot, 2.0, fill);
                            ui.button(name)
                        })
                        .inner;
                    if entry.clicked() {
                        chosen = Some(TabBarAction::AddToGroup(index, group.id));
                        ui.close();
                    }
                }
            });
        }
        if tab.group().is_some() && ui.button("Remove from Group").clicked() {
            chosen = Some(TabBarAction::RemoveFromGroup(index));
        }
        chosen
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
    /// An inactive tab with an unacknowledged bell shows the bell icon in its
    /// text colour and a thin underline in the warning colour; its fill and
    /// text colour do not change.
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
    /// A mouse drag on the label is reported as [`TabPickup::PickedUp`]; the
    /// caller (`show_tab_bar`) owns the drag and decides the drop. While the
    /// tab is the one being dragged (`edit.dragged`), it is rendered fully
    /// opaque, in the look it had under the pointer: hovered for a background
    /// tab, selected for the active one, with no bell underline.
    ///
    /// Returns what the user did plus the screen rect of the tab.
    fn show_single_tab(
        ui: &mut egui::Ui,
        tab: &Tab,
        facts: TabFacts<'_>,
        edit: &mut TabEditState<'_>,
        style: &TabLabelStyle<'_>,
    ) -> (TabInteraction, egui::Rect) {
        let TabFacts {
            index,
            count,
            activity,
            echo,
            program_status,
            status_look,
            menu,
        } = facts;
        let is_renaming = edit.renaming == Some(tab.id);
        let mut interaction = TabInteraction::idle();
        // The label under the title policy (custom name and OSC title);
        // an empty result falls back to "Shell".
        let resolved = tab.display_name(style.policy, style.separator);
        let label = if resolved.is_empty() {
            "Shell"
        } else {
            resolved.as_ref()
        };

        let bell = TabBellDot::of(tab, activity);
        let frame_bell = Self::frame_bell(bell, edit, index);

        // Two-phase frame: lay the content out first (so we know the tab's
        // final size), then style + paint the frame around it.
        // This keeps the tab geometry constant across active/inactive/hover
        // states — the frame's fill/stroke change but its margins and stroke
        // width never do — so hovering or activating a tab never reflows the
        // tab bar (bug: tab bar grew on hover) and the label stays vertically
        // centered. The frame is begun in its final geometry so the content
        // starts where the painted frame will put it.
        let frame = style
            .geometry
            .shape()
            .item_frame(ui, resting_look(activity));
        let content_width = (style.width - frame.total_margin().sum().x).max(0.0);
        let (mut prepared, underline_slot) = Self::begin_with_underline_slot(ui, frame);

        // Under pills the close button is drawn only on the active, floating and
        // hovered tab; hover is read from where the tab is about to be, so it
        // has no frame of lag.
        let rest_look = Self::rest_look(activity, edit.dragged, index);
        let tab_at = (&prepared, content_width);
        let close = Self::close_button_of(ui, style, (rest_look, edit.hover), tab_at);
        // The look is known before the content is laid out, because the text
        // has the colour that is legible on the fill of the look. A tab the
        // floating tab passes over is not hovered by it (`edit.hover`).
        let coming = Self::coming_frame(ui, &prepared, content_width);
        let look = match rest_look {
            SurfaceLook::Idle
                if edit.hover == TabHover::Allowed && Self::tab_is_hovered(ui, coming) =>
            {
                SurfaceLook::Hovered
            }
            resting => resting,
        };
        let ink = Self::close_ink(ui, style, look);

        {
            let ui = &mut prepared.content_ui;
            ui.set_width(content_width);
            // The row's height is known up front. In the horizontal layout the
            // first tab is laid out before the row has grown to the height of a
            // tab, so without this its content area is shorter than every
            // later tab's, and the row below centres the close button in the
            // shorter area. The tallest thing in a tab is a button at least
            // `interact_size.y` high, so this is the height the content comes
            // to anyway.
            ui.set_min_height(ui.spacing().interact_size.y);
            // The close button is placed first, at the right edge; the rest of
            // the row is laid out in the room it leaves. The row is centered
            // vertically within the constant-height frame so the label sits
            // in the middle regardless of active/inactive state.
            clipped_row(ui, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if is_renaming {
                    interaction.action = Self::show_tab_rename_editor(
                        ui,
                        tab.id,
                        index,
                        edit.rename_buffer,
                        content_width,
                        edit.rename_cover,
                    );
                    return;
                }
                // Show close button when more than one tab is open.
                let slot = Self::show_tab_close(
                    ui,
                    (style, ink),
                    (close, index, count),
                    &mut interaction.action,
                );
                clipped_row(ui, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // The badge's tooltip is attached below, once it is known
                    // whether the label is being dragged.
                    let badge_response =
                        Self::show_status_icons(ui, tab, (echo, bell, program_status), ink.text);

                    // The status indicators are separate icon glyphs, not
                    // embedded in the label string: each has its own colour and
                    // tooltip, and stays whole when the label is cut.
                    let label_facts = TabLabelFacts::new(index, activity, menu, slot);
                    let rich_label = egui::RichText::new(label).size(13.0).color(ink.text);
                    let (label_interaction, response) =
                        Self::show_tab_label(ui, tab, rich_label, label_facts);
                    if !matches!(label_interaction.action, TabBarAction::None) {
                        interaction.action = label_interaction.action;
                    }
                    interaction.popup = interaction.popup.either(label_interaction.popup);
                    interaction.pickup = label_interaction.pickup;
                    // A label being dragged, or whose drag ended this frame,
                    // carries no tooltip: egui keeps a tooltip that is already
                    // up open while the pointer is inside the widget's rect,
                    // and the rect follows the floating tab. egui draws a
                    // tooltip only on the frames it is asked for, so leaving
                    // the call out closes it.
                    let dragged = response.dragged() || response.drag_stopped();
                    let badge_hovered =
                        badge_response.as_ref().is_some_and(egui::Response::hovered);
                    if !dragged && (response.hovered() || badge_hovered) {
                        // The label and the badge carry tooltips, shown once
                        // the pointer has rested on them.
                        interaction.tooltip = TabBarTooltip::MayShow;
                    }
                    if !dragged {
                        Self::attach_program_status_tooltip(tab, badge_response, status_look);
                        // The full name, for both title kinds, whether or not
                        // the label was cut.
                        response.on_hover_text(label);
                    }
                });
            });
        }

        let slotted = (prepared, underline_slot);
        let outer = Self::paint_tab_frame(ui, style.geometry, slotted, (look, frame_bell));
        (interaction, outer.rect)
    }

    /// Begin `frame` and reserve the paint slot of the bell underline: under
    /// the content, over the fill.
    fn begin_with_underline_slot(
        ui: &mut egui::Ui,
        frame: egui::Frame,
    ) -> (egui::containers::frame::Prepared, egui::layers::ShapeIdx) {
        let prepared = frame.begin(ui);
        let slot = ui.painter().add(egui::Shape::Noop);
        (prepared, slot)
    }

    /// The look tab `index` rests in: its activity's, except that the floating
    /// tab (`dragged`) keeps the hovered look for the whole drag.
    fn rest_look(activity: TabActivity, dragged: Option<usize>, index: usize) -> SurfaceLook {
        match resting_look(activity) {
            SurfaceLook::Idle if dragged == Some(index) => SurfaceLook::Hovered,
            resting => resting,
        }
    }

    /// Where the frame of the tab begun in `prepared` will be once its content
    /// of `content_width` is laid out, known before the content is: the tab's
    /// own span across the bar, and a tab's height from the top of the bar's
    /// row. (The row is centred only after the content is placed, so the
    /// cursor's height before it is not the tab's.) The bar's own height is
    /// not used: it has room under the tabs, and is less than a tab's while
    /// the first tab is begun.
    fn coming_frame(
        ui: &egui::Ui,
        prepared: &egui::containers::frame::Prepared,
        content_width: f32,
    ) -> egui::Rect {
        let across = prepared.frame.widget_rect(egui::Rect::from_min_size(
            prepared.content_ui.min_rect().min,
            egui::vec2(content_width, ui.spacing().interact_size.y),
        ));
        let top = ui.max_rect().top();
        egui::Rect::from_x_y_ranges(across.x_range(), top..=top + across.height())
    }

    /// Whether the pointer hovers the tab whose frame will be at `coming`: it
    /// is in the frame, or egui has given it to a widget of the tab, which it
    /// does from a few points away. egui decides that at the start of a pass,
    /// from where the widgets were in the last one. While a button is held on
    /// one widget, egui's list may have others in it, which do not count.
    fn tab_is_hovered(ui: &egui::Ui, coming: egui::Rect) -> bool {
        let ctx = ui.ctx();
        ui.rect_contains_pointer(coming)
            || ctx
                .interaction_snapshot(|now| now.hovered.iter().copied().collect::<Vec<_>>())
                .into_iter()
                .filter_map(|id| ctx.read_response(id))
                .any(|widget| {
                    widget.hovered()
                        && widget.layer_id == ui.layer_id()
                        && coming.expand(1.0).contains_rect(widget.rect)
                })
    }

    /// The colours of a tab's close button on a tab drawn in `look`: its text
    /// colour, and the fill the button sits on. Square tabs show the button
    /// at rest too; its fill colour is used only under the pointer.
    fn close_ink(ui: &egui::Ui, style: &TabLabelStyle<'_>, look: SurfaceLook) -> CloseInk {
        CloseInk {
            text: tab_text_color(ui, look),
            under: style.geometry.shape().item_frame(ui, look).fill,
        }
    }

    /// Whether a tab's close button is drawn. Square tabs always draw it.
    /// Pills draw it on every tab that is not idle (the active tab and the floating one) and
    /// on a tab the pointer is over when `hover` allows it; `outer` is where
    /// the tab's frame will be.
    fn close_button_of(
        ui: &egui::Ui,
        style: &TabLabelStyle<'_>,
        resting: (SurfaceLook, TabHover),
        tab_at: (&egui::containers::frame::Prepared, f32),
    ) -> Reveal {
        let (resting, hover) = resting;
        let outer = Self::coming_frame(ui, tab_at.0, tab_at.1);
        match style.geometry.shape() {
            ChromeShape::Hard => Reveal::Shown,
            ChromeShape::Soft => {
                if resting != SurfaceLook::Idle
                    || (hover == TabHover::Allowed && ui.rect_contains_pointer(outer))
                {
                    Reveal::Shown
                } else {
                    Reveal::Reserved
                }
            }
        }
    }

    /// Draw tab `index`'s close button (of `count` tabs), or keep its room. Sets `action` to
    /// the close if the button was clicked; otherwise returns the response of
    /// the room that belongs to the tab, if any.
    fn show_tab_close(
        ui: &mut egui::Ui,
        (style, ink): (&TabLabelStyle<'_>, CloseInk),
        (close, index, count): (Reveal, usize, usize),
        action: &mut TabBarAction,
    ) -> Option<egui::Response> {
        let geometry = style.geometry;
        // The last tab has no button: closing it would close the window.
        if count <= 1 {
            return None;
        }
        let (button, acts_as) = close_button(ui, geometry.shape(), close, ink, CLOSE_TAB);
        match acts_as {
            Reveal::Reserved => Some(button),
            Reveal::Shown => {
                if button.clicked() {
                    *action = TabBarAction::Close(index);
                }
                None
            }
        }
    }

    /// Paint the frame of a tab whose content is laid out in `prepared`, in the
    /// `look` and marked by `bell`, and allocate its room. A tab's group line
    /// is not part of the frame: the strip draws it under the frames.
    fn paint_tab_frame(
        ui: &mut egui::Ui,
        geometry: TabGeometry,
        (mut prepared, underline_slot): (egui::containers::frame::Prepared, egui::layers::ShapeIdx),
        (look, bell): (SurfaceLook, TabBellDot),
    ) -> egui::Response {
        let outer = prepared.frame.widget_rect(prepared.content_ui.min_rect());
        prepared.frame = geometry.shape().item_frame(ui, look);
        prepared.paint(ui);
        if let Some(line) = Self::bell_underline_shape(ui, geometry, outer, (look, bell)) {
            ui.painter().set(underline_slot, line);
        }
        prepared.allocate_space(ui)
    }

    /// What the chip entry `chip` is drawn from, or `None` for an entry that
    /// is not a chip or whose group no longer exists.
    fn chip_facts(
        tabs: &TabManager,
        chip: StripEntry,
        geometry: TabGeometry,
    ) -> Option<ChipFacts<'_>> {
        let StripEntry::Chip {
            group,
            ink,
            summary,
            ..
        } = chip
        else {
            return None;
        };
        let group = tabs.group(group)?;
        Some(ChipFacts {
            name: group.name.as_deref(),
            ink,
            summary,
            geometry,
        })
    }

    /// The width chip entry `chip`'s content takes, measured by laying the
    /// chip out in a hidden sizing pass. Nothing is allocated in `ui` and
    /// nothing is drawn.
    ///
    /// The chip is drawn by the same [`Self::paint_group_chip`], so the width
    /// the strip is laid out with is the width the chip has when drawn.
    fn measure_group_chip(
        ui: &mut egui::Ui,
        geometry: TabGeometry,
        tabs: &TabManager,
        chip: &StripEntry,
    ) -> f32 {
        let StripEntry::Chip { group, .. } = *chip else {
            return 0.0;
        };
        let Some(facts) = Self::chip_facts(tabs, *chip, geometry) else {
            return 0.0;
        };
        // Room for a chip twice as wide as the widest it is ever drawn, so
        // that a long name measures wider than that and is held at the bound.
        let room = egui::Rect::from_min_size(
            ui.next_widget_position(),
            egui::vec2(2.0 * TAB_MAX_WIDTH, ui.spacing().interact_size.y),
        );
        let builder = egui::UiBuilder::new()
            .id_salt(("group_chip_probe", group))
            .max_rect(room)
            .layout(egui::Layout::left_to_right(egui::Align::Center))
            .sizing_pass()
            .invisible();
        let mut probe = ui.new_child(builder);
        Self::paint_group_chip(&mut probe, &facts, ChipFit::Natural)
            .rect
            .width()
    }

    /// The content of a chip, drawn in the order a right-to-left row lays it
    /// out: the attention mark and the count of a collapsed group, then the
    /// name or, for an unnamed group, a dot. Read left to right the chip is
    /// the name, the count, the mark. The name is the part that is cut when
    /// the chip is narrower than its content.
    fn show_chip_content(ui: &mut egui::Ui, facts: &ChipFacts<'_>) {
        let on_fill = facts.ink.on_fill;
        if let Some(summary) = facts.summary {
            match summary.attention {
                ChipAttention::Badge(badge) => {
                    Self::show_program_status_badge(ui, badge, on_fill);
                }
                ChipAttention::Bell => {
                    ui.label(ChromeIcon::Bell.rich_text_colored(on_fill));
                }
                ChipAttention::Quiet => {}
            }
            // The badge takes the chip's own contrast-checked pair, swapped, so
            // the count stands out from the name beside it.
            let ink = BadgeInk {
                fill: on_fill,
                text: facts.ink.fill,
            };
            count_badge(ui, summary.count.to_string(), CHIP_TEXT_SIZE, ink);
        }
        match facts.name {
            Some(name) => {
                Self::show_chip_name(ui, name, on_fill);
            }
            None => {
                ui.label(ChromeIcon::RecordDot.rich_text_colored(on_fill));
            }
        }
    }

    /// Draw a chip's name in `color`, cut at its end if the chip is too narrow
    /// for it.
    ///
    /// A chip is drawn at the width its content measured, but it is measured
    /// from left to right and drawn from right to left, where egui aligns the
    /// icon beside the name to whole pixels. That can leave the name up to a
    /// pixel, and a little rounding, less than it measured, which must not
    /// cost it a letter: only a name short of more than that is cut.
    fn show_chip_name(ui: &mut egui::Ui, name: &str, color: egui::Color32) {
        let text = egui::RichText::new(name).size(CHIP_TEXT_SIZE).color(color);
        let pixel = 1.0 / ui.pixels_per_point();
        let mut job =
            std::sync::Arc::unwrap_or_clone(egui::WidgetText::from(text).into_layout_job(
                ui.style(),
                egui::FontSelection::Default,
                ui.text_valign(),
            ));
        job.wrap = egui::text::TextWrapping::truncate_at_width(
            ui.available_width() + pixel + CHIP_NAME_ROUNDING,
        );
        // Aligned as a label in this row aligns its own text.
        job.halign = ui.layout().horizontal_placement();
        let galley = ui.painter().layout_job(job);
        ui.add(egui::Label::new(galley).selectable(false));
    }

    /// Draw a group's chip: a frame of a tab's geometry filled in the group's
    /// colour, holding its content. Returns the frame's response.
    fn paint_group_chip(ui: &mut egui::Ui, facts: &ChipFacts<'_>, fit: ChipFit) -> egui::Response {
        let frame = facts
            .geometry
            .shape()
            .item_frame(ui, SurfaceLook::Idle)
            .fill(facts.ink.fill);
        let margin = frame.total_margin().sum().x;
        let mut prepared = frame.begin(ui);
        {
            let content = &mut prepared.content_ui;
            let layout = match fit {
                ChipFit::Natural => egui::Layout::left_to_right(egui::Align::Center),
                ChipFit::Fixed(width) => {
                    content.set_width((width - margin).max(0.0));
                    egui::Layout::right_to_left(egui::Align::Center)
                }
            };
            content.set_min_height(content.spacing().interact_size.y);
            clipped_row(content, layout, |ui| Self::show_chip_content(ui, facts));
        }
        prepared.paint(ui);
        prepared.allocate_space(ui)
    }

    /// Draw a group's chip, `width` wide, under an id of its own (like a tab,
    /// so that its widgets keep their identity), and handle a click on it:
    /// the primary button toggles the group's collapse. The whole chip is the
    /// click target and shows the pointing hand.
    ///
    /// With `grab` allowed the chip is also a drag handle, as a tab's label
    /// is: a drag that starts on it is reported as [`TabPickup::PickedUp`],
    /// and a press that does not travel is still a click. A refused chip
    /// senses clicks alone.
    fn show_group_chip(
        ui: &mut egui::Ui,
        row_id: egui::Id,
        group: TabGroupId,
        facts: &ChipFacts<'_>,
        width: f32,
        grab: ChipGrab,
    ) -> ChipOutcome {
        let scope = egui::UiBuilder::new().scope_id(row_id.with(("group_chip", group)));
        let sense = match grab {
            ChipGrab::Allowed => egui::Sense::click_and_drag(),
            ChipGrab::Refused => egui::Sense::click(),
        };
        ui.scope_builder(scope, |ui| {
            let response = Self::paint_group_chip(ui, facts, ChipFit::Fixed(width))
                .interact(sense)
                .clickable();
            ChipOutcome {
                action: if response.clicked() {
                    TabBarAction::ToggleGroupCollapsed(group)
                } else {
                    TabBarAction::None
                },
                editor: if response.secondary_clicked() {
                    ChipEditor::Requested
                } else {
                    ChipEditor::Idle
                },
                // Only the primary button picks a chip up, like a tab: a drag
                // started by the secondary button stays a context-menu gesture.
                pickup: if response.drag_started_by(egui::PointerButton::Primary) {
                    TabPickup::PickedUp
                } else {
                    TabPickup::Idle
                },
                rect: response.rect,
            }
        })
        .inner
    }

    /// Ask for the name to save the layout under.
    ///
    /// A prompt that is already open keeps what has been typed into it.
    pub(super) fn open_save_layout_prompt(&mut self) {
        self.pending_save_layout.get_or_insert_with(String::new);
    }

    /// Show the floating "Save Layout" name-entry prompt.
    ///
    /// Call every frame: it draws while `pending_save_layout` is `Some`.
    /// Returns the name on the frame the user confirms it, for the caller to
    /// save the layout under. Both Save and Cancel close the prompt.
    ///
    /// The name field keeps the keyboard unless the prompt is covered by an
    /// overlay of higher priority in `win`, which also disables it.
    pub(super) fn show_save_layout_prompt(
        &mut self,
        ctx: &egui::Context,
        win: &PerWindowState,
    ) -> Option<String> {
        self.pending_save_layout.as_ref()?;
        let cover = self.dialog_cover(win, WindowOverlay::SaveLayoutPrompt);

        let mut confirmed = false;
        let mut cancelled = false;

        let layer = window_layer(SAVE_LAYOUT_TITLE);
        egui::Window::new(SAVE_LAYOUT_TITLE)
            .id(layer.id)
            .order(layer.order)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                if cover == OverlayCover::Covered {
                    ui.disable();
                }
                ui.label("Enter a name for this layout:");
                ui.add_space(4.0);

                // The field is all there is to type into, so it takes the
                // focus back from whatever took it: `Enter` with no name, or a
                // click elsewhere. Before it is added, or it would not read
                // that frame's text. Not from an overlay above the prompt,
                // whose own field asks every frame too.
                let name_field = egui::Id::unique("save_layout_name");
                let mut name_buf = self.pending_save_layout.clone().unwrap_or_default();
                if cover == OverlayCover::Clear {
                    ui.input_mut(|input| {
                        // The field is focused every frame, so a held Escape
                        // needs nothing more.
                        let _ = take_held_repeats(input);
                        if name_buf.is_empty() {
                            drop_enters_before_text(input);
                        }
                    });
                }
                // Before the field is added, so that a covered one does not
                // read the frame's text.
                focus_before_field(ui, name_field, cover.field_input());
                ui.add(
                    egui::TextEdit::singleline(&mut name_buf)
                        .id(name_field)
                        .hint_text("e.g. dev, work, personal")
                        .desired_width(240.0)
                        .lock_focus(true),
                );
                self.pending_save_layout = Some(name_buf.clone());

                let can_save = !name_buf.is_empty();
                let pressed =
                    |key| cover == OverlayCover::Clear && ui.input(|i| i.key_pressed(key));
                // Confirm on Enter (whether focus was lost by Enter or not).
                let enter_pressed = pressed(egui::Key::Enter);
                let escape_pressed = pressed(egui::Key::Escape);

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(can_save, egui::Button::new("Save"))
                        .clicked()
                        || (enter_pressed && can_save)
                    {
                        confirmed = true;
                    }
                    if ui.button("Cancel").clicked() || escape_pressed {
                        cancelled = true;
                    }
                });
            });

        if confirmed {
            return self.pending_save_layout.take();
        }
        if cancelled {
            self.pending_save_layout = None;
        }
        None
    }
}

/// Take this frame's `Enter` and `Escape` out of the events while a menu is
/// open: they are the menu's, which has read them as it drew, and a dialog drawn
/// after it must not act on them too.
fn take_menu_keys(input: &mut egui::InputState) {
    take_presses(input, egui::Key::Enter);
    take_presses(input, egui::Key::Escape);
}

/// Take out each `Enter` that comes before the frame's first text, for a name
/// field that is empty. Such an `Enter` confirms nothing, and the field would
/// stop reading the frame at it, losing what was typed after it.
fn drop_enters_before_text(input: &mut egui::InputState) {
    let mut typed = false;
    input.events.retain(|event| {
        typed |= is_typed_text(event);
        typed
            || !matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed: true,
                    ..
                }
            )
    });
}

/// Draw a list entry so that egui knows its widgets by `id`, which names what
/// the entry stands for and is unique among the frame's widgets.
///
/// egui otherwise numbers widgets by position, so when the list changes while it
/// is open, keyboard focus or a press begun on an entry would pass to whatever
/// moved into its place. The layout and drawing are those of the entry alone.
fn named_entry<R>(ui: &mut egui::Ui, id: egui::Id, entry: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope_builder(egui::UiBuilder::new().scope_id(id), entry)
        .inner
}

#[cfg(test)]
mod tests {
    use freminal_common::config::Config;
    use freminal_common::keybindings::KeyAction;
    use freminal_windowing::WindowId;

    use super::ZOOM_MENU_ENTRIES;
    use super::{ChipFacts, ChipFit};
    use crate::gui::FreminalGui;
    use crate::gui::TabBarAction;
    use crate::gui::chrome_damage::{TabBarDragState, TabBarPopup, TabBarTooltip, TabBellDot};
    use crate::gui::chrome_paint::surface::ChromeShape;
    use crate::gui::chrome_style::ui_font_of;
    use crate::gui::follow_up_frame::FollowUpFrame;
    use crate::gui::icons::ChromeIcon;
    use crate::gui::program_status_badge::ProgramStatusBadge;
    use crate::gui::program_status_watch::ProgramStatusLook;
    use crate::gui::tab_bar_bench::sample_tab_bar;
    use crate::gui::tab_drag::{DragGeometry, Slots, TabDrag};
    use crate::gui::tab_geometry::TabGeometry;
    use crate::gui::tab_strip_entries::{ChipAttention, CollapsedSummary, GroupInk, chip_width};
    use crate::gui::tab_strip_layout::{
        CHIP_MIN_WIDTH, OVERFLOW_MENU_MAX_WIDTH, TAB_MAX_WIDTH, TAB_MIN_WIDTH, TabWidths,
    };
    use crate::gui::tabs::TabId;
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::window::PerWindowState;
    use freminal_common::layout::LayoutSummary;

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

    /// Tolerance when comparing a laid-out width with one measured in a
    /// separate pass, in points: layout rounds to whole pixels.
    const MEASURED_WIDTH_TOLERANCE: f32 = 1.0;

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
        /// Whether a tab was being dragged.
        drag: TabBarDragState,
        /// The mouse cursor the frame asked for.
        cursor: egui::CursorIcon,
        /// Whether the frame asked egui for another frame at once, as an
        /// animation in progress does.
        repaint_at_once: bool,
        /// The rect of every tab's frame, in paint order. In the natural
        /// layout that is strip order; in a drag the dragged tab is last.
        tab_frames: Vec<egui::Rect>,
        /// The fill and the border colour of each tab frame, in the same order.
        tab_looks: Vec<(egui::Color32, egui::Color32)>,
        /// The room the bar took, the band under its tabs included. Its right
        /// edge is that of everything the bar drew: the "+" button's edge.
        bar: egui::Rect,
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
        /// Every rectangle painted with its fill and stroke width.
        painted: Vec<(egui::Rect, egui::Color32, f32)>,
        /// Every rectangle painted with its corner radius.
        corners: Vec<(egui::Rect, egui::CornerRadius)>,
        /// Every circle painted: its centre and fill.
        circles: Vec<(egui::Pos2, egui::Color32)>,
        /// Every segment of a close cross painted, with its colour.
        close_glyphs: Vec<([egui::Pos2; 2], egui::Color32)>,
        /// How many filled rectangles were painted in the selection colour.
        selected_fills: usize,
        /// Every shape painted.
        shapes: Vec<egui::epaint::Shape>,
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

    /// Collect every segment of a close cross in `shape`: the diagonals as
    /// long as the cross's arms.
    fn collect_close_arms(
        shape: &egui::epaint::Shape,
        out: &mut Vec<([egui::Pos2; 2], egui::Color32)>,
    ) {
        match shape {
            egui::epaint::Shape::LineSegment { points, stroke } => {
                let span = points[1] - points[0];
                let arm = 2.0 * crate::gui::chrome_paint::close_button::CROSS_ARM;
                if (span.x.abs() - arm).abs() < 1e-3 && (span.y.abs() - arm).abs() < 1e-3 {
                    out.push((*points, stroke.color));
                }
            }
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_close_arms(inner, out);
                }
            }
            _ => {}
        }
    }

    /// Collect the centre and fill of every circle in `shape`.
    fn collect_circles(shape: &egui::epaint::Shape, out: &mut Vec<(egui::Pos2, egui::Color32)>) {
        match shape {
            egui::epaint::Shape::Circle(circle) => out.push((circle.center, circle.fill)),
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_circles(inner, out);
                }
            }
            _ => {}
        }
    }

    /// Collect the rect and corner radius of every rectangle in `shape`.
    fn collect_corners(
        shape: &egui::epaint::Shape,
        out: &mut Vec<(egui::Rect, egui::CornerRadius)>,
    ) {
        match shape {
            egui::epaint::Shape::Rect(rect) => out.push((rect.rect, rect.corner_radius)),
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_corners(inner, out);
                }
            }
            _ => {}
        }
    }

    /// Collect the rect, fill and stroke width of every rectangle in `shape`.
    fn collect_painted(
        shape: &egui::epaint::Shape,
        out: &mut Vec<(egui::Rect, egui::Color32, f32)>,
    ) {
        match shape {
            egui::epaint::Shape::Rect(rect) => out.push((rect.rect, rect.fill, rect.stroke.width)),
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_painted(inner, out);
                }
            }
            _ => {}
        }
    }

    /// A painted rectangle that has a stroke: its rect, fill and stroke colour.
    type StrokedRect = (egui::Rect, egui::Color32, egui::Color32);

    /// Collect every rectangle in `shape` that has a stroke.
    fn collect_stroked_rects(shape: &egui::epaint::Shape, out: &mut Vec<StrokedRect>) {
        match shape {
            egui::epaint::Shape::Rect(rect) if rect.stroke.width > 0.0 => {
                out.push((rect.rect, rect.fill, rect.stroke.color));
            }
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_stroked_rects(inner, out);
                }
            }
            _ => {}
        }
    }

    /// Which of the stroked `rects` are tab frames: the ones inside the bar's
    /// height `band` and as wide as a tab can be in the style of `ctx`, leaving
    /// out one that lies well inside another (the rename editor's well inside
    /// its tab). A tab drawn exactly over another is still a tab. Anything
    /// outside the band, such as an open menu, is not a tab.
    fn tab_frames_of(
        ctx: &egui::Context,
        rects: &[StrokedRect],
        band: egui::Rangef,
    ) -> Vec<StrokedRect> {
        let widths = TabWidths::of(ui_font_of(&ctx.global_style()));
        let mut frames: Vec<StrokedRect> = Vec::new();
        for painted in rects {
            let rect = painted.0;
            let tab_wide = rect.width() >= widths.min - EPS && rect.width() <= widths.max + EPS;
            let in_bar = rect.top() >= band.min - EPS && rect.bottom() <= band.max + EPS;
            let inside_a_frame = frames
                .iter()
                .any(|frame| frame.0.shrink(2.0).contains_rect(rect));
            if tab_wide && in_bar && !inside_a_frame {
                frames.push(*painted);
            }
        }
        frames
    }

    /// Which edge of the screen the bar of a test is drawn at.
    #[derive(Debug, Clone, Copy)]
    enum BarSide {
        /// Drawn straight into the root ui, from the top of the screen.
        Top,
        /// Drawn in a top panel, as the window does with `tabs.position` at
        /// its default.
        TopPanel,
        /// Drawn in a bottom panel, as the window does with `tabs.position`
        /// set to the bottom.
        Bottom,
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

    /// Draw the real tab bar for one frame on a screen of the given size,
    /// straight into the root ui.
    fn bar_frame_on(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        screen: egui::Vec2,
        events: Vec<egui::Event>,
    ) -> BarFrame {
        bar_frame_at(BarSide::Top, ctx, gui, win, screen, events)
    }

    /// Draw the real tab bar for one frame on a screen of the given size, at
    /// the edge of the screen `side` names.
    fn bar_frame_at(
        side: BarSide,
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        screen: egui::Vec2,
        events: Vec<egui::Event>,
    ) -> BarFrame {
        bar_frame_timed(side, ctx, (gui, win), screen, (events, None))
    }

    /// Load the tabs' records and sample the chrome, as every frame of the
    /// real window does before the bar is drawn.
    fn load_and_sample(
        gui: &FreminalGui,
        win: &mut PerWindowState,
    ) -> (ProgramStatusLook, ChromeSnapshotStart) {
        let look = crate::gui::program_status_watch::refresh_program_status(&mut win.tabs);
        let sampled = sample_tab_bar(gui, win, &look);
        (look, sampled)
    }

    /// [`bar_frame_at`] with the frame's time, in seconds, given: egui's
    /// tooltip delay reads it.
    fn bar_frame_timed(
        side: BarSide,
        ctx: &egui::Context,
        (gui, win): (&FreminalGui, &mut PerWindowState),
        screen: egui::Vec2,
        (events, time): (Vec<egui::Event>, Option<f64>),
    ) -> BarFrame {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
            events,
            time,
            ..Default::default()
        };
        let mut frame = None;
        let mut band = egui::Rangef::EVERYTHING;
        let (status_look, sampled) = load_and_sample(gui, win);
        let output = ctx.run_ui(raw_input, |ui| {
            let mut draw = |ui: &mut egui::Ui| {
                let output = gui.show_tab_bar(win, ui, &status_look, sampled);
                band = ui.min_rect().y_range();
                frame = Some(BarFrame {
                    action: output.action,
                    popup: output.popup,
                    tooltip: output.tooltip,
                    drag: output.drag,
                    cursor: egui::CursorIcon::Default,
                    repaint_at_once: false,
                    tab_frames: Vec::new(),
                    tab_looks: Vec::new(),
                    bar: ui.min_rect(),
                    panel_right: ui.max_rect().right(),
                    texts: Vec::new(),
                    text_rects: Vec::new(),
                    shown_text_rects: Vec::new(),
                    rects: Vec::new(),
                    painted: Vec::new(),
                    corners: Vec::new(),
                    circles: Vec::new(),
                    close_glyphs: Vec::new(),
                    selected_fills: 0,
                    shapes: Vec::new(),
                });
            };
            match side {
                BarSide::Top => draw(ui),
                BarSide::TopPanel => {
                    let frame = gui.tab_geometry().panel_frame(&ui.ctx().global_style());
                    egui::Panel::top("tab_bar")
                        .frame(frame)
                        .show(ui, |ui| draw(ui));
                }
                BarSide::Bottom => {
                    let frame = gui.tab_geometry().panel_frame(&ui.ctx().global_style());
                    egui::Panel::bottom("tab_bar")
                        .frame(frame)
                        .show(ui, |ui| draw(ui));
                }
            }
        });
        let selection = ctx.global_style().visuals.selection.bg_fill;
        let mut texts = Vec::new();
        let mut text_rects = Vec::new();
        let mut shown_text_rects = Vec::new();
        let mut rects = Vec::new();
        let mut painted = Vec::new();
        let mut corners = Vec::new();
        let mut circles = Vec::new();
        let mut close_glyphs = Vec::new();
        let mut selected_fills = 0;
        let mut stroked: Vec<StrokedRect> = Vec::new();
        for clipped in &output.shapes {
            collect_stroked_rects(&clipped.shape, &mut stroked);
            collect_texts(&clipped.shape, &mut texts);
            collect_text_rects(
                &clipped.shape,
                clipped.clip_rect,
                &mut text_rects,
                &mut shown_text_rects,
            );
            collect_rects(&clipped.shape, &mut rects);
            collect_painted(&clipped.shape, &mut painted);
            collect_corners(&clipped.shape, &mut corners);
            collect_circles(&clipped.shape, &mut circles);
            collect_close_arms(&clipped.shape, &mut close_glyphs);
            selected_fills += count_fills(&clipped.shape, selection);
        }
        let mut frame = frame.expect("the frame ran");
        frame.cursor = output.platform_output.cursor_icon;
        frame.repaint_at_once = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|viewport| viewport.repaint_delay.is_zero());
        frame.shapes = output.shapes.iter().map(|one| one.shape.clone()).collect();
        output.drop_without_applying_deltas();
        let tabs = tab_frames_of(ctx, &stroked, band);
        frame.tab_frames = tabs.iter().map(|tab| tab.0).collect();
        frame.tab_looks = tabs.iter().map(|tab| (tab.1, tab.2)).collect();
        frame.texts = texts;
        frame.text_rects = text_rects;
        frame.shown_text_rects = shown_text_rects;
        frame.rects = rects;
        frame.painted = painted;
        frame.corners = corners;
        frame.circles = circles;
        frame.close_glyphs = close_glyphs;
        frame.selected_fills = selected_fills;
        frame
    }

    /// Draw a first frame on a `width` wide screen, so tab rects are known.
    /// Returns the context, to draw later frames on, and the frame drawn.
    fn first_frame(
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
    ) -> (egui::Context, BarFrame) {
        let ctx = egui::Context::default();
        let frame = bar_frame(&ctx, gui, win, width, Vec::new());
        (ctx, frame)
    }

    /// The rect tab `index` was drawn in in `frame`, which must not have been
    /// drawn mid-drag (the tabs are then in strip order).
    fn tab_rect(frame: &BarFrame, win: &PerWindowState, index: usize) -> egui::Rect {
        index
            .checked_sub(win.tab_strip_start)
            .and_then(|pos| frame.tab_frames.get(pos).copied())
            .unwrap_or_else(|| panic!("tab {index} was not drawn"))
    }

    /// The indices of the tabs `frame` drew, which must not have been drawn
    /// mid-drag.
    fn drawn_indices(frame: &BarFrame, win: &PerWindowState) -> Vec<usize> {
        let drawn = frame.tab_frames.len();
        (win.tab_strip_start..win.tab_strip_start + drawn).collect()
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
        click_frame_at(BarSide::Top, ctx, gui, win, screen, pos).action
    }

    /// [`click_on`] with the bar at `side`, returning the frame the release
    /// was drawn in.
    fn click_frame_at(
        side: BarSide,
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        screen: egui::Vec2,
        pos: egui::Pos2,
    ) -> BarFrame {
        let moved = vec![egui::Event::PointerMoved(pos)];
        bar_frame_at(side, ctx, gui, win, screen, moved);
        let pressed = vec![pointer_button(pos, true)];
        bar_frame_at(side, ctx, gui, win, screen, pressed);
        let released = vec![pointer_button(pos, false)];
        bar_frame_at(side, ctx, gui, win, screen, released)
    }

    #[test]
    fn long_osc_title_and_long_custom_name_make_tabs_of_the_same_bounded_width() {
        let (gui, mut win) = bar_window(&[LONG_TITLE, "tab", "tab"]);
        // Tab 2 has a long custom name over a short shell title.
        win.tabs.iter_mut().nth(2).expect("tab 2").custom_name = Some(LONG_TITLE.to_owned());
        let (_ctx, frame) = first_frame(&gui, &mut win, 1400.0);

        let widths: Vec<f32> = (0..3).map(|i| tab_rect(&frame, &win, i).width()).collect();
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
            let first = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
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

            let over = tab_rect(&first, &win, 0).center();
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
    fn a_tooltip_that_is_up_goes_when_a_drag_starts_and_stays_away_during_it() {
        let (gui, mut win) = bar_window(&[LONG_TITLE, LONG_TITLE]);
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let full = win
            .tabs
            .iter()
            .nth(1)
            .expect("tab 1")
            .display_name(gui.config.tab_title.policy, &gui.config.tab_title.separator)
            .into_owned();
        // The tooltip may wrap a long name over several rows.
        let shown = |frame: &BarFrame| {
            frame
                .texts
                .iter()
                .filter(|text| text.replace('\n', "") == full)
                .count()
        };

        // Hover the label of tab 1 until its tooltip is up.
        let first = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let press = tab_rect(&first, &win, 1).center() - egui::vec2(20.0, 0.0);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::PointerMoved(press)],
        );
        let mut hovered = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        for _ in 0..4 {
            hovered = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        }
        assert_eq!(shown(&hovered), 1, "setup: the tooltip is up");
        assert_eq!(hovered.tooltip, TabBarTooltip::MayShow);

        // Press and drag past the threshold: the tooltip is gone on the
        // frame the drag starts, and no later frame of the drag has it, on
        // the bar or off it.
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![pointer_button(press, true)],
        );
        let moves = [
            press + egui::vec2(12.0, 0.0),
            press + egui::vec2(12.0, 0.0),
            press + egui::vec2(30.0, 0.0),
            egui::pos2(press.x + 30.0, press.y + 300.0),
            egui::pos2(press.x + 31.0, press.y + 300.0),
        ];
        for (step, to) in moves.into_iter().enumerate() {
            let frame = drag_to(&ctx, &gui, &mut win, 1400.0, to);
            if step > 0 {
                assert_eq!(frame.drag, TabBarDragState::Dragging, "frame {step}");
            }
            assert_eq!(shown(&frame), 0, "frame {step}: no tooltip while dragging");
            assert_eq!(
                frame.tooltip,
                TabBarTooltip::Idle,
                "frame {step}: none may show"
            );
        }
        // Resting in the drag for a while does not bring it back.
        for step in 0..6 {
            let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            assert_eq!(shown(&frame), 0, "rest frame {step}");
            assert_eq!(frame.tooltip, TabBarTooltip::Idle, "rest frame {step}");
        }
    }

    #[test]
    fn a_short_title_tab_is_as_wide_as_the_layout_says() {
        let (gui, mut win) = bar_window(&["a", "b"]);
        let (_ctx, frame) = first_frame(&gui, &mut win, 1400.0);
        assert!((tab_rect(&frame, &win, 0).width() - TAB_MAX_WIDTH).abs() < EPS);
        assert!((tab_rect(&frame, &win, 1).width() - TAB_MAX_WIDTH).abs() < EPS);
    }

    #[test]
    fn tabs_share_the_bar_equally_and_fill_it_between_the_bounds() {
        let (gui, mut win) = bar_window(&["one", LONG_TITLE, "three"]);
        let ctx = egui::Context::default();
        let frame = bar_frame(&ctx, &gui, &mut win, 600.0, Vec::new());

        let widths: Vec<f32> = (0..3).map(|i| tab_rect(&frame, &win, i).width()).collect();
        assert!(widths[0] > TAB_MIN_WIDTH && widths[0] < TAB_MAX_WIDTH);
        assert!(widths.iter().all(|w| (w - widths[0]).abs() < EPS));
        // The tabs, their gaps and the "+" button use exactly the bar.
        assert!(
            (frame.bar.right() - frame.panel_right).abs() < 0.5,
            "drawn to {} of {}",
            frame.bar.right(),
            frame.panel_right
        );
    }

    #[test]
    fn a_tab_keeps_its_width_in_every_state() {
        let (gui, mut win) = bar_window(&["one", LONG_TITLE, "three"]);
        win.tabs.iter_mut().next().expect("tab 0").broadcast_input = true;
        let (ctx, first) = first_frame(&gui, &mut win, 600.0);
        let natural = tab_rect(&first, &win, 1).width();

        // Hovered.
        let over = tab_rect(&first, &win, 1).center();
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            600.0,
            vec![egui::Event::PointerMoved(over)],
        );
        let hovered = bar_frame(&ctx, &gui, &mut win, 600.0, Vec::new());
        assert!(
            (tab_rect(&hovered, &win, 1).width() - natural).abs() < EPS,
            "hovered"
        );

        // Active, with a bell, and being renamed.
        win.tabs
            .iter_mut()
            .nth(1)
            .expect("tab 1")
            .active_pane_mut()
            .expect("pane")
            .bell_active = true;
        win.tabs.switch_to(1).expect("switch");
        let active = bar_frame(&ctx, &gui, &mut win, 600.0, Vec::new());
        assert!(
            (tab_rect(&active, &win, 1).width() - natural).abs() < EPS,
            "active"
        );
        let id = win.tabs.iter().nth(1).expect("tab 1").id;
        win.renaming_tab = Some(id);
        win.rename_buffer = LONG_TITLE.to_owned();
        bar_frame(&ctx, &gui, &mut win, 600.0, Vec::new());
        let renaming = bar_frame(&ctx, &gui, &mut win, 600.0, Vec::new());
        assert!(
            (tab_rect(&renaming, &win, 1).width() - natural).abs() < EPS,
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
                frame.bar.right() <= frame.panel_right + 0.5,
                "active {active}: drawn to {} of {}",
                frame.bar.right(),
                frame.panel_right
            );
            let drawn = drawn_indices(&frame, &win);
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
                assert!(tab_rect(&frame, &win, *index).width() >= TAB_MIN_WIDTH - EPS);
            }
        }
    }

    #[test]
    fn the_plus_button_is_clickable_beside_a_full_strip() {
        let titles = vec![LONG_TITLE; 30];
        let (gui, mut win) = bar_window(&titles);
        let ctx = egui::Context::default();
        let frame = bar_frame(&ctx, &gui, &mut win, 800.0, Vec::new());
        let last = *drawn_indices(&frame, &win).last().expect("a drawn tab");
        // Just inside the bar's right edge, which is the "+" button's.
        let plus = egui::pos2(
            frame.bar.right() - 4.0,
            tab_rect(&frame, &win, last).center().y,
        );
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
        let label = tab_rect(&idle, &win, 1).center() - egui::vec2(20.0, 0.0);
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
        let label = tab_rect(&idle, &win, 1).center() - egui::vec2(20.0, 0.0);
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

    #[test]
    fn dragging_with_the_secondary_button_does_not_pick_a_tab_up() {
        let (gui, mut win) = numbered_window(4);
        let ctx = egui::Context::default();
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let label = tab_rect(&idle, &win, 1).center() - egui::vec2(20.0, 0.0);

        // Press the secondary button on a label and move well past egui's
        // drag threshold, one frame at a time, then let go and rest.
        let mut gesture = vec![
            bar_frame(
                &ctx,
                &gui,
                &mut win,
                1400.0,
                vec![egui::Event::PointerMoved(label)],
            ),
            bar_frame(
                &ctx,
                &gui,
                &mut win,
                1400.0,
                vec![secondary_button(label, true)],
            ),
        ];
        for shift in [12.0, 30.0, 30.0, 60.0] {
            gesture.push(drag_to(
                &ctx,
                &gui,
                &mut win,
                1400.0,
                label + egui::vec2(shift, 0.0),
            ));
            assert_eq!(win.dragging_tab, None, "no drag is held at shift {shift}");
        }
        gesture.push(bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![secondary_button(label + egui::vec2(60.0, 0.0), false)],
        ));
        gesture.push(bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new()));

        for (step, frame) in gesture.iter().enumerate() {
            assert_ne!(
                frame.drag,
                TabBarDragState::Dragging,
                "frame {step}: the bar owns no drag"
            );
            assert_ne!(
                frame.cursor,
                egui::CursorIcon::Grabbing,
                "frame {step}: no closed hand"
            );
        }
        assert_eq!(win.dragging_tab, None);
    }

    /// Start renaming tab `index` of `win`, as the rename action does.
    fn begin_rename(win: &mut PerWindowState, index: usize, text: &str) {
        win.renaming_tab = Some(win.tabs.iter().nth(index).expect("the tab").id);
        win.rename_buffer = text.to_owned();
    }

    #[test]
    fn a_rename_is_cancelled_when_its_tab_leaves_the_drawn_run() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(0).expect("switch");
        let (ctx, wide) = first_frame(&gui, &mut win, 3000.0);
        assert!(
            drawn_indices(&wide, &win).contains(&9),
            "setup: tab 9 is drawn"
        );

        // A background tab is being renamed, then the window narrows until
        // the tab only has its entry in the overflow menu.
        begin_rename(&mut win, 9, "new name");
        let narrow = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert!(
            !drawn_indices(&narrow, &win).contains(&9),
            "setup: tab 9 left the strip"
        );
        assert_eq!(win.renaming_tab, None, "no editor is left for a hidden tab");
        assert!(win.rename_buffer.is_empty(), "the buffer is cleared");
        assert!(matches!(narrow.action, TabBarAction::None));
        assert_eq!(narrow.popup, TabBarPopup::Closed);
        assert_eq!(narrow.drag, TabBarDragState::Idle);

        // It stays cancelled when the tab comes back into view.
        let back = bar_frame(&ctx, &gui, &mut win, 3000.0, Vec::new());
        assert!(drawn_indices(&back, &win).contains(&9), "tab 9 is back");
        assert_eq!(win.renaming_tab, None);
    }

    #[test]
    fn a_rename_is_cancelled_when_its_tab_no_longer_exists() {
        let (gui, mut win) = numbered_window(3);
        let ctx = egui::Context::default();
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        begin_rename(&mut win, 2, "gone");
        win.tabs.close_tab(2).expect("close the tab");
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(win.renaming_tab, None);
        assert_eq!(win.rename_buffer, "");
    }

    #[test]
    fn a_rename_of_a_tab_that_stays_drawn_is_kept_across_frames_and_widths() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(5).expect("switch");
        let (ctx, first) = first_frame(&gui, &mut win, NARROW);
        assert_eq!(drawn_indices(&first, &win), vec![3, 4, 5], "setup: a run");
        begin_rename(&mut win, 4, "kept");
        let id = win.renaming_tab;

        for width in [NARROW, NARROW, 640.0, NARROW + 30.0] {
            let frame = bar_frame(&ctx, &gui, &mut win, width, Vec::new());
            assert!(
                drawn_indices(&frame, &win).contains(&4),
                "setup: tab 4 is drawn at {width}"
            );
            assert_eq!(win.renaming_tab, id, "kept at {width}");
            assert_eq!(win.rename_buffer, "kept", "buffer kept at {width}");
        }
    }

    #[test]
    fn a_rename_is_cancelled_when_the_tab_bar_is_hidden() {
        // One tab with `show_single_tab` off: the bar is not drawn, so the
        // editor never is. Also: a rename of tab A while tab B closes leaves a
        // single tab and a hidden bar.
        let (_gui, mut win) = numbered_window(2);
        begin_rename(&mut win, 0, "stuck");
        win.tabs.close_tab(1).expect("close the other tab");
        assert!(win.renaming_tab.is_some(), "setup: the rename is live");

        FreminalGui::close_editors_of_hidden_tab_bar(&mut win);
        assert_eq!(win.renaming_tab, None, "no editor can be drawn");
        assert!(win.rename_buffer.is_empty(), "the buffer is cleared");
    }

    #[test]
    fn hiding_the_tab_bar_with_no_rename_changes_nothing() {
        let (_gui, mut win) = numbered_window(1);
        win.rename_buffer = "scratch".to_owned();
        FreminalGui::close_editors_of_hidden_tab_bar(&mut win);
        assert_eq!(win.renaming_tab, None);
        assert_eq!(win.rename_buffer, "scratch", "no rename, nothing to clear");
    }

    #[test]
    fn a_rename_survives_a_live_tab_drag_whose_run_still_draws_it() {
        // The drag is cancelled (or not) before the rename is judged, so a
        // drag that goes on over an unchanged strip leaves a rename of a tab
        // in its frozen run alone.
        let (gui, mut win, ctx, natural) = drag_setup(4, 1400.0);
        let (press, pickup) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        assert_eq!(pickup.drag, TabBarDragState::Dragging, "setup: dragging");

        begin_rename(&mut win, 2, "renamed");
        let id = win.renaming_tab;
        for step in 1..=3_u8 {
            let to = press + egui::vec2(10.0_f32.mul_add(f32::from(step), 12.0), 0.0);
            let frame = drag_to(&ctx, &gui, &mut win, 1400.0, to);
            assert_eq!(frame.drag, TabBarDragState::Dragging, "drag frame {step}");
            assert!(win.dragging_tab.is_some(), "the drag goes on at {step}");
            assert_eq!(win.renaming_tab, id, "the rename is kept at {step}");
            assert_eq!(win.rename_buffer, "renamed", "buffer kept at {step}");
        }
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
        settle_at(BarSide::Top, ctx, gui, win, screen)
    }

    /// [`settle_on`] with the bar at `side`.
    fn settle_at(
        side: BarSide,
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        screen: egui::Vec2,
    ) -> BarFrame {
        let mut frame = bar_frame_at(side, ctx, gui, win, screen, Vec::new());
        for _ in 0..15 {
            frame = bar_frame_at(side, ctx, gui, win, screen, Vec::new());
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

    fn assert_the_overflow_button_appears_exactly_when_tabs_overflow(count: usize) {
        let chevron = ChromeIcon::ChevronDown.glyph();
        for width in (300..=1500).step_by(50) {
            let width = u16::try_from(width).map(f32::from).expect("a small width");
            let (gui, mut win) = numbered_window(count);
            let ctx = egui::Context::default();
            let frame = bar_frame(&ctx, &gui, &mut win, width, Vec::new());
            let overflowing = drawn_indices(&frame, &win).len() < count;
            assert_eq!(
                shown(&frame, &chevron) == 1,
                overflowing,
                "{count} tabs in {width}: drawn {:?}",
                drawn_indices(&frame, &win)
            );
        }
    }

    #[test]
    fn the_overflow_button_appears_exactly_when_two_tabs_overflow() {
        assert_the_overflow_button_appears_exactly_when_tabs_overflow(2);
    }

    #[test]
    fn the_overflow_button_appears_exactly_when_six_tabs_overflow() {
        assert_the_overflow_button_appears_exactly_when_tabs_overflow(6);
    }

    #[test]
    fn there_is_no_overflow_button_with_few_tabs() {
        let (gui, mut win) = numbered_window(3);
        let ctx = egui::Context::default();
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(drawn_indices(&frame, &win), vec![0, 1, 2]);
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
                let last = *drawn_indices(&frame, &win).last().expect("a drawn tab");

                assert!(
                    frame.bar.right() <= frame.panel_right + 0.5,
                    "\"+\" drawn to {} of {}",
                    frame.bar.right(),
                    frame.panel_right
                );
                assert!(overflow.right() < frame.bar.right(), "before the \"+\"");
                assert!(
                    tab_rect(&frame, &win, last).right() < overflow.left(),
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
            !drawn_indices(&before, &win).contains(&0),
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
            .find(|i| !drawn_indices(&before, &win).contains(i))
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
        assert!(
            drawn_indices(&after, &win).contains(&left_out),
            "the tab is shown"
        );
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
        let before = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert!(
            !drawn_indices(&before, &win).contains(&9),
            "setup: tab 9 is left out"
        );

        win.tabs.switch_to(9).expect("switch");
        let frame = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert!(drawn_indices(&frame, &win).contains(&9), "tab 9 is drawn");
        assert_eq!(shown(&frame, "tab-09"), 1);
        assert!(overflow_button(&frame).is_some(), "the others are listed");
    }

    #[test]
    fn choosing_a_shown_tab_in_an_offset_run_keeps_the_strip_still() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(5).expect("switch");
        let (ctx, first) = first_frame(&gui, &mut win, NARROW);
        assert_eq!(
            drawn_indices(&first, &win),
            vec![3, 4, 5],
            "setup: an offset run"
        );
        let rect_of_4 = tab_rect(&first, &win, 4);
        let target = rect_of_4.center() - egui::vec2(20.0, 0.0);

        let action = click_at(&ctx, &gui, &mut win, NARROW, target);
        assert!(matches!(action, TabBarAction::SwitchTo(4)));
        gui.dispatch_tab_bar_action(action, &mut win);
        assert_eq!(win.tabs.active_index(), 4);

        let after = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(
            drawn_indices(&after, &win),
            vec![3, 4, 5],
            "the run did not move"
        );
        assert_eq!(
            tab_rect(&after, &win, 4),
            rect_of_4,
            "nor did the tab under the pointer"
        );
    }

    #[test]
    fn a_double_click_in_an_offset_run_renames_the_tab_clicked() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(5).expect("switch");
        let (ctx, first_drawn) = first_frame(&gui, &mut win, NARROW);
        let target = tab_rect(&first_drawn, &win, 4).center() - egui::vec2(20.0, 0.0);

        // The first click switches to the tab, which is applied before the
        // second click lands, as the window does.
        let first = click_at(&ctx, &gui, &mut win, NARROW, target);
        gui.dispatch_tab_bar_action(first, &mut win);
        let between = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(
            drawn_indices(&between, &win),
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
        let (ctx, first) = first_frame(&gui, &mut win, NARROW);
        assert_eq!(drawn_indices(&first, &win), vec![3, 4, 5]);

        win.tabs.switch_to(6).expect("switch");
        let right = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(drawn_indices(&right, &win), vec![4, 5, 6], "one step right");

        win.tabs.switch_to(2).expect("switch");
        let left = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(
            drawn_indices(&left, &win),
            vec![2, 3, 4],
            "left to the active tab"
        );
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
            assert_eq!(
                drawn_indices(&frame, &win),
                vec![0, 1, 2],
                "{width}: every tab"
            );
            let widths: Vec<f32> = (0..3).map(|i| tab_rect(&frame, &win, i).width()).collect();
            assert!(
                widths.iter().all(|w| (w - widths[0]).abs() < EPS),
                "{width}: every tab has the plan's width, got {widths:?}"
            );
            assert!(
                frame.bar.right() <= frame.panel_right + 0.5,
                "{width}: drawn to {} of {}",
                frame.bar.right(),
                frame.panel_right
            );
        }
    }

    /// A drag of tab `from`, frozen to the run `run` of `win`'s tabs, `width`
    /// wide.
    fn drag_of(
        win: &PerWindowState,
        from: usize,
        run: std::ops::Range<usize>,
        width: f32,
    ) -> TabDrag {
        TabDrag {
            from,
            grab_offset: 10.0,
            run_ids: win
                .tabs
                .iter()
                .skip(run.start)
                .take(run.len())
                .map(|tab| tab.id)
                .collect(),
            run,
            slots: Slots {
                left: 0.0,
                width,
                pitch: width + 24.0,
            },
            geometry: DragGeometry::Tabs,
            height: 28.0,
            pointer_x: 5.0,
        }
    }

    #[test]
    fn a_drag_of_a_tab_the_strip_does_not_show_is_cancelled() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(0).expect("switch");
        let (ctx, first) = first_frame(&gui, &mut win, NARROW);
        assert!(
            !drawn_indices(&first, &win).contains(&9),
            "setup: tab 9 is left out"
        );

        // The button is held, so only the missing tab can cancel the drag.
        let pos = egui::pos2(5.0, 5.0);
        let width = tab_rect(&first, &win, 0).width();
        win.dragging_tab = Some(drag_of(&win, 9, 0..3, width));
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
        let (ctx, first) = first_frame(&gui, &mut win, NARROW);
        let pos = egui::pos2(5.0, 5.0);
        let width = tab_rect(&first, &win, 0).width();

        // A shown tab, the button held: the drag goes on.
        win.dragging_tab = Some(drag_of(&win, 1, 0..3, width));
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            NARROW,
            vec![pointer_button(pos, true)],
        );
        assert!(win.dragging_tab.is_some(), "held: still dragging");

        // The release was missed (let go outside the window): nothing is held.
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            NARROW,
            vec![pointer_button(pos, false)],
        );
        win.dragging_tab = Some(drag_of(&win, 1, 0..3, width));
        bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert_eq!(win.dragging_tab, None, "not held: cancelled");
    }

    #[test]
    fn a_drag_is_cancelled_when_the_strip_is_no_longer_the_one_it_began_with() {
        let (gui, mut win) = numbered_window(4);
        let (ctx, first) = first_frame(&gui, &mut win, 1400.0);
        // Over no tab, so the press starts no drag of its own.
        let pos = egui::pos2(5.0, 400.0);
        let width = tab_rect(&first, &win, 0).width();

        // The run it began with, at the width it began with: it goes on. The
        // button is pressed once, and stays held.
        win.dragging_tab = Some(drag_of(&win, 1, 0..4, width));
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![pointer_button(pos, true)],
        );
        assert!(win.dragging_tab.is_some(), "the same strip");

        // The strip lost a tab: not the run the drag began with.
        win.dragging_tab = Some(drag_of(&win, 1, 0..5, width));
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(win.dragging_tab, None, "another run");

        // The window narrowed, so the tabs are narrower than they were.
        win.dragging_tab = Some(drag_of(&win, 1, 0..4, width));
        bar_frame(&ctx, &gui, &mut win, 700.0, Vec::new());
        assert_eq!(win.dragging_tab, None, "another width");
    }

    #[test]
    fn a_tab_menu_stays_open_when_the_overflow_button_appears() {
        let (gui, mut win) = numbered_window(4);
        let wide = 1400.0;
        let (ctx, first) = first_frame(&gui, &mut win, wide);
        assert_eq!(
            drawn_indices(&first, &win),
            vec![0, 1, 2, 3],
            "setup: no overflow"
        );

        // Right-click the active tab's label.
        let label = tab_rect(&first, &win, 3).center() - egui::vec2(20.0, 0.0);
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
        assert_eq!(
            drawn_indices(&narrow, &win),
            vec![1, 2, 3],
            "the run keeps tab 3 and scrolls by the least"
        );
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

    /// The height of the `Modern` bar the tests draw, which an open menu hangs
    /// below.
    const MODERN_BAR_HEIGHT: f32 = 31.0;

    /// The rect of every entry of the open menu: the rectangles painted below
    /// the bar that are one row high.
    fn entry_rects(frame: &BarFrame) -> Vec<egui::Rect> {
        frame
            .rects
            .iter()
            .filter(|rect| rect.top() > MODERN_BAR_HEIGHT && rect.height() < 40.0)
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
        let (gui, mut win, _ctx, open) = open_menu_with_title(MEDIUM_TITLE, screen);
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

        // The widest entry's uncut width, measured as the menu measures it:
        // in the style the menu popup draws its entries in.
        let measure = egui::Context::default();
        measure.global_style_mut(egui::containers::menu::menu_style);
        let mut widest = 0.0_f32;
        let status_look = crate::gui::program_status_watch::refresh_program_status(&mut win.tabs);
        let output = measure.run_ui(egui::RawInput::default(), |ui| {
            let widths = FreminalGui::overflow_entry_widths(
                ui,
                &win.tabs,
                gui.config.tab_title.policy,
                &gui.config.tab_title.separator,
                &status_look,
            );
            widest = widths.into_iter().fold(0.0, f32::max);
        });
        output.drop_without_applying_deltas();
        assert!(
            widest > TAB_MAX_WIDTH && widest < OVERFLOW_MENU_MAX_WIDTH,
            "setup: the widest name is between the bounds, at {widest}"
        );
        assert!(
            (first.width() - widest).abs() <= MEASURED_WIDTH_TOLERANCE,
            "the menu is {} wide, its widest entry measures {widest}",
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

    /// The extent of the entries (`tab-NN` texts) of the open menu above
    /// `bar_top`: its first top and last bottom, and how many are shown.
    fn menu_extent(frame: &BarFrame, bar_top: f32) -> (f32, f32, usize) {
        let entries: Vec<egui::Rect> = frame
            .shown_text_rects
            .iter()
            .filter(|(text, rect)| text.starts_with("tab-") && rect.bottom() <= bar_top)
            .map(|(_, rect)| *rect)
            .collect();
        let top = entries.iter().map(egui::Rect::top).fold(f32::MAX, f32::min);
        let bottom = entries
            .iter()
            .map(egui::Rect::bottom)
            .fold(f32::MIN, f32::max);
        (top, bottom, entries.len())
    }

    #[test]
    fn with_a_bottom_bar_the_overflow_menu_opens_above_it_fits_and_stays_stable() {
        let side = BarSide::Bottom;
        let (gui, mut win) = numbered_window(30);
        win.tabs.switch_to(0).expect("switch");
        let screen = egui::vec2(NARROW, SHORT_SCREEN_HEIGHT);
        let ctx = egui::Context::default();
        bar_frame_at(side, &ctx, &gui, &mut win, screen, Vec::new());
        let before = bar_frame_at(side, &ctx, &gui, &mut win, screen, Vec::new());
        let button = overflow_button(&before).expect("the overflow button");
        let bar_top = before.tab_frames[0].top();
        assert!(bar_top > screen.y / 2.0, "setup: the bar is at the bottom");

        click_frame_at(side, &ctx, &gui, &mut win, screen, button.center());
        let open = settle_at(side, &ctx, &gui, &mut win, screen);
        assert_eq!(open.popup, TabBarPopup::Open);

        // The menu is above the bar, on the screen, and holds several entries
        // (not the one row a room measured below the bar would leave).
        let (top, bottom, shown_count) = menu_extent(&open, bar_top);
        assert!(shown_count >= 3, "only {shown_count} entries are shown");
        assert!(top >= 0.0, "the menu starts on the screen, at {top}");
        assert!(bottom <= bar_top, "and ends above the bar");

        // And it does not change from one frame to the next.
        for step in 0..5 {
            let later = bar_frame_at(side, &ctx, &gui, &mut win, screen, Vec::new());
            let (later_top, later_bottom, later_count) = menu_extent(&later, bar_top);
            assert!(
                (later_top - top).abs() < EPS && (later_bottom - bottom).abs() < EPS,
                "frame {step}: the menu moved from {top}..{bottom} to {later_top}..{later_bottom}"
            );
            assert_eq!(later_count, shown_count, "frame {step}");
        }

        // Scrolled to its end, the last entry is on the screen and reachable.
        let over = open
            .shown_text_rects
            .iter()
            .find(|(text, rect)| text == "tab-02" && rect.bottom() <= bar_top)
            .map(|(_, rect)| rect.center())
            .expect("an entry is in view");
        bar_frame_at(
            side,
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
        bar_frame_at(side, &ctx, &gui, &mut win, screen, vec![wheel]);
        let scrolled = settle_at(side, &ctx, &gui, &mut win, screen);
        let last = scrolled
            .shown_text_rects
            .iter()
            .find(|(text, rect)| text == "tab-29" && rect.bottom() <= bar_top)
            .map(|(_, rect)| *rect)
            .expect("the last entry scrolled into view");
        assert!(last.top() >= 0.0, "on the screen");
        let action = click_frame_at(side, &ctx, &gui, &mut win, screen, last.center()).action;
        assert!(matches!(action, TabBarAction::SwitchTo(29)));
    }

    /// How far from the middle of its tab the close glyph's centre may be, in
    /// points: the glyph's own bearings, and rounding to whole pixels.
    const CLOSE_CENTRE_TOLERANCE: f32 = 1.5;

    /// The rect of the close mark inside `tab`: the glyph's text of a square
    /// tab, or the bounding box of the two segments of a pill's cross.
    fn close_mark_rect(frame: &BarFrame, tab: egui::Rect) -> Option<egui::Rect> {
        let glyph = ChromeIcon::Close.glyph();
        let text = frame
            .text_rects
            .iter()
            .find(|(text, rect)| *text == glyph && tab.contains_rect(*rect))
            .map(|(_, rect)| *rect);
        text.or_else(|| {
            let points: Vec<egui::Pos2> = frame
                .close_glyphs
                .iter()
                .flat_map(|(arm, _)| arm.iter().copied())
                .filter(|point| tab.contains(*point))
                .collect();
            (!points.is_empty()).then(|| egui::Rect::from_points(&points))
        })
    }

    /// For each tab frame of `frame`, how far the centre of the close mark
    /// inside it lies below the middle of the frame (negative: above).
    fn close_glyph_offsets(frame: &BarFrame) -> Vec<f32> {
        frame
            .tab_frames
            .iter()
            .filter_map(|tab| {
                let close = close_mark_rect(frame, *tab)?;
                Some(close.center().y - tab.center().y)
            })
            .collect()
    }

    /// How far one tab's close glyph may sit from another's, in points. Every
    /// tab lays out the same way, so only rounding to whole pixels is left.
    const CLOSE_ALIGNMENT_TOLERANCE: f32 = 0.5;

    #[test]
    fn the_close_button_is_vertically_centred_in_every_tab_on_every_frame() {
        use crate::gui::chrome_style::apply_chrome_spacing;
        use freminal_common::gui_theme::StyleProfile;

        // The default style, and both chrome profiles; the bar drawn straight
        // into the ui, in a top panel as the window does, and in a bottom one.
        for profile in [None, Some(StyleProfile::Modern), Some(StyleProfile::Retro)] {
            for side in [BarSide::Top, BarSide::TopPanel, BarSide::Bottom] {
                let (mut gui, mut win) = numbered_window(3);
                let ctx = egui::Context::default();
                if let Some(profile) = profile {
                    gui.gui_theme = profile.defaults();
                    ctx.global_style_mut(|style| apply_chrome_spacing(style, &profile.defaults()));
                }
                // Pills draw the button on the active tab only; square tabs
                // on every tab.
                let shown = if profile == Some(StyleProfile::Retro) {
                    3
                } else {
                    1
                };
                for step in 0..3 {
                    let screen = egui::vec2(1400.0, SCREEN_HEIGHT);
                    let frame = bar_frame_at(side, &ctx, &gui, &mut win, screen, Vec::new());
                    assert_close_buttons_centred(
                        &frame,
                        shown,
                        &format!("{profile:?} {side:?} frame {step}"),
                    );
                }
            }
        }
    }

    /// Every tab of `frame` has its close glyph in the same place, near the
    /// middle of the tab.
    fn assert_close_buttons_centred(frame: &BarFrame, shown: usize, what: &str) {
        let offsets = close_glyph_offsets(frame);
        assert_eq!(offsets.len(), shown, "{what}");
        let last = offsets[offsets.len() - 1];
        for (index, offset) in offsets.iter().enumerate() {
            assert!(
                offset.abs() <= CLOSE_CENTRE_TOLERANCE,
                "{what}, tab {index}: the close glyph is {offset} below the middle"
            );
            assert!(
                (offset - last).abs() <= CLOSE_ALIGNMENT_TOLERANCE,
                "{what}, tab {index}: the close glyph is {offset} below the middle, \
                 the last tab's is {last}"
            );
        }
    }

    #[test]
    fn the_close_button_stays_centred_in_every_tab_during_a_drag() {
        let (gui, mut win, ctx, natural) = drag_setup(3, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        for (step, shift) in [30.0_f32, 40.0, 50.0].into_iter().enumerate() {
            let frame = drag_to(&ctx, &gui, &mut win, 1400.0, press + egui::vec2(shift, 0.0));
            // The active tab and the floating tab show a button.
            assert_close_buttons_centred(&frame, 2, &format!("drag frame {step}"));
        }
    }

    /// Where a tab's close button is: the centre of its reserved room at the
    /// tab's right edge, inside the frame margin.
    fn close_button_centre(tab: egui::Rect) -> egui::Pos2 {
        egui::pos2(
            tab.right() - 9.0 - crate::gui::chrome_paint::close_button::HIT_WIDTH / 2.0,
            tab.center().y,
        )
    }

    /// How many tab frames of `frame` contain a close glyph.
    fn close_glyph_count(frame: &BarFrame) -> usize {
        close_glyph_offsets(frame).len()
    }

    /// A settled frame of `count` tabs under `profile` with the pointer at
    /// `pos`.
    fn frame_with_pointer(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        pos: egui::Pos2,
    ) -> BarFrame {
        bar_frame(ctx, gui, win, 1400.0, vec![egui::Event::PointerMoved(pos)]);
        bar_frame(ctx, gui, win, 1400.0, Vec::new())
    }

    #[test]
    fn a_modern_close_button_is_on_the_active_and_hovered_tabs_only() {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(close_glyph_count(&idle), 1, "only the active tab");
        let active = idle.tab_frames[0];
        assert!(close_mark_rect(&idle, active).is_some());

        // The pointer on the body of a tab, then on the place of its button.
        let tab = idle.tab_frames[1];
        let body = frame_with_pointer(&ctx, &gui, &mut win, tab.center() - egui::vec2(20.0, 0.0));
        assert_eq!(close_glyph_count(&body), 2, "the hovered tab shows one");
        assert!(body.circles.is_empty(), "no round fill off the button");
        let on_button = frame_with_pointer(&ctx, &gui, &mut win, close_button_centre(tab));
        assert_eq!(
            close_glyph_count(&on_button),
            2,
            "and keeps it under the pointer"
        );
        assert_eq!(
            on_button.circles.len(),
            1,
            "the round fill is under the pointer"
        );
        assert!(on_button.circles[0].0.distance(close_button_centre(tab)) < EPS);
    }

    #[test]
    fn the_label_and_the_tab_do_not_move_when_a_modern_close_button_appears() {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let title = numbered_titles(3)[1].clone();
        let label = text_rect(&idle, &title).expect("the label");
        let hovered = frame_with_pointer(
            &ctx,
            &gui,
            &mut win,
            idle.tab_frames[1].center() - egui::vec2(20.0, 0.0),
        );
        assert_eq!(close_glyph_count(&hovered), 2, "setup: the button appeared");
        assert_eq!(text_rect(&hovered, &title), Some(label));
        assert_eq!(hovered.tab_frames, idle.tab_frames);
    }

    #[test]
    fn a_label_is_cut_at_the_same_place_with_and_without_a_close_button() {
        let (mut gui, mut win) = bar_window(&[LONG_TITLE, LONG_TITLE]);
        gui.gui_theme = StyleProfile::Modern.defaults();
        let ctx = egui::Context::default();
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let hovered = frame_with_pointer(&ctx, &gui, &mut win, idle.tab_frames[1].center());
        assert_eq!(idle.texts, hovered.texts, "the same cut label");
    }

    #[test]
    fn a_click_on_the_button_of_a_hovered_idle_tab_closes_it() {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let at = close_button_centre(idle.tab_frames[2]);
        let action = click_at(&ctx, &gui, &mut win, 1400.0, at);
        assert!(matches!(action, TabBarAction::Close(2)));
    }

    /// A settled `Modern` bar of three tabs, and where the close button of its
    /// idle last tab would be.
    fn bar_and_idle_slot() -> (FreminalGui, PerWindowState, egui::Context, egui::Pos2) {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let at = close_button_centre(idle.tab_frames[2]);
        (gui, win, ctx, at)
    }

    #[test]
    fn a_press_in_the_frame_the_pointer_arrives_on_an_idle_tabs_button_slot_selects_it() {
        let (gui, mut win, ctx, at) = bar_and_idle_slot();
        // Move and press in one frame, as a tap does: the button is not drawn
        // until the tab has been hovered for a frame, so the press lands on
        // the kept room, which acts as part of the tab.
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::PointerMoved(at), pointer_button(at, true)],
        );
        let released = bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![pointer_button(at, false)],
        );
        assert!(
            matches!(released.action, TabBarAction::SwitchTo(2)),
            "the tab is selected, not closed: close={}",
            matches!(released.action, TabBarAction::Close(_))
        );
    }

    #[test]
    fn a_secondary_press_in_the_arrival_frame_on_an_idle_tabs_slot_opens_its_menu() {
        let (gui, mut win, ctx, at) = bar_and_idle_slot();
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![
                egui::Event::PointerMoved(at),
                secondary_button(at, true),
                secondary_button(at, false),
            ],
        );
        let open = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(open.popup, TabBarPopup::Open, "the context menu is open");
    }

    #[test]
    fn a_press_and_drag_from_an_idle_tabs_slot_picks_the_tab_up() {
        let (gui, mut win, ctx, at) = bar_and_idle_slot();
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::PointerMoved(at), pointer_button(at, true)],
        );
        let mut grabbing = false;
        for step in 1..=3_u8 {
            let to = at - egui::vec2(20.0 * f32::from(step), 0.0);
            let frame = bar_frame(
                &ctx,
                &gui,
                &mut win,
                1400.0,
                vec![egui::Event::PointerMoved(to)],
            );
            grabbing |= frame.cursor == egui::CursorIcon::Grabbing;
        }
        assert!(grabbing, "the drag began");
    }

    /// Run the bar for `frames` frames of 50 ms from `from` seconds, with the
    /// pointer where earlier events left it, and return the last frame and the
    /// time after it.
    fn run_timed(
        ctx: &egui::Context,
        (gui, win): (&FreminalGui, &mut PerWindowState),
        events: Vec<egui::Event>,
        (from, frames): (f64, u8),
    ) -> (BarFrame, f64) {
        let screen = egui::vec2(1400.0, SCREEN_HEIGHT);
        let mut time = from;
        let mut events = Some(events);
        let mut last = None;
        for _ in 0..frames {
            let frame = bar_frame_timed(
                BarSide::Top,
                ctx,
                (gui, win),
                screen,
                (events.take().unwrap_or_default(), Some(time)),
            );
            last = Some(frame);
            time += 0.05;
        }
        (last.expect("at least one frame"), time)
    }

    /// Rest the pointer at `at` for two seconds, long past any tooltip delay,
    /// then move it to `to` (or off the window when `to` is `None`) in one
    /// frame, and run three more frames. Returns the frame resting and the
    /// last frame.
    fn rest_then_leave(
        profile: StyleProfile,
        rest: fn(&BarFrame) -> egui::Pos2,
        to: Option<egui::Pos2>,
    ) -> (BarFrame, BarFrame) {
        let (gui, mut win, ctx) = profile_bar(3, profile);
        let (_, t) = run_timed(&ctx, (&gui, &mut win), Vec::new(), (0.0, 3));
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let at = rest(&idle);
        let (resting, t) = run_timed(
            &ctx,
            (&gui, &mut win),
            vec![egui::Event::PointerMoved(at)],
            (t, 40),
        );
        let leave = to.map_or(egui::Event::PointerGone, egui::Event::PointerMoved);
        let (left, _) = run_timed(&ctx, (&gui, &mut win), vec![leave], (t, 3));
        (resting, left)
    }

    /// Where the pointer rests: on the label of an idle tab, where a tooltip
    /// opens, or on the close button of one, which has none.
    #[derive(Debug, Clone, Copy)]
    enum RestOn {
        Label,
        CloseButton,
    }

    /// Where the pointer goes after resting: a point in the terminal below the
    /// bar, or out of the window.
    #[derive(Debug, Clone, Copy)]
    enum LeaveTo {
        Terminal,
        Window,
    }

    /// What the bar draws on each of the frames after the pointer, resting on
    /// it, leaves: whether the tab's hover fill and the button's circle are
    /// gone, frame by frame, with no input after the leave event.
    fn cleared_frame_by_frame(rest: RestOn, leave: LeaveTo) -> [bool; 3] {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
        let (_, t) = run_timed(&ctx, (&gui, &mut win), Vec::new(), (0.0, 3));
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let at = match rest {
            RestOn::Label => idle.tab_frames[2].center() - egui::vec2(20.0, 0.0),
            RestOn::CloseButton => close_button_centre(idle.tab_frames[2]),
        };
        let (_, mut t) = run_timed(
            &ctx,
            (&gui, &mut win),
            vec![egui::Event::PointerMoved(at)],
            (t, 40),
        );
        let mut events = vec![match leave {
            LeaveTo::Terminal => egui::Event::PointerMoved(egui::pos2(300.0, 300.0)),
            LeaveTo::Window => egui::Event::PointerGone,
        }];
        let mut cleared = [false; 3];
        for slot in &mut cleared {
            let (frame, next) =
                run_timed(&ctx, (&gui, &mut win), std::mem::take(&mut events), (t, 1));
            t = next;
            *slot = frame.tab_looks[2].0 == egui::Color32::TRANSPARENT && frame.circles.is_empty();
        }
        cleared
    }

    /// A pointer that moves down to the terminal clears the hover on the frame
    /// it moves. One that goes out of the window leaves egui's hover standing
    /// for that frame and clears it on the next, which the window presents
    /// because the damage staging asks for it.
    #[test]
    fn the_bar_clears_its_hover_on_the_leave_frame_or_the_one_after_with_no_more_input() {
        for rest in [RestOn::Label, RestOn::CloseButton] {
            assert_eq!(
                cleared_frame_by_frame(rest, LeaveTo::Terminal),
                [true, true, true],
                "{rest:?} to the terminal"
            );
            assert_eq!(
                cleared_frame_by_frame(rest, LeaveTo::Window),
                [false, true, true],
                "{rest:?} out of the window"
            );
        }
    }

    #[test]
    fn the_bar_draws_no_hover_once_the_pointer_has_left_it_for_good() {
        for (rest, leave) in [
            (RestOn::Label, LeaveTo::Terminal),
            (RestOn::Label, LeaveTo::Window),
            (RestOn::CloseButton, LeaveTo::Terminal),
            (RestOn::CloseButton, LeaveTo::Window),
        ] {
            let rest_at: fn(&BarFrame) -> egui::Pos2 = match rest {
                RestOn::Label => |f| f.tab_frames[2].center() - egui::vec2(20.0, 0.0),
                RestOn::CloseButton => |f| close_button_centre(f.tab_frames[2]),
            };
            let to = match leave {
                LeaveTo::Terminal => Some(egui::pos2(300.0, 300.0)),
                LeaveTo::Window => None,
            };
            let (resting, left) = rest_then_leave(StyleProfile::Modern, rest_at, to);
            let what = format!("{rest:?} -> {leave:?}");
            // The setup did rest on a hover: the tab's fill, or the button's
            // circle, and a tooltip for the label.
            assert_ne!(resting.tab_looks[2].0, egui::Color32::TRANSPARENT, "{what}");
            assert_eq!(
                matches!(resting.tooltip, TabBarTooltip::MayShow),
                matches!(rest, RestOn::Label),
                "{what}: a tooltip opened for the label only"
            );
            assert_eq!(
                resting.circles.len(),
                usize::from(matches!(rest, RestOn::CloseButton))
            );
            // Then the bar draws neither.
            assert_eq!(
                left.tab_looks[2].0,
                egui::Color32::TRANSPARENT,
                "{what}: the tab's hover fill is gone"
            );
            assert!(
                left.circles.is_empty(),
                "{what}: the button's circle is gone"
            );
            assert_eq!(
                left.close_glyphs.len(),
                2,
                "{what}: only the active tab's button, two segments"
            );
        }
    }

    #[test]
    fn the_close_button_hit_area_is_22_by_24_points_and_the_bar_stays_31_tall() {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let centre = close_button_centre(idle.tab_frames[2]);
        // Hover the tab so its button exists, then click at each edge.
        for (dx, dy) in [(-10.5, 0.0), (10.5, 0.0), (0.0, -11.5), (0.0, 11.5)] {
            let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let at = close_button_centre(idle.tab_frames[2]) + egui::vec2(dx, dy);
            let action = click_at(&ctx, &gui, &mut win, 1400.0, at);
            assert!(
                matches!(action, TabBarAction::Close(2)),
                "a click {dx}, {dy} from the centre closes the tab"
            );
        }
        // Outside the hit area, a click is the tab's: it does not close.
        let (gui2, mut win2, ctx2) = profile_bar(3, StyleProfile::Modern);
        bar_frame(&ctx2, &gui2, &mut win2, 1400.0, Vec::new());
        let action = click_at(
            &ctx2,
            &gui2,
            &mut win2,
            1400.0,
            centre + egui::vec2(-14.0, 0.0),
        );
        assert!(!matches!(action, TabBarAction::Close(_)));
        let height = panel_height(&ctx, &gui, &mut win);
        assert!((height - 31.0).abs() < 0.6, "the bar is {height} tall");
    }

    #[test]
    fn under_the_pointer_the_circle_is_the_text_colour_and_the_glyph_the_fill() {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
        let style = ctx.global_style();
        let v = &style.visuals;
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        // The active tab, then a hovered background tab.
        let cases = [
            (0, v.selection.stroke.color, v.selection.bg_fill),
            (
                2,
                v.widgets.hovered.fg_stroke.color,
                v.widgets.hovered.bg_fill,
            ),
        ];
        for (tab, text, under) in cases {
            let at = close_button_centre(idle.tab_frames[tab]);
            let resting = frame_with_pointer(&ctx, &gui, &mut win, egui::pos2(700.0, 300.0));
            assert_eq!(resting.circles, []);
            let on = frame_with_pointer(&ctx, &gui, &mut win, at);
            assert_eq!(on.circles.len(), 1, "tab {tab}");
            assert_eq!(
                on.circles[0].1, text,
                "tab {tab}: the circle is the text colour"
            );
            assert!(
                on.close_glyphs.iter().any(|(_, colour)| *colour == under),
                "tab {tab}: the glyph is the fill under the button: {:?}",
                on.close_glyphs
            );
        }
    }

    /// The colours the label of tab `index` and its bell are drawn in, and
    /// whether the tab has its hover fill, with the pointer `below` the top
    /// of its frame, or nowhere near. The tab is in the background.
    fn belled_tab_colours(
        profile: StyleProfile,
        index: usize,
        below: Option<f32>,
    ) -> ([egui::Color32; 2], bool, egui::style::Widgets) {
        let (gui, mut win, ctx) = profile_bar(3, profile);
        // In many themes the two colours are the same one.
        let v = crate::gui::chrome_style::build_visuals(
            &profile.defaults(),
            &freminal_common::themes::ONE_DARK,
            1.0,
        );
        ctx.global_style_mut(|style| style.visuals = v);
        win.tabs.switch_to((index + 1) % 3).expect("another tab");
        let tab = win.tabs.iter_mut().nth(index).expect("the tab");
        tab.active_pane_mut().expect("a pane").bell_active = true;
        let size = egui::vec2(1400.0, SCREEN_HEIGHT);
        let top = BarSide::TopPanel;
        bar_frame_at(top, &ctx, &gui, &mut win, size, Vec::new());
        let idle = bar_frame_at(top, &ctx, &gui, &mut win, size, Vec::new());
        if let Some(below) = below {
            let at = idle.tab_frames[index].center_top() + egui::vec2(0.0, below);
            let to = vec![egui::Event::PointerMoved(at)];
            bar_frame_at(top, &ctx, &gui, &mut win, size, to);
        }
        let now = bar_frame_at(top, &ctx, &gui, &mut win, size, Vec::new());
        let widgets = ctx.global_style().visuals.widgets.clone();
        let inks = [
            format!("tab-{index:02}"),
            crate::gui::icons::ChromeIcon::Bell.glyph(),
        ]
        .map(|text| {
            let mut shapes = now.shapes.iter();
            let ink = shapes.find_map(|shape| text_colour_of(shape, &text));
            ink.expect("it is painted")
        });
        (inks, now.tab_looks[index] != idle.tab_looks[index], widgets)
    }

    /// The text of a hovered tab has the colour made for the hover fill, and
    /// it changes together with the fill: also where egui still counts the
    /// pointer as over the tab although it is just below the frame.
    #[test]
    fn the_text_of_a_tab_goes_with_its_fill() {
        for (profile, height) in [(StyleProfile::Modern, 26_u8), (StyleProfile::Retro, 31)] {
            for index in 0..3 {
                let (inks, hovered, widgets) = belled_tab_colours(profile, index, None);
                assert!(!hovered, "setup");
                assert_ne!(
                    widgets.inactive.fg_stroke.color, widgets.hovered.fg_stroke.color,
                    "setup"
                );
                assert_eq!(inks, [widgets.inactive.fg_stroke.color; 2]);
                for below in 1..height + 14 {
                    let what = format!("{profile:?}, tab {index}, {below} below its top");
                    let at = Some(f32::from(below));
                    let (inks, hovered, widgets) = belled_tab_colours(profile, index, at);
                    assert!(hovered || below >= height, "{what}: not hovered");
                    let look = if hovered {
                        widgets.hovered
                    } else {
                        widgets.inactive
                    };
                    assert_eq!(inks, [look.fg_stroke.color; 2], "{what}");
                }
            }
        }
    }

    /// A tab looks hovered up to the edges of its frame, and just outside it
    /// where egui would still give it a click, but not in the empty room under
    /// it; the other tabs do not.
    #[test]
    fn a_tab_looks_hovered_to_its_edges_and_as_far_as_a_click_reaches_it() {
        let size = egui::vec2(1400.0, SCREEN_HEIGHT);
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            for side in [BarSide::TopPanel, BarSide::Bottom] {
                let (gui, mut win, ctx) = profile_bar(4, profile);
                bar_frame_at(side, &ctx, &gui, &mut win, size, Vec::new());
                let idle = bar_frame_at(side, &ctx, &gui, &mut win, size, Vec::new());
                let tab = idle.tab_frames[2];
                let middle = tab.center_top();
                let mut outside = 0;
                for (at, place) in [
                    (tab.left_top() + egui::vec2(1.0, 1.0), "a corner"),
                    (tab.right_bottom() - egui::vec2(1.0, 1.0), "a corner"),
                    (middle - egui::vec2(0.0, 1.0), "above"),
                    (middle - egui::vec2(0.0, 2.0), "above"),
                    (middle - egui::vec2(0.0, 12.0), "above"),
                ]
                .into_iter()
                .chain((1..=12_u8).map(|below| {
                    let below = egui::vec2(0.0, f32::from(below));
                    (tab.center_bottom() + below, "below")
                })) {
                    let what = format!("{profile:?} {side:?} {place} {at:?}");
                    let to = vec![egui::Event::PointerMoved(at)];
                    bar_frame_at(side, &ctx, &gui, &mut win, size, to);
                    let now = bar_frame_at(side, &ctx, &gui, &mut win, size, Vec::new());
                    let label = now.cursor == egui::CursorIcon::PointingHand;
                    let hovered = now.tab_looks[2] != idle.tab_looks[2];
                    assert_eq!(hovered, label || tab.contains(at), "{what}");
                    outside += usize::from(hovered && !tab.contains(at));
                    for other in [0, 1, 3] {
                        assert_eq!(now.tab_looks[other], idle.tab_looks[other], "{what}");
                    }
                }
                if profile == StyleProfile::Modern {
                    assert!(outside > 0, "setup: {side:?} never reached past the frame");
                }
            }
        }
    }

    /// A tab pressed with the secondary button does not stay lit once the
    /// pointer is elsewhere, with the button still down.
    #[test]
    fn a_tab_held_by_the_secondary_button_is_lit_only_under_the_pointer() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let (gui, mut win, ctx) = profile_bar(4, profile);
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let [first, held] = [1, 3].map(|tab| idle.tab_frames[tab].center());
            frame_with_pointer(&ctx, &gui, &mut win, held);
            let press = vec![secondary_button(held, true)];
            bar_frame(&ctx, &gui, &mut win, 1400.0, press);
            frame_with_pointer(&ctx, &gui, &mut win, egui::pos2(700.0, 300.0));
            let gone = vec![egui::Event::PointerGone];
            bar_frame(&ctx, &gui, &mut win, 1400.0, gone);
            let away = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            assert_eq!(away.tab_looks, idle.tab_looks, "{profile:?}: outside");

            let back = frame_with_pointer(&ctx, &gui, &mut win, first);

            assert_ne!(back.tab_looks[1], idle.tab_looks[1], "{profile:?}");
            for other in [0, 2, 3] {
                assert_eq!(back.tab_looks[other], idle.tab_looks[other], "{profile:?}");
            }
        }
    }

    /// What lies over the bar in a layer of its own, as a menu does, does not
    /// light the tab behind it.
    #[test]
    fn a_widget_over_the_bar_does_not_light_the_tab_behind_it() {
        let ctx = egui::Context::default();
        let tab = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 60.0));
        let frame = |events, above: egui::Order| {
            let raw = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut seen = (false, false);
            let output = ctx.run_ui(raw, |ui| {
                seen.0 = FreminalGui::tab_is_hovered(ui, tab);
                egui::Area::new(egui::Id::unique("over"))
                    .order(above)
                    .fixed_pos(egui::pos2(40.0, 15.0))
                    .show(ui.ctx(), |ui| seen.1 = ui.button("over").hovered());
            });
            output.drop_without_applying_deltas();
            seen
        };
        let over = egui::Event::PointerMoved(egui::pos2(50.0, 25.0));
        for events in [Vec::new(), Vec::new(), vec![over]] {
            frame(events, egui::Order::Foreground);
        }

        let (lit, button) = frame(Vec::new(), egui::Order::Foreground);

        assert!(button, "setup: the pointer is on the button");
        assert!(!lit);
    }

    /// The icons beside a tab's name have the colour they are given, which is
    /// the name's, unless they stand for something that needs attention.
    #[test]
    fn a_tabs_icons_have_the_colour_of_its_name() {
        let (_, mut win, ctx) = profile_bar(1, StyleProfile::Modern);
        tab_with_every_status_icon(&mut win, 0);
        let tab = win.tabs.iter().next().expect("the tab");
        let ink = egui::Color32::from_rgb(1, 2, 3);
        let marks = (
            EchoState::Normal,
            TabBellDot::Shown,
            Some(ProgramStatusBadge::Done),
        );
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = FreminalGui::show_status_icons(ui, tab, marks, ink);
        });
        for icon in [
            ChromeIcon::Broadcast,
            ChromeIcon::Bell,
            ProgramStatusBadge::Done.icon(),
        ] {
            let mut shapes = output.shapes.iter();
            let drawn = shapes.find_map(|one| text_colour_of(&one.shape, &icon.glyph()));
            assert_eq!(drawn, Some(ink), "{icon:?}");
        }
        output.drop_without_applying_deltas();
    }

    /// The style gallery shows a tab's text as the bar does.
    #[test]
    fn a_gallery_tab_has_the_text_colour_of_its_look() {
        use crate::gui::menu::GalleryTabState;

        let (gui, _, ctx) = profile_bar(1, StyleProfile::Modern);
        let v = crate::gui::chrome_style::build_visuals(
            &StyleProfile::Modern.defaults(),
            &freminal_common::themes::ONE_DARK,
            1.0,
        );
        ctx.global_style_mut(|style| style.visuals = v.clone());
        for (state, ink) in [
            (GalleryTabState::Active, v.selection.stroke.color),
            (GalleryTabState::Hovered, v.widgets.hovered.fg_stroke.color),
            (GalleryTabState::Idle, v.widgets.inactive.fg_stroke.color),
            (GalleryTabState::Belled, v.widgets.inactive.fg_stroke.color),
        ] {
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                FreminalGui::gallery_tab(ui, gui.tab_geometry(), state, "name");
            });
            let mut shapes = output.shapes.iter();
            let drawn = shapes.find_map(|one| text_colour_of(&one.shape, "name"));
            assert_eq!(drawn, Some(ink));
            output.drop_without_applying_deltas();
        }
    }

    /// A tab that appears under the pointer looks hovered from its first
    /// frame, before egui has seen any of its widgets.
    #[test]
    fn a_tab_that_appears_under_the_pointer_looks_hovered_at_once() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let (gui, mut win, ctx) = profile_bar(4, profile);
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let at = idle.tab_frames[2].center();

            let (gui, mut win, ctx) = profile_bar(2, profile);
            frame_with_pointer(&ctx, &gui, &mut win, at);
            win.tabs = profile_bar(4, profile).1.tabs;
            let first = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());

            assert!(first.tab_frames[2].contains(at), "setup");
            assert_ne!(first.tab_looks[2], idle.tab_looks[2], "{profile:?}");
            assert_eq!(first.tab_looks[3], idle.tab_looks[3], "{profile:?}");
        }
    }

    /// The centre of the close cross in `tab` of `frame`: the middle of the
    /// bounding box of its two segments.
    fn cross_centre(frame: &BarFrame, tab: egui::Rect) -> egui::Pos2 {
        close_mark_rect(frame, tab)
            .expect("the tab draws a close cross")
            .center()
    }

    #[test]
    fn the_cross_and_the_circle_share_one_centre_on_the_pill_at_every_scale_factor() {
        for ppp in [1.0_f32, 1.25, 1.5, 2.0] {
            let tolerance = 0.5 / ppp + 1e-3;
            // The active tab, and an inactive one the pointer is over.
            for tab in [0_usize, 2] {
                for hovered in [false, true] {
                    let what = format!("ppp {ppp}, tab {tab}, hovered {hovered}");
                    let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
                    ctx.set_pixels_per_point(ppp);
                    bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
                    let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
                    let pill = idle.tab_frames[tab];
                    let slot = close_button_centre(pill);
                    let at = if hovered {
                        slot
                    } else {
                        pill.center() - egui::vec2(20.0, 0.0)
                    };
                    let frame = frame_with_pointer(&ctx, &gui, &mut win, at);
                    let cross = cross_centre(&frame, pill);
                    assert!(
                        (cross.y - pill.center().y).abs() <= tolerance,
                        "{what}: the cross is {} off the pill's middle",
                        cross.y - pill.center().y
                    );
                    assert!(
                        (cross.x - slot.x).abs() <= tolerance,
                        "{what}: the cross is {} off the room's middle",
                        cross.x - slot.x
                    );
                    if hovered {
                        assert_eq!(frame.circles.len(), 1, "{what}");
                        let circle = frame.circles[0].0;
                        assert!(
                            (circle - cross).abs().max_elem() <= tolerance,
                            "{what}: the circle {circle:?} and the cross {cross:?} differ"
                        );
                        assert!(
                            (circle.y - pill.center().y).abs() <= tolerance,
                            "{what}: the circle is off the pill's middle"
                        );
                    } else {
                        assert_eq!(frame.circles, [], "{what}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_resting_glyph_is_the_muted_text_colour_and_has_no_circle() {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let on_body = frame_with_pointer(
            &ctx,
            &gui,
            &mut win,
            idle.tab_frames[2].center() - egui::vec2(20.0, 0.0),
        );
        assert_eq!(on_body.circles, []);
        let text = ctx.global_style().visuals.widgets.hovered.fg_stroke.color;
        let muted =
            text.gamma_multiply(crate::gui::chrome_paint::close_button::RESTING_GLYPH_STRENGTH);
        assert!(
            on_body
                .close_glyphs
                .iter()
                .any(|(_, colour)| *colour == muted),
            "{:?}",
            on_body.close_glyphs
        );
    }

    #[test]
    fn every_retro_tab_shows_its_close_button() {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Retro);
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(close_glyph_count(&idle), 3);
    }

    /// How many close buttons the context remembers as drawn.
    fn remembered_close_buttons(ctx: &egui::Context) -> usize {
        crate::gui::chrome_paint::close_button::remembered(ctx)
    }

    #[test]
    fn closing_a_tab_that_showed_its_close_button_leaves_no_marker() {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(remembered_close_buttons(&ctx), 1, "the active tab's");
        // The pointer on tab 2 brings its button up.
        frame_with_pointer(&ctx, &gui, &mut win, idle.tab_frames[2].center());
        assert_eq!(remembered_close_buttons(&ctx), 2, "and the hovered tab's");

        gui.dispatch_tab_bar_action(TabBarAction::Close(2), &mut win);
        for _ in 0..4 {
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        }

        assert_eq!(win.tabs.tab_count(), 2);
        assert_eq!(remembered_close_buttons(&ctx), 1, "only the active tab's");
    }

    /// A top-panel bar of three tabs: its context, the panel's rect as the
    /// window publishes it, and the rect of the second tab.
    fn hover_reach_bar() -> (
        FreminalGui,
        PerWindowState,
        egui::Context,
        egui::Rect,
        egui::Rect,
    ) {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
        let height = panel_height(&ctx, &gui, &mut win);
        let size = egui::vec2(1400.0, SCREEN_HEIGHT);
        bar_frame_at(BarSide::TopPanel, &ctx, &gui, &mut win, size, Vec::new());
        let idle = bar_frame_at(BarSide::TopPanel, &ctx, &gui, &mut win, size, Vec::new());
        let panel = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, height));
        (gui, win, ctx, panel, idle.tab_frames[1])
    }

    /// Whether the second tab is drawn hovered, with the pointer at `pos`.
    fn second_tab_hovered(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        pos: egui::Pos2,
    ) -> bool {
        let size = egui::vec2(1400.0, SCREEN_HEIGHT);
        let panel_side = BarSide::TopPanel;
        bar_frame_at(
            panel_side,
            ctx,
            gui,
            win,
            size,
            vec![egui::Event::PointerMoved(pos)],
        );
        let frame = bar_frame_at(panel_side, ctx, gui, win, size, Vec::new());
        // A background tab at rest has no fill.
        frame.tab_looks[1].0 != egui::Color32::TRANSPARENT
    }

    #[test]
    fn egui_still_hovers_a_tab_with_the_pointer_in_the_band_under_it() {
        let (gui, mut win, ctx, panel, tab) = hover_reach_bar();
        let reach = ctx.global_style().interaction.interact_radius;
        assert!(reach >= 4.0, "egui's default hover reach is several points");
        assert!(
            tab.bottom() + GROUP_LINE_BAND <= panel.bottom() + EPS,
            "setup: the band is part of the bar"
        );
        let x = close_button_centre(tab).x;

        assert!(!second_tab_hovered(
            &ctx,
            &gui,
            &mut win,
            egui::pos2(x, tab.bottom() + reach + 3.0)
        ));
        // Egui's reach is from the tab's own frame, and it reaches into the
        // band under it.
        for below in [1.0, 3.0] {
            assert!(
                second_tab_hovered(&ctx, &gui, &mut win, egui::pos2(x, tab.bottom() + below)),
                "{below} pt below the tab"
            );
        }
        assert!(
            !second_tab_hovered(
                &ctx,
                &gui,
                &mut win,
                egui::pos2(x, tab.bottom() + reach + 3.0)
            ),
            "and not once beyond the reach"
        );
    }

    /// Publish what a drawn frame publishes about the window's chrome and its
    /// one pane: the bar's rect, egui's hover reach and the terminal below.
    fn publish_drawn_window(win: &mut PerWindowState, ctx: &egui::Context, panel: egui::Rect) {
        let central = egui::Rect::from_min_max(
            egui::pos2(0.0, panel.bottom()),
            egui::pos2(1400.0, SCREEN_HEIGHT),
        );
        win.published.publish_chrome_head_rects(vec![panel]);
        win.published
            .publish_chrome_hover_reach(ctx.global_style().interaction.interact_radius);
        win.published.publish_cached_central_rect(central);
        let pane = win.tabs.active_tab().active_pane;
        win.published.publish_pane_pointer_report_inputs(
            pane,
            crate::gui::published_frame_state::PanePointerReportInputs {
                terminal_rect: central,
                cell_size: egui::vec2(8.0, 16.0),
                pixels_per_point: 1.0,
                modal_or_drag: false,
                context_menu: false,
                search_overlay: false,
                command_history: false,
                scrollbar_drag: false,
                scrollbar_hit_rect: None,
            },
        );
    }

    /// What the window decides at one `CursorMoved`.
    struct MotionStep {
        /// Whether the event loop schedules a frame for it.
        scheduled: bool,
        /// Whether the tab under the pointer's column is drawn hovered in the
        /// frame the event leads to.
        tab_hovered: bool,
        /// What the frame's damage decision makes of the pointer.
        chrome: crate::gui::chrome_damage::PointerChrome,
        /// Whether that frame presents the chrome again, for a hover it
        /// cleared.
        presents_chrome: bool,
    }

    /// Move the pointer down the second tab's close-button column through
    /// `ys` as the window does: each position goes through the app's
    /// pointer-motion gate and the event loop's scheduling decision, and a
    /// scheduled frame is drawn and judged by the damage decision.
    fn slow_exit(
        gui: &mut FreminalGui,
        win: PerWindowState,
        ctx: &egui::Context,
        panel: egui::Rect,
        tab: egui::Rect,
        ys: &[f32],
    ) -> Vec<MotionStep> {
        use freminal_windowing::{App, PointerMotionPositions};

        let id = window_id();
        let mut win = win;
        publish_drawn_window(&mut win, ctx, panel);
        let x = close_button_centre(tab).x;
        let mut previous: Option<egui::Pos2> = None;
        let mut previous_needed = true;
        let mut steps = Vec::new();
        for &y in ys {
            let at = egui::pos2(x, y);
            gui.windows.insert(id, win);
            let needed = gui.pointer_motion_needs_repaint(
                id,
                PointerMotionPositions {
                    previous,
                    current: at,
                },
            );
            win = gui
                .windows
                .remove(&id)
                .expect("the window was just put back");
            let scheduled =
                freminal_windowing::should_schedule_cursor_moved(false, previous_needed, needed);
            previous = Some(at);
            previous_needed = needed;

            // The pointer reaches egui whether or not a frame is scheduled; a
            // scheduled frame then draws it.
            let size = egui::vec2(1400.0, SCREEN_HEIGHT);
            let panel_side = BarSide::TopPanel;
            let central = egui::Rect::from_min_max(
                egui::pos2(0.0, panel.bottom()),
                egui::pos2(1400.0, SCREEN_HEIGHT),
            );
            let (tab_hovered, presents_chrome) = if scheduled {
                let frame = bar_frame_at(
                    panel_side,
                    ctx,
                    gui,
                    &mut win,
                    size,
                    vec![egui::Event::PointerMoved(at)],
                );
                // The frame's real damage decision, which also moves the
                // window's memory of where the pointer was.
                let damage =
                    crate::gui::app_impl::stage_pointer_frame_for_test(gui, &mut win, ctx, central);
                (
                    frame.tab_looks[1].0 != egui::Color32::TRANSPARENT,
                    matches!(
                        damage,
                        freminal_windowing::FrameDamage::Full
                            | freminal_windowing::FrameDamage::Partial(_)
                    ),
                )
            } else {
                // Egui sees the motion with the next frame: not drawn here.
                (false, false)
            };
            steps.push(MotionStep {
                scheduled,
                tab_hovered,
                chrome: win.pointer_chrome,
                presents_chrome,
            });
        }
        steps
    }

    #[test]
    fn a_slow_exit_from_the_close_button_into_the_terminal_presents_the_cleared_bar_once() {
        use crate::gui::chrome_damage::PointerChrome;

        let (mut gui, win, ctx, panel, tab) = hover_reach_bar();
        let reach = ctx.global_style().interaction.interact_radius;
        let bottom = panel.bottom();
        let ys = [
            tab.center().y,
            tab.bottom(),
            bottom + 1.0,
            bottom + 3.0,
            bottom + reach,
            bottom + reach + 2.0,
            bottom + 20.0,
            bottom + 40.0,
        ];
        let steps = slow_exit(&mut gui, win, &ctx, panel, tab, &ys);

        // Every step up to the first one beyond the reach schedules a frame,
        // and the tab is drawn hovered at all of them but that one.
        for (i, step) in steps.iter().enumerate().take(6) {
            assert!(step.scheduled, "step {i}");
        }
        // Egui's own reach is from the tab's frame, which ends above the
        // band; the window's is from the bar's panel, band included, so it
        // reports pointer motion a little beyond what egui hovers: an extra
        // frame, never a missed one.
        for (i, step) in steps.iter().enumerate().take(2) {
            assert!(step.tab_hovered, "step {i} is still within egui's reach");
        }
        for (i, step) in steps.iter().enumerate().take(5).skip(2) {
            assert!(!step.tab_hovered, "step {i} is past egui's own reach");
        }
        for (i, step) in steps.iter().enumerate().take(5) {
            assert_eq!(step.chrome, PointerChrome::Over, "step {i}");
        }
        // The first step beyond the reach draws no hover and presents the
        // bar once more.
        let first_beyond = &steps[5];
        assert!(!first_beyond.tab_hovered);
        assert_eq!(first_beyond.chrome, PointerChrome::Away);
        assert!(first_beyond.presents_chrome);
        // Deeper in the terminal nothing is needed, scheduled or presented.
        for (i, step) in steps.iter().enumerate().skip(6) {
            assert!(!step.scheduled && !step.presents_chrome, "step {}", i + 6);
        }
    }

    #[test]
    fn a_pane_border_and_a_toast_hand_the_hover_back_just_beyond_egui_s_reach() {
        use crate::gui::chrome_damage::PointerChrome;
        use freminal_windowing::{App, PointerMotionPositions};

        let (mut gui, mut win, ctx, panel, _tab) = hover_reach_bar();
        let reach = ctx.global_style().interaction.interact_radius;
        publish_drawn_window(&mut win, &ctx, panel);
        let border = egui::Rect::from_min_max(egui::pos2(474.0, 30.0), egui::pos2(480.0, 200.0));
        let toast = egui::Rect::from_min_max(egui::pos2(400.0, 300.0), egui::pos2(500.0, 340.0));
        win.published.publish_chrome_border_rects(vec![border]);
        win.published.publish_chrome_toast_rects(vec![toast]);
        gui.windows.insert(window_id(), win);

        let beside_border = |d: f32| egui::pos2(border.right() + d, 47.0);
        let below_toast = |d: f32| egui::pos2(450.0, toast.bottom() + d);
        let cases: [(&str, &dyn Fn(f32) -> egui::Pos2); 2] =
            [("border", &beside_border), ("toast", &below_toast)];
        for (what, at) in cases {
            let needed = |gui: &FreminalGui, from: f32, to: f32| {
                gui.pointer_motion_needs_repaint(
                    window_id(),
                    PointerMotionPositions {
                        previous: Some(at(from)),
                        current: at(to),
                    },
                )
            };
            let win = &gui.windows[&window_id()];
            let over = |d: f32| {
                PointerChrome::of(Some(at(d)), |pos| win.published.pointer_over_chrome(pos))
            };
            assert_eq!(over(reach), PointerChrome::Over, "{what} at the reach");
            assert_eq!(over(reach + 2.0), PointerChrome::Away, "{what} beyond it");
            assert!(needed(&gui, 1.0, reach), "{what} within the reach");
            assert!(
                !needed(&gui, reach + 2.0, reach + 20.0),
                "{what}: motion beyond the reach is idle"
            );
        }
    }

    #[test]
    fn the_close_button_is_clickable_on_a_truncated_tab() {
        let (gui, mut win) = bar_window(&[LONG_TITLE, LONG_TITLE]);
        let (ctx, first) = first_frame(&gui, &mut win, 1400.0);
        let rect = tab_rect(&first, &win, 1);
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
        let (ctx, first) = first_frame(&gui, &mut win, 1400.0);
        let rect = tab_rect(&first, &win, 0);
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
        let (ctx, first) = first_frame(gui, win, width);
        let start = tab_rect(&first, win, from).center() - egui::vec2(20.0, 0.0);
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
        let (ctx, first) = first_frame(&gui, &mut win, 520.0);
        assert_eq!(drawn_indices(&first, &win), vec![3, 4, 5]);
        let left_of_run = tab_rect(&first, &win, 3).left() + 4.0;
        drop(ctx);
        let action = drag_tab(&gui, &mut win, 520.0, 5, left_of_run);
        assert!(
            matches!(action, TabBarAction::Reorder { from: 5, to: 3 }),
            "dragged to the first visible slot"
        );

        let (gui, mut win) = bar_window(&titles);
        win.tabs.switch_to(5).expect("switch");
        let (ctx, first) = first_frame(&gui, &mut win, 520.0);
        let right_of_run = tab_rect(&first, &win, 5).right() - 4.0;
        drop(ctx);
        let action = drag_tab(&gui, &mut win, 520.0, 3, right_of_run);
        assert!(
            matches!(action, TabBarAction::Reorder { from: 3, to: 5 }),
            "dragged to the last visible slot"
        );
    }

    // ── browser-style tab drag ────────────────────────────────────────────

    /// A window of `count` numbered tabs at `width`, drawn once, with that
    /// frame, whose tab frames are the tabs as they sit in the natural
    /// layout.
    fn drag_setup(
        count: usize,
        width: f32,
    ) -> (FreminalGui, PerWindowState, egui::Context, BarFrame) {
        let (gui, mut win) = numbered_window(count);
        let (ctx, natural) = first_frame(&gui, &mut win, width);
        (gui, win, ctx, natural)
    }

    /// Press on tab `from`, as `natural` drew it, 20 pt left of its centre,
    /// and move a little: the frame that picks the tab up. Returns the press
    /// position and that frame. None of these frames asks for an action.
    fn pick_up(
        natural: &BarFrame,
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
        from: usize,
    ) -> (egui::Pos2, BarFrame) {
        let press = tab_rect(natural, win, from).center() - egui::vec2(20.0, 0.0);
        let moved = press + egui::vec2(12.0, 0.0);
        let mut last = None;
        for events in [
            vec![egui::Event::PointerMoved(press)],
            vec![pointer_button(press, true)],
            vec![egui::Event::PointerMoved(moved)],
        ] {
            let frame = bar_frame(ctx, gui, win, width, events);
            assert!(matches!(frame.action, TabBarAction::None), "picking up");
            last = Some(frame);
        }
        (press, last.expect("three frames ran"))
    }

    /// Move the pointer to `pos` with the button held.
    fn drag_to(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
        pos: egui::Pos2,
    ) -> BarFrame {
        bar_frame(ctx, gui, win, width, vec![egui::Event::PointerMoved(pos)])
    }

    /// Let the slides of a drag finish, the pointer where it is.
    fn settle_drag(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
    ) -> BarFrame {
        let mut frame = bar_frame(ctx, gui, win, width, Vec::new());
        for _ in 0..15 {
            frame = bar_frame(ctx, gui, win, width, Vec::new());
        }
        frame
    }

    /// The left edge of every tab frame of `frame`, in paint order.
    fn lefts_of(frame: &BarFrame) -> Vec<f32> {
        frame.tab_frames.iter().map(egui::Rect::left).collect()
    }

    /// Whether `got` and `want` are the same x, within the test tolerance.
    fn same_x(got: f32, want: f32) -> bool {
        (got - want).abs() < EPS
    }

    #[test]
    fn a_picked_up_tab_floats_with_the_pointer_and_leaves_an_empty_slot() {
        let (gui, mut win, ctx, natural) = drag_setup(4, 1400.0);
        let (press, pickup) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        assert_eq!(pickup.drag, TabBarDragState::Dragging, "from the pickup");
        let drag = win.dragging_tab.clone().expect("the drag started");
        assert_eq!(drag.from, 1);
        assert!(same_x(
            drag.grab_offset,
            press.x - natural.tab_frames[1].left()
        ));

        let to = press + egui::vec2(30.0, 0.0);
        let frame = drag_to(&ctx, &gui, &mut win, 1400.0, to);
        assert_eq!(frame.drag, TabBarDragState::Dragging);
        assert!(
            matches!(frame.action, TabBarAction::None),
            "nothing is reordered while the drag goes on"
        );

        // Tabs 0, 2 and 3 sit in their own slots; the dragged tab 1 is drawn
        // last, above them, where the pointer carries it.
        let lefts = lefts_of(&frame);
        assert_eq!(lefts.len(), 4);
        assert!(same_x(lefts[0], natural.tab_frames[0].left()));
        assert!(same_x(lefts[1], natural.tab_frames[2].left()));
        assert!(same_x(lefts[2], natural.tab_frames[3].left()));
        assert!(same_x(lefts[3], to.x - drag.grab_offset), "{lefts:?}");
        // Slot 1 is empty: no other tab is in it.
        assert!(
            !lefts[..3]
                .iter()
                .any(|x| same_x(*x, natural.tab_frames[1].left()))
        );
        // The floating tab is as wide as the others.
        assert!(same_x(
            frame.tab_frames[3].width(),
            natural.tab_frames[1].width()
        ));
    }

    #[test]
    fn crossing_a_midpoint_slides_the_neighbour_into_the_gap() {
        let (gui, mut win, ctx, natural) = drag_setup(4, 1400.0);
        let pitch = natural.tab_frames[1].left() - natural.tab_frames[0].left();
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);

        // Just short of the midpoint towards tab 2: nothing has moved.
        let short = press + egui::vec2(pitch / 2.0 - 5.0, 0.0);
        drag_to(&ctx, &gui, &mut win, 1400.0, short);
        let frame = settle_drag(&ctx, &gui, &mut win, 1400.0);
        assert!(
            same_x(lefts_of(&frame)[1], natural.tab_frames[2].left()),
            "tab 2 stays"
        );

        // Across it: tab 2 starts for the gap, tab 1's slot, over a short
        // slide, and asks for the next frame while it is on its way.
        let past = press + egui::vec2(pitch / 2.0 + 5.0, 0.0);
        let crossing = drag_to(&ctx, &gui, &mut win, 1400.0, past);
        assert!(crossing.repaint_at_once, "a slide in progress needs frames");
        let sliding = lefts_of(&bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new()))[1];
        assert!(
            sliding < natural.tab_frames[2].left() - EPS
                && sliding > natural.tab_frames[1].left() + EPS,
            "tab 2 is between its slot and the gap, at {sliding}"
        );

        // It arrives, and only it moved.
        let lefts = lefts_of(&settle_drag(&ctx, &gui, &mut win, 1400.0));
        assert!(
            same_x(lefts[0], natural.tab_frames[0].left()),
            "tab 0 stays"
        );
        assert!(
            same_x(lefts[1], natural.tab_frames[1].left()),
            "tab 2 is in the gap"
        );
        assert!(
            same_x(lefts[2], natural.tab_frames[3].left()),
            "tab 3 stays"
        );
        // The gap is now slot 2, and the floating tab is over it.
        assert!(same_x(
            lefts[3],
            past.x - win.dragging_tab.as_ref().expect("drag").grab_offset
        ));
        assert!(
            !lefts[..3]
                .iter()
                .any(|x| same_x(*x, natural.tab_frames[2].left()))
        );
    }

    #[test]
    fn crossing_back_slides_the_neighbour_out_of_the_gap() {
        let (gui, mut win, ctx, natural) = drag_setup(4, 1400.0);
        let pitch = natural.tab_frames[1].left() - natural.tab_frames[0].left();
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        drag_to(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            press + egui::vec2(pitch / 2.0 + 5.0, 0.0),
        );
        settle_drag(&ctx, &gui, &mut win, 1400.0);

        drag_to(&ctx, &gui, &mut win, 1400.0, press + egui::vec2(10.0, 0.0));
        let lefts = lefts_of(&settle_drag(&ctx, &gui, &mut win, 1400.0));
        assert!(
            same_x(lefts[1], natural.tab_frames[2].left()),
            "tab 2 went back"
        );
    }

    #[test]
    fn releasing_drops_the_tab_into_the_gap_with_one_reorder() {
        let (gui, mut win, ctx, natural) = drag_setup(4, 1400.0);
        let pitch = natural.tab_frames[1].left() - natural.tab_frames[0].left();
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        let past = press + egui::vec2(pitch / 2.0 + 5.0, 0.0);

        let mut actions = Vec::new();
        actions.push(drag_to(&ctx, &gui, &mut win, 1400.0, past).action);
        actions.push(settle_drag(&ctx, &gui, &mut win, 1400.0).action);
        let release = bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![pointer_button(past, false)],
        );
        // The release frame still drew the floating tab, so it reports the
        // drag; the frame after it, which draws the tabs in their slots,
        // reports the end.
        assert_eq!(release.drag, TabBarDragState::Dragging, "drew the drag");
        assert!(win.dragging_tab.is_none());
        actions.push(release.action);

        let reorders: Vec<(usize, usize)> = actions
            .iter()
            .filter_map(|action| match action {
                TabBarAction::Reorder { from, to } => Some((*from, *to)),
                _ => None,
            })
            .collect();
        assert_eq!(reorders, [(1, 2)], "one reorder, at the release");
        assert!(
            actions[..2]
                .iter()
                .all(|action| matches!(action, TabBarAction::None)),
            "none while dragging"
        );

        // Applied, the tabs sit in their own slots at once, in the new order.
        gui.dispatch_tab_bar_action(actions.pop().expect("the release"), &mut win);
        let after = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(after.drag, TabBarDragState::Idle);
        let lefts = lefts_of(&after);
        for (got, want) in lefts.iter().zip(&natural.tab_frames) {
            assert!(same_x(*got, want.left()), "{lefts:?}");
        }
        let title_left = |text: &str| text_rect(&after, text).expect("the title").left();
        assert!(
            title_left("tab-02") < title_left("tab-01"),
            "tab 1 moved right"
        );
    }

    #[test]
    fn releasing_where_the_tab_started_reorders_nothing_and_clicks_nothing() {
        let (gui, mut win, ctx, natural) = drag_setup(4, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        let near = press + egui::vec2(25.0, 0.0);
        drag_to(&ctx, &gui, &mut win, 1400.0, near);
        let release = bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![pointer_button(near, false)],
        );
        // Tab 1 is a background tab, so a click would switch to it.
        assert!(matches!(release.action, TabBarAction::None));
        assert!(win.dragging_tab.is_none());
        // Nothing was reordered, so the frame after the drop is the one that
        // takes the floating tab off the screen: the release frame reports the
        // drag, and the next one reports its end.
        assert_eq!(release.drag, TabBarDragState::Dragging, "drew the drag");
        let after = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(after.drag, TabBarDragState::Idle, "the drag has ended");
        let lefts = lefts_of(&after);
        assert_eq!(lefts.len(), natural.tab_frames.len());
        for (got, want) in lefts.iter().zip(&natural.tab_frames) {
            assert!(same_x(*got, want.left()), "{lefts:?}");
        }
    }

    #[test]
    fn a_drop_in_an_offset_run_reorders_by_whole_list_index() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(5).expect("switch");
        let (ctx, natural) = first_frame(&gui, &mut win, NARROW);
        assert_eq!(
            drawn_indices(&natural, &win),
            vec![3, 4, 5],
            "setup: an offset run"
        );
        let pitch = tab_rect(&natural, &win, 4).left() - tab_rect(&natural, &win, 3).left();

        for (shift, want) in [(pitch / 2.0 + 5.0, (4, 5)), (-pitch / 2.0 - 5.0, (4, 3))] {
            let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, NARROW, 4);
            let to = press + egui::vec2(shift, 0.0);
            drag_to(&ctx, &gui, &mut win, NARROW, to);
            let release = bar_frame(
                &ctx,
                &gui,
                &mut win,
                NARROW,
                vec![pointer_button(to, false)],
            );
            assert!(
                matches!(release.action, TabBarAction::Reorder { from, to } if (from, to) == want),
                "shift {shift}: want {want:?}"
            );
            bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        }
    }

    #[test]
    fn a_release_with_the_pointer_off_the_strip_drops_at_the_gap() {
        let (gui, mut win, ctx, natural) = drag_setup(4, 1400.0);
        let pitch = natural.tab_frames[1].left() - natural.tab_frames[0].left();
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        let below = egui::pos2(press.x + pitch / 2.0 + 5.0, press.y + 300.0);
        drag_to(&ctx, &gui, &mut win, 1400.0, below);
        settle_drag(&ctx, &gui, &mut win, 1400.0);
        let release = bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![pointer_button(below, false)],
        );
        assert!(
            matches!(release.action, TabBarAction::Reorder { from: 1, to: 2 }),
            "dropped at the gap, not cancelled"
        );
    }

    #[test]
    fn escape_cancels_the_drag_and_the_tab_returns_to_its_slot() {
        let (gui, mut win, ctx, natural) = drag_setup(4, 1400.0);
        let pitch = natural.tab_frames[1].left() - natural.tab_frames[0].left();
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        let past = press + egui::vec2(pitch / 2.0 + 5.0, 0.0);
        drag_to(&ctx, &gui, &mut win, 1400.0, past);
        settle_drag(&ctx, &gui, &mut win, 1400.0);

        // The frame of the Escape already draws every tab in its own slot: no
        // slide plays back. The button is still down, so the bar goes on
        // reporting the drag: the rest of the press is not the terminal's.
        let escape = bar_frame(&ctx, &gui, &mut win, 1400.0, vec![key(egui::Key::Escape)]);
        assert!(matches!(escape.action, TabBarAction::None));
        assert_eq!(escape.drag, TabBarDragState::Dragging, "the press is held");
        assert_ne!(escape.cursor, egui::CursorIcon::Grabbing);
        assert!(win.dragging_tab.is_none());
        let lefts = lefts_of(&escape);
        for (got, want) in lefts.iter().zip(&natural.tab_frames) {
            assert!(same_x(*got, want.left()), "{lefts:?}");
        }

        // The pointer travels over the pane area with the button down: still
        // the bar's, no floating tab, no reorder, and the closed hand is not
        // shown for a drag that is over.
        let over_pane = egui::pos2(past.x, press.y + 300.0);
        let moved = drag_to(&ctx, &gui, &mut win, 1400.0, over_pane);
        assert_eq!(moved.drag, TabBarDragState::Dragging);
        assert!(matches!(moved.action, TabBarAction::None));
        assert_ne!(moved.cursor, egui::CursorIcon::Grabbing);
        assert_eq!(
            moved.tab_frames.len(),
            natural.tab_frames.len(),
            "no floating tab"
        );

        // The release reorders nothing and ends the bar's hold on the press.
        let release = bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![pointer_button(over_pane, false)],
        );
        assert!(matches!(release.action, TabBarAction::None));
        assert_eq!(release.drag, TabBarDragState::Idle, "the button is up");
        let after = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(after.drag, TabBarDragState::Idle);
    }

    #[test]
    fn the_floating_tab_is_held_inside_the_strip() {
        let (gui, mut win, ctx, natural) = drag_setup(4, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);

        let far_right = drag_to(&ctx, &gui, &mut win, 1400.0, egui::pos2(5000.0, press.y));
        let floating = far_right.tab_frames[3];
        assert!(
            same_x(floating.right(), natural.tab_frames[3].right()),
            "right end"
        );

        let far_left = drag_to(&ctx, &gui, &mut win, 1400.0, egui::pos2(-500.0, press.y));
        assert!(
            same_x(far_left.tab_frames[3].left(), natural.tab_frames[0].left()),
            "left end"
        );

        // Dropped at either end it goes to the end slot.
        let release = bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![pointer_button(egui::pos2(-500.0, press.y), false)],
        );
        assert!(matches!(
            release.action,
            TabBarAction::Reorder { from: 1, to: 0 }
        ));
    }

    #[test]
    fn the_floating_tab_stays_put_when_the_pointer_leaves_the_window() {
        let (gui, mut win, ctx, natural) = drag_setup(4, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        let to = press + egui::vec2(60.0, 0.0);
        let before = drag_to(&ctx, &gui, &mut win, 1400.0, to);
        let gone = bar_frame(&ctx, &gui, &mut win, 1400.0, vec![egui::Event::PointerGone]);
        assert_eq!(gone.drag, TabBarDragState::Dragging);
        assert!(same_x(lefts_of(&gone)[3], lefts_of(&before)[3]));
    }

    #[test]
    fn a_new_drag_starts_with_every_tab_in_its_slot() {
        let (gui, mut win, ctx, natural) = drag_setup(4, 1400.0);
        let pitch = natural.tab_frames[1].left() - natural.tab_frames[0].left();

        // A first drag slides tab 2 into slot 1, and is cancelled.
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        drag_to(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            press + egui::vec2(pitch / 2.0 + 5.0, 0.0),
        );
        settle_drag(&ctx, &gui, &mut win, 1400.0);
        bar_frame(&ctx, &gui, &mut win, 1400.0, vec![key(egui::Key::Escape)]);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![pointer_button(press, false)],
        );
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());

        // A second one finds tab 2 where it is, with no slide to play.
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        let first = drag_to(&ctx, &gui, &mut win, 1400.0, press + egui::vec2(20.0, 0.0));
        let lefts = lefts_of(&first);
        assert!(same_x(lefts[0], natural.tab_frames[0].left()));
        assert!(
            same_x(lefts[1], natural.tab_frames[2].left()),
            "tab 2 did not slide: {lefts:?}"
        );
        assert!(same_x(lefts[2], natural.tab_frames[3].left()));
    }

    #[test]
    fn a_drag_is_cancelled_when_a_tab_before_the_run_is_closed_under_it() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(5).expect("switch");
        let (ctx, natural) = first_frame(&gui, &mut win, NARROW);
        assert_eq!(
            drawn_indices(&natural, &win),
            vec![3, 4, 5],
            "setup: an offset run"
        );
        let pitch = tab_rect(&natural, &win, 4).left() - tab_rect(&natural, &win, 3).left();
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, NARROW, 4);
        assert!(win.dragging_tab.is_some(), "setup: tab 4 is dragged");

        // Tab 0 is closed: every tab after it moves down an index, and the
        // strip shows the run 3..6 again, but of other tabs. An index-based
        // drag would carry on with the tab now at index 4.
        win.tabs.close_tab(0).expect("close tab 0");
        let past = press + egui::vec2(pitch / 2.0 + 5.0, 0.0);
        let frame = drag_to(&ctx, &gui, &mut win, NARROW, past);
        assert_eq!(
            drawn_indices(&frame, &win),
            vec![3, 4, 5],
            "the run is the same"
        );
        assert!(win.dragging_tab.is_none(), "the drag was cancelled");
        assert!(matches!(frame.action, TabBarAction::None));
        // The button is still down: the bar keeps the press, and egui still
        // calls the label dragged, but the closed hand is not written for it.
        assert_eq!(frame.drag, TabBarDragState::Dragging, "the press is held");
        assert_ne!(frame.cursor, egui::CursorIcon::Grabbing);

        // Over the pane area, the press is still the bar's, with no reorder.
        let over_pane = egui::pos2(past.x, press.y + 300.0);
        let moved = drag_to(&ctx, &gui, &mut win, NARROW, over_pane);
        assert_eq!(moved.drag, TabBarDragState::Dragging);
        assert!(matches!(moved.action, TabBarAction::None));
        assert_ne!(moved.cursor, egui::CursorIcon::Grabbing);

        // The release reorders nothing, and the bar lets go of the press.
        let release = bar_frame(
            &ctx,
            &gui,
            &mut win,
            NARROW,
            vec![pointer_button(over_pane, false)],
        );
        assert!(matches!(release.action, TabBarAction::None));
        assert_eq!(release.drag, TabBarDragState::Idle, "the button is up");
    }

    /// The fill and border of each look a tab frame has, from the style the
    /// bar is drawn in.
    struct TabLooks {
        active: (egui::Color32, egui::Color32),
        hovered: (egui::Color32, egui::Color32),
        idle: (egui::Color32, egui::Color32),
    }

    fn tab_looks_of(ctx: &egui::Context, gui: &FreminalGui) -> TabLooks {
        let style = ctx.global_style();
        let v = &style.visuals;
        match gui.tab_geometry().shape() {
            ChromeShape::Hard => TabLooks {
                active: (v.selection.bg_fill, v.selection.stroke.color),
                hovered: (
                    v.widgets.hovered.bg_fill,
                    v.widgets.inactive.bg_stroke.color,
                ),
                idle: (
                    v.widgets.inactive.bg_fill,
                    v.widgets.inactive.bg_stroke.color,
                ),
            },
            ChromeShape::Soft => TabLooks {
                active: (v.selection.bg_fill, egui::Color32::TRANSPARENT),
                hovered: (v.widgets.hovered.bg_fill, egui::Color32::TRANSPARENT),
                idle: (egui::Color32::TRANSPARENT, egui::Color32::TRANSPARENT),
            },
        }
    }

    /// Drag tab `from` of three (`active` being the active one) over several
    /// frames, on the bar and well off it, and check every frame: the floating
    /// tab (drawn last) has `want` as fill and border, fully opaque, and the
    /// other two tabs keep their own looks.
    fn assert_floating_tab_look(
        active: usize,
        from: usize,
        bell: bool,
        want: impl Fn(&TabLooks) -> (egui::Color32, egui::Color32),
    ) {
        let (gui, mut win) = numbered_window(3);
        win.tabs.switch_to(active).expect("switch");
        if bell {
            win.tabs
                .iter_mut()
                .nth(from)
                .expect("the tab")
                .active_pane_mut()
                .expect("a pane")
                .bell_active = true;
        }
        let ctx = egui::Context::default();
        let looks = tab_looks_of(&ctx, &gui);
        let natural = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, from);

        let others: Vec<usize> = (0..3).filter(|index| *index != from).collect();
        for (step, to) in [
            press + egui::vec2(10.0, 0.0),
            press + egui::vec2(30.0, 0.0),
            egui::pos2(press.x + 30.0, press.y + 300.0),
            egui::pos2(press.x + 31.0, press.y + 300.0),
        ]
        .into_iter()
        .enumerate()
        {
            let frame = drag_to(&ctx, &gui, &mut win, 1400.0, to);
            assert_eq!(frame.tab_looks.len(), 3, "frame {step}");
            let floating = frame.tab_looks[2];
            assert_eq!(
                floating.0.a(),
                255,
                "frame {step}: the floating tab is opaque"
            );
            assert_eq!(
                floating,
                want(&looks),
                "frame {step}: the floating tab's look"
            );

            // The others are drawn in strip order, ahead of it.
            for (look, index) in frame.tab_looks[..2].iter().zip(&others) {
                let expect = if *index == active {
                    looks.active
                } else {
                    looks.idle
                };
                assert_eq!(*look, expect, "frame {step}: tab {index} keeps its look");
            }
        }
    }

    #[test]
    fn a_dragged_background_tab_is_opaque_and_keeps_the_hovered_look_for_the_whole_drag() {
        assert_floating_tab_look(0, 1, false, |looks| looks.hovered);
    }

    #[test]
    fn a_dragged_active_tab_is_opaque_and_keeps_the_active_look() {
        assert_floating_tab_look(1, 1, false, |looks| looks.active);
    }

    /// A background tab with a bell is tinted toward the warning colour, but
    /// while it is dragged it takes the plain hovered look.
    #[test]
    fn a_dragged_belled_tab_takes_the_hovered_look_without_the_bell_tint() {
        assert_floating_tab_look(0, 1, true, |looks| looks.hovered);
    }

    /// Drag tab 1 of three rightward so the pointer and the floating tab lie
    /// over tab 2, over several frames and then at rest, with tab `active`
    /// active. On every frame, the tab under the pointer that is not the
    /// floating one has its own look, not a hovered one; and at least one frame
    /// has such a tab under the pointer.
    fn assert_no_neighbour_is_hovered(active: usize) {
        let (gui, mut win) = numbered_window(3);
        win.tabs.switch_to(active).expect("switch");
        let ctx = egui::Context::default();
        let looks = tab_looks_of(&ctx, &gui);
        let natural = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);

        let mut under_pointer = 0;
        let mut check = |frame: &BarFrame, pointer: egui::Pos2, what: &str| {
            assert_eq!(frame.cursor, egui::CursorIcon::Grabbing, "{what}: cursor");
            assert_eq!(frame.tab_looks.len(), 3, "{what}");
            // The other two tabs are drawn first, in strip order: tabs 0 and
            // 2, with the slide under way or done; the floating tab is last.
            for (rect, look) in frame.tab_frames[..2].iter().zip(&frame.tab_looks[..2]) {
                if rect.contains(pointer) {
                    under_pointer += 1;
                    assert!(
                        *look == looks.idle || *look == looks.active,
                        "{what}: the tab under the pointer is hovered: {look:?}"
                    );
                }
            }
        };
        for (step, shift) in [200.0_f32, 215.0, 230.0, 240.0].into_iter().enumerate() {
            let pointer = press + egui::vec2(shift, 0.0);
            let frame = drag_to(&ctx, &gui, &mut win, 1400.0, pointer);
            check(&frame, pointer, &format!("move {step}"));
        }
        let pointer = press + egui::vec2(240.0, 0.0);
        for step in 0..8 {
            let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            check(&frame, pointer, &format!("rest {step}"));
        }
        assert!(
            under_pointer > 0,
            "setup: a neighbour lay under the pointer"
        );
    }

    #[test]
    fn a_background_tab_under_the_floating_tab_keeps_its_idle_look() {
        assert_no_neighbour_is_hovered(0);
    }

    #[test]
    fn the_active_tab_under_the_floating_tab_keeps_its_active_look() {
        assert_no_neighbour_is_hovered(2);
    }

    /// After a cancel with the button still down, the bar owns the pointer: a
    /// tab the pointer passes over shows no hover look.
    #[test]
    fn no_tab_shows_a_hover_look_while_the_bar_owns_the_pointer_after_a_cancel() {
        let (gui, mut win) = numbered_window(3);
        win.tabs.switch_to(0).expect("switch");
        let ctx = egui::Context::default();
        let looks = tab_looks_of(&ctx, &gui);
        let natural = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let (_, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        bar_frame(&ctx, &gui, &mut win, 1400.0, vec![key(egui::Key::Escape)]);

        // The pointer travels over tab 2 with the button down.
        for (step, x) in [20.0_f32, 60.0, 100.0].into_iter().enumerate() {
            let pointer = egui::pos2(
                natural.tab_frames[2].left() + x,
                natural.tab_frames[2].center().y,
            );
            let frame = drag_to(&ctx, &gui, &mut win, 1400.0, pointer);
            assert_eq!(frame.drag, TabBarDragState::Dragging, "frame {step}");
            assert_eq!(frame.tab_looks.len(), 3, "frame {step}");
            assert_eq!(
                frame.tab_looks[2], looks.idle,
                "frame {step}: tab 2 is under the pointer and not hovered"
            );
        }
    }

    #[test]
    fn the_end_buttons_do_not_move_while_a_tab_is_dragged() {
        let (gui, mut win) = numbered_window(10);
        win.tabs.switch_to(5).expect("switch");
        let (ctx, _) = first_frame(&gui, &mut win, NARROW);
        let idle = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        let plus = text_rect(&idle, "+").expect("the plus button");
        let overflow = overflow_button(&idle).expect("the overflow button");

        let (press, _) = pick_up(&idle, &ctx, &gui, &mut win, NARROW, 4);
        let dragged = drag_to(&ctx, &gui, &mut win, NARROW, press + egui::vec2(60.0, 0.0));
        assert_eq!(dragged.drag, TabBarDragState::Dragging);
        let moved_by = |now: egui::Rect, was: egui::Rect| {
            (now.min - was.min)
                .abs()
                .max_elem()
                .max((now.max - was.max).abs().max_elem())
        };
        let plus_now = text_rect(&dragged, "+").expect("the plus button");
        // Within a hair: egui snaps the horizontal layout to whole pixels.
        assert!(moved_by(plus_now, plus) < 0.5, "the plus button moved");
        let overflow_now = overflow_button(&dragged).expect("the overflow button");
        assert!(
            moved_by(overflow_now, overflow) < 0.5,
            "the overflow button moved"
        );
        assert!(dragged.bar.right() <= dragged.panel_right + 0.5);
    }

    #[test]
    fn the_cursor_is_the_closed_hand_for_as_long_as_a_tab_is_dragged() {
        let (gui, mut win, ctx, natural) = drag_setup(4, 1400.0);
        ctx.global_style_mut(|style| {
            style.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
        });

        // Hovering a tab keeps the pointing hand every button has.
        let over = tab_rect(&natural, &win, 1).center() - egui::vec2(20.0, 0.0);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::PointerMoved(over)],
        );
        let hover = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(hover.cursor, egui::CursorIcon::PointingHand);

        // Dragging it, over the bar and well off it.
        let (press, pickup) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        assert_eq!(pickup.cursor, egui::CursorIcon::Grabbing, "from the pickup");
        let on_bar = drag_to(&ctx, &gui, &mut win, 1400.0, press + egui::vec2(40.0, 0.0));
        assert_eq!(on_bar.cursor, egui::CursorIcon::Grabbing);
        let below = egui::pos2(press.x + 40.0, press.y + 300.0);
        let off_bar = drag_to(&ctx, &gui, &mut win, 1400.0, below);
        assert_eq!(off_bar.cursor, egui::CursorIcon::Grabbing, "off the bar");

        // The frame that drops it still draws the drag, with the closed hand;
        // egui no longer calls the label dragged on that frame.
        let release = bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![pointer_button(below, false)],
        );
        assert_eq!(release.cursor, egui::CursorIcon::Grabbing, "the drop frame");

        // And not after the drop.
        let after = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_ne!(after.cursor, egui::CursorIcon::Grabbing);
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
    fn each_zoom_entry_queues_its_action_and_zooms_the_active_tab_with_a_frame() {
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
            let effective = win.tabs.active_tab().font_zoom.effective_size(base);
            assert_eq!(effective, expected_size, "the wrong action");
        }
    }

    // ---- tab groups ----

    use crate::gui::tab_groups::TabGroupId;
    use freminal_common::tab_group::GroupCollapse;
    use freminal_common::tab_group::TabGroupColor;

    /// A window of `count` numbered tabs with tabs `members` in one group
    /// named `name`, the first tab active. Returns the group's id.
    fn grouped_window(
        count: usize,
        members: std::ops::Range<usize>,
        name: Option<&str>,
    ) -> (FreminalGui, PerWindowState, TabGroupId) {
        let (gui, mut win) = numbered_window(count);
        let id = win
            .tabs
            .create_group_from_tab(members.start)
            .expect("the first member exists");
        for index in members.start + 1..members.end {
            win.tabs.add_tab_to_group(index, id).expect("a member");
        }
        win.tabs
            .set_group_name(id, name.map(str::to_owned))
            .expect("the group exists");
        win.tabs.switch_to(0).expect("tab 0 is not in the group");
        (gui, win, id)
    }

    /// The fill the group `id` is drawn in under the window's theme.
    fn group_fill(gui: &FreminalGui, win: &PerWindowState, id: TabGroupId) -> egui::Color32 {
        let color: TabGroupColor = win.tabs.group(id).expect("the group").color;
        let palette = win.effective_theme(&gui.config).palette;
        crate::gui::colors::rgb_to_color32(palette.tab_group_colors(color).fill)
    }

    /// The frames of chips: the stroked rectangles painted in `fill`.
    fn chip_frames(frame: &BarFrame, fill: egui::Color32) -> Vec<egui::Rect> {
        frame
            .painted
            .iter()
            .filter(|(_, painted, stroke)| *painted == fill && *stroke > 0.0)
            .map(|(rect, _, _)| *rect)
            .collect()
    }

    /// The colour lines under grouped tabs: the unstroked rectangles in `fill`.
    fn group_lines(frame: &BarFrame, fill: egui::Color32) -> Vec<egui::Rect> {
        frame
            .painted
            .iter()
            .filter(|(_, painted, stroke)| *painted == fill && *stroke <= 0.0)
            .map(|(rect, _, _)| *rect)
            .collect()
    }

    #[test]
    fn a_chip_is_drawn_before_the_first_tab_of_its_group() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let (_ctx, frame) = first_frame(&gui, &mut win, 1400.0);
        let chips = chip_frames(&frame, group_fill(&gui, &win, id));
        assert_eq!(chips.len(), 1, "one chip: {:?}", frame.painted);
        let chip = chips[0];

        // The strip reads tab 0, the chip, tabs 1 and 2, tab 3.
        let tabs = &frame.tab_frames;
        assert_eq!(tabs.len(), 4, "every tab is drawn");
        assert!(tabs[0].right() < chip.left(), "the chip follows tab 0");
        assert!(chip.right() < tabs[1].left(), "the chip is before tab 1");
        assert!(chip.left() < tabs[1].left());
        assert!(shown(&frame, "work") == 1, "the chip shows its name");
    }

    #[test]
    fn a_collapsed_group_draws_its_chip_and_none_of_its_tabs() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        win.tabs.toggle_group_collapse(id).expect("collapse");
        let (_ctx, frame) = first_frame(&gui, &mut win, 1400.0);

        assert_eq!(chip_frames(&frame, group_fill(&gui, &win, id)).len(), 1);
        assert_eq!(frame.tab_frames.len(), 2, "only tabs 0 and 3 are drawn");
        assert_eq!(shown(&frame, "tab-01"), 0);
        assert_eq!(shown(&frame, "tab-02"), 0);
        assert_eq!(shown(&frame, "tab-00"), 1);
        assert_eq!(shown(&frame, "tab-03"), 1);
        assert_eq!(shown(&frame, "2"), 1, "the chip shows the tab count");
        // The two hidden tabs have no colour line either.
        assert_eq!(group_lines(&frame, group_fill(&gui, &win, id)), []);
    }

    #[test]
    fn a_collapsed_chip_shows_the_bell_of_a_hidden_tab() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        win.tabs
            .iter_mut()
            .nth(2)
            .expect("tab 2")
            .active_pane_mut()
            .expect("pane")
            .bell_active = true;
        let bell = ChromeIcon::Bell.glyph();
        let (ctx, open) = first_frame(&gui, &mut win, 1400.0);
        assert_eq!(shown(&open, &bell), 1, "the tab's own bell is drawn");

        win.tabs.toggle_group_collapse(id).expect("collapse");
        let collapsed = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(shown(&collapsed, &bell), 1, "the chip carries the bell");
    }

    #[test]
    fn clicking_a_chip_toggles_its_group_and_never_hides_the_active_tab() {
        for active in [0, 1] {
            let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
            win.tabs.switch_to(active).expect("switch");
            let ctx = egui::Context::default();
            let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let chip = chip_frames(&frame, group_fill(&gui, &win, id))[0];

            let action = click_at(&ctx, &gui, &mut win, 1400.0, chip.center());
            assert!(
                matches!(action, TabBarAction::ToggleGroupCollapsed(clicked) if clicked == id),
                "the chip asks to toggle its group"
            );

            gui.dispatch_tab_bar_action(action, &mut win);
            assert_eq!(
                win.tabs.group(id).expect("the group").collapse,
                GroupCollapse::Collapsed
            );
            assert!(!win.tabs.is_hidden(win.tabs.active_index()));
            if active == 1 {
                assert_eq!(win.tabs.active_index(), 3, "the active tab moved out");
            } else {
                assert_eq!(win.tabs.active_index(), 0);
            }

            // A second click expands it again.
            let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let chip = chip_frames(&frame, group_fill(&gui, &win, id))[0];
            let action = click_at(&ctx, &gui, &mut win, 1400.0, chip.center());
            gui.dispatch_tab_bar_action(action, &mut win);
            assert_eq!(
                win.tabs.group(id).expect("the group").collapse,
                GroupCollapse::Expanded
            );
        }
    }

    #[test]
    fn collapsing_a_group_that_holds_every_tab_changes_nothing() {
        let (gui, mut win, id) = grouped_window(2, 0..2, Some("all"));
        gui.dispatch_tab_bar_action(TabBarAction::ToggleGroupCollapsed(id), &mut win);
        assert_eq!(
            win.tabs.group(id).expect("the group").collapse,
            GroupCollapse::Expanded
        );
        assert_eq!(win.tabs.active_index(), 0);
    }

    #[test]
    fn toggling_a_group_that_is_gone_does_nothing() {
        let (gui, mut win, id) = grouped_window(3, 1..3, None);
        win.tabs.ungroup(id).expect("ungroup");
        gui.dispatch_tab_bar_action(TabBarAction::ToggleGroupCollapsed(id), &mut win);
        assert_eq!(win.tabs.active_index(), 0);
        assert_eq!(win.tabs.groups(), []);
    }

    #[test]
    fn a_chip_shows_the_pointing_hand() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let ctx = egui::Context::default();
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let chip = chip_frames(&frame, group_fill(&gui, &win, id))[0];
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::PointerMoved(chip.center())],
        );
        let over = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(over.cursor, egui::CursorIcon::PointingHand);
    }

    use crate::gui::tab_geometry::{GROUP_LINE_BAND, GROUP_LINE_GAP, GROUP_LINE_THICKNESS};

    /// A bar of six numbered tabs under `profile` with two groups side by
    /// side, in different colours: "a" holds tabs 1 and 2, "b" tabs 3 and 4,
    /// and tabs 0 and 5 are in none. The strip reads tab 0, chip a, tabs 1
    /// and 2, chip b, tabs 3 and 4, tab 5. Tab `active` is active.
    fn two_group_bar(
        profile: StyleProfile,
        active: usize,
    ) -> (FreminalGui, PerWindowState, egui::Context, [TabGroupId; 2]) {
        let (gui, mut win, ctx) = profile_bar(6, profile);
        let a = win.tabs.create_group_from_tab(1).expect("group a");
        win.tabs.add_tab_to_group(2, a).expect("a member");
        let b = win.tabs.create_group_from_tab(3).expect("group b");
        win.tabs.add_tab_to_group(4, b).expect("a member");
        // Neither is the blue the active tab's accent fill may share.
        for (id, name, color) in [(a, "a", TabGroupColor::Red), (b, "b", TabGroupColor::Green)] {
            win.tabs
                .set_group_name(id, Some(name.to_owned()))
                .expect("name");
            win.tabs.set_group_color(id, color).expect("color");
        }
        win.tabs.switch_to(active).expect("the tab exists");
        (gui, win, ctx, [a, b])
    }

    /// The group line segments of `frame` in `fill`: the unstroked rectangles
    /// of the line's thickness painted below the tab frames.
    fn line_segments(frame: &BarFrame, fill: egui::Color32) -> Vec<egui::Rect> {
        let below = frame
            .tab_frames
            .iter()
            .map(egui::Rect::bottom)
            .fold(f32::MAX, f32::min);
        group_lines(frame, fill)
            .into_iter()
            .filter(|line| {
                (line.height() - GROUP_LINE_THICKNESS).abs() < EPS && line.top() >= below
            })
            .collect()
    }

    #[test]
    fn the_group_line_is_one_segment_per_group_below_every_frame_and_inside_the_bar() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            // Tab 1 is active, so the accent fill is the frame the line
            // must keep clear of.
            let (gui, mut win, ctx, [a, b]) = two_group_bar(profile, 1);
            let screen = egui::vec2(1400.0, SCREEN_HEIGHT);
            bar_frame_at(BarSide::TopPanel, &ctx, &gui, &mut win, screen, Vec::new());
            let frame = bar_frame_at(BarSide::TopPanel, &ctx, &gui, &mut win, screen, Vec::new());
            let (fill_a, fill_b) = (group_fill(&gui, &win, a), group_fill(&gui, &win, b));
            assert_ne!(fill_a, fill_b, "setup: the groups differ in colour");
            let chip_a = chip_frames(&frame, fill_a)[0];
            let chip_b = chip_frames(&frame, fill_b)[0];
            let tabs = &frame.tab_frames;
            assert_eq!(tabs.len(), 6, "{profile:?}");

            let lines_a = line_segments(&frame, fill_a);
            let lines_b = line_segments(&frame, fill_b);
            assert_eq!(lines_a.len(), 1, "{profile:?}: one for a: {lines_a:?}");
            assert_eq!(lines_b.len(), 1, "{profile:?}: one for b: {lines_b:?}");
            // From the chip's left edge to the last tab's right edge, across
            // the gaps between.
            assert!(same_x(lines_a[0].left(), chip_a.left()), "{profile:?}");
            assert!(same_x(lines_a[0].right(), tabs[2].right()), "{profile:?}");
            assert!(same_x(lines_b[0].left(), chip_b.left()), "{profile:?}");
            assert!(same_x(lines_b[0].right(), tabs[4].right()), "{profile:?}");

            let mut frames: Vec<egui::Rect> = tabs.clone();
            frames.extend([chip_a, chip_b]);
            for line in lines_a.iter().chain(&lines_b) {
                for tab in &frames {
                    assert!(
                        line.top() >= tab.bottom() + GROUP_LINE_GAP - EPS,
                        "{profile:?}: the line {line:?} is under {tab:?} by a whole gap"
                    );
                    assert!(!line.intersects(*tab), "{profile:?}: outside every frame");
                }
                assert!(
                    frame.bar.contains_rect(*line),
                    "{profile:?}: inside the bar {:?}, line {line:?}",
                    frame.bar
                );
            }

            // Nothing else is drawn in a line's place: tabs 0 and 5 have none.
            let all_lines: Vec<egui::Rect> = frame
                .painted
                .iter()
                .filter(|(rect, _, stroke)| {
                    *stroke <= 0.0
                        && (rect.height() - GROUP_LINE_THICKNESS).abs() < EPS
                        && rect.top() > tabs[0].bottom()
                })
                .map(|(rect, _, _)| *rect)
                .collect();
            assert_eq!(all_lines.len(), 2, "{profile:?}: {all_lines:?}");
        }
    }

    #[test]
    fn an_overflowing_strip_cuts_the_group_line_at_the_frames_it_drew() {
        // Forty tabs in a narrow bar: only a run of them is drawn. With the
        // active tab inside the group the run starts inside the group (no
        // chip); with the first tab active and the group near the front, the
        // run ends inside the group.
        for (active, members, chip_drawn) in [(15, 10..30, false), (0, 3..30, true)] {
            let (gui, mut win, id) = grouped_window(40, members, Some("work"));
            win.tabs.switch_to(active).expect("the tab exists");
            let ctx = egui::Context::default();
            bar_frame(&ctx, &gui, &mut win, 800.0, Vec::new());
            let frame = bar_frame(&ctx, &gui, &mut win, 800.0, Vec::new());
            let fill = group_fill(&gui, &win, id);
            let overflow = overflow_button(&frame).expect("the strip overflows");
            assert_eq!(
                chip_frames(&frame, fill).len(),
                usize::from(chip_drawn),
                "active {active}: setup: the chip is drawn only when the run reaches it"
            );

            let lines = line_segments(&frame, fill);
            assert_eq!(lines.len(), 1, "active {active}: {lines:?}");
            let line = lines[0];
            let first = chip_frames(&frame, fill)
                .first()
                .map_or_else(|| frame.tab_frames[0].left(), egui::Rect::left);
            let last = frame.tab_frames.last().expect("tabs are drawn").right();
            assert!(same_x(line.left(), first), "active {active}: {line:?}");
            assert!(same_x(line.right(), last), "active {active}: {line:?}");
            assert!(
                line.right() <= overflow.left() + EPS,
                "active {active}: {line:?} is left of the overflow button {overflow:?}"
            );
            assert!(frame.bar.contains_rect(line), "active {active}: inside bar");
        }
    }

    #[test]
    fn the_group_line_has_rounded_ends_and_the_groups_colour() {
        let (gui, mut win, ctx, [a, _]) = two_group_bar(StyleProfile::Modern, 0);
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let line = line_segments(&frame, group_fill(&gui, &win, a))[0];
        let corner = frame
            .corners
            .iter()
            .find_map(|(rect, corner)| (*rect == line).then_some(*corner))
            .expect("the line is painted");
        assert_eq!(
            corner,
            egui::CornerRadius::same(crate::gui::tab_geometry::GROUP_LINE_RADIUS)
        );
    }

    #[test]
    fn a_collapsed_group_has_no_line_and_the_others_keep_theirs() {
        let (gui, mut win, ctx, [a, b]) = two_group_bar(StyleProfile::Modern, 0);
        win.tabs.toggle_group_collapse(a).expect("collapse");
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(chip_frames(&frame, group_fill(&gui, &win, a)).len(), 1);
        assert_eq!(line_segments(&frame, group_fill(&gui, &win, a)), []);
        assert_eq!(line_segments(&frame, group_fill(&gui, &win, b)).len(), 1);
    }

    #[test]
    fn hovering_a_grouped_tab_changes_no_group_line() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let (gui, mut win, ctx, [a, b]) = two_group_bar(profile, 1);
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let before = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let over = before.tab_frames[2].center() - egui::vec2(20.0, 0.0);
            let after = frame_with_pointer(&ctx, &gui, &mut win, over);
            assert_ne!(after.tab_looks[2], before.tab_looks[2], "setup: hovered");
            for id in [a, b] {
                let fill = group_fill(&gui, &win, id);
                assert_eq!(
                    line_segments(&after, fill),
                    line_segments(&before, fill),
                    "{profile:?}"
                );
            }
        }
    }

    #[test]
    fn on_a_bottom_bar_the_group_line_is_still_below_the_tabs_inside_the_bar() {
        let (gui, mut win, ctx, [a, _]) = two_group_bar(StyleProfile::Modern, 1);
        let screen = egui::vec2(1400.0, SCREEN_HEIGHT);
        bar_frame_at(BarSide::Bottom, &ctx, &gui, &mut win, screen, Vec::new());
        let frame = bar_frame_at(BarSide::Bottom, &ctx, &gui, &mut win, screen, Vec::new());
        let lines = line_segments(&frame, group_fill(&gui, &win, a));
        assert_eq!(lines.len(), 1);
        for tab in &frame.tab_frames {
            assert!(lines[0].top() >= tab.bottom() + GROUP_LINE_GAP - EPS);
        }
        assert!(frame.bar.contains_rect(lines[0]));
        assert!(
            frame.bar.top() > SCREEN_HEIGHT - 60.0,
            "setup: the bar is at the bottom"
        );
    }

    #[test]
    fn a_dragged_tab_carries_its_own_line_and_the_tabs_that_stay_join_around_it() {
        let (gui, mut win, id) = grouped_window(6, 1..4, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let fill = group_fill(&gui, &win, id);
        let chip = chip_frames(&natural, fill)[0];
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        // To the last tab of the group, so that it lands inside its group and
        // keeps its line, clear of the tabs that stayed.
        let far = egui::pos2(natural.tab_frames[3].center().x, press.y);
        drag_to(&ctx, &gui, &mut win, 1400.0, far);
        let frame = settle_drag(&ctx, &gui, &mut win, 1400.0);
        assert_eq!(frame.drag, TabBarDragState::Dragging, "setup: mid-drag");
        let floating = *frame.tab_frames.last().expect("the floating tab is last");
        let lines = line_segments(&frame, fill);
        assert_eq!(lines.len(), 2, "one for the floating tab, one joined");
        let own = lines
            .iter()
            .find(|line| same_x(line.left(), floating.left()))
            .expect("a segment under the floating tab");
        assert!(same_x(own.right(), floating.right()), "exactly its width");
        assert!(own.top() >= floating.bottom() + GROUP_LINE_GAP - EPS);
        let joined = lines
            .iter()
            .find(|line| same_x(line.left(), chip.left()))
            .expect("the tabs that stayed, from the chip");
        assert!(
            joined.right() < floating.left(),
            "never joined to the floating tab's: {joined:?} vs {floating:?}"
        );
    }

    #[test]
    fn a_dragged_chip_block_carries_one_line_across_its_chip_and_tabs() {
        let (gui, mut win, id) = grouped_window(6, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let fill = group_fill(&gui, &win, id);
        let chip = chip_frames(&natural, fill)[0];
        let press = lift_chip(&ctx, &gui, &mut win, 1400.0, chip);
        let far = egui::pos2(natural.tab_frames[5].center().x, press.y);
        drag_to(&ctx, &gui, &mut win, 1400.0, far);
        let frame = settle_drag(&ctx, &gui, &mut win, 1400.0);
        assert_eq!(frame.drag, TabBarDragState::Dragging, "setup: mid-drag");
        let lines = line_segments(&frame, fill);
        assert_eq!(lines.len(), 1, "one segment: {lines:?}");
        let floating_chip = chip_frames(&frame, fill)[0];
        let floating_tabs = &frame.tab_frames[frame.tab_frames.len() - 2..];
        assert!(same_x(lines[0].left(), floating_chip.left()));
        assert!(same_x(lines[0].right(), floating_tabs[1].right()));
        assert!(
            !same_x(floating_chip.left(), chip.left()),
            "setup: the block moved with the pointer"
        );
    }

    /// Drag tab `from` of `win` and hold it over `over`, a tab and the
    /// fraction of the way across that tab, as the natural layout drew it, at
    /// which the tab's grab point is held: 0.0 its left edge, 1.0 its right.
    /// Returns the context, the settled mid-drag frame, and the pointer's
    /// position.
    fn hold_drag_over(
        (gui, win): (&FreminalGui, &mut PerWindowState),
        from: usize,
        over: (usize, f32),
    ) -> (egui::Context, BarFrame, egui::Pos2) {
        let (ctx, natural) = first_frame(gui, win, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, gui, win, 1400.0, from);
        let target = natural.tab_frames[over.0];
        let at = egui::pos2(
            target.width().mul_add(over.1, target.left())
                - (tab_rect(&natural, win, from).center().x - press.x),
            press.y,
        );
        drag_to(&ctx, gui, win, 1400.0, at);
        let frame = settle_drag(&ctx, gui, win, 1400.0);
        assert_eq!(frame.drag, TabBarDragState::Dragging, "setup: mid-drag");
        (ctx, frame, at)
    }

    /// The fill of the group line under the floating (last drawn) tab of
    /// `frame`, among `fills`, or `None` for no line.
    fn floating_line_fill(frame: &BarFrame, fills: &[egui::Color32]) -> Option<egui::Color32> {
        let floating = *frame.tab_frames.last().expect("the floating tab is last");
        fills.iter().copied().find(|fill| {
            line_segments(frame, *fill).iter().any(|line| {
                same_x(line.left(), floating.left()) && same_x(line.right(), floating.right())
            })
        })
    }

    /// Release the drag held at `at` and apply what it asks for, returning
    /// the group of tab `from` afterwards.
    fn release_group(
        (ctx, gui, win): (&egui::Context, &FreminalGui, &mut PerWindowState),
        from: usize,
        at: egui::Pos2,
    ) -> Option<TabGroupId> {
        let action = bar_frame(ctx, gui, win, 1400.0, vec![pointer_button(at, false)]).action;
        let moved = match action {
            TabBarAction::Reorder { from, to } => {
                win.tabs.move_tab(from, to).expect("the move applies");
                to
            }
            _ => from,
        };
        win.tabs.iter().nth(moved).expect("the tab").group()
    }

    #[test]
    fn a_dragged_tab_over_the_middle_of_another_group_takes_that_groups_line() {
        let (gui, mut win, _ctx, [a, b]) = two_group_bar(StyleProfile::Modern, 0);
        let fills = [group_fill(&gui, &win, a), group_fill(&gui, &win, b)];
        // Tab 1 of "a", onto the boundary of tabs 3 and 4 of "b".
        let (ctx, frame, at) = hold_drag_over((&gui, &mut win), 1, (3, 0.75));
        assert_eq!(floating_line_fill(&frame, &fills), Some(fills[1]));
        assert_eq!(release_group((&ctx, &gui, &mut win), 1, at), Some(b));
    }

    #[test]
    fn an_ungrouped_dragged_tab_over_the_middle_of_a_group_takes_its_line() {
        let (gui, mut win, _ctx, [a, b]) = two_group_bar(StyleProfile::Modern, 1);
        let fills = [group_fill(&gui, &win, a), group_fill(&gui, &win, b)];
        let (ctx, frame, at) = hold_drag_over((&gui, &mut win), 0, (3, 0.75));
        assert_eq!(floating_line_fill(&frame, &fills), Some(fills[1]));
        assert_eq!(release_group((&ctx, &gui, &mut win), 0, at), Some(b));
    }

    #[test]
    fn a_grouped_tab_moved_within_its_group_keeps_its_line() {
        let (gui, mut win, _ctx, [a, b]) = two_group_bar(StyleProfile::Modern, 0);
        let fills = [group_fill(&gui, &win, a), group_fill(&gui, &win, b)];
        let (ctx, frame, at) = hold_drag_over((&gui, &mut win), 1, (2, 0.6));
        assert_eq!(floating_line_fill(&frame, &fills), Some(fills[0]));
        assert_eq!(release_group((&ctx, &gui, &mut win), 1, at), Some(a));
    }

    #[test]
    fn a_grouped_tab_dragged_between_ungrouped_tabs_has_no_line_and_leaves_its_group() {
        let (gui, mut win, id) = grouped_window(6, 1..3, Some("work"));
        let fills = [group_fill(&gui, &win, id)];
        let (ctx, frame, at) = hold_drag_over((&gui, &mut win), 1, (4, 0.6));
        assert_eq!(floating_line_fill(&frame, &fills), None);
        assert_eq!(release_group((&ctx, &gui, &mut win), 1, at), None);
    }

    #[test]
    fn a_window_without_groups_draws_no_group_line() {
        let (gui, mut win, ctx) = profile_bar(4, StyleProfile::Modern);
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let bottom = frame.tab_frames[0].bottom();
        assert!(
            !frame
                .painted
                .iter()
                .any(|(rect, _, stroke)| *stroke <= 0.0 && rect.top() >= bottom),
            "nothing is painted in the band"
        );
    }

    #[test]
    fn the_band_for_the_line_is_the_gap_and_the_thickness() {
        assert!((GROUP_LINE_BAND - (GROUP_LINE_GAP + GROUP_LINE_THICKNESS)).abs() < EPS);
        assert!((GROUP_LINE_BAND - 4.0).abs() < EPS);
    }

    // ---- the profile's tab geometry ----

    use freminal_common::gui_theme::StyleProfile;

    /// A window of `count` tabs drawn in `profile`: the app's geometry, and a
    /// context with that profile's visuals and spacing.
    fn profile_bar(
        count: usize,
        profile: StyleProfile,
    ) -> (FreminalGui, PerWindowState, egui::Context) {
        let (mut gui, mut win) = numbered_window(count);
        win.tabs.switch_to(0).expect("tab 0");
        gui.gui_theme = profile.defaults();
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| {
            style.visuals = crate::gui::chrome_style::build_visuals(
                &gui.gui_theme,
                &freminal_common::themes::CATPPUCCIN_MOCHA,
                1.0,
            );
            crate::gui::chrome_style::apply_chrome_spacing(style, &gui.gui_theme);
        });
        (gui, win, ctx)
    }

    /// The height of the bar's panel, drawn the way the window draws it.
    fn panel_height(ctx: &egui::Context, gui: &FreminalGui, win: &mut PerWindowState) -> f32 {
        let status_look = crate::gui::program_status_watch::refresh_program_status(&mut win.tabs);
        let mut height = 0.0;
        for _ in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, SCREEN_HEIGHT),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(raw, |ui| {
                let frame = gui.tab_geometry().panel_frame(&ui.ctx().global_style());
                let panel = egui::Panel::top("tab_bar").frame(frame).show(ui, |ui| {
                    let sampled = sample_tab_bar(gui, win, &status_look);
                    gui.show_tab_bar(win, ui, &status_look, sampled)
                });
                height = panel.response.rect.height();
            });
            output.drop_without_applying_deltas();
        }
        height
    }

    #[test]
    fn the_modern_bar_is_31_points_tall_and_the_retro_bar_41_with_or_without_groups() {
        for (profile, expected) in [(StyleProfile::Modern, 31.0), (StyleProfile::Retro, 41.0)] {
            let (gui, mut win, ctx) = profile_bar(3, profile);
            let without = panel_height(&ctx, &gui, &mut win);
            assert!(
                (without - expected).abs() < 0.6,
                "{profile:?}: the bar is {without} tall, not {expected}"
            );
            // Making the first group does not move the terminal area.
            let id = win.tabs.create_group_from_tab(1).expect("group");
            win.tabs.add_tab_to_group(2, id).expect("a member");
            let with = panel_height(&ctx, &gui, &mut win);
            assert!(
                (with - without).abs() < EPS,
                "{profile:?}: {with} with a group, {without} without"
            );
            // Nor does removing the last one.
            win.tabs.ungroup(id).expect("ungroup");
            let after = panel_height(&ctx, &gui, &mut win);
            assert!((after - without).abs() < EPS, "{profile:?}: {after}");
        }
    }

    #[test]
    fn the_bundled_typefaces_leave_the_height_of_the_bar_alone() {
        for (profile, expected) in [(StyleProfile::Modern, 31.0), (StyleProfile::Retro, 41.0)] {
            let (gui, mut win, ctx) = profile_bar(3, profile);
            let _fonts = crate::gui::fonts::ChromeFonts::without_system_fonts(&ctx, None);
            let id = win.tabs.create_group_from_tab(1).expect("group");
            win.tabs.toggle_group_collapse(id).expect("collapse");
            let height = panel_height(&ctx, &gui, &mut win);
            assert!(
                (height - expected).abs() < 0.6,
                "{profile:?}: the bar is {height} tall, not {expected}"
            );
        }
    }

    #[test]
    fn renaming_a_tab_leaves_the_height_of_the_bar_alone() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            for pixels_per_point in [1.0_f32, 1.25, 1.5, 2.0] {
                let (gui, mut win, ctx) = profile_bar(3, profile);
                let _fonts = crate::gui::fonts::ChromeFonts::without_system_fonts(&ctx, None);
                ctx.set_pixels_per_point(pixels_per_point);
                let resting = panel_height(&ctx, &gui, &mut win);

                win.renaming_tab = win.tabs.iter().nth(1).map(|tab| tab.id);
                "renamed".clone_into(&mut win.rename_buffer);
                let renaming = panel_height(&ctx, &gui, &mut win);

                assert!(win.renaming_tab.is_some(), "setup: the tab is renamed");
                assert!(
                    (renaming - resting).abs() < EPS,
                    "{profile:?} at {pixels_per_point}: {resting} resting, {renaming} renaming"
                );
            }
        }
    }

    #[test]
    fn the_name_being_typed_sits_level_with_the_other_tabs_titles() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let (gui, mut win, ctx) = profile_bar(3, profile);
            let _fonts = crate::gui::fonts::ChromeFonts::without_system_fonts(&ctx, None);
            win.renaming_tab = win.tabs.iter().nth(1).map(|tab| tab.id);
            "renamed".clone_into(&mut win.rename_buffer);
            panel_height(&ctx, &gui, &mut win);
            let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());

            let top_of = |wanted: &str| {
                let found = frame.text_rects.iter().find(|(text, _)| text == wanted);
                found.expect("setup: the text is drawn").1.top()
            };
            let (typed, title) = (top_of("renamed"), top_of("tab-02"));
            assert!(
                (typed - title).abs() < 1.0,
                "{profile:?}: the typed name is at {typed}, a title at {title}"
            );
        }
    }

    #[test]
    fn a_tab_of_the_retro_bar_is_wider_to_hold_as_much_of_its_title() {
        // (tab width with room to spare, and with none)
        for (profile, widest, narrowest) in [
            (StyleProfile::Modern, TAB_MAX_WIDTH, TAB_MIN_WIDTH),
            (StyleProfile::Retro, 295.0, 142.0),
        ] {
            let (gui, mut win, ctx) = profile_bar(2, profile);
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let width = frame.tab_frames[0].width();
            assert!((width - widest).abs() < EPS, "{profile:?}: {width}");

            let (gui, mut win, ctx) = profile_bar(40, profile);
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let width = frame.tab_frames[0].width();
            // The shown tabs share what is left of the strip.
            assert!(
                width >= narrowest - EPS && width < narrowest * 1.25,
                "{profile:?}: {width}"
            );
        }
    }

    /// The texts of a chip drawn at the width its content measures, `x` points
    /// into a row.
    fn texts_of_a_fitted_chip(ctx: &egui::Context, facts: &ChipFacts<'_>, x: f32) -> Vec<String> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 300.0));
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(x);
                let probe = egui::UiBuilder::new()
                    .id_salt("chip_width_probe")
                    .max_rect(egui::Rect::from_min_size(
                        ui.next_widget_position(),
                        egui::vec2(490.0, ui.spacing().interact_size.y),
                    ))
                    .layout(egui::Layout::left_to_right(egui::Align::Center))
                    .sizing_pass()
                    .invisible();
                let mut probe = ui.new_child(probe);
                let natural = FreminalGui::paint_group_chip(&mut probe, facts, ChipFit::Natural);
                let width = natural.rect.width();
                assert!(width < TAB_MIN_WIDTH, "setup: the chip is not held back");
                let _ = FreminalGui::paint_group_chip(ui, facts, ChipFit::Fixed(width));
            });
        });
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect_texts(&clipped.shape, &mut texts);
        }
        output.drop_without_applying_deltas();
        texts
    }

    #[test]
    fn a_chip_as_wide_as_its_content_never_cuts_its_name() {
        let ink = GroupInk {
            fill: egui::Color32::RED,
            on_fill: egui::Color32::WHITE,
        };
        let summaries = [
            None,
            Some((2, ChipAttention::Quiet)),
            Some((3, ChipAttention::Bell)),
            Some((3, ChipAttention::Badge(ProgramStatusBadge::Error))),
        ];
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            for pixels_per_point in [1.0_f32, 1.25, 1.5, 2.0] {
                let (_, _, ctx) = profile_bar(1, profile);
                let _fonts = crate::gui::fonts::ChromeFonts::without_system_fonts(&ctx, None);
                ctx.set_pixels_per_point(pixels_per_point);
                for name in ["a", "ops", "work", "docs", "Tests", "infra", "build"] {
                    for (summary, x) in summaries.into_iter().flat_map(|s| [(s, 0.0), (s, 250.4)]) {
                        let facts = ChipFacts {
                            name: Some(name),
                            ink,
                            summary: summary.map(|(count, kind)| collapsed_summary(count, kind)),
                            geometry: TabGeometry::of(profile),
                        };
                        let texts = texts_of_a_fitted_chip(&ctx, &facts, x);
                        assert!(
                            texts.iter().any(|text| text == name),
                            "{profile:?} at {pixels_per_point}, {summary:?}: {texts:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn tabs_are_four_points_apart_under_modern_and_three_item_spacings_under_retro() {
        for (profile, expected) in [(StyleProfile::Modern, 4.0), (StyleProfile::Retro, 18.0)] {
            let (gui, mut win, ctx) = profile_bar(3, profile);
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let gap = frame.tab_frames[1].left() - frame.tab_frames[0].right();
            assert!(
                (gap - expected).abs() < EPS,
                "{profile:?}: tabs are {gap} apart, not {expected}"
            );
        }
    }

    #[test]
    fn an_inactive_modern_tab_has_no_fill_or_border_and_a_hovered_one_has_a_fill() {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Modern);
        let looks = tab_looks_of(&ctx, &gui);
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(
            idle.tab_looks[1],
            (egui::Color32::TRANSPARENT, egui::Color32::TRANSPARENT),
            "an inactive pill paints neither"
        );

        let over = idle.tab_frames[1].center() - egui::vec2(20.0, 0.0);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::PointerMoved(over)],
        );
        let hovered = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(hovered.tab_looks[1], looks.hovered);
        assert_ne!(hovered.tab_looks[1].0, egui::Color32::TRANSPARENT);
        assert_eq!(hovered.tab_looks[1].1, egui::Color32::TRANSPARENT);
    }

    #[test]
    fn retro_tabs_keep_their_fill_and_border_in_every_state() {
        let (gui, mut win, ctx) = profile_bar(3, StyleProfile::Retro);
        let looks = tab_looks_of(&ctx, &gui);
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(idle.tab_looks[0], looks.active);
        assert_eq!(idle.tab_looks[1], looks.idle);
        assert_ne!(looks.idle.0, egui::Color32::TRANSPARENT, "outlined, filled");
        assert_ne!(looks.idle.1, egui::Color32::TRANSPARENT);
    }

    #[test]
    fn the_active_modern_tab_has_an_eight_point_corner_and_retro_has_none() {
        for (profile, radius) in [(StyleProfile::Modern, 8), (StyleProfile::Retro, 0)] {
            let (gui, mut win, ctx) = profile_bar(3, profile);
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let active = frame.tab_frames[0];
            let corner = frame
                .corners
                .iter()
                .find_map(|(rect, corner)| (*rect == active).then_some(*corner))
                .expect("the active tab's frame is painted");
            assert_eq!(corner, egui::CornerRadius::same(radius), "{profile:?}");
        }
    }

    #[test]
    fn hovering_changes_no_tab_rect_and_no_bar_height_in_either_profile() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let (gui, mut win, ctx) = profile_bar(3, profile);
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let before = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let height = panel_height(&ctx, &gui, &mut win);

            let over = before.tab_frames[1].center() - egui::vec2(20.0, 0.0);
            bar_frame(
                &ctx,
                &gui,
                &mut win,
                1400.0,
                vec![egui::Event::PointerMoved(over)],
            );
            let after = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            assert_ne!(after.tab_looks[1], before.tab_looks[1], "setup: hovered");
            assert_eq!(after.tab_frames, before.tab_frames, "{profile:?}");
            assert!((panel_height(&ctx, &gui, &mut win) - height).abs() < EPS);
        }
    }

    /// The colour of the first section of the text shape that reads `text`.
    fn text_colour_of(shape: &egui::epaint::Shape, text: &str) -> Option<egui::Color32> {
        match shape {
            egui::epaint::Shape::Text(shape) => (shape.galley.text() == text)
                .then(|| shape.galley.job.sections.first().map(|s| s.format.color))
                .flatten(),
            egui::epaint::Shape::Vec(shapes) => {
                shapes.iter().find_map(|inner| text_colour_of(inner, text))
            }
            _ => None,
        }
    }

    #[test]
    fn a_belled_tabs_label_is_drawn_in_the_normal_text_colour_under_both_profiles() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let (gui, mut win, ctx) = profile_bar(3, profile);
            win.tabs
                .iter_mut()
                .nth(1)
                .expect("tab 1")
                .active_pane_mut()
                .expect("a pane")
                .bell_active = true;
            let status_look =
                crate::gui::program_status_watch::refresh_program_status(&mut win.tabs);
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, SCREEN_HEIGHT),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(raw, |ui| {
                let sampled = sample_tab_bar(&gui, &mut win, &status_look);
                gui.show_tab_bar(&mut win, ui, &status_look, sampled);
            });
            let style = ctx.global_style();
            let belled = output
                .shapes
                .iter()
                .find_map(|clipped| text_colour_of(&clipped.shape, "tab-01"));
            assert_eq!(
                belled,
                Some(style.visuals.widgets.inactive.fg_stroke.color),
                "{profile:?}: not the warning colour"
            );
            assert_ne!(belled, Some(style.visuals.warn_fg_color));
            output.drop_without_applying_deltas();
        }
    }

    /// A bar of three tabs under `profile` with tab 1 belled (when `bell` is
    /// shown), the pointer on it (when `hover` is set), after settling.
    fn belled_bar(
        profile: StyleProfile,
        bell: TabBellDot,
        hover: PointerOnTab,
        group: GroupedTab,
    ) -> (BarFrame, egui::Context) {
        let (gui, mut win, ctx) = profile_bar(3, profile);
        if group == GroupedTab::Yes {
            win.tabs.create_group_from_tab(1).expect("group");
        }
        win.tabs
            .iter_mut()
            .nth(1)
            .expect("tab 1")
            .active_pane_mut()
            .expect("a pane")
            .bell_active = bell == TabBellDot::Shown;
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let idle = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let frame = match hover {
            PointerOnTab::On => {
                let at = idle.tab_frames[1].center() - egui::vec2(20.0, 0.0);
                frame_with_pointer(&ctx, &gui, &mut win, at)
            }
            PointerOnTab::Off => idle,
        };
        (frame, ctx)
    }

    /// Whether the pointer rests on the belled tab of [`belled_bar`].
    #[derive(Clone, Copy)]
    enum PointerOnTab {
        Off,
        On,
    }

    /// Whether the belled tab of [`belled_bar`] is in a group.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum GroupedTab {
        No,
        Yes,
    }

    /// The painted rects in the warning colour.
    fn warn_rects(frame: &BarFrame, ctx: &egui::Context) -> Vec<egui::Rect> {
        let warn = ctx.global_style().visuals.warn_fg_color;
        frame
            .painted
            .iter()
            .filter(|(_, fill, _)| *fill == warn)
            .map(|(rect, _, _)| *rect)
            .collect()
    }

    #[test]
    fn a_belled_background_tab_has_a_thin_underline_inside_its_frame_resting_and_hovered() {
        for (profile, radius) in [(StyleProfile::Modern, 8.0_f32), (StyleProfile::Retro, 0.0)] {
            for hover in [PointerOnTab::Off, PointerOnTab::On] {
                let (frame, ctx) = belled_bar(profile, TabBellDot::Shown, hover, GroupedTab::No);
                let tab = frame.tab_frames[1];
                let lines = warn_rects(&frame, &ctx);
                assert_eq!(lines.len(), 1, "{profile:?}: one underline");
                let line = lines[0];
                assert!(
                    tab.contains_rect(line),
                    "{profile:?}: inside the tab's rect"
                );
                assert!((line.height() - 2.0).abs() < 0.01, "{profile:?}");
                assert!(
                    line.left() - tab.left() >= radius && tab.right() - line.right() >= radius,
                    "{profile:?}: clear of the corners"
                );
                assert!(
                    tab.bottom() - line.bottom() <= 1.5,
                    "{profile:?}: along the bottom edge"
                );
            }
        }
    }

    #[test]
    fn a_tab_without_an_unseen_bell_and_the_active_tab_have_no_underline() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let (frame, ctx) = belled_bar(
                profile,
                TabBellDot::Hidden,
                PointerOnTab::On,
                GroupedTab::No,
            );
            assert!(warn_rects(&frame, &ctx).is_empty(), "{profile:?}: no bell");

            // A bell on the active tab is never shown.
            let (gui, mut win, ctx) = profile_bar(3, profile);
            win.tabs
                .active_tab_mut()
                .active_pane_mut()
                .expect("a pane")
                .bell_active = true;
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            assert!(warn_rects(&frame, &ctx).is_empty(), "{profile:?}: active");
        }
    }

    #[test]
    fn a_belled_tabs_underline_stays_inside_its_frame_and_clear_of_the_group_line() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let (frame, ctx) = belled_bar(
                profile,
                TabBellDot::Shown,
                PointerOnTab::Off,
                GroupedTab::Yes,
            );
            let tab = frame.tab_frames[1];
            let underline = warn_rects(&frame, &ctx);
            assert_eq!(underline.len(), 1, "{profile:?}: the bell's");
            assert!(tab.contains_rect(underline[0]), "{profile:?}: in the frame");

            // The group line: the 2 pt unstroked rectangle under the frame.
            let lines: Vec<egui::Rect> = frame
                .painted
                .iter()
                .filter(|(rect, _, stroke)| {
                    *stroke <= 0.0
                        && (rect.height() - GROUP_LINE_THICKNESS).abs() < EPS
                        && rect.top() >= tab.bottom()
                })
                .map(|(rect, _, _)| *rect)
                .collect();
            assert_eq!(lines.len(), 1, "{profile:?}: the group's: {lines:?}");
            assert!(
                lines[0].top() - underline[0].bottom() >= GROUP_LINE_GAP,
                "{profile:?}: the two never touch"
            );
            assert!(!lines[0].intersects(tab), "{profile:?}");
        }
    }

    /// Every shape of `shape` in paint order, nested lists flattened.
    fn flatten_shapes<'a>(shape: &'a egui::epaint::Shape, out: &mut Vec<&'a egui::epaint::Shape>) {
        if let egui::epaint::Shape::Vec(inner) = shape {
            for shape in inner {
                flatten_shapes(shape, out);
            }
        } else {
            out.push(shape);
        }
    }

    #[test]
    fn the_hovered_close_circle_is_painted_over_the_bell_underline() {
        // Only pills have the round fill.
        let profile = StyleProfile::Modern;
        for group in [GroupedTab::No, GroupedTab::Yes] {
            let (gui, mut win, ctx) = profile_bar(3, profile);
            if group == GroupedTab::Yes {
                win.tabs.create_group_from_tab(1).expect("group");
            }
            win.tabs
                .iter_mut()
                .nth(1)
                .expect("tab 1")
                .active_pane_mut()
                .expect("a pane")
                .bell_active = true;
            let status_look =
                crate::gui::program_status_watch::refresh_program_status(&mut win.tabs);
            let draw = |ctx: &egui::Context, win: &mut PerWindowState, events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, SCREEN_HEIGHT),
                    )),
                    events,
                    ..Default::default()
                };
                ctx.run_ui(raw, |ui| {
                    let sampled = sample_tab_bar(&gui, win, &status_look);
                    gui.show_tab_bar(win, ui, &status_look, sampled);
                })
            };
            let settled = draw(&ctx, &mut win, Vec::new());
            settled.drop_without_applying_deltas();
            let tab = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new()).tab_frames[1];
            let on_close = close_button_centre(tab);
            draw(&ctx, &mut win, vec![egui::Event::PointerMoved(on_close)])
                .drop_without_applying_deltas();
            draw(&ctx, &mut win, Vec::new()).drop_without_applying_deltas();
            let output = draw(&ctx, &mut win, Vec::new());

            let mut shapes = Vec::new();
            for clipped in &output.shapes {
                flatten_shapes(&clipped.shape, &mut shapes);
            }
            let warn = ctx.global_style().visuals.warn_fg_color;
            let underline = shapes.iter().position(
                |shape| matches!(shape, egui::epaint::Shape::Rect(rect) if rect.fill == warn),
            );
            let circle = shapes
                .iter()
                .position(|shape| matches!(shape, egui::epaint::Shape::Circle(_)));
            let (underline, circle) = (
                underline.expect("an underline"),
                circle.expect("the hovered close circle"),
            );
            assert!(underline < circle, "{profile:?}: the circle is on top");
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn a_bell_changes_neither_a_tabs_fill_nor_the_bars_layout() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            for hover in [PointerOnTab::Off, PointerOnTab::On] {
                let (with, _) = belled_bar(profile, TabBellDot::Shown, hover, GroupedTab::No);
                let (without, _) = belled_bar(profile, TabBellDot::Hidden, hover, GroupedTab::No);
                assert_eq!(with.tab_frames, without.tab_frames, "{profile:?}");
                assert_eq!(with.bar.right(), without.bar.right(), "{profile:?}");
                assert_eq!(with.tab_looks[1], without.tab_looks[1], "{profile:?}: fill");
            }
        }
    }

    #[test]
    fn a_belled_tabs_bell_icon_is_drawn_in_the_text_colour() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let (gui, mut win, ctx) = profile_bar(3, profile);
            win.tabs
                .iter_mut()
                .nth(1)
                .expect("tab 1")
                .active_pane_mut()
                .expect("a pane")
                .bell_active = true;
            let status_look =
                crate::gui::program_status_watch::refresh_program_status(&mut win.tabs);
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, SCREEN_HEIGHT),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(raw, |ui| {
                let sampled = sample_tab_bar(&gui, &mut win, &status_look);
                gui.show_tab_bar(&mut win, ui, &status_look, sampled);
            });
            let style = ctx.global_style();
            let icon = output.shapes.iter().find_map(|clipped| {
                text_colour_of(&clipped.shape, &crate::gui::icons::ChromeIcon::Bell.glyph())
            });
            assert_eq!(
                icon,
                Some(style.visuals.widgets.inactive.fg_stroke.color),
                "{profile:?}"
            );
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn a_modern_chip_is_a_pill_as_tall_as_the_tabs() {
        for (profile, radius) in [(StyleProfile::Modern, 8), (StyleProfile::Retro, 0)] {
            let (gui, mut win, ctx) = profile_bar(4, profile);
            let id = win.tabs.create_group_from_tab(1).expect("group");
            win.tabs
                .set_group_name(id, Some("g".to_owned()))
                .expect("name");
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
            let chip = chip_frames(&frame, group_fill(&gui, &win, id))[0];
            let tab = frame.tab_frames[0];
            assert!(
                (chip.height() - tab.height()).abs() < EPS,
                "{profile:?}: chip {} tab {}",
                chip.height(),
                tab.height()
            );
            let corner = frame
                .corners
                .iter()
                .find_map(|(rect, corner)| (*rect == chip).then_some(*corner))
                .expect("the chip is painted");
            assert_eq!(corner, egui::CornerRadius::same(radius), "{profile:?}");
        }
    }

    #[test]
    fn an_unnamed_chip_is_at_least_the_chip_minimum_wide() {
        let (gui, mut win, id) = grouped_window(4, 1..3, None);
        let (_ctx, frame) = first_frame(&gui, &mut win, 1400.0);
        let chips = chip_frames(&frame, group_fill(&gui, &win, id));
        assert_eq!(chips.len(), 1);
        assert!(
            chips[0].width() >= crate::gui::tab_strip_layout::CHIP_MIN_WIDTH - EPS,
            "a dot chip is {} wide",
            chips[0].width()
        );
        assert!(chips[0].width() < TAB_MIN_WIDTH);
        assert_eq!(
            shown(&frame, &ChromeIcon::RecordDot.glyph()),
            1,
            "an unnamed group shows a dot"
        );
    }

    #[test]
    fn a_long_group_name_is_cut_and_the_chip_is_capped_at_the_tab_minimum() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some(LONG_TITLE));
        let (_ctx, frame) = first_frame(&gui, &mut win, 1400.0);
        let chips = chip_frames(&frame, group_fill(&gui, &win, id));
        assert_eq!(chips.len(), 1);
        assert!(
            (chips[0].width() - TAB_MIN_WIDTH).abs() <= MEASURED_WIDTH_TOLERANCE,
            "the chip is {} wide",
            chips[0].width()
        );
        assert!(
            frame.texts.iter().any(|t| t.starts_with("/home/")
                && t.ends_with('\u{2026}')
                && t.len() < LONG_TITLE.len()),
            "the name is cut with an ellipsis: {:?}",
            frame.texts
        );
    }

    /// What one collapsed chip painted: the chip's frame, every unstroked
    /// filled rectangle with its fill, and every text with its rect and colour.
    struct PaintedChip {
        frame: egui::Rect,
        frame_fill: egui::Color32,
        pills: Vec<(egui::Rect, egui::Color32)>,
        texts: Vec<(String, egui::Rect, egui::Color32)>,
    }

    fn collect_chip_shapes(shape: &egui::epaint::Shape, out: &mut PaintedChip) {
        match shape {
            egui::epaint::Shape::Rect(rect) if rect.stroke.width > 0.0 => {
                out.frame = rect.rect;
                out.frame_fill = rect.fill;
            }
            egui::epaint::Shape::Rect(rect) => out.pills.push((rect.rect, rect.fill)),
            egui::epaint::Shape::Text(text) => {
                let colour = text
                    .galley
                    .job
                    .sections
                    .first()
                    .map_or(egui::Color32::TRANSPARENT, |s| s.format.color);
                // The rows are what is displayed: a cut name reads with its
                // ellipsis there, while the galley's own text stays whole.
                let shown: Vec<String> = text.galley.rows.iter().map(|row| row.text()).collect();
                out.texts
                    .push((shown.join("\n"), text.visual_bounding_rect(), colour));
            }
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_chip_shapes(inner, out);
                }
            }
            _ => {}
        }
    }

    /// Draw one chip through the real chip painter and report what it painted.
    fn paint_chip(profile: StyleProfile, facts: &ChipFacts<'_>, fit: ChipFit) -> PaintedChip {
        let ctx = egui::Context::default();
        let mut painted = PaintedChip {
            frame: egui::Rect::NOTHING,
            frame_fill: egui::Color32::TRANSPARENT,
            pills: Vec::new(),
            texts: Vec::new(),
        };
        let facts = ChipFacts {
            name: facts.name,
            ink: facts.ink,
            summary: facts.summary,
            geometry: TabGeometry::of(profile),
        };
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            // In a row, as the strip draws it: a bare ui would give the
            // chip the whole screen's height.
            ui.horizontal(|ui| {
                let _ = FreminalGui::paint_group_chip(ui, &facts, fit);
            });
        });
        for clipped in &output.shapes {
            collect_chip_shapes(&clipped.shape, &mut painted);
        }
        output.drop_without_applying_deltas();
        painted
    }

    /// WCAG contrast ratio between two opaque colours.
    fn wcag_contrast(a: egui::Color32, b: egui::Color32) -> f32 {
        let linear = |c: u8| {
            let c = f32::from(c) / 255.0;
            if c <= 0.039_28 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let luminance = |c: egui::Color32| {
            0.0722_f32.mul_add(
                linear(c.b()),
                0.2126_f32.mul_add(linear(c.r()), 0.7152 * linear(c.g())),
            )
        };
        let (hi, lo) = (
            luminance(a).max(luminance(b)),
            luminance(a).min(luminance(b)),
        );
        (hi + 0.05) / (lo + 0.05)
    }

    const fn collapsed_summary(count: usize, attention: ChipAttention) -> CollapsedSummary {
        CollapsedSummary { count, attention }
    }

    #[test]
    fn a_collapsed_chips_count_is_the_names_pair_swapped_and_legible_in_every_theme() {
        const FLOOR: f32 = 3.0;
        let mut failures = Vec::new();
        for palette in freminal_common::themes::all_themes() {
            for color in TabGroupColor::ALL {
                let colors = palette.tab_group_colors(color);
                let ink = GroupInk {
                    fill: crate::gui::colors::rgb_to_color32(colors.fill),
                    on_fill: crate::gui::colors::rgb_to_color32(colors.on_fill),
                };
                for profile in [StyleProfile::Modern, StyleProfile::Retro] {
                    let facts = ChipFacts {
                        name: Some("g"),
                        ink,
                        summary: Some(collapsed_summary(7, ChipAttention::Quiet)),
                        geometry: TabGeometry::of(profile),
                    };
                    let chip = paint_chip(profile, &facts, ChipFit::Natural);
                    let label = format!("{} {color:?} {profile:?}", palette.name);
                    let digits = chip.texts.iter().find(|(text, _, _)| text == "7");
                    let name = chip.texts.iter().find(|(text, _, _)| text == "g");
                    let (Some((_, digits_rect, digits_colour)), Some((_, _, name_colour))) =
                        (digits, name)
                    else {
                        failures.push(format!("{label}: count or name not painted"));
                        continue;
                    };
                    let Some((pill, pill_fill)) = chip.pills.first().copied() else {
                        failures.push(format!("{label}: no pill"));
                        continue;
                    };
                    if pill_fill != ink.on_fill || *digits_colour != ink.fill {
                        failures.push(format!(
                            "{label}: pill {pill_fill:?} digits {digits_colour:?}, want {:?} and {:?}",
                            ink.on_fill, ink.fill
                        ));
                    }
                    if *name_colour != ink.on_fill || chip.frame_fill != ink.fill {
                        failures.push(format!("{label}: the name or the chip lost its pair"));
                    }
                    if !pill.contains_rect(*digits_rect) {
                        failures.push(format!("{label}: digits {digits_rect:?} not in {pill:?}"));
                    }
                    let on_pill = wcag_contrast(*digits_colour, pill_fill);
                    let pill_on_chip = wcag_contrast(pill_fill, chip.frame_fill);
                    if on_pill < FLOOR || pill_on_chip < FLOOR {
                        failures.push(format!(
                            "{label}: digits on pill {on_pill:.2}, pill on chip {pill_on_chip:.2}"
                        ));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn a_collapsed_chip_keeps_its_pill_and_digits_whole_for_every_count_and_name() {
        let palette = &freminal_common::themes::CATPPUCCIN_MOCHA;
        let colors = palette.tab_group_colors(TabGroupColor::Blue);
        let ink = GroupInk {
            fill: crate::gui::colors::rgb_to_color32(colors.fill),
            on_fill: crate::gui::colors::rgb_to_color32(colors.on_fill),
        };
        let long_name = "a group name far too long to fit in any chip at all, however wide";
        let names = [Some("g"), Some(long_name), None];
        let attentions = [
            ChipAttention::Quiet,
            ChipAttention::Bell,
            ChipAttention::Badge(ProgramStatusBadge::Error),
        ];
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let mut widths = Vec::new();
            for count in [1_usize, 12, 128] {
                for name in names {
                    for attention in attentions {
                        let facts = ChipFacts {
                            name,
                            ink,
                            summary: Some(collapsed_summary(count, attention)),
                            geometry: TabGeometry::of(profile),
                        };
                        let label = format!("{profile:?} {count} {name:?} {attention:?}");
                        let natural = paint_chip(profile, &facts, ChipFit::Natural);
                        let width = chip_width(natural.frame.width());
                        let drawn = paint_chip(profile, &facts, ChipFit::Fixed(width));
                        assert!(
                            drawn.frame.width() >= CHIP_MIN_WIDTH - EPS
                                && drawn.frame.width() <= TAB_MIN_WIDTH + EPS,
                            "{label}: chip {} wide",
                            drawn.frame.width()
                        );
                        let pill = drawn.pills.first().expect("the pill").0;
                        assert!(drawn.frame.contains_rect(pill), "{label}: pill {pill:?}");
                        let digits = drawn
                            .texts
                            .iter()
                            .find(|(text, _, _)| *text == count.to_string())
                            .unwrap_or_else(|| panic!("{label}: the count is cut or missing"));
                        assert!(
                            pill.contains_rect(digits.1),
                            "{label}: digits {:?}",
                            digits.1
                        );
                        assert!(pill.width() >= pill.height() - EPS, "{label}");
                        if name == Some(long_name) {
                            assert!(
                                drawn.texts.iter().any(
                                    |(t, _, _)| t.starts_with("a g") && t.ends_with('\u{2026}')
                                ),
                                "{label}: the name is the part cut: {:?} frame {:?}",
                                drawn.texts,
                                drawn.frame
                            );
                        }
                        if matches!(attention, ChipAttention::Quiet) && name == Some("g") {
                            widths.push((count, drawn.frame.width()));
                        }
                    }
                }
            }
            assert!(
                widths.windows(2).all(|pair| pair[0].1 < pair[1].1),
                "{profile:?}: more digits make a wider chip: {widths:?}"
            );
        }
    }

    #[test]
    fn a_click_on_a_collapsed_chips_count_belongs_to_the_chip() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        win.tabs.toggle_group_collapse(id).expect("collapse");
        let ctx = egui::Context::default();
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let digits = frame
            .text_rects
            .iter()
            .find(|(text, _)| text == "2")
            .expect("the count is drawn")
            .1;
        let action = click_at(&ctx, &gui, &mut win, 1400.0, digits.center());
        assert!(
            matches!(action, TabBarAction::ToggleGroupCollapsed(clicked) if clicked == id),
            "the count's pill passes the click to the chip"
        );
    }

    /// Every accessibility node the tab bar exposed in one frame.
    fn accessible_nodes(gui: &FreminalGui, win: &mut PerWindowState) -> Vec<egui::accesskit::Node> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, SCREEN_HEIGHT),
            )),
            ..Default::default()
        };
        let status_look = crate::gui::program_status_watch::refresh_program_status(&mut win.tabs);
        let output = ctx.run_ui(raw_input, |ui| {
            let sampled = sample_tab_bar(gui, win, &status_look);
            gui.show_tab_bar(win, ui, &status_look, sampled);
        });
        let update = output.platform_output.accesskit_update.clone();
        output.drop_without_applying_deltas();
        let nodes = update.expect("accesskit is enabled").nodes;
        nodes.into_iter().map(|(_, node)| node).collect()
    }

    /// The text of every accessibility node the tab bar exposed in one frame,
    /// whether it is the node's label or, for a text label, its value.
    fn accessible_texts(gui: &FreminalGui, win: &mut PerWindowState) -> Vec<String> {
        accessible_nodes(gui, win)
            .iter()
            .flat_map(|node| [node.label(), node.value()])
            .flatten()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn the_chrome_is_drawn_in_the_previewed_theme_while_there_is_one() {
        let (mut gui, win) = numbered_window(1);
        gui.config.theme.mode = freminal_common::config::ThemeMode::Dark;
        "nord".clone_into(&mut gui.config.theme.dark_name);
        assert_eq!(gui.chrome_palette(&win).slug, "nord");
        gui.preview_theme = freminal_common::themes::by_slug("ayu-light").map(Into::into);
        assert_eq!(gui.chrome_palette(&win).slug, "ayu-light");
    }

    #[test]
    fn a_screen_reader_finds_a_named_button_for_every_close_button_drawn() {
        // The pointer is on no tab, so pills draw the active tab's button only.
        for (profile, drawn) in [(StyleProfile::Modern, 1), (StyleProfile::Retro, 3)] {
            let (mut gui, mut win) = numbered_window(3);
            gui.gui_theme = profile.defaults();
            let texts = accessible_texts(&gui, &mut win);
            let named = |name: &str| texts.iter().filter(|text| *text == name).count();
            assert_eq!(named("Close tab"), drawn, "{profile:?}: {texts:?}");
            assert_eq!(
                named(&ChromeIcon::Close.glyph()),
                0,
                "{profile:?}: {texts:?}"
            );
        }
    }

    #[test]
    fn every_control_of_the_bar_the_keyboard_can_reach_has_a_name() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let (mut gui, mut win) = numbered_window(3);
            gui.gui_theme = profile.defaults();
            let nodes = accessible_nodes(&gui, &mut win);
            let reachable: Vec<_> = nodes
                .iter()
                .filter(|node| node.supports_action(egui::accesskit::Action::Focus))
                .collect();
            assert!(reachable.len() >= 4, "setup: three tabs and the + button");
            for node in reachable {
                assert!(node.label().is_some(), "{profile:?}: no name: {node:?}");
            }
        }
    }

    #[test]
    fn a_collapsed_chips_count_is_exposed_to_accessibility_once() {
        let (gui, mut win, id) = grouped_window(14, 1..13, Some("work"));
        win.tabs.toggle_group_collapse(id).expect("collapse");
        let texts = accessible_texts(&gui, &mut win);
        assert_eq!(
            texts.iter().filter(|text| text.as_str() == "12").count(),
            1,
            "the count is read once, not also by the size probe: {texts:?}"
        );
    }

    #[test]
    fn an_expanded_chip_exposes_no_count_to_accessibility() {
        let (gui, mut win, _id) = grouped_window(14, 1..13, Some("work"));
        let texts = accessible_texts(&gui, &mut win);
        assert!(
            !texts.iter().any(|text| text == "12"),
            "an expanded group shows no count: {texts:?}"
        );
    }

    #[test]
    fn a_chip_is_drawn_at_the_same_width_on_every_frame() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let ctx = egui::Context::default();
        let first = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let second = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let fill = group_fill(&gui, &win, id);
        assert_eq!(chip_frames(&first, fill), chip_frames(&second, fill));
    }

    /// The group of every tab of the window, in tab order.
    fn groups_of(win: &PerWindowState) -> Vec<Option<TabGroupId>> {
        win.tabs
            .iter()
            .map(super::super::tabs::Tab::group)
            .collect()
    }

    /// Press on `rect`, 20 pt left of its centre, and move a little: the
    /// frames that pick the tab drawn there up. Returns the press position.
    fn pick_up_rect(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
        rect: egui::Rect,
    ) -> egui::Pos2 {
        let press = rect.center() - egui::vec2(20.0, 0.0);
        let moved = press + egui::vec2(12.0, 0.0);
        for events in [
            vec![egui::Event::PointerMoved(press)],
            vec![pointer_button(press, true)],
            vec![egui::Event::PointerMoved(moved)],
        ] {
            let frame = bar_frame(ctx, gui, win, width, events);
            assert!(matches!(frame.action, TabBarAction::None), "picking up");
        }
        press
    }

    /// Move the picked-up tab so that its centre is at `centre_x`, and release.
    /// `press` is where `pick_up_rect` pressed, 20 pt left of the tab's
    /// centre, so the floating tab's centre is 20 pt right of the pointer.
    fn release_centred_at(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
        press: egui::Pos2,
        centre_x: f32,
    ) -> TabBarAction {
        let end = egui::pos2(centre_x - 20.0, press.y);
        drag_to(ctx, gui, win, width, end);
        drag_to(ctx, gui, win, width, end);
        bar_frame(ctx, gui, win, width, vec![pointer_button(end, false)]).action
    }

    #[test]
    fn a_tab_of_a_grouped_window_is_picked_up_with_the_chips_among_its_slots() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let chip = chip_frames(&natural, group_fill(&gui, &win, id))[0];
        let (_press, frame) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 3);

        let drag = win.dragging_tab.clone().expect("the drag started");
        assert!(matches!(drag.geometry, DragGeometry::Items { .. }));
        assert_eq!(drag.start_slot(), 4, "after t0, the chip, t1 and t2");
        assert_eq!(frame.drag, TabBarDragState::Dragging);

        // Nothing moved at pickup, and the chip is drawn where it was, as wide
        // as it was, with no tab sitting on it.
        let chips = chip_frames(&frame, group_fill(&gui, &win, id));
        assert_eq!(chips.len(), 1, "the chip is still drawn");
        assert!(same_x(chips[0].left(), chip.left()), "{chips:?} {chip:?}");
        assert!(same_x(chips[0].width(), chip.width()));
        for (drawn, was) in frame.tab_frames.iter().zip(&natural.tab_frames).take(3) {
            assert!(same_x(drawn.left(), was.left()));
        }
    }

    #[test]
    fn dropping_a_tab_between_two_tabs_of_a_group_joins_the_group() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 3);

        // The slot between the group's two tabs is where tab 2 sits.
        let action = release_centred_at(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            press,
            natural.tab_frames[2].center().x,
        );
        assert!(
            matches!(action, TabBarAction::Reorder { from: 3, to: 2 }),
            "one reorder, by whole-list index"
        );
        gui.dispatch_tab_bar_action(action, &mut win);
        assert_eq!(
            groups_of(&win),
            [None, Some(id), Some(id), Some(id)],
            "the tab joined the group"
        );
    }

    #[test]
    fn a_grouped_tab_dropped_at_its_groups_edge_keeps_its_group_and_one_dropped_past_it_leaves() {
        // The group's tab 1 is dropped before tab 3, past the group's end:
        // tab 2 of its group is still next to it.
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        let action = release_centred_at(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            press,
            natural.tab_frames[2].center().x,
        );
        assert!(matches!(action, TabBarAction::Reorder { from: 1, to: 2 }));
        gui.dispatch_tab_bar_action(action, &mut win);
        assert_eq!(groups_of(&win), [None, Some(id), Some(id), None]);

        // Dropped after the last tab, no tab of its group is next to it.
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 1);
        let action = release_centred_at(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            press,
            natural.tab_frames[3].center().x,
        );
        assert!(matches!(action, TabBarAction::Reorder { from: 1, to: 3 }));
        gui.dispatch_tab_bar_action(action, &mut win);
        assert_eq!(groups_of(&win), [None, Some(id), None, None]);
    }

    #[test]
    fn an_ungrouped_tab_dropped_at_a_groups_edge_stays_ungrouped() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let chip = chip_frames(&natural, group_fill(&gui, &win, id))[0];
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 3);

        // The slot of the chip's place: the tab's own width from the chip's
        // left edge. The release is over the chip, which a drag does not click.
        let centre = chip.left() + natural.tab_frames[0].width() / 2.0;
        let action = release_centred_at(&ctx, &gui, &mut win, 1400.0, press, centre);
        assert!(
            matches!(action, TabBarAction::Reorder { from: 3, to: 1 }),
            "a reorder, not a click on the chip"
        );
        gui.dispatch_tab_bar_action(action, &mut win);
        assert_eq!(groups_of(&win), [None, None, Some(id), Some(id)]);
    }

    #[test]
    fn a_tab_dropped_next_to_a_collapsed_chip_never_joins_its_group() {
        // Tab 3 dropped before the chip.
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        win.tabs.toggle_group_collapse(id).expect("collapse");
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        assert_eq!(natural.tab_frames.len(), 2, "tabs 0 and 3 are drawn");
        let chip = chip_frames(&natural, group_fill(&gui, &win, id))[0];
        let width = natural.tab_frames[0].width();
        let press = pick_up_rect(&ctx, &gui, &mut win, 1400.0, natural.tab_frames[1]);
        let action = release_centred_at(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            press,
            chip.left() + width / 2.0,
        );
        assert!(matches!(action, TabBarAction::Reorder { from: 3, to: 1 }));
        gui.dispatch_tab_bar_action(action, &mut win);
        assert_eq!(groups_of(&win), [None, None, Some(id), Some(id)]);

        // Tab 0 dropped just after the chip, past the group's hidden tabs.
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        win.tabs.toggle_group_collapse(id).expect("collapse");
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let chip = chip_frames(&natural, group_fill(&gui, &win, id))[0];
        let press = pick_up_rect(&ctx, &gui, &mut win, 1400.0, natural.tab_frames[0]);
        // With tab 0 lifted the chip is first, and the tab's slot follows it.
        let spacing = chip.left() - natural.tab_frames[0].right();
        let slot_left = natural.tab_frames[0].left() + chip.width() + spacing;
        let action =
            release_centred_at(&ctx, &gui, &mut win, 1400.0, press, slot_left + width / 2.0);
        assert!(matches!(action, TabBarAction::Reorder { from: 0, to: 2 }));
        gui.dispatch_tab_bar_action(action, &mut win);
        assert_eq!(groups_of(&win), [Some(id), Some(id), None, None]);
    }

    #[test]
    fn a_drop_where_the_tab_started_in_a_grouped_window_reorders_nothing() {
        let (gui, mut win, _id) = grouped_window(4, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 2);
        let release = bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![pointer_button(press + egui::vec2(12.0, 0.0), false)],
        );
        assert!(matches!(release.action, TabBarAction::None));
    }

    #[test]
    fn a_neighbour_slides_across_a_chip_into_the_gap_by_the_chips_own_width() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let chip = chip_frames(&natural, group_fill(&gui, &win, id))[0];
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 0);

        // Tab 0 dragged to the slot after the chip: the chip moves into the
        // slot tab 0 left, and tab 1 stays beside it.
        let centre = natural.tab_frames[1].center().x;
        drag_to(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            egui::pos2(centre - 20.0, press.y),
        );
        let frame = settle_drag(&ctx, &gui, &mut win, 1400.0);
        let chips = chip_frames(&frame, group_fill(&gui, &win, id));
        assert_eq!(chips.len(), 1);
        assert!(
            same_x(chips[0].width(), chip.width()),
            "the chip's own width"
        );
        assert!(
            same_x(chips[0].left(), natural.tab_frames[0].left()),
            "the chip took tab 0's slot: {:?}",
            chips[0]
        );
        assert!(
            frame.tab_frames.iter().any(|tab| same_x(
                tab.left(),
                chips[0].right() + (natural.tab_frames[1].left() - chip.right())
            )),
            "tab 1 follows the chip"
        );
    }

    /// Press on `chip`'s centre and move a little: the frames that pick the
    /// chip up. Returns the press position.
    fn lift_chip(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
        chip: egui::Rect,
    ) -> egui::Pos2 {
        let press = chip.center();
        let moved = press + egui::vec2(12.0, 0.0);
        for events in [
            vec![egui::Event::PointerMoved(press)],
            vec![pointer_button(press, true)],
            vec![egui::Event::PointerMoved(moved)],
        ] {
            let frame = bar_frame(ctx, gui, win, width, events);
            assert!(matches!(frame.action, TabBarAction::None), "lifting");
        }
        press
    }

    /// Move the lifted block so that its left edge is at `left`, and release.
    fn release_block_at(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        width: f32,
        press_y: f32,
        left: f32,
    ) -> TabBarAction {
        let offset = win.dragging_tab.as_ref().expect("a drag").grab_offset;
        let end = egui::pos2(left + offset, press_y);
        drag_to(ctx, gui, win, width, end);
        drag_to(ctx, gui, win, width, end);
        bar_frame(ctx, gui, win, width, vec![pointer_button(end, false)]).action
    }

    #[test]
    fn dragging_an_expanded_chip_moves_the_whole_block() {
        let (gui, mut win, id) = grouped_window(5, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let chip = chip_frames(&natural, group_fill(&gui, &win, id))[0];
        let press = lift_chip(&ctx, &gui, &mut win, 1400.0, chip);
        let drag = win.dragging_tab.clone().expect("the chip was lifted");
        assert!(matches!(drag.geometry, DragGeometry::Block { .. }));
        assert_eq!(
            bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new()).cursor,
            egui::CursorIcon::Grabbing
        );

        let action = release_block_at(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            press.y,
            natural.tab_frames[4].right() + 200.0,
        );
        assert!(
            matches!(action, TabBarAction::MoveGroup { group, to: 3 } if group == id),
            "the block goes after the last tab"
        );
        gui.dispatch_tab_bar_action(action, &mut win);
        let order: Vec<u64> = win.tabs.iter().map(|t| t.id.raw()).collect();
        assert_eq!(order, [0, 3, 4, 1, 2]);
        assert_eq!(
            groups_of(&win),
            [None, None, None, Some(id), Some(id)],
            "the group's membership came with it"
        );
    }

    #[test]
    fn dragging_a_chip_left_puts_the_block_first() {
        let (gui, mut win, id) = grouped_window(5, 2..4, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let chip = chip_frames(&natural, group_fill(&gui, &win, id))[0];
        let press = lift_chip(&ctx, &gui, &mut win, 1400.0, chip);
        let action = release_block_at(&ctx, &gui, &mut win, 1400.0, press.y, -500.0);
        assert!(matches!(action, TabBarAction::MoveGroup { to: 0, .. }));
        gui.dispatch_tab_bar_action(action, &mut win);
        let order: Vec<u64> = win.tabs.iter().map(|t| t.id.raw()).collect();
        assert_eq!(order, [2, 3, 0, 1, 4]);
    }

    #[test]
    fn dragging_a_collapsed_chip_moves_its_hidden_tabs_too() {
        let (gui, mut win, id) = grouped_window(5, 1..3, Some("work"));
        win.tabs.toggle_group_collapse(id).expect("collapse");
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let chip = chip_frames(&natural, group_fill(&gui, &win, id))[0];
        let press = lift_chip(&ctx, &gui, &mut win, 1400.0, chip);
        assert!(win.dragging_tab.is_some(), "a collapsed chip is lifted");
        let action = release_block_at(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            press.y,
            natural.tab_frames.last().expect("tabs").right() + 200.0,
        );
        assert!(matches!(action, TabBarAction::MoveGroup { to: 3, .. }));
        gui.dispatch_tab_bar_action(action, &mut win);
        let order: Vec<u64> = win.tabs.iter().map(|t| t.id.raw()).collect();
        assert_eq!(order, [0, 3, 4, 1, 2]);
        assert_eq!(
            win.tabs.group(id).expect("group").collapse,
            GroupCollapse::Collapsed
        );
    }

    #[test]
    fn a_group_that_is_not_wholly_in_the_run_is_not_lifted_but_still_toggles() {
        // Many tabs in a narrow window: the group's tabs run off the strip.
        let (gui, mut win, id) = grouped_window(14, 2..12, Some("work"));
        let ctx = egui::Context::default();
        bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        let frame = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert!(frame.tab_frames.len() < 14, "setup: the tabs overflow");
        let chip = chip_frames(&frame, group_fill(&gui, &win, id))[0];
        let press = chip.center();
        for events in [
            vec![egui::Event::PointerMoved(press)],
            vec![pointer_button(press, true)],
            vec![egui::Event::PointerMoved(press + egui::vec2(12.0, 0.0))],
            vec![egui::Event::PointerMoved(press + egui::vec2(40.0, 0.0))],
        ] {
            bar_frame(&ctx, &gui, &mut win, NARROW, events);
        }
        assert!(win.dragging_tab.is_none(), "the chip was refused");

        // A click still toggles.
        let (gui, mut win, id) = grouped_window(14, 2..12, Some("work"));
        let ctx = egui::Context::default();
        bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        let frame = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        let chip = chip_frames(&frame, group_fill(&gui, &win, id))[0];
        let action = click_at(&ctx, &gui, &mut win, NARROW, chip.center());
        assert!(matches!(action, TabBarAction::ToggleGroupCollapsed(g) if g == id));
    }

    #[test]
    fn a_plain_click_on_a_chip_toggles_and_starts_no_drag() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let chip = chip_frames(&natural, group_fill(&gui, &win, id))[0];
        let action = click_at(&ctx, &gui, &mut win, 1400.0, chip.center());
        assert!(matches!(action, TabBarAction::ToggleGroupCollapsed(g) if g == id));
        assert!(win.dragging_tab.is_none());
    }

    #[test]
    fn escape_cancels_a_chip_drag() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let chip = chip_frames(&natural, group_fill(&gui, &win, id))[0];
        lift_chip(&ctx, &gui, &mut win, 1400.0, chip);
        assert!(win.dragging_tab.is_some(), "setup: the chip is lifted");
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, vec![key(egui::Key::Escape)]);
        assert!(win.dragging_tab.is_none());
        assert!(matches!(frame.action, TabBarAction::None));
    }

    #[test]
    fn a_group_change_under_a_chip_drag_cancels_it() {
        let (gui, mut win, id) = grouped_window(5, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let chip = chip_frames(&natural, group_fill(&gui, &win, id))[0];
        let press = lift_chip(&ctx, &gui, &mut win, 1400.0, chip);
        assert!(win.dragging_tab.is_some(), "setup: the chip is lifted");
        win.tabs.add_tab_to_group(3, id).expect("a member");
        drag_to(&ctx, &gui, &mut win, 1400.0, press + egui::vec2(30.0, 0.0));
        assert!(win.dragging_tab.is_none(), "the group changed");
    }

    #[test]
    fn collapsing_a_group_under_a_live_drag_cancels_it() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 3);
        assert!(win.dragging_tab.is_some(), "setup: tab 3 is dragged");

        win.tabs.toggle_group_collapse(id).expect("collapse");
        let frame = drag_to(&ctx, &gui, &mut win, 1400.0, press + egui::vec2(30.0, 0.0));
        assert!(win.dragging_tab.is_none(), "the drag was cancelled");
        assert!(matches!(frame.action, TabBarAction::None));
        assert_eq!(frame.drag, TabBarDragState::Dragging, "the press is held");
    }

    #[test]
    fn a_group_removed_or_made_under_a_live_drag_cancels_it() {
        // A group removed.
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 3);
        assert!(win.dragging_tab.is_some());
        win.tabs.ungroup(id).expect("ungroup");
        drag_to(&ctx, &gui, &mut win, 1400.0, press + egui::vec2(30.0, 0.0));
        assert!(win.dragging_tab.is_none(), "a group removed");

        // A group made in a window that had none: the drag was of tabs alone.
        let (gui, mut win) = numbered_window(4);
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 3);
        assert!(win.dragging_tab.is_some(), "setup: a plain drag");
        win.tabs.create_group_from_tab(0).expect("a group");
        drag_to(&ctx, &gui, &mut win, 1400.0, press + egui::vec2(30.0, 0.0));
        assert!(win.dragging_tab.is_none(), "a group made");
    }

    #[test]
    fn a_chip_that_changes_width_under_a_live_drag_cancels_it() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let (ctx, natural) = first_frame(&gui, &mut win, 1400.0);
        let (press, _) = pick_up(&natural, &ctx, &gui, &mut win, 1400.0, 3);
        assert!(win.dragging_tab.is_some(), "setup: tab 3 is dragged");

        // A rename that makes the chip several characters wider.
        win.tabs
            .set_group_name(id, Some("a much longer name".to_owned()))
            .expect("the group");
        drag_to(&ctx, &gui, &mut win, 1400.0, press + egui::vec2(30.0, 0.0));
        assert!(win.dragging_tab.is_none(), "the chip is wider");
    }

    #[test]
    fn the_overflow_menu_of_a_grouped_window_lists_undrawn_and_hidden_tabs() {
        let (gui, mut win, id) = grouped_window(10, 1..4, Some("work"));
        win.tabs.toggle_group_collapse(id).expect("collapse");
        let ctx = egui::Context::default();
        let before = bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
        assert!(overflow_button(&before).is_some(), "the entries overflow");
        let open = open_overflow_menu(&ctx, &gui, &mut win, NARROW);

        // A tab the strip leaves out is named only by the menu.
        let titles = numbered_titles(10);
        let left_out: Vec<&String> = titles
            .iter()
            .enumerate()
            .filter(|(index, title)| *index >= 4 && shown(&before, title) == 0)
            .map(|(_, title)| title)
            .collect();
        assert!(!left_out.is_empty(), "a tab is left out of the strip");
        for title in left_out {
            assert_eq!(shown(&open, title), 1, "the menu lists {title}");
        }
        // The tabs behind the collapsed chip are listed too.
        for title in &titles[1..4] {
            assert_eq!(shown(&open, title), 1, "{title} is listed");
        }
    }

    /// The rect of the last text shape reading `text`: the overflow menu is
    /// painted after the strip, so this is the menu's entry.
    fn menu_text(frame: &BarFrame, text: &str) -> egui::Rect {
        frame
            .text_rects
            .iter()
            .rev()
            .find_map(|(shown, rect)| (shown == text).then_some(*rect))
            .unwrap_or_else(|| panic!("{text} is not in the menu"))
    }

    #[test]
    fn a_grouped_overflow_menu_lists_headers_then_indented_tabs_then_the_rest() {
        let (gui, mut win, id) = grouped_window(10, 1..4, Some("work"));
        win.tabs.toggle_group_collapse(id).expect("collapse");
        let ctx = egui::Context::default();
        let open = open_overflow_menu(&ctx, &gui, &mut win, NARROW);
        let titles = numbered_titles(10);

        let header = menu_text(&open, "work (collapsed)");
        let members: Vec<egui::Rect> = (1..4).map(|i| menu_text(&open, &titles[i])).collect();
        let ungrouped: Vec<egui::Rect> = [0, 4, 5, 6]
            .iter()
            .map(|i| menu_text(&open, &titles[*i]))
            .collect();

        let order: Vec<f32> = std::iter::once(header)
            .chain(members.iter().copied())
            .chain(ungrouped.iter().copied())
            .map(|rect| rect.center().y)
            .collect();
        assert!(
            order.windows(2).all(|pair| pair[0] < pair[1]),
            "header, its tabs, then the ungrouped tabs, in order: {order:?}"
        );
        for member in &members {
            assert!(
                member.left() > ungrouped[0].left() + 4.0,
                "a group's tab is indented"
            );
        }
    }

    #[test]
    fn an_unnamed_group_header_reads_its_colour() {
        let (gui, mut win, id) = grouped_window(10, 1..4, None);
        let color = win.tabs.group(id).expect("the group").color;
        let ctx = egui::Context::default();
        let open = open_overflow_menu(&ctx, &gui, &mut win, NARROW);
        let expected = format!("Unnamed {} group", color.label().to_lowercase());
        assert_eq!(shown(&open, &expected), 1);
    }

    #[test]
    fn choosing_a_hidden_tab_expands_its_group_and_activates_it() {
        let (gui, mut win, id) = grouped_window(10, 1..4, Some("work"));
        win.tabs.toggle_group_collapse(id).expect("collapse");
        let ctx = egui::Context::default();
        let open = open_overflow_menu(&ctx, &gui, &mut win, NARROW);
        let titles = numbered_titles(10);
        let entry = menu_text(&open, &titles[2]);
        let action = click_at(&ctx, &gui, &mut win, NARROW, entry.center());
        assert!(matches!(action, TabBarAction::SwitchTo(2)), "SwitchTo(2)");

        gui.dispatch_tab_bar_action(action, &mut win);
        assert_eq!(
            win.tabs.group(id).expect("the group").collapse,
            GroupCollapse::Expanded
        );
        assert_eq!(win.tabs.active_index(), 2);
    }

    #[test]
    fn a_group_header_in_the_overflow_menu_is_not_clickable() {
        let (gui, mut win, _id) = grouped_window(10, 1..4, Some("work"));
        let ctx = egui::Context::default();
        let open = open_overflow_menu(&ctx, &gui, &mut win, NARROW);
        let header = menu_text(&open, "work");
        let action = click_at(&ctx, &gui, &mut win, NARROW, header.center());
        assert!(matches!(action, TabBarAction::None));
    }

    #[test]
    fn an_ungrouped_overflow_menu_is_a_flat_list_in_tab_order() {
        let (gui, mut win) = numbered_window(10);
        let ctx = egui::Context::default();
        let open = open_overflow_menu(&ctx, &gui, &mut win, NARROW);
        let titles = numbered_titles(10);
        let ys: Vec<f32> = titles
            .iter()
            .map(|title| menu_text(&open, title).center().y)
            .collect();
        assert!(ys.windows(2).all(|pair| pair[0] < pair[1]));
        let left = menu_text(&open, &titles[0]).left();
        assert!(
            titles
                .iter()
                .all(|title| (menu_text(&open, title).left() - left).abs() < EPS),
            "no entry is indented"
        );
    }

    // ---- a menu list that changes while it is open ----

    /// The keyboard focus rect, if a widget has the focus.
    fn focus_rect(ctx: &egui::Context) -> Option<egui::Rect> {
        let id = ctx.memory(egui::Memory::focused)?;
        ctx.read_response(id).map(|response| response.rect)
    }

    /// Shift+Tab through the open menu, from its last entry, until the entry
    /// reading `title` has the keyboard focus.
    /// Backwards, because in a grouped window Tab does not get from the strip
    /// past a group's chip to the menu.
    fn focus_entry(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        open: &BarFrame,
        title: &str,
    ) {
        let entry = menu_text(open, title).center();
        for _ in 0..40 {
            if focus_rect(ctx).is_some_and(|rect| rect.contains(entry)) {
                return;
            }
            let back = egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: Some(egui::Key::Tab),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            };
            bar_frame(ctx, gui, win, NARROW, vec![back]);
            bar_frame(ctx, gui, win, NARROW, Vec::new());
        }
        panic!("{title} never took the focus");
    }

    /// Ten tabs with the overflow menu open, grouped or not.
    fn open_menu_of_ten(grouped: bool) -> (FreminalGui, PerWindowState, egui::Context, BarFrame) {
        let (gui, mut win) = if grouped {
            let (gui, win, _id) = grouped_window(10, 1..4, Some("work"));
            (gui, win)
        } else {
            numbered_window(10)
        };
        win.tabs.switch_to(0).expect("switch");
        let ctx = egui::Context::default();
        let open = open_overflow_menu(&ctx, &gui, &mut win, NARROW);
        (gui, win, ctx, open)
    }

    /// The tabs a list test focuses, with a tab above each that closes: a
    /// flat list, a grouped tab, and an ungrouped tab below a group.
    const LIST_CASES: [(bool, usize, usize); 4] =
        [(false, 3, 1), (true, 2, 0), (true, 3, 1), (true, 6, 0)];

    #[test]
    fn keyboard_focus_stays_on_its_tab_when_a_tab_above_closes() {
        for (grouped, focused, closed) in LIST_CASES {
            let (gui, mut win, ctx, open) = open_menu_of_ten(grouped);
            let title = numbered_titles(10)[focused].clone();
            focus_entry(&ctx, &gui, &mut win, &open, &title);
            let wanted = win.tabs.iter().nth(focused).expect("the tab").id;

            win.tabs.close_tab(closed).expect("close");
            bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
            let frame = bar_frame(&ctx, &gui, &mut win, NARROW, vec![key(egui::Key::Enter)]);

            assert_eq!(
                chosen_tab(&frame, &win),
                Some(wanted),
                "grouped {grouped}, {title}"
            );
        }
    }

    #[test]
    fn enter_does_nothing_after_the_focused_tab_closes() {
        for (grouped, focused, _) in LIST_CASES {
            let (gui, mut win, ctx, open) = open_menu_of_ten(grouped);
            let title = numbered_titles(10)[focused].clone();
            focus_entry(&ctx, &gui, &mut win, &open, &title);

            win.tabs.close_tab(focused).expect("close");
            bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
            let frame = bar_frame(&ctx, &gui, &mut win, NARROW, vec![key(egui::Key::Enter)]);

            assert!(
                matches!(frame.action, TabBarAction::None),
                "grouped {grouped}, {title}: Enter chose a neighbour"
            );
        }
    }

    /// The tab `frame` asked to switch to.
    fn chosen_tab(frame: &BarFrame, win: &PerWindowState) -> Option<TabId> {
        match frame.action {
            TabBarAction::SwitchTo(index) => win.tabs.iter().nth(index).map(|tab| tab.id),
            _ => None,
        }
    }

    #[test]
    fn a_press_on_an_entry_is_not_released_on_another_tab() {
        for (grouped, pressed, closed) in LIST_CASES {
            for gone in [closed, pressed] {
                let (gui, mut win, ctx, open) = open_menu_of_ten(grouped);
                let title = numbered_titles(10)[pressed].clone();
                let pos = menu_text(&open, &title).center();
                let moved = vec![egui::Event::PointerMoved(pos)];
                bar_frame(&ctx, &gui, &mut win, NARROW, moved);
                bar_frame(
                    &ctx,
                    &gui,
                    &mut win,
                    NARROW,
                    vec![pointer_button(pos, true)],
                );

                // egui credits the release to the entry that was pressed,
                // wherever it is now, so it may choose that tab only.
                let tab = win.tabs.iter().nth(pressed).expect("the tab").id;
                let wanted = (gone != pressed).then_some(tab);

                win.tabs.close_tab(gone).expect("close");
                bar_frame(&ctx, &gui, &mut win, NARROW, Vec::new());
                let released = vec![pointer_button(pos, false)];
                let frame = bar_frame(&ctx, &gui, &mut win, NARROW, released);

                assert_eq!(
                    chosen_tab(&frame, &win),
                    wanted,
                    "grouped {grouped}, {title}, tab {gone} gone"
                );
            }
        }
    }

    // ---- the Layouts menu ----

    /// A layout library file named `file`, showing as `name`, whose one tab
    /// is titled `file` so that a queued layout says which file it came from.
    fn layout_in(dir: &std::path::Path, file: &str, name: &str) -> LayoutSummary {
        let path = dir.join(format!("{file}.toml"));
        std::fs::write(
            &path,
            format!(
                "[layout]\nname = \"{name}\"\n\n[[tabs]]\ntitle = \"{file}\"\n\n  \
                 [[tabs.panes]]\n  id = \"main\"\n"
            ),
        )
        .expect("write layout");
        LayoutSummary {
            name: name.to_owned(),
            description: None,
            path,
        }
    }

    /// Draw the "Layouts" menu contents for one frame under `events`.
    fn layouts_frame(
        ctx: &egui::Context,
        gui: &mut FreminalGui,
        win: &mut PerWindowState,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Rect)> {
        let raw_input = egui::RawInput {
            events,
            ..Default::default()
        };
        let output = ctx.run_ui(raw_input, |ui| {
            gui.show_layouts_menu(ui, win, window_id());
        });
        let mut texts = Vec::new();
        let mut shown = Vec::new();
        for clipped in &output.shapes {
            collect_text_rects(&clipped.shape, clipped.clip_rect, &mut texts, &mut shown);
        }
        output.drop_without_applying_deltas();
        texts
    }

    /// The tab title of the layout queued for loading: its file's name.
    fn queued_file(gui: &FreminalGui) -> Option<String> {
        gui.pending_load_layout
            .as_ref()
            .and_then(|queued| queued.layout.windows.first()?.tabs.first()?.title.clone())
    }

    /// Focus the `index`th layout entry: "Save Layout" comes first.
    fn focus_layout(
        ctx: &egui::Context,
        gui: &mut FreminalGui,
        win: &mut PerWindowState,
        index: usize,
    ) {
        layouts_frame(ctx, gui, win, Vec::new());
        for _ in 0..=(index + 1) {
            layouts_frame(ctx, gui, win, vec![key(egui::Key::Tab)]);
        }
        layouts_frame(ctx, gui, win, Vec::new());
    }

    #[test]
    fn a_focused_layout_keeps_the_focus_when_another_is_saved_above_it() {
        // Two layouts may share a name: the file tells them apart.
        for names in [["beta", "gamma"], ["same", "same"]] {
            let dir = tempfile::tempdir().expect("tempdir");
            let (mut gui, mut win) = app_with_window();
            gui.discovered_layouts = vec![
                layout_in(dir.path(), "b", names[0]),
                layout_in(dir.path(), "c", names[1]),
            ];
            let ctx = egui::Context::default();
            focus_layout(&ctx, &mut gui, &mut win, 1);

            gui.discovered_layouts
                .insert(0, layout_in(dir.path(), "a", names[0]));
            layouts_frame(&ctx, &mut gui, &mut win, Vec::new());
            layouts_frame(&ctx, &mut gui, &mut win, vec![key(egui::Key::Enter)]);

            assert_eq!(queued_file(&gui).as_deref(), Some("c"), "{names:?}");
        }
    }

    #[test]
    fn enter_does_nothing_after_the_focused_layout_goes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut gui, mut win) = app_with_window();
        gui.discovered_layouts = ["a", "b", "c"]
            .map(|file| layout_in(dir.path(), file, file))
            .to_vec();
        let ctx = egui::Context::default();
        focus_layout(&ctx, &mut gui, &mut win, 1);

        gui.discovered_layouts.remove(1);
        layouts_frame(&ctx, &mut gui, &mut win, Vec::new());
        layouts_frame(&ctx, &mut gui, &mut win, vec![key(egui::Key::Enter)]);

        assert_eq!(queued_file(&gui), None, "Enter loaded a neighbour");
        assert_eq!(gui.pending_save_layout, None);
    }

    // ---- the Save Layout prompt ----

    #[test]
    fn the_save_layout_menu_entry_and_action_open_the_same_prompt() {
        let (mut by_menu, mut menu_win) = app_with_window();
        let ctx = egui::Context::default();
        let texts = layouts_frame(&ctx, &mut by_menu, &mut menu_win, Vec::new());
        let pos = texts
            .iter()
            .find_map(|(text, rect)| (text == "Save Layout").then(|| rect.center()))
            .expect("the Save Layout entry");
        layouts_frame(
            &ctx,
            &mut by_menu,
            &mut menu_win,
            vec![egui::Event::PointerMoved(pos), pointer_button(pos, true)],
        );
        layouts_frame(
            &ctx,
            &mut by_menu,
            &mut menu_win,
            vec![pointer_button(pos, false)],
        );

        let (mut by_action, mut action_win) = app_with_window();
        by_action.apply_deferred_action(KeyAction::SaveLayout, &mut action_win, window_id());

        assert_eq!(by_menu.pending_save_layout.as_deref(), Some(""));
        assert_eq!(by_action.pending_save_layout, by_menu.pending_save_layout);
    }

    /// Draw the Save Layout prompt for one frame under `events`.
    fn save_prompt_frame(
        ctx: &egui::Context,
        gui: &mut FreminalGui,
        win: &PerWindowState,
        events: Vec<egui::Event>,
    ) -> Option<String> {
        let raw_input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut confirmed = None;
        let output = ctx.run_ui(raw_input, |ui| {
            confirmed = gui.show_save_layout_prompt(ui.ctx(), win);
        });
        output.drop_without_applying_deltas();
        confirmed
    }

    /// A prompt that has been on screen long enough for its field to have the
    /// focus, with `typed` entered into it.
    fn save_prompt_with(typed: &str) -> (FreminalGui, PerWindowState, egui::Context) {
        let (mut gui, win) = app_with_window();
        let ctx = egui::Context::default();
        gui.open_save_layout_prompt();
        for _ in 0..2 {
            save_prompt_frame(&ctx, &mut gui, &win, Vec::new());
        }
        if !typed.is_empty() {
            let text = egui::Event::Text(typed.to_owned());
            save_prompt_frame(&ctx, &mut gui, &win, vec![text]);
        }
        (gui, win, ctx)
    }

    #[test]
    fn enter_in_the_save_layout_prompt_returns_the_name_and_closes_it() {
        let (mut gui, win, ctx) = save_prompt_with("work");

        let confirmed = save_prompt_frame(&ctx, &mut gui, &win, vec![key(egui::Key::Enter)]);

        assert_eq!(confirmed.as_deref(), Some("work"));
        assert_eq!(gui.pending_save_layout, None);
    }

    #[test]
    fn enter_in_the_save_layout_prompt_does_nothing_without_a_name() {
        let (mut gui, win, ctx) = save_prompt_with("");

        let confirmed = save_prompt_frame(&ctx, &mut gui, &win, vec![key(egui::Key::Enter)]);

        assert_eq!(confirmed, None);
        assert_eq!(gui.pending_save_layout.as_deref(), Some(""));
    }

    #[test]
    fn escape_closes_the_save_layout_prompt_without_a_name() {
        let (mut gui, win, ctx) = save_prompt_with("work");

        let confirmed = save_prompt_frame(&ctx, &mut gui, &win, vec![key(egui::Key::Escape)]);

        assert_eq!(confirmed, None);
        assert_eq!(gui.pending_save_layout, None);
    }

    #[test]
    fn a_click_on_save_in_the_save_layout_prompt_returns_the_name_and_closes_it() {
        let (mut gui, win, ctx) = save_prompt_with("work");
        let mut save = None;
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = gui.show_save_layout_prompt(ui.ctx(), &win);
        });
        for clipped in &output.shapes {
            if let egui::Shape::Text(text) = &clipped.shape
                && text.galley.text() == "Save"
            {
                save = Some(text.galley.rect.translate(text.pos.to_vec2()).center());
            }
        }
        output.drop_without_applying_deltas();
        let save = save.expect("the Save button");

        let moved = vec![egui::Event::PointerMoved(save), pointer_button(save, true)];
        assert_eq!(save_prompt_frame(&ctx, &mut gui, &win, moved), None);
        let release = vec![pointer_button(save, false)];
        let confirmed = save_prompt_frame(&ctx, &mut gui, &win, release);

        assert_eq!(confirmed.as_deref(), Some("work"));
        assert_eq!(gui.pending_save_layout, None);
    }

    /// Press on the entry of "c", below "b", change the list with `change`,
    /// release where the press was, and return the file of the layout that was
    /// queued.
    fn press_then_release_on_c(change: impl FnOnce(&mut Vec<LayoutSummary>)) -> Option<String> {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut gui, mut win) = app_with_window();
        gui.discovered_layouts = ["b", "c"]
            .map(|file| layout_in(dir.path(), file, file))
            .to_vec();
        let ctx = egui::Context::default();
        let texts = layouts_frame(&ctx, &mut gui, &mut win, Vec::new());
        let pos = texts
            .iter()
            .find_map(|(text, rect)| (text == "c").then(|| rect.center()))
            .expect("the entry of c");
        layouts_frame(
            &ctx,
            &mut gui,
            &mut win,
            vec![egui::Event::PointerMoved(pos)],
        );
        layouts_frame(&ctx, &mut gui, &mut win, vec![pointer_button(pos, true)]);

        change(&mut gui.discovered_layouts);
        layouts_frame(&ctx, &mut gui, &mut win, Vec::new());
        layouts_frame(&ctx, &mut gui, &mut win, vec![pointer_button(pos, false)]);
        queued_file(&gui)
    }

    #[test]
    fn a_press_on_a_layout_is_not_released_on_another() {
        // Another is saved above it: the release is still the pressed entry's.
        let dir = tempfile::tempdir().expect("tempdir");
        let above = layout_in(dir.path(), "a", "a");
        let saved = press_then_release_on_c(|layouts| layouts.insert(0, above));
        assert_eq!(saved.as_deref(), Some("c"));

        // The entry above it goes: "c" moves up from under the pointer.
        let removed = press_then_release_on_c(|layouts| {
            layouts.remove(0);
        });
        assert_eq!(removed.as_deref(), Some("c"));

        // The pressed entry itself goes, and another takes its place.
        let below = layout_in(dir.path(), "d", "d");
        let replaced = press_then_release_on_c(|layouts| layouts[1] = below);
        assert_eq!(replaced, None);
    }

    #[test]
    fn a_rename_of_a_tab_hidden_in_a_collapsed_group_is_cancelled() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let hidden = win.tabs.iter().nth(1).expect("tab 1").id;
        win.tabs.toggle_group_collapse(id).expect("collapse");
        win.renaming_tab = Some(hidden);
        win.rename_buffer = "typing".to_owned();
        let (_ctx, _frame) = first_frame(&gui, &mut win, 1400.0);
        assert_eq!(win.renaming_tab, None);
        assert_eq!(win.rename_buffer, "");
    }

    // ---- the group editor and the tab menu ----

    use crate::gui::group_editor::GroupEditor;

    /// A secondary click at `pos`: move, press, release, one frame each.
    fn right_click(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        pos: egui::Pos2,
    ) -> BarFrame {
        bar_frame(ctx, gui, win, 1400.0, vec![egui::Event::PointerMoved(pos)]);
        bar_frame(ctx, gui, win, 1400.0, vec![secondary_button(pos, true)]);
        bar_frame(ctx, gui, win, 1400.0, vec![secondary_button(pos, false)])
    }

    /// A grouped window whose group's editor was opened by right-clicking the
    /// chip, and settled.
    fn window_with_open_editor() -> (FreminalGui, PerWindowState, TabGroupId, egui::Context) {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let ctx = egui::Context::default();
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let chip = chip_frames(&frame, group_fill(&gui, &win, id))[0];
        right_click(&ctx, &gui, &mut win, chip.center());
        settle(&ctx, &gui, &mut win, 1400.0);
        (gui, win, id, ctx)
    }

    #[test]
    fn a_right_click_on_a_chip_opens_the_editor_and_reports_the_overlay() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        let editor = win.group_editor.clone().expect("the editor is open");
        assert_eq!(editor, GroupEditor::open(id, "work"));

        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(frame.popup, TabBarPopup::Open, "reported as a bar popup");
        // The damage sample of the frame differs from that of a frame without
        // the editor, so opening it reaches chrome damage.
        let sample = |popup| {
            crate::gui::chrome_damage::PopupPresence::sample(
                crate::gui::chrome_damage::MenuDropdown::Closed,
                popup,
                TabBarTooltip::Idle,
                TabBarDragState::Idle,
                None,
                &[],
            )
        };
        assert_ne!(sample(frame.popup), sample(TabBarPopup::Closed));
    }

    #[test]
    fn typing_reaches_the_name_field_and_enter_commits_it() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::Text("!".to_owned())],
        );
        let editor = win.group_editor.clone().expect("still open");
        assert_eq!(editor.name, "work!", "the keystroke went to the field");
        assert_eq!(editor.original_name, "work");

        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, vec![key(egui::Key::Enter)]);
        assert!(
            matches!(&frame.action, TabBarAction::RenameGroup(group, name)
                if *group == id && name == "work!"),
            "Enter commits the name"
        );
        assert_eq!(win.group_editor, None, "and closes the editor");
    }

    #[test]
    fn enter_on_an_unchanged_name_closes_without_a_rename() {
        let (gui, mut win, _id, ctx) = window_with_open_editor();
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, vec![key(egui::Key::Enter)]);
        assert!(matches!(frame.action, TabBarAction::None));
        assert_eq!(win.group_editor, None);
    }

    #[test]
    fn escape_restores_the_name_and_closes_without_a_rename() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::Text("!".to_owned())],
        );
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, vec![key(egui::Key::Escape)]);
        assert!(matches!(frame.action, TabBarAction::None), "no rename");
        assert_eq!(win.group_editor, None, "the editor is closed");
        assert_eq!(
            win.tabs.group(id).expect("the group").name.as_deref(),
            Some("work"),
            "the group keeps its name"
        );
    }

    #[test]
    fn clicking_outside_commits_a_changed_name() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::Text("!".to_owned())],
        );
        let away = egui::pos2(1300.0, 200.0);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::PointerMoved(away)],
        );
        let frame = bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![pointer_button(away, true)],
        );
        assert!(
            matches!(&frame.action, TabBarAction::RenameGroup(group, name)
                if *group == id && name == "work!")
        );
        assert_eq!(win.group_editor, None);
    }

    #[test]
    fn a_swatch_click_sets_the_colour_and_keeps_the_editor_open() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let palette = win.effective_theme(&gui.config).palette;
        let fill =
            crate::gui::colors::rgb_to_color32(palette.tab_group_colors(TabGroupColor::Cyan).fill);
        let swatch = frame
            .painted
            .iter()
            .find(|(rect, painted, stroke)| {
                *painted == fill && *stroke <= 0.0 && (rect.width() - 18.0).abs() < EPS
            })
            .map(|(rect, _, _)| *rect)
            .expect("the cyan swatch is drawn");
        let action = click_at(&ctx, &gui, &mut win, 1400.0, swatch.center());
        assert!(
            matches!(action, TabBarAction::SetGroupColor(group, TabGroupColor::Cyan) if group == id)
        );
        assert!(win.group_editor.is_some(), "the editor stays open");
    }

    /// Type `text` into the open editor of `win`.
    fn type_into_editor(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        text: &str,
    ) {
        bar_frame(
            ctx,
            gui,
            win,
            1400.0,
            vec![egui::Event::Text(text.to_owned())],
        );
    }

    /// Click the cyan swatch of the open editor and apply the colour it
    /// chooses, as the window does.
    fn click_cyan_swatch(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        id: TabGroupId,
    ) {
        let frame = bar_frame(ctx, gui, win, 1400.0, Vec::new());
        let palette = win.effective_theme(&gui.config).palette;
        let fill =
            crate::gui::colors::rgb_to_color32(palette.tab_group_colors(TabGroupColor::Cyan).fill);
        let swatch = frame
            .painted
            .iter()
            .find(|(rect, painted, stroke)| {
                *painted == fill && *stroke <= 0.0 && (rect.width() - 18.0).abs() < EPS
            })
            .map(|(rect, _, _)| *rect)
            .expect("the cyan swatch is drawn");
        let action = click_at(ctx, gui, win, 1400.0, swatch.center());
        assert!(
            matches!(action, TabBarAction::SetGroupColor(group, TabGroupColor::Cyan) if group == id)
        );
        gui.dispatch_tab_bar_action(action, win);
    }

    #[test]
    fn a_swatch_click_keeps_the_typed_name_out_of_the_model_so_escape_restores_it() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        type_into_editor(&ctx, &gui, &mut win, "!");
        click_cyan_swatch(&ctx, &gui, &mut win, id);
        assert_eq!(
            group_name(&win, id).as_deref(),
            Some("work"),
            "not committed"
        );
        assert_eq!(
            win.tabs.group(id).map(|g| g.color),
            Some(TabGroupColor::Cyan)
        );

        bar_frame(&ctx, &gui, &mut win, 1400.0, vec![key(egui::Key::Escape)]);
        assert_eq!(win.group_editor, None);
        assert_eq!(group_name(&win, id).as_deref(), Some("work"), "restored");
        assert_eq!(
            win.tabs.group(id).map(|g| g.color),
            Some(TabGroupColor::Cyan)
        );
    }

    #[test]
    fn retyping_the_original_name_after_a_swatch_click_keeps_it() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        type_into_editor(&ctx, &gui, &mut win, "!");
        click_cyan_swatch(&ctx, &gui, &mut win, id);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![key(egui::Key::Backspace)],
        );
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, vec![key(egui::Key::Enter)]);
        assert!(
            matches!(frame.action, TabBarAction::None),
            "nothing changed"
        );
        assert_eq!(group_name(&win, id).as_deref(), Some("work"));
    }

    #[test]
    fn enter_after_a_swatch_click_commits_the_typed_name() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        type_into_editor(&ctx, &gui, &mut win, "!");
        click_cyan_swatch(&ctx, &gui, &mut win, id);
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, vec![key(egui::Key::Enter)]);
        gui.dispatch_tab_bar_action(frame.action, &mut win);
        assert_eq!(group_name(&win, id).as_deref(), Some("work!"));
        assert_eq!(win.group_editor, None);
    }

    #[test]
    fn a_closing_action_commits_the_typed_name() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        type_into_editor(&ctx, &gui, &mut win, "!");
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let button = text_rect(&frame, "New Tab in Group").expect("the button is drawn");
        let action = click_at(&ctx, &gui, &mut win, 1400.0, button.center());
        assert!(matches!(action, TabBarAction::NewTabInGroup(group) if group == id));
        assert_eq!(group_name(&win, id).as_deref(), Some("work!"));
        assert_eq!(win.group_editor, None);
    }

    #[test]
    fn close_group_is_disabled_when_the_group_holds_every_tab() {
        let (gui, mut win, id) = grouped_window(3, 0..3, Some("all"));
        let ctx = egui::Context::default();
        win.group_editor = Some(GroupEditor::open(id, "all"));
        let frame = settle(&ctx, &gui, &mut win, 1400.0);
        let close = text_rect(&frame, "Close Group").expect("the button is drawn");
        let action = click_at(&ctx, &gui, &mut win, 1400.0, close.center());
        assert!(matches!(action, TabBarAction::None), "a disabled button");

        // With a tab outside the group the same button works.
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("some"));
        let ctx = egui::Context::default();
        win.group_editor = Some(GroupEditor::open(id, "some"));
        let frame = settle(&ctx, &gui, &mut win, 1400.0);
        let close = text_rect(&frame, "Close Group").expect("the button is drawn");
        let action = click_at(&ctx, &gui, &mut win, 1400.0, close.center());
        assert!(matches!(action, TabBarAction::CloseGroup(group) if group == id));
        assert_eq!(win.group_editor, None, "the editor closed");
    }

    /// A window of five tabs with groups "work" (tabs 1 and 2) and "play"
    /// (tabs 3 and 4), tab 0 active, and the two groups.
    fn window_with_two_groups() -> (FreminalGui, PerWindowState, TabGroupId, TabGroupId) {
        let (gui, mut win, work) = grouped_window(5, 1..3, Some("work"));
        let play = win.tabs.create_group_from_tab(3).expect("tab 3");
        win.tabs.add_tab_to_group(4, play).expect("tab 4");
        win.tabs
            .set_group_name(play, Some("play".to_owned()))
            .expect("the group");
        win.tabs.switch_to(0).expect("tab 0");
        (gui, win, work, play)
    }

    fn chip_of(
        gui: &FreminalGui,
        win: &PerWindowState,
        frame: &BarFrame,
        id: TabGroupId,
    ) -> egui::Rect {
        chip_frames(frame, group_fill(gui, win, id))[0]
    }

    /// A secondary click at `pos` whose press and release share one frame, as
    /// a quick click does, applying what the bar asks for as the window does.
    fn quick_right_click(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        pos: egui::Pos2,
    ) {
        bar_frame(ctx, gui, win, 1400.0, vec![egui::Event::PointerMoved(pos)]);
        let frame = bar_frame(
            ctx,
            gui,
            win,
            1400.0,
            vec![secondary_button(pos, true), secondary_button(pos, false)],
        );
        gui.dispatch_tab_bar_action(frame.action, win);
    }

    fn group_name(win: &PerWindowState, id: TabGroupId) -> Option<String> {
        win.tabs.group(id).and_then(|g| g.name.clone())
    }

    #[test]
    fn opening_another_groups_editor_commits_the_name_typed_into_the_first() {
        let (gui, mut win, work, play) = window_with_two_groups();
        let ctx = egui::Context::default();
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let at = chip_of(&gui, &win, &frame, work).center();
        right_click(&ctx, &gui, &mut win, at);
        settle(&ctx, &gui, &mut win, 1400.0);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::Text("!".to_owned())],
        );
        assert_eq!(group_name(&win, work).as_deref(), Some("work"), "not yet");

        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let at = chip_of(&gui, &win, &frame, play).center();
        quick_right_click(&ctx, &gui, &mut win, at);
        assert_eq!(
            group_name(&win, work).as_deref(),
            Some("work!"),
            "the first group keeps what was typed"
        );
    }

    #[test]
    fn an_editor_closed_because_its_chip_left_the_strip_commits_its_name() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::Text("!".to_owned())],
        );
        // A frame in which the group's chip is not drawn: no anchor.
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = gui.show_group_editor(ui, &mut win, None);
        });
        output.drop_without_applying_deltas();
        assert_eq!(win.group_editor, None, "the editor closed");
        assert_eq!(group_name(&win, id).as_deref(), Some("work!"));

        // A group that no longer exists has nothing to name.
        let (gui, mut win, id, ctx) = window_with_open_editor();
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::Text("!".to_owned())],
        );
        win.tabs.ungroup(id).expect("ungroup");
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = gui.show_group_editor(ui, &mut win, None);
        });
        output.drop_without_applying_deltas();
        assert_eq!(win.group_editor, None);
    }

    #[test]
    fn a_right_click_on_the_chip_of_the_open_editor_keeps_the_typed_name() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::Text("!".to_owned())],
        );
        let frame = bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        let chip = chip_frames(&frame, group_fill(&gui, &win, id))[0];
        quick_right_click(&ctx, &gui, &mut win, chip.center());
        // The click presses outside the editor, so it closes and commits; the
        // typed name is in the model, and a reopened editor shows it.
        assert_eq!(group_name(&win, id).as_deref(), Some("work!"));
        assert!(
            win.group_editor.is_none(),
            "the click outside the editor closed it"
        );
    }

    #[test]
    fn asking_for_the_editor_that_is_open_leaves_its_typed_name_alone() {
        let (_gui, mut win, id, _ctx) = window_with_open_editor();
        if let Some(editor) = win.group_editor.as_mut() {
            editor.name.push('!');
        }
        win.open_group_editor(id, "work");
        let editor = win.group_editor.as_ref().expect("still open");
        assert_eq!(editor.name, "work!", "the typed text is kept");
        assert_eq!(editor.original_name, "work");
        assert_eq!(group_name(&win, id).as_deref(), Some("work"), "uncommitted");
    }

    #[test]
    fn hiding_the_bar_closes_the_group_editor_and_keeps_its_name() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::Text("!".to_owned())],
        );
        FreminalGui::close_editors_of_hidden_tab_bar(&mut win);
        assert_eq!(win.group_editor, None);
        assert_eq!(group_name(&win, id).as_deref(), Some("work!"));
    }

    #[test]
    fn the_editor_closes_when_its_group_vanishes() {
        let (gui, mut win, id, ctx) = window_with_open_editor();
        win.tabs.ungroup(id).expect("ungroup");
        bar_frame(&ctx, &gui, &mut win, 1400.0, Vec::new());
        assert_eq!(win.group_editor, None);
    }

    #[test]
    fn the_editor_is_a_modal_for_the_layout_picker_and_keys() {
        let (mut gui, mut win, _id, _ctx) = window_with_open_editor();
        let _ = gui.welcome.dismiss();
        assert_eq!(
            gui.picker_cover(&win),
            crate::gui::window_overlay::OverlayCover::Covered
        );
        win.group_editor = None;
        assert_eq!(
            gui.picker_cover(&win),
            crate::gui::window_overlay::OverlayCover::Clear
        );
    }

    #[test]
    fn adding_a_tab_to_a_new_group_opens_the_editor_on_it() {
        let (gui, mut win) = numbered_window(3);
        gui.dispatch_tab_bar_action(TabBarAction::AddToNewGroup(1), &mut win);
        let group = win.tabs.groups().first().expect("a group was made").id;
        assert_eq!(win.group_editor, Some(GroupEditor::open(group, "")));

        // The name field gets the keyboard on the frames that follow.
        let ctx = egui::Context::default();
        settle(&ctx, &gui, &mut win, 1400.0);
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::Text("dev".to_owned())],
        );
        assert_eq!(win.group_editor.as_ref().expect("open").name, "dev");
    }

    /// Open the right-click menu of the tab titled `title`.
    fn open_tab_menu(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        title: &str,
    ) -> BarFrame {
        let frame = bar_frame(ctx, gui, win, 1400.0, Vec::new());
        let label = text_rect(&frame, title).expect("the tab is drawn");
        right_click(ctx, gui, win, label.center());
        settle(ctx, gui, win, 1400.0)
    }

    /// One frame of the menu bar's Tab menu drawn straight into the root ui,
    /// returning what it chose and the text it drew.
    fn tab_menu_frame(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        events: Vec<egui::Event>,
    ) -> (TabBarAction, Vec<(String, egui::Rect)>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut action = TabBarAction::None;
        let output = ctx.run_ui(raw, |ui| {
            action = gui.show_tab_menu(ui, win);
        });
        let (mut all, mut shown) = (Vec::new(), Vec::new());
        for clipped in &output.shapes {
            collect_text_rects(&clipped.shape, clipped.clip_rect, &mut all, &mut shown);
        }
        output.drop_without_applying_deltas();
        (action, shown)
    }

    /// Click the Tab menu's entry `label`, and return what the menu chose.
    fn click_tab_menu_entry(
        gui: &FreminalGui,
        win: &mut PerWindowState,
        label: &str,
    ) -> TabBarAction {
        let ctx = egui::Context::default();
        tab_menu_frame(&ctx, gui, win, Vec::new());
        let (_, texts) = tab_menu_frame(&ctx, gui, win, Vec::new());
        let at = texts
            .iter()
            .find_map(|(text, rect)| (text == label).then(|| rect.center()))
            .unwrap_or_else(|| panic!("the menu draws {label}: {texts:?}"));
        tab_menu_frame(&ctx, gui, win, vec![egui::Event::PointerMoved(at)]);
        tab_menu_frame(&ctx, gui, win, vec![pointer_button(at, true)]);
        tab_menu_frame(&ctx, gui, win, vec![pointer_button(at, false)]).0
    }

    #[test]
    fn the_menu_bars_next_and_previous_tab_skip_a_collapsed_group() {
        // Tabs 1 and 2 are in a collapsed group; tab 0 is active.
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        win.tabs
            .set_group_collapse(id, GroupCollapse::Collapsed)
            .expect("collapses");
        let next = click_tab_menu_entry(&gui, &mut win, "Next Tab");
        assert!(matches!(next, TabBarAction::NextTab), "the key's action");
        gui.dispatch_tab_bar_action(next, &mut win);
        assert_eq!(win.tabs.active_index(), 3, "next skips the hidden tabs");
        assert_eq!(
            win.tabs.group(id).map(|g| g.collapse),
            Some(GroupCollapse::Collapsed),
            "and does not expand the group"
        );
        let previous = click_tab_menu_entry(&gui, &mut win, "Previous Tab");
        assert!(matches!(previous, TabBarAction::PrevTab));
        gui.dispatch_tab_bar_action(previous, &mut win);
        assert_eq!(win.tabs.active_index(), 0, "previous skips them too");
    }

    #[test]
    fn collapse_tabs_group_is_disabled_when_no_other_tab_is_shown() {
        // The group holds every tab, and the active one is in it.
        let (gui, mut win, _id) = grouped_window(3, 0..3, Some("all"));
        win.tabs.switch_to(1).expect("tab 1");
        let action = click_tab_menu_entry(&gui, &mut win, "Collapse Tab's Group");
        assert!(matches!(action, TabBarAction::None), "a disabled entry");

        // With a tab outside the group, it works.
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("some"));
        win.tabs.switch_to(1).expect("tab 1");
        let action = click_tab_menu_entry(&gui, &mut win, "Collapse Tab's Group");
        assert!(matches!(action, TabBarAction::ToggleGroupCollapsed(group) if group == id));
    }

    #[test]
    fn the_tab_menu_offers_groups_only_where_they_apply() {
        // No groups: only "Add Tab to New Group".
        let (gui, mut win) = numbered_window(3);
        let titles = numbered_titles(3);
        let ctx = egui::Context::default();
        let menu = open_tab_menu(&ctx, &gui, &mut win, &titles[0]);
        assert_eq!(shown(&menu, "Add Tab to New Group"), 1);
        assert_eq!(shown(&menu, "Add Tab to Group"), 0);
        assert_eq!(shown(&menu, "Remove from Group"), 0);

        // One group, tab 0 outside it: it can be added to the group.
        let (gui, mut win, _id) = grouped_window(4, 1..3, Some("work"));
        let titles = numbered_titles(4);
        let ctx = egui::Context::default();
        let menu = open_tab_menu(&ctx, &gui, &mut win, &titles[0]);
        assert_eq!(shown(&menu, "Add Tab to Group"), 1);
        assert_eq!(shown(&menu, "Remove from Group"), 0);

        // A tab of the only group: nothing to add it to, but it can leave.
        let ctx = egui::Context::default();
        let menu = open_tab_menu(&ctx, &gui, &mut win, &titles[1]);
        assert_eq!(shown(&menu, "Add Tab to Group"), 0);
        assert_eq!(shown(&menu, "Remove from Group"), 1);
    }

    #[test]
    fn a_submenu_entry_asks_to_add_the_tab_to_that_group() {
        let (gui, mut win, id) = grouped_window(4, 1..3, Some("work"));
        let titles = numbered_titles(4);
        let ctx = egui::Context::default();
        let menu = open_tab_menu(&ctx, &gui, &mut win, &titles[0]);
        let entry = text_rect(&menu, "Add Tab to Group").expect("the submenu entry");
        // Hover opens the submenu.
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::PointerMoved(entry.center())],
        );
        let open = settle(&ctx, &gui, &mut win, 1400.0);
        // The chip also reads "work"; the submenu is painted last.
        let group = open
            .text_rects
            .iter()
            .rev()
            .find_map(|(shown, rect)| (shown == "work").then_some(*rect))
            .expect("the group is listed");
        let action = click_at(&ctx, &gui, &mut win, 1400.0, group.center());
        assert!(
            matches!(action, TabBarAction::AddToGroup(0, chosen) if chosen == id),
            "the wrong action"
        );
    }

    #[test]
    fn an_unnamed_group_is_listed_by_its_colour() {
        let (gui, mut win, id) = grouped_window(4, 1..3, None);
        let color = win.tabs.group(id).expect("the group").color;
        let titles = numbered_titles(4);
        let ctx = egui::Context::default();
        let menu = open_tab_menu(&ctx, &gui, &mut win, &titles[0]);
        let entry = text_rect(&menu, "Add Tab to Group").expect("the submenu entry");
        bar_frame(
            &ctx,
            &gui,
            &mut win,
            1400.0,
            vec![egui::Event::PointerMoved(entry.center())],
        );
        let open = settle(&ctx, &gui, &mut win, 1400.0);
        let expected = format!("Unnamed {} group", color.label().to_lowercase());
        assert_eq!(shown(&open, &expected), 1);
    }

    #[test]
    fn remove_from_group_asks_to_take_the_tab_out() {
        let (gui, mut win, _id) = grouped_window(4, 1..3, Some("work"));
        let titles = numbered_titles(4);
        let ctx = egui::Context::default();
        let menu = open_tab_menu(&ctx, &gui, &mut win, &titles[1]);
        let entry = text_rect(&menu, "Remove from Group").expect("the entry");
        let action = click_at(&ctx, &gui, &mut win, 1400.0, entry.center());
        assert!(
            matches!(action, TabBarAction::RemoveFromGroup(1)),
            "the wrong action"
        );
    }

    // ---- the password lock both bars draw ----

    use crate::gui::chrome_damage::{ChromeSnapshotStart, PasswordIndicator, TabBarSample};
    use crate::gui::terminal::cursor_appearance::EchoState;

    fn set_echo_off(win: &mut PerWindowState, echo: [EchoState; 2]) {
        for (tab, echo) in win.tabs.iter_mut().zip(echo) {
            tab.active_pane_mut().expect("a pane").echo_off.store(
                echo == EchoState::EchoOff,
                std::sync::atomic::Ordering::Relaxed,
            );
        }
    }

    /// Record the chrome sample as a frame does before it draws the bars, and
    /// return the lock for the menu bar and where the sample is.
    fn record_locks(
        gui: &FreminalGui,
        win: &mut PerWindowState,
    ) -> (EchoState, ChromeSnapshotStart) {
        let indicator = PasswordIndicator::from_config(gui.config.security.password_indicator);
        let menu_bar_lock = TabBarSample::lock_of(win.tabs.active_tab(), indicator);
        let look = crate::gui::program_status_watch::refresh_program_status(&mut win.tabs);
        let start = win.begin_chrome_snapshot(
            gui.config.tab_title.policy,
            &gui.config.tab_title.separator,
            indicator,
            &look,
            crate::gui::app_impl::TabBarVisibility::Shown,
            menu_bar_lock,
        );
        (menu_bar_lock, start)
    }

    /// Draw the real tab bar for one frame from the sample at `sampled`, and
    /// return every text painted with its place.
    fn draw_recorded_bar(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        sampled: ChromeSnapshotStart,
    ) -> Vec<(String, egui::Rect)> {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, SCREEN_HEIGHT),
            )),
            ..Default::default()
        };
        let look = crate::gui::program_status_watch::refresh_program_status(&mut win.tabs);
        let mut output = ctx.run_ui(raw, |ui| {
            gui.show_tab_bar(win, ui, &look, sampled);
        });
        let (mut all, mut shown) = (Vec::new(), Vec::new());
        for clipped in std::mem::take(&mut output.shapes) {
            collect_text_rects(&clipped.shape, clipped.clip_rect, &mut all, &mut shown);
        }
        output.drop_without_applying_deltas();
        shown
    }

    /// Where each glyph `lock` was painted, left to right.
    fn glyphs(texts: &[(String, egui::Rect)], lock: char) -> Vec<f32> {
        let mut at: Vec<f32> = texts
            .iter()
            .filter(|(text, _)| text.contains(lock))
            .map(|(_, rect)| rect.center().x)
            .collect();
        at.sort_by(f32::total_cmp);
        at
    }

    const MENU_LOCK: char = '\u{f023}';
    const TAB_LOCK: char = '\u{f084}';

    /// The states of the two tabs as recorded, as they are when the bars draw,
    /// and how many tab locks the recording asks for.
    const LOCK_CHANGES: [([EchoState; 2], [EchoState; 2], usize); 4] = {
        use EchoState::{EchoOff, Normal};
        [
            ([EchoOff, EchoOff], [Normal, Normal], 2),
            ([Normal, Normal], [EchoOff, EchoOff], 0),
            ([Normal, EchoOff], [EchoOff, Normal], 1),
            ([EchoOff, Normal], [Normal, EchoOff], 1),
        ]
    };

    #[test]
    fn the_menu_bar_draws_the_lock_recorded_before_it_drew() {
        for (recorded, live, _) in LOCK_CHANGES {
            let (mut gui, mut win) = numbered_window(2);
            let ctx = egui::Context::default();
            set_echo_off(&mut win, recorded);
            menu_bar_after(&ctx, &mut gui, &mut win, Vec::new());
            assert_eq!(
                win.tabs.active_index(),
                1,
                "setup: the second tab is active"
            );
            let (lock, _) = record_locks(&gui, &mut win);
            set_echo_off(&mut win, live);

            let menu = menu_bar_frame_with(&ctx, &mut gui, &mut win, Vec::new(), lock);
            let expected = usize::from(recorded[1] == EchoState::EchoOff);
            assert_eq!(glyphs(&menu, MENU_LOCK).len(), expected, "{recorded:?}");
        }
    }

    /// Where the tab locks must be: each on the tab that was recorded locked,
    /// told apart by the titles either side of the boundary.
    fn assert_tab_locks(texts: &[(String, egui::Rect)], recorded: [EchoState; 2], count: usize) {
        let at = glyphs(texts, TAB_LOCK);
        assert_eq!(at.len(), count, "{recorded:?}: {at:?}");
        if count == 1 {
            let titles = numbered_titles(2);
            let first = texts
                .iter()
                .find_map(|(text, rect)| (*text == titles[0]).then_some(*rect))
                .expect("the first title");
            let second = recorded[1] == EchoState::EchoOff;
            assert_eq!(at[0] > first.right(), second, "{recorded:?}: {at:?}");
        }
    }

    #[test]
    fn every_tab_draws_the_lock_recorded_before_the_bar_drew() {
        for (recorded, live, count) in LOCK_CHANGES {
            let (gui, mut win) = numbered_window(2);
            let ctx = egui::Context::default();
            set_echo_off(&mut win, recorded);
            settle(&ctx, &gui, &mut win, 1400.0);
            let (_, sampled) = record_locks(&gui, &mut win);
            set_echo_off(&mut win, live);

            let texts = draw_recorded_bar(&ctx, &gui, &mut win, sampled);
            assert_tab_locks(&texts, recorded, count);
        }
    }

    /// The bar borrows the sample's badges to draw from. What it leaves behind
    /// is what the next frame is compared with.
    #[test]
    fn drawing_the_bar_leaves_the_sample_as_it_was() {
        let (gui, mut win) = numbered_window(2);
        let ctx = egui::Context::default();
        set_echo_off(&mut win, [EchoState::Normal, EchoState::EchoOff]);
        let (_, sampled) = record_locks(&gui, &mut win);
        let before = win.chrome_tab_bar_sample(sampled).clone();
        assert_eq!(before.tab_badges.len(), 2, "setup: a badge per tab");

        draw_recorded_bar(&ctx, &gui, &mut win, sampled);
        assert_eq!(*win.chrome_tab_bar_sample(sampled), before);
    }

    #[test]
    fn a_dragged_strip_draws_the_recorded_locks_too() {
        for (recorded, live, count) in LOCK_CHANGES {
            let (gui, mut win) = numbered_window(2);
            let ctx = egui::Context::default();
            let titles = numbered_titles(2);
            set_echo_off(&mut win, recorded);
            let settled = settle(&ctx, &gui, &mut win, 1400.0);
            let from = text_rect(&settled, &titles[0])
                .expect("the first title")
                .center();
            let to = from + egui::vec2(6.0, 0.0);
            let mut drag = |events| bar_frame(&ctx, &gui, &mut win, 1400.0, events);
            drag(vec![egui::Event::PointerMoved(from)]);
            drag(vec![egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }]);
            drag(vec![egui::Event::PointerMoved(to + egui::vec2(6.0, 0.0))]);
            drag(vec![egui::Event::PointerMoved(to)]);
            assert!(win.dragging_tab.is_some(), "setup: a tab is dragged");
            let (_, sampled) = record_locks(&gui, &mut win);
            set_echo_off(&mut win, live);

            let texts = draw_recorded_bar(&ctx, &gui, &mut win, sampled);
            assert!(
                win.dragging_tab.is_some(),
                "the strip drawn was the dragged one"
            );
            assert_eq!(glyphs(&texts, TAB_LOCK).len(), count, "{recorded:?}");
        }
    }

    // ---- the menu bar ----

    /// Draw the real menu bar for one frame and return every text painted, with
    /// the place it was painted at.
    fn menu_bar_frame(
        ctx: &egui::Context,
        gui: &mut FreminalGui,
        win: &mut PerWindowState,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Rect)> {
        let lock = live_menu_lock(gui, win);
        menu_bar_frame_with(ctx, gui, win, events, lock)
    }

    /// The lock the frame would record for the menu bar as `win` is now.
    fn live_menu_lock(gui: &FreminalGui, win: &PerWindowState) -> EchoState {
        let indicator = PasswordIndicator::from_config(gui.config.security.password_indicator);
        TabBarSample::lock_of(win.tabs.active_tab(), indicator)
    }

    /// [`menu_bar_frame`] with the lock the menu bar is given.
    fn menu_bar_frame_with(
        ctx: &egui::Context,
        gui: &mut FreminalGui,
        win: &mut PerWindowState,
        events: Vec<egui::Event>,
        lock: EchoState,
    ) -> Vec<(String, egui::Rect)> {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, SCREEN_HEIGHT),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |ui| {
            egui::Panel::top("menu_bar")
                .show(ui, |ui| gui.show_menu_bar(ui, win, window_id(), lock));
        });
        let (mut all, mut shown) = (Vec::new(), Vec::new());
        for clipped in std::mem::take(&mut output.shapes) {
            collect_text_rects(&clipped.shape, clipped.clip_rect, &mut all, &mut shown);
        }
        output.drop_without_applying_deltas();
        shown
    }

    /// Give the menu bar `events`, let it settle, and return what it shows.
    fn menu_bar_after(
        ctx: &egui::Context,
        gui: &mut FreminalGui,
        win: &mut PerWindowState,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Rect)> {
        menu_bar_frame(ctx, gui, win, events);
        menu_bar_frame(ctx, gui, win, Vec::new());
        menu_bar_frame(ctx, gui, win, Vec::new())
    }

    #[test]
    fn hovering_a_menu_opens_it_only_while_another_menu_is_open() {
        let (mut gui, mut win) = numbered_window(2);
        let ctx = egui::Context::default();
        let bar = menu_bar_after(&ctx, &mut gui, &mut win, Vec::new());
        let title = |name: &str| {
            let found = bar.iter().find(|(text, _)| text == name);
            found.expect("the menu is on the bar").1.center()
        };
        let (edit, tab) = (title("Edit"), title("Tab"));
        // An entry of the Edit menu, and one of the Tab menu.
        let open = |shown: &[(String, egui::Rect)]| {
            ["Select All", "New Tab"].map(|entry| shown.iter().any(|(text, _)| text == entry))
        };

        let moved = |to| vec![egui::Event::PointerMoved(to)];
        for at in [edit, tab] {
            let hovered = menu_bar_after(&ctx, &mut gui, &mut win, moved(at));
            assert_eq!(open(&hovered), [false, false], "no menu is open yet");
        }

        menu_bar_after(&ctx, &mut gui, &mut win, moved(edit));
        menu_bar_frame(&ctx, &mut gui, &mut win, vec![pointer_button(edit, true)]);
        let clicked = menu_bar_after(&ctx, &mut gui, &mut win, vec![pointer_button(edit, false)]);
        assert_eq!(open(&clicked), [true, false], "a click opens Edit");

        let switched = menu_bar_after(&ctx, &mut gui, &mut win, moved(tab));
        assert_eq!(open(&switched), [false, true], "the hover moves on to Tab");
        let back = menu_bar_after(&ctx, &mut gui, &mut win, moved(edit));
        assert_eq!(open(&back), [true, false], "and back to Edit");
    }

    // ---- the preset entries ----

    use crate::gui::chrome_damage::MenuDropdown;
    use crate::gui::preset_picker::{PresetPickerOutcome, PresetSelection};

    /// A menu entry that opens the preset list.
    #[derive(Debug, Clone, Copy)]
    enum PresetEntry {
        NewTab,
        Switch,
    }

    impl PresetEntry {
        const ALL: [Self; 2] = [Self::NewTab, Self::Switch];

        const fn menu(self) -> &'static str {
            match self {
                Self::NewTab => "Tab",
                Self::Switch => "Pane",
            }
        }

        const fn label(self) -> &'static str {
            match self {
                Self::NewTab => "New Tab with Preset...",
                Self::Switch => "Switch Preset...",
            }
        }

        const fn action(self) -> KeyAction {
            match self {
                Self::NewTab => KeyAction::NewTabWithPreset,
                Self::Switch => KeyAction::SwitchPreset,
            }
        }
    }

    /// How a menu entry is pressed. egui closes a menu by itself on a pointer
    /// click only, so the two are different paths.
    #[derive(Debug, Clone, Copy)]
    enum Press {
        Pointer,
        Keyboard,
    }

    /// An app with the preset `dim`, one window of one tab, and no welcome
    /// overlay.
    fn preset_app() -> (FreminalGui, PerWindowState) {
        let config = crate::gui::pane_preset::test_support::with_presets(
            Config::default(),
            &[(
                "dim",
                crate::gui::pane_preset::test_support::looks(None, None, None),
            )],
        );
        let (mut gui, _panes) = gui_with_windows(&config, &[1]);
        let _ = gui.welcome.dismiss();
        let win = gui.windows.remove(&window_id()).expect("window 1 exists");
        (gui, win)
    }

    /// One frame of the contents of the menu that holds `entry`, drawn
    /// straight into the root ui. Returns the text it drew.
    fn entry_menu_frame(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        entry: PresetEntry,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Rect)> {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |ui| match entry {
            PresetEntry::NewTab => {
                let chosen = gui.show_tab_menu(ui, win);
                assert!(matches!(chosen, TabBarAction::None), "no tab bar action");
            }
            PresetEntry::Switch => gui.show_pane_menu(ui, win),
        });
        let (mut all, mut shown) = (Vec::new(), Vec::new());
        for clipped in &output.shapes {
            collect_text_rects(&clipped.shape, clipped.clip_rect, &mut all, &mut shown);
        }
        output.drop_without_applying_deltas();
        shown
    }

    fn place_of(texts: &[(String, egui::Rect)], wanted: &str) -> egui::Pos2 {
        texts
            .iter()
            .find_map(|(text, rect)| (text == wanted).then(|| rect.center()))
            .unwrap_or_else(|| panic!("{wanted} is not drawn: {texts:?}"))
    }

    /// Click the entry in its menu's contents.
    fn click_preset_entry(gui: &FreminalGui, win: &mut PerWindowState, entry: PresetEntry) {
        let ctx = egui::Context::default();
        entry_menu_frame(&ctx, gui, win, entry, Vec::new());
        let texts = entry_menu_frame(&ctx, gui, win, entry, Vec::new());
        let at = place_of(&texts, entry.label());
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![pointer_button(at, true)],
            vec![pointer_button(at, false)],
        ] {
            entry_menu_frame(&ctx, gui, win, entry, events);
        }
    }

    /// Click the entry labelled `label` in the "Pane" menu's contents, the
    /// menu that also holds the preset switch.
    fn click_pane_menu_entry(gui: &FreminalGui, win: &mut PerWindowState, label: &str) {
        let ctx = egui::Context::default();
        let entry = PresetEntry::Switch;
        entry_menu_frame(&ctx, gui, win, entry, Vec::new());
        let texts = entry_menu_frame(&ctx, gui, win, entry, Vec::new());
        let at = place_of(&texts, label);
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![pointer_button(at, true)],
            vec![pointer_button(at, false)],
        ] {
            entry_menu_frame(&ctx, gui, win, entry, events);
        }
    }

    #[test]
    fn the_zoom_entry_and_the_zoom_key_do_the_same() {
        use crate::gui::panes::{PaneIdGenerator, SplitDirection};

        let (mut gui, mut win) = preset_app();
        let first = win.tabs.active_tab().active_pane;
        let second = PaneIdGenerator::new(100).next_id();
        let (pane, rx) = crate::gui::app_impl::window_bench::detached_pane(second);
        let tab = win.tabs.active_tab_mut();
        tab.pane_tree
            .split_with_id(first, SplitDirection::Horizontal, pane)
            .expect("the split succeeds");
        tab.active_pane = first;
        for pane in tab.pane_tree.iter_panes_mut().expect("a tree") {
            pane.view_state.record_sent_size((80, 24), (8, 16));
        }
        let state = |win: &PerWindowState| {
            let tab = win.tabs.active_tab();
            let sent: Vec<(usize, usize)> = tab
                .pane_tree
                .iter_panes()
                .expect("a tree")
                .iter()
                .map(|pane| pane.view_state.last_sent_size)
                .collect();
            (tab.zoomed_pane, sent)
        };
        let zoomed = (Some(first), vec![(80, 24), (80, 24)]);
        let unzoomed = (None, vec![(80, 24), (80, 24)]);

        click_pane_menu_entry(&gui, &mut win, "Zoom Pane");
        assert_eq!(state(&win), zoomed, "menu");
        click_pane_menu_entry(&gui, &mut win, "Un-Zoom Pane");
        assert_eq!(state(&win), unzoomed, "menu");

        gui.apply_deferred_action(KeyAction::ZoomPane, &mut win, window_id());
        assert_eq!(state(&win), zoomed, "key");
        gui.apply_deferred_action(KeyAction::ZoomPane, &mut win, window_id());
        assert_eq!(state(&win), unzoomed, "key");
        assert!(rx.try_recv().is_err(), "neither sends a size");
    }

    #[test]
    fn each_preset_entry_is_drawn_with_its_key_and_queues_its_action() {
        for entry in PresetEntry::ALL {
            let (gui, mut win) = preset_app();
            let ctx = egui::Context::default();
            entry_menu_frame(&ctx, &gui, &mut win, entry, Vec::new());
            let texts = entry_menu_frame(&ctx, &gui, &mut win, entry, Vec::new());
            let key = gui
                .binding_map
                .combo_for(entry.action())
                .expect("the action is bound by default")
                .display_platform();
            let row = place_of(&texts, entry.label()).y;
            assert!(
                texts
                    .iter()
                    .any(|(text, rect)| *text == key && (rect.center().y - row).abs() < 2.0),
                "{entry:?} shows {key}: {texts:?}"
            );

            click_preset_entry(&gui, &mut win, entry);

            assert_eq!(win.pending_menu_actions, vec![entry.action()], "{entry:?}");
        }
    }

    #[test]
    fn each_preset_entry_queues_its_action_from_the_keyboard() {
        for entry in PresetEntry::ALL {
            let (gui, mut win) = preset_app();
            let ctx = egui::Context::default();
            entry_menu_frame(&ctx, &gui, &mut win, entry, Vec::new());
            let texts = entry_menu_frame(&ctx, &gui, &mut win, entry, Vec::new());
            let at = place_of(&texts, entry.label());
            let focused = |ctx: &egui::Context| {
                ctx.memory(egui::Memory::focused)
                    .and_then(|id| ctx.read_response(id))
                    .is_some_and(|response| response.rect.contains(at))
            };

            let mut tabs = 0;
            while !focused(&ctx) {
                assert!(tabs < 12, "Tab never reaches {entry:?}");
                entry_menu_frame(&ctx, &gui, &mut win, entry, vec![key(egui::Key::Tab)]);
                tabs += 1;
            }
            assert_eq!(win.pending_menu_actions, Vec::<KeyAction>::new());
            entry_menu_frame(&ctx, &gui, &mut win, entry, vec![key(egui::Key::Enter)]);

            assert_eq!(win.pending_menu_actions, vec![entry.action()], "{entry:?}");
        }
    }

    #[test]
    fn switch_preset_is_disabled_without_a_pane_to_switch() {
        let (gui, mut win) = preset_app();
        win.tabs.active_tab_mut().active_pane =
            crate::gui::panes::PaneIdGenerator::new(100).next_id();

        click_preset_entry(&gui, &mut win, PresetEntry::Switch);

        assert_eq!(win.pending_menu_actions, Vec::<KeyAction>::new());
    }

    /// One frame of the menu bar with the preset list over it, then the
    /// queued menu actions, in the order `update()` does them.
    fn bar_and_list_frame(
        ctx: &egui::Context,
        gui: &mut FreminalGui,
        win: &mut PerWindowState,
        events: Vec<egui::Event>,
    ) -> (Vec<(String, egui::Rect)>, PresetPickerOutcome) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, SCREEN_HEIGHT),
            )),
            events,
            ..Default::default()
        };
        let mut outcome = PresetPickerOutcome::Idle;
        let mut output = ctx.run_ui(raw, |ui| {
            let cover = gui.preset_picker_cover(win);
            let (_, menu_open) = egui::Panel::top("menu_bar")
                .show(ui, |ui| {
                    let lock = live_menu_lock(gui, win);
                    gui.show_menu_bar(ui, win, window_id(), lock)
                })
                .inner;
            let menu = if menu_open {
                MenuDropdown::Open
            } else {
                MenuDropdown::Closed
            };
            outcome = gui.show_preset_picker(ui.ctx(), win, cover, menu, TabBarPopup::Closed);
        });
        let (mut all, mut shown) = (Vec::new(), Vec::new());
        for clipped in std::mem::take(&mut output.shapes) {
            collect_text_rects(&clipped.shape, clipped.clip_rect, &mut all, &mut shown);
        }
        output.drop_without_applying_deltas();
        let mut deferred = Vec::new();
        for queued in std::mem::take(&mut win.pending_menu_actions) {
            FreminalGui::dispatch_menu_action(win, queued, &mut deferred);
        }
        for action in deferred {
            gui.apply_deferred_action(action, win, window_id());
        }
        (shown, outcome)
    }

    fn bar_and_list_click(
        ctx: &egui::Context,
        gui: &mut FreminalGui,
        win: &mut PerWindowState,
        label: &str,
    ) {
        bar_and_list_frame(ctx, gui, win, Vec::new());
        let (texts, _) = bar_and_list_frame(ctx, gui, win, Vec::new());
        let at = place_of(&texts, label);
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![pointer_button(at, true)],
            vec![pointer_button(at, false)],
        ] {
            bar_and_list_frame(ctx, gui, win, events);
        }
    }

    /// Tab to the entry `label` of the open dropdown and press Enter.
    fn bar_and_list_enter(
        ctx: &egui::Context,
        gui: &mut FreminalGui,
        win: &mut PerWindowState,
        label: &str,
    ) {
        bar_and_list_frame(ctx, gui, win, Vec::new());
        let (texts, _) = bar_and_list_frame(ctx, gui, win, Vec::new());
        let at = place_of(&texts, label);
        let focused = |ctx: &egui::Context| {
            ctx.memory(egui::Memory::focused)
                .and_then(|id| ctx.read_response(id))
                .is_some_and(|response| response.rect.contains(at))
        };
        let mut tabs = 0;
        while !focused(ctx) {
            assert!(tabs < 30, "Tab never reaches {label}");
            bar_and_list_frame(ctx, gui, win, vec![key(egui::Key::Tab)]);
            tabs += 1;
        }
        bar_and_list_frame(ctx, gui, win, vec![key(egui::Key::Enter)]);
    }

    /// Through the real menu bar: the dropdown closes, the list it leaves
    /// behind takes typing, and it is open for the entry's purpose.
    #[test]
    fn a_preset_entry_opens_the_list_for_its_purpose_and_it_takes_typing() {
        for (entry, press) in PresetEntry::ALL
            .into_iter()
            .flat_map(|entry| [(entry, Press::Pointer), (entry, Press::Keyboard)])
        {
            let (mut gui, mut win) = preset_app();
            let pane = win.tabs.active_tab().active_pane;
            let ctx = egui::Context::default();

            bar_and_list_click(&ctx, &mut gui, &mut win, entry.menu());
            match press {
                Press::Pointer => bar_and_list_click(&ctx, &mut gui, &mut win, entry.label()),
                Press::Keyboard => bar_and_list_enter(&ctx, &mut gui, &mut win, entry.label()),
            }
            assert!(win.preset_picker.is_open(), "{entry:?} {press:?}");
            bar_and_list_frame(&ctx, &mut gui, &mut win, Vec::new());
            let (texts, _) = bar_and_list_frame(&ctx, &mut gui, &mut win, Vec::new());
            assert!(
                texts.iter().all(|(text, _)| text != entry.label()),
                "{press:?}: the menu closed: {texts:?}"
            );

            let mut events = vec![egui::Event::Text("dim".to_owned())];
            events.extend(crate::gui::test_support::tap(egui::Key::Enter));
            let (_, outcome) = bar_and_list_frame(&ctx, &mut gui, &mut win, events);

            let expected = match entry {
                PresetEntry::NewTab => PresetPickerOutcome::Open("dim".to_owned()),
                PresetEntry::Switch => PresetPickerOutcome::Switch {
                    pane,
                    to: PresetSelection::Named("dim".to_owned()),
                },
            };
            assert_eq!(outcome, expected, "{entry:?} {press:?}");
        }
    }

    /// Through the real menu bar: the `Enter` that opens the list of `entry`,
    /// still held, chooses nothing from it, and a fresh press then does.
    #[track_caller]
    fn assert_held_enter_only_opens(entry: PresetEntry) {
        let (mut gui, mut win) = preset_app();
        let pane = win.tabs.active_tab().active_pane;
        let ctx = egui::Context::default();

        bar_and_list_click(&ctx, &mut gui, &mut win, entry.menu());
        // Leaves the key down.
        bar_and_list_enter(&ctx, &mut gui, &mut win, entry.label());
        assert!(win.preset_picker.is_open());

        for _ in 0..3 {
            let (_, outcome) =
                bar_and_list_frame(&ctx, &mut gui, &mut win, vec![key(egui::Key::Enter)]);
            assert_eq!(outcome, PresetPickerOutcome::Idle);
            assert!(win.preset_picker.is_open());
        }

        let (_, outcome) = bar_and_list_frame(
            &ctx,
            &mut gui,
            &mut win,
            crate::gui::test_support::tap(egui::Key::Enter),
        );
        let expected = match entry {
            PresetEntry::NewTab => PresetPickerOutcome::Open("dim".to_owned()),
            // The pane has no preset, so the first one is highlighted.
            PresetEntry::Switch => PresetPickerOutcome::Switch {
                pane,
                to: PresetSelection::Named("dim".to_owned()),
            },
        };
        assert_eq!(outcome, expected);
    }

    // One test for each entry, so that each is seen to fail by itself.

    #[test]
    fn the_enter_that_opens_the_new_tab_preset_list_chooses_nothing_while_held() {
        assert_held_enter_only_opens(PresetEntry::NewTab);
    }

    #[test]
    fn the_enter_that_opens_the_switch_preset_list_chooses_nothing_while_held() {
        assert_held_enter_only_opens(PresetEntry::Switch);
    }
}

#[cfg(test)]
mod reload_config_tests {
    use freminal_common::config::Config;
    use freminal_common::keybindings::KeyAction;
    use freminal_windowing::WindowId;

    use crate::gui::FreminalGui;
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::window::PerWindowState;

    /// An app that loaded no config file at startup, and its one window.
    fn app_without_explicit_config() -> (FreminalGui, PerWindowState) {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        assert!(gui.config_layers.is_empty(), "the fixture loaded no file");
        let win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        (gui, win)
    }

    /// Draw the "Session" menu contents for one frame under `events`, and
    /// return the rect of the "Reload Config" label.
    fn session_frame(
        ctx: &egui::Context,
        gui: &mut FreminalGui,
        win: &mut PerWindowState,
        events: Vec<egui::Event>,
    ) -> Option<egui::Rect> {
        let raw_input = egui::RawInput {
            events,
            ..Default::default()
        };
        let output = ctx.run_ui(raw_input, |ui| {
            gui.show_session_menu(ui, win);
        });
        let mut found = None;
        for clipped in &output.shapes {
            find_text(&clipped.shape, "Reload Config", &mut found);
        }
        output.drop_without_applying_deltas();
        found
    }

    fn find_text(shape: &egui::epaint::Shape, wanted: &str, found: &mut Option<egui::Rect>) {
        match shape {
            egui::epaint::Shape::Text(text) if text.galley.text() == wanted => {
                *found = Some(text.visual_bounding_rect());
            }
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    find_text(inner, wanted, found);
                }
            }
            _ => {}
        }
    }

    /// Click "Reload Config" with the pointer and report whether the click
    /// queued the reload.
    fn click_reload(gui: &mut FreminalGui, win: &mut PerWindowState) -> bool {
        let ctx = egui::Context::default();
        let rect = session_frame(&ctx, gui, win, Vec::new()).expect("Reload Config is drawn");
        let pos = rect.center();
        session_frame(&ctx, gui, win, vec![egui::Event::PointerMoved(pos)]);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        session_frame(&ctx, gui, win, vec![button(true)]);
        session_frame(&ctx, gui, win, vec![button(false)]);
        win.pending_menu_actions.contains(&KeyAction::ReloadConfig)
    }

    #[test]
    fn reload_config_is_available_when_startup_loaded_a_layered_config_file() {
        let (mut gui, mut win) = app_without_explicit_config();
        gui.config_layers = vec![std::path::PathBuf::from("/tmp/freminal-layered.toml")];

        assert!(
            click_reload(&mut gui, &mut win),
            "a config loaded from the normal layers can be reloaded without --config"
        );
    }

    #[test]
    fn reload_config_is_unavailable_when_startup_loaded_no_file() {
        let (mut gui, mut win) = app_without_explicit_config();

        assert!(
            !click_reload(&mut gui, &mut win),
            "with only the defaults there is nothing to reload"
        );
    }
}
