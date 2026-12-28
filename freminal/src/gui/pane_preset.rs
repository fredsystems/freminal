// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a preset means to a pane: the theme and bell it shows once it runs,
//! and the shell, environment and command it is spawned with.
//!
//! A preset is never merged into the live `Config`. A pane keeps the preset's
//! name and what that name resolved to, and every place that would apply a
//! global setting to the pane asks [`PanePreset`] for the pane's answer.

use std::collections::HashMap;
use std::fmt;

use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::config::BellMode;
use freminal_common::layout::ResolvedLeaf;
use freminal_common::preset::{Preset, PresetsConfig};
use freminal_common::themes::{self, ThemePalette};

use super::effective_theme::EffectiveTheme;
use super::restored_session::LayoutSource;

/// What the panes of a window show where its committed theme is `committed`:
/// a theme being previewed stands in for the global palette, and the colour
/// scheme stays the committed one. A pane's preset still has the last word.
pub(super) fn previewing(
    committed: EffectiveTheme,
    preview: Option<&'static ThemePalette>,
) -> EffectiveTheme {
    EffectiveTheme {
        palette: preview.unwrap_or(committed.palette),
        ..committed
    }
}

/// The theme a push gives the panes of a window.
#[derive(Debug, Clone, Copy)]
pub(super) enum ThemePush {
    /// The theme the window shows, committed or [`previewing`]. A pane whose
    /// preset sets the theme for that scheme shows the preset's instead.
    Effective(EffectiveTheme),
    /// A theme being previewed. It stands in for the global palette, so a
    /// pane whose preset sets the theme for `scheme`, the window's committed
    /// colour scheme, is left as it is.
    Preview {
        palette: &'static ThemePalette,
        scheme: ColorScheme,
    },
}

/// The preset a pane was opened with, resolved. The default is no preset.
#[derive(Debug, Clone, Default)]
pub struct PanePreset {
    name: Option<String>,
    dark_theme: Option<&'static ThemePalette>,
    light_theme: Option<&'static ThemePalette>,
    bell: Option<BellMode>,
}

impl PanePreset {
    /// The preset called `name`. When there is none, the name is kept and
    /// nothing is overridden, so that a later [`Self::refresh`] with a config
    /// that has the preset brings it back.
    pub(super) fn named(name: &str, presets: &PresetsConfig) -> Self {
        let mut preset = Self {
            name: Some(name.to_owned()),
            ..Self::default()
        };
        preset.refresh(presets);
        preset
    }

    /// The preset's name, if the pane has one.
    pub(super) fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Resolve the same name again, against `presets`.
    pub(super) fn refresh(&mut self, presets: &PresetsConfig) {
        let preset = self.name.as_deref().and_then(|name| presets.get(name));
        let theme = |slug: Option<&String>| slug.and_then(|slug| themes::by_slug(slug));
        self.dark_theme = theme(preset.and_then(|p| p.dark_theme.as_ref()));
        self.light_theme = theme(preset.and_then(|p| p.light_theme.as_ref()));
        self.bell = preset.and_then(|p| p.bell);
    }

    /// The palette the preset sets for `scheme`, if it sets one.
    pub(super) const fn theme_for(&self, scheme: ColorScheme) -> Option<&'static ThemePalette> {
        match scheme {
            ColorScheme::Dark => self.dark_theme,
            ColorScheme::Light => self.light_theme,
        }
    }

    /// The palette the pane shows where the window shows `global`.
    pub(super) fn palette(&self, global: EffectiveTheme) -> &'static ThemePalette {
        self.theme_for(global.color_scheme)
            .unwrap_or(global.palette)
    }

    /// `global` with this pane's palette. The colour scheme a program is told
    /// is the window's whatever the preset.
    pub(super) fn theme(&self, global: EffectiveTheme) -> EffectiveTheme {
        EffectiveTheme {
            palette: self.palette(global),
            color_scheme: global.color_scheme,
        }
    }

    /// The palette `push` gives this pane, or `None` when the pane keeps the
    /// one it has.
    pub(super) fn pushed_palette(&self, push: ThemePush) -> Option<&'static ThemePalette> {
        match push {
            ThemePush::Effective(global) => Some(self.palette(global)),
            ThemePush::Preview { palette, scheme } => {
                self.theme_for(scheme).is_none().then_some(palette)
            }
        }
    }

    /// What the pane does on a bell where the global setting is `global`.
    pub(super) fn bell_mode(&self, global: BellMode) -> BellMode {
        self.bell.unwrap_or(global)
    }
}

/// What a pane is spawned with: a preset's shell, environment and command,
/// under the values a layout leaf has of its own.
///
/// `Debug` shows the names of the environment variables only: a value may be a
/// token or a password.
#[derive(Default)]
pub(super) struct PaneLaunch {
    shell: Option<String>,
    env: HashMap<String, String>,
    leaf_command: Option<String>,
    preset_command: Option<String>,
}

