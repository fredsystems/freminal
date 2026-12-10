#!/usr/bin/env python3
"""Tests for frame_times.py: parsing the per-frame log lines, cutting a log at
byte offsets, the statistics, and the report.

Run with: python3 -m unittest assets/profiling/parity/test_frame_times.py
(or `python3 test_frame_times.py` from this directory).
"""

from __future__ import annotations

import io
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import frame_times  # noqa: E402
from frame_times import Frame  # noqa: E402

ESC = "\x1b"


def line(
    frame: int = 1,
    present: str = "full",
    total: int = 3000,
    egui_pass: int = 1500,
    snapshot: int = 5,
    shaping: int = 0,
    vertex: int = 0,
    tessellate: int = 400,
    gl_submit: int = 800,
    callback: int = 600,
    swap: int = 200,
    ansi: bool = False,
) -> str:
    """A frame-times line shaped like the compact `tracing` output."""
    fields = (
        f"window_id=WindowId(WindowId(1)) frame={frame} present=\"{present}\" total_us={total} "
        f"egui_pass_us={egui_pass} snapshot_us={snapshot} shaping_us={shaping} vertex_us={vertex} "
        f"tessellate_us={tessellate} gl_submit_us={gl_submit} callback_us={callback} swap_us={swap}"
    )
    if ansi:
        fields = fields.replace("=", f"{ESC}[2m={ESC}[0m")
    return (
        f"2026-12-09T10:00:00.123456Z {ESC}[34mDEBUG{ESC}[0m {ESC}[2mfreminal::frame_times{ESC}[0m: "
        f"freminal-windowing/src/frame_times.rs:174: frame times {fields}"
    )


def frame(**kwargs: int | str) -> Frame:
    parsed = frame_times.parse_line(line(**kwargs))  # type: ignore[arg-type]
    assert parsed is not None
    return parsed


class ParseLineTests(unittest.TestCase):
    def test_a_complete_line_is_parsed(self) -> None:
        parsed = frame_times.parse_line(line(frame=7, present="partial", total=4321))
        assert parsed is not None
        self.assertEqual(parsed.frame, 7)
        self.assertEqual(parsed.present, "partial")
        self.assertEqual(parsed.window_id, "WindowId(WindowId(1))")
        self.assertEqual(parsed.us["total_us"], 4321)

    def test_a_quoted_present_value_is_unquoted(self) -> None:
        quoted = frame_times.parse_line(line(present="none"))
        unquoted = frame_times.parse_line(line(present="none").replace('"none"', "none"))
        assert quoted is not None and unquoted is not None
        self.assertEqual(quoted.present, "none")
        self.assertEqual(unquoted.present, "none")

    def test_ansi_colouring_between_key_and_value_is_ignored(self) -> None:
        plain = frame_times.parse_line(line(frame=3))
        coloured = frame_times.parse_line(line(frame=3, ansi=True))
        self.assertIsNotNone(coloured)
        self.assertEqual(plain, coloured)

    def test_other_targets_are_not_frames(self) -> None:
        other = line().replace("freminal::frame_times", "freminal_windowing::frame_profiling")
        self.assertIsNone(frame_times.parse_line(other))

    def test_a_line_missing_a_field_is_dropped(self) -> None:
        self.assertIsNone(frame_times.parse_line(line().replace("swap_us=200", "")))

    def test_a_non_numeric_field_is_dropped(self) -> None:
        self.assertIsNone(frame_times.parse_line(line().replace("total_us=3000", "total_us=oops")))

    def test_unrelated_log_lines_are_not_frames(self) -> None:
        self.assertIsNone(frame_times.parse_line("2026 INFO freminal: Active OpenGL renderer: AMD"))


class ReadIntervalTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.path = Path(self._tmp.name) / "freminal.stdout.log"
        self.lines = [line(frame=n) + "\n" for n in range(1, 6)]
        self.noise = "2026 INFO freminal: start\n"
        self.path.write_text(self.noise + "".join(self.lines), encoding="utf-8")
        self.starts = [len(self.noise)]
        for text in self.lines:
            self.starts.append(self.starts[-1] + len(text))

    def frames(self, start: int, end: int) -> list[int]:
        return [f.frame for f in frame_times.read_interval(self.path, start, end)]

    def test_a_range_on_line_boundaries_keeps_every_line(self) -> None:
        self.assertEqual(self.frames(self.starts[0], self.starts[5]), [1, 2, 3, 4, 5])

    def test_a_range_starting_inside_a_line_drops_that_line(self) -> None:
        self.assertEqual(self.frames(self.starts[1] + 10, self.starts[5]), [3, 4, 5])

    def test_a_range_ending_inside_a_line_drops_that_line(self) -> None:
        self.assertEqual(self.frames(self.starts[0], self.starts[4] - 10), [1, 2, 3])

    def test_a_range_cut_inside_one_line_on_both_ends_holds_no_frame(self) -> None:
        self.assertEqual(self.frames(self.starts[1] + 5, self.starts[1] + 20), [])

    def test_a_range_from_the_start_of_the_file_keeps_its_first_line(self) -> None:
        self.assertEqual(self.frames(0, self.starts[2]), [1, 2])

    def test_a_range_starting_exactly_after_a_newline_keeps_the_next_line(self) -> None:
        self.assertEqual(self.frames(self.starts[2], self.starts[4]), [3, 4])

    def test_a_truncated_trailing_number_is_not_mistaken_for_a_frame(self) -> None:
        # Cut right after `swap_us=2`: the line parses as a complete field set but
        # its value is cut, so it must be dropped as an unterminated line.
        end = self.starts[3] - len("00\n")
        self.assertEqual(self.frames(self.starts[0], end), [1, 2])


class PercentileTests(unittest.TestCase):
    def test_nearest_rank(self) -> None:
        values = [float(n) for n in range(1, 101)]
        self.assertEqual(frame_times.percentile(values, 90), 90.0)
        self.assertEqual(frame_times.percentile(values, 99), 99.0)
        self.assertEqual(frame_times.percentile(values, 100), 100.0)

    def test_a_single_value_is_every_percentile(self) -> None:
        self.assertEqual(frame_times.percentile([2.5], 99), 2.5)

    def test_no_values_is_an_error(self) -> None:
        with self.assertRaises(ValueError):
            frame_times.percentile([], 50)


class DominantPhaseTests(unittest.TestCase):
    def test_shaping_dominates_a_rebuild_frame(self) -> None:
        f = frame(total=9000, egui_pass=7000, shaping=5000, vertex=500, tessellate=500, gl_submit=900, swap=300)
        self.assertEqual(f.dominant(), "shaping")

    def test_the_egui_pass_remainder_is_egui_other(self) -> None:
        f = frame(total=6000, egui_pass=5000, shaping=100, vertex=100, snapshot=0, tessellate=300, gl_submit=400, swap=100)
        self.assertEqual(f.split()["egui_other"], 4800)
        self.assertEqual(f.dominant(), "egui_other")

    def test_unaccounted_time_is_the_residual(self) -> None:
        f = frame(total=8000, egui_pass=1000, tessellate=500, gl_submit=500, swap=500, snapshot=0)
        self.assertEqual(f.split()["residual"], 5500)
        self.assertEqual(f.dominant(), "residual")

    def test_the_callback_is_part_of_gl_submit_not_a_separate_part(self) -> None:
        f = frame(total=5000, egui_pass=500, tessellate=100, gl_submit=4000, callback=3900, swap=100, snapshot=0)
        self.assertEqual(f.dominant(), "gl_submit")
        self.assertNotIn("callback", f.split())

    def test_the_disjoint_split_sums_to_the_total(self) -> None:
        f = frame(total=7777, egui_pass=3000, snapshot=11, shaping=22, vertex=33, tessellate=444, gl_submit=555, swap=66)
        self.assertEqual(sum(f.split().values()), 7777)


