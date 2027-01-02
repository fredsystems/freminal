// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The paint callbacks of the window's post-processing pass: one before the
//! panes draw and one after.
//!
//! The buffer the panes draw into is the size of the window, so that the
//! viewport and scissor egui sets for a pane mean the same there as on the
//! screen. The shader is composited over the terminal area only, which the
//! painter's clip rectangle holds it to: egui turns that into the scissor it
//! keeps enabled while a callback runs.

use std::sync::{Arc, Mutex, PoisonError};

use conv2::ConvUtil;
use egui_glow::CallbackFn;

use super::renderer::WindowPostRenderer;
use super::renderer::gl_facade::Gl;

/// Whether a user shader was running when the post pass was registered, so
/// that the caller keeps repainting for its `u_time`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShaderActivity {
    /// A user shader is running.
    Active,
    /// No user shader is running, though one may be about to.
    Inactive,
}

/// Whether a frame goes through the post-processing pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShaderPass {
    /// A user shader is running, or a change to it is waiting to be applied.
    Wanted,
    /// The panes draw straight to the window.
    Absent,
}

impl ShaderPass {
    /// What `post` calls for when a frame is registered. A paint callback may
    /// still activate or remove the shader before the panes draw.
    pub(super) const fn of(post: &WindowPostRenderer) -> Self {
        if post.is_active() || post.pending_shader.is_some() {
            Self::Wanted
        } else {
            Self::Absent
        }
    }
}

/// The window's size in physical pixels, as the GL calls take it.
fn window_size_px(info: &egui::PaintCallbackInfo) -> (i32, i32) {
    let [width, height] = info.screen_size_px;
    (
        width.value_as::<i32>().unwrap_or(0),
        height.value_as::<i32>().unwrap_or(0),
    )
}

/// Prepare the window's post-processing buffer, before any pane draws.
///
/// When a user GLSL shader is active (or about to become active), all panes
/// render into a shared window FBO. It is cleared once per frame here, before
/// any pane draws into it, so stale content from the previous frame does not
/// bleed through.
///
/// The callback is registered when `pending_shader` is set too, so that the
/// very first frame after a shader is enabled already has the FBO ready for
/// pane callbacks. A pending shader *clear* is applied here, before the panes
/// draw: the FBO is gone by the time they run, so they render to egui's
/// framebuffer on that frame instead of into an FBO that nothing would
/// composite.
pub(super) fn before_panes(
    painter: &egui::Painter,
    terminal_area: egui::Rect,
    post: &Arc<Mutex<WindowPostRenderer>>,
) {
    let pass = ShaderPass::of(&post.lock().unwrap_or_else(PoisonError::into_inner));

    if pass == ShaderPass::Wanted {
        let wpr_for_clear = Arc::clone(post);
        painter.add(egui::PaintCallback {
            rect: terminal_area,
            callback: Arc::new(CallbackFn::new(move |info, painter| {
                let gl = &Gl::real(painter.gl());
                let (width, height) = window_size_px(&info);
                let mut wpr = wpr_for_clear.lock().unwrap_or_else(PoisonError::into_inner);
                wpr.prepare_for_pane_draws(gl, width, height, painter.intermediate_fbo());
            })),
        });
    }
}

/// Composite the panes through the user shader, after they have drawn.
///
/// The window FBO holds the terminal content of all panes, which is drawn
/// through the user shader back to egui's framebuffer.
///
/// A pending shader clear should never be seen here: the callback of
/// [`before_panes`] consumes it before the panes draw, and nothing queues one
/// between that callback and this one. If one does arrive, `post_pass` still
/// applies it, but the panes have already drawn into the FBO it destroys, so
/// that frame's grid would be lost.
///
/// Call this before anything that must stay on top of the shader output, such
/// as the pane borders.
pub(super) fn after_panes(
    painter: &egui::Painter,
    terminal_area: egui::Rect,
    post: &Arc<Mutex<WindowPostRenderer>>,
    frame_dt: f32,
) -> ShaderActivity {
    let wpr_check = post.lock().unwrap_or_else(PoisonError::into_inner);
    let shader_active = wpr_check.is_active();
    let pass = ShaderPass::of(&wpr_check);
    drop(wpr_check);

    if pass == ShaderPass::Wanted {
        let wpr_for_post = Arc::clone(post);
        // The quad the shader draws covers the window; only the terminal area
        // may change, whatever the shader outputs.
        painter
            .with_clip_rect(painter.clip_rect().intersect(terminal_area))
            .add(egui::PaintCallback {
                rect: terminal_area,
                callback: Arc::new(CallbackFn::new(move |info, painter| {
                    let gl = &Gl::real(painter.gl());
                    let (width, height) = window_size_px(&info);
                    let mut wpr = wpr_for_post.lock().unwrap_or_else(PoisonError::into_inner);
                    wpr.post_pass(gl, width, height, frame_dt, painter.intermediate_fbo());
                })),
            });
    }

    if shader_active {
        ShaderActivity::Active
    } else {
        ShaderActivity::Inactive
    }
}

#[cfg(all(test, target_os = "linux", feature = "gl-pixel"))]
mod pixel_harness_tests;
