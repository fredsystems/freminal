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
    DEFAULT_SET = frozenset(("freminal", "wezterm", "ghostty"))

    def test_a_capture_that_lost_a_whole_terminal_is_rejected_when_the_set_is_named(
        self,
    ) -> None:
        samples = [
            s
            for s in series("w", [9.0] * 3, [8.0] * 3, [1.0] * 3)
            if s.terminal != "ghostty"
        ]
        with self.assertRaisesRegex(
            ValueError, r"missing terminals: \['ghostty'\]; unexpected: \[\]"
        ):
            summarize.summarize(samples, 3, self.DEFAULT_SET)
        # Without the expected set the smaller set is accepted, as it always was.
        self.assertTrue(summarize.summarize(samples, 3))

    def test_an_empty_capture_is_rejected_when_a_set_is_named(self) -> None:
        with self.assertRaisesRegex(
            ValueError,
            r"missing terminals: \['freminal', 'ghostty', 'wezterm'\]; unexpected: \[\]",
        ):
            summarize.summarize([], 3, self.DEFAULT_SET)

    def test_an_empty_capture_with_no_named_set_is_still_empty(self) -> None:
        self.assertEqual(summarize.summarize([], 3), [])

    def test_a_terminal_outside_the_named_set_is_rejected(self) -> None:
        samples = series("w", [9.0] * 3, [8.0] * 3, [1.0] * 3)
        with self.assertRaisesRegex(
            ValueError, r"missing terminals: \[\]; unexpected: \['ghostty'\]"
        ):
            summarize.summarize(samples, 3, frozenset(("freminal", "wezterm")))

    def test_the_named_set_that_matches_the_samples_is_accepted(self) -> None:
        samples = series("w", [9.0] * 3, [8.0] * 3, [1.0] * 3)
        self.assertEqual(
            summarize.summarize(samples, 3, self.DEFAULT_SET),
            summarize.summarize(samples, 3),
        )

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
        # The set summarised is the set the samples contain, so a terminal can
        # only be missing from a workload while another workload carries it.
        samples = series("a", [1.0] * 3, [1.0] * 3, [1.0] * 3) + [
            s
            for s in series("b", [1.0] * 3, [1.0] * 3, [1.0] * 3)
            if s.terminal != "ghostty"
        ]
        with self.assertRaisesRegex(ValueError, r"^b: missing terminals: \[.ghostty.\]"):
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

    def test_the_terminals_flag_is_checked_against_the_samples_csv(self) -> None:
        arguments = ["summarize.py", "--expected-repeats", "1"]
        with tempfile.TemporaryDirectory() as directory:
            samples = write_csv(directory, "s.csv", CAPTURE_HEADER, self.ROWS[:2])
            for terminals, outcome in (
                ("freminal wezterm", None),
                ("freminal wezterm ghostty", "missing terminals: \\['ghostty'\\]"),
            ):
                with self.subTest(terminals=terminals):
                    argv = arguments + ["--terminals", terminals, str(samples)]
                    with mock.patch.object(sys, "argv", argv), redirect_stdout(io.StringIO()):
                        if outcome is None:
                            summarize.main()
                        else:
                            with self.assertRaisesRegex(ValueError, outcome):
                                summarize.main()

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


def golden_rows() -> tuple[list[str], list[str]]:
    """A deterministic three-terminal capture and its frame pass, five repeats.

    The deltas vary from repeat to repeat so the bootstrap interval is a real
    interval, and ghostty is the slower peer in both workloads.
    """
    base = {"freminal": 600, "wezterm": 300, "ghostty": 450}
    capture: list[str] = []
    frames: list[str] = []
    for index, workload in enumerate(("btop", "idle-steady")):
        for terminal, cost in base.items():
            for repeat in range(1, 6):
                task_clock = (
                    cost * (index + 1)
                    + repeat * 7
                    + (11 if terminal == "wezterm" and repeat % 2 else 0)
                    + (repeat * repeat % 4) * 3 * (terminal == "freminal")
                    + (repeat % 3) * (terminal == "ghostty")
                )
                capture.append(
                    f"{repeat},{workload},{terminal},30.0,{task_clock},"
                    f"{task_clock * 3 // 4},{task_clock // 4},1,2,3,{task_clock // 2},"
                    ",31,124,available,0"
                )
            count = cost // 10 * (index + 1)
            frames.append(
                f"{workload},{terminal},30.0,{count + 10},{count},{count},{count + 10}"
            )
    return capture, frames


# The output of summarize.py for golden_rows(), captured from the program as it
# was before a second Freminal build could be summarised. The default set's report
# must not change by a byte.
GOLDEN_DELTAS = (
    "btop: peer=ghostty n=5 delta=5.033333 ms/s ci95=[4.933333,5.100000] material=True\n"
    "idle-steady: peer=ghostty n=5 delta=10.033333 ms/s ci95=[9.933333,10.100000] "
    "material=True\n"
)
GOLDEN_TABLE = (
    "steady table: medians across repeats, per wall-second\n"
    "workload     terminal       grid   cells     cpu_ms/s    cpu/kcell    user_ms/s  system_ms/s    wakeups/s     frames/s    commits/s\n"
    "btop         freminal     31x124    3844       20.800        5.411       15.600        5.200       10.400        2.000        2.333\n"
    "btop         wezterm      31x124    3844       10.933        2.844        8.200        2.733        5.467        1.000        1.333\n"
    "btop         ghostty      31x124    3844       15.700        4.084       11.767        3.900        7.833        1.500        1.833\n"
    "idle-steady  freminal     31x124    3844       40.800       10.614       30.600       10.200       20.400        4.000        4.333\n"
    "idle-steady  wezterm      31x124    3844       20.933        5.446       15.700        5.233       10.467        2.000        2.333\n"
    "idle-steady  ghostty      31x124    3844       30.700        7.986       23.000        7.667       15.333        3.000        3.333\n"
)


def run_cli(rows: list[str], frames_rows: list[str] | None, repeats: int) -> str:
    """The text `summarize.py` prints for a samples CSV (and a frames CSV)."""
    with tempfile.TemporaryDirectory() as directory:
        samples = write_csv(directory, "s.csv", CAPTURE_HEADER, rows)
        arguments = ["summarize.py", "--expected-repeats", str(repeats), str(samples)]
        if frames_rows is not None:
            frames = write_csv(directory, "f.csv", FRAMES_HEADER, frames_rows)
            arguments += ["--frames", str(frames)]
        out = io.StringIO()
        with mock.patch.object(sys, "argv", arguments), redirect_stdout(out):
            summarize.main()
    return out.getvalue()


