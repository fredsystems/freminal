#!/usr/bin/env python3
"""Tests for key_latency.py against synthetic ``WAYLAND_DEBUG=1`` logs.

The logs are built line by line in the format libwayland prints, so each test
states exactly which presses, keyboard objects and commits it contains.

Run with: python3 -m unittest assets/profiling/parity/test_key_latency.py
(or `python3 test_key_latency.py` from this directory).
"""

from __future__ import annotations

import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import key_latency as kl  # noqa: E402
import wayland_frames  # noqa: E402

SCRIPT = HERE / "key_latency.py"
WORKLOADS = HERE / "workloads.sh"
RUN_MATRIX = HERE / "run-matrix.sh"
BASH = shutil.which("bash")
JQ = shutil.which("jq")
TOPLEVEL = 33  # the toplevel wl_surface in the prelude
CURSOR = 40  # a cursor surface, never the toplevel
KEY_A = 30
KEY_BACKSPACE = 14


def stamp(seconds: float, day_seconds: int = 0) -> str:
    """`[HH:MM:SS.uuuuuu]` for DAY_SECONDS + SECONDS past midnight."""
    total = day_seconds + seconds
    whole = int(total)
    micro = round((total - whole) * 1_000_000)
    if micro == 1_000_000:
        whole, micro = whole + 1, 0
    whole %= 86_400
    return f"[{whole // 3600:02d}:{whole % 3600 // 60:02d}:{whole % 60:02d}.{micro:06d}]"


class Log:
    """Accumulates log lines with timestamps given in seconds past `base`."""

    def __init__(self, base: int = 3600) -> None:
        self.base = base
        self.lines: list[str] = []

    def raw(self, text: str) -> "Log":
        self.lines.append(text)
        return self

    def request(self, at: float, text: str) -> "Log":
        return self.raw(f"{stamp(at, self.base)}  -> {text}")

    def event(self, at: float, text: str) -> "Log":
        return self.raw(f"{stamp(at, self.base)} {text}")

    def prelude(self, at: float = 0.0) -> "Log":
        self.request(at, "xdg_wm_base#9.get_xdg_surface(new id xdg_surface#20, wl_surface#33)")
        self.request(at, "xdg_surface#20.get_toplevel(new id xdg_toplevel#21)")
        return self

    def press(self, at: float, time_ms: int, key: int = KEY_A, keyboard: int = 47, state: int = 1) -> "Log":
        return self.event(at, f"wl_keyboard#{keyboard}.key(231980, {time_ms}, {key}, {state})")

    def buffer_commit(self, at: float, surface: int = TOPLEVEL) -> "Log":
        self.request(at - 0.000030, f"wl_surface#{surface}.attach(wl_buffer#60, 0, 0)")
        return self.request(at, f"wl_surface#{surface}.commit()")

    def bare_commit(self, at: float, surface: int = TOPLEVEL) -> "Log":
        return self.request(at, f"wl_surface#{surface}.commit()")

    def data(self) -> bytes:
        return ("\n".join(self.lines) + "\n").encode()


def latencies(log: Log) -> list[float | None]:
    data = log.data()
    return kl.key_latencies(data, 0, len(data))


def approx(values: list[float | None]) -> list[float | None]:
    return [None if v is None else round(v, 3) for v in values]


