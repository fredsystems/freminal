#!/usr/bin/env python3
"""Per-thread CPU reading of one running process, as btop would show it.

Used by `capture-steady.sh --live-reading` to measure the freminal the
maintainer already has open. Everything is read from /proc without privileges:

* per-thread utime+stime ticks and command names (`/proc/PID/task/*/stat`);
* the process total (`/proc/PID/stat`, which still includes threads that have
  exited);
* the all-CPU tick total (`/proc/stat`), the denominator of btop's default
  per-process percentage (a share of ALL CPUs, so one busy core of sixteen reads
  6.25%);
* voluntary and non-voluntary context switches per thread
  (`/proc/PID/task/*/status`), a wakeup proxy that needs no sudo;
* the `drm-engine-gfx` fdinfo counter of every DRM render node the process holds
  open.

The arithmetic is in pure functions over snapshot dictionaries so it can be
tested against synthetic /proc contents (see test_live_reading.py).

usage:
  live_reading.py run --pid PID --seconds N [--interval 2] [--snapshots FILE]
                      [--btop-proc-per-core yes|no|unknown]
  live_reading.py report --snapshots FILE [--btop-proc-per-core ...]
"""

from __future__ import annotations

import argparse
import json
import math
import os
import statistics
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable

# Fields of the aggregate `cpu` line of /proc/stat that count towards the
# all-CPU total: user, nice, system, idle, iowait, irq, softirq, steal. Guest
# time is already inside user and is not added again.
CPU_TOTAL_FIELDS = 8
DEFAULT_INTERVAL_SECONDS = 2.0
DRM_RENDER_PREFIX = "/dev/dri/renderD"


class ProcessGone(Exception):
    """The sampled process no longer exists."""


# ---------------------------------------------------------------------------
# Parsing
# ---------------------------------------------------------------------------


def parse_task_stat(text: str) -> tuple[str, int]:
    """Return (command name, utime + stime ticks) from a stat file's text.

    The command name sits between the first `(` and the LAST `)` because it may
    itself contain spaces and parentheses.
    """
    open_paren = text.index("(")
    close_paren = text.rindex(")")
    comm = text[open_paren + 1 : close_paren]
    fields = text[close_paren + 1 :].split()
    # fields[0] is the state (field 3); utime and stime are fields 14 and 15.
    return comm, int(fields[11]) + int(fields[12])


def parse_total_ticks(proc_stat_text: str) -> int:
    """Sum of the all-CPU tick counters on the aggregate `cpu` line."""
    for line in proc_stat_text.splitlines():
        parts = line.split()
        if parts and parts[0] == "cpu":
            return sum(int(value) for value in parts[1 : 1 + CPU_TOTAL_FIELDS])
    raise ValueError("no aggregate cpu line in /proc/stat")


def parse_ctx_switches(status_text: str) -> tuple[int, int]:
    """Return (voluntary, non-voluntary) context switches from a status file."""
    voluntary = nonvoluntary = 0
    for line in status_text.splitlines():
        key, _, value = line.partition(":")
        if key == "voluntary_ctxt_switches":
            voluntary = int(value.split()[0])
        elif key == "nonvoluntary_ctxt_switches":
            nonvoluntary = int(value.split()[0])
    return voluntary, nonvoluntary


def parse_drm_fdinfo(text: str) -> tuple[str | None, int | None]:
    """Return (drm-client-id, drm-engine-gfx nanoseconds) from an fdinfo file."""
    client: str | None = None
    gfx: int | None = None
    for line in text.splitlines():
        key, _, value = line.partition(":")
        if key == "drm-client-id":
            client = value.strip() or None
        elif key == "drm-engine-gfx":
            digits = "".join(ch for ch in value.split()[0] if ch.isdigit()) if value.split() else ""
            gfx = int(digits) if digits else None
    return client, gfx


# ---------------------------------------------------------------------------
# Collection
# ---------------------------------------------------------------------------


