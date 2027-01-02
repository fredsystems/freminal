// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use conv2::ConvUtil;
use egui;
use freminal_common::args::Args;
use freminal_common::config::Config;
use freminal_common::terminal_size::{DEFAULT_HEIGHT, DEFAULT_WIDTH};
use freminal_windowing::{RepaintProxy, WindowId};
use renderer::WindowPostRenderer;
use settings::SettingsModal;
use window::PerWindowState;

pub mod atlas;
pub mod box_drawing;
pub mod colors;
pub mod folding;
pub mod font_fallback_index;
pub mod font_manager;
pub mod fonts;
pub mod history_file_reader;
pub mod ligature_shaping;
pub mod mouse;
pub mod pane_exit;
pub mod pane_spawn_site;
pub mod pane_visibility;
pub mod panes;
pub mod pty;
pub mod renderer;
pub mod search;
pub mod search_engine;
pub mod settings;
pub mod shaping;
pub mod shell_history;
pub mod tab_groups;
pub mod tabs;
pub mod terminal;
pub mod title_stack;
pub mod view_state;

mod action_applicability;
mod actions;
mod app_icon;
mod app_impl;
#[doc(hidden)]
pub use app_impl::window_bench;
mod chrome_damage;
mod chrome_paint;
#[doc(hidden)]
pub mod chrome_preview;
pub mod chrome_style;
mod clipboard_reads;
mod close_guard;
mod command_blocks;
mod command_history;
mod command_palette;
mod consent;
mod effective_theme;
#[cfg(test)]
mod field_padding_tests;
mod follow_up_frame;
mod font_zoom;
mod frame_damage;
mod frame_drain;
mod frame_wake;
mod geometry_interop;
mod group_editor;
mod hidden_resize;
mod hidden_sizing;
mod hints;
mod host_capabilities;
mod hot_reload;
mod hover_cursor;
mod hover_focus;
pub(crate) mod icons;
mod kitty_clipboard;
#[cfg(test)]
mod layout_load_tests;
mod layout_ops;
mod layout_picker;
mod layout_recorder;
mod link_open;
mod listening;
#[cfg(test)]
mod live_window;
mod match_rank;
mod menu;
mod menu_bar_visibility;
mod notifications;
mod notify_wake;
mod one_stop_list;
mod osc99;
#[cfg(all(test, target_os = "linux", feature = "gl-pixel"))]
mod painted_window;
mod pane_grid;
mod pane_ligatures;
pub mod pane_preset;
mod pane_surround;
mod pane_title_bar;
mod paste_events;
pub mod paste_guard;
#[cfg(test)]
mod picker_width_tests;
mod platform;
mod pointer_motion;
mod preset_picker;
mod program_status_badge;
mod program_status_watch;
mod published_frame_state;
pub mod recording;
mod rendering;
mod restored_session;
mod run;
mod search_reply;
mod search_worker;
mod select_list;
mod selection_unit;
mod session;
mod session_backup;
mod settings_dispatch;
mod settings_presets;
mod settings_scroll;
mod settings_theme;
#[doc(hidden)]
pub mod size_readout_bench;
mod spawn_error;
#[doc(hidden)]
pub mod tab_bar_bench;
mod tab_drag;
mod tab_geometry;
mod tab_spawning;
mod tab_strip_entries;
mod tab_strip_layout;
#[cfg(test)]
mod test_support;
mod theme_editor;
mod theme_editor_panel;
mod toast;
#[doc(hidden)]
pub mod toast_layout_bench;
mod viewport_effects;
mod visual_preview;
mod welcome;
pub(crate) mod window;
mod window_lifecycle;
mod window_overlay;
mod window_post_pass;

use layout_ops::{PendingLayoutWindow, SourcedLayout};
use tracing::error;

/// Action requested by the tab bar UI.
///
/// Returned by `show_tab_bar()` (inside a [`TabBarOutput`]) and consumed by
/// the main `ui()` method after the panel finishes rendering.
#[derive(Clone)]
enum TabBarAction {
    /// No tab bar interaction this frame.
    None,
    /// User clicked the "+" button — spawn a new tab.
    NewTab,
    /// User clicked a tab label — switch to tab at `index`.
    SwitchTo(usize),
    /// User chose Next Tab from the menu — the next tab that is shown, as the
    /// key does.
    NextTab,
    /// User chose Previous Tab from the menu — the previous tab that is
    /// shown, as the key does.
    PrevTab,
    /// User clicked the "x" close button — close tab at `index`.
    Close(usize),
    /// User double-clicked a tab label — begin inline rename on tab at `index`.
    BeginRename(usize),
    /// User pressed Enter in the rename editor — commit the new name.
    CommitRename(usize, String),
    /// User pressed Escape in the rename editor — discard the edit.
    CancelRename,
    /// User chose "Clear Custom Name" from the tab context menu — reset the
    /// tab's `custom_name` to `None` so the OSC title takes over.
    ClearCustomName(usize),
    /// User finished dragging tab `from` over tab `to` — move it.
    Reorder { from: usize, to: usize },
    /// User finished dragging a group's chip — move the group's tabs as a
    /// block so that the first is at index `to`.
    MoveGroup {
        /// The group that was dragged.
        group: tab_groups::TabGroupId,
        /// Where the group's first tab ends up, as `move_group` takes it.
        to: usize,
    },
    /// User clicked a group's chip — collapse the group, or expand it.
    ToggleGroupCollapsed(tab_groups::TabGroupId),
    /// User chose "Add to New Group" on the tab at `index` — put it in a new
    /// group.
    AddToNewGroup(usize),
    /// User chose a group for the tab at `index` — move the tab to the end of
    /// that group.
    AddToGroup(usize, tab_groups::TabGroupId),
    /// User chose "Remove from Group" on the tab at `index` — take it out of
    /// its group.
    RemoveFromGroup(usize),
    /// User chose "New Tab in Group" — spawn a tab at the end of the group.
    NewTabInGroup(tab_groups::TabGroupId),
    /// User committed a new name for the group. A blank name clears it.
    RenameGroup(tab_groups::TabGroupId, String),
    /// User chose a colour for the group.
    SetGroupColor(
        tab_groups::TabGroupId,
        freminal_common::tab_group::TabGroupColor,
    ),
    /// User chose "Ungroup" — dissolve the group and keep its tabs.
    Ungroup(tab_groups::TabGroupId),
    /// User chose "Close Group" — close every tab of the group.
    CloseGroup(tab_groups::TabGroupId),
}

/// What the tab bar did this frame: the action the user took, whether a
/// popup the bar opened is expanded, whether one of its tooltips may be
/// showing, and whether a tab is being dragged.
///
/// Returned by `show_tab_bar()`. The popup, tooltip and drag states are for the
/// chrome damage and overlay logic: the popup is treated like a menu-bar
/// dropdown, the tooltip like the pane URL tooltip, and the drag like a modal
/// overlay.
struct TabBarOutput {
    /// What the user did, if anything.
    action: TabBarAction,
    /// Whether a popup opened from the tab bar is expanded.
    popup: chrome_damage::TabBarPopup,
    /// Whether the pointer is over a tab-bar widget that carries a tooltip.
    tooltip: chrome_damage::TabBarTooltip,
    /// Whether a tab is being dragged along the bar.
    drag: chrome_damage::TabBarDragState,
}

