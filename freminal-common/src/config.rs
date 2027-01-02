// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::collections::{BTreeMap, HashMap};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::base_dirs::BaseDirs;
use crate::buffer_states::modes::theme::ColorScheme;
use crate::buffer_states::word_characters::{WordCharacterSet, WordCharacters};
use crate::colors::resolve_transparent_background_colors;
use crate::config_write::{ConfigContents, write_config_file};
use crate::custom_theme::CustomThemesConfig;
use crate::keybindings::{BindingMap, KeyAction, KeyCombo, listed_overrides};
pub use crate::parse_detail::ParseDetail;
use crate::preset::PresetsConfig;
use crate::shortcut_setting::ShortcutSetting;
use crate::term_name::{TermPlatform, validate_term_name};

// ---------------------------------------------------------------------------------------------
//  Top-level Config Structure
// ---------------------------------------------------------------------------------------------
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Version of the configuration file format. It is raised only when a breaking change is made to the format; leave it at its default.
    pub version: u32,
    /// The terminal font: family, size, ligatures and line spacing.
    pub font: FontConfig,
    /// The cursor: its shape, blinking, trail animation and how it looks when a pane or window is not focused.
    pub cursor: CursorConfig,
    /// The colour theme: which palette to use, built-in or one of `[custom_themes]`, separately for dark and light, and whether to follow the operating system's light or dark preference.
    pub theme: ThemeConfig,
    /// The program started in each new pane and the `TERM` value programs are told about.
    pub shell: ShellConfig,
    /// The log file written by freminal: how much detail it records.
    pub logging: LoggingConfig,
    /// How much scrollback history each pane keeps.
    pub scrollback: ScrollbackConfig,
    /// The window: menu bar visibility, background opacity, background image and link detection.
    pub ui: UiConfig,
    /// An optional custom GLSL post-processing shader applied to the whole terminal.
    pub shader: ShaderConfig,
    /// The tab bar and how tabs and split panes behave.
    pub tabs: TabsConfig,
    /// How tab titles are chosen when a program sets a title and the tab also has a name you gave it.
    pub tab_title: TabTitleConfig,
    /// What happens when a program rings the terminal bell.
    pub bell: BellConfig,
    /// What programs running in the terminal are allowed to ask freminal to do, such as reading the clipboard or resizing the window.
    pub security: SecurityConfig,
    /// The confirmation shown before pasting text that could be dangerous, such as several lines or control characters.
    pub paste_guard: PasteGuardConfig,
    /// The confirmation shown before closing a pane, tab or window that is still running a command.
    pub close_guard: CloseGuardConfig,
    /// The bundled shell scripts that let freminal see where each command starts and ends.
    pub shell_integration: ShellIntegrationConfig,
    /// Command blocks: grouping each command with its output, the gutter beside them, and the duration shown for slow commands.
    pub command_blocks: CommandBlocksConfig,
    /// Notifications: which programs and events may notify you, and whether each one appears as an in-app toast, a desktop notification or both.
    pub notifications: NotificationsConfig,
    /// The look of the interface around the terminal: menus, tabs, dialogs and toasts.
    pub chrome: ChromeConfig,
    /// The progress indicator that programs can show for a pane.
    pub progress: ProgressConfig,
    /// How keyboard input is handled.
    pub keyboard: KeyboardConfig,
    /// Text selection and the middle-click paste of the PRIMARY selection (Linux and BSD).
    pub selection: SelectionConfig,
    /// Presets: named bundles of settings that a pane can be opened with, one `[presets.NAME]` table each. A name must not be blank. When more than one configuration file has a `[presets]` section, the one read last is used on its own: presets from different files are not combined. There are none by default.
    // Always written, even when empty: the user's file has to be able to say
    // "no presets", or deleting the last one would bring back those of an
    // earlier file such as the system config.
    pub presets: PresetsConfig,
    /// Colour themes of your own, one `[custom_themes.NAME]` table each. `foreground`, `background` and `ansi` (16 colours) are required; `cursor`, `cursor_text`, `selection_bg` and `selection_fg` are optional. Every colour is written `"#rrggbb"`. A theme is named wherever a built-in one can be, by exactly the name of its table. A name must not be blank. One that a built-in theme has, whatever the case, is accepted with a warning in the log; where it is the built-in theme's name as written in `[theme]`, yours is used in its place. When more than one configuration file has a `[custom_themes]` section, the one read last is used on its own: themes from different files are not combined. There are none by default.
    // Always written, even when empty, for the same reason as `presets`.
    pub custom_themes: CustomThemesConfig,
    /// Keyboard shortcut overrides. Each key is an action name and each value is a key combination, a list of them, or `"none"` for no shortcut. What you set replaces the action's default, so list the default too if you want to keep it. A combination you set is taken from any other action that has it by default. If you set the same one for two actions, the action whose name comes first in the alphabet gets it, and the other does not go back to its default.
    #[serde(default, skip_serializing_if = "KeybindingsConfig::is_empty")]
    pub keybindings: KeybindingsConfig,
    // New sections go above this comment.
    // A new section that holds secrets next to a value `validate` quotes needs
    // its own table check; see the presets check (`TableOnly` in preset.rs)
    // for why.
    /// Indicates which external tool manages this config file.
    ///
    /// When set (e.g. `"home-manager"`), the settings modal opens in read-only
    /// mode with a message explaining that changes must be made in the managing
    /// tool.  This field is injected automatically by the Nix home-manager
    /// module and should **not** be set manually by end users.
    ///
    /// Omitted from serialized output when `None` so that user-written configs
    /// are not cluttered with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<String>,

    /// Startup and layout configuration.
    #[serde(default)]
    pub startup: StartupConfig,

    /// **Deprecated.** Ignored; kept so older configuration files still load.
    #[serde(default)]
    pub onboarding: OnboardingConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            font: FontConfig::default(),
            cursor: CursorConfig::default(),
            theme: ThemeConfig::default(),
            shell: ShellConfig::default(),
            logging: LoggingConfig::default(),
            scrollback: ScrollbackConfig::default(),
            ui: UiConfig::default(),
            shader: ShaderConfig::default(),
            tabs: TabsConfig::default(),
            tab_title: TabTitleConfig::default(),
            bell: BellConfig::default(),
            security: SecurityConfig::default(),
            paste_guard: PasteGuardConfig::default(),
            close_guard: CloseGuardConfig::default(),
            shell_integration: ShellIntegrationConfig::default(),
            command_blocks: CommandBlocksConfig::default(),
            notifications: NotificationsConfig::default(),
            chrome: ChromeConfig::default(),
            progress: ProgressConfig::default(),
            keyboard: KeyboardConfig::default(),
            selection: SelectionConfig::default(),
            presets: PresetsConfig::default(),
            custom_themes: CustomThemesConfig::default(),
            keybindings: KeybindingsConfig::default(),
            managed_by: None,
            startup: StartupConfig::default(),
            onboarding: OnboardingConfig::default(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
//  Font
// ---------------------------------------------------------------------------------------------
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FontConfig {
    /// The primary font family, for example `"CaskaydiaCove Nerd Font"`. Leave
    /// it unset to use the font bundled with freminal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    /// The font size in points. Default: `12.0`.
    pub size: f32,
    /// Enable OpenType ligatures (`liga`, `clig`, `calt`).  Default: `true`.
    pub ligatures: bool,
    /// Line-height multiplier applied to the font's tight `ascent + descent`
    /// ink box to derive the row pitch. Values above `1.0` add leading (blank
    /// space) between rows, split evenly above and below the glyphs; this
    /// affects vertical spacing only and never scales the glyphs themselves.
    /// Default: `1.05`.
    pub line_height: f32,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            family: None,
            size: 12.0,
            ligatures: true,
            line_height: 1.05,
        }
    }
}

// ---------------------------------------------------------------------------------------------
//  Cursor
// ---------------------------------------------------------------------------------------------
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CursorConfig {
    /// The cursor shape used until a program asks for another one: `"block"`,
    /// `"underline"` or `"bar"`. Default: `"block"`.
    pub shape: CursorShapeConfig,
    /// Whether the cursor blinks. Default: `true`.
    pub blink: bool,
    /// Enable smooth cursor trail animation (cursor glides to new position).
    pub trail: bool,
    /// Duration of the cursor trail animation in milliseconds.
    pub trail_duration_ms: u32,
    /// How the cursor is drawn in an unfocused pane or window.
    pub unfocused_style: UnfocusedCursorStyle,
}

impl Default for CursorConfig {
    fn default() -> Self {
        Self {
            shape: CursorShapeConfig::Block,
            blink: true,
            trail: false,
            trail_duration_ms: 150,
            unfocused_style: UnfocusedCursorStyle::default(),
        }
    }
}

/// How the cursor is drawn in an inactive pane or an unfocused window.
///
/// Serialized as a `snake_case` string in TOML: `"hollow"`, `"unchanged"`,
/// `"hidden"`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UnfocusedCursorStyle {
    /// An unfocused pane or window draws a steady hollow block. Default.
    #[default]
    Hollow,
    /// The application's DECSCUSR shape is kept, drawn solid but steady.
    Unchanged,
    /// No cursor is drawn in inactive panes or unfocused windows (the
    /// previous behaviour for inactive panes).
    Hidden,
}

/// The shape of the cursor.
///
/// Serialized as a kebab-case string in TOML: `"block"`, `"underline"`, `"bar"`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CursorShapeConfig {
    /// A filled block covering the whole cell. Default.
    #[default]
    Block,
    /// A thin line along the bottom of the cell.
    Underline,
    /// A thin vertical line at the left edge of the cell.
    Bar,
}

// ---------------------------------------------------------------------------------------------
//  Theme
// ---------------------------------------------------------------------------------------------
/// Controls how the terminal selects between a dark and light theme.
///
/// Serialized as a kebab-case string in TOML: `"dark"`, `"light"`, `"auto"`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeMode {
    /// Always use the dark theme (`dark_name`). Default.
    #[default]
    Dark,
    /// Always use the light theme (`light_name`).
    Light,
    /// Automatically follow the OS light/dark preference.
    /// Uses `dark_name` when the OS is in dark mode, `light_name` in light mode.
    Auto,
}

impl ThemeMode {
    /// The effective colour scheme under this mode: the mode itself when it
    /// is `Dark` or `Light`, and `os_preference` when it is `Auto`.
    #[must_use]
    pub const fn color_scheme(self, os_preference: ColorScheme) -> ColorScheme {
        match self {
            Self::Dark => ColorScheme::Dark,
            Self::Light => ColorScheme::Light,
            Self::Auto => os_preference,
        }
    }
}

/// Theme configuration: which palette(s) to use and how to select between them.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    /// Theme to use when `mode = "dark"` or as the dark variant when `mode = "auto"`.
    pub dark_name: String,

    /// Theme to use when `mode = "light"` or as the light variant when `mode = "auto"`.
    pub light_name: String,

    /// How to choose between `dark_name` and `light_name`.
    /// `"dark"` (default), `"light"`, or `"auto"` (follow OS preference).
    pub mode: ThemeMode,

    /// **Deprecated.** Legacy alias for `dark_name`.
    /// Supported for backward compatibility: a config file that only sets `name`
    /// will continue to work, with `name` used as the dark theme name.
    ///
    /// `name` is ignored once `dark_name` is set to anything other than its
    /// default (`"catppuccin-mocha"`); while `dark_name` is unset or set to that
    /// default, `name` still takes effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            dark_name: "catppuccin-mocha".to_string(),
            light_name: "catppuccin-latte".to_string(),
            mode: ThemeMode::Dark,
            name: None,
        }
    }
}

impl ThemeConfig {
    /// Return the effective dark theme slug, accounting for the deprecated `name` alias.
    ///
    /// If the deprecated `name` field is set and `dark_name` is still its default value,
    /// the `name` field takes precedence (backward-compat for old config files).
    #[must_use]
    pub fn effective_dark_name(&self) -> &str {
        const DEFAULT_DARK: &str = "catppuccin-mocha";
        if let Some(ref legacy) = self.name
            && self.dark_name == DEFAULT_DARK
        {
            return legacy.as_str();
        }
        &self.dark_name
    }

    /// Return the active theme slug based on `mode` and the OS preference.
    ///
    /// `os_preference` is the colour scheme the operating system currently
    /// asks for; it is only consulted when `mode = "auto"`.
    #[must_use]
    pub fn active_slug(&self, os_preference: ColorScheme) -> &str {
        match self.mode {
            ThemeMode::Dark => self.effective_dark_name(),
            ThemeMode::Light => &self.light_name,
            ThemeMode::Auto => match os_preference {
                ColorScheme::Dark => self.effective_dark_name(),
                ColorScheme::Light => &self.light_name,
            },
        }
    }
}

// ---------------------------------------------------------------------------------------------
//  Shell
// ---------------------------------------------------------------------------------------------
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellConfig {
    /// Default shell path. When unset, the system default shell is used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,

    /// The `TERM` value advertised to programs run in a pane. When unset, the platform default
    /// applies (`xterm-freminal`; `xterm-256color` on Windows). A value that is not a valid
    /// terminal name is ignored, with a warning in the log, and the default applies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub term: Option<String>,
}

impl ShellConfig {
    /// The `TERM` to advertise on `platform`: the configured value when it is valid, otherwise
    /// the platform default.
    #[must_use]
    pub fn effective_term(&self, platform: TermPlatform) -> &str {
        match self.term.as_deref() {
            Some(term) if validate_term_name(term).is_ok() => term,
            _ => platform.default_term(),
        }
    }

    /// Discard an invalid configured `TERM`, pushing a warning that names the problem.
    ///
    /// Runs at load time so the loaded config never carries a value the spawn path would have
    /// to second-guess.
    fn sanitize_term(&mut self, warnings: &mut Vec<String>) {
        let Some(term) = self.term.as_deref() else {
            return;
        };
        if let Err(err) = validate_term_name(term) {
            warnings.push(format!(
                "config key `[shell] term` = {term:?} is invalid ({err}); \
                 using the platform default instead"
            ));
            self.term = None;
        }
    }
}

// ---------------------------------------------------------------------------------------------
//  Logging
// ---------------------------------------------------------------------------------------------
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingConfig {
    /// **Deprecated.** File logging is now always on. The key is still accepted,
    /// so older configuration files load, but it has no effect.
    #[serde(default)]
    pub write_to_file: bool,

    /// Log level for the file appender. Accepts standard tracing level strings:
    /// `"trace"`, `"debug"`, `"info"`, `"warn"`, `"error"`.
    /// Default: `"info"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
}

// ---------------------------------------------------------------------------------------------
//  Scrollback
// ---------------------------------------------------------------------------------------------
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ScrollbackConfig {
    /// Maximum number of scrollback lines. Must be in the range `1..=100_000`.
    pub limit: usize,
}

impl Default for ScrollbackConfig {
    fn default() -> Self {
        // Raised from 4000 to 10000 once the compact cell representation landed.
        //
        // Chosen with data, not guessed: after compaction the measured settled
        // per-line cost of realistic colored scrollback is ~1.0–1.7 KB/line
        // (down from ~4.2 KB/line uncompacted). At the worst realistic figure
        // (~1.7 KB/line), 10000 lines costs ~17 MB resident — essentially
        // equal to the OLD 4000-line default's ~16.6 MB — so this raises the
        // default history 2.5× at net-neutral steady-state memory. (Right after
        // a very large burst of output the transient pre-compaction cost is
        // higher, but the PTY idle tick compacts it down within seconds.)
        Self { limit: 10_000 }
    }
}

// ── UI ────────────────────────────────────────────────────────────────────────

/// How to fit the background image within the terminal viewport.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BackgroundImageMode {
    /// Stretch the image to fill the entire viewport, ignoring aspect ratio.
    Fill,
    /// Scale the image to fit within the viewport while preserving aspect ratio
    /// (letterboxed — empty areas show through to the terminal background).
    Fit,
    /// Scale the image to cover the entire viewport while preserving aspect
    /// ratio (excess is cropped). Default.
    #[default]
    Cover,
    /// Repeat the image in both dimensions (tile pattern).
    Tile,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Hide the menu bar at the top of the window. Default: `false`.
    pub hide_menu_bar: bool,
    /// Background opacity (0.0 = fully transparent, 1.0 = fully opaque).
    /// Only affects the terminal and menu bar backgrounds; text and content
    /// remain fully opaque.
    pub background_opacity: f32,
    /// Path to a background image displayed behind the terminal grid.
    /// Supports PNG, JPEG, and WebP. Leave it unset for no background image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_image: Option<PathBuf>,
    /// How to fit the background image within the terminal viewport.
    /// `"fill"`, `"fit"`, `"cover"` (default), or `"tile"`.
    pub background_image_mode: BackgroundImageMode,
    /// Opacity of the background image (0.0–1.0). Applied on top of the
    /// image itself; `background_opacity` then layers over that. Default: `0.5`.
    pub background_image_opacity: f32,
    /// Background colours that are drawn semi-transparent, for interfaces
    /// that use more than one background colour (a highlighted line or block
    /// in an editor, for example). Each entry is a colour with an optional
    /// opacity, written `color@opacity` as in kitty: `"red@0.5"` or
    /// `"#00ff00@0.3"`. Without `@opacity` the colour follows
    /// `background_opacity`. A cell whose background is exactly one of these
    /// colours is drawn with that opacity.
    ///
    /// At most 7 colours are used, filling slots 1 to 7 in order; a colour
    /// listed again replaces the earlier entry's opacity in its slot, and
    /// anything beyond the seventh colour is ignored with a warning. An entry
    /// that is not a valid colour, or whose opacity after the `@` is not a
    /// number, is ignored with a warning and the rest still apply. Programs can
    /// change each slot at run time with the kitty colour-control sequence.
    /// The colours are only translucent while `background_opacity` is below
    /// `1.0` and the window can show what is behind it. While a background
    /// image, or an image placed below the text, is shown in the pane, listed
    /// cells are blended over whatever is beneath them instead of showing
    /// exactly their opacity. Default: none.
    pub transparent_background_colors: Vec<String>,
    /// Automatically detect plain URLs (http/https/file/ftp/mailto) in
    /// terminal output and make them clickable, in addition to OSC 8
    /// hyperlinks. OSC 8 links always take precedence when they overlap
    /// with an auto-detected URL. Default: `true`.
    pub auto_detect_urls: bool,
}

impl UiConfig {
    /// Push a warning for every part of `transparent_background_colors` that
    /// is not used (an invalid colour or opacity, or more colours than there
    /// are slots).
    /// The list itself is left as written, so saving the config again does
    /// not silently rewrite it.
    fn warn_about_transparent_background_colors(&self, warnings: &mut Vec<String>) {
        let resolved = resolve_transparent_background_colors(&self.transparent_background_colors);
        warnings.extend(
            resolved
                .issues
                .iter()
                .map(|issue| format!("config key `[ui] transparent_background_colors`: {issue}")),
        );
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            hide_menu_bar: false,
            background_opacity: 1.0,
            background_image: None,
            background_image_mode: BackgroundImageMode::Cover,
            background_image_opacity: 0.5,
            transparent_background_colors: Vec::new(),
            auto_detect_urls: true,
        }
    }
}

// ------------------------------------------------------------------------------------------------
//  Shader
// ------------------------------------------------------------------------------------------------

/// Configuration for user-supplied post-processing GLSL fragment shaders.
///
/// When `path` is set, the terminal is rendered to an offscreen framebuffer
/// and the user's fragment shader is applied as a fullscreen post-processing
/// pass.  When `path` is `None`, the terminal renders directly to the screen
/// with no overhead.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ShaderConfig {
    /// Path to a custom GLSL fragment shader for post-processing.
    ///
    /// The shader receives these uniforms:
    /// - `uniform sampler2D u_terminal` — the terminal framebuffer texture
    /// - `uniform vec2 u_resolution` — window size in pixels
    /// - `uniform float u_time` — elapsed time in seconds
    ///
    /// The texture is the size of the window, and its 0..1 coordinates span the
    /// window. Only the terminal area of the shader's output is drawn.
    ///
    /// Leave it unset for no post-processing (the default), which costs nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,

    /// When `true`, reload and recompile the shader automatically when the
    /// file on disk changes.  Default: `true`.
    pub hot_reload: bool,
}

impl Default for ShaderConfig {
    fn default() -> Self {
        Self {
            path: None,
            hot_reload: true,
        }
    }
}

// ----------------------------------------------------------------------------------------------
//  Tabs
// ----------------------------------------------------------------------------------------------

/// Position of the tab bar relative to the terminal area.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TabBarPosition {
    /// Tab bar above the terminal (default).
    #[default]
    Top,
    /// Tab bar below the terminal.
    Bottom,
}

/// Which panes have a title bar.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PaneTitleBar {
    /// No pane has a title bar.
    Never,
    /// Each pane of a tab that shows more than one pane has a title bar, one
    /// terminal row high, showing the pane's title, or the name of its folder
    /// when it has no title. A lone pane and a zoomed pane have none.
    /// Default.
    #[default]
    Split,
}

/// Configuration for tab behaviour and appearance.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TabsConfig {
    /// Whether to show the tab bar when only one tab is open.
    /// Default: `false` (tab bar only appears with multiple tabs).
    pub show_single_tab: bool,
    /// Position of the tab bar: `"top"` or `"bottom"`.
    pub position: TabBarPosition,
    /// Whether toggling broadcast input *on* requires a confirmation dialog.
    /// When `true`, the first activation of broadcast in a tab
    /// prompts "You are about to broadcast keyboard input to N panes.
    /// Continue?". Disabling broadcast never prompts. Default: `false`.
    pub confirm_broadcast: bool,
    /// Whether keyboard focus follows the mouse across split panes.
    /// When `true` (default), mousing into a pane in a muxed session
    /// focuses it without a click. When `false`, panes are focused only by
    /// clicking (the legacy behavior). Tab switching is always click-to-focus
    /// regardless of this setting.
    pub focus_follows_mouse: bool,
    /// Which panes have a title bar, which shows the pane's title, or the
    /// name of its folder when it has no title. The bar takes one row from
    /// each pane that has one. Accepted values: `"never"` or `"split"`
    /// (only while a tab shows more than one pane). Default: `"split"`.
    pub pane_title_bar: PaneTitleBar,
}

impl Default for TabsConfig {
    fn default() -> Self {
        Self {
            show_single_tab: false,
            position: TabBarPosition::Top,
            confirm_broadcast: false,
            focus_follows_mouse: true,
            pane_title_bar: PaneTitleBar::Split,
        }
    }
}

// ------------------------------------------------------------------------------------------------
//  Tab Title
// ------------------------------------------------------------------------------------------------

/// Precedence policy that decides what is shown in a tab label (and the
/// window title) when a tab has both a user-assigned custom name and a
/// shell-asserted OSC 0/2 title.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TabTitlePolicy {
    /// Show `"{custom}{separator}{osc}"` when both are present.  Default.
    #[default]
    Prefix,
    /// Show `"{osc}{separator}{custom}"` when both are present.
    Suffix,
    /// Show the custom name only; ignore the OSC title for display.
    CustomWins,
    /// Show the OSC title only; OSC events clear `custom_name`.
    OscWins,
}

/// Configuration for tab/window title precedence.
///
/// ```toml
/// [tab_title]
/// policy = "prefix"
/// separator = ": "
/// ```
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TabTitleConfig {
    /// Precedence policy when a tab has both a custom name and an OSC title.
    ///
    /// - `"prefix"` — show `"{custom}: {osc}"` (default)
    /// - `"suffix"` — show `"{osc}: {custom}"`
    /// - `"custom_wins"` — show custom only
    /// - `"osc_wins"` — show osc only; OSC events clear `custom_name`
    pub policy: TabTitlePolicy,

    /// Separator used in the `prefix` and `suffix` policies.  Default: `": "`.
    pub separator: String,
}

impl Default for TabTitleConfig {
    fn default() -> Self {
        Self {
            policy: TabTitlePolicy::default(),
            separator: String::from(": "),
        }
    }
}

// ------------------------------------------------------------------------------------------------
//  Bell
// ------------------------------------------------------------------------------------------------

/// How the terminal should respond to a bell character (`\x07`).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BellMode {
    /// Flash the terminal area briefly (visual bell). This is the default.
    #[default]
    Visual,
    /// Ignore the bell: no flash and no sound.
    None,
    /// Play the system beep, with no flash. The beep is best effort and the
    /// mechanism differs by platform: on Linux freminal writes the bell
    /// character to its standard error, so you hear it only when freminal was
    /// started from a terminal (when started from a launcher or desktop entry
    /// there may be no sound). macOS plays the system alert sound and Windows
    /// plays the default system sound.
    Audio,
    /// Flash the terminal area and play the system beep (see `audio` for how
    /// the beep behaves on each platform).
    Both,
}

/// Configuration for the terminal bell.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BellConfig {
    /// How the terminal responds to the bell character: `"visual"`, `"audio"`,
    /// `"both"` or `"none"`.
    ///
    /// Default: `"visual"`.
    pub mode: BellMode,

    /// When `true`, ring the bell (using the configured `mode`) on an
    /// OSC 133 `D` (command finished) event.  Lets long-running commands beep
    /// even when no `\x07` was emitted by the program.
    ///
    /// Default: `false`.
    pub on_command_finished: bool,
}

impl Default for BellConfig {
    fn default() -> Self {
        Self {
            mode: BellMode::Visual,
            on_command_finished: false,
        }
    }
}

// ------------------------------------------------------------------------------------------------
//  Security
// ------------------------------------------------------------------------------------------------

/// Which panes may write the system clipboard through OSC 52.
///
/// An OSC 52 write replaces the user's clipboard, so any program able to print
/// to a terminal -- including one in a background tab -- can overwrite it with
/// something the user will later paste into a shell. The default restricts
/// writes to the pane the user is looking at.
/// Independent of this policy, a write whose decoded payload exceeds 1 MiB is
/// dropped by the emulator.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardWritePolicy {
    /// Honour OSC 52 writes only from the active pane of the focused window.
    /// Writes from any other pane are dropped.  Default.
    #[default]
    ActivePane,
    /// Honour OSC 52 writes from every pane, including background tabs.
    All,
    /// Never honour OSC 52 writes.
    Off,
}

/// Whether programs may use the kitty file-transfer protocol (OSC 5113) to
/// copy files to or from this machine.
///
/// A transfer reads or writes files chosen by whatever is writing to the
/// terminal, including a remote host over `ssh` or untrusted `cat` output, so
/// the default refuses every transfer.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum KittyFileTransferPolicy {
    /// Refuse every file transfer, without asking.  Default.
    #[default]
    Off,
    /// Ask before each file transfer, and perform it only if the user agrees.
    Ask,
}

/// The password that lets a file transfer skip the confirmation prompt.
///
/// The value is stored as plain text in the configuration file. Its `Debug`
/// output is redacted so it cannot reach a log line, and it has no `Display`
/// implementation.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transparent))]
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct FileTransferPassword(String);

impl FileTransferPassword {
    /// Wrap `password`, or return `None` when it is empty (an empty password
    /// means "no password").
    #[must_use]
    pub fn new(password: String) -> Option<Self> {
        if password.is_empty() {
            None
        } else {
            Some(Self(password))
        }
    }

    /// The password text. For the bypass check only: never log it, print it
    /// or put it in an error.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for FileTransferPassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FileTransferPassword(<redacted>)")
    }
}

/// Read an optional password from TOML, treating an empty string as absent.
fn deserialize_file_transfer_password<'de, D>(
    deserializer: D,
) -> Result<Option<FileTransferPassword>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    // `ParseDetail` already drops the value from a wrong-type message. The
    // overlap is deliberate: this field is always a secret, so its own error
    // holds none either.
    let raw = Option::<String>::deserialize(deserializer).map_err(|_| {
        <D::Error as serde::de::Error>::custom("the file-transfer password must be a string")
    })?;
    Ok(raw.and_then(FileTransferPassword::new))
}

/// Whether an application may ask to read the system clipboard through the
/// kitty clipboard protocol (OSC 5522).
///
/// A read can expose a password or a token, and any program able to print to
/// the terminal -- including a remote host over `ssh` -- can ask for one. With
/// `ask`, a read prompts the user unless it is already authorized: by an
/// "allow for this session" grant (given for a password and a clipboard or
/// selection), or by the one-time password of a paste event. Listing which data
/// types the clipboard holds never prompts. `off` refuses every read.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum KittyClipboardReadPolicy {
    /// Ask the user before each read that is not already authorized. Default.
    #[default]
    Ask,
    /// Refuse every read. The application is told the read was denied.
    Off,
}

/// Whether programs may make the terminal read image files and shared-memory
/// objects through the kitty graphics protocol (`t=f`, `t=t`, `t=s`).
///
/// A config written before this had three values holds `true` or `false`; both
/// are still read, as `allow` and `deny`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum KittyFileTransmissionPolicy {
    /// Programs may make the terminal read image files and shared-memory
    /// objects without asking.
    Allow,
    /// The terminal asks before reading such an image. You can allow that
    /// image, allow every such image from that pane until it closes, or deny,
    /// which also stops further prompts from that pane. Default.
    #[default]
    Ask,
    /// Every such image is refused.
    Deny,
}

impl<'de> Deserialize<'de> for KittyFileTransmissionPolicy {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct PolicyVisitor;

        impl serde::de::Visitor<'_> for PolicyVisitor {
            type Value = KittyFileTransmissionPolicy;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(
                    "\"allow\", \"ask\", \"deny\", or a boolean (true = allow, false = deny)",
                )
            }

            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(if v {
                    KittyFileTransmissionPolicy::Allow
                } else {
                    KittyFileTransmissionPolicy::Deny
                })
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                match v {
                    "allow" => Ok(KittyFileTransmissionPolicy::Allow),
                    "ask" => Ok(KittyFileTransmissionPolicy::Ask),
                    "deny" => Ok(KittyFileTransmissionPolicy::Deny),
                    other => Err(E::unknown_variant(other, &["allow", "ask", "deny"])),
                }
            }
        }

        deserializer.deserialize_any(PolicyVisitor)
    }
}

/// The schema of `[security] allow_kitty_file_transfer`: the policy's three
/// strings, or a boolean.
///
/// The deserialiser accepts `true` and `false` for configs written before the
/// option had three values, so the schema must too; the derived schema alone
/// describes only the strings. The boolean is marked deprecated, so a reader of
/// the schema can tell it is a legacy spelling and not the option's type.
#[cfg(feature = "schema")]
fn kitty_file_transmission_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "anyOf": [
            generator.subschema_for::<KittyFileTransmissionPolicy>(),
            {
                "type": "boolean",
                "deprecated": true,
                "description": "Deprecated: `true` means \"allow\" and `false` means \"deny\"."
            }
        ]
    })
}

/// Security-related configuration.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
// Independent TOML toggles (clipboard read, kitty file transfer, window
// operations, password indicator), each mapping directly to a documented
// `[security]` key; collapsing them into an enum would distort the schema.
#[allow(clippy::struct_excessive_bools)]
pub struct SecurityConfig {
    /// Allow applications to read the system clipboard via OSC 52 query.
    ///
    /// Default: `false` (clipboard reads return an empty response).
    /// When `true`, OSC 52 queries return the current clipboard contents
    /// base64-encoded.  This is a potential security risk if untrusted
    /// programs run inside the terminal.
    pub allow_clipboard_read: bool,

    /// Which panes may write the system clipboard via OSC 52.
    ///
    /// - `"active_pane"` -- only the active pane of the focused window
    ///   (default)
    /// - `"all"` -- every pane, including background tabs
    /// - `"off"` -- never
    ///
    /// A write whose decoded payload exceeds 1 MiB is always dropped.
    pub allow_clipboard_write: ClipboardWritePolicy,

    /// Whether applications may read the system clipboard through the kitty
    /// clipboard protocol (OSC 5522). Independent of `allow_clipboard_read`,
    /// which governs OSC 52 only.
    ///
    /// - `"ask"` -- prompt before each read that is not already authorized
    ///   (default)
    /// - `"off"` -- refuse every read
    ///
    /// A read is authorized without a prompt by an "allow for this session"
    /// grant (given for a password and a clipboard or selection) or by the
    /// one-time password of a paste event. Listing the available data types
    /// never prompts.
    pub kitty_clipboard_read: KittyClipboardReadPolicy,

    /// Whether programs may make the terminal read image files and shared
    /// memory objects via the kitty graphics protocol (`t=f`, `t=t`, `t=s`).
    ///
    /// - `"allow"` -- read them without asking
    /// - `"ask"` -- ask before reading one (default)
    /// - `"deny"` -- refuse every one
    ///
    /// A refused image gets the same reply as an unreadable file, and nothing
    /// is opened, read or deleted. With `"allow"`, any program writing to the
    /// terminal -- including a remote host over `ssh` or untrusted `cat`
    /// output -- can make the terminal read (and, for `t=t` temporary files
    /// and `t=s` shared memory, remove) a path of its choosing, and can probe
    /// the reply to learn whether it succeeded. The old values `true` and
    /// `false` are still accepted and mean `"allow"` and `"deny"`. Direct
    /// transmission (`t=d`) is never affected. On OpenBSD, `t=s` is always
    /// refused. This is separate from `kitty_file_transfer` (OSC 5113).
    #[cfg_attr(
        feature = "schema",
        schemars(schema_with = "kitty_file_transmission_schema")
    )]
    pub allow_kitty_file_transfer: KittyFileTransmissionPolicy,

    /// Whether programs may copy files to or from this machine with the kitty
    /// file-transfer protocol (OSC 5113).  This is separate from
    /// `allow_kitty_file_transfer`, which only governs the graphics protocol's
    /// file and shared-memory image transmission.
    ///
    /// - `"off"` -- refuse every transfer without asking (default)
    /// - `"ask"` -- ask before each transfer and perform it only if you agree
    ///
    /// A transfer reads or writes files chosen by whatever is writing to the
    /// terminal, including a remote host over `ssh`, which is why the default
    /// refuses.
    pub kitty_file_transfer: KittyFileTransferPolicy,

    /// A password that lets a file transfer skip the confirmation prompt when
    /// the program supplies the same password.
    ///
    /// Default: unset (no transfer skips the prompt); an empty string also
    /// means unset.  It has an effect only when `kitty_file_transfer` is
    /// `"ask"`; with `"off"` every transfer is refused regardless.  The
    /// password is stored in plain text in this file, so keep the file private
    /// and do not reuse a password that matters elsewhere.
    #[serde(
        default,
        deserialize_with = "deserialize_file_transfer_password",
        skip_serializing_if = "Option::is_none"
    )]
    pub kitty_file_transfer_password: Option<FileTransferPassword>,

    /// Allow applications to change the window through XTWINOPS escape
    /// sequences (`CSI Ps ; Ps ; Ps t`): de-iconify (1), minimize (2), move
    /// (3), resize in pixels (4) or characters (8), maximize/restore (9) and
    /// full-screen (10).  Equivalent to xterm's `allowWindowOps` resource.
    ///
    /// Default: `false` (such requests are dropped).
    /// When `true`, any program writing to the terminal -- including a remote
    /// host over `ssh` or untrusted `cat` output -- can move, resize,
    /// minimize or full-screen the window (targets are clamped to the
    /// monitor size, or to a fixed 16384 px extent when the monitor is
    /// unknown).  Report-only queries (window size, position and state,
    /// title) and title push/pop are unaffected.
    pub allow_window_ops: bool,

    /// Show a lock icon in the tab bar when the foreground process disables
    /// terminal echo (e.g. password prompts from `sudo`, `ssh`, `passwd`).
    ///
    /// Default: `true`.
    pub password_indicator: bool,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            allow_clipboard_read: false,
            allow_clipboard_write: ClipboardWritePolicy::default(),
            kitty_clipboard_read: KittyClipboardReadPolicy::default(),
            allow_kitty_file_transfer: KittyFileTransmissionPolicy::default(),
            kitty_file_transfer: KittyFileTransferPolicy::default(),
            kitty_file_transfer_password: None,
            allow_window_ops: false,
            password_indicator: true,
        }
    }
}

// ------------------------------------------------------------------------------------------------
//  Paste Guard
// ------------------------------------------------------------------------------------------------

/// The default set of dangerous-command regex patterns matched against paste
/// payloads when [`PasteGuardConfig::patterns`] is enabled.
///
/// Patterns use Rust [`regex`] syntax. They are intentionally conservative:
/// each targets a command that is irreversible or privilege-escalating, so a
/// false positive merely shows a confirmation dialog rather than silently
/// running the command.
fn default_paste_guard_patterns() -> Vec<String> {
    vec![
        r"\brm\s+-rf?\b".to_owned(),
        r"\bcurl\b[^|]+\|\s*(sh|bash|zsh|fish)\b".to_owned(),
        r"\bwget\b[^|]+\|\s*(sh|bash|zsh|fish)\b".to_owned(),
        r"\bsudo\b".to_owned(),
        r"\bdoas\b".to_owned(),
        r"\bdd\s+.*of=/dev/".to_owned(),
        r"\bmkfs\.".to_owned(),
    ]
}

/// Configuration for the smart paste guard.
///
/// When a paste is "interesting" (multi-line, contains control characters, or
/// matches a dangerous pattern) the GUI shows a confirmation dialog before
/// sending the payload to the PTY. Each trigger can be toggled independently;
/// the master [`enabled`](Self::enabled) switch disables the guard entirely.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
// Four independent TOML config toggles (master switch + three per-trigger
// enables). Each maps directly to a documented `[paste_guard]` key; collapsing
// them into an enum would distort the config schema and add noise.
#[allow(clippy::struct_excessive_bools)]
pub struct PasteGuardConfig {
    /// Master switch. When `false`, no paste is ever intercepted regardless of
    /// the per-trigger toggles below.
    ///
    /// Default: `true` (safer-by-default).
    pub enabled: bool,

    /// Confirm any paste containing a newline (`\n`).
    ///
    /// Default: `true`.
    pub multiline: bool,

    /// Confirm any paste containing control characters (ESC, BEL, etc.) other
    /// than the line feeds covered by [`multiline`](Self::multiline) and the
    /// bracketed-paste markers freminal wraps the payload with.
    ///
    /// Default: `true`.
    pub control_chars: bool,

    /// When `true`, additionally match the payload against
    /// [`pattern_list`](Self::pattern_list) and escalate the warning when a
    /// dangerous pattern is found.
    ///
    /// Default: `true`.
    pub patterns: bool,

    /// Regex patterns (Rust [`regex`] syntax) treated as dangerous. Matched
    /// only when [`patterns`](Self::patterns) is `true`.
    ///
    /// Defaults to `default_paste_guard_patterns`.
    pub pattern_list: Vec<String>,
}

