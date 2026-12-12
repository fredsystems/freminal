# Freminal — Copilot Instructions

Freminal is a Rust terminal emulator (Edition 2024, MSRV 1.96.0) using egui/glow
for rendering. It is a Cargo workspace of several crates (see the dependency order below).

## Architecture

Lock-free rendering: PTY thread owns TerminalEmulator exclusively, publishes
TerminalSnapshot via ArcSwap. GUI thread reads snapshots atomically — no locks.
Input flows through crossbeam channels (InputEvent, PtyWrite).

Crate dependency order: freminal-common < freminal-buffer <
freminal-terminal-emulator < freminal (GUI binary). freminal-notify (OS
desktop-notification backends) depends only on freminal-common and is used by
freminal. freminal-windowing (the winit/glutin/egui integration) depends on
freminal-clipboard (platform clipboard and PRIMARY backends, no egui or winit),
and freminal reaches the clipboard only through freminal-windowing. Plus xtask
for CI.

## Key Rules

- No `unwrap()` / `expect()` in production code (only in tests)
- No `unsafe` unless explicitly requested
- No `anyhow` in library crates
- All public APIs must have tests
- Changes must preserve the lock-free architecture
- Enforced via `[workspace.lints.clippy]` in the root `Cargo.toml`
- Testing is mandatory for all new features, bug fixes, and refactors
- Changes to rendering, PTY, or buffer code require before/after benchmarks
- If no benchmark exists for changed code, create one
- Task plan documents (`Documents/PLAN_XX_*.md`) must be updated on completion
- All work on feature branches, never direct to main. No `--no-verify`.

## Build & Test

- Full CI: `cargo xtask ci`
- Tests: `cargo xtask test`
- Lint: `cargo clippy --all-targets --all-features -- -D warnings`
- Unused deps: `cargo-machete`
- Benchmarks: `cargo bench --all`

## Reference

See `agents.md` in the project root for full agent instructions, architecture
details, crate-specific guidance, coding standards, and mandatory testing/benchmarking rules.
See `Documents/MASTER_PLAN.md` for the task roadmap and individual plan documents.