/// Tracks an in-progress mouse drag on a pane split border.
///
/// Created when the user starts dragging a border sensor rect and
/// cleared when egui ends the drag: on release, or on Escape with the button
/// still down. While active, mouse movement deltas
/// are converted to ratio deltas and fed to
/// [`panes::SplitMembers::resize`].
///
/// The split going away (a whole side of it closed) does not clear it, so that
/// the button still held starts nothing in a terminal.
#[derive(Debug, Clone)]
struct PaneBorderDrag {
    /// The panes on each side of the split being resized.
    members: panes::SplitMembers,

    /// The direction of the split being resized.
    direction: panes::SplitDirection,

    /// The extent of the parent split node along the split axis,
    /// used to accurately convert pixel drag distance into a ratio delta.
    parent_extent: f32,
}

/// Initial per-window state consumed by `on_window_created()` for the first
/// window.  Subsequent windows spawn their own PTY tabs.
///
/// The first window's PTY is spawned lazily inside `on_window_created` (not
/// before GUI startup) so that PTY-spawn failures can surface as a toast in
/// the newly-created window, and so that no throwaway PTY is created when a
/// startup layout or session restore will immediately replace the tabs.
struct InitialWindowState {
    window_post: Arc<Mutex<WindowPostRenderer>>,
    repaint_handle: Arc<OnceLock<(RepaintProxy, WindowId)>>,
}

#[allow(clippy::struct_excessive_bools)] // Top-level app state aggregator: each bool is an independent, short-lived UI intent flag (pending window create/focus, one-frame just-opened, self-dismissing dialog visibility). Combining them into a state machine or enum would couple unrelated intents and obscure intent.
struct FreminalGui {
    /// Per-window state keyed by OS window id.
    ///
    /// All windows are peers — there is no root/secondary distinction.
    windows: HashMap<WindowId, PerWindowState>,

    config: Config,

    /// Active chrome style geometry (Modern/Retro profile + radii/strokes/
    /// spacing) applied to all egui chrome via the per-frame style hook.
    /// Defaults to `GuiTheme::default()` (Modern); the settings
    /// profile picker mutates it for live preview. The persisted
    /// `[chrome] profile` seeds it at startup; it is the single runtime
    /// source the style hook reads.
    gui_theme: freminal_common::gui_theme::GuiTheme,

    /// Live theme preview override for chrome styling.
    ///
    /// While the Settings theme picker is previewing a theme, the chosen
    /// palette is stored here so the per-frame chrome style hook can apply it
    /// **immediately and deterministically**, without waiting for the PTY
    /// round-trip (`InputEvent::ThemeChange` -> `set_theme` -> `build_snapshot`
    /// -> `snap.theme`). The round-trip still happens (so the terminal *buffer*
    /// re-themes too), but chrome no longer depends on the GUI happening to
    /// read the post-`ThemeChange` snapshot — which was racy and intermittent.
    /// `None` means "use each window's own effective theme" (the steady
    /// state).
    /// Set whenever an edit in Settings previews a changed theme, cleared on
    /// Apply and when Settings closes without applying.
    preview_theme: Option<visual_preview::PreviewedTheme>,

    /// The [`visual_preview::VisualPreview`] most recently applied to the
    /// running app, whether via `SettingsAction::Preview` or a full config
    /// commit (Apply / Reload Config). `apply_visual_preview` diffs each new
    /// `SettingsAction::Preview` against this so it only redoes the work for
    /// fields that actually changed, then stores the new value here.
    applied_preview: visual_preview::VisualPreview,

    /// The session-only override of `ui.hide_menu_bar` set by the bound
    /// `ToggleMenuBar` key. Kept outside [`Config`] so the Settings draft and
    /// Apply never see it; see `menu_bar_visibility` for the semantics.
    menu_bar_override: menu_bar_visibility::MenuBarSessionOverride,

    /// Time-based debounce holder for the font family/size/line-height
    /// preview fields.
    ///
    /// Unlike every other field `apply_visual_preview` handles, these three
    /// are expensive enough (`FontManager::rebuild` reparses font faces and
    /// clears five caches) that applying them on every intermediate
    /// slider/keystroke value would be wasteful or visibly janky. See
    /// `visual_preview::DebouncedPreview` for the decision logic and
    /// `settings_dispatch::FreminalGui::tick_visual_preview_debounces`
    /// (run from `finish_settings_frame`) for how a settled value gets applied
    /// even when the user has stopped editing (no further
    /// `SettingsAction::Preview` fires on its own in that case).
    font_preview_debounce: visual_preview::DebouncedPreview<visual_preview::FontPreview>,

    /// Time-based debounce holder for the background-image-path preview
    /// field. Reuses `visual_preview::DebouncedPreview`
    /// unchanged -- see its module
    /// doc and `settings_dispatch::FreminalGui::tick_visual_preview_debounces`
    /// for how a settled value gets applied even when the user has stopped
    /// editing.
    background_image_preview_debounce: visual_preview::DebouncedPreview<Option<std::path::PathBuf>>,

    /// Time-based debounce holder for the shader-path preview field. Same generic holder as `background_image_preview_debounce`
    /// and `font_preview_debounce`, parameterized over a different `T`.
    shader_preview_debounce: visual_preview::DebouncedPreview<Option<std::path::PathBuf>>,

    /// Where a drained `renderer::WindowPostRenderer::last_error` should be
    /// surfaced this frame: a toast on every terminal
    /// window (the existing, default behaviour -- correct for a committed
    /// change) or the Settings window's own status message (a shader path
    /// still being live-edited). Updated every time a shader source is
    /// pushed to `pending_shader`; see `visual_preview::ShaderErrorRoute`.
    shader_error_route: visual_preview::ShaderErrorRoute,

    /// CLI arguments needed for spawning new PTY tabs.
    args: Args,

    /// Settings modal state (open/close, draft config, tabs).
    settings_modal: SettingsModal,

    /// Compiled key-binding map from config. Rebuilt when the user applies
    /// new settings. Passed into the terminal widget on every frame so that
    /// bound key combos are intercepted before PTY dispatch.
    binding_map: freminal_common::keybindings::BindingMap,

    /// Smart paste guard with its compiled dangerous-command pattern cache.
    /// Rebuilt from `config.paste_guard` when the user applies new
    /// settings. Consulted on every paste to decide whether to show the
    /// confirm dialog.
    paste_guard: paste_guard::PasteGuard,

    /// Monotonic generator for `PaneId` values.
    ///
    /// All panes across all tabs and all windows draw from this single generator
    /// so that pane ids are globally unique within the process lifetime.
    /// Wrapped in `Arc<Mutex<>>` so all windows can share it.
    pane_id_gen: Arc<Mutex<panes::PaneIdGenerator>>,

    /// State consumed by the first `on_window_created()` call.
    /// `None` after the initial window is created.
    initial_state: Option<InitialWindowState>,

    /// Window icon shared across all windows.
    icon: Option<egui::IconData>,

    /// Which window currently owns the settings modal, if any.
    /// `None` when the modal is closed.
    settings_owner: Option<WindowId>,

    /// The OS window used for the standalone settings dialog.
    /// `None` if no settings window is currently open.
    settings_window_id: Option<WindowId>,

