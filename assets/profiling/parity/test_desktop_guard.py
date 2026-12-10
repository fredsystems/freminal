#!/usr/bin/env python3
"""Tests for desktop_guard.py and the guards wired around every window.

The in-flight fd probe is checked against a stubbed `send` (the bisection) and
against the real kernel (descriptors this test leaves in flight must raise the
measured count). `ss` is a fake that prints a prepared file, /proc is a fake tree
(PARITY_PROC_ROOT), and run-matrix.sh is sourced into bash with every step that
would open a window stubbed out.

Run with: python3 -m unittest assets/profiling/parity/test_desktop_guard.py
(or `python3 test_desktop_guard.py` from this directory).
"""

from __future__ import annotations

import array
import contextlib
import io
import os
import resource
import shutil
import socket
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import desktop_guard as dg  # noqa: E402
from test_unattended import FakeSession, write_executable  # noqa: E402

SCRIPT = HERE / "desktop_guard.py"
RUN_MATRIX = HERE / "run-matrix.sh"
BASH = shutil.which("bash")
JQ = shutil.which("jq")

HEADER = "Netid State Recv-Q Send-Q Local Address:Port Peer Address:Port Process"


def row(
    recv: int = 0,
    send: int = 0,
    local: str = "*",
    local_inode: int = 1,
    peer_inode: int = 2,
    procs: tuple[tuple[str, int], ...] = (),
    state: str = "ESTAB",
    netid: str = "u_str",
) -> str:
    users = ""
    if procs:
        users = "  users:(" + ",".join(f'("{name}",pid={pid},fd=7)' for name, pid in procs) + ")"
    return f"{netid} {state} {recv} {send} {local} {local_inode} * {peer_inode}{users}"


def ss_text(*rows: str) -> str:
    return "\n".join([HEADER, *rows]) + "\n"


class FdBisectionTests(unittest.TestCase):
    @staticmethod
    def kernel(count: int):
        calls: list[int] = []

        def send(limit: int) -> bool:
            calls.append(limit)
            return count <= limit  # refused while the user's count is above the sender's limit

        return send, calls

    def test_the_smallest_accepted_limit_is_the_count(self) -> None:
        for count in (0, 1, 2, 37, 255, 256, 700, 1023, 1024, 5000):
            with self.subTest(count=count):
                send, _ = self.kernel(count)
                self.assertEqual(dg.bisect_inflight(send, 524_288), count)

    def test_it_takes_about_log_n_probes(self) -> None:
        send, calls = self.kernel(213)
        dg.bisect_inflight(send, 524_288)
        self.assertLessEqual(len(calls), 21)

    def test_a_count_above_the_hard_limit_is_reported_as_unmeasurable(self) -> None:
        send, _ = self.kernel(10_000)
        self.assertIsNone(dg.bisect_inflight(send, 4096))

    def test_below_the_threshold_is_healthy_and_at_or_above_it_is_refused(self) -> None:
        self.assertEqual(dg.fd_headroom_problems(255, 256), [])
        for count in (256, 257, 900):
            with self.subTest(count=count):
                (problem,) = dg.fd_headroom_problems(count, 256)
                self.assertIn(f"{count} file descriptors are in flight", problem)

    def test_the_message_names_the_limit_desktop_apps_run_with_and_how_to_find_the_culprit(self) -> None:
        (problem,) = dg.fd_headroom_problems(300, 256)
        for expected in ("PARITY_MAX_INFLIGHT_FDS", "1024", "ETOOMANYREFS", "ss -xpn", "Recv-Q", "stale"):
            self.assertIn(expected, problem)

    def test_a_count_above_the_hard_limit_says_so(self) -> None:
        (problem,) = dg.fd_headroom_problems(None, 256, hard=4096)
        self.assertIn("more than 4096", problem)


@unittest.skipIf(os.geteuid() == 0, "the kernel exempts root from the in-flight limit")
class FdProbeKernelTests(unittest.TestCase):
    def test_descriptors_left_in_flight_raise_the_measured_count(self) -> None:
        before = dg.measure_inflight()
        self.assertIsNotNone(before)
        left, right = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        carried = os.open(os.devnull, os.O_RDONLY)
        try:
            for _ in range(40):
                left.sendmsg([b"x"], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [carried]))])
            after = dg.measure_inflight()
        finally:
            left.close()
            right.close()  # closing the unread end releases the in-flight fds
            os.close(carried)
        self.assertIsNotNone(after)
        # Other processes of this user can move the count a little while we measure.
        self.assertGreaterEqual(after - before, 40 - 5)

    def test_the_process_limit_is_restored_after_measuring(self) -> None:
        before = resource.getrlimit(resource.RLIMIT_NOFILE)
        dg.measure_inflight()
        self.assertEqual(resource.getrlimit(resource.RLIMIT_NOFILE), before)

    def test_no_descriptor_leaks_from_the_probe(self) -> None:
        count = len(os.listdir("/proc/self/fd"))
        dg.measure_inflight()
        self.assertEqual(len(os.listdir("/proc/self/fd")), count)


