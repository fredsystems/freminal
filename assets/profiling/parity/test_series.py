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
import signal
import stat
import subprocess
import tempfile
import textwrap
import time
import unittest
from pathlib import Path

PARITY = Path(__file__).resolve().parent
WORKLOADS = PARITY / "workloads.sh"
RUN_MATRIX = PARITY / "run-matrix.sh"
BASH = shutil.which("bash")
JQ = shutil.which("jq")
TIMEOUT = shutil.which("timeout")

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

    def test_a_threads_csv_beside_the_samples_is_passed_to_the_summary(self) -> None:
        out = self.root / "out"
        out.mkdir()
        (out / "lab-threads.csv").write_text("workload,terminal,repeat,tid,comm,cpu_ms\n", encoding="utf-8")
        result = self.series(f"lab {out} throughput")
        self.assertEqual(result.returncode, 0, result.stderr)
        (call,) = self.log("python.log")
        self.assertIn(f"--threads {out}/lab-threads.csv --frames {out}/lab-frames.csv", call)
        self.assertTrue(call.endswith(f"{out}/lab-samples.csv"), call)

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
    "grid_rows,grid_cols,gpu_status,exited_tids,lines,lines_wall_seconds,bytes,reader_reads"
)
EXPECTED_THREADS_HEADER = "workload,terminal,repeat,tid,comm,cpu_ms"

# The process id of the stand-in terminal and the fake /proc tree it lives in.
FAKE_PID = 4242

