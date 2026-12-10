#!/usr/bin/env python3
"""Refuse to open measurement windows when the desktop is close to a fault the
measurement itself could tip over.

On 2026-12-08 a Freminal window died with ``Io error: Too many references:
cannot splice (os error 109)`` (ETOOMANYREFS). The kernel counts, per user, the
file descriptors currently *in flight* in unix-socket messages (SCM_RIGHTS: the
fds Wayland clients send, such as keymaps and buffers) and refuses to send one
when that count exceeds the *sender's* soft RLIMIT_NOFILE, which is 1024 for most
desktop applications. Two things push the count up: a client that stops reading
its socket (the compositor's queued messages, and the fds in them, pile up) and a
process holding hundreds of stale sockets. Every ``wtype`` invocation creates a
virtual keyboard and uploads a keymap fd, so a harness that runs hundreds of
them adds to it.

Three checks, run before every window:

* ``fd-headroom``: the user's current in-flight fd count, measured by sending one
  fd over a socketpair under a lowered soft RLIMIT_NOFILE and bisecting for the
  smallest limit the kernel accepts. The kernel refuses a send when the user's
  count is above the sender's limit (checked before the new fd is added), so that
  smallest accepted limit *is* the count (an older kernel that checks after
  adding reads one higher). Refused at or above PARITY_MAX_INFLIGHT_FDS
  (default 256).
* ``stuck-readers``: from ``ss -xpn``, unix sockets with a backlog, naming the
  process that is not reading. A display server (a Wayland server socket
  ``.../wayland-N``, Hyprland, or Xwayland / an X server under ``.X11-unix``)
  holding more than PARITY_MAX_STUCK_QUEUE_BYTES (default 65536) in a stream
  socket's Send-Q cannot deliver to its peer, which is named by resolving the peer
  inode in the same output; any socket with a Recv-Q above that threshold names
  its owner. Process names in PARITY_STUCK_READER_ALLOW (comma separated, as ``ss``
  prints them) are known benign and are warnings, not refusals, **for X11 queues
  and for queues between no display server and anything**. A Wayland queue, in
  either direction (the compositor's Send-Q to a client, or a client's unread
  Recv-Q whose peer is the compositor), always refuses: Wayland messages carry file
  descriptors that stay in flight until read, which is the very fault this guard
  exists for, while the core X11 protocol carries none.

* ``input-sharing``: a running input-sharing or seat-capture tool (lan-mouse,
  input-leap, barrier, deskflow, synergy, waynergy), found by executable basename
  in /proc, or a process connected to an EIS socket under /run/user (an input
  capture session), found from the same ``ss -xpn`` output. Such a tool receives
  every virtual keyboard and pointer the harness creates, and a stuck one
  accumulated fds until the user's own processes failed with ETOOMANYREFS. It is
  refused with the commands to stop it for the run and start it afterwards; the
  guard never stops or starts anything. PARITY_ALLOW_INPUT_SHARING=1 accepts the
  risk and turns the refusal into a warning.

``fd-headroom`` is skipped, with a warning, when the process holds CAP_SYS_RESOURCE
(bit 24 of CapEff in /proc/self/status) or CAP_SYS_ADMIN (bit 21): the kernel's
in-flight check (``too_many_unix_fds``) is capability-based and exempts a process
with either, so the bisect would read 0 and pass. Running as root is treated the
same, as a proxy for holding both.

Usage::

    python3 desktop_guard.py check
    python3 desktop_guard.py fd-headroom [--max N]
    python3 desktop_guard.py stuck-readers [--max-queue N] [--allow NAME,NAME]
    python3 desktop_guard.py input-sharing

PARITY_PROC_ROOT replaces /proc, for tests.

Exit status 0 when healthy, 1 when a check refuses, 2 for a usage error.
"""

from __future__ import annotations

import array
import errno
import os
import re
import resource
import socket
import subprocess
import sys
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