def _read(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8", errors="replace")
    except (FileNotFoundError, ProcessLookupError, PermissionError, OSError) as error:
        raise ProcessGone(str(path)) from error


def collect_gpu(pid: int, proc_root: Path) -> tuple[int | None, list[str]]:
    """Total `drm-engine-gfx` ns over distinct DRM clients, and the nodes used.

    Returns (None, []) when the process holds no render node open or none
    exposes an engine counter; an unavailable metric is never reported as zero.
    """
    fd_dir = proc_root / str(pid) / "fd"
    seen: dict[str, int] = {}
    nodes: set[str] = set()
    try:
        entries = list(fd_dir.iterdir())
    except OSError:
        return None, []
    for entry in entries:
        try:
            target = os.readlink(entry)
        except OSError:
            continue
        if not target.startswith(DRM_RENDER_PREFIX):
            continue
        try:
            info = (proc_root / str(pid) / "fdinfo" / entry.name).read_text(
                encoding="utf-8", errors="replace"
            )
        except OSError:
            continue
        client, gfx = parse_drm_fdinfo(info)
        if client is None or gfx is None:
            continue
        nodes.add(target)
        seen.setdefault(client, gfx)
    if not seen:
        return None, []
    return sum(seen.values()), sorted(nodes)


def collect_snapshot(
    pid: int,
    proc_root: Path = Path("/proc"),
    clock: Callable[[], float] = time.monotonic,
) -> dict:
    """One reading of the process: every thread, the process and all CPUs."""
    base = proc_root / str(pid)
    t = clock()
    total_ticks = parse_total_ticks(_read(proc_root / "stat"))
    _, proc_ticks = parse_task_stat(_read(base / "stat"))
    threads: dict[str, dict] = {}
    try:
        tids = sorted(int(p.name) for p in (base / "task").iterdir() if p.name.isdigit())
    except OSError as error:
        raise ProcessGone(str(base / "task")) from error
    for tid in tids:
        task = base / "task" / str(tid)
        try:
            comm, ticks = parse_task_stat(task.joinpath("stat").read_text(encoding="utf-8", errors="replace"))
            voluntary, nonvoluntary = parse_ctx_switches(
                task.joinpath("status").read_text(encoding="utf-8", errors="replace")
            )
        except OSError:
            # The thread exited between the listing and the read; the next
            # interval reports it as exited.
            continue
        threads[str(tid)] = {
            "comm": comm,
            "ticks": ticks,
            "vol": voluntary,
            "nonvol": nonvoluntary,
        }
    gpu_ns, gpu_nodes = collect_gpu(pid, proc_root)
    return {
        "t": t,
        "total_ticks": total_ticks,
        "proc_ticks": proc_ticks,
        "threads": threads,
        "gpu_ns": gpu_ns,
        "gpu_nodes": gpu_nodes,
    }


# ---------------------------------------------------------------------------
# Arithmetic
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class ThreadInterval:
    """One thread's cost over one interval."""

    comm: str
    delta_ticks: int
    ms_per_s: float
    share_pct: float | None
    status: str  # "present" or "appeared" (created during the interval)
    voluntary: int
    nonvoluntary: int


@dataclass(frozen=True)
class Interval:
    """The process and its threads over the time between two snapshots."""

    wall_s: float
    total_delta_ticks: int
    proc_delta_ticks: int
    proc_ms_per_s: float
    proc_share_pct: float | None
    threads: dict[str, ThreadInterval]
    exited: dict[str, str]  # tid -> comm of threads gone since the previous snapshot
    unattributed_ms_per_s: float
    gpu_ms_per_s: float | None


def _share(delta_ticks: int, total_delta_ticks: int) -> float | None:
    if total_delta_ticks <= 0:
        return None
    return 100.0 * delta_ticks / total_delta_ticks


def compute_intervals(snapshots: list[dict], clk_tck: int) -> list[Interval]:
    """Turn consecutive snapshots into per-interval costs.

    A thread present in both snapshots costs the difference of its ticks. A
    thread present only in the later one was created during the interval, so all
    of its ticks belong to it ("appeared"). A thread present only in the earlier
    one has exited: its final ticks cannot be read, so they show up as
    unattributed process time (the process total still includes them).
    """
    tick_ms = 1000.0 / clk_tck
    intervals: list[Interval] = []
    for prev, cur in zip(snapshots, snapshots[1:]):
        wall = cur["t"] - prev["t"]
        if wall <= 0:
            continue
        total_delta = max(cur["total_ticks"] - prev["total_ticks"], 0)
        proc_delta = max(cur["proc_ticks"] - prev["proc_ticks"], 0)
        threads: dict[str, ThreadInterval] = {}
        attributed = 0
        for tid, now in cur["threads"].items():
            before = prev["threads"].get(tid)
            if before is None:
                delta, status = now["ticks"], "appeared"
                voluntary, nonvoluntary = now["vol"], now["nonvol"]
            else:
                delta, status = max(now["ticks"] - before["ticks"], 0), "present"
                voluntary = max(now["vol"] - before["vol"], 0)
                nonvoluntary = max(now["nonvol"] - before["nonvol"], 0)
            attributed += delta
            threads[tid] = ThreadInterval(
                comm=now["comm"],
                delta_ticks=delta,
                ms_per_s=delta * tick_ms / wall,
                share_pct=_share(delta, total_delta),
                status=status,
                voluntary=voluntary,
                nonvoluntary=nonvoluntary,
            )
        exited = {
            tid: info["comm"] for tid, info in prev["threads"].items() if tid not in cur["threads"]
        }
        gpu_ms: float | None = None
        if cur.get("gpu_ns") is not None and prev.get("gpu_ns") is not None:
            gpu_delta = cur["gpu_ns"] - prev["gpu_ns"]
            if gpu_delta >= 0:
                gpu_ms = gpu_delta / 1e6 / wall
        intervals.append(
            Interval(
                wall_s=wall,
                total_delta_ticks=total_delta,
                proc_delta_ticks=proc_delta,
                proc_ms_per_s=proc_delta * tick_ms / wall,
                proc_share_pct=_share(proc_delta, total_delta),
                threads=threads,
                exited=exited,
                unattributed_ms_per_s=max(proc_delta - attributed, 0) * tick_ms / wall,
                gpu_ms_per_s=gpu_ms,
            )
        )
    return intervals


def btop_equivalent_pct(share_pct: float | None, ncpus: int, per_core: bool | None) -> float | None:
    """The figure btop displays for the process.

    btop's default (`proc_per_core = false`) is the share of all CPUs, which is
    `share_pct` itself. With `proc_per_core = true` the same figure is scaled by
    the CPU count so that one saturated core reads 100%. An unknown setting is
    reported as the default.
    """
    if share_pct is None:
        return None
    return share_pct * ncpus if per_core else share_pct


def min_median_max(values: list[float]) -> tuple[float, float, float] | None:
    """(min, median, max) of the values, or None when there are none."""
    if not values:
        return None
    return min(values), statistics.median(values), max(values)


@dataclass
class ThreadSummary:
    """One thread's cost over the whole reading."""

    tid: str
    comm: str
    ms_per_s: float
    share_pct: float | None
    voluntary_per_s: float
    nonvoluntary_per_s: float
    first_interval: int
    last_interval: int
    notes: list[str] = field(default_factory=list)


def summarise_threads(intervals: list[Interval], clk_tck: int) -> list[ThreadSummary]:
    """Per-thread totals across all intervals, heaviest first.

    The rate divides by the whole reading's wall time, so a thread that existed
    for only part of it is not inflated.
    """
    if not intervals:
        return []
    wall_total = sum(i.wall_s for i in intervals)
    total_ticks = sum(i.total_delta_ticks for i in intervals)
    tick_sum: dict[str, int] = {}
    vol_sum: dict[str, int] = {}
    nonvol_sum: dict[str, int] = {}
    comm: dict[str, str] = {}
    first: dict[str, int] = {}
    last: dict[str, int] = {}
    appeared: dict[str, int] = {}
    exited: dict[str, int] = {}
    for index, interval in enumerate(intervals):
        for tid, info in interval.threads.items():
            tick_sum[tid] = tick_sum.get(tid, 0) + info.delta_ticks
            vol_sum[tid] = vol_sum.get(tid, 0) + info.voluntary
            nonvol_sum[tid] = nonvol_sum.get(tid, 0) + info.nonvoluntary
            comm[tid] = info.comm
            first.setdefault(tid, index)
            last[tid] = index
            if info.status == "appeared":
                appeared[tid] = index
        for tid, name in interval.exited.items():
            exited[tid] = index
            comm.setdefault(tid, name)
            first.setdefault(tid, index)
            last.setdefault(tid, index)
    summaries: list[ThreadSummary] = []
    for tid in comm:
        notes: list[str] = []
        if tid in appeared:
            notes.append(f"appeared in interval {appeared[tid] + 1}")
        if tid in exited:
            notes.append(f"exited before interval {exited[tid] + 1} ended (final ticks unattributed)")
        ticks = tick_sum.get(tid, 0)
        summaries.append(
            ThreadSummary(
                tid=tid,
                comm=comm[tid],
                ms_per_s=ticks * 1000.0 / clk_tck / wall_total,
                share_pct=_share(ticks, total_ticks),
                voluntary_per_s=vol_sum.get(tid, 0) / wall_total,
                nonvoluntary_per_s=nonvol_sum.get(tid, 0) / wall_total,
                first_interval=first[tid] + 1,
                last_interval=last[tid] + 1,
                notes=notes,
            )
        )
    summaries.sort(key=lambda s: (-s.ms_per_s, int(s.tid)))
    return summaries


# ---------------------------------------------------------------------------
# Report
# ---------------------------------------------------------------------------


def _fmt(value: float | None, digits: int = 2) -> str:
    return "n/a" if value is None else f"{value:.{digits}f}"


def _mmm(values: list[float | None], digits: int = 2) -> str:
    present = [v for v in values if v is not None]
    triple = min_median_max(present)
    if triple is None:
        return "n/a"
    lo, mid, hi = triple
    return f"min {lo:.{digits}f} / median {mid:.{digits}f} / max {hi:.{digits}f}"


def format_report(
    intervals: list[Interval],
    snapshots: list[dict],
    ncpus: int,
    clk_tck: int,
    per_core: bool | None,
    process_gone: bool = False,
) -> str:
    """The text written into the result file."""
    lines: list[str] = []
    if not intervals:
        lines.append("no complete interval was sampled")
        if process_gone:
            lines.append("the process exited during the reading")
        return "\n".join(lines) + "\n"
    wall_total = sum(i.wall_s for i in intervals)
    proc_ticks = sum(i.proc_delta_ticks for i in intervals)
    total_ticks = sum(i.total_delta_ticks for i in intervals)
    tick_ms = 1000.0 / clk_tck
    overall_share = _share(proc_ticks, total_ticks)
    scaling = {True: "per-core (x ncpus)", False: "share of all CPUs", None: "share of all CPUs (btop setting unknown)"}[
        per_core
    ]
    btop_values = [btop_equivalent_pct(i.proc_share_pct, ncpus, per_core) for i in intervals]
    lines += [
        "== process ==",
        f"intervals={len(intervals)} wall_seconds={wall_total:.2f} clk_tck={clk_tck} ncpus={ncpus}",
        f"process_ms_per_s_of_one_core: mean {proc_ticks * tick_ms / wall_total:.2f}; {_mmm([i.proc_ms_per_s for i in intervals])}",
        f"process_share_of_all_cpus_pct: mean {_fmt(overall_share, 3)}; {_mmm([i.proc_share_pct for i in intervals], 3)}",
        f"btop_equivalent_pct ({scaling}): mean {_fmt(btop_equivalent_pct(overall_share, ncpus, per_core), 3)}; {_mmm(btop_values, 3)}",
        f"unattributed_ms_per_s (time of threads that exited mid-reading): mean "
        f"{sum(i.unattributed_ms_per_s * i.wall_s for i in intervals) / wall_total:.2f}",
    ]
    gpu = [i.gpu_ms_per_s for i in intervals]
    gpu_nodes = sorted({n for s in snapshots for n in s.get("gpu_nodes", [])})
    if any(g is not None for g in gpu):
        present = [g for g in gpu if g is not None]
        lines.append(
            f"gpu_gfx_ms_per_s: mean {sum(present) / len(present):.3f}; {_mmm(gpu, 3)} nodes={','.join(gpu_nodes)}"
        )
    else:
        lines.append("gpu_gfx_ms_per_s: unavailable (no DRM render node with a drm-engine-gfx counter open)")
    voluntary = sum(t.voluntary for i in intervals for t in i.threads.values())
    nonvoluntary = sum(t.nonvoluntary for i in intervals for t in i.threads.values())
    lines.append(
        f"context_switches_per_s: voluntary {voluntary / wall_total:.1f} nonvoluntary {nonvoluntary / wall_total:.1f}"
    )
    if process_gone:
        lines.append("note: the process exited before the reading finished; later intervals are missing")
    lines += ["", "== per-interval =="]
    lines.append(
        f"{'n':>3} {'wall_s':>7} {'proc_ms/s':>10} {'share_pct':>10} {'btop_pct':>9} {'gpu_ms/s':>9} {'new':>4} {'gone':>5}"
    )
    for index, interval in enumerate(intervals, start=1):
        new = sum(1 for t in interval.threads.values() if t.status == "appeared")
        lines.append(
            f"{index:>3} {interval.wall_s:>7.2f} {interval.proc_ms_per_s:>10.2f} "
            f"{_fmt(interval.proc_share_pct, 3):>10} "
            f"{_fmt(btop_equivalent_pct(interval.proc_share_pct, ncpus, per_core), 3):>9} "
            f"{_fmt(interval.gpu_ms_per_s, 3):>9} {new:>4} {len(interval.exited):>5}"
        )
    summaries = summarise_threads(intervals, clk_tck)
    lines += [
        "",
        "== per-thread (whole reading; ms/s of one core, share of all CPUs) ==",
        f"{'tid':>8} {'comm':<16} {'ms/s':>9} {'share_pct':>10} {'vol/s':>8} {'nonvol/s':>9}  notes",
    ]
    for item in summaries:
        lines.append(
            f"{item.tid:>8} {item.comm:<16} {item.ms_per_s:>9.2f} {_fmt(item.share_pct, 3):>10} "
            f"{item.voluntary_per_s:>8.1f} {item.nonvoluntary_per_s:>9.1f}  {'; '.join(item.notes)}"
        )
    lines.append(
        f"{'':>8} {'(sum of threads)':<16} {sum(s.ms_per_s for s in summaries):>9.2f}"
    )
    return "\n".join(lines) + "\n"


# ---------------------------------------------------------------------------
# Sampling and CLI
# ---------------------------------------------------------------------------


def sample(
    pid: int,
    seconds: float,
    interval: float,
    proc_root: Path = Path("/proc"),
    clock: Callable[[], float] = time.monotonic,
    sleep: Callable[[float], None] = time.sleep,
) -> tuple[list[dict], bool]:
    """Collect ceil(seconds / interval) intervals; (snapshots, process_gone)."""
    count = max(1, math.ceil(seconds / interval))
    snapshots: list[dict] = []
    start = clock()
    try:
        snapshots.append(collect_snapshot(pid, proc_root, clock))
        for step in range(1, count + 1):
            remaining = start + step * interval - clock()
            if remaining > 0:
                sleep(remaining)
            snapshots.append(collect_snapshot(pid, proc_root, clock))
    except ProcessGone:
        return snapshots, True
    return snapshots, False


def _per_core(value: str) -> bool | None:
    return {"yes": True, "no": False}.get(value)


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("run", "report"):
        p = sub.add_parser(name)
        p.add_argument("--btop-proc-per-core", choices=("yes", "no", "unknown"), default="unknown")
        p.add_argument("--ncpus", type=int, default=os.cpu_count() or 1)
        p.add_argument("--clk-tck", type=int, default=os.sysconf("SC_CLK_TCK"))
        p.add_argument("--snapshots", type=Path)
    run = sub.choices["run"]
    run.add_argument("--pid", type=int, required=True)
    run.add_argument("--seconds", type=float, required=True)
    run.add_argument("--interval", type=float, default=DEFAULT_INTERVAL_SECONDS)
    sub.choices["report"].set_defaults(pid=None)
    args = parser.parse_args(argv)

    gone = False
    if args.command == "run":
        snapshots, gone = sample(args.pid, args.seconds, args.interval)
        if args.snapshots:
            args.snapshots.write_text(json.dumps(snapshots), encoding="utf-8")
    else:
        if not args.snapshots:
            parser.error("report needs --snapshots")
        snapshots = json.loads(args.snapshots.read_text(encoding="utf-8"))
    intervals = compute_intervals(snapshots, args.clk_tck)
    sys.stdout.write(
        format_report(intervals, snapshots, args.ncpus, args.clk_tck, _per_core(args.btop_proc_per_core), gone)
    )
    return 0 if intervals else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
