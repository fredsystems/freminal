# PLAN_PANES_AND_WINDOWS.md — v0.30.0 "Panes and Windows"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Handle panes and windows with the mouse: reliable dividers, dragging a pane to another place, and moving a tab to another window.

---

## Task Summary

| #   | Feature                              | Scope           | Status | Depends On |
| --- | ------------------------------------ | --------------- | ------ | ---------- |
| 326 | Divider Faults                       | Small to Medium | Stub   | None       |
| 327 | Drag Panes With the Mouse            | Medium          | Stub   | Task 326   |
| 328 | Move Tabs and Groups Between Windows | Medium          | Stub   | None       |

---

## Task 326 — Divider Faults

First, because Task 327 builds on this code. The first two are one design, not two.

### A drag that stops when a program exits (B.123)

Was B.123. **Severity: Low (rare; releasing and pressing again recovers)** | **Reference: Task 265 (`265.C10`, `R265.32`);
the numbering is older than Task 265. From reading the code, not tried**

**Identity versus position, one level down.** Task 265 made a drag name its split by the panes on each side
(`R265.23`, `SplitMembers`), so an exiting program no longer confuses which split is resized. The invisible drag
sensors are still numbered by their place in the list of dividers (`pane_border_sensor` with `border_idx`, in
`app_impl.rs`), and egui knows a drag by that number. This was left out on purpose, not missed: it is the same on
older versions, and it fails safe.

**What happens.** When a program exits during a drag and takes a divider earlier in the list with it, the later
ones move up one number. If the dragged divider was the last, its number is gone and it stops moving. egui keeps the
drag alive all the same, so it resumes if a sensor with that number comes back before the release. If the dragged
divider was not the last, its number now belongs to the next one, and the drag goes on. Either way the wrong
split is never resized, because the split is looked up by its panes; the pointer may show the other divider's
arrow.

**Related, both older than Task 265:**

- A drag keeps the size its split had when it began (`parent_extent`). If an exit makes the split larger, the
  divider no longer keeps pace with the pointer until the next drag.
- Escape ends a drag while the button is still down, because egui reports `drag_stopped` for it. The pane under
  the pointer is then focused, as on a release, and the held button is no longer kept from the terminals.

**Approach:** give each sensor an id that stays with its split while panes exit. The first pane of each side is
not enough, since it changes when that pane exits; the dragged divider can keep the id it started with, found
through `SplitMembers`. Read the size from the current layout at each step. Tests: with real egui frames, close
the pane that owns an earlier divider while the last one is dragged.
**Scope:** Small.

### Every divider named on every frame (B.125)

Was B.125. **Severity: Low (cost only)** | **Reference: Task 265 (265.2, `R265.23`, `R265.34`)**

**What the code does.** `PaneNode::split_borders` names each divider's split by the first pane of each side
(`SplitId`), and so walks down both sides of every split. A frame with several panes and none zoomed calls it
once to draw the dividers and, unless something holds the terminals back, once more for the drag sensors. The
name is read in one place: when a drag starts, to collect the panes of each side (`PaneTree::split_members`).
Before Task 265 one side was named, for the same purpose.

**Measured cost.** Callgrind, `280ae43a` against `a0d66c7d`: freminal's own code runs 13 more instructions per
call with 2 panes, 48 with 4, 127 with 8 and 294 with 16, whichever pane is active. For the whole call that is
+5.7% with 4 panes and up to +9.9% with 16, over the +5% at which a change is fixed or escalated. The full
table was in Task 265's plan, now in git history.

**Approach:** leave the names out of `SplitBorder`, and find the dragged split when the drag starts, by its place
in that frame's list of dividers. That should cost less than before Task 265, since neither side would be walked.

**Why it was not done at the end of Task 265:** together with B.123 it is one design, not two. Both decide how a
divider is known, and when: B.123 asks for a sensor id that stays with its split while panes exit, and that may
need a name on every frame, which is what this entry removes. A place in the list is safe only within the frame
that made it. A drag already remembers its panes and its split's size from its start, and the size is one of
B.123's faults, so nothing more should be remembered there without answering B.123.
**Scope:** Small, together with B.123.

### One press, two effects (B.138)

Was B.138. **Severity: Low** | **Reference: Task 96, `R96.27`. Older than Task 96. Measured in a real egui context**

A press in a pane's command gutter within 3 points of a divider's centre goes to both: the divider starts a
resize, and the gutter acts on the press too. The gutter reads the raw press by position
(`freminal/src/gui/terminal/widget.rs`) and does not ask whether a divider has it. It happens beside a vertical
divider and below a horizontal one.