    /// The chrome fonts registered with the Settings window's egui context.
    /// Built when that window is created (each one has a new context, so a
    /// value from an earlier window is replaced) and refreshed while it is
    /// open.
    settings_fonts: Option<fonts::SettingsFonts>,

    /// Set to `true` when a settings window creation has been requested
    /// but `on_window_created()` has not yet been called for it.
    pending_settings_window: bool,

    /// Set to `true` when the existing settings window should be focused.
    pending_focus_settings: bool,

    /// Windows whose `on_close_requested` call is still expected as part of
    /// an in-flight `QuitAll` batch, seeded by
    /// `quit_all_windows` in `close_guard.rs` with every window open at the
    /// moment `QuitAll` fired (including the one it was invoked from).
    ///
    /// `on_close_requested` removes its own `window_id` from this set the
    /// moment it runs, regardless of outcome, and consults membership to
    /// decide whether to skip its own "auto-save when I'm the last window"
    /// check — see the comment at that check. Membership, not a sticky
    /// flag, is what lets a *later*, independent close of a window that
    /// this batch vetoed (e.g. a running-command guard the user goes on to
    /// resolve on its own) be judged as an ordinary single-window close
    /// rather than still "part of a batch": by then its entry is already
    /// gone, so the normal auto-save-on-last-window behavior applies to it.
    quit_all_pending: std::collections::HashSet<WindowId>,

    /// GL teardown handles for windows whose `PerWindowState` was already
    /// dropped by an accepted `on_close_requested` but whose GL context has
    /// not been torn down yet.
    ///
    /// `on_close_requested` runs without the window's GL context current, so
    /// it cannot delete GL objects itself; it leaves the handles here, and
    /// `on_window_destroying` -- which the windowing layer calls with the
    /// context current, right before destroying it -- takes them and runs the
    /// teardown. Entries are consumed in the same close, so the map is empty
    /// outside that window.
    closing_window_gl: HashMap<WindowId, renderer::WindowGlTeardown>,

    /// Persisted ephemeral UI window geometry for the Settings window
    /// and each main terminal window.  Loaded from `window_state.toml`
    /// at startup: the settings entry is consulted when the settings
    /// window opens, and `main_windows` is consulted at app launch to
    /// seed the initial window's `WindowConfig`.  Updated continuously
    /// while windows are moving/resizing and persisted on window close
    /// so the next launch restores the user's layout.
    window_state: freminal_common::window_state::WindowState,

    /// Where `window_state` is saved; `None` (tests) means it is never
    /// written.
    window_state_path: Option<std::path::PathBuf>,

    /// Persisted mutable application state (currently just the first-run
    /// onboarding flag).  Lives in `$XDG_STATE_HOME/freminal/state.toml`
    /// (Linux) so read-only/managed `config.toml` installs (NixOS
    /// home-manager, system-wide configs) can still record dismissals
    /// without trying to mutate the config file.
    app_state: freminal_common::app_state::AppState,

    /// Path to `state.toml`, cached so we don't recompute it on every
    /// save.  `None` if the platform base directories cannot be
    /// determined (in which case onboarding dismissal cannot be
    /// persisted — same fallback as today's `config_path == None`).
    app_state_path: Option<std::path::PathBuf>,

    /// Shared, hot-swappable FREC v2 recording handle.
    ///
    /// When the inner `Option<RecordingHandle>` is `Some`, topology,
    /// window, input, and PTY events are emitted by all panes.  The GUI
    /// can toggle recording on and off at runtime by storing a new value
    /// into this swap; every pane observes the change on its next event
    /// without any rewiring.
    recording_swap: freminal_terminal_emulator::recording::RecordingSwap,

    /// Join handle for the currently-active recording writer thread.
    ///
    /// Held on the GUI side so that `toggle_recording` can deterministically
    /// wait for the writer to finalize the file when recording is stopped.
    /// `Some` while a recording is in progress (mirrors `recording_swap`
    /// holding `Some`); `None` when no recording is active.
    recording_join: Option<freminal_terminal_emulator::recording::RecordingJoinHandle>,

    /// Path of the currently-active recording file, if any.
    ///
    /// Used by the menu bar and UI to display the recording destination
    /// and by `toggle_recording` for logging. Mirrors `recording_swap`:
    /// `Some` when a recording is active, `None` otherwise.
    recording_path: Option<std::path::PathBuf>,

    /// Where a new recording's file goes instead of the platform recording
    /// library; `None` means the library. Set only by tests and benchmarks,
    /// which must not write into the user's own.
    recording_dir_override: Option<std::path::PathBuf>,

    /// What the running recording already knows of each window's layout;
    /// `Some` exactly while a recording runs, so that without one there is
    /// nothing to compare the layout with.
    layout_recorder: Option<layout_recorder::LayoutRecorder>,

    /// What is left of [`recording::FINAL_LAYOUT_WAIT`] for windows that end
    /// before the next pass.
    final_wait_left: std::time::Duration,

    /// Whether recording was asked to be turned on or off during this frame.
    recording_toggle: recording::RecordingToggle,

    /// A recording failure noticed but not yet announced; see
    /// [`recording::RecordingFailureNotice`].
    recording_failure_notice: Option<recording::RecordingFailureNotice>,

    /// The config files startup loaded, in order (see
    /// [`freminal_common::config::ConfigFiles`]). "Reload Config" reads
    /// exactly these; empty when startup used only the defaults.
    config_layers: Vec<std::path::PathBuf>,

    /// Maps OS `WindowId` to recording-local u32 identifiers.
    recording_window_ids: HashMap<WindowId, u32>,

    /// Counter for assigning monotonic recording window IDs.
    next_recording_window_id: u32,

    /// Queue of resolved windows waiting to be instantiated as OS windows.
    ///
    /// Populated by `apply_layout`.  Each call to `on_window_created` (for a
    /// non-settings, non-initial window) pops one entry from this queue and
    /// uses it instead of spawning a default single-pane window.
    pending_layout_windows: std::collections::VecDeque<PendingLayoutWindow>,

    /// The layout library directory, resolved once by `main` and handed in
    /// through [`StartupState`]. Saved layouts, the auto-saved session and
    /// startup layout names all resolve against it. `None` when the platform
    /// base directories cannot be determined (and in tests that do not give
    /// one): nothing is discovered, saved or restored.
    layout_library_dir: Option<std::path::PathBuf>,

    /// Cached list of layouts discovered in [`Self::layout_library_dir`].
    ///
    /// Populated at startup and refreshed after `SaveLayout` writes a new
    /// file.  Used to populate the Layouts menu.
    discovered_layouts: Vec<freminal_common::layout::LayoutSummary>,

    /// A layout the user chose from the menu or the picker, waiting to be
    /// applied once `update()` has access to `WindowHandle`. One that would
    /// end a running command gets here only after the user confirms it.
    ///
    /// `None` when no layout application is pending.
    pending_load_layout: Option<std::sync::Arc<SourcedLayout>>,

    /// When `Some`, the Layouts menu is showing an inline name-entry prompt.
    /// The string holds the name being typed; an empty string is a valid
    /// initial state (user hasn't typed yet).
    pending_save_layout: Option<String>,

    /// When `true`, the Help menu "About" dialog is visible.  Rendered as a
    /// small floating `egui::Window` each frame while this is set.
    about_window_open: bool,

