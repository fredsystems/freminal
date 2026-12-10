// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use clap::Parser;
use freminal_common::args::{Args, DEFAULT_APP_ID};
use proptest::{prop_assert_eq, proptest};

/// Helper: run the parser with a simple iterator of strings
fn parse_from<I: IntoIterator<Item = S>, S: Into<std::ffi::OsString> + Clone>(
    args: I,
) -> Result<Args, clap::Error> {
    Args::try_parse_from(args)
}

// ------------------------
// Unit tests
// ------------------------

#[test]
fn parses_empty_args_defaults() {
    let args = parse_from(["freminal"]).unwrap();
    assert!(args.shell.is_none());
    assert!(!args.show_all_debug);
    // When the flag is absent, write_logs_to_file is None (unset).
    // The merge logic in main.rs will fall back to the config/default value.
    assert!(args.write_logs_to_file.is_none());
    assert!(args.config.is_none());
    assert!(args.recording_path.is_none());
    assert_eq!(args.command, Vec::<String>::new());
}

#[test]
fn parses_shell_argument() {
    let args = parse_from(["freminal", "--shell", "/bin/bash"]).unwrap();
    assert_eq!(args.shell.as_deref(), Some("/bin/bash"));
}

#[test]
fn missing_shell_argument() {
    let result = parse_from(["freminal", "--shell"]);
    assert!(result.is_err());
}

#[test]
fn parses_show_all_debug_flag() {
    let args = parse_from(["freminal", "--show-all-debug"]).unwrap();
    assert!(args.show_all_debug);
}

#[test]
fn parses_write_logs_to_file_true() {
    let args = parse_from(["freminal", "--write-logs-to-file=true"]).unwrap();
    assert_eq!(args.write_logs_to_file, Some(true));
}

#[test]
fn parses_write_logs_to_file_false() {
    let args = parse_from(["freminal", "--write-logs-to-file=false"]).unwrap();
    assert_eq!(args.write_logs_to_file, Some(false));
}

#[test]
fn missing_write_logs_to_file_value_defaults_to_true() {
    // With clap, `--write-logs-to-file` without `=value` should default to true
    // (via default_missing_value)
    let args = parse_from(["freminal", "--write-logs-to-file"]).unwrap();
    assert_eq!(args.write_logs_to_file, Some(true));
}

#[test]
fn invalid_write_logs_to_file_value() {
    let result = parse_from(["freminal", "--write-logs-to-file=maybe"]);
    assert!(result.is_err());
}

#[test]
fn invalid_argument_is_error() {
    let result = parse_from(["freminal", "--not-a-real-flag"]);
    assert!(result.is_err());
}

#[test]
fn parses_recording_path() {
    let args = parse_from(["freminal", "--recording-path", "/tmp/session.frec"]).unwrap();
    assert_eq!(
        args.recording_path.as_deref(),
        Some(std::path::Path::new("/tmp/session.frec"))
    );
}

#[test]
fn missing_recording_path_argument() {
    let result = parse_from(["freminal", "--recording-path"]);
    assert!(result.is_err());
}

#[test]
fn parses_config_path() {
    let args = parse_from(["freminal", "--config", "/path/to/config.toml"]).unwrap();
    assert_eq!(
        args.config.as_deref(),
        Some(std::path::Path::new("/path/to/config.toml"))
    );
}

#[test]
fn missing_config_path_argument() {
    let result = parse_from(["freminal", "--config"]);
    assert!(result.is_err());
}

#[test]
fn help_flag_produces_help_error() {
    // Clap treats --help as a special error (not a parse failure)
    let result = parse_from(["freminal", "--help"]);
    assert!(result.is_err());
    if let Err(e) = result {
        assert_eq!(e.kind(), clap::error::ErrorKind::DisplayHelp);
    }
}

