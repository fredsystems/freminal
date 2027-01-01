// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The one owner of "this window needs another frame".
//!
//! A frame draws the menu bar, tab bar, terminal panes and overlays in that
//! order, and several of the steps that follow the drawing change displayed
//! state: a deferred key action dispatched at the end of the frame, a pane
//! focus switch, a closed pane, a shader handed to the paint callback. None of
//! them can be shown by the frame that made the change, because the region
//! that shows it has already been drawn. Without an explicit request the new
//! state appears only if egui happens to schedule a follow-up frame, which it
//! does for an input frame and for nothing else.
//!
//! [`FollowUpFrame`] records that a frame changed state after the region
//! showing it was drawn, so the next frame must run. It is owned by
//! [`PerWindowState`](super::window::PerWindowState), set by every such step
//! during `update()`, and turned into exactly one
//! [`WindowHandle::request_repaint`](freminal_windowing::WindowHandle::request_repaint)
//! when `update()` ends ([`FreminalGui::flush_follow_up_frame`]).
//!
//! The invariant: a step requests a follow-up only when it changed something,
//! so an idle frame, one that dispatched no action and drained nothing, never
//! requests one and the idle frame count does not rise.

use crate::gui::consent::ConsentQueue;
use freminal_windowing::{WindowHandle, WindowId};

use super::panes::PaneLife;
use super::renderer::WindowPostRenderer;

/// Where a repaint request for a window ends up.
///
/// The final delivery step of every "this window needs another frame" decision
/// goes through this trait, so a test can record the requests a frame makes
/// instead of needing a running event loop. Production uses the
/// [`WindowHandle`] of the frame being run.
pub(super) trait RepaintSink {
    /// Ask for an immediate repaint of `window_id`.
    fn request_repaint(&self, window_id: WindowId);
}

impl RepaintSink for WindowHandle<'_> {
    fn request_repaint(&self, window_id: WindowId) {
        // Inherent method of the same name: this delegates, it does not recurse.
        Self::request_repaint(self, window_id);
    }
}

/// Whether this window's current frame changed state after drawing it, so the
/// next frame must run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum FollowUpFrame {
    /// Nothing changed after drawing; no frame is owed.
    #[default]
    NotNeeded,
    /// State changed after the region showing it was drawn; the next frame
    /// must run.
    Needed,
}

impl FollowUpFrame {
    /// Record that the next frame must run.
    pub(super) const fn request(&mut self) {
        *self = Self::Needed;
    }

    /// Consume the request, returning what it was and leaving
    /// [`Self::NotNeeded`] behind so a request is never delivered twice.
    pub(super) const fn take(&mut self) -> Self {
        std::mem::replace(self, Self::NotNeeded)
    }

    /// Request a follow-up when a held pane was asked to close this frame.
    ///
    /// A key, paste, file drop or recalled command meant for a held pane's
    /// ended program marks the pane [`PaneLife::CloseRequested`]; the close
    /// itself is performed by the next frame's dead-pane poll, so that frame
    /// must run rather than wait for whatever else might schedule one.
    ///
    /// A pane that waits for the answer to a question in `consent` about
    /// closing the window needs none: the answer brings its own frame, and
    /// requesting one from every frame until then would never stop.
    pub(super) fn request_for_held_close(&mut self, life: PaneLife, consent: &ConsentQueue) {
        if life == PaneLife::CloseRequested && !consent.has_window_close() {
            self.request();
        }
    }

    /// Request a follow-up when this frame hands a pending shader to the
    /// paint callback that will consume it.
    ///
    /// The callback runs after `update()` returns and reports a compile or
    /// init failure by storing it for the next frame to drain, so that frame
    /// has to run. A renderer whose init failed is latched and never
    /// consumes `pending_shader`: requesting for it would run a frame per
    /// frame forever, so it is excluded.
    pub(super) const fn request_for_shader_hand_off(&mut self, post: &WindowPostRenderer) {
        let will_consume = post.initialized() || post.should_attempt_init();
        if post.pending_shader.is_some() && will_consume {
            self.request();
        }
    }
}

