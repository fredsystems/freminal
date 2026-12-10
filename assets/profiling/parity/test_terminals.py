#!/usr/bin/env python3
"""Tests for PARITY_TERMINALS, the subset selector of the multi-terminal commands.

run-matrix.sh is sourced into a bash subprocess; every step that would open a
window, run perf or need sudo is replaced by a function that logs its arguments.
Nothing real is touched.

Run with: python3 -m unittest assets/profiling/parity/test_terminals.py
(or `python3 test_terminals.py` from this directory).
"""

from __future__ import annotations

import os
import shutil
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from test_unattended import FakeSession, run_bash, write_executable  # noqa: E402

PARITY = Path(__file__).resolve().parent
RUN_MATRIX = PARITY / "run-matrix.sh"
BASH = shutil.which("bash")
JQ = shutil.which("jq")

CANONICAL = "freminal wezterm ghostty"

# Replaces every pass step with a logger, so the orchestration can be observed.
PASS_STUBS = """
run_series_capture() {{ printf '%s\\n' "$*" >>'{root}/capture.log'; }}
run_steady_frames() {{ printf '%s\\n' "$*" >>'{root}/frames.log'; }}
python3() {{ printf '%s\\n' "$*" >>'{root}/python.log'; printf 'summary text\\n'; }}
"""

# Replaces every window-opening step of a capture pass, keeping the loops real.
CAPTURE_STUBS = """
ASSUME_READY=true
collector_preflight() {{ :; }}
record_metadata() {{ :; }}
collector_overhead_control() {{ :; }}
parity_workload_preflight() {{ :; }}
capture_one() {{ printf '%s %s\\n' "$2" "$4" >>'{root}/launches'; }}
"""


