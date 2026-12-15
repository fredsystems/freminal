// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Placing a window on a chosen monitor, as a saved layout's `monitor` key
//! asks.
//!
//! With a monitor index, a layout window's `position` is relative to that
//! monitor's top-left corner; with no `position` the window is centred on the
//! monitor. Without a monitor index `position` stays absolute desktop
//! coordinates and none of this applies.
//!
//! [`place_on_monitor`] is the pure resolution; only the caller in the event
//! loop touches winit, to read the monitor list and move the window.

/// One monitor, as winit reports it: its top-left corner on the desktop and
/// its size, both in physical pixels, and its scale factor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorArea {
    /// Top-left corner on the desktop, in physical pixels.
    pub position: (i32, i32),
    /// Size, in physical pixels.
    pub size: (u32, u32),
    /// Physical pixels per logical pixel.
    pub scale_factor: f64,
}

/// Where a layout asks for a window to be put, given a monitor index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorPlacement {
    /// The monitor, as a 0-based index into winit's monitor list.
    pub monitor: u32,
    /// The window's outer position relative to the monitor's top-left
    /// corner, in logical pixels. `None` centres the window on the monitor.
    pub position: Option<(i32, i32)>,
    /// The window's requested inner size in logical pixels, used to centre
    /// it. `None` centres it by its current size.
    pub size: Option<(u32, u32)>,
}

/// The absolute desktop position, in physical pixels, for a window placed on
/// monitor `placement.monitor`.
///
/// `placement.position` and `placement.size` are logical pixels and are
/// scaled by that monitor's scale factor. `current_size` is the window's
/// size in physical pixels, used to centre it when no size was requested.
///
/// Returns `None` when the index is out of range (including when no monitor
/// is known); the caller then places the window as if no monitor were given.
#[must_use]
pub fn place_on_monitor(
    placement: MonitorPlacement,
    current_size: (u32, u32),
    monitors: &[MonitorArea],
) -> Option<(i32, i32)> {
    let index = usize::try_from(placement.monitor).ok()?;
    let area = monitors.get(index)?;
    let scale = |logical: f64| logical * area.scale_factor;

    let offset = if let Some((x, y)) = placement.position {
        (scale(f64::from(x)), scale(f64::from(y)))
    } else {
        let (width, height) = placement.size.map_or_else(
            || (f64::from(current_size.0), f64::from(current_size.1)),
            |(w, h)| (scale(f64::from(w)), scale(f64::from(h))),
        );
        (
            (f64::from(area.size.0) - width) / 2.0,
            (f64::from(area.size.1) - height) / 2.0,
        )
    };

    Some((
        to_pixel(f64::from(area.position.0) + offset.0),
        to_pixel(f64::from(area.position.1) + offset.1),
    ))
}

/// Round a desktop coordinate to a whole pixel, saturating at the `i32`
/// range.
fn to_pixel(value: f64) -> i32 {
    use conv2::{ApproxFrom, RoundToNearest};
    let clamped = value.clamp(f64::from(i32::MIN), f64::from(i32::MAX));
    let fallback = if clamped < 0.0 { i32::MIN } else { i32::MAX };
    <i32 as ApproxFrom<f64, RoundToNearest>>::approx_from(clamped).unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two side-by-side monitors: a 1920x1080 one at the origin and a
    /// 2560x1440 one at scale 2 to its right.
    const MONITORS: [MonitorArea; 2] = [
        MonitorArea {
            position: (0, 0),
            size: (1920, 1080),
            scale_factor: 1.0,
        },
        MonitorArea {
            position: (1920, 0),
            size: (2560, 1440),
            scale_factor: 2.0,
        },
    ];

    fn placement(
        monitor: u32,
        position: Option<(i32, i32)>,
        size: Option<(u32, u32)>,
    ) -> MonitorPlacement {
        MonitorPlacement {
            monitor,
            position,
            size,
        }
    }

    #[test]
    fn a_position_is_relative_to_the_monitor() {
        assert_eq!(
            place_on_monitor(placement(0, Some((100, 50)), None), (800, 600), &MONITORS),
            Some((100, 50))
        );
    }

    #[test]
    fn a_relative_position_is_scaled_by_the_monitors_scale_factor() {
        assert_eq!(
            place_on_monitor(placement(1, Some((100, 50)), None), (800, 600), &MONITORS),
            Some((1920 + 200, 100))
        );
    }

    #[test]
    fn no_position_centres_by_the_requested_size() {
        // 800x400 logical is 1600x800 physical at scale 2.
        assert_eq!(
            place_on_monitor(placement(1, None, Some((800, 400))), (10, 10), &MONITORS),
            Some((1920 + 480, 320))
        );
    }

    #[test]
    fn no_position_and_no_size_centres_by_the_current_size() {
        assert_eq!(
            place_on_monitor(placement(0, None, None), (920, 480), &MONITORS),
            Some((500, 300))
        );
    }

    #[test]
    fn an_index_out_of_range_is_not_placed() {
        assert_eq!(
            place_on_monitor(placement(2, Some((0, 0)), None), (800, 600), &MONITORS),
            None
        );
    }

    #[test]
    fn no_known_monitor_is_not_placed() {
        assert_eq!(
            place_on_monitor(placement(0, None, None), (800, 600), &[]),
            None
        );
    }

    #[test]
    fn a_window_larger_than_the_monitor_centres_to_a_negative_offset() {
        assert_eq!(
            place_on_monitor(placement(0, None, None), (2120, 1280), &MONITORS),
            Some((-100, -100))
        );
    }
}
