# Vendored from WezTerm filedescriptor

- **Source:** <https://github.com/wezterm/wezterm> (crate `filedescriptor/`)
- **Commit:** `e832d45d26b047f17f607a567294bc98e1cbcf2e` (wezterm `main`, 2026-12-18). The
  last commit to change `filedescriptor/` is `55770be5a95c7fc2ec08babb0574501e7da8f9ab`
  (2026-11-29), which follows `1300cfb9b2` ("filedescriptor: Replace winapi with
  windows-sys").
- **Upstream version:** 0.8.3 (as declared in the upstream `Cargo.toml`; the crates.io
  0.8.3 release predates the `windows-sys` port and still depends on `winapi`)
- **Vendored on:** 2026-12-20
- **Why:** freminal's vendored `portable-pty` is this crate's only user. The crates.io
  release depends on `winapi`, which has had no commit since 2021, and upstream has not
  published the `windows-sys` port. Vendoring it at upstream `main` takes that port, lets
  `portable-pty` and freminal share one `windows-sys` version, and holds the crate to the
  workspace lints like every other member.

The upstream `LICENSE.md` is kept, byte for byte, as `LICENSE` (the repository lints every
`.md` file, and the licence text is not markdown). The upstream `README.md` is not copied:
it is a `cargo-sync-readme` copy of the crate documentation in `src/lib.rs`, so the
manifest's `readme = "README.md"` line, which named it, is the one line left out of the
import.

## Changes from upstream

1. `Cargo.toml` — version 0.9.0 (from upstream 0.8.3). The caller-visible behaviour changes
   are: a poll timeout too long for a `c_int` saturates and a sub-millisecond one rounds up to
   1 ms (items 2 and 14), Windows reads and writes longer than a length argument can express
   are shortened (item 3), a `WSAStartup` failure is an `Error::Socketpair` instead of a panic
   (item 7), and the macOS `select` path returns errors where upstream panicked (item 6). No
   public signature changed. Also edition 2024, `rust-version` from the workspace, every
   dependency through the workspace (including `conv2` for numeric conversions)
   at its latest version (`windows-sys` 0.101.0 instead of upstream's 0.61.2), `[lints]
   workspace = true`, and the `pipe_io` Criterion bench (`benches/pipe_io.rs`, added for this
   fork: it measures the `Read`/`Write` calls freminal's PTY thread makes through a pipe).
2. `lib.rs` — `poll_timeout_ms`: a poll timeout too long for a `c_int` of milliseconds
   saturates at `c_int::MAX` instead of wrapping (a duration of 2^31 ms used to become a
   negative value, which `poll(2)` and `WSAPoll` treat as "wait forever"). Conversions use
   `conv2` (`ValueFrom`) with an explicit `unwrap_or(MAX)` saturation. Used by the unix
   and Windows `poll_impl`; macOS uses `select(2)` and has its own timeval handling (item 6).
3. `lib.rs` — `clamp_len_u32` / `clamp_len_i32`: on Windows a `ReadFile`, `WriteFile`, `recv`
   or `send` longer than the call's length argument can express is shortened to the maximum
   instead of truncated modulo 2^32 (or wrapped negative for the `i32` winsock calls). A short
   read or write is valid under the `Read` and `Write` contracts.
4. `unix.rs` — `Read::read` and `Write::write` convert the `isize` result with
   `usize::value_from` (`conv2`); a negative result is the error path
   (`io::Error::last_os_error()`), replacing the `== -1` check and the `as usize` cast.
5. `unix.rs` — `poll_impl`: the descriptor count is converted to `nfds_t` with `conv2`'s
   `value_from`; a slice that does not fit is `Error::Poll` with `ErrorKind::InvalidInput`
   instead of a truncating cast. The return count uses `value_from`; a negative result is
   `Error::Poll(last_os_error())` as before.
6. `unix.rs` (macOS `select` path) — `check_fd` converts with `usize::value_from`, so a negative
   descriptor is `Error::IllegalFdValue` and one at or above `FD_SETSIZE` is
   `Error::FdValueOutsideFdSetSize`, with no cast. `FdSet::contains` returns `Result<bool>`
   instead of calling `check_fd(fd).unwrap()`. The `timeval` `tv_sec` saturates at
   `time_t::MAX`; `tv_usec` (always below 1_000_000) converts with `value_from` and, in the
   impossible failure case, returns `Error::Poll` with `ErrorKind::InvalidInput`.
7. `windows.rs` — `init_winsock` returns `Result<()>` and `socketpair_impl` propagates a
   `WSAStartup` failure as `Error::Socketpair` (the OS error code) instead of panicking in an
   `assert_eq!`. The result is cached in a `OnceLock` rather than a `Once`, so a failure is
   cached for the life of the process: later calls return the same error without retrying.
8. `windows.rs` — socket and handle values are converted without `as`: handle <-> `SOCKET`
   through `expose_provenance` / `with_exposed_provenance_mut`, and `RawSocket` (`u64`) <->
   `SOCKET` through `conv2`'s `value_from`. A `RawSocket` that does not fit `SOCKET` becomes
   `INVALID_SOCKET`, which `OwnedHandle` never closes or duplicates; no conversion panics.
   Structure sizes passed to Win32 and winsock use `size_u32` / `size_i32`, which saturate
   (unreachable for the few-dozen-byte structures involved). The `SOCKADDR_IN` pointer
   `transmute`s became `cast::<SOCKADDR>()`, and the hand-written `STD_*_HANDLE` constants were
   replaced by `windows-sys`'s own.
9. `lib.rs` / `unix.rs` / `windows.rs` — `HandleType` moved to `lib.rs` (a `pub(crate)` item in
   a private platform module is a `redundant_pub_crate` finding, and making it `pub` would leak
   it through the `pub use` glob). On unix it is a one-variant enum, which replaces the
   `HandleType = ()` alias that tripped `unit_arg`; the `Default` impl on the Windows enum is
   now a derive.
10. `unix.rs` — `dup2_impl` delegates to a per-platform `dup2_cloexec` instead of an early
    `return` guarded by `cfg`, which `needless_return` flags on non-Linux targets.
11. Lint fixes with no behaviour change: a `// SAFETY:` comment on every `unsafe` block and
    `unsafe impl`, and edition-2024 inner `unsafe` blocks in `unsafe fn` bodies; `# Safety`
    sections on `FromRawFileDescriptor`, `FromRawSocketDescriptor` and `FileDescriptor::dup2`;
    `# Errors` sections and `#[must_use]` on the public items clippy named; doc comments on the
    `Error` variants, the descriptor traits and `StdioDescriptor`; `&raw const` / `&raw mut` and
    `.cast()` in place of pointer `as` casts; `[-1_i32; 2]` literals; and the smoke tests for
    `Pipe`, `socketpair`, `poll`, `dup`, and `set_non_blocking` on unix.
12. `windows.rs` — `FileDescriptor::redirect_stdio_impl` no longer closes the process's
    standard handle when the redirect fails. Upstream wrapped the current standard handle in an
    owning `FileDescriptor` before duplicating the new handle and calling `SetStdHandle`, so a
    failed `dup` or a failed `SetStdHandle` dropped that wrapper and ran `CloseHandle` on a
    handle the process was still using; on the `SetStdHandle` failure path the duplicate was
    also leaked. The duplicate is now made first and passed to `SetStdHandle` while still
    owned, and the original handle is wrapped for return only after `SetStdHandle` succeeds.
    A caller can now observe: a failed `redirect_stdio` returns the error and leaves the
    standard handle open and unchanged, with no leaked duplicate; the success path and its
    return value are unchanged. Freminal fix; there is no upstream PR.
13. `unix.rs` — `FileDescriptor::redirect_stdio_impl`: when `dup2` replaced the standard
    descriptor but clearing close-on-exec on it then failed, the original stream is now
    `dup2`'d back (and its close-on-exec cleared again), so the process is left as it was.
    The restore is best effort and its own errors are ignored; the `no_cloexec` error is the
    one returned. Before, the process kept the new stream and the caller got an error and no
    handle to the old one. Freminal fix; there is no upstream PR.
14. `lib.rs` — `poll_timeout_ms`: a non-zero timeout shorter than a millisecond rounds up to
    1 ms instead of truncating to 0, which made the poll non-blocking and a caller's wait loop
    spin. `Some(Duration::ZERO)` stays 0. Applies to the unix (non-macOS) and Windows poll;
    the macOS `select` path keeps microsecond resolution.
15. `unix.rs` — `non_atomic_dup2` and `dup2_cloexec` are `unsafe fn` with `# Safety` sections
    (the replacement of the destination descriptor), and `dup2_impl` discharges the
    obligation at its call, instead of safe functions with a comment leaning on their caller.
16. `windows.rs` — the `AsSocket for FileDescriptor` impl is removed (a public API removal on
    the unmerged 0.9.0 bump). `BorrowedSocket::borrow_raw` panics for `INVALID_SOCKET`, which a
    `FileDescriptor` wrapping `INVALID_HANDLE_VALUE` yields, and a `FileDescriptor` is not
    guaranteed to be a socket at all, so the impl was a reachable production panic. Nothing in
    the workspace used it. Callers that need a borrowed socket use `as_raw_socket` /
    `as_socket_descriptor` and do their own validity check. `AsRawSocket` and `IntoRawSocket`
    stay: they return a value (one that names no socket for a non-socket handle, so winsock
    calls on it fail with `WSAENOTSOCK`) and cannot panic in release builds.
17. `unix.rs` (macOS `select` path) — a failed `select` and a result that does not convert are
    returned as `Error::Poll`, like the non-macOS unix `poll_impl`, instead of `Error::Io`, so
    a caller matches one error variant for a failed poll on every unix (`portable-pty`'s
    serial reader retries an interrupted poll by matching it).
18. `lib.rs`, `unix.rs`, `windows.rs` — public API change, carried by this copy's 0.9.0:
    `FileDescriptor::set_non_blocking` takes the new exported enum
    `BlockingMode { Blocking, NonBlocking }` instead of a `bool`; the native flag is chosen
    only at the `FIONBIO` call. Behaviour is unchanged. `redirect_stdio_impl` on unix now
    delegates to a private function that takes the step clearing close-on-exec as a parameter,
    so a test can reach the rollback of item 13; the public behaviour is the same.
19. `benches/pipe_io.rs` — bench only: adds `pipe_io/poll_read_4x4k` (Unix only), which polls the
    data pipe and an idle pipe with no timeout before each read, to measure the cost of a poll
    before each read. No library code changes, so no version bump.
