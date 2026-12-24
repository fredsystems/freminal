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
use super::test_shells::{
    BASH_NO_LINE_EDITING, BASH_STATE_RESET, HostStartup, TestShell, collapse_redraws,
    isolate_shell_env, osc133_payloads, quote, quote_for, reported_pid,
};

/// A hostile host file for an interactive bash: a nix-darwin `/etc/bashrc`
/// (through `set-environment`) replaces `PATH` with one that holds none of the
/// test's fixtures, and a host file may also install a prompt hook, `PS0`, a
/// DEBUG trap, shell options and aliases.
const HOSTILE_BASH_RC: &str = "\
PATH=@HOST_ETC@/empty-bin
export PATH
host_hook() { printf 'HOSTHOOK\\n'; }
PROMPT_COMMAND=host_hook
PS0='<host-ps0>'
# Silent until the test arms it, so only a trap that outlives the rcfile's own
# reset prints.
trap '[ -z \"${HOSTTRAP_ARMED-}\" ] || printf \"HOSTTRAP\\n\"' DEBUG
set -o nounset
set -o errexit
trap '[ -z \"${HOSTTRAP_ARMED-}\" ] || printf \"HOSTERR\\n\"' ERR
alias true=false
set -o functrace
";

/// Source the integration under `shell`, run `body`, and return stdout.
///
/// The tests that use this run only builtins and functions, so a host startup
/// file that replaces `PATH` (zsh always reads the global zshenv, even under
/// `-f`) cannot change them.  A test that needs an external command must set
/// `PATH` in the command after the host file, as the sudo helper does.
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
    isolate_shell_env(&mut cmd);

    let out = cmd.output().expect("run shell");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{shell:?} failed. stdout: {stdout:?} stderr: {:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

/// Renders `$PS1` the way the prompt would be drawn, without `${PS1@P}` (bash
/// 4.4+; macOS ships 3.2): drop the `\[` and `\]` readline markers, expand the
/// prompt-start marker's option reference as `promptvars` would, then expand the
/// `\033` and `\007` escapes.
const BASH_RENDER_PS1: &str = r#"
__render_ps1() {
    local lb='\[' rb='\]' ref='${__FREMINAL_MOVE_OPT}' s="$PS1"
    s="${s//"$lb"/}"
    s="${s//"$rb"/}"
    s="${s//"$ref"/${__FREMINAL_MOVE_OPT-}}"
    printf '%b' "$s"
}
"#;

/// Runs the integration's real DEBUG trap: an interactive bash reads typed
/// lines from a pipe (no terminal needed), so the trap fires natively for each
/// typed command and for the entries of `PROMPT_COMMAND`, exactly as at a live
/// prompt.  `before` runs before the script is sourced and `after` runs after
/// it, both from the rcfile; `input` is the typed lines.  A `_build` executable
/// that exits 3 is on `PATH`.  Output is stdout and stderr merged in order, so
/// the prompt (stderr) and the markers around it keep their order.
fn run_interactive_bash(before: &str, after: &str, input: &str) -> String {
    run_interactive_bash_with_host(HostStartup::Absent, before, after, input)
}

/// As [`run_interactive_bash`], with `host` run first in the rcfile, where an
/// interactive bash has just finished the system bashrc.
fn run_interactive_bash_with_host(
    host: HostStartup<'_>,
    before: &str,
    after: &str,
    input: &str,
) -> String {
    use std::io::Write;
    use std::process::Stdio;

    let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
    let resources = tmp.path().join("resources");
    assert!(!sync_to_disk(&resources).has_errors());
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).expect("mkdir home");

    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).expect("mkdir bin");
    let build = bin.join("_build");
    // A generated fixture naming the `sh` on PATH absolutely: build sandboxes
    // have no `/usr/bin/env`.
    let sh = std::env::var_os("PATH")
        .and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join("sh"))
                .find(|candidate| candidate.is_file())
        })
        .expect("an `sh` on PATH");
    std::fs::write(&build, format!("#!{}\nexit 3\n", sh.display())).expect("write _build");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&build, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    let script = quote(
        &resources
            .join(TestShell::Bash.script())
            .display()
            .to_string(),
    );
    let rcfile = tmp.path().join("rcfile");
    let host_line = host.install(TestShell::Bash, tmp.path());
    let mut path = std::ffi::OsString::from(&bin);
    if let Some(existing) = std::env::var_os("PATH") {
        path.push(":");
        path.push(existing);
    }
    let path_text = quote(&path.to_string_lossy());
    // An interactive non-login bash reads the system bashrc (the compile-time
    // `SYS_BASHRC`: `/etc/bashrc` in nixpkgs, `/etc/bash.bashrc` on Debian)
    // before `--rcfile`, unless `--norc` is given (or in POSIX mode); the manual
    // does not document it.  A host's file may replace `PATH` (nix-darwin's does) or leave prompt
    // hooks, DEBUG and ERR traps, shell options and aliases behind.  So the rcfile
    // merges stderr first, so that a failing reset shows, then sets `PATH` and
    // runs `BASH_STATE_RESET`, which clears the state these tests depend on,
    // before the integration is sourced.  A readonly variable cannot be reset;
    // the merged stderr makes that failure visible.  The reset turns `extdebug`
    // and `functrace` off, so a host `set -o functrace` is gone by the time the
    // test's own `before` runs (which may turn either back on).
    std::fs::write(
        &rcfile,
        format!(
            "exec 2>&1\n{host_line}\nexport PATH={path_text}\n{BASH_STATE_RESET}{before}\n. {script}\n{after}\nprintf '\\nPID:%s\\n' \"$$\"\n"
        ),
    )
    .expect("write rcfile");
    let mut command = Command::new(TestShell::Bash.program());
    command
        .arg("--rcfile")
        .arg(&rcfile)
        .arg(BASH_NO_LINE_EDITING)
        .arg("-i")
        .env("HOME", &home)
        .env("PATH", path)
        .env("TERM_PROGRAM", "freminal")
        .env_remove("PROMPT_COMMAND")
        .env_remove("TERMINFO")
        .env_remove("FREMINAL_SHELL_FEATURES")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    isolate_shell_env(&mut command);
    let mut child = command.spawn().expect("spawn bash");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(input.as_bytes()).expect("write input");
    drop(stdin);
    let out = child.wait_with_output().expect("wait for bash");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A command whose name starts with `_` is still a user command: it gets a `C`
