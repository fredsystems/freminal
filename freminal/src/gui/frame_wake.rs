// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Waking a window from another thread: a worker that has left something for
//! the GUI asks the window that will show it for a frame.

use std::sync::{Arc, OnceLock};

use freminal_windowing::{RepaintProxy, WindowId};

/// Asking a window for a frame, from any thread.
pub trait FrameRequest: Send + Sync + 'static {
    /// Ask for a frame of `window`.
    fn request_frame(&self, window: WindowId);
}

impl FrameRequest for RepaintProxy {
    fn request_frame(&self, window: WindowId) {
        self.request_repaint(window);
    }
}

/// A wake that asks the window `handle` names for a frame. A window that has
/// not had its first frame has no handle yet, and needs no wake.
pub fn frame_wake<F: FrameRequest>(
    handle: Arc<OnceLock<(F, WindowId)>>,
) -> impl FnOnce() + Send + 'static {
    move || {
        if let Some((frames, window)) = handle.get() {
            frames.request_frame(*window);
        }
    }
}