class TerminalsTestCase(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.session = FakeSession(self.root / "session")
        self.work = self.root / "work"
        self.work.mkdir()

    def run_script(self, body: str, **env: str):
        environment = self.session.env()
        environment.pop("PARITY_TERMINALS", None)
        environment.update(env)
        script = f"source '{RUN_MATRIX}'\n{textwrap.dedent(body)}"
        return run_bash(script, environment, cwd=self.work)

    def log(self, name: str) -> list[str]:
        path = self.root / name
        return path.read_text(encoding="utf-8").splitlines() if path.exists() else []


@unittest.skipUnless(BASH, "needs bash")
class ResolveTests(TerminalsTestCase):
    def resolved(self, **env: str) -> str:
        result = self.run_script('parity_resolve_terminals; printf "%s" "${EFFECTIVE_TERMINALS[*]}"', **env)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout

    def test_the_default_is_all_three_in_canonical_order(self) -> None:
        self.assertEqual(self.resolved(), CANONICAL)

    def test_the_set_is_all_three_before_anything_resolves_it(self) -> None:
        result = self.run_script('printf "%s" "${EFFECTIVE_TERMINALS[*]}"')
        self.assertEqual(result.stdout, CANONICAL)

    def test_a_subset_is_taken_in_canonical_order(self) -> None:
        self.assertEqual(self.resolved(PARITY_TERMINALS="ghostty freminal"), "freminal ghostty")
        self.assertEqual(self.resolved(PARITY_TERMINALS="ghostty wezterm"), "wezterm ghostty")
        self.assertEqual(self.resolved(PARITY_TERMINALS="wezterm"), "wezterm")

    def test_the_full_set_in_any_order_is_the_canonical_order(self) -> None:
        self.assertEqual(self.resolved(PARITY_TERMINALS="ghostty wezterm freminal"), CANONICAL)

    def test_extra_whitespace_is_tolerated(self) -> None:
        self.assertEqual(self.resolved(PARITY_TERMINALS="  ghostty \t  freminal  "), "freminal ghostty")

    def test_an_unknown_terminal_is_rejected_with_status_two(self) -> None:
        result = self.run_script("parity_resolve_terminals", PARITY_TERMINALS="freminal kitty")
        self.assertEqual(result.returncode, 2)
        self.assertIn("unknown terminal in PARITY_TERMINALS: kitty", result.stderr)
        self.assertIn(f"known: {CANONICAL}", result.stderr)

    def test_a_name_that_only_contains_a_known_one_is_rejected(self) -> None:
        for value in ("freminal2", "wez", "Freminal", "freminal,wezterm"):
            with self.subTest(value=value):
                result = self.run_script("parity_resolve_terminals", PARITY_TERMINALS=value)
                self.assertEqual(result.returncode, 2)
                self.assertIn("unknown terminal", result.stderr)

    def test_an_empty_value_is_rejected(self) -> None:
        for value in ("", "   "):
            with self.subTest(value=value):
                result = self.run_script("parity_resolve_terminals", PARITY_TERMINALS=value)
                self.assertEqual(result.returncode, 2)
                self.assertIn("PARITY_TERMINALS is empty", result.stderr)

    def test_a_repeated_terminal_is_rejected(self) -> None:
        result = self.run_script("parity_resolve_terminals", PARITY_TERMINALS="freminal ghostty freminal")
        self.assertEqual(result.returncode, 2)
        self.assertIn("terminal given twice in PARITY_TERMINALS: freminal", result.stderr)

    def test_a_rejected_value_leaves_the_default_set(self) -> None:
        result = self.run_script(
            'parity_resolve_terminals 2>/dev/null || true; printf "%s" "${EFFECTIVE_TERMINALS[*]}"',
            PARITY_TERMINALS="freminal kitty",
        )
        self.assertEqual(result.stdout, CANONICAL)

    def test_the_full_set_is_recognised_and_a_subset_is_not(self) -> None:
        full = self.run_script("parity_resolve_terminals; parity_full_terminal_set && echo full || echo subset")
        self.assertEqual(full.stdout.strip(), "full")
        subset = self.run_script(
            "parity_resolve_terminals; parity_full_terminal_set && echo full || echo subset",
            PARITY_TERMINALS="freminal wezterm",
        )
        self.assertEqual(subset.stdout.strip(), "subset")


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class CaptureLoopTests(TerminalsTestCase):
    def capture(self, repeats: int, workloads: str = "idle-steady", **env: str):
        stubs = CAPTURE_STUBS.format(root=self.root)
        return self.run_script(
            f"{stubs}\nSAMPLE_WARMUP=0 SAMPLE_DURATION=1 SAMPLE_REPEATS={repeats}\n"
            f"run_series_capture lab '{self.root}/out' {workloads}",
            **env,
        )

    def launched(self) -> list[str]:
        return [line.split()[1] for line in self.log("launches")]

    def test_the_default_rotation_over_three_terminals_is_unchanged(self) -> None:
        result = self.capture(3)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.log("launches"),
            [
                "1 freminal", "1 wezterm", "1 ghostty",
                "2 wezterm", "2 ghostty", "2 freminal",
                "3 ghostty", "3 freminal", "3 wezterm",
            ],
        )  # fmt: skip

    def test_the_default_window_count_is_unchanged(self) -> None:
        result = self.capture(2, "idle-steady typing")
        self.assertIn("spawns 12 sequential windows", result.stdout)

    def test_a_subset_captures_only_those_terminals_and_rotates_among_them(self) -> None:
        result = self.capture(2, PARITY_TERMINALS="ghostty freminal")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("launches"), ["1 freminal", "1 ghostty", "2 ghostty", "2 freminal"])

    def test_a_single_terminal_is_captured_once_per_repeat_and_workload(self) -> None:
        result = self.capture(3, "idle-steady typing", PARITY_TERMINALS="freminal")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.launched(), ["freminal"] * 6)
        self.assertIn("spawns 6 sequential windows", result.stdout)

    def test_the_window_count_follows_the_subset(self) -> None:
        result = self.capture(2, "idle-steady typing", PARITY_TERMINALS="wezterm ghostty")
        self.assertIn("spawns 8 sequential windows", result.stdout)

    def test_a_bad_value_opens_no_window_and_captures_nothing(self) -> None:
        result = self.capture(1, PARITY_TERMINALS="freminal nonsense")
        self.assertEqual(result.returncode, 2)
        self.assertIn("unknown terminal in PARITY_TERMINALS: nonsense", result.stderr)
        self.assertEqual(self.log("launches"), [])
        self.assertFalse((self.root / "out").exists())

    def test_the_metadata_records_the_effective_set(self) -> None:
        tools = self.root / "tools"
        tools.mkdir()
        for name in ("wezterm", "ghostty"):
            write_executable(tools / name, f"#!{BASH}\necho '{name} 0.0'\n")
        write_executable(tools / "freminal", f"#!{BASH}\n:\n")
        write_executable(self.session.bin / "lspci", f"#!{BASH}\n:\n")
        for value, expected in ((None, f"terminals={CANONICAL}"), ("ghostty freminal", "terminals=freminal ghostty")):
            with self.subTest(value=value):
                out = self.root / f"meta-{value or 'default'}".replace(" ", "-")
                out.mkdir()
                env = {
                    "WEZTERM_BIN": str(tools / "wezterm"),
                    "GHOSTTY_BIN": str(tools / "ghostty"),
                    "FREMINAL_BIN": str(tools / "freminal"),
                    "PARITY_GPU_PCI": "none",
                }
                if value is not None:
                    env["PARITY_TERMINALS"] = value
                result = self.run_script(
                    f"git() {{ echo deadbeef; }}; parity_resolve_terminals; record_metadata '{out}'", **env
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                lines = (out / "environment.txt").read_text(encoding="utf-8").splitlines()
                self.assertIn(expected, lines)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class SummaryTests(TerminalsTestCase):
    def series(self, command: str, **env: str):
        stubs = PASS_STUBS.format(root=self.root)
        out = self.root / "out"
        out.mkdir(exist_ok=True)
        return self.run_script(
            f"{stubs}\nSAMPLE_REPEATS=2\n{command.format(out=out)}", **env
        )

    def test_the_full_set_still_gets_the_paired_summary(self) -> None:
        result = self.series("run_series lab {out} htop")
        self.assertEqual(result.returncode, 0, result.stderr)
        (call,) = self.log("python.log")
        self.assertIn("summarize.py --expected-repeats 2", call)
        self.assertEqual((self.root / "out" / "lab-summary.txt").read_text(encoding="utf-8"), "summary text\n")
        self.assertNotIn("no paired summary", result.stdout)

    def test_a_subset_skips_the_summary_and_names_the_samples_csv(self) -> None:
        result = self.series("run_series lab {out} htop", PARITY_TERMINALS="freminal")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("python.log"), [])
        self.assertFalse((self.root / "out" / "lab-summary.txt").exists())
        self.assertIn("is a subset run: there is no paired summary", result.stdout)
        self.assertIn("PARITY_TERMINALS=freminal", result.stdout)
        self.assertIn(f"{self.root}/out/lab-samples.csv", result.stdout)
        self.assertIn(f"Parity raw results: {self.root}/out", result.stdout)

    def test_a_measured_series_subset_names_both_csvs_and_skips_the_summary(self) -> None:
        result = self.series("run_measured_series lab {out} 10 2 htop watch", PARITY_TERMINALS="freminal ghostty")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("python.log"), [])
        self.assertFalse((self.root / "out" / "lab-summary.txt").exists())
        self.assertIn("no paired summary", result.stdout)
        self.assertIn(f"{self.root}/out/lab-samples.csv {self.root}/out/lab-frames.csv", result.stdout)
        # 2 workloads x 2 terminals x (2 repeats + 1 frame pass) = 12 windows.
        self.assertIn("spawn 12 sequential windows", result.stdout)

    def test_a_measured_series_with_the_full_set_still_summarises(self) -> None:
        result = self.series("run_measured_series lab {out} 10 2 htop watch")
        self.assertEqual(result.returncode, 0, result.stderr)
        (call,) = self.log("python.log")
        self.assertIn("--frames", call)
        # 2 workloads x 3 terminals x (2 repeats + 1 frame pass) = 18 windows.
        self.assertIn("spawn 18 sequential windows", result.stdout)

    def test_a_bad_value_stops_a_series_before_any_pass(self) -> None:
        result = self.series("run_measured_series lab {out} 10 2 htop", PARITY_TERMINALS="nonsense")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(self.log("capture.log"), [])
        self.assertEqual(self.log("frames.log"), [])
        self.assertNotIn("sequential windows", result.stdout)

    def test_the_frame_pass_visits_only_the_chosen_terminals(self) -> None:
        stubs = CAPTURE_STUBS.format(root=self.root)
        result = self.run_script(
            f"""
            {stubs}
            capture_frames_one() {{ printf '%s %s\\n' "$2" "$3" >>'{self.root}/frames-launches'; }}
            run_steady_frames '{self.root}' '{self.root}/frames.csv' htop watch
            """,
            PARITY_TERMINALS="ghostty freminal",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.log("frames-launches"),
            ["htop freminal", "htop ghostty", "watch freminal", "watch ghostty"],
        )


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class LatencyTests(TerminalsTestCase):
    def latency(self, **env: str):
        return self.run_script(
            f"""
            ASSUME_READY=true
            latency_preflight() {{ :; }}
            record_metadata() {{ :; }}
            python3() {{ :; }}
            capture_latency_one() {{ printf '%s %s\\n' "$2" "$3" >>'{self.root}/launches'; }}
            run_latency '{self.root}/out'
            """,
            PARITY_LATENCY_REPEATS="2",
            **env,
        )

    def test_the_default_latency_pass_visits_all_three(self) -> None:
        result = self.latency()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.log("launches"),
            ["1 freminal", "1 wezterm", "1 ghostty", "2 wezterm", "2 ghostty", "2 freminal"],
        )
        self.assertIn("spawns 6 sequential windows (2 per terminal)", result.stdout)

    def test_a_subset_latency_pass_visits_only_the_chosen_terminals(self) -> None:
        result = self.latency(PARITY_TERMINALS="wezterm freminal")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("launches"), ["1 freminal", "1 wezterm", "2 wezterm", "2 freminal"])
        self.assertIn("spawns 4 sequential windows (2 per terminal)", result.stdout)

    def test_a_bad_value_stops_the_latency_pass_before_any_window(self) -> None:
        result = self.latency(PARITY_TERMINALS="freminal freminal")
        self.assertEqual(result.returncode, 2)
        self.assertIn("given twice", result.stderr)
        self.assertEqual(self.log("launches"), [])


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class MainTests(TerminalsTestCase):
    """`main` rejects a bad PARITY_TERMINALS before it resolves the session or
    opens anything. The session step is stubbed to fail, so a command that skipped
    the validation would exit 1 here, not 2, and still open no window."""

    def main(self, command: str, **env: str):
        return self.run_script(
            f"parity_resolve_session_env() {{ return 1; }}\nmain {command}",
            **env,
        )

    def test_every_multi_terminal_command_rejects_an_unknown_terminal_first(self) -> None:
        for command in (
            "screen",
            "steady",
            "series lab /tmp/x htop",
            "latency",
            "pointer-screen",
            "collector-smoke",
            "confirm /tmp/x htop",
        ):
            with self.subTest(command=command):
                result = self.main(command, PARITY_TERMINALS="kitty")
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn("unknown terminal in PARITY_TERMINALS: kitty", result.stderr)

    def test_a_valid_subset_gets_past_the_validation(self) -> None:
        result = self.main("screen", PARITY_TERMINALS="freminal")
        self.assertEqual(result.returncode, 1)
        self.assertNotIn("PARITY_TERMINALS", result.stderr)

    def test_the_single_terminal_commands_ignore_the_variable(self) -> None:
        for command in ("preflight", "smoke freminal blink", "frametimes", "collector-smoke-one freminal"):
            with self.subTest(command=command):
                result = self.main(command, PARITY_TERMINALS="kitty")
                self.assertNotIn("unknown terminal in PARITY_TERMINALS", result.stderr)

    def test_the_usage_documents_the_variable(self) -> None:
        result = self.run_script("usage")
        self.assertIn("PARITY_TERMINALS", result.stdout)


if __name__ == "__main__":
    os.environ.pop("PARITY_TERMINALS", None)
    unittest.main()
