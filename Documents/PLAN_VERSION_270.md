# PLAN_VERSION_270.md — v0.27.0 "Smoothness"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Find the small hitches and the redraws that change nothing. Every part of this waited for a profile that nobody was going to run.
This version is that profile.

**Tasks 323 and 324 are time-boxed,** and may end with an explanation and no fix. Performance investigations are what has overrun
most: Tasks 121 and 125 took 25 and 41 days.

---

## Task Summary

| #   | Feature                             | Scope           | Status | Depends On |
| --- | ----------------------------------- | --------------- | ------ | ---------- |
| 322 | Pixel Tests on Pull Requests        | Small           | Stub   | None       |
| 323 | Operations Over 1 ms                | Medium          | Stub   | Task 322   |
| 324 | Keystroke Latency and Small Updates | Medium          | Stub   | Task 323   |
| 325 | Redraws That Change Nothing         | Small to Medium | Stub   | Task 322   |

---

## Task 322 — Pixel Tests on Pull Requests

First, because it protects the renderer work after it.

### When the tests run

Was B.87. **Severity: Low** | **Reference: the nixpkgs bump that moved Mesa to 23.1.7**

The GL pixel harness compares each golden against its recorded renderer name before comparing
pixels, so a Mesa or LLVM update invalidates the goldens even when the rendering is unchanged. With
`FREMINAL_REQUIRE_GL` set, as `.github/workflows/gl-pixel.yml` sets it, that mismatch fails loudly —
the gate is not silent. But two gaps remain. `gl-pixel.yml` runs **weekly and advisory, not on pull
requests**, so a bump that changes the renderer name merges green and fails at the next weekly run;
and a local run **without** the variable prints a skip and passes, even inside the `gl-pixel` shell.
The Mesa 23.1.7 bump demonstrated both: its recaptured goldens were byte-identical (0 of 80,000 and
0 of 48,000 pixels differed), so only the `.renderer` sidecars needed rewriting, and nothing on the
pull request would have said so.

**Approach:** two halves, both needed. Run the pixel job on pull requests that touch `flake.lock`,
the renderer or the goldens — that is what catches a bump which genuinely changes pixels (making the
job a _required_ check is a separate decision; the workflow's own header says it must stay advisory
until it has proved stable). And compare pixels **before** checking the renderer name, so identical
pixels pass whatever the name says — that is what stops needless recaptures. Also fix the failure
message, which blames a golden regenerated under the wrong renderer even when the cause is a
toolchain update.

**Rejected, with reasons:** a comparison tolerance (could hide a real regression, and the workflow
comment records that the tolerance is not to be widened), and a "goldens are stale" escape hatch
(recreates a silent gap, and `UPDATE_GOLDEN=1` already covers deliberate updates).

**What makes this larger than it looks:** the harness cannot simply fail everywhere. Real GPUs
legitimately differ — a code comment records 9,648 of 80,000 pixels on a Radeon — and the pre-commit
hook runs these tests, so a developer on real hardware must not be blocked. Setting
`FREMINAL_REQUIRE_GL` in the `gl-pixel` dev shell would close the local gap, but `wayland-test`
shares that environment and would then fail when run without `xvfb-run`.

**Scope:** Small (one workflow trigger, one reordered comparison, one message).

Whether the job becomes a required check is decided after it has been stable for a while. Find the cause of any flake; never widen the
tolerance or add retries.

### How the harness blends

Was B.46. **Severity: Low** | **Reference: Task 225 (cleanup entry 225.C2)**

