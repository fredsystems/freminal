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

Open for the lead (`Q262.x`): whether the Settings window's own egui context needs the same
treatment (it applies visuals itself and never receives the chrome fonts, which is also B.21);
and how far to go on the menu bar, where B.13's hover-switch issue lives.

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