    /// First-run welcome overlay state.  Opened automatically at startup
    /// when `self.app_state.first_run_complete` is `false`, or on demand
    /// from the Help menu.  See `gui/welcome.rs`.
    welcome: welcome::WelcomeOverlay,

    /// When `true`, the Help menu "Keybindings..." item was clicked and the
    /// Settings Modal should be opened (or refocused) with the Keybindings
    /// tab selected.  Drained in `update()` next frame.
    pending_open_keybindings: bool,

    /// App-level stack of user-visible transient notifications (toasts).
    ///
    /// Shared across all windows: pushing a toast here makes it visible in
    /// every open window, and dismissing it in one dismisses it everywhere.
    /// Used to surface non-fatal errors such as PTY spawn failures, layout
    /// load errors, and shader compile errors.
    ///
    /// Wrapped in `RefCell` so that `&self` methods (notably the various
    /// PTY-spawn helpers) can push error notifications without forcing a
    /// cascade of `&mut self` through otherwise-read-only call sites.  The
    /// entire GUI runs on a single thread, so `RefCell` is sufficient.
    toasts: std::cell::RefCell<toast::ToastStack>,

    /// The wording of the most recent layout pane that failed to start.
    ///
    /// Only the startup catch-all reads it: it clears the value before the
    /// startup build and takes it after, so a value left by a later layout
    /// load is never shown. A `RefCell` for the same reason as `toasts`:
    /// `spawn_pane_from_leaf` takes `&self`.
    last_layout_spawn_error: std::cell::RefCell<Option<String>>,

    /// Session cache of transmitted OSC 99 icon data, keyed by the `g=` cache
    /// key. Populated when a notification transmits icon bytes with a `g=`; later
    /// notifications sending `g=` alone reuse the cached bytes. Bounded, with
    /// least-recently-used eviction. Session lifetime (never persisted). Single-threaded GUI, so `RefCell` suffices.
    osc99_icon_cache: std::cell::RefCell<osc99::Osc99IconCache>,

    /// Displayed OSC 99 notifications, scoped per pane, for `p=alive` /
    /// `p=close` handling. A pure state machine; see [`osc99::Osc99Registry`].
    osc99_registry: std::cell::RefCell<osc99::Osc99Registry>,

    /// Panes an activated OSC 99 notification asked to focus
    /// ([`osc99::Osc99Effect::FocusPane`]). The effect executor has no window
    /// access, so requests queue here and the next `update()` drains them.
    /// Single-threaded GUI, so `RefCell` suffices.
    osc99_focus_requests: std::cell::RefCell<Vec<osc99::Osc99Origin>>,

    /// OSC 99 requests a frame could not route because a cell they need was
    /// busy, oldest first. The next frame routes them before its own, so
    /// nothing is dropped and the order is kept.
    /// Single-threaded GUI, so `RefCell` suffices.
    deferred_osc99_requests: std::cell::RefCell<Vec<osc99::Osc99Request>>,

    /// An `osc99_filters` change the registry could not take because its cell
    /// was busy, applied at the next opportunity. Holds
    /// only the latest. Single-threaded GUI, so `RefCell` suffices.
    pending_osc99_filter: std::cell::RefCell<Option<osc99::Osc99Filter>>,

    /// What is known about the Linux/BSD notification daemon: assumed until
    /// the service reports its `GetCapabilities` answer or that the bus is
    /// unreachable. Feeds `host_capabilities::host_capabilities`; written only
    /// by the service-event router, which re-broadcasts the capabilities when
    /// the change alters them. Read on every platform (it is
    /// [`freminal_notify::LinuxDaemon::assumed`] throughout where no service
    /// exists). Single-threaded GUI, so `Cell` suffices.
    osc99_daemon: std::cell::Cell<freminal_notify::LinuxDaemon>,

    /// What the live clipboard backend reports (PRIMARY availability, MIME
    /// support): the part of the kitty clipboard capability only a window
    /// handle can answer. Feeds `host_capabilities::host_capabilities`;
    /// written only by `FreminalGui::observe_clipboard_backend`, which
    /// re-broadcasts the capabilities when the change alters them. The
    /// conservative default holds until the first window has been asked.
    /// Single-threaded GUI, so `Cell` suffices.
    clipboard_backend: std::cell::Cell<host_capabilities::ClipboardBackend>,

    /// The one owner of the operating-system notification backends: the
    /// Linux/BSD desktop-notification service (which carries every Linux/BSD
    /// notification, OSC 99 and plain (OSC 9 / 777, command-finished, error)
    /// alike) and the macOS and Windows untracked backend.
    ///
    /// The service is started the first frame the config can route either to
    /// the system leg (`FreminalGui::ensure_notification_service_started`), or
    /// on demand by `FreminalGui::system_notify_sink`, which the Settings
    /// "Test Notification" button also uses with `enabled = false`. Dropping
    /// this struct is the shutdown hook (the windowing layer offers no
    /// other): it stops the service and joins the untracked worker, which
    /// deletes the OSC 99 icon temp files. Declared before `notify_wake`, so
    /// the service stops before its wake-up target goes.
    notifier: freminal_notify::DesktopNotifier,

    /// Where the notification service's repaint wake-ups go: re-pointed at the
    /// window being rendered each frame, so the service can wake an idle GUI.
    notify_wake: notify_wake::NotifyWake,

    /// Windows for which the user has already confirmed a force-close in the
    /// close-guard dialog.  When `on_close_requested` fires for a
    /// window in this set it skips the running-command guard and lets the
    /// close through, then removes the entry.  Avoids re-prompting on the
    /// `ViewportCommand::Close` round trip a Force Close triggers.
    force_close_windows: std::collections::HashSet<WindowId>,

    /// The newest copy delivered to the system clipboard and to the PRIMARY
    /// selection. Both are shared by every window, so this is app-wide: a copy
    /// that finishes after a newer one, from any pane of any window, is dropped
    /// rather than written over it.
    published_copies: panes::copy_request::PublishedCopies,

    /// Set when the application's only/last shell failed to spawn and there
    /// are no live panes anywhere, leaving nothing to render.
    ///
    /// When `Some`, every window without a [`PerWindowState`] renders a
    /// centered fatal-error panel (title + detail + an "Exit" button)
    /// instead of a blank surface.  This prevents the "blank window on a
    /// failed shell spawn" failure mode: a window whose tabs could not be
    /// built is otherwise unrenderable and unrecoverable.
    ///
    /// `(title, detail)` — `title` is a short headline, `detail` carries
    /// the underlying spawn error for the user to act on.
    fatal_error: Option<(String, String)>,

    /// Hash of the TOML last written to `last_session.toml` by the auto-save
    /// path, used to skip redundant writes.
    ///
    /// The session is auto-saved both periodically (a background timer) and on
    /// shutdown.  Most ticks produce a layout identical to the one already on
    /// disk; rather than rewrite an unchanged file every minute (and risk a
    /// pointless write racing a shutdown), we fingerprint the serialized TOML
    /// and only write when it differs from this value.  `None` until the first
    /// successful auto-save.  Only the *automatic* path consults this — an
    /// explicit "Save Layout As..." always writes.
    last_session_fingerprint: Option<u64>,

