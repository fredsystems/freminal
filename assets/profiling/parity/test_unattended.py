#!/usr/bin/env python3
"""Tests for the unattended steady capture: the session guards in workloads.sh,
the per-window check in run-matrix.sh, and the `--unattended` plumbing in
capture-steady.sh.

Nothing real is touched. `hyprctl`, `loginctl`, `sudo`, `systemd-inhibit`, `nix`,
`git` and `fc-list` are fakes placed first on PATH, /proc is replaced by a fake
tree where the guard scans for lock screens, and the runner that capture-steady.sh
calls is a stand-in that only records its arguments. No window is ever opened.

Run with: python3 -m unittest assets/profiling/parity/test_unattended.py
(or `python3 test_unattended.py` from this directory).
"""

from __future__ import annotations

import json
import os
import shutil
import signal
import socket
import stat
import subprocess
import tempfile
import textwrap
import time
import unittest
from collections.abc import Callable
from pathlib import Path

PARITY = Path(__file__).resolve().parent
WORKLOADS = PARITY / "workloads.sh"
RUN_MATRIX = PARITY / "run-matrix.sh"
CAPTURE = PARITY / "capture-steady.sh"
PINS = PARITY / "pins.sh"
BASH = shutil.which("bash")
JQ = shutil.which("jq")
SYSTEM_BASH = Path("/run/current-system/sw/bin/bash")

HEALTHY_MONITORS = [
    {"name": "DP-1", "disabled": False, "dpmsStatus": True},
    {"name": "HDMI-A-1", "disabled": False, "dpmsStatus": True},
]