impl PaneLaunch {
    /// Combine `preset` with `leaf`, which a split does not have.
    ///
    /// The leaf's own shell and command win, and its environment is laid over
    /// the preset's key by key. An empty shell or command in the preset is
    /// the same as none.
    pub(super) fn new(preset: Option<&Preset>, leaf: Option<&ResolvedLeaf>) -> Self {
        let set = |value: Option<&String>| value.filter(|value| !value.is_empty()).cloned();
        let shell = leaf
            .and_then(|leaf| leaf.shell.clone())
            .or_else(|| set(preset.and_then(|p| p.shell.as_ref())));
        let mut env: HashMap<String, String> = preset
            .map(|p| {
                p.env
                    .vars()
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(leaf) = leaf {
            env.extend(
                leaf.env
                    .vars()
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone())),
            );
        }
        Self {
            shell,
            env,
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

    /// The command to type into the shell of a pane built from a layout read
    /// from `source`. A tab the user opens with a preset is asked for, as a
    /// library layout is.
    ///
    /// A restored session opens panes the user did not just ask for, so it
    /// types only what the layout file itself says, never a preset's command.
    pub(super) fn startup_command(&self, source: LayoutSource) -> Option<&str> {
        self.leaf_command.as_deref().or(match source {
            LayoutSource::Library => self.preset_command.as_deref(),
            LayoutSource::LastSession => None,
        })
    }
}

impl fmt::Debug for PaneLaunch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names: Vec<&String> = self.env.keys().collect();
        names.sort_unstable();
        f.debug_struct("PaneLaunch")
            .field("shell", &self.shell)
            .field("env_names", &names)
            .field("leaf_command", &self.leaf_command)
            .field("preset_command", &self.preset_command)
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
    pub(super) fn look_up(
        name: Option<&'a str>,
        presets: &PresetsConfig,
        leaf: Option<&ResolvedLeaf>,
    ) -> Self {
        let configured = name.and_then(|name| presets.get(name));
        Self {
            preset: name.map_or_else(PanePreset::default, |name| PanePreset::named(name, presets)),
            launch: PaneLaunch::new(configured, leaf),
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

    /// A preset with these themes and bell, and nothing to spawn with.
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
        let preset = PanePreset::named(name, &gui.config.presets);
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
    use freminal_common::config::{BellMode, Config, ThemeConfig};
    use freminal_common::layout::ResolvedLeaf;
    use freminal_common::preset::{Preset, PresetEnv};
    use freminal_common::term_name::{TermName, TermPlatform};
    use freminal_common::themes::{CATPPUCCIN_MOCHA, DRACULA};

    use super::test_support::{looks, with_presets};
    use super::{PaneLaunch, PanePreset, ThemePush};
    use crate::gui::effective_theme::EffectiveTheme;
    use crate::gui::restored_session::LayoutSource;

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
        let launch = PaneLaunch::new(Some(&spawning_preset()), Some(&leaf()));

        assert_eq!(launch.shell(), Some("/bin/preset-shell"));
        let env = launch.extra_env().expect("the preset sets variables");
        assert_eq!(env.len(), 3);
        assert_eq!(env["SHARED"], "from the preset");
        assert_eq!(
            launch.startup_command(LayoutSource::Library),
            Some("preset command")
        );
        assert_eq!(launch.startup_command(LayoutSource::LastSession), None);
    }

    #[test]
    fn a_split_takes_the_preset_without_a_leaf() {
        let launch = PaneLaunch::new(Some(&spawning_preset()), None);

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

        let launch = PaneLaunch::new(Some(&spawning_preset()), Some(&leaf));

        assert_eq!(launch.shell(), Some("/bin/leaf-shell"));
        let env = launch.extra_env().expect("variables");
        assert_eq!(env["SHARED"], "from the leaf");
        assert_eq!(env["LEAF_ONLY"], "leaf");
        assert_eq!(env["PRESET_ONLY"], "PRESET-SECRET");
        for source in [LayoutSource::Library, LayoutSource::LastSession] {
            assert_eq!(launch.startup_command(source), Some("leaf command"));
        }
    }

    #[test]
    fn an_empty_shell_or_command_in_a_preset_is_none() {
        let preset = Preset {
            shell: Some(String::new()),
            command: Some(String::new()),
            ..Preset::default()
        };

        let launch = PaneLaunch::new(Some(&preset), None);

        assert_eq!(launch.shell(), None);
        assert_eq!(launch.startup_command(LayoutSource::Library), None);
        assert_eq!(launch.extra_env(), None);
    }

    #[test]
    fn without_a_preset_only_the_values_of_the_leaf_are_used() {
        let launch = PaneLaunch::new(None, Some(&leaf()));

        assert_eq!(launch.shell(), None);
        assert_eq!(launch.extra_env(), None);
        assert_eq!(launch.startup_command(LayoutSource::Library), None);
    }

    #[test]
    fn a_term_in_the_preset_env_is_the_panes_term() {
        let launch = PaneLaunch::new(Some(&spawning_preset()), None);

        let term = TermName::resolve(
            &Config::default().shell,
            TermPlatform::current(),
            launch.extra_env(),
        );

        assert_eq!(term.as_str(), "preset-term");
    }

    #[test]
    fn debug_output_of_a_launch_shows_env_names_and_no_values() {
        let launch = PaneLaunch::new(Some(&spawning_preset()), None);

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
        let preset = PanePreset::named("dim", &config.presets);
        let dark = EffectiveTheme::resolve(&ThemeConfig::default(), ColorScheme::Dark);
        let light = EffectiveTheme {
            color_scheme: ColorScheme::Light,
            ..dark
        };

        assert_eq!(preset.palette(dark).name, DRACULA.name);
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
                .pushed_palette(ThemePush::Preview {
                    palette: &CATPPUCCIN_MOCHA,
                    scheme: ColorScheme::Dark,
                })
                .is_none()
        );
        assert!(
            preset
                .pushed_palette(ThemePush::Preview {
                    palette: &CATPPUCCIN_MOCHA,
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

        let mut preset = PanePreset::named("late", &empty.presets);
        assert_eq!(preset.name(), Some("late"));
        assert_eq!(preset.bell_mode(BellMode::Visual), BellMode::Visual);

        preset.refresh(&configured.presets);
        assert_eq!(preset.bell_mode(BellMode::Visual), BellMode::None);

        preset.refresh(&empty.presets);
        assert_eq!(preset.name(), Some("late"));
        assert_eq!(preset.bell_mode(BellMode::Visual), BellMode::Visual);
    }
}