DEFAULT_MAX_INFLIGHT_FDS = 256
DEFAULT_MAX_STUCK_QUEUE_BYTES = 65_536
# The soft RLIMIT_NOFILE desktop applications run with, which is what the kernel
# compares the user's in-flight count against when one of them sends an fd.
DESKTOP_APP_NOFILE_LIMIT = 1024
# Executable basenames of input-sharing and seat-capture tools, with any leading
# dot and trailing `-wrapped` (nix wrappers) removed.
INPUT_SHARING_TOOLS = frozenset(
    {
        "lan-mouse",
        "input-leap", "input-leaps", "input-leapc",
        "barrier", "barriers", "barrierc",
        "deskflow", "deskflow-server", "deskflow-client", "deskflow-core",
        "synergy", "synergys", "synergyc", "synergy-core",
        "waynergy",
    }
)
EIS_SOCKET = re.compile(r"/eis-\d+$")

PROCESS = re.compile(r'\("(?P<name>[^"]*)",pid=(?P<pid>\d+),fd=(?P<fd>\d+)\)')
USERS = re.compile(r"\s+users:\(.*\)\s*$")


# ---------------------------------------------------------------------------
# In-flight fds
# ---------------------------------------------------------------------------


def bisect_inflight(send: Callable[[int], bool], hard_limit: int) -> int | None:
    """The smallest soft limit for which ``send`` succeeds, i.e. the in-flight count.

    ``send(limit)`` reports whether the kernel accepted an fd sent under that soft
    limit. Returns None when even the hard limit is refused (the count is above it).
    """
    if not send(hard_limit):
        return None
    low, high = 0, hard_limit
    while low < high:
        middle = (low + high) // 2
        if send(middle):
            high = middle
        else:
            low = middle + 1
    return low


def make_sender() -> tuple[Callable[[int], bool], int, Callable[[], None]]:
    """A real ``send(limit)`` over a socketpair, the hard limit and a cleanup."""
    original_soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    if hard == resource.RLIM_INFINITY:
        hard = 1 << 20
    left, right = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
    carried = os.open(os.devnull, os.O_RDONLY)

    def drain() -> None:
        try:
            _, ancillary, _, _ = right.recvmsg(1, socket.CMSG_SPACE(array.array("i", [0]).itemsize))
        except OSError:
            return
        for level, kind, data in ancillary:
            if level == socket.SOL_SOCKET and kind == socket.SCM_RIGHTS:
                for fd in array.array("i", data[: len(data) - len(data) % 4]):
                    os.close(fd)

    def send(limit: int) -> bool:
        resource.setrlimit(resource.RLIMIT_NOFILE, (min(limit, hard), hard))
        try:
            left.sendmsg([b"x"], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [carried]))])
        except OSError as error:
            if error.errno == errno.ETOOMANYREFS:
                return False
            raise
        finally:
            # Receiving needs a free fd slot, so the limit goes back first.
            resource.setrlimit(resource.RLIMIT_NOFILE, (original_soft, hard))
        drain()
        return True

    def cleanup() -> None:
        resource.setrlimit(resource.RLIMIT_NOFILE, (original_soft, hard))
        for sock in (left, right):
            sock.close()
        os.close(carried)

    return send, hard, cleanup


def measure_inflight() -> int | None:
    send, hard, cleanup = make_sender()
    try:
        return bisect_inflight(send, hard)
    finally:
        cleanup()


def fd_headroom_problems(count: int | None, maximum: int, hard: int | None = None) -> list[str]:
    """Problems for a measured in-flight count (None = above the hard limit)."""
    if count is not None and count < maximum:
        return []
    shown = f"more than {hard}" if count is None else str(count)
    return [
        f"{shown} file descriptors are in flight over unix sockets for this user (refusing at "
        f"{maximum}, PARITY_MAX_INFLIGHT_FDS). Desktop applications run with a soft RLIMIT_NOFILE of "
        f"{DESKTOP_APP_NOFILE_LIMIT} and the kernel refuses to pass another fd (ETOOMANYREFS, "
        "'Too many references: cannot splice') once the count passes it. Find the holder with "
        "`ss -xpn`: a socket with a large Recv-Q or Send-Q is a client that stopped reading, and one "
        "process with hundreds of sockets (for example stale ones under /run/user/<uid>/) is a leak. "
        "Restart that process, then run again."
    ]


