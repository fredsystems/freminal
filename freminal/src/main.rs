// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Binary entry point and PTY threading model for the Freminal terminal emulator.
//!
//! # Threading model
//!
//! ```text
//! OS PTY fd
//!   └─ reader thread: reads chunks, sends PtyRead over channel
//!
//! PTY Processing Thread (owns TerminalEmulator exclusively)
//!   ├─ Receives PtyRead from OS PTY reader thread
//!   ├─ Receives InputEvent from GUI (keyboard, resize, focus)
//!   ├─ After each batch: publishes Arc<TerminalSnapshot> via ArcSwap
//!   └─ Sends WindowCommand to GUI for Report*/Viewport handling
//!
//! GUI Thread (update() — pure render, no mutation)
//!   ├─ Loads TerminalSnapshot from ArcSwap (atomic, lock-free)
//!   ├─ Sends InputEvent through crossbeam channel
//!   ├─ Sends InputEvent::Reply (GuiReply) for Report* responses
//!   └─ Owns ViewState (scroll offset, mouse, focus — never shared)
//! ```

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[macro_use]
extern crate tracing;

use std::sync::{Arc, Mutex, OnceLock};

use tracing::Level;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::{
    EnvFilter, Layer,
    filter::Directive,
    fmt::{self, layer},
    layer::SubscriberExt,
    util::SubscriberInitExt,
};

// The GUI and shell-integration modules live in the `freminal` library crate
// (`lib.rs`). Declaring them again here with `mod` would compile the whole GUI
// module tree a second time into the binary and run its unit tests twice.
use anyhow::Result;
use freminal::{fd_passing_probe, gui, shell_integration};
use freminal_common::{
    args::Args,
    config,
    config::{ConfigFiles, load_config_layers},
};
use freminal_terminal_emulator::recording::{
    FinishOutcome, RecordingMetadata, RecordingSwap, TopologySnapshot, chain_flush_on_panic,
    empty_recording_swap, finish_recordings, start_recording,
};

/// Longest wait at exit for recordings to write their index and footer.
///
/// Bounded so a writer that is stuck (a full disk, a slow network mount) cannot
/// keep the application from quitting.
const RECORDING_EXIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Longest wait inside the panic hook for recordings to write their open block.
///
/// Short, because the process is already failing and the hook runs on the
/// panicking thread.
const RECORDING_PANIC_FLUSH_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);

/// Run the PTY-backed terminal path.
///
/// Starts the GUI event loop.  The initial terminal tab's PTY is spawned
/// lazily in `on_window_created` so that spawn failures can surface as a
/// user-visible toast and so that a startup layout or session restore can
/// replace the tabs without leaving an orphaned PTY behind.
fn normal_run(
    args: Args,
    cfg: freminal_common::config::Config,
    config_files: ConfigFiles,
    layout_library_dir: Option<std::path::PathBuf>,
) -> Result<()> {
    // Shared recording swap. Populated below if --recording-path was given;
    // the GUI can also mutate it at runtime via the ToggleRecording action.
    let recording_swap: RecordingSwap = empty_recording_swap();

    // Start recording if --recording-path was specified.
    if let Some(ref path) = args.recording_path {
        let metadata = RecordingMetadata {
            freminal_version: env!("CARGO_PKG_VERSION").to_string(),
            created_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            term: gui::recording::recording_term(&cfg.shell).to_string(),
            initial_topology: TopologySnapshot { windows: vec![] },
            scrollback_limit: cfg.scrollback.limit.try_into().unwrap_or(u32::MAX),
        };
        match start_recording(path, metadata, 4096) {
            // The writer registers itself for `finish_recordings`, so the
            // join handle is not needed; dropping it detaches the thread.
            Ok((handle, _writer_join)) => {
                info!("Recording to {}", path.display());
                recording_swap.store(Some(std::sync::Arc::new(handle)));
            }
            Err(e) => {
                error!("Failed to start recording: {e}");
            }
        }
    }

    // Shared egui context handle so the PTY consumer thread can request
    // repaints after publishing new snapshots.
    let repaint_handle: Arc<
        OnceLock<(
            freminal_windowing::RepaintProxy,
            freminal_windowing::WindowId,
        )>,
    > = Arc::new(OnceLock::new());

    let window_post = Arc::new(Mutex::new(gui::renderer::WindowPostRenderer::new()));
    // A pane retired after `update()` returned must still get a draining frame.
    window_post
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .wake_window_on_retire(Arc::clone(&repaint_handle));

    let exit_swap = Arc::clone(&recording_swap);
    let result = gui::run(
        cfg,
        args,
        config_files,
        layout_library_dir,
        repaint_handle,
        window_post,
        recording_swap,
    );

    // Detached PTY threads keep clones of the swap, so a writer only sees its
    // channel close once the handle is removed from it; `finish_recordings` does
    // that and waits for the footers, which the process exit would otherwise cut off.
    match finish_recordings(&exit_swap, RECORDING_EXIT_TIMEOUT) {
        FinishOutcome::AllFinished => {}
        FinishOutcome::TimedOut => {
            warn!("A recording did not finish before exit; it may lack its index and footer");
        }
        FinishOutcome::WriterFailed => {
            warn!("A recording could not be written completely; the file may be damaged");
        }
    }

    result
}