# Stands in for everything capture_collectors reaches outside the files it
# writes: the process tree, perf, sudo and the synthetic input. `perf` and
# `sudo perf` run for 0.3 s and print the counter lines the sample reader looks
# for, and `sudo` logs its arguments; the stand-in input loop is the workload, so
# it advances the line counter by three bytes (three completed chunks) and runs
# the per-thread hook (which moves the fake schedstat files) while the collectors
# are running. Per-thread CPU is read from the fake /proc tree.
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
	printf '%s\\n' "$*" >>'{root}/sudo.log'
	if [[ "$*" == *syscalls:sys_enter_read* ]]; then
		printf '7000,,syscalls:sys_enter_read\\n' >&2
	else
		printf '4,,context-switches\\n5,,sched:sched_wakeup\\n' >&2
	fi
	sleep 0.3
}}
start_input_loop() {{
	printf '...' >>"${{run_dir}}/home/lines"
	if [[ -f '{root}/hook.sh' ]]; then . '{root}/hook.sh'; fi
}}
finish_input_loop() {{ :; }}
"""


class CaptureHarness(Harness):
    """Runs the real capture_collectors and append_sample_csv over the stubs."""

    def make_threads(self, threads: dict[int, tuple[str, int | None]]) -> Path:
        """A fake /proc/FAKE_PID/task tree: tid -> (comm, schedstat run ns).

        A run time of None leaves the thread without a schedstat file, as one that
        exited between the listing and the read would be.
        """
        task = self.root / "proc" / str(FAKE_PID) / "task"
        for tid, (comm, run_ns) in threads.items():
            directory = task / str(tid)
            directory.mkdir(parents=True)
            (directory / "comm").write_text(comm + "\n", encoding="utf-8")
            if run_ns is not None:
                (directory / "schedstat").write_text(f"{run_ns} 3 4\n", encoding="utf-8")
        return task

    def set_after(self, run_ns: dict[int, int]) -> None:
        """Move the fake schedstat files while the collectors are running."""
        task = self.root / "proc" / str(FAKE_PID) / "task"
        lines = [f"printf '%s 0 0\\n' {ns} >'{task}/{tid}/schedstat'" for tid, ns in run_ns.items()]
        (self.root / "hook.sh").write_text("\n".join(lines) + "\n", encoding="utf-8")

    def capture(
        self, workload: str, terminal: str = "wezterm", preseed: bool = True, extra: str = ""
    ) -> subprocess.CompletedProcess:
        stubs = CAPTURE_STUBS.format(root=self.root) + extra
        seed = "printf '..' >\"${run_dir}/home/lines\"\n" if preseed else ""
        return self.bash(
            f"""{stubs}
            {seed}
            SAMPLE_DURATION=1
            parity_write_csv_headers '{self.root}/s-samples.csv'
            capture_collectors {FAKE_PID} 1 "$run_dir" {workload} {terminal} || exit 7
            append_sample_csv '{self.root}/s-samples.csv' 1 {workload} {terminal} "$run_dir"
            """,
            PARITY_GPU_PCI="none",
            PARITY_PROC_ROOT=str(self.root / "proc"),
        )

    def rows(self, result: subprocess.CompletedProcess, name: str = "s-samples.csv") -> list[dict[str, str]]:
        self.assertEqual(result.returncode, 0, result.stderr)
        with (self.root / name).open(newline="", encoding="utf-8") as handle:
            return list(csv.DictReader(handle))

    def sudo_calls(self) -> list[str]:
        return self.log("sudo.log")


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class LineCounterCaptureTests(CaptureHarness):
    def one_row(self, workload: str, terminal: str = "wezterm", preseed: bool = True) -> dict[str, str]:
        self.make_threads({FAKE_PID: ("wezterm", 1_000_000_000)})
        (row,) = self.rows(self.capture(workload, terminal, preseed))
        return row

    def test_the_sample_csv_header_ends_with_the_line_bytes_and_reader_columns(self) -> None:
        result = self.bash('printf "%s" "$SAMPLE_CSV_HEADER"')
        self.assertEqual(result.stdout, EXPECTED_SAMPLE_HEADER)

    def test_throughput_records_lines_over_the_measured_interval(self) -> None:
        row = self.one_row("throughput")
        # Three chunks were counted during the interval; the two bytes already in
        # the file before it are not.
        self.assertEqual(row["lines"], "300000")
        self.assertRegex(row["lines_wall_seconds"], r"^\d+\.\d{6}$")
        self.assertTrue(0.25 <= float(row["lines_wall_seconds"]) < 5.0, row)
        self.assertEqual((self.root / "run" / "lines").read_text().split()[:1], ["300000"])

    def test_throughput_records_the_bytes_the_terminal_read(self) -> None:
        # Three counter bytes of 588895 output bytes plus one CR per line.
        row = self.one_row("throughput")
        self.assertEqual(row["bytes"], str(3 * 688895))
        self.assertEqual((self.root / "run" / "lines").read_text().split()[2], "2066685")

    def test_an_absent_counter_file_counts_from_zero(self) -> None:
        row = self.one_row("throughput", preseed=False)
        self.assertEqual(row["lines"], "300000")

    def test_the_nominal_wall_seconds_column_is_left_alone(self) -> None:
        row = self.one_row("throughput")
        self.assertEqual(row["wall_seconds"], "1")
        self.assertEqual(row["task_clock_ms"], "600.5")

    def test_a_workload_without_a_counter_leaves_the_line_and_byte_cells_blank(self) -> None:
        row = self.one_row("idle-blink")
        for column in ("lines", "lines_wall_seconds", "bytes", "reader_reads"):
            self.assertEqual(row[column], "", column)
        self.assertEqual((self.root / "run" / "lines").read_text(), "")
        # The row still has the right number of cells.
        raw = (self.root / "s-samples.csv").read_text().splitlines()
        self.assertEqual(raw[1].count(","), EXPECTED_SAMPLE_HEADER.count(","))
        self.assertTrue(raw[1].endswith(",0,,,,"), raw[1])


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class ThreadSnapshotTests(CaptureHarness):
    def snapshot(self) -> list[list[str]]:
        result = self.bash(
            f"parity_thread_snapshot {FAKE_PID}", PARITY_PROC_ROOT=str(self.root / "proc")
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return [line.split("\t") for line in result.stdout.splitlines()]

    def test_every_thread_gives_its_tid_comm_and_run_nanoseconds(self) -> None:
        self.make_threads({FAKE_PID: ("freminal", 5_000_000), 4300: ("freminal-pty-re", 123)})
        self.assertEqual(
            sorted(self.snapshot()),
            [[str(FAKE_PID), "freminal", "5000000"], ["4300", "freminal-pty-re", "123"]],
        )

    def test_only_the_first_schedstat_field_is_the_run_time(self) -> None:
        self.make_threads({FAKE_PID: ("freminal", 99)})
        (self.root / "proc" / str(FAKE_PID) / "task" / str(FAKE_PID) / "schedstat").write_text(
            "99 111111 222222\n", encoding="utf-8"
        )
        self.assertEqual(self.snapshot(), [[str(FAKE_PID), "freminal", "99"]])

    def test_a_comm_with_commas_and_spaces_is_kept_whole(self) -> None:
        self.make_threads({FAKE_PID: ('a,b "c" d', 7)})
        self.assertEqual(self.snapshot(), [[str(FAKE_PID), 'a,b "c" d', "7"]])

    def test_a_tab_in_a_comm_becomes_a_space(self) -> None:
        self.make_threads({FAKE_PID: ("a\tb", 7)})
        self.assertEqual(self.snapshot(), [[str(FAKE_PID), "a b", "7"]])

    def test_a_thread_that_vanished_between_listing_and_reading_is_skipped(self) -> None:
        # One has no schedstat, one has no comm, one has an unreadable schedstat.
        self.make_threads({FAKE_PID: ("freminal", 1), 4300: ("gone", None)})
        task = self.root / "proc" / str(FAKE_PID) / "task"
        (task / "4301").mkdir()
        (task / "4301" / "schedstat").write_text("5 0 0\n", encoding="utf-8")
        (task / "4302").mkdir()
        (task / "4302" / "comm").write_text("odd\n", encoding="utf-8")
        (task / "4302" / "schedstat").write_text("not-a-number\n", encoding="utf-8")
        self.assertEqual(self.snapshot(), [[str(FAKE_PID), "freminal", "1"]])

    def test_a_process_with_no_task_directory_gives_nothing(self) -> None:
        self.assertEqual(self.snapshot(), [])


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class ReaderThreadLookupTests(Harness):
    def lookup(self, records: list[str]) -> subprocess.CompletedProcess:
        path = self.root / "before"
        path.write_text("".join(record + "\n" for record in records), encoding="utf-8")
        return self.bash(f"parity_reader_tid '{path}'")

    def test_the_one_thread_with_the_reader_prefix_is_found(self) -> None:
        result = self.lookup(
            ["10\tfreminal\t5", "11\tfreminal-pty-re\t6", "12\tfreminal-pty-co\t7"]
        )
        self.assertEqual((result.returncode, result.stdout), (0, "11\n"))

    def test_the_prefix_is_matched_at_the_start_only(self) -> None:
        result = self.lookup(["10\tfreminal\t5", "11\tmy-freminal-pty-re\t6"])
        self.assertEqual(result.returncode, 1)

    def test_no_reader_thread_is_a_failure_that_says_so(self) -> None:
        result = self.lookup(["10\tfreminal\t5", "12\tfreminal-pty-co\t7"])
        self.assertEqual((result.returncode, result.stdout), (1, ""))
        self.assertIn("expected exactly one thread named freminal-pty-re*, found 0", result.stderr)

    def test_two_reader_threads_are_a_failure_that_says_so(self) -> None:
        result = self.lookup(["10\tfreminal-pty-re\t5", "11\tfreminal-pty-re\t6"])
        self.assertEqual((result.returncode, result.stdout), (1, ""))
        self.assertIn("found 2", result.stderr)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class ThreadRowsTests(Harness):
    def rows(self, before: list[str], after: list[str]) -> list[str]:
        (self.root / "before").write_text("".join(r + "\n" for r in before), encoding="utf-8")
        (self.root / "after").write_text("".join(r + "\n" for r in after), encoding="utf-8")
        result = self.bash(
            f"parity_threads_rows 2 throughput freminal '{self.root}/before' '{self.root}/after'"
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.splitlines()

    def test_the_cpu_is_the_difference_in_milliseconds_with_six_decimals(self) -> None:
        self.assertEqual(
            self.rows(["10\tfreminal\t1000000000"], ["10\tfreminal\t1002345678"]),
            ['throughput,freminal,2,10,"freminal",2.345678'],
        )

    def test_a_thread_in_only_one_snapshot_has_no_row(self) -> None:
        self.assertEqual(
            self.rows(
                ["10\tkept\t0", "11\texited\t0"], ["10\tkept\t1000000", "12\tnew\t0"]
            ),
            ['throughput,freminal,2,10,"kept",1.000000'],
        )

    def test_rows_are_ordered_by_tid_numerically(self) -> None:
        records = ["100\tc\t0", "9\ta\t0", "10\tb\t0"]
        rows = self.rows(records, [r[:-1] + "1000000" for r in records])
        self.assertEqual([row.split(",")[3] for row in rows], ["9", "10", "100"])

    def test_an_empty_before_snapshot_gives_no_rows_and_no_error(self) -> None:
        self.assertEqual(self.rows([], ["10\tfreminal\t5"]), [])

    def test_an_empty_after_snapshot_gives_no_rows_and_no_error(self) -> None:
        self.assertEqual(self.rows(["10\tfreminal\t5"], []), [])

    def test_the_comm_is_always_quoted_and_embedded_quotes_are_doubled(self) -> None:
        self.assertEqual(
            self.rows(['10\ta,b "c"\t0'], ['10\ta,b "c"\t500000']),
            ['throughput,freminal,2,10,"a,b ""c""",0.500000'],
        )

    def test_a_comm_with_spaces_stays_one_field_for_a_csv_reader(self) -> None:
        (row,) = csv.reader(
            self.rows(["10\ta b, \"c\"\t0"], ["10\ta b, \"c\"\t500000"])
        )
        self.assertEqual(row[4], 'a b, "c"')
        self.assertEqual(len(row), 6)

    def test_csv_headers_and_the_threads_path(self) -> None:
        result = self.bash(
            f"parity_write_csv_headers '{self.root}/x-samples.csv'; "
            f"parity_threads_csv_path '{self.root}/x-samples.csv'"
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, f"{self.root}/x-threads.csv\n")
        self.assertEqual(
            (self.root / "x-samples.csv").read_text(), EXPECTED_SAMPLE_HEADER + "\n"
        )
        self.assertEqual(
            (self.root / "x-threads.csv").read_text(), EXPECTED_THREADS_HEADER + "\n"
        )


