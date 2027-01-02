# PLAN_VERSION_140_2.md — v0.14.2 "Patch"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

The rest of what v0.14.0 left: text that cannot be read, smaller faults of the Settings window and of pane drawing, and one
measurement.

Patch versions repeat until the defects waiting from v0.14.0 are gone, and only then does v0.17.0 start
(`freminal-version-cadence`). The items keep their `FUTURE_PLANS.md` entry numbers here. An item gets a task number when the
version is activated.

**Why this is a second patch.** Most of these entries were marked for v0.14.1. With the items there, they were more than one version
holds. None of them loses work or misdirects input, and most are in the Settings window and its colours, so they can be worked on
together.

**The version is over the usual size by count:** sixteen items, where the budget is about three planned tasks. A patch collects
small defects, so it holds more items than a minor holds features. That does not give it more days: the limit is the same 2–3. Six
of them are not sized, so the count cannot say whether they fit; activation sizes them first. **If they do not fit, B.162 and
B.165 go to the next patch first:** both are old and cosmetic.

**B.167 and B.169 did not come here.** v0.14.1 was activated on 2027-01-02 keeping all ten of its items, and they became Tasks 341
and 342 there. They remain that version's named relief if it runs long, so this version may still gain them.

**It gained three on 2027-01-02:** B.190 and B.191, two missing bounds found by the restructuring audits, and B.192, a wrong
documented default found in Task 335's sweep. They were created here and
were never backlog entries. The maintainer placed them in a patch rather than in the restructuring: a missing bound is a fix with no
new user-facing surface and no unsettled design, which is what a patch takes (`freminal-version-cadence`). **The value of each bound
may still need a ruling, and for B.191 so does one question of kind** — see its entry.

---

## Task Summary

| #      | Item                                               | Scope     | Status  | Depends On |
| ------ | -------------------------------------------------- | --------- | ------- | ---------- |
| 351    | A program can keep a consent prompt covered        | Small     | Planned | None       |
| 352    | A prompt answered before it is visible             | Small     | Planned | None       |
| 353    | A held key confirms two prompts in a row           | Small     | Planned | Task 352   |
| B.161  | Faint and warning text outside the Settings tabs   | Not sized | Stub    | None       |
| B.166  | Settings text over a see-through background        | Not sized | Stub    | None       |
| B.164  | The cost of a cut label's tooltip                  | Not sized | Stub    | None       |
| B.163  | A long description hides a layout's Delete button  | Not sized | Stub    | None       |
| B.159  | No background image in a pane from a layout        | Small     | Stub    | None       |
| B.160  | A line of theme colour beside a divider            | Small     | Stub    | None       |
| B.171  | The nightly fuzz job's build time                  | Small     | Stub    | None       |
| B.190  | The queue of withheld raw keys has no bound        | Small     | Stub    | None       |
| B.191  | A reply queue bounds how many, not how large       | Small     | Stub    | None       |
| B.192  | The documented default log level is the wrong one  | Small     | Stub    | None       |
| B.193  | A failed start may hang the pane on older Windows  | Small     | Stub    | None       |
| B.194  | An answer can outlive the tabs it was about        | Small     | Stub    | None       |
| 295.C1 | The per-control checks the cover made redundant    | Small     | Stub    | None       |
| 295.C2 | Cancel leaves nothing focused after a Presets list | Small     | Stub    | None       |

---

## Task 351 (B.115) — A Program Can Keep a Consent Prompt Covered

**Severity: Medium** | **Reference: `78.C22`, `R78.39`; older than Task 78, found by reading, not tried**

**A program in the terminal can hide the text and the buttons of a consent prompt for as long as it likes, in a window of any
size and with the default settings.** Every OSC 52 clipboard write from the active pane — allowed by default — raises a toast
in the middle of the window (`route_osc52_toasts`, `WINDOW_CENTERED`), which is where the prompts are. No limit on how often
was found, and `notifications.enabled` does not govern it. Up to five toasts stack; a click closes one while the next arrives.

**What is lost is the user's ability to read what they are allowing.** What limits the harm: the keyboard goes on working,
Escape always declines, and a prompt guarding something a program asked for is confirmed by Ctrl+Enter. **One case is not ruled
out:** a toast that disappears just before the click leaves the prompt's button under the pointer, and a program can both
evict a toast with a newer one and withdraw its own notification.

**Why it is a task and not a backlog entry** (maintainer, 2027-01-02): untrusted terminal output defeating a consent gate is a
trust-boundary matter, which `freminal-trust-boundary` treats as one, and it is reachable with default settings. It is placed
at the front of this version, ahead of the cosmetic work.