# ---------------------------------------------------------------------------
# Stuck readers
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class SocketRow:
    netid: str
    state: str
    recv_q: int
    send_q: int
    local_addr: str
    local_inode: str
    peer_inode: str
    procs: tuple[tuple[str, int], ...]  # (name as ss prints it, pid)

    @property
    def owners(self) -> tuple[str, ...]:
        return tuple(name for name, _ in self.procs)


def parse_ss(text: str) -> list[SocketRow]:
    """Rows of ``ss -xpn`` output; the header and anything unparseable are skipped."""
    rows: list[SocketRow] = []
    for line in text.splitlines():
        procs = tuple((match.group("name"), int(match.group("pid"))) for match in PROCESS.finditer(line))
        tokens = USERS.sub("", line).split()
        # netid state recv-q send-q <local addr> <local inode> <peer addr> <peer inode>
        if len(tokens) < 8 or not tokens[0].startswith("u_") or not (tokens[2].isdigit() and tokens[3].isdigit()):
            continue
        rows.append(
            SocketRow(
                netid=tokens[0],
                state=tokens[1],
                recv_q=int(tokens[2]),
                send_q=int(tokens[3]),
                local_addr=" ".join(tokens[4:-3]),
                local_inode=tokens[-3],
                peer_inode=tokens[-1],
                procs=procs,
            )
        )
    return rows


@dataclass
class StuckReports:
    problems: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)


WAYLAND_SOCKET = re.compile(r"/wayland-\d+$")
X11_SOCKET = re.compile(r"\.X11-unix/")
X_SERVER_PREFIXES = ("xwayland", "xorg")


def _owner_name(name: str) -> str:
    """Lowercased with any leading dot removed; names are matched as prefixes
    because `ss` prints the 15-character command name (`.Hyprland-wrapp`)."""
    return name.lstrip(".").lower()


def _server_kind(row: SocketRow) -> str | None:
    """`wayland` or `x11` when ROW is the display server's end of a connection.

    Accepted connections show the listener's path as their local address, so a
    Wayland server socket is `.../wayland-N` (whoever owns it, which covers a
    nested compositor) and an X server's is under `.X11-unix/` (an abstract
    `@/tmp/.X11-unix/X0` too). Failing an address, the owner's name decides.
    """
    if WAYLAND_SOCKET.search(row.local_addr):
        return "wayland"
    if X11_SOCKET.search(row.local_addr):
        return "x11"
    for name in map(_owner_name, row.owners):
        if name.startswith("hyprland"):
            return "wayland"
        if name.startswith(X_SERVER_PREFIXES) or name == "x":
            return "x11"
    return None


WAYLAND_NOT_COVERED = (
    "PARITY_STUCK_READER_ALLOW does not cover Wayland queues: Wayland messages carry file descriptors "
    "(keymaps, buffers) that stay in flight, counting against the user's limit, until the client reads them"
)
X11_ALLOWANCE = (
    "an X11 queue: PARITY_STUCK_READER_ALLOW=<name> accepts it, because the core X11 protocol carries no file descriptors"
)


def no_visible_owner_note(max_queue: int) -> str:
    """Why an allowance cannot apply to a queue whose owner `ss` does not show.

    The allowance matches process names, and `ss -p` shows none for a socket owned
    by another user's process (a system daemon, for example), so the refusal can
    only be lifted by raising the threshold.
    """
    return (
        "No process name is visible for this socket (`ss -p` cannot resolve it), so "
        "PARITY_STUCK_READER_ALLOW cannot apply to it; the only way past this refusal is raising "
        f"PARITY_MAX_STUCK_QUEUE_BYTES above its queue (now {max_queue})"
    )


