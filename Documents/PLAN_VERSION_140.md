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
- **`R140.4` — one foundation PR lands before the feature lanes**: Task 260, carrying the overlay
  foundation, the pre-allocated `KeyAction` variants and the unified invoke and applicability
  query, with no behaviour change.
- **`R140.5` — `FUTURE_PLANS.md` B.79 becomes Task 258 and B.36 becomes Task 259**, both in this
  version; both triggers have fired.
- **`R140.6`** — issues #671 and #674 were verified against the shipped code and closed
  (2026-12-26). The one item #671 asked for that is not delivered stays tracked as B.34.

### Not activated

**Task 83a remains `TENTATIVE`.** It was not decomposed and must not be started without the
maintainer explicitly greenlighting it. Do not promote it or fold its detection work into Task 82.

---

## Task Summary

| #   | Feature                              | Scope  | Status    | Depends On            |
| --- | ------------------------------------ | ------ | --------- | --------------------- |
| 260 | v0.14.0 UI and Action Foundation     | Medium | Complete  | None                  |
| 261 | Chrome Painter Idiom and Chrome Font | Medium | Planned   | None                  |
| 78  | Profiles + Quick Profile Switching   | Large  | Planned   | Task 260              |
| 79  | Theme Preview + Colour Picker        | Medium | Planned   | Tasks 260, 261        |
| 80  | Font Ligatures Per-Profile Toggle    | Small  | Planned   | Task 78               |
| 81  | Search Cost, Caps and Benchmark      | Medium | Planned   | None                  |
| 82  | Quick-Select / Hints Mode            | Medium | Planned   | Tasks 260, 261        |
| 83  | Command Palette                      | Medium | Planned   | Task 260              |
| 96  | Per-Pane Title Bar                   | Medium | Planned   | Tasks 58, 261         |
| 258 | Remove the Legacy OSC 133 Marker     | Small  | Complete  | None (was B.79)       |
| 259 | GUI-Originated Changes in Recordings | Small  | Planned   | Task 210 (was B.36)   |
| 262 | Modern-Look Retrofit                 | Medium | Planned   | Tasks 261, 79, 83     |
| 83a | Expanded Auto-Detection (TENTATIVE)  | Medium | Tentative | Task 71.7b; see above |

Tasks 82 and 83 absorb `FUTURE_PLANS.md` items B.3 and B.2 respectively. Task 261 absorbs B.13.
Task 258 absorbs B.79 and Task 259 absorbs B.36.

Two scopes were corrected at activation against the code:

- **Task 96 is Medium, not Small.** A title band has to be agreed by three places that must not
  disagree about pane geometry, and it needs a new damage sample. See Task 96.
- **Task 78 is Large, not Medium.** The config layer it implies does not exist and cannot be a
  `ConfigPartial`. See Task 78.

### Task numbers are allocation order, not execution order

As recorded in `MASTER_PLAN.md`, freminal has never operated the global contiguous-prefix
invariant from `plan-sequencing-discipline`: task numbers here are allocation order and versions
carry execution order. Tasks 258–262 are therefore numbered above Tasks 78–96 while merging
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
 ├── task-96/pane-title-bar             (forks from 261)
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
  one tab, plus a regression test. **Home: Task 83**, whose palette exposes the action.
- **`260.C3` — Zoom Pane differs between menu and key** (`menu.rs:1108`, `actions.rs:1224`). Only
  the key path calls `forget_sent_size` on every pane. Whether the menu path shows a wrong size was
  not checked. Fix: one shared function, plus a test that both routes match. **Home: Task 96**,
  which owns pane geometry.
- **`260.C4` — Zoom Pane has no pane-count guard on the key path** (`actions.rs:1224`). A lone pane
  can be marked zoomed, and `spawn_split_pane` was not seen to clear the mark, so a later split may
  leave the new focused pane hidden. Fix: reproduce first, then guard. **Home: Task 96.**
- **`260.C5` — wrong comment on `pending_menu_actions`** (`window.rs:537`). **Fixed in
  260.4.**
- **`260.C6` — Save Layout differs between menu and key** (`actions.rs:1296`, `menu.rs:709`). The
  menu asks for a name; the action saves at once under a timestamp, because the same action is also
  the prompt's own confirmation. A palette entry would inherit that. Ruled a bug (`R260.8`).
  **Home: Task 83.**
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
  plus a test applying both actions in one frame. **Home: Task 83.**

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

