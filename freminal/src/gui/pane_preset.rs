// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a preset means to a pane: the theme, bell and ligature mode it has
//! once it runs, and the shell, environment and command it is spawned with.
//!
//! A preset is never merged into the live `Config`. A pane keeps the preset's
//! name and what that name resolved to, and every place that would apply a
//! global setting to the pane asks [`PanePreset`] for the pane's answer.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::config::{BellMode, Config};
use freminal_common::layout::ResolvedLeaf;
use freminal_common::preset::{HiddenValue, Preset};
use freminal_common::term_name::{TermName, TermPlatform};
use freminal_common::themes::SharedTheme;

use super::effective_theme::EffectiveTheme;
use super::ligature_shaping::LigatureShaping;
use super::restored_session::LayoutOpening;
use super::visual_preview::PreviewedTheme;

/// What the panes of a window show where its committed theme is `committed`
/// and the operating system prefers `os_preference`: what is being previewed
/// stands in for the global palette, and the colour scheme stays the committed
/// one. A pane's preset still has the last word.
pub(super) fn previewing(
    committed: EffectiveTheme,
    preview: Option<&PreviewedTheme>,
    os_preference: ColorScheme,
) -> EffectiveTheme {
    EffectiveTheme {
        palette: preview.map_or(committed.palette, |preview| {
            preview.palette(os_preference).clone()
        }),
        ..committed
    }
}

/// The theme a push gives the panes of a window.
#[derive(Debug, Clone)]
pub(super) enum ThemePush {
    /// The theme the window shows, committed or [`previewing`]. A pane whose
    /// preset sets the theme for that scheme shows the preset's instead.
    Effective(EffectiveTheme),
    /// A theme being previewed. It stands in for the global palette, so a
    /// pane whose preset sets the theme for `scheme`, the window's committed
    /// colour scheme, is left as it is.
    Preview {
        palette: SharedTheme,
        scheme: ColorScheme,
    },
}

/// The preset a pane was opened with, resolved. The default is no preset.
#[derive(Debug, Clone, Default)]
pub struct PanePreset {
    name: Option<String>,
    dark_theme: Option<SharedTheme>,
    light_theme: Option<SharedTheme>,
    bell: Option<BellMode>,
    ligatures: Option<LigatureShaping>,
}

impl PanePreset {
    /// The preset called `name`. When there is none, the name is kept and
    /// nothing is overridden, so that a later [`Self::refresh`] with a config
    /// that has the preset brings it back.
    pub(super) fn named(name: &str, config: &Config) -> Self {
        let mut preset = Self {
            name: Some(name.to_owned()),
            ..Self::default()
        };
        preset.refresh(config);
        preset
    }

    /// The preset's name, if the pane has one.
    pub(super) fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Resolve the same name again, against `config`'s presets and themes.
    pub(super) fn refresh(&mut self, config: &Config) {
        let preset = self
            .name
            .as_deref()
            .and_then(|name| config.presets.get(name));
        let theme =
            |name: Option<&String>| name.and_then(|name| config.custom_themes.resolve(name));
        self.dark_theme = theme(preset.and_then(|p| p.dark_theme.as_ref()));
        self.light_theme = theme(preset.and_then(|p| p.light_theme.as_ref()));
        self.bell = preset.and_then(|p| p.bell);
        self.ligatures = preset.and_then(LigatureShaping::from_preset);
    }

    /// The palette the preset sets for `scheme`, if it sets one.
    pub(super) const fn theme_for(&self, scheme: ColorScheme) -> Option<&SharedTheme> {
        match scheme {
            ColorScheme::Dark => self.dark_theme.as_ref(),
            ColorScheme::Light => self.light_theme.as_ref(),
        }
    }

    /// The palette the pane shows where the window shows `global`.
    pub(super) fn palette(&self, global: EffectiveTheme) -> SharedTheme {
        self.theme_for(global.color_scheme)
            .cloned()
            .unwrap_or(global.palette)
    }

