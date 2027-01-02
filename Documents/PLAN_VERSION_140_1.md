# PLAN_VERSION_140_1.md — v0.14.1 "Patch"

> **STATUS: ACTIVATED 2027-01-02.** Tasks 301 and 334 are complete and on `main`. Every other item has a task number, and the
> approaches that were marked "not ruled" are ruled below. **Each task's own subtasks are written by its lead when it starts**,
> against the code as it then is — the same model v0.14.0 used. This document carries the version-level breakdown, the rulings and
> the order; it does not carry per-task subtasks.

## Goal

Fix the most serious defects that v0.14.0 left or found: running work that is lost without a question, secrets in a log, input
that reaches or misses the wrong control, and a test that can stop a release.

Patch versions repeat until the defects waiting from v0.14.0 are gone, and only then does v0.17.0 start
(`freminal-version-cadence`). The items keep their `FUTURE_PLANS.md` entry numbers here. An item gets a task number when the
version is activated.

**The version is over the usual size by count:** ten items besides Tasks 301 and 334, where the budget is about three planned tasks. All but
Task 295 and Task 343 have a known place in the code, and most are Small. A patch collects small defects, so it holds more items than a
minor holds features. That does not give it more days: the limit is the same 2–3.

**Activation kept all ten** (maintainer, 2027-01-02). The pre-decided overflow — Tasks 341 and 342 to v0.14.2 — was **not taken**, and
stands as the relief if the version runs long. The reasons for keeping them: seven are Small with a known place in the code, Tasks 337
and 340 are already reproduced so their diagnosis is spent, Task 342 is already ruled, Task 343's failing log is recovered (below), and
the set parallelises unusually well across disjoint files. **The risk is not the count.** It is Task 295, whose scope is Unknown because
it is an audit; if anything overruns, that is what will.

**Due in the same days, and not part of the patch:** the measurement of what a screen history costs in memory (Task 305), which
decides the size of v0.18.0.

---

## Task Summary

Every item was allocated a task number at activation. The `Was` column is the `FUTURE_PLANS.md` entry it came from, kept because
the reference appears in earlier cleanup entries and rulings.

| #   | Was   | Item                                          | Scope           | Status   | Depends On |
| --- | ----- | --------------------------------------------- | --------------- | -------- | ---------- |
| 301 | —     | Block compression on captured output          | —               | Complete | Task 280   |
| 334 | —     | Compressed scrollback uses less memory        | —               | Complete | Task 301   |
| 335 | B.111 | Environment values in the Windows log         | Small           | Planned  | None       |
| 336 | B.107 | Loading a layout ends running commands        | Small to Medium | Planned  | None       |
| 295 | —     | Settings controls behind the close prompt     | Unknown         | Planned  | None       |
| 337 | B.139 | The keypad does nothing in text fields        | Small to Medium | Planned  | None       |
| 338 | B.157 | With a shader, the terminal is 8 points off   | Small           | Planned  | None       |
| 339 | B.158 | Translucent pane blended twice under a shader | Small           | Planned  | Task 338   |
| 340 | B.168 | A cut-off wrapped URL links elsewhere         | Small           | Planned  | None       |
| 341 | B.167 | A link's tooltip shows the whole address      | Small           | Planned  | None       |
| 342 | B.169 | `CSI 3 J` leaves part of a sized-text block   | Small           | Planned  | None       |
| 343 | B.175 | A menu test fails sometimes on macOS          | Small to Medium | Planned  | None       |
| 350 | —     | The backlog says where each entry stands      | Small to Medium | Planned  | None       |

---

## Task 301 — Block Compression on Captured Output

Complete. The benchmark of block compression measures captured terminal output, and says which range of block sizes it measured.
What it found is in `DESIGN_DECISIONS.md`, "Block-compression benchmarks measure captured output (Task 301)". The benchmarks it
found with wrong counts and did not fix are `FUTURE_PLANS.md` B.186.

---

## Task 334 — Compressed Scrollback Uses Less Memory

Complete. `lz4_flex` is at 1.0.1. On captured output it compresses and decompresses faster than the version held, and full blocks come
out about 20% smaller — **8 to 9 bytes a row, about 90 KB per 10,000 lines in each pane**, which is the honest absolute figure behind
that ratio. Smaller blocks save less, and a block of one row is slightly larger. This reverses the decision of #815, which rested on
the measurement that Task 301 corrected. `DESIGN_DECISIONS.md` records what was found instead, including the accepted exception to
the 5% benchmark gate for two dense synthetic compression rows.