Open for the lead (`Q79.x`): preview scope (Settings panel only, or the real active terminal);
custom theme format and location; egui-native colour picker versus a custom one for
accessibility; and whether B.21 (the font tab's sample ignores the drafted family, because the
Settings window runs in its own egui context) is pulled in here.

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

Open for the lead (`Q80.x`): default on or off per new profile; whether `liga`, `calt` and `dlig`
toggle independently; and whether the session override survives a config reload or is deliberately
cleared by it.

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
- **The deliverable is that no frame waits for a search, not that a worker exists.** The proof: a test
  holds the worker in the middle of a scan while whole frames are drawn, and they return. It covers
  typing another query, a corpus arriving, closing, reopening and dropping the pane.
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
    returning to 80; going through 1 column loses nothing. The reflow does nothing at width 0 and the
    clipping that follows empties every row, scrollback included.
  - **Read from the code, not reproduced in a window:** that a pane reaches 0 columns. `pane_grid` keeps at
    least 1 row and not at least 1 column, and nothing records why. A split may take 10% of its parent, with
    no least width in cells, so in an 800-pixel window two nested ones leave about 8 pixels.
  - **Shown by a test of the layout code:** in a window of 800 pixels or more, two nested splits at 10% leave
    a pane narrower than one cell. Still not reproduced in a window.
  - **Fixed (`R81.33`)** in its own commit: at least 1 column in `pane_grid`, which every resize goes
    through. Three older tests expected 0 columns; they date from when the function was moved and gave no
    reason. The emulator test of the text loss arrives with `81.C17b`, since until then it would fail.
- **`81.C17b` — `Buffer::set_size` itself accepts a width of 0.** The guard behind `81.C17`, for any other
  caller. **Blocked:** `freminal-buffer/src/buffer/resize_and_alt.rs` is being changed by Task 263. **Home:**
  this task's cleanup after 263 merges, with a new grant.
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
  gaps in the local checks are B.98.
- **`81.C25` — the check in the `refresh` benchmarks could fail on correct code** (CodeRabbit). It required
  that the search was unanswered after a frame, but the thread may answer before the frame ends. Shown by
  delaying that point: it panics. **Fixed** by checking between the frame's two halves, where no answer can
  have been taken, so timing cannot matter. Deleting it, as suggested, or accepting either state would have
  checked nothing. No longer checked there: that the second half does not search on the GUI thread, which
  the frame tests prove by holding the thread. Same family as R9 in `81.C23`: there a check could pass over
  a fault, here it could fail without one.
- **`81.C22` — `fuzz/README.md` does not say that `multicell_ops` covers the search corpus.** Outside 81.9's
  scope, and Task 263 changes the same file. **Home: 81.10**, after 263 is merged in, once granted.

`FUTURE_PLANS.md` goes from B.83 to B.85 on this branch because B.84 arrives with Task 261.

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
  81.7b, 81.8 and `81.C23`. That no frame waits for a search is proved by the frame tests, and the figures only
  say how large the benefit is. All three changes touch code that runs in a frame, and their cost there was
  neither counted nor timed: 81.8's 5 instructions are on the PTY thread. Most exposed are the two scrolls that
  move every match (-23.9% and -25.8%), since the work limit is checked on that path.
- **`R81.44`** — B.92 belongs to Task 265, which merges first; `81.C18`'s entry is B.96.
- **`R81.45`** — B.97 belongs to Task 78. The gaps in the local checks are B.98, and the check for repeated
  entry numbers is B.99.
- **Pull request #753** opened at `2b1a3928`. Still to come in it, after 263 is merged in: `81.C17b`, `81.C22`
  and a new five-minute fuzz run, the first with the stricter check of R7 (`81.C23`).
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

What recon established:

- **Only URLs are detected today** — `(?-u)(?:https?://|file://|ftp://|mailto:)[^\s\x00-\x1f\x7f]+`
  (`url_detect.rs:87`), with right-to-left trailing-punctuation trimming and bracket balancing
  (`:175-199`). Nothing detects file paths, git hashes, IPs or numbers.