The `gl-pixel` harness draws opaque frames with blending off (`set_blend_for` in
`freminal/src/gui/renderer/pixel_harness.rs`), but production always enters a pane's paint
callback with blending on (egui_glow's `prepare_painting`: `ONE, ONE_MINUS_SRC_ALPHA` for colour).
Content with fractional alpha (glyph edges, images with alpha, decorations) is therefore checked
under a different blend state than it is drawn with. Task 225 made the harness always set the
blend function, but enabling blending for opaque frames too fails three existing tests (an
image-below-text golden, a Region-versus-Full comparison and a decoration-buffer reuse check),
whose expectations were derived with blending off.

**Approach:** enable blending for every harness frame, then re-derive the affected goldens and
expectations one by one, confirming each new value is what production draws (a translucent and an
opaque window at the same pixel). **Scope:** Small (`pixel_harness.rs` and the three tests' expectations).

The SGR decoration pixel tests (`decoration_pixel_tests` in `pixel_harness.rs`, Task 200 cleanup
entry 200.C4) render at 99 % opacity to get blending on, because with it off a glyph quad
overwrites the frame and circle under its bounding box. Once blending is on for every frame,
return their `plain()` frame to the default opacity.

---

## Task 323 — Operations Over 1 ms

Was B.19. **Severity: Low** | **Reference: Task 156 (maintainer, 2026-12-09)**

Task 156 measured steady per-frame cost; the hitches a user feels are single operations that take
more than 1 ms on the GUI thread or delay the next frame: a width-changing reflow at full
scrollback, a large paste, a font or size change (atlas rebuild and placement rescale), loading a
layout, the first frame of a new tab or pane (GL programs and atlas built lazily), session
restore, opening the Settings window, a big kitty image upload. Profile each (the
`frame-profiling` feature, `perf` with frame-pointer builds as in Task 156), list every one over
1 ms with its cause, and rank them. Task 156's per-phase frame-time breakdown is the starting
point; it found isolated frames of 1.1–2.1 ms under an output flood and one 1.5 ms spinner frame,
each with a different dominant phase. **Scope:** Medium (investigation);
fixes are scheduled per finding into a version, or left here.

---

## Task 324 — Keystroke Latency and Small Updates

The latency is not a gap against every peer: the same measurement that gave WezTerm 0.34 ms and freminal 2.36 ms gave Ghostty
7.4 ms.

Was B.29. **Severity: Low** | **Reference: Task 156 (`DESIGN_DECISIONS.md`, "Steady-Load CPU")**

After Task 156, freminal is below Ghostty on every steady workload except the flood, but still
above WezTerm on small updates: `watch` +11%, a status line +73%, a spinner +66% (4.9 against
2.95 ms/s). Left open when the task closed:

- the egui chrome pass (menu and tab bar) is laid out on every drawn frame, about a quarter of
  the per-frame pass; the earlier chrome cache was deleted in Task 124, so a fresh design is
  needed;
- of the 2.36 ms keystroke latency (WezTerm 0.34 ms), 2.1 ms from the echo's PTY read to the
  frame commit is unattributed;
- the pointer-motion workload (`run-matrix.sh pointer-screen`) was never run against the peers
  (skipped by maintainer ruling); its per-event cost runs with no frame.

**Scope:** Medium (investigation first; each lever gated on the parity harness).

---

## Task 325 — Redraws That Change Nothing

### Render residuals

Was B.11. **Severity: Low** | **Reference: Task 124 post-merge triage (2026-10-08)**

Three residual render costs left after Task 124's damage-model work. Each is small in
absolute terms; they are recorded so they are not lost, and each must be measured before it
is fixed (the Task 121 Group D lesson: four of six candidates were refuted by their own
verification step).

1. **No-change frames cost a full egui run.** Under btop with mouse reporting, the
   maintainer observes ~0.1% (0.2% on a slower laptop) CPU where WezTerm shows none. The
   mouse path itself is already efficient (reports only on cell change; 99.9% of motion
   events schedule no frame). The likely cost, inferred from 124.3's capture, is PTY wakes
   where the TUI rewrote identical cells: 110 of 240 frames ran the full UI (~491 µs) and
   presented `FrameDamage::None`. Candidate fix: when a wake carries no input and the new
   snapshot's row epochs are unchanged, skip the egui run entirely. **First step:** a
   matched btop capture with and without mouse motion to confirm the attribution. This
   applies to every TUI that redraws identical content, not just btop.
2. **`tab_title_changed` forces the whole window `Full`.** A title spinner or progress title
   can fire this at ~10 Hz indefinitely. Bound it to the tab-bar rect. Saves present
   bandwidth more than CPU (the UI still runs).
3. **`text_blink_changed` forces the whole pane `Full`** on every ~167 ms blink tick while
   any blinking text is on screen, including ticks where only the phase that is not on
   screen changed. Cheapest step: report a change only when a phase actually present on
   screen flips; fuller step: bound damage to the rows carrying blinking text (needs a
   per-row signal; today `has_blinking_text` is one whole-snapshot bool).

**Open question on item 1, for activation** (CodeRabbit's review of #848): unchanged row epochs and no input do not mean that
nothing changed. Output from a program can change the tab's title and touch no row. The proposed check would then skip egui and
leave the old title on screen, and item 2 names title changes as a cause of redraws. What else does a wake have to compare before
the run can be skipped?

**Not included, deliberately:** the other BOUNDABLE-WITH-WORK triggers in 124.21 (bell,
kitty animation, scrollbar transitions, overlays, layout, focus) are one-shot, rare, or
interactive-only, and remain `Full`.

**Scope:** Small to Medium, per item.

### The cursor that does not blink

Was B.152. **Severity: Low** | **Reference: Task 262, `262.C8`, 2027-01-01. Measured**

In the focused pane, `effective_cursor_blink_phase` lets the blink phase run whatever the cursor's style, and also when
the cursor is hidden. Each flip, twice a second, counts as a change of the cursor, so its cell is reported as damage.

**It does not wake an idle window.** The scheduler decides separately and correctly (`cursor_blink_wants_repaint`). In 10
simulated seconds of an idle window, a blinking cursor drew 20 frames; a steady one, and a hidden one of either style,
drew 1. The cost falls only on frames drawn for another reason: of 100 such frames in 10 seconds, about 20 presented one
cell where they would have presented nothing.
It can be more than one cell where another part of the window changed in the same frame: what is redrawn is one box round
all the damage, so a needless cell far from the real change enlarges it.

**Approach, not ruled:** hold the phase for a cursor that does not blink or is not shown, by the same test the scheduler
uses, so that the two cannot disagree. **Verification:** a focused pane with a steady cursor, and one with a hidden one,
present nothing across a blink boundary; a blinking one still does. **Scope:** Small.
