#!/usr/bin/env python3
"""Tests for the frame-times pass: `run-matrix.sh frametimes`, the freminal-only
scope it relies on, and `capture-steady.sh --frame-times`.

Nothing real is touched. `hyprctl`, `loginctl`, `sudo`, `ss`, `systemd-inhibit`,
`nix` and `git` are fakes placed first on PATH, the steps of the runner that would
open or measure a window are stubbed, and the runner that capture-steady.sh calls
is a stand-in that only records its arguments. No window is ever opened.

Run with: python3 -m unittest assets/profiling/parity/test_frame_times_capture.py
(or `python3 test_frame_times_capture.py` from this directory).
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import test_unattended as base  # noqa: E402
from frame_times import MANIFEST_COLUMNS  # noqa: E402
from test_frame_times import line as frame_line  # noqa: E402

PARITY = base.PARITY
BASH = base.BASH
JQ = base.JQ
SYSTEM_BASH = base.SYSTEM_BASH
RUN_MATRIX = base.RUN_MATRIX
CAPTURE = base.CAPTURE
WORKLOADS = base.WORKLOADS
PINS = base.PINS
FRAME_TIMES = PARITY / "frame_times.py"


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class FreminalOnlyScopeTests(unittest.TestCase):
    """PARITY_SCOPE=freminal-only drops the peers, perf, the GPU tool and sudo."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.session = base.FakeSession(self.root / "session")
        self.calls = self.root / "required"
        freminal = self.root / "freminal"
        base.write_executable(freminal, f"#!{BASH}\n:\n")
        self.env = self.session.env()
        self.env.update(
            FREMINAL_BIN=str(freminal),
            WEZTERM_BIN=str(self.root / "no-wezterm"),
            GHOSTTY_BIN=str(self.root / "no-ghostty"),
            PARITY_GPU_PCI="0000:03:00.0",
        )

    def preflight(self, scope: str | None) -> subprocess.CompletedProcess:
        env = dict(self.env)
        if scope is not None:
            env["PARITY_SCOPE"] = scope
        script = f"""
        source '{RUN_MATRIX}'
        require_command() {{ printf '%s\\n' "$1" >>'{self.calls}'; }}
        parity_resource_guard() {{ :; }}
        parity_preflight_tool() {{ :; }}
        preflight
        """
        return base.run_bash(textwrap.dedent(script), env, cwd=self.root)

    def required(self) -> list[str]:
        return self.calls.read_text(encoding="utf-8").split()

    def test_the_full_scope_requires_the_peers_and_the_collectors(self) -> None:
        result = self.preflight(None)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing pinned WezTerm", result.stderr)
        for tool in ("perf", "lspci", "sudo", "amdgpu_top"):
            self.assertIn(tool, self.required())

    def test_the_freminal_only_scope_needs_no_peer_or_collector(self) -> None:
        result = self.preflight("freminal-only")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("missing pinned", result.stderr)
        self.assertNotIn("Tracefs", result.stdout)
        for tool in ("perf", "lspci", "sudo", "amdgpu_top"):
            self.assertNotIn(tool, self.required())
        for tool in ("wtype", "hyprctl", "python3", "jq"):
            self.assertIn(tool, self.required())

    def test_sudo_that_would_prompt_is_a_problem_only_outside_the_scope(self) -> None:
        self.session.set_sudo_rc(1)
        for scope, expected in (("full", True), ("freminal-only", False)):
            with self.subTest(scope=scope):
                env = dict(self.env)
                env["PARITY_SCOPE"] = scope
                result = base.run_bash(
                    f"source '{base.WORKLOADS}'; parity_session_problems", env, cwd=self.root
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual("sudo cannot run without a password" in result.stdout, expected, result.stdout)


@unittest.skipUnless(BASH and JQ and SYSTEM_BASH.exists(), "needs bash, jq and the NixOS system bash")
class RunFrameTimesTests(unittest.TestCase):
    """The real run_frametimes loop with every step that would open a window stubbed."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.session = base.FakeSession(self.root / "session")
        self.work = self.root / "work"
        self.work.mkdir()
        self.out = self.root / "out"
        self.launches = self.root / "launches"
        self.frame = frame_line(frame=1, total=2500)

    def run_pass(
        self, *, flip_after_first_launch: bool = False, attendance: str = "attended", **extra_env: str
    ) -> subprocess.CompletedProcess:
        off = '[{"name": "DP-1", "disabled": false, "dpmsStatus": false}]'
        flip = (
            f"printf '%s' '{off}' >'{self.session.root}/monitors.json'" if flip_after_first_launch else ":"
        )
        # `sleep` is shadowed so the warm-up and the measured interval each log one
        # frame line; only the second is inside the interval. A stub input loop does
        # the same for the workloads that type or page.
        script = f"""
        source '{RUN_MATRIX}'
        ASSUME_READY=true
        ATTENDANCE={attendance}
        interaction_notice() {{ :; }}
        verify_series_geometry() {{ :; }}
        prepare_workload_before_warmup() {{ :; }}
        verify_grid() {{ :; }}
        verify_grid_stable() {{ :; }}
        verify_freminal_renderer() {{ :; }}
        assert_workload_live() {{ :; }}
        parity_terminate_tree() {{ :; }}
        parity_workload_preflight() {{ :; }}
        launch_terminal() {{
            printf '%s %s %s\\n' "$1" "$2" "${{FREMINAL_RUST_LOG}}" >>'{self.launches}'
            {flip}
            mkdir -p "$4"
            : >"$4/freminal.stdout.log"
            LAUNCHED_PID=999 LAUNCHED_SHELL_PID=999
            OWNED_START_TIMES[999]=1
        }}
        sleep() {{
            printf '%s\\n' '{self.frame}' >>"${{FRAME_RUN_DIR}}/freminal.stdout.log"
            command sleep "$@"
        }}
        parity_type_loop() {{ printf '%s\\n' '{self.frame}' >>"${{FRAME_RUN_DIR}}/freminal.stdout.log"; command sleep 1; }}
        parity_page_scroll_loop() {{ parity_type_loop; }}
        run_frametimes '{self.out}'
        """
        env = self.session.env()
        env.update(extra_env)
        return base.run_bash(textwrap.dedent(script), env, cwd=self.work)

    def launched(self) -> list[list[str]]:
        if not self.launches.exists():
            return []
        return [row.split(" ", 2) for row in self.launches.read_text(encoding="utf-8").splitlines()]

    def manifest_rows(self) -> list[list[str]]:
        text = (self.out / "frametimes-intervals.csv").read_text(encoding="utf-8").splitlines()
        self.assertEqual(text[0], ",".join(MANIFEST_COLUMNS))
        return [row.split(",") for row in text[1:]]

    def test_default_workloads_and_durations(self) -> None:
        # Not run: just read the defaults the script declares.
        result = base.run_bash(
            f"source '{RUN_MATRIX}'; "
            "printf '%s|%s|%s|%s\\n' \"${FRAMETIMES_WORKLOADS[*]}\" \"$FRAMETIMES_DEFAULT_DURATION\" "
            '"$FRAMETIMES_DEFAULT_WARMUP" "$FRAMETIMES_DEFAULT_REPEATS"',
            self.session.env(),
            cwd=self.work,
        )
        workloads, duration, warmup, repeats = result.stdout.strip().split("|")
        self.assertEqual(
            workloads.split(),
            ["page-scroll-fast", "throughput", "sustained-output-varying", "btop-default", "typing"],
        )
        self.assertEqual((duration, warmup, repeats), ("90", "5", "1"))

    def test_runs_freminal_only_one_window_per_workload_with_the_frame_times_target(self) -> None:
        result = self.run_pass(
            PARITY_FRAMETIMES_WORKLOADS="throughput typing",
            PARITY_FRAMETIMES_DURATION="1",
            PARITY_FRAMETIMES_WARMUP="1",
        )
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        launched = self.launched()
        self.assertEqual([row[0] for row in launched], ["freminal", "freminal"])
        for row in launched:
            self.assertIn("freminal::frame_times=debug", row[2])
            self.assertIn("freminal_windowing::gl_context=info", row[2], "the renderer check needs this line")
        self.assertEqual([r[1] for r in self.manifest_rows()], ["throughput", "typing"])

    def test_the_interval_excludes_the_warm_up_and_the_report_counts_only_it(self) -> None:
        result = self.run_pass(
            PARITY_FRAMETIMES_WORKLOADS="throughput",
            PARITY_FRAMETIMES_DURATION="1",
            PARITY_FRAMETIMES_WARMUP="1",
        )
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        summary = (self.out / "frame-times-summary.txt").read_text(encoding="utf-8")
        # The window logs one frame line during warm-up (excluded) and one in the interval.
        self.assertEqual(summary.count("frames=1 "), 1, summary)
        self.assertIn("== throughput (repeat 1) ==", summary)
        self.assertTrue((self.out / "frame-times" / "throughput-repeat-1.csv").exists())

    def test_a_workload_driven_by_input_is_measured_for_the_loops_whole_run(self) -> None:
        result = self.run_pass(
            PARITY_FRAMETIMES_WORKLOADS="typing page-scroll-fast",
            PARITY_FRAMETIMES_DURATION="1",
            PARITY_FRAMETIMES_WARMUP="1",
        )
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        summary = (self.out / "frame-times-summary.txt").read_text(encoding="utf-8")
        self.assertIn("== typing (repeat 1) ==", summary)
        self.assertIn("== page-scroll-fast (repeat 1) ==", summary)
        self.assertNotIn("no frame-times lines", summary)

    def test_repeats_run_the_whole_list_again(self) -> None:
        result = self.run_pass(
            PARITY_FRAMETIMES_WORKLOADS="throughput",
            PARITY_FRAMETIMES_DURATION="1",
            PARITY_FRAMETIMES_WARMUP="1",
            PARITY_FRAMETIMES_REPEATS="2",
        )
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual([(r[0], r[1]) for r in self.manifest_rows()], [("1", "throughput"), ("2", "throughput")])

    def test_the_config_file_records_the_knobs_and_that_wheel_is_unavailable(self) -> None:
        result = self.run_pass(
            PARITY_FRAMETIMES_WORKLOADS="throughput",
            PARITY_FRAMETIMES_DURATION="1",
            PARITY_FRAMETIMES_WARMUP="1",
        )
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        config = (self.out / "frametimes-config.txt").read_text(encoding="utf-8").splitlines()
        for expected in ("workloads=throughput", "duration_seconds=1", "warmup_seconds=1", "repeats=1"):
            self.assertIn(expected, config)
        self.assertTrue(any(c.startswith("wheel_workload=not available") for c in config))
        self.assertTrue(any(c.startswith("rust_log=") and "freminal::frame_times=debug" in c for c in config))

    def test_bad_knobs_and_unknown_workloads_are_rejected_before_any_window(self) -> None:
        cases = (
            {"PARITY_FRAMETIMES_DURATION": "0"},
            {"PARITY_FRAMETIMES_WARMUP": "x"},
            {"PARITY_FRAMETIMES_REPEATS": "-1"},
            {"PARITY_FRAMETIMES_WORKLOADS": "no-such-workload"},
            {"PARITY_FRAMETIMES_WORKLOADS": " "},
        )
        for extra in cases:
            with self.subTest(extra=extra):
                result = self.run_pass(**extra)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertEqual(self.launched(), [])

    def test_a_pass_whose_log_has_no_frame_lines_fails(self) -> None:
        # No instrumentation: the stubs write a line that is not a frame-times line.
        self.frame = "2026 INFO freminal: not a frame line"
        result = self.run_pass(
            PARITY_FRAMETIMES_WORKLOADS="throughput",
            PARITY_FRAMETIMES_DURATION="1",
            PARITY_FRAMETIMES_WARMUP="1",
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("no frame-times lines", (self.out / "frame-times-summary.txt").read_text(encoding="utf-8"))

    def test_an_unattended_pass_stops_before_the_next_window_when_the_screen_goes_dark(self) -> None:
        result = self.run_pass(
            flip_after_first_launch=True,
            attendance="unattended",
            PARITY_FRAMETIMES_WORKLOADS="throughput typing",
            PARITY_FRAMETIMES_DURATION="1",
            PARITY_FRAMETIMES_WARMUP="1",
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual([row[0] for row in self.launched()], ["freminal"])
        self.assertIn("aborting before the freminal window for workload typing", result.stderr)

    def test_an_unattended_pass_needs_no_sudo(self) -> None:
        self.session.set_sudo_rc(1)
        result = self.run_pass(
            attendance="unattended",
            PARITY_FRAMETIMES_WORKLOADS="throughput",
            PARITY_FRAMETIMES_DURATION="1",
            PARITY_FRAMETIMES_WARMUP="1",
        )
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)


FAKE_RUNNER = """#!{bash}
printf '%s scope=%s\\n' "$*" "${{PARITY_SCOPE:-unset}}" >>"$FAKE_LOG/runner-calls"
case "$1" in
preflight) echo "fake preflight passed" ;;
session-guard)
    echo "fake guard" ;
    [[ ${{FAKE_GUARD_RC:-0}} -eq 0 ]] || {{ echo "unattended session guard FAILED: fake" >&2; exit "$FAKE_GUARD_RC"; }}
    ;;
