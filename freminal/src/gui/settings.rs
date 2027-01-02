// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use super::chrome_damage::TabActivity;
use super::chrome_paint::prose::{help_text, section_heading};
use super::chrome_paint::surface::ChromeShape;
use super::chrome_paint::tab::label_tab;
use super::effective_theme::EffectiveTheme;
use super::font_manager;
use super::hover_cursor::HoverAffordance;
use super::icons::ChromeIcon;
use super::listening::Listening;
use super::osc99::Osc99Filter;
use super::settings_presets::{PresetsAccess, PresetsEditor};
use super::settings_scroll::keep_in_view;
use super::settings_theme::{self, ThemeAccess, ThemePointing};
use super::terminal::key_identity::KeyIdentityTable;
use super::theme_editor::{ThemeDraft, ThemeEditor};
use super::visual_preview::{PreviewTrigger, VisualPreview};
use egui::{self, ComboBox, DragValue, FontFamily, Panel, Slider, Ui};
use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::buffer_states::word_characters::WordCharacterSet;
use freminal_common::colors::{
    resolve_transparent_background_colors, transparent_colors_from_text, transparent_colors_to_text,
};
use freminal_common::config::{
    self, BackgroundImageMode, BreakCause, Config, ConfigError, ConfigLayerCandidates,
    CursorShapeConfig, FileTransferPassword, GutterPosition, NextStart, OtherFiles, PaneTitleBar,
    TabBarPosition, TabTitlePolicy, UnfocusedCursorStyle,
};
use freminal_common::config_reference::SettingsGroup;
pub use freminal_common::config_reference::SettingsTab;
use freminal_common::keybindings::{BindingKey, BindingMap, KeyAction, KeyCombo};
use freminal_common::term_name::{TermPlatform, validate_term_name};
use freminal_common::themes::SharedTheme;
use freminal_windowing::{KeyRecord, SideModifiers};
use std::path::PathBuf;

/// The result of showing the settings modal for one frame.
///
/// The caller uses this to decide whether to apply config changes, re-register
/// fonts, etc.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsAction {
    /// The user clicked the delete button next to a layout in the library.
    /// The contained path is the layout file to delete.
    DeleteLayout(std::path::PathBuf),
    /// No action this frame (modal still open or closed without applying).
    None,
    /// The user clicked Apply — the new config has been saved to disk and
    /// should be adopted live.
    Applied,
    /// The theme, background opacity, and/or chrome style profile should be
    /// reflected live in the running app right now.
    ///
    /// Carries a **whole-state snapshot** (`VisualPreview`), not a
    /// per-option event: the caller diffs it against whatever it last
    /// applied and only redoes the work for fields that actually changed.
    /// This single variant covers both preview (the draft changed) and
    /// revert (the modal closed without applying, so the caller re-previews
    /// the committed config) — there is no separate `Revert*` variant, which
    /// is what makes a forgotten revert for a newly-added previewable option
    /// structurally impossible. See `VisualPreview`'s doc for the design
    /// rationale and the bug this replaced.
    ///
    /// The accompanying `PreviewTrigger` is metadata
    /// about *timing*, not a second revert mechanism: it tells the caller
    /// whether this snapshot is an in-progress edit (debounce expensive
    /// fields normally) or a revert (apply expensive fields immediately and
    /// discard any pending debounce stash).
    Preview(VisualPreview, PreviewTrigger),
    /// The user clicked "Test Notification" in the Notifications tab — route
    /// a sample notification through the current draft `[notifications]`
    /// config so the user can verify routing without running a command.
    TestNotification,
    /// The user clicked "Test Paste" in the Security tab — open the confirm
    /// dialog with sample content using the current draft `[paste_guard]`
    /// config so the user can preview the guard without pasting for real.
    TestPaste,
}

/// Result of scanning a frame's egui events for a key-binding press.
#[derive(Debug, Clone, Copy)]
enum KeyCapture {
    /// User pressed Escape — cancel recording.
    Cancelled,
    /// A valid binding combo was captured.
    Combo(KeyCombo),
}

/// Pending close request state for the unsaved-changes guard.
///
/// When the user tries to close the settings modal while `is_dirty()` is true,
/// the close is deferred and a confirmation prompt is shown asking whether to
/// save, discard, or cancel.  The variant records how the close was requested
/// so the guard can answer correctly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingClose {
    /// No close pending.
    None,
    /// Close was requested — show the confirm prompt until the user chooses.
    Asking,
}

/// State machine for the press-to-record keybinding editor.
#[derive(Debug, Clone)]
enum KeyRecordingState {
    /// Not recording — normal grid display.
    Idle,
    /// Waiting for the user to press a key combination.
    Recording {
        /// The action whose binding is being changed.
        action: KeyAction,
    },
    /// A combo was captured and may conflict with another action.
    /// Show a confirmation dialog with conflict info.
    Confirming {
        /// The action whose binding is being changed.
        action: KeyAction,
        /// The captured combo.
        combo: KeyCombo,
        /// The other actions that will lose the combo.
        conflicts: Vec<KeyAction>,
    },
}

/// A single selectable entry in the font-family picker.
///
/// `label` is display-only (may carry a "(default — bundled)" / "(system)"
/// annotation); `value` is what gets persisted into `font.family`
/// (`None` = use the bundled default).
#[derive(Debug, Clone, PartialEq, Eq)]
struct FontFamilyEntry {
    /// Text shown in the dropdown (annotated; never persisted).
    label: String,
    /// Persisted `font.family` value for this entry (`None` = bundled default).
    value: Option<String>,
}

/// The display label for the bundled default entry (no system-duplicate
/// annotation).
fn default_font_label() -> String {
    format!("{} (default — bundled)", font_manager::BUNDLED_FONT_FAMILY)
}

/// Build the ordered list of font-family picker entries from the installed
/// monospace families.
///
/// The first entry is always the bundled default (`value = None`), annotated
/// `"<family> (default — bundled)"`. It is followed by every installed
/// monospace family in the order given. If an installed family is the same font
/// as the bundled default (matched via the font manager's whitespace-stripped
/// comparison), its label is annotated `"<family> (system)"` to distinguish it
/// from the bundled default — but its persisted `value` is the real family name
/// (`Some(name)`), so selecting it uses the system copy via the normal
/// user-font path. The annotation is display-only.
fn font_family_entries(monospace_families: &[String]) -> Vec<FontFamilyEntry> {
    let mut entries = Vec::with_capacity(monospace_families.len() + 1);

    // Bundled default first.
    entries.push(FontFamilyEntry {
        label: default_font_label(),
        value: None,
    });

    for name in monospace_families {
        let label = if font_manager::family_matches_bundled(name) {
            format!("{name} (system)")
        } else {
            name.clone()
        };
        entries.push(FontFamilyEntry {
            label,
            value: Some(name.clone()),
        });
    }

    entries
}

/// A line about the next start that was put on the status line.
#[derive(Debug)]
struct Notice {
    /// What the status line was given.
    message: String,
    /// The draft it was said about, as [`SettingsModal::is_dirty`] sees it.
    draft: String,
}

/// What the last save had to say about the next start.
#[derive(Debug)]
enum SaveNotice {
    None,
    /// It was refused. The other files are held to load until one goes
    /// through.
    Refused(Notice),
    /// It went through over files that do not load.
    SavedBroken(Notice),
}

impl SaveNotice {
    const fn notice(&self) -> Option<&Notice> {
        match self {
            Self::None => None,
            Self::Refused(notice) | Self::SavedBroken(notice) => Some(notice),
        }
    }
}

/// The status line for a save that `refusal` stopped.
fn refusal_message(refusal: &ConfigError) -> String {
    let ConfigError::BreaksNextStart {
        path,
        cause,
        problem,
    } = refusal
    else {
        return format!("Not saved: {refusal}");
    };
    let path = path.display();
    let why = match cause {
        BreakCause::Dependency => format!(
            "{path} uses something this change renames or removes ({problem}). Correct that \
             file or undo the change, then apply again."
        ),
        BreakCause::CustomThemesReplaced { theme } => format!(
            "{path} has its own [custom_themes], which replaces yours whole, so the theme \
             \"{theme}\" would be missing. Add it there or choose another theme."
        ),
        BreakCause::EditedSinceRead => format!(
            "The config files were edited since freminal read them, and saving would undo \
             that ({path}: {problem}). Use Reload Config, or restart freminal if that fails. \
             Either discards the changes made here."
        ),
        BreakCause::DoesNotLoad => {
            format!("{path} does not load ({problem}). Correct it, then apply again.")
        }
    };
    format!("Not saved: freminal would not start next time. {why}")
}

/// The status line for a save over files that `broken` had already broken.
fn already_broken_message(broken: &ConfigError) -> String {
    format!("Saved, but freminal will not start next time: {broken}")
}

/// What decides whether the active tab is in the visible part of the strip,
/// apart from the user's own scrolling.
#[derive(Debug, Clone, Copy)]
struct StripView {
    tab: SettingsTab,
    /// The width the strip has, in points.
    room: f32,
    /// Where the tab is, from the strip's beginning.
    at: egui::Rangef,
}

impl StripView {
    /// Whether `other` is this view, give or take the rounding of positions
    /// in a strip that is being scrolled.
    fn is_like(self, other: Self) -> bool {
        let same = |a: f32, b: f32| (a - b).abs() < 1.0;
        self.tab == other.tab
            && same(self.room, other.room)
            && same(self.at.min, other.at.min)
            && same(self.at.max, other.at.max)
    }
}

/// Persistent state for the settings modal.
// Several independent UI flags (window-open, per-tab "pending action" one-shots
// like test-notification / test-paste, recording state). Each is a distinct,
// unrelated boolean; collapsing them into a state machine would obscure rather
// than clarify the modal's state.
#[allow(clippy::struct_excessive_bools)]
pub struct SettingsModal {
    /// What the last save had to say about the next start.
    notice: SaveNotice,

    /// The warning of a save that closed the window, still to be shown.
    closing_warning: Option<String>,

    /// Whether the modal window is currently visible.
    pub is_open: bool,

    /// Working copy of the configuration being edited. Independent of the live
    /// config until the user clicks Apply.
    draft: Config,

    /// Which tab is active.
    active_tab: SettingsTab,
    /// How the strip was when the active tab was last scrolled into view.
    tab_in_view: Option<StripView>,

    /// Error or status message to display (e.g. save failure).
    status_message: Option<String>,

    /// Path override for saving (from `--config` CLI flag). `None` means use
    /// the platform default.
    config_path: Option<PathBuf>,

    /// The files a start without `--config` chooses its layers from, one of
    /// which is the file saved to; empty with `--config`.
    layer_candidates: ConfigLayerCandidates,

    /// The config the session is running or last saved, to tell a save that
    /// would break the other config files from files that are broken already.
    committed: Config,

    /// Cached log directory display string, computed once when the modal is
    /// opened rather than on every UI frame (avoids repeated filesystem calls).
    log_dir_display: String,

    /// When `Some`, the settings modal is in read-only mode: all controls are
    /// visible for browsing but Apply and Reset to Defaults are disabled.  The
    /// string is displayed as a banner explaining why editing is disabled.
    read_only_reason: Option<String>,

    /// The [`VisualPreview`] matching the currently committed config —
    /// re-baselined by [`Self::open()`], [`Self::sync_from_config()`], and
    /// [`Self::commit_draft()`]. Closing the modal without applying returns
    /// `SettingsAction::Preview(self.committed_preview.clone(), PreviewTrigger::Revert)`,
    /// i.e. "preview the committed config again" — this is the entire
    /// revert mechanism; see [`VisualPreview`]'s doc for why there is no
    /// separate per-option revert.
    committed_preview: VisualPreview,

    /// Sorted list of monospaced font family names available on the system.
    /// Populated once when the modal is opened via [`Self::open()`].
    monospace_families: Vec<String>,

    /// State for the press-to-record keybinding editor.
    key_recording: KeyRecordingState,

    /// The key records of the frame about to be drawn, kept only while a
    /// shortcut is being recorded. A copy or cut event names no key, so the
    /// recorder reads it from these.
    pending_key_records: Vec<KeyRecord>,

    /// Snapshot of discovered layout files for the Startup tab.
    ///
    /// Updated by the caller before opening or each frame via
    /// `set_discovered_layouts`.
    pub discovered_layouts: Vec<freminal_common::layout::LayoutSummary>,

    /// Set by `show_startup_tab` when the user clicks a delete button next to
    /// a layout.  Consumed by `show_standalone` which returns it as
    /// `SettingsAction::DeleteLayout`.
    pending_delete_layout: Option<std::path::PathBuf>,

    /// Serialized TOML of the draft at the moment the modal was opened or the
    /// last successful Apply.  Used by `is_dirty()` to detect unsaved edits
    /// without requiring `PartialEq` on every sub-config struct.
    ///
    /// Serialization is cheap enough to perform on open/apply and only
    /// required once per close attempt.
    baseline_toml: String,

    /// Pending close request from Cancel or OS close.  When
    /// `Asking`, the settings UI renders a confirmation prompt instead of
    /// actually closing.  Cleared by Save / Discard / keep-open decisions.
    pending_close: PendingClose,

    /// Set by `show_notifications_tab` when the user clicks "Test
    /// Notification".  Consumed by `show_standalone` which returns it
    /// as `SettingsAction::TestNotification` so the app can route a sample
    /// notification through the draft `[notifications]` config.
    pending_test_notification: bool,

    /// The text box behind `[notifications] osc99_filters`: one rule per
    /// line, exactly as typed. Kept apart from the draft's `Vec<String>`
    /// because that form drops blank lines, which would make it impossible
    /// to start a new line. [`Self::show_osc99_filters_editor`] re-derives it
    /// whenever the draft rules stop matching it (open, reload, reset).
    osc99_filters_text: String,

    /// Why each rule in `osc99_filters_text` that cannot be compiled is
    /// invalid, ready to display. Refreshed alongside the text.
    osc99_filters_errors: Vec<String>,

    /// The text box behind `[ui] transparent_background_colors`: the entries
    /// separated by spaces, exactly as typed. Kept apart from the draft's
    /// `Vec<String>` so that spaces typed between entries survive.
    /// [`Self::show_transparent_background_colors`] re-derives it whenever
    /// the draft list differs from [`Self::transparent_colors_source`] (open,
    /// reload, reset).
    transparent_colors_text: String,

    /// The draft list that `transparent_colors_text` was last derived from or
    /// typed into. A draft that still equals it has not changed under the
    /// box, so the text is left alone even when the text form would not
    /// round-trip (an entry that holds spaces, or an empty one).
    transparent_colors_source: Vec<String>,

    /// Why each part of the draft's transparent colour list is not used,
    /// ready to display. Refreshed alongside the text.
    transparent_colors_issues: Vec<String>,

    /// The text box behind `[security] kitty_file_transfer_password`, exactly
    /// as typed (an empty box means no password). Kept apart from the draft's
    /// `Option` because an empty box and an unset password are the same
    /// value, and the box must be able to hold the empty string while the
    /// user retypes. [`Self::show_file_transfer_password_field`] re-derives it
    /// whenever the draft stops matching it (open, reload, reset). Never
    /// logged.
    file_transfer_password_text: String,

    /// The text boxes behind `[selection] word_characters` and
    /// `word_characters_forward`, exactly as typed. The draft holds the
    /// normalised sets (repeats and control characters dropped), which would
    /// rewrite the text under the cursor while it is edited.
    /// [`Self::show_word_characters_fields`] re-derives each box whenever the
    /// draft stops matching it (open, reload, reset).
    word_characters_text: String,
    word_characters_forward_text: String,

    /// The sets the two boxes above were last synchronised with: the draft's
    /// value when the box was last filled from it, or what the box's own edit
    /// last produced. A draft that differs from its entry changed under the
    /// box. `None` until the first frame fills the box. Comparing sets is
    /// cheap; normalising the text is done only for an edit.
    word_characters_synced: Option<WordCharacterSet>,
    word_characters_forward_synced: Option<WordCharacterSet>,

    /// How many distinct characters the last edit of each box had beyond what
    /// a set keeps (0 when none); drives the note under the box.
    word_characters_dropped: usize,
    word_characters_forward_dropped: usize,

    /// Set by `show_security_tab` when the user clicks "Test Paste".  Consumed
    /// by `show_standalone` which returns it as
    /// `SettingsAction::TestPaste` so the app can open the confirm dialog with
    /// sample content using the draft `[paste_guard]` config.
    pending_test_paste: bool,

    /// The state of the Presets tab. It edits `draft.presets`, and is made to
    /// forget its boxes whenever the draft is replaced.
    presets_editor: PresetsEditor,

    /// The theme pointed at on the Theme tab. It is previewed in place of the
    /// drafted one, and is never saved or committed.
    theme_pointing: ThemePointing,

    /// The state of the custom theme editor on the Theme tab. It edits the
    /// draft, and is made to forget its boxes whenever that is replaced.
    theme_editor: ThemeEditor,
}

impl SettingsModal {
    /// Create a new (closed) settings modal.
    #[must_use]
    pub fn new(config_path: Option<PathBuf>) -> Self {
        Self {
            is_open: false,
            draft: Config::default(),
            active_tab: SettingsTab::Font,
            tab_in_view: None,
            status_message: None,
            config_path,
            layer_candidates: ConfigLayerCandidates::default(),
            committed: Config::default(),
            notice: SaveNotice::None,
            closing_warning: None,
            log_dir_display: String::new(),
            read_only_reason: None,
            committed_preview: VisualPreview::from_config(&Config::default()),
            monospace_families: Vec::new(),
            key_recording: KeyRecordingState::Idle,
            pending_key_records: Vec::new(),
            discovered_layouts: Vec::new(),
            pending_delete_layout: None,
            baseline_toml: String::new(),
            pending_close: PendingClose::None,
            pending_test_notification: false,
            osc99_filters_text: String::new(),
            osc99_filters_errors: Vec::new(),
            transparent_colors_text: String::new(),
            transparent_colors_source: Vec::new(),
            transparent_colors_issues: Vec::new(),
            file_transfer_password_text: String::new(),
            word_characters_text: String::new(),
            word_characters_forward_text: String::new(),
            word_characters_synced: None,
            word_characters_forward_synced: None,
            word_characters_dropped: 0,
            word_characters_forward_dropped: 0,
            pending_test_paste: false,
            presets_editor: PresetsEditor::new(),
            theme_pointing: ThemePointing::default(),
            theme_editor: ThemeEditor::new(),
        }
    }

    /// The files the next start chooses its config layers from, so that a
    /// save they would not load with is refused.
    #[must_use]
    pub(super) fn with_layer_candidates(mut self, candidates: ConfigLayerCandidates) -> Self {
        self.layer_candidates = candidates;
        self
    }

    #[cfg(test)]
    pub(super) const fn layer_candidates(&self) -> &ConfigLayerCandidates {
        &self.layer_candidates
    }

    /// Replace the draft with `live_config` so that a subsequent `open()`
    /// (or the currently-open modal) reflects on-disk state.
    ///
    /// Used by the "Reload Config" menu action to keep the
    /// settings draft in sync with a live config reloaded from `config.toml`.
    /// Preserves the currently-selected tab and other transient UI state.
    pub(super) fn sync_from_config(&mut self, live_config: &Config) {
        self.draft = live_config.clone();
        self.forget_notice();
        // The reload replaced what was previewed.
        self.theme_pointing.withdraw();
        self.committed_preview = VisualPreview::from_config(live_config);
        self.committed = live_config.clone();
        self.baseline_toml = Self::serialize_for_baseline(live_config);
        self.pending_close = PendingClose::None;
        self.forget_word_character_boxes();
        self.presets_editor.forget(&mut self.status_message);
        self.theme_editor.forget(&mut self.status_message);
    }

    /// Forget what the last save had to say, and take it off the status line.
    fn forget_notice(&mut self) {
        if let Some(notice) = self.notice.notice()
            && self.status_message.as_ref() == Some(&notice.message)
        {
            self.status_message = None;
        }
        self.notice = SaveNotice::None;
    }

    /// What a save said was about that draft, and goes once the draft is
    /// another. After a refusal the other files are still held to load.
    fn update_notice_status(&mut self) {
        if let Some(notice) = self.notice.notice()
            && self.status_message.as_ref() == Some(&notice.message)
            && Self::serialize_for_baseline(&self.draft) != notice.draft
        {
            self.status_message = None;
        }
    }

    /// The warning of the save that closed the window, to be shown where it
    /// can still be read. It is given once.
    pub(super) const fn take_closing_warning(&mut self) -> Option<String> {
        self.closing_warning.take()
    }

    /// Make the word-character boxes show the draft again on the next frame,
    /// whatever they held.
    fn forget_word_character_boxes(&mut self) {
        self.word_characters_synced = None;
        self.word_characters_forward_synced = None;
        self.word_characters_dropped = 0;
        self.word_characters_forward_dropped = 0;
    }

    /// Serialize a config to the canonical TOML form used as the dirty-check
    /// baseline.  Delegates to `freminal_common::config::serialize_config_for_diff`
    /// so all callers share the same canonical form.  Returns an empty string
    /// on serialization failure, which causes `is_dirty()` to conservatively
    /// report dirty and trigger the confirmation prompt — preferable to
    /// silently dropping edits.
    fn serialize_for_baseline(config: &Config) -> String {
        config::serialize_config_for_diff(config)
    }

