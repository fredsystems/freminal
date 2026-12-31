// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Where each configuration option appears in the Settings window and the release that added it.
//!
//! Where each configuration option can be set in the Settings window, and the
//! release that introduced it.
//!
//! This table is published in the configuration reference. Every
//! configuration option needs a row in
//! [`OPTION_REFERENCES`]: either the
//! place in the Settings window where it is edited, or
//! [`SettingsControl::NotShown`]
//! when it deliberately has no control there.
//!
//! A new option declares the upcoming release as its `since` value: the
//! workspace version without its pre-release suffix.

use std::fmt;

/// A tab of the Settings window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    /// Font family, size, line height and ligatures.
    Font,
    /// Cursor shape, blinking and trail.
    Cursor,
    /// Colour theme selection.
    Theme,
    /// The shell program and the terminal name it is told about.
    Shell,
    /// Named sets of settings a pane can be opened with.
    Presets,
    /// Scrollback history size.
    Scrollback,
    /// Log file and log level.
    Logging,
    /// Window appearance, background image, shader and selection behaviour.
    Ui,
    /// Tab bar behaviour and tab titles.
    Tabs,
    /// Shell integration, command blocks and the progress indicator.
    ShellIntegration,
    /// The terminal bell.
    Bell,
    /// Desktop and in-window notifications.
    Notifications,
    /// Permissions for programs running in the terminal, and the close and paste guards.
    Security,
    /// Keyboard shortcuts and keyboard behaviour.
    Keybindings,
    /// What opens at startup, and saved layouts.
    Startup,
}

impl SettingsTab {
    /// All tabs in display order.
    pub const ALL: [Self; 15] = [
        Self::Font,
        Self::Cursor,
        Self::Theme,
        Self::Shell,
        Self::Presets,
        Self::Scrollback,
        Self::Logging,
        Self::Ui,
        Self::Tabs,
        Self::ShellIntegration,
        Self::Bell,
        Self::Notifications,
        Self::Security,
        Self::Keybindings,
        Self::Startup,
    ];

    /// The text shown on the tab.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Font => "Font",
            Self::Cursor => "Cursor",
            Self::Theme => "Theme",
            Self::Shell => "Shell",
            Self::Presets => "Presets",
            Self::Scrollback => "Scrollback",
            Self::Logging => "Logging",
            Self::Ui => "UI",
            Self::Tabs => "Tabs",
            Self::ShellIntegration => "Shell Integration",
            Self::Bell => "Bell",
            Self::Notifications => "Notifications",
            Self::Security => "Security",
            Self::Keybindings => "Keybindings",
            Self::Startup => "Startup",
        }
    }
}

/// A headed section inside a tab of the Settings window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsGroup {
    /// "Shell Integration" section of the Shell Integration tab.
    ShellIntegration,
    /// "Command Blocks" section of the Shell Integration tab.
    CommandBlocks,
    /// "Progress Indicator" section of the Shell Integration tab.
    ProgressIndicator,
    /// "Sources" section of the Notifications tab.
    NotificationSources,
    /// "Routing" section of the Notifications tab.
    NotificationRouting,
    /// "Template" section of the Notifications tab.
    NotificationTemplate,
    /// "Bell" section of the Notifications tab.
    NotificationBell,
    /// "OSC 99 filters" section of the Notifications tab.
    Osc99Filters,
    /// "Freminal toasts" section of the Notifications tab.
    FreminalToasts,
    /// "Close Guard" section of the Security tab.
    CloseGuard,
    /// "Paste Guard" section of the Security tab.
    PasteGuard,
    /// "Startup & Layouts" heading of the Startup tab.
    StartupAndLayouts,
    /// "Session Restore" section of the Startup tab.
    SessionRestore,
    /// "Default Layout" section of the Startup tab.
    DefaultLayout,
    /// "Layout Library" section of the Startup tab.
    LayoutLibrary,
}

impl SettingsGroup {
    /// All groups, tab by tab in display order.
    pub const ALL: [Self; 15] = [
        Self::ShellIntegration,
        Self::CommandBlocks,
        Self::ProgressIndicator,
        Self::NotificationSources,
        Self::NotificationRouting,
        Self::NotificationTemplate,
        Self::NotificationBell,
        Self::Osc99Filters,
        Self::FreminalToasts,
        Self::CloseGuard,
        Self::PasteGuard,
        Self::StartupAndLayouts,
        Self::SessionRestore,
        Self::DefaultLayout,
        Self::LayoutLibrary,
    ];

