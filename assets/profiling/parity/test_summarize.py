#!/usr/bin/env python3
"""Deterministic tests for summarize.py.

Run with: python3 -m unittest assets/profiling/parity/test_summarize.py
(or `python3 test_summarize.py` from this directory).
"""

from __future__ import annotations

import io
import random
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import summarize

WALL_SECONDS = 20.0


def sample(
    repeat: int, workload: str, terminal: str, ms_per_second: float
) -> summarize.Sample:
    """A sample whose task-clock rate is exactly `ms_per_second`."""
    return summarize.Sample(
        repeat=repeat,
        workload=workload,
        terminal=terminal,
        wall_seconds=WALL_SECONDS,
        task_clock_ms=ms_per_second * WALL_SECONDS,
    )


def series(
    workload: str, freminal: list[float], wezterm: list[float], ghostty: list[float]
) -> list[summarize.Sample]:
    samples: list[summarize.Sample] = []
    for terminal, values in (
        ("freminal", freminal),
        ("wezterm", wezterm),
        ("ghostty", ghostty),
    ):
        samples.extend(
            sample(repeat, workload, terminal, value)
            for repeat, value in enumerate(values, start=1)
        )
    return samples


def only(results: list[dict[str, object]]) -> dict[str, object]:
    assert len(results) == 1
    return results[0]


class PairedDeltaTests(unittest.TestCase):
    def test_delta_is_freminal_minus_peer_paired_by_repeat(self) -> None:
        # Pairing by repeat matters: the unpaired medians (10 and 8) would give
        # 2.0, but the paired deltas are [5, 0, 1] whose median is 1.0.
        result = only(
            summarize.summarize(
                series(
                    "w",
                    freminal=[12.0, 10.0, 9.0],
                    wezterm=[7.0, 10.0, 8.0],
                    ghostty=[1.0, 1.0, 1.0],
                ),
                expected_repeats=3,
            )
        )
        self.assertEqual(result["peer"], "wezterm")
        self.assertEqual(result["n_pairs"], 3)
        self.assertAlmostEqual(result["median_delta_ms_per_second"], 1.0)
        # Resampling three values can only return values from the data, so the
        # bounds are the extreme paired deltas.
        self.assertAlmostEqual(result["ci95_low"], 0.0)
        self.assertAlmostEqual(result["ci95_high"], 5.0)

    def test_pairing_ignores_row_order(self) -> None:
        forward = series("w", [5.0, 6.0, 9.0], [4.0, 4.0, 4.0], [1.0, 1.0, 1.0])
        shuffled = list(reversed(forward))
        self.assertEqual(
            summarize.summarize(forward, 3), summarize.summarize(shuffled, 3)
        )

    def test_negative_delta_is_reported_negative(self) -> None:
        result = only(
            summarize.summarize(
                series("w", [1.0] * 3, [3.0] * 3, [2.0] * 3), expected_repeats=3
            )
        )
        self.assertAlmostEqual(result["median_delta_ms_per_second"], -2.0)


class SlowerPeerSelectionTests(unittest.TestCase):
    def test_peer_is_the_one_with_the_higher_median_rate(self) -> None:
        result = only(
            summarize.summarize(
                series(
                    "w",
                    freminal=[10.0] * 3,
                    wezterm=[4.0] * 3,
                    ghostty=[6.0] * 3,
                ),
                expected_repeats=3,
            )
        )
        self.assertEqual(result["peer"], "ghostty")
        self.assertAlmostEqual(result["median_delta_ms_per_second"], 4.0)

    def test_selection_uses_the_median_not_the_mean(self) -> None:
        # wezterm has the higher mean (one outlier) but the lower median.
        result = only(
            summarize.summarize(
                series(
                    "w",
                    freminal=[10.0] * 3,
                    wezterm=[1.0, 1.0, 100.0],
                    ghostty=[5.0, 5.0, 5.0],
                ),
                expected_repeats=3,
            )
        )
        self.assertEqual(result["peer"], "ghostty")

    def test_peer_is_chosen_per_workload(self) -> None:
        samples = series("a", [9.0] * 3, [8.0] * 3, [1.0] * 3) + series(
            "b", [9.0] * 3, [1.0] * 3, [8.0] * 3
        )
        peers = {r["workload"]: r["peer"] for r in summarize.summarize(samples, 3)}
        self.assertEqual(peers, {"a": "wezterm", "b": "ghostty"})