---

## Task 335 (B.111) — `portable-pty` Writes the User's Environment Values to the Log

**Severity: High (secrets in a log)** | **Reference: `78.C20`; found by reading, not run on Windows**

**On Windows, with the log at trace level, `get_base_env` (`portable-pty/src/cmdbuilder.rs`) logs the name and
the value of nearly every environment variable in the system's and the user's Windows settings** (`adding SYS
env`, `adding USER env`; only `Path` and the system's `USERNAME` are skipped). People keep access tokens and
passwords there. A log at that level is what a user turns on to report a bug and then attaches to a public
issue. None of these variables needs to have anything to do with freminal.

The same file has a smaller case on Linux and macOS: `CommandBuilder::get_shell` warns with the value of `SHELL`,
which a pane's `env` can set, when it is not executable. That is the path of a program, and rarely more.

**Approach:** log the names only, never a value, which is the rule everywhere else in freminal. For `SHELL`, say
that it does not name an executable file. Look through the rest of the crate, and `filedescriptor`, for other
values while there. The crate is vendored, so `freminal-vendored-crates` applies: a version bump, a numbered
`vendored.md` entry, and the workspace lints with no `#[allow]`. The change needs a changelog fragment for
Windows. Tests: capture the log with a marker value and assert that it is absent; the Windows half needs the
registry reading apart from what is logged, or a test on the Windows CI job.
**Scope:** Small.

---

## Task 336 (B.107) — Loading a Layout Ends Running Commands Without Asking

**Severity: High** (loses running work) | **Reference: `R78.26`**

**This is a defect.** Closing a pane, a tab or a window that has a running command asks first, by default
(`[close_guard] enabled`). Loading a layout replaces every tab of the window without that check
(`apply_layout_to_window` in `layout_ops.rs` assigns the new tabs over the old ones), both from the Layouts
menu and from the layout picker. Whatever was running in the window is ended, and nothing asks at any point.
Found by reading; not tried in the application. The documentation says "no confirmation", which describes
the tabs being replaced but not that running commands are lost.

**Approach:** use the existing check and its settings, as a window close does: gather the running commands of
the window, and if there are any, ask with the existing close prompt, naming them, before the layout is
applied. Both routes go through `queue_layout_load`, so one place can cover them. **Do not ask on every
load:** a window with nothing running loads as it does now. The startup layout and a restored session replace
nothing and must never ask.

**`R107.1` (maintainer, 2027-01-02): the prompt holds the layout parsed when it opened.** Read and parse the
layout *before* asking, keep that, and apply exactly it when the answer is Yes. The user is answering about a
specific thing they asked to load, so applying a different one would be wrong even if the file on disk is newer.
It also means an edit that makes the file invalid mid-prompt cannot turn a confirmed load into a failure after
the running commands were already agreed to be ended. Re-reading on answer, and re-asking on change, were both
declined.
Update `docs/layouts.md`, which says "no confirmation" twice, and the `[close_guard]` documentation. Tests:
each route with and without a running command, with the guard off, and with the prompt declined, which must
leave every tab as it was.
**Scope:** Small to Medium.

---

## Task 295 — Settings Controls Behind the Close Prompt

When the Settings window is closed with unsaved changes, it asks what to do with them. Most of the window's controls
still act while it asks, and what they change is saved if the answer is Save. This task is the audit: which controls a
prompt should stop, and how all of them are stopped in one place.

What is known:

- **The Presets buttons are fixed, in v0.14.0** (subtask 262.9, `R262.17`). Delete behind the prompt, then Save, removed
  a preset for good. Presets are new in v0.14.0, so that version would have been the first to ship it. An earlier text
  here said that released versions had the fault, which was false.
- **So are the other losses found, also in v0.14.0** (subtask 262.10, `R262.18`): everything that edits a custom theme or a
  preset, Reset to Defaults, unbinding a shortcut, removing a paste guard pattern, and deleting a saved layout.
- **The cause is that the prompt does not take the keyboard**, so a box that had the focus takes what is typed: a user who
  presses "s" for Save types it into the box. Giving the prompt the focus, or keeping the events from what is behind it,
  would settle it in one place.
- **Still acting:** the text boxes, lists, checkboxes and sliders of every other setting. Emptying a box there removes its
  value. So do OK and Apply, which save without an answer to the prompt; the button that adds a paste guard pattern; and
  Accept in the dialog that assigns a shortcut, which can take the shortcut from another action, but is drawn over the
  prompt and asks first. Almost all of it is in v0.13.4 too; the Tabs tab's list for the pane title bar is new in v0.14.0,
  and nothing the user made is lost by it.
- The lists of both tabs hold still behind the prompt already.
- It is the same family as Tasks 266 and 267 (v0.14.0): input reaching something a dialog is in front of.

**Not checked:** the controls still acting were not gone through one by one. The task is therefore an audit of the
whole window (`R262.12`): with only the losses fixed the fault would look closed while it was not.

**`336.C1` is folded into this task** (from Task 336's review, 2027-01-02). The Close Guard help text in
`freminal/src/gui/settings.rs` names closing a pane, a tab and a window, and not loading a layout — which Task 336 has just
made a thing the guard covers. It belongs here because this task already owns that file, and a reader of the Settings window
would otherwise be told the guard is narrower than it is. Text only.

---

## Task 337 (B.139) — The Keypad Does Nothing in Lists and Text Fields

**Severity: Medium** | **Reference: Task 267, `R267.7`; from reading, not tested**

Keypad keys appear to do nothing in the search bar, a tab's name and the Save Layout prompt. If so, a user with a keypad
cannot type a digit with it into any text field freminal has, and keypad Enter neither confirms a dialog nor chooses a list
entry. That is a fault of daily use, not an edge case.

**Why, by reading:** the windowing layer takes every keypad digit, operator and Enter before egui sees it (`is_blocked_key`,
`freminal-windowing/src/event_loop.rs`), because egui cannot tell them from the main-row keys and a program in the terminal
must be able to. They wait in a queue that only the terminal reads, and while something else has the keyboard the queue is
emptied and dropped.

**Reproduced, 2027-01-02: it is real, and the reading was right.** `is_blocked_key`
(`freminal-windowing/src/event_loop.rs:294`) matches the physical key with **no focus check** and returns before
`state.egui.on_window_event`. The two halves fail differently: keys for the Settings window are **dropped on
arrival** (`on_raw_key_event` does not special-case `settings_window_id`, although `on_key_record` does), and keys
for a terminal window are **queued and then discarded** through `raw_key_suppression` and `queue.withhold()`. It
reaches the search bar, tab names, the Save Layout prompt, Settings number boxes, the shortcut recorder and the
filter boxes.

**Keypad keys as shortcuts are a separate matter and are out of scope** (maintainer, 2027-01-02). `input.rs:311`
makes a raw key never a binding, so Ctrl+keypad-plus cannot zoom. That is absent capability rather than a defect.
**This line previously claimed it was a backlog entry, and it was not** — no such entry existed, which the backlog
migration found on 2027-01-02. It is tracked as its own issue now. This task fixes text fields and lists only.

**Approach (from the plan, now ruled):** while something other than the terminal has the keyboard, give its keypad
text and Enter to egui. The rules of Task 266 must hold: nothing of it reaches the shell, and a key held as the
surface closes stays quiet.

**`R139.1` (maintainer, 2027-01-02): the gate is the sway harness, plus unit tests wherever a seam is already
cheap.** No test can construct the event the intercept sees — winit's `KeyEvent` has a private field — so an
end-to-end check under headless sway (`cargo xtask test-wayland`) is the only thing that produces a real keypad
event. **That is not the whole gate.** The queue, the suppression predicate and the delivery
(`deliver_pending_raw_keys`, `drain_pending_raw_keys`, `RawKeyQueue`, `KeySender`) contain no egui type and are
already testable, and the subtle Task 266 rules live there; those get unit tests. Introducing a freminal-owned key
type at the windowing boundary to make the intercept itself testable was **declined for this patch**: it is a
structural change at precisely the seam the restructuring versions will rework, so it would be done twice.
**Scope:** Small to Medium.

---

## Task 338 (B.157) — With a Shader the Terminal Is Drawn 8 Points Too Far Up and Right

**Severity: Medium** | **Reference: Task 297, `297.C1`, 2027-01-01. Measured**

With any `[shader] path` set, even one that changes nothing, the whole terminal is 8 points too high and too far right, and
the last 8 points at the top and the right are cut off. Gutters, title bars and borders stay in place, so text no longer
lines up with them, and a click lands 8 points from what it points at. The last is read from the code, not tried.

**Cause, read from the code:** the shader's buffer is the size of the terminal area without the window's margin, but each
pane keeps the viewport egui gave it, which counts from the window's corner. The margin, 8 points, is added twice. A menu
bar or tab bar does not add to it, because OpenGL counts from the bottom, unless the tab bar is at the bottom.

**`R157.1` (orchestrator, 2027-01-02): make the buffer the size of the window.** The defect is two coordinate spaces
disagreeing by the margin, so making them identical removes the class rather than this instance of it. Drawing each pane at
its place in the buffer keeps two spaces and a translation that has to stay correct for every pane, every chrome arrangement
(tab bar at the top *and* at the bottom, menu bar) and every chrome element added later — which is how this arose. The cost
is an FBO larger by the margin ring, which is 8 points on each side.
**Verification:** pixels of a frame with a shader that changes nothing equal those of a frame with none, tab bar at the top
and at the bottom. **Scope:** Small.

---

## Task 339 (B.158) — A Translucent Pane With Its Own Background Is Blended Twice Under a Shader

**Severity: Low** | **Reference: Task 297, `297.C2`, 2027-01-01. Measured**

With a shader and a window opacity below 1.0, a pane whose background is not the window's (a preset, OSC 11) is more opaque
than asked: at 0.5 it is 0.75. The pane is drawn into the shader's buffer at its opacity, and that is blended over a fill
that is already at that opacity. Its margin has the right opacity, so the two differ. Without a shader both are right.

**`R158.1` (orchestrator, 2027-01-02): take the approach as proposed** — under an active shader, clear the pane's rectangle
to transparent in the window before the shader's buffer is drawn there. Under `R157.1` this becomes direct, because the
pane's rectangle is then in the same space as the buffer; that is why Task 338 comes first.
**Verification:** pixels of the cells and the margin are equal at opacity 0.5 with a shader that changes nothing.
**Scope:** Small.

---

## Task 340 (B.168) — A Wrapped URL Cut Off by the Window's Bottom Edge Links to a Shorter Address

**Severity: Medium** | **Reference: Task 268, `268.C4`, 2026-12-30**

**Reproduced, 2027-01-02: it is real, and worse than the entry said.** Older than Task 268.

A 120-byte URL wrapped over six rows, seen through a three-row window, is linked as **the visible 60 bytes** — and
that truncated address is what the tooltip shows and what Ctrl+click opens. The top edge has the same structure, not
only the bottom. And the over-limit case is the sharper one: a 9,020-byte URL, past `MAX_URL_BYTES` (8,192), has **no
link at all** while fully in view, then **gains a clickable 2,000-byte link** once scrolled so that only part of it
shows. So scrolling can create a link to an address the user never had, out of a URL freminal deliberately refused.

**What the fix needs, which does not exist today:** the caller must tell the detector that the line continues past the
window's edge. `redetect_urls_for_group` cannot currently distinguish "the line ends here" from "the window ends here",
and nothing in the call path carries that fact.

URL detection joins the rows of a wrapped line, but sees only the rows in the window. When the view is scrolled back so that
the last rows of a URL are below the window, the part in view should be a link of its own, which opens the wrong address.
The address opened is the text in view. A URL over the 8,192-byte limit, which has no link at the bottom, can gain such a
link when scrolled back.

**Where:** `redetect_urls_for_group` in `freminal-buffer/src/buffer/flatten.rs`. **Approach:** give no link to a match that
reaches the window's end when the next row continues the line, or join the rows below. Hints mode already leaves such a
target out. **Verification:** a test that scrolls a wrapped URL partly out of view. **Scope:** Small; it changes when links
appear.

---

## Task 341 (B.167) — A Link's Tooltip Shows the Whole Address

**Severity: Low** | **Reference: Task 268, `268.C3`, 2026-12-30**

Confirmed in the code. Hovering a link, detected or declared, shows its address in a tooltip that lays out all of it. The
8,192-byte limit on addresses (`MAX_URL_BYTES`) bounds the cost: before it, a 410 KB address took 71 to 86 ms to lay out.
What is left is a tooltip of up to 8 KB that can fill the window.

**Where:** the tooltip with the id `freminal_url_hover_tooltip` in `freminal/src/gui/terminal/widget.rs`.
**Approach:** shorten only the text shown, with a visible ellipsis, never the address that opens. Keep the host in view, since
that is what a user checks. **Verification:** a test that a long address is shown shortened and opened whole.
**Scope:** Small.

---

## Task 342 (B.169) — `CSI 3 J` Can Leave the Lower Rows of a Sized-Text Block on Screen

**Severity: Low (cosmetic)** | **Reference: Task 276, `276.C3`, ruling `R276.8`**

**Ruled (maintainer, 2027-01-02): ED 3 erases the whole block.** When a block straddles the history and the screen, ED 3
drops its upper rows with the history and leaves the lower ones: at most six rows of text that cannot be copied, until they are
written over. Older than v0.14.0. No panic.

The ruling narrows an earlier one that listed ED 3 among the controls that do not erase blocks. Why is in
`DESIGN_DECISIONS.md`, "Erasing a Text-Sizing Block Erases It Whole, History Included".

**Approach:** erase a straddling block through the one path every other eraser uses (`blank_tall_block_from`) before the history
is dropped. **Verification:** a test with a straddling block; the fuzz oracle for straddlers (`straddling_tear.rs`) covers ED 3
as well; the `ED 3` entry under `docs/vt/` says what it does to blocks. **Scope:** Small.

---

## Task 343 (B.175) — A Menu Test Fails Sometimes on macOS

**Severity: Medium (it stops a release job)** | **Reference: the v0.14.0 tag's Deploy run, 2027-01-02**

`covered_dialogs::a_key_that_answers_a_prompt_over_a_menu_leaves_the_menu` (`freminal/src/gui/live_window.rs`) failed in the
package build of the job "Nix cache / Push aarch64-darwin", in an assertion that checks its own setup. The nightly passed the
same job on the same test code, so the test is flaky. The package's tests run before the push, so the failure also kept
v0.14.0 for macOS out of the cache (C.7).

**The log was recovered on 2027-01-02, before it expired.** The failure is in **attempt 1** of Deploy run `53261142550` — the
run reads `success` because it was re-run, so it does not appear in any failed-run listing. Job `164940218317`.
`gh api .../jobs/<id>/logs` returns an empty body; `gh run view --job 164940218317 --log` works.

```text
panicked at freminal/src/gui/live_window.rs:4320:13:
setup: Overflow is open, tab-b

test result: FAILED. 7380 passed; 1 failed; 2 ignored; finished in 37.90s
```

**So the assertion is `live_window.rs:4320`** — `assert!(egui::Popup::is_any_open(&under.live.ctx))` in the shared helper
`menu_over_save_layout` — for the **`Menu::Overflow`** case. That setup opens 30 tabs to force the tab bar to overflow, finds
the chevron by `shown.at(ChromeIcon::ChevronDown..)`, clicks it, settles, and expects a popup. **The chevron was found and
clicked and no popup opened**, so it is not a widget-not-found failure.

Leads, cheapest first, none confirmed: tab widths animate since Task 97, so a `settle()` that returns mid-animation would let
the chevron move between the `shown` snapshot and the click; and the 30 `NewTab` actions spawn 30 PTYs, so on a loaded runner
the bar may not have overflowed when the click lands. The two consecutive `settle()` calls at `:4296` and `:4298` suggest
someone already met a settling problem here.

**Two defects in the test itself, to fix either way:** the assertion message reads `"setup: {menu:?} is open"` but fires when
the popup is **not** open; and `the_escape_that_closes_a_menu_leaves_the_save_layout_prompt` shares the same helper, so it can
fail the same way and has not yet.

**Approach:** find the cause and fix that. Not a retry, a longer wait or an ignored test (`flaky-tests-are-bugs`).
**Verification:** the failure is made to happen on demand first, and then no longer happens. **Scope:** Small to Medium.

---

## Task 350 — The Backlog Says Where Each Entry Stands

**Severity: not a defect** | **Reference:** the maintainer, 2027-01-02: "one thing I find distracting is future plans having so
many entries. I have no idea what is realistically scoped in to a task, how many aren't."

`FUTURE_PLANS.md` holds **83 entries of five different kinds under one heading**, and nothing in the document says which kind an
entry is. Counted on 2027-01-02:

| Kind                                                     | Count | Has a home?                                  |
| -------------------------------------------------------- | ----- | -------------------------------------------- |
| Opportunistic — "the next change to *X*"                 | 32    | No. Only if someone touches that code        |
| Waiting for a user to hit it — "a report", "a complaint" | 10    | No                                           |
| In a patch slot                                          | 28    | A queue position, but no version             |
| Category C                                               | 6     | Yes, a task number; blocked outside the repo |
| Waiting on a ruling                                      | 4     | No; blocked on the maintainer                |
| Tied to a named version, or "spare room in a patch"      | 3     | Effectively scheduled                        |

**Two things make it unreadable, and both are format, not content.** `**Severity:**` is at the top of every entry while
`**Trigger:**` — the field that says whether the entry will ever happen — is at the **bottom**, so its status is learned only by
reading the whole entry. And the ten report-driven entries read as pending work when they are not: **freminal has two users**, so
"wait until someone reports it" means "wait indefinitely". The one section the maintainer named as useful, "Entries That Left", is
useful because it is the only part of the document that reports *state* rather than content.

**Approach:**

- **A closed, small vocabulary of homes**, one value per entry, stated in a status line **at the top** beside the severity. Propose
  the vocabulary before applying it; it is the whole design.
- **The report-driven entries move to a section of their own**, named for what they are: known, recorded, and not scheduled.
- **The index is generated, not written.** `cargo xtask` regenerates the table in place and CI fails when the file is stale, in the
  manner of `cargo xtask changelog check` and `vt check`. **A hand-maintained index is this repository's own recurring fault
  class** — about twenty-five recorded instances of a check that reports success without examining what it claims to cover — and an
  83-row table maintained by hand is the next one.

**Why this is in a patch, when it is not a defect** (maintainer, 2027-01-02): it is self-contained, it touches only `Documents/`
and `xtask/`, so it conflicts with no other lane, and the irritation is live. It does not change the version's risk, which is
Task 295.

**Verification:** the generator is shown to fail on a stale file and on an entry whose home is not in the vocabulary — a generator
never seen to fail is the fault class again. Every one of the 83 entries has a home after the change, and the count per kind is
reproduced from the document rather than from this table. **Scope:** Small to Medium.

---

## Order

- **Task 338 before Task 339**: Task 338 decides where the rectangle is that Task 339 clears, and under `R157.1` it is what makes
  Task 339 direct. Both before Task 290, which ships shaders.
- **Tasks 337, 340 and 336 were found by reading.** 337 and 340 have since been reproduced and the findings are in their sections;
  **Task 336 has not been, and must be before anything is changed.**
- **Task 343's log is recovered** and is quoted in its section, so that reading is no longer time-critical.

### Lanes

Grouped so that no two concurrent lanes edit the same file (`parallel-work-isolation`). Each lead writes its own subtasks.

| Lane | Tasks    | Region it owns                                               |
| ---- | -------- | ------------------------------------------------------------ |
| A    | 335      | `portable-pty/`, `filedescriptor/` (vendored)                |
| B    | 342      | `freminal-buffer/` erase paths                               |
| C    | 338, 339 | `freminal/src/gui/renderer/`, the shader and window-FBO path |
| D    | 336      | `layout_ops.rs`, `close_guard.rs`, `docs/layouts.md`         |
| E    | 343      | `live_window.rs` tests, and whatever the cause proves to be  |
| F    | 295      | `settings.rs` and the Settings dispatch (audit first)        |
| G    | 340, 341 | `buffer/flatten.rs`, the tooltip in `widget.rs`              |
| H    | 337      | `event_loop.rs`, `input.rs`, `widget.rs`, `live_window.rs`   |

**Lanes A–F may run together.** **Lane G waits for nothing but shares `widget.rs` with Lane H**, and **Lane H shares
`live_window.rs` with Lane E**, so H runs after E and G. Lane B and Lane G both touch `freminal-buffer`, but different files
(`flatten.rs` against the erase paths); if they collide, B goes first because Task 342 is already ruled.
