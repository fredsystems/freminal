# PLAN_CRATE_BOUNDARIES.md — v0.16.0 "Crate Boundaries"

> **STATUS: ENRICHED STUB. The premise gate is cleared** (maintainer, 2027-01-02), so the goal below is settled and the design is
> not. **Only what is marked as a ruling is settled;** the rest is there to be reacted to at activation. The subtasks are written
> then, in a session of their own, against the code as it then is (see the `freminal-version-activation` skill). Do not invent them
> early, and do not start a lane from this document.

## Goal

The second half of the premise: having made the boundaries checkable in v0.15.0, **move the things that are on the wrong side of
them.** Three moves, in three different crates, which is why they parallelise: the PTY and session lifecycle out of the emulator,
configuration out of `freminal-common`, and one rule for the hand-offs between layers in place of seventeen.

**It ships no user-visible change.** It runs after v0.15.0 and before v0.17.0 "Control Surface".

## What this version rests on

**Task 345 (the hub substitutions) must have landed.** Until `ViewState` names no egui type and `PaneFocus` has a home, a module
that names no egui type still cannot leave the binary crate, because the coupling is transitive. That is the amended criterion:
a module must name no egui type **and depend on nothing that does**.

**Task 344's charter tests must have landed**, because Task 348 clears an exception those tests name. A split whose result nothing
holds in place is a split that drifts back.

---

## Task Summary

| #   | Task                                            | Scope  | Status | Depends On     |
| --- | ----------------------------------------------- | ------ | ------ | -------------- |
| 347 | PTY and session lifecycle out of the emulator   | Large  | Stub   | Task 345       |
| 348 | Config and persistence out of `freminal-common` | Large  | Stub   | Tasks 344, 345 |
| 349 | One rule for bounded hand-offs                  | Medium | Stub   | Tasks 345, 346 |

Three tasks, which is the budget by count, but **two of them are Large and that is the real risk** — not the count. A version is
2–3 days (`freminal-version-cadence`), and a crate extraction is not a thing that can be half done and left. **If it overflows,
Task 349 goes to the next version first:** it is the only one of the three that changes no crate boundary, and the two genuinely
missing bounds it would otherwise have carried are already being fixed in v0.14.2 as B.190 and B.191, so deferring it leaves
nothing unbounded.

---

## Task 347 — PTY and Session Lifecycle Out of `freminal-terminal-emulator`

**Reference:** the restructuring audit of the library crates, 2027-01-02

The emulator crate owns the PTY and the session lifecycle as well as the terminal state machine, and the binary crate reaches
around it. What the audit measured:

- **`WindowCommand` is defined at `freminal-terminal-emulator/src/io/mod.rs:475`** and named by **11 binary files, 2 emulator
  files and 0 windowing files.** It is a message the binary sends itself through the emulator's crate.
- **`InputEvent` appears in 0 windowing files and 54 binary files.** `freminal-windowing` cannot reach the PTY at all.
- **The binary depends directly on `portable-pty`** (`freminal/Cargo.toml:232`), alongside the emulator that also owns it.

**The lift is clean, which is why it is first.** The parser imports only *types* from `crate::io`, and there are **0 references
from `ansi.rs` and `ansi_components/` to `terminal_handler/`**, with 14 handler files importing the parser rather than the reverse.
So the parser (about 32,000 lines) is separable today — though **extracting the parser is a later version, not this one**. This
task only needs that fact to be sure the PTY can leave without dragging the state machine with it.

**Two things sit inside the handler that look like they should move and must not be moved carelessly:** the file transfer (about
16,300 lines) and the kitty graphics host reads. Both are policy-gated and off by default, and **`default = []` has nothing gated
behind it, so a core build has never been attempted.** Attempting one is a cheap way to discover what the real boundary is;
"effects behind a trait" is a named later task and this one should not quietly take it on.

**Approach, not ruled:** the PTY, the spawn path and the session lifecycle become their own crate or a clearly bounded module with
the binary depending on it directly, and `portable-pty` stops being a dependency of two crates at once. `freminal-vendored-crates`
applies to anything that touches the vendored crates, including registering a new workspace member everywhere it has to be
registered. **Verification:** the charter tests from Task 344 extended to the new boundary; no behaviour change, with the spawn and
close paths covered by the tests Tasks 197, 199, 294 and 296 already built. **Scope:** Large.

---

## Task 348 — Config, Layout and Persistence Out of `freminal-common`

**Reference:** the same audit. Clears an exception Task 344's charter test names.

About **10,300 lines** of configuration loading, layering and saving live in `freminal-common`, using `std::fs` and `std::env` and
pulling in `clap`, `dirs`, `toml` and `tempfile`. The crate's charter says it holds shared types and utilities only, and no
business logic.

**The useful measurement: every OS dependency in `freminal-common` is in that one group.** So splitting it out makes the remainder
OS-free as a consequence rather than as a second effort — which is the argument for doing this as one task instead of a sweep.

