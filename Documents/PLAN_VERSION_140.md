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
| 260 | v0.14.0 UI and Action Foundation     | Medium | Planned   | None                  |
| 261 | Chrome Painter Idiom and Chrome Font | Medium | Planned   | None                  |
| 78  | Profiles + Quick Profile Switching   | Large  | Planned   | Task 260              |
| 79  | Theme Preview + Colour Picker        | Medium | Planned   | Tasks 260, 261        |
| 80  | Font Ligatures Per-Profile Toggle    | Small  | Planned   | Task 78               |
| 81  | Search Cost, Caps and Benchmark      | Medium | Planned   | None                  |
| 82  | Quick-Select / Hints Mode            | Medium | Planned   | Tasks 260, 261        |
| 83  | Command Palette                      | Medium | Planned   | Task 260              |
| 96  | Per-Pane Title Bar                   | Medium | Planned   | Tasks 58, 261         |
| 258 | Remove the Legacy OSC 133 Marker     | Small  | Planned   | None (was B.79)       |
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
  - Benches against 261.1: `groups/12` -0.4%, `overflow_groups/40` +2.5%, on a loaded machine.
    `overflow/40` first read +11.3%; six back-to-back pairs then gave under 1% on average.
    Checkpoint `V2` is open.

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

#### 261.9 — Pin the menu bar's hover-switch

- **Gated by:** `Q261.7`.
- **Scope:** the `#[cfg(test)]` module of `menu.rs`; the B.13 entry of `FUTURE_PLANS.md`.
- **What:** a headless test over the real `show_menu_bar`: with one menu open, hovering a sibling
  opens it and closes the first; with none open, hovering opens nothing.
- **Deliverable:** the test, and B.13 updated per `R261.7`.
- **Verification:** the suite.
- **Prohibitions / stop:** no production change. If the real bar does not switch, stop and report.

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

**`261.C3` is moved forward** (lead's choice, invited by the orchestrator): it lands on its own
directly after 261.1. The lifts then run under a legibility test that exercises both profiles, and
the Retro font claim in 261.6 rests on it.

#### Cleanup entries

Each is scheduled to the place in its last column.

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
| `261.C11` | `menu.rs`, the tab rename field: it is taller than a tab's row, so the bar and the terminal below it move while a tab is renamed. Existing in both profiles (3 pt); the taller chrome face makes it 5 pt in Modern | Keep the field inside the row in both profiles; panel-height test while renaming; seen at the next checkpoint | Directly before 261.8, once the orchestrator agrees      |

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