def find_stuck_readers(rows: list[SocketRow], max_queue: int, allow: frozenset[str]) -> StuckReports:
    """Sockets whose reader has stopped reading, split into refusals and warnings.

    The allowance covers X11 queues only. A queue between a Wayland server and a
    client, in either direction, always refuses: Wayland carries file descriptors,
    and a client that stops reading holds them in flight until the user's own
    processes fail with ETOOMANYREFS. Other unread queues (neither end a display
    server) honour the allowance by the owner's name.
    """
    allowed = {name.casefold() for name in allow}
    row_of: dict[str, SocketRow] = {row.local_inode: row for row in rows}
    reports = StuckReports()
    explained: set[str] = set()  # local inodes already reported from the compositor side

    def names(row_owners: tuple[str, ...]) -> tuple[str, ...]:
        return tuple(dict.fromkeys(row_owners))

    def record(who: tuple[str, ...], kind: str | None, message: str) -> None:
        if kind == "wayland":
            text = f"{message}. {WAYLAND_NOT_COVERED}"
        elif who and all(name.casefold() in allowed for name in who):
            reports.warnings.append(f"allowed ({', '.join(who)}): {message}")
            return
        elif kind == "x11" and who:
            # With no visible owner there is no name for the allowance to match.
            text = f"{message} ({X11_ALLOWANCE})"
        else:
            text = message
        if not who:
            text += f". {no_visible_owner_note(max_queue)}"
        reports.problems.append(text)

    for row in rows:
        kind = _server_kind(row)
        if row.state == "LISTEN" or row.netid != "u_str" or kind is None or row.send_q <= max_queue:
            continue
        peer_row = row_of.get(row.peer_inode)
        peer = names(peer_row.owners) if peer_row else ()
        peer_text = ", ".join(peer) if peer else f"an unidentified process (socket inode {row.peer_inode})"
        explained.add(row.peer_inode)
        label = "Wayland" if kind == "wayland" else "X11"
        record(
            peer,
            kind,
            f"{', '.join(names(row.owners)) or 'the ' + label + ' server'} has {row.send_q} bytes queued for "
            f"{peer_text}, which is not reading its {label} socket (limit {max_queue}, PARITY_MAX_STUCK_QUEUE_BYTES)",
        )
    for row in rows:
        if row.state == "LISTEN" or row.recv_q <= max_queue or row.local_inode in explained:
            continue
        peer_row = row_of.get(row.peer_inode)
        kind = _server_kind(row) or (_server_kind(peer_row) if peer_row else None)
        owner_text = ", ".join(names(row.owners)) or f"an unidentified process (socket inode {row.local_inode})"
        label = {"wayland": "a Wayland ", "x11": "an X11 "}.get(kind or "", "a ")
        record(
            names(row.owners),
            kind,
            f"{owner_text} has {row.recv_q} unread bytes on {label}socket (limit {max_queue}, "
            "PARITY_MAX_STUCK_QUEUE_BYTES) and is not reading it",
        )
    return reports


def run_ss() -> str:
    return subprocess.run(["ss", "-xpn"], capture_output=True, text=True, check=True).stdout


# ---------------------------------------------------------------------------
# Input sharing
# ---------------------------------------------------------------------------


@dataclass
class InputSharer:
    """A process that receives the harness's virtual input devices."""

    name: str
    pid: int
    reasons: list[str] = field(default_factory=list)
    unit: str | None = None


def exe_tool_name(exe: str) -> str:
    """An executable path's basename as the tool list spells it."""
    base = exe.rsplit("/", 1)[-1].removesuffix(" (deleted)")
    return base.lstrip(".").removesuffix("-wrapped")


def systemd_user_unit(cgroup_text: str) -> str | None:
    """The systemd user service a process runs in, from its /proc/PID/cgroup.

    The innermost ``*.service`` component of the cgroup path, other than the user
    manager itself (``user@UID.service``); None for a process started from a
    terminal or an app scope.
    """
    for line in cgroup_text.splitlines():
        path = line.split(":", 2)[-1]
        for component in reversed(path.split("/")):
            if component.endswith(".service") and not component.startswith("user@"):
                return component
    return None


