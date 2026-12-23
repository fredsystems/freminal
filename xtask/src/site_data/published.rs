// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The published-text rules applied to the whole bundle.
//!
//! Everything in the bundle is shown to readers, and much of it is free text
//! written in source files by people thinking about the code: a doc comment
//! becomes a configuration description, a clap help string becomes the
//! command-line reference. The same checks the changelog and the
//! escape-sequence reference apply to their text (no reference to an internal
//! planning document, no stray HTML tag) are run here over every free-text
//! field the bundle exports, so a problem is caught where the text is
//! published and not only where it happens to be checked at its source.
//!
//! Every problem is collected, so one run lists them all, each naming the file
//! of the bundle and the field.

use super::{docs::Doc, output};
use crate::published_text::{text_problems, PublishedText};

/// The parts of the bundle that carry free text, as built.
pub(super) struct Parts<'a> {
    /// The user documentation pages.
    pub docs: &'a [Doc],
    /// The configuration reference.
    pub config: &'a output::ConfigFile,
    /// The command-line reference.
    pub cli: &'a output::Cli,
    /// The keybindings reference.
    pub keybindings: &'a [output::Keybinding],
    /// The themes.
    pub themes: &'a [output::Theme],
}

/// Every published-text problem in `parts`. Each message names the file of the
/// bundle and the field it was found in, as the checks quote the field.
pub(super) fn published_problems(parts: &Parts<'_>, published: &PublishedText) -> Vec<String> {
    let mut problems = Vec::new();
    let mut check = |field: String, text: &str| {
        problems.extend(text_problems(&field, text, published));
    };

    for doc in parts.docs {
        let file = format!("docs/{}", doc.name);
        check(format!("{file} title"), &doc.title);
        check(format!("{file} description"), &doc.description);
        check(format!("{file} body"), &doc.body);
    }
    for section in &parts.config.sections {
        check(
            format!("config.json: [{}] description", section.key),
            &section.description,
        );
        for option in &section.options {
            let name = format!("{}.{}", section.key, option.key);
            check(
                format!("config.json: {name} description"),
                &option.description,
            );
            for value in &option.values {
                check(
                    format!("config.json: {name} value {:?} description", value.value),
                    &value.description,
                );
            }
        }
    }
    check("cli.json: about".to_owned(), &parts.cli.about);
    for arg in &parts.cli.args {
        let name = arg
            .long
            .as_deref()
            .map(|long| format!("--{long}"))
            .or_else(|| arg.short.as_deref().map(|short| format!("-{short}")))
            .or_else(|| arg.value_name.clone())
            .unwrap_or_default();
        check(format!("cli.json: {name} help"), &arg.help);
    }
    for keybinding in parts.keybindings {
        check(
            format!("keybindings.json: {} label", keybinding.action),
            &keybinding.label,
        );
        check(
            format!("keybindings.json: {} description", keybinding.action),
            &keybinding.description,
        );
    }
    for theme in parts.themes {
        check(format!("themes.json: {} name", theme.slug), &theme.name);
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn published() -> PublishedText {
        PublishedText::new().unwrap()
    }

    fn config_with_description(description: &str) -> output::ConfigFile {
        output::ConfigFile {
            sections: vec![output::ConfigSection {
                key: "font".to_owned(),
                description: "The font.".to_owned(),
                options: vec![output::ConfigOption {
                    key: "size".to_owned(),
                    kind: "float".to_owned(),
                    default: Some("12.0".to_owned()),
                    description: description.to_owned(),
                    values: vec![output::ConfigValue {
                        value: "big".to_owned(),
                        description: "Large.".to_owned(),
                    }],
                    deprecated: false,
                    settings: Vec::new(),
                    home_manager: None,
                    since: "0.1.0".to_owned(),
                }],
                home_manager: None,
            }],
        }
    }

    fn clean_cli() -> output::Cli {
        output::Cli {
            name: "freminal".to_owned(),
            about: "A terminal.".to_owned(),
            args: vec![output::CliArg {
                long: Some("layout".to_owned()),
                short: None,
                value_name: Some("LAYOUT".to_owned()),
                help: "Layout to load.".to_owned(),
                default: None,
                possible_values: Vec::new(),
            }],
        }
    }

    fn problems(parts: &Parts<'_>) -> Vec<String> {
        published_problems(parts, &published())
    }

    #[test]
    fn a_config_description_with_a_task_reference_is_reported_with_its_file_and_field() {
        let config = config_with_description("The size. See Task 123 for why.");
        let cli = clean_cli();
        let parts = Parts {
            docs: &[],
            config: &config,
            cli: &cli,
            keybindings: &[],
            themes: &[],
        };

        let found = problems(&parts);

        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].starts_with("`config.json: font.size description` "),
            "{found:?}"
        );
        assert!(found[0].contains("internal planning document"), "{found:?}");
    }

    #[test]
    fn every_kind_of_field_is_checked_and_named() {
        let mut config = config_with_description("Fine.");
        config.sections[0].description = "Section, see PLAN_VERSION_999_9.".to_owned();
        config.sections[0].options[0].values[0].description = "Value <b>bold</b>.".to_owned();
        let mut cli = clean_cli();
        cli.about = "About Task 5.".to_owned();
        cli.args[0].help = "Help <tag>.".to_owned();
        let keybindings = vec![output::Keybinding {
            action: "new_tab".to_owned(),
            label: "Label Task 1".to_owned(),
            description: "Described in MASTER_PLAN.".to_owned(),
            defaults: Vec::new(),
        }];
        let themes = vec![output::Theme {
            slug: "odd".to_owned(),
            name: "Theme Task 9".to_owned(),
            default: false,
            foreground: String::new(),
            background: String::new(),
            cursor: String::new(),
            cursor_text: String::new(),
            selection_bg: String::new(),
            selection_fg: String::new(),
            ansi: Vec::new(),
        }];
        let docs = vec![Doc {
            name: "install.md".to_owned(),
            title: "Install Task 2".to_owned(),
            description: "Fine.".to_owned(),
            body: "Body with <div>.\n".to_owned(),
            bytes: Vec::new(),
        }];
        let parts = Parts {
            docs: &docs,
            config: &config,
            cli: &cli,
            keybindings: &keybindings,
            themes: &themes,
        };

        let found = problems(&parts).join("\n");

        for expected in [
            "docs/install.md title",
            "docs/install.md body",
            "config.json: [font] description",
            "config.json: font.size value \"big\" description",
            "cli.json: about",
            "cli.json: --layout help",
            "keybindings.json: new_tab label",
            "keybindings.json: new_tab description",
            "themes.json: odd name",
        ] {
            assert!(found.contains(expected), "{expected} not in:\n{found}");
        }
    }

    #[test]
    fn clean_text_passes_and_code_spans_may_hold_tags() {
        let mut config =
            config_with_description("Use `<name>` as the size; 0.13.2 and 24.04 are fine.");
        config.sections[0].description = "Fine.".to_owned();
        let cli = clean_cli();
        let parts = Parts {
            docs: &[],
            config: &config,
            cli: &cli,
            keybindings: &[],
            themes: &[],
        };

        assert_eq!(problems(&parts), Vec::<String>::new());
    }
}
