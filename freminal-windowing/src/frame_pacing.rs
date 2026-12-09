// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The minimum interval between PTY-requested frames, from the display's
//! refresh rate.
//!
//! A frame requested by the PTY thread is paced at the refresh rate of the
//! monitor the window is on, so a 144 Hz display is not held to 60 fps while a
//! 60 Hz one is not asked for more frames than it can show. The rate comes from
//! winit's `MonitorHandle::refresh_rate_millihertz`, cached with the monitor
//! size (see [`crate::monitor_size`]) and refreshed at the same points, never
//! queried per frame.

use std::time::Duration;

/// Slowest refresh rate the pacing follows, in hertz.
///
/// A monitor reporting less than this (or a virtual display with a nonsense
/// rate) is paced as if it ran at this rate: a longer interval would make
/// terminal output visibly stutter.
pub const MIN_PACED_REFRESH_HZ: u64 = 30;

/// Fastest refresh rate the pacing follows, in hertz.
///
/// 240 Hz is the fastest common panel. A higher reported value is either a
/// niche display or a bogus one, and either way pacing frames faster than this
/// buys nothing a user can see while costing a frame's work each time.
pub const MAX_PACED_REFRESH_HZ: u64 = 240;

/// The rate assumed when the monitor's refresh rate is unknown, in hertz: no
/// monitor could be found, or the platform does not report a rate.
pub const FALLBACK_REFRESH_HZ: u64 = 60;

const MILLIHERTZ_PER_HZ: u64 = 1000;
const FALLBACK_MILLIHERTZ: u64 = FALLBACK_REFRESH_HZ * MILLIHERTZ_PER_HZ;
const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// The minimum interval between PTY-requested frames for a monitor refreshing
/// at `refresh_millihertz`.
///
/// `None` (rate unknown) is paced at [`FALLBACK_REFRESH_HZ`]. A known rate is
/// clamped to [`MIN_PACED_REFRESH_HZ`]..=[`MAX_PACED_REFRESH_HZ`]. The interval
/// is `1 s / rate` rounded *down* to a whole nanosecond, so it never exceeds
/// one refresh period: a rounded-up floor could skip a refresh the display was
/// ready for.
pub fn frame_interval(refresh_millihertz: Option<u32>) -> Duration {
    let min = MIN_PACED_REFRESH_HZ * MILLIHERTZ_PER_HZ;
    let max = MAX_PACED_REFRESH_HZ * MILLIHERTZ_PER_HZ;
    let millihertz =
        refresh_millihertz.map_or(FALLBACK_MILLIHERTZ, |rate| u64::from(rate).clamp(min, max));
    // `millihertz` is at least `min`, so the divisor is never zero.
    Duration::from_nanos(NANOS_PER_SECOND * MILLIHERTZ_PER_HZ / millihertz)
}

#[cfg(test)]
mod tests {
    use super::{FALLBACK_REFRESH_HZ, MAX_PACED_REFRESH_HZ, MIN_PACED_REFRESH_HZ, frame_interval};
    use std::time::Duration;

    const fn nanos(n: u64) -> Duration {
        Duration::from_nanos(n)
    }

    #[test]
    fn sixty_hertz_is_one_sixtieth_of_a_second_rounded_down() {
        assert_eq!(frame_interval(Some(60_000)), nanos(16_666_666));
    }

    #[test]
    fn a_fractional_rate_just_below_144_hertz_gives_a_slightly_longer_interval() {
        // 143.97 Hz is what many "144 Hz" panels report.
        assert_eq!(frame_interval(Some(143_970)), nanos(6_945_891));
    }

    #[test]
    fn exactly_144_hertz() {
        assert_eq!(frame_interval(Some(144_000)), nanos(6_944_444));
    }

    #[test]
    fn a_rate_just_above_144_hertz_gives_a_slightly_shorter_interval() {
        assert_eq!(frame_interval(Some(144_006)), nanos(6_944_155));
    }

    #[test]
    fn the_interval_never_exceeds_one_refresh_period() {
        for millihertz in [30_000, 59_940, 60_000, 143_970, 144_006, 165_000, 240_000] {
            let interval = frame_interval(Some(millihertz));
            // One period is 1e12 / millihertz ns; rounding up would exceed it.
            assert!(
                interval.as_nanos() * u128::from(millihertz) <= 1_000_000_000_000,
                "{millihertz} mHz: {interval:?} exceeds one refresh period"
            );
        }
    }

    #[test]
    fn two_hundred_forty_hertz_is_the_fastest_pace() {
        assert_eq!(frame_interval(Some(240_000)), nanos(4_166_666));
    }

    #[test]
    fn a_rate_above_the_maximum_is_clamped_to_it() {
        assert_eq!(frame_interval(Some(300_000)), frame_interval(Some(240_000)));
        assert_eq!(
            frame_interval(Some(u32::MAX)),
            frame_interval(Some(240_000))
        );
        assert_eq!(MAX_PACED_REFRESH_HZ, 240);
    }

    #[test]
    fn a_rate_below_the_minimum_is_clamped_to_it() {
        assert_eq!(frame_interval(Some(20_000)), frame_interval(Some(30_000)));
        assert_eq!(frame_interval(Some(0)), frame_interval(Some(30_000)));
        assert_eq!(frame_interval(Some(30_000)), nanos(33_333_333));
        assert_eq!(MIN_PACED_REFRESH_HZ, 30);
    }

    #[test]
    fn an_unknown_rate_is_paced_at_the_fallback_rate() {
        assert_eq!(frame_interval(None), frame_interval(Some(60_000)));
        assert_eq!(FALLBACK_REFRESH_HZ, 60);
    }
}