class LatencyTests(unittest.TestCase):
    def test_latency_is_press_to_the_first_toplevel_buffer_commit(self) -> None:
        log = (
            Log()
            .prelude()
            .press(1.000, 1000)
            .buffer_commit(1.012)
            .press(1.200, 1200, KEY_BACKSPACE)
            .buffer_commit(1.209)
        )
        self.assertEqual(approx(latencies(log)), [12.0, 9.0])

    def test_one_press_on_two_keyboard_objects_is_one_press(self) -> None:
        # The clipboard worker's keyboard (#25) sees the same press as the main one (#47).
        log = (
            Log()
            .prelude()
            .press(1.000, 1000, keyboard=25)
            .press(1.001, 1000, keyboard=47)
            .buffer_commit(1.015)
        )
        self.assertEqual(approx(latencies(log)), [15.0])

    def test_wtype_style_presses_with_time_zero_and_a_repeated_key_code_are_all_found(self) -> None:
        # A virtual keyboard sends time 0 on every event and reuses key code 1; the
        # same press reaches #47 and then #25 microseconds later.
        log = Log().prelude()
        for i in range(60):
            at = 1.0 + 0.15 * i
            log.press(at, 0, key=1, keyboard=47).press(at + 0.000013, 0, key=1, keyboard=25)
            log.buffer_commit(at + 0.008)
        data = log.data()
        presses, _ = kl.parse_log(data, 0, len(data))
        self.assertEqual(len(presses), 120)
        self.assertEqual(len(kl.dedupe_presses(presses)), 60)
        self.assertEqual(approx(latencies(log)), [8.0] * 60)

    def test_two_presses_on_the_same_object_a_millisecond_apart_are_two_presses(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).press(1.001, 0, key=1).buffer_commit(1.010)
        self.assertEqual(len(kl.dedupe_presses(kl.parse_log(log.data(), 0, len(log.data()))[0])), 2)
        self.assertEqual(approx(latencies(log)), [None, 9.0])

    def test_the_same_key_on_two_objects_beyond_the_window_is_two_presses(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1, keyboard=47).press(1.010, 0, key=1, keyboard=25)
        presses, _ = kl.parse_log(log.data(), 0, len(log.data()))
        self.assertEqual(len(kl.dedupe_presses(presses)), 2)

    def test_different_key_codes_on_two_objects_are_two_presses(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1, keyboard=47).press(1.0001, 0, key=2, keyboard=25)
        presses, _ = kl.parse_log(log.data(), 0, len(log.data()))
        self.assertEqual(len(kl.dedupe_presses(presses)), 2)

    def test_three_objects_still_make_one_press(self) -> None:
        log = (
            Log()
            .prelude()
            .press(1.0000, 0, key=1, keyboard=47)
            .press(1.0001, 0, key=1, keyboard=25)
            .press(1.0002, 0, key=1, keyboard=31)
        )
        presses, _ = kl.parse_log(log.data(), 0, len(log.data()))
        self.assertEqual(len(kl.dedupe_presses(presses)), 1)

    def test_copies_pair_in_delivery_order_when_two_presses_are_close(self) -> None:
        # A1, A2, B1, B2: B1 is the copy of A1 and B2 the copy of A2, so two presses.
        log = (
            Log()
            .prelude()
            .press(1.0000, 0, key=1, keyboard=47)
            .press(1.0010, 0, key=1, keyboard=47)
            .press(1.0011, 0, key=1, keyboard=25)
            .press(1.0021, 0, key=1, keyboard=25)
        )
        presses, _ = kl.parse_log(log.data(), 0, len(log.data()))
        self.assertEqual(len(kl.dedupe_presses(presses)), 2)

    def test_the_earliest_log_line_wins_whichever_keyboard_logged_it(self) -> None:
        log = Log().prelude().press(1.000, 1000, keyboard=47).press(1.004, 1000, keyboard=25).buffer_commit(1.015)
        self.assertEqual(approx(latencies(log)), [15.0])

    def test_the_commit_may_land_between_the_two_keyboards_lines(self) -> None:
        # The press on #47 is logged first, a commit follows, then #25 logs the
        # same press: the duplicate must not become a second press that "misses".
        log = (
            Log()
            .prelude()
            .press(1.000000, 1000, keyboard=47)
            .buffer_commit(1.002)
            .press(1.003, 1000, keyboard=25)
        )
        self.assertEqual(approx(latencies(log)), [2.0])

    def test_two_presses_of_the_same_key_at_different_times_are_two_presses(self) -> None:
        log = (
            Log()
            .prelude()
            .press(1.000, 1000, KEY_A)
            .buffer_commit(1.010)
            .press(1.150, 1150, KEY_A)
            .buffer_commit(1.162)
        )
        self.assertEqual(approx(latencies(log)), [10.0, 12.0])

    def test_releases_and_compositor_repeats_are_not_presses(self) -> None:
        log = (
            Log()
            .prelude()
            .press(1.000, 1000)
            .buffer_commit(1.010)
            .press(1.050, 1050, state=0)  # release
            .press(1.600, 1600, state=2)  # compositor repeat
            .buffer_commit(1.610)
        )
        self.assertEqual(approx(latencies(log)), [10.0])

    def test_held_key_repeats_delivered_as_presses_are_each_measured(self) -> None:
        log = Log().prelude()
        for i in range(3):
            log.press(1.0 + 0.04 * i, 1000 + 40 * i).buffer_commit(1.0 + 0.04 * i + 0.008)
        self.assertEqual(approx(latencies(log)), [8.0, 8.0, 8.0])

    def test_a_press_with_no_commit_is_missed_and_the_next_still_measures(self) -> None:
        log = (
            Log()
            .prelude()
            .press(1.000, 1000)
            .press(1.200, 1200, KEY_BACKSPACE)
            .buffer_commit(1.210)
        )
        self.assertEqual(approx(latencies(log)), [None, 10.0])

    def test_the_last_press_with_no_commit_is_missed(self) -> None:
        log = Log().prelude().press(1.000, 1000).buffer_commit(1.010).press(1.200, 1200)
        self.assertEqual(approx(latencies(log)), [10.0, None])

    def test_a_commit_after_the_next_press_belongs_to_the_next_press(self) -> None:
        log = Log().prelude().press(1.000, 1000).press(1.100, 1100).buffer_commit(1.110)
        self.assertEqual(approx(latencies(log)), [None, 10.0])

    def test_a_commit_without_a_new_buffer_is_ignored(self) -> None:
        log = (
            Log()
            .prelude()
            .press(1.000, 1000)
            .bare_commit(1.004)  # damage or state only: not a frame
            .buffer_commit(1.016)
        )
        self.assertEqual(approx(latencies(log)), [16.0])

    def test_only_a_bufferless_commit_leaves_the_press_missed(self) -> None:
        log = Log().prelude().press(1.000, 1000).bare_commit(1.004)
        self.assertEqual(approx(latencies(log)), [None])

    def test_the_attach_belongs_to_one_commit_only(self) -> None:
        log = (
            Log()
            .prelude()
            .press(1.000, 1000)
            .buffer_commit(1.010)
            .press(1.200, 1200)
            .bare_commit(1.205)  # no attach since the previous commit
        )
        self.assertEqual(approx(latencies(log)), [10.0, None])

    def test_commits_on_other_surfaces_are_ignored(self) -> None:
        log = Log().prelude().press(1.000, 1000).buffer_commit(1.003, surface=CURSOR).buffer_commit(1.011)
        self.assertEqual(approx(latencies(log)), [11.0])

    def test_a_commit_before_the_press_is_not_its_commit(self) -> None:
        log = Log().prelude().buffer_commit(0.990).press(1.000, 1000).buffer_commit(1.010)
        self.assertEqual(approx(latencies(log)), [10.0])

    def test_midnight_wrap(self) -> None:
        # Press at 23:59:59.998, commit at 00:00:00.004.
        log = Log(base=86_399).prelude(0.0).press(0.998, 1000).buffer_commit(1.004)
        self.assertEqual(approx(latencies(log)), [6.0])

    def test_a_small_backward_step_between_threads_is_not_a_day_wrap(self) -> None:
        log = Log().prelude().press(1.000, 1000).buffer_commit(0.9999).buffer_commit(1.010)
        # The first commit logs 100 us "before" the press by clock but after it by line.
        self.assertEqual(approx(latencies(log)), [0.0])

    def test_a_reused_object_id_is_not_the_old_toplevel(self) -> None:
        log = (
            Log()
            .prelude()
            .request(0.5, "wl_surface#33.destroy()")
            .press(1.000, 1000)
            .buffer_commit(1.010)  # surface 33 is no longer a toplevel
        )
        self.assertEqual(approx(latencies(log)), [None])

    def test_a_log_with_no_toplevel_is_an_error(self) -> None:
        log = Log().press(1.000, 1000).buffer_commit(1.010)
        with self.assertRaises(wayland_frames.NoToplevelError):
            latencies(log)