    /// Whether `last_session.toml` must be copied before a save replaces it.
    /// A `Cell` because the layout-loading code that finds out takes `&self`.
    session_copy: std::cell::Cell<session_backup::SessionCopyNeed>,

    /// What became of the panes restored from `last_session.toml`.
    restored_session: restored_session::RestoredSession,

    /// Set by the background auto-save timer thread (every
    /// [`SESSION_AUTOSAVE_INTERVAL`]) to request that `update()` re-evaluate
    /// whether the session needs saving.  The thread also wakes the event loop
    /// via the repaint proxy so this is observed promptly even at idle.
    session_save_due: Arc<std::sync::atomic::AtomicBool>,

    /// Coverage index of the installed fonts, built once on a background
    /// thread when the app starts and handed to every terminal widget so each
    /// window's font manager finds fallback faces without scanning files.
    fallback_index: font_fallback_index::FallbackIndexHandle,
}

/// What [`FreminalGui`] starts from that production reads off the filesystem
/// or starts as a side effect: the persisted app and window state, the layout
/// library, and the background build of the font fallback index.
///
/// [`StartupState::load`] is the production source; tests inject
/// [`StartupState::default`] (empty) through
/// [`FreminalGui::with_startup_state`] so construction touches no files.
#[derive(Default)]
struct StartupState {
    app_state: freminal_common::app_state::AppState,
    /// Where `app_state` is saved; `None` means it is never written.
    app_state_path: Option<std::path::PathBuf>,
    window_state: freminal_common::window_state::WindowState,
    /// Where `window_state` is saved; `None` means it is never written.
    window_state_path: Option<std::path::PathBuf>,
    /// The layout library directory; `None` means there is none (nothing is
    /// discovered, saved or restored).
    layout_library_dir: Option<std::path::PathBuf>,
    discovered_layouts: Vec<freminal_common::layout::LayoutSummary>,
    /// Layout files that failed to parse, as `(path, error)`.
    layout_errors: Vec<(std::path::PathBuf, String)>,
    /// Coverage index of the installed fonts, shared with every window's
    /// terminal widget. Empty by default, so construction under test starts
    /// no thread and scans no fonts.
    fallback_index: font_fallback_index::FallbackIndexHandle,
}

impl StartupState {
    /// Read the persisted state and discover the layout library in
    /// `layout_library_dir`, which `main` resolved.
    fn load(config: &Config, layout_library_dir: Option<std::path::PathBuf>) -> Self {
        // Load persisted app state (currently just the first-run flag).
        // Lives in `$XDG_STATE_HOME/freminal/state.toml` so NixOS
        // home-manager users with a read-only `config.toml` can still
        // record dismissals.
        let app_state_path = freminal_common::app_state::app_state_path();
        let mut app_state = app_state_path
            .as_deref()
            .map(freminal_common::app_state::AppState::load_or_default)
            .unwrap_or_default();

        // Legacy migration: prior versions stored the dismissal flag in
        // `config.toml` under `[onboarding] first_run_complete`.  If that
        // flag is set and the new state file does not yet record it, copy
        // the value forward (in-memory and best-effort to disk).  We do
        // not delete the legacy field from `config.toml`; on read-only
        // configs we couldn't anyway, and leaving it harmless keeps
        // rollbacks safe.
        if config.onboarding.first_run_complete && !app_state.first_run_complete {
            app_state.first_run_complete = true;
            if let Some(path) = app_state_path.as_deref()
                && let Err(e) = app_state.save(path)
            {
                // Migration failure is non-fatal: the legacy config flag
                // still suppresses the overlay this session, and the
                // user will be re-prompted next launch if it stays
                // unwritable (extremely unlikely for $XDG_STATE_HOME).
                tracing::warn!(
                    "Failed to migrate first_run_complete to {}: {e}",
                    path.display()
                );
            }
        }

        // Discover layouts once at startup. Any parse errors are
        // surfaced as a single aggregated toast after the app is built so
        // the user notices broken layout files (otherwise they silently
        // disappear from the Layouts menu).
        let (discovered_layouts, layout_errors) = layout_library_dir.as_deref().map_or_else(
            || (Vec::new(), Vec::new()),
            freminal_common::layout::discover_layouts_with_errors,
        );

        let window_state_path = freminal_common::window_state::window_state_path();
        Self {
            app_state,
            app_state_path,
            window_state: window_state_path
                .as_deref()
                .map(freminal_common::window_state::WindowState::load_or_default)
                .unwrap_or_default(),
            window_state_path,
            layout_library_dir,
            discovered_layouts,
            layout_errors,
            fallback_index: font_fallback_index::FallbackIndexHandle::spawn_system_build(),
        }
    }
}

/// [`FreminalGui::recording_window_id`] over the two fields it uses, for a
/// caller that holds another part of the app borrowed.
fn assign_recording_window_id(
    ids: &mut HashMap<WindowId, u32>,
    next: &mut u32,
    wid: WindowId,
) -> u32 {
    *ids.entry(wid).or_insert_with(|| {
        let id = *next;
        *next += 1;
        id
    })
}

impl FreminalGui {
    fn new(
        config: Config,
        args: Args,
        repaint_handle: Arc<OnceLock<(RepaintProxy, WindowId)>>,
        config_files: freminal_common::config::ConfigFiles,
        layout_library_dir: Option<std::path::PathBuf>,
        window_post: Arc<Mutex<WindowPostRenderer>>,
        recording_swap: freminal_terminal_emulator::recording::RecordingSwap,
    ) -> Self {
        let startup = StartupState::load(&config, layout_library_dir);
        Self::with_startup_state(
            config,
            args,
            repaint_handle,
            config_files,
            window_post,
            recording_swap,
            startup,
        )
    }

