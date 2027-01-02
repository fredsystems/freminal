// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Build and CI orchestration tool for the Freminal workspace.
//!
//! This is a `cargo xtask` binary — run it with `cargo xtask <subcommand>`.
//! It provides subcommands for building, testing, linting, formatting,
//! generating coverage reports, and checking dependencies.
//!
//! This crate is **not** production code. `anyhow`/`color-eyre` are
//! acceptable here.

mod advisories;
mod changelog;
mod fuzz;
mod prune_target;
mod published_text;
mod site_data;
mod terminfo;
mod test_x11;
mod unicode_tables;
mod vt;
mod wayland_test;

use std::{
    ffi::OsString,
    fmt::Debug,
    fs, io,
    process::Output,
    sync::{Arc, OnceLock},
    vec,
};

use cargo_metadata::MetadataCommand;
use clap::{Parser, Subcommand};
use clap_verbosity_flag::{InfoLevel, Verbosity};
use color_eyre::{eyre::Context, Result};
use duct::cmd;
use tracing::level_filters::LevelFilter;
use tracing_log::AsTrace;

fn main() -> Result<()> {
    // A fuzz fork-mode job is `xtask` started by libFuzzer with the fuzz
    // binary's arguments, which `Args` could not parse: handle it first.
    if let Some(code) = fuzz::worker_main() {
        std::process::exit(code);
    }
    color_eyre::install()?;
    let args = Args::parse();
    // Logs go to stderr so that commands whose stdout is data (such as
    // `changelog notes`, redirected into release notes) never carry them.
    tracing_subscriber::fmt()
        .with_max_level(args.log_level())
        .without_time()
        .with_writer(std::io::stderr)
        .init();

    match args.run() {
        Ok(()) => (),
        Err(err) => {
            tracing::error!("{err}");
            std::process::exit(1);
        }
    }
    Ok(())
}

/// CLI argument parser for `cargo xtask`.
#[derive(Debug, Parser)]
#[command(bin_name = "cargo xtask", styles = clap_cargo::style::CLAP_STYLING)]
struct Args {
    /// The subcommand to run.
    #[command(subcommand)]
    command: Command,

    /// Verbosity level; repeat `-v` to increase, `-q` to decrease.
    #[command(flatten)]
    verbosity: Verbosity<InfoLevel>,
}

impl Args {
    fn run(self) -> Result<()> {
        self.command.run()
    }

    fn log_level(&self) -> LevelFilter {
        self.verbosity.log_level_filter().as_trace()
    }
}

#[derive(Clone, Debug, Subcommand)]
enum Command {
    /// Run CI checks (lint, rustdoc, deny, machete, build, test, recording
    /// decoder test, bench compile)
    ///
    /// This is the **full** CI pipeline intended for GitHub Actions.  For
    /// pre-commit hooks, use `cargo xtask precommit` instead — it skips checks
    /// already covered by separate pre-commit hooks (clippy, rustfmt, etc.).
    CI,

    /// Build the project
    #[command(visible_alias = "b")]
    Build,

    /// Run cargo check
    #[command(visible_alias = "c")]
    Check,

    /// Verify the workspace compiles on the MSRV toolchain (`cargo check`, no clippy)
    #[command(visible_alias = "cm")]
    CheckMsrv,

    /// Run clippy for the x86_64-pc-windows-gnu target (Windows cross-check)
    #[command(visible_alias = "cw")]
    CheckWindows,

    /// Run clippy for the aarch64-apple-darwin target (macOS cross-check)
    #[command(visible_alias = "cmac")]
    CheckMacos,

    /// Run clippy on `freminal` with only the `gl-pixel` feature enabled
    ///
    /// Also run by `lint`, `check-windows` and `check-macos`; this is the entry point for the
    /// single Linux CI leg.
    #[command(visible_alias = "cgp")]
    CheckGlPixel,

    /// Build the workspace rustdoc with warnings denied (broken intra-doc links, etc.)
    #[command(visible_alias = "cdo")]
    CheckDocs,

    /// Check if README.md is up-to-date
    #[command(visible_alias = "cr")]
    CheckReadme,

    /// Generate code coverage report
    #[command(visible_alias = "cov")]
    Coverage,

    /// Check dependencies
    #[command(visible_alias = "cd")]
    Deny,

    /// Check for unused dependencies with `cargo-machete`
    #[command(visible_alias = "m")]
    Machete,

    /// Lint formatting, typos, clippy, and docs
    #[command(visible_alias = "l")]
    Lint,

    /// Run clippy on the project
    #[command(visible_alias = "cl")]
    LintClippy,

    /// Check documentation for errors and warnings
    #[command(visible_alias = "d")]
    LintDocs,

    /// Check for formatting issues in the project
    #[command(visible_alias = "lf")]
    LintFormatting,

    /// Lint markdown files
    #[command(visible_alias = "md")]
    LintMarkdown,

    /// Check for typos in the project
    #[command(visible_alias = "lt")]
    LintTypos,

    /// Fix clippy warnings in the project
    #[command(visible_alias = "fc")]
    FixClippy,

    /// Fix formatting issues in the project
    #[command(visible_alias = "fmt")]
    FixFormatting,

    /// Fix typos in the project
    #[command(visible_alias = "typos")]
    FixTypos,

    /// Run tests
    #[command(visible_alias = "t")]
    Test,

    /// Run doc tests
    #[command(visible_alias = "td")]
    TestDocs,

    /// Run the tests of `sequence_decoder.py`, the recording decoder
    ///
    /// Needs `python3` with the `msgpack` module, which the dev shells provide.
    /// Not part of `test`, which also runs where that module is missing.
    TestDecoder,

    /// Run the live Wayland clipboard and keypad tests on a headless sway
    ///
    /// Needs `nix develop .#wayland-test` (sway, wtype, wl-clipboard). Starts
    /// sway headless on a private runtime directory and socket, scrubs every
    /// variable that could reach another session, runs `wayland_clipboard.rs`
    /// and `wayland_keypad.rs` of `freminal-windowing/tests/` against it, and
    /// always kills sway and removes the directory. Not part of `test`: those
    /// tests skip themselves outside this command.
    ///
    /// With `--coverage` the build and the run go through `cargo llvm-cov`
    /// and a passing run is followed by an lcov report of the live tests in
    /// `target/lcov-wayland.info` under the workspace root, wherever the
    /// command is started. A report from an earlier run is deleted first.
    #[command(visible_alias = "tw")]
    TestWayland {
        /// Measure the live tests with `cargo llvm-cov` and write
        /// `target/lcov-wayland.info`
        #[arg(long)]
        coverage: bool,
    },

    /// Run the live X11 clipboard test under a virtual display
    ///
    /// Needs `xvfb-run` on `PATH`: run it in `nix develop .#gl-pixel` or
    /// `.#wayland-test`. Runs `freminal-clipboard/tests/x11_clipboard.rs` under
    /// `xvfb-run -a` with `FREMINAL_X11_TEST=1`. Not part of `test`: that test
    /// skips itself without the variable.
    ///
    /// With `--coverage` the build and the run go through `cargo llvm-cov` and
    /// a passing run is followed by an lcov report of the live test in
    /// `target/lcov-x11.info` under the workspace root.
    TestX11 {
        /// Measure the live test with `cargo llvm-cov` and write
        /// `target/lcov-x11.info`
        #[arg(long)]
        coverage: bool,
    },

    /// Run lib tests
    #[command(visible_alias = "tl")]
    TestLibs,

    /// Compile all benchmarks without running them
    #[command(visible_alias = "bc")]
    BenchCompile,

    /// Lightweight pre-commit check (test + machete)
    ///
    /// Runs only the checks that are NOT already covered by separate
    /// pre-commit hooks (clippy, rustfmt, codespell, typos, markdownlint, prettier).
    /// Use this instead of `ci` in the pre-commit hook for faster commits.
    #[command(visible_alias = "pc")]
    Precommit,

    /// Bump the version string in all locations (Cargo.toml, flake.nix)
    ///
    /// Updates the workspace version in `Cargo.toml` and all version strings
    /// in `flake.nix` (package version + macOS Info.plist bundle versions).
    #[command(visible_alias = "bv")]
    BumpVersion {
        /// The new version string (e.g. "0.8.0")
        version: String,
    },

    /// Build Linux packages locally with a portable ELF interpreter.
    ///
    /// Inside the Nix dev shell the Rust toolchain links the binary against
    /// the Nix-store glibc and stamps its ELF interpreter as
    /// `/nix/store/.../ld-linux-x86-64.so.2`.  That path exists only on a Nix
    /// system, so a locally-built rpm/deb/AppImage fails to execute on a
    /// normal distro with "cannot execute: required file not found".  This
    /// subcommand builds the packages and resets the embedded binary's
    /// interpreter to the standard `/lib64/ld-linux-x86-64.so.2` (and strips
    /// the Nix-store rpath) so the artifacts run on glibc distros.
    ///
    /// This is a **local testing aid only**.  The release CI builds on a
    /// plain Ubuntu runner with rustup, which already links against the
    /// system loader, so CI artifacts never need this.
    #[command(visible_alias = "pl")]
    PackageLocal {
        /// Which package format(s) to build (default: all).
        #[arg(value_enum)]
        formats: Vec<LocalPackageFormat>,
    },

    /// Report, or with `--delete` remove, superseded build units in `target/debug`
    ///
    /// Runs the builds most CI jobs run and compares the units they name with the ones
    /// on disk. A unit of a workspace crate is superseded when cargo named a
    /// different unit of the same kind; everything else is kept. Without
    /// `--delete` nothing is deleted, but the builds still write to `target/`:
    /// stable cargo cannot report the live units without building them. Stops
    /// if a build is running in the worktree or if any of the builds fails.
    /// `--only-when-warm` stops instead of building a tree that is out of date.
    /// Needs `/proc`, so Linux only.
    PruneTarget(prune_target::PruneTargetArgs),

    /// Regenerate the committed terminfo tree and archive from `res/freminal.ti`
    ///
    /// Runs `tic -x` and writes `res/terminfo/{x,f,78,66}/...` and
    /// `res/terminfo.tar`, rewriting only files whose bytes change. Run it
    /// after editing `res/freminal.ti`; `build.rs` no longer does this.
    #[command(visible_alias = "ti")]
    Terminfo,

    /// Regenerate the committed Unicode width tables from the vendored data
    ///
    /// Reads the vendored Unicode files in `freminal-common/data/unicode-<major>/`
    /// (the major version of the generator's `UNICODE_VERSION`) and writes
    /// `freminal-common/src/buffer_states/unicode_cells/tables.rs`, rewriting
    /// it only when its bytes change. Run it after changing the vendored data
    /// or the generator; a unit test fails when the committed tables drift.
    #[command(visible_alias = "ut")]
    UnicodeTables,