class BootstrapTests(unittest.TestCase):
    def test_seed_is_125(self) -> None:
        self.assertEqual(summarize.BOOTSTRAP_SEED, 125)
        self.assertEqual(summarize.BOOTSTRAP_RESAMPLES, 10_000)

    def test_golden_intervals(self) -> None:
        # Pinned outputs of the seed-125, 10,000-resample bootstrap. A change
        # here means the statistic or its RNG stream changed, which silently
        # changes every past and future verdict.
        self.assertEqual(
            summarize.bootstrap_median_interval([1.0, 2.0, 4.0, 8.0, 16.0]),
            (1.0, 16.0),
        )
        self.assertEqual(
            summarize.bootstrap_median_interval([0.2, 0.9, 1.4]), (0.2, 1.4)
        )
        self.assertEqual(
            summarize.bootstrap_median_interval([0.5, 0.7, 0.6, 0.9, 1.1, 0.4, 0.8]),
            (0.5, 0.9),
        )

    def test_repeatable_and_independent_of_global_random_state(self) -> None:
        values = [0.5, 0.7, 0.6, 0.9, 1.1, 0.4, 0.8]
        random.seed(1)
        first = summarize.bootstrap_median_interval(values)
        random.seed(2)
        random.random()
        second = summarize.bootstrap_median_interval(values)
        self.assertEqual(first, second)

    def test_constant_deltas_collapse_to_a_point(self) -> None:
        self.assertEqual(summarize.bootstrap_median_interval([0.7] * 5), (0.7, 0.7))

    def test_interval_stays_inside_the_data_and_brackets_the_median(self) -> None:
        values = [0.3, 2.5, 1.1, 0.9, 4.0, 1.7, 2.2]
        low, high = summarize.bootstrap_median_interval(values)
        self.assertGreaterEqual(low, min(values))
        self.assertLessEqual(high, max(values))
        self.assertLessEqual(low, sorted(values)[len(values) // 2])
        self.assertGreaterEqual(high, sorted(values)[len(values) // 2])


class MaterialRuleTests(unittest.TestCase):
    """material = (interval low > 0) and (median delta >= 0.5 ms/s)."""

    def material(self, deltas: list[float]) -> bool:
        peer = [10.0] * len(deltas)
        freminal = [10.0 + d for d in deltas]
        result = only(
            summarize.summarize(
                series("w", freminal, peer, [0.0] * len(deltas)),
                expected_repeats=len(deltas),
            )
        )
        return bool(result["material"])

    def test_floor_is_half_a_millisecond_per_second(self) -> None:
        self.assertEqual(summarize.MATERIAL_FLOOR_MS_PER_SECOND, 0.5)

    def test_clear_positive_gap_above_floor_is_material(self) -> None:
        self.assertTrue(self.material([0.6] * 7))

    def test_exactly_at_the_floor_is_material(self) -> None:
        self.assertTrue(self.material([0.5] * 7))

    def test_positive_but_below_floor_is_not_material(self) -> None:
        self.assertFalse(self.material([0.4] * 7))

    def test_interval_touching_zero_is_not_material(self) -> None:
        # Median is 1.0 (above the floor) but three of seven pairs are 0.0, so
        # resampled medians reach 0.0 and the interval low bound is not
        # strictly above zero.
        self.assertFalse(self.material([0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]))

    def test_interval_spanning_zero_is_not_material(self) -> None:
        self.assertFalse(self.material([-1.0, -0.5, 0.2, 1.0, 1.5, 2.0, 2.5]))

    def test_freminal_materially_faster_is_not_flagged(self) -> None:
        self.assertFalse(self.material([-3.0] * 7))


class IntervalLabelTests(unittest.TestCase):
    def results(self, repeats: int) -> dict[str, object]:
        return only(
            summarize.summarize(
                series("w", [11.0] * repeats, [10.0] * repeats, [1.0] * repeats),
                expected_repeats=repeats,
            )
        )

    def test_screen_sized_samples_are_a_range(self) -> None:
        result = self.results(3)
        self.assertEqual(result["interval_kind"], "range")
        line = summarize.format_result(result)
        self.assertIn("range=[", line)
        self.assertNotIn("ci95=[", line)
        self.assertIn("n=3", line)

    def test_four_samples_are_still_a_range(self) -> None:
        self.assertEqual(self.results(4)["interval_kind"], "range")

    def test_five_or_more_samples_are_a_ci95(self) -> None:
        for repeats in (5, 7):
            result = self.results(repeats)
            self.assertEqual(result["interval_kind"], "ci95")
            line = summarize.format_result(result)
            self.assertIn("ci95=[", line)
            self.assertNotIn("range=[", line)

    def test_machine_readable_field_names_are_stable(self) -> None:
        self.assertEqual(
            set(self.results(3)),
            {
                "workload",
                "peer",
                "n_pairs",
                "median_delta_ms_per_second",
                "interval_kind",
                "ci95_low",
                "ci95_high",
                "material",
            },
        )

    def test_material_screen_result_is_flagged_as_screen_only(self) -> None:
        line = summarize.format_result(self.results(3))
        self.assertIn("material=True", line)
        self.assertIn("screen only", line)
        self.assertNotIn("screen only", summarize.format_result(self.results(7)))


class ValidationTests(unittest.TestCase):
    def test_wrong_repeat_count_is_rejected(self) -> None:
        with self.assertRaisesRegex(ValueError, "freminal has 3 repeats, expected 7"):
            summarize.summarize(series("w", [1.0] * 3, [1.0] * 3, [1.0] * 3), 7)

    def test_short_terminal_that_is_not_the_peer_is_rejected(self) -> None:
        # ghostty is the faster terminal, so wezterm is the chosen peer; the
        # old Freminal/peer-only check never looked at ghostty's short series.
        with self.assertRaisesRegex(ValueError, "ghostty has 2 repeats, expected 3"):
            summarize.summarize(
                series("w", [9.0] * 3, [8.0] * 3, [1.0] * 2), expected_repeats=3
            )

    def test_short_peer_terminal_is_rejected(self) -> None:
        with self.assertRaisesRegex(ValueError, "wezterm has 2 repeats, expected 3"):
            summarize.summarize(
                series("w", [9.0] * 3, [8.0] * 2, [1.0] * 3), expected_repeats=3
            )

    def test_extra_repeats_on_one_terminal_are_rejected(self) -> None:
        with self.assertRaisesRegex(ValueError, "ghostty has 4 repeats, expected 3"):
            summarize.summarize(
                series("w", [9.0] * 3, [8.0] * 3, [1.0] * 4), expected_repeats=3
            )

    def test_right_count_but_different_repeat_ids_is_rejected(self) -> None:
        samples = [
            s
            for s in series("w", [9.0] * 3, [8.0] * 3, [1.0] * 3)
            if not (s.terminal == "ghostty" and s.repeat == 3)
        ]
        samples.append(sample(4, "w", "ghostty", 1.0))
        with self.assertRaisesRegex(ValueError, "repeat IDs differ"):
            summarize.summarize(samples, expected_repeats=3)

    def test_validation_is_per_workload(self) -> None:
        samples = series("a", [9.0] * 3, [8.0] * 3, [1.0] * 3) + series(
            "b", [9.0] * 3, [8.0] * 3, [1.0] * 2
        )
        with self.assertRaisesRegex(ValueError, "^b: ghostty has 2 repeats"):
            summarize.summarize(samples, expected_repeats=3)

    def test_missing_terminal_is_rejected(self) -> None:
        samples = [
            s
            for s in series("w", [1.0] * 3, [1.0] * 3, [1.0] * 3)
            if s.terminal != "ghostty"
        ]
        with self.assertRaisesRegex(ValueError, "missing terminals"):
            summarize.summarize(samples, 3)

    def test_duplicate_sample_is_rejected(self) -> None:
        samples = series("w", [1.0] * 3, [1.0] * 3, [1.0] * 3)
        samples.append(sample(1, "w", "freminal", 2.0))
        with self.assertRaisesRegex(ValueError, "duplicate sample"):
            summarize.summarize(samples, 3)


class CsvCompatibilityTests(unittest.TestCase):
    HEADER = (
        "repeat,workload,terminal,wall_seconds,task_clock_ms,user_task_clock_ms,"
        "kernel_task_clock_ms,cycles,instructions,context_switches,wakeups,"
        "gpu_gfx_ns,grid_rows,grid_cols,gpu_status,exited_tids"
    )

    def test_extra_capture_columns_and_blank_gpu_cell_are_accepted(self) -> None:
        rows = [
            # repeat,workload,terminal,wall,task_clock, user,kernel,cycles,instr,
            # switches,wakeups,gpu,rows,cols,gpu_status,exited_tids
            "1,idle-blink,freminal,20,400,300,100,1,2,3,4,,31,124,unavailable,0",
            "1,idle-blink,wezterm,20,200,150,50,1,2,3,4,12345,31,120,available,2",
            "1,idle-blink,ghostty,20,100,75,25,1,2,3,4,999,30,119,available,1",
        ]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "samples.csv"
            path.write_text("\n".join([self.HEADER, *rows]) + "\n", encoding="utf-8")
            samples = summarize.read_samples(path)
        self.assertEqual(len(samples), 3)
        by_terminal = {s.terminal: s.task_clock_ms_per_second for s in samples}
        self.assertEqual(
            by_terminal, {"freminal": 20.0, "wezterm": 10.0, "ghostty": 5.0}
        )
        result = only(summarize.summarize(samples, expected_repeats=1))
        self.assertEqual(result["peer"], "wezterm")
        self.assertAlmostEqual(result["median_delta_ms_per_second"], 10.0)


CAPTURE_HEADER = CsvCompatibilityTests.HEADER
FRAMES_HEADER = (
    "workload,terminal,wall_seconds,toplevel_commits,toplevel_buffer_commits,"
    "frame_callbacks,all_commits"
)


def capture_row(
    repeat: int,
    workload: str,
    terminal: str,
    task_clock: float,
    user: str = "",
    kernel: str = "",
    wakeups: str = "",
    wall: float = 30.0,
) -> str:
    """One capture CSV row; `user`, `kernel` and `wakeups` may be blank."""
    return (
        f"{repeat},{workload},{terminal},{wall},{task_clock},{user},{kernel},"
        f"1,2,3,{wakeups},,31,124,available,0"
    )


def write_csv(directory: str, name: str, header: str, rows: list[str]) -> Path:
    path = Path(directory) / name
    path.write_text("\n".join([header, *rows]) + "\n", encoding="utf-8")
    return path


def frame_count(
    workload: str,
    terminal: str,
    wall: float,
    commits: int,
    buffer_commits: int,
) -> summarize.FrameCount:
    return summarize.FrameCount(
        workload=workload,
        terminal=terminal,
        wall_seconds=wall,
        toplevel_commits=commits,
        toplevel_buffer_commits=buffer_commits,
        frame_callbacks=0,
        all_commits=commits,
    )


class OptionalColumnTests(unittest.TestCase):
    def test_optional_float_treats_blank_missing_and_perf_markers_as_none(self) -> None:
        row = {"a": "", "b": "  ", "c": "<not counted>", "d": "<not supported>", "e": "7.5"}
        self.assertIsNone(summarize.optional_float(row, "a"))
        self.assertIsNone(summarize.optional_float(row, "b"))
        self.assertIsNone(summarize.optional_float(row, "c"))
        self.assertIsNone(summarize.optional_float(row, "d"))
        self.assertIsNone(summarize.optional_float(row, "absent"))
        self.assertEqual(summarize.optional_float(row, "e"), 7.5)

    def test_blank_optional_fields_read_as_none_and_values_as_floats(self) -> None:
        rows = [
            capture_row(1, "w", "freminal", 600, user="450", kernel="150", wakeups="90"),
            capture_row(1, "w", "wezterm", 300),
        ]
        with tempfile.TemporaryDirectory() as directory:
            samples = summarize.read_samples(
                write_csv(directory, "s.csv", CAPTURE_HEADER, rows)
            )
        by_terminal = {s.terminal: s for s in samples}
        self.assertEqual(by_terminal["freminal"].user_task_clock_ms, 450.0)
        self.assertEqual(by_terminal["freminal"].kernel_task_clock_ms, 150.0)
        self.assertEqual(by_terminal["freminal"].wakeups, 90.0)
        self.assertIsNone(by_terminal["wezterm"].user_task_clock_ms)
        self.assertIsNone(by_terminal["wezterm"].kernel_task_clock_ms)
        self.assertIsNone(by_terminal["wezterm"].wakeups)

    def test_a_csv_without_the_optional_columns_still_reads(self) -> None:
        header = "repeat,workload,terminal,wall_seconds,task_clock_ms"
        with tempfile.TemporaryDirectory() as directory:
            samples = summarize.read_samples(
                write_csv(directory, "s.csv", header, ["1,w,freminal,20,400"])
            )
        self.assertEqual(len(samples), 1)
        self.assertIsNone(samples[0].wakeups)


def steady_samples(
    workload: str,
    terminal: str,
    task_clock: list[float],
    user: list[float | None] | None = None,
    kernel: list[float | None] | None = None,
    wakeups: list[float | None] | None = None,
    grids: list[tuple[int, int] | None] | None = None,
) -> list[summarize.Sample]:
    """Samples over a 30 s interval, one per repeat."""
    return [
        summarize.Sample(
            repeat=index,
            workload=workload,
            terminal=terminal,
            wall_seconds=30.0,
            task_clock_ms=value,
            user_task_clock_ms=user[index - 1] if user else None,
            kernel_task_clock_ms=kernel[index - 1] if kernel else None,
            wakeups=wakeups[index - 1] if wakeups else None,
            grid_rows=grids[index - 1][0] if grids and grids[index - 1] else None,
            grid_cols=grids[index - 1][1] if grids and grids[index - 1] else None,
        )
        for index, value in enumerate(task_clock, start=1)
    ]


def row_for(rows: list[dict[str, object]], workload: str, terminal: str) -> dict[str, object]:
    (row,) = [r for r in rows if r["workload"] == workload and r["terminal"] == terminal]
    return row


class SteadyRowTests(unittest.TestCase):
    def test_medians_are_taken_across_repeats_per_wall_second(self) -> None:
        samples = steady_samples(
            "spinner",
            "freminal",
            task_clock=[300.0, 900.0, 600.0],
            user=[150.0, 600.0, 300.0],
            kernel=[60.0, 90.0, 30.0],
            wakeups=[30.0, 300.0, 60.0],
        )
        row = row_for(summarize.steady_rows(samples, []), "spinner", "freminal")
        self.assertAlmostEqual(row["cpu_ms_per_second"], 20.0)
        self.assertAlmostEqual(row["user_ms_per_second"], 10.0)
        self.assertAlmostEqual(row["system_ms_per_second"], 2.0)
        self.assertAlmostEqual(row["wakeups_per_second"], 2.0)

    def test_blank_cells_are_skipped_in_the_median_not_counted_as_zero(self) -> None:
        samples = steady_samples(
            "w",
            "freminal",
            task_clock=[300.0, 300.0, 300.0],
            user=[None, 300.0, 600.0],
            wakeups=[None, None, 90.0],
        )
        row = row_for(summarize.steady_rows(samples, []), "w", "freminal")
        # Median of the two present values (10 and 20 ms/s), not of 0, 10, 20.
        self.assertAlmostEqual(row["user_ms_per_second"], 15.0)
        self.assertAlmostEqual(row["wakeups_per_second"], 3.0)

    def test_a_metric_blank_in_every_repeat_is_none(self) -> None:
        samples = steady_samples("w", "freminal", task_clock=[300.0] * 3)
        row = row_for(summarize.steady_rows(samples, []), "w", "freminal")
        self.assertIsNone(row["user_ms_per_second"])
        self.assertIsNone(row["system_ms_per_second"])
        self.assertIsNone(row["wakeups_per_second"])

    def test_frames_join_by_workload_and_terminal(self) -> None:
        samples = steady_samples("w", "freminal", [300.0] * 3) + steady_samples(
            "w", "wezterm", [300.0] * 3
        )
        frames = [
            frame_count("w", "freminal", 30.0, commits=330, buffer_commits=300),
            frame_count("w", "wezterm", 30.0, commits=60, buffer_commits=60),
        ]
        rows = summarize.steady_rows(samples, frames)
        self.assertAlmostEqual(row_for(rows, "w", "freminal")["frames_per_second"], 10.0)
        self.assertAlmostEqual(row_for(rows, "w", "freminal")["commits_per_second"], 11.0)
        self.assertAlmostEqual(row_for(rows, "w", "wezterm")["frames_per_second"], 2.0)
        self.assertAlmostEqual(row_for(rows, "w", "wezterm")["commits_per_second"], 2.0)

    def test_frames_are_none_when_the_frame_pass_has_no_row(self) -> None:
        samples = steady_samples("a", "freminal", [300.0] * 3) + steady_samples(
            "b", "freminal", [300.0] * 3
        )
        frames = [frame_count("a", "freminal", 30.0, commits=30, buffer_commits=30)]
        rows = summarize.steady_rows(samples, frames)
        self.assertAlmostEqual(row_for(rows, "a", "freminal")["frames_per_second"], 1.0)
        self.assertIsNone(row_for(rows, "b", "freminal")["frames_per_second"])
        self.assertIsNone(row_for(rows, "b", "freminal")["commits_per_second"])

    def test_rows_are_ordered_by_sorted_workload_then_terminal_order(self) -> None:
        samples = []
        for workload in ("watch", "btop-default"):
            for terminal in ("ghostty", "freminal", "wezterm"):
                samples += steady_samples(workload, terminal, [30.0])
        order = [(r["workload"], r["terminal"]) for r in summarize.steady_rows(samples, [])]
        self.assertEqual(
            order,
            [
                ("btop-default", "freminal"),
                ("btop-default", "wezterm"),
                ("btop-default", "ghostty"),
                ("watch", "freminal"),
                ("watch", "wezterm"),
                ("watch", "ghostty"),
            ],
        )

    def test_frames_csv_round_trips(self) -> None:
        rows = ["spinner,freminal,30.012,330,300,300,331"]
        with tempfile.TemporaryDirectory() as directory:
            counts = summarize.read_frames(
                write_csv(directory, "f.csv", FRAMES_HEADER, rows)
            )
        self.assertEqual(
            counts,
            [
                summarize.FrameCount(
                    workload="spinner",
                    terminal="freminal",
                    wall_seconds=30.012,
                    toplevel_commits=330,
                    toplevel_buffer_commits=300,
                    frame_callbacks=300,
                    all_commits=331,
                )
            ],
        )


class GridTests(unittest.TestCase):
    def row(self, grids: list[tuple[int, int] | None]) -> dict[str, object]:
        samples = steady_samples("w", "ghostty", [300.0] * len(grids), grids=grids)
        return row_for(summarize.steady_rows(samples, []), "w", "ghostty")

    def test_identical_grids_show_rows_by_cols_and_the_cell_count(self) -> None:
        row = self.row([(31, 139)] * 3)
        self.assertEqual(row["grid"], "31x139")
        self.assertEqual(row["cells"], 31 * 139)

    def test_differing_grids_are_mixed_with_the_median_cell_count(self) -> None:
        row = self.row([(31, 139), (29, 137), (31, 139)])
        self.assertEqual(row["grid"], "mixed")
        self.assertEqual(row["cells"], 31 * 139)

    def test_a_grid_recorded_in_only_some_repeats_ignores_the_blank_ones(self) -> None:
        row = self.row([None, (29, 123), (29, 123)])
        self.assertEqual(row["grid"], "29x123")
        self.assertEqual(row["cells"], 29 * 123)

    def test_no_recorded_grid_is_na(self) -> None:
        row = self.row([None, None])
        self.assertEqual(row["grid"], "n/a")
        self.assertIsNone(row["cells"])

    def test_grid_columns_are_read_from_the_capture_csv(self) -> None:
        rows = [
            capture_row(1, "w", "freminal", 600),
            capture_row(1, "w", "wezterm", 300).replace(",31,124,", ",29,137,"),
            capture_row(1, "w", "ghostty", 150).replace(",31,124,", ",,,"),
        ]
        with tempfile.TemporaryDirectory() as directory:
            samples = summarize.read_samples(
                write_csv(directory, "s.csv", CAPTURE_HEADER, rows)
            )
        by_terminal = {s.terminal: (s.grid_rows, s.grid_cols) for s in samples}
        self.assertEqual(
            by_terminal,
            {"freminal": (31, 124), "wezterm": (29, 137), "ghostty": (None, None)},
        )

    def per_kcell(self, task_clock: list[float], grids: list[tuple[int, int] | None]):
        samples = steady_samples("w", "ghostty", task_clock, grids=grids)
        return row_for(summarize.steady_rows(samples, []), "w", "ghostty")[
            "cpu_ms_per_second_per_kilocell"
        ]

    def test_cpu_per_kilocell_divides_the_rate_by_the_cell_count(self) -> None:
        # 300 ms over 30 s is 10 ms/s; 10 / 4000 cells * 1000 = 2.5.
        self.assertAlmostEqual(
            self.per_kcell([300.0] * 3, [(40, 100)] * 3), 2.5
        )

    def test_cpu_per_kilocell_is_normalised_per_repeat_when_the_grid_is_mixed(
        self,
    ) -> None:
        # Repeat rates 10, 10, 20 ms/s over 4000, 2000, 4000 cells give
        # 2.5, 5.0 and 5.0 per kcell; the median is 5.0. Normalising the median
        # rate by the median cell count would give 10 / 4000 * 1000 = 2.5.
        value = self.per_kcell(
            [300.0, 300.0, 600.0], [(40, 100), (20, 100), (40, 100)]
        )
        self.assertAlmostEqual(value, 5.0)

    def test_cpu_per_kilocell_skips_repeats_with_no_grid(self) -> None:
        self.assertAlmostEqual(
            self.per_kcell([300.0, 300.0], [None, (40, 100)]), 2.5
        )

    def test_cpu_per_kilocell_is_none_without_any_grid(self) -> None:
        self.assertIsNone(self.per_kcell([300.0, 300.0], [None, None]))

    def test_table_shows_each_terminals_own_grid(self) -> None:
        samples = (
            steady_samples("w", "freminal", [30.0], grids=[(29, 123)])
            + steady_samples("w", "wezterm", [30.0], grids=[(29, 137)])
            + steady_samples("w", "ghostty", [30.0], grids=[(31, 139)])
        )
        lines = summarize.format_steady_table(summarize.steady_rows(samples, []))
        self.assertIn("29x123    3567", lines[2])
        self.assertIn("29x137    3973", lines[3])
        self.assertIn("31x139    4309", lines[4])


class SteadyTableFormatTests(unittest.TestCase):
    def test_table_is_fixed_width_with_na_for_missing_metrics(self) -> None:
        samples = steady_samples(
            "spinner",
            "freminal",
            task_clock=[300.0] * 3,
            user=[150.0] * 3,
            kernel=[30.0] * 3,
            wakeups=[60.0] * 3,
            grids=[(29, 123)] * 3,
        ) + steady_samples("spinner", "wezterm", [60.0] * 3)
        frames = [frame_count("spinner", "freminal", 30.0, commits=330, buffer_commits=300)]
        lines = summarize.format_steady_table(summarize.steady_rows(samples, frames))
        self.assertEqual(
            lines,
            [
                "steady table: medians across repeats, per wall-second",
                "workload  terminal       grid   cells     cpu_ms/s    cpu/kcell    user_ms/s  system_ms/s    wakeups/s     frames/s    commits/s",
                "spinner   freminal     29x123    3567       10.000        2.803        5.000        1.000        2.000       10.000       11.000",
                "spinner   wezterm         n/a     n/a        2.000          n/a          n/a          n/a          n/a          n/a          n/a",
            ],
        )


class MainOutputTests(unittest.TestCase):
    ROWS = [
        capture_row(1, "w", "freminal", 600, "450", "150", "90"),
        capture_row(1, "w", "wezterm", 300, "225", "75", "60"),
        capture_row(1, "w", "ghostty", 150, "100", "50", "30"),
    ]

    def run_main(self, *extra: str) -> str:
        with tempfile.TemporaryDirectory() as directory:
            samples = write_csv(directory, "s.csv", CAPTURE_HEADER, self.ROWS)
            arguments = ["summarize.py", "--expected-repeats", "1", str(samples)]
            frames = write_csv(
                directory,
                "f.csv",
                FRAMES_HEADER,
                ["w,freminal,30.0,30,30,30,30", "w,wezterm,30.0,60,60,60,60"],
            )
            if extra:
                arguments += ["--frames", str(frames)]
            out = io.StringIO()
            with mock.patch.object(sys, "argv", arguments), redirect_stdout(out):
                summarize.main()
        return out.getvalue()

    DELTA_LINE = (
        "w: peer=wezterm n=1 delta=10.000000 ms/s range=[10.000000,10.000000] "
        "material=True (screen only: confirm before claiming)\n"
    )

    def test_without_frames_the_output_is_exactly_the_delta_lines(self) -> None:
        self.assertEqual(self.run_main(), self.DELTA_LINE)

    def test_with_frames_the_delta_lines_come_first_then_the_table(self) -> None:
        output = self.run_main("--frames")
        self.assertTrue(output.startswith(self.DELTA_LINE))
        table = output[len(self.DELTA_LINE) :].splitlines()
        self.assertEqual(table[0], "steady table: medians across repeats, per wall-second")
        self.assertEqual(len(table), 2 + 3)
        self.assertTrue(table[2].startswith("w         freminal"))
        self.assertTrue(table[4].startswith("w         ghostty"))
        # ghostty has no frame-pass row in this fixture: n/a, not zero.
        self.assertTrue(table[4].rstrip().endswith("n/a"))


if __name__ == "__main__":
    unittest.main()