class BatchedTypingTests(unittest.TestCase):
    """One wtype invocation per window changes when the keys are *typed*, never
    what the parser anchors on: the press events in the terminal's own log."""

    @staticmethod
    def log_for(batched: bool, count: int = 60) -> Log:
        log = Log().prelude()
        if batched:
            # One virtual keyboard: one keymap event at the start, then nothing but presses.
            log.event(0.9, "wl_keyboard#47.keymap(1, fd 22, 1538)").event(0.9, "wl_keyboard#25.keymap(1, fd 21, 1538)")
        for i in range(count):
            at = 1.0 + 0.150 * i
            if not batched:
                # One wtype per key: a fresh keymap and modifier state before every press.
                log.event(at - 0.01, "wl_keyboard#47.keymap(1, fd 22, 1538)")
                log.event(at - 0.009, "wl_keyboard#25.keymap(1, fd 21, 1538)")
                log.event(at - 0.005, "wl_keyboard#47.modifiers(5, 0, 0, 0, 0)")
            key = 1 + i % 2
            log.press(at, 0, key=key, keyboard=47).press(at + 0.000013, 0, key=key, keyboard=25)
            log.buffer_commit(at + 0.0003).buffer_commit(at + 0.0062 + 0.0001 * (i % 3))
        return log

    def test_the_latencies_do_not_depend_on_how_the_keys_were_typed(self) -> None:
        batched = self.log_for(True)
        unbatched = self.log_for(False)
        self.assertEqual(approx(latencies(batched)), approx(latencies(unbatched)))

    def test_all_sixty_presses_are_found_in_a_batched_log(self) -> None:
        log = self.log_for(True)
        data = log.data()
        presses, _ = kl.parse_log(data, 0, len(data))
        self.assertEqual(len(presses), 120)
        self.assertEqual(len(kl.dedupe_presses(presses)), 60)

    def test_the_expected_press_count_check_still_works_for_a_batched_log(self) -> None:
        log = self.log_for(True)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "t.log"
            path.write_bytes(log.data())
            ok = subprocess.run(
                [sys.executable, str(SCRIPT), str(path), "0", str(len(log.data())), "--expect", "60"],
                capture_output=True, text=True, check=False,
            )
            wrong = subprocess.run(
                [sys.executable, str(SCRIPT), str(path), "0", str(len(log.data())), "--expect", "59"],
                capture_output=True, text=True, check=False,
            )
        self.assertEqual(ok.returncode, 0, ok.stderr)
        self.assertEqual(len(ok.stdout.splitlines()), 60)
        self.assertEqual(wrong.returncode, 1)
        self.assertIn("expected 59 distinct key presses, found 60", wrong.stderr)

    def test_the_echo_anchored_figures_are_unchanged_too(self) -> None:
        results = []
        for batched in (True, False):
            log = self.log_for(batched, count=6)
            reads = [read_line(1.0 + 0.150 * i + 0.003) for i in range(6)]
            results.append([rounded(t) for t in timings(log, reads)])
        self.assertEqual(results[0], results[1])


class WindowTests(unittest.TestCase):
    def test_only_presses_inside_the_offsets_are_measured(self) -> None:
        log = Log().prelude().press(1.0, 1000).buffer_commit(1.010)
        start = len(log.data())
        log.press(2.0, 2000).buffer_commit(2.020)
        end = len(log.data())
        log.press(3.0, 3000).buffer_commit(3.030)
        data = log.data()
        self.assertEqual(approx(kl.key_latencies(data, start, end)), [20.0])

    def test_roles_are_identified_before_the_window_starts(self) -> None:
        log = Log().prelude()
        start = len(log.data())  # the prelude is entirely before START
        log.press(2.0, 2000).buffer_commit(2.020)
        data = log.data()
        self.assertEqual(approx(kl.key_latencies(data, start, len(data))), [20.0])

    def test_a_line_cut_by_end_is_not_counted(self) -> None:
        log = Log().prelude().press(1.0, 1000).buffer_commit(1.010)
        data = log.data()
        cut = data.rindex(b"commit") + 3  # mid-line
        self.assertEqual(approx(kl.key_latencies(data, 0, cut)), [None])

    def test_the_buffer_commit_count_agrees_with_wayland_frames(self) -> None:
        log = Log().prelude()
        for i in range(5):
            log.press(1.0 + 0.2 * i, 1000 + 200 * i).bare_commit(1.0 + 0.2 * i + 0.001).buffer_commit(
                1.0 + 0.2 * i + 0.01
            )
        log.buffer_commit(2.5, surface=CURSOR)
        data = log.data()
        _, commits = kl.parse_log(data, 0, len(data))
        counts = wayland_frames.count_frames(data, 0, len(data))
        self.assertEqual(len(commits), counts.toplevel_buffer_commits)


class StatisticsTests(unittest.TestCase):
    def test_percentile_interpolates(self) -> None:
        self.assertEqual(kl.percentile([1.0], 0.9), 1.0)
        self.assertAlmostEqual(kl.percentile([1.0, 2.0, 3.0, 4.0, 5.0], 0.5), 3.0)
        self.assertAlmostEqual(kl.percentile([0.0, 10.0], 0.9), 9.0)
        self.assertAlmostEqual(kl.percentile(list(range(1, 11)), 0.9), 9.1)

    def test_summary_excludes_missed_and_counts_them(self) -> None:
        summary = kl.summarise([10.0, None, 12.0, 14.0, None])
        self.assertEqual((summary.n, summary.missed), (3, 2))
        self.assertAlmostEqual(summary.median or 0, 12.0)
        self.assertEqual((summary.minimum, summary.maximum), (10.0, 14.0))

    def test_summary_with_nothing_measured_has_no_numbers(self) -> None:
        summary = kl.summarise([None, None])
        self.assertEqual((summary.n, summary.missed, summary.median, summary.p90), (0, 2, None, None))

    def test_a_table_per_figure_grouped_by_terminal_with_repeat_medians(self) -> None:
        rows = [kl.SampleRow("freminal", "1", i, 10.0 + i, 4.0, 6.0 + i, 1.0) for i in range(5)]
        rows += [kl.SampleRow("freminal", "2", i, 20.0 + i, 5.0, 15.0 + i, 1.0) for i in range(5)]
        rows += [kl.SampleRow("wezterm", "1", 1, 5.0, 2.0, 3.0, 0.3), kl.SampleRow("wezterm", "1", 2, None, None, None, 0.3)]
        text = kl.format_summary(rows)
        headings = [line for line in text.splitlines() if line.startswith(("total:", "render:", "echo:", "first_commit:"))]
        self.assertEqual(len(headings), 4)
        self.assertIn("the number to quote", headings[0])
        self.assertIn("may precede the echo", headings[3])
        total = text.split("render:")[0]
        freminal = next(line for line in total.splitlines() if line.startswith("freminal"))
        wezterm = next(line for line in total.splitlines() if line.startswith("wezterm"))
        self.assertEqual(freminal.split()[1:3], ["10", "0"])  # n, missed
        self.assertTrue(freminal.rstrip().endswith("12.00 22.00"))  # repeat medians
        self.assertEqual(wezterm.split()[1:3], ["1", "1"])
        first_commit = text.split("first_commit:")[1]
        self.assertEqual(next(l for l in first_commit.splitlines() if l.startswith("wezterm")).split()[1:3], ["2", "0"])

    def table(self, *terminals: str) -> list[str]:
        rows = [kl.SampleRow(name, "1", 1, 10.0, 4.0, 6.0, 1.0) for name in terminals]
        return kl._metric_table(rows, "total_ms")

    def test_the_table_for_the_default_terminals_keeps_its_ten_wide_column(self) -> None:
        lines = self.table("freminal", "wezterm", "ghostty")
        self.assertEqual([line[:11] for line in lines], ["terminal   ", "freminal   ", "wezterm    ", "ghostty    "])
        self.assertEqual([line[11:16].strip() for line in lines], ["n", "1", "1", "1"])

    def test_a_longer_terminal_name_widens_the_column_so_rows_stay_aligned(self) -> None:
        lines = self.table("freminal", "freminal-base", "wezterm")
        self.assertEqual(
            [line[:14] for line in lines], ["terminal      ", "freminal      ", "freminal-base ", "wezterm       "]
        )
        self.assertEqual([line[14:19].strip() for line in lines], ["n", "1", "1", "1"])