**Approach:** a toast raised by terminal output must not be allowed to cover a prompt. Decide between keeping prompts above
toasts in the draw order and refusing the centred placement while a prompt is open; prefer whichever also closes the
pointer case, since a prompt the user can read but mis-clicks is not fixed. The two-tier routing in `freminal-toast-options` is
the model: an OSC-sourced notification is not a freminal toast and need not share its placement.

**Verification:** a headless test that raises OSC 52 toasts at the highest rate the code permits while a consent prompt is
open, and asserts the prompt's text and both buttons are readable and hittable throughout. **Reproduce it first** — the entry
was written from reading, and says so. **Whether this carries an advisory is the maintainer's** (its text is already public in
`main`'s history, so withholding it conceals nothing; cf. the 2026-10-18 disclosure decision). **Scope:** Small to Medium.

---

## Task 352 (B.109) — A Prompt Answered Before It Is Visible

**Severity: Low to Medium** | **Reference: `78.C16`, `R78.27`, `R78.28`, `R78.40`; found by reading**

**A key already on its way can answer a prompt before it has ever been drawn**, once for each kind of prompt in a session.
Which key matters: plain Enter confirms the broadcast prompt, and what is typed next then goes to every pane of the tab; a
close prompt is confirmed by Ctrl+Enter or the force-close key. The user answers a question they have not seen.

**And an old fault a louder one used to hide.** The prompt asking before a tab or pane with a running command is closed has
always stayed open when that tab or pane closed by itself. Confirming used to close a *different* one; since `R78.27` it does
nothing, so only the lingering is left — the user is asked about something that no longer exists.

**Two related cases,** both older than Task 78 and both when the target has become the last in the window while the prompt was
open: confirming a **tab** close does nothing, because `close_tabs_by_id` refuses to close every tab; confirming a **pane**
close asks a second time, because closing the window goes through its own check. **Treat both as a window close the user has
confirmed.**

**Approach:** a prompt ignores a key that was already down when it appeared — the same rule Task 267 applied to lists and
dialogs, and the rule Task 353 needs. Close a prompt whose subject is gone. **Verification:** a test that holds each
confirming key as each kind of prompt opens and shows it unanswered; and a test that closes the subject under an open prompt.
**Scope:** Small to Medium.

---

## Task 353 (B.135) — A Held Key Confirms Two Prompts in a Row

**Severity: Medium** | **Reference: Task 267, `267.C3`; reproduced by probe. Already ruled: `R267.2`**

Hold Ctrl+Enter on a close prompt with a paste prompt queued behind it, and the first press confirms the close while a repeat
a few frames later **confirms the paste, which the user may not have read.** The close and paste prompts count repeats on
purpose; the permission prompts wait a moment before they can be confirmed.

**`R267.2` (already ruled): every prompt needs a press of its own.** Clearing a queue by holding the key is a convenience;
confirming a paste the user has not read is the hazard the paste guard exists to prevent.

**Approach:** in `freminal/src/gui/consent/`, count only first presses. This shares its rule with Task 352 — a prompt ignores a
key that was already down when it appeared — so Task 352 lands first and this builds on it rather than implementing the rule
twice. **With it, a smaller case of a prompt's key acting twice:** with the Close button of About focused, one Ctrl+Enter
confirms a close prompt *and* closes About. Reproduced by probe; nothing is lost. Draw About and Welcome disabled under a
prompt, as Task 267's dialogs are.

**Verification:** a held key confirms the first of two queued prompts and not the second; a new press confirms that one.
**Scope:** Small.

---

## B.161 — Faint and Warning Text Is Illegible Outside the Settings Tabs

**Severity: Medium** | **Reference: Task 262, `262.C11`, 2027-01-01**

Found by 262.6, by calculation.

- **Where:** egui's weak text is still used in the prompts, the welcome text, the pickers and the menus. The warning
  colour as text is used there and in Settings. Hints inside empty text boxes are weak too.
- **Also:** in the tab bar, the lock icon and the badge of a program that waits for the user have the warning colour. On
  a hovered tab that is 1.37 to 2.34:1 in the seven light themes.
- **Also:** every text in Settings when the config file cannot be changed, as with home-manager. Disabled controls are
  faded, and so are the labels and values beside them, which a user still wants to read: about 2:1 in light themes.
- **Impact:** weak text is under 4.5:1 in 15 of the 27 themes, 2.37 at worst. Warning text is 2.05 to 3.06:1 in seven
  light themes. Old, and in released versions.
