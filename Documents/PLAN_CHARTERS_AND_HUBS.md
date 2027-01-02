# PLAN_CHARTERS_AND_HUBS.md — v0.15.0 "Charters and Hubs"

> **STATUS: ENRICHED STUB. The premise gate is cleared** (maintainer, 2027-01-02), so the goal below is settled and the design is
> not. **Only what is marked as a ruling is settled;** the rest is there to be reacted to at activation. The subtasks are written
> then, in a session of their own, against the code as it then is (see the `freminal-version-activation` skill). Do not invent them
> early, and do not start a lane from this document.

## Goal

**Get everything that is not egui out of the crate that is egui**, and make the crate boundaries checkable rather than described.
This version does not move much code. It makes the boundaries testable, substitutes the handful of types that make most of the
binary crate's contents immovable, and fixes the agent contracts that let the drift accumulate. **It ships no user-visible
change.**

The premise, confirmed by the maintainer: the `freminal` binary crate **is** the egui layer. The goal is therefore not "confine
egui" — egui is already confined, and six of the seven crates name no egui type at all — but to get everything else out of it.

**Why this version exists at all** (maintainer, 2027-01-02): "pause the future work after the .14.x patches to refactor the code
base so we stop accumulating debt", and "I'm perfectly fine being circumspect in this and taking a few minors to get this done."
It runs after the v0.14.x patch series and before v0.17.0 "Control Surface".

## What the audits established, and what they refuted

Two read-only audits ran on 2027-01-02. Both changed the plan, and what they refuted matters as much as what they found.

**The first criterion was wrong.** "A module that names no egui type does not live in the `freminal` crate" is **necessary but not
sufficient**, and the audit refuted it on its own evidence: all eight candidate modules for extraction name `egui` **nowhere, not
even in a comment**, and four of them are still unmovable. The coupling is **transitive**, through a small number of hub types.

**The criterion as amended:** a module that names no egui type, **and depends on nothing that does**, does not live in the
`freminal` crate.

**That is good news, because the hubs are thin.** `ViewState` is 3,137 lines with **four** egui type uses, and every replacement
and converter already exists. Substituting four types unblocks a disproportionate amount of the rest, which is why that is a task
of its own here and not a detail of a later one.

**Confining egui changes behaviour, and that is accepted rather than hidden.** freminal's damage model mirrors egui's hit-testing
and hover semantics: `point_in_chrome_rects` widens rectangles by a live-read `interact_radius`, `PointerChrome::Settling` exists
because egui clears a late pointer's hover, and `take_terminal_band_range` reads the length of egui's `PaintList`. So "1:1
functionality" cannot be claimed for that part. It is documented and measured, not removed.

## Non-goals, stated so they do not creep

- **Not replacing egui**, and not building a toolkit-agnostic abstraction. The audit shows the second is unachievable.
- **Not decomposing `update_frame`** (3,080 lines). Task 122 already looked there and declined; it is the one place where "no
  behaviour change" rests entirely on tests. It is named in a later version, unscoped.
- **Not publishing `libfreminal`.** Making it possible is in scope for the restructuring as a whole; shipping a crate with a
  compatibility promise is an outside surface with its own decision, taken after the core exists (ruling, 2027-01-02).
- **Not touching the `renderer/` ↔ `terminal/` cycle** beyond the two items Task 345 names.
- Not moving tests. About 18,000 of the 28,000 lines in the two largest GUI files are tests, and **their mobility was not
  measured**. That is the cost driver for any later renderer work and it is not this version's problem.

---

## Task Summary

| #   | Task                                     | Scope  | Status | Depends On |
| --- | ---------------------------------------- | ------ | ------ | ---------- |
| 344 | Charters as tests                        | Medium | Stub   | None       |
| 345 | The hub substitutions                    | Medium | Stub   | Task 344   |
| 346 | Agent contracts against structural drift | Small  | Stub   | None       |

Three tasks, which is the budget (`freminal-version-cadence`). **If it overflows, Task 346 goes to v0.16.0 first:** it changes no
code in the product, only `.opencode/`, so it can follow the work it is meant to protect without any of that work being wrong in
the meantime.

---

## Task 344 — Charters as Tests

**Reference:** the restructuring audit of the library crates, 2027-01-02

`agents.md` states each crate's charter in prose. Two of those statements are **false today**:

- **`freminal-buffer` "takes no OS APIs":** `SystemTime::now()` is called at `buffer/lifecycle.rs:590` and `:602`, in production
  code — the file's `cfg(test)` section does not begin until line 796.
- **`freminal-common` "holds no business logic":** about 10,300 lines of configuration loading, layering and saving live there,
  using `std::fs` and `std::env` and pulling in `clap`, `dirs`, `toml` and `tempfile`.