    /// Returns `true` if the draft differs from the baseline captured at the
    /// last open/apply.  Used by the unsaved-changes guard on close.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        // A name that is refused is not in the draft, but closing loses it.
        self.presets_editor.has_unresolved(&self.draft.presets)
            || self.theme_editor.has_unresolved(&self.draft.custom_themes)
            || Self::serialize_for_baseline(&self.draft) != self.baseline_toml
    }

    /// Returns `true` if the modal is open with edits that would be lost by
    /// closing without saving.
    ///
    /// Read-only sessions never have "unsaved" edits from the user's
    /// perspective (Apply is disabled), so they never report unsaved
    /// changes here. Used by the owning-window close guard to
    /// decide whether closing the terminal window that opened Settings
    /// should surface a confirmation prompt.
    #[must_use]
    pub fn has_unsaved_changes(&self) -> bool {
        self.is_open && self.read_only_reason.is_none() && self.is_dirty()
    }

    /// The [`VisualPreview`] matching the currently committed config.
    ///
    /// Used when a Settings session ends through a path that never renders
    /// another Settings frame (the OS close button, or the owning window's
    /// Discard), so the GUI can still revert every live preview to it.
    #[must_use]
    pub(super) const fn committed_preview(&self) -> &VisualPreview {
        &self.committed_preview
    }

    /// Whether the next key press is being recorded as a shortcut. A recording
    /// left running on its tab takes no keys while another tab is shown.
    #[must_use]
    pub const fn is_recording_shortcut(&self) -> bool {
        matches!(self.active_tab, SettingsTab::Keybindings)
            && matches!(self.key_recording, KeyRecordingState::Recording { .. })
    }

    /// Keep `record` for the recorder, if a shortcut is being recorded.
    pub(super) fn note_key_record(&mut self, record: KeyRecord) {
        if self.is_recording_shortcut() {
            self.pending_key_records.push(record);
        }
    }

    /// How many key records are waiting for the recorder.
    #[cfg(test)]
    pub(super) const fn waiting_key_records(&self) -> usize {
        self.pending_key_records.len()
    }

    /// Start recording a shortcut for `action`, as its row's button does.
    #[cfg(test)]
    pub(super) fn start_recording(&mut self, action: KeyAction) {
        self.active_tab = SettingsTab::Keybindings;
        self.key_recording = KeyRecordingState::Recording { action };
    }

    /// Open the modal on a writable file, with an edit nobody has applied.
    #[cfg(test)]
    pub(super) fn open_with_unsaved_edit(&mut self, live_config: &Config) {
        self.open(live_config, Vec::new());
        self.read_only_reason = None;
        self.draft.ui.background_opacity =
            (self.draft.ui.background_opacity - 0.25).clamp(0.0, 1.0);
    }

    /// Request to close the modal, consulting the dirty state.
    ///
    /// Returns `true` if the modal may close immediately (no pending edits),
    /// `false` if the caller should keep the window open so the user can
    /// resolve the confirm prompt.  Callers include the Cancel
    /// button and the egui window X — i.e. the modal closing *itself*.
    ///
    /// The owning terminal window's close path does not use
    /// this method: it uses [`has_unsaved_changes`](Self::has_unsaved_changes)
    /// plus the shared close-guard dialog instead, so the
    /// prompt renders on the terminal window being closed rather than
    /// relying on the settings window's own next frame.
    ///
    /// When read-only, close is always allowed (Apply is disabled, so there
    /// can be no unsaved edits from the user's perspective).
    pub fn request_close(&mut self) -> bool {
        if !self.is_open {
            return true;
        }
        if self.read_only_reason.is_some() || !self.is_dirty() {
            self.is_open = false;
            self.pending_close = PendingClose::None;
            return true;
        }
        self.pending_close = PendingClose::Asking;
        false
    }

    /// Render the unsaved-changes confirmation prompt, if one is pending.
    ///
    /// Returns `Some(action)` when the user chose Save (triggers apply) or
    /// Discard (closes the modal).  Returns `None` for Cancel / still
    /// deciding / no prompt pending.
    fn show_confirm_close_prompt(&mut self, ctx: &egui::Context) -> SettingsAction {
        if self.pending_close != PendingClose::Asking {
            return SettingsAction::None;
        }
        let mut action = SettingsAction::None;
        egui::Window::new("Unsaved changes")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label("You have unsaved changes in Settings.");
                ui.add_space(6.0);
                ui.label("Save before closing?");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        action = self.try_apply();
                        self.pending_close = PendingClose::None;
                    }
                    if ui.button("Discard").clicked() {
                        self.is_open = false;
                        self.pending_close = PendingClose::None;
                    }
                    if ui.button("Cancel").clicked() {
                        self.pending_close = PendingClose::None;
                    }
                });
            });
        action
    }

    /// Open the modal, cloning the live config into the draft for editing.
    ///
    /// `monospace_families` is the sorted, deduplicated list of the family names
    /// the font picker offers, as decided by `FontManager::enumerate_monospace_families`.
    pub fn open(&mut self, live_config: &Config, monospace_families: Vec<String>) {
        self.draft = live_config.clone();
        self.active_tab = SettingsTab::Font;
        self.tab_in_view = None;
        self.status_message = None;
        self.notice = SaveNotice::None;
        self.monospace_families = monospace_families;
        self.committed_preview = VisualPreview::from_config(live_config);
        self.committed = live_config.clone();
        self.log_dir_display = config::log_dir().map_or_else(
            || "(unable to determine log directory)".to_string(),
            |p| p.display().to_string(),
        );

        // Determine read-only status:
        //   Layer 1: managed_by field set → HM-specific message
        //   Layer 2: config file not writable → generic message
        self.read_only_reason = if let Some(manager) = &live_config.managed_by {
            Some(format!(
                "Configuration is managed by {manager}. \
                 Edit your {manager} configuration to change settings."
            ))
        } else if !config::config_is_writable(self.config_path.as_deref()) {
            Some("Configuration file is read-only.".to_string())
        } else {
            None
        };

        self.key_recording = KeyRecordingState::Idle;
        self.baseline_toml = Self::serialize_for_baseline(live_config);
        self.pending_close = PendingClose::None;
        self.forget_word_character_boxes();
        self.presets_editor.forget(&mut self.status_message);
        self.theme_editor.forget(&mut self.status_message);
        // A click held back for a later frame must not outlive its session.
        self.clear_pending_clicks();
        self.theme_pointing = ThemePointing::default();
        self.is_open = true;
    }

    /// Open the modal with a specific tab preselected.
    ///
    /// Wraps [`Self::open`] and overrides the default `SettingsTab::Font`
    /// starting tab.  Used by the Help menu's "Keybindings..." item to jump
    /// directly to the Keybindings tab.
    pub fn open_to_tab(
        &mut self,
        live_config: &Config,
        monospace_families: Vec<String>,
        tab: SettingsTab,
    ) {
        self.open(live_config, monospace_families);
        self.active_tab = tab;
    }

    /// Set the active tab on an already-open modal.
    ///
    /// Used by the Help menu's "Keybindings..." item when the settings
    /// window is already open — we switch tabs instead of re-opening.
    pub const fn set_active_tab(&mut self, tab: SettingsTab) {
        self.active_tab = tab;
    }

    /// Render the settings UI, filling the whole egui context: Settings is its
    /// own OS window. Returns the action the caller should take.
    ///
    /// When `SettingsAction::Applied` is returned, the caller should:
    ///   1. Replace its live config with `self.applied_config()`.
    ///   2. Hot-reload any settings that can change at runtime.
    pub fn show_standalone(&mut self, ctx: &egui::Context) -> SettingsAction {
        if !self.is_open {
            return SettingsAction::None;
        }

        let mut action = SettingsAction::None;

        let preview_before = self.visual_preview();

        let mut root_ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::unique("settings_root"),
            egui::UiBuilder::default(),
        );

        // Bottom bar must be laid out first (Panel reserves space from the root).
        let is_read_only = self.read_only_reason.is_some();
        Panel::bottom("settings_bottom_bar").show(&mut root_ui, |ui| {
            ui.add_space(4.0);
            if let Some(msg) = &self.status_message {
                let warn = ui.visuals().warn_fg_color;
                ui.colored_label(warn, msg);
            }
            self.show_action_buttons(ui, is_read_only, &mut action);
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(&mut root_ui, |ui| {
            ui.heading("Settings");
            ui.add_space(4.0);

            // --- Read-only banner ---
            if let Some(reason) = self.read_only_reason.clone() {
                Self::show_warning_banner(ui, &reason);
            }

            // --- Tab bar ---
            self.show_tab_bar(ui);

            // --- Tab content ---
            // Both axes so horizontally-overflowing content (long labels,
            // wide swatches) is reachable. Scrollbars only appear when
            // content actually overflows to avoid visual noise.
            egui::ScrollArea::both()
                .auto_shrink([false; 2])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                    if is_read_only {
                        ui.disable();
                    }
                    self.draw_active_tab(ui);
                });
        });

        // Render the unsaved-changes prompt on top of the settings UI.
        // If it returns Applied (Save button), adopt it so the revert/preview
        // fallthrough below doesn't misread the closed state as a cancel.
        let prompt_action = self.show_confirm_close_prompt(ctx);
        if prompt_action == SettingsAction::Applied {
            action = prompt_action;
        }

        self.theme_editor
            .update_status(&self.draft.custom_themes, &mut self.status_message);
        self.update_notice_status();
        // Records belong to this frame's events. The Keybindings tab takes
        // them; on any other tab they are dropped here.
        self.pending_key_records.clear();

        if self.active_tab != SettingsTab::Theme {
            self.theme_pointing.leave(ctx.input(|input| input.time));
        }

        let result = self.resolve_frame_action(action, &preview_before);
        if self.has_pending_click() {
            // A click was held back so this frame's edit could be previewed
            // first; schedule the frame that delivers it.
            ctx.request_repaint();
        }
        result
    }

    /// The theme pointed at that is previewed.
    #[cfg(test)]
    pub(super) fn theme_pointed(&self) -> Option<&str> {
        self.theme_pointing.theme()
    }

    /// Whether a theme pointed at is still to be previewed.
    #[cfg(test)]
    pub(super) const fn theme_pointed_is_waiting(&self) -> bool {
        self.theme_pointing.is_waiting()
    }

    /// Whether a click handled during the last frame is still waiting to be
    /// delivered as its own [`SettingsAction`].
    const fn has_pending_click(&self) -> bool {
        self.pending_delete_layout.is_some()
            || self.pending_test_notification
            || self.pending_test_paste
    }

    /// Forget every click that is still waiting to be delivered.
    fn clear_pending_clicks(&mut self) {
        self.pending_delete_layout = None;
        self.pending_test_notification = false;
        self.pending_test_paste = false;
    }

    /// What to preview: the draft, with the theme pointed at standing in for
    /// the drafted one.
    fn visual_preview(&self) -> VisualPreview {
        let draft = VisualPreview::from_config(&self.draft);
        // Looked up in the draft each time, so that an edited colour of the
        // pointed theme is previewed.
        let pointed = self
            .theme_pointing
            .theme()
            .and_then(|name| self.draft.custom_themes.resolve(name));
        match pointed {
            Some(palette) => draft.with_pointed_theme(palette),
            None => draft,
        }
    }

    /// Decide the single [`SettingsAction`] a settings frame returns.
    ///
    /// `preview_before` is [`Self::visual_preview`] sampled before the
    /// frame was drawn. A frame returns exactly one action, and the next
    /// frame samples a new `preview_before` from the already-edited draft,
    /// so an edit that is not reported this frame is never previewed. When a
    /// Delete Layout, Test Notification or Test Paste click lands in the
    /// same frame as a previewable edit, the edit is therefore returned first
    /// and the click stays pending: it is delivered by the following frame,
    /// where the draft no longer differs from `preview_before`.
    ///
    /// `SettingsAction::Applied` always wins: it commits the draft, and a
    /// frame that loses it would leave the saved settings out of the running
    /// app. A click that shared the frame stays pending and is delivered by
    /// the next frame when the session is still open (the Apply button; the
    /// applied draft is what the click then acts on). When the Apply also
    /// closed the session (the OK button) no further frame runs, so the click
    /// is dropped explicitly rather than left for the next `open()` to clear.
    fn resolve_frame_action(
        &mut self,
        action: SettingsAction,
        preview_before: &VisualPreview,
    ) -> SettingsAction {
        if action == SettingsAction::Applied {
            // Applying replaced what was previewed.
            self.theme_pointing.withdraw();
            if !self.is_open {
                self.clear_pending_clicks();
            }
            return action;
        }

        let preview_after = self.visual_preview();
        let edit_to_preview = (preview_after != *preview_before).then_some(preview_after);

        if edit_to_preview.is_none() || !self.has_pending_click() {
            if let Some(path) = self.pending_delete_layout.take() {
                return SettingsAction::DeleteLayout(path);
            }

            if std::mem::take(&mut self.pending_test_notification) {
                return SettingsAction::TestNotification;
            }

            if std::mem::take(&mut self.pending_test_paste) {
                return SettingsAction::TestPaste;
            }
        }

        // Closing without applying must ALWAYS re-preview the committed
        // config, even when the draft (`preview_before`) already matches it
        // byte-for-byte. `VisualPreview` only covers state compared via the
        // draft; it does not see the debounced font/background-image/shader
        // holders in `FreminalGui`, which can have already pushed a value to
        // the renderer that the draft no longer reflects (e.g. a shader path
        // typed, settled, then retyped back to the committed value before a
        // *second* debounce settles). Gating this dispatch on
        // `committed_preview != preview_before` used to skip it entirely in
        // that case, leaving the stale pushed value live with no way to
        // revert it. The revert is safe
        // and cheap to always emit: `apply_visual_preview` diffs against
        // `self.applied_preview` and the debounce holders' own baselines, so
        // every field that already matches is a no-op.
        //
        // A click held back behind this frame's edit cannot be delivered as
        // well: a frame returns one action, and the session is over, so it is
        // dropped here rather than left for the next `open()` to clear
        // unnoticed. The revert wins because the discarded draft's previews
        // are live; the click only acted on that draft (a sample
        // notification, a sample paste dialog, a layout the user can delete
        // again), so losing it leaves nothing behind.
        if !self.is_open {
            self.clear_pending_clicks();
            return SettingsAction::Preview(self.committed_preview.clone(), PreviewTrigger::Revert);
        }

        if let Some(preview_after) = edit_to_preview {
            return SettingsAction::Preview(preview_after, PreviewTrigger::Edit);
        }

        action
    }

    /// Returns a reference to the draft config. Only meaningful after
    /// `SettingsAction::Applied` is returned.
    #[must_use]
    pub const fn applied_config(&self) -> &Config {
        &self.draft
    }

    /// Returns the draft `[notifications]` config so the app can route a
    /// "Test Notification" through exactly the settings the user is currently
    /// editing (including unsaved changes).
    #[must_use]
    pub(super) const fn draft_notifications(&self) -> &config::NotificationsConfig {
        &self.draft.notifications
    }

    /// The active theme of the draft (unsaved) config, so the settings window
    /// can style its own chrome with the theme the user is currently
    /// previewing instead of the committed config's theme. Without this the
    /// settings window keeps showing the old theme until Apply.
    #[must_use]
    pub(super) fn draft_active_theme(&self, os_color_scheme: ColorScheme) -> SharedTheme {
        EffectiveTheme::resolve(&self.draft, os_color_scheme).palette
    }

    /// The draft `[paste_guard]` config, so the "Test Paste" button can preview
    /// the confirm dialog using the settings the user is currently editing
    /// (including unsaved changes).
    #[must_use]
    pub(super) const fn draft_paste_guard(&self) -> &config::PasteGuardConfig {
        &self.draft.paste_guard
    }

    /// Whether the controls that remove what the user made act. They do not
    /// while the prompt about unsaved changes is up.
    const fn listening(&self) -> Listening {
        match self.pending_close {
            PendingClose::None => Listening::Choosing,
            PendingClose::Asking => Listening::Held,
        }
    }

    // -------------------------------------------------------------------------
    //  Tab dispatch
    // -------------------------------------------------------------------------

    /// Dispatch rendering to the currently active tab.
    fn draw_active_tab(&mut self, ui: &mut Ui) {
        match self.active_tab {
            SettingsTab::Font => self.show_font_tab(ui),
            SettingsTab::Cursor => self.show_cursor_tab(ui),
            SettingsTab::Theme => {
                let access = if self.read_only_reason.is_some() {
                    ThemeAccess::ReadOnly
                } else if self.pending_close == PendingClose::Asking {
                    ThemeAccess::BehindPrompt
                } else {
                    ThemeAccess::Editable
                };
                let shape = ChromeShape::of(self.draft.chrome.profile);
                let mut draft = ThemeDraft {
                    custom_themes: &mut self.draft.custom_themes,
                    theme: &mut self.draft.theme,
                    presets: &mut self.draft.presets,
                };
                settings_theme::show(
                    ui,
                    &mut draft,
                    &mut self.theme_editor,
                    &mut self.theme_pointing,
                    shape,
                    access,
                );
            }
            SettingsTab::Shell => self.show_shell_tab(ui),
            SettingsTab::Presets => {
                let access = if self.read_only_reason.is_some() {
                    PresetsAccess::ReadOnly
                } else if self.pending_close == PendingClose::Asking {
                    PresetsAccess::BehindPrompt
                } else {
                    PresetsAccess::Editable
                };
                let bindings = self.draft.build_binding_map().unwrap_or_default();
                self.presets_editor.show(
                    ui,
                    &mut self.draft.presets,
                    &self.draft.custom_themes,
                    ChromeShape::of(self.draft.chrome.profile),
                    access,
                    &bindings,
                );
                self.presets_editor
                    .update_status(&self.draft.presets, &mut self.status_message);
            }
            SettingsTab::Scrollback => self.show_scrollback_tab(ui),
            SettingsTab::Logging => self.show_logging_tab(ui),
            SettingsTab::Ui => self.show_ui_tab(ui),
            SettingsTab::Tabs => self.show_tabs_tab(ui),
            SettingsTab::ShellIntegration => self.show_shell_integration_tab(ui),
            SettingsTab::Bell => self.show_bell_tab(ui),
            SettingsTab::Notifications => self.show_notifications_tab(ui),
            SettingsTab::Security => self.show_security_tab(ui),
            SettingsTab::Keybindings => self.show_keybindings_tab(ui),
            SettingsTab::Startup => self.show_startup_tab(ui),
        }
    }

    // -------------------------------------------------------------------------
    //  Tab implementations
    // -------------------------------------------------------------------------

    /// Render the horizontally-scrolling tab selector bar.
    fn show_tab_bar(&mut self, ui: &mut Ui) {
        let shape = ChromeShape::of(self.draft.chrome.profile);
        let room = ui.available_width();
        // Use a non-floating (solid) scrollbar style scoped to this
        // ScrollArea so the horizontal scrollbar gets its own strip below
        // the tab buttons instead of floating over them and expanding on
        // hover to cover nearly the full nav-area height. Also shrink the
        // bar width since a tab bar is a small UI element.
        ui.scope(|ui| {
            let scroll = &mut ui.style_mut().spacing.scroll;
            scroll.floating = false;
            scroll.bar_width = 6.0;
            scroll.bar_inner_margin = 2.0;
            scroll.bar_outer_margin = 0.0;

            egui::ScrollArea::horizontal()
                .id_salt("settings_tab_bar")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for tab in SettingsTab::ALL {
                            let activity = if tab == self.active_tab {
                                TabActivity::Active
                            } else {
                                TabActivity::Background
                            };
                            let pill = keep_in_view(label_tab(ui, shape, activity, tab.label()));
                            if pill.clicked() {
                                self.active_tab = tab;
                            }
                            // Settings can open on a tab, and a button can go
                            // to one, that is outside the visible part. A
                            // smaller window or wider tabs put it there too.
                            if activity == TabActivity::Active {
                                let view = StripView {
                                    tab,
                                    room,
                                    at: egui::Rangef::new(
                                        pill.rect.left() - ui.min_rect().left(),
                                        pill.rect.right() - ui.min_rect().left(),
                                    ),
                                };
                                if !self.tab_in_view.is_some_and(|last| last.is_like(view)) {
                                    pill.scroll_to_me(None);
                                    self.tab_in_view = Some(view);
                                }
                            }
                        }
                    });
                });
        });
        ui.separator();
    }

    fn show_font_tab(&mut self, ui: &mut Ui) {
        // --- Font Family dropdown ---
        ui.label("Font Family:");

        // Build the labelled entries once so the same logic drives the
        // dropdown text and the selectable items (and is unit-testable).
        let entries = font_family_entries(&self.monospace_families);

        // The label shown in the closed combo box: match the currently-selected
        // persisted value against the entry list.
        let selected_label = entries
            .iter()
            .find(|e| e.value.as_deref() == self.draft.font.family.as_deref())
            .map_or_else(
                || {
                    // The persisted family is not in the installed list (e.g.
                    // a font that was uninstalled). Show it verbatim.
                    self.draft
                        .font
                        .family
                        .clone()
                        .unwrap_or_else(default_font_label)
                },
                |e| e.label.clone(),
            );

        ComboBox::from_id_salt("font_family")
            .selected_text(selected_label)
            .width(300.0)
            .show_ui(ui, |ui| {
                for (idx, entry) in entries.iter().enumerate() {
                    // Separate the bundled default from the installed list.
                    if idx == 1 {
                        ui.separator();
                    }
                    ui.selectable_value(
                        &mut self.draft.font.family,
                        entry.value.clone(),
                        entry.label.as_str(),
                    )
                    .clickable();
                }
            })
            .response
            .clickable();
        ui.add_space(8.0);

        // --- Font Size slider ---
        ui.label("Font Size:");
        ui.add(Slider::new(&mut self.draft.font.size, 4.0..=96.0).step_by(0.5))
            .draggable();
        ui.add_space(8.0);

        // --- Line Height slider ---
        ui.label("Line Height:");
        ui.add(Slider::new(&mut self.draft.font.line_height, 1.0..=2.0).step_by(0.01))
            .draggable();
        help_text(
            ui,
            "Vertical spacing between rows (multiplier of the font's ascent + descent).",
        );
        ui.add_space(8.0);

        // --- Ligatures toggle ---
        ui.checkbox(&mut self.draft.font.ligatures, "Enable Ligatures")
            .clickable();
        help_text(ui, "Render multi-character ligatures (e.g. =>, !=, ->).");
        ui.add_space(8.0);

        // --- Font Preview ---
        ui.separator();
        ui.label("Preview:");
        let preview_text = "The quick brown fox 0O1lI| {}[]() => !=";

        // `Monospace` is the drafted family here, once the edit settles,
        // because the Settings window's chrome fonts follow it.
        let preview_font = FontFamily::Monospace;

        let preview_fill = ui.visuals().extreme_bg_color;
        let preview_corner = ui.visuals().menu_corner_radius;
        egui::Frame::NONE
            .fill(preview_fill)
            .corner_radius(preview_corner)
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(preview_text)
                        .family(preview_font)
                        .size(self.draft.font.size),
                );
            });
    }

    fn show_cursor_tab(&mut self, ui: &mut Ui) {
        ui.label("Cursor Shape:");
        let current_label = cursor_shape_label(&self.draft.cursor.shape);
        ComboBox::from_id_salt("cursor_shape")
            .selected_text(current_label)
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut self.draft.cursor.shape,
                    CursorShapeConfig::Block,
                    "Block",
                )
                .clickable();
                ui.selectable_value(
                    &mut self.draft.cursor.shape,
                    CursorShapeConfig::Underline,
                    "Underline",
                )
                .clickable();
                ui.selectable_value(&mut self.draft.cursor.shape, CursorShapeConfig::Bar, "Bar")
                    .clickable();
            })
            .response
            .clickable();
        ui.add_space(8.0);

        ui.checkbox(&mut self.draft.cursor.blink, "Cursor Blink")
            .clickable();
        ui.add_space(8.0);

        ui.checkbox(&mut self.draft.cursor.trail, "Cursor Trail")
            .clickable();
        ui.add_space(4.0);

        ui.add_enabled_ui(self.draft.cursor.trail, |ui| {
            ui.horizontal(|ui| {
                ui.label("Trail Duration (ms):");
                ui.add(egui::Slider::new(
                    &mut self.draft.cursor.trail_duration_ms,
                    10..=500,
                ))
                .draggable();
            });
        });
        ui.add_space(8.0);

        ui.label("Unfocused cursor:");
        ComboBox::from_id_salt("cursor_unfocused_style")
            .selected_text(unfocused_cursor_style_label(
                self.draft.cursor.unfocused_style,
            ))
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut self.draft.cursor.unfocused_style,
                    UnfocusedCursorStyle::Hollow,
                    "Hollow",
                )
                .clickable();
                ui.selectable_value(
                    &mut self.draft.cursor.unfocused_style,
                    UnfocusedCursorStyle::Unchanged,
                    "Unchanged",
                )
                .clickable();
                ui.selectable_value(
                    &mut self.draft.cursor.unfocused_style,
                    UnfocusedCursorStyle::Hidden,
                    "Hidden",
                )
                .clickable();
            })
            .response
            .on_hover_text(
                "How the cursor is drawn in inactive split panes and unfocused windows. \
                 Hollow draws a steady outline block, Unchanged keeps the application's \
                 cursor shape (steady), and Hidden draws no cursor.",
            )
            .clickable();
    }

    fn show_shell_tab(&mut self, ui: &mut Ui) {
        ui.label("Shell Path:");
        let mut shell_text = self.draft.shell.path.clone().unwrap_or_default();
        let response = ui.text_edit_singleline(&mut shell_text);
        if response.changed() {
            self.draft.shell.path = if shell_text.is_empty() {
                None
            } else {
                Some(shell_text)
            };
        }
        help_text(ui, "Leave empty to use the system default shell.");
        ui.add_space(8.0);

        ui.label("TERM:");
        let mut term_text = self.draft.shell.term.clone().unwrap_or_default();
        let response = ui.text_edit_singleline(&mut term_text);
        if response.changed() {
            self.draft.shell.term = if term_text.is_empty() {
                None
            } else {
                Some(term_text)
            };
        }
        let platform_default = TermPlatform::current().default_term();
        help_text(
            ui,
            format!(
                "Leave empty to use the default ({platform_default}). Applies to new panes only; \
             a layout or pane `env` TERM overrides it."
            ),
        );
        if let Some(term) = self.draft.shell.term.as_deref()
            && let Err(err) = validate_term_name(term)
        {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("Invalid TERM ({err}); the default will be used."),
            );
        }
        ui.add_space(8.0);
        help_text(ui, "Changes apply to newly opened panes.");
    }

    fn show_scrollback_tab(&mut self, ui: &mut Ui) {
        ui.label("Scrollback Limit:");
        ui.add(DragValue::new(&mut self.draft.scrollback.limit).range(1..=100_000));
        ui.add_space(8.0);
        help_text(ui, "Changes take effect on next session.");
    }

    fn show_logging_tab(&mut self, ui: &mut Ui) {
        help_text(ui, "File logging is always enabled.");
        ui.add_space(4.0);

        // Show the log directory path (read-only). The value was cached when
        // the modal was opened to avoid repeated filesystem calls per frame.
        ui.horizontal(|ui| {
            ui.label("Log directory:");
            ui.monospace(&self.log_dir_display);
        });
        ui.add_space(8.0);

        // Log level dropdown.
        ui.label("File Log Level:");
        let current_level = self
            .draft
            .logging
            .level
            .clone()
            .unwrap_or_else(|| "debug".to_string());
        let mut selected = current_level;
        ComboBox::from_id_salt("log_level")
            .selected_text(selected.as_str())
            .show_ui(ui, |ui| {
                for level in &["trace", "debug", "info", "warn", "error"] {
                    ui.selectable_value(&mut selected, (*level).to_string(), *level)
                        .clickable();
                }
            })
            .response
            .clickable();
        // Persist choice into the draft config.
        self.draft.logging.level = if selected == "debug" {
            None // default — omit from TOML
        } else {
            Some(selected)
        };

        ui.add_space(8.0);
        help_text(ui, "Log level changes take effect on next launch.");
    }

    /// Render the read-only / warning banner shown at the top of the settings
    /// UI when editing is disabled.
    ///
    /// The fill is a translucent tint of the palette warning color and the text
    /// is the warning color, so the banner follows the active theme + profile
    /// (no hard-coded amber).
    fn show_warning_banner(ui: &mut Ui, reason: &str) {
        let warn = ui.visuals().warn_fg_color;
        let fill = egui::Color32::from_rgba_unmultiplied(warn.r(), warn.g(), warn.b(), 32);
        let corner = ui.visuals().menu_corner_radius;
        egui::Frame::NONE
            .fill(fill)
            .corner_radius(corner)
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.colored_label(warn, reason);
            });
        ui.add_space(4.0);
    }

    /// Render the chrome style-profile picker (Modern / Retro).
    ///
    /// Writes directly into `draft.chrome.profile`, so it is persisted on
    /// Apply like any other draft field. The top-level before/after
    /// `VisualPreview` diff in `show_standalone` notices the change
    /// and returns `SettingsAction::Preview` for a live restyle -- this
    /// picker does not need its own change-detection copy or one-shot signal.
    fn show_style_profile_picker(&mut self, ui: &mut Ui) {
        use freminal_common::gui_theme::StyleProfile;

        ui.label("Chrome Style:");
        ComboBox::from_id_salt("chrome_style_profile")
            .selected_text(match self.draft.chrome.profile {
                StyleProfile::Modern => "Modern",
                StyleProfile::Retro => "Retro",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut self.draft.chrome.profile,
                    StyleProfile::Modern,
                    "Modern",
                )
                .clickable();
                ui.selectable_value(&mut self.draft.chrome.profile, StyleProfile::Retro, "Retro")
                    .clickable();
            })
            .response
            .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "Modern: rounded corners, soft borders, roomier spacing, sans-serif text. \
             Retro: square corners, crisp borders, denser spacing, text in the terminal font.",
        );
    }

    fn show_ui_tab(&mut self, ui: &mut Ui) {
        ui.checkbox(&mut self.draft.ui.hide_menu_bar, "Hide Menu Bar")
            .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "When enabled, the menu bar at the top of the window is hidden.",
        );
        ui.add_space(4.0);
        help_text(ui, "Can also be set via the --hide-menu-bar CLI flag.");

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        self.show_style_profile_picker(ui);

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        ui.label("Background Opacity:");
        ui.add(Slider::new(&mut self.draft.ui.background_opacity, 0.0..=1.0).step_by(0.05))
            .draggable();
        ui.add_space(4.0);
        help_text(
            ui,
            "Only affects backgrounds. Text and content remain fully opaque.",
        );
        help_text(ui, "On X11, requires a running compositor (e.g. picom).");

        self.show_transparent_background_colors(ui);

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        ui.checkbox(
            &mut self.draft.ui.auto_detect_urls,
            "Auto-detect URLs in terminal output",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "Makes plain URLs (http, https, file, ftp, mailto) clickable even when \
             programs do not emit OSC 8 hyperlinks.",
        );

        self.show_ui_selection(ui);
        self.show_ui_background_image(ui);
        self.show_ui_shader(ui);
    }

    /// Render the `[ui] transparent_background_colors` field: one text box
    /// with one entry per line, and the entries that are not used listed
    /// beneath it.
    fn show_transparent_background_colors(&mut self, ui: &mut Ui) {
        self.sync_transparent_colors_text();

        ui.add_space(8.0);
        ui.label("Transparent background colours:");
        let response = ui.add(
            egui::TextEdit::multiline(&mut self.transparent_colors_text)
                .desired_width(f32::INFINITY)
                .desired_rows(4)
                .font(egui::TextStyle::Monospace)
                .hint_text("red@0.5\n#00ff00@0.3"),
        );
        if response.changed() {
            self.apply_transparent_colors_text();
        }

        let error_color = ui.visuals().error_fg_color;
        for issue in &self.transparent_colors_issues {
            ui.colored_label(error_color, issue);
        }

        ui.add_space(4.0);
        help_text(
            ui,
            "Up to 7 colours, one per line, each as color@opacity \
             (the @opacity is optional and then follows the background \
             opacity). A cell with exactly one of these backgrounds is drawn \
             with that opacity, which only shows while the background \
             opacity is below 1.0. Programs can change each slot at run \
             time. Invalid entries are ignored, and a colour listed again \
             replaces the earlier entry's opacity.",
        );
    }

    /// Show the draft's list in the text box when the draft changed under it
    /// (Settings opened, config reloaded, defaults restored).
    ///
    /// The draft is compared with the list the text came from, not with the
    /// text split again, so a list the text form cannot hold (an entry with
    /// a newline, or a blank one) is not rewritten until the user edits the
    /// box.
    fn sync_transparent_colors_text(&mut self) {
        if self.draft.ui.transparent_background_colors != self.transparent_colors_source {
            self.transparent_colors_source = self.draft.ui.transparent_background_colors.clone();
            self.transparent_colors_text =
                transparent_colors_to_text(&self.transparent_colors_source);
            self.refresh_transparent_colors_issues();
        }
    }

    /// The user edited the text box: the draft's list becomes what it says.
    fn apply_transparent_colors_text(&mut self) {
        self.draft.ui.transparent_background_colors =
            transparent_colors_from_text(&self.transparent_colors_text);
        self.transparent_colors_source = self.draft.ui.transparent_background_colors.clone();
        self.refresh_transparent_colors_issues();
    }

    /// Recompute the messages about the draft's list: the entries that are
    /// not used, and the entries the text box cannot show faithfully.
    fn refresh_transparent_colors_issues(&mut self) {
        let entries = &self.draft.ui.transparent_background_colors;
        let mut issues: Vec<String> = resolve_transparent_background_colors(entries)
            .issues
            .iter()
            .map(ToString::to_string)
            .collect();
        issues.extend(
            entries
                .iter()
                .filter(|entry| entry.trim().is_empty() || entry.contains(['\n', '\r']))
                .map(|entry| {
                    format!(
                        "entry {entry:?} is blank or spans lines, and this box holds one \
                         entry per line: editing the box drops or splits it"
                    )
                }),
        );
        self.transparent_colors_issues = issues;
    }

    /// PRIMARY selection controls for the UI tab.
    fn show_ui_selection(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        ui.checkbox(
            &mut self.draft.selection.primary_on_select,
            "Copy selection to the PRIMARY selection",
        )
        .clickable();
        ui.add_space(2.0);
        help_text(
            ui,
            "When enabled, finishing a text selection also publishes it as the \
             X11/Wayland PRIMARY selection. Has no effect on macOS or Windows.",
        );

        ui.add_space(8.0);

        ui.checkbox(
            &mut self.draft.selection.middle_click_paste,
            "Middle-click pastes the PRIMARY selection",
        )
        .clickable();
        ui.add_space(2.0);
        help_text(
            ui,
            "When enabled, a middle-click pastes the X11/Wayland PRIMARY \
             selection. Has no effect on macOS or Windows.",
        );

        ui.add_space(8.0);
        self.show_word_characters_fields(ui);
    }

    /// Render the two `[selection]` word-character boxes.
    fn show_word_characters_fields(&mut self, ui: &mut Ui) {
        // The draft changed under a text box (Settings opened, config
        // reloaded, defaults restored): show the draft's characters. The
        // check compares sets, so a box holding a repeat (or more characters
        // than a set keeps) is not rewritten while it is typed in, and nothing
        // is normalised unless the text was edited.
        if self.word_characters_synced.as_ref() != Some(&self.draft.selection.word_characters) {
            self.word_characters_text = self.draft.selection.word_characters.as_str().to_owned();
            self.word_characters_synced = Some(self.draft.selection.word_characters.clone());
        }
        if self.word_characters_forward_synced.as_ref()
            != Some(&self.draft.selection.word_characters_forward)
        {
            self.word_characters_forward_text = self
                .draft
                .selection
                .word_characters_forward
                .as_str()
                .to_owned();
            self.word_characters_forward_synced =
                Some(self.draft.selection.word_characters_forward.clone());
        }

        ui.horizontal(|ui| {
            ui.label("Double-click word characters:");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.word_characters_text).desired_width(200.0),
            );
            if response.changed() {
                let (set, dropped) = WordCharacterSet::new_counting(&self.word_characters_text);
                self.word_characters_dropped = dropped;
                self.word_characters_synced = Some(set.clone());
                self.draft.selection.word_characters = set;
            }
        });
        ui.add_space(2.0);
        help_text(
            ui,
            "Letters and numbers always count as part of a word; so do these \
             characters. A \":\" followed by \"//\" stays in the word.",
        );
        Self::show_over_cap_note(ui, self.word_characters_dropped);

        ui.add_space(8.0);

        ui.horizontal(|ui| {
            ui.label("Word characters to the right of the click:");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.word_characters_forward_text)
                    .desired_width(200.0),
            );
            if response.changed() {
                let (set, dropped) =
                    WordCharacterSet::new_counting(&self.word_characters_forward_text);
                self.word_characters_forward_dropped = dropped;
                self.word_characters_forward_synced = Some(set.clone());
                self.draft.selection.word_characters_forward = set;
            }
        });
        ui.add_space(2.0);
        help_text(
            ui,
            "Used instead of the characters above for the part of the word to \
             the right of the clicked character and on the lines below. Leave \
             empty to use the same characters both ways.",
        );
        Self::show_over_cap_note(ui, self.word_characters_forward_dropped);
    }

    /// The note under a word-character box whose text held more distinct
    /// characters than a set keeps; nothing when none were dropped.
    fn show_over_cap_note(ui: &mut Ui, dropped: usize) {
        if dropped > 0 {
            help_text(
                ui,
                format!(
                    "Only the first {} distinct characters are used.",
                    WordCharacterSet::MAX_CHARACTERS
                ),
            );
        }
    }

    /// Background image controls for the UI tab.
    fn show_ui_background_image(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        ui.label("Background Image:");
        let mut bg_image_text = self
            .draft
            .ui
            .background_image
            .as_ref()
            .map_or_else(String::new, |p| p.display().to_string());
        let bg_response = ui.text_edit_singleline(&mut bg_image_text);
        if bg_response.changed() {
            self.draft.ui.background_image = if bg_image_text.is_empty() {
                None
            } else {
                Some(PathBuf::from(bg_image_text))
            };
        }
        ui.add_space(4.0);
        help_text(
            ui,
            "Path to a background image (PNG, JPEG, WebP). Leave empty to disable.",
        );

        ui.add_space(8.0);

        ui.label("Background Image Mode:");
        let current_mode = self.draft.ui.background_image_mode;
        ComboBox::from_id_salt("bg_image_mode")
            .selected_text(match current_mode {
                BackgroundImageMode::Fill => "Fill",
                BackgroundImageMode::Fit => "Fit",
                BackgroundImageMode::Cover => "Cover",
                BackgroundImageMode::Tile => "Tile",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut self.draft.ui.background_image_mode,
                    BackgroundImageMode::Fill,
                    "Fill (stretch, ignore aspect ratio)",
                )
                .clickable();
                ui.selectable_value(
                    &mut self.draft.ui.background_image_mode,
                    BackgroundImageMode::Fit,
                    "Fit (letterbox, preserve aspect ratio)",
                )
                .clickable();
                ui.selectable_value(
                    &mut self.draft.ui.background_image_mode,
                    BackgroundImageMode::Cover,
                    "Cover (crop, preserve aspect ratio)",
                )
                .clickable();
                ui.selectable_value(
                    &mut self.draft.ui.background_image_mode,
                    BackgroundImageMode::Tile,
                    "Tile (repeat in both dimensions)",
                )
                .clickable();
            })
            .response
            .clickable();

        ui.add_space(8.0);

        ui.label("Background Image Opacity:");
        ui.add(Slider::new(&mut self.draft.ui.background_image_opacity, 0.0..=1.0).step_by(0.05))
            .draggable();
        ui.add_space(4.0);
        help_text(ui, "Controls the opacity of the background image overlay.");
    }

    /// Custom shader controls for the UI tab.
    fn show_ui_shader(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        ui.label("Custom Shader:");
        let mut shader_text = self
            .draft
            .shader
            .path
            .as_ref()
            .map_or_else(String::new, |p| p.display().to_string());
        let shader_response = ui.text_edit_singleline(&mut shader_text);
        if shader_response.changed() {
            self.draft.shader.path = if shader_text.is_empty() {
                None
            } else {
                Some(PathBuf::from(shader_text))
            };
        }
        ui.add_space(4.0);
        help_text(
            ui,
            "Path to a GLSL fragment shader for post-processing. Leave empty to disable.",
        );
        help_text(
            ui,
            "Uniforms: sampler2D u_terminal, vec2 u_resolution, float u_time.",
        );

        ui.add_space(8.0);

        ui.checkbox(&mut self.draft.shader.hot_reload, "Hot Reload Shader")
            .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "Automatically recompile the shader when the file changes on disk.",
        );
    }

    /// Replace the draft with a default config, as the "Reset to Defaults"
    /// button does.
    ///
    /// The style-profile picker reads `draft.chrome.profile` directly (no
    /// separate copy to re-sync), so a reset is picked up by the picker and
    /// by the top-level `VisualPreview` diff exactly like any other field.
    fn reset_draft_to_defaults(&mut self) {
        self.draft = Config::default();
        self.forget_word_character_boxes();
        self.presets_editor.forget(&mut self.status_message);
        self.theme_editor.forget(&mut self.status_message);
        self.status_message = Some("Reset to defaults (not saved yet)".to_string());
    }

    /// The dialog's action row: `[Reset to Defaults] ... [Cancel] [Apply] [OK]`.
    ///
    /// Shared by the standalone window and the inline modal, which previously
    /// carried byte-identical copies of it.
    ///
    /// Right-to-left layout, so the buttons added first sit furthest right --
    /// the conventional order, with the dismissing commit at the end. When the
    /// config is read-only the three committing buttons are disabled and say
    /// so with the cursor rather than inviting a click that cannot work.
    ///
    /// Writes through `action` only when a button is actually clicked, so an
    /// action a caller already resolved this frame is left intact.
    fn show_action_buttons(
        &mut self,
        ui: &mut Ui,
        is_read_only: bool,
        action: &mut SettingsAction,
    ) {
        // An id of its own: the status line above comes and goes, and a button
        // whose id moved with it would lose the keyboard focus.
        let row = egui::UiBuilder::new().scope_id(egui::Id::unique("settings_action_buttons"));
        ui.scope_builder(row, |ui| self.show_action_row(ui, is_read_only, action));
    }

    fn show_action_row(&mut self, ui: &mut Ui, is_read_only: bool, action: &mut SettingsAction) {
        ui.horizontal(|ui| {
            let reset_btn = egui::Button::new("Reset to Defaults");
            let reset = ui
                .add_enabled(!is_read_only, reset_btn)
                .clickable_when(!is_read_only);
            if self.listening().clicked(&reset) {
                self.reset_draft_to_defaults();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ok_btn = egui::Button::new("OK");
                if ui
                    .add_enabled(!is_read_only, ok_btn)
                    .clickable_when(!is_read_only)
                    .clicked()
                {
                    *action = self.try_apply();
                }
                // Apply commits without dismissing, so a change can be judged
                // against a live terminal and then adjusted again without
                // reopening the dialog.
                let apply_btn = egui::Button::new("Apply");
                if ui
                    .add_enabled(!is_read_only, apply_btn)
                    .clickable_when(!is_read_only)
                    .clicked()
                {
                    *action = self.apply_without_dismissing();
                }
                if ui.button("Cancel").clicked() {
                    // Route through the dirty-state guard so unsaved edits
                    // surface a confirmation prompt.
                    self.request_close();
                }
            });
        });
    }

    /// Tab-title policy controls: how a tab combines the user's custom name
    /// with the title the shell sets via OSC 0/2, plus the separator and a
    /// live preview.
    ///
    /// Split out of [`Self::show_tabs_tab`], which covers three unrelated
    /// groups (tab-bar visibility, tab titles, pane focus) and had outgrown
    /// the 100-line limit.
    fn show_tab_title_policy(&mut self, ui: &mut Ui) {
        ui.label("Tab Title Policy:");
        ui.add_space(2.0);
        help_text(
            ui,
            "How a tab combines a custom name (your rename) with the title the \
             shell sets via OSC 0/2.",
        );
        ui.add_space(4.0);

        let policy_label = tab_title_policy_label(self.draft.tab_title.policy);
        ComboBox::from_id_salt("tab_title_policy")
            .selected_text(policy_label)
            .show_ui(ui, |ui| {
                for policy in [
                    TabTitlePolicy::Prefix,
                    TabTitlePolicy::Suffix,
                    TabTitlePolicy::CustomWins,
                    TabTitlePolicy::OscWins,
                ] {
                    ui.selectable_value(
                        &mut self.draft.tab_title.policy,
                        policy,
                        tab_title_policy_label(policy),
                    )
                    .clickable();
                }
            })
            .response
            .clickable();

        // The separator only applies to the combining policies.
        let separator_relevant = matches!(
            self.draft.tab_title.policy,
            TabTitlePolicy::Prefix | TabTitlePolicy::Suffix
        );
        if separator_relevant {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Separator:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft.tab_title.separator)
                        .desired_width(80.0),
                );
            });
        }

        // Live preview of how a renamed tab whose shell set a cwd-style
        // title would render under the current policy.
        ui.add_space(8.0);
        let preview = tab_title_preview(
            "my-rename",
            "~/projects",
            self.draft.tab_title.policy,
            &self.draft.tab_title.separator,
        );
        help_text(ui, format!("Preview:  {preview}"));
    }

    fn show_tabs_tab(&mut self, ui: &mut Ui) {
        ui.checkbox(
            &mut self.draft.tabs.show_single_tab,
            "Show Tab Bar With Single Tab",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "When disabled, the tab bar only appears with multiple tabs.",
        );

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        ui.label("Tab Bar Position:");
        let current_label = tab_bar_position_label(self.draft.tabs.position);
        ComboBox::from_id_salt("tab_bar_position")
            .selected_text(current_label)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.draft.tabs.position, TabBarPosition::Top, "Top")
                    .clickable();
                ui.selectable_value(
                    &mut self.draft.tabs.position,
                    TabBarPosition::Bottom,
                    "Bottom",
                )
                .clickable();
            })
            .response
            .clickable();

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        self.show_tab_title_policy(ui);

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        ui.label("Pane Focus:");
        ui.add_space(4.0);
        ui.checkbox(
            &mut self.draft.tabs.focus_follows_mouse,
            "Focus follows mouse",
        )
        .clickable();
        ui.add_space(2.0);
        help_text(
            ui,
            "When enabled, mousing into a split pane gives it keyboard focus \
             without a click. When disabled, panes are focused only by \
             clicking. Tab switching is always click-to-focus.",
        );

        ui.add_space(8.0);

        ui.label("Pane title bar:");
        ComboBox::from_id_salt("pane_title_bar")
            .selected_text(pane_title_bar_label(self.draft.tabs.pane_title_bar))
            .show_ui(ui, |ui| {
                for value in [PaneTitleBar::Never, PaneTitleBar::Split] {
                    ui.selectable_value(
                        &mut self.draft.tabs.pane_title_bar,
                        value,
                        pane_title_bar_label(value),
                    )
                    .clickable();
                }
            })
            .response
            .clickable();
        ui.add_space(2.0);
        help_text(
            ui,
            "A bar showing each pane's title, or the name of its folder without \
             one. It takes one row from each pane. \"When split\" shows it only \
             while a tab shows more than one pane, so not for a lone or zoomed \
             pane.",
        );

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        self.show_broadcast_input_section(ui);
    }

    /// Render the "Broadcast Input" section of the Tabs settings tab:
    /// the read-only shortcut display with a jump-to-keybindings
    /// button, and the confirm-before-enabling toggle.
    fn show_broadcast_input_section(&mut self, ui: &mut Ui) {
        ui.label("Broadcast Input:");
        ui.add_space(2.0);
        help_text(
            ui,
            "When enabled for a tab, keystrokes are sent to every pane in the \
             tab at once. Toggle it per-tab with the keybinding below.",
        );
        ui.add_space(4.0);

        let effective_map = self.draft.build_binding_map().unwrap_or_default();
        let binding_text = shortcut_text(&effective_map, KeyAction::ToggleBroadcastInput);
        ui.horizontal(|ui| {
            ui.label("Shortcut:");
            ui.monospace(&binding_text);
            if ui.button("Change…").clicked() {
                self.active_tab = SettingsTab::Keybindings;
            }
        });

        ui.add_space(4.0);
        ui.checkbox(
            &mut self.draft.tabs.confirm_broadcast,
            "Confirm before enabling broadcast",
        )
        .clickable();
        ui.add_space(2.0);
        help_text(
            ui,
            "When on, the first time you enable broadcast in a tab a dialog \
             asks you to confirm. Disabling broadcast never prompts.",
        );
    }

    // Renders both the Shell Integration section and the Command Blocks
    // section in one tab (a deliberate bundling). The two sections
    // share enough thematic context that splitting them obscures intent.
    #[allow(clippy::too_many_lines)]
    fn show_shell_integration_tab(&mut self, ui: &mut Ui) {
        // ── Shell Integration section ────────────────────────────────────────
        section_heading(ui, SettingsGroup::ShellIntegration.label());
        ui.add_space(4.0);
        help_text(
            ui,
            "OSC 133 (FinalTerm/FTCS) shell integration lets Freminal detect \
             where each shell command starts, ends, and what its exit code was. \
             This powers command-block navigation, exit-status gutters, and \
             desktop notifications.",
        );
        ui.add_space(8.0);

        ui.checkbox(
            &mut self.draft.shell_integration.set_term_program,
            "Set TERM_PROGRAM=freminal",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "Sets TERM_PROGRAM and TERM_PROGRAM_VERSION in the PTY environment \
             so shell scripts can detect Freminal.  Also enables spawn-time \
             auto-loading of the bundled shell-integration scripts for bash, \
             zsh, and fish — no manual sourcing required.",
        );
        ui.add_space(8.0);

        // The sudo wrapper ships with the injected shell-integration scripts, which
        // only load when the TERM_PROGRAM option above is on.
        let integration_on = self.draft.shell_integration.set_term_program;
        ui.add_enabled(
            integration_on,
            egui::Checkbox::new(
                &mut self.draft.shell_integration.sudo_preserve_terminfo,
                "Keep TERMINFO under sudo",
            ),
        )
        .on_disabled_hover_text(
            "Needs \"Set TERM_PROGRAM=freminal\": the sudo wrapper is part of the \
             shell-integration scripts, which only load when that option is on.",
        )
        .clickable_when(integration_on);
        ui.add_space(4.0);
        help_text(
            ui,
            "Wraps sudo in the bundled bash, zsh, and fish integrations as \
             `sudo --preserve-env=TERMINFO`, so programs run under sudo still \
             find Freminal's terminfo entry (sudo -e is unchanged).  On by \
             default.  If a sudoers policy forbids preserving the environment, \
             sudo refuses the command: turn this off.  Applies to newly opened \
             panes.",
        );
        ui.add_space(8.0);

        // Not gated on `set_term_program`: it acts on command-end markers the
        // shell emits whether or not freminal injected the scripts.
        ui.checkbox(
            &mut self
                .draft
                .shell_integration
                .reset_input_modes_on_command_end,
            "Reset input modes when a command ends",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "When a command finishes, turn off the input-reporting modes a \
             crashed or killed program can leave on (mouse tracking, focus \
             reporting, kitty keyboard flags, modifyOtherKeys, in-band resize, \
             application escape key), so they do not print garbage at the \
             prompt.  Bracketed paste and the cursor and keypad modes are left \
             alone.  On by default.  Applies to open panes immediately.",
        );
        ui.add_space(8.0);

        // Read at click time, so it does not depend on `set_term_program`.
        ui.checkbox(
            &mut self.draft.shell_integration.click_to_move_cursor,
            "Click to move the cursor at a prompt",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "Clicking in a shell prompt's input line moves the shell's cursor \
             there, for prompts whose shell asks for it through OSC 133 (the \
             `cl=` option, or kitty's `click_events=` that fish 4.1+ sends).  \
             Takes a plain left click with no modifier keys while mouse \
             reporting is off.  On by default.  Applies immediately.",
        );

        ui.add_space(16.0);
        ui.separator();
        ui.add_space(8.0);

        // ── Command Blocks section ───────────────────────────────────────────
        section_heading(ui, SettingsGroup::CommandBlocks.label());
        ui.add_space(4.0);
        help_text(
            ui,
            "Visual treatment of OSC 133 command blocks. Requires the \
             \"Set TERM_PROGRAM=freminal\" option above to be enabled so \
             that the bundled shell-integration scripts auto-load on \
             shell spawn.",
        );
        ui.add_space(8.0);

        ui.checkbox(
            &mut self.draft.command_blocks.enabled,
            "Enable command block tracking",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "When disabled, OSC 133 markers are still parsed but no command \
             blocks are surfaced to the GUI.",
        );

        ui.add_space(12.0);

        ui.checkbox(
            &mut self.draft.command_blocks.show_duration,
            "Show command duration",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "Display the duration of long-running commands next to the gutter.",
        );

        ui.add_space(8.0);

        ui.horizontal(|ui| {
            ui.label("Duration threshold:");
            ui.add(
                egui::DragValue::new(&mut self.draft.command_blocks.duration_threshold_secs)
                    .speed(0.1)
                    .range(0.0_f32..=60.0_f32)
                    .suffix(" s"),
            );
        });
        ui.add_space(4.0);
        help_text(
            ui,
            "Minimum command duration before the duration label is shown.",
        );

        ui.add_space(12.0);

        ui.label("Status gutter:");
        let current_label = gutter_position_label(self.draft.command_blocks.gutter);
        ComboBox::from_id_salt("command_block_gutter")
            .selected_text(current_label)
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut self.draft.command_blocks.gutter,
                    GutterPosition::Left,
                    "Left",
                )
                .clickable();
                ui.selectable_value(
                    &mut self.draft.command_blocks.gutter,
                    GutterPosition::Off,
                    "Off",
                )
                .clickable();
            })
            .response
            .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "A thin colored strip on the left edge of each pane showing every \
             command's status (green = success, red = failure, yellow = \
             running). \"Off\" hides the gutter and reclaims its width for text.",
        );

        ui.add_space(16.0);
        ui.separator();
        ui.add_space(8.0);

        // ── Progress Indicator section ───────────────────────────────────────
        section_heading(ui, SettingsGroup::ProgressIndicator.label());
        ui.add_space(4.0);
        help_text(
            ui,
            "Per-pane progress bar driven by OSC 9;4 (ConEmu-style) progress \
             reports.",
        );
        ui.add_space(8.0);

        ui.checkbox(
            &mut self.draft.progress.enabled,
            "Show OSC 9;4 progress indicator",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "When disabled, OSC 9;4 progress reports are still parsed but no \
             progress bar is drawn.",
        );
    }

    fn show_bell_tab(&mut self, ui: &mut Ui) {
        ui.label("Bell Mode:");
        let current_label = bell_mode_label(self.draft.bell.mode);
        ComboBox::from_id_salt("bell_mode")
            .selected_text(current_label)
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut self.draft.bell.mode,
                    config::BellMode::Visual,
                    "Visual",
                )
                .clickable();
                ui.selectable_value(&mut self.draft.bell.mode, config::BellMode::Audio, "Audio")
                    .clickable();
                ui.selectable_value(&mut self.draft.bell.mode, config::BellMode::Both, "Both")
                    .clickable();
                ui.selectable_value(&mut self.draft.bell.mode, config::BellMode::None, "None")
                    .clickable();
            })
            .response
            .clickable();

        ui.add_space(4.0);
        help_text(
            ui,
            "Visual: briefly flash the terminal area.\n\
             None: silently ignore the bell.",
        );

        ui.add_space(12.0);

        ui.checkbox(
            &mut self.draft.bell.on_command_finished,
            "Ring bell on command completion",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "Ring the bell (using the mode above) when a command finishes \
             (OSC 133 D), even if the program emitted no bell character. \
             Requires shell integration.",
        );
    }

    fn show_notifications_tab(&mut self, ui: &mut Ui) {
        ui.checkbox(
            &mut self.draft.notifications.enabled,
            "Enable notifications",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "Master switch. When off, no toasts or desktop notifications are \
             produced, regardless of the options below.",
        );

        ui.add_space(12.0);
        section_heading(ui, SettingsGroup::NotificationSources.label());
        ui.checkbox(
            &mut self.draft.notifications.osc_9,
            "OSC 9 (iTerm2 / WezTerm text)",
        )
        .clickable();
        ui.checkbox(
            &mut self.draft.notifications.osc_777,
            "OSC 777 (urxvt notify;TITLE;BODY)",
        )
        .clickable();
        ui.checkbox(
            &mut self.draft.notifications.osc_99,
            "OSC 99 (kitty stateful notifications)",
        )
        .clickable();
        ui.checkbox(
            &mut self.draft.notifications.on_command_finished,
            "Command finished (OSC 133 D)",
        )
        .clickable();

        self.show_command_threshold_setting(ui);

        ui.add_space(12.0);
        section_heading(ui, SettingsGroup::NotificationRouting.label());
        Self::notification_routing_row(ui, "Errors", &mut self.draft.notifications.routing_error);
        Self::notification_routing_row(
            ui,
            "OSC 9 / 777 text",
            &mut self.draft.notifications.routing_osc_text,
        );
        Self::notification_routing_row(ui, "OSC 99", &mut self.draft.notifications.routing_osc99);
        Self::notification_routing_row(
            ui,
            "Command finished",
            &mut self.draft.notifications.routing_command_finished,
        );
        self.show_program_status_settings(ui);
        // After the last routing row: the editor opens its own heading, so
        // any row below it would read as a filter setting.
        self.show_osc99_filters_editor(ui);

        self.show_freminal_toast_routing_section(ui);

        ui.add_space(12.0);
        section_heading(ui, SettingsGroup::NotificationTemplate.label());
        ui.label("Command-finished notification body:");
        ui.add(
            egui::TextEdit::singleline(&mut self.draft.notifications.command_finished_template)
                .desired_width(f32::INFINITY),
        );
        ui.add_space(4.0);
        help_text(
            ui,
            "Tokens: {command}, {duration}, {exit_code}, {cwd}, {tab_name}.",
        );

        ui.add_space(8.0);
        if ui.button("Test Notification").clicked() {
            self.pending_test_notification = true;
        }
        ui.add_space(4.0);
        help_text(
            ui,
            "Dispatches a sample notification through the routing selected \
             above (uses the current, unsaved settings).",
        );

        ui.add_space(12.0);
        section_heading(ui, SettingsGroup::NotificationBell.label());
        ui.checkbox(
            &mut self.draft.bell.on_command_finished,
            "Ring bell on command completion",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "Mirrors the toggle in the Bell tab. The bell mode is configured \
             there.",
        );
    }

    /// Render the kitty file-transfer (OSC 5113) policy selector and the
    /// masked bypass-password field beneath it.
    fn show_file_transfer_setting(&mut self, ui: &mut Ui) {
        ui.label("Kitty File Transfer (OSC 5113):");
        ui.add_space(2.0);
        ComboBox::from_id_salt("security_kitty_file_transfer")
            .selected_text(kitty_file_transfer_policy_label(
                self.draft.security.kitty_file_transfer,
            ))
            .show_ui(ui, |ui| {
                for policy in [
                    config::KittyFileTransferPolicy::Off,
                    config::KittyFileTransferPolicy::Ask,
                ] {
                    ui.selectable_value(
                        &mut self.draft.security.kitty_file_transfer,
                        policy,
                        kitty_file_transfer_policy_label(policy),
                    )
                    .clickable();
                }
            })
            .response
            .on_hover_text(
                "Whether programs may copy files to or from this machine with \
                 the kitty file-transfer protocol. \"Never\" refuses every \
                 transfer without asking; \"Ask first\" asks before each \
                 transfer and performs it only if you agree. Separate from \
                 the graphics file transmission option above.",
            )
            .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "A transfer reads or writes files chosen by whatever is writing \
             to the terminal, including a remote host over ssh.",
        );

        ui.add_space(8.0);
        self.show_file_transfer_password_field(ui);
    }

    /// Render the masked `[security] kitty_file_transfer_password` field. An
    /// empty field means no password.
    fn show_file_transfer_password_field(&mut self, ui: &mut Ui) {
        // The draft changed under the text box (Settings opened, config
        // reloaded, defaults restored): show the draft's password.
        if FileTransferPassword::new(self.file_transfer_password_text.clone())
            != self.draft.security.kitty_file_transfer_password
        {
            self.file_transfer_password_text = self
                .draft
                .security
                .kitty_file_transfer_password
                .as_ref()
                .map(|password| password.expose().to_owned())
                .unwrap_or_default();
        }

        ui.horizontal(|ui| {
            ui.label("Transfer password:");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.file_transfer_password_text)
                    .password(true)
                    .desired_width(200.0),
            );
            if response.changed() {
                self.draft.security.kitty_file_transfer_password =
                    FileTransferPassword::new(self.file_transfer_password_text.clone());
            }
        });
        ui.add_space(4.0);
        help_text(
            ui,
            "Lets a transfer that supplies this password skip the prompt. \
             Works only with \"Ask first\". Leave empty for no password. It \
             is stored in plain text in config.toml.",
        );
    }

    /// Render the "OSC 99 filters" editor: a multi-line box with one
    /// `[notifications] osc99_filters` rule per line, and the rules that
    /// cannot be compiled listed beneath it.
    fn show_osc99_filters_editor(&mut self, ui: &mut Ui) {
        // The draft changed under the text box (Settings opened, config
        // reloaded, defaults restored): show the draft's rules. The comparison
        // is on normalised rules: a stored list with blank or untrimmed
        // entries equals its own text box, so it does not reset the text and
        // recompile every frame.
        if Osc99Filter::rules_from_text(&self.osc99_filters_text)
            != Osc99Filter::normalise_rules(&self.draft.notifications.osc99_filters)
        {
            self.osc99_filters_text =
                Osc99Filter::rules_to_text(&self.draft.notifications.osc99_filters);
            self.refresh_osc99_filters_errors();
        }

        ui.add_space(12.0);
        section_heading(ui, SettingsGroup::Osc99Filters.label());
        ui.label("Drop matching kitty notifications (one rule per line):");
        let response = ui.add(
            egui::TextEdit::multiline(&mut self.osc99_filters_text)
                .desired_width(f32::INFINITY)
                .desired_rows(4)
                .font(egui::TextStyle::Monospace)
                .hint_text("app:^slack$\ntype:^im\\.\ntitle:(?i)spam"),
        );
        if response.changed() {
            self.draft.notifications.osc99_filters =
                Osc99Filter::rules_from_text(&self.osc99_filters_text);
            self.refresh_osc99_filters_errors();
        }

        let error_color = ui.visuals().error_fg_color;
        for error in &self.osc99_filters_errors {
            ui.colored_label(error_color, format!("Ignored rule {error}"));
        }

        ui.add_space(4.0);
        help_text(
            ui,
            "Each rule is `all` or `location:regex` with location title, \
             body, app or type. A notification matching any rule is dropped \
             silently, with no reply. Matching is a case-sensitive regex \
             search; use (?i) for case-insensitive. Invalid rules are ignored.",
        );
    }

    /// Recompute the invalid-rule messages from the draft's rules.
    fn refresh_osc99_filters_errors(&mut self) {
        let (_, errors) = Osc99Filter::compile(&self.draft.notifications.osc99_filters);
        self.osc99_filters_errors = errors.iter().map(ToString::to_string).collect();
    }

    /// Render the "Freminal toasts" subsection: routing rows for the
    /// freminal-originated toast categories (clipboard, layout, recording,
    /// paste guard, config reload), plus the resize-overlay toggle.
    /// Extracted from [`Self::show_notifications_tab`] to keep that
    /// function under the `too_many_lines` threshold.
    fn show_freminal_toast_routing_section(&mut self, ui: &mut Ui) {
        ui.add_space(12.0);
        section_heading(ui, SettingsGroup::FreminalToasts.label());
        help_text(
            ui,
            "In-app toasts for freminal's own events. Each can be shown as a \
             toast (default) or disabled.",
        );
        ui.add_space(4.0);
        Self::freminal_toast_routing_row(
            ui,
            "Copied to clipboard",
            &mut self.draft.notifications.routing_clipboard_copy,
        );
        Self::freminal_toast_routing_row(
            ui,
            "Remote clipboard (OSC 52)",
            &mut self.draft.notifications.routing_clipboard_remote,
        );
        Self::freminal_toast_routing_row(
            ui,
            "Layout saved / loaded",
            &mut self.draft.notifications.routing_layout,
        );
        Self::freminal_toast_routing_row(
            ui,
            "Recording started / stopped",
            &mut self.draft.notifications.routing_recording,
        );
        Self::freminal_toast_routing_row(
            ui,
            "Paste blocked",
            &mut self.draft.notifications.routing_paste_blocked,
        );
        Self::freminal_toast_routing_row(
            ui,
            "Config reloaded",
            &mut self.draft.notifications.routing_config_reload,
        );
        Self::freminal_toast_routing_row(
            ui,
            "Blocked image files",
            &mut self.draft.notifications.routing_kitty_file_images,
        );
        Self::freminal_toast_routing_row(
            ui,
            "Exited pane reset",
            &mut self.draft.notifications.routing_held_pane_reset,
        );
        ui.add_space(4.0);
        ui.checkbox(
            &mut self.draft.notifications.show_resize_overlay,
            "Show resize overlay (cols×rows while resizing)",
        )
        .clickable();
    }

    /// Render one labeled routing combo box. Extracted so the routing
    /// categories share identical UI and the per-category borrow of
    /// `self.draft.notifications` stays scoped.
    fn notification_routing_row(
        ui: &mut Ui,
        label: &str,
        routing: &mut config::NotificationRouting,
    ) {
        ui.horizontal(|ui| {
            ui.label(label);
            ComboBox::from_id_salt(format!("notif_routing_{label}"))
                .selected_text(notification_routing_label(*routing))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        routing,
                        config::NotificationRouting::Toast,
                        notification_routing_label(config::NotificationRouting::Toast),
                    )
                    .clickable();
                    ui.selectable_value(
                        routing,
                        config::NotificationRouting::System,
                        notification_routing_label(config::NotificationRouting::System),
                    )
                    .clickable();
                    ui.selectable_value(
                        routing,
                        config::NotificationRouting::Both,
                        notification_routing_label(config::NotificationRouting::Both),
                    )
                    .clickable();
                    ui.selectable_value(
                        routing,
                        config::NotificationRouting::SystemWhenUnfocused,
                        notification_routing_label(
                            config::NotificationRouting::SystemWhenUnfocused,
                        ),
                    )
                    .clickable();
                    ui.selectable_value(
                        routing,
                        config::NotificationRouting::Disabled,
                        notification_routing_label(config::NotificationRouting::Disabled),
                    )
                    .clickable();
                })
                .response
                .clickable();
        });
    }

    /// Render the command-finished threshold drag value and its explanation.
    fn show_command_threshold_setting(&mut self, ui: &mut Ui) {
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.label("Command threshold:");
            ui.add(
                DragValue::new(&mut self.draft.notifications.command_finished_threshold_secs)
                    .speed(0.1)
                    .range(0.0_f32..=600.0_f32)
                    .suffix(" s"),
            );
        });
        ui.add_space(4.0);
        help_text(
            ui,
            "Minimum command duration before a command-finished notification \
             fires. Avoids spamming notifications for fast commands.",
        );
    }

    /// Render the program-status routing rows and the
    /// `[notifications] program_status_attention` combo box.
    fn show_program_status_settings(&mut self, ui: &mut Ui) {
        Self::notification_routing_row(
            ui,
            "Program blocked",
            &mut self.draft.notifications.routing_program_blocked,
        );
        Self::notification_routing_row(
            ui,
            "Program done",
            &mut self.draft.notifications.routing_program_done,
        );
        Self::notification_routing_row(
            ui,
            "Program failed",
            &mut self.draft.notifications.routing_program_error,
        );
        ui.horizontal(|ui| {
            ui.label("Window attention for programs");
            ComboBox::from_id_salt("notif_program_status_attention")
                .selected_text(program_status_urgency_label(
                    self.draft.notifications.program_status_attention,
                ))
                .show_ui(ui, |ui| {
                    for urgency in [
                        config::ProgramStatusUrgency::Blocked,
                        config::ProgramStatusUrgency::BlockedOrError,
                        config::ProgramStatusUrgency::Off,
                    ] {
                        ui.selectable_value(
                            &mut self.draft.notifications.program_status_attention,
                            urgency,
                            program_status_urgency_label(urgency),
                        )
                        .clickable();
                    }
                })
                .response
                .on_hover_text(
                    "Ask the window manager for attention (a taskbar flash or \
                     an urgent workspace marker) when a program running in \
                     the terminal reports that it is blocked (or, with \
                     \"Blocked or failed\", failed) while you are not looking \
                     at its pane and the window is unfocused or minimised. At \
                     most once every 10 seconds per pane, shared with that \
                     pane's notifications. Does not depend on \"Enable \
                     notifications\".",
                )
                .clickable();
        });
    }

    /// Render one labeled routing combo box for a freminal-derived toast
    /// category, whose only choices are an in-app toast or nothing
    /// ([`config::FreminalToastRouting`]). Mirrors
    /// [`Self::notification_routing_row`] but with the two-variant enum.
    fn freminal_toast_routing_row(
        ui: &mut Ui,
        label: &str,
        routing: &mut config::FreminalToastRouting,
    ) {
        ui.horizontal(|ui| {
            ui.label(label);
            ComboBox::from_id_salt(format!("freminal_toast_routing_{label}"))
                .selected_text(freminal_toast_routing_label(*routing))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        routing,
                        config::FreminalToastRouting::Toast,
                        freminal_toast_routing_label(config::FreminalToastRouting::Toast),
                    )
                    .clickable();
                    ui.selectable_value(
                        routing,
                        config::FreminalToastRouting::Disabled,
                        freminal_toast_routing_label(config::FreminalToastRouting::Disabled),
                    )
                    .clickable();
                })
                .response
                .clickable();
        });
    }

    /// The `[security] allow_kitty_file_transfer` combo box and its warning.
    fn show_kitty_file_transmission_setting(&mut self, ui: &mut Ui) {
        ui.label("Kitty Image Files (t=f, t=t, t=s):");
        ui.add_space(2.0);
        ComboBox::from_id_salt("security_kitty_file_transmission")
            .selected_text(kitty_file_transmission_label(
                self.draft.security.allow_kitty_file_transfer,
            ))
            .show_ui(ui, |ui| {
                for policy in [
                    config::KittyFileTransmissionPolicy::Allow,
                    config::KittyFileTransmissionPolicy::Ask,
                    config::KittyFileTransmissionPolicy::Deny,
                ] {
                    ui.selectable_value(
                        &mut self.draft.security.allow_kitty_file_transfer,
                        policy,
                        kitty_file_transmission_label(policy),
                    )
                    .clickable();
                }
            })
            .response
            .on_hover_text(
                "Whether programs may make the terminal read image files and \
                 shared memory objects through the kitty graphics protocol. \
                 \"Allow\" reads them without asking; \"Ask\" asks before \
                 reading one; \"Deny\" refuses every one. Images sent directly are never affected.",
            )
            .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "With \"Allow\", anything writing to the terminal, including a \
             remote host over ssh, can make the terminal read (and, for \
             temporary files and shared memory, remove) a path of its \
             choosing and probe the reply to learn whether it succeeded.",
        );
    }

    /// The `[security] kitty_clipboard_read` combo box and its warning.
    fn show_kitty_clipboard_read_setting(&mut self, ui: &mut Ui) {
        ui.label("Kitty Clipboard Read (OSC 5522):");
        ui.add_space(2.0);
        ComboBox::from_id_salt("security_kitty_clipboard_read")
            .selected_text(kitty_clipboard_read_label(
                self.draft.security.kitty_clipboard_read,
            ))
            .show_ui(ui, |ui| {
                for policy in [
                    config::KittyClipboardReadPolicy::Ask,
                    config::KittyClipboardReadPolicy::Off,
                ] {
                    ui.selectable_value(
                        &mut self.draft.security.kitty_clipboard_read,
                        policy,
                        kitty_clipboard_read_label(policy),
                    )
                    .clickable();
                }
            })
            .response
            .on_hover_text(
                "Whether programs may read the system clipboard through the \
                 kitty clipboard protocol. \"Ask unless allowed\" prompts you \
                 before each read, except one you already allowed for the \
                 session or one a paste event authorizes; \"Never\" refuses \
                 every read. Listing which data types the clipboard holds \
                 never prompts. Independent of the OSC 52 read setting \
                 above.",
            )
            .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "A read prompts you unless you already allowed it for the \
             session or a paste event authorizes it.",
        );
    }

    fn show_security_tab(&mut self, ui: &mut Ui) {
        ui.checkbox(
            &mut self.draft.security.allow_clipboard_read,
            "Allow Clipboard Read (OSC 52)",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "When enabled, programs can read the system clipboard via \
             OSC 52 query.\n\
             This is a potential security risk if untrusted programs run \
             inside the terminal.",
        );

        ui.add_space(12.0);

        ui.label("Allow Clipboard Write (OSC 52):");
        ui.add_space(2.0);
        ComboBox::from_id_salt("security_clipboard_write")
            .selected_text(clipboard_write_policy_label(
                self.draft.security.allow_clipboard_write,
            ))
            .show_ui(ui, |ui| {
                for policy in [
                    config::ClipboardWritePolicy::ActivePane,
                    config::ClipboardWritePolicy::All,
                    config::ClipboardWritePolicy::Off,
                ] {
                    ui.selectable_value(
                        &mut self.draft.security.allow_clipboard_write,
                        policy,
                        clipboard_write_policy_label(policy),
                    )
                    .clickable();
                }
            })
            .response
            .on_hover_text(
                "Which panes may replace the system clipboard through OSC 52. \
                 \"Active pane only\" ignores writes from background tabs, \
                 unfocused splits and unfocused windows; \"All panes\" lets any pane write, so a \
                 program in a background tab can silently overwrite what you \
                 will next paste; \"Never\" disables OSC 52 writes. Writes \
                 larger than 1 MiB are always dropped.",
            )
            .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "A program that can replace your clipboard can plant a command \
             you will later paste into a shell.",
        );

        ui.add_space(12.0);

        self.show_kitty_clipboard_read_setting(ui);

        ui.add_space(12.0);

        self.show_kitty_file_transmission_setting(ui);

        ui.add_space(12.0);

        self.show_file_transfer_setting(ui);

        ui.add_space(12.0);

        self.show_window_ops_setting(ui);

        ui.add_space(12.0);

        ui.checkbox(
            &mut self.draft.security.password_indicator,
            "Password Indicator",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "Show a \u{1f510} lock icon in the tab bar when the foreground \
             process disables terminal echo (e.g. password prompts from \
             sudo, ssh, passwd).",
        );

        ui.add_space(16.0);
        ui.separator();
        ui.add_space(8.0);
        self.show_paste_guard_section(ui);

        ui.add_space(16.0);
        ui.separator();
        ui.add_space(8.0);
        self.show_close_guard_section(ui);
    }

    /// The XTWINOPS window-operations checkbox of the Security tab
    /// (`[security] allow_window_ops`).
    fn show_window_ops_setting(&mut self, ui: &mut Ui) {
        ui.checkbox(
            &mut self.draft.security.allow_window_ops,
            "Allow Window Operations (XTWINOPS)",
        )
        .on_hover_text(
            "Lets programs minimize, move, resize, maximize and full-screen \
             the window through escape sequences (xterm's allowWindowOps). \
             Anything writing to the terminal, including a remote host over \
             ssh, can then rearrange your window. Resize and move targets \
             are clamped to the monitor size, or to a fixed 16384 px \
             extent when the monitor is unknown. Window size, \
             position and title queries are unaffected. Leave off unless a tool you use needs it.",
        )
        .clickable();
        ui.add_space(4.0);
        help_text(
            ui,
            "When enabled, programs can move, resize, minimize and \
             full-screen the window.\n\
             This is a potential security risk if untrusted programs run \
             inside the terminal.",
        );
    }

    /// The Close Guard subsection of the Security tab.
    fn show_close_guard_section(&mut self, ui: &mut Ui) {
        section_heading(ui, SettingsGroup::CloseGuard.label());
        ui.add_space(4.0);
        help_text(
            ui,
            "Confirm before closing a pane, tab, or window that has a running \
             foreground command (detected via OSC 133 shell integration).",
        );
        ui.add_space(8.0);

        ui.checkbox(&mut self.draft.close_guard.enabled, "Enable close guard")
            .clickable();

        // The remaining toggles are only meaningful while the guard is on.
        ui.add_enabled_ui(self.draft.close_guard.enabled, |ui| {
            ui.add_space(4.0);
            ui.checkbox(
                &mut self.draft.close_guard.unknown_blocks,
                "Also guard panes with unknown status (no shell integration)",
            )
            .clickable();
            ui.checkbox(
                &mut self.draft.close_guard.guard_app_quit,
                "Guard Quit All (closing every window)",
            )
            .clickable();
        });
    }

    /// The Paste Guard subsection of the Security tab.
    fn show_paste_guard_section(&mut self, ui: &mut Ui) {
        section_heading(ui, SettingsGroup::PasteGuard.label());
        ui.add_space(4.0);
        help_text(
            ui,
            "Show a confirmation dialog before pasting risky content. \
             Bypass for a single paste with Ctrl+Shift+Alt+V.",
        );
        ui.add_space(8.0);

        ui.checkbox(&mut self.draft.paste_guard.enabled, "Enable paste guard")
            .clickable();

        // The per-trigger toggles are only meaningful while the guard is on.
        ui.add_enabled_ui(self.draft.paste_guard.enabled, |ui| {
            ui.add_space(4.0);
            ui.checkbox(
                &mut self.draft.paste_guard.multiline,
                "Confirm multi-line pastes",
            )
            .clickable();
            ui.checkbox(
                &mut self.draft.paste_guard.control_chars,
                "Confirm pastes containing control characters",
            )
            .clickable();
            ui.checkbox(
                &mut self.draft.paste_guard.patterns,
                "Confirm pastes matching dangerous patterns",
            )
            .clickable();

            // Pattern list editor — only relevant when pattern matching is on.
            ui.add_enabled_ui(self.draft.paste_guard.patterns, |ui| {
                ui.add_space(8.0);
                ui.label("Dangerous patterns (Rust regex):");
                ui.add_space(2.0);

                // Index of a row to delete, applied after the loop so we do
                // not mutate the Vec while iterating it.
                let mut remove_index: Option<usize> = None;
                let listening = self.listening();
                for (idx, pattern) in self.draft.paste_guard.pattern_list.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let remove = ui
                            .button(ChromeIcon::Minus.rich_text())
                            .on_hover_text("Remove");
                        if listening.clicked(&remove) {
                            remove_index = Some(idx);
                        }
                        let valid = regex::Regex::new(pattern).is_ok();
                        let error_color = ui.visuals().error_fg_color;
                        let edit = egui::TextEdit::singleline(pattern)
                            .desired_width(f32::INFINITY)
                            .font(egui::TextStyle::Monospace)
                            .text_color_opt((!valid).then_some(error_color));
                        ui.add(edit).on_hover_text(if valid {
                            "Valid regex"
                        } else {
                            "Invalid regex \u{2014} this pattern is ignored at match time"
                        });
                    });
                }
                if let Some(idx) = remove_index {
                    self.draft.paste_guard.pattern_list.remove(idx);
                }

                ui.add_space(2.0);
                if ui
                    .button(ChromeIcon::Plus.rich_text())
                    .on_hover_text("Add pattern")
                    .clicked()
                {
                    self.draft.paste_guard.pattern_list.push(String::new());
                }
            });
        });

        ui.add_space(8.0);
        if ui.button("Test Paste").clicked() {
            self.pending_test_paste = true;
        }
        ui.add_space(4.0);
        help_text(
            ui,
            "Opens the confirm dialog with sample content using the current \
             (unsaved) settings, so you can preview the guard without pasting \
             for real.",
        );
    }

    fn show_keybindings_tab(&mut self, ui: &mut Ui) {
        // Build the effective map (defaults + current draft overrides) so we
        // can display what each action is currently bound to.
        let effective_map = self.draft.build_binding_map().unwrap_or_default();

        self.show_keyboard_options(ui);
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);

        help_text(
            ui,
            "Click a binding to change it.  Press the new key combination \
             when prompted.  It replaces every shortcut the action has.",
        );
        ui.add_space(8.0);

        // ── Recording overlay ────────────────────────────────────────────
        // When recording, intercept key events before the grid consumes them.
        self.handle_key_recording(ui);

        egui::Grid::new("keybindings_grid")
            .num_columns(3)
            .spacing([16.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                for action in KeyAction::ALL {
                    self.show_keybinding_row(ui, *action, &effective_map);
                    ui.end_row();
                }
            });
    }

    /// Keyboard input options shown above the key-binding table.
    fn show_keyboard_options(&mut self, ui: &mut Ui) {
        ui.label("macOS Option as Alt:");
        ComboBox::from_id_salt("keyboard_macos_option_as_alt")
            .selected_text(macos_option_as_alt_label(
                self.draft.keyboard.macos_option_as_alt,
            ))
            .show_ui(ui, |ui| {
                for value in MACOS_OPTION_AS_ALT_CHOICES {
                    ui.selectable_value(
                        &mut self.draft.keyboard.macos_option_as_alt,
                        value,
                        macos_option_as_alt_label(value),
                    )
                    .clickable();
                }
            })
            .response
            .clickable();

        ui.add_space(4.0);
        help_text(
            ui,
            "Applies on macOS only; ignored on other platforms.  An Option \
             key acting as Alt sends ESC-prefixed sequences and no longer \
             composes characters (Option+B sends ESC b instead of typing a \
             special character).",
        );
    }

    /// Handle the key-recording state machine.
    ///
    /// When in `Recording` state, intercepts key events from the current frame
    /// and transitions to `Confirming` (with conflict info) or directly writes
    /// the new binding.
    fn handle_key_recording(&mut self, ui: &Ui) {
        match &self.key_recording {
            KeyRecordingState::Idle => {}
            KeyRecordingState::Recording { action } => {
                let action = *action;
                self.handle_recording_state(ui, action);
            }
            KeyRecordingState::Confirming {
                action,
                combo,
                conflicts,
            } => {
                let action = *action;
                let combo = *combo;
                let conflicts = conflicts.clone();
                self.show_confirm_dialog(ui, action, combo, &conflicts);
            }
        }
    }

    /// Drive the recording overlay: show prompt, capture key events, transition
    /// to `Confirming` or back to `Idle` on Escape.
    fn handle_recording_state(&mut self, ui: &Ui, action: KeyAction) {
        // Show a non-interactive overlay prompting for key input.
        egui::Area::new(ui.scope_id().with("key_recording_overlay"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(280.0);
                    ui.vertical_centered(|ui| {
                        ui.add_space(12.0);
                        ui.heading(format!("Recording: {}", action.display_label()));
                        ui.add_space(8.0);
                        ui.label("Press the key combination you want to assign.");
                        ui.label("Press Escape to cancel.");
                        ui.add_space(12.0);
                    });
                });
            });

        // Scan this frame's events for a key press.
        let records = std::mem::take(&mut self.pending_key_records);
        let captured = ui.input(|input| {
            let keys =
                KeyIdentityTable::build(&input.raw.events, SideModifiers::default(), records);
            Self::scan_key_events(&input.raw.events, &keys, input.modifiers)
        });

        match captured {
            Some(KeyCapture::Cancelled) => {
                // Escape pressed — cancel.
                self.key_recording = KeyRecordingState::Idle;
            }
            Some(KeyCapture::Combo(combo)) => {
                // Check for conflicts.
                let conflicts = self.draft.keybindings.holders(action, combo);
                self.key_recording = KeyRecordingState::Confirming {
                    action,
                    combo,
                    conflicts,
                };
            }
            None => {
                // No key event this frame — stay in recording.
            }
        }
    }

    /// Scan a slice of egui events for a valid key-binding press.
    ///
    /// Returns `Some(KeyCapture::Cancelled)` for Escape,
    /// `Some(KeyCapture::Combo(..))` for a valid binding, or `None` if no
    /// relevant key was pressed this frame.
    fn scan_key_events(
        events: &[egui::Event],
        keys: &KeyIdentityTable,
        held: egui::Modifiers,
    ) -> Option<KeyCapture> {
        use crate::gui::terminal::input::{egui_key_to_binding_key, egui_mods_to_binding_mods};

        for (index, event) in events.iter().enumerate() {
            // egui-winit gives Ctrl+C and Ctrl+X, and on Windows Ctrl+Insert
            // and Shift+Delete, as these and not as key events.
            let clipboard_key = match event {
                egui::Event::Copy => Some(BindingKey::C),
                egui::Event::Cut => Some(BindingKey::X),
                _ => None,
            };
            // With no record of the key there is nothing to tell which it
            // was, so nothing is recorded.
            if let Some(letter) = clipboard_key
                && let Some(combo) = keys
                    .identity_at(index)
                    .and_then(|key| key.clipboard_combo(letter, held))
            {
                return Some(KeyCapture::Combo(combo));
            }
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                // Escape cancels recording.
                if *key == egui::Key::Escape {
                    return Some(KeyCapture::Cancelled);
                }

                if !Self::is_valid_binding_press(*key, *modifiers) {
                    continue;
                }

                if let Some(binding_key) = egui_key_to_binding_key(*key) {
                    let combo = KeyCombo::new(binding_key, egui_mods_to_binding_mods(*modifiers));
                    return Some(KeyCapture::Combo(combo));
                }
            }
        }
        None
    }

    /// Check whether a key press qualifies as a valid binding.
    ///
    /// Function keys are always valid.  Other keys require at least one
    /// modifier.  Alphanumeric keys additionally require a non-Shift modifier
    /// (Ctrl, Alt, or Cmd) so that Shift+letter does not steal uppercase
    /// typing.
    const fn is_valid_binding_press(key: egui::Key, modifiers: egui::Modifiers) -> bool {
        use crate::gui::terminal::input::egui_key_to_binding_key;

        let is_function_key = matches!(
            key,
            egui::Key::F1
                | egui::Key::F2
                | egui::Key::F3
                | egui::Key::F4
                | egui::Key::F5
                | egui::Key::F6
                | egui::Key::F7
                | egui::Key::F8
                | egui::Key::F9
                | egui::Key::F10
                | egui::Key::F11
                | egui::Key::F12
        );

        if is_function_key {
            return true;
        }

        let has_modifier = modifiers.ctrl || modifiers.shift || modifiers.alt || modifiers.command;
        if !has_modifier {
            return false;
        }

        // For alphanumeric keys, Shift alone would steal uppercase letters /
        // shifted digits from normal typing.  Require at least Ctrl or Alt.
        let has_non_shift_modifier = modifiers.ctrl || modifiers.alt || modifiers.command;
        if let Some(binding_key) = egui_key_to_binding_key(key)
            && binding_key.is_alphanumeric()
            && !has_non_shift_modifier
        {
            return false;
        }

        true
    }

    /// Show the confirmation dialog for a newly captured key combo.
    fn show_confirm_dialog(
        &mut self,
        ui: &Ui,
        action: KeyAction,
        combo: KeyCombo,
        conflicts: &[KeyAction],
    ) {
        let bound = self
            .draft
            .build_binding_map()
            .unwrap_or_default()
            .all_combos_for(action);
        // With a single shortcut, the heading already says what happens.
        let lost: Vec<String> = if bound.len() > 1 {
            bound
                .iter()
                .filter(|kept| **kept != combo)
                .map(ToString::to_string)
                .collect()
        } else {
            Vec::new()
        };

        egui::Area::new(ui.scope_id().with("key_confirm_overlay"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(320.0);
                    ui.vertical_centered(|ui| {
                        ui.add_space(12.0);
                        ui.heading(format!("Assign {} to {}?", combo, action.display_label()));
                        ui.add_space(8.0);

                        if !lost.is_empty() {
                            let line = format!(
                                "{} will no longer use {}.",
                                action.display_label(),
                                lost.join(", ")
                            );
                            // A long list wraps; the dialog does not grow
                            // with it.
                            ui.scope(|ui| {
                                ui.set_max_width(400.0);
                                ui.add(egui::Label::new(line).wrap());
                            });
                            ui.add_space(8.0);
                        }

                        if !conflicts.is_empty() {
                            let warn = ui.visuals().warn_fg_color;
                            let names: Vec<&str> =
                                conflicts.iter().map(|a| a.display_label()).collect();
                            ui.horizontal(|ui| {
                                ui.label(ChromeIcon::Warning.rich_text_colored(warn));
                                ui.colored_label(
                                    warn,
                                    format!("{combo} is already set for {}.", names.join(", ")),
                                );
                            });
                            ui.label("Accepting will remove it there.");
                            ui.add_space(8.0);
                        }

                        ui.horizontal(|ui| {
                            if ui.button("Accept").clicked() {
                                // Write the new binding.
                                self.draft.keybindings.assign(action, combo);
                                self.key_recording = KeyRecordingState::Idle;
                            }
                            if ui.button("Cancel").clicked() {
                                self.key_recording = KeyRecordingState::Idle;
                            }
                        });
                        ui.add_space(12.0);
                    });
                });
            });
    }

    /// Render one row of the keybindings grid: action label + a button reading
    /// what is bound + clear button.
    fn show_keybinding_row(&mut self, ui: &mut Ui, action: KeyAction, effective_map: &BindingMap) {
        ui.label(action.display_label());

        let is_recording = matches!(
            &self.key_recording,
            KeyRecordingState::Recording { action: a } if *a == action
        );

        let button_label: egui::WidgetText = if is_recording {
            // Bundled record glyph (monospace family) + text; built as layout
            // job so the icon resolves from the Nerd Font and the text stays in
            // the UI font.
            let mut job = egui::text::LayoutJob::default();
            ChromeIcon::Record.rich_text().append_to(
                &mut job,
                &egui::Style::default(),
                egui::FontSelection::Default,
                egui::Align::Center,
            );
            egui::RichText::new(" Recording...").append_to(
                &mut job,
                &egui::Style::default(),
                egui::FontSelection::Default,
                egui::Align::Center,
            );
            job.into()
        } else {
            shortcut_text(effective_map, action).into()
        };

        let btn = ui.add_sized([180.0, 20.0], egui::Button::new(button_label));
        if btn.clicked() && !is_recording {
            self.key_recording = KeyRecordingState::Recording { action };
        }

        // Clear button to unbind this action.
        let unbind = ui.small_button("X").on_hover_text("Unbind");
        if self.listening().clicked(&unbind) {
            self.draft.keybindings.set(action, &[]);
            self.key_recording = KeyRecordingState::Idle;
        }
    }

    // -------------------------------------------------------------------------
    //  Apply logic
    // -------------------------------------------------------------------------

    /// Persist the draft and re-baseline, leaving the dialog open.
    ///
    /// Shared by both commit paths. On success the draft becomes the new
    /// clean baseline, so a subsequent Cancel has nothing to revert and the
    /// unsaved-changes guard stays quiet.
    ///
    /// Crucially this also re-baselines `committed_preview`, the snapshot the
    /// close path reverts a live preview to. Once the user has committed, the
    /// committed appearance *is* the baseline; without this, applying a new
    /// theme and then cancelling would revert the terminal to the appearance
    /// in force when the dialog was first opened, silently undoing a change
    /// already written to disk.
    fn commit_draft(&mut self) -> SettingsAction {
        if let Some(problem) = self.presets_editor.block_save(&mut self.draft.presets) {
            self.active_tab = SettingsTab::Presets;
            self.status_message = Some(problem);
            return SettingsAction::None;
        }
        let mut draft = ThemeDraft {
            custom_themes: &mut self.draft.custom_themes,
            theme: &mut self.draft.theme,
            presets: &mut self.draft.presets,
        };
        if let Some(problem) = self.theme_editor.block_save(&mut draft) {
            self.active_tab = SettingsTab::Theme;
            self.status_message = Some(problem);
            return SettingsAction::None;
        }
        let others = match self.notice {
            SaveNotice::None | SaveNotice::SavedBroken(_) => OtherFiles::MayBeBroken,
            SaveNotice::Refused(_) => OtherFiles::MustLoad,
        };
        let warning = match config::check_next_start(
            &self.draft,
            &self.committed,
            &self.layer_candidates,
            others,
        ) {
            Ok(NextStart::Loads) => None,
            Ok(NextStart::AlreadyBroken(broken)) => Some(already_broken_message(&broken)),
            Err(refusal) => {
                let message = refusal_message(&refusal);
                self.status_message = Some(message.clone());
                self.notice = SaveNotice::Refused(Notice {
                    message,
                    draft: Self::serialize_for_baseline(&self.draft),
                });
                return SettingsAction::None;
            }
        };
        match config::save_config(&self.draft, self.config_path.as_deref()) {
            Ok(()) => {
                if let Some(warning) = &warning {
                    tracing::warn!("{warning}");
                }
                self.notice = warning.clone().map_or(SaveNotice::None, |message| {
                    SaveNotice::SavedBroken(Notice {
                        message,
                        draft: Self::serialize_for_baseline(&self.draft),
                    })
                });
                self.status_message = warning;
                self.baseline_toml = Self::serialize_for_baseline(&self.draft);
                self.committed_preview = VisualPreview::from_config(&self.draft);
                self.committed = self.draft.clone();
                self.pending_close = PendingClose::None;
                SettingsAction::Applied
            }
            Err(e) => {
                self.status_message = Some(format!("Save failed: {e}"));
                SettingsAction::None
            }
        }
    }

    /// Commit the draft and dismiss the dialog (the OK button).
    fn try_apply(&mut self) -> SettingsAction {
        let action = self.commit_draft();
        if action == SettingsAction::Applied {
            self.is_open = false;
            // The window closes before its status line can be read.
            if let SaveNotice::SavedBroken(notice) = &self.notice {
                self.closing_warning = Some(notice.message.clone());
            }
        }
        action
    }

    /// Commit the draft and stay open (the Apply button).
    ///
    /// Lets the user try a change against a live terminal and keep adjusting
    /// without reopening the dialog for every iteration. A failed save leaves
    /// the dialog open with the error in `status_message`, exactly as the OK
    /// path does.
    fn apply_without_dismissing(&mut self) -> SettingsAction {
        let action = self.commit_draft();
        // A warning about the save takes its place.
        if action == SettingsAction::Applied && self.status_message.is_none() {
            self.status_message = Some("Settings applied.".to_string());
        }
        action
    }

    /// Set the status message shown at the bottom of the Settings window to
    /// a live-preview notice.
    ///
    /// Distinct call site from [`Self::commit_draft`]'s save-failure/success
    /// messages, but the same field and the same rendering. A shader-path
    /// preview that fails to compile is routed here instead of a toast (the
    /// surface a user still typing a path would otherwise flood one keystroke
    /// at a time), while a committed (Apply) failure keeps the toast --
    /// see `visual_preview::ShaderErrorRoute`. Never persists anything: this
    /// only updates the in-memory status line the window already renders.
    pub(super) fn set_preview_status_message(&mut self, msg: impl Into<String>) {
        self.status_message = Some(msg.into());
    }

    // ── Startup tab ──────────────────────────────────────────────────────────

    fn show_startup_tab(&mut self, ui: &mut Ui) {
        section_heading(ui, SettingsGroup::StartupAndLayouts.label());
        ui.add_space(8.0);

        // ── Session restore ─────────────────────────────────────────────────
        ui.group(|ui| {
            section_heading(ui, SettingsGroup::SessionRestore.label());
            ui.add_space(4.0);
            ui.checkbox(
                &mut self.draft.startup.restore_last_session,
                "Restore last session on startup",
            )
            .clickable();
            ui.add_space(2.0);
            help_text(
                ui,
                "When enabled, Freminal saves the current layout on exit and \
                     reopens it on the next launch (unless --layout is given on the \
                     command line).",
            );
        });

        ui.add_space(8.0);

        // ── Default startup layout ───────────────────────────────────────────
        self.show_startup_layout_group(ui);

        ui.add_space(8.0);

        // ── Layout library ───────────────────────────────────────────────────
        self.show_layout_library_group(ui);
    }

    /// Render the "Default Layout" group within the Startup tab.
    ///
    /// Split out from [`Self::show_startup_tab`] to keep that function under
    /// the pedantic line-count threshold and to make the layout-selection
    /// logic easier to locate when iterating on UX.
    fn show_startup_layout_group(&mut self, ui: &mut Ui) {
        // Sentinel label shown when no startup layout is configured.
        // Blank strings inside a ComboBox render as zero-width items,
        // which is easy to miss; an explicit label is unambiguous.
        const NONE_LABEL: &str = "(none)";

        ui.group(|ui| {
            section_heading(ui, SettingsGroup::DefaultLayout.label());
            ui.add_space(4.0);

            // Selected layout name, or the NONE_LABEL sentinel.
            let current = self
                .draft
                .startup
                .layout
                .clone()
                .unwrap_or_else(|| NONE_LABEL.to_string());

            // Track whether the configured layout is missing from the
            // discovered list (e.g. layouts dir was removed, or the user
            // typed a name manually in a previous session).  In that case
            // we still show the current value so the user can see what's
            // configured, but mark it with a warning suffix.
            let configured_missing = startup_layout_is_missing(
                self.draft.startup.layout.as_deref(),
                &self.discovered_layouts,
            );

            ui.horizontal(|ui| {
                ui.label("Layout:");
                let selected_text = if configured_missing {
                    format!("{current}  (missing)")
                } else {
                    // The configured value is the layout's file name; show
                    // the display name the list shows.
                    self.selected_startup_layout()
                        .and_then(|index| self.discovered_layouts.get(index))
                        .map_or_else(|| current.clone(), |layout| layout.name.clone())
                };
                ComboBox::from_id_salt("startup_layout_combo")
                    .selected_text(selected_text)
                    .show_ui(ui, |ui| {
                        self.populate_startup_layout_combo(
                            ui,
                            NONE_LABEL,
                            &current,
                            configured_missing,
                        );
                    })
                    .response
                    .clickable();
            });
            ui.add_space(2.0);
            help_text(
                ui,
                "Layout to load on startup, from ~/.config/freminal/layouts/. \
                     Select \"(none)\" for the default single-pane session.",
            );
        });
    }

    /// The index in `discovered_layouts` of the layout the draft's
    /// `[startup] layout` value names, preferring a file-name match as the
    /// startup lookup does; `None` when it names none (or is unset).
    fn selected_startup_layout(&self) -> Option<usize> {
        self.draft.startup.layout.as_deref().and_then(|value| {
            freminal_common::layout::named_layout_index(&self.discovered_layouts, value)
        })
    }

    /// Populate the entries of the startup-layout `ComboBox`.
    ///
    /// Choosing a layout stores the value the startup lookup resolves to that
    /// file: its file name without `.toml` (`dev` for `dev.toml`), or its full
    /// path when that name would itself be read as a path (a file such as
    /// `dev.toml.toml`). See `LayoutSummary::startup_reference`.
    ///
    /// Extracted from [`Self::show_startup_layout_group`] purely to keep
    /// line counts below the pedantic threshold.
    fn populate_startup_layout_combo(
        &mut self,
        ui: &mut Ui,
        none_label: &str,
        current: &str,
        configured_missing: bool,
    ) {
        // "(none)" entry clears the startup layout.
        if ui
            .selectable_label(self.draft.startup.layout.is_none(), none_label)
            .clicked()
        {
            self.draft.startup.layout = None;
        }
        // Keep an entry for the configured-but-missing layout so
        // re-selecting it is trivial once the file reappears, and so
        // the user isn't forced to delete the setting just to reach
        // the combo.
        if configured_missing {
            let is_selected = self
                .draft
                .startup
                .layout
                .as_deref()
                .is_some_and(|n| n == current);
            let label = format!("{current}  (missing)");
            if ui
                .selectable_label(is_selected, label)
                .clickable()
                .clicked()
            {
                self.draft.startup.layout = Some(current.to_string());
            }
        }
        let selected = self.selected_startup_layout();
        for (index, layout) in self.discovered_layouts.iter().enumerate() {
            let is_selected = selected == Some(index);
            let label = layout.description.as_deref().map_or_else(
                || layout.name.clone(),
                |d| format!("{}  —  {d}", layout.name),
            );
            if ui
                .selectable_label(is_selected, label)
                .clickable()
                .clicked()
            {
                // Save the reference startup resolves to this file (see
                // `startup_reference`). A path that is not UTF-8 cannot be
                // written to the config, so fall back to the display name,
                // which startup also accepts.
                let value = layout.startup_reference().unwrap_or(&layout.name);
                self.draft.startup.layout = Some(value.to_owned());
            }
        }
    }

    /// Render the "Layout Library" group within the Startup tab.
    ///
    /// Shows discovered layouts with per-entry delete buttons, or a hint
    /// when the layouts directory is empty.  Extracted from
    /// [`Self::show_startup_tab`] for the same reason as
    /// [`Self::show_startup_layout_group`].
    fn show_layout_library_group(&mut self, ui: &mut Ui) {
        ui.group(|ui| {
            section_heading(ui, SettingsGroup::LayoutLibrary.label());
            ui.add_space(4.0);

            if self.discovered_layouts.is_empty() {
                help_text(
                    ui,
                    "No layouts found in ~/.config/freminal/layouts/.\n\
                         Use Layouts → Save Current Layout… to create one.",
                );
            } else {
                let listening = self.listening();
                egui::ScrollArea::vertical()
                    .max_height(200.0)
                    .show(ui, |ui| {
                        for layout in &self.discovered_layouts {
                            ui.horizontal(|ui| {
                                ui.label(&layout.name);
                                if let Some(ref desc) = layout.description {
                                    help_text(ui, format!("— {desc}"));
                                }
                                // Right-align the delete button.
                                let delete_color = ui.visuals().error_fg_color;
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let label =
                                            egui::RichText::new("Delete").color(delete_color);
                                        let delete = ui
                                            .add(egui::Button::new(label).small())
                                            .on_hover_text("Delete this layout file");
                                        if listening.clicked(&delete) {
                                            self.pending_delete_layout = Some(layout.path.clone());
                                        }
                                    },
                                );
                            });
                            help_text(ui, layout.path.display().to_string());
                            ui.add_space(4.0);
                        }
                    });
            }
        });
    }
}

