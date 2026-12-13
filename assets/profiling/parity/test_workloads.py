#!/usr/bin/env python3
"""Deterministic tests for the scripted steady workloads in workloads.sh.

The spinner and status-line loops are written to a script in the run's isolated
HOME and started by one short typed line. These tests source workloads.sh in a
bash subprocess (it needs nothing from the runner's environment), run the real
script bodies for about a second, and check the bytes they emit.

Run with: python3 -m unittest assets/profiling/parity/test_workloads.py
(or `python3 test_workloads.py` from this directory).
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

WORKLOADS = Path(__file__).resolve().parent / "workloads.sh"
BASH = shutil.which("bash")
TIMEOUT = shutil.which("timeout")
RUN_SECONDS = "1.3"

ESC = "\x1b"
SAVE_CURSOR = f"{ESC}7"
LAST_ROW = f"{ESC}[999;1H"
RESTORE_CURSOR = f"{ESC}8"


def bash(script: str, **kwargs: object) -> subprocess.CompletedProcess[bytes]:
    assert BASH is not None
    return subprocess.run(
        [BASH, "-c", f'source "{WORKLOADS}"\n{script}'],
        capture_output=True,
        check=False,
        **kwargs,  # type: ignore[arg-type]
    )


@unittest.skipIf(BASH is None or TIMEOUT is None, "needs bash and timeout")
class ScriptedWorkloadTests(unittest.TestCase):
    def setUp(self) -> None:
        self._directory = tempfile.TemporaryDirectory()
        self.addCleanup(self._directory.cleanup)
        # A run directory laid out as the runner lays it out: the isolated HOME
        # is <run_dir>/home.
        self.run_dir = Path(self._directory.name)
        self.home = self.run_dir / "home"

    def write_script(self, workload: str) -> Path:
        result = bash(f'parity_write_workload_script {workload} "{self.run_dir}"')
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        return self.home / "w.bash"

    def run_script(self, workload: str) -> bytes:
        """Run the workload's script the way the typed line does, for ~1.3 s."""
        self.write_script(workload)
        assert BASH is not None and TIMEOUT is not None
        result = subprocess.run(
            [TIMEOUT, RUN_SECONDS, BASH, "-c", ". ~/w.bash"],
            capture_output=True,
            check=False,
            env={"HOME": str(self.home), "PATH": _path()},
        )
        # timeout exits 124 when it had to stop the endless loop.
        self.assertEqual(result.returncode, 124, result.stderr.decode())
        return result.stdout

    def test_the_typed_line_is_the_short_source_command(self) -> None:
        self.assertEqual(
            bash("parity_workload_script_command").stdout.decode(), ". ~/w.bash"
        )

    def test_start_workload_types_only_the_short_line_for_scripted_workloads(
        self,
    ) -> None:
        for workload in ("spinner", "status-line"):
            with self.subTest(workload=workload):
                # Stand in for wtype: print each argument NUL-terminated.
                result = bash(
                    "wtype() { printf '%s\\0' \"$@\"; }\n"
                    f'parity_start_workload {workload} 30 "{self.run_dir}"'
                )
                self.assertEqual(result.returncode, 0, result.stderr.decode())
                self.assertEqual(
                    result.stdout.decode().split("\0")[:-1],
                    [". ~/w.bash", "-k", "Return"],
                )
                self.assertTrue((self.home / "w.bash").is_file())

    def test_only_spinner_and_status_line_are_scripted(self) -> None:
        for workload, scripted in (
            ("spinner", True),
            ("status-line", True),
            ("btop", False),
            ("watch", False),
            ("sustained-output-marked", False),
            ("idle-steady", False),
        ):
            with self.subTest(workload=workload):
                result = bash(f"parity_workload_is_scripted {workload}")
                self.assertEqual(result.returncode == 0, scripted)

    def test_a_script_creates_the_started_marker_before_looping(self) -> None:
        for workload in ("spinner", "status-line"):
            with self.subTest(workload=workload):
                marker = self.home / "workload-started"
                self.assertFalse(marker.exists())
                self.run_script(workload)
                self.assertTrue(marker.is_file())
                marker.unlink()

    def test_spinner_output_is_carriage_return_and_successive_frames(self) -> None:
        output = self.run_script("spinner").decode()
        frames = re.fullmatch(r"(?:\r[|/\\-])+", output)
        self.assertIsNotNone(frames, repr(output))
        characters = output.replace("\r", "")
        # 10 Hz for ~1.3 s: allow for a loaded machine, but demand several steps.
        self.assertGreaterEqual(len(characters), 6, repr(output))
        cycle = "|/-\\"
        self.assertEqual(
            characters, "".join(cycle[i % 4] for i in range(len(characters)))
        )

    def test_status_line_bursts_are_exactly_the_documented_sequence(self) -> None:
        output = self.run_script("status-line").decode()
        self.assertTrue(output.endswith(RESTORE_CURSOR), repr(output))
        bursts = output.split(RESTORE_CURSOR)[:-1]
        # 0.5 s cadence for ~1.3 s: at least two bursts even when loaded.
        self.assertGreaterEqual(len(bursts), 2, repr(output))
        for number, burst in enumerate(bursts, start=1):
            with self.subTest(burst=number):
                self.assertTrue(burst.startswith(SAVE_CURSOR + LAST_ROW), repr(burst))
                text = burst[len(SAVE_CURSOR + LAST_ROW) :]
                self.assertEqual(len(text), 100)
                self.assertTrue(text.isprintable(), repr(text))
                self.assertEqual(text[-1], str(number % 10))
                # Only the final digit changes between bursts.
                self.assertEqual(text[:-1], bursts[0][len(SAVE_CURSOR + LAST_ROW) :][:-1])

    def test_status_line_text_fits_the_narrowest_observed_grid(self) -> None:
        # The narrowest grid a terminal delivered in practice is 123 columns.
        output = self.run_script("status-line").decode()
        text = output.split(RESTORE_CURSOR)[0][len(SAVE_CURSOR + LAST_ROW) :]
        self.assertLess(len(text), 123)

    def test_the_throughput_script_counts_each_seq_chunk_with_builtins_only(
        self,
    ) -> None:
        self.write_script("throughput")
        text = (self.home / "w.bash").read_text(encoding="utf-8").splitlines()
        self.assertEqual(
            text[1:],
            ['while :; do seq 1 100000; printf . >>"${HOME}/lines"; done'],
        )

    @unittest.skipIf(shutil.which("seq") is None, "needs seq")
    def test_the_throughput_counter_grows_one_byte_per_completed_chunk(self) -> None:
        output = self.run_script("throughput")
        counter = (self.home / "lines").read_bytes()
        chunk = subprocess.run(
            ["seq", "1", "100000"], capture_output=True, check=True
        ).stdout
        self.assertEqual(len(chunk), 588895)
        # One byte per chunk, and nothing but that byte.
        self.assertGreaterEqual(len(counter), 1)
        self.assertEqual(counter, b"." * len(counter))
        # The counter is written after a chunk, so every counted chunk is in the
        # output whole and at most one more is in flight when the loop is stopped.
        chunks = len(counter)
        self.assertGreaterEqual(len(output), chunks * len(chunk))
        self.assertLessEqual(len(output), (chunks + 1) * len(chunk))
        self.assertEqual(output[: chunks * len(chunk)], chunk * chunks)

    @unittest.skipIf(shutil.which("seq") is None, "needs seq")
    def test_the_counter_is_appended_to_not_truncated(self) -> None:
        self.write_script("throughput")
        counter = self.home / "lines"
        counter.write_bytes(b"...")
        assert BASH is not None
        process = subprocess.Popen(
            [BASH, "-c", ". ~/w.bash"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env={"HOME": str(self.home), "PATH": _path()},
        )
        try:
            # One more chunk than the three bytes already there, or a failure
            # after a generous deadline: never a fixed sleep.
            deadline = time.monotonic() + 30.0
            while counter.stat().st_size <= 3 and time.monotonic() < deadline:
                time.sleep(0.02)
            size = counter.stat().st_size
        finally:
            process.kill()
            process.wait()
        self.assertGreater(size, 3)
        self.assertEqual(counter.read_bytes(), b"." * len(counter.read_bytes()))


RUN_MATRIX = Path(__file__).resolve().parent / "run-matrix.sh"


@unittest.skipIf(BASH is None, "needs bash")
class LivenessMessageTests(unittest.TestCase):
    """assert_workload_live says whether a scripted loop ever started."""

    def setUp(self) -> None:
        self._directory = tempfile.TemporaryDirectory()
        self.addCleanup(self._directory.cleanup)
        self.run_dir = Path(self._directory.name)
        (self.run_dir / "home").mkdir()
        # A process with no children stands in for a shell that is not running
        # the workload.
        self.idle_shell = subprocess.Popen(["sleep", "30"])
        self.addCleanup(self.idle_shell.wait)
        self.addCleanup(self.idle_shell.terminate)

    def assert_live(self, workload: str) -> subprocess.CompletedProcess[bytes]:
        assert BASH is not None
        return subprocess.run(
            [
                BASH,
                "-c",
                f'source "{RUN_MATRIX}"\n'
                f'assert_workload_live {workload} {self.idle_shell.pid} '
                f'"before the capture interval" "{self.run_dir}"',
            ],
            capture_output=True,
            check=False,
        )

    def test_a_scripted_workload_that_never_wrote_its_marker_never_started(
        self,
    ) -> None:
        result = self.assert_live("status-line")
        self.assertEqual(result.returncode, 1)
        self.assertIn("loop never started", result.stderr.decode())

    def test_a_scripted_workload_with_its_marker_started_then_exited(self) -> None:
        (self.run_dir / "home" / "workload-started").touch()
        result = self.assert_live("spinner")
        self.assertEqual(result.returncode, 1)
        self.assertIn("loop started, then exited", result.stderr.decode())

    def test_a_typed_workload_message_has_no_loop_detail(self) -> None:
        result = self.assert_live("sparse-row")
        self.assertEqual(result.returncode, 1)
        self.assertNotIn("loop", result.stderr.decode())
        self.assertIn("has no live child)", result.stderr.decode())


@unittest.skipIf(BASH is None, "needs bash")
class LineCounterHelperTests(unittest.TestCase):
    def out(self, script: str) -> str:
        result = bash(script)
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        return result.stdout.decode()

    def test_throughput_counts_one_hundred_thousand_lines_per_byte(self) -> None:
        self.assertEqual(self.out("parity_workload_counter_unit throughput"), "100000\n")

    def test_workloads_without_a_counter_print_nothing_and_succeed(self) -> None:
        for workload in ("idle-blink", "spinner", "status-line", "sustained-output", "btop"):
            with self.subTest(workload=workload):
                self.assertEqual(self.out(f"parity_workload_counter_unit {workload}"), "")

    def test_a_throughput_counter_byte_is_the_seq_output_plus_one_cr_per_line(self) -> None:
        # 588895 bytes of seq output, and the PTY turns each of the 100000
        # newlines into CR LF.
        self.assertEqual(self.out("parity_workload_counter_bytes throughput"), "688895\n")

    def test_workloads_without_a_counter_have_no_bytes_per_counter_byte(self) -> None:
        for workload in ("idle-blink", "spinner", "sustained-output"):
            with self.subTest(workload=workload):
                self.assertEqual(self.out(f"parity_workload_counter_bytes {workload}"), "")

    def test_the_counter_file_name_is_a_constant_under_home(self) -> None:
        self.assertEqual(self.out('printf %s "${PARITY_LINE_COUNTER_NAME}"'), "lines")

    @unittest.skipIf(shutil.which("seq") is None, "needs seq")
    def test_seq_bytes_matches_the_bytes_seq_writes(self) -> None:
        for count in (0, 1, 9, 10, 11, 99, 100, 101, 999, 1000, 12345, 99999, 100000, 100001):
            with self.subTest(count=count):
                real = subprocess.run(
                    ["seq", "1", str(count)], capture_output=True, check=True
                ).stdout
                self.assertEqual(self.out(f"parity_seq_bytes {count}"), f"{len(real)}\n")

    def test_seq_bytes_for_the_throughput_chunk_is_588895(self) -> None:
        self.assertEqual(self.out("parity_seq_bytes 100000"), "588895\n")

    def test_seq_bytes_rejects_a_non_number(self) -> None:
        for value in ("", "-1", "1.5", "ten"):
            with self.subTest(value=value):
                result = bash(f"parity_seq_bytes '{value}'")
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")

    def test_counter_bytes_is_zero_before_the_file_exists_then_its_size(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            self.assertEqual(self.out(f"parity_line_counter_bytes '{directory}'"), "0\n")
            (Path(directory) / "lines").write_bytes(b".....")
            self.assertEqual(self.out(f"parity_line_counter_bytes '{directory}'"), "5\n")

    def test_line_figures_scale_the_byte_delta_and_difference_the_clock(self) -> None:
        self.assertEqual(
            self.out("parity_line_figures 100000 7 12 1000.250000 1030.750001"),
            "500000 30.500001\n",
        )

    def test_line_figures_pad_the_microseconds_to_six_digits(self) -> None:
        self.assertEqual(
            self.out("parity_line_figures 100000 0 1 5.000000 6.000005"),
            "100000 1.000005\n",
        )

    def test_line_figures_accept_a_comma_decimal_separator(self) -> None:
        self.assertEqual(
            self.out("parity_line_figures 100000 0 2 5,500000 7,000000"),
            "200000 1.500000\n",
        )

    def test_line_figures_of_an_unchanged_counter_are_zero_lines(self) -> None:
        self.assertEqual(
            self.out("parity_line_figures 100000 4 4 5.000000 6.000000"),
            "0 1.000000\n",
        )

    def test_line_figures_reject_a_shrinking_counter_and_a_stopped_clock(self) -> None:
        for arguments in ("100000 5 4 1.000000 2.000000", "100000 4 5 2.000000 2.000000"):
            with self.subTest(arguments=arguments):
                result = bash(f"parity_line_figures {arguments}")
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                self.assertNotEqual(result.stderr, b"")


PACED = {
    "throughput-paced-light": ("PARITY_PACED_LIGHT_LINES_PER_SECOND", 100_000),
    "throughput-paced-heavy": ("PARITY_PACED_HEAVY_LINES_PER_SECOND", 250_000),
}
TICK_HZ = 100


def _shell_constant(name: str) -> str:
    assert BASH is not None
    return subprocess.run(
        [BASH, "-c", f'source "{WORKLOADS}"\nprintf %s "${{{name}}}"'],
        capture_output=True,
        check=True,
    ).stdout.decode()


# The runner's own tolerance, so the real-run timing tests hold the script to
# exactly the rate check the runner applies.
TOLERANCE_PERCENT = int(_shell_constant("PARITY_PACED_RATE_TOLERANCE_PERCENT")) if BASH else 2


def seq_output(count: int) -> bytes:
    return subprocess.run(["seq", "1", str(count)], capture_output=True, check=True).stdout


@unittest.skipIf(BASH is None, "needs bash")
class PacedHelperTests(unittest.TestCase):
    def out(self, script: str) -> str:
        result = bash(script)
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        return result.stdout.decode()

    def test_the_placeholder_rates_and_tick_are_the_documented_constants(self) -> None:
        self.assertEqual(self.out('printf "%s" "${PARITY_PACED_TICK_HZ}"'), str(TICK_HZ))
        self.assertEqual(self.out('printf "%s" "${PARITY_PACED_RATE_TOLERANCE_PERCENT}"'), "2")
        for workload, (_, rate) in PACED.items():
            with self.subTest(workload=workload):
                self.assertEqual(self.out(f"parity_paced_target_rate {workload}"), f"{rate}\n")

    def test_other_workloads_have_no_target_rate(self) -> None:
        for workload in ("throughput", "idle-blink", "spinner"):
            with self.subTest(workload=workload):
                self.assertEqual(self.out(f"parity_paced_target_rate {workload}"), "")

    def test_a_block_is_the_rate_over_the_tick_rate(self) -> None:
        for workload, (_, rate) in PACED.items():
            with self.subTest(workload=workload):
                self.assertEqual(
                    self.out(f"parity_paced_block_lines {workload}"), f"{rate // TICK_HZ}\n"
                )

    def test_the_counter_unit_of_a_paced_workload_is_its_block(self) -> None:
        for workload, (_, rate) in PACED.items():
            with self.subTest(workload=workload):
                self.assertEqual(
                    self.out(f"parity_workload_counter_unit {workload}"), f"{rate // TICK_HZ}\n"
                )

    @unittest.skipIf(shutil.which("seq") is None, "needs seq")
    def test_a_counter_byte_is_the_block_output_plus_one_cr_per_line(self) -> None:
        for workload, (_, rate) in PACED.items():
            block = rate // TICK_HZ
            with self.subTest(workload=workload):
                self.assertEqual(
                    self.out(f"parity_workload_counter_bytes {workload}"),
                    f"{len(seq_output(block)) + block}\n",
                )

    def test_a_workload_that_is_not_paced_has_no_block(self) -> None:
        result = bash("parity_paced_block_lines throughput")
        self.assertEqual((result.returncode, result.stdout), (2, b""))

    def test_a_rate_that_does_not_divide_into_whole_blocks_fails_loudly(self) -> None:
        for rate in (250_050, 99, 0):
            with self.subTest(rate=rate):
                result = bash(
                    f"parity_paced_target_rate() {{ printf '%s\\n' {rate}; }}\n"
                    "parity_paced_block_lines throughput-paced-light"
                )
                self.assertEqual((result.returncode, result.stdout), (1, b""))
                self.assertIn("not a whole number of lines", result.stderr.decode())

    def test_a_tick_rate_that_is_not_a_whole_microsecond_period_fails_loudly(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            patched = Path(directory) / "workloads.sh"
            patched.write_text(
                WORKLOADS.read_text(encoding="utf-8").replace(
                    "PARITY_PACED_TICK_HZ=100", "PARITY_PACED_TICK_HZ=30"
                ),
                encoding="utf-8",
            )
            assert BASH is not None
            result = subprocess.run(
                [BASH, "-c", f'source "{patched}"\nparity_paced_block_lines throughput-paced-light'],
                capture_output=True,
                check=False,
            )
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        self.assertIn("must divide 1000000", result.stderr.decode())

    def test_a_tick_rate_other_than_the_default_gives_the_matching_block(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            patched = Path(directory) / "workloads.sh"
            patched.write_text(
                WORKLOADS.read_text(encoding="utf-8").replace(
                    "PARITY_PACED_TICK_HZ=100", "PARITY_PACED_TICK_HZ=50"
                ),
                encoding="utf-8",
            )
            assert BASH is not None
            result = subprocess.run(
                [BASH, "-c", f'source "{patched}"\nparity_paced_block_lines throughput-paced-light'],
                capture_output=True,
                check=False,
            )
        self.assertEqual(result.stdout, b"2000\n")

    def test_the_rate_check_accepts_the_target_and_the_edges_of_the_tolerance(self) -> None:
        for lines in (1_000_000, 1_020_000, 980_000):
            with self.subTest(lines=lines):
                result = bash(f"parity_paced_rate_check 100000 {lines} 10")
                self.assertEqual(result.returncode, 0)
                self.assertEqual(result.stdout.decode(), f"{lines / 10:.1f}\n")

    def test_the_rate_check_rejects_just_outside_the_tolerance_on_both_sides(self) -> None:
        for lines in (1_020_001, 979_999, 1_050_000, 950_000, 2_000_000, 0):
            with self.subTest(lines=lines):
                result = bash(f"parity_paced_rate_check 100000 {lines} 10")
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout.decode(), f"{lines / 10:.1f}\n")

    def test_paced_workloads_are_series_workloads_and_scripted(self) -> None:
        for workload in PACED:
            with self.subTest(workload=workload):
                self.assertEqual(bash(f"parity_workload_known {workload}").returncode, 0)
                self.assertEqual(bash(f"parity_workload_is_scripted {workload}").returncode, 0)


@unittest.skipIf(BASH is None or TIMEOUT is None, "needs bash and timeout")
class PacedScriptTests(unittest.TestCase):
    def setUp(self) -> None:
        self._directory = tempfile.TemporaryDirectory()
        self.addCleanup(self._directory.cleanup)
        self.run_dir = Path(self._directory.name)
        self.home = self.run_dir / "home"

    def script(self, workload: str) -> str:
        result = bash(f'parity_write_workload_script {workload} "{self.run_dir}"')
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        return (self.home / "w.bash").read_text(encoding="utf-8")

    def test_the_script_has_the_started_marker_then_a_once_built_block(self) -> None:
        lines = self.script("throughput-paced-light").splitlines()
        self.assertEqual(lines[0], ': >"${HOME}/workload-started"')
        self.assertEqual(lines[1], "pace_block=$(seq 1 1000; printf x)")
        self.assertEqual(lines[2], "pace_block=${pace_block%x}")
        self.assertEqual(lines[3], "exec {pace_fd}<> <(:)")
        self.assertEqual(lines[4], "LC_NUMERIC=C")
        self.assertEqual(lines[5], "pace_next=$((${EPOCHREALTIME/[.,]/} + 10000))")

    def test_the_heavy_script_has_the_heavy_block(self) -> None:
        self.assertIn("seq 1 2500; printf x", self.script("throughput-paced-heavy"))

    def test_nothing_in_the_loop_forks(self) -> None:
        for workload in PACED:
            with self.subTest(workload=workload):
                text = self.script(workload)
                loop = text[text.index("while :; do") :]
                self.assertNotRegex(loop, r"\$\((?!\()")  # no command substitution
                self.assertNotRegex(loop, r"(?<!\|)\|(?!\|)")  # no pipe (`||` is not one)
                for forbidden in ("`", "<(", "seq", "sleep", "date", "awk"):
                    self.assertNotIn(forbidden, loop)

    def test_the_numeric_locale_is_pinned_before_the_loop(self) -> None:
        for workload in PACED:
            with self.subTest(workload=workload):
                text = self.script(workload)
                self.assertIn("\nLC_NUMERIC=C\n", text)
                self.assertLess(text.index("LC_NUMERIC=C"), text.index("while :; do"))
                self.assertLess(text.index("LC_NUMERIC=C"), text.index("pace_next="))

    def test_deadlines_are_absolute_and_a_late_tick_does_not_sleep(self) -> None:
        text = self.script("throughput-paced-light")
        # The next deadline advances by the period from the previous deadline, not
        # from the clock, and the wait is taken only when the deadline is ahead.
        self.assertIn("	pace_next=$((pace_next + 10000))", text)
        self.assertIn("	pace_wait=$((pace_next - ${EPOCHREALTIME/[.,]/}))", text)
        self.assertIn("	if ((pace_wait > 0)); then", text)
        self.assertIn('read -r -t "${pace_wait}" -u "${pace_fd}" || :', text)

    @unittest.skipIf(shutil.which("seq") is None, "needs seq")
    def test_the_script_emits_at_the_target_tick_rate_in_whole_blocks(self) -> None:
        for workload, (_, rate) in PACED.items():
            with self.subTest(workload=workload):
                self.assertEqual(self.emits_at_the_target_rate(workload, rate // TICK_HZ), None)
                shutil.rmtree(self.home)

    def emits_at_the_target_rate(self, workload: str, block_lines: int) -> None:
        self.script(workload)
        assert BASH is not None
        output = self.run_dir / "stdout"
        with output.open("wb") as stdout:
            process = subprocess.Popen(
                [BASH, "-c", ". ~/w.bash"],
                stdout=stdout,
                stderr=subprocess.DEVNULL,
                env={"HOME": str(self.home), "PATH": _path()},
            )
            try:
                time.sleep(0.4)
                counter = self.home / "lines"
                first = counter.stat().st_size
                started = time.monotonic()
                time.sleep(3.0)
                second = counter.stat().st_size
                elapsed = time.monotonic() - started
            finally:
                process.kill()
                process.wait()
        achieved = (second - first) / elapsed
        self.assertAlmostEqual(
            achieved,
            TICK_HZ,
            delta=TICK_HZ * TOLERANCE_PERCENT / 100,
            msg=f"{workload}: {second - first} ticks in {elapsed:.3f} s",
        )
        block = seq_output(block_lines)
        data = output.read_bytes()
        whole, partial = divmod(len(data), len(block))
        self.assertGreaterEqual(whole, second)
        self.assertEqual(data[: whole * len(block)], block * whole)
        # A kill can land mid-block: what follows the whole blocks is a prefix.
        self.assertEqual(data[whole * len(block) :], block[:partial])
        counter_bytes = (self.home / "lines").read_bytes()
        self.assertEqual(counter_bytes, b"." * len(counter_bytes))


def _path() -> str:
    """The PATH to run scripts with: the caller's, so sleep and printf resolve."""
    return os.environ.get("PATH", "/usr/bin:/bin")


if __name__ == "__main__":
    unittest.main()