    /// The heading text the Settings window draws for this group.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ShellIntegration => "Shell Integration",
            Self::CommandBlocks => "Command Blocks",
            Self::ProgressIndicator => "Progress Indicator",
            Self::NotificationSources => "Sources",
            Self::NotificationRouting => "Routing",
            Self::NotificationTemplate => "Template",
            Self::NotificationBell => "Bell",
            Self::Osc99Filters => "OSC 99 filters",
            Self::FreminalToasts => "Freminal toasts",
            Self::CloseGuard => "Close Guard",
            Self::PasteGuard => "Paste Guard",
            Self::StartupAndLayouts => "Startup & Layouts",
            Self::SessionRestore => "Session Restore",
            Self::DefaultLayout => "Default Layout",
            Self::LayoutLibrary => "Layout Library",
        }
    }

    /// The tab this group is drawn in.
    #[must_use]
    pub const fn tab(self) -> SettingsTab {
        match self {
            Self::ShellIntegration | Self::CommandBlocks | Self::ProgressIndicator => {
                SettingsTab::ShellIntegration
            }
            Self::NotificationSources
            | Self::NotificationRouting
            | Self::NotificationTemplate
            | Self::NotificationBell
            | Self::Osc99Filters
            | Self::FreminalToasts => SettingsTab::Notifications,
            Self::CloseGuard | Self::PasteGuard => SettingsTab::Security,
            Self::StartupAndLayouts
            | Self::SessionRestore
            | Self::DefaultLayout
            | Self::LayoutLibrary => SettingsTab::Startup,
        }
    }
}

/// Where one control for an option is drawn in the Settings window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsLocation {
    /// Directly in a tab, under no heading.
    Tab(SettingsTab),
    /// Under a heading, which also fixes the tab.
    Group(SettingsGroup),
}

impl SettingsLocation {
    /// The tab the control is in.
    #[must_use]
    pub const fn tab(self) -> SettingsTab {
        match self {
            Self::Tab(tab) => tab,
            Self::Group(group) => group.tab(),
        }
    }

    /// The heading the control is under, if any.
    #[must_use]
    pub const fn group(self) -> Option<SettingsGroup> {
        match self {
            Self::Tab(_) => None,
            Self::Group(group) => Some(group),
        }
    }
}

/// Whether the Settings window has a control for an option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsControl {
    /// The option can be set in the Settings window at these places.
    Shown(&'static [SettingsLocation]),
    /// The option can only be set in the config file; the Settings window has
    /// no control for it.
    NotShown,
}

impl SettingsControl {
    /// The places the option can be set; empty when it is not shown.
    #[must_use]
    pub const fn locations(self) -> &'static [SettingsLocation] {
        match self {
            Self::Shown(locations) => locations,
            Self::NotShown => &[],
        }
    }
}

/// A release number, as `major.minor.patch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReleaseVersion {
    /// Major version.
    pub major: u16,
    /// Minor version.
    pub minor: u16,
    /// Patch version.
    pub patch: u16,
}

impl ReleaseVersion {
    /// Build a release number.
    #[must_use]
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }
}

impl fmt::Display for ReleaseVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// The reference facts for one configuration option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptionReference {
    /// The dotted `section.key` path as written in `config.toml`.
    pub key: &'static str,
    /// Where the option can be set in the Settings window.
    pub settings: SettingsControl,
    /// The release that introduced the option.
    pub since: ReleaseVersion,
}

/// Builds one table row; it exists only to keep the table one row per line.
const fn row(
    key: &'static str,
    settings: SettingsControl,
    since: ReleaseVersion,
) -> OptionReference {
    OptionReference {
        key,
        settings,
        since,
    }
}