**The reason this happened is that a description cannot fail.** This is the recurring fault class of this codebase — a check that
reports success without examining what it claims to cover — applied to architecture. There are about twenty-five recorded
instances of it, and the counter-example to copy is `internal_notes_never_reach_the_bundle`, which plants a marker and asserts its
absence rather than asserting that a function was called.

**Approach:** a test per charter that fails when the charter is broken. At minimum: no OS API in `freminal-buffer`, no egui type in
any library crate (measured at **0** in common, buffer and notify, and **1** in the emulator, so this one nearly passes already),
and the crate dependency direction.

**The `freminal-common` violation is not fixed here** — it is Task 348, in the next version. So that charter's test must land
**with a named exception and a task that clears it**, in the manner of the NixOS repository's tracked-upstream-fix manifest: the
test fails if a *new* violation appears, and fails if a listed exception outlives the task named as its clearer. An exception with
no clearer, or a test that merely skips the crate, would reproduce the fault it is meant to fix.

**Fix the `freminal-buffer` violation here.** It is two calls, and leaving it would mean shipping a charter test with an exception
for something a day's work closes.

**Verification:** each test is shown failing against a deliberately broken tree before it is trusted. A charter test that has never
been seen to fail is the fault class again. **Scope:** Medium.

---

## Task 345 — The Hub Substitutions

**Reference:** audits A and B, 2027-01-02. This is the task that unblocks the rest.

Four hub types are why modules that name no egui type still cannot leave the binary crate. They are thin, and every replacement
already exists in the tree.

**`ViewState` (3,137 lines) uses exactly four egui types:** `Pos2` at `:2108` and `:2286`, `Key` at `:2123`, and `Modifiers` at
`:1926` and `:2874`. The replacements are `freminal_common::geometry::Point`, `BindingKey` (`keybindings.rs:83`) and
`BindingModifiers` (`:420`), and the converters are already written (`egui_key_to_binding_key`, `egui_mods_to_binding_mods`).

**The `renderer/` ↔ `terminal/` cycle is exactly two items**, with the re-export paths checked:

- **`PaneFocus`** is a two-variant enum with no egui in it, at `input.rs:1240`. **Its living there is the only reason a
  14,000-line file is in the renderer's module graph.**
- **`visible_window_start_for`** (`coords.rs:37`) is a one-line `const fn` over a snapshot.

Also in scope: `PaneRenderCache.scrollbar_thumb_last_frame`.

**`freminal-module-cohesion` and `freminal-extend-or-extract` govern where each moved type lands**, and the second one explicitly:
this task is the "give it a home rather than make something bigger" case, so a proposal for a new module is expected rather than
grudged. A split that widens visibility is to be declined, not taken quietly.

**Verification:** the cycle is gone, shown by the module graph and not by assertion; `ViewState` names no egui type; the charter
test from Task 344 covers the result so it cannot come back. **No behaviour change**, which here is genuinely checkable because
the substituted types are equivalent and the converters already exist. **Scope:** Medium.

---

## Task 346 — Agent Contracts Against Structural Drift

**Reference:** the same audits. `.opencode/` is the orchestrator's to edit.

The skills did not prevent any of this, and the audit named four reasons. All four are fixable, and none of them is "an agent
ignored a rule".

1. **Every skill fires on *adding*, none on *accumulating*.** `freminal-extend-or-extract` asks the right question when a branch is
   added to a long function. **Nothing asks it of a function that is already 3,080 lines.**
2. **No skill owns cross-layer message passing.** `freminal-reply-path` owns replies to the child. Nothing owns the general case —
   "layer A holds a fact layer B must answer with" — which is why there are at least **nine** bespoke transports with
   **seventeen** sets of bounds between them.
3. **Charters are prose.** Task 344 makes them tests; this makes the contract say that a charter without a test is not a charter.
4. **`#[allow(clippy::too_many_lines)]` is self-certifying.** `update_frame` carries one whose comment asserts that sub-functions
   "would not reduce the coupling" — an assertion nothing tests, written by the person who wanted the allow.

**Approach:** a skill that fires on accumulation, not only on addition; a skill that owns cross-layer hand-offs, which Task 349
then has something to conform to; the charter rule; and a rule that a suppression asserting a fact must cite what checks it.

**Verification is the hard part and must not be skipped.** A skill that is not loaded changes nothing, so each addition is checked
by its description actually matching the situation it is for. **Scope:** Small.

---

## Order

- **Task 344 first**, because Task 345's result has to be held by a test or it will drift back.
- **Task 345 immediately after 344.** It is what unblocks v0.16.0 and most of what follows, and it is mechanical.
- **Task 346 may run at any time**, in parallel, and touches no product code.
