# PLAN_VERSION_140.md — v0.14.0 "Power-User Toolkit"

> **STATUS: ACTIVATED 2026-12-26.** This document carries the version-level breakdown: the task
> set, the execution model, and the rulings taken at activation. Per-task subtask breakdowns are
> written by each task's lead when that task starts, against the code as it then exists, and are
> recorded in this document under the task's own section (see the `freminal-version-activation`
> and `plan-decomposition` skills).

## Goal

Turn freminal into a power user's daily driver: named profiles, theme preview and a custom colour
picker, per-profile and in-session ligature toggles, bounded regex scrollback search, a
quick-select/hints mode, a command palette and per-pane title bars. Keyboard-first throughout, and
on a chrome idiom that the whole non-buffer UI shares rather than only the tab bar.

Depends on v0.8.0 (correctness) and v0.9.0 (modern workflow primitives). No dependency on the event
hook API (Task 84) — that lands last (v0.20.0).

---

## Activation record

Activated 2026-12-26 against `main` at `251263e8` (version `0.14.0-beta.1`). Six read-only recon
passes were run over the current code before any decomposition: the overlay and focus machinery,
the config layering and layout system, the search pipeline, the keybinding and dispatch pipeline,
the chrome style system and pane geometry, and pattern detection with the click-to-open path.

Recon falsified two premises the stub was written on and found one that needed re-wording. Those,
and the maintainer's own two additions, produced the rulings below. The facts behind each are in
the task sections.

### Rulings

All six were taken by the maintainer on 2026-12-26.

- **`R140.1` — Task 81 is re-scoped** from "add regex search" (already shipped) to the cost, caps
  and benchmark work that is genuinely missing. See Task 81.
- **`R140.2` — the chrome idiom is lifted first, the retrofit is a separate task.** Task 261
  extracts reusable profile-keyed painters and settles the chrome font; Task 262 retrofits the
  existing surfaces. The new v0.14.0 surfaces adopt 261 by construction rather than being
  restyled twice.
- **`R140.3` — a profile is a spawn-time bundle**, applied when a tab, pane or window is spawned.
  Switching it on a live pane restyles only what can hot-reload, and never re-shells. See Task 78.
  **Narrowed by `R78.9` (2026-12-28):** a window gets one only through a layout for now; there is no
  other way to open a window with one. The concept is called a "preset" (`R78.4`).
- **`R140.4` — one foundation PR lands before the feature lanes**: Task 260, carrying the overlay
  foundation, the pre-allocated `KeyAction` variants and the unified invoke and applicability
  query, with no behaviour change.
- **`R140.5` — `FUTURE_PLANS.md` B.79 becomes Task 258 and B.36 becomes Task 259**, both in this
  version; both triggers have fired.
- **`R140.6`** — issues #671 and #674 were verified against the shipped code and closed
  (2026-12-26). The one item #671 asked for that is not delivered stays tracked as B.34.
- **`R140.7` — URL detection stays eager** (2026-12-30), asked and answered before Task 82 begins,
  because a hints mode is a consumer of detection and 83a would turn on the same question. Detection
  runs as rows are flattened, as it does today; it is not deferred to the moment a pointer or a
  hints mode asks for it. Three reasons, in the order they decided it. Task 268's caps already bound
  the work, so the open-ended cost the lazy design was meant to avoid no longer exists. Going lazy
  would mean rebuilding the wrap-group pass (`freminal/src/gui/flatten.rs:2345-2357`,
  `refined_auto_urls`) on demand, which _moves_ the cost into a user-visible interaction rather
  than removing it. And a hints mode must label every link on screen anyway, so for its own workload
  lazy detection is the same work, merely postponed to the instant a user is waiting on it. The
  accepted cost of staying eager is `FUTURE_PLANS.md` B.140: detection splits shaped runs, so an
  OpenType ligature never forms across a link edge.

  What this does **not** decide: whether _expanding_ detection is worth doing. `R140.7` settles how
  detection runs, not how much of it there should be. That question was put to the maintainer on
  2026-12-31, measured, and answered — see `R140.8`.

- **`R140.8` — expanding auto-detection is declined; Task 83a is dropped** (maintainer,
  2026-12-31). A read-only audit measured all three of its sub-features against 33 named corpora of
  real terminal output and none of them earned the always-on detection path. Task 83a is removed
  from this version and is not deferred: it is in `MASTER_PLAN.md`'s dropped tasks, and the
  measurements that decided it are in `DESIGN_DECISIONS.md`, "Expanded Auto-Detection Declined
  (Task 83a)". **Task 82 is unaffected** — `R82.2` already kept file paths out of it, and its
  detectors are built as a registry so that a later copy-only hints registration needs no redesign.

### Not activated

Every task in the table above is either complete, in progress or a stub with a named owner. Nothing
in this version is withheld pending the maintainer's approval.

---

## Task Summary

| #   | Feature                              | Scope  | Status        | Depends On            |
| --- | ------------------------------------ | ------ | ------------- | --------------------- |
| 260 | v0.14.0 UI and Action Foundation     | Medium | Complete      | None                  |
| 261 | Chrome Painter Idiom and Chrome Font | Medium | Complete      | None                  |
| 78  | Profiles + Quick Profile Switching   | Large  | Complete      | Task 260              |
| 79  | Theme Preview + Colour Picker        | Medium | Complete      | Tasks 260, 261        |
| 80  | Font Ligatures Per-Profile Toggle    | Small  | Complete      | Task 78               |
| 81  | Search Cost, Caps and Benchmark      | Medium | Complete      | None                  |
| 82  | Quick-Select / Hints Mode            | Medium | Complete      | Tasks 260, 261        |
| 83  | Command Palette                      | Medium | Complete      | Task 260              |
| 96  | Per-Pane Title Bar                   | Medium | Complete      | Tasks 58, 261, 265    |
| 258 | Remove the Legacy OSC 133 Marker     | Small  | Complete      | None (was B.79)       |
| 259 | GUI-Originated Changes in Recordings | Medium | Complete      | Task 210 (was B.36)   |
| 262 | Modern-Look Retrofit                 | Medium | In progress   | Tasks 261, 79, 83     |
| 263 | Stale Soft-Wrap Marks After an Erase | Small  | Complete      | None                  |
| 264 | Insert-Mode Text Never Wraps         | Small  | Complete      | Task 263              |
| 265 | Keyboard Pane Moves                  | Medium | Complete      | None; before Task 96  |
| 266 | Keys Reach the Shell Past a Surface  | Medium | Complete      | Task 83 (found it)    |
| 267 | A Covered Dialog Still Answers Keys  | Medium | Complete      | Task 83 (found it)    |
| 268 | URL Detection Cost and Caps          | Medium | Complete      | None (security fix)   |
| 269 | Fuzz the Consumers of Stored State   | Medium | Complete      | None                  |
| 270 | OSC 8 Link Hashing and Comparison    | Medium | Complete      | None (from Task 269)  |
| 272 | OSC 8 Link Memory in Scrollback      | Small  | Complete      | Lands in Task 270     |
| 271 | Line Feed With Left/Right Margins    | Small  | Complete      | 142, 195, 207, 213    |
| 273 | Held-Writer Recording Test Hang      | Small  | Complete      | Task 259 (its tests)  |
| 274 | A Time Limit for a Batch of Output   | Small  | Complete      | None (from 271.C1)    |
| 275 | Pane Freeze When a Program Ends      | Medium | Complete      | Task 274              |
| 276 | Copy and Resize Packed Scrollback    | Small  | Complete      | Task 269 (its tests)  |
| 208 | Nix Binary Cache (Cachix)            | Medium | Complete      | None                  |
| 277 | Docs Filter for `xtask-check`        | Small  | Complete      | None                  |
| 278 | Build Script Churn and `vergen`      | Medium | Complete      | None                  |
| 279 | The Right Checks for the Change      | Small  | Complete      | None (from Task 277)  |
| 280 | Dependency Bump Round                | Medium | Complete      | None                  |
| 281 | A Shortcut Replaces the Default      | Small  | Complete      | None (was B.147)      |
| 282 | Font Zoom Belongs to the Tab         | Small  | Complete      | None                  |
| 284 | Search Bar Border Left Behind        | Small  | Complete      | None; before 262      |
| 285 | Patched Versions on Advisories       | Medium | Complete      | None                  |
| 286 | Prune Superseded Build Units         | Medium | Complete      | None                  |
| 287 | A Commit Hook for the Spelling Gate  | Small  | Complete      | None (from 285)       |
| 288 | The Markdown Gate CI Does Not Run    | Small  | Complete      | None (from 287)       |
| 289 | Bounds on Reported Directories       | Small  | Complete      | None (from Task 276)  |
| 292 | Repeated Toasts Are Shown Once       | Small  | Complete      | None (maintainer)     |
| 293 | A Picker Window Fits Its Terminal    | Small  | Complete      | None (from Task 262)  |
| 294 | A Dead Last Pane Strands Its Window  | Medium | Complete      | None (265.C7)         |
| 296 | A Held Pane Behaves Like a Held Pane | Small  | In progress   | Task 294 (294.C3)     |

Tasks 82 and 83 absorb `FUTURE_PLANS.md` items B.3 and B.2 respectively. Task 261 absorbs B.13.
Task 258 absorbs B.79, Task 259 absorbs B.36 and Task 278 absorbs B.145.

Two scopes were corrected at activation against the code:

- **Task 96 is Medium, not Small.** A title band has to be agreed by three places that must not
  disagree about pane geometry, and it needs a new damage sample. See Task 96.
- **Task 78 is Large, not Medium.** The config layer it implies does not exist and cannot be a
  `ConfigPartial`. See Task 78.

### Task numbers are allocation order, not execution order

As recorded in `MASTER_PLAN.md`, freminal has never operated the global contiguous-prefix
invariant from `plan-sequencing-discipline`: task numbers here are allocation order and versions
carry execution order. Tasks 258–265 are therefore numbered above Tasks 78–96 while merging
before several of them. The merge order that matters is the one in the execution model below.

---

## Execution model

**Two foundations first, then feature lanes, with one PR open at a time.** CodeRabbit allows one
review per hour across all PRs, so development runs in parallel in separate worktrees while
finished branches queue locally in merge order.

```text
main
 ├── task-260/ui-action-foundation      (foundation, merges first)
 ├── task-261/chrome-painters           (foundation, parallel dev, merges second)
 │
 ├── task-81/search-cost                (independent of both foundations)
 ├── task-258/legacy-osc133-marker      (independent)
 ├── task-259/frec-gui-events           (independent)
 │
 ├── task-78/profiles        ─► task-80/ligature-toggle
 ├── task-83/command-palette            (forks from 260)
 ├── task-82/hints-mode                 (forks from 260 + 261)
 ├── task-79/theme-picker               (forks from 260 + 261)
 ├── task-265/pane-moves                (independent; merges before 96)
 ├── task-96/pane-title-bar             (forks from 261, after 265)
 └── task-262/modern-retrofit           (last: owns the surfaces 79 and 83 add)
```

Tasks 81, 258 and 259 touch none of the foundation's files and may run from the start.

### Ownership of contention regions

Nearly every task in this version adds a keybinding, and the UI tasks converge on four large
files. Ownership is assigned once, here, rather than negotiated per merge.

| Region                                                                                    | Owner                                                              |
| ----------------------------------------------------------------------------------------- | ------------------------------------------------------------------ |
| `freminal-common/src/keybindings.rs` (enum, `name`, `display_label`, `ALL`, `register_*`) | **Task 260**, which pre-allocates every v0.14.0 variant up front   |
| The action dispatch seam (`actions.rs`, `terminal/input.rs`)                              | **Task 260** for the unified path; later lanes only fill their arm |
| Window-overlay registration (`app_impl.rs`, `chrome_damage.rs`)                           | **Task 260**                                                       |
| Tab-bar code and its ~6,700-line test module in `menu.rs`                                 | **Task 261**                                                       |
| `settings.rs` Theme tab                                                                   | **Task 79**                                                        |
| A new Settings tab, `SettingsTab::ALL`, `draw_active_tab`                                 | **Task 78** (sequence its tab edit ahead of 79's)                  |
| `freminal-common/src/config.rs` overlay types                                             | **Task 78**; other lanes add plain fields only                     |
| Pane geometry (`pane_grid.rs`, `hidden_sizing.rs`)                                        | **Task 96**                                                        |
| `search.rs`                                                                               | **Task 81**                                                        |
| Pane tree operations (`panes/`); the five pane-move variants, their arms and defaults     | **Task 265**, merged before Task 96                                |

### Verification

Every implementation subtask in this version leaves these green, and names them:

```text
cargo xtask test
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo machete
```

`cargo xtask check-windows` runs before any PR touching `#[cfg(windows)]`, `portable-pty`, paths
or threads. Visual tasks additionally hand the maintainer a hands-on build early — tests and
reviews cannot judge how something looks, and the tab bar needed several rounds.

Callgrind instruction deltas gate the performance-sensitive work. Over +2% needs an explanation,
over +5% is fixed or escalated, and any growth in `Cell` or `Row` is a stop.

---

## Task 260 — v0.14.0 UI and Action Foundation

**New at activation (`R140.4`).** A no-behaviour-change foundation, so that three later lanes do
not each build an overlay and five do not each edit the same five keybinding sites.

What recon established:

- **No shared overlay abstraction exists.** Eleven overlays hand-roll the pattern with three
  different Escape/Enter mechanisms: the layout picker consumes keys from the frame's event list
  (`layout_picker.rs:202`), the command-history palette polls `key_pressed` without consuming
  (`command_history.rs:471`), and the search bar keys off focus loss (`search.rs:564`). The
  consent queue's is the most careful and is private to its module (`consent/mod.rs:603`).
- Only the layout picker has pure, tested key and selection logic — `key_effect`,
  `step_selection`, `resolve_keys`, `take_picker_keys` (`layout_picker.rs:134-220`) — and all of
  it is private to that file.
- Every new window-level overlay must add a line to `modal_other_than_layout_picker_open`
  (`app_impl.rs:5302`), a field to `DismissiblePresence` (`chrome_damage.rs:286-301`) and a line
  to `sample_dismissible_presence` (`app_impl.rs:5327`). Three lanes doing that independently
  conflict in the same few functions.
- **There is no central action dispatch.** Three routes exist: `dispatch_binding_action`
  (`terminal/input.rs:664`) for pane-local actions, `apply_deferred_action` (`actions.rs:951`),
  and menu clicks through `win.pending_menu_actions` → `dispatch_menu_action` (`actions.rs:736`).
- `pending_menu_actions` is a working programmatic entry point, but it **silently no-ops** for
  scroll, `Fold*`, `CopyLastCommandOutput` and `ClearScrollback`, which are handled only in
  `dispatch_binding_action` and hit a `=> return` arm in `apply_deferred_action`
  (`actions.rs:997-1003`). A palette built on it today would appear to do nothing for those.
- **Action applicability is not queryable.** Validity lives in inline `add_enabled` conditions in
  `menu.rs` (eight sites) and in match guards in `input.rs`; `ZoomPane` in `apply_deferred_action`
  has no pane-count guard at all. `KeyAction` has 67 variants, grouped only by comment banners,
  with no category accessor.

Scope: the shared overlay module (new, named for the concept per `freminal-module-cohesion`),
`layout_picker.rs`, `app_impl.rs`, `chrome_damage.rs`, `actions.rs`, `terminal/input.rs`,
`freminal-common/src/keybindings.rs`, `config_example.toml`.

Deliverables:

1. The pure filter-and-select-list decisions extracted from the layout picker into a shared
   module with its tests, and the layout picker switched onto it (behaviour unchanged).
2. One registration seam for window-level overlays, so a new overlay adds one entry rather than
   three scattered lines, with its damage sampling derived from that entry.
3. A single programmatic invoke path that can execute **any** `KeyAction`, closing the no-op gap,
   plus an applicability query a palette or menu can ask. The existing `add_enabled` conditions and
   match guards become callers of that query rather than a second copy of it.
4. Every `KeyAction` variant v0.14.0 will need, pre-allocated with its default binding and a
   dispatch arm, so later lanes fill in an arm instead of editing five append-style sites.

Open for the lead (`Q260.x`): whether a mutual-exclusion rule between overlays belongs in the
foundation or per overlay (the picker's `picker_cover` is bespoke today); whether the
command-history palette migrates onto the shared helper in this task or later; and the exact set
of pre-allocated variants, which depends on the other leads' first passes.

Prohibitions: no behaviour change. No new feature surface. Do not restyle anything — that is
Task 261.

### Task 260 activation pass: corrections to the recon

**Status: every `Q260.x` is ruled (see "Task 260 rulings"); implementation in progress.** Line
numbers are against `75db1a12`.

- **A `KeyAction` variant has more than five edit sites.** Besides the enum, `name`,
  `display_label`, `ALL` and `register_*`, it needs an arm in `FromStr`, a doc comment (the
  site-data export fails without one), an arm in the exhaustive `apply_deferred_action`, and the
  count assertion in `key_action_all_count`.
- **A variant is user-visible as soon as it is in `ALL`.** Settings → Keybindings lists every entry
  (`settings.rs:3046`), as do the JSON schema and the nightly `keybindings.json`.
- **A default binding on an unfinished action is a behaviour change.** Every bound key is consumed
  (`terminal/input.rs:652`), so binding Ctrl+Shift+P to a stub stops that key reaching the program.
  Deliverable 4 as worded therefore contradicted the prohibition; `R260.2` amends it.
- **The eight `add_enabled` sites in the menus cover six actions**: Reload Config, Close Tab,
  Remove Tab from Group, Collapse Tab's Group (two sites), Close Pane and Zoom Pane. The eighth is
  the "Recording to" label.
- **A menu condition is not always the key's condition.** Close Pane is greyed out with one pane,
  while the bound key then closes the tab or the window. See `R260.3`.
- **The menu queue drains before the pane loop** (`app_impl.rs:2978`), not during the active pane's
  input processing as the comment at `window.rs:537` says. The loop then follows reflows and resets
  `scroll_offset` from the snapshot (`app_impl.rs:3431-3434`), so an invoke path must do both
  itself first.
- **The scope list omits files the deliverables need**: `gui/mod.rs`, `window.rs` and the dropdown
  part of `menu.rs`. `R260.1` grants them.

### Task 260 subtasks

Two chains: **260.1 → 260.2** (overlays) and **260.3 → 260.4 → 260.5 → 260.6** (actions). They share
only `mod` lines in `gui/mod.rs`, so they could run concurrently in separate worktrees.
Recommended: run them serially in the task worktree, in numeric order. Within a chain nothing is
parallel.

Every subtask is IMPLEMENTATION, ends with the suite green, and runs:

```text
cargo xtask test
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo machete
```

`cargo xtask check-windows` and `cargo xtask ci` run once, before the PR. "Existing tests unchanged"
means no assertion is edited; an import path or a renamed type may be. An implementer that needs a
file outside its list stops and reports.

#### 260.1 — Extract the select-list decisions

**Done.** The picker's own tests are unchanged apart from the moved ones.

- **Files:** new `freminal/src/gui/select_list.rs`; `layout_picker.rs`; one `mod` line in
  `gui/mod.rs`.
- **Change:** move `PickerKey`, `KeyEffect`, `Step`, `SelectionMove`, `step_selection`,
  `clamp_selection`, `key_effect`, `resolve_keys`, `picker_key` and `take_picker_keys` into the new
  module under list-neutral names (`ListKey`, `ListEffect` with `Choose` for `Load`,
  `take_list_keys`). Add `filter_by_label`, the ASCII-case-insensitive substring filter, taking the
  label accessor as a parameter; `filter_layouts` becomes a call to it. Drawing, focus handling and
  row painting stay in `layout_picker.rs`.
- **Tests:** the pure tests move with the code. New: keys after a deciding key are dropped; a
  modified key stays in the event list; a selection past the end wraps on Up.
- **No behaviour change shown by:** the picker's headless-frame tests (typing then Enter, press
  order, modified Enter, row clicks, cover) passing unchanged.

#### 260.2 — One registration seam for window overlays

**Done.** `PickerCover` became the shared `OverlayCover`, and `overlay_cover` serves any overlay
that yields. The benchmark named below does not sample presence, so it could not show this change.
Measured instead with an uncommitted callgrind probe of one presence comparison plus one
`modal_open`: 74.5 instructions before, 78.7 after, with no allocation. That is about four
instructions a frame.

- **Files:** new `freminal/src/gui/window_overlay.rs`; `app_impl.rs` (5294–5342 and the call sites
  of those functions); `chrome_damage.rs` (`DismissiblePresence` and its tests); `layout_picker.rs`
  (`picker_cover`, `show_layout_picker`); one `mod` line in `gui/mod.rs`.
- **Change:** add `enum WindowOverlay` with `ALL` in priority order, layout picker last. Exhaustive
  matches give each entry its open predicate and its `PresenceSource`: `Sampled`, or
  `CoveredElsewhere` for the tab rename and group editors, which `OpenPopup` and the tab-bar popup
  already report. `modal_open`, `modal_other_than_layout_picker_open` and the presence sample are
  derived by iterating `ALL`. `DismissiblePresence` holds a small `OverlaySet` for the sampled
  overlays and keeps `consent_prompt` (an id, so a replaced prompt still registers) and `any_toast`
  as separate fields. A query answers whether anything of higher priority than a given overlay is
  open; `picker_cover` becomes a wrapper over it plus `pane_overlay_open`.
- **Result for later lanes:** one variant, its place in `ALL`, and the arms the compiler asks for,
  all in one file.
- **Tests:** each overlay, opened alone, makes `modal_open` true; each `Sampled` one changes the
  presence sample and each `CoveredElsewhere` one does not; `ALL` holds every variant once; the
  picker is covered by every other entry.
- **No behaviour change shown by:** the picker cover tests and the modal tests in `app_impl.rs`
  passing unchanged. The `DismissiblePresence` field tests build the struct by field name, so their
  construction is rewritten with the same cases and expected results. The presence sample runs
  twice per frame: capture callgrind for `bench_damage_decision` ID `stage_chrome_steady_frame`
  before and after, with the plan's +2% / +5% limits.

#### 260.3 — Pre-allocate the v0.14.0 `KeyAction` variants

**Done.** Their doc comments, which the JSON schema and the website publish, say each does nothing
yet; the lane that implements one rewrites its text.

- **Files:** `freminal-common/src/keybindings.rs`; `actions.rs` (the no-op arm and its test).
- **The one exception to "no behaviour change"** (`R260.4`): the three names are accepted in
  `[keybindings]` and listed in Settings → Keybindings and the nightly `keybindings.json`, and do
  nothing yet.
- **Change:** add the variants of `R260.4` at every site listed above, with **no default binding**. One
  shared arm in `apply_deferred_action` traces and returns without requesting a frame. Reserved
  combinations are recorded in a comment beside `register_misc_bindings`, stating the reason and no
  task numbers.
- **Tests:** name, label and parse round trip per variant; each is unbound by default; each requests
  no frame. The count assertion rises from 67.
- **No behaviour change shown by:** `default_binding_total_count` still asserting 50, so no key is
  newly consumed. `cargo xtask site-data` must also succeed.

#### 260.4 — One invoke path for any `KeyAction`

**Done**, with `260.C5` fixed here. The Copy arm moved unchanged into its own function to keep the
exhaustive match within the line limit.

- **Files:** `actions.rs`; `terminal/input.rs` (visibility of `dispatch_binding_action` and
  `ResetRefusal` only); `window.rs` (the comment at 537 only).
- **Change:** `dispatch_menu_action` sends the scroll actions, `ClearScrollback`, the folds and the
  two command-output copies to `dispatch_binding_action` for the active pane. Before that it loads
  the pane's newest snapshot, calls `follow_reflow`, and sets `scroll_offset` from the snapshot, as
  the pane loop does. The existing `Copy`, `Paste`, `SelectAll` and `ResetTerminal` arms stay as
  they are. Everything else still goes to the deferred queue. Make the match exhaustive, so a new
  variant must choose a route.
- **Must not change:** the no-op arms in `apply_deferred_action`. A key-originated action can reach
  them when the active pane is no longer the one the key was pressed in.
- **Known limit, documented on the function:** each scroll is computed from the published snapshot,
  so two scrolls queued in one frame move the view once.
- **Tests:** for each newly routed action, the menu queue and the bound key send the same
  `InputEvent`s and leave the same `ViewState` from the same start; a copy invoked with an unapplied
  reflow names the right rows; a scroll starts from the snapshot's offset, not a stale local one; no
  active pane is a quiet no-op.
- **No behaviour change shown by:** existing dispatch and menu tests passing unchanged, and no menu
  entry queuing any newly routed action today (the pushes in `menu.rs` are Copy, Paste, Select All,
  Find, Reset Terminal, Reload Config and the three zooms).

#### 260.5 — The applicability query

**Done**, in one commit with 260.6: alone, the query has no production caller and fails the
dead-code lint.

- **Files:** new `freminal/src/gui/action_applicability.rs`; `terminal/input.rs` (the pane-local
  half, beside the helpers it uses, and the `ScrollToBottom` guard); one `mod` line in `gui/mod.rs`.
- **Change:** `action_applicability(action, …) -> ActionApplicability { Applies, DoesNothing }`.
  The guarantee is one-sided: `DoesNothing` means invoking now has no useful effect;
  `Applies` may still turn out to change nothing. `DoesNothing` is returned for exactly:
  - Close Tab, Next Tab, Previous Tab and the tab moves with one tab; Switch to Tab N with fewer
    than N tabs;
  - Remove Tab from Group with no group; Collapse Tab's Group with no group or no other tab to show;
  - Zoom Pane and the pane focus and resize actions with one pane;
  - Reload Config with no config layers; Force Close with no prompt open;
  - Copy with no selection; Search Next and Previous with no matches;
  - scrolling with nothing to scroll in that direction;
  - Fold Previous Command and the command-output copies with no target block; Unfold All with
    nothing folded; Reset Terminal in a pane whose program has exited;
  - every variant from 260.3, until its lane implements it.
- **Guards:** `ScrollToBottom` calls the shared predicate. The `Copy` guard stays, because it binds
  the selection's endpoints.
- **Tests:** each condition from both sides; a table over `KeyAction::ALL`; and for pane-local
  actions, `DoesNothing` implies `dispatch_binding_action` leaves `ViewState` unchanged and sends
  nothing (Unfold All, which always resends the scroll window, is the named exception).
- **No behaviour change shown by:** nothing outside the `ScrollToBottom` guard calling the query
  yet, and the existing scroll tests passing unchanged.

#### 260.6 — Menu conditions call the query

**Done.** The enabled-state test (in `action_applicability.rs`, beside the query) was run against the
old conditions first and passed unmodified after the switch.

- **Files:** `menu.rs` lines 855–1117 only (Session, Tab and Pane menus) and new tests for them.
- **Change:** Reload Config, Close Tab, Remove Tab from Group, Collapse Tab's Group and Zoom Pane
  take their enabled state from the query. Close Pane keeps its stricter rule as a named policy
  returning an enum, with the reason stated in the source (`R260.3`). No entry that is always enabled today becomes conditional.
- **Tests:** written first and passing against the old conditions: each entry's enabled state with
  one and several tabs, one and several panes, grouped and ungrouped, with and without a config
  file.
- **No behaviour change shown by:** those same tests passing unmodified after the switch.

### Task 260 rulings

All taken 2026-12-26.

- **`R260.1` (orchestrator, on `Q260.1`)** — scope granted: `gui/mod.rs` (`mod` lines only),
  `gui/window.rs` (the comment at 537 only), and `menu.rs` 855–1117, conditions only and no
  styling. Task 261 owns `menu.rs` from 1164.
- **`R260.2` (orchestrator, on `Q260.2`)** — the pre-allocated variants ship **unbound** with a
  no-op arm. Each feature lane adds its own `register_*` line when its action becomes real. **This
  amends deliverable 4 above**, which asked for default bindings.
- **`R260.3` (orchestrator, on `Q260.3`)** — applicable means "invoking it now would do something".
  Close Pane keeps its stricter menu-only rule; the divergence is explicit, named, not a bare
  `bool`, and explained in the source.
- **`R260.4` (maintainer, on `Q260.4`)** — pre-allocate `OpenCommandPalette`, `EnterHintsMode` and
  `ToggleLigatures`. That they are listed in Settings and the nightly data while doing nothing is
  accepted: v0.14.0 ships atomically, so stable users never see it, and `DESIGN_DECISIONS.md`
  records that nightly shows unreleased behaviour. **This is the single exception to the
  no-behaviour-change claim.** Task 78 adds its own variant once its concept is named.
- **`R260.5` (orchestrator, on `Q260.5`)** — reservations for the lanes to implement; 260 binds
  nothing. `OpenCommandPalette`: Ctrl+Shift+P (already reserved in code comments).
  `EnterHintsMode`: Ctrl+Shift+E (free, and kitty's own hints binding). `ToggleLigatures`: stays
  unbound, like the fold actions.
- **`R260.6` (orchestrator, on `Q260.6`)** — one total priority order for overlays, stated once.
- **`R260.7` (orchestrator, on `Q260.7`)** — command history does not move onto the shared list in
  this task.
- **`R260.8` (maintainer, on `260.C6`)** — it is a bug: a key-bound or palette-invoked Save Layout
  must open the name prompt exactly as the menu does. Fixed in Task 83, not here.

### Task 260 questions

Kept as the record of what was asked; the rulings above answer them.

- **`Q260.1` (ENGINEERING) — may the scope include three more places?** One `mod` line per new
  module in `gui/mod.rs`; the comment at `window.rs:537`; and `menu.rs` 855–1117, which is outside
  Task 261's 1164–3680 region. **Recommend yes.** Without `menu.rs`, deliverable 3's "existing
  conditions become callers" cannot be met and 260.6 is dropped.
- **`Q260.2` (ENGINEERING) — do pre-allocated variants ship with their default binding?**
  **Recommend no**: unbound here, with each lane adding its one `bind` line and its
  `config_example.toml` entry when the action works. This amends deliverable 4. What stays visible
  is a Settings and nightly-website row for an action that does nothing yet. Accept that; the
  alternative is a filter in `settings.rs` and the exporter that is later removed.
- **`Q260.3` (ENGINEERING) — what does "applicable" mean?** **Recommend** "invoking it now would do
  something", as listed in 260.5, with Close Pane's stricter menu rule kept in the menu. Gating the
  key on the menu's rule would stop Ctrl+Shift+W closing a single-pane tab.
- **`Q260.4` (ENGINEERING, for the orchestrator to reconcile) — which variants?** Proposed:
  - `OpenCommandPalette` (Task 83): firm.
  - `EnterHintsMode` (Task 82): firm. One entry point; the action per pattern is chosen inside the
    mode, unless Q82 wants separate copy and open entries.
  - `ToggleLigatures` (Task 80): firm.
  - A profile-switch action (Task 78): needed, but its name waits on Q78's word for the concept.
    Allocate it here only if that is ruled first; otherwise Task 78 adds it.
  - None for Tasks 79, 81 and 96. Theme preview lives in Settings, search already has its actions,
    and Task 96 has not decided whether it has a toggle or a rename.
- **`Q260.5` (PRODUCT) — which combinations are reserved?** **Recommend** Ctrl+Shift+P for the
  palette (already reserved in code comments), Ctrl+Shift+E for hints, and none for ligatures.
  Ctrl+Shift+E is free among the defaults; Ctrl+Shift+G is avoided because `config_example.toml`
  suggests it for tab groups. This does not block 260.3 if `Q260.2` is ruled as recommended.
- **`Q260.6` (ENGINEERING) — does overlay exclusion belong here?** **Recommend yes, as an order
  only**: an overlay that yields does so only to those before it in `WindowOverlay::ALL`. If two
  overlays each yielded to all others, both would hide while terminal input stayed suppressed.
  Existing dialogs do not yield today and would not start to. Whether two dialogs may be open
  together is unchanged.
- **`Q260.7` (ENGINEERING) — does command history move onto the shared list now?** **Recommend no.**
  It would change behaviour: today it accepts modified Enter and arrows, applies keys to the list as
  it was before this frame's typing, and does not scroll the selection into view. Schedule it as
  `260.C1`.

Dismissed: **converging every Escape/Enter mechanism.** New list overlays use the picker's
consume-from-the-event-list form. Search closes on focus loss and consent ignores a prompt's first
frame, each for its own reason, and changing either changes behaviour.

### What Task 260 will not change

Each line is checkable in the final diff or by a named test.

- No key is newly consumed: the default map keeps its 50 bindings, combination for combination.
- No menu entry, label, order or enabled state changes.
- Dialog, picker, search, command-history and consent behaviour is unchanged, including which may
  be open together and which key closes each.
- Every overlay that suppresses terminal input today still does, and no other does.
- The conditions under which a presence change forces a full repaint are unchanged.
- No colour, spacing, font or widget changes.
- No config option is added, removed or given a new default.
- Nothing changes in the tab-bar region of `menu.rs`, `settings.rs`, `search.rs`,
  `chrome_style.rs`, the emulator or the buffer.

**The single exception (`R260.4`):** the three new action names are accepted in `[keybindings]` and
appear in Settings and the nightly website data. Binding one consumes its key and does nothing until its
lane lands. The PR therefore takes the `no-changelog` label, and each lane writes the fragment for
its own action.

### Task 260 cleanup entries

All were found by reading, not by running the application. None is fixed by a 260 subtask unless
stated. The orchestrator confirmed every home on 2026-12-26.

- **`260.C1` — command-history list handling** (`command_history.rs:421-498`). Text and Enter in the
  same frame submit from the unfiltered list, and moving past the visible rows does not scroll to
  the selection. Fix: move it onto `select_list` with tests for both. **Home: `FUTURE_PLANS.md`
  B.83**, since `R260.7` keeps it out of this task.
- **`260.C2` — Close Tab on the only tab can prompt for a close that then does nothing**
  (`close_guard.rs:303`). The guard checks for a running command before anything checks the tab
  count, and `TabManager::close_tab` then refuses. Reachable by a bound key. Fix: return early with
  one tab, plus a regression test. **Home: Task 83**, whose palette exposes the action. **Fixed in
  83.1.**
- **`260.C3` — Zoom Pane differs between menu and key** (`menu.rs:1108`, `actions.rs:1224`). Only
  the key path calls `forget_sent_size` on every pane. Whether the menu path shows a wrong size was
  not checked. **Home: Task 96. Refuted as a bug in 96.2:** the menu path was right. Each frame compares
  every pane's grid with the size last sent, so forgetting the size only sent a second, identical
  resize to panes whose size had not changed. The two copies became one function, without that step,
  as a tidy-up.
- **`260.C4` — Zoom Pane has no pane-count guard on the key path** (`actions.rs:1224`). A lone pane
  can be marked zoomed, and `spawn_split_pane` was not seen to clear the mark, so a later split may
  leave the new focused pane hidden. The split half is fixed: a split now ends the zoom (`78.C22`).
  **Home: Task 96. Fixed in 96.2, and wider than recorded.** Three routes left a lone pane zoomed, each
  reproduced by a failing test first: the key on a lone pane, the only other pane's program exiting,
  and the only other pane being closed by hand.
- **`260.C5` — wrong comment on `pending_menu_actions`** (`window.rs:537`). **Fixed in
  260.4.**
- **`260.C6` — Save Layout differs between menu and key** (`actions.rs:1296`, `menu.rs:709`). The
  menu asks for a name; the action saves at once under a timestamp, because the same action is also
  the prompt's own confirmation. A palette entry would inherit that. Ruled a bug (`R260.8`).
  **Home: Task 83. Fixed in 83.2.**
- **`260.C7` — the modal skill describes the old registration**
  (`.opencode/skills/freminal-modal-input-suppression/SKILL.md`, Part 1). It tells authors to add a
  line to the `ui_overlay_open` expression; a window overlay now registers as a `WindowOverlay`
  variant, and the pane-level overlays are unchanged. Found by the branch review; skill files are
  outside this task's scope. **Fixed in this task's pull request** by the orchestrator, on the
  maintainer's authorisation, because Tasks 79, 82 and 83 each add an overlay and would otherwise
  read the superseded Part 1 as their instructions. Part 1 now describes the `window_overlays!`
  registration, `presence_source`, the total priority order and the per-pane exception; the closing
  section records that the type system forces registration for a window overlay but not for a
  per-pane one.
- **`260.C8` — Force Close can answer a prompt that was never drawn** (`actions.rs`, the
  `ForceClose` arm; `consent/outcome.rs`, `forced_close_outcome`). The arm sets
  `pending_force_close` at the end of one frame and the next frame consumes it. If `ForceClose` and
  then `CloseTab` are applied in one frame, the close prompt opens after the flag is set and is
  confirmed before it is drawn. That contradicts the function's own doc, which says a prompt the
  user cannot see is never answered by a key. Pre-existing, found by review of the code, and not
  moved by Task 260. It needs both actions in one frame, which becomes practical once something can
  invoke several actions at once. Fix: let Force Close answer only a prompt that has been drawn,
  plus a test applying both actions in one frame. **Home: Task 83.** **Closed in 83.1:** the queue
  already answered only a prompt that had been drawn; the test now proves it, and fails when that
  condition is removed.

---

## Task 261 — Chrome Painter Idiom and Chrome Font

**New at activation (`R140.2`), absorbing `FUTURE_PLANS.md` B.13.** The maintainer's observation
is that everything outside the tab bar looks generic. Recon identified why, and it is two separate
causes.

What recon established:

- **There is no `ChromeStyle` type.** The system is `StyleProfile` (`Modern`/`Retro`,
  `gui_theme.rs:37`), `GuiTheme` (geometry only — radii, strokes, spacings, paddings;
  `gui_theme.rs:145`), and `chrome_style::build_visuals` (`chrome_style.rs:200`) mapping those plus
  the palette's `ChromeRole`s onto `egui::Visuals`.
- **The global layer already works.** Every stock-egui surface inherits the profile's radius,
  spacing, palette and accent through `build_visuals` and `apply_chrome_spacing`
  (`chrome_style.rs:361`). The genericness is not a missing theme.
- **The modern idiom is bespoke to tabs.** `TabGeometry::of(profile)` (`tab_geometry.rs:292`) is
  the only place `StyleProfile` is matched for shape, and the pill look lives in `tab_frame`
  (`menu.rs:2585`), `paint_tab_frame` (`:3461`), `paint_group_chip` (`:3602`) and
  `show_tab_close` (`:3352`) — all private or `pub(super)` and coupled to `TabLook`. There is no
  generic pill, card, row or surface painter.
- **The chrome font is still epaint's built-in Ubuntu Light**, because `setup_font_files` only
  overrides `FontFamily::Monospace`. This is B.13's first half, and it is a large part of why
  chrome reads as generic. B.13 already records the intended design: a toolkit-agnostic `UiFont`
  on `GuiTheme` (Modern proportional, Retro monospace) mapped to egui families in `fonts.rs`. A
  proportional face must clear the bundled-font licence gate.
- **Pane borders ignore the system entirely** — hard-coded `Color32::from_gray(80)` and
  `theme.ansi[12]`, with hard-coded yellows for broadcast (`app_impl.rs:4196-4211`), and the
  broadcast label is hard-coded colours at `FontId::monospace(10.0)` (`:4313-4330`).

Scope: `freminal/src/gui/chrome_style.rs`, `tab_geometry.rs`, the tab-painting region of
`menu.rs` (1164–3680) and its tests, `fonts.rs`, `freminal-common/src/gui_theme.rs`, and the
pane-border block of `app_impl.rs`.

Deliverables:

1. The pill, row, hover-reveal and icon idioms lifted out of tab-specific code into profile-keyed
   painters other surfaces can call, with the tab bar re-expressed in terms of them and its look
   unchanged.
2. The `UiFont` half of B.13: a chrome font that is part of the style rather than epaint's
   default, subject to the licence gate.
3. Pane borders and the broadcast label moved onto `ChromeRole` colours.

Open for the lead (`Q261.x`): whether a proportional face clears the licence gate, and which one
(this is a maintainer question, not an engineering one); whether B.13's menu-bar hover-switch
half belongs here or stays deferred; and how far `build_visuals` itself should move, given that
the tab-bar contrast tests and `Retro` both key off it.

Prohibitions: `Retro` must keep working, and every bundled theme's contrast tests must still
pass. Do not retrofit settings, search or menus here — that is Task 262. Any newly painted text
carries a `widget_info` entry: across `freminal/src` there is exactly one today
(`menu.rs:3592`), and replacing a label with paint silently drops it from the accessibility tree.

### Task 261 activation (2026-12-26)

Written against `75db1a12`; line numbers are as of that commit. Every `Q261.x` was ruled the same
day (see "Rulings" below), and the subtasks here are as amended by those rulings.

#### Corrections to the recon above

- **B.13's hover-switch half is already fixed upstream.** In the pinned egui 0.38.1 a
  `MenuButton` inside an `egui::MenuBar` opens on hover while a sibling menu is open, and
  `show_menu_bar` (`menu.rs:565`) uses exactly that. A headless pass over a two-menu bar confirmed
  it: click the first, hover the second, the second opens; with none open, hover opens nothing.
  B.13's text describes an older egui.
- **`tab_frame` reads `egui::Visuals`, not `ChromeRole`.** The roles reach it through
  `build_visuals`. The painters keep that route, so they need no palette parameter.
- **A new proportional face is not confined to `fonts.rs`.** `TAB_MIN_WIDTH`, `TAB_MAX_WIDTH` and
  `OVERFLOW_MENU_MAX_WIDTH` (`tab_strip_layout.rs:37-63`) were derived from the chrome font's
  average advance and are guarded by tests there. See `Q261.1` and `Q261.3`.
- **The scope list is short by several files.** See `Q261.3`.
- **`ChromeRole` has no warning role**, and on some themes `Accent` is a weaker pane highlight than
  today's `ansi[12]`. See `Q261.5`.

#### Proposed painter API

A new module, `freminal/src/gui/chrome_paint/`, one concept per file. The painters take the shape
from the profile and the colours from the live `Visuals`. Names may change in review; the split
between painters and tab-only geometry should not.

| Item                                     | What it is                                                                                                                  | Lifted from                                             |
| ---------------------------------------- | --------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------- |
| `ChromeShape::{Soft, Hard}`              | The shape family, from `ChromeShape::of(StyleProfile)`; replaces the profile match in `TabGeometry`                         | `TabShape`, `TabGeometry::of`                           |
| `SurfaceLook::{Selected, Hovered, Idle}` | The state of an item; changes colours, never geometry                                                                       | `TabLook`                                               |
| `ChromeShape::item_frame(ui, look)`      | The `egui::Frame` of a pill or square item, the same size in every look                                                     | `tab_frame`, `tab_stroke_width`                         |
| `clipped_row(ui, layout, contents)`      | A row that clips its content and never grows its parent                                                                     | `show_clipped_row`                                      |
| `Reveal::{Shown, Reserved}`              | Whether a hover-revealed control is drawn, or only its room is kept                                                         | `CloseButton`                                           |
| `close_button(ui, shape, reveal, ink)`   | The round-target button, with the rule that a press which began before it appeared belongs to its parent                    | `show_close_button`, `allocate_close_hit`, `CloseDrawn` |
| `count_badge(ui, text, size, ink)`       | A count in a round pill, with its `widget_info`                                                                             | `show_chip_count`                                       |
| `item_row(ui, shape, state, label, ...)` | **New.** A full-width selectable list row built on `item_frame` and `clipped_row`, exposed as a selectable label            | None                                                    |
| `card_frame(ui)`                         | **New.** The frame of a floating panel: window fill, border, radius, shadow                                                 | None                                                    |
| `PaneBorderInk::of(palette, broadcast)`  | Focused and unfocused border colours, and the broadcast label's pair; takes the palette because `Visuals` has no equivalent | `app_impl.rs:4196-4211`, `:4315-4316`                   |

`TabGeometry` keeps what only a tab strip has: the gap, dividers, bar spacing, panel frame, group
line and bell underline. The tab bar's drag, rename and grouping code does not move.

#### Surfaces the painters serve

| Surface                          | Task | Uses                                                                                           |
| -------------------------------- | ---- | ---------------------------------------------------------------------------------------------- |
| Tabs and group chips             | 261  | `item_frame`, `clipped_row`, `close_button`, `count_badge`                                     |
| Pane borders, broadcast label    | 261  | `PaneBorderInk`                                                                                |
| Theme list, palette editor panel | 79   | `item_row` with a hovered look distinct from selected (hover previews), `card_frame`           |
| Hint labels                      | 82   | The pill shape and a fill/text ink pair; drawn over cells, so it lays itself out               |
| Command palette                  | 83   | `card_frame`, `item_row` with a trailing key-binding column and a disabled state               |
| Pane title band                  | 96   | `item_frame` colours for focused and unfocused, `clipped_row`, `close_button`, `PaneBorderInk` |
| Settings, search, menus          | 262  | `card_frame`, `item_row`, `close_button`                                                       |

Two needs follow for 261.5: `item_row` has a disabled state, and it has room for trailing content.

#### How "the look is unchanged" is demonstrated

Three independent checks. Each lift subtask (261.2–261.4) must pass the first two:

1. **Recorded shapes.** 261.1 records every shape the real `show_tab_bar` paints over a matrix of
   profiles, themes, scale factors and tab states. A lift must leave the record byte-identical, and
   the record file must not appear in its diff.
2. **The existing tests, unedited.** `menu.rs` and `tab_geometry.rs` tests may change only in the
   path or name of a moved item. A changed expected value is a stop.
3. **Hands-on.** Checkpoint `V1` below. Neither check above can judge appearance.

The record is a branch-only tool: it depends on exact float output, so 261.10 deletes it, and the
permanent guards are the recipe tests each painter gains.

#### Order

```text
261.1 ─► 261.C3 ─► 261.2 ─► 261.3 ─► 261.4 ─► 261.5 ─► V1
V1 ─► 261.6 ─► 261.7 ─► V2 ─► 261.8 ─► V3 ─► 261.9 ─► 261.10
```

261.1–261.5 edit the same region of `menu.rs` or the same new module, so they are strictly serial.
Once 261.2 has created the module, 261.8 shares only its `mod` lines with the others, so it could
run at the same time in a second worktree; in this one worktree it runs in sequence. 261.9 edits
the `menu.rs` test module, so it is logically independent but not file-parallel.

**Hands-on checkpoints.** Work stops at each until the orchestrator says to continue: `V1` the
lifted tab bar beside `main`, and the gallery's rows and cards; `V2` the chrome font in both
profiles; `V3` pane borders and broadcast mode on a dark theme, a light theme and `xterm-default`.
The lead does not open windows itself.

Every subtask runs the version's three verification commands, referred to below as **the suite**:
`cargo xtask test`, `cargo clippy --workspace --all-targets --all-features -- -D warnings` and
`cargo machete`.

#### 261.1 — Record the tab bar's current look and cost

- **Scope:** the `#[cfg(test)]` module of `menu.rs`; one new record file,
  `freminal/src/gui/testdata/tab_bar_look.txt`. No production code.
- **What:** using the existing `bar_frame_at` route, dump every painted shape in order (kind, rect,
  clip, fill, stroke, radius, text, text colour) for: both profiles; `catppuccin-mocha`,
  `catppuccin-latte` and `xterm-default`; scale factors 1.0, 1.25 and 2.0; and the states active,
  idle, hovered, belled, close button hovered, renaming, tab dragged, chip expanded, chip collapsed
  with a count, chip dragged and overflowing. Compare the dump with the file. Capture the
  `tab_bar` bench group on this commit.
- **Deliverable:** the test, the record, and the bench numbers in this section.
- **Verification:** the suite. The test fails when one fill, one radius and one offset are each
  altered by hand (then restored). Two consecutive runs give the same dump.
- **Prohibitions / stop:** do not rewrite existing helpers. Stop if the dump is not deterministic.
- **Done (2026-12-26).** 216 scenarios (2 profiles, 3 themes, 3 scale factors, 12 states). The record
  holds a fingerprint per scenario over exact coordinates; `FREMINAL_TAB_BAR_LOOK=<dir>` writes the
  shapes in full. A changed fill, a radius of 7 for 8 and a gap of 4.05 pt for 4 each failed the
  three tests of the profile concerned. Baseline, from a kept binary so that later runs can be
  interleaved with it:

  | `tab_bar/`           | Median   |
  | -------------------- | -------- |
  | `few_tabs/4`         | 19.29 µs |
  | `overflow/40`        | 38.46 µs |
  | `groups/12`          | 48.60 µs |
  | `overflow_groups/40` | 46.10 µs |
  | `long_titles/8`      | 33.06 µs |
  | `mid_drag/8`         | 32.47 µs |

#### 261.2 — The item frame and the clipped row

- **Gated by:** `Q261.2`, `Q261.3`.
- **Scope:** new `chrome_paint/mod.rs` and `chrome_paint/surface.rs`; the `mod` line in
  `gui/mod.rs`; `tab_geometry.rs`; `menu.rs` 177–199 and 1164–3680, and its tests.
- **What:** add `ChromeShape`, `SurfaceLook`, `item_frame` and `clipped_row`. `tab_frame` and
  `paint_group_chip` call them; `TabGeometry` holds a `ChromeShape`; `TabShape` and `TabLook` are
  removed. Correct the stale doc comments of `261.C1`.
- **Deliverable:** the painters, with recipe tests giving the exact fill, stroke, radius and margin
  for each shape and look, and a test that every look has the same total margin.
- **Verification:** the suite; the record unchanged; the `tab_bar` benches against 261.1.
- **Prohibitions / stop:** no colour, size or spacing change; no visibility wider than
  `pub(in crate::gui)`. Stop if the record changes, or if a bench regresses past 15%.
- **Done (2026-12-26).** The record is unchanged. Benches against 261.1, interleaved: every one within
  ±2%. `few_tabs/4` first read +12.8% on a loaded machine; five back-to-back pairs then gave about
  1% faster each time. `TabShape`, `TabLook`, `tab_frame`, `tab_stroke_width` and `show_clipped_row`
  are gone from the tab bar. `261.C1` done.

#### 261.3 — The hover-revealed icon button

- **Scope:** new `chrome_paint/close_button.rs`; `tab_geometry.rs`; `menu.rs` 1164–3680, its
  `CloseDrawn` type (`:221-275`) and its tests.
- **What:** move `CloseMark`, the `CLOSE_*` constants, `CloseDrawn`, `allocate_close_hit` and
  `show_close_button` into `close_button`, taking a `Reveal` and an ink pair. Whether to reveal
  stays the caller's decision (`close_button_of` stays in the tab bar).
- **Deliverable:** the painter; the moved geometry tests; a test through `close_button` alone that a
  press which began on the reserved room does not click.
- **Verification:** the suite; the record unchanged; the `tab_bar` benches against 261.1.
- **Prohibitions / stop:** do not change the hit area, the press rule or the cursor affordance. The
  missing accessible name is `261.C4`, not a side effect here. Stop if the record changes, or if a
  bench regresses past 15%.
- **Done (2026-12-26).** The record is unchanged; every bench is within ±0.7% of 261.1 (minimum of
  five interleaved passes, used from here on because the machine is shared). The painter is named
  `close_button`, in `chrome_paint/close_button.rs`: what exists draws one hand-placed cross, and a
  version for any icon would have had no caller.

#### 261.4 — The count badge

- **Scope:** new `chrome_paint/badge.rs`; `menu.rs` 1164–3680 and its tests.
- **What:** move `show_chip_count` to `count_badge`, taking the text and an ink pair and keeping its
  `widget_info`. `show_chip_content` calls it.
- **Deliverable:** the painter, with tests for its minimum width, height cap and accessible value.
- **Verification:** the suite; the record unchanged; the `tab_bar` benches against 261.1, with
  `groups/12` and `overflow_groups/40` recorded here as the lift's result.
- **Prohibitions / stop:** the existing per-theme count contrast test stays as it is. Stop if the
  record changes, or if a bench regresses past 15%.
- **Done (2026-12-26).** The record is unchanged. Against 261.1, minimum of five interleaved passes:
  `groups/12` 48.28 to 48.19 µs (-0.2%), `overflow_groups/40` 46.29 to 45.54 µs (-1.6%), every
  other bench within ±1%.

#### 261.5 — The list row and the card, shown in the gallery

- **Gated by:** `Q261.3`, `Q261.4`.
- **Scope:** new `chrome_paint/row.rs`; `chrome_paint/surface.rs`; `chrome_preview.rs`;
  `freminal/examples/chrome_gallery.rs`.
- **What:** add `item_row` (selected, hovered, idle and disabled; optional trailing content;
  selectable-label `widget_info`) and `card_frame`. The gallery draws a card holding a list of rows
  in every state, for both profiles, through `chrome_preview`.
- **Deliverable:** the painters, the gallery section, and tests: a row's height is the same in every
  state; its text clears 4.5:1 on its own fill in every bundled theme and both profiles, except in
  the disabled state; the row appears once in the accessibility tree with its selected state.
- **Verification:** the suite. Then checkpoint `V1`.
- **Prohibitions / stop:** no product surface adopts them here (Tasks 79, 83 and 262 do). No
  `#[allow(dead_code)]`. Stop if a theme cannot clear 4.5:1 without a new colour.
- **Done (2026-12-26).** Every bundled theme clears 4.5:1 in both profiles for the selected, idle and
  hovered looks, label and trailing text alike. The signature is
  `item_row(ui, shape, state, label, trailing)`: the label is text rather than a closure, so the row
  itself names it once for accessibility and cuts it before the trailing content. Hover comes from
  the pointer or the keyboard focus, so a caller passes only selected, idle or disabled.
  `card_frame(ui)` takes no shape, because the border, radius and shadow already come from the live
  style. The gallery shows a card of five rows. Checkpoint `V1` is open.

#### 261.6 — `UiFont` on `GuiTheme`

- **Gated by:** `Q261.3`, `Q261.6`.
- **Scope:** `freminal-common/src/gui_theme.rs`; `chrome_style.rs`; `chrome_paint/badge.rs`;
  `tab_strip_layout.rs` (width bounds and their tests); the uses of those bounds in `menu.rs`
  1164–3680; the record file; `changelog.d/`.
- **What:** add `UiFont::{Proportional, Monospace}` (`Copy`, serde) and a `GuiTheme::ui_font` field:
  Modern proportional, Retro monospace. `apply_chrome_spacing` maps it onto the family of every
  `Style::text_styles` entry except `Monospace`. The style hook already re-runs when `GuiTheme`
  changes, so a profile switch or a live preview needs no font rebuild and no `ChromeFonts` change.
  `count_badge` takes its family from the style. The width bounds become a function of `UiFont`, so
  both profiles keep about 12 and 32 label characters. Add the `changed` fragment for Retro.
- **Deliverable:** the type, the mapping and tests: exact profile defaults, TOML round trip, the
  mapping for both fonts, the character guards for both profiles, and unchanged tab-panel height.
- **Verification:** the suite; `cargo xtask changelog check`; the `tab_bar` benches. The record
  changes **only** for Retro, and is re-recorded in this commit.
- **Prohibitions / stop:** no new user config option. Stop if Modern's record changes.
- **Done (2026-12-27).** All 108 Modern scenarios are identical. The 108 Retro ones were compared shape
  by shape before re-recording: the same shapes in the same order, with no fill, border, radius or
  text colour changed. Text changed face, shapes moved along the bar, and nothing moved vertically
  except while renaming, by at most 0.125 pt. Retro tabs are 142 to 295 pt wide and its overflow menu
  up to 518 pt; Modern's 125, 245 and 412 are untouched. A chip keeps its 125 pt limit in both, which
  is about 14 monospace characters. `groups/12` -0.5%, `overflow_groups/40` -0.5% against 261.1. The
  bench group draws Modern only. The Settings window has no chrome fonts (`R261.9`), so in Retro it
  uses egui's own monospace face until Task 262.

#### 261.7 — The bundled proportional face

- **Gated by:** `Q261.1`, `Q261.3`.
- **Scope:** `fonts.rs`; `res/IBMPlexSans-Regular.ttf`; `res/fonts/IBMPlexSans-LICENSE.txt`;
  `ATTRIBUTIONS.md`; the record file; `changelog.d/`.
- **What:** embed IBM Plex Sans (`R261.1`), unmodified, from its tagged upstream release, and put it first in
  `FontFamily::Proportional`, keeping epaint's fonts behind it as fallbacks. Add the emoji and
  last-resort fallbacks to the proportional family too (`261.C2`). The proportional width bounds and
  their guards do not change. Add the `changed` fragment, area `fonts`.
- **Deliverable:** the face, its licence and attribution, the fragment, and tests: the proportional
  family resolves ASCII from the new face, every fallback is present, and the user's terminal font
  is **not** inserted into it. Record the binary-size change here.
- **Verification:** the suite; `cargo xtask changelog check`; the `tab_bar` benches; the record
  re-recorded. Then checkpoint `V2`.
- **Prohibitions / stop:** no egui pin or feature change. No face whose licence text is not in the
  tree. Stop if the licence of the downloaded release differs from the one ruled on, if a width guard
  fails, or if the tab bar's height changes.
- **Done (2026-12-27).** `@ibm/plex-sans@1.3.6`, checksum verified, file byte-identical to the release;
  OFL 1.1 with the reserved name "Plex", as ruled. It adds 208 KB (207,768 bytes) of embedded data.
  - **`R261.1`'s premise holds.** The average advance is 5.994 pt against 5.975, so no width bound or
    guard was edited: a Modern tab holds 11.9 to 31.9 characters and the menu 63.5. The resting bar
    is still 31 pt (Modern) and 41 pt (Retro) tall.
  - **The record.** All 108 Retro scenarios are identical. In Modern the shapes, their order and every
    colour are the same; text is one line of 17 pt instead of 15, so it starts 1 pt higher, and the
    count pill and the `+` button are 2 pt taller. The rename field also grows (`261.C11`).
  - The comparison found `261.C8`, which was fixed first. `261.C2` and `261.C9` are done here.
  - Benches against 261.1, on a quiet machine with `main` merged, as the mean of six interleaved
    pairs: `groups/12` -0.5%, `overflow_groups/40` +0.5%. The other four are within 1%. An earlier
    +2.5% on `overflow_groups/40` was machine load.
    Checkpoint `V2` was cleared by the maintainer on 2026-12-27, with `261.C12` as its one finding.

#### 261.8 — Pane borders and the broadcast label

- **Gated by:** `Q261.3`, `Q261.5`.
- **Scope:** `app_impl.rs` 4170–4334; new `chrome_paint/pane_border.rs` and its `mod` line;
  `freminal-common/src/themes.rs` (one resolver and its tests); `FUTURE_PLANS.md` (B.84);
  `changelog.d/`.
- **What:** `PaneBorderInk::of(palette, broadcast)` replaces the hard-coded grey and `ansi[12]`, with
  the broadcast state passed as an enum. The broadcast colours keep their values, with a comment
  giving the reason (`R261.5`). The label keeps its look and gains a `widget_info` entry
  (`261.C6`). Which divider segments light up does not change. Add B.84 and the `changed` fragment,
  area `tabs-and-panes`.
- **Deliverable:** the ink type, the call site, B.84, and tests over every bundled theme that the
  focused colour keeps 3:1 against the background and stays distinct from the unfocused one.
- **Verification:** the suite; `cargo xtask changelog check`. A headless test shows that a click and
  a hover under the label still reach the pane. Then checkpoint `V3`.
- **Prohibitions / stop:** do not touch divider geometry, hit areas, damage logic or the resize HUD
  (`261.C5`). Stop if naming the label for accessibility changes the pane's pointer handling.
- **Done (2026-12-27).** The resolver is `ThemePalette::pane_border_colors`; the ink type, its
  `KeyboardAudience` and the label painter are in `chrome_paint/pane_border.rs`. `261.C6` is done here.
  - **The limits hold on all 27 themes:** focused at least 3:1 against the terminal background, the
    others at most 2:1, and at least 1.73:1 between the two (`rose-pine-dawn`).
  - The floor moves the accent on two themes: `xterm-default` (2.23 to 3.67) and `ayu-light` (2.97 to
    3.59). The ceiling fades the border on 22. `xterm-default` is where both act: the plain roles
    would differ by 1.15:1 and the resolved ones by 1.84:1.
  - On light themes the fixed grey was up to 7.7:1, stronger than the focused border. Two dark themes
    lose some difference against the old colours: `gruvbox-dark` 3.00 to 1.76, `solarized-dark` 2.55 to
    2.04.
  - **The `gruvbox-dark` narrowing is a trade-off the maintainer accepted at gate 3**, after being shown
    the figure and the point that focused against unfocused is the comparison the eye makes. That
    theme was in the gate's list for this reason. The limits guarantee only 1.5:1 between the two.
    What was traded: borders in the theme's own colours, and light themes where the fixed grey no
    longer outweighs the focused border, against a stronger contrast on Gruvbox. The alternatives not
    taken were to keep the fixed grey and `ansi[12]`, and to add a higher floor between the two
    borders, which would push the accent away from the theme's own or fade the other borders further.
  - The label's name senses nothing, and a test compares a hover and a click with and without it.
    Checkpoint `V3` was cleared by the maintainer on 2026-12-27.

#### 261.9 — Pin the menu bar's hover-switch

- **Gated by:** `Q261.7`.
- **Scope:** the `#[cfg(test)]` module of `menu.rs`; the B.13 entry of `FUTURE_PLANS.md`.
- **What:** a headless test over the real `show_menu_bar`: with one menu open, hovering a sibling
  opens it and closes the first; with none open, hovering opens nothing.
- **Deliverable:** the test, and B.13 updated per `R261.7`.
- **Verification:** the suite.
- **Prohibitions / stop:** no production change. If the real bar does not switch, stop and report.
- **Done (2026-12-27).** The real bar switches, in both directions, and opens nothing on a hover with no
  menu open. B.13 is closed.

#### 261.10 — Close-out

- **Gated by:** `Q261.3`.
- **Scope:** `chrome_paint/close_button.rs` and its tab-bar call; `menu.rs` tests; the record file;
  `Documents/DESIGN_DECISIONS.md`; this section.
- **What:** delete the record and its test. Do `261.C4`. Extend "One centralized chrome
  style layer" with the painter module, the `UiFont` rule and the pane-border colours. Run the
  whole-branch review and dispose of every finding.
- **Deliverable:** the above, with final bench numbers against 261.1 recorded here.
- **Verification:** the suite; `cargo xtask check-windows`; `cargo xtask lint-markdown`;
  `cargo xtask changelog check`.
- **Prohibitions / stop:** no new behaviour beyond the accessible name of `261.C4`.
- **Done (2026-12-27).** `261.C4`: the button is named "Close tab" in egui's accessibility tree in both
  profiles; Retro's was named by its icon character. All 216 scenarios of the look record were
  identical with it, and the record and its tests were then deleted.
  - **Whole-branch review: 15 findings (one blocking, five should-fix, nine nits).** All are fixed
    here, except that this task's row in the summary table changes when it merges. Those that changed
    behaviour, beyond this subtask's prohibition:
    - The pane borders ignored a theme being previewed in Settings, so their limits were computed
      against the wrong background. They now use `chrome_palette`, as the tab bar does.
    - The room kept for a hidden close button was an unnamed control the keyboard could reach. It no
      longer takes the focus. A test checks that every control of the bar that can has a name.
  - **The accessible names of `261.C4` and `261.C6` are inert today.** They are right in egui's tree,
    but nothing reads it: freminal does not pass it to the system until Task 89. No screen reader user
    gains anything yet; Task 89 finds the names in place, and its section says so.
  - `261.C13` and `261.C14` came from the review and are done under `R261.13`. "Drop files here" takes
    its typeface from the style, and the Settings caption and the `[chrome] profile` reference name
    each style's typeface.
  - **Final verification:** 21,035 tests, clippy, `cargo machete`, `check-windows`, `lint-markdown`,
    `changelog check` and `site-data` all pass.
  - **Final benchmarks**, `tab_bar_bench` against the 261.1 baseline: the best of five interleaved
    passes each, on a quiet machine. The benches draw Modern only, so Retro's cost is not measured.

    | Benchmark            | Before the task | Now      | Change |
    | -------------------- | --------------- | -------- | ------ |
    | `few_tabs/4`         | 19.14 µs        | 19.05 µs | -0.5%  |
    | `overflow/40`        | 37.86 µs        | 37.75 µs | -0.3%  |
    | `groups/12`          | 48.06 µs        | 47.83 µs | -0.5%  |
    | `overflow_groups/40` | 45.77 µs        | 45.65 µs | -0.2%  |
    | `long_titles/8`      | 32.53 µs        | 32.61 µs | +0.2%  |
    | `mid_drag/8`         | 32.12 µs        | 32.50 µs | +1.2%  |

#### Questions

**`Q261.1` — PRODUCT. Which proportional face?** Both candidates' upstream licence files were read
on 2026-12-26: Inter and IBM Plex Sans are both SIL OFL 1.1, the licence of the fonts already
bundled, which permits embedding. Both clear the gate. Plex reserves the font name "Plex", which
matters only if we ship a modified file; Inter's licence file declares no reserved name. Measured
at the tab label's 13 pt through egui, from an installed copy of each:

| Face                  | Average advance | Row height | Effect on the tab-width bounds                               |
| --------------------- | --------------- | ---------- | ------------------------------------------------------------ |
| Ubuntu Light (today)  | 5.98            | 15         | None                                                         |
| Inter                 | 6.42            | 16         | Labels hold about 7% less, so the bounds are re-derived      |
| IBM Plex Sans         | 5.99            | 17         | None expected                                                |
| CaskaydiaCove (Retro) | 7.62            | 15         | Labels hold about 22% less, so the bounds depend on `UiFont` |

**Recommendation: Inter**, regular weight only, from its latest tagged release (v4.1). It is drawn
for user interfaces at these sizes. Plex is the choice if tab widths must not move. The file should
add under 1 MB (the installed variable font is 877 KB). `V2` can show both before the choice is
final.

**`Q261.2` — ENGINEERING. New module, or extend `chrome_style.rs`?** Recommendation: **a new
`chrome_paint/` module.** `chrome_style.rs` is a pure mapping from data to `Visuals` with no
drawing and no interaction; the painters need both. `tab_geometry.rs` is named for tabs and should
shrink to that.

**`Q261.3` — ENGINEERING. Scope extension.** The deliverables cannot be met inside the current file
list. Requested, each for the stated reason only:

| File                                    | Needed by    | Reason                                               |
| --------------------------------------- | ------------ | ---------------------------------------------------- |
| `gui/mod.rs`                            | 261.2        | Declare the module                                   |
| `menu.rs` 177–275                       | 261.2, 261.3 | `TabLook` and `CloseDrawn` sit above the owned range |
| `gui/testdata/tab_bar_look.txt`         | 261.1–261.10 | Branch-only record                                   |
| `examples/chrome_gallery.rs`            | 261.5        | The visual check for rows and cards                  |
| `tab_strip_layout.rs`                   | 261.6, 261.7 | Width bounds and their font guards                   |
| `res/`, `res/fonts/`, `ATTRIBUTIONS.md` | 261.7        | The face, its licence and its attribution            |
| `freminal-common/src/themes.rs`         | 261.8        | The contrast helpers are private there               |
| `app_impl.rs` 4331–4334                 | 261.8        | The label block ends just past the owned range       |
| `Documents/DESIGN_DECISIONS.md`         | 261.10       | Durable decisions                                    |

The Nix package already takes all of `res/`, so no packaging file changes. Recommendation: **grant
all.** Task 260 edits `app_impl.rs` too, though not this block, so expect a small merge there.

**`Q261.4` — ENGINEERING. Ship `item_row` and `card_frame` before a product surface uses them?**
Until Task 79 or 83 lands, only the gallery would call them. Recommendation: **yes.** Three lanes
fork from this task and would otherwise each invent a row, which is the problem it exists to end.

**`Q261.5` — PRODUCT. Pane border colours.** A plain swap to `Accent` and `Border` follows the theme
but weakens the focused pane on a few themes. Contrast against the theme background, computed over
all 27 bundled themes, with the notable cases shown:

| Case                            | Today     | Plain roles                                                |
| ------------------------------- | --------- | ---------------------------------------------------------- |
| `xterm-default`, focused border | 4.43      | 2.23                                                       |
| `gruvbox-dark`, focused border  | 5.48      | 3.48                                                       |
| `ayu-light`, focused border     | 2.79      | 2.97                                                       |
| Light themes, broadcast border  | 1.42–1.54 | No role exists; the theme's warning colour gives 2.05–3.06 |

On `gruvbox-dark` the focused and unfocused borders would also differ by only 1.24:1, against 3.00
today. Recommendation: **`Accent` for the focused edge, raised to at least 3:1 where a theme falls
short** (the floor tab-group colours already follow), **and `Border` for the rest, dimmed where
needed so it stays at or below 2:1.** The two then always differ by at least 1.5:1. Broadcast mode
uses the theme's warning colour under the same two rules, which also makes it visible on light
themes, where today's yellow nearly vanishes. The label becomes a solid warning-coloured tag; its
text clears 4.5:1 on all 27 themes.

**`Q261.6` — PRODUCT. Does Retro chrome become monospace?** B.13's recorded design says so. It is a
visible change to every Retro menu, tab and dialog, it uses the user's own terminal font when one is
set, and Retro tabs get wider to hold the same text. Recommendation: **yes**, judged at `V2`.

**`Q261.7` — ENGINEERING. B.13's hover-switch half.** Recommendation: **close it with the test in
261.9.** There is nothing left to build.

**`Q261.8` — ENGINEERING. How far should `build_visuals` move?** Recommendation: **not at all.** The
painters read the `Visuals` it already produces, so `Retro` and the contrast tests keep their
inputs. Only its sibling `apply_chrome_spacing` changes, to set the text styles.

**`Q261.9` — ENGINEERING. The Settings window's font.** It has its own egui context that never
receives the chrome fonts, so in Modern it would keep Ubuntu Light while the main window changes.
The wiring is in files this task does not own and overlaps B.21. Recommendation: **assign it to Task
262**, already listed as open there, and require it in v0.14.0 so no release ships with two fonts.

#### Rulings (2026-12-26)

- **`R261.1` (maintainer, Q261.1) — IBM Plex Sans, not Inter.** It does not change the average glyph
  width, so the tab-width limits and the tests that depend on them stay put, inside a task whose
  contract is that the tab bar looks the same. It also has more character than Inter, the most
  common modern interface face, which risks reading as the genericness this task exists to fix. OFL
  1.1 clears the licence gate. The bundled monospace face stays CaskaydiaCove.
- **`R261.2` (orchestrator, Q261.2) — a new `chrome_paint/` module.** Mapping a theme onto
  `egui::Visuals` and drawing shapes are different concepts.
- **`R261.3` (orchestrator, Q261.3) — all nine scope entries granted.** The face follows the
  CaskaydiaCove precedent: licence file and `ATTRIBUTIONS.md` entry in the same commit. Task 260
  owns `menu.rs` 855–1117 and the overlay-registration and dispatch regions of `app_impl.rs`; this
  task stays out of them.
- **`R261.4` (orchestrator, Q261.4) — build `item_row` and `card_frame` now**, shaped against the
  caller table above.
- **`R261.5` (maintainer, Q261.5) — `Accent` for the focused pane and `Border` for the rest, with
  contrast floors and per-theme tests.** A `warning` role in `ChromeRole` was **declined** for this
  version, so the broadcast colours stay hard-coded, with an inline comment giving that reason, and
  `FUTURE_PLANS.md` B.84 tracks the role. `261.C6` is unaffected.
- **`R261.6` (maintainer, Q261.6) — Retro chrome becomes monospace.** Deliberate and user-visible,
  so it carries a changelog fragment.
- **`R261.7` (orchestrator, Q261.7) — close B.13's hover-switch half with the 261.9 test**, and
  update B.13 to say so, keeping its history.
- **`R261.8` (orchestrator, Q261.8) — no changes to `build_visuals`.**
- **`R261.9` (orchestrator, Q261.9) — the Settings window's font goes to Task 262 as a blocking
  v0.14.0 requirement.** Recorded in that task's section.
- **`R261.10` (orchestrator) — fix `261.C11` before 261.8**, by keeping the rename field inside the
  tab's row. The field may look slightly different, which the gate 3 instructions must say. Stop if
  it needs a taller row at rest.
- **`R261.11` (orchestrator) — `docs/tabs.md`, `config_example.toml` and
  `nix/home-manager-module.nix` are granted** for `261.C7`.
- **`R261.12` (maintainer) — bundle CaskaydiaCove Nerd Font Propo as the last fallback for Modern
  text**, unmodified and from the release of the faces already bundled. `res/` and `ATTRIBUTIONS.md`
  are granted for it. Retro does not take it: `R261.6` made its chrome monospace on purpose.
- **`R261.13` (orchestrator) — fix `261.C13` and `261.C14` here**, not in Task 262. `settings.rs`,
  `config.rs` and `terminal/widget.rs` are granted for them. `261.C14` is a defect of this task, and
  `261.C13` documents its change. Ownership of those files is by region, and neither region is owned.

**`261.C3` is moved forward** (lead's choice, invited by the orchestrator): it lands on its own
directly after 261.1. The lifts then run under a legibility test that exercises both profiles, and
the Retro font claim in 261.6 rests on it.

#### Cleanup entries

Each is scheduled to the place in its last column.

`261.C11` is done. The field pads its text with only what the row leaves, so the bar is as tall while
a tab is renamed as at rest in both profiles, at scale factors 1 to 2. In the look record only the 18
renaming scenarios changed, and only vertically: no x position and no colour did. The field is now
drawn 24 pt tall in Modern and 20 pt in Retro. `261.C7` is done too; `261.C10` is also recorded in
Task 88's section.

`261.C12` is done. The space after an icon was never lost: the icon was drawn over it. The terminal
face advances each icon by one cell and draws most of them wider. Measured for the folder icon
(U+F07B) at 13 pt:

| Face, and where it is used   | Icon advance | Icon drawn | Overhang | Space after it |
| ---------------------------- | ------------ | ---------- | -------- | -------------- |
| Terminal face, Modern before | 7.62 pt      | 12 pt      | 4.38 pt  | 3.07 pt        |
| Terminal face, Retro         | 7.62 pt      | 12 pt      | 4.38 pt  | 7.62 pt        |
| Propo variant, Modern now    | 12.00 pt     | 12 pt      | 0.00 pt  | 3.07 pt        |

- In Modern, 7,058 of 10,429 icons left under 1 pt before the next word at scale factor 1; none of the
  variant's 10,538 does. A space before an icon was never affected.
- **Retro is only right by accident.** It has the same overhang, hidden because its space is a whole
  cell. Even so, 57 of its 10,426 icons just touch the next word. A narrower space or another face in
  Retro would bring the overlap back; `no_icon_is_drawn_over_the_space_after_it` fails if it does with
  the bundled face. A user's own terminal font is not covered by the test.
- The file is from Nerd Fonts `v3.4.0`. The archive's published checksum was verified, and the four
  faces already bundled are byte-identical to the ones in it. The release binary grew by 2,892,784
  bytes (58.63 to 61.53 MB).
- No changelog fragment of its own: no release had the overlap, and the Plex fragment says that icons
  now show.

| Entry     | Found in, and impact                                                                                                                                                                                               | Fix and verification                                                                                          | Home                                                     |
| --------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------- |
| `261.C1`  | `menu.rs` docs of `show_single_tab`, `close_ink` and `tab_frame` describe amber text, a bell tint and an accent-coloured border that the code does not draw, which misleads readers                                | Rewrite to match the code; by review                                                                          | 261.2                                                    |
| `261.C2`  | `fonts.rs:644`: the emoji and last-resort system fonts skip the proportional family, so a character only they cover is missing from tab titles and menus                                                           | Add them to the proportional family; test the registered family list                                          | 261.7                                                    |
| `261.C3`  | `tab_geometry.rs:498`: the all-theme legibility test builds its visuals from the default `GuiTheme` for both profiles, so it never uses Retro's                                                                    | Build from each profile's defaults; the test itself                                                           | Directly after 261.1                                     |
| `261.C4`  | `menu.rs:3406`: a pill's close button is painted by hand with no `widget_info`, so a screen reader finds an unnamed control                                                                                        | Name it "Close tab" as a button when shown; accessibility-tree test                                           | 261.10                                                   |
| `261.C5`  | `app_impl.rs:4336` on: the resize readout uses hard-coded white and black, so it ignores the theme                                                                                                                 | Draw it with `card_frame` and theme text; per-theme contrast test                                             | Task 262, which adopts the painters on existing surfaces |
| `261.C6`  | `app_impl.rs:4315`: the broadcast label is painted text with no accessible name                                                                                                                                    | Name it as part of its rewrite; accessibility-tree test                                                       | 261.8                                                    |
| `261.C7`  | `docs/tabs.md:194`, `config_example.toml:214`, `nix/home-manager-module.nix:643`: describe `retro` without its typeface                                                                                            | Add it to each; `cargo xtask site-data`, lint-markdown                                                        | 261.10 (needs the three files granted)                   |
| `261.C8`  | `menu.rs`, `show_chip_content`: a collapsed chip with a bell can cut a name that fits (`wo…` for `work`), by up to a pixel of rounding                                                                             | Allow the name that pixel; test over names, scales and profiles                                               | Fixed on its own, directly before 261.7                  |
| `261.C9`  | `fonts.rs`: proportional text has no Nerd Font icon or braille pattern, so titles that programs set show missing-glyph boxes in Modern                                                                             | Put the bundled terminal face behind egui's own; glyph test                                                   | 261.7                                                    |
| `261.C10` | `fonts.rs`: no chrome family has a Chinese, Japanese or Korean face, so such tab titles show missing-glyph boxes                                                                                                   | Add the system fallback face the terminal grid uses; glyph test                                               | Task 88, which owns CJK support and its testing          |
| `261.C11` | `menu.rs`, the tab rename field: it is taller than a tab's row, so the bar and the terminal below it move while a tab is renamed. Existing in both profiles (3 pt); the taller chrome face makes it 5 pt in Modern | Keep the field inside the row in both profiles; panel-height test while renaming; seen at the next checkpoint | Directly before 261.8 (`R261.10`)                        |
| `261.C12` | `fonts.rs`, seen at gate 2: Modern text takes Nerd Font icons from the terminal face, whose icons are wider than the one cell they advance, so an icon covers the narrower space after it                          | Proportional variant of the same face (`R261.12`); test over every icon                                       | Before 261.8                                             |
| `261.C13` | `settings.rs:1357` (caption under the style picker) and `config.rs:1820` (`ChromeConfig::profile`, exported to the website): they describe the two styles without their typeface                                   | Add it to both; `cargo xtask site-data`                                                                       | 261.10 (`R261.13`)                                       |
| `261.C14` | `terminal/widget.rs:7056`: "Drop files here" asks for the proportional font by name, so Retro draws it in Plex                                                                                                     | Take the family from the style; test in both profiles                                                         | 261.10 (`R261.13`)                                       |

---

## Task 78 — Profiles + Quick Profile Switching

A profile is a named bundle of theme, font, shell, startup command, env vars, bell mode, ligature
setting and opacity. **`R140.3`: it is applied at spawn time.** Switching a profile on a live pane
restyles what can hot-reload and does not re-shell.

Recon found five concrete obstacles to the stub's implicit "a profile is a config layer" model,
which is why the scope moved to Large:

1. **`apply_partial` replaces whole sections, not fields** (`config.rs:2413-2495`). A profile
   setting only `font.ligatures` would reset family, size and line height to serde defaults. A
   profile overlay therefore needs a new field-level-optional type; it cannot be a
   `ConfigPartial`. (`keybindings` is the one section that merges additively, `:2480`.)
2. **Settings Apply flattens every layer into the user file** — `save_config` serialises the whole
   merged `Config` and overwrites (`config.rs:2900`, `settings.rs:3395`). A profile merged into the
   in-memory `Config` would be baked into `config.toml` by the next Apply.
3. **Reload broadcasts the global value to every pane** (`apply_config_state`,
   `settings_dispatch.rs:222-263`), clobbering a per-pane override unless every broadcast site
   checks for one.
4. **Reload re-reads a fixed file list** computed once at startup (`ConfigFiles::discover`,
   `config.rs:2815`), which a `profiles/` directory is not in.
5. **Spawn-time and hot-reloadable are different classes.** `shell.path`, `shell.term`, env, the
   startup command and the `shell_integration` spawn toggles are fixed in the child's environment
   at spawn (`tab_spawning.rs:440-463`). Theme and cursor hot-reload per pane; font and ligatures
   hot-reload per _window_. This is what `R140.3` follows from.

Two further facts shape the design:

- **The name `profile` is taken.** `[chrome] profile` already means the `StyleProfile`
  (`config.rs:1830`), and `apply_preview_profile` uses it in that sense. The new concept needs a
  different word in config keys, Settings and docs.
- **The layout leaf already carries four of the eight fields** — `directory`, `command`, `shell`,
  `env` (`layout.rs:139-177`) — while layouts have no layout-wide or per-tab settings at all. That
  is the concrete form of the stub's "subset of a workspace, or orthogonal?" question, and the
  answer follows `R140.3`: a profile supplies spawn fields at the same seam the layout leaf does
  (`PtyTabConfig.shell_override`, `extra_env`), so the two compose rather than nest.

Per-setting cost, measured against the code: bell is cheap (a parameter inside the per-pane drain,
`frame_drain.rs:649`); shell, env and command are cheap-to-moderate (the seam exists); theme is
moderate (per-pane delivery exists via `InputEvent::ThemeChange`, but the source of truth and the
broadcast loop do not); ligatures are moderate; **font family and size are expensive** (one
`font_manager` per window drives cell geometry); **opacity is effectively window-scoped** (the
viewport transparency flag is set at window creation, `app_impl.rs:1686`).

Open for the lead (`Q78.x`): the concept's name; which of the eight fields ship in v1 given the
cost table above; profile inheritance and composition semantics; the migration story for
single-config users; and how a profile interacts with a layout that also sets a leaf field.

### Task 78 activation pass: corrections to the recon

**Status: implemented and reviewed 2026-12-29; the fourth hands-on build and the merge are open.** Read against `89c98b3d`. The
findings come from reading the code, not from running it. The text below says "preset", the name
ruled in `R78.4`.

- **Obstacles 2 and 4 go away if presets are data in `config.toml`.** A `[presets.<name>]` table is
  one more section of `Config`. Settings Apply writes it back as it was, because nothing is merged
  into the global values, and Reload Config already reads that file. No `presets/` directory is
  needed.
- **The theme is pushed to panes from more places than the reload broadcast.** The others are the
  Settings preview (`settings_dispatch.rs:713`), an operating-system light/dark change
  (`app_impl.rs:2281`) and a layout loaded into a window (`layout_ops.rs:744`). Each sends the
  global palette to every pane.
- **The interface takes its colours from the active pane** (`snap.theme`, `app_impl.rs:2486`). With
  two themes in one window, moving focus recolours the tab bar and menus.
- **The bell mode is read in two places**, the window-command drain (`frame_drain.rs:649`) and the
  command-finished bell (`frame_drain.rs:300`).
- **Ligatures are one toggle per window widget** (`widget.rs:4712`, `:4771`), in a file Task 81 holds.
  Task 80 owns that key.
- **Startup logs the whole `Config` with `{:#?}`** (`main.rs:311`). A preset's `env` can hold a
  secret, so its `Debug` must not print values.
- **The pane seed is written out four times** (`tab_spawning.rs:127`, `:261`, `app_impl.rs:1331`,
  `:5662`) beside a shared function that builds the same value, `layout_pane_initial_state`
  (`tab_spawning.rs:377`).

### Task 78 design

- **Form.** Each key is optional, and one left out means the global setting:

  ```toml
  [presets.work]
  shell = "/bin/zsh"
  command = "ssh build-host"
  env = { AWS_PROFILE = "work" }
  bell = "none"
  dark_theme = "dracula"
  light_theme = "catppuccin-latte"
  ```

- **Two theme keys**, as in `[theme]`. The light or dark choice stays global, so the colour scheme a
  program is told stays true.
- **Layers.** There is no inheritance between presets, and a later config file's `[presets]` replaces
  the earlier one's whole (`R78.10`).
- **Errors.** An unknown theme or an empty name fails the load and names the preset, as `[theme]`
  does. No message or log line holds an `env` value.
- **What a pane keeps.** The preset's name, and the theme and bell values resolved from it. Reload
  resolves the name again; if the preset is gone the pane follows the global settings.
- **`command`** is typed into the shell once it starts, as a layout's `command` is.
- **Layout leaf.** A leaf may name a preset. The leaf's own `shell` and `command` win, and `env` is
  merged by key with the leaf winning.
- **Settings preview.** Previewing the global theme leaves a pane alone if its preset sets that theme.
- **Migration.** None: without `[presets]` nothing changes.
- **Trust.** Presets come from the config and are chosen by the user. No terminal output can name one.
- **Fuzzing.** The `config_toml` target loads through `Config::from_toml_str`, so it reaches the new
  section. Its seed is added in 78.11.

### Task 78 subtasks

**Order: 78.2, 78.3, 78.1, then 78.4 onward** (`R78.1`; Task 265 merged on 2026-12-28 and released its
files). Subtasks keep their numbers. **Changed after that merge:** 78.4 and 78.5 share a commit, and
opening a layout with presets moved from 78.9 to 78.5. The lints refuse code nothing calls, and a
layout is then the first caller. The new-tab spawn moved to 78.6, beside the list that calls it.

Serial. Every subtask is IMPLEMENTATION, ends with the suite green, and runs the three commands under
"Verification" above. **Every commit that changes code also passes `cargo xtask check-msrv`,
`cargo xtask check-macos` and `cargo xtask check-windows` first** (`R78.3`).
An implementer that needs a file outside its list stops and reports.

- **78.1 — One seed for every pane. Done 2026-12-28.** _Files:_ `tab_spawning.rs`, `app_impl.rs` (the two spawns).
  `layout_pane_initial_state` becomes `pane_initial_state`, and the four copies call it. No behaviour
  change. _Tests:_ the existing spawn tests pass unchanged; the seed carries each configured value.
- **78.2 — The `[presets]` section. Done 2026-12-28.** A value that is not a table where a preset
  belongs is also refused without being quoted: `env` written directly under `[presets]` is an easy
  mistake. _Files:_ new `freminal-common/src/preset.rs`; `config.rs`;
  `lib.rs` (one `mod` line); `config_write.rs`.
  - `Preset` has six optional keys. `PresetsConfig` is a `BTreeMap` by name, so lists are
    alphabetical: the TOML parser does not keep file order. Both derive the schema, with a doc comment
    on each key.
  - The field, its default, `ConfigPartial`, the merge arm and `validate`.
  - **`env` is its own type.** `Debug` shows the variable names and never a value. A value of the
    wrong type fails with a message that does not quote it, as `FileTransferPassword` does; the
    parser's own message would (`78.C3`).
  - **A config whose presets set any `env` is saved readable by its owner alone**, as one holding the
    file-transfer password is. `ConfigContents::HoldsPassword` and its warning are reworded to cover
    both.
  - An unknown key in a preset is ignored, as in every other section.
  - _Tests:_ the guard test extended; a save and reload round trip, including deleting the last
    preset; two layers; an unknown theme and an empty name; no `env` value in `Debug` or in a
    wrong-type error, for `env` as a string and for a number inside it; the file mode with and without
    `env`.
- **78.3 — The rest of the config checklist. Done 2026-12-28.** The Nix module was evaluated for real,
  as no test covers it: unset keys are left out, an empty preset is kept, and an unknown key or bell
  value is refused. _Files:_ `config_example.toml`,
  `nix/home-manager-module.nix`, `xtask/src/site_data/config.rs`. The Nix option is passed through
  whole, as `keybindings` is. The published section points at the user documentation, since a map has
  no option rows. The example says that adding one preset hides any the system file provides
  (`R78.10`), and that freminal protects only the files it saves itself. The Nix option's description
  says that a value set there is readable by every user of the machine, to keep a secret in a
  `FREMINAL_CONFIG` file outside the store instead, and that such a file's `[presets]` replaces the Nix
  one whole, so it must hold every preset. _Tests:_ `cargo xtask site-data` succeeds, and the Nix linters pass.
- **78.4 — A pane's own theme and bell. Done 2026-12-28.** _Files:_ new `freminal/src/gui/pane_preset.rs`;
  `panes/mod.rs`; `window.rs`; `settings_dispatch.rs`; `app_impl.rs` (the light/dark change);
  `frame_drain.rs`; one `mod` line; the `from_channels` callers. A pane holds a `PanePreset`: the
  preset's name, and the themes and bell resolved from it. `PerWindowState::send_effective_theme` sends
  each pane its own palette, and the reload, light/dark and layout pushes all go through it. A Settings
  preview skips a pane whose preset sets the theme for the current colour scheme; if the preview also
  changes the mode, that pane is corrected on Apply. A reload resolves every pane's preset again, then
  pushes when the global theme or the presets changed, or a preview was showing. _Tests:_ each push
  leaves a preset's theme alone and still reaches the other panes; a reload that edits, removes or
  restores the preset; both bell paths. _Cost:_ callgrind on the window-command drain, before and
  after, with this plan's +2% and +5% limits.
- **78.4b — A pane paints its own background. Done 2026-12-28.** Part of this feature, not a cleanup entry (`R78.14`);
  commit `d389748b` calls it `78.C5`. _Files:_ `app_impl.rs`, `terminal/widget.rs`,
  `terminal/frame_dirty.rs`, and `renderer/gpu.rs` for `PaneBackground`. A pane leaves its default
  background unpainted when it equals its own theme's, expecting the window's fill beneath to match.
  That fill follows the focused pane's theme, so two panes with different themes show one background,
  and the menu and tab bars change colour with focus. The chrome is drawn in the window's own theme
  instead, and a pane is given the colour beneath it and rebuilds when that changes. _Found by reading,
  not on screen: the maintainer checks it first at 78.6._ _Tests:_ two themes side by side, at full and
  partial opacity; the chrome after a focus change; the rebuild when only the colour beneath changes.
- **78.5 — Spawning with a preset: splits and layouts. Done 2026-12-28.** _Files:_ `tab_spawning.rs`, `layout_ops.rs`,
  `freminal-common/src/layout.rs`. One function turns a preset into the shell, `env` (with `TERM`
  resolved from it) and seed theme for a spawn. A split takes the focused pane's preset without its
  command (`R78.6`). A layout leaf gains `preset`: its own `shell` and `command` win, and `env` is merged
  by key with the leaf winning. A layout the user opens runs the preset's command; restoring the last
  session does not (`R78.7`). A missing preset opens the pane without it and says so. _Tests:_ what
  each spawn was given; precedence for each field; a split sends no command; an old layout loads as
  before.
- **78.6 — New Tab with Preset. Done 2026-12-28.** _Files:_ new `freminal/src/gui/preset_picker.rs`; `tab_spawning.rs`; `keybindings.rs`;
  `actions.rs`; `action_applicability.rs`; `window_overlay.rs`; `window.rs`; `app_impl.rs`;
  `config_example.toml`; one `mod` line. A filterable list on `select_list`, registered as a
  `WindowOverlay` before the layout picker. With no presets it says how to add one. _Tests:_ typing
  and Enter in one frame, Escape, yielding to other dialogs, parsing and the default key.
  **First hands-on build.**
- **78.7 — Switch Preset. Done 2026-12-28.** _Files:_ `preset_picker.rs`, `keybindings.rs`, `actions.rs`,
  `action_applicability.rs`, `config_example.toml`. The same list applied to the focused pane, plus a
  "No preset" row. Theme and bell change at once. The list says that the running shell keeps its
  environment. _Tests:_ no spawn and no typed input result; "No preset" restores the global values; a
  later split uses the new preset.
- **78.8 — The Presets tab in Settings. Done 2026-12-28.** _Files:_ new `freminal/src/gui/settings_presets.rs`;
  `settings.rs` (the dispatch arm only); `config_reference.rs`. Add, rename, duplicate, delete and edit
  every key, all from the keyboard. Changes take effect on Apply. _Tests:_ each edit reaches the saved
  file; a duplicate or empty name is refused; a managed config stays read-only. **Second hands-on
  build.**
- **78.9 — Presets in saved layouts and sessions. Done 2026-12-28.** _Files:_ `panes/mod.rs`, `layout_ops.rs`,
  `freminal-common/src/layout.rs`. Saving a layout or the session writes each pane's preset name, and
  `78.C3` is fixed here. _Tests:_ a save and restore keeps the preset and sends no command; a saved
  layout opened later does send it. The save-or-skip rule from Task 265 is unchanged: a restored pane
  gets no command, so it still counts as having had no input.
- **78.10 — Menu entries. Done 2026-12-28.** _Files:_ `menu.rs` (free since Task 265 merged). "New Tab with
  Preset…" and "Switch Preset…", through `pending_menu_actions`. _Tests:_ each queues its action.
- **78.11 — Documentation and branch review.** — **documentation done 2026-12-28.** _Files:_ `docs/configuration.md`, `docs/layouts.md`
  (after Task 265), `Documents/LAYOUT_FORMAT.md`, `Documents/DESIGN_DECISIONS.md`, `changelog.d/`, and
  a `[presets]` seed for the `config_toml` fuzz target (after Task 263 merges). A "Presets" section in
  the existing page, not a new page. **If any of Task 78 is merged before this subtask, that heading
  goes in first:** 78.3's published text links to `/docs/configuration/#presets`. No check here sees
  the link, but the website's own suite follows links into these pages.

### Task 78 rulings

- **`R78.1` (orchestrator, 2026-12-28).** Task 265 holds the six files named under "Order" above; they
  come free when it merges. Granted now: `config.rs`, any new file, `keybindings.rs`,
  `action_applicability.rs` and `config_example.toml`. Not granted: `freminal-buffer` (Task 263),
  `gui/search*`, `terminal/widget.rs` and `flatten.rs` (Task 81), and `menu.rs` (Task 265, then a
  later animation task), so 78.10 waits for a further grant.
- **`R78.2` (orchestrator, 2026-12-28).** `78.C1` is fixed here after 78.5, `main.rs` included, and is
  reproduced before it is fixed. `78.C2` goes to `FUTURE_PLANS.md` B.94.
- **`R78.3` (orchestrator, 2026-12-28).** Granted for 78.2 and 78.3: `freminal-common/src/lib.rs`,
  `freminal-common/src/config_write.rs`, `nix/home-manager-module.nix` and
  `xtask/src/site_data/config.rs`. The minimum-Rust and macOS checks join this task's verification,
  because `cargo xtask test` covers neither and both failed in CI on Task 81's pull request.
- `R78.4` to `R78.10` answer the lead's questions `Q78.1` to `Q78.6` and `Q78.9` in order, each as
  recommended (maintainer, 2026-12-28, by not overruling).
- **`R78.4` — it is called a "preset"**: `[presets.work]`, "New Tab with Preset". `[chrome] profile`
  already uses "profile", and "workspace" would read as a layout.
- **`R78.5` — the first version has theme, shell, startup command, environment and bell.** Ligatures
  come with Task 80. **Font family, font size and opacity are deferred because they belong to the
  window, not the pane.** A window has one `FontManager`, whose cell size sets the grid of every pane
  in it. The pane's own background could take an opacity, but the panel fill behind it and the
  window's clear colour both use the global one. `FUTURE_PLANS.md` B.95 holds them.
- **`R78.6` — a split takes the preset of the pane it splits, without running its command again.** A
  plain new tab or window uses the global settings.
- **`R78.7` — restoring the last session does not run a preset's command.** A layout the user opens
  does.
- **`R78.8` — `Ctrl+Shift+Alt+T` opens a new tab with a preset, and `Ctrl+Shift+Alt+P` switches.**
- **`R78.9` — a new window gets a preset only through a layout for now.** No `--preset` flag and no
  window form of the list. This narrows `R140.3`, which names windows.
- **`R78.10` — a later config file's `[presets]` replaces the earlier one's whole**, as every section
  but `[keybindings]` does. The cost: a user who adds one preset no longer sees any from the system
  file. **Merging by name was considered and rejected**, because it breaks deleting. Settings Apply
  writes only the user's file, so a deleted preset that came from the system file would be back at the
  next load. Merging would first need a way to record a deletion. It follows that an empty `[presets]`
  is written, not left out.
- **`R78.11` (orchestrator, 2026-12-28) — no warning when a config others can read sets a preset's
  `env`.** freminal cannot tell a secret from an ordinary variable, so the warning would fire on the
  documented example, `AWS_PROFILE = "work"`. The documentation covers it instead (78.3). The same
  warning for the file-transfer password, which is always a secret, is `FUTURE_PLANS.md` B.97.
- **`R78.12` (orchestrator, 2026-12-28) — `--shell` stays in force for the whole run.** A reloaded
  `[shell] path` applies unless `--shell` was given. `docs/configuration.md` is corrected to say so,
  with `78.C1`; any other stale statement on that page is a cleanup entry.
- **`R78.13` (orchestrator, 2026-12-28) — the cost of the per-pane bell is judged by Callgrind
  instruction counts, never by time.** Two builds of the same code differ by 2% to 6% in timed runs
  here. The theme pushes share one guard, not a check at each call site.
- **`R78.14` (orchestrator, 2026-12-28) — this task may edit `terminal/widget.rs` and
  `terminal/frame_dirty.rs`.** Task 81 also changes `widget.rs`, near lines 58, 4239 to 4307, 6186 to
  6220 and 9426. When `main` is next merged in, build the merged tree before changing anything.
- **`R78.15` (orchestrator, 2026-12-28) — `MASTER_PLAN.md` is edited by the orchestrator only.** This
  branch carries no change to it.
- **`R78.16` (lead, accepted by the orchestrator, 2026-12-28) — a Settings editor refuses to save text it
  cannot accept, and never blocks on a value the user has not touched.** While an edited box holds
  something invalid, Apply, OK and the close prompt's Save all refuse and point to it; saving would
  silently keep the old value, and a user who typed something and pressed Save has every reason to
  think it was saved. A value that came from the file and was not edited is saved back as it was, even
  if the editor would refuse it: a config written by hand, by Nix or by an older version can hold one,
  and the user must not have to repair a field they never opened to change another setting. Later
  Settings tabs follow the same rule.
- **`R78.17` (orchestrator, 2026-12-28) — every theme sent to a running pane is built by one helper, so
  the preset rules are applied in one place.** `theme_event` in `window.rs` is that helper, and its doc
  comment carries the rule. There may be several senders: `send_theme` (every pane) and
  `set_pane_preset` (one). This replaces the narrower wording in `d389748b` (78.4 and 78.5), whose
  message says `send_theme` is the only place that sends a running pane a theme.
- **`R78.18` (orchestrator, 2026-12-28) — a read-only tab that only a mouse can scroll breaks the
  keyboard-first rule.** The Presets tab is fixed in 78.8; the others are recorded, not fixed here.
- **`R78.19` (orchestrator, 2026-12-28) — `78.C7` is `FUTURE_PLANS.md` B.102**, led by the half that needs
  no managed config.
- **The preset list holds its order while a name is edited (orchestrator, 2026-12-28).** It is sorted by
  name at rest. A row that moves away while its name is typed is a defect, not a matter of taste.
- **`R78.20` (orchestrator, 2026-12-28) — the fuzz seeds are unblocked: Task 263 has merged.** 78.11 seeds
  both `config_toml` and `layout_toml`, including `env` and `[layout.variables]` with wrong types, the
  shape that leaked. Task 81 holds `fuzz/src/lib.rs`, `fuzz/README.md`, `terminal_state.rs` and
  `multicell_ops`; they stay untouched here.
- **To confirm by hand, not to revisit (orchestrator, 2026-12-28):** a pane that was switched to another
  preset comes back from a saved session with that preset's shell and environment, not those of the
  program that was running. It follows from saving only the name. It goes on a hands-on checklist as well
  as in the documentation, because someone who meets it by accident will take it for a fault.
- **`R78.21` (orchestrator, 2026-12-28) — `ParseDetail` drops the value a wrong-type error quotes
  (`78.C9`).** The user has the file, and the error keeps the line and column, so the quoted value tells
  them nothing new. It is only a way for the value to reach a log or a toast. Whatever the general fix
  makes unnecessary in the earlier, per-field fixes is removed, and the commit says which special cases
  stay and why.
  An unknown word in a setting with fixed choices is dropped too, by the same reasoning; the list of
  accepted values stays. **Values are dropped, keys never are:** a key is not a secret, and an error with
  neither would be worse than before.
  **The file-transfer password keeps its own handling even if a test shows it redundant:** that field is
  always a secret, and today's tests say nothing about a later `ParseDetail`. A comment there says the
  overlap is deliberate. A special case that is redundant for safety but gives the clearer message also
  stays, and the commit says it stays for clarity.
- **`R78.22` (orchestrator, 2026-12-28) — the fuzz check for quoted values is `FUTURE_PLANS.md` B.103**, not
  this task.
- **`R78.23` (orchestrator, 2026-12-28) — refusing anything but a table in every section is `FUTURE_PLANS.md` B.104**, not
  this task. Until then the rule for a new section is a comment in `config.rs`, where its author will
  meet it.
- **`R78.24` (orchestrator, 2026-12-28) — `78.C14` is fixed here, command history included.** It is one wrong
  idiom repeated, and leaving one list would leave the idiom. `view_state.rs` is not edited until Task 81,
  which rewrites much of it, is merged into this branch and the merged tree is built.
- **`R78.25` (orchestrator, 2026-12-28) — the command history list moves onto `select_list`, after that
  merge, and `FUTURE_PLANS.md` B.83 closes with it.** A second copy of the fix would keep two versions of one
  list, which is what caused this. **Fallback:** if the move needs `select_list` itself reshaped, or is much
  larger than a copy of the fix, stop and report; B.83 then stays open with what was learned. The list will no
  longer act on Enter or the arrows with Ctrl, Alt or Shift held. Nothing designed that; it is what happens
  when key handling does not check. The maintainer has this as a question, with this as the default, and the
  changelog says so.
  **Amended 2026-12-29: the list's behaviour is shared, not its window.** `select_list` drew one centred
  window, and command history sits inside its pane and shows at most 200 rows, so moving it as first worded
  would have changed its look, which nobody asked for. The shared part is what the list does: a highlight that
  follows the entry, filtering and key handling. Where it is drawn stays with each caller. The layout picker
  and the preset list must behave as before, with their tests unedited; if one needs editing, stop and say why
  first.
- **`R78.26` (orchestrator, 2026-12-28) — a keyboard way into the menus is `FUTURE_PLANS.md` B.106, and asking
  before a layout load that would end running commands is B.107.** Neither is fixed here. The maintainer may
  schedule B.107 sooner.
- **`R78.27` (orchestrator, 2026-12-28) — the close prompt is fixed here** (`78.C14`), and not deferred like
  B.106 and B.107: it is the only one of the class that is silent and cannot be undone, and the right form
  already exists beside it.
- **`R78.28` (orchestrator, 2026-12-28) — `78.C15` is `FUTURE_PLANS.md` B.108 and `78.C16` is B.109.** Neither
  is fixed here.
- **`R78.29` (orchestrator, 2026-12-29) — the search bar's Escape is `FUTURE_PLANS.md` B.110**, not this task,
  which has enough in it. It belongs to the class `78.C17` names.
- **`R78.30` (orchestrator, 2026-12-29) — a list that has just opened scrolls to its highlight, in the layout
  picker too** (`78.C18`), as its own commit. `R78.25` says the pickers must behave as before; that was there
  to catch an accidental change, and this one is meant, with every existing test still unedited.
- **`R78.31` (orchestrator, 2026-12-29) — an empty `command` in a layout pane stays as it is, and is now
  documented:** it replaces the preset's command and presses Enter once. The maintainer has the proposal that it
  type nothing at all and still replace the preset's, which would let a pane use a preset without its command.
  An empty `shell` there is a fault, not a question, and counts as not set, as it does everywhere else.
- **`R78.32` (orchestrator, 2026-12-29) — who has the keyboard is one value of one enum,** if it fits. The
  reason is `freminal-state-representation`: separate yes/no checks, each right alone, combined into a state
  nobody chose (`78.C21`, nobody has the keyboard). One value cannot be none or two. Where it does not fit, the
  reason is recorded here and a test counts the surfaces instead, taking them from the lists production uses.
- **`R78.33` (orchestrator, 2026-12-29) — the search bar asks for that answer too, or the type says that it
  does not.** A rule that one surface ignores holds only for the others, and a reader would trust it too far.
  If reading the answer is all `search.rs` needs, it is done here, which takes that much back from `R78.29`:
  what B.110 held was a fault, and has become a hole in this rule.
- **`R78.34` (orchestrator, 2026-12-29) — of two surfaces open in one pane, the one opened last has the
  keyboard.** One new field to know that is allowed; opening one closing the other is the second choice. The
  older one winning is refused: what the user types would go to something other than what they just opened,
  which is `78.C17` again.
  **Only half of this can be reached.** The rule is built, and choosing "Find..." from the menu follows it, but
  a pane ignores its key bindings while either surface is open, so pressing a shortcut again, which was ruled
  to count as opening, does nothing. In a keyboard-first terminal that is the more important half. B.110 has it.
- **`R78.35` (orchestrator, 2026-12-29) — a pane's right-click menu joins the decision if it is the same
  mechanism as the other menus.** If it is a different one it stays in B.110, which then says what is
  different.
- **`R78.36` (orchestrator, 2026-12-29) — a search bar in a pane without focus no longer hides a picker,** and
  the one test that required it, `a_search_bar_on_a_pane_that_is_not_active_still_covers_the_picker`, is
  reversed on purpose. _Why it existed:_ commit `0c1d01ed` (subtask 185.7) added it because the picker and the
  bar both pulled the focus every frame and fought for it. `KeyboardOwner` settles that now. It was not about
  drawing, but reversing it uncovers an overlap it had been hiding: the bar is drawn in egui's foreground
  order and the pickers' window in the middle one, so the bar would lie on top of the picker. The pickers must
  be drawn above it, and above another pane's command history list, which `78.C21` already lets them share the
  screen with.
- **`R78.37` (orchestrator, 2026-12-29) — the surface that has the keyboard is drawn above everything it
  overlaps.** What is seen and what gets the keys then cannot disagree, and the next overlay needs no ruling of
  its own: a surface that has the keyboard behind another is `78.C18` one layer up. It holds for a picker over
  a search bar or a command history list, and for the focused pane's bar or list over another pane's. If the
  order is awkward to express, a fixed order is allowed, with the reason recorded here.
  _Defaults:_ a surface with the keyboard may cover a toast; if it can fully hide one that is the only sign of
  something irreversible or silent, that is reported and not fixed here. The new order may reach the screen one
  frame late, but no click in that frame may go to a surface that has lost the keyboard.
- **Dialogs are outside `KeyboardOwner`** (orchestrator, 2026-12-29). They read keys whenever they are open and
  do not ask it; it is worked out to agree with them. The type says so, and a test compares the two if that is
  cheap.
- **`R78.38` (orchestrator, 2026-12-29) — an empty `preset` in a layout pane counts as not set,** and is fixed
  in this task because this task introduced the field. The older `directory` and `title` are B.112.
  `portable-pty` logging environment values is B.111.
- **`R78.39` (orchestrator, 2026-12-29) — two faults against `R78.37` are fixed in this task.** A search bar or
  command history list was drawn over a dialog that had the keyboard, so a key could answer a consent prompt the
  user could not see (plain Enter for the broadcast prompt, Ctrl+Enter for the others): older than this task,
  but it breaks the new rule where it matters most. And a click on a
  toast went to the picker under it, which this task caused. Two dialogs acting on one key is B.114.
  **Raising the owner moves three things, not one: what gets the keys, what is painted on top, and what a click
  hits.** Whoever uses the rule next has to check all three.
  Because of the first fault, a consent prompt that arrives while anything else is in the foreground now waits
  one more frame before it can be answered; the frame that is left is in B.109.
  _Accepted limit:_ in the one frame where the keyboard has passed to a picker that is not on screen yet, a click
  goes to the old surface, which is the one the user sees.
  _Known fault, older than this task, established by reading and not tried:_ **a program in the terminal can keep
  the buttons and the text of a prompt covered with toasts, in a window of any size and with the default
  settings.** Every OSC 52 clipboard write from the active pane, allowed by default, raises a toast in the middle
  of the window, where the prompts are. Nothing was found that limits how often, and `notifications.enabled` does
  not govern it. Up to five stack, and a click closes one while the next arrives. A program's own notifications
  (off by default) sit at the top right, and can stay until dismissed. The keyboard goes on working. `main`
  already has the consent, Save Layout, About and Welcome dialogs below the toasts' click areas; new here is
  only the tab group editor. The reviewer advises against letting a dialog win the click under a toast: a
  program chooses the text of its notification, so a click on its "Dismiss" could press a hidden "Allow".
  Better: hold toasts back while a consent prompt is open, without ageing or losing them. This is B.115.
  _Can a program use a toast that never leaves to keep a prompt unanswerable?_ **Not by keyboard,** by reading.
  Whether anything else is in the foreground is asked once for each prompt, in the frame it first becomes the
  head, and costs it one frame; the next frame uses that up without asking again. This does not depend on what
  is drawn above what, so a change of layers does not reopen it. **It would reopen if the question were asked on
  every frame.** Nor can a program keep changing the prompt at the head: its requests go behind those already
  waiting. By mouse a toast can cover the buttons, which is the limit above.
- **`R78.40` (orchestrator, 2026-12-29) — a key can still answer a prompt one frame before it is first visible,**
  where nothing else is in the foreground. Deferred to B.109: it was on `main` before this task, which neither
  spread nor caused it, and it is a fault of timing and not against `R78.37`.
- **`R78.41` (orchestrator, 2026-12-29) — the close path goes on telling a hidden survivor that it has the
  focus,** until B.108. The review of the pull request is right that this is wrong. But nothing tells a pane so
  when its tab comes into view, so without the message the pane would be wrong while the user types in it,
  instead of while nobody sees it. This branch is part of the cause: the close prompt now closes the pane it
  named, which can be in a background tab. **An exception to fixing here what this branch caused: not when only
  part of the fix is available and the part is worse than the fault.**
- **`R78.42` (orchestrator, 2026-12-29) — the password in a test of the pane seed is generated, not suppressed.**
  CodeQL reported the literal. It is a fixture and guards nothing. The alert is dismissed as used in tests only
  if the generated value does not clear it. A test in `pty.rs` on `main` has the same literal and is left alone.
- **One rule for logs and debug output: names yes, values no** (orchestrator, 2026-12-29). A preset's or
  pane's `env` values and its `command` can hold a secret, whether or not today's examples do. Debug output
  says that one is set, and never what it is.
- **What 78.4b costs per frame.** Per pane, 25 or 26 instructions, read from the disassembly: 16 for
  the comparison (an `Option` check, then the colour as three separate bytes) and 9 for passing those
  bytes in. Nothing is resolved or converted there. Per window, once and whatever the number of panes,
  `chrome_palette` finds the window's theme by name in the list of 27. That lookup is new for the
  chrome, was already made for the window clear, and is not in the benchmark. Its cost, a few hundred
  instructions at most, is a bound reasoned from reading the code, not a measurement. It is not cached:
  a stored copy would have to be kept right through every reload, preview and light/dark change, and
  `78.C6` is what happens when one path forgets.
- **Fuzz seed (orchestrator, 2026-12-28).** This task adds the `[presets]` seed for `config_toml`
  itself, in 78.11, once Task 263 has merged.

### Task 78 cleanup entries

All of them are older than this task, except parts of `78.C10` to `78.C13` (G2 in `78.C11` is a regression this branch caused).

- **`78.C1` — A changed `[shell] path` is ignored until freminal restarts** — **fixed 2026-12-28** (`main.rs:378`,
  `interface.rs:673`). _Found by reading, then reproduced by a test._ _Impact:_ startup copies the configured shell into the command-line arguments,
  and every later spawn reads it from there. After Settings Apply or Reload Config, new tabs still
  start the old shell. The Shell tab says "next session"; Reload Config says nothing. _Scope and fix:_
  `main.rs` and the spawn sites: keep `--shell` apart, and take the configured path from the live
  config at each spawn. _Tests:_ a tab opened after a reload starts the new shell; `--shell` still
  wins. _Also:_ `docs/configuration.md` ("Reload the file after editing
  it") says that after a reload `--shell` "no longer applies". By reading, it still does. `R78.12` keeps
  the code's behaviour and corrects the page; confirm it in the same run. _Home:_ this task, after 78.5
  (`R78.2`). _Not tested:_ the startup and new-window spawns, which need a live event loop
  (a new window after a reload is on the maintainer's list for 78.6), and `main.rs` itself: nothing
  would catch the old copy coming back.
- **`78.C2` — Settings Apply saves command-line overrides** (`main.rs:175`, `settings.rs:366`,
  `:3395`). _Home:_ `FUTURE_PLANS.md` B.94, which holds the detail.
- **`78.C3` — A layout's `env` value can be shown in an error** — **fixed 2026-12-28, in 78.9** (`freminal-common/src/layout.rs:177`).
  _Reproduced_ by loading two layouts: `env = { TOKEN = 90210 }` gives "invalid type: integer `90210`,
  expected a string", and `env = "TOKEN=SECRET-ENV"` quotes the whole string. _Impact:_ low. A mistyped
  secret reaches the log and, by reading, the error toast, though the error type's documentation says
  it cannot. The existing test checks only a second, correctly typed value. _Scope and fix:_
  `layout.rs` uses the `env` type from 78.2. _Tests:_ both cases above. _Home:_ this task, with 78.9.
- **`78.C4` — The Home Manager `keybindings` description lists only some actions** — **fixed 2026-12-28, in 78.11**
  (`nix/home-manager-module.nix`). Found in 78.3. _Impact:_ low: its "Available actions" leaves out many,
  such as `split_vertical` and `new_window`, so they look unsupported there, though they work. _Scope and
  fix:_ replace the list, which nothing keeps current, with a pointer to the published keybindings
  reference. _Tests:_ the Nix linters and `cargo xtask site-data` pass. _Home:_ this task, with 78.11.
- **`78.C6` — Cancelling a theme preview gives every window one theme** — **partly fixed 2026-12-28 with 78.4b,
  the rest in `78.C11`** (`settings_dispatch.rs`,
  `apply_preview_theme`). Older than this task. In `auto` mode the committed theme is resolved once
  and sent to all windows, so a window whose light/dark preference differs keeps the wrong palette
  until the next reload. _Fix:_ on the way back, push each window its own effective theme. _Tests:_
  two windows with different preferences, preview then Cancel. _Found_ while reviewing 78.4; it is wrong on
  `main` too. _Scheduled:_ this task, with 78.4b, which is the same code path. **The first fix missed a
  path, and this entry was marked fixed too early:** Settings discarded by closing its owner window. That
  window is out of `self.windows` during its own frame, so the revert skipped it, and it kept the
  discarded theme if the close was then cancelled. The cursor, opacity and other previews missed it in the
  same way.
- **`78.C7` — Keyboard focus can move to an invisible Settings control, and a read-only tab cannot be
  scrolled without a mouse** (`settings.rs`, the scroll area all tabs share). Found while reviewing 78.8.
  _Impact:_ the first half affects every user of a tall Settings tab. 78.8 handles both for the Presets
  tab only. _Home:_ `FUTURE_PLANS.md` B.102 (`R78.18`, `R78.19`), which holds the detail: a change to the
  whole Settings window needs its own review.
- **`78.C8` — A layout variable's value can be shown in an error** — **fixed 2026-12-28** (`freminal-common/src/layout.rs`,
  `LayoutMeta::variables`). The fault of `78.C3` one table higher, found while fixing it. _Reproduced:_
  `token = 90210` under `[layout.variables]` is quoted in the load error, `variables = "token=SECRET"` is
  quoted whole, and `Debug` of a layout shows every value. _Impact:_ low: a secret kept in a variable and
  used as `${token}` in `env` reaches the log and the toast when it is mistyped. _Fix:_ a type for the
  table that fails with a fixed message and shows names only. _Tests:_ each case above. _Home:_ this
  task, next.
- **`78.C9` — A wrong-type error quotes the value, whatever the field** — **fixed 2026-12-28** (`ParseDetail`,
  `freminal-common/src/config.rs`). The cause behind `78.C3` and `78.C8`: every config and layout parse
  error goes through `ParseDetail::new`, which drops the quoted source line but keeps serde's message,
  and that quotes the value. _Reproduced:_ `security = "..."` quoted the whole
  string, because only the password field is protected, not its section. _Impact:_ low, as above. _Fix:_
  drop the quoted value there, keep the kind, what was expected, and the position; then remove the
  per-field handling this makes unnecessary (`R78.21`). `Debug` output is not covered: a secret still
  needs its own type. _Home:_ this task, after `78.C8`. _Also:_ no
  parse error named its key before, so each now gives the path, such as `presets.work.bell`. _Left as they
  are:_ messages about a value that loaded and was then refused still quote it on purpose (an unknown
  theme name, an invalid `[shell] term`, a bad key combination). **Quoting
  there depends on the parse layer:** serde reads a list where a table belongs, field by field, so a
  misplaced value can load as a theme name and then be quoted. `[presets]` with `env = ["SECRET"]` did
  exactly that, which is why "a preset must be a table of settings" stays and is not made redundant by
  this fix. Only presets have that check (the rest is B.104). `theme = ["SECRET"]` still loads and is quoted; that is
  accepted, because nothing next to it holds secrets, so no ordinary mistake puts one there. A new
  section that holds secrets beside a value `validate` quotes needs the same check.
- **`78.C10` — Four wrong statements next to the preset documentation** — **fixed 2026-12-28, in 78.11.** Found
  while writing it. (1) The published text of `switch_preset` showed a Rust path (this
  task's own fault), and so did the older text of the command history action.
  (2) `LAYOUT_FORMAT.md` and `docs/layouts.md` said or implied that `$1` overrides a named variable; only
  `--var` does. (3) `LAYOUT_FORMAT.md` said a pane's `env` goes beneath the spawn defaults; it goes over
  them. (4) `config_example.toml` and the published text of a preset's `env` did not say that a config
  reached through a symbolic link keeps its permissions. _Impact:_ low, documentation only. _Tests:_
  `cargo xtask site-data`, and a search of its output for `Self::`.
- **`78.C11` — The whole-branch review: theme previews** (G1, G2, G5). Each was found by reading and then
  reproduced by a failing test. **G1**, the rest of `78.C6`: the revert now covers the window whose frame is
  running. **G2, a regression made by this branch, not an older fault:** the operating system changing between
  light and dark during a preview, followed by Apply, could leave dark-theme text on a light fill. It used to
  correct itself, because the chrome followed the pane's theme; 78.4 made the chrome use the window's. Now one
  place styles an open window, and panes keep the preview. **G5:** a tab, split, layout pane or window opened
  during a preview starts in the previewed theme. _Untested:_ the calls from `App::update`, and the seed of
  a new window, which need a real window. _Status:_ fixed 2026-12-28.
- **`78.C12` — The whole-branch review: lists, presets and errors** (G3, G4, G6 to G8, R3 to R6). _Status:_ fixed
  2026-12-28. **G4 could run a command the user did not choose:** the highlight in an open list was a row
  number, so a preset added above it by a reload put it on another preset, and Enter ran that one. It now
  follows the entry. If the entry is removed, nothing is highlighted and Enter does nothing, so a lost
  selection is seen and never silently moved. **The layout picker had the same fault before this task** (the
  picker of `49d228c4` keeps a row number too); it was found by asking where else G4 applies, and is worse
  there, since a layout opens panes with commands. **Identity against position came up twice in this task's
  own code,** here and where the Presets tab re-sorted under an edit in 78.8; expect it wherever a list can
  change while it is open. `78.C14` holds the rest of that search. **G3:** a NUL typed
  into a preset's shell or command is refused. **G6:** a preset removed in the frame it is chosen is
  reported. **G7:** one lookup in place of three. **G8:** a helper only its tests used is gone. **R3:** a date
  where a presets, `env` or variables table belongs is refused, as a list is (the rest is B.104).
  **R4:** an error about a key, or inside nested arrays, names the key. **R5, R6:** Home Manager can write an
  empty `[presets]`, and a blank preset name fails the build.
- **`78.C13` — The whole-branch review: wording** (R1, R2, R7 to R12). _Status:_ fixed 2026-12-28. The one that
  matters is **R7**: the page told Home Manager users to set the mode of a file they cannot change. The remedy
  is `FREMINAL_CONFIG`, as `R78.11` intended. R2 narrows the changelog to values of the wrong type.
- **`78.C14` — The command history list can insert another command than the one highlighted**
  (`command_history.rs`, `show_command_history_palette`; `view_state.rs`, `CommandHistoryState`). Older than
  this task. **How it was found:** G4, one review finding about presets, turned out to hold for the layout
  picker too, so every list that Enter acts on was then checked. **The fault has a keyboard and a pointer
  form:** Enter on a highlight that moved, and a press whose release lands on another entry. A check of a new
  list must cover both. The highlight is a row number. A command that
  finishes while the list is open is added at the top, and the history file loads in the background, so the
  highlight comes to rest on another command and Enter inserts that one. _Impact:_ medium: the text is typed
  without Enter, so the user can still see it before it runs. Also there: the rows are filtered before the
  frame's typing is applied, so text and Enter in one frame act on the old list. The two halves differ in
  how likely they are, not in what they do: Enter only ever types the text. _Fix:_ move the
  list onto `select_list` (`R78.25`), keyed by the entry's text, which is unique in it. The late filter was
  already recorded as B.83, with a highlight that does not scroll into view. **How the fault spread:** the
  command history had it first; the layout picker was modelled on that list; Task 260 moved the layout
  picker's logic into `select_list`; the preset list uses that. It was shared, not copied. **What was
  checked, worst first. All six had the fault:**
  1. **The close prompt** ends a running command in something the user never named, silently and for good.
     `CloseScope::Tab` held a tab's position and `CloseScope::Pane` meant whichever pane had the focus when
     the user answered, so if a tab or the pane closed while the prompt was open, confirming closed another.
     `CloseScope::Group` holds tab ids and was right; the other two now follow it, and do nothing when the
     target is gone (`R78.27`). **This list first recorded the prompts as sound,** because a prompt cannot be
     answered until it has been drawn (`ConsentQueue::drawn_head`). Drawing order was never the question;
     identity was. For any new list or prompt, ask what "yes" acts on.
  2. **The Layouts menu** (`menu.rs`), when another window saves a layout: Enter loads another layout, which
     replaces every tab of the window without asking (B.107).
  3. **The preset list and the layout picker** act on an entry the user did not choose. Fixed in `78.C12`.
  4. **The command history** types a command the user did not choose, which can be seen before it runs.
  5. **The menu of all tabs** (`menu.rs`), when a tab closes by itself: focus moves to another tab. Undone
     with one key press.

  egui knew the entries of both menus by position; each is now named after its tab or its file. They are
  ordinary egui menus and not part of the chain above: they stay menus, and are not to be moved onto
  `select_list`.

  _Tests:_ rows change, then Enter, for each. _Status:_ fixed
  in this task.
- **`78.C15` — Programs are not told that their tab was switched away from or to.** By reading: a program that
  asks for focus reports (`?1004`) gets one when the window gains or loses focus and when focus moves between
  panes of a tab. `switch_to_tab_n` and `settle_arrival` (`actions.rs`) send none, so the program in a hidden
  tab still believes it has the focus. Found while checking whether `close_pane` may tell the new active pane
  of a background tab that it has the focus: with things as they are it must, since nothing tells it later.
  Fixing this changes that line in `close_pane` and in `process_dead_panes` (`frame_drain.rs`). _Impact:_ low
  to medium. _Verification:_ a tab switch sends one loss and one gain. Older than this task. _Home:_
  `FUTURE_PLANS.md` B.108 (`R78.28`).
- **`78.C16` — The close prompt stays open after its tab or pane has gone.** Confirming then does nothing
  (`78.C14`), so this only confuses. _Fix:_ withdraw it as `drop_closed_pane_prompts` does for protocol
  prompts; for a group, only when all its tabs have gone. _Impact:_ low. _Home:_
  `FUTURE_PLANS.md` B.109 (`R78.28`).
- **`78.C17` — A key acts on something other than what the user is typing into.** A second class, apart from
  `78.C14`: that one is about what a list entry is known by, this one about **which surface a key press belongs
  to.** Found while moving the command history list. The cases:
  1. **One Enter answers a prompt and also inserts the highlighted command.** Prompts are drawn before the
     panes and only read their keys, so an open command history list saw the same press. The user confirmed
     one thing and got a second.
  2. **Every pane's command history list acted on Enter and Escape,** and not only the focused one's.
  3. **Escape that cancels a tab drag also closed an open command history list.**
  4. **The search bar:** Escape closes the bar of a pane without focus, and two more. B.110 (`R78.29`).

  _Fix for 1 to 3:_ the list takes the keyboard only if its pane has the focus and nothing that comes before
  it is open or was open when the frame began, the guard the two pickers already have. **For any new overlay,
  ask both questions:** what does "yes" act on (`78.C14`), and whose key is this? Reading a key without
  removing it leaves it for the next surface; removing it takes it from every surface drawn later. _Tests:_
  one press with two surfaces open does one thing. _Home:_ this task, except 4.
- **`78.C18` — The layout picker can reopen with its highlight out of sight.** egui remembers where a list was
  scrolled to, by the list's name. Scrolled down, closed and opened again, the picker showed the 22nd layout
  at the top while the first was highlighted, so Enter loaded a layout the user could not see, replacing every
  tab without asking (B.107). The new-tab preset list had the same fault and the switch-preset list did not,
  because only that one asked for the scroll: two lists of one feature differed, which is why this belongs in
  what they share. _Fix:_ every list scrolls to its highlight when it opens. _Home:_ this task
  (`R78.30`).
- **`78.C19` — Three tests started the machine's own shell.** Seen as one failure of
  `layout_panes_loaded_during_a_preview_start_in_it_and_cancel_takes_it_back` ("the shell never answered").
  _Cause:_ the test was not hermetic: its pane ran `$SHELL` as a login shell with the startup files of whoever
  ran the tests, and the first answer took 5.4 of the 20 seconds allowed on an idle machine. A shell that is
  slow to start, or that discards early typing, gives the failure every time; that the real one passed 20
  seconds in the loaded run is inferred. _Fix:_ `--shell /bin/sh`, as in the other tests, here and in
  `a_saved_session_restores_each_panes_preset_and_types_nothing` (this branch) and
  `saved_groups_load_back_as_the_same_groups` (older). _Verified:_ the first passed 30 of 30 runs with every
  core busy. _Home:_ this task.
- **`78.C20` — Final review, presets.** _Status:_ fixed 2026-12-29. _Home for all:_ this task.
  - **Opening the session file yourself did not type a preset's command,** against `R78.7` and the docs. The
    code asked whether the file was the session file, when the question was whether the user had asked for
    these panes. **Which file it was cannot answer who asked for it.** Only a restore at startup holds the
    command back.
  - **On Windows, a pane's variable could lose to its preset's** when the two names differed in case, and
    which won changed from run to run, because a hash map's order decided it. _Rule:_ the pane's value beats
    the preset's; within one table the spelling that sorts first wins, capitals before small letters. It is
    applied before anything reaches the hash map, so no order is left to depend on.
  - An empty `TERM` or `shell` in a pane hid the preset's.
  - A preset's or pane's command was printed in debug output.
  - A malformed variable name in a preset gave no useful message.
  - `docs/shell-integration.md` left presets out, and one changelog sentence claimed too much.
- **`78.C21` — Final review, the keyboard.** _Status:_ fixed 2026-12-29. _Home for all:_ this task.
  - **Nobody had the keyboard:** a command history list in a pane without focus hid the pickers and, since
    `78.C17`, took no keys itself, while the terminal was held back. **A regression of `78.C17`.** _Rule:_
    exactly one surface has the keyboard, and a test counts them.
  - Escape that cancels a tab drag also closed an open picker, and Enter during a drag loaded a layout.
  - A click on the part of the command history list that hangs over a neighbouring pane gave that pane the
    focus.
  - The changelog left out the fixes to the layout picker and the two menus. **That is the third time on this
    branch it was wrong or incomplete, each time caught by a review and not by its author.** It is written
    from the intent of a change; it has to be checked against the diff, sentence by sentence, and against the
    list of commits for what is missing. Two older faults of the close
    prompt went to B.109.
  - _Built:_ `KeyboardOwner`, one value (`R78.32`). The search bar only had to read it (`R78.33`). The surface
    opened last wins, with one new field, `last_opened_surface`, set only by `PaneSurface::open` (`R78.34`).
    The right-click menu is a different mechanism and stays in B.110 (`R78.35`), with two more cases.
  - _Limits:_ dialogs and editors still read keys whenever they are open, and the owner is worked out to match
    that. The test loops over the lists production uses, but the menu, popup and drag values are written by
    hand. **No test can see a surface that takes keys and was never registered:** that needs `App::update`,
    which needs a real window.
  - **Did this belong in Task 78? No, and it could have been separated** (third review, by someone who made none
    of the decisions). It is about 23% of the lines the branch adds. None of its faults came from presets: most
    were on `main`, and the two this branch caused came from the keyboard work itself. The shared list is a weak
    reason, as search, dialogs, toasts and drawing order do not use it. The last cheap place to split was after
    `37e10a24`, before `af666246`, when `78.C17` had named a second class of fault. **For the next task: split
    when a review names a new class of fault that is also on `main`, not when the fix grows large.** That a
    feature brings old faults to light is a reason to file them, not to fix them there.
- **`78.C22` — Third review.** _Status:_ fixed 2026-12-29. _Home:_ this task, unless said otherwise.
  - Splitting a zoomed pane gave the keyboard to a pane that was not drawn. Older than this task and known in
    part as `260.C4`; the one keyboard owner made it worse, as a search bar in the visible pane then took no keys
    either. The split now ends the zoom. What `260.C4` says of a lone pane stays with Task 96.
  - With focus-follows-mouse, moving the pointer while a picker was open could change the focused pane and hide
    the picker.
  - The changelog left out two fixes: the fourth time (see `78.C21`). The check of every sentence against the
    diff, and of the commit list against the entries, was then done over the whole branch and found two more
    faults in the wording.
  - The recorded limit about toasts over a dialog understated what a program can do (`R78.39`).
  - Tests: the one-owner test with a zoom on another pane, and a lasting toast over each kind of prompt.
  - Two older faults: toasts over a consent prompt (B.115), and the right-click menu's Paste, which goes to the
    focused pane (B.116).
  - **The skill `freminal-modal-input-suppression` describes the model from before `KeyboardOwner`.** Skill files
    are the maintainer's, so it is not changed here and is with them. Until it is, an author of a new overlay,
    Task 83 first, needs to be told: one owner per frame, which surfaces ask for; dialogs do not ask, and are
    named as outside it; the owner is drawn on top and gets the clicks (`window_layer`, `raise_keyboard_owner`);
    a pane's own surface is opened through `PaneSurface::open`.
- **`78.C23` — The review of the pull request (#756).** _Status:_ fixed 2026-12-29. _Home:_ this task, unless
  said otherwise.
  - **"Exactly one owner" was tested for who gains the keyboard and not for who loses it.** A search bar or list
    released its field only after drawing it, so text typed in the frame in which it lost the keyboard went into
    the old field. The focus now moves before the field is drawn (`focus_before_field`), both ways. Every owner
    was then checked as the loser: what is left is in B.114.
  - With focus-follows-mouse off, a click on the search bar or list of a pane without focus did not focus that
    pane, so the text went elsewhere. `focus_pressed_surface` does. _Untested:_ its call in `App::update`.
    In the focused pane the surface behind still does not come forward (B.110).
  - **A fourth test that started the machine's own shell,** written after `78.C19` had fixed three. Reading had
    missed it. `SHELL` was then set to a script that logs who starts it: that was the only one among 13,772
    tests, and none is left. The script cannot see a shell taken from the password database, or a test that
    clears the environment.
  - The two state files' parsers return `ParseDetail` and not a finished sentence. The log line is unchanged.
  - Declined: the focus message to a hidden survivor (`R78.41`), and stopping a capped list's filter early: the
    list is bounded, and the cap stays in one place after the filter all three lists share.

---

## Task 79 — Theme Preview + Colour Picker

Two pieces, both retained:

1. **Hover preview** — hovering a theme in Settings → Theme previews it without committing.
   freminal already live-applies a theme on selection; the new behaviour is the non-committal
   hover.
2. **Custom palette editor** — 16+ ANSI colours plus fg/bg/cursor with a sample line, so custom
   themes are built in a UI rather than hand-edited TOML. This is the higher-value half.

Preview must go through `VisualPreview` (`freminal-pending-visual-preview`): a field on the
whole-state snapshot, never a new `Preview*`/`Revert*` action pair, with revert expressed as
previewing the committed config. A `PreviewProfile` once shipped with no matching revert, which
is why that skill exists.

Owns the `settings.rs` Theme tab (`show_theme_tab:1127`). The colour-picker panel is a focusable
overlay and must register through Task 260's seam.

The questions this section left open (`Q79.x`) are answered under "Task 79 rulings".

### Task 79 activation pass: corrections to the recon

Read against `f8b0f42b` on 2026-12-29. Line numbers are as of that commit.

- **The colour picker is not a window overlay.** The text above is wrong on this. Settings is its own
  OS window with its own egui context, and `App::update` draws it and returns (`app_impl.rs:1976`)
  before any overlay code runs. `overlay_state` needs a `PerWindowState`, which that window does not
  have. So there is no registration, no `KeyboardOwner` and no place in `WindowOverlay::ALL`.
  **If the editor is ever moved into a terminal window, it belongs just after `SaveLayoutPrompt`,
  above the command palette, because it holds unsaved edits.**
- **The theme is already a `VisualPreview` field** (`theme_slug`). Hovering only has to feed it.
- **Every theme is a `&'static ThemePalette`**, in about 14 files up to the snapshot and
  `InputEvent::ThemeChange`. A theme read from a file cannot be one without leaking memory.
- **`apply_config_state` compares theme names**, so new colours under the same name would not reach
  the panes.
- **egui's colour picker does not suit a keyboard.** Its colour square and hue strip ignore keys, it
  has no hex field, and it names every colour button "Color".

### Task 79 subtasks

Serial, in this order: **79.1, 79.1b, 79.1c, 79.2, 79.4, then 79.3, then 79.5 to 79.9.** 79.3 and 79.5 wait for
Task 83 to merge, and the orchestrator is told before either starts (`R79.11`).

Every subtask is IMPLEMENTATION and passes `cargo xtask ci`, `cargo xtask changelog check`,
`check-msrv`, `check-macos` and `check-windows`. Every one stops if it needs a file outside its list,
if a test needs loosening, or if a paired preview and revert action appears.

- **79.1 — Theme lists.** _Files:_ new `settings_theme.rs`; `settings.rs` (Theme tab only); a shared
  home for the keyboard scrolling helpers; `settings_presets.rs` (moving those helpers out, nothing
  else); the `mod` lines. The tab moves to its own module, and inline lists built on `item_row`
  replace the two dropdowns. Choosing a theme behaves as before. A focused row is scrolled into view,
  and Page Up and Page Down scroll the tab when the config is read-only (`79.C4`). `79.C1` is fixed
  here. _Tests:_ choosing by click and by key; the focused row is visible; a read-only config cannot
  be changed. _Stop:_ `item_row` would need changing, or an existing Presets tab test would need
  editing (`R79.13`). **Done 2026-12-29.** No Presets tab test was edited. Undoing the `79.C1` fix fails
  two tests.
- **79.1b — A row's own accessible name (`R79.15`).** _Files:_ `chrome_paint/row.rs` and its module's
  exports; `settings_theme.rs`. A commit of its own after 79.1. The theme rows are named by theme and
  list (`R79.14`). _Tests:_ a row with its own name; a row without one is named by its visible text;
  the two lists' rows for one theme have different names. _Stop:_ an existing `row.rs` test or
  `chrome_preview.rs` would need editing. **Done 2026-12-29.** Neither was edited.
- **79.1c — Each list is one Tab stop (`R79.16`, `R79.17`).** _Files:_ `chrome_paint/row.rs` and its
  module's exports; `settings_theme.rs`. A second function beside `item_row` says whether a row is a
  Tab stop and shares its drawing code. Tab enters a list at the chosen theme and the next Tab leaves
  it. Up, Down, Home and End move the focus within the list and stop at its ends. Moving does not
  choose; Enter or Space does. _Tests:_ the number of Tab presses past each list; both ends of each
  list, where egui's own arrow keys would move on to another control; moving alone changes nothing.
  _Stop:_ an existing `row.rs` test, `chrome_preview.rs` or a caller of `item_row` would need editing.
  **Done 2026-12-29.** None was. Left and Right do nothing in a list, since egui would take the focus out
  of it. egui's own arrow move is cancelled rather than claimed with an event filter, which is not yet in
  force for an arrow pressed in the frame after a row gains the focus. Keys that share a frame are acted on
  in order, and a Tab ends the list's part in it (`79.C5`).
- **79.2 — Preview on hover and focus.** _Files:_ `settings_theme.rs`, `settings.rs`,
  `visual_preview.rs`, `settings_dispatch.rs`, `changelog.d/`. The theme pointed at stands in for the
  drafted one in the snapshot. `79.C2` is fixed here. _Tests:_ leaving the list restores the draft;
  Cancel and closing restore the committed theme; pointing never makes Settings unsaved or saves
  anything; a pane whose preset sets the theme does not change. _Stop:_ a theme only pointed at can
  reach the saved config. The changelog does not say the dropdowns chose as they
  moved, as first planned: their arrow keys only moved the focus. The scrolling hint, now shared, says
  "this tab", since the Theme tab holds two lists. **First hands-on build.** Three rules:
  - _Pointer or keyboard:_ the one used last decides. A row that scrolls under a resting pointer while
    the arrows are used does not take the preview. When the pointer leaves the lists, a row that has the
    keyboard focus is previewed, and otherwise the draft.
  - _Pointing at the committed theme is not going back to it._ Pointing shows it in every window
    (`R79.1`). Going back to it with nothing pointed at ends the preview, so each window has its own
    theme again (`79.C2`). Going back means the committed theme mode as well as the theme: with `auto`
    committed, a drafted `light` shows the light theme in every window.
  - _Only the preview knows what is pointed at._ The draft and the committed preview never do.

  **Done 2026-12-29.** One existing test changed: it expected windows to keep the wrong theme until
  Cancel, which is `79.C2` itself. A pointer that enters the Settings window straight onto a row previews
  from its next movement: egui reports no movement in the frame of entry, which a test shows. That a
  mouse sends another movement at once is expected, not measured.
- **79.3 — `SharedTheme`.** _Files:_ `themes.rs`; the emulator's `io/mod.rs`, `snapshot.rs`,
  `terminal_handler/mod.rs` and `color_state.rs`; the GUI's `app_impl.rs`, `window.rs`, `menu.rs`,
  `mod.rs`, `pty.rs`, `pane_preset.rs`, `effective_theme.rs`, `tab_strip_entries.rs`,
  `settings_dispatch.rs`, `terminal/widget.rs` and `terminal/frame_dirty.rs`; callers in tests and
  benches. A theme is a built-in `&'static` or an `Arc`, equal by pointer and then by value. The type
  changes and nothing else. _Tests:_ existing assertions unchanged; Callgrind on the snapshot and
  frame-decision benches within +2% and +5%. _Stop:_ a limit is passed, or overlay code needs editing.
  **Done 2026-12-29.** Nothing changes on screen, so it adds no hands-on step. Instructions for one
  unchanged snapshot went from 2,609 to 2,619 (+0.4%; 2,391 to 2,401 with 10,000 rows of scrollback), and
  for one unchanged frame decision from 1,449 to 1,482 (+2.3%). The palette's name and slug became `Cow`,
  so the compiler forced borrows in files not listed: `custom_theme.rs`, `interface.rs`,
  `settings_theme.rs`, `settings_presets.rs`, `group_editor.rs`, `tab_spawning.rs`, `preset_picker.rs`,
  `layout_ops.rs`, the site export and the chrome gallery. A theme is compared by address before value,
  so 79.5 has to share one `Arc` per custom theme and not build one per frame.
- **79.4 — The `[custom_themes]` section.** _Files:_ new `freminal-common/src/custom_theme.rs`;
  `config.rs`; `lib.rs`. The types, `ConfigPartial`, the merge arm and the section's own checks.
  Nothing uses it yet. _Tests:_ the guard test extended; a save and reload; two layers; a bad colour, a
  wrong ANSI count, a blank name and a built-in name are each refused. _Stop:_ it needs merging by name.
  **Done 2026-12-29.** `preset.rs` changed too: its check that a value is a table (`TableOnly`) is now
  shared within the crate, with no change in behaviour. Spaces around a name are ignored when it is
  compared with built-in names. It still
  refuses a built-in name on load; 79.5 changes that (`R79.19`).
- **79.5 — Use custom themes everywhere.** _Files:_ `custom_theme.rs`, `config.rs`, `preset.rs`,
  `effective_theme.rs`, `pane_preset.rs`, `window.rs`, `visual_preview.rs`, `settings.rs`,
  `settings_theme.rs`, `settings_presets.rs`, `settings_dispatch.rs`, `app_impl.rs`. Themes are looked
  up through the config, and `VisualPreview::theme_slug` becomes the resolved theme, so an edited
  colour previews and reverts. A custom theme with a built-in name loads with a warning and wins
  (`R79.19`). Also `79.C10`. _Tests:_ new colours under the same name reach every pane on Apply and
  Reload, those with a preset included; Cancel restores the old ones. _Stop:_ a lookup cannot reach the
  config.
  **Done 2026-12-29.** A custom theme's palette is built once, when the config is read or the theme is set,
  and shared from there. A name means the custom theme spelled exactly so, or else the built-in slug. The
  lists show custom themes first, marked "(custom)", or "(custom, replaces the built-in)" with that built-in
  left out, so `R79.19` leaves no known gap. Cursor text defaults to the background, or to a readable colour
  where the background cannot be read on the cursor. The selection helper is in `themes.rs`, which was not
  listed; files that only took a new signature are `tab_spawning.rs`, `preset_picker.rs`, `layout_ops.rs`,
  `group_editor.rs`, `mod.rs` and tests in `menu.rs`, `frame_drain.rs` and `menu_bar_visibility.rs`.
- **79.6 — The rest of the config checklist.** _Files:_ `config_example.toml`,
  `nix/home-manager-module.nix`, `xtask/src/site_data/config.rs`. The Nix theme options are fixed lists
  today and must accept custom names. _Tests:_ `cargo xtask site-data`, the Nix linters, and a real
  evaluation of the module. _Stop:_ the bundle's schema version must change.
  **Done 2026-12-29.** The module's theme names are strings now, but a name that is neither a built-in slug
  nor in the module's own `custom_themes` still fails the build, in presets and in the old `name` too. So a
  theme defined only in another configuration file cannot be named from Nix. One slug list replaces three,
  and a test keeps it equal to `ALL_THEMES`. The module's own test (`nix/tests/home-manager-module.nix`)
  gained these cases, and blank and empty presets, which it did not cover. The generated file was loaded
  with freminal's own loader once. The link from the reference to the documentation comes with 79.9.
- **79.7 — Editor logic.** _Files:_ new `theme_editor.rs`; one `mod` line. Hex parsing, a colour
  conversion that keeps the hue of a grey, duplicate, rename, delete, and refusing to save invalid text
  (`R78.16`), and `79.C11`. No drawing. It shares a commit with 79.8 if the lints refuse uncalled code. _Tests:_ each
  rule from both sides. _Stop:_ a rule has no ruling. **Done 2026-12-29,** in one commit with 79.8, because
  the lints refuse uncalled code. Hue, saturation and value are kept beside each colour, so neither a grey
  nor black loses them. Renaming follows each keystroke, as in the presets editor. Deleting a theme in use is
  refused even where a built-in theme would take its place.
- **79.8 — The editor panel.** _Files:_ `settings_theme.rs`, `theme_editor.rs`, `settings.rs`,
  `config_reference.rs`. Duplicate a built-in theme, edit it live and save it, with a sample that shows
  all 22 colours. _Tests:_ the whole flow by key events alone; every control has its own accessible
  name; an edit reaches the saved file; Cancel restores. _Stop:_ it needs a popup or an overlay.
  **Second hands-on build,** replaced by the one validation run of the version.
  **Done 2026-12-29.** The drawing is in a new `theme_editor_panel.rs`. The 22 colours are a list of one Tab
  stop with one set of controls for the chosen colour; a set for each would be about 150 stops. A copy is put
  in use where it was taken from, so its edits show at once. `config_reference.rs` did not need changing.
  `settings_dispatch.rs` gained an end-to-end test, and `79.C12` is fixed here. A number box given something
  that is no number shows the old value again, which is egui's behaviour.
- **79.9 — Documentation and branch review.** _Files:_ `docs/configuration.md`,
  `Documents/DESIGN_DECISIONS.md`, `changelog.d/`, a `config_toml` fuzz seed, this section. _Tests:_
  each changelog sentence checked against the diff; `fuzz-replay`; `lint-markdown`. _Stop:_ the review
  names a new class of fault that is also on `main`.
  **Documentation done 2026-12-29.** The configuration page has a Custom themes section, which the exported
  reference links to. The `config_toml` fuzz target now looks up every theme a loaded config names, since
  loading alone never reached that code; it has four new seeds and new dictionary words, and one minute of
  fuzzing found nothing. The editor is not fuzzed: a program in the terminal cannot reach it.
  **Review done 2026-12-30.** Two reviewers read the whole branch and a third read the fixes, twice. What they
  found is `79.C13` to `79.C23` and `R79.20`.

### Task 79 rulings

All by the orchestrator, 2026-12-29. `R79.1`, `R79.2`, `R79.7` and `R79.9` are visible to users and are
also with the maintainer, with these answers in force meanwhile.

- **`R79.1` — preview in the real terminals, in every window.** The Settings window keeps the drafted
  theme, so the list does not change colour under the pointer. Keyboard focus previews as hovering does.
  Pointing at a light theme in dark mode previews it too: a hover that showed nothing would look broken.
- **`R79.2` — `[custom_themes.NAME]` in `config.toml`, with colours as `"#rrggbb"`.** A later file's
  section replaces the earlier one whole. The name of a built-in theme is refused.
- **`R79.3` — our own picker, built from egui parts:** a hex field, and hue, saturation and value as
  number boxes with sliders.
- **`R79.4` — B.21 stays with Task 262**, whose section the orchestrator updates.
- **`R79.5` — the editor is inline in the Theme tab.** No popup and no new binding.
- **`R79.6` — `SharedTheme`, not leaked palettes.** Leaking would lose one palette for every frame of a
  slider drag. A compile test showed that built-in themes stay `const` when their names become `Cow`.
- **`R79.7` — inline lists on Task 261's `item_row` replace both dropdowns.**
- **`R79.8` — a theme that `[theme]` or a preset uses cannot be deleted, and the message names the
  user. Renaming updates those references.** Otherwise the saved config would fail to load.
- **`R79.9` — 22 colours can be edited:** the 16 ANSI ones, foreground, background, cursor, cursor text
  and both selection colours. Interface colours are derived, with text forced to be readable, because a
  theme that makes Settings unusable cannot be fixed from inside Settings. The source says so.
- **`R79.10` — `79.C3` is deleted here, in its own commit**, and the build confirms that nothing used it.
- **`R79.11` — the files listed above are granted.** 79.3 and 79.5 only once Task 83 has merged.
- **`R79.12` — `79.C1` and `79.C2` are fixed here**, each with a test that fails on the old code.
- **`R79.13` — the keyboard scrolling helpers are moved once, in 79.1, not copied and merged later.**
  79.5 waits for Task 83, so a copy would have no fixed end. `settings_presets.rs` is granted for those
  helpers only. The Presets tab's existing tests are not edited: if one has to change, the move altered
  behaviour, and the work stops.
- **`R79.14` — a theme row's accessible name says which list it is in; its visible label does not.**
  Every theme is in both lists, so a screen reader would announce two identical "Dracula" rows. The
  accessible names are "Dracula, dark theme" and "Dracula, light theme". On screen the row still reads
  "Dracula", because the list's heading already says which it is. `item_row` could not give a row a name of
  its own, which `R79.15` settles. No screen reader sees this yet: freminal does not connect egui's
  accessibility tree to the platform until Task 89. The tests read that tree.
- **`R79.15` — `item_row` takes `label: impl Into<RowLabel>`,** which holds the visible text and,
  optionally, a separate accessible name. Plain text still converts and is its own name, so no caller
  changes. `row.rs` is granted for this only. Task 83 does not need it: its rows have unique names.
- **`R79.16` — each theme list is one Tab stop, with the arrow keys moving inside it.** `R79.7` replaced
  a control of one stop with a list of 27, so it owes this. It is not left for the hands-on build.
- **`R79.17` — `row.rs` is granted for a second function beside `item_row`** that says whether a row is a
  Tab stop. `item_row` and its callers stay as they are.
- **`R79.18` — the Presets tab's list has the same fault and is recorded as B.124,** not fixed here.
- **`R79.19` — A built-in theme's name is refused in Settings and accepted on load, where the user's
  theme wins.** The rule for this and later cases: a config stops freminal only for something the user
  could have got wrong. A release that adds a built-in theme is not that, and on Windows the user would
  see no error. So a taken name loads with a warning in the log, and the user's theme is used. Blank
  names, bad colours and a wrong ANSI count still stop the load. The built-in theme of that name cannot
  be chosen until the user renames theirs. The Theme tab says so if 79.5 can do that cheaply; if not,
  it is recorded as a known gap.
- **`R79.20` — Settings refuses a save that another config file would turn into a failed start.** It names
  that file. If that file was already broken, the save is not blocked. This follows from `R79.19`: the user
  renames their own theme and nothing shows them that another file depends on it. Falling back to a default
  theme was declined, since a mistyped theme name should still stop the load.

**A dependency on egui 0.38.1.** The colour sample is drawn before its list, so it shows a new choice one
frame late. That is never seen, because egui asks for another frame at once after any frame with input
events (`InputState::wants_repaint_after`). Only appearance rests on it. If anything that must be correct
comes to rely on it, it belongs in `EGUI_UPGRADE_ASSUMPTIONS.md`.

### Task 79 hands-on steps

For the maintainer's one validation run of v0.14.0. **Nobody has seen any of this on screen yet**: it has
been checked only by automated tests. The steps cover 79.1 to 79.8
and `R79.20`.

_Setup._ Put this in a file, for example `/tmp/theme-test.toml`:

```toml
[theme]
mode = "dark"
```

Start freminal with it, a state directory of its own so the real saved session is not touched, and no
restored session:

```sh
XDG_STATE_HOME=/tmp/theme-test-state freminal --config /tmp/theme-test.toml --working-directory ~
```

Press Ctrl+Shift+Comma, open the Theme tab, and place Settings so that the terminal stays in view. Do the
steps in order. Everything said about `main` comes from reading its code; the steps were not run there.
`main` means the code before Task 79, whose Theme tab has two dropdowns and previews only a chosen theme.

1. **Do:** rest the pointer on Dracula in the dark list. **Expect:** after a short pause the terminal turns
   Dracula. **On `main`:** fails; pointing at a theme previews nothing.
2. **Do:** sweep the pointer quickly down the list and off it. **Expect:** the terminal does not flash
   through the themes. **On `main`:** passes, because nothing is previewed. Only this task can break it.
3. **Do:** keep the pointer off the lists. **Expect:** the terminal is Catppuccin Mocha again.
   **On `main`:** passes, for the same reason.
4. **Do:** press Tab until a theme in the dark list is highlighted (Catppuccin Mocha, the current one), then
   press Down once. **Expect:** the next theme is highlighted and, after the pause, previewed.
   **On `main`:** fails; arrows move through an open dropdown and preview nothing.
5. **Do:** press Enter. **Expect:** the highlighted theme becomes the selected one. **On `main`:** passes;
   Enter chooses in an open dropdown too.
6. **Do:** press Cancel, then Discard. **Expect:** the terminal is Catppuccin Mocha again. **On `main`:**
   passes.
7. **Do:** open Settings again, point at a few themes without clicking, then press Cancel. **Expect:**
   Settings closes without asking about unsaved changes. **On `main`:** passes; pointing does nothing there.

_Custom themes (79.5)._ Quit, put this in the same file instead, and start freminal the same way:

```toml
[theme]
mode = "dark"
dark_name = "mine"

[custom_themes.mine]
foreground = "#f0e6d2"
background = "#3a0d0d"
ansi = [
  "#000000", "#cc4444", "#44cc44", "#cccc44", "#4444cc", "#cc44cc", "#44cccc", "#cccccc",
  "#555555", "#ff6666", "#66ff66", "#ffff66", "#6666ff", "#ff66ff", "#66ffff", "#ffffff",
]

[custom_themes.dracula]
foreground = "#d2f0d2"
background = "#0d3a0d"
ansi = [
  "#000000", "#cc4444", "#44cc44", "#cccc44", "#4444cc", "#cc44cc", "#44cccc", "#cccccc",
  "#555555", "#ff6666", "#66ff66", "#ffff66", "#6666ff", "#ff66ff", "#66ffff", "#ffffff",
]
```

1. **Do:** look at the terminal, the tab bar and the menus, and select some text. **Expect:** a dark red
   background, and everything readable. **On `main`:** fails; the unknown theme name stops freminal.
2. **Do:** open Settings, Theme tab. **Expect:** "dracula (custom, replaces the built-in)" and "mine (custom)"
   come first, "mine (custom)" is selected, and there is no plain "Dracula". **On `main`:** cannot be tried.
3. **Do:** point at the custom dracula, then move off and press Cancel. **Expect:** the terminal turns dark
   green, then dark red again. **On `main`:** cannot be tried.
4. **Do:** with Settings closed, in the file, change `mine`'s background to `#0d0d3a`, save, and choose Reload
   Config from the menu. **Expect:** open terminals turn dark blue at once. **On `main`:** cannot be tried.

_The theme editor (79.8)._ Carry on from there, and open Settings, Theme tab again. The editor is at the
bottom of it, under "Your themes".
None of this is on `main`, which has no custom themes, so every step fails there, except step 7.

1. **Do:** press Tab until "Copy the dark theme" is highlighted, and press Enter. **Expect:** "mine copy" is
   the dark theme, and its name is selected in the name box.
2. **Do:** type `test`. **Expect:** the name changes in every list as you type.
3. **Do:** using only the keyboard, choose Background in the list of colours, Tab to the hue slider and hold
   Right. **Expect:** the terminal, the menus and the sample change colour as the slider moves.
4. **Do:** drag Saturation to 0 and back with the mouse. **Expect:** the background turns grey, then returns
   to the same hue.
5. **Do:** choose Cursor, turn "Choose automatically" off and on. **Expect:** the cursor does not change
   colour, and the controls below work only while it is off.
6. **Do:** choose Red, type `red` in the hex box and press Apply. **Expect:** nothing is saved, a message says
   what to fix, and the box has the focus.
7. **Do:** type `#ff0000` there, Tab to Apply and press Enter twice. **Expect:** it saves both times, and Apply
   stays highlighted. **On `main`:** the first press takes the highlight away (`79.C12`).
8. **Do:** press Delete under the list of your themes. **Expect:** it is refused, and the message says the dark
   theme uses it. Choose another dark theme and press Delete again: it is gone.
9. **Do:** press Cancel, then Discard. **Expect:** the terminal shows `test` again, as last applied.

_A save that another config file would break (`R79.20`)._ Quit. This needs a start without `--config`, so it
uses a config directory of its own:

```sh
mkdir -p /tmp/theme-test-config/freminal
cp /tmp/theme-test.toml /tmp/theme-test-config/freminal/config.toml
printf '[presets.work]\ndark_theme = "mine"\n' > /tmp/theme-test-later.toml
XDG_CONFIG_HOME=/tmp/theme-test-config XDG_STATE_HOME=/tmp/theme-test-state \
  FREMINAL_CONFIG=/tmp/theme-test-later.toml freminal --working-directory ~
```

1. **Do:** open Settings, Theme tab, choose `mine` under "Your themes", change its name to `other` and press
   Apply. **Expect:** Settings stays open and says "Not saved", naming `/tmp/theme-test-later.toml`.
   Check that the whole message can be read. **On `main`:** cannot be tried.
2. **Do:** change `mine` to `other` in `/tmp/theme-test-later.toml`, save, and press Apply again.
   **Expect:** it saves. Quit and run the last command again: freminal starts.
3. **Do:** put `mine` back in `/tmp/theme-test-later.toml`, save, open Settings, change the font size and press
   OK. **Expect:** Settings closes and a "Config warning" in the terminal window says freminal will not start
   next time. Check that it stays long enough to read. Remove the file afterwards.

_Questions only the maintainer can answer:_ is the editor easy enough to find below two lists of 27 themes, and
does the sample say enough about a theme that is not in use?

_A question only the maintainer can answer:_ does the 200 ms pause before a preview feel right? It is there
so that crossing the list cannot flash the terminals (`79.C6`), and a preview
also waits until 500 ms after the last one changed, so moving slowly down a list changes the terminals about
twice a second. Does that feel too slow? The 500 ms is what keeps any input to five changes a second,
apart from a new choice or an edit, so it cannot simply be shortened.

_Left out on purpose,_ because automated tests cover them:

- A pane whose preset sets the theme it shows keeps it while others preview.
- The old `[theme] name` key: Settings shows that theme, and another can be chosen (`79.C1`, `79.C8`).
- A config managed by another tool: nothing can be chosen or previewed, and Page Up and Page Down scroll.
- Two windows with different light or dark preferences in `auto` mode (`79.C2`, `79.C10`).
- Enter or Space held on a button while the pointer rests on a theme (`79.C6`).

### Task 79 cleanup entries

- **`79.C1` — With the old `[theme] name` key set, Settings shows the wrong dark theme** (`settings.rs`,
  `show_theme_tab`). It shows `dark_name`, not the theme in use, and choosing Catppuccin Mocha has no
  effect, because `name` wins while `dark_name` is that default. _Fix:_ show the theme in use, and clear
  `name` when a dark theme is chosen. _Fixed in 79.1._
- **`79.C2` — Previewing a theme and going back leaves every window on one theme**
  (`settings_dispatch.rs`, `change_preview_theme`). In `auto` mode, windows whose light or dark
  preference differs stay on the wrong theme until Settings closes. Rare on `main`; hovering makes it
  common. _Fix:_ going back to the committed theme ends the preview, as Cancel does. _Fixed in 79.2._
- **`79.C3` — `SettingsModal::show` has no callers** (`settings.rs`). It drew Settings inside a terminal
  window. _Deleted in its own commit_ (`R79.10`).
- **`79.C4` — The Theme tab needs the keyboard scrolling the Presets tab has** (`settings_theme.rs`).
  This follows directly from `R79.7`: inline lists make the tab taller than its window, so a focused row
  can be out of sight, and with a read-only config the keyboard cannot reach what is below. The same
  is due for any tab that gains a list. _Fix:_ move the helpers out of `settings_presets.rs` into one
  shared place that both tabs use (`R79.13`). _Fixed in 79.1._

From the review of 79.1 to 79.4 (2026-12-29):

- **`79.C5` — Keys sharing one frame could choose the wrong theme** (`settings_theme.rs`). Enter then an
  arrow chose the row the arrow moved to, and a Tab then an arrow lost the Tab and moved in the list
  being left. A second review found that Shift+Tab then Enter still chose from the list being left.
  _Fixed:_ the keys are acted on in order up to a Tab. After it, movement is ignored, and Enter or Space
  chooses nothing if the Tab went back. egui moves once for two Tabs in a frame.
- **`79.C6` — Moving across the lists flashed every terminal** (`settings_theme.rs`). Each row crossed sent
  its theme to every pane without a preset theme of its own, and the lists alternate dark and light themes, a photosensitivity risk.
  _Fixed:_ what is pointed at is previewed after staying the same for 200 ms, so pointing causes at most
  five changes a second. Choosing still shows at once. A second review found that holding Enter on Apply
  with the pointer on a row still flashed, because the preview returned at once after each Apply. It was
  made to settle again after Apply and Reload, which was not enough (`79.C14`). Enter and Space held on each button were tried, and none alternates.
- **`79.C7` — A focus request on a row Tab skips did nothing** (`row.rs`, `settings_theme.rs`). It would
  have met Task 89's screen reader users. _Fixed:_ each row offers the focus and the
  lists obey, in order with any keys of the same frame.
- **`79.C8` — Choosing the theme already in use made Settings look unsaved** with the old `[theme] name`
  key set (`settings_theme.rs`). _Fixed:_ it writes nothing.
- **`79.C9` — Three older tests could not fail for what they claim** (`settings.rs`), and a comment said
  the Settings window cannot be tested (`visual_preview.rs`). _Fixed:_ they run the production code. A
  new test follows a pointed theme from the Settings window to each window and pane.
- **`79.C10` — In `auto` mode, windows of the other preference ignore the draft**
  (`settings_dispatch.rs`, `window.rs`). The preview holds one theme, that of the Settings window's
  preference. So a theme drafted for the other one is not shown in the windows that would use it, and
  after an OS switch during a preview they keep the old preview. Also on `main`. _Fix:_ preview each
  window's own drafted theme. _Verified by_ `two_schemes` tests of both cases. _Fixed in 79.5._
- **`79.C12` — The first Apply took the keyboard focus off the button** (`settings.rs`). The status line it
  adds moved the bottom buttons to new ids. Also on `main`. _Fixed in 79.8:_ the row has an id of its own.
- **`79.C11` — Two custom themes can differ only by spaces around their names** (`custom_theme.rs`), and
  look the same in a list. _Fix:_ the editor trims a new name and refuses one that then matches another;
  a config that already holds both still loads. _Fixed in 79.7._

From the review of the whole branch by two reviewers (2026-12-29). All are new with this task unless it says
otherwise, and all are fixed. The first eight are in one commit (`ae95b9ea`):

- **`79.C13` — After a refused hex value, moving Hue went on to change Saturation** (`theme_editor_panel.rs`).
  The message going away gave each control's id to the next. _Fixed:_ every control has an id of its own.
- **`79.C14` — A preview could still flash the terminals** (`settings_theme.rs`): while the theme under the
  pointer was being renamed, and with Enter held on Apply at a key repeat slower than the 200 ms. This was
  the part of `79.C6` left open. _Fixed:_ only the user's own pointing starts a preview. A third reviewer
  then reached 9.5 changes a second by also moving the pointer one pixel after each key repeat. _Fixed:_ no
  preview starts within 500 ms of the last change, so one second holds at most five changes. A test with random
  input found one more way (Enter on the theme already chosen), also fixed; over 960 runs of 1,500 steps the
  worst second then had four.
- **`79.C15` — A reload that changed the list of themes moved the focus to another theme**
  (`settings_theme.rs`), which was then previewed. _Fixed:_ a row is known by its theme, not its place.
- **`79.C16` — The theme lists took keys behind "Save before closing?"** (`settings_theme.rs`), so Save could
  write a theme nobody chose. _Fixed_ for the lists. Other controls behind that prompt still answer Enter,
  also on `main`; that belongs with Task 267, and the orchestrator has been asked to add it there.
- **`79.C17` — Tests of this task took up to 26 s** alone and over 60 s under load, against a limit of 120 s.
  _Fixed:_ the harness stops when nothing is left to happen. The slowest now takes about 4 s.
- **`79.C18` — A reload called every config warning a "Config deprecation"** (`settings_dispatch.rs`). Also on
  `main`. _Fixed:_ "Config warning".
- **`79.C19` — Deleting a theme could be refused for a reason the user cannot see** (`theme_editor.rs`), with
  the old `[theme] name` key overriding `dark_name`. _Fixed:_ only the theme in use counts.
- **`79.C20` — `SettingsModal` kept a colour scheme nothing read** (`settings.rs`). _Fixed:_ removed.
- **`79.C21` — Settings could save a config that stops freminal at its next start** (`settings.rs`), when a
  `FREMINAL_CONFIG` file uses a theme that was renamed or deleted, or has its own `[custom_themes]`. On
  Windows no error is shown. A form of it is on `main`: removing the last key binding of one's own can bring
  back a bad one from the system file. _Fixed_ in its own commit, as `R79.20` rules
  (`config::check_next_start`). A review found that correcting half of the other file after a refusal made it
  count as already broken. It is not: it was healthy until the refusal, so Settings goes on refusing until the
  files load, or until a successful Reload Config or reopening Settings.
- **`79.C22` — After some trackpad scrolls no preview came until the pointer moved** (`settings_theme.rs`).
  _Fixed:_ two earlier frames of input count, not one.
- **`79.C23` — Some tests passed with the behaviour removed**, Enter behind "Save before closing?" among them.
  _Fixed:_ tests added, and three pieces of code nothing needed removed.
- **`79.C24` — Reopening Settings forgot when the last preview changed** (`settings.rs`), so the next one could
  start 200 ms later and not 500. Found by the pull request's review. _Fixed:_ the first frame of a new
  session counts as the last change. The old time cannot be kept, as the review proposed: each Settings window
  has a clock of its own that starts at 0, so it would have kept previews off for as long as the last window
  was open. The random test now closes and reopens Settings, on one time line. Over 960 runs of 1,500 steps
  its worst second had six changes before the fix and has five, the limit, after.
- **`79.C25` — An arrow key at the end of a list did not take the preview back from the pointer**
  (`settings_theme.rs`), nor did Home, End, Left, Right or an assistive focus request that moves nothing.
  _Fixed:_ an attempted move counts as using the keyboard. If the pointer is used in the same frame, it wins.
- **`79.C26` — A test pressed the wrong Cancel on nightly** and failed CI's coverage job (test harness only).
  While "Save before closing?" is up there are two, and the harness took the first in egui's map of nodes,
  whose order follows a hash that differs on nightly. _Fixed:_ a lookup by name fails if two controls have it,
  and the prompt's buttons are looked up inside the prompt. The test was weak too: its focus was on the theme
  already chosen, so Enter getting through would not have shown.
- The changelog and the user docs said that every terminal shows an edit live. One whose preset sets the theme
  changes on Apply. _Fixed._
- Wording in the documentation, the design note and the hands-on steps. _Fixed._

Accepted:

- Holding an arrow key on a colour slider changes the colour of a theme being shown at the key repeat rate,
  about 30 times a second on a fast setting. It is the user's own edit in
  small steps, not two themes in turn, so the limit does not apply to it.
- A hard link from `FREMINAL_CONFIG` to the user's file is not recognised on Windows, where the standard
  library can compare only resolved paths; another spelling of the same path is recognised. A
  harmless rename may then be refused.
- A pane whose preset sets a custom theme does not preview an edit of that theme's colours; it gets them on
  Apply. A pane whose preset sets its theme never previews (`R79.1` changes only the global theme).
- A misspelled optional key in a theme is ignored, as in presets.
- After Apply, Reload or a rename, a theme under a resting pointer is not previewed again until the pointer
  moves. Rows that move under a resting pointer preview nothing either, which replaces an earlier entry here.
- After a reload, focus in the list of the user's own themes goes to the first of them.

---

## Task 80 — Font Ligatures Per-Profile Toggle

Ligatures move from a global toggle to per-profile (Task 78), plus an in-session keybinding.

Recon correction: ligatures are **already** a per-window widget toggle, not merely a config value
— `LigatureShaping::from_config` (`widget.rs:3576`), used in render at `:4712` and `:4771`, with a
preview path at `:6624`. The shaping cache key already includes `ligatures` (`shaping.rs:321`),
which helps. But the toggle is reset by any config apply, so an in-session toggle must be tracked
as a session override or the next Settings Apply will silently undo it. A ligature change also
invalidates the glyph atlases (`invalidate_all_pane_atlases`).

Inherited from Task 260: the `ToggleLigatures` action exists as a no-op and stays unbound by default
(`R260.5`).

**Recon, 2026-12-30.** "Profile" shipped as "preset" (`R78.4`), and a pane already keeps its preset's
resolved values in `PanePreset`; presets are never merged into `Config`. One widget draws every pane
of a window, so the window-wide toggle described above cannot hold a mode per pane. A ligature change
needs the pane's cached content cleared, not the glyph atlas: `GlyphKey` is glyph id, face and size.
The change selects between two existing shaping paths that `shaping_ligatures` and
`shaping_full_redraw` already measure, so it needs no new benchmark.

Rulings (orchestrator, 2026-12-30):

- **`R80.1`** The window-wide widget toggle is removed.
- **`R80.2`** The global value, committed or previewed, is read from `applied_preview.ligatures`. Each
  pane keeps the mode its cached rows were shaped in, and a difference clears that pane's content.
- **`R80.3`** `80.C1` is part of this task.
- **`R80.4`** Toggle Ligatures acts on the focused pane. A split starts without it.
- **`R80.5`** The toggle survives a config reload unless that pane's configured value changed, as the
  menu bar toggle does.
- **`R80.6`** One switch, not one per OpenType feature. `dlig` stays off. A new preset follows the
  global setting.
- **`R80.7`** No default key. The action is bindable, and the command palette reaches it by keyboard.
- **`R80.8`** Wording that still says "theme and bell" is fixed by the subtask that owns the file, never
  by a sweep of its own: `panes/mod.rs` and `pane_preset.rs` in 80.3, `keybindings.rs` and
  `config_example.toml` in 80.4, `docs/`, `LAYOUT_FORMAT.md` and `changelog.d/presets.toml` in 80.5. A
  mention in a file no subtask owns is reported, not added to the nearest one.
- **`R80.11`** The toggle's state lives in its own small module, `pane_ligatures.rs`, and a pane holds one
  value of its type. The module owns the toggle and nothing else: not the global mode, not the preset's
  value, and not the choice between them.
- **`R80.12`, extended by `R80.13`** An explicit choice about a pane's configuration clears that pane's
  manual toggle. It has three triggers: an Apply that changes the pane's configured value, a reload that
  does, and Switch Preset. Switch Preset clears it even when the new preset has the same mode: the user
  has just overruled the toggle, and a matching value is no reason to keep it. A preview and its Cancel
  leave the toggle alone. A preview is a view of a candidate configuration and Cancel
  returns to the committed one, so neither says anything about this pane. An Apply does. **An Apply that
  changes a pane's configured value therefore discards that pane's manual toggle.** That follows from
  `R80.5` and is deliberate.
- **`R80.14`** A pane's manual toggle outranks a preview, and that is correct: a preview shows a candidate
  configuration, and a pane the user has overridden keeps showing what they chose. The gap is
  discoverability. A toggle equal to the configured mode is invisible, so a later preview that does not
  show on that pane looks like a bug and not like the user's own earlier choice. If this is noticed in
  hands-on use, the fix is to make the override visible, not to change the precedence. Cancel must not
  clear the toggle: that would make it a statement about the pane, when it is the opposite.
- **`R80.15`** The `freminal-pending-visual-preview` skill, which said a ligature preview is written to a
  field, is corrected here. Only that statement changes.

Subtasks, in order. 80.3 was to wait for Task 96, which edits the same render loop. It did not have to:
Task 96 leaves `widget.rs` alone and its loop still makes one identical `show()` call per pane. 80.4 needs
80.3, and 80.5 needs both. Task 82 waits for this task, because both take actions out of the same two
"does nothing yet" tests.

| Subtask | Scope                                                                      | Status  |
| ------- | -------------------------------------------------------------------------- | ------- |
| 80.1    | The `ligatures` preset key: config, example, Nix, site data, fuzz seeds    | Done    |
| 80.2    | Presets tab (editable and read-only) and the preset list's summary         | Done    |
| 80.3    | Each pane shapes in its own mode; the widget toggle and its setter go away | Done    |
| 80.4    | Toggle Ligatures works on the focused pane                                 | Done    |
| 80.5    | Docs, changelog, branch review                                             | Done    |
| 80.C1   | `clig` follows the setting                                                 | Done    |
| 80.C2   | A redraw of unchanged text keeps the selection                             | Done    |

**80.2's contract missed the Switch Preset note** (`SWITCH_NOTE`, "Theme and bell change now"). The
implementer caught it and reported it, and it was fixed in 80.2. Later contracts for this task list the
notes a window shows as well as its rows.

**80.3, as built.** `show()` takes the pane's mode, and `PaneRenderCache` remembers the mode its rows were
shaped in, beside the theme they were drawn with. `show()` clears the pane's content when the two differ,
so no place that changes the setting has to. No new module and no field on `Pane` was needed.
`FreminalGui::pane_ligatures` is the one place that combines the preset with the global value.

- _Cost:_ instructions per `show()` frame (callgrind, uncommitted probe, two runs each): idle 29,982 to
  29,957, full rebuild 188,799 to 188,309. No committed benchmark covers a whole `show()` frame.
- _Not covered by a test, the render loop's own call:_ nothing runs the real `update` (`B.126`). Dropping
  the per-pane call altogether fails clippy as dead code, but a subtler mistake, such as passing the
  global mode, would pass every check.
- _Not covered by a test, the fold placeholder's mode:_ its text has no ligatures in the bundled font, so
  a wrong mode there cannot be seen with it. That depends on the font: with one that ligates the
  placeholder's text, a user could see it.

**80.4, as built.** `LigatureToggle` in `pane_ligatures.rs` is either "follow the config" or the mode the
user chose, and every method is handed the pane's configured mode. `FreminalGui::pane_ligatures` now takes
the pane and applies the toggle last. `commit_presets_and_theme`, which resolves each pane's preset again, compares the
pane's configured mode before and after and drops the toggle on a difference. Its "before" is the config
being replaced, not the previewed value, which by then already equals the new one.

- _Toggling during a preview_ flips what the pane shows then. If the preview is cancelled, the pane can be
  left with a toggle equal to its configured mode, which is the invisible override of `R80.14`. Toggling
  twice, switching preset, or an Apply that changes its setting ends it.
- _Cost:_ instructions per `show()` frame against 80.3: idle 29,957 to 29,979, full rebuild 188,309 to
  about 188,750. That probe does not run the toggle lookup. One that draws a whole window does, and gave
  169,743 and 170,164 without the lookup, 169,333 and 171,280 with it: no difference above its noise.

**`R80.7`, shown and not assumed.** Two tests go from keys to glyphs. In one, a config file with a
`toggle_ligatures` line is loaded by the production loader and applied, and pressing its keys changes the
focused pane. In the other nothing is bound: the palette's default shortcut, typing and Enter do the same.
The program in the pane receives nothing in either. They do not cover winit's own key events, the Reload
Config action (the config is applied directly), or the real `update` (`B.126`).

**Cross-platform checks.** `check-msrv`, `check-macos` and `check-windows` ran once, on the tree after
80.2. 80.1 had no run of its own.
`check-macos` leaves out the `freminal` crate, so it says nothing about 80.3 or 80.4. Only the macOS `Test`
job on the pull request runs that code there.
`check-docs` first ran on the tree after `80.C1`, and is part of every subtask's checks from 80.3.

- **`80.C2` — a ligature or font change dropped the text selection. Done 2026-12-31.** Surface point:
  `PaneRenderCache::invalidate_content`; found by the branch review. It forgot the text last drawn, and the
  selection auto-clear took the missing text for changed text, so the highlight vanished and Copy had
  nothing to copy. **The fault is older than the toggle:** changing the global setting or the font did the
  same in v0.13.4. The toggle only put it one key away. The function now keeps that text, which only the
  auto-clear reads, so one fix covers every caller: toggle, Switch Preset, Apply, reload and preview, and
  font, zoom and DPI changes.
  **When the grid also changes:** a font size, zoom or DPI change can alter the pane's columns or rows. On
  the primary screen a new column count reflows the text and the selection follows it. A change that
  alters the visible text without a reflow can still clear the selection, such as one of rows only, or any
  resize on the alternate screen. The changelog claims only the case where the grid stays as it is.
  **Tests:** two failed before the fix, and two controls check that text rewritten in the same frame still
  clears the selection.
  **Cost:** instructions per `show()` frame. Against the first baseline (29,982 and 188,799): idle 29,996,
  full rebuild 188,319. Against the tree just before the fix, with `main` merged (29,910 and about
  188,190): +0.3% and +0.1%.
- **`80.C1` — "ligatures off" left contextual ligatures (`clig`) on. Done 2026-12-30.** Surface point:
  `ligature_shaping.rs`, whose feature list set `liga` and `calt` only, while the option's descriptions
  named `liga` and `clig`. harfrust enables `clig` by default. Found by reading. The list now sets `clig`
  too, and the descriptions name all three features.
  **How narrow it is:** 60 of the 4,731 font files installed on the development machine have a `clig`
  feature, 46 of them for Khmer, and none of the repository's 13 fonts does. The changelog says
  the fonts are uncommon and gives no counts (`R80.9`).
  **Coverage gap:** with no such font in the repository, no existing test could have caught this, and no
  golden output changed or was edited. The new test renames IBM Plex Sans's `liga` feature to `clig` in
  memory. It failed before the fix (one ligature glyph where two letters were expected). It proves that
  freminal sets the feature from the setting, not that any real font's rendering changes.
  **Khmer** spelling needs `clig`. harfrust 0.15.0 applies the caller's features and then the script's
  overrides (`planner.rs:155-167`), Khmer's override enables `clig` (`khmer.rs:269-276`), and
  the later value wins (`map.rs:505-507`). A test pins this by behaviour, so an upgrade cannot undo it
  unnoticed.
- **`R80.10` (orchestrator, 2026-12-30) — other scripts need no exemption.** Fonts for Lepcha, Arabic, Lao
  and Burmese also use `clig`, and harfrust protects none of them. OpenType registers `rlig` for ligatures
  "required for correct display of a script" and calls `clig` a "discretionary feature" open to user
  control. freminal never sets `rlig`, and harfrust enables it for every script. So a font that marks its
  required ligatures as the specification says keeps them, including fonts nobody here has seen. Khmer is
  the known exception, because its own script specification uses `clig`; a font for another script that
  puts a required form in `clig` would lose it. `liga` was already off for these scripts under this
  setting, so the fix extends an existing effect to one more feature. This argument settled the question,
  not inspection of rendered text in those scripts.

---

## Task 81 — Search Cost, Caps and Benchmark

**Re-scoped at activation (`R140.1`).** The stub called for adding regex search. Regex search
already ships: the search bar has a Regex checkbox, matches with `regex::Regex`, supports `(?i)`
case-insensitive mode and shows a compile-error label (`search.rs:259-274`, `:624-648`). The
engine question in the stub is also settled — `regex` is already a direct dependency and
`fancy-regex` is not in `Cargo.lock`; adopting a backtracking engine would make the cost and
safety problem worse, not better.

What is actually missing, all of it from recon:

- **No caps of any kind.** No match cap, no `size_limit`, no `dfa_size_limit`. The OSC 99 filter
  already sets `REGEX_SIZE_LIMIT = 1 << 20` (`osc99/filter.rs:25`), so the precedent exists and
  search ignores it. A query of `.` yields one span per character, and `matches_to_highlights`
  walks every span every frame (`search.rs:364-377`).
- **The regex is recompiled on every run**, not only on a query change (`search.rs:259`).
- **Matching runs on the GUI thread, per frame, unbounded** (`widget.rs:4274-4300`), re-scanning
  the whole corpus from scratch per keystroke, allocating a `String` and two per-byte `usize`
  vectors per row — 16 bytes of column map per text byte.
- **The corpus fetch decompresses all of scrollback on the PTY thread**
  (`ensure_decompressed`, `flatten.rs:2054`), blocking child-output parsing while it runs.
- **No benchmark times the search path at all.** The only benches touching it report memory, not
  time. `performance-benchmarks` requires the benchmark to be added first.

A user-supplied regex over the whole scrollback is a trust-boundary surface
(`freminal-trust-boundary`): caps are named constants with boundary tests, and failure is
uniform and leaks nothing.

Open for the lead (`Q81.x`): which thread matching ends up on, and whether the fix is a cap, time
slicing, keystroke coalescing or a worker (the corpus is already an `Arc`, so handing it off is
cheap); the cap values; and whether B.74 and B.66 (stale corpus after in-place edits, and
translating a stale corpus through the reflow log) are pulled in, since their triggers fire if
this task touches the corpus.

Explicitly out of scope unless the maintainer rules otherwise: multi-line matching across wrapped
or logical lines, and tab- or window-wide search. Both were offered and declined at activation.

### Task 81 activation pass: corrections to the recon

**Status: every question is ruled (2026-12-27). 81.1 to 81.3 run first, then a report on the
baseline before 81.4 starts.** Line numbers are against `f706e1e2`.

- **Matching does not run per frame.** `widget.rs:4274` runs it only when `needs_refresh()` holds:
  the query, a toggle or the corpus changed. The cost is per keystroke, and up to four times a
  second while output arrives. It is still on the GUI thread and unbounded.
- **`matches_to_highlights` does not run per frame either.** Its one call (`widget.rs:4803`) is in
  the full-rebuild branch. It does walk every match there: 0.4 ms over 904,379 matches.
- **There are caps, but none that search chose.** `Regex::new` applies the crate's defaults: 10 MiB
  for the compiled program and 2 MiB for the lazy DFA cache. `SEARCH_TRANSLATION_BUDGET` (250,000,
  `reflow_anchors.rs:67`) also bounds how many matches a splice may translate. Match count and query
  length are unbounded.
- **The OSC 99 limit is the wrong value to copy.** At 1 MiB, `(?i)\w{0,60}zq` stops compiling; it
  works today. See `Q81.3`.
- **The error label is shown for one frame only.** See `81.C2`.
- **Recompiling is not the cost.** An ordinary pattern compiles in 0.1 to 1.2 ms. Building each
  row's text and its two column maps is nearly all of a search.
- **Decompression is not the main cost of the corpus.** At 10,000 rows, cutting a corpus from
  compressed scrollback takes 32 ms, and 26 ms when the rows are already decompressed. The rest is
  rebuilding cells, format tags and URL matches that `search_corpus` throws away.
- **One benchmark does time part of the path.** `bench_scrollback_flatten` times the scrollback
  flatten, over 1,024 live rows. Nothing times a compressed corpus, `search_corpus` or `run_search`.
- **The corpus becomes an `Arc` only on the GUI side** (`view_state.rs:977`); the reply carries plain
  `Vec`s. Handing it to a worker is still cheap.

### Task 81 measurements

Medians from a throwaway release build in `/tmp`, on a 124-column grid of coloured log text. They
show scale only: the machine was shared, and 100,000-row figures varied by up to 2x between runs.
**The baseline below replaces them wherever both have a figure.** 10,000 rows is the default scrollback limit and 100,000 the maximum.

| Work                                                    | Thread | 10,000 rows | 100,000 rows |
| ------------------------------------------------------- | ------ | ----------- | ------------ |
| Cut a corpus, scrollback compressed                     | PTY    | 32 ms       | 357 ms       |
| Prototype: read rows in place, scrollback compressed    | PTY    | 4.8 ms      | 72 ms        |
| Search `needle`                                         | GUI    | 8.2 ms      | 83 ms        |
| Search with no match                                    | GUI    | 8.0 ms      | 77 ms        |
| Regex `.` (904,379 and 9,002,189 matches)               | GUI    | 32 ms       | 351 ms       |
| Regex `(\w{1,20} ){1,8}zq`, no match                    | GUI    | 105 ms      | not run      |
| Regex `[\w\s]{200}zq\|.`                                | GUI    | 384 ms      | not run      |
| Prototype: `needle` over row text extracted once        | n/a    | 0.7 ms      | 6.4 ms       |

Three conclusions shape the plan:

1. A match cap alone does not help: a search that finds nothing costs as much as one that does.
2. The corpus holds 16 bytes per character (about 15 MB and 150 MB) for as long as search is open.
   The same text needs about one byte per character.
3. The prototype in-place reader returned exactly the current corpus on this narrow-text fixture. It
   did not cover wide cells inside blocks, so 81.4 must prove equality there.

### Task 81 baseline

Captured 2026-12-27 at `78ef6d72` with release benchmark binaries, before 81.4. Medians of two passes
over every group. A run counted only if CPU pressure (PSI `some`) was under 2% and idle at least 90%
when it started, and pressure averaged under 2% while it ran. The accepted runs started at 0.01 to
0.44% pressure and 90 to 98% idle, and averaged 0.37 to 1.08% while running. One run was discarded at
2.78%.

| ID                      | Thread | 10,000 rows, pass 1 / 2 | 100,000 rows, pass 1 / 2 |
| ----------------------- | ------ | ----------------------- | ------------------------ |
| corpus `live`           | PTY    | 3.92 / 3.43 ms          | 48.2 / 52.4 ms           |
| corpus `compacted`      | PTY    | 16.4 / 14.6 ms          | 179 / 205 ms             |
| corpus `compressed`     | PTY    | 19.8 / 15.8 ms          | 201 / 229 ms             |
| search `literal_hit`    | GUI    | 7.84 / 7.71 ms          | 76.9 / 77.2 ms           |
| search `literal_miss`   | GUI    | 8.28 / 8.22 ms          | 80.6 / 84.3 ms           |
| `regex_every_char`      | GUI    | 32.3 / 32.1 ms          | 321 / 332 ms             |
| `regex_heavy`           | GUI    | 85.6 / 85.8 ms          | 675 / 680 ms             |
| `highlights`            | GUI    | 0.369 / 0.383 ms        | 5.02 / 4.82 ms           |

**Is the PTY thread's share the larger one? For an ordinary search of settled scrollback, yes; not
always.**

- **Confirmed:** cutting a corpus from compressed scrollback costs 1.9 to 2.4 times a search that
  finds nothing at 10,000 rows, and 2.5 to 2.7 times at 100,000. That is the comparison `R81.2` rests
  on. The scratch figures below overstated it: 357 ms against 77 ms was 4.6 times.
- **Not so for live rows.** Scrollback that has not been through an idle pass yet cuts in under half
  or two thirds of the time of the search. Output that never pauses leaves rows in that state, so the
  repeated refresh while output streams is cheaper than `Q81.2` assumed.
- **Not so for a costly pattern.** `regex_heavy` holds the GUI thread for 0.68 s at 100,000 rows, the
  longest stall measured, against 0.2 s for the corpus. Only 81.6 removes it.

**Do not compare corpus work against this table.** The two passes differ by up to 25% on the corpus
rows and by less than 5% on the search rows, so a 15% regression in the corpus would not show. Corpus
changes are judged by interleaved runs of the before and after binaries on a quiet machine.

The cause of that spread is not established. What the runs do show: the text is generated from the row
number, so its content and compression ratio are the same every time. At 100,000 rows the spread is
between processes (201 ms with a 1 ms interval in one, 229 ms with a 14 ms interval in the other), and
the 10,000-row IDs moved the opposite way. Each cut allocates and frees megabytes of cells, tags and
output, so allocation and page faults are the first suspect; it has not been tested. Movement
in opposite directions is also what a cause outside the code under test would look like.

**Prediction, written before 81.4 is measured.** 81.4 allocates far less. If allocation is the cause,
the spread between interleaved runs, as a share of the time, shrinks along with the time, and that is
a finding about the old code. If the time drops and the relative spread does not, the spread is
measurement noise and says nothing about the code.

### Task 81 subtasks

**81.4 and 81.6 carry the task equally, for different workloads.** 81.4 shortens the wait on the PTY
thread, the larger half of an ordinary search once scrollback is compacted or compressed. 81.6 takes
matching off the GUI thread, where a costly pattern causes the longest stall of all. 81.4 comes first
because it is self-contained, not because the GUI side matters less.

**All serial, in numeric order.** 81.1 comes first because every later claim is measured against
it. 81.2 and 81.3 fix live bugs in the code 81.6 replaces, and must be separately revertible. 81.6
needs the types from 81.5. 81.4 touches only the buffer and emulator crates and could run beside
81.2 and 81.3, but one worktree and one benchmark machine make that not worth it.

Every subtask ends with the suite green and runs:

```text
cargo xtask test
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo machete
```

Common prohibitions: no file outside the subtask's list; no multi-line or cross-pane search; no
query, pattern error or corpus text in any log or `Debug` output; no `bool` parameter; no raw `as`
between numeric types; no plan or task number in source. Common stop conditions: a file outside the
list is needed; a benchmark row regresses over 5% on two interleaved passes, or callgrind passes
this plan's limits; a test's tolerance would have to be loosened. Each implementer reports the files
changed and the results, then waits for review.

#### 81.1 — Benchmarks first

- **Scope:** `freminal-terminal-emulator/benches/buffer_benches.rs`; new
  `freminal/benches/search_bench.rs`; the `[[bench]]` entry in `freminal/Cargo.toml`; the search rows
  of `.opencode/skills/freminal-bench-table/SKILL.md`.
- **Deliverable:** group `bench_search_corpus` with IDs `live/10000`, `compacted/10000` and
  `compressed/10000`, timing `TerminalHandler::search_corpus(0)`. Cutting a corpus decompresses the
  rows, so the untimed setup restores the storage state before every sample. Group `search` with IDs
  `literal_hit/10000`, `literal_miss/10000`, `regex_every_char/10000`, `regex_heavy/10000` (the
  pattern `(\w{1,20} ){1,8}zq`) and `highlights/10000`. 100,000-row variants run only when the
  filter names `100k`, as `reflow_full_depth_100k` does. Baseline numbers go in this section.
- **Prohibitions:** no production change; no new public API for the bench's sake.
- **Stop:** a scenario cannot be reached through existing public API.

**Done**, baseline below. `live` rebuilds the emulator before every sample, because one cut leaves a flatten
cache on each live row and would make every later sample cheaper than a real first cut.

#### 81.2 — A search reply never blocks the PTY thread (`81.C1`)

- **Scope:** `pty.rs`, `terminal/widget.rs`; new `gui/search_reply.rs`; its `mod` line in
  `gui/mod.rs`.
- **Deliverable:** `SearchReplySender` replaces the raw sender of the one-slot channel. It never
  blocks: an unread reply is removed and the newest one takes its place. The receiving side keeps its
  type, so the pane fixtures do not change. The GUI takes the reply while search is open, and
  discards it while search is closed, so a closed search on a drawn pane keeps no corpus.
- **Tests:** two replies stored with no reader return at once and leave the newer; a reply arriving
  after close is discarded on the next drawn frame; one end-to-end test through the real consumer
  thread sends two requests with no reader, then shows child output still reaching a snapshot.
- **Prohibitions:** no change to `step_corpus` rules or to `input_event_needs_repaint`.
- **Stop:** the end-to-end test cannot be made deterministic without a sleep.

**Done.** The freeze reproduced: `unread_search_replies_do_not_stop_the_pane` drives the real consumer
thread, timed out at its 30-second hang guard before the fix, and passes in 10 ms after it. It needs
search closed (or the pane hidden) with two replies unread, so opening and closing search twice
before the first reply is enough.

#### 81.3 — Lasting search errors, and highlights that follow new results (`81.C2`, `81.C3`)

- **Scope:** `view_state.rs`, `search.rs`, `terminal/widget.rs`.
- **Deliverable:** `SearchState` holds a `SearchStatus` (`Idle`, `Complete`, `Rejected(QueryError)`)
  that the bar reads every frame, replacing the per-frame `search_error` local. `QueryError` is
  `InvalidPattern { reason }` or `PatternTooLarge`. The label is one line: "Invalid pattern: unclosed
  group", or "Pattern too large". `render_epoch` hashes a counter that `replace_matches`,
  `translate_matches`, `invalidate_for_reflow` and `close` advance, instead of the match count.
- **Tests:** a rejected pattern is still reported after a second frame and clears when the query
  changes; two result sets of equal size on different rows give different epochs.
- **Prohibitions:** no layout change to the bar beyond the label text.
- **Stop:** the label needs more than one line.

**Done.** "No matches" now appears only after a search that ran, so a rejected or untried pattern leaves
the counter blank. The error stays until another search has run rather than clearing at the edit,
which would make it blink on every key of an unfinished pattern. An equal result does not advance the counter behind `render_epoch`, so a refresh that finds nothing new does
not redraw.

#### 81.4 — Read the corpus in place

- **Scope:** new `freminal-buffer/src/buffer/search_corpus.rs` and its `mod` line;
  `freminal-buffer/src/buffer/selection_unit.rs` (visibility of its entry walk only);
  `freminal-terminal-emulator/src/terminal_handler/mod.rs` (`search_corpus`).
- **Deliverable:** `Buffer::search_text_corpus(&self)` returns the same characters and widths as
  today, row for row, in one walk. It reads live, compacted and compressed rows without
  decompressing them in the buffer, keeps one decoded block at a time, and builds no cells, tags or
  URLs. It reuses the entry rule in `selection_unit.rs` (`row_entry`, `try_for_each_entry`) rather
  than copying it. `search_corpus` calls it.
- **Tests:** equality with the full flatten in all three storage forms, over wide cells, clusters,
  text-sizing blocks (including one torn at the scrollback seam), blank rows, soft wraps and the
  alternate screen; compressed rows stay compressed afterwards. Every test in
  `tests/search_corpus_seam.rs` passes unchanged.
- **Prohibitions:** no change to flatten, compression or `ensure_decompressed`.
- **Stop:** any difference from the current corpus.

**Done.** The output equals the full flattens' in every test, including
50,000 random cases over all storage forms, and a wrong width or a missing separator fails them.
`RowReader` decodes the next block before it drops the last, so
two decoded blocks exist for a moment. That is accepted: avoiding it means changing the compression
code, a far larger blast radius than a bounded transient. The bound is 512 rows whatever the
scrollback limit. Their text takes 16 bytes per stored cell, so about 1 MB at 124 columns, plus one
format run per colour change; a wider grid scales it in proportion.

- **Gate:** `bench_search_corpus`; also `bench_scrollback_flatten`, `bench_build_snapshot` and
  `flood_pipeline`, which must not move.

**Gate passed (2026-12-27).** Before is `7f8d8859`, after is `30683999`. The two binaries ran
alternately with the order flipped each round: six rounds of the corpus IDs, four of the others. All 40
runs started at 90 to 99% idle, averaged under 1% CPU pressure, and none was discarded. Medians of the
per-run medians; the spread is (slowest - fastest) / median over the rounds.

| ID                    | Before   | After    | Change | Spread before | Spread after |
| --------------------- | -------- | -------- | ------ | ------------- | ------------ |
| `live/10000`          | 3.37 ms  | 2.15 ms  | -36%   | 15.7%         | 16.2%        |
| `compacted/10000`     | 14.6 ms  | 0.637 ms | -96%   | 16.7%         | 38.6%        |
| `compressed/10000`    | 15.9 ms  | 2.09 ms  | -87%   | 13.9%         | 6.3%         |
| `live/100000`         | 49.7 ms  | 31.0 ms  | -38%   | 7.7%          | 4.5%         |
| `compacted/100000`    | 180 ms   | 28.3 ms  | -84%   | 3.1%          | 13.8%        |
| `compressed/100000`   | 208 ms   | 34.7 ms  | -83%   | 5.2%          | 13.8%        |

- **What must not move did not.** `flood_pipeline` changed by +0.5% and 0.0%, `bench_scrollback_flatten`
  by +0.5% (rounds +6.6, +0.4, -2.0, +2.6%), and the `bench_build_snapshot` IDs by -1.5 to +2.8%. The
  +2.8% is `partial_dirty`, slower in all four rounds, so it was checked with callgrind:
  `build_snapshot` executes 361.65 million instructions before and 361.66 million after (counted over
  the bench's setup as well as the timed call). It is not extra work.
- **The prediction: the time dropped, and the relative spread did not shrink with it.** It fell for two
  IDs, rose for three and held for one. In the terms recorded beforehand, allocation in the old code is
  not shown to be the cause, and the baseline table's warning stands. Two limits on that verdict. The
  test was weaker than claimed, because the new reader still allocates its whole output, 17 bytes per
  character. And the spread is not plain random noise either: the 100,000-row after runs of `compacted`
  fall into two groups, near 25 ms and near 28.5 ms, with `compressed` split the same way in the same
  rounds. This is unexplained, so do not read those two medians as the centre of a clean distribution.
  Both IDs of a round ran in one process, so the shared split does not tell a per-process cause from
  one in the machine's state. Recorded and deliberately not pursued.
- **Ten times the rows cost more than ten times as much** (`compacted`: 0.64 ms to 28.3 ms, 44 times).
  The output is then about 150 MB. Growing and first touching it is the likely cost, not measured.

#### 81.5 — A bounded search engine over text extracted once

- **Scope:** new `gui/search_engine.rs` and its `mod` line; `search.rs`; `view_state.rs`;
  `terminal/widget.rs`; `benches/search_bench.rs`; call sites in `panes/reflow_anchors.rs` tests.
- **Deliverable:** `SearchText` holds the rows' text and row starts, plus column data only for rows
  that are not plain one-column ASCII. `SearchQuery { text, syntax: QuerySyntax, case: CaseMatching }`
  replaces the two `bool` parameters. `CompiledQuery` is reused until the query changes. A literal
  query is an escaped pattern, so both modes share one matcher (`Q81.5`). The scan visits rows from
  newest to oldest, checks a `ScanControl` between rows, stops at the match cap, and returns matches
  in document order with a `MatchTotal` of `Exact` or `Capped`. Matching still runs on the GUI thread
  here. The caps of `Q81.3` are named constants whose comments give the reason for each value.
- **Tests:** each cap one below, at and one above its limit; the cap keeps the newest matches; the
  counter shows `1/100000+`; pasting an over-long query truncates it. Existing `run_search` tests
  keep their expected results. A property test compares columns with the current per-byte maps.
- **Prohibitions:** no thread; no change to which match is focused first.
- **Stop:** an existing expected result would change, other than under `Q81.5`.
- **Gate:** every `search` ID.

**Done.** No existing expected result changed. Eleven deliberate faults
(among them keeping the oldest matches, a wrong total on either side of the cap, a query limit in bytes,
an ignored cancel and a 1 MiB pattern limit) each fail at least one test. For whoever reads the figures:

- **The IDs are not like for like with the baseline.** Building the text left the query IDs for the new
  `extract` IDs, so a first search costs `extract` plus the query. `regex_every_char` stops at the cap,
  and `highlights` walks 100,000 matches where the baseline walked every match there was.
- **Memory.** A plain ASCII row costs one byte per cell plus 16 per row. Any other row also keeps 16
  bytes per cell, so a scrollback made only of such rows takes about what the raw corpus did (17 bytes
  per cell). That is the worst case, not a regression over it.

**Gate passed (2026-12-27).** Both binaries were built from the merged tree `607e1b23` in one dev shell;
"before" has only the Rust changes of `32c7c6c7` taken out. Six alternating rounds, 24 runs, none
discarded. A **first search** is `extract` (4.34 ms and 43.2 ms) plus the query: what a newly arrived
corpus costs. A **repeat search** is the query alone: what a changed query costs on a corpus already
extracted. Before, both cost the same.

| ID                        | Before  | First search | Change | Repeat search | Change |
| ------------------------- | ------- | ------------ | ------ | ------------- | ------ |
| `literal_hit/10000`       | 7.65 ms | 5.22 ms      | -32%   | 0.872 ms      | -89%   |
| `literal_miss/10000`      | 8.14 ms | 4.59 ms      | -44%   | 0.250 ms      | -97%   |
| `regex_every_char/10000`  | 30.6 ms | 7.21 ms      | -76%   | 2.89 ms       | -91%   |
| `regex_heavy/10000`       | 83.8 ms | 82.9 ms      | -1%    | 78.6 ms       | -6%    |
| `literal_hit/100000`      | 75.4 ms | 51.5 ms      | -32%   | 8.34 ms       | -89%   |
| `literal_miss/100000`     | 79.2 ms | 45.5 ms      | -43%   | 2.28 ms       | -97%   |
| `regex_every_char/100000` | 299 ms  | 46.0 ms      | -85%   | 2.82 ms       | -99%   |
| `regex_heavy/100000`      | 648 ms  | 620 ms       | -4%    | 577 ms        | -11%   |

- **An ordinary first search is a third to under a half cheaper.** The large figures belong to a repeat
  search only and must not be quoted as the speed-up. `regex_every_char` also gains from stopping at the
  cap, so it finds less than before.
- **`regex_heavy` is still a stall.** The regex engine is the whole cost, and no change here could reduce
  it: 0.58 to 0.62 s on the GUI thread at 100,000 rows until 81.6.
- **`highlights`** went from 0.343 ms to 0.042 ms and from 4.66 ms to 0.042 ms. That is the cap giving it
  fewer matches to walk, not faster code; 81.7 changes the code.

#### 81.6 — Move matching to a worker

- **Scope:** new `gui/search_worker.rs` and its `mod` line; `view_state.rs`; `search.rs`;
  `terminal/widget.rs`; `app_impl.rs` (passing the window's repaint handle).
- **Deliverable:** one `freminal-search` thread per pane with search open, started by the first search
  and ended by close or pane drop. It owns the `SearchText`, so the 16-byte corpus is dropped once
  extracted. Jobs carry an increasing id. The worker takes only the newest job and abandons a scan at
  the next row when a newer one exists or the search closes. A finished job wakes the window through
  its repaint handle, as `shell_history::repaint_wake` does. The GUI accepts only the newest id, and
  only if the result's reflow generation is not older than the pane's. `SearchStatus` gains
  `Searching`. Old matches stay until the new ones arrive, and the red "no matches" tint waits for a
  finished search. If the thread cannot start, the bar reports that search is unavailable.
- **Tests:** a superseded result is ignored; closing ends the thread; a result older than the pane's
  reflow generation is dropped; a burst of queries finishes only the last (counted, not timed); a
  pending search does not show "No matches"; the GUI thread extracts no text. (81.5 extracts there as
  soon as a corpus arrives, even with an empty query, which did no work before. It must not outlive
  this subtask.)
- **Corrections made before implementing (2026-12-27).** They keep the intent and change the mechanism:
  - **Only a query change, a renumbering, or closing abandons a scan; a newer corpus does not.** While
    output streams, a corpus arrives up to four times a second. If each one abandoned the scan before
    it, a scan longer than 250 ms (`regex_heavy` at 100,000 rows takes 577 ms) would never finish. A
    corpus that arrives during a scan waits, replacing any other that waits, and is searched next. A
    result is accepted by its query, not by being the newest job; row numbers are stable, so a result
    from a slightly older corpus is right for the rows it holds.
  - **A new query never discards a corpus that has not been extracted yet.**
  - **Superseded in part by 81.6b:** a splice no longer abandons a scan, and a result older than the pane's
    reflow generation is translated and not dropped. See `R81.13` for the rule now.
- **The deliverable is what the frames do, not that a worker exists.** What is tested: frames drawn while
  the worker is held in the middle of a scan return. That covers typing another query, a corpus arriving,
  closing, reopening and dropping the pane. It does not show that no frame can ever wait for anything to do
  with search.
- **Prohibitions:** no lock shared with the PTY thread; no blocking receive or join on the GUI
  thread; no wall-clock assertion.
- **Stop:** the wake cannot reach a window without a new `freminal-windowing` API.

**Done.** Three atomically swapped slots (newest query, newest unextracted corpus, newest unread
answer) and a one-slot doorbell rung only with `try_send`; no lock, and the thread is never joined.
Frames return while the worker is held mid-scan through typing, a new corpus, closing, reopening and
dropping the pane. A blocking send and a join on close each fail tests, as do seven other deliberate
faults. No extraction, compilation or scan happens on the GUI thread. Not released by itself: `81.C9`.

#### 81.6b — Searches survive output that renumbers rows (`81.C9`, `R81.15`)

> **81.6 must not ship without 81.6b.** Without it, output that keeps renumbering rows can stop a search
> from ever finishing. Neither can be cut alone.

- **Scope:** `gui/search_worker.rs`; `view_state.rs`; `search.rs`; `panes/reflow_anchors.rs`. Tests
  also in the files of `R81.14`.
- **Deliverable:** while a corpus request or a search is outstanding, the pane keeps the splices it has
  followed since that request, and late corpora and results are brought up to date through them. Work
  that grows with matches times splices is done on the worker. The GUI thread translates only what it
  followed after the worker finished, within the existing `SEARCH_TRANSLATION_BUDGET`. A re-wrap still
  drops the search, as today.
- **What the code showed.** Consecutive scrolls above a pinned line merge into one stage
  (`SpliceStage::merged_with`), however many lines they moved, so an ordinary stream costs one stage.
  Only a program that alternates scrolling and unscrolling adds stages.
- **Design.** The pane keeps the `ReflowEntry`s it follows while a request or search is outstanding, and
  folds them together where no outstanding corpus can start between them. It hands the chain to the
  worker with the order. A splice no longer drops the worker's text or stops a scan. The worker
  translates a finished search through the chain and stamps the answer with the generation it reached;
  the pane translates only from there. An answer newer than the pane's generation waits until the pane
  has followed that far, so matches are never translated twice (`81.C10`).
- **The gap in the log (`R81.18`).** The log holds eight entries, and past that it folds the oldest
  splices together. When the PTY thread publishes more than eight times between two frames, the fold can
  swallow the generation a corpus was cut at. That corpus can then not be brought up to date, and under
  a flood this can repeat. The remedy is for `search_corpus` to mark its generation, and for the log not
  to fold across the newest mark. **The log does not grow:** it still holds
  at most eight entries of 256 stages, and still drops every entry the pane has acknowledged, marked or
  not. That is what makes this safe on a hot path. **Reproduced** by a
  test that fails without the fix: one batch of output between the pane's last update and the cut, then
  more than eight snapshots before the next frame. Without that first batch nothing is lost. The test
  forces this order. It shows that the loss is possible, not how often it happens.
- **The bar (`81.C13`, `R81.19`).** For 0.2 s after an edit the bar keeps what it showed, then says
  "Searching…". The clock starts at the first unanswered edit and later keys do not restart it. Holding
  only continues what was on the bar: once it has moved on, no old count, "No matches" or tint returns,
  so 81.3's rule stands. A test holds the worker forever and sees the old state released.
  **Known and accepted:** pressing Enter during the hold moves the focused match at once, but the counter
  keeps the old position until the hold ends, at most 0.2 s later.
- **The bound** is a named constant, recorded here in splices, in the scrolled rows it covers, and in
  approximate bytes per pane.
- **Past the bound** the search is dropped and run again. Show that this cannot starve it, or record
  what remains as a numbered cleanup entry with a home.
- **Tests:** the real scenario through a real emulator: output scrolling above a pinned last line, a
  search pending across many of those lines, and a result that arrives, is accepted, and names the rows
  that hold its text. The same with a splice followed on every frame. The bound one below, at and one
  above. A match on a removed row is dropped. A re-wrap in between drops the result.
- **Prohibitions:** those of 81.6; no change to `freminal-terminal-emulator` or `freminal-buffer`.
- **Stop:** the GUI thread would have to do unbounded work, or the reflow log would have to keep entries
  the pane has acknowledged.

**Done.** The bound is `SEARCH_CHAIN_STAGE_LIMIT`, 2,048 stages of 88 bytes: about 180 KiB per searching
pane, under 400 KiB with each stage in a link of its own. A run of scrolls merges into one stage, however
many rows it moves, once no request is in flight; while one is, each followed entry is kept apart. The
review found that matches already shown were not merged before their budget check, so a flood dropped
more than about 31,000 of them on every frame. Fixed here, with a test that failed first (0 of 100,000
matches kept). `81.C9`, `81.C10` and `81.C13` are fixed; `81.C14` is what remains.

**Figures** (2026-12-27, six rounds, order swapped each round; medians; before is `2df03ad3`, after is
`056389d5`, which also contains Task 261's GUI changes). One run was discarded as disturbed and repeated.

| Benchmark                              | Before   | After    | Change  | Expected       |
| -------------------------------------- | -------- | -------- | ------- | -------------- |
| `refresh/literal_hit/10k`              | 5.165 ms | 1.3 µs   | -99.98% | large drop     |
| `refresh/literal_hit/100k`             | 51.35 ms | 3.4 µs   | -99.99% | large drop     |
| `refresh/regex_heavy/10k`              | 60.25 ms | 1.9 µs   | -99.99% | large drop     |
| `refresh/regex_heavy/100k`             | 591.4 ms | 5.2 µs   | -99.99% | large drop     |
| `flood_pipeline/seq_pinned_batch1`     | 125.1 µs | 124.4 µs | -0.5%   | little or none |
| `splice_closed`                        | 49.7 ns  | 48.5 ns  | -2.4%   | little or none |
| `flood_pipeline/seq_batch1` (control)  | 80.42 µs | 81.01 µs | +0.7%   | none           |

- **The control leaned.** Five of six rounds were slower by 0.5 to 0.9% and one was faster by 1.7%. Task
  261 is excluded by reading: the benchmark runs only the emulator and the buffer, and in the crates they
  use 261 added new functions and types that neither calls. The cause is unknown and below what this run
  resolves. Differences of about 1% are therefore not resolved by this run, and the two "little
  or none" rows say only that nothing larger was seen. `splice_closed` had one round at +11.9%.
- **New code only, against 1 ms:** idle 34.5 ns; one scroll with 1,000 matches 6.7 µs and with 100,000
  0.644 ms; three stages that do not merge 8.3 µs at 1,000, and 0.57 µs at 100,000, where the matches are
  dropped; taking in an answer 5.9 µs and 0.585 ms. `refresh` leaves out the taking in.
- **What `splice` times:** carrying every shown match through the scroll. In that benchmark all of them are
  in scrollback, where rows keep their numbers, so each is checked and none changes row. That is the usual
  case, since only rows below the scrolled region are renumbered. `splice_and_accept` (81.7) has matches
  that do change row.

#### 81.7 — Highlights cost what is visible

- **Scope:** `search.rs`; `benches/search_bench.rs`; for `81.C16` only, `view_state.rs`,
  `search_worker.rs` and the production part of `reflow_anchors.rs` (`R81.25`).
- **`81.C16`, in this order:** time the frame that both moves 100,000 matches and takes in an answer. Only
  if it passes 1 ms, try to bring it under.
- **If moving the old matches is skipped,** the answer that replaces them must already be in hand, for the
  current query, and certain to be used in the same frame. An expected answer is not enough: it can be
  dropped (`81.C14`, or the work limit), and the highlights would then stay on the wrong rows. A test must
  show that a dropped or late answer leaves the highlights moved.
- **Deliverable:** `matches_to_highlights` finds the visible matches by binary search, relying on the
  document order that 81.5 guarantees and debug-asserts.
- **Tests:** the existing highlight tests unchanged, plus equality with a full walk over random spans.
  The full walk stays as a test-only function: it is the oracle for the fast path.
- **Prohibitions:** no change to the returned highlights.
- **Stop:** translation after a splice can leave matches out of order.
- **Gate:** `highlights/10000`.

The search for visible matches needs them in row order. A splice cannot break it:
rows above it stay, removed rows are dropped, and all rows below move by the same amount; a random test
covers 5,000 chains, merged and unmerged, on both screens. The debug assertion checks only the matches
visited and their neighbours. 20,000 random cases agree with the full walk.

**Figures** (2026-12-27, six rounds, order swapped each round, 42 runs, none discarded; medians; before is
`056389d5`, after is `61383fc6`):

| Benchmark                                | Before   | After    | Change | Expected          |
| ---------------------------------------- | -------- | -------- | ------ | ----------------- |
| `search_frame/accept/100000` (control)   | 0.581 ms | 0.582 ms | +0.1%  | none              |
| `search_frame/splice/100000` (control)   | 0.643 ms | 0.642 ms | -0.1%  | none              |
| `search/highlights/10000`                | 39.33 µs | 4.68 µs  | -88.1% | large drop        |
| `search_100k/highlights/100000`          | 39.29 µs | 4.69 µs  | -88.1% | large drop        |
| `search_frame/splice_and_accept/1000`    | new      | 12.6 µs  | -      | well under 1 ms   |
| `search_frame/splice_and_accept/100000`  | new      | 1.223 ms | -      | about 1.2 ms      |

- **The highlight IDs count rows of scrollback, not matches.** Both hold 100,000 matches, the cap, so they
  are one measurement made twice. It was also predicted that the cost would be nearly the same at both
  sizes; these IDs cannot test that. That it hardly depends on the number of matches follows from the
  binary search and is not measured.
- **`81.C16` is confirmed: 1.223 ms** (1.217 to 1.236), 22% over the 1 ms bar, which stays. It equals the
  sum of its two halves. It was first called close to a worst case, because looking for the focused match was
  said to walk the whole answer. **That was wrong:** see the figures after the fix.

**Figures after the fix** (2026-12-27, six rounds, order swapped each round, 36 runs, none discarded;
medians; before is `61383fc6`, after is `291de42b`):

| Benchmark                               | Before   | After    | Change | Expected                 |
| --------------------------------------- | -------- | -------- | ------ | ------------------------ |
| `search_100k/highlights` (control)      | 4.685 µs | 4.683 µs | -0.0%  | none                     |
| `search_frame/splice_closed` (control)  | 48.6 ns  | 48.1 ns  | -1.0%  | none                     |
| `search_frame/splice/1000`              | 6.67 µs  | 0.27 µs  | -96.0% | almost all gone          |
| `search_frame/splice/100000`            | 641 µs   | 0.43 µs  | -99.9% | almost all gone          |
| `search_frame/splice_unmerged/1000`     | 8.23 µs  | 0.37 µs  | -95.5% | not predicted            |
| `search_frame/splice_unmerged/100000`   | 0.53 µs  | 0.52 µs  | -1.5%  | none                     |
| `search_frame/accept/1000`              | 5.92 µs  | 0.12 µs  | -97.9% | lower                    |
| `search_frame/accept/100000`            | 582 µs   | 0.24 µs  | -100%  | lower                    |
| `search_frame/splice_and_accept/1000`   | 12.6 µs  | 1.43 µs  | -88.7% | not predicted            |
| `search_frame/splice_and_accept/100000` | 1.218 ms | 1.83 µs  | -99.8% | 0.6 ms, then below that  |

- **`splice_closed` leaned:** no round was slower, and five were faster by 0.4 to 3.4%. It is half a
  nanosecond, on a path the fix does not touch; the cause is not known.
- **`accept` and `splice_and_accept` leave out two walks of the list.** The old matches were made by
  shifting the answer's one column. The fixture has 100 matches side by side on a row, so the first old
  match equals the second new one: the focused match is found at once, and comparing the lists stops at the
  first element. A focused match late in the list or gone, and an answer that is the same as what is shown,
  each walk all of it. What the figures do show is that translating costs next to nothing.
- **`81.C16` therefore stayed open** until the frame was timed with both walks in it, below.
- **`splice` is the usual case only:** every match is above the scroll, so nothing is carried. A scroll
  that affects every match still carries them all; see `splice_all` below.

**Corrected before the next run:** in `accept` and `splice_and_accept` the shown matches are now the answer
but for the last, which is focused and is not in the answer, so both walks run in full; each benchmark
checks that they do. `splice_all` is new: every match is pinned below the scroll, so all are carried. A
scroll renumbers rows of the window only, so 124 by 50 cells allow at most 5,952 such matches. The 100,000
ID needs a window 1,002 rows tall, which no display has; it bounds the cost and is not a case to expect.

**Found later: `splice`, `splice_unmerged` and `splice_all` also timed a debug print**, in both trees and in
both tables here. It is 372 instructions beside 2,053 and 2,860 for `splice`, 3,667 and 4,191 for
`splice_unmerged`, and 196,188 and more for `splice_all`. So the "after" figures of the first two are too high
by 8 to 15% (by instruction count), and nothing to speak of for the third. The gains are not overstated. The
print is out of the timing now; the figures were not measured again.

**Final figures** (2026-12-27, 13:10 to 13:20, six rounds, order swapped each round, 42 runs, none
discarded by the script; medians; before is `61383fc6` with the corrected benchmark, after is `d326cfb9`):

| Benchmark                                  | Before   | After    | Change | Expected            |
| ------------------------------------------ | -------- | -------- | ------ | ------------------- |
| `search_100k/highlights` (control)         | 4.704 µs | 4.798 µs | +2.0%  | none                |
| `search_frame/splice_closed` (control)     | 48.8 ns  | 48.8 ns  | -0.0%  | none                |
| `splice/1000`                              | 6.65 µs  | 0.27 µs  | -96.0% | as before           |
| `splice/100000`                            | 642 µs   | 0.44 µs  | -99.9% | about 0.4 µs        |
| `splice_all/1000` (124 by 50)              | 6.66 µs  | 5.07 µs  | -23.9% | little better       |
| `splice_all/100000` (1,002 rows tall)      | 651 µs   | 483 µs   | -25.8% | little better       |
| `accept/1000`                              | 6.49 µs  | 0.70 µs  | -89.2% | much lower          |
| `accept/100000`                            | 644 µs   | 59.7 µs  | -90.7% | much lower          |
| `splice_and_accept/1000`                   | 13.2 µs  | 1.96 µs  | -85.2% | -                   |
| `splice_and_accept/100000`                 | 1.286 ms | 0.061 ms | -95.2% | 0.1 to 0.3 (guess)  |

- **The control that moved is explained by the build, not by the fix.** The previous build of the "after"
  side, whose product code is identical (only the benchmark file changed since), was timed in the same
  rounds and gave 4.696 µs, level with "before". Why the newer build is 2% slower on this path is not
  known; where the code lands in the binary is a guess. Differences of about 2% are below what comparing
  two builds can resolve.
- **A run before this one was thrown away whole.** A search in another lane overlapped its first three
  rounds and the script's check on CPU pressure did not notice. The figures it gave were nearly the same.
- **Some background activity appears from round 3 on** (idle 93 to 96% before several runs, and a little
  memory pressure). No figure stands out in those rounds.

#### 81.7b — The work limit counts what is carried (`R81.28`)

- **Scope:** `reflow_anchors.rs`, `view_state.rs`, `benches/search_bench.rs`.
- **Deliverable:** `SEARCH_TRANSLATION_BUDGET` is spent by the matches on and after the first affected row,
  times the merged stages, for the shown matches and for an arriving answer. The value stays 250,000.
- **Tests:** results above alternating scrolls and unscrolls stay at the match cap, through the emulator;
  the limit still drops them when the matches that must be carried exceed it, for both users of the limit;
  both sides of the boundary.
- **Prohibitions:** no change to `SEARCH_CHAIN_STAGE_LIMIT` or to the search thread.

**Built.** 100,000 matches and five stages that do not merge: 0 were left before, all are now. The scope
gained the tests of `search_worker.rs` (granted for 81.7 by `R81.25`): one of them made its matches drop by
counting rows that are not renumbered, and now does it with rows that are. `splice_unmerged/100000` used to
time the drop and now times keeping the matches, so its figures cannot be compared across this commit, and
no benchmark times the drop any more.

#### 81.8 — Refresh after in-place edits, at a bounded share of the PTY thread (`Q81.4`)

- **Scope** (widened by `R81.30`): `freminal-terminal-emulator/src/interface.rs`, `src/snapshot.rs`, `src/io/mod.rs`,
  `src/terminal_handler/mod.rs`; `pty.rs`; `view_state.rs`; `freminal-buffer/src/buffer/flatten.rs`
  (comments only, `R81.9`).
- **Deliverable, first part (`81.C8`):** decide what the two full flattens are now that no production
  code calls them, and say so in their doc comments and here: API that something will call again (name
  it), a reference implementation kept only to validate the fast path, or dead and removable. List
  the callers of each wrapper as well, since they may not all have the same answer.
- **Deliverable, second part:** an `OutputGeneration` counter advanced once per processed output batch and by the
  GUI's clear and reset. The snapshot and the corpus both carry it, and a corpus is stale when it
  differs. The reply also carries how long it took to cut, and the next request waits for the larger
  of 0.25 s and ten times that, which holds search under about a tenth of the PTY thread.
- **Deliverable, third part (`81.C11`, `81.C12`):** no request while a corpus waits to be searched; and the
  bound on what a hidden pane keeps, one unread corpus, stated in the code and here with its size.
- **Tests:** a hidden pane can never hold two unread corpora; overwriting a match in place makes the corpus stale and removes the match; an idle
  terminal asks for nothing; the wait is checked as a pure function of the reported cost.
- **Prohibitions:** no per-row or per-cell work on the output path.
- **Stop:** the counter shows in `flood_pipeline` or `bench_build_snapshot`.

**First part done (`81.C8`).** The two full flattens are reference implementations, kept to check the fast
paths. Nothing in production calls any of the four methods:

| Method (`Buffer`)                          | Called by                                                       |
| ------------------------------------------ | --------------------------------------------------------------- |
| `visible_as_tchars_and_tags_full_merge`    | tests, among them the incremental flatten's oracle              |
| `visible_as_tchars_tags_widths_full_merge` | the one above; tests; the `multicell_ops` fuzz oracle           |
| `scrollback_as_tchars_and_tags`            | `data_and_format_data_for_gui`; tests, benches, one fuzz target |
| `scrollback_as_tchars_tags_widths`         | the one above; tests; `multicell_ops`                           |

`data_and_format_data_for_gui` said that the GUI should call it; only tests and benchmarks do. A search
request no longer arms the idle tick, because cutting a corpus restores no row; a test runs the real idle
pass after one and finds nothing to do.

**Second and third parts done.** Decided while building:

- A corpus is stale when it is _older_ than the snapshot, not when it differs: one cut after the snapshot
  being drawn holds everything that snapshot does.
- The wait is the larger of 0.25 s and ten times the last cut. After a re-wrap the 0.25 s is waived and the
  ten times is not, or a window being dragged would escape the limit.
- No request goes out while a posted corpus waits. The search thread says when it takes one, and wakes the
  window if a request is held for it. If the thread dies instead, its last wake reports search unavailable.
  A corpus posted before a renumbering does not count as waiting.
- Cutting a corpus also closes the current entry of the reflow log. Without that a later renumbering could
  join a generation the corpus already claims.
- **The bound for `81.C11`:** one unread reply per hidden pane, about 21 MB and 211 MB, for as long as it is
  hidden. Until the search thread finishes there can be two corpora, or three after a renumbering (about
  63 MB and 633 MB), plus the extracted text and the matches. `search_reply.rs` lists every holder.
- **The blind enumeration** found 12 ways text changes without a new output batch. All reach the counter;
  one was handled wrongly (`81.C19`). It also found `81.C17` and `81.C18`.
- **Deliberate breakages:** 23 of 24 were caught. The one that was not removed the recording step on an
  expired consent. A refusal writes no text and renumbers no rows, so the step was dead code and is gone.

**The stop condition is not met.** Callgrind, before `1cf3ae64`, two runs of each of four benchmarks
(`seq_batch64`, `seq_batch1`, `build_snapshot_80x24_dirty` and `_clean`), instructions per call:

| Function                       | Before             | After              |
| ------------------------------ | ------------------ | ------------------ |
| `record_scroll_reflow_remap`   | 30.3 to 30.4       | 35.3 to 35.5       |
| `process_outputs`              | same as after      | same as before     |
| `build_snapshot`               | 254,714 to 255,038 | 254,837 to 255,071 |

- That is 5 instructions for each batch. `build_snapshot` differs by under 0.07% in every pairing of one
  benchmark's runs, and two runs of one build differ by up to 0.02%.
- Only counts per function can be used. The whole process counts about 6.6 billion whichever benchmark is
  named, because all the fixtures are built, and it moves by up to 1% between two runs.
- Nothing was timed, so this is a count of work and not a time.

#### 81.9 — Fuzz the corpus reader

- **Scope:** `fuzz/src/multicell_ops/`, `fuzz/seeds/multicell_ops/`.
- **Deliverable:** one appended extended operation that cuts the in-place corpus, checks that no
  compressed row was decompressed, then compares it with the full flatten. Seeds cover compacted,
  compressed and torn-block states. A hand-made violation proves the oracle fires.
- **Prohibitions:** existing operation numbers do not move; the oracle is not weakened for a finding.
- **Stop:** a finding outside the new reader (record it as a cleanup entry).

**Done.** No finding. Each cut is checked twice: on the run's buffer, and on a replay that nothing has read,
because on the run's buffer earlier oracles have already read the rows and would hide a reader that restores
them. Four faults were put into the reader or its call one at a time, and each was reported.

- **Why `multicell_ops`.** The reader is `Buffer::search_text_corpus`. This target drives a buffer directly and
  already makes compacted, compressed and torn-block rows, with no policy or capability gate in between.
- **The run reaches it.** Five minutes made 143,068 executions. Of the 6,032 inputs it saved, 673 cut a corpus,
  750 times: 143 cuts over compacted rows, 165 over compressed ones, 469 with scrollback, 121 on the alternate
  screen, and at least 64 with a block whose top row was gone. This counts saved inputs, not executions.
- **How to add an operation** is set out beside `EXTENDED_PREFIX` in `ops.rs`: append an extended one and raise
  `EXTENDED_FAMILIES`. **The main space has no safe free slot.** The byte just below its reserved top values is
  the extended prefix, so `OP_FAMILIES = 42` would take that byte and break every extended input.
- **The cost (`R81.38`).** Selector bytes of 10 and above wrap by 11 now, so inputs in the saved corpus that use
  them mostly run another operation. They still decode and run, and nightly fuzzing builds the lost targeting up
  again. Committed inputs are safe: a test fails if one uses an out-of-range selector.

#### 81.10 — Record results

- **Scope:** this section; `Documents/DESIGN_DECISIONS.md`; `Documents/FUTURE_PLANS.md`; the
  `changelog.d/` fragments still missing. (The `freminal-bench-table` rows land with 81.1, `R81.7`.)
- **Deliverable:** before and after figures for every 81.1 ID, the thread and cap decisions, the new
  bench IDs, B.74 marked done and B.66 corrected.
- **Prohibitions:** no number that was not measured on a quiet machine.
- **Stop:** a gate is unresolved.

**Done.** The figures stand in each subtask above. No gate is unresolved: 81.8's was settled by instruction
count. `DESIGN_DECISIONS.md` has "Scrollback Search Runs Off the GUI Thread"; B.74 is marked done and B.66
rewritten with its history; the bench-table skill gained the `search_frame` IDs, which it lacked.

### Task 81 fuzz decision

**Yes for the corpus reader, no for the regex engine.**

- 81.4 adds a second reader over data that terminal output shapes, and its oracle is exact: it must
  equal the full flatten. `multicell_ops` already drives edits, reflow, compaction and compression on
  a `Buffer`, so it is extended. No new target and no change to the nightly minutes are proposed.
- The query comes from the person at the keyboard, not from the stream, and the `regex` crate is
  fuzzed upstream. The fuzz crate does not link `freminal`, and linking the GUI stack to reach a
  small pure module is a poor trade. Property tests in 81.5 cover the column arithmetic, and work is
  bounded by a match counter and a between-rows cancel check rather than by time.

### Task 81 working note: breaking code on purpose

Stage or commit the work before breaking it to test the tests, and run one fault at a time. In 81.5 two
fault runs shared a backup and overwrote `search_engine.rs`, which git did not hold yet. It was recovered
from generated documentation. With the work staged, undoing a fault is `git restore`.

### Task 81 cleanup entries

- **`81.C1` — a search reply can stop a pane** (`pty.rs:2843`, channel at `pty.rs:2364`). The PTY
  thread does a blocking send on a one-slot channel that the GUI drains only while search is open and
  the pane is drawn. Opening, closing, reopening and closing search before the first reply lands
  leaves two requests outstanding: the first reply fills the slot and the second blocks. The pane then
  handles no output or input until search is reopened there. Reproduced
  through the real consumer thread in 81.2. A reply left in the slot also kept the whole corpus in
  memory. **Fixed in 81.2.**
- **`81.C2` — the pattern error lasts one frame** (`widget.rs:4243`, `:6198`). The message is a local
  set only on the frame that searches, and the search marks itself fresh, so the next frame shows "No
  matches". A scratch test confirmed the state change. The text is also the crate's multi-line
  message. **Fixed in 81.3.**
- **`81.C3` — highlights can stay on old rows** (`view_state.rs`, `render_epoch`). The fingerprint
  uses the match count, assuming the snapshot covers corpus changes. The corpus arrives on a later
  frame, so a result of equal size on different rows does not trigger a rebuild. A scratch test
  confirmed equal fingerprints. **Fixed in 81.3**; 81.6 depends on it.
- **`81.C4` — decompression is rows times blocks** (`compression.rs:356-398`). `ensure_decompressed`
  scans every row once per block, about 39 million steps at 100,000 rows. Search stops using it in
  81.4, but a full reflow still does. Fix: visit each row once, using its block reference. **Home:
  `FUTURE_PLANS.md` B.85.**
- **`81.C5` — "match case off" differs between modes** (`search.rs:255-279`). Literal search folds
  ASCII only and regex search folds Unicode: `é` finds `É` only with Regex ticked. The comment there
  says the regex side is ASCII-only, which is wrong. **Home: 81.5** (`R81.6`).
- **`81.C6` — paste-guard patterns rely on the crate's default limits, and Settings compiles each one
  every frame it is shown** (`paste_guard.rs:191`, `settings.rs:2979`). These are the user's own
  configuration, so this is waste rather than a hole. **Home: `FUTURE_PLANS.md`
  B.86.** Task 79 owns the Theme tab of `settings.rs`, not this one.
- **`81.C7` — nothing tested the widget's own handling of a late reply.** `take_reply` was tested by
  itself, but moving its call back inside the open-search branch of `widget.rs` would have passed
  every test and left the corpus in memory again. `ShowHarness` now keeps its reply sender (`R81.8`),
  and a whole-frame test covers it. **Fixed.** Still uncovered: a pane that is hidden when the reply
  arrives keeps that one corpus until it is next drawn, because only a drawn frame reads the channel.
  81.6 decides where the text lives and settles that.
- **`81.C8` — text and code left behind by 81.4.** Search no longer goes through the full flattens, but
  comments in `flatten.rs` (about lines 1311 and 2066) still name it as their caller, and the idle tick
  in `pty.rs` (`ScrollbackTouch`) still counts a search request as a scrollback read that leaves caches
  to release. The first misleads a reader; the second costs one needless idle scan per request. The
  full flattens also have no production caller left: they stay, as the oracle the tests and fuzz
  targets compare against, unless 81.8 finds otherwise. They cannot be gated behind `cfg(test)`, since
  benchmarks and fuzz targets are separate builds. **Fixed in 81.8**, which states their status.

- **`81.C9` — results can be dropped for as long as output keeps renumbering rows.** Since 81.6 a result
  lands at least one frame after its search was submitted. The affected case is output scrolling above a
  pinned last line, with a scroll region that starts at the first row and stops short of the last: a
  package manager's pinned progress bar, or a status line kept that way. Each scrolled line there
  inserts a row, renumbers those below it and, once followed, makes any result still in flight too old.
  Ordinary scrolling, a progress bar redrawn in place, and full-screen programs such as `top` do not
  renumber rows. Before 81.6 the search ran in the frame that accepted its corpus, so only the corpus
  could be overtaken (B.66). Nothing bounds this: while such output lasts, search can be starved and not
  merely delayed. **The branch must not ship with it.** 81.8 as written does not fix it: B.74 is about
  refreshing after in-place edits. **Home: 81.6b (`R81.15`).**

- **`81.C10` — matches can be translated twice. Older than this task, not caused by 81.6.** The pane accepts a corpus cut at a newer reflow
  generation than it has followed. Matches found in it are numbered the new way, and when the pane then
  follows that reflow `translate_matches` moves them again. They sit on wrong rows until the next search
  replaces them. Found by reading in 81.6, older than this task, not reproduced. **Home: 81.6b**, with a
  test: matches must carry the generation they are numbered in.
- **`81.C11` — a hidden pane keeps an unread corpus** (left open by `81.C7`). Only a drawn frame reads
  the reply, so a pane hidden with a request in flight holds one corpus, 17 bytes per cell, until it is shown:
  about 21 MB for each such pane at 10,000 full rows of 124 columns, and about 211 MB at the
  100,000-row maximum. 81.6 did not settle it. **Closed in 81.8**, which states the bound.
- **`81.C12` — corpora are cut that nobody will read.** During a scan longer than 0.25 s the pane keeps
  requesting, and each new corpus replaces one never searched, at the PTY thread's cost. A request
  should wait while a corpus is still waiting. **Fixed in 81.8.**
- **`81.C13` — the bar changes for a frame on every key.** A search now finishes a frame or more after
  the edit, so an ordinary one shows "Searching…", and drops the red tint, for a moment per key typed.
  **Home: 81.6b (`R81.19`).**
- **`81.C14` — one kind of output can still starve a search. This is a new failure mode**: before 81.6 a
  search blocked its frame and so could not starve. The trade is that of `81.C9`: the block was about
  0.6 s for everyone at the worst, and this needs a program that alternates scrolling above a pinned line
  with kitty's unscroll faster than frames arrive. Those steps do not merge, so results are dropped when
  matches times steps since the last frame pass 250,000 (3 steps at 100,000 matches, 26 at 10,000), or
  when more than 2,048 steps build up during one search. **Recovery:** the search comes back by itself once the
  output stops, with no key or other input, on both routes, and tests confirm it. After dropped results
  the pane asks again within the 0.25 s throttle; past the step limit it asks at once. Then it takes one
  search. **While the output lasts,** results that land between two batches show until the next one, so a
  user can see them flash, and will report flickering search results rather than starvation. The tests play the PTY thread's wake and the window's wake themselves.
  **Home: B.66**, rewritten in 81.10 to show that it was
  once broader, that its first method could not be built (`R81.4`), what 81.6b shipped, and what is left.
  **Narrowed by 81.7b, and still open.** Only matches on and after the first renumbered row count now, so
  matches in scrollback no longer cause a drop: three unmerged steps at 100,000 matches used to, and now
  cost nothing. What is left needs one of two things, by the limits in the code: unmerged steps between two
  frames, times the matches in the rows they renumber, past 250,000 (43 steps when a 124 by 50 window is
  full of 5,952 pinned matches, 2,017 with one full pinned line of 124); or more than 2,048 unmerged steps
  during one search.
  **Which output does this** (the second kind is
  read from the code, not reproduced): unscroll is the only operation that takes rows out,
  so a scroll and an unscroll in turn never merge; and two scrolls merge only where the second carries on
  from the first, so scrolls of regions with different bottom lines do not merge either. That second kind
  needs no kitty sequence. 43 such steps in a frame is a number a program can reach, not an extreme one;
  whether real programs do it with that many matches pinned is not known.

- **`81.C15` — each refreshed text leaves a marker behind.** `SpliceHistory::boundary` keeps one for every
  text the pane accepts, and dead ones were cleared only when the pane followed a row change. With search
  open over ordinary output they pile up, up to four a second, until search closes or the pane resizes.
  Introduced by 81.6b and found while writing its benchmark, before any timing. The review of 81.6b missed it.
  **Measured** at `e3fffbe4`: 81,512 KiB for 2,000,000 texts accepted, growing in a straight line, so
  about 42 bytes each. At the highest rate the pane asks for, four a second, that extrapolates to about
  0.6 MB an hour for each searching pane. **What ends it:** nothing limited it while search stayed open.
  Closing search drops every marker. The process keeps the freed memory for reuse, and three further
  sessions of the same size did not raise it (78,988 KiB each time). **81.6 is not affected:** the
  markers do not exist before 81.6b. **Fixed:** dead markers
  are dropped as each text arrives, so at most eight are kept, one for each thing that can still need
  one. The same 2,000,000 texts now add 4 KiB. Tests prove that closing search and a re-wrap leave none
  alive, and that a pane with search closed gains none.
- **`81.C16` — at the match cap, one frame can pass 1 ms.** A frame can both carry the shown matches through
  a scroll (0.644 ms at 100,000) and take in an answer (0.585 ms). Timed as one frame in 81.7 it is
  1.223 ms, over the 1 ms bar: 7% of a 60 Hz frame and 18% of a 144 Hz frame. It needs
  output above a pinned line, about 80,000 matches or more, and an answer landing in that frame. All three
  must hold at once. **For scale:** with the same 100,000 matches, the frame in which text arrived took 51 ms
  before 81.6, so this is about 40 times less. The 591 ms figure is not the one to compare with: the
  heavy regex finds nothing, so that frame never held matches to move. **Home: 81.7** (`R81.24`): measure
  the combined frame first, then bring it under 1 ms, or report that it cannot be and leave the bar.
  **Closed in 81.7:** 0.061 ms with 100,000 matches and both walks of the list run in full, down from
  1.286 ms and under the 1 ms bar. The first prediction, 0.6 ms, and the guess of 0.1 to 0.3 ms were both
  too high.
  **Fix (`R81.26`):** matches stay in row order and rows above a splice keep their numbers, so a binary
  search finds the first match that can change and only the rest are carried. **Predicted before
  measuring:** most of the 0.64 ms goes, leaving the frame at about 0.6 ms.
  **Added after the code review, still before measuring:** the fix also carries less of the arriving
  answer, which that prediction left out, so `accept` should fall too and the frame should land below
  0.6 ms, at about the new `accept` figure. `accept` is therefore no control for this run; the controls
  are `highlights` and `splice_closed`. Taking in an answer still compares both lists and looks for the
  focused match.

- **`81.C17` — a pane 0 columns wide loses its whole history. Older than this task.** Found by the 81.8
  enumeration.
  - **Reproduced in the emulator:** 100 lines of text, a resize to 0 columns, and nothing is left after
    returning to 80; going through 1 column loses nothing of that sample (see `81.C26`). The reflow does nothing at width 0 and the
    clipping that follows empties every row, scrollback included.
  - **Read from the code, not reproduced in a window:** that a pane reaches 0 columns. `pane_grid` keeps at
    least 1 row and not at least 1 column, and nothing records why. A split may take 10% of its parent, with
    no least width in cells, so in an 800-pixel window two nested ones leave about 8 pixels.
  - **Shown by a test of the layout code:** in a window of 800 pixels or more, two nested splits at 10% leave
    a pane narrower than one cell. Still not reproduced in a window.
  - **Fixed (`R81.33`)** in its own commit: at least 1 column in `pane_grid`, which every resize goes
    through. Three older tests expected 0 columns; they date from when the function was moved and gave no
    reason. The text loss is tested in the buffer, with `81.C17b`.
- **`81.C17b` — `Buffer::set_size` itself accepts a width of 0.** The guard behind `81.C17`, for any other
  caller. **Fixed (`R81.41`)** once Task 263 was merged: a width of 0 was taken as 1 (2 since `81.C26`), so it goes through the
  same reflow and clip as any other narrowing, and nothing 263 verified changes. The new tests fail without it.
  The emulator compared the size asked for with the buffer's, so each repeated request below the floor counted
  as a change and told the program a width the screen did not have. **Fixed with `81.C26`.**
- **`81.C18` — output can stall after a dropped consent request. Older than this task.** Read from the
  code, not reproduced. **Home: `FUTURE_PLANS.md` B.96** (`R81.34`, `R81.44`).
- **`81.C19` — an allowed image can renumber rows without recording it.** Same enumeration. With a scroll
  region from the first row, an image command run by a consent answer or a policy change splices rows in,
  and with no output waiting the translation is recorded only at the next event. A corpus cut in between
  has new row numbers under the old generation, so its matches are moved twice. **Fixed in 81.8**, with
  a test for each of the two routes.
- **`81.C20` — a doc comment in `reflow_log.rs` is out of date.** It says a generation is published when it
  is handed to a snapshot; since 81.8 cutting a corpus publishes it too. Comment only. **Fixed**
  with 81.8's first part (`R81.36`).
- **`81.C21` — a corpus newer than the drawn snapshot could still be called stale** when its size differed,
  which cut one more corpus for nothing. **Fixed in 81.8.**
- **`81.C23` — findings of the whole-branch review.** Nothing blocking; nine findings, all fixed in the commit
  that adds this entry. Grouped by what shows each one:
  - Wrong behaviour seen in a failing test. **R1:** the counter was empty while dropped matches were searched
    for again; it says "Searching…" now. **R5:** closing forgot what the last cut cost, so a minute of
    toggling made 60 one-second cuts; the test allows 4 to 7.
  - No fault in the product or the figures; the check catches one put in on purpose. **R7:** the fuzz
    check now compares the corpus cut from unread rows too. **R8:** the corpus benchmark stops if its rows
    are not stored as its name says. All six IDs passed, at 10,000 and 100,000 rows, so 81.4's figures
    stand.
  - Found by reading, the fix argued from the mechanism and not shown by a failing test. **R9:** a test
    helper took 200 ms without a wake as idle and could pass over a later one. It asks the thread now.
  - Wrong text, checked against the code: **R2**, **R3**, **R4**, **R6**.

  Two follow-ups are in the same commit. A cut that finishes after search is closed counts toward the next
  open. The bar asks for the end of its hold through the pane's cache, so ignored pointer motion cannot
  delay it (from 81.6b). **What is left of R5:** until a pane's first reply its cost is unknown, so toggling
  can ask four times a second, and cuts slower than that can queue.
- **`81.C24` — the branch did not compile once merged with `main`.** The test of `81.C17` called
  `PaneTree::set_split_ratio`, which Task 265 had removed on `main`. Text merges cleanly, so only CI, which
  builds the merge, could fail, and it failed on every platform. The branch alone compiles with 1.96.0 and on
  ARM Linux and macOS. **Fixed:** the test sets its ratios with `resize_split`, which both sides have. The
  gaps in the local checks are B.98. **Merging Tasks 263 and 265 broke it twice more:** `PaneDeath::Held` had
  gained a value (`ChildInput::Never` here, since a search request is not input), and the fuzz driver's `run`,
  which both sides had lengthened, passed the line limit and got a helper. Both are fixed in the merge commit.
- **`81.C25` — the check in the `refresh` benchmarks could fail on correct code** (CodeRabbit). It required
  that the search was unanswered after a frame, but the thread may answer before the frame ends. Shown by
  delaying that point: it panics. **Fixed** by checking between the frame's two halves, where no answer can
  have been taken, so timing cannot matter. Deleting it, as suggested, or accepting either state would have
  checked nothing. No longer checked there: that the second half does not search on the GUI thread, which
  the frame tests prove by holding the thread. Same family as R9 in `81.C23`: there a check could pass over
  a fault, here it could fail without one.
- **`81.C26` — a very narrow pane still loses text for good. Older than this task.** Two separate losses.
  **History:** each long line becomes many rows, and rows over the scrollback limit are dropped, oldest first.
  Of 5,000 lines of 44 characters at the default limit, 228 are left after 1 column, 456 after 2 and 2,005
  after 10 (measured by the reviewer). No floor of a few columns prevents that. **Wide characters:**
  Found by the tests of `81.C17b` and reproduced in the buffer: "ab 世界 cd" taken to 1 column and back to 80
  comes back without the two characters; through 2 columns it is whole. The reflow keeps a wide character
  whole on a row too short for it, and the clip after it blanks the character. Discarding one as it is
  _written_ is decided (kitty does the same); losing stored ones is not. **Fixed (`R81.46`):** the
  floor is 2 columns in `Buffer::set_size`, in both resize calls of the emulator and in `pane_grid`, from one
  constant. Removing any one of them fails tests. A text sizing block wider than 2 columns, such as text at
  three times the size, is still lost in a pane that narrow. **That and the history loss are `FUTURE_PLANS.md`
  B.100** (`R81.47`, `R81.48`). One column is no longer reachable through a resize, so three saved fuzz inputs
  of `terminal_state` now run at 2 and no longer reproduce their bugs: `wide-glyph-one-column-primary-oom`,
  `wide-glyph-one-column-alternate-hang` and `bs-one-column-underflow`. They stay. Those states are tested on
  one-column buffers in `freminal-buffer`, `wide_glyph_one_column.rs` still tests the hang through an emulator
  built at one column, and `multicell_ops` can still start at one. Six `terminal_state` seeds that ask for one
  column also run at 2 now; they guard no recorded bug.
  **Review of the fix** found that a pane could still _start_ at 1 column, by splitting one 2 or 3 columns
  wide, and lose wide characters before the first resize. With column switching (DECCOLM) in that moment the
  program could also be left with the wrong width. **Fixed** in `TerminalEmulator::new`, which every pane goes
  through. The review also found that the 1-column figure above belongs to lines of 44 characters, not 43.
- **`81.C27` — two places still work out or store a width without the minimum of `81.C26`.** Review of that fix,
  by reading. (1) The resize readout (`app_impl.rs`, `start_resize_overlay`) keeps its own minimum of 1, so a
  window under two cells wide shows 1 column while the screen has 2. (2) A recording takes the width before
  `handle_resize_event` raises it (`pty.rs`); nothing sends less than 2 today. **Fix:** use `MIN_COLUMNS` in
  both. **Home: `FUTURE_PLANS.md` B.101** (`R81.49`); Task 259 takes the recording half.
  A second review added two comments in `pty.rs` to it, about the size a pane is recorded as starting at.
- **`81.C28` — twelve tests depended on how long a real copy of the text took.** One failed on the macOS CI
  runner (`a_resize_still_invalidates_the_search_and_resets_the_focus`). The next request waits ten times as
  long as the last copy took, and the test expects it 0.01 s later, so a copy slower than 1 ms fails it.
  **Reproduced on Linux** by fixing the cost: at 0.9 ms every test passes, at 1.1 ms only this one fails, on the
  same line. At 1 s eleven more fail. The CI log agrees: 2.08 ms of the wait was left after 10 ms, so that copy
  took 1.208 ms. It is a matter of machine speed, not of macOS: a loaded Linux machine would fail it too. Not a
  race and not a product fault. **Fixed:** the tests cut their text
  through one helper that sets the cost to zero, and all pass with the real cost forced to 1 s.
- **`81.C29` — one row could hold far more matches than the cap before it was applied.** Found by CodeRabbit.
  A text sizing block holds up to 4,096 characters in one column; a 200-column row of them gave 819,200
  matches for `.` (measured). **Fixed:** a row never holds more than there is room for. The matches kept are the
  same as before, the rightmost of the row. Instruction counts of a scan are within 1.5% of before.
- **`81.C30` — the text a search holds is not bounded by the size of the screen or the scrollback.** Found while
  checking `81.C29`; new with this task. The buffer stores a repeated block text once, but
  `SearchText::extract` writes it out for every cell: 8,000 blocks (32.9 MB sent) became 32.8 MB of text from
  a corpus of 8,039 entries. A full default scrollback at 200 columns would come to about 8 GB (calculated), held
  while search is open. **Little has to be sent:** `CSI b` repeats a character with 120 combining marks, so 3,441
  bytes of output wrote out to 484 MB (measured by running it; the limit now holds it at 256 MiB). The user has
  to open search. Before this task one
  row at a time was written out. **Fixed (`R81.51`):** `SEARCH_TEXT_LIMIT`, 256 MiB of text, from the newest
  rows, whole rows only. No text past the limit is ever written out; the buffer can still grow to at most twice
  the text while it fills. The bar adds "Older rows not
  searched" under the counter, whether that says "No matches", a count, or a capped count such as `1/100000+`. Only text counts. Where each cell starts is held as well, 16 bytes for each cell of a row that is
  not plain ASCII; the scrollback bounds that, and counting it would let ordinary text reach the limit.
  **How far ordinary text is from it:** 100,000 full rows of 200 columns, the largest scrollback allowed, are
  20 MB of ASCII, 60 MB of box drawing and 80 MB of four-byte characters. Combining marks take more: it is
  reached there at over 13 bytes a column. The cost is in `81.C32`.
- **`81.C31` — an answer could be shown for a query it did not answer.** Found by CodeRabbit; seen in a failing
  test. An answer can wait for the pane to follow a renumbering. If the search thread dies meanwhile and the query is
  edited, the answer was used for the new query and shown as complete. **Two causes.** The query was not checked where an
  answer is used, only in a step that a dead thread skips. And a failed search kept its waiting answer: even for the
  same query, using it took back "Search unavailable", and the next edit would have said "Searching…" for good.
  Discarding answers for other queries, as suggested, fixes only the first. **Fixed:** the check is where the answer is
  used, and a failed search drops its answer. A test runs all 161,051 sequences of five events (edits, toggles, answers,
  refusals, deaths, follows, frames, closing) and checks after each event that matches and errors belong to the query
  they are recorded for, and that a failed search says so and keeps no answer. It does not carry matches through a
  renumbering; `reflow_anchors.rs` tests that.
- **`81.C32` — the text limit cost more than this plan's +5% allows, and no decision was recorded.** Found by
  CodeRabbit. `5e15e9c5` measured the text before writing it. The cost was given as +14% for text with a long
  cluster; that was for one cluster in 10,000 rows. **For text made only of long clusters it was +82%**, which had not
  been measured. **Fixed, so no ruling is needed:** the text is written at once and measured only if it does
  not fit, plain ASCII is not decoded, and neither is cluster text, which is already text. Instructions of the
  extraction against `67c697ff`, before the limit:

  | Text                                      | `5e15e9c5` | Now    |
  | ----------------------------------------- | ---------- | ------ |
  | Plain ASCII                               | +4.6%      | -54.7% |
  | ASCII with one long cluster in it         | +13.9%     | -54.7% |
  | Only long clusters                        | +81.5%     | -65.7% |
  | Only box drawing                          | +3.4%      | +4.9%  |
  | A symbol, then ASCII, on every row        | not taken  | +1.1%  |

  Of text that fits, box drawing is the worst case measured, just inside the 5%: its cells still have to be decoded, and each is checked
  against the text limit. **Measure box drawing again whenever extraction changes.** Text past the limit is written until it is full, thrown away, measured, and the
  rows kept are written again: up to 256 MiB is written for nothing. With 279 MB of repeated blocks that is still
  53% fewer instructions than writing all of it before the limit. Instructions do not show the cost of moving
  that much memory, which was not timed.
  The commit of `81.C31` (`81ef5727`) was not tested on its own before it was pushed; only the tip was. **Checked
  afterwards, on 2026-12-28, in an exported copy: the full gate passes**, with 21,385 tests passed and 2 skipped, and
  lint clean for Linux, Windows and macOS. Lint and the fuzz replay first failed because the copy was under `/tmp` and
  not a git repository; both pass in one that is a repository outside `/tmp`.
- **`81.C22` — `fuzz/README.md` does not say that `multicell_ops` covers the search corpus.** Outside 81.9's
  scope, and Task 263 changed the same file. **Fixed (`R81.39`)** after 263 was merged in.

### Task 81 rulings

Taken by the orchestrator on 2026-12-27.

- **`R81.1` (`Q81.1`)** — one worker per searching pane; the newest query replaces older ones.
  Cancellation takes the place of a time limit. The deciding case is a search that finds nothing,
  such as `(\w{1,20} ){1,8}zq` at 105 ms, where no match cap can ever fire.
- **`R81.2` (`Q81.2`)** — the PTY thread's corpus cost is in scope. Confirmed after the baseline. The measurements moved the task's
  emphasis: it was planned as a GUI-thread problem, and cutting the corpus turned out to be the
  larger stall. 81.1's baseline confirms that for an ordinary search of settled scrollback, and shows
  two cases where it does not hold: live rows, and costly patterns.
- **`R81.3` (`Q81.3`)** — the caps as recommended, each a named constant with boundary tests,
  including the two limits that are only inherited from the `regex` crate today. **Do not lower the
  compiled-size limit to the OSC 99 filter's 1 MiB for consistency.** At that value
  `(?i)\w{0,60}zq`, an ordinary pattern that works today, is refused, because a Unicode `\w` is
  large and a counted repetition copies it.
- **`R81.4` (`Q81.4`)** — B.74 is in, as 81.8. B.66 is out, and its entry now records why the
  mechanism it proposed cannot work.
  **Superseded in part by `R81.15`.**
- **`R81.5` (`Q81.6`, files)** — the files listed per subtask are granted, and Task 261's tab-bar
  code in `menu.rs` stays off limits.
- **`R81.6` (`Q81.5`, maintainer)** — literal search with match case off folds Unicode, exactly as
  regex search does. It gets its own changelog fragment, worded as what now matches. **The decision is
  that the two modes agree, not that either does full case folding.** The `regex` crate folds one
  character to one character, so `straße` does not match `STRASSE` in either mode. That is the
  intended limit, not a bug. The
  query limit counts characters, not bytes, and its boundary tests include multi-byte text.
- **`R81.7` (`Q81.6`, skill part, maintainer)** — this task adds the `bench_search_corpus` and
  `search` rows to the `freminal-bench-table` skill itself, reviewed on the pull request.
- **`R81.8`** — `gui/test_support.rs` is granted, for what `81.C7` needs and no more.
- **`R81.9`** — `flatten.rs` is granted for comments only. 81.8 must state the status of the full
  flattens rather than leave it to be inferred: "no production callers but still `pub`" is how dead
  code survives audits.
- **`R81.10`** — the 100,000-match cap stands, on corrected reasoning. No one steps through that many
  matches, the newest are kept, and dropping the matches to search again is what happened before there
  was any cap. That fallback is also getting cheaper: 81.4 cut the corpus cost by 83 to 96% for
  compacted and compressed scrollback (36 to 38% for live rows), and 81.6 takes the search off the GUI
  thread. With a cheap fallback the better cap is the one that truncates fewest real results. A lower
  one would trade a rare repeat search for routine truncation.
- **`R81.11`** — `reflow_anchors.rs` (the `MatchSpan` import) and `search_corpus_seam.rs` (one comment)
  are granted, and are part of 81.5.
- **`R81.12`** — one test path in `terminal/input.rs` is granted for the same move. Task 260 owned that
  file and has merged.
- **`R81.13`** — only a changed query, renumbered rows, or closing search cancels a scan; newer text
  waits. This **refines** `R81.1` and does not override it: "newest query wins" was always about
  queries. A result is accepted when its query is the current one **and** its reflow generation is not
  older than the pane's. Both checks are needed. Cancelling on a renumbering stops a running scan, but a
  result may already be finished and unread when the pane follows one. Eviction needs neither: row
  numbers are never reused, so a match on an evicted row names nothing rather than the wrong row.
  **Superseded in part by 81.6b (`R81.15`):** a renumbering that can be followed (a splice) no longer
  cancels a scan, and an older result is no longer rejected for its age. **The rule now:** a result is
  used when its query is the current one and its rows can be brought to the pane's generation. An older
  one is translated through the splices followed since, and dropped only if it cannot be. A newer one
  waits until the pane has followed that far. A re-wrap, a changed query or closing still ends a scan.
- **`R81.14`** — granted for tests only: the test modules of `reflow_anchors.rs` and
  `terminal/input.rs`, `search_frame_tests.rs`, and `test_support.rs` for helpers several tests share.
- **`R81.15`** — `81.C9` is fixed here, in 81.6b, before the branch ships. A task fixes the defects it
  introduces: the starvation comes from 81.6, so removing it completes 81.6 and does not widen the task.
  Accepting it is not an option, because a stall ends and starvation does not. **This supersedes
  `R81.4` in part:** B.66's goal is back in scope by a different method, and the method `R81.4` rejected
  stays rejected. "Cannot be built as written" had been carried forward as "not needed".
- **`R81.16`** — `view_state.rs`, `search_worker.rs` and the production part of `reflow_anchors.rs` are
  granted for 81.6b.
- **`R81.17`** — one benchmark window covers 81.6 and 81.6b together. If the combined figures regress or
  surprise, 81.6 is measured alone to attribute the cost. That the stall leaves the GUI thread is proved
  by the frame tests (frames return while the worker is held mid-scan), never by a table of times; the
  pull request must rest that claim on the tests and use the benchmarks for cost only.
  **Superseded in part by `R81.21`:** the search benchmark cannot show this cost.
- **`R81.18`** — `reflow_log.rs` and `search_corpus` in `terminal_handler/mod.rs` are granted for 81.6b:
  a fix that fails under a flood fails when it matters most. The claim must be reproduced, or recorded as
  unreproduced; the test that fails without the fix is the deliverable; the log must not grow.
- **`R81.19`** — the bar holds its previous state for a named time, in 81.6b. It must not undo 81.3, must
  not pass off an old count as the current answer, and a test must show that the hold is released.
- **`R81.20`** — `81.C14` may wait in B.66. The pull request must call it a new failure mode and give the
  trade in the same place; the entry must say whether a starved search recovers without the user; and
  B.66's rewrite must keep its history. In the pull request, keep "the loss is possible" (`R81.18`) apart
  from any claim about how often it happens.
- **`R81.21`** — supersedes `R81.17` in part. `search_bench` times the search engine, whose production
  scanning code 81.6 and 81.6b did not change, so a flat result would have looked like "no cost" while
  measuring nothing. A measurement that never reaches the change is worse than none, because it reads as
  evidence. A `search_frame` group times the GUI thread's work instead.
  - **Before and after exists** for the frame in which fresh text arrives. Before 81.6 that frame
    extracted and searched the whole text; now it hands it over, and a later frame takes in the answer.
    The frame that scrolled never searched, in either version: it only moved the matches. The pull
    request must describe it that way and give both new costs, the hand-over and the taking in.
  - **The other figures have no baseline** and are judged against 1 ms, this repository's frame target:
    6% of a 60 Hz frame (16.7 ms) and 14% of a 144 Hz frame (6.9 ms). If 100,000 matches exceed it, that
    is a finding, and the bar stays.
- **`R81.22`** — `81.C15` is fixed before anything is timed, with its growth measured, what ends it
  stated, and 81.6 and 81.6b told apart. The pull request should also recommend the pattern of
  `search_frame`: a benchmark that asserts, outside the timing, that it reaches the path it names.
- **For the pull request, on the benchmarks:**
  - Two of the three comparisons first planned as guards never reached the change. Whole-screen scrolling
    renumbers no rows, so the log stayed empty; the other timed the case where nothing had changed. Both
    would probably have come back flat and been reported as "no regression". A flat figure from a
    benchmark that misses the change is false evidence, not weak evidence, because it closes the question.
  - `flood_pipeline/seq_batch1` is a **negative control**: it was predicted not to move, before it was
    measured. Label it so.
  - Each new benchmark asserts that it reaches its path, and each path was broken once to show that the
    assertion fires.
- **`R81.23`** — the control's lean is accepted, with the run's resolution of about 1% stated beside the
  two guards it limits.
  **The figure is superseded by `R81.35`.**
- **`R81.24`** — `81.C16` goes to 81.7: measured as one frame, never shipped as a sum, and the bar stays.
- **Also for the pull request:** put the hand-over figure and the taking-in figure side by side; mention
  the one run in 55 that the script discarded and repeated; and state the idle frame, 34.5 ns, since
  search open with nothing happening is the common case.
- **`R81.25`** — the files above are granted for 81.7 only. In the pull request, compare `81.C16`'s frame
  with 51 ms (about 40 times less), and keep that apart from the heavy regex's 591 ms to 5.2 µs.
- **`R81.26`** — build the first-affected-row fix, not the skipped move. The full carry stays as the test
  oracle over random chains. One attempt: if the frame stays over 1 ms, `81.C16` closes as a measured miss
  with its three conditions.
- **`R81.27`** — `freminal-buffer/src/buffer/reflow_remap.rs` granted for one read-only method giving the
  first row a change can affect.
- **For the pull request:** the highlight result is one measurement, -88%. That the cost does not depend on
  the number of matches is reasoning, not evidence. Of two runs of the same protocol, the control leaned
  0.7% in one and not at all in the other; state both.
- **`R81.26`, clarified:** its limit of one attempt covers the optimisation. Correcting the `accept`
  benchmarks is not an attempt; if the corrected frame is over 1 ms, `81.C16` closes as a measured miss.
- **For the pull request, on the fix to 81.7:**
  - Lead with the scroll: 100,000 matches shown, 641 µs to 0.43 µs, the usual case. Beside it, say what a
    scroll that affects every match costs, or why a real terminal cannot produce one.
  - Never call the 1.223 ms frame a worst case: it left out two walks of the list. With them it was 1.286 ms.
  - `splice_all` always carries its window size. Its gain is about a quarter, so "almost all gone" is true
    only of the usual scroll, below the matches.
  - Say that `highlights` read 2% slower as a control in the last run, and that an older build of the same
    product code did not.
  - Report the 1.0% lean of `splice_closed` as the 0.7% one was: below what the protocol resolves, on a path
    the fix does not touch.
  - Three times a benchmark here turned out not to reach what it named: the one first chosen to judge 81.6b,
    two planned comparisons, and `accept`. Each was found by asking what is timed, and the figures reported
    are the ones that survived that question.
- **`R81.28`** — the work limit counts only the matches that need carrying, as its own commit before 81.8
  (81.7b). A limit bounds work done, not work considered. A test must show it still fires when much is
  carried, and another that results stay where they flashed. `81.C14` stays open, narrowed.
- **`R81.29`** — 81.8 may start. State a bound for `81.C11`; check in before the first build.
- **For the pull request, on what the build alone can move:** the bound belongs to a benchmark, not to the
  repository. Two builds of the same product code differed by 2.0% here (`search_100k/highlights`). Task 263
  measured 5.7% on a snapshot benchmark, faster in every round, with identical instruction counts. So it is
  at least 6% in some families, and the only way to know it for one benchmark is to time two builds with
  identical product code.
- **For the pull request:** the run discarded for the broken hold gave nearly the same figures as the clean
  one, and discarding it was still right: that could not be known beforehand, and a set kept because its
  numbers look plausible is not a measurement.
- **`R81.35`** — figures inside 6% cannot be told from the build, so claim nothing from them:
  - `regex_heavy` in 81.5: first search -1% and -4%, repeat -6%. Its -11% repeat at 100,000 rows is above
    the largest shift measured so far, but this benchmark's own was never measured.
  - `splice_unmerged/100000` at -1.5%, and the guards that were not to move: `seq_pinned_batch1` -0.5%,
    `splice_closed` -2.4%, and 81.4's flood, flatten and snapshot IDs, -1.5 to +2.8%. They show that nothing
    larger happened. Only `partial_dirty` was also settled by instruction count.
  - The controls: they show no more than that either. This replaces the "about 1%" of `R81.23`.
  - Every gain reported as a gain is 23.9% or more.
- **For the pull request, on spread:** `splice_closed` had single rounds at +11.9% and -6.8% on about 48 ns.
  It says "no large change seen" and no more.
- **For the pull request, on destructors:** no figure needs measuring again. The panes outlive the timing.
  What is freed inside it is what the real frame frees, and in 81.5 the result list on both sides, longer
  before the cap than after. How much of the combined frame's drop is freeing lists was not measured.
- **`R81.30`** — granted for 81.8: `terminal/widget.rs`, `search_worker.rs`, `search_reply.rs`, `search.rs`,
  `reflow_anchors.rs`, `test_support.rs`, `tests/search_corpus_seam.rs`, `search_bench.rs` and
  `buffer_benches.rs`. The stop condition is checked with Callgrind if it can run those benchmarks.
- **`R81.31`** — no new benchmark for dropping the matches: it is the give-up path, and tests cover it.
- **`R81.32`** — `terminal_handler/reset.rs` granted for the line that classifies the counter, which stays in
  the handler so that a corpus is stamped where it is cut. A reset must not rewind it: an old corpus would
  look current and stale matches would stay. Before the commit, a reviewer lists from the source, without
  being shown the known ones, every way displayed text can change without a new output batch.
- **`R81.33`** — `pane_grid.rs` granted for `81.C17`, with a test over split ratios and window widths. An
  emulator test of the text loss goes in a new file. The buffer guard is `81.C17b`, after 263 merges.
  **The floor of 1 is superseded by `R81.46`.**
- **`R81.34`** — `81.C18` becomes a `FUTURE_PLANS.md` entry (now B.96), reproduction first.
- **`R81.36`** — `reflow_log.rs` granted for the comment of `81.C20`, in the commit for 81.8's first part.
- **`R81.37`, withdrawn** — it asked for `f2ed2b57` to be split or retitled because a report called it a
  comments commit. Its title names the behaviour change, so the report was wrong and the commit stands.
- **`R81.38`** — the extended operation count in `multicell_ops` grows to 11. Appending is the documented way to
  extend the target; only committed inputs must keep their meaning, and they do.
- **For the pull request, on 81.8:** two different faults in comments. Three were true when written and became
  false: `reflow_log.rs`, `interface.rs` and `data_and_format_data_for_gui`. No production code calls the full
  flattens now; they stay as the reference for the fast paths. The fourth, `81.C21`, came in with 81.8 and was
  wrong from the start, which is a review miss. For memory, give the lasting bound and the peak together.
- **`R81.39`** — `fuzz/README.md` granted for `81.C22`, after `main` with Task 263 is merged.
- **`R81.40`** — the check of R8 in `81.C23` stays in the benchmark: it protects whoever records a figure, and
  that person is running the benchmark. CI records none. No entry to run these benchmarks there.
- **`R81.41`** — `81.C17b` granted, only after `main` with Task 263 is merged: 263 changes
  `resize_and_alt.rs` and `row.rs`. The new test file is not contended.
- **`R81.42`** — Task 81 started on 2026-12-27, the date of its first commit.
- **`R81.43`** — no new measurement for the frame figures, which were taken at `d326cfb9` or earlier, before
  81.7b, 81.8 and `81.C23`. The frame tests show that frames return while the worker is held mid-scan, and
  the figures only say how large the benefit is. All three changes touch code that runs in a frame, and their cost there was
  neither counted nor timed: 81.8's 5 instructions are on the PTY thread. Most exposed are the two scrolls that
  move every match (-23.9% and -25.8%), since the work limit is checked on that path.
- **`R81.44`** — B.92 belongs to Task 265, which merges first; `81.C18`'s entry is B.96.
- **`R81.45`** — B.97 belongs to Task 78. The gaps in the local checks are B.98, and the check for repeated
  entry numbers is B.99.
- **`R81.46`** — the floor is 2 columns, in this pull request; replaces the 1 of `R81.33`. `pane_grid.rs`,
  `resize_and_alt.rs` and `interface.rs` granted, with the emulator test.
- **`R81.47`** — the history loss is `FUTURE_PLANS.md` B.100.
- **`R81.48`** — `wide_glyph_one_column.rs`, `cursor_tab_count_bounds.rs`, `fuzz/src/lib.rs` and
  `terminal_state.rs` granted. Each changed test names where the one-column case is covered, the saved inputs
  and the size table stay, and the enlarged-text loss goes into B.100.
  **The test changes were not used:** a reviewer pointed out that a terminal can still be built at one column,
  so the four tests kept their names and checks.
- **`R81.49`** — `81.C27` is B.101, and not work for this pull request.
- **`R81.51`** — `81.C30` gets a named limit of 256 MiB, with tests at it, a row under and a row over. The bar
  must tell "nothing matched" from "older rows were not searched", and be able to show both limits at once.
  `search_engine.rs`, `search_worker.rs`, `view_state.rs` and `search.rs` granted.
- **`R81.52`** — writing out long rows only while they are scanned is `FUTURE_PLANS.md` B.105. The ruling was
  given on the lead's statement that a program has to send all of the text. That was wrong (see `81.C30`); a
  review found it afterwards. **Confirmed on the right premise:** that the limit is cheap to reach makes it more
  necessary. The margin is 20 MB of ASCII or 80 MB of four-byte characters against 256 MiB, for the largest
  scrollback allowed at 200 columns. The ruling had said three orders of magnitude.
- **`R81.53`** — a five-minute fuzz run after the two-column minimum, before the merge. **Done on `5e15e9c5`, no
  finding.** `multicell_ops`: 69,073 executions, 1,029 new saved inputs. 172 of them cut the search text 213
  times: 21 over compacted rows, 45 over compressed ones, 123 with scrollback, 45 on the alternate screen, 9 with
  a first row whose block had lost its top, and 39 at one or two columns. 67 asked for one column in a resize, 94
  times (41 with scrollback, 24 on the alternate screen), and got two each time; 31 started at one. That target
  drives a buffer and not the emulator, so `terminal_state` ran for five minutes as well: 72,097 executions from
  the committed seeds. Of 7,735 saved inputs, 175 asked for one column at the start and 183 in the resize. These
  count saved inputs, not executions. **Not fuzzed:** the minimum in `TerminalEmulator::new`, which starts a
  shell, and the one in `pane_grid`. Tests cover both.
- **Pull request #753** opened at `2b1a3928`. `81.C17b` and `81.C22` followed once 263 was
  merged in. So did a second five-minute fuzz run, the first with the stricter check of R7 (`81.C23`) and with
  263's buffer: 72,613 executions, no finding. Of its 1,408 new saved inputs, 213 cut the search text 245 times:
  32 times over compacted rows, 53 over compressed ones, 149 with scrollback, 49 on the alternate screen and 14
  with a first row whose block had lost its top. This counts saved inputs, not executions.
- **For the pull request, on the review (`81.C23`):** keep its four groups apart. Say of R8 that nobody can
  record a figure from the wrong row state, but CI, which only compiles benchmarks, would not notice if the
  setup broke. Say of R9 that the test could pass over a real fault, not that it was flaky. Say of R1: for up
  to 0.2 s after results are dropped the bar can still show its previous text, an old count or "No matches",
  which may be wrong at that moment. This is a deliberate trade against flicker (`R81.19`). Give what is left
  of R5.
- **`81.C1` needs a test that fails before the fix and passes after it.**

### Task 81 questions

- **`Q81.1` — Which thread does matching run on?** Recommended: **a worker per searching pane**, with
  the newest query replacing older ones. A cap cannot help a search that finds nothing. Time slicing
  on the GUI thread would stretch a heavy pattern over many frames and cannot slice compilation,
  which reached 21 ms. Waiting for typing to pause only delays the stall. Extracting the text once
  (81.5) makes ordinary searches fast; the worker covers heavy patterns and large scrollback.
- **`Q81.2` — Should the PTY thread's cost be in scope?** Recommended: **yes** (81.4). It is the
  larger half of an ordinary search once rows are compacted or compressed. (Corrected after the
  baseline: this first claimed it without that condition, and said it repeats while output streams.
  Rows that have not been compacted are cheaper to cut than to search.)
- **`Q81.3` — Cap values, and what the user sees.** Recommended:
  - **100,000 matches.** At the cap the counter reads `1/100000+`, and the newest matches are kept
    because they are nearest the live screen. (Corrected in 81.5: this first gave staying under the
    250,000 translation budget as a reason. That budget counts matches times missed scroll stages, so
    a full result fits it for two stages and not for three. Past it the matches are dropped and
    searched for again, as happened before with no cap.)
  - **1,024 characters of query.** The field stops accepting more.
  - **10 MiB compiled size and 2 MiB DFA cache**, today's values written down as named constants. A
    1 MiB limit would reject patterns that work now, and a cancellable worker removes the reason to be
    stricter. Over the limit the bar reads "Pattern too large".
  - **No time limit.** A heavy search shows "Searching…" and ends when the query changes or search
    closes.
- **`Q81.4` — Pull in B.74 and B.66?** Recommended: **B.74 yes, B.66 no.**
  - B.74 becomes small once a corpus is cheap, and 81.8 is all of it. Any output marks the corpus
    stale, which over-reports but adds no work per row.
  - B.66 cannot work as written. The GUI acknowledges a reflow in the frame it applies it, and the
    emulator then drops those log entries, so `reflow_since` on an older reply normally reports a gap.
    Doing it needs a different design. 81.4 narrows the window by making replies faster, while 81.6
    widens it by the time a search takes. Correct the entry and leave it there.
- **`Q81.5` — Make literal search ignore case for all of Unicode, as regex does?** Recommended:
  **yes**. It is a small visible change and needs a line in the changelog fragment.
- **`Q81.6` — May this task edit files beyond `search.rs`?** Recommended: **yes, as listed per
  subtask.** None is the tab-bar code Task 261 owns. `app_impl.rs` and `gui/mod.rs` get small edits
  that another lane may also touch. The bench-table skill is outside the crates and needs explicit
  permission.

Neither excluded feature is needed: rows are still searched one at a time, in one pane.

---

## Task 82 — Quick-Select / Hints Mode

Absorbs `FUTURE_PLANS.md` B.3. A keybinding enters hints mode, every detected pattern is labelled
with a two-letter tag, and typing the tag copies or opens the target.

### Task 82 activation pass: corrections to the recon

Read against `91ddb587`; nothing was run. The recon that stood here was wrong or out of date in six
places:

- **There is a row-addressing problem.** One snapshot has none, as the recon said, but the mode stays
  open across many. If output scrolls while a tag is being typed, an index from the first snapshot names
  other text. Targets are therefore held by `RowNumber` (`R82.3`).
- **Hints do not inherit all of Ctrl+click's protection.** `classify_link` gates the scheme. It cannot
  tell the user that an OSC 8 link's text says one thing and its address another. Hovering shows the
  address and a hint does not (`R82.5`).
- **File paths were in two places.** B.3 lists them, and "Not activated" forbids folding Task 83a's
  detection into this task (`R82.2`).
- **`268.C4` is scheduled, not fixed.** A detected URL cut off by the window's bottom edge carries a
  shortened address.
- **URL detection does have caps.** The recon said that match length and count had none. Task 268 added
  8,192 bytes for a URL, 8,192 for a row and 65,536 for a wrapped line.
- **Copying has a simpler route than the one named.** The right-click menu's Copy URL uses egui's
  `copy_text` and reports `CopyNotice::Copied`. Hints do the same, so `set_clipboard_text` is not needed.

What still holds: URLs reach the GUI as `FormatTag.url`, which cannot carry other kinds because it means
"this is a link"; every opened target goes through `link_open::open_link`; nothing in the codebase starts
an editor. The snapshot also carries `row_joins` and `join_below_window`, so wrapped lines can be put
together without asking the PTY thread.

### Task 82 rulings

By the orchestrator, 2026-12-31.

- **`R82.1` — the new kinds are detected on the GUI thread, once, as the mode opens.** URLs stay eager and
  are read from the tags (`R140.7`). That ruling's reasoning does not carry over: URL detection also serves
  hover, clicks and the right-click menu, while the new kinds serve hints alone. Per flatten they would
  charge every user for every changed row and need a new snapshot field. The cost that remains is real: the
  user waits for this scan. 82.2 measures it before any UI exists, and a hostile window that does not fit in
  a frame goes back to the orchestrator.
- **`R82.2` — no file paths. Confirmed by the maintainer, 2026-12-31:** path detection stays with Task 83a. The
  guard under "Not activated" is newer and more specific than B.3. **The detectors are a registry because of
  this.** An audit of whether to expand auto-detection at all is under way, and file paths may come out of it
  as a kind registered for hints, not as detection that always runs. A new kind must then be one variant and
  one entry, with no change to the search, the targets, the tags or the surface. **Later the same day the
  audit reported and the maintainer declined Task 83a,** so nothing is waiting to be registered. The registry
  stays, because it is how the four kinds are written.
- **`R82.3` — a target is what was on screen when the mode opened, followed by `RowNumber`.** A tag goes when
  its text is no longer there. No tag is ever added, moved or ranked again: a tag that changes meaning under
  the user's fingers is worse than one that disappears. The mode closes on a reflow, a change of screen or
  pane, and when no tag is left. Closing on any output would make it useless beside a spinner. **When it closes
  was amended by `R82.15`.**
- **`R82.4` — the tag copies; Shift on the second letter opens a link. Confirmed by the maintainer,
  2026-12-31,** over opening by default as kitty does. A mistyped tag must not launch anything. The choice
  stays one branch.
- **`R82.5` — opening shows the address and waits for Enter when a link's text differs from its address.**
  **Amended by `R82.17`: it does so for every link.**
  Escape cancels. Copying takes the address. The confirmation is part of the hints surface, not a new dialog.
- **`R82.6` — tags are always two letters,** home row first, given to the targets nearest the bottom first. A
  footer counts the targets that got none. On a layout with no Latin letters the key's physical position
  counts. There is no config option in this version.
- **`R82.7` — no user-defined patterns.** They would be a second place where user regexes meet untrusted text.
- **`R82.8` — 82.6 waits for Task 269 to merge.** Nothing under `fuzz/` is edited before that.
- **`R82.9` — `keyboard_after(EnterHintsMode)` is `MayMove`.** With `Stays`, a slow frame that holds the
  shortcut and `as` types `as` into the shell. Two things follow. Text carried over to the next frame has no
  key record, so the mode reads text events as well as keys. And Shift may still be down from Ctrl+Shift+E,
  so only Shift on the second letter counts; Caps Lock and carried capitals mean copy.
- **`R82.10` — the new detectors do not use the `regex` crate.** Its documentation gives `O(m * n^2)` as the
  worst case for iterating over matches, the class of fault Task 268 removed. They are written by hand, read
  each byte a fixed number of times, and have named limits.
- **`R82.11` — with nothing to label, the mode still opens and its footer says so.** If it stayed closed, the
  tag's letters would go to the shell.
- **`R82.12` — a target that continues past the top or bottom of the window gets no tag,** so that a hint
  never copies part of something. The user documentation says so, because a URL on screen with no tag looks
  like a bug.
- **`R82.13` — the number of targets in a window has its own limit, beside the limits on bytes.** Measured by the
  audit of auto-detection: a limit on bytes also limits how many URLs come out, because a URL is long, but
  does not do so for short targets. A number of four digits and a blank are five bytes, so 262,144 bytes can
  hold 52,428 of them. The footer tells "more targets than tags" from "not everything was searched".
- **`R82.14` — clean room.** The detectors come from the data formats alone. kitty is GPLv3 and freminal is MIT, so
  no pattern of kitty's is read or used, including any that a web search shows.
- **`R82.15` — amends `R82.3`: output never closes the mode.** When the last tag goes, on a reflow, and on a change
  of screen, the tags go, the mode stays open, and the footer says that nothing is left to pick. Only Escape, a
  click, a scroll or a change of pane closes it, besides picking something. Closing it because of output puts the
  user's next key into the shell, which is the fault that Tasks 266 and 267 fixed in this version: a program that
  clears the screen between the two letters of a tag would make the second one a shell command. The cost is one key
  to leave an empty mode. **Flagged for the maintainer, and reversible:** the old behaviour is a small change.
- **`R82.16` — the footer offers Enter only when Enter works** (orchestrator). When something covers the address on
  both sides of the pane, the footer says that instead of the question.
  By the same rule (lead), hints mode draws nothing while something else, such as a dialog, has the keyboard: typing a
  tag or pressing Enter would not do what it says. It is drawn again when the keyboard comes back. An Enter meant for
  a dialog must not be able to open a link.
  **Accepted exception, one frame:** a toast appearing in the same frame as the offer still shows it for that frame,
  with the next frame refusing and correcting. The test that the offer and Enter agree in every state does not cover
  that frame; a test of its own does.
- **`R82.17` — amends `R82.5`: a link is never opened by its tag alone. The address is always shown, and Enter opens
  it** (orchestrator, 2026-12-31). `R82.5` let a link open in one step when its text was its address, and the code
  compared the bytes in the cells. The program chooses those bytes, and what the user can see is not the same thing.
  The review of the branch got each of these to open a misleading address with no question:
  - **Hidden text.** `https://bank.example`, then `@evil.example/` concealed or in the colour of its background, opens
    `https://bank.example@evil.example/`.
  - **A look-alike letter.** `paypal` with a Cyrillic `а` opens the other host.
  - **A hidden row.** The second row of a wrapped link is folded away or under the footer of hints mode, and ends in
    `@evil.example/`.

  Terminal output is untrusted input, and `freminal-trust-boundary` names opening a URL as a dangerous action. Finding
  every way to hide text instead is a list with no end: an image drawn over a link is one more that nobody has tested.
  The price is one key for each link, the same bargain as the consent prompts. **Before proposing that links open in
  one step again, answer all of the cases above.**

### Task 82 subtasks

In order. 82.3, 82.4 and 82.5 may share a commit if the dead-code lint requires it. Hints are a third
`PaneSurface`, beside the search bar and command history, and follow the same rules for who has the keyboard.

**Every subtask** leaves these green, has each test proved by breaking the code it covers, and leaves files
outside its scope alone. An implementer who needs another file, or finds a choice this section does not make,
stops and reports. It does not commit or start the next subtask.

```text
cargo xtask test
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo machete
cargo xtask check-docs
```

| #      | Deliverable                                            | Status   |
| ------ | ------------------------------------------------------ | -------- |
| 82.1   | Detectors for the new kinds                            | Done     |
| 82.2   | Targets from a snapshot, and what they cost            | Done     |
| 82.3   | Tags, typed keys and following the text                | Done     |
| 82.4   | The surface: labels, footer, keyboard                  | Done     |
| 82.5   | The action, its shortcut, copy and open                | Done     |
| 82.C2  | A mode that output cannot close, and a truthful footer | Done     |
| 82.C3  | The other findings of the first branch review          | Done     |
| 82.C4  | Links whose text only seems to be the address          | Done     |
| 82.C5  | A configured shortcut adds to the default              | Task 281 |
| 82.C6  | The findings of the recheck                            | Done     |
| 82.C7  | A tag on a blank part of a link                        | Done     |
| 82.C8  | The findings of the second review                      | Done     |
| 82.C9  | The findings of the recheck                            | Done     |
| 82.C10 | Clearing the screen in the fuzz target                 | Done     |
| 82.6   | Fuzz target (after Task 269, `R82.8`)                  | Done     |
| 82.7   | Docs, changelog, branch review                         | Done     |

#### 82.1 — Detectors for the new kinds

- **Files:** new `freminal-buffer/src/hint_detect.rs`; one `mod` line in `freminal-buffer/src/lib.rs`.
- **Types:** `HintKind { Ipv6, Ipv4, Hash, Number }`; `HintMatch { kind, byte_start, byte_end }`, half open.
  A private `Detector` holds a kind, `in_run: fn(u8) -> bool`, `max_run_bytes` and
  `accept: fn(&[u8]) -> Option<usize>`, which returns how many bytes from the run's start are the match.
  `DETECTORS` lists them in order of precedence, as `HintKind` does. A new kind is a variant and an entry
  (`R82.2`): the size of the stack buffer is worked out from `DETECTORS`, and no code outside a kind's own
  entry names that kind.
- **Functions:** `find_hints_bytes(&[u8]) -> Vec<HintMatch>`, a call of
  `find_hints_with(len, byte_at: impl FnMut(usize) -> u8)`. The second is public so that a test or a fuzz
  target can count the reads. `MAX_READS_PER_BYTE` is 2 for each detector: once to split
  the text, once to copy a run. (It was 4 in the first contract, too loose to notice an extra read.)
- **Method:** each detector splits the text once into the longest runs of its own bytes, trims `.` from both
  ends of a run, skips a run over `max_run_bytes` without looking inside it, and otherwise copies it to a
  buffer on the stack for `accept`. A run is never shortened to fit. Matches come out ascending and do not
  overlap: where two overlap, the detector listed first wins, by one merge of two sorted lists.
- **Runs.** A word byte is an ASCII letter, a digit or `_`. Every byte above `0x7f` ends a run, so that a frame
  or quotation mark beside a match does not hide it. The limit is on the trimmed run.

  | Kind   | Bytes of a run            | Accepted when                                               | Limit |
  | ------ | ------------------------- | ----------------------------------------------------------- | ----- |
  | Ipv6   | word bytes, `.`, `:`, `%` | see below                                                   | 62    |
  | Ipv4   | word bytes, `.`           | `Ipv4Addr` parses it                                        | 15    |
  | Hash   | word bytes, `.`           | 7 to 64 hex digits of one case, at least a letter and digit | 64    |
  | Number | word bytes, `.`           | 4 to 64 digits and nothing else                             | 64    |

  For Ipv6, one trailing `:` that is not part of `::` is dropped (`from fe80::1: icmp_seq`). A zone after `%`
  is 1 to 15 word bytes or `.` and stays part of the match, because the address does not work without it.
  `Ipv6Addr` parses the rest, which also has to hold a digit, so that `a::b` in source code is not an address.
  The longest address with a zone is 61 bytes; the limit has one more for that trailing `:`.
- **Constants:** `MIN_HASH_BYTES`, `MAX_HASH_BYTES`, `MIN_NUMBER_BYTES`, `MAX_NUMBER_BYTES`, `MAX_IPV4_BYTES`,
  `MAX_IPV6_BYTES`, `MAX_IPV6_ZONE_BYTES`, each with its reason.
- **Tests:** each kind accepted and refused; each limit exactly met and one byte over, with nothing shorter
  reported; each precedence; text around a match (`pid=12345,` `127.0.0.1:8080` `[::1]:8080` `(abc1234)`
  `│abc1234│`). The reads are counted for at least: one run of 1 MB, single-byte runs, a run of dots, digits
  then dots, `:` and `%` alone, and matches packed as close as they can be. A count at two lengths shows that
  it is linear. The search takes the list of detectors as an argument inside the module, and a test runs it
  with a kind of detector that is not registered, to show that adding one needs no other change.
- **Known misses, stated in the module's documentation:** an abbreviated hash with no letter is a number, and
  one with no digit is not found; nor is an IPv6 address with no decimal digit, such as `dead::beef`.
- **Accepted:** each kind splits the text by its own bytes, so a run that one kind refuses can hold a match of
  another. `2001:db8:::` is no address, and the number `2001` in it is reported.
- **Limit of the registry:** a run ends at a blank and at every byte above `0x7f`. File paths that hold either would
  need more than a new entry.

#### 82.2 — Targets from a snapshot, and what they cost

- **Files:** new `freminal-terminal-emulator/src/hints/`; its `mod` line; `benches/buffer_benches.rs` there.
- **Types:** `HintTarget { kind, content, shown, cells }`. `HintTargetKind` is `Link` or
  `Detected(HintKind)`. Whether a link's text is its address stays private (`R82.17`).
  `HintContent` is `Address(Arc<Url>)` or `Text(String)`: an address is never copied per target, because
  20,000 links of 8 KB would then need 160 MB. `shown` is the text on screen. `cells` is one
  `HintCells { row: RowNumber, columns: Range<usize> }` for each row, in order. `HintPresence` is `Shown` or
  `Gone`.
- **Functions:** `find_hints(&TerminalSnapshot) -> HintTargets { targets, search }`, with `targets` from the top
  down. `HintSearch` is `Complete`, or `Incomplete` when a limit below, or the rule of one target for each
  cell, left something out. And `presences(targets, &TerminalSnapshot) -> Vec<HintPresence>`, which is `Shown`
  only for a target whose every cell is in the window with the same text and the same link. It takes all the
  targets at once so that they share one limit on addresses.
- **Lines:** rows are joined by `row_joins`, with a blank between them where `wrap_gap_joins` says that they do
  not meet. The window is every row the snapshot holds, extra fold rows included.
- **Text sizing blocks:** `visible_chars` holds the block's text at its top left cell and a blank on its other
  rows. One cell can therefore hold a target and other text, so two private fields say where `shown` starts in
  the text of the cells and how long that text is, and `presences` compares both. It stops reading a target as
  soon as its cells hold more text than they did. A cell belongs to one target: a later match
  that shares a cell with an earlier one is left out.
- **Links:** neighbouring cells of one line with the same link are one target, whatever their colours. Links are
  compared by `Arc::ptr_eq` before `==`, which reads the whole address when they are equal. A link whose text is
  all blank is no target: there is nothing on screen to label, and the lower rows of a tall linked block would
  each be one. A detected match
  that shares a cell with a link is dropped; that is not a loss, so it does not make the search `Incomplete`.
- **Edges (`R82.12`):** when the first row continues a line above the window, or `join_below_window` says that the
  last row continues below it, a target is dropped if there is no blank between it and that edge. Touching the
  edge is not the test, because trimming hides it: `fe80::1:` at the edge gives `fe80::1`, and `:2` may be
  below. A link whose text differs from its address is kept, since its address is whole. Dropping a target
  here does not make the search `Incomplete`: the user documentation explains it.
- **Limits on bytes, links included:** a line with a row over `MAX_ROW_SCAN_BYTES`, or over
  `MAX_WRAPPED_LINE_SCAN_BYTES` in all, has no targets. `MAX_HINT_SCAN_BYTES` (262,144) covers the window:
  lines are searched from the bottom up, and the first that does not fit ends the search. An ASCII window of
  400 by 100 is 40,000 bytes. Links are included because one cell can hold a block with 4,096 bytes of text:
  without the limit, the text of links alone could reach 160 MB. A line's size is found from the lengths of
  its texts, without reading them.
- **Limit on addresses read:** `MAX_HINT_ADDRESS_BYTES` (8 MiB) covers the equal addresses, held as separate copies,
  that one call compares. A program that sends an 8 KB address again for each of 40,000 cells would otherwise
  have 328 MB read, by `find_hints` and again by `presences` for each new snapshot. Past the limit `find_hints`
  ends the search, and `presences` says `Gone`. A 200-byte address sent again for each cell of a 400 by 100
  window is within it. The pair of copies found equal last is remembered
  (82.C8, 82.C9), so a new copy under a target is read once.
- **Limit on the count (`R82.13`):** `MAX_HINT_TARGETS` (4,096) covers the window, links included. The targets
  nearest the bottom are kept, and the search ends once there is one more than that. No more than that are
  built, however many a line has. It is above the 676 tags
  for two reasons: targets in a fold are dropped later and must not use up the tags, and a 200 by 50 window
  packed with four-digit numbers holds 2,000, which the footer can still count exactly.
- **Tests:** wide characters, clusters, text sizing blocks, double-width rows, wraps with and without a gap,
  scrollback, extra fold rows and the alternate screen; both edges, with a trimmed match at each; each limit
  and one over, with `search` asserted on both sides; which targets the limit on the count keeps; `presences`
  after scrolling, eviction, an overwrite and a change of link under the same text.
- **Measure:** `bench_hint_targets` with `prose`, `dense_targets`, `dense_links`, `one_link_resent` (one long
  address sent again for each cell, so that every comparison reads it) and `over_limit`, at 200x50 and
  400x100, with callgrind counts. **Gate (`R82.1`):** the results go to the orchestrator before 82.3 starts if
  the worst case would not fit in a frame.

- **Result: the gate is met.** Milliseconds and millions of instructions for one call, on a machine that other
  lanes were loading (load average 27 to 51 on 32 cores). The first version took about 17 ms for
  `one_link_resent` at 400x100, which is why addresses have a limit.

  | Case                           | 200x50 ms | 200x50 M | 400x100 ms | 400x100 M |
  | ------------------------------ | --------- | -------- | ---------- | --------- |
  | `prose`                        | 0.05      | 1.3      | 0.10       | 2.6       |
  | `dense_targets`                | 0.46      | 7.9      | 1.14       | 26.3      |
  | `dense_links`                  | 0.54      | 9.4      | 1.40       | 25.7      |
  | `one_link_resent`              | 0.28      | 7.5      | 1.12       | 22.6      |
  | `one_link_resent_within_limit` | 0.25      | 6.1      | 1.10       | 19.2      |
  | `over_limit`                   | 3.47      | 95.8     | 3.34       | 95.8      |
  | `presence_676`                 | 0.08      | 2.8      | 0.14       | 5.2       |
  | `presence_resent`              | 0.15      | 3.2      | 0.37       | 9.0       |

#### 82.C1 — The rule for the head of a wrap is written twice

- **Found:** 82.2. `wrapped_head` and the gap before a wrap are worked out in `freminal/src/gui/selection_unit.rs`
  and again in `freminal-terminal-emulator/src/hints/mod.rs`.
- **Impact:** a change to one would make a double click and a hint disagree about where a wrapped word ends.
- **Fix:** one function over a snapshot in `freminal-terminal-emulator`, used by both; no change of behaviour. The
  tests of both callers stay as they are.
- **Done** in its own commit, before 82.3: `TerminalSnapshot::joins_over_wrap`.

#### 82.3 — Tags, typed keys and following the text

- **Files:** new `freminal/src/gui/hints/`; the `mod` line in `gui/mod.rs`. `ViewState` gets its field in 82.4.
- **Tags:** `HintTag`, two letters. `TAG_LETTERS` is the 26 letters, home row first. Tags go to the targets from
  the last one up. Of `n` targets, tags use only the first `ceil(sqrt(n))` letters, so up to 81 targets need
  the home row alone. `MAX_HINT_TAGS` is 676. The rest are counted.
- **State:** `HintsState::open(HintTargets, &TerminalSnapshot, may_label)`, where `may_label` answers for each target
  whether it can have a tag (82.4 refuses those in a fold; they are not counted as having none). It holds the
  tagged targets, the count without a tag, `HintSearch`, the first letter typed, the stage, the reason of the
  last refusal, and the screen and reflow generation it opened on.
- **Stages:** `Choosing`, or `Confirming`, which holds the address itself. Confirming is about that address and no
  longer about the screen, so nothing on the screen ends it. Escape in either stage closes the mode.
- **Keys:** `HintInput` is a key, which is a letter with its Shift state, `Backspace`, `Enter` or `Escape`, and
  whether it is a first press or a repeat. A repeat does nothing, so that holding `a` does not pick `aa`.
  `HintEffect` is `Stay`, `Close`, `Copy(String)` or `Open(String)`; the last two close the mode. A letter that
  fits no tag does nothing. If every tag with the typed first letter disappears, that letter stays typed: the
  next one must not be taken for a first letter. Backspace takes the first letter back. One function maps Shift
  to copy or open (`R82.4`). Shift on something that is not a link copies it. Shift on a link that
  `classify_link` refuses keeps the mode open, clears the typed letter and holds the reason until the next key.
- **Following:** `follow(&TerminalSnapshot)` applies `R82.3`, as amended by `R82.15`, while `Choosing`. It does no work while
  the text, the tags and the place of the window are the ones it last looked at; the text alone is not enough,
  because a link can change under the same text and the window can scroll over rows that read the same. Any newer
  reflow generation takes every tag, although some only move rows.
- **Tests:** all without drawing, and every rule above from both sides.
- The dead-code lint rejects this file until 82.4 and 82.5 use it, so it is committed with them.

#### 82.4 — The surface

- **Files:** `hints/`; `view_state.rs`; `window_overlay.rs`; `terminal/widget.rs`; `chrome_damage.rs`;
  `app_impl.rs`; `live_window.rs`; the tests in other files that list every `PaneSurface`.
- **Opening:** `ViewState` holds `HintsMode`: `Closed`, `Opening` or `Open(Box<HintsState>)`.
  `PaneSurface::Hints.open(view)` sets `Opening`, which has the keyboard already. The first `show` of the pane
  after that has the snapshot and its `FoldLayout`, and searches then. A target gets a tag when one of its rows
  is on the screen; its label goes on the first such row.
- **Where:** in `TerminalWidget::show`, as the search bar, because that is where the layout and the cell size are.
  The parameter that says what the search bar may do with the keyboard becomes one value that says it for both
  surfaces. `PaneShowOutcome` gains the address to open, and `app_impl.rs` opens it, so that `Live` can record it.
  A copy uses `copy_text` and the notice that Copy URL uses.
- **Labels:** the tag in the chrome's fixed-width font, no taller than a cell, on an opaque fill with a contrast
  that every theme gives. A double-width row doubles the column. A label stays inside the terminal's rectangle.
  Once a first letter is typed, only the tags that start with it are drawn. While confirming, none is drawn.
- **Footer,** in words, at the bottom of the pane, or at the top if it would cover fewer tags there. The side is
  chosen when the footer is first drawn and then kept, so that it does not jump while a tag is typed:
  - how to copy, open and leave; or that nothing on the screen can be picked;
  - the first letter, once typed; the last refusal, in words;
  - after a `Complete` search, how many have no tag, if any; after an `Incomplete` one, that the screen holds more
    than was searched, with no number that could be read as a total;
  - while confirming, the address, and that Enter opens it and Escape leaves.
- **The address to confirm** is text that a program chose, shown so that the user can judge it:
  - every character that is not printable ASCII is shown percent-encoded, which is how RFC 3987 writes such an
    address as a URI. So a character that reverses the text cannot disguise it, and a letter that only looks Latin
    does not pass for one.
  - what says where it goes is never cut: the authority of `http`, `https` and `ftp`, and everything before `?` or
    `#` for `mailto` and `file`. Otherwise `https://bank.example:aaaa…@evil.example` would show the wrong host. A
    link for which that part is over `MAX_CONFIRM_TARGET_BYTES` (512) is refused, with its own reason. What
    follows it may be cut at the end, and what is cut is counted. Openers skip any number of slashes and
    backslashes before the authority, so the authority starts after all of them.
  - Enter opens only an address that an earlier frame showed in full. One frame can hold both the letter that asks
    and an Enter typed for something else, and a pane can be too small for the question. A pane that is too small
    says so instead of asking, and Enter then does nothing.
  - An address that something is drawn over was not shown in full. A program can raise a toast with words of its own,
    and the pane's search bar can be on the same side. If the question is covered, it moves to the other side of the
    pane; if it is covered on both, Enter does nothing until it is clear, and the footer says so (`R82.16`).
- **Input:** one function turns the frame's events into `HintInput`s. A letter comes from a text event. Its Shift
  state and whether it is a repeat come from the key press just before it; text with no key press before it was
  carried over from an earlier frame, and is a first press without Shift. A letter that is not ASCII is replaced
  by the letter at the key's physical position, if it has one. A chord types nothing. The events are taken out of
  the frame, so that egui does not move its focus with them.
- **Leaving:** a press of any mouse button on the pane, a turn of the wheel over it, or the pane losing the focus.
  That press or turn does nothing else. Effects that end the mode are carried out only while the surface has the
  keyboard.
- **Damage:** full while open, as command history: BOUNDABLE-WITH-WORK, since the labels' rectangles are not
  recorded. `OpenPopup::Hints(PaneId)` makes the frame that closes it present what it erases. No cost while closed.
- **Tests:** the events to inputs, with Caps Lock, a non-Latin layout, a carried letter, a chord and a held key; the
  footer's words in every state; the address with a reversing character, a look-alike letter and a long user name;
  the limit and one over. Through `live_window.rs`: label positions with folds, double-width rows and scrollback;
  what leaves the mode; no key reaches the program or a broadcast pane, in the opening frame, the closing frame, or
  when held; the cases that `live_window.rs` runs for every surface also run for hints.

#### 82.5 — The action, its shortcut, copy and open

- **Files:** `freminal-common/src/keybindings.rs`; `actions.rs`; `action_applicability.rs`;
  `keyboard_handoff.rs`; `command_palette.rs` (tests); `live_window.rs`; `config_example.toml`; `app_impl.rs`
  for the copy notice.
- **Change:** Ctrl+Shift+E (Cmd+Shift+E on macOS); the arm that opens the surface; `Applies` whenever the focused
  pane exists; `MayMove`. The action leaves the shared "does nothing yet" arms and their three tests, and the
  published description says what it does. Opening goes only through `link_open`.
- **Typed ahead:** a tag typed in the same slow frame as the shortcut picks its target (`R82.9`), and none of it
  reaches the program. Shift is not carried out of that frame, so a link typed ahead is copied and never
  opened.
- **Tests:** two go from key presses to the effect, one with a config file through the production loader and one
  through the palette with nothing bound. Each ends at the clipboard and at the open request, which the test
  captures so that no browser starts, and **asserts that the program in the pane received nothing.**

#### 82.C2 — A mode that output cannot close, and a truthful footer

- **Found:** `Q82.9`, and the orchestrator's reading of the report on 82.5. **Impact:** a key typed for a tag could
  reach the shell; the footer offered an Enter that did nothing.
- **Scope:** `freminal/src/gui/hints/`. **Scheduled:** before 82.7.
- **Change:** `R82.15` and `R82.16`. What the footer says stays true as the screen changes: one that opened with
  nothing to pick does not claim that nothing can be picked now, and once the tags have gone it gives no count of
  targets without one.
- **Tests:** for each of the last tag going, a reflow and a change of screen: typed letters, Enter included, reach
  no program, nothing is copied, and Escape still leaves. In every state of the question, whether the footer offers
  Enter and whether Enter opens agree.

#### 82.C3 — The other findings of the first branch review

- **Found:** the review of `91ddb587..97d2e9fd`, R2 to R10. **Scheduled:** before 82.7 is committed.
- **R2.** A link typed before any tag was drawn opened. Until a frame has drawn the tags, Shift copies.
- **R3.** A `file:` link that is refused only by the check of the file itself closed the mode and said nothing. The
  user is told, without that check moving to the GUI thread.
- **R4.** No test covered the line of `app_impl.rs` that opens a link. `App` and `Live` handle what a pane asks for in
  one shared function, and tests replace the opener.
- **R5.** The count of targets without a tag went stale. It goes with the first change on the screen.
- **R6.** A mode asked for in a pane that then left the screen opened when the pane came back. It is dropped.
- **R7, R8.** The documentation names the main Enter key, the limits on a search, the hashes and addresses that are not
  found, and the longest address that can be confirmed. **R9, R10.** Out-of-date text here, and a badly wrapped comment.
- **What tests still do not reach:** no test runs `App::update`, so removing its call of the shared function
  (`handle_pane_requests`) fails none. The same is true of every other call made there. Hands-on steps 2 to 4 cover it.
- **Accepted:** if the window is closed before a link fails to open, the toast is lost. The log has the failure.

#### 82.C4 — Links whose text only seems to be the address

- **Found:** the same review, R1, **blocking.** `R82.5` lets a link open at once when its text is its address, and the
  code compares the bytes in the cells. What the user sees can differ: text that is concealed, or in the colour of its
  background; a look-alike letter; a row that is folded away or under the footer. Each then opened
  `https://bank.example@evil.example/` or the like with no question. Plain text is enough, since detected URLs are
  treated the same.
- **Fix (`R82.17`):** every link is asked about. There is one path, through the confirmation of 82.5, so its rules for
  showing an address are in one place. Whether the text is the address is no longer part of what `find_hints` returns,
  so nothing can decide on it.

#### 82.C5 — A configured shortcut adds to the default instead of replacing it

- **Found:** writing the documentation in 82.7. **Not hints mode's:** every action did it. **Fixed by Task 281** (PR #800;
  it was `FUTURE_PLANS.md` B.147), which also found that the Settings window showed a combination as bound when another
  action had won it. The user documentation of hints mode says only what is true before and after that change.

#### 82.C6 — The findings of the recheck

- **Found:** a recheck by the same reviewer of `97d2e9fd..21206b16`, because 82.C3 and 82.C4 came after the first review
  and the second covers only the fuzz target. R1 to R10 are closed; it reran its own cases for R1, R2, R3, R4 and R6.
- **R11.** "Link not opened" could be said long after the link had opened: the launcher may run the browser itself, and
  returns a failure when that crashes later. A failure of the launcher is told only within 5 seconds of asking it.
  **Accepted:** one that takes longer to fail is only logged.
- **R12.** No test covered the wake that shows a late failure. **R13.** The failure was shown in every window; it is
  shown in the one that asked. **R14.** Out-of-date text in `link_open.rs`, 82.2 and 82.5. **R15.** The limit of 512
  counts the address as it is shown, and the documentation says so.

#### 82.C7 — A tag on a blank part of a link

- **Found:** building 82.6. **Scheduled:** with it. The cells of a link can begin or end with blanks: `OSC 8` around
  padded text, or the lower rows of a text sizing block that wrapped. Its tag was then on the blank, which can be under
  other text.
- **Fix:** a link's target begins and ends with text. Blanks inside it stay, and picking it gives what it gave. A regression
  test for each case, and an oracle in `hint_targets`.
- **Accepted:** one link over wrapped blocks can have two tags. Both give its address.

#### 82.C8 — The findings of the second review

- **Found:** the second review, of `abdc1977` and `39297081` only (82.C6, 82.C7 and 82.6). R16 to R23.
- **R16, a fault of 82.2 that users can meet.** A detected URL is a new copy each time its row is searched again.
  `presences` compared the copy with the address it held once for each cell, so the cost was the square of the URL's
  length, and past the limit on address bytes the answer was `Gone`. One plain URL of 3,019 characters lost its tag with
  the next output, and so did one of nine of 1,019. **Fix:** a copy already found equal is known by its
  pointer (as 82.C9 left it).
- **R17.** The target reached that case and excused it: its rule for when the limit can be met also took every cell to
  hold its own copy. It counts the copies that are on the screen. The claim that no input reaches the limit was wrong.
- **R18.** The seeds for the limits on a window and a line met the limit on a row first. **R19.** No oracle saw a target
  that was missing, or checked what `HintSearch` says. **R20.** No scaling shape has a link with many blanks at an end.
- **R21.** No test showed a late failure on the pane that asked when another pane is handled. **R22.** No input sent a link
  with an `id`. **R23.** `frame_wake` is not about links, and has a module of its own.
- **Every planted fault that nothing in the fuzz crate caught** is run again. Each is caught there, or the target names the
  production test that catches it.
- **Done.** `find_hints` had the same pattern for two copies that take turns, and is fixed with it. Eleven faults that
  nothing had caught, or only an oracle, were run again, each by itself: nine are caught by a seed or the scaling test.
  The limit on address bytes switched off, and `presences` reading past the length a target had, are caught by production
  tests only (`one_comparison_over_the_address_limit_ends_the_search`, `a_target_whose_cells_grew_is_not_read_to_the_end`).
- **Not asked by the oracles, and said so in the target:** hashes, IPv6 addresses and detected URLs that are missing, and
  `Incomplete` said without a reason.

#### 82.C9 — The findings of the recheck

- **Found:** the recheck of 82.C8 (`27cd31b0..64627a53`), which closed R16 to R23. R24 to R29.
- **R24. Nine bytes of input timed the target out** (limit 25 s): text sizing blocks between margins a few columns apart.
  The cost is the emulator's own (`FUTURE_PLANS.md` B.146). Once margins are set, a byte counts three times toward the
  size of an input, and each row a block can scroll ten bytes more. The slowest inputs between margins went from 76 s to 3.5 s.
- **R25. The fix of R16 made hostile screens up to 4.9 times slower.** It kept a set of pairs. It keeps the last pair, which
  covers the cases a real screen has; three copies that take turns are read at every change again. Median of three alternating passes, in microseconds, at a load average of 3 to 22:

  | Case at 400x100                | Before 82.C8 | 82.C8 | Now   |
  | ------------------------------ | ------------ | ----- | ----- |
  | `presence_resent`              | 346          | 1,574 | 367   |
  | `one_link_resent_within_limit` | 1,044        | 2,303 | 958   |
  | `one_link_resent`              | 1,417        | 1,679 | 1,326 |

  The other cases are within 7%, but for one reading of `dense_links` at 21%. Three more alternating passes put it within
  2% at both sizes (load average 5 to 13).
- **R26.** Nothing in the fuzz crate noticed a target whose text had moved past its edges, or a pair known by one copy
  only. Seeds for each. **R27.** The target claimed more than its oracle asks. **R28.** The oracle could count less than
  `presences` reads, and call a right answer wrong. **R29.** The work figures were measured again.

#### 82.C10 — Clearing the screen in the fuzz target

- **Found:** the recheck of 82.C9, which closed R24 to R29. R30. Twelve bytes of input took 20.5 s of the 25 s allowed, by
  asking for the alternate screen 8,000 times. R31 was a claim in 82.C9 that was too wide, now corrected there.
- **Fix:** of every kind of output the target can send, the costly ones are erasing the display and `?1049h`, with a
  background colour set (the slowest took 40.6 s). Each counts one byte more for every 100 cells of the grid. Of about
  1,200 inputs built to be slow, none takes over 2 s. The emulator's own cost is `FUTURE_PLANS.md` B.149.
- **No fourth review:** the change is to the fuzz target's input format only. The task lead read it.

#### 82.6 — Fuzz target

- **Files:** `fuzz/`; `xtask/src/fuzz/` for the registration of a counted target and a dictionary. Nothing outside those: a
  need for a new production API stops the subtask.
- **Target `hint_targets`,** repeat-count kind, counted, without the GUI crate. An input is a grid and steps. Each step
  sends text, links and control sequences, scrolls or resizes, and takes a snapshot. `find_hints` runs on each, and
  `presences` of the targets found first runs on every later one.
- **Asserted after every step,** against a plain second reading of the snapshot:
  - targets come from the top down, lie in the window, share no cell, and are at most `MAX_HINT_TARGETS`;
  - `shown` is exactly the text of the cells. A detected target is what its kind says (the addresses parse with
    `std::net`) and no cell of it has a link; each cell of a link has the link whose address picking it gives;
  - every target is `Shown` on the snapshot it came from. Later, `Shown` is never said of other text or another link,
    and `Gone` is never said of a target that is still there, unless the limit on address bytes can have been met;
  - a target that may go on past the top or bottom of the window is not found (`R82.12`);
  - the counted work of each call is at most a fixed amount plus a multiple of what it reads.
- **Scaling:** `find_hints` and `presences` join `fuzz/tests/scaling/` over every shape there, with new shapes for what
  the detectors look for: digits, dots, colons and hexadecimal letters, many short targets, and a mix.
- **Not covered, and says so.** The counter does not see inside the precompiled standard library, so it misses the
  comparing of long addresses that are sent again for every cell, the costliest case found in 82.2. The target's module
  comment names the tests that guard it, in `freminal-terminal-emulator/src/hints/tests.rs`:
  `equal_copies_of_an_address_are_read_up_to_the_limit`, `one_comparison_over_the_address_limit_ends_the_search`,
  `the_address_limit_covers_all_lines_of_a_call`, `a_target_is_shown_up_to_the_address_limit` and
  `the_targets_of_one_call_share_the_address_limit`.
- **Seeds:** one for each kind and edge. A test runs each through the target's own decoder and asserts the targets that
  its name says; one that is meant to be refused is listed with its error.
- **Recorded in the Done note:** a run's time, exec/s, `cov` and `ft`; and the largest sizes it reached (bytes of a line
  and of a window, targets, cells of one target), because a covered line does not show that a cost was exercised.

- **Done,** with 82.C8 to 82.C10. Run of 601 s in the default sandbox, from the seeds: 20,932 executions at 34/s (load
  average 2 to 6), `cov` 13,817, `ft` 58,122, slowest input 1.2 s, no finding. **No production fault was found by
  fuzzing.** 82.C7 was seen while writing a seed; the long URL of 82.C8 was found by the reviewer, in a case the target
  had excused. The sizes and the work below are the largest over this run and the one before it.
  - **Largest sizes reached,** in bytes that are searched: 8,174 in a row (limit 8,192), 65,400 in a line (65,536), 261,608
    in a window (262,144), and 4,096 targets (4,096). An earlier figure of 580,905 for a window counted text that the limit
    on a row keeps from being searched.
  - **Comparing addresses is hardly exercised:** at most 12,116 bytes in a call, of 8 MiB. Whether an input can reach that
    limit is not known. The production tests that the target names hold it.
  - **Work:** `find_hints` is held to 20,000 + 200 for each item and `presences` to 10,000 + 20; the closest measured
    calls are at 44% and 50% of that. The scaling test uses the same bounds, and a planted quadratic trips both.
  - **Breaks:** `presences` ignoring the link, two targets in one cell, columns off by one, and the cut-off rule removed are
    each found by an oracle and by a seed. The first two needed a seed that was not there at first. A detector that
    re-reads its run passed every seed, and is found by the scaling test and by a time-out of the target.
  - **Accepted:** `presences` reads a row from its first column for each target on it. Hints mode follows at most 676
    targets, and only when the text has changed.
  - **Nightly:** 3 minutes, from the 28 of `terminal_state`.

#### 82.7 — Docs, changelog, branch review

- **Files:** `docs/`, `changelog.d/hints-mode.toml`, this section.
- **Change:** user documentation, with `R82.12` stated; the changelog entry; hands-on steps for the maintainer;
  `ci`, `check-windows`, `check-macos`, `site-data`, `changelog check`; Callgrind on the code that runs while the
  mode is closed.
- **Two reviews, by plan** (orchestrator): 82.7 starts before Task 269 merges. The first covers the whole branch
  without 82.6. The second covers the fuzz target alone, and says so.
- **Callgrind, with hints mode closed.** Instructions per headless frame of the terminal widget, release build, an
  uncommitted probe on both sides, two runs each that agree within 0.5%. `91ddb587` against `1cd7c42e`. The machine was
  busy with other lanes, which does not move these counts.

  | Frame                 | Before  | After   | Change |
  | --------------------- | ------- | ------- | ------ |
  | Nothing changed       | 29,985  | 30,412  | +1.4%  |
  | One line rewritten    | 208,121 | 209,204 | +0.5%  |
  | A new line scrolls in | 102,316 | 102,827 | +0.5%  |
  | Snapshot only         | 22,238  | 22,712  | +2.1%  |

  **The last row is over the 2% that needs an explanation, and it is not freminal's.** No function of freminal's costs
  more; 427 of the 474 are in `memcpy`, where a `realloc` of glibc's moves its block in about every second frame
  instead of growing it in place. With glibc held to one arena (`glibc.malloc.arena_max=1`) the two builds give 22,196
  and 22,198. `Cell` and `Row` did not change. The first row is not zero, so part of the allowance is spent already for
  anything later that adds to it.

### Task 82 hands-on steps

**No one has seen any of this on screen yet.** It is known from tests that draw frames without a window. For the
maintainer's validation run of v0.14.0. All of it is new.

**Setup.** Paste both lines at once. The `clear` takes the command itself off the screen:

```sh
clear; printf 'https://example.com/a 192.0.2.7 fe80::1 deadbeef1 12345\n'; \
  printf '\033]8;;https://example.com/hidden\033\\a link with other text\033]8;;\033\\\n'
```

1. **Look.** _Do:_ press `Ctrl+Shift+E`, over a light theme and over a dark one. _Expect:_ a tag on each of the six
   targets (the prompt may add more), each on the first cell of its target, none taller than a row, all easy to read,
   and a footer that hides none of them.
2. **Copy.** _Do:_ type the tag on `192.0.2.7`, then paste. _Expect:_ a "Copied to clipboard" notice, the address at the
   prompt, and nothing of the tag there.
3. **Open.** _Do:_ enter the mode and type the tag of the first link with Shift on the second letter. _Expect:_ the
   footer shows `https://example.com/a`, and the browser opens it only after Enter. **One key more than you may expect:
   see `R82.17`.** Do it again and press Escape: nothing opens.
4. **An address you cannot see.** _Do:_ the same with "a link with other text". _Expect:_ the footer shows
   `https://example.com/hidden`. Then print `printf 'https://bank.example\033[8m@evil.example/\033[0m\n'` and pick that
   link. _Expect:_ the footer shows all of it, with `@evil.example/`.
5. **Output while it is open.** _Do:_ run `sleep 5; clear`, enter the mode before the screen clears, type one letter,
   wait, and type more letters and Enter. _Expect:_ the tags go, the footer says that nothing is left to pick, and the
   shell gets none of it. Escape leaves. **This is `R82.15`, which is yours to reverse.**
6. **Leave.** _Do:_ enter the mode and click in the pane; again, and turn the wheel; again, and focus another pane.
   _Expect:_ each leaves, and does nothing else on the first two.
7. **The palette.** _Do:_ press `Ctrl+Shift+P`, type `hints`, press Enter and pick a tag. _Expect:_ as in step 2.

---

## Task 83 — Command Palette

Absorbs `FUTURE_PLANS.md` B.2. A configurable binding opens a fuzzy-search palette listing
`KeyAction`s with their current bindings; selecting one executes it. Fixes `260.C2`, `260.C6` and
`260.C8` (see "Task 260 cleanup entries") on the way.

### Task 83 activation pass (2026-12-29)

Read against `f8b0f42b`. Everything here was found by reading; nothing was run.

- **Invoking works as Task 260 left it.** An action pushed onto `win.pending_menu_actions` is applied in the
  same frame, after the consent prompts. `action_applicability` answers for every action.
- **Task 260 allocated the `OpenCommandPalette` variant and not its binding** (`R260.2`, `R260.5`).
  Ctrl+Shift+P is this task's to add. The version has three pre-allocated variants, not all of them
  (`R260.4`).
- **Counts.** Default bindings: 52 before this task, 53 on this branch, 58 with Task 265's five.
  `KeyAction::ALL` stays at 72 here and becomes 77 with Task 265. Whichever branch merges second
  updates the count test.
- **`260.C2` and `260.C6` are open. `260.C8` is already fixed:** `take_shown_close` answers only a
  prompt that has been drawn. Both actions in one frame had no test, so the test is the work
  (`R83.11`).
- **Four actions can never apply while the palette has the keyboard:** Command Palette, Force Close,
  Search Next and Search Previous.
- **The shared list (`select_list.rs`) lacks three things:** ranked matching, rows that cannot be
  chosen, and protection from a held Enter.
- **`WindowOverlay::ALL` is an order of precedence,** highest first, and not just a list:
  `overlay_cover` makes a filterable list yield to every overlay before it. The palette goes last,
  so it yields to all of them, and like the other filterable lists it also yields to a pane's search
  bar and command history.

**Task 260's tripwire fired as designed.**
`actions_without_behaviour_yet_round_trip_and_take_no_key` (`keybindings.rs`) and
`actions_without_behaviour_yet_request_nothing` (`actions.rs`) fail when an action that was allocated
without behaviour gains some, so that nobody half-wires one. This task takes the palette out of both
and leaves Enter Hints Mode and Toggle Ligatures in. Tasks 82 and 80 will see the same failure: finish
the action, then take it out of the two lists.

### Task 83 rulings

By the orchestrator, 2026-12-29.

- **`R83.1`** — the Ctrl+Shift+P binding is this task's to add.
- **`R83.2`** — a ranked matcher of our own, with no new dependency: label prefix, word starts,
  initials, substring, letters in order. **Ties keep the order of `KeyAction::ALL`,** so the same
  keystrokes always choose the same row.
- **`R83.3`** — layouts and presets are not entries. "Load Layout" and "Switch Preset" open their own
  lists. It is an action palette, not a universal finder.
- **`R83.4`** — no history and no frecency in this version. They need storage and a decay rule, which
  is a design question of its own.
- **`R83.5`** — an action that does not apply is greyed in place. It takes no highlight, click or
  Enter, and the arrows skip it. When the best match is greyed nothing is highlighted and Enter does
  nothing: **it never falls through to the next match,** which would act on an entry other than the
  one shown. The four actions above are left out; for Force Close see also `FUTURE_PLANS.md` B.119.
- **`R83.6`** — the palette closes when the focused pane changes. Its rows mean "the focused pane" as
  it was when the palette opened. **Looking the pane up again instead would be the fault, not an
  improvement:** Close Pane would then act on a pane the user did not choose.
- **`R83.7`** — a repeat of a held Enter chooses nothing, in every `select_list` list and in the
  broadcast prompt. Holding Enter on "Load Layout" could otherwise load the first layout and replace
  every tab. It has no changelog entry (`R83.21`).
- **`R83.8`** — whether there is a menu entry follows the comparable overlays. **It came out as
  yes:** Search ("Find...") and both preset lists have one. The layout picker has none, but the
  Layouts menu lists every layout, so what it offers can be found there too.
- **`R83.9`** — `Applies` promises only that an action _may_ do something, and the palette shows that
  answer for every action at once. Rename Tab, Previous Command, Next Command and Fold All are
  corrected here where the condition is local. The rest of the table is audited by reading, and what
  is left is listed in `FUTURE_PLANS.md` B.121 and named in the pull request.
- **`R83.10`** — the files the subtasks need are granted. Ranking and unavailable rows are opt-in, so
  the picker, preset and history tests go unedited. `command_palette.rs` and `match_rank.rs` are
  approved; `match_rank.rs` is folded back if it turns out to be one function with no identity of its
  own.
- **`R83.11`** — `260.C8` is closed by its test, not by reading alone.
- **`R83.12`** — a palette that loses the keyboard closes, for the reason of `R83.6` one level up: visible but
  inert, it would be a whole surface that looks available and does nothing. The typed filter is lost, which
  the user can see and repeat. It gives up its text field before the field is drawn, so it takes none of the
  text or keys of the frame it loses the keyboard in. Tests cover losing the keyboard, not only getting it. The
  layout and preset pickers hide instead and come back; they are not changed here. The Window menu is granted
  for the menu entry (`R83.8`).
- **`R83.13`** (amended the same day) — which of the two states a row is in:
  - **Grey** when the action is inert, silent, **and the state is knowable.**
  - **Available** when it acts, when it explains, **or when its state cannot be determined.**

  A greyed row says "no" and nothing else, and refuses the highlight, the click and Enter, so it is for an action
  with nothing to offer. For a new action, ask: does it have something to say? "Available" has two causes that are
  easy to confuse:
  - _It explains._ Reload Config with no file, and Reset Terminal in a pane whose program has exited, each raise a
    message that says why.
  - _It cannot be known._ Copy with blank text and Paste with an empty clipboard are silent, but the GUI has neither
    the text nor the clipboard to decide by. They are available by necessity.
  - **The Reset Terminal row depends on a setting, and that is not a bug:** with its message turned off in the
    notification settings the action is silent, so the row is greyed. Both settings are tested.
  - _Where it lives:_ in `action_applicability`, as a **third answer** beside `Applies` and `DoesNothing`, for
    an action that would only explain. What `Applies` means does not change. Calling the two `Applies` would
    have changed the Session menu, whose Reload Config entry is greyed with the reason shown on hover. The
    menus go on asking for `Applies`, and the palette also accepts the new answer. A list kept in the palette
    would be a second table to keep in step with the first.
  - A message for Copy and Paste when they find nothing is left to `FUTURE_PLANS.md` B.121.
  - `pane_action_applicability` (`terminal/input.rs`) and its tests are granted for the pane's answers on Previous
    Command, Next Command and Fold All. The dispatch code there is not touched. The list in
    `action_applicability.rs` that declares `PaneDecidedAction` is granted too, and gains those three.
- **`R83.14`** — ten existing tests of the lists pressed Enter twice without letting it go, which egui reports as
  a held key. Each gets the missing release before **every** later Enter, and no assertion changes. Where such a press
  expects nothing to happen, a repeat would now pass whatever the list did, so the check would test nothing.
  - **This does not break the guard in `R83.10`.** That guard is about 83.4: if ranking or unavailable rows need the
    other lists' tests edited, they were not opt-in. 83.3 changes every list on purpose (`R83.7`), so the tests that
    used the old behaviour change with it. For 83.4 the guard stands as written.
  - In the broadcast prompt only Enter ignores repeats. A held Escape still cancels: that costs nothing, and lets
    a user with a stuck key get out.
  - **The danger is on `main` today, found by reading and not tried in a running window:** Enter held on "Switch
    Preset..." opens the list and then chooses from it, so a preset is applied that nobody picked. The hands-on
    checklist has a step for it. Presets are not in a release yet, so there is nothing to say of it in the
    changelog.
- **`R83.21`** — the held-Enter fix has **no changelog entry**. An entry was written for the layout picker, command
  history and the broadcast prompt, then removed: none of the three has a menu entry in a released version, and
  opening one by shortcut normally ends the held Enter's repeats, so a user could hardly have met the fault. A
  shortcut that itself uses Enter might still reach it. **This is from reading, not a test:** the missing entry
  does not prove that nobody could. The code fix stays, for the preset menus and the palette.
- **`R83.15`** — fixed here: a list that opens and closes between two frames held nothing back, so its text and
  Enter also went to the shell. Only the dialogs were sampled as the frame began. It is in scope because this branch
  asserts that one surface has the keyboard, and must not ship a counterexample. Reproduced by test for the palette,
  the preset and layout lists, the Save Layout prompt and the tab rename editor (the group editor never leaked: the tab
  bar reports it as an open popup in the frame it closes, which holds the terminals by itself), and fixed for every
  window overlay by one rule (`FreminalGui::hold_terminals`) that the app and the test harness share. v0.13.4 appears
  to have the fault too: read in that release's code, not run.
  - The closing frame is presented in full.
- **`R83.20`** — only the closing frame is held. As first written, the rule held the frame after it as well, and a
  letter typed in that frame was lost: Escape, then `ab`, gave `b`, where `main` gives `ab`. It had been recorded
  as a cost, "typing arrives in the second frame", which is true for one letter and hides the loss of another. The
  widget's own frame of delay after a menu, a tab bar popup, a tab drag or a pane-border drag is not changed.
  - **The exception is the tab group editor.** It counts as a tab bar popup in the frame it closes, so it keeps the
    delay: close it with a key, then `abc` gives `bc`. Measured, and `main` does the same.
  - Six older tests fail without that delay, and none was edited. The message of commit `90f6d46a` says eight, which
    is wrong: the other two expect nothing to be sent and pass either way. It was left as it is, because correcting
    it would mean rewriting a commit that others already sit on.
- **`R83.23`** — **not** fixed here, but in **Task 266:** a program using the kitty keyboard protocol's event types
  gets the _release_ of the Escape that closed a list, with no press before it (`ESC[27;1:3u`). Enter does the same
  if the program asks for all keys. Measured on this branch and on `main`.
  - `main` does it too for a list that was open a while, and when the search bar or command history closes.
  - Only a list answered in its first frame behaves differently here, and it is an improvement: `main` sent the
    press, which was the leak of `R83.15`, and then the release. Here only the release is sent.
  - It goes there because one fix covers it: remember the keys pressed while the terminal is held back, and drop
    their releases as well as their repeats.
- **`R83.24`** — the tab group editor's lost letter (see `R83.20`) also goes to **Task 266, after `R83.23` or together
  with it, never before.** Its extra frame is what hides the stray release in that editor, so removing the frame
  alone would expose it there. It is the smaller of the two, and so the tempting one to take first.
- **`R83.25`** — a tab left with a list open can lose the first letter typed on return. Was B.127; fixed by
  Task 266 (`266.C4`), with a test of the exact steps.
- **`R83.26`** — the Save Layout prompt lost what was typed after Enter with no name, Tab, or a click elsewhere. Found
  by CodeRabbit on PR #759, reproduced by test (`dev` typed, the name still empty), and fixed: the field takes the
  focus back in every frame, before it reads that frame's text, unless an overlay of higher priority is open.
  - **Not a fault of `KeyboardOwner`.** It held the terminal back, and nothing reached the shell. It settles which
    surface has the keyboard, not whether the text field inside a dialog has egui's focus, so a dialog with a field
    must see to that itself.
  - It dates from 2026-04-20 (`53f78df3`), when asking once was chosen on purpose, so as not to override a click on
    Save or Cancel. Tests cover a click on each. v0.13.4 has the same code: read, not run.
  - _A cost:_ Tab no longer moves to the two buttons. Enter saves and Escape cancels.
- **`R83.27`** — **not** fixed here, but in **Task 267:** a dialog covered by a prompt still answers keys. Ctrl+Enter that
  confirms a paste or a close also confirms a name typed in the Save Layout prompt beneath, Escape cancels both, and
  typing under a prompt with no text field goes into the name. The tab rename and tab group editors do the same.
  - Measured on this branch through the test harness; `main` has the same code, read and not run. **That the save then
    replaces a layout of the same name is also read, not reproduced.**
  - Not `R83.26`, which was one dialog losing its own focus, and not Task 266, which is about keys that get past a
    surface to the shell. Here one key answers two dialogs.
  - Two smaller faults found with it: Escape that closes a menu over the Save Layout prompt also cancels the prompt,
    and text that arrives in the same frame as an Enter with no name is dropped.
- **`R83.28`** — merging Task 265 left **two types named `TerminalHold`**, one from each branch, neither wrong alone:
  held or free in `panes/mod.rs`, and the same with "held for this frame only" in `window_overlay.rs`. The merge had
  no conflict there and nothing misbehaved. The first is deleted and the second used for both, in a pull request of
  its own after #759, so as not to hold up the tasks that waited for this one.
- **`R83.29`** — that change is a rename and a deletion. Task 265's tests changed in their import lines only; a changed
  assertion, setup or expected value would have meant that the types were not interchangeable. One test is new:
  hover focus is held back in the frame an overlay closes, and in that frame only.
- **`R83.30`** — `codecov/patch` failed on that pull request with 94.11% of the changed lines covered, against the
  project's 94.99%. The one line missed is in `App::update`, which no test runs: `FUTURE_PLANS.md` B.126.
- **The palette's test harness drew command history before the terminal,** the reverse of the app. Corrected on its
  own before anything else changed: **no existing test changed its result.** The harness in `window_overlay.rs` draws
  no terminal at all, so its tests say who has the keyboard and nothing about what reaches the shell. Nor can they
  see a third state beside having the keyboard and not having it: **the terminal has the keyboard, though its input
  is blocked.** With a pane's right-click menu open, or a pane border being dragged, `keyboard_owner` names the
  terminal, and it is the pane's own gate in the widget that holds its input back.
- **`R83.17`** — the surfaces `R83.15` does not cover, measured with text and a closing key or click in the first
  frame and once settled. **None has that leak:** the search bar, command history, the right-click menu, the menus,
  the tab bar's popup and a tab drag. For a pane-border drag only the terminal's side was measured, with the
  dragging flag set by hand; no real mouse drag was made.
- **`R83.16`** — **not** fixed here: a key held when a list closes goes on repeating into the shell. Split off as
  **Task 266**, in v0.14.0, because it is on `main`, and its fix changes key handling for every terminal.
  - _Reproduced by test,_ four repeats after the choice: the palette (running Toggle Menu Bar) and the preset list
    each send four Enters. **Command history sends the chosen command and then four Enters, so a command it promises
    only to insert is run.** A quick tap is not affected.
  - _Expected from reading, not reproduced:_ a held Escape leaks the same way. Task 266 reproduces or disproves it.
  - _The fix to make:_ remember the keys pressed while the terminal is held back, and drop their repeats until each
    is released.
  - _The fix not to make, though it looks simpler:_ ignore every repeat whose press the terminal never saw. That
    also drops a key that was already down when the window gained focus, which works today.
  - Until then the hands-on checklist says that holding Enter still reaches the shell.
- **A greyed best match is scrolled into view, without being highlighted** (approved with 83.4), so that the user
  sees why Enter does nothing. Refusing to act is acceptable; refusing and explaining nothing is not.

**Two opposite choices about exhaustiveness, both meant.** `action_applicability` matches every `KeyAction`, so an
action added by another branch does not compile until it says when it applies: there, every branch must answer. The
list of actions the palette leaves out is deliberately not exhaustive, so an action added by another branch appears
in the palette and cannot break its build: there, only the palette must answer. The code comment on the list says
so too.

### Task 83 subtasks

In order. Each ends with the version's three verification commands.

| #    | Deliverable                                                                      | Also verified by                         | Stop if                                 | Status  |
| ---- | -------------------------------------------------------------------------------- | ---------------------------------------- | --------------------------------------- | ------- |
| 83.1 | `260.C2` fixed, `260.C8` tested, B.119 and B.120 written                         | the `C2` test fails on the old code      | the `C8` test fails                     | Done    |
| 83.2 | `260.C6`: menu and action open one name prompt; no timestamp fallback            | `site-data`, `changelog check`           | tests beyond `save_layout_tests` change | Done    |
| 83.3 | A held Enter chooses nothing (`R83.7`)                                           | a test for each list and the prompt      | an existing test relies on a repeat     | Done    |
| 83.4 | `match_rank.rs`; ranking and unavailable rows in `select_list`, opt-in           | the other lists' tests unedited          | one of them needs editing               | Done    |
| 83.5 | The palette, its overlay, action, binding and menu entry; `R83.9` fixes and list | `site-data`; one key does one thing      | `KeyboardOwner` needs a new rule        | Done    |
| 83.6 | User docs, changelog, hands-on fixes, whole-branch review                        | `ci`, `changelog check`, `check-windows` | a fault class that is also on `main`    | Planned |

83.4 and 83.5 share a commit, because the lints refuse code nothing calls. The maintainer's hands-on
build comes after 83.5.

**Fuzzing:** no new target. Nothing a program prints reaches the palette's text or opens it.

### Task 83 hands-on steps

**No one has reported seeing any of this on screen yet** (2026-12-29). Everything below is known from tests that draw
frames without a window, or from reading. For the maintainer's validation run of v0.14.0, on a build of `main`.

"Before" says whether the step would also fail without Task 83, that is on `f8b0f42b` or v0.13.4. _New_ means there was
nothing to try.

**Setup.** Use shell integration and at least one saved layout. Add to `config.toml`, and take it out again afterwards:

```toml
[keybindings]
close_tab = "Ctrl+Alt+W"
rename_tab = "Ctrl+Alt+R"
save_layout = "Ctrl+Alt+S"

[tabs]
confirm_broadcast = true

[presets.hands-on]
dark_theme = "dracula"
light_theme = "dracula"
```

If `[keybindings]` or `[tabs]` is there already, add the lines to it. Layouts saved below are called `zz-83`; delete them
at the end.

1. **Open and look.** _Do:_ press `Ctrl+Shift+P`, press Escape, then choose Window > Command Palette... with the mouse.
   Do it once over a light theme and once over a dark one. _Expect:_ the same centred list both times, the cursor in its
   filter field, each action with its shortcut if it has one, nothing cut off, grey rows readable but plainly grey. After
   Escape nothing of it stays on screen, also over an idle prompt. _Before:_ new.
2. **Find by name.** _Do:_ type `new t`; clear it and type `tab new`; clear it and type `nt`. Press Enter on the last.
   _Expect:_ New Tab is first and highlighted each time. Enter opens one tab, and the shell in neither tab has received
   any of the letters. _Before:_ new.
3. **Greyed actions.** _Do:_ with one tab, open the palette and type `close tab`. Press Enter, then click the row. Open a
   second tab and repeat. _Expect:_ with one tab the row is in view, grey, not highlighted, and neither Enter nor the click
   does anything; the palette stays open. With two tabs it is highlighted and Enter closes the tab. _Before:_ new.
4. **Arrows, wheel and mouse.** _Do:_ with an empty filter hold Down through the whole list, then scroll with the wheel,
   then click a row that is not grey. _Expect:_ the highlight skips grey rows and stays in view, and the click runs the row
   under the pointer. _Before:_ new.
5. **It acts on the pane it was opened over.** _Do:_ split with `Ctrl+Shift+|`, focus the right pane, open the palette and
   run Close Pane. _Expect:_ the right pane closes and the left one has focus. _Before:_ new.
6. **What closes it.** _Do:_ with two panes and two tabs, open it and in turn: click the other pane; press Escape; open it
   again and click the other tab; open it again and open a menu. _Expect:_ the click on the other pane changes nothing, and
   each of the others closes it. _Before:_ new.
7. **When it does not open.** _Do:_ open the search bar (`Ctrl+Shift+F`), press `Ctrl+Shift+P`, close the bar. The same with
   command history (`Ctrl+Shift+M`). _Expect:_ no palette over either, and typing still goes to the bar or the list.
   _Before:_ new.
8. **An action that opens another list.** _Do:_ run Switch Preset from the palette and type `hands` when the list shows.
   Press Escape. The same with Load Layout. _Expect:_ the letters go to the new list only, and none to the shell.
   _Before:_ new.
9. **Over a full-screen program.** _Do:_ in `vim`, in insert mode, open the palette, type `zoom`, press Escape, then type.
   The same over something that redraws all the time, such as `htop`. _Expect:_ vim is still in insert mode and has none of
   `zoom`; the program behind keeps drawing; no trail is left. _Before:_ new.
10. **A held Enter chooses nothing in the list it opens.** _Do:_ open the palette, type `switch preset`, and hold Enter for
    two seconds. The same with `load layout`, and with `toggle broadcast`. _Expect:_ the list or the prompt opens and stays
    open, and nothing in it is chosen. _Before:_ new from the palette. Holding Enter on Pane > Switch Preset... chose a
    preset: from reading.
11. **Typing straight after closing.** _Do:_ open the palette, press Escape and type `echo hi` as fast as you can. The same
    after a preset list and after the Save Layout prompt. _Expect:_ every letter is there, the first one too. _Before:_ it
    worked for the lists and dialogs there were. This checks that Task 83 did not break it, which it had for a while
    (`R83.20`).
12. **A key for Save Layout asks for a name.** _Do:_ press `Ctrl+Alt+S`, type `zz-83`, press Enter. Open it again and click
    Cancel; again, type `zz-83-b` and click Save. _Expect:_ a prompt each time, two layouts in the Layouts menu, and none
    named after a time. _Before:_ **fails:** the key saved at once, as `layout-<number>`. From reading.
13. **The name field keeps the typing.** _Do:_ press `Ctrl+Alt+S`, press Enter with no name, type `dev`. Escape. The same with
    Tab for Enter, and with a click on the terminal behind. _Expect:_ `dev` in the field each time, nothing in the shell.
    _Before:_ **fails:** the name stays empty. Measured by test with the old code, through the key and the palette; from
    reading for the Layouts menu.
14. **Close Tab on the only tab.** _Do:_ with one tab, run `sleep 100` and press `Ctrl+Alt+W`. _Expect:_ nothing at all.
    _Before:_ **fails:** it asked for confirmation, and confirming did nothing. A test fails on the old code.
15. **Rename Tab with no tab bar.** _Do:_ with one tab, so that the bar is hidden, press `Ctrl+Alt+R` and type `abc`.
    _Expect:_ no editor, and `abc` at the prompt. With two tabs the editor opens in the bar. _Before:_ `abc` arrived there
    too, measured by test.

**Known gaps. Not new faults if you meet them:**

- **Fixed since by Task 266,** with its own steps below: a held key going on into the shell, typing in the shortcut's
  frame, a keypad key in a closing frame, a release with no press, and the tab group editor's first letter.
- **Fixed since by Task 267,** also with its own steps: a dialog under a prompt answering the prompt's keys.
- **Also fixed by Task 266:** a tab left with a list open losing the first letter typed on returning to it (was B.127).
- **An action that is not grey may still do nothing**, such as Zoom Reset at the normal size (`FUTURE_PLANS.md` B.121).
- **Save Layout, About and Welcome belong to the application**, so with two windows Save Layout opens in both
  (`FUTURE_PLANS.md` B.120). Also before: from reading.

**Left out on purpose:**

- _The first-frame leak (`R83.15`)._ It needs the shortcut and the answer between two redraws, which a hand cannot time.
  Tests cover it.
- _The gaps above._ There is nothing to confirm until Tasks 266 and 267.
- _macOS and Windows._ `Cmd+Shift+P` is tested as a binding, and the Windows code is compiled and linted. Neither has been
  run.
- _Every action of the list._ The palette runs an action as its menu entry does; the steps try the ones where the palette
  itself matters.
- _Text composed with an input method_ in the filter or name fields (Task 88).

---

## Task 96 — Per-Pane Title Bar

A title bar at the top of each pane of a split tab, showing that pane's title or, without one, the
name of its folder. The titles of inactive panes are invisible without it.

**What it serves, and what it does not.** It identifies a remote session whose shell or program sets a
title, a program that sets its own title, and any pane by its folder. It does **not** show the command a
pane is running. The motivation written at activation named `htop` and `cargo watch`; unless something
sets a title for them, such a pane shows what the shell last set, or its folder. Showing the running
command is a task of its own, `FUTURE_PLANS.md` B.131.

### Task 96 recon, checked against the code

From reading, except where a number is given.

- **Callers of the pane geometry.** The render loop, the sizing of the shown tab, the sizing of hidden
  tabs (Task 158 fixed a first-switch flash there) and the window bench. Two more places **estimate** a
  pane's size when it is spawned: `runtime_layout_spawn_size` (`layout_ops.rs`) and
  `initial_size_for_split` (`tab_spawning.rs`). A split estimate that ignores the bar costs each new pane
  a second resize straight after it starts.
- **A pane too short for the bar.** Taking the bar off such a pane gives a negative height, and
  `pane_grid` answers a negative height with 10 rows. Such a pane must have no bar.
- **Running-command text.** `extract_command_text` (`command_history.rs`) reads it from the visible rows
  and is called only when a command finishes. It cannot see the command of a program on the alternate
  screen. The parser accepts kitty's `cmdline_url` and drops it, and freminal's shell scripts do not send it.
- **Whether a command is running** is `is_open() && executed()`. The `end_row: None` named at activation
  is wrong: an idle prompt has an open block too.
- **`TerminalSnapshot::cwd`** is OSC 7 only. `platform::read_cwd(pid)` blocks and is not used per frame.
- **A title change of the active pane presents the whole window today**, through `TabBarSample`, which is
  compared even when no tab bar is drawn (`96.C2`).

### Task 96 rulings

All by the orchestrator, 2026-12-30.

- **`R96.1`** — a config enum, `never` or `split`, default `split`. No bar on a lone or a zoomed pane: the
  rule the borders follow. The default costs users of splits one row per pane, so it is **flagged to the
  maintainer**, who may veto it at the validation run. The changelog names the default and the way out.
- **`R96.2`** — the bar is one terminal cell high, at the cell size of the tab it is in. In a simulation of
  450,660 window heights and cell sizes, that cost exactly one row in 99.7% of them; the rest are `96.C1`.
  A fixed 20 px bar over a 17 px cell costs two rows at 18% of heights.
- **`R96.3`** — the focused pane's bar is accented with the pane border colors, so a theme needs nothing new.
- **`R96.4`** — the bar is read-only, except that a click focuses its pane. No close, zoom or rename.
  **`FUTURE_PLANS.md` B.75 (length caps for names a user types) is declined here:** nothing in the bar is
  typed by the user, and a program's title is already capped.
- **`R96.5`** — the bar shows the title; if that is empty or `Terminal`, the last part of the OSC 7 folder;
  else `Terminal`. No PID, which is missing on some platforms and for a held pane.
- **`R96.6`** — the running command is B.131, not this task.
- **`R96.7`** — a tab bar that is not drawn must not force a full present (`96.C2`), or the damage rule
  would hold only for inactive panes.
- **`R96.8`** — one shared zoom function, without the `forget_sent_size` step.
- **`R96.9`** — a pane that cannot hold the bar and one row has no bar. Its test states a value computed by
  hand.
- **`R96.10`** — the resize overlay takes its columns and rows from the shared grid function instead of its
  own copy of the arithmetic, and the comment above it, wrong since 96.2, is corrected. (Issued as a second
  `R96.9`; renumbered here.)
- **`R96.11`** — before every commit the whole diff is read against its contract **and for a leftover
  deliberate break**. A break check interrupted between "break" and "restore" leaves the tree wrong and
  nothing reports it. It happened in 96.3: a restart left the default as `never`. That would have
  shipped the feature turned off, noticed only by a test that asserts the default.
  Break checks therefore run in a copy of the tree, never in the worktree.
- **`R96.12`** — the instruction cost of the geometry is accepted, on the absolute figures and because it
  grows with the number of panes only ("Task 96 cost", below).
- **`R96.13`** — a break check needs a control. Cargo can treat a restored file as unchanged and run the last
  broken build again, which falsifies a result in either direction. Before each break the unbroken code is
  built with new file times and must pass; whether cargo recompiled is recorded; a compile error is not a
  caught break.
- **`R96.14`** — the instruction cost of the damage check is accepted: about 870 a frame for four panes, which
  grows with the panes shown. It said "and not with a program's output", which was wrong (`R96.31`). **The bar
  rectangles are not cached** to lower
  it: a stale cache leaves old pixels on screen.
- **`R96.15`** — `96.C3` may add its line before the menu bar is drawn, as its own commit; `96.C4` is
  scheduled as written below.
- **`R96.16`** — a leftover break can falsify a different break check. 96.3's first log shows the break
  "Settings drops the value when opened" as **not caught**, and nobody noticed at the time. That break sets
  the option back to its default. The default was then the leftover `never` of `R96.11`, which is the value
  the test expects, so the break changed nothing. Putting the leftover back reproduced it, and without it the
  break is caught: the committed test is sound. Reading the diff for leftovers did not show this, and neither
  would a check for a stale build alone. It was found by running all 68 breaks of 96.1 to 96.4 again under
  `R96.13`; all were caught.
- **`R96.17`** — the hidden-pane counts that moved in 96.5 without a change to their code are reported and not
  pursued.
- **`R96.18`** — `96.C5` may change the call that draws the menu bar. Both bars are fixed or neither: a torn
  read fixed in one of them reads as done to whoever comes next.
- **`R96.19`** — `96.C4` becomes `FUTURE_PLANS.md` B.136. Task 266 owns `terminal/widget.rs`, and Task 267, on
  the same branch, is too near its end to take an entry. It stays there
  even after Task 266 merges (`R96.25`).
- **`R96.20`** — `96.C6` is fixed here for the menu bar, the tab labels and the title bars alike, because this
  task adds the third of them. If it needs `terminal/widget.rs` it becomes B.137 instead.
- **`R96.21`** — the look of the focused bar is the maintainer's to judge in the hands-on run. The pull request
  says that nobody has seen the bars on screen and that no test runs the drawing code in `update()`.
- **`R96.22`** — `96.C6` is granted as scoped: `style_window_chrome` and the window's construction in
  `app_impl.rs`, a field in `window.rs`, a lookup in `fonts.rs`. The change is in `style_window_chrome` and not
  in `update()` because tests call the first and none runs the second (`FUTURE_PLANS.md` B.126). The font egui
  holds is compared, not its family name: a file that could not be read keeps its name when it loads.
- **`R96.23`** — `96.C8` is a fault of 96.6, not one it inherited, so it is fixed before this task merges.
- **`R96.24`** — `main` is merged in once Task 266's pull request (#770) lands, and before the instruction counts,
  the whole-branch review and the final checks, so that all of them run on the code that ships.
- **`R96.25`** — `96.C4` does not come back into this task because the file came free. Only copies that already
  disagree would reopen it, and they agree.
- **`R96.26`** — over a title bar a divider keeps its own sensor and none of egui's extra reach: the top 2.5
  points of a lower bar, as it already has over the command gutter. This replaces the first target of
  `96.C8`, "no further than over terminal text", which was already met and would have fixed nothing.
- **`R96.27`** — the gutter acting on a press a divider also takes is not from this task: `FUTURE_PLANS.md` B.138.
- **`R96.28`** — just under the end of a bar beside a divider, a press in a patch about 5 points wide no longer
  starts a resize, because the bar's own reach is nearer than the divider's. This is a side effect and not a
  fault to fix: the divider's own grab area is untouched, and egui's extra reach is a convenience. Taking the
  bar's sensing out to get it back would bring `96.C8` back.
- **`R96.29`** — a right click, a middle click and the wheel do nothing on a bar, on purpose, and tests pin it. The
  bar is not part of the terminal's area, so a right click there never opened the terminal's menu.
- **`R96.30`** — the instruction increases are accepted on their absolute size. The absolute change stands beside
  every percentage below, because a percentage of a benchmark this small is not a share of a frame.
- **`R96.31`** — the plan's statement that the cost does not grow with a program's output was wrong, and is
  corrected below as wrong and not only replaced.
- **`R96.32`** — a title is cleaned only as far as its bar can show it, overruling this task's advice to leave it:
  work that output drives needs a bound tied to what the work is for. Measured, not extrapolated, and the bound is
  tested by counting characters.
- **`R96.33`** — the hidden-pane count (+3,515) and the drag (about +446,000) are accepted, although both rose after
  `R96.30`. **Neither rise is traced.**
- **`R96.34`** — the two traps in bounding the cleaning stay written down below, because either would make a bound
  that does nothing useful, and so does what the bound still lets through.
- **`R96.35`** — a title with nothing visible in it is no title: its bar shows the folder's name, or `Terminal`. This
  covers a title of invisible characters, and one of only spaces, which **deliberately changes** what this branch did
  before (it showed them as they were). The task's reason for leaving the bar blank, that finding it out is work on
  every frame, was wrong: it is found while the title is cleaned, and the answer is kept with the bar. **The trade:**
  if a visible character comes after a long invisible run, a narrow bar shows the folder and a wide one the title,
  because each reads only as far as `R96.32` allows (126 characters at 150 points). **Do not "fix" this by reading
  on:** that is the unbounded work a program could drive, which the bound exists to prevent. The same holds for
  spaces, which fill the bar: at 150 points the 64th character is the last that can decide.
- **`R96.36`** — the two edge cases of `R96.35`: a title longer than its bar reads with nothing visible in what was
  read, which showed as `…` alone, falls back to the folder, and so does a title of only spaces.
- **`R96.37`** — the counts after `R96.35` are accepted. That the counts drift with no change to the code is recorded as
  proof that they do, not as the cause of the rises in `R96.33`, which stay untraced. **Amended:** the rise of about 70
  a quiet pane, first accepted here as untraced, is **withdrawn**. It came from comparing single pairs of runs, and
  runs of one build differ by more, so it was never shown to exist. The `R96.33` rises are another matter: about 400
  and 50,000, where repeat runs of one build differ by a few instructions and by under 300. They are real differences
  between builds, with no known cause.
- **`R96.38`** — the folder's name is cached and searched for by bytes, in this task (`96.C10`). The comparison stays
  bounded, and what the change leaves is stated as measured.
- **`R96.39`** — what `96.C10` leaves is accepted: about 17,000 a pane for a new long path, 56,000 for the dearest found.
  The work is bounded for each path reported, so a program that reports one a frame gets one bounded unit a frame.
- **`R96.40`** — no pointing hand on a bar, answering a review of the pull request. With `focus_follows_mouse` on, the
  default, moving onto a bar has already focused its pane, so a hand would appear and vanish in one motion; it would be
  right only with the option off. A plain arrow matches the pane's text, where a press also focuses. The cursor skill
  now lists the exception.

**Damage classification: BOUNDABLE-NOW.** The complete old and new extents of a bar are its rectangles in
the last frame and in this one, and both are known when the damage is decided. The change is reported as
pane damage, not through `ChromeDamage`, because `ChromeDamage` is only `Changed` or `Unchanged` and
`Changed` always presents the whole window.

### Task 96 subtasks

Serial. Every one ends with the suite green and runs the three commands under "Verification" above.
Each new test is shown to fail with the code it covers broken.

1. **96.1 — Baseline.** Benchmarks for one frame's decisions over four panes, in which nothing changes and
   in which an inactive pane's title changes. Callgrind counts before any production change, with
   `hidden_sizing` and `damage_decision`. _Scope:_ `window_bench.rs`, `hidden_sizing_bench.rs`, the
   benchmark catalog skill. **Done.** Instructions for one timed iteration, benchmark setup subtracted, on
   the code before the bar:

   | Benchmark                               | Instructions |
   | --------------------------------------- | ------------ |
   | `pane_frame/steady/4`                   | 2,379        |
   | `pane_frame/inactive_title_change/4`    | 2,379        |
   | `hidden_sizing/steady/16x4`             | 17,329       |
   | `hidden_sizing/active_grid/4`           | 1,251        |
   | `hidden_sizing/drag/16x4`               | 6,105,520    |
   | `stage_chrome_steady_frame`             | 1,518        |
   | `damage_decision/unchanged_frame`       | 231          |
   | `damage_decision/aggregate_mixed_panes` | 971 to 1,106 |
   | `damage_decision/bounded_*`, both IDs   | 5,979        |
   | `damage_decision/cursor_only_*`         | 297          |

2. **96.2 — Zoom.** Reproduce `260.C4`, both ways, then guard; one zoom function for the menu and the key.
   **Done.** `Tab::toggle_zoom` and `Tab::end_zoom_that_hides_nothing`.
3. **96.3 — Config.** The option, its `ConfigPartial` wiring, the example file, the Nix modules and the
   Settings control. **Done:** `pane_title_bar` in `[tabs]`, previewed live. No test draws the control.
4. **96.4 — Geometry (gate).** One function gives a pane's bar and content rectangles, and every caller
   uses it, the split estimate included. Bar and content tile the pane. Row counts are checked against
   values computed by hand for shown, hidden, zoomed-font and too-short panes. The first switch to a hidden
   tab sends no resize. The resize overlay reports the shared function's rows, checked against a value
   computed by hand (`R96.10`). Includes `96.C1`. **Done.** Until 96.6 draws the bar, its row is empty.
   What a later reader will doubt, each pinned by a test:
   - Rows 20 px high: a 39 px pane keeps its single row and gets no bar; a 40 px pane gets the bar and one
     row. Neither falls back to 10 rows.
   - A hidden tab at another font size has a bar of its own cell height: 21 rows, where the shown tab's cell
     height would give 22. Getting that wrong is the first-switch flash Task 158 fixed.
   - The tolerance that fixes `96.C1` does not just hide rounding: at all six display scales tested, a pane
     one physical pixel short of a row still loses it.

   **Not covered by a test: that the resize overlay uses the shared function.** The overlay now calls that
   function, but it does so inside `update()`, which this test doesn't run. If someone later put separate
   arithmetic back there, no test would fail. This is `FUTURE_PLANS.md` B.126: `App::update` has 1,396
   measured lines and no test runs any of them. The hands-on step "the resize overlay against `stty size`"
   is what checks it.
5. **96.5 — Damage (gate).** `PaneTitleBars`. An inactive title change gives `Partial` with that bar's
   rectangle and nothing else; an unchanged frame gives `None`. Includes `96.C2`. **Done.**
   What a later reader will doubt, each pinned by a test:
   - A changed bar presents its rectangle before and after the change, with one pixel of padding, and no
     pixel elsewhere. Checked at display scales 1 and 1.25 against rectangles worked out by hand.
   - The active pane's new title presents its bar alone when no tab bar is drawn, and the whole window when
     one is, because the tab shows the title too.
   - A title read while the window was not drawing is presented by its next frame.

   **Not covered by a test:** where `update()` calls this, and the tab-bar visibility it passes, for the
   reason given under 96.4. The hands-on step "a title changes in an inactive pane" checks it.
6. **96.6 — Painting.** The bar, its text cut before layout, a click that focuses, and the broadcast label
   below the bar. **Done.** The bar is a solid strip in its pane's border colour, so the focused pane's is a
   strip of the accent colour, and all of them turn yellow under broadcast. The text is black or white,
   whichever contrasts more with the strip, which always gives at least 4.5:1.
   What a later reader will doubt, each pinned by a test:
   - A title of 100,000 characters lays out 70 in a bar 200 points wide.
   - Control, bidirectional and invisible characters in a title are not painted. The title as the program
     gave it is still what the damage check compares.
   - The bar takes a primary press where it was made, unless a dialog, another pane's search bar or list, or
     a divider has it. Focus following the mouse counts the bar as part of its pane.
   - A program's own pointer shape does not apply over the bar. The pointer-motion check took the whole pane
     for content, so moving between the two would have drawn no frame and kept the wrong pointer. The test
     failed before the fix.

   **Not covered by a test:** the lines of `update()` that paint the bars, choose the focused one, place the
   label and act on the press, for the reason given under 96.4. The hands-on steps check them.
7. **96.7 — Close-out.** Callgrind comparison, `docs/`, changelog, hands-on steps, whole-branch review.
   **Done.** It also fixed `96.C5` to `96.C10` and bounded the cleaning of a title (`R96.32`). The whole-branch review
   made twelve findings. One named an assertion that is not there; the rest are fixed, a title with nothing
   visible in it as `R96.35` rules. **One would have failed
   CI: `cargo xtask check-docs` was missing from every verification run of this task until then**, so runs reported
   as clean had not covered it. It is in the task's set now.

### Task 96 cost

**In words: small in absolute terms against anything else this version measures.** Not "negligible": these
benchmarks cover pane geometry and redraw decisions only, and no whole-frame instruction count exists, so
nothing here says what share of a frame it is (`R96.30`). A percentage below is of a small benchmark, not of a
frame. The 181-frame comparison under `96.C8` is about how many redraws are asked for, not what one costs.

Callgrind instructions for one pass, `main` at `3fd3ae8f` against the finished branch. Two figures are two runs. The
`pane_frame` figures of the branch are the median of ten runs with their range, because single runs differ by more
than what they were used to compare.
`main` has no four-pane benchmark: its `pane_frame` column comes from this branch's benchmark added to a
scratch copy of `main`.

| Benchmark                                    | `main`                | `split` (default)            | Change                  |
| -------------------------------------------- | --------------------- | ---------------------------- | ----------------------- |
| `pane_frame`, four panes, nothing changed    | 2,319                 | 3,846 (3,545 to 4,568)       | +1,527 (+66%)           |
| `pane_frame`, an inactive title changed      | 2,319                 | 5,038 (4,631 to 5,509)       | +2,719 (+117%)          |
| `pane_frame`, four ordinary folders, steady  | 2,336                 | 5,048 (4,461 to 5,801)       | +2,712 (+116%)          |
| `pane_frame`, four long folders, steady      | 2,319                 | 6,432 (5,794 to 6,983)       | +4,113 (+177%)          |
| `pane_frame`, four blank long titles, steady | 2,899                 | 7,857 (6,856 to 9,231)       | +4,958 (+171%)          |
| `pane_frame`, four long folders changing     | 2,310                 | 71,426 (70,794 to 71,816)    | about +69,100           |
| `pane_frame`, the dearest four changing      | 2,319                 | 229,656 (228,583 to 230,199) | about +227,300          |
| `steady/16x4`, 60 hidden panes               | 17,261                | 20,776                       | +3,515 (+20%)           |
| `active_grid/4`                              | 1,187                 | 1,400                        | +213 (+18%)             |
| `drag`, over 120 frames                      | 6,092,983 / 6,093,014 | 6,538,865 / 6,538,965        | about +446,000 (+7%)    |
| `stage_chrome_steady_frame`                  | 1,524 / 1,532         | 1,617 / 1,601                | +69 to +93 (+5% to +6%) |

| Benchmark                                    | `main`                | `never`                | Change               |
| -------------------------------------------- | --------------------- | ---------------------- | -------------------- |
| `pane_frame`, four panes, nothing changed    | 2,319                 | 2,874 (2,834 to 2,968) | +555 (+24%)          |
| `pane_frame`, an inactive title changed      | 2,319                 | 2,871 (2,604 to 2,998) | +552 (+24%)          |
| `pane_frame`, four ordinary folders, steady  | 2,336                 | 2,894 (2,866 to 2,938) | +558 (+24%)          |
| `pane_frame`, four long folders, steady      | 2,319                 | 2,712 (2,576 to 2,780) | +393 (+17%)          |
| `pane_frame`, four blank long titles, steady | 2,899                 | 3,438 (3,416 to 3,506) | +539 (+19%)          |
| `steady/16x4`, 60 hidden panes               | 17,261                | 19,155                 | +1,894 (+11%)        |
| `active_grid/4`                              | 1,187                 | 1,315                  | +128 (+11%)          |
| `drag`, over 120 frames                      | 6,092,983 / 6,093,014 | 6,323,629 / 6,323,622  | about +231,000 (+4%) |
| `stage_chrome_steady_frame`                  | 1,524 / 1,532         | 1,601                  | +69 to +77 (+5%)     |

`damage_decision`, measured just before the title bound, which it does not run: `unchanged_frame` (231) and
`cursor_only_*` (297) are the same on both. The other two vary between runs of one binary: `aggregate_mixed_panes`
967 on `main` and 971 here, `bounded_*` 6,460 / 6,412 and 6,377 / 6,458.

- **What it buys.** The check whether each shown pane's bar changed, and the bar's place in each pane's
  geometry. It grows with the number of panes.
- **Not traced:** hidden panes gave 20,369 with `split` and 18,508 with `never` in the build before the title bound,
  and 20,776 and about 19,155 after it. The same count has moved by a similar amount before with no change to the
  code that runs there (`R96.17`), which may be code layout again. The drag rose by about 50,000 between the same
  two builds, with no known cause.
- **A pane that shows its folder costs more than one with a title: read the folder row, not only the first.** `main`
  has no bars, so this task adds all of it. With an ordinary folder it is about 300 more a pane on every drawn frame
  than with a title, and about 650 with the longest path compared. It is not nothing, and does not go away on a quiet
  frame: the snapshot has to be loaded to see whether the path changed, and the path compared.
- **The attribution given before was wrong.** The blank-title row, about 9,200 before `96.C10`, was put down to the
  snapshot load and the folder lookup. More than half of its extra was the comparison of four 4,096-byte titles with
  the last frame's, which has nothing to do with folders and which that row still shows.
- **The rise of about 70 a quiet pane reported with `R96.35` is withdrawn** (`R96.37`). It is smaller than the spread
  of ten runs of one binary, and ten runs of the build it was reported for give a median of 3,552.
- **How far these counts drift by themselves.** Adding only that benchmark to the copy of `main`, and changing nothing
  it measures, moved hidden panes from 17,261 to 17,491 and the drag from about 6,093,000 to 6,133,000. That shows
  drift of this kind happens. It does not show that it is what moved the two counts above.
- **The stop condition on `Cell` and `Row` is met** because this branch changes no file in `freminal-buffer`, so
  neither can have grown.

#### The title a program sends

**This plan used to say that the cost does not grow with a program's output, and that nothing a program does can
raise it. That was wrong** (`R96.31`). The control and invisible characters of a title are removed when it changes,
a character at a time, and a program can send a new title for every frame, in every shown pane. Titles are capped
at 4,096 bytes, which bounds the memory they take and not work that a bar has any use for.

A bar now reads only what it can show (`R96.32`): it keeps as many characters as could fit it, and reads at most
twice as many to find them, because a title can be made of characters that are all removed. Measured with real
titles of 4,096 bytes, all four panes changing in one frame, in a window 1,200 points wide:

| Titles                      | Whole title cleaned   | Bounded         |
| --------------------------- | --------------------- | --------------- |
| Printable                   | 1,061,168 / 1,061,137 | 50,962 / 51,016 |
| Only invisible characters   | 515,325 / 513,838     | 78,822 / 78,925 |

- **Stopping once the bar is full is not a bound.** A title of only removed characters never fills it, so the
  characters read are limited and not only those kept.
- **A title cut for a narrow bar is cleaned again when the bar's size changes**, or it would stay cut in a wide one.
- The bound grows with the width of the bar: 63 characters kept at 150 points, 264 at 600. **A bar wider than about
  2,300 points can still read the whole of a title of invisible characters**, by arithmetic.
- Comparing and copying still take the whole title, so that a change past the visible part is not missed.
- **The folder comes from a program too, and was worse** (`96.C10`). Its name was searched for a character at a time
  on every drawn frame, changed or not: 744,495 / 744,163 for four panes with names of 4,095 characters, about
  185,000 a pane. The limit of 4,096 bytes was no useful bound on a search that dear. Now the name is found again
  only when the path changes, and the search is of bytes.
- **What is left of that:** a program that changes a long path for every frame still makes each search run, about
  17,000 a pane, or 56,000 with the dearest path found (a drive path of invisible characters and then separators).
- **Only the first byte of a path and its last 4,096 are compared, and must stay all that is.** A reported path can be
  close to 1 MiB, so comparing the whole of it would be work a program controls, on every frame. Nothing is missed:
  the name is found from those parts alone.
- A screen reader is given what the bar is given: for a long title, the characters kept and an ellipsis.

### Task 96 hands-on steps

Nobody has seen any of this on screen. Completed in 96.7.

- **The resize overlay against `stty size`.** In a window with one tab and one pane, at a display scale of
  1.25 or 1.5, resize the window by its edge to several heights, one pixel at a time if the window manager
  allows it. After each, run `stty size`. _Expect:_ the overlay's rows and columns equal the shell's every
  time. _On `main`:_ equal as well, since both copies of the arithmetic rounded alike; this step guards
  against the two separating again.
- **A title changes in an inactive pane.** Split a tab and leave the shell in the second pane idle after
  running `sleep 5; printf '\033]2;changed\007'; sleep 60` in it. Move focus to the first pane, keep the
  pointer still and wait. _Expect:_ the second pane's bar says `changed` after five seconds, with no key or
  pointer movement, and nothing else in the window flickers. Repeat with one tab and with two. _On `main`:_
  there is no bar.
- **The lock at a password prompt.** With one tab, so that no tab bar is drawn, run `sudo -k; sudo true`.
  _Expect:_ the lock appears in the menu bar with the prompt and goes when the prompt ends, without touching
  the mouse. _On `main`:_ the same; this step guards against losing it.

- **The bars themselves.** Split a tab three ways and run `htop` in one pane. _Expect:_ each pane has one row
  at its top, the focused pane's in the accent colour; text is readable on both colours, one line, and ends
  in `…` when the pane is too narrow. The `htop` pane shows what its shell last set as the title, or its
  folder, because `htop` sets none. Repeat with a light theme and with the Retro style. Zoom a pane, then
  close all but one: the bar goes both times. _On `main`:_ there is no bar.
- **A title with nothing in it.** In a pane of a split tab run `printf '\033]2;   \007'; sleep 5`. _Expect:_ the bar
  shows the folder's name, not a blank strip. _On `main`:_ there is no bar.
- **A judgement for the maintainer: the focused pane's bar.** It is a solid strip of the theme's accent colour,
  the width of the pane; the others are solid strips of the border colour. That was this task's choice within
  `R96.3`, and no test can settle it. _Decide:_ is a solid strip right, or should it be quieter, such as accent
  text on a plain bar? Look with a dark and a light theme, with two panes and with four. _On `main`:_ there is
  no bar.
- **Focus from a bar.** **First set `focus_follows_mouse = false`** under `[tabs]`. Click the bar of an unfocused
  pane. _Expect:_ moving onto the bar changes nothing, and the click focuses the pane. Then set the option back to
  `true` and move onto another bar without clicking. _Expect:_ that pane is focused. A middle click, a right click and
  the wheel on a bar do nothing. Dragging the divider just above a bar still resizes. _On `main`:_ there is no bar.
  **Do not drop the first setting.** This step used to say to click and then turn the option on, but it is on by
  default, so the pointer had focused the pane before the click, and the step passed even with clicks broken.
- **The pointer over a bar.** In a split pane run `printf '\033]22;crosshair\033\\'` and move slowly between
  its bar and its content. _Expect:_ a plain arrow on the bar and a crosshair on the content, changing at the
  edge. _On `main`:_ there is no bar.
- **Broadcast.** Turn on broadcast input in a split tab. _Expect:_ every bar is yellow, and the `BROADCAST`
  label is just below the bar and covers none of its text. Zoom a pane: the label is back in the corner.
  _On `main`:_ the label is in the corner of each pane.

### Task 96 cleanup entries

- **`96.C1` — The pane grid can be a row off at a fractional display scale** (`pane_grid`,
  `pane_grid.rs`). Found by the simulation behind `R96.2`. The height and the cell are both physical pixels
  divided by the scale, so a pane that holds an exact number of rows can divide to just under it and lose
  one: 110 px of 11 px cells at scale 1.25. _Impact:_ one unused row, or with the bar two rows lost where
  one is meant. _Scope:_ `pane_grid`. _Verify:_ exact multiples at the common scales against whole-number
  arithmetic on physical pixels. **Fixed in 96.4.**
- **`96.C2` — A tab bar that is not drawn still forces a full present** (`begin_chrome_snapshot`,
  `window.rs`; called from `app_impl.rs`). Found while classifying the bar's damage. With one tab the tab
  bar is hidden by default, yet a new title of the active pane presents the whole window. _Impact:_ cost
  only. _Verify:_ no chrome signal from a title change with the bar hidden, one with it shown, and one
  when it appears. **Fixed in 96.5.**
  The sample cannot simply be emptied while the bar is hidden: the menu bar draws the active pane's password
  lock, and that sample is the lock's only damage signal. A hidden sample therefore keeps the lock.
- **`96.C3` — The menu bar's password lock can stay out of date** (`show_menu_bar`, `menu.rs`, and
  `begin_chrome_snapshot`, `window.rs`). Found by reading while fixing `96.C2`. The menu bar read whether the
  pane's echo is off when it drew, and the damage sample read it again a moment later. A change between the
  two reads was recorded as drawn when it was not, so no later frame reported it. **On `main` too, with and
  without a tab bar.** _Impact:_ the lock is missing at a password prompt, or stays after it, until something
  else redraws the window. **Reproduced by a test that changes the state between the two reads: on the code
  of 96.5 the next frame presented nothing. Nobody has seen it on screen.** The state is now read once,
  before the menu bar draws, and that value is what the sample records. **Fixed in its own commit after
  96.5.**
- **`96.C4` — The framebuffer height is worked out in two places** (`framebuffer_height`, `app_impl.rs`, and
  `viewport_framebuffer_geometry`, `terminal/widget.rs`). Found reviewing 96.5. The two are the same formula
  today; if one changed alone, a title bar's damage would be presented at the wrong height. _Scope:_ the
  widget calls the shared function. _Verify:_ the existing damage tests of both. **Home:
  `FUTURE_PLANS.md` B.136** (`R96.19`).
- **`96.C5` — A lock that changes twice within one frame can still be missed** (`show_menu_bar` and the tab
  strip, `menu.rs`). Found reviewing `96.C3`; from reading. Both bars still read the echo state themselves,
  just after the value that is recorded. If it changes and changes back before the end-of-drain check, and a
  bar drew in between, the drawn lock differs from the recorded one and nothing reports it. The state is
  updated after each burst of a program's output, so this needs two bursts within one frame. _Impact:_ as
  `96.C3`, far less likely. _Scope:_ hand both bars the recorded value instead of letting them read it.
  _Verify:_ change the state between recording and drawing and expect the recorded lock to be drawn.
  **Fixed in 96.7**
  (`R96.18`): both bars draw the recorded lock. Three tests that change the state between recording and drawing
  failed before the fix, for the menu bar, the tab strip and a strip being dragged.
- **`96.C6` — A new chrome font can leave old text on screen** (`apply_config_changes_no_ctx` and
  `flush_egui_fonts_if_dirty`, `terminal/widget.rs`; `ChromeSignals`, `chrome_damage.rs`). Found reviewing
  96.6; from reading, not reproduced. When the font family changes, the panes present their own content and
  nothing reports that the chrome's text changed too. _Impact:_ the menu bar, the tab labels and the pane
  title bars may keep the old typeface until something presents the whole window. This is their text in the
  `retro` style; in `modern` it is the built-in chrome font, and only icons and the broadcast label use the
  user's. **The menu bar and tab labels are the same on `main`.** Usually hidden, because leaving the Settings window gives the terminal
  window the focus, which presents everything. _Scope:_ a chrome signal on the frame that first draws in the
  new typeface, normally the frame that sets the fonts. _Verify:_ reproduce first: change the
  family with the focus unchanged and expect a full present. **Fixed in 96.7**
  (`R96.20`, `R96.22`): a change of the loaded user font counts as a style change. A changed family with the
  focus unchanged failed to present the window before the fix. Six of seven breaks were caught. The seventh
  looks up a bundled face instead of the user's; from reading egui, that entry is replaced at exactly the same
  moments, so no test can tell the two apart.
- **`96.C7` — A press on a bar can be lost if the pointer reaches a divider in the same frame**
  (`title_bar_press`, `hover_focus.rs`). Found reviewing 96.6; from reading. The press is judged where it was
  made, but whether a divider has it is judged by where the pointer is now. _Impact:_ one click that does not
  focus. _Scope:_ judge both at the press. _Verify:_ press on the bar and move onto the divider in one frame,
  and the reverse. **Fixed in 96.7:** a divider has a press made within egui's
  own reach of its sensor. Both directions failed before the fix. **Accepted:** egui itself judges by where the
  pointer ends the frame, so a press on a bar that reaches the divider in the same frame focuses the pane and
  also starts a resize.
- **`96.C8` — A divider takes the upper part of the bar below it** (`title_bar_press`, `hover_focus.rs`; the bar
  painting in `app_impl.rs`). **A fault of 96.6, not one it inherited**, found reviewing 96.7 and measured with
  egui. A divider's sensor reaches 3 points from its centre, and egui adds 5 where nothing else senses a press;
  the bar senses nothing. _Impact:_ a press on the top 7.5 points of a lower pane's bar, close to half of a
  small one, resizes and does not focus. _Superseded target:_ "no further than over terminal text". Terminal
  text senses nothing either, so a divider takes the same 7.5 points of it. _Target (`R96.26`):_ the sensor
  alone, 2.5 points. Rejected: nothing at all, because a divider could then be grabbed from one side only.
  _Verify:_ presses at literal distances from both kinds of divider, in a real egui context. **Fixed in 96.7:**
  - The bar senses drags on the part the sensors leave, and `title_bar_press` judges by the same part. Drags only,
    because a click would offer screen readers an action that does nothing. A press exactly 3 points from a
    divider's centre is the bar's. All 16 breaks were caught.
  - A press on the 2.5 points resizes and does not focus. The case accepted under `96.C7` is another one: a press
    elsewhere on the bar whose pointer reaches the divider in the same frame does both. The pointer now has to
    reach the sensor itself, so it is rarer.
  - **The bar sets no cursor, on purpose** (`R96.40`). The divider keeps its resize cursor exactly where a press would
    resize. The cursor tests use an unfocused bar only: that a focused one behaves the same is read from the code,
    where the cursor does not depend on the focus, and no test pins it.
  - **It asks for no extra frame.** The same 181 frames of moving over a bar, resting, pressing, holding and leaving
    were compared with a bar that senses nothing, and egui asked for the same in every one. A bar is painted the
    same with the pointer on it. The instruction counts of 96.5 cannot show this: they are of frames in which
    nothing changed. Holding a button on a bar makes egui report the pointer as in use, which nothing in
    freminal acts on.
- **`96.C9` — Turning the bars on or off presents too little for a frame** (`PaneTitleBars`,
  `pane_title_bar.rs`). **A fault of 96.5**, found by the whole-branch review with a probe. When a bar appears or
  goes, its pane's content moves by a row, but only the bar's rectangle was reported, and the pane's own layout
  rectangle does not change. _Impact:_ after the option changes in an idle split tab, a row is covered or shown
  twice until the resized screen arrives. _Scope:_ present the whole pane whose bar appears or goes. _Verify:_ change
  the option with the screens unchanged. **Fixed in 96.7.** The
  test presented only the two bars before the fix, and both whole panes after it, never the whole window.
- **`96.C10` — A long folder path is searched on every frame** (`folder_name`, `pane_title_bar.rs`). **A fault of 96.5**,
  found while answering whether the folder is cached. _Impact:_ a path a program reports once cost about 185,000
  instructions a pane on every drawn frame. _Scope:_ find the name again only when the path's ends change, and search
  bytes. _Verify:_ a stale name fails a test, moving from `/a/src` to `/b/src` redraws nothing, and the benchmarks under
  "Task 96 cost". **Fixed in 96.7.**

---

## Task 208 — Nix Binary Cache (Cachix)

**In v0.14.0** (maintainer, 2026-12-31), from `FUTURE_PLANS.md` C.7, which keeps the 2026-12-21 rulings
and the facts about Cachix retention. From issue #677.

**Goal.** Users who install freminal from the flake download it instead of building it.

The maintainer created the cache and added the repository secret, `CACHIX_DEPLOY`:

- `https://freminal.cachix.org`, public, zstd
- `freminal.cachix.org-1:Dk3FSh3+2eo2T/KSBn/gxHAtSQI0NNXqa7kEaAIgqYM=`

### Task 208 activation pass (2026-12-31)

- **The package kept the whole Rust toolchain as a runtime dependency.** The closure on `x86_64-linux` was 2,516 MB;
  without the toolchain it is 145 MB (both measured). The cause was 51 panic-location
  strings in the binary that name `rust-default-1.101.0`. None of those 10 toolchain paths is on `cache.nixos.org`,
  so a push would have uploaded them, about 458 MB compressed next to 37 MB for freminal, and every user would have
  downloaded them. Anyone who installs freminal from the flake keeps them today. Fixed by 208.1.
- **Why it happened, and why it can happen again.** The toolchain includes the standard library's source, so generic
  library code compiled into freminal records its panic locations as paths inside the toolchain's store path. Nix treats
  any store path found in an output as a runtime dependency. A build flag, environment variable or `env!` that embeds a
  build input's path does the same, silently. `disallowedReferences` lists the toolchain, so it catches this case; a new
  build input that must not be kept has to be added to that list.
- **No CI job built the `aarch64-linux` Nix package**, although `docs/install.md` offers it. The arm64 runner only does
  cargo builds and tests. `x86_64-linux` and `aarch64-darwin` are built by the `nix-build` job. The nightly and
  release workflows build no Nix package.
- **The flake's `nixConfig` reaches few users.** Nix ignores it when freminal is an input of someone else's flake
  (Home Manager, overlay, NixOS) and for users the daemon does not trust. `nix.settings` is therefore the main route,
  not the fallback. A downstream `inputs.nixpkgs.follows` usually changes the derivation and misses the cache.
- **Runner-built paths match what users ask for.** The derivations from a git checkout and from the GitHub tarball
  are identical, for both packages on all three systems.
- **Users install two outputs, `freminal` and `terminfo`** (`nix flake show --all-systems`). The rest is not installed: two
  checks, five dev shells, and the overlay and modules, which only refer to those two packages. `terminfo` is not in
  freminal's closure, so it needs its own push.
- **Who gets `terminfo`.** The NixOS module (`programs.freminal.terminfo.enable`) installs it, as `docs/install.md` and
  `docs/terminfo.md` describe. The Home Manager module and the overlay install `freminal`, which carries its own copy of
  the same files.
- **What `terminfo` installs.** `xterm-freminal` and its alias `freminal`, each in both directory layouts:
  `share/terminfo/x/xterm-freminal`, `78/xterm-freminal`, `f/freminal` and `66/freminal`. Run with an otherwise empty
  environment, `tput` and `infocmp` find both names through `TERMINFO` and through `TERMINFO_DIRS`, and find neither
  without them. That tried the letter layout; the hex one is for Apple's ncurses and was compared by bytes only.

**How often the cache hits.** Calculated by replaying the 171 commits on `main` (first-parent) since 2026-11-30 against a
simulated 06:00 UTC nightly:

| Who                            | Hit rate            | Why                                                     |
| ------------------------------ | ------------------- | ------------------------------------------------------- |
| CI's `nix-build` job           | 9 of 142 runs (6%)  | One derivation, so any source change rebuilds all of it |
| Someone tracking `main`        | 52% of the time     | `main` moves on after the nightly                       |
| A release tag or a nightly tag | Always, once pushed | The pushed commit is the tagged one                     |

The cache does not speed up CI for code changes. All 9 hits were workflow or action-pin changes. The job takes 10
minutes on Linux and 21 on macOS (CI, 2026-12-30).

### Task 208 rulings

By the orchestrator, 2026-12-31:

- **`R208.1`** 208.1 lands first, and nothing is pushed without it. `disallowedReferences` makes a regression fail the
  build.
- **`R208.2`** `aarch64-linux` is published, and joins the required `nix-build` matrix. If its sandboxed tests fail, that
  is reported, not worked around.
- **`R208.3`** CI reads from the cache, although it rarely hits.
- **`R208.4`** One reusable workflow, `nix-cache.yml`, pushes. The nightly and release workflows call it, and it can be
  dispatched by hand, which pushes without creating a tag or a release. It fails when the secret is empty, and it
  fetches every pushed path from the public cache without credentials and fails on a miss. It never runs the nightly
  version bump, which would change the paths.

By the maintainer, 2026-12-31:

- **`R208.5`** Three release pins per system. Nightlies stay unpinned.
- **`R208.6`** `CACHIX_DEPLOY` is a push token and Cachix holds the signing key, so there is no `CACHIX_SIGNING_KEY`.
- **`R208.7`** The maintainer manages the storage quota. The cost of each push is stated below.
- **`R208.8`** `terminfo` is pushed for all three systems and pinned on releases like `freminal`, so that an old release
  does not lose its entry.
- **`R208.9`** One dispatch after the merge. The orchestrator triggers it.

### Task 208: what each push costs

Compressed `FileSize` as the cache reports it after the first push.

| Push                                 | `x86_64-linux` | `aarch64-linux` | `aarch64-darwin` | All three    |
| ------------------------------------ | -------------- | --------------- | ---------------- | ------------ |
| `freminal`                           | 36.8 MB        | 36.6 MB         | 34.3 MB          | 107.7 MB     |
| Three pinned releases (calculated)   | 110 MB         | 110 MB          | 103 MB           | about 323 MB |
| One release without 208.1, for scale | 495 MB         | not measured    | not measured     | about 1.5 GB |

`terminfo` adds a few KB. The figure without 208.1 is measured for one system and multiplied.

A nightly adds about 108 MB only when a package input changed since the last one; otherwise the paths are already there and
nothing is uploaded.

### Task 208: who can use the token

**`R208.10`** (maintainer, 2026-12-31): `CACHIX_DEPLOY` is a secret of the `nix-cache` environment, whose deployment policy
allows the branch `main` and tags `v*`, as `site-sync` does. The token was rotated and the repository secret deleted. As a
repository secret, anyone who could push a branch here could have read it, because a branch can change the workflows it
runs.

Two guards look alike, and both stay:

- **The environment's policy** keeps the token from every other ref, whatever the workflow on that ref says. A merge queue run
  (`gh-readonly-queue/main/...`) matches neither rule, so a queued change cannot push.
- **The first step of `nix-cache-push.yml`** turns a missing token into a failed run with a reason. If the `environment` line is
  lost or misspelt, GitHub passes an empty string without an error. Its branch check names the refused ref in the log, but
  protects nothing by itself, because a branch controls its own copy of the file.

A dispatch on a `v*` tag is allowed by both, so a failed release push is retried on its tag, not from a branch.

**Passing the secret by name is needed; do not tidy it away.**

- **`R208.11`** (orchestrator, 2026-12-31, **withdrawn the same day**) removed the secret from the callers, because the job
  names the environment and seemed able to read it alone. GitHub's documentation says otherwise: with `environment` on the job
  of a called workflow, the caller must still pass the secret, and one that is not passed arrives as an empty string without
  an error. A direct dispatch would have worked while the nightly and the release got no token.
- **`R208.12`** (orchestrator, 2026-12-31) The job moves unchanged to `nix-cache-push.yml`, which can only be called.
  `nix-cache.yml` keeps the dispatch and only calls it. The nightly, the release and the dispatch then take the same route to
  the token, so one dispatch shows how the nightly will get it. The three call sites must stay in step: a change to one is
  a change to all three. This follows the documentation; the first dispatch is the first test of it.

### Task 208 subtasks

- **208.1 — Keep the toolchain out of the closure.** `flake.nix`: `remove-references-to` on the installed binary, and
  `disallowedReferences`. _Verify:_ closure size, the build failing with the removal taken out, and a panic that still
  names its file and line.
  **Done.** Closure 2,516,429,816 to 145,070,528 bytes, 19 paths, of which only freminal itself is not on
  `cache.nixos.org`. With the removal taken out, the build fails and names the toolchain. The stripped binary runs and
  reports a panic. A panic inside generic library code was tried in a small program built with the same toolchain: only
  the hash changes to `eeee…`, and file, line and column stay. Built on `x86_64-linux` only; the pull request's CI is the
  first build on the other two.
- **208.2 — CI reads the cache and builds `aarch64-linux`.** `ci.yml`, job `nix-build` only. **Done;** the arm64 leg first runs on the
  pull request.
- **208.3 — `nix-cache.yml`.** Build, push, check, and pin on stable `v*` tags, with `cachix` from the flake's locked nixpkgs, so there is
  no action to pin.
  **Done.** It also refuses any branch but `main` and any tag but `v*`. The check is `assets/ci/check-nix-cache.sh`, which
  downloads what the cache serves and verifies its hash and signature. Tried: it fails on the empty cache, on a forged key
  of the right name and on an unknown path, and passes for a package on `cache.nixos.org`. Pins are
  read back, and a retry does not use up a revision; that was tried against a stand-in for `cachix`, not the real one.
  Pre-release tags (with a hyphen) are pushed but not pinned.
  Split in two by `R208.12`: the job is in `nix-cache-push.yml`.
- **208.4 — Call it from the nightly and release workflows.** A failed push shows as a failed run and does not hold back the
  release. **Done.** The nightly's job is skipped only when there are no new commits or its CI job failed; the release's runs
  on every `v*` tag. A failed push is retried by dispatching `nix-cache.yml`, on the tag for a release.
- **208.5 — Users.** `nixConfig`, `docs/install.md`, changelog. **Done.**
- **208.6 — Final review and full verification.** **Done.** Nothing blocking; five should-fix findings and eight nits. All are
  fixed here but one: `208.C3`. The larger ones: the check only read the cache's listing, a failed pin lookup counted
  as "no pin", and the install page was wrong for nix-darwin with the Determinate module and silent about older releases.
- **208.7 — After the merge.** The dispatch (`R208.9`), then an install into an empty store with building disabled.

### Task 208 verification ladder

1. **On the pull request:** all three systems build. The push itself cannot be shown.
2. **After the merge:** one dispatch on `main` proves the token, the push and the public download.
3. **The next nightly** proves that it calls the workflow. It runs by itself, so merging authorises that push.
4. **The v0.14.0 tag** proves the release call, and is the first time anything is pinned.

An install without compiling can be checked without a clean machine, by using an empty store and `--max-jobs 0`. Tried
before the first push: `hello` installs, and both freminal packages fail.

### Task 208: the first push (2026-12-31)

**The dispatch came first.** The first push was a dispatch of `nix-cache.yml` on `main` (run 52993927947, commit `48d9fb7c`),
after the split, through the same call as the nightly. It is the first test of the caller route: the token arrived, two paths
were uploaded for each system, and the check downloaded and verified both.

**Install without compiling, `x86_64-linux`: passed.** `nix build` of both packages at `48d9fb7c` from GitHub, into an empty
store with building disabled, took 12 seconds: both came from `freminal.cachix.org` and the 19 other paths from
`cache.nixos.org`. The closure is 145,070,528 bytes with no toolchain in it, and `freminal --version` runs from that
store. As a control, the same command without the freminal cache fails. With only the flake's `nixConfig` accepted, and no
cache named on the command line, it also succeeds.

**"All store paths are served" does not cover the same amount on every system.** The step lists the Nix closure of both
packages: 20 paths on Linux and 3 on `aarch64-darwin` (freminal, `libiconv` and `terminfo`). That is expected, because on macOS
freminal links to the system's own frameworks, which are not in the Nix store. The two pushed paths get the same full check
everywhere: downloaded, hash and signature verified. The rest are only looked up on `cache.nixos.org`. So on macOS the step
says nothing about the libraries freminal needs from the system, and on no system does it show that freminal starts.

**Still open:** the install and launch on Apple Silicon (maintainer), the nightly's own run of the push, and pinning. The
dispatch makes no pins, so pinning is untested until the v0.14.0 tag.

### Task 208 cleanup entries

- **`208.C1` — does the committed terminfo entry match its source?** _Checked 2026-12-31, for `R208.8`:_ **no drift.**
  `tic -x` on `res/freminal.ti` into an empty directory gives the same bytes as all four committed files (ncurses
  6.6.20251230). `res/terminfo.tar` and both built packages hold those bytes too. As a control, a source with a changed
  colour count compiles to different bytes. CI already guards this: `source_compiles_from_stdin_to_the_committed_entry` in
  `freminal-terminal-emulator/tests/terminfo_tree.rs` fails on a stale tree. **Closed,** nothing to fix.
- **`208.C2` — the release procedure does not mention the cache.** _Found:_ 208.4. The `freminal-release` skill ends by
  confirming what Deploy published, and does not say to check that the `Nix cache` job passed and that both packages are
  pinned. _Impact:_ a failed push would show only as a red job. _Fix:_ add that check, and the retry by dispatching
  `nix-cache.yml` on the tag. _Verify:_ by reading. **Closed** by PR #785, which added both to the `freminal-release` skill's
  "Confirm the release published correctly" step, before the v0.14.0 tag as required.
- **`208.C3` — `FUTURE_PLANS.md` C.7 still reads as a stub.** _Found:_ final review. It says "Stub" and lists the secret's name,
  the systems and the pin count as open. _Fix:_ mark it activated and point here. **Closed:** C.7 now records delivery, and
  the token's move out of a repository secret into the restricted `nix-cache` environment. Its Cachix retention facts
  deliberately stay, because this section cites them rather than repeating them; they move to `DESIGN_DECISIONS.md` when this
  plan is retired. **No design question is open there** — the three verification items above are tracked here, not in C.7, and
  the Apple Silicon one is the maintainer's to run.

---

## Task 258 — Remove the Legacy `freminal=1;fid=` OSC 133 Form

From `FUTURE_PLANS.md` B.79 (`R140.5`). Since Task 145 freminal's shell scripts mark their OSC 133
sequences with `aid=freminal-<pid>`; `parse_ftcs_params` still accepts the older `freminal=1` with
`fid=<id>` form so a shell that loaded the previous scripts keeps working across one upgrade.
Ruling R145.1 limited that to a single version, and this is the first release after v0.13.4.

Scope: delete the legacy branch in `parse_ftcs_params` and reverse its tests (the old form becomes
a foreign marker), and remove its mention in `DESIGN_DECISIONS.md` ("The OSC 133 marker
convention") and the user docs. Governed by `freminal-shell-integration`.

### Task 258 activation pass

- **The ruling holds.** R145.1, in the retired `PLAN_VERSION_130_4.md` (deleted in `cbd75ffa`), reads:
  "The old `freminal=1;fid=` form is still accepted for one version". v0.13.4 was that version.
- **The old form becomes foreign, not ignored.** It still builds command blocks in a pane where no
  current freminal marker has been seen. It loses the latch, precedence once a current marker has been
  seen, and `fid` identity.
- **Most uses of the old form in tests were fixtures.** Many would have kept passing while testing
  foreign markers, and `bench_build_snapshot_command_blocks` would have measured blocks with no
  identifier. No other production code read the form.

### Task 258 rulings

- **`R258.1`** (orchestrator) — the scope includes the fixtures, the bench and every document that
  describes the form.
- **`R258.2`** (orchestrator) — the bash and zsh scripts keep stripping an old wrap from an inherited
  prompt, because that is not parser compatibility. No script behaviour changes, so the version
  marker is not bumped. The reason is stated in the scripts.
- **`R258.3`** (orchestrator) — the changelog entry is `removed` in `shell-integration`, with a
  migration note, and says exactly what the old form loses.
- **`R258.4`** (maintainer) — `258.C3` is authorised.
- **`R258.5`** (orchestrator) — `258.C4` is fixed in this task's pull request, that paragraph only.
- **`R258.6`** (orchestrator) — `258.C5` is done as its own commit, for names that refer to the removed
  OSC 133 `fid=` only. The file-transfer `fid` (OSC 5113) is not touched.
- **`R258.7`** (orchestrator) — `258.C6` is fixed here, in the table and the section, with the page's
  existing status labels.

### Task 258 subtasks

Two entries proposed by the activation pass were folded in and keep no separate number: the fixtures
and bench (`258.C1`) into 258.1, and the documents (`258.C2`) into 258.1 and 258.2.

- **258.1 — Remove the branch.** Parser, reversed tests, fixtures, bench, `docs/vt/` and the
  changelog fragment. **Done** in `fa7f0504`. Two interleaved passes of `bench_parse_osc_heavy` and
  `bench_build_snapshot_command_blocks` showed no regression. The `prompts` payload of the former
  keeps its bare `freminal=1`, which was always foreign, so its baseline stays comparable.
- **258.2 — Remaining documents.** `shell-integration/README.md`, `DESIGN_DECISIONS.md`,
  `FUTURE_PLANS.md` B.79, the reason comment in the two scripts, and this section. **Done.**
- **258.3 — Branch review fixes.** The changelog and README name the copies of the scripts a user
  keeps themselves, the case a restart does not fix, instead of tmux, which does not forward these
  markers. The concept page states the rule under "Which tool's markers are used" and allows for an
  `aid=`. `DESIGN_DECISIONS.md` no longer names a script version, which had gone stale. **Done.**
- **258.4 — The kitty shell integration paragraph** (`258.C4`). **Done.**
- **258.5 — Rename the leftover `fid` names** (`258.C5`). Names, test strings and comments only.
  **Done.**
- **258.6 — The kitty page's status for shell integration** (`258.C6`). "Not supported" keeps one entry,
  drag and drop. **Done.**
- **258.7 — Second review's fixes.** The changelog says what a user sees when `fid` identity goes: a
  shell started inside another, both sending the old form, ends the outer command's block early. It
  also names the lost `freminal_move_keys=1`. The kitty page's limits are completed against kitty's
  documentation, and `move-keys=`, which kitty does not document, is dropped from them. One assertion
  that could not fail is removed. **Done.**

### Task 258 cleanup entries

- **`258.C3` — The skill and `agents.md` describe the old form as accepted.** _Surface:_
  activation pass. _Fix:_ step 3 and the matching stop condition in `freminal-shell-integration`, and
  its row in `agents.md`. **Done** in `cd83d5b9` (`R258.4`).
- **`258.C4` — `docs/kitty-protocols.md` says kitty's prompt markers are ignored.** _Surface:_ 258.2.
  _Impact:_ users read that kitty's markers never build command blocks; since Task 145 they do, until
  freminal's own scripts send a marker in that pane. _Fix:_ correct the "Kitty shell integration"
  paragraph. **Done** in 258.4 (`R258.5`).
- **`258.C5` — `fid` survives as a name for the `aid`.** _Surface:_ branch review. _Impact:_ none on
  behaviour; the name refers to an option no longer parsed. _Fix:_ rename it to `aid` in the tests and
  the bench that build a `MarkerKey`. **Done** in 258.5 (`R258.6`). `fid` is left only for OSC 5113 and
  where a test or document names the old form.
- **`258.C6` — `docs/kitty-protocols.md` still listed kitty shell integration as "Not supported".**
  _Surface:_ 258.4. _Impact:_ the summary table and the section it sat in contradicted the corrected
  paragraph. _Fix:_ "Works with limits" in the table, and a section of its own that names the limits.
  **Done** in 258.6 (`R258.7`).

---

## Task 259 — GUI-Originated Changes in Recordings

From `FUTURE_PLANS.md` B.36 (`R140.5`). Reset Terminal and Clear Scrollback change emulator state
on the PTY thread with no FREC event, so a recording spanning either no longer explains the screen
that follows.

Scope: a FREC event for each (or one "user action" event), emitted where the consumer handles them
as `PaneResize` is, with `FREC_FORMAT.md` and `sequence_decoder.py` updated. Task 210 already took
the format to version 3 with compressed blocks, so the lead must confirm whether this needs
another version bump or fits the current one.

**Task 259 absorbs the recording half of `FUTURE_PLANS.md` B.101 (`R81.49`).** A recording stores a
pane's width before the two-column minimum raises it. That is harmless only because every GUI resize
comes from `pane_grid`, which never asks for fewer than two columns; nothing in the recording code
enforces it, so a new sender could record a width the terminal never had. This task is in `pty.rs`
anyway, so it fixes it there rather than leaving it to a cleanup sweep.

**Task 259 owns every pane-topology event (`R265.11`).** A pane move is a GUI-originated change, so
Task 265 adds no event of its own. Its recon found these gaps, by reading the code:

- `PaneSplit`, `FocusChange` and `ZoomToggle`, and the tab events, are defined in `recording.rs` but
  never written. For panes only `PaneClose` and `PaneResize` are.
- `PaneClose` is written only when a pane's child has ended and the pane was not the last in its tab
  (`frame_drain.rs`). Closing a pane with
  the key or the menu (`close_focused_pane`) writes nothing.
- Whether the starting tree is known depends on how the recording was started. One started from the
  GUI stores the whole window, tab and pane tree, with split directions and ratios
  (`build_topology_snapshot`). One started with `--recording-path` begins before any window exists,
  so its topology is empty.
- So with a GUI-started recording a reader knows the tree only until the first change that is not
  recorded: a split, a pane closed by key or menu, or a tab opened or closed. With `--recording-path`
  it never does. A move event is only useful once those are recorded too.

Task 265 adds a second kind of change to cover besides the four moves: "stack with neighbor".

### Task 259 decisions

- **`R259.1` — record the resulting tree, not each action.** One event, `WindowLayout`, carries a whole
  window: its tabs in order, each tab's split tree with ratios, the focused and the zoomed pane. The GUI
  compares the live tree with the last one it recorded and writes the event when they differ; a reader
  replaces that window's tree with it.
  - _A move recorded as an action would make every reader reimplement `move_pane.rs`_, and a test that did
    the same would share its faults and never see them.
  - _The recorder drops events when its queue is full._ A lost action corrupts the tree from then on; a lost
    layout is repaired by the next one. One that could not be queued is tried again.
  - _New code that changes the tree is recorded without a call of its own._ The gaps this task closes are
    event types that were defined and that no code ever wrote.
- **What `R259.1` gives up, on purpose.** Someone debugging a recording will want the cause of a change, and
  it is not in the file:
  - the file shows what the layout became, not which action caused it;
  - a change undone within one frame is not seen;
  - a new pane's output can come before the layout that names the pane, by up to a frame.
- **Three requirements come with it.** The last recorded layout must equal the tree the GUI has, tested and
  proved by breaking the comparison. The decoder must accept output for a pane it has not been told about,
  tested. With recording off the comparison must be structurally free: the recorder is an `Option` that is
  `Some` only while a recording runs, so there is nothing to compare with and no tree is read. What remains
  is one branch on that field.
- **`R259.2` — one source of truth.** `PaneSplit`, `FocusChange`, `ZoomToggle`, `TabCreate`, `TabClose` and
  `TabSwitch` are removed from the Rust types and their numbers (0x05, 0x06, 0x07, 0x09, 0x0A, 0x0B) are
  reserved in `FREC_FORMAT.md`. Nothing is renumbered: every type has an explicit number, and a payload is
  tagged by name. No recording is lost either: a search of the history of the `freminal` crate finds no
  code that ever wrote one, and the same search does find the types that were written. `PaneClose` stays
  and is written for every pane that leaves the tree while its window stays open.
- **`R259.3` — theme and settings changes are out of scope.** They alter neither the text nor the layout.
  Home: `FUTURE_PLANS.md` B.128.
- **`R259.4` — FREC stays at version 3**, and `FREC_FORMAT.md` says that new event types may be added
  without a version change. Run against two hand-built files, the decoder as it was before this task read
  the one marked 3, showing the new events as `Unknown(0x18)` with their contents, and refused the whole of
  the one marked 4. _The cost:_ an older Rust `parse_recording` rejects a file holding an event it does not
  know (read, not run). In this repository only tests and fuzzing call it.
- **`R259.5` — five gaps the recon above missed are in scope.**
  - Divider ratios, tab order, and the roughly 25 places that change the tree, some outside a normal frame.
    `R259.1` absorbs all three: they are differences between two trees, so none needs an event of its own.
  - A pane that starts at its final size sends no resize, so its size was never recorded. Each pane's PTY
    thread now records the size it starts at (259.2).
  - Reset Terminal does nothing to a pane whose child has ended. The event is written only when the reset
    happens: a recording that claims a reset that did not happen misleads, which is worse than lacking it.
- **`R259.6` — the cost of recording is accepted.** What everyone pays is 30 instructions a frame when not recording.
  Recording is opt-in. While it runs, a frame costs 814 instructions when the layout is unchanged and about 14,000
  when it changed, which recurs for as long as a divider is dragged. That is small against any plausible frame; no
  figure is given, because a whole frame has not been measured.
- **`R259.7` — the nesting limit of 128 is accepted, as a named constant with a boundary test.** Its job is to protect
  a reader from a damaged or hostile file.
  - The constant is `MAX_NESTING_DEPTH`. The tests are `layout_nesting_is_accepted_up_to_the_limit_and_no_further`
    (121 splits decode, 122 are refused) and `header_nesting_is_accepted_up_to_the_limit_and_no_further` (119 and
    120), both in `recording_parse_bounds.rs`. The refusal is `DepthLimitExceeded`.
  - `sequence_decoder.py` has no limit of its own and relies on its library's. Checking it for this ruling found that
    `--summary` skipped a layout it could not read and showed an older one as the last. It now says so.
- **`R259.8` — the status goes from `In progress` to `Complete`, without `Pending merge`.** The lifecycle skill asks for
  `Pending merge` once the pull request is open. It is 13 characters, and the status column of the task table in
  `MASTER_PLAN.md` holds 11, so setting it means realigning every row, or `cargo xtask lint-markdown` fails. Task 184
  did realign the table for it (`937c96ac`), and the change to `Complete` realigned it back (`16c43aab`). With several
  branches editing the table, that is a conflict for each. The skill and the document disagree, and that is the
  maintainer's to settle.

### Task 259 subtasks

They run in order, each committed before the next starts. Every new test is proved by breaking the code it
covers.

#### 259.1 — Format: the new event types

_Scope:_ `freminal-terminal-emulator/src/recording.rs`, `freminal-terminal-emulator/tests/recording_parse_bounds.rs`,
`fuzz/src/frec_blocks.rs`, `fuzz/dict/frec.dict`, `fuzz/seeds/frec_parse/`.

- Add `WindowLayout { window: WindowSnapshot }` (0x18), `TerminalReset { pane_id: u32 }` (0x19) and
  `ScrollbackClear { pane_id: u32 }` (0x1A). Remove the six types of `R259.2`; no other number changes.
- `RecordingHandle::try_send` and `try_emit` return `EventQueued::{Queued, Dropped}`. `send` and `emit` keep
  returning nothing: most callers have nothing to do about a drop, and the footer still counts it.
- Tests: the new types round-trip; the removed numbers are unknown; the surviving numbers are pinned; a full
  queue reports `Dropped`; a layout nested too deep to parse is an error and not a crash.
- Fuzz: the harness stops using the removed types, a `WindowLayout` with a NaN ratio takes the place of the
  `PaneSplit` one, and the seed that held removed types is rebuilt with the new ones.

**Done.** Includes `259.C1`. A layout is accepted up to 121 nested splits and a header up to 119.

#### 259.2 — PTY thread: reset, clear, and sizes the terminal really had

_Scope:_ `freminal/src/gui/pty.rs`, `Documents/FUTURE_PLANS.md` (B.101 only).

- `TerminalReset` when the reset happens, `ScrollbackClear` when the scrollback is cleared, each at its place
  in the pane's output. A held pane writes no `TerminalReset`; that case has its own test.
- `PaneResize` is written after the resize, with the size the emulator then has, and once when the pane's
  thread starts, before any of its output.
- Output applied after the child has exited is recorded too (`259.C3`).
- This fixes the recording half of B.101 here and not in a cleanup sweep, as `R81.49` intended. The other
  two places B.101 names keep their triggers.

**Done.** Includes `259.C3`.

#### 259.3 — The layout recorder

_Scope:_ a new `freminal/src/gui/layout_recorder.rs`, `freminal/src/gui/mod.rs` (the module line),
`freminal/src/gui/panes/mod.rs`, and `build_topology_snapshot` in `freminal/src/gui/recording.rs`, so that the
header and a `WindowLayout` are built by the same code.

- `LayoutRecorder` remembers the last layout written for each window, compares it with the live one without
  building a snapshot, and writes `WindowLayout`, then `PaneClose` for each pane that left. It remembers a
  layout only once it was queued.
- Titles, sizes, directories and the window's pixel geometry do not cause an event. A pane's size in a layout
  is the one it was last told, not the one in a snapshot that may not have been published yet.

**Done**, in one commit with 259.4: until something calls the recorder it is unused code, which the lints refuse.

#### 259.4 — Wiring

_Scope:_ `freminal/src/gui/app_impl.rs`, `recording.rs`, `frame_drain.rs`, `mod.rs` and `layout_ops.rs` in
`freminal/src/gui/`.

- Record at the end of every frame and of every pass without one, for every window, and when a window is
  created or closed and a recording starts. A new recording begins with a layout of every window, so a
  file whose layouts are complete can be told from one written before this task.
- The recorder never holds a recording handle: stopping a recording waits until every handle is gone.
- Stopping a recording records the layout once more first, so a change made in that frame, or a layout the
  queue had no room for, is not lost.
- Starting and stopping take effect at the end of the frame, when every window is in the map again (`259.C5`).
- The `PaneClose` written in `frame_drain.rs` goes; the recorder writes it.
- Tests drive each action (split, close by key, menu and child exit, focus, zoom, divider, the four moves,
  stack, and tab open, close, switch and reorder) and require the last recorded layout to equal the live
  tree.

**Done.** Includes `259.C5`, `259.C6` and `259.C7`. `App::update` cannot run in a test, so the call at the end of
a real frame is only read; the hands-on checklist covers it. Splits and new tabs are put in the tree by the
tests themselves, because the real ones start a shell.

#### 259.5 — Cost

_Scope:_ measurement; a benchmark if none covers it. Callgrind counts per frame with recording off and on.

**Done.** Instructions per call (callgrind, two runs each), one window of 4 tabs with 4 panes in the active one:

| Call                                 | Instructions    | Against the base |
| ------------------------------------ | --------------- | ---------------- |
| End of a frame, not recording        | 30              | +0.50%           |
| End of a frame, recording, no change | 814             | +13.7%           |
| End of a frame, recording, changed   | 13,817–14,114   | +233% to +237%   |
| A 16-byte read, before and after     | 13,291 / 13,294 | +0.02%           |
| A 4 KiB read, before and after       | 1,041,9xx both  | under 0.001%     |

The base is chrome staging plus an empty window-command drain, 5,941 instructions. **None of these percentages is a
share of a frame.** The base has no egui layout, shaping, drawing or GL, and no instruction count of a whole frame
exists. What was accepted, and why, is `R259.6`.

#### 259.6 — The decoder, and the first tests it has had

_Scope:_ `sequence_decoder.py`, its new tests, and whatever runs them in CI.

- Layouts printed readably, the two new pane events, `--pane` over layouts, the removed types dropped.
- Tests, among them output for a pane no layout has named yet. The `freminal-frec-decoder` skill makes this
  tool mandatory and it had no tests; the pull request says so.

**Done.** Includes `259.C2` and `259.C8`. `cargo xtask test-decoder` runs the tests, in `cargo xtask ci`, before a
commit and in CI.

#### 259.7 — Documents

_Scope:_ `Documents/FREC_FORMAT.md`, `Documents/DESIGN_DECISIONS.md`, `docs/recording.md`, `changelog.d/`, and the
hands-on checklist in this section.

**Done.** Includes `259.C4`. `DESIGN_DECISIONS.md` also said that mouse moves are debounced, which was never built; it
is corrected.

#### 259.8 — Final review and full verification

A `reviewer` over the whole branch, every finding fixed or scheduled, then `cargo xtask ci`,
`cargo xtask changelog check` and `cargo xtask check-windows`.

**Done.** The review found nothing blocking and eight smaller faults; all are fixed (`259.C10`, `259.C11`, and
corrections to the documents).

### Task 259 cleanup entries

- **`259.C1` — a deeply nested pane tree in a recording overflows the parser's stack.** _Surface:_ 259.1, by the
  test for a layout nested too deep. It predates this task: the file header holds the same tree. _Impact:_ in a
  debug build on a 2 MiB thread, 351 nested splits crash the process, in the header and in a `WindowLayout`
  alike (run). `rmp_serde` stops only at 1,024 levels, and a level costs about 6 KiB of stack. Only tests and
  fuzzing call the parser. _Fix:_ `MAX_NESTING_DEPTH`, 128, for the header and for every event; a layout that
  reached it would need about 120 panes nested in one tab. _Verification:_ boundary tests for both, and a fuzz
  reproducer for each. _Fixed_ in 259.1.
- **`259.C2` — `sequence_decoder.py` crashes on a file whose header is written as arrays.** _Surface:_ 259.1, on the
  seed `v3_nan_float_event`; it did the same before the seed was rebuilt. _Impact:_ a traceback in place of a
  message. Freminal always writes the header with field names, so no recording it made is affected. _Fix:_ say
  that the header is not in the named form and exit 1. _Verification:_ a decoder test over that seed.
  _Fixed_ in 259.6.
- **`259.C3` — a program's last output can be missing from its recording.** _Surface:_ 259.2, by reading.
  _Impact:_ output still queued when the child's exit is noticed goes to the screen (`drain_after_child_exit`)
  and not to the recording. _Fix:_ one helper records and applies a chunk, on both paths. _Verification:_ a test
  with output queued behind the exit, for a pane that closes and for one that is held. _Fixed_ in 259.2.
- **`259.C4` — the notice in a held pane is not in the recording.** _Surface:_ 259.2, by reading. _Impact:_ the
  screen shows how the child ended, and no event explains that text. It is Freminal's own and not the
  program's, so recording it as output would mislead. _Fix:_ `FREC_FORMAT.md` says so. _Verification:_ reading.
  _Fixed_ in 259.7.
- **`259.C5` — a recording started from the GUI lacks the window it was started in.** _Surface:_ 259.4, by
  reading. The recon above says such a recording stores the whole tree; that is wrong for this window.
  _Impact:_ `update()` takes the window being drawn out of the map, and the header is built from the map in the
  middle of that frame. With one window open the header describes nothing. _Fix:_ the toggle is carried out at
  the end of the frame. _Verification:_ a test that toggles with the window out of the map: with
  the old code the header had no window. _Fixed_ in 259.4.
- **`259.C6` — a startup layout's first window may be announced twice.** _Surface:_ 259.4, by reading.
  _Impact:_ two `WindowCreate` events for one window. _Fix:_ each way of building a window writes it once.
  _Verification:_ from reading, and a step in the hands-on checklist: the code needs a real window. _Fixed_ in
  259.4.
- **`259.C7` — starting a recording can destroy the one before it.** _Surface:_ 259.4, by reading. _Impact:_ a
  file is named after the second it was started in and an existing file is truncated, so stopping and starting
  again within one second loses the first recording. _Fix:_ the name is reserved, with a number added when it
  is taken. _Verification:_ a test with two recordings in the same second. _Fixed_ in 259.4.
- **`259.C8` — `sequence_decoder.py --summary` crashes on a header whose layout has the wrong shape.** _Surface:_
  259.6, by reading. It predates this task. _Impact:_ a traceback in place of the summary, for a file Freminal
  did not write. _Fix:_ show the value and carry on. _Verification:_ decoder tests. _Fixed_ in 259.6.
- **`259.C9` — the dev shells load `msgpack` built for another Python.** _Surface:_ 259.6. _Impact:_ `python3` is
  3.14 and the package is the 3.13 one, so its compiled part is not used and decoding is slower. The results
  are right. _Scheduled:_ `FUTURE_PLANS.md` B.129, because it changes `flake.nix`, after which every open shell
  has to be entered again.
- **`259.C10` — the last layout can be missing when a window or a recording ends.** _Surface:_ the final review,
  which reproduced it. _Impact:_ if the queue was full on the last pass, the layout was tried once more at most:
  not at all when a window closed or the application quit, and once when a recording was stopped, where 8 of 20
  stops lost it. The test for quitting did not follow the real order, so it passed. _Fix:_ a window's final layout
  waits for room, up to a limit. _Verification:_ tests with a full queue for all three endings. _Fixed_ in 259.8.
- **`259.C11` — `sequence_decoder.py` crashes on output that is not a list of bytes.** _Surface:_ the final review,
  over 510 damaged files. Most of it predates this task. _Impact:_ a traceback, for a file Freminal did not write.
  _Fix:_ show the value; with `--raw-pty`, warn and exit 1. _Verification:_ decoder tests. _Fixed_ in 259.8.
- **`259.C12` — stopping a recording can freeze the window if the disk is stuck.** _Surface:_ 259.8, by reading. It
  predates this task. _Impact:_ `stop_recording` joins the writer thread on the GUI thread with no time limit.
  Quitting has one, of 2 seconds. _Scheduled:_ `FUTURE_PLANS.md` B.130: the toast that says whether the file is
  complete needs the result of that wait, so the fix changes when it appears.
- **`259.C13` — the tests of the frame hook passed without it.** _Surface:_ CodeRabbit on #765, for one test. _Impact:_
  since `259.C10` a stop writes the last layout itself, so with `record_layouts` removed from `finish_recording_pass`
  every test that an action is recorded still passed (run). The tests for a pass without a frame and for a new window
  had the same shape (run). _Fix:_ the test helper that stops a recording removes the recorder first, so a stop can write
  nothing for any test that uses it. Each action is also followed by a second change in its own frame, and the file
  must hold all three layouts in order. The order inside a stop, the panes losing the recording before the last layout
  is written, now has a test too. _Verification:_ each of the four `record_layouts` calls that a test reaches was
  removed, and the order in a stop reversed; each failed at least one test. The call to `finish_recording_pass` in
  `App::update` is still covered only by the hands-on steps. _Fixed_ in 259.8.

### Task 259 hands-on steps

For the maintainer's validation run of v0.14.0, on a build of `main`. **No one has done any of this in a real window
yet** (2026-12-30). No test calls `App::update`: removing its call to `finish_recording_pass` failed no test, and then
steps 1, 2 and 4 record no layout and the recording key does nothing.

"Before" says whether the step would also fail without Task 259, that is on `11dad194` or v0.13.4.

**Setup.** Run the steps from a checkout, in its dev shell, which has what the decoder needs. "Decode it" means
`python3 sequence_decoder.py --recording-path=FILE --events-only`, with the path from the toast or the command line. The
decoder prints `|` for panes side by side, `/` for one above the other, `*` for the focused pane.

1. **A recording started with a key follows the layout.** _Do:_ start Freminal with one window and press `Ctrl+Shift+R`.
   Split to the right, split down, drag a divider, zoom and unzoom a pane, move a pane, and focus another. Open a second
   tab, switch back, drag it to another place, and close it. Close a pane with its key. Press `Ctrl+Shift+R` and decode
   the file. _Expect:_ a `WindowLayout` line for each step, matching what was on screen, and a `PaneClose` after the one
   where a pane or tab went. The last layout is the window as you left it. _Before:_ **fails:** no such lines.
   From reading.
2. **The same with `--recording-path`.** _Do:_ `freminal --recording-path ~/zz-259.frec`, split once, open a tab, quit.
   Decode it. _Expect:_ one `WindowCreate`, then a layout with one pane, then one for the split and one for the tab, and
   no warning about truncation. _Before:_ **fails:** no layouts. From reading.
3. **The starting layout has the window in it.** _Do:_ `--summary` on the file from step 1. _Expect:_ the window with its
   tab and pane, and its last layout below. _Before:_ **fails:** no window at all. A test shows it.
4. **A startup layout with two windows is announced once each.** _Do:_ save a layout with two windows, start with
   `--layout` and `--recording-path`, quit, decode it. The same with a restored session. _Expect:_ exactly two
   `WindowCreate` lines, with different numbers, and a layout for each window. _Before:_ **may fail:** the first window
   twice. From reading.
5. **Reset and clear.** _Do:_ while recording run `seq 200`, use Clear Scrollback, run `seq 3`, use Reset Terminal, type
   `echo hi`. Decode without `--events-only`. _Expect:_ `ScrollbackClear` between the outputs of the two `seq`, and
   `TerminalReset` before `echo hi`. _Before:_ **fails:** neither line. From reading.
6. **A reset in a pane that is held open.** _Do:_ start with `--hold` and `--recording-path` and a program that ends at
   once, such as `true`. Use Reset Terminal, then quit and decode. _Expect:_ the message that nothing was reset, and no
   `TerminalReset` line. _Before:_ no line either. This checks that the recording does not claim a reset.
7. **Two recordings in one second.** _Do:_ press `Ctrl+Shift+R` three times quickly, as separate presses, wait a moment,
   and press it once more to stop the second recording. _Expect:_ two files. If the first and third press fell in the same
   second, the second file ends in `-1.frec`; if not, try again. Both decode. _Before:_ **fails:** one file. A test shows
   it.
8. **Two windows.** _Do:_ while recording, open a second window, split in it, close it, then split in the first.
   _Expect:_ each layout names its own window, `WindowClose` for the second, and no `PaneClose` for the panes that went
   with it. _Before:_ **fails:** no layouts. From reading.
9. **Nothing changes when not recording.** _Do:_ use Freminal without recording, and leave one window idle while another
   records. _Expect:_ no difference in feel, and the idle window causes no processor use. _Before:_ the same.

**Known gaps. Not faults if you meet them:** a theme change, a tab's custom name and tab groups are not in the file
(`B.128`), and a new pane's first output may come just before the layout that names it.

---

## Task 262 — Modern-Look Retrofit

**New at activation (`R140.2`).** Adopts Task 261's painters across the surfaces that already
exist: the Settings modal, the search bar's popup frame, the menu bar and context menus.

It runs **last** deliberately. Tasks 79 and 83 add new Settings and palette surfaces, and 261's
painters mean those are built in the idiom rather than retrofitted into it; running 262 before
them would restyle surfaces that are about to change. Each adoption is hand work with contrast
tests per theme and per profile.

**Blocking requirement for v0.14.0 (`R261.9`): the Settings window uses the same chrome font as the
rest of the UI.** Task 261 gives the main window a new chrome font, but the Settings window has its
own egui context that never receives the chrome fonts. v0.14.0 must not ship with the two in
different fonts. Meeting this also resolves `FUTURE_PLANS.md` B.21, whose font sample is drawn in
the wrong face for the same reason.

**Condition on that, from Task 79's recon (`R79.4`): the chrome fonts must be refreshed while the
Settings window is open, not only when it is created.** B.21's symptom is that the font tab's sample
ignores the family the user has just drafted. Setting the fonts once at window creation gives the
Settings window the right face but leaves the sample showing the committed family, so **B.21 would
survive a fix that satisfies `R261.9`.** Task 79 declined to pull B.21 in for exactly this reason:
the work is the same work, and it belongs here.

Also scheduled here from Task 261: `261.C5`, the resize readout's hard-coded colours.

The lead's open question (`Q262.x`), how far to go on the menu bar, is answered by `R262.1`.

**262.1 started ahead of the rest** (2026-12-31), because `R261.9` and `R79.4` already rule it.

### Task 262 rulings (2026-12-31)

- **`R262.1` (orchestrator) — the menu bar and the context menus stay as they are.** They already follow
  the theme, and a height change there resizes every terminal, so restyling them would reflow the user's
  text. Task 82's footer and labels are left alone too.
- **`R262.2` (orchestrator) — the "Drop files here" overlay takes theme colours**, with contrast tests per
  theme and per profile. If a bundled theme cannot give legible text there, report it; do not pick a
  colour that is nearly legible.
  **Amended the same day: a light theme-coloured scrim, with the text on an opaque card.** Text straight
  on a scrim needs 93 to 96% opacity to reach 4.5:1 over any content in `solarized-light`,
  `everforest-light` and `solarized-dark` (calculated), which would hide the terminal the drop is aimed
  at. On an opaque card all 27 themes reach it; the lowest is 4.99:1.
- **`R262.3` (orchestrator) — the Presets list is one Tab stop, and the arrow keys move within it.** Tab
  must still leave the list, and both directions are tested. For the startup layout: if the value is a
  draft that Cancel reverts, the arrows select there too; if it is applied at once, they only move the
  highlight. Say in the commit which it is.
  **Settled the same day:** in the Presets list the arrows also select. The startup layout is a combo box,
  already one Tab stop, and its value is a draft that Cancel discards, so it is left alone.
- **`R262.4` (orchestrator) — the search bar's buttons become icons and keep their tooltips.** The glyphs
  must come from a bundled face, checked with the fallback chain unavailable.
- **`R262.5` (maintainer) — the Settings tab strip becomes pills matching the main tab bar**: the same 15
  tabs in the same order. One painter decides what a pill is; a second one that looks like it is not
  acceptable. Check the narrowest window, both profiles, the longest name and a translated length.
  The rule for a tab's text colour (`tab_text_color`) moves from `menu.rs` into `chrome_paint/`: a move,
  not a rewrite, and the main tab bar uses the moved function, so there is one copy.
- **`R262.6` (maintainer) — the resize readout becomes a theme card**: theme fill, rounded, chrome font,
  fading as now. It closes `261.C5`. It must not become a toast: no placement, category, routing field or
  `push_positioned`. It is drawn during a drag, so its cost per frame is compared with what it replaces.
- **`R262.7` (maintainer, 2027-01-01) — the live re-facing stays** (answers `Q262.1`). A drafted font
  previews everywhere, the Settings window included. It already behaves that way, and the maintainer
  likes it. Nothing changes.
- **`R262.8` (orchestrator, 2027-01-01) — the readout's card is accepted at its measured cost** (answers
  `Q262.2`): `dragging` -11%, `fading` -48%, `steady` +40%. That +40% is 0.97 µs, 0.006% of a 16.7 ms frame:
  a percentage of a microsecond is not a cost. The frames that do the most work, a changing size and the
  fade, became cheaper. `steady` is still no dearer than `fading`; it is a drag that has not crossed a
  cell, and the readout while it lingers. The shadow stays: without it `steady` is still 15% up, and a card
  like the rest of the chrome is the point of the task. The accessibility node is required.
- **`R262.9` (orchestrator, 2027-01-01) — `262.C5` is fixed here**, with leave to change `app_impl.rs` for
  that alone: damage when the prompt appears, goes or moves, classified first and not presented in full
  without a reason. `262.C6` is not fixed here; it goes to `FUTURE_PLANS.md` C.4.
- **`R262.10` (orchestrator, 2027-01-01) — the readout's block leaves `app_impl.rs` so that it can be
  tested** (`262.C9`). This replaces `R262.9`'s limit for that purpose alone. It is a move with no change of
  behaviour, and the test must fail both with the readout's call deleted and with its opacity fixed.
- **`R262.11` (orchestrator, 2027-01-01) — the gallery is fixed for ordinary widths, in one attempt**
  (`262.C7`): every sample visible without scrolling sideways from 800 points up. Content lost in narrower
  windows is accepted.
- **`R262.12` (maintainer, 2027-01-01) — Add, Duplicate and Delete acting behind the unsaved-changes prompt is
  Task 295, v0.15.0**, an audit of the whole Settings window. It is not fixed in 262.5. **Reversed for the Presets
  buttons by `R262.17`:** it rested on the fault being in released versions, and it is in none.
- **`R262.17` (maintainer, 2027-01-01) — the Presets buttons are fixed here, as 262.9; the audit stays Task 295.** No
  released version has presets, so v0.14.0 would be the first with the fault, and it destroys what the user made: Delete
  behind the prompt, then Save. A defect in work the version created is in scope for that version. Which controls a
  prompt should stop in general is an audit, and stays later work.
- **`R262.18` (orchestrator, 2027-01-01, not the maintainer, who can overrule it) — the same fault is fixed wherever
  else in the Settings window something the user made is lost**, as 262.10. It extends `R262.17` on the maintainer's own
  reason: custom themes are new in v0.14.0 as well, and Delete behind the prompt, then Save, lost one. If another tab
  has the same pattern it is fixed there too. Task 295 keeps the controls that act and lose nothing.
- **`R262.13` (orchestrator, 2027-01-01) — the hovered tab's text colour is fixed, in both tab strips.** This amends
  `R262.5` from "a move, not a rewrite" to "a move, except the hover colour". 262.6 had made that colour worse in
  Settings, so it is this task's to fix, and both strips share the one rule.
- **`R262.16` (orchestrator, 2027-01-01) — 262.7 is dropped,** because its premise is false: a field has the theme's
  padding since egui 0.37 at the latest, and 262.7 as written would make Modern's tighter and make them jump by 4 points when hovered
  or focused. A jump is a defect and not a style. The unused function and its theme values are deleted rather than left
  as a knob that does nothing. The measurements are in 262.7.
- **`R262.14` (orchestrator, 2027-01-01) — `262.C10` is fixed here, as an exception to the cadence contract.** It is an
  old fault, so by the contract it is patch material. The orchestrator ruled it into v0.14.0 all the same (`R294.3`): a
  question that cannot be read is not polish. The exception is the orchestrator's, not the maintainer's. The clause
  that puts an old fault in scope when the version's own new behaviour is incorrect without the fix does not cover it:
  nothing Task 262 builds depends on the prompts, so 262 only walks past this fault.
- **`R262.15` (orchestrator, 2027-01-01) — `262.C11` goes to v0.14.1,** the first patch. `262.C12` and `262.C13` go with
  it if its budget has room.

### Task 262 breakdown (2026-12-31)

| Order | Subtask                                  | Main files                                                                      |
| ----- | ---------------------------------------- | ------------------------------------------------------------------------------- |
| 1     | 262.2 Drop overlay and resize readout    | `chrome_paint/`, `terminal/widget.rs`, `app_impl.rs`                            |
| 2     | 262.3 Picker rows                        | `select_list.rs`, `command_history.rs`, the two pickers, `command_palette.rs`   |
| 3     | 262.4 Search and command history buttons | `search.rs`, `command_history.rs`, `icons.rs`                                   |
| 4     | 262.6 Settings pills, headings and help  | `settings.rs`, `theme_editor_panel.rs`, `menu.rs`, `chrome_paint/`              |
| 5     | 262.5 Presets list                       | `settings_presets.rs`, `settings_theme.rs`, `theme_editor_panel.rs`             |
| 6     | 262.7 Text-field padding (dropped)       | none: `R262.16`                                                                 |
| 7     | 262.8 Close-out                          | plan, docs, changelog                                                           |

- **One editor at a time.** 262.3 and 262.4 both edit `command_history.rs`, 262.5 to 262.7 all edit the
  Settings files, and 262.7 returns to files of 262.3 and 262.4. The subtasks do not run in parallel.
- **Task 284 lands before 262.4.** The search bar's border is drawn at its old size after a resize, and
  262.4 changes the button widths that depends on. If 284 is not merged when 262.4 is reached, 262.6 and
  262.5 go first.
- **262.3 does not wait for Task 82.** The only overlap is a few lines of `command_palette.rs`.
- **Every subtask:** contrast of at least 4.5:1 for its text in every bundled theme and both profiles, a
  `widget_info` entry for newly painted text, no change to `build_visuals`, no new config option.

#### 262.2 — The drop overlay and the resize readout

- **What:** one painter in `chrome_paint/` draws a centred label on `card_frame`, with an opacity for the
  fade. The "Drop files here" overlay uses it over a light theme-coloured scrim (`R262.2`), and the resize
  readout uses it in place of its white-on-black box (`R262.6`, closes `261.C5`).
- **Not:** no toast machinery; no other change in `app_impl.rs`; not `FUTURE_PLANS.md` B.101,
  whose readout half 96.4 already fixed and whose `pty.rs` half is outside this task.
- **Verified by:** contrast tests; the fade reaches zero; the shown size is still never under two columns; the
  readout's cost per frame against the box it replaces.
- **Status: done (2027-01-01).**
- **Built:** `card_label` in `chrome_paint/card_label.rs` is the one painter. `drop_prompt.rs` uses it over
  a scrim of the theme's background at 40%, and `size_readout.rs` uses it for the readout, which closes
  `261.C5`. The scrim, the card and its shadow stay inside the pane.
- **What can show them:** the prompt needs files held over the window, which no program's output can cause.
  The readout follows any change of the window's size. With `[security] allow_window_ops` on, which it is not
  by default, a program can ask for one (XTWINOPS), and so choose when the readout shows and its two
  numbers. That was so before this subtask.
- **Platform:** on native Wayland winit 0.30 reports no file drags at all: no hover, no drop. The prompt
  cannot appear in a real pane there, so the style gallery draws the same prompt for checking by eye.
- **Contrast of the text on the card:** at least 4.5:1 in all 27 themes, the same in both profiles. Lowest:
  `solarized-light` 4.99, `everforest-light` 5.18, `solarized-dark` 5.61, `ayu-light` 5.99. Straight on a
  scrim those first three would need 96, 94 and 93% opacity; a test holds that too.
- **Damage:** nothing changes. Every frame with the readout on screen, and the one that removes it, is
  already presented in full, so the card's shadow is covered. The overlay had a gap of its own, now closed (`262.C5`).

**The readout's cost (`Q262.2`, answered by `R262.8`): more than 2% over the box while the size stands still.** The
new benchmark `size_readout_bench` times a whole frame that holds only the readout (an empty one is
1.6 µs). Medians of five interleaved passes on a quiet machine, two for the last column:

| Benchmark  | Old box | Card    | Change | Card without its shadow |
| ---------- | ------- | ------- | ------ | ----------------------- |
| `dragging` | 6.59 µs | 5.88 µs | -11%   | 5.52 µs                 |
| `fading`   | 6.52 µs | 3.42 µs | -48%   | 2.89 µs                 |
| `steady`   | 2.44 µs | 3.41 µs | +40%   | 2.80 µs                 |

- `dragging` changes the size on every frame; `steady` repeats one size, as most frames of a slow drag do
  and as the readout does while it lingers.
- The rise is the shadow, the border and the accessibility node. Without all three the card costs what the
  box did (2.47 µs), so no trimming that keeps them gets under 2%.
- It is 1 µs of a 16.7 ms frame, 0.006%. Accepted.

**Hand checks for 262.2.** Each line says what a failure looks like.

1. _The prompt, in the gallery._ Run `cargo run -p freminal --example chrome_gallery`.
   - Drag the window between its opening width and about 800, from either edge. **Fails if** any sample is
     cut off, missing, covered or unreadable, if the preview covers the controls, or if no scroll bar shows
     (`262.C7`). Much narrower than that, losing content is accepted.
   - Scroll down to "Prompt shown while files are held over a pane". **Fails if** it cannot be reached. Step through `solarized-light`,
     `everforest-light`, `solarized-dark` and your own theme, in Modern and in Retro. **Fails if** the words
     are hard to read over either the black or the white half, if the small text under the scrim can no
     longer be made out, or if any shadow or border shows outside the black and white area.
2. _The prompt, in a pane._ **Not on native Wayland**, where winit reports no file drags; check 1 stands in
   for it. On macOS or Windows, or under X11 with `env -u WAYLAND_DISPLAY freminal`: split the tab and hold a file over
   one pane. If nothing appears at all, that is probably `262.C6`, and
   this check has shown nothing: `262.C5` then rests on its automated test alone. **Fails if** the prompt
   is not centred in that pane, if it touches the other pane, or if it stays after the file is dragged away.
3. _The readout._ Drag a window edge slowly, then quickly, over a screen full
   of bright text. **Fails if** the numbers jump sideways as they change, lag behind the edge, or leave any
   trace of the card or its shadow behind, above all below and to the right of it.
4. _The fade._ Let go and watch: it holds for about 0.65 s, then fades for 0.25 s. **Fails if** it blinks
   out instead of fading, if the text, border or shadow outlasts the card, or if a faint outline remains.
5. _The smallest size._ Make the window as narrow as it goes. **Fails if** the readout ever shows 1 or 0
   columns.
6. _The styles._ Repeat 3 and 4 in Retro and in a light theme. **Fails if** the card is white on black in a
   light theme, if Retro has round corners, or if Retro's text is not in the terminal's font.

#### 262.3 — Picker rows in the chrome idiom

- **What:** the command history, the layout picker and the preset picker draw their rows as
  `RowDrawing::Item`, as the command palette does: rounded, roomier, highlighted on hover.
  `RowDrawing::Plain` then has no user and is deleted, with `plain_row` and `list_row`.
- **Not:** the hints surface is left alone.
- **Watch:** a `Plain` row's closure draws the whole row, and an `Item` row's closure draws only what
  stands at the right of the label, so each list's row content is divided again.
- **Also here: `293.C2`**, a shortened command palette label that has no tooltip. Task 293 left it for this subtask.
- **Verified by:** the list tests in both shapes; in each list, a long entry is cut and does not push out
  what stands at its right; unavailable rows stay unchoosable; keyboard and pointer choose as before.
- **Status: built (2027-01-01); the hand checks below are the maintainer's.** `RowDrawing` went with `Plain`. A list
  now takes `ItemRows`: a shape, which no list can leave out, and what stands beside a label.
- **What stands at the right:** the history has the command's status, layouts their description, and the two preset
  lists what the preset sets, after "current" for the pane's own.
- **A preset's second line is gone.** A chrome row is one line tall, so what the preset sets shares the line with the
  name. In the widest list that leaves about 400 points beside a short name; the "No preset" row is whole, and a preset
  that sets many things is cut sooner than before. The pointer shows the whole of it. The keyboard does not.
- **Who gives way when both are long:** in the palette the shortcut, as before. In the other lists the text at the
  right keeps a third of the row at least, because a user may give a name of any length.
- **That text is in the row's own colour,** not egui's weak one, which is under 4.5:1 in 15 of the 27 themes.
- **`293.C2` is done in the shared row,** so the lists in Settings and the theme editor have the tooltip too. It is
  shown in every state, greyed rows included, and only over the label: what stands at the right has its own.
- **A test changed meaning.** `a_picker_can_be_read_without_scrolling_down_to_a_narrow_window` allowed a cut shortcut
  only. It now allows any text at the right of a label, and only where the row has no room for the whole of it.
- **Tests mutated:** 21 deliberate breakages, 19 caught. The two that are not:
  - the history always drawn in Modern's shape by `app_impl.rs`, which no headless test runs. 262.4 removes the
    argument, so that there is nothing left there to get wrong;
  - a greyed row's click not refused by the list. It changes nothing: the row itself never reports one.
- **What the tests cannot see, left to the hand checks:** whether the rows look right beside the palette's, whether
  they are too tall, and whether a cut text and its tooltip are any trouble in use.

**Hand checks for 262.3.** You need a few layouts, one with a description, and two or more presets that set a shell or a
theme. Open the command palette once first: it is what the lists should look like.

1. _The look._ Open the command history, the layout picker, New Tab with Preset and Switch Preset, in Modern and in
   Retro. **Fails if** the rows differ from the palette's in height, corners or outline, if no row lights up under the
   pointer, or if the text at the right of the highlighted row is hard to read.
2. _The history's status._ Run `true`, then `false`, and open the command history. **Fails if** `true` does not have
   OK at its right edge, `false` does not have ER, or a command from an earlier session has either. This needs
   freminal's shell integration.
3. _A long command._ In a window of ordinary size run `echo` followed by about 200 letters and open the history. **Fails if** the command does not
   end in "…", if its OK is pushed out of the row, or if resting the pointer on the command does not show all of it.
4. _The pane's preset._ Give a pane a preset, then open Switch Preset. **Fails if** that row does not say "current" or
   is not the highlighted one. In a narrow window the text at the right may end in "…"; that is not a failure.
5. _Choosing._ In each list choose one entry with the arrows and Enter, and another with a click near its right
   edge. **Fails if** anything but the entry you chose happens.

#### 262.4 — Search bar and command history buttons

- **What:** the search bar's previous, next and close buttons and the command history window's `X` become
  icons and keep their tooltips (`R262.4`). Close is the shared `close_button`; previous and next are new
  `ChromeIcon`s. Each gets an accessible name.
- **After:** Task 284, and 262.3, which edits `command_history.rs` too.
- **Verified by:** each codepoint is in the bundled face alone; the search bar is no wider than before; a
  click and the keys do what they did.
- **Status: built (2027-01-01); the hand checks below are the maintainer's.** Previous and next are
  `ChevronLeft` and `ChevronRight`. Both close buttons are `card_close_button`: the cross of a tab, always shown,
  which closes on a click whenever it appeared.
- **The chrome theme is kept with the egui context** (`apply_chrome` stores it, `chrome_theme` reads it). The search
  bar is drawn by the terminal widget, which knew no `GuiTheme`. The command history reads its shape there too,
  and no longer takes it as an argument, and a test runs the frame's own style step to see that the profile reaches it.
- **Damage:** none new. The buttons are inside the rectangle the bar already reports, and a pointer on any of the
  three still reports that a tooltip may reach outside it.
- **Tests mutated:** 15 deliberate breakages. 13 were caught at first, and the other two after the tests were sharpened:
  - _the cross drawn in the colour of the window._ The test compared the theme's text colour with the window's background
    and never looked at what was painted. It was testing the theme, not the button. It now reads the colour of the
    painted cross;
  - _the command history's button without its tooltip._ The test found the button by its accessible name and clicked it.
    The search bar's tooltips had a test, and this one was taken to be covered by it. It now rests the pointer there.
- **A review of 262.3 and 262.4** found nothing blocking. Fixed: in Retro the close button was 8 points shorter than the
  buttons beside it; nothing tested that a window's own style step stores the chrome theme, nor the cross under the
  pointer; two hand checks and a changelog fragment were wrong or vague. It broke the code in two ways the tests had
  not noticed. Both are now caught. Not a fault: the label and the text beside it are measured in different text
  styles, because each is drawn in its own.
- **The cross is held to 3:1,** the measure for a symbol, in every theme, with and without the pointer. At rest it is
  under 4.5:1 in four themes, 3.68 at worst.
- **Hand checks**, in Modern and then in Retro:
  1. Open search and type a word that is on the screen several times. _Fails if_ previous, next or close is an empty
     box, a letter, or cannot be told from the bar; or if the left arrow does not go to the previous match and the
     right arrow to the next. Another font or size than the text beside them is right.
  2. Rest the pointer on each of the three. _Fails if_ no tooltip appears, or if a piece of one stays on the terminal
     after the pointer has left.
  3. Click the cross of the search bar, and that of the command history. _Fails if_ either stays open.
  4. Make the window as narrow as it goes and open the command history. _Fails if_ the cross is cut or is over the
     title.

#### 262.5 — The Presets list

- **What:** `one_stop_list`, `keys_in_lists` and their types such as `ListInput` move out of
  `settings_theme.rs` into a module both tabs use (`theme_editor_panel.rs` imports them too), and the Presets list draws its rows with `item_row_with_stop`: one Tab stop, and the arrow keys
  move and select (`R262.3`). Closes B.124.
- **Verified by:** Tab and Shift-Tab leave the list; the arrows stop at its ends; the Theme tab's own
  tests pass unchanged.
- **Status: built (2027-01-01), in two steps; the hand checks below are the maintainer's.**
  1. _The move._ `one_stop_list.rs` holds the lists, with `list_inputs` for what the Theme tab did to read the
     keys for its four. No test of either tab or of the theme editor was changed, and all passed.
  2. _The Presets list._ Its rows are `item_row_with_stop`. The arrows, Home and End select, in the frame of
     the key. So does a screen reader's request to focus a row, except behind the prompt. The tab's older
     tests pressed Tab to reach a preset; they now use the arrows, and check what they did before.
- **Behind the prompt about unsaved changes** the list holds still, as the theme lists do: no key and no click on
  a row changes the selection. Before, a click did. Add, Duplicate and Delete below it still act, as they did
  before this subtask: Task 295 (`R262.12`).
- **The focus shows as a ring inside a selected row** (`item_row_with_stop`). Here the row with the focus is
  always the selected one, and a selected row looked the same with the focus as without, so Tab arriving could
  not be seen: a fault this subtask brought in, found by its review. It is drawn in the padding: nothing moves.
- **The fix improves the Theme tab too.** Its lists and the theme editor's share the rows, so their selected row now
  shows the focus as well, which it did not before. Hand check 1 therefore covers more than the Presets list.
- **Focus and selection stay together.** A reload selects the first preset, and a save refused from the prompt
  selects the one to fix. A focus in the list then goes to that row.
- **A name too long for its row** is cut with an ellipsis. Before, it wrapped and its row grew. The name box
  holds it whole.
- **Not changed:** a managed or read-only config lists its presets as plain text, as before.
- **Damage:** none. The Settings window always presents in full.
- **Tests mutated:** 31 deliberate breakages, 29 caught. The first review found eight the first tests let through,
  among them text in the colour of its row, rows overlapping by 5 points, and the next preset's environment values
  shown for one frame. Six of those are now caught. The two that are not:
  - a row identified by its place and not its name. No visible effect was found: the focus now goes to the
    selected row in any case;
  - a value written to the log. No test looks for it; no such call exists.
- **The second review** found Retro's ring touching the row's border on two sides at 100% scale, both being one
  colour, and the ring's test blind to it. The gap is now 2 points there, and the test checks it and the corners.
  That last change (`340e6e60`) came after the second review; the close-out review looked at it and found it sound.
- **Accepted:** a Tab pressed in the very frame of a reload only moves the focus to the selected row. A reload
  comes from another window, and the next Tab works.
- **What the tests cannot see, left to the hand checks:** whether the selected, hovered, focused and resting
  rows can be told apart and read in a given theme; whether the list looks like the theme lists; how scrolling
  to a row feels; anything drawn over a row.

**Hand checks for 262.5.** Open Settings, Presets, with at least three presets. Each line says what a failure
looks like.

1. _One stop._ Click in the "Name" box, then press Shift+Tab until a thin ring appears inside the highlighted
   preset, and Tab once. **Fails if** no ring appears, if it is hard to see in Modern or in Retro, if it crosses
   the name or runs into the row's border on any side, or if that Tab goes to another preset and not to "Add". Then reach the
   selected theme in a Theme tab list with Tab: **fails if** it shows no such ring.
2. _The arrows._ With the ring in the list press Down past the last preset, Up past the first, Home and End.
   **Fails if** the highlight leaves the list or wraps round, if two rows are highlighted even for a moment, or if
   the name box below shows another preset than the highlighted row.
3. _The look._ Compare with the lists on the Theme tab, in Modern and in Retro, and in a dark and a light
   theme. **Fails if** the rows differ in height, corners, outline or spacing, if you cannot tell the selected
   row from the one under the pointer, or if a name is hard to read on the highlight.
4. _The pointer._ Move over the rows and click one. **Fails if** no row lights up under the pointer, if the
   cursor is not a hand, if anything in the list moves, or if the click selects another row.
5. _Renaming._ Select the first preset and type a new name that sorts last. **Fails if** its row moves while you
   type, or does not move to its place once you press Tab.
6. _The prompt._ Change a preset's command, go back to the list with Shift+Tab so that the ring shows, and close
   the window so that it asks about unsaved changes. Press Down, then click the right end of another row.
   **Fails if** the selection or the ring moves.
7. _Narrow._ Give a preset without environment variables a very long name and make the window narrower than it
   opens. **Fails if** the name does not end in an ellipsis, if its row is taller than the others, or if a horizontal scroll bar appears along the
   bottom of the tab. The one under the tab names is there anyway.
8. _Reload._ With the ring on the last preset, choose Session, then Reload Config in a terminal window, and go
   back to Settings. **Fails if** two rows are highlighted, or if the next Down does not start from the highlighted one.

#### 262.6 — Settings: tab pills, one heading style, one help-text style

- **What:** the tab strip becomes pills drawn with `ChromeShape::item_frame`, and `tab_text_color` moves
  into `chrome_paint/` (`R262.5`). Across all 15 tabs there is then **one heading style and one help-text
  style**. Headings are now drawn two ways (`ui.heading` and strong labels), and help text as weak, weak
  and small, or plain labels.
- **Size:** the headings and help text are the larger part, done by hand tab by tab.
- **Watch:** a test in `settings.rs` finds group titles by searching the source for `.heading(` and
  `.strong(`. It must be taught the new helper, or it will pass while checking nothing.
- **Known:** the Settings window has no minimum size. None is added here; if the strip cannot work below
  some width, that is reported as its own decision.
- **Verified by:** a headless look at every tab in both profiles, at 600 pt wide and much narrower, for
  text that is cut, elided or overlapping; the longest tab name and a translated length; every pill state.
- **Status: built (2027-01-01); the hand checks below are the maintainer's.**
- **Pills:** `label_tab` in `chrome_paint/tab.rs`, on `ChromeShape::item_frame`. `tab_text_color` and
  `resting_look` moved there from `menu.rs` unchanged, and both strips use them. Each tab is still a Tab stop of its
  own; the focus shows as the hover look, and on the active tab as the ring of `262.5`.
- **In view:** a tab reached by keys, or one Settings opens on, is scrolled into view. Before, it could be outside a
  narrow strip. So is the active tab when the window gets narrower or the tabs wider, as they do in Retro. The strip
  is not pulled back when the user scrolls it.
- **Text:** `section_heading` and `help_text` in `chrome_paint/prose.rs`. Help text is the faintest mix of the text
  and window colours that reaches 4.5:1, on an opaque window (see-through is `262.C16`). It is as large as a label
  everywhere; the Startup tab's was smaller.
- **Found here, and fixed for Settings: strong text is invisible in most dark themes.** egui gives it the colour for
  text on the accent, which is the window's own colour there: 1.33:1 or less in 19 of the 27 themes. It hid the
  Startup tab's three group titles and its layout names, the preset names of a managed config and the colour's name in
  the theme editor, which is now a heading. egui's weak text, which most help used, was under 4.5:1 in 15 themes.
- **Source guard:** the title scan knows the new helper, every `SettingsGroup` must have exactly one heading, and the
  four Settings files may not use egui's strong, weak or small text.
- **Not met for a config that cannot be changed.** Its whole tab is disabled, which egui shows by fading: help is as low
  as 1.95:1 and headings 2.01:1. Help alone could be kept bright, but would then stand
  out more than the settings it explains. It is in `262.C11`.
- **Hovered tab (`R262.13`).** `tab_text_color` gave one colour for every tab that is not active: 3.86 to 4.39:1 on
  the hover fill in `ayu-light`, `catppuccin-latte`, both `everforest` themes and `one-dark`. The strip's old tabs had
  a legible one, so for Settings this subtask had made it worse. It now takes the look and gives each look its own
  colour, the list rows' one for a hovered tab. The tab bar's label, bell, badge and close button follow it. The
  contrast test holds the text of a tab to 4.5:1 in every look, no longer 3:1.
- **A tab's look is now decided before its content is laid out,** because the text needs it. It used to be decided
  after. egui's own hover answer is settled when a pass starts, so it can be read early. A first version lit a tab from
  the empty room below it, and kept a tab lit that was pressed with the secondary button and left; the review found
  both, and both are fixed. What still differs from before: one frame at a drop, a cancelled drag and the opening of a
  tab's menu, and a tab being renamed is lit from a few points around its text field, where a click reaches the field.
  The first tab's close button used not to appear over the tab's lowest 6 points. That old fault is in scope by
  the clause Task 298 is the worked example of: the new hover decision uses the same measurement and is wrong without
  the fix.
- **Fainter in one theme:** the hovered text in `solarized-light` goes from 5.56 to 4.64:1. It is still legible.
- **Damage:** none new. The Settings window always presents in full, and the tab bar already repaints a tab whose hover
  changes, because its fill does.
- **Tests mutated:** 35 deliberate breakages, all caught now. The review found six that the first tests let through:
  help at 30% opacity, a frame painted over its label, pointer clicks that do nothing, small help text, a scroll bar
  over the tabs, and a reopened window that did not scroll to its tab. For the hover colour, 14
  more, all caught now. Seven passed at first, three of them found by the review. **"My first tests for the colour
  proved nothing."** They ran in a theme where the hovered and the resting colour are identical.
- **What the tests cannot see, left to the hand checks:** whether help is easy to tell from a label in the themes with
  little room between them (`solarized-light` has almost none); whether the strip looks like the main tab bar; how the
  scrolling feels; text a tab shows only in some states, such as an error message.

**Hand checks for 262.6.** Each line says what a failure looks like.

1. _The strip._ Open Settings beside a window with several tabs, in Modern and in Retro. **Fails if** the two strips
   differ in corners, outline or colours, if a Settings tab moves or changes size when pointed at or clicked, or if the
   scroll bar under the strip covers a tab. Point at a background tab in `one-dark` and
   `everforest-light`. **Fails if** its name or its close button is hard to read, if its text and its fill change apart,
   or if it lights up where a click does nothing. That an idle tab's name has more contrast still is expected.
2. _Keys._ Make the window about 300 wide and press Tab through the strip. **Fails if** the tab with the focus is ever
   outside the window, if you cannot tell which one it is, or if Enter shows another.
3. _Opening on a tab._ Close Settings, and with the window still narrow choose a route that opens it on a later tab, or
   click "Change…" on the Tabs tab, which goes to Keybindings. Then, on the Security tab, drag the window from wide to
   narrow, and on the UI tab switch the style to Retro. **Fails if** the active tab is ever not visible in the strip.
4. _Headings._ On the Startup tab, in your usual theme, in a light one and in `solarized-dark`. **Fails if** "Session
   Restore", "Default Layout", "Layout Library" or the name of a saved layout cannot be read.
5. _Help text._ Go through the tabs in `solarized-light`, `everforest-light` and your own theme. **Fails if** any
   explanation is hard to read, or looks different from the others. That it is nearly as dark as its label in the first
   two is expected.
6. _Preset rows_ (from 262.3). Give a preset a shell, a theme and a few environment variables, open Switch Preset, and
   make the window narrower until the text at the right of that preset's row ends in "…". **Fails if** you cannot find
   out what the preset sets without a mouse. If it fails, the fix is to bring back the second line under the name. That
   is a small change, and makes those rows taller than the other lists'.

#### 262.7 — Text-field padding: dropped (`R262.16`)

- **What it was:** apply `text_edit_margin`, which the style defined and nothing used, to every text field of the
  product except the one a tab is renamed in.
- **Why it was dropped.** It rested on fields having no padding from the theme. Since egui 0.37 at the latest they take
  the theme's button padding; in 0.34 they did not. It was built as written and measured; nothing of that was committed. A field of 180 points:

  | Profile and state       | As it is: padding, height | 262.7 as written: padding, height |
  | ----------------------- | ------------------------- | --------------------------------- |
  | Modern, at rest         | 10 by 6, 29               | 8 by 5, 27                        |
  | Modern, hovered/focused | 10 by 6, 29               | 6 by 3, 23                        |
  | Retro, at rest          | 8 by 4, 22.1              | 6 by 4, 22.1                      |
  | Retro, focused          | 8 by 4, 23.1              | 6 by 4, 23.1                      |

  Modern's fields would have had less room, and would have lost 4 points of height whenever they were hovered or
  focused, with everything below moving. egui makes room for the hover expansion in the theme's padding, and
  `TextEdit::margin` replaces that padding without it. The point Retro gains on focus is older: `262.C15`.
- **Done instead (2027-01-01):** `text_edit_margin` and `GuiTheme::text_edit_padding` are deleted, and the gallery's
  sample is drawn as the product's fields are. Tests keep what there is: every field of the Settings window and of the
  surfaces over the terminal has the profile's padding, those of Settings fit at 600 points, and a field of Modern is
  the same size hovered and focused as at rest. The tab rename field is as it was.
- **Tests mutated:** 9 deliberate breakages, all caught: a padding of its own given to one field at a time, in seven
  places; a field too wide for its row; and a focused border of another width.

#### 262.8 — Close-out

- **What:** the maintainer's hands-on check from a short list, including `Q262.1`; the changelog fragments
  and docs pages; the whole-branch review with every finding settled.
- **Entries to confirm closed:** B.21 (closed by 262.1), B.124 (262.5), `261.C5` (262.2), `262.C1` to
  `262.C3`, `262.C5`, `262.C7` and `262.C9` (done). `262.C10`, the invisible
  text in the prompts, which Task 294 filed (`R294.3`), is done too. `262.C11` to `262.C16` are old faults and go to
  v0.14.1 (`R262.15` for the first three). `262.C4`, planned before 262.2, was done at the close-out. `262.C6` and
  `262.C8` moved to `FUTURE_PLANS.md` (C.4, B.152). B.101 stays open for its `pty.rs` part.
- **`262.C11` to `262.C16` are in `FUTURE_PLANS.md`** as B.161 to B.166, because this document is retired before v0.14.1 has
  a plan.
- **The whole-branch review (2027-01-01)** found nothing blocking and five things to put right, all in the plans, the
  changelog and the time tests take. It broke the code in 20 places, and every one was caught. Put right: two fragments
  that reported changes to unreleased lists; a fragment and this plan promising legible text at any opacity; `276.C1` left
  without an outcome; slow tests; and help text choosing its colour against the wrong ground in a see-through window.
- **It also found a release blocker.** `R262.12` had sent the Presets buttons that act behind the close prompt to v0.15.0,
  because released versions were said to have the fault. None has: v0.14.0 would have been the first. `R262.17` reversed
  it, and 262.9 is the fix.

#### 262.9 — The Presets buttons behind the close prompt

- **What:** Add, Duplicate and Delete do nothing while the prompt about unsaved changes is up (`R262.17`). So do Remove
  and Add variable, which add and remove a preset's environment variables: they are the other two buttons of the tab that
  change a preset, and Remove lost one in the same way.
- **The fault:** Delete behind the prompt took the preset out of the draft, and the prompt's Save wrote that.
- **Status: built (2027-01-01).** The five buttons are drawn by one function, `is_pressed`, which reports no press while the
  list is `Held`. They look as before, like the list: nothing else behind the prompt is faded either.
- **Tests:** each button is pressed behind the prompt, with the pointer and with Enter, the prompt is answered with Save,
  and the saved file is read: the preset is there, with its variables. Before the fix it failed on that file. Another
  test sees the buttons act again after Cancel.
- **Tests mutated:** 6 deliberate breakages, 5 caught at first. Add variable could be let through: its new row has no name
  yet and is not saved, so the file did not show it. The test now also checks that nothing on the screen changes, and
  catches it.
- **The lesson of that one:** the test passed for the wrong reason. What it asserted about the file was true while the
  button still acted.
- **Found on the way:** the custom themes on the Theme tab had the same fault. Fixed by 262.10.
- **Hand check.** On the Presets tab change something, close the window, and with the prompt up click Delete, then Save.
  **Fails if** the preset is gone when Settings is opened again.

#### 262.10 — Nothing else is lost behind the close prompt

- **What** (`R262.18`): while the prompt about unsaved changes is up, these do nothing:
  - Theme tab: Delete, Duplicate, "Copy the light theme" and "Copy the dark theme", and everything that edits a custom
    theme: its name, "Choose automatically", the hex box, and the sliders and number boxes;
  - **every tab:** Reset to Defaults in the bottom row. It took every preset and custom theme out of the draft in one
    press, so it was the widest way to lose them, and neither 262.5 nor 262.9 had seen it;
  - Keybindings: the X that unbinds a shortcut;
  - Security: the button that removes a paste guard pattern;
  - Presets tab: everything that edits a preset, which is its name, its lists, its Shell and Command boxes and its
    environment variables. The review found these, see below;
  - Startup: Delete in the Layout Library. This one is worse than the rest: the layout's file is deleted at once, whatever
    the prompt is answered.
- **Old or new:** the custom themes and presets are new in v0.14.0. Unbinding, removing a pattern, deleting a layout and
  Reset to Defaults act behind the prompt in
  v0.13.4 as well. They are fixed here because `R262.18` says so, and have a changelog fragment.
- **How:** `Listening`, now in a module of its own, counts no click or change while the prompt is up, and a text box drops
  what is typed and keeps its selection. The controls look as before and keep the focus.
- **Tests:** 44 cases in `settings/close_prompt_tests.rs`, by pointer and by key. Each is run three times and the saved
  files are compared: untouched, done behind the prompt, and done before it. The last shows that the deed does something,
  so that no case passes for nothing. What the window paints must not change, and a control used by key keeps the focus.
  **The first 30 all failed on the unfixed code**, "Copy the dark theme" among them, which 262.9 had only read in the
  code. The 14 for presets were written with the fix; each gate they are about was then taken out, and they failed. Other
  tests delete a theme after the prompt was cancelled, and check that a box keeps its selection.
- **Tests mutated:** 24 deliberate breakages, all caught. Two of them had survived the reviewer's run: disabling the Presets
  buttons or Reset to Defaults behind the prompt, which drops the focus.
- **How far this was checked: every button, and every control that edits a preset or a custom theme. Not the rest.** All
  buttons of every tab and of the bottom row were read in the code, and so was every statement that removes, clears or
  resets. Only the controls listed above are tested. **Left to Task 295, and known to act behind the prompt:** the text
  boxes, lists, checkboxes and sliders of all other settings. Emptying a box there removes its value, and Save keeps that:
  a shell path, a background image, the text of a paste guard pattern. All of them are in v0.13.4 as well. So do OK and
  Apply, which save without an answer to the prompt; the button that adds a paste guard pattern; and Accept in the dialog
  that assigns a shortcut, which can take the shortcut from another action, but is drawn over the prompt and asks first.
- **Reviewed (2027-01-01)** with 262.8, 262.9 and the merge of `main`. One blocking finding, two to put right and three
  nits:
  - _blocking:_ a preset could still be lost in part. The prompt does not take the keyboard, so a box that had the focus took
    what was typed: pressing "s" for Save renamed the preset or changed its command. Fixed here;
  - the bound above said that what was left only put one value in place of another. Emptying a box removes a value.
    Corrected here and in Task 295;
  - the changelog fragment said that nothing behind the question could be removed any more. It now names the controls;
  - that the buttons keep the focus was not tested. It is now;
  - ignored typing moved the cursor of a box. Fixed;
  - `Listening` had outgrown the module of the lists. Moved.
  What settles this review has not been reviewed itself.
- **Hand check.** On the Theme tab, with a custom theme that is in use nowhere, change something and close the window. With
  the prompt up, click that theme's Delete, then Save. **Fails if** the theme is gone when Settings is opened again. Do
  the same with Reset to Defaults: **fails if** anything but your own change is different. On the Presets tab, put the cursor
  in a preset's name, close the window and press "s": **fails if** the name changes.

### 262.1 — The Settings window's chrome font

- **What:** the Settings window gets a `ChromeFonts` of its own, built with the window
  (`register_settings_fonts`) and refreshed on every Settings frame after the font debounce is polled
  (`finish_settings_frame`).
- **Found on the way:** a settled font preview repaints only the terminal windows. A refresh alone
  would leave the Settings window in the old font until the pointer moved, so it also asks for a
  repaint of its own window.
- **Checked:** every Settings tab drawn headless at 600x500 in both profiles, old fonts against new:
  nothing new is cut off, elided or overlapping. A user's own wide font in Retro was not measured.
- **Damage:** none. The Settings window has no per-window state and always presents in full.
- **Tests:** both profiles use the chrome faces; the sample is drawn in the drafted family after it
  settles, with the repaint asked for; drafting back restores; a reopened window gets the configured
  family; an unreadable font is tried again after a config change or a settled preview, as in the
  terminal windows, and not on every frame.
- **Status:** done 2026-12-31, whole-branch review included. The hands-on check is the maintainer's.

**`262.C1` — the shared test fixture scans the host's fonts.** Found by 262.1's review.
`gui_with_windows` (`test_support.rs`) builds each window's widget with the production constructor,
which reads the installed fonts, although `DESIGN_DECISIONS.md` says font tests must not.

- **Impact:** tests only: slower, and dependent on the host's fonts. No assertion is known to rely on
  them.
- **Fix:** build the fixture's widgets with `FreminalTerminalWidget::new_for_tests`, and let
  `register_settings_fonts` be tested without the system fonts.
- **Verified by:** the whole suite, and a run with no system fonts installed.
- **Status: done (2026-12-31).** The fixture was not the only path: 12 tests scanned through
  `new_terminal_widget_or_exit` and 2 through the tab-width helpers, so those are fixed too. One test
  still scans, on purpose (two since `262.C3`). Guard tests cover the fixture, a window built from a layout and the Settings
  window's fonts. No assertion needed the host's fonts: all tests pass with none installed.

**`262.C2` — two tests are large enough to hit the 120 s limit under load.** Found while timing
`262.C1`: `a_prompt_over_a_focused_menu_entry_leaves_it_alone` timed out once at load 63.

- **Impact:** a sporadic suite failure on a busy machine. The font scan is not the main cause: without
  it the test still took 25 to 42 s in full runs at load 68 to 107, and 8.5 s alone (7.1 s of CPU). It
  builds a window for each of 54 cases. `no_icon_is_drawn_over_the_space_after_it` took 13.6 s alone.
- **Fix:** split each into tests that run in parallel and together cover the same cases. No longer limit
  and no fewer cases.
- **Verified by:** the case count before and after, and the time of the slowest part, alone and loaded.
- **Status: done (2026-12-31).** Six tests of 9 cases each, one per menu entry and prompt, and one icon
  test per font family. The 54 cases and the icon counts are unchanged. Alone, at load about 50, each
  menu part takes about 2 s. The slowest part is the proportional icons: 4 to 14 s alone, depending on
  the load, and up to 19 s in a full run.

**`262.C3` — the production font constructors lost their only test.** Found by the review of `262.C1`
and `262.C2`. Two Settings font tests had covered `ChromeFonts::new` indirectly; after `262.C1` they
checked only the line a test build compiles. No assertion had changed.

- **Impact:** tests only. A `ChromeFonts::new` that ignored the configured family passed the suite.
- **Fix:** one named test runs the production widget constructor with a font given as a file, so it holds
  on any host. The guards now check which constructor was used and not how many fonts were found, so
  they also work on a host with no fonts. The fixture is back on the method production uses, and the
  comment in `.config/nextest.toml` about the slowest test is corrected.
- **Verified by:** breaking each constructor in turn; the matching test fails each time.
- **Status: done (2026-12-31).**

**`262.C4` — a graphics test is now the closest to the 120 s limit.** Found by the same review:
`instances_sample_their_own_glyph_from_a_small_gpu_atlas` takes 13 to 22 s alone, and took over 30 s in
one full run.

- **Impact:** a possible sporadic failure on a very busy machine. It has not failed.
- **Fix:** it runs 24 cases, 8 seeds at each of 3 atlas sizes. Split it into one test per size, with the
  same cases and the same limit, as `262.C2` did.
- **Verified by:** the case count before and after, and the time of the slowest part.
- **Status: done (2027-01-01),** at the close-out and not before 262.2 as planned. Three tests, one per atlas size, of 8
  seeds each, and the test of the production size beside them: the same 32 cases. In a run with little else, the slowest
  of them takes 5.5 s.

**`262.C5` — a file held over an idle pane shows nothing.** Found by 262.2. The prompt is painted, but no
damage signal knows about it, so an idle window's frame is decided as `FrameDamage::None` and never
presented. Taking the file away has the same gap. It is older than 262.2.

- **Impact:** the prompt appears only if something else repaints the window, and can then stay behind. With
  a blinking cursor only the cursor's cells are presented.
- **Confirmed:** in the frame-damage tests' harness: pointer over the pane, a hovered file, idle window,
  result `None`.
- **Classification:** `BOUNDABLE-NOW`. The prompt is clipped to its pane, and where it was and where it is
  are both known when the damage is decided. No full present is needed.
- **Fix:** each pane notes where it drew the prompt (`DropPromptTrace`). On the frame it appears, moves or
  goes, the old and the new rectangle join the frame's damage, as the pane title bars' do. While it stays
  it adds nothing, so a file held still presents no frames.
- **Verified by:** two panes drawn by the real widget, staged through the frame-damage harness: a file
  coming and going presents that pane's rectangle once each, and every frame between presents nothing.
  Without the fix: `the file came: expected only the pane, got None`.
- **Status: fixed in this task (`R262.9`).**

**`262.C6` — a drag from another program may never count as over the pane.** Found by 262.2, by reading the
code and not reproduced. `handle_file_drop` asks for the pointer's position, and winit 0.30 sends none
during a file drag; egui forgets the last one when the pointer leaves the window.

- **Impact:** the prompt would not appear, and a dropped file could be ignored, unless a pointer position
  arrives in the same frame as the drop.
- **Scheduled:** `FUTURE_PLANS.md` C.4 (Task 105), under this number. It is a limit of winit, and the same
  dependency bump answers both.

**`262.C7` — the style gallery's columns overlap in a narrow window.** Found by the maintainer's first hand
check of 262.2, in the `chrome_gallery` example. It is as old as the gallery; no part of the product has it.

- **Cause:** `ui.columns` halves the window's width and clips nothing, and nothing scrolled. In a window
  200 points wide the controls reached x = 275 and the preview began at x = 104.
- **Impact:** hand check 1 could not be run, and the gallery is the only place the prompt can be seen on
  native Wayland.
- **First fix, which was not enough:** one scroll area round both columns, with least widths of 340 and 640.
  The overlap went, but nothing shrank in a window narrower than about 1000, so the right side slid out of
  it. It could be scrolled to, but egui's scroll bars are invisible until the pointer is over the area. Its
  test checked where the columns were, not what could be seen in them, so the maintainer found it.
- **Second fix (`R262.11`):** the controls took 275 points, or the 293 their widgets need in Retro; the
  preview follows the window; tabs and chips start a new line when the next one may not fit; the scroll bars always show.
- **Why 150 points are kept free, and plain wrapping is not enough:** egui only learns a tab's or chip's width
  after drawing it, so a plain wrapped row squeezed the `Group` chip into what was left of the line instead of
  moving it to the next one. The row therefore ends itself when less than 150 points are left, which is room
  for the widest tab or chip the gallery draws. Do not replace this with plain wrapping.
- **Measured, the width from which a sample is whole without scrolling sideways:**

| Sample                      | Style  | Original layout | First fix | Second fix | Now       |
| --------------------------- | ------ | --------------- | --------- | ---------- | --------- |
| `Ctrl+Shift+T` in the list  | Modern | 990             | 980       | 570        | 520       |
| `Ctrl+Shift+T` in the list  | Retro  | 1130            | 980       | 645        | 595       |
| `Group` chip in the tab row | Modern | 1140            | 900       | under 570  | 315       |
| `Group` chip in the tab row | Retro  | 1270            | 970       | under 645  | 335       |

- **Everything at once** is whole from 555 in Modern and 630 in Retro (602 and 677 after the second fix). The label of a disabled row in the list
  is the first thing to be cut short below that.
- **Verified by:** a test in the example, which the suite runs: in both styles, at each 50 points from 800 to
  1400, every sample's texts are painted as often as they should be, whole, and in view; the preview is no
  wider than the view; the columns do not overlap. Both earlier layouts fail it. Narrower windows are
  promised nothing (maintainer).
- **What the test cannot see, left to hand check 1:** whether the scroll bars show and the gallery scrolls
  down, and how things look: a sample painted over, or in the colour of what is behind it, passes.
- **At the largest spacing and padding** the sliders allow, the preview can be a few points too wide. Accepted.
- **Not the product's widgets:** the tab bar's group chip is whole down to 310 and the Keybindings tab's
  shortcuts down to 370.
- **The control column kept its width while the preview gave way, and lost nothing by it.** The maintainer
  accepted the preview and asked about this. Measured from 1100 points down to 200: every control was whole
  and clear of the preview until the window was about as narrow as the column itself, at 300 in Modern and
  315 in Retro, and what was cut then could be scrolled to.
- **Why it did not shrink:** the sliders set the width, and egui gives a slider a fixed length (100 points),
  whatever room there is. Laid out in 150 points the column stayed 275 wide in Modern and 293 in Retro.
  Letting widgets fill the column changes nothing.
- **Third fix (maintainer asked twice, taste only):** the sliders are given their length from the window's
  width, 100 points down to 50. The column goes from 275 to 225 in Modern and from 293 to 243 in Retro as the
  window goes from about 1020 to 620, and the preview has the room it gives up ("Now" in the table). No test
  asserts that the column shrinks.
- **Status: fixed in this task.**

**`262.C8` — a focused pane's steady cursor still counts as blinking.** Found while testing `262.C5`:
`effective_cursor_blink_phase` holds the phase still for an unfocused cursor only, so a steady or hidden
cursor in the focused pane reports its cell as changed twice a second.

- **Impact, measured: it does not wake an idle window.** The scheduler asks whether the cursor really blinks
  (`cursor_blink_wants_repaint`); only the damage side does not. In 10 simulated seconds of an idle window
  that sleeps until something asks for a frame, a blinking cursor drew 20 frames and a steady or hidden one
  drew 1, the first. In a window drawing 100 frames in that time anyway, about 20 of them presented the
  cursor's cell where they would have presented nothing. Older than this task.
- **Scheduled:** `FUTURE_PLANS.md` B.152, low severity.

**`262.C9` — no test covers the window's own use of the readout.** Found by the branch review. With the call
in `app_impl.rs` removed, or its opacity fixed at 1, every test still passes: the fade tests call the
painter. The gap is older than 262.2.

- **Impact:** a wiring mistake there would go unnoticed. Hand checks 3 and 4 cover it for now.
- **Fix:** move the block that turns the readout's state and age into drawing, clearing and a wake into a
  function that takes the `Ui`, and test it opaque, fading and expired. No change of behaviour.
- **Done:** the block is `show_resize_overlay` in `window.rs`, beside the overlay's timing functions. It
  returns the wake it needs, and `app_impl.rs` folds that in as before.
- **What guards it is three mechanisms, not one test.** Each closes a change of the same call that every check
  had passed:

| What goes wrong                                    | What notices                       |
| -------------------------------------------------- | ---------------------------------- |
| The readout is not drawn, or does not fade         | The test over the overlay's life   |
| `update()` no longer calls the function            | clippy: the function is unused     |
| The call stays, but the wake it returns is dropped | clippy: the function is `must_use` |

- **What nothing notices: wrong arguments to that call.** Nothing runs the real `update()`, which needs a GL
  context. Dropping the wake would leave the readout standing on an idle screen.
- **The unused-function guard holds only while there is exactly one call.** With a second one, either could be
  deleted silently. The function's own documentation says all of this.
- **Status: fixed in this task (`R262.10`).**

**Answered by `R262.7` (`Q262.1`): drafting a font in Retro.** Retro chrome is drawn in the
terminal's font (`R261.6`), so a drafted family re-faces the whole Settings window live, as it already
does the menus and tabs of the terminal windows. In Modern only the sample and the window's few
monospace fields change. **As built, the whole window follows.** Recommendation: keep it. The
alternative is to build the window's fonts from the committed family and give the sample a named family
of its own for the draft.

---

**`262.C10` — emphasised text is invisible on dark themes.** Found by Task 294 (its `294.C1`), in a screenshot
of the close prompt; ruled into this task and into v0.14.0 by `R294.3`. It is on `main`.

- **Impact:** every label drawn with `.strong()`. In the close prompts that is the question itself. In the
  unsaved-Settings prompt it is the whole question, so the user sees a title and buttons and nothing asked. The
  same call draws the heading of the protocol, paste and broadcast prompts, and names and group titles in
  Settings.
- **Cause:** egui draws strong text in the active widget's text colour. `build_visuals` (`chrome_style.rs`)
  sets that to `OnAccent`, which is made for the accent fill and is dark on a dark theme's surface.
- **Approach:** one way to draw emphasised chrome text, in the chrome text colour, used by every such label.
- **Verified by:** a contrast test over every theme, and a headless look at each prompt.
- **Done here (`R262.14`), and an exception to the cadence contract:** it is an old fault, so by the contract it is patch
  material, and the orchestrator ruled it into v0.14.0 all the same, because a question that cannot be read is not
  polish. Nothing in this task is incorrect without the fix, so the clause for such faults does not cover it.
- **Wider than the report.** The close prompt was the reported symptom. The broadcast prompt's question and the heading
  of a program's request for permission were found by looking for the cause. 262.6 had already fixed Settings.
- **As built:** the three are drawn as plain labels, as the Settings window's own close prompt draws its question. No
  helper: the question stands first, under the prompt's title. The paste prompt's banner and the menu bar's "REC"
  set a colour of their own and are not affected.
- **Test:** every text in each prompt is at least 4.5:1 on what it is painted on, in every theme and both profiles,
  apart from the fainter notes and the warnings, which are `262.C11`. Eight deliberate breakages, all caught; three of
  them, in the text below the question, only after the review.
- **Hand check.** In a dark theme, run a command and close its tab, turn broadcast input on with its question enabled,
  change a setting and close the terminal window without applying it, and, with some text copied, have a program read
  the clipboard, which asks by default: `printf '\e]5522;type=read;dGV4dC9wbGFpbg==\e\\'`. **Fails if** the first
  line under any prompt's title is missing or hard to read.

**`262.C11` to `262.C16` are old faults, for v0.14.1** (`R262.15` for the first three, and the orchestrator for the rest,
2027-01-01). That version has no plan yet, so each is a `FUTURE_PLANS.md` entry, where all of its detail is:

- **`262.C11` — faint and warning text is illegible outside the Settings tabs.** Moved to `FUTURE_PLANS.md` **B.161**.
- **`262.C12` — two footer buttons of Settings overlap in a very narrow window.** Moved to `FUTURE_PLANS.md` **B.162**.
- **`262.C13` — a saved layout's long description hides its Delete button.** Moved to `FUTURE_PLANS.md` **B.163**.
- **`262.C14` — what a cut label's tooltip costs is set by text the terminal does not control.** Moved to `FUTURE_PLANS.md` **B.164**.
- **`262.C15` — in Retro a text field grows by a point when it takes the focus.** Moved to `FUTURE_PLANS.md` **B.165**.
- **`262.C16` — text in the Settings window is hard to read when the background is see-through.** Moved to `FUTURE_PLANS.md` **B.166**.

## Task 263 — Stale Soft-Wrap Marks After an Erase

A row that continues the row above it is marked `RowJoin::ContinueLogicalLine`. No erase changes that
mark. A program that wraps a line, erases it and prints separate lines in its place leaves the second
line marked as a continuation of the first, so widening the window joins them: `one` and `two` become
`onetwo`. Line selection, copy and URL detection read the same mark and join them too.

Goal: an erase that ends a wrap also ends the mark, for every reader of it. Rows that really wrapped
still join, unless ECH or DCH acts on them. Governed by `freminal-escape-sequence-docs` and `freminal-changelog`.

### Task 263 activation pass

- **The mark sits one row lower than in other terminals.** xterm, kitty, Ghostty and tmux flag the row
  that wraps; freminal marks the row it wraps onto. Ending the wrap of row R means giving row R+1
  `NewLogicalLine`. `Buffer::set_slot_join` already does that, with the origin, the wrap column and
  the row cache.
- **No specification covers this.** ECMA-48 and the DEC manuals define what an erase does to cells and
  do not mention a stored wrap, so xterm's source (patch 415) is matched instead:

  | Operation            | xterm's wrap flag on the erased row                          |
  | -------------------- | ------------------------------------------------------------ |
  | EL 0, ECH, DCH       | Cleared, whatever the count                                  |
  | EL 1, EL 2, ICH      | Kept                                                         |
  | ED 0                 | Cleared on the cursor row and every row below                |
  | ED 1                 | Cleared on the rows above; kept on the cursor row            |
  | ED 2                 | Cleared on every screen row; kept on the last scrollback row |
  | DECALN, overwriting  | Kept                                                         |
  | Blank from scrolling | Clear, as freminal already does (`set_slot_join`)            |

- **EL 2 is where matching xterm does not fix the bug.** The reproduction uses EL 2. xterm keeps the
  flag, but it does not reflow. Ghostty clears it and gives that as the reason. kitty keeps the flag in
  the last cell, so erasing that cell clears it. tmux clears it, and the flag of the row above. The
  orchestrator replayed the reproduction through kitty 0.51.1: `one` and `two` stay apart. Replaying the
  original recording at 250 columns, kitty breaks it at the same places as freminal.
- **RIS is already correct.** It drops the rows.
- **Narrowing garbles padded, autowrapped rows too.** At 20 columns, `alpha`, `bravo` and `charlie`
  narrowed to 15 come out shifted and split (`charl` / `ie`). Those wraps are real, so that is reflow
  working as designed and not part of this task. Returning to 20 columns restores them. Rows ended by
  `\r\n` stay separate at every width tried.
- **Existing tests hold the mark across EL 0.** The erased-tail fixtures in `flatten.rs`,
  `selection_unit.rs` and the GUI's `selection_unit.rs` erase with EL 0 and expect the wrap to remain.
  `DESIGN_DECISIONS.md` ("A word crosses a wrap only where copy would not pad") describes the same
  state.

### Task 263 rulings

- **`R263.1`** (maintainer) — EL 2, and EL 1 covering the last column, end the wrap. xterm's rule was
  written for a terminal that never reflows. The `?45` difference is recorded in `DESIGN_DECISIONS.md`,
  beside Task 175's section too.
- **`R263.2`** (orchestrator) — the first screen row starts a new line after ED 2, and after ED 0 from home.
- **`R263.3`** (maintainer) — copying a wrapped line whose tail EL 0 erased may now give two lines. The
  earlier decision is marked superseded where it is recorded, and its tests change with it.
- **`R263.4`** (orchestrator) — full rows overwritten without an erase stay joined; logged as
  `FUTURE_PLANS.md` B.89.
- **`R263.5`** and **`R263.6`** (orchestrator) — on the measurements; see below.
- **`R263.7`** (orchestrator) — EL 0 keeps the wrap when the gap it erases is too small for the wide glyph or
  block that starts the next row. This narrows `R263.3`: copying after such an EL 0 still gives one line.
  Challenged by the lead as a heuristic with a high cost, and confirmed; the reasons are in
  `DESIGN_DECISIONS.md`.
- **`R263.8`** (orchestrator) — Task 265 is withdrawn. It was a defect in the fuzz driver, not in the
  buffer, and is fixed here as 263.C4. The number was later given to unrelated work.
- **`R263.9`** (orchestrator) — the corrected fuzz driver lands before the gate run, and no run on the old one
  counts. A longer campaign, if one is warranted, is not part of this task.
- **`R263.10`** (orchestrator) — at the end of each input the fuzz target decompresses the remaining history and
  judges it. When an input ends on the alternate screen, the primary behind it is always judged, compressed or
  not. Executions per second are measured before and after; a drop of more than 20% goes back to the
  orchestrator with both figures, with and without the check of the hidden primary.
- **`R263.11`** (orchestrator) — the longer fuzz run goes through the nightly plan, not a task of its own.
  `multicell_ops` goes from 4 to 8 minutes for 14 nightly runs, at 8 workers. That is about 15 worker-hours.
  The run is for compressed history (263.C5), which the corpus was collected without checking.
- **`R263.12`** (orchestrator) — 263.C7 is fixed in the buffer and in this task, because the fuzz gate depends on
  it. The check is not taught to accept the fault. It is reproduced before it is fixed.
- **`R263.13`** (orchestrator) — Criterion only rules out a large slowdown; Callgrind decides. No second "before"
  build is timed. Task 81 found that builds with identical product code can differ by about 2%, and that figure
  is cited, not measured again. A movement above 5% gets the build control for that one benchmark. **Retired in
  part:** the 2% holds for Task 81's benchmark, not for the repository. It is about 6% in the snapshot benchmarks here.
- **`R263.14`** (orchestrator) — the cost of an EL 0 that keeps a wide character's wrap is accepted. It is a small
  constant on a rare path, and a percentage of so small a base misleads.
- **`R263.15`** (orchestrator) — the dearer snapshot after EL 2 on a wrapped row is accepted. It is the new
  behaviour and not a regression.
- **`R263.16`** (orchestrator) — fuzz throughput is not measured again. It is reported as attempted and unusable.
- **`R263.17`** (orchestrator) — the fuzz gate runs in the same exclusive window as Criterion. A loaded machine
  executes fewer inputs in 300 seconds, so the run would cover less.
- **`R263.18`** (orchestrator) — a check of a benchmark's fixture may inspect it but not call the measured function,
  because Callgrind counts calls made during setup.
- **`R263.19`** (orchestrator) — the unstable ED 0 benchmarks are recorded (263.C8), neither fixed nor deleted here.
- **`R263.20`** (orchestrator) — the wrap fix of 263.C10 goes by the cells the blanking step really cleared, not by a
  second check made beforehand. Two passes that must agree could come to disagree; one cannot.
- **`R263.21`** (orchestrator) — 263.C11 and 263.C12 go to Task 264. Both are older than this branch and neither
  touches a wrap mark. **Revised by `R263.23`:** the second reason was false for 263.C12.
- **`R263.22`** (orchestrator) — the two snapshot counts that moved after 263.C10 are accepted; `R263.15` stands.
- **`R263.23`** (orchestrator) — 263.C12 and the seam fault are fixed here, because with this branch they split lines
  that `main` keeps whole. 263.C11 stays in Task 264.
- **`R263.24`** (orchestrator) — the three cases of 263.C13 that `main` also gets wrong are fixed only if using the
  recorded column fixes them with no code of their own. It does. **Undone in part by `R263.27`:** two of the three
  are stale again.
- **`R263.25`** (orchestrator) — the EL 0 counts that moved with 263.C13 are accepted; `R263.14` and `R263.22` stand.
- **`R263.26`** (orchestrator) — the narrowing case, if it is a regression, is fixed in `clip_rows_to_width` provided the
  combining-character tests pass. It is one and they did not, so the fix was backed out. `R263.27` removes the need.
- **`R263.27`** (maintainer) — an erase ends wraps only on the rows its sequence clears. EL 1 and ED 1 end the cursor
  row's wrap only when no text is left on it. EL 0's exception keeps the recorded column, which a restore now also
  brings back. This replaces `R263.20` for other rows and refines `R263.1`.
- **`R263.28`** (orchestrator) — a quiet window is available to time the kept wrap again on the final code.
- **`R263.29`** (orchestrator) — 263.C12's fix stays although its wrap reason is gone: it is written, tested and
  reviewed, and it stops text vanishing. 263.C11 and 263.C14 are not written yet, so they go to Task 264.
- **`R263.30`** (maintainer) — EL 0 ends the wrap only if it erased text or started at column 0. The wide character
  exception stays for gaps that hold old text. Refines `R263.7` and `R263.27`.
- **`R263.31`** (maintainer) and **`R263.33`** (orchestrator) — dropping a combining mark at the start of a row whose wrap
  has ended is intended, with a changelog entry. The reason is that the row starts a line, not that text was erased: ECH and
  DCH end a wrap wherever they act.
- **`R263.32`** (orchestrator) — the exception looks for the wide character where the next row's text starts, not at
  column 0. No second rule by the width of the erased text: it would be one more guess on top of a wrong record.
- **`R263.34`** (maintainer) — two regressions ship as documented limits: 263.C17 and 263.C19, each only where old text is
  still in a wide character's gap. Both are run on `d337e475` and on the final code first; one that does not reproduce is
  not listed. The pull request calls them regressions and gives the steps. Both reproduced. With margins still on, the
  263.C19 case stays whole.
- **`R263.35`** (orchestrator) — `el0_wide_gap_80x24` used to time EL 0's wide character exception. Its gap is empty, so since
  `R263.30` it times an erase of blanks, and its figures, counts and times, cannot be compared across that commit.
  `el0_wide_gap_old_text_80x24` times the exception now. Both are published with that said.
- **`R263.36`** (maintainer) — EL 0 counts only the wrapped line's own text: nothing right of the column the row wrapped at,
  and no lower row of a tall block, in the erased text or when looking for the wide character on the next row. Refines
  `R263.30`, and withdraws the lead's advice to leave the case of old text right of a margin.
- **`R263.37`** (maintainer) — the waiver of `R263.34` covers 263.C19 alone, in its wider form: margins turned off, reset or
  changed after the wrap. 263.C17 no longer splits a line.
- **`R263.38`** (maintainer) — if the fifth audit refutes the claim, EL 0's wide character exception is dropped and the rest
  ships. No new ruling and no further patch.
- **`R263.39`** (orchestrator) — Task 264 also tightens the fuzz check. It accepts either outcome only because the landing
  column is not recorded; once it is, the check demands the right one. **Void since `R263.40`:** the check no longer accepts
  either outcome.
- **`R263.40`** (maintainer) — EL 0 ends the wrap only from column 0. From any other column it leaves every wrap exactly as
  `main` does, whatever it blanks. This replaces `R263.7`, `R263.30`, `R263.32`, `R263.36` and `R263.38`, and voids the waivers of
  `R263.34` and `R263.37`. `R263.3` holds for the other erases only. The fifth audit refuted `R263.36` with eight sequences (R78 to
  R85). `R263.38` would not have helped: tried in a scratch copy, dropping the exception fixed none of them and split one more line.
  Accepted with it: `one` / `two` with EL 0 after each word join, as on `main` (263.C23).
- **`R263.41`** (orchestrator) — the wide gap benchmarks are not timed again; this replaces `R263.28`. They are at +0.52% and +0.27% in
  instructions, and builds of the same code differ by about 2% in some benchmark families and 6% in the snapshot ones. The
  pull request gives instruction counts alone. The +43% time below measured a rule that no longer exists.

### Task 263: which rows an erase affects

**Withdrawn by `R263.27`; kept because it says why the rule was tried.** See "why the wider rule was withdrawn" below.

Raised by the orchestrator during 263.1, after the lead had limited the rule to the row the sequence
names.

- **Erasing one row of a tall text sizing block changes the others.** The block is blanked on every row it
  covers, scrollback included. A covered row whose last column the block held is left with a blank tail
  and, under the first rule, a live wrap mark: the defect this task fixes, reached from another row.
- **The rule is about what the erase blanked, not which row it named.** An erase that blanks a row's last
  column ends that row's wrap. This includes a block torn by ICH, a scroll, IL or DL, since those erase it
  whole. xterm has no such blocks, so its table does not answer this.
- **It is not "any change ends the wrap".** EL 1 short of the last column, ICH and ordinary writing all
  change a wrapped row and keep its wrap, as in xterm. A text write that tears a block keeps it too: a line
  still being printed can overwrite a block's lower rows while it wraps, and ending the wrap would split it.
- **A one-row block moved by ICH, or by a scroll inside left and right margins, keeps its row's wrap.** Those
  move cells, they do not erase the row, and xterm keeps the wrap when ICH pushes a wide glyph off the edge.
  A one-row block is the same case: nothing outside the row being edited is blanked.
- **The fuzz oracle asserts the same thing:** after an erase, no row whose last column it blanked still
  wraps. "No wrap outlives a change to its row" would reject the correct cases above, and "every erase ends
  the cursor row's wrap" would miss the other rows of a block.

### Task 263: why the wider rule was withdrawn

The rule above needs to know which rows really hold a block and where each row wrapped. Four passes each found lines it
split that `d337e475` keeps whole. All fifteen sequences were run on `d337e475` and on the code of `R263.27`, and the
joins are the same in every one.

| #   | Sequence, in short                                                             | Found by          |
| --- | ------------------------------------------------------------------------------ | ----------------- |
| 1   | ECH on a block's lower half under an unrelated line                            | CodeRabbit        |
| 2   | IL on that lower half                                                          | First audit       |
| 3   | RI on that lower half                                                          | First audit       |
| 4   | A scroll of the region above that lower half                                   | First audit       |
| 5   | ECH under a block right of the margin a row wrapped at                         | First audit       |
| 6   | DECDWL over a block short of the column a row wrapped at                       | First audit       |
| 7   | Alternate screen narrowed and widened, block at the new edge, ECH below it     | Lead, by running  |
| 8   | Alternate screen narrowed, then DECDWL over a block                            | Lead, by running  |
| 9   | A margin scroll moves the text and not its record; ECH under a block           | Second audit, R51 |
| 10  | The same without a block, EL 1                                                 | Second audit, R51 |
| 11  | Restored rows lose the record; ECH under a block                               | Second audit, R52 |
| 12  | The same with a wide character, EL 0                                           | Second audit, R52 |
| 13  | Text written under margins scrolls a block away                                | Second audit, R53 |
| 14  | SU under margins tears a block                                                 | Second audit, R53 |
| 15  | Alternate screen narrowed, DECDWL, EL 1 with text left                         | Second audit, R54 |

- They are fifteen sequences and not fifteen faults: 2 to 4 share one, and so do 7, 8 and 15.
- One EL 0 case of R51 still split a line that `d337e475` keeps whole. It was found while checking the exception, and `R263.40`
  ended it.
- Of the three stale marks of `R263.24`, EL 1 over all the text of a widened alternate screen is still fixed. DECDWL over
  a block at the wrap column, and erasing a block from its lower row on a widened alternate screen, are stale again, as
  on `d337e475`.

### Task 263 subtasks

- **263.1 — ECH, EL and DCH end the wrap of the cursor row**, and of every row a tall block they erase
  covered. One helper beside `set_slot_join`, called by
  `erase_chars`, `erase_line_to_end`, `erase_line`, `erase_line_to_beginning` (last column only) and
  `delete_chars`. An operation that returns early changes nothing. Tests: each operation clears the
  mark; EL 1 elsewhere and ICH keep it; the row's own mark about the row above is untouched; `?45` and
  line selection after each. The erased-tail fixtures are reworked in the same commit, keeping the
  padding rule covered where a wrap can still have a gap (a wide glyph or block that wrapped whole and was
  then overwritten by something narrower). **Done.** Ending a wrap marks the row below dirty, because an EL 0
  over a column nobody wrote changes no cell and the window would keep the old URL grouping. Since `R263.40` a DCH is the test's
  example, and the erased-tail fixtures are back to `main`'s form.
- **263.2 — ED ends the wrap of every row it clears.** ED 0, ED 1 and ED 2, including the row below the
  last cleared one and, per `R263.2`, the first screen row. Tests on both screens, with scrollback above,
  and for ED 1 on the last column of the last row, which is ED 2. The
  `multicell_ops` fuzz target asserts that no row whose last column an erase blanked still wraps. **Done.** No
  committed seed reached the oracle, so one was added. A five-minute run found nothing (125,409 runs, 416
  exec/s, cov 15224, ft 78878); the local corpus reaches the oracle in 318 of 5,856 inputs.
- **263.3 — End-to-end reflow tests.** The file becomes `freminal-terminal-emulator/tests/reflow_wrap_marks.rs`:
  wrapped rows join on widening, `\r\n` rows do not, erased and rewritten rows do not, and narrowing then
  widening restores both kinds. The test that reads a recording is dropped, and the printing tests become
  assertions. Lands with 263.1, whose fix the third needs. **Done** with 263.1.
- **263.4 — Documents.** `docs/vt/` entries for EL, ED, ECH, DCH and ICH, each saying where xterm is matched and
  where it is not; a `fixed` changelog fragment. The
  `DESIGN_DECISIONS.md` record and B.89 were written before the code, as the orchestrator asked. The
  `?45` entry changes too, since it says which rows a backspace steps back onto. **Done.**
- **263.5 — Branch review and fixes.** The review found one place where the new rule broke a wrap it must
  keep: text typed in insert mode opened its columns through ICH, which ended the wrap of a tall block it
  tore. Both insert paths now share one primitive that tears blocks without ending a wrap, and the fuzz
  target checks that writing never ends one. EL 1 and ED 1 judge how far they reach only when there is a wrap
  to end. The re-review led to `R263.7` and to the corrected fuzz driver (263.C4, 263.C5). Criterion and the
  five-minute fuzz run passed on the final code; see the measurements.

### Task 263 cleanup entries

- **263.C1 — Moving lines leaves the same stale mark.** Found by the branch review. IL, DL and a scroll
  inside a region keep the top row's join (`restore_slot_join`), so the row above is still marked as wrapped
  onto whatever line lands there. `abcdefghijklm`, `two`, then `CSI 2;1 H CSI M` at 10 columns widens to
  `abcdefghijtwo`. It predates this task and matches xterm; Ghostty resets the flag and says VTE and iTerm2 do
  too. **Scheduled:** `FUTURE_PLANS.md` B.90, because departing from xterm there needs a maintainer ruling
  of its own, as `R263.1` was for EL 2.
- **263.C2 — The fuzz target called an evicted block torn.** Found by this task's fuzz run; it fails on `main`
  too. The trace shows a false alarm. A four-row block was packed whole, the scrollback limit dropped its top
  row while the others could not be read, and an unscroll brought those back under a blank row. The buffer
  never tore it. **Fixed here:** the oracle remembers each tall block's top row number and excuses the block
  only once that row has left the buffer. The input is kept as a regression, `block_top_evicted_while_packed`.
  The crash file the run left behind differs from it in one byte that decoding ignores: same 44 operations, and
  the same failure on `main`'s code. It passes on the final code.
- **263.C3 — Text typed in insert mode never wraps.** Found by the re-review; older than this task.
  **Fixed** in Task 264 (264.2).
- **263.C4 — The fuzz target fails after a resize with a partial block on the alternate screen.** Found by the
  re-review; older than this task. First reported as a buffer bug, which the trace refuted. A width change on
  the primary screen made the driver forget the known partial blocks of both screens, though only the primary
  reflows. A fuzzer reached it in under four minutes. **Fixed here** (`R263.8`).
- **263.C5 — The fuzz target could excuse a torn block.** Found by checking every event that moves, tears or
  packs rows against what the driver remembers, after 263.C2 and 263.C4. It had blind spots, all needing a whole
  block with the same size, text and column as a partial one: a reflow of the primary screen behind the
  alternate one; an alternate-screen height shrink; and a block erased in the same operation that evicts its top
  row. Only the first is on `main`; the fix for 263.C2 introduced the other two. The old driver accepts a torn
  block in the first two and the corrected one reports it. **Fixed here:** a screen's memory is dropped when
  that screen's rows are replaced, whichever screen shows. Compressed history is judged at the end of each input
  (`R263.10`). What is still not judged:
  - damage in rows dropped before the input ends;
  - a torn block that matches a partial one remembered on that screen. While any row is compressed, that lasts
    even after the partial one is gone;
  - a block whose top row left the buffer while a row it should still cover was compressed.

  Notes:

  - The first version followed row numbers. The review showed that a scroll region starting at the top row can
    raise them past a partial block that has not moved, which made a new false alarm (R17). Fixed before the
    gate run.
  - Forgetting after a full reset and after a cleared alternate screen has no test of its own. The memory empties
    at the next check anyway, so a test could not tell the difference. Only the width change alters a result.
  - The check also no longer reads a compressed row below a readable top-left cell. That is a guard: the layout
    has not been observed, and its test is made by hand. The local corpus also passes with the guard removed.
  - Replaying the 8,424 local and committed inputs through the corrected check finds nothing. 865 of them
    compress. 309 change the width behind the alternate screen, 11 of those with a partial primary block
    remembered, and none with a matching whole block too.
- **263.C6 — Return `multicell_ops` to 4 nightly minutes.** The nightly plan cannot expire an entry, so the
  increase of `R263.11` stays until someone removes it. **Scheduled:** `FUTURE_PLANS.md` B.118
  (`R264.23`), once 14 nightly runs have finished.
- **263.C7 — Restoring saved screen rows can bring back half a text sizing block.** Found by the third review, by
  reading; `main` has the same code. `blank_cut_blocks` checks that a block's rows would fit in the copied range
  and not that its top row is there, so a leftover lower half is copied as if whole. Reset Terminal uses it.
  Three readers agreed before anyone ran it. It then reproduced on this branch and on `d337e475`: the lower half
  comes back on row 3. **Fixed here** (`R263.12`): a block cell is copied only when the range also holds the
  block's top-left cell. The fault was found on a 4x6 screen. The
  regression input shows it on 4x5, because the target has no 6-row screen; the unit tests use 4x6.
- **263.C8 — Two ED 0 benchmarks give no usable time.** `erase_to_end_of_display_80x24` and
  `erase_to_end_of_display_from_home_80x24` ranged from -33% to +61% between Criterion rounds on a quiet machine. No
  time from either is evidence until that is diagnosed. **Scheduled:** `FUTURE_PLANS.md` B.93 (`R263.19`), because
  diagnosing a benchmark is its own investigation. The second was corrected afterwards (263.C9). It is much steadier
  and still not fit to judge a small change.
- **263.C9 — Three new benchmarks timed teardown.** Found by the pull request's review. The ED 0 case from home and the
  two snapshots after EL 2 dropped the buffer, the snapshot or the emulator inside the timed part. **Fixed here:** they
  use `iter_batched` or `iter_batched_ref` and return the value, which Criterion 0.8.2 drops after stopping the clock.
  Plain `iter` would still time it. Timed again; no instruction count changed.
- **263.C10 — An erase ended the wrap of a row the block had left.** Found by the pull request's review; **introduced by
  this branch**. `erase_tall_block_from` worked out a tall block's rows from its shape. When the top rows had been
  evicted and an unrelated line stood there, that line lost its wrap, which splits it in a copy, a selection and a
  resize. **Fixed here** (`R263.20`), with the reproducer as a unit test and a fuzz regression input. The fuzz check had
  listed this kind of fault under "not held"; it now holds it. **Audit:** the lead reported this
  function as the only site of the branch with the fault. The reviewer **refuted** that; see 263.C12 and 263.C13.
- **263.C11 — Copying a block's lower half can copy another block's text.** Found by that audit; reproduced on
  `d337e475`. **Fixed** in Task 264 (`R263.21`, 264.4), which holds the steps.
- **263.C12 — A line move erases a block's lower half instead of moving it.** Found by that audit; older than this task,
  but **this branch made it worse**: the erase now also ends the wrap of the half's row, which splits its line. IL, RI
  and SD (`erase_blocks_met_by_lines`) and a scroll of a region above the half (`erase_blocks_crossing_seam`) took the
  block's top from its shape. DL had the opposite error with fewer rows above the half than it had lost. **Fixed here**
  (`R263.23`): a block counts as cut from above only if the row above holds its previous row.
- **263.C13 — A row's wrap was judged at the wrong column.** Found by the reviewer refuting the audit of 263.C10;
  **introduced by this branch**. The code took the row's current last column instead of the one it wrapped at, which
  the buffer records. Two cases split a line that `main` keeps whole: a row wrapped at a right margin, and DECDWL. Three
  left a stale mark, as `main` does: DECDWL over a block at the wrap column, and two on a widened alternate screen.
  **Fixed here** for all five, by using the recorded column. The fuzz check made the same assumption and could not see
  it; it now uses the record too. A row with no record is still judged at its current last column. **Superseded by
  `R263.27` and `R263.40`:** no erase reads the record now.
- **263.C14 — What DECALN leaves of a block can vanish.** Found by the second audit by reading; run by the lead on
  `d337e475` and on this branch, with the same result. DECALN overwrites a block's lower rows and leaves its top rows in
  the scrollback, which also makes "a block only loses whole rows from the top" false. Two code comments said that and
  are corrected. **Fixed** in Task 264 (264.5), which holds the steps.

- **263.C15 — EL 0 split lines it had erased nothing from.** Found by the third audit (R57) and by running R51;
  **introduced by this branch**. With a left margin, a stale record, or the cursor right of the column a row wrapped at,
  EL 0 over blank columns ended a real wrap. **Fixed here** (`R263.30`).
- **263.C16 — EL 0 looked for the wide character at column 0.** Found by the lead building the case the text rule leaves;
  **introduced by this branch**. With a left margin and old text in the gap, a real wrap was ended. **Fixed here**
  (`R263.32`).
- **263.C17 — A scroll inside left and right margins leaves the wrap column behind.** Found by the second audit (R51); the
  record goes stale on `d337e475` too, where it puts a combining mark on the wrong letter. Since `R263.40` no erase reads the
  record, so that is all it does. **Fixed** in Task 264 (264.6), which holds the sizing.
- **263.C18 — ED 1 on the last cell of a double-width last row is not a full clear.** Found by the third audit (R62), run by
  the lead: the first screen row stays joined to the scrollback, as on `d337e475`. **Closed** as matching xterm (`R264.6`).
- **263.C19 — The column a wrap landed on is not recorded.** Found by the lead building the case option A leaves;
  **introduced by this branch**. With margins turned off, reset or changed after the wrap, EL 0 over old text in a wide
  character's gap ended a real wrap. **Fixed here** (`R263.40`). Nothing needs that column any more, so it is not scheduled.
- **263.C20 — EL 0 counted text that was not the wrapped line's.** Found by the fourth audit (R68 to R70), run by the lead;
  **introduced by this branch**. Old text right of the wrap column, or a tall block's lower half, made EL 0 split a line it
  had not touched, without any margins on a double-width row. **Fixed here** (`R263.36`), which also ends the split of
  263.C17. **Not enough:** the fifth audit found eight more (R78 to R85). `R263.40` ends the whole group.
- **263.C21 — The fuzz check would have reported a correct buffer.** Found by the fourth audit (R73). It asked the same wrong
  question as 263.C20, so it demanded those splits. **Fixed here.**
- **263.C22 — The fuzz target rarely reaches EL 0 on a wrapped row.** Found by the lead while counting for `R263.39`; the EL 0
  rules are this branch's. The 13,289 saved inputs hold 430 such erases, and the 129 committed ones hold 8. The evidence for
  EL 0 is the comparison of two builds, not the fuzz runs. **Done** in Task 264 (264.7).
- **263.C23 — `one` and `two` still join when EL 0 follows each word.** Older than this task, the same on `d337e475`: EL 0 past
  column 0 ends no wrap (`R263.40`). **Closed** as a limit in Task 264 (`R264.7`), which holds the reproduction.
- **263.C24 — fish leaves some wrapped commands of wide characters in two lines.** Found by recording shells for the ECH and DCH
  question; the same on `d337e475`. fish sends `CR LF` itself at some row ends, and no wrap is marked there. On
  `d337e475` such a row could still join by a mark left from an earlier, longer command, and now it does not (10 of
  150 random sessions, and 4 of 100 in the run with Tab and Ctrl-D; 38 of the 150 have such a row on `d337e475` too). **Closed** as fish's own choice (`R264.8`).

### Task 263 measurements

`R263.5` (orchestrator): Callgrind instruction counts run now; the Criterion passes wait for a scheduled
window. "Before" is a plain export of `d337e475`.

**Prediction, written before any measurement:** ED moves most, because clearing rows that are already blank
was very cheap and each cleared row now also has its mark checked. The wide-line edits and
`build_snapshot()` should not move beyond noise.

**The prediction was wrong on both counts that mattered.** EL 1 moved most, not ED, and the wide-line edits
did move. Only `build_snapshot()` held. First pass, instructions, `d337e475` against `1732cc78`:

| Benchmark                              | Before  | After   | Change |
| -------------------------------------- | ------- | ------- | ------ |
| `el1_to_head`                          | 37,440  | 40,840  | +9.08% |
| `erase_to_end_of_display_80x24`        | 395     | 425     | +7.59% |
| `ech_from_continuation`                | 21,280  | 22,073  | +3.73% |
| `erase_display_200x50`                 | 94,294  | 97,776  | +3.69% |
| `erase_display_80x24_bce`              | 68,722  | 70,409  | +2.45% |
| `dch_on_continuation`                  | 47,000  | 47,793  | +1.69% |
| `el0_from_continuation`                | 460,240 | 460,873 | +0.14% |
| `ich_on_continuation`                  | 243,264 | 243,191 | -0.03% |
| `su_margins_straddle`, `sd_..`         |         |         | 0      |
| `build_snapshot()`, six measured cases |         |         | 0      |

- **EL 1 is fixed, not accepted.** It worked out how far the erase reached on every call, even with no wrap to
  end. EL 1 and ED 1 now look for a wrap first.
- **`R263.6`** (orchestrator): ED 0's +7.59% is accepted. That benchmark leaves the cursor on the last cell, so
  it erases almost nothing and 30 fixed instructions look large. A case that starts from home is added, and
  both numbers are reported.
- The full clears are the worst case: every row in them really is wrapped, at about 70 instructions a row.

Final figures, on the committed code.
The case that starts from home showed that ED 0 did cost something
(+6.01%), so `R263.6` was not stretched to cover it. A single row lookup in the shared helper barely helped
and took ECH to +7.50%, so it was dropped. Starting the new line in the loop that already clears each row
fixed it:

| Benchmark                                 | Before  | After   | Change |
| ----------------------------------------- | ------- | ------- | ------ |
| `erase_to_end_of_display_from_home_80x24` | 30,313  | 30,565  | +0.83% |
| `erase_to_end_of_display_80x24`           | 395     | 421     | +6.58% |
| `erase_display_200x50`                    | 94,120  | 94,385  | +0.28% |
| `erase_display_80x24_bce`                 | 68,706  | 68,841  | +0.20% |
| `el1_to_head`                             | 37,440  | 39,229  | +4.78% |
| `ech_from_continuation`                   | 21,280  | 22,073  | +3.73% |
| `dch_on_continuation`                     | 47,000  | 47,793  | +1.69% |
| `el0_from_continuation`                   | 460,240 | 460,909 | +0.15% |
| `el0_unwrapped_80x24`                     | 60,000  | 60,397  | +0.66% |
| `el0_wide_gap_80x24`                      | 4,584   | 7,872   | +72%   |
| snapshot, `after_el2_wrapped`             | 75,081  | 86,709  | +15.5% |
| snapshot, `after_el2_unwrapped`           | 58,003  | 58,003  | 0      |

ICH is +0.05%, SU and SD are unchanged, and so are the ten existing `build_snapshot()`
cases that were counted. What is left buys the wrap check on each erased row. Two of the new cases are over the 5% limit:

- **EL 0 that keeps a wide character's wrap** goes from 191 to 328 instructions an erase (346 before
  it stopped looking up the start of the character twice). It erases one column, so
  the base is tiny. The cost is deciding whether to keep the wrap, and only a wrapped row pays it.
- **The snapshot after EL 2 on a wrapped row** costs 11,628 instructions more. The row below now starts a new
  line, so it is flattened again. The snapshot stores that line break, so the work is needed. A row that does not
  wrap costs nothing extra.

A first count gave +6.41% for `el0_unwrapped_80x24`. It was wrong: the benchmark checked its fixture with 24
erases, and Callgrind counted those in every EL 0 benchmark in the file. The check is gone. A check of a
benchmark's fixture must not call the function being counted, even outside the timed part. The snapshot benchmarks
do call `build_snapshot()` at setup. They were counted call by call, and need to be again.

A count repeats exactly for one build. Between two builds of the same product code it moved by up to 0.2%.

The check at the end of each fuzz input, replaying the same 8,398 inputs (Callgrind, two runs each, on a replay
program built without the sanitizer):

| Variant                                  | Instructions (billions) | Change | Inputs judged again |
| ---------------------------------------- | ----------------------- | ------ | ------------------- |
| No final check                           | 24.326 / 24.337         |        | 0                   |
| Hidden primary judged only if compressed | 24.474 / 24.476         | +0.59% | 418                 |
| Hidden primary always judged (kept)      | 24.443 / 24.439         | +0.45% | 1,495               |

The middle variant scans the rows after every checked operation to know whether they are compressed. The others
do not, so the inversion belongs to how it was written and not to the rule.

Repeated on the final code for the two variants that matter, on the 8,398 inputs: 20.461 / 20.455 without the
final check and 20.547 / 20.545 with it, +0.43%. Executions per second were tried on the final code and are
unusable: five of ten samples began with the machine at most 6% idle. The one pair that began quiet gave 282
without the check and 275 with it, which is a single pair and weak evidence.

**Fuzz gate**, on `10c83ead` in the exclusive window: `multicell_ops` for 301 seconds, 103,237 runs from 8,398 saved
inputs, no failure.

**Criterion**, in the same window: six before-and-after rounds of 31 benchmarks, every sample at least 97% idle at
its start. Round 1 followed a period of heavy load and was out of line (+28% on cases whose instruction counts are
equal), so the spare replaces it.
The figures are medians of the five round medians. Keeping round 1 instead of the spare changes no conclusion.
`el0_wide_gap_80x24` rose 43% (251 to 359 ns for 24 erases). It returns its buffer, so no teardown is in it.

The corrected benchmarks (263.C9) were timed again in a second window, five rounds after a discarded first one:

| Benchmark                                 | Before  | After   | Change | Rounds          |
| ----------------------------------------- | ------- | ------- | ------ | --------------- |
| snapshot, `after_el2_wrapped`             | 4.58 us | 4.76 us | +3.8%  | -3.6% to +7.3%  |
| snapshot, `after_el2_unwrapped`           | 2.77 us | 2.61 us | -5.7%  | -11.4% to -4.8% |
| `erase_to_end_of_display_from_home_80x24` | 6.24 us | 6.24 us | 0.0%   | -8.0% to +12.4% |

- **The band is about 6% here.** The unwrapped snapshot was faster in every round with identical instruction counts, so
  that much comes from the build. Times can therefore speak only to the kept wrap; the counts are the evidence for
  everything else.
- The wrapped snapshot had read +8% with teardown timed. The lead predicted it would rise once the base shrank. It fell.

**After 263.C10** (`b73c44e1`), two Callgrind runs each. Two published counts moved, both snapshots, and both repeat:

| Benchmark                       | Before | Published | Now    | Change |
| ------------------------------- | ------ | --------- | ------ | ------ |
| snapshot, `after_el2_wrapped`   | 75,081 | 86,709    | 86,661 | +15.4% |
| snapshot, `after_el2_unwrapped` | 58,003 | 58,003    | 57,977 | -0.04% |

263.C10 changed no snapshot code, so the likely cause is how the build is laid out; that was not checked. Every other
count is the same. The times above were taken before 263.C10 and not repeated.

The fuzz gate was run again on that code: `multicell_ops` for 301 seconds on a shared machine, 81,096 runs, no failure.

**After `R263.30` and `R263.32`** (`50688efd`), two identical Callgrind runs each, the same benchmark files on both sides:

| Benchmark                                 | Before  | After   | Change |
| ----------------------------------------- | ------- | ------- | ------ |
| `erase_to_end_of_display_from_home_80x24` | 30,313  | 30,565  | +0.83% |
| `erase_to_end_of_display_80x24`           | 395     | 421     | +6.58% |
| `erase_display_200x50`                    | 94,164  | 94,429  | +0.28% |
| `erase_display_80x24_bce`                 | 68,695  | 68,830  | +0.20% |
| `el1_to_head`                             | 37,440  | 38,389  | +2.53% |
| `ech_from_continuation`                   | 21,280  | 22,073  | +3.73% |
| `dch_on_continuation`                     | 47,000  | 47,793  | +1.69% |
| `ich_on_continuation`                     | 243,264 | 243,264 | 0      |
| `el0_from_continuation`                   | 460,240 | 461,108 | +0.19% |
| `el0_unwrapped_80x24`                     | 60,000  | 60,516  | +0.86% |
| `el0_wide_gap_80x24` (changed meaning)    | 4,584   | 6,408   | +40%   |
| `el0_wide_gap_old_text_80x24` (new)       | 8,856   | 14,208  | +60%   |
| snapshot, `after_el2_wrapped`             | 75,081  | 86,709  | +15.5% |
| snapshot, `after_el2_unwrapped`           | 58,003  | 58,003  | 0      |

SU and SD, the scrollback erases and the other six `build_snapshot()` cases are equal on both sides. `el0_wide_gap_80x24` used
to time the wide character exception and now times an erase of blanks, so neither its earlier +61% (4,584 to 7,368, at
`d1aa6e32`) nor its +43% in time can be compared across this commit.

The fuzz gate on that code: `multicell_ops` for 301 seconds on a shared machine, 82,970 runs, no failure.

**After `R263.36`** (`8e219a88`) four counts moved, all EL 0's: `el0_from_continuation` 461,309 (+0.23%), `el0_unwrapped_80x24`
60,637 (+1.06%), `el0_wide_gap_80x24` 6,864 (+50%) and `el0_wide_gap_old_text_80x24` 14,448 (+63%). The rest of the table above
repeats exactly. The fuzz gate: 80,606 runs in 301 seconds on a shared machine, no failure.

**EL 0 never ends a wrap that `50688efd` keeps** (`R263.36`). A program linked both builds, fed them the same random bytes and
resizes, and compared cells, wraps, wrap columns and the cursor after every step. The one difference allowed was at an EL 0:
the old build ends the cursor row's wrap and the new one keeps it.

| Sequences | Steps       | EL 0 on a wrapped row | Both end  | Both keep | Only the new one keeps | Anything else |
| --------- | ----------- | --------------------- | --------- | --------- | ---------------------- | ------------- |
| 3,000,000 | 234,683,177 | 6,670,593             | 5,395,498 | 1,101,838 | 173,257                | 0             |

With the two builds swapped it reports violations within 116 sequences, so it can fail. Each sequence stops at its first
difference, so nothing is known about what follows one.

**How often the fuzz check accepts either outcome**, as a share of EL 0 on a wrapped row, counted in a scratch copy:

| Inputs                                       | EL 0 on a wrapped row | Either accepted | Share | Of those, margins off |
| -------------------------------------------- | --------------------- | --------------- | ----- | --------------------- |
| The random inputs of the comparison above    | 6,670,593             | 89,065          | 1.3%  | 34,634                |
| `multicell_ops`, 13,289 locally saved inputs | 430                   | 2               | 0.5%  | 2                     |
| `multicell_ops`, 129 committed inputs        | 8                     | 0               | 0     | 0                     |

Applied to the first row, the check's rules expect 1,275,095 wraps kept, exactly as many as the new build kept.

**EL 0 past column 0 leaves every wrap as `main` does** (`R263.40`). A program linked `d337e475` and the final code, fed both the
same random bytes and resizes, and compared cells, wraps, wrap columns and the cursor after every step. Two runs of
3,000,000 sequences each:

| Run                                    | Steps       | EL 0 past column 0 | On a wrapped row | Of those, builds still equal | Violations |
| -------------------------------------- | ----------- | ------------------ | ---------------- | ---------------------------- | ---------- |
| Every operation                        | 240,000,000 | 25,804,107         | 6,564,882        | 3,209,449                    | 0          |
| Without the erases that may end a wrap | 232,748,359 | 27,241,786         | 9,638,314        | 9,638,308                    | 0          |

- **Two checks.** While the builds are equal, they must stay equal across such an EL 0. At every one, equal or not, neither build may
  change a wrap or a recorded wrap column.
- **The limit.** An erase that is meant to differ makes the builds diverge, in 84% of the sequences of the first run. From there
  only the second check holds. The second run leaves those erases out, so nearly all of it is compared in full.
- **The control.** With one EL 0 past column 0 (from column 7) made to end the wrap, both checks fail, each within 200 sequences.
- **Ten sequences of the second run differ for another reason,** and all ten were read: `main` erases what is left of a block whose
  top has gone, and this branch moves it (`R263.29`). No wrap differs.
- The byte tests for EL 0 past column 0 were also run on `d337e475`, and all pass there.

**After `R263.40`**, two identical Callgrind runs each. The four EL 0 counts are the only ones that moved:

| Benchmark                     | Before  | After   | Change |
| ----------------------------- | ------- | ------- | ------ |
| `el0_from_continuation`       | 460,240 | 460,280 | +0.01% |
| `el0_unwrapped_80x24`         | 60,000  | 60,024  | +0.04% |
| `el0_wide_gap_80x24`          | 4,584   | 4,608   | +0.52% |
| `el0_wide_gap_old_text_80x24` | 8,856   | 8,880   | +0.27% |

That is one instruction per erase. The +50% and +63% above were the cost of deciding what an erase had erased. Both wide gap
benchmarks now time a plain EL 0 past column 0, so `R263.35` applies to them again. They were not timed (`R263.41`).

The fuzz run on that code: `multicell_ops` for 301 seconds on a machine that was also building, 39,977 runs, no failure.

**What still splits a line that `d337e475` keeps whole:** ECH and DCH, wherever they act on the row, by the rule matched to xterm. Run on
both at 10 columns: `abcdefghijklm`, the cursor on `e`, DCH 1, widened. `d337e475` gives `abcdfghijklm`, the final code `abcdfghij` and
`klm`. No other operation ended a wrap in the comparison above, apart from the erases ruled to.

**What that does to a command being edited.** Shells were recorded at 20 columns with clean configurations: a wrapped command, the
cursor moved into it, then 35 random edits (deleting characters and words, inserting, yanking, undoing). The bytes were replayed on
both builds, and after every edit the wraps between the command's rows were compared. Line selection and widening were looked at only in
a separate set of 96 fixed edits.

| Shell | Sessions | Steps  | DCH that ended a wrap | Sessions with a command split that `d337e475` keeps whole |
| ----- | -------- | ------ | --------------------- | --------------------------------------------------------- |
| zsh   | 700      | 27,300 | 5,020                 | 0                                                         |
| bash  | 250      | 9,750  | 170                   | 0                                                         |
| fish  | 150      | 5,850  | 0                     | 10 (263.C24)                                              |

Those runs left out Tab and Ctrl-D, which print lists under the command. A second run included both: 700 sessions, 27,300 steps, the same
number of rows on both builds at every step. Every row joined on `d337e475` and not here was classified, 260 in 107 sessions:

| Shell | Sessions | With a difference | Completion list rows | Shell had exited | Raw key echo or other output | Command split |
| ----- | -------- | ----------------- | -------------------- | ---------------- | ---------------------------- | ------------- |
| zsh   | 400      | 74                | 74                   | 0                | 0                            | 0             |
| bash  | 200      | 16                | 0                    | 16 (Ctrl-D)      | 0                            | 0             |
| fish  | 100      | 17                | 7                    | 0                | 6                            | 4 (263.C24)   |

- **zsh** ends the wrap and restores it in the same redraw: after each DCH it writes the row's last character and the next row's first,
  which autowraps. **bash** deletes only on the command's last row; the 170 are commands that got a row shorter. No shell sent ECH.
- **Not covered:** vi mode, plugins that redraw the line, right prompts, other widths, and other programs' line editors.

### Task 263: the EL 0 rule and fish

The re-review found that fish loses a real wrap when a character is inserted into the first row of a wrapped
line of wide characters. The last one no longer fits, so fish sends EL 0 for the one column left over, then
`CR LF`. The orchestrator asked whether the EL 0 rule could go. Measured on a copy of the code:

| Case, at 20 columns                               | EL 0 ends the wrap | Never  | Only from column 0 | Kept for a wide character's gap |
| ------------------------------------------------- | ------------------ | ------ | ------------------ | ------------------------------- |
| `one` / `two` after EL 2                          | Apart              | Apart  | Apart              | Apart                           |
| `one` / `two`, EL 0 before the text               | Apart              | Joined | Apart              | Apart                           |
| `one` / `two`, EL 0 after the text                | Apart              | Joined | Joined             | Apart                           |
| fish, wide characters                             | Lost               | Kept   | Kept               | Kept                            |
| 19 columns of text over a line of wide characters | Apart              | Joined | Joined             | Joined                          |
| Tests that fail                                   | 0                  | 6      | 6                  | 1                               |

The last column keeps the wrap only when EL 0 starts past column 0 and the columns it blanks are fewer than
the wide glyph or block starting the next row needs, which is the test `wrap_gap_joins` already makes for copy
and word selection. **Adopted (`R263.7`).** The one test it fails erased exactly such a gap, so it pinned the old
rule. The last row but one is what the rule still gets wrong, and is recorded as a known limit.

**Replaced by `R263.40`,** which takes the "Only from column 0" column. Its cost was measured here from the start: the third row
joins, as on `main`.

### Task 263 verification

The version's three commands, `cargo xtask vt check`, `cargo xtask changelog check`,
`cargo xtask lint-markdown` and `cargo xtask check-windows`. Every new test is run against the unfixed code
first and must fail there, except those for behaviour that stays. The buffer and `terminal_state` fuzz
targets replay clean. Erase and `build_snapshot()` benchmarks run before and after, once the maintainer
agrees to share the machine.

---

## Task 264 — Insert-Mode Text Never Wraps

**Activated 2026-12-28.** Allocated by the maintainer from 263.C3. **All subtasks done 2026-12-29;** 263.C6 moved to `FUTURE_PLANS.md` B.118.

Text typed in insert mode (IRM) past the last column is lost instead of wrapping.

- **Reproduction:** on a 10x5 screen, `ESC [ 4 h` then `abcdefghijklmn`
  (`1b 5b 34 68 61 62 63 64 65 66 67 68 69 6a 6b 6c 6d 6e`). freminal shows one row, `abcdefghin`: each
  character after the tenth overwrites the last column, so `jklm` is lost. Expected: `abcdefghij`, wrapped onto
  `klmn`. The same at `d337e475`, before Task 263.
- **Cause:** the columns for each character are opened before it is written, and `Buffer::insert_spaces` calls
  `settle_wrap`, which drops the pending wrap. That is right for ICH (`CSI @`) and wrong for a write. Both use
  `insert_spaces`, so the fix has to tell them apart.
- **Reference terminals, from source:** xterm (`dotext`) resolves the pending wrap with `WrapLine` before the
  write that calls `InsertChar`. Ghostty (`print`) also wraps first, and then inserts only when not at the end of
  the line. tmux (`screen_write_cell`) opens the columns first, but that leaves its cursor past the last
  column, so it still wraps. kitty (0.51.1, `draw_text_loop`) wraps, then opens the columns, then writes.
- **Why it was kept out of Task 263:** the fix is in the text write path. That is the blast radius that also
  deferred `R263.4`, and it needs its own insert benchmarks.
- **Also here:** 263.C6, returning `multicell_ops` to 4 nightly minutes after 14 runs.
- **Also here:** 263.C11, 263.C14, 263.C17, 263.C18, 263.C22 to 263.C24, below.
- **To settle at activation:** wide characters and text sizing blocks that do not fit, DECAWM off, and left and
  right margins. The kept-across-a-write rule of the `multicell_ops` target already covers the wraps.

### Task 264 activation pass

Run on `4ff2b0d0` in a scratch copy, and read from xterm 415, kitty 0.51.1, Ghostty `main` and fish 4.9.3.

- **Wide characters are lost too.** At 10 columns in insert mode, `中文中文中文中` loses the fifth character. A wide
  character that does not fit also pushes out the character in the last column before it wraps.
- **Text sizing blocks already wrap.** `draw_block` finds its place before it opens columns.
- **DECAWM off already matches replace mode,** for a narrow and for a wide character.
- **`holds_whole_block` does miss a remnant.** A restore copies the top row that DECALN left as if it were whole.
- **263.C18 matches xterm.** `do_erase_display` compares the cursor with `max_col`, which is not halved.

### Task 264 rulings

All by the orchestrator, 2026-12-28.

- **`R264.1`** — 264.1 to 264.4 and 264.7 wait for Task 81's pull request (#753), which edits their files.
- **`R264.2`** — a wide character that does not fit wraps, leaves the last column alone, and opens its columns on the new row,
  as in xterm and kitty. Ghostty does not open them there.
- **`R264.3`** — columns open only up to the right margin, and none with the cursor outside the margins. This is ICH's rule.
- **`R264.4`** — insert-mode text on the lower row of a tall block moves past it, **unless Task 249 decided otherwise. It did:**
  `R249.1` (maintainer) lists IRM among the cell edits that erase a block whole (`DESIGN_DECISIONS.md`, "Erasing a
  Text-Sizing Block Erases It Whole, History Included"). **Not done.** Today's erase stays, and so does its test. The
  inconsistency with replace mode, block drawing and kitty is on the maintainer's queue; `R249.1` stands until then.
- **`R264.5`** — 263.C17 aims at what an ordinary screen does with the same text: the mark is dropped.
- **`R264.6`** — 263.C18 closes as matching xterm.
- **`R264.7`** — 263.C23 closes as a documented limit and `FUTURE_PLANS.md` B.89 stays open. Judging the write would split real
  lines: line editors move to a wrapped row and rewrite it from column 0.
- **`R264.8`** — 263.C24 closes as fish's own choice, once one recorded session confirms what its source says. It does; see below.
- **`R264.9`** — 264.C1 is fixed here, as 264.3.
- **`R264.10`** (2026-12-29) — on a double-width or double-height row, insert-mode text at a cursor past the row's last usable
  column is dropped before any columns open, as in xterm, and gets its own changelog entry. **What it moved,** probed after
  the ruling: only the cells from the cursor on, which such a row does not show. They show once the row returns to single
  width: on a 10-column row of `ABCDEFGHIJ`, `x` at column 6 left `ABCDE FGHI`, and now leaves the text as it was. Margins do not
  add a visible case, because line-size controls do nothing under DECLRMM (`R220.1`).
- **`R264.11`** (2026-12-29) — insert mode opens the columns for a whole run at once (264.10), and that lands before 264.3. No cap
  on REP: the cost comes from shifting the row once per character, and a cap would leave typed text slow. A run must give the
  same screen as the same characters written one at a time, checked by a differential test. Any difference stops the work.
- **`R264.12`** (2026-12-29) — with autowrap off, an overflowing character may be skipped only once later ones have pushed it off the
  end of the shifted columns. The first rule kept only the last character and the last wide one before it, and the
  differential test refuted it: on a double-width row the text ends at half the width but the shift runs the full width, so
  characters pile up in the hidden half. Smallest case: `abcd` on a two-column double-width row gives `dc` one at a time and gave `db`
  as a run. A fallback for those rows was declined, because they are the worst case below.
- **`R264.13`** (2026-12-29) — in a margin scroll the wrap record moves with its text; a row whose text did not wrap onto the next, or was
  separated from it, has nothing to attach to. On every screen, a last column left unused by a wide character that did not fit is
  nothing to attach to either, so a mark with no base character is dropped. That is an ordinary-screen change with its own
  test and changelog entry. This replaces an earlier rule, dropping the record because wrap marks do not move, which measurement
  refuted: it lost about 30,000 marks in 300,000 sessions that the old code placed correctly.
- **`R264.14`** (2026-12-29) — a wrap column too large to store records "nothing to attach to", not "nothing recorded". When the column
  is unknown a dropped mark is better than one that may be on the wrong cell, and the answer does not depend on how wide a terminal can be.
- **`R264.15`** (2026-12-29) — moving the wrap marks themselves in a margin scroll is `FUTURE_PLANS.md` B.113, not part of this task: it
  touches reflow, copying and selection.
- **`R264.16`** (2026-12-29) — a last column a wide character left unused counts as empty only if it is blank. It can hold older text:
  `abcdef`, back to the start, `ABCDE中` leaves `f` there, and a mark belongs on `f`. **When** it is judged is `R264.18`'s.
- **`R264.17`** (2026-12-29) — the fuzz fixture `wrapped_at_a_margin` types a space into the last column, so its wrap is still recorded
  there and its assertion is unchanged. The assertion is setup, not a pinned finding: it came with 263.C13, whose committed
  reproducer is `el_1_leaving_text_after_margins_changed`. No erase reads the record now (`R263.27`, `R263.40`), only combining marks.
- **`R264.18`** (2026-12-29) — the unused column is judged blank **when the mark arrives**, not when the text wraps. The row records the
  column and that the wrap left it unused; the reader looks at the cell. Judged at the wrap, the rule dropped marks that belonged on
  text written there later, or on text a reflow moved there.
- **`R264.19`** (2026-12-29) — inside margins, 5,445 more marks dropped are accepted, against 31,193 fewer wrongly placed. **Never quote the
  first without the second.** `FUTURE_PLANS.md` B.113 has the figures and causes.
- **`R264.20`** (2026-12-29) — a gate per subtask is not a gate per task. `keystrokes_ascii` stands at **+1.76% over the whole task**
  (1,879,080 to 1,912,200 instructions, line 2%): 19,680 up to 264.3, 12,960 from 264.6 and 480 from the pull request review. The increase is 69
  instructions for each of the 480 characters typed; what is left before the line is 4,461 in all, about 9 for each. A review fix on that path is measured before it is committed; one that would pass 2% stops for a ruling. The pull request
  states the total and its parts.
- **`R264.21`** (2026-12-29) — a character that widens in a later read still overwrites the next letter in insert mode. That is a recorded
  decision ("An attach does not honour IRM"), so reversing it is the maintainer's: `FUTURE_PLANS.md` B.117. The changelog names the case.
- **`R264.22`** (2026-12-29) — when the alternate screen is narrowed past a recorded wrap column, the row has nothing to attach to. **Only the
  alternate screen has this case:** the ordinary one reflows and records its wraps again, the alternate one is cut off, so the record
  named a column that no longer exists and the reader fell back to the margins. It is this task's fault a fourth time, a recorded
  answer going stale, in a place the earlier fixes did not reach.
- **`R264.23`** (2026-12-29) — 263.C6 becomes `FUTURE_PLANS.md` B.118. Its trigger is 14 completed nightly runs, not the date they are expected.

### Task 264 subtasks

One worktree, so they run in sequence. A failing test comes first and is committed with its fix.

- **264.1 — Insert-mode benchmarks.** Narrow, wide, mid-row and wrapping text through `handle_incoming_data`, which reads the same
  before and after the fix. Lands before 264.2, which needs the baseline. **Done;** baselines are below.
- **264.2 — The fix.** Insert mode moves into the buffer's write loop: take the wrap, open the columns, write. ICH keeps
  `settle_wrap`. The fuzz driver's copy of the old loop goes. Tests: the reproduction, wide characters, DECAWM off,
  margins, double-width rows. Callgrind on insert and replace. **Done.** Three more cases changed, with autowrap on or off, each
  with a test that fails on the old code; none changes which blocks are erased:
  - Text that skips past a tall block from left of the left margin opens columns where it lands, inside the margins. A block
    drawn there already did.
  - Text with no room on a double-width row is dropped and shifts nothing (`R264.10`).
  - A wide character that can never fit its line is dropped and shifts nothing. Only a double-width row on a two-column
    screen is that narrow; the old code blanked the row.
- **264.10 — Insert mode writes a run at a time** (`R264.11`, `R264.12`). Runs before 264.3. **Done.** One shift for each run that fits on
  a row. Correctness rests on this implementation's tests, not on the prototype: 1,200,000 random screens compared with the same
  characters written one at a time gave no difference, as did every narrow/wide sequence up to eight long on small rows. The
  suite keeps 4,000 of the random screens, and `multicell_ops` makes the same comparison. **That
  check is the price, not a slower buffer:** replaying 8,079 saved inputs, it takes 51% more instructions and 30% fewer inputs per second
  (19.31 to 29.16 billion), and with every check off the whole task up to 264.6 changes the count by -0.6% (1.703 to 1.692 billion).
  No extra fallback was needed. A follow-up sends a single character straight to the write loop, so the reference those
  comparisons use no longer runs the grouping code; the 1,200,000 screens were compared again after it, with no difference.
  The slower fuzz target is the price of the comparison, not a regression.
- **264.3 — REP honours insert mode** (264.C1). **Done.** REP writes its whole count in one call. That is a **sender-controlled
  allocation of up to about 1.3 MB** (65,535 cells of 20 bytes), bounded by `REP_MAX_COUNT` and freed when the repeat ends. Passing
  a character and a count instead would need a second copy of the grouping rule, which was wrong twice in this task.
- **264.4 — 263.C11.** Copy takes a block's text only if every row from its top to the copied one is there. **Done.** Three
  of its six tests fail on the old code; each also runs on compressed rows.
- **264.5 — 263.C14.** A move up treats a block as cut only if the row below holds its next row, and `holds_whole_block` looks
  at every row. **Done.** The same fault was in the restore of saved rows; both have a test that failed before the fix.
- **264.6 — 263.C17.** **Done.** The wrap record moves with its text in a margin scroll, a wrap that causes such a scroll is
  recorded, and an unused last column is judged when the mark arrives. `Row` and `Cell` did not grow; the largest column recorded is
  32,765, and beyond it marks are dropped. Margin scrolls cost 0.54% (up) and 0.53% (down) more instructions.
- **264.7 — 263.C22.** **Done.** A fuzz operation puts the cursor on a wrapped line and runs EL 0 there. If no line wraps on the screen
  it writes one first, through the ordinary text operation and its checks. On 20,000 fixed random inputs, EL 0s on a row whose line
  goes on below rose from 358 to 659 (+84%); the first version wrote no line and reached 406. With EL 0 broken on purpose at column 1, 139 of
  those inputs fail, from 56, and no older committed input does. Committed inputs decode as before.
- **264.8 — Documents.** **Done.** `DESIGN_DECISIONS.md` ("Insert Mode Wraps, and Writes a Run at a Time", "The Recorded Wrap Column",
  and corrections to two older sections), six changelog fragments and one extended. The IRM and REP entries under `docs/vt/` came with
  their fixes. The `fuzz/README.md` row is extended too.
- **264.9 — Branch review and fixes.** **Done.** Eight findings. **F1:** `cargo xtask check-docs` failed, which CI runs and the lead's checks did
  not. The list now runs `cargo xtask ci` and every other command of `ci.yml` that can run on Linux. **F2:** B.117. **F3:** a character
  widened from the next row left a record on a blank; fixed. **F4:** `R264.22`; fixed. **F5:** the random margin test could not fail on a mark
  on a wrong wide character; the old code puts 256 there in 30,000 sessions, the new code none; the test now counts them. **F6, F7:** two
  statements in the documents, corrected. **F8:** `MASTER_PLAN.md`, for the orchestrator.
- **264.9, from the pull request review: a wrap past a tall block.** **Done.** A block moved past a taller one, wrapping with a column to spare,
  recorded that column as written, so a mark on the next row landed on a stored blank there. The review named the block path; ordinary text moved
  past a block did the same. "Did this line stop short?" was worked out in several places. `WrappedLine::written_up_to` now decides it for
  every wrap, and `advance_row_for_wrap`, which assumed a full line, is gone.
  - **Why a fault that `main` has is fixed here:** all three kinds of write fail on `main` (`f8b0f42b`), but 264.6 introduced the rule for an
    unused column, and these two paths broke it.
  - **Blind to an input shape.** The two 300,000-session comparisons drew blocks one row high. Moving past a block needs a taller one. Drawing
    more kinds of input fixes this, and a generator has to be tried on the faulty version to show that it can find the fault.
  - **Blind to a fault shape.** One of them compares margins with an ordinary screen, the other new code with old. Both sides were wrong in the
    same way, so tall blocks would have counted as agreement. **No amount of generating fixes this: it takes a check that knows what is
    correct, not only what differs.** The new seeded test has one: a mark never lands on a column that was blank before the write and
    still is. In 6,000 sessions it finds 19 (text), 73 (one-row blocks) and 99 (tall blocks) before the fix and none after.
  - **What that test leaves out:** its writes never scroll. A scratch run of 300,000 sessions took 156,999 wraps, 44,456 of which scrolled. No mark
    landed on a column left blank; `main`, which has no rule for unused columns, put 25,071 there.

**Moved on:** 263.C6 and the increase of `R263.11` are `FUTURE_PLANS.md` B.118. They wait for 14 nightly runs, which began on
2026-12-28.

### Task 264 cleanup entries

- **264.C1 — REP ignores insert mode.** Found during activation; not part of the original task. `handle_repeat_character` calls
  `insert_clusters` directly, so `CSI b` overwrites where the same typed text would shift. xterm (`CASE_REP` calls
  `dotext`) and kitty (`screen_repeat_character` calls `screen_draw_text`) both shift. **Fixed** in 264.3.

### Task 264 measurements

**Do not compare these with a raw Callgrind total.** They count only the `handle_incoming_data` calls each benchmark itself times, one
iteration, read from the benchmark's own call edge. Other groups' setup calls the same function, which adds about 5.4 billion
instructions that vary by tens of millions between runs. Counted this way, two runs of the baseline (`d4684a2e`) agree exactly.

| Benchmark (`bench_parse_insert_mode`) | Before    | 264.2     | 264.10    | Change |
| ------------------------------------- | --------- | --------- | --------- | ------ |
| `mid_row_ascii`                       | 1,206,787 | 1,213,075 | 288,606   | -76.1% |
| `mid_row_wide`                        | 985,444   | 988,732   | 549,421   | -44.2% |
| `keystrokes_ascii`                    | 1,879,080 | 1,886,280 | 1,898,760 | +1.0%  |
| `wrapping_ascii`                      | 1,972,654 | 2,017,037 | 662,135   | n/a    |
| `wrapping_wide`                       | 2,199,467 | 2,203,470 | 1,492,333 | n/a    |
| `replace_mid_row_ascii`               | 195,093   | 195,285   | 195,525   | +0.2%  |

**On the last code commit** `keystrokes_ascii` is 1,912,200 (+1.76%), `mid_row_ascii` 289,326, `mid_row_wide` 550,141 and
`replace_mid_row_ascii` 196,197 (+0.57%). Ordinary writing (`bench_handle_incoming_data`) costs at most 0.20% more than before the task.

The two `wrapping` rows did different work before 264.2, so their change from the baseline is not a comparison. 264.2 and 264.10 do
the same work there. The 264.10 column includes a follow-up that
writes a single character directly: without it `keystrokes_ascii` stood at 1,942,920 (+3.4%), the price of looking for a run that
cannot exist. Ordinary text (`bench_handle_incoming_data`, all five) moves by +0.06% to +0.11%.

**What a repeat costs in insert mode.** Millions of instructions for one `CSI 65535 b` on a 50-row screen of full rows, with 264.3
applied. `REP_MAX_COUNT` (65,535) bounds the count, not the count times the row width; it was chosen when a repeat always
overwrote.

| Columns, autowrap, character | Replace | One at a time | Ratio | Prototype run | Ratio |
| ---------------------------- | ------- | ------------- | ----- | ------------- | ----- |
| 80, on, narrow               | 6.2     | 80.5          | 13x   | 19.3          | 3.1x  |
| 200, on, narrow              | 6.3     | 113.1         | 18x   | 18.6          | 2.9x  |
| 500, on, narrow              | 6.1     | 312.6         | 51x   | 19.8          | 3.2x  |
| 500, on, wide                | 15.2    | 215.7         | 14x   | 40.4          | 2.7x  |
| 80, off, narrow              | 0.9     | 72.9          | 77x   | 1.3           | 1.3x  |
| 80, off, wide                | 0.3     | 124.7         | 435x  | 0.8           | 2.8x  |

Double-width rows with autowrap off are the worst case measured: at 500 columns, narrow, 1.0 against 708.8 one at a time, 732x.

With autowrap off the ratios are high because replace mode is nearly free there, not because inserting costs more. The same
65,535 characters typed at 500 columns cost 320.6 one at a time and 27.3 in the prototype. **The prototype was only ever measured.**
Its output was never checked, and reading it found one wrong case: a run that crosses the left margin. No measured case used margins,
so the figures stand as costs, but **they are not the expected result.** The real version groups less, so it may be slower.

**Measured on 264.10,** with 264.3 on top and REP writing the whole count at once, in millions:

| Columns, row, autowrap, character | Replace | One at a time | 264.10 | Ratio |
| --------------------------------- | ------- | ------------- | ------ | ----- |
| 80, ordinary, on, narrow          | 6.3     | 80.5          | 19.1   | 3.1x  |
| 500, ordinary, on, narrow         | 5.9     | 312.6         | 19.4   | 3.3x  |
| 500, ordinary, on, wide           | 14.7    | 215.7         | 40.2   | 2.7x  |
| 80, ordinary, off, wide           | 0.3     | 124.7         | 0.4    | 1.1x  |
| 500, double-width, off, narrow    | 1.0     | 708.8         | 3.7    | 3.7x  |
| 500, double-width, off, wide      | 0.3     | 146.8         | 1.8    | 5.3x  |

**The size of the pieces REP writes decides the double-width case.** Each piece can cost about a row width of shifts there. At 500
columns, narrow, pieces of 256 cost 697.0, pieces of 1,024 cost 175.4, and one piece costs 3.7. Everywhere else the size
hardly matters.

### Task 264: copying what is left of a tall block

A tall block whose top rows were evicted leaves its lower rows on the screen, and any row can come to stand above
them. `write_block_once` still takes the missing rows' place from the block's shape. Reproduced on `d337e475`,
before Task 263.

**Common setup**, rows and columns counted from 0:

1. `Buffer::new(10, 3).with_scrollback_limit(2)`.
2. `set_cursor_pos(Some(8), Some(0))`, then `insert_multicells` with one block: scale 2, text `x`, width 1,
   `WidthSource::Explicit`, `Irm::Replace`. It covers columns 8 and 9 of rows 0 and 1.
3. `handle_lf()` five times, then `unscroll_n(2)`.
4. `set_cursor_pos(Some(0), Some(0))`, then `insert_lines(1)`.
5. `set_cursor_pos(Some(0), Some(0))`, then `insert_text` of `abcdefghijk`.

The buffer then holds 3 rows and no scrollback. Row 0 is `abcdefghij` with no block cell and wraps onto row 1. Row 1 is
`k`, with the block's lower half (`dy` 1) on columns 8 and 9. `wrapped_onto_a_blocks_lower_half` in
`freminal-buffer/src/buffer/erase_wrap_tests.rs` builds exactly this.

- **263.C11 — another block's text is copied** (`write_block_once`, `flatten.rs`).
  - **Steps:** after the setup, `set_cursor_pos(Some(8), Some(0))` and insert a second block: scale 1, text `x`, width 2.
    It covers columns 8 and 9 of row 0 only. Then copy row 1 alone:
    `extract_text(row_number_at(1), 0, row_number_at(1), 9)`.
  - **Expected:** `k`. **Actual:** `k`, seven spaces, `x`. The `x` is the second block's.
  - **Cause:** the function goes up `dy` rows and accepts any block's top-left cell there. It does not ask whether that
    cell has this block's shape. `holds_whole_block` (`row_restore.rs`) makes that comparison.
- **263.C14 — what DECALN leaves of a block vanishes in a scroll** (`erase_blocks_torn_by_lines`, `multicell/mod.rs`).
  - **Steps:** `Buffer::new(10, 5).with_scrollback_limit(10)`; the cursor at column 0, row 3 and a block of scale 2, text
    `x`, width 1; the cursor at column 0, row 4 and `handle_lf()` four times; `screen_alignment_test()`;
    `unscroll_n(1)`; the cursor at column 0, row 0 and `insert_lines(2)`; `set_scroll_region(2, 3)`;
    `scroll_region_up_n(1)`.
  - **Expected:** the block's top row moves up one row. **Actual:** it is erased.
  - **Cause:** direction Up counts the rows a block should still have below the one it was found on, and DECALN has
    overwritten them. `holds_whole_block` (`row_restore.rs`) does not notice such a remnant either, by reading, so a
    restore copies it as if whole.
- **Verification:** a unit test for each that fails before the fix.

### Task 264: the recorded wrap column after a margin scroll

263.C17. A scroll inside left and right margins moves the text of some columns. The wrap mark and `Row::wrap_column` stay
with the slot.

- **On `d337e475`:** 10x2, `CSI ?69h CSI 1;4s CSI 1;1H abcdef CSI 1;6s CSI 2;1H ABCDE中G CSI 2;1H U+0301`. The mark goes to the
  `D` in column 3, because the record still says 3.
- **Only combining marks are affected.** No erase reads the record.
- **Sizing, by reading:** about 30 to 50 lines in three places. `scroll_slice_up_columns` and `scroll_slice_down_columns`
  carry every margin scroll. `advance_row_for_wrap` must also record the wrap that causes such a scroll; it records
  none today, so moving records alone does not fix the case. Nothing in reflow changes.
- **To decide:** when a record moves, stays or is dropped, since only some of the columns move and the marks do not.
- **Dropping the record is not enough.** A missing record means "use the current margins", so after a margin scroll with no new wrap
  the mark would land on whatever stands there. "The text was scrolled away" and "nothing was recorded" are two states, and the
  code showed both as a missing record. **One missing value standing for two situations is the same fault as one bool doing so:** the
  fallback was right for one and wrong for the other, and no care in the fallback could tell them apart.
- **So "nothing to attach to" is its own state,** in which a mark is dropped. It covers rows that never had a record, whose text moved
  just the same. It must survive a reflow and a save and restore of the rows (`freminal-row-addressing`).
- **One fault in three costumes: the condition was evaluated where it was convenient to evaluate it, not where it applies.** 264.10 took one
  decision for a whole run in place of a condition on each character. The first version here let one absence stand for two situations.
  The second judged the unused column at the wrap, when it matters only as the mark arrives.
- **An early answer is still right when both of these hold.** The information needed to answer later does not exist later, and being wrong
  fails safe. "Scrolled away" is one: the cell cannot say whether the row below still continues this text, and the wrap marks that would
  do not move in a margin scroll. Being wrong costs a dropped mark, never a misplaced one. Restoring such rows when text is written
  there was tried, and put 1,615 marks on wrong letters in 300,000 sessions.
- **The test for whether a recorded value is safe to keep:** is it a fact about the past or an answer about the present? The column text
  wrapped at cannot go out of date on its own; whether a cell is blank can.
- **A generator that rarely overwrites old rows understates any fault caused by stale state,** and this subtask is about stale state. The
  lead's sessions put the marks wrongly dropped at 0.015%; the implementer's, which overwrite more, at about 0.5%. The suite, clippy and
  fuzz replay all passed on that version. Only the comparison with the old code caught it, so that check is load-bearing.
- **The same blind spot was found twice, because the fix went to one of two instruments.** The generator was corrected for the
  ordinary-screen comparison and not for the one inside margins, whose newly dropped figure then went from 1,030 to 5,445.
- **Result on the committed code,** 300,000 sessions each, deliberately harsh and not rates for real use. On ordinary screens every
  difference from the old code is a mark that was on a blank: 1,642 of 46,895 at a fixed width and 1,014 of 41,962 with resizes, none on
  text. Inside margins, marks on a wrong letter fell from 5,038 to 0 and on a blank from 26,757 to 602, while marks dropped from a letter rose
  from 26,306 to 31,751.
- **A mark on a blank can remain inside margins.** A full line waiting to wrap is scrolled away, and the next text wraps off the emptied
  row. Inside margins that row stores blanks, on an ordinary screen it stores nothing: two representations of one empty row, which is
  absence doing double duty again, one layer out.
- **A dropped mark is a limit, a misplaced one is a fault.** Wrap marks do not move in a margin scroll, so some cases may still drop a mark
  that an ordinary screen places.
- **Constraint: `Row` and `Cell` must not grow.** Growth of either is a stop condition.
- **Verification:** the case above, the combining character tests, `su_margins_straddle` and `sd_margins_straddle`.

### Task 264: words cleared after they are printed

**Closed as a limit (`R264.7`).** `FUTURE_PLANS.md` B.89 stays open.

263.C23. A program that goes back over a wrapped line, prints a word and then clears the rest of the row leaves the old wrap.

- **Steps, the same on `d337e475`:** 10x4, `abcdefghijklm CSI H one CSI K CR LF two CSI K`, then widen to 30 columns.
- **Expected:** `one` and `two`. **Actual:** `onetwo`.
- **What does not work:** judging EL 0 by what it blanked, by whose text that was, or by where the row wrapped or landed. Task 263
  built each of these and each split real lines (`DESIGN_DECISIONS.md`, "An Erase Ends a Soft Wrap"). From column 1 on, EL 0 must
  keep every wrap that `main` keeps.
- **Approach:** none chosen. `FUTURE_PLANS.md` B.89 is the same fault with no erase at all, so look for one answer to both, on
  the write and not on the erase. If there is none without splitting real lines, close this as a limit.
- **Verification:** the steps above, the fish session in `reflow_wrap_marks.rs`, and a comparison of two builds on random input.

### Task 264: fish and rows of wide characters

**Closed as fish's own choice (`R264.8`).** fish 4.9.3 (`screen.rs`, `write_char`) leaves the wrap to the terminal only when its
cursor lands exactly on the screen width. Recorded from that version at 20 columns, with a two-column prompt and 20 of U+4E2D
pasted after each command and, for `echo`, a space:

| Command  | First row ends at | fish sends at the row end |
| -------- | ----------------- | ------------------------- |
| `echo`   | Column 19 of 20   | `CR LF`                   |
| `echo a` | Column 20 of 20   | Nothing: a real wrap      |

40 narrow characters after `echo` and a space also wrap for real. The terminal cannot tell that `CR LF` from any other new
line. kitty and Ghostty were not run.

263.C24. When fish 4 reaches the end of a row in a command of wide characters, it can send `CR LF` where bash and zsh let the
terminal wrap.

- **Steps, the same on `d337e475`:** fish at 20 columns, a prompt, and a command of mixed `a` and U+4E2D over three rows or more. One
  of the lower rows starts a new line, so widening and a line selection split the command.
- **To find out first:** when exactly fish sends it, and whether kitty and Ghostty join those rows. A newline cannot be told from a real
  one, so this may be fish's to fix. If so, close it as a limit.

### Task 264: reaching EL 0 on wrapped rows

263.C22. The `multicell_ops` inputs hold very few EL 0s on a wrapped row (430 in 13,289 saved, 8 in 129 committed). Make the target
reach them more often, and count them.

### Task 264: ED 1 on a double-width last row

**Closed as matching xterm (`R264.6`).** xterm 415 compares the cursor with `max_col`, which is not halved.

263.C18. `erase_to_beginning_of_display` compares the cursor with the screen's width and not with the halved width of the
row. On 10x3: `L1`, `L2`, 32 characters, then `CSI 3;1H CSI 2K ESC # 6 abcde CSI 3;5H CSI 1J`. The first screen row stays a
continuation. Check first what xterm does on a double-width row.

---

## Task 265 — Keyboard Pane Moves

From issue #750. A pane can be split, resized, zoomed and closed, but not rearranged: getting from
one arrangement to another means closing panes and losing what runs in them. This task moves the
focused pane through the split tree from the keyboard.

The recon was read-only, against `main` at `1ffb3f1b`. Its findings about freminal come from reading
the code, not from running it. The issue text was not available to it; the case the issue asks for
was taken from the orchestrator's description.

### Task 265 recon: what four moves can reach

`R265.1` chose directional moves because they would reach any arrangement from any start. That is
false. A model of the tree was searched over every arrangement of two, three and four named panes,
with nested splits in the same direction counted as one run and ratios ignored:

| Panes | Arrangements | Moves only | Moves and "stack with neighbor" |
| ----- | ------------ | ---------- | ------------------------------- |
| 2     | 4            | 4          | 4                               |
| 3     | 36           | 36         | 36                              |
| 4     | 528          | 480        | 528                             |

All 48 that moves miss are 2x2 grids: two columns of two, or two rows of two. A move never splits a
lone pane to make a new pair. i3 and sway share the limit and cover it with a separate `split`
command. Two and three panes were searched from every start; four panes from a row and from 14
sampled starts, all with the same counts.

### Task 265 rulings

- **`R265.1`** (maintainer) — the operations move the focused pane up, down, left or right, making and
  collapsing splits as needed. Its stated reason was refuted, see above; `R265.3` closes the gap.
- **`R265.2`** (maintainer) — keyboard only. Dragging a pane with the mouse is a separate entry,
  triggered by Task 96.
- **`R265.3`** (maintainer) — a fifth action, "stack with neighbor", on `Ctrl+Shift+Alt+S`.
- **`R265.4`** (maintainer) — the hover-focus bug is fixed in this task. It also changes `FocusPane*`,
  and a default-on setting, so the changelog says so in users' terms.
- **`R265.5`** (maintainer) — the layout loader fix lands first, in its own pull request
  (`265.C1`). It loses users' panes today, and would read as scaffolding inside a feature diff.
- **`R265.6`** (orchestrator) — a move enters a split by geometry, one level deep. freminal keeps no
  pane focus history, and geometry can be predicted from the screen.
- **`R265.7`** (orchestrator) — on a swap, sizes stay with the slot, so moving back is an exact undo.
- **`R265.8`** (orchestrator) — a new split made by a move is even (0.5), as `split` makes it, and no
  other stored ratio changes.
- **`R265.9`** (orchestrator) — with a zoomed pane every one of these actions does nothing, as
  `FocusPane*` does, and is greyed out where applicability is shown.
- **`R265.10`** (orchestrator) — the divider fix (`265.C2`) stays in this task.
- **`R265.11`** (orchestrator) — Task 259 owns every pane-topology FREC event; this task adds none.
- **`R265.12`** (orchestrator) — approved: `Ctrl+Shift+Alt+H/J/K/L` for left, down, up and right, the
  ownership line, and this task before Task 96.
- **`R265.13`** (maintainer) — `265.C5` gets its own small pull request, straight after the loader fix
  and before the rest of this task: keep a copy of the session file before a save replaces it, and name
  the copy in the toast.
- **`R265.14`** (orchestrator, on `Q265.C5`) — copies carry the time in their name and the newest five
  are kept. The name explains itself to someone who finds it in the folder, and the toast names the
  exact file just written, not the folder.
- **`R265.15`** (orchestrator) — open question, to be decided when this task's subtasks are written.
  `PaneTree` keeps its root as an `Option`, so an empty tree can be represented although it is always
  a bug, and every operation that restructures the tree needs an error arm for it. Decide whether a
  tree that cannot be empty is worth changing every caller, and record the answer either way.
- **`R265.16`** (orchestrator) — a session with no windows is never saved. It can restore nothing, so
  writing it only destroys what was there.
- **`R265.17`** (orchestrator) — `R265.14` stands for unreadable files and partial restores, with two
  rules: an empty session is never copied, and neither is a file identical to the newest copy.
- **`R265.18`** (maintainer) — the closing save is skipped when every restored pane ended by itself
  without receiving any input.
- **`R265.19`** (orchestrator) — the copy also covers restored panes that ended by themselves without
  input while others live on, and restored windows that never opened. This closes `265.C6` in this
  pull request, and subtask 265.6b is dropped. The limit of five copies is stated plainly to users.
- **`R265.20`** (orchestrator) — the text a toast measures is limited per line, not cached: a cache
  misses on the first frame and whenever a program changes the text. `265.C7` records the fault.
- **`R265.21`** (orchestrator) — this task adds the five variants: `MovePaneLeft`, `MovePaneDown`,
  `MovePaneUp`, `MovePaneRight` and `StackPaneWithNeighbor`. Task 260 did not pre-allocate them. The
  matches and count tests they touch are in scope for these five only.
- **`R265.22`** (orchestrator) — 265.2 also covers `PaneBorderDrag` in `gui/mod.rs` and
  `benches/pane_resolution_bench.rs`, which builds a `SplitBorder` itself.
- **`R265.23`** (orchestrator) — a divider identifies its split by one pane from each side; the split
  is the lowest one that holds both. It names the split itself, not a place to start searching from.
- **`R265.24`** (orchestrator) — a pane that climbs to a run with no next item lands at that end of the
  run: in `H(D,V(A,B))`, B right gives `H(D,A,B)`. A key that does nothing there looks like a broken
  binding.
- **`R265.25`** (orchestrator) — a pane that lands beside an item takes half of that item's slot. With
  no next item it takes half of the slot it left. Other ratios do not change.
- **`R265.26`** (orchestrator) — hovering takes focus only on a frame with a pointer-move event. The
  event is a fact about the frame; a remembered pointer position would go stale. It needs no stored
  state, and covers splits, closes, tab switches and closing dialogs with no extra cases.
  **Overstated, corrected by `R265.31` and `R265.33`:** a movement still waiting to be drawn could undo a
  focus change made by a notification or an exiting program, so it did not cover every close, and the fix
  does need one stored value.
- **`R265.27`** (orchestrator) — answers `R265.15`: making an empty `PaneTree` impossible was
  considered and declined. It would change about 66 call sites for no benefit to users, and a move that
  fails puts the tree back.
- **`R265.28`** (orchestrator) — `265.C8` is fixed here.
- **`R265.29`** (orchestrator) — the user documentation is a short section in `docs/tabs.md`.
- **`R265.30`** (orchestrator) — every tie goes down or right. An exact center lands after its item, and
  a center exactly on the edge between two items belongs to the lower or right-hand one: `H(A,V(B,C))`,
  A right gives `V(B,A,C)` at 1/2, 1/4 and 1/4. A tolerance must not decide this. It only moves the
  boundary, so there would be a new tie at each end of it, at the centers and at the edges. Positions
  are compared exactly, in `f64`, where splits made by halving have no rounding. The accepted cost is
  drift: resizing a pane and resizing it back can leave its ratio off by an invisible amount, and a tie
  may then go the other way. Two nestings of one visible run can round differently in the same way when
  their ratios are not made by halving. If either is ever noticed, the fix is to store ratios exactly,
  not to add a tolerance.
- **`R265.31`** (orchestrator) — `265.C9` is fixed here, and corrects `R265.26`. Hovering also takes no
  focus on a frame whose active pane is not the one this window's last frame left active. That stores
  one value per window. It is the reference for a question about now, not an old answer to it.
- **`R265.32`** (orchestrator) — `265.C10` was to be deferred if `main` fails for the same reason. It
  does so in one case of two; `R265.23` caused the other. Both are fixed here.
- **`R265.33`** (orchestrator) — hovering also takes no focus on a frame whose panes are laid out
  differently from the last frame's. Any change of layout can make it ignore one real movement: a split, a
  close, a move, a resize, zooming, or a menu or tab bar appearing. The next one works.
- **`R265.34`** (orchestrator) — the divider cost below is accepted although it is over the +5% gate, up to
  +9.9%, and the fix goes to `FUTURE_PLANS.md` B.125. Two reasons: the size in instructions, and that the
  fix is not separate from `B.123`, which is about what a drag knows of its divider. Size alone would be a
  weak reason, since work done on every frame that only a rare event needs adds up.
- **The conditions on hovering, considered together.** They are two questions, not three conditions.
  _Is there a movement this frame?_ stands alone: without one there is no position to judge. _Was it
  made over the panes as they are now?_ covers the active pane and the layout, which matter for the same
  reason: a movement can wait while something changes, and its position then means something else. That
  question has one name and one comparison, `PanesUnderPointer` in `hover_focus.rs`; a further way for a
  position to change its meaning belongs there. An open overlay and a dragged tab stay separate, because
  they decide who owns the pointer.

### Task 265 semantics

`H(A,B)` is A left of B; `V(A,B)` is A above B. A **run** is a maximal chain of splits in one
direction, so `H(H(A,B),C)` is one run of three. Every rule is stated on runs: the way a run happens
to be nested is invisible on screen and must not change what a key does.

| Case                                        | Result                                                                           |
| ------------------------------------------- | -------------------------------------------------------------------------------- |
| The neighbor in the run is a pane           | The two panes swap; the slots keep their sizes                                   |
| The neighbor is a split                     | Enter it, one level deep, at the item level with the moving pane's center        |
| Which side of that item                     | Before it if the center is in its first half, after it otherwise                 |
| The parent split is in the other direction  | Climb to the nearest split on the move's axis; enter the next item or land by it |
| That split has no next item                 | Land at that end of it: `H(D,V(A,B))`, B right gives `H(D,A,B)`                  |
| The end of its own run, inside another      | Climb as above, once: it lands in the run it reaches                             |
| The outer edge, already an item of that run | Nothing                                                                          |
| The outer edge, no split on that axis       | A new root split: `V(A,B)`, B left gives `H(B,A)`                                |
| A split left with one child                 | The child takes its slot; that ratio is dropped and the others stay              |
| Focus                                       | Stays on the moved pane                                                          |
| A zoomed pane, or a tab with one pane       | Nothing                                                                          |

From A above `H(B,C)`, moving C right gives `H(V(A,B),C)` in one press.

**Stack with neighbor** takes the focused pane out of its run and splits the next item of that run in
the other direction with it, the previous item if there is no next. The two keep their order. In
`H(A,B,C,D)`, stacking C gives `H(A,B,V(C,D))`, and stacking A then gives `H(V(A,B),V(C,D))`. In a
split of two panes it turns the split the other way.

i3 and sway climb, wrap the root and flatten the same way. They differ on entering a split: both go
to its most recently focused child, down to a single window, and they disagree with each other about
which side of it a move right or down lands on.

Two effects on sizes were accepted with `R265.30`:

- When a pane leaves a run of three or more, its space goes to its sibling in the tree, as it does when
  a pane is closed. The arrangement never depends on how the run is nested, but which pane grows can.
- Stacking onto a split takes half of it (`R265.25`): `H(A,V(B,C))`, stacking A gives `V(A,B,C)` with A
  at half the height, not a third. One sizing rule applies everywhere.

### Task 265 per-frame cost

**Hovering, as a count.** No benchmark covers it. With _n_ visible panes in the active tab, a frame makes at
most 5*n* + 2 number comparisons (`panes_under_pointer`): 2 for the active tab and pane, _n_ for the pane
ids and 4*n* for the rectangles. That is 7 for one pane and 22 for four. It is O(_n_) over a flat list, not
O(1), and allocates nothing. It runs even when the pointer is still. The frame also scans its input events
as far as the first pointer movement, and stores two ids at its end.

**Dividers, measured.** Instructions for one `split_borders` call, Callgrind on `pane_resolution_bench`,
`main` at `280ae43a` against `a0d66c7d`. A frame with several panes, none zoomed, makes up to two calls.

| Panes | Active pane | `main` | Branch | Change        | freminal's own code |
| ----- | ----------- | ------ | ------ | ------------- | ------------------- |
| 1     | The only    | 25     | 25     | 0             | 0                   |
| 2     | First       | 465    | 478    | +13 (+2.8%)   | +13                 |
| 2     | Last        | 484    | 497    | +13 (+2.7%)   | +13                 |
| 4     | First       | 845    | 893    | +48 (+5.7%)   | +48                 |
| 4     | Last        | 915    | 963    | +48 (+5.2%)   | +48                 |
| 8     | First       | 2,224  | 2,393  | +169 (+7.6%)  | +127                |
| 8     | Last        | 2,529  | 2,478  | -51 (-2.0%)   | +127                |
| 16    | First       | 4,594  | 5,051  | +457 (+9.9%)  | +294                |
| 16    | Last        | 5,045  | 5,516  | +471 (+9.3%)  | +294                |

- _Cause:_ a pane is looked up on both sides of every divider (265.2) instead of on one.
- _The fall at 8:_ the memory allocator. The C library's part went from 590 instructions to 412 there, and
  up in the other rows for 8 and 16 panes. It depends on the state of the heap, not on this change, so the
  last column leaves it out.
- _Timings:_ three alternating passes on a heavily loaded machine contradicted each other and are not used.

### Task 265 interactions

- **Damage.** A move changes the pane order or geometry, which `pane_layout_changed` already reports,
  so the frame is a `Full` present with no new trigger. The change is BOUNDABLE-WITH-WORK (the smallest
  split that contains everything that moved), not GLOBAL: none of the eight global categories, and not a
  new one. The comment on `ChromeLayoutSample` already says so for a moved divider. For one key press
  `Full` is kept. The test in 265.6 that finds `Full` records what the code does today; it does not
  confirm that a full repaint is needed. `FUTURE_PLANS.md` B.122 says why a bound is not worth building.
- **State keyed on panes.** Broadcast targets, the active pane and the zoomed pane are held by
  `PaneId` and survive a move. Tree order still decides broadcast send order and which pane is focused
  after a close.
- **Task 96.** This task stays out of `pane_grid.rs` and `hidden_sizing.rs`. Both tasks edit
  `panes/mod.rs` and `app_impl.rs`, so they run one after the other.

### Task 265 subtasks

Serial, in order. Every subtask is IMPLEMENTATION, ends with the suite green, and runs the three
commands under "Verification" above. `cargo xtask ci`, `cargo xtask changelog check` and
`cargo xtask check-windows` run once, before the pull request. 265.1 is committed with 265.3: alone,
its types have no caller and fail the dead-code lint.

`265.C1` and `265.C5` to `265.C7` are merged. `265.C2` and `265.C3` were still in the code at
`f8b0f42b`.

- **265.1 — Types. Done**, in one commit with 265.3. _Files:_ new `freminal/src/gui/panes/move_pane.rs`.
  The direction of a move, a position in a split (first or second) and the outcome (moved, at the edge,
  only pane), as enums. _Tests:_ each direction's axis and side.
- **265.2 — Divider identity (`265.C2`). Done.** The drag wiring itself is checked only by the compiler:
  no test harness can run the real frame. _Files:_ `panes/mod.rs`, the drag handler in `app_impl.rs`,
  `PaneBorderDrag` in `gui/mod.rs`, `benches/pane_resolution_bench.rs`.
  A divider identifies its own split. _Tests:_ dragging the outer divider of `H(H(A,B),C)` changes the
  outer ratio only.
- **265.3 — The tree operations. Done.** _Files:_ `panes/move_pane.rs`, `panes/mod.rs`. The moves and the
  stack, as pure changes to the tree. _Tests:_ one for each row of the table; over every tree of four
  panes, no pane is lost or duplicated; a swap and the move back restore every ratio; a 2x2 grid is
  reached from a row.
- **265.4 — Actions and bindings. Done.** _Files:_ `keybindings.rs`, `actions.rs`,
  `action_applicability.rs`, `config_example.toml`. Five `KeyAction` variants with their defaults and
  dispatch, and `265.C8`. Default bindings go from 52 to 57 and `KeyAction::ALL` from 72 to 77; Task 83
  adds one more binding, and whichever merges second updates the count. _Tests:_ parsing, defaults, dispatch, and
  no effect when zoomed or with one pane.
- **265.5 — Hover focus (`265.C3`). Done.** _Files:_ `app_impl.rs`, `panes/mod.rs`. After a keyboard focus
  change or move, hovering takes focus again only once the pointer moves. _Tests:_ a still pointer
  does not take focus; a moved one does; a click always does.
- **265.6 — Drawing and sizes. Done.** _Files:_ tests in the existing modules. _Tests:_ a move gives a `Full`
  present, and each pane whose grid changed is sent its new size.
- **265.7 — User documentation and branch review. Done.** _Files:_ `docs/`, `changelog.d/`. The changelog
  covers the actions, the divider and the hover change.

### Task 265 hands-on steps

- **Divider drag (265.2).** No test drives a real mouse drag. Split left and right, then split the left
  pane left and right again, and drag the right-hand divider. That divider moves, and the one between
  the two left panes keeps its share of their space. Then run `sleep 5; exit` in the leftmost pane and
  drag the right-hand divider while it exits: the divider goes on following the pointer.
  Do it once more with focus-follows-mouse off, `sleep 5; exit` in the right-hand pane, and the button held
  down past the exit: the divider goes away, and neither moving nor releasing changes the focus.
- **Hover focus (265.5).** The tests repeat the pane loop's step instead of running it. With
  focus-follows-mouse on, rest the pointer over a pane, split that pane from the keyboard and type. The
  text goes to the new pane, and the pointer takes focus back only when it moves.
- **A notification against an old movement (`265.C9`).** Needs Linux or BSD with a notification daemon that
  supports actions. Turn on focus-follows-mouse, a steady cursor and notifications, and set
  `routing_osc99 = "system"`, because the animation of freminal's own toast draws frames that use up the
  movement. Run `sleep 5; printf '\033]99;;Done\033\\'` in one of two panes and focus the other. Once the
  notification has appeared, move the pointer slightly inside the focused pane, and within a few seconds
  activate the notification from the keyboard. The pane that sent it gets the focus and keeps it.
- **A pane closing beside the pointer (`265.C9`).** With focus-follows-mouse and a steady cursor, split pane
  A left and right, then split the new pane B the same way to make C. Run `sleep 5; exit` in A, focus B, and
  move the pointer slightly in the middle of B just before A exits. B and C are now half the tab each and
  the pointer is over C, but B keeps the focus until the pointer moves again.
- **Pane moves (265.3, 265.4).** In a row of four panes A, B, C and D, focus C and press
  `Ctrl+Shift+Alt+S`, then focus A and press it again. The result is a 2x2 grid, every program is still
  running, and A still has focus.

### Task 265 cleanup entries

All are older than this task. The first three were found by its recon, by reading; the others while
fixing the first, also by reading.

- **`265.C1` — The layout loader loses and misplaces panes** (`layout_ops.rs`). _Impact:_ if the
  first side of a tab's root split is itself split, only that side's first pane is loaded:
  `H(V(A,B),C)` loads as `H(A,C)`. Deeper, a second side is attached to one pane of the first side
  instead of to all of it. Session restore uses the same code. _Fix:_ build each second side as its
  own tree and join it to the whole first side (`PaneTree::join_second`). Panes still start in tree
  order, a split's first side before its second. A pane that cannot start no longer stops panes
  further out. _Tests:_ `H(V(A,B),C)` keeps B; left-nested and 2x2 trees load and save back
  unchanged, ratios and active pane included; start order; `--hold` holds the first pane when the
  first side is split. Six of the new tests fail on the old loader, each for a dropped or misplaced
  pane; the start-order test on a layout the old loader built correctly passes on both. **Done**, in
  its own pull request (`R265.5`), branch `task-265/layout-loader`.
- **`265.C2` — Dragging a divider can resize the wrong split** (`panes/mod.rs`, `SplitBorder`).
  _Impact:_ a divider is identified by the first pane of its first side, and the resize picks the
  nearest split in that direction above that pane, so the outer divider of `H(H(A,B),C)` moves the
  inner one. **Fixed** in 265.2.
- **`265.C3` — Hover focus undoes keyboard focus** (`app_impl.rs`, `should_focus_inactive_pane`).
  _Impact:_ with `focus_follows_mouse`, on by default, the pane under the pointer takes focus on every
  drawn frame, even if the pointer has not moved. After a keyboard focus change or move, the next key
  goes to the wrong pane. It also took focus back from a pane just made by a split. That was reproduced in
  a test with the real decision code and a copy of the pane loop's step, not in a running window.
  **Fixed** in 265.5.
- **`265.C4` — A pane that cannot start takes its layout neighbors with it** (`layout_ops.rs`).
  _Impact:_ if the first pane of a split's second side fails to spawn, that whole side is left out; if
  a tab's first pane fails, the tab is. `265.C1` narrows this, since panes further out now load, but
  does not end it. _Fix and tests:_ in the entry. _Home:_ `FUTURE_PLANS.md` B.91, not this task: it is
  about loading, not moving, and needs a decision on `--hold`.
- **`265.C5` — An incomplete session restore is saved over the complete session** (`session.rs`,
  `maybe_auto_save_session`). _Impact:_ permanent loss of the saved arrangement. The session is
  restored from `last_session.toml` and saved back to the same file, about a minute later or on
  closing, with no backup. Restore is on by default, and saving has no setting: only a launch with a
  command skips it. Nothing records that a restore was incomplete, so a side or tab left out by a
  failed spawn (`265.C4`) is gone from the file. A file that cannot be read is replaced the same
  way, by the default shell opened instead. A layout the user saved under another name is never
  written by auto-save. The loader bug (`265.C1`) causes the same loss with no failure at all, on
  every restore of an affected tab, and its fix ends that. What is left needs an unreadable file or
  a failed spawn. A saved session's panes all run the default shell and fall back from an unusable
  directory, so a spawn fails when a system resource runs out, or when the shell set in the
  configuration or with `--shell` no longer exists. The second fails every pane at once. _Fix:_ see
  the design below. _Home:_ its own pull request straight after `265.C1` (`R265.13`), with `R265.16`
  to `R265.20`, branch `task-265/session-backup`.
- **`265.C6` — Part of a restored session can still be dropped without a copy** (`session.rs`,
  `restored_session.rs`). _Impact:_ rare. Two cases, both found by reading. A restored shell that
  exits by itself while others keep running leaves its pane out of the next save. A restored window
  the system refuses to open is logged and never built, so its panes are left out too. _Proposed
  fix:_ mark a copy as needed in both cases, as for a pane that cannot start. _Tests:_ one per case.
  _Fixed_ with `265.C5` (`R265.19`).
- **`265.C7` — A program could set the cost of every frame with a long notification**
  (`toast/layout.rs`, `fit_text`). Found while costing wrapped error messages; it predates this
  branch. A toast's whole text was measured again on every frame, about twice over, to show one line
  of it. _Impact:_ untrusted output, including a remote host's, set unbounded work on the GUI
  thread. What a program could reach, and _Measured_ costs, are below. _Fix:_ at most 128 chars are
  measured for each line a text may take, for titles, details and button labels. _Tests:_ a counter
  of chars measured has a fixed maximum at 1 MB and does not change at 2 MB; both sides of the
  limit; the narrowest letters overflow a line before it. _Fixed_ here (`R265.20`). Caching the
  measurement is `FUTURE_PLANS.md` B.92.

  **Only with notifications turned on.** `[notifications] enabled` is off by default, and every
  route below shows nothing without it. Messages freminal shows regardless carry fixed text or a
  byte count, never text a program chose.

  | Sent by a program               | Most text                      | Shown for               |
  | ------------------------------- | ------------------------------ | ----------------------- |
  | OSC 9 or 777 notification       | About 1 MB (`MAX_OSC_BYTES`)   | 6 s, longer if hovered  |
  | Critical OSC 99 notification    | 1,024 chars per title and body | Until dismissed         |
  | Failed command, faked (OSC 133) | The visible cells, 256 B each  | 15 s, longer if hovered |

  The largest text and the message that stays until dismissed are different routes. A faked command
  is in between: combining marks can fill every cell, which by estimate reaches about a million
  chars on a large screen, for 15 s. Any of them could be kept up by sending more, and up to five
  messages show at once.

  Chars measured per frame for one error toast, which do not depend on the machine's load. The times
  are approximate: release build, shared machine. "Before" is `89c98b3d`. The toast measured is an
  error. Before the fix every kind was fitted by the same code, so the 64 KB and 1 MB rows also
  stand for the OSC 9 and 777 toasts that could reach them.

  | Detail       | Chars before | Chars now | Time before | Time now |
  | ------------ | ------------ | --------- | ----------- | -------- |
  | 40 chars     | 50           | 50        | 2 µs        | 2 µs     |
  | 200 chars    | 554          | 1,602     | 11 µs       | 31 µs    |
  | 1,024 chars  | 2,237        | 2,211     | 27 µs       | 44 µs    |
  | 65,536 chars | 131,265      | 2,211     | 1.6 ms      | 44 µs    |
  | 1 MB         | 2,097,345    | 2,211     | 32 ms       | 44 µs    |

  A message that fits one line costs the same. A medium-length error costs more than before, about
  three times the chars at 200, because it is drawn on several lines instead of being cut. The cost
  no longer grows past about 2,200 chars for such text, and a test holds it under a fixed maximum.

- **`265.C8` — Pane focus claims to apply while a pane is zoomed** (`action_applicability.rs`). Found
  while reconciling this plan. _Impact:_ `FocusPane*` does nothing with a zoomed pane, but the query
  that menus and the command palette ask says it applies. _Fix:_ it does nothing when zoomed. _Tests:_
  each focus action, zoomed and not. **Fixed** in 265.4 (`R265.28`).
- **`265.C9` — A pointer movement made before a focus change can still undo it** (`app_impl.rs`,
  `hover_focus_this_frame`). Found by the branch review, by reading; on `main` the same happens with no
  movement at all. Movement inside the active pane that needs no redraw waits for the next frame. If
  focus moved in the meantime, that movement took it back. Two ways in: an activated notification
  (`drain_osc99_focus_requests`, which also runs with no frame drawn and while another window draws), and
  the active pane's program exiting. The second review found a third, by running the decision code: the
  active pane stays, but another pane closes, moves or is resized, and a different one is then under the
  pointer. Pane moves are a new way to cause it. _Impact:_ rare and short, longer with a cursor that does
  not blink. _Fix:_ `R265.31` and `R265.33`. The layout compared with is the one the last frame drew,
  already kept for chrome damage. The active pane is recorded after the last step of a frame that can
  move focus. `previous_active_pane_key` does not serve: it also differs on the frame after hovering
  moved focus, so a fast sweep over three panes could stop on the second. _Tests:_ focus moved between
  frames, a pane closing, a tab switch, the sweep, a change the frame made itself, a click, and for the
  layout another pane closing, a move, an equal swap and a window resize. They repeat the pane loop's
  step and the place of the recording. **Fixed** (`R265.31`, `R265.33`).
- **`265.C10` — A divider drag stops when a pane that names it exits** (`panes/mod.rs`, `SplitId`).
  Found by the branch review. If the program in either pane that names the dragged divider exits, the
  divider stopped following the pointer until the button was released. No other divider moved. `main`'s
  own resize code, run on both cases:

  | Dragging the outer divider        | `main`    | `R265.23` as first built |
  | --------------------------------- | --------- | ------------------------ |
  | `H(H(A,B),C)`, A's program exits  | Stops     | Stops                    |
  | `H(A,V(C,D))`, C's program exits  | Continues | Stops                    |

  So the second case came from this branch. _Fix:_ a drag remembers every pane on each side and names
  the split by a survivor of each (`panes/split_drag.rs`). It resizes until a whole side is gone; the
  split going away does not clear the drag state, so that the held button does nothing in a terminal.
  _Tests:_ both cases, both sides at once, several closes in a row, a whole side closing. The
  wiring in `app_impl.rs` is only compiled. **Fixed** (`R265.32`). What is left is `FUTURE_PLANS.md`
  B.123: drag sensors are numbered by position.

### `265.C5` design: the ways a session file is destroyed

Traced by reading, before any code. Where a test pins a claim, the test list says so.

| What happens                                    | What was saved                         | Fix                      |
| ----------------------------------------------- | -------------------------------------- | ------------------------ |
| Every pane fails to start                       | No windows, about a minute after start | Not saved (`R265.16`)    |
| Every shell starts, then exits by itself        | One pane, as the last window closes    | Not saved (`R265.18`)    |
| File unreadable, or some panes don't start      | A default shell, or what did start     | Copied first (`R265.17`) |
| Some shells exit unused, or a window won't open | What is left                           | Copied first (`R265.19`) |
| A layout is saved as "last session"             | That layout, then the next auto-save   | Name refused             |

**No windows (`R265.16`).** A shell set in the configuration or with `--shell` that no longer exists
fails every pane. The auto-save timer still runs the failed window's `update`, which saves before it
draws the error panel. No normal situation was found that saves a session without windows: the closing
save runs only while one window is left, and Quit All passes its own window in.

**Copies (`R265.14`, `R265.17`, `R265.19`).**

- _When._ The file loaded is `last_session.toml` itself, at launch or from the Layouts menu, and it
  could not be read or resolved, or fewer panes were built than it lists. Opening another layout
  replaces the session on purpose and makes no copy. A relative path or a link to the file is still
  the file.
- _When, later on._ A restored pane ended by itself without input, or a restored window is still
  waiting to open. The save itself checks for these: when every pane goes, nothing is saved and
  nothing needs copying. The file still lists the pane at that point, because no save has dropped it
  yet. A pane counts only until a copy holds it: panes that go one by one would otherwise each add a
  copy with fewer panes, and push the complete one out. A save first polls the panes of every
  window, because one that has just ended in a hidden window would be saved without its folder. The
  window that Quit All is chosen from was polled earlier in the same frame.
- _Order._ The problem only marks a copy as needed. The next frame with a live window makes it, and
  every save makes it first if it is still needed. With no live window nothing is saved, so nothing
  is copied. If the copy fails, no save replaces the file until a copy succeeds.
- _Name._ `last_session-backup-2026-12-27_14-03-22-UTC.toml.bak`, beside the original. UTC keeps the
  names in order through clock changes. It does not end in `.toml`, so the Layouts menu does not list
  it. The newest five are kept, never deleting the one just written, and only files with exactly this
  name pattern are counted or deleted.
- _Toast._ An error toast with the copy's name and folder, name first, or those of the identical
  newest copy. Error details now wrap to at most six lines, because the name alone is wider than one.
  Other toasts keep one line.

**The skipped closing save (`R265.18`).** The save made as the last window closes is skipped when all
of these hold for this run:

1. At least one pane was restored from `last_session.toml`.
2. Every restored pane, and every pane still open as the window closes, **ended by itself**: its
   program exited or closed its terminal. A pane, tab or window the user closed did not.
3. No pane that ended, restored or opened later, **received input**: bytes from a key, a paste, a
   recalled or startup command, or the mouse, written to its program, or a paste event. Program
   output, window focus, resizing and freminal's own replies to the program are not input.

- _Which traced case it catches._ Only the shell that starts and exits at once. A pane that never
  started is not a restored pane, so the all-fail case is `R265.16`'s.
- _Scope._ The whole run, decided once, as the last window closes. A window that dies while another is
  open saves nothing. If the healthy window was used, or the user closes it, condition 2 or 3 fails and
  it is saved. So the skip never costs a healthy window.
- _Mixed case._ When the healthy window is saved, the dead one is left out, and a copy made first
  keeps it (`R265.19`).
- _If it fires wrongly._ The file keeps its last contents: the previous session or, after the first
  minute, the last timed save. Only changes made since then without typing into any pane are lost,
  such as a split or a renamed tab. If it does not fire, the session is lost.
- _Layouts whose commands all exit._ Not affected. A layout opened by name or path has no restored
  panes. A startup command is input, so a session file edited by hand to hold one is saved too. The
  timed save is never skipped.
- _How input is known._ The PTY thread writes every such byte and also reports the end of the program,
  so the report carries whether there was any input.

**Tests.** Each condition above on its own; a used pane that then exits is saved; a healthy window
beside a dead one is saved; a copy per cause, made before the save that replaces the file; no copy for
a complete restore, an empty file or another layout; the two copy rules; a failed copy blocks the save;
a sixth copy removes only the oldest; the toast as drawn holds the whole file name; a session without
windows is never written; panes that ended unused, held or closed, and a window that never opened are
kept in a copy, made by the save and only once; the session's name is refused for a layout.

---

## Task 266 — Keys Reach the Shell Past a Surface

**New, found by Task 83 while building the command palette (`R83.16`).** Split out rather than
absorbed: it is a class of fault that is also on `main`, and it changes key handling for every
terminal, which is too broad a blast radius to ride inside a palette commit.

**The fault.** Once a list closes, each repeat of a held key is sent to the shell. Measured with four
repeat frames: the palette sent 4 Enters, the preset list 4, and command history sent the chosen
command followed by 4 Enters. A quick tap is unaffected.

**Command history is the serious case.** That surface promises to insert a command _without_ running
it, and a held Enter runs it — a command the user chose not to run, running. It predates the palette.

**A held Escape leaks the same way.** Reproduced on `11dad194` after all eight surfaces tried: palette,
preset list, layout list, Save Layout, tab rename, tab group editor, search bar and command history.
Held Enter leaks after the ones Enter closes: palette, preset list, rename, group editor and history.

**Held keypad and media keys leak too, by another queue.** They never reach egui; they wait in
`PerWindowState::pending_raw_keys` and are sent after the pane is drawn, so a fix of the egui path alone
leaves a held keypad Enter leaking. Reproduced.

**The fix: remember keys pressed while the terminal is held back, and drop their repeats until
release.** The broader alternative — ignore any repeat whose press the terminal never saw — is
**rejected**: it would also drop keys already held when the window gains focus, which is a real
regression for anyone holding a key as they switch windows.

**Files:** `terminal/key_input.rs`, `terminal/widget.rs`, and the key-handling part of
`terminal/input.rs`.

**Not to be confused with `R83.7`**, which stopped a held key _choosing_ from a list. This is the
leak _past_ the list, into the shell, after it closes. `R83.15` separately fixed text and Enter
arriving in the first frame after the palette opens.

### Item 2 — keypad and media keys as search or the right-click menu closes (`R83.18`)

**Measured by Task 83 under `R83.17`, and reproduced by test:** a keypad Enter in the closing frame
reached the shell. Reproduced again here for the search bar, and for the right-click menu **when a click
closes it**; Escape does not close that menu.

**The mechanism.** These keys are delivered after the pane is drawn, by `deliver_pending_raw_keys`. By
then the search bar or right-click menu has closed, and `raw_key_suppression` reads its state **as it
is now, not as the frame began** — so nothing holds the key back. It needs the key and the close in one
frame, so it is rare.

**Command history does not leak here, and the reason matters:** it is drawn _after_ these keys are
sent, so by the time they are delivered it has not yet closed.

**This is not the held-key fault.** It is a per-pane surface, outside `window_overlay.rs`, which is why
`R83.15`'s window-overlay rule does not cover it.

**The same measurement pass cleared the rest:** command history, the menus, the tab-bar popup, the tab
drag and the pane-border drag showed no leak, and **none of the three per-pane groups has the
first-frame leak** that `R83.15` fixed for window overlays.

### Item 3 — shortcut, text and Enter arriving in one frame (`R83.19`)

**If the shortcut, the text and Enter all arrive in a single frame, the surface opens but the shell
receives the text and Enter.** Reproduced by test for all eight surfaces: each one opened, and the shell
received `dim` and Enter. It takes a slow frame or scripted input, and the shell can run what was typed.

**Switching tab does it too, and worse.** Next Tab and then `dim⏎` in one frame runs `dim` in the **old**
tab's shell, which the user has already navigated away from. Reproduced. New Tab is read, not run.

**This does not break the one-owner rule, and that is why it is here rather than in Task 83.** The
surface only opens at the end of the frame, so when those keys are read **the terminal genuinely does
own the keyboard**. `R83.15`'s fault was the opposite case: the surface was already open at the start of
the frame and the terminal still received the keys.

**The fix, ruled (`R266.1`, `R266.2`): pass text, never Enter.** See the rulings below. Dropping the
frame's typing would lose what the user meant; passing _Enter_ on would recreate this task's own
headline fault, since in command history Enter lands on confirm and a dialog's Enter commits whatever
default is in the field.

### Item 4 — a key release with no press before it (`R83.23`)

**A program that asks for key releases (the kitty keyboard protocol) can see the release of the Escape
that closed a list, with no press before it.** Enter does the same for a program asking for all keys.

**On `main` for a list that had been open a while. New in Task 83 only for the first-frame case** —
where `main` leaked the press too. **So Task 83 makes that fault cleaner rather than wider**: `main`
sent a press and a release, Task 83's branch sends a release alone. Stated because "new here" reads as
a regression without it.

**It belongs with item 1 because one fix covers both:** remember the keys pressed while the terminal is
held back, then drop their repeats **and their releases**. Note that the pane search bar and command
history **have this fault on `main`; they do not have the fix.**

### Item 5 — the tab group editor loses the first letter (`R83.24`)

**Close the tab group editor with a key, type `abc`, and the shell receives `bc`.** Also on `main`.

**Ordering constraint, not a note: this must not be fixed before item 4.** The extra held frame that
causes this is what currently hides item 4 in that editor, **so fixing this one alone would expose item
4 there.** Whoever takes this task will otherwise reach for this item first, precisely because it is
the smallest.

**Task 83's `R83.20` names this editor as the exception** to "only the closing frame is held".

### Scope note

**These items share the terminal's key-handling files but are distinct faults, not several faces of one
bug**: repeats of a held key after a surface closes (item 1), keys delivered after the
pane is drawn (item 2), keys read before the surface exists (item 3), a release delivered without its
press (item 4), and one surface still holding an extra frame (item 5). A fix for one does not imply a
fix for another — **except items 1 and 4, which share one fix, and item 5, which must follow item 4.**

### Rulings (2026-12-30)

- **`R266.1` — item 3 passes text, never Enter.** Text after the shortcut, up to the first key that is not
  text, goes to the surface that opened. That key and everything after it in the frame are dropped: `dim⏎`
  leaves `dim` in the filter, waiting for a deliberate Enter. If nothing opened, the text goes to whatever
  has the keyboard next, still without Enter.
- **`R266.2` — the same rule for shortcuts that change tab or pane.** New Tab is reproduced before it is
  fixed, or the task says that it could not be.
- **`R266.3` — see Task 267.** It replaces that task's rule.
- **`R266.4` — the missing release is `FUTURE_PLANS.md` `B.132`.** A program that saw a press never gets the
  release when the key goes up under a surface. Not fixed here: it means sending input while the terminal
  is held back, which every item here is stopping.
- **`R266.5` — file scope.** The test harness, `group_editor.rs`, `menu.rs` and `window_overlay.rs` are
  added. `app_impl.rs` and `window.rs` are added on condition that the exact regions are reported before
  either is edited, because Tasks 96 and 259 need `app_impl.rs` too. Whoever merges second re-runs the
  whole check set.
- **`R266.6` — Task 267's overwrite gate is met.** See there.
- **`R266.7` — one added argument to the `deliver_pending_raw_keys` call in `app_impl.rs`,** and nothing more
  there without asking first. It carries the window's record of withheld keys, for 266.2b.
  _As built:_ an eighth argument trips clippy's limit, so the first argument is replaced instead of one added:
  the queue and the window's record travel together. One line of the call, in the granted lines.
- **`R266.9` — that replacement is within `R266.7`.**
- **`R266.8` — `resolve_key_pass` in `window.rs` and its doc comment,** for 266.5. The comment is corrected in
  the same change if the change makes it wrong.
- **`R266.10` — Settings, New Window and Quit follow `R266.1`.** Settings and New Window open a separate window,
  so the text cannot follow the keyboard there: it goes to the old terminal, where the user was looking when
  they typed it. Enter is dropped, because nothing is ever committed on the user's behalf. Quit is the sharpest
  case: its dialog must not take an Enter aimed at a shell.
- **`R266.11` — a paste in the shortcut's frame is dropped,** with everything after it, as a key that is not text.
  _Known cost:_ a user who presses a shortcut and `Ctrl+V` in one frame pastes nothing and must paste again. It
  is rare, visible and recoverable, since the clipboard still holds the text. A command run by a pasted newline
  is not.
  _Two more costs, accepted by the maintainer:_ a shortcut tapped twice in one slow
  frame runs once, because the second tap is a key that is not text. And a key first pressed in the single frame after a
  menu closes does nothing until it is let go; before, its press was lost but its repeats arrived. Letting the repeats
  through would send a program repeats and a release for a press it never saw, which is item 4, and that is a worse fault
  than a lost keystroke.
- **`R266.12` — a surface that cannot take typing in its first frame is reported, not worked around.** Holding
  the text for another frame is a different design and the maintainer's call.
- **`R266.13` — tab rename and the tab group editor ask for focus before their field is drawn.** They were the two
  that lost their first frame of typing, with or without a shortcut, so it gets its own changelog entry. Rename
  asks early in its first frame only: something else taking the focus still cancels it.
- **`R266.14` — on macOS, text composed with Option is kept after a shortcut.** With the default
  `macos_option_as_alt = "none"`, Option+B types `∫`. The terminal would send that as plain text, so it is kept and
  no Alt chord ends anything. Ending the text there would lose `∫c` from `a∫c` typed right after a shortcut. With the
  option set to `both`, Option+B is Alt+B and ends the text, as Alt+B does on every other platform.
  _What CI found:_ on PR #770 `a_letter_typed_with_alt_ends_what_is_kept` failed in the macOS jobs only
  (`Test macos-latest` 163606197511, `Nix package macos-latest` 163606197368), with `"abc"` against `"a"`. **The behaviour
  was always correct.** The test had assumed the other platforms' rule. The rule itself was already covered for both
  settings by `a_key_is_text_when_the_terminal_would_send_its_text`, which passes everywhere.
  _Evidence, reproduced on Linux:_ the platform rule is a plain value (`HostPlatform::CURRENT`), so it was forced to
  macOS in a separate copy. The same single test failed with the same `"abc"` against `"a"`, and the other 6,806 `freminal`
  tests passed. The new test covers both settings and is skipped nowhere. Its prototype passed as built and with macOS
  forced, and failed for each rule broken in turn: composed text no longer kept on macOS (`a` for `a∫c`), and Alt no longer
  ending the text elsewhere (`abc` for `a`).
  _What this does not prove:_ the test builds its key events by hand. That a Mac sends `∫`, or `b` with Option as Alt,
  comes from our own documentation of winit, not from a Mac: hands-on step 8. No local check runs this code on macOS.
  `cargo xtask check-macos` leaves out the `freminal` crate and only runs clippy. Only the macOS CI jobs run it.

### Task 266 Subtasks

Every new test is proved by breaking the code it covers, one break at a time, **in a separate copy of the
tree**, so that an interruption cannot leave a break in the worktree. One did, in 266.2. The copy is
refreshed from the worktree with new file times (`rsync -a --checksum --no-times`): with the old times cargo
takes a restored file for unchanged and runs the last broken build again. The full diff is
still read before each commit. What reaches the shell is
asserted as the exact bytes, with a terminal drawn.

- **266.1 — The frame harness as its own test module.** _Scope:_ `gui/command_palette.rs` (tests only), a new
  `cfg(test)` module `gui/live_window.rs`, its `mod` line in `gui/mod.rs`. Move `Live` and its helpers; add
  key records, keypad and media keys, and saving a confirmed layout name into a library of the test's own.
  No existing assertion changes. _Verify:_ the same tests pass, by name and count.
  **Done.** 55 palette tests before and after, by the same names; 6 new ones for what the harness gained.
- **266.2 — Items 1 and 4, egui keys.** _Scope:_ `terminal/held_keys.rs` (new), `key_input.rs`, `input.rs`,
  `widget.rs`. One window-wide record of the keys that went down while the terminal was held back. Their
  repeats and their release are dropped, before the binding map is asked. A fresh press or the window
  losing focus clears an entry. A key the program saw pressed keeps repeating. A bound key's release stays
  dropped when a surface was open in between.
  **Done.** `HeldKeys` replaces the bound-key list. Tested for held Enter and Escape on all eight surfaces, to
  the exact bytes, with a legacy program and with one reporting event types. 11 breaks, each caught.
- **266.2b — Items 1 and 4, keypad and media keys.** _Scope:_ as 266.2, and the one call of
  `deliver_pending_raw_keys` in `app_impl.rs`, which has to pass the same record. Same rule, other queue.
  **Done.** Before it, a held keypad Enter leaked in all 32 cases tried: eight surfaces, down before or in the
  closing frame, two kinds of program. History sent `ls` and then four Enters. 9 breaks, each caught.
- **266.3 — Item 2.** _Scope:_ `widget.rs`. Keypad and media keys are held back when a surface of the pane was
  open as the pane was drawn, or is open now.
  **Done,** without `app_impl.rs`: the pane's render cache remembers it. 7 breaks, each caught. A keypad key in
  the frame whose shortcut opens search or history is item 3's, and 266.5 has to cover it (read, not run).
- **266.4 — Item 5, only after 266.2 and 266.2b.** _Scope:_ `group_editor.rs`, and `window_overlay.rs` if the
  hold needs it. `abc` after the editor closes is `abc`.
  **Done** in `window_overlay.rs`: the closing frame alone is held, and the redraw report is untouched. With the
  extra frame gone and `HeldKeys` disabled, the group editor leaks releases and repeats; with it, none.
- **266.5 — Item 3, by `R266.1` and `R266.2`,** once the `app_impl.rs` regions are reported.
  _As built, beyond `R266.1`:_ the release of a key the program saw pressed is still sent. Alt+letter (on macOS
  only when Option acts as Alt, `R266.14`) and a second shortcut end the text; dead keys and Compose do not (from winit's source, not a real keyboard). An input
  method's event ends it. Paste is itself such a shortcut, as its prompt may open: an Enter in the same frame as
  `Ctrl+Shift+V` is dropped.
  **Done.** New Tab reproduced: the old pane got `ls` and Enter. All nine text fields take typing in their first
  frame. 41 breaks, each caught.
- **266.6 — Callgrind, changelog, hands-on steps.** **Done.** Six changelog entries, all for faults in v0.13.4.
  _Callgrind,_ instructions per headless pass of the terminal widget, `11dad194` against 266.5, two runs each, alike to
  within seven instructions per frame. A throwaway probe, because no benchmark covers the key path:

  | Pass               | Before | After  | Change |
  | ------------------ | ------ | ------ | ------ |
  | Nothing typed      | 30,043 | 30,450 | +1.4%  |
  | A letter           | 35,470 | 36,005 | +1.5%  |
  | A keypad digit     | 32,147 | 32,662 | +1.6%  |

  **Not a whole frame:** one 40 by 12 pane whose content does not change, `FreminalTerminalWidget::show` inside an
  empty egui pass, plus the test harness's own bookkeeping. No `App::update`, no tab bar or other chrome, no
  paint callback, no GL and no present. It cannot serve as the cost of a frame.

  `resolve_key_pass`, once per window pass and outside those numbers, costs a few hundred instructions either way,
  too noisy between runs to give a change.

### Task 266 hands-on steps

**No one has tried any of this on a real keyboard yet** (2026-12-30). It is known from tests that draw frames without a
window. "Before" is `main` at `11dad194`, and v0.13.4. Use the setup of Task 83's steps, with Rename Tab on a key.

**A slow frame, for steps 4 to 8.** The keys have to be read together, which a hand cannot time. From a second terminal
that is not freminal, run `sleep 3; kill -STOP PID; sleep 6; kill -CONT PID` with freminal's process id. Type while it is
stopped. Whether the compositor keeps the keys and delivers them together is **from reading, not tried**. If they arrive one
frame at a time, the step passes without proving anything.

1. **A held Enter.** _Do:_ with `cat` running, open each of these and hold Enter for two seconds to close it: command
   history, the layout list, Rename Tab, the tab group editor. _Expect:_ `cat` shows no empty lines, only the command
   chosen from history. Release Enter and press it again: one empty line. _Before:_ **fails,** measured by test.
2. **A held Escape, and keypad Enter.** _Do:_ the same with Escape, with `cat -v` running, also for the search bar. Then
   choose an entry of a list with the ordinary Enter and keep holding it: keypad Enter does not reach a list. Last, hold
   keypad Enter with the right-click menu open and click to close the menu, which Escape does not close. _Expect:_ no `^[` and no empty lines.
   _Before:_ **fails,** measured by test.
3. **First letters.** _Do:_ open Rename Tab and type at once; the same for the tab group editor. Close the editor with
   Enter and type `abc` at once. _Expect:_ every letter in the name, and `abc` in the shell. _Before:_ **fails,** measured
   by test, but only if the letter comes in the very next frame.
4. **Text after a shortcut.** _Do:_ in a slow frame press `Ctrl+Shift+P`, type `zoom` and press Enter. The same with
   `Ctrl+Shift+F`, `Ctrl+Shift+M` and `Ctrl+Shift+T`. _Expect:_ `zoom` is in the filter, the search bar, the history list
   or the new tab's prompt. Nothing has run, and the old shell has nothing. _Before:_ **fails:** the old shell runs `zoom`.
   Measured by test.
5. **Settings and New Window.** _Do:_ in a slow frame open Settings, type `zoom` and press Enter. _Expect:_ the window
   opens and `zoom` waits at the old prompt, not run. _Before:_ **fails:** it is run. Measured by test.
6. **A paste after a shortcut.** _Do:_ in a slow frame press `Ctrl+Shift+T`, then paste. _Expect:_ nothing is pasted; pasting
   again works. This is the known cost of `R266.11`.
7. **Accents.** _Do:_ in a slow frame press `Ctrl+Shift+F`, then type `été` with a dead key, and again with the
   Compose key. _Expect:_ `été`. **The tests imitate the events winit's source describes; no real keyboard has been
   used.** With an input method such as fcitx or ibus the `é` may still be lost, because its events end the text.
8. **Option on a Mac.** _Do:_ on macOS, in a slow frame open search by its shortcut and type `a`, Option+B, `c`. Do it with
   `macos_option_as_alt` set to `none` and then to `both`. Then, with `none`, open search the same way and type Option+E
   followed by `e`. _Expect:_ `a∫c` with `none`, `a` with `both`, and `é` for the dead key; nothing in the shell.
   **The test builds its key events by hand, and no Mac has been used.** That a Mac sends `∫` comes from our own
   documentation of winit. The test does not cover Option+E at all.
9. **Modifiers are let go.** _Do:_ in a program that shows key releases (`kitten show-key -m kitty`), press and release
   `Ctrl+Shift+T`, then go back to its tab. _Expect:_ normal typing there, with no Ctrl or Shift left held. _Before:_ passes;
   this checks that Task 266 did not break it.
10. **Rename still cancels.** _Do:_ rename a tab, type, and click the terminal. _Expect:_ the old name is back. _Before:_
   passes; same reason.

**Left out on purpose:** the wheel with Ctrl+Super under the search bar (`266.C1`) and focus loss in the frame of a keypad
press (`266.C3`), which tests cover. A held Paste key (`B.133`) and the missing release (`B.132`) are not fixed.

### Task 266 Cleanup

- **`266.C1` — Ctrl+Super+wheel zoomed under the search bar.** _Found:_ 266.2, `terminal/widget.rs`. In a plain
  terminal Super keeps the wheel from zooming. With the search bar open the scroll code was handed the key
  table after the pane had taken it out, so it never saw Super held. _Fix:_ hand it the table that was taken.
  _Verified:_ the test fails for the search bar without the fix and passes for the plain terminal.
  **Fixed with 266.2.**
- **`266.C3` — a keypad key pressed in the same held-back frame as a focus loss stays withheld.** _Found:_
  266.2b's implementer; read, not run. The other keys are put in order with the focus loss; the keypad queue is
  not, although its records carry their position. _Impact:_ very low: if the key is still down when the window
  has focus again, its repeats are dropped until it is pressed anew. _Approach:_ skip a record queued before the
  frame's last focus loss, as for the other keys. _Verify:_ by test, in both orders. **Fixed** with 266.4.
- **`266.C4` — a pane that comes back into view loses its first frame of typing.** _Found:_ 266.5, by test. A pane
  last drawn while held back keeps its one-frame tail while hidden. _Impact:_ low: a dialog closed in the same
  frame as a tab switch, then `ab` typed on return, gives `b`. _Approach:_ the tail applies only if the pane was
  drawn in the frame before, in `terminal/widget.rs`. _Verify:_ by test, for tabs and for a zoomed-out split.
  **Fixed** with 266.5.
- **`266.C2` — a held Paste key can paste into the terminal after a surface closes.** _Found:_ 266.2's
  implementer; read, not run. **Home:** `FUTURE_PLANS.md` `B.133`, because the fix is in `freminal-windowing`,
  which this task does not touch, and because the record of withheld keys cannot see it.

- **`266.C5` — opening an editor with Space typed the space into its name.** _Found:_ whole-branch review, by probe: the group
  was named with a single space. Save Layout, opened from its menu, did the same. _Fix:_ the space that the opening press
  types is dropped. The tab's right-click menu needs nothing, because its editors first draw in the next frame.
  **Fixed,** in its small form: see `R267.3`.

---

## Task 267 — A Covered Dialog Still Answers Keys

**New, found by Task 83's narrow review (`R83.27`). Older than that branch and present on `main`**, so
it ships in v0.13.4. Split out because **one shared rule should cover all three dialogs**, and because
it is not Task 266's subject: Task 266 is keys reaching the **shell** past a surface; this is **one key
answering two dialogs**.

**The fault.** When a prompt opens on top of a dialog, the dialog underneath still reads keys. Measured
through the frame harness on Task 83's branch with `dev` already typed into Save Layout; `main` carries
the same code, read rather than run.

| With a prompt on top | What Save Layout does |
| --- | --- |
| `Ctrl+Enter` confirms a paste or a close | **Also saves the layout as `dev`** |
| Enter, which most such prompts ignore | Saves the layout while the prompt stays open |
| Escape cancels the prompt | Also cancels Save Layout, losing the name |
| Typing, where the prompt has no text field | Goes into the name behind it |

**It can destroy a file.** If a layout called `dev` already exists, saving replaces it **without
asking**. **Reproduced (`R266.6`):** an existing `dev.toml` was replaced, by `Ctrl+Enter` and also by plain
Enter with the prompt still open. The harness passed the confirmed name to the real save function, as the
app does; `App::update` itself was not run (`FUTURE_PLANS.md` `B.126`).

**It reaches users.** From reading: a paste can arrive late, closing a window can ask for confirmation,
and a program can raise a permission prompt at any moment.

**It is not only Save Layout.** The tab rename and tab group editors answer keys under a prompt too.
`Ctrl+Enter` commits the group name; it leaves a rename open. That they fight a paste prompt for focus so
that typing reaches neither was **not reproduced**: clicking the prompt had already closed the editor, and
the typing reached the paste. About and Welcome ignored every key tried while covered, so three dialogs is
the whole list.

**The rule (`R266.3`): a covered dialog reads no keys, ignores clicks, and does not treat being covered as
losing focus.** One rule, all three dialogs. The first wording, "reads no keys and gives up its text
focus", would have made rename discard the name, because rename treats lost focus as cancel.

**Two smaller faults belong with it:**

- Escape closing a menu over Save Layout also cancels the prompt.
- Text arriving in the same frame as an empty Enter is dropped.

**Not a security advisory.** The input is the user's own keystrokes, not terminal output, so it is not a
trust-boundary fault — but it is data loss and that is why it is scheduled rather than deferred.

### Task 267 Subtasks

- **267.1 — The rule, for all three dialogs.** **Done.** _Scope:_ `menu.rs`, `group_editor.rs`, `window_overlay.rs`.
  The overwrite of an existing layout is a regression test, against a library of the test's own. A covered dialog is
  drawn disabled, so it is greyed out. `what_the_dialogs_do_with_a_key_agrees_with_the_owner` listed seven cases of the
  fault as expected; it now expects none, and counts the cases that act so that it cannot pass on silence.
- **267.2 — The two smaller faults.** **Done,** in the same commit, because both use its helpers. _Scope:_ `menu.rs`.
- **267.3 — Changelog, hands-on steps, whole-branch review, full verification.**

**Procedure, for any lane: a reviewer and a commit hook must not share a target directory.** Here the reviewer's build
removed the test binary while the hook was running it, and 683 tests failed with "No such file or directory". It was not
a fault in the code. A reviewer runs cargo in a copy of the worktree with a target directory of its own.

### Task 267 Rulings after the review

- **`R267.1` — B-numbers are given out by the orchestrator.** `B.136` and `B.137` are Task 96's; this lane's next is `B.138`.
- **`R267.2` — every prompt needs its own key press.** A repeat must not answer a question about running pasted text that
  the user has not read, which is what the paste guard is for. It stays in the backlog as `B.135`.

- **`R267.3` — `266.C5` is reduced to dropping the space.** The first version also held whatever was typed in the opening
  frame and handed it to the editor. It was correct, and its tests showed that the text reached neither a wrong editor nor a
  later one. It was not worth its place in a shared module: it helps only when the opening press and the next letter share a
  frame, which a person reaches only in a stalled window, and the cost there is one letter in a name field.
  _What is given up:_ in such a frame, letters typed after choosing Rename Tab or Add Tab to New Group from a tab's
  right-click menu are lost, as before. Space **held** past the key-repeat delay still types spaces into the name; they are
  in plain sight and easy to delete.
- **`R267.4` — that lost letter gets no backlog number,** because one would declare an intent to fix it. A user reporting it
  is the reason to look again.

- **`R267.5` — after a shortcut, a repeat is ignored only if its key was withheld and was not first pressed after the
  shortcut.** The handoff puts every key pressed after the shortcut on the withheld list, so asking that list alone would
  turn a held `a` from `aa` into `a`: one lost keystroke for another. One method answers for all three paths, because the
  fault was that `HeldKeys::admit` asked and the handoff's paths did not. Pressing another key usually stops the first one
  repeating, so it should be hard to reach by hand; that is **from memory, not a test**.
- **`R267.6` — two keys can share an event position, and their order is then kept as far as it is known.** The windowing
  layer takes keypad keys before egui sees them, so they add no event and do not advance the position. Within one queue
  the order of arrival is known. When one key from each of the two queues is at the same position, it **cannot be known in
  this code**, and the comment there says so. The guarantee is that an Enter is never carried, whichever came first.
  Tested with one key from each queue, an Enter in either. _What it does meanwhile:_ text from egui's side is carried and
  keypad text is dropped, whichever of the two came first.
  _Why no test found it:_ every test with two keypad keys had a letter between them.
- **`R267.7` — the keypad in lists and text fields is `FUTURE_PLANS.md` `B.139`,** from reading, and outside this task.

**A hands-on step that cannot be done.** The second review said that keypad Enter chooses a list entry, and it went into
step 2 of Task 266 unchecked. It never reaches a list. A step that cannot be done is worse than none: whoever tries it
cannot tell whether the feature or the instruction is broken. A claim about what a key does is checked in the code before
it becomes a step.

### Task 267 Cleanup

From the whole-branch review. All but the test in `C4` are also on `main`, by reading.

- **`267.C1` — with a prompt open, Space reached past it and could close a tab.** _Found:_ whole-branch review, for menu
  entries; by test it was every focused button of the menu bar and tab bar too: close a tab, open one, switch tabs, open a
  menu. That is a destructive action taken while the user believes they are answering a question. _Cause:_ egui clicks a
  focused widget on Space as well as Enter, and only Enter and Escape were kept from the bars. _Fix:_ Space is kept from
  them as well. The prompt's own buttons and text field still get it. **Fixed.**
- **`267.C2` — one Enter answers a prompt and also runs an entry of the terminal's right-click menu.** _Found:_ by probe,
  with Select All; its entries include Paste. _Cause:_ `render_context_menu` in `terminal/widget.rs` knows nothing of the
  prompt. _Fix:_ the menu is drawn disabled while anything holds the terminal, a menu or a tab drag included. A click ran
  the entry too, and no longer does. _Verified_ by test for prompts and lists, with keys and clicks; for menus and drags
  it follows from the same value and is not tested. **Fixed.**
- **`267.C3` — a held Ctrl+Enter confirms one prompt and then the next one queued.** _Found:_ by probe, with a close prompt
  and then a paste prompt. **Home:** `FUTURE_PLANS.md` `B.135`. **`R267.2`:** every prompt is to need a press of its own.
- **`267.C4` — nothing tested that the rename editor forgets it was covered.** _Found:_ removing that line broke no test,
  though another field taking the focus then no longer cancels a rename. **Fixed:** tested for another field, a click and Tab.

**Left as it is:** letters typed while a menu is open over Save Layout go into the name. The menu uses Enter, Escape and
Space, not letters, and the prompt is not covered by it.

### Task 267 hands-on steps

**No one has tried any of this by hand yet** (2026-12-30). It is known from tests that draw frames without a window.
"Before" is `main` at `11dad194`, and v0.13.4.

**Setup.** Save a layout called `dev` first and keep a copy of `dev.toml` elsewhere, because on an older build step 1
replaces it.
To raise a prompt over a dialog, copy some text, run the line below, and open the dialog while it sleeps. The program
asks to read the clipboard, which prompts by default; Escape denies and Ctrl+Enter allows, after a moment. That this
line raises the prompt is **from reading**.

```sh
sleep 5; printf '\e]5522;type=read;dGV4dC9wbGFpbg==\e\\'
```

1. **A prompt over Save Layout.** _Do:_ type `dev` in Save Layout and wait for the prompt. Type letters, press Enter, then
   Escape. Again, answering with the prompt's confirm key. _Expect:_ Save Layout goes grey and keeps `dev`, only the
   prompt answers, and `dev.toml` is unchanged. Then Enter saves. _Before:_ **fails:** the file is replaced. Measured by
   test.
2. **The same over Rename Tab and the tab group editor.** _Expect:_ the name typed so far stays, and typing goes on in the
   field as soon as the prompt is gone. _Before:_ **fails.** Measured by test.
3. **Clicks.** _Do:_ with the prompt up, click the greyed dialog's buttons and the terminal beside it. _Expect:_ nothing
   happens. _Before:_ **fails.** Measured by test.
4. **A held key.** _Do:_ answer the prompt with its key and keep holding it for two seconds. _Expect:_ the dialog
   underneath stays open. _Before:_ **fails.** Measured by test.
5. **A menu over Save Layout.** _Do:_ open Save Layout, then a menu, and press Escape twice. _Expect:_ the first closes the
   menu, the second the prompt. _Before:_ **fails:** one Escape does both. Measured by test.
6. **An empty Enter.** _Do:_ in an empty Save Layout press Enter and at once type `dev`. _Expect:_ `dev`. _Before:_ fails only
   if the `d` comes in the same frame as the Enter.
7. **Space past a prompt.** _Do:_ have two tabs and About open. Press Tab until the active tab's close button is focused,
   raise the prompt (with `sleep 15`, for the time this takes), and press Space. _Expect:_ no tab closes. Then Tab to one of the prompt's own buttons: Space works it.
   _Before:_ **fails:** the tab closes. Measured by test.
8. **The right-click menu under a prompt.** _Do:_ open the terminal's right-click menu, raise the prompt, and click Paste
   beside it. _Expect:_ the menu is grey and nothing is pasted. _Before:_ **fails.** Measured by test.
9. **How it looks.** _Do:_ look at a greyed dialog under a prompt, in a light and a dark theme. _Expect:_ it is readable and
   plainly inactive. **This is a visible change;** no test judges it.

---

## Task 268 — URL Detection Cost and Caps

**New, 2026-12-30, found by an audit of what URL detection costs. In released versions**, so it gets a
security advisory, written by the orchestrator and published by the maintainer. There is no backport to
v0.13.4.

**The fault.** Finding plain-text URLs took time that grew with the square of the text. Output of 411 KB
froze its pane for over 40 seconds, and again after every later change, however small. Detection is on by
default and needs nothing from the user.

Three steps were quadratic on the pane's PTY thread, and one on the GUI thread:

1. Trimming a URL's end counted its brackets again for every character trimmed.
2. Placing found URLs searched all format tags, and all rows of a wrapped line, again for each URL.
3. Comparing a row with the previous frame compared a URL's whole text again for every tag inside it.
4. Shaping hashes a URL's whole text for every tag inside it (`hash_line` in `shaping.rs`). This runs on the **GUI
   thread**, so it stops every window. The limit on a URL's length bounds it for detected URLs. The hashing itself is
   unchanged and belongs to Task 270, because declared links reach it too.

### Task 268 rulings

- **`R268.1`** — the linear splice (step 2) is part of this task.
- **`R268.2`** — limits of 8,192 bytes for one URL, 8,192 for one row and 65,536 for one wrapped line. Text over
  a limit gets no link. A URL is never shortened to fit, because a shortened URL is a different address. The line limit
  applies only when a URL may run from one row into the next; otherwise each row keeps its own links. `268.C4` is a
  shortening at the window's edge, which these limits do not prevent.
- **`R268.3`** — detection is not tied to a held modifier: the right-click menu offers "Open URL" and "Copy URL"
  without one. The plain click that sometimes opens a link is therefore a separate defect, looked at after this task.
- **`R268.4`** — no cache is added. Each row already keeps its URLs until it changes. Only wrapped lines are searched
  again, and `268.C1` removed the needless repeat.
- **`R268.5`** — whether lazy detection would change shaping is answered below. Lazy detection is not part of this task.
- **`R268.6`** — the cost under continuous output is accepted. There is no limit per snapshot.
- **Split with Task 270:** this task covers URLs found in text; Task 270 covers links a program declares (OSC 8).

### Task 268 work

| Commit subject                                         | What it does                                         |
| ------------------------------------------------------ | ---------------------------------------------------- |
| trim a detected URL's tail in linear time              | Step 1                                               |
| place detected URLs in one pass over the tags and rows | Step 2                                               |
| read a URL's text once a row when comparing frames     | Step 3, found by measuring after the first two       |
| limit how much text is searched for URLs               | `R268.2`, with tests at each limit and one byte over |
| search a wrapped line once when the first row changes  | `268.C1`                                             |
| benchmark, fuzz seeds, changelog, naming               | See "Task 268 tests, benchmark and fuzzing"          |

### Task 268 measurements

Instructions per update in a 200x50 window. "Weak target" times are **derived**, not measured: they assume 1.5
billion instructions a second, and the range covers 1.0 to 2.5 billion.

| Update                                             | Instructions | Weak target (derived) |
| -------------------------------------------------- | ------------ | --------------------- |
| One changed cell in ordinary text                  | 315,233      | 0.2 ms                |
| Full redraw of ordinary text                       | 1,556,273    | 1 ms                  |
| One batch of an ordinary output flood (266 KB)     | 69.5 million | 46 ms (28 to 70)      |
| Worst capped redraw found, crafted for the purpose | 88.7 million | 59 ms (35 to 89)      |

- **Ordinary redraws got 6% cheaper** (1,659,538 before).
- **The last row is the worst found, not a proven maximum**, for crafted input in one pane, on that pane's own
  thread. The pane recovers when the output stops. A key typed meanwhile can wait for the update in progress and then
  its own, so its echo takes up to 70 to 180 ms on the weak target (derived). The cost grows with the number of rows.
- **Continuous output can hold a pane there.** Up to 65 reads of 4,096 bytes join one update (read, not run), but
  nothing limits how often updates run. Rewriting all 50 rows takes only 441 bytes. That is 1.3 times the cost of an
  ordinary flood.
- **Whether a busy pane's own thread slows the GUI is reasoned, not measured.** Each pane has one thread and no
  thread priority was found, so one busy pane leaves the other cores free.

Before the fix, on builds of the released versions, while the machine was busy with other work:

| Version | 411 KB with text sizing (OSC 66), 200x50 | One line of `)`, 400x100, no OSC 66 |
| ------- | ---------------------------------------- | ----------------------------------- |
| v0.13.2 | Not possible: no text sizing             | 0.53 s for each 8-byte update       |
| v0.13.3 | 40 s, then 36 to 46 s for each update    | 0.54 s                              |
| v0.13.4 | 43 s, then 36 to 44 s for each update    | 0.65 s                              |

Shaping on the GUI thread, on v0.13.4, for one URL whose cells alternate between two colors (200x50, 4,096 bytes a
cell). The probe calls the shaping code directly with no row keys, so this is the cost of a frame in which every row
changed:

| Output | v0.13.4             | This branch     |
| ------ | ------------------- | --------------- |
| 2 MB   | 40 to 60 ms a frame | Under 25 ms     |
| 8 MB   | 0.7 to 0.9 s        | Under 40 ms     |
| 21 MB  | 5 to 8 s            | Under 50 ms     |
| 41 MB  | 19 to 32 s          | Under 80 ms     |

These URLs are over the limit, so this branch gives them no link. The 80 ms is the first frame only and is the same with
detection off. One URL of 8,009 bytes, just under the limit, in 8,001 colored cells costs 5.4 ms a frame.

### Task 268 tests, benchmark and fuzzing

- `url_work_tests.rs` counts steps and never measures time. `url_cap_tests.rs` tests each limit and one byte over.
- `bench_flatten_url_hostile` (`prose`, `dense_urls`, `closers`, `over_limit`) in `buffer_row_bench.rs`. Its row for
  the benchmark skill's table went to the orchestrator as a proposal, because `.opencode/` is the maintainer's.
- **The seeds were replayed through the harness's own chunking**, printing what each snapshot sees. Two versions of
  `url_wrapped_line_hidden_by_long_row` never showed a hidden link; the committed one does, and shows it come back.
- **No new fuzz target.** `terminal_state` already builds snapshots with detection on, and debug assertions compare
  each incremental merge with a full one. It gained three seeds (`url_*`) and four dictionary entries.
- **A restart interrupted a commit.** The hook had set aside the unstaged edits of three files: the benchmark, the fuzz
  dictionary and the skill table. They were restored from the hook's saved patch. The final review compares the first
  two with what was intended; the skill edit was then removed from the branch.

### Lazy detection and URL-dependent shaping

**Yes, in rare cases** (measured with the bundled font and ligatures on, which is the default). A run of text is split
where a URL starts or ends, so a ligature cannot form across the edge. Every pair of printable ASCII characters was tried
directly before a URL, and as the last two characters after one, 8,836 pairs each:

- Before a URL, 2 pairs are drawn differently: `/\` and `\/`.
- At a URL's end, 17 are, among them `->`, `=>` and `|>`.
- A URL in brackets, in quotes, in a Markdown link or followed by a full stop is drawn the same.

Detecting only on hover would let those ligatures form. If detection then added its tags on hover, the text could
change under the pointer, so a lazy design must keep its result out of the format tags.

### Task 268 cleanup entries

- **`268.C1` — A wrapped line was searched twice when the first row changed.** _Impact:_ needless cost.
  _Status:_ **fixed** here. One changed cell in a URL that fills the window went from 1,516,824 to 836,438
  instructions.
- **`268.C2` — One shared limit for the longest link.** `MAX_DETECTED_URL_BYTES` here and
  `MAX_DECLARED_URL_BYTES` in **Task 270** are both 8,192. _Impact:_ two constants for one rule can drift apart.
  _Fix:_ one constant in `freminal-common`, used by both. _Verified by:_ both tasks' limit tests. _Scheduled:_
  whichever of Tasks 268 and 270 merges second does it. Task 270 has the same entry. _Status:_ fixed in Task 270
  (`270.C1`): the one constant is `MAX_URL_BYTES`.
- **`268.C3` — The tooltip of a link lays out the whole address.** _Surface:_ the hover code in
  `freminal/src/gui/terminal/widget.rs`, shared by detected and declared links. _Impact:_ a 410 KB address took 71 to
  86 ms to lay out (measured). The limits of this task and Task 270 stop that; what is left is a tooltip of up to 8 KB
  that can fill the window. _Fix:_ shorten only the text shown, with a visible ellipsis, never the address that opens.
  _Verified by:_ a test that a long address is shown shortened and opened whole. _Scheduled:_ v0.14.0 as its own item,
  after Tasks 266 and 270 merge. It is not in this task because it is a GUI change to code this task does not touch.
- **`268.C4` — A wrapped URL cut off by the window's bottom edge links to a shortened address.** Found by the final
  review **from reading; there is no reproduction, so reproduce it before fixing it.** _Surface:_
  `redetect_urls_for_group` in `flatten.rs` sees only the rows in the window. _Impact:_ when the view is scrolled back so
  that a URL's last rows are below the window, the visible part is a link that opens the wrong address. The address
  opened is the visible text. A URL over 8,192 bytes, which has no link at the bottom, can gain such a link when scrolled
  back. Older than this task. _Fix:_ give no link to a match that reaches the window's end when
  the next row continues the line, or join the rows below. _Verified by:_ a test that scrolls a wrapped URL partly out of
  view. _Scheduled:_ v0.14.0, as its own item, because it changes when links appear.
- **`268.C5` — Splitting tags at text sizing blocks searched from the row's start for each block.** Found by the final
  review. _Impact:_ quadratic in the blocks of a row, bounded by the window's width. _Status:_ **fixed** here with a
  binary search in `split_tag_at`.
- **`268.C6` — A detected URL cut up by OSC 8 links was still compared once per piece.** Found by the final review.
  _Impact:_ step 3 again, bounded by the limits. _Status:_ **fixed** here: the comparison remembers every pair it has
  read in the row. A test counts the comparisons with one, two and three links between the pieces, because a first fix
  that remembered two pairs failed with two.
- **`268.C7` — URL detection's state was a bare `bool`.** Found by the pull request's review, in `RowUrlText::new`. The
  same `bool` ran from the config through the settings event, the pane's initial state and the buffer to every flatten
  function. _Impact:_ none at run time; bool parameters are not allowed. _Status:_ **fixed** here: `UrlDetection` in
  `freminal-common`, made from the config once by `UrlDetection::from_config`. The config option stays a `bool`.

**Note for Task 270's merge.** `url_work_tests.rs` builds `Url { id: None, url: … }` directly, in `link`. Task 270
makes a field of `Url` private, so that line must become `Url::new(None, name.to_string())`. Whichever task merges
second makes the change. `flatten.rs` also builds a `Url` for each detected link.

---

---

## Task 269 — Fuzz the Consumers of Stored State

Nightly fuzzing ran the code behind a quadratic stall every night and never reported it. This task
builds the instruments that would have. It fixes none of the faults it was opened for: those are
Tasks 268, 270 and 271.

**Disclosure.** The advisories for Tasks 268 and 270 are published and their fixes are on `main`
(2026-12-30). Task 271 is not an advisory (`R271.1`); its trigger was kept out of this section and the
seeds until its fix was on `main`, which it has been since 2026-12-30.

**Two rules this task ends with.**

1. **A seed is not evidence until something asserts that the input took effect.** Every token
   and seed of `consumer_work` is checked against the state the terminal ends up in, and the seeds of the
   other formats of our own against their decoder; none against the bytes that were sent.
   Without that, this task found 25 dead seeds and then committed a 26th of its own (269.C2, 269.C3).
2. **A green replay is not coverage.** A seed the decoder refuses returns early and passes. `fuzz-replay`
   was green over dead seeds for between 8 and 78 days (269.C2).

### Task 269 audit results

Measured on 2026-12-30 at `37602b23` unless marked read.

- **The code was covered, not stressed.** Over the pulled corpus (19,841 `terminal_state` inputs)
  `trim_trailing` and `unbalanced` had every line covered, across 417,000 calls. The longest run ever
  trimmed was 120 bytes; the 10-second report needs about 16,000.
- **Input shape is the binding constraint.** Six 35-minute runs from the full corpus never passed 120
  bytes. A working cost assertion in `terminal_state` found nothing in six 8-minute runs of about
  350,000 executions. libFuzzer's edge counters have no bucket past 128 (read), and inputs were still
  about 40 bytes long when those runs ended.
- **Wall clock is not an oracle.** One input took 16.4, 6.1 and 6.2 s for instruction counts equal to
  0.005%. One corpus file was reported slow in all six runs and takes under 4 s alone.
- **Repeat-count inputs work.** A target that expands (token, repeat count) pairs and calls the
  consumer directly found the fault in 16 of 16 runs, in 604 to 5,982 inputs. It was written knowing
  the fault, so this shows the shape works, not how fast an unknown fault would be found.
- **Nothing in the GUI crate is fuzzed** (read): no target links it.
- **Reporting already works.** A planted slow input became a finding and reached the tracking-issue
  text, and the job stayed green. The entry was a bare file name.
- **A blocked counter was refused, not read as zero.** The prototype that used the CPU's instruction
  counter ran one input twice as a transient service. It passed as is, and exited 77 with
  `perf_event_open` blocked. 77 is the fuzz binary's exit code for any crash (systemd's label for it,
  `NOPERM`, is a coincidence), so the evidence is the pair of runs and the prototype's assertion on
  that call, not the code. It says nothing about the compiler counters, whose own refusal 269.2 tests.
- **One sandbox run never reached the sandbox.** It exited 127: the wrapper script was there, but
  `bwrap` is not on the service manager's `PATH`. The next run, ten seconds later, did not fail. Read
  as a refusal, the 127 would have been a false result.

### Task 269 counter comparison

Which counter an assertion should use. The first three columns are for the three faults, each
scaled at N, 2N and 4N; the two software counters repeated with a difference of 0 to 3 counts.

| Counter                                    | Sees all three | Exact       | Hardware | Production change | Blind to                             |
| ------------------------------------------ | -------------- | ----------- | -------- | ----------------- | ------------------------------------ |
| In-code counter (`WorkMeter` style)        | No (read)      | Yes         | No       | Yes, per loop     | Every loop nobody instrumented       |
| CPU instruction counter                    | Yes            | About 0.01% | Yes      | No                | Nothing in user space                |
| Compiler counters, `-Cinstrument-coverage` | Yes            | Yes (0)     | No       | No                | Precompiled code: `memcmp`, `memcpy` |

The in-code counter would have missed all three faults: none of those loops had a counter, and
nobody suspected them. The compiler counters give the same determinism and see every loop built from
source. Their blind spot is bulk byte operations, where an in-code counter is the right addition.

### Task 269 questions

- **Q269.1 — `unsafe` in the fuzz crate. Ruled `R269.1` (2026-12-30): granted**, for one module that
  never ships, with these conditions: use a safe way if one is adequate; confirm it cannot ship; real
  `SAFETY:` comments; an entry in `DESIGN_DECISIONS.md`; no `#[allow]`; and fail loudly rather than
  return a doubtful number. No crate is adequate, but LLVM's mapped counter file needs no
  `unsafe` and passed its check on Linux, so the grant was **returned unused**.

- **Q269.2 — May the fuzz crate link the GUI crate? Ruled `R269.3` (maintainer, 2026-12-30): yes**, as an
  optional dependency that only the targets needing it turn on. The ruling covers the link, not making
  anything in the GUI crate more visible: that is reported first, never done on the way. Every GUI target
  names its oracle. An earlier version of this question said shaping, selection, extraction and
  search all need the crate. Only two things do (read on 2026-12-30):

  | Consumer                   | Where it is                                             | Needs the GUI crate |
  | -------------------------- | ------------------------------------------------------- | ------------------- |
  | Shaping                    | `freminal/src/gui/shaping.rs:618`, public               | Yes                 |
  | Search: matching the text  | `freminal/src/gui/search_engine.rs:434`, `:593`, public | Yes                 |
  | Search: cutting the text   | `Buffer::search_text_corpus`, fuzzed by `multicell_ops` | No                  |
  | Extracting a selection     | `TerminalEmulator::extract_selection_text`              | No                  |
  | Word or line under a click | `Buffer::resolve_word_around`, `resolve_line_around`    | No                  |
  | The same, in the window    | `freminal/src/gui/selection_unit.rs`, a private module  | Left out            |

  **Nothing was widened, and nothing needs to be.** `freminal` has had a library target since 2024-11-13
  (`freminal/src/lib.rs`, `pub mod gui` at line 24). Eight of its nine benchmarks depend on it, since a
  benchmark is a crate of its own and can only reach a library; fuzzing did not add it. The scratch
  target compiled against it unchanged. The one private module stays out.

  **What would be fuzzed.** Both take text a program prints, so any program reaches them.

  1. _Shaping._ **Oracle, correctness:** the lines from one `ShapingCache` kept across snapshots, with
     the row keys the GUI passes, equal those from a new cache with no keys. That catches a line drawn
     stale because a key or hash failed to change. `ShapedLine` has no `PartialEq`, but its fields are
     public, so the comparison is written in the fuzz crate. **Oracle, cost:** counted work at most a
     fixed amount plus a multiple of the cells and bytes held. This does not see Task 270's
     stall (see 269.4's results).
  2. _Search matching._ **Oracle, correctness:** for a plain, case-sensitive query, the matches equal
     those of a simple search over the same rows. **Oracle, cost:** as above. The query is typed by the
     user, not sent by a program; only the text is hostile.

  **What can be had without linking.** The shaping comparison could also be a property test inside
  `freminal`, which already uses `proptest`. That costs no crates, but it has no coverage guidance and
  cannot count work. The cost bound is the part that needs the link.

  Cost, measured in a scratch copy, nothing committed:

  | What                                  | Without the GUI crate | With it |
  | ------------------------------------- | --------------------- | ------- |
  | Crates in the fuzz lock file          | 173                   | 451     |
  | Clean counted build of any one target | about 63 s            | 160 s   |
  | Size of one binary                    | 144 MB                | 401 MB  |
  | One work measurement                  | 1.4 ms                | 1.4 ms  |

  Counting works there: shaping 25, 50 and 100 lines counted 213,590, 436,078 and 881,102, and a repeat
  of the last two differed by 6 and 10. Building the font manager takes 0.24 s, once per process.
  **`cargo fuzz` handles the optional dependency** (tried in a scratch copy, 2026-12-30). With the feature
  off, a build of every target skips the one that needs it and compiles nothing of the GUI. Asking for
  that target alone fails and names the missing feature. With `--features gui` it builds. The lock file
  lists the GUI's dependencies either way. Linting with every feature on checks the GUI crate too.

- **`R269.4` (orchestrator, 2026-12-31) — the two faults 269.3 found get a task of their own**, Task 276,
  with the two scaling checks held back for it. This task asks whether fuzzing reaches these consumers, and
  a task that also fixes what it finds can no longer answer that.
- **`R269.5` (orchestrator, 2026-12-31) — the slow copy is not an advisory.** A program can choose the costly
  content, but **a user has to make the selection**, so output alone cannot reach it. The faults of Tasks
  268 and 270 are on the other side of that line: they fire on benign output with no action by the user. It
  is still more than cosmetic. The copy runs on the pane's PTY thread, so the pane stands still for up to
  4.2 s: a freeze, not a slow menu. It is documented here and not published.
- **`R269.6` (orchestrator, 2026-12-31) — the layout document's example is fixed here**, as 269.C5.
- **`R269.7` (orchestrator, 2026-12-31) — the nightly job runs `fuzz-report` itself**, in Task 276 (269.C8).
- **`R269.8` (orchestrator, 2026-12-31) — the slow scan for sized text is B.146**, low priority, not an advisory.

### Task 269 subtasks

Order: 269.1 and 269.2 are independent. 269.3 to 269.6 depend on 269.2.

#### 269.1 — A slow-unit report someone can act on

Scope: `xtask/src/fuzz/triage/{mod,outcome,render,select}.rs`, `xtask/src/fuzz/worker.rs`,
`fuzz/README.md`.

What:

1. `select_for_replay` gives slow units the slots left after every other kind, round-robin with the
   `first` group first, within the same cap. `Selection::slow` is removed; those past the cap go to
   `over_cap`.
2. `triage_one` replays a slow unit like any finding. A clean exit gives the new
   `Outcome::Timed { millis: u64 }`, read from the last `Executed <path> in <N> ms` line of the
   replay's output. Without that line it is `ReplayFailed("the replay printed no duration")`.
3. `Timed` reads "ran in 3.9 s when replayed on its own" (one decimal, integer arithmetic), and in
   the summary table "ran in 3.9 s". A slow unit that times out or crashes on replay reads
   "reproduced as timeout (exit code 70; found as slow unit)".
4. A fork job that ends cleanly keeps no log today, so the duration libFuzzer printed is lost. The
   worker reads the tail of a clean job's log and, for each `Slowest unit: <N> s:` line followed by a
   `Test unit written to <path>` line naming a `slow-unit-` artifact, writes those two lines to
   `worker-logs/<artifact>.log`. An existing file is left alone. At most 64 per run, counted apart
   from crash logs so that slow units never use a crash's slot. Best effort, like every kept log.
5. The fragment of a `Timed` finding states the duration when found, or that none was kept; then
   that wall time depends on the machine's load; then the command that runs the input again, using
   the target's binary path from `fuzz/README.md`.

Deliverable: the change with tests for each point, including a clean job with two slow units, a
clean job with none, a slow unit past the cap, and a crash that keeps its slot when slow units fill
their own. Existing tests that pin "slow units do not fail a replay" change with the behaviour.

Verification: `cargo nextest run -p xtask`, `cargo clippy --workspace --all-targets --all-features
-- -D warnings`, `cargo xtask lint-markdown`, and one planted slow input through `fuzz` and
`fuzz-triage`.

Prohibitions: no workflow change; no change to thresholds or finding kinds.

**Done (2026-12-30, `679f32ec`).** A planted input that sleeps for 11.3 s was reported as found at 11 s and
as running in 11.3 s on its own, with its command, in the finding's report and in the run-summary text.

#### 269.2 — The work counter

Scope: `fuzz/src/work.rs` (new), `fuzz/src/lib.rs`, the `cargo fuzz build` call in
`xtask/src/fuzz/mod.rs`.

What: `WorkCounter::open` and `measure` over the compiler counters, read from the file LLVM's runtime
maps them into, and `xtask` building the fuzz crate and starting its binaries accordingly. `open`
fails unless the layout is the known one and loops in the harness and in the parser count exactly in
proportion; `measure` fails if a count falls. Neither ever skips.

**Done (2026-12-30).** `xtask` builds the targets that count into `fuzz/target/counted/` with the flags
and starts them with the variable; every other target is built as before. A test fails if that list and
the harnesses disagree. `terminal_state` is the first: it counts its last snapshot and allows
2,000,000 plus 1,000 for each cell, byte of text and row held.

- **The counter catches the fault once the input exists; supplying the input is the job of 269.3 to
  269.6.** With the emulator crates from before Task 268, a run of 16,000 closing brackets counted
  256,939,574 against a limit of 54,118,000. The fork-mode run reported it and triage reproduced it
  with both numbers. With today's code the same input counts 813,645, and an equal run of letters
  passes on both. **That input was written by hand.** The three URL seeds from Task 268 pass on the old
  code as well, so replaying the committed seeds would not have caught this fault.
- **It has room.** Over all 19,841 pulled inputs, the nearest came to 25% of its limit.

What counting costs, in user-space instructions against a plain build (2026-12-30, 18:54 to 19:10). Every
build ran the same inputs, twice. The machine was shared, with a load of 11 to 52, but the rounds agree
to within 0.01%, which times taken there did not:

| Build                          | 281 committed seeds | 2,480 pulled inputs |
| ------------------------------ | ------------------- | ------------------- |
| Flags only                     | 1.39 times          | 1.41 times          |
| One snapshot counted per input | 2.12 times          | 1.45 times          |
| Every snapshot counted         | 6.61 times          | 2.02 times          |

**Correction.** The cost of counting one snapshot was first given as 13% to 37%, as if it came from
processor time. It came from real fuzzing runs on the same two corpora (16:45 to 17:21), so it is **wall
clock**, on a loaded machine: 63% to 87% of a plain build's executions per second were left, against 28% to
36% when counting every snapshot. The table replaces it. The choice below rests on the table and stands.

**So only the last snapshot is counted:** counting them all gave 1.8 to 2.5 times fewer executions than
counting one. Once the flags are on, the one measurement costs 3% on pulled inputs; the seeds are small,
so its fixed cost weighs more there. Counting every snapshot of all 2,480 pulled inputs found none over
the limit.

**What that gives up.** Up to 16 earlier snapshots go uncounted, so a fault is missed when the state
that triggers it is gone by the end: cleared, reset, resized away, or on the other screen. A snapshot
also reuses what the one before it built, so the counted one may do less work than an earlier one did.
Missing such a fault is unlikely, not impossible. An input cut off at the costly moment has its last
snapshot there, and libFuzzer does shorten inputs, but nothing steers it to that cut, and cutting also
moves the resize, which comes halfway through. Old-format inputs are not counted at all.

`fuzz-replay` and `fuzz-smoke` build
`terminal_state` twice, about a minute more from clean.

**Linux check: passed (2026-12-30, 11 minutes).** Under the sanitizer, in the sandbox, and in
sandboxed fork jobs, 1,000, 2,000 and 4,000 parser steps counted 113,005, 222,197 and 436,197 in
every process whose counts were read, at a load above 50. Refused with the cause named: the variable
absent or without `%c`, both build flags missing or only the second, and an `uncounted` binary
started for counting. With the variable absent in a sandboxed fork run, the message reached the
finding's report and the run-summary text.

Two false starts. `xtask` refused, loudly, to sandbox a binary under `/tmp`. The first planted crash
fired in libFuzzer's opening merge, before any fork job, so it said nothing about fork jobs: a check
that can look passed because it never ran. `xcover`'s frozen copy and the 127 in the audit results
are the same class.

`cargo fuzz coverage --features uncounted terminal_state` was run in the sandbox and gave a profile.
Whether a target may link the GUI crate is Q269.2. Not run: `fredhub` and the hosted CI runners.

Each refusal was paired with a run that had to succeed, and accepted on its message, not its exit
code; later checks do the same. Nothing runs as a system or user service without the maintainer's
go-ahead.

**A check that cannot run is a failure.** Targets count through `Counting`, which panics on the first
input if the variable is absent or any check fails. The only way to leave counting out is the
`uncounted` build feature, for `cargo fuzz coverage`, which sets the same variable for its own use.
No environment variable turns counting off, `xtask` never enables the feature, and an `uncounted`
binary panics if it is started for counting, as `xtask` starts every one.

#### 269.3 — Scaling tests

Each consumer at N, 2N and 4N on counted work, in the fuzz crate's tests, so the required
`fuzz-replay` job runs them. Two checks per consumer, because each misses what the other sees:
growth per doubling, and work per operation against a fixed multiple of the state it reads. A test
that fails because of a fault another task owns is committed only once that fix is on `main`. A
fault nobody owns is reported, not fixed.

**Done (2026-12-30, `cffae873`), with two checks held back.** 16 consumers over 15 shapes of content, outside
the GUI crate. The tests found two faults in reading compressed scrollback that nobody had reported: copying
a selection unpacks a whole block for every row, and a resize looks through every row once for each block.
Both belong to **Task 276** (`R269.4`), and the two checks that fail because of them land with its fix, so
this suite says nothing yet about copying from, or resizing, compressed scrollback.

#### 269.4 — The direct consumer target

`consumer_work`, in `fuzz/fuzz_targets/` and `fuzz/src/consumer_work/`. The fuzz crate gains an
optional dependency on `freminal` (`R269.3`). Selection and extraction do not need it: 269.3 covers their
cost.

- **Input:** a header (grid size, operation mix), then three-byte (token, repeat count) operations.
  Tokens: every printable ASCII character, URL schemes, line breaks, styles, wide and combining
  characters, `REP`, margins, regions, and OSC 8 links with a repeated body. Counts are powers of two
  so that one mutation doubles a size. Expanded input is capped per execution.
- **Steps:** feed a headless emulator, build a snapshot, shape the visible lines through one
  `ShapingCache` kept across steps and keyed as the GUI keys it, then scroll, resize, or idle with
  compaction and compression, and repeat. Search runs on the same state, with the query taken from a
  fixed list of plain strings, since a program does not send the query.
- **Fonts:** the bundled ones only, so that a finding does not depend on the host's fonts.
- **Oracles, after every step.** A program's output reaches all of these.
  1. _Shaping, correctness:_ the lines from the kept cache with row keys equal those from a new cache
     without keys, field by field. The GUI crate's own test makes this comparison over fixed steps
     (`terminal/widget.rs`); the target makes it over any steps.
  2. _Search, correctness:_ for a plain, case-sensitive query, the matches equal those of a simple
     search over the same rows.
  3. _Cost of each:_ counted work at most `A + B * (cells + bytes held)`, the bytes of one large value
     counted once however many cells share it.
  4. _Memory:_ serialized scrollback at most a fixed multiple of the bytes that built it.
- **Gap:** comparing two long links is a `memcmp`, which the compiler counters do not see.
- **Each oracle must be seen to fail:** a planted stale line, a planted wrong match and a planted
  excess of work each stop the target, next to a control run that passes.
- **Seeds, from Task 270:** one link over alternating styles, two nearly identical links interleaved,
  and one link sent twice.
- **Speed:** the full pipeline managed about 2 executions per second in the audit on 64 KB inputs,
  and a direct call thousands. Expanded size is capped so the target stays above 100 per second.

**Done (2026-12-31), with two things it does not do.** Four runs, 35 minutes in all, found nothing.
Every oracle was seen to fail on a planted fault, next to a control that passed: a stale line, a search
missing a cell, quadratic work in shaping and in search, and link text counted once per row. The target
refuses to start when the GUI crate is not counted, which was tried by building only that crate without
the flags: a known shaping call then counts 35,710 instead of 111,980, so a test for zero would pass.

- **It does not catch Task 270's shaping stall.** Run against the crates from before that task, the link
  cost in shaping counted 7 times today's and stayed inside what ordinary inputs reach. Hashing and
  comparing text run in library code the counter does not see. Task 270's own tests are the guard.
- **It misses its speed.** Ten-minute runs gave 51 and 67 executions a second, and a five-minute run
  under a load of 29 to 36 gave 28. An empty input costs 4 ms, mostly reading the counters. The two ways to
  100 were counting only some steps, or a low expansion cap; the checks were kept.

**Two earlier claims about the memory oracle were wrong.** It was said to catch the old copies of link text;
as first written it did so only for a link of full length with varied text. A repeated letter, or a link of
half the length, passed. And the figures given for it, 821,583 bytes against 1,115 today, did not show
shared storage at work: today's was low because the seed's link was refused and **there was no link at all**.

With the limits since lowered, it catches all four shapes tried, the last by only 1.24 times. Bytes held in
compressed blocks, with
the code from before Task 270 and today's (which also holds the link once, outside the blocks):

| Link across the blocks        | Old code | Allowed | Today |
| ----------------------------- | -------- | ------- | ----- |
| 8,192 bytes, varied text      | 261,345  | 65,557  | 1,870 |
| 8,192 bytes, one letter       | 130,451  | 65,557  | 1,870 |
| 4,096 bytes, varied text      | 131,576  | 53,269  | 1,870 |
| 4,096 bytes, one letter       | 66,185   | 53,269  | 1,870 |

It misses fewer than about eight copies of the longest link, copies that compress to almost nothing, and
link text in rows that are compacted but not yet in a block, which the buffer's own count leaves out.

**Line feeds between left and right margins (2026-12-31).** Added once Task 271's fix was on `main`. An input
that sets margins was not enough: that stall was in applying output, which this target did not count. A limit
for each byte sent could not work either, since one erase may cost as much as many line feeds. So after the
last step the target sends 64 line feeds of its own, from the bottom margin, and counts only those against the
cells of the grid. An input that sent sized text has a higher limit, because each scroll then reads every cell
between the margins of a row that holds or held it.

**It catches Task 271's old fault, and finds it alone.** On a copy with only that fix taken out (`55ebbfa3`, then
`89360fbb`, reversed), three runs that started from an empty corpus, without the new seed, found it after about
800, 491 and 301 inputs. All three inputs pass on today's code. The seed, through the built target:

| Grid and margins              | Today   | Without the fix | Limit     |
| ----------------------------- | ------- | --------------- | --------- |
| 132x40, half the width        | 210,904 | 3,036,760       | 1,037,920 |
| 132x40, all but one column    | 321,445 | 5,920,357       | 1,037,920 |
| 80x24, half the width         | 98,328  | 1,106,712       | 822,880   |
| 80x24, all but one column     | 194,789 | 2,195,877       | 822,880   |

- **How the limits were set.** Three times or more over the largest legitimate count among 41,308 inputs and two
  searches for worse ones. The search with sized text tried only 3,972 changes, against 18,432 without.
- **With sized text it is weak.** The fault is over that limit by 1.22 times at 80x24, and only when most of the
  screen has held sized text and the margins are nearly the full width. At half the width it is missed.
- **A small scrolled area hides the fault** (the columns between the margins times the rows of the region).
  Measured with the fix taken out, it is caught from 672 to 696 cells upwards at 80x24 and from 800 to 840 at
  132x40; with sized text from 1,584 to 1,632 and from 2,640 to 2,800. So margins 2 to 5 columns wide are missed on
  every grid, and so are half the width of 40x24 or 80x12, any grid of 4 rows or 10 columns, and a short region.
  A test holds a missed and a caught count for each.
- **Not covered:** the screen not in use, and the other scrolls (reverse index, insert and delete line, scroll up
  and down, wrap).
- **Cost:** 6.6% more instructions on 600 fixed inputs, about 6 points of it the one extra reading of the counter.

A ten-minute run on today's code (08:16 to 08:26, load about 10) found nothing in 20,044 inputs, 33 a second, with
at most 979 MB in use of the 2,048 allowed. A run the night before was cut off when the machine froze, and counts
for nothing.

Nothing in the GUI crate was made more visible or changed. No other target compiles it, but the
required `fuzz-replay` job now does, three times: for clippy, for the unit tests and for the target.

#### 269.5 — Counted assertion and growth feedback in `terminal_state`

The snapshot assertion landed with 269.2. What remains is one experiment: publish the logarithm of the work done
as one branch per power of two, which libFuzzer's edge coverage sees, so an input that does more work
counts as new coverage. That needs no `unsafe`, unlike libFuzzer's extra counters. The audit
found input shape to be the constraint, and this is the only item that addresses it for existing
targets. Kept only if, over equal runs, it grows inputs the plain target does not.

**Dropped (2026-12-30): it showed no benefit.** The target ran against the emulator from before Task 268,
whose quadratic a 20-byte input reaches: a URL ending in `)`, then `ESC [ 9999 b`. That input fails the
work limit there (100,806,209 against 48,078,000) and passes on today's code. **None of 48 runs found
it:**

| Runs of each kind | Inputs per run | Kinds compared                                                             |
| ----------------- | -------------- | -------------------------------------------------------------------------- |
| 6                 | 40,000         | Plain; growth feedback; `REP` counts in the dictionary; both               |
| 4                 | 150,000        | Plain; growth; dictionary; `REP` seeds alone, with growth, with dictionary |

The `REP` seeds were one changed byte from the failing input. Growth with those seeds held the two largest
counts of all (11.8 and 7.6 million; 4.6 million was the most elsewhere), but its other two runs were
ordinary and none reached the limit, so four runs cannot tell that from chance. What this shows is how
rarely a run of this length makes one particular change, **so a fault of this kind is caught by an input
that names it (269.3's shapes, 269.4's tokens and the seed below), not by waiting for the fuzzer.** Nightly
runs are longer and start from a larger corpus; this says nothing about those.

#### 269.6 — Seeds and dictionary

URL schemes, `REP` and repeated characters for `ansi.dict` and `terminal_state`. Task 268 adds its
own hostile benchmark and URL seed; nothing here repeats them.

**Done (2026-12-30).** Three seeds: `url_closers_from_rep`, the 20-byte input above, which fails on the code
from before Task 268, as that task's own seeds do not; and long runs of a letter and of a wide character.
The dictionary gains `REP` with a count, which it had only without one. The runs above did not show the
count helping; it is there because 9,999 is hard to reach by mutation and one entry costs nothing.

#### 269.7 — Seeds that no longer decode

A changed encoding leaves a corpus that still replays clean and tests nothing, and nothing in the
repository reports it. Task 270 showed that care does not replace a check. Its lane tracked the
effect on the `compact_row` seeds and reported it three times in one day (changed, unchanged,
changed) as its design moved; each report was right when made, and two were soon wrong. A test that
reads the seeds and the format together cannot go stale that way.

- **Committed seeds:** a test that every `compact_row` seed decodes and is consumed whole. The other
  targets that decode a format of our own get the same test where a seed is meant to be valid.
- **Pulled corpus:** `fuzz-report` compares each target's coverage right after loading with the
  previous log given to it, and flags a fall of more than a tenth.
- **Config dictionary, check and fix (`R269.2`, 2026-12-30):** a test that `config_toml.dict` and
  `config_example.toml` hold the same sections and keys, in both directions, with keybinding actions
  checked against `KeyAction`; and the dictionary corrected so that it passes. The file's header
  claims every key and nothing checked it. The concern was renamed keys leaving dead entries. The
  drift was mostly the reverse: the whole `[selection]` section and at least nine keys had never been
  added, which a check for dead entries alone would have missed.
- **What the omission means for security.** `kitty_file_transfer`, `kitty_file_transfer_password`
  and `kitty_clipboard_read` are among the missing keys, so the fuzzer had no help reaching the code
  that loads those policies, two of which gate file writes and clipboard reads. It says nothing
  about the code behind the policies: `config_toml` only loads a configuration, and the
  file-transfer and clipboard session targets set their policies directly.
- **Two dead entries, `enable` and `command_finished`.** Both came from comments in
  `config_example.toml` (a Nix example and a list of defaults). Read on 2026-12-30: no field in
  `freminal-common` has either name, no `rename` or `alias` produces one, and nothing is flattened.
  Only the maps that take any name accept them. Before they are deleted, a test gives each key a
  value of the wrong type in every section: a key that is read fails to load, and an unknown one is
  ignored. A known key in the same test must fail. If either is read anywhere, it stays, with a
  note.
- **Other dictionaries, out of scope by decision:** most hold tokens of outside protocols, which a rename
  here cannot make stale. `layout_toml.dict` and `frec.dict` describe formats of our own and could go
  stale; the coverage check above is their only guard, and it would miss a single dead token.

**Done (2026-12-30).** The checks found 25 committed seeds that tested nothing (269.C2). `enable` and
`command_finished` were deleted after the wrong-type test: no settings table read either name for any of
five value types, while every known key in the same table refused at least one. The dictionary gained
`[selection]`, 15 keys and about 50 keybinding actions, all now derived from the config types.
`fuzz-report` compares the first coverage figure libFuzzer prints, which comes after its first job.

Depends on Task 270 being on `main`: it updates one seed and adds two, one of them for
`terminal_state`, and a test written against an unfinished corpus would itself go stale.

#### 269.8 — Close-out

`fuzz/README.md`, the nightly plan, a `reviewer` pass over the branch, and this section's results.

**Done (2026-12-31).** Four review passes, listed below. Left for others: the first cold `fuzz-replay` on a hosted
runner, watched by the orchestrator (269.C4), and three entries for Task 276 (269.C6, 269.C8 and the check
in 269.C10).

### Task 269 cleanup entries

- **269.C1 — A failed job's log filed under a slow unit's name.** Found in review of 269.1, in
  `named_after_artifact` (`xtask/src/fuzz/worker.rs`); it predates the task. A failed fork job whose
  last saved artifact was a slow unit had its whole log named after that unit. **Impact:** the log of a
  real failure is filed as a slow input, and once slow units have reports of their own, it takes the
  file that report belongs in. **Approach:** a slow unit never names a log; a crash, timeout,
  out-of-memory or leak artifact does, in whatever order the lines come. **Verification:** tests for a
  slow unit alone and for both orders, in the naming rule, the renaming and the worker. **Status:**
  fixed in 269.1 (`679f32ec`).
- **269.C2 — 25 committed seeds were refused at the door.** Found by 269.7's tests. The target returned
  early, so `fuzz-replay` stayed green. **Impact:** the content each seed was written for was not in the
  starting corpus.

  | Target                 | Dead | Why                                                                   |
  | ---------------------- | ---- | --------------------------------------------------------------------- |
  | `compact_row`          | 10   | Nine held a one-byte decoration field; one held two rows, one is read |
  | `kitty_graphics_parse` | 12   | Five began with a stray ESC; seven held several commands, one is read |
  | `config_toml`          | 1    | Cut off inside a list                                                 |
  | `layout_toml`          | 1    | No parent `[[windows]]`                                               |
  | `rsync_delta`          | 1    | Asked for a block past the end                                        |

  The decoration field has been two bytes since 2026-12-22. `hyperlink_row` was among the
  nine: Task 270 rewrote it with the old field width, so it was still dead.
  **Approach:** each `compact_row` original was decoded with the code it was written for and compared with
  its replacement field by field, because a seed that decodes to something else is still dead. Eight are
  identical, `hyperlink_row` lost its link id (no longer stored in a row), and the two-row seed is now two
  seeds. Commands that shared a file have one each. Four `rsync_delta` seeds that ended without a valid
  hash now end with one, and a missing hash and a wrong one each have a seed.
  **Verification:** a test for each target runs every seed through the target's own decoder; seeds refused
  on purpose are listed with the error expected. **Status:** fixed in 269.7.

  **How long they were dead**, from the history of the files. Nobody noticed any of them.

  | Seeds                                                       | Dead since | Days |
  | ----------------------------------------------------------- | ---------- | ---- |
  | `config_toml` 1 and `layout_toml` 1, from the first day     | 2026-10-13 | 78   |
  | `compact_row`, the one that held two rows                   | 2026-11-23 | 37   |
  | `kitty_graphics_parse`, 3 of 12                             | 2026-12-07 | 23   |
  | `kitty_graphics_parse`, 9 of 12                             | 2026-12-12 | 18   |
  | `rsync_delta` 1                                             | 2026-12-19 | 11   |
  | `compact_row`, 9 with the narrow decoration field           | 2026-12-22 | 8    |

  The last row is certain: a dated change to the format killed them. The others were not edited after the day
  they were added, so they were dead from that day if the parser of that day refused them as today's does.
  The old code was not run to check.
- **269.C3 — A new `consumer_work` seed tested nothing.** Found by the review of the branch, in the seed
  meant to hold one link across scrollback blocks. It sent 16 KiB, the terminal refuses a link over
  8,192 bytes, and its test checked only what was sent and an upper bound on memory. One link argument in
  eight was dead the same way, with 18 region and 64 erase arguments of 256. **Impact:** the memory limit had
  been justified with a link that cannot exist, and was too loose. **Approach:** arguments the terminal
  refuses are never made; the bound is split in two and lowered to the figures above. **Verification:** a
  test for every token and every seed looks at the emulator's state, not at the bytes sent. **Status:**
  fixed in 269.4's review commit.
- **269.C4 — `fuzz-replay` could outlast its time limit.** Found by the same review. Without a cache it takes
  about an hour of processor time, on a job limited to 30 minutes, and only a run that succeeds saves the
  cache. **Impact:** a changed lock file could fail the required job on every retry. **Approach:** 60 minutes, for
  `fuzz-smoke` too. **Verification:** the first cold run on a hosted runner, for time and for disk space (the
  builds left 11 GB here). **Status:** limit raised in 269.8; the orchestrator watches that run when the
  branch is pushed.
- **269.C5 — An example in `LAYOUT_FORMAT.md` did not load.** Found through the dead `layout_toml` seed, which
  was copied from it: the environment example had no parent `[[windows]]` and `[[windows.tabs]]`. **Impact:** a
  user who copies it gets an error. **Approach:** both parents added. **Verification:** the example is now the
  text of the seed `documented_env_substitution`, which a test loads. **Status:** fixed in 269.8 (`R269.6`).
- **269.C6 — The nightly job's build time is an old figure.** Found by the first review. The comment in
  `fuzz-nightly.yml` says builds take about 5 minutes, measured before two targets had counted builds of their
  own. **Impact:** none today: 113 minutes of fuzzing and the 50 allowed for other work make 163 of the 290
  permitted. **Approach:** the comment says the figure is old; replace it with the time from the first nightly
  run after the merge. **Verification:** that run's log. **Status:** scheduled for Task 276, which the same lead
  does next.
- **269.C7 — The nightly run of `consumer_work` could spend all its time loading.** Found when a two-minute run
  only replayed its corpus. Two rehearsals of the nightly run (2026-12-31, four minutes, eight jobs, a minimised
  corpus of 3,428 inputs, load 39 to 59) took 224 s and 286 s to load it. The first then ran 1,084 more inputs;
  the second reported none. Both passed. **Impact:** once the corpus had grown, the target would have stopped
  fuzzing with nothing to show it: the second rule above again. **Approach:** 20 minutes instead of 4, the 16
  added and not taken from another target; 50 minutes allowed for the work around the fuzzing instead of 35, since
  minimising this corpus took 9; and `fuzz-report` names a run that spent more than half its time loading, ended well
  before its planned time, or printed no stats line. **Verification:** the two rehearsals, put into the format of a nightly log, are
  flagged. **Limit:** someone has to run `fuzz-report`; the
  nightly job does not (269.C8). **Status:** fixed in 269.8.
- **269.C8 — The nightly job does not run `fuzz-report`.** Found while fixing 269.C7. **Impact:** a target that only
  loads, or a corpus that lost its coverage, is noticed only if someone remembers to run the report. A warning
  that depends on that is not a warning. **Approach:** the nightly job makes the report itself and **fails or
  clearly flags** what it names; a line in the log of a passing job is not enough. It also has to compare the log with
  `fuzz-list`: a single log does not name a target the job never started. Findings still must not turn
  the job red. Not done here, because it changes the job's fuzzing step late in this branch. **Verification:** a
  run in which a target only loads is flagged where someone looks. **Status:** scheduled for **Task 276**
  (`R269.7`), which says which kind of flag it chose and why.
- **269.C9 — Scrolls between margins are slower on rows that ever held sized text.** Found while setting the
  line-feed limit, in `raised_block_marks`. **Impact:** up to about four times the counted work, and the reason
  the margin check is weak on such screens. **Status:** `FUTURE_PLANS.md` **B.146** (`R269.8`).
- **269.C10 — The fuzz crate's lockfile can drift from the workspace's.** Found when `main` was merged after Task
  278: regenerating `fuzz/Cargo.lock` chose the newest release of eight packages `main`'s copy did not list (`tokio`
  and `zbus` among them), and before that merge this branch's own copy was one release ahead for seven others.
  **Impact:** the fuzz targets test versions freminal does not ship, and nothing says so. **Fixed here:** all are
  back at the workspace's versions. **Left:** a check that fails when a package in both lockfiles has a version in
  the fuzz crate's that the workspace's does not have. **Verification:** it fails on the lockfile of `851816bd` and
  passes on this branch's. **Status:** the check is scheduled for **Task 276**.
- **269.C11 — One `xtask` test failed on Windows.** Found by the `windows-latest` job. **Impact:** the pull request
  could not merge; no fuzzing was affected, as the path is only passed to `cargo`. **Cause:** the test expected a
  literal with `/` in it where the code joins the path piece by piece. Two tests beside it held such a literal too
  and passed only because the code under them used the same one. **Fix:** one function makes the build directory for
  all three uses, and the tests build theirs from its parts. **Verification:** the `windows-latest` test job;
  nothing local runs a Windows test. **Status:** fixed in 269.8.

### Task 269 reviews

Two passes over the whole branch and a short third one, none finding a fault in product code.

**First, at `6a480a72`:** one blocking finding, four that should be fixed and six small ones. The blocking one was
the dead seed (269.C3). The rest: a memory limit justified by it and three wrong statements here, both
corrected; the time limit of `fuzz-replay` (269.C4); four scaling limits looser than documented, tightened;
nothing proving that the GUI crate is counted, now checked at start; a target that loses its coverage figure,
now named by `fuzz-report`; three stale notes, corrected; and the nightly build time (269.C6).

**Second, at `7f474afc`:** nothing blocking, three that should be fixed and six small ones. The reviewer ran about
34,000 inputs against the limits, and the nearest came to 32% of a line-feed limit and 71% of the one on link
text. Each finding and what was done:

- **What the line-feed limit misses was understated:** measured, and stated as an area.
- **No tracking row in the roadmap:** added.
- **Conflicts with `main`:** resolved in the merge `270f6476`.
- **The first of the two rules claimed too much:** corrected.
- **A new token could be added without a test of its effect:** it no longer compiles.
- **Nothing showed that the limit on link text can fail:** a test does.
- **The line feeds assumed that origin mode is off:** it is now turned off first.
- **The nightly build time:** 269.C6.
- **Two overlong lines here:** wrapped.

**Third, of the commits made since, at `270f6476`:** nothing blocking, two that should be fixed and seven small ones.
All were: a run that dies early is now flagged by `fuzz-report`, against its planned time; Task 276 names the
nightly build time; loading is described as it is (one process loads the whole corpus, so more jobs do not
shorten it); the effect of a late start is in the nightly plan; target names in a log are checked; and three
stale or unclear statements and the largest manual setting of minutes were corrected.

**The seed check caught its first case on that merge.** Task 80 had added a `config_toml` seed that is meant to be
refused. `fuzz-replay` failed until it was listed with its expected error.

**Fourth, of the third review's fixes (`5ac22597`) alone:** nothing blocking and nothing that should be fixed first;
five small ones. All were: half of the "mostly loading" rule had no test, and the README, the report's documentation
and the nightly plan had loose wording. A target the job never started is not named from a single log, which is now
documented and part of 269.C8.

---

## Task 270 — Long OSC 8 Links Stall the Terminal and Exhaust Memory

**In progress.** Branch `task-270/osc8-link-hashing`. **Task 272, the scrollback memory fault, lands in this
task (`R270.5`)** and keeps its number: "Task 272" below means that part of the work.

Every styled run carries its link, and three places did work over the link's whole text for each run. The
sender chooses both the number of runs and the length of the link (up to the 1 MiB limit on an OSC 8 sequence).

| Place                                                 | Thread   | Work repeated for each run    |
| ----------------------------------------------------- | -------- | ----------------------------- |
| `hash_line`, `freminal/src/gui/shaping.rs`            | GUI      | hashing the link              |
| `same_format` and `tags_same_format`                  | GUI, PTY | comparing two links           |
| `encode_format_tag`, `decode_format_tag` (scrollback) | PTY      | writing and allocating a link |

### Task 270 rulings

- **`R270.1` — caps.** A URI over 8,192 bytes makes no link and is never truncated; an `id` over 250 bytes is
  ignored. The URI number is Task 268's cap on detected URLs.
- **`R270.2` — a stored digest.** `Url::new` digests the text once. `Hash` uses only the digest; equality
  reads the text only when the digests match. The key is random on purpose: with a fixed one a sender could
  build different links with one digest and bring the full comparison back.
- **`R270.3` — memory.** Task 272 is separate unless a user can still be put out of memory with the cap in
  place.
- **`R270.4` — one commit** for the tests and the fix.
- **`R270.5` — Task 272 is part of Task 270.** With the cap in place memory still grows with the whole
  scrollback, not with one block (measurements below). The fix is under "Links in scrollback".
- **`R270.6` — the break with Task 268.** `url_work_tests.rs` builds a `Url` directly, so merging the two
  branches does not compile although git reports no conflict. Predicted from the code, then tried in a scratch
  copy. At `e93788b2` one more place needs `Url::new`, the URL detection in `flatten.rs`; with both changed,
  clippy and the workspace tests pass, and none of that commit's five renames is used here. The
  change is made when `main` is merged, not before. Done after the merge: git's own merge already had
  `Url::new` in `flatten.rs`, so only the test file needed it.
- **`R270.7` — `270.C2` is backlog (`B.137`),** because no production code writes either field.
- **`R270.8` — `268.C2` / `270.C1`** belongs to whichever task merges second.
- **`R270.9` — the orchestrator merges `main` into this branch.**
- **`R270.10` (maintainer: "I accept the cost.") — the cost of links that differ on every name.** The store
  and resize costs are over this plan's +5% line, so they were escalated, not absorbed. The parse cost is under it
  (over +2%, which needs an explanation) and was put to him as well, because it is on the read path. He had the
  store and parse figures in front of him for this ruling, and accepted the resize figure separately (`R270.12`):
  - **+14.1% to store**: 555,162 instructions for 251 rows, paid each time a row is stored, off the read and draw
    paths; at most about 0.14 s, or 0.7 s on a weak machine, for a minute of paced output (derived).
  - **+2.4% to parse, on the read path**: about 3,300 instructions a row, or about 1.4 s of a minute of parsing
    without a break.
  - **+11.0% to resize** (`R270.12`): 1,189,323 instructions for 301 rows; about 4 ms, or 20 ms on a weak machine,
    for 10,000 rows (derived).
- **`R270.11` — `R270.6` covers more than the test file:** also the construction in `flatten.rs`, and any other
  direct one the compiler finds when `main` is merged.
- **`R270.12` (maintainer) — the +11.0% resize cost is accepted.** Recorded with the others under `R270.10`.
- **`R270.13` — the shared limit is named `MAX_URL_BYTES`,** because it covers declared links as well as detected
  ones.
- **`R270.14` — the control for merging `main` into a task branch** is accepted as written under "Task 270 merge with
  Task 268".

### Task 270: links in scrollback

A block's rows name their links by number, and the block holds the links beside the compressed rows. Once the
rows are gone, a link that nothing but the block holds is compressed too; one that something else holds
(another block, a row, the format in use) stays the shared allocation. **So a link's text exists once,
however the rows are cut into blocks.** The choice is made once, when the block is built. Two simpler designs were built and replaced:

1. **Each link written once in each block.** The final review showed that a program which pauses after every
   line gets a block for every line, so the text was still multiplied: 32.5 MB held for 682 KB sent.
2. **Links always shared, never compressed.** Bounded, but 10,000 rows of `ls --hyperlink` settled at 60 MB
   instead of 9, and 100,000 at 547 instead of 28.

### Task 270 measurements

Unfixed code, 300 by 120, one 1 MB link, a style change in every cell. The counts are exact: the first draw
makes **36,000 hash calls and hashes 36.0 GB**; each scroll hashes 35.7 GB.

**The hash counts are of bytes, not time.** They come from an instrumented copy of the unfixed code.

#### Memory

Peak resident size in MB of a headless emulator, one link, a style change in every cell, 24 rows visible.
Every run had a hard address-space limit (`ulimit -v`): 2,500 MB, or 4,000 MB for the 100,000-row runs.
"Unfixed" is `origin/main` at `15144e1b`; Task 268's branch gives the same numbers.

| Columns | Rows   | Link bytes | Sent    | Resize, unfixed      | Resize, fixed |
| ------- | ------ | ---------- | ------- | -------------------- | ------------- |
| 80      | 250    | 8,192      | 115 KB  | 295                  | not run       |
| 80      | 500    | 8,192      | 223 KB  | 474                  | not run       |
| 80      | 1,000  | 8,192      | 439 KB  | **794**              | **15**        |
| 80      | 300    | 16,384     | 145 KB  | 679                  | 10 (no link)  |
| 80      | 10,000 | 8,192      | 4.3 MB  | **allocation fails** | 91            |
| 300     | 10,000 | 8,192      | 16.1 MB | not run              | 292           |

- **Paused output**, 80 columns, link text that does not compress, stored after every line. Bytes held by
  the blocks, then by the links they share:

  | Case                              | Sent      | Unfixed         | Fixed                 |
  | --------------------------------- | --------- | --------------- | --------------------- |
  | one link, 1,000 short lines       | 10,878    | 7,556,646       | 52,305 + 7,871        |
  | 79 links in vertical stripes, 500 | 6,577,428 | 313,140,100     | 1,042,500 + 6,224,008 |

- **Links that differ on every name** (`ls --hyperlink`, eight a row) settle at 9 MB for 10,000 rows and 32
  for 100,000, against 9 and 28 on `main`.
- **A resize is not needed.** For the 1,000-row case, storing the rows peaks at 176 MB, scrolling back at
  334 MB and searching at 495 MB; fixed: 15, 10 and 11 MB.
- **Extrapolated, not run:** at 655 KB a row (80 runs of 8,192 bytes), 10,000 rows need about 6.6 GB at 80
  columns and 24.6 GB at 300. The 80-column run was made and died at the 2,500 MB limit.

**`scrollback.limit` is not a practical mitigation.** Unfixed, 80 columns, resize peak:

| Limit  | Link bytes | Peak MB |
| ------ | ---------- | ------- |
| 1      | 1,000,000  | 160     |
| 100    | 100,000    | 1,537   |
| 100    | 8,192      | 134     |
| 1,000  | 8,192      | 809     |
| 10,000 | 1,000      | 941     |

Memory follows limit times link length, and the unfixed code takes links of up to 1 MB, so only a limit of a
few rows bounds it. A changed limit reaches new panes only: it is read where a pane is spawned and nowhere
else.

**The `limit` text in `config_example.toml` stays true.** Fixed, 100,000 rows settle at 21 MB for ordinary
colored text and 22 MB with a long link. A resize takes both to 849 MB until the idle pass has run;
unfixed code does the same for ordinary text (849).

#### Cost

Instructions (Callgrind, so machine load does not matter), release build, 124 by 50. "Parse", "store" and
"resize" cover 300 rows; "snapshot" and "shape" cover 20 one-line scrolls. `ls` is eight links of 60 bytes a
row, all different, as `ls --hyperlink` prints; "long" is one 8,000-byte link under a style change in every
cell; "two" is two such links in alternate cells.

| Text  | Operation | `main`      | Fixed      | Change |
| ----- | --------- | ----------- | ---------- | ------ |
| plain | parse     | 21,714,548  | 21,714,550 | 0.0%   |
| plain | store     | 2,380,420   | 1,763,062  | -25.9% |
| plain | resize    | 10,944,712  | 11,084,517 | +1.3%  |
| plain | snapshot  | 6,890,904   | 6,814,476  | -1.1%  |
| plain | shape     | 5,554,183   | 5,509,184  | -0.8%  |
| `ls`  | parse     | 41,035,602  | 42,036,490 | +2.4%  |
| `ls`  | store     | 3,933,240   | 4,488,402  | +14.1% |
| `ls`  | resize    | 10,824,421  | 12,013,744 | +11.0% |
| `ls`  | snapshot  | 5,644,058   | 5,616,439  | -0.5%  |
| `ls`  | shape     | 36,906,422  | 36,694,073 | -0.6%  |
| long  | store     | 291,300,436 | 9,842,257  | -97%   |
| long  | resize    | 272,602,092 | 20,089,375 | -93%   |
| long  | shape     | 380,150,491 | 18,731,891 | -95%   |
| two   | snapshot  | 149,246,648 | 33,325,683 | -78%   |
| two   | shape     | 396,695,709 | 19,182,596 | -95%   |

- Gate: 15%. **`ls` store is the nearest to it, at +14.1%**: two LZ4 passes instead of one. It runs in the idle
  pass, not while output is read or drawn. The first design failed the gate (+52%), and so did this one at
  first (+28%); borrowing the rows instead of cloning them paid for it, which is also why plain text is
  cheaper than on `main`. `Cell` (64 bytes) and `Row` (128) are unchanged; `Url` grows by 8 bytes a link.
- Task 268's branch does not change the "long" and "two" costs (two, snapshot: 151,439,173), so both fixes
  are needed. It reads the text of an equal pair of links less often; this one never reads that of a
  different pair.
- **What is left:** equal links sent separately are still compared by their text. Two identical 8 KB links in
  alternate cells at 300 by 120 cost 18,000 comparisons, about 147 MB read, in one full snapshot, and 387
  after a one-cell change. The cap bounds it; `R270.2` accepts it.

#### What the added cost means in use

The `ls` text has eight different 60-byte links a row. **Added per row: about 3,300 instructions to parse, 2,200
to store and 4,000 to resize.** The benchmark parses 300 rows and stores 251.

- **A row pays the store cost each time it is stored, not each time the idle pass runs.** It is stored again
  only if something unpacked it: a width change or a search (up to the whole scrollback), or scrolling back (the
  blocks shown, up to 256 rows each). The pass needs a 100 ms gap, so rows that leave the scrollback during
  continuous output never pay.
- **Parsing (+2.4%) is on the read path and matters more.** If parsing kept a core busy for a minute, about
  1.4 s of it would be the added cost.
- **Derived times, not measured.** Both rates are assumptions: 10 billion instructions a second on the
  development machine, 2 billion on a weak one (the 5x in the `pty.rs` comments). Storing 10,000 rows adds
  about 2 ms or 11 ms, and resizing them 4 ms or 20 ms, if cost grows with rows. The pass handles at most 1,024
  rows per 100 ms, so a minute of paced output adds at most about 0.14 s or 0.7 s of storing. The cost of
  very small blocks was not measured.
- **Proposal, for the maintainer to decide:** record one project-wide basis for turning instructions into time,
  since several tasks have each derived one from the 5x in that comment. It should give an instructions-per-second
  figure measured on a named machine; the 10 billion above is a guess, and so is the 5x.

#### Break checks

Eleven, made in a copy, each after a passing control, all recompiled, none a compile error. Every one fails a
test: hashing the text; comparing the text first; trusting the digest alone; a fixed digest key; copying a
link's text into a block; copying it for each run when decoding; a wrong link number; packing links that are
shared; never packing; no URI cap; no `id` cap. A wrong number and a fixed key passed at first, and
tests were added for both.

#### Fuzzing

The scrollback format changed, so fuzzing was considered. `compact_row` decodes rows against a list of two
links and round-trips what it decodes; a new seed names one link from two runs. `terminal_state` runs the idle
pass; a new seed puts a finished link and one still in use into scrollback, then stops scrolling so that the pass
compresses them. A probe confirmed that it packs the first and shares the second. Bounds on
memory and work are tests that count (`link_work_tests.rs`), not a fuzz oracle; an oracle belongs to Task 269.

### Task 270 final review

Two rounds, no blocking defect. All findings are fixed or answered here:

- **First round (R1–R11).** R1, text multiplied by paused output: fixed by the design above. R2 and R8, what an
  over-long sequence does: documented and tested. R3, fuzz seeds: above. R4, roadmap rows: already on `main`. R5,
  equal links compared by text: accepted, above. R6 and R7, missing tests: added. R9 and R10, comments and an
  odd encoding: fixed. R11, advisory ids: in the changelog entry.
- **Second round (S1–S7).** S1, the new `terminal_state` seed never reached packing: rewritten and confirmed with a
  probe. S2 to S4, untested `id` of a packed link, memory accounting and second packing: tests added. S5 to S7,
  wording here, in the code and in `B.137`: fixed.

### Task 270 disclosure

**The hashing fault was largely public before its advisory was published, through ordinary planning text.** The
roadmap on `main` named the area (OSC 8 hashing and comparison, unbounded work on untrusted output) and said that
advisories existed. Task 268's plan section, public with its pull request, gave the cause, the effect and that
declared links reach it. For the memory fault only the area was public. This was noticed only when this branch was
ready to be opened.

For the next security task: roadmap rows, plan sections, changelog fragments, commit messages and pull request
text are all publication. Decide when to disclose before the first of them is pushed, and search what is already
public before opening a pull request.

### Task 270 merge with Task 268

The merge of `main` (`3544f9ca`) did not compile, and its CI run failed: `url_work_tests.rs:27`, "cannot construct
`Url` with struct literal syntax due to private fields". This branch had given `Url` a private field; Task 268 had
added a test that builds one directly. Git reported no conflict in that file. The break was predicted (`R270.6`) and
its fix agreed for after the merge, so the merge commit could not pass by itself.

For the next merge of `main` into a task branch (`R270.14`): run `cargo check --workspace --all-targets --all-features
--keep-going` before pushing it (this error was only in test code), and if a fix is already agreed for after the
merge, do not push until it is committed. The shared `parallel-work-isolation` skill is outside this repository; the
orchestrator will propose the control there.

### Task 270 cleanup entries

- **270.C1 — one limit for detected and declared links.** `MAX_DECLARED_URL_BYTES` (here) and
  `MAX_DETECTED_URL_BYTES` (Task 268) are the same number for the same reason. Move one constant to
  `freminal-common`. Scheduled: whichever of the two tasks merges second (`268.C2` is the same entry).
  _Status:_ fixed here. Both now use `MAX_URL_BYTES`, in `freminal-common`'s `url.rs` (`R270.13`). Both limits counted
  the URL's bytes and allowed exactly 8,192, so nothing changes in behavior; each task's limit tests still pass.
- **270.C2 — writing a link's `id` or `url` would leave its digest stale.** Link equality would then be wrong.
  Every use today is a read. _Scheduled:_ `FUTURE_PLANS.md` B.137 (`R270.7`).

### Task 270 hands-on steps

1. Run the command below, then scroll up and down and resize the window.

   ```sh
   python3 -c 'l="a"*1000000; print("\x1b]8;;http://"+l+"\x1b\\"+"".join(f"\x1b[3{i%7+1}mx" for i in range(36000))+"\x1b[0m\x1b]8;;\x1b\\")'
   ```

   Expect colored text with no link, and no pause. On `main` every window freezes for seconds at each
   scroll. **On `main` do not leave it running or resize it: it can use all memory.**
2. Run it again with `1000000` changed to `8000`. Expect the text to be a link (hover it), and scrolling and
   resizing to stay smooth. `main` is slower here but may not visibly fail; its memory use grows.

---

## Task 271 — Line Feed With Left/Right Margins

**New, 2026-12-30, found by Task 269's read-only audit.** With left/right margins (DECLRMM) set, a line feed at the
bottom of the scroll region copies every cell between the margins. The copy runs on the pane's own PTY thread, which
reads no keys until its batch of output is finished, so a flood of line feeds stops that pane, Ctrl-C included.

**The cost.** It is linear in the number of line feeds, but **O(H × W) for each one**, for a region of H rows and W
columns between the margins. An ordinary line feed pushes one row, and a full-width scroll of a region swaps whole
rows. Measured before the fix at 300x120: 0.57 ms for each line feed with margins 11 to 290; see
"Task 271 measurements".

### Task 271 activation pass

- **The path.** `Buffer::handle_lf` (`lines.rs`) reaches `scroll_slice_up_columns` (`scroll.rs`) on both screens. SU,
  SD, RI, IL, DL and an autowrap at the bottom margin share that code, so they gain from the same fix.
- **The work.** `copy_margin_columns` clones each cell (64 bytes, and a reference count when it has a link) into a new
  `Vec` for each row, then stores the cells one by one and works out the block mark for each.
- **The other steps are cheap without images, blocks or wraps.** `delete_overwritten_placements` returns at once when
  the screen holds no sixel or iTerm2 image, and `scroll_placements` when it holds no image.
  `erase_blocks_torn_by_scroll` reads one mark a row, and `last_wrap_column` takes constant time.
  `raised_block_marks` always allocates two `Vec`s.
- **The batch.** Up to 65 reads of 4,096 bytes are applied before anything is published or a key is read
  (`drain_pty_reads` in `freminal/src/gui/pty.rs`). Nothing limits how long a batch may take.
- **Dependencies.** Task 213 added the gate: 213.3 (`038e98f0`) and 213.4 (`6a8d0a61`), with 142.4 (`341b816a`), which
  excludes partial margins from `region_adjoins_scrollback`. The expensive copy came from 195.C10 (`d029713b`) and
  207.8 (`2956e487`). The roadmap's "Task 213" is right but incomplete.

### Task 271 rulings

All from the orchestrator, 2026-12-30.

- **`R271.1`** — not a security advisory, because the fault stays in one pane and each batch is bounded. Evidence that
  it reaches another pane or window reopens this.
- **`R271.2`** — the audit's "linear, not quadratic" is replaced by the wording above.
- **`R271.3`** — the benchmark comes first, and the fix is judged on it.
- **`R271.4`** — this section is written by the task's lead.
- **`R271.5`** — the dependency is restated as above.
- **`R271.6`** — no correctness is given up for speed. Every existing test stays as it is.

### Task 271 subtasks

Strictly in order, one commit each.

#### 271.1 — Benchmark a line feed between partial margins

- _Done:_ `814feeb5`.
- _Scope:_ `freminal-buffer/benches/buffer_row_bench.rs`.
- _What:_ in `bench_region_scroll_declrmm`, four IDs that each time `REGION_OPS` line feeds at the bottom margin of the
  300x120 fixture: `lf_wide` (margins 11 to 290), `lf_half` (margins 1 to 150), and `alt_lf_wide` and `alt_lf_half`,
  the same on the alternate screen. Half the screen is what a side-by-side split uses.
- _Deliverable:_ the four IDs. The existing IDs keep their names and what they measure.
- _Verification:_ the group runs; `cargo xtask test`; clippy.
- _Prohibitions:_ no change outside the benchmark.

#### 271.2 — Measure before the fix

- _Done:_ see "Task 271 measurements".
- _Scope:_ this section. No probe is committed.
- _What:_ the four new IDs and the six existing ones, a flood of line feeds through the real consumer thread, and
  whether a second pane still answers while the first is busy.
- _Deliverable:_ "Task 271 measurements", with the machine named.
- _Stop:_ a second pane that is held up goes to the orchestrator at once (`R271.1`).

#### 271.3 — Move the cells between the margins instead of copying them

- _Done:_ `89360fbb`.
- _Scope:_ `freminal-buffer/src/buffer/scroll.rs`, a new test file `margin_scroll_move_tests.rs` beside it, its `mod`
  line in `buffer/mod.rs`, and two new methods in `freminal-buffer/src/row.rs`.
- _What:_ `Row::swap_columns(&mut self, other: &mut Self, cols: Range<usize>)` exchanges the stored cells of `cols`
  between two rows and nothing else of either row. Both rows are first padded with default blanks to the end of `cols`,
  as `copy_margin_columns` pads. It exchanges whichever is fewer: the cells inside `cols`, or the two whole cell vectors
  followed by the cells outside `cols`. `Row::blank_columns(&mut self, cols: Range<usize>, tag: &FormatTag)` pads the
  same way and stores blanks. `scroll_slice_up_columns` and `scroll_slice_down_columns` move all wrap records first, in
  today's order, then swap each row with the row `n` away, then blank the `n` rows left over. The edge row still goes
  through `erase_cells_at`. `raised_block_marks` returns early when no row of the region holds a block.
  `copy_margin_columns` goes away.
- _Deliverable:_ the change, and a test that runs random scrolls beside a plain copy of the old cell-by-cell method and
  compares every field of every row.
- _Verification:_ `cargo xtask test`, clippy, `cargo machete`; each new test shown to fail when the code is broken.
- _Prohibitions:_ no change to `Cell`, to the fields of `Row`, or to an existing test.

#### 271.4 — Measure after, changelog, fuzz decision

- _Done:_ see "Task 271 measurements".
- _Scope:_ this section, `Documents/MASTER_PLAN.md` (this task's rows) and `changelog.d/`.
- _What:_ the same measurements, Callgrind on the benchmarks that share the changed code, the changelog fragment, and
  which fuzz target reaches the change.
- _Verification:_ `cargo xtask changelog check` and the suite.

### Task 271 measurements

On an AMD Ryzen 9 9950X (32 threads), Linux 7.4.0, 300x120, 2026-12-30.

**The benchmark**, `bench_region_scroll_declrmm`, middle estimates of three alternating passes. The `lf` rows are 100
line feeds; the others are one control sequence.

| ID                       | Before          | After           | Times less |
| ------------------------ | --------------- | --------------- | ---------- |
| `lf_wide`, `alt_lf_wide` | 46.3 to 47.2 ms | 0.51 to 0.52 ms | 89 to 92   |
| `lf_half`, `alt_lf_half` | 25.0 to 25.5 ms | 2.16 to 2.20 ms | 11 to 12   |
| `su_n1`, `sd_n1`         | 467 to 482 µs   | 6.0 to 7.0 µs   | 68 to 78   |
| `su_n10`, `sd_n10`       | 461 to 473 µs   | 8.6 to 9.7 µs   | 48 to 55   |
| `su_n120`, `sd_n120`     | 385 to 479 µs   | 39 to 40 µs     | 10 to 12   |

**One full batch through the real consumer thread** (65 reads of 4,096 line feeds, 266,240 in all), with Ctrl-C sent
while it ran. The probe is not committed. One run each.

| Margins   | Ctrl-C waited, before | After  | For each line feed, before | After   |
| --------- | --------------------- | ------ | -------------------------- | ------- |
| 11 to 290 | 151 s                 | 1.4 s  | 567 µs                     | 5.1 µs  |
| 1 to 150  | 66.6 s                | 5.7 s  | 250 µs                     | 21.5 µs |
| None      | 5 ms                  | 5 ms   | 19 ns                      | 19 ns   |

- **The audit's 0.5 to 0.6 ms for each line feed was right** for wide margins.
- **Half the screen is now the worst case**, because the cost follows whichever is fewer, the cells inside the margins
  or those outside. See `271.C1` for the seconds that remain.
- **Text sizing blocks (OSC 66) add to it.** With one block on each row, outside the margins, a line feed takes 31.5 µs
  at half width and 23.2 µs at 11 to 290 (timed by the reviewer over 4,000 line feeds), because `raised_block_marks`
  reads every margin cell of a marked row. A full batch at half width would then take about 8.4 s (derived).
- **The stall stays in one pane (`R271.1` stands).** A second consumer thread answered queries throughout. Before the
  fix its median reply took 0.03 ms (wide) and 0.01 ms (half) while the first was busy, no worse than idle. The slowest
  was 52 ms, on a machine busy with other work; after the fix, on a quiet one, 0.07 ms. The probe has no window. That
  the GUI does not wait on a pane's thread was read in the code, not measured.

**Callgrind on the code around it**, start-up subtracted: `bench_wide_line_edits` -3.7%; the full-width region scrolls,
line feeds, soft wrap, inserts, flatten, erase, eviction and compaction all within 0.1%. `flood_pipeline` read 143.7 to
145.1 million instructions before and 143.3 to 148.2 million after, over three runs each: +1.3% on the averages, but
the ranges overlap, so no change is shown. `Cell` and `Row` keep their sizes.

**Fuzzing.** `multicell_ops` already reaches the change: it sets left and right margins, sends line feeds and line moves
on both screens, and checks that wide glyphs and blocks stay whole, that marks cover their cells and that a changed row
is redrawn. Five minutes on the new code (123,618 inputs) found nothing. No new target or seed.

### Task 271 cleanup entries

- **`271.C1` — a batch of output has no time limit.** _Found:_ 271.2. _Impact:_ a flood of line feeds with margins at
  half of a 300x120 screen still holds Ctrl-C and that pane's updates for 5.7 s for each batch, and about 8.4 s
  (derived) with a text sizing block on each row. Any other control
  that is slow for its size does the same. _Scope:_ `drain_pty_reads` and the consumer loop in `freminal/src/gui/pty.rs`.
  _Approach:_ stop taking reads once a batch has run for a set time, then publish and read keys. The time is checked
  between reads, so a batch can overrun by one read (4,096 line feeds, 88 ms here). _Verification:_ the
  probe above as a test that counts reads for each batch with a clock the test controls, and the flood benchmarks
  unchanged. _Status:_ outside this task's scope. It is
  **Task 274**, in v0.14.0 (`R274.1`).

### Task 271 final review

Nothing blocking. The reviewer also ran the old and new emulator side by side for 60,000 random sessions with no
difference. Each finding and what was done:

- **R1** — "at most" was wrong once rows hold text sizing blocks: the changelog, the measurements and `271.C1` corrected.
- **R2** — `Row::put_cell` had only test callers left, and a comment beside it was out of date: both fixed.
- **R3** — the comparison test left out placements and row width: added.
- **R4** and **R5** — two of its counters were swapped for a scroll down, and two did not say what they show: fixed.
- **R6** — `Row::swap_columns` did not say that both rows have the same width: stated, and checked in debug builds.
- **R7** — Task 142 was missing from the dependencies: added.
- **R8** — two helpers used a different spelling of the same visibility: made the same.

### Task 271 comparison test: what it shows about links

Every link the test generated had the same address, so a link moved to the wrong cell looked right. Each linked cell now
has its own address, naming the row and column it starts on, and the test counts the columns where two rows exchange one
link for another. It still passes in both directions, on the code merged with Task 270.

**Shown by breaking it.** `Row::swap_columns` was broken on purpose, only between cells that both held a link, and put
back afterwards:

| Break                                               | Test before         | Test now           |
| --------------------------------------------------- | ------------------- | ------------------ |
| The link stays on its row while the character moves | Passed, up and down | Fails, up and down |
| The link moves one column along, on both rows       | Passed, up and down | Fails, up and down |

The first try at the second break changed only the upper row. The test caught it scrolling up but not down, where the
upper row's exchanged cells are written over or blanked, so nothing wrong was left to find.

**Limits, recorded and not fixed:**

- The test compares **stored rows** and placements, not flattened output or compressed scrollback. It does not exercise
  Task 270's `flatten.rs` or `compressed_block.rs`.
- **The fuzz run on the merged code is not evidence about links.** `multicell_ops` checks flattening and compression
  after margin scrolls and found nothing in 27,343 inputs, but no operation that creates a link was found in it.

---

## Task 273 — A Held-Writer Recording Test Can Hang on macOS

**In progress.** Branch `task-273/recording-stop-hang`. Found on 2026-12-30: CI on #773, which changed one
dependency line of `Cargo.toml`, stopped `stopping_with_a_full_queue_writes_the_last_layout_of_every_window` after 120 s on
`macos-latest` (run `52854694622`, job `163620977349`). It passed in #770's macOS run, whose
recording code is the same.

**Placed in v0.14.0 by the orchestrator, not the maintainer.** The test merged with Task 259 the same day and has not
shipped. The maintainer may move it.

**What may be claimed.** This is a real hazard, it reproduces every time when the outcome is forced, and it is the only
wait found in the test that can last that long. **It is not proved to be what happened in that CI run:** the log does not
say where the test was stuck. Do not write "this was the CI failure" in a commit, the pull request or here.

**This task does not fix `FUTURE_PLANS.md` B.130, and is no evidence about it.** B.130 is the fault a user can meet: with
a stuck disk, stopping a recording freezes the GUI with no limit. It is still open.

### Task 273 rulings

- **`R273.1` — it is a test-harness fault. The orchestrator's first theory was wrong.** The theory was a deadlock in
  the stop: that thread scheduling could let the writer go too late, so that a stop with a full queue waited for ever,
  in production too. It came from a sibling test's comment and the timeout. The code refutes it, not the passing runs:
  `stop_recording` takes the handle from the panes before it waits for anything, on the same thread, and its wait for
  room ends after 500 ms. The full argument is under "Why the stop itself cannot deadlock".
- **`R273.2` — 273.2 goes ahead**, as a test-only change. Running the tests on Windows is a bonus, not the reason.
- **`R273.3` — `273.C1` is in scope.** Failing at a deadline is weaker than not being able to lose the wakeup.

### Task 273 findings

- **The fault is in the test harness, not in the stop.** The six `endings` tests hold the writer back with a named
  pipe, and a reader thread collects the file with `read_to_end`, which returns only when the pipe reports its end.
  The test then joins that thread with no limit.
- **macOS can lose that end.** This is read from Apple's published XNU source, not run on a Mac:
  - a named pipe there is a pair of Unix sockets (`fifo_open`);
  - a read that finds nothing checks for the end, then calls `uipc_rcvd`, which can release the socket's lock to take
    two locks in address order (`unp_get_locks_in_order`);
  - after that it checks again for data but not for the end (`so_should_wait`), and sleeps;
  - if the last writer closes while the lock is free, the wakeup finds nobody asleep, and no other one comes.
  - PX4-Autopilot #30419 reports the same loss on Unix sockets: 16 hangs in 5 million calls on macOS, none on Linux.
- **The tests probably meet that moment more often than chance would.** This is reasoning, not a measurement: the
  writer writes the footer and closes the file at once, while the footer has just woken the reader to read again.
- **Reproduced on Linux by forcing that one outcome.** A preloaded `read` never returns when `held.fifo` ends. The test
  binary is unchanged. Ten runs of each of the six tests:

  | End of the pipe | Passed | Hung |
  | --------------- | ------ | ---- |
  | Delivered       | 60     | 0    |
  | Lost            | 0      | 60   |

  In the hung test named above no writer thread is left, `stop_recording` has returned, and the test thread is in
  `HeldWriter::ending`, joining the reader. Without the shim the six tests passed 200 times each on Linux, on 32 cores
  with a load average of about 20.

### Why the stop itself cannot deadlock

The suspicion was that the writer could be let go too late, leaving the stop waiting for ever. Read from the code:

- `stop_recording` takes the handle out of the swap before it waits for anything, so the order the sibling test
  describes is fixed by one thread and no scheduling can reverse it.
- The wait for room is `send_deadline`, with 500 ms for all windows together. In tests it is an
  hour, unless a test sets less.
- The writer never waits for the GUI. It waits only for its file and its channels, and it empties the queue whenever
  its file accepts data.
- The join needs every handle to be gone. The panes' threads hold one for a single `emit`, which never blocks. The GUI
  holds one while it draws a pane, and a stop runs after that, at the end of the pass.

**One wait without a limit remains, and it is known:** if the file itself blocks, as on a dead network folder, the join
freezes the GUI. That is `FUTURE_PLANS.md` B.130 (`259.C12`). It does not depend on timing and is not this fault.

### Task 273 subtasks

#### 273.1 — Find the cause

_Scope:_ read-only, with a reproduction outside the tracked files. **Done:** the two sections above.

#### 273.2 — Hold the writer without a named pipe

_Scope:_ `freminal-terminal-emulator/src/recording.rs` (its `test-utils` part) and the `endings` module of
`freminal/src/gui/recording.rs`.

_What:_

- Add `start_recording_held(path, metadata, channel_capacity)` beside `start_failing_recording`. It runs the real
  writer thread, through `start_on_sink`, on a real file. Below the usual `BufWriter`, the first write to the file waits
  until the test drops the `WriterHold` it was given.
- `HeldWriter` uses it. The file is complete when the writer thread has been joined, so nothing waits for the end of a
  pipe. The `mkfifo` process, the reader thread, `HEADER_PADDING` and `#[cfg(unix)]` go, so Windows runs the tests too.
- **Changed from the version agreed in `R273.2`,** which kept the bytes in memory. That would have taken the operating
  system's file out of these six tests; see the coverage below.

_Deliverable:_ the six tests with the same assertions; a test that a held writer takes nothing from its queue until let
go and then writes a whole file; a test that the gate waits, on one thread; a test that records to `/dev/null`;
a round trip with a large header.

_Verification:_ the suite below; the shim with the end lost, which must no longer hang any of the six; reversing the order
in `stop_recording` and removing its last layout, which must each still fail a test; 200 runs of the six under load.

_Prohibitions:_ no retry, no `#[ignore]`, no longer timeout, no platform left out, no change to production behavior, no
other file.

_Stop:_ report the files changed and the results. Do not commit or start 273.3.

**Done.** With the end of a pipe forced to be lost, the six tests passed 60 of 60 runs; before, all 60 hung. Each of
these changes fails a test: the gate removed (20 of 20 runs), the last layout not written, the order in
`stop_recording` reversed, and a truncate on `/dev/null`.

**What the six tests no longer cover, against the pipe:**

| Lost with the pipe                              | Covered by                                                 |
| ----------------------------------------------- | ---------------------------------------------------------- |
| Opening a path that is not a regular file       | Nothing else did; the new `/dev/null` test                 |
| A header larger than `BufWriter`'s 8 KiB        | Nothing else did; the new large-header test                |
| A write that blocks inside the operating system | Nothing. The writer waits on a channel just above the file |

The last is accepted. The thread is stuck in the same call from the writer's side, and the code under test, the queue
and the stop, cannot tell the two apart. In return five of the six now read back a `.frec` written straight to
disk, where before the reader thread copied the pipe into one. The sixth, about the order in a stop, never read it.

**The real path from start to file is covered elsewhere too,** and was before this task. `writer_round_trip_events`,
`integration_mixed_event_types` and `layout_events_written_by_the_writer_parse_back` write a real `.frec` with
`start_recording` and parse it back. The other tests in `layout_pass_tests` do the same through the GUI's own toggle.

#### 273.3 — Final review and full verification

_Scope:_ the whole branch, read by a `reviewer`; then `cargo xtask test`, clippy with `-D warnings`, `cargo machete`,
`cargo xtask changelog check` and `cargo xtask check-windows`, which matters because 273.2 brings the tests to Windows.
No changelog entry is owed, because no user can meet this; the pull request needs the `no-changelog` label.

_Deliverable:_ every finding fixed or scheduled. _Prohibitions:_ no push and no merge. _Stop:_ report. Only CI can run
the result on macOS, and one green run there proves little about a fault this rare.

**Done.** The review found nothing blocking, three faults worth fixing and six small ones. All are fixed: a pipe that
`273.C1` had missed, two gaps in what this section said was no longer covered, a test name, and wording here.

### Task 273 cleanup entries

- **`273.C1` — three pane-teardown tests wait for the end of a named pipe too.** _Surface:_ 273.1, by reading
  `freminal-terminal-emulator/src/io/pane_teardown.rs`: the tests for a job that ignores `SIGHUP`, for the foreground
  job, and for the job that keeps writing. _Impact:_ the same loss on macOS would fail them at their own deadline;
  they cannot hang the run. _Fix:_ end each report with a newline and read one line, so that a passing test never needs
  the end. The same goes for `armed`, which a shell reads in the third test; the final review found that one. Data that arrives is checked for again after the lock is retaken. _Verification:_ the shim, pointed at their
  pipes. _Status:_ fixed here (`R273.3`). With the end of the report and `armed` pipes forced to be lost, the three tests
  failed 30 of 30 runs before and passed 30 of 30 after. The foreground job's test no longer sees that the job reports
  only once, nor that it ends after its report. Both depend on the test's own script; the hangup is still proved by the
  trap having run.

---

## Task 274 — A Time Limit for a Batch of Output

**New, 2026-12-30, from `271.C1`.** A pane's PTY thread applies up to 65 reads of 4,096 bytes before it publishes a
snapshot or reads a key, and nothing limits how long that takes. Task 271 made the worst known output far cheaper, but a
flood could still hold Ctrl-C and the pane's updates for many seconds.

### Task 274 activation pass

- **The loop.** `drain_pty_reads` takes the reads, inside the read arm of the `select!` in `spawn_pty_consumer_thread`
  (`freminal/src/gui/pty.rs`). One publish follows each batch.
- **A second cause, found by measuring.** `select!` picks at random among the channels that are ready. While output is
  always waiting, a key loses about half the time, and each loss costs another whole batch. A limit alone leaves that.
- **Task 271's figures were wrong, because they were for one batch.** It gave 5.7 s (measured) and 8.4 s (derived, with a
  text sizing block a row) as the wait that remained. Its probe queued one batch and sent Ctrl-C while it ran, so it could
  not show a key losing its turn to the next batch. With more queued, 12.2 s and 18.2 s were measured here. One full batch
  with blocks takes 8.9 s (137 ms a read), not 8.4 s.
- **18.2 s is a minimum, not the worst case.** That probe queued 130 reads, about 18 s of work, and the key waited for all
  of it. The figure is set by how much output the probe made, not by anything in the code. Before this task nothing in
  the code limited the wait: each turn a key lost cost another batch, for as long as the program kept writing. Long runs
  of lost turns were unlikely, but no number of seconds was the worst it could get.

### Task 274 rulings

- **`R274.1`** (maintainer) — the task ships in v0.14.0: stop a batch after a set time, then publish and read keys.
- **`R274.2`** (task lead) — the limit is a time, not a count of bytes or of work. 4,096 bytes take from under 0.1 ms to
  137 ms, so a byte limit safe for the worst case publishes after every read of ordinary output (81% of the time spent
  publishing, below). A count of work would need a counter in every slow operation, and one that lacked it would escape.
  A limit in time catches them all. The usual objection to a clock is that it cannot be tested, so the clock is passed in.
- **`R274.3`** (task lead) — 16 ms, from the measurements. 8 and 16 ms behave the same here for all output measured, and
  so does 33 ms for ordinary output. 33 ms doubles the key wait where one read costs about 22 ms.
- **`R274.4`** (task lead) — after a batch, one waiting input event is served before the loop waits on all its channels
  again. One event (or a run of resizes and the event that ends it), so that input cannot starve output or the
  child's exit.

### Task 274 subtasks

#### 274.1 — Measure what a limit costs and buys

- _Done:_ see "Task 274 measurements". No probe is committed.
- _Scope:_ this section.

#### 274.2 — Limit the batch and serve waiting input after it

- _Done:_ in the commit `fix: 274.2`.
- _Scope:_ `freminal/src/gui/pty.rs` and a new module `freminal/src/gui/pty/read_batch.rs`.
- _What:_ `drain_pty_reads` checks the time before it takes each further read. The loop serves one waiting input event
  after each batch. `spawn_pty_consumer_thread` takes the limit, so a test can set it.
- _Verification:_ fake-clock unit tests, and tests through the real consumer thread with limits of zero, one nanosecond
  and none. No outcome depends on how fast the machine is.

#### 274.3 — Changelog and this section

- _Done:_ the changelog entry is in the commit with the code. The correction below followed once
  Task 271 was merged in.
- _Scope:_ `changelog.d/`, this section and `Documents/MASTER_PLAN.md`.

**Correction to Task 271's changelog entry**, `changelog.d/margin-scroll-stall.toml`. It said "In the same test the
longest wait is now about six seconds". That was the 5.7 s from a test that queued only one batch, so it was wrong when
written. 18.2 s would be wrong for a user too: this task ships in the same release and brings that wait to 188 ms. The
entry now says "Together with the change to how keys are handled during heavy output, the longest wait measured in such a
flood is now about 0.2 seconds."

### Task 274 limits

- **One slow read can overrun the 16 ms.** The time is checked before a read is taken, never during one. The slowest read
  measured takes 137 ms, and a key that arrives as it starts waits for all of it.
- **No test pins the production limit.** The tests pass their own. That the production call passes
  `READ_BATCH_TIME_LIMIT`, and that it is 16 ms, is checked only by reading.
- **Output already queued is still drawn after Ctrl-C** (`B.141`), and **output left when a program ends is applied in one
  go** (Task 275).

### Task 274 measurements

On an AMD Ryzen 9 9950X (32 threads), Linux 7.4.0, 2026-12-30, on `main` plus Task 271 (`c43e5802`), through the real
consumer thread with no window. CPU pressure was under 2% as each before-and-after run started. The machine had other
work on it, so single outliers are likely load. A run made under heavy load was thrown away.
The reviewer of this task ran 48 busy loops for a load test at some point between 19:47 and 19:59. No figure here was
taken then: the probe runs ended at 19:46:34, before the review began, and the flood gates ran from 20:03.

**Which limit** (batch limit only, without `R274.4`). One full batch of ordinary output takes 5 to 7 ms here, so a limit of
8 ms or more does not cut it. The last two columns are the median and longest key wait for line feeds at 300x120.

| Limit            | Redraws, 300x120 | Time spent publishing | Margins 1 to 150     | Margins 11 to 290  |
| ---------------- | ---------------- | --------------------- | -------------------- | ------------------ |
| One read a batch | 6.4 to 8.3 MB/s  | 81%                   | 88 and 517 ms        | 21 and 212 ms      |
| 1 ms             | 30 to 31 MB/s    | 31 to 32%             | not run              | not run            |
| 2 ms             | 34 to 35 MB/s    | 21 to 23%             | not run              | not run            |
| 4 ms             | 38 MB/s          | 13 to 15%             | not run              | not run            |
| 8 ms             | 40 to 41 MB/s    | 9 to 11%              | 86 and 519 ms        | 23 and 215 ms      |
| 16 ms            | 39 to 40 MB/s    | 11 to 13%             | 87 and 529 ms        | 23 and 216 ms      |
| 33 ms            | 39 MB/s          | 12%                   | 88 and 517 ms        | 55 and 449 ms      |
| 100 ms           | 33 to 40 MB/s    | 11 to 15%             | 177 and 1,056 ms     | 102 and 611 ms     |
| None             | 39 to 41 MB/s    | 10 to 11%             | 11,676 ms (two keys) | 2,802 and 2,837 ms |

- **Publishing is the price of a tight limit.** One publish takes 0.01 ms for plain lines, 0.2 to 0.3 ms for redraws at
  200x50 and 0.5 to 0.8 ms at 300x120. At 16 ms the count of publishes for ordinary output does not change here.
- **On a slower machine** the same limit cuts more often. By scaling (derived, not run), 16 ms on a machine four times
  slower acts like 4 ms here: about 5% less throughput for redraws at 300x120, and less for ordinary text.
- **Why not 8 or 33 ms.** On that slower machine 8 ms scales to the 2 ms row, about 15% slower. 33 ms scales to the
  8 ms row and would be about 5% faster than 16 ms, but it doubles the key wait for output such as margins 11 to 290.

**Before and after**, the shipped code with 16 ms, two alternating passes. The wait is the worst of both.
The line-feed rows give the total time of each pass instead of a rate. Their waits before the change are limited by how
much output the probe made, so they are minimums.

| Output                                  | Longest key wait, before | After  | Throughput, before | After           |
| --------------------------------------- | ------------------------ | ------ | ------------------ | --------------- |
| Plain lines, 200x50                     | 41 ms                    | 14 ms  | 49 to 51 MB/s      | 50 to 51 MB/s   |
| Coloured log lines, 200x50              | 56 ms                    | 5 ms   | 51 to 53 MB/s      | 52 to 53 MB/s   |
| Full-screen colour redraws, 200x50      | 45 ms                    | 13 ms  | 46 to 47 MB/s      | 43 to 45 MB/s   |
| Full-screen colour redraws, 300x120     | 56 ms                    | 20 ms  | 41 MB/s            | 35 to 41 MB/s   |
| Line feeds, margins 11 to 290           | 2.8 s                    | 76 ms  | 11.3 and 11.5 s    | 12.8 and 11.4 s |
| Line feeds, margins 1 to 150            | 12.2 s                   | 140 ms | 20.1 and 18.0 s    | 18.3 and 17.8 s |
| The same with a text sizing block a row | 18.2 s                   | 188 ms | 18.2 and 18.1 s    | 18.1 and 18.3 s |

- **`R274.4` is what helps ordinary output.** The limit does not fire there; serving input after each batch does it.
- **Redraws.** Eight more passes put the new build 0.9% (fastest runs) to 2.4% (medians) slower at 200x50, and 0.7% to 1.5%
  at 300x120. With the limit off it was still 0.6% to 1.8% slower, so the limit accounts for under 1%. The rest was not
  traced. Both probe builds read the clock before each further read; the new one adds one check of the input channel a
  batch. `main` reads no clock; the flood gates compare with it.
- **The flood gates**, `flood_seq` and `flood_zeros`: a real program, the real reader and this loop, ten alternating
  passes against `main` (`3fd3ae8f`) with CPU pressure under 1%. No change beyond the spread between runs: medians 779 and
  784 ms (+0.6%) for `seq 1 3000000`, 1,013 and 1,016 ms (+0.3%) for 64 MiB of one letter.
- **No Callgrind run:** no buffer or emulator code changed. `Cell` and `Row` are untouched.

**Break-checks**, each restored afterwards:

| Break                                                    | Caught by                                                    |
| -------------------------------------------------------- | ------------------------------------------------------------ |
| The limit is ignored                                     | Fake-clock tests and two consumer-thread tests               |
| The time is checked after a read is taken, so it is lost | The same                                                     |
| Waiting input is not served after a batch                | Two consumer-thread tests                                    |
| The clock passed in never advances                       | Only the consumer-thread test with a limit of one nanosecond |
| All waiting input is served, not one event               | All three consumer-thread tests and a unit test              |

With the third break, the random choice could still pass by luck, about once in 500,000 runs.

**Fuzzing:** none. No parser, buffer or protocol code changed, and no fuzz target runs the consumer thread.

### Task 274 cleanup entries

- **`274.C1` — a pane keeps drawing queued output after Ctrl-C.** _Found:_ 274.1. _Status:_ moved to `FUTURE_PLANS.md`
  as **`B.141`** (orchestrator), which has the detail. The pane updates and takes keys meanwhile.
- **`274.C2` — output left when a program ends is applied in one go.** _Found:_ 274.2, by reading. _Status:_ moved to
  **Task 275** (orchestrator), below.

### Task 274 final review

Nothing blocking, and no fault in the code's behaviour. Each finding and what was done:

- **R1** — "8 to 33 ms behaved the same" was false at margins 11 to 290: the ruling, the table and a comment corrected.
- **R2** — the flood gates had not been run and the plan said nothing covered the loop: run, and corrected.
- **R3** — `274.C1` and `274.C2` had no home: now `B.141` and Task 275.
- **R4** to **R7** — the case against 33 ms, two roundings, the cost of the clock and the spread of the line-feed totals:
  corrected.
- **R8** and **R9** — two comments were not exact: corrected.
- **R10** — this section relies on Task 271, which had to merge first: it has (`a1987678`).

---

## Task 275 — A Pane Freezes When Its Program Ends During a Flood

**In v0.14.0 (`R275.1`, maintainer, 2026-12-30).** From `274.C2`. Reproduced and timed on 2026-12-31.

**The fault.** When a program ends, `drain_after_child_exit` (`freminal/src/gui/pty.rs`) applies every read already queued
in one go, with no time limit, no publish and no input in between. For output that is slow to apply, the pane stands
still until that is done, and only then closes or shows that the program ended. Task 274 does not cover it: its limit is
on the batches of a running program.

**How long.** First calculated from the code (256 queued reads at 90 and 137 ms: 23 and 35 s), then **measured** at 22.3
to 22.7 s and 33.6 s. See "Task 275 reproduction".

**Why it is so today.** On purpose: a held pane must keep its program's last lines, so everything queued is applied. The
one-second limit on output that arrives later (`EXIT_DRAIN_TOTAL`) does not apply to it.

### Task 275 reproduction

A real program under `/bin/sh`, the real reader thread and the production consumer loop, with no window. The program
fills a 300x120 screen, sets the margins, prints line feeds, prints a last line and ends. The probe watched the published
snapshots and kept asking the pane a question (a copy of its text for the search). AMD Ryzen 9 9950X, Linux 7.4.0, on
`main` at `91ddb587`; CPU pressure under 2% as each run started. The probe is not part of the test suite; it is kept in
`assets/profiling/exit-drain/`.

| Output                                                               | Runs | Longest time with no update and no answer |
| -------------------------------------------------------------------- | ---- | ----------------------------------------- |
| Line feeds, margins 11 to 290                                        | 2    | 5.2 s                                     |
| Line feeds, margins 1 to 150                                         | 4    | 22.3 to 22.7 s                            |
| The same, with line breaks as a terminal normally sends them (CR LF) | 1    | 10.0 s                                    |
| Margins 1 to 150 with a text sizing block a row                      | 1    | 33.6 s                                    |
| Plain lines, 20 MB, 200x50                                           | 2    | 2 ms or less                              |

- **Left out, for load:** one run with margins 11 to 290 (12.0 s) and two with blocks (48.4 and 36.3 s). Other work
  started on the machine during those passes. The block figure therefore rests on one quiet run.
- **The queue was full (256 reads) each time it froze,** and 258 to 262 reads were applied in one go. The last line was
  always on screen at the end, with a pane that closes and with one that is held.
- **Ordinary output does not freeze.** The queue is empty by the time the program has ended, so the pane ends by the
  other route, the closed read channel, and never enters this drain.
- **A pane the user closes meanwhile keeps working out of sight:** its thread ran on for 21 s, because the drain never
  looks at its input.

### Task 275 findings

- **A second drain loop is not needed.** `drain_after_child_exit` exists only because the main loop stops being a loop
  once the child has ended. If the end of the child is instead remembered and the main loop goes on, the batches of
  Task 274, the publish after each and the turn for waiting input all apply as they are. Two things are new: how many of
  the reads queued at the exit are still to be applied, and the two waits that follow them (200 ms of silence, one second
  in all). `drain_after_child_exit` then goes, and so does one of the two copies of the code that ends the pane.
- **Input must be handled as for an ended child during the drain.** Otherwise a key pressed then would count as input
  the program received (`ChildInput::Received`), which decides whether a restored session is saved.
- **No wait is shared with Task 273 or `B.130`** (read, not run). The drain waits only on its own read channel and always
  with a limit. Recording from it uses `try_send` and never waits for the disk. It learns of the child's end from
  the thread that waits for the process, not from the end of a pipe.
- **A related fault, `275.C1`,** below.

### Task 275 rulings

- **`R275.1`** (maintainer) — the task ships in v0.14.0.
- **`R275.2`** (orchestrator) — the main loop finishes the drain. There is no second drain loop. **This removes a duplicate
  on purpose:** `drain_after_child_exit` and one of the two copies of the code that ends a pane go away.
- **`R275.3`** (orchestrator) — all output is kept. The drain takes as long as before, but the pane scrolls, takes input and
  can be closed. Dropping the rest would lose it from the scrollback of a held pane, which the user kept open to read it,
  and from a recording.
- **`R275.4`** (orchestrator) — `275.C1` is fixed in this task, in a commit of its own.
- **`R275.5`** (orchestrator) — when the user closes a pane during the drain, the rest of its output may go unrecorded. It
  was recorded before. Closing a running pane already works that way. The changelog must say it in users' terms.
- **`R275.6`** (orchestrator) — four comments in `freminal-terminal-emulator` and one sentence in
  `KITTY_PROTOCOL_REFERENCE.md` said that nothing can hold an ended program's output again. They are corrected here, prose
  only. The cost of the second round (a background job can about double the drain) goes in the changelog too.

**The drain waits only on its own output queue, always with a limit, and recording from it never waits for the disk.** So
this is not `B.130`, and the two must not be merged.

### Task 275 subtasks

In order, one commit each.

#### 275.1 — Reproduce and time the freeze

- _Done:_ `d0c01dac`. See "Task 275 reproduction".

#### 275.2 — End a batch once output is held (`275.C1`)

- _Done:_ `5c819801`.
- _Scope:_ `freminal/src/gui/pty/read_batch.rs`, and the read arm and tests in `freminal/src/gui/pty.rs`.
- _What:_ the `sink` of `drain_pty_reads` returns the emulator's `InputHold` after the read it applied. `Held` ends the
  batch, so no further read is taken off the queue. This is the same question `read_arm_for` asks before each wait.
- _Deliverable:_ the change; a fake-sink test that a hold ends the batch and leaves the rest queued in order; and a
  consumer-thread test with an image-file request, showing that the reads behind it stay on the channel.
- _Verification:_ `cargo xtask test`, clippy, `check-docs`, `cargo machete`; each new test shown to fail with the check
  removed.
- _Prohibitions:_ no change to what is held or for how long; nothing outside the two files.

#### 275.3 — The main loop finishes the output of an ended program

- _Done:_ `8bb72144`, and `fix: 275.3 -- review` for what the review found.
- _Scope:_ `freminal/src/gui/pty.rs` and a new module `freminal/src/gui/pty/exit_drain.rs`.
- _What:_
  - `ExitDrain` holds the exit status, how many of the reads queued at the exit are still to be applied, and the two
    limits that start once those are applied: `EXIT_DRAIN_IDLE` with no read, and `EXIT_DRAIN_TOTAL` in all. It takes
    the time as an argument, so its tests need no real time.
  - The child-exit arm calls `finish_before_pane_ends`, sets `child_life` to `Ended`, replaces `child_exit` by a channel
    that never yields, starts the `ExitDrain` and goes back to the loop. It applies nothing itself.
  - While an `ExitDrain` is active the loop works as before: timed batches, a publish after each, one turn for waiting input.
    Input is handled as for an ended child, so a key does not count as input the program received.
  - The drain is over when the total limit has passed, when the idle limit has passed **and** the queue is empty, or when
    the read channel closes. It is never over while a read queued at the exit is still to be applied.
    (After the review: nor while one that was waiting when those were done is. The two limits start after both rounds.)
  - The pane ends in one place in the loop, for the closed read channel and for the finished drain, with the same steps
    in the same order as today for each `PaneExitPolicy`. (One step moved: a held pane whose read channel closes now
    waits up to 500 ms for the exit status before it finishes held output, not after. The reader has ended by then.)
  - `drain_after_child_exit` goes away.
- _Deliverable:_ the change and the tests under "Verification" below.
- _Verification:_ as 275.2.
- _Prohibitions:_ no read queued at the exit is dropped; no change to the two limits, to `PaneDeath` or to what a held
  pane shows; no `bool` parameter; no new `#[allow]`; nothing outside the scope.

#### 275.4 — Measure again, changelog, review

- _Done:_ measured on 2026-12-31. See "Task 275 measurements".
- _Scope:_ this section, `Documents/MASTER_PLAN.md` (this task's rows) and `changelog.d/`.

**Verification.** The probe above, before and after, for every row. Tests of the real consumer thread with all of its
channels filled before it starts, so that no outcome depends on speed:

- input is served between the reads applied after the program has ended;
- a pane whose input channel closes during the drain ends its thread without applying the rest;
- a key that arrives during the drain is not counted as input the program received;
- every read queued at the exit is applied, for both exit policies, and a held pane shows its last line;
- a snapshot is published for the reads applied after the program has ended;
- output of an ended program is not held after the image-file policy changes.

**Break-checks**, each alone and restored afterwards, over the `freminal` tests:

| Break                                                           | Tests that fail                           |
| --------------------------------------------------------------- | ----------------------------------------- |
| Output that is held does not end a batch                        | 3                                         |
| The whole queue is applied at the exit, as before               | 2: input between the reads; a closed pane |
| Waiting input gets no turn during the drain                     | 3: the two above; a key during the drain  |
| A closed input channel is ignored during the drain              | 1: a closed pane                          |
| Input is handled as for a running program                       | 1: a key during the drain                 |
| The total limit runs from the exit, the queued count is ignored | 4                                         |
| The idle limit ends the drain with a read waiting               | 2                                         |
| The total limit is never reached                                | 6                                         |

- **A closed pane's thread ends** (it ran on for 21 s before). `a_pane_closed_during_the_drain_leaves_the_rest_of_the_output`
  pins it. It fails when the old drain is put back.
- **After the review,** each alone, over the 7,030 `freminal` tests: held output not let go during the drain, 1; no second
  round, 1; a second round that repeats, 1; nothing published during the drain, 1.
- **No Callgrind run.** Only `freminal/src/gui/pty*` changed, and no benchmark builds that loop. The library code that
  `bench_flood_pipeline` counts is untouched, and so are `Cell` and `Row`.
- **Fuzzing:** none. No parser, buffer or protocol code changed, and no fuzz target runs the consumer thread.
- **File transfers (275.2), read and not measured:** only a delta packet that is partly applied holds output. Each one
  already waits for its own step, so ending the batch there adds at most one publish a packet.

**Review.** An independent review found nothing blocking. What it found, and what became of it:

- **A settings change could make an ended program's output be held again** (a stall of over 10 s reproduced). The loop now serves input during
  the drain, so a change of the image-file policy to `ask` made the next request prompt for a dead program. By reading: a
  stall of up to 30 s for each request, and lost output if it came after the queued reads. Fixed: held output is let go at once during the drain. The prompt is taken back in the same
  step as it is raised, so it can show for one frame at most, as when a program ends with a prompt open.
- **The program's very last reads could be lost** (by reading). Only the reads queued at the exit had no time limit; those
  still with the blocked reader shared one second with publishing and input. Fixed: the reads waiting when the first ones
  are done are also applied without a limit, once. This relies on the reader having run meanwhile. It is covered by unit
  tests of `ExitDrain`, not by a test of the thread. **Its cost, accepted:** a background job that keeps printing slow
  output after the program has ended can fill the queue again meanwhile, so the drain can take about twice as long (by
  reading). The pane scrolls and can be closed, and the drain still ends.
- **No test failed when nothing was published during the drain.** Fixed with a test.
- **Smaller ones:** a stale comment, a test that drove its own copy of the loop (removed), the odds in the test comments,
  the changelog's figure, a sentence in `docs/shell-integration.md`, and one in the contract of 275.3. All fixed.

- **Pull request review: the queue and the clock were looked at too early.** Right, and fixed after the measurements. When
  the last read of a round held output, the reads waiting were counted and the limits started before that output was let
  go. Reads that arrived during that time, about 0.1 s for slow output, then had one second in all instead of no limit,
  and those not applied by then were lost. It takes an ended program whose last output in a round asks for an image file
  or the like, after a change to the `ask` policy, and more than a second of slow output behind it. `ExitDrain::finish_batch` now
  holds the order: let go, count, start the limits. Two unit tests pin it, and both fail with the old order. They run that
  function, not the thread.

**Dependencies:** Task 274. **Scope:** Small to Medium.

### Task 275 measurements

**The pane no longer stands still while an ended program's output is applied. The output is not finished any sooner.** That
is by design (`R275.3`: all of it is kept). In the first table, "freeze" is what the task changes; "program end to pane
end" is the time the output takes, and it is about the same before and after.

Each figure is the range over 3 runs per build. "Freeze" is the longest time with no published update. The longest wait for
an answer from the pane was within 1 ms of it in every run.

| Workload                                        | Freeze before      | Freeze after  | Program end to pane end, before | Program end to pane end, after |
| ----------------------------------------------- | ------------------ | ------------- | ------------------------------- | ------------------------------ |
| Line feeds, margins 11 to 290                   | 5.22 to 5.32 s     | 0.031-0.033 s | 5.24 to 5.34 s                  | 5.27 to 5.33 s                 |
| Line feeds, margins 1 to 150                    | 22.39 to 22.48 s   | 0.087-0.096 s | 22.48 to 22.58 s                | 22.08 to 22.29 s               |
| The same, CR LF                                 | 10.81 to 11.13 s   | 0.054-0.058 s | 10.83 to 11.26 s                | 10.39 to 11.03 s               |
| Margins 1 to 150 with a text sizing block a row | 32.96 to 33.27 s   | 0.132-0.134 s | 33.48 to 33.79 s                | 33.25 to 33.45 s               |
| Plain lines, 20 MB, 200x50                      | 1 to 2 ms (2 runs) | 1 to 2 ms     | 1 ms or less                    | 1 ms or less                   |

The last line was on screen at the end of every completed run.

| Check                                                  | Runs per build | Before              | After               |
| ------------------------------------------------------ | -------------- | ------------------- | ------------------- |
| The thread runs on after the user closes the pane      | 3              | 20.4 to 21.0 s      | 0.025 to 0.031 s    |
| Longest step once an image-file prompt ends (`275.C1`) | 3              | 5.45 to 5.55 s      | 0.086 to 0.087 s    |
| Ordinary output, `flood_seq`, median (range)           | 10             | 792 ms (768 to 814) | 783 ms (756 to 804) |
| Ordinary output, `flood_zeros`, median (range)         | 10             | 852 ms (846 to 882) | 848 ms (842 to 856) |

`flood_seq` and `flood_zeros` show no slowdown for ordinary output.

**Why the worst case is 0.13 s and not 16 ms, or zero.** The 16 ms limit of Task 274 is looked at between reads, never
inside one. One read of up to 4 KB of this output takes about 90 to 130 ms to apply and cannot be split, so a batch is then
one read long and the pane updates about 8 to 11 times a second. A shorter limit would change nothing; only applying such
a read faster, or in parts, would.

**Method.** Headless: a real program under `/bin/sh` on a PTY, the real reader thread and the production consumer loop. No
window and no desktop input. The `275.C1` check drives the emulator and the batch code without the thread. The machine is
the one of the reproduction, just restarted and otherwise idle. The two builds alternated, and the one that went first
changed each pass.

- **82 runs:** 30 for the first table, 12 for the two checks with 3 runs per build, 40 for ordinary output. (The first
  report to the orchestrator said 76. That was wrong.)
- **Load average** 1.61 at the start, 2.39 at the end, 1.37 to 2.39 throughout. CPU stall was under 0.1% in the slow runs
  and under 1% in the short ones.
- **Builds:** "before" is `91ddb587` plus the probe. "After" is the code of `23758d12` plus the probe; the tree it was built
  from differed from that commit in comments and documents only.
- **The tables describe `23758d12`, not the code as merged.** One fix came later: `ExitDrain::finish_batch` (see "Review").
  It was not measured again. It changes only what happens when a batch ends with output held, and no program in the tables
  asks for an image file or transfers a file, so none of them holds any. For them the loop does the same steps, in
  another order. The `275.C1` check does not run `ExitDrain` at all.
  The merge of `main` after the measurements (`9d91d8d4`) changed no consumer, emulator or buffer source, only a build script.
- **Evidence:** `assets/profiling/exit-drain/` has the script, its raw output and the probe as a diff for each build.

**Limits.**

- One "before" run (plain lines, second pass) ended in a panic of the probe and gave no figure. It is a race in the probe,
  not a fault in the fix (`275.C2`).
- The "freeze" is taken over the whole run, the time before the program ended included. After the change its longest gap
  often fell there, so it is an upper bound for the drain.
- **Not measured:** the background job that keeps printing. That it can make the drain take about twice as long still rests
  on reading the code.

### Task 275 cleanup entries

- **`275.C1` — output held behind a prompt is applied in one go.** _Found:_ 275, by reading, then timed. _Impact:_ while a
  program waits for the user to allow an image file, or for a file-transfer step, its later output is kept unread.
  Keeping it costs almost nothing, so the 16 ms limit does not end the batch: 65 reads were taken in 0.07 ms. When the
  wait ends all of it is applied at once, 5.5 s for line feeds at margins 1 to 150 (two runs of the emulator alone, not
  through the consumer thread). It happens to a running program as well as at the exit. Task 274 missed it.
  _Scope:_ `drain_pty_reads` in `freminal/src/gui/pty/read_batch.rs`. _Approach:_ end a batch once output is held; the
  rest stays queued and is applied in batches later. _Verification:_ a test that counts the reads taken after such a
  request. _Status:_ fixed in 275.2 (`R275.4`).
- **`275.C2` — the probe can panic when a pane closes under it.** _Found:_ 275.4, one run of 82. _Impact:_ a pane that closes
  reports its end and then drops its input channel. If both happen between the probe's check for the end and its next
  question, sending that question fails and the probe unwraps the error. **It can lose a run but not change a figure:**
  the panic comes before anything is printed, so there is no partial result. It needs a pane that closes (not one that is
  held) and no question open at that moment, so it cannot strike a frozen pane, whose question is open until the end.
  Which runs are lost therefore depends on half a millisecond of timing, not on the length of a freeze. Only the
  plain-lines row lost one. _Scope:_ `probe_exit` in `assets/profiling/exit-drain/`; no product code and no test of the
  suite. _Approach:_ take a failed send as the end of the pane and read the reported end. _Verification:_ repeated runs of the
  plain-lines workload. _Status:_ recorded, and left as it ran, because the diffs are the evidence for the figures above. To be
  fixed by whoever next uses the probe, before the first run.

---

## Task 276 — Copying From and Resizing Compressed Scrollback

**In v0.14.0 (`R276.1`, maintainer, 2026-12-31).** From 269.3 (`R269.4`). The slow copy is not a security
advisory (`R269.5`). Two faults found on the way are: `GHSA-fmj8-8hwq-32r9` (276.0) and `GHSA-p9g4-j987-jq97` (276.8).
Decomposed 2026-12-31 against `95970e45`. Branch `task-276/scrollback-consumers`.

**The faults.** Scrollback is compressed in blocks of up to 256 rows once a terminal is idle.

1. **Copying a selection.** `extract_text` and `extract_block_text` (`freminal-buffer/src/buffer/flatten.rs`) read
   each row through `row_cells_for_read` (`compression.rs`), which unpacks the row's whole block and throws it away
   again. A block of 256 rows is unpacked 256 times. The copy runs on the pane's PTY thread, so the pane does not
   update until it is done.
2. **Resizing (minor).** `ensure_decompressed` (`compression.rs`) unpacks each block once, but goes through every
   row of the buffer for each block to find the rows that belong to it.

**How long.** Each cause was confirmed by changing it in a scratch copy and timing both.

| What                                                  | Today  | Changed |
| ----------------------------------------------------- | ------ | ------- |
| Select and copy 10,000 lines, a colour on every cell  | 2.8 s  | 26 ms   |
| Select and copy 10,000 lines of plain text            | 420 ms | 15 ms   |
| Select and copy 100,000 lines of plain text           | 4.2 s  | 148 ms  |
| Resize with 100,000 short lines                       | 76 ms  | 48 ms   |

**These are single timings on a loaded machine** (2026-12-30, load average 30 to 50 on 32 threads). The large
differences are real; a small one, such as the resize, is within what the noise could produce. For the resize the
evidence is the code and the scaling check that fails on it, not the timing.

**The acceptance test** is the two scaling checks 269.3 held back, "selection text of packed scrollback" and "resize
of packed scrollback", with the limits they were written with (500,000 and 200 for each item). No others replace them.

**Also in this task**, from Task 269: the nightly job checks its own run (269.C8), a check keeps the fuzz crate's
lockfile at the workspace's versions (269.C10), and the measured build time replaces the old one (269.C6).

### Task 276 findings at activation

- **The lockfile rule needs one change.** 269.C10's rule, a version the workspace does not have, is too
  strict: a crate only the fuzz crate uses may need an older or newer major version of something, and no command could
  satisfy the check. It compares versions that Cargo treats as compatible, so every failure has a remedy.
- **The drift has reached `main` before.** Over the merges since the fuzz crate was added, five in a row on 2026-12-20
  and 12-21 left `block-buffer` one release ahead in the fuzz crate, and one of them left `portable-pty` behind.
- **Renovate does not update the fuzz crate's lockfile.** No Renovate commit has ever touched it, and its last eight
  Cargo updates changed `Cargo.lock` alone. 69 of the 84 external crates the workspace names are in both lockfiles, so
  most of its Cargo pull requests would fail the check until someone runs the printed command on them.
- **No setting of ours excludes the fuzz crate.** Renovate's source (`manager/cargo/artifacts.ts`) runs `cargo update`
  for the manifests that name the crate it updates, and `fuzz/Cargo.toml` names five of its own. The rest reach its
  lockfile through freminal's crates, which Renovate does not follow. Listing them again under
  `[workspace.dependencies]` in `fuzz/Cargo.toml` should make it do so, at the price of a second list of 69 crates to
  keep in step. Not tried.
- **Its monthly lockfile maintenance updates both**: measured on its pull request #816 (2027-01-01), which changes
  `Cargo.lock` (364 lines), `flake.lock` (6) and `fuzz/Cargo.lock` (336). So the check alone is enough, and the 69
  crates are not listed again in `fuzz/Cargo.toml`.
- **Its pull requests for a single crate do not, so expect the check to fail on some of them.** That is the check
  working: the update would leave the fuzz targets testing another version than freminal ships. Run the command the
  failure prints, on that pull request. Of the ten crates with one open on 2027-01-01 (within #802 to #815), seven are in
  both lockfiles and not named in `fuzz/Cargo.toml`, so they can trip it: `lz4_flex`, `x11rb`,
  `tauri-winrt-notification`, `zbus`, `thiserror`, `downcast-rs` and `clipboard-win`. `flate2` is named there, so
  Renovate should update both; `signal-hook` and `serde_json` are not in the fuzz crate's lockfile. Read from the
  lockfiles, not from those runs. An update to an incompatible version does not trip it, by the rule above.
- **Reading B.146's scan:** neither fault goes near `raised_block_marks`, so nothing about it changes.

### Task 276 rulings

- **`R276.1` (maintainer, 2026-12-31) — in v0.14.0**, with the two held-back checks beside the fix.
- **`R276.2` (orchestrator, 2026-12-31) — the lockfile check is required**, on Renovate's pull requests too, unless
  Renovate can be made to keep both lockfiles itself, which is looked into first. **What it costs:** a pull request of
  Renovate's that merges itself when green, as the monthly lockfile maintenance does, stops doing so when it leaves the
  lockfiles apart. It then waits for a person to run the printed command. That is the check working, not broken.
- **`R276.3` (orchestrator, 2026-12-31) — the breakdown is approved.** 276.3 to 276.5 go first; 276.0 to 276.2 share
  code and are designed together.
- **`R276.4` (orchestrator, 2026-12-31) — 276.8 is approved**: a column switch leaves the history alone, and it is
  wrapped again at most once for each quiet period. Every reader of the history gets a test with the wrap still due, or a
  proof that it cannot meet that state.

### Task 276 subtasks

Order: 276.3, then 276.4 and 276.5; then 276.0, 276.1 and 276.2, then 276.8. One implementer at a
time, on one branch. 276.6 waits for a nightly run with 276.5 in it, and 276.7 is last.

#### 276.0 — Restore the row above once

**Fault (`GHSA-fmj8-8hwq-32r9`, 0.13.1 to 0.13.4).** Every printed chunk asks for the cell before the cursor, to attach a
combining mark (`previous_cell_for_attach`, `attach.rs`). At the left edge of the top row, when that row continues a
wrapped line, the cell is on the last scrollback row. Once that row was compressed, each question unpacked its whole
block and threw it away again. 64 KiB of output took 5 to 15 s.

What: the lookup takes `&mut self` and restores the row, as the write that may follow already did, so the next one reads
it in place. The tests for a tall text sizing block across a row boundary (`multicell/mod.rs`) restore the neighbouring
row once for all the blocks they meet.

Deliverable: the fix; the scaling check for printing at the top left, shown failing on the old code; tests that the
outcome over live, compacted and compressed rows is the same; a `security` changelog fragment.

**Done (2026-12-31).** 1 MiB over a compressed row takes about as long as over a live one (31 ms; 111 s before, on a busy
machine). Committed after the advisory was published.

#### 276.1 — Copy each compressed block once

Scope: `freminal-buffer/src/buffer/{compression,flatten}.rs`, `freminal-buffer/benches/buffer_row_bench.rs`,
`fuzz/tests/scaling/consumers.rs`, `changelog.d/`.

What:

1. Before the change, a benchmark `bench_extract_text` with IDs `linear/{live,compressed}` and
   `block/{live,compressed}` over 10,000 coloured rows, and its "before" numbers. None covers this today.
2. `RowReader` keeps the last **two** blocks it read instead of one. With one, a text sizing block that crosses from
   one compressed block into the next would have both unpacked again for every such block on the row.
3. `extract_text` and `extract_block_text` make one `RowReader` for the whole walk and pass it to
   `write_selected_cells`, `write_selected_cells_with_blocks`, `write_block_once` and `wrapped_row_padding`, which
   read other rows through it.
4. The held-back check "selection text of packed scrollback".

Deliverable: the fix; the check, shown failing on the old code; tests that the copied text of live, compacted and
compressed scrollback is the same for both kinds of selection, over wrapped rows, wide characters and sized text that
crosses from one block into the next; a test that a block that cannot be read copies as empty rows; a changelog fragment.

Verification: `cargo xtask test`, clippy, `fuzz-replay`; `bench_extract_text`, and `search_bench` `extract` and
`bench_search_corpus` because they share the reader (5% gate, two passes on a quiet machine).

Prohibitions: change only the code that copying uses; do not change a limit.

**Done (2026-12-31).** Copying 10,000 compressed coloured rows: 606 ms to 16 ms, linear and block alike (best of four
passes, load mostly 2 to 5). The check passes with the limit it was written with.

#### 276.2 — Find each block's rows once

Scope: `freminal-buffer/src/buffer/compression.rs`, `fuzz/tests/scaling/consumers.rs`.

What: `ensure_decompressed` returns at once when its range names no block. Otherwise it goes through the block map
once and lists, for each block wanted, the rows that refer to it; the loop over the blocks then visits only those. The
handling of a block that cannot be read, of an offset outside it, and the debug tallies stay as they are.

Deliverable: the fix; the held-back check "resize of packed scrollback", shown failing on the old code; tests with
several blocks, a range inside one block, and a block some of whose rows were evicted.

Verification: as 276.1; `reflow_full_depth` (its `compressed` IDs), `bench_scroll_into_compressed_region` and
`bench_build_snapshot_with_scrollback`.

Prohibitions: do not hold more than one block's unpacked rows at a time; do not change what is restored or when.

**Done (2026-12-31).** The check passes with the limit it was written with. At 10,000 rows a resize is 3 to 8% faster,
close to the noise, so no changelog entry claims it.

**Timings of the whole task** (171 benchmarks, `95970e45` against `60097d00`). Over the 5% gate and steady:

- Leaving the alternate screen: 0.14 to 0.19 us. Real work, 650 to 1,223 instructions, to check the rows' widths.
  Accepted.
- A line feed in a scroll region with 10,000 marks: +8%. This subtask's edit to `compression.rs` made the compiler stop
  inlining `Vec::splice` in `RowStore::insert_rows`. `insert_rows` now appends and rotates, and takes 146,137
  instructions against 161,744 before the task.
- A fully redrawn snapshot: +5%, 0.6 us, with the same number of instructions. Code layout; nothing changed for it.

#### 276.3 — Keep the two lockfiles together

Scope: `xtask/src/fuzz/lockfiles.rs` (new), `xtask/src/fuzz/mod.rs`, `fuzz/README.md`.

What: a test in `xtask`, so that the commit hook, `cargo xtask test` and CI all run it. It fails when a package in
`fuzz/Cargo.lock` has a version that the workspace's lockfile does not, while the workspace has one Cargo treats as
compatible. A package at a version compatible with none of the workspace's is left alone.

The failure prints, for each package, `cargo update --manifest-path fuzz/Cargo.toml -p <name>@<version> --precise
<workspace version>`, and says what to do when Cargo refuses: something only the fuzz crate uses needs the newer
version, so the workspace moves instead.

**The cost, stated here on purpose:** a pull request that updates a crate both lockfiles hold must update both. The
README says so where it describes the fuzz crate's lockfile, and so does the failure.

Deliverable: the check; tests with invented lockfiles for a match, a drift, several versions of one package, an
incompatible version, a workspace crate's own version, and `0.x` versions.

Verification: it fails on the lockfiles of `851816bd` and names its eight packages, and passes on this branch's; every
command it prints for that commit works as printed.

Prohibitions: no network; do not change `renovate.json` (`R276.2`).

**Done (2026-12-31).** On the lockfiles of `851816bd` it names those eight packages, and the printed commands, run in a
scratch copy, leave nothing. Cargo ignores `--precise` for a crate of this repository and updates all of them in one
go, so those get one plain command.

#### 276.4 — Let `fuzz-report` judge a run while it is going

Scope: `xtask/src/fuzz/report.rs`, `fuzz/README.md`.

What: `fuzz-report --step-log <file>` reads the fuzz step's own output (`::group::` lines, without the job, step and
time columns that only a downloaded log has), compares it with the targets of the fuzz crate, and prints the report. It
writes two lists, one line for each item, sentences without figures so that the same problem gives the same line every
night:

- `--not-fuzzed <file>`: targets the job never started, and those that finished no job.
- `--doubtful <file>`: targets that mostly loaded their corpus, ended early, or lost more than a tenth of their
  coverage since the log given with `--previous <file>`.

The exit code says only whether the report could be made. Without the new options the command behaves as it does today.

Deliverable: the options; tests for each list, a target never started, a cut-off log, a missing or unreadable previous
log, and the two rehearsals of 269.C7.

**Done (2026-12-31).** A target gets one line in the second list: lost coverage first, then ended early, then mostly
loading; the printed report has them all. The log must hold the step's standard error too, since that is where
libFuzzer writes. Known limit: output that printed both a closing line and the header of a target still to run would be
believed, because nothing in the log tells it from the job's own.

#### 276.5 — The nightly job checks its own run

Scope: `.github/workflows/fuzz-nightly.yml`, `fuzz/README.md`.

What: the fuzz step also writes its output to a file, without losing its exit code. A new step after it runs 276.4's
command. The previous run's log is fetched with `gh`, which needs `actions: read`; when it cannot be fetched, the
summary says that coverage was not compared.

**How it is flagged, and why:**

- **Not fuzzed: the job fails**, in its last step, after the corpus is pushed and the findings are reported. Nothing
  was tested, and that is the state that passed for green before. It joins the infrastructure failures, which
  already work this way.
- **Doubtful: the job passes, and the tracking issue is told**, with a warning annotation and a line in the summary.
  A corpus that has grown or a late start can cause it, so failing would make red nights normal, and people stop
  reading those. The issue is where the job's other warning goes, once for each new line, not once a night.
- **Findings change neither.** A crash still goes to the issue and leaves the job as it was.
- **The report cannot be made: the job fails.** Otherwise the check could stop running with nobody told.

Deliverable: the workflow; a run of the changed shell on made-up logs for each of the four cases; `actionlint`.

Verification: the four cases here, then the first nightly run after the merge.

**Done (2026-12-31), except for the first nightly run.** The scripts were run on made-up nights, with
stand-ins for `gh` and `nix` and the real `fuzz-report`; the way Actions itself treats a failed step was imitated. The
fetch and the judging come after the corpus push, so that a slow download cannot cost the corpus. Only runs of `main`
are compared with.

**Changed after a review (2026-12-31).** A target whose fuzz jobs all die at the start still prints stats lines, and
counted as fuzzed; one that executed nothing now fails the job. Coverage is compared with the highest of up to five
earlier runs, not only the last, and the issue is told again about a doubt it has not mentioned for 14 days.
**Accepted limit:** a drop is forgotten once all five earlier runs have it. By then the issue and five nights' warnings
have said it; remembering longer would need a stored baseline.

Prohibitions: the pull and push steps keep the only token for the corpus; the trigger stays `workflow_dispatch` alone.

#### 276.6 — The nightly build time (269.C6)

**Scheduled, waiting for the first nightly run with Task 269 in it (2027-01-01).** It cannot be settled by reasoning.

What: replace the old build figure in `fuzz-nightly.yml` with that run's, from `fuzz-report`, and compare the 50 minute
allowance and `consumer_work`'s loading time with it. A run that starts late is scaled down: the log says by how much.

#### 276.8 — A column switch leaves the history alone

**Fault (`GHSA-p9g4-j987-jq97`, 0.3.0 to 0.13.4 measured).** Each switch between 80 and 132 columns (`CSI ? 3 h`,
`CSI ? 3 l`) wraps the whole history again. 4 KiB of them over 10,000 rows took 34 s on `main`. Found by the review of
276.0.

**Design (`R276.4`).** A switch gives the screen the new width and leaves the history as it is, at whatever widths its
rows have (`buffer/history_width.rs`). The history is wrapped once, when no output was handled for 100 ms, through the same
path as a resize; a resize does it at once. Nothing that reads the history may cause the wrap, or a program could pair a
switch with such a read and pay nothing for the work.

- Rows brought back onto the screen are fitted to it. A wider one is cut there, as in xterm, and loses that text; it
  takes a switch and `CSI + T` with no pause between them. A pause on the alternate screen wraps the primary screen behind
  it, still at most once for each pause.
- A scrolled-back view is cut at the pane's edge when it is drawn. What is stored, searched and copied stays whole.
- A primary screen that returns wider keeps its rows, and the wrap joins them later. One that returns narrower has its
  screen lines wrapped, and no history row.
- A widened row marks that its recorded wrap column is where it wrapped. The mark takes a bit, so the largest column a row
  can record is 16,382 instead of 32,765. A row wider than that loses only the attach across its wrap. A widened row with
  nothing to attach to keeps its old end up to column 8,190.

**What is left of the cost.** One wrap for each pause: 34 ms for 10,000 coloured rows and 309 ms for 100,000 (single
runs). A program that switches, waits 100 ms and repeats can keep a pane with 100,000 rows busy about three quarters of
the time. Output that never pauses puts the wrap off for as long as it lasts.

**Done (2026-12-31).** Two review passes. The first found two faults of switches on the alternate screen (a sized block
not erased in packed rows; a debug assertion on a parked cursor) and a route whose cost grew with the command blocks,
which the scaling check had not covered. All are fixed, each with a test that failed first, and a random test of packed
against live history finds both faults when their fixes are taken out.

**Whole-branch review (2027-01-01).** A third reviewer, who had not seen the reasoning before, found faults that two
reviews and the lead had passed. The list of readers of the history had been short, and so had `R276.4`'s "a test or a
proof for each". All were confirmed by running them, and fixed with a test that failed first (35 tests in all):

- Copying a command's output, triple click, Select All and double click stopped at the pane's edge, or split or joined
  words, until the next pause. While rows may be cut the PTY thread now answers, and a copy runs to the row's own end.
- Sixel and iTerm2 images deep in the history were deleted by a switch on the alternate screen, or by a switch and
  `CSI + T`. Only images on the rows really cut are judged now.
- `CSI 3 J` forgot a split line left on the screen. A pause on the alternate screen wrapped nothing.
- Copies of widened rows could gain blanks that no pause repaired: after a margin scroll, after the widening of a
  character, and for a prompt kept across a reset.

The list of readers was made again from the code: the compiler named 263 functions. Each reader has a test, seen to fail
with the reader broken, or a guarantee that holds in release builds. The exception is the erasing of sized blocks too wide
for the wrap: the reflow drops them as well, so only the older tests at a single width notice that break.

The text of finished commands is read on the PTY thread now, out of the buffer and not out of the cut view. A program
decides its length and how often it is read, so each batch reads at most 256 Ki cells and 256 KiB, no compressed row, and
at most 256 KiB waits for the GUI in each pane.

#### 276.7 — Close-out

What: the timings in the table above taken again on a quiet machine, five runs each, with the load recorded; an entry in
`DESIGN_DECISIONS.md` if 276.5's choice of flag is to outlive this plan; a `reviewer` pass over the branch; full
verification.

### Task 276 cleanup entries

- **276.C1 — GUI tests close enough to the time limit to fail on a busy machine.** Fixed by Task 262 (2027-01-01).
  - **Found:** 2026-12-31, when a commit of this task was refused because
    `live_window::tests::covered_dialogs::a_prompt_over_a_focused_menu_entry_leaves_it_alone` reached the 120 s limit, at
    a load of about 100 to 130 on 32 threads. It does not hang: it needs 15 to 21 s of processor time on one thread.
  - **That test is fixed by `262.C2`**, which splits it into six.
  - **What is left:** seven more tests of the `freminal` crate took 57 to 98 s in the same run, and `262.C2` does not
    touch them. The slowest were `fonts::tests::no_icon_is_drawn_over_the_space_after_it` (98 s),
    `atlas_gpu_texture_tests::instances_sample_their_own_glyph_from_a_small_gpu_atlas` (93 s) and
    `menu::tests::the_overflow_button_appears_exactly_when_tabs_overflow` (87 s).
  - **Impact:** a limit that passes on a quiet machine and fails on a busy one is a coin toss, and it fails whoever is
    committing, not whoever wrote the slow test.
  - **Fix:** less work for each test, by splitting its cases or sharing what it builds. Not a longer limit, not a retry.
  - **Verification:** the same cases are covered, and each test's processor time is measured, not its time on the clock.
  - **Fixed in Task 262 (2027-01-01).** The icon test was split by `262.C2`, the atlas one by `262.C4`, and the overflow
    button's at the close-out, with two slow ones Task 293 and Task 262 had added. The cases are the same. The other four
    were never named, so all tests of the crate were timed instead: in a
    full run of it at a load of about 25 the slowest took 11 s on the clock, and of the slowest few alone none needs more
    than 6 s of processor time.

- **276.C2 — Leaving the alternate screen can visit every command block.** Fixed for blocks opened there; the rest is
  `FUTURE_PLANS.md` B.150.
  - **Found:** 2026-12-31, by 276.8's implementer. Older than this task.
  - **Cause:** once a shell-integration mark (OSC 133) was written on the alternate screen, leaving it goes through every
    command block (`drop_alternate_marks`).
  - **Impact:** 24 bytes, repeated, cost 47 µs at 10,000 blocks, the most the default scrollback limit allows, and 766 µs
    at 100,000. That is about 0.13 s and 2.1 s for 64 KiB (worked out). Keys still get through between batches.
  - **Fix:** remember the first block changed since the alternate screen was entered, and go through the blocks from there.
  - **Verification:** a scaling check over many command blocks, failing first; the marks and blocks left are the same.
  - **Fixed in this task (2026-12-31).** The log's `reach` bounds already say which blocks can name a row that high, so the
    blocks are visited from the first of those. 64 visits over 16,000 blocks: 25.7 million instructions to 73 thousand.
  - **What is left:** a mark that belongs to an old block still open makes leaving visit every block after that one, and
    `CSI 2 J` does the same: about 54 µs for each repeat at 10,000 blocks. Older than this task.
  - **No advisory** (proposed by this task's lead, accepted by the orchestrator, 2026-12-31). The output loop stops a batch
    after 16 ms and serves a waiting key (Task 274), so this was a slowdown that still let keys through. The column switch
    of 276.8 was a freeze.
- **276.C3 — `CSI 3 J` can leave the lower rows of a sized text block on the screen.** Open: the maintainer's ruling.
  - **Found:** 2026-12-31, by the recheck of 276.8. Older than this task.
  - **Cause:** the block's upper rows are in the history and go; its lower rows stay, without the rows they belong to.
  - **Impact:** at most six rows of text that cannot be copied, until they are written over or cleared. No panic.
  - **Not a plain defect:** `DESIGN_DECISIONS.md` (R246, R249) names ED 3 as not erasing blocks. kitty's specification has
    "Any multicell character intersecting with the erased region of the screen must be erased", which says nothing of the
    history. The same section says that a block never leaves a remnant, which this case does.
  - **Option 1, erase the whole block** (recommended by this task's lead): the rows left are useless, and a block should
    never leave a remnant. It overturns part of the earlier ruling.
  - **Option 2, keep it as it is:** intended behaviour, and this entry is closed.
  - **Scheduled:** with the maintainer. Neither option is implemented. It is cosmetic and does not gate v0.14.0.
- **276.C4 — A prompt mark searches every command block while one is open.** Moved to `FUTURE_PLANS.md` B.150
  (orchestrator, 2027-01-01), with what 276.C2 leaves. All of it needs the open blocks to be tracked on their own.
- **276.C5 — Command history adds a space where a long command wrapped.** Older than this task. Fixed here (2027-01-01):
  the text comes from the buffer, which knows a wrap from a new line.

**Fuzzing decision.** The two scaling checks cover both faults, and `fuzz-replay` runs them on every pull request.

**Dependencies:** Task 269 (its scaling tests). **Scope:** Medium. **Owner:** Task 269's lead.

---

## Task 277 — Skip the Pre-Commit Test Run for Documentation

**In v0.14.0** (2026-12-31), from a read-only audit of the pre-commit hooks. A commit of three documentation files ran the
whole test suite: `xtask-check` has no file filter, so it runs `cargo xtask pc` for every commit. It was the only one of
30 hooks at fault.

### Task 277 rulings

- **`R277.1`** (orchestrator) A list of files to skip, not of files to run on. An unlisted file still runs the hook, alone or beside
  listed ones. The hook's own `files` is empty, so everything else keeps triggering it, `flake.lock` and
  `rust-toolchain.toml` included; a list of files to run on would have to name every such trigger in advance.
- **`R277.2`** (orchestrator) Not "skip Markdown". Tests read `docs/*.md`, `CHANGELOG.md`, the `ESCAPE_SEQUENCE_*.md` files and
  `docs/vt/`, and `shell-integration/README.md` is compiled into the binary. All of these still run the hook.
- **`R277.3`** (maintainer, replacing the orchestrator's first ruling) The shared repository, `pre-commit-checks`, is in scope,
  but not inside this task. freminal takes a local override now and adopts the upstream mechanism when it exists.
- **`R277.4`** (orchestrator) The list in `flake.nix` and the one in `ci.yml` name each other in comments. A test that starts to read a
  listed file would be missed in both places, and freminal has less behind it than the other repositories with this hook:
  six of the seven run it in CI over all files, while freminal's CI skips it (`SKIP=xtask-check`) and filters its Rust jobs by
  the same list. The merge queue does not filter by path, but it skips every job when the pull request is up to date and
  first in the queue. The first run certain to catch a wrong entry is the nightly's `cargo test --all`.

- **`R277.5`** (orchestrator) A commit that deletes a source file and otherwise touches only listed files skips the hook. That is
  accepted and documented, not fixed: see `277.C2`.

So the list narrows the net for deletions, and the runs that do not depend on a commit's file names are load-bearing, not
belt and braces: CI's test jobs, a local `pre-commit run --all-files`, and the nightly's `cargo test --all`.

### Task 277 subtasks

- **277.1 — The override.** `flake.nix`: the bundle's own `xtask-check` with `excludes`, through `extraHooks`. The bundle defines
  the hook in `checks/rust.nix`, and `mkCheck` merges `extraHooks` over it last, so the override is what runs. The skipped
  files are `Documents/**/*.md` except `ESCAPE_SEQUENCE_*`, `README.md`, `agents.md`, `ATTRIBUTIONS.md`, `LICENSE` and
  `.opencode/`. `ci.yml`: a comment only. **Done.** In the generated configuration, that hook's `exclude` is the only
  difference among all 31 hooks.
- **277.2 — Proof by real commits.** Not by dry run, and not by a skip alone: a partial `extraHooks` entry, without the `//`
  merge, deletes the hook without an error, and a deleted hook is skipped too.
  **Done.** `git commit` with the installed hooks, the documentation-only case also on this branch and the rest in a scratch
  clone:

  | Commit                                      | `xtask-check` | Time  |
  | ------------------------------------------- | ------------- | ----- |
  | One `.rs` file                              | ran, passed   | 468 s |
  | A listed document and a `.rs` file          | ran, passed   | 206 s |
  | `docs/install.md`, which a test reads       | ran, passed   | 220 s |
  | `Documents/FUTURE_PLANS.md` and `README.md` | skipped       | 2 s   |
  | A skill under `.opencode/`                  | skipped       | 1 s   |

  The first time includes building the clone from nothing.

### Task 277: nothing the hook runs reads a skipped file

All 57 files were deleted from a scratch copy, and `cargo xtask pc` was run there: it passed, with 22,691 tests run and none
failed. A search of the sources agrees: the names appear only in text and in test data. The deletion would not show a
reader that ignores a missing file; the search would.

### Task 277 cleanup entries

- **`277.C1` — replace the override with the upstream mechanism.** _Found:_ 277.1. The override is deliberately temporary: it
  builds the bundle's Rust hooks a second time only to add a filter, and repeats the xtask arguments. _Impact:_ none today;
  a change to those arguments has to be made twice. _Fix:_ once `pre-commit-checks` can express a filter for this hook (such as an
  optional `xtaskExcludes`, empty by default), pass the list there and delete `extraHooks.xtask-check`. _Verify:_ the
  generated configuration does not change. **Scheduled:** with the `flake.lock` bump that brings the upstream change, which
  the orchestrator is having audited (`R277.3`).
- **`277.C2` — a deletion does not run the hook.** _Found:_ the audit of `pre-commit-checks`, in prek's source; confirmed here
  with prek 0.6.1. prek passes no name for a deleted file. _Tried in a scratch clone:_ deleting a crate's `lib.rs` together
  with an edit of `README.md` is committed with `xtask-check`, `cargo fmt` and `cargo clippy` all skipped; without the list,
  the same change runs `xtask-check` and fails. A commit that only deletes was skipped before the list too. _Impact:_ low:
  the commit is accepted and the fault shows later. _Caught by:_ CI's test jobs, whose path filter does see deletions (`git diff
  --no-renames --name-only`), a local `--all-files` run, and the nightly's tests. CI's own `--all-files` run leaves this
  hook out (`SKIP=xtask-check`). **Closed,** accepted by `R277.5`: no filter on file names can fire on a deletion, and the
  old protection was an accident of an unrelated file being in the commit.

---

## Task 278 — Build Script Churn and `vergen` Necessity

**In v0.14.0** (2026-12-31). A warning in a Nix build (`Unable to set VERGEN_SYSINFO_NAME`) raised the question whether
`vergen` is needed at all. It is not, and it is removed. `FUTURE_PLANS.md` **B.145 landed here**: a commit or a fetch in one
worktree no longer rebuilds `freminal-terminal-emulator` and `freminal` in the others.

Nothing a user sees changes, so there is no changelog entry (the pull request needs the `no-changelog` label if the check
asks for one).

### Task 278 findings

1. **No `vergen` value is read.** Searched: every `env!` and `option_env!`, macros, `xtask` and its site-data export, the
   workflows, Nix, TOML and scripts. The only `VERGEN_*` value read is `VERGEN_GIT_DESCRIBE`, in `lib.rs` (`GIT_DESCRIBE`,
   shown by the About dialog) and `io/pty.rs` (`TERM_PROGRAM_VERSION`). The build script gets it from its own `git describe`
   or from the environment, never from `vergen`. The rest was passed to the compiler as environment variables that no code
   reads; the old release binary holds none of the CPU strings.
2. **A varying value was not the cause; the re-run is.** In a two-crate test workspace (cargo 1.101.0):

   | Case                                  | Script's crate | Crate above it |
   | ------------------------------------- | -------------- | -------------- |
   | Value would differ, script not re-run | fresh          | fresh          |
   | Script re-run, value differs          | rebuilt        | rebuilt        |
   | Script re-run, value identical        | rebuilt        | rebuilt        |

   What matters is therefore what the script watches, not what it prints.

   - **A stamp file cannot work. Do not propose it again.** B.145 suggested that the script keep the last value in a file and
     have an effect only when the value changes. The last row of the table is the test of that idea: the value is the same, and
     both crates are rebuilt all the same. By the time the script can compare anything, Cargo has decided. A script that watched
     only its own stamp would never run again, and the version would go stale.
   - **Removing `vergen` is not the performance fix.** Its CPU frequency, which differs between runs, was the first suspect and
     is innocent: removing `vergen` alone would not have saved one rebuild. It goes because nothing read it, it warned in the Nix
     sandbox, and it looked up the build user's name for no purpose.
3. **The script watched `HEAD`, `packed-refs` and all of `refs/`.** The last two are shared by every worktree.

### Task 278 design

`paths_to_watch` (`freminal-terminal-emulator/build_support/git_watch.rs`) returns only what can move `git describe` for this
checkout: `HEAD`; `logs/HEAD`, which is per worktree and grows with every move of `HEAD`; the checked-out branch's ref file; and
`refs/tags`. If the first two or `refs/tags` do not exist, for example with the reflog switched off, it returns the old wide set.

**Why dropping `packed-refs` and the rest of `refs/` is safe.** They were there to notice commits and tags. A commit here
always writes `logs/HEAD`, whether the branch is loose or packed. Creating or deleting a tag always touches `refs/tags`, even
for a tag that is only in `packed-refs`, because git takes its lock there. The reasoning of the old comments is kept in the
new module: why the directives exist, why the paths go through `--git-path`, and why a missing path is skipped.

With `VERGEN_GIT_DESCRIBE` set, no git file is watched, because the value does not depend on git then. The variable keeps its
name: `flake.nix` sets it, and other packagers may.

### Task 278 measurements

`cargo build -p freminal`, debug, in scratch clones. A fetch or a commit on another branch writes the same shared files
whichever worktree it is run in. "Both" is `freminal-terminal-emulator` and `freminal`.

| Event                                     | Rebuilt before | Rebuilt after  | Version after  |
| ----------------------------------------- | -------------- | -------------- | -------------- |
| Nothing                                   | nothing, 0.1 s | nothing        | correct        |
| **Fetch that moves a remote branch**      | both, 14.3 s   | nothing, 0.1 s | correct        |
| **Commit on another branch**              | both, 4.3 s    | nothing, 0.1 s | correct        |
| Deletion of a packed remote branch        | both, 4.5 s    | nothing, 0.1 s | correct        |
| Commit here, loose or packed branch       | both           | both           | correct        |
| New tag; deletion of a packed tag         | both           | both           | correct        |
| Plain `git stash` after `-dirty`          | both           | both           | correct        |
| `git pack-refs`; reflog expiry (`git gc`) | both           | both, once     | correct        |
| Edit of a file no crate reads, no commit  | nothing        | nothing        | lacks `-dirty` |

The times vary with how much incremental state is reused, so only "both" against "nothing" is the result.

- **Linked worktree:** built in this one. It watches its own `HEAD` and `logs/HEAD` under `.git/worktrees/`, the shared
  `refs/tags` and its own branch, and its version followed the commit of 278.1.
- **Submodule:** a real one was built. The rows above that were repeated there gave the same results.
- **Branch switch, detached `HEAD`:** covered by the tests, not repeated in a full build after the change.
- **Nix package:** built in the sandbox, with its test run. It embeds `v0.14.0-beta.1`, as `flake.nix` sets it.
- **Release build:** at the same commit, before and after, the binary holds the same `TERM_PROGRAM_VERSION`,
  `0.14.0-beta.1 (nightly-20261231-90-g48d9fb7c)`, and the same two copies of the describe string. The About dialog was not
  opened: its string is one of those two, and `freminal/src/` is unchanged.

### Task 278 rulings

All confirmed by the orchestrator (2026-12-31).

- **`R278.1`** `vergen` is removed, not gated: nothing reads it.
- **`R278.2`** A new tag rebuilds every worktree once, and so does a fetch that brings one, such as the nightly tag. **This is
  deliberate; do not optimise it away.** A tag can change the version, and Cargo cannot ask git whether this one does, so
  rebuilding is the only answer that keeps the version honest. Not watching `refs/tags` would bring back a stale version. The
  price is one rebuild per worktree per nightly tag.
- **`R278.3`** `git gc` and `git pack-refs` may still cost one rebuild. Avoiding the `pack-refs` one means not watching the
  branch's ref file, and so missing a branch moved from outside its worktree.
- **`R278.4`** `-dirty` is worked out only when the script runs, as before, but it is refreshed less often. `git stash pop` and
  `git stash push -- <path>` used to re-run the script through `refs/stash` and no longer do. **Observed** in a test that runs
  the real script under the real Cargo and reads the version out of the built program:

  | Step                                         | In the program       | `git describe`       |
  | -------------------------------------------- | -------------------- | -------------------- |
  | Edit, plain `git stash`, build               | `v1`                 | `v1`                 |
  | `git stash pop`, build                       | `v1`                 | `v1-dirty`           |
  | Commit another file, edit still there, build | `v1-1-g<hash>-dirty` | `v1-1-g<hash>-dirty` |
  | `git stash push -- file`, build              | `v1-1-g<hash>-dirty` | `v1-1-g<hash>`       |
  | Another commit, build                        | `v1-2-g<hash>`       | `v1-2-g<hash>`       |

  So the flag can be wrong either way until the next commit, tag, switch or plain `git stash`. `refs/stash` is shared, so
  watching it would bring back the rebuilds in other worktrees.
- **`R278.5`** Two rare cases are missed that the old script noticed: `git replace`, which can change the history that `git
  describe` walks; and `git update-ref` run in another worktree on this one's branch while that branch exists only in
  `packed-refs`. Git refuses the ordinary commands that would do the second.
- **`R278.6`** A test may run `git worktree add` inside its own temporary repository, which is removed with the test's
  temporary directory.

### Task 278 subtasks

- **278.1 — Remove `vergen`, watch the precise set.** `build.rs`, the new module, 19 tests against real git that apply Cargo's
  staleness rule, and `gitMinimal` for the Nix test run. **Done** (`64fb7df0`). Dropping any one member of the set, or returning
  the wide set, fails at least one test.
- **278.2 — This section, and B.145 out of `FUTURE_PLANS.md`.** **Done.**

### Task 278 cleanup entries

- **`278.C1` — no test used a real linked worktree.** _Found:_ the final review (R2). **Fixed** in this task (`R278.6`): seven
  tests run `git worktree add` in their temporary repository. A commit and a fetch in the main worktree leave the linked one
  alone; a commit in the linked one, a tag, and a move of its branch from the main worktree do not. _Checked by breaking it:_
  the first two fail with the wide set, and reading `HEAD` and its log from the shared directory fails four tests, among them
  a commit on a packed branch, which only the worktree's own log can show.

### Task 278 final review

Nothing blocking. **R1** (two stash forms) and **R5** (`git replace`): accepted and written into `R278.4` and `R278.5`. **R2**:
`278.C1`. **R3** (reftable, which the old script missed too) and **R4** (the tests now ask for the files format): fixed.
**R6** (a duplicate summary row) and **R7** (a claim about the user name without evidence): corrected here.

`Cargo.lock` loses 11 packages and `fuzz/Cargo.lock` 40; no version changes. **Renovate's pending `vergen` 10.2.1 goes with it:**
the dependency bump task has nothing to do for `vergen`.

---

## Task 279 — The Right Checks for the Change

**In v0.14.0** (2026-12-31). CI's `build-and-check` job runs for every pull request, and has to: it is the only job that checks
links, Markdown, spelling, typos, the changelog and the escape-sequence data. But one of its hooks, clippy, compiles the
whole workspace even when only documentation changed. Every other job that compiles the whole workspace already skips such a
pull request.

### Task 279 rulings

- **`R279.1`** (maintainer) How the checks are chosen is open. What matters is that the appropriate checks run at the appropriate
  times for the appropriate changes.
- **`R279.2`** (maintainer) "If we get in to having edge cases on edge cases then we just leave it how it is since it is the safe
  default."
- **`R279.3`** (task lead) Clippy is the only thing skipped, by adding its name to the hooks' `SKIP`. The condition is the
  existing `rust_needed`, so there is no new classification.
- **`R279.4`** (task lead) A step after the hooks checks that the skip was right, and does not take `rust_needed` alone for it.

**Where the `R279.2` line is.** The change is one hook behind one existing answer. These would each have been the next step,
and were not taken:

- _Skipping `cargo fmt`, `test-decoder` and `cargo-machete` too._ No documentation change can affect them, but they take seconds, and
  each would need its own proof of having run.
- _Skipping clippy for `docs/`, `CHANGELOG.md` or `changelog.d/`._ Clippy reads none of them, but tests do. It would need a second list
  that differs from the first, so these pull requests still run everything.
- _Checking the skip for files other than `.rs`._ That is the list written a third time, inverted.

### Task 279 subtasks

- **279.1 — Skip the clippy hook when no Rust-relevant file changed.** `ci.yml` only. `SKIP` gains `cargo-clippy` when `rust_needed`
  is exactly `false`; an empty or unexpected value runs everything, and so does `merge_group`, where it is always `true`. The
  classification now prints its reason in both cases, and the hooks step prints `rust_needed` and `SKIP`. The job's one step is
  now three: the hooks, the check below, and the other checks, which always run (`lint-typos` among them). **Done.**
- **279.2 — Fail when clippy did not run and should have.** The new step reads the hooks' output. Unless clippy passed, it fails
  except when all of this holds: the event is `pull_request`, `rust_needed` is `false`, the output says that clippy was skipped, and
  no `.rs` file changed. **Done.**
- **279.3 — Do not save the job's cargo cache when clippy is skipped.** rust-cache does not replace a cache it restored in full,
  so a pull request whose first push is documentation would leave later Rust pushes a cache without clippy's output. **Done,**
  from how the cache works; not observed in a run.

### Task 279: what clippy reads

rustc lists every file it reads in its dep-info. A clippy run of the workspace read 2,880 files outside the crate registry and
the Nix store. **None is on the skip list.** `shell-integration/README.md`, which is built into the binary and is not on the list,
does appear, so the search can find a document. The one build script in the workspace reads git's state and no document.

### Task 279: break-checks

The step scripts were taken out of `ci.yml` and run in a scratch clone, against real commits and real hook output:

| Case                                                        | `rust_needed` | Check  |
| ----------------------------------------------------------- | ------------- | ------ |
| `f7771f3c`, a plan document only                            | `false`       | passes |
| `90a2e80e`, `.rs` files and a skill                         | `true`        | passes |
| `95c9ed89`, `docs/install.md`, workflows and others         | `true`        | passes |
| `f7771f3c` as `merge_group`, clippy run                     | `true`        | passes |
| Broken: every path called safe, `90a2e80e`                  | `false`       | fails  |
| Broken: `SKIP` the wrong way round, `90a2e80e`              | `true`        | fails  |
| Broken: clippy skipped on `merge_group`                     | `true`        | fails  |
| Broken: the hook missing from the configuration, `90a2e80e` | `true`        | fails  |
| Broken: clippy skipped for a `flake.lock` change            | `true`        | fails  |
| Broken: the hook missing, `f7771f3c`                        | `false`       | fails  |

`build-and-check` is required and always runs, so the first break is now also caught for the other jobs behind `rust_needed`.
Before, `CI Success` accepted their being skipped on the word of the same wrong answer.

**Not caught:** a wrong answer for a file that is not `.rs`, such as `Cargo.toml` or a file that a test starts to read. That
risk is as it was (`R277.4`). GitHub's evaluation of the `SKIP` expression was not run locally; the first pull requests
show it.

### Task 279 measurements

Local, on 4 CPUs of a machine that was busy with other work, with third-party crates already built, as with a warm cache. A pull
request's first run may well start cold. Hooks and the other checks together, two runs each. CPU time is the figure to trust here; wall time varied widely.

| `build-and-check`'s checks                | CPU time      | Wall time     |
| ----------------------------------------- | ------------- | ------------- |
| Before, for any change                    | 224 and 240 s | 111 and 166 s |
| After, for documentation on the skip list | 106 and 81 s  | 93 and 36 s   |

About 60% less CPU time. A change to a `.rs` file runs what it ran before, plus a check that takes no measurable time.
**CI minutes were not measured:** the lane could not read the run history. The job also spends time that this does not touch,
on installing Nix and fetching the dev shell, so its share of the saving is smaller than 60%.

### Task 279 final review

Nothing blocking. Each finding and what was done:

- **R1, R2** — a skip was accepted for a change to `Cargo.lock` or `flake.lock` with `rust_needed` true, and a missing hook passed as a
  skipped one: both fixed in 279.2, with the last two break-checks.
- **R3** — no `MASTER_PLAN.md` rows: the orchestrator adds them.
- **R4, R5, R8** — two loose claims about what compiles, and a comment's line breaks: fixed.
- **R6** — the cache premise, and a cache saved without clippy's output: reworded, and fixed in 279.3.
- **R7** — a `.rs` file under `.opencode/` would be called safe and then fail the check. No change: there is none, and failing is
  the right result, because the classification would then be wrong.

---

---

## Task 280 — Dependency Bump Round

**In v0.14.0** (2027-01-01). Every dependency update open as a Renovate pull request on 2027-01-01, except `x11rb` (`R280.1`)
and `lz4_flex` (`R280.4`), taken on one branch: the
merge queue takes one entry at a time at about 65 minutes each, and each merge makes the others' lock files stale. The
branch has one commit for each gate, so a failure still names the crate that caused it.

`vergen` is **not** on this list: Task 278 removed it. Nor is `zbus`: the lock files already held 6.12.0.

### Task 280 rulings

- **`R280.1`** (orchestrator, 2027-01-01) **`x11rb` 0.14 is declined for now** (#814; `R280.5` stops it being proposed again).
  `winit` 0.30 and `arboard` 3.7 both need 0.13, so every Linux build would compile two copies of `x11rb` and
  `x11rb-protocol`, and only `freminal-clipboard` would use the new one. Take it once both of them have moved.
- **`R280.2`** (orchestrator, 2027-01-01) `tauri-winrt-notification` 0.9.0 is taken. Its duplicate (0.8.1, through
  `notify-rust`) is in the lock files only, because `notify-rust` is built on macOS alone.
- **`R280.3`** (orchestrator, 2027-01-01) No lane is paused for the `lz4_flex` timing. Replaced by `R280.4`.
- **`R280.4`** (maintainer, 2027-01-01) **`lz4_flex` leaves the round** and waits by itself (#815, `280.C1`), so that the
  finished work can merge.
- **`R280.5`** (maintainer, 2027-01-01) **Every dependency held back because taking it would put two versions in the graph**
  gets an exact pin, a comment naming the blocker and a test that shows when it has cleared, and an `allowedVersions` rule
  in `renovate.json`. The pin alone is not enough: Renovate proposes updates to exact pins too.
- **`R280.6`** (maintainer, 2027-01-01) **No upstream issue is filed for `glow`.** freminal needs nothing from 0.18, so the
  hold costs nothing today. Its entries now separate what binds freminal (`egui_glow`'s requirement) from what does not
  (egui's own wgpu backend).

### Task 280 subtasks

- **280.1 — Rust 1.101.0 in CI.** The dev shell already had it, so every gate below ran on it. **Done** (2027-01-01).
- **280.2 — Lock maintenance and the direct floors**, in `Cargo.lock` and `fuzz/Cargo.lock`. Plain lock maintenance alone
  resolves every compatible update that has its own pull request, except `thiserror` (280.3); the floors in `Cargo.toml`
  are raised to match. `flate2` 1.2.0 adds `sirocco` and `adler32furious` to the lock files: an optional backend that is
  not enabled, so neither is compiled. **Done** (2027-01-01).
- **280.3 — `thiserror` 2.0.31**, in both cargo lock files. 280.2 resolved 2.0.30, one patch short of what Renovate asked
  for. **Done** (2027-01-01).
- **280.4 — `tauri-winrt-notification` 0.9.0**, which only adds `Toast::launch`. **Done** (2027-01-01). Checked by
  `check-windows` and nothing else: no notification has been shown with it on Windows.
- **280.5 — The flake inputs.** `nixpkgs`, `pre-commit-checks` and the three inputs beneath it. **Done** (2027-01-01):
  the package builds, and every hook passes over all files in the new dev shell.
- **280.6 — Review findings.** The duplicate-version notes in `Cargo.toml` follow the new lock file. **Done** (2027-01-01).
- **280.7 — Hold-backs (`R280.5`).** Four crates have this shape: `x11rb`, `harfrust`, `glow` and `smithay-client-toolkit`.
  The list, with each blocker, is in Task 299's stub (`PLAN_VERSION_150.md`), written in the same commit. **Done**
  (2027-01-01).
- **280.8 — What binds `glow` (`R280.6`)**, corrected everywhere it was described, and `280.C2` recorded. **Done** (2027-01-01).

### Task 280 cleanup entries

- **`280.C1` — `lz4_flex` 1.0.1 (#815).** **The timing is the only thing outstanding.** The benchmark needs a quiet machine: in two
  interleaved passes the unchanged 0.14.2 binary differed from itself by up to 374%, which is unusable rather than noisy.
  Everything else is done. 0.14.2 and 1.0.1 decode each other's output on 36,690 inputs, 200,000 corrupt blocks cause no
  panic, and freminal keeps compressed blocks in memory only. For one 256-row block, 1.0.1 runs 15% to 19% fewer
  instructions to compress and 1.5% to 9% fewer to decompress, and its output is the same size or up to 23% smaller. Those
  counts rule out a gross regression and do not replace a timing.
  **Scheduled:** its own pull request, #815, when the machine is quiet: run `bench_compressed_block_round_trip` on both
  versions in turn, then the fuzz replay, because the fuzz targets reach this code.
- **`280.C2` — `nix flake check` cannot pass.** Its hooks check runs cargo in a sandbox with no network. Found in 280.5, and
  the same on the commit this round started from. **Scheduled:** `FUTURE_PLANS.md` B.156.

---

## Task 281 — A Configured Shortcut Replaces the Default

**In v0.14.0** (2026-12-31), found by Task 82's lane (`82.C5`). A shortcut set under `[keybindings]` was added to the default one
instead of replacing it, for every action, while the Settings window showed only the new one.

**Impact:** a combination that a user believed to be free never reached the program in the terminal, because freminal still took
it.

### Task 281 activation pass

The four reported facts, checked against `e395091d`:

1. **Confirmed.** `BindingMap::apply_overrides` (`freminal-common/src/keybindings.rs`) calls `bind` and never removes the
   default. Only `"none"` and `""` call `unbind_action`.
2. **Confirmed, and wider.** `show_keybinding_row` (`freminal/src/gui/settings.rs`) shows the text from the configuration and asks the
   binding map only when there is none. So it also claims a combination that another action won.
3. **Confirmed.** `config_example.toml` says "Override the default key bindings". `KeybindingsConfig`'s comment and the Nix option say
   the same.
4. **Confirmed.** Each action takes one string, so there is no way to write "mine and not the default", nor "both".

Also found:

- **The order trap is real.** `overrides` is a `HashMap`, read in a different order in every run. Two actions given one combination
  already resolve at random today.
- **One action can be written twice.** Action names are read without regard to case, so `Copy` and `copy` are two entries for one
  action. Settings writes `copy` and leaves `Copy` in place.
- **`zoom_in` is the only action with two defaults,** `Ctrl+Equals` and `Ctrl+Plus`.
- **The menus and the command palette** already ask the binding map, so they follow the change by themselves.

### Task 281 rulings

- **`R281.1`** (maintainer) A configured shortcut replaces the default, for every action, with a changelog entry.
- **`R281.2`** (task lead) **Who gets a combination.** The result depends only on what is configured, never on the order it is read in:
  1. An action listed in `[keybindings]` has the combinations listed for it and no others. Its defaults are all dropped.
  2. A listed combination beats another action's default. That action loses this one combination and keeps the rest of its defaults.
  3. If two listed actions name the same combination, the action whose name comes first in the alphabet gets it. The other does not
     fall back to its default.

  The alphabet, because it can be explained in one line and checked by reading the file. The order of the lines is not kept by the
  map, and could not decide between two files.
- **`R281.3`** (task lead, **confirmed** 2026-12-31) An action also takes a list: `copy = ["Ctrl+Shift+C", "Ctrl+Insert"]`.
  Before this task a user could have the default and one of their own. Replacing alone would take that away, and would leave no way
  to keep both `zoom_in` defaults next to another key. It is a second form for the value of an existing option, not a new
  option. It has its own commit (281.2).
- **`R281.4`** (task lead) If one action is written with two spellings in one file, the lower-case one counts, and otherwise the first
  in byte order. A later file's entry replaces an earlier file's whatever the spelling, and Settings removes the other
  spellings when it writes one.
- **`R281.5`** (task lead) Settings shows what the binding map holds and nothing else: every combination, or "unbound".
- **`R281.6`** (task lead) Recording a combination in Settings takes it from every action that lists it, not only from the one that has it.
  Otherwise the next one in the alphabet could win it, and the action just recorded would show "unbound". The dialog names them all.

### Task 281: what a freed Ctrl+Shift+C does

It was expected to send `0x03` and interrupt the running program. **It does not.** freminal encodes Ctrl+Shift and a letter as
`ESC [ 99 ; 6 u`, with no kitty flags as well as with them; a test in `key_input.rs` pins the bytes. That sequence, written to an
idle prompt in a pseudo-terminal, left `9;6u` on the command line in bash 5.3 and in zsh 5.9. fish 4.10 gave no output to judge
by. The changelog, `config_example.toml` and `docs/configuration.md` say so.

### Task 281 subtasks

In order, one branch, no parallel work.

- **281.1 — Replace, and show what is bound.** _Scope:_ `freminal-common/src/keybindings.rs`, `freminal-common/src/config.rs`,
  `freminal/src/gui/settings.rs`, and tests in `freminal/src/gui/terminal/key_input.rs`. `apply_overrides` reads every entry first, then
  drops the defaults of every listed action, then binds by `R281.2`. An error leaves the map unchanged. `KeybindingsConfig::set`
  is the one way Settings writes a shortcut. One function in `settings.rs` turns the binding map into the text of a row and of
  the Tabs page's broadcast shortcut. **Done** (`6a1bfffc`). _Checked by breaking it:_ leaving the default bound fails 20 tests,
  showing the configured text in Settings fails 2, and dropping the alphabetical rule fails 3.
- **281.2 — Several combinations for one action.** _Scope:_ as 281.1, plus a new `freminal-common/src/shortcut_setting.rs` with
  `ShortcutSetting`, `lib.rs`, and `nix/home-manager-module.nix`. A single string means what it did. An empty list means none. Every
  entry of a list has to be a combination. Recording a combination in Settings that another action has takes only that one from it,
  where it used to unbind the action. A configuration with several bad entries now always reports the same one. **Done**
  (`ba24d42b`). _Checked by breaking it:_ a loser that drops its whole list fails 1 test, a recording that unbinds the whole holder
  fails 4, and checking the entries in map order fails 1.
- **281.3 — What users read.** _Scope:_ `config_example.toml`, `docs/configuration.md`, the comments of `keybindings` in `config.rs`, the
  Nix option's description and two changelog fragments, one for the change and one for lists. **Done.**

### Task 281 cleanup entries

- **`281.C1` — the welcome dialog names shortcuts that do not do what it says.** _Found:_ the activation pass, in
  `freminal/src/gui/welcome.rs`. It says that `Ctrl+Shift+M` hides the menu bar; that key opens the command history, and
  `toggle_menu_bar` has none. It says that `Ctrl+,` opens Settings; the default is `Ctrl+Shift+,`. _Impact:_ the first thing a new user
  reads is wrong, and a moved shortcut would make any fixed text wrong again. _Fix:_ take both from the binding map, and name
  the menu alone when there is no shortcut. _Verify:_ tests with the defaults, a moved shortcut and none. **Fixed** in
  this task, with two more false statements: where layouts are kept off Linux, and that a layout opens in a new tab.
- **`281.C2` — a shortcut on `Ctrl+X` never works.** _Found:_ while checking the example for 281.3. `egui-winit` turns `Ctrl+X` into a cut
  event, and `KeyInput::bound_action` looks up only key and copy events. _Impact:_ Settings shows the shortcut as bound, but the key goes to the
  program. On Windows, `egui-winit` also makes a cut of Shift+Delete and a copy of Ctrl+Insert, whatever else is held, so by the code a
  shortcut on those is lost as well, and `Ctrl+Shift+Delete`, the default of `reset_terminal`, with it. _Fix:_ take the key from the event's
  key record. _Verify:_ tests that feed those events with their records. **Fixed** in this task.
- **`281.C3` — Settings cannot record `Ctrl+C` or `Ctrl+X`.** _Found:_ with `281.C2`; the recorder ignores copy and cut events. _Impact:_ nothing
  happens when the keys are pressed; the file still takes them. _Fix:_ read both events in `scan_key_events`. _Verify:_ a test through the
  drawn tab. **Fixed** in this task.
- **`281.C4` — the window layer takes some paste keys before any shortcut is looked up.** _Found:_ in review of `281.C2`. On macOS it pastes on Cmd+V
  with anything else held, and on Windows on Shift+Insert with anything but Ctrl. _Impact:_ by the code, on macOS a moved `paste` still pastes on
  Cmd+Shift+V, which breaks `R281.1`, and another action set to one of these keys never runs. _Fix:_ ask the application first; a key that is a
  shortcut, or is being recorded in Settings, is passed on as a key. _Verify:_ tests of the decision for each platform. **Fixed** in
  this task. Cmd+Alt+V has no binding of its own, so it still pastes. Not yet pressed on a real macOS or Windows machine.
- **`281.C5` — the branch review's findings.** _Found:_ in the final review; none was blocking. _Fixed_ in this task: recording over a shortcut that
  hid one of `zoom_in`'s two defaults unbound `zoom_in`; on Windows, Settings offered Ctrl+C for Ctrl+Insert and could not record Shift+Delete, so
  the recorder now reads the key record; the keyboard's own Copy and Cut keys no longer run a Ctrl+C or Ctrl+X shortcut; the documents name the paste
  keys that still paste with nothing bound; the Nix example keeps both of `zoom_in`'s defaults; the confirm dialog names what a recording replaces;
  one comment and one test model follow the code. _Checked by breaking it:_ the first three fail 2, 2 and 2 tests.

---

## Task 282 — Font Zoom Belongs to the Tab

**In v0.14.0 (`R282.1`, maintainer, 2026-12-31).** Found by hand while validating v0.14.0: zooming seemed to zoom every
pane, moving the pointer to another pane undid it everywhere, and coming back restored it.

**The fault.** Each pane kept its own zoom, but a window has one font manager and draws every pane at one size. Each frame
took that size from the focused pane. So a focus change between two panes of different zoom resized and reflowed every pane
of the tab, and rebuilt the glyph atlas of every pane in the window. With focus follows mouse on, moving the pointer was
enough. The screen and `stty size` always agreed; no program was told a wrong size.

**The worse half: the zoom was lost without a word.** A new pane starts unzoomed and takes the focus, so splitting a zoomed
tab put the whole tab back to the configured size. Closing the pane that was zoomed did the same.

**Not new in v0.14.0, and not how it was first built.** Task 40 (v0.3.0) kept the zoom in the view state, which was then part of
`Tab`: it really was one zoom per tab, as its comment said. Split panes (58.3, `6da0cb8a`) moved the view state into each
pane, and the zoom went along unnoticed, with its comment unchanged. Focus follows mouse (Task 110) then made it show on
pointer movement. That a tab is drawn at its active pane's size was written down and tested for hidden tabs only. No test
asked what a focus change, a split or a closed pane does to the tab in view.

### Task 282 rulings

- **`R282.1`** (maintainer) — one zoom per tab. Zooming in any pane zooms every pane of that tab, and other tabs keep their
  own. A zoom per pane needs a font size per pane, which is a change to the renderer and not a fix; an option would cost the
  same work and the option on top.

### Task 282 measurement

One focus change in a tab split in two and zoomed in by four steps. The same test ran on the old code (the commit of 282.1)
and on the new:

| What one focus change does | Before               | Now           |
| -------------------------- | -------------------- | ------------- |
| Resizes sent               | One to **each** pane | None          |
| Glyph atlas rebuilds       | One in **each** pane | None          |
| Font size                  | From 16pt to 12pt    | Stays at 16pt |

- **The resizes and rebuilds stop, counted; the time saved is unmeasured.** `hidden_sizing_bench` cannot show it: it times the
  sizing pass and never touches the font manager or an atlas.
- **The sizing pass itself costs the same**, which is all that benchmark says. Best of 15 interleaved passes, old then new, at a
  load of 24 to 51: `steady/1x1` 3.72 and 3.86 ns (+3.6%), `steady/16x4` 1.290 and 1.258 µs (-2.5%). Single passes of one build
  differed by three times or more, so these are indicative only.
- The counts before are from a move with the directional keys. Hovering and clicking changed the font size on the old code
  too. The test covers both routes.

### Task 282 consequences

- **Moving between panes no longer resizes anything.** It does not follow that zoom is free: **switching between tabs of
  different zoom still rebuilds the glyphs**, because the window still has one font manager. It sends no resize once the
  hidden tab has been sized, since a hidden tab is sized at its own zoom beforehand.
- **Recordings hold fewer events, on purpose.** Each resize a pane handles is recorded as `PaneResize`, so a focus change used
  to add one for every pane whose size changed, and then the program's redraw. Those are gone because the resizes are gone.
  The focus move itself is still recorded, as a `WindowLayout`, and the format is the same. **This is not a fault in the
  recorder.**
- **Hidden-tab sizing is simpler.** It reads the tab's zoom. Before, it looked up the active pane, with a fallback for a tab
  without one.
- **The zoom actions are unchanged:** the same three, bound through `BindingMap`, and Ctrl with the wheel. No configuration
  option or page under `docs/` said whose zoom it was.

### Task 282 subtasks

1. **282.1 — One method syncs the window's font.** **Done.** `PerWindowState::sync_tab_font` holds what `update()` did inline:
   the display scale, the font size, and dropping the atlases when either changed. No behaviour change. It comes first so that
   the tests of 282.2 call the real decision and not a copy of it.
2. **282.2 — The zoom moves to the tab.** **Done.** `FontZoom` (`freminal/src/gui/font_zoom.rs`) is a field of `Tab`. Its delta is
   private, with `effective_size`, `adjust` and `reset`, so no code outside can read a raw delta again. It is named apart from
   `Tab::zoomed_pane`, which hides the other panes. The field in `ViewState` is deleted. The tests were written first and run
   on the old code: the focus change, the split, the close and zooming from either pane failed there.
3. **282.3 — Documents.** **Done.** This section, the roadmap, the changelog, and the two documents that described the old
   model: the hidden-sizing decisions in `DESIGN_DECISIONS.md` and the zoom row in `FUTURE_PLANS.md`. A third, the comment in
   `visual_preview.rs`, was corrected in 282.2 with the code, so the two never disagreed.
4. **282.4 — Final gate.** **Done.** The full suite, clippy, `cargo machete`, the documentation build and the Windows check pass.
   The review of the whole branch found nothing blocking. It corrected this section's history and scope, had the split test
   call the real split and not a copy of it, and asked for the test of a display scale change. It also found `282.C2`.

### Task 282 tests

Two existing tests changed because the model did, both in `hidden_sizing.rs`:

- The test of a hidden tab with one zoomed and one unzoomed pane set up what can no longer exist. In its place, a hidden
  split tab is sized at its zoom whichever of its panes is active.
- The test of a hidden tab whose font size cannot be measured keeps its assertions. Its name and set-up spoke of the active
  pane.

**Clearing the atlases was not tested at all.** With `clear_atlas` made to do nothing, the whole `freminal` suite still passed:
a check that seems to pass because nothing exercises the real path. A test now counts the clears through the atlas's layout
epoch, for every pane of every tab, and fails without them. Another does the same for a display scale change alone.

**Known gap: when in the frame the font is synced.** It must happen before anything reads `cell_size()`, or the first frame
after a switch to a tab of another zoom, or after a scale change, is laid out with the old metrics. (A zoom action sets the
font itself.) Deleting the call in `update()` does not compile, but moving it later does, and **no test would notice**: the headless window of the tests (`live_window.rs`) repeats the order of `update()`
by hand, and does not sync the font. Whoever reorders the top of the frame must keep the call ahead of the metrics.

### Task 282 cleanup entries

- **`282.C1` — One test stops a full run when the machine is busy.** _Found:_ the first full run of 282.1, at a load of 75 to
  120: `a_prompt_over_a_focused_menu_entry_leaves_it_alone` exceeded the 120-second limit. _Cause:_ one test draws a new window
  for each of 54 cases and takes 21.5 s alone, so it has little room when it gets a fraction of a core. It does not hang, and
  it succeeded alone three times. _Impact:_ three lanes (Tasks 276, 282 and 284) each lost a full run to it within a few hours,
  which is what one oversized test costs on a shared machine. **Fixed by `262.C2`** (#797, not in this branch), which splits it
  into six.
- **`282.C2` — A new tab or a loaded layout starts at the wrong size from a zoomed tab.** _Found:_ the final review, by reading
  `spawn_tab` (`tab_spawning.rs`) and `runtime_layout_spawn_size` (`layout_ops.rs`). Both use the cell size of the tab in view,
  but what they open is not zoomed. _Impact:_ the new programs start at the zoomed tab's grid and are resized on the next
  frames. Nothing is drawn wrong. Older than this task. _Fix and check:_ **`FUTURE_PLANS.md` B.148.** It is not done here
  because the right grid for a new tab is not the same numbers at another cell size: it has to be worked out from the window's
  area, which also corrects a new tab opened from a split one.

---

## Task 284 — The Search Bar's Damage Rect Misses Part of the Bar

**In v0.14.0** (2026-12-31). Found by hand during the maintainer's v0.14.0 validation: with a large scrollback, a search for
`\w` leaves the search bar's border drawn at its old size. Moving the pointer does not repair it; scrolling the buffer does.

The search bar is presented as a bounded region: only the pixels in `SearchBarFrame::paint_rect` are cleared, drawn and
presented. **Two separate faults made that rect smaller than, or beside, what the bar painted.** Only the second involves
resizing. The union of the old and new rects (`SearchDamageState::finish_overlay_frame`) is right, and was given wrong rects.

### Task 284 findings

- **Fault 1, on every frame since the rect was introduced: the bar's top and left edges were outside it.** This is the more
  important of the two. `expand_by_shadow_margin` added `Shadow::margin()` to the bar's rect, but that margin is **negative** on the
  sides the shadow is offset away from. The popup shadow is offset by `[6, 10]` with a blur of 8, so the rect **shrank**, by 6 pt
  at the top and 2 pt at the left, resize or not. The top and left borders lie in those strips, and the 1 px safety pad does
  not reach them. The function has one caller, the search bar, and it is the only use of `Shadow::margin()` in `freminal/src`.
- **Fault 2, on a frame that resizes the bar: egui reports a rect that is not where it drew.** egui 0.38.1 places an `Area` from
  **last frame's** size (`AreaState::left_top_pos`), then reports a rect made from the **new** size and the same pivot
  (`Prepared::end`). It asks for another frame only after a sizing pass, so a later resize gets none. For a `LEFT_TOP` pivot the size
  cancels out; the search bar's pivot is `RIGHT_TOP`.

Measured by drawing the real bar without a window, `x` in points, pane edge at 800:

| Frame                                  | Reported | Painted |
| -------------------------------------- | -------- | ------- |
| Grow, `1/2` to `1/90000`               | 453–806  | 480–835 |
| Shrink, `1/90000` to `1/2`             | 482–806  | 451–777 |
| Shrink, "No matches" to `1/90000`      | 453–806  | 431–786 |
| Settled, `1/2` (fault 1 only)          | 482–806  | 480–806 |
| Settled, any counter, `y` (fault 1)    | 10–76    | 4–76    |

What each direction of fault 2 leaves on screen:

- **Shrink strands a strip on the left.** The next frame's damage starts at the new left edge (482), so 451 to 482 is never erased.
- **Grow cuts off the right end** until the next frame: a partial present clips egui's shapes to the damage region. The
  overhang is stranded only if other damage in that frame widened the region.

"No matches" is **wider** than `1/90000`, so the maintainer's case is probably a shrink: the old left border stays behind.
A scroll repairs both faults because the terminal's own damage covers the stale pixels.

### Task 284 rulings

- **`R284.1`** (maintainer) A rule plus the one fix. No shared layer that remembers previous rectangles, and the other
  surfaces do not become bounded. The search bar is the only surface that is both bounded and placed late by egui. The others
  are presented in Full while visible, and pane title bars take their rect from `pane_rects`. The maintainer checked by hand
  that neither the command palette nor the command history shows the symptom.
- **`R284.2`** (orchestrator) Never by forcing Full.
- **`R284.3`** (orchestrator) Fault 1 is fixed here too, and recorded as a fault of its own.
- **`R284.4`** (orchestrator) The damage rect comes from the inner popup `Frame`'s own rect, united with its shadow's. The bar asks
  for a follow-up frame when the drawn and reported positions differ by more than one physical pixel; without that threshold,
  rounding could ask for frames forever.

### Task 284 subtasks

- **284.1 — This section and the `MASTER_PLAN.md` rows.** **Done.**
- **284.2 — Both fixes, with tests.** `search.rs`. **Done.**
  - `expand_by_shadow_margin` returns the rect united with the shadow-expanded one, so it can never be smaller than its input.
  - `show_search_bar` takes `paint_rect` from the popup `Frame`'s response, not the `Area`'s.
  - `changes_in` is zero when the drawn and reported top-left corners differ by more than one physical pixel, on either axis. The
    caller already passes it to `PaneRenderCache::request_repaint_after`.
  - Tests: everything painted lies inside `paint_rect` when growing, when shrinking and when settled; a resize asks for a frame at
    once, and that frame puts the bar back at its anchor; a settled bar does not ask; the shadow helper never shrinks a rect.
    Each fails without the fix it covers.
- **284.3 — The rule and the egui assumption.** `freminal-damage-model`, and A18 in `EGUI_UPGRADE_ASSUMPTIONS.md`. The rule names
  the blind spot of its own check: egui's `Popup` sets a pivot that a search for `.pivot(` does not find. **Done.**
- **284.4 — Changelog fragment.** **Done.**
- **284.5 — Close-out.** Review of the whole branch, full verification, the pixel harness and `check-windows`. **Done.**

### Task 284 break-checks

| Put back or removed                     | Tests that fail                                                   |
| --------------------------------------- | ----------------------------------------------------------------- |
| Fault 1, the shadow margin alone        | the settled bar, the resizing bar and the shadow helper           |
| Fault 2, the `Area`'s rect              | the resizing bar                                                  |
| The follow-up frame                     | the resize that asks for one, and the dead search thread          |
| The one-pixel threshold                 | the direct test of `is_out_of_place` only                         |

**The threshold is a precaution.** A settled bar's two positions agree exactly in every case tried (four panes, seven scale
factors), so without the threshold the bar would not ask for frames today.

One existing test changed. When the search thread dies, the bar grows to say "Search unavailable", so it now asks for a frame
that puts it back in place (`a_thread_that_dies_with_a_corpus_waiting_leaves_search_unavailable`).

### Task 284 cleanup entries

- **`284.C1` — a long test was killed at nextest's limit** in one of this task's full runs. The machine was overloaded, and the
  test does not draw a search bar. Added to `FUTURE_PLANS.md` B.134, which has the same cause in another test. **Scheduled there.**

### Task 284 final review

Nothing blocking. Every finding was fixed in 284.5:

- **R1** — this document's summary table had no row for the task.
- **R2** — A18 and a comment said that the reported rect is always where the next frame draws. It is not for a bar held at the
  window's edge, which asks for a frame that moves nothing. It asks once per resize and does not loop.
- **R3** — the follow-up is normally two frames in the real app, because egui adds one of its own to settle.
- **R4** — the changed search-thread test did not check that its frame comes at once.
- **R5 to R8** — a missing entry in the break-check table, context menus described too broadly in the skill, a reference to a
  subtask this branch does not have, and the heading of B.134.

**Not seen on a screen.** The pixel harnesses pass but do not draw the search bar, and nobody has yet looked at the fix in a real
window. The steps: fill the scrollback, search for `\w` with Regex on, then change the query so that the counter gets wider and narrower.
The border must be whole each time, without scrolling.

---

## Task 285 — A Release Sets the Patched Version on the Advisories It Fixes

Status: **In progress** (2026-12-31). Nothing set `patched_versions` on a published advisory when its
fix shipped: no workflow and no skill mentioned it, and five advisories in a row were left without
one. The changelog already carries the data (`advisories` on an entry, folded into
`changelog/vX.Y.Z.toml`), so that file stays the only list of what a version fixes. This task makes
that input reliable, checks it against GitHub, and has Deploy write the result back.

### Task 285 findings

- **The default `GITHUB_TOKEN` cannot write advisories.** The update endpoint needs the "Repository
  security advisories" permission (write), and a workflow's `permissions:` block has no key for it.
  `security-events` covers code scanning alerts only. This is from GitHub's documentation; it has not
  been tried in a run.
- **Reading needs no permission.** GitHub documents the list endpoint as usable without
  authentication when only public resources are requested, and an unauthenticated request returned all
  19 published advisories. The Actions token itself has not been tried; if GitHub refused it, the
  check could read without one. Only 285.4 needs a credential.
- **`patched_versions` is inside the `vulnerabilities` array**, and a PATCH replaces the array. A
  request holding only the changed field would drop the package, the range and the functions.
- **All five unpatched advisories have a closed range** (each ends in `<= 0.13.4`).
- **The guard this task was asked for could not have caught every gap.** The request was a guard over
  `security` entries. `GHSA-93vx-v3f5-73cq` is patched in 0.13.4, but its entry shipped as
  `kind = "fixed"` and named no advisory, so a rule about `security` entries never looks at it. The
  guard is kept (285.1b), but the rule that closes the gap is the wider one in 285.2: every published
  advisory is named by some version file or listed as unfixed in the newest one.
- **`cargo xtask changelog check` is not the "Changelog fragment" job.** That job runs
  `changelog require-fragment`. `check` runs in `ci.yml`'s "Run the other checks in devShell" step,
  and first in `cargo xtask precommit`. The guard goes into `check`.

### Task 285 rulings

- **R285.1 — CI may write `patched_versions` to published advisories** (maintainer). Nothing else: not
  the range, the text, the severity or the state.
- **R285.2 — An open-ended range fails the step, naming the advisory.** Narrowing a range is a claim
  about which versions are vulnerable, which is the maintainer's to make.
- **R285.3 — A `security` entry names an advisory or says why there is none**, in
  `no_advisory = "<reason>"`. The reason says which kind of case it is: a RustSec advisory in a
  dependency is not one of freminal's own advisories and never gets such an id.
- **R285.4 — A version file lists the published advisories it does not fix**, in
  `unfixed_advisories`, each with a reason. An id that is also in an entry's `advisories`, or that
  GitHub already shows a patched version for, is an error.
- **R285.5 — A GitHub App of its own writes the advisories** (maintainer). Not a personal token, which
  is tied to a person and can expire unnoticed between releases. What it must be is below.

- **R285.6 — An advisory listed as unfixed must say that this version is affected** (Q285.1, ruled
  2026-12-31). One whose range stops before the version being shipped tells its users that they are safe
  when they are not, and the release is the moment that becomes false. False security information is
  worse than a blocked release. The message gives the two ways out: extend the range, or move the id to
  the entry that fixes it. The check never edits a range (R285.2).
  - A range that only starts later is right for an unfixed advisory: this version's users are safe.
  - **For 0.14.0:** `GHSA-p9g4-j987-jq97` has the range `>= 0.1.1, <= 0.13.4`. Task 276.8 is its fix. If
    that ships in 0.14.0, name the id in its changelog entry and nothing else is needed. If it does not,
    the id goes in `unfixed_advisories` and the release PR fails until the maintainer extends the range
    on GitHub to include 0.14.0. The same holds for any of the other four whose fix is held back.
  - **`GHSA-fmj8-8hwq-32r9` is named nowhere yet.** The fragment for its fix (Task 276.0) must name it.
  - **The 0.14.0 rehearsal was not a live check.** A 0.14.0 was folded in a scratch copy and `check` ran
    against a stub `gh` loaded with the ranges and patched versions of the 19 real advisories, as read on
    2026-12-31. It failed on exactly those two ids, and passed once both were listed as unfixed with
    their ranges extended. It shows that the rules fit the real data. It says nothing about GitHub's
    answers, either token or the writes, and the advisories may have changed since.
  - An advisory that stays open needs its range extended for every release. An open-ended range would
    avoid that, but the release that fixes it then fails until the range is closed (R285.2).

- **R285.7 — A draft advisory is named by its id** (ruled 2026-12-31). The id exists from the moment the
  draft is created, so naming it satisfies the guard and the link works once it is published.
  `no_advisory` is for an entry that has no advisory at all. This replaces the neutral reason text that
  285.6 first prescribed. The check still refuses an unpublished id, so a draft is published before the
  release, and a withdrawn one is caught then.

### Task 285: what the GitHub App must be

This is the requirement to audit the App against, not a record of how it was set up. The App is
created by the maintainer; until then nothing here exists.

| Item                   | Must be                                                                                     |
| ---------------------- | ------------------------------------------------------------------------------------------- |
| Installed on           | `fredsystems/freminal` only ("Only select repositories", one entry)                         |
| Repository permissions | "Repository security advisories": read and write. GitHub adds "Metadata": read to every App |
| Other permissions      | None: no other repository permission, no organization or account permission                 |
| Webhook                | Off                                                                                         |
| Environment            | `security-advisories` on `fredsystems/freminal`, deployments limited to tags matching `v*`  |
| Environment variable   | `SECURITY_ADVISORIES_CLIENT_ID`, the App's client ID                                        |
| Environment secret     | `SECURITY_ADVISORIES_APP_PRIVATE_KEY`. Never a repository or organization secret            |

- **How the token is made.** The Deploy job mints an installation token with the pinned
  `actions/create-github-app-token`, with `owner: fredsystems` and `repositories: freminal`. The token
  lasts at most an hour and is passed to `gh` as `GH_TOKEN` in the one step that needs it.
- **The token holds everything the App holds.** With no `permission-*` input set, the action asks for
  every permission of the installation. The pinned version declares no such input for repository
  advisories (`permission-security-events` is code scanning). Its source passes an undeclared one
  through, but that is undocumented, so nothing here relies on it. The App's own permission list is the
  limit, which is why it must hold nothing else.
- **A missing credential fails the job.** With an empty client ID, or an empty key and no
  `id-token: write` permission, the action stops with an error. The job must not be given
  `id-token: write`.
- **Check the environment's `v*` rule; do not assume it.** A workflow run that names an environment
  which does not exist creates it, with no restriction. If a release ran before the maintainer made it,
  it is there but open to every branch.
- **The `site-sync` App must not be reused.** Giving it this permission would put it in every token
  minted from that App without narrowing, and its key is also available to `main`, not only to `v*`
  tags.

### Task 285 subtasks

- **285.1a — The `no_advisory` field and the released data.** Done (2026-12-31). Scope: `xtask/src/changelog/schema.rs`,
  `xtask/src/changelog/release.rs`, `changelog/v0.13.0.toml`, `changelog/v0.13.2.toml`,
  `changelog/v0.13.3.toml`, `changelog/v0.13.4.toml`,
  `changelog.d/notifications-dbus-unknown-header.toml`, `changelog.d/zbus-advisory.toml`,
  `CHANGELOG.md` (by `changelog render` only).
  - `Entry` gains `pub no_advisory: Option<String>` after `advisories`, `#[serde(default)]`.
  - `entry_problems` reports: `no_advisory` together with a non-empty `advisories`; `no_advisory` on an
    entry whose kind is not `Security`; a blank `no_advisory`; and the published-text rules on it, as
    for `details`.
  - `push_entry` writes it after `advisories`, and its doc comment lists it.
  - It is not rendered and not exported to `site-data`: it is a note for the check, not for users.
  - Data: the seven `security` entries without an advisory get a reason (texts below). The symlink
    entry in `v0.13.4.toml` gets `advisories = ["GHSA-93vx-v3f5-73cq"]`; its kind stays as published.
  - Verification: `cargo nextest run -p xtask`, clippy, `cargo xtask changelog check`,
    `cargo xtask site-data --out target/site-data`.
- **285.1b — The guard.** Done (2026-12-31), once the branch had #799, which names the advisory in
  `changelog.d/url-detection-freeze.toml`. Scope: `schema.rs` and the changelog fixtures and tests.
  `entry_problems` reports a `Security` entry with neither field, in a fragment or a version file, and
  the message names both ways to fix it.
- **285.2 — `cargo xtask advisories check`, read-only.** Done (2026-12-31), against fakes and a stub `gh`: it
  makes no request until a release is being prepared, so its first real read is the 0.14.0 release PR.
  A new `xtask/src/advisories/` module.
  `ReleasedVersion` gains `unfixed_advisories`, a list of `{ id, reason }`; `changelog check` validates
  it offline (id pattern, a real reason, no duplicate, no id that an entry of the same file fixes).
  The online command reads the published advisories through `gh` and fails, naming each id, when:
  - a published advisory is named by no version file and not listed as unfixed in the newest one;
  - an id this version names is not published, does not have exactly one vulnerability with the package
    `freminal`, has a different patched version already, or has a range that is open-ended or contains
    this version;
  - an id an earlier version names still has no patched version;
  - an id listed as unfixed has a patched version, or a range that stops before this version (R285.6);
  - an id is named by both the newest file and an earlier one;
  - an id an earlier version names has a patched version that is not a version, or is later than that file;
  - an id an earlier version names, or that is listed as unfixed, does not have exactly one vulnerability
    for `freminal`.

  Versions compare by SemVer precedence, and a range that does not parse is an error.

  It applies when the workspace version, without its pre-release part, equals the newest version
  file's: the changelog is folded, so a release is being prepared, whether or not the version is bumped
  yet. When the workspace is ahead it makes no request and says that it checked nothing and why; when
  it is behind, that is an error. It runs as a step of `ci.yml`'s `build-and-check` job, which
  `ci-success` needs.
- **285.3 — `cargo xtask advisories apply <VERSION>`.** Done (2026-12-31), against fakes and a stub
  `gh`; never run against GitHub. VERSION must be exactly the workspace version, and its GitHub release
  must be published. That one read uses the job's own token (`RELEASE_READ_TOKEN`), which has
  `contents: read`, so the App needs no "Contents". Runs every rule of 285.2 before the first
  write. A problem with an id this version names stops everything, with nothing written. Any other
  problem (an advisory published since the release was prepared, say) does not hold back the patched
  versions, because the tagged tree can no longer be changed to answer it: the writes are made and the
  command then fails, naming it. Per id: skip when the patched version is already this one; otherwise
  send the whole `vulnerabilities` array as it was read, with that one field changed, read the advisory
  back and compare every other field except `updated_at`. Any difference fails, names the field and
  stops before the next id. It also prints the advisory as it was before the write, and says that a
  re-run will not find the damage: the patched version is then already right, so a re-run skips that
  id and ends green. A person has to restore the field.
- **285.4 — The Deploy job.** Written (2026-12-31), **not exercised live**. Its own job after `release`, only for `v*` tags, in the
  `security-advisories` environment, with `permissions: contents: read` and without
  `continue-on-error`, so a failure turns the run red and the job can be re-run alone once its cause is
  fixed. It checks out the tag, mints the token and runs `cargo xtask advisories apply` for the tag's
  version. A missing credential fails the job and never skips it. **Built and tested against a stub
  only:** the stub proves the logic, not the credential. It has never authenticated, and its first real
  run is the first release after the App exists; this entry stays marked "not exercised live" until
  then.
- **285.5 — Tests against a stub `gh`.** Done (2026-12-31), with 285.3: same value, different value,
  missing id, closed since the list was read, 403, 404, 422, a write refused between two others and the
  re-run after it, a lost read-back, a response that drops a credit, a CWE or a field, and a whole run
  through `gh`'s command line twice, the second writing nothing. What the stub cannot prove:
  - that the real token is accepted;
  - that GitHub takes the `vulnerabilities` array exactly as it returns it (an unknown key or a null
    could be refused with 422, which writes nothing);
  - that GitHub leaves every other field alone. If it recomputes one, `apply` reports damage and stops
    after that one advisory;
  - what it does on a repeated write. `apply` never sends one.
- **285.6 — The skills.** Done (2026-12-31): `freminal-release` (the step, and what a failure means) and
  `freminal-changelog` (`no_advisory`, `unfixed_advisories`).

Order: 285.1a, 285.2, 285.3 with 285.5, 285.6, 285.4, 285.1b. The branch can merge before the App
exists; a release published without the App is still published, and its run ends red.

The reasons 285.1a writes:

| Entry                                       | `no_advisory`                                                                                                                 |
| ------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| v0.13.0, malformed color sequences          | `Fixed in freminal's own code; no advisory was published for it.`                                                             |
| v0.13.2, OSC 52 write past the cap          | `Tightens the existing clipboard limit in freminal's own code; no advisory was published for it.`                             |
| v0.13.3, config file readable by you        | `Hardens file permissions in freminal's own code; no advisory was published for it.`                                          |
| v0.13.3, named pipe under a graphics name   | `Fixed in freminal's own code, behind a setting that is off by default; no advisory was published for it.`                    |
| v0.13.3, content in debug and trace logs    | `Changes what freminal's own debug and trace logs record; no advisory was published for it.`                                  |
| `notifications-dbus-unknown-header.toml`    | `The flaw is in the zbus dependency and has its own advisory, RUSTSEC-2026-0724; freminal has none for it.`                   |
| `zbus-advisory.toml`                        | `The flaw is in the zbus dependency and has its own advisory, RUSTSEC-2026-0740; freminal has none for it.`                   |

### Task 285 branch review

One reviewer over the whole branch. No path was found that changes a second field, or that ends green
after a failed write.

| Finding                                                                | Disposition                                                                |
| ---------------------------------------------------------------------- | -------------------------------------------------------------------------- |
| R1 `apply` could name a version that is not out                        | Fixed: exact workspace version, and the GitHub release must exist          |
| R2 a failure at the first id said nothing was written                  | Fixed                                                                      |
| R3 a write that does not show yet was reported as damage               | Fixed: its own failure, and a re-run is right                              |
| R4 another package's vulnerability blocked a release                   | Fixed: only the freminal one is judged                                     |
| R5 no path for an advisory that is still a draft                       | Fixed: R285.7, in `freminal-release`                                       |
| R6 the check does nothing on a patch release before its bump           | Fixed: the skill runs it after the bump. Deploy already refused such a tag |
| R7 unrelated PRs fail between the release merge and the beta bump      | Kept, with the way out in the message and the skill                        |
| R8 an advisory listed as unfixed whose range says this version is safe | Fixed: R285.6                                                              |
| R9 a failed first read had no test                                     | Fixed                                                                      |
| R10 the Actions token has never read the list                          | 285.C1                                                                     |
| R11 one id named by two version files                                  | Fixed: a blocking problem naming both                                      |
| R12 any text passed as an earlier patched version                      | Fixed: it must be a version, and no later than the file naming it          |
| R13 a pre-release version file                                         | Fixed: a clear error                                                       |
| R14 an edit made between the read and the write                        | Documented in the code; GitHub offers no conditional write                 |
| R15 the advisory from before goes to a public log                      | Fixed: the fields an anonymous reader may not see are left out             |
| R16 a build cache in the job that holds the token                      | Fixed: removed                                                             |
| R17–R20 comment, skill coverage, skill wording, a line with no effect  | Fixed                                                                      |

A second pass over those fixes, 285.1b and R285.6 found nothing that blocks. All fixed: the range rule also
refused a range that starts after the release (S1); the message for an unaccounted advisory left out one
already fixed by an earlier release (S2); the draft path collided with the guard (S3, settled by R285.7); the release lookup
relied on a permission the App does not have (S4); and the advice after a write that does not show, the
fields printed to the public log, and gaps in the skill and in the 285.2 rules above (N1–N5).

### Task 285 cleanup entries

- **285.C1 — The Actions token has never read the advisory list.** Found by the branch review (R10).
  Impact: if GitHub refused it, the 0.14.0 release PR would be blocked until CI is changed. GitHub
  documents the request as needing no permission, and it works unauthenticated, so this is unlikely.
  Approach: if the step fails with 403 or 404, read without a token. Verification: the step in the
  0.14.0 release PR says how many advisories it checked. Scheduled: the 0.14.0 release PR, where the
  step first makes a request.

---

## Task 286 — Prune Superseded Build Units

**In v0.14.0** (2027-01-01). Nothing garbage-collects `target/`. Cargo collects the registry and source cache under
`~/.cargo`, and `cargo clean` is all-or-nothing or `-p` per package, with **no stale-only mode**. Artefacts are keyed by a
fingerprint of their inputs, and every generation is kept so that returning to a previous input set reuses the cache
rather than rebuilding. That is defensible when artefacts are small. Freminal's integration test binaries are about
126 MB each and there are 157 of them in `freminal-terminal-emulator` alone, so a few generations cost tens of
gigabytes in one worktree, and the largest found held over 200 GB.

Measured on 2027-01-01, before any pruning:

| Worktree       | Stale units    | Stale size | Live units | Live size |
| -------------- | -------------- | ---------- | ---------- | --------- |
| `freminal-82`  | 2,293          | 214.4 GB   | 452        | 28.2 GB   |
| `freminal-262` | 762            | 28.4 GB    | 452        | 28.0 GB   |

An earlier guess that Task 278's `vergen` removal caused the churn was **wrong**: Task 278 is an ancestor of the branch,
and every unit was created within one day.

**Editing source is not the cause either**, though this section first said it was. Measured on freminal on 2027-01-01
with the all-features test build: editing `freminal-common` and `freminal-terminal-emulator` recompiled seven crates and
added **no** unit, because cargo rebuilds into the same directory. Changing the workspace version added **206**. In two
older worktrees the repeated units differ in their dependencies' fingerprints, and further down in toolchain and
third-party versions. What produced the 2,293 units in `freminal-82` was not traced; the tool does not depend on
knowing.

### Task 286 rulings

- **`R286.1`** (maintainer, 2026-12-31) "Schedule it." The pruning itself was run by hand to recover the disk; the
  deliverable is the tool, not the recovery.
- **`R286.2`** (orchestrator) Liveness is asked of cargo, never guessed. A heuristic on modification times would be the
  one computation whose mistakes destroy work rather than cost a rebuild.
- **`R286.3`** (orchestrator, 2027-01-01) Reporting is the default and `--delete` acts. Both modes run most of the
  builds CI runs, so both write whatever cargo writes to `target/`, lock files and timestamps included: stable cargo has no option
  that reports the live units without building. The code says so, so that nobody later takes it for an oversight. The
  live-build check runs first, and a failing cargo command stops the run.
- **`R286.4`** (orchestrator, 2027-01-01) Keep by default; delete only what is provably superseded. A unit may be deleted
  only if it belongs to a first-party crate, shares its crate and kind with a unit cargo named in this run, and is not
  itself named. The first wording of 286.1 removed everything cargo did not name, which treats unknown as stale.
- **`R286.5`** (orchestrator, 2027-01-01) Live is defined by the eight measured commands, a plain `freminal` build, and the
  GL, X11, Wayland and Windows builds where their toolchain is present, with a printed note where it is not. The set is
  printed on every run.
- **`R286.6`** (orchestrator, 2027-01-01; not about subtask 286.6) "Same kind" in `R286.4` means more than the same crate
  and record name. That simpler form was tried and was not enough: clippy leaves a record under the same name as the real
  binary, and cargo names clippy's, so three live binaries looked superseded. What the unit holds and how it was
  configured are compared too, and binaries are also matched by hard link. Do not simplify this back.
- **`R286.7`** (maintainer, 2027-01-01) The tool gets `--only-when-warm`, and **nothing drives it for now**: a weekly
  systemd unit was considered and declined, and no timer, hook, CI step or `cargo xtask ci` step was added. Subtask
  286.6 stays open. The flag guarantees that an unattended run cannot turn into a build. An idle worktree is the one
  nobody has built in, and it gains no generations either, so declining is the right answer there. The tool stops cargo
  at the status line it prints on stderr when it **starts** on a crate (`Compiling`, `Checking`, `Documenting`). The
  first version waited for the JSON message with `fresh: false`, which comes only when the crate is **done**: with only
  `freminal` out of date that was up to 42 s later, so the flag paid the cost it exists to avoid. Found in review of
  the pull request. Stable cargo has no other signal before the work; the JSON message is still a second trigger, for a
  status line that is not recognised. Every command of the set but the two
  `gl-pixel` ones was measured to print the line first. A progress bar forced on in the user's cargo configuration could
  hide the line, so the tool turns it off. A run that declines
  says so and why, and cannot report the superseded units, because the live set is then incomplete. Done in this task.
- **`R286.8`** (orchestrator, 2027-01-01) Paths follow the same principle as units: only
  `target/debug/build/<first-party crate>/<hash>/` is in scope, and every other path under `target/` is left alone
  without being listed. This replaced a check for one directory by name, which protected nothing once that directory
  was gone. `target/debug` and `target/debug/build` may not be symbolic links either: that is checked before cargo runs
  and again before the units are read. A unit containing a link, or anything else that is not a regular file,
  is not understood and is kept, so nothing outside
  `target/` can decide what is deleted.

### Task 286 findings

- **Cargo's JSON does not name every live unit.** On a freshly built tree, 13 of 676 first-party units were missing from
  it: the `xtask`, `chrome_gallery` and `hello` binaries (966 MB) and ten rustdoc records. Cargo names a built binary only
  by the path it is hard-linked to, `target/debug/<name>`. 286.1 as first written would have deleted all 13. This is why
  `R286.4` is comparative.
- **Crate and record name are not enough to say "same kind".** Clippy's unit for a binary has the same record name as the
  real one, and cargo does name clippy's. Compared on those two alone, all three live binaries still looked superseded.
  Kind therefore also covers what the unit holds (library, metadata, linked file, nothing) and its features, profile,
  target, path and compile kind. That only narrows what may be deleted.
- **A binary is matched to its unit by hard link**, so that old generations of binaries can be recognised too.
- **What can still be lost is a rebuild.** Some units left by commands outside the set look like old generations of a
  named one: `cargo check` and an editor's background check (identical records to clippy's), `-p <crate>` builds, the
  extra passes of a local `cargo xtask ci`, a skipped group, or another toolchain. Deleting one costs a rebuild. The tool
  prints this, and the cargo version it ran, every time.
- **Runs of build scripts are kept.** Their records hold no configuration, so two of them cannot be told apart.

### Task 286 subtasks

- **286.1 — `cargo xtask prune-target`.** **Done.** Runs the commands of `R286.5` with cargo's JSON output, collects
  the units under `target/debug/build/<crate>/<hash>/` they name, and reports or deletes the superseded ones by
  `R286.4`. Restricted to first-party crates (`freminal*`, `xtask`, `portable-pty`, `filedescriptor`) so no third-party
  cache is touched.
- **286.2 — Refuse to run against a live build.** **Done.** Deleting units under a running cargo is the one case where a
  wrong liveness set breaks something. A process counts when the program file it runs is cargo, a cargo subcommand or a
  compiler and it works in the worktree, **not** by a bare `pgrep`: a bare match caught the orchestrator's own shell and
  reported two builds that did not exist. The deletion also holds cargo's own lock files, so no build can start during it.
  Cargo runs in a process group of its own, and the whole group is killed when the run is interrupted (SIGINT,
  SIGTERM or SIGHUP), declines, or cannot read cargo's output, even if the process that was started has already ended. A cargo
  that ends by itself has normally waited for its own jobs, and is not followed by a kill. Accepted limits: one killed
  from outside can leave compilers that then finish on their own, and a process that outlived cargo and kept its output
  open would keep the run waiting, though an interrupt still ends it. Nothing in this build does that.
- **286.3 — Reporting, with sizes, is the default.** **Done.** It runs most of the builds CI runs and deletes nothing. It is
  how a reviewer checks the liveness computation without losing a day to rebuilds. The eight commands took 4 min 51 s on
  an empty `target/` and about 2 s on one just built, so on a tree in use it is nearly free.
- **286.4 — Never touch anything that is not a build unit.** **Done.** The scan reads only
  `target/debug/build/<first-party crate>/<hash>/`, and the one function that deletes checks again that the path has
  exactly that form and is reached through no link (`R286.8`). A private directory, a scratch tree or someone's notes
  under `target/` is safe without being named.
- **286.5 — Verification.** **Done.** Deleting was exercised on a copy of the source outside every worktree, with two full
  generations made by a version change. It removed 687 units (59.6 GB) and kept the 698 live ones; nothing outside
  `debug/build` changed, a planted directory that is not cargo's survived, and a run during a live `cargo clippy` was refused.
  Running the whole command set afterwards compiled **no** crate. Nine of the 687 came from a plain
  `cargo clippy --workspace`, a command outside the set: the rebuild cost described above. After a prune,
  `cargo build -p xtask` must also compile **nothing**. This section first expected exactly one crate; that one would
  have been `xtask` itself, its live binary deleted by the rule `R286.4` replaced.
  Confirmed on a real worktree of 114 GB on 2027-01-01: 377 units (28.3 GB) deleted, 698 (59.6 GB) live, 47 (908.4 kB)
  kept unmatched, and `cargo build -p xtask` then compiled nothing.
- **286.6 — Decide where it is driven from.** Open. The standing rule is that nobody should have to remember a command.
  Candidates: the existing disk check, a pre-commit stage, or `cargo xtask ci`. It must not run automatically in a
  worktree it would interrupt, which rules out the unconditional forms of all three.

**Not in scope:** reducing the churn. Keeping every generation is cargo working as designed.

### Task 286 cleanup entries

- **286.C1 — The log line for a command printed its whole environment.** Found by the orchestrator in the confirmation
  run; older than this task. `run_with_trace` in `xtask/src/main.rs` logged the `Debug` form of the command builder.
  Impact: a cross-check command sets `PATH`, so its line ran to several thousand characters, and `prune-target`'s table
  was lost among them. Scope: that one function, which every `xtask` command outside the fuzz tooling logs through.
  Nothing parses or asserts on the text; the fuzz commands have their own log line. Approach: log the program and its
  arguments only, in the form the fuzz commands use, for the start and the failure line alike. Verification: a test
  checks that the arguments are shown and the environment is not. Status: fixed in this task, in the commit that adds
  this entry.

---

## Task 287 — A Commit Hook for the Spelling Gate CI Enforces

**In v0.14.0** (2027-01-01). CI runs `typos`. No pre-commit hook does. The spelling hook is **`codespell`**, a different
tool with a different dictionary and, decisively, a different tokenizer: it reads a long `snake_case` identifier as one
unknown token and passes it, while catching the same word standing alone. `typos` splits the identifier.

So a misspelling inside a test name passes every commit hook and every check `agents.md` made mandatory, and fails CI.
That is what happened to Task 285, whose branch was reported verified and then failed `build-and-check` on a single test
name. The diagnosis was neither "the gate was inert" nor "the file was skipped": `typos` was present and working, and
`codespell` did examine the file and pass it. The gate that would have caught it was simply never run, because
`cargo xtask ci` was not among the checks the lane ran and the mandatory list did not require a spelling gate at all.

**Already done, outside this task:** `cargo xtask lint-typos` and `cargo xtask check-docs` are steps 4 and 5 of the
mandatory verification suite in `agents.md`, with the tokenizer asymmetry written out.

### Task 287 rulings

- **`R287.1`** (orchestrator) A hook that runs `typos` directly, **alongside `codespell` and not replacing it**. The
  dictionaries differ; each catches words the other misses.
- **`R287.2`** (orchestrator) **No path exclusions.** `typos` reads 1,769 files including `Documents/` and
  `CHANGELOG.md`, and covering a docs-only commit is the point.
- **`R287.3`** (orchestrator) **`lint_typos()` must not be called from the `xtask-check` hook**, which was the first
  proposal. That hook carries a documented invariant in `flake.nix`: nothing it runs may read a denylisted file, and its
  denylist must stay identical to `is_safe_path` in `ci.yml`, "so that a test that starts to read one of them would not
  otherwise be missed in both places". `typos` reads those files. Worse, a docs-only commit skips that hook, so the
  documents `typos` most needs to cover would be exactly the ones it never saw.

### Task 287 subtasks

- **287.1 — Add the hook.** `typos` 1.53.0 is already in the dev shell, so no new flake input is needed. **Done**
  (2027-01-01): the hook runs bare `typos` over the whole tree and takes no file names, because the hooks' global
  `extraExcludes` hides 47 files that CI's run lists, and a path named explicitly ignores `typos.toml`.
- **287.2 — Verification.** A commit carrying a misspelling inside a `snake_case` identifier must be rejected by the
  hook, not merely by CI. Task 285's own failure is the obvious case to pin. **Done** (2027-01-01): a commit attempt
  adding that test name is rejected by `typos` and passed by `codespell`; so is one that touches only `assets/`, which
  `extraExcludes` hides from hooks that take file names.

---

## Task 288 — The Markdown Gate CI Does Not Run

**In v0.14.0** (2027-01-01). `agents.md` states that a markdown change must pass both the pre-commit hook's config and
the repository's stricter `.markdownlint-cli2.yaml`, run by `cargo xtask lint-markdown`. **Nothing in CI runs the
second.** Verified directly:

- No workflow mentions markdownlint or `lint-markdown` at all.
- The `build-and-check` devShell step runs `changelog check`, `lint-typos`, `vt check` and `test-decoder`.
- The only markdown gate anywhere in CI is the pre-commit hook, and its `args` point at `precommit-base`'s shared
  config in the Nix store, which sets `MD033: false` and `MD060: false`.

So **MD033 and MD060 are enforced nowhere in CI**. MD060 is table-column alignment — the rule that makes every plan
document table row width load-bearing. A row one character too wide reaches `main` with CI fully green, and then fails
the next person's local `cargo xtask ci`. Roughly thirty such rows were hand-checked while closing v0.14.0, none of it
machine-enforced.

### Task 288 rulings

- **`R288.1`** (orchestrator) The fix belongs in freminal's CI, not in `precommit-base`. That config is shared across
  several repositories and its relaxations may be right for them.

### Task 288 subtasks

- **288.1 — CI runs `cargo xtask lint-markdown`.** The config `agents.md` names becomes the config that gates. Expect it
  to find existing violations; fixing those is part of the subtask, since a gate that has to be landed broken is not
  landed. **Done** (2027-01-01): `build-and-check`'s devShell step runs it. It found no violations in 87 files, and it
  rejects a misaligned table row and inline HTML that the shared config passes.
- **288.2 — Reconcile the two configs, or record why they differ.** Two markdown configs with different rule sets is
  defensible only if a reader can tell which one applies where. `agents.md` currently tells them to satisfy both, which
  is the safe instruction and an awkward one. **Done** (2027-01-01): reconciled. `flake.nix` overrides the markdownlint
  hook to use `.markdownlint-cli2.yaml`, so the hook, `cargo xtask lint-markdown` and CI share one config, and
  `direnv.MD`, which neither read because of its extension, is now `direnv.md`.

### Task 288 cleanup entries

- **`288.C1` — `lint-markdown` reads markdown inside `.git`.** _Found:_ verifying Task 276's `276.0` branch, on the first run
  after 288.1 made `cargo xtask lint-markdown` a CI step. _Impact:_ 319 failures, **all of them in untracked notes under
  `.git/`**, while every tracked file passed — 88 files, 0 issues. The glob excludes `target`, `.direnv` and `node_modules`
  but not `.git`, and markdownlint-cli2 is given globs rather than file names, so it never asks git what is tracked.
  CI never sees it, because a fresh clone has no markdown under `.git/`; a local `cargo xtask ci` does, which is worse —
  the gate fails for one developer and not for the machine, which is how a check gets ignored. _Fix:_ add `!.git` and
  `!**/.git`, with the reason stated in the doc comment. _Verify:_ the same run that failed now reports 88 files, 0 issues.
  **Fixed** in its own pull request, not in Task 276's.

---

## Task 289 — A Reported Working Directory Is Bounded and Shared

**In v0.14.0** (2027-01-01). Found while working on Task 276, and older than it. Freminal keeps a working directory in
every command block, taken from the directory the program last reported. Two faults compounded:

1. **The reported path had no length limit** short of the 1 MiB cap on the whole sequence.
2. **Every command block owned a copy**, and every snapshot built after a block changed cloned all of them again.

Only the number of blocks was capped (the scrollback limit, 10,000 by default). One long report followed by ordinary
prompt marks multiplied the path by the number of blocks, until the kernel ended the process and every pane with it.
The directory did not have to exist and no option had to be on.

Two sequences set the directory: OSC 7 (`file://` and `kitty-shell-cwd://`) and ConEmu's OSC 9;9. OSC 133 carries none;
its `A` marker only captures the directory reported before it.

### Task 289 measurement

Peak resident memory of a release build: one OSC 7 report, then _n_ OSC 133 `A` marks, with a snapshot every 250 marks
and a 4 GiB limit on the address space.

| Reported path   | Prompt marks | Before                   | After    |
| --------------- | ------------ | ------------------------ | -------- |
| 4,096 bytes     | 1,000        | 17.8 MiB                 | 7.0 MiB  |
| 4,096 bytes     | 10,000       | 131.7 MiB                | 13.9 MiB |
| 1,048,000 bytes | 1,000        | 2.69 GiB                 | 9.6 MiB  |
| 1,048,000 bytes | 2,000        | allocation failed, 4 GiB | 9.6 MiB  |
| 1,048,000 bytes | 10,000       | allocation failed, 4 GiB | 16.6 MiB |

The first two rows are the sharing alone, since the path is at the cap. The last three are the cap: the path is refused.
Task 276's own measurement, which reported the fault, retained about 2.5 GiB at 1,000 marks and also reached 4 GiB at
2,000.

### Task 289 rulings

- **`R289.1`** (orchestrator) The cap is **4,096 bytes**, for every sequence that reports a directory.
- **`R289.2`** (orchestrator) An over-long path is **ignored, never shortened**. A shortened path names a different
  directory, which is worse than naming none.
- **`R289.3`** (task lead) "Ignored" means what it already means for every other refused report: the stored directory is
  **cleared**, so that freminal falls back to the shell process's real one. Keeping the previous directory would leave a
  wrong one in place.

### Task 289 subtasks

- **289.1 — Cap the reported path.** **Done** (2027-01-01): `MAX_REPORTED_CWD_BYTES`, applied in `apply_reported_cwd`,
  the one function that stores a report from either sequence. It counts the decoded path, not its percent-encoded form.
  Tests cover the limit and one byte over it for all three forms of report.
- **289.2 — Share one copy.** **Done** (2027-01-01): the handler and `CommandBlock::cwd` hold an `Arc<str>`. A shell
  reports its directory before every prompt, so a report that repeats the current directory keeps the existing copy.
  `TerminalSnapshot` is unchanged. The test compares the address of the text in every block of 50 snapshots, and finds
  one.
- **289.3 — Branch review.** **Done** (2027-01-01): no blocking finding, six others, all fixed: the changelog claimed
  more sharing than there is, the fuzz oracle did not check the new limit, `289.C1` had no home, and three wording
  points.

**What is left.** Only consecutive reports of the same directory share a copy: `/a`, `/b`, `/a` holds `/a` twice, and so
does a refused report between two good ones. A program that changes directory at every prompt therefore keeps 4,096 bytes
per block, about 41 MB at the default 10,000 blocks and 410 MB at the largest scrollback limit, 100,000. Snapshots no
longer multiply that. A table of every directory seen would not lower it, since a program can send distinct paths.

**Fuzzing.** `terminal_state` reaches both sequences and the blocks, but it could not find this fault: nothing it checks
looked at a block's directory. Its command-block oracle now refuses one over `MAX_REPORTED_CWD_BYTES`, beside the same
check on the marker's `aid`. An input may be 32 KiB, so a path over the limit fits in one.

### Task 289 cleanup entries

- **`289.C1` — the shell history path has no length limit of its own.** _Surface:_ the search for the same shape in
  289.2. _Impact:_ small. OSC 1338 stores one path per pane, up to the 1 MiB sequence cap, and each snapshot copies it;
  it is not kept per block, so it does not multiply. _Scope:_ the OSC 1338 arm of `handle_osc`. _Approach:_ the same
  cap. _Verification:_ a boundary test. _Status:_ not fixed here; scheduled as `FUTURE_PLANS.md` B.151.

The other program-supplied string in a command block, the marker's `aid`, is one copy per block but already limited to
128 bytes (`MAX_FTCS_AID_LEN`), so it is bounded.

---

## Task 292 — A Toast That Is Already Showing Is Not Shown Twice

**In v0.14.0** (2027-01-01). The maintainer saw duplicate "Clipboard updated" toasts when opencode copies a selection on
its own. One copy there is three OSC 52 writes, as a recording of the session shows:

```text
ESC ] 52 ; c ; dGVzdGluZyBvdXQ= ST
ESC ] 52 ; p ; dGVzdGluZyBvdXQ= ST
ESC ] 52 ; c ; dGVzdGluZyBvdXQ= ST
```

Each write raised its own toast. The toast stack now notices a toast that is already showing, restarts its lifetime and
makes it the newest.

### Task 292 corrections to the starting facts

- **The recording proves what the application sent, not which freminal code ran.** It holds the bytes from the program. It
  says nothing about which toasts were raised or drawn.
- **"Copied to clipboard" never comes from OSC 52.** The task was handed over with the claim that it does. That text is
  freminal's own copy notice (a selection copied by the user). An OSC 52 write says "Clipboard updated", which is what the
  maintainer confirmed having seen.

### Task 292: what each write does

The `c` writes set the clipboard and the `p` write sets PRIMARY, where the platform has one. One policy,
`allow_clipboard_write` (default: the active pane of the focused window), covers both. A write that is refused, or that
names only selections the platform lacks, raises no toast.

The toast carries only the number of bytes, so the `c` and `p` toasts read exactly the same: "An application copied 11
bytes to the clipboard." For a `p` write that text is inaccurate, and was before this task. All three toasts are therefore
one toast now, and the merge hides nothing they said. The wording stays as it is (`R292.6`,
`292.C1`).

### Task 292: a count that is not fully explained

The maintainer runs Wayland under Hyprland, which offers PRIMARY, so the code predicts **three** toasts for one copy.
**Two** were reported. This was not resolved. Candidates, none of them confirmed:

- identical wording makes two of the three look like one event;
- one toast was evicted from the stack, or overlapped another;
- the PRIMARY write did not reach the backend, so it raised nothing.

The end-to-end test shows that three toasts are raised when both selections are available, and that one is shown. It does
not show what happened in the reported session.

### Task 292 rulings

- **`R292.1`** (maintainer) Coalesce in the toast stack, for every toast, not only for OSC 52. Two toasts are the same when
  their kind, title, detail and whole placement are equal, the origin pane included. Keyed toasts stay out: an OSC 99
  notification belongs to the program that sent it, and has its own replace.
- **`R292.2`** (maintainer) OSC 52 toasts and `NotificationRequest` carry the pane they came from. Without it, the same words
  from two panes would merge and one pane would go unheard.
- **`R292.3`** (maintainer) OSC 52 toasts stay centered in the window. The origin gives them an identity and does not move
  them.
- **`R292.4`** (task lead) A repeated toast moves to the newest place on the stack. 292.3 first left it where it was, and
  the branch review showed why that is wrong: "enabled", "disabled", "enabled" ended with "disabled" as the last line; a
  message repeated often enough held the first place and could keep newer toasts from ever being drawn; and a toast that
  had just been repeated was still the first to be evicted. The cost is that it changes place when others are showing, and
  that in a window without room for the whole stack a repeat can take a toast out of view and let an older one in.
  Accepted by the maintainer.
- **`R292.5`** (maintainer) The slower push is **accepted: 47 ns before, 72 ns after, so 25 ns more**. It is paid once for
  each toast raised, never for each frame, and in full only when five toasts are already showing. Against a frame of
  16.7 ms that is not a cost. The +54% is large only because the thing measured is tiny; the 15% threshold stands in for a
  real cost, and here there is none. Same reasoning as `R262.8`.
- **`R292.6`** (maintainer, 2027-01-01) The toast for a write to PRIMARY **keeps its wording for now**. It says "An
  application copied N bytes to the clipboard", which is wrong, and was wrong before this task: coalescing did not introduce
  it. Correcting it, to "Primary selection updated" for example, would make its text differ from the clipboard toast. The
  three writes of one copy would then no longer be one toast but two, which is most of what prompted the task. The choice is
  one toast with the wrong wording on record, over accurate wording and two toasts. The price is known: on Linux a user is
  not told that their primary selection was written as well as their clipboard.
- **`R292.7`** (maintainer) The slower repeat is **accepted: 46 ns before, 58 ns after, so about 12 ns more** (+28%). It is
  paid once for each repeat, never for each frame, and it buys not redrawing every window when nothing visible changed.

### Task 292 subtasks

- **292.1 — Guard and benchmark first.** **Done** (2027-01-01, `5914abf2`): a test that an origin does not move a toast the
  window places, and the `toast_push` benchmark (none covered a push).
- **292.2 — Carry the origin.** **Done** (2027-01-01, `4075d63e`): OSC 52 writes and blocked reads, OSC 9 / OSC 777,
  finished commands and program-status notices. Only "Test Notification" in Settings has none, since no pane caused it.
- **292.3 — Coalesce.** **Done** (2027-01-01, `29b86a72`): `ToastStack::refresh_repeat`. A repeat does not play the entry
  animation again. It wakes the windows that draw toasts, because a toast that had begun to fade returns to full opacity
  (292.7 narrowed this to a repeat that changes what is drawn). A toast past its lifetime that no frame has removed yet is not reused.
- **292.4 — Branch review.** **Done** (2027-01-01, `f715fe2f`): no blocking finding, eleven others, all handled.
  - The place on the stack (`R292.4`).
  - Reset Terminal in an ended pane had its own "already shown" check, which skipped the push and so never restarted the
    timer. It is gone, with `has_toast_at`, which nothing else used.
  - "Paste blocked" now names the pane the paste was for.
  - The changelog claimed too much; the toast skill and six comments were out of date.
  - Tests were added for a repeat after a hover, for eviction, and for `reach` in the comparison.
  - The PRIMARY wording had no entry (`292.C1`), and this section had no measurement.

- **292.5, 292.6 — Record.** **Done** (2027-01-01, `e7190362`, `5b190659`): this section, `R292.5`, and the renumbering to B.153.
- **292.7 — Second review.** **Done** (2027-01-01, `3f43a070`): a fresh reviewer over 292.4, whose changes no one else had read.
  Nothing blocking, nine findings, all handled.
  - Two behaviours had no test that could fail, which the reviewer proved by breaking them: that Reset Terminal restarts the
    toast, and that moving a toast wakes the windows. Both have one now.
  - A repeat wakes the windows only if the toast moved or looks different. Holding Reset Terminal, or a program repeating
    one message, no longer costs every window a frame each time.
  - Two older faults, `292.C2` and `292.C3`.
  - Comments, the toast skill and the changelog now mention the move.

- **292.8 — Third review.** **Done** (2027-01-01, `3ec4ae59`): the same reviewer over 292.7. One blocking finding and four
  nits, all fixed.
  - **292.7 lost clicks when two windows were open** (`292.C4`).
  - Reset Terminal asked for an extra frame that showed nothing new. The stack's change record wakes the windows instead.
  - The order of the clipboard work for a hidden window is tested, a test that could not fail now can, and two comments
    were tidied.
- **292.9 — Fourth review.** **Done** (2027-01-01, `0b8cc187`): the same reviewer over 292.8. Nothing blocking, two nits:
  a test that a held Reset Terminal key owes no extra frame, and a comment's wrapping.
- **292.10 — Record.** **Done** (2027-01-01, `c538892c`): the follow-up reviews and the final measurement.
- **292.11 — Guard the push benchmark.** **Done** (2027-01-01, `68500a62`): `R292.5` and `R292.7` rest on `distinct` and
  `repeated` timing different work, which nothing checked. They did differ. Two tests now hold them to it; what can break
  them is under the measurement.
- **292.12 — Record.** **Done** (2027-01-01, `a3e23b72`): `R292.7`, and what keeps the two push benchmarks apart.
- **292.13 — Record.** **Done** (2027-01-01): `R292.6`, and the commit of each fix in the cleanup entries.

Three tests failed before 292.3 and pass after it: `a_repeated_toast_is_shown_once_and_lives_from_the_repeat`,
`a_repeat_brings_a_fading_toast_back_and_wakes_the_windows`, and the end-to-end
`one_copy_sent_as_three_osc52_writes_shows_one_toast`, which feeds the three sequences above through the emulator, the
frame's drain and the toast routing.

`replacing_with_identical_content_records_no_change` is unchanged. It is about a keyed replace, which does not go through
the new code.

**Consequences.** Copying the same thing twice, or pressing "Test Notification" twice, refreshes the toast and shows no
second one. Toasts that are about no pane (recordings, layouts, settings, broadcast input, errors) carry none, so the same
one raised from two windows is one toast. Every window draws the same stack, so it is seen in both.

**Fuzzing.** None added. The change decides what the GUI does with a toast it was already going to show; it parses nothing
and takes no size or count from a program. The stack is capped at five, so the comparison is bounded.

### Task 292 cleanup entries

- **`292.C1` — a write to PRIMARY says it went to the clipboard.** _Surface:_ working out whether the three toasts read
  alike. _Impact:_ small: the text is wrong for a write to PRIMARY alone, and was before this task. _Scope:_
  `Osc52ToastEvent::Wrote` and `osc52_toast_text`. _Approach:_ name the selection that was written. One opencode copy would
  then show two toasts, one for each selection, which is why `R292.6` keeps the wording for now. _Verification:_ a test of
  the text for each selection, and the end-to-end test's expectation. _Status:_ decided in `R292.6`: not changed here,
  scheduled as `FUTURE_PLANS.md` B.153.

- **`292.C2` — a click could act on a toast that had just moved under the pointer.** _Surface:_ second review. _Impact:_ a
  press in the same frame as a move was resolved against the new layout, so it could dismiss another toast, or tell a
  program its OSC 99 notification was clicked. Eviction and expiry could always cause it; `R292.4` made it easier. _Fix:_
  the press is resolved against what the window last drew. A press on a toast that had not been drawn yet does nothing.
  _Status:_ fixed in 292.7 (`3f43a070`), with tests.
- **`292.C3` — a clipboard toast from a window that gets no frames woke nobody.** _Surface:_ second review; older than this
  task. _Impact:_ with `allow_clipboard_write = "all"`, a write from a hidden window raised its toast after the pass had
  already woken the other windows, so it could expire unseen. _Fix:_ `on_frame_withheld` wakes the others afterwards, and
  not the hidden one. _Status:_ fixed in 292.7 (`3f43a070`). The choice of windows is tested, and since 292.8
  (`3ec4ae59`) the order of raising and waking; the call itself is not, since it needs a live window handle.
- **`292.C4` — a frame of another window lost a click on a toast.** _Surface:_ third review. _Impact:_ the press was kept on
  the stack, which all windows share, so a frame of window B ended a press held in window A. A fallback hid most of it
  until 292.7 removed that, after which clicks were often lost with two windows open, the buttons of OSC 99
  notifications included. _Fix:_ each window keeps its own press, beside the layout it last drew. _Status:_ fixed in 292.8
  (`3ec4ae59`). The test fails on 292.7.

### Task 292 measurement

Release builds of `5914abf2` and `f715fe2f`, each in its own tree, run in turn on an idle machine. Another program loaded the
machine during the second "after" run, so the figures it touched are not used and a third pass was made.

| Benchmark                              | Before (1 / 2 / 3)       | After (1 / 2 / 3)        | Change                       |
| -------------------------------------- | ------------------------ | ------------------------ | ---------------------------- |
| `toast_push/distinct`                  | 47.6 / 46.8 / 46.6 ns    | 73.6 / 72.4 / 71.6 ns    | **+54% to +55%**             |
| `toast_push/repeated`                  | 46.6 / 46.4 / 45.8 ns    | 49.5 / 72.7 / 49.0 ns    | +6% to +7%; pass 2 not valid |
| `toast_layout/every_window/5`          | 1.138 / 1.122 / 1.100 us | 1.108 / 1.095 / 1.101 us | -3% to 0%                    |
| `toast_layout/mixed/5`                 | 716 / 705 / 683 ns       | 697 / 686 / 679 ns       | -3% to -1%                   |
| `drain_window_commands_steady`         | 219 / 207 / 209 ns       | 205 / 204 / 210 ns       | -6% to 0%                    |
| `drain_window_commands_reports`        | 1,002 / 989 / 980 ns     | 991 / - / 982 ns         | -1% to 0%                    |
| `program_status_watch_steady`          | 179 / 177 / 176 ns       | 180 / - / 177 ns         | +1%                          |
| `program_status_watch_one_change`      | 222 / 219 / 218 ns       | 225 / - / 218 ns         | 0% to +1%                    |
| `program_status_watch_flood_256`       | 1.407 / 1.406 / 1.409 us | 1.445 / - / 1.453 us     | +3%                          |
| `program_status_watch_flood_evict_256` | 3.668 / 3.824 / 3.490 us | 3.529 / - / 3.516 us     | -4% to +1%                   |

292.7 and 292.8 changed the push again, so it was measured again on the final code (`0b8cc187`) in two more passes. Another
program loaded the machine during the first "before" run, which is not used.

| Benchmark             | Before (pass 5) | After (4 / 5)  | Change   |
| --------------------- | --------------- | -------------- | -------- |
| `toast_push/distinct` | 46.3 ns         | 72.0 / 72.1 ns | **+56%** |
| `toast_push/repeated` | 45.5 ns         | 58.2 / 58.1 ns | **+28%** |

**Two results are over the 15% threshold.**

**A toast that repeats nothing.** It reproduced in every pass: pushing a toast that repeats nothing onto a
full stack takes 25 to 26 ns longer. That is the comparison with the five toasts already there, and the benchmark makes it as
dear as it can be (equal lengths, and titles that differ only in the last character). It is paid once for each toast raised,
never for each frame. Accepted in `R292.5`.

**A toast that repeats one already showing** takes about 12 to 13 ns longer, 58 ns against 46 ns. It was within the threshold
after 292.4 (49 ns). The rest is 292.7 working out whether the repeat changes what is drawn, and it pays for itself: when
nothing changes, no window draws a frame for it. Accepted in `R292.7`.

**What keeps the two push benchmarks apart.** The fixture in `toast_layout_bench.rs` cycles through eight titles
(`PUSH_TITLES`) on a stack that holds five (`MAX_TOASTS`), and fills it with one push for each entry of `SPECS`, also five.
These constants are not tied to each other, so the tests of the fixture check the result:

- **`distinct` starts repeating if `MAX_TOASTS` reaches the number of titles**, by raising the one or cutting the other. The
  cycle then comes back to a title that is still showing. Growing `SPECS` does not cause this: the stack still holds five,
  so the first title is long evicted when the cycle returns to it.
- **`repeated` starts with a new toast if `SPECS` outgrows `MAX_TOASTS`.** Filling the stack then evicts the title it
  repeats, so its first push adds a toast, and only the later ones refresh it.

The tests push sixteen times, two rounds of the titles. One `repeated` push would prove nothing: the toast it repeats starts
as the oldest, so evicting it and adding it again leaves the same titles as a refresh.

---

## Task 294 — A Dead Last Pane Strands Its Window

**In v0.14.0** (2027-01-01), by the maintainer's decision. They typed `exit` in the only pane and got a blank window that
neither a key nor the compositor's close could remove. **Not pushed until their hands-on smoke check passes** (below).

### Task 294 findings

The close was requested and refused on every frame. The event loop was healthy throughout: 423 frames in about 10 seconds.

1. **The command never finishes.** bash and zsh report a command as finished from the _next_ prompt, and after `exit` there
   is none. The last command block stays `Running`. `exec` and a killed shell do the same.
2. **The close is requested.** `process_dead_panes` reports that the window must close.
3. **The close guard refuses it**, counting the ended shell's `exit` as a running command, and queues its prompt.
4. **The prompt is never drawn.** The frame returned before any drawing whenever the last pane had ended, so the next frame
   asked for the close again. The compositor's close goes through the same guard.

**Two halves, neither enough alone:**

- **The wrong refusal is old and has shipped.** It probably dates from the guard itself (v0.9.0); only v0.13.4 was run. There
  it showed a prompt with a Force Close button: annoying, but answerable.
- **The stranding is new and unreleased.** `265.C7` (`2286b6e2`) made a pane's wish to close permanent, so that a poll by
  a caller that closes nothing does not lose it. That is correct in itself. It also removed the one frame on which the
  prompt could be drawn, which turned an answerable prompt into an unanswerable one.

A correct change exposed a latent fault. Without this task, v0.14.0 would have been the first release to strand a window.

**A second route led to the same dead end through different code:** unsaved Settings edits, in a window whose last shell
exits. Found by reading, then confirmed by running it: `main` strands there too.

**Not affected:** a pane or tab that is not the window's last, Ctrl-D, `SIGHUP` at an idle prompt, and closing at an idle prompt.

**fish closed cleanly, and is not at fault.** In a recording of `exit`, fish sends `C` and then `D;0`; bash and zsh send `C`
and nothing after it. fish has a hook that runs after every command (`fish_postexec`), even one that ends the shell. So
fish lacks no marker, and bash and zsh are the ones that leave the command open. There is no parity gap to file.

**Do not "fix" this in the shell scripts instead.** Having bash and zsh send `D` as they exit would be more exact, but could not
replace this fix, because no shell can report its own `exec` or being killed.

### Task 294 rulings

- **`R294.1`** (orchestrator) Fix both: which panes count as running, and what a refusal does. **A refusal must leave the user
  able to answer it.** The guard's policy is unchanged.
- **`R294.2`** (orchestrator; confirmed by the maintainer, `R294.5`) Declining the close leaves the ended pane
  held, showing its last output, as `--hold` does. The next key closes it.
- **`R294.3`** (orchestrator) `294.C1` goes to Task 262, in v0.14.0, as `262.C10`.
- **`R294.4`** (orchestrator) `294.C2` does not go to Task 262: it is a window-sizing fault, and that task is a styling
  retrofit. It is `FUTURE_PLANS.md` B.155.
- **`R294.5`** (maintainer) `R294.2` stands: declining a close and losing the output would be worse than an inert pane. But it
  was justified by `--hold`, and that obliges the same behaviour: the kept pane must say that its program ended, and allow
  scrolling, searching and copying. That is `294.C3`, fixed by Task 296.
- **`R294.6`** (task lead) A prompt whose reason has gone is withdrawn: every program it lists has ended, or the Settings window
  that held the edit has closed. A last pane that was only waiting for the answer then closes its window. Settings being
  open with nothing unsaved is **not** enough: a slider dragged past the saved value would quit freminal mid-drag.

### Task 294 subtasks

- **294.1 — Both halves.** **Done** (2027-01-01, `508d767e`). `pane_command` (`close_guard.rs`) answers `Nothing` for an ended
  pane, and every scope of the guard asks it. `last_pane_ended` (`frame_drain.rs`) keeps the window drawn while a question
  about closing it waits, for the frame path and the frameless one alike. A kept pane with no PTY thread left records its
  size instead of logging an error on every later frame.
- **294.2 — Branch review.** **Done** (2027-01-01). Nothing blocking; four should-fix findings and five nits, of which seven are
  fixed in `99e9c63a` and two are `294.C3`:
  - R1, a regression in 294.1: an edit settled in Settings left its question behind, and the window then stayed open for it.
    The question is withdrawn, and the Settings window wakes the window that asks.
  - R2 and R3: a prompt went on listing a program that had ended, and the guard counted one that had ended since the last pass.
  - R4: the changelog said "always". R7: comments that no longer held. R8: a test that draws the prompt over an ended pane.
  - R9, older: confirming a settled question could discard an edit made since from another window. Closed by R1's fix.
  - R5 and R6: `294.C3`.
- **294.3 — Second review, of 294.2.** **Done** (2027-01-01). Nothing blocking; two should-fix findings and four nits, all fixed:
  - S1: three lines of 294.2 had no test. Each now sits where it is tested and both passes share it: `close_ended_panes`,
    `FollowUpFrame::request_for_held_close` and `end_settings_session`.
  - S2: the window closed as soon as the draft matched the saved config, even for a moment. Now `R294.6`.
  - S3 to S6: this section's count, its reason for the welcome window, its claim about the breaks, and a comment's wrapping.
- **294.4 — Third review, of 294.3.** **Done** (2027-01-01). Nothing blocking or should-fix; four nits, all fixed: the question
  is worded to stay true after Apply, closing a hidden Settings window wakes its owner, the session's end releases the owner
  itself so that no caller can do it too early, and the welcome-window line above the smoke steps. **These last fixes
  (`58849a24`) are tested but have had no review**, by the orchestrator's decision: the full suite passes on them, and `exit`,
  the declined close over `sleep` and the three Settings runs were repeated on their build.
- **294.5 — The maintainer's smoke check.** Open. It gates the push.

**How it was proved.** Ten deliberate breaks each fail at least one test: an ended pane counted again, the early return
restored, declining that keeps nothing, an ended program left in the prompt, a settled question kept, a clean draft taken
for a closed Settings window, no wake when Settings closes, a frame requested while the prompt waits, no poll before the
guard, and an over-broad fix under which nothing ever counts as running.

The release build was then driven under a private headless sway, in every scenario that stranded and every one that must
still refuse. The whole set last ran on `a571a304`. With a prompt waiting the
process used no measurable CPU in 5 seconds; `main` used about 4 seconds of CPU time in the same 5.

**Fuzzing.** Not applicable: no parser, cap or buffer invariant changes. The state is GUI life cycle, covered by the tests.

### Task 294 smoke check

One monitor is enough for every step. Step 4 needs two freminal windows, and steps 9
and 10 the Settings window beside the terminal.
Use the release build of this branch and the repository's own file, in which the close guard is on:

```bash
<path to the build> --config /home/fred/GitHub/freminal/config.toml
```

The line that matters is `enabled = true` under `[close_guard]`, which is also the default. No step needs another value. A
welcome window opens first if you have never dismissed it; dismiss it. Start freminal again for each step,
from another terminal, so that you can see whether the process ends: the other terminal's prompt comes back.

**Before you start: an empty gap inside a prompt is not a failure of this fix.** On a dark theme the sentence inside these prompts
is drawn in a dark colour and cannot be seen. That fault is older than this task, is on `main` too, and is `262.C10`. In steps
6 to 8 the title still says what is asked. In steps 9 and 10 the missing sentence is the whole question, so you see a box with
a title and buttons and nothing between them. Judge those steps by whether the box appears and answers, not by its text.

**Must close:**

- **1. One pane.** Type `exit`. _Pass:_ the window goes and the prompt comes back. _Fail:_ a blank window stays, or a "Close —
  Running Commands" prompt appears.
- **2. Two tabs.** Ctrl+Shift+T, type `exit`, then `exit` again. _Pass:_ the first closes one tab and leaves the other shell
  usable; the second closes the window. _Fail:_ the first takes the whole window, or the second leaves it blank.
- **3. Two panes.** Ctrl+Shift+| to split, then as step 2. _Pass and fail:_ as step 2, for panes.
- **4. Two windows.** Ctrl+Shift+N, type `exit` in one. _Pass:_ that window goes, and the other still runs what you type. _Fail:_
  the first stays blank, or both go.
- **5. Ctrl-D, and a hang-up.** Press Ctrl-D at an empty prompt. Start again, run `echo $$`, and from another terminal
  `kill -HUP` that number. _Pass:_ the window goes both times. _Fail:_ it stays, or a prompt appears.

**Must still refuse.** The most important steps: they fail if the fix lets everything close.

- **6. The compositor's close on a running command.** Run `sleep 600`, then close the window with your compositor's key. _Pass:_
  "Close — Running Commands" appears; Escape dismisses it and `sleep` still runs (Ctrl-C returns to the prompt). _Fail:_ the
  window closes at once, or nothing visible happens.
- **7. The same, confirmed.** As step 6, then Ctrl+Enter or Force Close. _Pass:_ the window goes. _Fail:_ it stays, goes blank,
  or asks again.
- **8. The pane-close key.** Split, run `sleep 600`, press Ctrl+Shift+W. _Pass:_ the prompt appears, and confirming closes only that
  pane. _Fail:_ the pane closes without asking, or the other pane goes too.

**A refusal that can be answered.** This is the second route, and it can be reached by hand:

- **9. Unsaved Settings.** Press Ctrl+Shift+, and untick "Enable Ligatures" on the Font tab. Do **not** press Apply or OK: they
  write to the file. Go back to the terminal window and type `exit`. _Pass:_ "Close — Unsaved Settings" appears over the last
  output. Then, in order:
  - Escape: the prompt goes, and the terminal stays with its last output. _Fail:_ it goes blank, or the prompt comes straight back.
  - Any letter: the prompt appears again, because the edit is still unsaved. _Fail:_ nothing happens, or the window closes.
  - Ctrl+Enter: both windows go and the process ends. _Fail:_ either window stays.
- **10. The edit undone instead.** As step 9 up to the prompt, but leave it unanswered and go to Settings. Tick "Enable
  Ligatures" again. _Pass:_ nothing closes, and the prompt stays. Then close the Settings window. _Pass:_ the terminal window
  goes too, by itself. _Fail:_ the terminal window goes while Settings is still open, or stays after it has closed.

**Also known:** on this branch, after Escape in step 9 the terminal looks like a live shell but is not one, and cannot be
scrolled, searched or copied from. That is `294.C3`, fixed by Task 296.

### Task 294 cleanup entries

`294.C1` and `294.C2` were found while checking this task and are on `main`.

- **`294.C1` — emphasised text is invisible on dark themes.** Moved to **Task 262** as `262.C10`, in v0.14.0 (`R294.3`).
- **`294.C2` — the Settings window stays stretched after a resize while it is not focused.** Moved to `FUTURE_PLANS.md` **B.155**
  (`R294.4`).
- **`294.C3` — a pane kept by declining the close is not what `--hold` keeps.** _Surface:_ the branch review.
  - _What a `--hold` pane does today:_ its PTY thread outlives the program. It prints a line saying that the program ended and
    how, and goes on answering scrolling, searching, copying and resizing. The next key closes the pane.
  - _What this pane does:_ its PTY thread ended with the program, because nothing said then that the pane would be kept. Its
    last screen stays and the next key closes it. Nothing says that the program ended, and scrolling, searching and copying
    do nothing. A resize does not reflow the text.
  - _The gap:_ the exit line, and a thread that still answers.
  - _Impact:_ only after declining the unsaved-settings question, but then a dead pane passes for a live shell.
  - _Scope:_ the PTY thread's end for a pane without a hold policy, and the GUI's handling of a pane it keeps. Not the guard, and
    not when a window closes.
  - _Approach, not ruled:_ let that thread go on serving the pane as for `--hold` until the GUI drops it, and write the exit line
    once the pane is kept. A pane that simply closes must not close later, or leave a thread behind.
  - _Verification:_ on a kept pane, the exit line shows, and scrolling, searching and copying work, in a test and by hand; a pane
    that closes at once leaves no thread.
  - _Status:_ **closed by Task 296**, in v0.14.0, with the approach above.

---

## Task 296 — A Held Pane Behaves Like a Held Pane

**In v0.14.0** (2027-01-01), by the maintainer's decision: a wart new in this version is fixed in it. It closes `294.C3`.
**Its smoke check, below, passed on 2027-01-01.**

Declining to close a window whose last program has ended keeps the pane (`R294.2`). That pane passed for a live shell: nothing
said that its program had ended, and it could not be scrolled, searched or copied from. `R294.5` requires it to be what
`--hold` keeps.

### Task 296 design

**There is one kind of held pane.** `--hold` already had everything needed; the other pane only lost its PTY thread too early.
Now that thread goes on serving either pane after its program ends, through the same code.

- **When the program ends,** the thread tells the GUI to close the pane at the same point as before. It no longer ends there. It
  waits for the GUI, and answers scrolling, searching, copying and resizing meanwhile.
- **When the user declines the close,** the GUI sends `InputEvent::KeepEndedPane`, and the thread writes the line that `--hold`
  writes. It does so once, however often the user declines. A pane started with `--hold` already shows the line and ignores it.
- **When the pane goes,** its thread ends with it: the pane owns the only lasting senders of the input channel, and the thread
  ends when that channel closes.
- **Until it is kept, a pane gets no background work.** Its history is neither compacted nor wrapped while it waits to be
  dropped. That work starts once the pane is kept.
- **The exit status can arrive after the output has ended.** A closing pane does not wait for it, which would delay the close.
  It is looked for when the line is written, within the 500 ms that `--hold` allows.

**What this costs.** The thread of a pane that closes now lives until the GUI's next pass drops the pane, and no longer ends by
itself. In one headless run that took 20 ms. While a close question waits, a job the program left in the background stays
attached to the terminal, as in a `--hold` pane.

### Task 296 subtasks

- **296.1 — The kept pane is a held pane.** **Done** (2027-01-01). As designed above. The special case `294.1` added for a kept pane
  with no PTY thread left to tell its size is removed, since there is no such pane now.
- **296.2 — Independent review.** **Done** (2027-01-01). One blocking finding, two to fix and six nits:
  - _Blocking, fixed:_ a pane that was about to be dropped still had its history wrapped and compacted, which could hold up
    the end of its thread. It also made an existing test fail in 21 of 300 runs. The test was right and is unchanged.
  - _Fixed:_ no test would have noticed a closing pane waiting for its exit status. One does now.
  - _Fixed:_ the resize step of the smoke check could not fail, as nothing on the screen was long enough to wrap.
  - _Fixed (nits):_ a pointless 500 ms wait when the watcher itself did not know the status; a test that did not check what is
    sent to the thread; a stale comment; `DESIGN_DECISIONS.md` not naming this second kind of held pane; two Markdown errors.
  - _Nit, settled elsewhere:_ Task 294 still read "In progress" here, though it merged as #834. The orchestrator has updated it
    in the main checkout.

**How it was proved.** Eleven deliberate breaks were made one at a time, beside an unbroken control run. Each fails at least one
test, and each new test fails for at least one of them: the thread ending with its program, as on `main`; the thread ignoring
the request; the GUI not sending it; the line written on every decline; a `--hold` pane writing it again; a late status not
looked for; a sender that outlives the pane; a closing pane writing the line at once; a running program said to have ended; a
running pane held; and a pane never told to close. Two of the tests run a real `/bin/sh` and go through the GUI's own close.

Five more breaks cover what the review changed: background work in a pane that waits to close; that work staying off once the
pane is kept; a closing pane waiting for the status; every pane being sent the request; and an outstanding status not waited
for. The last passed every test at first, so a test was added that fails for it. The test the review found unreliable, and the
tests around it, then passed 1,000 runs in a row.

Before the review, the release build was driven under a private headless sway with bash. The kept pane showed
`[process exited with status 3]`, scrolled back two pages, found the text searched for, and copied its whole screen. Declining
a second time kept it without a second line, and confirming ended the process.

**Fuzzing.** Not applicable: no parser, cap or buffer invariant changes, and no sequence can cause the new event.

### Task 296 smoke check

**Passed, all eight steps** (2027-01-01). The maintainer ran it on the release build from the task's worktree.

Two windows side by side, about a minute. Nothing from Task 294's check needs repeating.

```bash
<path to the build> --config /home/fred/GitHub/freminal/config.toml
```

**To reach the kept pane:**

1. Run `seq 1 200; printf '%0300d\n' 7`. That gives something to scroll, and one line of 300 digits that wraps.
2. Press Ctrl+Shift+, and untick "Enable Ligatures" on the Font tab. Do **not** press Apply or OK: they write to the file.
3. Back in the terminal window, type `exit 3`. "Close — Unsaved Settings" appears. Press Escape.

**Then check, in order:**

- **1. It says that it ended.** _Pass:_ a dim `[process exited with status 3]` under the last output. _Fail:_ no such line, or
  another number.
- **2. Scrolling.** Use the wheel, or Shift+PageUp. _Pass:_ the earlier numbers come into view. _Fail:_ nothing moves.
- **3. Searching.** Ctrl+Shift+F, type `150`. _Pass:_ the count shows a match and Enter goes to it. _Fail:_ no match.
  Press Escape once to close the search bar.
- **4. Copying.** Drag over a few numbers, press Ctrl+Shift+C and paste into another program. _Pass:_ those numbers. _Fail:_
  nothing, or what was copied before.
- **5. Resizing.** Make the window much narrower and wider again. _Pass:_ the line of 300 digits, which ends in 7, takes more
  rows and then fewer. _Fail:_ it is cut off, or keeps its old rows.
- **6. Declining twice.** Press a letter: the question returns. Press Escape. _Pass:_ the pane stays, and the exit line is there
  **once**. _Fail:_ it is there twice.
- **7. Closing.** Press a letter, then Ctrl+Enter. _Pass:_ both windows go and the process ends. _Fail:_ either stays.
- **8. The ordinary close, for comparison.** Start again and type `exit` with Settings closed. _Pass:_ the window goes as fast as
  before. _Fail:_ a pause, or the exit line flashes up first.

---

## Task 293 — A Picker Window Fits Its Terminal

**In v0.14.0** (2027-01-01). Before 262.3, which restyles the same files. The command palette, the layout picker and the
two preset pickers were 560 pt wide inside their frame, and the command history list 720 pt, whatever the terminal
window's width. egui centres a window that is too wide, so both of its sides were cut off: the start of every label and
every shortcut. Nothing showed that anything was missing.

**The first fix was worse than the fault it cured.** It made an open picker draw without end at some display scales: a
full repaint of the window, frame after frame, until the picker was closed. Every test passed. A reviewer found it, and
nothing in the suite could have. See "Rounding can change a list's size for ever" below.

### Task 293 measurement

Each picker drawn without a window at every width from 140 to 800 pt in steps of 10, in both style profiles, with the
bundled fonts. For the palette, every row was scrolled to. A figure is the widest window with the fault, so the picker is
right from the next step up. "Cut" means sliced or ending in "…"; text that wraps is not cut. Where the profiles differ
the figures are Modern / Retro.

| Picker              | Wider than the window, before | First text cut, before | Wider, after | First text cut, after |
| ------------------- | ----------------------------- | ---------------------- | ------------ | --------------------- |
| Command palette     | 580 / 570                     | 550                    | never        | 290 / 340             |
| Layout picker       | 580 / 570                     | 550                    | never        | none / 140            |
| New Tab with Preset | 580 / 570                     | 550                    | never        | 200 / 220             |
| Switch Preset       | 580 / 570                     | 550                    | never        | 200 / 260             |
| Command history     | 730                           | 710                    | never        | 150 / 160             |

- **The palette, in more detail.** Before, its key line was cut from 550 pt down, its labels from 540 and its shortcuts
  from 540 / 530. After, the longest shortcuts shorten from 290 / 340, and the longest label, "Copy Command Output at
  Cursor", from 230 / 250. The key line wraps at every width measured.
- **The other figures depend on the content.** They are for a layout and a preset called `work` with short descriptions.
  A longer name ends in "…" sooner.
- **No picker was already correct.** All five had the fault.
- **Below 140 pt,** the tests also pin 100 pt: every picker is inside the window there and nothing is sliced. Below
  about 60 pt a picker can be wider than the window again: at 40 pt the palette is 52 pt wide in Modern, though 40 in
  Retro.

### Task 293 findings

- **A long layout name widened its own list, in a window of any width.** egui's truncated label always draws its "…",
  even with no room left. After a name that filled the row, the description's "…" went outside the list and pushed it
  wider, by 8 to 17 pt at every width tried from 140 to 1200. The description is now left out when not even its "…" fits.
- **A resize left the list off centre.** egui places a centred window by the size it had in the last frame, and asks for
  no further frame. After a window went from 1200 to 300 pt, the list began 141 pt outside it until something else drew a
  frame. Every list is now placed by the width it is about to have, so it is inside the window in every frame of a drag,
  to within about a pixel and a half at a fractional scale (`293.C4`). Its height is still one frame late, so a picker asks for one more frame when its size changes.
- **Rounding can change a list's size for ever (blocking, and made by this task).** A picker asks for another frame when its
  size has changed, and the first form of that request ignored changes of up to one pixel. At a scale of 2.6, in a window
  578 pixels wide, the history list's width went back and forth by half a point, which is more than a pixel there, so each
  frame asked for the next. Changes of up to one point are ignored now.
  - **Two things prevent it, and only one is needed today.** Placing the history list by its left edge, a later fix, also
    stopped the width changing back and forth. Since then no picker needs the one-point allowance: a sweep of 81,576
    cases without it found no loop. It stays as a precaution, for the next change to how a list is placed.
  - **The test had stopped guarding it.** The same later fix made the test at every scale pass with the allowance undone.
    `only_a_change_of_size_beyond_rounding_asks_for_another_frame` now checks the allowance itself.
  - **Swept after the fixes:** 359,440 cases, at 46 scales from 0.25 to 4.0 and widths from 100 to 800 pt, widening and
    narrowing. None drew without end.
- **The history list may still hang over the next pane.** It is centred on its own pane and may be wider than it. Nothing
  is cut there, and its commands stay readable. It is now kept inside the window. Its doc comment claimed it stayed
  inside the pane, which was never so.

### Task 293 rulings

- **`R293.1`** (task lead) When a palette row has no room for both, **the shortcut gives way, not the label**. The label is
  what tells one action from another.
- **`R293.2`** (task lead) The full widths stay as they were, 560 and 720 pt. Only a window without room for them makes a
  picker narrower.
- **`R293.3`** (task lead) The palette's choice is made in the palette, not in `item_row`, which Settings and the theme
  editor also use.
- **`R293.4`** (orchestrator) A test that needs a cut shortcut **searches for a width that cuts it**. One width was fixed
  for "Ctrl+Shift+T"; on macOS the same shortcut is "⌘⇧T", which fitted, so the test failed there.
- **`R293.5`** (orchestrator) **No compact layout, and no test below 100 pt.** A window 40 pt wide holds no usable
  terminal, so there is nothing to lay out for. This is the orchestrator's ruling, not the maintainer's. Precedent, not
  authority: in `262.C7` the maintainer accepted that content is lost at extreme widths, for the chrome gallery example
  only. The fix for that range is a least window size, in `FUTURE_PLANS.md` B.154.
- **`R293.6`** (orchestrator) A test that speaks of assistive technology **reads the accessibility tree**. The one for the
  history list's title compared only what was painted, and would have passed with the title missing from the tree.

**Damage.** No trigger is added or changed. An open picker already makes the whole frame present, and the added frame is
an ordinary egui repaint request, made only when the picker's size changed.

### Task 293 subtasks

- **293.1 — Measure, and write the tests.** **Done** (2027-01-01). Fourteen tests in `picker_width_tests.rs`, and one in
  `select_list.rs` for the allowance. On the old code eleven of the fourteen fail. The three that pass there pin what must
  not change: the full width in a wide window, the palette driven from the keyboard at 140, 200 and 400 pt, and a picker
  coming to rest at every scale.
- **293.2 — Follow the window's width.** **Done** (2027-01-01): `set_list_width`, `list_left`, `label_within` and
  `redraw_if_resized` in `select_list.rs`. Undoing the centring, the history list's placing, the one-point allowance or
  the tooltip's own colour fails a test each.
- **293.3 — Branch review.** **Done** (2027-01-01): one blocking finding, six others and three nits. Fixed: the endless
  drawing above; the list hanging outside the window during a drag; a cut shortcut's tooltip, which was unreadable on the
  selected row; the history list's title, which kept it wider than a window of 100 pt; a changelog that described faults
  in features not yet released; wrong test claims here; hands-on step 2, which could not fail; a test that overlooked text
  far outside the list. Scheduled: `293.C2` and `293.C3`. A second pass found that the history list still hung outside
  during a drag, and that the test compared the place egui remembers, not the one painted. Both are fixed, and the
  history list's title is again added before its "X", the order assistive technology reads them in.
  A third pass, over the fixes of the second alone, found nothing blocking. Two tests were too weak and are now proved by
  undoing what they guard: the allowance above, and a single pane being widened. Scheduled: `293.C4` and `293.C5`.
- **293.4 — Two tests that did not measure what they claimed.** **Done** (2027-01-01), per `R293.4` and `R293.6`. With the
  macOS shortcuts forced on, the old tooltip test failed as it did on macOS, no other picker test did, and the new one
  passes and still catches an unreadable tooltip. The title test fails when the title is painted but not in the tree, and
  when the button is read first. freminal does not pass the tree to the system yet; that is Task 89. The review found
  nothing blocking, but the title test still passed with no real close button, and with a hidden title. It now checks
  roles, that the button can be pressed, and that nothing without a name comes first. Two more tests excused any cut
  shortcut below a fixed 350 pt; they now excuse one only where its row has no room for it. That alone would have excused
  a palette narrower than it should be, so a new test checks that every picker uses all the width there is.
  - **The lesson.** The tooltip test was right in method and wrong in its constant: it asked the platform for its own
    shortcut, then used a width tuned to one platform's text. It looked aware of the platform, which hid the fault. The
    fixed 350 pt in the two other tests was the same fault with another number. **A test that asks the platform a question
    must not then compare the answer against a constant derived from one platform.**
  - **The last commit of code, "a picker uses all the width its window has", is tested and unreviewed.** It changes only
    tests and this plan. Both faults it guards against were put back, and each was caught. The orchestrator chose to ship
    it so.

### Task 293 hands-on steps

**The maintainer's hand check passed** (2027-01-01). "Before" is `main` at `e2a3ce27`. Use a floating window, so that
it can be made narrow, with one pane and the menu bar on. Do steps 1 to 3 in both style profiles (Settings, UI).

**If time is short, do step 1, in both style profiles.** Only a person can judge how a real drag looks. While the window is
narrow, also judge the tooltip of step 2 and the wrapped key line of step 4. Tests cover the rest of steps 2 and 4, and
nearly all of 3, 5 and 6.

1. **Drag narrower with the palette open.** _Do:_ open the palette (Ctrl+Shift+P) in a wide window, then drag the window's
   right edge slowly left until it is about a quarter of the screen. _Expect:_ the palette's left and right borders are
   both visible the whole way, and "New Tab" can be read from its first letter. **Fails if** a border leaves the window, a
   label loses its first letter, or the palette sits to one side when the drag stops. _Before:_ both borders vanish and
   the labels lose their start.
2. **Labels outlast shortcuts.** _Do:_ type `paste no` and keep narrowing. _Expect:_ "Paste (no confirmation)" has the
   shortcut Ctrl+Shift+Alt+V beside it. The shortcut ends in "…", and later goes, before the label shortens. Resting the
   pointer on the cut shortcut shows all of it, readably. **Fails if** the label ends in "…" while its whole shortcut still
   shows, or the tooltip is blank.
3. **Keyboard only, at the narrowest.** _Do:_ make the window as narrow as it goes. Without the mouse, open the palette,
   type `new tab`, press Enter. Open it again, press Down twice and Up once, then Escape. _Expect:_ a new tab opens; the
   highlight moves and stays in view; Escape closes the palette; the shell's prompt has received no letters. **Fails if**
   any of these does not happen.
4. **The other pickers.** _Do:_ in the same narrow window open, from the palette, Load Layout, New Tab with Preset, Switch
   Preset and Show Command History. _Expect:_ each shows both borders, the start of every row, and all of its key line,
   wrapped over several lines. The history list's "X" button is visible and closes it. **Fails if** any is cut without
   a "…".
5. **History in a side pane.** _Do:_ split a window of ordinary size side by side twice, focus the rightmost pane and open
   the command history. Repeat in the leftmost. _Expect:_ the list may cover the next pane, but both of its borders are
   inside the window. **Fails if** either is not.
6. **Nothing changed when wide.** _Do:_ maximise the window and open the palette beside one from the old build. _Expect:_
   the same width and the same rows. **Fails if** the new one is narrower.

### Task 293 cleanup entries

- **`293.C1` — other windows have a fixed least width too.** _Surface:_ reading for 293.1. _Impact:_ small; the welcome
  window, the search bar and two Settings prompts may be cut off in a narrow window or pane. Not measured. _Scope:_ their
  `set_min_width` calls. _Approach:_ measure, then cap as the pickers do. _Verification:_ tests like this task's.
  _Status:_ not fixed here, since none is a picker; scheduled as `FUTURE_PLANS.md` B.154.
- **`293.C2` — a cut palette label has no tooltip.** _Surface:_ the branch review. _Impact:_ small. In a window too narrow
  for a label, or for even the "…" of its shortcut, hovering the row does not show the whole. The label's accessible name
  is complete. _Scope:_ `item_row`, which Settings and the theme editor use too. _Approach:_ a tooltip on a row whose
  label was cut. _Verification:_ a test that hovers a cut row. _Status:_ scheduled in 262.3, which gives every picker
  these rows.
- **`293.C3` — a short window cuts a picker at the top and bottom.** _Surface:_ the branch review. _Impact:_ small, and
  older than this task, though wrapped text makes a list taller: in a window 140 pt wide and 300 tall, Switch Preset
  hangs 21 pt over each end. _Scope:_ the rows' fixed greatest height of 360 pt. _Approach:_ cap it by the room there is.
  _Verification:_ tests like this task's, by height. _Status:_ scheduled as `FUTURE_PLANS.md` B.154.
- **`293.C4` — at a fractional scale a picker can be a pixel or so wider than the window.** _Surface:_ the third review.
  _Impact:_ small. At rest the right border was at most 1.67 pt outside, and 1.35 pixels at the common scale of 1.25. In
  the Retro profile that can hide most of a border 1.5 pt wide. No test checks placement at a fractional scale. _Scope:_
  `room_for`. _Approach:_ round the room down to whole pixels. _Verification:_ the placement tests, at several scales.
  _Status:_ scheduled as `FUTURE_PLANS.md` B.154.
- **`293.C5` — while a window is made wider, a centred picker's right end is blank for one frame.** _Surface:_ widening in
  the resize test. _Impact:_ small. egui cuts a window's content to the size it had in the last frame, so a fast drag
  hides the ends of the rows for that frame, and the next frame shows them. The history list is not an egui window and
  does not do this. _Scope:_ `show_list_window`. _Approach:_ draw it as an area, as the history list is, if it is worth
  that. _Verification:_ the resize test without its extra frame. _Status:_ scheduled as `FUTURE_PLANS.md` B.154.

---

## Settings tab consolidation — ideas, not a plan

The maintainer raised that the Settings window has a lot of tabs. Recon confirms **14**
(`SettingsTab::ALL`, `config_reference.rs:58`), rendered one method per tab with `draw_active_tab`
(`settings.rs:893`) as the only choke point. This is explicitly "let's think about it" and is
**not** a task. Three ideas, cheapest first:

1. **A filter box over the existing tabs.** `OPTION_REFERENCES` already maps every option to its
   Settings tab _and_ heading (that is how the website's reference is generated), and
   `open_to_tab` (`settings.rs:539`) already exists. So a search box that filters options across
   all tabs and jumps to the control is mostly wiring data that is already there — no
   reorganisation, no migration, and it makes the tab count matter much less. This looks like the
   best value for the effort.
2. **Two-level navigation instead of a flat strip.** A sidebar of ~6 groups (Appearance, Terminal,
   Behaviour, Security, Keys, Startup/Advanced) with the current 14 as sub-sections. Because each
   tab is already one method behind an enum, this is largely a presentation change rather than a
   restructure — but it does touch `SettingsTab`, which Tasks 78 and 79 also touch, so it would
   need to be sequenced with them.
3. **Genuine consolidation.** Merge thin tabs into their neighbours (Scrollback is ~10 lines;
   Logging is ~50). This is the most disruptive: `OPTION_REFERENCES` rows carry each option's tab
   and heading, so every moved control needs its row updated by hand, and the website's reference
   moves with it.

A caution from the recon: the tab functions may not draw a heading from a string literal — a new
heading has to become a `SettingsGroup` — and a cross-tab test pins that. Any of these ideas
inherits that constraint.

---

## Design Decisions

- **v0.14.0 is keyboard-first.** Every feature has a binding through `BindingMap` and is usable
  without a mouse.
- **No scripting here.** The event hook API (Task 84) is the v0.20.0 capstone. Features that might
  later gain hooks (palette, hints) ship self-contained.
- **Every in-window overlay follows `freminal-modal-input-suppression`** — and from Task 260
  onward, through the shared registration seam rather than by hand. A panel the user cannot type
  into is a bug, and recon calls this "the single most-repeated GUI bug" in this codebase.
- **Painted text carries `widget_info`.** There is exactly one entry in `freminal/src` today
  (`menu.rs:3592`). This version adds several painted surfaces; replacing a label with paint drops
  it from the accessibility tree silently.
- **User-supplied regexes are a trust boundary.** Task 81's search and any user-configurable
  pattern registry in Task 82 get named caps with boundary tests, not best-effort limits.
- **Visual work gets hands-on rounds, early.** Tests and code review cannot judge appearance. The
  tab bar took many rounds; Tasks 261, 79, 96 and 262 should expect the same and build for it.