impl Default for PasteGuardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            multiline: true,
            control_chars: true,
            patterns: true,
            pattern_list: default_paste_guard_patterns(),
        }
    }
}

impl PasteGuardConfig {
    /// Validate every entry in [`pattern_list`](Self::pattern_list), returning
    /// one `(pattern, error_message)` pair per pattern that fails to compile as
    /// a Rust [`regex`].
    ///
    /// An empty result means every pattern compiled successfully. The caller
    /// (GUI) is expected to surface any returned errors to the user (e.g. via
    /// the toast system) and skip the offending patterns at match time. This
    /// crate has no UI surface, so validation is reported rather than enforced.
    #[must_use]
    pub fn invalid_patterns(&self) -> Vec<(String, String)> {
        self.pattern_list
            .iter()
            .filter_map(|pattern| match regex::Regex::new(pattern) {
                Ok(_) => None,
                Err(err) => Some((pattern.clone(), err.to_string())),
            })
            .collect()
    }
}

// ------------------------------------------------------------------------------------------------
//  Close Guard
// ------------------------------------------------------------------------------------------------

/// Configuration for the close-on-running-command guard.
///
/// When the user attempts to close a pane, tab, or window while one or more
/// shells in the affected scope have a running foreground command — as
/// reported by OSC 133 command markers — a confirmation dialog lists what is
/// running and lets the user cancel or force-close. Loading a layout into a
/// window replaces every tab of it, so it is guarded in the same way.
///
/// "Running" means a [`crate::buffer_states::command_block::CommandStatus::Running`]
/// command block: an `OSC 133 C` marker was emitted with no matching
/// `OSC 133 D`. `Success`, `Failure`, and `Unknown` blocks do **not** block
/// close. A pane that has never received an OSC 133 prompt marker is treated
/// as "unknown" and only blocks close when [`unknown_blocks`](Self::unknown_blocks)
/// is `true`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
// Three independent TOML toggles, each mapping directly to a documented
// `[close_guard]` key; collapsing them into an enum would distort the schema.
#[allow(clippy::struct_excessive_bools)]
pub struct CloseGuardConfig {
    /// Master switch. When `true`, closing a pane, tab or window that has a
    /// running command asks for confirmation first, and so does loading a
    /// layout into a window that has one, since the layout replaces every tab.
    /// When `false`, no close-guard checks run and every close and layout load
    /// proceeds immediately.
    ///
    /// Default: `true`.
    pub enabled: bool,

    /// When `true`, also ask about panes whose command status is unknown
    /// (no OSC 133 markers ever received — e.g. a raw `sh` without shell
    /// integration, or a directly-launched `vim`).
    ///
    /// Default: `false` (matches pre-v0.9.0 behavior — unknown panes close
    /// freely).
    pub unknown_blocks: bool,

    /// When `true`, **Quit All** (`Ctrl+Shift+Q` by default), which closes
    /// every window, asks for confirmation for each window it closes that has
    /// a running command. When `false`, Quit All closes every window without
    /// asking.
    ///
    /// **Quit** (Freminal menu) closes only the window it was used in, so it
    /// is a window close: it asks for confirmation exactly as closing that
    /// window any other way does, whatever this says. Pane, tab and window
    /// closes are always guarded while `enabled` is `true`; set
    /// `enabled = false` to turn all of these confirmations off.
    ///
    /// Default: `true`.
    pub guard_app_quit: bool,
}

impl Default for CloseGuardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            unknown_blocks: false,
            guard_app_quit: true,
        }
    }
}

// ------------------------------------------------------------------------------------------------
//  Shell Integration
// ------------------------------------------------------------------------------------------------

/// Configuration for OSC 133 (FinalTerm/FTCS) shell integration.
///
/// Freminal sets `TERM_PROGRAM=freminal` and `TERM_PROGRAM_VERSION=<crate version>`
/// in the PTY environment so shell scripts can detect us.  When enabled,
/// freminal also injects the necessary env at PTY spawn time so the bundled
/// bash/zsh/fish integration scripts auto-load — no manual sourcing required.
/// The scripts emit OSC 133 A/B/C/D markers so the terminal can render
/// command blocks, gutters, and notifications.
///
/// ```toml
/// [shell_integration]
/// set_term_program = true
/// sudo_preserve_terminfo = true
/// reset_input_modes_on_command_end = true
/// click_to_move_cursor = true
/// ```
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
// Four independent TOML toggles, each mapping directly to a documented
// `[shell_integration]` key; collapsing them into an enum would distort the
// schema.
#[allow(clippy::struct_excessive_bools)]
pub struct ShellIntegrationConfig {
    /// When `true`, freminal sets `TERM_PROGRAM=freminal` and
    /// `TERM_PROGRAM_VERSION` in the PTY environment, and injects the env
    /// needed for spawn-time auto-loading of the bundled shell-integration
    /// scripts.
    ///
    /// Default: `true`.  Disable only if you have an external workflow that
    /// conflicts with either the inherited `TERM_PROGRAM` or with our shell
    /// hooks.
    pub set_term_program: bool,
    /// When `true`, the bundled bash, zsh and fish integrations wrap `sudo`
    /// so it keeps `TERMINFO` (`sudo --preserve-env=TERMINFO ...`), which
    /// `sudo`'s default `env_reset` would otherwise drop, so programs run
    /// under `sudo` still find freminal's own terminfo entry.  `sudo -e` /
    /// `--edit` (sudoedit) is called unchanged.  Behaves like Ghostty's
    /// `sudo` shell-integration feature, except that it is on by default
    /// here (it is opt-in in Ghostty).
    ///
    /// Default: `true`.  A sudoers policy that forbids preserving the
    /// environment makes `sudo` refuse the command; set this to `false`
    /// there.  Has no effect unless `set_term_program` is also `true`, and
    /// applies to panes spawned after the change.
    pub sudo_preserve_terminfo: bool,
    /// When `true`, closing a command block (an OSC 133 `D` marker, or the
    /// next prompt starting) turns off the input-reporting modes a crashed or
    /// killed program can leave on, so they do not print garbage at the
    /// prompt: mouse tracking and encoding, focus reporting (`?1004`), the
    /// kitty keyboard flags on both screens, modifyOtherKeys, in-band resize
    /// (`?2048`) and the application escape key (`?7727`).  Bracketed paste,
    /// DECCKM, keypad mode, DECBKM and alternate scroll are left alone.
    ///
    /// Default: `true`.  Set to `false` to keep every mode until the program
    /// that set it clears it (or the terminal is reset).  Does not depend on
    /// `set_term_program`, and applies to running panes immediately.
    pub reset_input_modes_on_command_end: bool,
    /// When `true`, clicking in a shell prompt's input line moves the shell's
    /// cursor to the clicked spot.  This works for prompts whose shell asks for
    /// it through OSC 133: the `cl=` option on the prompt marker (sent by
    /// freminal's bash and zsh integration, and by other shells) or kitty's
    /// `click_events=` (sent by fish 4.1 and later).  It takes a plain left
    /// click with no modifier keys, while the running program has mouse
    /// reporting off.
    ///
    /// Default: `true`.  Takes effect immediately, including in open panes.
    pub click_to_move_cursor: bool,
}

impl Default for ShellIntegrationConfig {
    fn default() -> Self {
        Self {
            set_term_program: true,
            sudo_preserve_terminfo: true,
            reset_input_modes_on_command_end: true,
            click_to_move_cursor: true,
        }
    }
}

// ------------------------------------------------------------------------------------------------
//  Command Blocks
// ------------------------------------------------------------------------------------------------

/// Width, in physical pixels, of the colored command-block gutter strip
/// itself when it is enabled (`GutterPosition::Left`).
///
/// This is only the painted bar.  The cell grid is shifted further right by
/// an additional [`COMMAND_BLOCK_GUTTER_PADDING_PX`] so glyphs do not sit
/// flush against the strip; see [`GutterPosition::total_inset_px`].
pub const COMMAND_BLOCK_GUTTER_WIDTH_PX: f32 = 4.0;

/// Padding, in physical pixels, between the colored gutter strip and the
/// first glyph column.  Gives the status bar visual breathing room without
/// widening the painted strip.
pub const COMMAND_BLOCK_GUTTER_PADDING_PX: f32 = 4.0;

/// Where the command-block status gutter is drawn relative to the terminal
/// cell grid.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum GutterPosition {
    /// Reserve a thin strip on the left edge of the terminal area and draw a
    /// per-command status color bar in it.  Default.
    #[default]
    Left,
    /// No gutter.  The full terminal width is used for cell content and no
    /// status bar is drawn.
    Off,
}

impl GutterPosition {
    /// The painted gutter-strip width in physical pixels for this position.
    ///
    /// [`GutterPosition::Off`] reserves zero width.
    #[must_use]
    pub const fn width_px(self) -> f32 {
        match self {
            Self::Left => COMMAND_BLOCK_GUTTER_WIDTH_PX,
            Self::Off => 0.0,
        }
    }

    /// The total left inset in physical pixels: the painted strip width plus
    /// the padding gap before the first glyph column.
    ///
    /// This is the single source of truth shared by the column-count
    /// computation (which subtracts it from the available width before
    /// dividing by the cell width) and the renderer (which shifts the cell
    /// grid right by the same amount).  Keeping both consumers tied to this
    /// one value is what guarantees the column count reported to the PTY
    /// always matches the rendered cell-grid width.
    ///
    /// [`GutterPosition::Off`] reserves zero inset so both consumers fall
    /// back to the full terminal width with no shift.
    #[must_use]
    pub const fn total_inset_px(self) -> f32 {
        match self {
            Self::Left => COMMAND_BLOCK_GUTTER_WIDTH_PX + COMMAND_BLOCK_GUTTER_PADDING_PX,
            Self::Off => 0.0,
        }
    }
}

/// Configuration for OSC 133 command-block visualization.
///
/// Command blocks group each shell command's prompt, input, and output into
/// a selectable unit.  This config controls whether blocks are populated in
/// the snapshot and surfaced to the GUI, and whether the per-command
/// duration overlay is shown.
///
/// ```toml
/// [command_blocks]
/// enabled = true
/// show_duration = true
/// duration_threshold_secs = 2.0
/// gutter = "left"
/// ```
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CommandBlocksConfig {
    /// Master switch.  When `false`, OSC 133 markers are still parsed
    /// (because `FtcsState` matters for other features) but `command_blocks`
    /// is left empty in snapshots and the GUI shows no command-aware
    /// affordances.  Default: `true`.
    pub enabled: bool,

    /// Display the duration of long-running commands next to the gutter
    /// (e.g. `"3s"`, `"2m15s"`, `"1h5m"`).  Sub-second commands always
    /// show as `"1s"`; durations are truncated to whole seconds —
    /// fractional and millisecond labels are never emitted.  Default:
    /// `true`.
    pub show_duration: bool,

    /// Minimum command duration (in seconds) before a duration label is
    /// rendered.  Below this threshold the label is suppressed to avoid
    /// flicker on fast commands.  Default: `2.0`.
    pub duration_threshold_secs: f32,

    /// Where the per-command status gutter is drawn.  `"left"` reserves a
    /// thin strip on the left edge of the terminal area; `"off"` disables
    /// the gutter entirely.  Default: `"left"`.
    pub gutter: GutterPosition,
}

impl CommandBlocksConfig {
    /// [`duration_threshold_secs`](Self::duration_threshold_secs) as a
    /// [`Duration`](std::time::Duration).
    ///
    /// A negative or NaN value is zero, so every finished command is
    /// labelled. An infinite value, or one too large for a `Duration`, is
    /// [`Duration::MAX`](std::time::Duration::MAX), which no command reaches,
    /// so no label is shown. The config file accepts such values, so the
    /// conversion must not panic on them.
    #[must_use]
    pub fn duration_threshold(&self) -> std::time::Duration {
        std::time::Duration::try_from_secs_f32(self.duration_threshold_secs.max(0.0))
            .unwrap_or(std::time::Duration::MAX)
    }
}

impl Default for CommandBlocksConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            show_duration: true,
            duration_threshold_secs: 2.0,
            gutter: GutterPosition::Left,
        }
    }
}

// ------------------------------------------------------------------------------------------------
//  Notifications
// ------------------------------------------------------------------------------------------------

/// Where a notification of a given category is delivered.
///
/// Notifications can surface as an in-app toast, a desktop notification via
/// the system notification daemon, both, neither (suppressed entirely), or —
/// for the command-finished category — a desktop notification only when
/// freminal is unfocused (falling back to a toast when focused).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NotificationRouting {
    /// In-app toast only.
    Toast,
    /// Desktop notification only.
    System,
    /// Both an in-app toast and a desktop notification.
    Both,
    /// Desktop notification when freminal is unfocused; an in-app toast when
    /// it is focused.  Default for command-finished events.
    #[default]
    SystemWhenUnfocused,
    /// Suppressed entirely: no in-app toast, no desktop notification.
    Disabled,
}

impl NotificationRouting {
    /// Whether this routing dispatches an in-app toast given the current
    /// focus state.
    ///
    /// [`Self::SystemWhenUnfocused`] produces a toast only when freminal is
    /// focused (the desktop notification is reserved for the unfocused case).
    /// [`Self::Disabled`] never produces a toast.
    #[must_use]
    pub const fn wants_toast(self, focused: bool) -> bool {
        match self {
            Self::Toast | Self::Both => true,
            Self::SystemWhenUnfocused => focused,
            Self::System | Self::Disabled => false,
        }
    }

    /// Whether this routing dispatches a desktop notification given the
    /// current focus state.
    ///
    /// [`Self::SystemWhenUnfocused`] produces a desktop notification only when
    /// freminal is unfocused. [`Self::Disabled`] never produces a desktop
    /// notification.
    #[must_use]
    pub const fn wants_system(self, focused: bool) -> bool {
        match self {
            Self::System | Self::Both => true,
            Self::SystemWhenUnfocused => !focused,
            Self::Toast | Self::Disabled => false,
        }
    }
}

/// Routing for freminal's own toast-only notifications (e.g. "Copied to
/// clipboard", "Layout saved"). These never have a desktop-notification leg,
/// so the only choices are an in-app toast or nothing.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FreminalToastRouting {
    /// In-app toast.
    #[default]
    Toast,
    /// Suppressed entirely.
    Disabled,
}

impl FreminalToastRouting {
    /// Whether this routing dispatches an in-app toast.
    #[must_use]
    pub const fn wants_toast(self) -> bool {
        match self {
            Self::Toast => true,
            Self::Disabled => false,
        }
    }
}

/// Which program-status reports ask the window manager for attention.
///
/// Asks the window manager for attention (a taskbar flash or an urgent
/// workspace marker) when a program running in the terminal reports that it
/// is blocked (or, with `blocked_or_error`, failed) while you are not looking
/// at its pane and the window is unfocused or minimised. At most once every
/// 10 seconds per pane, shared with that pane's notifications. Does not
/// depend on `enabled`. This chooses which reports do that.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProgramStatusUrgency {
    /// Ask for attention only when a program reports it is blocked waiting
    /// for you.
    #[default]
    Blocked,
    /// Ask for attention when a program reports it is blocked, and also when
    /// it reports that it failed.
    BlockedOrError,
    /// Never ask the window manager for attention for program status.
    Off,
}

/// The category of a freminal-derived, toast-only notification.
///
/// Each category routes independently via its own `routing_*` field on
/// [`NotificationsConfig`], so a user can silence e.g. layout toasts while
/// keeping clipboard toasts. These are freminal's own UI events, distinct
/// from the terminal-application-driven notifications (OSC 9/777/99/133)
/// modelled by [`NotificationKind`](crate::buffer_states::window_manipulation::NotificationKind)/[`NotificationRouting`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreminalToastCategory {
    /// Local selection copied to the system clipboard (Ctrl+C / menu Copy).
    ClipboardCopy,
    /// A terminal application wrote to, or was blocked from reading, the
    /// system clipboard via OSC 52.
    ClipboardRemote,
    /// A layout was saved or loaded.
    Layout,
    /// Session recording started or stopped.
    Recording,
    /// A paste was blocked by the smart-paste guard.
    PasteBlocked,
    /// The configuration was reloaded from disk.
    ConfigReload,
    /// Images a program sent as files or shared memory were blocked in a pane.
    KittyFileImages,
    /// Reset Terminal was requested in a pane whose program has exited.
    HeldPaneReset,
}

/// Configuration for the notification system.
///
/// Notifications are produced from three sources: OSC 9 (iTerm2/WezTerm)
/// text payloads, OSC 777 (`notify;TITLE;BODY`, urxvt) payloads, and OSC 133
/// `D` command-finished events.  Each category routes independently to an
/// in-app toast and/or a desktop notification per [`NotificationRouting`].
///
/// The system is opt-in: [`Self::enabled`] defaults to `false`.
///
/// ```toml
/// [notifications]
/// enabled = false
/// osc_9 = true
/// osc_777 = true
/// on_command_finished = true
/// command_finished_threshold_secs = 10.0
/// routing_error = "both"
/// routing_osc_text = "toast"
/// routing_osc99 = "both"
/// routing_command_finished = "system_when_unfocused"
/// command_finished_template = "{command} finished in {duration} (exit {exit_code})"
/// osc99_filters = ["app:^slack$", "type:^im\\.", "title:(?i)spam"]
/// ```
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
// Four independent TOML config toggles (master switch + per-source enables).
// Each maps directly to a documented `[notifications]` key; collapsing them
// into an enum would distort the config schema and add noise.
#[allow(clippy::struct_excessive_bools)]
pub struct NotificationsConfig {
    /// Master switch for the notification system.  When `false`, no
    /// notifications of any kind are produced.  Default: `false` (opt-in).
    pub enabled: bool,

    /// When `true`, OSC 9 (iTerm2) text payloads create notifications.
    /// Default: `true`.
    pub osc_9: bool,

    /// When `true`, OSC 777 (`notify;TITLE;BODY`) payloads create
    /// notifications.  Default: `true`.
    pub osc_777: bool,

    /// When `true`, OSC 99 (kitty stateful) notifications are honoured.
    /// Default: `true`. (This is the on/off kill-switch; the per-notification
    /// occasion gating is separate. The drain-site enforcement lives where
    /// notifications are drained; this only makes the option loadable.)
    pub osc_99: bool,

    /// When `true`, an OSC 133 `D` (command finished) event fires a
    /// notification.  Default: `true`.
    pub on_command_finished: bool,

    /// Minimum command duration (in seconds) before a command-finished
    /// notification fires.  Avoids spamming notifications for fast commands.
    /// Default: `10.0`.
    pub command_finished_threshold_secs: f32,

    /// Routing for error-category notifications.  Default:
    /// `"both"`.
    pub routing_error: NotificationRouting,

    /// Routing for OSC 9 (iTerm2/WezTerm) and OSC 777 (`notify;TITLE;BODY`,
    /// urxvt) text notifications.  Default: `"toast"`.
    ///
    /// Accepts the deprecated key name `routing_info` as an alias for
    /// backwards compatibility (it has since been renamed); a config still using
    /// `routing_info` loads correctly and logs a one-time deprecation warning.
    #[serde(alias = "routing_info")]
    pub routing_osc_text: NotificationRouting,

    /// Routing for OSC 99 (kitty stateful) notifications.  Default:
    /// `"both"`.
    pub routing_osc99: NotificationRouting,

    /// Routing for command-finished notifications.  Default:
    /// `"system_when_unfocused"`.
    pub routing_command_finished: NotificationRouting,

    /// Routing for the 'copied to clipboard' toast (local Ctrl+C / menu
    /// Copy). Default: `"toast"`.
    pub routing_clipboard_copy: FreminalToastRouting,

    /// Routing for the OSC 52 remote-clipboard toast (an application wrote
    /// to, or was blocked from reading, the clipboard). Default:
    /// `"toast"`.
    pub routing_clipboard_remote: FreminalToastRouting,

    /// When `true`, a transient overlay showing the terminal's new size
    /// (cols×rows) appears while the OS window is being resized (not on
    /// split-border / pane-border drags, whose whole-window readout does not
    /// change), and fades shortly after. Default: `true`.
    pub show_resize_overlay: bool,

    /// Routing for the layout saved/loaded toast. Default:
    /// `"toast"`.
    pub routing_layout: FreminalToastRouting,

    /// Routing for the recording started/stopped/failed toast. Default:
    /// `"toast"`.
    pub routing_recording: FreminalToastRouting,

    /// Routing for the 'paste blocked' toast (smart-paste guard). Default:
    /// `"toast"`.
    pub routing_paste_blocked: FreminalToastRouting,

    /// Routing for the 'config reloaded' toast. Default:
    /// `"toast"`.
    pub routing_config_reload: FreminalToastRouting,

    /// Routing for the toast shown when images a program sent as files or
    /// shared memory were blocked in a pane. Default: `"toast"`.
    pub routing_kitty_file_images: FreminalToastRouting,

    /// Routing for the toast shown when Reset Terminal is used in a pane whose
    /// program has exited and is being held open: the reset does nothing there,
    /// and the toast says so. Values: `"toast"`, `"disabled"`. Default:
    /// `"toast"`.
    pub routing_held_pane_reset: FreminalToastRouting,

    /// Routing for the notification shown when a program running in the
    /// terminal reports that it is blocked waiting for you (for example an
    /// assistant asking for approval) and you are not looking at its pane,
    /// meaning it is not the keyboard-focused pane of a focused window.
    /// Obeys `enabled`. A notification from one pane is shown at most once
    /// every 10 seconds. Values: `"toast"`, `"system"`, `"both"`,
    /// `"system_when_unfocused"`, `"disabled"`. Default:
    /// `"system_when_unfocused"`.
    pub routing_program_blocked: NotificationRouting,

    /// Routing for the notification shown when a program running in the
    /// terminal reports that it is done and you are not looking at its pane,
    /// meaning it is not the keyboard-focused pane of a focused window.
    /// Obeys `enabled`. A notification from one pane is shown at most once
    /// every 10 seconds. Values: `"toast"`, `"system"`, `"both"`,
    /// `"system_when_unfocused"`, `"disabled"`. Default: `"disabled"`.
    pub routing_program_done: NotificationRouting,

    /// Routing for the notification shown when a program running in the
    /// terminal reports that it failed and you are not looking at its pane,
    /// meaning it is not the keyboard-focused pane of a focused window.
    /// Obeys `enabled`. A notification from one pane is shown at most once
    /// every 10 seconds. Values: `"toast"`, `"system"`, `"both"`,
    /// `"system_when_unfocused"`, `"disabled"`. Default:
    /// `"system_when_unfocused"`.
    pub routing_program_error: NotificationRouting,

    /// Ask the window manager for attention (a taskbar flash or an urgent
    /// workspace marker) when a program running in the terminal reports that
    /// it is blocked (or, with `blocked_or_error`, failed) while you are not
    /// looking at its pane and the window is unfocused or minimised. At most
    /// once every 10 seconds per pane, shared with that pane's notifications.
    /// Does not depend on `enabled`. Values: `"blocked"`, `"blocked_or_error"`,
    /// `"off"`. Default: `"blocked"`.
    pub program_status_attention: ProgramStatusUrgency,

    /// Template for the body of command-finished notifications.
    ///
    /// Supported tokens, substituted at notification time:
    ///
    /// - `{command}` — the command text (or `Command` if it scrolled out
    ///   of the buffer before extraction);
    /// - `{duration}` — human-readable elapsed time (e.g. `3s`, `2m15s`);
    /// - `{exit_code}` — the numeric exit code, or `?` when there is no number
    ///   (the shell omitted it, or reported a failure without one);
    /// - `{cwd}` — the working directory captured at prompt start, or an
    ///   empty string when unknown;
    /// - `{tab_name}` — the display name of the tab the command ran in.
    ///
    /// Default: `"{command} finished in {duration} (exit {exit_code})"`.
    pub command_finished_template: String,

    /// User filters for OSC 99 (kitty stateful) notifications, one rule per
    /// entry, in kitty's style.
    ///
    /// A rule is either the bare word `all` (matches every notification) or
    /// `location:regex`, where `location` is one of `title`, `body`, `app`
    /// (the `f=` application name) or `type` (any `t=` value) and `regex` is
    /// a Rust regular expression searched (not anchored) within that field.
    /// Matching is case-sensitive; use `(?i)` for case-insensitive.
    ///
    /// A notification matching any rule is dropped silently: it is not
    /// displayed and the application gets no reply. An invalid rule is
    /// logged and ignored. Default: empty (nothing is filtered).
    pub osc99_filters: Vec<String>,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            osc_9: true,
            osc_777: true,
            osc_99: true,
            on_command_finished: true,
            command_finished_threshold_secs: 10.0,
            routing_error: NotificationRouting::Both,
            routing_osc_text: NotificationRouting::Toast,
            routing_osc99: NotificationRouting::Both,
            routing_command_finished: NotificationRouting::SystemWhenUnfocused,
            routing_clipboard_copy: FreminalToastRouting::Toast,
            routing_clipboard_remote: FreminalToastRouting::Toast,
            show_resize_overlay: true,
            routing_layout: FreminalToastRouting::Toast,
            routing_recording: FreminalToastRouting::Toast,
            routing_paste_blocked: FreminalToastRouting::Toast,
            routing_config_reload: FreminalToastRouting::Toast,
            routing_kitty_file_images: FreminalToastRouting::Toast,
            routing_held_pane_reset: FreminalToastRouting::Toast,
            routing_program_blocked: NotificationRouting::SystemWhenUnfocused,
            routing_program_done: NotificationRouting::Disabled,
            routing_program_error: NotificationRouting::SystemWhenUnfocused,
            program_status_attention: ProgramStatusUrgency::Blocked,
            command_finished_template: String::from(
                "{command} finished in {duration} (exit {exit_code})",
            ),
            osc99_filters: Vec::new(),
        }
    }
}

impl NotificationsConfig {
    /// The routing policy for a given freminal-derived toast category.
    #[must_use]
    pub const fn routing_for_category(
        &self,
        category: FreminalToastCategory,
    ) -> FreminalToastRouting {
        match category {
            FreminalToastCategory::ClipboardCopy => self.routing_clipboard_copy,
            FreminalToastCategory::ClipboardRemote => self.routing_clipboard_remote,
            FreminalToastCategory::Layout => self.routing_layout,
            FreminalToastCategory::Recording => self.routing_recording,
            FreminalToastCategory::PasteBlocked => self.routing_paste_blocked,
            FreminalToastCategory::ConfigReload => self.routing_config_reload,
            FreminalToastCategory::KittyFileImages => self.routing_kitty_file_images,
            FreminalToastCategory::HeldPaneReset => self.routing_held_pane_reset,
        }
    }
}

// ------------------------------------------------------------------------------------------------
//  Chrome (UI styling)
// ------------------------------------------------------------------------------------------------

/// Configuration for the non-terminal chrome styling.
///
/// Carries the [`StyleProfile`](crate::gui_theme::StyleProfile) that drives the
/// centralized chrome appearance (corner radius, stroke weight, spacing,
/// typeface). The concrete values are derived from the profile at runtime via
/// `StyleProfile::defaults()`, so only the profile name is persisted.
///
/// ```toml
/// [chrome]
/// # "modern" (rounded, soft, roomy, sans-serif text) or
/// # "retro" (square, crisp, dense, text in the terminal font).
/// profile = "modern"
/// ```
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ChromeConfig {
    /// The chrome style profile: Modern (rounded and soft, with sans-serif text)
    /// or Retro (sharp and dense, with text in the terminal font).
    ///
    /// Default: `"modern"`.
    pub profile: crate::gui_theme::StyleProfile,
}

// ------------------------------------------------------------------------------------------------
//  Progress (OSC 9;4 indicator)
// ------------------------------------------------------------------------------------------------

/// Configuration for the per-pane OSC 9;4 progress indicator.
///
/// This gates **display only**. Recognition and parsing of OSC 9;4 progress
/// reports happen unconditionally regardless of this setting; disabling it
/// only suppresses the rendered progress bar.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProgressConfig {
    /// Whether the per-pane OSC 9;4 progress indicator is drawn.
    ///
    /// Default: `true`.
    pub enabled: bool,
}

impl Default for ProgressConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

// ------------------------------------------------------------------------------------------------
//  Startup / Layout
// ------------------------------------------------------------------------------------------------

/// Configuration for startup behaviour and the layout system.
///
/// ```toml
/// [startup]
/// # Load a named layout from the layouts folder in the config directory
/// # (~/.config/freminal/layouts/<name>.toml on Linux) on startup.  Can also
/// # be a full path.
/// layout = "dev"
///
/// # When true, restore the last session's layout on the next launch.
/// # The session is saved to last_session.toml in the layouts folder.
/// # Defaults to true.
/// restore_last_session = true
/// ```
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StartupConfig {
    /// Layout name or path to load on startup.
    ///
    /// If this is a bare name (no path separators, no `.toml` extension), the
    /// layout file `<name>.toml` in the layouts folder of the config directory
    /// (`~/.config/freminal/layouts/` on Linux) is used; when no such file
    /// exists, a layout in that folder whose `[layout] name` is the value is
    /// used instead. Otherwise it is treated as a file path.
    ///
    /// Overridden by the `--layout` CLI flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,

    /// When `true`, restore the last session's layout topology on the next
    /// launch.
    ///
    /// The session is not restored when a layout is chosen (`--layout`, or
    /// `layout` in this section), when a command is given on the command line,
    /// or when `--working-directory` is given.
    ///
    /// The session is saved to `last_session.toml` in the layouts folder of the
    /// config directory (`~/.config/freminal/layouts/` on Linux) whether or not
    /// this is set; this setting only decides whether it is restored. The
    /// file is rewritten about once a minute while freminal runs (only when the
    /// session changed) and when the last window closes or you Quit All, so
    /// turning this back on picks up your actual last session. Launching with
    /// a command does not save the session.
    ///
    /// Defaults to `true` — session restore is the expected behaviour for a
    /// daily-driver terminal. Users who prefer a clean session each launch
    /// can opt out by setting this to `false` in `config.toml`.
    #[serde(default = "default_restore_last_session")]
    pub restore_last_session: bool,
}

impl Default for StartupConfig {
    fn default() -> Self {
        Self {
            layout: None,
            restore_last_session: default_restore_last_session(),
        }
    }
}

/// Default value for [`StartupConfig::restore_last_session`]. Kept as a free
/// function so `#[serde(default = "...")]` can reference it.
const fn default_restore_last_session() -> bool {
    true
}

/// **Deprecated** first-run onboarding state (kept for backward
/// compatibility with older `config.toml` files).
///
/// Historically Freminal stored the "user has dismissed the welcome
/// overlay" flag here.  This was moved out of `config.toml` because
/// managed installs (NixOS home-manager, system-wide configs, dotfile
/// managers locking permissions) make `config.toml` read-only, and the
/// program could not record the dismissal — the overlay reappeared on
/// every launch.
///
/// The flag now lives in `state.toml` under
/// `$XDG_STATE_HOME/freminal/` (Linux) — see
/// [`crate::app_state::AppState`].  This struct is kept so old
/// `config.toml` files still parse; on first launch with a new binary,
/// a `[onboarding] first_run_complete = true` value is migrated into
/// the new state file and then ignored.
///
/// Users can re-open the overlay at any time via Help → Show Welcome.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OnboardingConfig {
    /// **Deprecated.** Ignored: whether the welcome overlay was dismissed is
    /// now kept in freminal's state file, not in `config.toml`. A `true` value
    /// here is moved to the state file on first launch.
    pub first_run_complete: bool,
}

/// Returns the platform-canonical layout library directory.
///
/// | Platform  | Path                                        |
/// |-----------|---------------------------------------------|
/// | Linux/BSD | `$XDG_CONFIG_HOME/freminal/layouts/`        |
/// | macOS     | `~/Library/Application Support/Freminal/layouts/` |
/// | Windows   | `%APPDATA%\Freminal\layouts\`               |
///
/// Returns the platform-appropriate directory where FREC v2 recordings
/// are stored by default.
///
/// - macOS: `~/Library/Application Support/Freminal/recordings`
/// - Windows: `%APPDATA%\Freminal\recordings`
/// - Linux/BSD: `$XDG_CONFIG_HOME/freminal/recordings` (typically
///   `~/.config/freminal/recordings`)
///
/// The directory is created if it does not yet exist. Returns `None` if
/// the base directories cannot be determined.
#[must_use]
pub fn recording_library_dir() -> Option<PathBuf> {
    let base = BaseDirs::new()?;

    #[cfg(target_os = "macos")]
    {
        let p = base.data_dir().join("Freminal").join("recordings");
        create_dir_if_missing(&p);
        return Some(p);
    }

    #[cfg(target_os = "windows")]
    {
        let p = base.data_dir().join("Freminal").join("recordings");
        create_dir_if_missing(&p);
        return Some(p);
    }

    // Linux / BSD
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    {
        let p = base.config_dir().join("freminal").join("recordings");
        create_dir_if_missing(&p);
        return Some(p);
    }

    #[allow(unreachable_code)]
    None
}

/// Returns `None` if the base directories cannot be determined.
#[must_use]
pub fn layout_library_dir() -> Option<PathBuf> {
    let base = BaseDirs::new()?;

    #[cfg(target_os = "macos")]
    {
        let p = base.data_dir().join("Freminal").join("layouts");
        create_dir_if_missing(&p);
        return Some(p);
    }

    #[cfg(target_os = "windows")]
    {
        let p = base.data_dir().join("Freminal").join("layouts");
        create_dir_if_missing(&p);
        return Some(p);
    }

    // Linux / BSD
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    {
        let p = base.config_dir().join("freminal").join("layouts");
        create_dir_if_missing(&p);
        return Some(p);
    }

    #[allow(unreachable_code)]
    None
}

/// Resolved shell-integration script directory, tagged with whether
/// Freminal owns the directory or whether it was provided read-only by
/// the packager.
///
/// Callers that want to copy the bundled scripts onto disk (i.e.
/// `shell_integration::sync_to_disk`) must only do so on the
/// [`UserWritable`](Self::UserWritable) variant — writing into a
/// packaging-provided path (e.g. `/usr/share/freminal/shell-integration/`)
/// would either fail or, worse, succeed and silently mutate files owned
/// by the system package manager.
///
/// Both variants borrow their path uniformly via [`Self::path`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellIntegrationDir {
    /// Per-user data directory.  Freminal owns it and may freely
    /// extract / overwrite the bundled scripts on every launch.
    UserWritable(PathBuf),

    /// Packaging-provided directory — resolved either from
    /// `$FREMINAL_RESOURCES_DIR` (treated as the resources root, with
    /// `shell-integration/` appended) or from a hit under
    /// `$XDG_DATA_DIRS` (e.g. `/usr/share/freminal/shell-integration/`).
    /// Freminal must not write to this directory; the packager is
    /// responsible for keeping the scripts in sync.
    PackagingProvided(PathBuf),
}

impl ShellIntegrationDir {
    /// Borrow the underlying directory path regardless of variant.
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::UserWritable(p) | Self::PackagingProvided(p) => p.as_path(),
        }
    }
}

/// Directory where Freminal looks up shell-integration scripts.
///
/// Resolution order:
///
/// 1. `$FREMINAL_RESOURCES_DIR` if set — used by packaging / Nix setups.
///    The env var names the resources *root*; `shell-integration/` is
///    appended automatically so the variable matches its name.  Returned
///    as [`ShellIntegrationDir::PackagingProvided`]; never created.
/// 2. Any directory in `$XDG_DATA_DIRS` that already contains a
///    `freminal/shell-integration/` subtree — supports system-wide
///    installs (e.g. `/usr/share`, `/usr/local/share`).  The first match
///    wins.  Returned as [`ShellIntegrationDir::PackagingProvided`].
/// 3. Platform-default per-user data directory:
///    - Linux/BSD:  `~/.config/freminal/shell-integration/`
///    - macOS:      `~/Library/Application Support/Freminal/shell-integration/`
///    - Windows:    `%APPDATA%\Freminal\shell-integration\`
///
///    Created on first call (via `create_dir_if_missing`) and returned
///    as [`ShellIntegrationDir::UserWritable`] so callers can extract
///    the bundled scripts into it.
///
/// Returns `None` only if base directories cannot be determined AND
/// none of the override paths above resolved.
#[must_use]
pub fn shell_integration_dir() -> Option<ShellIntegrationDir> {
    // 1. Explicit override via $FREMINAL_RESOURCES_DIR.
    //    The env var names the resources root, so we always append
    //    `shell-integration/`.  The packager owns this tree; we never
    //    create it or write into it.
    if let Ok(custom) = std::env::var("FREMINAL_RESOURCES_DIR")
        && !custom.is_empty()
    {
        let p = PathBuf::from(custom).join("shell-integration");
        return Some(ShellIntegrationDir::PackagingProvided(p));
    }

    // 2. System-wide install via $XDG_DATA_DIRS.  We only return a hit
    //    if the directory already exists — otherwise an unrelated XDG
    //    entry would shadow the per-user default.  These paths
    //    (typically `/usr/share/...`) are owned by the packager.
    //
    //    `XDG_DATA_DIRS` is an XDG Base Directory spec construct: it is a
    //    Unix-only, `:`-separated path list. It has no meaning on Windows,
    //    where paths embed a drive-letter `:` (`C:\Users\...`) that would be
    //    mis-split here. Gate the whole scan to Unix so a stray env var on
    //    Windows can never corrupt resolution.
    #[cfg(unix)]
    if let Ok(xdg_data_dirs) = std::env::var("XDG_DATA_DIRS")
        && !xdg_data_dirs.is_empty()
    {
        for entry in xdg_data_dirs.split(':') {
            if entry.is_empty() {
                continue;
            }
            let candidate = PathBuf::from(entry)
                .join("freminal")
                .join("shell-integration");
            if candidate.is_dir() {
                return Some(ShellIntegrationDir::PackagingProvided(candidate));
            }
        }
    }

    // 3. Platform-default per-user data directory.  Freminal owns this
    //    location and re-extracts the bundled scripts on every launch.
    let base = BaseDirs::new()?;

    #[cfg(target_os = "macos")]
    {
        let p = base.data_dir().join("Freminal").join("shell-integration");
        create_dir_if_missing(&p);
        return Some(ShellIntegrationDir::UserWritable(p));
    }

    #[cfg(target_os = "windows")]
    {
        let p = base.data_dir().join("Freminal").join("shell-integration");
        create_dir_if_missing(&p);
        return Some(ShellIntegrationDir::UserWritable(p));
    }

    // Linux / BSD
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    {
        let p = base.config_dir().join("freminal").join("shell-integration");
        create_dir_if_missing(&p);
        return Some(ShellIntegrationDir::UserWritable(p));
    }

    #[allow(unreachable_code)]
    None
}

