// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Runs the bundled bash, zsh and fish integrations for real and checks the
//! OSC 133 markers they emit.
//!
//! Each shell sources its script non-interactively, then drives one full
//! prompt cycle by calling the hooks the shell would call itself: prompt,
//! pre-execution, a failing command, post-execution, prompt again.  The
//! markers must be canonical OSC 133 carrying `aid=freminal-<pid>`, with the
//! same aid in every marker, and must not use the retired `freminal=1;fid=`
//! payload.
//!
//! A shell that is not installed is skipped with a visible message.

use std::process::Command;

use super::sync_to_disk;

#[derive(Clone, Copy, Debug)]
enum TestShell {
    Bash,
    Zsh,
    Fish,
}

impl TestShell {
    const fn program(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
        }
    }

    const fn script(self) -> &'static str {
        match self {
            Self::Bash => "bash/freminal-init.bash",
            Self::Zsh => "zsh/freminal-integration",
            Self::Fish => "fish/vendor_conf.d/freminal.fish",
        }
    }

    fn is_installed(self) -> bool {
        Command::new(self.program())
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }
}

fn quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', "'\\''"))
}

/// Source the integration under `shell`, run `body`, and return stdout.
fn run_shell(shell: TestShell, before_source: &str, body: &str) -> String {
    let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
    let resources = tmp.path().join("resources");
    assert!(!sync_to_disk(&resources).has_errors());

    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).expect("mkdir home");

    let script = quote(&resources.join(shell.script()).display().to_string());
    let source = match shell {
        TestShell::Bash | TestShell::Zsh => format!(". {script}"),
        TestShell::Fish => format!("source {script}"),
    };
    let command = format!("{before_source}\n{source}\n{body}\n");

    let mut cmd = Command::new(shell.program());
    match shell {
        TestShell::Bash => cmd.args(["--norc", "--noprofile", "-c", &command]),
        TestShell::Zsh => cmd.args(["-f", "-c", &command]),
        TestShell::Fish => cmd.args(["--no-config", "-c", &command]),
    };
    cmd.env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("TERM_PROGRAM", "freminal")
        .env_remove("TERMINFO")
        .env_remove("FREMINAL_SHELL_FEATURES");

    let out = cmd.output().expect("run shell");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{shell:?} failed. stdout: {stdout:?} stderr: {:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

/// The payload of every OSC 133 sequence in `output`, in order
/// (`A;aid=...`, `D;3;aid=...`).
fn osc133_payloads(output: &str) -> Vec<String> {
    output
        .split("\x1b]133;")
        .skip(1)
        .filter_map(|chunk| chunk.split('\x07').next().map(str::to_owned))
        .collect()
}

/// The pid the shell reported with `PID:<n>`.
fn reported_pid(output: &str) -> String {
    output
        .lines()
        .find_map(|l| l.strip_prefix("PID:"))
        .unwrap_or_else(|| panic!("no PID line in {output:?}"))
        .trim()
        .to_owned()
}

fn check_cycle(shell: TestShell, output: &str, first_prompt_has_d: bool) {
    let pid = reported_pid(output);
    let aid = format!("aid=freminal-{pid}");
    let mut expected = Vec::new();
    if first_prompt_has_d {
        expected.push(format!("D;0;{aid}"));
    }
    expected.extend([
        format!("A;{aid}"),
        format!("B;{aid}"),
        format!("C;{aid}"),
        format!("D;3;{aid}"),
        format!("A;{aid}"),
        format!("B;{aid}"),
    ]);
    assert_eq!(
        osc133_payloads(output),
        expected,
        "{shell:?}: unexpected markers in {output:?}"
    );
    assert!(!output.contains("fid="), "{shell:?}: fid in {output:?}");
    assert!(
        !output.contains("freminal=1"),
        "{shell:?}: freminal=1 in {output:?}"
    );
}

#[test]
fn bash_emits_canonical_markers() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    // The DEBUG trap the script installs would emit C for the test's own
    // commands, so the test replaces the trap's handler with a no-op.
    let body = r#"
__freminal_debug_trap() { :; }
PS1='$ '
__freminal_prompt_command
printf '%s' "${PS1@P}"
__freminal_emit_c
(exit 3)
__freminal_prompt_command
printf '%s' "${PS1@P}"
printf '\nPID:%s\n' "$$"
"#;
    let output = run_shell(shell, "", body);
    check_cycle(shell, &output, true);
}

#[test]
fn zsh_emits_canonical_markers() {
    let shell = TestShell::Zsh;
    if !shell.is_installed() {
        eprintln!("SKIP: zsh is not installed");
        return;
    }
    let body = r#"
PROMPT='> '
__freminal_precmd
print -rn -- ${(%)PROMPT}
__freminal_preexec
(exit 3)
__freminal_precmd
print -rn -- ${(%)PROMPT}
print "\nPID:$$"
"#;
    let output = run_shell(shell, "", body);
    check_cycle(shell, &output, true);
}