class FdLimitExemptionTests(unittest.TestCase):
    """Root and CAP_SYS_RESOURCE are not subject to the in-flight limit, so the bisect reads 0."""

    # CapEff as /proc/self/status prints it: bit 24 set, then a mask without it.
    WITH_CAP = "Name:\tpython3\nCapPrm:\t0000000001000000\nCapEff:\t0000000001000000\nCapBnd:\t000001ffffffffff\n"
    WITHOUT_CAP = "Name:\tpython3\nCapEff:\t0000000000000000\n"
    ONLY_SYS_ADMIN = "CapEff:\t0000000000200000\n"  # bit 21
    OTHER_CAPS = "CapEff:\t000001fffedfffff\n"  # every capability but bits 21 and 24

    def test_the_effective_mask_is_read_from_the_status_text(self) -> None:
        self.assertEqual(dg.effective_capabilities(self.WITH_CAP), 1 << 24)
        self.assertEqual(dg.effective_capabilities(self.WITHOUT_CAP), 0)
        self.assertIsNone(dg.effective_capabilities("Name:\tpython3\n"))
        self.assertIsNone(dg.effective_capabilities("CapEff:\tnot-hex\n"))

    def test_cap_sys_resource_is_detected_by_bit_24_only(self) -> None:
        self.assertEqual(dg.fd_limit_exemption(1000, self.WITH_CAP), "running with CAP_SYS_RESOURCE")
        self.assertEqual(dg.fd_limit_exemption(1000, self.ONLY_SYS_ADMIN), "running with CAP_SYS_ADMIN")
        self.assertIsNone(dg.fd_limit_exemption(1000, self.WITHOUT_CAP))
        self.assertIsNone(dg.fd_limit_exemption(1000, self.OTHER_CAPS))
        self.assertIsNone(dg.fd_limit_exemption(1000, ""), "an unreadable status is not an exemption")

    def test_root_is_exempt_whatever_the_status_says(self) -> None:
        self.assertEqual(dg.fd_limit_exemption(0, self.WITHOUT_CAP), "running as root")

    def test_an_exempt_process_is_warned_and_not_measured(self) -> None:
        for euid, status, reason in (
            (0, self.WITHOUT_CAP, "running as root"),
            (1000, self.WITH_CAP, "running with CAP_SYS_RESOURCE"),
            (1000, self.ONLY_SYS_ADMIN, "running with CAP_SYS_ADMIN"),
        ):
            with self.subTest(reason=reason):
                stderr = io.StringIO()
                with (
                    mock.patch.object(dg.os, "geteuid", return_value=euid),
                    mock.patch.object(dg, "read_proc_status", return_value=status),
                    mock.patch.object(dg, "measure_inflight", side_effect=AssertionError("must not measure")),
                    contextlib.redirect_stderr(stderr),
                ):
                    self.assertEqual(dg.check_fd_headroom(256), [])
                self.assertIn(f"warning: {reason}, which the kernel exempts", stderr.getvalue())
                self.assertIn("would read 0", stderr.getvalue())

    def test_a_process_without_the_exemption_is_measured(self) -> None:
        with (
            mock.patch.object(dg.os, "geteuid", return_value=1000),
            mock.patch.object(dg, "read_proc_status", return_value=self.WITHOUT_CAP),
            mock.patch.object(dg, "measure_inflight", return_value=300) as measure,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            problems = dg.check_fd_headroom(256)
        measure.assert_called_once()
        self.assertEqual(len(problems), 1)


class SsParsingTests(unittest.TestCase):
    def test_header_and_unparseable_lines_are_skipped(self) -> None:
        self.assertEqual(dg.parse_ss(HEADER + "\nnot a socket line\n"), [])

    def test_fields_and_owners(self) -> None:
        text = ss_text(
            row(recv=5, send=213_000, local="/run/user/1000/wayland-1", local_inode=77, peer_inode=88,
                procs=((".Hyprland-wrapp", 5850), (".Hyprland-wrapp", 5850)))
        )
        (parsed,) = dg.parse_ss(text)
        self.assertEqual((parsed.recv_q, parsed.send_q), (5, 213_000))
        self.assertEqual((parsed.local_addr, parsed.local_inode, parsed.peer_inode), ("/run/user/1000/wayland-1", "77", "88"))
        self.assertEqual(parsed.owners[0], ".Hyprland-wrapp")
        self.assertEqual(parsed.procs[0], (".Hyprland-wrapp", 5850))

    def test_a_socket_without_a_visible_process_has_no_owner(self) -> None:
        (parsed,) = dg.parse_ss(ss_text(row(local="/run/dbus/system_bus_socket", local_inode=81871, peer_inode=86862)))
        self.assertEqual(parsed.procs, ())

    def test_the_real_ss_layout_is_parsed(self) -> None:
        line = (
            'u_str ESTAB 0      0                                                                           '
            '/run/dbus/system_bus_socket 81871                * 86862    users:(("brave",pid=6666,fd=309))'
        )
        (parsed,) = dg.parse_ss(HEADER + "\n" + line + "\n")
        self.assertEqual((parsed.local_inode, parsed.peer_inode, parsed.owners), ("81871", "86862", ("brave",)))


class StuckReaderTests(unittest.TestCase):
    def find(self, *rows: str, max_queue: int = 65_536, allow: tuple[str, ...] = ()) -> dg.StuckReports:
        return dg.find_stuck_readers(dg.parse_ss(ss_text(*rows)), max_queue, frozenset(allow))

    HYPRLAND_TO_1PASSWORD = (
        row(send=213_000, local="/run/user/1000/wayland-1", local_inode=10, peer_inode=20, procs=((".Hyprland-wrapp", 5850),)),
        row(recv=213_000, local="*", local_inode=20, peer_inode=10, procs=(("1password", 102_970),)),
    )
    XWAYLAND_TO_1PASSWORD = (
        row(send=213_000, local="/tmp/.X11-unix/X0", local_inode=30, peer_inode=40, procs=(("Xwayland", 6118),)),
        row(recv=213_000, local="*", local_inode=40, peer_inode=30, procs=(("1password", 102_970),)),
    )

    def test_a_healthy_desktop_is_clean(self) -> None:
        reports = self.find(row(recv=812, local_inode=1, procs=(("vicinae", 6215),)), row(send=100, local_inode=3, procs=(("Hyprland", 1),)))
        self.assertEqual((reports.problems, reports.warnings), ([], []))

    def test_a_compositor_queue_names_the_peer_that_is_not_reading(self) -> None:
        reports = self.find(*self.HYPRLAND_TO_1PASSWORD)
        (problem,) = reports.problems  # the peer's Recv-Q is the same connection: reported once
        self.assertIn(".Hyprland-wrapp has 213000 bytes queued for 1password", problem)
        self.assertIn("not reading its Wayland socket", problem)
        self.assertIn("PARITY_MAX_STUCK_QUEUE_BYTES", problem)

    def test_xwayland_counts_as_a_display_server_even_without_a_path(self) -> None:
        reports = self.find(
            row(send=300_000, local_inode=10, peer_inode=20, procs=(("Xwayland", 9),)),
            row(local_inode=20, peer_inode=10, procs=(("steam", 77),)),
        )
        self.assertIn("Xwayland has 300000 bytes queued for steam", reports.problems[0])

    def test_a_peer_that_cannot_be_identified_is_still_refused_and_says_so(self) -> None:
        reports = self.find(row(send=300_000, local_inode=10, peer_inode=999, procs=(("Hyprland", 1),)))
        self.assertIn("an unidentified process (socket inode 999)", reports.problems[0])

    def test_a_large_recv_q_names_its_owner(self) -> None:
        reports = self.find(row(recv=90_000, local_inode=5, procs=(("lan-mouse", 4242),)))
        (problem,) = reports.problems
        self.assertIn("lan-mouse has 90000 unread bytes", problem)

    def test_a_socket_with_no_visible_owner_says_only_the_threshold_lifts_the_refusal(self) -> None:
        # `ss -p` cannot resolve another user's process, so no name is shown and no
        # allowance can match it.
        for allow in ((), ("daemon", "1password")):
            with self.subTest(allow=allow):
                reports = self.find(row(recv=90_000, local_inode=5), allow=allow)
                (problem,) = reports.problems
                self.assertEqual(reports.warnings, [])
                self.assertIn("an unidentified process (socket inode 5)", problem)
                self.assertIn("No process name is visible", problem)
                self.assertIn("PARITY_STUCK_READER_ALLOW cannot apply", problem)
                self.assertIn("the only way past this refusal is raising PARITY_MAX_STUCK_QUEUE_BYTES", problem)
                self.assertIn("(now 65536)", problem)

    def test_the_no_owner_note_follows_the_threshold_in_force(self) -> None:
        reports = self.find(row(recv=2_000, local_inode=5), max_queue=1_000)
        self.assertIn("(now 1000)", reports.problems[0])

    def test_a_compositor_queue_for_an_unidentified_peer_carries_the_same_note(self) -> None:
        reports = self.find(row(send=300_000, local_inode=10, peer_inode=999, procs=(("Hyprland", 1),)))
        self.assertIn("the only way past this refusal is raising PARITY_MAX_STUCK_QUEUE_BYTES", reports.problems[0])

    def test_a_socket_with_a_visible_owner_gets_no_threshold_note(self) -> None:
        reports = self.find(row(recv=90_000, local_inode=5, procs=(("lan-mouse", 4242),)))
        self.assertNotIn("No process name is visible", reports.problems[0])

    def test_an_ownerless_x11_queue_offers_no_allowance_it_cannot_honour(self) -> None:
        reports = self.find(row(recv=90_000, local="/tmp/.X11-unix/X0", local_inode=5), allow=("steam",))
        (problem,) = reports.problems
        self.assertNotIn("accepts it", problem)
        self.assertNotIn("PARITY_STUCK_READER_ALLOW=<name>", problem)
        self.assertIn("the only way past this refusal is raising PARITY_MAX_STUCK_QUEUE_BYTES", problem)

    def test_an_x11_queue_with_an_owner_still_offers_the_allowance(self) -> None:
        reports = self.find(*self.XWAYLAND_TO_1PASSWORD)
        self.assertIn("PARITY_STUCK_READER_ALLOW=<name> accepts it", reports.problems[0])

    def test_a_large_send_q_on_an_ordinary_process_is_not_the_display_server_check(self) -> None:
        self.assertEqual(self.find(row(send=500_000, local_inode=5, procs=(("brave", 6666),))).problems, [])

    def test_the_threshold_is_exclusive_and_configurable(self) -> None:
        at_limit = row(recv=65_536, local_inode=5, procs=(("a", 1),))
        self.assertEqual(self.find(at_limit).problems, [])
        self.assertEqual(len(self.find(row(recv=65_537, local_inode=5, procs=(("a", 1),))).problems), 1)
        self.assertEqual(len(self.find(row(recv=2_000, local_inode=5, procs=(("a", 1),)), max_queue=1_000).problems), 1)

    def test_listening_sockets_are_not_data_queues(self) -> None:
        self.assertEqual(self.find(row(recv=900_000, send=4096, state="LISTEN", procs=(("Hyprland", 1),))).problems, [])

    def test_two_different_stuck_readers_are_both_reported(self) -> None:
        reports = self.find(
            row(recv=90_000, local_inode=5, procs=(("a", 1),)), row(recv=90_000, local_inode=6, procs=(("b", 2),))
        )
        self.assertEqual(len(reports.problems), 2)

    # -- the allowance covers X11 queues only -------------------------------------

    def test_an_x11_queue_to_an_allowed_client_is_a_warning(self) -> None:
        reports = self.find(*self.XWAYLAND_TO_1PASSWORD, allow=("1password",))
        self.assertEqual(reports.problems, [])
        (warning,) = reports.warnings
        self.assertTrue(warning.startswith("allowed (1password): Xwayland has 213000 bytes queued for 1password"))

    def test_an_abstract_x11_socket_path_is_x11_too(self) -> None:
        rows = (
            row(send=213_000, local="@/tmp/.X11-unix/X0", local_inode=30, peer_inode=40, procs=(("Xwayland", 6118),)),
            row(recv=213_000, local_inode=40, peer_inode=30, procs=(("1password", 1),)),
        )
        self.assertEqual(self.find(*rows, allow=("1password",)).problems, [])

    def test_a_clients_own_unread_x11_queue_is_covered_by_the_allowance(self) -> None:
        rows = (
            row(send=0, local="/tmp/.X11-unix/X0", local_inode=30, peer_inode=40, procs=(("Xwayland", 6118),)),
            row(recv=213_000, local_inode=40, peer_inode=30, procs=(("1password", 1),)),
        )
        reports = self.find(*rows, allow=("1password",))
        self.assertEqual(reports.problems, [])
        self.assertIn("1password has 213000 unread bytes on an X11 socket", reports.warnings[0])
        self.assertEqual(len(self.find(*rows).problems), 1, "refused without the allowance")

    def test_an_x11_refusal_says_the_allowance_applies(self) -> None:
        (problem,) = self.find(*self.XWAYLAND_TO_1PASSWORD).problems
        self.assertIn("an X11 queue: PARITY_STUCK_READER_ALLOW=<name> accepts it", problem)
        self.assertIn("carries no file descriptors", problem)

    def test_a_wayland_queue_to_an_allowed_client_still_refuses(self) -> None:
        reports = self.find(*self.HYPRLAND_TO_1PASSWORD, allow=("1password", ".Hyprland-wrapp"))
        self.assertEqual(reports.warnings, [])
        (problem,) = reports.problems
        self.assertIn(".Hyprland-wrapp has 213000 bytes queued for 1password", problem)

    def test_a_clients_unread_wayland_queue_still_refuses_when_allowed_by_name(self) -> None:
        rows = (
            row(send=0, local="/run/user/1000/wayland-1", local_inode=10, peer_inode=20, procs=((".Hyprland-wrapp", 5850),)),
            row(recv=213_000, local_inode=20, peer_inode=10, procs=(("1password", 1),)),
        )
        reports = self.find(*rows, allow=("1password",))
        self.assertEqual(reports.warnings, [])
        (problem,) = reports.problems
        self.assertIn("1password has 213000 unread bytes on a Wayland socket", problem)

    def test_the_compositors_own_unread_queue_refuses(self) -> None:
        rows = (row(recv=213_000, local="/run/user/1000/wayland-1", local_inode=10, peer_inode=20, procs=((".Hyprland-wrapp", 5850),)),)
        self.assertEqual(len(self.find(*rows, allow=(".Hyprland-wrapp",)).problems), 1)

    def test_a_nested_wayland_server_is_a_wayland_queue_whatever_it_is_called(self) -> None:
        rows = (
            row(send=213_000, local="/run/user/1000/wayland-2", local_inode=10, peer_inode=20, procs=(("some-nested-wm", 4),)),
            row(recv=213_000, local_inode=20, peer_inode=10, procs=(("client", 5),)),
        )
        reports = self.find(*rows, allow=("client", "some-nested-wm"))
        self.assertEqual(reports.warnings, [])
        self.assertEqual(len(reports.problems), 1)

    def test_the_wayland_refusal_says_why_the_allowance_does_not_apply(self) -> None:
        (problem,) = self.find(*self.HYPRLAND_TO_1PASSWORD, allow=("1password",)).problems
        self.assertIn("PARITY_STUCK_READER_ALLOW does not cover Wayland queues", problem)
        self.assertIn("Wayland messages carry file descriptors", problem)
        self.assertIn("in flight", problem)

    def test_the_real_pair_hyprland_and_xwayland_with_one_allowed_client(self) -> None:
        # Both display servers are stuck on the same client: only the X11 one is excused.
        reports = self.find(*self.HYPRLAND_TO_1PASSWORD, *self.XWAYLAND_TO_1PASSWORD, allow=("1password",))
        self.assertEqual(len(reports.problems), 1)
        self.assertIn("Wayland socket", reports.problems[0])
        self.assertEqual(len(reports.warnings), 1)
        self.assertIn("X11 socket", reports.warnings[0])

    def test_an_unrelated_allowed_owner_is_unchanged(self) -> None:
        reports = self.find(row(recv=90_000, local_inode=5, procs=(("lan-mouse", 4242),)), allow=("lan-mouse",))
        self.assertEqual(reports.problems, [])
        self.assertTrue(reports.warnings[0].startswith("allowed (lan-mouse):"))

    def test_an_unrelated_owner_whose_peer_is_not_a_display_server_is_still_allowable(self) -> None:
        rows = (
            row(recv=90_000, local_inode=5, peer_inode=6, procs=(("worker", 1),)),
            row(send=1, local_inode=6, peer_inode=5, procs=(("daemon", 2),)),
        )
        self.assertEqual(self.find(*rows, allow=("worker",)).problems, [])

    def test_the_allowlist_ignores_case_and_does_not_allow_other_processes(self) -> None:
        self.assertEqual(self.find(*self.XWAYLAND_TO_1PASSWORD, allow=("1PASSWORD",)).problems, [])
        self.assertEqual(len(self.find(*self.XWAYLAND_TO_1PASSWORD, allow=("brave",)).problems), 1)

    def test_an_unidentified_owner_cannot_be_allowed(self) -> None:
        reports = self.find(row(recv=90_000, local_inode=5), allow=("anything",))
        self.assertEqual(len(reports.problems), 1)
        self.assertIn("unidentified process (socket inode 5)", reports.problems[0])


class InputSharingTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.proc = Path(self._tmp.name) / "proc"
        self.proc.mkdir()
        self.uid = os.getuid()

    def add(self, pid: int, exe: str, cgroup: str | None = None) -> None:
        directory = self.proc / str(pid)
        directory.mkdir()
        os.symlink(exe, directory / "exe")
        if cgroup is not None:
            (directory / "cgroup").write_text(cgroup + "\n", encoding="utf-8")

    def found(self, rows: list[dg.SocketRow] | None = None, uid: int | None = None) -> list[dg.InputSharer]:
        return dg.find_input_sharing(self.proc, self.uid if uid is None else uid, rows)

    def test_every_listed_tool_is_found_by_its_executable_name(self) -> None:
        names = sorted(dg.INPUT_SHARING_TOOLS)
        for index, name in enumerate(names):
            self.add(100 + index, f"/nix/store/x-{name}/bin/{name}")
        self.assertEqual([s.name for s in self.found()], names)

    def test_the_list_covers_the_known_tools(self) -> None:
        for name in (
            "lan-mouse", "input-leap", "input-leaps", "input-leapc", "barrier", "barriers", "barrierc",
            "deskflow", "deskflow-server", "deskflow-client", "deskflow-core",
            "synergy", "synergys", "synergyc", "synergy-core", "waynergy",
        ):
            self.assertIn(name, dg.INPUT_SHARING_TOOLS)

    def test_nix_wrapped_and_deleted_executables_are_found(self) -> None:
        self.add(100, "/nix/store/x-lan-mouse-0.11.0/bin/.lan-mouse-wrapped")
        self.add(101, "/nix/store/y-barrier/bin/.barriers-wrapped")
        self.add(102, "/opt/synergy/bin/synergyc (deleted)")
        self.assertEqual([s.name for s in self.found()], ["barriers", "lan-mouse", "synergyc"])

    def test_unrelated_processes_are_not_found(self) -> None:
        self.add(100, "/nix/store/x-bash/bin/bash")
        self.add(101, "/nix/store/x-mouse-tool/bin/lan-mouse-config")  # similar but not the same
        self.add(102, "/nix/store/x-hyprland/bin/Hyprland")
        self.assertEqual(self.found(), [])

    def test_processes_of_other_users_are_ignored(self) -> None:
        self.add(100, "/nix/store/x/bin/lan-mouse")
        self.assertEqual(self.found(uid=self.uid + 1), [])

    def test_a_systemd_user_unit_gives_the_stop_and_start_commands(self) -> None:
        self.add(
            100,
            "/nix/store/x/bin/.lan-mouse-wrapped",
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/lan-mouse.service",
        )
        (sharer,) = self.found()
        self.assertEqual(sharer.unit, "lan-mouse.service")
        message = dg.input_sharing_message(sharer)
        self.assertIn("lan-mouse (pid 100)", message)
        self.assertIn("systemctl --user stop lan-mouse.service", message)
        self.assertIn("systemctl --user start lan-mouse.service", message)
        self.assertIn("PARITY_ALLOW_INPUT_SHARING=1", message)
        self.assertIn("ETOOMANYREFS", message)

    def test_a_process_outside_any_unit_gets_the_pid_and_restart_advice(self) -> None:
        self.add(100, "/nix/store/x/bin/barrierc", "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-foot-1.scope")
        (sharer,) = self.found()
        self.assertIsNone(sharer.unit)
        message = dg.input_sharing_message(sharer)
        self.assertIn("not a systemd user unit: stop pid 100 and restart it afterwards", message)
        self.assertNotIn("systemctl", message)

    def test_a_missing_cgroup_file_is_not_an_error(self) -> None:
        self.add(100, "/nix/store/x/bin/synergys")
        (sharer,) = self.found()
        self.assertIsNone(sharer.unit)

    def test_the_user_manager_itself_is_not_the_unit(self) -> None:
        self.assertIsNone(dg.systemd_user_unit("0::/user.slice/user-1000.slice/user@1000.service/init.scope"))
        self.assertEqual(
            dg.systemd_user_unit("0::/user.slice/user-1000.slice/user@1000.service/app.slice/a.service/sub"), "a.service"
        )

    def test_an_eis_connection_is_found_through_the_peer_of_the_compositor_side(self) -> None:
        rows = dg.parse_ss(
            ss_text(
                row(local="/run/user/1000/eis-831", local_inode=100, peer_inode=200, procs=((".Hyprland-wrapp", 5850),)),
                row(local="*", local_inode=200, peer_inode=100, procs=((".lan-mouse-wrap", 77),)),
            )
        )
        (sharer,) = self.found(rows)
        self.assertEqual((sharer.name, sharer.pid), (".lan-mouse-wrap", 77))
        self.assertIn("EIS socket /run/user/1000/eis-831", sharer.reasons[0])

    def test_an_eis_client_that_is_also_found_by_name_is_one_entry_with_both_reasons(self) -> None:
        self.add(77, "/nix/store/x/bin/.lan-mouse-wrapped", "0::/a/b/app.slice/lan-mouse.service")
        rows = dg.parse_ss(
            ss_text(
                row(local="/run/user/1000/eis-831", local_inode=100, peer_inode=200, procs=((".Hyprland-wrapp", 5850),)),
                row(local="*", local_inode=200, peer_inode=100, procs=((".lan-mouse-wrap", 77),)),
            )
        )
        (sharer,) = self.found(rows)
        self.assertEqual(sharer.pid, 77)
        self.assertEqual(len(sharer.reasons), 2)
        self.assertEqual(sharer.unit, "lan-mouse.service")

    def test_a_listening_eis_socket_alone_is_not_a_connection(self) -> None:
        rows = dg.parse_ss(ss_text(row(local="/run/user/1000/eis-90", state="LISTEN", procs=((".thunderbird-wr", 1),))))
        self.assertEqual(self.found(rows), [])

    def test_an_unidentified_eis_client_is_reported_without_a_pid(self) -> None:
        rows = dg.parse_ss(ss_text(row(local="/run/user/1000/eis-831", local_inode=100, peer_inode=999, procs=(("Hyprland", 5850),))))
        (sharer,) = self.found(rows)
        self.assertEqual(sharer.pid, 0)
        self.assertIn("Stop whatever holds that connection", dg.input_sharing_message(sharer))

    def test_wayland_connections_are_not_eis(self) -> None:
        rows = dg.parse_ss(ss_text(row(local="/run/user/1000/wayland-1", local_inode=1, peer_inode=2, procs=(("Hyprland", 5850),))))
        self.assertEqual(self.found(rows), [])


class CommandLineTests(unittest.TestCase):
    """desktop_guard.py as the runner calls it, with a fake `ss` and a fake /proc."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.proc = self.root / "proc"
        self.proc.mkdir()
        self.set_ss(ss_text())
        write_executable(self.bin / "ss", f"#!{BASH}\ncat '{self.root}/ss.txt'\n")

    def set_ss(self, text: str) -> None:
        (self.root / "ss.txt").write_text(text, encoding="utf-8")

    def run_guard(self, *args: str, **env: str) -> subprocess.CompletedProcess:
        environment = {k: v for k, v in os.environ.items() if not k.startswith("PARITY_")}
        environment["PATH"] = f"{self.bin}:{environment['PATH']}"
        environment["PARITY_PROC_ROOT"] = str(self.proc)
        environment["PARITY_MAX_INFLIGHT_FDS"] = "1000000000"
        environment.update(env)
        return subprocess.run(
            [sys.executable, str(SCRIPT), *args], capture_output=True, text=True, env=environment, check=False
        )

    def test_a_healthy_desktop_passes_every_check(self) -> None:
        result = self.run_guard("check")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("in-flight fds:", result.stdout)
        self.assertIn("stuck readers: none", result.stdout)
        self.assertIn("input sharing: no input-sharing tool", result.stdout)

    def test_a_stuck_reader_refuses_and_names_it(self) -> None:
        self.set_ss(ss_text(*StuckReaderTests.HYPRLAND_TO_1PASSWORD))
        result = self.run_guard("check")
        self.assertEqual(result.returncode, 1)
        self.assertIn("desktop guard FAILED", result.stderr)
        self.assertIn("1password", result.stderr)

    def test_the_allowlist_knob_excuses_an_x11_queue(self) -> None:
        self.set_ss(ss_text(*StuckReaderTests.XWAYLAND_TO_1PASSWORD))
        result = self.run_guard("check", PARITY_STUCK_READER_ALLOW="1password, other")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("warning: allowed (1password)", result.stderr)

    def test_the_allowlist_knob_never_excuses_a_wayland_queue(self) -> None:
        self.set_ss(ss_text(*StuckReaderTests.HYPRLAND_TO_1PASSWORD, *StuckReaderTests.XWAYLAND_TO_1PASSWORD))
        result = self.run_guard("check", PARITY_STUCK_READER_ALLOW="1password")
        self.assertEqual(result.returncode, 1)
        self.assertIn("does not cover Wayland queues", result.stderr)
        self.assertIn("warning: allowed (1password): Xwayland", result.stderr)

    def test_the_queue_threshold_knob_applies(self) -> None:
        self.set_ss(ss_text(row(recv=2_000, local_inode=5, procs=(("a", 1),))))
        self.assertEqual(self.run_guard("stuck-readers").returncode, 0)
        self.assertEqual(self.run_guard("stuck-readers", PARITY_MAX_STUCK_QUEUE_BYTES="1000").returncode, 1)

    def test_the_inflight_knob_refuses_at_or_above_the_threshold(self) -> None:
        left, right = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        carried = os.open(os.devnull, os.O_RDONLY)
        try:
            left.sendmsg([b"x"], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [carried]))])
            result = self.run_guard("fd-headroom", PARITY_MAX_INFLIGHT_FDS="1")
        finally:
            left.close()
            right.close()
            os.close(carried)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("file descriptors are in flight", result.stderr)

    def test_a_missing_ss_refuses_rather_than_assuming_health(self) -> None:
        (self.bin / "ss").unlink()
        result = self.run_guard("stuck-readers", PATH=str(self.bin))
        self.assertEqual(result.returncode, 1)
        self.assertIn("cannot run `ss -xpn`", result.stderr)

    def test_a_zero_on_the_command_line_is_a_usage_error_like_the_environment(self) -> None:
        for args, name in (
            (("fd-headroom", "--max", "0"), "--max"),
            (("stuck-readers", "--max-queue", "0"), "--max-queue"),
            (("fd-headroom", "--max", "000"), "--max"),
        ):
            with self.subTest(args=args):
                result = self.run_guard(*args)
                self.assertEqual(result.returncode, 2, result.stdout)
                self.assertIn(f"{name} must be a positive integer, not", result.stderr)
        env = self.run_guard("fd-headroom", PARITY_MAX_INFLIGHT_FDS="0")
        self.assertEqual(env.returncode, 2)
        self.assertIn("PARITY_MAX_INFLIGHT_FDS must be a positive integer", env.stderr)

    def test_a_positive_count_on_the_command_line_is_accepted(self) -> None:
        self.assertEqual(self.run_guard("stuck-readers", "--max-queue", "1").returncode, 0)

    def test_bad_knobs_and_arguments_are_usage_errors(self) -> None:
        self.assertEqual(self.run_guard("check", PARITY_MAX_STUCK_QUEUE_BYTES="lots").returncode, 2)
        self.assertEqual(self.run_guard("nonsense").returncode, 2)
        self.assertEqual(self.run_guard().returncode, 2)

    def test_an_input_sharing_tool_refuses_with_the_unit_commands(self) -> None:
        directory = self.proc / "321"
        directory.mkdir()
        os.symlink("/nix/store/x/bin/.lan-mouse-wrapped", directory / "exe")
        (directory / "cgroup").write_text("0::/user.slice/user@1000.service/app.slice/lan-mouse.service\n", encoding="utf-8")
        result = self.run_guard("check")
        self.assertEqual(result.returncode, 1)
        self.assertIn("lan-mouse (pid 321)", result.stderr)
        self.assertIn("systemctl --user stop lan-mouse.service", result.stderr)
        self.assertIn("systemctl --user start lan-mouse.service", result.stderr)

    def test_the_override_turns_the_refusal_into_a_warning(self) -> None:
        directory = self.proc / "321"
        directory.mkdir()
        os.symlink("/nix/store/x/bin/lan-mouse", directory / "exe")
        result = self.run_guard("check", PARITY_ALLOW_INPUT_SHARING="1")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("warning: allowed by PARITY_ALLOW_INPUT_SHARING=1: lan-mouse (pid 321)", result.stderr)

    def test_only_the_exact_override_value_counts(self) -> None:
        directory = self.proc / "321"
        directory.mkdir()
        os.symlink("/nix/store/x/bin/barrierc", directory / "exe")
        self.assertEqual(self.run_guard("input-sharing", PARITY_ALLOW_INPUT_SHARING="yes").returncode, 1)
        self.assertEqual(self.run_guard("input-sharing", PARITY_ALLOW_INPUT_SHARING="1").returncode, 0)

    def test_an_eis_connection_refuses_even_for_an_unknown_tool_name(self) -> None:
        self.set_ss(
            ss_text(
                row(local="/run/user/1000/eis-831", local_inode=100, peer_inode=200, procs=((".Hyprland-wrapp", 5850),)),
                row(local="*", local_inode=200, peer_inode=100, procs=(("custom-capture", 4000),)),
            )
        )
        result = self.run_guard("input-sharing")
        self.assertEqual(result.returncode, 1)
        self.assertIn("custom-capture (pid 4000)", result.stderr)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class WindowGuardIntegrationTests(unittest.TestCase):
    """The guard wired into run-matrix.sh: before the first window, before a later
    one, and in preflight and session-guard, attended or not."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.session = FakeSession(self.root / "session")
        self.work = self.root / "work"
        self.work.mkdir()
        self.launches = self.root / "launches"
        self.ss_file = self.root / "ss.txt"
        self.ss_file.write_text(ss_text(), encoding="utf-8")
        write_executable(self.session.bin / "ss", f"#!{BASH}\ncat '{self.ss_file}'\n")

    def env(self) -> dict[str, str]:
        return self.session.env()

    def series(self, attendance: str, stuck_from_start: bool, stuck_after_first_window: bool) -> subprocess.CompletedProcess:
        stuck = ss_text(*StuckReaderTests.HYPRLAND_TO_1PASSWORD)
        if stuck_from_start:
            self.ss_file.write_text(stuck, encoding="utf-8")
        flip = f"cat > '{self.ss_file}' <<'EOF'\n{stuck}EOF" if stuck_after_first_window else ":"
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
        return subprocess.run(
            [BASH or "bash", "-c", textwrap.dedent(script)],
            capture_output=True,
            text=True,
            env=self.env(),
            cwd=self.work,
            timeout=60,
            check=False,
        )

    def launched(self) -> list[str]:
        return self.launches.read_text(encoding="utf-8").split() if self.launches.exists() else []

    def test_a_healthy_desktop_runs_every_window(self) -> None:
        result = self.series("attended", False, False)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.launched(), ["freminal", "wezterm", "ghostty"])

    def test_a_stuck_reader_stops_the_run_before_the_first_window_attended_or_not(self) -> None:
        for attendance in ("attended", "unattended"):
            with self.subTest(attendance=attendance):
                if self.launches.exists():
                    self.launches.unlink()
                result = self.series(attendance, True, False)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.launched(), [], "not one window may open")
                self.assertIn("1password", result.stderr)
                self.assertIn("aborting before the freminal window for workload idle-steady", result.stderr)

    def test_a_reader_that_gets_stuck_mid_series_stops_it_before_the_next_window(self) -> None:
        result = self.series("attended", False, True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.launched(), ["freminal"])
        self.assertIn("aborting before the wezterm window for workload idle-steady", result.stderr)

    def test_the_inflight_threshold_stops_the_run_too(self) -> None:
        left, right = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        carried = os.open(os.devnull, os.O_RDONLY)
        try:
            left.sendmsg([b"x"], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [carried]))])
            environment = self.env()
            environment["PARITY_MAX_INFLIGHT_FDS"] = "1"
            result = subprocess.run(
                [BASH or "bash", "-c", f"source '{RUN_MATRIX}'; window_guards freminal idle-steady"],
                capture_output=True,
                text=True,
                env=environment,
                cwd=self.work,
                check=False,
            )
        finally:
            left.close()
            right.close()
            os.close(carried)
        self.assertEqual(result.returncode, 1)
        self.assertIn("file descriptors are in flight", result.stderr)

    def test_an_input_sharing_tool_stops_the_run(self) -> None:
        directory = self.session.proc / "555"
        directory.mkdir()
        os.symlink("/nix/store/x/bin/.lan-mouse-wrapped", directory / "exe")
        result = self.series("attended", False, False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.launched(), [])
        self.assertIn("lan-mouse (pid 555)", result.stderr)

    def test_session_guard_reports_the_session_and_the_desktop_problems_together(self) -> None:
        self.session.set_locked_hint("yes")
        self.ss_file.write_text(ss_text(*StuckReaderTests.HYPRLAND_TO_1PASSWORD), encoding="utf-8")
        result = subprocess.run(
            [str(RUN_MATRIX), "session-guard"], capture_output=True, text=True, env=self.env(), timeout=60, check=False
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("is locked", result.stderr)
        self.assertIn("1password", result.stderr)

    def test_session_guard_passes_on_a_healthy_session_and_desktop(self) -> None:
        result = subprocess.run(
            [str(RUN_MATRIX), "session-guard"], capture_output=True, text=True, env=self.env(), timeout=60, check=False
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_preflight_refuses_a_stuck_desktop(self) -> None:
        tools = self.root / "tools"
        tools.mkdir()
        for name in ("wezterm", "ghostty", "freminal"):
            write_executable(tools / name, f"#!{BASH}\n:\n")
        self.ss_file.write_text(ss_text(*StuckReaderTests.HYPRLAND_TO_1PASSWORD), encoding="utf-8")
        environment = self.env()
        environment.update(WEZTERM_BIN=str(tools / "wezterm"), GHOSTTY_BIN=str(tools / "ghostty"), FREMINAL_BIN=str(tools / "freminal"))
        script = f"""
        source '{RUN_MATRIX}'
        require_command() {{ :; }}
        parity_require_system_bash() {{ :; }}
        parity_preflight_tool() {{ :; }}
        preflight
        """
        result = subprocess.run(
            [BASH or "bash", "-c", textwrap.dedent(script)],
            capture_output=True, text=True, env=environment, cwd=self.work, check=False,
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("1password", result.stderr)
        self.assertNotIn("Preflight passed", result.stdout)
        # And the same preflight passes once the reader recovers.
        self.ss_file.write_text(ss_text(), encoding="utf-8")
        recovered = subprocess.run(
            [BASH or "bash", "-c", textwrap.dedent(script)],
            capture_output=True, text=True, env=environment, cwd=self.work, check=False,
        )
        self.assertEqual(recovered.returncode, 0, recovered.stderr)
        self.assertIn("Preflight passed", recovered.stdout)


if __name__ == "__main__":
    unittest.main()