class DefaultSetGoldenTests(unittest.TestCase):
    def test_the_plain_summary_is_unchanged_byte_for_byte(self) -> None:
        capture, _ = golden_rows()
        self.assertEqual(run_cli(capture, None, 5), GOLDEN_DELTAS)

    def test_the_summary_with_the_medians_table_is_unchanged_byte_for_byte(self) -> None:
        capture, frames = golden_rows()
        self.assertEqual(run_cli(capture, frames, 5), GOLDEN_DELTAS + GOLDEN_TABLE)

    def test_the_default_set_gets_no_pair_rows(self) -> None:
        capture, _ = golden_rows()
        output = run_cli(capture, None, 5)
        self.assertNotIn(" vs ", output)
        self.assertNotIn("paired deltas", output)


def series_of(workload: str, values: dict[str, list[float]]) -> list[summarize.Sample]:
    """Samples for any set of terminals; each list is one terminal's repeats."""
    return [
        sample(repeat, workload, terminal, value)
        for terminal, rates in values.items()
        for repeat, value in enumerate(rates, start=1)
    ]


# Three repeats. Paired deltas (first minus second):
#   freminal - freminal-base = [2, 0, 3]   median 2
#   freminal - wezterm       = [5, 0, 1]   median 1
#   freminal - ghostty       = [11, 9, 8]  median 9
#   freminal-base - wezterm  = [3, 0, -2]  median 0
#   freminal-base - ghostty  = [9, 9, 5]   median 9
FOUR = {
    "freminal": [12.0, 10.0, 9.0],
    "freminal-base": [10.0, 10.0, 6.0],
    "wezterm": [7.0, 10.0, 8.0],
    "ghostty": [1.0, 1.0, 1.0],
}


def pair_medians(results: list[dict[str, object]]) -> dict[tuple[str, str], float]:
    return {
        (str(r["subject"]), str(r["reference"])): float(r["median_delta_ms_per_second"])
        for r in results
        if "subject" in r
    }


class FourTerminalTests(unittest.TestCase):
    def test_every_required_pair_is_reported_in_order(self) -> None:
        results = summarize.summarize(series_of("w", FOUR), expected_repeats=3)
        pairs = [(r["subject"], r["reference"]) for r in results if "subject" in r]
        self.assertEqual(
            pairs,
            [
                ("freminal", "freminal-base"),
                ("freminal", "wezterm"),
                ("freminal", "ghostty"),
                ("freminal-base", "wezterm"),
                ("freminal-base", "ghostty"),
            ],
        )

    def test_each_pair_is_the_paired_median_difference(self) -> None:
        results = summarize.summarize(series_of("w", FOUR), expected_repeats=3)
        self.assertEqual(
            pair_medians(results),
            {
                ("freminal", "freminal-base"): 2.0,
                ("freminal", "wezterm"): 1.0,
                ("freminal", "ghostty"): 9.0,
                ("freminal-base", "wezterm"): 0.0,
                ("freminal-base", "ghostty"): 9.0,
            },
        )

    def test_the_worst_peer_row_for_freminal_is_kept(self) -> None:
        results = summarize.summarize(series_of("w", FOUR), expected_repeats=3)
        (row,) = [r for r in results if "peer" in r]
        # wezterm's median (8) is the higher of the two peers'; freminal against
        # it is the existing worst-peer row.
        self.assertEqual(row["peer"], "wezterm")
        self.assertAlmostEqual(row["median_delta_ms_per_second"], 1.0)

    def test_pairs_are_reported_per_workload(self) -> None:
        samples = series_of("a", FOUR) + series_of("b", FOUR)
        results = summarize.summarize(samples, expected_repeats=3)
        self.assertEqual(
            [(r["workload"], r["subject"], r["reference"]) for r in results if "subject" in r][::5],
            [("a", "freminal", "freminal-base"), ("b", "freminal", "freminal-base")],
        )
        self.assertEqual(len(results), 2 * (1 + 5))

    def test_the_report_has_the_worst_peer_rows_then_a_pair_section(self) -> None:
        lines = summarize.format_report(
            summarize.summarize(series_of("w", FOUR), expected_repeats=3)
        )
        self.assertEqual(
            lines[:2],
            [
                (
                    "w: peer=wezterm n=3 delta=1.000000 ms/s "
                    "range=[0.000000,5.000000] material=False"
                ),
                summarize.PAIR_SECTION_HEADER,
            ],
        )
        self.assertEqual(
            lines[2],
            "w: freminal vs freminal-base n=3 delta=2.000000 ms/s "
            "range=[0.000000,3.000000] material=False",
        )
        self.assertEqual(len(lines), 2 + 5)

    def test_the_pair_gate_is_one_sided_like_the_peer_gate(self) -> None:
        # freminal is credibly and materially slower than its base on every
        # repeat, and credibly faster than wezterm, which is not material.
        samples = series_of(
            "w",
            {
                "freminal": [20.0, 21.0, 22.0],
                "freminal-base": [10.0, 10.0, 10.0],
                "wezterm": [30.0, 30.0, 30.0],
                "ghostty": [30.0, 30.0, 30.0],
            },
        )
        by_pair = {
            (r["subject"], r["reference"]): r["material"]
            for r in summarize.summarize(samples, 3)
            if "subject" in r
        }
        self.assertTrue(by_pair[("freminal", "freminal-base")])
        self.assertFalse(by_pair[("freminal", "wezterm")])
        self.assertFalse(by_pair[("freminal-base", "wezterm")])

    def test_a_pair_row_flags_a_material_screen_result_like_a_peer_row(self) -> None:
        samples = series_of(
            "w",
            {
                "freminal": [20.0, 21.0, 22.0],
                "freminal-base": [10.0, 10.0, 10.0],
            },
        )
        (line,) = summarize.format_report(summarize.summarize(samples, 3))[1:]
        self.assertIn("freminal vs freminal-base", line)
        self.assertTrue(line.endswith("material=True (screen only: confirm before claiming)"))

    def test_the_medians_table_widens_its_terminal_column_for_the_base(self) -> None:
        samples = []
        for terminal in FOUR:
            samples += steady_samples("w", terminal, [30.0, 31.0, 32.0])
        lines = summarize.format_steady_table(summarize.steady_rows(samples, []))
        self.assertEqual(lines[1].split()[:3], ["workload", "terminal", "grid"])
        # The terminal column is as wide as the longest name, after the
        # eight-character workload column and its two spaces of padding.
        self.assertEqual(
            [line[10:23] for line in lines[1:]],
            ["terminal     ", "freminal     ", "freminal-base", "wezterm      ", "ghostty      "],
        )
        # The table is still rectangular: the columns line up under the header.
        self.assertEqual({len(line) for line in lines[1:]}, {len(lines[1])})


