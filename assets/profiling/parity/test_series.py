#!/usr/bin/env python3
"""Tests for `run-matrix.sh series`, the generalised steady pass, and the
continuous-update workloads (`throughput`, `page-scroll-fast`).

run-matrix.sh and workloads.sh are sourced into a bash subprocess; every step
that would open a window, type, or run perf is replaced by a function that logs
its arguments, and `wtype` / `hyprctl` are fakes first on PATH.

Run with: python3 -m unittest assets/profiling/parity/test_series.py
(or `python3 test_series.py` from this directory).
"""

from __future__ import annotations

import csv
import os
import shutil
import stat
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

PARITY = Path(__file__).resolve().parent
WORKLOADS = PARITY / "workloads.sh"
RUN_MATRIX = PARITY / "run-matrix.sh"
BASH = shutil.which("bash")
JQ = shutil.which("jq")

STEADY_LIST = ["idle-steady", "btop-default", "htop", "watch", "spinner", "status-line"]


def write_executable(path: Path, text: str) -> None:
    path.write_text(text, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


class Harness(unittest.TestCase):
    """A temp dir with fake `wtype` and `hyprctl`, and a way to run bash against
    the sourced scripts."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.work = self.root / "work"
        self.work.mkdir()
        write_executable(self.bin / "wtype", f"#!{BASH}\nprintf '%s\\n' \"$*\" >>'{self.root}/wtype.log'\n")
        write_executable(
            self.bin / "hyprctl",
            f"#!{BASH}\n"
            f"n=$(( $(cat '{self.root}/focus-calls' 2>/dev/null || echo 0) + 1 ))\n"
            f"echo $n >'{self.root}/focus-calls'\n"
            "if (( n > ${FOCUS_LOST_AFTER:-1000} )); then echo '{\"address\":\"0xother\"}'; "
            "else echo '{\"address\":\"0xabc\"}'; fi\n",
        )

    def bash(self, body: str, source: Path = RUN_MATRIX, **env: str) -> subprocess.CompletedProcess:
        environment = dict(os.environ)
        environment["PATH"] = f"{self.bin}:{environment['PATH']}"
        for name in ("PARITY_STEADY_DURATION", "PARITY_STEADY_REPEATS", "PARITY_SERIES_DURATION", "PARITY_SERIES_REPEATS"):
            environment.pop(name, None)
        environment.update(env)
        script = f"source '{source}'\n{textwrap.dedent(body)}"
        return subprocess.run(
            [BASH or "bash", "-c", script],
            capture_output=True,
            text=True,
            env=environment,
            cwd=self.work,
            timeout=60,
            check=False,
        )

    def typed(self) -> list[str]:
        path = self.root / "wtype.log"
        return path.read_text(encoding="utf-8").splitlines() if path.exists() else []

    def log(self, name: str) -> list[str]:
        path = self.root / name
        return path.read_text(encoding="utf-8").splitlines() if path.exists() else []


# Replaces every pass step with a logger, so the orchestration can be observed.
PASS_STUBS = """
run_series_capture() {{ printf '%s\\n' "$*" >>'{root}/capture.log'; printf '%s %s\\n' "$SAMPLE_WARMUP" "$SAMPLE_DURATION/$SAMPLE_REPEATS" >>'{root}/settings.log'; }}
run_steady_frames() {{ printf '%s\\n' "$*" >>'{root}/frames.log'; }}
python3() {{ printf '%s\\n' "$*" >>'{root}/python.log'; printf 'summary text\\n'; }}
"""


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class SeriesArgumentTests(Harness):
    def series(self, args: str, **env: str) -> subprocess.CompletedProcess:
        stubs = PASS_STUBS.format(root=self.root)
        return self.bash(f"{stubs}\nrun_custom_series {args}", **env)

    def test_label_directory_and_workloads_are_passed_to_both_passes(self) -> None:
        out = self.root / "out"
        out.mkdir()
        result = self.series(f"lab {out} throughput sustained-output-varying page-scroll-fast")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("capture.log"), [f"lab {out} throughput sustained-output-varying page-scroll-fast"])
        self.assertEqual(
            self.log("frames.log"), [f"{out} {out}/lab-frames.csv throughput sustained-output-varying page-scroll-fast"]
        )

    def test_the_summary_is_frames_plus_samples_saved_as_label_summary(self) -> None:
        out = self.root / "out"
        out.mkdir()
        result = self.series(f"lab {out} throughput", PARITY_SERIES_REPEATS="4")
        self.assertEqual(result.returncode, 0, result.stderr)
        (call,) = self.log("python.log")
        self.assertIn("summarize.py --expected-repeats 4 --terminals freminal wezterm ghostty --frames", call)
        self.assertTrue(call.endswith(f"{out}/lab-frames.csv {out}/lab-samples.csv"), call)
        self.assertEqual((out / "lab-summary.txt").read_text(encoding="utf-8"), "summary text\n")
        self.assertIn(f"Parity raw results: {out}", result.stdout)

    def test_defaults_are_thirty_seconds_three_repeats_and_a_five_second_warm_up(self) -> None:
        out = self.root / "out"
        out.mkdir()
        self.series(f"lab {out} throughput")
        self.assertEqual(self.log("settings.log"), ["5 30/3"])

    def test_the_series_knobs_override_the_defaults(self) -> None:
        out = self.root / "out"
        out.mkdir()
        self.series(f"lab {out} throughput", PARITY_SERIES_DURATION="12", PARITY_SERIES_REPEATS="2")
        self.assertEqual(self.log("settings.log"), ["5 12/2"])

    def test_the_run_announces_its_size_before_any_window(self) -> None:
        out = self.root / "out"
        out.mkdir()
        result = self.series(f"lab {out} throughput htop", PARITY_SERIES_DURATION="10", PARITY_SERIES_REPEATS="2")
        # 2 workloads x 3 terminals x (2 repeats + 1 frame pass) = 18 windows.
        self.assertIn("The lab run is two passes: 2 CPU repeat(s)", result.stdout)
        self.assertIn("spawn 18 sequential windows", result.stdout)

    def test_flags_are_accepted_anywhere_and_are_not_workloads(self) -> None:
        out = self.root / "out"
        out.mkdir()
        result = self.series(f"--unattended lab {out} --assume-ready throughput")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("capture.log"), [f"lab {out} throughput"])

    def test_an_unknown_workload_is_rejected_before_any_pass(self) -> None:
        result = self.series(f"lab {self.root}/out throughput nonsense")
        self.assertEqual(result.returncode, 2)
        self.assertIn("unknown workload for series: nonsense", result.stderr)
        self.assertIn("page-scroll-fast", result.stderr)  # the known list is shown
        self.assertEqual(self.log("capture.log"), [])
        self.assertEqual(self.log("frames.log"), [])

    def test_the_workloads_that_need_a_person_or_their_own_command_are_rejected(self) -> None:
        for name in ("pointer", "key-latency"):
            with self.subTest(name=name):
                result = self.series(f"lab {self.root}/out {name}")
                self.assertEqual(result.returncode, 2)
                self.assertIn("unknown workload for series", result.stderr)

    def test_a_repeated_workload_is_rejected(self) -> None:
        result = self.series(f"lab {self.root}/out htop htop")
        self.assertEqual(result.returncode, 2)
        self.assertIn("given twice: htop", result.stderr)

    def test_missing_arguments_print_usage(self) -> None:
        for args in ("", "lab", f"lab {self.root}/out"):
            with self.subTest(args=args):
                result = self.series(args)
                self.assertEqual(result.returncode, 2)
                self.assertIn("usage: run-matrix.sh series LABEL OUTPUT_DIR WORKLOAD", result.stderr)
        self.assertEqual(self.log("capture.log"), [])

    def test_a_label_that_cannot_name_a_file_is_rejected(self) -> None:
        for label in ("Bad", "a/b", "-x", "a b"):
            with self.subTest(label=label):
                result = self.series(f"'{label}' {self.root}/out htop")
                self.assertEqual(result.returncode, 2)
                self.assertIn("series LABEL must be", result.stderr)

    def test_bad_knobs_are_rejected_before_any_pass(self) -> None:
        for name, value in (("PARITY_SERIES_DURATION", "0"), ("PARITY_SERIES_REPEATS", "x")):
            with self.subTest(name=name):
                result = self.series(f"lab {self.root}/out htop", **{name: value})
                self.assertEqual(result.returncode, 2)
                self.assertIn("PARITY_SERIES_DURATION and PARITY_SERIES_REPEATS must be positive integers", result.stderr)
        self.assertEqual(self.log("capture.log"), [])

    def test_every_known_workload_is_accepted(self) -> None:
        listing = self.bash('printf "%s\\n" "${PARITY_SERIES_WORKLOADS[@]}"').stdout.split()
        self.assertIn("sustained-output-varying", listing)
        self.assertIn("throughput", listing)
        self.assertIn("page-scroll-fast", listing)
        for name in listing:
            with self.subTest(name=name):
                out = self.root / f"out-{name}"
                out.mkdir()
                self.assertEqual(self.series(f"lab {out} {name}").returncode, 0)

    def test_the_series_command_resolves_the_session_like_the_others(self) -> None:
        text = RUN_MATRIX.read_text(encoding="utf-8")
        self.assertIn("steady | \\\n\t\tseries | latency", text)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class SteadyUnchangedTests(Harness):
    def steady(self, args: str = "", **env: str) -> subprocess.CompletedProcess:
        return self.bash(f"{PASS_STUBS.format(root=self.root)}\nrun_steady {args}", **env)

    def test_steady_runs_its_fixed_list_under_the_steady_label(self) -> None:
        out = self.root / "out"
        out.mkdir()
        result = self.steady(str(out))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("capture.log"), [f"steady {out} " + " ".join(STEADY_LIST)])
        self.assertEqual(self.log("frames.log"), [f"{out} {out}/steady-frames.csv " + " ".join(STEADY_LIST)])
        (call,) = self.log("python.log")
        self.assertTrue(call.endswith(f"--frames {out}/steady-frames.csv {out}/steady-samples.csv"), call)
        self.assertTrue((out / "steady-summary.txt").exists())
        self.assertIn("The steady run is two passes: 3 CPU repeat(s)", result.stdout)
        self.assertIn("spawn 72 sequential windows", result.stdout)

    def test_steady_keeps_its_own_knobs(self) -> None:
        out = self.root / "out"
        out.mkdir()
        self.steady(str(out), PARITY_STEADY_DURATION="9", PARITY_STEADY_REPEATS="2")
        self.assertEqual(self.log("settings.log"), ["5 9/2"])

    def test_steady_ignores_the_series_knobs(self) -> None:
        out = self.root / "out"
        out.mkdir()
        self.steady(str(out), PARITY_SERIES_DURATION="9", PARITY_SERIES_REPEATS="2")
        self.assertEqual(self.log("settings.log"), ["5 30/3"])

    def test_steady_still_rejects_bad_steady_knobs(self) -> None:
        result = self.steady(str(self.root / "out"), PARITY_STEADY_REPEATS="0")
        self.assertEqual(result.returncode, 2)
        self.assertIn("PARITY_STEADY_DURATION and PARITY_STEADY_REPEATS must be positive integers", result.stderr)
        self.assertEqual(self.log("capture.log"), [])


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class ThroughputWorkloadTests(Harness):
    def test_the_script_is_an_unthrottled_seq_loop_with_the_started_marker(self) -> None:
        result = self.bash("parity_throughput_script", source=WORKLOADS)
        lines = result.stdout.splitlines()
        self.assertEqual(lines[0], ': >"${HOME}/workload-started"')
        # `seq` is not piped or captured; the counter append is a builtin.
        self.assertEqual(
            lines[1:], ['while :; do seq 1 100000; printf . >>"${HOME}/lines"; done']
        )

    def test_it_is_a_scripted_workload_written_into_the_isolated_home(self) -> None:
        result = self.bash(
            f"parity_workload_is_scripted throughput && parity_write_workload_script throughput '{self.root}/run' && "
            f"cat '{self.root}/run/home/w.bash'",
            source=WORKLOADS,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("seq 1 100000", result.stdout)

    def test_starting_it_types_only_the_short_sourcing_line(self) -> None:
        result = self.bash(f"parity_start_workload throughput 30 '{self.root}/run'", source=WORKLOADS)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.typed(), [". ~/w.bash -k Return"])
        self.assertTrue((self.root / "run" / "home" / "w.bash").exists())

    def test_the_script_really_loops_and_writes_its_marker(self) -> None:
        script = self.root / "w.bash"
        script.write_text(self.bash("parity_throughput_script", source=WORKLOADS).stdout, encoding="utf-8")
        timeout = shutil.which("timeout")
        if timeout is None:
            self.skipTest("needs timeout")
        result = subprocess.run(
            [timeout, "0.5", BASH or "bash", "-c", f". '{script}'"],
            capture_output=True,
            env={**os.environ, "HOME": str(self.root)},
            check=False,
        )
        self.assertEqual(result.returncode, 124, "the loop must still be running when the timeout fires")
        self.assertTrue((self.root / "workload-started").exists())
        self.assertIn(b"99999\n100000\n", result.stdout, "seq output must have been produced")

    def test_it_needs_a_live_child_like_the_other_loops(self) -> None:
        result = self.bash(
            "parity_shell_has_child() { return 1; }; assert_workload_live throughput 1 'before the interval' /nonexistent",
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("workload throughput is not running", result.stderr)

    def test_it_runs_with_a_steady_cursor(self) -> None:
        result = self.bash("cursor_for_workload throughput; cursor_for_workload page-scroll-fast")
        self.assertEqual(result.stdout.split(), ["steady", "steady"])


EXPECTED_SAMPLE_HEADER = (
    "repeat,workload,terminal,wall_seconds,task_clock_ms,user_task_clock_ms,"
    "kernel_task_clock_ms,cycles,instructions,context_switches,wakeups,gpu_gfx_ns,"
    "grid_rows,grid_cols,gpu_status,exited_tids,lines,lines_wall_seconds"
)

# Stands in for everything capture_collectors reaches outside the files it
# writes: the process tree, perf, sudo and the synthetic input. `perf` and
# `sudo perf` run for 0.3 s and print the counter lines the sample reader looks
# for; the stand-in input loop is the workload, so it advances the line counter
# by three bytes (three completed chunks) while the collectors are running.
CAPTURE_STUBS = """
run_dir='{root}/run'
mkdir -p "${{run_dir}}/home"
printf 'unavailable\\n' >"${{run_dir}}/gpu-process-status"
printf '29 124\\n' >"${{run_dir}}/grid"
parity_pid_csv() {{ printf '1\\n'; }}
parity_tree_tids() {{ printf '1\\n'; }}
parity_wakeup_filter() {{ printf 'pid == 1\\n'; }}
parity_tree_cpu_ticks() {{ printf '10 5\\n'; }}
parity_register_collector() {{ :; }}
perf() {{
	local out=''
	while (($# > 0)); do
		[[ $1 == -o ]] && out=$2
		shift
	done
	printf '600.5,msec,task-clock\\n1,,cycles\\n2,,instructions\\n' >"${{out}}"
	sleep 0.3
}}
sudo() {{
	printf '4,,context-switches\\n5,,sched:sched_wakeup\\n' >&2
	sleep 0.3
}}
start_input_loop() {{ printf '...' >>"${{run_dir}}/home/lines"; }}
finish_input_loop() {{ :; }}
"""


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class LineCounterCaptureTests(Harness):
    def capture(self, workload: str, preseed: bool = True) -> list[dict[str, str]]:
        stubs = CAPTURE_STUBS.format(root=self.root)
        seed = "printf '..' >\"${run_dir}/home/lines\"\n" if preseed else ""
        result = self.bash(
            f"""{stubs}
            {seed}
            SAMPLE_DURATION=1
            printf '%s\\n' "$SAMPLE_CSV_HEADER" >'{self.root}/s.csv'
            capture_collectors "$$" 1 "$run_dir" {workload}
            append_sample_csv '{self.root}/s.csv' 1 {workload} freminal "$run_dir"
            """,
            PARITY_GPU_PCI="none",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        with (self.root / "s.csv").open(newline="", encoding="utf-8") as handle:
            return list(csv.DictReader(handle))

    def test_the_sample_csv_header_ends_with_the_two_line_columns(self) -> None:
        result = self.bash('printf "%s" "$SAMPLE_CSV_HEADER"')
        self.assertEqual(result.stdout, EXPECTED_SAMPLE_HEADER)

    def test_throughput_records_lines_over_the_measured_interval(self) -> None:
        (row,) = self.capture("throughput")
        # Three chunks were counted during the interval; the two bytes already in
        # the file before it are not.
        self.assertEqual(row["lines"], "300000")
        self.assertRegex(row["lines_wall_seconds"], r"^\d+\.\d{6}$")
        self.assertTrue(0.25 <= float(row["lines_wall_seconds"]) < 5.0, row)
        self.assertEqual((self.root / "run" / "lines").read_text().split()[0], "300000")

    def test_an_absent_counter_file_counts_from_zero(self) -> None:
        (row,) = self.capture("throughput", preseed=False)
        self.assertEqual(row["lines"], "300000")

    def test_the_nominal_wall_seconds_column_is_left_alone(self) -> None:
        (row,) = self.capture("throughput")
        self.assertEqual(row["wall_seconds"], "1")
        self.assertEqual(row["task_clock_ms"], "600.5")

    def test_a_workload_without_a_counter_leaves_both_cells_blank(self) -> None:
        (row,) = self.capture("idle-blink")
        self.assertEqual(row["lines"], "")
        self.assertEqual(row["lines_wall_seconds"], "")
        self.assertEqual((self.root / "run" / "lines").read_text(), "")
        # The row still has the right number of cells.
        raw = (self.root / "s.csv").read_text().splitlines()
        self.assertEqual(raw[1].count(","), EXPECTED_SAMPLE_HEADER.count(","))
        self.assertTrue(raw[1].endswith(",0,,"), raw[1])


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class PageScrollWorkloadTests(Harness):
    def loop(self, seconds: int = 12, batch_delay: str = "0", **env: str) -> subprocess.CompletedProcess:
        # The loop's clock is replaced by a counter that only the stub `wtype`
        # advances, one second per batch, so a loop of N seconds types a fixed
        # number of batches however fast or loaded the machine is. Bash's own
        # SECONDS is deliberately not touched: it also advances in real time.
        # `batch_delay` makes each stub batch take real time as well.
        return self.bash(
            "FAKE_NOW=0\n"
            "parity_now_seconds() { printf -v \"$1\" '%s' \"${FAKE_NOW}\"; }\n"
            f"wtype() {{ printf '%s\\n' \"$*\" >>'{self.root}/wtype.log'; FAKE_NOW=$((FAKE_NOW + 1)); sleep {batch_delay}; }}\n"
            f"PARITY_NEW_WINDOW_ADDRESS=0xabc\nparity_page_scroll_loop {seconds}",
            source=WORKLOADS,
            **env,
        )

    def test_keys_go_in_batches_with_shift_held_across_each_batch(self) -> None:
        result = self.loop(seconds=6, PARITY_PAGE_SCROLL_PAGES="5", PARITY_PAGE_SCROLL_BATCH="2")
        self.assertEqual(result.returncode, 0, result.stderr)
        up2 = "-M shift -k Page_Up -s 50 -k Page_Up -m shift"
        up1 = "-M shift -k Page_Up -m shift"
        down2 = "-M shift -k Page_Down -s 50 -k Page_Down -m shift"
        down1 = "-M shift -k Page_Down -m shift"
        self.assertEqual(self.typed(), [up2, up2, up1, down2, down2, down1])

    def test_real_time_passing_between_batches_does_not_end_the_loop_early(self) -> None:
        # Each batch takes 0.6 real seconds but advances the loop's clock by one,
        # so a loop of two seconds is two batches. A loop that followed real time
        # (or had it added to its clock) would type about four.
        result = self.loop(seconds=2, batch_delay="0.6", PARITY_PAGE_SCROLL_PAGES="5", PARITY_PAGE_SCROLL_BATCH="2")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.typed()), 2)

    def test_the_loop_clock_defaults_to_the_shells_seconds(self) -> None:
        result = self.bash("SECONDS=41; parity_now_seconds reading; printf '%s' \"${reading}\"", source=WORKLOADS)
        self.assertEqual(result.stdout.strip(), "41", result.stderr)

    def test_a_sweep_goes_up_by_the_page_count_then_down_by_the_same(self) -> None:
        self.loop(seconds=100, PARITY_PAGE_SCROLL_PAGES="40", PARITY_PAGE_SCROLL_BATCH="20")
        typed = self.typed()
        self.assertEqual([line.count("-k") for line in typed[:4]], [20, 20, 20, 20])
        self.assertTrue(all("Page_Up" in line for line in typed[:2]))
        self.assertTrue(all("Page_Down" in line for line in typed[2:4]))
        self.assertTrue(all("-s 50" in line and line.startswith("-M shift ") and line.endswith(" -m shift") for line in typed))

    def test_the_defaults_are_forty_pages_in_batches_of_twenty(self) -> None:
        self.loop(seconds=100)
        self.assertEqual([line.count("-k") for line in self.typed()[:4]], [20, 20, 20, 20])

    def test_a_batch_never_runs_past_the_loops_time(self) -> None:
        # One second allows 20 keys at 50 ms, however large the batch setting.
        self.loop(seconds=1, PARITY_PAGE_SCROLL_PAGES="100", PARITY_PAGE_SCROLL_BATCH="100")
        (line,) = self.typed()
        self.assertEqual(line.count("-k"), 20)

    def test_the_loop_ends_when_its_time_is_up(self) -> None:
        result = self.loop(seconds=3)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.typed()), 3)

    def test_the_focus_guard_runs_before_every_batch_and_stops_the_loop(self) -> None:
        result = self.loop(seconds=30, FOCUS_LOST_AFTER="2")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(len(self.typed()), 2)
        self.assertIn("focus left spawned window", result.stderr)

    def test_one_wtype_invocation_per_batch_not_per_key(self) -> None:
        self.loop(seconds=2)
        self.assertEqual(len(self.typed()), 2, "two batches of 20 keys, so two wtype runs and two keymap uploads")

    def test_the_cadence_is_faster_than_the_scrollback_workload(self) -> None:
        text = WORKLOADS.read_text(encoding="utf-8")
        body = text.split("parity_page_scroll_loop() {")[1].split("\n}\n")[0]
        self.assertIn("-s 50", body)
        self.assertIn("sleep 0.25", text.split("parity_scroll_loop() {")[1].split("\n}\n")[0])

    def test_its_scrollback_is_preloaded_by_typing_seq(self) -> None:
        result = self.bash(
            "parity_focus_guard() { :; }; LAUNCHED_SHELL_PID=1; prepare_workload_before_warmup page-scroll-fast /nonexistent",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.typed(), ["seq 1 20000 -k Return"])

    def test_the_cpu_pass_starts_the_scroll_loop_as_its_input(self) -> None:
        result = self.bash(
            f"""
            SAMPLE_DURATION=2
            sleep() {{ :; }}
            parity_page_scroll_loop() {{ echo "loop $1" >>'{self.root}/loops'; command sleep 1; }}
            start_input_loop page-scroll-fast
            wait "${{INPUT_LOOP_PID}}" || true
            """
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("loops"), ["loop 2"])

    def test_the_frame_pass_runs_the_loop_for_the_interval_instead_of_waiting(self) -> None:
        result = self.bash(
            f"""
            interaction_notice() {{ :; }}
            frame_window_open() {{ FRAME_RUN_DIR='{self.root}'; FRAME_LOG='{self.root}/t.log'; : >"$FRAME_LOG"; LAUNCHED_SHELL_PID=1; }}
            frame_window_close() {{ :; }}
            assert_workload_live() {{ :; }}
            sleep() {{ printf '%s\\n' "$1" >>'{self.root}/sleeps'; }}
            parity_page_scroll_loop() {{ echo looped >>'{self.root}/loops'; command sleep 1; }}
            python3() {{ echo "0,0,0,0"; }}
            SAMPLE_DURATION=7
            : >'{self.root}/frames.csv'
            capture_frames_one '{self.root}' page-scroll-fast freminal '{self.root}/frames.csv'
            """
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("loops"), ["looped"])
        self.assertNotIn("7", self.log("sleeps"), "the loop is the interval timer; no separate sleep")
        self.assertTrue(self.log("frames.csv")[0].startswith("page-scroll-fast,freminal,"))

    def test_a_workload_without_input_still_just_waits_in_the_frame_pass(self) -> None:
        result = self.bash(
            f"""
            interaction_notice() {{ :; }}
            frame_window_open() {{ FRAME_RUN_DIR='{self.root}'; FRAME_LOG='{self.root}/t.log'; : >"$FRAME_LOG"; LAUNCHED_SHELL_PID=1; }}
            frame_window_close() {{ :; }}
            assert_workload_live() {{ :; }}
            sleep() {{ printf '%s\\n' "$1" >>'{self.root}/sleeps'; }}
            python3() {{ echo "0,0,0,0"; }}
            SAMPLE_DURATION=7
            : >'{self.root}/frames.csv'
            capture_frames_one '{self.root}' status-line freminal '{self.root}/frames.csv'
            """
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("sleeps"), ["7"])


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class VaryingOutputInSeriesTests(Harness):
    def test_sustained_output_varying_is_a_series_workload(self) -> None:
        self.assertEqual(self.bash("parity_workload_known sustained-output-varying").returncode, 0)

    def test_it_types_the_advancing_seq_loop(self) -> None:
        result = self.bash(f"parity_start_workload sustained-output-varying 30 '{self.root}/run'", source=WORKLOADS)
        self.assertEqual(result.returncode, 0, result.stderr)
        (line,) = self.typed()
        self.assertIn("seq $n $((n + 199))", line)
        self.assertIn("n=$((n + 200))", line)

    def test_the_cpu_pass_and_the_frame_pass_prepare_it_the_same_way(self) -> None:
        result = self.bash(
            f"""
            parity_focus_guard() {{ :; }}
            LAUNCHED_SHELL_PID=1
            prepare_workload_before_warmup sustained-output-varying '{self.root}/run'
            """
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.typed()), 1)
        self.assertIn("seq $n", self.typed()[0])

    def test_it_needs_a_live_child(self) -> None:
        result = self.bash(
            "parity_shell_has_child() { return 1; }; assert_workload_live sustained-output-varying 1 'before the interval' /x",
        )
        self.assertEqual(result.returncode, 1)

    def test_its_cursor_is_unchanged(self) -> None:
        self.assertEqual(self.bash("cursor_for_workload sustained-output-varying").stdout.strip(), "blink")


if __name__ == "__main__":
    unittest.main()