    /// List the cargo-fuzz targets of the `fuzz/` crate
    ///
    /// Read from `fuzz/Cargo.toml`; works on stable (no fuzz shell needed).
    #[command(visible_alias = "fl")]
    FuzzList,

    /// Fuzz one target (needs `nix develop .#fuzz`)
    ///
    /// Builds the target, then runs it under bubblewrap by default: the
    /// `terminal_state` target can drive kitty file/shm transmission that
    /// reads arbitrary paths and deletes kitty-marked files in /tmp and
    /// /dev/shm. Pass `--sandbox none` only in disposable environments (CI).
    /// Curated seeds in `fuzz/seeds/<target>` are read-only; new inputs go to
    /// the working corpus and crashes to the artifacts directory.
    #[command(visible_alias = "fz")]
    Fuzz(fuzz::FuzzRunArgs),

    /// Fuzz every target briefly, stopping each at its first finding
    ///
    /// Continues through all targets, prints a summary table, and exits
    /// non-zero if any target failed.
    #[command(visible_alias = "fs")]
    FuzzSmoke(fuzz::FuzzSmokeArgs),

    /// Replay seeds and regression inputs through every target (CI gate)
    ///
    /// First lints and unit-tests the `fuzz/` crate itself (`cargo fmt
    /// --check`, `cargo clippy -D warnings`, `cargo test --lib`), the same
    /// checks CI runs. Then runs every file under `fuzz/seeds/<target>` and
    /// `fuzz/regressions/<target>` once, as an individual input, in sorted
    /// order. No fuzzing happens and no seeds, regressions, corpus or artifacts
    /// are written (building the targets writes only `fuzz/target`). Exits
    /// non-zero if any input crashes, naming the input that did.
    #[command(visible_alias = "fr")]
    FuzzReplay(fuzz::FuzzReplayArgs),

    /// Minimise a working corpus with libFuzzer merge
    ///
    /// Merges `<corpus-root>/<target>` into `<target>.cmin`, then replaces the
    /// original with it. Takes a target name or `--all`.
    ///
    /// The swap parks the original as `<target>.old` and deletes it once the
    /// merged corpus is installed. If a run is interrupted in between, the
    /// next one restores `<target>.old` automatically when the corpus is
    /// missing; if both exist it stops and deletes nothing, so keep the one
    /// you want and remove the other. If only deleting `.old` fails, the
    /// minimised corpus is already installed: delete `.old` by hand before
    /// the next run, which refuses to start while it exists.
    #[command(visible_alias = "fcm")]
    FuzzCmin(fuzz::FuzzCminArgs),

    /// Pull or push the working fuzz corpus via its private git repository
    ///
    /// The corpus root (`--corpus-root`, default `fuzz/corpus`) is the working
    /// tree of a separate git repository (`--repo-url`, default
    /// `https://github.com/fredsystems/freminal-fuzz-corpus.git`, branch
    /// `main`), laid out as `<target>/<file>`. libFuzzer names files by the
    /// SHA-1 of their content, so corpora from different machines merge
    /// without conflicts.
    ///
    /// `pull` clones the repository into a missing or empty root, fast-forwards
    /// (or rebases) an existing checkout, and adopts a pre-existing local
    /// corpus: its files stay and are committed by the next `push`. A root
    /// that is a checkout of another repository, or a non-empty directory
    /// holding anything but target directories, is refused untouched.
    ///
    /// `push` pulls first, minimises every target's corpus (honouring
    /// `--sandbox`), commits the result as `corpus: <host> <UTC time>` and
    /// pushes `main`, rebasing and retrying up to three times when the remote
    /// moved. Nothing is committed when nothing changed. A missing
    /// `user.email` falls back to a `freminal-fuzz` identity for that one
    /// commit; git configuration is never written.
    ///
    /// Authentication: with `FREMINAL_FUZZ_CORPUS_TOKEN` set (CI), remote git
    /// commands use an inline credential helper that reads the token from the
    /// environment (it never reaches disk or a command line) and never prompt.
    /// Without it, your normal git credentials are used.
    #[command(visible_alias = "fcr")]
    FuzzCorpus(fuzz::FuzzCorpusArgs),

    /// Report which fuzz targets reach the code a change touched (advisory)
    ///
    /// Compares `<BASE>...HEAD` and, for each changed `.rs` file under the
    /// parser, handler, buffer and protocol paths, lists the fuzz targets whose
    /// sources import its crate, then every `HostCapabilities` value a target
    /// sets to a closed variant. A release gate: ask whether each changed file
    /// is reachable. Always exits 0 unless git fails; works on stable.
    #[command(visible_alias = "fau")]
    FuzzAudit(fuzz::FuzzAuditArgs),

    /// Summarise downloaded nightly fuzz logs as markdown
    ///
    /// Takes one or more `gh run view <id> --log` outputs and prints, per run
    /// and per target, the planned and actual minutes, coverage and feature
    /// growth (and its last-quarter share), exec/s, the corpus size before and
    /// after the push's minimisation and the finding counts, plus the time
    /// spent outside fuzzing: pull, builds and push. Downloading the logs is
    /// left to you; nothing here touches the network.
    #[command(visible_alias = "frp")]
    FuzzReport(fuzz::FuzzReportArgs),

    /// Replay the findings of a fuzz run and write what each one shows
    ///
    /// Takes a list of `<target>/<name>` lines (`--names`), each naming a
    /// finding artifact in `<artifacts-root>/<target>/`. Replays each once, on
    /// its own and with the limits `fuzz-replay` uses, and writes
    /// `<target>/replay/<name>.log` (the output, capped) and
    /// `<target>/replay/<name>.md` (a markdown fragment: whether it
    /// reproduced, and the panic and backtrace). A finding that does not
    /// reproduce quotes the log of the fork job that found it, when one was
    /// kept. Lines that are not valid are skipped. At most `--max-findings`
    /// are replayed and no replay starts after `--time-budget` seconds. One
    /// finding failing never stops the others; the command fails only when the
    /// list cannot be read, a target does not build or a result cannot be
    /// written. Needs `nix develop .#fuzz`.
    #[command(visible_alias = "ftr")]
    FuzzTriage(fuzz::FuzzTriageArgs),

    /// Build the nightly fuzz run's issue body or run-summary details
    ///
    /// `--part body` prints the tracking-issue body: the counts, the
    /// per-target table, the new findings listed by name (at most 200; later
    /// runs dedupe against those lines), the worker warning and the replay
    /// fragments written by `fuzz-triage`. `--part details` prints what the
    /// run summary gets after its table: the worker warning and the fragments
    /// of every finding. The output is never longer than `--max-bytes`
    /// (default 60000): the closing text is reserved first and a fragment is
    /// added whole or not at all. Names are checked before they are used in a
    /// path.
    #[command(visible_alias = "fib")]
    FuzzIssueBody(fuzz::FuzzIssueBodyArgs),

    /// Work with the structured changelog (`changelog/` and `changelog.d/`)
    ///
    /// Released versions are one TOML file each in `changelog/`; unreleased
    /// changes are one fragment each in `changelog.d/`.
    Changelog {
        /// What to do with the changelog.
        #[command(subcommand)]
        action: changelog::ChangelogAction,
    },

    /// Compare the changelog with the security advisories on GitHub
    ///
    /// The version files say which advisories each release fixes, in the
    /// `advisories` of an entry, and which published ones it does not, in
    /// `unfixed_advisories`. Only `apply` changes anything on GitHub.
    Advisories {
        /// What to do with the advisories.
        #[command(subcommand)]
        action: advisories::AdvisoriesAction,
    },

    /// Work with the escape-sequence reference (`docs/vt/`)
    ///
    /// Sources, one file per sequence and the concept pages are structured
    /// data under `docs/vt/`.
    Vt {
        /// What to do with the reference.
        #[command(subcommand)]
        action: vt::VtAction,
    },

    /// Build the data bundle the website renders (`site-data/` and `site-data.tar.gz`)
    ///
    /// Writes JSON and markdown describing the release (manifest, configuration,
    /// command line, themes, keybindings, changelog, escape sequences, user
    /// docs) into `--out`. The output is byte-for-byte reproducible for the
    /// same commit. `--assets` adds `assets.json` for a release's files and
    /// needs `--tag`.
    SiteData(site_data::SiteDataArgs),
}

/// Linux package formats that [`package_local`] can produce.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
enum LocalPackageFormat {
    /// `.rpm` via `cargo-generate-rpm`.
    Rpm,
    /// `.deb` via `cargo-bundle`.
    Deb,
    /// `.AppImage` via `cargo-bundle`.
    Appimage,
}

impl Command {
    fn run(self) -> Result<()> {
        match self {
            Self::CI => ci(),
            Self::Build => build(),
            Self::Check => check(),
            Self::CheckMsrv => check_msrv(),
            Self::CheckWindows => check_windows(),
            Self::CheckMacos => check_macos(),
            Self::CheckGlPixel => clippy_gl_pixel_only(),
            Self::CheckDocs => check_docs(),
            Self::Deny => deny(),
            Self::Machete => machete(),
            Self::CheckReadme => check_readme(),
            Self::Coverage => coverage(),
            Self::Lint => lint(),
            Self::LintClippy => lint_clippy(),
            Self::LintDocs => lint_docs(),
            Self::LintFormatting => lint_format(),
            Self::LintTypos => lint_typos(),
            Self::LintMarkdown => lint_markdown(),
            Self::FixClippy => fix_clippy(),
            Self::FixFormatting => fix_format(),
            Self::FixTypos => fix_typos(),
            Self::Test => test(),
            Self::TestDocs => test_docs(),
            Self::TestDecoder => test_decoder(),
            Self::TestWayland { coverage } => wayland_test::test_wayland(if coverage {
                wayland_test::CoverageMode::On
            } else {
                wayland_test::CoverageMode::Off
            }),
            Self::TestX11 { coverage } => test_x11::test_x11(if coverage {
                wayland_test::CoverageMode::On
            } else {
                wayland_test::CoverageMode::Off
            }),
            Self::TestLibs => test_libs(),
            Self::BenchCompile => bench_compile(),
            Self::Precommit => precommit(),
            Self::BumpVersion { version } => bump_version(&version),
            Self::PackageLocal { formats } => package_local(&formats),
            Self::PruneTarget(args) => prune_target::run(&args),
            Self::Terminfo => terminfo::terminfo(),
            Self::UnicodeTables => unicode_tables::unicode_tables(),
            Self::FuzzList => fuzz::fuzz_list(),
            Self::Fuzz(args) => fuzz::fuzz(&args),
            Self::FuzzSmoke(args) => fuzz::fuzz_smoke(&args),
            Self::FuzzReplay(args) => fuzz::fuzz_replay(&args),
            Self::FuzzCmin(args) => fuzz::fuzz_cmin(&args),
            Self::FuzzCorpus(args) => fuzz::fuzz_corpus(&args),
            Self::FuzzAudit(args) => fuzz::fuzz_audit(&args),
            Self::FuzzReport(args) => fuzz::fuzz_report(&args),
            Self::FuzzTriage(args) => fuzz::fuzz_triage(&args),
            Self::FuzzIssueBody(args) => fuzz::fuzz_issue_body(&args),
            Self::Changelog { action } => changelog::run(action),
            Self::Advisories { action } => advisories::run(&action),
            Self::Vt { action } => vt::run(&action),
            Self::SiteData(args) => site_data::run(&args),
        }
    }
}