# Fixtures for the reads: a real UTC midnight, an arbitrary CLOCK_MONOTONIC origin, and
# the realtime/monotonic offset between them. libwayland logs the UTC time of day.
DAY_START = 1_796_256_000  # 2026-12-08 00:00:00 UTC
MONO_ORIGIN = 1_796_000_000
BASE = 3600  # Log() default: the log's clock reads 01:00:00 UTC at `at` = 0


def mono_us_for(at: float, base: int = BASE) -> int:
    """CLOCK_MONOTONIC microseconds of the instant a log line stamped `at` was written."""
    return int(round((DAY_START + base + at - MONO_ORIGIN) * 1_000_000))


def clock_line(at: float = 0.0, base: int = BASE, offset_error_us: int = 0) -> str:
    mono = mono_us_for(at, base)
    return f"{mono},{mono + (MONO_ORIGIN * 1_000_000) + offset_error_us}\n"


def read_line(at: float, ret: str = "0x1", tid: int = 4100, comm: str = "freminal", base: int = BASE) -> str:
    mono = mono_us_for(at, base)
    return f"{comm:>16} {tid} {mono // 1_000_000}.{mono % 1_000_000:06d}: syscalls:sys_exit_read: {ret}"


def timings(log: Log, read_lines: list[str], clock: str | None = None, base: int = BASE) -> list[kl.PressTiming]:
    data = log.data()
    reads = kl.parse_reads("\n".join(read_lines) + "\n")
    samples = kl.parse_clock_samples(clock if clock is not None else clock_line(0.0, base))
    return kl.key_timings(data, 0, len(data), reads, samples)


def rounded(timing: kl.PressTiming) -> tuple[float | None, ...]:
    return tuple(
        None if v is None else round(v, 3)
        for v in (timing.total_ms, timing.render_ms, timing.echo_ms, timing.first_commit_ms)
    )


class EchoTests(unittest.TestCase):
    def test_total_is_measured_to_the_frame_after_the_echo_not_the_early_one(self) -> None:
        # WezTerm-style: a frame 0.3 ms after the press, the echo 3 ms in, its frame at 6.2 ms.
        log = Log().prelude().press(1.000, 0, key=1).buffer_commit(1.0003).buffer_commit(1.0062)
        result = timings(log, [read_line(1.0030)])
        self.assertEqual(rounded(result[0]), (6.2, 3.2, 3.0, 0.3))

    def test_first_commit_alone_would_have_said_0_3(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).buffer_commit(1.0003).buffer_commit(1.0062)
        self.assertEqual(approx(latencies(log)), [0.3])

    def test_a_commit_between_read_and_next_press_counts_and_is_the_total(self) -> None:
        log = (
            Log()
            .prelude()
            .press(1.000, 0, key=1)
            .buffer_commit(1.007)
            .press(1.150, 0, key=2)
            .buffer_commit(1.158)
        )
        result = timings(log, [read_line(1.002), read_line(1.152, ret="0x3")])
        self.assertEqual([rounded(t)[:3] for t in result], [(7.0, 5.0, 2.0), (8.0, 6.0, 2.0)])

    def test_a_read_of_an_excluded_length_is_ignored(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).buffer_commit(1.010)
        result = timings(log, [read_line(1.001, ret="0x8"), read_line(1.002, ret="0x0"), read_line(1.004, ret="0x1")])
        self.assertEqual(rounded(result[0])[2], 4.0)

    def test_a_read_before_the_press_is_not_its_echo(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).buffer_commit(1.010)
        result = timings(log, [read_line(0.9995), read_line(1.004)])
        self.assertEqual(rounded(result[0])[2], 4.0)

    def test_no_read_means_the_press_is_missed_for_the_echo_columns_only(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).buffer_commit(1.010)
        result = timings(log, [read_line(5.0)])  # seconds later: nothing to do with the press
        self.assertEqual(rounded(result[0]), (None, None, None, 10.0))

    def test_a_read_with_no_commit_after_it_misses_total_and_render_but_keeps_echo(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).buffer_commit(1.0003)
        result = timings(log, [read_line(1.003)])
        self.assertEqual(rounded(result[0]), (None, None, 3.0, 0.3))

    def test_a_read_after_the_next_press_belongs_to_the_next_press(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).press(1.150, 0, key=2).buffer_commit(1.160)
        result = timings(log, [read_line(1.153)])
        self.assertEqual([rounded(t)[:3] for t in result], [(None, None, None), (10.0, 7.0, 3.0)])

    def test_reads_from_several_threads_use_the_earliest_after_the_press(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).buffer_commit(1.012)
        result = timings(
            log,
            [read_line(1.006, tid=4101, comm="pty-reader"), read_line(1.003, tid=4102, comm="wakeup"), read_line(1.009, tid=4101)],
        )
        self.assertEqual(rounded(result[0]), (12.0, 9.0, 3.0, 12.0))

    def test_a_commit_before_the_read_is_not_the_total(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).buffer_commit(1.002).buffer_commit(1.009)
        result = timings(log, [read_line(1.005)])
        self.assertEqual(rounded(result[0]), (9.0, 4.0, 5.0, 2.0))

    def test_without_reads_the_echo_columns_are_blank(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).buffer_commit(1.010)
        data = log.data()
        result = kl.key_timings(data, 0, len(data))
        self.assertEqual(rounded(result[0]), (None, None, None, 10.0))

    def test_reads_without_clock_samples_are_an_error(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).buffer_commit(1.010)
        data = log.data()
        with self.assertRaises(ValueError):
            kl.key_timings(data, 0, len(data), kl.parse_reads(read_line(1.004)), [])


