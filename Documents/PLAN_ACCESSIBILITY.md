# PLAN_ACCESSIBILITY.md — v0.24.0 "Accessibility"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Let people use freminal with a screen reader, and without a mouse. **Accessibility is not optional:** these tasks are a
non-negotiable, not a nice-to-have.

---

## Task Summary

| #   | Feature                                | Scope  | Status | Depends On |
| --- | -------------------------------------- | ------ | ------ | ---------- |
| 89a | Connect the Accessibility Tree         | Medium | Stub   | None       |
| 89b | Expose Commands, Output and Exit Codes | Medium | Stub   | Task 89a   |
| 316 | A Keyboard Way Into the Menus          | Medium | Stub   | None       |

---

## Task 89a — Connect the Accessibility Tree

AT-SPI on Linux and NSAccessibility on macOS so screen readers can surface terminal
content to blind and low-vision users; Windows UI Automation if scope allows. None of the
GPU-accelerated terminals do this well today — a modest investment is a genuine
differentiator and an inclusivity win.

Accessible names already wait for this task. The chrome gives egui a name for the tab close button
("Close tab"), the broadcast label and the count badge. Nothing reads them today, because
freminal does not enable AccessKit or pass egui's accessibility tree to the system. Tests check the
names in that tree, so connecting it should be enough to expose them; confirm with a real screen
reader, since none has ever read them.

---

## Task 89b — Expose Commands, Output and Exit Codes

Give a screen reader the terminal's content in the units a user thinks in: a command, what it printed, and how it ended.

---

## Task 316 — A Keyboard Way Into the Menus

Was B.106. **Severity: Medium** (every feature should work without a mouse) | **Reference: `R78.26`**

No key action opens the menu bar or the menu of all tabs. While no menu or dialog is open, the active pane
takes the focus on every frame and keeps Tab for the program in it, so egui's own focus never reaches the
window's bars. Many menu entries have a key action of their own; some, such as Keybindings and About in the
Help menu, do not.

**A second fault waits behind it, in a window with tab groups:** Tab does not get past the first visible
group label (chip). `show_group_chip` in `menu.rs` registers the chip twice in a frame under one egui id:
first the frame it paints, which cannot take the focus, then `.interact(sense)`, which can. egui takes the
focus from a widget that is registered as unable to hold it (`Memory::ignore_focus`), so the chip gets the
focus, loses it in the next frame, and Tab starts again from the first widget. Everything drawn after that
chip is cut off from Tab: the tabs behind it, the `+` button and the menu of all tabs. Shift+Tab still
reaches that menu from the other end. It shows only once a menu has been opened with the mouse, and it
arrived with the chips in Task 180 (v0.13.4).

**What was measured:** in a test over the real tab bar, with the chip's clickable part given an id of its
own, Tab passed through the chip and every entry of the menu. The state before that change was not measured
again for this entry: it rests on an earlier test run in which Tab never reached the menu, and on egui's
source. The application itself was not tried.

**Approach:** first the chip: `ui.interact` with its own id over the painted rect, about three lines, as
`item_row` in `chrome_paint/row.rs` does. Then a key action that opens the menu bar and one that opens the menu of
all tabs, with the focus on the first entry, arrows to move, Escape to return to the terminal, and a decision
on what they do when the bar is hidden. Give the entries without a key action one, or accept that the menu is
their only route. Tests: Tab visits every widget of a bar with groups; each menu opened by key can be used
and left without a mouse.
**Scope:** Medium; the chip alone is Trivial.

---

## Open questions for Tasks 89a and 89b

Decide at activation: which surfaces are exposed (live region for new
output, focusable cells, menu chrome); performance cost of continuous emission; testing
with NVDA, JAWS, VoiceOver, Orca.