/// Run CI checks (lint, rustdoc, deny, machete, build, test, recording decoder
/// test, bench compile)
///
/// ## Step ordering rationale
///
/// 1. `lint` — fast feedback on style, typos, and clippy warnings before
///    spending time building or running tests.
/// 2. `check_docs` — builds the workspace rustdoc with warnings denied, so a
///    broken or private intra-doc link fails here rather than accumulating.
/// 3. `deny` — checks license compatibility and known-vulnerable dependencies;
///    fails fast if a new dep violates policy.
/// 4. `machete` — detects unused dependencies that would otherwise silently
///    inflate compile times and binary size.
/// 5. `build` — validates that the workspace compiles cleanly with all targets
///    and features; must pass before tests are meaningful.
/// 6. `test` — runs lib + doc tests only after the build is confirmed clean.
/// 7. `test_decoder` — runs the tests of the recording decoder, one of which
///    reads a fixture the Rust recording writer produced.
/// 8. `bench_compile` — compiles all benchmarks without running them;
///    catches benchmark compilation failures before the next manual bench run.
/// 9. `test_default_features` — runs clippy and tests again with **no** optional
///    features enabled. This catches `#[cfg(feature = "…")]` gating errors
///    where code behind a feature flag accidentally leaks into the default
///    build. (The previous steps use `--all-features`.)
fn ci() -> Result<()> {
    lint()?;
    check_docs()?;
    deny()?;
    machete()?;
    build()?;
    test()?;
    test_decoder()?;
    bench_compile()?;
    test_default_features()?;
    Ok(())
}

/// Append `-D warnings` to any rustdoc flags already in the environment.
/// The environment variable and value that deny rustdoc warnings for one
/// `cargo doc` run, keeping any flags the caller already set.
///
/// Cargo reads `CARGO_ENCODED_RUSTDOCFLAGS` (arguments separated by `0x1f`)
/// in preference to `RUSTDOCFLAGS`, so when the encoded form is set the
/// denial is appended there; appending to `RUSTDOCFLAGS` would be ignored.
fn rustdoc_env_denying_warnings(
    encoded: Option<&str>,
    plain: Option<&str>,
) -> (&'static str, String) {
    match encoded {
        // Cargo prefers the encoded variable even when it is empty (an empty
        // argument list), so an inherited empty value must carry the denial.
        Some("") => ("CARGO_ENCODED_RUSTDOCFLAGS", "-D\u{1f}warnings".to_owned()),
        Some(flags) => (
            "CARGO_ENCODED_RUSTDOCFLAGS",
            format!("{flags}\u{1f}-D\u{1f}warnings"),
        ),
        None => ("RUSTDOCFLAGS", rustdoc_flags_denying_warnings(plain)),
    }
}

fn rustdoc_flags_denying_warnings(existing: Option<&str>) -> String {
    match existing {
        Some(flags) if !flags.trim().is_empty() => format!("{} -D warnings", flags.trim()),
        _ => "-D warnings".to_owned(),
    }
}

/// Build the workspace rustdoc with every rustdoc warning denied.
///
/// Catches broken intra-doc links and public docs linking to private items
/// (`rustdoc::broken_intra_doc_links`, `rustdoc::private_intra_doc_links`),
/// which neither clippy nor `cargo check` see. The rustdoc flags are set on this
/// one `cargo doc` invocation only, so it cannot leak into the other gates.
/// `--document-private-items` is deliberately not passed: the docs that ship
/// are the public ones, and a public doc must not link to a private item.
/// `--all-features` documents the feature-gated modules too (`gl-pixel`,
/// `frame-profiling`, ...), which otherwise skip the gate entirely.
fn check_docs() -> Result<()> {
    let (var, flags) = rustdoc_env_denying_warnings(
        std::env::var("CARGO_ENCODED_RUSTDOCFLAGS").ok().as_deref(),
        std::env::var("RUSTDOCFLAGS").ok().as_deref(),
    );
    cmd(
        "cargo",
        ["doc", "--workspace", "--no-deps", "--all-features"],
    )
    .env(var, flags)
    .run_with_trace()?;
    Ok(())
}

/// Check license compatibility and known-vulnerable dependencies with `cargo-deny`
fn deny() -> Result<()> {
    run_cargo(vec!["deny", "check"])
}

/// Check for unused dependencies with `cargo-machete`
fn machete() -> Result<()> {
    cmd!("cargo-machete").run_with_trace()?;
    Ok(())
}

/// Build the project
fn build() -> Result<()> {
    run_cargo(vec!["build", "--all-targets", "--all-features"])
}

/// Run clippy with warnings denied.
///
/// Runs clippy (a superset of `cargo check`) rather than a bare `cargo
/// check` so the CI `check` matrix — which runs this on every target OS —
/// is a genuine fail-on-warning gate. This is what catches platform-specific
/// warnings (e.g. `dead_code` for a function whose only non-test caller is
/// behind `#[cfg(...)]` on another OS) that a warning-permissive `cargo
/// check` would emit but not fail on.
///
/// Lints [`LINT_PACKAGE_SCOPE`], the same packages as [`lint_clippy`], so the
/// per-OS matrix also covers `freminal-windowing` (the crate with the most
/// platform-specific code) and `xtask`, neither of which is a default member.
///
/// Deliberately does **not** run [`clippy_gl_pixel_only`]: that combination
/// is a Linux-harness concern and would be recompiled on every matrix leg for
/// no extra platform coverage. It runs from [`lint_clippy`], from
/// [`check_windows`] (for the Windows target) and from one Linux CI leg.
///
/// A second pass, [`lib_only_clippy_args`], lints libraries and binaries only,
/// with default features, the way a release package builds them. CI runs
/// `check` natively on each OS; on macOS that pass covers `freminal` and
/// `freminal-notify`, which no local gate can build.
fn check() -> Result<()> {
    let mut args = vec!["clippy"];
    args.extend(LINT_PACKAGE_SCOPE);
    args.extend(["--all-targets", "--all-features", "--", "-D", "warnings"]);
    run_cargo(args)?;
    run_cargo(lib_only_clippy_args(None))
}