class ClockTests(unittest.TestCase):
    def test_the_log_clock_is_the_utc_time_of_day_not_local_time(self) -> None:
        # A log stamped 20:52:33 UTC (13:52 local in UTC-7) and a read 1.5 ms later.
        base = 20 * 3600 + 52 * 60 + 33
        log = Log(base=base).prelude().press(0.0, 0, key=1).buffer_commit(0.006)
        result = timings(log, [read_line(0.0015, base=base)], clock_line(0.0, base=base), base=base)
        self.assertEqual(rounded(result[0]), (6.0, 4.5, 1.5, 6.0))

    def test_a_measured_realtime_monotonic_pair_converts_to_the_utc_time_of_day(self) -> None:
        # Measured on a host: CLOCK_REALTIME 1796763727.286075 at CLOCK_MONOTONIC 476856.602677.
        samples = [(476_856_602_677, 1_796_763_727_286_075)]
        real = kl.realtime_of(476_856_902_849, samples)
        self.assertAlmostEqual(real, 1_796_763_727_586_247, delta=1)
        time_of_day_us = int(real) % kl.MICROSECONDS_PER_DAY
        self.assertEqual(time_of_day_us // 1_000_000, 21 * 3600 + 2 * 60 + 7)  # 21:02:07 UTC

    def test_the_offset_is_interpolated_between_the_two_samples(self) -> None:
        # The realtime clock slewed by 1 ms over 10 s of monotonic time.
        samples = [(1_000_000_000, 5_000_000_000), (1_010_000_000, 5_010_001_000)]
        self.assertAlmostEqual(kl.realtime_of(1_005_000_000, samples), 5_005_000_500)
        self.assertAlmostEqual(kl.realtime_of(1_000_000_000, samples), 5_000_000_000)

    def test_a_reading_across_utc_midnight_places_reads_on_the_unwrapped_log(self) -> None:
        base = 86_399
        log = Log(base=base).prelude().press(0.998, 0, key=1).buffer_commit(1.006)
        result = timings(log, [read_line(1.002, base=base)], clock_line(0.0, base=base), base=base)
        self.assertEqual(rounded(result[0]), (8.0, 4.0, 4.0, 8.0))

    def test_a_clock_offset_error_shifts_the_echo_one_for_one(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).buffer_commit(1.010)
        result = timings(log, [read_line(1.004)], clock_line(0.0, offset_error_us=500))
        self.assertAlmostEqual(result[0].echo_ms or 0, 4.5, places=3)

    def test_the_clock_sample_helper_pairs_the_two_clocks(self) -> None:
        mono, real = kl.clock_sample()
        import time

        self.assertAlmostEqual(real - mono, time.time() * 1e6 - time.monotonic() * 1e6, delta=5_000)


class PerfScriptTests(unittest.TestCase):
    def test_parses_the_event_and_hex_ret(self) -> None:
        text = "         python3 3953441 476856.902849: syscalls:sys_exit_read: 0x1\n"
        (read,) = kl.parse_reads(text)
        self.assertEqual((read.comm, read.tid, read.mono_us, read.ret), ("python3", 3953441, 476_856_902_849, 1))

    def test_parses_output_without_the_event_name_and_decimal_ret(self) -> None:
        (read,) = kl.parse_reads("         python3 3953441 476856.102913: 3\n")
        self.assertEqual((read.mono_us, read.ret), (476_856_102_913, 3))

    def test_a_comm_with_spaces_and_noise_lines(self) -> None:
        text = (
            "'trace' not valid for hardware events. Ignoring.\n"
            "  wl dispatch thr 22 100.000001: syscalls:sys_exit_read: 0x2\n"
            "garbage\n"
        )
        reads = kl.parse_reads(text)
        self.assertEqual([(r.comm, r.tid) for r in reads], [("wl dispatch thr", 22)])

    def test_reads_of_eight_bytes_or_more_or_nothing_are_dropped(self) -> None:
        text = "\n".join(f"  t 1 1.00000{i}: syscalls:sys_exit_read: {ret}" for i, ret in enumerate(("0x8", "0x0", "0x7", "9")))
        self.assertEqual([r.ret for r in kl.parse_reads(text)], [7])

    def test_clock_samples(self) -> None:
        self.assertEqual(kl.parse_clock_samples("5,10\nnot,numbers\n1,2\n"), [(1, 2), (5, 10)])


class CommandLineTests(unittest.TestCase):
    def run_cli(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run([sys.executable, str(SCRIPT), *args], capture_output=True, text=True, check=False)

    def write_log(self, directory: str, log: Log) -> str:
        path = Path(directory) / "terminal.stderr.log"
        path.write_bytes(log.data())
        return str(path)

    def test_rows_without_reads_have_only_the_first_commit_figure(self) -> None:
        log = Log().prelude().press(1.0, 1000).buffer_commit(1.010).press(1.2, 1200)
        with tempfile.TemporaryDirectory() as tmp:
            path = self.write_log(tmp, log)
            result = self.run_cli(path, "0", str(len(log.data())), "--expect", "2")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), ["1,,,,10.000", "2,,,,"])

    def test_rows_with_reads_and_a_clock(self) -> None:
        log = Log().prelude().press(1.000, 0, key=1).buffer_commit(1.0003).buffer_commit(1.0062).press(1.2, 0, key=2)
        with tempfile.TemporaryDirectory() as tmp:
            path = self.write_log(tmp, log)
            reads = Path(tmp) / "reads.txt"
            reads.write_text(read_line(1.003) + "\n", encoding="utf-8")
            clock = Path(tmp) / "clock"
            clock.write_text(clock_line(0.0) + clock_line(2.0), encoding="utf-8")
            result = self.run_cli(
                path, "0", str(len(log.data())), "--expect", "2", "--reads", str(reads), "--clock", str(clock)
            )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), ["1,6.200,3.200,3.000,0.300", "2,,,,"])

    def test_reads_without_a_clock_is_a_usage_error(self) -> None:
        self.assertEqual(self.run_cli("log", "0", "1", "--reads", "r").returncode, 2)

    def test_a_reads_file_with_no_reads_fails_loudly(self) -> None:
        log = Log().prelude().press(1.0, 0, key=1).buffer_commit(1.010)
        with tempfile.TemporaryDirectory() as tmp:
            path = self.write_log(tmp, log)
            (Path(tmp) / "reads.txt").write_text("# nothing recorded\n", encoding="utf-8")
            (Path(tmp) / "clock").write_text(clock_line(), encoding="utf-8")
            result = self.run_cli(
                path, "0", str(len(log.data())), "--reads", str(Path(tmp) / "reads.txt"), "--clock", str(Path(tmp) / "clock")
            )
        self.assertEqual(result.returncode, 1)
        self.assertIn("no PTY reads were recorded", result.stderr)

    def test_expect_mismatch_fails(self) -> None:
        log = Log().prelude().press(1.0, 1000).buffer_commit(1.010)
        with tempfile.TemporaryDirectory() as tmp:
            path = self.write_log(tmp, log)
            result = self.run_cli(path, "0", str(len(log.data())), "--expect", "50")
        self.assertEqual(result.returncode, 1)
        self.assertIn("expected 50 distinct key presses, found 1", result.stderr)

    def test_no_presses_fails(self) -> None:
        log = Log().prelude().buffer_commit(1.0)
        with tempfile.TemporaryDirectory() as tmp:
            path = self.write_log(tmp, log)
            result = self.run_cli(path, "0", str(len(log.data())))
        self.assertEqual(result.returncode, 1)
        self.assertIn("no key press", result.stderr)

    def test_bad_arguments(self) -> None:
        self.assertEqual(self.run_cli().returncode, 2)
        self.assertEqual(self.run_cli("log", "x", "1").returncode, 2)
        self.assertEqual(self.run_cli("log", "5", "1").returncode, 2)

    def test_clock_sample_prints_a_pair(self) -> None:
        result = self.run_cli("--clock-sample")
        self.assertEqual(result.returncode, 0, result.stderr)
        mono, real = (int(v) for v in result.stdout.strip().split(","))
        self.assertGreater(real, mono)

    def test_summary_mode_reads_the_samples_csv(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "latency-samples.csv"
            path.write_text(
                "terminal,repeat,key_index,total_ms,render_ms,echo_ms,first_commit_ms\n"
                "freminal,1,1,10.0,6.0,4.0,0.5\nfreminal,1,2,,,,0.6\nfreminal,1,3,14.0,8.0,6.0,0.7\nghostty,1,1,7.5,4.0,3.5,6.0\n",
                encoding="utf-8",
            )
            result = self.run_cli("--summary", str(path))
        self.assertEqual(result.returncode, 0, result.stderr)
        total = result.stdout.split("render:")[0]
        freminal = next(line for line in total.splitlines() if line.startswith("freminal"))
        self.assertEqual(freminal.split()[1:4], ["2", "1", "12.00"])  # n, missed, median

    def test_summary_mode_of_a_header_only_csv_prints_empty_tables(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "latency-samples.csv"
            path.write_text("terminal,repeat,key_index,total_ms,render_ms,echo_ms,first_commit_ms\n", encoding="utf-8")
            result = self.run_cli("--summary", str(path))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("keystroke latency, client side (ms)", result.stdout)
        self.assertEqual(result.stdout.count("terminal"), len(kl.METRICS))
        self.assertNotIn("Traceback", result.stderr)

    def test_a_table_with_no_rows_is_just_the_header(self) -> None:
        lines = kl.format_summary([]).splitlines()
        self.assertEqual(sum(1 for line in lines if line.startswith("terminal")), len(kl.METRICS))


def write_executable(path: Path, text: str) -> None:
    path.write_text(text, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class TypingTests(unittest.TestCase):
    """parity_latency_keys against a fake `wtype` and a fake focus query."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        write_executable(self.bin / "wtype", f"#!{BASH}\nprintf '%s\\n' \"$*\" >>'{self.root}/wtype.log'\n")
        write_executable(
            self.bin / "hyprctl",
            f"#!{BASH}\n"
            f"n=$(( $(cat '{self.root}/focus-calls' 2>/dev/null || echo 0) + 1 ))\n"
            f"echo $n >'{self.root}/focus-calls'\n"
            f'if (( n > ${{FOCUS_LOST_AFTER:-1000}} )); then echo \'{{"address":"0xother"}}\'; '
            "else echo '{\"address\":\"0xabc\"}'; fi\n",
        )

    def run_keys(self, count: int, interval_ms: int, **env: str) -> subprocess.CompletedProcess:
        environment = dict(os.environ)
        environment["PATH"] = f"{self.bin}:{environment['PATH']}"
        environment.update(env)
        script = f"""
        source '{WORKLOADS}'
        PARITY_NEW_WINDOW_ADDRESS=0xabc
        parity_latency_keys {count} {interval_ms}
        """
        return subprocess.run(
            [BASH or "bash", "-c", textwrap.dedent(script)], capture_output=True, text=True, env=environment, check=False
        )

    def typed(self) -> list[str]:
        path = self.root / "wtype.log"
        return path.read_text(encoding="utf-8").splitlines() if path.exists() else []

    def focus_checks(self) -> int:
        path = self.root / "focus-calls"
        return int(path.read_text(encoding="utf-8")) if path.exists() else 0

    def test_the_whole_sequence_is_one_wtype_invocation(self) -> None:
        result = self.run_keys(60, 150)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.typed()), 1, "one invocation means one virtual keyboard and one keymap upload")

    def test_keys_alternate_a_and_backspace_with_the_spacing_between_them(self) -> None:
        self.run_keys(4, 150)
        self.assertEqual(self.typed(), ["-k a -s 150 -k BackSpace -s 150 -k a -s 150 -k BackSpace"])

    def test_there_is_no_trailing_delay_and_a_single_key_is_just_that_key(self) -> None:
        self.run_keys(1, 150)
        self.assertEqual(self.typed(), ["-k a"])

    def test_sixty_keys_make_a_short_argument_list(self) -> None:
        self.run_keys(60, 150)
        arguments = self.typed()[0].split()
        self.assertEqual(arguments.count("-k"), 60)
        self.assertEqual(arguments.count("-s"), 59)
        self.assertEqual(arguments[:2], ["-k", "a"])
        self.assertEqual(arguments[-2:], ["-k", "BackSpace"])
        self.assertLess(len(arguments), 300)

    def test_a_spacing_over_a_second_is_passed_in_milliseconds(self) -> None:
        self.run_keys(2, 1250)
        self.assertEqual(self.typed(), ["-k a -s 1250 -k BackSpace"])

    def test_the_focus_guard_runs_before_and_after_the_invocation(self) -> None:
        result = self.run_keys(10, 100)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.focus_checks(), 2)

    def test_no_key_is_typed_when_focus_is_already_elsewhere(self) -> None:
        result = self.run_keys(10, 100, FOCUS_LOST_AFTER="0")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.typed(), [])
        self.assertIn("focus left spawned window", result.stderr)

    def test_focus_leaving_during_the_sequence_fails_the_window(self) -> None:
        result = self.run_keys(10, 100, FOCUS_LOST_AFTER="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(len(self.typed()), 1, "the keys were typed; the check afterwards rejects the window")
        self.assertIn("focus left spawned window", result.stderr)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class RecorderTests(unittest.TestCase):
    """The perf recorder helpers against a fake `sudo` that logs what it is asked."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.run_dir = self.root / "run"
        self.run_dir.mkdir()
        write_executable(
            self.bin / "sudo",
            f"#!{BASH}\n"
            f"printf '%s\\n' \"$*\" >>'{self.root}/sudo.log'\n"
            'shift  # -n\n'
            'case " $* " in *" -- true "*) exit 0 ;; esac  # a recorded command finishes at once\n'
            'case "$1 $2" in\n'
            f'"perf record") [[ -n "${{FAKE_PERF_EXITS:-}}" ]] && {{ echo "perf: cannot attach" >&2; exit 1; }}; exec sleep 30 ;;\n'
            f'"perf script") echo "freminal 7 100.000001: syscalls:sys_exit_read: 0x1" ;;\n'
            '"rm -f") shift 2; rm -f "$@" ;;\n'
            "esac\n",
        )

    def run_shell(self, body: str, **env: str) -> subprocess.CompletedProcess:
        environment = dict(os.environ)
        environment["PATH"] = f"{self.bin}:{environment['PATH']}"
        environment.update(env)
        script = f"source '{RUN_MATRIX}'\n{textwrap.dedent(body)}"
        return subprocess.run(
            [BASH or "bash", "-c", script], capture_output=True, text=True, env=environment, cwd=self.root, timeout=60, check=False
        )

    def sudo_log(self) -> list[str]:
        path = self.root / "sudo.log"
        return path.read_text(encoding="utf-8").splitlines() if path.exists() else []

    def test_the_recorder_watches_the_pid_for_small_reads_on_the_monotonic_clock(self) -> None:
        result = self.run_shell(
            f"latency_recorder_start '{self.run_dir}' 4242 && latency_recorder_stop '{self.run_dir}'"
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        record = next(line for line in self.sudo_log() if "perf record" in line)
        for expected in (
            "-n perf record",
            "-k CLOCK_MONOTONIC",
            "-e syscalls:sys_exit_read",
            "--filter ret > 0 && ret < 8",
            "-p 4242",
            f"-o {self.run_dir}/reads.data",
        ):
            self.assertIn(expected, record)

    def test_stopping_writes_the_script_text_and_clears_the_collector(self) -> None:
        result = self.run_shell(
            f"""
            latency_recorder_start '{self.run_dir}' 4242
            latency_recorder_stop '{self.run_dir}'
            echo "collectors=${{#COLLECTOR_PIDS[@]}} recorder=[${{LATENCY_RECORDER_PID}}]"
            """
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("collectors=0 recorder=[]", result.stdout)
        self.assertIn("syscalls:sys_exit_read: 0x1", (self.run_dir / "reads.txt").read_text(encoding="utf-8"))
        script = next(line for line in self.sudo_log() if "perf script" in line)
        self.assertIn("-F comm,tid,time,event,trace", script)

    def test_the_recorder_is_registered_so_an_abort_stops_it(self) -> None:
        result = self.run_shell(
            f"""
            latency_recorder_start '{self.run_dir}' 4242
            echo "registered=${{#COLLECTOR_PIDS[@]}}"
            cleanup
            """
        )
        self.assertIn("registered=1", result.stdout)

    def test_a_recorder_that_dies_before_the_keys_fails_the_window(self) -> None:
        result = self.run_shell(f"latency_recorder_start '{self.run_dir}' 4242", FAKE_PERF_EXITS="1")
        self.assertEqual(result.returncode, 1)
        self.assertIn("perf record exited before the keys were typed", result.stderr)

    def test_the_preflight_records_a_trivial_command_and_removes_its_data(self) -> None:
        result = self.run_shell(f"latency_preflight '{self.run_dir}'")
        self.assertEqual(result.returncode, 0, result.stderr)
        log = self.sudo_log()
        self.assertTrue(any("-k CLOCK_MONOTONIC" in line and line.endswith("-- true") for line in log), log)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class LatencyPassTests(unittest.TestCase):
    """run_latency end to end with the window, typing and compositor stubbed out:
    the stub typing step appends synthetic key and commit lines to the log the
    runner then parses."""

    LATENCY_US = {"freminal": 8000, "wezterm": 5000, "ghostty": 6000}

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.work = self.root / "work"
        self.work.mkdir()
        self.out = self.root / "out"
        (self.root / "append_keys.py").write_text(
            textwrap.dedent(
                """\
                import sys
                log, count, latency_us, drop, reads = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]), sys.argv[5]
                lines = []
                read_lines = []
                for i in range(count - drop):
                    t = 10_000_000 + i * 150_000
                    press = t
                    commit = t + latency_us
                    def stamp(us):
                        s, u = divmod(us, 1_000_000)
                        return "[%02d:%02d:%02d.%06d]" % (s // 3600 % 24, s // 60 % 60, s % 60, u)
                    lines.append("%s wl_keyboard#47.key(1, %d, 30, 1)" % (stamp(press), press // 1000))
                    read_lines.append("freminal 4100 %d.%06d: syscalls:sys_exit_read: 0x1" % divmod(press + 2000, 1_000_000))
                    lines.append("%s  -> wl_surface#33.attach(wl_buffer#60, 0, 0)" % stamp(commit - 30))
                    lines.append("%s  -> wl_surface#33.commit()" % stamp(commit))
                open(log, "a").write("\\n".join(lines) + "\\n")
                open(reads, "w").write("\\n".join(read_lines) + "\\n")
                """
            ),
            encoding="utf-8",
        )

    def run_pass(self, flags: str = "", **env: str) -> subprocess.CompletedProcess:
        latency = json.dumps(self.LATENCY_US)
        script = f"""
        source '{RUN_MATRIX}'
        ASSUME_READY=true
        window_guards() {{ :; }}
        interaction_notice() {{ :; }}
        record_metadata() {{ :; }}
        verify_series_geometry() {{ :; }}
        verify_grid() {{ :; }}
        verify_grid_stable() {{ :; }}
        verify_freminal_renderer() {{ :; }}
        assert_workload_live() {{ :; }}
        parity_terminate_tree() {{ :; }}
        sleep() {{ :; }}
        launch_terminal() {{
            printf '%s %s\\n' "$1" "$PROTOCOL_LOG_MODE" >>'{self.root}/launches'
            printf '[00:00:01.000000]  -> xdg_wm_base#9.get_xdg_surface(new id xdg_surface#20, wl_surface#33)\\n' >"$4/$1.stderr.log"
            printf '[00:00:01.000001]  -> xdg_surface#20.get_toplevel(new id xdg_toplevel#21)\\n' >>"$4/$1.stderr.log"
            LAUNCHED_PID=999 LAUNCHED_SHELL_PID=999
            OWNED_START_TIMES[999]=1
        }}
        parity_latency_keys() {{
            local terminal=${{FRAME_LOG##*/}}
            terminal=${{terminal%%.*}}
            local latency
            latency=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])[sys.argv[2]])' '{latency}' "$terminal")
            python3 '{self.root}/append_keys.py' "$FRAME_LOG" "$1" "$latency" "${{DROP_KEYS:-0}}" "$FRAME_RUN_DIR/reads.txt"
        }}
        latency_preflight() {{ :; }}
        latency_recorder_start() {{ :; }}
        latency_recorder_stop() {{ :; }}
        latency_clock_sample() {{ echo "0,0" >>"$1"; }}
        run_latency '{self.out}' {flags}
        """
        environment = dict(os.environ)
        environment.update(env)
        return subprocess.run(
            [BASH or "bash", "-c", textwrap.dedent(script)],
            capture_output=True,
            text=True,
            env=environment,
            cwd=self.work,
            timeout=120,
            check=False,
        )

    def samples(self) -> list[list[str]]:
        lines = (self.out / "latency-samples.csv").read_text(encoding="utf-8").splitlines()
        return [line.split(",") for line in lines]

    def test_one_row_per_key_per_window_with_the_terminals_own_latency(self) -> None:
        result = self.run_pass(PARITY_LATENCY_REPEATS="2", PARITY_LATENCY_KEYS="4")
        self.assertEqual(result.returncode, 0, result.stderr)
        rows = self.samples()
        self.assertEqual(
            rows[0], ["terminal", "repeat", "key_index", "total_ms", "render_ms", "echo_ms", "first_commit_ms"]
        )
        self.assertEqual(len(rows) - 1, 3 * 2 * 4)
        expected = {"freminal": 8.0, "wezterm": 5.0, "ghostty": 6.0}
        for terminal, repeat, index, total, render, echo, first in rows[1:]:
            self.assertEqual(
                (float(total), float(render), float(echo), float(first)),
                (expected[terminal], expected[terminal] - 2.0, 2.0, expected[terminal]),
            )
            self.assertIn(index, {"1", "2", "3", "4"})
            self.assertIn(repeat, {"1", "2"})

    def test_terminals_rotate_between_repeats_and_run_with_the_protocol_log_on(self) -> None:
        self.run_pass(PARITY_LATENCY_REPEATS="3", PARITY_LATENCY_KEYS="2")
        launches = (self.root / "launches").read_text(encoding="utf-8").splitlines()
        self.assertEqual([line.split()[0] for line in launches[:3]], ["freminal", "wezterm", "ghostty"])
        self.assertEqual([line.split()[0] for line in launches[3:6]], ["wezterm", "ghostty", "freminal"])
        self.assertEqual([line.split()[0] for line in launches[6:9]], ["ghostty", "freminal", "wezterm"])
        self.assertTrue(all(line.split()[1] == "wayland" for line in launches))

    def test_the_summary_is_printed_and_saved(self) -> None:
        result = self.run_pass(PARITY_LATENCY_REPEATS="1", PARITY_LATENCY_KEYS="5")
        self.assertEqual(result.returncode, 0, result.stderr)
        saved = (self.out / "latency-summary.txt").read_text(encoding="utf-8")
        self.assertIn(saved, result.stdout)
        total = saved.split("render:")[0]
        freminal = next(line for line in total.splitlines() if line.startswith("freminal"))
        self.assertEqual(freminal.split()[1:5], ["5", "0", "8.00", "8.00"])  # n, missed, median, p90
        echo = saved.split("echo:")[1].split("first_commit:")[0]
        self.assertEqual(next(l for l in echo.splitlines() if l.startswith("freminal")).split()[3], "2.00")
        self.assertIn("Parity raw results", result.stdout)

    def test_a_window_where_not_every_key_arrived_fails_the_pass(self) -> None:
        result = self.run_pass(PARITY_LATENCY_REPEATS="1", PARITY_LATENCY_KEYS="5", DROP_KEYS="2")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("expected 5 distinct key presses, found 3", result.stderr)

    def test_the_knobs_are_validated_before_any_window(self) -> None:
        for name, value in (
            ("PARITY_LATENCY_REPEATS", "0"),
            ("PARITY_LATENCY_KEYS", "x"),
            ("PARITY_LATENCY_INTERVAL_MS", "-5"),
        ):
            with self.subTest(name=name):
                result = self.run_pass(**{name: value})
                self.assertEqual(result.returncode, 2)
                self.assertIn("must be positive integers", result.stderr)
        self.assertFalse((self.root / "launches").exists())

    def test_defaults_are_three_windows_per_terminal_and_sixty_keys(self) -> None:
        result = self.run_pass()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len((self.root / "launches").read_text(encoding="utf-8").splitlines()), 9)
        self.assertEqual(len(self.samples()) - 1, 9 * 60)


if __name__ == "__main__":
    unittest.main()