THREADS = {
    FAKE_PID: ("freminal", 1_000_000_000),
    FAKE_PID + 1: ("freminal-pty-re", 2_000_000_000),
    FAKE_PID + 2: ("freminal-pty-co", 3_000_000_000),
}


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class ThreadCaptureTests(CaptureHarness):
    def freminal(self, workload: str = "throughput", terminal: str = "freminal") -> subprocess.CompletedProcess:
        self.make_threads(THREADS)
        self.set_after(
            {FAKE_PID: 1_500_000_000, FAKE_PID + 1: 2_250_000_000, FAKE_PID + 2: 3_000_000_000}
        )
        return self.capture(workload, terminal)

    def test_threads_rows_are_written_beside_the_samples_csv(self) -> None:
        result = self.freminal()
        self.assertEqual(len(self.rows(result)), 1)
        self.assertEqual(
            (self.root / "s-threads.csv").read_text().splitlines(),
            [
                EXPECTED_THREADS_HEADER,
                f'throughput,freminal,1,{FAKE_PID},"freminal",500.000000',
                f'throughput,freminal,1,{FAKE_PID + 1},"freminal-pty-re",250.000000',
                f'throughput,freminal,1,{FAKE_PID + 2},"freminal-pty-co",0.000000',
            ],
        )

    def test_a_freminal_build_counts_reads_on_exactly_its_reader_thread(self) -> None:
        for terminal in ("freminal", "freminal-base"):
            with self.subTest(terminal=terminal):
                (self.root / "sudo.log").unlink(missing_ok=True)
                self.assertEqual(len(self.rows(self.freminal(terminal=terminal))), 1)
                (reader,) = [c for c in self.sudo_calls() if "sys_enter_read" in c]
                self.assertIn(f"-t {FAKE_PID + 1} ", reader)
                self.assertIn("-e syscalls:sys_enter_read", reader)
                self.assertIn("--timeout 1000", reader)
                shutil.rmtree(self.root / "proc")
                shutil.rmtree(self.root / "run")
                (self.root / "s-samples.csv").unlink()

    def test_the_sample_carries_the_reader_read_count_and_bytes(self) -> None:
        (row,) = self.rows(self.freminal())
        self.assertEqual(row["reader_reads"], "7000")
        self.assertEqual(row["bytes"], str(3 * 688895))
        self.assertEqual((self.root / "run" / "reader-reads.csv").read_text(), "7000,,syscalls:sys_enter_read\n")

    def test_a_freminal_workload_without_a_counter_still_has_reader_reads(self) -> None:
        (row,) = self.rows(self.freminal("idle-blink"))
        self.assertEqual((row["reader_reads"], row["bytes"], row["lines"]), ("7000", "", ""))

    def test_threads_counter_and_clock_are_read_in_the_same_order_at_both_ends(self) -> None:
        # Each stand-in takes 0.15 s and then reports the time it finished at, so
        # a different order at the two ends would show as different interval
        # lengths. The thread CPU is the time read from the snapshot (in ns), the
        # lines are the milliseconds read from the counter (one line per
        # millisecond), and the clock is the third.
        self.make_threads({FAKE_PID: ("wezterm", 0)})
        result = self.capture(
            "throughput",
            "wezterm",
            extra="""
            parity_workload_counter_unit() { printf '1\\n'; }
            parity_workload_counter_bytes() { printf '1\\n'; }
            parity_thread_snapshot() {
                sleep 0.15
                printf '%s\\t%s\\t%s\\n' 1 stand-in "$(( ${EPOCHREALTIME/[.,]/} * 1000 ))"
            }
            parity_line_counter_bytes() {
                sleep 0.15
                printf '%s\\n' "$(( ${EPOCHREALTIME/[.,]/} / 1000 ))"
            }
            """,
        )
        (row,) = self.rows(result)
        (thread,) = self.rows(result, "s-threads.csv")
        counter_seconds = float(row["lines"]) / 1000.0
        clock_seconds = float(row["lines_wall_seconds"])
        thread_seconds = float(thread["cpu_ms"]) / 1000.0
        self.assertAlmostEqual(counter_seconds, clock_seconds, delta=0.05)
        self.assertAlmostEqual(thread_seconds, clock_seconds, delta=0.05)

    def test_a_peer_starts_no_reader_collector_and_needs_no_reader_thread(self) -> None:
        self.make_threads({FAKE_PID: ("wezterm-gui", 1_000_000_000)})
        self.set_after({FAKE_PID: 1_100_000_000})
        (row,) = self.rows(self.capture("throughput", "wezterm"))
        self.assertEqual(row["reader_reads"], "")
        self.assertFalse([c for c in self.sudo_calls() if "sys_enter_read" in c])
        self.assertFalse((self.root / "run" / "reader-reads.csv").exists())
        self.assertEqual(
            (self.root / "s-threads.csv").read_text().splitlines()[1:],
            [f'throughput,wezterm,1,{FAKE_PID},"wezterm-gui",100.000000'],
        )

    def test_no_reader_thread_fails_the_sample_before_any_collector_starts(self) -> None:
        self.make_threads({FAKE_PID: ("freminal", 1)})
        result = self.capture("throughput", "freminal")
        self.assertEqual(result.returncode, 7)
        self.assertIn("expected exactly one thread named freminal-pty-re*, found 0", result.stderr)
        self.assertEqual((self.root / "run" / "collector-stage").read_text(), "invalid-reader-thread\n")
        self.assertEqual(self.sudo_calls(), [])
        self.assertEqual((self.root / "s-samples.csv").read_text().splitlines(), [EXPECTED_SAMPLE_HEADER])

    def test_two_reader_threads_fail_the_sample(self) -> None:
        self.make_threads({FAKE_PID: ("freminal-pty-re", 1), FAKE_PID + 1: ("freminal-pty-re", 2)})
        result = self.capture("throughput", "freminal-base")
        self.assertEqual(result.returncode, 7)
        self.assertIn("found 2", result.stderr)
        self.assertEqual(self.sudo_calls(), [])