def find_input_sharing(proc_root: Path, uid: int, rows: list[SocketRow] | None = None) -> list[InputSharer]:
    """Input-sharing tools the user is running, and processes connected to an EIS socket."""
    found: dict[int, InputSharer] = {}
    try:
        entries = sorted(proc_root.iterdir(), key=lambda p: p.name)
    except OSError:
        entries = []
    for entry in entries:
        if not entry.name.isdigit():
            continue
        try:
            if entry.stat().st_uid != uid:
                continue
            exe = os.readlink(entry / "exe")
        except OSError:
            continue
        name = exe_tool_name(exe)
        if name in INPUT_SHARING_TOOLS:
            found[int(entry.name)] = InputSharer(name, int(entry.name), ["it is running"])
    owners_of = {row.local_inode: row.procs for row in rows or [] if row.procs}
    for row in rows or []:
        if row.state == "LISTEN" or not EIS_SOCKET.search(row.local_addr):
            continue
        clients = owners_of.get(row.peer_inode, ())
        for name, pid in clients or [(f"an unidentified process (socket inode {row.peer_inode})", 0)]:
            sharer = found.setdefault(pid, InputSharer(name, pid))
            sharer.reasons.append(f"it holds a connection to the EIS socket {row.local_addr.split()[0]} (an input capture session)")
    for sharer in found.values():
        if sharer.pid:
            try:
                sharer.unit = systemd_user_unit((proc_root / str(sharer.pid) / "cgroup").read_text(encoding="utf-8"))
            except OSError:
                sharer.unit = None
    return sorted(found.values(), key=lambda s: (s.name, s.pid))


def input_sharing_message(sharer: InputSharer) -> str:
    who = f"{sharer.name} (pid {sharer.pid})" if sharer.pid else sharer.name
    stop = (
        f"stop it for the run with `systemctl --user stop {sharer.unit}` and start it again afterwards with "
        f"`systemctl --user start {sharer.unit}`"
        if sharer.unit
        else f"it is not a systemd user unit: stop pid {sharer.pid} and restart it afterwards"
        if sharer.pid
        else "stop whatever holds that connection and restart it afterwards"
    )
    return (
        f"{who}: {'; '.join(sharer.reasons)}. Input-sharing tools receive every virtual keyboard and pointer "
        f"the harness creates, and a stuck one has accumulated file descriptors until the desktop's own "
        f"processes failed with ETOOMANYREFS. {stop[0].upper() + stop[1:]}. "
        "(PARITY_ALLOW_INPUT_SHARING=1 accepts the risk to your desktop processes.)"
    )


def check_input_sharing() -> list[str]:
    proc_root = Path(os.environ.get("PARITY_PROC_ROOT", "/proc"))
    try:
        rows = parse_ss(run_ss())
    except (OSError, subprocess.CalledProcessError):
        rows = []  # the stuck-readers check reports a missing `ss`
    sharers = find_input_sharing(proc_root, os.getuid(), rows)
    allowed = os.environ.get("PARITY_ALLOW_INPUT_SHARING") == "1"
    problems: list[str] = []
    for sharer in sharers:
        message = input_sharing_message(sharer)
        if allowed:
            print(f"warning: allowed by PARITY_ALLOW_INPUT_SHARING=1: {message}", file=sys.stderr)
        else:
            problems.append(message)
    if not sharers:
        print("input sharing: no input-sharing tool or EIS connection")
    return problems


# ---------------------------------------------------------------------------
# Command line
# ---------------------------------------------------------------------------


def _int_env(name: str, default: int) -> int:
    value = os.environ.get(name, "")
    if not value:
        return default
    if not value.isdigit() or int(value) < 1:
        raise ValueError(f"{name} must be a positive integer, not {value!r}")
    return int(value)


def _positive(option: str, value: str) -> int:
    """A command-line count, held to the same minimum of 1 as the environment variables."""
    if int(value) < 1:
        raise ValueError(f"{option} must be a positive integer, not {value!r}")
    return int(value)


def _allow_env() -> frozenset[str]:
    return frozenset(name.strip() for name in os.environ.get("PARITY_STUCK_READER_ALLOW", "").split(",") if name.strip())


def _report(reports: StuckReports) -> list[str]:
    for warning in reports.warnings:
        print(f"warning: {warning}", file=sys.stderr)
    return reports.problems


# Bits of the effective capability set that exempt a process from the kernel's
# in-flight descriptor check: `too_many_unix_fds` returns early for
# `capable(CAP_SYS_RESOURCE) || capable(CAP_SYS_ADMIN)`.
CAP_SYS_RESOURCE_BIT = 24
CAP_SYS_ADMIN_BIT = 21