/// and its exit status reaches the `D`.
#[test]
fn bash_underscore_command_gets_c_and_its_exit_status() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let output = run_interactive_bash("PS1='P> '", "", "_build\n");
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    assert_eq!(
        collapse_redraws(osc133_payloads(&output)),
        vec![
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("C;{aid}"),
            format!("D;3;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
        ],
        "unexpected markers in {output:?}"
    );
}

/// The markers of one typed command that exits with `status`, as a bare bash
/// emits them.
fn markers_for_one_command(aid: &str, status: u8) -> Vec<String> {
    vec![
        format!("A;{aid};cl=line;freminal_move_keys=1"),
        format!("B;{aid}"),
        format!("C;{aid}"),
        format!("D;{status};{aid}"),
        format!("A;{aid};cl=line;freminal_move_keys=1"),
        format!("B;{aid}"),
    ]
}

/// `functrace` makes the DEBUG trap fire inside functions, including the
/// prompt hooks: only the typed command may get a `C`.
#[test]
fn bash_functrace_gives_one_c_per_command() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let output = run_interactive_bash("set -T\nPS1='P> '", "", "_build\n");
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    assert_eq!(
        collapse_redraws(osc133_payloads(&output)),
        markers_for_one_command(&aid, 3),
        "unexpected markers in {output:?}"
    );
}

/// `extdebug` also makes the DEBUG trap fire inside functions.
#[test]
fn bash_extdebug_gives_one_c_per_command() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let output = run_interactive_bash("shopt -s extdebug\nPS1='P> '", "", "_build\n");
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    assert_eq!(
        collapse_redraws(osc133_payloads(&output)),
        markers_for_one_command(&aid, 3),
        "unexpected markers in {output:?}"
    );
}

/// A startup file that runs `set -u` must not stop the typed commands: the
/// `PS0` fragment and every per-prompt hook are expanded under `nounset`, and
/// an unbound variable in `PS0` aborts the command line before it runs.
#[test]
fn bash_nounset_before_the_integration_still_runs_and_marks_commands() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let output = run_interactive_bash("set -u\nPS1='P> '", "", "true\nfalse\n");
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    assert_eq!(
        collapse_redraws(osc133_payloads(&output)),
        vec![
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("C;{aid}"),
            format!("D;0;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("C;{aid}"),
            format!("D;1;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
        ],
        "unexpected markers in {output:?}"
    );
    assert!(
        !output.contains("unbound variable"),
        "an unbound variable under set -u in {output:?}"
    );
}

/// A typed call of a user function under `functrace` still gets exactly one
/// `C` (the call fires the trap at top level before the body runs), and the
/// function's status reaches the `D`.
#[test]
fn bash_functrace_function_call_gets_one_c_and_its_status() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let output = run_interactive_bash(
        "set -T\nPS1='P> '",
        "user_fn() { true; return 5; }",
        "user_fn\n",
    );
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    assert_eq!(
        collapse_redraws(osc133_payloads(&output)),
        markers_for_one_command(&aid, 5),
        "unexpected markers in {output:?}"
    );
}

/// A system `/etc/bashrc` that replaces `PATH` must not hide the test's
/// fixtures: `_build` is still found and still gets its `C` and exit status.
#[test]
fn bash_underscore_command_is_found_after_the_host_file_resets_path() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let output = run_interactive_bash_with_host(
        HostStartup::File(HOSTILE_BASH_RC),
        "PS1='P> '",
        "",
        "_build\n",
    );
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    assert_eq!(
        collapse_redraws(osc133_payloads(&output)),
        vec![
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("C;{aid}"),
            format!("D;3;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
        ],
        "unexpected markers in {output:?}"
    );
}

