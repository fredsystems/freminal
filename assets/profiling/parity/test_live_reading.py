#!/usr/bin/env python3
"""Tests for the arithmetic and /proc parsing in live_reading.py.

Everything runs against synthetic /proc contents: parsers get literal text,
`collect_snapshot` reads a fake /proc tree built under a temporary directory,
and the interval maths gets hand-built snapshots, including a thread that
exits and one that appears mid-reading.

Run with: python3 -m unittest assets/profiling/parity/test_live_reading.py
(or `python3 test_live_reading.py` from this directory).
"""

from __future__ import annotations

import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import live_reading as lr  # noqa: E402

CLK_TCK = 100  # 1 tick = 10 ms


def stat_line(pid: int, comm: str, utime: int, stime: int) -> str:
    """A /proc stat line: fields 14 and 15 are utime and stime."""
    # fields after the command: state(3) then fields 4..13 are ten zeros.
    return f"{pid} ({comm}) S " + " ".join(["0"] * 10) + f" {utime} {stime} 0 0 20 0 1 0 1 0 0\n"


def status_text(voluntary: int, nonvoluntary: int) -> str:
    return (
        "Name:\tx\nThreads:\t3\n"
        f"voluntary_ctxt_switches:\t{voluntary}\n"
        f"nonvoluntary_ctxt_switches:\t{nonvoluntary}\n"
    )


def snap(t: float, total: int, proc: int, threads: dict, gpu_ns=None) -> dict:
    return {
        "t": t,
        "total_ticks": total,
        "proc_ticks": proc,
        "threads": {
            tid: {"comm": comm, "ticks": ticks, "vol": vol, "nonvol": nonvol}
            for tid, (comm, ticks, vol, nonvol) in threads.items()
        },
        "gpu_ns": gpu_ns,
        "gpu_nodes": [] if gpu_ns is None else ["/dev/dri/renderD128"],
    }


class ParseTests(unittest.TestCase):
    def test_task_stat_sums_utime_and_stime(self) -> None:
        self.assertEqual(lr.parse_task_stat(stat_line(7, "freminal", 30, 12)), ("freminal", 42))

    def test_task_stat_command_with_spaces_and_parentheses(self) -> None:
        text = stat_line(7, "my (odd) name", 5, 6)
        self.assertEqual(lr.parse_task_stat(text), ("my (odd) name", 11))

    def test_total_ticks_sums_eight_fields_and_ignores_guest(self) -> None:
        text = "cpu  1 2 3 4 5 6 7 8 900 1000\ncpu0 9 9 9 9 9 9 9 9 9 9\nintr 5\n"
        self.assertEqual(lr.parse_total_ticks(text), 36)

    def test_total_ticks_requires_the_aggregate_line(self) -> None:
        with self.assertRaises(ValueError):
            lr.parse_total_ticks("cpu0 1 2 3 4 5 6 7 8\n")

    def test_context_switches(self) -> None:
        self.assertEqual(lr.parse_ctx_switches(status_text(12, 34)), (12, 34))

    def test_context_switches_default_to_zero_when_absent(self) -> None:
        self.assertEqual(lr.parse_ctx_switches("Name:\tx\n"), (0, 0))

    def test_drm_fdinfo(self) -> None:
        text = "pos:\t0\ndrm-client-id:\t42\ndrm-engine-gfx:\t1500 ns\n"
        self.assertEqual(lr.parse_drm_fdinfo(text), ("42", 1500))

    def test_drm_fdinfo_without_engine_counter(self) -> None:
        self.assertEqual(lr.parse_drm_fdinfo("drm-client-id:\t7\n"), ("7", None))


