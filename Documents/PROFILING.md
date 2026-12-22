# PROFILING.md — measuring freminal's CPU cost

**Status:** Authoritative reference. Update this file whenever the profiling
harness, build profile, or tooling changes.

## Why this file exists

The workspace `Cargo.toml`'s `[profile.profiling]` comment used to say "See
CONTRIBUTING / the profiling notes for the btop idle-CPU investigation
(issue #405)". Neither existed — there is no `CONTRIBUTING.md` in this repo and
there were no profiling notes anywhere. This document is that reference
(Task 121 subtask 121.23), and the `Cargo.toml` comment now points here.

It exists as the **fallback for when a performance finding is disputed**. Per
`DECOUPLING_FRAMEWORK.md` §8 subtask 0.3, the in-app harness proved sufficient to
root-cause all three Phase 0 findings and the `perf` cross-validation was never
needed. That does not retire the methodology; it means Tier 1 below is almost
always the right starting point and Tier 2 is held in reserve.

## Which tool answers which question

| Question | Tool |
| --- | --- |
| How many frames are we drawing, and why? | Tier 1 harness |
| Where does a frame's wall-clock time go? | Tier 1 harness |
| Is the chrome cache (`ChromeMode::Replay`) actually engaging? | N/A — cache removed in Task 124.5 |
| Which suppression veto is firing, and how often? | Tier 1 harness |
| Which *function* is hot, including inside dependencies? | Tier 2 `perf` |
| Did this change make a specific operation slower? | Tier 3 Criterion |
| Did this change alter what is *drawn*? | **Nothing — see "What this cannot measure"** |

## Tier 1 — the in-app `frame-profiling` harness

The primary tool. Feature-gated and **not** enabled by default, deliberately: a
default build must be byte-identical to one with the feature absent from the
crate graph, because `Instant` calls in the frame path would perturb the thing
being measured.

### Running it

```sh
cargo run --release --features frame-profiling
```

The `freminal` crate's `frame-profiling` feature forwards to
`freminal-windowing/frame-profiling`, so one flag turns on both crates'
instrumentation.

Output goes to `tracing` at **`debug` level** under two explicit targets, which
are below the default `info` threshold. To see the harness output and nothing
else:

```sh
RUST_LOG=none,freminal::frame_profiling=debug,freminal_windowing::frame_profiling=debug \
  cargo run --release --features frame-profiling
```

Note that `RUST_LOG` directives match the string passed to `tracing`'s
`target:`, not the source module path — the two targets above are set
explicitly and are not module paths.

Log lines also reach the rolling file appender (`$XDG_STATE_HOME/freminal/` on
Linux, `~/Library/Logs/Freminal/` on macOS, `%LOCALAPPDATA%\Freminal\logs\` on
Windows), whose level is set by `[logging] level` in `config.toml` and defaults
to `"info"` — so raise it to `"debug"` if you want the harness output captured
to disk rather than read from stdout.

### What you get

Two independent summary lines per window, each flushed **every 120 drawn
frames** (`FrameStats::FLUSH_EVERY` / `FrameProfile::FLUSH_EVERY`, kept equal so
the two are easy to correlate by eye). This is a frame count, not a wall-clock
timer.

The phase nesting is `run_frame` wraps `run_ui` wraps `App::update` wraps
`central_body` wraps per-pane `show()`.

**`freminal_windowing::frame_profiling`** — the windowing-owned split:

| Field | Meaning |
| --- | --- |
| `phase_total_*` | whole `run_frame` |
| `run_ui_*` | egui's `run_ui`, which contains `App::update` |
| `tessellate_*`, `paint_*`, `swap_*` | tessellation, GL paint, buffer swap |
| `present_frame_damage_none`, `present_partial_*`, `buffer_age_histogram` | present-path attribution (Task 124.17/124.2): why a frame skipped the clear, or took or was denied a partial present |
| `repaint_cause_top8` | egui's own `RepaintCause` list, most frequent first |
| `pointer_frames_scheduled` / `pointer_frames_suppressed` | pointer-motion suppression rate |

The chrome-cache counters (`chrome_mode_full` / `chrome_mode_replay`,
`chrome_replay_duty_cycle_pct`, `gate_blocked_*` and `settle_*`) were removed
together with the chrome cache in Task 124.5 (commit `ed81dcc9`); they no
longer appear in the flush output. Older plan text that cites them is
historical.

**`freminal::frame_profiling`** — the app-owned split:

| Field | Meaning |
| --- | --- |
| `phase_app_update_*` | all of `App::update` |
| `phase_panes_*` | summed per-pane `show()` |
| `phase_orchestration_*` | `central_body` minus `phase_panes` |
| `frame_damage_full` / `frame_damage_partial` | final, post-composition damage |
| `frame_damage_none_precomposition` / `frame_damage_none` | frames whose damage was `FrameDamage::None` before / after chrome composition (Task 124.2; replaces `zero_change_presented`) |
| `chrome_signals_fired` | which chrome-damage signals fired (eighteen, including `popup_presence_changed`, `bell_flash_cleared` and `recording_dot_changed` from Task 155) |
| `pointer_repaint_conditions_fired` | **which condition FORCED a repaint** (Task 124.3b, eleven counters: `first_motion`, `focus_change_pending`, `chrome_interactive`, `overlay_open`, `pointer_pane_unresolved`, `unknown_geometry`, `url_forced`, `gutter_forced`, `hover_target_forced` (the hover target or cursor icon under the pointer changed: gutter strip, fold placeholder, OSC 22 shape; Task 155), `scrollbar_forced`, `selection_forced` — each counted only when it actually forced, not merely when the underlying observation was true) |

That last row is usually the one you want when asking "why isn't pointer
suppression engaging?"

### Reading it correctly

- **Difference successive flushes.** The fields are cumulative, so the first
  flush includes warm-up. `DECOUPLING_FRAMEWORK.md` §2's numbers are a
  steady-state 120-frame interval differenced between flushes.
- **Use a release build.** A `dev` build's frame costs are not meaningful.
- **The two frame counters drift.** `frame_counter` increments once per
  `run_frame`; `frames_drawn` skips three `App::update` early-return paths
  (settings window, dead-window cleanup, no-active-pane). Once any of those
  fires for a window, the two permanently diverge for that `window_id`. Do not
  assume they are comparable across a long session.
- The feature is **instrumentation only** — every gated block reads
  already-computed values. Note this is *not* true of the Task 121 pointer-motion
  suppression itself, which is always compiled in and changes scheduling for
  every build; `frame-profiling` gates only its diagnostics.

## Tier 2 — `perf` and flamegraphs

Use when Tier 1 says "time is going somewhere in this phase" but not which
function — in particular when the cost is inside a dependency freminal cannot
instrument (the `unicode-properties` cost inside `rustybuzz` found by issue #459
is the canonical example).

### Build

```sh
cargo build --profile profiling
```

Binary lands at `target/profiling/freminal`. The profile inherits `release` and
sets `debug = "full"` and `strip = "none"` so DWARF unwinding produces
symbol-rich, inline-aware stacks. There is no explicit `[profile.release]` in
this workspace, so `lto` and `codegen-units` are Cargo's implicit release
defaults (`lto = false`, `codegen-units = 16`) — inlining is therefore not as
aggressive as a fully-optimised release, which is deliberate for readability.

### Record, then report

**These are two commands, not one.** `perf record` does **not** accept
`--no-inline`; only `perf report` and `perf script` do. (Earlier plan documents
stated a single `perf record --call-graph dwarf,65528 --no-inline` invocation,
which fails.)

```sh
perf record --call-graph dwarf,65528 -- ./target/profiling/freminal
perf report --no-inline
```

Both flags are load-bearing:

- **`dwarf,65528`** sets the per-sample user stack snapshot size. The default
  (8192 bytes) is far too small for freminal's call depth, and `perf` truncates
  silently — you get a flamegraph that looks fine and is a **false negative**,
  with the hot leaf frames simply missing.
- **`--no-inline`** on the *report* step. Inline-frame resolution against a
  full-debuginfo binary this size is pathologically slow; without it `perf
  report` can appear to hang.

For a flamegraph, `cargo-flamegraph` is in the dev shell and takes the same
profile:

```sh
cargo flamegraph --profile profiling
```

Pass record options after `--`; the same `dwarf,65528` caveat applies.

### Permissions

If `perf record` reports a permission error, `kernel.perf_event_paranoid` needs
lowering for the session. This is a host configuration matter, not a repo one.

### Tooling

`perf`, `cargo-flamegraph` and `cargo-profiler` are already in the **`default`**
dev shell — no `flake.nix` change is required. They are deliberately excluded
from the `ci` shell. `perf` is Linux-only (gated on `stdenv.isLinux`); Tier 2 is
therefore a Linux-only workflow. `hotspot` is **not** present; add it to
`flake.nix` per `flake-dev-shell-discipline` if you want a GUI, rather than
installing it out of band.

## Tier 3 — Criterion benchmarks

Use for "did this specific operation regress?". The catalog mapping code areas
to bench files and benchmark IDs is the `freminal-bench-table` skill; the
before/after procedure and the 15% regression threshold are in the
`performance-benchmarks` skill. Bench targets live in `freminal-buffer`,
`freminal`, and `freminal-terminal-emulator`.

```sh
cargo bench --no-run --all    # compile only (part of `cargo xtask ci`)
cargo bench --all             # run
```

CI runs benches on a **weekly schedule and on manual dispatch only**, not on
push or PR (`.github/workflows/bench.yml`), saving a Criterion baseline named
`current`. The regression threshold there is enforced by **human review of the
Criterion output, not an automated gate**, because runner noise makes automated
gating unreliable. Do not assume a green PR means benchmarks were checked.

There is no `cargo xtask` profiling subcommand.

### Allocator-sensitive benchmarks

A benchmark that drops and rebuilds a large `Buffer` every iteration (the
`buffer_insert_chunks` group is the known case) measures glibc's heap state as
well as the code. glibc raises its dynamic mmap and trim thresholds to the size
of the largest chunk freed so far, so a change that makes a retained allocation
slightly smaller (for example a smaller `TChar`) can make every iteration trim
and re-fault the heap. The Unicode cell work saw `insert_chunks_1000_combining`
swing by +25% this way with equal instructions and page faults that doubled.

For a before/after comparison of such a group:

- Pin the trim threshold **identically on both sides**:
  `MALLOC_TRIM_THRESHOLD_=2147483648 cargo bench ...`.
- Run the group once more **unpinned** on both sides, and check that the pin
  moves only the allocator-sensitive rows. A row whose comparison shifts by more
  than 5% between pinned and unpinned runs, but is not explained by page-fault
  counts (`perf stat -e page-faults:u`), means the pin may be hiding a real
  change: investigate it before relying on the pinned numbers.
- Record the setting with the numbers.

A row that is slower in wall time with equal or fewer instructions is usually
layout or allocator state, not code. `perf stat -e instructions:u` with a fixed
iteration budget is repeatable under load where wall time is not; to scope the
counters to the timed region of a harness, use `perf stat --control`. Before
blaming the code, check what the timed closure actually contains: Criterion's
`iter_batched` drops its input inside the timed span, so a benchmark whose
routine consumes a large value by value measures that drop (use
`iter_batched_ref` to keep it out).

## Reporting discipline

**Check the rasteriser before you record a single number.** The `gl-pixel`
dev shell deliberately sets `LIBGL_ALWAYS_SOFTWARE=1` (plus
`LIBGL_DRIVERS_PATH` and `__EGL_VENDOR_LIBRARY_FILENAMES`) so the Phase 2
pixel harness runs deterministically on Mesa's llvmpipe. Those variables are
inherited by **every process launched from that shell**, freminal included,
and they move idle CPU by roughly **100x** — measured at 0.10% of a core on
the GPU against 11.3% on llvmpipe, same binary, same content. A run on
llvmpipe is not a slower version of the real thing; it is a different
program's cost profile, dominated by 32 `llvmpipe-*` rasteriser threads that
have nothing to do with the code under test.

Before measuring:

```bash
echo "${LIBGL_ALWAYS_SOFTWARE:-<unset>}"   # must print <unset>
```

If it prints `1`, you are in `gl-pixel` (or a stale shell predating the
123.C2 fix). Re-enter `nix develop` / `direnv reload`, or launch with
`env -u LIBGL_ALWAYS_SOFTWARE`.

That environment-variable check is only a quick guard, not confirmation --
it says what freminal *asked for*, not what it *got*. The actual
confirmation is the startup log line every `freminal` process emits once
its GL context is current (`freminal-windowing`'s `GlState::new`):

```text
Active OpenGL renderer: <string>
```

Inspect that exact line (`RUST_LOG` at `info` or above reaches it, and it
also lands in the rolling log file described under Tier 1 above). Reject
the run as software-rendered if `<string>` contains `llvmpipe`, `softpipe`,
or `swrast` -- Mesa's three CPU rasterisers -- and re-check the environment
above. Do not infer the rasteriser from `/proc` thread names; the log line
is the authoritative source and needs no additional tooling beyond what is
already in the dev shells.

This is not a hypothetical footgun. It shipped in the `default` shell from
`2d917ffc` until 2026-08-23, was reported as a product CPU regression, and
cost a full bisect plus a session of invalidated agent measurements before
anyone looked at the environment. Worse, it is invisible to A/B comparison:
both endpoints are equally affected, so the ~12% floor simply swamps
whatever is under test. See `DESIGN_DECISIONS.md`, "GL Call Boundary and
Measurement Harnesses (Task 123)" / "Phase 2: the pixel harness", and the
`flake.nix` comment on `glPixelEnv`.

**Always report frame rate and per-frame cost as a pair, never a single CPU
number.** Total CPU is the product of the two, so a single figure cannot
distinguish "we draw fewer frames" from "each frame is cheaper" — and work on
one axis will otherwise appear to validate or invalidate work on the other. This
matters concretely: reducing per-frame cost can mask a scheduling regression,
and vice versa.

**A CPU meter cannot measure anything bursty.** This is not hypothetical. Pointer
motion over a pane containing one hyperlink sustains 61 fps and ~1.1% of a core,
against ~0.06% for a clean pane — roughly 20×. Both read as "0.1–0.2%, spiky" on
btop, because human mouse movement lasts a few hundred milliseconds and the
meter averages over one to two seconds. The counters resolved in one run what
informal observation had read as "no difference" across several sessions. If the
workload is intermittent, use `pointer_frames_scheduled` /
`pointer_frames_suppressed` and `pointer_repaint_conditions_fired`, and derive
frame rate from the interval between two flush timestamps at 120 frames each.

**Difference the flushes before quoting a per-frame cost.** In that same run the
cumulative mean read 388 µs/frame while the differenced steady-state window was
185 µs — the cumulative figure was still carrying warm-up.

`DECOUPLING_FRAMEWORK.md` §2 and §2A are the **source of truth** for the Phase 0
measurements, the three findings, and the known gaps in the Finding 3 spike. Do
not re-derive those numbers and do not restate them more strongly than §2A does.

## Terminal parity fixtures

Task 125 compares Freminal with pinned WezTerm and Ghostty binaries under
matched configurations. The fixtures live under `assets/profiling/parity/` and
must not read normal terminal, shell, or `btop` configuration.

### Pinned builds

`assets/profiling/parity/pins.sh` (sourced by `run-matrix.sh`, never executed)
pins every external binary a measurement uses to the out path of one nixpkgs
attribute at the nixpkgs revision this repository's `flake.lock` locks
(`c555305170f8bdcc9d420912c04cdf3d6d61d08c`, x86_64-linux):

- `wezterm` 0-unstable-2026-11-20 (nixpkgs attribute `wezterm`)
- `ghostty` 1.4.0 (`ghostty`)
- `btop` 1.4.8 (`btop`)
- `htop` 3.5.3 (`htop`)
- `watch` from procps-ng 4.0.7 (`procps`)

Store paths are garbage-collected, so a pin can be absent on a host. The runner
fails before any window spawns when a binary the requested workloads need is not
executable, and names the command that realises it:

```sh
nix build github:NixOS/nixpkgs/c555305170f8bdcc9d420912c04cdf3d6d61d08c#htop
```

That builds the same derivation, so the out path matches the pin. `pins.sh`
also defines `parity_pin_table`, one `ATTR OUT_PATH` line per pin, so a script
can build each attribute at the pinned revision and assert the out path. To move
the pins, take the new revision from `flake.lock` and run
`nix eval --raw --inputs-from . nixpkgs#ATTR.outPath` for each attribute.

`WEZTERM_BIN`, `GHOSTTY_BIN`, `BTOP_BIN`, `HTOP_BIN` and `WATCH_BIN` default to
the pinned binaries and may be overridden from the environment; the effective
paths and their SHA-256 go into `environment.txt` either way. `run-matrix.sh
preflight` reports (without failing) a workload tool that has not been
realised.

The rendered fixtures were re-verified against these builds without opening a
window: the rendered `ghostty.conf` loads with
`ghostty +validate-config --config-file=<rendered>` (exit status 0, no output),
and the rendered `wezterm.lua` loads with
`wezterm --config-file <rendered> show-keys` (exit status 0, empty stderr, and
the F6-F9 bindings listed). Each loader was checked to fail on a deliberately
bad key as a negative control (`bogus-key: unknown field` for Ghostty, a
non-zero exit for WezTerm). Re-run both after moving a pin.

### Hardware portability

The runner defaults to the maintainer's discrete AMD GPU but can be driven on
other hardware:

- `PARITY_GPU_PCI` is the PCI address of the GPU whose DRM render node and
  fdinfo the GPU metric reads (default `0000:03:00.0`). The value `none` skips
  every `amdgpu_top` and DRM-fdinfo step (the overhead control, GPU discovery
  and the `gfx` counter), records `gpu_status=unavailable`, and still requires
  `PARITY_ALLOW_GPU_UNAVAILABLE=1`. With `none`, `amdgpu_top` is not required
  and `environment.txt` records its absence instead of failing.
- `PARITY_EXPECTED_RENDERER=any-hardware` accepts any Freminal renderer that is
  not a software rasteriser. The software check is unconditional.
- A Freminal executable inside the Nix store is accepted anywhere under its
  store root, not only at the exact path: the nix package's `bin/freminal` is a
  `makeWrapper` script that execs `.freminal-wrapped`, so the mapped process
  executable is a sibling file. This is the rule the peers already use. A
  `FREMINAL_BIN` outside `/nix/store` keeps the exact-match check.
- `PARITY_TERMINALS` is a space-separated subset of `freminal freminal-base
  wezterm ghostty` (default: `freminal wezterm ghostty`) that limits `screen`,
  `steady`, `series`, `latency`, `confirm`, `pointer-screen` and
  `collector-smoke` to those terminals; see "Terminal subsets" below.

The maintainer's laptop (a Ryzen AI 7 PRO 360 with a Radeon 880M iGPU, Hyprland,
a 60 Hz `eDP-1` panel) is measured with the iGPU's address and the
any-hardware renderer check:

```sh
PARITY_EXPECTED_RENDERER=any-hardware PARITY_GPU_PCI=0000:c3:00.0 \
  assets/profiling/parity/run-matrix.sh steady /tmp/parity-laptop
```

The iGPU is PCI `0000:c3:00.0` (render node `renderD128`). A machine whose GPU
metric cannot be read at all uses `PARITY_GPU_PCI=none` together with
`PARITY_ALLOW_GPU_UNAVAILABLE=1` instead; `gpu_gfx_ns` is then blank, never zero.

Frames per second measured on a 60 Hz panel are not comparable with the 144 Hz
desktop figures: the compositor paces frame callbacks to the panel, so the
frame ceiling differs. Compare CPU time and commits per second only within one
machine. On a laptop the CPU numbers also depend on state the runner does not
control, so record the CPU frequency governor, the platform profile, whether the
machine was on AC power or battery, and any frequency caps with every capture,
and compare only captures taken in the same state.

#### Terminal subsets

`PARITY_TERMINALS` selects which terminals the multi-terminal commands open, for
example `PARITY_TERMINALS=freminal` with `FREMINAL_BIN` pointing at an older build
to measure that build alone. It is validated once, before any window or prompt:
an unknown name, an empty value or a repeated name exits with status 2. The
subset keeps the canonical order (Freminal, Freminal base, WezTerm, Ghostty), and
the per-repeat rotation runs over the chosen terminals only; the announced window
count and the `terminals=` line in `environment.txt` follow the subset. A peer
the subset leaves out does not have to be installed: `preflight` and
`collector-preflight` (which read the variable too, so they reject a bad value)
do not require it, and `environment.txt` records it as `wezterm_bin=not-selected`
or `ghostty_bin=not-selected` instead of its checksum and version. With the
variable unset every command behaves exactly as before.

A set of two or more terminals, at least one of them a Freminal build, gets a
paired summary (next section); a single terminal, or the two peers alone, has
nothing to pair: the runner writes no `LABEL-summary.txt` and prints the
`LABEL-samples.csv` (and, for `steady` and `series`, `LABEL-frames.csv`) to read
instead. The `latency` summary does not need a pair and is always written.

#### A second Freminal build in the same run

`freminal-base` is a fourth terminal: a second Freminal build measured in the same
run and rotation as the first, so a build can be compared with the head by paired
repeats instead of across two runs (`summarize.py` cannot pair samples from
different runs). It is never in the default set; name it in `PARITY_TERMINALS`,
and it sits right after `freminal` in the canonical order:

```sh
FREMINAL_BASE_BIN=/path/to/older/freminal \
PARITY_TERMINALS='freminal freminal-base' \
  assets/profiling/parity/run-matrix.sh series flood /tmp/parity-flood throughput
```

- It is launched exactly like `freminal`: the same isolated environment, the same
  `RUST_LOG`, the same first-run state seed, the window class `freminal` and the
  same executable-root rule (a Nix store binary is accepted anywhere under its
  store root, anything else must match exactly). Runs are sequential and the
  window wait matches the new window's own per-run config directory, so the two
  builds' windows are never confused. Each build writes its logs to
  `freminal.stdout.log` and `freminal.stderr.log` in its own run directory
  (`raw/<workload>/repeat-N/freminal-base/`), which is where every log reader
  looks.
- `FREMINAL_BASE_BIN` is required when `freminal-base` is selected and must be an
  executable file; otherwise the run exits with status 2 before any window or
  prompt. `FREMINAL_BIN` (the head build) is still required as before.
- It renders the same `freminal.toml` fixture as `freminal`.
  `FREMINAL_BASE_CONFIG` optionally names a different template for it, for an old
  build that rejects newer keys; the template goes through the same `@TOKEN@`
  substitution and a missing file is rejected up front, with status 2.
- `environment.txt` records `freminal_base_bin` and `freminal_base_bin_sha256`,
  and `freminal_base_config=default` or the override's path with
  `freminal_base_config_sha256`. When `freminal-base` is not selected it records
  `freminal_base_bin=not-selected`.
- Every step that checks a Freminal build (the renderer check, the GPU and grid
  checks, the log parsing) treats `freminal-base` as a Freminal build. Three
  passes are about the head build specifically and never run the second build:
  `profile-smoke`, `frametimes` (and `capture-steady.sh --frame-times`), and the
  build and instrumentation checks in `capture-steady.sh`.

`summarize.py` summarises the terminals the samples contain (two or more, one of
them a Freminal build) and requires every one of them to carry the same repeat IDs
and the expected number of them. The default `freminal wezterm ghostty` set is
reported as it always was: one worst-peer row per workload. Any other set also
gets a `paired deltas` section after those rows, with one row per workload for
each pair, `first - second` paired by repeat, with the usual median, interval and
`material` flag:

- `freminal` against `freminal-base`, when both are present;
- each Freminal build present against each peer present, `freminal` first.

With both Freminal builds and both peers the worst-peer row for `freminal` is
kept too. The `--frames` medians table lists every present terminal in canonical
order and widens its terminal column for `freminal-base`.

### Shell and environment

All three terminals run
`/run/current-system/sw/bin/bash --noprofile --rcfile <fixture> -i`. The absolute
path is load-bearing: a Nix development shell places the non-interactive Bash
derivation on `PATH`, while the NixOS system path resolves the complete
`bash-interactive` build needed for correct PTY/readline behavior. The driver
uses `env -i` with an isolated `HOME` and XDG directory set, so selecting the
system binary does not source the operator's profile or inherit their shell
configuration.

Each Freminal run pre-seeds only
`$XDG_STATE_HOME/freminal/state.toml`'s `first_run_complete = true`. Without
that bit, a deliberately fresh XDG state opens the welcome modal and measures
onboarding chrome instead of the requested workload. No other application
state is reused or seeded.

The controlled terminal state is a matched PTY grid (see "Equal PTY grids"
below), CaskaydiaCove Nerd Font at 12
points, 1.05 line height, enabled ligatures, opaque background, block cursor,
no cursor trail, no background image, and no custom shader. Blink and steady
cursor modes are separate fixtures. Scrollback capacity has headroom above the
10,000-line scrolling corpus in every terminal: 20,000 lines in each (Ghostty
1.4.0 through `scrollback-limit-lines`, with its byte limit removed so the line
limit is the only bound; its older `scrollback-limit` key is only accepted
through a compatibility handler that converts it to bytes).

### Equal PTY grids

Every sample is measured at the same PTY grid in all three terminals, 31 rows
by 124 columns by default, so `btop` and `htop` (which fill whatever grid they
get) compare like for like. Earlier runs let Hyprland tile each window, which
ignores the peers' 124x31 requests, and Freminal has no cells-based size option;
the first steady smoke delivered 123x29 (Freminal), 137x29 (WezTerm) and 139x31
(Ghostty), a cell-count skew of about 17% in Freminal's favour. The method that
replaces recording the difference:

1. After the window maps, its shell is ready and it has focus, and before the
   first grid read or anything is typed, the runner floats only that window
   (`setfloating` on its address) and resizes it by exact pixels
   (`resizewindowpixel exact W H` on its address), then centres it. No window
   rule, `hyprctl keyword` or other compositor setting changes, and the window
   is killed at the end of the sample like any other.
2. It reads the PTY grid with `stty -F <pty> size` after a settle delay, polling
   until two consecutive reads agree (bounded). It starts from the window's
   current pixel size and grid and adjusts width against columns and height
   against rows independently: a proportional estimate first (slightly high,
   because a window has chrome beyond its grid), then bisection once a size
   below the target and a size above it are both known. The cell count is a step
   function of the pixel size, so this converges in a handful of attempts. After
   10 attempts, or if the bracket closes without a size giving the target, the
   sample fails with every attempt listed.
3. Once the target is reached and the window centred, the grid is read again and
   must still equal the target; that final read is the one recorded in `grid`.
   After the warm-up the shell's grid is compared with the recorded one and a
   sample whose grid changed is rejected (the chrome workloads, which open tabs
   and splits on purpose, are exempt). Every sample's grid must equal the target.
4. `equal-grid.txt` in each sample directory records the mode, target, every
   attempt (pixel size and resulting grid), the final pixel size and grid, and
   which dispatcher syntax worked.

Hyprland 0.55 and later evaluate `hyprctl dispatch` arguments as Lua
(`hl.dsp.window.float`, `hl.dsp.window.resize`, `hl.dsp.window.center`, each
taking `window = "address:0x..."`), while earlier versions and hyprlang configs
take the legacy dispatcher names. The runner tries the Lua form first, falls
back to the legacy form, remembers which succeeded, and requires the reply `ok`.
Because a dispatcher that cannot find its window acts on the active one, the
runner checks that the window is the active window before every dispatch. The
runner's `hyprctl dispatch` calls were checked against Hyprland 0.57.2 by
constructing the dispatchers with `hyprctl repl` (which builds but does not run
them) and by reading the 0.57 and 0.54 dispatcher references.

Every sample records where Hyprland put its window in `hyprland-geometry.tsv`
(monitor name, monitor scale, workspace, position and pixel size, tab-separated;
the raw client and monitor lists are `hyprland-client.json` and
`hyprland-monitors.json`). Geometry is compared per terminal, because pixel sizes
legitimately differ between terminals: each terminal's samples are compared with
that terminal's own first sample in the series. What must match depends on the
mode:

- **Equalised grids (default).** The same monitor (by name), the same monitor
  scale and the same workspace, and the grid equal to the target (checked
  separately, for every sample). Position and pixel size are recorded but are
  not fatal: any width or height inside a grid's pixel bracket gives the target
  grid, and the resize loop's starting size and the centring differ between
  windows, so the same grid can legitimately sit at a different size (a laptop
  run saw 1269x676 at 326,241 and then 1270x687 at 325,236, both 31x124). When
  position or size differs from the terminal's first sample the runner prints
  one `note:` line saying so and carries on. A different monitor, scale or
  workspace rejects the sample.
- **Tiled windows (`PARITY_EQUAL_GRID=0`).** The whole record must match the
  first sample exactly, position and size included, because the tile fixes the
  window's size.

- `PARITY_EQUAL_GRID=0` turns equalisation off (default `1`). With it off the
  windows are tiled and the grids differ as before; the grid is still recorded.
- `PARITY_TARGET_ROWS` and `PARITY_TARGET_COLS` set the target (defaults 31 and
  124, the fixtures' request). `run-matrix.sh preflight` rejects malformed
  values.

CaskaydiaCove's integer-pixel metrics still differ by backend, so the pixel
sizes differ; no font or size setting is changed to force equality. Freminal is
measured as shipped: its menu bar stays (`hide_menu_bar = false` in the
fixture), so its window is taller than the peers' for the same grid. Synthetic
workloads stay within the target grid (the 100-character status line and the
one-cell spinner fit), and `btop` and `htop` fill it. With equalisation off,
`btop` and `htop` are product-level same-window-size workloads and are not
cell-count-normalized.

### Window-spawn discipline

Running `preflight` opens no window:

```sh
assets/profiling/parity/run-matrix.sh preflight
```

`collector-preflight` also opens no window. It validates the unprivileged perf
events and the privileged scheduler tracepoint syntax; it may request sudo
authentication:

```sh
assets/profiling/parity/run-matrix.sh collector-preflight
```

Every command that opens a GUI prints the terminal, cursor mode, workload,
warm-up, and expected interaction first, then waits for confirmation unless
`--assume-ready` was explicitly supplied. An automation agent must additionally
notify the maintainer in chat before invoking such a command; the script prompt
does not replace that notification.

Hyprland initially places the small new window under the current pointer. The
resulting startup pointer events are expected and excluded by the warm-up. For
all non-pointer workloads, leave the spawned window focused and do not type,
click, resize, or move the pointer over it. Pointer workloads are separate and
prompt when physical movement must begin.

Smoke one terminal at a time only after giving that notice:

```sh
assets/profiling/parity/run-matrix.sh smoke freminal blink
assets/profiling/parity/run-matrix.sh smoke wezterm blink
assets/profiling/parity/run-matrix.sh smoke ghostty blink
```

After changing feature-gated live profiling, use the sustained-output smoke to
force at least one 120-observation summary. It opens one Freminal window and
validates the discrete renderer identity, the task 125.5/125.6 live-render
summary, and the task 125.8 and 125.9 GPU timing flushes before cleanup --
`FREMINAL_BIN` must therefore be built with
`--features frame-profiling,gpu-profiling`:

```sh
assets/profiling/parity/run-matrix.sh profile-smoke
```

Collector smoke commands add a 10-second counter interval after the warm-up.
The one-terminal form is for diagnosis; the three-terminal form checks the
complete matched collection path:

```sh
assets/profiling/parity/run-matrix.sh collector-smoke-one freminal /tmp/parity-one
assets/profiling/parity/run-matrix.sh collector-smoke /tmp/parity-all
```

Teardown is PID/start-time scoped. The driver records the launched PID and
`/proc/<pid>/stat` start time, discovers only its descendants, sends `TERM`, and
uses `KILL` only for surviving members of that exact tree. Process-name and
pattern-based cleanup (`pkill`, `killall`, or `pkill -f`) is forbidden.

### Desktop resource guards

On 2026-12-08 the maintainer's own Freminal died twice with `Io error: Too many
references: cannot splice (os error 109)` (`ETOOMANYREFS`). The kernel counts, per
user, the file descriptors in flight in unix-socket messages (`SCM_RIGHTS`: the
keymaps and buffers Wayland clients send) and refuses another when that count
exceeds the sender's soft `RLIMIT_NOFILE`, 1024 for most desktop applications.
The count had been pushed up by a client that stopped reading its Wayland socket
(213 KB queued from Hyprland) and by a portal holding about 830 stale EIS sockets,
and the harness fed it: every `wtype` run creates a virtual keyboard and uploads a
keymap fd, about 540 per latency pass and 600 per 30-second `page-scroll-fast`
window. Input-sharing tools such as lan-mouse receive every virtual keyboard and
pointer the harness creates, which makes them an amplifier.

Two changes follow. Key sequences are batched: one `wtype` invocation per latency
window, and one per roughly one-second batch for `page-scroll-fast`; command
workloads already used one each. And `desktop_guard.py check` runs before every
window, **attended or not** (it protects the user's own processes), in `preflight`
and `session-guard` (which also runs the session guards and reports everything at
once), and in the per-window check of `capture_one`, `capture_frames_one` and
`capture_latency_one`. A failure stops the run through the normal cleanup path
before another window or virtual device is created. It never stops or starts
anything itself. Three checks:

- **In-flight fds.** The probe sends one fd over a socketpair under a lowered soft
  `RLIMIT_NOFILE` and bisects for the smallest limit the kernel accepts, which is
  the user's in-flight count (exact within the search; about twenty sends, nothing
  left in flight). It refuses at or above `PARITY_MAX_INFLIGHT_FDS` (default 256),
  printing the count, the 1024 limit desktop applications run with, and how to find
  the holder: `ss -xpn` for a socket with a large queue, or one process with
  hundreds of sockets.
  The kernel's in-flight check (`too_many_unix_fds`) exempts by capability, not
  by uid: a process holding `CAP_SYS_RESOURCE` (bit 24 of `CapEff` in
  `/proc/self/status`) or `CAP_SYS_ADMIN` (bit 21) is not subject to it, and the
  probe would read 0 and pass whatever the real count is. The check warns and
  skips itself for either capability, and for uid 0 as a proxy for holding both. `--max` and `--max-queue` must be at least
  1, like the environment variables.
- **Stuck readers.** From `ss -xpn`: a stream socket owned by a display server
  whose Send-Q exceeds `PARITY_MAX_STUCK_QUEUE_BYTES` (default 65536) means the
  compositor or X server cannot deliver to its peer, which is named by resolving
  the peer inode in the same output; any socket with a Recv-Q above the same
  threshold names its owner. A display server is a Wayland server socket
  (`.../wayland-N`, Hyprland or a nested compositor) or an X server (Xwayland, a
  socket under `.X11-unix/`, abstract `@/tmp/.X11-unix/X0` included); a client's
  own unread queue counts as a display-server queue when its peer is one. Names in
  `PARITY_STUCK_READER_ALLOW` (comma separated, as `ss` prints them, for example
  `1password`) are known benign and become warnings, **but only for X11 queues**
  (the core X11 protocol carries no file descriptors) and for queues with no
  display server at either end. A **Wayland queue always refuses**, in either
  direction and whatever the allowance says: Wayland messages carry file
  descriptors (keymaps, buffers) that stay in flight until the client reads them,
  so a client that stopped reading is exactly what exhausts the user's in-flight
  limit. (A first version let `PARITY_STUCK_READER_ALLOW=1password`, meant for
  Xwayland, silence Hyprland as well, and 277 fds piled up over a 2.5 hour run
  before the fd-headroom check stopped it.) The refusal says so. A queue on a
  socket whose owner `ss -p` cannot resolve (another user's daemon) has no name
  for the allowance to match, so it always refuses; the refusal says that the only
  way past it is raising `PARITY_MAX_STUCK_QUEUE_BYTES`, and an ownerless X11 queue
  does not offer the allowance either. A missing `ss` refuses rather than assuming
  health.
- **Input sharing.** A running `lan-mouse`, `input-leap`/`input-leaps`/
  `input-leapc`, `barrier`/`barriers`/`barrierc`, `deskflow` (`-server`, `-client`,
  `-core`), `synergy` (`s`, `c`, `-core`) or `waynergy`, found by executable
  basename in `/proc` (nix `.name-wrapped` forms included), or any process whose
  socket is connected to an EIS socket under `/run/user` (an input-capture
  session, resolved from the same `ss` output). The refusal names the process and
  pid and prints `systemctl --user stop <unit>` and `systemctl --user start
  <unit>` when it runs as a systemd user unit (read from `/proc/PID/cgroup`), or
  the pid and "stop it and restart it afterwards" otherwise. Nothing in the
  portal's D-Bus state is observable read-only; on the maintainer's host
  lan-mouse's input-capture session showed no EIS connection while idle, so the
  name list is what catches it. `PARITY_ALLOW_INPUT_SHARING=1` accepts the risk to
  your desktop processes and turns the refusal into a warning.

The knobs are recorded in the runner's `environment.txt`. With any of these tools
running, `preflight` and so `capture-steady.sh --prepare-only` refuse until you
stop it or set the override.

### Staged parity protocol

The unattended workloads include `sustained-output` (a 200-line burst every
20 ms, replacing the whole view each time) and `streaming-output` (one
fixed-width line every 20 ms, scrolling the view by one row as `tail -f` or
`cargo build` does); the pair separates dense full-redraw throughput from
one-line scroll cost. Because `sustained-output` repeats `seq 1 200`, its
visible screen is identical after every burst, and a terminal that detects
unchanged pixels may skip drawing; `sustained-output-varying` (confirm-only,
not in `screen`) prints `seq n n+199` with `n` advancing each burst so every
frame changes, and is the dense-throughput comparison to cite.
`sustained-output-marked` repeats the `sustained-output`
burst pattern with each burst wrapped in OSC 133 marks (`A`, a fixed prompt
text, `B`, `C` before the `seq` and `D;0` after), so every terminal records
prompts and command blocks, and every 25th burst idles for 0.15 s instead of
0.02 s. That gap exceeds Freminal's 100 ms idle tick, so scrollback
compaction and compression engage. All three terminals receive identical
bytes; the shell, not `wtype`, expands the `\033` and `\007` escapes.

The workload's markers carry `aid=freminal-<n>`, the identifier freminal's
own shell integration uses, so Freminal treats them as its own and keeps
building their command blocks even if another integration marks the pane too:
it emits `133;A;aid=freminal-$n`, `133;B;aid=freminal-$n`,
`133;C;aid=freminal-$n` and `133;D;0;aid=freminal-$n`, with `$n` the burst
counter. Markers without that prefix would also record blocks, but only until
freminal's own markers appear in the pane, so the prefix keeps the measured
work independent of what else the pane runs. The printf formats live in
`workloads.sh` (`PARITY_MARKED_PROMPT_FORMAT` and `PARITY_MARKED_FINISH_FORMAT`);
the integration test
`freminal-terminal-emulator/tests/parity_marked_workload.rs` reads that file,
expands exactly those formats, replays the bytes through a headless emulator
and asserts that every burst yields a prompt row and a finished command block
with exit code 0, so the workload cannot drift from what the emulator records
without failing `cargo test`. The peers tolerate the extra options: Ghostty's OSC 133
parser reads options by key and ignores unknown or malformed ones; WezTerm
ignores unknown `key=value` options on `A`, `C` and `D`, but treats a `B`
that carries any parameter as an unrecognised sequence (it is dropped without
a log line under the default `log_unknown_escape_sequences = false`), so
WezTerm records the prompt and output marks but not the command-start mark.
That is one byte-trivial sequence per burst; it is recorded here so a
Freminal-vs-WezTerm `sustained-output-marked` gap is read with it in mind.
This was checked against the upstream `main` sources of both projects, not the
pinned builds.

The `scrollback` workload preloads `seq 1 10000` and then alternates
**Shift+PageUp** and **Shift+PageDown** (`wtype -M shift -k Page_Up -m shift`).
Plain PageUp/PageDown is forwarded to the shell by all three terminals and
leaves the viewport at the bottom, which measures an idle prompt. Shift+PageUp
and Shift+PageDown are scrollback in Freminal (default `scroll_page_up` /
`scroll_page_down` bindings), WezTerm (`ScrollByPage`) and Ghostty
(`scroll_page_up` / `scroll_page_down`); the fixtures bind only F6-F9, which
`wezterm show-keys` and `ghostty +list-keybinds` confirm against the rendered
fixtures.

Do not run seven 60-second captures for every workload.

1. `screen` runs three 20-second samples after a five-second warm-up for every
   non-pointer workload (eleven, including `streaming-output` and
   `sustained-output-marked`). It spawns 99 windows and takes approximately 41
   minutes.
2. `pointer-screen` runs the same short protocol for pointer motion, separately
   because every sample needs physical maintainer interaction. It spawns nine
   windows and takes approximately four minutes.
3. `confirm` runs seven 60-second samples after a 10-second warm-up only for
   workloads whose screen is noisy, shows a meaningful gap, or controls a
   remediation decision. One confirmed workload takes approximately 24
   minutes.

Commands write raw captures outside the repository:

```sh
assets/profiling/parity/run-matrix.sh screen /tmp/freminal-parity-screen
assets/profiling/parity/run-matrix.sh pointer-screen /tmp/freminal-parity-pointer
assets/profiling/parity/run-matrix.sh confirm /tmp/freminal-parity-confirm idle-blink btop
```

Freminal runs receive a narrow `RUST_LOG` filter inside the otherwise-clean
environment. Its Task 121 frame summaries, Task 125 live-render summaries, and
Task 125.8 and 125.9 GPU timing flushes are written to `freminal.stdout.log` in that
sample's external raw directory; WezTerm and Ghostty do not receive the Rust
logging environment. Keeping the log beside each sample preserves pane/frame
attribution without reading the operator's normal logging configuration or
mixing sequential runs.

Terminal order rotates by repeat to reduce thermal/order bias. The deterministic
summary uses seed 125 and 10,000 bootstrap resamples (`summarize.py`, covered
by `test_summarize.py`; `wayland_frames.py` is covered by
`test_wayland_frames.py`; the scripted workloads by `test_workloads.py`; the
grid equalisation, against fake `hyprctl` and `stty` executables injected on
`PATH`, by `test_grid.py`: `python3 -m unittest
assets/profiling/parity/test_summarize.py
assets/profiling/parity/test_wayland_frames.py
assets/profiling/parity/test_workloads.py
assets/profiling/parity/test_grid.py`). Screening selects work; a
material final gap is declared only from confirmation when the paired median
task-clock delta is at least 0.5 ms per wall-second and its bootstrap 95%
confidence interval excludes zero. A bootstrap percentile interval over fewer
than five paired samples is only the spread of the resampled values, so
screening output (three repeats) labels it `range=[low,high]` and flags a
material screen result as "screen only"; only samples of five or more print
`ci95=[low,high]`. The machine-readable result keeps its `ci95_low` and
`ci95_high` field names and adds `n_pairs` and `interval_kind` (`range` or
`ci95`).

### Steady workloads

`screen` measures bursty and idle cases. The steady workloads measure what a
terminal costs while an application keeps a full screen changing at its own
modest cadence, which is where idle-ish background CPU hides. Each runs in the
fixture shell exactly like the other shell-driven workloads:

- `idle-steady`: an idle prompt with a steady cursor (the baseline).
- `btop-default`: `btop` with the fixture config and `--update 2000`, 2000 ms
  being `btop`'s own default `update_ms`. The existing `btop` workload (1000 ms)
  is unchanged.
- `htop`: `htop` at its default refresh delay (no `-d`); the isolated
  `HOME`/XDG directories keep the operator's `htoprc` out of the run.
- `watch`: `watch -n 0.5 date +%T.%N`, whose output changes on every refresh.
- `spinner`: a shell loop rewriting one cell at 10 Hz (a carriage return, then
  one of `| / - \` in turn, `sleep 0.1`). Its loop is a script file (see below).
- `status-line`: every 0.5 s save the cursor (`ESC 7`), move to the last row
  (`CSI 999;1 H`), print a fixed 100-character text whose only changing
  character is a final digit `n % 10`, and restore the cursor (`ESC 8`). The
  shell, not `wtype`, expands the escapes, as in the other workloads. Its loop
  is a script file (see below).

`spinner` and `status-line` do not type their loop. A long line typed through
`wtype` into the terminal under test can lose or reorder keystrokes, which
leaves a broken line and no loop (a smoke run lost a Ghostty `status-line`
sample to a shell with no live child). The runner instead writes the loop to
`home/w.bash` in the run's isolated `HOME` and types only `. ~/w.bash`. The
script's first action creates `home/workload-started`; when the liveness check
fails, its message says `loop never started` (no marker) or `loop started, then
exited` (marker present). Before typing, the runner also checks from
`/proc/<shell>/environ` that the shell's `HOME` is that isolated directory. The
other workloads, including those the earlier published numbers depend on, keep
their original typed lines. `test_workloads.py` runs each script body for about
a second and checks the bytes it emits.

All five new workloads and `idle-steady` run with a **steady cursor**. A
blinking cursor adds a frame at the blink rate in every terminal, which would
confound frames per application update; `btop` and `htop` hide the cursor
anyway. All five are in the live-child liveness check.

```sh
assets/profiling/parity/run-matrix.sh steady /tmp/freminal-parity-steady
```

`steady` is two passes and spawns 72 sequential windows (six workloads, three
terminals, three CPU repeats plus one frame repeat). With a five-second warm-up
and 30-second interval that is approximately 42 minutes of warm-up and
measurement, plus window start and teardown. `PARITY_STEADY_DURATION` (seconds)
and `PARITY_STEADY_REPEATS` shorten it for smoke use; the CPU pass is
`run_series` under the label `steady`, so its `steady-samples.csv` keeps the
sample columns unchanged.

- **CPU pass.** The three-repeat counter pass records, per terminal process,
  task-clock, user and system time, cycles, instructions, context switches and
  scheduler wakeups; the per-second figures in the summary are the medians
  across repeats. The user/system split comes from `/proc/<pid>/stat` ticks, so
  it resolves only to one clock tick (`getconf CLK_TCK`, normally 10 ms): over a
  short interval the split is coarse, and `task_clock` is the precise total.
- **Frame pass.** One repeat per workload and terminal, launched with
  `WAYLAND_DEBUG=1` added to the isolated environment and nothing else changed,
  with every terminal's stderr redirected to `<terminal>.stderr.log` (both
  Freminal builds write `freminal.stderr.log`, each in its own run directory). No
  `perf` or `sudo` collectors run, and the pass's CPU is not recorded:
  debug logging costs CPU. After the warm-up the runner records the log's byte
  size, sleeps the interval, records it again (workload liveness is asserted at
  both ends), and `wayland_frames.py LOG START END` counts the requests between
  those offsets into `steady-frames.csv` with the columns `workload`,
  `terminal`, `wall_seconds`, `toplevel_commits`, `toplevel_buffer_commits`,
  `frame_callbacks`, `all_commits`.

`wayland_frames.py` identifies the **toplevel** surface (the `wl_surface` passed
to `xdg_wm_base.get_xdg_surface` whose `xdg_surface` later requested
`get_toplevel`, tracking `destroy` so a reused object id is not mistaken for the
old one) from the whole log up to the end offset, and counts only complete log
lines inside the window. Cursor and sub-surface commits are excluded from the
toplevel counts. A **toplevel buffer commit** is a toplevel `wl_surface.commit`
preceded by a `wl_surface.attach` since that surface's previous commit; it is
the number of frames the terminal presented. A frame the terminal runs without
presenting (no new buffer attached) is **not** counted, so this figure is the
compositor-visible frame rate; Freminal's internal frame counts come from the
`frame-profiling` feature instead.

The final summary prints the usual paired-delta lines, then a table of
per-workload, per-terminal medians across repeats, per wall-second: `cpu_ms/s`
(task-clock), `user_ms/s`, `system_ms/s`, `wakeups/s`, `frames/s`
(`toplevel_buffer_commits / wall_seconds`) and `commits/s`
(`toplevel_commits / wall_seconds`). A metric that was not collected, or a frame
row that is missing, prints as `n/a`, never as zero. Each row also shows the PTY
`grid` the terminal delivered (`ROWSxCOLS`, or `mixed` when the repeats
differed) and its `cells` count (median across repeats). With equal grids (the
default) every row shows the target grid. `cpu/kcell` is task-clock ms/s divided
by the grid's cell count, times 1,000, beside the raw `cpu_ms/s`: a fallback and
cross-check for runs with equalisation off (where `btop` and `htop` fill
whatever grid they get, so a larger grid costs the peer more) or a host that
could not reach the target. It is computed per repeat from that repeat's own
grid and then medianed, so a `mixed` grid is still normalised correctly; it is
`n/a` when no grid was recorded. The table and the paired lines are written to
`steady-summary.txt`.

### Custom series and continuous-update workloads

`steady` is a fixed list of six workloads. `run-matrix.sh series` runs the same
two passes over any workloads the runner knows:

```sh
run-matrix.sh series LABEL OUTPUT_DIR WORKLOAD [WORKLOAD...] [--assume-ready | --unattended]
```

`LABEL` (lowercase letters, digits, `-`, `_`) names the output files:
`LABEL-samples.csv` and `LABEL-frames.csv` from the CPU pass and the
`WAYLAND_DEBUG` frame pass, and `LABEL-summary.txt`, the same
`summarize.py --frames` summary `steady` produces. `PARITY_SERIES_DURATION`
(default 30 seconds) and `PARITY_SERIES_REPEATS` (default 3) set the interval and
the CPU repeats; the warm-up is 5 seconds, and the frame pass is one repeat, as
for `steady`. Everything is validated before the first window opens: an unknown
workload (the error lists the known ones), a repeated workload, a bad label or a
non-integer knob exits with status 2. `PARITY_TERMINALS` limits the run to a subset
of the terminals (see "Terminal subsets"). `pointer` (it needs a person) and
`key-latency` (it has its own command) are not series workloads. `steady` is the
same code with its fixed list and its own `PARITY_STEADY_*` knobs.

A workload driven by synthetic input (`typing`, `scrollback`, `page-scroll-fast`)
now also runs its input loop during the frame pass, for the whole interval,
instead of leaving the window idle; the CPU pass already did.

Two workloads exist for continuous updates, both with a steady cursor like the
steady set:

- `throughput`: an unthrottled stream of `seq 1 100000` chunks, looped as fast
  as the terminal lets the shell write. The loop is
  `while :; do seq 1 100000; printf . >>"${HOME}/lines"; done`. It is a loop, so,
  like `spinner` and `status-line`, it is written to a script in the run's
  isolated HOME and only `. ~/w.bash` is typed. The output backpressure sets the
  pace, so it measures how a terminal copes with a flood rather than a fixed
  update rate. The `printf` appends one byte to a line counter after every
  chunk; see "Per-line figures for `throughput`".
- `page-scroll-fast`: continuous scrolling through scrollback. After
  `seq 1 20000` is typed, a loop sends Shift+PageUp / Shift+PageDown every 50 ms
  in sweeps of 40 pages up and then 40 down (`PARITY_PAGE_SCROLL_PAGES`), so the
  view keeps travelling over changing content. The keys go in batches of 20
  (`PARITY_PAGE_SCROLL_BATCH`, about a second), one `wtype` invocation per batch
  with Shift held across it (`-M shift -k Page_Up -s 50 -k Page_Up … -m shift`),
  and the focus guard runs before each batch (see "Desktop resource guards"). Freminal binds Shift+Up/Shift+Down to line scrolling, but WezTerm and
  Ghostty have no default line-scroll key (`wezterm show-keys` and `ghostty
  +list-keybinds --default` list only Shift+PageUp/PageDown, Shift+Home/End), so
  there is no common line-wise key; Shift+PageUp/PageDown is the one pair all
  three share, and this is it at a faster cadence than `scrollback`'s 250 ms,
  hence the name.

`sustained-output-varying` (a fresh 200-line block every 20 ms, so every frame
changes) was confirm-only; it is also a series workload and needs no change for
the frame pass. It keeps its blinking cursor. For example:

```sh
run-matrix.sh series flood /tmp/freminal-flood throughput sustained-output-varying page-scroll-fast
```

### Per-line figures for `throughput`

Under a flood every terminal is saturated, so task-clock ms/s measures how busy
the terminal was, not how much it did. The `throughput` workload therefore counts
its own output: after each `seq 1 100000` the script appends one byte to
`lines` in the run's isolated HOME (a builtin `printf` and a plain redirection:
no extra process, no pipe on `seq`, so the write pattern is the unthrottled
loop's). The file's size is the number of completed chunks. One byte stands for
100,000 lines; `parity_workload_counter_unit` in `workloads.sh` is the one place
that says so, and prints nothing for a workload with no counter.

`capture_collectors` reads the counter's size and `EPOCHREALTIME` immediately
before it starts the perf collectors and immediately after they all return (after
a snapshot of every thread's CPU time, in the same order at both ends; see
"Per-thread CPU and the reader's read size"). That measured interval is what the
line counts are divided by; `wall_seconds`, the nominal interval every ms/s
figure uses, is unchanged. The sample CSV ends with two columns after
`exited_tids`:

- `lines`: the byte delta times the counter unit;
- `lines_wall_seconds`: the measured interval in seconds, six decimals.

Both are blank for a workload with no counter, never zero.

The counter is quantised to whole chunks, so each end of the interval can be up
to one chunk (100,000 lines) out: the error over an interval is about two chunks.
At a million lines per second a 60-second confirm interval covers 600 chunks, so
the error is small there, but it grows for a short interval or a slow terminal.

`summarize.py` derives lines per second (`lines / lines_wall_seconds`) and CPU ms
per million lines for every sample. The task clock covers perf's nominal window
and the lines the measured one, so neither figure divides one window's total by
the other's: CPU per million lines is a ratio of rates, the task-clock rate
(`task_clock_ms / wall_seconds`) over the line rate, times a million. For every
workload where every sample of every terminal carries a count, it prints a
section of its own after the paired-delta lines (and before the `--frames` table)
that starts `per-line paired deltas: first terminal minus second, paired by
repeat (no materiality floor)`. It has one line per pair, the pairs being the
ones the paired-delta section reports (for the default set, `freminal` against
`wezterm` and `freminal` against `ghostty`):

```text
throughput: freminal vs wezterm n=3 cpu_ms/Mlines delta=1000.000 range=[0.000,2000.000] lines/s delta=0.0 range=[-200000.0,100000.0]
```

The deltas are medians of the paired differences, with the same seed, bootstrap
and `range` / `ci95` rule (`ci95` from five pairs) as the ms/s rows, but with no
`material` flag and no ms/s floor: the floor is a threshold for task-clock rates
and means nothing for these units. With `--frames`, the steady table gains two
columns, `lines/s` and `ms/Mlines` (medians across repeats), but only when some
row has line data; a capture without it prints the table and the report exactly
as before. A CSV written before the columns existed still reads, with no
per-line figures. A workload with a counter whose sample counted no lines (a
stalled flood) cannot be divided by; in place of its pair lines the section
prints one line naming the first such sample, in terminal order then repeat
order, for example `throughput: per-line figures skipped: wezterm repeat 2
counted no lines`, so it does not vanish silently.

### Paced flood workloads

`throughput` saturates every terminal, so its ms/s is occupancy. The paced
workloads write a **fixed amount of work per second** below every terminal's
ceiling, so task-clock ms/s is CPU per unit of work directly, and a terminal
that cannot keep up is caught instead of reported:

- `throughput-paced-light` and `throughput-paced-heavy`. Both are scripted
  workloads like `throughput`: written to `~/w.bash`, started by typing
  `. ~/w.bash`, steady cursor, series workloads.

Each tick prints one block, `seq 1 N` for N lines, `PARITY_PACED_TICK_HZ` (100)
times a second, so the rate is N times 100 lines per second. The block is built
once at startup; a tick is two builtins, a `printf` of the block and a `printf`
that appends one byte to `${HOME}/lines` (the same line counter as `throughput`,
one byte per block), and nothing forks per tick. The wait between ticks is `read -t` on a descriptor
nothing writes to, not `sleep`. Deadlines are absolute: each is the start plus a
whole number of 10 ms periods, so a slow tick does not push the later ones back,
and a loop that is behind does not sleep at all. A terminal that cannot keep the
pace therefore shows up as a low achieved rate, not as a stretched one.

The target rates are `PARITY_PACED_LIGHT_LINES_PER_SECOND` and
`PARITY_PACED_HEAVY_LINES_PER_SECOND` in `workloads.sh`: 800,000 and
1,900,000 lines/s, about 25% and 60% of the slowest terminal's unpaced
`throughput` ceiling. That ceiling was Ghostty's, about 3.16 million lines/s,
measured on the maintainer's desktop (Ryzen 9 9950X) on 2026-12-13; WezTerm
reached about 3.53 million and Freminal about 3.70 million. Re-measure and reset
the rates if the slowest terminal's ceiling moves well away from that. A rate must be a whole multiple of the
tick rate, and the tick rate must divide 1,000,000; `parity_paced_block_lines`
fails loudly otherwise.

**The rate check.** After `capture_collectors` computes the line figures for a
paced workload it compares the achieved rate (`lines / lines_wall_seconds`) with
the target. A sample outside `PARITY_PACED_RATE_TOLERANCE_PERCENT` (2) either
side is invalid: the runner prints the target and the achieved rate, records the
collector stage `paced-rate-missed` and fails the sample, as it does for a
thread created during the interval. The counter's quantisation (one block, 10 ms
of output) is far inside that tolerance over a 30-second interval.

**Liveness.** A paced loop is all builtins and never has a child process, so the
child-process liveness check cannot be used. For these two workloads
`assert_workload_live` instead requires the started marker and that the line
counter grows within the same two-second poll budget; a counter that does not
grow fails the sample as `loop never started` or `loop started, then stopped`. The
per-line summary section and the steady table's `lines/s` and `ms/Mlines`
columns apply to these workloads unchanged. For example:

```sh
run-matrix.sh series paced /tmp/freminal-paced throughput-paced-light throughput-paced-heavy
```

### Per-thread CPU and the reader's read size

Under a flood the question after "how much CPU per line" is which thread spends
it. The runner records every thread's CPU time over the same measured interval as
the line counter, and, for a Freminal build, the number of `read` syscalls its PTY
reader thread makes.

**Per-thread CPU.** Immediately before the perf collectors start, and immediately
after they all return, `capture_collectors` reads
`/proc/<pid>/task/<tid>/schedstat` and `comm` for every thread of the terminal's
process (`parity_thread_snapshot`). The first `schedstat` field is the
nanoseconds the thread has spent on a CPU. Both files are world-readable, so this
needs no privilege and no `sudo`, and it runs for every selected terminal,
`freminal-base` included. A thread that exits between the listing and the reads
is skipped. The snapshot, the line counter and the clock are read in that order
at both ends, so the time each read takes shifts both ends alike and all three
bracket the same span; that span is slightly wider than perf's own window,
because it includes the collectors' start-up and teardown.
`append_sample_csv` writes one row per thread present in **both** snapshots to
`LABEL-threads.csv` (beside `LABEL-samples.csv`; both files are created with
their headers together):

```text
workload,terminal,repeat,tid,comm,cpu_ms
```

`cpu_ms` is the difference in milliseconds with six decimals, and the rows are
ordered by TID, numerically. The `comm` is always quoted, with an embedded quote
doubled, because a name may contain commas or spaces. A thread that exited during
the interval is already counted in `exited_tids` and has no row; a thread created
during it invalidates the sample.

**Reader read count.** For a Freminal build, `capture_collectors` finds the PTY
reader thread, in a snapshot of its own taken just before the interval's reads so
that the lookup is not part of the interval, as the one thread whose `comm` starts with
`freminal-pty-re` (the thread is `freminal-pty-read-<pane>`, and a `comm` is cut
to 15 characters). Exactly one such thread is required; none, or several, fails
the sample before any collector starts. It then runs
`sudo perf stat -x, -t <tid> -e syscalls:sys_enter_read` beside the other
collectors for the same `--timeout`, with its stderr in `reader-reads.csv`, and
`collector_preflight` probes that tracepoint when a Freminal build is selected.
WezTerm and Ghostty have no reader collector. The reader's count is therefore
read syscalls, not a consumer batch size: the consumer's batching is not
measured, and freminal's source is not touched.

**New sample columns.** The sample CSV gains `bytes` and `reader_reads` after
`lines_wall_seconds`. `reader_reads` is the read-syscall count over the nominal
interval (blank for a peer). `bytes` is what the terminal read from the PTY over
the measured line interval: the counter's byte delta times
`parity_workload_counter_bytes`, which for `throughput` is 588,895 bytes of `seq
1 100000` output plus 100,000, for 688,895 bytes per counter byte. The extra byte
per line is an assumption about the PTY: its output processing (`ONLCR`) turns
each `\n` into `\r\n`, so the terminal reads one more byte per line than the
program wrote. A workload with no counter has a blank `bytes`.

**Reading it.** `summarize.py --threads LABEL-threads.csv` (the runner passes it
whenever that file exists) prints, after everything else, a per-thread section:
the header `per-thread cpu: medians across repeats, threads grouped by name, per
wall-second` and a fixed-width table with a row per workload, terminal and
thread name (`comm`), busiest first within a terminal:

```text
workload    terminal  comm             threads     cpu_ms/s    ms/Mlines
throughput  freminal  freminal-pty-co        1      250.000       2500.0
throughput  freminal  freminal               1       20.000        200.0
```

- `threads` is the median number of threads with that name per repeat;
- `cpu_ms/s` is the median across repeats of the sum of `cpu_ms` over those
  threads, divided by the sample's nominal `wall_seconds` (a name absent from a
  repeat counts as zero for it), like every other ms/s figure. The snapshots
  bracket the collectors' start-up and teardown, so the sum over all threads can
  exceed the process task clock slightly, by roughly the collectors' start-up time
  over the duration;
- `ms/Mlines` is the same sum over the sample's line count times a million, for the
  samples that have one, and `n/a` otherwise. This one divides the thread CPU by
  lines directly, with no interval in it, because the snapshots and the counter
  reads bracket the same span.

A name whose median is under 0.001 ms/s is left out. A threads row with no
matching sample (workload, terminal, repeat) is an error, since the two CSVs
come from one capture. Samples with a `reader_reads` also get a reader table,
printed after the per-thread one, and printed even without `--threads`:

```text
reader reads: medians across repeats, read syscalls of the Freminal reader thread
workload    terminal      reads/s   bytes/read
throughput  freminal       1000.0        600.0
```

`reads/s` is `reader_reads / wall_seconds` (the perf counter runs over the nominal
interval), and `bytes/read` is a ratio of rates, because the reads and the bytes
cover different windows: `(bytes / lines_wall_seconds) / (reader_reads /
wall_seconds)`, medians across repeats. It is `n/a` without `bytes` or the line
interval, or with no reads. A capture with neither a threads CSV
nor reader data prints exactly what it did before.

### Keystroke latency

`run-matrix.sh latency` measures how long each terminal takes, on the client
side, to put a typed character on screen. In each of Freminal, WezTerm and
Ghostty, launched with `WAYLAND_DEBUG=1` exactly as the steady frame pass does
(same fixture shell, same grid equalisation, steady cursor), it injects single
keys with `wtype -k` into the shell's prompt, which echoes them. The keys
alternate `a` and `BackSpace` so the line never grows and every press changes
the screen. The whole sequence is **one `wtype` invocation**
(`-k a -s 150 -k BackSpace -s 150 …`), with the focus guard before it and again
after it (a window fails if focus left); batching changes nothing that is
measured, because `key_latency.py` anchors on the press events in the terminal's
own Wayland log, not on when `wtype` ran, and the expected-press-count check is
unchanged.

```sh
FREMINAL_BIN=/path/to/freminal assets/profiling/parity/run-matrix.sh latency /tmp/freminal-latency
```

`--assume-ready` and `--unattended` behave as for `steady`; `FREMINAL_BIN`
selects the Freminal build, so the command can be run once per build to compare
two. Knobs: `PARITY_LATENCY_REPEATS` (windows per terminal, default 3, the
terminals rotating between repeats), `PARITY_LATENCY_KEYS` (keys per window,
default 60) and `PARITY_LATENCY_INTERVAL_MS` (spacing, default 150, which must
comfortably exceed one 16 ms frame plus coalescing so each key is drawn before
the next arrives). The default run is nine windows of about twenty seconds. It
also needs `sudo` (one `sudo -v`, then `sudo -n`) for the PTY-read recorder
below, and checks before any window that `sudo perf record` of the tracepoint
works.

**Why the echo must be anchored.** The first buffer commit after a key press is
*not* the echo: WezTerm, for one, commits a frame about 0.3 ms after every press,
before the shell can have answered, and draws the echo in a later commit. So the
runner also records when the echo reaches the terminal. During the typing it runs
`sudo perf record -k CLOCK_MONOTONIC -e syscalls:sys_exit_read --filter 'ret > 0
&& ret < 8' -p <terminal pid>` over all threads of the terminal process. An echo
is one byte (`a`) or three or four (the BackSpace redraw); `eventfd` and
`timerfd` reads return 8 and larger reads are program output, so `ret < 8` keeps
the echoes; Wayland traffic is `recvmsg`, not `read`. Any small read by any thread
counts, so an unrelated one between a press and its echo would shorten the echo
figure; the reads are kept (`reads.txt`) for inspection.

**What is measured.** `key_latency.py LOG START END --reads reads.txt --clock
clock-samples` reads the terminal's own protocol log and those reads. For every
distinct key press (a `wl_keyboard.key` event with state 1) it reports:

- `echo_ms`: the press to the first qualifying PTY read after it and before the
  next press (the shell's echo arriving).
- `total_ms`, **the number to quote**: the press to the first toplevel buffer
  commit (a `wl_surface.commit` on the toplevel preceded by an `attach`) at or
  after that read and before the next press: the frame that shows the echoed
  character.
- `render_ms` = `total_ms - echo_ms`: echo arrival to that frame committed.
- `first_commit_ms`: the press to the first buffer commit after it, whatever
  caused it. It may precede the echo and is kept for reference only.

All figures are client side. They exclude the compositor's input routing before
the event and its composition and scanout after the commit, which are the same
for every terminal.

**Clocks.** libwayland stamps each log line `[HH:MM:SS.uuuuuu]` with the **UTC**
time of day of `CLOCK_REALTIME` (a log written at 13:55 local time in UTC-7 ends
at 20:55), not local time. `perf` cannot stamp tracepoint events with
`CLOCK_REALTIME` on the kernels checked (`wrong clockid`), but `CLOCK_MONOTONIC`
works, so the reads are recorded on that clock. The runner samples both clocks
just before the first key and just after the last (`key_latency.py
--clock-sample`); `key_latency.py` interpolates the offset between the two
samples, reduces the read times to the UTC time of day and unwraps them against
the log, which also handles a reading that crosses midnight. Checked on a host
with a child process that stamped `time.time()` after each read: the mapped read
times were 2 to 39 µs before those stamps.

**Presses.** Details that decide whether a number is trustworthy:

- A terminal can bind several `wl_keyboard` objects (Freminal's Wayland guest
  clipboard has its own), so one physical press arrives once on each. The `time` argument
  cannot identify it: wtype's virtual keyboard sends `time` 0 on every event and
  reuses a few key codes. Presses on *different* keyboard objects with the same
  key code, logged within 5 ms of each other (the copies arrive microseconds
  apart), are the same press and the earliest log line wins; presses on the same
  object are always distinct. A window must contain exactly the typed number of
  presses.
- Releases (state 0) and compositor repeats (state 2) are not presses. A commit
  with no new buffer is not a frame, and cursor or sub-surface commits are not
  the toplevel.
- A press with no qualifying read, or no commit after it, before the next press
  (or within a second, for the last) is **missed** for that column: counted, left
  out of the statistics, never reported as zero.

**Reading it.** The runner writes `latency-samples.csv`
(`terminal,repeat,key_index,total_ms,render_ms,echo_ms,first_commit_ms`; a blank
is a missed figure), the raw per-window files under `raw-latency/` (the protocol
log, `reads.data`, `reads.txt`, `clock-samples`, `key-latency-rows`), and
`latency-summary.txt`, which is also printed: one table per figure, in the order
total, render, echo, first_commit, each with per terminal `n`, `missed`, `median`,
`p90`, `iqr` (interquartile range, the spread), `min`, `max` in milliseconds over
every key of every repeat, and the median of each repeat so drift or one bad
window is visible. Percentiles are linearly interpolated. Compare `total` medians
first and p90 for the tail; the `render` and `echo` tables say whether a
difference comes from the terminal's rendering or from how soon it reads the
echo. A large `iqr` or differing repeat medians mean the run was noisy. `key_latency.py
--summary latency-samples.csv` reproduces the tables from the CSV.

### Laptop / other-host capture

`capture-steady.sh` runs the steady workloads on a machine that has only a
checkout of this repository, Nix, and a Hyprland session (NixOS with the same
desktop profile as the maintainer's workstation: `hyprctl`, `sudo` and
`/run/current-system/sw/bin/bash` on the system path). It reads no build cache
from any worktree:

```sh
assets/profiling/parity/capture-steady.sh [--prepare-only] [OUTPUT_FILE]
```

It works from any directory, resolves the repository root from its own
location, and does the following before the first window opens:

- **Freminal** is built through the flake at the exact checked-out commit
  (`builtins.getFlake "git+file://<root>?rev=<HEAD>"`, package
  `packages.<system>.freminal`, evaluated purely), so the build is sandboxed and
  independent of `target/`. The package's check phase is disabled
  (`doCheck = false`, recorded as `freminal_check_phase=skipped`): the tests are
  not what is measured, and the release binary is the same either way. A dirty
  working tree is warned about
  and recorded (`worktree_dirty=yes`): only committed changes are in the build,
  but the fixtures and scripts are read from the working tree.
- **WezTerm, Ghostty, `btop`, `htop` and `watch`** are realised with
  `nix build github:NixOS/nixpkgs/<rev>#<attr>` for every line of
  `parity_pin_table`, and the run fails unless each printed out path equals the
  pin, so the laptop measures the same binaries as the workstation.
- **Runner tools** (`perf`, `wtype`, `jq`, `pciutils`, `python3`, and
  `amdgpu_top` when an amdgpu GPU is in use) are built from the same nixpkgs
  revision and put first on `PATH` for the runner, so the laptop needs none of
  them installed.
- **GPU**: unless `PARITY_GPU_PCI` is set, the PCI address of the first
  DRM render node under `/sys/class/drm` whose driver is `amdgpu` is used; with none,
  `PARITY_GPU_PCI=none` and `PARITY_ALLOW_GPU_UNAVAILABLE=1` record the GPU
  metric as unavailable. `PARITY_EXPECTED_RENDERER` defaults to `any-hardware`.
  On a machine with more than one amdgpu device (an iGPU plus a dGPU) the first
  node may not be the one Freminal renders on; set `PARITY_GPU_PCI` to the right
  address in that case.
- **Preflight** checks the Wayland and Hyprland session, that the CaskaydiaCove
  Nerd Font is installed (WezTerm and Ghostty need it; Freminal bundles its
  own), the system bash, and `run-matrix.sh preflight`.

Then it runs `run-matrix.sh steady` in a raw directory outside the repository
(`${TMPDIR:-/tmp}/freminal-steady-<host>-<timestamp>`). The maintainer's part is
the same as for any steady run: authorise the matrix once at the runner's prompt,
enter the `sudo` password once, press Enter at each per-window prompt, and then
leave every spawned window focused and untouched. Plan for the builds (which are
fast when the binary cache has the pins, and a full release compile of Freminal
otherwise) plus the approximately 42 minutes of windows described above. Run it
at the power state you want recorded, and note it: the script records the AC
adapter, battery, `platform_profile`, `powerprofilesctl` and cpufreq governor
either way, but not the intent. `--prepare-only` stops after the builds,
preflight and system-info capture, opens no window, and writes the result file
with a `prepare-only` marker, which is how to check a new machine before a
42-minute run.

Everything worth sending back is written to **one plain-text file**, by default
`~/freminal-steady-<host>-<timestamp>.txt` (or `OUTPUT_FILE`), even when the run
fails part-way. Its sections are delimited `==== <name> ====`:

- `capture-header`: the script's commit, the flake reference and out path of
  Freminal, which environment overrides were set, the GPU decision, timestamps
  and exit statuses.
- `pins-verified`, then `system-info`: hostname, kernel and command line, CPU
  model, `lscpu`, cpufreq driver, governor, energy performance preference and
  min/max frequencies (summarised with counts across policies), `amd_pstate`
  status, platform profile, power-profiles-daemon state, AC and battery state,
  `perf_event_paranoid`, the monitors' resolution and refresh rate, and the DRM
  render nodes with their drivers.
- `quiet-before` and `quiet-after`: PSI CPU `some avg10` and the mean `vmstat 1
  5` idle column taken just before and just after the run. `quiet=yes` needs
  `avg10` below 2.00 and mean idle at least 90; otherwise the script warns and
  records `quiet=no` but does not stop. Because `avg10` is a decaying 10-second
  average that the preceding builds inflate, the "before" check retries up to 6
  times, 10 seconds apart, until it passes and records every attempt
  (`attempts=N`); the "after" check is a single sample.
- `environment.txt`, `steady-summary.txt`, `steady-samples.csv`,
  `steady-frames.csv`: the runner's own outputs, unchanged.
- `gl-renderer`: each distinct Freminal renderer string seen in the samples,
  with a count.
- `failure`, only when something failed: the exit statuses and the tails of the
  script's log and of the runner's output (the full logs stay in the raw
  directory).

The per-sample raw files remain in the raw directory, which is printed at the
end. Overrides, all optional: `FREMINAL_FLAKE_REF` (a flake reference that
names a flake, not an attribute; the package is always
`packages.<system>.freminal`, built with its check phase disabled), `FREMINAL_BIN` (skip the
build and use a binary; recorded as such), `PARITY_GPU_PCI`,
`PARITY_EXPECTED_RENDERER`, `PARITY_ALLOW_GPU_UNAVAILABLE`,
`PARITY_STEADY_DURATION`, `PARITY_STEADY_REPEATS` (for a shortened smoke run) and
`TMPDIR`.

`PARITY_TERMINALS` is **not** an override here: the steady capture's report is
defined as the default three-terminal comparison (freminal, wezterm, ghostty), so a
set `PARITY_TERMINALS` (even an empty one) is refused with exit status 2 before any
preflight, build, prompt or window. `--prepare-only` passes it through to
`run-matrix.sh preflight`, which skips the peers it does not name and rejects a bad
value; `--frame-times` (`PARITY_SCOPE=freminal-only`) leaves it unread, and
`--live-reading` never calls the runner. For any other set, including a second
Freminal build, use `run-matrix.sh steady` directly.

### Unattended steady capture

`capture-steady.sh --unattended` runs the steady matrix with nobody at the
machine (for example from an agent shell while the maintainer is remote). The
default stays interactive. It is for the steady capture only: combining it with
`--live-reading` is rejected, and `--prepare-only --unattended` runs the checks
below (and the inhibitor probe) without opening a window, which is how to see
whether a host is ready:

```sh
assets/profiling/parity/capture-steady.sh --unattended [OUTPUT_FILE]
```

What it changes:

- **No prompts.** It passes `--assume-ready --unattended` to
  `run-matrix.sh steady`, skipping the matrix authorisation and the per-window
  "desktop is ready" prompt. `--unattended` on the runner implies
  `--assume-ready`.
- **Session guards, before any window.** `run-matrix.sh session-guard` (also
  usable on its own; it opens no window) fails, naming every problem, unless:
  the session is not locked (logind `LockedHint` of `$XDG_SESSION_ID`, or the
  user's Display session when that is unset, is not `yes`, and no lock screen
  client is running among the user's processes: `hyprlock`, `swaylock`,
  `gtklock`, `waylock`, `i3lock` or `xsecurelock`, matched on the executable's
  basename and never by a pattern kill); every monitor in `hyprctl monitors all
  -j` is enabled (`disabled` false) with DPMS on (`dpmsStatus` true); and `sudo
  -n true` succeeds, because the wakeup collectors run under `sudo perf` and
  would otherwise wait for a password nobody can type. Hyprland itself exposes
  no lock state, so lock detection rests on logind and the lock-client scan; a
  lock screen that does neither would not be seen.
- **An idle and sleep inhibitor for the run only.** The runner is started under
  `systemd-inhibit --what=idle:sleep --who=freminal-parity --mode=block`, so the
  lock timer, screen blanking and suspend are held off while it runs and released
  when it exits, however it ends. Whether the idle daemon honours a logind
  inhibitor depends on the daemon; if the host cannot grant one the header says
  `idle_inhibitor=unavailable` and the run continues on the per-window check
  alone. No global configuration is changed.
- **A check before every window.** Whatever the inhibitor does, the runner
  repeats the session guard immediately before each `capture_one` and
  `capture_frames_one` window and, if it fails (the screen was locked or
  blanked, a monitor dropped, sudo started asking), aborts through the normal
  cleanup path with the reason on stderr, before any further window opens.
  Completed samples are kept; the result file's `failure` section carries the
  runner's output tail.

The run never depends on the calling shell's inherited session environment
(an agent shell can lose `WAYLAND_DISPLAY` and `HYPRLAND_INSTANCE_SIGNATURE`
part-way). Every mode that touches the session, and every `run-matrix.sh`
command that does, first verifies or derives `XDG_RUNTIME_DIR` (`/run/user/<uid>`
if unset and owned by you), `WAYLAND_DISPLAY` (a set value must be a socket; an
unset one is derived only when exactly one `wayland-N` socket exists, ignoring
lock files and other applications' sockets) and `HYPRLAND_INSTANCE_SIGNATURE` (a
set value must have `hypr/<sig>/.socket.sock` and answer `hyprctl version`; an
unset one is derived only when exactly one instance under `hypr/` answers, and
stale instance directories are skipped). It exports the results, fails with the
candidates listed when a value is ambiguous or wrong, and records each value and
whether it was inherited or derived (`session_*` lines in the capture header,
and in the runner's `environment.txt`). A `--live-reading` run, which can go on
without a compositor, only loses its window and monitor sections if this fails.

It records `unattended=yes` (or `no`) in the result file's `capture-header`,
`idle_inhibitor=...` there, and `unattended=` in the runner's `environment.txt`.
`PARITY_PROC_ROOT` and `PARITY_PSI_FILE` replace `/proc` and
`/proc/pressure/cpu` for the guard's lock-client scan and the quiet check; they
exist for the tests (`test_unattended.py`) and are not needed in use.

### Live per-thread reading (own config)

The matched harness runs every terminal on a fixed configuration and window, so
it cannot say what the Freminal you actually run costs. When a live figure
disagrees with the harness (for example `btop` showing Freminal at 0.3% of a
16-thread machine, about 48 ms/s, where the harness measures about 7 ms/s with
`btop` inside it), use the live reading. It opens no window, builds no Freminal
and starts no benchmark: it measures the already-running Freminal, with `btop`
inside it, exactly as you use it.

```sh
assets/profiling/parity/capture-steady.sh --live-reading [--pid PID] [--seconds N] [OUTPUT_FILE]
```

`--seconds` defaults to 60. The process is `--pid`, or else the single process
you own whose executable is `freminal` or `.freminal-wrapped`; with zero or
several it fails and lists the candidates with their window titles. `--pid`
accepts any process you own (useful for a self-test) and refuses one owned by
another user. From a terminal the reading starts five seconds after the
instructions, so you can switch to the Freminal window; then keep it as you
normally use it and do not type, click or move the pointer over it. When it ends
you are asked to type the CPU% `btop` shows for Freminal (free text, may be
blank; recorded verbatim). The result is `~/freminal-live-<host>-<timestamp>.txt`
with the usual `==== name ====` sections:

- `system-info` and `quiet-before` / `quiet-after`: the same power, governor and
  CPU state as the steady capture. The quiet check is a single sample and does
  not retry, because `btop` and Freminal are deliberately running.
- `live-state`: the executable path and SHA-256, the command line, the thread
  count, the child and descendant processes (a proxy for panes and tabs), every
  configuration layer in effect copied verbatim (`--config` alone if given, else
  `/etc/freminal/config.toml`, `$XDG_CONFIG_HOME/freminal/config.toml`, then
  `$FREMINAL_CONFIG`), the effective `cursor.blink` and `cursor.shape` (the
  built-in defaults, from `CursorConfig::default()`, are `blink = true` and
  `shape = "block"`), the Hyprland window (size, position, floating, fullscreen,
  monitor, workspace) with its monitor's resolution, refresh rate and scale, the
  PTY grid read with `stty -F` on the child shell's pty (`unknown` if it cannot
  be found), and `btop`'s pid, `update_ms` and `proc_per_core` from the `btop`
  configuration it is actually using.
- `live-reading`: from `/proc`, every two seconds, per-thread `utime + stime`
  ticks and names, the process total, and the all-CPU tick total. It reports, per
  thread and for the process, ms/s of one core and the share of all CPUs, the
  process's `btop_equivalent_pct` per interval as min, median and max, the DRM
  `drm-engine-gfx` delta as GPU ms/s (taken from whichever render node the
  process holds open; `unavailable`, never zero, when there is none), and
  voluntary and non-voluntary context switches per thread as a wakeup proxy that
  needs no `sudo`. A thread that appears mid-reading is attributed in full and a
  thread that exits is listed, with its unread final ticks shown as unattributed
  process time. The arithmetic is in `live_reading.py`, tested by
  `test_live_reading.py` against synthetic `/proc` contents.
- `pidstat`: the raw per-thread `pidstat -t -u -p PID 2 N/2` output over the
  same interval, from the pinned nixpkgs `sysstat` (its store path is in the
  header; it is built, not added to `pins.sh`).
- `btop-reported-cpu`: what you typed.

To compare with `btop`: `btop`'s default (`proc_per_core = false`) shows the
process's share of all CPUs, which is `process_share_of_all_cpus_pct`, and the
report's `btop_equivalent_pct` when the setting is false or unknown. With
`proc_per_core = true` `btop` multiplies that by the CPU count, and the report
does the same, so a core's worth reads 100%. Compare the number you typed with
the min/median/max: `btop` redraws every `update_ms` (2000 by default), so one
displayed value is one interval's figure and should fall near that range. If it
does, and the per-thread table shows where the time goes, the difference from the
harness is in your configuration or window (blinking cursor, cursor trail,
theme, tabs and panes, a maximised window), which the recorded configuration and
window state identify.

### Per-frame GUI-thread timings (`--frame-times`)

The Tier 1 lines are 120-frame sums and maxima, so they cannot say how often a
single frame blew a budget. A frame-profiling build also writes **one line per
frame** under the tracing target `freminal::frame_times`, emitted by
`EguiState::run_frame` after `phase_total` is sampled (so the logging itself is
outside the number it reports):

```text
frame times window_id=… frame=N present=full|partial|none total_us=… egui_pass_us=…
  snapshot_us=… shaping_us=… vertex_us=… tessellate_us=… gl_submit_us=… callback_us=… swap_us=…
```

| Field | Meaning |
| --- | --- |
| `total_us` | the whole of `run_frame` (the windowing `phase_total`) |
| `egui_pass_us` | `run_ui`, which contains `App::update` and so the three rows below it |
| `snapshot_us` | `arc_swap.load()` of the panes' snapshots in `update` (a few nanoseconds of work; the figure is mostly timer cost) |
| `shaping_us` | `ShapingCache::shape_visible`; zero on a frame that did not rebuild the pane |
| `vertex_us` | the background and foreground instance builds; zero on a frame that did not rebuild |
| `tessellate_us`, `gl_submit_us`, `swap_us` | tessellation, `paint_primitives` (which includes the terminal paint callback) and the buffer swap; all zero when `present=none` |
| `callback_us` | the terminal paint callback's own CPU time; **nested inside** `gl_submit_us`, not additional to it |

The freminal-side phases reach the windowing line through a thread-local sink
(`freminal_windowing::frame_times`): `update` and the paint callback run on the
same thread inside `run_frame`, the sink is drained into the line and reset each
frame, and it is also drained at the start of a frame so nothing recorded outside
one is attributed to the next. A default build has none of it.

`capture-steady.sh --frame-times` runs this unattended and produces one result
file:

```sh
assets/profiling/parity/capture-steady.sh --frame-times --unattended [OUTPUT_FILE]
```

It builds the flake package with `cargoBuildFeatures = [ "freminal/frame-profiling" ]`
(the flake package does not expose features, and `buildFeatures` is consumed
before `overrideAttrs` can touch it), refuses a binary that lacks the
`freminal::frame_times` string, runs **only Freminal** through
`run-matrix.sh frametimes` (no peers, no `perf`, no `sudo`, so the session guard
does not ask for it; the fd headroom, stuck-reader and input-sharing guards still
run before every window) on the equalised grid, and measures these workloads, 90
seconds each after a 5 second warm-up: `page-scroll-fast` (Shift+PageUp/PageDown
through a 20000-line scrollback), `throughput` (a `seq` flood),
`sustained-output-varying`, `btop-default` and `typing`. About ten minutes in all.
There is **no wheel workload**: `wtype` cannot send a pointer axis event and no
tool that can (`wlrctl`, `ydotool`) is in the dev shell; keyboard paging drives
the same scroll-offset and rebuild path. `PARITY_FRAMETIMES_DURATION`,
`PARITY_FRAMETIMES_WARMUP`, `PARITY_FRAMETIMES_REPEATS` and
`PARITY_FRAMETIMES_WORKLOADS` (space separated) shape the run; ten seconds each is
a fine smoke.

`frame_times.py` reads the byte range of each window's `freminal.stdout.log`
written during the measured interval (warm-up and teardown excluded) and reports,
per workload: median, p90, p99 and max of every phase and of the total, frames per
second, how many frames went over 6.94 ms and over 4 ms, how many frames had any
single phase over 1 ms, and the five slowest frames with the dominant part of a
disjoint split (snapshot, shaping, vertex, `egui_other` = `egui_pass` minus those
three, tessellate, `gl_submit`, swap, and `residual` = total minus everything
measured). Statistics cover every frame the handler ran, including frames that
presented nothing, so read `frames/s` and the `presented:` counts alongside the
percentiles. The per-frame CSVs stay in the raw directory
(`<raw>/frame-times/<workload>-repeat-N.csv`); the result file carries the header
(commit, build, CPU model, governor, power state, monitors), the table and the
interval manifest. The instrumented build is not release-identical and the
per-frame log line costs two writes per frame (stdout and the rolling file
appender), so compare frame times only against other frame-times runs.

### Sample integrity checks

The driver fails a sample, rather than recording a number that does not mean
what its label says:

- **Workload liveness.** Shell-driven workloads (`sparse-row`, `btop`,
  `btop-default`, `htop`, `watch`, `spinner`, `status-line`,
  `sustained-output*`, `streaming-output`) must have a live child of the
  fixture shell both before the interval and at its end (the scripted
  workloads add whether their loop ever started to the failure message). The
  paced workloads are builtins only and have no child; their line counter must
  grow instead (see "Paced flood workloads"). The typing and
  scrollback input loops must still be running half a second after they start
  and must reach their deadline.
- **Window geometry and grid.** Each sample's Hyprland geometry is compared with
  the first sample of the same terminal, and its PTY grid must equal the target
  when equalisation is on and must not change after launch. With equalised grids
  only the monitor, its scale and the workspace must match (a position or size
  difference is noted, not fatal); with `PARITY_EQUAL_GRID=0` the whole record
  must match exactly. See "Equal PTY grids".
- **Focus.** Synthetic input is sent only to the window this run spawned. Every
  input-loop iteration (and the pre-warm-up typing) first checks that the
  Hyprland active window is that window, and the loop stops, failing the
  sample, if focus has left it. The loop PID is recorded for cleanup, and the
  loops start only after every counter is armed and every discovery call has
  finished, so the interval contains the whole workload and none of the setup.
- **Renderer identity.** Each Freminal sample's `Active OpenGL renderer` line is
  parsed from `freminal.stdout.log` and saved as `gl-renderer`. A software
  rasteriser (`llvmpipe`, `softpipe`, `swrast`) or a renderer that does not
  contain `PARITY_EXPECTED_RENDERER` (default `AMD Radeon RX 7900 XTX`; the
  value `any-hardware` accepts any non-software renderer) fails the sample.
- **GPU fdinfo.** A terminal process that exposes no `drm-engine-gfx` fdinfo on
  the expected render node fails the sample. Set
  `PARITY_ALLOW_GPU_UNAVAILABLE=1` to record it anyway; `gpu_gfx_ns` is then
  blank, never zero, and `gpu_status` says `unavailable`. `PARITY_GPU_PCI=none`
  takes this path for every sample without probing.
- **Counter sanity.** A `drm-engine-gfx` counter that goes backwards, or a
  terminal GUI thread created during the interval, invalidates the sample.

The sample CSV therefore ends with `gpu_status` and `exited_tids` columns after
`grid_cols`, then the `lines`, `lines_wall_seconds`, `bytes` and `reader_reads`
columns (see "Per-line figures for `throughput`" and "Per-thread CPU and the
reader's read size"); `summarize.py` reads only the columns it needs and ignores
the rest. `environment.txt` records the resolved path and SHA-256 of the Freminal,
WezTerm, Ghostty, `btop`, `htop` and `watch` binaries, the nixpkgs revision, the
GPU PCI address, the grid mode and target, the Freminal `RUST_LOG` filter, and
the expected renderer string. WezTerm and Ghostty stderr go to `wezterm.stderr.log` and
`ghostty.stderr.log` beside each sample (Freminal's already went to
`freminal.stderr.log`; the second Freminal build's does too, in its own run
directory), so a terminal's own diagnostics are kept with the run.

Cleanup runs on every exit path: INT and TERM now exit after cleanup (they
previously resumed the series), one failed kill does not stop the rest, and the
background `sudo perf` collectors and input loops are stopped along with the
terminal process trees. Every launched terminal is owned by its PID and start
time from the instant it is spawned, so an abort while waiting for its window
still tears it down.

### Scheduler and GPU counters

Task-clock, cycles, and instructions use unprivileged `perf stat`; user and
system CPU time come from differenced `/proc/<pid>/stat` ticks. With this host's
`perf_event_paranoid=2`, an unprivileged context-switch event is forced to
user-only and reports zero because the switch occurs in kernel context, so a
separate privileged per-process `perf stat` records context switches. The
measured target is the
mapped terminal GUI process and all of its threads, not descendants: charging
the fixture shell, `btop`, or output generator to the terminal would invalidate
the comparison. Separately tracked shell roots exist only for safe teardown.

The kernel already provides `sched:sched_wakeup`, but this host mounts tracefs
as `root:root` mode `0700`. The driver performs `sudo -v` before opening any
window and runs only the system-wide, terminal-thread-filtered wakeup collector
through `sudo`. It never remounts or changes tracefs permissions, and never
relabels context switches as wakeups.

The wakeup filter and integrity baseline are built from the same thread-list
snapshot after warm-up. Only a thread **created** during the interval
invalidates the sample, because its wakeups were not in the filter. A thread
that exits during the interval was in the filter from the start and its CPU
time folds into the process, so exits do not invalidate the sample; they are
counted in the `exited_tids` CSV column instead. A thread created and
destroyed entirely inside the interval cannot be detected by endpoint
comparison; this is a residual limitation of aggregate `perf stat` filtering
and must be considered if later profiles show dynamic thread creation.

For external GPU comparison, `amdgpu_top --json --process --no-pc` discovers
the discrete Navi 31 device and process DRM clients without enabling GRBM
polling. The metric is the difference in cumulative `drm-engine-gfx` time from
the mapped GUI process's `/proc/<pid>/fdinfo/*` entries, deduplicated by DRM
client id. The GUI process must have an open file descriptor on the expected
discrete-GPU render node. Device-wide utilization is not attributed to one
terminal. If per-process fdinfo is absent or remains below measurable
resolution under an active control, cross-terminal GPU parity is
`INCONCLUSIVE`; Freminal's later asynchronous GL queries still provide internal
attribution but cannot prove peer parity.

### Chrome and total-frame GPU timing

Build with `--features gpu-profiling` (independent of `frame-profiling`). Each
window measures four asynchronous GPU timestamp pairs per painted frame and
logs a flush every 60 completed total-frame samples under the target
`freminal_windowing::gpu_timing`, with the message
`chrome and frame GPU timing flush`. Enable it with
`RUST_LOG=freminal_windowing::gpu_timing=debug`; `run-matrix.sh`
already does. The terminal renderer's own upload and draw timings (Task 125.8)
use the separate target `freminal::gpu_timing`.

| Field | Meaning |
| --- | --- |
| `window_id` | The window that owns the GL context the queries ran on |
| `renderer` | `GL_RENDERER` string, read once at window creation |
| `capability` | `Available` (desktop GL 3.3+ or `GL_ARB_timer_query`) or `Unavailable` (GLES, older GL); `Unavailable` issues no queries and every counter stays zero |
| `chrome_ns_total`, `chrome_sample_count` | Cumulative chrome GPU time: head plus tail. The count is the lower of the head and tail completed counts |
| `band_ns_total`, `band_sample_count` | Cumulative terminal-band GPU time |
| `total_ns_total`, `total_sample_count` | Cumulative whole-frame GPU time |
| `last_latency_frames` | Painted frames between issue and availability for the latest sample |
| `dropped_sample_count` | Samples rejected because the 64-slot ring was full |
| `pending_sample_count` | Samples issued but not yet read back |

All totals are cumulative since window creation; divide by the matching sample
count for a mean. Read them with these rules:

- **Intervals are GPU-timeline elapsed time between two timestamps, not busy
  time.** They include GPU idle gaps: while the CPU is still recording work
  inside a span (for example the terminal callback's vertex rebuild and
  upload during the band), the GPU may wait and that wait is inside the
  interval. A large band value with a small Task 125.8 upload + draw value
  therefore points at CPU-side recording cost inside the band, not GPU
  shading cost.
- **Chrome is head plus tail.** The two spans are measured separately and
  summed; the band between them is excluded.
- **The band is a cross-check, never a subtraction substitute.** Compare it
  with the Task 125.8 `terminal_upload` + `terminal_draw` figures; do not
  derive either one by subtracting from the other, or from the total.
- **The total spans the clear, the texture sets, the three paints, and the
  texture frees.** It excludes the buffer swap, `pre_present_notify`, and any
  compositor or scan-out latency, none of which is GPU execution of the
  frame's own commands.
- **A `FrameDamage::None` frame issues no sample.** It submits no GPU work
  (it still applies egui texture deltas, which are not timed), so it is
  absent from every count and does not advance the latency clock.
- **Latency is per window and in painted frames.** The unit is not window
  frames and not milliseconds. A result is never read on the frame that issued
  it; `last_latency_frames` of `0` is therefore a bug.
- **llvmpipe numbers are never performance evidence.** A software rasteriser
  validates that the lifecycle is correct (samples complete on a later frame,
  nothing leaks, nothing drops); its durations say nothing about a real GPU.
  Findings use real-hardware runs only.

## Clipboard: attribution and manual checklist

freminal owns the clipboard (`freminal-clipboard`; egui-winit's own clipboard is
compiled out). On Wayland it is a guest on winit's own connection, dispatched on
the main thread; everywhere else, and as the Wayland fallback, it is arboard. The
backend is chosen once per process and logged once at `info` as
`clipboard backend chosen`, with `backend = WaylandGuest` or `backend = Arboard`;
the log carries no clipboard content. A settled terminal selection and a settled
selection in a chrome text field both set PRIMARY; a middle click pastes PRIMARY
into the terminal, and into a focused chrome text field (see `DESIGN_DECISIONS.md`,
"PRIMARY Selection").

**Attribution.** What a profile of a Wayland session must show:

- **No `smithay-clipboard` thread**, at any time. The crate is not in the build.
  `ps -T -p <pid> -o comm` must never list one, with one window or several.
- **No clipboard thread alive at idle.** The guest adds no thread and no second
  reader on the display fd. Clipboard threads exist only for the length of a
  transfer: `freminal-clip-send` while another client reads a selection freminal
  owns, `freminal-clip-read` while freminal reads another client's selection.
  Both are short-lived, and both appear in `ps -T` only during a copy or paste
  of a large payload. On the arboard backend on Linux (X11, or the Wayland
  fallback) a read runs on a `freminal-clip-arboard` worker, with a
  `freminal-clip-read` supervisor beside it for at most 2 s. A worker whose
  selection owner never writes cannot be interrupted and stays until the owner
  writes or goes away: at most four such threads may stay (a read over that
  limit is refused at once), and they are the only clipboard threads that may
  outlive a transfer. Any other thread that stays is a bug.
- **The wakeups per second fall against the old per-window worker** (about 6 of 17
  per update was the source-reading estimate; measure it under the spinner and
  btop workloads, on a quiet machine).
- **Under the guest the idle loop waits on `WaitUntil(now + 1 h)`, not `Wait`**,
  so a wake that carries no winit event (another client's paste request) reaches
  `about_to_wait`. That deadline never fires; the wake count at idle is the
  display fd's own events plus anything other clients cause. Another client that
  polls the selection (a clipboard manager, a data-control client) adds wakes that
  are not freminal's own: on the laptop, one reads the CLIPBOARD once a second for
  as long as freminal owns it, and each read is a main-thread iteration plus a
  short-lived send thread. Identify such a reader before attributing idle wakes to
  freminal.

**Manual checklist** (Hyprland, macOS and Windows; GNOME and KDE are deferred
until a session is available and are not release-blocking). Note the
`clipboard backend chosen` line first.

| Check                                                          | Hyprland | macOS | Windows | GNOME    | KDE      |
| -------------------------------------------------------------- | -------- | ----- | ------- | -------- | -------- |
| Copy in freminal, paste in another app, freminal idle          | yes      | yes   | yes     | deferred | deferred |
| Copy in another app, paste in freminal (terminal)              | yes      | yes   | yes     | deferred | deferred |
| Same, in a second window                                       | yes      | yes   | yes     | deferred | deferred |
| Settings-modal text field: copy, cut, paste                    | yes      | yes   | yes     | deferred | deferred |
| OSC 52 write, then paste elsewhere; OSC 52 query reply         | yes      | yes   | yes     | deferred | deferred |
| Large paste (over 1 MiB) completes; a stalled source times out | yes      | n/a   | n/a     | deferred | deferred |
| OSC 52 write while freminal is unfocused, then paste elsewhere | yes      | yes   | yes     | deferred | deferred |
| A copy the compositor rejects (stale serial) is not kept       | n/a      | n/a   | n/a     | deferred | deferred |

- The first row is the one a regression in the idle control flow breaks: with the
  loop idle (no output, no blinking, no pointer motion), the paste in the other
  application must complete at once. `cargo xtask test-wayland` checks the same
  thing against a headless sway.
- The stale-serial row is checked live on sway (wlroots), where a rejected source
  is destroyed and sends `cancelled`, so the copy is dropped either way. GNOME's
  Mutter sends nothing, which is the case the row exists to check.
- The OSC 52 query reply only exists with `[security] allow_clipboard_read =
  true`; with the default it is denied on the PTY thread, in stream order.
- A stalled source (a client that offers a selection and never writes) must give
  up after 2 s and paste nothing, and freminal must keep redrawing while it waits.
- The unfocused-copy row needs `[security] allow_clipboard_write = "all"`: the
  default, `"active_pane"`, drops an OSC 52 write unless the window is focused, by
  design, and logs that at `debug`.
- Copy while no freminal window has keyboard focus (OSC 52 from a background job)
  is refused by the Wayland guest: a compositor accepts a selection only with
  the serial of a recent input event on a focused surface. The copy is then
  made through arboard, which needs no focus where the compositor offers
  data-control (Hyprland, Sway, KWin), so it lands; on GNOME, which has none,
  arboard goes through XWayland's X11 clipboard or fails, and `debug` logs a
  payload-free failure. Arboard backends (X11, macOS, Windows) copy normally.
  Pasting while no freminal window has focus uses the last
  selection freminal knew of, because the compositor sends an unfocused client
  no newer one; a copy made in another application meanwhile is seen on the next
  focus.

**PRIMARY checklist** (Hyprland; GNOME and KDE deferred as above; the last row is
checked on the macOS and Windows machines):

| Check                                                       | Hyprland | GNOME    | KDE      |
| ----------------------------------------------------------- | -------- | -------- | -------- |
| Select in freminal, then `wl-paste --primary` shows it      | yes      | deferred | deferred |
| Select elsewhere, middle-click in freminal pastes it        | yes      | deferred | deferred |
| In tmux or vim (reporting on): middle click goes to the app | yes      | deferred | deferred |
| In tmux or vim: Shift+drag selects, Shift+middle pastes     | yes      | deferred | deferred |
| Middle click on an inactive pane focuses it and pastes      | yes      | deferred | deferred |
| Settings text field (focused): middle click pastes PRIMARY  | yes      | deferred | deferred |
| Both config toggles off: neither happens                    | yes      | deferred | deferred |
| macOS and Windows: middle click does nothing; no error      | n/a      | n/a      | n/a      |

## What this cannot measure

- **Pixels, in the required CI gate.** Task 123 built a pixel-readback
  harness (`.#gl-pixel` dev shell, `pixel_harness.rs`, golden images), but it
  runs on llvmpipe in an advisory weekly workflow, not in the required test
  matrix, and nothing spans egui, the app paint callback and the windowing
  clear (`FUTURE_PLANS.md` B.14). Render-path changes should still prefer
  differential testing (new fast path versus the existing path, asserted
  equal) and add a pixel test where what is drawn changes.
- **Sustained-motion cost under btop.** A pre-124.3b capture found the
  then-current pane-wide `mouse_tracking_active` veto firing on 216 of 217
  checks, but that capture averaged ~8 pointer events/s, so it was not a
  sustained-motion measurement even before the term it named was removed.
  `mouse_tracking_active` is no longer a repaint-forcing term at all (Task
  124.3b: PTY mouse-tracking report delivery is independent of repaint
  scheduling, see 124.3a) — a fresh capture citing it would be measuring
  something that no longer exists.

The pre-124.3b pane-wide pointer-motion vetoes (`has_urls`, a nonzero
scroll offset, `mouse_tracking_active`, the gutter strip) were measured in
subtasks 121.17/124.13 (retired plans; see `DESIGN_DECISIONS.md`, "Damage
Model (Task 124)" / "Pointer motion and PTY mouse reports are separate
axes"). Task 124.3b replaced the `has_urls` and
scroll-offset vetoes with the cell-granular positional terms named in the
table row above; a fresh capture pairing `pointer_repaint_conditions_fired`
with the observed event rate is the correct way to characterize the
post-124.3b suppression rate, not a reuse of the pre-124.3b numbers.