/// The prompt hook, `PS0` and DEBUG trap a system `/etc/bashrc` leaves behind
/// must not reach the session: the markers match those of a bare bash.
#[test]
fn bash_host_prompt_state_does_not_leak_into_the_session() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let output = run_interactive_bash_with_host(
        HostStartup::File(HOSTILE_BASH_RC),
        "HOSTTRAP_ARMED=1",
        "PS1='P> '",
        "true\nfalse\n",
    );
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    assert_eq!(
        collapse_redraws(osc133_payloads(&output)),
        vec![
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("C;{aid}"),
            format!("D;0;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("C;{aid}"),
            format!("D;1;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
        ],
        "unexpected markers in {output:?}"
    );
    // A submitted line is what expands `PS0` and fires the DEBUG trap, and a
    // second prompt is what runs `PROMPT_COMMAND`.
    for leaked in ["HOSTHOOK", "<host-ps0>", "HOSTTRAP", "HOSTERR"] {
        assert!(
            !output.contains(leaked),
            "{leaked} leaked from the host file into {output:?}"
        );
    }
}

/// `PROMPT_COMMAND` entries that run before the integration's hook after an
/// empty line are prompt machinery, not a command: no `C`, and the `D` carries
/// no exit code.
#[test]
fn bash_prompt_command_entries_get_no_c_after_an_empty_line() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let hooks = "PS1='P> '\n_hook_x() { :; }\nhook_y() { :; }\n";
    // The second run uses an array where bash honours one.  The snippet only
    // parses array syntax it does not run on older bash, so it is valid on 3.2.
    let array_when_supported = "\
# PROMPT_COMMAND arrays are only honoured from bash 5.1.
if [ \"${BASH_VERSINFO[0]}\" -gt 5 ] || { [ \"${BASH_VERSINFO[0]}\" -eq 5 ] && [ \"${BASH_VERSINFO[1]}\" -ge 1 ]; }; then
	PROMPT_COMMAND=(_hook_x \"hook_y arg\")
else
	PROMPT_COMMAND='_hook_x; hook_y arg'
fi";
    for setup in ["PROMPT_COMMAND='_hook_x; hook_y arg'", array_when_supported] {
        let before = format!("{hooks}{setup}");
        let output = run_interactive_bash(&before, "", "\n");
        let aid = format!("aid=freminal-{}", reported_pid(&output));
        assert_eq!(
            collapse_redraws(osc133_payloads(&output)),
            vec![
                format!("A;{aid};cl=line;freminal_move_keys=1"),
                format!("B;{aid}"),
                format!("D;{aid}"),
                format!("A;{aid};cl=line;freminal_move_keys=1"),
                format!("B;{aid}"),
            ],
            "unexpected markers with {setup:?} in {output:?}"
        );
    }
}

/// Commands the rcfile runs after sourcing the integration happen before the
/// first prompt: no `C` for them, and so no `D` before the first `A`.
#[test]
fn bash_commands_after_the_source_get_no_c_and_the_first_prompt_no_d() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let output = run_interactive_bash("", "alias ll=ls\nPS1='P> '", "");
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    assert_eq!(
        collapse_redraws(osc133_payloads(&output)),
        vec![
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}")
        ],
        "unexpected markers in {output:?}"
    );
}

/// A stand-in for a prompt framework that wraps `PROMPT_COMMAND` the way
/// Starship does: a first entry that saves `$?` and `PIPESTATUS`, the old
/// entries, and a last entry that rebuilds PS1 from what the first one saved.
/// Both entries return the status they were handed, as Starship's do.
const FAKE_FRAMEWORK: &str = r#"
fake_pre() { FAKE_STATUS=$? FAKE_PIPE="${PIPESTATUS[*]}"; return "$FAKE_STATUS"; }
fake_post() { PS1="[fake:$FAKE_STATUS:$FAKE_PIPE]> "; return "$FAKE_STATUS"; }
"#;

/// Typed lines for the fake framework: a failure, an empty line, a pipeline.
const FAKE_FRAMEWORK_INPUT: &str = "false\n\ntrue | false | true\n";

/// Whether the first prompt of a fake-framework session carries the markers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FirstPrompt {
    /// It does.
    Wrapped,
    /// It does not: the framework rewrote `PROMPT_COMMAND` after the
    /// integration was sourced, and bash is already running that first prompt's
    /// old string, in which the framework's last entry follows the wrap.
    Unwrapped,
}

/// The markers and prompts of a session of [`FAKE_FRAMEWORK_INPUT`]: A and B
/// around every prompt exactly once (the first prompt as `first_prompt` says),
/// `C` then `D;1` for the failure, a code-less `D` for the empty line, `C` then
/// `D;0` for the pipeline; and the framework's prompt shows the status and pipe
/// status its first entry saw.
fn assert_fake_framework_session(output: &str, first_prompt: FirstPrompt) {
    let aid = format!("aid=freminal-{}", reported_pid(output));
    let mut expected = Vec::new();
    if first_prompt == FirstPrompt::Wrapped {
        expected.extend([
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
        ]);
    }
    expected.extend([
        format!("C;{aid}"),
        format!("D;1;{aid}"),
        format!("A;{aid};cl=line;freminal_move_keys=1"),
        format!("B;{aid}"),
        format!("D;{aid}"),
        format!("A;{aid};cl=line;freminal_move_keys=1"),
        format!("B;{aid}"),
        format!("C;{aid}"),
        format!("D;0;{aid}"),
        format!("A;{aid};cl=line;freminal_move_keys=1"),
        format!("B;{aid}"),
    ]);
    assert_eq!(
        collapse_redraws(osc133_payloads(output)),
        expected,
        "unexpected markers in {output:?}"
    );
    assert!(
        output.contains("[fake:1:"),
        "status of the failure in {output:?}"
    );
    assert!(
        output.contains("[fake:0:"),
        "status of the pipeline in {output:?}"
    );
    // Bash 3.2 clears PIPESTATUS whenever a DEBUG trap runs, whatever the trap
    // is, so the pipe status cannot reach a hook there (the status can).
    if bash_has_ps0() {
        assert!(
            output.contains("[fake:1:1]> "),
            "pipe status of the failure in {output:?}"
        );
        assert!(
            output.contains("[fake:0:0 1 0]> "),
            "pipe status of the pipeline in {output:?}"
        );
    } else {
        eprintln!("NOTE: bash before 4.4 clears PIPESTATUS under any DEBUG trap; not checked");
    }
}

/// A framework that rewrites `PROMPT_COMMAND` after the integration was
/// sourced, as Starship does, sets PS1 after the integration's hook ran.  The
/// A and B markers must still wrap that prompt, and `$?` and `PIPESTATUS` must
/// reach the framework's hooks unchanged.
#[test]
fn bash_prompt_framework_loaded_after_the_integration_keeps_its_markers() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let after = format!(
        "{FAKE_FRAMEWORK}PS1='P> '\nPROMPT_COMMAND=$'fake_pre\\n'\"$PROMPT_COMMAND\"$'\\nfake_post'"
    );
    let output = run_interactive_bash("", &after, FAKE_FRAMEWORK_INPUT);
    assert_fake_framework_session(&output, FirstPrompt::Unwrapped);
}