- **Fix:** use `help_text`'s colour, given the ground it is on; choose a legible warning colour for text.
- **Verified by:** a contrast test over every theme for each surface.

---

## B.166 — Text in the Settings Window Is Hard to Read When the Background Is See-Through

**Severity: Medium** | **Reference: Task 262, `262.C16`, 2027-01-01**

Found by the close-out
review. Old: the code is the same in v0.13.4.

- **Cause:** the window is cleared to a fixed dark grey (`clear_color`), and its panel is painted over that with the
  terminal's `background_opacity`. In a light theme the ground gets darker, and the dark text with it is lost.
- **Impact:** worked out, not seen on a screen: at an opacity of 0.5 ordinary labels are between 1.80 and 3.88:1 in the
  light themes, and at 0 as low as 1.09:1. Help text in `one-light` is 5.16:1 opaque, 3.56 at 0.8 and 1.59 at 0.5.
- **Fix:** paint that window's panel with the opaque colour (`window_fill`): the desktop does not show through it anyway.
- **Verified by:** the contrast test of the Settings tabs, run at several opacities, over the colour the window is
  cleared to.

---

## B.164 — What a Cut Label's Tooltip Costs Is Set by Text the Terminal Does Not Control

**Severity: Low** | **Reference: Task 262, `262.C14`, 2027-01-01**

Found by the review of
262.3. Old: a cut command in the history had the same tooltip before. Apply `freminal-trust-boundary`.

- **The fault:** the row and its tooltip each lay out the whole entry, however long that is: work in proportion to input
  that something else chose. An entry comes from two places a program in the terminal can reach:
  - a history file. A program can name one (OSC 1338), and up to 8 MiB is read. No entry in it has a limit of its own, so
    one entry can be nearly all of that;
  - the command line read from the screen when shell integration reports that a command ended. That is at most 256 KiB.

  Both limits protect memory. Neither was chosen for what it costs to draw.
- **Impact, measured in a release build:** the GUI thread stalls once, not on every frame, because egui keeps a text it
  has laid out while it is in use. For an entry of 1 MB the row takes 70 ms when the list first shows it, and the tooltip
  115 and then 37 ms in the two frames it opens in. Later frames take 0.2 ms. For 50 KB it is 4 ms each. Pointing away
  and back, or opening the list again, stalls it again. By calculation, a file of 8 MiB in long entries would hold
  the window up for about half a second each time the list opens. The tooltip is also taller than the window, at 60
  lines already, and its end cannot be seen.
- **Fix:** a named cap on the text a tooltip is given, applied before it is laid out, in `item_row` and `label_within`,
  with "…" where it was cut. The same cap on the row's own label, which shows far less than it lays out. What is chosen
  and sent to the shell stays whole.
- **Verified by:** tests at the cap and one past it; and a test that counts the characters laid out for a 1 MB entry,
  not the time, for the row and for its tooltip.

---

## B.163 — A Saved Layout's Long Description Hides Its Delete Button

**Severity: Low** | **Reference: Task 262, `262.C13`, 2027-01-01**

Found by the review of 262.6: on the Startup
tab, in Retro at 600 points, the button is pushed out of sight to the right. Old.

- **Impact:** the tab has to be scrolled sideways to delete that layout.
- **Fix:** lay the button out first, from the right, and the name and description in the room it leaves, cut with an
  ellipsis (`show_layout_library_group`). Tried here and it works; taken out again, because this task did not cause it.
- **Verified by:** a test that name, description and button are all in sight and apart, in both profiles at 600 points.

---

## B.159 — A Pane Opened From a Layout Has No Background Image

**Severity: Low** | **Reference: Task 297, `297.C3`, 2027-01-01. Measured**

With a background image configured, starting with `--layout` shows none, in any pane; starting without it does. The image
is given to the first pane of a window, to a pane made by a split, and to every pane when settings are applied. No other
place gives it. A new tab looks affected too; that was read, not tried.

**Approach:** give the image wherever a pane's render state is made, not at each place that opens one. **Verification:** a
test that every way of opening a pane leaves it with the configured image pending. **Scope:** Small.

---

## B.160 — At Some Fractional Scales a Line of the Theme's Colour Shows Beside a Divider

**Severity: Low** | **Reference: Task 297, `297.C4`, 2027-01-01. Measured at scale 1.25**

Two panes with backgrounds of their own, split side by side at scale 1.25, have one pixel of the window's colour between the
divider and the right-hand pane. Each pane stops half a point short of the divider. That gap rounds to two or three pixels,
and the divider, 1.25 pixels wide, does not fill it. Scales 1 and 1.5 show none. By calculation 1.1, 1.2, 1.33 and 2.25 can.