class ComputeTests(unittest.TestCase):
    def two_thread_run(self) -> list[dict]:
        # 2 s intervals, 100 ticks of the whole machine per interval.
        return [
            snap(0.0, 1000, 100, {"1": ("main", 60, 10, 1), "2": ("worker", 40, 20, 2)}),
            snap(2.0, 1100, 120, {"1": ("main", 70, 14, 1), "2": ("worker", 50, 26, 5)}),
            snap(4.0, 1200, 140, {"1": ("main", 80, 20, 2), "2": ("worker", 60, 30, 5)}),
        ]

    def test_process_ms_per_s_and_share_of_all_cpus(self) -> None:
        intervals = lr.compute_intervals(self.two_thread_run(), CLK_TCK)
        self.assertEqual(len(intervals), 2)
        # 20 ticks = 200 ms over 2 s = 100 ms/s; 20 of 100 total ticks = 20%.
        self.assertAlmostEqual(intervals[0].proc_ms_per_s, 100.0)
        self.assertAlmostEqual(intervals[0].proc_share_pct, 20.0)

    def test_thread_deltas(self) -> None:
        interval = lr.compute_intervals(self.two_thread_run(), CLK_TCK)[0]
        main, worker = interval.threads["1"], interval.threads["2"]
        self.assertEqual((main.delta_ticks, main.status), (10, "present"))
        self.assertAlmostEqual(main.ms_per_s, 50.0)
        self.assertAlmostEqual(worker.share_pct, 10.0)
        self.assertEqual((worker.voluntary, worker.nonvoluntary), (6, 3))
        self.assertAlmostEqual(interval.unattributed_ms_per_s, 0.0)

    def test_thread_that_appears_mid_run_is_attributed_in_full(self) -> None:
        snaps = [
            snap(0.0, 1000, 100, {"1": ("main", 60, 0, 0)}),
            snap(2.0, 1100, 118, {"1": ("main", 70, 0, 0), "9": ("late", 8, 3, 1)}),
        ]
        interval = lr.compute_intervals(snaps, CLK_TCK)[0]
        late = interval.threads["9"]
        self.assertEqual((late.delta_ticks, late.status), (8, "appeared"))
        self.assertEqual((late.voluntary, late.nonvoluntary), (3, 1))
        self.assertAlmostEqual(interval.unattributed_ms_per_s, 0.0)

    def test_thread_that_exits_mid_run_is_recorded_and_its_time_unattributed(self) -> None:
        snaps = [
            snap(0.0, 1000, 100, {"1": ("main", 60, 0, 0), "2": ("gone", 40, 0, 0)}),
            snap(2.0, 1100, 130, {"1": ("main", 70, 0, 0)}),
        ]
        interval = lr.compute_intervals(snaps, CLK_TCK)[0]
        self.assertEqual(interval.exited, {"2": "gone"})
        self.assertNotIn("2", interval.threads)
        # Process time 30 ticks, attributed 10: 20 ticks = 200 ms over 2 s.
        self.assertAlmostEqual(interval.unattributed_ms_per_s, 100.0)

    def test_zero_total_ticks_gives_no_share_not_a_crash(self) -> None:
        snaps = [snap(0.0, 1000, 10, {"1": ("m", 1, 0, 0)}), snap(2.0, 1000, 12, {"1": ("m", 3, 0, 0)})]
        interval = lr.compute_intervals(snaps, CLK_TCK)[0]
        self.assertIsNone(interval.proc_share_pct)
        self.assertIsNone(interval.threads["1"].share_pct)

    def test_non_advancing_clock_interval_is_skipped(self) -> None:
        snaps = [snap(1.0, 0, 0, {}), snap(1.0, 10, 1, {})]
        self.assertEqual(lr.compute_intervals(snaps, CLK_TCK), [])

    def test_gpu_delta_is_ms_per_second(self) -> None:
        snaps = [
            snap(0.0, 1000, 0, {}, gpu_ns=1_000_000_000),
            snap(2.0, 1100, 0, {}, gpu_ns=1_040_000_000),
        ]
        self.assertAlmostEqual(lr.compute_intervals(snaps, CLK_TCK)[0].gpu_ms_per_s, 20.0)

    def test_gpu_is_unavailable_not_zero_when_a_counter_is_missing(self) -> None:
        snaps = [snap(0.0, 1000, 0, {}, gpu_ns=None), snap(2.0, 1100, 0, {}, gpu_ns=5)]
        self.assertIsNone(lr.compute_intervals(snaps, CLK_TCK)[0].gpu_ms_per_s)

    def test_gpu_counter_going_backwards_is_unavailable(self) -> None:
        snaps = [snap(0.0, 1000, 0, {}, gpu_ns=100), snap(2.0, 1100, 0, {}, gpu_ns=50)]
        self.assertIsNone(lr.compute_intervals(snaps, CLK_TCK)[0].gpu_ms_per_s)