/// Human-readable label for a `CursorShapeConfig` variant.
const fn cursor_shape_label(shape: &CursorShapeConfig) -> &'static str {
    match shape {
        CursorShapeConfig::Block => "Block",
        CursorShapeConfig::Underline => "Underline",
        CursorShapeConfig::Bar => "Bar",
    }
}

/// Human-readable label for an `UnfocusedCursorStyle` variant.
const fn unfocused_cursor_style_label(style: UnfocusedCursorStyle) -> &'static str {
    match style {
        UnfocusedCursorStyle::Hollow => "Hollow",
        UnfocusedCursorStyle::Unchanged => "Unchanged",
        UnfocusedCursorStyle::Hidden => "Hidden",
    }
}

/// Human-readable label for a `TabBarPosition` variant.
const fn tab_bar_position_label(pos: TabBarPosition) -> &'static str {
    match pos {
        TabBarPosition::Top => "Top",
        TabBarPosition::Bottom => "Bottom",
    }
}

const fn tab_title_policy_label(policy: TabTitlePolicy) -> &'static str {
    match policy {
        TabTitlePolicy::Prefix => "Prefix (custom: osc)",
        TabTitlePolicy::Suffix => "Suffix (osc: custom)",
        TabTitlePolicy::CustomWins => "Custom Wins",
        TabTitlePolicy::OscWins => "OSC Wins",
    }
}

