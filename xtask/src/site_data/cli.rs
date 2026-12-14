// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cli.json`: the command-line reference.
//!
//! Read from the `clap` definition of [`freminal_common::args::Args`], the
//! command the `freminal` binary parses, so the reference lists the options
//! the program accepts and says what its own `--help` says.

use clap::{Arg, Command, CommandFactory};
use freminal_common::args::Args;

use super::output;

/// The reference for the `freminal` command line.
pub(super) fn cli() -> output::Cli {
    describe(&Args::command())
}

/// `command` as its published shape: its options in declaration order,
/// without the ones marked hidden and without the `help` and `version`
/// options clap generates.
fn describe(command: &Command) -> output::Cli {
    output::Cli {
        name: command.get_name().to_owned(),
        // The short `about`: the long one is the type's documentation, which
        // is written for developers (it links to Rust items).
        about: command
            .get_about()
            .or_else(|| command.get_long_about())
            .map(|text| text.to_string().trim().to_owned())
            .unwrap_or_default(),
        args: command
            .get_arguments()
            .filter(|arg| !arg.is_hide_set() && !is_generated(arg))
            .map(argument)
            .collect(),
    }
}

/// Whether `arg` is one of the options clap adds to every command.
fn is_generated(arg: &Arg) -> bool {
    matches!(arg.get_id().as_str(), "help" | "version")
}

/// One option as its published shape.
fn argument(arg: &Arg) -> output::CliArg {
    let takes_value = arg.get_action().takes_values();
    output::CliArg {
        long: arg.get_long().map(str::to_owned),
        short: arg.get_short().map(String::from),
        value_name: takes_value.then(|| value_name(arg)),
        help: arg
            .get_long_help()
            .or_else(|| arg.get_help())
            .map(|text| text.to_string().trim().to_owned())
            .unwrap_or_default(),
        default: default_value(arg),
        // A flag takes no value, though clap gives its (boolean) parser the
        // values `true` and `false`; they are not something a reader can type.
        possible_values: if takes_value {
            arg.get_possible_values()
                .iter()
                .filter(|value| !value.is_hide_set())
                .map(|value| value.get_name().to_owned())
                .collect()
        } else {
            Vec::new()
        },
    }
}

/// The placeholder for the option's argument: its value names joined with a
/// space, or the option's name in capitals when it has none, as the `--help`
/// usage line does.
fn value_name(arg: &Arg) -> String {
    match arg.get_value_names() {
        Some(names) if !names.is_empty() => names
            .iter()
            .map(clap::builder::Str::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        _ => arg.get_id().as_str().to_uppercase(),
    }
}

/// The default values joined with a comma, or `None` when there are none.
fn default_value(arg: &Arg) -> Option<String> {
    let defaults = arg.get_default_values();
    (!defaults.is_empty()).then(|| {
        defaults
            .iter()
            .map(|value| value.to_string_lossy())
            .collect::<Vec<_>>()
            .join(",")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find<'a>(cli: &'a output::Cli, long: &str) -> &'a output::CliArg {
        cli.args
            .iter()
            .find(|arg| arg.long.as_deref() == Some(long))
            .unwrap()
    }

    #[test]
    fn names_the_program_and_describes_it() {
        let cli = cli();

        assert_eq!(cli.name, "freminal");
        assert_ne!(cli.about.len(), 0);
        // The type's own documentation links to Rust items; the program's
        // description does not.
        assert!(!cli.about.contains("[`"), "{}", cli.about);
    }

    #[test]
    fn layout_is_listed_with_its_help_text() {
        let cli = cli();

        let layout = find(&cli, "layout");

        assert_eq!(layout.short, None);
        assert_eq!(layout.value_name.as_deref(), Some("LAYOUT"));
        assert!(
            layout.help.starts_with("Layout to load on startup."),
            "{}",
            layout.help
        );
        // The long help carries the paragraphs after the first.
        assert!(layout
            .help
            .contains("`~/.config/freminal/layouts/dev.toml`"));
    }

    #[test]
    fn flags_have_no_value_name_and_valued_options_do() {
        let cli = cli();

        assert_eq!(find(&cli, "hold").value_name, None);
        assert_eq!(
            find(&cli, "working-directory").value_name.as_deref(),
            Some("DIR")
        );
        assert_eq!(find(&cli, "var").value_name.as_deref(), Some("NAME=VALUE"));
    }

    #[test]
    fn flags_list_no_possible_values() {
        let cli = cli();

        for flag in ["hold", "show-all-debug", "hide-menu-bar"] {
            assert_eq!(find(&cli, flag).possible_values.len(), 0, "--{flag}");
        }
        // A valued option that accepts a boolean still lists its values.
        assert_eq!(
            find(&cli, "write-logs-to-file").possible_values,
            ["true", "false"]
        );
    }

    #[test]
    fn short_options_and_positionals_are_exported() {
        let cli = cli();

        let execute = cli
            .args
            .iter()
            .find(|arg| arg.short.as_deref() == Some("e"))
            .unwrap();
        assert_eq!(execute.long, None);
        assert_eq!(execute.value_name.as_deref(), Some("COMMAND"));
        let positional = cli
            .args
            .iter()
            .find(|arg| arg.long.is_none() && arg.short.is_none())
            .unwrap();
        assert_eq!(positional.value_name.as_deref(), Some("COMMAND"));
        assert!(positional.help.starts_with("Program to run instead of"));
    }

    #[test]
    fn possible_values_and_defaults_are_exported_when_an_option_has_them() {
        let command = Command::new("demo")
            .arg(
                Arg::new("mode")
                    .long("mode")
                    .value_parser(["fast", "slow"])
                    .default_value("slow"),
            )
            .arg(Arg::new("plain").long("plain"));

        let cli = describe(&command);

        assert_eq!(cli.args[0].possible_values, ["fast", "slow"]);
        assert_eq!(cli.args[0].default.as_deref(), Some("slow"));
        assert_eq!(cli.args[1].possible_values.len(), 0);
        assert_eq!(cli.args[1].default, None);
    }

    #[test]
    fn hidden_and_generated_options_are_left_out() {
        let command = Command::new("demo")
            .version("1.0")
            .arg(Arg::new("shown").long("shown"))
            .arg(Arg::new("secret").long("secret").hide(true));
        // `build` adds the `help` and `version` options clap generates.
        let mut built = command.clone();
        built.build();

        for command in [command, built] {
            let cli = describe(&command);
            let longs: Vec<_> = cli
                .args
                .iter()
                .filter_map(|arg| arg.long.as_deref())
                .collect();
            assert_eq!(longs, ["shown"]);
        }
    }

    #[test]
    fn no_hidden_option_of_the_real_command_is_exported() {
        let command = Args::command();
        let cli = cli();

        for hidden in command.get_arguments().filter(|arg| arg.is_hide_set()) {
            assert!(
                cli.args
                    .iter()
                    .all(|arg| arg.long.as_deref() != hidden.get_long()),
                "hidden option {:?} was exported",
                hidden.get_id()
            );
        }
    }

    #[test]
    fn options_follow_declaration_order() {
        let cli = cli();
        let position = |long: &str| {
            cli.args
                .iter()
                .position(|arg| arg.long.as_deref() == Some(long))
                .unwrap()
        };

        // The order the fields are declared in `Args`.
        assert!(position("shell") < position("config"));
        assert!(position("config") < position("working-directory"));
        assert!(position("working-directory") < position("layout"));
        assert!(position("layout") < position("var"));
    }
}
