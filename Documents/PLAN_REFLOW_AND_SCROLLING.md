# PLAN_REFLOW_AND_SCROLLING.md — v0.25.0 "Reflow and Scrolling"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Resizing and scrolling should not lose or misplace what was printed. Each of these was deferred as a rare case. Together they are
one subject.

**Four tasks is accepted for this version** (maintainer, 2027-01-02), although none is plainly Small. **If it overflows, drop
Task 318.** Nothing depends on it, and it waits for a design decision with no peer to copy: kitty has no double-size lines and
xterm does not reflow.

---

## Task Summary

| #   | Feature                            | Scope           | Status | Depends On |
| --- | ---------------------------------- | --------------- | ------ | ---------- |
| 317 | Narrowing a Pane Keeps Its History | Medium          | Stub   | None       |
| 318 | Double-Size Lines Survive a Resize | Small to Medium | Stub   | Task 317   |
| 319 | Sized Text Survives a Narrowing    | Small to Medium | Stub   | Task 317   |
| 320 | Marks Move With Their Text         | Medium          | Stub   | None       |

---

## Task 317 — Narrowing a Pane Keeps Its History

**Placed here by decision, not as a waiting defect.** It is a Medium defect, and no user has reported it. Its fix is an undecided
design, too large to share a patch. Since it has a version, it does not count as a reason to run a patch before then.

Was B.100. **Severity: Medium** | **Reference: Task 81 (cleanup entry 81.C26)**

**History.** A narrow pane wraps each long line into many rows, and every row counts against the scrollback limit. Rows
over the limit are dropped, oldest first, and widening the pane does not bring them back. Measured with 5,000
lines of 44 characters and the default limit of 10,000 rows, taken from 80 columns to a narrow width and back:

| Narrow width | Lines left of 5,000 |
| ------------ | ------------------- |
| 1 column     | 228                 |
| 2 columns    | 456                 |
| 10 columns   | 2,005               |

**Enlarged text.** A text sizing block (OSC 66) that is wider than the pane is blanked in the reflow. A
character at three times the size is lost at 2 columns and survives at 3 (reproduced).

**Why a bigger minimum is not the fix.** Resizes now stop at 2 columns, enough for an ordinary wide character
and no more. The history loss follows from the row count at any width. A block can be up to 49 columns wide
(scale 7, width 7), so a minimum that kept every block would be wider than many real panes. The fix has to be
to stop dropping text.
Nested splits can leave a pane this narrow in a window of ordinary size (shown by a test of the layout code).

**Approach, undecided:** count whole lines and not rows against the limit, or put off dropping rows after a
narrowing until new output arrives. Both raise the memory a narrow pane may hold, so either needs a bound.
Keep a block that does not fit in the stored row and leave it undrawn, rather than blank it.
**Scope:** Medium.

---

## Task 318 — Double-Size Lines Survive a Resize

Was B.67. **Severity: Low** | **Reference: Task 220 (cleanup entry 220.C4)**

Make a line double width (`ESC # 6`) or double height (`ESC # 3` / `ESC # 4`), then resize the
window so the column count changes (or switch columns with `?3`): every double-size line, on
screen and in the scrollback, is drawn single size afterwards. The reflow in `Buffer::set_size`
rebuilds the rows and never carries `line_width`. A resize that keeps the width keeps the sizes.
xterm does not reflow, so its line attributes survive a resize.

**Approach:** decide how a double-size line reflows. Either keep it as its own unwrapped
logical line at half the width (its cells past half the new width are lost, as when a line is
made double), or carry the attribute to the first rebuilt row of its logical line. kitty has no
double-size lines and xterm does not reflow, so neither breaks the tie: this is a design
decision. Anything that keys on line width across a reflow (the halved wrap column, block
scale limits, `ReflowRemap`) must agree. **Verification:** a narrowing and a widening resize
keep a double line double, on screen and in the scrollback. **Scope:** Small to medium
(`freminal-buffer` reflow).

---

## Task 319 — Sized Text Survives a Narrowing

Was B.55. **Severity: Low** | **Reference: Task 143 (cleanup entry 143.C2)**

Reproduction, with no DECCARA involved: a 10×5 screen; row 0 is `ab`, a 2×2 text-sizing block
(scale 2, width 1) at columns 2–3, then `cd`; row 1 is `ef` plus the block's lower row. Set a
red background, move the cursor to column 6 of row 0 and send ECH 4, so row 0 stores 10 cells.
Resize to 8 columns: the block's cells go blank. Without the erase, the block survives.

**Cause:** row 0 is wider than the new width, so the reflow splits it and inserts a
continuation row, which lands between the block's two rows. The resize rule then blanks the
block because it is no longer kept whole (documented at the top of `multicell/resize.rs`).

**Approach:** in `multicell/resize.rs`, or in how trailing coloured blanks are rewrapped
(whether blanks past the new width may be dropped, or carried without splitting a block's
rows); check kitty's rewrap of trailing coloured blanks for behaviour. DECCARA's rectangle
mode stores blanks out to the rectangle's right edge, so it makes this easier to hit.
**Verification:** the reproduction keeps its block through the narrowing. **Scope:** Small to
medium (`freminal-buffer` reflow).

---

## Task 320 — Marks Move With Their Text

Two halves of one fault: the text moves and what describes it stays behind.

### Prompt marks and command blocks

Was B.65. **Severity: Low** | **Reference: Task 142 (cleanup entry 142.C7)**

SD, RI at the top margin, IL, DL, and a line feed or IND in a region that does not adjoin the
scrollback rotate the region's rows in place (`freminal-buffer/src/buffer/scroll.rs`,
`lines.rs`) and record no `ReflowRemap`. Prompt marks and command blocks are held by row number,
so after such a scroll they name whatever text rotated under them, and the GUI's anchors are not
told either. Task 142's splices (the scrollback save and unscroll's restore) record their
renumbering; unscroll's blank-line tail is plain SD and shares this deficiency.

**Approach:** record a rotation as splice stages (remove the rows leaving at one edge, insert the
blank rows at the other) through the existing remap path, so marks, blocks and GUI anchors follow
the text; check the cost against `bench_region_scroll` and the callgrind region modes.
**Scope:** Medium (the rotating paths, remap recording,
tests per scroll kind).

### Wrap marks

Was B.90. **Severity: Low** | **Reference: Task 263 (cleanup entry 263.C1)**

Found by Task 263's branch review; older than that task.

IL, DL and a scroll inside a region keep the mark that says the region's top row continues the row above it.
When an unrelated line lands on that row, the two join on widening, and in line selection and copy: at 10
columns, `abcdefghijklm`, `two`, then deleting the second row gives `abcdefghijtwo`.

- **Impact:** programs that delete, insert or scroll lines directly below a wrapped line. Cosmetic until a
  resize, a copy or a line selection.
- **Peers:** xterm keeps the flag and does not reflow. Ghostty resets it because it reflows
  (`Terminal.zig`, `rowClearWrap`), and its comment says VTE and iTerm2 do the same.
- **Decision needed:** depart from xterm, as `R263.1` did for EL 2. `?45` changes with it.
- **Approach:** end the wrap into the region's top row in place of `Buffer::restore_slot_join`, and decide the
  row below the region's bottom the same way. A scroll of the whole screen must not split a line that
  continues into the scrollback.
- **Verification:** reflow tests for IL, DL, SU, SD and region line feeds, and `multicell_ops` replayed.

**Scope:** Small to Medium.

The same fault inside left and right margins is `FUTURE_PLANS.md` B.113, which stays deferred.
