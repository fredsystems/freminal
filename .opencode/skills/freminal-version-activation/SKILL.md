---
name: freminal-version-activation
description: Use ONLY in the freminal repository when activating a version from MASTER_PLAN.md whose plan document is a stub (no per-subtask breakdown), when fleshing out / decomposing any version's tasks into implementable subtasks, or when the maintainer refines what a planned feature should be. Carries the premise gate that is mandatory for a minor and does not apply to a patch -- agree with the maintainer what the minor is for, and rule absorb-or-shift, before decomposing anything or spawning any lane -- plus the freminal-specific reading list for activation recon, the decomposition heuristics peculiar to this codebase (types-before-behaviour-before-render, reverse-PTY-write paths, config-option wiring, escape-sequence data updates, benchmark capture), and which skill owns each downstream step. The generic just-in-time planning policy and subtask contract live in the shared plan-decomposition skill.
---

# Freminal: version activation specifics

The generic policy -- two-tier plans, just-in-time decomposition, the
orchestrator/implementer division of labour, the five-part subtask
contract and its template, and the "no unresolved design decision
reaches the implementer" rule -- lives in **`plan-decomposition`**.
Read that first. This skill only carries what is specific to freminal.

## The premise gate: before any decomposition

**A minor is not activated by decomposing it. It is activated by
agreeing with the maintainer what it is for.** Do the recon below first,
far enough to know what the current code makes cheap and what it makes
expensive -- then stop and have this conversation. Decompose nothing,
and spawn no lane, until it has happened.

**This gate is for a minor.** A patch carries work with no new surface
and no unsettled design, so asking what each item is for and who
reaches for it is ceremony. A patch needs only the rulings its items
still owe.

This exists because of a structural fact about this project, recorded in
`DESIGN_DECISIONS.md` ("When a Feature Turns Out to Be More"): there is
one maintainer and no team of engineers or users grounding a feature
before code is written. So the design review that a team would hold
before implementation cannot happen then. It happens at activation, or
it happens as a pile of mid-task rulings, which is the same review
arriving late and more expensively.

**What the orchestrator brings to it**, per task in the version:

- What the task is *for*, in a sentence a user would recognise -- not
  what it does.
- Who reaches for it, and when. "I don't know" is the useful answer when
  it is true, and is itself a finding.
- **What the stub does not decide.** A stub is a *straw man written to be
  reacted to*, not a record of decisions taken. Do not defend one, and
  do not present one as settled; only text marked as the maintainer's
  ruling is settled.
- What the code makes cheap or expensive, from the recon -- so the
  maintainer's feedback is priced rather than hypothetical.

**What comes back** is feedback on the tasks, refinements, and new ideas.
Expect the shape of the feature to change. That is the mechanism working,
not a planning failure.

**Then the orchestrator rules absorb-or-shift, and writes two things into
the version's plan:** the premise of each task, in the maintainer's terms,
and the absorb-or-shift call with its reasoning. The gate is not passed
until both are there, and a later session resumes from them. The test is in `freminal-version-cadence`, "When a feature turns
out to be more". The maintainer has delegated this call, so the only
thing that keeps it honest is that the reasoning is recorded and can be
found wrong later.

**Shifting every later minor back one version is the normal escape
hatch.** It is cheap -- about 77 lines in `MASTER_PLAN.md`, the
version-named plan files and a few `docs/vt` entries, all inside this
repository, with no published commit subject affected. Task numbers
never move; version numbers move freely. Reach for the shift rather
than quietly trimming what the maintainer asked for, or quietly
doubling the version.

## Activation recon: what to read in this repo

Before decomposing anything, read the *current code* the version will
touch. In freminal that means:

- `Documents/MASTER_PLAN.md` (the version's row and its dependencies)
  and the version's own stub document.
- The `freminal-architecture` skill, for the lock-free PTY/GUI split
  and the crate dependency direction the version must not violate.
- For escape-sequence work: the reference data under
  `docs/vt/sequences/`, **and the authoritative external spec**. Do
  not scope escape-sequence work from memory of what a sequence does.
- For anything in the egui rendering stack:
  `Documents/EGUI_UPGRADE_ASSUMPTIONS.md`, because the chrome-caching
  work depends on undocumented egui 0.35.0 behaviour.

## Freminal decomposition heuristics

These are the seams this codebase actually splits along:

- **Types/state before behaviour before render.** A typical
  parser/handler/renderer feature splits cleanly: (a) add the typed
  state in `freminal-common`, (b) wire the parser/handler in
  `freminal-terminal-emulator`, (c) transport it via the snapshot,
  (d) render in `freminal`. Each is its own subtask, in that order.
  Because `freminal-common` sits at the bottom of the dependency
  graph, (a) is also the natural foundation-first subtask when the
  version will run as parallel workstreams -- see
  `parallel-work-isolation`.
- **Audit before implement.** When current behaviour is ambiguous -- a
  reused OSC number, a stubbed-but-typed handler, a "verify
  completeness" item -- the first subtask is a READ-ONLY audit whose
  findings feed the implementation subtasks. Do not fold the audit into
  the first implementation subtask.
- **Reverse-PTY-write features** (notification activation, transfer
  acks, query responses -- anything where the terminal writes back to
  the application) get an explicit subtask for the write path. A reply
  the PTY thread can compute is written by the handler through its
  `write_csi_response` / `write_osc_response` / `write_dcs_response` /
  `write_apc_response` helpers (S8C1T-aware). A reply only the GUI can
  produce is sent as a typed `GuiReply` in `InputEvent::Reply` on the
  pane's input channel, and the handler frames it (Task 130); long-lived
  GUI-side consumers hold a `Weak` handle (`Pane::reply_tx`).
  Layout startup commands go through `Pane::input_tx` as
  `InputEvent::Key`, so they are recorded like typed input (Task 147.10).
  A new channel needs maintainer sign-off.
- **Config options** follow the `freminal-config-options` wiring
  checklist as their own subtask, never bolted onto a feature subtask.
  The `ConfigPartial` / `apply_partial` omission is a known
  silent-failure class in this repo.
- **Escape-sequence changes** carry a final subtask for the mandatory
  reference-data update (`freminal-escape-sequence-docs`).
- **Benchmarked hot paths** carry a before/after capture subtask
  (`performance-benchmarks` for the procedure,
  `freminal-bench-table` for which bench file covers what).

## Verification in every subtask

Every implementation subtask names these, and leaves them green:

```text
cargo test --all
cargo clippy --all-targets --all-features -- -D warnings
```

Plus `cargo xtask check-windows` before any PR touching
`#[cfg(windows)]`, `portable-pty`, paths, or threads
(`freminal-windows-crosscheck`).

## Status, once activated

Set the version to `In progress` and its tasks to `Planned` as part of
writing the breakdown. Every subsequent transition -- including the one
that gets forgotten, advancing to `Complete` when the PR merges -- is
governed by **`freminal-plan-status-lifecycle`** for this repo's
vocabulary and two-table invariant, and by
**`plan-sequencing-discipline`** for the generic rules (merge is the
completion trigger, the merge barrier, no forward dependencies).

## When to stop and ask

The generic stop conditions are in `plan-decomposition`. Freminal
additions:

- **The premise gate above has not happened for this activation.** If
  you are decomposing a minor whose premise the maintainer has not
  agreed, stop -- a stub agreed months ago is not agreement, because a
  stub settles nothing. This is the one stop condition that fires
  before any work, not during it.

  A session cut off mid-decomposition does not restart the gate: what
  carries over is the **record**, not the session. But the record has
  to be one: both things the gate has written into the version's plan,
  the premise of each task and the absorb-or-shift call with its
  reasoning. A line saying the premise was agreed is not a record of
  agreeing it, and a new session that finds only that asks again.
- The external spec the version targets is unstable or under active
  revision. Do not decompose against a moving target; keep the version
  a stub and note the instability.
- The version touches the egui stack and
  `EGUI_UPGRADE_ASSUMPTIONS.md`'s assumptions no longer hold against
  the pinned version.
- Decomposition would require a new PTY write channel, a new crate, or
  a change to the snapshot transport. Those are architecture decisions
  (`freminal-architecture`, `freminal-extend-or-extract`), not
  decomposition ones.