/// The same framework loaded before the integration.
#[test]
fn bash_prompt_framework_loaded_before_the_integration_keeps_its_markers() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let before = format!("{FAKE_FRAMEWORK}PS1='P> '\nPROMPT_COMMAND=$'fake_pre\\n:\\nfake_post'");
    let output = run_interactive_bash(&before, "", FAKE_FRAMEWORK_INPUT);
    assert_fake_framework_session(&output, FirstPrompt::Wrapped);
}

/// `__freminal_wrap_entry_last` makes the wrap the last entry of a string
/// `PROMPT_COMMAND`, touches no other entry's text, and is idempotent.
#[test]
fn bash_wrap_entry_is_moved_last_without_touching_other_entries() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let body = r#"
check() {
    PROMPT_COMMAND="$1"
    __freminal_wrap_entry_last
    local once="$PROMPT_COMMAND"
    __freminal_wrap_entry_last
    local nl=$'\n'
    printf 'CASE<%s>=<%s>%s\n' "${1//"$nl"/|}" "${once//"$nl"/|}" "$([ "$once" = "$PROMPT_COMMAND" ] || echo ' NOT-IDEMPOTENT')"
}
check ''
check 'a'
check 'a;__freminal_wrap_prompt'
check '__freminal_wrap_prompt;b'
check 'a;__freminal_wrap_prompt ;b;'
check 'x__freminal_wrap_prompt;y'
check 'a;__freminal_wrap_prompt_x'
check $'a\n__freminal_wrap_prompt\nb'
check $'a ; b ;\n'
check 'a;__freminal_wrap_prompt;__freminal_wrap_prompt'
"#;
    let output = run_shell(shell, "", body);
    let expect = [
        "CASE<>=<__freminal_wrap_prompt>",
        "CASE<a>=<a|__freminal_wrap_prompt>",
        "CASE<a;__freminal_wrap_prompt>=<a;__freminal_wrap_prompt>",
        "CASE<__freminal_wrap_prompt;b>=<b|__freminal_wrap_prompt>",
        "CASE<a;__freminal_wrap_prompt ;b;>=<a;b|__freminal_wrap_prompt>",
        "CASE<x__freminal_wrap_prompt;y>=<x__freminal_wrap_prompt;y|__freminal_wrap_prompt>",
        "CASE<a;__freminal_wrap_prompt_x>=<a;__freminal_wrap_prompt_x|__freminal_wrap_prompt>",
        "CASE<a|__freminal_wrap_prompt|b>=<a|b|__freminal_wrap_prompt>",
        "CASE<a ; b ;|>=<a ; b|__freminal_wrap_prompt>",
        "CASE<a;__freminal_wrap_prompt;__freminal_wrap_prompt>=<a;__freminal_wrap_prompt;__freminal_wrap_prompt>",
    ];
    let got: Vec<&str> = output.lines().filter(|l| l.starts_with("CASE<")).collect();
    assert_eq!(got, expect, "in {output:?}");
}

/// Whether the bash under test has `PS0` (4.4 and later), which is how the
/// integration learns that a command line was submitted.  Older bash (the 3.2
/// macOS ships) falls back to comparing the command with `PROMPT_COMMAND`.
fn bash_has_ps0() -> bool {
    let mut probe = Command::new(TestShell::Bash.program());
    probe.args([
        "-c",
        r#"printf '%s %s' "${BASH_VERSINFO[0]}" "${BASH_VERSINFO[1]}""#,
    ]);
    isolate_shell_env(&mut probe);
    let out = probe.output().expect("run bash");
    assert!(
        out.status.success(),
        "the bash version probe failed with {}: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut parts = text
        .split_whitespace()
        .map(|n| n.parse::<u32>().unwrap_or(0));
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    (major, minor) >= (4, 4)
}

/// The `PS0` fragment the integration appends, read from the script itself.
fn ps0_fragment() -> String {
    run_shell(
        TestShell::Bash,
        "",
        r#"printf '%s' "$__FREMINAL_PS0_FRAGMENT""#,
    )
}

/// With `promptvars` off bash prints `PS0` as text instead of expanding it.
/// The integration keeps its fragment out of `PS0` then and decides the C
/// marker from the text match: a typed command gets its `C` and its status, an
/// empty line neither.  The same on every bash (3.2 has no `PS0` and already
/// uses the text match).
#[test]
fn bash_with_promptvars_off_prints_no_fragment_and_still_marks_commands() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let output = run_interactive_bash("PS1='P> '", "shopt -u promptvars", "false\n\n");
    assert!(
        !output.contains("__FREMINAL_PS0_ANCHOR"),
        "PS0 fragment printed as text in {output:?}"
    );
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    // The prompt-start marker's option reference is printed as text too, which
    // the terminal reads as an unknown option.
    let a = format!("A;{aid};cl=line${{__FREMINAL_MOVE_OPT}}");
    assert_eq!(
        collapse_redraws(osc133_payloads(&output)),
        vec![
            a.clone(),
            format!("B;{aid}"),
            format!("C;{aid}"),
            format!("D;1;{aid}"),
            a.clone(),
            format!("B;{aid}"),
            format!("D;{aid}"),
            a,
            format!("B;{aid}"),
        ],
        "unexpected markers in {output:?}"
    );
}

/// The copies of the fragment in each `PS0` dump, in order.
fn dumped_fragment_copies(output: &str, fragment: &str) -> Vec<usize> {
    output
        .split("PS0END:")
        .skip(1)
        .map(|chunk| {
            let line = chunk.lines().next().unwrap_or_default();
            if fragment.is_empty() {
                0
            } else {
                line.matches(fragment).count()
            }
        })
        .collect()
}