class TwoTerminalTests(unittest.TestCase):
    def test_the_two_freminal_builds_give_one_pair(self) -> None:
        samples = series_of(
            "w", {"freminal": FOUR["freminal"], "freminal-base": FOUR["freminal-base"]}
        )
        results = summarize.summarize(samples, expected_repeats=3)
        self.assertEqual(pair_medians(results), {("freminal", "freminal-base"): 2.0})
        self.assertEqual(len(results), 1)

    def test_freminal_and_one_peer_give_one_pair_and_no_peer_row(self) -> None:
        samples = series_of(
            "w", {"freminal": FOUR["freminal"], "ghostty": FOUR["ghostty"]}
        )
        results = summarize.summarize(samples, expected_repeats=3)
        self.assertEqual(pair_medians(results), {("freminal", "ghostty"): 9.0})
        self.assertEqual(len(results), 1)

    def test_the_base_and_a_peer_give_one_pair(self) -> None:
        samples = series_of(
            "w", {"freminal-base": FOUR["freminal-base"], "wezterm": FOUR["wezterm"]}
        )
        self.assertEqual(
            pair_medians(summarize.summarize(samples, expected_repeats=3)),
            {("freminal-base", "wezterm"): 0.0},
        )

    def test_both_builds_and_one_peer_give_three_pairs(self) -> None:
        samples = series_of(
            "w",
            {name: FOUR[name] for name in ("freminal", "freminal-base", "wezterm")},
        )
        results = summarize.summarize(samples, expected_repeats=3)
        self.assertEqual(
            sorted(pair_medians(results)),
            [
                ("freminal", "freminal-base"),
                ("freminal", "wezterm"),
                ("freminal-base", "wezterm"),
            ],
        )
        # Only one peer is present, so there is no worst-peer row.
        self.assertFalse([r for r in results if "peer" in r])

    def test_the_cli_prints_one_pair_for_two_terminals(self) -> None:
        rows = [
            capture_row(r, "w", terminal, rate * 30)
            for terminal in ("freminal", "freminal-base")
            for r, rate in enumerate(FOUR[terminal], start=1)
        ]
        self.assertEqual(
            run_cli(rows, None, 3),
            f"{summarize.PAIR_SECTION_HEADER}\n"
            "w: freminal vs freminal-base n=3 delta=2.000000 ms/s "
            "range=[0.000000,3.000000] material=False\n",
        )


class SetValidationTests(unittest.TestCase):
    def test_every_present_terminal_must_carry_the_same_repeat_ids(self) -> None:
        samples = [
            s
            for s in series_of("w", FOUR)
            if not (s.terminal == "freminal-base" and s.repeat == 3)
        ]
        samples.append(sample(4, "w", "freminal-base", 1.0))
        with self.assertRaisesRegex(
            ValueError, "repeat IDs differ: freminal=.1, 2, 3. freminal-base=.1, 2, 4."
        ):
            summarize.summarize(samples, expected_repeats=3)

    def test_a_short_base_is_rejected(self) -> None:
        values = {**FOUR, "freminal-base": FOUR["freminal-base"][:2]}
        with self.assertRaisesRegex(ValueError, "freminal-base has 2 repeats, expected 3"):
            summarize.summarize(series_of("w", values), expected_repeats=3)

    def test_the_wrong_repeat_count_is_rejected_for_a_two_terminal_set(self) -> None:
        samples = series_of(
            "w", {"freminal": [1.0] * 3, "freminal-base": [1.0] * 3}
        )
        with self.assertRaisesRegex(ValueError, "freminal has 3 repeats, expected 5"):
            summarize.summarize(samples, expected_repeats=5)

    def test_the_base_missing_from_one_workload_is_rejected(self) -> None:
        samples = series_of("a", FOUR) + [
            s for s in series_of("b", FOUR) if s.terminal != "freminal-base"
        ]
        with self.assertRaisesRegex(
            ValueError, "^b: missing terminals: .'freminal-base'."
        ):
            summarize.summarize(samples, expected_repeats=3)

    def test_a_single_terminal_has_no_summary(self) -> None:
        with self.assertRaisesRegex(ValueError, "at least two terminals"):
            summarize.summarize(
                series_of("w", {"freminal": [1.0] * 3}), expected_repeats=3
            )

    def test_two_peers_alone_have_no_pair_to_report(self) -> None:
        samples = series_of("w", {"wezterm": [1.0] * 3, "ghostty": [2.0] * 3})
        with self.assertRaisesRegex(ValueError, "no Freminal build"):
            summarize.summarize(samples, expected_repeats=3)

    def test_an_unknown_terminal_is_rejected(self) -> None:
        samples = series_of("w", {"freminal": [1.0] * 3, "kitty": [1.0] * 3})
        with self.assertRaisesRegex(ValueError, "unknown terminals: .'kitty'."):
            summarize.summarize(samples, expected_repeats=3)

    def test_no_samples_summarise_to_nothing(self) -> None:
        self.assertEqual(summarize.summarize([], expected_repeats=3), [])



LINE_HEADER = CAPTURE_HEADER + ",lines,lines_wall_seconds"


def lined(
    repeat: int,
    workload: str,
    terminal: str,
    task_clock_ms: float,
    lines: float | None,
    seconds: float | None = 10.0,
) -> summarize.Sample:
    """A sample over a 20 s nominal interval that also counted its lines."""
    return summarize.Sample(
        repeat=repeat,
        workload=workload,
        terminal=terminal,
        wall_seconds=WALL_SECONDS,
        task_clock_ms=task_clock_ms,
        lines=lines,
        lines_wall_seconds=seconds,
    )


def lined_series(
    workload: str, terminal: str, task_clock: list[float], lines: list[float]
) -> list[summarize.Sample]:
    return [
        lined(repeat, workload, terminal, clock, count)
        for repeat, (clock, count) in enumerate(zip(task_clock, lines), start=1)
    ]


