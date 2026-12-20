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

None yet: this is the verbatim import.