class AggregationTests(unittest.TestCase):
    def test_min_median_max(self) -> None:
        self.assertEqual(lr.min_median_max([3.0, 1.0, 2.0]), (1.0, 2.0, 3.0))
        self.assertEqual(lr.min_median_max([1.0, 2.0, 3.0, 10.0]), (1.0, 2.5, 10.0))
        self.assertIsNone(lr.min_median_max([]))

    def test_btop_equivalent_default_is_share_of_all_cpus(self) -> None:
        self.assertAlmostEqual(lr.btop_equivalent_pct(0.3, 16, False), 0.3)
        self.assertAlmostEqual(lr.btop_equivalent_pct(0.3, 16, None), 0.3)

    def test_btop_equivalent_per_core_scales_by_cpu_count(self) -> None:
        # One saturated core of 16 is a 6.25% share and reads 100% per core.
        self.assertAlmostEqual(lr.btop_equivalent_pct(6.25, 16, True), 100.0)
        self.assertIsNone(lr.btop_equivalent_pct(None, 16, True))

    def test_thread_summary_totals_over_the_whole_reading(self) -> None:
        snaps = [
            snap(0.0, 1000, 100, {"1": ("main", 60, 0, 0), "2": ("worker", 40, 0, 0)}),
            snap(2.0, 1100, 120, {"1": ("main", 70, 4, 0), "2": ("worker", 50, 0, 0)}),
            snap(4.0, 1200, 140, {"1": ("main", 80, 8, 2), "2": ("worker", 60, 0, 0)}),
        ]
        summaries = lr.summarise_threads(lr.compute_intervals(snaps, CLK_TCK), CLK_TCK)
        main = next(s for s in summaries if s.tid == "1")
        # 20 ticks = 200 ms over 4 s = 50 ms/s; 20 of 200 total ticks = 10%.
        self.assertAlmostEqual(main.ms_per_s, 50.0)
        self.assertAlmostEqual(main.share_pct, 10.0)
        self.assertAlmostEqual(main.voluntary_per_s, 2.0)
        self.assertAlmostEqual(main.nonvoluntary_per_s, 0.5)
        self.assertEqual(main.notes, [])

    def test_thread_summary_flags_appearing_and_exiting_threads(self) -> None:
        snaps = [
            snap(0.0, 1000, 100, {"1": ("main", 0, 0, 0), "2": ("gone", 40, 0, 0)}),
            snap(2.0, 1100, 130, {"1": ("main", 10, 0, 0), "9": ("late", 4, 0, 0)}),
            snap(4.0, 1200, 140, {"1": ("main", 20, 0, 0), "9": ("late", 10, 0, 0)}),
        ]
        summaries = {s.tid: s for s in lr.summarise_threads(lr.compute_intervals(snaps, CLK_TCK), CLK_TCK)}
        self.assertEqual(set(summaries), {"1", "2", "9"})
        self.assertIn("appeared in interval 1", summaries["9"].notes[0])
        self.assertIn("exited", summaries["2"].notes[0])
        # The late thread's whole 10 ticks are charged over the 4 s reading.
        self.assertAlmostEqual(summaries["9"].ms_per_s, 10 * 10.0 / 4.0)
        # An exited thread has no readable ticks in any interval.
        self.assertAlmostEqual(summaries["2"].ms_per_s, 0.0)

    def test_thread_summary_is_sorted_heaviest_first(self) -> None:
        snaps = [
            snap(0.0, 1000, 0, {"1": ("a", 0, 0, 0), "2": ("b", 0, 0, 0)}),
            snap(2.0, 1100, 0, {"1": ("a", 1, 0, 0), "2": ("b", 9, 0, 0)}),
        ]
        order = [s.tid for s in lr.summarise_threads(lr.compute_intervals(snaps, CLK_TCK), CLK_TCK)]
        self.assertEqual(order, ["2", "1"])

    def test_report_covers_a_run_with_appearing_and_exiting_threads(self) -> None:
        snaps = [
            snap(0.0, 1000, 100, {"1": ("main", 60, 0, 0), "2": ("gone", 40, 0, 0)}),
            snap(2.0, 1100, 130, {"1": ("main", 70, 0, 0), "9": ("late", 4, 0, 0)}),
        ]
        report = lr.format_report(lr.compute_intervals(snaps, CLK_TCK), snaps, 16, CLK_TCK, False)
        for expected in ("== process ==", "== per-interval ==", "== per-thread", "late", "gone", "btop_equivalent_pct"):
            self.assertIn(expected, report)
        self.assertIn("gpu_gfx_ms_per_s: unavailable", report)

    def test_report_with_no_intervals(self) -> None:
        report = lr.format_report([], [], 16, CLK_TCK, None, process_gone=True)
        self.assertIn("no complete interval", report)
        self.assertIn("exited", report)