// ------------------------------------------------------------------------------------------------
//  Keyboard
// ------------------------------------------------------------------------------------------------

/// Which macOS Option keys act as Alt for terminal input.
///
/// By default macOS Option composes characters (Option+B types `∫`).  Making
/// an Option key act as Alt instead makes it send an ESC-prefixed sequence
/// (Option+B sends ESC `b`), which is what shells and editors expect for
/// word-wise movement and Meta bindings.  An Option key acting as Alt no
/// longer composes characters, so any character or dead key only reachable
/// through that key is unavailable.
///
/// Only meaningful on macOS; every other platform ignores it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MacosOptionAsAlt {
    /// Both Option keys compose characters (the macOS default).
    #[default]
    None,
    /// The left Option key acts as Alt; the right one keeps composing
    /// characters.
    Left,
    /// The right Option key acts as Alt; the left one keeps composing
    /// characters.
    Right,
    /// Both Option keys act as Alt.
    Both,
}

/// Configuration for keyboard input handling.
///
/// ```toml
/// [keyboard]
/// macos_option_as_alt = "none"
/// ```
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyboardConfig {
    /// Which macOS Option keys act as Alt: `"none"` (default), `"left"`,
    /// `"right"` or `"both"`.  Ignored on other platforms.
    pub macos_option_as_alt: MacosOptionAsAlt,
}

impl Default for KeyboardConfig {
    fn default() -> Self {
        Self {
            macos_option_as_alt: MacosOptionAsAlt::None,
        }
    }
}

// ------------------------------------------------------------------------------------------------
//  Selection
// ------------------------------------------------------------------------------------------------

/// Configuration for text selection: which characters a double-click treats
/// as part of a word, and the X11/Wayland PRIMARY selection.
///
/// `primary_on_select` and `middle_click_paste` are plain TOML toggles; the
/// rest of the program reads them through
/// [`crate::selection_policy::PrimaryOnSelect`] and
/// [`crate::selection_policy::MiddleClickPaste`].  PRIMARY does not exist on
/// macOS or Windows, where both keys are accepted and ignored.
///
/// ```toml
/// [selection]
/// primary_on_select = true
/// middle_click_paste = true
/// word_characters = "@-./_~?&=%+#"
/// word_characters_forward = ""
/// ```
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SelectionConfig {
    /// Also publish a finished selection as the PRIMARY selection.
    /// Default: `true`.
    pub primary_on_select: bool,
    /// Paste the PRIMARY selection on a middle-click.  Default: `true`.
    pub middle_click_paste: bool,
    /// The characters a double-click counts as part of a word, besides
    /// letters and numbers.
    ///
    /// A double-click selects the run of word characters around the clicked
    /// one. Every Unicode letter and number is always a word character; the
    /// characters in this setting are too. A `:` that is directly followed by
    /// `//` also stays in the word, so a URL such as `https://example.com/a`
    /// is selected whole. A backslash or a double quote must be escaped in
    /// the TOML string. At most 256 distinct characters are used; control
    /// characters and repeats are ignored.
    ///
    /// The part of the word to the right of the clicked character, and the
    /// lines below it, use `word_characters_forward` instead when that is not
    /// empty. Default: `"@-./_~?&=%+#"`.
    pub word_characters: WordCharacterSet,
    /// The characters that count as part of a word to the right of the
    /// clicked character and on the lines below it.
    ///
    /// When not empty, this replaces `word_characters` for that part of the
    /// word (it does not add to it); letters and numbers always count. Empty
    /// means `word_characters` applies in both directions. At most 256
    /// distinct characters are used. Default: `""`.
    pub word_characters_forward: WordCharacterSet,
}

impl Default for SelectionConfig {
    fn default() -> Self {
        Self {
            primary_on_select: true,
            middle_click_paste: true,
            word_characters: WordCharacterSet::kitty_default(),
            word_characters_forward: WordCharacterSet::empty(),
        }
    }
}

impl SelectionConfig {
    /// The double-click word rule these settings describe.
    #[must_use]
    pub fn word_rule(&self) -> WordCharacters {
        WordCharacters::new(
            self.word_characters.clone(),
            self.word_characters_forward.clone(),
        )
    }
}

// ------------------------------------------------------------------------------------------------
//  Keybindings
// ------------------------------------------------------------------------------------------------

/// User-specified key binding overrides.
///
/// Each entry maps an action name (matching [`KeyAction`] `snake_case` names)
/// to a key combo string (e.g. `"Ctrl+Shift+C"`) or a list of them. A value of
/// `"none"`, `""` or `[]` disables the binding for that action.
///
/// Only overridden actions need to be listed. A listed action has the
/// configured combos in place of its default bindings from
/// [`BindingMap::default()`]. An omitted action keeps its defaults, except a
/// combo that a listed action has taken. [`BindingMap::apply_overrides`] has
/// the full rule.
///
/// ## TOML example
///
/// ```toml
/// [keybindings]
/// copy = ["Ctrl+Shift+C", "Ctrl+Insert"]
/// paste = "Ctrl+V"
/// new_tab = "none"
/// ```
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KeybindingsConfig {
    /// Override map: action name → its shortcuts.
    ///
    /// Stored as flat key-value pairs so that the TOML representation is a
    /// simple table of `action = "combo"` entries. The struct is transparent
    /// and not flattened so that an error keeps the position of its entry.
    #[serde(deserialize_with = "crate::preset::string_table")]
    pub overrides: HashMap<String, ShortcutSetting>,
}

impl KeybindingsConfig {
    /// Returns `true` if no overrides are specified.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty()
    }

    /// Give `action` exactly `combos`, replacing whatever was configured for
    /// it under any spelling of its name.
    pub fn set(&mut self, action: KeyAction, combos: &[KeyCombo]) {
        self.overrides
            .retain(|name, _| KeyAction::from_str(name) != Ok(action));
        self.overrides.insert(
            action.name().to_owned(),
            ShortcutSetting::from_combos(combos),
        );
    }

    /// The actions other than `action` that lose `combo` when it is assigned
    /// to `action`, in alphabetical order of the listed ones.
    ///
    /// These are every listed action that asks for the combo, including one
    /// that asks and does not get it, or else the unlisted action that has it
    /// by default. Settings only holds configs that loaded, so every entry
    /// parses.
    #[must_use]
    pub fn holders(&self, action: KeyAction, combo: KeyCombo) -> Vec<KeyAction> {
        let listed = listed_overrides(&self.overrides).unwrap_or_default();
        let mut holders: Vec<KeyAction> = listed
            .values()
            .filter(|(_, asked)| asked.contains(&combo))
            .map(|(holder, _)| *holder)
            .collect();
        if holders.is_empty() {
            holders.extend(
                BindingMap::default()
                    .lookup(&combo)
                    .filter(|holder| !listed.contains_key(holder.name())),
            );
        }
        holders.retain(|holder| *holder != action);
        holders
    }

    /// Give `action` the combo `combo`, and nothing else, and take that combo
    /// from every other action.
    ///
    /// Each of [`Self::holders`] is written with what it has left, so that it
    /// cannot take the combo back. An unlisted holder has left only those of
    /// its defaults that no other listed action asks for: writing one that
    /// another action asks for would contend for it. What `action` itself
    /// asks for is about to be replaced, so it holds nothing back.
    pub fn assign(&mut self, action: KeyAction, combo: KeyCombo) {
        let defaults = BindingMap::default();
        for holder in self.holders(action, combo) {
            let listed = listed_overrides(&self.overrides).unwrap_or_default();
            let mut left = listed.get(holder.name()).map_or_else(
                || {
                    let mut left = defaults.all_combos_for(holder);
                    left.retain(|default| {
                        !listed
                            .values()
                            .any(|(other, asked)| *other != action && asked.contains(default))
                    });
                    left
                },
                |(_, asked)| asked.clone(),
            );
            left.retain(|kept| *kept != combo);
            self.set(holder, &left);
        }
        self.set(action, &[combo]);
    }

    /// Lay the entries of a later config file over these. An action the later
    /// file names loses its entries here, however either file spells it. Names
    /// that are no action are kept, for validation to report.
    fn merge(&mut self, later: Self) {
        let replaced: Vec<KeyAction> = later
            .overrides
            .keys()
            .filter_map(|name| KeyAction::from_str(name).ok())
            .collect();
        self.overrides.retain(|name, _| {
            KeyAction::from_str(name).map_or(true, |action| !replaced.contains(&action))
        });
        self.overrides.extend(later.overrides);
    }
}

// ---------------------------------------------------------------------------------------------
//  Partial config (for layered merging)
// ---------------------------------------------------------------------------------------------
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ConfigPartial {
    pub version: Option<u32>,
    pub font: Option<FontConfig>,
    pub cursor: Option<CursorConfig>,
    pub theme: Option<ThemeConfig>,
    pub shell: Option<ShellConfig>,
    pub logging: Option<LoggingConfig>,
    pub scrollback: Option<ScrollbackConfig>,
    pub ui: Option<UiConfig>,
    pub shader: Option<ShaderConfig>,
    pub tabs: Option<TabsConfig>,
    pub tab_title: Option<TabTitleConfig>,
    pub bell: Option<BellConfig>,
    pub security: Option<SecurityConfig>,
    pub paste_guard: Option<PasteGuardConfig>,
    pub close_guard: Option<CloseGuardConfig>,
    pub shell_integration: Option<ShellIntegrationConfig>,
    pub command_blocks: Option<CommandBlocksConfig>,
    pub notifications: Option<NotificationsConfig>,
    pub chrome: Option<ChromeConfig>,
    pub progress: Option<ProgressConfig>,
    pub keyboard: Option<KeyboardConfig>,
    pub selection: Option<SelectionConfig>,
    pub presets: Option<PresetsConfig>,
    pub custom_themes: Option<CustomThemesConfig>,
    pub keybindings: Option<KeybindingsConfig>,
    pub managed_by: Option<String>,
    pub startup: Option<StartupConfig>,
    pub onboarding: Option<OnboardingConfig>,
}

impl Config {
    /// Build a validated [`Config`] from TOML text, layered over
    /// [`Config::default`].
    ///
    /// This is the same pipeline the file loader runs for a single config
    /// file (parse into the partial config, apply it over the defaults, then
    /// validate), minus all filesystem and environment access, so it is
    /// deterministic and suitable for tests and fuzzing.
    ///
    /// # Errors
    /// Returns [`ConfigError::ParseStr`] if `contents` is not valid TOML for
    /// the config schema, or [`ConfigError::Validation`] if the resulting
    /// configuration is out of range.
    pub fn from_toml_str(contents: &str) -> Result<Self, ConfigError> {
        let partial = parse_partial(contents).map_err(|error| ConfigError::ParseStr {
            detail: ParseDetail::new(&error, contents),
        })?;
        let mut cfg = Self::default();
        cfg.apply_partial(partial);
        cfg.shell.sanitize_term(&mut Vec::new());
        cfg.validate()?;
        Ok(cfg)
    }

    fn apply_partial(&mut self, partial: ConfigPartial) {
        if let Some(v) = partial.version {
            self.version = v;
        }
        if let Some(font) = partial.font {
            self.font = font;
        }
        if let Some(cursor) = partial.cursor {
            self.cursor = cursor;
        }
        if let Some(theme) = partial.theme {
            self.theme = theme;
        }
        if let Some(shell) = partial.shell {
            self.shell = shell;
        }
        if let Some(logging) = partial.logging {
            self.logging = logging;
        }
        if let Some(scrollback) = partial.scrollback {
            self.scrollback = scrollback;
        }
        if let Some(ui) = partial.ui {
            self.ui = ui;
        }
        if let Some(shader) = partial.shader {
            self.shader = shader;
        }
        if let Some(tabs) = partial.tabs {
            self.tabs = tabs;
        }
        if let Some(tab_title) = partial.tab_title {
            self.tab_title = tab_title;
        }
        if let Some(bell) = partial.bell {
            self.bell = bell;
        }
        if let Some(security) = partial.security {
            self.security = security;
        }
        if let Some(paste_guard) = partial.paste_guard {
            self.paste_guard = paste_guard;
        }
        if let Some(close_guard) = partial.close_guard {
            self.close_guard = close_guard;
        }
        if let Some(shell_integration) = partial.shell_integration {
            self.shell_integration = shell_integration;
        }
        if let Some(command_blocks) = partial.command_blocks {
            self.command_blocks = command_blocks;
        }
        if let Some(notifications) = partial.notifications {
            self.notifications = notifications;
        }
        if let Some(chrome) = partial.chrome {
            self.chrome = chrome;
        }
        if let Some(progress) = partial.progress {
            self.progress = progress;
        }
        if let Some(keyboard) = partial.keyboard {
            self.keyboard = keyboard;
        }
        if let Some(selection) = partial.selection {
            self.selection = selection;
        }
        // Replaced as a whole, not merged by name, so that a later file can
        // remove a preset.
        if let Some(presets) = partial.presets {
            self.presets = presets;
        }
        // Replaced as a whole too, so that a later file can remove a theme.
        if let Some(custom_themes) = partial.custom_themes {
            self.custom_themes = custom_themes;
        }
        if let Some(keybindings) = partial.keybindings {
            // Merged, not replaced: a later layer changes only the actions it
            // names.
            self.keybindings.merge(keybindings);
        }
        if partial.managed_by.is_some() {
            self.managed_by = partial.managed_by;
        }
        if let Some(startup) = partial.startup {
            self.startup = startup;
        }
        if let Some(onboarding) = partial.onboarding {
            self.onboarding = onboarding;
        }
    }

    /// Apply CLI argument overrides on top of the loaded configuration.
    ///
    /// For options that exist in both CLI and TOML, CLI takes precedence. The
    /// full order, lowest first, is: defaults, the system config, the user
    /// config, the `FREMINAL_CONFIG` file, then the CLI (see
    /// `load_config_with_warnings`; `--config` replaces the three files).
    ///
    /// Only `Some` values override; `None` means the CLI flag was not specified
    /// and the TOML value (or default) is kept.
    pub fn apply_cli_overrides(
        &mut self,
        shell: Option<&str>,
        _write_logs_to_file: Option<bool>,
        hide_menu_bar: bool,
    ) {
        if let Some(shell_path) = shell {
            self.shell.path = Some(shell_path.to_owned());
        }
        // `write_logs_to_file` is intentionally ignored — file logging is always on.
        // The CLI flag is retained only for backwards compatibility (deprecation notice
        // is printed by the caller).

        if hide_menu_bar {
            self.ui.hide_menu_bar = true;
        }
    }

    /// Returns the effective file log level as a string.
    ///
    /// Falls back to `"info"` when the config does not specify a level.
    #[must_use]
    pub fn file_log_level(&self) -> &str {
        self.logging.level.as_deref().unwrap_or("info")
    }

    /// Returns the effective shell path, if configured.
    ///
    /// Returns `None` when neither CLI nor TOML specified a shell path,
    /// in which case the system default should be used.
    #[must_use]
    pub fn shell_path(&self) -> Option<&str> {
        self.shell.path.as_deref()
    }

    /// Returns `true` when the config is managed by an external tool
    /// (e.g. Nix home-manager).
    #[must_use]
    pub const fn is_managed(&self) -> bool {
        self.managed_by.is_some()
    }

    /// Before quoting a value of a new section here, read the comment after the
    /// section fields of [`Config`].
    fn validate(&self) -> Result<(), ConfigError> {
        if !(4.0..=96.0).contains(&self.font.size) {
            return Err(ConfigError::Validation(format!(
                "font.size={} out of allowed range (4.0–96.0)",
                self.font.size
            )));
        }

        if !(1.0..=2.0).contains(&self.font.line_height) {
            return Err(ConfigError::Validation(format!(
                "font.line_height={} out of allowed range (1.0–2.0)",
                self.font.line_height
            )));
        }

        if self.version == 0 {
            return Err(ConfigError::Validation("version must be >= 1".to_string()));
        }

        if self.scrollback.limit == 0 || self.scrollback.limit > 100_000 {
            return Err(ConfigError::Validation(format!(
                "scrollback.limit={} out of allowed range (1–100000)",
                self.scrollback.limit
            )));
        }

        if !(0.0..=1.0).contains(&self.ui.background_opacity) {
            return Err(ConfigError::Validation(format!(
                "ui.background_opacity={} out of allowed range (0.0–1.0)",
                self.ui.background_opacity
            )));
        }

        if !(0.0..=1.0).contains(&self.ui.background_image_opacity) {
            return Err(ConfigError::Validation(format!(
                "ui.background_image_opacity={} out of allowed range (0.0–1.0)",
                self.ui.background_image_opacity
            )));
        }

        // Validate the effective dark theme slug (also covers the deprecated `name` alias).
        let dark_slug = self.theme.effective_dark_name();
        if self.custom_themes.resolve(dark_slug).is_none() {
            return Err(ConfigError::Validation(format!(
                "theme.dark_name (or legacy theme.name)=\"{dark_slug}\" is not a recognized theme slug"
            )));
        }

        if self.custom_themes.resolve(&self.theme.light_name).is_none() {
            return Err(ConfigError::Validation(format!(
                "theme.light_name=\"{}\" is not a recognized theme slug",
                self.theme.light_name
            )));
        }

        self.presets
            .validate(&self.custom_themes)
            .map_err(|error| ConfigError::Validation(error.to_string()))?;

        self.custom_themes
            .validate()
            .map_err(|error| ConfigError::Validation(error.to_string()))?;

        // Validate keybinding overrides: every action name must be recognized,
        // and every combo must parse. In order of the names, so that which of
        // several bad entries is reported does not vary between runs.
        let overrides: BTreeMap<_, _> = self.keybindings.overrides.iter().collect();
        for (action_str, setting) in overrides {
            KeyAction::from_str(action_str).map_err(|e| {
                ConfigError::Validation(format!(
                    "keybindings: invalid action \"{action_str}\": {e}"
                ))
            })?;

            setting.parse().map_err(|(entry, e)| {
                let within = match setting {
                    ShortcutSetting::One(_) => "",
                    ShortcutSetting::Several(_) => " in its list",
                };
                ConfigError::Validation(format!(
                    "keybindings.{action_str}: invalid combo \"{entry}\"{within}: {e}"
                ))
            })?;
        }

        Ok(())
    }

    /// Build a [`BindingMap`] from the default bindings plus any user overrides
    /// specified in `[keybindings]`.
    ///
    /// # Errors
    ///
    /// Returns `ConfigError::Validation` if any override action name or combo
    /// string is invalid. (This should not happen if `validate()` has already
    /// been called, but the method is defensive.)
    pub fn build_binding_map(&self) -> Result<BindingMap, ConfigError> {
        let mut map = BindingMap::default();
        map.apply_overrides(&self.keybindings.overrides)
            .map_err(|e| ConfigError::Validation(format!("keybindings: {e}")))?;
        Ok(map)
    }
}

// ---------------------------------------------------------------------------------------------
//  Errors
// ---------------------------------------------------------------------------------------------
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("I/O error reading {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("TOML parse error in {path}: {detail}")]
    Parse { path: PathBuf, detail: ParseDetail },

    #[error("TOML parse error: {detail}")]
    ParseStr { detail: ParseDetail },

    #[error("Invalid configuration: {0}")]
    Validation(String),

    #[error("failed to serialize config: {0}")]
    Serialize(String),

    #[error("I/O error writing {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// What is about to be saved would not load together with another config
    /// file, which is `path`.
    #[error("{path} would not load: {problem}")]
    BreaksNextStart {
        path: PathBuf,
        cause: BreakCause,
        #[source]
        problem: Box<Self>,
    },
}

// ---------------------------------------------------------------------------------------------
//  Public loader
// ---------------------------------------------------------------------------------------------
/// Loads the configuration by applying layers in the following order (later layers override
/// earlier ones):
///
/// # Errors
/// Returns `ConfigError` if any config file cannot be read or parsed, or if the final config
/// is invalid.
///
/// Any non-fatal deprecation warnings (e.g. a config still using a renamed
/// key) are logged via `tracing::warn!`. Callers that need to surface the
/// warnings through their own channel (a startup warning buffer, a GUI toast)
/// should use [`load_config_with_warnings`] instead.
pub fn load_config(explicit_path: Option<&Path>) -> Result<Config, ConfigError> {
    let (cfg, warnings) = load_config_with_warnings(explicit_path)?;
    for warning in &warnings {
        tracing::warn!("{warning}");
    }
    Ok(cfg)
}

/// Load the configuration exactly like [`load_config`], but also return any
/// non-fatal deprecation warnings collected during the load instead of only
/// logging them.
///
/// This exists because config loading happens before the tracing subscriber
/// is initialised in `main`, so a `tracing::warn!` emitted here would be
/// swallowed. The binary threads these strings into its early-warning buffer
/// (replayed once logging is ready) and, on an interactive reload, into a
/// toast.
///
/// # Errors
/// Returns `ConfigError` if any config file cannot be read or parsed, or if
/// the final config is invalid.
pub fn load_config_with_warnings(
    explicit_path: Option<&Path>,
) -> Result<(Config, Vec<String>), ConfigError> {
    load_config_layers(&config_layer_paths(explicit_path))
}

/// Load the configuration from exactly `layers`, in order, on top of the
/// defaults.
///
/// Returns any non-fatal deprecation warnings as
/// [`load_config_with_warnings`] does. `layers` is normally the list
/// [`config_layer_paths`] or [`config_layer_paths_with`] returned.
///
/// # Errors
/// Returns `ConfigError` if any config file cannot be read or parsed, or if
/// the final config is invalid.
pub fn load_config_layers(layers: &[PathBuf]) -> Result<(Config, Vec<String>), ConfigError> {
    load_layers_with(layers, load_partial)
}

/// Apply what `read` gives for each of `layers`, in order, to the defaults,
/// and validate the result.
fn load_layers_with(
    layers: &[PathBuf],
    read: impl FnMut(&Path, &mut Vec<String>) -> Result<ConfigPartial, ConfigError>,
) -> Result<(Config, Vec<String>), ConfigError> {
    let (mut cfg, mut warnings) = merge_layers_with(layers, read)?;

    cfg.shell.sanitize_term(&mut warnings);
    cfg.ui
        .warn_about_transparent_background_colors(&mut warnings);
    cfg.presets.warn_about_unusable_env(&mut warnings);
    cfg.custom_themes.warn_about_built_in_names(&mut warnings);
    cfg.validate()?;
    Ok((cfg, warnings))
}

/// Apply what `read` gives for each of `layers`, in order, to the defaults.
fn merge_layers_with(
    layers: &[PathBuf],
    mut read: impl FnMut(&Path, &mut Vec<String>) -> Result<ConfigPartial, ConfigError>,
) -> Result<(Config, Vec<String>), ConfigError> {
    let mut cfg = Config::default();
    let mut warnings: Vec<String> = Vec::new();

    for path in layers {
        let partial = read(path, &mut warnings)?;
        cfg.apply_partial(partial);
    }

    Ok((cfg, warnings))
}

/// How the other config files are judged before a save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtherFiles {
    /// They may have been broken before this save, which is then not refused.
    MayBeBroken,
    /// A save has been refused for their sake, so they loaded until then.
    /// Whatever they say now is not a reason to let one through.
    MustLoad,
}

/// What [`check_next_start`] found of a save that may go ahead.
#[derive(Debug)]
pub enum NextStart {
    /// The config files will load.
    Loads,
    /// They will not, and did not before this save either. The error is a
    /// [`ConfigError::BreaksNextStart`].
    AlreadyBroken(ConfigError),
}

/// Why a save would leave a config file that does not load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BreakCause {
    /// The file uses something the change renames or removes.
    Dependency,
    /// The file has its own `[custom_themes]`, which replaces the user's
    /// whole, so that this theme of theirs is not there.
    CustomThemesReplaced { theme: String },
    /// The files were edited since they were read, and load as they are: the
    /// save would undo the edit.
    EditedSinceRead,
    /// The file does not load, whatever this change is: neither the config the
    /// session runs nor the files as they are now load either.
    DoesNotLoad,
}

/// Check that saving `new` leaves the config files loadable at the next start.
///
/// The save goes to the user config of `candidates`, and the files applied
/// around it (the system config and the `FREMINAL_CONFIG` file) may depend on
/// what it held: a theme it no longer defines, say. Nothing is written.
///
/// `committed` is the config the session was running or last saved. The files
/// are already broken, which does not refuse the save unless `others` says
/// otherwise, if they would not load with that in the user config and do not
/// load as they are now. Candidates with no user config, as with `--config`,
/// are never refused.
///
/// # Errors
///
/// [`ConfigError::BreaksNextStart`], naming the file that would no longer
/// load.
pub fn check_next_start(
    new: &Config,
    committed: &Config,
    candidates: &ConfigLayerCandidates,
    others: OtherFiles,
) -> Result<NextStart, ConfigError> {
    let Some(target) = candidates.user.as_deref() else {
        return Ok(NextStart::Loads);
    };
    // A config that is invalid by itself is for `save_config` to report.
    if new.validate().is_err() {
        return Ok(NextStart::Loads);
    }
    let target = followed(target);
    let layers: Vec<&Path> = [
        candidates.system.as_deref(),
        candidates.user.as_deref(),
        candidates.freminal_config.as_deref(),
    ]
    .into_iter()
    .flatten()
    // The file saved to will be there, whether or not it is yet.
    .filter(|&path| is_same_file(path, &target) || path.is_file())
    .collect();

    let Err(problem) = load_with_saved(&layers, &target, new) else {
        return Ok(NextStart::Loads);
    };
    let committed_loads = load_with_saved(&layers, &target, committed).is_ok();
    let on_disk: Vec<PathBuf> = layers
        .iter()
        .filter(|path| path.is_file())
        .map(|path| path.to_path_buf())
        .collect();
    let disk_loads = load_config_layers(&on_disk).is_ok();

    // The `FREMINAL_CONFIG` file is at fault if the rest load without it.
    let is_other = |path: &&Path| !is_same_file(path, &target);
    let later = candidates.freminal_config.as_deref().filter(is_other);
    let replaced = later
        .and_then(|later| replaced_theme(&layers, &target, new, later).map(|theme| (later, theme)));
    let (at_fault, cause) = if let Some((later, theme)) = replaced {
        (Some(later), BreakCause::CustomThemesReplaced { theme })
    } else {
        // A file that cannot be read or parsed is the one the problem names.
        let unreadable = match &problem {
            ConfigError::Io { path, .. } | ConfigError::Parse { path, .. } => layers
                .iter()
                .copied()
                .find(|&layer| layer == path)
                .filter(is_other),
            _ => None,
        };
        let at_fault = unreadable
            .or_else(|| {
                later.filter(|&later| {
                    let without: Vec<&Path> =
                        layers.iter().copied().filter(|&p| p != later).collect();
                    load_with_saved(&without, &target, new).is_ok()
                })
            })
            .or_else(|| candidates.system.as_deref().filter(is_other))
            .or(later);
        let cause = match (committed_loads, disk_loads) {
            (true, _) => BreakCause::Dependency,
            (false, true) => BreakCause::EditedSinceRead,
            (false, false) => BreakCause::DoesNotLoad,
        };
        (at_fault, cause)
    };
    let Some(path) = at_fault else {
        return Ok(NextStart::Loads);
    };
    let broken = ConfigError::BreaksNextStart {
        path: std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()),
        cause,
        problem: Box::new(problem),
    };
    if others == OtherFiles::MayBeBroken && !committed_loads && !disk_loads {
        Ok(NextStart::AlreadyBroken(broken))
    } else {
        Err(broken)
    }
}

/// A theme of `new` that would be named and not there because `later` has a
/// `[custom_themes]` section of its own.
fn replaced_theme(layers: &[&Path], target: &Path, new: &Config, later: &Path) -> Option<String> {
    load_partial(later, &mut Vec::new()).ok()?.custom_themes?;
    let contents = config_file_contents(new).ok()?;
    let layers: Vec<PathBuf> = layers.iter().map(|path| path.to_path_buf()).collect();
    let (merged, _) = merge_layers_with(&layers, |path, warnings| {
        read_as_saved(path, target, &contents, warnings)
    })
    .ok()?;
    let preset_themes = merged
        .presets
        .by_name
        .values()
        .flat_map(|preset| [preset.dark_theme.as_deref(), preset.light_theme.as_deref()])
        .flatten();
    [
        merged.theme.effective_dark_name(),
        merged.theme.light_name.as_str(),
    ]
    .into_iter()
    .chain(preset_themes)
    .find(|&name| {
        merged.custom_themes.resolve(name).is_none() && new.custom_themes.get(name).is_some()
    })
    .map(str::to_owned)
}

/// Load `layers` as they would be with `saved` written to `target`.
fn load_with_saved(layers: &[&Path], target: &Path, saved: &Config) -> Result<(), ConfigError> {
    let contents = config_file_contents(saved)?;
    let layers: Vec<PathBuf> = layers.iter().map(|path| path.to_path_buf()).collect();
    load_layers_with(&layers, |path, warnings| {
        read_as_saved(path, target, &contents, warnings)
    })
    .map(|_| ())
}

/// The layer `path` as it would be with `contents` written to `target`.
fn read_as_saved(
    path: &Path,
    target: &Path,
    contents: &str,
    warnings: &mut Vec<String>,
) -> Result<ConfigPartial, ConfigError> {
    if !is_same_file(path, target) {
        return load_partial(path, warnings);
    }
    parse_partial(contents).map_err(|error| ConfigError::Parse {
        path: path.to_path_buf(),
        detail: ParseDetail::new(&error, contents),
    })
}

/// Whether writing to `target`, which [`followed`] gave, writes `path`.
///
/// Where both exist the files themselves are compared, so that a hard link, or
/// another spelling on a file system that ignores case, is known for the same
/// file. On Windows a hard link is not: the standard library gives no way to
/// compare files there, only resolved paths.
fn is_same_file(path: &Path, target: &Path) -> bool {
    followed(path) == target || is_one_file(path, target)
}

#[cfg(unix)]
fn is_one_file(first: &Path, second: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    matches!(
        (fs::metadata(first), fs::metadata(second)),
        (Ok(first), Ok(second)) if (first.dev(), first.ino()) == (second.dev(), second.ino())
    )
}

#[cfg(not(unix))]
fn is_one_file(first: &Path, second: &Path) -> bool {
    matches!(
        (fs::canonicalize(first), fs::canonicalize(second)),
        (Ok(first), Ok(second)) if first == second
    )
}

/// The file `path` leads to through symbolic links, whether or not it exists:
/// writing to a link writes there.
fn followed(path: &Path) -> PathBuf {
    /// As many links as Linux follows in one path.
    const MOST_LINKS: usize = 40;

    let mut path = path.to_path_buf();
    for _ in 0..MOST_LINKS {
        let Ok(next) = fs::read_link(&path) else {
            break;
        };
        // An absolute `next` replaces the directory.
        path = match path.parent() {
            Some(directory) => directory.join(next),
            None => next,
        };
    }
    let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else {
        return path;
    };
    let directory = if directory.as_os_str().is_empty() {
        Path::new(".")
    } else {
        directory
    };
    fs::canonicalize(directory).map_or_else(|_| path.clone(), |directory| directory.join(name))
}

/// The config files [`load_config_with_warnings`] reads for `explicit_path`.
///
/// They are in the order it applies them (each later file overrides the
/// earlier ones). Without an explicit path the candidates come from this
/// machine: the system and user config paths and `FREMINAL_CONFIG` from the
/// process environment. See [`config_layer_paths_with`].
#[must_use]
pub fn config_layer_paths(explicit_path: Option<&Path>) -> Vec<PathBuf> {
    if let Some(path) = explicit_path {
        // Resolve nothing else: the user config path can create a directory.
        return vec![path.to_path_buf()];
    }
    config_layer_paths_with(None, &ConfigLayerCandidates::of_this_machine())
}

/// The config files one run of freminal loads: the `--config` path it was
/// given, if any, and the files [`config_layer_paths`] found for it at
/// startup.
///
/// Computed once at startup, so a later reload reads exactly the files
/// startup read, in the same order, without consulting the environment again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigFiles {
    /// The `--config` path, if one was given.
    pub explicit: Option<PathBuf>,
    /// The files to load, in order; empty when only the defaults apply.
    pub layers: Vec<PathBuf>,
    /// The files `layers` were chosen from, which may name one that is not
    /// there yet; empty with a `--config` path.
    pub candidates: ConfigLayerCandidates,
}

impl ConfigFiles {
    /// The config files for this process: `explicit` and the layers found
    /// for it now (see [`config_layer_paths`]).
    #[must_use]
    pub fn discover(explicit: Option<PathBuf>) -> Self {
        // With a `--config` path nothing else is resolved: finding the user
        // config path can create a directory.
        let candidates = if explicit.is_some() {
            ConfigLayerCandidates::default()
        } else {
            ConfigLayerCandidates::of_this_machine()
        };
        let layers = config_layer_paths_with(explicit.as_deref(), &candidates);
        Self {
            explicit,
            layers,
            candidates,
        }
    }
}

/// The environment variable naming a config file applied after the user
/// config.
pub const FREMINAL_CONFIG_ENV: &str = "FREMINAL_CONFIG";

/// The files that may supply config layers when no `--config` path is
/// given, in the order they apply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigLayerCandidates {
    /// The system-wide config file (Linux only).
    pub system: Option<PathBuf>,
    /// The platform user config file.
    pub user: Option<PathBuf>,
    /// The file named by `FREMINAL_CONFIG`.
    pub freminal_config: Option<PathBuf>,
}

impl ConfigLayerCandidates {
    /// The candidates on this machine: the real system and user config paths
    /// and `FREMINAL_CONFIG` from the process environment.
    #[must_use]
    pub fn of_this_machine() -> Self {
        Self {
            system: system_config_path(),
            user: user_config_path(),
            freminal_config: env::var_os(FREMINAL_CONFIG_ENV).map(PathBuf::from),
        }
    }
}

/// The config files a load reads, in the order it applies them, choosing
/// among `candidates` when there is no explicit path.
///
/// With an explicit path (`--config`) that file is the only layer, whether or
/// not it exists: the system, user and `FREMINAL_CONFIG` layers are skipped so
/// the file is fully isolated (no contamination from, for example, a Home
/// Manager managed config). Without one, the layers are the system config,
/// the user config and the `FREMINAL_CONFIG` file, each included only when it
/// is a file.
///
/// An empty list means a load uses only the built-in defaults.
#[must_use]
pub fn config_layer_paths_with(
    explicit_path: Option<&Path>,
    candidates: &ConfigLayerCandidates,
) -> Vec<PathBuf> {
    if let Some(path) = explicit_path {
        return vec![path.to_path_buf()];
    }

    [
        candidates.system.as_deref(),
        candidates.user.as_deref(),
        candidates.freminal_config.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|path| path.is_file())
    .map(Path::to_path_buf)
    .collect()
}

/// Saves the configuration to a TOML file.
///
/// If `path` is `Some`, the config is written to that exact location.
/// If `path` is `None`, the config is written to the platform-specific
/// user config path (e.g. `$XDG_CONFIG_HOME/freminal/config.toml`).
///
/// The config is validated before writing so that invalid values are
/// never persisted to disk.
///
/// On Unix a new file is created readable by its owner alone, and an existing
/// file is made so when `config` holds a file-transfer password or a preset
/// with environment variables; see `write_config_file`. A mode that cannot be
/// set never fails the save.
///
/// # Errors
///
/// Returns `ConfigError` if validation fails, serialization fails,
/// the target directory cannot be determined (no home directory), or
/// the file cannot be written.
pub fn save_config(config: &Config, path: Option<&Path>) -> Result<(), ConfigError> {
    config.validate()?;

    let target = match path {
        Some(p) => p.to_path_buf(),
        None => user_config_path().ok_or_else(|| {
            ConfigError::Validation(
                "cannot determine user config directory (no home directory?)".to_string(),
            )
        })?,
    };

    // Ensure the parent directory exists.
    if let Some(parent) = target.parent() {
        create_dir_if_missing(parent);
    }

    let toml_str = config_file_contents(config)?;

    let contents = if config.security.kitty_file_transfer_password.is_some()
        || config.presets.any_sets_env()
    {
        ConfigContents::HoldsSecrets
    } else {
        ConfigContents::NoSecrets
    };
    write_config_file(&target, &toml_str, contents).map_err(|source| ConfigError::Write {
        path: target,
        source,
    })
}

/// The text [`save_config`] writes for `config`.
fn config_file_contents(config: &Config) -> Result<String, ConfigError> {
    toml::to_string_pretty(config).map_err(|e| ConfigError::Serialize(e.to_string()))
}

/// Serialize `config` to TOML for diff / dirty-check purposes.
///
/// Used by callers that need a canonical string representation of a
/// `Config` for equality comparison (e.g. the Settings Modal's
/// unsaved-changes guard).  Uses the compact `toml::to_string` form rather
/// than `to_string_pretty` because only byte-equality matters.  Returns an
/// empty string on serialization failure; callers treat an empty baseline
/// as "always dirty", which conservatively triggers the confirm prompt
/// rather than silently dropping edits.
#[must_use]
pub fn serialize_config_for_diff(config: &Config) -> String {
    toml::to_string(config).unwrap_or_default()
}

/// Check whether the effective config file is writable.
///
/// If `explicit_path` is `Some`, that path is tested. Otherwise the
/// platform-specific user config path is resolved and tested.
///
/// Returns `true` when the file either does not yet exist (it can be created)
/// or exists and is writable.  Returns `false` when the file exists but
/// cannot be opened for writing, or when the config directory cannot be
/// determined.
#[must_use]
pub fn config_is_writable(explicit_path: Option<&Path>) -> bool {
    let path = match explicit_path {
        Some(p) => p.to_path_buf(),
        None => match user_config_path() {
            Some(p) => p,
            None => return false, // Can't determine config path — treat as non-writable.
        },
    };

    if !path.exists() {
        // File doesn't exist yet.  Check whether the parent directory is
        // writable (i.e. we could create the file).
        return path
            .parent()
            .is_some_and(|parent| !parent.exists() || is_dir_writable(parent));
    }

    // File exists — try opening it for writing (append mode so we don't
    // truncate).
    fs::OpenOptions::new().append(true).open(&path).is_ok()
}

/// Returns `true` when `dir` exists and we can write to it.
fn is_dir_writable(dir: &Path) -> bool {
    // Try creating and immediately removing a probe file.
    let probe = dir.join(".freminal_write_probe");
    if fs::write(&probe, b"").is_ok() {
        let _ = fs::remove_file(&probe);
        true
    } else {
        false
    }
}