- Detection runs on the **PTY thread inside flatten**, cached per row in `RowCacheEntry`
  (`flatten.rs:2748`, `:2761`), and only over the visible window — scrollback is never scanned.
  There is **no cap** on match count or match length.
- **Matches are neither `RowNumber`s nor screen coordinates.** They are flat character-index
  ranges in one snapshot's `visible_chars`, carried as `FormatTag.url` with `url_tag_indices`
  (`snapshot.rs:254`, `:420`). So a hints mode scoped to the visible window has no row-addressing
  problem at all — but it also cannot ride on `FormatTag.url` for non-URL patterns, because that
  field means "this is a link".
- **The open path is already well gated.** `classify_link` (`link_open.rs:148`) is pure and
  refuses everything but `http`, `https`, `ftp`, a restricted `mailto`, and `file:` under strict
  rules: empty or `localhost` host, absolute path, no UNC forms, and a refusal for ~60
  `LAUNCHER_EXTENSIONS` after percent-decoding and stripping trailing dots, spaces and NTFS
  stream suffixes. `decide_open` adds a unix execute-bit `stat` on a worker thread so a hung mount
  cannot stall the GUI. Every hint-opened target goes through this, so hints inherit Ctrl+click's
  gates.
- **No `[security]` option gates link opening** — the allow-list is hardcoded, and the module
  notes that confirmation for other schemes awaits the shared consent prompt (Task 133), which is
  not wired to links. The eight existing `[security]` options cover clipboard, kitty file
  transfer, window ops and the password indicator; none covers opening files or running commands.
- **There is no `$EDITOR` path anywhere in the codebase.**
- Detection has no fuzz target (`terminal_state.rs` reaches it only indirectly through
  `build_snapshot`), and `classify_link` is not directly fuzzed.

Reuses: the URL regex and snapshot data as-is, `link_open::open_link` for opening,
`WindowHandle::set_clipboard_text(SelectionKind, String)` (`freminal-windowing/src/lib.rs:1095`)
for copying with a PRIMARY/CLIPBOARD choice, and Task 260's overlay seam. Builds new: detectors
for the other pattern kinds, a label allocator and typed-key state machine, and glyph-drawing for
the labels — the search highlight paints background rects only.

Open for the lead (`Q82.x`): which thread the new detectors run on, and whether they run on demand
at hints entry (GUI-side over `visible_chars`, costing nothing per frame) or per flatten; the
pattern registry (built-in versus user regex, which would be a second user-regex trust surface);
the label alphabet; and the action per pattern kind. **An action beyond "copy" or "open a URL" —
opening a file in an editor, running a command — needs a `[security]` option, a trust-boundary
review and the maintainer's decision; it is not the lead's to choose.**

Inherited from Task 260: the `EnterHintsMode` action exists unbound; this task binds it to
Ctrl+Shift+E (`R260.5`) and gives it its behaviour.

New detectors act on untrusted terminal text, so `freminal-fuzz-coverage` applies: a fuzz target
is expected, and the caps the current URL path lacks are named constants with boundary tests.

---

## Task 83 — Command Palette

Absorbs `FUTURE_PLANS.md` B.2. A configurable binding opens a fuzzy-search palette listing
`KeyAction`s with their current bindings; selecting one executes it.

Recon established that the palette **cannot be built before Task 260**: there is no way to invoke
every action programmatically (the `pending_menu_actions` route silently no-ops for scroll, folds,
clear-scrollback and copy-command-output), and no way to ask whether an action currently applies,
so a palette could neither execute reliably nor grey out what does not apply. It can already
enumerate `KeyAction::ALL` with `display_label()` and `combo_for()`.

Note that `command_history.rs` is already a per-pane command-recall palette with its own filter
box and list. Task 83 is a different thing, and recon recommends modelling it on the layout picker
(window-level, since actions are not pane-specific) rather than on `command_history`.

Open for the lead (`Q83.x`): the fuzzy-match algorithm; whether non-`KeyAction` commands appear
(layout load, profile switch, theme picker); history and frecency ordering; and whether
inapplicable actions are hidden or shown greyed.