# Three repeats; task clock over a nominal 20 s, lines over a measured 10 s, so
# CPU per million lines is the task-clock rate over the line rate, which is half
# of task clock over lines. CPU ms per million lines and lines/s:
#   freminal  2000, 1500, 1750 ms/Mlines    200000, 300000, 200000 lines/s
#   wezterm   1500, 1500,  750 ms/Mlines    200000, 200000, 400000 lines/s
#   ghostty   2500, 2000, 1000 ms/Mlines    100000, 100000, 200000 lines/s
# Paired deltas, first minus second:
#   freminal - wezterm   cpu [500, 0, 1000]      rate [0, 100000, -200000]
#   freminal - ghostty   cpu [-500, -500, 750]   rate [100000, 200000, 0]
def lined_default_set(workload: str = "throughput") -> list[summarize.Sample]:
    return [
        *lined_series(
            workload, "freminal", [8000, 9000, 7000], [2_000_000, 3_000_000, 2_000_000]
        ),
        *lined_series(
            workload, "wezterm", [6000, 6000, 6000], [2_000_000, 2_000_000, 4_000_000]
        ),
        *lined_series(
            workload, "ghostty", [5000, 4000, 4000], [1_000_000, 1_000_000, 2_000_000]
        ),
    ]


WEZTERM_LINE = (
    "throughput: freminal vs wezterm n=3 cpu_ms/Mlines delta=500.000 "
    "range=[0.000,1000.000] lines/s delta=0.0 range=[-200000.0,100000.0]"
)
GHOSTTY_LINE = (
    "throughput: freminal vs ghostty n=3 cpu_ms/Mlines delta=-500.000 "
    "range=[-500.000,750.000] lines/s delta=100000.0 range=[0.0,200000.0]"
)
# ms/s over the nominal 20 s: freminal 400, 450, 350; wezterm 300 each (the
# slower peer); ghostty 250, 200, 200.
WORKLOAD_DELTAS = (
    "throughput: peer=wezterm n=3 delta=100.000000 ms/s "
    "range=[50.000000,150.000000] material=True "
    "(screen only: confirm before claiming)\n"
)


class LineFigureTests(unittest.TestCase):
    def test_lines_per_second_divides_by_the_line_interval_not_the_nominal_one(
        self,
    ) -> None:
        # 2,000,000 lines over 8 s; the nominal wall_seconds of 20 is not used.
        row = lined(1, "w", "freminal", 8000, 2_000_000, seconds=8.0)
        self.assertEqual(row.lines_per_second, 250_000.0)

    def test_cpu_per_million_lines_is_the_task_clock_rate_over_the_line_rate(self) -> None:
        # Task clock 400 ms/s over its nominal 20 s; 200,000 lines/s over 10 s.
        row = lined(1, "w", "freminal", 8000, 2_000_000)
        self.assertEqual(row.cpu_ms_per_million_lines, 2000.0)

    def test_the_two_windows_are_never_mixed_in_one_division(self) -> None:
        # The same counts over a longer line window are a lower line rate, so a
        # higher cost per line: 400 ms/s over 100,000 lines/s.
        row = lined(1, "w", "freminal", 8000, 2_000_000, seconds=20.0)
        self.assertEqual(row.cpu_ms_per_million_lines, 4000.0)

    def test_the_ms_per_second_figure_still_uses_the_nominal_interval(self) -> None:
        row = lined(1, "w", "freminal", 8000, 2_000_000, seconds=8.0)
        self.assertEqual(row.task_clock_ms_per_second, 400.0)

    def test_no_lines_or_zero_lines_give_no_per_line_figure(self) -> None:
        for count in (None, 0.0):
            with self.subTest(lines=count):
                row = lined(1, "w", "freminal", 8000, count)
                self.assertIsNone(row.lines_per_second)
                self.assertIsNone(row.cpu_ms_per_million_lines)

    def test_no_line_interval_gives_neither_figure(self) -> None:
        row = lined(1, "w", "freminal", 8000, 2_000_000, seconds=None)
        self.assertIsNone(row.lines_per_second)
        self.assertIsNone(row.cpu_ms_per_million_lines)


class LineColumnReadTests(unittest.TestCase):
    def read(self, header: str, rows: list[str]) -> list[summarize.Sample]:
        with tempfile.TemporaryDirectory() as directory:
            return summarize.read_samples(write_csv(directory, "s.csv", header, rows))

    def test_both_columns_are_read_as_floats(self) -> None:
        (row,) = self.read(
            LINE_HEADER,
            [capture_row(1, "throughput", "freminal", 600) + ",2300000,9.876543"],
        )
        self.assertEqual(row.lines, 2_300_000.0)
        self.assertEqual(row.lines_wall_seconds, 9.876543)

    def test_blank_cells_read_as_none(self) -> None:
        (row,) = self.read(
            LINE_HEADER, [capture_row(1, "idle-blink", "freminal", 600) + ",,"]
        )
        self.assertIsNone(row.lines)
        self.assertIsNone(row.lines_wall_seconds)

    def test_a_csv_written_before_the_columns_existed_still_reads(self) -> None:
        (row,) = self.read(CAPTURE_HEADER, [capture_row(1, "w", "freminal", 600)])
        self.assertIsNone(row.lines)
        self.assertIsNone(row.lines_wall_seconds)
        self.assertEqual(row.task_clock_ms, 600.0)