/// The option is read at every prompt: off, the fragment is not in `PS0`; after
/// a typed `shopt -s promptvars` it is back exactly once and the `PS0` signal
/// marks the next command (bash before 4.4 has no `PS0`: no fragment, and the
/// text match marks it).
#[test]
fn bash_promptvars_turned_on_again_restores_the_fragment_once() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let fragment = ps0_fragment();
    // A short typed line: bash 3.2 scrolls a long one horizontally and
    // redraws the prompt in pieces.
    let after = format!("dump_ps0() {{ {PS0_DUMP}}}\nshopt -u promptvars");
    let input = "dump_ps0\nshopt -s promptvars\nfalse\ndump_ps0\n";
    let output = run_interactive_bash("PS1='P> '", &after, input);
    let expected_copies = if bash_has_ps0() {
        vec![0, 1]
    } else {
        vec![0, 0]
    };
    assert_eq!(
        dumped_fragment_copies(&output, &fragment),
        expected_copies,
        "in {output:?}"
    );
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    // While `promptvars` is off the prompt-start marker's option reference is
    // printed as text (the first two prompts); once it is on again it expands.
    let literal_a = format!("A;{aid};cl=line${{__FREMINAL_MOVE_OPT}}");
    let expanded_a = format!("A;{aid};cl=line;freminal_move_keys=1");
    let mut expected = vec![literal_a.clone(), format!("B;{aid}")];
    for (index, status) in ["0", "0", "1", "0"].into_iter().enumerate() {
        expected.push(format!("C;{aid}"));
        expected.push(format!("D;{status};{aid}"));
        expected.push(if index == 0 {
            literal_a.clone()
        } else {
            expanded_a.clone()
        });
        expected.push(format!("B;{aid}"));
    }
    assert_eq!(
        collapse_redraws(osc133_payloads(&output)),
        expected,
        "unexpected markers in {output:?}"
    );
}

/// A typed command that is textually a `PROMPT_COMMAND` entry is still a
/// command: on bash 4.4+ it gets its `C` and its exit status, and an empty line
/// still gets neither.  Older bash cannot tell them apart and documents the
/// limit: the typed `false` gets no `C` and the `D` carries no code.
#[test]
fn bash_typed_command_equal_to_a_prompt_command_entry_still_gets_c() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let output = run_interactive_bash("PS1='P> '\nPROMPT_COMMAND=false", "", "false\n\n");
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    let expected: Vec<String> = if bash_has_ps0() {
        vec![
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("C;{aid}"),
            format!("D;1;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("D;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
        ]
    } else {
        vec![
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("D;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("D;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
        ]
    };
    assert_eq!(
        collapse_redraws(osc133_payloads(&output)),
        expected,
        "unexpected markers in {output:?}"
    );
}

/// Rendering `${PS0@P}` from a function (a prompt framework showing or timing
/// its prompt) is not a submission: the hook entry after an empty line gets no
/// `C`.  Needs `${PS0@P}`, so only on bash 4.4+.
#[test]
fn bash_rendering_ps0_from_a_function_is_not_a_submission() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    if !bash_has_ps0() {
        eprintln!("SKIP: this bash has no PS0 to render (before 4.4)");
        return;
    }
    let before =
        "PS1='P> '\nrender_ps0() { local rendered=\"${PS0@P}\"; }\nPROMPT_COMMAND=render_ps0";
    let output = run_interactive_bash(before, "", "\n");
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    assert_eq!(
        collapse_redraws(osc133_payloads(&output)),
        vec![
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("D;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
        ],
        "unexpected markers in {output:?}"
    );
}

/// The last typed line of the PS0 tests: prints the final `PS0` value after
/// the `PS0END:` label.  `<ps0>` has been printed once per submitted line
/// before it, this line included.
///
/// The label is assembled by `printf` so that a shell which echoes typed lines
/// (readline does, in the older bashes) does not put it in the output twice.
const PS0_DUMP: &str = "printf 'PS0%s:%s\\n' END \"$PS0\"\n";

/// `(<ps0> count before the dump, copies of the integration's fragment in the
/// dumped PS0)`.
fn ps0_counts(output: &str, fragment: &str) -> (usize, usize) {
    let (before, dump) = output
        .split_once("PS0END:")
        .unwrap_or_else(|| panic!("no PS0END in {output:?}"));
    let dumped = dump.lines().next().unwrap_or_default();
    let copies = if fragment.is_empty() {
        0
    } else {
        dumped.matches(fragment).count()
    };
    (before.matches("<ps0>").count(), copies)
}

/// A user `PS0` set before sourcing keeps printing, once per submitted line,
/// and the fragment is appended to it once, however many prompts pass.  Bash
/// without PS0 never expands it, and the script leaves it alone.
#[test]
fn bash_user_ps0_is_kept_and_the_fragment_appended_once() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let fragment = ps0_fragment();
    let input = format!("true\n\ntrue\n{PS0_DUMP}");
    let output = run_interactive_bash("PS1='P> '\nPS0='<ps0>'", "", &input);
    let (printed, copies) = ps0_counts(&output, &fragment);
    if bash_has_ps0() {
        assert_eq!((printed, copies), (3, 1), "in {output:?}");
        let aid = format!("aid=freminal-{}", reported_pid(&output));
        let payloads = collapse_redraws(osc133_payloads(&output));
        assert_eq!(
            payloads.iter().filter(|p| p.starts_with("C;")).count(),
            3,
            "one C per command in {payloads:?} ({aid})"
        );
    } else {
        assert_eq!((printed, copies), (0, 0), "in {output:?}");
        assert!(
            output.contains("PS0END:<ps0>\n"),
            "PS0 untouched: {output:?}"
        );
    }
}

