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

use winit::dpi::{LogicalPosition, PhysicalPosition};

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
pub struct MonitorTarget {
    /// The monitor, as a 0-based index into winit's monitor list.
    pub monitor: u32,
    /// The window's outer position relative to the monitor's top-left
    /// corner, in logical pixels. `None` centres the window on the monitor.
    pub position: Option<(i32, i32)>,
    /// The window's requested inner size in logical pixels, used to centre
    /// it. `None` centres it by its current size.
    pub size: Option<(u32, u32)>,
}

/// The unit the platform's desktop coordinates are in, which is the unit a
/// window position must be given in to land where it was computed.
///
/// On macOS the desktop is laid out in logical points. winit's macOS backend
/// (0.30, `platform_impl/macos`) reports `MonitorHandle::position` as the
/// display's point origin multiplied by *that monitor's* backing scale
/// (`monitor.rs`, `position`), but `Window::set_outer_position` converts a
/// `PhysicalPosition` back to points with *the window's current* scale
/// (`window_delegate.rs`, `set_outer_position`). Across monitors of different
/// scale a physical position therefore lands at the wrong point, so on macOS
/// the position is computed and set in logical points. Elsewhere desktop
/// coordinates are physical pixels, and a physical position is exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopUnits {
    /// Desktop coordinates are physical pixels (X11, Windows).
    Physical,
    /// Desktop coordinates are logical points (macOS).
    Logical,
}

impl DesktopUnits {
    /// The unit of this platform's desktop coordinates.
    pub const NATIVE: Self = if cfg!(target_os = "macos") {
        Self::Logical
    } else {
        Self::Physical
    };
}

/// A window's resolved outer position on the desktop, in the platform's
/// desktop unit (see [`DesktopUnits`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MonitorPlacement {
    /// Physical pixels.
    Physical(PhysicalPosition<i32>),
    /// Logical points.
    Logical(LogicalPosition<f64>),
}