class PerLineDeltaTests(unittest.TestCase):
    def report(self, samples: list[summarize.Sample]) -> list[str]:
        return summarize.format_per_line_report(summarize.per_line_rows(samples))

    def test_the_default_set_pairs_freminal_with_each_peer(self) -> None:
        self.assertEqual(
            self.report(lined_default_set()),
            [summarize.PER_LINE_SECTION_HEADER, WEZTERM_LINE, GHOSTTY_LINE],
        )

    def test_the_section_header_names_the_missing_floor(self) -> None:
        self.assertEqual(
            summarize.PER_LINE_SECTION_HEADER,
            "per-line paired deltas: first terminal minus second, paired by "
            "repeat (no materiality floor)",
        )

    def test_values_are_paired_medians_and_bootstrap_bounds(self) -> None:
        rows = summarize.per_line_rows(lined_default_set())
        (wezterm,) = [r for r in rows if r["reference"] == "wezterm"]
        cpu = wezterm["cpu_ms_per_million_lines"]
        rate = wezterm["lines_per_second"]
        self.assertEqual((cpu.n_pairs, cpu.median, cpu.low, cpu.high), (3, 500.0, 0.0, 1000.0))
        self.assertEqual((rate.median, rate.low, rate.high), (0.0, -200000.0, 100000.0))
        self.assertEqual((cpu.interval_kind, rate.interval_kind), ("range", "range"))

    def test_five_pairs_are_labelled_ci95_and_use_the_same_bootstrap(self) -> None:
        samples = [
            *lined_series("w", "freminal", [10, 12, 14, 16, 18], [1_000_000] * 5),
            *lined_series("w", "wezterm", [9, 9, 9, 9, 9], [1_000_000] * 5),
            *lined_series("w", "ghostty", [8, 8, 8, 8, 8], [1_000_000] * 5),
        ]
        rows = summarize.per_line_rows(samples)
        cpu = rows[0]["cpu_ms_per_million_lines"]
        self.assertEqual(cpu.interval_kind, "ci95")
        expected = summarize.paired_interval(
            # Clocks 10..18 ms over 20 s at 100,000 lines/s: half a ms per Mline each.
            {1: 5.0, 2: 6.0, 3: 7.0, 4: 8.0, 5: 9.0}, {r: 4.5 for r in range(1, 6)}
        )
        self.assertEqual(cpu, expected)
        self.assertIn("ci95=[", self.report(samples)[1])

    def test_a_ci_with_no_floor_is_reported_even_for_a_tiny_delta(self) -> None:
        # 0.002 ms/s of task clock is 0.001 ms per million lines at 100,000
        # lines/s: far below the 0.5 ms/s floor.
        samples = [
            *lined_series("w", "freminal", [1000.002] * 3, [1_000_000] * 3),
            *lined_series("w", "wezterm", [1000.0] * 3, [1_000_000] * 3),
            *lined_series("w", "ghostty", [1000.0] * 3, [1_000_000] * 3),
        ]
        line = self.report(samples)[1]
        self.assertIn("cpu_ms/Mlines delta=0.001 range=[0.001,0.001]", line)
        self.assertNotIn("material", line)

    def test_every_pair_of_a_four_terminal_set_is_reported_in_order(self) -> None:
        samples = [
            sample_line
            for terminal, rates in FOUR.items()
            for sample_line in lined_series(
                "w", terminal, [rate * 20 for rate in rates], [1_000_000] * 3
            )
        ]
        self.assertEqual(
            self.report(samples),
            [
                summarize.PER_LINE_SECTION_HEADER,
                "w: freminal vs freminal-base n=3 cpu_ms/Mlines delta=20.000 "
                "range=[0.000,30.000] lines/s delta=0.0 range=[0.0,0.0]",
                "w: freminal vs wezterm n=3 cpu_ms/Mlines delta=10.000 "
                "range=[0.000,50.000] lines/s delta=0.0 range=[0.0,0.0]",
                "w: freminal vs ghostty n=3 cpu_ms/Mlines delta=90.000 "
                "range=[80.000,110.000] lines/s delta=0.0 range=[0.0,0.0]",
                "w: freminal-base vs wezterm n=3 cpu_ms/Mlines delta=0.000 "
                "range=[-20.000,30.000] lines/s delta=0.0 range=[0.0,0.0]",
                "w: freminal-base vs ghostty n=3 cpu_ms/Mlines delta=90.000 "
                "range=[50.000,90.000] lines/s delta=0.0 range=[0.0,0.0]",
            ],
        )

    def test_a_workload_without_line_data_is_left_out(self) -> None:
        samples = [*lined_default_set("throughput"), *series("idle", [1.0] * 3, [2.0] * 3, [3.0] * 3)]
        rows = summarize.per_line_rows(samples)
        self.assertEqual({r["workload"] for r in rows}, {"throughput"})

    def test_one_sample_missing_its_count_leaves_the_workload_out(self) -> None:
        samples = lined_default_set()
        samples[4] = lined(2, "throughput", "wezterm", 6000, None)
        self.assertEqual(summarize.per_line_rows(samples), [])

    def test_a_zero_count_is_named_instead_of_dropping_the_workload(self) -> None:
        samples = lined_default_set()
        samples[0] = lined(1, "throughput", "freminal", 8000, 0.0)
        self.assertEqual(
            self.report(samples),
            [
                summarize.PER_LINE_SECTION_HEADER,
                "throughput: per-line figures skipped: freminal repeat 1 counted no lines",
            ],
        )

    def test_the_first_empty_sample_is_named_in_terminal_then_repeat_order(self) -> None:
        samples = lined_default_set()
        by_key = {(s.terminal, s.repeat): i for i, s in enumerate(samples)}
        for terminal, repeat in (("ghostty", 1), ("wezterm", 3), ("wezterm", 2)):
            index = by_key[(terminal, repeat)]
            samples[index] = lined(repeat, "throughput", terminal, 6000, 0.0)
        self.assertEqual(
            self.report(samples)[1],
            "throughput: per-line figures skipped: wezterm repeat 2 counted no lines",
        )

    def test_a_skipped_workload_does_not_hide_another_that_counted(self) -> None:
        stalled = [
            lined(r, "stalled", t, 100.0, 0.0)
            for t in ("freminal", "wezterm", "ghostty")
            for r in (1, 2, 3)
        ]
        report = self.report([*stalled, *lined_default_set("throughput")])
        self.assertEqual(
            report,
            [
                summarize.PER_LINE_SECTION_HEADER,
                "stalled: per-line figures skipped: freminal repeat 1 counted no lines",
                WEZTERM_LINE,
                GHOSTTY_LINE,
            ],
        )

    def test_a_workload_with_no_counter_at_all_is_still_silent(self) -> None:
        samples = [*lined_default_set("throughput"), *series("idle", [1.0] * 3, [2.0] * 3, [3.0] * 3)]
        self.assertEqual(
            [line for line in self.report(samples) if line.startswith("idle")], []
        )

    def test_no_samples_have_no_section(self) -> None:
        self.assertEqual(self.report([]), [])