/// The `cargo` arguments of the lib/bin-only clippy run, optionally for an
/// explicit `--target` (see [`check_windows`]).
///
/// Test targets turn dev-dependency features (each crate's `test-utils`) on
/// for the libraries, so the `--all-targets` passes hide non-test code that
/// reaches an item existing only under a crate's `test-utils` feature (on some
/// platforms). This pass builds libraries and binaries the way a release
/// package does.
///
/// `xtask` is excluded: it is build tooling that never ships, its normal
/// dependency on `freminal-common` turns on that crate's `schema` feature for
/// every member of a `--workspace` build, and the all-targets passes already
/// lint it. With it excluded, no member enables another's optional feature
/// through a normal dependency, so the libraries and binaries get the features
/// a release package gets, apart from the dev profile. There is no
/// `--all-features`, since that would turn `test-utils` on.
fn lib_only_clippy_args(target: Option<&'static str>) -> Vec<&'static str> {
    let mut args = vec!["clippy"];
    args.extend(LINT_PACKAGE_SCOPE);
    args.extend(["--exclude", "xtask"]);
    if let Some(target) = target {
        args.extend(["--target", target]);
    }
    args.extend(["--lib", "--bins", "--", "-D", "warnings"]);
    args
}

/// Run clippy on `freminal` with only the `gl-pixel` feature enabled.
///
/// `--all-features` enables `gpu-profiling` and `frame-profiling`, which use
/// GL facade items that `gl-pixel` alone does not, so a `dead_code` warning
/// confined to the `gl-pixel`-only combination is invisible to every
/// `--all-features` gate. The `gl-pixel` CI job only runs
/// tests, so this is where that combination is linted. Scoped to the one
/// package that defines the feature: a `--workspace` run would unify the
/// features of the other members back in.
fn clippy_gl_pixel_only() -> Result<()> {
    run_cargo(gl_pixel_only_clippy_args(None))
}

/// The `cargo` arguments of the `gl-pixel`-only clippy run, optionally for an
/// explicit `--target` (see [`check_windows`]).
fn gl_pixel_only_clippy_args(target: Option<&'static str>) -> Vec<&'static str> {
    let mut args = vec!["clippy", "-p", "freminal", "--features", "gl-pixel"];
    if let Some(target) = target {
        args.extend(["--target", target]);
    }
    args.extend(["--all-targets", "--", "-D", "warnings"]);
    args
}

/// Verify the workspace compiles on the MSRV toolchain.
///
/// Deliberately `cargo check`, **not** clippy, and warnings are **not**
/// denied. The MSRV contract is "freminal builds on `rust-version`", not
/// "the MSRV toolchain's clippy agrees with current clippy". Linting with two
/// clippy versions under `-D warnings` forces code to satisfy the
/// intersection of two drifting lint sets (which sometimes conflict, e.g.
/// MSRV `must_use_candidate` vs current `double_must_use`), and no local gate
/// runs the MSRV clippy, so those failures only ever surfaced in CI.
/// Clippy with `-D warnings` runs on stable only (`check`).
///
/// The caller selects the toolchain (CI: `dtolnay/rust-toolchain` pinned to
/// the `rust-version` in the workspace `Cargo.toml`).
///
/// Deliberately left on the workspace `default-members` rather than
/// [`LINT_PACKAGE_SCOPE`]: this is a build check of the crates that ship on
/// the MSRV, and `freminal` (a default member) depends on `freminal-windowing`,
/// so that crate is compiled here as part of the shipped binary. `xtask` is
/// build tooling that never ships and is not held to the MSRV.
fn check_msrv() -> Result<()> {
    run_cargo(vec!["check", "--all-targets", "--all-features"])
}

/// The package selection of every lint and test gate ([`check`],
/// [`lint_clippy`], [`fix_clippy`], [`check_windows`], [`test_libs`],
/// [`test_docs`] and [`test_default_features`]): the whole workspace.
///
/// The workspace's `default-members` leave out `freminal-windowing`, `xtask`
/// and the vendored `portable-pty`, so a bare `cargo clippy` / `cargo test`
/// never covered them. Vendored crates are held to the workspace lints like
/// every other member, so they are linted and tested here too.
const LINT_PACKAGE_SCOPE: [&str; 1] = ["--workspace"];

/// Run clippy for the `x86_64-pc-windows-gnu` target with warnings denied.
///
/// Lints [`LINT_PACKAGE_SCOPE`], so `freminal-windowing` (the crate with the
/// most `#[cfg(windows)]` code) and `xtask` are covered too.
///
/// Cross-checks the Windows-only `#[cfg(windows)]` code paths (portable-pty's
/// `ConPTY` backend, the kitty shared-memory tests, etc.) from a Linux dev host,
/// so Windows-specific lints and `#[cfg]`-gated compile errors are caught
/// locally instead of only in GitHub CI. Clippy type-checks but does not link,
/// so this needs only the windows-gnu target std plus a mingw `cc` for cargo's
/// link-probe — both provided by the `default` dev shell (never the `ci`
/// shell). See `flake.nix` `windowsCheck` for the toolchain wiring.
///
/// Runs three passes: all targets with all features, the `gl-pixel`-only
/// combination, and the lib/bin-only pass ([`lib_only_clippy_args`]). The last
/// is the only local check of `freminal`'s library code on a non-Linux target
/// with dev-dependency features off (`check_macos` excludes `freminal`).
///
/// Requires the Windows target + linker from the dev shell; if the target std
/// is missing, cargo emits a clear "target may not be installed" error.
///
/// The dev shell puts two toolchains on `PATH` — the CI toolchain (no
/// windows-gnu std) and the windows-capable one — so this cannot rely on
/// `which cargo`. When `FREMINAL_WINDOWS_CARGO` is set (by the `default` dev
/// shell), invoke that cargo explicitly and drop the inherited `CARGO`
/// (which points at the *outer* `cargo xtask` binary) so the chosen cargo
/// dispatches its own matching `rustc`.
fn check_windows() -> Result<()> {
    run_cross_cargo(CROSS_CARGO_WINDOWS, windows_clippy_args())?;
    // The `gl-pixel`-only combination hides items that `--all-features`
    // keeps alive, on this target as on Linux.
    run_cross_cargo(
        CROSS_CARGO_WINDOWS,
        gl_pixel_only_clippy_args(Some(WINDOWS_TARGET)),
    )?;
    // Libraries and binaries only, default features: see
    // [`lib_only_clippy_args`].
    run_cross_cargo(
        CROSS_CARGO_WINDOWS,
        lib_only_clippy_args(Some(WINDOWS_TARGET)),
    )
}

/// The target [`check_windows`] lints for.
const WINDOWS_TARGET: &str = "x86_64-pc-windows-gnu";

/// The `cargo` arguments of the all-targets, all-features pass of
/// [`check_windows`].
fn windows_clippy_args() -> Vec<&'static str> {
    let mut args = vec!["clippy"];
    args.extend(LINT_PACKAGE_SCOPE);
    args.extend([
        "--target",
        WINDOWS_TARGET,
        "--all-targets",
        "--all-features",
        "--",
        "-D",
        "warnings",
    ]);
    args
}

/// Run clippy for the `aarch64-apple-darwin` target with warnings denied.
///
/// The macOS counterpart of [`check_windows`]: it type-checks and lints the
/// `#[cfg(target_os = "macos")]` code paths from a Linux dev host, over the
/// same [`LINT_PACKAGE_SCOPE`] minus the two packages below. Clippy does not
/// link, so no Apple linker is needed, only the target std from the
/// `default` dev shell (see `flake.nix` `crossCheckToolchain`). It does not
/// catch anything that only fails at link or run time.
///
/// Excludes `freminal-notify` and `freminal`: `freminal-notify` depends on
/// `mac-notification-sys` on macOS, whose build script compiles Objective-C
/// against Apple's Foundation headers, which only the macOS SDK provides and a
/// Linux host does not have. `freminal` depends on `freminal-notify`, so it
/// goes too. Everything else, including `freminal-windowing` and
/// `freminal-clipboard`, checks without the SDK.
///
/// Unlike [`check_windows`] it does not run the `gl-pixel`-only combination:
/// that run is scoped to the `freminal` package, which is excluded here.
fn check_macos() -> Result<()> {
    let mut args = vec!["clippy"];
    args.extend(LINT_PACKAGE_SCOPE);
    args.extend([
        "--exclude",
        "freminal-notify",
        "--exclude",
        "freminal",
        "--target",
        "aarch64-apple-darwin",
        "--all-targets",
        "--all-features",
        "--",
        "-D",
        "warnings",
    ]);
    run_cross_cargo(CROSS_CARGO_MACOS, args)
}

/// Environment variable naming the windows-capable `cargo` (set by the
/// `default` dev shell).
const CROSS_CARGO_WINDOWS: &str = "FREMINAL_WINDOWS_CARGO";

/// Environment variable naming the macOS-capable `cargo` (set by the
/// `default` dev shell).
const CROSS_CARGO_MACOS: &str = "FREMINAL_MACOS_CARGO";

/// Run `cargo` with `args` on the cross-check toolchain named by the
/// environment variable `env_var` (see [`check_windows`] for why the
/// toolchain must be selected explicitly).
fn run_cross_cargo(env_var: &str, args: Vec<&str>) -> Result<()> {
    match std::env::var(env_var) {
        Ok(cargo) if !cargo.is_empty() => {
            let [rustc, path] = cross_cargo_env(env_var, &cargo)?;
            cmd(&cargo, args)
                .env_remove("CARGO")
                .env(rustc.0, rustc.1)
                .env(path.0, path.1)
                .run_with_trace()?;
            Ok(())
        }
        _ => {
            tracing::warn!(
                "{env_var} is not set; falling back to the cargo on PATH. \
                 Are you in the `default` dev shell? (the `ci` shell has no cross toolchain)"
            );
            run_cargo(args)
        }
    }
}

/// The variables that select the cross-check toolchain whose cargo is at
/// `cargo`, the value of the environment variable `env_var`.
///
/// cargo resolves `rustc` via `RUSTC`/PATH, not its own sibling, and the CI
/// toolchain (without the target std) is also on PATH. So `RUSTC` is the sibling
/// rustc, and the toolchain's bin dir comes first in PATH. The caller must also
/// drop the inherited `CARGO`, which names the outer `cargo xtask` binary.
fn cross_cargo_env(env_var: &str, cargo: &str) -> Result<[(&'static str, std::ffi::OsString); 2]> {
    let bin_dir = std::path::Path::new(cargo)
        .parent()
        .ok_or_else(|| color_eyre::eyre::eyre!("{env_var} has no parent dir: {cargo}"))?;
    let path = std::env::var("PATH").unwrap_or_default();
    Ok([
        ("RUSTC", bin_dir.join("rustc").into()),
        ("PATH", format!("{}:{path}", bin_dir.display()).into()),
    ])
}

/// Run cargo-rdme to check if README.md is up-to-date with the library documentation
fn check_readme() -> Result<()> {
    run_cargo(vec!["rdme", "--workspace-project", "freminal", "--check"])
}

/// Generate code coverage report
///
/// Runs the tests under `cargo-nextest` (`llvm-cov nextest`), the same runner
/// as [`test_libs`], over the same packages ([`LINT_PACKAGE_SCOPE`], every
/// workspace package). The workspace's `default-members` would leave out
/// `freminal-windowing`, `portable-pty`, `filedescriptor` and `xtask`, so
/// their tests would never contribute coverage. Doctests are not included, as
/// they were not under plain `cargo llvm-cov` either.
fn coverage() -> Result<()> {
    let mut args = vec!["llvm-cov", "nextest"];
    args.extend(LINT_PACKAGE_SCOPE);
    args.extend([
        "--lcov",
        "--output-path",
        "target/lcov.info",
        "--all-features",
    ]);
    run_cargo(args)
}

/// Lint formatting, typos, clippy, docs, and markdown
fn lint() -> Result<()> {
    lint_clippy()?;
    lint_docs()?;
    lint_format()?;
    lint_typos()?;
    lint_markdown()
}

/// Run clippy on the project: every workspace package
/// ([`LINT_PACKAGE_SCOPE`]), warnings denied.
fn lint_clippy() -> Result<()> {
    let mut args = vec!["clippy"];
    args.extend(LINT_PACKAGE_SCOPE);
    args.extend(["--all-targets", "--all-features", "--", "-D", "warnings"]);
    run_cargo(args)?;
    clippy_gl_pixel_only()
}

/// Fix clippy warnings in the project, over the same [`LINT_PACKAGE_SCOPE`]
/// as [`lint_clippy`].
fn fix_clippy() -> Result<()> {
    let mut args = vec!["clippy"];
    args.extend(LINT_PACKAGE_SCOPE);
    args.extend([
        "--all-targets",
        "--all-features",
        "--fix",
        "--allow-dirty",
        "--allow-staged",
        "--",
        "-D",
        "warnings",
    ]);
    run_cargo(args)
}

/// Check that docs build without errors using flags for docs.rs
///
/// `docs-rs` is a third-party cargo subcommand that simulates the docs.rs
/// build environment, running `cargo doc` with the same feature flags and
/// `RUSTDOCFLAGS` that docs.rs uses.  It is a **soft dependency**: if the
/// binary is not installed the check is skipped with a warning rather than
/// failing CI.  This allows contributors without the tool installed to run
/// `cargo xtask ci` locally without errors.
///
/// The function iterates over all workspace default packages because docs.rs
/// builds each crate independently — a doc error in one crate may not surface
/// when building the whole workspace at once.
///
/// `run_cargo_nightly` is used because docs.rs requires the nightly toolchain
/// to resolve intra-doc links and generate the `--document-private-items`
/// output that docs.rs produces.
fn lint_docs() -> Result<()> {
    // ensure docs-rs is installed, if not, just return Ok(())
    if cmd!("docs-rs").run().is_err() {
        tracing::warn!("docs-rs is not installed, skipping lint_docs.");
        return Ok(());
    }

    let meta = MetadataCommand::new()
        .exec()
        .wrap_err("failed to get cargo metadata")?;
    for package in meta.workspace_default_packages() {
        run_cargo_nightly(vec!["docs-rs", "--package", &package.name])?;
    }
    Ok(())
}

/// Lint formatting issues in the project
fn lint_format() -> Result<()> {
    run_cargo_nightly(vec!["fmt", "--all", "--check"])
}

/// Fix formatting issues in the project
fn fix_format() -> Result<()> {
    run_cargo_nightly(vec!["fmt", "--all"])
}

/// Lint markdown files using [markdownlint-cli2](https://github.com/DavidAnson/markdownlint-cli2)
///
/// The globs exclude build output (`target`), the direnv cache (`.direnv`,
/// which holds full copies of the flake inputs), vendored `node_modules` and
/// the git directory itself; none of it is first-party markdown.
///
/// `.git` is excluded because `**/*.md` matches inside it and nothing else
/// filters it out: markdownlint-cli2 is given globs rather than file names, so
/// it never consults git about what is tracked. A checkout holding notes there
/// therefore failed this check while every tracked file passed, and only
/// locally — a fresh clone has no markdown under `.git`, so CI never saw it.
fn lint_markdown() -> Result<()> {
    cmd!(
        "markdownlint-cli2",
        "**/*.md",
        "!target",
        "!**/target",
        "!.direnv",
        "!**/.direnv",
        "!.git",
        "!**/.git",
        "!**/node_modules"
    )
    .run_with_trace()?;

    Ok(())
}

/// Check for typos in the project using [typos-cli](https://github.com/crate-ci/typos/)
fn lint_typos() -> Result<()> {
    cmd!("typos").run_with_trace()?;
    Ok(())
}

/// Fix typos in the project
fn fix_typos() -> Result<()> {
    cmd!("typos", "-w").run_with_trace()?;
    Ok(())
}

/// Run tests for libs and docs
fn test() -> Result<()> {
    test_libs()?;
    test_docs()?;
    Ok(())
}

/// Run the tests of `sequence_decoder.py` from the workspace root.
fn test_decoder() -> Result<()> {
    let metadata = MetadataCommand::new()
        .no_deps()
        .exec()
        .wrap_err("cargo metadata failed")?;
    cmd!("python3", "-m", "unittest", "test_sequence_decoder")
        .dir(metadata.workspace_root)
        .run_with_trace()?;
    Ok(())
}

/// Run doc tests for [`LINT_PACKAGE_SCOPE`] (every workspace package)
fn test_docs() -> Result<()> {
    let mut args = vec!["test"];
    args.extend(LINT_PACKAGE_SCOPE);
    args.extend(["--doc", "--all-features"]);
    run_cargo(args)
}

/// Run lib tests for [`LINT_PACKAGE_SCOPE`] (every workspace package)
///
/// The scope is not the workspace's `default-members`: those leave out
/// `freminal-windowing` and `xtask`, whose tests would then never run in any
/// gate.
///
/// Runs under `cargo-nextest` (configured in `.config/nextest.toml`), which
/// executes each test in its own process scheduled across every core and
/// every test binary at once. `cargo test` runs the binaries one after
/// another, so its wall time is the sum of the binaries; nextest's is roughly
/// the slowest single test (~22s -> ~5s here). nextest cannot run
/// doctests, so [`test_docs`] still uses `cargo test --doc`.
///
/// Uses explicit target flags instead of `--all-targets` to exclude
/// benchmarks.  `--all-targets` is equivalent to `--lib --bins --tests
/// --benches --examples`; including `--benches` causes Criterion harnesses
/// to compile and run in test mode, which is unnecessary overhead —
/// especially in the pre-commit hook.  Benchmark compilation is verified
/// separately by `bench_compile()`.
fn test_libs() -> Result<()> {
    let mut args = vec!["nextest", "run"];
    args.extend(LINT_PACKAGE_SCOPE);
    args.extend(["--lib", "--bins", "--tests", "--examples", "--all-features"]);
    run_cargo(args)
}

/// Compile all benchmarks without running them.
///
/// This catches benchmark compilation failures early, without the cost of
/// actually executing the benchmarks. Benchmark results on shared CI runners
/// are meaningless due to noisy neighbors, so only compilation is verified.
fn bench_compile() -> Result<()> {
    run_cargo(vec!["bench", "--no-run", "--all"])
}

/// Run clippy and tests with **default features only** (no `--all-features`).
///
/// This is the complement to the main CI steps which use `--all-features`.
/// It catches `#[cfg(feature = "…")]` gating errors where code behind an
/// optional feature flag accidentally leaks into or breaks the default build.
/// For example, the `frame-profiling` feature gates render-path
/// instrumentation; this step ensures the workspace compiles and tests pass
/// without it. Covers the same [`LINT_PACKAGE_SCOPE`] as the all-features
/// passes.
///
/// The `--all-targets` clippy run turns each crate's `test-utils` feature back
/// on through dev-dependencies, so it is followed by the lib/bin-only pass
/// ([`lib_only_clippy_args`]), which builds the libraries and binaries without
/// them.
fn test_default_features() -> Result<()> {
    tracing::info!("running default-features pass (no optional features)");
    let mut clippy = vec!["clippy"];
    clippy.extend(LINT_PACKAGE_SCOPE);
    clippy.extend(["--all-targets", "--", "-D", "warnings"]);
    run_cargo(clippy)?;
    run_cargo(lib_only_clippy_args(None))?;

    let mut nextest = vec!["nextest", "run"];
    nextest.extend(LINT_PACKAGE_SCOPE);
    nextest.extend(["--lib", "--bins", "--tests", "--examples"]);
    run_cargo(nextest)?;

    let mut doc = vec!["test"];
    doc.extend(LINT_PACKAGE_SCOPE);
    doc.push("--doc");
    run_cargo(doc)?;
    Ok(())
}

/// Lightweight pre-commit check.
///
/// The separate pre-commit hooks already cover clippy, rustfmt, codespell,
/// typos, markdownlint, and prettier.  This subcommand runs only the checks that
/// those hooks do NOT cover:
///
/// 1. `changelog check` — the changelog sources and `CHANGELOG.md` (fast).
/// 2. `vt check` — the escape-sequence data and its generated documents (fast).
/// 3. `test_decoder` — the tests of the recording decoder (a few seconds).
/// 4. `test` — lib + doc tests with all features.
/// 5. `machete` — unused dependency detection (fast).
///
/// Skipped (handled by other hooks or too slow for pre-commit):
/// - clippy (separate hook)
/// - rustfmt (separate hook)
/// - codespell and typos (separate hooks)
/// - markdownlint (separate hook)
/// - `lint_docs` / docs-rs (slow, CI-only)
/// - cargo-deny (slow, CI-only)
/// - cargo build (redundant — tests compile everything)
/// - `bench_compile` (slow, CI-only)
/// - `test_default_features` (slow, CI-only — catches feature gating errors)
fn precommit() -> Result<()> {
    // First, because it is fast and a stale `CHANGELOG.md` is the likeliest
    // reason a commit is rejected.
    changelog::check()?;
    // Also fast: the escape-sequence data, and the documents generated from it.
    vt::check()?;
    // A second or two, and a change to the recording format can break it.
    test_decoder()?;
    test()?;
    machete()?;
    Ok(())
}

/// Bump the version string in all locations across the workspace.
///
/// Updates:
/// 1. `Cargo.toml` — `[workspace.package] version = "…"`
/// 2. `flake.nix` — `version = "…"` (nix package version)
/// 3. `flake.nix` — `CFBundleVersion` and `CFBundleShortVersionString` in the
///    macOS Info.plist heredoc
///
/// The function reads the current version from `Cargo.toml` and replaces
/// matching occurrences with the new version. Missing expected occurrences
/// are not ignored silently: the command emits warnings for files that do
/// not contain the old version string and then continues successfully.
/// Translate a `SemVer` version into an RPM-legal `Version` string.
///
/// RPM's `Version` field forbids the hyphen `-` (it is the separator between
/// the `Version` and `Release` components of a `NEVRA`), but `SemVer` uses `-`
/// to introduce the pre-release identifier. RPM does, however, understand the
/// tilde operator `~`, which sorts *older* than the same version without it —
/// exactly mirroring `SemVer` pre-release ordering (`0.9.0~beta.2` < `0.9.0`).
///
/// The translation is:
///
/// * the first `-` (the `SemVer` pre-release separator) becomes `~`;
/// * any further `-` (hyphens permitted *inside* `SemVer` identifiers, e.g.
///   `0.9.0-x-y`) become `_`, which is RPM-legal and ordering-neutral;
/// * everything else is left untouched (`.`, `+` build metadata, and ASCII
///   alphanumerics are all valid in an RPM `Version`).
///
/// The input is first parsed with [`semver::Version::parse`], so it is
/// guaranteed to contain only the `SemVer`-legal character set
/// (`0-9A-Za-z.-+`). That guarantee is what makes this translation total: the
/// only RPM-illegal character a parsed `SemVer` can contain is `-`, and both
/// occurrences of it are handled above. Any genuinely malformed input (e.g.
/// containing `&`) is rejected by the parse before translation.
fn rpm_version(new_version: &str) -> Result<String> {
    // Parsing rejects anything that is not well-formed SemVer, which also
    // rejects any character outside the SemVer-legal set.
    semver::Version::parse(new_version)
        .wrap_err_with(|| format!("invalid semver version: {new_version}"))?;

    let mut out = String::with_capacity(new_version.len());
    let mut seen_hyphen = false;
    for ch in new_version.chars() {
        if ch == '-' {
            if seen_hyphen {
                // A hyphen inside an identifier — RPM-illegal, map to '_'.
                out.push('_');
            } else {
                // The pre-release separator — map to the tilde operator.
                out.push('~');
                seen_hyphen = true;
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

fn bump_version(new_version: &str) -> Result<()> {
    // Validate that the new version is valid semver, and derive the RPM-legal
    // form up front so an invalid version fails before any files are touched.
    semver::Version::parse(new_version)
        .wrap_err_with(|| format!("invalid semver version: {new_version}"))?;
    let new_rpm_version = rpm_version(new_version)?;

    // Read current version from Cargo.toml.
    let cargo_toml_path = "Cargo.toml";
    let cargo_content = fs::read_to_string(cargo_toml_path)
        .wrap_err_with(|| format!("failed to read {cargo_toml_path}"))?;

    // Extract current version from the workspace.package section.
    let old_version = cargo_content
        .lines()
        .find(|line| line.starts_with("version = \""))
        .and_then(|line| line.strip_prefix("version = \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .ok_or_else(|| {
            color_eyre::eyre::eyre!("could not find 'version = \"…\"' in {cargo_toml_path}")
        })?
        .to_owned();

    if old_version == new_version {
        tracing::info!("version is already {new_version}, nothing to do");
        // Still reconcile the RPM Version override in case it has drifted out
        // of sync with the workspace version (the override is RPM-illegal to
        // leave stale, and `cargo generate-rpm` reads it instead of the
        // workspace version).
        update_rpm_version("freminal/Cargo.toml", &new_rpm_version)?;
        return Ok(());
    }

    tracing::info!("bumping version: {old_version} -> {new_version}");

    // 1. Update Cargo.toml
    let old_cargo_line = format!("version = \"{old_version}\"");
    let new_cargo_line = format!("version = \"{new_version}\"");

    let updated_cargo = cargo_content.replacen(&old_cargo_line, &new_cargo_line, 1);
    color_eyre::eyre::ensure!(
        updated_cargo != cargo_content,
        "failed to replace version in {cargo_toml_path}"
    );
    fs::write(cargo_toml_path, &updated_cargo)
        .wrap_err_with(|| format!("failed to write {cargo_toml_path}"))?;
    tracing::info!("  updated {cargo_toml_path}");

    // 2. Update flake.nix — all occurrences of the old version.
    let flake_path = "flake.nix";
    let flake_content =
        fs::read_to_string(flake_path).wrap_err_with(|| format!("failed to read {flake_path}"))?;

    let updated_flake = flake_content.replace(&old_version, new_version);
    let replacements = flake_content.matches(&old_version).count();
    if replacements == 0 {
        tracing::warn!("no version strings found in {flake_path} — is it already updated?");
    } else {
        fs::write(flake_path, &updated_flake)
            .wrap_err_with(|| format!("failed to write {flake_path}"))?;
        tracing::info!("  updated {flake_path} ({replacements} occurrences)");
    }

    // 3. Update the RPM `Version` override in freminal/Cargo.toml.
    //
    // RPM forbids '-' in its Version field, so `cargo generate-rpm` reads this
    // tilde-translated override from `[package.metadata.generate-rpm].version`
    // instead of the workspace SemVer version.
    update_rpm_version("freminal/Cargo.toml", &new_rpm_version)?;

    tracing::info!("version bump complete: {old_version} -> {new_version}");
    tracing::info!("  rpm Version override: {new_rpm_version}");
    // 4. Refresh the workspace members' versions in the fuzz crate's own
    // lockfile. `fuzz/` is a separate workspace, so `cargo check` at the root
    // never touches `fuzz/Cargo.lock`; left stale, every fuzz run rewrites it.
    // `--workspace` keeps every registry dependency at its locked version.
    // Not `--offline`: re-resolving still needs the index entry of every
    // locked crate, and a fresh CI runner has none cached for the fuzz-only
    // dependencies (`libfuzzer-sys`), so the nightly build failed there.
    cmd!("cargo", "update", "--workspace")
        .dir("fuzz")
        .run()
        .wrap_err("failed to refresh fuzz/Cargo.lock")?;
    tracing::info!("  updated fuzz/Cargo.lock");

    tracing::info!("remember to run `cargo check` to update Cargo.lock");

    Ok(())
}

/// Rewrite the `version = "…"` line under `[package.metadata.generate-rpm]`
/// in the given manifest to `new_rpm_version`.
///
/// The package's own version is set via `version.workspace = true`, so the
/// only literal `version = "…"` line in `freminal/Cargo.toml` is the RPM
/// override; this locates the `[package.metadata.generate-rpm]` table and
/// rewrites the first `version = "…"` line that follows it.
fn update_rpm_version(manifest_path: &str, new_rpm_version: &str) -> Result<()> {
    let content = fs::read_to_string(manifest_path)
        .wrap_err_with(|| format!("failed to read {manifest_path}"))?;

    let mut in_rpm_section = false;
    let mut replaced = false;
    let mut updated = String::with_capacity(content.len());

    for line in content.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('[') {
            in_rpm_section = trimmed.starts_with("[package.metadata.generate-rpm]");
        }

        if in_rpm_section && !replaced && trimmed.starts_with("version = \"") {
            updated.push_str("version = \"");
            updated.push_str(new_rpm_version);
            updated.push('"');
            replaced = true;
        } else {
            updated.push_str(line);
        }
        updated.push('\n');
    }

    color_eyre::eyre::ensure!(
        replaced,
        "could not find a 'version = \"…\"' line under \
         [package.metadata.generate-rpm] in {manifest_path}"
    );

    // Preserve the absence of a trailing newline if the original lacked one.
    let final_content = if content.ends_with('\n') {
        updated
    } else {
        updated.trim_end_matches('\n').to_owned()
    };

    fs::write(manifest_path, final_content)
        .wrap_err_with(|| format!("failed to write {manifest_path}"))?;
    tracing::info!("  updated {manifest_path} (rpm Version = {new_rpm_version})");
    Ok(())
}

/// The standard glibc ELF interpreter path on x86-64 Linux distros.
///
/// Nix-built binaries point their interpreter at a `/nix/store/...` glibc that
/// does not exist on a normal distro; resetting it to this canonical path is
/// what makes a locally-built artifact portable.
const PORTABLE_INTERPRETER: &str = "/lib64/ld-linux-x86-64.so.2";

/// The release binary path that every Linux packager reads from.
const RELEASE_BINARY: &str = "target/release/freminal";

/// Build Linux packages locally with a portable ELF interpreter.
///
/// See the [`Command::PackageLocal`] documentation for the why.  The mechanics
/// differ per format because of *when* the binary is read:
///
/// * `cargo-generate-rpm` copies `target/release/freminal` verbatim and does
///   **not** rebuild, so the binary is patched in place *before* packaging.
/// * `cargo-bundle` runs its own `cargo build` (which relinks and restores the
///   Nix interpreter) before copying, so pre-patching is futile; instead the
///   binary embedded *inside* the built `.deb` / `.AppImage` is patched and the
///   artifact repacked.
fn package_local(formats: &[LocalPackageFormat]) -> Result<()> {
    let formats: Vec<LocalPackageFormat> = if formats.is_empty() {
        vec![
            LocalPackageFormat::Rpm,
            LocalPackageFormat::Deb,
            LocalPackageFormat::Appimage,
        ]
    } else {
        formats.to_vec()
    };

    ensure_tool("patchelf")?;

    // A clean release build first so every packager sees the same binary.
    run_cargo(vec!["build", "--release", "-p", "freminal"])?;

    let want_rpm = formats.contains(&LocalPackageFormat::Rpm);
    let want_deb = formats.contains(&LocalPackageFormat::Deb);
    let want_appimage = formats.contains(&LocalPackageFormat::Appimage);

    // RPM path: patch the binary in place, then generate-rpm (no rebuild).
    if want_rpm {
        ensure_tool("cargo-generate-rpm")?;
        patch_binary_in_place(RELEASE_BINARY)?;
        cmd!("cargo-generate-rpm", "-p", "freminal").run_with_trace()?;
        tracing::info!("rpm: target/generate-rpm/*.rpm (interpreter patched)");
    }

    // Bundle path: cargo-bundle relinks, so patch the embedded binary after.
    if want_deb || want_appimage {
        ensure_tool("cargo-bundle")?;
        run_cargo(vec!["bundle", "--release", "-p", "freminal"])?;

        if want_deb {
            ensure_tool("dpkg-deb")?;
            patch_deb_interpreter("target/release/bundle/deb")?;
        }
        if want_appimage {
            ensure_tool("unsquashfs")?;
            ensure_tool("mksquashfs")?;
            patch_appimage_interpreter("target/release/bundle/appimage")?;
        }
    }

    Ok(())
}

/// Fail with a clear message if a required external tool is not on `PATH`.
///
/// Per the flake-dev-shell-discipline, missing tools indicate an incomplete
/// dev shell, not broken logic — so this surfaces the gap instead of trying to
/// work around it.  A std-only `PATH` scan avoids adding a dependency just to
/// locate an executable.
fn ensure_tool(tool: &str) -> Result<()> {
    let path =
        std::env::var_os("PATH").ok_or_else(|| color_eyre::eyre::eyre!("PATH is not set"))?;
    let found = std::env::split_paths(&path).any(|dir| {
        let candidate = dir.join(tool);
        candidate.is_file() && is_executable(&candidate)
    });
    color_eyre::eyre::ensure!(found, "required tool `{tool}` not found on PATH");
    Ok(())
}

/// Whether a path is executable by the current user (Unix); on other platforms
/// existence as a file is treated as sufficient.
#[cfg(unix)]
fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
const fn is_executable(_path: &std::path::Path) -> bool {
    true
}

/// Reset a binary's ELF interpreter to the portable path and strip its rpath.
///
/// patchelf cannot rewrite a file that is hardlinked / busy in place reliably,
/// so the edit is done on a copy that is then moved over the original.
fn patch_binary_in_place(path: &str) -> Result<()> {
    let before = cmd!("patchelf", "--print-interpreter", path)
        .read()
        .wrap_err_with(|| format!("failed to read interpreter of {path}"))?;
    tracing::info!("patching {path} (was {})", before.trim());

    let tmp = format!("{path}.patched");
    fs::copy(path, &tmp).wrap_err_with(|| format!("failed to copy {path}"))?;
    cmd!("patchelf", "--set-interpreter", PORTABLE_INTERPRETER, &tmp).run_with_trace()?;
    cmd!("patchelf", "--remove-rpath", &tmp).run_with_trace()?;
    fs::rename(&tmp, path).wrap_err_with(|| format!("failed to replace {path}"))?;
    Ok(())
}

/// Find the single artifact with the given extension in a bundle output dir.
fn single_artifact(dir: &str, extension: &str) -> Result<std::path::PathBuf> {
    let mut found = None;
    for entry in fs::read_dir(dir).wrap_err_with(|| format!("failed to read {dir}"))? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) == Some(extension) {
            if found.is_some() {
                color_eyre::eyre::bail!("multiple .{extension} artifacts in {dir}");
            }
            found = Some(path);
        }
    }
    found.ok_or_else(|| color_eyre::eyre::eyre!("no .{extension} artifact in {dir}"))
}

/// Patch the interpreter of the binary inside a built `.deb` and repack it.
///
/// `dpkg-deb -R` / `-b` round-trips the package and regenerates `md5sums`, so
/// rewriting `usr/bin/freminal` in the extracted tree and rebuilding is
/// sufficient. `--root-owner-group` keeps files owned by root:root.
fn patch_deb_interpreter(dir: &str) -> Result<()> {
    let deb = single_artifact(dir, "deb")?;
    let deb = deb.to_string_lossy().into_owned();
    let workdir = tempfile::tempdir().wrap_err("failed to create tempdir")?;
    let work = workdir.path().to_string_lossy().into_owned();

    cmd!("dpkg-deb", "-R", &deb, &work).run_with_trace()?;
    let bin = format!("{work}/usr/bin/freminal");
    patch_binary_in_place(&bin)?;
    cmd!("dpkg-deb", "--root-owner-group", "-b", &work, &deb).run_with_trace()?;
    tracing::info!("deb: {deb} (interpreter patched)");
    Ok(())
}

/// Patch the interpreter of the binary inside a built `.AppImage` and repack.
///
/// `cargo-bundle`'s `AppImage` is a type-2 ELF runtime header followed by a
/// squashfs payload.  The runtime does not implement `--appimage-extract`, so
/// the payload is operated on directly: the squashfs offset is the end of the
/// runtime ELF (section-header table is last in this runtime, so the payload
/// begins at `e_shoff + e_shnum * e_shentsize`), the runtime header bytes are
/// split off verbatim, the payload is `unsquashfs`-ed, the binary patched, and
/// the tree re-`mksquashfs`-ed and re-prepended.  This mirrors the existing
/// `assets/ci/fix-linux-icon-metadata.sh` `AppImage` logic.
fn patch_appimage_interpreter(dir: &str) -> Result<()> {
    let appimage = single_artifact(dir, "AppImage")?;
    let appimage = appimage.to_string_lossy().into_owned();

    let bytes = fs::read(&appimage).wrap_err_with(|| format!("failed to read {appimage}"))?;
    color_eyre::eyre::ensure!(
        bytes.get(0..4) == Some(b"\x7fELF"),
        "AppImage does not start with an ELF runtime header"
    );
    // 64-bit ELF header fields: e_shoff @ 0x28 (u64), e_shentsize @ 0x3A (u16),
    // e_shnum @ 0x3C (u16).
    let e_shoff = u64::from_le_bytes(bytes[0x28..0x30].try_into()?);
    let e_shentsize = u16::from_le_bytes(bytes[0x3A..0x3C].try_into()?);
    let e_shnum = u16::from_le_bytes(bytes[0x3C..0x3E].try_into()?);
    let offset = e_shoff + u64::from(e_shentsize) * u64::from(e_shnum);
    let offset_usize = usize::try_from(offset).wrap_err("squashfs offset overflows usize")?;

    color_eyre::eyre::ensure!(
        bytes.get(offset_usize..offset_usize + 4) == Some(b"hsqs"),
        "no squashfs magic at computed offset {offset}"
    );

    let workdir = tempfile::tempdir().wrap_err("failed to create tempdir")?;
    let work = workdir.path();
    let runtime = work.join("runtime");
    fs::write(&runtime, &bytes[..offset_usize]).wrap_err("failed to write runtime header")?;

    let appdir = work.join("squashfs-root");
    cmd!(
        "unsquashfs",
        "-o",
        offset.to_string(),
        "-d",
        appdir.to_string_lossy().as_ref(),
        &appimage
    )
    .run_with_trace()?;

    let bin = appdir.join("usr/bin/freminal");
    patch_binary_in_place(bin.to_string_lossy().as_ref())?;

    let payload = work.join("payload.squashfs");
    cmd!(
        "mksquashfs",
        appdir.to_string_lossy().as_ref(),
        payload.to_string_lossy().as_ref(),
        "-root-owned",
        "-noappend",
        "-quiet"
    )
    .run_with_trace()?;

    // Concatenate runtime header + new payload back into the AppImage.
    let mut out = fs::read(&runtime)?;
    out.extend_from_slice(&fs::read(&payload)?);
    fs::write(&appimage, &out).wrap_err_with(|| format!("failed to rewrite {appimage}"))?;
    set_executable(&appimage)?;
    tracing::info!("appimage: {appimage} (interpreter patched)");
    Ok(())
}

/// Make a file executable (mode |= 0o111) on Unix; no-op elsewhere.
#[cfg(unix)]
fn set_executable(path: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)?.permissions();
    let mode = perms.mode();
    perms.set_mode(mode | 0o111);
    fs::set_permissions(path, perms).wrap_err_with(|| format!("failed to chmod {path}"))?;
    Ok(())
}

// The signature must match the `#[cfg(unix)]` variant above, whose chmod can
// fail, so the shared call site (`set_executable(&appimage)?`) compiles on
// every platform. Without the `Result` the call site would need its own cfg.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
const fn set_executable(_path: &str) -> Result<()> {
    Ok(())
}

/// Run a cargo subcommand with the default toolchain
fn run_cargo(args: Vec<&str>) -> Result<()> {
    cmd("cargo", args).run_with_trace()?;
    Ok(())
}

/// Run a cargo subcommand with the nightly toolchain
///
/// The nightly toolchain is requested by setting the `RUSTUP_TOOLCHAIN=nightly`
/// environment variable rather than a `+nightly` flag on the cargo invocation.
/// This is necessary because `cargo xtask` is itself a cargo subcommand: the
/// `CARGO` environment variable is set by the outer `cargo` process to the path
/// of the stable binary, which `duct::cmd("cargo", …)` inherits.  Passing
/// `+nightly` as an argument would be parsed by the *outer* cargo, not by the
/// inner invocation.  Removing `CARGO` and setting `RUSTUP_TOOLCHAIN` bypasses
/// this and lets rustup dispatch to the nightly binary directly.
///
/// ## Flag choices for `fix_clippy`
///
/// `--fix` — applies clippy's machine-applicable suggestions automatically.
/// `--allow-dirty` — required when the working tree has unstaged changes;
///   without it cargo refuses to modify files it cannot safely roll back.
/// `--allow-staged` — required when some changes are already staged;
///   prevents cargo from refusing to run when the index and worktree differ.
/// `-D warnings` — ensures that `fix_clippy` targets the same strictness
///   level as `lint_clippy`, so all auto-fixed suggestions are ones that
///   would have been errors under CI.
fn run_cargo_nightly(args: Vec<&str>) -> Result<()> {
    cmd("cargo", args)
        // CARGO env var is set because we're running in a cargo subcommand
        .env_remove("CARGO")
        .env("RUSTUP_TOOLCHAIN", "nightly")
        .run_with_trace()?;
    Ok(())
}

/// An extension trait for `duct::Expression` that logs the command being run
/// before running it.
trait ExpressionExt {
    /// Run the command and log the command being run
    fn run_with_trace(&self) -> io::Result<Output>;
}

impl ExpressionExt for duct::Expression {
    fn run_with_trace(&self) -> io::Result<Output> {
        let (traced, started) = record_cmdline(self, |cmdline| {
            tracing::info!("running command: {cmdline:?}");
        });
        traced.run().inspect_err(|_| {
            // The command that was run may have scrolled off the screen, so repeat it here
            if let Some(cmdline) = started.get() {
                tracing::error!("failed to run command: {cmdline:?}");
            }
        })
    }
}

/// `expression` with a hook that gives `log` the program and its arguments just
/// before it starts, and the cell that holds them from then on.
///
/// The expression's own `Debug` output is not used: it prints every variable
/// the command sets, and a cross-check command sets all of `PATH`. `duct` shows
/// the program and arguments only to a hook like this one.
fn record_cmdline(
    expression: &duct::Expression,
    log: impl Fn(&[OsString]) + Send + Sync + 'static,
) -> (duct::Expression, Arc<OnceLock<Vec<OsString>>>) {
    let started: Arc<OnceLock<Vec<OsString>>> = Arc::new(OnceLock::new());
    let cell = Arc::clone(&started);
    let traced = expression.before_spawn(move |command| {
        let cmdline = cell.get_or_init(|| {
            std::iter::once(command.get_program())
                .chain(command.get_args())
                .map(ToOwned::to_owned)
                .collect()
        });
        log(cmdline);
        Ok(())
    });
    (traced, started)
}

#[cfg(test)]
mod tests {
    use super::{
        gl_pixel_only_clippy_args, lib_only_clippy_args, record_cmdline, rpm_version,
        rustdoc_env_denying_warnings, rustdoc_flags_denying_warnings, Args, Command,
    };
    use crate::fuzz::{BodyPart, CrashPolicy, Sandbox};
    use clap::{CommandFactory, Parser};

    #[test]
    fn lib_only_clippy_args_without_a_target() {
        // Neither `--all-targets` nor `--all-features` may appear: either one
        // turns the `test-utils` features back on.
        assert_eq!(
            lib_only_clippy_args(None),
            [
                "clippy",
                "--workspace",
                "--exclude",
                "xtask",
                "--lib",
                "--bins",
                "--",
                "-D",
                "warnings"
            ]
        );
    }

    #[test]
    fn lib_only_clippy_args_with_a_target() {
        assert_eq!(
            lib_only_clippy_args(Some("x86_64-pc-windows-gnu")),
            [
                "clippy",
                "--workspace",
                "--exclude",
                "xtask",
                "--target",
                "x86_64-pc-windows-gnu",
                "--lib",
                "--bins",
                "--",
                "-D",
                "warnings"
            ]
        );
    }

    #[test]
    fn gl_pixel_only_clippy_args_without_a_target() {
        assert_eq!(
            gl_pixel_only_clippy_args(None),
            [
                "clippy",
                "-p",
                "freminal",
                "--features",
                "gl-pixel",
                "--all-targets",
                "--",
                "-D",
                "warnings"
            ]
        );
    }

    #[test]
    fn gl_pixel_only_clippy_args_with_a_target() {
        assert_eq!(
            gl_pixel_only_clippy_args(Some("x86_64-pc-windows-gnu")),
            [
                "clippy",
                "-p",
                "freminal",
                "--features",
                "gl-pixel",
                "--target",
                "x86_64-pc-windows-gnu",
                "--all-targets",
                "--",
                "-D",
                "warnings"
            ]
        );
    }

    #[test]
    fn a_traced_command_shows_its_arguments_but_not_its_environment() {
        let shown = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let log = std::sync::Arc::clone(&shown);
        // It does not exist, so this also covers a command that fails to start.
        let expression = duct::cmd!("no-such-program", "--flag", "two words")
            .env("PATH", "/a/long/path")
            .stdout_capture();
        let (traced, started) = record_cmdline(&expression, move |cmdline| {
            *log.lock().unwrap() = format!("{cmdline:?}");
        });
        assert!(traced.run().is_err());
        assert_eq!(
            *shown.lock().unwrap(),
            r#"["no-such-program", "--flag", "two words"]"#
        );
        assert_eq!(started.get().unwrap().len(), 3);
    }

    #[test]
    fn cli_definition_is_consistent() {
        // Catches duplicate subcommand aliases and malformed arg definitions.
        Args::command().debug_assert();
    }

    #[test]
    fn test_wayland_measures_coverage_only_when_asked() {
        let plain = Args::try_parse_from(["cargo xtask", "test-wayland"]).unwrap();
        assert!(matches!(
            plain.command,
            Command::TestWayland { coverage: false }
        ));
        let measured = Args::try_parse_from(["cargo xtask", "test-wayland", "--coverage"]).unwrap();
        assert!(matches!(
            measured.command,
            Command::TestWayland { coverage: true }
        ));
    }

    #[test]
    fn test_x11_measures_coverage_only_when_asked() {
        let plain = Args::try_parse_from(["cargo xtask", "test-x11"]).unwrap();
        assert!(matches!(
            plain.command,
            Command::TestX11 { coverage: false }
        ));
        let measured = Args::try_parse_from(["cargo xtask", "test-x11", "--coverage"]).unwrap();
        assert!(matches!(
            measured.command,
            Command::TestX11 { coverage: true }
        ));
    }

    #[test]
    fn fuzz_defaults_are_sandboxed_and_stop_on_crash() {
        let args = Args::try_parse_from(["cargo xtask", "fuzz", "osc99_parse"]).unwrap();
        let Command::Fuzz(run) = args.command else {
            panic!("expected the fuzz subcommand");
        };
        assert_eq!(run.target, "osc99_parse");
        assert_eq!(run.time, 300);
        assert_eq!(run.env.sandbox, Sandbox::Bwrap);
        assert_eq!(run.on_crash, CrashPolicy::Stop);
        assert_eq!(run.jobs, 1);
    }

    #[test]
    fn fuzz_triage_defaults_and_limits_parse() {
        let args = Args::try_parse_from(["cargo xtask", "fuzz-triage", "--names", "findings.txt"])
            .unwrap();
        let Command::FuzzTriage(run) = args.command else {
            panic!("expected the fuzz-triage subcommand");
        };
        assert_eq!(run.names, std::path::PathBuf::from("findings.txt"));
        assert_eq!(run.sandbox, Sandbox::Bwrap);
        assert_eq!(run.max_findings, 50);
        assert_eq!(run.time_budget, 300);

        let args = Args::try_parse_from([
            "cargo xtask",
            "ftr",
            "--names",
            "f",
            "--sandbox",
            "none",
            "--max-findings",
            "3",
            "--time-budget",
            "9",
            "--artifacts-root",
            "/a",
        ])
        .unwrap();
        let Command::FuzzTriage(run) = args.command else {
            panic!("expected the fuzz-triage subcommand");
        };
        assert_eq!(run.sandbox, Sandbox::None);
        assert_eq!(run.max_findings, 3);
        assert_eq!(run.time_budget, 9);
        assert_eq!(run.artifacts_root, std::path::PathBuf::from("/a"));

        assert_eq!(run.first, None);
        let args = Args::try_parse_from([
            "cargo xtask",
            "fuzz-triage",
            "--names",
            "f",
            "--first",
            "new.txt",
        ])
        .unwrap();
        let Command::FuzzTriage(run) = args.command else {
            panic!("expected the fuzz-triage subcommand");
        };
        assert_eq!(run.first, Some(std::path::PathBuf::from("new.txt")));

        assert!(Args::try_parse_from(["cargo xtask", "fuzz-triage"]).is_err());
        for zero in ["--max-findings", "--time-budget"] {
            assert!(
                Args::try_parse_from(["cargo xtask", "fuzz-triage", "--names", "f", zero, "0"])
                    .is_err(),
                "{zero}"
            );
        }
    }

    #[test]
    fn fuzz_issue_body_arguments_parse_and_the_body_needs_its_inputs() {
        let args = Args::try_parse_from([
            "cargo xtask",
            "fib",
            "--part",
            "body",
            "--names",
            "names.txt",
            "--new",
            "new.txt",
            "--findings-table",
            "findings.md",
            "--run-url",
            "https://example.invalid/run",
            "--detector",
            "det.txt",
            "--artifacts-root",
            "/a",
        ])
        .unwrap();
        let Command::FuzzIssueBody(run) = args.command else {
            panic!("expected the fuzz-issue-body subcommand");
        };
        assert_eq!(run.part, BodyPart::Body);
        assert_eq!(run.max_bytes, 60_000);
        assert_eq!(run.new, Some(std::path::PathBuf::from("new.txt")));
        assert_eq!(run.artifacts_root, std::path::PathBuf::from("/a"));

        // The details need only the names.
        let args = Args::try_parse_from([
            "cargo xtask",
            "fuzz-issue-body",
            "--part",
            "details",
            "--names",
            "n",
            "--max-bytes",
            "100",
        ])
        .unwrap();
        let Command::FuzzIssueBody(run) = args.command else {
            panic!("expected the fuzz-issue-body subcommand");
        };
        assert_eq!((run.part, run.max_bytes), (BodyPart::Details, 100));

        for missing in [
            vec!["--part", "body", "--names", "n", "--run-url", "u"],
            vec!["--part", "body", "--names", "n", "--new", "f"],
            vec!["--names", "n"],
            vec!["--part", "body", "--new", "f", "--run-url", "u"],
            vec!["--part", "details", "--names", "n", "--max-bytes", "0"],
        ] {
            let mut words = vec!["cargo xtask", "fuzz-issue-body"];
            words.extend(missing.iter().copied());
            assert!(Args::try_parse_from(&words).is_err(), "{missing:?}");
        }
    }

    #[test]
    fn fuzz_aliases_and_flags_parse() {
        let args = Args::try_parse_from([
            "cargo xtask",
            "fz",
            "ansi_parser",
            "--time",
            "10",
            "--sandbox",
            "none",
            "--on-crash",
            "keep-going",
            "--jobs",
            "4",
        ])
        .unwrap();
        let Command::Fuzz(run) = args.command else {
            panic!("expected the fuzz subcommand");
        };
        assert_eq!(run.env.sandbox, Sandbox::None);
        assert_eq!(run.on_crash, CrashPolicy::KeepGoing);
        assert_eq!(run.jobs, 4);
        for alias in ["fl", "fs", "fr"] {
            assert!(
                Args::try_parse_from(["cargo xtask", alias]).is_ok(),
                "{alias}"
            );
        }
        assert!(Args::try_parse_from(["cargo xtask", "fcm", "--all"]).is_ok());
        assert!(Args::try_parse_from(["cargo xtask", "fcm"]).is_err());
        assert!(Args::try_parse_from(["cargo xtask", "fcm", "t", "--all"]).is_err());
        assert!(Args::try_parse_from(["cargo xtask", "fuzz", "t", "--time", "0"]).is_err());
    }

    #[test]
    fn fuzz_corpus_parses_actions_alias_and_options() {
        use crate::fuzz::{CorpusAction, DEFAULT_REPO_URL};
        let args = Args::try_parse_from(["cargo xtask", "fuzz-corpus", "pull"]).unwrap();
        let Command::FuzzCorpus(run) = args.command else {
            panic!("expected the fuzz-corpus subcommand");
        };
        assert_eq!(run.action, CorpusAction::Pull);
        assert_eq!(run.repo_url, DEFAULT_REPO_URL);
        assert_eq!(run.env.sandbox, Sandbox::Bwrap);

        let args = Args::try_parse_from([
            "cargo xtask",
            "fcr",
            "push",
            "--repo-url",
            "git@github.com:o/r.git",
            "--corpus-root",
            "/data/corpus",
            "--sandbox",
            "none",
        ])
        .unwrap();
        let Command::FuzzCorpus(run) = args.command else {
            panic!("expected the fuzz-corpus subcommand");
        };
        assert_eq!(run.action, CorpusAction::Push);
        assert_eq!(run.repo_url, "git@github.com:o/r.git");
        assert_eq!(
            run.env.corpus_root,
            std::path::PathBuf::from("/data/corpus")
        );
        assert_eq!(run.env.sandbox, Sandbox::None);

        assert!(Args::try_parse_from(["cargo xtask", "fuzz-corpus"]).is_err());
        assert!(Args::try_parse_from(["cargo xtask", "fuzz-corpus", "sync"]).is_err());
    }

    #[test]
    fn rustdoc_flags_default_to_denying_warnings() {
        assert_eq!(rustdoc_flags_denying_warnings(None), "-D warnings");
        assert_eq!(rustdoc_flags_denying_warnings(Some("  ")), "-D warnings");
    }

    #[test]
    fn rustdoc_flags_preserve_existing_flags() {
        assert_eq!(
            rustdoc_flags_denying_warnings(Some("--cfg docsrs")),
            "--cfg docsrs -D warnings"
        );
    }

    #[test]
    fn rustdoc_env_uses_the_encoded_flags_when_set() {
        assert_eq!(
            rustdoc_env_denying_warnings(Some("--cfg\u{1f}docsrs"), Some("ignored")),
            (
                "CARGO_ENCODED_RUSTDOCFLAGS",
                "--cfg\u{1f}docsrs\u{1f}-D\u{1f}warnings".to_owned()
            )
        );
    }

    #[test]
    fn rustdoc_env_falls_back_to_rustdocflags() {
        assert_eq!(
            rustdoc_env_denying_warnings(None, Some("--cfg docsrs")),
            ("RUSTDOCFLAGS", "--cfg docsrs -D warnings".to_owned())
        );
        assert_eq!(
            rustdoc_env_denying_warnings(None, None),
            ("RUSTDOCFLAGS", "-D warnings".to_owned())
        );
    }

    #[test]
    fn rustdoc_env_fills_an_empty_encoded_value() {
        assert_eq!(
            rustdoc_env_denying_warnings(Some(""), Some("ignored")),
            ("CARGO_ENCODED_RUSTDOCFLAGS", "-D\u{1f}warnings".to_owned())
        );
    }

    #[test]
    fn release_version_is_unchanged() {
        // A plain release version contains no RPM-illegal characters.
        assert_eq!(rpm_version("0.9.0").unwrap(), "0.9.0");
        assert_eq!(rpm_version("1.2.3").unwrap(), "1.2.3");
    }

    #[test]
    fn pre_release_separator_becomes_tilde() {
        assert_eq!(rpm_version("0.9.0-beta.2").unwrap(), "0.9.0~beta.2");
        assert_eq!(rpm_version("0.9.0-rc.1").unwrap(), "0.9.0~rc.1");
        assert_eq!(rpm_version("1.0.0-alpha").unwrap(), "1.0.0~alpha");
    }

    #[test]
    fn nightly_pre_release_becomes_tilde() {
        // The exact case from the failing nightly run.
        assert_eq!(
            rpm_version("0.9.0-beta.2.nightly.20260609").unwrap(),
            "0.9.0~beta.2.nightly.20260609"
        );
        // Base version without a pre-release, nightly appended as a pre-release.
        assert_eq!(
            rpm_version("0.9.0-nightly.20260609").unwrap(),
            "0.9.0~nightly.20260609"
        );
    }

    #[test]
    fn build_metadata_plus_is_preserved() {
        // '+' is RPM-legal and must survive untouched.
        assert_eq!(
            rpm_version("0.9.0-beta.2+build.5").unwrap(),
            "0.9.0~beta.2+build.5"
        );
        assert_eq!(rpm_version("0.9.0+build.5").unwrap(), "0.9.0+build.5");
    }

    #[test]
    fn hyphen_inside_identifier_becomes_underscore() {
        // SemVer permits hyphens inside pre-release identifiers; only the
        // first (separator) hyphen becomes '~', the rest become '_'.
        assert_eq!(rpm_version("0.9.0-x-y").unwrap(), "0.9.0~x_y");
        assert_eq!(rpm_version("0.9.0-a-b-c").unwrap(), "0.9.0~a_b_c");
    }

    #[test]
    fn invalid_semver_is_rejected() {
        // Garbage that is not SemVer at all is rejected before translation,
        // so RPM-illegal characters like '&' can never reach the output.
        assert!(rpm_version("0.9.0-beta&2").is_err());
        assert!(rpm_version("not-a-version").is_err());
        assert!(rpm_version("1.0").is_err());
        assert!(rpm_version("").is_err());
    }
}