#[test]
fn fish_emits_canonical_markers() {
    let shell = TestShell::Fish;
    if !shell.is_installed() {
        eprintln!("SKIP: fish is not installed");
        return;
    }
    let body = r"
emit fish_prompt
emit fish_preexec
function __freminal_test_fail
    return 3
end
__freminal_test_fail
emit fish_postexec
emit fish_prompt
echo
echo PID:$fish_pid
";
    let output = run_shell(shell, "", body);
    check_cycle(shell, &output, false);
}

/// fish emits no pre/post-exec events for an empty or cancelled command line,
/// so the next prompt must close the open block itself (a `D` without an exit
/// code) before it opens the next one.
#[test]
fn fish_empty_prompt_closes_the_open_block_without_a_code() {
    let shell = TestShell::Fish;
    if !shell.is_installed() {
        eprintln!("SKIP: fish is not installed");
        return;
    }
    let body = r"
emit fish_prompt
emit fish_prompt
echo
echo PID:$fish_pid
";
    let output = run_shell(shell, "", body);
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    assert_eq!(
        osc133_payloads(&output),
        vec![
            format!("A;{aid}"),
            format!("B;{aid}"),
            format!("D;{aid}"),
            format!("A;{aid}"),
            format!("B;{aid}"),
        ],
        "unexpected markers in {output:?}"
    );
}

/// A prompt after a command that ran must not add a second `D`: the
/// post-exec one already closed the block.
#[test]
fn fish_normal_cycles_emit_exactly_one_d_per_command() {
    let shell = TestShell::Fish;
    if !shell.is_installed() {
        eprintln!("SKIP: fish is not installed");
        return;
    }
    let body = r"
emit fish_prompt
emit fish_preexec
emit fish_postexec
emit fish_prompt
emit fish_preexec
emit fish_postexec
emit fish_prompt
echo
echo PID:$fish_pid
";
    let output = run_shell(shell, "", body);
    let payloads = osc133_payloads(&output);
    let ds = payloads.iter().filter(|p| p.starts_with("D;")).count();
    assert_eq!(ds, 2, "one D per command in {payloads:?}");
    assert!(
        payloads.iter().all(|p| !p.starts_with("D;aid=")),
        "no code-less D after a command that ran: {payloads:?}"
    );
}

/// Zsh's strip removes the current wrap and the retired-form wrap, and leaves
/// the user's own prompt text (including a look-alike marker) alone.
#[test]
fn zsh_strip_removes_old_and_new_wrap_only() {
    let shell = TestShell::Zsh;
    if !shell.is_installed() {
        eprintln!("SKIP: zsh is not installed");
        return;
    }
    let body = r#"
PROMPT=$'%{\033]133;A;${__FREMINAL_FID_PAYLOAD}\007%}user %# %{\033]133;B;${__FREMINAL_FID_PAYLOAD}\007%}'
__freminal_strip_prompt_wrap
print -r -- "OLD:$PROMPT"

PROMPT='user> '
__freminal_precmd
case "$PROMPT" in
*'133;A;aid=freminal-'*'133;B;aid=freminal-'*) print WRAPPED:yes ;;
*) print WRAPPED:no ;;
esac
__freminal_strip_prompt_wrap
print -r -- "NEW:$PROMPT"

PROMPT=$'%{\033]133;A;aid=someone-else\007%}mine $ '
__freminal_strip_prompt_wrap
print -r -- "OTHER:$PROMPT"
"#;
    let output = run_shell(shell, "", body);
    assert!(output.contains("OLD:user %# \n"), "old wrap: {output:?}");
    assert!(output.contains("WRAPPED:yes\n"), "new wrap: {output:?}");
    assert!(output.contains("NEW:user> \n"), "new wrap: {output:?}");
    assert!(
        output.contains("OTHER:%{\u{1b}]133;A;aid=someone-else\u{7}%}mine $ "),
        "user text: {output:?}"
    );
}

/// Strip must remove the current wrap and a wrap in the retired form, and
/// leave the user's own prompt text (including a look-alike marker) alone.
#[test]
fn bash_strip_removes_old_and_new_wrap_only() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let body = r#"
__freminal_debug_trap() { :; }
PS1='\[\033]133;A;${__FREMINAL_FID_PAYLOAD}\007\]user $ \[\033]133;B;${__FREMINAL_FID_PAYLOAD}\007\]'
__freminal_strip_ps1_wrap
printf 'OLD:%s\n' "$PS1"

PS1='user> '
__freminal_prompt_command
case "$PS1" in
*'133;A;aid=freminal-'*'133;B;aid=freminal-'*) printf 'WRAPPED:yes\n' ;;
*) printf 'WRAPPED:no\n' ;;
esac
__freminal_strip_ps1_wrap
printf 'NEW:%s\n' "$PS1"

PS1='\[\033]133;A;aid=someone-else\007\]mine $ '
__freminal_strip_ps1_wrap
printf 'OTHER:%s\n' "$PS1"
"#;
    let output = run_shell(shell, "", body);
    assert!(output.contains("OLD:user $ \n"), "old wrap: {output:?}");
    assert!(output.contains("WRAPPED:yes\n"), "new wrap: {output:?}");
    assert!(output.contains("NEW:user> \n"), "new wrap: {output:?}");
    assert!(
        output.contains(r"OTHER:\[\033]133;A;aid=someone-else\007\]mine $ "),
        "user text: {output:?}"
    );
}