impl super::FreminalGui {
    /// Deliver `window_id`'s [`FollowUpFrame`] as one repaint request on its
    /// event loop, if one is owed. Called once at the end of `update()`, after
    /// every step that can raise it (including the layout application that
    /// runs after the window's state is reinserted).
    pub(super) fn flush_follow_up_frame(&mut self, window_id: WindowId, sink: &impl RepaintSink) {
        let Some(win) = self.windows.get_mut(&window_id) else {
            return;
        };
        if win.follow_up.take() == FollowUpFrame::Needed {
            sink.request_repaint(window_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::close_guard::CloseScope;
    use crate::gui::consent::ClosePrompt;
    use crate::gui::test_support::{RecordingSink, gui_with_windows};
    use freminal_common::config::Config;

    /// A held pane marked to close owes the frame that closes it; a pane
    /// that is running, or held with no close asked for, owes none.
    #[test]
    fn only_a_pending_held_close_owes_a_frame() {
        for (life, owed) in [
            (PaneLife::Running, FollowUpFrame::NotNeeded),
            (PaneLife::Held, FollowUpFrame::NotNeeded),
            (PaneLife::CloseRequested, FollowUpFrame::Needed),
        ] {
            let mut follow_up = FollowUpFrame::default();
            follow_up.request_for_held_close(life, &ConsentQueue::default());
            assert_eq!(follow_up, owed, "{life:?}");
        }
    }

    /// Every frame sees the pane that waits for the answer, so a request from
    /// each would redraw the window without end.
    #[test]
    fn a_pane_waiting_for_the_answer_to_a_window_close_owes_no_frame() {
        let mut consent = ConsentQueue::default();
        consent.open_close(ClosePrompt {
            scope: CloseScope::WindowUnsavedSettings,
            running: Vec::new(),
        });
        let mut follow_up = FollowUpFrame::default();

        follow_up.request_for_held_close(PaneLife::CloseRequested, &consent);

        assert_eq!(follow_up, FollowUpFrame::NotNeeded);
    }

    #[test]
    fn a_new_request_owes_no_frame() {
        assert_eq!(FollowUpFrame::default(), FollowUpFrame::NotNeeded);
    }

    #[test]
    fn requesting_owes_a_frame_and_taking_clears_it() {
        let mut follow_up = FollowUpFrame::default();
        follow_up.request();
        assert_eq!(follow_up.take(), FollowUpFrame::Needed);
        assert_eq!(
            follow_up,
            FollowUpFrame::NotNeeded,
            "a taken request is not delivered twice"
        );
        assert_eq!(follow_up.take(), FollowUpFrame::NotNeeded);
    }

    #[test]
    fn requesting_twice_is_still_one_request() {
        let mut follow_up = FollowUpFrame::default();
        follow_up.request();
        follow_up.request();
        assert_eq!(follow_up.take(), FollowUpFrame::Needed);
        assert_eq!(follow_up.take(), FollowUpFrame::NotNeeded);
    }

    #[test]
    fn a_pending_shader_for_an_uninitialised_renderer_requests_a_frame() {
        let mut post = WindowPostRenderer::new();
        post.pending_shader = Some(Some("void main() {}".to_owned()));
        let mut follow_up = FollowUpFrame::default();

        follow_up.request_for_shader_hand_off(&post);

        assert_eq!(
            follow_up,
            FollowUpFrame::Needed,
            "the callback may store a compile error the next frame must drain"
        );
    }

    #[test]
    fn a_pending_shader_clear_requests_a_frame_too() {
        let mut post = WindowPostRenderer::new();
        post.pending_shader = Some(None);
        let mut follow_up = FollowUpFrame::default();

        follow_up.request_for_shader_hand_off(&post);

        assert_eq!(follow_up, FollowUpFrame::Needed);
    }

    #[test]
    fn no_pending_shader_requests_nothing() {
        let post = WindowPostRenderer::new();
        let mut follow_up = FollowUpFrame::default();

        follow_up.request_for_shader_hand_off(&post);

        assert_eq!(follow_up, FollowUpFrame::NotNeeded);
    }

    #[test]
    fn a_raised_follow_up_produces_exactly_one_request_for_its_window() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1, 1]);
        let (first, second) = (WindowId::for_test(1), WindowId::for_test(2));
        let sink = RecordingSink::default();

        // The step that changed state after drawing raises it more than once.
        if let Some(win) = gui.windows.get_mut(&first) {
            win.follow_up.request();
            win.follow_up.request();
        }
        gui.flush_follow_up_frame(first, &sink);

        assert_eq!(
            sink.requests(),
            [first],
            "one request, for the window that owes the frame and no other"
        );

        // The request was consumed: flushing again delivers nothing.
        gui.flush_follow_up_frame(first, &sink);
        gui.flush_follow_up_frame(second, &sink);
        assert_eq!(sink.requests(), [first]);
    }

    #[test]
    fn an_idle_frame_requests_no_follow_up() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let sink = RecordingSink::default();

        gui.flush_follow_up_frame(WindowId::for_test(1), &sink);

        assert_eq!(sink.requests(), []);
    }

    #[test]
    fn flushing_a_window_that_is_gone_requests_nothing() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let sink = RecordingSink::default();

        gui.flush_follow_up_frame(WindowId::for_test(9), &sink);

        assert_eq!(sink.requests(), []);
    }
}
