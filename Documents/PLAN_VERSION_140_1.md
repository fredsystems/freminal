# PLAN_VERSION_140_1.md — v0.14.1 "Patch"

> **STATUS: IN PROGRESS.** Task 301 is complete and Task 334 is under way. **Everything else here waits for activation:** what is
> proposed is below, and only what is marked as the maintainer's ruling is settled. The subtasks are written at activation, in a
> session of their own, against the code as it then is (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Fix the most serious defects that v0.14.0 left or found: running work that is lost without a question, secrets in a log, input
that reaches or misses the wrong control, and a test that can stop a release.

Patch versions repeat until the defects waiting from v0.14.0 are gone, and only then does v0.15.0 start
(`freminal-version-cadence`). The items keep their `FUTURE_PLANS.md` entry numbers here. An item gets a task number when the
version is activated.

**The version is over the usual size by count:** ten items besides Tasks 301 and 334, where the budget is about three planned tasks. All but
Task 295 and B.175 have a known place in the code, and most are Small. Activation decides whether they fit in 2–3 days. If they do not,
**B.167 and B.169 go to v0.14.2 first** (maintainer, 2027-01-02): B.169 is cosmetic and older than v0.14.0, and B.167 limits a
cost and corrects nothing. A patch collects small defects, so it holds more items than a minor holds features. That does not give it
more days: the limit is the same 2–3.

**Due in the same days, and not part of the patch:** the measurement of what a screen history costs in memory (Task 305), which
decides the size of v0.16.0.

---

## Task Summary

| #     | Item                                          | Scope           | Status      | Depends On |
| ----- | --------------------------------------------- | --------------- | ----------- | ---------- |
| 301   | Block compression on captured output          | —               | Complete    | Task 280   |
| 334   | Compressed scrollback uses less memory        | —               | In progress | Task 301   |
| B.111 | Environment values in the Windows log         | Small           | Stub        | None       |
| B.107 | Loading a layout ends running commands        | Small to Medium | Stub        | None       |
| 295   | Settings controls behind the close prompt     | Unknown         | Stub        | None       |
| B.139 | The keypad does nothing in text fields        | Small to Medium | Stub        | None       |
| B.157 | With a shader, the terminal is 8 points off   | Small           | Stub        | None       |
| B.158 | Translucent pane blended twice under a shader | Small           | Stub        | B.157      |
| B.168 | A cut-off wrapped URL links elsewhere         | Small           | Stub        | None       |
| B.167 | A link's tooltip shows the whole address      | Small           | Stub        | None       |
| B.169 | `CSI 3 J` leaves part of a sized-text block   | Small           | Stub        | None       |
| B.175 | A menu test fails sometimes on macOS          | Small to Medium | Stub        | None       |

---

## Task 301 — Block Compression on Captured Output

Complete. The benchmark of block compression measures captured terminal output, and says which range of block sizes it measured.
What it found is in `DESIGN_DECISIONS.md`, "Block-compression benchmarks measure captured output (Task 301)". The benchmarks it
found with wrong counts and did not fix are `FUTURE_PLANS.md` B.186.

---

## Task 334 — Compressed Scrollback Uses Less Memory

Take `lz4_flex` 1.0.1. On captured output it compresses and decompresses faster than the version held, and full blocks come out
about 20% smaller. Smaller blocks save less. This reverses the decision of #815, which rested on the measurement that Task 301
corrected. The change rewrites the section "`lz4_flex` 1.0 declined (#815)" in `DESIGN_DECISIONS.md`.

---

## B.111 — `portable-pty` Writes the User's Environment Values to the Log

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

## B.107 — Loading a Layout Ends Running Commands Without Asking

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
nothing and must never ask. Decide what the prompt holds on to if the layout file changes while it is open.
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

---

## B.139 — The Keypad Does Nothing in Lists and Text Fields

**Severity: Medium** | **Reference: Task 267, `R267.7`; from reading, not tested**

Keypad keys appear to do nothing in the search bar, a tab's name and the Save Layout prompt. If so, a user with a keypad
cannot type a digit with it into any text field freminal has, and keypad Enter neither confirms a dialog nor chooses a list
entry. That is a fault of daily use, not an edge case.

**Why, by reading:** the windowing layer takes every keypad digit, operator and Enter before egui sees it (`is_blocked_key`,
`freminal-windowing/src/event_loop.rs`), because egui cannot tell them from the main-row keys and a program in the terminal
must be able to. They wait in a queue that only the terminal reads, and while something else has the keyboard the queue is
emptied and dropped.

**First: reproduce it** in those three places. **Approach, not ruled:** while something other than the terminal has the
keyboard, give its keypad text and Enter to egui. The rules of Task 266 must hold: nothing of it reaches the shell, and a
key held as the surface closes stays quiet.
**Scope:** Small to Medium.

---

## B.157 — With a Shader the Terminal Is Drawn 8 Points Too Far Up and Right

**Severity: Medium** | **Reference: Task 297, `297.C1`, 2027-01-01. Measured**

With any `[shader] path` set, even one that changes nothing, the whole terminal is 8 points too high and too far right, and
the last 8 points at the top and the right are cut off. Gutters, title bars and borders stay in place, so text no longer
lines up with them, and a click lands 8 points from what it points at. The last is read from the code, not tried.

**Cause, read from the code:** the shader's buffer is the size of the terminal area without the window's margin, but each
pane keeps the viewport egui gave it, which counts from the window's corner. The margin, 8 points, is added twice. A menu
bar or tab bar does not add to it, because OpenGL counts from the bottom, unless the tab bar is at the bottom.

**Approach, not ruled:** draw each pane at its place in the buffer, or make the buffer the size of the window.
**Verification:** pixels of a frame with a shader that changes nothing equal those of a frame with none, tab bar at the top
and at the bottom. **Scope:** Small.

---

## B.158 — A Translucent Pane With Its Own Background Is Blended Twice Under a Shader

**Severity: Low** | **Reference: Task 297, `297.C2`, 2027-01-01. Measured**

With a shader and a window opacity below 1.0, a pane whose background is not the window's (a preset, OSC 11) is more opaque
than asked: at 0.5 it is 0.75. The pane is drawn into the shader's buffer at its opacity, and that is blended over a fill
that is already at that opacity. Its margin has the right opacity, so the two differ. Without a shader both are right.

**Approach, not ruled:** under an active shader, clear the pane's rectangle to transparent in the window before the shader's
buffer is drawn there. **Verification:** pixels of the cells and the margin are equal at opacity 0.5 with a shader that
changes nothing. **Scope:** Small.

---

## B.168 — A Wrapped URL Cut Off by the Window's Bottom Edge Links to a Shorter Address

**Severity: Medium** | **Reference: Task 268, `268.C4`, 2026-12-30**

**Found by reading only. Reproduce it before fixing it.** Older than Task 268.

URL detection joins the rows of a wrapped line, but sees only the rows in the window. When the view is scrolled back so that
the last rows of a URL are below the window, the part in view should be a link of its own, which opens the wrong address.
The address opened is the text in view. A URL over the 8,192-byte limit, which has no link at the bottom, can gain such a
link when scrolled back.

**Where:** `redetect_urls_for_group` in `freminal-buffer/src/buffer/flatten.rs`. **Approach:** give no link to a match that
reaches the window's end when the next row continues the line, or join the rows below. Hints mode already leaves such a
target out. **Verification:** a test that scrolls a wrapped URL partly out of view. **Scope:** Small; it changes when links
appear.

---

## B.167 — A Link's Tooltip Shows the Whole Address

**Severity: Low** | **Reference: Task 268, `268.C3`, 2026-12-30**

Confirmed in the code. Hovering a link, detected or declared, shows its address in a tooltip that lays out all of it. The
8,192-byte limit on addresses (`MAX_URL_BYTES`) bounds the cost: before it, a 410 KB address took 71 to 86 ms to lay out.
What is left is a tooltip of up to 8 KB that can fill the window.

**Where:** the tooltip with the id `freminal_url_hover_tooltip` in `freminal/src/gui/terminal/widget.rs`.
**Approach:** shorten only the text shown, with a visible ellipsis, never the address that opens. Keep the host in view, since
that is what a user checks. **Verification:** a test that a long address is shown shortened and opened whole.
**Scope:** Small.

---

## B.169 — `CSI 3 J` Can Leave the Lower Rows of a Sized-Text Block on Screen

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

## B.175 — A Menu Test Fails Sometimes on macOS

**Severity: Medium (it stops a release job)** | **Reference: the v0.14.0 tag's Deploy run, 2027-01-02**

`covered_dialogs::a_key_that_answers_a_prompt_over_a_menu_leaves_the_menu` (`freminal/src/gui/live_window.rs`) failed in the
package build of the job "Nix cache / Push aarch64-darwin", in an assertion that checks its own setup. The nightly passed the
same job on the same test code, so the test is flaky. The package's tests run before the push, so the failure also kept
v0.14.0 for macOS out of the cache (C.7).

**The cause is not known.** The setup opens a menu with simulated clicks, then a prompt over it, and expects the menu to be open
still. The place to start is which setup assertion it was, and for which menu: the job's log has the message.
**Approach:** find the cause and fix that. Not a retry, a longer wait or an ignored test. **Verification:** the failure is
made to happen on demand first, and then no longer happens. **Scope:** Small to Medium.

---

## Order

- B.157 before B.158: B.157 decides where the rectangle is that B.158 clears. Both before Task 290, which ships shaders.
- B.139, B.168 and B.107 were found by reading. Reproduce each before changing anything.
- B.175's approach starts from the failed job's log, so read that first, while it is still kept.