    /// `global` with this pane's palette. The colour scheme a program is told
    /// is the window's whatever the preset.
    pub(super) fn theme(&self, global: EffectiveTheme) -> EffectiveTheme {
        EffectiveTheme {
            color_scheme: global.color_scheme,
            palette: self.palette(global),
        }
    }

    /// The palette `push` gives this pane, or `None` when the pane keeps the
    /// one it has.
    pub(super) fn pushed_palette(&self, push: &ThemePush) -> Option<SharedTheme> {
        match push {
            ThemePush::Effective(global) => Some(
                self.theme_for(global.color_scheme)
                    .unwrap_or(&global.palette)
                    .clone(),
            ),
            ThemePush::Preview { palette, scheme } => {
                self.theme_for(*scheme).is_none().then(|| palette.clone())
            }
        }
    }

    /// What the pane does on a bell where the global setting is `global`.
    pub(super) fn bell_mode(&self, global: BellMode) -> BellMode {
        self.bell.unwrap_or(global)
    }

    /// The ligature mode the pane's text is shaped in where the global setting
    /// is `global`.
    pub(super) fn ligatures(&self, global: LigatureShaping) -> LigatureShaping {
        self.ligatures.unwrap_or(global)
    }
}

/// Variables by the name the platform knows each by, to the spelling and value
/// that name has.
type EnvByName<'a> = BTreeMap<String, (&'a str, &'a str)>;

/// The variables of one table of names to values, at most one for each name as
/// `platform` compares names: Windows ignores their case. Of several
/// spellings the one that sorts first is kept, so capitals before small
/// letters.
///
/// An empty `TERM` is left out, as it is wherever `TERM` is read, so that it
/// hides nothing under it.
fn env_by_name(platform: TermPlatform, vars: &BTreeMap<String, String>) -> EnvByName<'_> {
    let mut by_name = EnvByName::new();
    for (name, value) in vars {
        if value.is_empty() && TermName::is_env_key(platform, name) {
            continue;
        }
        let known_as = match platform {
            // The folding the PTY layer applies to names on Windows.
            TermPlatform::Windows => name.to_lowercase(),
            TermPlatform::Other => name.clone(),
        };
        by_name.entry(known_as).or_insert((name, value));
    }
    by_name
}

/// What a pane is spawned with: a preset's shell, environment and command,
/// under the values a layout leaf has of its own.
///
/// `Debug` shows the names of the environment variables and whether a command
/// is set: a value or a command may hold a token or a password.
#[derive(Default)]
pub(super) struct PaneLaunch {
    shell: Option<String>,
    env: HashMap<String, String>,
    leaf_command: Option<String>,
    preset_command: Option<String>,
}

impl PaneLaunch {
    /// Combine `preset` with `leaf`, which a split does not have, for a pane
    /// on `platform`.
    ///
    /// The leaf's own shell and command win, and its environment is laid over
    /// the preset's name by name (see [`env_by_name`]). An empty shell is the
    /// same as none, and so is an empty command in the preset.
    pub(super) fn new(
        platform: TermPlatform,
        preset: Option<&Preset>,
        leaf: Option<&ResolvedLeaf>,
    ) -> Self {
        let set = |value: Option<&String>| value.filter(|value| !value.is_empty()).cloned();
        let shell = set(leaf.and_then(|leaf| leaf.shell.as_ref()))
            .or_else(|| set(preset.and_then(|p| p.shell.as_ref())));
        let mut env = preset
            .map(|p| env_by_name(platform, p.env.vars()))
            .unwrap_or_default();
        if let Some(leaf) = leaf {
            env.extend(env_by_name(platform, leaf.env.vars()));
        }
        Self {
            shell,
            env: env
                .into_values()
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect(),
            leaf_command: leaf.and_then(|leaf| leaf.command.clone()),
            preset_command: set(preset.and_then(|p| p.command.as_ref())),
        }
    }

    /// The shell to start instead of the configured one.
    pub(super) fn shell(&self) -> Option<&str> {
        self.shell.as_deref()
    }