**Approach, not ruled:** round the divider's width and place to whole pixels and give the panes the rest. **Verification:**
pixels of a split at scale 1.25, across four neighbouring divider positions. **Scope:** Small.

---

## B.171 — The Nightly Fuzz Job's Build Time Is an Old Figure

**Severity: Low** | **Reference: Tasks 269 and 276, `269.C6` and 276.6**

The time budget in `fuzz-nightly.yml` rests on builds of about 5 minutes, measured before some targets had counted builds of
their own, one of which links the GUI crate. The comment there says so. It has to be measured: take the figure from a nightly
run that has those targets, with `fuzz-report`, and compare it with the 50 minutes allowed for work around the fuzzing, and
with the time `consumer_work` spends loading its corpus. A run that starts late is scaled down; its log says by how much.

That same run is the first live check of the step that judges the night's own log (targets never fuzzed, lost coverage),
which was tested on made-up logs only. **Verification:** the run's log. **Scope:** Small.

---

## B.190 — The Queues of Withheld Raw Keys and of Link Opens Have No Bound

**Severity: Low (not reproduced)** | **Reference: the restructuring audit of cross-layer hand-offs, 2027-01-02**

Freminal bounds its hand-offs between layers in seventeen different ways. **Two of them are not bounded at all:**

- **`pending_raw_keys`**, the queue of keys the windowing layer takes before egui sees them, is a plain `Vec` with an
  unconditional `push` (`app_impl.rs:2019`, `live_window.rs:637`). It is emptied when a frame is drawn. A window that does not
  draw — hidden, or with its frames suppressed — therefore has nothing to empty it.
- **`LinkRoute`** uses a `std::sync::mpsc` channel, which has no capacity.

**Neither has been reproduced**, and that is the honest state of this entry: the reading says a window that never draws
accumulates keys, and nobody has made it happen. Reproduce each before changing it. If a queue turns out to be drained on a path
that does not need a frame, say so and close that half rather than adding a bound that cannot be reached.

**A key is small, so this is not a memory fault so much as an unbounded thing that nobody decided the size of.** The severity is
Low because the filling requires a window that takes keys and never draws, which is not a normal state.

**Approach:** a named bound on each, with a boundary test, and a decision recorded for what happens at the bound — freminal uses
drop-newest, drop-oldest and replace in different places today, with no shared rule. **The shared rule is not this entry's
work**; reconciling the seventeen schemes belongs to the restructuring. Here, each queue takes the rule that suits it and says
why. **The value of each bound may need a ruling.**

**Check Task 337 first at activation.** It is changing how withheld keys are delivered, in v0.14.1, and may have bounded
`pending_raw_keys` already or moved it. **Verification:** a test that fills each queue past its bound and shows what is
dropped, and that nothing else changes. **Scope:** Small.

---

## B.191 — A Reply Queue Bounds How Many Replies, Not How Large

**Severity: Low to Medium, depending on one question below** | **Reference: the same audit, 2027-01-02**

`send_gui_reply` admits up to `MAX_QUEUED_GUI_REPLIES` (1024) replies and does not look at their size. A single reply can carry
about 100 KiB, so roughly 100 MB can stand in that queue before the byte bound of the next stage applies to any of it. The
channel it uses also carries keystrokes, so a full queue is not only a memory figure.

Two neighbouring facts from the same audit, recorded because they bear on the fix and not because they are faults in
themselves: the same number `1024` is **two unrelated constants** (`MAX_QUEUED_GUI_REPLIES` here, and `REPLY_QUEUE_CAPACITY` on
a different, dedicated reply channel), and "an empty queue admits one oversized item" is implemented twice with different
constants (16 MiB in `pty.rs:1752`, 4 MiB in `pty_writer.rs:41`).

**The question that sets the severity, and that needs the maintainer (not ruled):** a program in the terminal can write the
clipboard with OSC 52 and then read it back, so the content of a reply is influenced by the program. **Does that make this a
trust-boundary matter** — an allocation sized by untrusted input, which `freminal-trust-boundary` governs with a named cap,
boundary tests and possibly an advisory — **or is it merely untidy**, because the path is gated and the total is bounded
downstream anyway? Answer that before sizing the bound: it decides whether this is a security fix or housekeeping, and
therefore whether it ships with an advisory.

**Approach:** bound the queue by bytes as well as by count, with both named, and a boundary test for each. Do not unify the two
`1024` constants here beyond giving them distinguishable names; the shared policy is the restructuring's work.
**Verification:** a test that a queue of few but large replies is refused at the byte bound, and one that the count bound still
holds for many small ones. **Scope:** Small.