// Inherently large: application entry point that wires all subsystems (PTY reader, PTY
// consumer thread, GUI). Each section is necessary; splitting would produce artificial helpers.
#[allow(clippy::too_many_lines)]
fn main() {
    // use env for filtering
    // example
    // RUST_LOG=none,freminal=debug cargo run

    let args = Args::parse_args();

    // Collect warnings that occur before the tracing subscriber is
    // initialised.  They are replayed as `warn!()` once logging is ready.
    // On Windows (with windows_subsystem = "windows") there is no console
    // attached, so eprintln!() output would be silently lost.
    let mut early_warnings: Vec<String> = Vec::new();

    // ── 1. Load config and apply CLI overrides ──────────────────────────
    // The files found now are the ones a later Reload Config reads again.
    let config_files = ConfigFiles::discover(args.config.clone());
    let mut cfg = match load_config_layers(&config_files.layers) {
        Ok((cfg, config_warnings)) => {
            // Config loads before the tracing subscriber is ready, so buffer
            // any deprecation warnings for replay once logging is up.
            early_warnings.extend(config_warnings);
            cfg
        }
        Err(err) => {
            eprintln!("Error: failed to load config: {err:#}");
            std::process::exit(1);
        }
    };

    cfg.apply_cli_overrides(
        args.shell.as_deref(),
        args.write_logs_to_file,
        args.hide_menu_bar,
    );

    // Print deprecation notice if --write-logs-to-file was used.
    if args.write_logs_to_file.is_some() {
        early_warnings.push(
            "--write-logs-to-file is deprecated and ignored. \
             File logging is now managed automatically. Freminal will \
             attempt to write logs to the platform log directory; if no \
             suitable log directory is available or log files cannot be \
             created, logs will only be written to the console."
                .to_string(),
        );
    }

    // ── 2. Set up logging ───────────────────────────────────────────────
    //
    // Two layers:
    //   - Stdout layer: INFO by default (or RUST_LOG override)
    //   - File layer:   config-specified level (default DEBUG), always on
    //
    // Both layers share framework silencers (winit, wgpu, egui = off)
    // unless --show-all-debug is set.

    // Stdout filter: INFO default, RUST_LOG override, framework silencers.
    let stdout_filter = if args.show_all_debug {
        EnvFilter::builder()
            .with_default_directive(Level::INFO.into())
            .from_env_lossy()
    } else {
        let mut filter = EnvFilter::builder()
            .with_default_directive(Level::INFO.into())
            .from_env_lossy();
        for spec in &["winit=warn", "wgpu=warn", "egui=warn", "zbus=warn"] {
            match spec.parse::<Directive>() {
                Ok(d) => filter = filter.add_directive(d),
                Err(e) => {
                    eprintln!("Failed to parse directive {spec}: {e}");
                    std::process::exit(1);
                }
            }
        }
        filter
    };

    // File filter: config level (default INFO), framework silencers.
    let file_log_level = cfg.file_log_level();
    let file_default_directive: Directive = file_log_level.parse().unwrap_or_else(|_| {
        early_warnings.push(format!(
            "invalid log level \"{file_log_level}\" in config; falling back to info"
        ));
        Level::INFO.into()
    });

    let file_filter = if args.show_all_debug {
        EnvFilter::builder()
            .with_default_directive(file_default_directive)
            .from_env_lossy()
    } else {
        let mut filter = EnvFilter::builder()
            .with_default_directive(file_default_directive)
            .from_env_lossy();
        for spec in &["winit=off", "wgpu=off", "egui=off", "zbus=warn"] {
            match spec.parse::<Directive>() {
                Ok(d) => filter = filter.add_directive(d),
                Err(e) => {
                    eprintln!("Failed to parse directive {spec}: {e}");
                    std::process::exit(1);
                }
            }
        }
        filter
    };

    let std_out_layer = layer()
        .with_line_number(true)
        .with_span_events(fmt::format::FmtSpan::ACTIVE)
        .compact()
        .with_filter(stdout_filter);

    // Always-on file appender targeting the platform log directory.
    let log_dir_path = config::log_dir();
    let file_layer = log_dir_path.as_ref().and_then(|dir| {
        match RollingFileAppender::builder()
            .rotation(Rotation::DAILY)
            .max_log_files(7)
            .filename_prefix("freminal")
            .filename_suffix("log")
            .build(dir)
        {
            Ok(appender) => Some(
                layer()
                    .with_ansi(false)
                    .with_writer(appender)
                    .with_filter(file_filter),
            ),
            Err(e) => {
                early_warnings.push(format!("Failed to create file appender: {e}"));
                None
            }
        }
    });

    // `Option<Layer>` implements `Layer` (None = no-op), so both branches
    // produce the same subscriber type.
    tracing_subscriber::registry()
        .with(file_layer)
        .with(std_out_layer)
        .init();

    // Replay any warnings that were collected before tracing was ready.
    for msg in &early_warnings {
        warn!("{msg}");
    }

    // A panic on any thread writes out the open block of every recording, so the
    // last second or so is not lost with the process.
    std::panic::set_hook(chain_flush_on_panic(
        std::panic::take_hook(),
        RECORDING_PANIC_FLUSH_TIMEOUT,
    ));

    info!("Starting freminal");
    if let Some(ref dir) = log_dir_path {
        info!("Log directory: {}", dir.display());
    }
    debug!("Loaded config: {:#?}", cfg);

    // ── 2.5. Sync shell-integration scripts to disk on every launch ─────
    // The scripts are loaded automatically by Freminal-spawned shells via
    // shell-specific injection (see freminal-terminal-emulator/src/io/pty.rs).
    // We sync on every launch so the on-disk copies always match the
    // bundled versions — user edits are intentionally not preserved.
    // Files whose bytes already match are skipped (no mtime bump).
    //
    // Non-fatal: failures are logged via `warn!` but do not abort startup.
    // Gated on `set_term_program` since that flag controls the whole
    // shell-integration feature (TERM_PROGRAM announcement + script
    // injection are coupled).
    if cfg.shell_integration.set_term_program
        && let Some(dir) = config::shell_integration_dir()
    {
        match dir {
            config::ShellIntegrationDir::UserWritable(ref path) => {
                let result = shell_integration::sync_to_disk(path);
                if result.has_errors() {
                    for (name, err) in &result.errors {
                        warn!(
                            "Shell integration: failed to sync '{}' into {}: {}",
                            name,
                            path.display(),
                            err
                        );
                    }
                } else if !result.written.is_empty() {
                    info!(
                        "Shell integration: synced {} script(s) to {}",
                        result.written.len(),
                        path.display()
                    );
                }
                // skipped files (already up to date) are not logged — that
                // is the normal case on subsequent launches.
            }
            config::ShellIntegrationDir::PackagingProvided(ref path) => {
                // Packager owns this directory; we never write to it.  The
                // bundled scripts are whatever the package shipped, and
                // keeping them in sync with the freminal binary is the
                // packager's responsibility.
                info!(
                    "Shell integration: using packager-provided scripts at {} \
                     (no on-disk sync performed)",
                    path.display()
                );
            }
        }
    }

    // Warn if both a command-line command and --shell are specified.  The
    // command runs in the first pane (which never starts a shell); --shell
    // applies to the panes opened later.  `--layout` positionals are not a
    // command, so they do not warn.
    let mut args = args;
    if args.startup_command().is_some() && args.shell.is_some() {
        warn!(
            "Both --shell and a command were specified; the command runs in the \
             first pane and --shell applies to the panes opened later"
        );
    }

    // Propagate the merged shell path back into args so that
    // TerminalEmulator::new (which reads args.shell) gets the effective
    // value from the CLI > TOML > default precedence chain.
    if args.shell.is_none() {
        args.shell = cfg.shell_path().map(String::from);
    }

    // ── 3. Spawn PTY and start GUI ──────────────────────────────────

    // Resolved once here, like the config files, and handed to the GUI so
    // nothing below main reaches for the user's real layouts directory.
    let layout_library_dir = freminal_common::config::layout_library_dir();
    let res = normal_run(args, cfg, config_files, layout_library_dir);

    if let Err(e) = res {
        // The probe runs only when the windowing event loop itself failed:
        // winit reports a failed Wayland send only as a bare exit code, so
        // the cause has to be probed. Every other error is logged as before.
        //
        // `EventLoopCreation` is broader than its name: it also carries a
        // run-time exit ("event loop exited with error"), which is the form a
        // failed Wayland send takes. Probing for any such error is harmless:
        // the probe uses a private socketpair, and the message differs from
        // the plain one only when the kernel answers `ETOOMANYREFS`.
        let message = if matches!(
            e.downcast_ref::<freminal_windowing::Error>(),
            Some(freminal_windowing::Error::EventLoopCreation(_))
        ) {
            fd_passing_probe::diagnose_run_failure(&e.to_string())
        } else {
            format!("Failed to run terminal emulator: {e}")
        };
        error!("{message}");
    }

    info!("Shutting down freminal");
}