**What must keep working, and is easy to break:** `freminal-config-options` mandates the `ConfigPartial` / `apply_partial` wiring
for every option, and the fault it exists to prevent is an option the user sets that silently does nothing. A crate split that
quietly drops a field from `apply_partial` reproduces exactly that. **Every option must be shown to still take effect**, not
merely to still compile. `cargo xtask site-data` must still generate, since it exports the configuration reference
(`freminal-site-data`).

**Approach, not ruled:** configuration, layouts and persistence become their own crate; `freminal-common` keeps the shared types.
Whether `buffer_states/` also leaves `freminal-common` is a **later version** and deliberately not bundled here — it has no OS
dependency, so it is not what makes the crate's charter false. **Verification:** the charter test's exception for this crate is
removed, not amended; every config option round-trips; the Home Manager module and its test still agree. **Scope:** Large.

---

## Task 349 — One Rule for Bounded Hand-Offs

**Reference:** audit A, 2027-01-02. Re-scoped — read this before assuming what it is.

**This task was "extract the routing crate" and is not.** Audit A refuted that grouping on its own evidence: all eight candidate
modules name `egui` nowhere, and four of them still cannot move. The verdicts were **in** `kitty_clipboard.rs` (generic over its
token type, touches no GUI state); **needs a decision** `clipboard_reads.rs`, `paste_events.rs` and `host_capabilities.rs`
(routing, but each reads GUI-owned state — the pane tree, `ViewState`, `PerWindowState`, or is an `impl FreminalGui`); and **out**
`program_status_watch.rs` (notification policy), `selection_unit.rs` (holds `ViewState.selection`), `search_engine.rs` (pure work,
and its own doc comment says "Nothing here knows about the GUI") and `link_open.rs` (allow-list policy plus I/O).

**The crate extraction is conditional on Task 345 and is not planned.** What is planned is the thing the audit found underneath it.

**There are not four hand-rolled transports. There are at least nine** — the audit added `search_reply.rs` (a one-slot hand-off
that *replaces* an unread reply), `viewport_effects.rs`, `osc99/glue.rs`, `consent/mod.rs` and `pty.rs`'s
`WindowCommandBudget` to the four already known. Between them they bound their queues in **seventeen different ways, with seven
named disagreements**:

- Drop-newest, drop-oldest and replace all appear, with no shared rule about which is right when.
- The same number `1024` is **two unrelated constants** (`MAX_QUEUED_GUI_REPLIES` on a channel that also carries keystrokes, and
  `REPLY_QUEUE_CAPACITY` on a dedicated reply channel).
- "An empty queue admits one oversized item" is implemented **twice, separately, with different constants** — 16 MiB in
  `pty.rs:1752` and 4 MiB in `pty_writer.rs:41`.
- Per-pane, per-window and per-process scopes are mixed, and the paste-read bound of 16 is **per process**, not per window.

**The two genuinely unbounded queues are not in this task.** `pending_raw_keys` and `LinkRoute` are B.190 in v0.14.2, and the
reply queue that bounds count but not bytes is B.191 there, because a missing bound is a patch item. By the time this task runs
they are fixed — **under whatever rule suited each of them**, which is precisely the state this task reconciles.

**Approach, not ruled:** one named policy for overflow, scope and reporting, which every hand-off conforms to or documents a
reason not to. Task 346's cross-layer skill is what a future hand-off is then held to, so this task and that one are a pair: the
rule, and the contract that keeps new code following it. **Verification:** a boundary test per hand-off, and a test that a new
hand-off added without a declared bound is caught — without that second one, this is a rename. **Scope:** Medium.

---

## Later, named and unscoped

Recorded so that nothing here quietly takes them on, and so they are not forgotten. **A third restructuring version is named but not
scoped** (ruling, 2027-01-02): it is decided against the code as it is then, not now.

- **The message vocabulary crate** — `InputEvent`, `WindowCommand`, `GuiReply`, `TerminalSnapshot` in one place. Waits for
  Task 347.
- **`buffer_states/` out of `freminal-common`.** No OS dependency, so it is not what makes that charter false; it waits for
  Task 348.
- **The parser crate** — `ansi.rs` and `ansi_components/`, about 32,000 lines, measured as separable today.
- **Effects behind a trait** — the file transfer and the kitty graphics host reads. A core build with `default = []` has never
  been attempted, and attempting one is how this gets its real scope.
- **The `renderer/` ↔ `terminal/` cycle beyond its two items**, geometry confinement, and `update_frame` (3,080 lines). The two
  largest GUI files are about 18,000 lines of tests out of 28,000, **interleaved** — `widget.rs` has 38 separate `#[cfg(test)]`
  items with production code between them, so anyone who greps the first one gets a misleading answer. The mobility of those
  tests is unmeasured and is the cost driver here.
- **`libfreminal`, made possible but not published.** Publishing carries a compatibility promise and is an outside surface with
  its own decision, taken after the core exists (ruling, 2027-01-02).