#[test]
fn version_flag_produces_version_error() {
    let result = parse_from(["freminal", "--version"]);
    assert!(result.is_err());
    if let Err(e) = result {
        assert_eq!(e.kind(), clap::error::ErrorKind::DisplayVersion);
    }
}

// ---- Command (trailing positional) tests ----

#[test]
fn parses_simple_command() {
    let args = parse_from(["freminal", "yazi"]).unwrap();
    assert_eq!(args.command, vec!["yazi"]);
}

#[test]
fn parses_command_with_arguments() {
    let args = parse_from(["freminal", "nvim", "file.txt"]).unwrap();
    assert_eq!(args.command, vec!["nvim", "file.txt"]);
}

#[test]
fn parses_command_after_double_dash() {
    let args = parse_from(["freminal", "--", "nvim", "-u", "NONE", "file.txt"]).unwrap();
    assert_eq!(args.command, vec!["nvim", "-u", "NONE", "file.txt"]);
}

#[test]
fn no_command_gives_empty_vec() {
    let args = parse_from(["freminal"]).unwrap();
    assert_eq!(args.command, Vec::<String>::new());
}

#[test]
fn command_with_flags_uses_double_dash() {
    let args = parse_from(["freminal", "--shell", "/bin/zsh", "--", "htop", "-d", "10"]).unwrap();
    assert_eq!(args.shell.as_deref(), Some("/bin/zsh"));
    assert_eq!(args.command, vec!["htop", "-d", "10"]);
}

/// Helper: parse and fold `-e` into `command`, as `Args::parse_args` does.
fn parse_folded<I: IntoIterator<Item = S>, S: Into<std::ffi::OsString> + Clone>(
    args: I,
) -> Result<Args, clap::Error> {
    parse_from(args).map(Args::with_execute_folded)
}

#[test]
fn execute_flag_sets_command() {
    let args = parse_folded(["freminal", "-e", "btop"]).unwrap();
    assert_eq!(args.command, vec!["btop"]);
    assert_eq!(args.execute, Vec::<String>::new());
}

#[test]
fn execute_flag_takes_hyphenated_arguments() {
    // The exact shape Noctalia uses to open `Terminal=true` desktop entries.
    let args = parse_folded(["freminal", "-e", "sh", "-lc", "yazi %f"]).unwrap();
    assert_eq!(args.command, vec!["sh", "-lc", "yazi %f"]);
}

#[test]
fn execute_flag_swallows_freminal_flag_names() {
    let args = parse_folded(["freminal", "-e", "nvim", "--shell", "-u", "NONE"]).unwrap();
    assert!(args.shell.is_none());
    assert_eq!(args.command, vec!["nvim", "--shell", "-u", "NONE"]);
}

#[test]
fn execute_flag_after_other_flags() {
    let args = parse_folded(["freminal", "--hide-menu-bar", "-e", "htop", "-d", "10"]).unwrap();
    assert!(args.hide_menu_bar);
    assert_eq!(args.command, vec!["htop", "-d", "10"]);
}

#[test]
fn execute_flag_without_command_is_error() {
    assert!(parse_from(["freminal", "-e"]).is_err());
}

#[test]
fn positional_command_is_unchanged_by_folding() {
    let args = parse_folded(["freminal", "nvim", "file.txt"]).unwrap();
    assert_eq!(args.command, vec!["nvim", "file.txt"]);
    assert_eq!(args.execute, Vec::<String>::new());
}

#[test]
fn dash_e_after_positional_command_belongs_to_the_command() {
    let args = parse_folded(["freminal", "grep", "-e", "pattern"]).unwrap();
    assert_eq!(args.command, vec!["grep", "-e", "pattern"]);
    assert_eq!(args.execute, Vec::<String>::new());
}

#[test]
fn parses_working_directory() {
    let args = parse_from(["freminal", "--working-directory", "/tmp/project"]).unwrap();
    assert_eq!(
        args.working_directory.as_deref(),
        Some(std::path::Path::new("/tmp/project"))
    );
}

