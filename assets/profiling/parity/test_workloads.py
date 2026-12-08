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


def _path() -> str:
    """The PATH to run scripts with: the caller's, so sleep and printf resolve."""
    return os.environ.get("PATH", "/usr/bin:/bin")


if __name__ == "__main__":
    unittest.main()