frametimes)
    printf 'repeat,workload,log,start_bytes,end_bytes,wall_seconds\\n' >"$2/frametimes-intervals.csv"
    printf 'workload=throughput\\n' >"$2/frametimes-config.txt"
    if [[ -n ${{FAKE_FRAME_LOG:-}} ]]; then
        printf '1,throughput,%s,0,%s,2.0\\n' "$FAKE_FRAME_LOG" "$(stat -c %s "$FAKE_FRAME_LOG")" >>"$2/frametimes-intervals.csv"
    fi
    if [[ ${{FAKE_FRAMETIMES_RC:-0}} -eq 0 ]]; then
        printf 'fake frame-times summary\\n' >"$2/frame-times-summary.txt"
    fi
    exit "${{FAKE_FRAMETIMES_RC:-0}}"
    ;;
steady)
    printf 'fake summary\\n' >"$2/steady-summary.txt"
    ;;
esac
"""

# A nix that records every argument and builds a package whose binary has (or has
# not) the frame-times instrumentation, depending on whether the expression asked
# for the feature.
FAKE_NIX_BUILD = """#!{bash}
args=("$@")
printf '%s\\n' "${{args[*]}}" >>"$FAKE_LOG/nix-calls"
case " ${{args[*]}} " in
*" config show system "*) echo x86_64-linux; exit 0 ;;
esac
. "$PARITY_FAKE_PINS"
expr=
for ((i = 0; i < ${{#args[@]}}; i++)); do
    [[ ${{args[i]}} == --expr ]] && expr=${{args[i + 1]}}
done
if [[ -n $expr ]]; then
    out="$FAKE_STORE/freminal-package"
    mkdir -p "$out/bin"
    printf '%s\\n' "$expr" >"$FAKE_LOG/nix-expr"
    if [[ $expr == *'freminal/frame-profiling'* ]]; then
        printf '#!%s\\n# freminal::frame_times\\n' "{bash}" >"$out/bin/freminal"
    else
        printf '#!%s\\n:\\n' "{bash}" >"$out/bin/freminal"
    fi
    chmod +x "$out/bin/freminal"
    echo "$out"
    exit 0
fi
for a in "${{args[@]}}"; do
    case "$a" in
    *'#'*)
        attr=${{a##*#}}
        found=
        while read -r pin_attr pin_out; do
            [[ $pin_attr == "$attr" ]] && {{ echo "$pin_out"; found=1; }}
        done < <(parity_pin_table)
        if [[ -z $found ]]; then
            mkdir -p "$FAKE_STORE/$attr/bin"
            echo "$FAKE_STORE/$attr"
        fi
        ;;
    esac
done
"""


@unittest.skipUnless(BASH and JQ and SYSTEM_BASH.exists(), "needs bash, jq and the NixOS system bash")
class CaptureFrameTimesTests(unittest.TestCase):
    """capture-steady.sh --frame-times run end to end against fakes and a stand-in runner."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.parity = self.root / "parity"
        self.parity.mkdir()
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.store = self.root / "store"
        self.log = self.root / "log"
        self.log.mkdir()
        shutil.copy(CAPTURE, self.parity / "capture-steady.sh")
        shutil.copy(WORKLOADS, self.parity / "workloads.sh")
        shutil.copy(FRAME_TIMES, self.parity / "frame_times.py")
        procps = self.store / "procps-4.0.7"
        (procps / "bin").mkdir(parents=True)
        base.write_executable(
            procps / "bin" / "vmstat",
            f"#!{BASH}\n"
            "echo 'procs -----------memory---------- ---swap-- -----io---- -system-- -------cpu-------'\n"
            "echo ' r  b   swpd   free   buff  cache   si   so    bi    bo   in   cs us sy id wa st gu'\n"
            "for i in 1 2 3 4 5; do echo ' 0  0      0      0      0      0    0    0     0     0    0    0  1  0 99  0  0  0'; done\n",
        )
        pins = PINS.read_text(encoding="utf-8").splitlines()
        rewritten = [
            f'readonly PARITY_WATCH_OUT="{procps}"' if line.startswith("readonly PARITY_WATCH_OUT=") else line
            for line in pins
        ]
        (self.parity / "pins.sh").write_text("\n".join(rewritten) + "\n", encoding="utf-8")
        base.write_executable(self.parity / "run-matrix.sh", FAKE_RUNNER.format(bash=BASH))
        base.write_executable(self.bin / "nix", FAKE_NIX_BUILD.format(bash=BASH))
        base.write_executable(self.bin / "git", base.FAKE_GIT.format(bash=BASH))
        base.write_executable(self.bin / "systemd-inhibit", base.FAKE_INHIBIT.format(bash=BASH))
        base.write_executable(
            self.bin / "hyprctl",
            f"#!{BASH}\n"
            "[[ $1 == version ]] && { [[ $HYPRLAND_INSTANCE_SIGNATURE == sigA ]] || exit 1; echo fake; }\n"
            "exit 0\n",
        )
        self.runtime = base.make_runtime_dir(self.root)
        # The peers' font is not needed in this pass: no fc-list is provided.
        self.instrumented = self.root / "freminal-instrumented"
        base.write_executable(self.instrumented, f"#!{BASH}\n# freminal::frame_times\n")
        self.plain = self.root / "freminal-plain"
        base.write_executable(self.plain, f"#!{BASH}\n:\n")
        (self.root / "psi").write_text(
            "some avg10=0.00 avg60=0.00 avg300=0.00 total=0\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
            encoding="utf-8",
        )
        self.output = self.root / "result.txt"
        self.env = dict(os.environ)
        self.env.pop("FREMINAL_BIN", None)
        self.env.update(
            PATH=f"{self.bin}:{os.environ['PATH']}",
            HOME=str(self.root),
            TMPDIR=str(self.root),
            WAYLAND_DISPLAY="wayland-1",
            XDG_RUNTIME_DIR=str(self.runtime),
            HYPRLAND_INSTANCE_SIGNATURE="sigA",
            PARITY_GPU_PCI="none",
            PARITY_PSI_FILE=str(self.root / "psi"),
            PARITY_FAKE_PINS=str(self.parity / "pins.sh"),
            FAKE_STORE=str(self.store),
            FAKE_LOG=str(self.log),
            FAKE_ROOT=str(self.root),
        )

    def capture(self, *args: str, **extra_env: str) -> subprocess.CompletedProcess:
        env = dict(self.env)
        env.setdefault("FREMINAL_BIN", str(self.instrumented))
        env.update(extra_env)
        return subprocess.run(
            [str(self.parity / "capture-steady.sh"), *args, str(self.output)],
            capture_output=True,
            text=True,
            env=env,
            timeout=120,
            check=False,
        )

    def runner_calls(self) -> list[str]:
        path = self.log / "runner-calls"
        return path.read_text(encoding="utf-8").splitlines() if path.exists() else []

    def calls(self, command: str) -> list[str]:
        return [c for c in self.runner_calls() if c.startswith(f"{command} ")]

    def header(self) -> list[str]:
        text = self.output.read_text(encoding="utf-8")
        section = text.split("==== capture-header ====\n", 1)[1].split("\n==== ", 1)[0]
        return section.splitlines()

    def section(self, name: str) -> str:
        text = self.output.read_text(encoding="utf-8")
        return text.split(f"==== {name} ====\n", 1)[1].split("\n==== ", 1)[0]

    def test_it_runs_the_frametimes_command_not_the_steady_one(self) -> None:
        result = self.capture("--frame-times")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(len(self.calls("frametimes")), 1)
        self.assertEqual(self.calls("steady"), [])
        self.assertNotIn("--assume-ready", self.calls("frametimes")[0])
        self.assertIn("pass=frame-times", self.header())

    def test_the_result_file_carries_the_header_the_summary_and_the_intervals(self) -> None:
        result = self.capture("--frame-times")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        text = self.output.read_text(encoding="utf-8")
        self.assertTrue(text.startswith("freminal GUI-thread frame-time capture\n"))
        for name in (
            "capture-header",
            "system-info",
            "quiet-before",
            "quiet-after",
            "frame-times-summary.txt",
            "frametimes-intervals.csv",
        ):
            self.assertIn(f"==== {name} ====", text)
        self.assertIn("fake frame-times summary", self.section("frame-times-summary.txt"))
        self.assertIn("cpufreq_scaling_governor=", self.section("system-info"))
        self.assertIn("monitors=", self.section("system-info"))
        self.assertIn("script_commit=0123456789abcdef0123456789abcdef01234567", self.header())

    def test_the_whole_pass_runs_freminal_only_and_says_so(self) -> None:
        result = self.capture("--frame-times", "--unattended")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertIn("scope=freminal-only", self.header())
        # Every call to the runner, preflight and guard included, sees the scope.
        self.assertTrue(self.runner_calls())
        for call in self.runner_calls():
            self.assertTrue(call.endswith("scope=freminal-only"), call)

    def test_unattended_forwards_the_flags_and_holds_the_inhibitor(self) -> None:
        result = self.capture("--frame-times", "--unattended")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        call = self.calls("frametimes")[0]
        self.assertIn("--assume-ready", call)
        self.assertIn("--unattended", call)
        self.assertIn("unattended=yes", self.header())
        guard = next(i for i, c in enumerate(self.runner_calls()) if c.startswith("session-guard"))
        run = next(i for i, c in enumerate(self.runner_calls()) if c.startswith("frametimes "))
        self.assertLess(guard, run)
        inhibit = (self.log / "inhibit-calls").read_text(encoding="utf-8").splitlines()
        self.assertIn("run-matrix.sh frametimes", inhibit[-1])

    def test_prepare_only_builds_and_checks_but_opens_no_window(self) -> None:
        result = self.capture("--frame-times", "--prepare-only", "--unattended")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(self.calls("frametimes"), [])
        self.assertTrue(any(c.startswith("preflight") for c in self.runner_calls()))
        self.assertTrue(any(c.startswith("session-guard") for c in self.runner_calls()))
        self.assertIn("no window was opened", self.output.read_text(encoding="utf-8"))
        self.assertIn(
            f"freminal_frame_times_instrumentation=present in {self.instrumented}", self.header()
        )

    def test_a_terminal_subset_does_not_affect_the_freminal_only_pass(self) -> None:
        result = self.capture("--frame-times", PARITY_TERMINALS="wezterm")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(len(self.calls("frametimes")), 1)

    def test_a_binary_without_the_instrumentation_is_refused_before_any_window(self) -> None:
        result = self.capture("--frame-times", FREMINAL_BIN=str(self.plain))
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.calls("frametimes"), [])
        text = self.output.read_text(encoding="utf-8")
        self.assertIn("has no freminal::frame_times instrumentation", text)
        self.assertIn("freminal_frame_times_instrumentation=absent", text)

    def test_the_build_asks_the_flake_package_for_the_frame_profiling_feature(self) -> None:
        result = self.capture("--frame-times", FREMINAL_BIN="")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        expr = (self.log / "nix-expr").read_text(encoding="utf-8")
        self.assertIn("cargoBuildFeatures", expr)
        self.assertIn("freminal/frame-profiling", expr)
        self.assertIn("doCheck = false", expr)
        self.assertTrue(any(line.startswith("freminal_features=frame-profiling") for line in self.header()))
        self.assertIn(f"freminal_exe={self.store}/freminal-package/bin/freminal", self.header())

    def test_the_steady_build_does_not_ask_for_the_feature(self) -> None:
        result = self.capture(FREMINAL_BIN="")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        expr = (self.log / "nix-expr").read_text(encoding="utf-8")
        self.assertNotIn("frame-profiling", expr)

    def test_only_the_pins_the_pass_uses_are_realised(self) -> None:
        result = self.capture("--frame-times")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        pins = self.section("pins-verified")
        self.assertIn("btop ", pins)
        self.assertIn("procps ", pins)
        for peer in ("wezterm", "ghostty", "htop"):
            self.assertNotIn(f"{peer} ", pins)
        nix_calls = (self.log / "nix-calls").read_text(encoding="utf-8")
        self.assertNotIn("#wezterm", nix_calls)
        self.assertNotIn("#ghostty", nix_calls)
        self.assertNotIn("#perf", nix_calls)

    def test_the_duration_knobs_are_recorded_as_overrides(self) -> None:
        result = self.capture(
            "--frame-times",
            PARITY_FRAMETIMES_DURATION="10",
            PARITY_FRAMETIMES_WARMUP="2",
            PARITY_FRAMETIMES_WORKLOADS="throughput",
        )
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        header = self.header()
        self.assertIn("override_PARITY_FRAMETIMES_DURATION=10", header)
        self.assertIn("override_PARITY_FRAMETIMES_WARMUP=2", header)
        self.assertIn("override_PARITY_FRAMETIMES_WORKLOADS=throughput", header)

    def test_a_run_that_stops_early_still_reports_the_intervals_it_measured(self) -> None:
        frames = self.root / "freminal.stdout.log"
        frames.write_text("".join(frame_line(frame=n, total=3000 + n * 500) + "\n" for n in range(1, 4)), encoding="utf-8")
        result = self.capture("--frame-times", FAKE_FRAME_LOG=str(frames), FAKE_FRAMETIMES_RC="1")
        self.assertNotEqual(result.returncode, 0)
        summary = self.section("frame-times-summary.txt")
        self.assertIn("== throughput (repeat 1) ==", summary)
        self.assertIn("frames=3", summary)
        self.assertIn("==== failure ====", self.output.read_text(encoding="utf-8"))

    def test_a_failed_guard_stops_before_any_window(self) -> None:
        result = self.capture("--frame-times", "--unattended", FAKE_GUARD_RC="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.calls("frametimes"), [])
        self.assertIn("the session is not ready for an unattended run", self.output.read_text(encoding="utf-8"))

    def test_it_is_rejected_with_the_live_reading_mode(self) -> None:
        result = self.capture("--frame-times", "--live-reading")
        self.assertEqual(result.returncode, 2)
        self.assertIn("--frame-times applies to the steady capture", result.stderr)
        self.assertEqual(self.runner_calls(), [])

    def test_the_default_output_name_says_frametimes(self) -> None:
        env = dict(self.env)
        env["FREMINAL_BIN"] = str(self.instrumented)
        result = subprocess.run(
            [str(self.parity / "capture-steady.sh"), "--frame-times", "--prepare-only"],
            capture_output=True,
            text=True,
            env=env,
            timeout=120,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        results = list(self.root.glob("freminal-frametimes-*.txt"))
        self.assertEqual(len(results), 1, result.stdout)

    def test_the_steady_default_is_unchanged(self) -> None:
        result = self.capture(FREMINAL_BIN=str(self.plain))
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(len(self.calls("steady")), 1)
        self.assertEqual(self.calls("frametimes"), [])
        self.assertIn("pass=steady", self.header())
        self.assertTrue(all(c.endswith("scope=unset") for c in self.runner_calls()), self.runner_calls())


if __name__ == "__main__":
    unittest.main()