// ---------------------------------------------------------------------------------------------
//  Helpers
// ---------------------------------------------------------------------------------------------
fn load_partial(path: &Path, warnings: &mut Vec<String>) -> Result<ConfigPartial, ConfigError> {
    let contents = fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;

    collect_deprecated_key_warnings(path, &contents, warnings);

    parse_partial(&contents).map_err(|error| ConfigError::Parse {
        path: path.to_path_buf(),
        detail: ParseDetail::new(&error, &contents),
    })
}

/// Parse TOML text into a [`ConfigPartial`]. Shared by the file loader
/// ([`load_partial`]) and the string loader ([`Config::from_toml_str`]) so the
/// two cannot drift apart.
fn parse_partial(contents: &str) -> Result<ConfigPartial, toml::de::Error> {
    toml::from_str(contents)
}

/// Append a human-readable warning for any deprecated config keys present in
/// a config file, before the file is deserialized.
///
/// Deprecated keys still load (via `#[serde(alias = ...)]`), so this warning
/// is the only signal a user gets that their key name is obsolete and should
/// be updated. The scan parses the raw TOML into a generic value so a
/// key-name match inside a comment or string cannot produce a false positive.
///
/// Warnings are collected rather than logged directly because config loading
/// runs before the tracing subscriber is initialised (see
/// [`load_config_with_warnings`]).
///
/// Currently detects:
/// - `[notifications] routing_info` — renamed to `routing_osc_text`.
fn collect_deprecated_key_warnings(path: &Path, contents: &str, warnings: &mut Vec<String>) {
    // A parse failure here is not fatal: the real deserialize below reports
    // the error with proper context, so a malformed file simply skips the
    // deprecation scan.  Use `toml::from_str` (document parse) rather than
    // `str::parse`/`Value::from_str`, which rejects a document containing
    // table headers in this toml version.
    let Ok(value) = toml::from_str::<toml::Value>(contents) else {
        return;
    };

    if config_uses_deprecated_routing_info(&value) {
        warnings.push(format!(
            "config key `[notifications] routing_info` in {} is deprecated and \
             was renamed to `routing_osc_text`; it still works via \
             a compatibility alias but you should rename it in your config",
            path.display()
        ));
    }
}

/// Whether a parsed config document contains the deprecated
/// `[notifications] routing_info` key (renamed to `routing_osc_text`).
/// Extracted as a pure predicate so the detection is unit-testable without a
/// tracing subscriber.
fn config_uses_deprecated_routing_info(value: &toml::Value) -> bool {
    value
        .get("notifications")
        .and_then(toml::Value::as_table)
        .is_some_and(|table| table.contains_key("routing_info"))
}