/// Release 0.1.0.
const V0_1_0: ReleaseVersion = ReleaseVersion::new(0, 1, 0);
/// Release 0.1.1.
const V0_1_1: ReleaseVersion = ReleaseVersion::new(0, 1, 1);
/// Release 0.2.0.
const V0_2_0: ReleaseVersion = ReleaseVersion::new(0, 2, 0);
/// Release 0.3.0.
const V0_3_0: ReleaseVersion = ReleaseVersion::new(0, 3, 0);
/// Release 0.4.0.
const V0_4_0: ReleaseVersion = ReleaseVersion::new(0, 4, 0);
/// Release 0.5.0.
const V0_5_0: ReleaseVersion = ReleaseVersion::new(0, 5, 0);
/// Release 0.7.0.
const V0_7_0: ReleaseVersion = ReleaseVersion::new(0, 7, 0);
/// Release 0.8.0.
const V0_8_0: ReleaseVersion = ReleaseVersion::new(0, 8, 0);
/// Release 0.9.0.
const V0_9_0: ReleaseVersion = ReleaseVersion::new(0, 9, 0);
/// Release 0.10.0.
const V0_10_0: ReleaseVersion = ReleaseVersion::new(0, 10, 0);
/// Release 0.11.2.
const V0_11_2: ReleaseVersion = ReleaseVersion::new(0, 11, 2);
/// Release 0.12.0.
const V0_12_0: ReleaseVersion = ReleaseVersion::new(0, 12, 0);
/// Release 0.13.0.
const V0_13_0: ReleaseVersion = ReleaseVersion::new(0, 13, 0);
/// Release 0.13.1.
const V0_13_1: ReleaseVersion = ReleaseVersion::new(0, 13, 1);
/// Release 0.13.2.
const V0_13_2: ReleaseVersion = ReleaseVersion::new(0, 13, 2);
/// Release 0.13.3.
const V0_13_3: ReleaseVersion = ReleaseVersion::new(0, 13, 3);
/// Release 0.13.4.
const V0_13_4: ReleaseVersion = ReleaseVersion::new(0, 13, 4);
/// Release 0.14.0.
const V0_14_0: ReleaseVersion = ReleaseVersion::new(0, 14, 0);

const FONT: SettingsControl = SettingsControl::Shown(&[SettingsLocation::Tab(SettingsTab::Font)]);
const CURSOR: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Tab(SettingsTab::Cursor)]);
const THEME: SettingsControl = SettingsControl::Shown(&[SettingsLocation::Tab(SettingsTab::Theme)]);
const SHELL: SettingsControl = SettingsControl::Shown(&[SettingsLocation::Tab(SettingsTab::Shell)]);
const LOGGING: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Tab(SettingsTab::Logging)]);
const SCROLLBACK: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Tab(SettingsTab::Scrollback)]);
const UI: SettingsControl = SettingsControl::Shown(&[SettingsLocation::Tab(SettingsTab::Ui)]);
const TABS: SettingsControl = SettingsControl::Shown(&[SettingsLocation::Tab(SettingsTab::Tabs)]);
const BELL: SettingsControl = SettingsControl::Shown(&[SettingsLocation::Tab(SettingsTab::Bell)]);
const BELL_AND_NOTIFICATIONS: SettingsControl = SettingsControl::Shown(&[
    SettingsLocation::Tab(SettingsTab::Bell),
    SettingsLocation::Group(SettingsGroup::NotificationBell),
]);
const SECURITY: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Tab(SettingsTab::Security)]);
const PASTE_GUARD: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Group(SettingsGroup::PasteGuard)]);
const CLOSE_GUARD: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Group(SettingsGroup::CloseGuard)]);
const SHELL_INTEGRATION: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Group(SettingsGroup::ShellIntegration)]);
const COMMAND_BLOCKS: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Group(SettingsGroup::CommandBlocks)]);
const NOTIFICATIONS: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Tab(SettingsTab::Notifications)]);
const SOURCES: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Group(SettingsGroup::NotificationSources)]);
const ROUTING: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Group(SettingsGroup::NotificationRouting)]);
const TEMPLATE: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Group(SettingsGroup::NotificationTemplate)]);
const OSC99_FILTERS: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Group(SettingsGroup::Osc99Filters)]);
const TOASTS: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Group(SettingsGroup::FreminalToasts)]);
const PROGRESS: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Group(SettingsGroup::ProgressIndicator)]);
const KEYBINDINGS: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Tab(SettingsTab::Keybindings)]);
const SESSION_RESTORE: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Group(SettingsGroup::SessionRestore)]);
const DEFAULT_LAYOUT: SettingsControl =
    SettingsControl::Shown(&[SettingsLocation::Group(SettingsGroup::DefaultLayout)]);
const NOT_SHOWN: SettingsControl = SettingsControl::NotShown;