    #[allow(clippy::too_many_arguments)] // Constructor naturally needs all initialization params.
    #[allow(clippy::too_many_lines)] // Constructor: sequential field init.
    fn with_startup_state(
        config: Config,
        args: Args,
        repaint_handle: Arc<OnceLock<(RepaintProxy, WindowId)>>,
        config_files: freminal_common::config::ConfigFiles,
        window_post: Arc<Mutex<WindowPostRenderer>>,
        recording_swap: freminal_terminal_emulator::recording::RecordingSwap,
        startup: StartupState,
    ) -> Self {
        let StartupState {
            app_state,
            app_state_path,
            window_state,
            window_state_path,
            layout_library_dir,
            discovered_layouts,
            layout_errors,
            fallback_index,
        } = startup;
        let freminal_common::config::ConfigFiles {
            explicit: config_path,
            layers: config_layers,
            candidates: config_candidates,
        } = config_files;

        // Push pending shader to the shared WindowPostRenderer.  The first
        // window's tab is spawned lazily in `on_window_created`, so any
        // per-tab initial state (ThemeModeUpdate, background image) is
        // applied there rather than here.
        let initial_shader_src: Option<String> = config.shader.path.as_ref().and_then(|p| {
            std::fs::read_to_string(p)
                .map_err(|e| {
                    error!("Failed to read initial shader file '{}': {e}", p.display());
                })
                .ok()
        });
        if let Some(src) = initial_shader_src
            && let Ok(mut wpr) = window_post.lock()
        {
            wpr.pending_shader = Some(Some(src));
        }

        let binding_map = config.build_binding_map().unwrap_or_else(|e| {
            error!("Failed to build binding map from config: {e}. Using defaults.");
            freminal_common::keybindings::BindingMap::default()
        });

        let paste_guard = paste_guard::PasteGuard::new(&config.paste_guard);

        // Open the welcome overlay automatically on first launch (before
        // the user has seen — or dismissed — it).  The flag is persisted
        // to `state.toml` on dismissal so subsequent launches skip it.
        let mut welcome_overlay = welcome::WelcomeOverlay::new();
        if !app_state.first_run_complete {
            welcome_overlay.open();
        }

        // Initialize the chrome style profile from the persisted config
        // ([chrome] profile = "modern"|"retro"). Captured before
        // `config` is moved into the struct literal below.
        let gui_theme = config.chrome.profile.defaults();

        let applied_preview = visual_preview::VisualPreview::from_config(&config);
        let font_preview_debounce =
            visual_preview::DebouncedPreview::new(applied_preview.font.clone());
        let background_image_preview_debounce =
            visual_preview::DebouncedPreview::new(applied_preview.background_image_path.clone());
        let shader_preview_debounce =
            visual_preview::DebouncedPreview::new(applied_preview.shader_path.clone());

        // The user's OSC 99 filter rules, compiled once from the loaded
        // config (and again on every config apply). Invalid rules are logged.
        let mut osc99_registry = osc99::Osc99Registry::default();
        osc99_registry.set_filter(osc99::Osc99Filter::compile_logged(
            &config.notifications.osc99_filters,
        ));

        let notify_wake = notify_wake::NotifyWake::default();
        // A `--recording-path` recording is already running here.
        let layout_recorder = recording_swap.load_full().map(|recording| {
            recording.wake_on_failure(notify_wake.broadcast_waker());
            layout_recorder::LayoutRecorder::default()
        });

        let app = Self {
            windows: HashMap::new(),
            binding_map,
            paste_guard,
            config,
            gui_theme,
            preview_theme: None,
            applied_preview,
            menu_bar_override: menu_bar_visibility::MenuBarSessionOverride::default(),
            font_preview_debounce,
            background_image_preview_debounce,
            shader_preview_debounce,
            shader_error_route: visual_preview::ShaderErrorRoute::default(),
            args,
            settings_modal: SettingsModal::new(config_path)
                .with_layer_candidates(config_candidates),
            pane_id_gen: Arc::new(Mutex::new(panes::PaneIdGenerator::new(1))),
            initial_state: Some(InitialWindowState {
                window_post,
                repaint_handle,
            }),
            icon: None,
            settings_owner: None,
            settings_window_id: None,
            settings_fonts: None,
            pending_settings_window: false,
            pending_focus_settings: false,
            quit_all_pending: std::collections::HashSet::new(),
            closing_window_gl: HashMap::new(),
            window_state,
            window_state_path,
            app_state,
            app_state_path,
            recording_swap,
            recording_join: None,
            recording_path: None,
            recording_dir_override: None,
            layout_recorder,
            final_wait_left: recording::FINAL_LAYOUT_WAIT,
            recording_toggle: recording::RecordingToggle::default(),
            recording_failure_notice: None,
            config_layers,
            recording_window_ids: HashMap::new(),
            next_recording_window_id: 0,
            pending_layout_windows: std::collections::VecDeque::new(),
            layout_library_dir,
            discovered_layouts,
            pending_load_layout: None,
            pending_save_layout: None,
            about_window_open: false,
            welcome: welcome_overlay,
            pending_open_keybindings: false,
            toasts: std::cell::RefCell::new(toast::ToastStack::default()),
            last_layout_spawn_error: std::cell::RefCell::new(None),
            osc99_icon_cache: std::cell::RefCell::new(osc99::Osc99IconCache::default()),
            osc99_registry: std::cell::RefCell::new(osc99_registry),
            osc99_focus_requests: std::cell::RefCell::new(Vec::new()),
            deferred_osc99_requests: std::cell::RefCell::new(Vec::new()),
            pending_osc99_filter: std::cell::RefCell::new(None),
            osc99_daemon: std::cell::Cell::new(freminal_notify::LinuxDaemon::assumed()),
            clipboard_backend: std::cell::Cell::new(host_capabilities::ClipboardBackend::default()),
            notifier: freminal_notify::DesktopNotifier::new(app_icon::notify_assets(), {
                let wake = notify_wake.clone();
                move || wake.waker()
            }),
            notify_wake,
            force_close_windows: std::collections::HashSet::new(),
            published_copies: panes::copy_request::PublishedCopies::default(),
            fatal_error: None,
            last_session_fingerprint: None,
            session_copy: std::cell::Cell::new(session_backup::SessionCopyNeed::NotNeeded),
            restored_session: restored_session::RestoredSession::new(),
            session_save_due: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            fallback_index,
        };

        if !layout_errors.is_empty() {
            let count = layout_errors.len();
            let detail = layout_errors
                .iter()
                .map(|(path, err)| format!("{}: {err}", path.display()))
                .collect::<Vec<_>>()
                .join("\n");
            let title = if count == 1 {
                "1 layout failed to load".to_owned()
            } else {
                format!("{count} layouts failed to load")
            };
            app.push_error_toast(title, Some(detail));
        }

        app
    }

    /// Get or assign a recording-local u32 ID for the given OS `WindowId`.
    fn recording_window_id(&mut self, wid: WindowId) -> u32 {
        assign_recording_window_id(
            &mut self.recording_window_ids,
            &mut self.next_recording_window_id,
            wid,
        )
    }

    /// Push an error toast onto the app-level toast stack.
    ///
    /// Takes `&self` because the stack lives behind a `RefCell`.  If the
    /// borrow happens to be contended (which should not happen on a single
    /// thread unless two sites on the call stack both attempt to push), the
    /// push is silently dropped after logging — user-visible notification
    /// is best-effort by design.
    pub(super) fn push_error_toast(&self, title: impl Into<String>, detail: Option<String>) {
        match self.toasts.try_borrow_mut() {
            Ok(mut stack) => stack.error(title, detail),
            Err(_) => {
                tracing::warn!("toast stack was already borrowed; dropping error toast");
            }
        }
    }

    /// Wake every terminal window that displays the toast stack, if a producer
    /// changed it since the last call.
    ///
    /// The stack is shared, but each terminal window draws it only inside its
    /// own frame. A producer that ran where the stack is not drawn (the
    /// Settings window's test buttons, another window's frame, a window
    /// creation failure) or after this window's draw would otherwise leave the
    /// toast invisible until some unrelated frame. Called at the end of every
    /// `update()` and window callback that can push; a stack nobody changed
    /// wakes nothing, so an idle frame never requests another.
    ///
    /// The window being updated is in `self.windows` by then (it is reinserted
    /// before the frame ends), so one pass over the map covers it. The
    /// Settings window is not in the map and never draws toasts.
    pub(super) fn wake_toast_displays(&self, sink: &impl follow_up_frame::RepaintSink) {
        self.wake_toast_displays_among(self.windows.keys().copied(), sink);
    }

    /// [`Self::wake_toast_displays`] for every window but `withheld`, which is
    /// getting no frames: asking it for one would only start the wait for the
    /// next frame that does not come. It draws the stack when it is back.
    pub(super) fn wake_toast_displays_except(
        &self,
        withheld: WindowId,
        sink: &impl follow_up_frame::RepaintSink,
    ) {
        let others = self.windows.keys().copied().filter(|&id| id != withheld);
        self.wake_toast_displays_among(others, sink);
    }