class PerLineOutputTests(unittest.TestCase):
    """The CLI output with and without line data."""

    def line_rows(self) -> list[str]:
        capture, _ = golden_rows()
        return [row + ",," for row in capture]

    def test_blank_line_columns_leave_the_plain_summary_unchanged(self) -> None:
        output = run_cli_with_header(LINE_HEADER, self.line_rows(), None, 5)
        self.assertEqual(output, GOLDEN_DELTAS)

    def test_blank_line_columns_leave_the_medians_table_unchanged(self) -> None:
        _, frames = golden_rows()
        output = run_cli_with_header(LINE_HEADER, self.line_rows(), frames, 5)
        self.assertEqual(output, GOLDEN_DELTAS + GOLDEN_TABLE)

    def throughput_rows(self) -> list[str]:
        rows = []
        for terminal, clocks, counts in (
            ("freminal", [8000, 9000, 7000], [2_000_000, 3_000_000, 2_000_000]),
            ("wezterm", [6000, 6000, 6000], [2_000_000, 2_000_000, 4_000_000]),
            ("ghostty", [5000, 4000, 4000], [1_000_000, 1_000_000, 2_000_000]),
        ):
            for repeat, (clock, count) in enumerate(zip(clocks, counts), start=1):
                rows.append(
                    capture_row(repeat, "throughput", terminal, clock, wall=20.0)
                    + f",{count},10.000000"
                )
        return rows

    def test_the_per_line_section_follows_the_delta_lines(self) -> None:
        output = run_cli_with_header(LINE_HEADER, self.throughput_rows(), None, 3)
        self.assertEqual(
            output,
            WORKLOAD_DELTAS
            + "\n".join([summarize.PER_LINE_SECTION_HEADER, WEZTERM_LINE, GHOSTTY_LINE])
            + "\n",
        )

    def test_the_table_follows_the_per_line_section_with_two_more_columns(self) -> None:
        frames = ["throughput,freminal,20.0,30,30,30,30"]
        output = run_cli_with_header(LINE_HEADER, self.throughput_rows(), frames, 3)
        head = (
            WORKLOAD_DELTAS
            + "\n".join([summarize.PER_LINE_SECTION_HEADER, WEZTERM_LINE, GHOSTTY_LINE])
            + "\n"
        )
        self.assertTrue(output.startswith(head))
        table = output[len(head) :].splitlines()
        self.assertEqual(table[0], "steady table: medians across repeats, per wall-second")
        self.assertTrue(table[1].endswith("commits/s      lines/s    ms/Mlines"), table[1])
        self.assertEqual(len(table), 2 + 3)


class SteadyLineColumnTests(unittest.TestCase):
    def rows(self, samples: list[summarize.Sample]) -> list[dict[str, object]]:
        return summarize.steady_rows(samples, [])

    def test_rows_carry_median_lines_per_second_and_cpu_per_million_lines(self) -> None:
        row = row_for(self.rows(lined_default_set()), "throughput", "freminal")
        self.assertEqual(row["lines_per_second"], 200_000.0)
        self.assertEqual(row["cpu_ms_per_million_lines"], 1750.0)

    def test_a_workload_without_a_counter_has_none(self) -> None:
        row = row_for(self.rows(steady_samples("w", "freminal", [300.0] * 3)), "w", "freminal")
        self.assertIsNone(row["lines_per_second"])
        self.assertIsNone(row["cpu_ms_per_million_lines"])

    def test_the_table_gains_two_columns_when_some_row_has_line_data(self) -> None:
        samples = [
            *lined_series("throughput", "freminal", [8000, 9000, 7000], [2_000_000, 3_000_000, 2_000_000]),
            *lined_series("throughput", "wezterm", [6000, 6000, 6000], [2_000_000, 2_000_000, 4_000_000]),
            *steady_samples("spinner", "freminal", [300.0] * 3),
        ]
        lines = summarize.format_steady_table(self.rows(samples))
        self.assertEqual(
            lines,
            [
                "steady table: medians across repeats, per wall-second",
                "workload    terminal       grid   cells     cpu_ms/s    cpu/kcell    user_ms/s  system_ms/s    wakeups/s     frames/s    commits/s      lines/s    ms/Mlines",
                "spinner     freminal        n/a     n/a       10.000          n/a          n/a          n/a          n/a          n/a          n/a          n/a          n/a",
                "throughput  freminal        n/a     n/a      400.000          n/a          n/a          n/a          n/a          n/a          n/a       200000       1750.0",
                "throughput  wezterm         n/a     n/a      300.000          n/a          n/a          n/a          n/a          n/a          n/a       200000       1500.0",
            ],
        )

    def test_the_table_is_unchanged_when_no_row_has_line_data(self) -> None:
        samples = steady_samples("spinner", "freminal", [300.0] * 3)
        header = summarize.format_steady_table(self.rows(samples))[1]
        self.assertTrue(header.endswith("frames/s    commits/s"), header)
        self.assertNotIn("lines/s", header)



READER_HEADER = LINE_HEADER + ",bytes,reader_reads"
THREADS_HEADER = "workload,terminal,repeat,tid,comm,cpu_ms"


def thread(
    repeat: int, comm: str, cpu_ms: float, tid: int = 1, terminal: str = "freminal"
) -> summarize.ThreadCpu:
    return summarize.ThreadCpu(
        workload="throughput",
        terminal=terminal,
        repeat=repeat,
        tid=tid,
        comm=comm,
        cpu_ms=cpu_ms,
    )


def thread_samples() -> list[summarize.Sample]:
    """Three repeats over a nominal 20 s; freminal counted 2,000,000 lines each."""
    return [
        *lined_series("throughput", "freminal", [8000, 9000, 7000], [2_000_000] * 3),
        *[sample(r, "throughput", "wezterm", 100.0) for r in (1, 2, 3)],
    ]


# freminal-pty-co: one thread, 4000 / 6000 / 5000 ms -> 200 / 300 / 250 ms/s.
# worker: two threads in repeats 1 and 2 (summing to 400 ms), none in repeat 3.
# quiet: 0.01 ms a repeat, 0.0005 ms/s, under the table's floor.
# wezterm-gui: one thread, 2000 ms every repeat, and no line counts.
def thread_rows() -> list[summarize.ThreadCpu]:
    rows = [
        thread(1, "freminal-pty-co", 4000.0, tid=11),
        thread(2, "freminal-pty-co", 6000.0, tid=11),
        thread(3, "freminal-pty-co", 5000.0, tid=11),
        thread(1, "worker", 100.0, tid=20),
        thread(1, "worker", 300.0, tid=21),
        thread(2, "worker", 200.0, tid=20),
        thread(2, "worker", 200.0, tid=21),
    ]
    rows += [thread(r, "quiet", 0.01, tid=30) for r in (1, 2, 3)]
    rows += [thread(r, "wezterm-gui", 2000.0, tid=40, terminal="wezterm") for r in (1, 2, 3)]
    return rows


