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

/// Removes what would change how a test shell starts or behaves: `bash -c`
/// reads `$BASH_ENV` even with `--norc` (bash manual, "INVOCATION"), bash in
/// POSIX mode (`POSIXLY_CORRECT`, `SHELLOPTS=posix`) reads `$ENV` and ignores
/// `--rcfile`, and every bash imports exported functions (`BASH_FUNC_*`
/// variables), including the bash that runs a fixture's `#!sh` on systems where
/// `sh` is bash.
pub(super) fn isolate_shell_env(cmd: &mut Command) -> &mut Command {
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("BASH_FUNC_") {
            cmd.env_remove(name);
        }
    }
    cmd.env_remove("BASH_ENV")
        .env_remove("ENV")
        .env_remove("POSIXLY_CORRECT")
        .env_remove("SHELLOPTS")
}

/// The `shell` command that sets and exports `PATH` to `path`.
pub(super) fn export_path(shell: TestShell, path: &str) -> String {
    match shell {
        TestShell::Bash | TestShell::Zsh => format!("export PATH={}", quote(path)),
        // fish's `PATH` is a list, and its single quotes escape `\` and `'`.  An
        // empty component stays an empty quoted item; fish 4 stores it as `.` and
        // bash reads it as `.` too: the current directory, in both.
        TestShell::Fish => {
            let items: Vec<String> = path
                .split(':')
                .map(|dir| format!("'{}'", dir.replace('\\', "\\\\").replace('\'', "\\'")))
                .collect();
            format!("set -gx PATH {}", items.join(" "))
        }
    }
}

/// Stands in for the build host's system startup file, which a shell may read
/// before anything the test hands it:
///
/// - bash: the compile-time `SYS_BASHRC` file (nixpkgs: `/etc/bashrc`; Debian:
///   `/etc/bash.bashrc`), read by an interactive non-login bash before the
///   `--rcfile` unless `--norc` is given (or bash is in POSIX mode or invoked as
///   `sh`).  It is not in the upstream manual.
/// - zsh: the global zshenv (`/etc/zshenv`, or the build's own etc directory),
///   read before a `-c` command even under `-f` (zsh manual, "STARTUP/SHUTDOWN
///   FILES": "Commands are first read from /etc/zshenv; this cannot be
///   overridden").
/// - fish: hypothetical.  Under `--no-config` fish reads no configuration file
///   (`fish --help`: "Do not read configuration files"), so this variant only
///   exercises the helper's own `PATH` setup.  When fish does read
///   configuration, `conf.d` and `vendor_conf.d` snippets (freminal's
///   integration is one) run before the system `config.fish`.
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