    /// The variables to add to the child's environment, if there are any.
    pub(super) fn extra_env(&self) -> Option<&HashMap<String, String>> {
        (!self.env.is_empty()).then_some(&self.env)
    }

    /// The command to type into the shell of a pane of a layout opened as
    /// `opening`. A tab the user opens with a preset is asked for, as a layout
    /// they open is.
    ///
    /// A session restored at startup opens panes the user did not just ask
    /// for, so it types only what the layout file itself says, never a
    /// preset's command.
    pub(super) fn startup_command(&self, opening: LayoutOpening) -> Option<&str> {
        self.leaf_command.as_deref().or(match opening {
            LayoutOpening::Requested => self.preset_command.as_deref(),
            LayoutOpening::StartupRestore => None,
        })
    }
}

impl fmt::Debug for PaneLaunch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Taken apart in full, so that a new field cannot be left out.
        let Self {
            shell,
            env,
            leaf_command,
            preset_command,
        } = self;
        let mut names: Vec<&String> = env.keys().collect();
        names.sort_unstable();
        f.debug_struct("PaneLaunch")
            .field("shell", shell)
            .field("env_names", &names)
            .field("leaf_command", &HiddenValue(leaf_command.as_deref()))
            .field("preset_command", &HiddenValue(preset_command.as_deref()))
            .finish()
    }
}

/// A preset looked up once, for everything a new pane takes from it.
#[derive(Debug)]
pub(super) struct PresetForPane<'a> {
    /// What the pane keeps.
    pub(super) preset: PanePreset,
    /// What the pane is spawned with.
    pub(super) launch: PaneLaunch,
    /// The name asked for, when the config has no preset of that name.
    pub(super) unconfigured: Option<&'a str>,
}

impl<'a> PresetForPane<'a> {
    /// The preset called `name`, if a pane is to have one, under `leaf`'s own
    /// values (see [`PaneLaunch::new`]).
    ///
    /// An empty name is the same as none. No preset can be called that, as the
    /// config refuses a blank name.
    pub(super) fn look_up(
        name: Option<&'a str>,
        config: &Config,
        leaf: Option<&ResolvedLeaf>,
    ) -> Self {
        let name = name.filter(|name| !name.is_empty());
        let configured = name.and_then(|name| config.presets.get(name));
        Self {
            preset: name.map_or_else(PanePreset::default, |name| PanePreset::named(name, config)),
            launch: PaneLaunch::new(TermPlatform::current(), configured, leaf),
            unconfigured: name.filter(|_| configured.is_none()),
        }
    }
}

/// Fixtures for the tests of everything a preset changes about a pane.
#[cfg(test)]
pub(super) mod test_support {
    use crossbeam_channel::Receiver;
    use freminal_common::config::{BellMode, Config};
    use freminal_common::preset::Preset;
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_windowing::WindowId;

    use super::PanePreset;
    use crate::gui::FreminalGui;
    use crate::gui::panes::PaneId;
    use crate::gui::test_support::pane_mut;

    /// A preset with these themes and bell, ligatures unset, and nothing to
    /// spawn with.
    pub(in crate::gui) fn looks(
        dark: Option<&str>,
        light: Option<&str>,
        bell: Option<BellMode>,
    ) -> Preset {
        Preset {
            dark_theme: dark.map(str::to_owned),
            light_theme: light.map(str::to_owned),
            bell,
            ..Preset::default()
        }
    }

    /// `config` with exactly these presets.
    pub(in crate::gui) fn with_presets(mut config: Config, presets: &[(&str, Preset)]) -> Config {
        config.presets.by_name = presets
            .iter()
            .map(|(name, preset)| ((*name).to_owned(), preset.clone()))
            .collect();
        config
    }

    /// Open the pane `pane_id` of `window_id` with the preset `name` of the
    /// app's config.
    pub(in crate::gui) fn give_preset(
        gui: &mut FreminalGui,
        window_id: WindowId,
        pane_id: PaneId,
        name: &str,
    ) {
        let preset = PanePreset::named(name, &gui.config);
        pane_mut(gui, window_id, pane_id).preset = preset;
    }