class FakeProc:
    """A temporary /proc tree for one process."""

    def __init__(self, root: Path, pid: int) -> None:
        self.root, self.pid = root, pid
        (root / str(pid) / "task").mkdir(parents=True)
        (root / str(pid) / "fd").mkdir()
        (root / str(pid) / "fdinfo").mkdir()

    def write_total(self, text: str) -> None:
        (self.root / "stat").write_text(text, encoding="utf-8")

    def write_process(self, comm: str, utime: int, stime: int) -> None:
        (self.root / str(self.pid) / "stat").write_text(stat_line(self.pid, comm, utime, stime), encoding="utf-8")

    def write_thread(self, tid: int, comm: str, utime: int, stime: int, vol: int, nonvol: int) -> None:
        task = self.root / str(self.pid) / "task" / str(tid)
        task.mkdir(exist_ok=True)
        (task / "stat").write_text(stat_line(tid, comm, utime, stime), encoding="utf-8")
        (task / "status").write_text(status_text(vol, nonvol), encoding="utf-8")


class CollectTests(unittest.TestCase):
    def test_collect_snapshot_reads_threads_process_and_total(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeProc(Path(tmp), 50)
            fake.write_total("cpu 100 0 50 800 0 0 0 0 0 0\n")
            fake.write_process("freminal", 25, 5)
            fake.write_thread(50, "freminal", 10, 2, 3, 1)
            fake.write_thread(51, "pty-reader", 15, 3, 7, 0)
            snapshot = lr.collect_snapshot(50, Path(tmp), clock=lambda: 12.5)
        self.assertEqual(snapshot["t"], 12.5)
        self.assertEqual(snapshot["total_ticks"], 950)
        self.assertEqual(snapshot["proc_ticks"], 30)
        self.assertEqual(snapshot["threads"]["51"], {"comm": "pty-reader", "ticks": 18, "vol": 7, "nonvol": 0})
        self.assertIsNone(snapshot["gpu_ns"])
        self.assertEqual(snapshot["gpu_nodes"], [])

    def test_collect_snapshot_skips_a_thread_that_vanishes_mid_read(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeProc(Path(tmp), 50)
            fake.write_total("cpu 1 0 0 0 0 0 0 0\n")
            fake.write_process("freminal", 1, 0)
            fake.write_thread(50, "freminal", 1, 0, 0, 0)
            (Path(tmp) / "50" / "task" / "52").mkdir()  # no stat or status files
            snapshot = lr.collect_snapshot(50, Path(tmp))
        self.assertEqual(set(snapshot["threads"]), {"50"})

    def test_collect_snapshot_reports_a_missing_process(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "stat").write_text("cpu 1 0 0 0 0 0 0 0\n", encoding="utf-8")
            with self.assertRaises(lr.ProcessGone):
                lr.collect_snapshot(999, Path(tmp))

    def test_gpu_counter_is_read_from_render_node_fds_once_per_client(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeProc(Path(tmp), 50)
            fake.write_total("cpu 1 0 0 0 0 0 0 0\n")
            fake.write_process("freminal", 1, 0)
            fake.write_thread(50, "freminal", 1, 0, 0, 0)
            fd_dir = Path(tmp) / "50" / "fd"
            # Two fds on the same DRM client must be counted once; a non-DRM fd is ignored.
            os.symlink("/dev/dri/renderD128", fd_dir / "7")
            os.symlink("/dev/dri/renderD128", fd_dir / "8")
            os.symlink("/dev/null", fd_dir / "9")
            info = "drm-client-id:\t3\ndrm-engine-gfx:\t2000 ns\n"
            (Path(tmp) / "50" / "fdinfo" / "7").write_text(info, encoding="utf-8")
            (Path(tmp) / "50" / "fdinfo" / "8").write_text(info, encoding="utf-8")
            (Path(tmp) / "50" / "fdinfo" / "9").write_text("drm-client-id:\t4\ndrm-engine-gfx:\t999 ns\n", encoding="utf-8")
            snapshot = lr.collect_snapshot(50, Path(tmp))
        self.assertEqual(snapshot["gpu_ns"], 2000)
        self.assertEqual(snapshot["gpu_nodes"], ["/dev/dri/renderD128"])


class SampleTests(unittest.TestCase):
    def test_sample_takes_one_more_snapshot_than_intervals(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeProc(Path(tmp), 50)
            fake.write_total("cpu 1 0 0 0 0 0 0 0\n")
            fake.write_process("freminal", 1, 0)
            fake.write_thread(50, "freminal", 1, 0, 0, 0)
            now = [0.0]
            snapshots, gone = lr.sample(
                50, 6, 2.0, Path(tmp), clock=lambda: now[0], sleep=lambda s: now.__setitem__(0, now[0] + s)
            )
        self.assertFalse(gone)
        self.assertEqual(len(snapshots), 4)
        self.assertEqual([s["t"] for s in snapshots], [0.0, 2.0, 4.0, 6.0])

    def test_sample_rounds_the_interval_count_up(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeProc(Path(tmp), 50)
            fake.write_total("cpu 1 0 0 0 0 0 0 0\n")
            fake.write_process("freminal", 1, 0)
            fake.write_thread(50, "freminal", 1, 0, 0, 0)
            now = [0.0]
            snapshots, _ = lr.sample(
                50, 5, 2.0, Path(tmp), clock=lambda: now[0], sleep=lambda s: now.__setitem__(0, now[0] + s)
            )
        self.assertEqual(len(snapshots), 4)

    def test_sample_stops_cleanly_when_the_process_exits(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeProc(Path(tmp), 50)
            fake.write_total("cpu 1 0 0 0 0 0 0 0\n")
            fake.write_process("freminal", 1, 0)
            fake.write_thread(50, "freminal", 1, 0, 0, 0)
            calls = [0]

            def sleeper(_seconds: float) -> None:
                calls[0] += 1
                if calls[0] == 2:
                    (Path(tmp) / "50" / "stat").unlink()

            snapshots, gone = lr.sample(50, 8, 2.0, Path(tmp), clock=lambda: float(calls[0]), sleep=sleeper)
        self.assertTrue(gone)
        self.assertEqual(len(snapshots), 2)

    def test_a_real_process_can_be_sampled(self) -> None:
        snapshots, gone = lr.sample(os.getpid(), 0.2, 0.1)
        self.assertFalse(gone)
        self.assertGreaterEqual(len(snapshots), 2)
        self.assertTrue(snapshots[0]["threads"])


if __name__ == "__main__":
    unittest.main()