/// Render a live preview of the tab title under `policy`, mirroring the
/// runtime logic in `Tab::display_name`.
fn tab_title_preview(custom: &str, osc: &str, policy: TabTitlePolicy, separator: &str) -> String {
    match policy {
        TabTitlePolicy::Prefix => format!("{custom}{separator}{osc}"),
        TabTitlePolicy::Suffix => format!("{osc}{separator}{custom}"),
        TabTitlePolicy::CustomWins => custom.to_owned(),
        TabTitlePolicy::OscWins => osc.to_owned(),
    }
}

const fn pane_title_bar_label(value: PaneTitleBar) -> &'static str {
    match value {
        PaneTitleBar::Never => "Never",
        PaneTitleBar::Split => "When split",
    }
}

const fn gutter_position_label(pos: GutterPosition) -> &'static str {
    match pos {
        GutterPosition::Left => "Left",
        GutterPosition::Off => "Off",
    }
}

const fn bell_mode_label(mode: config::BellMode) -> &'static str {
    match mode {
        config::BellMode::Visual => "Visual",
        config::BellMode::None => "None",
        config::BellMode::Audio => "Audio",
        config::BellMode::Both => "Both",
    }
}

/// Every `MacosOptionAsAlt` value, in the order the combo box lists them.
const MACOS_OPTION_AS_ALT_CHOICES: [config::MacosOptionAsAlt; 4] = [
    config::MacosOptionAsAlt::None,
    config::MacosOptionAsAlt::Left,
    config::MacosOptionAsAlt::Right,
    config::MacosOptionAsAlt::Both,
];