class SummarizeTests(unittest.TestCase):
    def frames(self) -> list[Frame]:
        # Totals in microseconds: 1000..10000 in steps of 1000 (10 frames).
        return [frame(frame=n, total=n * 1000, swap=n * 100) for n in range(1, 11)]

    def test_no_frames_has_no_summary(self) -> None:
        self.assertIsNone(frame_times.summarize([], 10.0))

    def test_total_distribution(self) -> None:
        summary = frame_times.summarize(self.frames(), 10.0)
        assert summary is not None
        total = summary.phases["total"]
        self.assertAlmostEqual(total.median, 5.5)
        self.assertAlmostEqual(total.p90, 9.0)
        self.assertAlmostEqual(total.p99, 10.0)
        self.assertAlmostEqual(total.maximum, 10.0)

    def test_rate_and_budget_counts(self) -> None:
        summary = frame_times.summarize(self.frames(), 5.0)
        assert summary is not None
        self.assertAlmostEqual(summary.fps, 2.0)
        # 7 ms, 8, 9, 10 exceed 6.94 ms; 5, 6, 7, 8, 9, 10 exceed 4 ms.
        self.assertEqual(summary.over_budget, 4)
        self.assertEqual(summary.over_target, 6)

    def test_a_frame_exactly_on_a_budget_is_not_over_it(self) -> None:
        summary = frame_times.summarize([frame(total=4000), frame(total=4001)], 1.0)
        assert summary is not None
        self.assertEqual(summary.over_target, 1)

    def test_single_phase_flag_counts_frames_over_one_millisecond(self) -> None:
        summary = frame_times.summarize(self.frames(), 10.0)
        assert summary is not None
        # swap_us = n * 100 exceeds 1000 us only for n = 11+, so none; the totals all but the first.
        self.assertEqual(summary.phases["swap"].over_flag, 0)
        self.assertEqual(summary.phases["total"].over_flag, 9)

    def test_slowest_frames_are_in_descending_order_and_limited(self) -> None:
        summary = frame_times.summarize(self.frames(), 10.0, top=3)
        assert summary is not None
        self.assertEqual([f.frame for f in summary.slowest], [10, 9, 8])

    def test_presented_kinds_are_counted(self) -> None:
        frames = [frame(present="none"), frame(present="none"), frame(present="full"), frame(present="partial")]
        summary = frame_times.summarize(frames, 1.0)
        assert summary is not None
        self.assertEqual(summary.presented, {"none": 2, "full": 1, "partial": 1})


class RenderTests(unittest.TestCase):
    def test_the_block_names_every_phase_and_the_slowest_frames(self) -> None:
        frames = [frame(frame=n, total=n * 1500, shaping=n * 1000, egui_pass=n * 1200) for n in range(1, 6)]
        summary = frame_times.summarize(frames, 5.0)
        text = frame_times.render_summary("throughput (repeat 1)", summary, 6.94, 4.0, 1.0)
        self.assertIn("== throughput (repeat 1) ==", text)
        for name, _ in frame_times.PHASES:
            self.assertIn(name, text)
        self.assertIn("frames over 6.94 ms", text)
        self.assertIn("over 4.00 ms", text)
        self.assertIn("slowest frames", text)
        self.assertIn("dominant=shaping", text)
        self.assertIn("shaping x", text)

    def test_an_empty_interval_says_so(self) -> None:
        text = frame_times.render_summary("typing (repeat 1)", None, 6.94, 4.0, 1.0)
        self.assertIn("no frame-times lines", text)


class ReportTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.dir = Path(self._tmp.name)

    def log(self, name: str, frames: int) -> tuple[Path, int, int]:
        path = self.dir / name
        head = "2026 INFO freminal: warm-up\n"
        body = "".join(line(frame=n, total=2000 + n * 100) + "\n" for n in range(1, frames + 1))
        path.write_text(head + body, encoding="utf-8")
        return path, len(head), len(head) + len(body)

    def manifest(self, rows: list[tuple[str, str, Path, int, int, float]]) -> Path:
        path = self.dir / "intervals.csv"
        text = ",".join(frame_times.MANIFEST_COLUMNS) + "\n"
        for repeat, workload, log, start, end, wall in rows:
            text += f"{repeat},{workload},{log},{start},{end},{wall}\n"
        path.write_text(text, encoding="utf-8")
        return path

    def test_report_writes_a_csv_per_interval_and_summarises_each(self) -> None:
        a, a_start, a_end = self.log("a.log", 4)
        b, b_start, b_end = self.log("b.log", 6)
        manifest = self.manifest([("1", "typing", a, a_start, a_end, 2.0), ("1", "throughput", b, b_start, b_end, 3.0)])
        text, empty = frame_times.report(manifest, self.dir / "csv")
        self.assertEqual(empty, 0)
        self.assertIn("== typing (repeat 1) ==", text)
        self.assertIn("== throughput (repeat 1) ==", text)
        self.assertIn("frames=4", text)
        self.assertIn("frames=6", text)
        rows = (self.dir / "csv" / "throughput-repeat-1.csv").read_text(encoding="utf-8").splitlines()
        self.assertEqual(rows[0], ",".join(frame_times.CSV_COLUMNS))
        self.assertEqual(len(rows), 7)
        self.assertIn(str(self.dir / "csv" / "typing-repeat-1.csv"), text)

    def test_the_warm_up_before_the_interval_is_excluded(self) -> None:
        path, start, end = self.log("a.log", 3)
        # An extra frame line written before the interval begins must not count.
        text = path.read_text(encoding="utf-8")
        path.write_text(line(frame=99) + "\n" + text, encoding="utf-8")
        shift = len(line(frame=99)) + 1
        manifest = self.manifest([("1", "typing", path, start + shift, end + shift, 1.0)])
        report, _ = frame_times.report(manifest, self.dir / "csv")
        self.assertIn("frames=3", report)

    def test_an_interval_with_no_frames_is_counted_as_empty(self) -> None:
        path = self.dir / "plain.log"
        path.write_text("2026 INFO freminal: nothing here\n", encoding="utf-8")
        manifest = self.manifest([("1", "typing", path, 0, path.stat().st_size, 1.0)])
        text, empty = frame_times.report(manifest, self.dir / "csv")
        self.assertEqual(empty, 1)
        self.assertIn("no frame-times lines", text)

    def test_a_manifest_with_the_wrong_columns_is_rejected(self) -> None:
        bad = self.dir / "bad.csv"
        bad.write_text("a,b\n1,2\n", encoding="utf-8")
        with self.assertRaises(ValueError):
            frame_times.read_manifest(bad)

    def test_main_exits_non_zero_when_an_interval_is_empty(self) -> None:
        path = self.dir / "plain.log"
        path.write_text("nothing\n", encoding="utf-8")
        manifest = self.manifest([("1", "typing", path, 0, path.stat().st_size, 1.0)])
        buffer = io.StringIO()
        with redirect_stdout(buffer):
            status = frame_times.main(["report", "--manifest", str(manifest), "--csv-dir", str(self.dir / "csv")])
        self.assertEqual(status, 1)
        self.assertIn("no frame-times lines", buffer.getvalue())

    def test_main_exits_zero_for_a_clean_run(self) -> None:
        path, start, end = self.log("a.log", 3)
        manifest = self.manifest([("1", "typing", path, start, end, 1.0)])
        with redirect_stdout(io.StringIO()):
            status = frame_times.main(["report", "--manifest", str(manifest), "--csv-dir", str(self.dir / "csv")])
        self.assertEqual(status, 0)


if __name__ == "__main__":
    unittest.main()
