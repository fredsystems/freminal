# PLAN_REWIND.md — v0.18.0 "Rewind"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Step back through what a pane showed, including screens that a full-screen program has since overwritten.

**Live rewind only** (maintainer, 2027-01-02): the history of a running pane. Opening a saved recording in the application is not
part of it (`FUTURE_PLANS.md` B.177). It is worth building, but it is not a first: iTerm2's Instant Replay does this, and can
save what it kept.

---

## Task Summary

| #   | Feature                             | Scope  | Status | Depends On     |
| --- | ----------------------------------- | ------ | ------ | -------------- |
| 305 | Screen History                      | Large  | Stub   | None           |
| 306 | A Main Frame Function Tests Can Run | Medium | Stub   | None           |
| 307 | Rewind Overlay                      | Medium | Stub   | Tasks 305, 306 |

---

## Task 305 — Screen History

A bounded history of screen states, kept in memory. The snapshots a running pane publishes already carry the theme, the
resolved colours and the cursor style, so nothing has to be added to the recording format for this.

**Measure its memory first.** No measurement was found. It is due while v0.14.1 is being worked on, before this version is
activated.

---

## Task 306 — A Main Frame Function Tests Can Run

The rewind overlay is one more surface in `App::update`, a function that no test runs. This task comes first for that reason.

Was B.126. **Severity: Medium** | **Reference: Task 83, whole-branch review; the test harness is new in Task 83**

The test harness in `live_window.rs` (`Live`) draws a window frame by frame, terminals included, but it **copies the
order of `App::update` by hand** instead of running it. Every test there inherits that. They exercise the real
functions, joined up by the harness and not by the app.

**A green run there means** that the palette, the lists, the dialogs and the terminals behave when called in the right
order with the right values. **It does not mean the app calls them so.** These faults in `App::update` pass every one of
those tests:

- a sample taken too late (an overlay cover, or which overlays were open as the frame began, read after one has drawn);
- a surface drawn in another place in the order, or not drawn;
- a wrong or stale value passed to `keyboard_owner`, `hold_terminals` or the terminal widget;
- a queued or deferred action applied at another point in the frame, or never.

It also has no pane-border sensors, and drops the answers of the consent prompts. The order had already drifted once: the harness drew command history before the terminal, the reverse of the
app. It was found by reading; no test noticed.

The harness in `window_overlay.rs` sees less still: it draws no terminal, so a green run there says who has the
keyboard, never what reaches the shell.

**The gap is not only the palette's.** `cargo xtask coverage` on 2026-12-30 found 1,396 measured lines in `App::update`
and none run by any test, so what the app passes to the hover-focus check, for one, is untested too. Measured lines are
those the coverage tool counts; comments, blank lines and some others are not among them, so the function is longer.

**Approach:** move the part of `App::update` between the start-of-frame samples and the drawing of the panes into a
function that needs neither a GL context nor a window handle, and have the app and both harnesses call it. Proof that it
worked: move one sample below the draws in that function, and a palette test fails.
**Scope:** Medium.

**Open question, for activation** (CodeRabbit's review of #848, on the approach above): does the new function hold the samples? As
written it starts after them and ends with the drawing of the panes. `App::update` would then still take the samples itself, and the
harnesses would still copy that step. So `App::update` could take a sample too late and no test would fail, which is the first of
the faults listed above. The proof has the same gap: it moves a sample inside a function that holds none.

**`336.C3` is folded into this task** (from Task 336's review, 2027-01-02). Nothing tests the step in `App::update`
that applies a queued layout at the end of a frame. Task 336's tests reach it only by copying that step, which is exactly
the fault described above: the step could be applied at another point in the frame, or never, and every one of those tests
would still pass. It is listed here as a concrete instance rather than fixed on its own, because the harness copying the
app is the thing that has to go.

---

## Task 307 — Rewind Overlay

The overlay that steps through the history Task 305 keeps. It is a surface that takes keys, so
`freminal-modal-input-suppression` applies. Its changes to what is drawn come under `freminal-damage-model`.

---

## Owed at activation: three rulings

None is settled. Two have a recommendation.

- **Privacy. Recommended: memory only, never on disk, and erased by Clear Scrollback.** Rewind would otherwise keep exactly what
  the user ran `clear` to remove, secrets included.
- **Cost. Recommended: shrink the history, or drop the version, if the measured memory is bad.**
- **What the history stores: bytes or screen states.** Task 305 says "screen states", and that is not a ruling. The choice decides for
  good whether freminal can ever record what came before the user started a recording. Read `FUTURE_PLANS.md` B.189 first.