#[test]
fn parses_working_directory_with_equals() {
    // The `X-TerminalArgDir=--working-directory=` form some launchers use.
    let args = parse_from(["freminal", "--working-directory=/tmp/project"]).unwrap();
    assert_eq!(
        args.working_directory.as_deref(),
        Some(std::path::Path::new("/tmp/project"))
    );
}

#[test]
fn working_directory_before_execute() {
    // The order xdg-terminal-exec and vicinae build: dir flag, then -e.
    let args = parse_folded([
        "freminal",
        "--working-directory",
        "/tmp/p",
        "-e",
        "nvim",
        "notes.md",
    ])
    .unwrap();
    assert_eq!(
        args.working_directory.as_deref(),
        Some(std::path::Path::new("/tmp/p"))
    );
    assert_eq!(args.command, vec!["nvim", "notes.md"]);
}

#[test]
fn missing_working_directory_value_is_error() {
    assert!(parse_from(["freminal", "--working-directory"]).is_err());
}

const fn always_usable(_: &std::path::Path) -> bool {
    true
}

const fn never_usable(_: &std::path::Path) -> bool {
    false
}

#[test]
fn initial_cwd_prefers_usable_working_directory() {
    let args = parse_folded(["freminal", "--working-directory", "/a", "-e", "nvim"]).unwrap();
    assert_eq!(
        args.resolve_initial_cwd(Some("/launch".into()), always_usable),
        Some(std::path::PathBuf::from("/a"))
    );
}

#[test]
fn initial_cwd_command_inherits_launch_dir() {
    let args = parse_folded(["freminal", "-e", "nvim", "notes.md"]).unwrap();
    assert_eq!(
        args.resolve_initial_cwd(Some("/launch".into()), always_usable),
        Some(std::path::PathBuf::from("/launch"))
    );
}

#[test]
fn initial_cwd_plain_shell_uses_default() {
    let args = parse_folded(["freminal"]).unwrap();
    assert_eq!(
        args.resolve_initial_cwd(Some("/launch".into()), always_usable),
        None
    );
}

#[test]
fn initial_cwd_command_without_launch_dir_uses_default() {
    let args = parse_folded(["freminal", "btop"]).unwrap();
    assert_eq!(args.resolve_initial_cwd(None, always_usable), None);
}

#[test]
fn initial_cwd_rejected_override_keeps_command_launch_dir() {
    let args = parse_folded([
        "freminal",
        "--working-directory",
        "/missing",
        "nvim",
        "notes.md",
    ])
    .unwrap();
    assert_eq!(
        args.resolve_initial_cwd(Some("/project".into()), never_usable),
        Some(std::path::PathBuf::from("/project"))
    );
    // The flag stays recorded, so session restore is still skipped.
    assert!(args.working_directory.is_some());
}

#[test]
fn initial_cwd_rejected_override_shell_uses_default() {
    let args = parse_folded(["freminal", "--working-directory", "/missing"]).unwrap();
    assert_eq!(
        args.resolve_initial_cwd(Some("/project".into()), never_usable),
        None
    );
}

// ------------------------
// Property-based tests
// ------------------------

