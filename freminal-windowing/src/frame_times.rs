// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Per-frame GUI-thread phase timings (feature `frame-profiling`).
//!
//! `EguiState::run_frame` already times the windowing-owned phases of a frame. The phases that
//! happen inside the application's `update` and its terminal paint callback
//! (acquiring the snapshot, shaping, building vertex instances, the callback's
//! own CPU) are invisible to it, so the application records them into a
//! thread-local sink here and `run_frame` drains the sink into the frame's
//! one `tracing::debug!` line under the target [`LOG_TARGET`].
//!
//! A thread-local sink rather than an `App` hook or a field on
//! `FrameSignals`: the recording sites are deep inside widget code that has no
//! handle to window state, `update` and the paint callback both run on the
//! GUI thread inside `run_frame`, and reset-on-drain gives the invariant that
//! matters -- a phase total never outlives the frame it was recorded in.
//! The sink is drained (and discarded) at the start of every frame so time
//! recorded outside a frame cannot leak into the next one.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crate::frame_paint::FramePresentation;

/// The `tracing` target of the per-frame line.
pub const LOG_TARGET: &str = "freminal::frame_times";

/// An application-side phase of a frame, recorded through [`record`] or
/// timed with [`time`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppPhase {
    /// Acquiring the panes' snapshots in `update`.
    SnapshotLoad,
    /// Shaping the visible lines.
    Shaping,
    /// Building the background, foreground and decoration instance data.
    VertexBuild,
    /// The terminal paint callback's CPU time. This runs inside the windowing
    /// layer's `paint` phase, so it is a sub-phase of it, not an addition.
    PaintCallback,
}

impl AppPhase {
    /// Index of the phase in the sink's array.
    const fn index(self) -> usize {
        match self {
            Self::SnapshotLoad => 0,
            Self::Shaping => 1,
            Self::VertexBuild => 2,
            Self::PaintCallback => 3,
        }
    }
}

/// The application-side phase totals of one frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AppPhaseTimes {
    /// Total of [`AppPhase::SnapshotLoad`] recordings.
    pub snapshot_load: Duration,
    /// Total of [`AppPhase::Shaping`] recordings.
    pub shaping: Duration,
    /// Total of [`AppPhase::VertexBuild`] recordings.
    pub vertex_build: Duration,
    /// Total of [`AppPhase::PaintCallback`] recordings.
    pub paint_callback: Duration,
}

thread_local! {
    /// This thread's running phase totals, indexed by [`AppPhase::index`].
    static SINK: Cell<[Duration; 4]> = const { Cell::new([Duration::ZERO; 4]) };
}

/// Add `elapsed` to this thread's total for `phase`.
pub fn record(phase: AppPhase, elapsed: Duration) {
    SINK.with(|sink| {
        let mut totals = sink.get();
        let slot = &mut totals[phase.index()];
        *slot = slot.saturating_add(elapsed);
        sink.set(totals);
    });
}

/// Return this thread's phase totals and reset them to zero.
#[must_use]
pub fn drain() -> AppPhaseTimes {
    let totals = SINK.with(|sink| sink.replace([Duration::ZERO; 4]));
    AppPhaseTimes {
        snapshot_load: totals[AppPhase::SnapshotLoad.index()],
        shaping: totals[AppPhase::Shaping.index()],
        vertex_build: totals[AppPhase::VertexBuild.index()],
        paint_callback: totals[AppPhase::PaintCallback.index()],
    }
}

/// Times a scope: records the time since [`time`] was called into the sink
/// when dropped.
#[derive(Debug)]
#[must_use = "the phase is recorded when the timer is dropped"]
pub struct PhaseTimer {
    /// The phase the elapsed time is recorded under.
    phase: AppPhase,
    /// When the scope began.
    start: Instant,
}

/// Start timing `phase`; the elapsed time is recorded when the returned
/// timer is dropped.
pub fn time(phase: AppPhase) -> PhaseTimer {
    PhaseTimer {
        phase,
        start: Instant::now(),
    }
}

impl Drop for PhaseTimer {
    fn drop(&mut self) {
        record(self.phase, self.start.elapsed());
    }
}

/// What a frame presented, as a plain value for the log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PresentKind {
    /// Nothing changed; nothing was presented.
    None,
    /// The whole surface was presented.
    Full,
    /// Only a region was presented.
    Partial,
}