**The family:** a divider and another interactive element overlap, and each decides on its own who has the
press. There are two known cases, and they differ in how they go wrong:

- **The gutter:** both act, within the divider's own sensor. egui's extra reach plays no part, because the
  gutter senses clicks.
- **A pane title bar, before `96.C8`:** the divider alone acted, over 7.5 points of the bar, because egui widens
  a sensor by 5 points where nothing else senses a press.

A new element beside a divider should be checked for both.

**Approach:** the gutter ignores a press inside a divider's sensor. Verify with presses at literal distances
from both kinds of divider. **Scope:** Small.

---

## Task 327 — Drag Panes With the Mouse

Was B.142. **Severity: Low** | **Reference: issue #750 (second idea), `R265.2`, Task 96. From reading the code, not run**

Issue #750 asked for two ways to rearrange a tab's panes: more keyboard shortcuts, and dragging a pane with the
mouse. Task 265 built the keyboard half and `R265.2` deferred the mouse half to "a separate entry, triggered by
Task 96" — this is that entry, written after Task 96 shipped the pane title bar.

**It adds convenience, not reach.** A model of the split tree searched every arrangement of two, three and four
named panes: the four moves plus Stack Pane with Neighbor reach all 4, all 36 and all 528 of them (Task 265
recon). So nothing is unreachable from the keyboard, and a drag would be a faster way to do what can already be
done — which is why it is Low and why the keyboard half shipped alone.

**What it would need, and the hazards already known:**

- **A grab handle.** The pane title bar is the obvious one, and it is deliberately read-only today except that a
  click focuses its pane (`R96.4`). A bar that is both a click target and a drag source needs the press
  disambiguated, and `never` is a supported value of the title-bar option (`R96.1`), so a tab with no bars needs
  either another handle or no drag at all.
- **Drop targets and their feedback.** A drag has to say where the pane will land — swap with the pane under the
  pointer, or take a side of it and make a split. The keyboard moves answer this with geometry one level deep
  (`R265.6`); a pointer can name a half or a quarter of a pane instead, which is a different model, not the same
  one with a mouse.
- **Two live defects in the drag machinery.** Task 326: B.123 (a divider drag can stop when a program exits, because drag
  sensors are numbered by position) and B.138 (one press both resizes a pane and acts on the command gutter) are
  both in the code a pane drag would build on. Fixing or accounting for them comes first.
- **Sizes.** `R265.7` keeps sizes with the slot so a move back is an exact undo, and `R265.8` makes a new split
  even. A drag should follow both, so that dragging a pane out and back leaves the tab as it was.

**Decide:** whether a drag swaps or splits, and whether a pane can be dragged to another tab or window, which is
a larger question that meets Task 328.
**Scope:** Medium (hit
testing, drag state, drop feedback, damage, tests from synthetic pointer events, docs, changelog).

---

## Task 328 — Move Tabs and Groups Between Windows

**The menu route only.** Dragging a tab out of the strip is not included.

Was B.63. **Severity: Low** | **Reference: Task 180 (ruling R180.10)**

Tabs and tab groups belong to one window. Freminal has no way to move a tab, or a whole group,
to another window or out into a new one; browsers offer both, from a tab's or group's menu and by
dragging out of the strip. Task 180 ruled groups per window and left this out.

**Approach:** a "Move Tab to Window" / "Move Group to Window" menu entry (and a "New Window"
target) that hands the `Tab` values `TabManager::close_tab` already returns to the target
window's manager, with the group recreated there under the same name and colour. The panes'
PTY threads and snapshot handles move with their `Tab`; hidden-tab sizing and the window's chrome
samples must pick them up on the target's next frame. Dragging a tab out of the strip is a second
step: it needs a cross-window drag the windowing layer does not offer today. **Scope:** Medium (the menu
path); Large with drag-out.

**Open question, for activation** (CodeRabbit's review of #848, on handing the `Tab` over unchanged): what in a `Tab` still belongs
to the window it came from? The review names two things:

- **The renderer's state** (`freminal/src/gui/terminal/widget.rs:1588-1629`). A pane would go on drawing with the GPU state of the
  old window.
- **Where the PTY thread sends a repaint** (`freminal/src/gui/pty.rs:2556` and `2693-2701`). Output would go on waking the old
  window and not the new one.

**What was checked** (2027-01-02, by reading those lines only): `RenderState` does hold the window's `window_post` and a queue for
retired GL objects cloned from it. The repaint handle is a `OnceLock` holding one `WindowId`, which can be set only once. **What was
not checked:** the two effects themselves, whether windows share GL objects, and whether anything else ties a pane to its window.