PACED_WORKLOADS = ("throughput-paced-light", "throughput-paced-heavy")


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class PacedRateCheckTests(CaptureHarness):
    """capture_collectors invalidates a paced sample that missed its rate."""

    def captured(self, workload: str, figures: str) -> subprocess.CompletedProcess:
        # The line figures are replaced by exact ones, so the achieved rate is
        # exact: 8,000,000 lines over 10 s is 800,000 lines/s, the light target.
        for leftover in ("proc", "run"):
            shutil.rmtree(self.root / leftover, ignore_errors=True)
        self.make_threads({FAKE_PID: ("wezterm", 1_000_000_000)})
        return self.capture(
            workload, extra=f"parity_line_figures() {{ printf '%s\\n' '{figures}'; }}\n"
        )

    def test_the_target_rate_is_accepted(self) -> None:
        result = self.captured("throughput-paced-light", "8000000 10.000000")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.root / "run" / "collector-stage").read_text(), "complete\n")

    def test_the_edges_of_the_tolerance_are_accepted(self) -> None:
        for figures in ("8160000 10.000000", "7840000 10.000000"):
            with self.subTest(figures=figures):
                result = self.captured("throughput-paced-light", figures)
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_rate_too_high_or_too_low_invalidates_the_sample(self) -> None:
        for figures, achieved in (
            ("9600000 10.000000", "960000.0"),
            ("6400000 10.000000", "640000.0"),
            ("8160001 10.000000", "816000.1"),
            ("7839999 10.000000", "783999.9"),
        ):
            with self.subTest(figures=figures):
                result = self.captured("throughput-paced-light", figures)
                self.assertEqual(result.returncode, 7)
                self.assertIn(
                    "throughput-paced-light missed its rate: target 800000 lines/s, "
                    f"achieved {achieved} lines/s (tolerance 2%); sample is invalid",
                    result.stderr,
                )
                self.assertEqual(
                    (self.root / "run" / "collector-stage").read_text(), "paced-rate-missed\n"
                )

    def test_the_heavy_target_is_its_own(self) -> None:
        self.assertEqual(self.captured("throughput-paced-heavy", "19000000 10.000000").returncode, 0)
        result = self.captured("throughput-paced-heavy", "1000000 10.000000")
        self.assertEqual(result.returncode, 7)
        self.assertIn("target 1900000 lines/s", result.stderr)

    def test_an_unpaced_workload_is_never_rate_checked(self) -> None:
        result = self.captured("throughput", "10 10.000000")
        self.assertEqual(result.returncode, 0, result.stderr)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class PacedWorkloadWiringTests(Harness):
    def test_both_are_listed_for_series(self) -> None:
        listing = self.bash('printf "%s\\n" "${PARITY_SERIES_WORKLOADS[@]}"').stdout.split()
        for workload in PACED_WORKLOADS:
            self.assertIn(workload, listing)

    def test_series_accepts_them_and_passes_them_on(self) -> None:
        out = self.root / "out"
        out.mkdir()
        result = self.bash(
            PASS_STUBS.format(root=self.root)
            + f"\nrun_custom_series lab {out} throughput throughput-paced-light throughput-paced-heavy"
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.log("capture.log"),
            [f"lab {out} throughput throughput-paced-light throughput-paced-heavy"],
        )

    def test_they_are_scripted_workloads_written_into_the_isolated_home(self) -> None:
        for workload in PACED_WORKLOADS:
            with self.subTest(workload=workload):
                result = self.bash(
                    f"parity_workload_is_scripted {workload} && "
                    f"parity_write_workload_script {workload} '{self.root}/run-{workload}' && "
                    f"cat '{self.root}/run-{workload}/home/w.bash'",
                    source=WORKLOADS,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn("pace_block=", result.stdout)

    def test_starting_one_types_only_the_short_sourcing_line(self) -> None:
        for workload in PACED_WORKLOADS:
            with self.subTest(workload=workload):
                (self.root / "wtype.log").unlink(missing_ok=True)
                result = self.bash(
                    f"parity_start_workload {workload} 30 '{self.root}/run'", source=WORKLOADS
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.typed(), [". ~/w.bash -k Return"])
                self.assertTrue((self.root / "run" / "home" / "w.bash").exists())

    def test_preparation_starts_them_before_warm_up_like_throughput(self) -> None:
        for workload in ("throughput", *PACED_WORKLOADS):
            with self.subTest(workload=workload):
                (self.root / "started.log").unlink(missing_ok=True)
                result = self.bash(
                    f"""
                    parity_focus_guard() {{ :; }}
                    parity_verify_shell_home() {{ :; }}
                    parity_start_workload() {{ printf '%s\\n' "$1" >>'{self.root}/started.log'; }}
                    prepare_workload_before_warmup {workload} '{self.root}/run'
                    """
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.log("started.log"), [workload])

    def test_they_run_with_a_steady_cursor(self) -> None:
        result = self.bash(
            "cursor_for_workload throughput-paced-light; cursor_for_workload throughput-paced-heavy"
        )
        self.assertEqual(result.stdout.split(), ["steady", "steady"])

    def test_the_frame_times_list_is_unchanged(self) -> None:
        result = self.bash('printf "%s\\n" "${FRAMETIMES_WORKLOADS[@]}"')
        self.assertEqual(
            result.stdout.split(),
            ["page-scroll-fast", "throughput", "sustained-output-varying", "btop-default", "typing"],
        )


@unittest.skipUnless(BASH and JQ and TIMEOUT, "needs bash, jq and timeout")
class PacedLivenessTests(Harness):
    """The real paced script, headless, through the real assert_workload_live.

    The loop is made of builtins, so it never has a child process: its sign of
    life is the counter it appends to every tick.
    """

    def setUp(self) -> None:
        super().setUp()
        self.run_dir = self.root / "run"

    def start(self, workload: str) -> subprocess.Popen:
        written = self.bash(
            f"parity_write_workload_script {workload} '{self.run_dir}'", source=WORKLOADS
        )
        self.assertEqual(written.returncode, 0, written.stderr)
        process = subprocess.Popen(
            [BASH or "bash", "-c", ". ~/w.bash"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env={**os.environ, "HOME": str(self.run_dir / "home")},
        )
        self.addCleanup(process.wait)
        self.addCleanup(process.kill)
        return process

    def live(self, workload: str, run_dir: str | None = None) -> subprocess.CompletedProcess:
        directory = f"'{self.run_dir}'" if run_dir is None else run_dir
        return self.bash(f"assert_workload_live {workload} 1 'before the capture interval' {directory}")

    def test_a_running_paced_script_is_live(self) -> None:
        for workload in PACED_WORKLOADS:
            with self.subTest(workload=workload):
                process = self.start(workload)
                result = self.live(workload)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stderr, "")
                process.kill()
                process.wait()
                shutil.rmtree(self.run_dir)

    def test_a_script_that_was_never_started_is_reported_as_never_started(self) -> None:
        (self.run_dir / "home").mkdir(parents=True)
        result = self.live("throughput-paced-light")
        self.assertEqual(result.returncode, 1)
        self.assertIn(
            "workload throughput-paced-light is not running before the capture interval "
            "(its line counter did not grow; loop never started); sample is invalid",
            result.stderr,
        )

    def test_a_script_that_stopped_is_reported_as_started_then_stopped(self) -> None:
        process = self.start("throughput-paced-heavy")
        marker = self.run_dir / "home" / "workload-started"
        deadline = time.monotonic() + 10
        while not (self.run_dir / "home" / "lines").exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        self.assertTrue(marker.exists())
        # A stopped process writes nothing, exactly like a crashed loop.
        os.kill(process.pid, signal.SIGSTOP)
        self.addCleanup(os.kill, process.pid, signal.SIGCONT)
        result = self.live("throughput-paced-heavy")
        self.assertEqual(result.returncode, 1)
        self.assertIn("its line counter did not grow; loop started, then stopped", result.stderr)

    def test_the_check_needs_the_run_directory(self) -> None:
        result = self.bash("assert_workload_live throughput-paced-light 1 'before the capture interval'")
        self.assertEqual(result.returncode, 1)
        self.assertIn("needs its run directory", result.stderr)

    def test_the_budget_is_about_two_seconds(self) -> None:
        (self.run_dir / "home").mkdir(parents=True)
        started = time.monotonic()
        self.live("throughput-paced-light")
        self.assertTrue(1.5 < time.monotonic() - started < 6.0)

    def test_the_other_workloads_still_look_for_a_child_not_a_counter(self) -> None:
        # A counter that grows does not make a typed-loop workload live.
        (self.run_dir / "home").mkdir(parents=True)
        result = self.bash(
            "parity_shell_has_child() { return 1; }; "
            f"assert_workload_live throughput 1 'before the interval' '{self.run_dir}'"
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("shell 1 has no live child", result.stderr)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class ReaderPreflightTests(Harness):
    def probes(self, terminals: str) -> list[str]:
        result = self.bash(
            f"""
            EFFECTIVE_TERMINALS=({terminals})
            sudo() {{ printf '%s\\n' "$*" >>'{self.root}/sudo.log'; }}
            perf() {{ :; }}
            collector_preflight
            """
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return [c for c in self.log("sudo.log") if "sys_enter_read" in c]

    def test_a_freminal_build_in_the_set_probes_the_read_tracepoint(self) -> None:
        for terminals in ("freminal wezterm ghostty", "freminal-base ghostty", "freminal freminal-base"):
            with self.subTest(terminals=terminals):
                (self.root / "sudo.log").unlink(missing_ok=True)
                (probe,) = self.probes(terminals)
                self.assertRegex(probe, r"^perf stat -x, -t \d+ -e syscalls:sys_enter_read --timeout 100$")

    def test_a_peer_only_set_does_not(self) -> None:
        self.assertEqual(self.probes("wezterm ghostty"), [])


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
