// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask test-x11`: run the live X11 clipboard test under a virtual
//! display.
//!
//! The test (`freminal-clipboard/tests/x11_clipboard.rs`) needs an X server,
//! because the behaviour it guards (the selection owner thread, INCR transfers,
//! the read limits and the manager handoff) exists only between real X clients.
//! `xvfb-run -a` provides a private server on a free display number, so nothing
//! here can reach the developer's own session, and tears it down afterwards.
//! The test gates itself on `FREMINAL_X11_TEST=1` and skips otherwise, so
//! `cargo xtask test` stays green without a display.
//!
//! The command must run in a dev shell that has `xvfb-run` on `PATH`
//! (`gl-pixel` or `wayland-test`).

use std::path::Path;
use std::process::Command;

use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};

use crate::wayland_test::missing_tools;

/// The program that provides the virtual display.
const XVFB_RUN: &str = "xvfb-run";

/// The variable that makes the live test run. Must match the gate in
/// `x11_clipboard.rs`, which requires exactly `1`.
const GATE: &str = "FREMINAL_X11_TEST";

/// The arguments of `xvfb-run`: a free display number (`-a`), then the test
/// command with the gate set, so the gate is only ever visible to the test.
fn xvfb_run_args() -> Vec<String> {
    let mut args: Vec<String> = ["-a", "env"].map(str::to_owned).into();
    args.push(format!("{GATE}=1"));
    args.extend(
        [
            "cargo",
            "nextest",
            "run",
            "-p",
            "freminal-clipboard",
            "--test",
            "x11_clipboard",
        ]
        .map(str::to_owned),
    );
    args
}

/// The `xvfb-run` command, started in the workspace `root`.
fn test_command(root: &Path) -> Command {
    let mut command = Command::new(XVFB_RUN);
    command.args(xvfb_run_args()).current_dir(root);
    command
}

/// Fails, naming the dev shells, unless `xvfb-run` is on `PATH`.
fn require_xvfb_run() -> Result<()> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    if missing_tools(&[XVFB_RUN], &path).is_empty() {
        return Ok(());
    }
    bail!(
        "`cargo xtask test-x11` needs `{XVFB_RUN}` on PATH, which the `gl-pixel` and \
         `wayland-test` dev shells provide. Run it as \
         `nix develop .#gl-pixel --command cargo xtask test-x11`."
    )
}

/// The workspace root, found from this crate's manifest directory.
fn workspace_root() -> Result<&'static Path> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| eyre!("could not determine workspace root"))
}

/// Run the live X11 clipboard test under `xvfb-run`.
///
/// Fails if `xvfb-run` is missing, or if the test run fails.
pub fn test_x11() -> Result<()> {
    require_xvfb_run()?;
    let root = workspace_root()?;
    let status = test_command(root)
        .status()
        .with_context(|| format!("starting {XVFB_RUN}"))?;
    if !status.success() {
        bail!("the x11_clipboard test failed ({status})");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{test_command, xvfb_run_args, XVFB_RUN};
    use std::path::Path;

    #[test]
    fn the_test_runs_under_a_free_display_with_the_gate_set() {
        let args = xvfb_run_args();
        assert_eq!(args.first().map(String::as_str), Some("-a"));
        assert!(args.contains(&"FREMINAL_X11_TEST=1".to_owned()));
        assert!(args.windows(2).any(|w| w == ["--test", "x11_clipboard"]));
        assert!(args.windows(2).any(|w| w == ["-p", "freminal-clipboard"]));
    }

    #[test]
    fn the_command_is_xvfb_run_started_in_the_workspace_root() {
        let root = Path::new("/work/freminal");
        let command = test_command(root);
        assert_eq!(command.get_program(), XVFB_RUN);
        assert_eq!(command.get_current_dir(), Some(root));
    }
}
