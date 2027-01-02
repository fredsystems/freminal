// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The cargo commands whose units count as live.
//!
//! They are most of the debug builds of the CI jobs, plus a plain build of the
//! application. Each test command is given `--no-run`: only its build matters
//! here.
//!
//! The set is not every command anyone runs. `cargo check`, an editor's
//! background check and `-p <crate>` builds can leave units that differ from
//! these only in ways the fingerprint does not explain, and those are deleted
//! as superseded. That costs a rebuild, never work.

use crate::{
    gl_pixel_only_clippy_args, lib_only_clippy_args, windows_clippy_args, CROSS_CARGO_WINDOWS,
    WINDOWS_TARGET,
};

/// Artefacts as JSON on stdout, but compiler errors as text on stderr, so that a
/// build that fails shows why.
const JSON: &str = "--message-format=json-render-diagnostics";

/// Which cargo runs a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Toolchain {
    /// The `cargo` on `PATH`.
    Default,
    /// `cargo doc` on that toolchain, with rustdoc warnings denied as the
    /// documentation gate does.
    Rustdoc,
    /// The cargo that has the Windows target.
    Windows,
}

/// One command of the set.
#[derive(Clone, Debug)]
pub(super) struct LiveCommand {
    pub(super) toolchain: Toolchain,
    pub(super) args: Vec<&'static str>,
}

impl LiveCommand {
    fn new(toolchain: Toolchain, mut args: Vec<&'static str>) -> Self {
        // Everything after `--` is for the linter, not for cargo.
        let end = args
            .iter()
            .position(|arg| *arg == "--")
            .unwrap_or(args.len());
        args.insert(end, JSON);
        Self { toolchain, args }
    }

    /// The command as it is printed, without the output format.
    pub(super) fn describe(&self) -> String {
        let args: Vec<&str> = self
            .args
            .iter()
            .copied()
            .filter(|arg| *arg != JSON)
            .collect();
        format!("cargo {}", args.join(" "))
    }
}

/// Commands left out because something they need is not here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Skipped {
    pub(super) what: &'static str,
    pub(super) missing: &'static str,
}

/// The commands to run here and the ones to skip. `has` says whether a program
/// on `PATH`, or a toolchain variable, is available.
pub(super) fn live_commands(has: impl Fn(&str) -> bool) -> (Vec<LiveCommand>, Vec<Skipped>) {
    let plain = |line: &'static str| {
        LiveCommand::new(Toolchain::Default, line.split_whitespace().collect())
    };
    let mut commands = vec![
        plain("build -p xtask"),
        plain("build -p freminal"),
        plain("clippy --workspace --all-targets --all-features -- -D warnings"),
        LiveCommand::new(Toolchain::Default, lib_only_clippy_args(None)),
        LiveCommand::new(Toolchain::Default, gl_pixel_only_clippy_args(None)),
        plain("test --no-run --workspace --lib --bins --tests --examples --all-features"),
        plain("test --no-run --workspace"),
        plain("bench --no-run --all"),
        LiveCommand::new(
            Toolchain::Rustdoc,
            vec!["doc", "--workspace", "--no-deps", "--all-features"],
        ),
    ];
    let windows = [
        windows_clippy_args(),
        gl_pixel_only_clippy_args(Some(WINDOWS_TARGET)),
        lib_only_clippy_args(Some(WINDOWS_TARGET)),
    ]
    .map(|args| LiveCommand::new(Toolchain::Windows, args));
    let optional = [
        (
            "the GL tests",
            "xvfb-run",
            vec![
                plain("test --no-run -p freminal-windowing --features gl-offscreen"),
                plain("test --no-run -p freminal --features gl-pixel"),
            ],
        ),
        (
            "the X11 clipboard test",
            "xvfb-run",
            vec![plain(
                "test --no-run -p freminal-clipboard --test x11_clipboard",
            )],
        ),
        (
            "the live Wayland tests",
            "sway",
            vec![plain(
                "test --no-run -p freminal-windowing --test wayland_clipboard --test wayland_keypad",
            )],
        ),
        ("the Windows check", CROSS_CARGO_WINDOWS, windows.into()),
    ];
    let mut skipped = Vec::new();
    for (what, needs, group) in optional {
        if has(needs) {
            commands.extend(group);
        } else {
            skipped.push(Skipped {
                what,
                missing: needs,
            });
        }
    }
    (commands, skipped)
}

/// Whether `name` is a set environment variable or a program on `PATH`.
pub(super) fn is_available(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
        || std::env::var_os("PATH")
            .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_toolchain_is_skipped_with_its_name() {
        let (everything, none) = live_commands(|_| true);
        assert_eq!(none.len(), 0);
        let (required, skipped) = live_commands(|_| false);
        assert_eq!(skipped.len(), 4);
        assert!(required.len() < everything.len());
        assert!(required
            .iter()
            .all(|command| command.toolchain != Toolchain::Windows));

        let (_, skipped) = live_commands(|name| name != CROSS_CARGO_WINDOWS);
        assert_eq!(
            skipped,
            [Skipped {
                what: "the Windows check",
                missing: CROSS_CARGO_WINDOWS
            }]
        );
    }

    #[test]
    fn every_command_asks_cargo_for_json_and_runs_no_test() {
        for command in live_commands(|_| true).0 {
            let json = command.args.iter().position(|arg| *arg == JSON).unwrap();
            let end = command.args.iter().position(|arg| *arg == "--");
            assert!(end.is_none_or(|end| json < end), "{command:?}");
            if ["test", "bench"].contains(&command.args[0]) {
                assert!(command.args.contains(&"--no-run"), "{command:?}");
            }
            assert!(!command.describe().contains(JSON));
        }
    }
}
