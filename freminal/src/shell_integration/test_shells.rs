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

/// The bash option that turns line editing off for the tests' interactive
/// shells.  The tests feed a shell its input through a pipe and none checks
/// readline; where bash is built with readline (most distributions), readline
/// echoes each piped line after the prompt and redraws it, so the typed text
/// would land in the merged output next to the real output.  The integration's
/// markers come from PS0, `PROMPT_COMMAND` and the DEBUG trap, which bash runs
/// with or without line editing.
pub(super) const BASH_NO_LINE_EDITING: &str = "--noediting";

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

/// `text` as one single-quoted word for `shell`.  bash and zsh take everything
/// between single quotes literally, so a `'` closes, is escaped and reopens
/// ([`quote`]); fish's single quotes also give `\\` and `\'` their escaped
/// meaning, so both are escaped instead.  Either form concatenates with
/// adjacent text (`'dir'/empty-bin`) into one word.
pub(super) fn quote_for(shell: TestShell, text: &str) -> String {
    match shell {
        TestShell::Bash | TestShell::Zsh => quote(text),
        TestShell::Fish => format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'")),
    }
}

/// The `shell` command that sets and exports `PATH` to `path`.
pub(super) fn export_path(shell: TestShell, path: &str) -> String {
    match shell {
        TestShell::Bash | TestShell::Zsh => format!("export PATH={}", quote(path)),
        // fish's `PATH` is a list.  An empty component stays an empty quoted
        // item; fish 4 stores it as `.` and bash reads it as `.` too: the current
        // directory, in both.
        TestShell::Fish => {
            let items: Vec<String> = path.split(':').map(|dir| quote_for(shell, dir)).collect();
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
    /// `@HOST_ETC@` stands for the directory holding the fake host files, as
    /// one quoted word for the shell, so `@HOST_ETC@/empty-bin` stays one word
    /// whatever the temporary directory's path holds.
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
            snippet.replace("@HOST_ETC@", &quote_for(shell, &dir.display().to_string())),
        )
        .expect("write host startup file");
        let path = quote_for(shell, &path.display().to_string());
        match shell {
            TestShell::Bash | TestShell::Zsh => format!(". {path}"),
            TestShell::Fish => format!("source {path}"),
        }
    }
}

/// Bash code that undoes what a host's system bashrc may leave behind in an
/// interactive non-login bash (prompt hooks, `PS0`, DEBUG, ERR and RETURN traps,
/// shell options, aliases), for an rcfile to run before the integration is
/// sourced.  `shopt -u extdebug` also turns `functrace` off; a readonly variable
/// cannot be reset, and a failing reset shows in the shell's merged stderr.
pub(super) const BASH_STATE_RESET: &str = "\
unset PROMPT_COMMAND PS0
trap - DEBUG ERR RETURN
set +o nounset +o errexit +o functrace +o errtrace +o posix
shopt -u extdebug
unalias -a
";

/// The payload of every OSC 133 sequence in `output`, in order
/// (`A;aid=...`, `D;3;aid=...`).
pub(super) fn osc133_payloads(output: &str) -> Vec<String> {
    output
        .split("\x1b]133;")
        .skip(1)
        .filter_map(|chunk| chunk.split('\x07').next().map(str::to_owned))
        .collect()
}

/// Drops a repeated `A`, `B` pair.  Bash 3.2 redraws the prompt once when it
/// reads typed lines, repeating the pair; a repeated `A` is the redraw freminal
/// already treats as a no-op.
pub(super) fn collapse_redraws(payloads: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for payload in payloads {
        out.push(payload);
        if let [.., a1, b1, a2, b2] = out.as_slice()
            && a1.starts_with("A;")
            && b1.starts_with("B;")
            && a1 == a2
            && b1 == b2
        {
            out.truncate(out.len() - 2);
        }
    }
    out
}

/// The pid the shell reported with `PID:<n>`.
pub(super) fn reported_pid(output: &str) -> String {
    output
        .lines()
        .find_map(|l| l.strip_prefix("PID:"))
        .unwrap_or_else(|| panic!("no PID line in {output:?}"))
        .trim()
        .to_owned()
}

/// What a nix-darwin `/etc/bashrc` (through `set-environment`) does to a
/// shell: replaces `PATH` with one that holds none of the test's fixtures.
pub(super) const fn path_reset_snippet(shell: TestShell) -> &'static str {
    match shell {
        TestShell::Bash | TestShell::Zsh => "PATH=@HOST_ETC@/empty-bin\nexport PATH\n",
        TestShell::Fish => "set -gx PATH @HOST_ETC@/empty-bin\n",
    }
}

/// The fake host file still replaces `PATH` when the temporary directory's
/// path holds a space, a single quote and two backslashes: the substituted
/// directory must stay one word, and fish's single quotes treat `\\` and `\'`
/// differently from bash's and zsh's.
#[test]
fn host_file_resets_path_when_the_directory_needs_quoting() {
    let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
    let awkward = tmp.path().join("a b'c\\\\d");
    std::fs::create_dir_all(&awkward).expect("mkdir awkward dir");
    let expected = awkward.join("host-etc").join("empty-bin");
    let mut ran = 0;
    for shell in TestShell::ALL {
        if !shell.is_installed() {
            eprintln!("SKIP: {} is not installed", shell.program());
            continue;
        }
        ran += 1;
        let line = HostStartup::File(path_reset_snippet(shell)).install(shell, &awkward);
        let mut cmd = Command::new(shell.program());
        let print = match shell {
            TestShell::Bash | TestShell::Zsh => "printf 'PATH:%s\\n' \"$PATH\"",
            TestShell::Fish => "printf 'PATH:%s\\n' $PATH",
        };
        let command = format!("{line}\n{print}\n");
        match shell {
            TestShell::Bash => cmd.args(["--norc", "--noprofile", "-c", &command]),
            TestShell::Zsh => cmd.args(["-f", "-c", &command]),
            TestShell::Fish => cmd.args(["--no-config", "-c", &command]),
        };
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).expect("mkdir home");
        cmd.env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_DATA_HOME", home.join(".local/share"));
        isolate_shell_env(&mut cmd);
        let out = cmd.output().expect("run shell");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let paths: Vec<&str> = stdout
            .lines()
            .filter_map(|l| l.strip_prefix("PATH:"))
            .collect();
        assert_eq!(
            paths,
            vec![expected.display().to_string()],
            "{shell:?}: stdout {stdout:?} stderr {:?}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    if ran == 0 {
        eprintln!("SKIP: none of bash, zsh or fish is installed");
    }
}