const fn macos_option_as_alt_label(value: config::MacosOptionAsAlt) -> &'static str {
    match value {
        config::MacosOptionAsAlt::None => "None (compose characters)",
        config::MacosOptionAsAlt::Left => "Left Option key",
        config::MacosOptionAsAlt::Right => "Right Option key",
        config::MacosOptionAsAlt::Both => "Both Option keys",
    }
}

const fn notification_routing_label(routing: config::NotificationRouting) -> &'static str {
    match routing {
        config::NotificationRouting::Toast => "Toast",
        config::NotificationRouting::System => "System",
        config::NotificationRouting::Both => "Both",
        config::NotificationRouting::SystemWhenUnfocused => "System when unfocused",
        config::NotificationRouting::Disabled => "Disabled",
    }
}

const fn clipboard_write_policy_label(policy: config::ClipboardWritePolicy) -> &'static str {
    match policy {
        config::ClipboardWritePolicy::ActivePane => "Active pane only",
        config::ClipboardWritePolicy::All => "All panes",
        config::ClipboardWritePolicy::Off => "Never",
    }
}

const fn kitty_file_transfer_policy_label(policy: config::KittyFileTransferPolicy) -> &'static str {
    match policy {
        config::KittyFileTransferPolicy::Off => "Never",
        config::KittyFileTransferPolicy::Ask => "Ask first",
    }
}

const fn kitty_clipboard_read_label(policy: config::KittyClipboardReadPolicy) -> &'static str {
    match policy {
        config::KittyClipboardReadPolicy::Ask => "Ask unless allowed",
        config::KittyClipboardReadPolicy::Off => "Never",
    }
}

const fn kitty_file_transmission_label(
    policy: config::KittyFileTransmissionPolicy,
) -> &'static str {
    match policy {
        config::KittyFileTransmissionPolicy::Allow => "Allow",
        config::KittyFileTransmissionPolicy::Ask => "Ask",
        config::KittyFileTransmissionPolicy::Deny => "Deny",
    }
}

const fn program_status_urgency_label(urgency: config::ProgramStatusUrgency) -> &'static str {
    match urgency {
        config::ProgramStatusUrgency::Blocked => "Blocked",
        config::ProgramStatusUrgency::BlockedOrError => "Blocked or failed",
        config::ProgramStatusUrgency::Off => "Off",
    }
}

const fn freminal_toast_routing_label(routing: config::FreminalToastRouting) -> &'static str {
    match routing {
        config::FreminalToastRouting::Toast => "Toast",
        config::FreminalToastRouting::Disabled => "Disabled",
    }
}

/// What the Settings window shows as the shortcut of `action`: every combo
/// `map` has for it, so that it shows what the keys do rather than what the
/// config file says.
fn shortcut_text(map: &BindingMap, action: KeyAction) -> String {
    let combos: Vec<String> = map
        .all_combos_for(action)
        .iter()
        .map(ToString::to_string)
        .collect();
    if combos.is_empty() {
        "unbound".to_owned()
    } else {
        combos.join(", ")
    }
}

/// Returns `true` when a startup layout is configured but not present in
/// the discovered layout list.  Extracted for unit testing since the
/// `ComboBox` UI itself is hard to exercise in isolation.
fn startup_layout_is_missing(
    configured: Option<&str>,
    discovered: &[freminal_common::layout::LayoutSummary],
) -> bool {
    configured
        .is_some_and(|name| freminal_common::layout::named_layout_index(discovered, name).is_none())
}

