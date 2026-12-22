// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Helpers shared by the tests that start a real bash, zsh or fish: which
//! shell, how to quote for it, how to set its `PATH`, and a stand-in for the
//! system startup file the shell reads before anything a test hands it.

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug)]
pub(super) enum TestShell {
    Bash,
    Zsh,
    Fish,
}

impl TestShell {
    pub(super) const ALL: [Self; 3] = [Self::Bash, Self::Zsh, Self::Fish];

    pub(super) const fn program(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
        }
    }

    pub(super) const fn script(self) -> &'static str {
        match self {
            Self::Bash => "bash/freminal-init.bash",
            Self::Zsh => "zsh/freminal-integration",
            Self::Fish => "fish/vendor_conf.d/freminal.fish",
        }
    }

    pub(super) fn is_installed(self) -> bool {
        Command::new(self.program())
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }
}

pub(super) fn quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', "'\\''"))
}

/// The `shell` command that sets and exports `PATH` to `path`.
pub(super) fn export_path(shell: TestShell, path: &str) -> String {
    match shell {
        TestShell::Bash | TestShell::Zsh => format!("export PATH={}", quote(path)),
        // fish's `PATH` is a list, and its single quotes escape `\` and `'`.
        TestShell::Fish => {
            let items: Vec<String> = path
                .split(':')
                .map(|dir| format!("'{}'", dir.replace('\\', "\\\\").replace('\'', "\\'")))
                .collect();
            format!("set -gx PATH {}", items.join(" "))
        }
    }
}

/// Stands in for the build host's system startup file, which a shell reads
/// before anything the test hands it: `/etc/bashrc` before an interactive
/// bash's `--rcfile`, `/etc/zshenv` before a zsh `-c` command (the zsh manual,
/// "STARTUP/SHUTDOWN FILES": "Commands are first read from /etc/zshenv; this
/// cannot be overridden"), fish's system `config.fish`.
#[derive(Clone, Copy, Debug)]
pub(super) enum HostStartup<'a> {
    /// The shell reads no host file.
    Absent,
    /// Shell code the shell runs first, as if from the host file.  The text
    /// `@HOST_ETC@` stands for the directory holding the fake host files.
    File(&'a str),
}

impl HostStartup<'_> {
    /// The fake system file for `shell` under `tmp`.
    pub(super) fn path(shell: TestShell, tmp: &Path) -> PathBuf {
        let name = match shell {
            TestShell::Bash => "bashrc",
            TestShell::Zsh => "zshenv",
            TestShell::Fish => "config.fish",
        };
        tmp.join("host-etc").join(name)
    }

    /// Writes the fake file and returns the line that runs it, or an empty
    /// string for [`HostStartup::Absent`].
    pub(super) fn install(self, shell: TestShell, tmp: &Path) -> String {
        let Self::File(snippet) = self else {
            return String::new();
        };
        let path = Self::path(shell, tmp);
        let dir = path.parent().expect("host-etc dir");
        std::fs::create_dir_all(dir.join("empty-bin")).expect("mkdir host-etc");
        std::fs::write(
            &path,
            snippet.replace("@HOST_ETC@", &dir.display().to_string()),
        )
        .expect("write host startup file");
        let path = quote(&path.display().to_string());
        match shell {
            TestShell::Bash | TestShell::Zsh => format!(". {path}"),
            TestShell::Fish => format!("source {path}"),
        }
    }
}