Inherited from Task 260: the `OpenCommandPalette` action exists unbound; this task binds it to
Ctrl+Shift+P (`R260.5`) and gives it its behaviour. This task also fixes two entries recorded under
Task 260: `260.C2` (Close Tab on the only tab can ask for confirmation and then do nothing) and
`260.C6` (Save Layout from a key or the palette must open the name prompt as the menu does,
`R260.8`). It stops Force Close confirming a prompt the user never saw (`260.C8`), before the
palette can invoke several actions in one frame. The modal skill it must follow when adding the
palette's overlay was corrected in Task 260's own pull request (`260.C7`), so this task inherits
accurate instructions rather than having to fix them first.

---

## Task 83a — Expanded Auto-Detection (TENTATIVE)

**STATUS: TENTATIVE. Not activated. Do not start without maintainer approval.** The stub body is
unchanged from before activation and is kept below for when it is ruled on.

Follow-up brainstorm to Task 71.7b (auto-detection of plain `http`/`https`/`file`/`ftp`/`mailto`
URLs). Three independent sub-features, each shippable alone: absolute file paths (optimistic, no
filesystem I/O on the flatten path); schemeless URLs with a TLD allow-list (**opt-in only, default
false** — the `.rs`/`.io`/`.sh`/`.dev` collision with filenames is too dangerous to default on in a
Rust-first terminal); and explicit relative paths (`./`, `../` only, needing OSC 7 to open). Bare
relative paths are out of scope. `UrlMatch` would gain a `kind: UrlKind` field.

Non-goals: no filesystem I/O on the flatten path ever; no bare relative path detection; no
hover-time existence verification in v1.

---

## Task 96 — Per-Pane Title Bar

An optional per-pane title bar showing that pane's title, and possibly running command, CWD
basename or PID. Inactive panes' titles are invisible today, which costs the user when they run
`htop`, `cargo watch` or a remote session.

**Scope corrected to Medium.** Recon found that reserving a title band requires three places to
agree, and `pane_grid.rs:6-13` exists precisely so they cannot disagree:

1. `pane_content_rect` (`pane_grid.rs:129`) must subtract the band.
2. Every caller of `pane_grid` must see the shrunken rect — the render loop (`app_impl.rs:3403`),
   hidden-tab sizing (`hidden_sizing.rs:812`) and the window bench. Hidden-tab sizing matters:
   Task 158 fixed a first-switch flash there.
3. The band needs a multiplicity input, since `PaneMultiplicity::Single` returns the rect
   unchanged today.

Plus a new damage sample: pane **rect** changes are already covered by `ChromeLayoutSample`, but
title, running state, CWD and PID changes are not, and need a `PaneBarSample` parallel to
`TabBarSample` (`chrome_damage.rs:408`). Classification follows `freminal-damage-model` — a
title change must not force a full-surface repaint by default.

Data available GUI-side: `Pane::title` (`panes/mod.rs:189`, may be empty or `"Terminal"`),
`Pane::child_pid` (`:248`, `None` on some platforms and for a held dead pane), and
`TerminalSnapshot::cwd` (`snapshot.rs:551`, OSC 7 only — the `platform::read_cwd(pid)` fallback is
a blocking OS probe and is **not** usable per frame). **Running command text was not confirmed to
exist**: `CommandBlock` carries rows, exit code, cwd and timestamps, and whether a command is
running can be inferred from `end_row: None`, but the lead must confirm the text is available
before promising it. `extra_env` is **not** stored on `Pane` at all — it is used only at spawn —
so the carried-over v0.9.0 idea of an `extra_env` badge needs a place to store it first.

Open for the lead (`Q96.x`): always-on versus only-when-multiple-panes versus config-driven; band
height in cells or a pixel band; focused-pane accent; and read-only versus affordances
(close/zoom/rename). A rename affordance would fire B.75 (length caps for tab and group names).

Inherited from Task 260, which owns no pane geometry: `260.C3` (Zoom Pane from the menu skips the
`forget_sent_size` step the key path runs) and `260.C4` (the key path can mark a lone pane zoomed;
reproduce, then guard). Details are in Task 260's cleanup entries.

The cost is `rows × cell height` off every pane, roughly one row per pane at the default font,
on every PTY resize. It has not been measured.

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

Also scheduled here from Task 261: `261.C5`, the resize readout's hard-coded colours.

Open for the lead (`Q262.x`): how far to go on the menu bar.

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