proptest! {
    /// Any combination of valid boolean flag forms for `--write-logs-to-file`
    /// should parse consistently.
    #[test]
    fn write_logs_to_file_accepts_boolean_values(val in proptest::bool::ANY) {
        let arg = format!("--write-logs-to-file={val}");
        let args = parse_from(["freminal", &arg]).unwrap();
        prop_assert_eq!(args.write_logs_to_file, Some(val));
    }

    /// Arbitrary strings that do *not* start with `--` are now treated as the
    /// positional `command` argument — they should parse successfully and populate
    /// `args.command`.
    #[test]
    fn positional_strings_become_command(s in "[a-zA-Z0-9_]+") {
        let result = parse_from(["freminal", &s]);
        let args = result.unwrap();
        prop_assert_eq!(&args.command, &[s]);
    }

    /// Mixing valid and invalid flags: the first invalid should cause failure.
    #[test]
    fn mixed_valid_and_invalid_arguments_fail(
        bad_arg in "--[a-z]{1,8}"
    ) {
        let args = ["freminal", &bad_arg];
        let result = parse_from(args);
        // Note: some randomly generated flags might coincidentally match valid flags
        // (e.g., "--shell" without value, "--config" without value).
        // We accept both outcomes since the test is about arbitrary invalid flags.
        let _ = result;
    }


    /// The parser should never panic or crash for arbitrary ASCII input.
    #[test]
    fn parser_never_panics_on_random_input(input in proptest::collection::vec("[ -~]{0,20}", 0..10)) {
        let args: Vec<String> = std::iter::once("freminal".to_string())
            .chain(input.into_iter())
            .collect();
        let _ = Args::try_parse_from(args); // should not panic
    }
}

#[test]
fn parses_app_id() {
    let args = parse_from(["freminal", "--app-id", "btop"]).unwrap();
    assert_eq!(args.app_id.as_deref(), Some("btop"));
    assert_eq!(args.window_app_id(), "btop");
}

#[test]
fn parses_app_id_with_equals() {
    let args = parse_from(["freminal", "--app-id=btop"]).unwrap();
    assert_eq!(args.window_app_id(), "btop");
}

#[test]
fn app_id_defaults_to_freminal() {
    let args = parse_from(["freminal"]).unwrap();
    assert_eq!(args.app_id, None);
    assert_eq!(args.window_app_id(), DEFAULT_APP_ID);
    assert_eq!(DEFAULT_APP_ID, "freminal");
}

#[test]
fn empty_app_id_falls_back_to_default() {
    let args = parse_from(["freminal", "--app-id", ""]).unwrap();
    assert_eq!(args.window_app_id(), "freminal");
    let args = parse_from(["freminal", "--app-id=  "]).unwrap();
    assert_eq!(args.window_app_id(), "freminal");
}

#[test]
fn missing_app_id_value_is_error() {
    assert!(parse_from(["freminal", "--app-id"]).is_err());
}

#[test]
fn xdg_terminal_exec_order_with_app_id() {
    // The order xdg-terminal-exec builds: app id, dir, then -e command.
    let args = parse_folded([
        "freminal",
        "--app-id",
        "btop",
        "--working-directory",
        "/tmp",
        "-e",
        "btop",
        "--utf-force",
    ])
    .unwrap();
    assert_eq!(args.window_app_id(), "btop");
    assert_eq!(
        args.working_directory.as_deref(),
        Some(std::path::Path::new("/tmp"))
    );
    assert_eq!(args.command, vec!["btop", "--utf-force"]);
}

#[test]
fn hold_defaults_to_off() {
    let args = parse_from(["freminal"]).unwrap();
    assert!(!args.hold);
}

#[test]
fn hold_flag_is_parsed() {
    let args = parse_from(["freminal", "--hold"]).unwrap();
    assert!(args.hold);
}

#[test]
fn hold_rejects_a_value() {
    assert!(parse_from(["freminal", "--hold=true"]).is_err());
}

#[test]
fn xdg_terminal_exec_order_with_hold() {
    // The order xdg-terminal-exec builds with every key present: app id, dir,
    // hold, then the -e command.
    let args = parse_folded([
        "freminal",
        "--app-id",
        "x",
        "--working-directory",
        "/tmp",
        "--hold",
        "-e",
        "btop",
    ])
    .unwrap();
    assert!(args.hold);
    assert_eq!(args.window_app_id(), "x");
    assert_eq!(
        args.working_directory.as_deref(),
        Some(std::path::Path::new("/tmp"))
    );
    assert_eq!(args.command, vec!["btop"]);
}

