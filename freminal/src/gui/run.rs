// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Result;
use egui;
use freminal_common::args::Args;
use freminal_common::config::Config;
use freminal_windowing::{RepaintProxy, WindowId};
use renderer::WindowPostRenderer;

use super::app_icon::FREMINAL_ICON_PNG;
use super::settings_dispatch::option_as_alt_for;
use super::title_stack::DEFAULT_WINDOW_LABEL;
use super::{FreminalGui, renderer};

/// Launch the Freminal GUI application.
///
/// # Errors
///
/// Returns an error if the window icon cannot be loaded from the embedded PNG
/// bytes, or if the windowing event loop fails to start.
pub fn run(
    config: Config,
    args: Args,
    config_files: freminal_common::config::ConfigFiles,
    layout_library_dir: Option<std::path::PathBuf>,
    repaint_handle: Arc<OnceLock<(RepaintProxy, WindowId)>>,
    window_post: Arc<Mutex<WindowPostRenderer>>,
    recording_swap: freminal_terminal_emulator::recording::RecordingSwap,
) -> Result<()> {
    let image = image::load_from_memory(FREMINAL_ICON_PNG)
        .map_err(|e| anyhow::anyhow!("Failed to load window icon: {e}"))?;
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let icon = egui::IconData {
        rgba: rgba.into_raw(),
        width,
        height,
    };

    // Seed the initial window's geometry from window_state.toml if
    // available.  Setting this at creation time (rather than via a later
    // viewport command) is essential on Wayland: xdg-shell ignores
    // resize requests that arrive after the initial surface configure in
    // many compositors.
    let (initial_size, initial_position) = freminal_common::window_state::window_state_path()
        .as_deref()
        .map(freminal_common::window_state::WindowState::load_or_default)
        .and_then(|state| state.main_windows.into_iter().next())
        .map_or((None, None), |geom| {
            (
                geom.size.map(<[u32; 2]>::into),
                geom.position.map(<[i32; 2]>::into),
            )
        });

    let window_config = freminal_windowing::WindowConfig {
        title: DEFAULT_WINDOW_LABEL.to_owned(),
        inner_size: initial_size,
        position: initial_position,
        monitor: None,
        transparent: true,
        icon: Some(icon.clone()),
        app_id: Some(args.window_app_id().to_owned()),
        option_as_alt: option_as_alt_for(config.keyboard.macos_option_as_alt),
    };

    let mut app = FreminalGui::new(
        config,
        args,
        repaint_handle,
        config_files,
        layout_library_dir,
        window_post,
        recording_swap,
    );
    app.icon = Some(icon);

    freminal_windowing::run(window_config, app).map_err(anyhow::Error::from)
}