    /// Take the stack's change record and wake the windows it concerns, out of
    /// `displaying`.
    fn wake_toast_displays_among(
        &self,
        displaying: impl Iterator<Item = WindowId>,
        sink: &impl follow_up_frame::RepaintSink,
    ) {
        let change = match self.toasts.try_borrow_mut() {
            Ok(mut stack) => stack.take_change(),
            // Contended: leave the record for the next call rather than lose it.
            Err(_) => return,
        };
        for window_id in change.windows_to_wake(displaying) {
            sink.request_repaint(window_id);
        }
    }

    /// Returns `true` when at least one open window currently holds a live
    /// [`PerWindowState`] (i.e. there is something renderable with a PTY).
    ///
    /// Used to decide whether a failed shell spawn is *fatal* (no panes
    /// anywhere -> show the fatal-error panel) or merely *non-fatal* (other
    /// shells alive -> show a toast and skip the broken pane).  The
    /// settings window is intentionally not a `PerWindowState`, so it does
    /// not count as a live terminal window here.
    pub(super) fn has_live_window(&self) -> bool {
        !self.windows.is_empty()
    }

    /// Record a fatal startup failure so the next frame renders the
    /// fatal-error panel (title + detail + Exit) instead of a blank window.
    ///
    /// Only the first failure is retained; subsequent calls are ignored so
    /// the earliest, most actionable message survives.
    pub(super) fn set_fatal_error(&mut self, title: impl Into<String>, detail: impl Into<String>) {
        if self.fatal_error.is_none() {
            self.fatal_error = Some((title.into(), detail.into()));
        }
    }

    /// Push a best-effort informational toast.  Same borrow semantics as
    /// [`Self::push_error_toast`].
    pub(super) fn push_info_toast(&self, title: impl Into<String>, detail: Option<String>) {
        match self.toasts.try_borrow_mut() {
            Ok(mut stack) => stack.info(title, detail),
            Err(_) => {
                tracing::warn!("toast stack was already borrowed; dropping info toast");
            }
        }
    }

    /// Route a freminal-derived, toast-only notification through its
    /// per-category routing policy (see
    /// [`NotificationRouter::route_freminal_toast`]). Best-effort with the
    /// same borrow semantics as [`Self::push_info_toast`]: if the toast
    /// stack is already borrowed, the toast is dropped after a warning.
    ///
    /// `&self` because the stack lives behind a `RefCell` and `config` is a
    /// plain field.
    pub(super) fn route_freminal_toast(
        &self,
        category: freminal_common::config::FreminalToastCategory,
        kind: toast::ToastKind,
        title: impl Into<String>,
        detail: Option<String>,
        placement: toast::ToastPlacement,
    ) {
        match self.toasts.try_borrow_mut() {
            Ok(mut stack) => {
                notifications::NotificationRouter::route_freminal_toast(
                    category,
                    kind,
                    title,
                    detail,
                    placement,
                    &self.config.notifications,
                    &mut stack,
                );
            }
            Err(_) => {
                tracing::warn!("toast stack was already borrowed; dropping freminal toast");
            }
        }
    }

    /// Compute the initial PTY terminal size from the window's pixel
    /// dimensions and the cell size.
    ///
    /// The grid is as many whole cells as fit the window. The pixel size sent
    /// to the PTY is that grid at the cell size (columns x cell width by rows
    /// x cell height), not the window's own size, so it matches `CSI 14 t` and
    /// every later resize. Falls back to [`DEFAULT_WIDTH`]x[`DEFAULT_HEIGHT`]
    /// cells if the cell size is zero (font not yet measured) or the window
    /// size is zero; the pixel size is then `0` on an axis with no cell size.
    fn compute_initial_size(
        pixel_width: u32,
        pixel_height: u32,
        cell_width: u32,
        cell_height: u32,
    ) -> pty::SpawnSize {
        let pw = pixel_width.value_as::<usize>().unwrap_or(0);
        let ph = pixel_height.value_as::<usize>().unwrap_or(0);
        let cw = cell_width.value_as::<usize>().unwrap_or(0);
        let ch = cell_height.value_as::<usize>().unwrap_or(0);

        let (cols, rows) = if cw == 0 || ch == 0 || pw == 0 || ph == 0 {
            (usize::from(DEFAULT_WIDTH), usize::from(DEFAULT_HEIGHT))
        } else {
            ((pw / cw).max(1), (ph / ch).max(1))
        };
        tab_spawning::spawn_size_for_grid(cols, rows, cell_width, cell_height)
    }
}

pub use run::run;

#[cfg(test)]
mod multi_window_tests {
    use freminal_common::keybindings::{
        BindingKey, BindingMap, BindingModifiers, KeyAction, KeyCombo,
    };

    // ── NewWindow keybinding ────────────────────────────────────────────────

    /// `KeyAction::NewWindow` must appear in `KeyAction::ALL` so that the
    /// settings modal and key-binding serialisation can discover it.
    #[test]
    fn new_window_action_is_in_all() {
        assert!(
            KeyAction::ALL.contains(&KeyAction::NewWindow),
            "KeyAction::NewWindow missing from KeyAction::ALL"
        );
    }

    /// The `name()` method must return the canonical TOML key used in
    /// `config_example.toml` and written by the settings modal.
    #[test]
    fn new_window_action_name() {
        assert_eq!(KeyAction::NewWindow.name(), "new_window");
    }

    /// The `display_label()` must be a human-readable string for the UI.
    #[test]
    fn new_window_action_display_label() {
        assert_eq!(KeyAction::NewWindow.display_label(), "New Window");
    }

    /// `FromStr` round-trip: parsing the canonical name must recover the
    /// `NewWindow` variant.
    #[test]
    fn new_window_action_from_str_round_trips() {
        use std::str::FromStr;
        let Ok(parsed) = KeyAction::from_str("new_window") else {
            panic!("parse failed")
        };
        assert_eq!(parsed, KeyAction::NewWindow);
    }

    // ── Default binding ─────────────────────────────────────────────────────

    /// `BindingMap::default()` must bind `Ctrl+Shift+N` to `NewWindow`.
    /// This is the advertised default in `config_example.toml`.
    #[test]
    fn default_binding_map_contains_new_window() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::N, BindingModifiers::CTRL_SHIFT);
        let action = map.lookup(&combo);
        assert_eq!(
            action,
            Some(KeyAction::NewWindow),
            "Ctrl+Shift+N should be bound to NewWindow in the default map"
        );
    }

    /// `NewWindow` must be discoverable by action — the reverse lookup from
    /// action to combo must return a non-empty list so the settings modal can
    /// display the current binding.
    #[test]
    fn default_binding_map_new_window_is_discoverable() {
        let map = BindingMap::default();
        let combos = map.all_combos_for(KeyAction::NewWindow);
        assert!(
            !combos.is_empty(),
            "NewWindow must have at least one combo in the default binding map"
        );
    }

    // ── Args Clone ──────────────────────────────────────────────────────────

    /// `Args` must implement `Clone` so that each window can hold an
    /// independent copy for spawning new PTY tabs.  This test is a
    /// compile-time check disguised as a runtime assertion.
    #[test]
    fn args_implements_clone() {
        use clap::Parser;
        use freminal_common::args::Args;
        // Parse from an empty argv (just the program name) to get a default Args.
        let args = Args::parse_from(["freminal"]);
        // Clone into a separate binding to verify the trait is implemented.
        // The clone is used so the compiler doesn't elide it.
        let cloned = args.clone();
        assert_eq!(cloned.show_all_debug, args.show_all_debug);
        // If Args does not derive Clone this file will not compile.
    }
}

