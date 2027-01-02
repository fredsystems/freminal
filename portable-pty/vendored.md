# Vendored from WezTerm Portable PTY

- **Source:** <https://github.com/wezterm/wezterm> (crate `pty/`)
- **Version:** upstream was 0.9.1 when vendored (as declared in its `Cargo.toml`); freminal's
  copy is versioned independently (now 0.11.1)
- **Vendored on:** 2026-04-05
- **Why:** Upstream `portable-pty` had outdated transitive dependencies and we wanted to
  bring them up to newer versions.

## Changes from upstream

1. `Cargo.toml` — `serde = ["serde"]` → `serde = ["dep:serde"]` (circular feature fix).
2. `cmdbuilder.rs` — Removed unstable `str_as_str` usage in `as_os_str()` chain.
3. `lib.rs` — Fixed `Option<ExitStatus>` `From` impl (map inside `Option`).
4. `cmdbuilder.rs` — `arg()`, `args()`, `replace_default_prog()` return `anyhow::Result`
   instead of panicking.
5. `cmdbuilder.rs` — PATHEXT `expect()` replaced with `let Some(...) else { continue }`.
6. `unix.rs` — `MaybeUninit::zeroed().assume_init()` replaced with
   `MaybeUninit::uninit()` + init after `tcgetattr` succeeds.
7. `win/pseudocon.rs` — `load_conpty()` returns `anyhow::Result` instead of `expect()`.
8. `win/pseudocon.rs` — Typo `PSUEDOCONSOLE` → `PSEUDOCONSOLE_INHERIT_CURSOR`.
9. `win/pseudocon.rs` — Safety justification added for `unsafe impl Send/Sync`.
10. `win/conpty.rs` — `lock().unwrap()` replaced with `lock_inner()` helper returning `Result`.
11. `win/mod.rs` — `kill()` now propagates errors instead of swallowing them.
12. `win/mod.rs` — `Future::poll` on `WinChild` uses `AtomicBool` to prevent spawning
    duplicate waiter threads on repeated polls.
13. `Cargo.toml` — opts into `[lints] workspace = true` (2026-11-21); the
    findings were fixed rather than allowed. Behaviour changes:
    - `cmdbuilder.rs` — the Windows registry `REG_EXPAND_SZ` bytes are decoded
      as little-endian `u16`s instead of reinterpreted in place (the `Vec<u8>`
      is not 2-byte aligned, so that was undefined behaviour), and NUL-
      terminated before `ExpandEnvironmentStringsW`.
    - `win/procthreadattr.rs` — the attribute list buffer is `Vec<usize>`, so
      it has the alignment `PROC_THREAD_ATTRIBUTE_LIST` requires.
    - `win/conpty.rs` — a pty size above `i16::MAX` is an error instead of
      wrapping into a negative `COORD`.
    - `lib.rs` — a pid that does not fit `pid_t` is an `InvalidInput` error
      from `kill()` instead of a wrapped cast.
    - `win/pseudocon.rs` — `lazy_static!` replaced by `std::sync::LazyLock`
      (the `lazy_static` dependency is gone).
    - Public `CommandBuilder` / `ExitStatus` accessors gained `#[must_use]` and
      `const`; the internal unix and Windows `spawn_command` helpers take
      `&CommandBuilder`.
14. `Cargo.toml` — version 0.10.0; `filedescriptor` is the vendored workspace member
    (`filedescriptor/`, see its `vendored.md`) instead of the crates.io 0.8.3 release. No
    call site needed an adaptation: the vendored crate keeps every public signature
    `portable-pty` uses. The Windows `winapi` dependency gained the `processenv` and
    `winerror` features: `cmdbuilder.rs` and `win/pseudocon.rs` import from those modules
    but had only ever compiled because the crates.io `filedescriptor` enabled them through
    Cargo's feature unification.