---

## B.192 — The Documented Default Log Level Is the Wrong One

**Severity: Low** | **Reference: found in Task 335's sweep, 2027-01-02**

Three places say freminal logs at `debug` by default. **The code uses `info`.** `config_example.toml:171` and `:179` say so in
the documentation a user reads to set the level, and a comment at `freminal/src/main.rs:197` says it to the next reader of the
code.

It is only wrong documentation, which is why it is Low. It is worth fixing rather than leaving because of *what it documents*:
a user following `config_example.toml` to turn logging down would believe they had, and the level a user chooses is what decides
whether the things Task 335 fixed are written at all.

**Approach:** correct all three to `info`, from the code rather than from each other. Check whether anything else states a default
level — the user documentation under `docs/` and the generated configuration reference both describe configuration, and a figure
stated in two places has usually been stated in three. **Verification:** the stated default and `main.rs`'s actual default are
read from the same place, or a test holds them together. **Scope:** Small.

---

## B.193 — A Failed Start May Hang the Pane on Older Windows

**Severity: Low, and unconfirmed** | **Reference: found in Task 335's review, `335.C3`, 2027-01-02**

When a program fails to start, `run_terminal` (`freminal-terminal-emulator/src/io/pty.rs`) drops the Windows pseudoconsole
without reading its output first. **Microsoft documents that closing a pseudoconsole this way can block before Windows 11
24H2**, so the pane's start could freeze rather than report the failure.

**Nobody has seen this happen.** It is recorded because Task 335 met the same behaviour in a *test* it had just written, fixed
it there by answering the console's cursor request and draining its output, and then noticed that the product does the same
thing. It predates that branch.

**Approach:** read the output until the console closes, as the test now does. **Verification needs a run on an older Windows
build** — the `windows-latest` job is 11 24H2 or later and would pass either way, which is precisely why reading the code is
not enough here. If that run cannot be had, say so rather than claiming the fix is verified. **Scope:** Small.

---

## B.194 — An Answer Can Outlive the Tabs It Was About

**Severity: Low** | **Reference: found in Task 336's review, `336.C2`, 2027-01-02**

A broadcast-input question left waiting while a layout loads can come back and apply to **the new layout's first tab**, because
tab identifiers restart when the tabs are replaced. The user answers a question about one tab and the answer lands on a
different one.

**It is the same class as the defect Task 336 fixed** — an answer outliving the thing it was about — and it is worth saying so,
because a reader could reasonably assume Task 336's guard covered it. It does not: the guard stops a *layout load* from ending
work unasked, and this is a question that was already open when the load happened.

**Approach:** drop a pending question when the tabs it refers to are replaced, rather than trying to re-target it. **Check
whether any other pending answer is keyed by tab identifier** — if one is, this is a class and not an instance, and the fix
belongs wherever that keying lives. **Verification:** a test that opens a broadcast question, loads a layout, and shows the
question gone rather than re-aimed. **Scope:** Small.

---

## `295.C1` — The Per-Control Checks the Cover Made Redundant

**Severity: Low, with no user-visible effect** | **Reference: Task 295, `295.C1`, 2027-01-02**

Task 295 put one cover over the whole Settings window body while the "Unsaved changes" prompt is up. The handful of controls
that behaved *before* that — the theme lists and editor, the preset editor, and the reset, remove and unbind buttons — each
check `Listening::Held` themselves. Those checks are now dead weight.

**Why it is worth removing rather than leaving:** a per-control opt-in is the shape that produced the fault in the first
place. Task 295's audit found **198 of 331 controls acting behind the prompt**, and the reason was that nobody had carried
the per-control check to the other tabs. Leaving the old checks in place leaves the pattern in place to be copied.

**Approach:** remove them and rely on the cover. **Verification:** Task 295's every-tab tests already assert that nothing acts
and that Save writes the untouched file, so they verify the removal directly. **Scope:** Small.

---

## `295.C2` — Cancel Leaves Nothing Focused After a Presets List

**Severity: Low** | **Reference: Task 295's review, `295.C2`, 2027-01-02**

If a Presets list is open when the "Unsaved changes" prompt appears, the list closes with the rest of the body, and answering
Cancel returns the focus to nothing. Everywhere else Task 295 restores both the focus and the text selection.

**Approach:** in `show_choice` (`settings_presets.rs`), return the focus to the list's own button. **Verification:** a test
that opens the list, triggers the prompt, cancels, and asserts the button holds the focus. **Scope:** Small.
