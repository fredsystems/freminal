# Vendored from WezTerm Portable PTY

- **Source:** <https://github.com/wezterm/wezterm> (crate `pty/`)
- **Version:** upstream was 0.9.1 when vendored (as declared in its `Cargo.toml`); freminal's copy is versioned independently (now 0.10.0)
- **Vendored on:** 2026-04-05
- **Why:** Upstream `portable-pty` had outdated transitive dependencies and we wanted to bring them up to newer versions.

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
    lone `.`, and gives every extension one leading `.`. Within each `PATH` directory the
    extensions are tried first, appended to the whole name, and the bare name last; only
    regular files qualify. A caller can now observe: no panic on a `PATHEXT` with an empty
    entry; `grunt` resolves to `grunt.cmd` rather than an extensionless script beside it;
    `pip3.12` resolves to `pip3.12.exe` instead of `pip3.exe`; a directory is never chosen.
    Reference: wezterm PRs #8499 and #8284.
22. `cmdbuilder.rs` — on Windows, `add_windows_registry_env` keeps the `PATH` inherited from
    the launching process instead of replacing it with the registry value. The machine and
    user registry `Path` values are merged (machine first) and appended after the inherited
    entries through a pure UTF-16 helper (`merge_path_units`) that drops empty entries and
    repeats, comparing case-insensitively and keeping the first spelling. A caller can now
    observe: a `PATH` set by whoever started the process survives in every spawned
    command, takes precedence over the registry entries, and no entry appears twice. With
    no inherited `PATH` the registry value is used; with no registry `Path` the inherited
    one is untouched. Reference: wezterm PR #8200.
