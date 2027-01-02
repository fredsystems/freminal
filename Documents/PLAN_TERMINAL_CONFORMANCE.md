# PLAN_TERMINAL_CONFORMANCE.md — v0.33.0 "Terminal Conformance"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

The VT420 rectangle commands, images that start above the first row, and two small differences from xterm.

**This is the weakest version planned here: nobody has asked for any of it.** If the plan has to be shorter, cut this one first.

---

## Task Summary

| #   | Feature                       | Scope           | Status | Depends On |
| --- | ----------------------------- | --------------- | ------ | ---------- |
| 331 | The VT420 Rectangle Commands  | Medium          | Stub   | None       |
| 332 | Images That Start Above Row 0 | Medium          | Stub   | None       |
| 333 | Two Differences From xterm    | Small to Medium | Stub   | None       |

---

## Task 331 — The VT420 Rectangle Commands

Was B.54. **Severity: Low** | **Reference: Task 143 (cleanup entry 143.C1)**

DA1 feature 28 ("rectangular editing" in xterm's control sequences) means the whole VT420
rectangle set: DECCRA (`CSI … $ v`), DECERA (`$ z`), DECFRA (`$ x`), DECSERA (`$ {`), DECCARA,
DECRARA (`$ t`) and DECSACE. freminal implements DECCARA and DECSACE only, so 28 is not advertised; a capability answer must be
truthful.

**28 stays unadvertised until the whole set is implemented, DECRARA included.** DECRARA is not in this task as it stands.

**Approach:** reuse DECCARA's rectangle resolution (origin mode, margins, clamping) and its
extent walker. DECFRA and DECERA follow xterm's `ScrnFillRectangle` / `ScrnWipeRectangle`,
including the wide-glyph repair at the rectangle's edges; DECSERA honours DECSCA. Add 28 to the
DA1 reply and its pinned tests only if DECRARA is taken in and every command of the set works. **Scope:** Medium (buffer, parser, docs, fuzzing).

**To settle first: is DECRARA taken in?** If not, the other commands can still be added, and the DA1 reply does not change.

**Also to settle first:** DECSERA is meant to honour DECSCA, which is not planned, because a cell has no bit for protected text. One of
the two has to change. The notes under `docs/vt/` for both say so.

---

## Task 332 — Images That Start Above Row 0

Was B.76. **Severity: Low** | **Reference: Task 253 (ruling R253.1, 2026-12-24)**

A placement's origin is a `RowNumber`. The primary screen's numbers start at 0 and the alternate
screen's at `RowNumber::ALTERNATE_BASE`, and `RowNumber::checked_offset` refuses to go below
either. kitty's image rows can be negative, so it keeps an image whose top lies above the first
line the terminal ever had. freminal cannot, and three places handle that case differently, each
documented in `KITTY_PROTOCOL_REFERENCE.md` as a difference from kitty. Unscroll exists only on
the primary screen; reflow and placement hit the limit on both screens:

- **Unscroll** (`Buffer::remap_placements_by_screen` in `freminal-buffer/src/buffer/images.rs`):
  an image straddling the window's top (or wholly below the region) keeps its screen rows by
  moving its origin up by the rows the unscroll restored. When that origin would be before row 0
  the image is removed, although part of it was on screen. Found by the `multicell_ops` fuzz
  target (`fuzz/regressions/multicell_ops/placement_straddling_window_top_origin_before_row_0`).
- **Reflow** (`Buffer::remap_placements`, same file): a placement whose origin, moved back up
  from the first row it still shows, would be before row 0 is removed.
- **Placement** (`Buffer::make_room_for_inline_image`, same file): an image taller than the room
  in a scroll region is aligned to the bottom margin, but when its top row would be before row 0
  it is placed at the region's top row instead and cut at the bottom, so its top part shows
  rather than its bottom part.

**Approach (design open):** make such an origin representable, so all three keep the image where
kitty does. Two candidates: a source-row offset on the placement (the origin stays at row 0 and
the first rows of the image are skipped when drawn; it interacts with the row clip, the pixel
conversion of the clip on a cell-size change, deletes by geometry and damage; it covers both
screens at once), or namespaces that do not start at their first row (a large base for the
primary screen and headroom above `ALTERNATE_BASE` for the alternate one, so an origin can go
below the first row ever numbered on either; it touches every place that assumes the primary
screen starts at `RowNumber::ZERO` or the alternate at `ALTERNATE_BASE`, and the two must stay
disjoint). Decide at activation. The oracle in
`fuzz/src/multicell_ops/row_holders.rs` excuses the unscroll removal only when the moved origin
cannot be numbered; that excuse goes when this lands. **Scope:**
Medium (the placement model, its three users, renderer and damage, tests for each site).

---

## Task 333 — Two Differences From xterm

### An unknown SGR colour type

Was B.68. **Severity: Low** | **Reference: Task 143 (cleanup entry 143.C9)**

freminal's `CSI m` stops at an unknown extended colour type: `CSI 1;38;9;4 m` applies bold and
drops the trailing underline (`handle_semicolon_color` / `handle_colon_color` return
`SgrFlow::Stop`, `freminal-terminal-emulator/src/ansi_components/csi_commands/sgr.rs`). xterm
415 consumes only the `38`/`48` and its type value and carries on: in `parse_extended_colors`
(`charproc.c`), an unknown type gives `need = 0`, so `next` is the type's own index, and the
SGR loop's `++item` resumes after it; the colon form consumes the code's sub-parameters.

**Approach:** switch `CSI m` to the skip mode DECCARA already uses: the SGR parser takes a
named mode for an unknown colour type (stop the sequence, or skip only the colour), so the
change is one line at `CSI m`'s call plus its tests (`sgr_unknown_color_type_drops_rest_of_sequence`,
`csi_unknown_colour_type_emits_nothing_and_drops_rest` invert), the `sgr` VT entry and a
changelog fragment. **Scope:** Small.

### Two mouse buttons held at once

Was B.77. **Severity: Low** | **Reference: Task 243 (cleanup entry 243.C7)**

The window keeps one held press (`PerWindowState::held_pointer_button`, a single `HeldPress`):
the last button pressed wins, and releasing it while an earlier button is still down sets the
state to "nothing held". Motion is then reported as a hover (`CSI < 35`) although a button is
down. xterm keeps a mask of held buttons and reports a drag of the lowest one
(`EditorButton`, `FirstBitN(screen->mouse_button)` in `button.c`), so a left+right chord whose
right button comes up first still drags as button 1 (`CSI < 32`). **Approach:** make the held
state a per-button set, each with its own press origin and Shift state, and report the lowest
held button whose press the pane reported. **Scope:** Small to medium (the held
state, its two readers, `next_held_pointer_button` tests).