#[cfg(test)]
mod close_prompt_tests;
#[cfg(test)]
mod look_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::config::ThemeMode;
    use freminal_common::shortcut_setting::ShortcutSetting;
    use freminal_windowing::{
        ClipboardEvent, EmittedEvents, EventIndex, KeyOrigin, KeyRepeat, KeyTransition,
        ModifierSide,
    };
    use winit::keyboard::{Key, KeyCode, KeyLocation, NamedKey, PhysicalKey};

    /// The raw text of the string literal that starts right after its opening
    /// quote in `after_quote`, and what follows its closing quote.
    fn string_literal(after_quote: &str) -> Option<(&str, &str)> {
        let mut escaped = false;
        for (at, character) in after_quote.char_indices() {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                return Some((&after_quote[..at], &after_quote[at + 1..]));
            }
        }
        None
    }

    /// The string literal `text` starts with, once leading whitespace is
    /// skipped (ordinary, `r"…"` or `r#"…"#`): its raw text and what follows.
    fn leading_string_literal(text: &str) -> Option<(&str, &str)> {
        let text = text.trim_start();
        if let Some(body) = text.strip_prefix('"') {
            return string_literal(body);
        }
        let raw = text.strip_prefix('r')?;
        let hashes = raw.len() - raw.trim_start_matches('#').len();
        let body = raw[hashes..].strip_prefix('"')?;
        let closer = format!("\"{}", "#".repeat(hashes));
        let end = body.find(&closer)?;
        Some((&body[..end], &body[end + closer.len()..]))
    }

    /// The rest of the expression a call's literal argument belongs to, given
    /// the text after the literal: the call's own closing parenthesis, the
    /// method chain that follows it, and nothing past the end of the
    /// statement, the argument list or the enclosing call.
    fn rest_of_expression(after_literal: &str) -> &str {
        // Inside the parentheses of the call the literal is the argument of.
        let mut depth = 1_i32;
        let mut skip_to = 0;
        for (at, character) in after_literal.char_indices() {
            if at < skip_to {
                continue;
            }
            match character {
                '"' => {
                    if let Some((literal, _)) = string_literal(&after_literal[at + 1..]) {
                        skip_to = at + 1 + literal.len() + 1;
                    }
                }
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => {
                    depth -= 1;
                    if depth < 0 {
                        return &after_literal[..at];
                    }
                }
                ';' | ',' if depth <= 0 => return &after_literal[..at],
                _ => {}
            }
        }
        after_literal
    }

    /// When a literal argument of a call is a section title.
    #[derive(Clone, Copy)]
    enum Titled {
        /// Whatever the call does with it.
        Always,
        /// Only when the expression it is part of is made `.strong()` or
        /// `.heading()`.
        WhenEmphasised,
    }

    /// The string literals `source` uses as a section title: the literal
    /// argument of a `.heading(`, `.strong(` or `CollapsingHeader::new(` call
    /// or the title given to `section_heading(ui, `,
    /// or the text of a `RichText::new(` that is then made `.strong()` or
    /// `.heading()` further along the same expression.
    fn literal_section_titles(source: &str) -> Vec<String> {
        let mut found = Vec::new();
        for (call, titled) in [
            (".heading(", Titled::Always),
            ("section_heading(", Titled::Always),
            (".strong(", Titled::Always),
            ("CollapsingHeader::new(", Titled::Always),
            ("RichText::new(", Titled::WhenEmphasised),
        ] {
            let mut rest = source;
            while let Some(at) = rest.find(call) {
                rest = &rest[at + call.len()..];
                let argument = if call == "section_heading(" {
                    rest.trim_start().strip_prefix("ui,").unwrap_or(rest)
                } else {
                    rest
                };
                let Some((literal, after)) = leading_string_literal(argument) else {
                    continue;
                };
                let emphasised = match titled {
                    Titled::Always => true,
                    Titled::WhenEmphasised => {
                        let chain = rest_of_expression(after);
                        chain.contains(".strong(") || chain.contains(".heading(")
                    }
                };
                if emphasised {
                    found.push(literal.to_owned());
                }
            }
        }
        found
    }

    #[test]
    fn the_title_scanner_finds_every_form_of_literal_title_and_nothing_else() {
        let source = r##"
            section_heading(ui, "Helped");
            section_heading(
                ui,
                "Helped and wrapped",
            );
            section_heading(ui, SettingsGroup::PasteGuard.label());
            ui.heading("Literal");
            ui.heading(
                "Wrapped \" quote",
            );
            ui.heading(r"Raw");
            ui.heading(r#"Raw "hashed""#);
            ui.heading(SettingsGroup::PasteGuard.label());
            ui.heading(format!("Recording: {}", name));
            ui.label(egui::RichText::new("Bold").strong());
            ui.label(egui::RichText::new(
                "Wrapped bold",
            )
            .strong());
            ui.label(egui::RichText::new("Chained").size(14.0).color(c)
                .strong());
            ui.label(egui::RichText::new("Headed").heading());
            ui.label(egui::RichText::new(r#"Raw bold"#).strong());
            ui.strong("Direct");
            let header = CollapsingHeader::new("Collapsing");
            let header = CollapsingHeader::new(name);
            ui.label(egui::RichText::new("Plain").weak());
            ui.label(egui::RichText::new("Not emphasised"), other.strong());
            ui.add(egui::Button::new(egui::RichText::new("Delete").color(c)).small(), ui.strong());
            ui.label(egui::RichText::new(group.label()).strong());
            ui.strong(label);
        "##;

        let mut found = literal_section_titles(source);
        found.sort();
        let mut expected: Vec<String> = [
            "Helped",
            "Helped and wrapped",
            "Literal",
            r#"Wrapped \" quote"#,
            "Raw",
            r#"Raw "hashed""#,
            "Direct",
            "Collapsing",
            "Bold",
            "Wrapped bold",
            "Chained",
            "Headed",
            "Raw bold",
        ]
        .iter()
        .map(|title| (*title).to_owned())
        .collect();
        expected.sort();
        assert_eq!(found, expected);
    }

    /// The part of `source` before its test module, with LF line endings, so
    /// a checkout that converted line endings splits in the same place.
    fn production_part(source: &str) -> String {
        let source = source.replace("\r\n", "\n");
        let marker = "\n#[cfg(test)]\nmod tests";
        assert_eq!(source.matches(marker).count(), 1);
        source.split(marker).next().unwrap_or_default().to_owned()
    }

    #[test]
    fn the_production_part_is_found_in_text_with_crlf_line_endings() {
        let lf = "fn a() {}\n\n#[cfg(test)]\nmod tests {\n}\n";

        assert_eq!(production_part(lf), "fn a() {}\n");
        assert_eq!(production_part(&lf.replace('\n', "\r\n")), "fn a() {}\n");
    }

    #[test]
    fn this_file_gives_the_same_production_part_with_crlf_line_endings() {
        // Normalised first: on a checkout that already has CRLF endings,
        // converting again would produce `\r\r\n`.
        let source = include_str!("settings.rs").replace("\r\n", "\n");

        assert_eq!(
            production_part(&source.replace('\n', "\r\n")),
            production_part(&source)
        );
    }

    /// The headings in the Settings tabs are the labels of `SettingsGroup`, so
    /// the configuration reference, which names the same headings, cannot
    /// drift from the window. A literal title would not be checked against it.
    #[test]
    fn settings_tabs_draw_their_section_titles_from_settings_group() {
        let production = production_part(include_str!("settings.rs"));

        // The window's own title is the one literal heading; the dialogs for
        // recording and assigning a shortcut build theirs with `format!`.
        let window_title = "ui.heading(\"Settings\")";
        assert_eq!(production.matches(window_title).count(), 1);
        let unexpected = literal_section_titles(&production.replacen(window_title, "", 1));

        assert!(
            unexpected.is_empty(),
            "headings in Settings tabs must come from `SettingsGroup`, so the configuration \
             reference stays correct; these are string literals: {unexpected:?}"
        );
    }

    /// Every group has its heading, drawn once and by the one helper. Without
    /// this the search above could find nothing because it knew no heading.
    #[test]
    fn every_settings_group_has_one_section_heading() {
        let production = production_part(include_str!("settings.rs"));
        for group in SettingsGroup::ALL {
            let heading = format!("section_heading(ui, SettingsGroup::{group:?}.label())");
            assert_eq!(production.matches(&heading).count(), 1, "{heading}");
        }
        assert_eq!(
            production.matches("section_heading(ui").count(),
            SettingsGroup::ALL.len()
        );
    }

    /// Headings and help text have one style each, which `prose` has. egui's
    /// weak text is illegible in many themes, and its strong text is the
    /// colour of the window in most dark ones.
    #[test]
    fn settings_text_is_never_styled_by_hand() {
        for (file, source) in [
            ("settings.rs", include_str!("settings.rs")),
            ("settings_presets.rs", include_str!("settings_presets.rs")),
            ("settings_theme.rs", include_str!("settings_theme.rs")),
            (
                "theme_editor_panel.rs",
                include_str!("theme_editor_panel.rs"),
            ),
        ] {
            let source = source.replace("\r\n", "\n");
            let production = source.split("\n#[cfg(test)]\n").next().unwrap_or_default();
            assert!(production.contains("help_text(ui"), "{file}: setup");
            for by_hand in [".strong(", ".weak(", "weak_text_color", "ui.small("] {
                assert!(!production.contains(by_hand), "{file} has {by_hand}");
            }
        }
    }

    #[test]
    fn modal_starts_closed() {
        let modal = SettingsModal::new(None);
        assert!(!modal.is_open);
    }

    #[test]
    fn tab_title_preview_matches_each_policy() {
        assert_eq!(
            tab_title_preview("c", "o", TabTitlePolicy::Prefix, ": "),
            "c: o"
        );
        assert_eq!(
            tab_title_preview("c", "o", TabTitlePolicy::Suffix, ": "),
            "o: c"
        );
        assert_eq!(
            tab_title_preview("c", "o", TabTitlePolicy::CustomWins, ": "),
            "c"
        );
        assert_eq!(
            tab_title_preview("c", "o", TabTitlePolicy::OscWins, ": "),
            "o"
        );
    }

    #[test]
    fn tab_title_policy_label_is_set_for_each_variant() {
        for policy in [
            TabTitlePolicy::Prefix,
            TabTitlePolicy::Suffix,
            TabTitlePolicy::CustomWins,
            TabTitlePolicy::OscWins,
        ] {
            assert_ne!(tab_title_policy_label(policy), "");
        }
    }

    #[test]
    fn tab_title_draft_round_trips_through_open() {
        let mut modal = SettingsModal::new(None);
        let mut live = Config::default();
        live.tab_title.policy = TabTitlePolicy::Suffix;
        live.tab_title.separator = String::from(" / ");
        modal.open(&live, Vec::new());

        assert_eq!(modal.draft.tab_title.policy, TabTitlePolicy::Suffix);
        assert_eq!(modal.draft.tab_title.separator, " / ");
    }

    // -- Font-family picker label construction --

    #[test]
    fn font_family_entries_default_when_no_system_duplicate() {
        // None of the installed families is the bundled font.
        let installed = vec!["Fira Code".to_string(), "JetBrains Mono".to_string()];
        let entries = font_family_entries(&installed);

        // First entry is the annotated bundled default, persisting `None`.
        assert_eq!(entries[0].label, default_font_label());
        assert!(
            entries[0].label.contains("default — bundled"),
            "default entry must carry the bundled annotation: {}",
            entries[0].label
        );
        assert_eq!(entries[0].value, None);

        // Installed families follow, unannotated, persisting their real name.
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[1].label, "Fira Code");
        assert_eq!(entries[1].value, Some("Fira Code".to_string()));
        assert_eq!(entries[2].label, "JetBrains Mono");
        assert_eq!(entries[2].value, Some("JetBrains Mono".to_string()));

        // No "(system)" annotation when there is no duplicate.
        assert!(entries.iter().all(|e| !e.label.ends_with("(system)")));
    }

    #[test]
    fn font_family_entries_annotates_system_duplicate() {
        // The user also has the bundled font installed system-wide. The font
        // manager's whitespace-stripped match treats "Caskaydia Cove Nerd Font"
        // as the same font as the bundled "CaskaydiaCove Nerd Font".
        let installed = vec![
            "Caskaydia Cove Nerd Font".to_string(),
            "Fira Code".to_string(),
        ];
        let entries = font_family_entries(&installed);

        // Bundled default still first, still persists `None`.
        assert_eq!(entries[0].label, default_font_label());
        assert_eq!(entries[0].value, None);

        // The system copy is annotated "(system)" but persists its real name,
        // so selecting it uses the installed copy via the user-font path.
        assert_eq!(entries[1].label, "Caskaydia Cove Nerd Font (system)");
        assert_eq!(
            entries[1].value,
            Some("Caskaydia Cove Nerd Font".to_string())
        );

        // A non-duplicate installed family is untouched.
        assert_eq!(entries[2].label, "Fira Code");
        assert_eq!(entries[2].value, Some("Fira Code".to_string()));
    }

    #[test]
    fn open_clones_live_config_into_draft() {
        let mut modal = SettingsModal::new(None);
        let mut live = Config::default();
        live.font.size = 20.0;
        live.scrollback.limit = 500;
        modal.open(&live, Vec::new());

        assert!(modal.is_open);
        assert!((modal.draft.font.size - 20.0).abs() < f32::EPSILON);
        assert_eq!(modal.draft.scrollback.limit, 500);
    }

    #[test]
    fn reset_to_defaults_produces_default_config() {
        let mut modal = SettingsModal::new(None);
        let mut live = Config::default();
        live.font.size = 42.0;
        modal.open(&live, Vec::new());

        modal.reset_draft_to_defaults();
        assert!((modal.draft.font.size - 12.0).abs() < f32::EPSILON);
    }

    /// The style-profile picker reads `draft.chrome.profile` directly (no
    /// separate copy to keep in sync -- see `visual_preview`'s doc for why
    /// that copy was removed), so a reset is reflected immediately.
    #[test]
    fn reset_to_defaults_resets_the_style_profile() {
        use freminal_common::gui_theme::StyleProfile;

        let mut modal = SettingsModal::new(None);
        let mut live = Config::default();
        // Open with a non-default profile so a reset has something to change.
        live.chrome.profile = StyleProfile::Retro;
        modal.open(&live, Vec::new());
        assert_eq!(modal.draft.chrome.profile, StyleProfile::Retro);

        modal.reset_draft_to_defaults();

        assert_eq!(modal.draft.chrome.profile, Config::default().chrome.profile);
    }

    #[test]
    fn show_standalone_returns_none_when_closed() {
        let mut modal = SettingsModal::new(None);
        assert!(!modal.is_open);
        let mut action = None;
        egui::Context::default()
            .run_ui(egui::RawInput::default(), |ui| {
                action = Some(modal.show_standalone(ui.ctx()));
            })
            .drop_without_applying_deltas();
        assert_eq!(action, Some(SettingsAction::None));
    }

    #[test]
    fn new_modal_defaults_to_modern_profile() {
        use freminal_common::gui_theme::StyleProfile;
        let modal = SettingsModal::new(None);
        assert_eq!(
            modal.draft.chrome.profile,
            StyleProfile::Modern,
            "the chrome style picker must default to Modern"
        );
    }

    #[test]
    fn open_to_tab_selects_requested_tab() {
        let mut modal = SettingsModal::new(None);
        let cfg = Config::default();
        modal.open_to_tab(&cfg, Vec::new(), SettingsTab::Keybindings);
        assert!(modal.is_open);
        assert_eq!(modal.active_tab, SettingsTab::Keybindings);
    }

    #[test]
    fn set_active_tab_switches_without_reopening() {
        let mut modal = SettingsModal::new(None);
        let cfg = Config::default();
        modal.open(&cfg, Vec::new());
        assert_eq!(modal.active_tab, SettingsTab::Font);
        modal.set_active_tab(SettingsTab::Keybindings);
        assert_eq!(modal.active_tab, SettingsTab::Keybindings);
        // Still open; switching tabs doesn't close the modal.
        assert!(modal.is_open);
    }

    #[test]
    fn cursor_shape_labels() {
        assert_eq!(cursor_shape_label(&CursorShapeConfig::Block), "Block");
        assert_eq!(
            cursor_shape_label(&CursorShapeConfig::Underline),
            "Underline"
        );
        assert_eq!(cursor_shape_label(&CursorShapeConfig::Bar), "Bar");
    }

    #[test]
    fn unfocused_cursor_style_labels() {
        assert_eq!(
            unfocused_cursor_style_label(UnfocusedCursorStyle::Hollow),
            "Hollow"
        );
        assert_eq!(
            unfocused_cursor_style_label(UnfocusedCursorStyle::Unchanged),
            "Unchanged"
        );
        assert_eq!(
            unfocused_cursor_style_label(UnfocusedCursorStyle::Hidden),
            "Hidden"
        );
    }

    #[test]
    fn tab_bar_position_labels() {
        assert_eq!(tab_bar_position_label(TabBarPosition::Top), "Top");
        assert_eq!(tab_bar_position_label(TabBarPosition::Bottom), "Bottom");
    }

    #[test]
    fn gutter_position_labels() {
        assert_eq!(gutter_position_label(GutterPosition::Left), "Left");
        assert_eq!(gutter_position_label(GutterPosition::Off), "Off");
    }

    #[test]
    fn gutter_setting_persists_through_draft_apply() {
        // Editing the draft's gutter and applying it must carry the value
        // into the saved config (the modal edits `self.draft`, which is
        // written back on Apply).  The TOML round-trip itself is covered by
        // the freminal-common config test; here we verify the settings
        // modal surfaces and mutates the same field.
        let mut modal = SettingsModal::new(None);
        let mut cfg = Config::default();
        cfg.command_blocks.gutter = GutterPosition::Off;
        modal.open(&cfg, Vec::new());
        assert_eq!(modal.draft.command_blocks.gutter, GutterPosition::Off);
        modal.draft.command_blocks.gutter = GutterPosition::Left;
        let applied = modal.draft.clone();
        assert_eq!(applied.command_blocks.gutter, GutterPosition::Left);
    }

    #[test]
    fn pane_title_bar_labels() {
        assert_eq!(pane_title_bar_label(PaneTitleBar::Never), "Never");
        assert_eq!(pane_title_bar_label(PaneTitleBar::Split), "When split");
    }

    #[test]
    fn pane_title_bar_setting_is_saved_by_apply_and_reloads() {
        let (mut modal, dir) = modal_with_temp_config();
        let path = dir.path().join("config.toml");
        for setting in [PaneTitleBar::Never, PaneTitleBar::Split] {
            modal.draft.tabs.pane_title_bar = setting;

            assert_eq!(modal.apply_without_dismissing(), SettingsAction::Applied);

            assert_eq!(modal.applied_config().tabs.pane_title_bar, setting);
            let reloaded = config::load_config(Some(&path)).expect("the saved config loads");
            assert_eq!(reloaded.tabs.pane_title_bar, setting);
        }
    }

    #[test]
    fn all_tabs_present() {
        assert_eq!(SettingsTab::ALL.len(), 15);
    }

    #[test]
    fn notification_routing_labels() {
        assert_eq!(
            notification_routing_label(config::NotificationRouting::Toast),
            "Toast"
        );
        assert_eq!(
            notification_routing_label(config::NotificationRouting::System),
            "System"
        );
        assert_eq!(
            notification_routing_label(config::NotificationRouting::Both),
            "Both"
        );
        assert_eq!(
            notification_routing_label(config::NotificationRouting::SystemWhenUnfocused),
            "System when unfocused"
        );
        assert_eq!(
            notification_routing_label(config::NotificationRouting::Disabled),
            "Disabled"
        );
    }

    #[test]
    fn clipboard_write_policy_label_covers_every_variant() {
        assert_eq!(
            clipboard_write_policy_label(config::ClipboardWritePolicy::ActivePane),
            "Active pane only"
        );
        assert_eq!(
            clipboard_write_policy_label(config::ClipboardWritePolicy::All),
            "All panes"
        );
        assert_eq!(
            clipboard_write_policy_label(config::ClipboardWritePolicy::Off),
            "Never"
        );
    }

    #[test]
    fn kitty_file_transfer_policy_label_covers_every_variant() {
        assert_eq!(
            kitty_file_transfer_policy_label(config::KittyFileTransferPolicy::Off),
            "Never"
        );
        assert_eq!(
            kitty_file_transfer_policy_label(config::KittyFileTransferPolicy::Ask),
            "Ask first"
        );
    }

    #[test]
    fn kitty_clipboard_read_label_covers_every_variant() {
        assert_eq!(
            kitty_clipboard_read_label(config::KittyClipboardReadPolicy::Ask),
            "Ask unless allowed"
        );
        assert_eq!(
            kitty_clipboard_read_label(config::KittyClipboardReadPolicy::Off),
            "Never"
        );
    }

    #[test]
    fn kitty_file_transmission_label_covers_every_variant() {
        assert_eq!(
            kitty_file_transmission_label(config::KittyFileTransmissionPolicy::Allow),
            "Allow"
        );
        assert_eq!(
            kitty_file_transmission_label(config::KittyFileTransmissionPolicy::Ask),
            "Ask"
        );
        assert_eq!(
            kitty_file_transmission_label(config::KittyFileTransmissionPolicy::Deny),
            "Deny"
        );
    }

    #[test]
    fn program_status_urgency_label_covers_every_variant() {
        assert_eq!(
            program_status_urgency_label(config::ProgramStatusUrgency::Blocked),
            "Blocked"
        );
        assert_eq!(
            program_status_urgency_label(config::ProgramStatusUrgency::BlockedOrError),
            "Blocked or failed"
        );
        assert_eq!(
            program_status_urgency_label(config::ProgramStatusUrgency::Off),
            "Off"
        );
    }

    #[test]
    fn freminal_toast_routing_label_covers_both_variants() {
        assert_eq!(
            freminal_toast_routing_label(config::FreminalToastRouting::Toast),
            "Toast"
        );
        assert_eq!(
            freminal_toast_routing_label(config::FreminalToastRouting::Disabled),
            "Disabled"
        );
    }

    #[test]
    fn notification_settings_persist_through_draft() {
        let mut modal = SettingsModal::new(None);
        let cfg = Config::default();
        modal.open(&cfg, Vec::new());
        modal.draft.notifications.enabled = true;
        modal.draft.notifications.command_finished_template = "{command}".to_owned();
        modal.draft.bell.on_command_finished = true;
        let applied = modal.draft.clone();
        assert!(applied.notifications.enabled);
        assert_eq!(applied.notifications.command_finished_template, "{command}");
        assert!(applied.bell.on_command_finished);
    }

    #[test]
    fn macos_option_as_alt_labels_are_distinct_and_cover_every_choice() {
        let labels: Vec<&str> = MACOS_OPTION_AS_ALT_CHOICES
            .iter()
            .map(|v| macos_option_as_alt_label(*v))
            .collect();
        assert_eq!(
            labels,
            [
                "None (compose characters)",
                "Left Option key",
                "Right Option key",
                "Both Option keys"
            ]
        );
        assert_eq!(
            MACOS_OPTION_AS_ALT_CHOICES[0],
            config::MacosOptionAsAlt::default(),
            "the first choice is the default"
        );
    }

    #[test]
    fn macos_option_as_alt_is_saved_by_apply_and_reloads() {
        let (mut modal, dir) = modal_with_temp_config();
        assert_eq!(
            modal.draft.keyboard.macos_option_as_alt,
            config::MacosOptionAsAlt::None,
            "the draft starts from the committed config"
        );
        modal.draft.keyboard.macos_option_as_alt = config::MacosOptionAsAlt::Both;

        assert_eq!(modal.apply_without_dismissing(), SettingsAction::Applied);

        assert_eq!(
            modal.applied_config().keyboard.macos_option_as_alt,
            config::MacosOptionAsAlt::Both
        );
        let reloaded = config::load_config(Some(&dir.path().join("config.toml")))
            .expect("the saved config loads");
        assert_eq!(
            reloaded.keyboard.macos_option_as_alt,
            config::MacosOptionAsAlt::Both,
            "the value written by Apply is the value read back"
        );
    }

    #[test]
    fn selection_toggles_are_saved_by_apply_and_reload() {
        let (mut modal, dir) = modal_with_temp_config();
        assert!(modal.draft.selection.primary_on_select);
        assert!(modal.draft.selection.middle_click_paste);
        modal.draft.selection.primary_on_select = false;
        modal.draft.selection.middle_click_paste = false;

        assert_eq!(modal.apply_without_dismissing(), SettingsAction::Applied);

        assert!(!modal.applied_config().selection.primary_on_select);
        assert!(!modal.applied_config().selection.middle_click_paste);
        let reloaded = config::load_config(Some(&dir.path().join("config.toml")))
            .expect("the saved config loads");
        assert!(
            !reloaded.selection.primary_on_select,
            "the value written by Apply is the value read back"
        );
        assert!(!reloaded.selection.middle_click_paste);
    }

    #[test]
    fn word_characters_are_saved_by_apply_and_reload() {
        let (mut modal, dir) = modal_with_temp_config();
        assert_eq!(
            modal.draft.selection.word_characters.as_str(),
            "@-./_~?&=%+#"
        );
        modal.draft.selection.word_characters = WordCharacterSet::new(":,\u{2192}");
        modal.draft.selection.word_characters_forward = WordCharacterSet::empty();

        assert_eq!(modal.apply_without_dismissing(), SettingsAction::Applied);

        assert_eq!(
            modal.applied_config().selection.word_characters.as_str(),
            ":,\u{2192}"
        );
        assert!(
            modal
                .applied_config()
                .selection
                .word_characters_forward
                .is_empty()
        );
        let reloaded = config::load_config(Some(&dir.path().join("config.toml")))
            .expect("the saved config loads");
        assert_eq!(reloaded.selection.word_characters.as_str(), ":,\u{2192}");
        assert!(
            reloaded.selection.word_characters_forward.is_empty(),
            "an empty forward set is read back as empty"
        );

        modal.draft.selection.word_characters = WordCharacterSet::empty();
        modal.draft.selection.word_characters_forward = WordCharacterSet::new("-");
        assert_eq!(modal.apply_without_dismissing(), SettingsAction::Applied);
        let reloaded = config::load_config(Some(&dir.path().join("config.toml")))
            .expect("the saved config loads");
        assert!(reloaded.selection.word_characters.is_empty());
        assert_eq!(reloaded.selection.word_characters_forward.as_str(), "-");
    }

    /// Draw the word-character boxes for one frame under `events`, and return
    /// the rect of the text `wanted` when it was painted.
    fn word_frame(
        ctx: &egui::Context,
        modal: &mut SettingsModal,
        events: Vec<egui::Event>,
        wanted: &str,
    ) -> Option<egui::Rect> {
        let raw_input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let output = ctx.run_ui(raw_input, |ui| modal.show_word_characters_fields(ui));
        let found = output
            .shapes
            .iter()
            .find_map(|clipped| find_text(&clipped.shape, wanted));
        output.drop_without_applying_deltas();
        found
    }

    const WORD_LABEL: &str = "Double-click word characters:";
    const FORWARD_LABEL: &str = "Word characters to the right of the click:";

    /// Click into the box drawn to the right of `label`.
    fn focus_word_box(ctx: &egui::Context, modal: &mut SettingsModal, label: &str) {
        let rect = word_frame(ctx, modal, Vec::new(), label)
            .unwrap_or_else(|| panic!("{label:?} is drawn"));
        let pos = egui::pos2(rect.right() + 60.0, rect.center().y);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        word_frame(ctx, modal, vec![egui::Event::PointerMoved(pos)], label);
        word_frame(ctx, modal, vec![button(true)], label);
        word_frame(ctx, modal, vec![button(false)], label);
    }

    /// Select everything in the focused box, so the next text replaces it.
    fn select_all_in_word_box(ctx: &egui::Context, modal: &mut SettingsModal, label: &str) {
        let modifiers = egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        word_frame(
            ctx,
            modal,
            vec![egui::Event::Key {
                key: egui::Key::A,
                physical_key: Some(egui::Key::A),
                pressed: true,
                repeat: false,
                modifiers,
            }],
            label,
        );
    }

    #[test]
    fn typing_in_the_word_character_boxes_sets_the_draft() {
        let mut modal = SettingsModal::new(None);
        let ctx = egui::Context::default();

        focus_word_box(&ctx, &mut modal, WORD_LABEL);
        select_all_in_word_box(&ctx, &mut modal, WORD_LABEL);
        word_frame(
            &ctx,
            &mut modal,
            vec![egui::Event::Text("\u{2192}".to_owned())],
            WORD_LABEL,
        );
        assert_eq!(modal.draft.selection.word_characters.as_str(), "\u{2192}");

        focus_word_box(&ctx, &mut modal, FORWARD_LABEL);
        word_frame(
            &ctx,
            &mut modal,
            vec![egui::Event::Text("-".to_owned())],
            FORWARD_LABEL,
        );
        assert_eq!(modal.draft.selection.word_characters_forward.as_str(), "-");
    }

    #[test]
    fn a_repeat_typed_in_a_box_is_kept_in_the_box_and_dropped_from_the_draft() {
        let mut modal = SettingsModal::new(None);
        let ctx = egui::Context::default();

        focus_word_box(&ctx, &mut modal, WORD_LABEL);
        select_all_in_word_box(&ctx, &mut modal, WORD_LABEL);
        word_frame(
            &ctx,
            &mut modal,
            vec![egui::Event::Text("aab".to_owned())],
            WORD_LABEL,
        );

        assert_eq!(modal.word_characters_text, "aab");
        assert_eq!(modal.draft.selection.word_characters.as_str(), "ab");
    }

    #[test]
    fn frames_over_an_unchanged_over_cap_box_leave_it_and_the_draft_alone() {
        let over_cap: String = ('\u{4E00}'..)
            .take(WordCharacterSet::MAX_CHARACTERS + 10)
            .collect();
        let mut modal = SettingsModal::new(None);
        let ctx = egui::Context::default();
        focus_word_box(&ctx, &mut modal, WORD_LABEL);
        select_all_in_word_box(&ctx, &mut modal, WORD_LABEL);
        word_frame(
            &ctx,
            &mut modal,
            vec![egui::Event::Text(over_cap.clone())],
            WORD_LABEL,
        );
        let draft = modal.draft.selection.word_characters.clone();
        assert_eq!(
            draft.as_str().chars().count(),
            WordCharacterSet::MAX_CHARACTERS
        );
        assert_eq!(modal.word_characters_text, over_cap);

        for _ in 0..5 {
            word_frame(&ctx, &mut modal, Vec::new(), WORD_LABEL);
        }

        assert_eq!(
            modal.word_characters_text, over_cap,
            "the box is not rewritten"
        );
        assert_eq!(modal.draft.selection.word_characters, draft);
        assert_eq!(modal.word_characters_synced.as_ref(), Some(&draft));
    }

    #[test]
    fn reopening_shows_the_saved_normalised_word_characters() {
        let (mut modal, _dir) = modal_with_temp_config();
        let ctx = egui::Context::default();
        focus_word_box(&ctx, &mut modal, WORD_LABEL);
        select_all_in_word_box(&ctx, &mut modal, WORD_LABEL);
        word_frame(
            &ctx,
            &mut modal,
            vec![egui::Event::Text("aab".to_owned())],
            WORD_LABEL,
        );
        assert_eq!(modal.word_characters_text, "aab");
        assert_eq!(modal.apply_without_dismissing(), SettingsAction::Applied);

        let saved = modal.applied_config().clone();
        modal.open(&saved, Vec::new());
        word_frame(&ctx, &mut modal, Vec::new(), WORD_LABEL);

        assert_eq!(modal.word_characters_text, "ab");
    }

    #[test]
    fn restoring_defaults_and_reloading_refill_the_word_character_boxes() {
        let mut modal = SettingsModal::new(None);
        let ctx = egui::Context::default();
        focus_word_box(&ctx, &mut modal, WORD_LABEL);
        select_all_in_word_box(&ctx, &mut modal, WORD_LABEL);
        // Typing the draft's own set leaves `synced` equal to the draft, so
        // only the reset can bring the text back.
        word_frame(
            &ctx,
            &mut modal,
            vec![egui::Event::Text("zz".to_owned())],
            WORD_LABEL,
        );
        assert_eq!(modal.word_characters_text, "zz");

        modal.reset_draft_to_defaults();
        word_frame(&ctx, &mut modal, Vec::new(), WORD_LABEL);
        assert_eq!(modal.word_characters_text, "@-./_~?&=%+#");

        modal.word_characters_text = "typed".to_owned();
        modal.sync_from_config(&Config::default());
        word_frame(&ctx, &mut modal, Vec::new(), WORD_LABEL);
        assert_eq!(modal.word_characters_text, "@-./_~?&=%+#");
    }

    #[test]
    fn an_over_cap_box_shows_a_note_with_the_limit_and_a_short_one_does_not() {
        let note = format!(
            "Only the first {} distinct characters are used.",
            WordCharacterSet::MAX_CHARACTERS
        );
        let over_cap: String = ('\u{4E00}'..)
            .take(WordCharacterSet::MAX_CHARACTERS + 1)
            .collect();
        let mut modal = SettingsModal::new(None);
        let ctx = egui::Context::default();
        focus_word_box(&ctx, &mut modal, WORD_LABEL);
        select_all_in_word_box(&ctx, &mut modal, WORD_LABEL);

        word_frame(
            &ctx,
            &mut modal,
            vec![egui::Event::Text("ab".to_owned())],
            WORD_LABEL,
        );
        assert!(word_frame(&ctx, &mut modal, Vec::new(), &note).is_none());

        select_all_in_word_box(&ctx, &mut modal, WORD_LABEL);
        word_frame(
            &ctx,
            &mut modal,
            vec![egui::Event::Text(over_cap)],
            WORD_LABEL,
        );
        assert!(word_frame(&ctx, &mut modal, Vec::new(), &note).is_some());
    }

    #[test]
    fn a_draft_changed_under_the_word_character_boxes_shows_in_them() {
        let mut modal = SettingsModal::new(None);
        let ctx = egui::Context::default();
        word_frame(&ctx, &mut modal, Vec::new(), WORD_LABEL);
        assert_eq!(modal.word_characters_text, "@-./_~?&=%+#");
        assert_eq!(modal.word_characters_forward_text, "");

        // A reload brings both in, an empty main set and a non-ASCII one.
        modal.sync_from_config(&{
            let mut config = Config::default();
            config.selection.word_characters = WordCharacterSet::empty();
            config.selection.word_characters_forward = WordCharacterSet::new("-\u{2192}");
            config
        });
        word_frame(&ctx, &mut modal, Vec::new(), WORD_LABEL);
        assert_eq!(modal.word_characters_text, "");
        assert_eq!(modal.word_characters_forward_text, "-\u{2192}");

        // Restoring defaults puts the defaults back.
        modal.sync_from_config(&Config::default());
        word_frame(&ctx, &mut modal, Vec::new(), WORD_LABEL);
        assert_eq!(modal.word_characters_text, "@-./_~?&=%+#");
        assert_eq!(modal.word_characters_forward_text, "");
    }

    #[test]
    fn opening_the_modal_fills_the_word_character_boxes_from_the_config() {
        let mut modal = SettingsModal::new(None);
        let mut config = Config::default();
        config.selection.word_characters = WordCharacterSet::new(":");
        modal.open(&config, Vec::new());
        let ctx = egui::Context::default();

        word_frame(&ctx, &mut modal, Vec::new(), WORD_LABEL);

        assert_eq!(modal.word_characters_text, ":");
    }

    #[test]
    fn progress_enabled_persists_through_draft() {
        let mut modal = SettingsModal::new(None);
        let cfg = Config::default();
        modal.open(&cfg, Vec::new());
        assert!(modal.draft.progress.enabled, "default is enabled");
        modal.draft.progress.enabled = false;
        let applied = modal.draft.clone();
        assert!(!applied.progress.enabled);
    }

    #[test]
    fn test_notification_button_sets_pending_flag() {
        let mut modal = SettingsModal::new(None);
        let cfg = Config::default();
        modal.open(&cfg, Vec::new());
        assert!(!modal.pending_test_notification);
        // Simulate the button click side-effect.
        modal.pending_test_notification = true;
        let preview_before = modal.visual_preview();
        assert_eq!(
            modal.resolve_frame_action(SettingsAction::None, &preview_before),
            SettingsAction::TestNotification
        );
        assert!(!modal.pending_test_notification);
    }

    /// An edit and a Test Paste click in the same frame: the edit is
    /// previewed first and the click is delivered by the following frame.
    #[test]
    fn edit_and_test_paste_click_in_one_frame_previews_the_edit() {
        let mut modal = SettingsModal::new(None);
        modal.open(&Config::default(), Vec::new());

        let preview_before = VisualPreview::from_config(&modal.draft);
        modal.draft.ui.background_opacity =
            (modal.draft.ui.background_opacity - 0.25).clamp(0.0, 1.0);
        modal.pending_test_paste = true;

        let first = modal.resolve_frame_action(SettingsAction::None, &preview_before);
        let expected = VisualPreview::from_config(&modal.draft);
        assert_eq!(
            first,
            SettingsAction::Preview(expected, PreviewTrigger::Edit)
        );
        assert!(modal.has_pending_click(), "the click must not be dropped");

        // Next frame samples its baseline from the already-edited draft.
        let preview_before = VisualPreview::from_config(&modal.draft);
        let second = modal.resolve_frame_action(SettingsAction::None, &preview_before);
        assert_eq!(second, SettingsAction::TestPaste);
        assert!(!modal.has_pending_click());
    }

    #[test]
    fn edit_and_test_notification_click_in_one_frame_previews_the_edit() {
        let mut modal = SettingsModal::new(None);
        modal.open(&Config::default(), Vec::new());

        let preview_before = VisualPreview::from_config(&modal.draft);
        modal.draft.ui.background_opacity =
            (modal.draft.ui.background_opacity - 0.25).clamp(0.0, 1.0);
        modal.pending_test_notification = true;

        assert!(matches!(
            modal.resolve_frame_action(SettingsAction::None, &preview_before),
            SettingsAction::Preview(_, PreviewTrigger::Edit)
        ));
        let preview_before = VisualPreview::from_config(&modal.draft);
        assert_eq!(
            modal.resolve_frame_action(SettingsAction::None, &preview_before),
            SettingsAction::TestNotification
        );
    }

    #[test]
    fn edit_and_delete_layout_click_in_one_frame_previews_the_edit() {
        let mut modal = SettingsModal::new(None);
        modal.open(&Config::default(), Vec::new());

        let path = std::path::PathBuf::from("layout.toml");
        let preview_before = VisualPreview::from_config(&modal.draft);
        modal.draft.ui.background_opacity =
            (modal.draft.ui.background_opacity - 0.25).clamp(0.0, 1.0);
        modal.pending_delete_layout = Some(path.clone());

        assert!(matches!(
            modal.resolve_frame_action(SettingsAction::None, &preview_before),
            SettingsAction::Preview(_, PreviewTrigger::Edit)
        ));
        let preview_before = VisualPreview::from_config(&modal.draft);
        assert_eq!(
            modal.resolve_frame_action(SettingsAction::None, &preview_before),
            SettingsAction::DeleteLayout(path)
        );
    }

    /// An edit, a held-back click and a close in one frame: the revert is the
    /// frame's action and the click is dropped, not left pending.
    #[test]
    fn closing_in_the_frame_of_an_edit_and_a_click_reverts_and_drops_the_click() {
        let mut modal = SettingsModal::new(None);
        modal.open(&Config::default(), Vec::new());

        let preview_before = VisualPreview::from_config(&modal.draft);
        modal.draft.ui.background_opacity =
            (modal.draft.ui.background_opacity - 0.25).clamp(0.0, 1.0);
        modal.pending_test_notification = true;
        modal.pending_test_paste = true;
        modal.pending_delete_layout = Some(std::path::PathBuf::from("layout.toml"));
        modal.is_open = false;

        assert_eq!(
            modal.resolve_frame_action(SettingsAction::None, &preview_before),
            SettingsAction::Preview(modal.committed_preview.clone(), PreviewTrigger::Revert)
        );
        assert!(
            !modal.has_pending_click(),
            "the click is dropped explicitly"
        );
    }

    /// Apply and a click in one frame, session still open (Apply button):
    /// `Applied` is returned, the click is delivered by the next frame.
    #[test]
    fn apply_and_a_click_in_one_frame_returns_applied_then_the_click() {
        let mut modal = SettingsModal::new(None);
        modal.open(&Config::default(), Vec::new());
        let preview_before = VisualPreview::from_config(&modal.draft);
        modal.pending_test_notification = true;

        assert_eq!(
            modal.resolve_frame_action(SettingsAction::Applied, &preview_before),
            SettingsAction::Applied
        );
        assert!(modal.has_pending_click(), "the click is held back");

        assert_eq!(
            modal.resolve_frame_action(SettingsAction::None, &preview_before),
            SettingsAction::TestNotification
        );
        assert!(!modal.has_pending_click());
    }

    /// Apply that also closes the session (OK button) with a click in the same
    /// frame: `Applied` is returned and the click is dropped, not left pending.
    #[test]
    fn apply_that_closes_the_session_returns_applied_and_drops_the_click() {
        let mut modal = SettingsModal::new(None);
        modal.open(&Config::default(), Vec::new());
        let preview_before = VisualPreview::from_config(&modal.draft);
        modal.pending_delete_layout = Some(std::path::PathBuf::from("layout.toml"));
        modal.pending_test_paste = true;
        modal.is_open = false;

        assert_eq!(
            modal.resolve_frame_action(SettingsAction::Applied, &preview_before),
            SettingsAction::Applied
        );
        assert!(!modal.has_pending_click());
    }

    /// A click with no edit in the same frame is delivered immediately.
    #[test]
    fn click_without_edit_is_delivered_immediately() {
        let mut modal = SettingsModal::new(None);
        modal.open(&Config::default(), Vec::new());

        let preview_before = VisualPreview::from_config(&modal.draft);
        modal.pending_test_paste = true;
        assert_eq!(
            modal.resolve_frame_action(SettingsAction::None, &preview_before),
            SettingsAction::TestPaste
        );
    }

    /// Opening a new session discards a click held back by the previous one.
    #[test]
    fn open_discards_a_held_back_click() {
        let mut modal = SettingsModal::new(None);
        modal.open(&Config::default(), Vec::new());
        modal.pending_test_paste = true;
        modal.pending_test_notification = true;
        modal.pending_delete_layout = Some(std::path::PathBuf::from("layout.toml"));
        modal.open(&Config::default(), Vec::new());
        assert!(!modal.has_pending_click());
    }

    #[test]
    fn test_paste_button_sets_pending_flag() {
        let mut modal = SettingsModal::new(None);
        let cfg = Config::default();
        modal.open(&cfg, Vec::new());
        assert!(!modal.pending_test_paste);
        // Simulate the button click side-effect.
        modal.pending_test_paste = true;
        let preview_before = modal.visual_preview();
        assert_eq!(
            modal.resolve_frame_action(SettingsAction::None, &preview_before),
            SettingsAction::TestPaste
        );
        assert!(!modal.pending_test_paste);
    }

    #[test]
    fn draft_paste_guard_reflects_edits() {
        let mut modal = SettingsModal::new(None);
        let cfg = Config::default();
        modal.open(&cfg, Vec::new());
        assert!(modal.draft_paste_guard().enabled);
        // Edits to the draft are visible through the accessor used by the
        // "Test Paste" dispatch.
        modal.draft.paste_guard.enabled = false;
        modal.draft.paste_guard.pattern_list = vec![r"\bgit\s+push\b".to_owned()];
        assert!(!modal.draft_paste_guard().enabled);
        assert_eq!(
            modal.draft_paste_guard().pattern_list,
            vec![r"\bgit\s+push\b"]
        );
    }

    #[test]
    fn draft_active_theme_follows_draft_edits() {
        // The settings window styles its own chrome from this accessor so a
        // theme picked in the dropdown previews live (before Apply). It must
        // reflect unsaved draft edits, honour the mode, and the OS colour-scheme arg.
        let mut modal = SettingsModal::new(None);
        let cfg = Config::default();
        modal.open(&cfg, Vec::new());

        // Defaults: dark mode in light/dark resolves to the dark/light name.
        assert_eq!(modal.draft.theme.mode, ThemeMode::Dark);
        assert_eq!(
            modal.draft_active_theme(ColorScheme::Dark).slug,
            "catppuccin-mocha"
        );

        // Editing the draft dark theme is reflected immediately.
        modal.draft.theme.dark_name = "dracula".to_string();
        assert_eq!(modal.draft_active_theme(ColorScheme::Dark).slug, "dracula");

        // In Light mode the light name wins regardless of the OS colour-scheme arg.
        modal.draft.theme.mode = ThemeMode::Light;
        modal.draft.theme.light_name = "catppuccin-latte".to_string();
        assert_eq!(
            modal.draft_active_theme(ColorScheme::Dark).slug,
            "catppuccin-latte"
        );
        assert_eq!(
            modal.draft_active_theme(ColorScheme::Light).slug,
            "catppuccin-latte"
        );

        // In Auto mode the OS colour-scheme arg selects the dark vs light name.
        modal.draft.theme.mode = ThemeMode::Auto;
        assert_eq!(modal.draft_active_theme(ColorScheme::Dark).slug, "dracula");
        assert_eq!(
            modal.draft_active_theme(ColorScheme::Light).slug,
            "catppuccin-latte"
        );
    }

    #[test]
    fn open_with_managed_by_sets_read_only_reason() {
        let mut modal = SettingsModal::new(None);
        let live = Config {
            managed_by: Some("home-manager".to_string()),
            ..Config::default()
        };
        modal.open(&live, Vec::new());

        assert!(modal.is_open);
        assert!(modal.read_only_reason.is_some());
        let reason = modal.read_only_reason.as_ref().unwrap();
        assert!(
            reason.contains("home-manager"),
            "banner should mention the manager: {reason}"
        );
    }

    #[test]
    fn open_without_managed_by_writable_config_is_not_read_only() {
        // Use a writable temp file as the config path so the writability
        // check passes.
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "version = 1\n").unwrap();

        let mut modal = SettingsModal::new(Some(path));
        let live = Config::default();
        modal.open(&live, Vec::new());

        assert!(modal.is_open);
        assert!(
            modal.read_only_reason.is_none(),
            "should not be read-only for a writable config"
        );
    }

    #[cfg(unix)]
    #[test]
    fn open_with_readonly_config_file_sets_read_only_reason() {
        use std::os::unix::fs::PermissionsExt;

        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("readonly.toml");
        std::fs::write(&path, "version = 1\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();

        let mut modal = SettingsModal::new(Some(path));
        let live = Config::default();
        modal.open(&live, Vec::new());

        assert!(modal.is_open);
        assert!(
            modal.read_only_reason.is_some(),
            "should be read-only for a non-writable config file"
        );
        let reason = modal.read_only_reason.as_ref().unwrap();
        assert!(
            reason.contains("read-only"),
            "banner should mention read-only: {reason}"
        );
    }

    #[test]
    fn open_stores_monospace_families() {
        let mut modal = SettingsModal::new(None);
        let live = Config::default();
        let families = vec![
            "Courier New".to_string(),
            "Fira Code".to_string(),
            "JetBrains Mono".to_string(),
        ];
        modal.open(&live, families.clone());

        assert_eq!(modal.monospace_families, families);
    }

    #[test]
    fn sync_from_config_updates_draft_and_committed_preview() {
        let mut modal = SettingsModal::new(None);
        // Seed the modal with an initial config via open() so committed_preview
        // is initialised.
        let initial = Config::default();
        modal.open(&initial, Vec::new());
        let initial_opacity = modal.committed_preview.background_opacity;

        // Build a mutated config and sync.  Use a distinguishable opacity
        // and theme slug so we can verify the draft updates.
        let mut reloaded = Config::default();
        reloaded.ui.background_opacity = (initial_opacity - 0.5).clamp(0.0, 1.0);
        modal.sync_from_config(&reloaded);

        assert!(
            (modal.draft.ui.background_opacity - reloaded.ui.background_opacity).abs()
                < f32::EPSILON
        );
        assert_eq!(
            modal.committed_preview,
            VisualPreview::from_config(&reloaded)
        );
    }

    #[test]
    fn is_dirty_false_after_open_and_true_after_edit() {
        let mut modal = SettingsModal::new(None);
        let live = Config::default();
        modal.open(&live, Vec::new());

        assert!(
            !modal.is_dirty(),
            "freshly-opened modal should match its baseline"
        );

        // Mutate the draft — any change should flip the dirty flag.
        modal.draft.ui.background_opacity =
            (modal.draft.ui.background_opacity - 0.25).clamp(0.0, 1.0);
        assert!(modal.is_dirty(), "edited draft should be dirty");
    }

    // ── Shortcuts ───────────────────────────────────────────

    /// Every text the Keybindings tab paints for one frame, as its string,
    /// rect and number of laid-out lines. The screen is tall enough for the
    /// whole table.
    fn keybindings_frame(
        ctx: &egui::Context,
        modal: &mut SettingsModal,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Rect, usize)> {
        keybindings_frame_holding(ctx, modal, egui::Modifiers::NONE, events)
    }

    /// [`keybindings_frame`] with `held` as the modifiers down.
    fn keybindings_frame_holding(
        ctx: &egui::Context,
        modal: &mut SettingsModal,
        held: egui::Modifiers,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Rect, usize)> {
        fn collect(shape: &egui::epaint::Shape, into: &mut Vec<(String, egui::Rect, usize)>) {
            match shape {
                egui::epaint::Shape::Text(text) => into.push((
                    text.galley.text().to_owned(),
                    text.visual_bounding_rect(),
                    text.galley.rows.len(),
                )),
                egui::epaint::Shape::Vec(shapes) => {
                    for inner in shapes {
                        collect(inner, into);
                    }
                }
                _ => {}
            }
        }

        // egui learns what is held from this event, as egui-winit sends it.
        let events = std::iter::once(egui::Event::ModifiersChanged(held))
            .chain(events)
            .collect();
        let raw_input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 8000.0),
            )),
            ..Default::default()
        };
        let output = ctx.run_ui(raw_input, |ui| modal.show_keybindings_tab(ui));
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut texts);
        }
        output.drop_without_applying_deltas();
        texts
    }

    /// The text of the shortcut button in the row of `action`.
    fn drawn_shortcut(modal: &mut SettingsModal, action: KeyAction) -> String {
        let ctx = egui::Context::default();
        // A grid's first frame only measures it.
        keybindings_frame(&ctx, modal, Vec::new());
        let texts = keybindings_frame(&ctx, modal, Vec::new());
        let (_, label, _) = texts
            .iter()
            .find(|(text, ..)| *text == action.display_label())
            .unwrap_or_else(|| panic!("the row of {} is drawn", action.name()));
        let row: Vec<_> = texts
            .iter()
            .filter(|(text, rect, _)| {
                (rect.center().y - label.center().y).abs() < 6.0
                    && *text != action.display_label()
                    && text != "X"
            })
            .collect();
        assert_eq!(row.len(), 1, "one shortcut text in the row: {row:?}");
        let (text, _, lines) = row[0];
        assert_eq!(*lines, 1, "{text:?} is drawn on one line");
        text.clone()
    }

    fn modal_with_keybindings(entries: &[(&str, &str)]) -> SettingsModal {
        let mut modal = SettingsModal::new(None);
        for (name, combo) in entries {
            modal.draft.keybindings.overrides.insert(
                (*name).to_string(),
                ShortcutSetting::One((*combo).to_string()),
            );
        }
        modal
    }

    #[test]
    fn a_configured_shortcut_is_drawn_without_the_default() {
        let mut modal = modal_with_keybindings(&[("new_tab", "Ctrl+Alt+F12")]);
        assert_eq!(
            drawn_shortcut(&mut modal, KeyAction::NewTab),
            "Ctrl+Alt+F12"
        );
    }

    /// The row says what is bound, not what the file asks for.
    #[test]
    fn a_configured_shortcut_that_another_action_won_is_drawn_unbound() {
        let mut modal =
            modal_with_keybindings(&[("new_tab", "Ctrl+Alt+F12"), ("close_tab", "Ctrl+Alt+F12")]);
        assert_eq!(drawn_shortcut(&mut modal, KeyAction::NewTab), "unbound");
        assert_eq!(
            drawn_shortcut(&mut modal, KeyAction::CloseTab),
            "Ctrl+Alt+F12"
        );
    }

    #[test]
    fn every_bound_combo_of_an_action_is_drawn() {
        let mut modal = modal_with_keybindings(&[]);
        let text = drawn_shortcut(&mut modal, KeyAction::ZoomIn);
        let mut combos: Vec<&str> = text.split(", ").collect();
        combos.sort_unstable();
        assert_eq!(combos, ["Ctrl+Equals", "Ctrl+Plus"]);
    }

    fn shortcut_list(combos: &[&str]) -> ShortcutSetting {
        ShortcutSetting::Several(combos.iter().map(|c| (*c).to_string()).collect())
    }

    #[test]
    fn every_combo_of_a_configured_list_is_drawn() {
        let mut modal = modal_with_keybindings(&[]);
        modal.draft.keybindings.overrides.insert(
            "copy".to_string(),
            shortcut_list(&["Ctrl+Alt+F12", "Ctrl+Alt+F11"]),
        );
        assert_eq!(
            drawn_shortcut(&mut modal, KeyAction::Copy),
            "Ctrl+Alt+F11, Ctrl+Alt+F12"
        );
    }

    #[test]
    fn recording_over_lists_takes_only_that_combo_and_replaces_the_recorded_list() {
        let mut modal = modal_with_keybindings(&[]);
        for (name, combos) in [
            ("close_tab", ["Ctrl+Alt+F12", "Ctrl+Alt+F11"]),
            ("new_tab", ["Ctrl+Alt+F12", "Ctrl+Alt+F10"]),
            ("paste", ["Ctrl+Alt+F9", "Ctrl+Alt+F8"]),
        ] {
            modal
                .draft
                .keybindings
                .overrides
                .insert(name.to_string(), shortcut_list(&combos));
        }
        record_through_the_tab(&mut modal, KeyAction::Paste, egui::Key::F12, CTRL_ALT);
        for (action, drawn) in [
            (KeyAction::Paste, "Ctrl+Alt+F12"),
            (KeyAction::CloseTab, "Ctrl+Alt+F11"),
            (KeyAction::NewTab, "Ctrl+Alt+F10"),
        ] {
            assert_eq!(drawn_shortcut(&mut modal, action), drawn);
        }
    }

    #[test]
    fn a_long_pair_of_combos_is_drawn_inside_the_button() {
        fn shapes(
            shape: &egui::epaint::Shape,
            texts: &mut Vec<(String, egui::Rect, usize, bool)>,
            rects: &mut Vec<egui::Rect>,
        ) {
            match shape {
                egui::epaint::Shape::Text(text) => texts.push((
                    text.galley.text().to_owned(),
                    text.visual_bounding_rect(),
                    text.galley.rows.len(),
                    text.galley.elided,
                )),
                egui::epaint::Shape::Rect(rect) => rects.push(rect.rect),
                egui::epaint::Shape::Vec(inner) => {
                    for shape in inner {
                        shapes(shape, texts, rects);
                    }
                }
                _ => {}
            }
        }

        let action = KeyAction::ZoomIn;
        let mut modal = SettingsModal::new(None);
        modal.draft.keybindings.overrides.insert(
            action.name().to_string(),
            shortcut_list(&["Ctrl+Shift+Alt+Backspace", "Ctrl+Shift+Alt+PageDown"]),
        );
        let map = modal.draft.build_binding_map().expect("binding map");
        let wanted = shortcut_text(&map, action);
        assert!(wanted.contains(", "), "both are bound: {wanted}");
        let ctx = egui::Context::default();
        let mut texts = Vec::new();
        let mut rects = Vec::new();
        // A grid's first frame only measures it.
        for _ in 0..3 {
            let raw_input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(raw_input, |ui| {
                egui::Grid::new("one_row").num_columns(3).show(ui, |ui| {
                    modal.show_keybinding_row(ui, action, &map);
                });
            });
            texts.clear();
            rects.clear();
            for clipped in &output.shapes {
                shapes(&clipped.shape, &mut texts, &mut rects);
            }
            output.drop_without_applying_deltas();
        }

        let (_, text, lines, elided) = texts
            .iter()
            .find(|(text, ..)| *text == wanted)
            .expect("the combos are drawn");
        assert_eq!(*lines, 1);
        assert!(!elided, "the combos are cut short");
        // The narrowest frame under the middle of the text is the button's.
        let button = rects
            .iter()
            .filter(|rect| rect.contains(text.center()))
            .min_by(|a, b| a.width().total_cmp(&b.width()))
            .expect("the button's frame is drawn");
        assert!(
            button.contains_rect(*text),
            "text {text:?} spills out of the button {button:?}"
        );
    }

    #[test]
    fn the_tabs_page_shortcut_shows_every_bound_combo_or_unbound() {
        let mut map = BindingMap::empty();
        let action = KeyAction::ToggleBroadcastInput;
        assert_eq!(shortcut_text(&map, action), "unbound");
        for combo in ["Ctrl+Alt+K", "Ctrl+Alt+J"] {
            map.bind(combo.parse().expect("combo"), action);
        }
        assert_eq!(shortcut_text(&map, action), "Ctrl+Alt+J, Ctrl+Alt+K");
    }

    /// Record `combo` for `action` as a user does: press it while the tab is
    /// recording, then click Accept. Returns the texts of the confirm dialog.
    fn record_through_the_tab(
        modal: &mut SettingsModal,
        action: KeyAction,
        key: egui::Key,
        modifiers: egui::Modifiers,
    ) -> Vec<String> {
        let press = egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        };
        record_event_through_the_tab(modal, action, press, modifiers)
    }

    /// [`record_through_the_tab`] for any event, with `held` down.
    fn record_event_through_the_tab(
        modal: &mut SettingsModal,
        action: KeyAction,
        event: egui::Event,
        held: egui::Modifiers,
    ) -> Vec<String> {
        record_with_records_through_the_tab(modal, action, event, held, Vec::new())
    }

    /// [`record_event_through_the_tab`] with the key records of its frame.
    fn record_with_records_through_the_tab(
        modal: &mut SettingsModal,
        action: KeyAction,
        event: egui::Event,
        held: egui::Modifiers,
        records: Vec<KeyRecord>,
    ) -> Vec<String> {
        let ctx = egui::Context::default();
        modal.start_recording(action);
        keybindings_frame(&ctx, modal, Vec::new());
        for record in records {
            modal.note_key_record(record);
        }
        keybindings_frame_holding(&ctx, modal, held, vec![event]);
        // The dialog's first frame only measures it.
        keybindings_frame(&ctx, modal, Vec::new());
        let texts = keybindings_frame(&ctx, modal, Vec::new());
        let accept = texts
            .iter()
            .find(|(text, ..)| text == "Accept")
            .expect("the confirm dialog is drawn")
            .1
            .center();
        let button = |pressed| egui::Event::PointerButton {
            pos: accept,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        keybindings_frame(&ctx, modal, vec![egui::Event::PointerMoved(accept)]);
        keybindings_frame(&ctx, modal, vec![button(true)]);
        keybindings_frame(&ctx, modal, vec![button(false)]);
        assert!(matches!(modal.key_recording, KeyRecordingState::Idle));
        texts.into_iter().map(|(text, ..)| text).collect()
    }

    const CTRL_ALT: egui::Modifiers = egui::Modifiers {
        ctrl: true,
        alt: true,
        ..egui::Modifiers::NONE
    };

    /// Unbinding only the action that holds the combo would hand it to the
    /// next one that lists it.
    #[test]
    fn recording_takes_the_combo_from_every_action_that_lists_it() {
        let mut modal = modal_with_keybindings(&[
            ("close_tab", "Ctrl+Alt+F12"),
            ("New_Tab", "control+alt+f12"),
        ]);
        record_through_the_tab(&mut modal, KeyAction::Paste, egui::Key::F12, CTRL_ALT);
        assert_eq!(drawn_shortcut(&mut modal, KeyAction::Paste), "Ctrl+Alt+F12");
        assert_eq!(drawn_shortcut(&mut modal, KeyAction::CloseTab), "unbound");
        assert_eq!(drawn_shortcut(&mut modal, KeyAction::NewTab), "unbound");
    }

    fn held(ctrl: ModifierSide, shift: ModifierSide) -> SideModifiers {
        SideModifiers {
            control: ctrl,
            shift,
            ..SideModifiers::default()
        }
    }

    /// The record of the press of `key` with `sides` held that made the
    /// clipboard event of a recording frame, which follows the modifiers'.
    fn clipboard_record(key: Key, clipboard: ClipboardEvent, sides: SideModifiers) -> KeyRecord {
        KeyRecord {
            physical_key: PhysicalKey::Code(KeyCode::KeyC),
            location: KeyLocation::Standard,
            logical_key: key.clone(),
            key_without_modifiers: key,
            text: None,
            text_with_all_modifiers: None,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides,
            emitted: EmittedEvents {
                clipboard: Some((clipboard, EventIndex::new(1))),
                ..EmittedEvents::default()
            },
            queued_at: EventIndex::new(1),
        }
    }

    fn egui_held(sides: SideModifiers) -> egui::Modifiers {
        egui::Modifiers {
            ctrl: sides.control.is_held(),
            command: sides.control.is_held(),
            shift: sides.shift.is_held(),
            ..egui::Modifiers::NONE
        }
    }

    #[test]
    fn a_copy_or_cut_event_records_the_key_that_made_it() {
        use ClipboardEvent::{Copy, Cut};
        use ModifierSide::{Left, None as Up};

        let letter = |c: &str| Key::Character(c.into());
        let insert = Key::Named(NamedKey::Insert);
        let delete = Key::Named(NamedKey::Delete);
        for (key, clipboard, sides, combo) in [
            (letter("c"), Copy, held(Left, Up), "Ctrl+C"),
            (letter("x"), Cut, held(Left, Up), "Ctrl+X"),
            (insert, Copy, held(Left, Up), "Ctrl+Insert"),
            (delete.clone(), Cut, held(Up, Left), "Shift+Delete"),
            (delete, Cut, held(Left, Left), "Ctrl+Shift+Delete"),
        ] {
            let event = match clipboard {
                Copy => egui::Event::Copy,
                _ => egui::Event::Cut,
            };
            let mut modal = modal_with_keybindings(&[]);
            record_with_records_through_the_tab(
                &mut modal,
                KeyAction::NewTab,
                event,
                egui_held(sides),
                vec![clipboard_record(key, clipboard, sides)],
            );
            assert_eq!(drawn_shortcut(&mut modal, KeyAction::NewTab), combo);
        }
    }

    /// With no record, or from the keyboard's own Copy key, there is no
    /// combination to offer.
    #[test]
    fn a_copy_event_with_no_key_to_name_records_nothing() {
        let sides = held(ModifierSide::Left, ModifierSide::None);
        let copy_key = clipboard_record(Key::Named(NamedKey::Copy), ClipboardEvent::Copy, sides);
        for records in [Vec::new(), vec![copy_key]] {
            let mut modal = modal_with_keybindings(&[]);
            modal.start_recording(KeyAction::NewTab);
            let ctx = egui::Context::default();
            for record in records {
                modal.note_key_record(record);
            }
            keybindings_frame_holding(&ctx, &mut modal, egui_held(sides), vec![egui::Event::Copy]);
            assert!(matches!(
                modal.key_recording,
                KeyRecordingState::Recording { .. }
            ));
        }
    }

    #[test]
    fn a_frame_on_another_tab_drops_the_key_records() {
        let mut modal = modal_with_keybindings(&[]);
        modal.open(&Config::default(), Vec::new());
        modal.start_recording(KeyAction::NewTab);
        modal.note_key_record(clipboard_record(
            Key::Named(NamedKey::Insert),
            ClipboardEvent::Copy,
            SideModifiers::default(),
        ));
        assert_eq!(modal.waiting_key_records(), 1);
        let ctx = egui::Context::default();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            modal.show_standalone(ui.ctx());
        });
        output.drop_without_applying_deltas();
        assert_eq!(modal.waiting_key_records(), 0);
    }

    #[test]
    fn the_confirm_dialog_names_the_shortcuts_the_action_will_lose() {
        let mut modal = modal_with_keybindings(&[]);
        let texts = record_through_the_tab(&mut modal, KeyAction::ZoomIn, egui::Key::F12, CTRL_ALT);
        assert!(
            texts
                .iter()
                .any(|text| text == "Zoom In will no longer use Ctrl+Plus, Ctrl+Equals."),
            "{texts:?}"
        );

        // With one shortcut there is nothing to add to the heading.
        let mut modal = modal_with_keybindings(&[]);
        let texts = record_through_the_tab(&mut modal, KeyAction::NewTab, egui::Key::F12, CTRL_ALT);
        assert!(
            !texts.iter().any(|text| text.contains("will no longer use")),
            "{texts:?}"
        );
    }

    #[test]
    fn the_confirm_dialog_with_a_long_list_stays_on_screen() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 480.0));
        let mut modal = modal_with_keybindings(&[]);
        modal.draft.keybindings.overrides.insert(
            "copy".to_string(),
            shortcut_list(&[
                "Ctrl+Shift+Alt+Backspace",
                "Ctrl+Shift+Alt+PageDown",
                "Ctrl+Shift+Alt+PageUp",
                "Ctrl+Shift+Alt+Insert",
            ]),
        );
        modal.key_recording = KeyRecordingState::Confirming {
            action: KeyAction::Copy,
            combo: "Ctrl+Alt+F12".parse().expect("combo"),
            conflicts: Vec::new(),
        };
        let ctx = egui::Context::default();
        let mut shown = Vec::new();
        // The dialog's first frame only measures it.
        for _ in 0..3 {
            let raw_input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let output = ctx.run_ui(raw_input, |ui| modal.show_keybindings_tab(ui));
            shown = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::epaint::Shape::Text(text) => {
                        Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
                    }
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
        }
        for start in ["Assign ", "Copy will no longer use ", "Accept", "Cancel"] {
            let (text, rect) = shown
                .iter()
                .find(|(text, _)| text.starts_with(start))
                .unwrap_or_else(|| panic!("{start:?} is drawn: {shown:?}"));
            assert!(screen.contains_rect(*rect), "{text:?} at {rect:?}");
        }
    }

    #[test]
    fn a_recorded_shortcut_replaces_every_spelling_and_survives_a_reload() {
        let (mut modal, dir) = modal_with_temp_config();
        modal.draft.keybindings.overrides.insert(
            "Copy".to_string(),
            ShortcutSetting::One("Ctrl+Alt+F11".to_string()),
        );

        record_through_the_tab(&mut modal, KeyAction::Copy, egui::Key::F12, CTRL_ALT);
        assert_eq!(modal.draft.keybindings.overrides.len(), 1);
        let drawn = drawn_shortcut(&mut modal, KeyAction::Copy);
        assert_eq!(drawn, "Ctrl+Alt+F12");

        assert_eq!(modal.apply_without_dismissing(), SettingsAction::Applied);
        let map = config::load_config(Some(&dir.path().join("config.toml")))
            .expect("the saved config loads")
            .build_binding_map()
            .expect("binding map");
        assert_eq!(shortcut_text(&map, KeyAction::Copy), drawn);
    }

    #[test]
    fn the_confirm_dialog_names_every_action_that_will_lose_the_combo() {
        let mut modal =
            modal_with_keybindings(&[("close_tab", "Ctrl+Alt+F12"), ("new_tab", "Ctrl+Alt+F12")]);
        let texts = record_through_the_tab(&mut modal, KeyAction::Paste, egui::Key::F12, CTRL_ALT);
        let warning = format!(
            "Ctrl+Alt+F12 is already set for {}, {}.",
            KeyAction::CloseTab.display_label(),
            KeyAction::NewTab.display_label()
        );
        assert!(texts.contains(&warning), "{texts:?}");
    }

    #[test]
    fn recording_one_zoom_in_default_leaves_it_the_other() {
        let mut modal = modal_with_keybindings(&[]);
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        record_through_the_tab(&mut modal, KeyAction::Paste, egui::Key::Plus, ctrl);
        assert_eq!(drawn_shortcut(&mut modal, KeyAction::Paste), "Ctrl+Plus");
        assert_eq!(drawn_shortcut(&mut modal, KeyAction::ZoomIn), "Ctrl+Equals");
    }

    // ── Apply without dismissing ────────────────────────────

    /// Open a modal writing to a throwaway config path, so the commit paths
    /// can be exercised without touching the user's real config.
    fn modal_with_temp_config() -> (SettingsModal, tempfile::TempDir) {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let mut modal = SettingsModal::new(Some(path));
        modal.open(&Config::default(), Vec::new());
        modal.read_only_reason = None;
        (modal, dir)
    }

    /// The point of Apply: commit the draft and stay open, so the user can
    /// judge the change against a live terminal and keep adjusting.
    #[test]
    fn apply_without_dismissing_commits_and_keeps_the_dialog_open() {
        let (mut modal, _dir) = modal_with_temp_config();
        modal.draft.ui.background_opacity = 0.5;
        assert!(modal.is_dirty());

        let action = modal.apply_without_dismissing();

        assert_eq!(action, SettingsAction::Applied, "config must be adopted");
        assert!(modal.is_open, "Apply must NOT dismiss the dialog");
        assert!(
            !modal.is_dirty(),
            "the committed draft becomes the new clean baseline"
        );
        assert!(modal.status_message.is_some(), "commit is acknowledged");
    }

    /// OK keeps its existing behaviour: commit and dismiss.
    #[test]
    fn ok_commits_and_dismisses() {
        let (mut modal, _dir) = modal_with_temp_config();
        modal.draft.ui.background_opacity = 0.5;

        let action = modal.try_apply();

        assert_eq!(action, SettingsAction::Applied);
        assert!(!modal.is_open, "OK dismisses the dialog");
        assert!(!modal.is_dirty());
    }

    /// After an Apply, a later Cancel must revert to what was applied -- not
    /// to whatever was live when the dialog was first opened. Otherwise
    /// cancelling would silently undo a change already written to disk.
    #[test]
    fn apply_rebaselines_the_revert_target() {
        let (mut modal, _dir) = modal_with_temp_config();
        let opened_with = modal.committed_preview.background_opacity;

        modal.draft.ui.background_opacity = 0.25;
        let _ = modal.apply_without_dismissing();

        assert!(
            (modal.committed_preview.background_opacity - 0.25).abs() < f32::EPSILON,
            "the applied value is the new revert target, was {opened_with}"
        );
        assert_eq!(
            modal.committed_preview,
            VisualPreview::from_config(&modal.draft),
            "the applied state is the new revert target"
        );
    }

    /// The transparent colour list is part of the previewed state: an edit
    /// makes the draft dirty, differs from what the open session would revert
    /// to, and becomes the new revert target once applied.
    #[test]
    fn transparent_background_colors_are_dirty_previewed_and_rebaselined_on_apply() {
        let (mut modal, _dir) = modal_with_temp_config();
        assert_eq!(
            modal.committed_preview.transparent_background_colors,
            Vec::<String>::new()
        );

        modal.draft.ui.transparent_background_colors = vec!["red@0.5".to_owned()];
        assert!(modal.is_dirty());
        let previewed = VisualPreview::from_config(&modal.draft);
        assert_eq!(
            previewed
                .diff_from(&modal.committed_preview)
                .transparent_background_colors,
            Some(vec!["red@0.5".to_owned()]),
            "the edit is previewed against the committed state"
        );

        assert_eq!(modal.apply_without_dismissing(), SettingsAction::Applied);
        assert_eq!(
            modal.committed_preview.transparent_background_colors,
            vec!["red@0.5".to_owned()],
            "the applied list is the new revert target"
        );
    }

    /// The text box is re-derived from the draft list, and the entries that
    /// are not used are listed for the user.
    #[test]
    fn transparent_colors_issues_name_the_ignored_entries() {
        let mut modal = SettingsModal::new(None);
        modal.draft.ui.transparent_background_colors =
            vec!["red@0.5".to_owned(), "notacolour".to_owned()];

        modal.refresh_transparent_colors_issues();

        assert_eq!(modal.transparent_colors_issues.len(), 1);
        assert!(
            modal.transparent_colors_issues[0].contains("notacolour"),
            "{:?}",
            modal.transparent_colors_issues
        );
    }

    /// A list from the config file that the text form cannot hold (a blank
    /// entry, one with a newline) is shown with a warning and is not rewritten
    /// by showing it, however many frames draw it. Entries with spaces are
    /// fine: the form is one entry per line.
    #[test]
    fn transparent_colors_the_form_cannot_hold_are_kept_and_warned_about_until_edited() {
        let mut modal = SettingsModal::new(None);
        let list = vec![
            "dark slate gray@0.5".to_owned(),
            String::new(),
            "   ".to_owned(),
            "red\n@0.5".to_owned(),
            "blue".to_owned(),
        ];
        modal.draft.ui.transparent_background_colors = list.clone();

        for _ in 0..3 {
            modal.sync_transparent_colors_text();
            assert_eq!(modal.draft.ui.transparent_background_colors, list);
        }
        for entry in ["\"\"", "\"   \"", "red\\n@0.5"] {
            assert!(
                modal
                    .transparent_colors_issues
                    .iter()
                    .any(|issue| issue.contains(entry) && issue.contains("one entry per line")),
                "{entry}: {:?}",
                modal.transparent_colors_issues
            );
        }
        assert!(
            !modal
                .transparent_colors_issues
                .iter()
                .any(|issue| issue.contains("one entry per line") && issue.contains("dark slate")),
            "{:?}",
            modal.transparent_colors_issues
        );

        // An edit is what turns the box back into the draft.
        modal.transparent_colors_text = "dark slate gray@0.5\nblue".to_owned();
        modal.apply_transparent_colors_text();
        assert_eq!(
            modal.draft.ui.transparent_background_colors,
            vec!["dark slate gray@0.5".to_owned(), "blue".to_owned()]
        );
        assert_eq!(modal.transparent_colors_issues, Vec::<String>::new());
        modal.sync_transparent_colors_text();
        assert_eq!(modal.transparent_colors_text, "dark slate gray@0.5\nblue");
    }

    /// Editing one line must not split a multi-word entry on another line.
    #[test]
    fn editing_one_transparent_colour_line_keeps_a_multi_word_entry_intact() {
        let mut modal = SettingsModal::new(None);
        modal.draft.ui.transparent_background_colors = vec![
            "dark slate gray@0.5".to_owned(),
            "blue@0.3".to_owned(),
            "oklch(0.7 0.1 200)@0.4".to_owned(),
        ];
        modal.sync_transparent_colors_text();
        assert_eq!(
            modal.transparent_colors_text,
            "dark slate gray@0.5\nblue@0.3\noklch(0.7 0.1 200)@0.4"
        );

        modal.transparent_colors_text =
            modal.transparent_colors_text.replace("blue@0.3", "red@0.9");
        modal.apply_transparent_colors_text();
        assert_eq!(
            modal.draft.ui.transparent_background_colors,
            vec![
                "dark slate gray@0.5".to_owned(),
                "red@0.9".to_owned(),
                "oklch(0.7 0.1 200)@0.4".to_owned(),
            ]
        );
        assert_eq!(modal.transparent_colors_issues, Vec::<String>::new());
    }

    /// A draft changed from outside (reload, defaults) replaces the text; the
    /// user's own typing, blank lines included, does not.
    #[test]
    fn transparent_colors_text_follows_an_outside_change_but_not_its_own_edits() {
        let mut modal = SettingsModal::new(None);
        modal.draft.ui.transparent_background_colors = vec!["red@0.5".to_owned()];
        modal.sync_transparent_colors_text();
        assert_eq!(modal.transparent_colors_text, "red@0.5");

        modal.transparent_colors_text = "red@0.5\n\n  blue \n".to_owned();
        modal.apply_transparent_colors_text();
        modal.sync_transparent_colors_text();
        assert_eq!(modal.transparent_colors_text, "red@0.5\n\n  blue \n");

        modal.draft.ui.transparent_background_colors = vec!["green".to_owned()];
        modal.sync_transparent_colors_text();
        assert_eq!(modal.transparent_colors_text, "green");

        modal.draft.ui.transparent_background_colors = Vec::new();
        modal.sync_transparent_colors_text();
        assert_eq!(modal.transparent_colors_text, "");
    }

    /// Applying repeatedly is the expected workflow, and each commit
    /// re-baselines cleanly.
    #[test]
    fn apply_can_be_used_repeatedly() {
        let (mut modal, _dir) = modal_with_temp_config();

        for opacity in [0.9_f32, 0.6, 0.3] {
            modal.draft.ui.background_opacity = opacity;
            assert!(modal.is_dirty());
            assert_eq!(modal.apply_without_dismissing(), SettingsAction::Applied);
            assert!(modal.is_open);
            assert!(!modal.is_dirty());
        }
    }

    /// A failed save must not dismiss, must not re-baseline, and must
    /// surface the error -- the same contract the OK path has.
    #[test]
    fn a_failed_apply_keeps_the_dialog_open_and_stays_dirty() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        // A directory where the config file should be: writing must fail.
        let path = dir.path().join("unwritable");
        std::fs::create_dir(&path).expect("create blocking dir");
        let mut modal = SettingsModal::new(Some(path));
        modal.open(&Config::default(), Vec::new());
        modal.read_only_reason = None;

        modal.draft.ui.background_opacity = 0.5;
        let action = modal.apply_without_dismissing();

        assert_eq!(action, SettingsAction::None, "a failed save adopts nothing");
        assert!(modal.is_open, "a failed save must not dismiss");
        assert!(modal.is_dirty(), "a failed save must not re-baseline");
        assert!(
            modal
                .status_message
                .as_ref()
                .is_some_and(|m| m.contains("Save failed")),
            "the failure must be surfaced, got {:?}",
            modal.status_message
        );
    }

    #[test]
    fn request_close_closes_when_clean_and_defers_when_dirty() {
        let mut modal = SettingsModal::new(None);
        let live = Config::default();
        modal.open(&live, Vec::new());
        // Force writable state: on some CI environments the default config
        // path is not writable, which would otherwise short-circuit the
        // guard into read-only mode.
        modal.read_only_reason = None;

        // Clean modal closes immediately.
        assert!(modal.request_close());
        assert!(!modal.is_open);

        // Dirty modal defers and sets the Asking state.
        modal.open(&live, Vec::new());
        modal.read_only_reason = None;
        modal.draft.ui.background_opacity =
            (modal.draft.ui.background_opacity - 0.25).clamp(0.0, 1.0);
        assert!(!modal.request_close(), "dirty close should be vetoed");
        assert!(modal.is_open, "modal must stay open while Asking");
        assert_eq!(modal.pending_close, PendingClose::Asking);
    }

    #[test]
    fn request_close_bypasses_guard_in_read_only_mode() {
        let mut modal = SettingsModal::new(None);
        let live = Config::default();
        modal.open(&live, Vec::new());
        // Force read-only and dirty.  Even when the draft differs, read-only
        // mode cannot apply anyway, so closing without a prompt is correct.
        modal.read_only_reason = Some("test: read-only".to_string());
        modal.draft.ui.background_opacity =
            (modal.draft.ui.background_opacity - 0.25).clamp(0.0, 1.0);
        assert!(modal.request_close());
        assert!(!modal.is_open);
    }

    #[test]
    fn has_unsaved_changes_false_when_closed_clean_or_read_only() {
        let mut modal = SettingsModal::new(None);
        let live = Config::default();

        // Never opened.
        assert!(!modal.has_unsaved_changes());

        modal.open(&live, Vec::new());
        modal.read_only_reason = None;

        // Open but clean.
        assert!(!modal.has_unsaved_changes());

        modal.draft.ui.background_opacity =
            (modal.draft.ui.background_opacity - 0.25).clamp(0.0, 1.0);

        // Open and dirty.
        assert!(modal.has_unsaved_changes());

        // Read-only dirty modal has nothing "unsaved" from the user's
        // perspective — Apply is disabled either way.
        modal.read_only_reason = Some("test: read-only".to_string());
        assert!(!modal.has_unsaved_changes());
    }

    #[test]
    fn has_unsaved_changes_false_after_close() {
        let mut modal = SettingsModal::new(None);
        let live = Config::default();
        modal.open(&live, Vec::new());
        modal.read_only_reason = None;
        modal.draft.ui.background_opacity =
            (modal.draft.ui.background_opacity - 0.25).clamp(0.0, 1.0);
        assert!(modal.has_unsaved_changes());

        modal.is_open = false;
        assert!(
            !modal.has_unsaved_changes(),
            "a closed modal has nothing left to lose, dirty or not"
        );
    }

    #[test]
    fn startup_layout_is_missing_detects_absent_and_present() {
        use freminal_common::layout::LayoutSummary;
        use std::path::PathBuf;

        let discovered = vec![
            LayoutSummary {
                name: "dev".to_string(),
                description: None,
                path: PathBuf::from("/tmp/dev.toml"),
            },
            LayoutSummary {
                name: "ops".to_string(),
                description: Some("Ops layout".to_string()),
                path: PathBuf::from("/tmp/ops.toml"),
            },
        ];

        // None => not missing (nothing is configured).
        assert!(!startup_layout_is_missing(None, &discovered));
        // Configured and present => not missing.
        assert!(!startup_layout_is_missing(Some("dev"), &discovered));
        assert!(!startup_layout_is_missing(Some("ops"), &discovered));
        // Configured but absent => missing.
        assert!(startup_layout_is_missing(Some("ghost"), &discovered));
        // Configured but discovered list is empty => missing.
        assert!(startup_layout_is_missing(Some("dev"), &[]));
    }

    #[test]
    fn startup_layout_named_by_file_or_display_name_is_present() {
        use freminal_common::layout::LayoutSummary;
        use std::path::PathBuf;

        let discovered = vec![LayoutSummary {
            name: "Dev Layout".to_string(),
            description: None,
            path: PathBuf::from("/tmp/dev.toml"),
        }];

        assert!(!startup_layout_is_missing(Some("dev"), &discovered));
        assert!(!startup_layout_is_missing(Some("Dev Layout"), &discovered));
        assert!(startup_layout_is_missing(Some("Dev"), &discovered));
    }

    /// The rect of the first painted text shape reading `wanted`.
    fn find_text(shape: &egui::epaint::Shape, wanted: &str) -> Option<egui::Rect> {
        match shape {
            egui::epaint::Shape::Text(text) if text.galley.text() == wanted => {
                Some(text.visual_bounding_rect())
            }
            egui::epaint::Shape::Vec(shapes) => {
                shapes.iter().find_map(|inner| find_text(inner, wanted))
            }
            _ => None,
        }
    }

    /// Draw the startup-layout group for one frame under `events`, and return
    /// the rect of the text `wanted` when it was painted.
    fn startup_layout_frame(
        ctx: &egui::Context,
        modal: &mut SettingsModal,
        events: Vec<egui::Event>,
        wanted: &str,
    ) -> Option<egui::Rect> {
        let raw_input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let output = ctx.run_ui(raw_input, |ui| modal.show_startup_layout_group(ui));
        let found = output
            .shapes
            .iter()
            .find_map(|clipped| find_text(&clipped.shape, wanted));
        output.drop_without_applying_deltas();
        found
    }

    /// Click the painted text `label` with the pointer: move, press, release.
    fn click_startup_layout_text(ctx: &egui::Context, modal: &mut SettingsModal, label: &str) {
        let pos = startup_layout_frame(ctx, modal, Vec::new(), label)
            .unwrap_or_else(|| panic!("{label:?} is drawn"))
            .center();
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        startup_layout_frame(ctx, modal, vec![egui::Event::PointerMoved(pos)], label);
        startup_layout_frame(ctx, modal, vec![button(true)], label);
        startup_layout_frame(ctx, modal, vec![button(false)], label);
    }

    #[test]
    fn startup_layout_picker_saves_the_layout_file_name() {
        let mut modal = SettingsModal::new(None);
        modal.discovered_layouts = vec![freminal_common::layout::LayoutSummary {
            name: "Dev Layout".to_string(),
            description: None,
            path: std::path::PathBuf::from("/tmp/layouts/dev.toml"),
        }];
        let ctx = egui::Context::default();

        click_startup_layout_text(&ctx, &mut modal, "(none)");
        click_startup_layout_text(&ctx, &mut modal, "Dev Layout");

        assert_eq!(modal.draft.startup.layout.as_deref(), Some("dev"));
    }

    /// When one layout's file name is another's display name, the value names
    /// the file-name match only, as the startup lookup resolves it, so the
    /// picker marks exactly that entry selected.
    #[test]
    fn startup_layout_picker_selects_only_the_file_name_match() {
        let mut modal = SettingsModal::new(None);
        modal.discovered_layouts = vec![
            freminal_common::layout::LayoutSummary {
                name: "dev".to_string(),
                description: None,
                path: std::path::PathBuf::from("/tmp/layouts/work.toml"),
            },
            freminal_common::layout::LayoutSummary {
                name: "Zed".to_string(),
                description: None,
                path: std::path::PathBuf::from("/tmp/layouts/dev.toml"),
            },
        ];
        modal.draft.startup.layout = Some("dev".to_string());

        assert_eq!(modal.selected_startup_layout(), Some(1));
    }

    /// A library file whose name without `.toml` still ends in `.toml` would
    /// be read back as a literal path, so the picker stores a value that
    /// resolves to that very file, and selects it again.
    #[test]
    fn startup_layout_picker_value_resolves_to_a_file_named_like_a_path() {
        let dir = freminal_common::test_temp::tempdir().expect("a temp dir");
        let path = dir.path().join("dev.toml.toml");
        std::fs::write(&path, "[layout]\nname = \"Dev Layout\"\n").expect("write the layout");
        let mut modal = SettingsModal::new(None);
        modal.discovered_layouts = vec![freminal_common::layout::LayoutSummary {
            name: "Dev Layout".to_string(),
            description: None,
            path: path.clone(),
        }];
        let ctx = egui::Context::default();

        click_startup_layout_text(&ctx, &mut modal, "(none)");
        click_startup_layout_text(&ctx, &mut modal, "Dev Layout");

        let stored = modal
            .draft
            .startup
            .layout
            .clone()
            .expect("a value is stored");
        assert_eq!(
            freminal_common::layout::resolve_layout_reference(&stored, Some(dir.path())),
            path
        );
        assert_eq!(modal.selected_startup_layout(), Some(0));
    }
    // ── the file-transfer password field ────────────────────────────────────

    /// Draw the password field for one frame under `events`, and return the
    /// rect of the text `wanted` when it was painted.
    fn password_frame(
        ctx: &egui::Context,
        modal: &mut SettingsModal,
        events: Vec<egui::Event>,
        wanted: &str,
    ) -> Option<egui::Rect> {
        let raw_input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let output = ctx.run_ui(raw_input, |ui| modal.show_file_transfer_password_field(ui));
        let found = output
            .shapes
            .iter()
            .find_map(|clipped| find_text(&clipped.shape, wanted));
        output.drop_without_applying_deltas();
        found
    }

    /// Click into the text box, which is drawn to the right of its label.
    fn focus_password_box(ctx: &egui::Context, modal: &mut SettingsModal) {
        const LABEL: &str = "Transfer password:";
        let label = password_frame(ctx, modal, Vec::new(), LABEL)
            .unwrap_or_else(|| panic!("{LABEL:?} is drawn"));
        let pos = egui::pos2(label.right() + 60.0, label.center().y);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        password_frame(ctx, modal, vec![egui::Event::PointerMoved(pos)], LABEL);
        password_frame(ctx, modal, vec![button(true)], LABEL);
        password_frame(ctx, modal, vec![button(false)], LABEL);
    }

    /// Type `text` into the focused box.
    fn type_into_password_box(ctx: &egui::Context, modal: &mut SettingsModal, text: &str) {
        password_frame(
            ctx,
            modal,
            vec![egui::Event::Text(text.to_owned())],
            "Transfer password:",
        );
    }

    /// A key press that selects everything in the focused box.
    fn select_all_in_password_box(ctx: &egui::Context, modal: &mut SettingsModal) {
        let modifiers = egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        password_frame(
            ctx,
            modal,
            vec![egui::Event::Key {
                key: egui::Key::A,
                physical_key: Some(egui::Key::A),
                pressed: true,
                repeat: false,
                modifiers,
            }],
            "Transfer password:",
        );
    }

    fn press_backspace_in_password_box(ctx: &egui::Context, modal: &mut SettingsModal) {
        password_frame(
            ctx,
            modal,
            vec![egui::Event::Key {
                key: egui::Key::Backspace,
                physical_key: Some(egui::Key::Backspace),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            "Transfer password:",
        );
    }

    fn draft_password(modal: &SettingsModal) -> Option<String> {
        modal
            .draft
            .security
            .kitty_file_transfer_password
            .as_ref()
            .map(|password| password.expose().to_owned())
    }

    #[test]
    fn typing_a_password_sets_the_draft() {
        let mut modal = SettingsModal::new(None);
        let ctx = egui::Context::default();
        assert_eq!(draft_password(&modal), None);

        focus_password_box(&ctx, &mut modal);
        type_into_password_box(&ctx, &mut modal, "hunter2");

        assert_eq!(draft_password(&modal).as_deref(), Some("hunter2"));
    }

    #[test]
    fn typing_over_the_password_replaces_it_in_the_draft() {
        let mut modal = SettingsModal::new(None);
        modal.draft.security.kitty_file_transfer_password =
            FileTransferPassword::new("first".to_owned());
        let ctx = egui::Context::default();

        focus_password_box(&ctx, &mut modal);
        select_all_in_password_box(&ctx, &mut modal);
        type_into_password_box(&ctx, &mut modal, "second");

        assert_eq!(draft_password(&modal).as_deref(), Some("second"));
    }

    #[test]
    fn emptying_the_box_clears_the_password_in_the_draft() {
        let mut modal = SettingsModal::new(None);
        modal.draft.security.kitty_file_transfer_password =
            FileTransferPassword::new("first".to_owned());
        let ctx = egui::Context::default();

        focus_password_box(&ctx, &mut modal);
        select_all_in_password_box(&ctx, &mut modal);
        press_backspace_in_password_box(&ctx, &mut modal);

        assert_eq!(draft_password(&modal), None);
        assert_eq!(modal.file_transfer_password_text, "");
    }

    #[test]
    fn a_draft_changed_under_the_box_shows_in_the_box() {
        let mut modal = SettingsModal::new(None);
        let ctx = egui::Context::default();
        password_frame(&ctx, &mut modal, Vec::new(), "Transfer password:");
        assert_eq!(modal.file_transfer_password_text, "");

        // A reload brings a password in.
        modal.sync_from_config(&{
            let mut config = Config::default();
            config.security.kitty_file_transfer_password =
                FileTransferPassword::new("from-disk".to_owned());
            config
        });
        password_frame(&ctx, &mut modal, Vec::new(), "Transfer password:");
        assert_eq!(modal.file_transfer_password_text, "from-disk");

        // Restoring defaults takes it out again.
        modal.sync_from_config(&Config::default());
        password_frame(&ctx, &mut modal, Vec::new(), "Transfer password:");
        assert_eq!(modal.file_transfer_password_text, "");
        assert_eq!(draft_password(&modal), None);
    }

    #[test]
    fn apply_writes_the_typed_password_and_clearing_it_removes_it() {
        let (mut modal, dir) = modal_with_temp_config();
        let path = dir.path().join("config.toml");
        let ctx = egui::Context::default();

        focus_password_box(&ctx, &mut modal);
        type_into_password_box(&ctx, &mut modal, "hunter2");
        assert_eq!(modal.apply_without_dismissing(), SettingsAction::Applied);
        let saved = config::load_config(Some(&path)).expect("the saved config loads");
        assert_eq!(
            saved
                .security
                .kitty_file_transfer_password
                .as_ref()
                .map(|password| password.expose().to_owned())
                .as_deref(),
            Some("hunter2")
        );

        select_all_in_password_box(&ctx, &mut modal);
        press_backspace_in_password_box(&ctx, &mut modal);
        assert_eq!(modal.apply_without_dismissing(), SettingsAction::Applied);
        let saved = config::load_config(Some(&path)).expect("the saved config loads");
        assert_eq!(saved.security.kitty_file_transfer_password, None);
    }

    fn grey_theme(level: u8) -> freminal_common::custom_theme::CustomTheme {
        let grey = freminal_common::custom_theme::ThemeColor::new(level, level, level);
        freminal_common::custom_theme::CustomTheme {
            foreground: grey,
            background: grey,
            ansi: [grey; 16],
            cursor: None,
            cursor_text: None,
            selection_bg: None,
            selection_fg: None,
        }
    }

    #[test]
    fn the_drafted_custom_theme_styles_the_window_and_is_previewed() {
        let mut modal = SettingsModal::new(None);
        let mut cfg = Config::default();
        cfg.custom_themes.set("mine".to_owned(), grey_theme(40));
        cfg.theme.dark_name = "mine".to_owned();
        modal.open(&cfg, Vec::new());
        assert_eq!(
            modal.draft_active_theme(ColorScheme::Dark).background,
            (40, 40, 40)
        );

        modal
            .draft
            .custom_themes
            .set("mine".to_owned(), grey_theme(41));

        assert_eq!(
            modal.draft_active_theme(ColorScheme::Dark).background,
            (41, 41, 41)
        );
        assert_ne!(modal.visual_preview(), modal.committed_preview);
    }

    /// The pointed theme is looked up in the draft each time, so that a colour
    /// edited while it is pointed at is previewed.
    #[test]
    fn an_edited_colour_of_the_pointed_theme_is_previewed() {
        let mut modal = SettingsModal::new(None);
        let mut cfg = Config::default();
        cfg.custom_themes.set("mine".to_owned(), grey_theme(40));
        modal.open(&cfg, Vec::new());
        modal.theme_pointing.point_at("mine");
        let before = modal.visual_preview();

        modal
            .draft
            .custom_themes
            .set("mine".to_owned(), grey_theme(41));
        let after = modal.visual_preview();

        assert_ne!(before, after);
        assert_eq!(
            after.theme.palette(ColorScheme::Light).background,
            (41, 41, 41)
        );
    }

    /// A window with the focus on the bottom bar's Apply button.
    fn focused_on_apply() -> crate::gui::settings_theme::tests::Window {
        let mut window = crate::gui::settings_theme::tests::Window::open("");
        let request = egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Focus,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: window.control("Apply"),
            data: None,
        };
        window.frame(vec![egui::Event::AccessKitActionRequest(request)]);
        window.settle();
        assert_eq!(window.focus(), window.control("Apply"), "setup");
        window
    }

    #[test]
    fn apply_keeps_the_focus_when_the_status_line_appears() {
        let mut window = focused_on_apply();
        let apply = window.focus();

        window.key(egui::Key::Enter);

        assert!(window.shows("Settings applied."));
        assert_eq!(window.control("Apply"), apply);
        assert_eq!(window.focus(), apply);
    }

    #[test]
    fn apply_keeps_the_focus_when_the_status_line_goes() {
        let mut window = focused_on_apply();
        window.modal.status_message = Some("Something to say.".to_owned());
        window.settle();
        let apply = window.focus();
        assert_eq!(window.control("Apply"), apply, "setup");

        window.modal.status_message = None;
        window.settle();

        assert!(!window.shows("Something to say."));
        assert_eq!(window.focus(), apply);
    }

    #[test]
    fn the_close_prompt_leaves_the_focus_where_it_was() {
        let mut window = focused_on_apply();
        let apply = window.focus();
        window.modal.draft.theme.mode = ThemeMode::Light;

        assert!(!window.modal.request_close(), "closing asks");
        window.settle();

        assert!(window.shows("Save before closing?"));
        assert_eq!(window.focus(), apply);
    }

    // ── Saves that would break the next start ────────────────────────

    /// Settings on a user config with a theme `mine`, and a file applied
    /// after it whose preset names that theme. `mine` has been renamed in
    /// the draft.
    fn renamed_under_a_later_preset() -> (
        crate::gui::settings_theme::tests::Window,
        std::path::PathBuf,
    ) {
        let grey = "\"#808080\"";
        let ansi = [grey; 16].join(", ");
        let user = format!(
            "[custom_themes.mine]\nforeground = {grey}\nbackground = {grey}\nansi = [{ansi}]\n"
        );
        let mut window = crate::gui::settings_theme::tests::Window::open(&user);
        let later = window.path.with_file_name("later.toml");
        std::fs::write(&later, "[presets.work]\ndark_theme = \"mine\"\n").expect("write");
        window.modal.layer_candidates = ConfigLayerCandidates {
            system: None,
            user: Some(window.path.clone()),
            freminal_config: Some(later.clone()),
        };
        let theme = window
            .modal
            .draft
            .custom_themes
            .remove("mine")
            .expect("mine");
        window
            .modal
            .draft
            .custom_themes
            .set("yours".to_owned(), theme);
        window.settle();
        (window, later)
    }

    /// Nothing was written or committed, and the draft is as it was.
    fn assert_refused(
        window: &crate::gui::settings_theme::tests::Window,
        later: &std::path::Path,
        on_disk: &[u8],
    ) {
        assert!(window.modal.is_open);
        assert_eq!(std::fs::read(&window.path).expect("read"), on_disk);
        assert!(!window.actions.contains(&SettingsAction::Applied));
        assert!(window.modal.draft.custom_themes.get("yours").is_some());
        assert!(window.modal.is_dirty());
        assert!(window.modal.committed.custom_themes.get("mine").is_some());
        let message = window.modal.status_message.clone().expect("a message");
        assert!(message.starts_with("Not saved:"), "{message}");
        assert!(message.contains(&later.display().to_string()), "{message}");
        assert!(message.contains("mine"), "{message}");
        assert!(window.shows(&message), "on the status line");
    }

    #[test]
    fn apply_and_ok_refuse_a_save_that_would_break_the_next_start() {
        for button in ["Apply", "OK"] {
            let (mut window, later) = renamed_under_a_later_preset();
            let on_disk = std::fs::read(&window.path).expect("read");

            window.activate(button);

            assert_refused(&window, &later, &on_disk);
        }
    }

    #[test]
    fn the_close_prompts_save_refuses_it_too() {
        let (mut window, later) = renamed_under_a_later_preset();
        let on_disk = std::fs::read(&window.path).expect("read");
        assert!(!window.modal.request_close(), "closing asks");
        window.settle();

        window.answer("Save");

        assert_refused(&window, &later, &on_disk);
    }

    #[test]
    fn the_same_apply_succeeds_once_the_other_file_is_corrected() {
        let (mut window, later) = renamed_under_a_later_preset();
        window.activate("Apply");
        std::fs::write(&later, "[presets.work]\ndark_theme = \"yours\"\n").expect("write");

        window.activate("Apply");

        assert!(window.actions.contains(&SettingsAction::Applied));
        assert!(window.saved().contains("yours"));
        assert!(!window.modal.is_dirty());
    }

    #[test]
    fn what_was_last_saved_is_what_the_other_files_are_judged_against() {
        let (mut window, later) = renamed_under_a_later_preset();
        std::fs::write(&later, "[presets.work]\ndark_theme = \"yours\"\n").expect("write");
        window.activate("Apply");
        // The later file now depends on what that Apply saved.
        let theme = window
            .modal
            .draft
            .custom_themes
            .remove("yours")
            .expect("yours");
        window
            .modal
            .draft
            .custom_themes
            .set("theirs".to_owned(), theme);
        window.actions.clear();

        window.activate("Apply");

        assert!(!window.actions.contains(&SettingsAction::Applied));
        let message = window.modal.status_message.clone().expect("a message");
        assert!(message.contains("yours"), "{message}");
        assert!(message.contains("renames or removes"), "{message}");
    }

    #[test]
    fn a_reload_is_what_the_other_files_are_judged_against() {
        let (mut window, later) = renamed_under_a_later_preset();
        // A reload brought in a config that defines `ours`, which the later
        // file has come to need.
        let mut reloaded = window.modal.committed.clone();
        let theme = reloaded.custom_themes.remove("mine").expect("mine");
        reloaded.custom_themes.set("ours".to_owned(), theme);
        std::fs::write(&later, "[presets.work]\ndark_theme = \"ours\"\n").expect("write");
        window.modal.sync_from_config(&reloaded);
        window.modal.draft.custom_themes = Config::default().custom_themes;

        window.activate("Apply");

        assert!(!window.actions.contains(&SettingsAction::Applied));
    }

    fn message(window: &crate::gui::settings_theme::tests::Window) -> String {
        window.modal.status_message.clone().unwrap_or_default()
    }

    /// The later file names `mine` twice: in `[theme]` and in a preset.
    fn mentioned_twice(dark_name: &str, preset: &str) -> String {
        format!("[theme]\ndark_name = \"{dark_name}\"\n[presets.work]\ndark_theme = \"{preset}\"\n")
    }

    #[test]
    fn a_half_corrected_file_is_still_refused_until_it_loads() {
        let (mut window, later) = renamed_under_a_later_preset();
        let on_disk = std::fs::read(&window.path).expect("read");
        std::fs::write(&later, mentioned_twice("mine", "mine")).expect("write");
        window.activate("Apply");
        assert!(
            message(&window).contains("theme.dark_name"),
            "{}",
            message(&window)
        );

        // Corrected in one place, then mistyped in the other.
        for (preset, named) in [("mine", "presets.work"), ("yuors", "yuors")] {
            std::fs::write(&later, mentioned_twice("yours", preset)).expect("write");

            window.activate("Apply");

            assert!(
                message(&window).starts_with("Not saved"),
                "{}",
                message(&window)
            );
            assert!(message(&window).contains(named), "{}", message(&window));
            assert_eq!(std::fs::read(&window.path).expect("read"), on_disk);
        }

        std::fs::write(&later, mentioned_twice("yours", "yours")).expect("write");
        window.activate("Apply");
        assert_eq!(message(&window), "Settings applied.");
        assert!(matches!(window.modal.notice, SaveNotice::None));
    }

    /// The user corrects one of two mentions, so the files are broken before
    /// the save as well as after it.
    fn refused_then_half_corrected() -> (
        crate::gui::settings_theme::tests::Window,
        std::path::PathBuf,
    ) {
        let (mut window, later) = renamed_under_a_later_preset();
        std::fs::write(&later, mentioned_twice("mine", "mine")).expect("write");
        window.activate("Apply");
        std::fs::write(&later, mentioned_twice("yours", "mine")).expect("write");
        (window, later)
    }

    #[test]
    fn reopening_or_reloading_stops_holding_the_files_to_load() {
        let reopen: fn(&mut SettingsModal) = |modal| {
            let draft = modal.draft.clone();
            let committed = modal.committed.clone();
            modal.open(&committed, Vec::new());
            modal.draft = draft;
        };
        let reload: fn(&mut SettingsModal) = |modal| {
            let draft = modal.draft.clone();
            modal.sync_from_config(&modal.committed.clone());
            assert_eq!(modal.status_message, None, "the refusal's message goes");
            modal.draft = draft;
        };
        for start_again in [reopen, reload] {
            let (mut window, _later) = refused_then_half_corrected();
            start_again(&mut window.modal);
            window.settle();

            window.activate("Apply");

            assert!(window.actions.contains(&SettingsAction::Applied));
            assert!(
                message(&window).starts_with("Saved, but freminal will not start next time: "),
                "{}",
                message(&window)
            );
        }
    }

    #[test]
    fn a_refusals_message_goes_when_the_draft_changes_and_the_hold_stays() {
        let (mut window, later) = refused_then_half_corrected();
        assert!(message(&window).starts_with("Not saved"));

        window.modal.draft.font.size = 20.0;
        window.settle();

        assert_eq!(window.modal.status_message, None);
        window.activate("Apply");
        assert!(message(&window).contains(&later.display().to_string()));
        assert!(!window.actions.contains(&SettingsAction::Applied));
    }

    #[test]
    fn another_message_is_not_taken_off_with_a_refusal() {
        let (mut window, _later) = refused_then_half_corrected();
        window.modal.status_message = Some("Something else.".to_owned());

        window.modal.draft.font.size = 20.0;
        window.settle();

        assert_eq!(message(&window), "Something else.");
    }

    /// Everything logged while `run` runs.
    fn logged(run: impl FnOnce()) -> String {
        #[derive(Clone, Default)]
        struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

        impl std::io::Write for Log {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("the log").extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(subscriber, run);
        let bytes = log.0.lock().expect("the log").clone();
        String::from_utf8(bytes).expect("text")
    }

    #[test]
    fn saving_over_broken_files_says_so_and_logs_it() {
        for button in ["Apply", "OK"] {
            let (mut window, later) = renamed_under_a_later_preset();
            std::fs::write(&later, "[presets.work]\ndark_theme = \"gone\"\n").expect("write");
            std::fs::write(&window.path, "[font\n").expect("write");

            let log = logged(|| window.activate(button));

            assert!(window.saved().contains("yours"), "{button}");
            let expected = format!(
                "Saved, but freminal will not start next time: {} would not load: ",
                later.display()
            );
            assert!(
                message(&window).starts_with(&expected),
                "{}",
                message(&window)
            );
            assert!(log.contains("WARN") && log.contains(&expected), "{log}");
        }
    }

    #[test]
    fn each_cause_has_its_own_words() {
        let refusal = |cause| {
            refusal_message(&ConfigError::BreaksNextStart {
                path: "/x/later.toml".into(),
                cause,
                problem: Box::new(ConfigError::Validation("oops".to_owned())),
            })
        };

        assert_eq!(
            refusal(BreakCause::Dependency),
            "Not saved: freminal would not start next time. /x/later.toml uses something this \
             change renames or removes (Invalid configuration: oops). Correct that file or \
             undo the change, then apply again."
        );
        assert_eq!(
            refusal(BreakCause::CustomThemesReplaced {
                theme: "copy".to_owned()
            }),
            "Not saved: freminal would not start next time. /x/later.toml has its own \
             [custom_themes], which replaces yours whole, so the theme \"copy\" would be \
             missing. Add it there or choose another theme."
        );
        assert_eq!(
            refusal(BreakCause::EditedSinceRead),
            "Not saved: freminal would not start next time. The config files were edited since \
             freminal read them, and saving would undo that (/x/later.toml: Invalid \
             configuration: oops). Use Reload Config, or restart freminal if that fails. \
             Either discards the changes made here."
        );
        assert_eq!(
            refusal(BreakCause::DoesNotLoad),
            "Not saved: freminal would not start next time. /x/later.toml does not load \
             (Invalid configuration: oops). Correct it, then apply again."
        );
    }

    /// A window on a user config and a later file that is broken already, as
    /// the user config is, so that a save goes through with a warning.
    fn over_broken_files() -> crate::gui::settings_theme::tests::Window {
        let (window, later) = renamed_under_a_later_preset();
        std::fs::write(later, "[presets.work]\ndark_theme = \"gone\"\n").expect("write");
        std::fs::write(&window.path, "[font\n").expect("write");
        window
    }

    #[test]
    fn a_saved_warning_goes_with_a_reload_or_another_draft() {
        for change in [
            (|modal: &mut SettingsModal| {
                let committed = modal.committed.clone();
                modal.sync_from_config(&committed);
            }) as fn(&mut SettingsModal),
            |modal| modal.draft.font.size = 20.0,
        ] {
            let mut window = over_broken_files();
            window.activate("Apply");
            assert!(message(&window).starts_with("Saved, but"), "setup");

            change(&mut window.modal);
            window.settle();

            assert_eq!(window.modal.status_message, None);
        }
    }

    #[test]
    fn only_a_save_that_closes_the_window_leaves_a_warning_to_show() {
        let mut window = over_broken_files();
        window.activate("Apply");
        assert_eq!(window.modal.take_closing_warning(), None, "Apply");

        let mut window = over_broken_files();
        window.activate("OK");
        let warning = window.modal.take_closing_warning().expect("OK");
        assert!(warning.starts_with("Saved, but"), "{warning}");
        assert_eq!(window.modal.take_closing_warning(), None, "once");

        let mut window = over_broken_files();
        assert!(!window.modal.request_close(), "closing asks");
        window.settle();
        window.answer("Save");
        assert!(window.modal.take_closing_warning().is_some(), "the prompt");

        // A sound save closes without one.
        let (mut window, later) = renamed_under_a_later_preset();
        std::fs::write(later, "[presets.work]\ndark_theme = \"yours\"\n").expect("write");
        window.activate("OK");
        assert_eq!(window.modal.take_closing_warning(), None);
    }
}