#[cfg(test)]
mod initial_size_tests {
    use super::FreminalGui;
    use freminal_common::terminal_size::{DEFAULT_HEIGHT, DEFAULT_WIDTH};

    #[test]
    fn initial_size_is_the_fitting_grid_at_cell_size() {
        // 1000x700 window, 9x17 cells: 111 columns (999 px), 41 rows (697 px).
        let spawn = FreminalGui::compute_initial_size(1000, 700, 9, 17);
        assert_eq!(
            spawn.cell_px,
            (9, 17),
            "the cell size is carried as measured"
        );
        let size = spawn.terminal;
        assert_eq!((size.width, size.height), (111, 41));
        assert_eq!(size.pixel_width, 111 * 9, "columns x cell width");
        assert_eq!(size.pixel_height, 41 * 17, "rows x cell height");
    }

    #[test]
    fn initial_size_without_a_window_size_uses_the_default_grid_at_cell_size() {
        let size = FreminalGui::compute_initial_size(0, 0, 9, 17).terminal;
        assert_eq!(
            (size.width, size.height),
            (usize::from(DEFAULT_WIDTH), usize::from(DEFAULT_HEIGHT))
        );
        assert_eq!(size.pixel_width, usize::from(DEFAULT_WIDTH) * 9);
        assert_eq!(size.pixel_height, usize::from(DEFAULT_HEIGHT) * 17);
    }

    #[test]
    fn initial_size_without_a_cell_size_has_unknown_pixels() {
        let size = FreminalGui::compute_initial_size(1000, 700, 0, 0).terminal;
        assert_eq!(
            (size.width, size.height),
            (usize::from(DEFAULT_WIDTH), usize::from(DEFAULT_HEIGHT))
        );
        assert_eq!((size.pixel_width, size.pixel_height), (0, 0));
    }
}

#[cfg(test)]
mod toast_wake_tests {
    use super::test_support::{RecordingSink, gui_with_windows};
    use freminal_common::config::Config;
    use freminal_windowing::WindowId;

    #[test]
    fn a_toast_change_requests_one_repaint_per_displaying_window() {
        let (gui, _panes) = gui_with_windows(&Config::default(), &[1, 1, 1]);
        let sink = RecordingSink::default();

        gui.push_info_toast("hello", None);
        gui.wake_toast_displays(&sink);

        let requests = sink.requests();
        let woken: std::collections::HashSet<WindowId> = requests.iter().copied().collect();
        let expected: std::collections::HashSet<WindowId> =
            (1..=3).map(WindowId::for_test).collect();
        assert_eq!(requests.len(), 3, "one request per window, none repeated");
        assert_eq!(woken, expected, "every terminal window is woken");
    }

    #[test]
    fn a_toast_change_is_delivered_once() {
        let (gui, _panes) = gui_with_windows(&Config::default(), &[1, 1]);
        let sink = RecordingSink::default();

        gui.push_error_toast("boom", None);
        gui.wake_toast_displays(&sink);
        let after_first = sink.requests().len();
        gui.wake_toast_displays(&sink);

        assert_eq!(after_first, 2);
        assert_eq!(
            sink.requests().len(),
            after_first,
            "the record was consumed by the first call"
        );
    }

    #[test]
    fn a_toast_from_a_withheld_window_wakes_the_others_and_not_that_one() {
        let (gui, _panes) = gui_with_windows(&Config::default(), &[1, 1]);
        let sink = RecordingSink::default();

        gui.push_info_toast("hello", None);
        gui.wake_toast_displays_except(WindowId::for_test(1), &sink);
        assert_eq!(sink.requests(), [WindowId::for_test(2)]);

        gui.wake_toast_displays(&sink);
        assert_eq!(sink.requests().len(), 1, "the record was consumed");
    }

    #[test]
    fn an_idle_frame_requests_no_toast_repaint() {
        let (gui, _panes) = gui_with_windows(&Config::default(), &[1, 1]);
        let sink = RecordingSink::default();

        gui.wake_toast_displays(&sink);

        assert_eq!(sink.requests(), []);
    }
}

#[cfg(test)]
mod fallback_index_sharing_tests {
    use super::StartupState;
    use super::font_fallback_index::{FallbackIndex, FallbackIndexHandle};
    use super::test_support::gui_with_startup;
    use freminal_common::config::Config;
    use freminal_windowing::WindowId;
    use std::sync::Arc;

    static THAI: &[u8] =
        include_bytes!("../../tests/data/fonts/NotoSansThai/NotoSansThai-Subset.ttf");

    #[test]
    fn every_window_resolves_fallback_faces_through_the_one_app_index() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("thai.ttf");
        std::fs::write(&path, THAI).unwrap();
        let mut db = fontdb::Database::new();
        db.load_font_file(&path).unwrap();
        let handle = FallbackIndexHandle::ready(FallbackIndex::build(&db));
        let shared = handle.get().expect("the handle starts ready");
        assert_eq!(shared.face_count(), 1);

        let startup = StartupState {
            fallback_index: handle,
            ..StartupState::default()
        };
        let (mut gui, _panes) = gui_with_startup(&Config::default(), &[1, 1], startup);

        for n in 1..=2 {
            let window = gui
                .windows
                .get_mut(&WindowId::for_test(n))
                .expect("the window exists");
            let seen = window
                .terminal_widget
                .font_manager_mut()
                .fallback_index()
                .get()
                .expect("the window's font manager has the ready index");
            assert!(
                Arc::ptr_eq(&seen, &shared),
                "window {n} must share the app's index, not build its own"
            );
        }
    }
}

#[cfg(test)]
mod config_candidates_tests {
    use std::sync::{Arc, Mutex, OnceLock};

    use clap::Parser;
    use freminal_common::args::Args;
    use freminal_common::config::{Config, ConfigFiles, ConfigLayerCandidates};

    use super::FreminalGui;
    use super::StartupState;
    use super::renderer::WindowPostRenderer;

    #[test]
    fn settings_is_given_the_files_the_next_start_chooses_from() {
        let candidates = ConfigLayerCandidates {
            system: Some("system.toml".into()),
            user: Some("user.toml".into()),
            freminal_config: Some("later.toml".into()),
        };
        let files = ConfigFiles {
            candidates: candidates.clone(),
            ..ConfigFiles::default()
        };

        let gui = FreminalGui::with_startup_state(
            Config::default(),
            Args::parse_from(["freminal"]),
            Arc::new(OnceLock::new()),
            files,
            Arc::new(Mutex::new(WindowPostRenderer::new())),
            Arc::new(arc_swap::ArcSwapOption::empty()),
            StartupState::default(),
        );

        assert_eq!(gui.settings_modal.layer_candidates(), &candidates);
    }
}