    /// The theme and colour-scheme events waiting on `rx`, in order, as
    /// `theme <name>` and `scheme <scheme>`.
    pub(in crate::gui) fn theme_events(rx: &Receiver<InputEvent>) -> Vec<String> {
        rx.try_iter()
            .filter_map(|event| match event {
                InputEvent::ThemeChange(palette) => Some(format!("theme {}", palette.name)),
                InputEvent::ColorSchemeUpdate(scheme) => Some(format!("scheme {scheme:?}")),
                _ => None,
            })
            .collect()
    }

    /// A path to `/bin/sh` that only the caller has, so that a pane started
    /// with it can be told from one started with any other shell. The link
    /// lives as long as the returned directory.
    #[cfg(unix)]
    pub(in crate::gui) fn private_shell() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("sh");
        std::os::unix::fs::symlink("/bin/sh", &path).expect("link to the shell");
        let path = path.to_str().expect("a UTF-8 temporary path").to_owned();
        (dir, path)
    }

    /// Ask the shell of the pane behind `input_tx` for its `TERM` and the
    /// variables named, each `name=value` or `name=` when unset, joined by
    /// `|`. Everything typed into the pane before this has run by the time it
    /// returns.
    #[cfg(unix)]
    pub(in crate::gui) fn ask_shell(
        input_tx: &crossbeam_channel::Sender<InputEvent>,
        names: &[&str],
    ) -> String {
        let dir = tempfile::tempdir().expect("tempdir");
        let answer = dir.path().join("answer");
        let format = "%s|".repeat(names.len() + 1);
        let mut values = String::new();
        for name in names {
            for part in [" \"", name, "=$", name, "\""] {
                values.push_str(part);
            }
        }
        let command = format!(
            "printf '{format}end' \"TERM=$TERM\"{values} > '{}'\n",
            answer.display()
        );
        input_tx
            .send(InputEvent::Key(command.into_bytes()))
            .expect("the pane takes input");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if let Ok(text) = std::fs::read_to_string(&answer)
                && let Some(answered) = text.strip_suffix("|end")
            {
                return answered.to_owned();
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the shell never answered"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::config::{BellMode, Config};
    use freminal_common::layout::ResolvedLeaf;
    use freminal_common::preset::{Preset, PresetEnv};
    use freminal_common::term_name::{TermName, TermPlatform};
    use freminal_common::themes::{CATPPUCCIN_MOCHA, DRACULA};

    use super::test_support::{looks, with_presets};
    use super::{PaneLaunch, PanePreset, ThemePush};
    use crate::gui::effective_theme::EffectiveTheme;
    use crate::gui::ligature_shaping::LigatureShaping;
    use crate::gui::restored_session::LayoutOpening;

    fn spawning_preset() -> Preset {
        Preset {
            shell: Some("/bin/preset-shell".to_owned()),
            command: Some("preset command".to_owned()),
            env: PresetEnv::new(BTreeMap::from([
                ("SHARED".to_owned(), "from the preset".to_owned()),
                ("PRESET_ONLY".to_owned(), "PRESET-SECRET".to_owned()),
                ("TERM".to_owned(), "preset-term".to_owned()),
            ])),
            ..Preset::default()
        }
    }

    fn leaf() -> ResolvedLeaf {
        ResolvedLeaf {
            id: "main".to_owned(),
            directory: None,
            command: None,
            shell: None,
            env: PresetEnv::default(),
            preset: None,
            title: None,
            active: false,
        }
    }

    #[test]
    fn a_preset_alone_supplies_the_shell_env_and_command() {
        let launch = PaneLaunch::new(
            TermPlatform::current(),
            Some(&spawning_preset()),
            Some(&leaf()),
        );

        assert_eq!(launch.shell(), Some("/bin/preset-shell"));
        let env = launch.extra_env().expect("the preset sets variables");
        assert_eq!(env.len(), 3);
        assert_eq!(env["SHARED"], "from the preset");
        assert_eq!(
            launch.startup_command(LayoutOpening::Requested),
            Some("preset command")
        );
        assert_eq!(launch.startup_command(LayoutOpening::StartupRestore), None);
    }

    #[test]
    fn a_split_takes_the_preset_without_a_leaf() {
        let launch = PaneLaunch::new(TermPlatform::current(), Some(&spawning_preset()), None);

        assert_eq!(launch.shell(), Some("/bin/preset-shell"));
        assert_eq!(launch.extra_env().map(HashMap::len), Some(3));
    }

    #[test]
    fn a_leaf_overrides_the_presets_shell_command_and_env_keys() {
        let leaf = ResolvedLeaf {
            shell: Some("/bin/leaf-shell".to_owned()),
            command: Some("leaf command".to_owned()),
            env: PresetEnv::new(BTreeMap::from([
                ("SHARED".to_owned(), "from the leaf".to_owned()),
                ("LEAF_ONLY".to_owned(), "leaf".to_owned()),
            ])),
            ..leaf()
        };

        let launch = PaneLaunch::new(
            TermPlatform::current(),
            Some(&spawning_preset()),
            Some(&leaf),
        );

        assert_eq!(launch.shell(), Some("/bin/leaf-shell"));
        let env = launch.extra_env().expect("variables");
        assert_eq!(env["SHARED"], "from the leaf");
        assert_eq!(env["LEAF_ONLY"], "leaf");
        assert_eq!(env["PRESET_ONLY"], "PRESET-SECRET");
        for opening in [LayoutOpening::Requested, LayoutOpening::StartupRestore] {
            assert_eq!(launch.startup_command(opening), Some("leaf command"));
        }
    }

    #[test]
    fn an_empty_shell_or_command_in_a_preset_is_none() {
        let preset = Preset {
            shell: Some(String::new()),
            command: Some(String::new()),
            ..Preset::default()
        };

        let launch = PaneLaunch::new(TermPlatform::current(), Some(&preset), None);

        assert_eq!(launch.shell(), None);
        assert_eq!(launch.startup_command(LayoutOpening::Requested), None);
        assert_eq!(launch.extra_env(), None);
    }

    #[test]
    fn without_a_preset_only_the_values_of_the_leaf_are_used() {
        let launch = PaneLaunch::new(TermPlatform::current(), None, Some(&leaf()));

        assert_eq!(launch.shell(), None);
        assert_eq!(launch.extra_env(), None);
        assert_eq!(launch.startup_command(LayoutOpening::Requested), None);
    }

    #[test]
    fn a_term_in_the_preset_env_is_the_panes_term() {
        let launch = PaneLaunch::new(TermPlatform::current(), Some(&spawning_preset()), None);

        let term = TermName::resolve(
            &Config::default().shell,
            TermPlatform::current(),
            launch.extra_env(),
        );

        assert_eq!(term.as_str(), "preset-term");
    }

    #[test]
    fn debug_output_of_a_launch_shows_env_names_and_no_values() {
        let launch = PaneLaunch::new(TermPlatform::current(), Some(&spawning_preset()), None);

        for shown in [format!("{launch:?}"), format!("{launch:#?}")] {
            assert!(shown.contains("PRESET_ONLY"), "{shown}");
            assert!(!shown.contains("PRESET-SECRET"), "{shown}");
            assert!(!shown.contains("from the preset"), "{shown}");
        }
    }

    #[test]
    fn a_preset_overrides_only_what_it_sets() {
        let config = with_presets(
            Config::default(),
            &[("dim", looks(Some("dracula"), None, Some(BellMode::None)))],
        );
        let preset = PanePreset::named("dim", &config);
        let dark = EffectiveTheme::resolve(&Config::default(), ColorScheme::Dark);
        let light = EffectiveTheme {
            color_scheme: ColorScheme::Light,
            ..dark.clone()
        };

        assert_eq!(preset.palette(dark.clone()).name, DRACULA.name);
        assert_eq!(preset.palette(light).name, CATPPUCCIN_MOCHA.name);
        assert_eq!(preset.bell_mode(BellMode::Both), BellMode::None);
        assert_eq!(
            PanePreset::default().palette(dark).name,
            CATPPUCCIN_MOCHA.name
        );
        assert_eq!(
            PanePreset::default().bell_mode(BellMode::Both),
            BellMode::Both
        );
        assert!(
            preset
                .pushed_palette(&ThemePush::Preview {
                    palette: (&CATPPUCCIN_MOCHA).into(),
                    scheme: ColorScheme::Dark,
                })
                .is_none()
        );
        assert!(
            preset
                .pushed_palette(&ThemePush::Preview {
                    palette: (&CATPPUCCIN_MOCHA).into(),
                    scheme: ColorScheme::Light,
                })
                .is_some()
        );
    }

    #[test]
    fn an_unconfigured_preset_keeps_its_name_and_comes_back_with_the_config() {
        let empty = Config::default();
        let configured = with_presets(
            Config::default(),
            &[("late", looks(None, None, Some(BellMode::None)))],
        );

        let mut preset = PanePreset::named("late", &empty);
        assert_eq!(preset.name(), Some("late"));
        assert_eq!(preset.bell_mode(BellMode::Visual), BellMode::Visual);

        preset.refresh(&configured);
        assert_eq!(preset.bell_mode(BellMode::Visual), BellMode::None);

        preset.refresh(&empty);
        assert_eq!(preset.name(), Some("late"));
        assert_eq!(preset.bell_mode(BellMode::Visual), BellMode::Visual);
    }

    const BOTH_MODES: [LigatureShaping; 2] = [LigatureShaping::Enabled, LigatureShaping::Disabled];

    #[test]
    fn a_presets_ligatures_override_either_global_mode_and_unset_follows_it() {
        for (key, own) in [
            (Some(true), Some(LigatureShaping::Enabled)),
            (Some(false), Some(LigatureShaping::Disabled)),
            (None, None),
        ] {
            let config = with_presets(
                Config::default(),
                &[(
                    "work",
                    Preset {
                        ligatures: key,
                        ..Preset::default()
                    },
                )],
            );
            let preset = PanePreset::named("work", &config);

            for global in BOTH_MODES {
                assert_eq!(preset.ligatures(global), own.unwrap_or(global), "{key:?}");
                assert_eq!(PanePreset::default().ligatures(global), global);
            }
        }
    }

    #[test]
    fn a_refresh_takes_the_changed_ligatures_and_a_removed_preset_has_none() {
        let with_ligatures = |on| {
            with_presets(
                Config::default(),
                &[(
                    "work",
                    Preset {
                        ligatures: Some(on),
                        ..Preset::default()
                    },
                )],
            )
        };
        let mut preset = PanePreset::named("work", &with_ligatures(false));
        assert_eq!(
            preset.ligatures(LigatureShaping::Enabled),
            LigatureShaping::Disabled
        );

        preset.refresh(&with_ligatures(true));
        assert_eq!(
            preset.ligatures(LigatureShaping::Disabled),
            LigatureShaping::Enabled
        );

        preset.refresh(&Config::default());
        for global in BOTH_MODES {
            assert_eq!(preset.ligatures(global), global);
        }
    }

    fn vars(pairs: &[(&str, &str)]) -> PresetEnv {
        PresetEnv::new(
            pairs
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
        )
    }

    fn pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    /// The variables, in name order, that a preset with `preset` and a leaf
    /// with `leaf_env` give a pane on `platform`.
    fn merged(
        platform: TermPlatform,
        preset: &[(&str, &str)],
        leaf_env: &[(&str, &str)],
    ) -> Vec<(String, String)> {
        let preset = Preset {
            env: vars(preset),
            ..Preset::default()
        };
        let leaf = ResolvedLeaf {
            env: vars(leaf_env),
            ..leaf()
        };
        let launch = PaneLaunch::new(platform, Some(&preset), Some(&leaf));
        let mut env: Vec<_> = launch
            .extra_env()
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        env.sort_unstable();
        env
    }

    #[test]
    fn on_windows_the_panes_variable_beats_the_presets_in_any_case() {
        let windows = TermPlatform::Windows;

        assert_eq!(
            merged(windows, &[("PATH", "preset")], &[("Path", "pane")]),
            pairs(&[("Path", "pane")])
        );
        assert_eq!(
            merged(windows, &[("Path", "preset")], &[("PATH", "pane")]),
            pairs(&[("PATH", "pane")])
        );
        assert_eq!(
            merged(
                windows,
                &[("path", "preset"), ("Other", "kept")],
                &[("PATH", "pane")]
            ),
            pairs(&[("Other", "kept"), ("PATH", "pane")])
        );
    }

    #[test]
    fn on_windows_the_first_spelling_of_one_table_wins() {
        let windows = TermPlatform::Windows;
        let table: &[(&str, &str)] = &[("path", "small"), ("Path", "mixed"), ("PATH", "capitals")];

        assert_eq!(merged(windows, table, &[]), pairs(&[("PATH", "capitals")]));
        assert_eq!(merged(windows, &[], table), pairs(&[("PATH", "capitals")]));
        assert_eq!(
            merged(windows, &[], &table[..2]),
            pairs(&[("Path", "mixed")])
        );
    }

    #[test]
    fn off_windows_names_that_differ_in_case_are_different_variables() {
        assert_eq!(
            merged(
                TermPlatform::Other,
                &[("PATH", "preset"), ("path", "small")],
                &[("Path", "pane")]
            ),
            pairs(&[("PATH", "preset"), ("Path", "pane"), ("path", "small")])
        );
    }

    #[test]
    fn an_empty_term_in_a_leaf_does_not_hide_the_presets() {
        for platform in [TermPlatform::Other, TermPlatform::Windows] {
            assert_eq!(
                merged(platform, &[("TERM", "preset-term")], &[("TERM", "")]),
                pairs(&[("TERM", "preset-term")]),
                "{platform:?}"
            );
        }
        let windows = TermPlatform::Windows;
        assert_eq!(
            merged(windows, &[("TERM", "preset-term")], &[("Term", "")]),
            pairs(&[("TERM", "preset-term")])
        );
        assert_eq!(
            merged(windows, &[], &[("TERM", ""), ("term", "small")]),
            pairs(&[("term", "small")])
        );
    }

    /// Only an empty `TERM` is ignored: an empty value of any other variable
    /// is a value.
    #[test]
    fn an_empty_variable_other_than_term_replaces_the_presets() {
        assert_eq!(
            merged(TermPlatform::Other, &[("A", "preset")], &[("A", "")]),
            pairs(&[("A", "")])
        );
    }

    #[test]
    fn an_empty_shell_in_a_leaf_leaves_the_presets() {
        let empty = ResolvedLeaf {
            shell: Some(String::new()),
            ..leaf()
        };
        let platform = TermPlatform::current();

        let launch = PaneLaunch::new(platform, Some(&spawning_preset()), Some(&empty));
        assert_eq!(launch.shell(), Some("/bin/preset-shell"));
        let launch = PaneLaunch::new(platform, None, Some(&empty));
        assert_eq!(launch.shell(), None);
    }

    #[test]
    fn debug_output_of_a_launch_shows_that_a_command_is_set_and_no_command() {
        let leaf = ResolvedLeaf {
            command: Some("LEAF-SECRET".to_owned()),
            ..leaf()
        };
        let preset = Preset {
            command: Some("PRESET-COMMAND-SECRET".to_owned()),
            ..spawning_preset()
        };
        let launch = PaneLaunch::new(TermPlatform::current(), Some(&preset), Some(&leaf));

        let shown = format!("{launch:?}");

        assert!(!shown.contains("SECRET"), "{shown}");
        assert!(shown.contains("leaf_command: Some(<hidden>)"), "{shown}");
        assert!(shown.contains("preset_command: Some(<hidden>)"), "{shown}");
        assert!(shown.contains("/bin/preset-shell"), "{shown}");
    }
}