class PerThreadTests(unittest.TestCase):
    def test_threads_read_from_a_csv_with_a_quoted_comm(self) -> None:
        rows = ['throughput,freminal,1,11,"a,b ""c""",12.500000']
        with tempfile.TemporaryDirectory() as directory:
            (read,) = summarize.read_threads(write_csv(directory, "t.csv", THREADS_HEADER, rows))
        self.assertEqual(
            read,
            summarize.ThreadCpu("throughput", "freminal", 1, 11, 'a,b "c"', 12.5),
        )

    def test_a_name_is_summed_over_its_threads_and_medianed_across_repeats(self) -> None:
        rows = summarize.per_thread_rows(thread_rows(), thread_samples())
        by_comm = {(r["terminal"], r["comm"]): r for r in rows}
        pty = by_comm[("freminal", "freminal-pty-co")]
        self.assertEqual(
            (pty["threads"], pty["cpu_ms_per_second"], pty["cpu_ms_per_million_lines"]),
            (1, 250.0, 2500.0),
        )
        worker = by_comm[("freminal", "worker")]
        # Sums 400, 400 and (absent) 0 ms over 20 s; two threads, two threads, none.
        self.assertEqual(
            (worker["threads"], worker["cpu_ms_per_second"], worker["cpu_ms_per_million_lines"]),
            (2, 20.0, 200.0),
        )

    def test_a_name_below_the_floor_is_omitted(self) -> None:
        comms = [r["comm"] for r in summarize.per_thread_rows(thread_rows(), thread_samples())]
        self.assertNotIn("quiet", comms)

    def test_a_name_exactly_at_the_floor_is_kept(self) -> None:
        samples = [sample(r, "throughput", "freminal", 1.0) for r in (1, 2, 3)]
        threads = [thread(r, "edge", 0.001 * WALL_SECONDS) for r in (1, 2, 3)]
        (row,) = summarize.per_thread_rows(threads, samples)
        self.assertEqual(row["comm"], "edge")

    def test_per_line_cost_is_none_when_no_sample_counted_lines(self) -> None:
        rows = summarize.per_thread_rows(thread_rows(), thread_samples())
        (wezterm,) = [r for r in rows if r["terminal"] == "wezterm"]
        self.assertEqual(wezterm["cpu_ms_per_second"], 100.0)
        self.assertIsNone(wezterm["cpu_ms_per_million_lines"])

    def test_rows_are_busiest_first_within_a_terminal_in_terminal_order(self) -> None:
        rows = summarize.per_thread_rows(thread_rows(), thread_samples())
        self.assertEqual(
            [(r["terminal"], r["comm"]) for r in rows],
            [
                ("freminal", "freminal-pty-co"),
                ("freminal", "worker"),
                ("wezterm", "wezterm-gui"),
            ],
        )

    def test_equal_cpu_is_ordered_by_name(self) -> None:
        samples = [sample(r, "throughput", "freminal", 1.0) for r in (1, 2, 3)]
        threads = [thread(r, name, 200.0) for name in ("b", "a") for r in (1, 2, 3)]
        self.assertEqual(
            [r["comm"] for r in summarize.per_thread_rows(threads, samples)], ["a", "b"]
        )

    def test_a_threads_row_without_a_sample_is_an_error(self) -> None:
        threads = [*thread_rows(), thread(4, "orphan", 5.0)]
        with self.assertRaisesRegex(ValueError, "threads row has no sample: throughput/freminal/4"):
            summarize.per_thread_rows(threads, thread_samples())

    def test_the_table_is_fixed_width_with_na_for_missing_per_line_cost(self) -> None:
        lines = summarize.format_thread_table(
            summarize.per_thread_rows(thread_rows(), thread_samples())
        )
        self.assertEqual(
            lines,
            [
                "per-thread cpu: medians across repeats, threads grouped by name, per wall-second",
                "workload    terminal  comm             threads     cpu_ms/s    ms/Mlines",
                "throughput  freminal  freminal-pty-co        1      250.000       2500.0",
                "throughput  freminal  worker                 2       20.000        200.0",
                "throughput  wezterm   wezterm-gui            1      100.000          n/a",
            ],
        )

    def test_no_rows_print_nothing(self) -> None:
        self.assertEqual(summarize.format_thread_table([]), [])


def with_reader(
    repeat: int,
    terminal: str,
    reads: float | None,
    byte_count: float | None,
    line_seconds: float | None = 10.0,
) -> summarize.Sample:
    return summarize.Sample(
        repeat=repeat,
        workload="throughput",
        terminal=terminal,
        wall_seconds=WALL_SECONDS,
        task_clock_ms=1000.0,
        bytes=byte_count,
        reader_reads=reads,
        lines_wall_seconds=line_seconds,
    )