/// The absolute desktop position for a window placed on monitor
/// `target.monitor`, in `units`.
///
/// `target.position` and `target.size` are logical pixels, scaled by that
/// monitor's scale factor where physical pixels are needed. `current_size` is
/// the window's current inner size in logical pixels, used to centre it when
/// no size was requested.
///
/// Centring uses the inner size, not the outer frame, so a decorated window
/// sits lower than exact centre by half its title-bar height.
///
/// Returns `None` when the index is out of range (including when no monitor
/// is known); the caller then places the window as if no monitor were given.
#[must_use]
pub fn place_on_monitor(
    target: MonitorTarget,
    current_size: (u32, u32),
    monitors: &[MonitorArea],
    units: DesktopUnits,
) -> Option<MonitorPlacement> {
    let index = usize::try_from(target.monitor).ok()?;
    let area = monitors.get(index)?;

    // Everything is computed in logical pixels of the target monitor first.
    let scale = area.scale_factor;
    let monitor_size = (
        f64::from(area.size.0) / scale,
        f64::from(area.size.1) / scale,
    );
    let offset = if let Some((x, y)) = target.position {
        (f64::from(x), f64::from(y))
    } else {
        let (width, height) = target.size.unwrap_or(current_size);
        (
            (monitor_size.0 - f64::from(width)) / 2.0,
            (monitor_size.1 - f64::from(height)) / 2.0,
        )
    };

    Some(match units {
        DesktopUnits::Physical => MonitorPlacement::Physical(PhysicalPosition::new(
            to_pixel(offset.0.mul_add(scale, f64::from(area.position.0))),
            to_pixel(offset.1.mul_add(scale, f64::from(area.position.1))),
        )),
        // The monitor's origin is in points scaled by its own factor (see
        // `DesktopUnits`), so dividing by that factor recovers the points.
        DesktopUnits::Logical => MonitorPlacement::Logical(LogicalPosition::new(
            f64::from(area.position.0) / scale + offset.0,
            f64::from(area.position.1) / scale + offset.1,
        )),
    })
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

    const fn target(
        monitor: u32,
        position: Option<(i32, i32)>,
        size: Option<(u32, u32)>,
    ) -> MonitorTarget {
        MonitorTarget {
            monitor,
            position,
            size,
        }
    }

    fn physical(x: i32, y: i32) -> MonitorPlacement {
        MonitorPlacement::Physical(PhysicalPosition::new(x, y))
    }

    fn logical(x: f64, y: f64) -> MonitorPlacement {
        MonitorPlacement::Logical(LogicalPosition::new(x, y))
    }

    fn place(
        target: MonitorTarget,
        current: (u32, u32),
        units: DesktopUnits,
    ) -> Option<MonitorPlacement> {
        place_on_monitor(target, current, &MONITORS, units)
    }

    #[test]
    fn a_position_is_relative_to_the_monitor() {
        assert_eq!(
            place(
                target(0, Some((100, 50)), None),
                (800, 600),
                DesktopUnits::Physical
            ),
            Some(physical(100, 50))
        );
    }

    #[test]
    fn a_relative_position_is_scaled_by_the_monitors_scale_factor() {
        assert_eq!(
            place(
                target(1, Some((100, 50)), None),
                (800, 600),
                DesktopUnits::Physical
            ),
            Some(physical(1920 + 200, 100))
        );
    }

    #[test]
    fn no_position_centres_by_the_requested_size() {
        // The monitor is 1280x720 logical; 800x400 leaves 240 and 160.
        assert_eq!(
            place(
                target(1, None, Some((800, 400))),
                (10, 10),
                DesktopUnits::Physical
            ),
            Some(physical(1920 + 480, 320))
        );
    }

    #[test]
    fn no_position_and_no_size_centres_by_the_current_size() {
        assert_eq!(
            place(target(0, None, None), (920, 480), DesktopUnits::Physical),
            Some(physical(500, 300))
        );
    }

    #[test]
    fn an_index_out_of_range_is_not_placed() {
        assert_eq!(
            place(
                target(2, Some((0, 0)), None),
                (800, 600),
                DesktopUnits::Physical
            ),
            None
        );
    }

    #[test]
    fn no_known_monitor_is_not_placed() {
        assert_eq!(
            place_on_monitor(target(0, None, None), (800, 600), &[], DesktopUnits::NATIVE),
            None
        );
    }

    #[test]
    fn a_window_larger_than_the_monitor_centres_to_a_negative_offset() {
        assert_eq!(
            place(target(0, None, None), (2120, 1280), DesktopUnits::Physical),
            Some(physical(-100, -100))
        );
    }

    #[test]
    fn a_monitor_left_of_the_origin_places_at_negative_coordinates() {
        let left = [MonitorArea {
            position: (-1920, 0),
            size: (1920, 1080),
            scale_factor: 1.0,
        }];
        assert_eq!(
            place_on_monitor(
                target(0, Some((100, 50)), None),
                (800, 600),
                &left,
                DesktopUnits::Physical
            ),
            Some(physical(-1820, 50))
        );
        assert_eq!(
            place_on_monitor(
                target(0, None, None),
                (920, 480),
                &left,
                DesktopUnits::Physical
            ),
            Some(physical(-1920 + 500, 300))
        );
    }

    /// The macOS case: a 1x monitor whose point origin is x = 1440, beside a
    /// 2x one. The position is set in points, so it lands at x = 1440 and
    /// not at 720, as a physical position converted with the window's 2x
    /// scale would.
    #[test]
    fn logical_desktop_units_place_in_the_target_monitors_points() {
        let monitors = [
            MonitorArea {
                position: (0, 0),
                size: (2880, 1800),
                scale_factor: 2.0,
            },
            MonitorArea {
                position: (1440, 0),
                size: (1920, 1080),
                scale_factor: 1.0,
            },
        ];
        assert_eq!(
            place_on_monitor(
                target(1, Some((0, 0)), None),
                (800, 600),
                &monitors,
                DesktopUnits::Logical
            ),
            Some(logical(1440.0, 0.0))
        );
        // A 2x monitor reports its point origin doubled; the points come back.
        let right_of_a_1x = [MonitorArea {
            position: (2 * 1920, 0),
            size: (2880, 1800),
            scale_factor: 2.0,
        }];
        assert_eq!(
            place_on_monitor(
                target(0, None, Some((640, 400))),
                (10, 10),
                &right_of_a_1x,
                DesktopUnits::Logical
            ),
            Some(logical(1920.0 + 400.0, 250.0))
        );
    }

    #[test]
    fn the_native_unit_is_logical_only_on_macos() {
        let expected = if cfg!(target_os = "macos") {
            DesktopUnits::Logical
        } else {
            DesktopUnits::Physical
        };
        assert_eq!(DesktopUnits::NATIVE, expected);
    }
}