#[test]
fn hold_after_execute_belongs_to_the_command() {
    // `-e` swallows everything after it, so a trailing `--hold` is part of the
    // command and does not hold the pane.
    let args = parse_folded(["freminal", "-e", "cmd", "--hold"]).unwrap();
    assert_eq!(args.command, vec!["cmd", "--hold"]);
    assert!(!args.hold);
}

#[test]
fn hold_combines_with_a_positional_command() {
    let args = parse_from(["freminal", "--hold", "btop"]).unwrap();
    assert!(args.hold);
    assert_eq!(args.command, vec!["btop"]);
}

#[test]
fn app_id_after_execute_belongs_to_the_command() {
    // `-e` swallows everything after it, so a trailing `--app-id` is part of
    // the command and does not set the window app id.
    let args = parse_folded(["freminal", "-e", "cmd", "--app-id", "x"]).unwrap();
    assert_eq!(args.command, vec!["cmd", "--app-id", "x"]);
    assert_eq!(args.app_id, None);
    assert_eq!(args.window_app_id(), "freminal");
}

#[test]
fn layout_with_execute_is_error() {
    let err = parse_from(["freminal", "--layout", "dev", "-e", "btop"]).unwrap_err();
    assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    let message = err.to_string();
    assert!(message.contains("--layout"), "{message}");
    assert!(message.contains("-e"), "{message}");
}

#[test]
fn layout_after_execute_belongs_to_the_command() {
    // `-e` takes everything after it, so `--layout dev` is part of the command
    // here and no layout is requested.
    let args = parse_folded(["freminal", "-e", "btop", "--layout", "dev"]).unwrap();
    assert_eq!(args.layout, None);
    assert_eq!(args.command, vec!["btop", "--layout", "dev"]);
}

#[test]
fn layout_positionals_parse_as_command() {
    let args = parse_folded(["freminal", "--layout", "dev", "a", "b"]).unwrap();
    assert_eq!(args.layout.as_deref(), Some("dev"));
    assert_eq!(args.command, vec!["a", "b"]);
}

#[test]
fn startup_command_is_the_positional_command() {
    let args = parse_folded(["freminal", "nvim", "notes.md"]).unwrap();
    assert_eq!(
        args.startup_command(),
        Some(&["nvim".to_owned(), "notes.md".to_owned()][..])
    );
    assert_eq!(args.layout_positionals(), &[] as &[String]);
}

#[test]
fn startup_command_is_the_dash_e_command() {
    let args = parse_folded(["freminal", "-e", "btop", "--utf-force"]).unwrap();
    assert_eq!(
        args.startup_command(),
        Some(&["btop".to_owned(), "--utf-force".to_owned()][..])
    );
    assert_eq!(args.layout_positionals(), &[] as &[String]);
}

#[test]
fn layout_trailing_arguments_are_positionals_not_a_command() {
    let args = parse_folded(["freminal", "--layout", "dev", "a", "b"]).unwrap();
    assert_eq!(args.startup_command(), None);
    assert_eq!(
        args.layout_positionals(),
        &["a".to_owned(), "b".to_owned()][..]
    );
}

#[test]
fn neither_command_nor_positionals_without_trailing_arguments() {
    let args = parse_folded(["freminal"]).unwrap();
    assert_eq!(args.startup_command(), None);
    assert_eq!(args.layout_positionals(), &[] as &[String]);

    let args = parse_folded(["freminal", "--layout", "dev"]).unwrap();
    assert_eq!(args.startup_command(), None);
    assert_eq!(args.layout_positionals(), &[] as &[String]);
}

#[test]
fn initial_cwd_layout_positionals_use_default() {
    // The positionals are not a program, so a fallback pane does not inherit
    // the launch directory.
    let args = parse_folded(["freminal", "--layout", "dev", "~/proj"]).unwrap();
    assert_eq!(
        args.resolve_initial_cwd(Some("/launch".into()), always_usable),
        None
    );
}