15. `lib.rs`, `unix.rs`, `serial.rs`, `win/conpty.rs` — event-driven echo-off detection:
    a `PtyReader` trait (a reader that can report the slave's termios) and
    `MasterPty::try_clone_reader_termios`, so the reader thread can detect a
    password prompt after each read burst instead of polling.
16. `lib.rs` — `ExitStatus::signal_number()` reports the terminating signal's number for a
    status converted from a Unix `std::process::ExitStatus`; used by `--hold` to show how
    the startup pane's command ended.
17. `cmdbuilder.rs` — when the requested working directory is missing, `as_command` falls
    back to `HOME`, and to `/` when `HOME` does not exist either, since a child with a
    missing working directory fails to start at all.
18. `cmdbuilder.rs` — tests create their temporary files and directories through
    `freminal-common`'s `test_temp` helpers, which retry Windows delete-pending names
    (`freminal-common` with `test-utils` is a dev-dependency).
19. Windows code uses `windows-sys` 0.101 instead of `winapi` (reference: wezterm
    `568f4ffad`, "pty: Replace winapi with windows-sys"; the code is freminal's own because
    the copy has diverged). The `winapi` dependency is removed, which also removes the
    `processenv` and `winerror` features item 14 added. `nix` moves to
    `[target."cfg(unix)".dependencies]` because only unix code uses it. The stale comment
    claiming the crate has no `[lints] workspace = true` is removed; the `authors` key stays
    absent with the attribution kept as a comment, as in wezterm `55770be5a`. Every
    dependency was confirmed at its latest release.
20. `unix.rs` — `close_random_fds` marks each open descriptor above stderr close-on-exec
    instead of closing it. Closing them in the child also closed the pipe the standard
    library uses to send an exec failure back to the parent, so a program that could not be
    executed (a script whose interpreter is missing) was reported as spawned successfully.
    The crate is already at 0.10.0, so there is no version bump. Reference: wezterm PR #8493
    (the fix for wezterm issue #7743).
21. `cmdbuilder.rs` — the Windows `search_path` reads `PATHEXT` through a pure helper
    (`pathext_extensions`) that splits on `;`, trims whitespace, drops empty entries and a
    lone `.`, and gives every extension one leading `.`. Within each `PATH` directory a name
    whose final extension is not a `PATHEXT` entry gets the extensions tried first, appended
    to the whole name, and the bare name last; a name that ends in a `PATHEXT` entry is
    looked up exactly and never extended (item 28). Only regular files qualify. A caller can
    now observe: no panic on a `PATHEXT` with an empty entry; `grunt` resolves to
    `grunt.cmd` rather than an extensionless script beside it; `pip3.12` resolves to
    `pip3.12.exe` instead of `pip3.exe`; a directory is never chosen; `C:\tools\foo` with a
    `foo.exe` beside it resolves to `foo.exe`.
    Reference: wezterm PRs #8499 and #8284.
22. `cmdbuilder.rs` — on Windows, `add_windows_registry_env` keeps the `PATH` inherited from
    the launching process instead of replacing it with the registry value. The machine and
    user registry `Path` values are merged (machine first) and appended after the inherited
    entries through a pure UTF-16 helper (`merge_path_units`) that drops empty entries and
    repeats, comparing case-insensitively and keeping the first spelling. A caller can now
    observe: a `PATH` set by whoever started the process survives in every spawned
    command, takes precedence over the registry entries, and when a registry `Path` exists no
    entry of the merged value appears twice (a repeat inside the inherited `PATH` itself is
    dropped too).
    The case-insensitive comparison lowercases with Unicode rules rather than Windows' upcase
    table, which differ for a few characters such as dotted and dotless I. With
    no inherited `PATH` the registry value is used; with no registry `Path` nothing is merged,
    so the inherited one is kept exactly as it was, repeats included. Reference: wezterm PR
    #8200.
23. `win/mod.rs` — `Future::poll` for `WinChild` moves the duplicated process handle into the
    waiter thread. The thread used to wait on a raw handle taken from a temporary duplicate
    that was dropped right after the spawn, so it waited on a closed or reused handle. A
    caller can now observe: an async wait on a Windows child completes when the child exits.
    If the wait itself fails, the thread logs a warning, records the error (kind and message)
    in state shared with the future, and wakes the task; the next poll returns that error and
    no further waiter is spawned, so a persistent failure cannot loop through respawns. Every
    poll registers its waker in that shared state (replaced unless it would wake the same task)
    before checking for an exit, and the thread wakes whichever waker is stored when the wait
    ends, so a future moved to another task is still woken and a wake-up cannot slip between
    the check and the registration. The waiter also records that its wait observed the exit;
    a poll that finds the process "still running" after that reads the exit code directly, so
    a process that really exited with 259 (`STILL_ACTIVE`), or whose code could not be read at
    first, completes with that code or the OS error instead of staying pending forever. The
    synchronous `try_wait` and `wait` are unchanged. The shared state replaces the `waiter_spawned`
    `Arc<AtomicBool>`. The `unsafe impl Send` wrapper for a raw handle is gone because
    `OwnedHandle` is `Send`.
24. `serial.rs` — on unix, `Reader::read` no longer discards the result of `poll`: a poll
    interrupted by a signal is retried, and any other failure is returned as an `io::Error`
    instead of falling through to a read on a descriptor that could not be polled.
25. Vendoring-rule conformance across the crate; no behaviour change except where stated:
    - Every `#[allow]` is gone. `unix.rs` binds `openpty`'s window-size pointer once, which
      coerces to both the `*mut` (BSD, macOS) and `*const` (glibc, musl) parameter, so
      `unnecessary_mut_passed` no longer fires. The `ioctl` requests (`TIOCSWINSZ`,
      `TIOCGWINSZ`, `TIOCSCTTY`) go through a `conv2` conversion to the platform's request
      type instead of `as _`; the `TIOCSCTTY` conversion happens before the fork, and a
      failure is an `InvalidInput` error from the spawn. In `cmdbuilder.rs` the home
      directory lookup that held `unsafe` moved from a `CommandBuilder` method into a free
      function, so `unsafe_derive_deserialize` has nothing to flag. `win/pseudocon.rs` uses
      windows-sys' own `HPCON` (an `isize`) instead of a local alias of `HANDLE`;
      `ProcThreadAttributeList::set_pty` passes it to `UpdateProcThreadAttribute` as a
      pointer built with `ptr::with_exposed_provenance`.
    - `cmdbuilder.rs` looks up the user's shell (`get_shell`) and home directory
      (`passwd_home_dir`) with `nix::unistd::User::from_uid`, which uses the re-entrant
      `getpwuid_r` and returns owned data, instead of `libc::getpwuid`, whose result lives in
      storage any `getpw*` call in another thread can overwrite. Both functions lost their
      `unsafe`; behaviour is unchanged (a failed or missing entry falls back to `/bin/sh` and
      `/`). `portable-pty` enables nix's `user` feature for it.
    - `lib.rs` documents that `strsignal`, used for the signal description, is not
      thread-safe, and why the small residual window is accepted. `unix.rs` states in the
      `pre_exec` `SAFETY:` comment that `close_random_fds` allocates between fork and exec,
      which is sound only because the supported libcs keep malloc usable in the child.
      `ioctl_request`'s `InvalidInput` error names the request value that did not fit.
    - Every `unsafe` block and `unsafe impl` has a `// SAFETY:` comment naming the
      requirement and why it holds; the comments on the `TerminateProcess`,
      `GetExitCodeProcess`, `GetProcessId` and `WaitForSingleObject` calls state the access
      right each needs.
    - Numeric conversions use `conv2` (`ValueFrom`) instead of std `try_from`, and the
      `char as u16` casts in the Windows command-line quoting are `u16::from(byte)`.
      The `kill` pid conversion, the pty size, the expansion buffer and the
      `STARTUPINFOEXW` size keep their previous error behaviour.
    - The `spawn_reports_error_when_script_interpreter_is_missing` test writes its script
      with a separate `sh` process, so no descriptor open for writing in the test process can
      be inherited by a child another test forks, which made the exec fail with `ETXTBSY`.
26. `unix.rs` — the `Drop` impl of the writer returned by `take_writer` no longer
    writes a newline and the `VEOF` character into the pty (0.9.4 on `main`, 2026-12-20,
    carried into this copy's 0.10.0). A terminal drops the writer when a pane closes, and the
    newline completed the line the user was still typing, so the shell ran it. Dropping the writer
    now only closes its descriptor; the `take_writer` docs say so. A caller that
    needs the program to see end of file must send `VEOF` itself on an empty
    line, and a caller whose reader still holds the pty open must end the child
    itself (freminal sends `SIGHUP` to it and the terminal's foreground process
    group). Same approach as WezTerm PR #8490
    (<https://github.com/wezterm/wezterm/pull/8490>); written independently.
27. `cmdbuilder.rs` — `merge_path_units` (item 22) splits `PATH` at a `;` only outside double
    quotes, toggling on every `"` the way `std::env::split_paths` does on Windows, which
    `search_path` uses; each input is split on its own, so a quote that never closes ends
    with its own string. Every entry is reduced to the directory `split_paths` reads from it
    (all quotes removed) and written the way `std::env::join_paths` does: bare, or in quotes
    only when the directory contains a `;`. Directories are compared with the quotes removed,
    so `"C:\Tools"` and `C:\Tools` are one directory, written bare (the first casing seen is
    kept); an entry empty once its quotes are removed is dropped. The result splits back
    into exactly the merged directories, in order. A caller can now observe: a `PATH` of
    `"C:\A;X";"C:\B;X"` survives the merge with both directories, where it used to be cut at
    the `;` inside the quotes into fragments that the dedup then partly dropped, and an
    inherited `"C:\Tools` with no closing quote no longer swallows the registry entries that
    follow it. WezTerm PR #8200 splits on every `;`, so it has the same defect; this is
    freminal's own fix.
28. `cmdbuilder.rs` — the Windows `search_path` (item 21) looks up only the exact name, never
    extended, when the name's final extension (`Path::extension`) is itself a `PATHEXT`
    entry, compared case-insensitively; a miss moves to the next directory. Any other name
    keeps the order of item 21 (extensions, then the bare name), so `pip3.12` still finds
    `pip3.12.exe`. The names tried in one directory come from the pure helper `names_to_try`,
    which uses `has_pathext_extension`. `CreateProcessW` and `SearchPathW` add an extension
    only to a name that has none, so `tool.exe` is that file. A caller can now observe:
    `tool.exe` resolves to `tool.exe`, never `tool.exe.exe` (not even from an earlier `PATH`
    directory when the later one holds `tool.exe`), and `grunt.cmd` to `grunt.cmd`, not
    `grunt.cmd.exe`. The reason for extensions first (an extensionless script beside
    `name.cmd`) does not apply to such a name. WezTerm PR #8284 has the extensions-first
    order for every name; this is freminal's own fix.
29. `cmdbuilder.rs`, `unix.rs`, `lib.rs` — public API change, carried by this copy's 0.10.0:
    `CommandBuilder::set_controlling_tty` and `get_controlling_tty` take and return the new
    exported enum `ControllingTty { Acquire, Skip }` (default `Acquire`, the old `true`)
    instead of a `bool`, with serde derives under the same `serde` feature as the builder. The
    private `EnvEntry::is_from_base_env: bool` became `source: EnvSource` (`BaseEnv`,
    `Explicit`); its serialized form changes with it, which only matters to a caller that
    persists a serialized `CommandBuilder`. Behaviour is unchanged.
30. `lib.rs`, `unix.rs` — version 0.11.0; `PtyReader::wait_fd` (Unix) returns the reader's
    descriptor (`PtyFd` returns its own; the default is `None`), so the reader thread can wait on
    it together with a wake descriptor and be woken when its pane closes. Freminal's own
    addition. A caller can observe: the new method; nothing else changes.
31. `Cargo.toml` — version 0.11.1; the Windows-only `bitflags` dependency is removed, since
    nothing in the crate uses it (cargo's unused-dependency lint reported it). A caller can
    observe: nothing.
32. `cmdbuilder.rs`, `lib.rs`, `log_capture.rs` — version 0.11.2; environment variable values
    are no longer logged. The trace lines written while reading the Windows system and user
    environment from the registry hold the scope and the name only (both loops now go through
    `insert_registry_variable`), and the warning for an unusable `SHELL` no longer quotes its
    value. `log_capture.rs` is a test-only helper. Freminal's own change. A caller can observe:
    the log text only; the environment passed to the child is unchanged.
33. `cmdbuilder.rs`, `win/pseudocon.rs` — version 0.11.3; program arguments no longer reach
    error texts or the log. A failed `CreateProcessW` reports the program, the working directory
    and the OS error (`spawn_failure_message`) instead of the whole command line, and an
    argument holding a NUL is reported by its index (`reject_nul_arguments`) instead of its
    content. Freminal's own change. A caller can observe: both error texts changed; the same
    calls fail as before.