/// A `PS0` assigned after the script was sourced replaces ours; the prompt
/// hook puts the fragment back, so each command still gets one `C` and the
/// user's output is unchanged.
#[test]
fn bash_ps0_set_after_sourcing_is_rearmed_by_the_prompt_hook() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let fragment = ps0_fragment();
    let input = format!("true\ntrue\n{PS0_DUMP}");
    let output = run_interactive_bash("", "PS1='P> '\nPS0='<ps0>'", &input);
    let (printed, copies) = ps0_counts(&output, &fragment);
    let payloads = collapse_redraws(osc133_payloads(&output));
    let cs = payloads.iter().filter(|p| p.starts_with("C;")).count();
    if bash_has_ps0() {
        assert_eq!((printed, copies, cs), (3, 1, 3), "in {output:?}");
    } else {
        assert_eq!((printed, copies), (0, 0), "in {output:?}");
    }
}

/// A `PS0` inherited from a parent freminal shell already holds the fragment;
/// it is not given a second copy.
#[test]
fn bash_inherited_ps0_already_holding_the_fragment_is_not_duplicated() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let fragment = ps0_fragment();
    let before = format!(
        "PS1='P> '\nexport PS0={}",
        quote(&format!("<ps0>{fragment}"))
    );
    let input = format!("true\n\ntrue\n{PS0_DUMP}");
    let output = run_interactive_bash(&before, "", &input);
    let (printed, copies) = ps0_counts(&output, &fragment);
    if bash_has_ps0() {
        assert_eq!((printed, copies), (3, 1), "in {output:?}");
    } else {
        assert_eq!((printed, copies), (0, 0), "in {output:?}");
    }
}

/// The click-to-move option the prompt-start marker carries.  bash and zsh
/// always ask with `cl=line` and the private move keys.  fish asks natively on
/// 4.1 and later, so the option follows the host fish: the test body prints it
/// as a `CLICK:` line, and it must be one of the three forms.
fn prompt_start_option(shell: TestShell, output: &str) -> String {
    if !matches!(shell, TestShell::Fish) {
        return "cl=line;freminal_move_keys=1".to_string();
    }
    let option = output
        .lines()
        .find_map(|line| line.strip_prefix("CLICK:"))
        .unwrap_or_else(|| panic!("no CLICK line in {output:?}"))
        .to_string();
    assert!(
        ["click_events=1", "cl=line;freminal_move_keys=1", "cl=line"].contains(&option.as_str()),
        "unexpected fish option {option:?}"
    );
    option
}

/// The markers of one prompt, one command that failed with status 3, and a
/// second prompt.  The first prompt closes no block.
fn check_cycle(shell: TestShell, output: &str) {
    let pid = reported_pid(output);
    let aid = format!("aid=freminal-{pid}");
    let click = prompt_start_option(shell, output);
    let expected = vec![
        format!("A;{aid};{click}"),
        format!("B;{aid}"),
        format!("C;{aid}"),
        format!("D;3;{aid}"),
        format!("A;{aid};{click}"),
        format!("B;{aid}"),
    ];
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
    let body = format!(
        r#"{BASH_RENDER_PS1}
__freminal_debug_trap() {{ :; }}
PS1='$ '
__freminal_prompt_command
__freminal_wrap_prompt
__render_ps1
__freminal_emit_c
(exit 3)
__freminal_prompt_command
__freminal_wrap_prompt
__render_ps1
printf '\nPID:%s\n' "$$"
"#
    );
    let output = run_shell(shell, "", &body);
    check_cycle(shell, &output);
}

/// After an empty line no command ran, so `$?` is stale: the next prompt's `D`
/// carries no exit code (and the very first prompt sends none at all).
#[test]
fn bash_prompt_without_a_command_sends_d_without_a_code() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let body = format!(
        r#"{BASH_RENDER_PS1}
__freminal_debug_trap() {{ :; }}
PS1='$ '
(exit 1)
__freminal_prompt_command
__freminal_wrap_prompt
__render_ps1
(exit 1)
__freminal_prompt_command
__freminal_wrap_prompt
__render_ps1
printf '\nPID:%s\n' "$$"
"#
    );
    let output = run_shell(shell, "", &body);
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    assert_eq!(
        osc133_payloads(&output),
        vec![
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("D;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
        ],
        "unexpected markers in {output:?}"
    );
}