impl PresentKind {
    /// The kind of a frame's presentation.
    pub(crate) const fn of(presentation: &FramePresentation) -> Self {
        match presentation {
            FramePresentation::None => Self::None,
            FramePresentation::Full => Self::Full,
            FramePresentation::Partial { .. } => Self::Partial,
        }
    }

    /// The value written to the log line.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Full => "full",
            Self::Partial => "partial",
        }
    }
}

/// One drawn frame's timings.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameTimes {
    /// Frames run for this window since creation, counting this one.
    pub(crate) frame: u64,
    /// What the frame presented.
    pub(crate) present: PresentKind,
    /// The whole of `run_frame`.
    pub(crate) total: Duration,
    /// `ctx.run_ui`, which includes `App::update` and so every
    /// application-side phase recorded during it.
    pub(crate) egui_pass: Duration,
    /// Tessellation. Zero on a frame that presented nothing.
    pub(crate) tessellate: Duration,
    /// The `paint_primitives` calls, including the terminal paint callback.
    /// Zero on a frame that presented nothing.
    pub(crate) gl_submit: Duration,
    /// The buffer swap. Zero on a frame that presented nothing.
    pub(crate) swap: Duration,
    /// The application-side phases drained for this frame.
    pub(crate) app: AppPhaseTimes,
}

impl FrameTimes {
    /// Emit the frame's single log line.
    pub(crate) fn emit(&self, window_id: crate::WindowId) {
        tracing::debug!(
            target: LOG_TARGET,
            window_id = ?window_id,
            frame = self.frame,
            present = self.present.as_str(),
            total_us = self.total.as_micros(),
            egui_pass_us = self.egui_pass.as_micros(),
            snapshot_us = self.app.snapshot_load.as_micros(),
            shaping_us = self.app.shaping.as_micros(),
            vertex_us = self.app.vertex_build.as_micros(),
            tessellate_us = self.tessellate.as_micros(),
            gl_submit_us = self.gl_submit.as_micros(),
            callback_us = self.app.paint_callback.as_micros(),
            swap_us = self.swap.as_micros(),
            "frame times"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_accumulates_per_phase_and_drain_resets() {
        let _ = drain();
        record(AppPhase::Shaping, Duration::from_micros(300));
        record(AppPhase::Shaping, Duration::from_micros(200));
        record(AppPhase::VertexBuild, Duration::from_micros(50));
        record(AppPhase::SnapshotLoad, Duration::from_micros(7));
        record(AppPhase::PaintCallback, Duration::from_micros(900));

        let first = drain();
        assert_eq!(first.shaping, Duration::from_micros(500));
        assert_eq!(first.vertex_build, Duration::from_micros(50));
        assert_eq!(first.snapshot_load, Duration::from_micros(7));
        assert_eq!(first.paint_callback, Duration::from_micros(900));

        assert_eq!(drain(), AppPhaseTimes::default(), "drain resets the sink");
    }

    #[test]
    fn totals_do_not_leak_between_threads() {
        let _ = drain();
        record(AppPhase::Shaping, Duration::from_micros(10));
        let other = std::thread::spawn(drain).join().unwrap_or_default();
        assert_eq!(other, AppPhaseTimes::default());
        assert_eq!(drain().shaping, Duration::from_micros(10));
    }

    #[test]
    fn timer_records_on_drop_and_only_on_drop() {
        let _ = drain();
        let timer = time(AppPhase::VertexBuild);
        assert_eq!(drain().vertex_build, Duration::ZERO, "nothing before drop");
        // `drain` above reset the sink; the timer still records its whole span.
        std::thread::sleep(Duration::from_millis(2));
        drop(timer);
        assert!(drain().vertex_build >= Duration::from_millis(2));
    }

    #[test]
    fn record_saturates_instead_of_overflowing() {
        let _ = drain();
        record(AppPhase::Shaping, Duration::MAX);
        record(AppPhase::Shaping, Duration::from_secs(1));
        assert_eq!(drain().shaping, Duration::MAX);
    }

    #[test]
    fn present_kind_names_each_presentation() {
        assert_eq!(PresentKind::of(&FramePresentation::None).as_str(), "none");
        assert_eq!(PresentKind::of(&FramePresentation::Full).as_str(), "full");
        let region = crate::DamageRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        assert_eq!(
            PresentKind::of(&FramePresentation::Partial {
                region,
                swap_rects: vec![region],
            })
            .as_str(),
            "partial"
        );
    }
}