def effective_capabilities(status_text: str) -> int | None:
    """The CapEff mask from the text of /proc/PID/status; None when it has none."""
    for line in status_text.splitlines():
        if line.startswith("CapEff:"):
            try:
                return int(line.split(":", 1)[1].strip(), 16)
            except ValueError:
                return None
    return None


def fd_limit_exemption(euid: int, status_text: str) -> str | None:
    """Why the kernel would not enforce the in-flight limit on this process, if so.

    The kernel exempts a process by capability (CAP_SYS_RESOURCE or CAP_SYS_ADMIN),
    not by uid; root is checked first as a proxy for holding both. An exempt process
    makes the bisect read 0 and pass whatever the real count is.
    """
    if euid == 0:
        return "running as root"
    capabilities = effective_capabilities(status_text)
    if capabilities is not None:
        if capabilities >> CAP_SYS_RESOURCE_BIT & 1:
            return "running with CAP_SYS_RESOURCE"
        if capabilities >> CAP_SYS_ADMIN_BIT & 1:
            return "running with CAP_SYS_ADMIN"
    return None


def read_proc_status() -> str:
    try:
        return Path("/proc/self/status").read_text(encoding="utf-8")
    except OSError:
        return ""


def check_fd_headroom(maximum: int) -> list[str]:
    exemption = fd_limit_exemption(os.geteuid(), read_proc_status())
    if exemption is not None:
        print(
            f"warning: {exemption}, which the kernel exempts from the in-flight limit (the probe would read 0 "
            "and pass whatever the real count is); fd headroom not measured",
            file=sys.stderr,
        )
        return []
    count = measure_inflight()
    hard = resource.getrlimit(resource.RLIMIT_NOFILE)[1]
    problems = fd_headroom_problems(count, maximum, hard)
    if not problems:
        print(f"in-flight fds: {count} (refusing at {maximum})")
    return problems


def check_stuck_readers(max_queue: int, allow: frozenset[str]) -> list[str]:
    try:
        text = run_ss()
    except (OSError, subprocess.CalledProcessError) as error:
        return [f"cannot run `ss -xpn` to look for stuck readers: {error}"]
    problems = _report(find_stuck_readers(parse_ss(text), max_queue, allow))
    if not problems:
        print(f"stuck readers: none above {max_queue} bytes")
    return problems


def main(argv: list[str]) -> int:
    args = argv[1:]
    if not args or args[0] not in ("check", "fd-headroom", "stuck-readers", "input-sharing"):
        print(__doc__.split("Usage::")[1].split("Exit status")[0].strip(), file=sys.stderr)
        return 2
    command, rest = args[0], args[1:]
    try:
        maximum = _int_env("PARITY_MAX_INFLIGHT_FDS", DEFAULT_MAX_INFLIGHT_FDS)
        max_queue = _int_env("PARITY_MAX_STUCK_QUEUE_BYTES", DEFAULT_MAX_STUCK_QUEUE_BYTES)
        allow = _allow_env()
        iterator = iter(rest)
        for option in iterator:
            value = next(iterator, None)
            if option == "--max" and command == "fd-headroom" and value and value.isdigit():
                maximum = _positive(option, value)
            elif option == "--max-queue" and command == "stuck-readers" and value and value.isdigit():
                max_queue = _positive(option, value)
            elif option == "--allow" and command == "stuck-readers" and value is not None:
                allow = frozenset(name.strip() for name in value.split(",") if name.strip())
            else:
                print(f"unknown or incomplete option: {option}", file=sys.stderr)
                return 2
    except ValueError as error:
        print(error, file=sys.stderr)
        return 2
    problems: list[str] = []
    if command in ("check", "fd-headroom"):
        problems += check_fd_headroom(maximum)
    if command in ("check", "stuck-readers"):
        problems += check_stuck_readers(max_queue, allow)
    if command in ("check", "input-sharing"):
        problems += check_input_sharing()
    if problems:
        print("desktop guard FAILED:", file=sys.stderr)
        for problem in problems:
            print(f"  - {problem}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