// ---------------------------------------------------------------------------------------------
//  Platform-specific config paths
// ---------------------------------------------------------------------------------------------
// `missing_const_for_fn`: `PathBuf::from()` is not `const`, so the Linux branch prevents
// making this `const` even though the non-Linux branch would qualify.
// `unnecessary_wraps`: the `Option` is necessary for the shared return type across cfg branches;
// the non-Linux arm returns `None` by design, not by accident.
#[allow(clippy::missing_const_for_fn, clippy::unnecessary_wraps)]
fn system_config_path() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        Some(PathBuf::from("/etc/freminal/config.toml"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// User config paths:
///
/// Linux:   `$XDG_CONFIG_HOME/freminal/config.toml`
/// macOS:   ~/Library/Application Support/Freminal/config.toml
/// Windows: %APPDATA%\Freminal\config.toml
#[allow(unreachable_code)]
#[must_use]
pub(crate) fn user_config_path() -> Option<PathBuf> {
    let base = BaseDirs::new()?;

    #[cfg(target_os = "macos")]
    {
        let mut p = base.data_dir().join("Freminal");
        create_dir_if_missing(&p);
        p.push("config.toml");
        return Some(p);
    }

    #[cfg(target_os = "windows")]
    {
        let mut p = base.data_dir().join("Freminal");
        create_dir_if_missing(&p);
        p.push("config.toml");
        return Some(p);
    }

    // Linux / BSD / everything else Unix-y
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    {
        let mut p = base.config_dir().join("freminal");
        create_dir_if_missing(&p);
        p.push("config.toml");
        return Some(p);
    }

    None
}

fn create_dir_if_missing(path: &Path) {
    if !path.exists() {
        let _ = fs::create_dir_all(path);
    }
}

/// Returns the platform-canonical log directory for Freminal.
///
/// | Platform  | Path                            |
/// |-----------|---------------------------------|
/// | Linux/BSD | `$XDG_STATE_HOME/freminal/`     |
/// | macOS     | `~/Library/Logs/Freminal/`      |
/// | Windows   | `%LOCALAPPDATA%\Freminal\logs\` |
///
/// The directory is created if it does not already exist.
/// Returns `None` only if the platform's base directories cannot be determined
/// (e.g. no home directory).
#[allow(unreachable_code)]
#[must_use]
pub fn log_dir() -> Option<PathBuf> {
    let base = BaseDirs::new()?;

    #[cfg(target_os = "macos")]
    {
        let p = base.home_dir().join("Library/Logs/Freminal");
        create_dir_if_missing(&p);
        return Some(p);
    }

    #[cfg(target_os = "windows")]
    {
        let p = base.data_local_dir().join("Freminal").join("logs");
        create_dir_if_missing(&p);
        return Some(p);
    }

    // Linux / BSD / everything else Unix-y — use XDG state dir.
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    {
        // `state_dir()` returns `$XDG_STATE_HOME` (typically `~/.local/state`).
        let p = base.state_dir()?.join("freminal");
        create_dir_if_missing(&p);
        return Some(p);
    }

    None
}

/// Process-environment helpers shared by every test module that mutates
/// `HOME`, `XDG_*` or the shell-integration variables.
#[cfg(test)]
pub(crate) mod test_env {
    use std::ffi::OsString;
    use std::sync::Mutex;

    /// Serializes every test that mutates process-wide environment variables
    /// consulted by the directory functions (`HOME`, `XDG_*_HOME`,
    /// `FREMINAL_RESOURCES_DIR`, `XDG_DATA_DIRS`).  It is the only such lock,
    /// so lock order cannot deadlock.  `PoisonError` is ignored: a panicking
    /// test poisons the lock but its guards still restore the variables on
    /// unwind.
    pub static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// Takes [`ENV_LOCK`], ignoring poisoning.
    #[cfg(unix)]
    pub fn lock_env() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// RAII guard that sets (or removes) an env var on creation and restores
    /// the previous value on drop, even if the test panics.  Hold
    /// [`ENV_LOCK`] while it is alive.
    pub struct EnvVarGuard {
        key: &'static str,
        prev: Option<OsString>,
    }

    impl EnvVarGuard {
        pub fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
            let prev = std::env::var_os(key);
            // SAFETY: test code; concurrent mutation is serialized via `ENV_LOCK`.
            unsafe {
                std::env::set_var(key, value);
            }
            Self { key, prev }
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        pub fn remove(key: &'static str) -> Self {
            let prev = std::env::var_os(key);
            // SAFETY: test code; concurrent mutation is serialized via `ENV_LOCK`.
            unsafe {
                std::env::remove_var(key);
            }
            Self { key, prev }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            // SAFETY: test code; concurrent mutation is serialized via `ENV_LOCK`.
            unsafe {
                if let Some(ref v) = self.prev {
                    std::env::set_var(self.key, v);
                } else {
                    std::env::remove_var(self.key);
                }
            }
        }
    }

    /// Runs `f` with `HOME` pointing at a fresh absolute temp directory and
    /// clearing the `XDG_*_HOME` variables on Linux/BSD so nothing resolves outside it,
    /// and holding [`ENV_LOCK`] for the duration.  Other variables are left as they are.
    #[cfg(unix)]
    pub fn with_home<R>(f: impl FnOnce(&std::path::Path) -> R) -> R {
        let _lock = lock_env();
        let dir = crate::test_temp::tempdir().expect("failed to create temp home");
        let home = dir.path().to_path_buf();
        let _g_home = EnvVarGuard::set("HOME", &home);
        #[cfg(all(unix, not(target_os = "macos")))]
        let _g_xdg =
            ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME"].map(EnvVarGuard::remove);
        f(&home)
    }

    /// How an `XDG_*_HOME` variable is presented to the code under test.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[derive(Debug, Clone, Copy)]
    pub enum XdgCase {
        /// Set to an absolute path outside `HOME`.
        Absolute,
        /// Not set at all.
        Unset,
        /// Set to a relative path, which the XDG spec says to ignore.
        Relative,
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    impl XdgCase {
        pub const ALL: [Self; 3] = [Self::Absolute, Self::Unset, Self::Relative];
    }

    /// Runs `f(home, base)` where `base` is the base directory the code under
    /// test must resolve for `var` in the given case: the variable's own
    /// value when absolute, otherwise `home.join(default_under_home)`.
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn with_xdg_base<R>(
        var: &'static str,
        default_under_home: &str,
        case: XdgCase,
        f: impl FnOnce(&std::path::Path, &std::path::Path) -> R,
    ) -> R {
        with_home(|home| {
            let xdg_dir = crate::test_temp::tempdir().expect("failed to create temp xdg dir");
            let default_base: std::path::PathBuf = home.join(default_under_home);
            let (_guard, base) = match case {
                XdgCase::Absolute => (
                    EnvVarGuard::set(var, xdg_dir.path()),
                    xdg_dir.path().to_path_buf(),
                ),
                XdgCase::Unset => (EnvVarGuard::remove(var), default_base),
                XdgCase::Relative => (EnvVarGuard::set(var, "relative/xdg"), default_base),
            };
            f(home, &base)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom_theme::{CustomTheme, ThemeColor};
    use crate::preset::{Preset, PresetEnv};
    use crate::themes;

    /// Minimal wrapper used to assert the TOML key/value form of
    /// [`GutterPosition`] independent of the full [`Config`] document.
    #[derive(Serialize)]
    struct GutterToml {
        gutter: GutterPosition,
    }

    #[test]
    fn font_config_default_ligatures_true() {
        let cfg = FontConfig::default();
        assert!(cfg.ligatures, "ligatures should default to true");
    }

    #[test]
    fn font_config_deserialize_ligatures_true() {
        let toml_str = r"
[font]
size = 14.0
ligatures = true
";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let font = partial.font.expect("font section should be present");
        assert!(font.ligatures);
    }

    #[test]
    fn font_config_deserialize_ligatures_false() {
        let toml_str = r"
[font]
size = 14.0
ligatures = false
";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let font = partial.font.expect("font section should be present");
        assert!(!font.ligatures);
    }

    #[test]
    fn font_config_missing_ligatures_defaults_true() {
        // Backward compatibility: old config files without `ligatures` field
        // should default to true.
        let toml_str = r"
[font]
size = 14.0
";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let font = partial.font.expect("font section should be present");
        assert!(
            font.ligatures,
            "missing ligatures field should default to true"
        );
    }

    #[test]
    fn full_config_default_has_ligatures_true() {
        let cfg = Config::default();
        assert!(cfg.font.ligatures);
    }

    #[test]
    fn font_config_default_line_height_is_1_05() {
        let cfg = FontConfig::default();
        assert!(
            (cfg.line_height - 1.05).abs() < f32::EPSILON,
            "line_height should default to 1.05, got {}",
            cfg.line_height
        );
    }

    #[test]
    fn font_config_line_height_round_trips_through_toml() {
        let cfg = FontConfig {
            line_height: 1.25,
            ..FontConfig::default()
        };
        let toml_str = toml::to_string_pretty(&cfg).expect("FontConfig should serialize");
        assert!(
            toml_str.contains("line_height = 1.25"),
            "serialized TOML should contain the line_height key: {toml_str}"
        );
        let parsed: FontConfig = toml::from_str(&toml_str).expect("valid TOML should parse");
        assert!(
            (parsed.line_height - 1.25).abs() < f32::EPSILON,
            "line_height should survive the round trip, got {}",
            parsed.line_height
        );
    }

    #[test]
    fn font_config_missing_line_height_defaults_to_1_05() {
        // Backward compatibility: old config files without `line_height` must
        // fall back to the 1.05 default.
        let toml_str = r"
[font]
size = 14.0
";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let font = partial.font.expect("font section should be present");
        assert!(
            (font.line_height - 1.05).abs() < f32::EPSILON,
            "missing line_height should default to 1.05, got {}",
            font.line_height
        );
    }

    #[test]
    fn config_rejects_out_of_range_line_height() {
        let mut cfg = Config::default();
        cfg.font.line_height = 3.0;
        assert!(
            cfg.validate().is_err(),
            "line_height above 2.0 must fail validation"
        );
        cfg.font.line_height = 0.5;
        assert!(
            cfg.validate().is_err(),
            "line_height below 1.0 must fail validation"
        );
    }

    #[test]
    fn shell_integration_and_command_blocks_round_trip_through_toml() {
        let mut cfg = Config::default();
        cfg.shell_integration.set_term_program = false;
        cfg.shell_integration.sudo_preserve_terminfo = false;
        cfg.shell_integration.reset_input_modes_on_command_end = false;
        cfg.shell_integration.click_to_move_cursor = false;
        cfg.command_blocks.enabled = false;
        cfg.command_blocks.show_duration = false;
        cfg.command_blocks.duration_threshold_secs = 5.5;
        cfg.command_blocks.gutter = GutterPosition::Off;

        let toml = toml::to_string_pretty(&cfg).expect("serialise default config");
        let parsed: Config = toml::from_str(&toml).expect("re-parse");

        assert!(!parsed.shell_integration.set_term_program);
        assert!(!parsed.shell_integration.sudo_preserve_terminfo);
        assert!(!parsed.shell_integration.reset_input_modes_on_command_end);
        assert!(!parsed.shell_integration.click_to_move_cursor);
        assert!(!parsed.command_blocks.enabled);
        assert!(!parsed.command_blocks.show_duration);
        assert!((parsed.command_blocks.duration_threshold_secs - 5.5_f32).abs() < f32::EPSILON);
        assert_eq!(parsed.command_blocks.gutter, GutterPosition::Off);
    }

    fn threshold_of(secs: f32) -> std::time::Duration {
        CommandBlocksConfig {
            duration_threshold_secs: secs,
            ..CommandBlocksConfig::default()
        }
        .duration_threshold()
    }

    #[test]
    fn duration_threshold_converts_ordinary_values() {
        use std::time::Duration;

        assert_eq!(threshold_of(2.0), Duration::from_secs(2));
        assert_eq!(threshold_of(0.0), Duration::ZERO);
    }

    #[test]
    fn duration_threshold_of_a_negative_or_nan_value_is_zero() {
        use std::time::Duration;

        assert_eq!(threshold_of(-3.0), Duration::ZERO);
        assert_eq!(threshold_of(f32::NEG_INFINITY), Duration::ZERO);
        assert_eq!(threshold_of(f32::NAN), Duration::ZERO);
    }

    #[test]
    fn duration_threshold_of_an_infinite_or_huge_value_is_the_maximum() {
        use std::time::Duration;

        assert_eq!(threshold_of(f32::INFINITY), Duration::MAX);
        assert_eq!(threshold_of(f32::MAX), Duration::MAX);
    }

    #[test]
    fn duration_threshold_infinity_parses_from_toml_and_does_not_panic() {
        let parsed: CommandBlocksConfig =
            toml::from_str("duration_threshold_secs = inf").expect("toml accepts inf");

        assert_eq!(parsed.duration_threshold(), std::time::Duration::MAX);
    }

    #[test]
    fn paste_guard_defaults_are_safer_by_default() {
        let cfg = PasteGuardConfig::default();
        assert!(cfg.enabled);
        assert!(cfg.multiline);
        assert!(cfg.control_chars);
        // Pattern matching is enabled by default (dangerous-command detection
        // is on out of the box).
        assert!(cfg.patterns);
        assert_eq!(cfg.pattern_list, default_paste_guard_patterns());
        assert_ne!(cfg.pattern_list, [] as [String; 0]);
    }

    #[test]
    fn paste_guard_round_trips_through_toml() {
        let mut cfg = Config::default();
        cfg.paste_guard.enabled = false;
        cfg.paste_guard.multiline = false;
        cfg.paste_guard.control_chars = false;
        cfg.paste_guard.patterns = false;
        cfg.paste_guard.pattern_list = vec![r"\bgit\s+push\b".to_owned()];

        let toml = toml::to_string_pretty(&cfg).expect("serialise config");
        let parsed: Config = toml::from_str(&toml).expect("re-parse");

        assert!(!parsed.paste_guard.enabled);
        assert!(!parsed.paste_guard.multiline);
        assert!(!parsed.paste_guard.control_chars);
        assert!(!parsed.paste_guard.patterns);
        assert_eq!(parsed.paste_guard.pattern_list, vec![r"\bgit\s+push\b"]);
    }

    #[test]
    fn paste_guard_default_patterns_all_compile() {
        let cfg = PasteGuardConfig::default();
        let invalid = cfg.invalid_patterns();
        assert!(
            invalid.is_empty(),
            "default paste-guard patterns must all compile: {invalid:?}"
        );
    }

    #[test]
    fn paste_guard_invalid_patterns_are_reported() {
        let cfg = PasteGuardConfig {
            // `[` opens an unterminated character class; `(` an unclosed group.
            pattern_list: vec![r"\bsudo\b".to_owned(), "[".to_owned(), "(".to_owned()],
            ..PasteGuardConfig::default()
        };

        let invalid = cfg.invalid_patterns();
        assert_eq!(
            invalid.len(),
            2,
            "exactly the two malformed patterns: {invalid:?}"
        );
        let bad: Vec<&str> = invalid.iter().map(|(p, _)| p.as_str()).collect();
        assert!(bad.contains(&"["));
        assert!(bad.contains(&"("));
        assert!(!bad.contains(&r"\bsudo\b"));
    }

    #[test]
    fn notifications_default_is_opt_in() {
        let cfg = NotificationsConfig::default();
        assert!(!cfg.enabled);
        assert!(cfg.osc_9);
        assert!(cfg.osc_777);
        assert!(cfg.on_command_finished);
        assert!((cfg.command_finished_threshold_secs - 10.0_f32).abs() < f32::EPSILON);
        assert_eq!(cfg.routing_error, NotificationRouting::Both);
        assert_eq!(cfg.routing_osc_text, NotificationRouting::Toast);
        assert_eq!(cfg.routing_osc99, NotificationRouting::Both);
        assert_eq!(
            cfg.routing_command_finished,
            NotificationRouting::SystemWhenUnfocused
        );
        assert_eq!(
            cfg.command_finished_template,
            "{command} finished in {duration} (exit {exit_code})"
        );
    }

    #[test]
    fn osc99_filters_default_to_empty() {
        assert_eq!(
            NotificationsConfig::default().osc99_filters,
            Vec::<String>::new()
        );
    }

    #[test]
    fn osc99_filters_round_trip_through_toml() {
        let mut cfg = Config::default();
        cfg.notifications.osc99_filters = vec![
            "all".to_owned(),
            r"app:^slack$".to_owned(),
            r"type:^im\.".to_owned(),
            "title:(?i)spam".to_owned(),
        ];

        let toml = toml::to_string_pretty(&cfg).expect("serialise config");
        let parsed: Config = toml::from_str(&toml).expect("re-parse");

        assert_eq!(
            parsed.notifications.osc99_filters,
            cfg.notifications.osc99_filters
        );
    }

    #[test]
    fn freminal_toast_categories_default_to_toast() {
        let cfg = NotificationsConfig::default();
        assert_eq!(cfg.routing_clipboard_copy, FreminalToastRouting::Toast);
        assert_eq!(cfg.routing_clipboard_remote, FreminalToastRouting::Toast);
        assert_eq!(cfg.routing_layout, FreminalToastRouting::Toast);
        assert_eq!(cfg.routing_recording, FreminalToastRouting::Toast);
        assert_eq!(cfg.routing_paste_blocked, FreminalToastRouting::Toast);
        assert_eq!(cfg.routing_config_reload, FreminalToastRouting::Toast);
        assert_eq!(cfg.routing_held_pane_reset, FreminalToastRouting::Toast);
    }

    #[test]
    fn resize_overlay_defaults_on() {
        assert!(NotificationsConfig::default().show_resize_overlay);
    }

    #[test]
    fn notifications_round_trip_through_toml() {
        let mut cfg = Config::default();
        cfg.notifications.enabled = true;
        cfg.notifications.osc_9 = false;
        cfg.notifications.osc_777 = false;
        cfg.notifications.osc_99 = false;
        cfg.notifications.on_command_finished = false;
        cfg.notifications.command_finished_threshold_secs = 3.5;
        cfg.notifications.routing_error = NotificationRouting::Disabled;
        cfg.notifications.routing_osc_text = NotificationRouting::Both;
        cfg.notifications.routing_osc99 = NotificationRouting::Toast;
        cfg.notifications.routing_command_finished = NotificationRouting::Toast;
        cfg.notifications.command_finished_template = "{command}: {exit_code}".to_owned();

        let toml = toml::to_string_pretty(&cfg).expect("serialise config");
        let parsed: Config = toml::from_str(&toml).expect("re-parse");

        assert!(parsed.notifications.enabled);
        assert!(!parsed.notifications.osc_9);
        assert!(!parsed.notifications.osc_777);
        assert!(!parsed.notifications.osc_99);
        assert!(!parsed.notifications.on_command_finished);
        assert!(
            (parsed.notifications.command_finished_threshold_secs - 3.5_f32).abs() < f32::EPSILON
        );
        assert_eq!(
            parsed.notifications.routing_error,
            NotificationRouting::Disabled
        );
        assert!(
            toml.contains("routing_error = \"disabled\""),
            "Disabled should serialize as the literal string \"disabled\": {toml}"
        );
        assert_eq!(
            parsed.notifications.routing_osc_text,
            NotificationRouting::Both
        );
        assert_eq!(
            parsed.notifications.routing_osc99,
            NotificationRouting::Toast
        );
        assert_eq!(
            parsed.notifications.routing_command_finished,
            NotificationRouting::Toast
        );
        assert_eq!(
            parsed.notifications.command_finished_template,
            "{command}: {exit_code}"
        );
    }

    #[test]
    fn deprecated_routing_info_key_still_loads_via_alias() {
        // `routing_info` was renamed to `routing_osc_text`. A config
        // still using the old key must keep working (via the serde alias)
        // rather than silently reverting to the default.
        let toml_str = "\
[notifications]
routing_info = \"system\"
";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("alias should parse");
        let mut cfg = Config::default();
        cfg.apply_partial(partial);
        assert_eq!(
            cfg.notifications.routing_osc_text,
            NotificationRouting::System,
            "deprecated routing_info must load into routing_osc_text"
        );
    }

    #[test]
    fn deprecated_routing_info_is_detected() {
        // The pure predicate backing the load-time deprecation warning.
        let with_old: toml::Value =
            toml::from_str("[notifications]\nrouting_info = \"toast\"\n").expect("valid TOML");
        assert!(config_uses_deprecated_routing_info(&with_old));

        let with_new: toml::Value =
            toml::from_str("[notifications]\nrouting_osc_text = \"toast\"\n").expect("valid TOML");
        assert!(!config_uses_deprecated_routing_info(&with_new));

        let no_section: toml::Value = toml::from_str("[font]\nsize = 14.0\n").expect("valid TOML");
        assert!(!config_uses_deprecated_routing_info(&no_section));
    }

    #[test]
    fn notification_routing_disabled_serializes_as_literal_string() {
        // TOML documents must be tables, so bare enum values are wrapped in a
        // single-field helper struct for the round trip.
        #[derive(Serialize, Deserialize)]
        struct Wrapper {
            routing: NotificationRouting,
        }

        let wrapper = Wrapper {
            routing: NotificationRouting::Disabled,
        };
        let toml = toml::to_string_pretty(&wrapper).expect("serialise NotificationRouting");
        assert!(
            toml.contains("routing = \"disabled\""),
            "Disabled should serialize as the literal string \"disabled\": {toml}"
        );

        let parsed: Wrapper = toml::from_str(&toml).expect("re-parse NotificationRouting");
        assert_eq!(parsed.routing, NotificationRouting::Disabled);
    }

    #[test]
    fn freminal_toast_routing_round_trips_through_toml() {
        // TOML documents must be tables, so bare enum values are wrapped in a
        // single-field helper struct for the round trip.
        #[derive(Serialize, Deserialize)]
        struct Wrapper {
            routing: FreminalToastRouting,
        }

        assert!(FreminalToastRouting::Toast.wants_toast());
        assert!(!FreminalToastRouting::Disabled.wants_toast());

        let toast_toml = toml::to_string_pretty(&Wrapper {
            routing: FreminalToastRouting::Toast,
        })
        .expect("serialise FreminalToastRouting::Toast");
        assert!(
            toast_toml.contains("routing = \"toast\""),
            "Toast should serialize as the literal string \"toast\": {toast_toml}"
        );

        let disabled_toml = toml::to_string_pretty(&Wrapper {
            routing: FreminalToastRouting::Disabled,
        })
        .expect("serialise FreminalToastRouting::Disabled");
        assert!(
            disabled_toml.contains("routing = \"disabled\""),
            "Disabled should serialize as the literal string \"disabled\": {disabled_toml}"
        );

        let parsed_toast: Wrapper =
            toml::from_str(&toast_toml).expect("re-parse FreminalToastRouting::Toast");
        assert_eq!(parsed_toast.routing, FreminalToastRouting::Toast);

        let parsed_disabled: Wrapper =
            toml::from_str(&disabled_toml).expect("re-parse FreminalToastRouting::Disabled");
        assert_eq!(parsed_disabled.routing, FreminalToastRouting::Disabled);
    }

    #[test]
    fn freminal_toast_category_routing_round_trips() {
        let mut cfg = Config::default();
        cfg.notifications.routing_clipboard_copy = FreminalToastRouting::Disabled;
        cfg.notifications.routing_clipboard_remote = FreminalToastRouting::Toast;
        cfg.notifications.routing_layout = FreminalToastRouting::Toast;
        cfg.notifications.routing_recording = FreminalToastRouting::Toast;
        cfg.notifications.routing_paste_blocked = FreminalToastRouting::Disabled;
        cfg.notifications.routing_config_reload = FreminalToastRouting::Toast;
        cfg.notifications.show_resize_overlay = false;

        let toml = toml::to_string_pretty(&cfg).expect("serialise config");
        assert!(
            toml.contains("routing_paste_blocked = \"disabled\""),
            "Disabled should serialize as the literal string \"disabled\": {toml}"
        );

        let parsed: Config = toml::from_str(&toml).expect("re-parse");

        assert_eq!(
            parsed.notifications.routing_clipboard_copy,
            FreminalToastRouting::Disabled
        );
        assert_eq!(
            parsed.notifications.routing_clipboard_remote,
            FreminalToastRouting::Toast
        );
        assert_eq!(
            parsed.notifications.routing_layout,
            FreminalToastRouting::Toast
        );
        assert_eq!(
            parsed.notifications.routing_recording,
            FreminalToastRouting::Toast
        );
        assert_eq!(
            parsed.notifications.routing_paste_blocked,
            FreminalToastRouting::Disabled
        );
        assert_eq!(
            parsed.notifications.routing_config_reload,
            FreminalToastRouting::Toast
        );
        assert!(!parsed.notifications.show_resize_overlay);
    }

    #[test]
    fn routing_for_category_maps_each_variant() {
        let cfg = NotificationsConfig {
            routing_clipboard_copy: FreminalToastRouting::Disabled,
            routing_clipboard_remote: FreminalToastRouting::Toast,
            routing_layout: FreminalToastRouting::Toast,
            routing_recording: FreminalToastRouting::Disabled,
            routing_paste_blocked: FreminalToastRouting::Toast,
            routing_config_reload: FreminalToastRouting::Disabled,
            routing_held_pane_reset: FreminalToastRouting::Disabled,
            ..NotificationsConfig::default()
        };
        assert_eq!(
            cfg.routing_for_category(FreminalToastCategory::HeldPaneReset),
            FreminalToastRouting::Disabled
        );

        assert_eq!(
            cfg.routing_for_category(FreminalToastCategory::ClipboardCopy),
            FreminalToastRouting::Disabled
        );
        assert_eq!(
            cfg.routing_for_category(FreminalToastCategory::ClipboardRemote),
            FreminalToastRouting::Toast
        );
        assert_eq!(
            cfg.routing_for_category(FreminalToastCategory::Layout),
            FreminalToastRouting::Toast
        );
        assert_eq!(
            cfg.routing_for_category(FreminalToastCategory::Recording),
            FreminalToastRouting::Disabled
        );
        assert_eq!(
            cfg.routing_for_category(FreminalToastCategory::PasteBlocked),
            FreminalToastRouting::Toast
        );
        assert_eq!(
            cfg.routing_for_category(FreminalToastCategory::ConfigReload),
            FreminalToastRouting::Disabled
        );
    }

    #[test]
    fn chrome_round_trips_through_toml() {
        let mut cfg = Config::default();
        cfg.chrome.profile = crate::gui_theme::StyleProfile::Retro;

        let toml = toml::to_string_pretty(&cfg).expect("serialise config");
        // The profile must serialize as the lowercase `StyleProfile` form.
        assert!(
            toml.contains("profile = \"retro\""),
            "chrome.profile should serialize as lowercase: {toml}"
        );

        let parsed: Config = toml::from_str(&toml).expect("re-parse");
        assert_eq!(parsed.chrome.profile, crate::gui_theme::StyleProfile::Retro);
    }

    #[test]
    fn chrome_defaults_to_modern() {
        assert_eq!(
            Config::default().chrome.profile,
            crate::gui_theme::StyleProfile::Modern
        );
    }

    // ── Progress config tests ────────────────────────────────────────

    #[test]
    fn progress_config_defaults_to_enabled() {
        assert!(
            ProgressConfig::default().enabled,
            "progress indicator should be enabled by default"
        );
    }

    #[test]
    fn progress_round_trips_through_toml() {
        let mut cfg = Config::default();
        cfg.progress.enabled = false;

        let toml = toml::to_string_pretty(&cfg).expect("serialise config");
        let parsed: Config = toml::from_str(&toml).expect("re-parse");
        assert!(!parsed.progress.enabled);
    }

    #[test]
    fn progress_config_apply_partial() {
        let mut cfg = Config::default();
        assert!(cfg.progress.enabled);

        let partial: ConfigPartial = toml::from_str(
            r"
[progress]
enabled = false
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(
            !cfg.progress.enabled,
            "[progress] must merge through ConfigPartial"
        );
    }

    #[test]
    fn notification_routing_serializes_as_snake_case() {
        #[derive(Serialize)]
        struct RoutingToml {
            routing: NotificationRouting,
        }
        let cases = [
            (NotificationRouting::Toast, "routing = \"toast\""),
            (NotificationRouting::System, "routing = \"system\""),
            (NotificationRouting::Both, "routing = \"both\""),
            (
                NotificationRouting::SystemWhenUnfocused,
                "routing = \"system_when_unfocused\"",
            ),
        ];
        for (routing, expected) in cases {
            let toml = toml::to_string(&RoutingToml { routing }).expect("serialise");
            assert!(toml.contains(expected), "got: {toml}");
        }
    }

    #[test]
    fn notification_routing_dispatch_decisions() {
        // Toast: always toast, never system.
        assert!(NotificationRouting::Toast.wants_toast(true));
        assert!(NotificationRouting::Toast.wants_toast(false));
        assert!(!NotificationRouting::Toast.wants_system(true));
        assert!(!NotificationRouting::Toast.wants_system(false));

        // System: never toast, always system.
        assert!(!NotificationRouting::System.wants_toast(true));
        assert!(!NotificationRouting::System.wants_toast(false));
        assert!(NotificationRouting::System.wants_system(true));
        assert!(NotificationRouting::System.wants_system(false));

        // Both: always toast, always system.
        assert!(NotificationRouting::Both.wants_toast(true));
        assert!(NotificationRouting::Both.wants_system(false));

        // SystemWhenUnfocused: toast when focused, system when unfocused.
        assert!(NotificationRouting::SystemWhenUnfocused.wants_toast(true));
        assert!(!NotificationRouting::SystemWhenUnfocused.wants_toast(false));
        assert!(!NotificationRouting::SystemWhenUnfocused.wants_system(true));
        assert!(NotificationRouting::SystemWhenUnfocused.wants_system(false));
    }

    #[test]
    fn tab_title_defaults_to_prefix_with_colon_space_separator() {
        let cfg = TabTitleConfig::default();
        assert_eq!(cfg.policy, TabTitlePolicy::Prefix);
        assert_eq!(cfg.separator, ": ");
    }

    #[test]
    fn tab_title_round_trips_through_toml() {
        for policy in [
            TabTitlePolicy::Prefix,
            TabTitlePolicy::Suffix,
            TabTitlePolicy::CustomWins,
            TabTitlePolicy::OscWins,
        ] {
            let mut cfg = Config::default();
            cfg.tab_title.policy = policy;
            cfg.tab_title.separator = String::from(" | ");

            let toml = toml::to_string_pretty(&cfg).expect("serialise config");
            let parsed: Config = toml::from_str(&toml).expect("re-parse");

            assert_eq!(parsed.tab_title.policy, policy);
            assert_eq!(parsed.tab_title.separator, " | ");
        }
    }

    #[test]
    fn tab_title_policy_serializes_as_snake_case() {
        #[derive(Serialize)]
        struct PolicyToml {
            policy: TabTitlePolicy,
        }
        let cases = [
            (TabTitlePolicy::Prefix, "policy = \"prefix\""),
            (TabTitlePolicy::Suffix, "policy = \"suffix\""),
            (TabTitlePolicy::CustomWins, "policy = \"custom_wins\""),
            (TabTitlePolicy::OscWins, "policy = \"osc_wins\""),
        ];
        for (policy, expected) in cases {
            let toml = toml::to_string(&PolicyToml { policy }).expect("serialise");
            assert!(toml.contains(expected), "got: {toml}");
        }
    }

    #[test]
    fn gutter_position_defaults_to_left() {
        assert_eq!(CommandBlocksConfig::default().gutter, GutterPosition::Left);
    }

    #[test]
    fn gutter_position_serializes_as_kebab_case() {
        // "left"/"off" lowercase in TOML, per the documented config key.
        let toml = toml::to_string(&GutterToml {
            gutter: GutterPosition::Left,
        })
        .expect("serialise");
        assert!(toml.contains("gutter = \"left\""), "got: {toml}");
        let toml_off = toml::to_string(&GutterToml {
            gutter: GutterPosition::Off,
        })
        .expect("serialise");
        assert!(toml_off.contains("gutter = \"off\""), "got: {toml_off}");
    }

    #[test]
    fn gutter_position_width_px_matches_constant() {
        assert!(
            (GutterPosition::Left.width_px() - COMMAND_BLOCK_GUTTER_WIDTH_PX).abs() < f32::EPSILON
        );
        assert!(GutterPosition::Off.width_px().abs() < f32::EPSILON);
    }

    #[test]
    fn gutter_position_total_inset_includes_padding() {
        // The cell grid is shifted by strip width + padding; the painted
        // strip is just the strip width.
        let expected = COMMAND_BLOCK_GUTTER_WIDTH_PX + COMMAND_BLOCK_GUTTER_PADDING_PX;
        assert!((GutterPosition::Left.total_inset_px() - expected).abs() < f32::EPSILON);
        assert!(
            GutterPosition::Left.total_inset_px() > GutterPosition::Left.width_px(),
            "total inset must exceed the painted strip width (padding gap)"
        );
        assert!(GutterPosition::Off.total_inset_px().abs() < f32::EPSILON);
    }

    #[test]
    fn config_roundtrip_preserves_ligatures() {
        let mut cfg = Config::default();
        cfg.font.ligatures = false;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize to TOML");
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert!(!deserialized.font.ligatures);
    }

    #[test]
    fn validate_rejects_unknown_dark_theme_slug() {
        let mut cfg = Config::default();
        cfg.theme.dark_name = "nonexistent-theme".to_string();
        let err = cfg.validate().unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("nonexistent-theme"),
            "error should mention the bad slug: {msg}"
        );
    }

    #[test]
    fn validate_rejects_unknown_light_theme_slug() {
        let mut cfg = Config::default();
        cfg.theme.light_name = "nonexistent-theme".to_string();
        let err = cfg.validate().unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("nonexistent-theme"),
            "error should mention the bad slug: {msg}"
        );
    }

    #[test]
    fn validate_accepts_all_builtin_themes() {
        for theme in themes::all_themes() {
            let mut cfg = Config::default();
            cfg.theme.dark_name = theme.slug.to_string();
            cfg.validate().unwrap_or_else(|e| {
                panic!("theme '{}' should be valid as dark_name: {e}", theme.slug)
            });
        }
        for theme in themes::all_themes() {
            let mut cfg = Config::default();
            cfg.theme.light_name = theme.slug.to_string();
            cfg.validate().unwrap_or_else(|e| {
                panic!("theme '{}' should be valid as light_name: {e}", theme.slug)
            });
        }
    }

    // -----------------------------------------------------------------
    //  managed_by
    // -----------------------------------------------------------------

    #[test]
    fn default_config_managed_by_is_none() {
        let cfg = Config::default();
        assert!(cfg.managed_by.is_none());
        assert!(!cfg.is_managed());
    }

    #[test]
    fn managed_by_deserializes_from_toml() {
        let toml_str = r#"
version = 1
managed_by = "home-manager"
"#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        assert_eq!(partial.managed_by.as_deref(), Some("home-manager"));
    }

    #[test]
    fn managed_by_absent_in_toml_defaults_to_none() {
        let toml_str = "version = 1\n";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        assert!(partial.managed_by.is_none());
    }

    #[test]
    fn managed_by_applied_via_partial() {
        let mut cfg = Config::default();
        assert!(!cfg.is_managed());

        let toml_str = r#"managed_by = "nix""#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(cfg.is_managed());
        assert_eq!(cfg.managed_by.as_deref(), Some("nix"));
    }

    #[test]
    fn managed_by_not_serialized_when_none() {
        let cfg = Config::default();
        let toml_str = toml::to_string_pretty(&cfg).expect("should serialize");
        assert!(
            !toml_str.contains("managed_by"),
            "managed_by should be omitted when None: {toml_str}"
        );
    }

    #[test]
    fn managed_by_round_trips_when_set() {
        let cfg = Config {
            managed_by: Some("home-manager".to_string()),
            ..Config::default()
        };

        let toml_str = toml::to_string_pretty(&cfg).expect("should serialize");
        assert!(toml_str.contains("managed_by"));

        let deserialized: Config = toml::from_str(&toml_str).expect("should deserialize");
        assert_eq!(deserialized.managed_by.as_deref(), Some("home-manager"));
    }

    // -----------------------------------------------------------------
    //  config_is_writable
    // -----------------------------------------------------------------

    #[test]
    fn config_is_writable_for_nonexistent_file_in_writable_dir() {
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("nonexistent.toml");
        assert!(config_is_writable(Some(&path)));
    }

    #[test]
    fn config_is_writable_for_existing_writable_file() {
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("writable.toml");
        std::fs::write(&path, "version = 1\n").expect("write");
        assert!(config_is_writable(Some(&path)));
    }

    #[cfg(unix)]
    #[test]
    fn config_is_not_writable_for_readonly_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("readonly.toml");
        std::fs::write(&path, "version = 1\n").expect("write");

        // Make the file read-only.
        let perms = std::fs::Permissions::from_mode(0o444);
        std::fs::set_permissions(&path, perms).expect("set permissions");

        assert!(!config_is_writable(Some(&path)));
    }

    // -----------------------------------------------------------------
    //  background_opacity
    // -----------------------------------------------------------------

    #[test]
    fn default_config_has_opacity_one() {
        let cfg = Config::default();
        assert!(
            (cfg.ui.background_opacity - 1.0).abs() < f32::EPSILON,
            "default background_opacity should be 1.0"
        );
    }

    #[test]
    fn validate_accepts_opacity_zero() {
        let mut cfg = Config::default();
        cfg.ui.background_opacity = 0.0;
        cfg.validate().expect("opacity 0.0 should be valid");
    }

    #[test]
    fn validate_accepts_opacity_half() {
        let mut cfg = Config::default();
        cfg.ui.background_opacity = 0.5;
        cfg.validate().expect("opacity 0.5 should be valid");
    }

    #[test]
    fn validate_accepts_opacity_one() {
        let mut cfg = Config::default();
        cfg.ui.background_opacity = 1.0;
        cfg.validate().expect("opacity 1.0 should be valid");
    }

    #[test]
    fn validate_rejects_opacity_negative() {
        let mut cfg = Config::default();
        cfg.ui.background_opacity = -0.1;
        let err = cfg.validate().unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("background_opacity"),
            "error should mention background_opacity: {msg}"
        );
    }

    #[test]
    fn validate_rejects_opacity_above_one() {
        let mut cfg = Config::default();
        cfg.ui.background_opacity = 1.1;
        let err = cfg.validate().unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("background_opacity"),
            "error should mention background_opacity: {msg}"
        );
    }

    #[test]
    fn validate_rejects_opacity_two() {
        let mut cfg = Config::default();
        cfg.ui.background_opacity = 2.0;
        let err = cfg.validate().unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("background_opacity"),
            "error should mention background_opacity: {msg}"
        );
    }

    #[test]
    fn opacity_roundtrip_preserves_value() {
        let mut cfg = Config::default();
        cfg.ui.background_opacity = 0.7;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert!(
            (deserialized.ui.background_opacity - 0.7).abs() < f32::EPSILON,
            "background_opacity should round-trip: got {}",
            deserialized.ui.background_opacity
        );
    }

    #[test]
    fn missing_opacity_in_toml_defaults_to_one() {
        // Backward compatibility: old config files without background_opacity
        // should default to 1.0 (fully opaque).
        let toml_str = r"
[ui]
hide_menu_bar = false
";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let ui = partial.ui.expect("ui section should be present");
        assert!(
            (ui.background_opacity - 1.0).abs() < f32::EPSILON,
            "missing background_opacity should default to 1.0"
        );
    }

    // -----------------------------------------------------------------
    //  transparent_background_colors
    // -----------------------------------------------------------------

    #[test]
    fn transparent_background_colors_default_to_none() {
        assert_eq!(
            Config::default().ui.transparent_background_colors,
            Vec::<String>::new()
        );
    }

    #[test]
    fn transparent_background_colors_round_trip_exactly() {
        let mut cfg = Config::default();
        cfg.ui.transparent_background_colors = vec![
            "red@0.5".to_owned(),
            "#00ff00@0.3".to_owned(),
            "blue".to_owned(),
        ];

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        let loaded: Config = toml::from_str(&toml_str).expect("serialized TOML should parse");
        assert_eq!(
            loaded.ui.transparent_background_colors,
            cfg.ui.transparent_background_colors
        );

        // Written again, the text is identical: nothing was normalised away.
        let rewritten = toml::to_string_pretty(&loaded).expect("Config should serialize");
        assert_eq!(rewritten, toml_str);
    }

    #[test]
    fn a_partial_with_only_transparent_background_colors_applies_it() {
        let toml_str = r##"
[ui]
transparent_background_colors = ["red@0.5", "#00ff00@0.3"]
"##;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let mut cfg = Config::default();
        cfg.apply_partial(partial);
        assert_eq!(
            cfg.ui.transparent_background_colors,
            vec!["red@0.5".to_owned(), "#00ff00@0.3".to_owned()]
        );
        // The other `[ui]` keys keep their defaults.
        assert!((cfg.ui.background_opacity - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn an_invalid_transparent_colour_is_reported_and_skipped_without_failing_the_load() {
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[font]\nsize = 18.0\n\n[ui]\nbackground_opacity = 0.6\n\
             transparent_background_colors = [\"red@0.5\", \"notacolour@0.2\", \"blue\"]\n",
        )
        .expect("write config");

        let (cfg, warnings) = load_config_layers(&[path]).expect("the config still loads");

        assert!((cfg.font.size - 18.0).abs() < f32::EPSILON);
        assert!((cfg.ui.background_opacity - 0.6).abs() < f32::EPSILON);
        // The raw list is kept as written; the bad entry is skipped on resolution.
        assert_eq!(cfg.ui.transparent_background_colors.len(), 3);
        let resolved = resolve_transparent_background_colors(&cfg.ui.transparent_background_colors);
        assert_eq!(resolved.colors.iter().count(), 2);
        assert_eq!(warnings.len(), 1, "one warning expected: {warnings:?}");
        assert!(
            warnings[0].contains("transparent_background_colors")
                && warnings[0].contains("notacolour@0.2"),
            "the warning names the key and the entry: {warnings:?}"
        );
    }

    #[test]
    fn extra_transparent_colours_are_reported_when_loading() {
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[ui]\ntransparent_background_colors = [\"#000001\", \"#000002\", \"#000003\", \
             \"#000004\", \"#000005\", \"#000006\", \"#000007\", \"#000008\"]\n",
        )
        .expect("write config");

        let (_cfg, warnings) = load_config_layers(&[path]).expect("the config still loads");

        assert_eq!(warnings.len(), 1, "one warning expected: {warnings:?}");
        assert!(warnings[0].contains("at most 7"), "{warnings:?}");
    }

    #[test]
    fn valid_transparent_colours_load_without_warnings() {
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[ui]\ntransparent_background_colors = [\"red@0.5\", \"#00ff00\"]\n",
        )
        .expect("write config");

        let (_cfg, warnings) = load_config_layers(&[path]).expect("the config loads");

        assert!(warnings.is_empty(), "{warnings:?}");
    }

    // -----------------------------------------------------------------
    //  keybindings
    // -----------------------------------------------------------------

    fn one(combo: &str) -> ShortcutSetting {
        ShortcutSetting::One(combo.to_string())
    }

    #[test]
    fn default_config_keybindings_is_empty() {
        let cfg = Config::default();
        assert!(cfg.keybindings.is_empty());
    }

    #[test]
    fn keybindings_deserialize_from_toml() {
        let toml_str = r#"
[keybindings]
copy = "Ctrl+C"
paste = "Ctrl+V"
"#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let kb = partial
            .keybindings
            .expect("keybindings section should be present");
        assert_eq!(kb.overrides.get("copy").unwrap(), &one("Ctrl+C"));
        assert_eq!(kb.overrides.get("paste").unwrap(), &one("Ctrl+V"));
    }

    #[test]
    fn keybindings_absent_in_toml_defaults_to_empty() {
        let toml_str = "version = 1\n";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        // When the section is absent, serde default gives us None.
        assert!(
            partial.keybindings.is_none()
                || partial
                    .keybindings
                    .as_ref()
                    .is_some_and(KeybindingsConfig::is_empty),
            "absent keybindings section should be None or empty"
        );
    }

    #[test]
    fn keybindings_applied_via_partial() {
        let mut cfg = Config::default();
        assert!(cfg.keybindings.is_empty());

        let toml_str = r#"
[keybindings]
copy = "Ctrl+C"
"#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML");
        cfg.apply_partial(partial);
        assert_eq!(
            cfg.keybindings.overrides.get("copy").unwrap(),
            &one("Ctrl+C")
        );
    }

    #[test]
    fn keybindings_partial_merge_is_additive() {
        let mut cfg = Config::default();

        let toml1 = r#"
[keybindings]
copy = "Ctrl+C"
"#;
        let partial1: ConfigPartial = toml::from_str(toml1).expect("valid TOML");
        cfg.apply_partial(partial1);

        let toml2 = r#"
[keybindings]
paste = "Ctrl+V"
"#;
        let partial2: ConfigPartial = toml::from_str(toml2).expect("valid TOML");
        cfg.apply_partial(partial2);

        assert_eq!(cfg.keybindings.overrides.len(), 2);
        assert_eq!(
            cfg.keybindings.overrides.get("copy").unwrap(),
            &one("Ctrl+C")
        );
        assert_eq!(
            cfg.keybindings.overrides.get("paste").unwrap(),
            &one("Ctrl+V")
        );
    }

    #[test]
    fn keybindings_partial_merge_overwrites() {
        let mut cfg = Config::default();

        let toml1 = r#"
[keybindings]
copy = "Ctrl+C"
"#;
        let partial1: ConfigPartial = toml::from_str(toml1).expect("valid TOML");
        cfg.apply_partial(partial1);

        let toml2 = r#"
[keybindings]
copy = "Ctrl+Shift+C"
"#;
        let partial2: ConfigPartial = toml::from_str(toml2).expect("valid TOML");
        cfg.apply_partial(partial2);

        assert_eq!(
            cfg.keybindings.overrides.get("copy").unwrap(),
            &one("Ctrl+Shift+C")
        );
    }

    #[test]
    fn keybindings_not_serialized_when_empty() {
        let cfg = Config::default();
        let toml_str = toml::to_string_pretty(&cfg).expect("should serialize");
        assert!(
            !toml_str.contains("keybindings"),
            "keybindings should be omitted when empty: {toml_str}"
        );
    }

    #[test]
    fn keybindings_roundtrip_when_set() {
        let mut cfg = Config::default();
        cfg.keybindings
            .overrides
            .insert("copy".to_string(), one("Ctrl+C"));
        cfg.keybindings
            .overrides
            .insert("new_tab".to_string(), one("none"));

        let toml_str = toml::to_string_pretty(&cfg).expect("should serialize");
        assert!(
            toml_str.contains("keybindings"),
            "keybindings should appear when non-empty"
        );

        let deserialized: Config = toml::from_str(&toml_str).expect("should deserialize");
        assert_eq!(
            deserialized.keybindings.overrides.get("copy").unwrap(),
            &one("Ctrl+C")
        );
        assert_eq!(
            deserialized.keybindings.overrides.get("new_tab").unwrap(),
            &one("none")
        );
    }

    #[test]
    fn validate_accepts_valid_keybinding_overrides() {
        let mut cfg = Config::default();
        cfg.keybindings
            .overrides
            .insert("copy".to_string(), one("Ctrl+C"));
        cfg.keybindings
            .overrides
            .insert("paste".to_string(), one("none"));
        cfg.keybindings
            .overrides
            .insert("new_tab".to_string(), one(""));
        cfg.validate().expect("valid overrides should pass");
    }

    #[test]
    fn validate_rejects_unknown_action_name() {
        let mut cfg = Config::default();
        cfg.keybindings
            .overrides
            .insert("launch_rockets".to_string(), one("Ctrl+R"));
        let err = cfg.validate().unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("launch_rockets"),
            "error should mention the bad action: {msg}"
        );
    }

    #[test]
    fn validate_rejects_invalid_combo_string() {
        let mut cfg = Config::default();
        cfg.keybindings
            .overrides
            .insert("copy".to_string(), one("Super+C"));
        let err = cfg.validate().unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("Super"),
            "error should mention the bad modifier: {msg}"
        );
    }

    #[test]
    fn build_binding_map_default_when_no_overrides() {
        use crate::keybindings::{BindingKey, BindingModifiers, KeyAction, KeyCombo};

        let cfg = Config::default();
        let map = cfg.build_binding_map().expect("should build default map");

        // Verify a default binding is present.
        let combo = KeyCombo::new(BindingKey::C, BindingModifiers::CTRL_SHIFT);
        assert_eq!(map.lookup(&combo), Some(KeyAction::Copy));
    }

    #[test]
    fn build_binding_map_with_override() {
        use crate::keybindings::{BindingKey, BindingModifiers, KeyAction, KeyCombo};

        let mut cfg = Config::default();
        cfg.keybindings
            .overrides
            .insert("copy".to_string(), one("Ctrl+C"));
        let map = cfg
            .build_binding_map()
            .expect("should build map with override");

        // The override Ctrl+C should now trigger Copy.
        let new_combo = KeyCombo::new(BindingKey::C, BindingModifiers::CTRL);
        assert_eq!(map.lookup(&new_combo), Some(KeyAction::Copy));
        // And the default no longer does.
        let default = KeyCombo::new(BindingKey::C, BindingModifiers::CTRL_SHIFT);
        assert_eq!(map.lookup(&default), None);
    }

    #[test]
    fn the_order_of_two_contending_lines_does_not_matter() {
        use crate::keybindings::{KeyAction, KeyCombo};

        let lines = [
            r#"new_tab = "Ctrl+Alt+F12""#,
            r#"close_tab = "Ctrl+Alt+F12""#,
        ];
        let contended: KeyCombo = "Ctrl+Alt+F12".parse().unwrap();
        // Every load reads a new `HashMap`, with its own iteration order.
        for _ in 0..64 {
            for [first, second] in [[lines[0], lines[1]], [lines[1], lines[0]]] {
                let text = format!("[keybindings]\n{first}\n{second}\n");
                let map = Config::from_toml_str(&text)
                    .unwrap()
                    .build_binding_map()
                    .unwrap();
                assert_eq!(map.lookup(&contended), Some(KeyAction::CloseTab));
                assert_eq!(map.all_combos_for(KeyAction::NewTab), []);
            }
        }
    }

    #[test]
    fn a_later_layer_replaces_an_entry_of_another_spelling() {
        let mut cfg = Config::default();
        for toml_str in [
            "[keybindings]\nCOPY = \"Ctrl+Alt+F10\"\ncopy = \"Ctrl+Alt+F11\"\n",
            "[keybindings]\nCopy = \"Ctrl+Alt+F12\"\n",
        ] {
            let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML");
            cfg.apply_partial(partial);
        }
        assert_eq!(
            cfg.keybindings.overrides,
            std::collections::HashMap::from([("Copy".to_string(), one("Ctrl+Alt+F12"))])
        );
    }

    #[test]
    fn a_layer_keeps_both_its_spellings_and_an_unknown_name() {
        let mut cfg = Config::default();
        for toml_str in [
            "[keybindings]\nlaunch_rockets = \"Ctrl+R\"\n",
            "[keybindings]\nCopy = \"Ctrl+Alt+F11\"\ncopy = \"Ctrl+Alt+F12\"\n",
        ] {
            let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML");
            cfg.apply_partial(partial);
        }
        assert_eq!(cfg.keybindings.overrides.len(), 3);
    }

    fn keybindings_of(entries: &[(&str, &str)]) -> KeybindingsConfig {
        KeybindingsConfig {
            overrides: entries
                .iter()
                .map(|(name, combo)| ((*name).to_string(), one(combo)))
                .collect(),
        }
    }

    #[test]
    fn assigning_a_combo_unbinds_every_action_that_lists_it() {
        use crate::keybindings::{KeyAction, KeyCombo};

        let mut keybindings = keybindings_of(&[
            ("New_Tab", "control+alt+f12"),
            ("close_tab", "Ctrl+Alt+F12"),
            ("copy", "Ctrl+Alt+F11"),
        ]);
        let combo: KeyCombo = "Ctrl+Alt+F12".parse().unwrap();
        assert_eq!(
            keybindings.holders(KeyAction::Paste, combo),
            [KeyAction::CloseTab, KeyAction::NewTab]
        );
        keybindings.assign(KeyAction::Paste, combo);
        assert_eq!(
            keybindings.overrides,
            keybindings_of(&[
                ("close_tab", "none"),
                ("copy", "Ctrl+Alt+F11"),
                ("new_tab", "none"),
                ("paste", "Ctrl+Alt+F12"),
            ])
            .overrides
        );
    }

    #[test]
    fn assigning_the_default_of_an_unlisted_action_writes_it_out_as_unbound() {
        use crate::keybindings::{KeyAction, KeyCombo};

        let mut keybindings = KeybindingsConfig::default();
        let combo: KeyCombo = "Ctrl+Shift+T".parse().unwrap();
        keybindings.assign(KeyAction::Paste, combo);
        assert_eq!(
            keybindings.overrides,
            keybindings_of(&[("new_tab", "none"), ("paste", "Ctrl+Shift+T")]).overrides
        );
    }

    #[test]
    fn a_default_that_a_listed_action_has_is_not_held_by_its_unlisted_owner() {
        use crate::keybindings::{KeyAction, KeyCombo};

        let keybindings = keybindings_of(&[("copy", "Ctrl+Shift+T")]);
        let combo: KeyCombo = "Ctrl+Shift+T".parse().unwrap();
        assert_eq!(
            keybindings.holders(KeyAction::Paste, combo),
            [KeyAction::Copy]
        );
        assert_eq!(keybindings.holders(KeyAction::Copy, combo), []);
    }

    #[test]
    fn assigning_one_zoom_in_default_leaves_it_the_other() {
        use crate::keybindings::{KeyAction, KeyCombo};

        let mut cfg = Config::default();
        let combo: KeyCombo = "Ctrl+Plus".parse().unwrap();
        cfg.keybindings.assign(KeyAction::Copy, combo);
        assert_eq!(cfg.keybindings.overrides["zoom_in"], one("Ctrl+Equals"));

        let map = cfg.build_binding_map().unwrap();
        assert_eq!(map.all_combos_for(KeyAction::Copy), [combo]);
        assert_eq!(
            map.all_combos_for(KeyAction::ZoomIn),
            ["Ctrl+Equals".parse().unwrap()]
        );
    }

    fn several(combos: &[&str]) -> ShortcutSetting {
        ShortcutSetting::Several(combos.iter().map(|c| (*c).to_string()).collect())
    }

    #[test]
    fn what_the_recorded_action_had_does_not_count_against_a_holder() {
        let mut cfg =
            Config::from_toml_str("[keybindings]\ncopy = \"Ctrl+Equals\"\n").expect("loads");
        let plus: KeyCombo = "Ctrl+Plus".parse().expect("combo");
        cfg.keybindings.assign(KeyAction::Copy, plus);
        assert_eq!(
            cfg.keybindings.overrides.get("zoom_in"),
            Some(&ShortcutSetting::One("Ctrl+Equals".to_owned()))
        );
        let map = cfg.build_binding_map().expect("binding map");
        assert_eq!(map.all_combos_for(KeyAction::Copy), vec![plus]);
        assert_eq!(map.all_combos_for(KeyAction::ZoomIn).len(), 1);
    }

    /// Assigning changes nothing but the recorded action's entry and who else
    /// has the recorded combo.
    #[test]
    fn assigning_leaves_every_other_combo_where_replacing_the_entry_would() {
        const CONFIGS: [&str; 6] = [
            "",
            "copy = \"Ctrl+Equals\"",
            "Copy = \"Ctrl+Plus\"\nnew_tab = [\"Ctrl+Equals\", \"Ctrl+Alt+F12\"]",
            "zoom_in = \"Ctrl+Alt+F12\"\npaste = \"Ctrl+Plus\"",
            "close_tab = [\"Ctrl+Alt+F12\", \"Ctrl+Shift+T\"]\npaste = \"Ctrl+Alt+F12\"",
            "new_tab = \"none\"\ncopy = [\"Ctrl+Shift+T\", \"Ctrl+Equals\"]",
        ];
        const ACTIONS: [KeyAction; 5] = [
            KeyAction::Copy,
            KeyAction::Paste,
            KeyAction::NewTab,
            KeyAction::CloseTab,
            KeyAction::ZoomIn,
        ];
        let combos: Vec<KeyCombo> = [
            "Ctrl+Equals",
            "Ctrl+Plus",
            "Ctrl+Shift+C",
            "Ctrl+Shift+T",
            "Ctrl+Alt+F12",
        ]
        .iter()
        .map(|combo| combo.parse().expect("combo"))
        .collect();
        let defaults = BindingMap::default();
        let universe: Vec<KeyCombo> = KeyAction::ALL
            .iter()
            .flat_map(|action| defaults.all_combos_for(*action))
            .chain(combos.iter().copied())
            .collect();

        for entries in CONFIGS {
            let text = format!("[keybindings]\n{entries}\n");
            let start = Config::from_toml_str(&text).expect("loads");
            for action in ACTIONS {
                for &combo in &combos {
                    let mut assigned = start.clone();
                    assigned.keybindings.assign(action, combo);

                    let mut replaced = start.clone();
                    let others = listed_overrides(&start.keybindings.overrides).expect("parses");
                    for (other, mut asked) in others.into_values() {
                        if other != action && asked.contains(&combo) {
                            asked.retain(|kept| *kept != combo);
                            replaced.keybindings.set(other, &asked);
                        }
                    }
                    replaced.keybindings.set(action, &[combo]);

                    let assigned = assigned.build_binding_map().expect("binding map");
                    let replaced = replaced.build_binding_map().expect("binding map");
                    let case = format!("{entries:?}: {combo} to {}", action.name());
                    assert_eq!(assigned.lookup(&combo), Some(action), "{case}");
                    for other in universe.iter().filter(|other| **other != combo) {
                        assert_eq!(
                            assigned.lookup(other),
                            replaced.lookup(other),
                            "{case}: {other}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn assigning_a_combo_takes_only_it_from_a_list() {
        use crate::keybindings::{KeyAction, KeyCombo};

        let mut keybindings = KeybindingsConfig::default();
        keybindings.overrides.insert(
            "copy".to_string(),
            several(&["Ctrl+Alt+F12", "Ctrl+Alt+F11", "Ctrl+Alt+F10"]),
        );
        keybindings.overrides.insert(
            "close_tab".to_string(),
            several(&["Ctrl+Alt+F12", "Ctrl+Alt+F9"]),
        );
        keybindings.overrides.insert(
            "paste".to_string(),
            several(&["Ctrl+Alt+F8", "Ctrl+Alt+F7"]),
        );
        let combo: KeyCombo = "Ctrl+Alt+F12".parse().unwrap();

        keybindings.assign(KeyAction::Paste, combo);

        assert_eq!(
            keybindings.overrides["copy"],
            several(&["Ctrl+Alt+F11", "Ctrl+Alt+F10"])
        );
        assert_eq!(keybindings.overrides["close_tab"], one("Ctrl+Alt+F9"));
        assert_eq!(keybindings.overrides["paste"], one("Ctrl+Alt+F12"));
    }

    #[test]
    fn assigning_a_zoom_in_default_does_not_claim_the_other_from_its_taker() {
        use crate::keybindings::{KeyAction, KeyCombo};

        // `zoom_reset` sorts after `zoom_in`, so a `zoom_in` entry naming the
        // combo would win it.
        let mut cfg = Config::default();
        cfg.keybindings
            .overrides
            .insert("zoom_reset".to_string(), one("Ctrl+Equals"));
        let plus: KeyCombo = "Ctrl+Plus".parse().unwrap();
        cfg.keybindings.assign(KeyAction::Copy, plus);

        let map = cfg.build_binding_map().unwrap();
        assert_eq!(
            map.lookup(&"Ctrl+Equals".parse().unwrap()),
            Some(KeyAction::ZoomReset)
        );
        assert_eq!(cfg.keybindings.overrides["zoom_in"], one("none"));
    }

    #[test]
    fn a_later_layer_replaces_a_list_whole() {
        let mut cfg = Config::default();
        for toml_str in [
            "[keybindings]\ncopy = [\"Ctrl+Alt+F10\", \"Ctrl+Alt+F11\"]\n",
            "[keybindings]\ncopy = [\"Ctrl+Alt+F12\"]\n",
        ] {
            let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML");
            cfg.apply_partial(partial);
        }
        assert_eq!(
            cfg.keybindings.overrides["copy"],
            several(&["Ctrl+Alt+F12"])
        );
    }

    #[test]
    fn a_string_and_a_list_are_saved_and_loaded_as_written() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.keybindings
            .overrides
            .insert("new_tab".to_string(), one("Ctrl+Alt+F12"));
        cfg.keybindings.overrides.insert(
            "copy".to_string(),
            several(&["Ctrl+Shift+C", "Ctrl+Insert"]),
        );

        save_config(&cfg, Some(&path)).expect("saves");

        let written = std::fs::read_to_string(&path).expect("reads");
        assert!(written.contains("new_tab = \"Ctrl+Alt+F12\""), "{written}");
        let loaded = load_config(Some(&path)).expect("loads");
        assert_eq!(loaded.keybindings.overrides, cfg.keybindings.overrides);
    }

    #[test]
    fn which_bad_keybinding_is_reported_does_not_vary() {
        let text = "[keybindings]\npaste = \"Ctrl+?\"\ncopy = [\"Ctrl+!\"]\n\
                    new_tab = \"Hyper+T\"\nzoom_in = \"Ctrl+?\"\nclose_tab = \"Ctrl+?\"\n";
        // Every load reads a new `HashMap`, with its own iteration order.
        for _ in 0..64 {
            let shown = Config::from_toml_str(text).expect_err(text).to_string();
            assert!(shown.contains("keybindings.close_tab:"), "{shown}");
        }
    }

    #[test]
    fn setting_a_shortcut_removes_every_other_spelling_of_the_action() {
        use crate::keybindings::{KeyAction, KeyCombo};

        let mut keybindings = KeybindingsConfig::default();
        for name in ["Copy", "COPY", "paste"] {
            keybindings
                .overrides
                .insert(name.to_string(), one("Ctrl+Alt+F11"));
        }
        let combo: KeyCombo = "Ctrl+Alt+F12".parse().unwrap();

        keybindings.set(KeyAction::Copy, &[combo]);
        assert_eq!(keybindings.overrides.len(), 2);
        assert_eq!(keybindings.overrides["copy"], one("Ctrl+Alt+F12"));
        assert_eq!(keybindings.overrides["paste"], one("Ctrl+Alt+F11"));

        keybindings.set(KeyAction::Copy, &[]);
        assert_eq!(keybindings.overrides["copy"], one("none"));
    }

    #[test]
    fn build_binding_map_with_none_unbinds() {
        use crate::keybindings::KeyAction;

        let mut cfg = Config::default();
        cfg.keybindings
            .overrides
            .insert("copy".to_string(), one("none"));
        let map = cfg.build_binding_map().expect("should build map");

        // Copy should have no bindings.
        assert_eq!(map.all_combos_for(KeyAction::Copy), []);
    }

    // -----------------------------------------------------------------
    //  tabs config
    // -----------------------------------------------------------------

    #[test]
    fn default_tabs_config() {
        let cfg = Config::default();
        assert!(!cfg.tabs.show_single_tab);
        assert_eq!(cfg.tabs.position, TabBarPosition::Top);
        assert!(
            cfg.tabs.focus_follows_mouse,
            "focus_follows_mouse should default to true"
        );
        assert_eq!(cfg.tabs.pane_title_bar, PaneTitleBar::Split);
    }

    #[test]
    fn pane_title_bar_values_parse_and_serialize_as_documented() {
        for (value, expected) in [
            ("never", PaneTitleBar::Never),
            ("split", PaneTitleBar::Split),
        ] {
            let line = format!("pane_title_bar = \"{value}\"");
            let cfg = Config::from_toml_str(&format!("[tabs]\n{line}\n"))
                .expect("a documented value should load");
            assert_eq!(cfg.tabs.pane_title_bar, expected, "{value}");

            let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
            assert!(toml_str.contains(&line), "{toml_str}");
        }
    }

    #[test]
    fn pane_title_bar_rejects_unknown_value() {
        let result = Config::from_toml_str("[tabs]\npane_title_bar = \"always\"\n");
        assert!(
            matches!(result, Err(ConfigError::ParseStr { .. })),
            "an unknown pane_title_bar value must be rejected, got {result:?}"
        );
    }

    /// A non-default value is carried from a layer onto the defaults, and
    /// survives being saved and loaded again.
    #[test]
    fn pane_title_bar_survives_the_load_path_and_a_round_trip() {
        let partial: ConfigPartial =
            toml::from_str("[tabs]\npane_title_bar = \"never\"\n").expect("valid TOML");
        let mut cfg = Config::default();
        cfg.apply_partial(partial);
        assert_eq!(cfg.tabs.pane_title_bar, PaneTitleBar::Never);

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        let loaded = Config::from_toml_str(&toml_str).expect("saved TOML should load");
        assert_eq!(loaded.tabs.pane_title_bar, PaneTitleBar::Never);
    }

    #[test]
    fn tabs_config_deserialize_from_toml() {
        let toml_str = r#"
[tabs]
show_single_tab = true
position = "bottom"
"#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let tabs = partial.tabs.expect("tabs section should be present");
        assert!(tabs.show_single_tab);
        assert_eq!(tabs.position, TabBarPosition::Bottom);
    }

    #[test]
    fn tabs_config_missing_defaults_correctly() {
        let toml_str = "version = 1\n";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        // When the section is absent, serde default gives us None.
        assert!(partial.tabs.is_none());
    }

    #[test]
    fn tabs_config_applied_via_partial() {
        let mut cfg = Config::default();
        assert!(!cfg.tabs.show_single_tab);

        let toml_str = r#"
[tabs]
show_single_tab = true
position = "bottom"
"#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(cfg.tabs.show_single_tab);
        assert_eq!(cfg.tabs.position, TabBarPosition::Bottom);
    }

    #[test]
    fn tabs_config_roundtrip() {
        let mut cfg = Config::default();
        cfg.tabs.show_single_tab = true;
        cfg.tabs.position = TabBarPosition::Bottom;
        cfg.tabs.confirm_broadcast = true;
        // Flip away from the `true` default to prove the field round-trips.
        cfg.tabs.focus_follows_mouse = false;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert!(deserialized.tabs.show_single_tab);
        assert_eq!(deserialized.tabs.position, TabBarPosition::Bottom);
        assert!(deserialized.tabs.confirm_broadcast);
        assert!(!deserialized.tabs.focus_follows_mouse);
    }

    #[test]
    fn tabs_config_partial_fields_default_when_missing() {
        // Backward compatibility: old config files without tabs section
        // should default to show_single_tab=false, position=top.
        let toml_str = r"
[tabs]
show_single_tab = true
";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let tabs = partial.tabs.expect("tabs section should be present");
        assert!(tabs.show_single_tab);
        assert_eq!(
            tabs.position,
            TabBarPosition::Top,
            "missing position should default to Top"
        );
    }

    // ── Bell config tests ────────────────────────────────────────────

    #[test]
    fn bell_config_defaults_to_visual() {
        let cfg = BellConfig::default();
        assert_eq!(
            cfg.mode,
            BellMode::Visual,
            "bell mode should default to Visual"
        );
        assert!(
            !cfg.on_command_finished,
            "on_command_finished should default to false"
        );
    }

    #[test]
    fn bell_on_command_finished_round_trip() {
        let mut cfg = Config::default();
        cfg.bell.on_command_finished = true;
        let toml_str = toml::to_string_pretty(&cfg).expect("serialise config");
        let parsed: Config = toml::from_str(&toml_str).expect("re-parse");
        assert!(parsed.bell.on_command_finished);
    }

    #[test]
    fn bell_config_deserialize_none() {
        let toml_str = r#"
[bell]
mode = "none"
"#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let bell = partial.bell.expect("bell section should be present");
        assert_eq!(bell.mode, BellMode::None);
    }

    #[test]
    fn bell_config_apply_partial() {
        let mut cfg = Config::default();
        assert_eq!(cfg.bell.mode, BellMode::Visual);

        let partial: ConfigPartial = toml::from_str(
            r#"
[bell]
mode = "none"
"#,
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert_eq!(cfg.bell.mode, BellMode::None);
    }

    /// Round-trip guard: every top-level `Config` section must survive the
    /// real load path (`toml::to_string_pretty` -> `ConfigPartial` ->
    /// `apply_partial`). This is the regression net for the class of bug
    /// where a section is added to `Config` but not wired into
    /// `ConfigPartial` / `apply_partial`, causing user TOML to be silently
    /// dropped. A non-default value is set in EVERY section;
    /// if any section fails to merge, that section's assertion reverts to the
    /// default and fails here.
    #[test]
    // One comprehensive guard covering every section plus the exhaustive
    // destructure; splitting it would scatter the invariant and weaken it.
    #[allow(clippy::too_many_lines)]
    fn every_config_section_survives_partial_merge() {
        // `version` is the only top-level (non-nested) field mutated, so set
        // it via struct-update syntax to avoid `field_reassign_with_default`;
        // every other mutation targets a nested section field, which the lint
        // does not flag.
        let mut original = Config {
            version: 7,
            ..Config::default()
        };

        // Mutate one distinctive, non-default field per section.
        original.font.size = 18.0;
        original.cursor.blink = !Config::default().cursor.blink;
        original.theme.mode = ThemeMode::Light;
        original.shell.path = Some("/bin/dash".to_owned());
        original.shell.term = Some("xterm-guard".to_owned());
        original.logging.write_to_file = !Config::default().logging.write_to_file;
        original.scrollback.limit = 12_345;
        original.ui.hide_menu_bar = !Config::default().ui.hide_menu_bar;
        original.ui.transparent_background_colors = vec!["red@0.5".to_owned()];
        original.shader.hot_reload = !Config::default().shader.hot_reload;
        original.tabs.show_single_tab = !Config::default().tabs.show_single_tab;
        original.tab_title.policy = TabTitlePolicy::OscWins;
        original.bell.mode = BellMode::None;
        original.security.allow_clipboard_read = !Config::default().security.allow_clipboard_read;
        original.security.allow_clipboard_write = ClipboardWritePolicy::Off;
        original.security.kitty_clipboard_read = KittyClipboardReadPolicy::Off;
        original.security.allow_kitty_file_transfer = KittyFileTransmissionPolicy::Deny;
        original.security.kitty_file_transfer = KittyFileTransferPolicy::Ask;
        original.security.kitty_file_transfer_password =
            FileTransferPassword::new("guard-secret".to_owned());
        original.security.allow_window_ops = !Config::default().security.allow_window_ops;
        original.paste_guard.patterns = !Config::default().paste_guard.patterns;
        original.close_guard.unknown_blocks = !Config::default().close_guard.unknown_blocks;
        original.shell_integration.set_term_program =
            !Config::default().shell_integration.set_term_program;
        original.shell_integration.sudo_preserve_terminfo =
            !Config::default().shell_integration.sudo_preserve_terminfo;
        original.shell_integration.reset_input_modes_on_command_end = !Config::default()
            .shell_integration
            .reset_input_modes_on_command_end;
        original.shell_integration.click_to_move_cursor =
            !Config::default().shell_integration.click_to_move_cursor;
        original.command_blocks.enabled = !Config::default().command_blocks.enabled;
        original.notifications.enabled = !Config::default().notifications.enabled;
        original.notifications.osc99_filters = vec!["title:^build".to_owned()];
        original.notifications.routing_kitty_file_images = FreminalToastRouting::Disabled;
        original.notifications.routing_held_pane_reset = FreminalToastRouting::Disabled;
        original.chrome.profile = crate::gui_theme::StyleProfile::Retro;
        original.progress.enabled = !Config::default().progress.enabled;
        original.keyboard.macos_option_as_alt = MacosOptionAsAlt::Both;
        original.selection.primary_on_select = !Config::default().selection.primary_on_select;
        original.selection.middle_click_paste = !Config::default().selection.middle_click_paste;
        original.selection.word_characters = WordCharacterSet::new(":,→");
        original.selection.word_characters_forward = WordCharacterSet::new("-");
        let preset = Preset {
            dark_theme: Some("dracula".to_owned()),
            light_theme: Some("catppuccin-latte".to_owned()),
            bell: Some(BellMode::Both),
            ligatures: Some(false),
            shell: Some("/bin/zsh".to_owned()),
            command: Some("ssh build-host".to_owned()),
            env: PresetEnv::new(std::collections::BTreeMap::from([(
                "AWS_PROFILE".to_owned(),
                "work".to_owned(),
            )])),
        };
        original
            .presets
            .by_name
            .insert("work".to_owned(), preset.clone());
        let gray = ThemeColor::new(1, 2, 3);
        let custom_theme = CustomTheme {
            foreground: gray,
            background: gray,
            ansi: [gray; 16],
            cursor: Some(gray),
            cursor_text: None,
            selection_bg: None,
            selection_fg: None,
        };
        original
            .custom_themes
            .set("mine".to_owned(), custom_theme.clone());
        original.keybindings.overrides.insert(
            "copy".to_owned(),
            ShortcutSetting::One("Ctrl+Shift+C".to_owned()),
        );
        original.startup.restore_last_session = !Config::default().startup.restore_last_session;
        original.onboarding.first_run_complete = !Config::default().onboarding.first_run_complete;

        // Serialize exactly as `save_config` does, then re-load exactly as
        // `load_config` does (partial deserialize + merge onto defaults).
        let toml = toml::to_string_pretty(&original).expect("serialize Config");
        let partial: ConfigPartial = toml::from_str(&toml).expect("deserialize ConfigPartial");
        let mut loaded = Config::default();
        loaded.apply_partial(partial);

        // Each section's mutated field must have survived the merge.
        assert_eq!(loaded.version, 7, "version section dropped");
        assert!(
            (loaded.font.size - 18.0).abs() < f32::EPSILON,
            "font section dropped"
        );
        assert_eq!(
            loaded.cursor.blink, original.cursor.blink,
            "cursor section dropped"
        );
        assert_eq!(loaded.theme.mode, ThemeMode::Light, "theme section dropped");
        assert_eq!(
            loaded.shell.path.as_deref(),
            Some("/bin/dash"),
            "shell section dropped"
        );
        assert_eq!(
            loaded.shell.term.as_deref(),
            Some("xterm-guard"),
            "shell.term dropped"
        );
        assert_eq!(
            loaded.logging.write_to_file, original.logging.write_to_file,
            "logging section dropped"
        );
        assert_eq!(
            loaded.scrollback.limit, 12_345,
            "scrollback section dropped"
        );
        assert_eq!(
            loaded.ui.hide_menu_bar, original.ui.hide_menu_bar,
            "ui section dropped"
        );
        assert_eq!(
            loaded.ui.transparent_background_colors,
            vec!["red@0.5".to_owned()],
            "ui.transparent_background_colors dropped"
        );
        assert_eq!(
            loaded.shader.hot_reload, original.shader.hot_reload,
            "shader section dropped"
        );
        assert_eq!(
            loaded.tabs.show_single_tab, original.tabs.show_single_tab,
            "tabs section dropped"
        );
        assert_eq!(
            loaded.tab_title.policy,
            TabTitlePolicy::OscWins,
            "tab_title section dropped"
        );
        assert_eq!(loaded.bell.mode, BellMode::None, "bell section dropped");
        assert_eq!(
            loaded.security.allow_clipboard_read, original.security.allow_clipboard_read,
            "security section dropped"
        );
        assert_eq!(
            loaded.security.allow_clipboard_write,
            ClipboardWritePolicy::Off,
            "security.allow_clipboard_write dropped"
        );
        assert_eq!(
            loaded.security.kitty_clipboard_read,
            KittyClipboardReadPolicy::Off,
            "security.kitty_clipboard_read dropped"
        );
        assert_eq!(
            loaded.security.allow_kitty_file_transfer, original.security.allow_kitty_file_transfer,
            "security.allow_kitty_file_transfer dropped"
        );
        assert_eq!(
            loaded.security.kitty_file_transfer,
            KittyFileTransferPolicy::Ask,
            "security.kitty_file_transfer dropped"
        );
        assert_eq!(
            loaded
                .security
                .kitty_file_transfer_password
                .as_ref()
                .map(FileTransferPassword::expose),
            Some("guard-secret"),
            "security.kitty_file_transfer_password dropped"
        );
        assert_eq!(
            loaded.security.allow_window_ops, original.security.allow_window_ops,
            "security.allow_window_ops dropped"
        );
        assert_eq!(
            loaded.paste_guard.patterns, original.paste_guard.patterns,
            "paste_guard section dropped"
        );
        assert_eq!(
            loaded.close_guard.unknown_blocks, original.close_guard.unknown_blocks,
            "close_guard section dropped"
        );
        assert_eq!(
            loaded.shell_integration.set_term_program, original.shell_integration.set_term_program,
            "shell_integration section dropped"
        );
        assert_eq!(
            loaded.shell_integration.sudo_preserve_terminfo,
            original.shell_integration.sudo_preserve_terminfo,
            "shell_integration.sudo_preserve_terminfo dropped"
        );
        assert_eq!(
            loaded.shell_integration.reset_input_modes_on_command_end,
            original.shell_integration.reset_input_modes_on_command_end,
            "shell_integration.reset_input_modes_on_command_end dropped"
        );
        assert_eq!(
            loaded.shell_integration.click_to_move_cursor,
            original.shell_integration.click_to_move_cursor,
            "shell_integration.click_to_move_cursor dropped"
        );
        assert_eq!(
            loaded.command_blocks.enabled, original.command_blocks.enabled,
            "command_blocks section dropped"
        );
        assert_eq!(
            loaded.notifications.enabled, original.notifications.enabled,
            "notifications section dropped"
        );
        assert_eq!(
            loaded.notifications.osc99_filters, original.notifications.osc99_filters,
            "notifications osc99_filters dropped"
        );
        assert_eq!(
            loaded.notifications.routing_kitty_file_images,
            FreminalToastRouting::Disabled,
            "notifications routing_kitty_file_images dropped"
        );
        assert_eq!(
            loaded.notifications.routing_held_pane_reset,
            FreminalToastRouting::Disabled,
            "notifications routing_held_pane_reset dropped"
        );
        assert_eq!(
            loaded.chrome.profile,
            crate::gui_theme::StyleProfile::Retro,
            "chrome section dropped"
        );
        assert_eq!(
            loaded.progress.enabled, original.progress.enabled,
            "progress section dropped"
        );
        assert_eq!(
            loaded.keyboard.macos_option_as_alt,
            MacosOptionAsAlt::Both,
            "keyboard section dropped"
        );
        assert_eq!(
            loaded.selection.primary_on_select, original.selection.primary_on_select,
            "selection section dropped"
        );
        assert_eq!(
            loaded.selection.middle_click_paste, original.selection.middle_click_paste,
            "selection.middle_click_paste dropped"
        );
        assert_eq!(
            loaded.selection.word_characters, original.selection.word_characters,
            "selection.word_characters dropped"
        );
        assert_eq!(
            loaded.selection.word_characters_forward, original.selection.word_characters_forward,
            "selection.word_characters_forward dropped"
        );
        assert_eq!(
            loaded.keybindings.overrides.get("copy"),
            Some(&ShortcutSetting::One("Ctrl+Shift+C".to_owned())),
            "keybindings section dropped"
        );
        assert_eq!(
            loaded.startup.restore_last_session, original.startup.restore_last_session,
            "startup section dropped"
        );
        assert_eq!(
            loaded.onboarding.first_run_complete, original.onboarding.first_run_complete,
            "onboarding section dropped"
        );
        assert_eq!(
            loaded.presets.get("work"),
            Some(&preset),
            "presets section dropped"
        );
        assert_eq!(
            loaded.custom_themes.get("mine"),
            Some(&custom_theme),
            "custom_themes section dropped"
        );

        // Exhaustiveness guard: this destructure has NO `..` rest pattern, so
        // adding a new field to `Config` breaks compilation here until the
        // author adds a mutation + assertion for it above. That converts the
        // "new section silently not wired into ConfigPartial/apply_partial"
        // bug class from a runtime surprise into a
        // compile-time failure. If you are here because of a build error:
        // wire your new field into `ConfigPartial` and `apply_partial`, then
        // add a mutation and an assertion to this test.
        let Config {
            version: _,
            font: _,
            cursor: _,
            theme: _,
            shell: _,
            logging: _,
            scrollback: _,
            ui: _,
            shader: _,
            tabs: _,
            tab_title: _,
            bell: _,
            security: _,
            paste_guard: _,
            close_guard: _,
            shell_integration: _,
            command_blocks: _,
            notifications: _,
            chrome: _,
            progress: _,
            keyboard: _,
            selection: _,
            presets: _,
            custom_themes: _,
            keybindings: _,
            managed_by: _,
            startup: _,
            onboarding: _,
        } = loaded;
    }

    #[test]
    fn close_guard_config_round_trips_through_toml() {
        let mut cfg = CloseGuardConfig::default();
        assert!(cfg.enabled, "default enabled is true");
        assert!(!cfg.unknown_blocks, "default unknown_blocks is false");
        assert!(cfg.guard_app_quit, "default guard_app_quit is true");

        // Flip every field and confirm the round trip preserves them.
        cfg.enabled = false;
        cfg.unknown_blocks = true;
        cfg.guard_app_quit = false;

        let toml = toml::to_string_pretty(&cfg).expect("serialize CloseGuardConfig");
        let parsed: CloseGuardConfig = toml::from_str(&toml).expect("deserialize CloseGuardConfig");
        assert!(!parsed.enabled);
        assert!(parsed.unknown_blocks);
        assert!(!parsed.guard_app_quit);
    }

    #[test]
    fn close_guard_apply_partial_merges_from_toml() {
        // Regression guard: [close_guard] must survive the ConfigPartial merge.
        let mut cfg = Config::default();
        assert!(cfg.close_guard.enabled, "default enabled");
        assert!(!cfg.close_guard.unknown_blocks, "default unknown_blocks");

        let partial: ConfigPartial = toml::from_str(
            r"
[close_guard]
unknown_blocks = true
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(
            cfg.close_guard.unknown_blocks,
            "[close_guard] unknown_blocks must merge through ConfigPartial"
        );
        // Untouched keys keep their defaults.
        assert!(cfg.close_guard.enabled);
        assert!(cfg.close_guard.guard_app_quit);
    }

    #[test]
    fn notifications_apply_partial_enables_from_toml() {
        // Regression: [notifications] (and its sibling sections) must survive
        // the ConfigPartial -> Config merge.  Previously ConfigPartial omitted
        // these fields, so `enabled = true` was silently dropped on load.
        let mut cfg = Config::default();
        assert!(!cfg.notifications.enabled, "default is opt-out");

        let partial: ConfigPartial = toml::from_str(
            r"
[notifications]
enabled = true
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(
            cfg.notifications.enabled,
            "[notifications] enabled must merge through ConfigPartial"
        );
    }

    #[test]
    fn notifications_osc_99_survives_partial_merge() {
        // Regression guard: osc_99 = false must merge through ConfigPartial
        // into Config.notifications.osc_99 without being silently dropped.
        let mut cfg = Config::default();
        assert!(cfg.notifications.osc_99, "default osc_99 is true");

        let partial: ConfigPartial = toml::from_str(
            r"
[notifications]
osc_99 = false
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(
            !cfg.notifications.osc_99,
            "[notifications] osc_99 must merge through ConfigPartial"
        );
        // Untouched fields keep their defaults.
        assert!(!cfg.notifications.enabled);
        assert!(cfg.notifications.osc_9);
        assert!(cfg.notifications.osc_777);
    }

    #[test]
    fn notifications_osc99_filters_survive_partial_merge() {
        // The filters must come through the real load path
        // (ConfigPartial -> apply_partial), not only a direct `Config`
        // deserialise, and must not disturb the section's other defaults.
        let mut cfg = Config::default();
        assert_eq!(cfg.notifications.osc99_filters, Vec::<String>::new());

        let partial: ConfigPartial = toml::from_str(
            r#"
[notifications]
osc99_filters = ["app:^slack$", "all"]
"#,
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);

        assert_eq!(
            cfg.notifications.osc99_filters,
            vec!["app:^slack$".to_owned(), "all".to_owned()],
            "[notifications] osc99_filters must merge through ConfigPartial"
        );
        assert!(cfg.notifications.osc_99);
        assert!(!cfg.notifications.enabled);
    }

    #[test]
    fn sudo_preserve_terminfo_defaults_on_and_merges_through_partial() {
        let mut cfg = Config::default();
        assert!(
            cfg.shell_integration.sudo_preserve_terminfo,
            "sudo_preserve_terminfo is on by default (an opt-out)"
        );
        assert!(
            cfg.shell_integration.set_term_program,
            "the default for set_term_program must be unchanged"
        );

        let partial: ConfigPartial = toml::from_str(
            r"
[shell_integration]
sudo_preserve_terminfo = false
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);

        assert!(!cfg.shell_integration.sudo_preserve_terminfo);
        assert!(
            cfg.shell_integration.set_term_program,
            "an omitted key keeps its default inside a present section"
        );
    }

    #[test]
    fn reset_input_modes_on_command_end_defaults_on() {
        assert!(
            Config::default()
                .shell_integration
                .reset_input_modes_on_command_end,
            "the command-end mode reset is on by default (an opt-out)"
        );
        let from_empty_section: ShellIntegrationConfig =
            toml::from_str("").expect("empty section parses");
        assert!(from_empty_section.reset_input_modes_on_command_end);
    }

    #[test]
    fn reset_input_modes_on_command_end_round_trips_through_toml() {
        let mut cfg = Config::default();
        cfg.shell_integration.reset_input_modes_on_command_end = false;

        let toml = toml::to_string_pretty(&cfg).expect("serialise config");
        assert!(
            toml.contains("reset_input_modes_on_command_end = false"),
            "the key is written under its documented name: {toml}"
        );
        let parsed: Config = toml::from_str(&toml).expect("re-parse");

        assert!(!parsed.shell_integration.reset_input_modes_on_command_end);
    }

    #[test]
    fn reset_input_modes_on_command_end_merges_through_partial() {
        let mut cfg = Config::default();
        let partial: ConfigPartial = toml::from_str(
            r"
[shell_integration]
reset_input_modes_on_command_end = false
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(!cfg.shell_integration.reset_input_modes_on_command_end);
        assert!(
            cfg.shell_integration.set_term_program,
            "an omitted key keeps its default inside a present section"
        );

        // A layer that mentions only another key in the section leaves this
        // one at its default.
        let mut cfg = Config::default();
        let partial: ConfigPartial = toml::from_str(
            r"
[shell_integration]
set_term_program = false
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(!cfg.shell_integration.set_term_program);
        assert!(
            cfg.shell_integration.reset_input_modes_on_command_end,
            "an omitted key keeps its default inside a present section"
        );
    }

    #[test]
    fn click_to_move_cursor_defaults_on_and_merges_through_partial() {
        assert!(
            Config::default().shell_integration.click_to_move_cursor,
            "click-to-move is on by default (an opt-out)"
        );
        let from_empty_section: ShellIntegrationConfig =
            toml::from_str("").expect("empty section parses");
        assert!(from_empty_section.click_to_move_cursor);

        let mut cfg = Config::default();
        let partial: ConfigPartial = toml::from_str(
            r"
[shell_integration]
click_to_move_cursor = false
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(!cfg.shell_integration.click_to_move_cursor);
        assert!(
            cfg.shell_integration.set_term_program,
            "an omitted key keeps its default inside a present section"
        );

        let toml = toml::to_string_pretty(&cfg).expect("serialise config");
        assert!(
            toml.contains("click_to_move_cursor = false"),
            "the key is written under its documented name: {toml}"
        );

        // A layer that mentions only another key leaves this one at its default.
        let mut cfg = Config::default();
        let partial: ConfigPartial = toml::from_str(
            r"
[shell_integration]
set_term_program = false
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(cfg.shell_integration.click_to_move_cursor);
    }

    #[test]
    fn previously_dropped_sections_apply_partial() {
        // Regression for the ConfigPartial omission: tab_title,
        // shell_integration, command_blocks, and notifications must all merge.
        let mut cfg = Config::default();
        // Pick non-default values for each section.
        assert!(cfg.command_blocks.enabled);
        assert!(cfg.shell_integration.set_term_program);

        let partial: ConfigPartial = toml::from_str(
            r#"
[tab_title]
policy = "osc_wins"

[shell_integration]
set_term_program = false

[command_blocks]
enabled = false

[notifications]
enabled = true
osc_9 = false
"#,
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);

        assert_eq!(cfg.tab_title.policy, TabTitlePolicy::OscWins);
        assert!(!cfg.shell_integration.set_term_program);
        assert!(!cfg.command_blocks.enabled);
        assert!(cfg.notifications.enabled);
        assert!(!cfg.notifications.osc_9);
    }

    #[test]
    fn bell_config_roundtrip() {
        let mut cfg = Config::default();
        cfg.bell.mode = BellMode::None;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert_eq!(deserialized.bell.mode, BellMode::None);
    }

    #[test]
    fn bell_config_deserialize_audio() {
        let toml_str = r#"
[bell]
mode = "audio"
"#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let bell = partial.bell.expect("bell section should be present");
        assert_eq!(bell.mode, BellMode::Audio);
    }

    #[test]
    fn bell_config_deserialize_both() {
        let toml_str = r#"
[bell]
mode = "both"
"#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let bell = partial.bell.expect("bell section should be present");
        assert_eq!(bell.mode, BellMode::Both);
    }

    #[test]
    fn bell_config_roundtrip_audio() {
        let mut cfg = Config::default();
        cfg.bell.mode = BellMode::Audio;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert_eq!(deserialized.bell.mode, BellMode::Audio);
    }

    #[test]
    fn bell_config_roundtrip_both() {
        let mut cfg = Config::default();
        cfg.bell.mode = BellMode::Both;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert_eq!(deserialized.bell.mode, BellMode::Both);
    }

    // ── Keyboard config tests ────────────────────────────────────────

    #[test]
    fn keyboard_config_defaults_to_none() {
        assert_eq!(
            KeyboardConfig::default().macos_option_as_alt,
            MacosOptionAsAlt::None
        );
        assert_eq!(
            Config::default().keyboard.macos_option_as_alt,
            MacosOptionAsAlt::None
        );
    }

    #[test]
    fn keyboard_section_absent_gives_none() {
        let cfg = Config::from_toml_str("[font]\nsize = 14.0\n").expect("valid config");
        assert_eq!(cfg.keyboard.macos_option_as_alt, MacosOptionAsAlt::None);
    }

    #[test]
    fn keyboard_section_present_but_empty_gives_none() {
        let cfg = Config::from_toml_str("[keyboard]\n").expect("valid config");
        assert_eq!(cfg.keyboard.macos_option_as_alt, MacosOptionAsAlt::None);
    }

    #[test]
    fn keyboard_macos_option_as_alt_parses_each_value_through_the_load_path() {
        for (text, expected) in [
            ("none", MacosOptionAsAlt::None),
            ("left", MacosOptionAsAlt::Left),
            ("right", MacosOptionAsAlt::Right),
            ("both", MacosOptionAsAlt::Both),
        ] {
            let toml_str = format!("[keyboard]\nmacos_option_as_alt = \"{text}\"\n");
            let cfg = Config::from_toml_str(&toml_str).expect("valid config");
            assert_eq!(
                cfg.keyboard.macos_option_as_alt, expected,
                "value {text:?} parsed to the wrong variant"
            );
        }
    }

    #[test]
    fn keyboard_macos_option_as_alt_serializes_as_snake_case() {
        for (value, text) in [
            (MacosOptionAsAlt::None, "none"),
            (MacosOptionAsAlt::Left, "left"),
            (MacosOptionAsAlt::Right, "right"),
            (MacosOptionAsAlt::Both, "both"),
        ] {
            let mut cfg = Config::default();
            cfg.keyboard.macos_option_as_alt = value;
            let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
            assert!(
                toml_str.contains(&format!("macos_option_as_alt = \"{text}\"")),
                "expected macos_option_as_alt = {text:?} in:\n{toml_str}"
            );
        }
    }

    /// The error for `text`, which must not show `value`.
    fn parse_error_without(text: &str, value: &str) -> String {
        let err = Config::from_toml_str(text).expect_err(text);
        for shown in [err.to_string(), format!("{err:?}"), format!("{err:#?}")] {
            assert!(!shown.contains(value), "{text}: {shown}");
        }
        err.to_string()
    }

    #[test]
    fn a_parse_error_names_the_key_and_never_the_value() {
        for (text, value, shown) in [
            (
                "[presets.work]\nbell = \"loud\"",
                "loud",
                "line 2, column 8: presets.work.bell: unknown variant, expected one of \
                 `visual`, `none`, `audio`, `both`",
            ),
            (
                "presets = { work = { bell = \"loud\" } }",
                "loud",
                "line 1, column 29: presets.work.bell: unknown variant, expected one of \
                 `visual`, `none`, `audio`, `both`",
            ),
            (
                "[security]\nallow_clipboard_read = \"SECRET\"",
                "SECRET",
                "line 2, column 24: security.allow_clipboard_read: invalid type: string, \
                 expected a boolean",
            ),
            (
                "security = \"kitty_file_transfer_password=SECRET\"",
                "SECRET",
                "line 1, column 12: security: invalid type: string, expected struct \
                 SecurityConfig",
            ),
            (
                "[keybindings]\ncopy = 90210",
                "90210",
                "line 2, column 8: keybindings.copy: invalid type: integer, expected a key \
                 combination or a list of them",
            ),
            (
                "[presets.\"a.b \\\"q\\\"\\n\"]\nbell = \"SECRET\"",
                "SECRET",
                "line 2, column 8: presets.\"a.b \\\"q\\\"\\n\".bell: unknown variant, \
                 expected one of `visual`, `none`, `audio`, `both`",
            ),
        ] {
            let err = parse_error_without(text, value);
            assert!(err.ends_with(shown), "{text}: {err}");
        }
    }

    #[test]
    fn a_file_that_does_not_parse_names_no_key_and_quotes_nothing() {
        for (text, shown) in [
            (
                "[security]\nkitty_file_transfer_password = \"SECRET",
                "line 2, column 39: invalid basic string, expected `\"`",
            ),
            (
                "[font]\nsize = 1\nsize = 90210",
                "line 3, column 1: duplicate key",
            ),
            (
                "font = SECRET",
                "line 1, column 8: string values must be quoted, expected literal string",
            ),
        ] {
            let value = if text.contains("SECRET") {
                "SECRET"
            } else {
                "90210"
            };
            let err = parse_error_without(text, value);
            assert!(err.ends_with(shown), "{err}");
            for key in ["security", "kitty", "font:", "size"] {
                assert!(!err.contains(key), "{err}");
            }
        }
    }

    #[test]
    fn a_parse_error_shows_a_line_and_column_and_never_the_password() {
        let inline = "version = 1\n\nsecurity = { allow_window_ops = \"bogus\", kitty_file_transfer_password = \"SECRET-PW\" }\n";
        let err = Config::from_toml_str(inline).expect_err("bogus policy");
        let shown = err.to_string();
        assert!(matches!(err, ConfigError::ParseStr { .. }), "{shown}");
        assert!(shown.contains("line 3, column "), "{shown}");
        assert!(!shown.contains("SECRET-PW"), "{shown}");
        assert!(!format!("{err:?}").contains("SECRET-PW"));

        // A password of the wrong type: its value must not be quoted either.
        let wrong = "[security]\nkitty_file_transfer_password = [\"SECRET-PW\"]\n";
        let shown = Config::from_toml_str(wrong)
            .expect_err("an array is not a password")
            .to_string();
        assert!(shown.contains("line 2, column "), "{shown}");
        assert!(!shown.contains("SECRET-PW"), "{shown}");

        let number = "[security]\nkitty_file_transfer_password = 987654\n";
        let shown = Config::from_toml_str(number)
            .expect_err("a number is not a password")
            .to_string();
        assert!(!shown.contains("987654"), "{shown}");
    }

    #[test]
    fn the_column_of_a_parse_error_counts_characters_not_bytes() {
        // Two-byte characters before the error on its line: the `;` is the
        // 15th character and the 17th byte.
        let text = "[font]\nfamily = \"éé\" ; size = x\n";
        let err = Config::from_toml_str(text).expect_err("not toml");
        let shown = err.to_string();
        assert!(shown.contains("line 2, column 15"), "{shown}");
    }

    #[test]
    fn keyboard_config_roundtrip() {
        let mut cfg = Config::default();
        cfg.keyboard.macos_option_as_alt = MacosOptionAsAlt::Left;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert_eq!(
            deserialized.keyboard.macos_option_as_alt,
            MacosOptionAsAlt::Left
        );
    }

    #[test]
    fn keyboard_macos_option_as_alt_rejects_unknown_value() {
        let result = Config::from_toml_str("[keyboard]\nmacos_option_as_alt = \"middle\"\n");
        assert!(
            matches!(result, Err(ConfigError::ParseStr { .. })),
            "an unknown macos_option_as_alt value must be rejected, got {result:?}"
        );
    }

    // ── Selection config tests ───────────────────────────────────────

    #[test]
    fn selection_config_defaults_to_both_enabled() {
        let selection = SelectionConfig::default();
        assert!(selection.primary_on_select);
        assert!(selection.middle_click_paste);
        assert!(Config::default().selection.primary_on_select);
        assert!(Config::default().selection.middle_click_paste);
    }

    #[test]
    fn selection_section_absent_gives_defaults() {
        let cfg = Config::from_toml_str("").expect("empty config should load");
        assert!(cfg.selection.primary_on_select);
        assert!(cfg.selection.middle_click_paste);
    }

    #[test]
    fn selection_keys_parse_through_the_load_path() {
        let cfg = Config::from_toml_str("[selection]\nprimary_on_select = false\n")
            .expect("config should load");
        assert!(!cfg.selection.primary_on_select);
        assert!(
            cfg.selection.middle_click_paste,
            "an omitted key keeps its default"
        );

        let cfg = Config::from_toml_str("[selection]\nmiddle_click_paste = false\n")
            .expect("config should load");
        assert!(cfg.selection.primary_on_select);
        assert!(!cfg.selection.middle_click_paste);
    }

    #[test]
    fn selection_config_roundtrip() {
        let mut cfg = Config::default();
        cfg.selection.primary_on_select = false;
        cfg.selection.middle_click_paste = false;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        assert!(
            toml_str.contains("primary_on_select = false"),
            "expected primary_on_select = false in:\n{toml_str}"
        );
        assert!(
            toml_str.contains("middle_click_paste = false"),
            "expected middle_click_paste = false in:\n{toml_str}"
        );
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert!(!deserialized.selection.primary_on_select);
        assert!(!deserialized.selection.middle_click_paste);
    }

    #[test]
    fn word_characters_default_to_kitty_s_set_and_an_empty_forward_set() {
        let selection = SelectionConfig::default();
        assert_eq!(selection.word_characters.as_str(), "@-./_~?&=%+#");
        assert!(selection.word_characters_forward.is_empty());
        assert_eq!(selection.word_rule(), WordCharacters::default());
    }

    #[test]
    fn word_characters_absent_section_gives_defaults() {
        let cfg = Config::from_toml_str("").expect("empty config should load");
        assert_eq!(cfg.selection.word_characters.as_str(), "@-./_~?&=%+#");
        assert!(cfg.selection.word_characters_forward.is_empty());
    }

    #[test]
    fn word_characters_keys_parse_through_the_load_path() {
        let cfg = Config::from_toml_str(
            "[selection]\nword_characters = \":,\\\\\"\nword_characters_forward = \"-→\"\n",
        )
        .expect("config should load");
        assert_eq!(cfg.selection.word_characters.as_str(), ":,\\");
        assert_eq!(cfg.selection.word_characters_forward.as_str(), "-→");
        let rule = cfg.selection.word_rule();
        assert_eq!(rule.main().as_str(), ":,\\");
        assert_eq!(rule.forward().as_str(), "-→");
    }

    #[test]
    fn a_selection_section_with_one_word_key_keeps_the_other_default() {
        let cfg = Config::from_toml_str("[selection]\nword_characters = \"_\"\n")
            .expect("config should load");
        assert_eq!(cfg.selection.word_characters.as_str(), "_");
        assert!(cfg.selection.word_characters_forward.is_empty());
        assert!(cfg.selection.primary_on_select);

        let cfg = Config::from_toml_str("[selection]\nword_characters_forward = \"-\"\n")
            .expect("config should load");
        assert_eq!(cfg.selection.word_characters.as_str(), "@-./_~?&=%+#");
        assert_eq!(cfg.selection.word_characters_forward.as_str(), "-");
    }

    #[test]
    fn an_empty_word_characters_string_gives_an_empty_set() {
        let cfg = Config::from_toml_str("[selection]\nword_characters = \"\"\n")
            .expect("config should load");
        assert!(cfg.selection.word_characters.is_empty());
        assert!(cfg.selection.word_rule().main().is_empty());
    }

    #[test]
    fn word_characters_are_normalised_on_load() {
        let cfg = Config::from_toml_str("[selection]\nword_characters = \"aab\"\n")
            .expect("config should load");
        assert_eq!(cfg.selection.word_characters.as_str(), "ab");
    }

    #[test]
    fn word_characters_roundtrip_through_toml() {
        let mut cfg = Config::default();
        cfg.selection.word_characters = WordCharacterSet::new("a\"\\→");
        cfg.selection.word_characters_forward = WordCharacterSet::empty();

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        assert!(
            toml_str.contains("word_characters_forward = \"\""),
            "the empty forward set is written out:\n{toml_str}"
        );
        let back: Config = toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert_eq!(back.selection.word_characters.as_str(), "a\"\\→");
        assert!(back.selection.word_characters_forward.is_empty());
    }

    #[test]
    fn the_example_config_states_the_word_character_size_limit() {
        let limit =
            crate::buffer_states::word_characters::WordCharacterSet::MAX_CHARACTERS.to_string();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("config_example.toml");
        // A Windows checkout may have CRLF line endings; compare on LF.
        let text = std::fs::read_to_string(&path)
            .expect("config_example.toml is readable")
            .replace("\r\n", "\n");
        let section = text
            .split("\n[selection]\n")
            .nth(1)
            .expect("the example has a [selection] section");
        assert!(
            section.contains(&format!("At most {limit} distinct characters")),
            "the example must state the limit {limit}"
        );
    }

    // ── Security config tests ────────────────────────────────────────

    #[test]
    fn security_config_defaults_to_deny_clipboard_read() {
        let cfg = SecurityConfig::default();
        assert!(
            !cfg.allow_clipboard_read,
            "clipboard read should default to false for security"
        );
    }

    #[test]
    fn security_config_kitty_file_transfer_defaults_to_ask() {
        assert_eq!(
            SecurityConfig::default().allow_kitty_file_transfer,
            KittyFileTransmissionPolicy::Ask
        );
        assert_eq!(
            Config::default().security.allow_kitty_file_transfer,
            KittyFileTransmissionPolicy::Ask
        );
        let toml_str = toml::to_string_pretty(&Config::default()).expect("serialize");
        assert!(toml_str.contains("allow_kitty_file_transfer = \"ask\""));
    }

    #[test]
    fn file_transmission_policy_strings_and_bools_parse() {
        use KittyFileTransmissionPolicy::{Allow, Ask, Deny};
        #[derive(Deserialize)]
        struct Wrapper {
            policy: KittyFileTransmissionPolicy,
        }
        let parse = |v: &str| toml::from_str::<Wrapper>(&format!("policy = {v}")).map(|w| w.policy);
        assert_eq!(parse("\"allow\"").expect("allow"), Allow);
        assert_eq!(parse("\"ask\"").expect("ask"), Ask);
        assert_eq!(parse("\"deny\"").expect("deny"), Deny);
        assert_eq!(parse("true").expect("true"), Allow);
        assert_eq!(parse("false").expect("false"), Deny);
        let err = parse("\"maybe\"").expect_err("unknown string").to_string();
        assert!(
            err.contains("allow") && err.contains("ask") && err.contains("deny"),
            "error should name the accepted values: {err}"
        );
        assert!(parse("3").is_err());
    }

    #[test]
    fn file_transmission_policy_round_trips_each_value() {
        use KittyFileTransmissionPolicy::{Allow, Ask, Deny};
        for (value, text) in [(Allow, "allow"), (Ask, "ask"), (Deny, "deny")] {
            let mut cfg = Config::default();
            cfg.security.allow_kitty_file_transfer = value;
            let toml_str = toml::to_string_pretty(&cfg).expect("serialize");
            assert!(toml_str.contains(&format!("allow_kitty_file_transfer = \"{text}\"")));
            let back: Config = toml::from_str(&toml_str).expect("round trip");
            assert_eq!(back.security.allow_kitty_file_transfer, value);
        }
    }

    #[test]
    fn routing_kitty_file_images_defaults_and_round_trips() {
        let cfg = NotificationsConfig::default();
        assert_eq!(cfg.routing_kitty_file_images, FreminalToastRouting::Toast);
        assert_eq!(
            cfg.routing_for_category(FreminalToastCategory::KittyFileImages),
            FreminalToastRouting::Toast
        );

        let mut cfg = Config::default();
        cfg.notifications.routing_kitty_file_images = FreminalToastRouting::Disabled;
        let toml_str = toml::to_string_pretty(&cfg).expect("serialize");
        assert!(toml_str.contains("routing_kitty_file_images = \"disabled\""));
        let back: Config = toml::from_str(&toml_str).expect("round trip");
        assert_eq!(
            back.notifications.routing_kitty_file_images,
            FreminalToastRouting::Disabled
        );
        assert_eq!(
            back.notifications
                .routing_for_category(FreminalToastCategory::KittyFileImages),
            FreminalToastRouting::Disabled
        );
    }

    #[test]
    fn routing_held_pane_reset_defaults_and_round_trips() {
        let cfg = NotificationsConfig::default();
        assert_eq!(cfg.routing_held_pane_reset, FreminalToastRouting::Toast);
        assert_eq!(
            cfg.routing_for_category(FreminalToastCategory::HeldPaneReset),
            FreminalToastRouting::Toast
        );

        let mut cfg = Config::default();
        cfg.notifications.routing_held_pane_reset = FreminalToastRouting::Disabled;
        let toml_str = toml::to_string_pretty(&cfg).expect("serialize");
        assert!(toml_str.contains("routing_held_pane_reset = \"disabled\""));
        let back: Config = toml::from_str(&toml_str).expect("round trip");
        assert_eq!(
            back.notifications.routing_held_pane_reset,
            FreminalToastRouting::Disabled
        );
        assert_eq!(
            back.notifications
                .routing_for_category(FreminalToastCategory::HeldPaneReset),
            FreminalToastRouting::Disabled
        );
    }

    #[test]
    fn program_status_keys_default() {
        let cfg = NotificationsConfig::default();
        assert_eq!(
            cfg.routing_program_blocked,
            NotificationRouting::SystemWhenUnfocused
        );
        assert_eq!(cfg.routing_program_done, NotificationRouting::Disabled);
        assert_eq!(
            cfg.routing_program_error,
            NotificationRouting::SystemWhenUnfocused
        );
        assert_eq!(cfg.program_status_attention, ProgramStatusUrgency::Blocked);
        assert_eq!(
            ProgramStatusUrgency::default(),
            ProgramStatusUrgency::Blocked
        );
    }

    #[test]
    fn program_status_routing_keys_round_trip() {
        let mut cfg = Config::default();
        cfg.notifications.routing_program_blocked = NotificationRouting::Both;
        cfg.notifications.routing_program_done = NotificationRouting::Toast;
        cfg.notifications.routing_program_error = NotificationRouting::Disabled;
        let toml_str = toml::to_string_pretty(&cfg).expect("serialize");
        assert!(toml_str.contains("routing_program_blocked = \"both\""));
        assert!(toml_str.contains("routing_program_done = \"toast\""));
        assert!(toml_str.contains("routing_program_error = \"disabled\""));
        let back: Config = toml::from_str(&toml_str).expect("round trip");
        assert_eq!(
            back.notifications.routing_program_blocked,
            NotificationRouting::Both
        );
        assert_eq!(
            back.notifications.routing_program_done,
            NotificationRouting::Toast
        );
        assert_eq!(
            back.notifications.routing_program_error,
            NotificationRouting::Disabled
        );
    }

    #[test]
    fn program_status_attention_serialises_and_parses_every_value() {
        for (value, text) in [
            (ProgramStatusUrgency::Blocked, "blocked"),
            (ProgramStatusUrgency::BlockedOrError, "blocked_or_error"),
            (ProgramStatusUrgency::Off, "off"),
        ] {
            let mut cfg = Config::default();
            cfg.notifications.program_status_attention = value;
            let toml_str = toml::to_string_pretty(&cfg).expect("serialize");
            assert!(toml_str.contains(&format!("program_status_attention = \"{text}\"")));
            let back: Config = toml::from_str(&toml_str).expect("round trip");
            assert_eq!(back.notifications.program_status_attention, value);

            let parsed = Config::from_toml_str(&format!(
                "[notifications]\nprogram_status_attention = \"{text}\"\n"
            ))
            .expect("parse single value");
            assert_eq!(parsed.notifications.program_status_attention, value);
        }
    }

    #[test]
    fn load_config_applies_program_status_keys() {
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("program_status.toml");
        fs::write(
            &path,
            "[notifications]\n\
             routing_program_blocked = \"toast\"\n\
             routing_program_done = \"system\"\n\
             routing_program_error = \"both\"\n\
             program_status_attention = \"blocked_or_error\"\n",
        )
        .expect("write temp config");

        let loaded = load_config(Some(&path)).expect("load should succeed");
        assert_eq!(
            loaded.notifications.routing_program_blocked,
            NotificationRouting::Toast
        );
        assert_eq!(
            loaded.notifications.routing_program_done,
            NotificationRouting::System
        );
        assert_eq!(
            loaded.notifications.routing_program_error,
            NotificationRouting::Both
        );
        assert_eq!(
            loaded.notifications.program_status_attention,
            ProgramStatusUrgency::BlockedOrError
        );
    }

    #[test]
    fn security_config_kitty_file_transfer_apply_partial() {
        let mut cfg = Config::default();
        let partial: ConfigPartial = toml::from_str(
            r"
[security]
allow_kitty_file_transfer = true
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert_eq!(
            cfg.security.allow_kitty_file_transfer,
            KittyFileTransmissionPolicy::Allow
        );
        // An unrelated key in the same section keeps its default.
        assert!(!cfg.security.allow_clipboard_read);
    }

    #[test]
    fn security_config_kitty_file_transfer_omitted_stays_default() {
        let partial: ConfigPartial = toml::from_str(
            r"
[security]
allow_clipboard_read = true
",
        )
        .expect("valid TOML");
        let security = partial.security.expect("security section present");
        assert_eq!(
            security.allow_kitty_file_transfer,
            KittyFileTransmissionPolicy::Ask
        );
    }

    #[test]
    fn security_config_kitty_file_transfer_roundtrip() {
        let mut cfg = Config::default();
        cfg.security.allow_kitty_file_transfer = KittyFileTransmissionPolicy::Allow;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        assert!(toml_str.contains("allow_kitty_file_transfer = \"allow\""));
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert_eq!(
            deserialized.security.allow_kitty_file_transfer,
            KittyFileTransmissionPolicy::Allow
        );
    }

    #[test]
    fn kitty_file_transfer_defaults_to_off_with_no_password() {
        let security = Config::default().security;
        assert_eq!(security.kitty_file_transfer, KittyFileTransferPolicy::Off);
        assert!(security.kitty_file_transfer_password.is_none());
    }

    #[test]
    fn kitty_file_transfer_policy_roundtrip_and_apply_partial() {
        for (policy, text) in [
            (
                KittyFileTransferPolicy::Off,
                "kitty_file_transfer = \"off\"",
            ),
            (
                KittyFileTransferPolicy::Ask,
                "kitty_file_transfer = \"ask\"",
            ),
        ] {
            let mut cfg = Config::default();
            cfg.security.kitty_file_transfer = policy;
            let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
            assert!(toml_str.contains(text), "missing {text} in:\n{toml_str}");

            let partial: ConfigPartial = toml::from_str(&toml_str).expect("valid TOML");
            let mut loaded = Config::default();
            loaded.apply_partial(partial);
            assert_eq!(loaded.security.kitty_file_transfer, policy);
        }
    }

    #[test]
    fn kitty_file_transfer_password_roundtrip_and_apply_partial() {
        let mut cfg = Config::default();
        cfg.security.kitty_file_transfer_password = FileTransferPassword::new("s3cret".to_owned());
        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        assert!(toml_str.contains("kitty_file_transfer_password = \"s3cret\""));

        let partial: ConfigPartial = toml::from_str(&toml_str).expect("valid TOML");
        let mut loaded = Config::default();
        loaded.apply_partial(partial);
        assert_eq!(
            loaded
                .security
                .kitty_file_transfer_password
                .as_ref()
                .map(FileTransferPassword::expose),
            Some("s3cret")
        );
    }

    #[test]
    fn kitty_file_transfer_password_is_omitted_when_unset() {
        let toml_str = toml::to_string_pretty(&Config::default()).expect("Config should serialize");
        assert!(!toml_str.contains("kitty_file_transfer_password"));
    }

    #[test]
    fn kitty_file_transfer_empty_password_means_none() {
        let cfg: Config = toml::from_str(
            r#"
[security]
kitty_file_transfer_password = ""
"#,
        )
        .expect("valid TOML");
        assert!(cfg.security.kitty_file_transfer_password.is_none());
        assert!(FileTransferPassword::new(String::new()).is_none());
    }

    #[test]
    fn kitty_file_transfer_password_never_appears_in_debug_output() {
        let mut cfg = Config::default();
        cfg.security.kitty_file_transfer_password =
            FileTransferPassword::new("hunter2-marker".to_owned());
        let rendered = format!("{cfg:?}");
        assert!(!rendered.contains("hunter2-marker"), "leaked in Config");
        assert!(rendered.contains("<redacted>"));
        let alone = format!("{:?}", cfg.security.kitty_file_transfer_password);
        assert!(!alone.contains("hunter2-marker"), "leaked in Option");
    }

    #[test]
    fn security_config_window_ops_defaults_to_false() {
        assert!(
            !SecurityConfig::default().allow_window_ops,
            "XTWINOPS window operations must be off by default"
        );
        assert!(!Config::default().security.allow_window_ops);
    }

    #[test]
    fn security_config_window_ops_apply_partial() {
        let mut cfg = Config::default();
        let partial: ConfigPartial = toml::from_str(
            r"
[security]
allow_window_ops = true
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(cfg.security.allow_window_ops);
        // An unrelated key in the same section keeps its default.
        assert!(!cfg.security.allow_clipboard_read);
    }

    #[test]
    fn security_config_window_ops_omitted_stays_false() {
        let partial: ConfigPartial = toml::from_str(
            r"
[security]
allow_clipboard_read = true
",
        )
        .expect("valid TOML");
        let security = partial.security.expect("security section present");
        assert!(!security.allow_window_ops);
    }

    #[test]
    fn security_config_window_ops_roundtrip() {
        let mut cfg = Config::default();
        cfg.security.allow_window_ops = true;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        assert!(toml_str.contains("allow_window_ops = true"));
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert!(deserialized.security.allow_window_ops);
    }

    #[test]
    fn security_config_clipboard_write_defaults_to_active_pane() {
        assert_eq!(
            ClipboardWritePolicy::default(),
            ClipboardWritePolicy::ActivePane
        );
        assert_eq!(
            SecurityConfig::default().allow_clipboard_write,
            ClipboardWritePolicy::ActivePane,
            "OSC 52 writes must default to the active pane only"
        );
        assert_eq!(
            Config::default().security.allow_clipboard_write,
            ClipboardWritePolicy::ActivePane
        );
    }

    #[test]
    fn security_config_clipboard_write_toml_values_roundtrip() {
        for (policy, text) in [
            (ClipboardWritePolicy::ActivePane, "active_pane"),
            (ClipboardWritePolicy::All, "all"),
            (ClipboardWritePolicy::Off, "off"),
        ] {
            let mut cfg = Config::default();
            cfg.security.allow_clipboard_write = policy;

            let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
            assert!(
                toml_str.contains(&format!("allow_clipboard_write = \"{text}\"")),
                "{toml_str}"
            );
            let deserialized: Config =
                toml::from_str(&toml_str).expect("serialized TOML should round-trip");
            assert_eq!(deserialized.security.allow_clipboard_write, policy);

            // Through the real load path: partial deserialize + merge.
            let partial: ConfigPartial =
                toml::from_str(&format!("[security]\nallow_clipboard_write = \"{text}\"\n"))
                    .expect("valid TOML");
            let mut merged = Config::default();
            merged.apply_partial(partial);
            assert_eq!(merged.security.allow_clipboard_write, policy);
        }
    }

    #[test]
    fn security_config_clipboard_write_omitted_keeps_default() {
        let partial: ConfigPartial = toml::from_str(
            r"
[security]
allow_clipboard_read = true
",
        )
        .expect("valid TOML");
        let security = partial.security.expect("security section present");
        assert_eq!(
            security.allow_clipboard_write,
            ClipboardWritePolicy::ActivePane
        );
    }

    #[test]
    fn security_config_clipboard_write_invalid_value_is_a_parse_error() {
        // Consistent with the other config enums: an unknown value is rejected,
        // not silently replaced by the default.
        for toml_str in [
            "[security]\nallow_clipboard_write = \"everywhere\"\n",
            "[security]\nallow_clipboard_write = \"ActivePane\"\n",
            "[security]\nallow_clipboard_write = true\n",
        ] {
            assert!(toml::from_str::<Config>(toml_str).is_err(), "{toml_str}");
            assert!(
                toml::from_str::<ConfigPartial>(toml_str).is_err(),
                "{toml_str}"
            );
        }
    }

    #[test]
    fn security_config_kitty_clipboard_read_defaults_to_ask() {
        assert_eq!(
            KittyClipboardReadPolicy::default(),
            KittyClipboardReadPolicy::Ask
        );
        assert_eq!(
            SecurityConfig::default().kitty_clipboard_read,
            KittyClipboardReadPolicy::Ask
        );
        assert_eq!(
            Config::default().security.kitty_clipboard_read,
            KittyClipboardReadPolicy::Ask
        );
    }

    #[test]
    fn security_config_kitty_clipboard_read_toml_values_roundtrip() {
        for (policy, text) in [
            (KittyClipboardReadPolicy::Ask, "ask"),
            (KittyClipboardReadPolicy::Off, "off"),
        ] {
            let mut cfg = Config::default();
            cfg.security.kitty_clipboard_read = policy;
            let toml_str = toml::to_string(&cfg).expect("serialize");
            assert!(
                toml_str.contains(&format!("kitty_clipboard_read = \"{text}\"")),
                "{policy:?} should serialize as {text:?}"
            );
            let deserialized: Config = toml::from_str(&toml_str).expect("deserialize");
            assert_eq!(deserialized.security.kitty_clipboard_read, policy);

            // The value reaches the live config through `apply_partial`.
            let partial: ConfigPartial =
                toml::from_str(&format!("[security]\nkitty_clipboard_read = \"{text}\"\n"))
                    .expect("valid TOML");
            let mut merged = Config::default();
            merged.apply_partial(partial);
            assert_eq!(merged.security.kitty_clipboard_read, policy);
        }
    }

    #[test]
    fn security_config_kitty_clipboard_read_omitted_keeps_default() {
        let partial: ConfigPartial = toml::from_str(
            r"
[security]
allow_clipboard_read = true
",
        )
        .expect("valid TOML");
        let security = partial.security.expect("security section present");
        assert_eq!(security.kitty_clipboard_read, KittyClipboardReadPolicy::Ask);
    }

    #[test]
    fn security_config_kitty_clipboard_read_is_independent_of_osc52_read() {
        let partial: ConfigPartial = toml::from_str(
            "[security]\nallow_clipboard_read = true\nkitty_clipboard_read = \"off\"\n",
        )
        .expect("valid TOML");
        let mut merged = Config::default();
        merged.apply_partial(partial);
        assert!(merged.security.allow_clipboard_read);
        assert_eq!(
            merged.security.kitty_clipboard_read,
            KittyClipboardReadPolicy::Off
        );
    }

    #[test]
    fn security_config_kitty_clipboard_read_invalid_value_is_a_parse_error() {
        for toml_str in [
            "[security]\nkitty_clipboard_read = \"always\"\n",
            "[security]\nkitty_clipboard_read = \"Ask\"\n",
            "[security]\nkitty_clipboard_read = true\n",
        ] {
            assert!(toml::from_str::<Config>(toml_str).is_err(), "{toml_str}");
            assert!(
                toml::from_str::<ConfigPartial>(toml_str).is_err(),
                "{toml_str}"
            );
        }
    }

    #[test]
    fn security_config_password_indicator_defaults_to_true() {
        let cfg = SecurityConfig::default();
        assert!(
            cfg.password_indicator,
            "password_indicator should default to true"
        );
    }

    #[test]
    fn security_config_deserialize_allow() {
        let toml_str = r"
[security]
allow_clipboard_read = true
";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let security = partial
            .security
            .expect("security section should be present");
        assert!(security.allow_clipboard_read);
        // password_indicator should still be its default (true) when omitted.
        assert!(security.password_indicator);
    }

    #[test]
    fn security_config_deserialize_password_indicator_disabled() {
        let toml_str = r"
[security]
password_indicator = false
";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let security = partial
            .security
            .expect("security section should be present");
        assert!(!security.password_indicator);
        // allow_clipboard_read should still be its default (false) when omitted.
        assert!(!security.allow_clipboard_read);
    }

    #[test]
    fn security_config_apply_partial() {
        let mut cfg = Config::default();
        assert!(!cfg.security.allow_clipboard_read);

        let partial: ConfigPartial = toml::from_str(
            r"
[security]
allow_clipboard_read = true
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(cfg.security.allow_clipboard_read);
    }

    #[test]
    fn security_config_apply_partial_password_indicator() {
        let mut cfg = Config::default();
        assert!(cfg.security.password_indicator);

        let partial: ConfigPartial = toml::from_str(
            r"
[security]
password_indicator = false
",
        )
        .expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(!cfg.security.password_indicator);
    }

    #[test]
    fn security_config_roundtrip() {
        let mut cfg = Config::default();
        cfg.security.allow_clipboard_read = true;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert!(deserialized.security.allow_clipboard_read);
    }

    #[test]
    fn security_config_roundtrip_password_indicator() {
        let mut cfg = Config::default();
        cfg.security.password_indicator = false;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert!(!deserialized.security.password_indicator);
    }

    // -----------------------------------------------------------------
    //  cursor trail config
    // -----------------------------------------------------------------

    #[test]
    fn cursor_config_defaults() {
        let cfg = CursorConfig::default();
        assert!(!cfg.trail, "trail should default to false");
        assert_eq!(
            cfg.trail_duration_ms, 150,
            "trail_duration_ms should default to 150"
        );
    }

    #[test]
    fn cursor_trail_deserialize_enabled() {
        let toml_str = r"
[cursor]
trail = true
trail_duration_ms = 200
";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let cursor = partial.cursor.expect("cursor section should be present");
        assert!(cursor.trail);
        assert_eq!(cursor.trail_duration_ms, 200);
    }

    #[test]
    fn cursor_trail_missing_defaults_correctly() {
        // Backward compatibility: old config files without trail fields
        // should default to trail=false, trail_duration_ms=150.
        let toml_str = r#"
[cursor]
shape = "block"
blink = true
"#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let cursor = partial.cursor.expect("cursor section should be present");
        assert!(!cursor.trail, "missing trail field should default to false");
        assert_eq!(
            cursor.trail_duration_ms, 150,
            "missing trail_duration_ms should default to 150"
        );
    }

    #[test]
    fn cursor_trail_applied_via_partial() {
        let mut cfg = Config::default();
        assert!(!cfg.cursor.trail);

        let toml_str = r"
[cursor]
trail = true
trail_duration_ms = 250
";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML");
        cfg.apply_partial(partial);
        assert!(cfg.cursor.trail);
        assert_eq!(cfg.cursor.trail_duration_ms, 250);
    }

    #[test]
    fn cursor_trail_roundtrip() {
        let mut cfg = Config::default();
        cfg.cursor.trail = true;
        cfg.cursor.trail_duration_ms = 300;

        let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
        let deserialized: Config =
            toml::from_str(&toml_str).expect("serialized TOML should round-trip");
        assert!(deserialized.cursor.trail);
        assert_eq!(deserialized.cursor.trail_duration_ms, 300);
    }

    // -----------------------------------------------------------------
    //  cursor unfocused_style
    // -----------------------------------------------------------------

    #[test]
    fn cursor_unfocused_style_defaults_to_hollow() {
        assert_eq!(
            UnfocusedCursorStyle::default(),
            UnfocusedCursorStyle::Hollow
        );
        assert_eq!(
            CursorConfig::default().unfocused_style,
            UnfocusedCursorStyle::Hollow
        );
        assert_eq!(
            Config::default().cursor.unfocused_style,
            UnfocusedCursorStyle::Hollow
        );
    }

    #[test]
    fn cursor_unfocused_style_roundtrip_all_values() {
        for (style, name) in [
            (UnfocusedCursorStyle::Hollow, "hollow"),
            (UnfocusedCursorStyle::Unchanged, "unchanged"),
            (UnfocusedCursorStyle::Hidden, "hidden"),
        ] {
            let mut cfg = Config::default();
            cfg.cursor.unfocused_style = style;

            let toml_str = toml::to_string_pretty(&cfg).expect("Config should serialize");
            assert!(
                toml_str.contains(&format!("unfocused_style = \"{name}\"")),
                "expected unfocused_style = \"{name}\" in:\n{toml_str}"
            );
            let deserialized: Config =
                toml::from_str(&toml_str).expect("serialized TOML should round-trip");
            assert_eq!(deserialized.cursor.unfocused_style, style);
        }
    }

    #[test]
    fn cursor_unfocused_style_missing_key_defaults_to_hollow() {
        let toml_str = r"
[cursor]
trail = true
";
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML should parse");
        let cursor = partial.cursor.expect("cursor section should be present");
        assert_eq!(cursor.unfocused_style, UnfocusedCursorStyle::Hollow);
    }

    #[test]
    fn cursor_unfocused_style_old_config_loads() {
        // A pre-existing [cursor] section written before this key existed.
        let toml_str = r#"
[cursor]
shape = "bar"
blink = false
trail = true
trail_duration_ms = 200
"#;
        let cfg: Config = toml::from_str(toml_str).expect("old config should load");
        assert_eq!(cfg.cursor.shape, CursorShapeConfig::Bar);
        assert!(!cfg.cursor.blink);
        assert!(cfg.cursor.trail);
        assert_eq!(cfg.cursor.trail_duration_ms, 200);
        assert_eq!(cfg.cursor.unfocused_style, UnfocusedCursorStyle::Hollow);
    }

    #[test]
    fn cursor_unfocused_style_applied_via_partial() {
        let mut cfg = Config::default();
        let toml_str = r#"
[cursor]
unfocused_style = "hidden"
"#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML");
        cfg.apply_partial(partial);
        assert_eq!(cfg.cursor.unfocused_style, UnfocusedCursorStyle::Hidden);
    }

    #[test]
    fn cursor_unfocused_style_unknown_value_fails() {
        let toml_str = r#"
[cursor]
unfocused_style = "dotted"
"#;
        assert!(toml::from_str::<Config>(toml_str).is_err());
        assert!(toml::from_str::<ConfigPartial>(toml_str).is_err());
    }

    // =================================================================
    //  Adaptive Light/Dark Theming (ThemeMode + ThemeConfig)
    // =================================================================

    // ── ThemeMode TOML serialization ─────────────────────────────────

    #[test]
    fn theme_mode_dark_serializes_to_kebab_case() {
        #[derive(Serialize, Deserialize)]
        struct Wrapper {
            mode: ThemeMode,
        }
        let w = Wrapper {
            mode: ThemeMode::Dark,
        };
        let s = toml::to_string(&w).expect("serialize");
        assert!(s.contains("mode = \"dark\""), "got: {s}");
    }

    #[test]
    fn theme_mode_light_serializes_to_kebab_case() {
        #[derive(Serialize, Deserialize)]
        struct Wrapper {
            mode: ThemeMode,
        }
        let w = Wrapper {
            mode: ThemeMode::Light,
        };
        let s = toml::to_string(&w).expect("serialize");
        assert!(s.contains("mode = \"light\""), "got: {s}");
    }

    #[test]
    fn theme_mode_auto_serializes_to_kebab_case() {
        #[derive(Serialize, Deserialize)]
        struct Wrapper {
            mode: ThemeMode,
        }
        let w = Wrapper {
            mode: ThemeMode::Auto,
        };
        let s = toml::to_string(&w).expect("serialize");
        assert!(s.contains("mode = \"auto\""), "got: {s}");
    }

    #[test]
    fn theme_mode_round_trips_all_variants() {
        for (input, expected) in [
            (r#"mode = "dark""#, ThemeMode::Dark),
            (r#"mode = "light""#, ThemeMode::Light),
            (r#"mode = "auto""#, ThemeMode::Auto),
        ] {
            #[derive(Serialize, Deserialize)]
            struct Wrapper {
                mode: ThemeMode,
            }
            let w: Wrapper = toml::from_str(input).expect("deserialize");
            assert_eq!(w.mode, expected, "for input: {input}");
        }
    }

    // ── ThemeConfig::active_slug ──────────────────────────────────────

    #[test]
    fn active_slug_dark_mode_always_returns_dark_name() {
        let cfg = ThemeConfig {
            dark_name: "solarized-dark".to_string(),
            light_name: "solarized-light".to_string(),
            mode: ThemeMode::Dark,
            name: None,
        };
        assert_eq!(cfg.active_slug(ColorScheme::Dark), "solarized-dark");
        assert_eq!(cfg.active_slug(ColorScheme::Light), "solarized-dark");
    }

    #[test]
    fn active_slug_light_mode_always_returns_light_name() {
        let cfg = ThemeConfig {
            dark_name: "solarized-dark".to_string(),
            light_name: "solarized-light".to_string(),
            mode: ThemeMode::Light,
            name: None,
        };
        assert_eq!(cfg.active_slug(ColorScheme::Dark), "solarized-light");
        assert_eq!(cfg.active_slug(ColorScheme::Light), "solarized-light");
    }

    #[test]
    fn active_slug_auto_mode_follows_os_preference() {
        let cfg = ThemeConfig {
            dark_name: "catppuccin-mocha".to_string(),
            light_name: "catppuccin-latte".to_string(),
            mode: ThemeMode::Auto,
            name: None,
        };
        assert_eq!(
            cfg.active_slug(ColorScheme::Dark),
            "catppuccin-mocha",
            "os dark => dark_name"
        );
        assert_eq!(
            cfg.active_slug(ColorScheme::Light),
            "catppuccin-latte",
            "os light => light_name"
        );
    }

    // ── ThemeConfig::effective_dark_name (backward compat) ──────────

    #[test]
    fn effective_dark_name_returns_dark_name_when_no_legacy_name() {
        let cfg = ThemeConfig {
            dark_name: "dracula".to_string(),
            light_name: "catppuccin-latte".to_string(),
            mode: ThemeMode::Dark,
            name: None,
        };
        assert_eq!(cfg.effective_dark_name(), "dracula");
    }

    #[test]
    fn effective_dark_name_prefers_legacy_name_when_dark_name_is_default() {
        // Old config file: only set `name = "gruvbox-dark"`, not `dark_name`.
        let cfg = ThemeConfig {
            dark_name: "catppuccin-mocha".to_string(), // still the default
            light_name: "catppuccin-latte".to_string(),
            mode: ThemeMode::Dark,
            name: Some("gruvbox-dark".to_string()),
        };
        assert_eq!(
            cfg.effective_dark_name(),
            "gruvbox-dark",
            "legacy name field should take priority when dark_name is still default"
        );
    }

    #[test]
    fn effective_dark_name_prefers_dark_name_when_explicitly_overridden() {
        // Config with both `name` and `dark_name` set explicitly.
        let cfg = ThemeConfig {
            dark_name: "nord".to_string(), // explicitly overridden
            light_name: "catppuccin-latte".to_string(),
            mode: ThemeMode::Dark,
            name: Some("gruvbox-dark".to_string()),
        };
        assert_eq!(
            cfg.effective_dark_name(),
            "nord",
            "explicit dark_name should win over legacy name when dark_name differs from default"
        );
    }

    // ── active_slug + effective_dark_name backward compat ─────────────

    #[test]
    fn active_slug_dark_mode_with_legacy_name() {
        // Old config: name = "gruvbox-dark", no dark_name set.
        let cfg = ThemeConfig {
            dark_name: "catppuccin-mocha".to_string(), // default
            light_name: "catppuccin-latte".to_string(),
            mode: ThemeMode::Dark,
            name: Some("gruvbox-dark".to_string()),
        };
        assert_eq!(cfg.active_slug(ColorScheme::Dark), "gruvbox-dark");
        assert_eq!(cfg.active_slug(ColorScheme::Light), "gruvbox-dark");
    }

    // ── ThemeConfig validation ─────────────────────────────────────────

    #[test]
    fn validate_accepts_valid_dark_and_light_names() {
        let cfg = {
            let mut c = Config::default();
            c.theme.dark_name = "catppuccin-mocha".to_string();
            c.theme.light_name = "catppuccin-latte".to_string();
            c.theme.mode = ThemeMode::Auto;
            c
        };
        cfg.validate()
            .expect("valid dark+light theme config should pass validation");
    }

    #[test]
    fn validate_rejects_invalid_light_name() {
        let cfg = {
            let mut c = Config::default();
            c.theme.light_name = "not-a-real-theme".to_string();
            c
        };
        let err = cfg
            .validate()
            .expect_err("invalid light name should fail validation");
        let msg = err.to_string();
        assert!(
            msg.contains("light_name"),
            "error message should mention light_name, got: {msg}"
        );
    }

    // ── ThemeMode default ─────────────────────────────────────────────

    #[test]
    fn theme_mode_default_is_dark() {
        assert_eq!(ThemeMode::default(), ThemeMode::Dark);
    }

    #[test]
    fn theme_mode_color_scheme_locks_or_follows_the_os() {
        for os in [ColorScheme::Dark, ColorScheme::Light] {
            assert_eq!(ThemeMode::Dark.color_scheme(os), ColorScheme::Dark);
            assert_eq!(ThemeMode::Light.color_scheme(os), ColorScheme::Light);
            assert_eq!(ThemeMode::Auto.color_scheme(os), os);
        }
    }

    #[test]
    fn theme_config_default_has_dark_mode() {
        let cfg = ThemeConfig::default();
        assert_eq!(cfg.mode, ThemeMode::Dark);
        assert_eq!(cfg.dark_name, "catppuccin-mocha");
        assert_eq!(cfg.light_name, "catppuccin-latte");
        assert!(cfg.name.is_none());
    }

    // ── BackgroundImageMode ────────────────────────────────────────────

    #[test]
    fn background_image_mode_default_is_cover() {
        let cfg = UiConfig::default();
        assert_eq!(cfg.background_image_mode, BackgroundImageMode::Cover);
    }

    #[test]
    fn background_image_opacity_default_is_0_5() {
        let cfg = UiConfig::default();
        assert!((cfg.background_image_opacity - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn auto_detect_urls_default_is_true() {
        let cfg = UiConfig::default();
        assert!(cfg.auto_detect_urls);
    }

    #[test]
    fn auto_detect_urls_deserialize_false() {
        let toml = "auto_detect_urls = false";
        let cfg: UiConfig = toml::from_str(toml).expect("parse");
        assert!(!cfg.auto_detect_urls);
    }

    #[test]
    fn background_image_mode_deserialize_all_variants() {
        for (toml_val, expected) in [
            ("\"fill\"", BackgroundImageMode::Fill),
            ("\"fit\"", BackgroundImageMode::Fit),
            ("\"cover\"", BackgroundImageMode::Cover),
            ("\"tile\"", BackgroundImageMode::Tile),
        ] {
            let toml_str = format!("[ui]\nbackground_image_mode = {toml_val}\n");
            let partial: ConfigPartial = toml::from_str(&toml_str).expect("valid TOML");
            let ui = partial.ui.expect("ui section present");
            assert_eq!(
                ui.background_image_mode, expected,
                "mode {toml_val} should parse to {expected:?}"
            );
        }
    }

    #[test]
    fn background_image_opacity_out_of_range_fails_validation() {
        let mut cfg = Config::default();
        cfg.ui.background_image_opacity = 1.5;
        let result = cfg.validate();
        assert!(
            result.is_err(),
            "opacity 1.5 should fail validation, got: {result:?}"
        );
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("background_image_opacity"),
            "error should mention background_image_opacity, got: {msg}"
        );
    }

    #[test]
    fn background_image_opacity_at_boundaries_passes_validation() {
        for opacity in [0.0_f32, 1.0_f32] {
            let mut cfg = Config::default();
            cfg.ui.background_image_opacity = opacity;
            assert!(
                cfg.validate().is_ok(),
                "opacity {opacity} should pass validation"
            );
        }
    }

    // ── ShaderConfig ───────────────────────────────────────────────────

    #[test]
    fn shader_config_default_has_no_path_and_hot_reload_enabled() {
        let cfg = ShaderConfig::default();
        assert!(cfg.path.is_none(), "default shader path should be None");
        assert!(cfg.hot_reload, "hot_reload should default to true");
    }

    #[test]
    fn shader_config_deserialize_path_and_hot_reload() {
        let toml_str = r#"
[shader]
path = "/tmp/my.frag"
hot_reload = false
"#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML");
        let shader = partial.shader.expect("shader section present");
        assert_eq!(
            shader.path.as_deref(),
            Some(std::path::Path::new("/tmp/my.frag"))
        );
        assert!(!shader.hot_reload);
    }

    #[test]
    fn shader_config_missing_hot_reload_defaults_true() {
        let toml_str = r#"
[shader]
path = "/tmp/my.frag"
"#;
        let partial: ConfigPartial = toml::from_str(toml_str).expect("valid TOML");
        let shader = partial.shader.expect("shader section present");
        assert!(
            shader.hot_reload,
            "missing hot_reload should default to true"
        );
    }

    #[test]
    fn config_default_shader_is_disabled() {
        let cfg = Config::default();
        assert!(
            cfg.shader.path.is_none(),
            "default config should have no shader"
        );
    }

    // --- apply_cli_overrides ---

    #[test]
    fn apply_cli_overrides_hide_menu_bar() {
        // Exercises line 589: `self.ui.hide_menu_bar = true` when hide_menu_bar=true.
        let mut cfg = Config::default();
        assert!(!cfg.ui.hide_menu_bar);
        cfg.apply_cli_overrides(None, None, true);
        assert!(cfg.ui.hide_menu_bar);
    }

    #[test]
    fn apply_cli_overrides_hide_menu_bar_false_does_not_change() {
        // hide_menu_bar=false must NOT override an already-set value.
        let mut cfg = Config::default();
        cfg.ui.hide_menu_bar = true; // already true
        cfg.apply_cli_overrides(None, None, false);
        assert!(
            cfg.ui.hide_menu_bar,
            "false should not clear a previously-set value"
        );
    }

    // --- file_log_level ---

    #[test]
    fn file_log_level_defaults_to_info_when_not_set() {
        // Exercises line 598: `unwrap_or("info")` when level is None.
        let cfg = Config::default();
        assert!(
            cfg.logging.level.is_none(),
            "default logging level should be None"
        );
        assert_eq!(cfg.file_log_level(), "info");
    }

    #[test]
    fn file_log_level_returns_configured_value() {
        let mut cfg = Config::default();
        cfg.logging.level = Some("debug".to_string());
        assert_eq!(cfg.file_log_level(), "debug");
    }

    // --- the mode save_config leaves the file with ---

    #[cfg(unix)]
    #[test]
    fn save_config_makes_the_file_private_only_when_it_holds_a_password() {
        use std::os::unix::fs::PermissionsExt;

        let mode =
            |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o7777;
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, "").expect("write");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("chmod");

        save_config(&Config::default(), Some(&path)).expect("save");
        assert_eq!(mode(&path), 0o644, "no password: the mode is kept");

        let mut with_password = Config::default();
        with_password.security.kitty_file_transfer_password =
            FileTransferPassword::new("s3cret".to_owned());
        save_config(&with_password, Some(&path)).expect("save");
        assert_eq!(mode(&path), 0o600, "a password: owner only");

        let fresh = dir.path().join("fresh.toml");
        save_config(&Config::default(), Some(&fresh)).expect("save");
        assert_eq!(mode(&fresh), 0o600, "a new file is owner only");
    }

    #[cfg(unix)]
    #[test]
    fn save_config_makes_the_file_private_only_when_a_preset_sets_env() {
        use std::os::unix::fs::PermissionsExt;

        let mode =
            |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o7777;
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, "").expect("write");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("chmod");

        let mut cfg = Config::default();
        cfg.presets.by_name.insert(
            "work".to_owned(),
            Preset {
                command: Some("top".to_owned()),
                ..Preset::default()
            },
        );
        save_config(&cfg, Some(&path)).expect("save");
        assert_eq!(mode(&path), 0o644, "no env: the mode is kept");

        cfg.presets.by_name.insert(
            "secret".to_owned(),
            Preset {
                env: PresetEnv::new(std::collections::BTreeMap::from([(
                    "TOKEN".to_owned(),
                    "s3cret".to_owned(),
                )])),
                ..Preset::default()
            },
        );
        save_config(&cfg, Some(&path)).expect("save");
        assert_eq!(mode(&path), 0o600, "a preset with env: owner only");
    }

    // --- save_config / load_config with explicit path ---

    #[test]
    fn save_config_writes_to_explicit_path() {
        // Exercises lines 822-824: save writes TOML to a temp file.
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("test_config.toml");
        let cfg = Config::default();
        save_config(&cfg, Some(&path)).expect("save_config should succeed");
        assert!(path.exists(), "config file should be created");
        let contents = std::fs::read_to_string(&path).expect("read");
        assert!(
            contents.contains("version"),
            "written TOML should contain version key"
        );
    }

    #[test]
    fn load_config_from_explicit_path() {
        // Exercises line 771 equivalent (explicit path loading via load_config).
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("test_config.toml");
        let mut cfg_to_save = Config::default();
        cfg_to_save.font.size = 20.0;
        save_config(&cfg_to_save, Some(&path)).expect("save_config should succeed");

        let loaded = load_config(Some(&path)).expect("load_config should succeed");
        assert!((loaded.font.size - 20.0).abs() < f32::EPSILON);
    }

    #[test]
    fn from_toml_str_empty_is_default() {
        let cfg = Config::from_toml_str("").expect("empty config should load");
        assert_eq!(
            serialize_config_for_diff(&cfg),
            serialize_config_for_diff(&Config::default())
        );
    }

    #[test]
    fn shell_term_absent_means_platform_default() {
        let cfg = Config::from_toml_str("[shell]\npath = \"/bin/zsh\"\n")
            .expect("config without term should load");
        assert_eq!(cfg.shell.term, None);
        assert_eq!(
            cfg.shell.effective_term(TermPlatform::Other),
            "xterm-freminal"
        );
        assert_eq!(
            cfg.shell.effective_term(TermPlatform::Windows),
            "xterm-256color"
        );

        let cfg = Config::from_toml_str("").expect("empty config should load");
        assert_eq!(cfg.shell.term, None);
        assert_eq!(
            Config::default().shell.effective_term(TermPlatform::Other),
            "xterm-freminal"
        );
    }

    #[test]
    fn shell_term_configured_value_wins_on_every_platform() {
        let cfg = Config::from_toml_str("[shell]\nterm = \"screen-256color\"\n")
            .expect("config should load");
        assert_eq!(cfg.shell.term.as_deref(), Some("screen-256color"));
        assert_eq!(
            cfg.shell.effective_term(TermPlatform::Other),
            "screen-256color"
        );
        assert_eq!(
            cfg.shell.effective_term(TermPlatform::Windows),
            "screen-256color"
        );
    }

    #[test]
    fn shell_term_round_trips_through_toml() {
        let mut cfg = Config::default();
        cfg.shell.term = Some("xterm-kitty".to_owned());
        let toml = toml::to_string_pretty(&cfg).expect("serialize");
        assert!(toml.contains("term = \"xterm-kitty\""), "{toml}");
        let back: Config = toml::from_str(&toml).expect("deserialize");
        assert_eq!(back.shell.term.as_deref(), Some("xterm-kitty"));

        let default_toml = toml::to_string_pretty(&Config::default()).expect("serialize");
        assert!(
            !default_toml.contains("term ="),
            "an unset term must not be serialised: {default_toml}"
        );
    }

    #[test]
    fn shell_term_invalid_values_fall_back_with_a_warning() {
        let long = "a".repeat(129);
        let cases = [
            "",
            "xterm freminal",
            "xterm\\tfreminal",
            "xterm\\u001bfreminal",
            "xterm/freminal",
            long.as_str(),
        ];
        for value in cases {
            let toml = format!("[shell]\npath = \"/bin/zsh\"\nterm = \"{value}\"\n");
            let dir = crate::test_temp::tempdir().expect("temp dir");
            let path = dir.path().join("config.toml");
            fs::write(&path, toml).expect("write config");

            let (cfg, warnings) =
                load_config_with_warnings(Some(&path)).expect("an invalid term must not fail load");
            assert_eq!(cfg.shell.term, None, "{value:?} must be discarded");
            assert_eq!(
                cfg.shell.effective_term(TermPlatform::Other),
                "xterm-freminal"
            );
            assert_eq!(cfg.shell.path.as_deref(), Some("/bin/zsh"));
            assert_eq!(warnings.len(), 1, "{value:?}: {warnings:?}");
            assert!(warnings[0].contains("[shell] term"), "{warnings:?}");
        }
    }

    #[test]
    fn shell_term_valid_value_produces_no_warning() {
        let dir = crate::test_temp::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, "[shell]\nterm = \"xterm-256color\"\n").expect("write config");
        let (cfg, warnings) = load_config_with_warnings(Some(&path)).expect("load");
        assert_eq!(cfg.shell.term.as_deref(), Some("xterm-256color"));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn shell_term_from_toml_str_discards_invalid_value() {
        let cfg = Config::from_toml_str("[shell]\nterm = \"a/b\"\n")
            .expect("an invalid term must not fail load");
        assert_eq!(cfg.shell.term, None);
    }

    #[test]
    fn effective_term_ignores_an_invalid_value_set_at_runtime() {
        let shell = ShellConfig {
            term: Some("bad name".to_owned()),
            ..ShellConfig::default()
        };
        assert_eq!(shell.effective_term(TermPlatform::Other), "xterm-freminal");
        assert_eq!(
            shell.effective_term(TermPlatform::Windows),
            "xterm-256color"
        );
    }

    #[test]
    fn from_toml_str_applies_partial_over_defaults() {
        let cfg = Config::from_toml_str("[font]\nsize = 14.0\n").expect("partial should load");
        assert!((cfg.font.size - 14.0).abs() < f32::EPSILON);

        // Everything else is untouched: restoring the one field yields the default.
        let mut expected = Config::default();
        expected.font.size = 14.0;
        assert_eq!(
            serialize_config_for_diff(&cfg),
            serialize_config_for_diff(&expected)
        );
    }

    #[test]
    fn from_toml_str_rejects_value_only_validate_catches() {
        // 1000.0 parses fine as an f32; only `validate` rejects it.
        let err = Config::from_toml_str("[font]\nsize = 1000.0\n")
            .expect_err("out-of-range font size must be rejected");
        assert!(
            matches!(err, ConfigError::Validation(_)),
            "expected Validation, got {err:?}"
        );
    }

    #[test]
    fn from_toml_str_reports_malformed_toml_as_parse_str() {
        let err = Config::from_toml_str("[font\nsize = ").expect_err("malformed TOML must fail");
        assert!(
            matches!(err, ConfigError::ParseStr { .. }),
            "expected ParseStr, got {err:?}"
        );
    }

    #[test]
    fn from_toml_str_matches_file_loader_for_config_example() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../config_example.toml");
        let contents = fs::read_to_string(&path).expect("read config_example.toml");

        let from_str = Config::from_toml_str(&contents).expect("from_toml_str should succeed");
        let (from_file, _warnings) =
            load_config_with_warnings(Some(&path)).expect("file loader should succeed");

        assert_eq!(
            serialize_config_for_diff(&from_str),
            serialize_config_for_diff(&from_file)
        );
    }

    #[test]
    fn the_custom_theme_in_config_example_loads_and_can_be_named() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../config_example.toml");
        let contents = fs::read_to_string(&path).expect("read config_example.toml");
        let block: String = contents
            .lines()
            .skip_while(|line| *line != "# [custom_themes.my-theme]")
            .take_while(|line| line.starts_with('#'))
            .flat_map(|line| [line.trim_start_matches("# "), "\n"])
            .collect();

        let cfg = Config::from_toml_str(&format!("{block}[theme]\ndark_name = \"my-theme\"\n"))
            .expect("the example loads");

        let theme = cfg.custom_themes.get("my-theme").expect("my-theme");
        assert!(
            theme.cursor.is_some()
                && theme.cursor_text.is_some()
                && theme.selection_bg.is_some()
                && theme.selection_fg.is_some(),
            "the example shows every key"
        );
        let shown = cfg
            .custom_themes
            .resolve(cfg.theme.effective_dark_name())
            .expect("the theme resolves");
        assert_eq!(shown.background, (0x1d, 0x21, 0x29));
    }

    #[test]
    fn load_config_with_warnings_reports_deprecated_routing_info() {
        use std::io::Write as _;

        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("deprecated.toml");
        let mut file = fs::File::create(&path).expect("create temp config");
        writeln!(file, "[notifications]\nrouting_info = \"system\"").expect("write temp config");

        let (cfg, warnings) = load_config_with_warnings(Some(&path)).expect("load should succeed");

        // The deprecated key still takes effect via the serde alias …
        assert_eq!(
            cfg.notifications.routing_osc_text,
            NotificationRouting::System
        );
        // … and a warning is surfaced for the caller to replay/toast.
        assert_eq!(
            warnings.len(),
            1,
            "expected one deprecation warning: {warnings:?}"
        );
        assert!(
            warnings[0].contains("routing_info") && warnings[0].contains("routing_osc_text"),
            "warning should name both the old and new key: {warnings:?}"
        );
    }

    #[test]
    fn load_config_with_warnings_is_silent_for_current_keys() {
        use std::io::Write as _;

        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("current.toml");
        let mut file = fs::File::create(&path).expect("create temp config");
        writeln!(file, "[notifications]\nrouting_osc_text = \"system\"")
            .expect("write temp config");

        let (_cfg, warnings) = load_config_with_warnings(Some(&path)).expect("load should succeed");
        assert!(
            warnings.is_empty(),
            "a config using the current key must produce no warnings: {warnings:?}"
        );
    }

    use super::test_env::{ENV_LOCK as SHELL_INTEGRATION_ENV_LOCK, EnvVarGuard};

    /// Candidates whose system and user files are `system` and `user`, and
    /// whose `FREMINAL_CONFIG` names `freminal_config`.
    fn candidates(
        system: Option<&Path>,
        user: Option<&Path>,
        freminal_config: Option<&Path>,
    ) -> ConfigLayerCandidates {
        ConfigLayerCandidates {
            system: system.map(Path::to_path_buf),
            user: user.map(Path::to_path_buf),
            freminal_config: freminal_config.map(Path::to_path_buf),
        }
    }

    #[test]
    fn a_freminal_config_file_loads_as_the_last_layer() {
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let path = dir.path().join("env_config.toml");
        let mut cfg_to_save = Config::default();
        cfg_to_save.font.size = 18.0;
        save_config(&cfg_to_save, Some(&path)).expect("save_config should succeed");

        let layers = config_layer_paths_with(None, &candidates(None, None, Some(&path)));
        let (loaded, _warnings) = load_config_layers(&layers).expect("the layer loads");

        assert!((loaded.font.size - 18.0).abs() < f32::EPSILON);
    }

    #[test]
    fn config_layers_are_system_then_user_then_freminal_config() {
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let [system, user, env_path] =
            ["system.toml", "user.toml", "env.toml"].map(|name| dir.path().join(name));
        for path in [&system, &user, &env_path] {
            save_config(&Config::default(), Some(path)).expect("save_config should succeed");
        }

        let layers = config_layer_paths_with(
            None,
            &candidates(Some(&system), Some(&user), Some(&env_path)),
        );

        assert_eq!(layers, vec![system, user, env_path]);
    }

    #[test]
    fn config_layers_skip_candidates_that_do_not_exist() {
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let user = dir.path().join("user.toml");
        save_config(&Config::default(), Some(&user)).expect("save_config should succeed");
        let missing = dir.path().join("missing.toml");

        let layers = config_layer_paths_with(
            None,
            &candidates(Some(&missing), Some(&user), Some(&missing)),
        );

        assert_eq!(layers, vec![user]);
    }

    #[test]
    fn an_explicit_config_path_is_the_only_layer() {
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let env_path = dir.path().join("env_config.toml");
        save_config(&Config::default(), Some(&env_path)).expect("save_config should succeed");
        let explicit = dir.path().join("explicit.toml");

        let layers = config_layer_paths_with(
            Some(&explicit),
            &candidates(Some(&env_path), Some(&env_path), Some(&env_path)),
        );

        assert_eq!(layers, vec![explicit]);
    }

    #[test]
    fn config_layers_load_in_order_with_the_last_winning() {
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let first = dir.path().join("first.toml");
        let second = dir.path().join("second.toml");
        std::fs::write(&first, "[font]\nsize = 14.0\n").expect("write first");
        std::fs::write(&second, "[font]\nsize = 18.0\n").expect("write second");

        let (cfg, _warnings) = load_config_layers(&[first, second]).expect("both layers load");

        assert!((cfg.font.size - 18.0).abs() < f32::EPSILON);
    }

    /// Load `layers` (each a TOML document) in order through the real layered
    /// path and return the merged image-file policy.
    fn file_policy_from_layers(layers: &[&str]) -> KittyFileTransmissionPolicy {
        let dir = crate::test_temp::tempdir().expect("failed to create temp dir");
        let paths: Vec<PathBuf> = layers
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let path = dir.path().join(format!("layer{i}.toml"));
                std::fs::write(&path, text).expect("write layer");
                path
            })
            .collect();
        let (cfg, _warnings) = load_config_layers(&paths).expect("layers load");
        cfg.security.allow_kitty_file_transfer
    }

    #[test]
    fn file_transmission_policy_loads_each_form_through_layers() {
        use KittyFileTransmissionPolicy::{Allow, Ask, Deny};
        let key = |v: &str| format!("[security]\nallow_kitty_file_transfer = {v}\n");
        assert_eq!(file_policy_from_layers(&[&key("true")]), Allow);
        assert_eq!(file_policy_from_layers(&[&key("false")]), Deny);
        assert_eq!(file_policy_from_layers(&[&key("\"allow\"")]), Allow);
        assert_eq!(file_policy_from_layers(&[&key("\"ask\"")]), Ask);
        assert_eq!(file_policy_from_layers(&[&key("\"deny\"")]), Deny);
        assert_eq!(file_policy_from_layers(&["[font]\nsize = 14.0\n"]), Ask);
    }

    #[test]
    fn a_later_layer_bool_overrides_an_earlier_string() {
        let first = "[security]\nallow_kitty_file_transfer = \"allow\"\n";
        let second = "[security]\nallow_kitty_file_transfer = false\n";
        assert_eq!(
            file_policy_from_layers(&[first, second]),
            KittyFileTransmissionPolicy::Deny
        );
    }

    #[test]
    fn a_later_layer_without_security_keeps_the_earlier_policy() {
        let first = "[security]\nallow_kitty_file_transfer = true\n";
        let second = "[font]\nsize = 18.0\n";
        assert_eq!(
            file_policy_from_layers(&[first, second]),
            KittyFileTransmissionPolicy::Allow
        );
    }

    #[test]
    fn shell_integration_dir_is_some_on_supported_platforms() {
        // Serialize against the other env-var-touching tests below so
        // none of us observes a sibling test's transient mutations.  On
        // Unix the fallback is resolved inside a throwaway `HOME` so the
        // developer's real home directory is never touched.
        #[cfg(unix)]
        super::test_env::with_home(|_home| assert_shell_integration_fallback_is_user_writable());
        // On Windows the per-user directory comes from the known-folder API,
        // which ignores environment variables, so there is no way to redirect
        // it to a throwaway directory: the resolver creates
        // `%APPDATA%\Freminal\shell-integration` in the real profile. That is
        // accepted because the Windows CI runners are ephemeral.
        #[cfg(not(unix))]
        {
            let _lock = SHELL_INTEGRATION_ENV_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_shell_integration_fallback_is_user_writable();
        }
    }

    /// Resolves the per-user fallback with both packaging overrides cleared and
    /// checks its last two path components.  The caller holds the env lock.
    fn assert_shell_integration_fallback_is_user_writable() {
        // Clear both packaging-related overrides so the resolver is
        // guaranteed to fall through to the per-user data dir (variant 3).
        // The empty-string guards still restore whatever the CI host had
        // set before the test ran.
        let _g_res = EnvVarGuard::set("FREMINAL_RESOURCES_DIR", "");
        let _g_xdg = EnvVarGuard::set("XDG_DATA_DIRS", "");

        let dir = shell_integration_dir();
        // On all CI-reachable platforms (Linux, macOS, Windows) a home
        // directory is always available, so `None` here would indicate a
        // broken environment rather than incorrect code.
        assert!(
            dir.is_some(),
            "shell_integration_dir() returned None; \
             check that a home directory is available in the test environment"
        );
        let dir = dir.unwrap();
        let path = match dir {
            ShellIntegrationDir::UserWritable(ref p) => p.clone(),
            ShellIntegrationDir::PackagingProvided(ref p) => {
                panic!(
                    "expected UserWritable when packaging env vars are cleared, \
                     got PackagingProvided({})",
                    p.display()
                );
            }
        };
        let mut components: Vec<_> = path.components().collect();

        // Last component must be "shell-integration".
        let last = components
            .pop()
            .expect("path must have at least 2 components");
        let last_str = last.as_os_str().to_string_lossy();
        assert_eq!(
            last_str, "shell-integration",
            "last path component should be 'shell-integration', got '{last_str}'"
        );

        // Second-to-last must be "freminal" (Linux/BSD) or "Freminal" (macOS/Windows).
        let second_last = components
            .pop()
            .expect("path must have at least 2 components");
        let second_last_str = second_last.as_os_str().to_string_lossy();
        #[cfg(any(
            target_os = "linux",
            target_os = "freebsd",
            target_os = "dragonfly",
            target_os = "openbsd",
            target_os = "netbsd"
        ))]
        assert_eq!(
            second_last_str, "freminal",
            "second-to-last path component should be 'freminal' on Linux/BSD, \
             got '{second_last_str}'"
        );
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        assert_eq!(
            second_last_str, "Freminal",
            "second-to-last path component should be 'Freminal' on macOS/Windows, \
             got '{second_last_str}'"
        );
    }

    #[test]
    fn shell_integration_dir_with_freminal_resources_dir_env_returns_packaging_provided() {
        // `FREMINAL_RESOURCES_DIR` should be the resources *root* (so
        // `shell-integration/` is appended) and the resulting directory
        // must be tagged as packaging-provided so the binary never calls
        // `sync_to_disk` against it.
        let _lock = SHELL_INTEGRATION_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let tmp = crate::test_temp::tempdir().expect("tempdir");
        let _g_res = EnvVarGuard::set(
            "FREMINAL_RESOURCES_DIR",
            tmp.path().to_str().expect("tempdir path is utf-8"),
        );
        let _g_xdg = EnvVarGuard::set("XDG_DATA_DIRS", "");

        let resolved = shell_integration_dir().expect("expected Some when override is set");
        let expected = tmp.path().join("shell-integration");
        match resolved {
            ShellIntegrationDir::PackagingProvided(ref p) => {
                assert_eq!(
                    p, &expected,
                    "FREMINAL_RESOURCES_DIR should be treated as the resources root \
                     with 'shell-integration/' appended"
                );
            }
            ShellIntegrationDir::UserWritable(ref p) => {
                panic!(
                    "FREMINAL_RESOURCES_DIR should resolve to PackagingProvided, \
                     got UserWritable({})",
                    p.display()
                );
            }
        }

        // The packaging path must NOT be auto-created.  The packager owns
        // the layout; mkdir-ing into it would be writing to a directory
        // we don't own.
        assert!(
            !expected.exists(),
            "FREMINAL_RESOURCES_DIR override must not auto-create the \
             shell-integration subdir (it exists at {})",
            expected.display()
        );
    }

    // `XDG_DATA_DIRS` is a Unix-only construct (see `shell_integration_dir`'s
    // step 2); the resolver ignores it on Windows, where a drive-letter path
    // would otherwise be mis-split on `:`. This regression test therefore
    // only applies on Unix.
    #[test]
    #[cfg(unix)]
    fn shell_integration_dir_with_xdg_data_dirs_hit_returns_packaging_provided() {
        // An XDG_DATA_DIRS hit (typically a system path like
        // `/usr/share/freminal/shell-integration/`) must be tagged
        // packaging-provided so the binary never tries to `sync_to_disk`
        // into a system-owned directory.
        let _lock = SHELL_INTEGRATION_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let tmp = crate::test_temp::tempdir().expect("tempdir");
        let expected = tmp.path().join("freminal").join("shell-integration");
        std::fs::create_dir_all(&expected).expect("create xdg hit directory");

        let _g_res = EnvVarGuard::set("FREMINAL_RESOURCES_DIR", "");
        let _g_xdg = EnvVarGuard::set(
            "XDG_DATA_DIRS",
            tmp.path().to_str().expect("tempdir path is utf-8"),
        );

        let resolved = shell_integration_dir().expect("expected Some when XDG hit exists");
        match resolved {
            ShellIntegrationDir::PackagingProvided(ref p) => {
                assert_eq!(
                    p, &expected,
                    "XDG_DATA_DIRS hit should resolve to the discovered candidate path"
                );
            }
            ShellIntegrationDir::UserWritable(ref p) => {
                panic!(
                    "XDG_DATA_DIRS hit should resolve to PackagingProvided, \
                     got UserWritable({})",
                    p.display()
                );
            }
        }
    }
}

/// Tests of the generated JSON Schema, which the website's configuration
/// reference is built from. They run only with the `schema` feature:
/// `cargo test -p freminal-common --features schema`.
///
/// The schema is walked through `schemars::Schema` alone: depending on
/// `serde_json` directly would make integer literals in unrelated tests
/// ambiguous (`u8: PartialEq<serde_json::Value>`).
#[cfg(all(test, feature = "schema"))]
mod schema_tests {
    use schemars::Schema;

    use super::Config;

    /// The non-empty `description` of a schema node, if it has one.
    fn description(node: &Schema) -> Option<&str> {
        node.get("description")?
            .as_str()
            .filter(|text| !text.trim().is_empty())
    }

    /// Every struct in the schema (the root and each definition) with its
    /// name.
    fn structs(root: &Schema) -> Vec<(String, &Schema)> {
        let mut found = vec![("Config".to_owned(), root)];
        if let Some(definitions) = root.get("$defs").and_then(|defs| defs.as_object()) {
            for (name, node) in definitions {
                if let Ok(node) = <&Schema>::try_from(node) {
                    found.push((name.clone(), node));
                }
            }
        }
        found
            .into_iter()
            .filter(|(_, node)| node.get("properties").is_some())
            .collect()
    }

    #[test]
    fn the_word_character_docs_state_the_real_size_limit() {
        let limit =
            crate::buffer_states::word_characters::WordCharacterSet::MAX_CHARACTERS.to_string();
        let root = schemars::schema_for!(Config);
        let selection = structs(&root)
            .into_iter()
            .find(|(name, _)| name == "SelectionConfig")
            .map(|(_, node)| node)
            .expect("the schema has a SelectionConfig");
        let properties = selection
            .get("properties")
            .and_then(|p| p.as_object())
            .expect("SelectionConfig has properties");
        for key in ["word_characters", "word_characters_forward"] {
            let text = properties
                .get(key)
                .and_then(|node| <&Schema>::try_from(node).ok())
                .and_then(description)
                .unwrap_or_else(|| panic!("{key} has a description"));
            assert!(
                text.contains(&limit),
                "{key}'s documentation must name the limit {limit}: {text}"
            );
        }
    }

    #[test]
    fn every_config_option_has_a_description() {
        let root = schemars::schema_for!(Config);
        let mut missing = Vec::new();
        let mut checked = 0_usize;

        for (name, node) in structs(&root) {
            let Some(properties) = node.get("properties").and_then(|p| p.as_object()) else {
                continue;
            };
            for (property, property_node) in properties {
                checked += 1;
                let described = <&Schema>::try_from(property_node)
                    .ok()
                    .and_then(description)
                    .is_some();
                if !described {
                    missing.push(format!("{name}.{property}"));
                }
            }
        }

        assert!(
            missing.is_empty(),
            "options with no doc comment (no description in the schema): {missing:#?}"
        );
        assert!(checked > 100, "the walk found only {checked} options");
    }

    #[test]
    fn every_config_enum_value_has_a_description() {
        let root = schemars::schema_for!(Config);
        let mut problems = Vec::new();
        let mut enums = 0_usize;
        let mut values = 0_usize;

        // Every node of the schema, with its path, visited depth first.
        let mut pending = vec![(String::new(), &root)];
        while let Some((path, node)) = pending.pop() {
            if node.get("enum").is_some() {
                problems.push(format!(
                    "{path}: a bare `enum` list carries no per-value descriptions \
                     (document every variant)"
                ));
            }
            if let Some(alternatives) = node.get("oneOf").and_then(|alts| alts.as_array()) {
                let alternatives: Vec<&Schema> = alternatives
                    .iter()
                    .filter_map(|alt| <&Schema>::try_from(alt).ok())
                    .collect();
                if alternatives.iter().all(|alt| alt.get("const").is_some()) {
                    enums += 1;
                    for alternative in alternatives {
                        values += 1;
                        if description(alternative).is_none() {
                            problems.push(format!(
                                "{path}: value {:?} has no description",
                                alternative.get("const")
                            ));
                        }
                    }
                }
            }
            if let Some(map) = node.as_value().as_object() {
                for (key, value) in map {
                    if let Ok(next) = <&Schema>::try_from(value) {
                        pending.push((format!("{path}/{key}"), next));
                    }
                }
            } else if let Some(items) = node.as_value().as_array() {
                for (index, value) in items.iter().enumerate() {
                    if let Ok(next) = <&Schema>::try_from(value) {
                        pending.push((format!("{path}/{index}"), next));
                    }
                }
            }
        }

        assert!(problems.is_empty(), "{problems:#?}");
        assert!(enums >= 13, "the walk found only {enums} enums");
        assert!(values >= 40, "the walk found only {values} enum values");
    }
}

/// The exact paths the per-user directory functions resolve on each platform.
#[cfg(test)]
mod platform_directory_tests {
    use super::test_env::EnvVarGuard;
    use super::*;

    #[cfg(all(unix, not(target_os = "macos")))]
    mod xdg {
        use super::super::test_env::{XdgCase, with_xdg_base};
        use super::*;

        #[test]
        fn user_config_path_follows_an_absolute_xdg_config_home_else_the_home_default() {
            for case in XdgCase::ALL {
                with_xdg_base("XDG_CONFIG_HOME", ".config", case, |_home, base| {
                    assert_eq!(
                        user_config_path(),
                        Some(base.join("freminal").join("config.toml")),
                        "{case:?}"
                    );
                });
            }
        }

        #[test]
        fn recording_library_dir_follows_an_absolute_xdg_config_home_else_the_home_default() {
            for case in XdgCase::ALL {
                with_xdg_base("XDG_CONFIG_HOME", ".config", case, |_home, base| {
                    assert_eq!(
                        recording_library_dir(),
                        Some(base.join("freminal").join("recordings")),
                        "{case:?}"
                    );
                });
            }
        }

        #[test]
        fn layout_library_dir_follows_an_absolute_xdg_config_home_else_the_home_default() {
            for case in XdgCase::ALL {
                with_xdg_base("XDG_CONFIG_HOME", ".config", case, |_home, base| {
                    assert_eq!(
                        layout_library_dir(),
                        Some(base.join("freminal").join("layouts")),
                        "{case:?}"
                    );
                });
            }
        }

        #[test]
        fn shell_integration_dir_fallback_follows_xdg_config_home_else_the_home_default() {
            for case in XdgCase::ALL {
                with_xdg_base("XDG_CONFIG_HOME", ".config", case, |_home, base| {
                    let _g_res = EnvVarGuard::set("FREMINAL_RESOURCES_DIR", "");
                    let _g_xdg = EnvVarGuard::set("XDG_DATA_DIRS", "");
                    assert_eq!(
                        shell_integration_dir(),
                        Some(ShellIntegrationDir::UserWritable(
                            base.join("freminal").join("shell-integration")
                        )),
                        "{case:?}"
                    );
                });
            }
        }

        #[test]
        fn log_dir_follows_an_absolute_xdg_state_home_else_the_home_default() {
            for case in XdgCase::ALL {
                with_xdg_base("XDG_STATE_HOME", ".local/state", case, |_home, base| {
                    assert_eq!(log_dir(), Some(base.join("freminal")), "{case:?}");
                });
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn directories_resolve_under_library_in_home() {
        super::test_env::with_home(|home| {
            let support = home.join("Library/Application Support/Freminal");
            assert_eq!(user_config_path(), Some(support.join("config.toml")));
            assert_eq!(recording_library_dir(), Some(support.join("recordings")));
            assert_eq!(layout_library_dir(), Some(support.join("layouts")));
            assert_eq!(log_dir(), Some(home.join("Library/Logs/Freminal")));

            let _g_res = EnvVarGuard::set("FREMINAL_RESOURCES_DIR", "");
            let _g_xdg = EnvVarGuard::set("XDG_DATA_DIRS", "");
            assert_eq!(
                shell_integration_dir(),
                Some(ShellIntegrationDir::UserWritable(
                    support.join("shell-integration")
                ))
            );
        });
    }

    #[cfg(windows)]
    #[test]
    fn directories_resolve_under_the_known_folders() {
        // Known folders ignore environment variables, so this test cannot be
        // redirected to a throwaway profile; resolving the shell-integration
        // directory below creates `%APPDATA%\Freminal\shell-integration` in
        // the real profile. That is accepted because the Windows CI runners
        // are ephemeral.
        let _lock = super::test_env::ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The expected bases come from `dirs`, which asks the Known Folder
        // API as the production paths do; `%APPDATA%` and `%LOCALAPPDATA%`
        // can be redirected independently of the folders.
        let roaming = dirs::data_dir().expect("the roaming known folder resolves");
        let local = dirs::data_local_dir().expect("the local known folder resolves");
        let freminal = roaming.join("Freminal");

        assert_eq!(user_config_path(), Some(freminal.join("config.toml")));
        assert_eq!(recording_library_dir(), Some(freminal.join("recordings")));
        assert_eq!(layout_library_dir(), Some(freminal.join("layouts")));
        assert_eq!(log_dir(), Some(local.join("Freminal").join("logs")));

        let _g_res = EnvVarGuard::set("FREMINAL_RESOURCES_DIR", "");
        assert_eq!(
            shell_integration_dir(),
            Some(ShellIntegrationDir::UserWritable(
                freminal.join("shell-integration")
            ))
        );
    }
}

/// Whether a save would leave the config files loadable at the next start.
#[cfg(test)]
mod next_start_tests {
    use super::*;
    use crate::custom_theme::{CustomTheme, ThemeColor};
    use crate::preset::Preset;

    fn grey() -> CustomTheme {
        let grey = ThemeColor::new(9, 9, 9);
        CustomTheme {
            foreground: grey,
            background: grey,
            ansi: [grey; 16],
            cursor: None,
            cursor_text: None,
            selection_bg: None,
            selection_fg: None,
        }
    }

    fn theme_toml(name: &str) -> String {
        let ansi = ["\"#090909\""; 16].join(", ");
        format!(
            "[custom_themes.{name}]\nforeground = \"#090909\"\n\
             background = \"#090909\"\nansi = [{ansi}]\n"
        )
    }

    const PRESET: &str = "[presets.work]\ndark_theme = \"mine\"\n";
    const DARK_NAME: &str = "[theme]\ndark_name = \"mine\"\n";

    /// A system file, a user file and a `FREMINAL_CONFIG` file in a
    /// directory of their own, each there only if it was given contents.
    struct Files {
        _dir: tempfile::TempDir,
        candidates: ConfigLayerCandidates,
    }

    impl Files {
        fn new(system: Option<&str>, user: Option<&str>, later: Option<&str>) -> Self {
            let dir = crate::test_temp::tempdir().expect("tempdir");
            let [system_path, user_path, later_path] =
                ["system.toml", "user.toml", "later.toml"].map(|name| dir.path().join(name));
            for (path, contents) in [
                (&system_path, system),
                (&user_path, user),
                (&later_path, later),
            ] {
                if let Some(contents) = contents {
                    fs::write(path, contents).expect("write");
                }
            }
            Self {
                candidates: ConfigLayerCandidates {
                    system: Some(system_path),
                    user: Some(user_path),
                    freminal_config: Some(later_path),
                },
                _dir: dir,
            }
        }

        fn user(&self) -> &Path {
            self.candidates.user.as_deref().expect("a user path")
        }

        fn later(&self) -> &Path {
            self.candidates.freminal_config.as_deref().expect("a path")
        }

        fn system(&self) -> &Path {
            self.candidates.system.as_deref().expect("a path")
        }

        fn layers(&self) -> Vec<PathBuf> {
            config_layer_paths_with(None, &self.candidates)
        }

        /// What a session started on these files is running.
        fn running(&self) -> Config {
            load_config_layers(&self.layers()).expect("they load").0
        }

        fn check(&self, new: &Config, committed: &Config) -> Result<NextStart, ConfigError> {
            check_next_start(new, committed, &self.candidates, OtherFiles::MayBeBroken)
        }
    }

    /// The file a refusal names.
    fn refused(result: Result<NextStart, ConfigError>) -> PathBuf {
        match result {
            Err(ConfigError::BreaksNextStart { path, .. }) => path,
            other => panic!("not refused: {other:?}"),
        }
    }

    /// Why a save was refused.
    fn cause(result: Result<NextStart, ConfigError>) -> BreakCause {
        match result {
            Err(ConfigError::BreaksNextStart { cause, .. }) => cause,
            other => panic!("not refused: {other:?}"),
        }
    }

    /// The file named for a save let through over broken files.
    fn already_broken(result: Result<NextStart, ConfigError>) -> PathBuf {
        match result {
            Ok(NextStart::AlreadyBroken(ConfigError::BreaksNextStart { path, .. })) => path,
            other => panic!("not already broken: {other:?}"),
        }
    }

    fn renamed(config: &Config) -> Config {
        let mut new = config.clone();
        if let Some(theme) = new.custom_themes.remove("mine") {
            new.custom_themes.set("yours".to_owned(), theme);
        }
        for preset in new.presets.by_name.values_mut() {
            preset.dark_theme = Some("yours".to_owned());
        }
        if new.theme.dark_name == "mine" {
            new.theme.dark_name = "yours".to_owned();
        }
        new
    }

    fn deleted(config: &Config) -> Config {
        let mut new = config.clone();
        new.custom_themes.remove("mine");
        new.presets.by_name.clear();
        if new.theme.dark_name == "mine" {
            new.theme.dark_name = "nord".to_owned();
        }
        new
    }

    /// A copy of a theme, made and put in use as the dark theme.
    fn copied(config: &Config) -> Config {
        let mut new = config.clone();
        new.custom_themes.set("copy".to_owned(), grey());
        new.theme.dark_name = "copy".to_owned();
        new
    }

    #[test]
    fn a_rename_or_delete_a_later_file_depends_on_is_refused() {
        for later in [PRESET, DARK_NAME] {
            let files = Files::new(None, Some(&theme_toml("mine")), Some(later));
            let running = files.running();
            let before = fs::read(files.user()).expect("read");

            for new in [renamed(&running), deleted(&running)] {
                assert_eq!(refused(files.check(&new, &running)), files.later());
            }
            assert!(matches!(
                files.check(&running, &running),
                Ok(NextStart::Loads)
            ));
            assert_eq!(fs::read(files.user()).expect("read"), before);
        }
    }

    #[test]
    fn a_copy_a_later_file_would_take_away_is_refused() {
        let files = Files::new(None, Some(&theme_toml("mine")), Some(&theme_toml("theirs")));
        let running = files.running();

        let result = files.check(&copied(&running), &running);

        assert_eq!(refused(result), files.later());
    }

    #[test]
    fn the_error_names_the_file_and_the_problem() {
        let files = Files::new(None, Some(&theme_toml("mine")), Some(PRESET));
        let running = files.running();

        let message = files
            .check(&renamed(&running), &running)
            .expect_err("refused")
            .to_string();

        assert_eq!(
            message,
            format!(
                "{} would not load: Invalid configuration: \
                 presets.work.dark_theme=\"mine\" is not a recognized theme slug",
                files.later().display()
            )
        );
    }

    #[test]
    fn the_cause_tells_a_dependency_from_a_replaced_section_and_an_edit() {
        let files = Files::new(None, Some(&theme_toml("mine")), Some(PRESET));
        let running = files.running();
        let result = files.check(&renamed(&running), &running);
        assert_eq!(cause(result), BreakCause::Dependency);

        for later in [
            theme_toml("theirs"),
            format!("{PRESET}{}", theme_toml("mine")),
        ] {
            let files = Files::new(None, Some(&theme_toml("mine")), Some(&later));
            let running = files.running();
            let result = files.check(&copied(&running), &running);
            assert_eq!(
                cause(result),
                BreakCause::CustomThemesReplaced {
                    theme: "copy".to_owned()
                }
            );
        }

        // The same, where a preset is what names the theme.
        let files = Files::new(None, Some(&theme_toml("mine")), Some(&theme_toml("theirs")));
        let running = files.running();
        let mut new = running.clone();
        new.custom_themes.set("copy".to_owned(), grey());
        new.presets.by_name.insert(
            "new".to_owned(),
            Preset {
                light_theme: Some("copy".to_owned()),
                ..Preset::default()
            },
        );
        assert_eq!(
            cause(files.check(&new, &running)),
            BreakCause::CustomThemesReplaced {
                theme: "copy".to_owned()
            }
        );
    }

    #[test]
    fn hand_edits_to_both_files_that_load_are_not_undone() {
        let files = Files::new(None, Some(&theme_toml("mine")), Some(PRESET));
        let running = files.running();
        fs::write(files.user(), theme_toml("fresh")).expect("write");
        fs::write(files.later(), "[presets.work]\ndark_theme = \"fresh\"\n").expect("write");
        assert!(load_config_layers(&files.layers()).is_ok(), "setup");
        let mut new = running.clone();
        new.font.size = 20.0;

        let result = files.check(&new, &running);

        assert_eq!(cause(result), BreakCause::EditedSinceRead);
    }

    #[test]
    fn files_that_must_load_are_not_taken_for_broken_already() {
        let files = Files::new(None, Some(&theme_toml("mine")), Some(PRESET));
        let running = files.running();
        fs::write(files.later(), "[presets.work]\ndark_theme = \"gone\"\n").expect("write");
        let new = renamed(&running);
        assert_eq!(already_broken(files.check(&new, &running)), files.later());

        let result = check_next_start(&new, &running, &files.candidates, OtherFiles::MustLoad);

        assert_eq!(refused(result), files.later());
    }

    #[test]
    fn a_file_that_does_not_load_whatever_the_change_is_said_to_be_so() {
        let system_keys = "[keybindings]\ncopy = \"no+such+key\"\n";
        let user_keys = format!(
            "{}[keybindings]\ncopy = \"Ctrl+Shift+C\"\n",
            theme_toml("mine")
        );
        for broken in [
            "[presets.work]\ndark_theme = \"yuors\"\n",
            "[presets.work\n",
        ] {
            let files = Files::new(None, Some(&theme_toml("mine")), Some(PRESET));
            let running = files.running();
            fs::write(files.later(), broken).expect("write");
            let mut new = running.clone();
            new.font.size = 20.0;

            let result = check_next_start(&new, &running, &files.candidates, OtherFiles::MustLoad);

            match result {
                Err(ConfigError::BreaksNextStart { path, cause, .. }) => {
                    assert_eq!(path, files.later(), "{broken}");
                    assert_eq!(cause, BreakCause::DoesNotLoad, "{broken}");
                }
                other => panic!("not refused: {other:?}"),
            }
        }

        // The later file cannot be parsed, and the change also uncovers a bad
        // binding in the system file: the problem found is the later file's.
        let files = Files::new(Some(system_keys), Some(&user_keys), Some(PRESET));
        let running = files.running();
        fs::write(files.later(), "[presets.work\n").expect("write");
        let mut new = running.clone();
        new.keybindings.overrides.clear();
        let result = check_next_start(&new, &running, &files.candidates, OtherFiles::MustLoad);
        assert_eq!(refused(result), files.later());

        // A system file that does not parse is named over a sound later one.
        let files = Files::new(
            None,
            Some(&theme_toml("mine")),
            Some("[font]\nsize = 14.0\n"),
        );
        let running = files.running();
        fs::write(files.system(), "[font\n").expect("write");
        let result = check_next_start(&running, &running, &files.candidates, OtherFiles::MustLoad);
        assert_eq!(refused(result), files.system());
    }

    #[cfg(unix)]
    #[test]
    fn freminal_config_hard_linked_to_the_user_file_sees_what_is_saved() {
        let files = Files::new(None, Some(&theme_toml("mine")), None);
        fs::hard_link(files.user(), files.later()).expect("link");

        assert_the_saved_contents_are_used_both_times(&files);
    }

    /// The path to `path` from the working directory, which is not changed.
    #[cfg(unix)]
    fn from_here(path: &Path) -> PathBuf {
        let here = env::current_dir().expect("a working directory");
        let mut relative: PathBuf = here.components().skip(1).map(|_| "..").collect();
        relative.push(path.strip_prefix("/").expect("an absolute path"));
        relative
    }

    #[cfg(unix)]
    #[test]
    fn a_file_named_by_a_relative_path_is_reported_by_an_absolute_one() {
        let mut files = Files::new(None, Some(&theme_toml("mine")), Some(PRESET));
        let running = files.running();
        let relative = from_here(files.later());
        assert!(relative.is_relative() && relative.is_file(), "setup");
        files.candidates.freminal_config = Some(relative);

        let path = refused(files.check(&renamed(&running), &running));

        assert!(path.is_absolute(), "{path:?}");
    }

    #[test]
    fn a_user_file_that_is_not_there_yet_is_still_checked() {
        let files = Files::new(Some(&theme_toml("mine")), None, Some(PRESET));
        let running = files.running();
        assert!(
            !files.layers().contains(&files.user().to_path_buf()),
            "setup"
        );

        let result = files.check(&renamed(&running), &running);

        assert_eq!(refused(result), files.later());
    }

    #[test]
    fn the_system_file_is_named_when_it_is_the_one_that_would_not_load() {
        // Key bindings are merged action by action, and a user file with
        // none left has no section: the system file's bad one, which the user
        // file was overriding, applies again.
        let system = "[keybindings]\ncopy = \"no+such+key\"\n";
        let user = "[keybindings]\ncopy = \"Ctrl+Shift+C\"\n";
        let files = Files::new(Some(system), Some(user), None);
        let running = files.running();
        let mut new = running.clone();
        new.keybindings.overrides.clear();

        assert_eq!(refused(files.check(&new, &running)), files.system());

        // And with a later file that is harmless.
        fs::write(files.later(), "[font]\nsize = 14.0\n").expect("write");
        assert_eq!(refused(files.check(&new, &running)), files.system());
    }

    /// With the user file applied twice over, the second time must be with
    /// what is being saved too.
    fn assert_the_saved_contents_are_used_both_times(files: &Files) {
        let running = files.running();
        // The new preset names a theme the old contents do not define.
        let mut new = copied(&running);
        new.presets.by_name.insert(
            "new".to_owned(),
            Preset {
                dark_theme: Some("copy".to_owned()),
                ..Preset::default()
            },
        );

        assert!(matches!(files.check(&new, &running), Ok(NextStart::Loads)));
    }

    #[test]
    fn freminal_config_naming_the_user_file_sees_what_is_saved() {
        let mut files = Files::new(None, Some(&theme_toml("mine")), None);
        files.candidates.freminal_config = files.candidates.user.clone();

        assert_the_saved_contents_are_used_both_times(&files);
    }

    #[cfg(unix)]
    #[test]
    fn freminal_config_linking_to_the_user_file_sees_what_is_saved() {
        let files = Files::new(None, Some(&theme_toml("mine")), None);
        std::os::unix::fs::symlink(files.user(), files.later()).expect("link");

        assert_the_saved_contents_are_used_both_times(&files);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_user_file_that_is_not_there_yet_is_checked() {
        let files = Files::new(Some(&theme_toml("mine")), None, None);
        std::os::unix::fs::symlink(files.user(), files.later()).expect("link");
        let running = files.running();

        // Both layers will hold what is saved, which loads.
        assert!(matches!(
            files.check(&renamed(&running), &running),
            Ok(NextStart::Loads)
        ));
        assert_eq!(followed(files.later()), followed(files.user()));
    }

    #[test]
    fn files_that_are_broken_already_do_not_block_a_save() {
        let broken: [(&str, &[u8]); 3] = [
            ("a syntax error", b"[presets.work\n"),
            (
                "an unknown theme",
                b"[presets.work]\ndark_theme = \"gone\"\n",
            ),
            ("not readable as text", b"\xff\xfe"),
        ];
        for (what, contents) in broken {
            let files = Files::new(None, Some(&theme_toml("mine")), None);
            let running = files.running();
            fs::write(files.user(), "[font\n").expect("write");
            fs::write(files.later(), contents).expect("write");

            // Neither what the session runs nor what is there now loads.
            let result = files.check(&renamed(&running), &running);

            assert_eq!(already_broken(result), files.later(), "{what}");
        }
        // And one that is named but not there.
        let files = Files::new(None, Some(&theme_toml("mine")), None);
        let running = files.running();
        assert!(matches!(
            files.check(&renamed(&running), &running),
            Ok(NextStart::Loads)
        ));
    }

    #[test]
    fn a_user_file_broken_by_hand_does_not_switch_the_check_off() {
        let files = Files::new(None, Some(&theme_toml("mine")), Some(PRESET));
        let running = files.running();
        fs::write(files.user(), "[font\n").expect("write");

        let result = files.check(&renamed(&running), &running);

        assert_eq!(refused(result), files.later());
    }

    #[test]
    fn a_config_that_is_invalid_by_itself_is_left_to_the_save() {
        let files = Files::new(None, Some(&theme_toml("mine")), Some(PRESET));
        let running = files.running();
        let mut new = running.clone();
        new.font.size = 0.0;

        assert!(matches!(files.check(&new, &running), Ok(NextStart::Loads)));
    }

    #[test]
    fn without_candidates_nothing_is_refused() {
        let new = copied(&Config::default());

        let result = check_next_start(
            &new,
            &Config::default(),
            &ConfigLayerCandidates::default(),
            OtherFiles::MayBeBroken,
        );

        assert!(matches!(result, Ok(NextStart::Loads)));
    }

    /// Every edit against every pair of healthy other files: a save is
    /// refused exactly when the files it leaves would not load.
    #[test]
    fn a_save_is_refused_exactly_when_the_files_it_leaves_would_not_load() {
        let font = "[font]\nsize = 14.0\n";
        let their_theme = theme_toml("theirs");
        let others = [
            None,
            Some(font),
            Some(PRESET),
            Some(DARK_NAME),
            Some(&*their_theme),
        ];
        let edits: [fn(&Config) -> Config; 6] = [
            Config::clone,
            renamed,
            deleted,
            copied,
            |config| {
                let mut new = renamed(config);
                new.presets.by_name.clear();
                new
            },
            |config| {
                let mut new = config.clone();
                new.font.size = 20.0;
                new
            },
        ];
        let (mut saved, mut refusals) = (0, 0);
        for system in others {
            for later in others {
                for (at, edit) in edits.iter().enumerate() {
                    let user = theme_toml("mine");
                    let files = Files::new(system, Some(&user), later);
                    let Ok((running, _)) = load_config_layers(&files.layers()) else {
                        continue;
                    };
                    let new = edit(&running);
                    let verdict = files.check(&new, &running);
                    save_config(&new, Some(files.user())).expect("the config saves");

                    let loads = load_config_layers(&files.layers()).is_ok();

                    assert_eq!(
                        matches!(verdict, Ok(NextStart::Loads)),
                        loads,
                        "{system:?} {later:?} edit {at}"
                    );
                    if loads {
                        saved += 1;
                    } else {
                        refusals += 1;
                    }
                }
            }
        }
        assert!(saved > 20 && refusals > 5, "{saved} {refusals}");
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn discovery_keeps_the_candidates_and_resolves_none_for_a_given_path() {
        use super::test_env::{EnvVarGuard, lock_env};

        let dir = crate::test_temp::tempdir().expect("tempdir");
        let later = dir.path().join("later.toml");
        let _lock = lock_env();
        let _later = EnvVarGuard::set(FREMINAL_CONFIG_ENV, &later);
        let _home = EnvVarGuard::set("XDG_CONFIG_HOME", dir.path());

        let found = ConfigFiles::discover(None);
        let given = ConfigFiles::discover(Some(later.clone()));

        assert_eq!(found.candidates.freminal_config.as_deref(), Some(&*later));
        assert_eq!(
            found.candidates.user,
            Some(dir.path().join("freminal").join("config.toml"))
        );
        assert_eq!(found.candidates.system, system_config_path());
        assert_eq!(given.candidates, ConfigLayerCandidates::default());
        assert_eq!(given.layers, [later]);
    }
}