/// One row per configuration option, in the order `Config` declares its
/// sections and each section declares its fields.
pub const OPTION_REFERENCES: &[OptionReference] = &[
    row("font.family", FONT, V0_1_0),
    row("font.size", FONT, V0_1_0),
    row("font.ligatures", FONT, V0_1_0),
    row("font.line_height", FONT, V0_12_0),
    row("cursor.shape", CURSOR, V0_1_0),
    row("cursor.blink", CURSOR, V0_1_0),
    row("cursor.trail", CURSOR, V0_3_0),
    row("cursor.trail_duration_ms", CURSOR, V0_3_0),
    row("cursor.unfocused_style", CURSOR, V0_13_0),
    row("theme.dark_name", THEME, V0_4_0),
    row("theme.light_name", THEME, V0_4_0),
    row("theme.mode", THEME, V0_4_0),
    row("theme.name", NOT_SHOWN, V0_1_0),
    row("shell.path", SHELL, V0_1_0),
    row("shell.term", SHELL, V0_13_0),
    row("logging.write_to_file", NOT_SHOWN, V0_1_0),
    row("logging.level", LOGGING, V0_1_0),
    row("scrollback.limit", SCROLLBACK, V0_1_0),
    row("ui.hide_menu_bar", UI, V0_1_1),
    row("ui.background_opacity", UI, V0_2_0),
    row("ui.background_image", UI, V0_5_0),
    row("ui.background_image_mode", UI, V0_5_0),
    row("ui.background_image_opacity", UI, V0_5_0),
    row("ui.auto_detect_urls", UI, V0_8_0),
    row("ui.transparent_background_colors", UI, V0_13_4),
    row("shader.path", UI, V0_5_0),
    row("shader.hot_reload", UI, V0_5_0),
    row("tabs.show_single_tab", TABS, V0_3_0),
    row("tabs.position", TABS, V0_3_0),
    row("tabs.confirm_broadcast", TABS, V0_9_0),
    row("tabs.focus_follows_mouse", TABS, V0_9_0),
    row("tabs.pane_title_bar", TABS, V0_14_0),
    row("tab_title.policy", TABS, V0_9_0),
    row("tab_title.separator", TABS, V0_9_0),
    row("bell.mode", BELL, V0_3_0),
    row("bell.on_command_finished", BELL_AND_NOTIFICATIONS, V0_9_0),
    row("security.allow_clipboard_read", SECURITY, V0_3_0),
    row("security.allow_clipboard_write", SECURITY, V0_13_0),
    row("security.kitty_clipboard_read", SECURITY, V0_13_3),
    row("security.allow_kitty_file_transfer", SECURITY, V0_13_0),
    row("security.kitty_file_transfer", SECURITY, V0_13_3),
    row("security.kitty_file_transfer_password", SECURITY, V0_13_3),
    row("security.allow_window_ops", SECURITY, V0_13_0),
    row("security.password_indicator", SECURITY, V0_4_0),
    row("paste_guard.enabled", PASTE_GUARD, V0_9_0),
    row("paste_guard.multiline", PASTE_GUARD, V0_9_0),
    row("paste_guard.control_chars", PASTE_GUARD, V0_9_0),
    row("paste_guard.patterns", PASTE_GUARD, V0_9_0),
    row("paste_guard.pattern_list", PASTE_GUARD, V0_9_0),
    row("close_guard.enabled", CLOSE_GUARD, V0_9_0),
    row("close_guard.unknown_blocks", CLOSE_GUARD, V0_9_0),
    row("close_guard.guard_app_quit", CLOSE_GUARD, V0_9_0),
    row(
        "shell_integration.set_term_program",
        SHELL_INTEGRATION,
        V0_9_0,
    ),
    row(
        "shell_integration.sudo_preserve_terminfo",
        SHELL_INTEGRATION,
        V0_13_0,
    ),
    row(
        "shell_integration.reset_input_modes_on_command_end",
        SHELL_INTEGRATION,
        V0_13_2,
    ),
    row(
        "shell_integration.click_to_move_cursor",
        SHELL_INTEGRATION,
        V0_13_4,
    ),
    row("command_blocks.enabled", COMMAND_BLOCKS, V0_9_0),
    row("command_blocks.show_duration", COMMAND_BLOCKS, V0_9_0),
    row(
        "command_blocks.duration_threshold_secs",
        COMMAND_BLOCKS,
        V0_9_0,
    ),
    row("command_blocks.gutter", COMMAND_BLOCKS, V0_9_0),
    row("notifications.enabled", NOTIFICATIONS, V0_9_0),
    row("notifications.osc_9", SOURCES, V0_9_0),
    row("notifications.osc_777", SOURCES, V0_9_0),
    row("notifications.osc_99", SOURCES, V0_11_2),
    row("notifications.on_command_finished", SOURCES, V0_9_0),
    row(
        "notifications.command_finished_threshold_secs",
        SOURCES,
        V0_9_0,
    ),
    row("notifications.routing_error", ROUTING, V0_9_0),
    row("notifications.routing_osc_text", ROUTING, V0_12_0),
    row("notifications.routing_osc99", ROUTING, V0_12_0),
    row("notifications.routing_command_finished", ROUTING, V0_9_0),
    row("notifications.routing_program_blocked", ROUTING, V0_13_4),
    row("notifications.routing_program_done", ROUTING, V0_13_4),
    row("notifications.routing_program_error", ROUTING, V0_13_4),
    row("notifications.program_status_attention", ROUTING, V0_13_4),
    row("notifications.routing_clipboard_copy", TOASTS, V0_12_0),
    row("notifications.routing_clipboard_remote", TOASTS, V0_12_0),
    row("notifications.show_resize_overlay", TOASTS, V0_12_0),
    row("notifications.routing_layout", TOASTS, V0_12_0),
    row("notifications.routing_recording", TOASTS, V0_12_0),
    row("notifications.routing_paste_blocked", TOASTS, V0_12_0),
    row("notifications.routing_config_reload", TOASTS, V0_12_0),
    row("notifications.routing_kitty_file_images", TOASTS, V0_13_4),
    row("notifications.routing_held_pane_reset", TOASTS, V0_13_4),
    row("notifications.command_finished_template", TEMPLATE, V0_9_0),
    row("notifications.osc99_filters", OSC99_FILTERS, V0_13_0),
    row("chrome.profile", UI, V0_10_0),
    row("progress.enabled", PROGRESS, V0_12_0),
    row("keyboard.macos_option_as_alt", KEYBINDINGS, V0_13_1),
    row("selection.primary_on_select", UI, V0_13_2),
    row("selection.middle_click_paste", UI, V0_13_2),
    row("selection.word_characters", UI, V0_13_4),
    row("selection.word_characters_forward", UI, V0_13_4),
    row("startup.layout", DEFAULT_LAYOUT, V0_7_0),
    row("startup.restore_last_session", SESSION_RESTORE, V0_7_0),
    row("onboarding.first_run_complete", NOT_SHOWN, V0_8_0),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Exhaustive on purpose: adding a tab without listing it here fails to compile.
    const fn tab_index(tab: SettingsTab) -> usize {
        match tab {
            SettingsTab::Font => 0,
            SettingsTab::Cursor => 1,
            SettingsTab::Theme => 2,
            SettingsTab::Shell => 3,
            SettingsTab::Presets => 4,
            SettingsTab::Scrollback => 5,
            SettingsTab::Logging => 6,
            SettingsTab::Ui => 7,
            SettingsTab::Tabs => 8,
            SettingsTab::ShellIntegration => 9,
            SettingsTab::Bell => 10,
            SettingsTab::Notifications => 11,
            SettingsTab::Security => 12,
            SettingsTab::Keybindings => 13,
            SettingsTab::Startup => 14,
        }
    }

    /// Exhaustive on purpose: adding a group without listing it here fails to compile.
    const fn group_index(group: SettingsGroup) -> usize {
        match group {
            SettingsGroup::ShellIntegration => 0,
            SettingsGroup::CommandBlocks => 1,
            SettingsGroup::ProgressIndicator => 2,
            SettingsGroup::NotificationSources => 3,
            SettingsGroup::NotificationRouting => 4,
            SettingsGroup::NotificationTemplate => 5,
            SettingsGroup::NotificationBell => 6,
            SettingsGroup::Osc99Filters => 7,
            SettingsGroup::FreminalToasts => 8,
            SettingsGroup::CloseGuard => 9,
            SettingsGroup::PasteGuard => 10,
            SettingsGroup::StartupAndLayouts => 11,
            SettingsGroup::SessionRestore => 12,
            SettingsGroup::DefaultLayout => 13,
            SettingsGroup::LayoutLibrary => 14,
        }
    }

    #[test]
    fn tab_labels() {
        assert_eq!(SettingsTab::Font.label(), "Font");
        assert_eq!(SettingsTab::Cursor.label(), "Cursor");
        assert_eq!(SettingsTab::Theme.label(), "Theme");
        assert_eq!(SettingsTab::Shell.label(), "Shell");
        assert_eq!(SettingsTab::Presets.label(), "Presets");
        assert_eq!(SettingsTab::Scrollback.label(), "Scrollback");
        assert_eq!(SettingsTab::Logging.label(), "Logging");
        assert_eq!(SettingsTab::Ui.label(), "UI");
        assert_eq!(SettingsTab::Tabs.label(), "Tabs");
        assert_eq!(SettingsTab::ShellIntegration.label(), "Shell Integration");
        assert_eq!(SettingsTab::Bell.label(), "Bell");
        assert_eq!(SettingsTab::Notifications.label(), "Notifications");
        assert_eq!(SettingsTab::Security.label(), "Security");
        assert_eq!(SettingsTab::Keybindings.label(), "Keybindings");
        assert_eq!(SettingsTab::Startup.label(), "Startup");
    }

    #[test]
    fn all_tabs_listed_once_in_order() {
        for (position, tab) in SettingsTab::ALL.iter().enumerate() {
            assert_eq!(tab_index(*tab), position, "{tab:?} is out of order");
        }
    }

    #[test]
    fn all_groups_listed_once() {
        for (position, group) in SettingsGroup::ALL.iter().enumerate() {
            assert_eq!(group_index(*group), position, "{group:?} is out of order");
        }
    }

    #[test]
    fn group_labels_and_tabs() {
        assert_eq!(SettingsGroup::NotificationBell.label(), "Bell");
        assert_eq!(SettingsGroup::Osc99Filters.label(), "OSC 99 filters");
        assert_eq!(
            SettingsGroup::StartupAndLayouts.label(),
            "Startup & Layouts"
        );
        assert_eq!(
            SettingsGroup::CommandBlocks.tab(),
            SettingsTab::ShellIntegration
        );
        assert_eq!(SettingsGroup::PasteGuard.tab(), SettingsTab::Security);
        assert_eq!(SettingsGroup::LayoutLibrary.tab(), SettingsTab::Startup);
        assert_eq!(
            SettingsGroup::FreminalToasts.tab(),
            SettingsTab::Notifications
        );
    }

    #[test]
    fn group_labels_unique_within_a_tab() {
        let mut seen = HashSet::new();
        for group in SettingsGroup::ALL {
            assert!(
                seen.insert((tab_index(group.tab()), group.label())),
                "duplicate group label {:?} in {:?}",
                group.label(),
                group.tab()
            );
        }
    }

    #[test]
    fn location_accessors() {
        let tab = SettingsLocation::Tab(SettingsTab::Bell);
        assert_eq!(tab.tab(), SettingsTab::Bell);
        assert_eq!(tab.group(), None);
        let group = SettingsLocation::Group(SettingsGroup::CloseGuard);
        assert_eq!(group.tab(), SettingsTab::Security);
        assert_eq!(group.group(), Some(SettingsGroup::CloseGuard));
    }

    #[test]
    fn keys_are_unique_and_well_formed() {
        let mut seen = HashSet::new();
        for row in OPTION_REFERENCES {
            assert!(seen.insert(row.key), "duplicate key {}", row.key);
            let parts: Vec<&str> = row.key.split('.').collect();
            assert!(
                parts.len() >= 2,
                "{} is not section.key (or section.table.key for a nested table)",
                row.key
            );
            for part in parts {
                assert!(!part.is_empty(), "{} has an empty part", row.key);
                assert!(
                    part.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                    "{} has an unexpected character",
                    row.key
                );
            }
        }
    }

    #[test]
    fn shown_locations_are_non_empty_and_distinct() {
        for row in OPTION_REFERENCES {
            match row.settings {
                SettingsControl::Shown(locations) => {
                    assert!(!locations.is_empty(), "{} lists no location", row.key);
                    let mut seen = HashSet::new();
                    for location in locations {
                        let id = (tab_index(location.tab()), location.group().map(group_index));
                        assert!(seen.insert(id), "{} repeats a location", row.key);
                    }
                    assert_eq!(row.settings.locations(), locations);
                }
                SettingsControl::NotShown => {
                    assert_eq!(row.settings.locations(), []);
                }
            }
        }
    }

    #[test]
    fn release_version_displays_without_prefix() {
        assert_eq!(ReleaseVersion::new(0, 13, 3).to_string(), "0.13.3");
        assert!(ReleaseVersion::new(0, 9, 0) < ReleaseVersion::new(0, 13, 0));
    }
}