def write_executable(path: Path, text: str) -> None:
    path.write_text(text, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


def make_socket(path: Path) -> None:
    """A real unix socket file at PATH (bound, then closed: the file remains)."""
    path.parent.mkdir(parents=True, exist_ok=True)
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        sock.bind(str(path))
    finally:
        sock.close()


def make_runtime_dir(
    root: Path, wayland: tuple[str, ...] = ("wayland-1",), hypr: tuple[str, ...] = ("sigA",)
) -> Path:
    """A fake XDG_RUNTIME_DIR holding compositor sockets, as a real one does."""
    runtime = root / "xdg"
    runtime.mkdir(parents=True)
    for name in wayland:
        make_socket(runtime / name)
    for signature in hypr:
        make_socket(runtime / "hypr" / signature / ".socket.sock")
    return runtime


class FakeSession:
    """Fake `hyprctl`, `loginctl` and `sudo` plus a fake /proc, in one temp dir."""

    def __init__(self, root: Path) -> None:
        self.root = root
        self.bin = root / "bin"
        self.proc = root / "proc"
        self.bin.mkdir(parents=True)
        self.proc.mkdir()
        write_executable(
            self.bin / "hyprctl",
            textwrap.dedent(
                f"""\
                #!{BASH}
                case "$*" in
                "monitors all -j") cat {root}/monitors.json; exit "$(cat {root}/hyprctl_rc)" ;;
                "version") grep -qx "$HYPRLAND_INSTANCE_SIGNATURE" {root}/live_sigs || exit 1; echo "Hyprland fake" ;;
                "monitors -j") cat {root}/monitors.json ;;
                "clients -j") echo '[]' ;;
                *) exit 1 ;;
                esac
                """
            ),
        )
        write_executable(
            self.bin / "loginctl",
            textwrap.dedent(
                f"""\
                #!{BASH}
                [[ $1 == show-session ]] && {{ cat {root}/locked_hint; exit 0; }}
                [[ $1 == show-user ]] && {{ echo 7; exit 0; }}
                exit 1
                """
            ),
        )
        write_executable(
            self.bin / "sudo",
            textwrap.dedent(
                f"""\
                #!{BASH}
                [[ $1 == -n ]] || exit 99
                exit "$(cat {root}/sudo_rc)"
                """
            ),
        )
        # An `ss` with no sockets: the desktop resource guard (which runs whether or
        # not a run is unattended) must see a healthy desktop, whatever this host is.
        write_executable(self.bin / "ss", f"#!{BASH}\necho 'Netid State Recv-Q Send-Q Local Address:Port Peer Address:Port Process'\n")
        (root / "live_sigs").write_text("sigA\n", encoding="utf-8")
        self.runtime = make_runtime_dir(root)
        self.set_monitors(HEALTHY_MONITORS)
        self.set_locked_hint("no")
        self.set_sudo_rc(0)
        (root / "hyprctl_rc").write_text("0\n", encoding="utf-8")

    def set_monitors(self, monitors: list[dict]) -> None:
        (self.root / "monitors.json").write_text(json.dumps(monitors), encoding="utf-8")

    def set_locked_hint(self, value: str) -> None:
        (self.root / "locked_hint").write_text(value + "\n", encoding="utf-8")

    def set_sudo_rc(self, rc: int) -> None:
        (self.root / "sudo_rc").write_text(f"{rc}\n", encoding="utf-8")

    def add_process(self, pid: int, exe: str) -> None:
        """A fake process whose /proc/PID/exe points at EXE (need not exist)."""
        directory = self.proc / str(pid)
        directory.mkdir()
        os.symlink(exe, directory / "exe")

    def env(self) -> dict[str, str]:
        env = dict(os.environ)
        env["PATH"] = f"{self.bin}:{env['PATH']}"
        env["PARITY_PROC_ROOT"] = str(self.proc)
        env["XDG_SESSION_ID"] = "7"
        env["PARITY_MAX_INFLIGHT_FDS"] = "1000000000"
        env["XDG_RUNTIME_DIR"] = str(self.runtime)
        env["WAYLAND_DISPLAY"] = "wayland-1"
        env["HYPRLAND_INSTANCE_SIGNATURE"] = "sigA"
        return env


def run_bash(script: str, env: dict[str, str], cwd: Path | None = None) -> subprocess.CompletedProcess:
    return subprocess.run(
        [BASH or "bash", "-c", script],
        capture_output=True,
        text=True,
        env=env,
        cwd=cwd,
        timeout=60,
        check=False,
    )


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class SessionGuardTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.session = FakeSession(Path(self._tmp.name))

    def guard(self) -> subprocess.CompletedProcess:
        return run_bash(f"source '{WORKLOADS}'; parity_session_guard", self.session.env())

    def test_a_healthy_session_passes(self) -> None:
        result = self.guard()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("guard passed", result.stdout)
        self.assertEqual(result.stderr, "")

    def test_a_locked_session_fails(self) -> None:
        self.session.set_locked_hint("yes")
        result = self.guard()
        self.assertEqual(result.returncode, 1)
        self.assertIn("session 7 is locked", result.stderr)

    def test_a_running_lock_screen_fails_even_when_logind_says_unlocked(self) -> None:
        self.session.add_process(4242, "/nix/store/x-hyprlock-0.9/bin/.hyprlock-wrapped")
        result = self.guard()
        self.assertEqual(result.returncode, 1)
        self.assertIn("a lock screen is running (hyprlock, pid 4242)", result.stderr)

    def test_an_unrelated_process_is_not_a_lock_screen(self) -> None:
        self.session.add_process(4243, "/nix/store/x-bash/bin/bash")
        self.session.add_process(4244, "/nix/store/x-hyprland/bin/Hyprland")
        self.assertEqual(self.guard().returncode, 0)

    def test_dpms_off_fails_and_names_the_monitor(self) -> None:
        self.session.set_monitors(
            [HEALTHY_MONITORS[0], {"name": "HDMI-A-1", "disabled": False, "dpmsStatus": False}]
        )
        result = self.guard()
        self.assertEqual(result.returncode, 1)
        self.assertIn("monitor HDMI-A-1 has DPMS off", result.stderr)
        self.assertNotIn("DP-1", result.stderr)

    def test_a_disabled_monitor_fails(self) -> None:
        self.session.set_monitors(
            [HEALTHY_MONITORS[0], {"name": "eDP-1", "disabled": True, "dpmsStatus": True}]
        )
        result = self.guard()
        self.assertEqual(result.returncode, 1)
        self.assertIn("monitor eDP-1 is disabled", result.stderr)

    def test_no_monitors_fails(self) -> None:
        self.session.set_monitors([])
        result = self.guard()
        self.assertEqual(result.returncode, 1)
        self.assertIn("no monitors", result.stderr)

    def test_an_unreachable_compositor_fails(self) -> None:
        (self.session.root / "hyprctl_rc").write_text("1\n", encoding="utf-8")
        result = self.guard()
        self.assertEqual(result.returncode, 1)
        self.assertIn("cannot list the monitors", result.stderr)

    def test_sudo_needing_a_password_fails(self) -> None:
        self.session.set_sudo_rc(1)
        result = self.guard()
        self.assertEqual(result.returncode, 1)
        self.assertIn("sudo cannot run without a password", result.stderr)

    def test_every_problem_is_reported_together(self) -> None:
        self.session.set_locked_hint("yes")
        self.session.set_sudo_rc(1)
        self.session.set_monitors([{"name": "DP-1", "disabled": False, "dpmsStatus": False}])
        stderr = self.guard().stderr
        for expected in ("is locked", "DPMS off", "sudo cannot"):
            self.assertIn(expected, stderr)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class WindowGuardTests(unittest.TestCase):
    """The per-window check, driven through the real run_series_capture loop with
    every step that would open or measure a window stubbed out."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.session = FakeSession(self.root / "session")
        self.work = self.root / "work"
        self.work.mkdir()
        self.launches = self.root / "launches"

    def series(self, attendance: str, flip_after_first_launch: bool) -> subprocess.CompletedProcess:
        off = json.dumps([{"name": "DP-1", "disabled": False, "dpmsStatus": False}])
        flip = (
            f"printf '%s' '{off}' >'{self.session.root}/monitors.json'"
            if flip_after_first_launch
            else ":"
        )
        script = f"""
        source '{RUN_MATRIX}'
        ASSUME_READY=true
        ATTENDANCE={attendance}
        SAMPLE_WARMUP=0 SAMPLE_DURATION=1 SAMPLE_REPEATS=1
        collector_preflight() {{ :; }}
        record_metadata() {{ :; }}
        collector_overhead_control() {{ :; }}
        interaction_notice() {{ :; }}
        verify_series_geometry() {{ :; }}
        prepare_workload_before_warmup() {{ :; }}
        verify_grid() {{ :; }}
        verify_grid_stable() {{ :; }}
        record_gpu_status() {{ :; }}
        verify_freminal_renderer() {{ :; }}
        assert_workload_live() {{ :; }}
        start_workload_after_warmup() {{ :; }}
        capture_collectors() {{ :; }}
        append_sample_csv() {{ :; }}
        parity_terminate_tree() {{ :; }}
        launch_terminal() {{
            printf '%s\\n' "$1" >>'{self.launches}'
            {flip}
            LAUNCHED_PID=999 LAUNCHED_SHELL_PID=999
            OWNED_START_TIMES[999]=1
        }}
        run_series_capture steady '{self.root}/out' idle-steady
        """
        return run_bash(textwrap.dedent(script), self.session.env(), cwd=self.work)

    def launched(self) -> list[str]:
        return self.launches.read_text(encoding="utf-8").split() if self.launches.exists() else []

    def test_a_healthy_unattended_series_runs_every_window(self) -> None:
        result = self.series("unattended", flip_after_first_launch=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.launched(), ["freminal", "wezterm", "ghostty"])

    def test_the_screen_going_dark_mid_series_aborts_before_the_next_window(self) -> None:
        result = self.series("unattended", flip_after_first_launch=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.launched(), ["freminal"], "no window may open after the guard fails")
        self.assertIn("aborting before the wezterm window for workload idle-steady", result.stderr)
        self.assertIn("DPMS off", result.stderr)

    def test_an_attended_series_does_not_consult_the_guard(self) -> None:
        result = self.series("attended", flip_after_first_launch=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.launched(), ["freminal", "wezterm", "ghostty"])


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class RunnerArgumentTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.session = FakeSession(self.root / "session")

    def parsed(self, *args: str) -> list[str]:
        quoted = " ".join(f"'{a}'" for a in args)
        result = run_bash(
            f"source '{RUN_MATRIX}'; parse_args {quoted}; printf '%s %s' \"$ASSUME_READY\" \"$ATTENDANCE\"",
            self.session.env(),
            cwd=self.root,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.split()

    def test_default_is_attended_and_not_assumed_ready(self) -> None:
        self.assertEqual(self.parsed("/tmp/out"), ["false", "attended"])

    def test_assume_ready_alone_stays_attended(self) -> None:
        self.assertEqual(self.parsed("--assume-ready"), ["true", "attended"])

    def test_unattended_implies_assume_ready(self) -> None:
        self.assertEqual(self.parsed("/tmp/out", "--unattended"), ["true", "unattended"])

    def test_unattended_flag_is_not_taken_for_the_output_directory(self) -> None:
        result = run_bash(
            f"source '{RUN_MATRIX}'; matrix_output_dir --unattended --assume-ready /tmp/dir",
            self.session.env(),
            cwd=self.root,
        )
        self.assertEqual(result.stdout.strip(), "/tmp/dir")

    def test_the_session_guard_subcommand_runs_the_guard_and_opens_no_window(self) -> None:
        ok = subprocess.run(
            [str(RUN_MATRIX), "session-guard"], capture_output=True, text=True, env=self.session.env(), timeout=60
        )
        self.assertEqual(ok.returncode, 0, ok.stderr)
        self.session.set_locked_hint("yes")
        locked = subprocess.run(
            [str(RUN_MATRIX), "session-guard"], capture_output=True, text=True, env=self.session.env(), timeout=60
        )
        self.assertEqual(locked.returncode, 1)
        self.assertIn("is locked", locked.stderr)

    def test_environment_txt_records_the_attendance(self) -> None:
        tools = self.root / "tools"
        tools.mkdir()
        for name in ("wezterm", "ghostty"):
            write_executable(tools / name, f"#!{BASH}\necho '{name} 0.0'\n")
        write_executable(tools / "freminal", f"#!{BASH}\n:\n")
        write_executable(self.session.bin / "lspci", f"#!{BASH}\n:\n")
        for attendance, expected in (("attended", "unattended=no"), ("unattended", "unattended=yes")):
            out = self.root / attendance
            out.mkdir()
            env = self.session.env()
            env.update(
                WEZTERM_BIN=str(tools / "wezterm"),
                GHOSTTY_BIN=str(tools / "ghostty"),
                FREMINAL_BIN=str(tools / "freminal"),
                PARITY_GPU_PCI="none",
            )
            result = run_bash(
                f"source '{RUN_MATRIX}'; ATTENDANCE={attendance}; "
                f"git() {{ echo deadbeef; }}; record_metadata '{out}'",
                env,
                cwd=self.root,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            lines = (out / "environment.txt").read_text(encoding="utf-8").splitlines()
            self.assertIn(expected, lines)
            self.assertIn("wayland_display=wayland-1", lines)
            self.assertIn("hyprland_instance_signature=sigA", lines)


@unittest.skipUnless(BASH, "needs bash")
class SessionEnvironmentTests(unittest.TestCase):
    """parity_resolve_session_env: verify what is set, derive what is not."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        # hyprctl succeeds only for the signatures listed in live_sigs.
        write_executable(
            self.bin / "hyprctl",
            f"#!{BASH}\n"
            f'[[ $1 == version ]] && grep -qx "$HYPRLAND_INSTANCE_SIGNATURE" {self.root}/live_sigs\n',
        )
        (self.root / "live_sigs").write_text("sigA\nsigB\n", encoding="utf-8")

    def live(self, *signatures: str) -> None:
        (self.root / "live_sigs").write_text("".join(f"{s}\n" for s in signatures), encoding="utf-8")

    def resolve(
        self,
        runtime: Path | None,
        wayland: str | None = None,
        signature: str | None = None,
        **extra: str,
    ) -> subprocess.CompletedProcess:
        env = {k: v for k, v in os.environ.items() if k not in ("XDG_RUNTIME_DIR", "WAYLAND_DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE")}
        env["PATH"] = f"{self.bin}:{env['PATH']}"
        if runtime is not None:
            env["XDG_RUNTIME_DIR"] = str(runtime)
        if wayland is not None:
            env["WAYLAND_DISPLAY"] = wayland
        if signature is not None:
            env["HYPRLAND_INSTANCE_SIGNATURE"] = signature
        env.update(extra)
        return run_bash(
            f"source '{WORKLOADS}'; parity_resolve_session_env && parity_session_env_report",
            env,
        )

    def report(self, result: subprocess.CompletedProcess) -> dict[str, str]:
        self.assertEqual(result.returncode, 0, result.stderr)
        return dict(line.split("=", 1) for line in result.stdout.splitlines())

    def test_inherited_and_valid_values_are_verified_and_kept(self) -> None:
        runtime = make_runtime_dir(self.root)
        values = self.report(self.resolve(runtime, "wayland-1", "sigA"))
        self.assertEqual(values["xdg_runtime_dir"], str(runtime))
        self.assertEqual(values["wayland_display"], "wayland-1")
        self.assertEqual(values["hyprland_instance_signature"], "sigA")
        for key in ("xdg_runtime_dir_source", "wayland_display_source", "hyprland_instance_signature_source"):
            self.assertTrue(values[key].startswith("inherited"), values[key])

    def test_unset_wayland_display_and_signature_are_derived(self) -> None:
        runtime = make_runtime_dir(self.root)
        values = self.report(self.resolve(runtime))
        self.assertEqual(values["wayland_display"], "wayland-1")
        self.assertEqual(values["hyprland_instance_signature"], "sigA")
        self.assertTrue(values["wayland_display_source"].startswith("derived"))
        self.assertTrue(values["hyprland_instance_signature_source"].startswith("derived"))
        self.assertTrue(values["xdg_runtime_dir_source"].startswith("inherited"))

    def test_the_resolved_values_are_exported_to_child_processes(self) -> None:
        runtime = make_runtime_dir(self.root)
        env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE")}
        env["PATH"] = f"{self.bin}:{env['PATH']}"
        env["XDG_RUNTIME_DIR"] = str(runtime)
        result = run_bash(
            f"source '{WORKLOADS}'; parity_resolve_session_env; "
            "bash -c 'echo \"$WAYLAND_DISPLAY $HYPRLAND_INSTANCE_SIGNATURE\"'",
            env,
        )
        self.assertEqual(result.stdout.strip(), "wayland-1 sigA")

    def test_an_unset_runtime_dir_is_derived_from_the_user_id_when_it_is_ours(self) -> None:
        user_dir = self.root / "run-user" / str(os.getuid())
        make_socket(user_dir / "wayland-1")
        make_socket(user_dir / "hypr" / "sigA" / ".socket.sock")
        values = self.report(self.resolve(None, PARITY_RUN_USER_ROOT=str(self.root / "run-user")))
        self.assertEqual(values["xdg_runtime_dir"], str(user_dir))
        self.assertTrue(values["xdg_runtime_dir_source"].startswith("derived"))
        self.assertEqual(values["wayland_display"], "wayland-1")

    def test_an_unset_runtime_dir_with_no_user_directory_fails_clearly(self) -> None:
        result = self.resolve(None, PARITY_RUN_USER_ROOT=str(self.root / "nowhere"))
        self.assertEqual(result.returncode, 1)
        self.assertIn("XDG_RUNTIME_DIR is unset", result.stderr)

    def test_a_set_runtime_dir_that_is_not_a_directory_fails(self) -> None:
        result = self.resolve(self.root / "missing")
        self.assertEqual(result.returncode, 1)
        self.assertIn("is not a directory", result.stderr)

    def test_no_wayland_socket_fails_and_says_what_to_set(self) -> None:
        runtime = make_runtime_dir(self.root, wayland=())
        result = self.resolve(runtime)
        self.assertEqual(result.returncode, 1)
        self.assertIn("0 wayland-N sockets", result.stderr)
        self.assertIn("set WAYLAND_DISPLAY", result.stderr)

    def test_several_wayland_sockets_fail_and_are_listed(self) -> None:
        runtime = make_runtime_dir(self.root, wayland=("wayland-1", "wayland-2"))
        result = self.resolve(runtime)
        self.assertEqual(result.returncode, 1)
        self.assertIn("2 wayland-N sockets", result.stderr)
        self.assertIn("wayland-1 wayland-2", result.stderr)
        self.assertIn("set WAYLAND_DISPLAY", result.stderr)

    def test_other_files_in_the_runtime_dir_are_not_wayland_candidates(self) -> None:
        runtime = make_runtime_dir(self.root)
        (runtime / "wayland-1.lock").write_text("", encoding="utf-8")  # a lock file
        (runtime / "wayland-7").write_text("", encoding="utf-8")  # right name, not a socket
        make_socket(runtime / "noctalia-wayland-1.sock")  # another application's socket
        make_socket(runtime / "wayland-1.sock")  # not the compositor's naming
        values = self.report(self.resolve(runtime))
        self.assertEqual(values["wayland_display"], "wayland-1")

    def test_a_set_but_wrong_wayland_display_fails(self) -> None:
        runtime = make_runtime_dir(self.root)
        (runtime / "wayland-9").write_text("", encoding="utf-8")
        for wrong in ("wayland-3", "wayland-9"):
            with self.subTest(wrong=wrong):
                result = self.resolve(runtime, wrong, "sigA")
                self.assertEqual(result.returncode, 1)
                self.assertIn(f"WAYLAND_DISPLAY={wrong} is set but", result.stderr)

    def test_an_absolute_wayland_display_is_checked_where_it_points(self) -> None:
        runtime = make_runtime_dir(self.root)
        values = self.report(self.resolve(runtime, str(runtime / "wayland-1"), "sigA"))
        self.assertEqual(values["wayland_display"], str(runtime / "wayland-1"))

    def test_no_hyprland_instance_fails_and_says_what_to_set(self) -> None:
        runtime = make_runtime_dir(self.root, hypr=())
        result = self.resolve(runtime)
        self.assertEqual(result.returncode, 1)
        self.assertIn("0 live Hyprland instances", result.stderr)
        self.assertIn("set HYPRLAND_INSTANCE_SIGNATURE", result.stderr)

    def test_several_live_instances_fail_and_are_listed(self) -> None:
        runtime = make_runtime_dir(self.root, hypr=("sigA", "sigB"))
        result = self.resolve(runtime)
        self.assertEqual(result.returncode, 1)
        self.assertIn("2 live Hyprland instances", result.stderr)
        self.assertIn("sigA sigB", result.stderr)

    def test_stale_instances_are_skipped(self) -> None:
        runtime = make_runtime_dir(self.root, hypr=("sigA", "sigB"))
        (runtime / "hypr" / "sigDir").mkdir()  # directory with no socket at all
        (runtime / "hypr" / "sigFile").mkdir()
        (runtime / "hypr" / "sigFile" / ".socket.sock").write_text("", encoding="utf-8")  # not a socket
        # hyprctl would answer for the two socket-less directories, so only the
        # socket check can exclude them; sigB has a socket but hyprctl cannot reach it.
        self.live("sigA", "sigDir", "sigFile")
        values = self.report(self.resolve(runtime))
        self.assertEqual(values["hyprland_instance_signature"], "sigA")

    def test_stale_instances_are_named_when_nothing_is_live(self) -> None:
        runtime = make_runtime_dir(self.root, hypr=("sigB",))
        self.live()
        result = self.resolve(runtime)
        self.assertEqual(result.returncode, 1)
        self.assertIn("stale, skipped: sigB", result.stderr)

    def test_a_set_but_wrong_signature_fails(self) -> None:
        runtime = make_runtime_dir(self.root, hypr=("sigA", "sigB"))
        self.live("sigA")
        missing = self.resolve(runtime, "wayland-1", "sigZ")
        self.assertEqual(missing.returncode, 1)
        self.assertIn("sigZ/.socket.sock is not a socket", missing.stderr)
        dead = self.resolve(runtime, "wayland-1", "sigB")
        self.assertEqual(dead.returncode, 1)
        self.assertIn("hyprctl cannot reach that instance", dead.stderr)

    def test_a_missing_hyprctl_fails(self) -> None:
        runtime = make_runtime_dir(self.root)
        (self.bin / "hyprctl").unlink()
        # Keep every other real tool; only a hyprctl-free PATH is needed.
        result = run_bash(
            f"PATH='{self.bin}':$(dirname \"$(command -v bash)\"):$(dirname \"$(command -v id)\"):$(dirname \"$(command -v stat)\") ; "
            f"export XDG_RUNTIME_DIR='{runtime}'; source '{WORKLOADS}'; parity_resolve_session_env",
            dict(os.environ),
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("hyprctl was not found", result.stderr)

    def test_an_earlier_scripts_provenance_is_kept_for_values_it_already_derived(self) -> None:
        runtime = make_runtime_dir(self.root)
        values = self.report(
            self.resolve(
                runtime,
                "wayland-1",
                "sigA",
                PARITY_WAYLAND_DISPLAY_SOURCE="derived: by the capture script",
            )
        )
        self.assertEqual(values["wayland_display_source"], "derived: by the capture script")


FAKE_RUNNER = """#!{bash}
printf '%s\\n' "$*" >>"$FAKE_LOG/runner-calls"
case "$1" in
preflight) echo "fake preflight passed" ;;
session-guard)
    echo "fake guard" ;
    [[ ${{FAKE_GUARD_RC:-0}} -eq 0 ]] || {{ echo "unattended session guard FAILED: fake" >&2; exit "$FAKE_GUARD_RC"; }}
    ;;
steady)
    printf 'fake summary\\n' >"$2/steady-summary.txt"
    exit "${{FAKE_STEADY_RC:-0}}"
    ;;
esac
"""

# A runner whose `steady` pass never ends by itself. Like the real runner it is
# a bash script found through `env`, and it spends its time in one long
# foreground `sleep`, during which bash holds its TERM trap. On TERM it takes a
# moment to tear down, as the real runner does with its windows, and says so, so
# a test can tell "asked to stop" from "gone". The sleep is far longer than any
# test: a test that returns quickly has interrupted it.
HANGING_RUNNER = """#!/usr/bin/env bash
printf '%s\\n' "$*" >>"$FAKE_LOG/runner-calls"
case "$1" in
preflight) echo "fake preflight passed" ;;
steady)
    echo $$ >"$FAKE_LOG/runner-pid"
    trap 'echo term >>"$FAKE_LOG/runner-events"; sleep 1; echo exited >>"$FAKE_LOG/runner-events"; exit 143' TERM
    echo started >"$FAKE_LOG/runner-started"
    while :; do sleep 300; done
    ;;
esac
"""

# Appended to the fake `vmstat` the quiet check runs: records whether the
# runner was still alive when each quiet check measured.
VMSTAT_RECORDS_RUNNER = (
    'if [[ -r "$FAKE_LOG/runner-pid" ]] && kill -0 "$(cat "$FAKE_LOG/runner-pid")" 2>/dev/null; '
    'then echo alive >>"$FAKE_LOG/quiet-check-runner"; else echo dead >>"$FAKE_LOG/quiet-check-runner"; fi\n'
)

# An idle inhibitor as the real one behaves for this purpose: it runs its command
# as a child and waits for it, and it does not pass a TERM on to it.
WRAPPING_INHIBIT = """#!{bash}
printf '%s\\n' "$*" >>"$FAKE_LOG/inhibit-calls"
while [[ $1 == --* ]]; do shift; done
"$@" &
wait $!
exit $?
"""

FAKE_NIX = """#!{bash}
args=("$@")
case " ${{args[*]}} " in
*" config show system "*) echo x86_64-linux; exit 0 ;;
esac
. "$PARITY_FAKE_PINS"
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

FAKE_GIT = """#!{bash}
while [[ $1 == -C ]]; do shift 2; done
case "$1 $2" in
"rev-parse --show-toplevel") echo "$FAKE_ROOT" ;;
"rev-parse HEAD") echo 0123456789abcdef0123456789abcdef01234567 ;;
"status --porcelain") ;;
esac
"""

FAKE_INHIBIT = """#!{bash}
printf '%s\\n' "$*" >>"$FAKE_LOG/inhibit-calls"
[[ ${{FAKE_INHIBIT_RC:-0}} -eq 0 ]] || exit "$FAKE_INHIBIT_RC"
while [[ $1 == --* ]]; do shift; done
exec "$@"
"""


@unittest.skipUnless(BASH and JQ and SYSTEM_BASH.exists(), "needs bash, jq and the NixOS system bash")
class CaptureSteadyTests(unittest.TestCase):
    """capture-steady.sh run end to end against fakes and a stand-in runner."""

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
        # The `watch` pin's out path is where the quiet check finds vmstat.
        procps = self.store / "procps-4.0.7"
        (procps / "bin").mkdir(parents=True)
        write_executable(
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
        write_executable(self.parity / "run-matrix.sh", FAKE_RUNNER.format(bash=BASH))
        write_executable(self.bin / "nix", FAKE_NIX.format(bash=BASH))
        write_executable(self.bin / "git", FAKE_GIT.format(bash=BASH))
        write_executable(self.bin / "systemd-inhibit", FAKE_INHIBIT.format(bash=BASH))
        write_executable(
            self.bin / "hyprctl",
            f"#!{BASH}\n"
            '[[ $1 == version ]] && { [[ $HYPRLAND_INSTANCE_SIGNATURE == sigA ]] || exit 1; echo fake; }\n'
            "exit 0\n",
        )
        self.runtime = make_runtime_dir(self.root)
        write_executable(self.bin / "fc-list", f"#!{BASH}\necho 'CaskaydiaCove Nerd Font'\n")
        freminal = self.root / "freminal"
        write_executable(freminal, f"#!{BASH}\n:\n")
        (self.root / "psi").write_text(
            "some avg10=0.00 avg60=0.00 avg300=0.00 total=0\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
            encoding="utf-8",
        )
        self.output = self.root / "result.txt"
        self.env = dict(os.environ)
        self.env.update(
            PATH=f"{self.bin}:{os.environ['PATH']}",
            HOME=str(self.root),
            TMPDIR=str(self.root),
            WAYLAND_DISPLAY="wayland-1",
            XDG_RUNTIME_DIR=str(self.runtime),
            HYPRLAND_INSTANCE_SIGNATURE="sigA",
            FREMINAL_BIN=str(freminal),
            PARITY_GPU_PCI="none",
            PARITY_PSI_FILE=str(self.root / "psi"),
            PARITY_FAKE_PINS=str(self.parity / "pins.sh"),
            FAKE_STORE=str(self.store),
            FAKE_LOG=str(self.log),
            FAKE_ROOT=str(self.root),
        )

    def capture(
        self, *args: str, unset: tuple[str, ...] = (), **extra_env: str
    ) -> subprocess.CompletedProcess:
        env = dict(self.env)
        env.update(extra_env)
        for name in unset:
            env.pop(name, None)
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

    def inhibit_calls(self) -> list[str]:
        path = self.log / "inhibit-calls"
        return path.read_text(encoding="utf-8").splitlines() if path.exists() else []

    def header(self) -> list[str]:
        text = self.output.read_text(encoding="utf-8")
        section = text.split("==== capture-header ====\n", 1)[1].split("\n==== ", 1)[0]
        return section.splitlines()

    def steady_calls(self) -> list[str]:
        return [c for c in self.runner_calls() if c.startswith("steady ")]

    def test_the_default_stays_interactive(self) -> None:
        result = self.capture()
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(len(self.steady_calls()), 1)
        self.assertNotIn("--assume-ready", self.steady_calls()[0])
        self.assertNotIn("--unattended", self.steady_calls()[0])
        self.assertIn("unattended=no", self.header())
        self.assertFalse(any(c.startswith("session-guard") for c in self.runner_calls()))
        self.assertEqual(self.inhibit_calls(), [], "no inhibitor outside unattended mode")

    def test_unattended_forwards_assume_ready_and_records_unattended_yes(self) -> None:
        result = self.capture("--unattended")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        calls = self.steady_calls()
        self.assertEqual(len(calls), 1)
        self.assertIn("--assume-ready", calls[0])
        self.assertIn("--unattended", calls[0])
        self.assertIn("unattended=yes", self.header())
        guard_index = next(i for i, c in enumerate(self.runner_calls()) if c.startswith("session-guard"))
        steady_index = next(i for i, c in enumerate(self.runner_calls()) if c.startswith("steady "))
        self.assertLess(guard_index, steady_index, "the guard must run before the matrix")

    def test_unattended_holds_an_idle_and_sleep_inhibitor_for_the_run(self) -> None:
        self.assertEqual(self.capture("--unattended").returncode, 0)
        calls = self.inhibit_calls()
        self.assertGreaterEqual(len(calls), 2, "one probe and one run")
        run = calls[-1]
        for expected in ("--what=idle:sleep", "--who=freminal-parity", "--mode=block", "run-matrix.sh steady"):
            self.assertIn(expected, run)
        self.assertTrue(any("idle_inhibitor=systemd-inhibit" in line for line in self.header()))

    def test_without_an_inhibitor_the_run_continues_and_says_so(self) -> None:
        result = self.capture("--unattended", FAKE_INHIBIT_RC="1")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(len(self.steady_calls()), 1)
        self.assertIn("--unattended", self.steady_calls()[0])
        self.assertTrue(any(line.startswith("idle_inhibitor=unavailable") for line in self.header()))

    def test_a_failed_guard_stops_before_any_window_and_is_in_the_result_file(self) -> None:
        result = self.capture("--unattended", FAKE_GUARD_RC="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.steady_calls(), [], "the matrix must not start")
        text = self.output.read_text(encoding="utf-8")
        self.assertIn("the session is not ready for an unattended run", text)
        self.assertIn("unattended session guard FAILED", text)

    def test_prepare_only_with_unattended_runs_the_checks_and_nothing_else(self) -> None:
        result = self.capture("--prepare-only", "--unattended")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertTrue(any(c.startswith("session-guard") for c in self.runner_calls()))
        self.assertEqual(self.steady_calls(), [])
        self.assertIn("unattended=yes", self.header())

    def test_unattended_is_rejected_with_the_live_reading_mode(self) -> None:
        result = self.capture("--live-reading", "--unattended")
        self.assertEqual(result.returncode, 2)
        self.assertIn("--unattended applies to the steady capture", result.stderr)
        self.assertEqual(self.runner_calls(), [])

    def test_a_shell_without_the_session_variables_still_runs_and_records_how_they_were_found(self) -> None:
        result = self.capture(
            "--unattended", unset=("WAYLAND_DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE")
        )
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        header = self.header()
        self.assertIn("session_wayland_display=wayland-1", header)
        self.assertIn("session_hyprland_instance_signature=sigA", header)
        self.assertTrue(any(line.startswith("session_wayland_display_source=derived") for line in header))
        self.assertTrue(
            any(line.startswith("session_hyprland_instance_signature_source=derived") for line in header)
        )
        self.assertTrue(any(line.startswith("session_xdg_runtime_dir_source=inherited") for line in header))
        self.assertEqual(len(self.steady_calls()), 1)

    def test_inherited_values_are_recorded_as_inherited(self) -> None:
        self.assertEqual(self.capture().returncode, 0)
        header = self.header()
        self.assertTrue(any(line.startswith("session_wayland_display_source=inherited") for line in header))
        self.assertTrue(
            any(line.startswith("session_hyprland_instance_signature_source=inherited") for line in header)
        )

    def test_an_unresolvable_session_stops_every_mode_but_the_live_reading(self) -> None:
        make_socket(self.runtime / "wayland-2")  # a second compositor socket: ambiguous
        for args in ((), ("--unattended",), ("--prepare-only",)):
            with self.subTest(args=args):
                result = self.capture(*args, unset=("WAYLAND_DISPLAY",))
                self.assertNotEqual(result.returncode, 0)
                text = self.output.read_text(encoding="utf-8")
                self.assertIn("set WAYLAND_DISPLAY", text)
                self.assertIn("wayland-1 wayland-2", text)
                self.assertEqual(self.steady_calls(), [])

    def assert_nothing_ran(self) -> None:
        self.assertEqual(self.runner_calls(), [], "no runner command may be invoked")
        self.assertEqual(self.inhibit_calls(), [])
        self.assertFalse(self.output.exists(), "no result file")
        self.assertEqual(list(self.root.glob("freminal-*-*")), [], "no raw output directory")

    def test_a_set_terminal_subset_is_refused_before_anything_runs(self) -> None:
        for value in ("freminal wezterm", "freminal wezterm ghostty", "freminal freminal-base", "", "nonsense"):
            for args in ((), ("--unattended",)):
                with self.subTest(value=value, args=args):
                    result = self.capture(*args, PARITY_TERMINALS=value)
                    self.assertEqual(result.returncode, 2, result.stderr + result.stdout)
                    self.assertIn("PARITY_TERMINALS is set", result.stderr)
                    self.assertIn("default three-terminal comparison", result.stderr)
                    self.assert_nothing_ran()

    def test_the_terminal_subset_is_refused_even_without_a_usable_session(self) -> None:
        make_socket(self.runtime / "wayland-2")  # ambiguous: the session check would fail
        result = self.capture(unset=("WAYLAND_DISPLAY",), PARITY_TERMINALS="freminal")
        self.assertEqual(result.returncode, 2)
        self.assertIn("PARITY_TERMINALS is set", result.stderr)
        self.assert_nothing_ran()

    def test_an_unset_terminal_subset_behaves_as_before(self) -> None:
        result = self.capture(unset=("PARITY_TERMINALS",))
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(len(self.steady_calls()), 1)
        self.assertIn("fake summary", self.output.read_text(encoding="utf-8"))

    def test_the_other_modes_are_not_affected_by_a_terminal_subset(self) -> None:
        result = self.capture("--prepare-only", PARITY_TERMINALS="freminal")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(self.steady_calls(), [])

    # How long a test waits for an observable event before failing, in seconds.
    WAIT_LIMIT = 60

    def interrupted_run(
        self, send: Callable[[subprocess.Popen[str]], None], capture_args: tuple[str, ...] = ()
    ) -> tuple[int, int]:
        """Start a capture whose runner hangs, `send` it an interruption once the
        runner is up, and return the capture's exit status and the runner's pid.

        The capture runs in its own session so that a signal sent to its process
        group, as Ctrl-C does, reaches the runner and the capture but not the test.
        """
        write_executable(self.parity / "run-matrix.sh", HANGING_RUNNER)
        vmstat = self.store / "procps-4.0.7" / "bin" / "vmstat"
        vmstat.write_text(vmstat.read_text(encoding="utf-8") + VMSTAT_RECORDS_RUNNER, encoding="utf-8")
        process = subprocess.Popen(
            [str(self.parity / "capture-steady.sh"), *capture_args, str(self.output)],
            env=self.env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            start_new_session=True,
            # A test runner started with SIGINT ignored (a backgrounded or
            # `trap "" INT` parent) would pass that on, and bash cannot trap a
            # signal that was ignored when it started.
            preexec_fn=lambda: signal.signal(signal.SIGINT, signal.SIG_DFL),
        )

        def stop_group() -> None:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.communicate()

        self.addCleanup(stop_group)
        deadline = time.monotonic() + self.WAIT_LIMIT
        while not (self.log / "runner-started").exists():
            self.assertIsNone(process.poll(), "the capture ended before the runner started")
            self.assertLess(time.monotonic(), deadline, "the runner never started")
            time.sleep(0.02)
        runner_pid = int((self.log / "runner-pid").read_text(encoding="utf-8"))
        send(process)
        process.communicate(timeout=self.WAIT_LIMIT)
        return process.returncode, runner_pid

    def assert_runner_stopped_before_the_after_run_check(self, runner_pid: int) -> None:
        with self.assertRaises(ProcessLookupError, msg="the runner is still alive"):
            os.kill(runner_pid, 0)
        self.assertEqual(
            (self.log / "runner-events").read_text(encoding="utf-8").split(),
            ["term", "exited"],
            "the runner was asked to stop and finished tearing down",
        )
        self.assertEqual(
            (self.log / "quiet-check-runner").read_text(encoding="utf-8").split(),
            ["dead", "dead"],
            "the before-run and after-run quiet checks both ran with no runner alive",
        )
        self.assertTrue(self.output.exists(), "the result file is still written")

    def test_term_to_the_capture_stops_the_runner_before_the_after_run_check(self) -> None:
        status, runner_pid = self.interrupted_run(lambda process: process.send_signal(signal.SIGTERM))
        self.assertEqual(status, 143)
        self.assert_runner_stopped_before_the_after_run_check(runner_pid)

    def test_ctrl_c_to_the_process_group_stops_the_runner_before_the_after_run_check(self) -> None:
        status, runner_pid = self.interrupted_run(lambda process: os.killpg(process.pid, signal.SIGINT))
        self.assertEqual(status, 130)
        self.assert_runner_stopped_before_the_after_run_check(runner_pid)

    def test_term_to_an_unattended_capture_stops_the_runner_behind_the_inhibitor(self) -> None:
        # Unattended, the runner is the inhibitor's child, so the process the
        # capture started is the inhibitor and the runner's long `sleep` is one
        # level further down. The run must still end by the runner's teardown,
        # not after the sleep.
        write_executable(self.bin / "systemd-inhibit", WRAPPING_INHIBIT.format(bash=BASH))
        started = time.monotonic()
        status, runner_pid = self.interrupted_run(
            lambda process: process.send_signal(signal.SIGTERM), ("--unattended",)
        )
        self.assertEqual(status, 143)
        self.assertLess(time.monotonic() - started, 30, "ended by the sleep, not by the teardown")
        self.assertTrue(
            any("run-matrix.sh steady" in call for call in self.inhibit_calls()),
            "the runner really ran behind the inhibitor",
        )
        self.assert_runner_stopped_before_the_after_run_check(runner_pid)

    def test_unattended_alone_is_rejected_for_unknown_combinations_only(self) -> None:
        # `--pid` without --live-reading was already rejected; unattended must not hide that.
        result = self.capture("--unattended", "--pid", "1")
        self.assertEqual(result.returncode, 2)


if __name__ == "__main__":
    unittest.main()