class ReaderReadTests(unittest.TestCase):
    def test_the_new_columns_read_and_blank_cells_are_none(self) -> None:
        rows = [
            capture_row(1, "throughput", "freminal", 600) + ",2300000,9.5,158445985,7000",
            capture_row(1, "throughput", "wezterm", 300) + ",,,,",
        ]
        with tempfile.TemporaryDirectory() as directory:
            samples = summarize.read_samples(write_csv(directory, "s.csv", READER_HEADER, rows))
        by_terminal = {s.terminal: s for s in samples}
        self.assertEqual((by_terminal["freminal"].bytes, by_terminal["freminal"].reader_reads), (158445985.0, 7000.0))
        self.assertEqual((by_terminal["wezterm"].bytes, by_terminal["wezterm"].reader_reads), (None, None))

    def test_a_csv_from_before_the_columns_read_with_none(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            (row,) = summarize.read_samples(
                write_csv(directory, "s.csv", LINE_HEADER, [capture_row(1, "w", "freminal", 600) + ",,"])
            )
        self.assertEqual((row.bytes, row.reader_reads), (None, None))

    def test_reads_per_second_and_bytes_per_read_are_medians_across_repeats(self) -> None:
        # Reads 10000 / 20000 / 15000 over 20 s: 500 / 1000 / 750 reads/s.
        # Bytes 2,000,000 / 2,000,000 / 3,000,000 over the 10 s line window are
        # 200,000 / 200,000 / 300,000 bytes/s, so 400 / 200 / 400 bytes per read
        # (a rate over a rate: the reads were counted over the other, 20 s, window).
        samples = [
            with_reader(1, "freminal", 10_000, 2_000_000),
            with_reader(2, "freminal", 20_000, 2_000_000),
            with_reader(3, "freminal", 15_000, 3_000_000),
            with_reader(1, "wezterm", None, 2_000_000),
        ]
        (row,) = summarize.reader_rows(samples)
        self.assertEqual(
            (row["terminal"], row["reads_per_second"], row["bytes_per_read"]),
            ("freminal", 750.0, 400.0),
        )

    def test_bytes_per_read_needs_the_line_interval(self) -> None:
        (row,) = summarize.reader_rows(
            [with_reader(1, "freminal", 10_000, 2_000_000, line_seconds=None)]
        )
        self.assertIsNone(row["bytes_per_read"])
        (row,) = summarize.reader_rows(
            [with_reader(1, "freminal", 10_000, 2_000_000, line_seconds=20.0)]
        )
        # 100,000 bytes/s over 500 reads/s.
        self.assertEqual(row["bytes_per_read"], 200.0)

    def test_no_bytes_or_no_reads_give_no_bytes_per_read(self) -> None:
        for byte_count, reads in ((None, 1000.0), (5_000_000.0, 0.0)):
            with self.subTest(bytes=byte_count, reads=reads):
                (row,) = summarize.reader_rows([with_reader(1, "freminal", reads, byte_count)])
                self.assertIsNone(row["bytes_per_read"])

    def test_zero_reads_still_give_a_zero_rate(self) -> None:
        (row,) = summarize.reader_rows([with_reader(1, "freminal", 0.0, None)])
        self.assertEqual(row["reads_per_second"], 0.0)

    def test_the_table_is_fixed_width(self) -> None:
        samples = [
            with_reader(1, "freminal", 15_000, 3_000_000),
            with_reader(1, "freminal-base", 15_000, None),
        ]
        self.assertEqual(
            summarize.format_reader_table(summarize.reader_rows(samples)),
            [
                "reader reads: medians across repeats, read syscalls of the Freminal reader thread",
                "workload    terminal           reads/s   bytes/read",
                "throughput  freminal             750.0        400.0",
                "throughput  freminal-base        750.0          n/a",
            ],
        )

    def test_a_capture_with_no_reader_data_has_no_reader_table(self) -> None:
        self.assertEqual(summarize.reader_rows(lined_default_set()), [])
        self.assertEqual(summarize.format_reader_table([]), [])


class ThreadOutputTests(unittest.TestCase):
    """The CLI with and without the per-thread and reader sections."""

    def throughput_rows(self, reader: bool) -> list[str]:
        rows = []
        for terminal, clocks in (
            ("freminal", [8000, 9000, 7000]),
            ("wezterm", [6000, 6000, 6000]),
        ):
            for repeat, clock in enumerate(clocks, start=1):
                tail = f",2000000,10.000000,{3 * 2_000_000},{10000 + repeat * 5000}" if reader and terminal == "freminal" else ",2000000,10.000000,,"
                rows.append(capture_row(repeat, "throughput", terminal, clock, wall=20.0) + tail)
        return rows

    def threads_rows(self) -> list[str]:
        return [
            f'throughput,{terminal},{repeat},11,"{comm}",{cpu}'
            for terminal, comm, cpu in (("freminal", "freminal-pty-co", "4000.000000"), ("wezterm", "wez gui", "2000.000000"))
            for repeat in (1, 2, 3)
        ]

    def test_blank_new_columns_leave_the_golden_report_and_table_unchanged(self) -> None:
        capture, frames = golden_rows()
        rows = [row + ",,,," for row in capture]
        output = run_cli_with_header(READER_HEADER, rows, frames, 5)
        self.assertEqual(output, GOLDEN_DELTAS + GOLDEN_TABLE)

    def summary(self, reader: bool, threads: bool) -> str:
        with tempfile.TemporaryDirectory() as directory:
            samples = write_csv(directory, "s.csv", READER_HEADER, self.throughput_rows(reader))
            arguments = ["summarize.py", "--expected-repeats", "3", str(samples)]
            if threads:
                path = write_csv(directory, "t.csv", THREADS_HEADER, self.threads_rows())
                arguments += ["--threads", str(path)]
            out = io.StringIO()
            with mock.patch.object(sys, "argv", arguments), redirect_stdout(out):
                summarize.main()
        return out.getvalue()

    def test_without_threads_or_reader_data_the_output_is_the_plain_report(self) -> None:
        output = self.summary(reader=False, threads=False)
        self.assertNotIn("per-thread", output)
        self.assertNotIn("reader reads", output)
        self.assertEqual(
            output,
            run_cli_with_header(
                READER_HEADER, self.throughput_rows(False), None, 3
            ),
        )

    def test_the_per_thread_table_comes_last_after_the_per_line_section(self) -> None:
        text = self.summary(reader=False, threads=True)
        output = text.splitlines()
        self.assertLess(
            text.index(summarize.PER_LINE_SECTION_HEADER),
            text.index(summarize.THREAD_SECTION_HEADER),
        )
        self.assertEqual(output[-4], summarize.THREAD_SECTION_HEADER)
        self.assertEqual(
            output[-3:],
            [
                "workload    terminal  comm             threads     cpu_ms/s    ms/Mlines",
                "throughput  freminal  freminal-pty-co        1      200.000       2000.0",
                "throughput  wezterm   wez gui                1      100.000       1000.0",
            ],
        )

    def test_the_reader_table_is_printed_without_threads_when_there_is_reader_data(self) -> None:
        output = self.summary(reader=True, threads=False).splitlines()
        self.assertEqual(
            output[-3:],
            [
                summarize.READER_SECTION_HEADER,
                "workload    terminal      reads/s   bytes/read",
                "throughput  freminal       1000.0        600.0",
            ],
        )

    def test_threads_then_reader_are_the_last_two_sections(self) -> None:
        output = self.summary(reader=True, threads=True)
        self.assertLess(output.index(summarize.THREAD_SECTION_HEADER), output.index(summarize.READER_SECTION_HEADER))
        self.assertTrue(output.endswith("600.0\n"))


def run_cli_with_header(
    header: str, rows: list[str], frames_rows: list[str] | None, repeats: int
) -> str:
    """Like `run_cli`, for a samples CSV with its own header."""
    with tempfile.TemporaryDirectory() as directory:
        samples = write_csv(directory, "s.csv", header, rows)
        arguments = ["summarize.py", "--expected-repeats", str(repeats), str(samples)]
        if frames_rows is not None:
            frames = write_csv(directory, "f.csv", FRAMES_HEADER, frames_rows)
            arguments += ["--frames", str(frames)]
        out = io.StringIO()
        with mock.patch.object(sys, "argv", arguments), redirect_stdout(out):
            summarize.main()
    return out.getvalue()


if __name__ == "__main__":
    unittest.main()