/// The zsh counterpart of the bash test above.
#[test]
fn zsh_prompt_without_a_command_sends_d_without_a_code() {
    let shell = TestShell::Zsh;
    if !shell.is_installed() {
        eprintln!("SKIP: zsh is not installed");
        return;
    }
    let body = r#"
PROMPT='> '
(exit 1)
__freminal_precmd
print -rn -- ${(%)PROMPT}
(exit 1)
__freminal_precmd
print -rn -- ${(%)PROMPT}
print "\nPID:$$"
"#;
    let output = run_shell(shell, "", body);
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    assert_eq!(
        osc133_payloads(&output),
        vec![
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("D;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
        ],
        "unexpected markers in {output:?}"
    );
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
    check_cycle(shell, &output);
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
echo CLICK:$__freminal_click_opt
echo PID:$fish_pid
";
    let output = run_shell(shell, "", body);
    check_cycle(shell, &output);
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
echo CLICK:$__freminal_click_opt
echo PID:$fish_pid
";
    let output = run_shell(shell, "", body);
    let aid = format!("aid=freminal-{}", reported_pid(&output));
    let click = prompt_start_option(shell, &output);
    assert_eq!(
        osc133_payloads(&output),
        vec![
            format!("A;{aid};{click}"),
            format!("B;{aid}"),
            format!("D;{aid}"),
            format!("A;{aid};{click}"),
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

/// After a prompt that arrived wrapped with a parent shell's aid was re-wrapped
/// (`PARENT:<prompt>`), exactly one A and one B remain, both with this shell's
/// aid.  The parent aid is `freminal-0111`: no pid starts with `0`, so the
/// current aid can never contain it.
fn assert_one_current_wrap(output: &str) {
    let aid = format!("aid=freminal-{}", reported_pid(output));
    // The hooks' own output (OSC 7) can precede the label on its line.
    let (_, after_label) = output
        .split_once("PARENT:")
        .unwrap_or_else(|| panic!("no PARENT line in {output:?}"));
    let parent = after_label.lines().next().unwrap_or_default();
    assert_eq!(
        parent.matches("133;A;").count(),
        1,
        "A wrappers: {parent:?}"
    );
    assert_eq!(
        parent.matches("133;B;").count(),
        1,
        "B wrappers: {parent:?}"
    );
    assert_eq!(parent.matches(aid.as_str()).count(), 2, "aid: {parent:?}");
    assert!(!parent.contains("freminal-0111"), "parent aid: {parent:?}");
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

# A prompt exported by a parent started by an older freminal has the marker
# without the click option; one from this version has it.
PROMPT=$'%{\033]133;A;aid=freminal-0111\007%}old> %{\033]133;B;aid=freminal-0111\007%}'
__freminal_strip_prompt_wrap
print -r -- "V7:$PROMPT"
PROMPT=$'%{\033]133;A;aid=freminal-0111;cl=line;freminal_move_keys=1\007%}new> %{\033]133;B;aid=freminal-0111\007%}'
__freminal_strip_prompt_wrap
print -r -- "V8:$PROMPT"
PROMPT=$'%{\033]133;A;aid=freminal-0111;cl=word\007%}odd> '
__freminal_strip_prompt_wrap
print -r -- "ODD:$PROMPT"

# A prompt inherited from a parent freminal shell carries the parent's aid.
PROMPT=$'%{\033]133;A;aid=freminal-0111;cl=line;freminal_move_keys=1\007%}parent> %{\033]133;B;aid=freminal-0111\007%}'
__freminal_precmd
print -r -- "PARENT:$PROMPT"
print "PID:$$"
"#;
    let output = run_shell(shell, "", body);
    assert_one_current_wrap(&output);
    assert!(output.contains("OLD:user %# \n"), "old wrap: {output:?}");
    assert!(output.contains("WRAPPED:yes\n"), "new wrap: {output:?}");
    assert!(output.contains("NEW:user> \n"), "new wrap: {output:?}");
    assert!(output.contains("V7:old> \n"), "v7 marker: {output:?}");
    assert!(output.contains("V8:new> \n"), "v8 marker: {output:?}");
    assert!(
        output.contains("ODD:%{\u{1b}]133;A;aid=freminal-0111;cl=word\u{7}%}odd> "),
        "other option stays: {output:?}"
    );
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
__freminal_wrap_prompt
case "$PS1" in
*'133;A;aid=freminal-'*'133;B;aid=freminal-'*) printf 'WRAPPED:yes\n' ;;
*) printf 'WRAPPED:no\n' ;;
esac
__freminal_strip_ps1_wrap
printf 'NEW:%s\n' "$PS1"

PS1='\[\033]133;A;aid=someone-else\007\]mine $ '
__freminal_strip_ps1_wrap
printf 'OTHER:%s\n' "$PS1"

# A prompt exported by a parent started by an older freminal has the marker
# without the click option; one from this version has it.
PS1='\[\033]133;A;aid=freminal-0111\007\]old> \[\033]133;B;aid=freminal-0111\007\]'
__freminal_strip_ps1_wrap
printf 'V7:%s\n' "$PS1"
PS1='\[\033]133;A;aid=freminal-0111;cl=line${__FREMINAL_MOVE_OPT}\007\]new> \[\033]133;B;aid=freminal-0111\007\]'
__freminal_strip_ps1_wrap
printf 'V8:%s\n' "$PS1"
PS1='\[\033]133;A;aid=freminal-0111;cl=word\007\]odd> '
__freminal_strip_ps1_wrap
printf 'ODD:%s\n' "$PS1"

# A prompt inherited from a parent freminal shell carries the parent's aid.
PS1='\[\033]133;A;aid=freminal-0111;cl=line${__FREMINAL_MOVE_OPT}\007\]parent> \[\033]133;B;aid=freminal-0111\007\]'
__freminal_prompt_command
__freminal_wrap_prompt
printf 'PARENT:%s\n' "$PS1"
printf 'PID:%s\n' "$$"
"#;
    let output = run_shell(shell, "", body);
    assert_one_current_wrap(&output);
    assert!(output.contains("OLD:user $ \n"), "old wrap: {output:?}");
    assert!(output.contains("WRAPPED:yes\n"), "new wrap: {output:?}");
    assert!(output.contains("NEW:user> \n"), "new wrap: {output:?}");
    assert!(output.contains("V7:old> \n"), "v7 marker: {output:?}");
    assert!(output.contains("V8:new> \n"), "v8 marker: {output:?}");
    assert!(
        output.contains(r"ODD:\[\033]133;A;aid=freminal-0111;cl=word\007\]odd> "),
        "other option stays: {output:?}"
    );
    assert!(
        output.contains(r"OTHER:\[\033]133;A;aid=someone-else\007\]mine $ "),
        "user text: {output:?}"
    );
}

/// A child bash that inherits the exported, wrapped `PS1` without loading the
/// integration must not ask for the private move keys: it has no way to bind
/// them.  With `promptvars` on the option's variable is unset in the child and
/// expands to nothing, leaving the plain `cl=line` (arrow keys); with it off the
/// reference is printed as text, which is an option the terminal does not know,
/// and the arrows are used then too.
///
/// The child is started with `--norc`: an interactive bash reads the host's
/// system bashrc (`/etc/bash.bashrc` on Debian, `/etc/bashrc` on macOS and
/// NixOS) even with `--rcfile`, and those files replace `PS1` (NixOS's only
/// when `TERM` is not `dumb`), which would leave the child no inherited prompt
/// to test.  `promptvars` is set on the command line instead.
#[test]
fn bash_child_without_the_script_does_not_ask_for_the_private_move_keys() {
    let shell = TestShell::Bash;
    if !shell.is_installed() {
        eprintln!("SKIP: bash is not installed");
        return;
    }
    let body = r#"
PS1='user> '
__freminal_prompt_command
__freminal_wrap_prompt
export PS1
printf 'ENV:%s\n' "$(declare -p __FREMINAL_MOVE_OPT)"
printf 'CHILD-ON\n'
printf 'true\n' | bash --norc --noprofile --noediting -O promptvars -i 2>&1
printf 'CHILD-OFF\n'
printf 'true\n' | bash --norc --noprofile --noediting +O promptvars -i 2>&1
printf 'END\n'
"#;
    let output = run_shell(shell, "", body);
    assert!(
        !output.contains("declare -x __FREMINAL_MOVE_OPT"),
        "the option variable was exported: {output:?}"
    );
    let section = |from: &str, to: &str| -> Vec<String> {
        let start = output
            .find(from)
            .unwrap_or_else(|| panic!("no {from} in {output:?}"));
        let end = output
            .find(to)
            .unwrap_or_else(|| panic!("no {to} in {output:?}"));
        osc133_payloads(&output[start..end])
    };
    let on = section("CHILD-ON\n", "CHILD-OFF\n");
    let off = section("CHILD-OFF\n", "END\n");
    let a_payload = |payloads: &[String]| -> String {
        payloads
            .iter()
            .find(|payload| payload.starts_with("A;"))
            .unwrap_or_else(|| panic!("no A marker in {payloads:?}"))
            .clone()
    };
    let on_a = a_payload(&on);
    let off_a = a_payload(&off);
    assert!(
        on_a.starts_with("A;aid=freminal-") && on_a.ends_with(";cl=line"),
        "promptvars on: {on_a:?}"
    );
    assert!(
        off_a.starts_with("A;aid=freminal-") && off_a.contains(";cl=line"),
        "promptvars off: {off_a:?}"
    );
    assert!(!on_a.contains("freminal_move_keys"), "{on_a:?}");
    assert!(!off_a.contains("freminal_move_keys"), "{off_a:?}");
}

/// The option fish puts on the prompt-start marker for `version`, asked of the
/// real function with a stubbed version.
fn fish_click_option_for(version: &str) -> String {
    let body = format!(
        "echo CLICK:(__freminal_click_option {})",
        quote_for(TestShell::Fish, version)
    );
    let output = run_shell(TestShell::Fish, "", &body);
    output
        .lines()
        .find_map(|line| line.strip_prefix("CLICK:"))
        .unwrap_or_else(|| panic!("no CLICK line in {output:?}"))
        .to_string()
}

/// fish 4.1 and later handle clicks themselves and are told so; 3.1 to 4.0.x
/// get the private move keys; older fish, and a version string that cannot be
/// read, get the plain `cl=line` option.
#[test]
fn fish_click_option_follows_the_version() {
    if !TestShell::Fish.is_installed() {
        eprintln!("SKIP: fish is not installed");
        return;
    }
    for version in ["4.1.0", "4.1.2", "4.2b1", "4.10.0", "4.1.0-beta1", "5.0.0"] {
        assert_eq!(
            fish_click_option_for(version),
            "click_events=1",
            "{version}"
        );
    }
    for version in ["4.0.2", "4.0.0", "4.0.8", "3.7.1", "3.1.0", "3.1.2"] {
        assert_eq!(
            fish_click_option_for(version),
            "cl=line;freminal_move_keys=1",
            "{version}"
        );
    }
    for version in ["3.0.0", "3.0.2", "2.7.1", "", "garbage", "4"] {
        assert_eq!(fish_click_option_for(version), "cl=line", "{version}");
    }
}

/// The key-binding variant the script picks for `version`, asked of the real
/// function with a stubbed version.
fn fish_move_variant_for(version: &str) -> String {
    let body = format!(
        "echo VARIANT:(__freminal_move_variant {})",
        quote_for(TestShell::Fish, version)
    );
    let output = run_shell(TestShell::Fish, "", &body);
    output
        .lines()
        .find_map(|line| line.strip_prefix("VARIANT:"))
        .unwrap_or_else(|| panic!("no VARIANT line in {output:?}"))
        .to_string()
}

/// fish 4.1 and later place the cursor themselves, 4.0.x has the move-only
/// `*-char-passive` functions, 3.1 and later 3.x move with `commandline -C`, and
/// anything older (fish before 3.1 erases bindings made before its defaults
/// install) or unreadable binds nothing.
#[test]
fn fish_move_variant_follows_the_version() {
    if !TestShell::Fish.is_installed() {
        eprintln!("SKIP: fish is not installed");
        return;
    }
    for (version, variant) in [
        ("5.0.0", "native"),
        ("4.10.0", "native"),
        ("4.1.0", "native"),
        ("4.0.8", "passive"),
        ("4.0.0", "passive"),
        ("3.7.1", "commandline"),
        ("3.1.0", "commandline"),
        ("3.0.2", "none"),
        ("3.0.0", "none"),
        ("2.7.1", "none"),
        ("", "none"),
        ("garbage", "none"),
        ("4", "none"),
    ] {
        assert_eq!(fish_move_variant_for(version), variant, "{version}");
    }
}
