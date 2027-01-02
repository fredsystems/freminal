# MASTER_PLAN.md — Freminal Feature Roadmap

## Overview

This document tracks all development work for Freminal. Agents executing any task MUST read
this document first for context on dependencies and ordering.

All tasks are governed by the rules in `agents.md`, including the mandatory testing, benchmarking,
and plan document maintenance rules.

### Version Roadmap

| Version | Codename                                 | Plan Document                                                                  | Tasks                                                                                         | Status      |
| ------- | ---------------------------------------- | ------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------- | ----------- |
| v0.2.0  | —                                        | (Tasks 1–35 below)                                                             | 35                                                                                            | Done        |
| v0.3.0  | Daily Driver                             | (retired — see DESIGN_DECISIONS.md)                                            | 36–44                                                                                         | Complete    |
| v0.4.0  | Search & Protocol                        | (retired — see DESIGN_DECISIONS.md)                                            | 45–52                                                                                         | Complete    |
| v0.5.0  | Multi-Instance & Visual                  | (retired — see DESIGN_DECISIONS.md)                                            | 53–58                                                                                         | Complete    |
| v0.6.0  | Foundation                               | (retired — see DESIGN_DECISIONS.md)                                            | 62–67                                                                                         | Complete    |
| v0.7.0  | Recording & Layouts                      | (retired — see DESIGN_DECISIONS.md, FREC_FORMAT.md, LAYOUT_FORMAT.md)          | 59,61,68,69                                                                                   | Complete    |
| v0.8.0  | Correctness & Polish                     | (retired — see DESIGN_DECISIONS.md)                                            | 70–71                                                                                         | Complete    |
| v0.9.0  | Modern Workflow Terminal                 | (retired — see DESIGN_DECISIONS.md)                                            | 72–77, 94–95, 98, 106–110                                                                     | Complete    |
| v0.10.0 | Beautification & Fonts                   | (retired — see DESIGN_DECISIONS.md)                                            | 111–113                                                                                       | Complete    |
| v0.11.0 | Kitty: Notifications & Graphics          | (retired — see DESIGN_DECISIONS.md)                                            | 99–101, 114                                                                                   | Complete    |
| v0.11.1 | Correctness Fixes                        | (retired — see DESIGN_DECISIONS.md)                                            | 115–117                                                                                       | Complete    |
| v0.12.0 | Scrollback Memory & Performance          | (retired — see DESIGN_DECISIONS.md)                                            | 118–125                                                                                       | Complete    |
| v0.13.0 | Kitty: Foundations & Safety              | (retired — see DESIGN_DECISIONS.md)                                            | 126–132, 138–140, 147–151                                                                     | Complete    |
| v0.13.1 | Kitty: Shipped-Protocol Conformance      | (retired — see DESIGN_DECISIONS.md)                                            | 134–137, 152–159                                                                              | Complete    |
| v0.13.2 | Clipboard, Changelog & Website           | (retired — see DESIGN_DECISIONS.md)                                            | 19, 97, 160–179, 182–184                                                                      | Complete    |
| v0.13.3 | Kitty: Text Sizing, Transfer & Clipboard | (retired — see DESIGN_DECISIONS.md)                                            | 102–104, 133, 141, 146, 185–188, 195, 197, 198, 204–206                                       | Complete    |
| v0.13.4 | Kitty: Protocol Completion               | (retired — see DESIGN_DECISIONS.md)                                            | 142–145, 180, 181, 193, 194, 196, 199–203, 207, 209–211, 213–221, 225, 228, 234, 237, 241–257 | Complete    |
| v0.14.0 | Power-User Toolkit                       | (retired — see DESIGN_DECISIONS.md)                                            | 78–83, 96, 208, 258–282, 284–289, 292–294, 296–298, 300                                       | Complete    |
| v0.14.1 | Patch                                    | `PLAN_VERSION_140_1.md`                                                        | 295, 301, 334–343, 350                                                                        | In progress |
| v0.14.2 | Patch                                    | `PLAN_VERSION_140_2.md`                                                        | B.159–B.161, B.163, B.164, B.166, B.171, B.190–B.194, 295.C1, 295.C2, Tasks 351–353           | Stub        |
| v0.15.0 | Charters and Hubs                        | `PLAN_CHARTERS_AND_HUBS.md`                                                    | 344–346                                                                                       | Stub        |
| v0.16.0 | Crate Boundaries                         | `PLAN_CRATE_BOUNDARIES.md`                                                     | 347–349                                                                                       | Stub        |
| v0.17.0 | Control Surface                          | `PLAN_CONTROL_SURFACE.md`                                                      | 302–304                                                                                       | Stub        |
| v0.18.0 | Rewind                                   | `PLAN_REWIND.md`                                                               | 305–307                                                                                       | Stub        |
| v0.19.0 | Agent Host                               | `PLAN_AGENT_HOST.md`                                                           | 308–311                                                                                       | Stub        |
| v0.20.0 | Command Blocks                           | `PLAN_COMMAND_BLOCKS.md`                                                       | 312–315                                                                                       | Stub        |
| v0.21.0 | Remote                                   | `PLAN_REMOTE.md`                                                               | 86a, 86b                                                                                      | Stub        |
| v0.22.0 | Remote Sessions                          | `PLAN_REMOTE_SESSIONS.md`                                                      | 86c, 86d                                                                                      | Stub        |
| v0.23.0 | Text Input                               | `PLAN_TEXT_INPUT.md`                                                           | 88a–88c                                                                                       | Stub        |
| v0.24.0 | Accessibility                            | `PLAN_ACCESSIBILITY.md`                                                        | 89a, 89b, 316                                                                                 | Stub        |
| v0.25.0 | Reflow and Scrolling                     | `PLAN_REFLOW_AND_SCROLLING.md`                                                 | 317–320                                                                                       | Stub        |
| v0.26.0 | Status Bar                               | `PLAN_STATUS_BAR.md`                                                           | 85, 321                                                                                       | Stub        |
| v0.27.0 | Event Hooks                              | `PLAN_EVENT_HOOKS.md`                                                          | 84a, 84b                                                                                      | Stub        |
| v0.28.0 | Hook Integrations                        | `PLAN_HOOK_INTEGRATIONS.md`                                                    | 84c, 84d                                                                                      | Stub        |
| v0.29.0 | Smoothness                               | `PLAN_SMOOTHNESS.md`                                                           | 322–325                                                                                       | Stub        |
| v0.30.0 | Panes and Windows                        | `PLAN_PANES_AND_WINDOWS.md`                                                    | 326–328                                                                                       | Stub        |
| v0.31.0 | Small Features                           | `PLAN_SMALL_FEATURES.md`                                                       | 18, 91a, 93, 329                                                                              | Stub        |
| v0.32.0 | Small Features II                        | `PLAN_SMALL_FEATURES_II.md`                                                    | 290, 291, 299, 330                                                                            | Stub        |
| v0.33.0 | Terminal Conformance                     | `PLAN_TERMINAL_CONFORMANCE.md`                                                 | 331–333                                                                                       | Stub        |

**The roadmap from v0.14.1 on was rearranged on 2027-01-02.** What a version may hold, and when a patch runs, is in the
`freminal-version-cadence` skill: about three planned tasks, and patches after a minor until the defects it left are gone. Further
patches therefore appear in this table as they are needed. A patch's items keep their `FUTURE_PLANS.md` numbers until it is
activated, and get task numbers then. Why the versions are in this order is in `DESIGN_DECISIONS.md`, "The Order of the Roadmap
(2027-01-02)". The table ends where the ranked work does; more versions follow as work appears.

**Two restructuring minors were inserted on 2027-01-02, and every later minor moved back two versions.** v0.15.0 "Charters and
Hubs" and v0.16.0 "Crate Boundaries" pay down the structural debt before any further feature work, on the maintainer's
instruction: "pause the future work after the .14.x patches to refactor the code base so we stop accumulating debt", and "I'm
perfectly fine being circumspect in this and taking a few minors to get this done." Their premise gate is cleared, so their goal
is settled; their subtasks are not, and a **third restructuring version is named but deliberately unscoped** (see
`PLAN_CRATE_BOUNDARIES.md`, "Later, named and unscoped"). What used to be v0.15.0 is now v0.17.0, and so on through v0.33.0.

**A plan document is no longer named after its version** (maintainer, 2027-01-02). A minor's document is named for what the
version is — `PLAN_REWIND.md`, `PLAN_TERMINAL_CONFORMANCE.md` — and **this table is the only place that maps a version to a
document.** Seventeen documents were renamed when the two restructuring minors were inserted, because the alternative was to
rename them again on the next reorder and the table itself says the order is a queue. The rule has one exception by design:
**a patch keeps its version-derived name** (`PLAN_VERSION_140_1.md`), because a patch belongs to the minor it cleans up after and
cannot move. Do not put a version number in a new minor's filename.

**The order is a queue, not a commitment** (maintainer, 2027-01-02). When a feature turns out to be more than its stub says, the
orchestrator either lets the version absorb it or moves every later minor back one version to make room. It never goes into a
patch, which carries only work with no new user-facing surface and no unsettled design.
**So a task's version can change, and its number cannot.** A stub is there to be reacted to at activation, and only what it
marks as the maintainer's ruling is settled before then. The rule and the test are in `DESIGN_DECISIONS.md`, "When a Feature Turns Out to Be More".

**Decided in advance, for when a version turns out too large** (maintainer, 2027-01-02):

- **v0.14.1 holds ten items besides Tasks 301 and 334, which is over budget.** If it overflows, B.167 and B.169 move to v0.14.2
  first. Neither is a fault that misleads or loses anything: B.169 is cosmetic and older than v0.14.0, and B.167 limits a cost and
  corrects nothing.
- **v0.25.0 holds four tasks, and that is accepted.** If it overflows, Task 318 is the one to drop. Nothing depends on it, and it
  waits for a design decision with no peer to copy.

**Worked out from the same budget on the same day:**

- **v0.14.2 grew to nineteen items, and is seventeen after relief — still well over budget.** **The relief was taken on 2027-01-02:** B.162 and B.165 move
  to the next patch, as decided in advance, because three consent-gate defects (Tasks 351–353) were placed at the front of
  the version ahead of the cosmetic work. Both are old and cosmetic. If it overflows again, B.163 and B.164 go next, on the
  same reasoning.
  are old and cosmetic. It held nine when this was worked out; **B.190, B.191 and B.192 were added on 2027-01-02** — two missing
  bounds found by the restructuring audits, placed in a patch because a bound adds no user-facing surface, and one wrong documented
  default found in Task 335's sweep.
- **v0.31.0 and v0.32.0 hold four tasks each, which is within budget,** because one in each is Small. If v0.31.0 overflows, Task 93
  comes out first; if v0.32.0 does, Task 330.

**v0.8.0 is a hard gate.** No work on v0.9.0 or later begins until v0.8.0 (Tasks 70 and 71)
is complete. v0.8.0 closes every correctness and hygiene gap identified in the post-v0.7.0
senior-engineer audit, plus the full UX Top-20. This is non-negotiable: we do not build new
features on top of latent correctness debt.

**Retiring completed plans.** Once a version is complete and nothing open still depends on its
plan document, the document is deleted: its durable decisions move to `DESIGN_DECISIONS.md` (and
format specs to their own reference documents), open items move to `FUTURE_PLANS.md` or a later
stub, and the full text stays in git history. v0.3.0–v0.14.0 have been retired this way,
including the v0.13.x overview, which was retired when v0.13.4 shipped.

**Tiered planning.** Per the `freminal-version-activation` skill, plan documents are written
in two tiers. An activated version carries a **full per-subtask breakdown**, written against the
current code (v0.14.0's plan, since retired, was the most recent example). v0.13.2 is fully activated: Tasks 160–169 and 171–173 were decomposed between 2026-12-10
and 2026-12-12, Tasks 97, 170 and 174–179 on 2026-12-13 (Activation 2), Tasks 182 and 183 on
2026-12-14, and Task 19 on 2026-12-14. On 2026-12-14 v0.13.2 was re-scoped to what `main` holds
plus Task 19's freminal-side phases: Tasks 141 and 103 moved to v0.13.3, and 142–145, 180 and
181 to v0.13.4. v0.13.3 is fully decomposed:

- Tasks 141, 103, 133 and 185 were decomposed on 2026-12-17.
- Tasks 186–188 were decomposed on 2026-12-18.
- Tasks 102, 104 and 146 were decomposed on 2026-12-18 (maintainer: decomposed, not started).
  The maintainer accepted every recommendation and started 102 (Phase 0) and 104 on
  2026-12-19; 146 starts once 102's Phase 0 merges.

v0.14.0 was activated on 2026-12-26 with a
version-level breakdown, each task's own subtasks being written by its lead when it started. Its plan
is retired (git history). **Tasks 268–272 were added to v0.14.0 on
2026-12-30**, after a read-only audit of URL detection (commissioned to answer whether Task 83a's
expanded detection was worth doing) found unbounded work on untrusted terminal output. Task 268 fixes
two quadratics and adds caps; Task 269 builds the fuzzing that should have found them and did not;
Task 270 fixes OSC 8 hyperlink hashing and comparison, and absorbed Task 272's
scrollback-memory fix when the caps alone proved insufficient (`R270.5`; Task 272 keeps its number); Task 271 fixes line
feeds inside left/right margins. Three carry security advisories, drafted and published with their
fixes. The audit's own answer came on 2026-12-31 and **Task 83a was declined and dropped** on the strength of it. **Task 208 (the Nix binary cache) was added to v0.14.0 on 2026-12-31**, from `FUTURE_PLANS.md` C.7, once the maintainer had created the cache and added its token. Every version not yet activated (v0.14.2 onward, and v0.14.1 apart from Tasks 301 and 334) is an
**enriched stub**: goal, task summary, the rulings made so far and a proposed design, but **no subtask
decomposition** — that happens in a dedicated session when the version is activated, against
the code as it then exists. Capturing a durable decision in a far-term stub is expected;
inventing its subtasks early is not.

**Beautification & Fonts is v0.10.0, not an end-of-roadmap task.** The major UI
beautification pass (theme-consistent modals/toasts, bundled glyph assets) and the bundled-font
overhaul (ligature + powerline coverage out of the box) solve the same problem — the bare-bones
visual baseline — from different angles, and are highly intertwined, so they ship together. They
landed early deliberately: later versions introduce
more modals and overlays, and every new modal inherits whatever visual baseline exists. Paying
down the visual debt first means later work is styled by construction rather than retrofitted.
See `DESIGN_DECISIONS.md`, "UI Chrome Styling and Bundled Assets".

**v0.12.0 is a bug-fix, performance and structural-cleanup release.** It ships no new protocol
support and no new user-facing features: the scrollback-memory effort (Tasks 118–120), the CPU
performance remediation umbrella (Task 121, now closed), the orchestration extraction
(Task 122), which is a no-behaviour-change refactor rather than a fix or an optimisation, and
its three successors — the GL measurement harness (Task 123), damage model remediation
(Task 124), and performance parity and residual remediation (Task 125), which refuted every
rendering lever and remediated the one material gap, scrollback eviction, with the `RowStore`.
Tasks 102 (Kitty File Transfer) and 103
(Multiple Cursors) were planned for
v0.12.0 and **moved to v0.13.0** when it was redefined; their plan content moved unchanged.
The version's durable decisions are in `DESIGN_DECISIONS.md` (Tasks 118–125).

**Task 120 completed after Tasks 123–125, and that is a deliberate, recorded
deviation.** The shared `plan-sequencing-discipline` skill holds that the completed set must
be a contiguous prefix and that a plan may merge only when every lower-numbered plan is
complete. freminal has never operated that invariant globally — task numbers here are
**allocation order, not execution order** (Task 73 is a stub below completed 74–77; Tasks 18
and 19 are pending below everything). Versions, not numbers, carry execution order. Tasks 123
and 124 are therefore **not** blocked behind Task 120. On 2026-10-08 Task 120 was re-scoped
from "Compression-Aware Windowed Reflow" to "Resize Coalescing and Reflow Cost" after
measurement refuted the windowed-reflow premise at the default scrollback depth; the
windowed design was recorded, and dropped on 2027-01-02 as not worth its cost. The re-scoped task landed in v0.12.0
(merged 2026-10-08 via PR #532), completing the version.

**Full kitty protocol compliance (v0.13.x).** v0.13.0 was re-activated and re-scoped on
2026-10-08 from "Transfer, Cursors & Text" (Tasks 102–104) to **1:1 compliance with every
current, stable kitty protocol extension**, split into point releases v0.13.0–v0.13.4. An overview plan held the audit, milestones and
cross-milestone decisions, and a per-point-release plan held each point release's tasks; all of
them are retired into `DESIGN_DECISIONS.md` (the cross-milestone decisions are in "Kitty
Protocol Compliance: Scope and Cross-Milestone Decisions (v0.13.x)"). A code-grounded audit of all 14 kitty
protocol pages found that every protocol freminal already claimed (graphics, keyboard, OSC 99,
underlines) has real spec deviations, and that six protocol pages (pointer-shape stacks,
unscroll, colour control, DECCARA, clipboard OSC 5522, misc extensions) were not on the
roadmap at all. The audit also found that OSC 66 has no Contour collision. The plan adds
seven shared foundation tasks (128–134) ahead of the protocol tasks, plus a safety gate
(Task 126) for three pre-existing security/panic bugs. Issue #531 (inactive-pane cursor) is
Task 127. The kitty **drag-and-drop** protocol (Task 105) was marked stable upstream on
2026-06-12 (kitty #9984 closed) and moved from its deferred document into v0.13.4. It is
still blocked locally by winit 0.30's DnD API. On 2026-12-25 the maintainer took it out of v0.13.4, with the other tasks that
cannot start yet (189, 190–192) and the two that do not gate a release (208, 212); all seven are
in `FUTURE_PLANS.md` Category C.

**Dropped tasks.** Task 90 (Windows Platform Quality Pass) and Task 92 (Terminfo Self-Install)
were dropped during the post-v0.9.0 roadmap review. See the "Dropped Tasks" section below for
rationale.

See `FUTURE_PLANS.md` for deferred items. Its whole backlog was gone through on 2027-01-02, and it lists which entries moved into
a version and which were deleted. Split panes were subsumed by Task 58. Task 56 (Session Restore) was subsumed by Task 61.

---

## Branch & Workflow Rules

- All implementation work is done on **feature branches**, never directly on `main`.
- Branch naming: `task-NN/short-description` (e.g., `task-02/cli-config`).
- **Pre-commit hooks must NOT be skipped** — `--no-verify` is forbidden.
- Each task branch is merged to `main` via pull request after completion.
- See `agents.md` "Branch & Commit Workflow" section for full rules.

---

## Task Summary

**Next free task number: 354.** This line is the only source for it. Do not work it out from the table: another lane may hold a
number that the table here does not show yet.

- **The orchestrator allocates a number before it starts a lane,** and raises this line in the same change. **A lane never picks
  its own.** A lane that needs one stops and asks.
- **A number belongs to the task and stays with it** when the task moves to another version. Tasks move often, so numbers counted
  per version would turn every move into a rename, and subtasks, cleanup entries and published commits all carry the number
  (maintainer, 2027-01-02).
- **A bare number whose rows have letters means the whole group:** "Task 84" is Tasks 84a to 84d.

| #   | Task                                        | Plan Document                                          | Status      | Dependencies                  |
| --- | ------------------------------------------- | ------------------------------------------------------ | ----------- | ----------------------------- |
| 1   | Custom Terminal Renderer                    | (retired; in git history)                              | Complete    | None                          |
| 2   | CLI Args + TOML Config                      | (retired; in git history)                              | Complete    | None                          |
| 3   | Settings Modal                              | (retired; in git history)                              | Complete    | Task 2                        |
| 4   | Deployment Flake                            | (retired; in git history)                              | Complete    | Task 2                        |
| 5   | Font Ligatures                              | (retired; in git history)                              | Complete    | Task 1                        |
| 6   | Test Gap Coverage                           | (retired; in git history)                              | Complete    | None                          |
| 7   | Escape Sequence Coverage                    | (retired; in git history)                              | Complete    | None                          |
| 8   | Primary Screen Scrollback                   | (retired; in git history)                              | Complete    | None                          |
| 9   | tmux Compat + Logging                       | (retired; in git history)                              | Complete    | None                          |
| 10  | vttest Cursor Movement                      | (retired; in git history)                              | Complete    | None                          |
| 11  | Theming                                     | (retired; in git history)                              | Complete    | Tasks 2, 3                    |
| 12  | Terminfo Audit                              | (retired; in git history)                              | Complete    | None                          |
| 13  | Image Protocol Support                      | (retired; in git history)                              | Complete    | Task 1                        |
| 14  | Bug Fixes: Modes/URL/Selection              | (retired; in git history)                              | Complete    | None                          |
| 15  | Launch program from arg                     | (retired; in git history)                              | Complete    | None                          |
| 16  | Github Action for building and releasing    | (retired; in git history)                              | Complete    | None                          |
| 17  | Update readme                               | (retired; in git history)                              | Complete    | None                          |
| 18  | Client-Side Update Mechanism                | `PLAN_SMALL_FEATURES.md` (Task 18)                     | Stub        | Tasks 2, 3, 19                |
| 19  | Website & Update Feed (freminal.com)        | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 182, 183; separate repo |
| 20  | DEC Private Mode Coverage                   | (retired; in git history)                              | Complete    | None                          |
| 21  | Tab Stop Correctness                        | (retired; in git history)                              | Complete    | None                          |
| 22  | vttest Integration Test Suite               | (retired; in git history)                              | Complete    | None                          |
| 23  | Blinking Text                               | (retired; in git history)                              | Complete    | None                          |
| 24  | Benchmark Improvements                      | (retired; in git history)                              | Complete    | None                          |
| 25  | Code Quality Refactoring                    | (retired; in git history)                              | Complete    | None                          |
| 26  | Bool-to-Enum Mode Refactor                  | (retired; in git history)                              | Complete    | None                          |
| 27  | FIXME/TODO Audit                            | (retired; in git history)                              | Complete    | None                          |
| 28  | Code Comment Audit                          | (retired; in git history)                              | Complete    | None                          |
| 29  | God File Refactoring                        | (retired; in git history)                              | Complete    | All other tasks               |
| 30  | Clippy Allow Audit                          | (retired; in git history)                              | Complete    | None                          |
| 31  | Dead Code Audit                             | (retired; in git history)                              | Complete    | None                          |
| 32  | Playback Feature Flag                       | (retired; in git history)                              | Complete    | None                          |
| 33  | WezTerm & Ghostty Palettes                  | (retired; in git history)                              | Complete    | None                          |
| 34  | Window Background Opacity                   | (retired; in git history)                              | Complete    | None                          |
| 35  | Kitty Keyboard Protocol                     | (retired; in git history)                              | Complete    | None                          |
| 53  | Multiple Windows                            | See `DESIGN_DECISIONS.md`                              | Complete    | Task 36 (Tabs)                |
| 54  | Background Images                           | (retired; in git history)                              | Complete    | Task 34                       |
| 55  | Custom Shaders                              | See `DESIGN_DECISIONS.md`                              | Complete    | Task 1                        |
| 58  | Built-in Multiplexer (Split Panes)          | See `DESIGN_DECISIONS.md`                              | Complete    | Task 36 (Tabs)                |
| 59  | FREC v2: Recording Overhaul                 | See `FREC_FORMAT.md`, `DESIGN_DECISIONS.md`            | Complete    | Task 58                       |
| 61  | Saved Layouts (Session Templates)           | See `LAYOUT_FORMAT.md`, `DESIGN_DECISIONS.md`          | Complete    | Tasks 36, 58                  |
| 68  | Platform Performance Triage                 | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 69  | UI Polish & Settings Completeness           | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 62  | freminal-windowing crate + event loop       | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 63  | Single-window migration                     | See `DESIGN_DECISIONS.md`                              | Complete    | Task 62                       |
| 64  | Multi-window parity                         | See `DESIGN_DECISIONS.md`                              | Complete    | Task 63                       |
| 65  | Frame pacing + idle optimization            | See `DESIGN_DECISIONS.md`                              | Complete    | Task 63                       |
| 66  | Cleanup + eframe removal                    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 64                       |
| 67  | Window spawn truncation diagnostic          | See `DESIGN_DECISIONS.md`                              | Complete    | Task 64                       |
| 70  | Code Correctness & Hygiene Sweep            | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 71  | UX Completeness & Polish Sweep              | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 72  | OSC 133 Command Blocks                      | See `DESIGN_DECISIONS.md`                              | Complete    | v0.8.0                        |
| 73  | Command Gutters                             | See `DESIGN_DECISIONS.md`                              | Complete    | Task 72                       |
| 74  | Broadcast Input to Panes                    | See `DESIGN_DECISIONS.md`                              | Complete    | v0.8.0, Task 58               |
| 75  | Workspace-Scoped Environment                | See `DESIGN_DECISIONS.md`                              | Complete    | v0.8.0, Task 61               |
| 76  | Notification System (OSC 9 / OSC 777)       | See `DESIGN_DECISIONS.md`                              | Complete    | v0.8.0, Task 72               |
| 77  | Smart Paste Guard                           | See `DESIGN_DECISIONS.md`                              | Complete    | v0.8.0                        |
| 78  | Profiles + Quick Profile Switching          | See `DESIGN_DECISIONS.md`                              | Complete    | Task 260                      |
| 79  | Theme Preview + Color Picker                | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 260, 261                |
| 80  | Font Ligatures Per-Profile Toggle           | See `DESIGN_DECISIONS.md`                              | Complete    | Task 78                       |
| 81  | Search Cost, Caps and Benchmark             | See `DESIGN_DECISIONS.md`                              | Complete    | None (re-scoped, R140.1)      |
| 82  | Quick-Select / Hints Mode                   | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 260, 261                |
| 83  | Command Palette                             | See `DESIGN_DECISIONS.md`                              | Complete    | Task 260                      |
| 83a | Expanded Auto-Detection                     | (dropped)                                              | Dropped     | —                             |
| 84a | Hooks: Event List and Payloads              | `PLAN_EVENT_HOOKS.md` (Task 84a)                       | Stub        | Tasks 72, 76, 86a, 86c        |
| 84b | Hooks: Lua Runtime, First Events            | `PLAN_EVENT_HOOKS.md` (Task 84b)                       | Stub        | Task 84a                      |
| 84c | Hooks: What a Hook May Do                   | `PLAN_HOOK_INTEGRATIONS.md` (Task 84c)                 | Stub        | Tasks 84b, 303                |
| 84d | Hooks: Status Bar and Notifications         | `PLAN_HOOK_INTEGRATIONS.md` (Task 84d)                 | Stub        | Tasks 84c, 85                 |
| 85  | Powerline-Capable Status Bar                | `PLAN_STATUS_BAR.md` (Task 85)                         | Stub        | None                          |
| 86a | SSH Launch and Terminfo                     | `PLAN_REMOTE.md` (Task 86a)                            | Stub        | Task 151                      |
| 86b | Layouts on a Remote Host                    | `PLAN_REMOTE.md` (Task 86b)                            | Stub        | Task 86a                      |
| 86c | Remote Detach and Reattach                  | `PLAN_REMOTE_SESSIONS.md` (Task 86c)                   | Stub        | Task 86b                      |
| 86d | Predictive Echo                             | `PLAN_REMOTE_SESSIONS.md` (Task 86d)                   | Stub        | Task 86c                      |
| 87a | AI Assist — Advisory (opt-in)               | `FUTURE_PLANS.md` (C.9)                                | Deferred    | Task 72                       |
| 87b | AI Assist — Generative (opt-in)             | `FUTURE_PLANS.md` (C.9)                                | Deferred    | Task 87a                      |
| 88a | Input Methods (IME)                         | `PLAN_TEXT_INPUT.md` (Task 88a)                        | Stub        | Task 88b                      |
| 88b | A CJK Face for the Chrome                   | `PLAN_TEXT_INPUT.md` (Task 88b)                        | Stub        | None                          |
| 88c | Windows Session: AltGr, Fish, Manual Checks | `PLAN_TEXT_INPUT.md` (Task 88c)                        | Stub        | Windows machine (B.28, B.78)  |
| 89a | Connect the Accessibility Tree              | `PLAN_ACCESSIBILITY.md` (Task 89a)                     | Stub        | None                          |
| 89b | Expose Commands, Output and Exit Codes      | `PLAN_ACCESSIBILITY.md` (Task 89b)                     | Stub        | Task 89a                      |
| 90  | Windows Platform Quality Pass               | (dropped)                                              | Dropped     | —                             |
| 91a | Local Crash Log                             | `PLAN_SMALL_FEATURES.md` (Task 91a)                    | Stub        | None                          |
| 91b | Crash Log Upload                            | (dropped)                                              | Dropped     | —                             |
| 92  | Terminfo Self-Install                       | (dropped)                                              | Dropped     | —                             |
| 93  | Config Import from Other Terminals          | `PLAN_SMALL_FEATURES.md` (Task 93)                     | Stub        | None                          |
| 94  | Tab Title Precedence (OSC vs custom)        | See `DESIGN_DECISIONS.md`                              | Complete    | v0.8.0 (71.1)                 |
| 95  | Persist Custom Tab Names in Layouts         | See `DESIGN_DECISIONS.md`                              | Complete    | v0.8.0 (71.1), Task 61        |
| 96  | Per-Pane Title Bar                          | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 58, 261                 |
| 97  | Dynamic Tab Width & Overflow                | See `DESIGN_DECISIONS.md`                              | Complete    | v0.8.0 (71.1)                 |
| 98  | Block Close on Running Commands             | See `DESIGN_DECISIONS.md`                              | Complete    | Task 72                       |
| 99  | Kitty Desktop Notifications (OSC 99)        | See `KITTY_PROTOCOL_REFERENCE.md`                      | Complete    | v0.9.0 (Task 76)              |
| 100 | Kitty Graphics Protocol Completion          | See `KITTY_PROTOCOL_REFERENCE.md`                      | Complete    | Task 13                       |
| 101 | Kitty Keyboard Compliance (encoding-only)   | See `KITTY_PROTOCOL_REFERENCE.md`                      | Complete    | Task 35                       |
| 102 | Kitty File Transfer (OSC 5113)              | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 129, 130, 133           |
| 103 | Multiple Cursors (CSI)                      | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 127, 128, 131, 132, 141 |
| 104 | Kitty Text Sizing (OSC 66)                  | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 103, 129, 134           |
| 105 | Kitty Drag & Drop (OSC 72)                  | `FUTURE_PLANS.md` (C.4)                                | Planned     | Tasks 102, 133; winit DnD     |
| 106 | Pre-0.9.0 Bug Closure (Release Gate)        | See `DESIGN_DECISIONS.md`                              | Complete    | v0.9.0 features               |
| 107 | Build Version Embedding                     | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 108 | About Modal & Attribution                   | See `DESIGN_DECISIONS.md`                              | Complete    | Task 107                      |
| 109 | Active-Pane Highlight Correctness (Gate)    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 58                       |
| 110 | Focus Follows Mouse (Toggleable)            | See `DESIGN_DECISIONS.md`                              | Complete    | Task 58                       |
| 111 | Bundled Font / Icon (CaskaydiaCove)         | See `DESIGN_DECISIONS.md`                              | Complete    | v0.8.0, v0.9.0                |
| 112 | UI Beautification (ChromeStyle)             | See `DESIGN_DECISIONS.md`                              | Complete    | Task 111                      |
| 113 | Resize / Reflow Scroll Corruption           | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 114 | Kitty Keyboard: egui-blocked keys           | See `DESIGN_DECISIONS.md`                              | Complete    | Task 101                      |
| 115 | DECSCNM Per-Pane Per-Cell Reverse Video     | See `DESIGN_DECISIONS.md`                              | Complete    | Task 58                       |
| 116 | Text Selection Release/Stuck Fix            | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 117 | DECDWL/DECDHL/DECSLRM Buffer Completeness   | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 118 | Compact Cell Representation                 | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 119 | Scrollback Compression (LZ4)                | See `DESIGN_DECISIONS.md`                              | Complete    | Task 118                      |
| 120 | Resize Coalescing and Reflow Cost           | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 118, 119                |
| 121 | Performance Remediation                     | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 122 | Orchestration Extraction                    | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 123 | GL Pipeline Measurement Harness             | See `DESIGN_DECISIONS.md`                              | Complete    | Task 122                      |
| 124 | Damage Model Remediation                    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 123                      |
| 125 | Performance Parity and Residual Remediation | See `DESIGN_DECISIONS.md`                              | Complete    | Task 124                      |
| 126 | Pre-existing Safety Gate                    | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 127 | Unfocused / Inactive-Pane Cursor (#531)     | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 128 | Prefix/Intermediate-Aware CSI Dispatch      | See `DESIGN_DECISIONS.md`                              | Complete    | Task 126                      |
| 129 | Kitty Wire Infrastructure                   | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 130 | Reverse-Path & Capability-Query Consistency | See `DESIGN_DECISIONS.md`                              | Complete    | Task 129                      |
| 131 | Screen-Scoped State & Reset Lifecycle       | See `DESIGN_DECISIONS.md`                              | Complete    | Task 130.1-130.3 (foundation) |
| 132 | Colour Foundation                           | See `DESIGN_DECISIONS.md`                              | Complete    | Task 126                      |
| 133 | Shared Consent Prompt                       | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 134 | Unicode Width & Segmentation Conformance    | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 135 | Graphics Protocol Conformance               | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 126, 129–131            |
| 136 | Graphics Placement Model & Z-Layers         | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 134, 135 (part A)       |
| 137 | Keyboard Protocol Conformance               | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 128, 131; option (b)    |
| 138 | Desktop Notifications (OSC 99) Conformance  | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 129, 130                |
| 139 | Pointer Shapes (OSC 22) Completion          | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 129–131                 |
| 140 | Underline & SGR Parity                      | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 141 | Misc Protocol Extensions                    | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 128, 131                |
| 142 | Unscroll (CSI + T)                          | See `DESIGN_DECISIONS.md`                              | Complete    | Task 128                      |
| 143 | DECCARA / DECSACE                           | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 128, 140                |
| 144 | Color Control (OSC 21) & Colour Stack       | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 128–130, 132            |
| 145 | Kitty Shell-Integration Compatibility       | See `DESIGN_DECISIONS.md`                              | Complete    | Task 129                      |
| 160 | Freminal-Owned Clipboard                    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 156 (hybrid clipboard)   |
| 161 | PRIMARY Selection                           | See `DESIGN_DECISIONS.md`                              | Complete    | Task 160                      |
| 162 | Full-Redraw Shaping Cost                    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 156                      |
| 163 | Output-Flood CPU Against Peers              | See `DESIGN_DECISIONS.md`                              | Complete    | Task 156                      |
| 164 | System Fallback Coverage Index              | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 165 | Fuzzing Review: Time, Load, Coverage        | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 166 | Full Present After a Font Change            | See `DESIGN_DECISIONS.md`                              | Complete    | Task 164                      |
| 167 | Font-Change Stall: Chrome Font Reuse        | See `DESIGN_DECISIONS.md`                              | Complete    | Task 164                      |
| 168 | Cursor Left in Scrollback After Reflow      | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 169 | CI Action Pins: Exact Tag Comments          | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 160, 165                |
| 170 | Stale Input-Reporting Modes (#617)          | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 171 | Superlinear ESC-Dense String Parsing        | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 172 | Nix Package Rebuilds on Every Commit        | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 173 | Cheap Debug Buffer Consistency Check        | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 174 | Flood Comparison: CPU per Line              | See `DESIGN_DECISIONS.md`                              | Complete    | Task 163                      |
| 175 | Reverse-Wraparound Parity with xterm        | See `DESIGN_DECISIONS.md`                              | Complete    | Task 168                      |
| 176 | Clipboard Review Follow-Ups                 | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 160, 161                |
| 177 | Reflow and Image Review Follow-Ups          | See `DESIGN_DECISIONS.md`                              | Complete    | Task 168                      |
| 178 | Settings Picker: Non-Mono Nerd Fonts        | See `DESIGN_DECISIONS.md`                              | Complete    | Task 161                      |
| 179 | Coverage From the Live Wayland Test         | See `DESIGN_DECISIONS.md`                              | Complete    | Task 160                      |
| 180 | Tab Groups and Tab Bar Revamp               | See `DESIGN_DECISIONS.md`                              | Complete    | Task 97                       |
| 181 | Shell Prompt After Reset Terminal           | See `DESIGN_DECISIONS.md`                              | Complete    | Task 170                      |
| 182 | Changelog: Fragments and History            | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 183 | Escape-Sequence Reference as Data           | See `DESIGN_DECISIONS.md`                              | Complete    | Task 182                      |
| 184 | Pre-Release Fixes From the User Docs        | See `DESIGN_DECISIONS.md`                              | Complete    | Task 19 (Phase C)             |
| 185 | Layout Picker                               | See `DESIGN_DECISIONS.md`                              | Complete    | Task 184                      |
| 186 | Kitty Program Status (OSC 7501)             | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 72, 129, 130, 131       |
| 187 | Graphics `t=s` Non-Blocking Open            | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 135, 148                |
| 188 | Kitty 0.51 Terminal Controls                | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 21, 76                  |
| 189 | Kitty Keyboard: Lock-State Bits             | `FUTURE_PLANS.md` (C.5)                                | Stub        | Task 137; winit lock state    |
| 190 | Kitty 1.0 Input Protocols (TENTATIVE)       | `FUTURE_PLANS.md` (C.6)                                | Tentative   | kitty 1.0; Tasks 128–130, 141 |
| 191 | Kitty 1.0 Text & Rendering (TENTATIVE)      | `FUTURE_PLANS.md` (C.6)                                | Tentative   | kitty 1.0; Task 104           |
| 192 | Kitty 1.0 Small Additions (TENTATIVE)       | `FUTURE_PLANS.md` (C.6)                                | Tentative   | kitty 1.0; Tasks 105, 135     |
| 193 | Cluster and Block-Text Table Reclamation    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 104                      |
| 194 | Pending-Wrap Cursor State                   | See `DESIGN_DECISIONS.md`                              | Complete    | Task 104                      |
| 195 | v0.13.3 Fuzz Coverage                       | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 102, 104, 146           |
| 196 | OSC Parser Bulk Terminator Scan             | See `DESIGN_DECISIONS.md`                              | Complete    | Task 102                      |
| 197 | Pane Close Submits Typed Input              | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 198 | Abandoned Deps & Vendored-Crate Hygiene     | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 199 | Wakeable PTY Reader                         | See `DESIGN_DECISIONS.md`                              | Complete    | Task 197                      |
| 200 | SGR Decoration Completion                   | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 104, 140                |
| 201 | Program-Status Attention                    | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 76, 186                 |
| 202 | Kitty File Transmission Consent             | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 133, 146, 148, 187      |
| 203 | Triple-Click Line Selection on Wide Words   | See `DESIGN_DECISIONS.md`                              | Complete    | Task 104                      |
| 207 | Wide-Glyph Integrity Across Buffer Ops      | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 104, 195                |
| 208 | Nix Binary Cache (Cachix)                   | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 209 | Website Config Reference (freminal side)    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 19                       |
| 210 | FREC Compression                            | See `DESIGN_DECISIONS.md`                              | Complete    | Task 59                       |
| 211 | Click to Move the Cursor at a Prompt        | See `DESIGN_DECISIONS.md`                              | Complete    | Task 145                      |
| 212 | macOS Option-as-Alt Check (137.C17)         | `FUTURE_PLANS.md` (C.8)                                | Stub        | Tasks 137, 152; macOS run     |
| 213 | DECLRMM Full-Width Region Scroll            | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 117, 177                |
| 214 | OS Dark-Mode Preference as an Enum          | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 52, 183                 |
| 215 | Keep a Scrolled-Back View Through Output    | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 159, 177                |
| 216 | Website: Hide a Stale Nightly               | See `DESIGN_DECISIONS.md`                              | Complete    | Task 19                       |
| 217 | Nightly Fuzz Keeps Crash Details            | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 165, 195                |
| 218 | Shell Tests Isolated From the Host's /etc   | See `DESIGN_DECISIONS.md`                              | Complete    | Task 145                      |
| 219 | Bash Reads the System Startup Files         | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 181, 218                |
| 220 | Line-Size Controls With L/R Margins         | See `DESIGN_DECISIONS.md`                              | Complete    | Task 194                      |
| 221 | Triple-Click Selects the Logical Line       | See `DESIGN_DECISIONS.md`                              | Complete    | Task 203                      |
| 241 | Clipboard Fuzz Oracle False Positive        | See `DESIGN_DECISIONS.md`                              | Complete    | Task 195                      |
| 225 | Transparent Background Colours              | See `DESIGN_DECISIONS.md`                              | Complete    | Task 144                      |
| 242 | Typos Gate Clean on main                    | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 244 | Double-Click Word Characters                | See `DESIGN_DECISIONS.md`                              | Complete    | Task 221                      |
| 234 | Finish Recordings on Fatal Exits            | See `DESIGN_DECISIONS.md`                              | Complete    | Task 210                      |
| 228 | Lib-Only Cross-Platform Check               | See `DESIGN_DECISIONS.md`                              | Complete    | Task 201                      |
| 237 | zsh and fish Integration Parity             | See `DESIGN_DECISIONS.md`                              | Complete    | Task 219                      |
| 248 | File-Transfer Symlink mtime Panic           | See `DESIGN_DECISIONS.md`                              | Complete    | Task 102                      |
| 252 | Kitty Clipboard Debug Test Counter Flake    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 146                      |
| 245 | Notification Errors Logged by Kind          | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 247 | Seeded Random Source for Clipboard Fuzz     | See `DESIGN_DECISIONS.md`                              | Complete    | Task 241 (241.C8); B.69       |
| 246 | Torn Text-Sizing Block's Scrollback Rows    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 142                      |
| 250 | Fuzz: Placement Dropped at Unscroll         | See `DESIGN_DECISIONS.md`                              | Complete    | Task 142                      |
| 251 | Fuzz: Text-Sizing Block Past the Bottom     | See `DESIGN_DECISIONS.md`                              | Complete    | Task 104                      |
| 249 | Cell Edits Erase Torn Block's Scrollback    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 246                      |
| 253 | Unscroll Drops a Straddling Image           | See `DESIGN_DECISIONS.md`                              | Complete    | Task 142; fixes Task 250      |
| 254 | Escape-Sequence Audit: Code Fixes           | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 255 | Escape-Sequence Audit: Reference Data       | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 256 | Presentation and Terminal State Reports     | See `DESIGN_DECISIONS.md`                              | Complete    | Task 254                      |
| 257 | Tab Group Line and Chip Count Legibility    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 180                      |
| 243 | Mouse Reporting Edge Cases                  | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 97, 170                 |
| 206 | Spawn Error Details                         | See `DESIGN_DECISIONS.md`                              | Complete    | Task 198                      |
| 146 | Kitty Clipboard (OSC 5522)                  | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 102.1-102.4, 133        |
| 204 | Chunked Graphics Frame Hold                 | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 136, 187                |
| 205 | Text Sizing Review Follow-Ups               | See `DESIGN_DECISIONS.md`                              | Complete    | Task 104                      |
| 147 | v0.13.0 Correctness Cleanup                 | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 130, 131                |
| 148 | Security & Fuzz Findings Remediation        | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 149 | zbus 6 Migration & Notification Backends    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 138                      |
| 150 | Desktop Notification Backend Extraction     | See `DESIGN_DECISIONS.md`                              | Complete    | Task 149                      |
| 151 | Own TERM & Terminfo Distribution            | See `DESIGN_DECISIONS.md`                              | Complete    | Task 140                      |
| 152 | macOS Option as Alt & Per-Side Alt          | See `DESIGN_DECISIONS.md`                              | Complete    | Task 147; Tasks 137.3–137.4   |
| 153 | Cursor-Trail Damage (#592)                  | See `DESIGN_DECISIONS.md`                              | Complete    | Task 134 (merge order)        |
| 154 | xdg-terminal-exec: --app-id, --hold (#593)  | See `DESIGN_DECISIONS.md`                              | Complete    | `main` merged (#594, #595)    |
| 155 | Missing-Repaint Audit & Fixes (#570)        | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 156 | Steady-Load CPU Diagnosis & Fixes           | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 157 | Replies While a Window Is Hidden            | See `DESIGN_DECISIONS.md`                              | Complete    | Task 155                      |
| 158 | Hidden-Tab Sizing (first-switch flash)      | See `DESIGN_DECISIONS.md`                              | Complete    | Task 154 (shared files)       |
| 159 | GUI Anchors Through Reflow                  | See `DESIGN_DECISIONS.md`                              | Complete    | Task 158 (same lane)          |
| 258 | Remove the Legacy OSC 133 Marker            | See `DESIGN_DECISIONS.md`                              | Complete    | None (was B.79)               |
| 259 | GUI-Originated Changes in Recordings        | See `DESIGN_DECISIONS.md`                              | Complete    | Task 210 (was B.36)           |
| 260 | v0.14.0 UI and Action Foundation            | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 261 | Chrome Painter Idiom and Chrome Font        | See `DESIGN_DECISIONS.md`                              | Complete    | None (absorbs B.13)           |
| 262 | Modern-Look Retrofit                        | See `DESIGN_DECISIONS.md`                              | Complete    | Tasks 261, 79, 83             |
| 263 | Stale Soft-Wrap Marks After an Erase        | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 264 | Insert-Mode Text Never Wraps                | See `DESIGN_DECISIONS.md`                              | Complete    | Task 263                      |
| 265 | Keyboard Pane Moves                         | See `DESIGN_DECISIONS.md`                              | Complete    | None; before Task 96          |
| 266 | Keys Reach the Shell Past a Surface         | See `DESIGN_DECISIONS.md`                              | Complete    | Task 83 (found it)            |
| 267 | A Covered Dialog Still Answers Keys         | See `DESIGN_DECISIONS.md`                              | Complete    | Task 83 (found it)            |
| 268 | URL Detection Cost and Caps                 | See `DESIGN_DECISIONS.md`                              | Complete    | None (from the 83a audit)     |
| 269 | Fuzz the Consumers of Stored State          | See `DESIGN_DECISIONS.md`                              | Complete    | None (from Task 268)          |
| 270 | OSC 8 Link Hashing and Comparison           | See `DESIGN_DECISIONS.md`                              | Complete    | None (from Task 269)          |
| 271 | Line Feed With Left/Right Margins           | See `DESIGN_DECISIONS.md`                              | Complete    | 142, 195, 207, 213; from 269  |
| 272 | OSC 8 Link Memory in Scrollback             | See `DESIGN_DECISIONS.md`                              | Complete    | Lands in Task 270 (R270.5)    |
| 273 | Held-Writer Recording Test Hang (macOS)     | See `DESIGN_DECISIONS.md`                              | Complete    | Task 259 (its tests)          |
| 274 | A Time Limit for a Batch of Output          | See `DESIGN_DECISIONS.md`                              | Complete    | None (from Task 271)          |
| 275 | Pane Freeze When a Program Ends in a Flood  | See `DESIGN_DECISIONS.md`                              | Complete    | Task 274                      |
| 276 | Copy and Resize of Compressed Scrollback    | See `DESIGN_DECISIONS.md`                              | Complete    | Task 269 (its scaling tests)  |
| 277 | Documentation Filter for `xtask-check`      | See `DESIGN_DECISIONS.md`                              | Complete    | None (from the PCC audit)     |
| 278 | Build Script Churn and `vergen`             | See `DESIGN_DECISIONS.md`                              | Complete    | None (absorbs B.145)          |
| 279 | Docs-Only PRs Skip the Clippy Hook          | See `DESIGN_DECISIONS.md`                              | Complete    | None (from the PCC audit)     |
| 280 | Dependency Bump Round                       | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 281 | A Shortcut Replaces the Default             | See `DESIGN_DECISIONS.md`                              | Complete    | None (was B.147)              |
| 282 | Font Zoom Belongs to the Tab                | See `DESIGN_DECISIONS.md`                              | Complete    | None (found in validation)    |
| 284 | Search Bar Border Left Behind               | See `DESIGN_DECISIONS.md`                              | Complete    | None; before the rest of 262  |
| 285 | Patched Versions on Advisories              | See `DESIGN_DECISIONS.md`                              | Complete    | None                          |
| 286 | Prune Superseded Build Units                | See `DESIGN_DECISIONS.md`                              | Complete    | None (maintainer, 2026-12-31) |
| 287 | A Commit Hook for the Spelling Gate         | See `DESIGN_DECISIONS.md`                              | Complete    | None (from Task 285)          |
| 288 | The Markdown Gate CI Does Not Run           | See `DESIGN_DECISIONS.md`                              | Complete    | None (from Task 287)          |
| 289 | Bounds on Reported Working Directories      | See `DESIGN_DECISIONS.md`                              | Complete    | None (from Task 276)          |
| 290 | Bundled Shaders, Picker, Warning Colour     | `PLAN_SMALL_FEATURES_II.md` (Task 290)                 | Stub        | B.157 (absorbs B.84)          |
| 291 | Session-Scoped Settings                     | `PLAN_SMALL_FEATURES_II.md` (Task 291)                 | Stub        | None                          |
| 292 | Repeated Toasts Are Shown Once              | See `DESIGN_DECISIONS.md`                              | Complete    | None (maintainer)             |
| 293 | A Picker Window Fits Its Terminal           | See `DESIGN_DECISIONS.md`                              | Complete    | None (from Task 262)          |
| 294 | A Dead Last Pane Strands Its Window         | See `DESIGN_DECISIONS.md`                              | Complete    | None (265.C7 exposed it)      |
| 295 | Settings Controls Behind the Close Prompt   | `PLAN_VERSION_140_1.md` (Task 295)                     | Stub        | None (from Task 262)          |
| 296 | A Held Pane Behaves Like a Held Pane        | See `DESIGN_DECISIONS.md`                              | Complete    | Task 294 (its 294.C3)         |
| 297 | The Band Around a Coloured Pane             | See `DESIGN_DECISIONS.md`                              | Complete    | None (maintainer)             |
| 299 | Track Held-Back Dependencies                | `PLAN_SMALL_FEATURES_II.md` (Task 299)                 | Stub        | Task 280 (its seed list)      |
| 298 | A Preset Can Be Found and Used              | See `DESIGN_DECISIONS.md`                              | Complete    | Task 78                       |
| 300 | Printed Text Stays Out of the Log           | See `DESIGN_DECISIONS.md`                              | Complete    | None (from nightly fuzzing)   |
| 301 | Block Compression on Captured Output        | See `DESIGN_DECISIONS.md`                              | Complete    | Task 280 (the lz4_flex hold)  |
| 302 | Control Socket and Read Commands            | `PLAN_CONTROL_SURFACE.md` (Task 302)                   | Stub        | None (split from Task 84)     |
| 303 | Commands That Act                           | `PLAN_CONTROL_SURFACE.md` (Task 303)                   | Stub        | Task 302                      |
| 304 | Shell Completions and Man Page              | `PLAN_CONTROL_SURFACE.md` (Task 304)                   | Stub        | Tasks 302, 303                |
| 305 | Screen History                              | `PLAN_REWIND.md` (Task 305)                            | Stub        | None                          |
| 306 | A Main Frame Function Tests Can Run         | `PLAN_REWIND.md` (Task 306)                            | Stub        | None (was B.126)              |
| 307 | Rewind Overlay                              | `PLAN_REWIND.md` (Task 307)                            | Stub        | Tasks 305, 306                |
| 308 | An Agent Asks for a Block                   | `PLAN_AGENT_HOST.md` (Task 308)                        | Stub        | Task 302                      |
| 309 | An Agent's Approval Request in the Chrome   | `PLAN_AGENT_HOST.md` (Task 309)                        | Stub        | Task 308                      |
| 310 | Status Notifications Lead to Their Pane     | `PLAN_AGENT_HOST.md` (Task 310)                        | Stub        | None (was B.48)               |
| 311 | Program Text Stays Within Its Own Lines     | `PLAN_AGENT_HOST.md` (Task 311)                        | Stub        | Task 310 (was B.49)           |
| 312 | Session Outline and Pager                   | `PLAN_COMMAND_BLOCKS.md` (Task 312)                    | Stub        | None                          |
| 313 | Export a Block                              | `PLAN_COMMAND_BLOCKS.md` (Task 313)                    | Stub        | None                          |
| 314 | The Running Command's Text                  | `PLAN_COMMAND_BLOCKS.md` (Task 314)                    | Stub        | None (was B.131)              |
| 315 | Sticky Command Header                       | `PLAN_COMMAND_BLOCKS.md` (Task 315)                    | Stub        | Task 314                      |
| 316 | A Keyboard Way Into the Menus               | `PLAN_ACCESSIBILITY.md` (Task 316)                     | Stub        | None (was B.106)              |
| 317 | Narrowing a Pane Keeps Its History          | `PLAN_REFLOW_AND_SCROLLING.md` (Task 317)              | Stub        | None (was B.100)              |
| 318 | Double-Size Lines Survive a Resize          | `PLAN_REFLOW_AND_SCROLLING.md` (Task 318)              | Stub        | Task 317 (was B.67)           |
| 319 | Sized Text Survives a Narrowing             | `PLAN_REFLOW_AND_SCROLLING.md` (Task 319)              | Stub        | Task 317 (was B.55)           |
| 320 | Marks Move With Their Text                  | `PLAN_REFLOW_AND_SCROLLING.md` (Task 320)              | Stub        | None (was B.65, B.90)         |
| 321 | Agent Pane Segment                          | `PLAN_STATUS_BAR.md` (Task 321)                        | Stub        | Task 85                       |
| 322 | Pixel Tests on Pull Requests                | `PLAN_SMOOTHNESS.md` (Task 322)                        | Stub        | None (was B.46, B.87)         |
| 323 | Operations Over 1 ms                        | `PLAN_SMOOTHNESS.md` (Task 323)                        | Stub        | Task 322 (was B.19)           |
| 324 | Keystroke Latency and Small Updates         | `PLAN_SMOOTHNESS.md` (Task 324)                        | Stub        | Task 323 (was B.29)           |
| 325 | Redraws That Change Nothing                 | `PLAN_SMOOTHNESS.md` (Task 325)                        | Stub        | Task 322 (was B.11, B.152)    |
| 326 | Divider Faults                              | `PLAN_PANES_AND_WINDOWS.md` (Task 326)                 | Stub        | None (B.123, B.125, B.138)    |
| 327 | Drag Panes With the Mouse                   | `PLAN_PANES_AND_WINDOWS.md` (Task 327)                 | Stub        | Task 326 (was B.142)          |
| 328 | Move Tabs and Groups Between Windows        | `PLAN_PANES_AND_WINDOWS.md` (Task 328)                 | Stub        | None (was B.63)               |
| 329 | Keyboard Copy Mode                          | `PLAN_SMALL_FEATURES.md` (Task 329)                    | Stub        | None                          |
| 330 | Gates That Miss Things                      | `PLAN_SMALL_FEATURES_II.md` (Task 330)                 | Stub        | None (six tooling entries)    |
| 331 | The VT420 Rectangle Commands                | `PLAN_TERMINAL_CONFORMANCE.md` (Task 331)              | Stub        | None (was B.54)               |
| 332 | Images That Start Above Row 0               | `PLAN_TERMINAL_CONFORMANCE.md` (Task 332)              | Stub        | None (was B.76)               |
| 333 | Two Differences From xterm                  | `PLAN_TERMINAL_CONFORMANCE.md` (Task 333)              | Stub        | None (was B.68, B.77)         |
| 334 | Compressed Scrollback Uses Less Memory      | `PLAN_VERSION_140_1.md` (Task 334)                     | Complete    | Task 301                      |
| 335 | Environment Values in the Windows Log       | `PLAN_VERSION_140_1.md` (Task 335)                     | Planned     | None (was B.111)              |
| 336 | Loading a Layout Ends Running Commands      | `PLAN_VERSION_140_1.md` (Task 336)                     | Planned     | None (was B.107)              |
| 337 | The Keypad Does Nothing in Text Fields      | `PLAN_VERSION_140_1.md` (Task 337)                     | Planned     | None (was B.139)              |
| 338 | With a Shader the Terminal Is 8 Points Off  | `PLAN_VERSION_140_1.md` (Task 338)                     | Planned     | None (was B.157)              |
| 339 | A Pane Blended Twice Under a Shader         | `PLAN_VERSION_140_1.md` (Task 339)                     | Planned     | Task 338 (was B.158)          |
| 340 | A Cut-Off Wrapped URL Links Elsewhere       | `PLAN_VERSION_140_1.md` (Task 340)                     | Planned     | None (was B.168)              |
| 341 | A Link's Tooltip Shows the Whole Address    | `PLAN_VERSION_140_1.md` (Task 341)                     | Planned     | None (was B.167)              |
| 342 | `CSI 3 J` Leaves Part of a Sized-Text Block | `PLAN_VERSION_140_1.md` (Task 342)                     | Planned     | None (was B.169)              |
| 343 | A Menu Test Fails Sometimes on macOS        | `PLAN_VERSION_140_1.md` (Task 343)                     | Planned     | None (was B.175)              |
| 344 | Charters as Tests                           | `PLAN_CHARTERS_AND_HUBS.md` (Task 344)                 | Stub        | None                          |
| 345 | The Hub Substitutions                       | `PLAN_CHARTERS_AND_HUBS.md` (Task 345)                 | Stub        | Task 344                      |
| 346 | Agent Contracts Against Structural Drift    | `PLAN_CHARTERS_AND_HUBS.md` (Task 346)                 | Stub        | None                          |
| 347 | PTY and Session Lifecycle Out of Emulator   | `PLAN_CRATE_BOUNDARIES.md` (Task 347)                  | Stub        | Task 345                      |
| 348 | Config and Persistence Out of Common        | `PLAN_CRATE_BOUNDARIES.md` (Task 348)                  | Stub        | Tasks 344, 345                |
| 349 | One Rule for Bounded Hand-Offs              | `PLAN_CRATE_BOUNDARIES.md` (Task 349)                  | Stub        | Tasks 345, 346                |
| 351 | A Program Can Keep a Prompt Covered         | `PLAN_VERSION_140_2.md` (Task 351)                     | Planned     | None (was B.115)              |
| 352 | A Prompt Answered Before It Is Visible      | `PLAN_VERSION_140_2.md` (Task 352)                     | Planned     | None (was B.109)              |
| 353 | A Held Key Confirms Two Prompts             | `PLAN_VERSION_140_2.md` (Task 353)                     | Planned     | Task 352 (was B.135)          |
| 350 | The Backlog Says Where Each Entry Stands    | `PLAN_VERSION_140_1.md` (Task 350)                     | Planned     | None (maintainer, 2027-01-02) |

---

## Dependency Graph

```text
Task 1 (Custom Terminal Renderer) ──► Task 5 (Font Ligatures)

Task 2 (CLI Args + TOML Config) ──┬──► Task 3 (Settings Modal) ──┬──► Task 11 (Theming)
                                   └──► Task 4 (Deployment Flake) │
                                                                   └──► (Task 2 also required)

Task 6 (Test Gap Coverage) ── independent, can run any time

Task 7 (Escape Sequence Coverage) ── independent, can run any time

Task 8 (Primary Screen Scrollback) ── independent, can run any time

Task 9 (tmux Compat + Logging) ── independent, can run any time

Task 10 (vttest Cursor Movement) ── independent, can run any time

Task 12 (Terminfo Audit) ── independent, can run any time

Task 1 (Custom Terminal Renderer) ──► Task 13 (Image Protocol Support)

Tasks 2, 3, 16 ──► Task 18 (Client-Side Update Mechanism)

Task 182 (Changelog), Task 183 (Escape-sequence data) ──► Task 19 (Website & Update Feed; separate repo, shares API contract with Task 18)

Task 20 (DEC Private Mode Coverage) ── independent, complete

Task 21 (Tab Stop Correctness) ── independent, can run any time

Task 22 (vttest Integration Test Suite) ── independent, can run any time

Task 23 (Blinking Text) ── independent, can run any time

Task 24 (Benchmark Improvements) ── independent, can run any time

Task 25 (Code Quality Refactoring) ── independent, can run any time

Task 26 (Bool-to-Enum Mode Refactor) ── independent, can run any time

Task 27 (FIXME/TODO Audit) ── independent, complete

Task 28 (Code Comment Audit) ── independent, complete

Task 29 (God File Refactoring) ── depends on all other tasks (should be last)

Task 30 (Clippy Allow Audit) ── independent, can run any time

Task 31 (Dead Code Audit) ── independent, can run any time

Task 32 (Playback Feature Flag) ── independent, can run any time

Task 33 (WezTerm & Ghostty Palettes) ── independent, can run any time

Task 34 (Window Background Opacity) ── independent, can run any time

Task 35 (Kitty Keyboard Protocol) ── independent, can run any time

Task 58 (Built-in Multiplexer) ── depends on Task 36 (Tabs); subsumes A.2 (Split Panes)

Task 59 (FREC v2 Recording) ── depends on Task 58 (Muxing); removes playback + v1 format
Task 61 (Saved Layouts) ── depends on Tasks 36 (Tabs) + 58 (Muxing); subsumes Task 56
Task 68 (Platform Performance) ── independent; Windows launch spike + macOS idle CPU
Task 69 (UI Polish) ── independent; glyphs, settings gaps, search positioning, settings window

Task 62 (freminal-windowing crate) ── independent (new crate, no existing code touched)
Task 63 (Single-window migration) ── depends on Task 62
Task 64 (Multi-window parity) ── depends on Task 63
Task 65 (Frame pacing + idle opt) ── depends on Task 63 (can run parallel with Task 64)
Task 66 (Cleanup + eframe removal) ── depends on Task 64
```

### Dependency Details

**Task 1 → Task 5:** Task 1 replaces the entire terminal rendering pipeline with a custom OpenGL
renderer (glow shaders via egui PaintCallback), introduces rustybuzz for text shaping, swash for
glyph rasterisation (including color emoji), and builds a glyph atlas with font fallback chain.
Task 5 builds on this by enabling OpenType ligature features (`liga`, `calt`, `dlig`) in the
rustybuzz shaping calls. Task 5 cannot begin until Task 1's shaping and rendering infrastructure
is complete and merged.

**Task 2 → Task 3:** Task 3 (Settings Modal) needs a complete, well-structured config system to
display and modify. Task 2 extends the config with all CLI flags surfaced as TOML options and adds
the `--config` override path. The Settings Modal writes back to TOML, so the config schema must be
stable first.

**Task 2 → Task 4:** Task 4 (Deployment Flake) generates `config.toml` from Nix attributes. The
home-manager module must mirror the final config schema, so Task 2's config extensions must be
complete first.

**Task 6:** Independent. Can run before, during, or after any other task. Recommended to start
early since it improves safety for all subsequent work.

**Task 7:** Independent. Can run before, during, or after any other task. Addresses escape
sequence correctness — critical for basic terminal compatibility (vttest, vim, tmux, etc.).
Recommended to start early since it fixes bugs that affect daily use.

**Task 8:** Independent. Wires the user's scroll offset from the GUI into the PTY thread so
primary-screen scrollback works. The `Buffer` layer already supports offset-based rendering;
this task is purely plumbing. Medium scope (7 subtasks).

**Task 10:** Independent. Addresses vttest cursor movement test failures. Can run any time but
benefits from Task 7's escape sequence fixes being complete.

**Task 11:** Depends on Tasks 2 and 3. Adds ~25 curated embedded color themes (Catppuccin variants,
Dracula, Solarized, Nord, Gruvbox, Tokyo Night, etc.) with a theme picker in the Settings Modal.
Requires the config system (Task 2) and settings UI (Task 3) to be complete. Theme selection
persists to `config.toml` and takes effect immediately via hot-reload.

**Task 12:** Independent. Audits the `freminal.ti` terminfo source for correctness, fixes the
build.rs rerun detection bug, and audits XTGETTCAP responses. Strategy: stay with
`TERM=xterm-256color` (matching WezTerm/Alacritty) and use XTGETTCAP to advertise extra
capabilities (superseded by Task 151: children now get `TERM=xterm-freminal` by default; see
`DESIGN_DECISIONS.md` "TERM Strategy"). Low scope (4 subtasks).

**Task 13:** Depends on Task 1. Implements inline image display via OSC protocols: iTerm2 inline
images (Phase 1), Kitty graphics protocol minimal subset (Phase 2), Sixel (Phase 3, deferred).
Requires the custom OpenGL renderer from Task 1 for GPU-side image textures. Medium-high scope
(9 subtasks across 3 phases).

**Task 18:** Depends on Tasks 2, 3 and 19. Adds a client-side update mechanism: background HTTP
check against the static feed `https://freminal.com/v1/latest.json` (Task 19, stable channel
only; a missing feed is normal), version comparison via `semver`, menu bar indicator, and a
modal dialog for downloading updates. Requires the config system (Task 2) for the `[update]`
section and the settings modal infrastructure (Task 3) as the UI pattern template. The release
workflow already attaches `SHA256SUMS` (Task 19); compressing the raw binaries is the one
release-side change left. In v0.31.0 (`PLAN_SMALL_FEATURES.md`) as an enriched stub; detail in
`PLAN_18_UPDATE_MECHANISM.md`, re-decomposed at activation.

**Task 19:** The project website at `freminal.com`, in a separate public repository
(`fredsystems/freminal-website`), self-hosted as a container image. Re-planned on 2026-12-14:
the Cloudflare Worker, KV cache and Cloudflare Pages design is withdrawn. freminal publishes
the facts (config, CLI, themes, keybindings, structured escape-sequence data, the changelog,
user docs) as a `site-data` bundle on every release and nightly; the website renders them, so
it cannot drift from the code. The update feed Task 18 reads becomes a static
`https://freminal.com/v1/latest.json` built with the site. Depends on Task 182 (the changelog).
Enriched stub; decomposed at activation.

**Task 20:** Independent. Completed. Comprehensive DEC private mode audit — implemented 12 modes
(`?2`, `?42`, `?66`, `?67`, `?69`, `?80`, `?1001`, `?1007`, `?1045`, `?1046`, `?1070`, `?2027`)
and promoted `?2048` and `?7727`. Includes full VT52 parser and DECLRMM left/right margins.

**Task 21:** Independent. Fixes tab stop correctness issues: tab stops lost on resize, TBC Ps=1/2/4/5
not implemented, tab stops shared (not saved) across alternate screen transitions. Low scope
(6 subtasks).

**Task 22:** Independent. Builds a golden-file integration test suite driven by vttest. Captures
terminal buffer state after feeding vttest escape sequences and compares against known-good
snapshots. Covers menus 1, 2, 6, 8, 9 and xterm extensions. Medium-high scope (8 subtasks).

**Task 23:** Independent. Implements SGR 5/6 blinking text rendering. Currently parsed but silently
discarded in `apply_sgr()`. Requires adding `BlinkState` to `FormatTag`, transporting through
snapshots, and driving a GPU-side blink timer. Medium scope (7 subtasks).

**Task 24:** Independent. Fills benchmark gaps (scrollback rendering, shaping cache-miss, alt screen
switch), fixes fragile benchmarks, adds CI compilation checks and optional weekly regression runs.
Medium scope (6 subtasks).

**Task 25:** Independent. Code quality refactoring: split `standard.rs` parser into `dcs.rs`/`apc.rs`,
standardize CSI command naming to ECMA-48 mnemonics (17 renames), split `interface.rs`, inline
`data.rs`, remove dead `scroll()` and `StandardOutput` enum, move `Theme` to `freminal-common`.
Medium scope (8 subtasks).

**Task 26:** Independent. Replaces raw `bool` fields representing terminal modes with the typed
enums already defined in `freminal-common/src/buffer_states/modes/`. Affects `TerminalHandler`
(9 fields), `Buffer` (4 fields), `FreminalAnsiParser` (1 field), `SnapshotModeFields` +
`TerminalSnapshot` (6 fields each), and function signatures (`to_payload`, `send_terminal_inputs`).
Removes 6 clippy bool-suppression attributes. Medium scope (6 subtasks).

**Task 27:** Independent. Complete — all 9 subtasks done. Full audit of `FIXME`, `TODO`, `HACK`,
and `XXX` comments: resolved stale items, promoted actionable items to plan subtasks, added
missing context to retained markers.

**Task 28:** Independent. Complete — all 10 subtasks done. Fixes incorrect comments,
removes stale/noise comments, adds missing doc comments to all public APIs across all crates, and
adds depth/design comments to complex algorithms. Its plan is in git history.

**Task 29:** Depends on all other tasks. The final structural refactor: split god files
(`terminal_handler.rs` at ~9,098 lines, `buffer.rs` at ~6,624 lines, and any other files that
have grown too large) into focused, single-responsibility modules. Should be the last task
executed to avoid merge conflicts with all other work.

**Task 30:** Independent. Full audit of all `#[allow(clippy::...)]` attributes (231 suppressions
across the workspace). Replaces 158 casting suppressions with `conv2` checked/approximate
conversions, fixes 4 minor non-casting suppressions, and documents justification for all remaining
allows. Establishes a `conv2` numeric conversion convention in `agents.md`. Interacts with Task 26
(8 bool-related suppressions are deferred to that task) and Task 29 (some `too_many_lines` allows
will be resolved when god files are split).

**Task 31:** Independent. Stub — requires a full codebase audit of all `pub` items to identify
orphaned APIs that are no longer called from outside their defining module. Rust's dead code lint
only fires on private items, so `pub` functions, methods, types, and constants that lost their
callers during 25+ tasks of refactoring remain undetected. Known likely sources: `TerminalEmulator`
methods (FairMutex elimination), `Buffer` methods (scroll externalization), `TerminalHandler`
methods (escape sequence rework), and `freminal-common` types from earlier designs. Subtasks will
be created after the audit determines scope.

**Task 32:** Independent. Stub — gates the existing playback/recording feature behind a Cargo
feature flag (`playback`) not enabled by default. The feature is fully implemented today but
compiles unconditionally. Dedicated files (`recording.rs`, `playback.rs`) and coupling points in
6 shared files (`args.rs`, `io/mod.rs`, `snapshot.rs`, `interface.rs`, `gui/mod.rs`, `main.rs`)
need `#[cfg(feature = "playback")]` gating. Subtasks will be created after the audit confirms the
full coupling surface.

**Task 33:** Independent. Adds WezTerm Default and Ghostty Default color palettes to the existing
theme registry. Single-file change (`freminal-common/src/themes.rs`): define two new
`const ThemePalette` structs with colors sourced from WezTerm's `term/src/color.rs` and Ghostty's
`src/terminal/color.zig`, add them to `ALL_THEMES`, update the count test. Low scope (1 subtask).

**Task 34:** Independent. Adds a `background_opacity` setting (`0.0`–`1.0`) to make the terminal
background semi-transparent. Extends `UiConfig` with the new field, adds a slider to the Settings
Modal UI tab, and wires opacity into eframe viewport transparency and egui panel fills. The
existing custom renderer already skips `DefaultBackground` cells, so semi-transparent panel fill
achieves the effect without shader changes. Low-medium scope (5 subtasks).

**Task 58:** Depends on Task 36 (Tabs). Built-in terminal multiplexing: horizontal and vertical
split panes within a tab, with a binary pane tree layout, directional navigation, resize, close,
and zoom. Subsumes A.2 (Split Panes) from `FUTURE_PLANS.md`. Local-only — no remote mux, no
detach/reattach, no status bar. Each pane owns a `TerminalEmulator` via the existing `spawn_pty_tab`
function and channel architecture. The pane tree lives on the GUI thread; PTY threads are unaware
of the tree structure. Large scope (14 subtasks).

**Task 59:** Depends on Task 58 (Built-in Muxing). Removes all playback code and the
`playback` feature flag, deletes FREC v1 format, and implements FREC v2 — a rich multi-window,
multi-pane recording format with per-pane PTY stream isolation, bidirectional capture, keyboard
and mouse input event logging, topology/window lifecycle events, and a seek index. Updates
`sequence_decoder.py` to parse v2 format. Recording is always compiled (no feature gate),
activated at runtime via `--recording-path`. Large scope (12 subtasks).

**Task 61:** Depends on Tasks 36 (Tabs) and 58 (Built-in Muxing). Subsumes Task 56 (Session
Restore / Startup Commands). TOML-based layout files defining complete multi-tab, multi-pane
workspace configurations with per-pane working directory, startup command, shell override, and
environment variables. Variable substitution (`$1`, `${name}`, `$ENV{...}`) for cross-project
reusability. Save current layout from running session (CWD via `/proc`), layout library in
`~/.config/freminal/layouts/`, auto-save/restore on exit/launch, and partial application (load
layout into new tab). Large scope (12 subtasks).

### Post-v0.9.0 dependency notes

**Tasks 99–101, 114 (v0.11.0, kitty notifications & graphics finish):** Task 99 (OSC 99) builds
on the OSC 9/777 notification routing from Task 76 and extends it with a stateful identity map
and a reverse-PTY-write activation path (which already exists via `write_to_pty` /
`Pane::pty_write_tx`). Task 100 (graphics completion) extends the Task 13 kitty graphics
handler; the 2026-07-01 100.1 audit found the parser types most keys but **not** the
relative-placement keys `P/Q/H/V` (added in foundation subtask 110.0), and confirmed animation,
`t=s`, `o=z`, delete-target correctness, and z-index ordering as the remaining work. Keyboard
compliance splits on the egui boundary: **Task 101** does the encoding-only wins achievable
without windowing changes (8-bit modifier arithmetic + `super`; F13–F35 and modifier-keys-as-keys
encodings), while **Task 114** does the egui-blocked remainder (keypad operators/directional,
media, ISO-level shifts, print/pause/menu keys) via a raw-winit intercept; the lock-state half
was reverted and is tracked separately. All target stable kitty specs; v0.11.0 keyboard ships
"substantially compliant, remainder tracked (Task 114)".

**Tasks 102–105 and 126–152 (v0.13.x, kitty compliance):** the v0.13.x plans are retired;
`DESIGN_DECISIONS.md` holds the audit's conclusions, the cross-milestone decisions and each
task's decisions, and `FUTURE_PLANS.md` C.4–C.8 hold the stubs of the tasks taken out of
v0.13.4. Tasks
126–132, 138, 139, 140, 147, 148, 149, 150 and 151 are fully decomposed and complete. v0.13.1 was
activated on 2026-11-21: Tasks 134, 135 (part A), 137.1–137.4 and 152 are decomposed; 136,
135 part B and the rest of 137 were decomposed when its Phase 2 started (plan since retired;
see `DESIGN_DECISIONS.md`). Task 126 lands first (safety gate). Then Task 127 (#531) and
Task 128 (CSI dispatch foundation) run in parallel worktrees. The earlier breakdowns of
Tasks 102–104 were superseded by enriched stubs after the audit found factual errors in them.
Tasks 102 and 103 were originally planned for v0.12.0 and moved to v0.13.0 when v0.12.0 was
redefined.

**Task 148 (v0.13.0, security and fuzz findings):** remediation for everything the #553 fuzzing
and trust-boundary audit found: thirteen security advisories, all **published before their
fixes ship** (maintainer decision, 2026-10-18; the public fuzz targets rediscover several
within seconds, so withholding them kept nothing confidential), plus issues #556–#564, #566 and #568. Three advisories are high severity and are triggered by benign command output, so the
task ships in v0.13.0 ahead of the protocol work that adds parser surface. Each fix lands with
its fuzz reproducer in `fuzz/regressions/` and a regression test. #567 and #530 (unmaintained
dependencies) are deliberately out of scope and handled afterwards (#567 is Task 149, the
zbus 6 migration; #530 has since been
resolved on branch `task-530/harfrust-migration`: `rustybuzz` replaced by `harfrust` and
`ttf-parser` removed from the graph). `.github/SECURITY.md`
records the disclosure policy. See `DESIGN_DECISIONS.md`, "Security Defaults and Disclosure
(Task 148)".

**Tasks 118–120 (v0.12.0, scrollback memory):** the whole three-phase scrollback-memory
effort now lands in v0.12.0 (originally 118 here + 119 in a separate v0.13.1, since deleted).
Task 118 (compact representation, **complete** on `task-118/compact-cell-repr`) built the
infrastructure the other two reuse: the flat pointer-free `CompactRow`, the PTY-thread
idle-tick driver, the decompact-on-read accessor seam, and the `malloc_trim` RSS-reclaim
discipline. Task 119 (LZ4 block compression) is the incremental multiplier layered on that
compact form, driven by the same idle tick — LZ4-only, no zstd tier. Task 120 was the
compression-aware windowed reflow stub; on 2026-10-08 measurement showed a full reflow is a
~100–190 ms hitch at the 10k default with compression adding only ~25–50%, and that the real
defect is uncoalesced drag resizes. It was re-scoped to **resize coalescing and reflow
constant-factor work** and decomposed (120.1–120.4); the windowed design was not
built, and was dropped on 2027-01-02 (`DESIGN_DECISIONS.md`, "Resize: coalesce, do not window"). Task 120 merged 2026-10-08 (PR #532). The memory tasks share no seams with Task 121 (they live in `freminal-buffer`;
Task 121 lives in the GUI and windowing frame path) and are fully parallelizable.

**Task 121 (v0.12.0, performance remediation):** the umbrella for all CPU work arising from
issue #459's real-workload profiling. It ran for five merged pull requests
(#458, #460, #461, #464 and #465) under a task number that existed only in branch names;
creating it closes that tracking gap rather than starting new work. Fourteen subtasks are
merged: 121.1–121.11 from that original run, plus the Group B bug fixes 121.12–121.14
(PR #467), and 121.23 (the profiling methodology reference,
`Documents/PROFILING.md`) and 121.26 landed directly.

**Task 121 was CLOSED on 2026-08-20 by maintainer decision**, with its surviving work
migrated to Tasks 123 and 124. It had grown to 36 subtasks across seven groups, executed out
of sequence, with much of Groups F and G predicated on a chrome cache that was later deleted
(Task 124.5) — it had stopped being usable as a
work tracker. Closing it is bookkeeping, **not** a claim that rendering performance is
solved. Its plan document is retired (git history); the surviving lessons are in
`DESIGN_DECISIONS.md`, "Render Performance: the Phase 0 / Task 121 outcome". Its most valuable single fix was 121.8
(`RedrawRequested` had permanently disqualified `ChromeMode::Replay`, leaving the whole #436
chrome-cache subsystem inert since it landed); its most valuable outcome was methodological,
in that four of six issue #459 candidate items were refuted by their own verification step.

**Task 121 is not the egui-decoupling decision** —
`Documents/DECOUPLING_FRAMEWORK.md` is the decision record for whether freminal should stop
using egui for the main window, and its status is reopened and leaning against the rewrite —
but `DECOUPLING_FRAMEWORK.md` §2A is the source of truth for Task 121's own Phase 0
measurements. Task 121 is the performance work, and it stands either way.

**Task 122 (v0.12.0, orchestration extraction):** decompose the GUI binary's god functions
and give orchestration logic (event triage, view window, input encoding, frame decisions) a
home. **Activated 2026-07-30** and complete (PR #472); its durable decisions are in
`DESIGN_DECISIONS.md`, "Orchestration Extraction (Task 122)". It **superseded** `DECOUPLING_FRAMEWORK.md` §8 Phase 1. It is on the roadmap because it
is **required whichever way the egui decision falls** — Phase 0 measurement showed the
rewrite case is a maintainability judgement, not a performance necessity, which makes
Task 122 the deliverable that lets that judgement be made honestly rather than a
prerequisite for a rewrite. Note it retires none of the 13 assumptions in
`EGUI_UPGRADE_ASSUMPTIONS.md` (those need Phase 3). It is **not** a blocker for most of
Task 121 — Groups D and E live in the shaping/renderer/GL/windowing layers Task 122 does
not touch — but subtask 121.17 (cell-granular suppression) does depend on it, so 122
precedes 121.17 within the version.

The activation pass found that §8's decomposition was the **wrong shape**: the drift is
entirely in the frame path, two of its five targets are static, and the growth has a single
nameable cause — render-time state published during a frame purely for out-of-frame
consumers, with no name, type or invariant. The breakdown therefore targets that seam,
demotes the two static targets to cleanup, declines to decompose
`write_input_to_terminal` at all, and adds two gates §8 omitted (a benchmark for a hot path
that has none, and `--features frame-profiling` verification).

**Tasks 123 and 124 (v0.12.0, measure then fix):** the successors to Task 121, and the
division between them is deliberate. **Task 123 builds the instrument and reports numbers; it
changes no rendering behaviour.** Its Phase 1 is a call-recording harness — a 49-method facade
over the concrete `&glow::Context` freminal already uses everywhere, with a recording backend
that fabricates GL handles. It needs no GPU, no display server and no `flake.nix` change, and
runs in the existing `cargo test` matrix on all four CI platforms. (Wrapping `glow::HasContext`
directly is impossible: the trait is sealed. The facade exists because of that, not in spite of
it.) Phase 2 is the pixel/readback harness that issue #440 and 121.28 have wanted since #436 —
Linux-only, requiring `pkgs.mesa`, `pkgs.xvfb` and an explicit llvmpipe env in `flake.nix` plus
a new Nix-based CI job, because the existing test matrix runs on `dtolnay/rust-toolchain` and
inherits nothing from the flake. That env lives in the dedicated `gl-pixel` dev shell **only** —
it was briefly in `default`, where it forced every interactively-run freminal onto the CPU
rasteriser at ~100x idle CPU (see 123.C2). **Task 124 does the fixing.** 123 merged on 2026-08-23 and
its Findings section (123.14) discharged both diagnostic obligations: 124.1's premise was
**CONFIRMED** (a byte-identical re-flatten in a fresh `Arc` does force a full rebuild), and
124.2's was **PARTIALLY REFUTED** — its symptom is real but `pointer_forces_full_present` is
innocent; the cause is the `Unchanged` -> `Full` fallback in `decide_frame_damage`. 123 also
corrected the cost model: the waste is overwhelmingly **bandwidth**, roughly 350x the bytes
for roughly 1.08x the calls, so 124 must be justified and measured on bytes.

**Task 124 was activated on 2026-08-23 and re-scoped in the process**, from "Render
Efficiency Remediation" (nine loosely-related fixes) to **"Damage Model Remediation"**.
Activation recon found that 124.1, 124.2 and 124.3 are three symptoms of one missing type:
freminal cannot express "these specific rows changed" or "nothing changed". The dirty signal
is collapsed to a bool four separate times between `freminal-buffer` and the GPU, and the
emulator's own accurate byte-level diff is discarded by the GUI in favour of a coarser
`Arc::ptr_eq` because a sticky bool cannot survive the many-snapshots-per-frame publish
relationship. 124's spine is therefore a **per-row content epoch** (124.10–124.12) — bumped
when a row's rendered content actually changes, not merely when it is written to — consumed
by two new damage states, `PaneFrameDamage::Region` (124.14) and `FrameDamage::None` (124.2).
The maintainer's governing instruction at activation: do the structural fix, not a band-aid
that improves the number while leaving the shape wrong.

**Task 125 (v0.12.0, complete, merged 2026-10-05 via PR #526):** close or explain Freminal's remaining CPU/GPU
gap against matched WezTerm and Ghostty workloads. The measurement phase (125.1–125.10) built a
matched parity runner, live render-work and upload-byte profiling, and asynchronous GPU timing,
and found one material gap: scrollback eviction under sustained output (429 ms/s against 20 and
37), caused by front-draining the scrollback vectors on every line feed. The fixed-stride
relayout and every other rendering lever were refuted. The remediation (125.11–125.18) replaced
the row storage with a stable-row-number `RowStore` whose eviction is O(evicted); Freminal is now
at or below both peers on every matched workload, and anchors that used to drift on eviction
(selection, search, command blocks, placements) are stable.

**AI assist (Tasks 87a/87b) is deferred, with no version** (maintainer, 2027-01-02). Freminal hosts agents (v0.19.0) and
does not call a model. Their stubs are in `FUTURE_PLANS.md` C.9.

**The control surface (Tasks 302–304) was split out of the event hook API (Task 84).** It supplies what a hook may _do_ (Task 84c),
and not the events or the runtime. Agent requests (Tasks 308 and 309) are built on it too.

**The status bar (Task 85) does not depend on hooks.** It ships with its own segments and one that runs a command. Segments driven
by hooks are Task 84d.

---

## Dropped Tasks

**Task 91b — Crash Log Upload (dropped, 2027-01-02).** Crash reporting is a log on the user's own machine (Task 91a). The reason is
not the cost of writing an upload. Receiving one is a service that somebody has to run, and `freminal.com` is a static site. It also
needs a position on holding other people's terminal state.

**Task 83a — Expanded Auto-Detection (dropped, 2026-12-31).** Detecting absolute file paths,
schemeless URLs behind a TLD allow-list, and explicit `./` and `../` paths was declined by the
maintainer after a read-only audit measured all three against 33 named corpora of real terminal
output. None of them earned the always-on detection path: 53% of absolute-path matches named
nothing on disk, 103 of 115 schemeless matches were not hosts, and only 3 of 26 relative-path
matches resolved. The things users would actually want to click — compiler error locations,
`git log --stat`, `rg` and `grep -rn` output — print _bare_ relative paths, which the task
excluded by design. It is dropped rather than deferred: the measurements are in
`DESIGN_DECISIONS.md`, "Expanded Auto-Detection Declined (Task 83a)", so the question does not
need asking again. Task 82's hints mode covers the use case for the patterns worth labelling, and
`R82.2` keeps paths out of it.

**Task 90 — Windows Platform Quality Pass (dropped).** Windows quality is handled ad hoc as
issues surface (as Task 68 already did for the split-pane resize bug) rather than as a single
gated version. There is no dedicated Windows-quality version; regressions are fixed inline.

**Task 92 — Terminfo Self-Install (dropped).** The `+install-terminfo` subcommand presupposed a
`TERM=freminal` entry that does not exist — freminal deliberately advertises
`TERM=xterm-256color` and uses XTGETTCAP for extras (Task 12). Local terminfo distribution
belongs to OS packaging (deb/rpm/Nix/Homebrew drop the entry into the system database); remote
terminfo propagation, if a real `freminal` TERM is ever introduced, belongs to SSH integration
(Task 86), mirroring kitty's `kitten ssh`. A standalone self-install subcommand solves neither
case well and is dropped.

**Task 151 (2026-11-19) revisits the TERM half of that reasoning.** The maintainer decided that
freminal defaults to its own `TERM=xterm-freminal` and ships the terminfo entry for hosts
that do not install freminal (a flake `terminfo` package and a NixOS module option). It is
still not a self-install subcommand; remote copying stays with Task 86. See
`DESIGN_DECISIONS.md`, "TERM Strategy (Task 151)".

---

## Recommended Execution Order

The following reflects the actual execution state: Tasks 1-17, 20-35, and 53-58 are complete.
The remaining tasks are ordered as follows.

### v0.6.0 — Foundation (eframe Replacement) — Complete

Replaced eframe with direct winit + glutin + egui integration in the new
`freminal-windowing` crate. Tasks 62–67. See `DESIGN_DECISIONS.md`
("`freminal-windowing` Crate") for the durable crate charter and design
decisions.

### v0.7.0 — Recording & Layouts — Complete

FREC v2 recording format (removing v1 and playback), saved layouts
(TOML-based session templates), platform performance triage, and UI polish.
Tasks 59, 61, 68, 69. See `FREC_FORMAT.md`, `LAYOUT_FORMAT.md`, and
`DESIGN_DECISIONS.md` for durable format specs and rationale.

```text
Complete:     Tasks 1-17, 20-35, 53-55, 57-58, 62-66
              │
Phase 7:      ├── Task 18 (Update Client) ──┤
              ├── Task 19 (Website)          ┤ (parallel, separate repo)
              │
v0.7.0:       ├── Task 59 (FREC v2 Recording)
              ├── Task 61 (Saved Layouts)      [parallel with 59]
              ├── Task 68 (Platform Perf)      [parallel with 59 and 61]
              └── Task 69 (UI Polish)          [parallel with all]
```

---

## Agent Assignment Guidelines

### Model Selection

- **Claude Sonnet** (`claude-agent/sonnet`): Use for well-scoped subtasks with clear
  instructions. Appropriate for most implementation work within individual tasks.
- **Claude Opus** (`claude-agent/opus`): Use for orchestration, architectural decisions, complex
  cross-cutting work, and plan document creation/updates.

Both are alias tags that follow the latest model of each family; the `.opencode/agents/` pins use
the same tags, so a new model needs no edit here.

The division of labour and the just-in-time planning policy are codified in the
`freminal-version-activation` skill (planning time) and `agent-orchestration-protocol`
(execution time): Opus decomposes a version into Sonnet-sized subtasks at activation, Sonnet
implements one tightly-scoped subtask per pass, Opus code-reviews. Far-future versions stay
enriched stubs — durable decisions captured, subtasks deferred until activation.

### Parallelism Strategy

Within each task, subtasks may be parallelizable. Refer to individual plan documents for
intra-task parallelism guidance. Cross-task parallelism follows the dependency graph above.

---

## Cross-Cutting Concerns

### Config Schema Evolution

Tasks 2, 3, 4, 11, and 18 all interact with the config schema:

- Task 2 defines the schema (Rust structs + TOML format)
- Task 3 reads and writes the schema (settings UI + persistence)
- Task 4 mirrors the schema (Nix attrs → TOML generation)
- Task 11 extends the schema (theme name in `[theme]` section, persisted on Apply)
- Task 18 extends the schema (`[update]` section with `check_enabled` and `check_interval_hours`)

Any config schema changes after Task 2 is complete must be propagated to Tasks 3, 4, 11, and 18.

### Rendering Pipeline

Tasks 1 and 5 both modify the rendering pipeline:

- Task 1 replaces the entire rendering approach with a custom OpenGL renderer: glow shaders via
  egui `PaintCallback`, rustybuzz text shaping, swash glyph rasterisation (including color emoji),
  a glyph atlas texture, and integer-pixel cell grid with no egui layout involvement. egui
  continues to handle chrome (menu bar, settings modal) only.
- Task 5 adds ligature support to the rustybuzz shaping layer introduced by Task 1

After Task 1, the rendering pipeline will be fundamentally different — egui is not involved in
terminal text rendering at all. Any rendering-related work in other tasks (e.g., font size changes
from the Settings Modal) must account for the new architecture: font metrics come from swash (not
egui's `fonts_mut`), cell size is integer pixels, and the terminal area is drawn by custom shaders.

### Benchmark Baselines

- Task 1 will dramatically change render performance characteristics. New baselines must be
  established after Task 1 completes.
- Task 6 may add new benchmarks as part of test gap coverage. These become part of the
  permanent benchmark suite.

---

## Completion Tracking

Update this section as tasks complete:

| Task | Started    | Completed  | Notes                                                                                                     |
| ---- | ---------- | ---------- | --------------------------------------------------------------------------------------------------------- |
| 1    | 2026-03-10 | 2026-03-10 | 5 commits on task-01/glyph-atlas                                                                          |
| 2    | 2026-03-09 | 2026-03-09 | 8 commits on task-02/cli-config                                                                           |
| 3    | 2026-03-10 | 2026-03-10 | Menu bar + tabbed settings modal                                                                          |
| 4    | 2026-03-15 | 2026-03-15 | All 8 subtasks on tasks/5-11-12-13-4                                                                      |
| 5    | 2026-03-12 | 2026-03-12 | All 8 subtasks complete on tasks/5-11-12-13-4                                                             |
| 6    | 2026-03-16 | 2026-03-16 | All 13 subtasks complete; 71.6%→75.8% (+4.2pp)                                                            |
| 7    | 2026-03-09 | 2026-03-09 | All 30 subtasks complete                                                                                  |
| 8    | 2026-03-09 | 2026-03-09 | All 7 subtasks complete                                                                                   |
| 9    | 2026-03-11 | 2026-03-11 | 12 subtasks on task-09/tmux-compat-logging                                                                |
| 10   | 2026-03-11 | 2026-03-11 | All subtasks complete                                                                                     |
| 11   | 2026-03-12 | 2026-03-12 | All 9 subtasks complete on tasks/5-11-12-13-4                                                             |
| 12   | 2026-03-12 | 2026-03-12 | All 4 subtasks complete on tasks/5-11-12-13-4                                                             |
| 13   | 2026-03-14 | 2026-03-14 | All 9 subtasks complete on tasks/5-11-12-13-4                                                             |
| 14   | 2026-03-15 | 2026-03-15 | Mode noise, URL hover, scrollback selection                                                               |
| 15   | 2026-03-16 | 2026-03-16 | All 6 subtasks complete on tasks/15-16-17                                                                 |
| 16   | 2026-03-16 | 2026-03-16 | All 4 subtasks complete on tasks/15-16-17                                                                 |
| 17   | 2026-03-16 | 2026-03-16 | All 3 subtasks complete on tasks/15-16-17                                                                 |
| 18   |            |            |                                                                                                           |
| 19   | 2026-12-14 | 2026-12-17 | Phases A, C (freminal), D–F (website repo), G (maintainer), 19.22 README; freminal.com live               |
| 20   | 2026-03-17 | 2026-03-17 | All 12 subtasks on task-20/dec-mode-coverage                                                              |
| 21   | 2026-03-31 | 2026-03-31 | All 6 subtasks on task-21/tab-stops                                                                       |
| 22   | 2026-04-04 | 2026-04-04 | Phase B complete — 248 tests, 7 bugs fixed, compliance report written                                     |
| 23   | 2026-04-01 | 2026-04-01 | All 7 subtasks complete on task-23/blinking-text                                                          |
| 24   | 2026-04-05 | 2026-04-05 | All 7 subtasks complete on task-24/benchmark-improvements                                                 |
| 25   | 2026-04-01 | 2026-04-01 | All 10 subtasks complete on task-25/code-quality                                                          |
| 26   | 2026-04-01 | 2026-04-01 | All 6 subtasks on task-26/bool-to-enum                                                                    |
| 27   | 2026-04-02 | 2026-04-02 | All 9 subtasks complete on task-27/fixme-audit                                                            |
| 28   | 2026-04-03 | 2026-04-03 | All 10 subtasks complete on task-28/comment-audit                                                         |
| 29   | 2026-04-06 | 2026-04-06 | All 12 subtasks complete on task-29/god-file-refactor                                                     |
| 30   | 2026-04-03 | 2026-04-03 | All 8 subtasks complete on task-30/clippy-allow-audit                                                     |
| 31   | 2026-04-02 | 2026-04-02 | 13 dead items deleted, 15 demoted to pub(crate)                                                           |
| 32   | 2026-04-06 | 2026-04-06 | All 9 subtasks complete on task-32/playback-feature-flag                                                  |
| 33   | 2026-04-01 | 2026-04-01 | All subtasks completed.                                                                                   |
| 34   | 2026-04-02 | 2026-04-02 | All 12 subtasks complete on task-34/background-opacity                                                    |
| 35   | 2026-04-05 | 2026-04-05 | All 10 subtasks on task-35/kitty-keyboard-protocol                                                        |
| 53   | 2026-04-15 | 2026-04-15 | All 7 subtasks complete on task-53/multiple-windows                                                       |
| 54   | 2026-04-11 | 2026-04-11 | All 6 subtasks complete on task-54-55/background-images-and-shaders                                       |
| 55   | 2026-04-11 | 2026-04-11 | All 8 subtasks complete on task-54-55/background-images-and-shaders                                       |
| 58   | 2026-04-09 | 2026-04-10 | All 14 subtasks complete on task-58/built-in-muxing                                                       |
| 62   | 2026-04-16 | 2026-04-16 | All subtasks complete on task-62/freminal-windowing                                                       |
| 63   | 2026-04-16 | 2026-04-16 | All subtasks complete on task-63/single-window-migration                                                  |
| 64   | 2026-04-16 | 2026-04-16 | All subtasks complete on task-64/multi-window-parity                                                      |
| 65   | 2026-04-16 | 2026-04-16 | Already implemented during Tasks 62-63; verified complete                                                 |
| 66   | 2026-04-16 | 2026-04-16 | Removed eframe workspace dep, cleaned stale references                                                    |
| 68   | 2026-04-19 | 2026-04-19 | macOS idle CPU fix + Windows split-pane resize fix                                                        |
| 69   | 2026-04-17 | 2026-04-17 | Glyphs, settings gaps, search positioning, settings window                                                |
| 59   | 2026-04-19 | 2026-04-20 | All 12 subtasks complete on task-59/frec-v2-recording                                                     |
| 61   | 2026-04-20 | 2026-04-20 | All 12 subtasks complete on task-61/saved-layouts                                                         |
| 70   | 2026-04-21 | 2026-04-22 | All subtasks A–O complete; merged to main via PR #324 (`c537ae1`)                                         |
| 71   | 2026-04-22 | 2026-05-17 | 21 subtasks + 6 post-MT bug fixes; merged via PR #325 (`2947ba1c`)                                        |
| 72   | 2026-05-17 | 2026-06-04 | 16 subtasks (72.1-72.16); merged via PR #333 (`cd6c72b7`)                                                 |
| 73   | 2026-06-08 | 2026-06-08 | 73.1-73.7 gutters, fold, duration; merged via PR #334 (`21259ced`)                                        |
| 94   | 2026-06-04 | 2026-06-04 | All 7 subtasks complete; merged via PR #343                                                               |
| 95   | 2026-06-04 | 2026-06-04 | All 5 subtasks complete; merged via PR #343                                                               |
| 76   | 2026-06-09 | 2026-06-09 | All subtasks (76.1-76.8); merged via PR #346 (`56b1dd09`)                                                 |
| 77   | 2026-06-09 | 2026-06-10 | All subtasks (77.1-77.6) + benchmark; merged via PR #347 (`8502575a`)                                     |
| 74   | 2026-06-11 | 2026-06-11 | All subtasks (74.1-74.5); merged via PR #349 (`2820db37`, with 75 and 98)                                 |
| 75   | 2026-06-11 | 2026-06-11 | env round-trip tests + docs on task-74-75-98/v090-finish (combined PR)                                    |
| 98   | 2026-06-11 | 2026-06-11 | All subtasks (98.1-98.9) on task-74-75-98/v090-finish (combined PR); PR pending                           |
| 107  | 2026-06-11 | 2026-06-11 | 107.1-107.3 (cargo/CI/Nix version embed) on task-107/build-version-embedding                              |
| 108  | 2026-06-11 | 2026-06-11 | 108.1-108.3 (audit, ATTRIBUTIONS.md, About link) on task-108/about-modal-at                               |
| 110  | 2026-06-14 | 2026-06-14 | 110.1-110.2 on task-110/focus-follows-mouse; PR pending                                                   |
| 106  | 2026-06-15 | 2026-06-15 | 106.1-106.7 release-gate bugs; merged via PRs #356, #359                                                  |
| 109  | 2026-06-14 | 2026-06-14 | 109.1 audit + 109.2 surround highlight (two-pane half-fill fallback); PR pending                          |
| 111  | 2026-06-17 | 2026-06-17 | All 7 subtasks (111.1-111.7); merged via PR #361 (`d3ee8a05`)                                             |
| 112  | 2026-06-17 | 2026-06-19 | 112.1-112.13 except 112.3b, 112.15 (FUTURE_PLANS B.13); PR #363 (`76877a5d`)                              |
| 113  | 2026-06-17 | 2026-06-18 | 113.1-113.3 grow reclaim, reflow remap; merged via PR #362 (`d16aed42`)                                   |
| 101  | 2026-07-05 | 2026-07-05 | 101.1 audit + 101.2-101.4 on task-101/keyboard-compliance; egui-blocked -> 114                            |
| 114  | 2026-07-05 | 2026-07-06 | keypad/media/print/pause/menu via raw-winit; lock-state reverted (see KITTY ref)                          |
| 117  | 2026-07-08 | 2026-07-08 | 117.1-117.5 (half-wrap + SU/SD/IND/RI DECSLRM confine, primary+alt) on v0.11.1                            |
| 116  | 2026-07-08 | 2026-07-08 | 116.1-116.4 selection release/stuck (tracked-end, commit-flag, interrupted drag)                          |
| 115  | 2026-07-08 | 2026-07-08 | 115.1-115.4 DECSCNM per-pane per-cell XOR swap; chrome decoupled; on v0.11.1                              |
| 118  | 2026-07-14 | 2026-07-14 | 118.1-118.9 compact repr + idle compaction; default 4k->10k; 118.10 -> Task 120                           |
| 119  | 2026-07-20 | 2026-07-20 | 119.1-119.6 LZ4 block compression + idle-driven; ~13-22x vs cell; merged PR #419                          |
| 121  | 2026-07-27 | 2026-08-20 | Closed as umbrella; survivors migrated to Tasks 123/124 (see DESIGN_DECISIONS)                            |
| 122  | 2026-07-30 | 2026-08-03 | All subtasks done (19, incl. 3 added); merged via PR #472; 121.17 seam (122.15)                           |
| 123  | 2026-08-21 | 2026-08-23 | All subtasks incl. 123.6b; both phases built; merged via PR #497 (`5522b95c`)                             |
| 124  | 2026-08-23 | 2026-08-26 | All subtasks complete; merged to main via PR #503 (`5ec7e42d`)                                            |
| 125  | 2026-08-26 | 2026-10-05 | All subtasks + C1-C16; eviction remediated; merged via PR #526 (`5a3e1a48`)                               |
| 120  | 2026-10-08 | 2026-10-08 | 120.1-120.4 complete; merged via PR #532 (`a17d8df0`)                                                     |
| 126  | 2026-10-08 | 2026-10-09 | 126.1-126.4 complete; merged via PR #534 (`c424d59e`); 126.C1 fixed in 147.16                             |
| 127  | 2026-10-09 | 2026-10-09 | 127.1-127.8, review fixes, 127.C1-C3; merged via PR #535 (`72a5f7e1`)                                     |
| 128  | 2026-10-09 | 2026-10-09 | 128.1-128.6, review fixes, 128.C1-C4, parser perf; merged via PR #535 (`72a5f7e1`)                        |
| 129  | 2026-10-09 | 2026-10-10 | 129.1-129.15, two review passes, 129.C1-C6; merged via PR #536 (`2862acb9`)                               |
| 130  | 2026-10-10 | 2026-10-11 | 130.1-130.9, C1-C3, C5-C6, two review passes; merged via PR #537 (`61b86bf5`)                             |
| 131  | 2026-10-10 | 2026-10-11 | 131.1-131.10, C1-C5, two review passes; merged via PR #537 (`61b86bf5`)                                   |
| 132  | 2026-10-11 | 2026-10-11 | 132.1-132.14, C1-C8, adversarial review; merged via PR #539 (`9a04f73e`)                                  |
| 138  | 2026-10-12 | 2026-10-13 | 138.1-138.18, C1-C27, reviews, manual test; merged via PR #555 (`dd82b54b`)                               |
| 148  | 2026-10-19 | 2026-10-19 | 148.1-148.27, C1-C12 except C6; merged via PR #572 (`1d9b7166`)                                           |
| 149  | 2026-10-22 | 2026-10-22 | 149.1-149.4, C1-C17, two review passes; merged via PR #575 (`fd3c7ede`)                                   |
| 150  | 2026-10-22 | 2026-10-22 | 150.1-150.10, C1-C26, two review passes; merged via PR #576 (`c359cf3d`)                                  |
| 139  | 2026-11-19 | 2026-11-19 | 139.1-139.5, C1-C3, two review passes; merged via PR #586 (`9fb9d63a`)                                    |
| 140  | 2026-11-19 | 2026-11-19 | 140.1-140.5, C1-C6, two review passes; merged via PR #587 (`13f73832`)                                    |
| 151  | 2026-11-19 | 2026-11-20 | 151.1-151.12, C1-C8, two review passes; merged via PR #588 (`2ee931b8`)                                   |
| 147  | 2026-11-19 | 2026-11-20 | All subtasks + C1-C5, three review rounds; merged via PR #589 (`7cbaa865`)                                |
| 134  | 2026-11-21 | 2026-12-06 | All subtasks + C1-C37; merged into v0.13.1-conformance; on main in v0.13.1                                |
| 135  | 2026-11-21 | 2026-12-08 | Part A 2026-11-23; part B (deletes) in Task 136; merged into v0.13.1                                      |
| 137  | 2026-11-23 | 2026-12-07 | 137.1-137.26, C1-C18 (C7/C16 to 88, C17 152.C2, C18 159); merged to v0.13.1                               |
| 155  | 2026-12-06 | 2026-12-06 | 155.1-155.2m, C1-C15, 16 review findings; merged into v0.13.1-conformance                                 |
| 153  | 2026-12-06 | 2026-12-06 | 153.1-153.5, C1; merged into v0.13.1-conformance (C2 to Task 137 Phase 2)                                 |
| 152  | 2026-12-06 | 2026-12-06 | 152.1-152.4, C1-C2; merged into v0.13.1-conformance; macOS run deferred (152.C2)                          |
| 136  | 2026-12-06 | 2026-12-08 | 136.1-136.21, C1-C42 (C16 to 159, C37 to 156); C27 run passed; in v0.13.1                                 |
| 154  | 2026-12-06 | 2026-12-06 | 154.1-154.3 (+1b), C1; merged into v0.13.1-conformance (C2 to Task 158)                                   |
| 158  | 2026-12-06 | 2026-12-07 | 158.1-158.9b, C1-C9 (C3/C8 to 156, C7/C9 to 159); merged into v0.13.1-conformance                         |
| 157  | 2026-12-07 | 2026-12-07 | 157.1-157.5, C1-C3, review R1-R15; Hyprland check passed; merged to v0.13.1                               |
| 159  | 2026-12-08 | 2026-12-08 | 159.1-159.8, C1-C5 (C5 to B.31); 136.C16, 158.C7/C9, 137.C18; in v0.13.1                                  |
| 156  | 2026-12-07 | 2026-12-10 | 156.1-156.20, C1-C22 (C8 to 161, C11/C17 to 162, C16 to 163); in v0.13.1                                  |
| 164  | 2026-12-10 | 2026-12-11 | 164.1-164.6, C1-C5 (C4 to 166, C5 to 167); merged via PR #622 (`49698003`)                                |
| 160  | 2026-12-10 | 2026-12-12 | 160.1-160.14, C1-C13; freminal-owned clipboard; PR #622 (`49698003`)                                      |
| 161  | 2026-12-12 | 2026-12-12 | 161.1-161.7, C1; PRIMARY selection, Shift override; PR #622 (`49698003`)                                  |
| 162  | 2026-12-10 | 2026-12-11 | 162.1-162.5, C1, 162.9 (162.6/162.7 not needed); full redraw 2.28 -> 0.97 ms; PR #622 (`49698003`)        |
| 163  | 2026-12-10 | 2026-12-12 | 163.1-163.6b, 6d-1; 6c, 6d-2, C5 dropped (R8); 163.7 deferred to Task 174; PR #622 (`49698003`)           |
| 165  | 2026-12-10 | 2026-12-13 | 165.1-165.5p, C1-C8 (C3 -> 168, C6 -> 173, C7 -> 168.8); 165.6 done; PR #622 (`49698003`)                 |
| 166  | 2026-12-11 | 2026-12-11 | 166.1-166.4, C1-C2; blank grid after Settings Apply; PR #622 (`49698003`)                                 |
| 167  | 2026-12-11 | 2026-12-12 | 167.1-167.4, C1-C8; chrome-font reuse, hermetic font tests; PR #622 (`49698003`)                          |
| 168  | 2026-12-11 | 2026-12-12 | 168.1-168.9, C1-C13 (C14/C15 -> Task 175); cursor kept on screen; PR #622 (`49698003`)                    |
| 169  | 2026-12-12 | 2026-12-12 | 169.1-169.3, C1; exact-tag pins, merge-queue badge; PR #622 (`49698003`)                                  |
| 171  | 2026-12-12 | 2026-12-12 | Refuted: ESC-dense parsing is linear (165.C5); PR #622 (`49698003`)                                       |
| 172  | 2026-12-12 | 2026-12-12 | 172.1-172.2; Nix fileset + version-only describe; PR #622 (`49698003`)                                    |
| 173  | 2026-12-12 | 2026-12-12 | 173.1-173.2, C1; O(1) debug consistency check; PR #622 (`49698003`)                                       |
| 97   | 2026-12-13 | 2026-12-13 | 97.1-97.8, C1-C8; browser-style drag; PR #625 (`7b512164`)                                                |
| 170  | 2026-12-13 | 2026-12-13 | 170.1-170.6, C2; reset on OSC 133 D, Reset Terminal; PR #625 (`7b512164`)                                 |
| 174  | 2026-12-13 | 2026-12-13 | 174.1-174.5; CPU per line, paced rates; PR #625 (`7b512164`)                                              |
| 175  | 2026-12-13 | 2026-12-13 | 175.1-175.4, C2-C9 (C1 to 177); xterm CursorBack; PR #625 (`7b512164`)                                    |
| 176  | 2026-12-13 | 2026-12-13 | 176.1-176.4; per-seat copies, bound pastes; PR #625 (`7b512164`)                                          |
| 178  | 2026-12-13 | 2026-12-13 | 178.1-178.3, C1 (C2 to B.25); uniform-ASCII picker; PR #625 (`7b512164`)                                  |
| 179  | 2026-12-13 | 2026-12-13 | 179.1-179.3; test-wayland --coverage, wayland flag; PR #625 (`7b512164`)                                  |
| 177  | 2026-12-13 | 2026-12-14 | 177.1-177.4, 177.3 fixes (C1 to 213, C3 to 215); PR #627 (`a5373afd`)                                     |
| 182  | 2026-12-14 | 2026-12-14 | 182.1-182.13, C1-C2 (C2 via PR #630); merged via PR #629 (`030542da`)                                     |
| 183  | 2026-12-14 | 2026-12-14 | 183.1-183.11; 284 entries, 37 sources; C1-C10 in follow-up PRs; merged via PR #632 (`463ecdd0`)           |
| 184  | 2026-12-14 | 2026-12-15 | 184.1–184.3, 184.5–184.9, C1 fixed by 185; 184.4 → Task 185; merged via PR #644 (`189e3ddc`)              |
| 141  | 2026-12-17 | 2026-12-19 | Activated 2026-12-17; merged via PR #656 (`bdfff3a7`)                                                     |
| 103  | 2026-12-17 | 2026-12-19 | Activated 2026-12-17; merged via PR #658 (`7291fab8`)                                                     |
| 133  | 2026-12-17 | 2026-12-19 | Activated 2026-12-17; merged via PR #654 (`5fc3e9d1`)                                                     |
| 185  | 2026-12-17 | 2026-12-19 | Activated 2026-12-17; merged via PR #653 (`7c7fdfab`)                                                     |
| 186  | 2026-12-18 | 2026-12-19 | Activated 2026-12-18; merged via PR #655 (`c48f6180`)                                                     |
| 187  | 2026-12-18 | 2026-12-19 | Activated 2026-12-18; merged via PR #651 (`539ab419`)                                                     |
| 188  | 2026-12-18 | 2026-12-19 | Activated 2026-12-18; merged via PR #652 (`ed19eb19`)                                                     |
| 104  | 2026-12-19 | 2026-12-20 | 104.1-104.19, C1-C36 (C26 to 194, C33 to 203); merged via PR #670 (`61648282`)                            |
| 102  | 2026-12-19 | 2026-12-20 | 102.1-102.22, C1-C68 (C35 to 196, C42 to 199, C65 declined); merged via PR #673 (`8c39d9de`)              |
| 146  | 2026-12-19 | 2026-12-20 | 146.1-146.21, C1-C13; merged via PR #667 (`c4a1a6e3`)                                                     |
| 197  | 2026-12-20 | 2026-12-20 | 197.1-197.8, C1-C5; merged via PR #672 (`aefa0094`)                                                       |
| 195  | 2026-12-20 | 2026-12-21 | 195.1-195.17, C1-C12 (C6 to 207, C9 to 194); merged via PR #675 (`1dc3d719`)                              |
| 198  | 2026-12-20 | 2026-12-21 | 198.1-198.18, C1-C11 (C3 to 206); merged via PR #676 (`29711d78`)                                         |
| 204  | 2026-12-20 | 2026-12-21 | 204.1-204.10, C1-C4 (R204.2: C4 ruled no change); merged via PR #679 (`6bc87058`)                         |
| 205  | 2026-12-20 | 2026-12-21 | 205.1-205.9, C1-C2 (C2 ruled: --workspace coverage in the dependency PR); merged via PR #680 (`75a8f9a8`) |
| 206  | 2026-12-20 | 2026-12-21 | 206.1-206.4, from 198.C3; merged via PR #681 (`da2bfb8f`)                                                 |
| 145  | 2026-12-21 | 2026-12-22 | 145.1-145.10, C1-C14 (C2 next minor, C4 B.39, C8 R145.12, C13 to 181); PR #692 (`a7fccad7`)               |
| 207  | 2026-12-21 | 2026-12-22 | 207.1-207.11, C2 (C1 to 194, C3 to 213); merged via PR #691 (`a7f8e091`)                                  |
| 199  | 2026-12-21 | 2026-12-22 | 199.1-199.8, C1-C11 (C1 closes 102.C42; 197.C3 done in 199.6); merged via PR #693 (`28ced2c2`)            |
| 216  | 2026-12-22 | 2026-12-22 | website PR #10 (`a824a598`)                                                                               |
| 218  | 2026-12-22 | 2026-12-22 | 218.1-218.4, C1 to 219; R218.1 ruled (b), Task 219; merged via PR #694 (`04ab3c47`)                       |
| 213  | 2026-12-22 | 2026-12-22 | 207.C3, 213.1-213.8, C1-C10 (C3 to B.40, C4 to 142, C6/C7 to 194, C10 to 193); PR #695 (`e9b13402`)       |
| 194  | 2026-12-22 | 2026-12-22 | 194.1-194.13, C1-C7 (C5 to 220); 213 merged in; merged via PR #696 (`682b6996`)                           |
| 203  | 2026-12-22 | 2026-12-22 | 203.2-203.9, C1-C4; R203.1-R203.4 ruled (Task 221 stubbed); merged via PR #697 (`42a40761`)               |
| 181  | 2026-12-22 | 2026-12-23 | R181.1-R181.9; 181.1-181.3, 181.5-181.6, C1-C3 (181.4 withdrawn, R181.8); merged via PR #698 (`ee713f8f`) |
| 196  | 2026-12-22 | 2026-12-23 | 196.1-196.8, R196.1-R196.6, C1-C3 (C1 to B.41, C2 in 217, C3 to B.42); merged via PR #699 (`1b878f00`)    |
| 217  | 2026-12-22 | 2026-12-23 | 217.1-217.6, R217.1-R217.2, C1-C7 (C1 fixed as C7); 196.C2 fixed in 217.6; merged via PR #700 (`9ba5dec9`)|
| 209  | 2026-12-22 | 2026-12-23 | 209.1-209.9, C1-C6 (website PR #11 `f7642f3f`); merged via PR #701 (`bfacc286`)                           |
| 142  | 2026-12-22 | 2026-12-23 | R142.1-6, R193.5; 142.0-142.12, C1-C8 (C1 to 215, C3/C6 fixed, C7 B.65, C8 B.66); PR #702 (`ccf71849`)    |
| 242  | 2026-12-22 | 2026-12-23 | 242.1, 242.2, C1 (C2 declined); typos clean, narrow allowances, typos in CI; PR #703 (`d6c5d095`)         |
| 210  | 2026-12-22 | 2026-12-23 | 210.1-210.9, R210.1-6, C1-C16 (C2 maintainer, C3 to 234, C4/C6 declined); PR #704 (`35b87a92`)            |
| 143  | 2026-12-22 | 2026-12-23 | R143.1-12; 143.0-143.7, C1-C9 (C1 B.54, C2 B.55, C6 declined, C9 B.68); PR #705 (`c85681b7`)              |
| 144  | 2026-12-22 | 2026-12-23 | 144.1-144.11, C1-C15 (C10/C11 declined); merged via PR #706 (`b2aa86c8`)                                  |
| 241  | 2026-12-22 | 2026-12-23 | 241.1-241.5, C1-C13 (C3 to B.59, C8 to B.69); merged via PR #707 (`8f321e2f`)                             |
| 202  | 2026-12-22 | 2026-12-23 | R202.1-R202.9; 202.1-202.7, C1-C44 (C29 maintainer skills); PR #708 (`846b31a1`)                          |
| 221  | 2026-12-22 | 2026-12-23 | R221.1-7; 221.1-221.9, C1-C8 (C1 B.56, C2 accepted); merged via PR #709 (`3f5b89ee`)                      |
| 201  | 2026-12-22 | 2026-12-23 | R201.1-11; 201.1-201.5, C1-C26 (C25/C26 to 228); merged via PR #710 (`e99302cf`)                          |
| 214  | 2026-12-22 | 2026-12-23 | R214.1 ruled (`ColorScheme`); os_dark_mode bool replaced; merged via PR #711 (`fe5b377c`)                 |
| 215  | 2026-12-22 | 2026-12-23 | R215.1-10; 215.1-215.6, C1-C15 (C1 B.61, C10 B.62); merged via PR #712 (`f9357e1d`)                       |
| 219  | 2026-12-22 | 2026-12-23 | 219.1-219.11, C1-C22 (C11 maintainer, C12 to 237, C21 R219.5, B.70); PR #713 (`5395acb2`)                 |
| 225  | 2026-12-22 | 2026-12-23 | 225.1-225.9, C1-C4 (C4 declined, docs); Q225.3, R225.10; PR #714 (`aac3ad97`)                             |
| 193  | 2026-12-22 | 2026-12-23 | 193.0-193.10, C1-C9 (C4 fixed in 142); R193.3 (b), R193.7; PR #715 (`190e1193`)                           |
| 248  | 2026-12-23 | 2026-12-23 | 248.1-248.2, C1 (config duration panic); PR #716 (`1a5959d2`)                                             |
| 220  | 2026-12-22 | 2026-12-23 | R220.1-R220.10; 220.1-220.6, C1-C10 (C4 B.67, C9 declined); PR #717 (`41c7f321`)                          |
| 200  | 2026-12-22 | 2026-12-24 | R200.1-R200.14; 200.0-200.10, C1-C12 (C4 B.46, C12 B.73); PR #718 (`0a2edba3`)                            |
| 245  | 2026-12-23 | 2026-12-24 | R245.1-R245.5; 245.1-245.2, C1-C10 (C9 closed, B.72 retired); PR #719 (`078bdf0b`)                        |
| 252  | 2026-12-24 | 2026-12-24 | 252.1, C1-C2; counter-proof Debug assertion (nixos#3469 build); PR #720                                   |
| 247  | 2026-12-23 | 2026-12-24 | R247.1; 247.1-247.3, C1-C6 (from B.69); PR #721 (`1431a7db`)                                              |
| 244  | 2026-12-23 | 2026-12-24 | R244.1-R244.5; 244.1-244.5, C1-C4 (C1 Rust 1.101 lints); PR #722 (`dd62db30`)                             |
| 211  | 2026-12-23 | 2026-12-24 | 211.1-211.12, C1-C11 (C1 B.71, C3 to 237); PR #723 (`1fd15d4b`)                                           |
| 246  | 2026-12-23 | 2026-12-24 | R246.1-R246.5; 246.1-246.5, C1-C5 (C1 Task 249, C2 Task 250, C4 Task 251); PR #724 (`7f8e9432`)           |
| 180  | 2026-12-22 | 2026-12-24 | 180.0-180.16, 180.13b-e, C1-C11 (C3 B.75); R180.1-R180.20; PR #725 (`b356bec9`)                           |
| 250  | 2026-12-24 | 2026-12-24 | fixed by Task 253 (same root cause); PR #727 (`80574fb0`)                                                 |
| 253  | 2026-12-24 | 2026-12-24 | 253.1-253.4, R253.1 (B.76); fixes Task 250 (same root cause); PR #727 (`80574fb0`)                        |
| 254  | 2026-12-24 | 2026-12-24 | R254.1-R254.10; 254.0-254.14, C1-C20 (C4/C5 in Task 255, C7 Task 256); PR #728 (`96fca8c0`)               |
| 255  | 2026-12-24 | 2026-12-24 | 255.1-255.7, C1-C4 (C3 ruled); 254.C4/C5 done here; PR #729                                               |
| 243  | 2026-12-24 | 2026-12-25 | R243.1-R243.3; 243.1-243.7, C1-C20 (C2 skills, C7 B.77); PR #730 (`76df2eb7`)                             |
| 237  | 2026-12-24 | 2026-12-25 | Q237.1-Q237.2, R237.1-R237.7; 237.1-237.7, C1-C19 (C13 B.78); PR #731 (`ff8216ef`)                        |
| 234  | 2026-12-24 | 2026-12-25 | R234.1-R234.4; 234.1-234.6, C1-C17 (from 210.C3, 210.C15); manual run on checklist; PR #732               |
| 228  | 2026-12-24 | 2026-12-25 | R228.1-R228.5; 228.1-228.3, C1-C2 (C2 checked on CI legs), review R2-R11; PR #733                         |
| 256  | 2026-12-24 | 2026-12-26 | R254.10, R256.1-R256.4; 256.1-256.7, C1-C20; PR #734 (`eb9b0eec`)                                         |
| 249  | 2026-12-24 | 2026-12-26 | R249.1-R249.2; 249.1-249.5, C1; fixes Task 251 (same root cause); PR #735                                 |
| 251  | 2026-12-24 | 2026-12-26 | fixed by Task 249 (EL erases the whole block); PR #735                                                    |
| 257  | 2026-12-24 | 2026-12-26 | R257.1-R257.6; 257.0-257.4, C1-C4; hands-on build confirmed; PR #736                                      |
| 260  | 2026-12-26 | 2026-12-27 | 260.1-260.6, C1-C8 (C1 B.83, C2/C6/C8 to 83, C3/C4 to 96, C7 fixed here); PR #741 (`d6223e22`)            |
| 258  | 2026-12-26 | 2026-12-27 | 258.1-258.8, R258.1-R258.7, two reviews (R1 ruled text not code); PR #744 (`30bc5983`)                    |
| 261  | 2026-12-26 | 2026-12-27 | 261.1-261.10, C1-C14 (C5 to 262, C10 to 88), R261.1-R261.13, three gates; PR #748 (`d337e475`)            |
| 263  | 2026-12-27 | 2026-12-28 | EL 0 ends a wrap only at column 0; 3M-sequence differential; C11, C17-C24 to Task 264; PR #752            |
| 265  | 2026-12-27 | 2026-12-29 | 265.1-265.7, C1-C10 (C1 #751, C4 B.91, C5-C7 #754); B.122/B.123/B.125; merged via PR #758 (`85db3075`)    |
| 81   | 2026-12-27 | 2026-12-29 | search off the GUI thread, caps; C1-C32 (C30 part B.105), R81.1-R81.53; PR #753 (`5e8ad739`)              |
| 78   | 2026-12-28 | 2026-12-29 | 78.1-78.11, C1-C14 (C15/C16 B.108/B.109), R78.1-R78.42; merged via PR #756 (`f8b0f42b`)                   |
| 264  | 2026-12-28 | 2026-12-29 | 264.1-264.10, C1, R264.1-R264.23; B.113, B.117, B.118; merged via PR #757 (`280ae43a`)                    |
| 83   | 2026-12-29 | 2026-12-29 | 83.1-83.6, R83.1-R83.29; B.126/B.127, Tasks 266/267; merged via PR #759 (`53977fac`)                      |
| 79   | 2026-12-28 | 2026-12-30 | 79.1-79.9, C1-C23, R79.1-R79.20; four flash routes, save refusal; PR #764 (`3a7da37e`)                    |
| 259  | 2026-12-30 | 2026-12-30 | 259.1-259.8, C1-C13, R259.1-R259.8; layout events, FREC stays v3; PR #765 (`37602b23`)                    |
| 96   | 2026-12-30 | 2026-12-31 | 96.1-96.7, C1-C10 (C4 B.136), R96.1-R96.40; B.131/B.136/B.138; PR #777 (`6b02d3fd`)                       |
| 266  | 2026-12-30 | 2026-12-30 | 266.1-266.6, C1-C5 (C2 B.133), R266.1-R266.14; B.132, B.134; closes B.127; PR #770 (`3fd3ae8f`)           |
| 267  | 2026-12-30 | 2026-12-30 | 267.1-267.3, C1-C4 (C3 B.135), R267.1-R267.4; two review passes; PR #770 (`3fd3ae8f`)                     |
| 268  | 2026-12-30 | 2026-12-30 | linear URL detection, caps; C1-C6 (C2 with Task 270), R268.1-R268.6; GHSA-6g2j-m943-5mcq; PR #769         |
| 269  | 2026-12-30 | 2026-12-31 | work counted, not timed; shaping, search, margins; 26 dead seeds; C1-C11, R269.1-R269.8; PR #791          |
| 270  | 2026-12-30 | 2026-12-30 | OSC 8 link hashing and comparison; R270.1-R270.14; two advisories; absorbs 272; PR #772 (`a9989c77`)      |
| 271  | 2026-12-30 | 2026-12-30 | margin cells moved, not copied; 0.46 ms to 5 us per line feed; R271.1-R271.6; PR #774 (`a1987678`)        |
| 272  | 2026-12-30 | 2026-12-30 | landed inside Task 270 (R270.5); caps alone were not enough for scrollback memory; PR #772 (`a9989c77`)   |
| 273  | 2026-12-30 | 2026-12-30 | macOS can lose a named pipe's end; test harness, not the stop; C1; R273.1-R273.3; PR #775 (`cd5981b7`)    |
| 274  | 2026-12-30 | 2026-12-30 | 16 ms batch limit, waiting key served after each batch; R274.1-R274.4; C1 B.141, C2 Task 275; PR #776     |
| 208  | 2026-12-31 | 2026-12-31 | cache live; closure 2,516 -> 145 MB; first push + 12 s install check; PRs #784, #786                      |
| 80   | 2026-12-30 | 2026-12-31 | 80.1-80.5, C1-C2, R80.1-R80.15; a mode per pane, by preset or toggle; PR #779 (`91ddb587`)                |
| 82   | 2026-12-31 | 2027-01-01 | hints mode, five review rounds R1-R31; links show the address first; PR #821                              |
| 275  | 2026-12-31 | 2026-12-31 | freeze 33.3 s -> 0.13 s, drain unchanged (R275.3); R275.1-R275.6, C1-C2; PR #794 (`72f92150`)             |
| 277  | 2026-12-31 | 2026-12-31 | docs excluded from the whole-workspace hook; R277.1-R277.5; 277.C2 accepted; PR #784                      |
| 278  | 2026-12-31 | 2026-12-31 | vergen removed; a fetch rebuilds nothing; B.145 refuted; PR #789 (`8c0e2852`)                             |
| 279  | 2026-12-31 | 2026-12-31 | docs-only PRs skip the clippy hook, guarded; six deliberate breaks fail; PR #790 (`c54dff96`)             |
| 262  | 2026-12-31 | 2027-01-02 | 262.1 (Settings chrome font, R261.9, R79.4) ahead of the rest, which waits on rulings; Q262.1, C1         |
| 281  | 2026-12-31 | 2027-01-01 | a configured shortcut replaces the default instead of adding to it; closes B.147; PR #800                 |
| 282  | 2026-12-31 | 2027-01-01 | one zoom per tab; a focus change resizes nothing, a split keeps the zoom; PR #817                         |
| 284  | 2026-12-31 | 2027-01-01 | two faults: top and left edges never damaged; a resize misplaced; R284.1-R284.4; PR #801                  |
| 285  | 2026-12-31 | 2027-01-01 | a release sets `patched_versions` on the advisories it fixes; first run at the v0.14.0 tag; PR #818       |
| 287  | 2027-01-01 | 2027-01-01 | a typos commit hook beside codespell; the whole tree, no filenames; PR #823                               |
| 288  | 2027-01-01 | 2027-01-01 | CI runs the repository markdown config, and so does the hook; MD060 back; PR #823                         |
| 289  | 2027-01-01 | 2027-01-01 | a reported directory is refused over 4096 bytes and shared; 2.69 GiB -> 9.6 MiB; PR #827                  |
| 293  | 2027-01-01 | 2027-01-01 | pickers shrink with the window; they were sliced below 550 pt, the history list below 710; PR #833        |
| 294  | 2027-01-01 | 2027-01-01 | a refused close left no way to answer it; the Settings route too; smoke check passed; R294.1-7; PR #834   |
| 296  | 2027-01-01 | 2027-01-02 | a pane kept by declining a close is held as --hold holds one: exit line, scroll, search, copy; 294.C3     |
| 276  | 2026-12-31 | 2027-01-01 | every reader of the history copes with several widths; 8 faults a fresh reviewer found; PR #826           |
| 292  | 2027-01-01 | 2027-01-01 | a repeated toast refreshes the one showing; three pre-existing click and wake faults; PR #831             |
| 298  | 2027-01-01 | 2027-01-02 | the switch list opens on a preset; the Presets tab always says how to use one, with its shortcuts         |
| 286  | 2026-12-31 | 2027-01-01 | 377 units and 28.3 GB pruned, 698 kept; five review findings, one a false guarantee; PR #829              |
| 280  | 2027-01-01 | 2027-01-01 | ten of twelve updates taken; four crates pinned with their blocker and a clearing test; PR #835           |
| 297  | 2027-01-01 | 2027-01-02 | a pane colours its own gutter and the margin beside it; C1-C4 (B.157-B.160), R297.1-R297.2                |
| 300  | 2027-01-01 | 2027-01-02 | printed text reached the debug log through the parser trace; it is now a length, in ANSI and VT52 mode    |
| 301  | 2027-01-02 | 2027-01-02 | compression measured on captured output, not full-width rows; 25 throughput calls audited; B.186; PR #847 |
| 334  | 2027-01-02 | 2027-01-02 | `lz4_flex` 1.0.1; #815 reversed on Task 301 measurement; two gate rows accepted; PR #849 (`e246d5ae`)     |

---

## References

- `agents.md` — Agent rules, architecture, verification suite
- `Documents/DESIGN_DECISIONS.md` — Durable architectural decisions from v0.2.0 tasks
- `Documents/FUTURE_PLANS.md` — Deferred features not yet assigned to a version
- `Documents/FREC_FORMAT.md` — FREC v2 recording format reference
- `Documents/LAYOUT_FORMAT.md` — Saved layout TOML format reference
- `Documents/DECOUPLING_FRAMEWORK.md` — decision record for the egui main-window rewrite question (reopened, leaning against); not a plan document and not tracked in this file
- `Documents/PLAN_VERSION_140_1.md` — v0.14.1 "Patch" (in progress; stub apart from Tasks 301 and 334)
- `Documents/PLAN_VERSION_140_2.md` — v0.14.2 "Patch" (stub)
- `Documents/PLAN_CHARTERS_AND_HUBS.md` — v0.15.0 "Charters and Hubs" (stub; premise gate cleared)
- `Documents/PLAN_CRATE_BOUNDARIES.md` — v0.16.0 "Crate Boundaries" (stub; premise gate cleared)
- `Documents/PLAN_CONTROL_SURFACE.md` — v0.17.0 "Control Surface" (stub)
- `Documents/PLAN_REWIND.md` — v0.18.0 "Rewind" (stub)
- `Documents/PLAN_AGENT_HOST.md` — v0.19.0 "Agent Host" (stub)
- `Documents/PLAN_COMMAND_BLOCKS.md` — v0.20.0 "Command Blocks" (stub)
- `Documents/PLAN_REMOTE.md` — v0.21.0 "Remote" (stub)
- `Documents/PLAN_REMOTE_SESSIONS.md` — v0.22.0 "Remote Sessions" (stub)
- `Documents/PLAN_TEXT_INPUT.md` — v0.23.0 "Text Input" (stub)
- `Documents/PLAN_ACCESSIBILITY.md` — v0.24.0 "Accessibility" (stub)
- `Documents/PLAN_REFLOW_AND_SCROLLING.md` — v0.25.0 "Reflow and Scrolling" (stub)
- `Documents/PLAN_STATUS_BAR.md` — v0.26.0 "Status Bar" (stub)
- `Documents/PLAN_EVENT_HOOKS.md` — v0.27.0 "Event Hooks" (stub)
- `Documents/PLAN_HOOK_INTEGRATIONS.md` — v0.28.0 "Hook Integrations" (stub)
- `Documents/PLAN_SMOOTHNESS.md` — v0.29.0 "Smoothness" (stub)
- `Documents/PLAN_PANES_AND_WINDOWS.md` — v0.30.0 "Panes and Windows" (stub)
- `Documents/PLAN_SMALL_FEATURES.md` — v0.31.0 "Small Features" (stub)
- `Documents/PLAN_SMALL_FEATURES_II.md` — v0.32.0 "Small Features II" (stub)
- `Documents/PLAN_TERMINAL_CONFORMANCE.md` — v0.33.0 "Terminal Conformance" (stub)
- `Documents/PLAN_18_UPDATE_MECHANISM.md` — Client-side update mechanism (Task 18's detail document; v0.31.0 stub)
- `config_example.toml` — Current config format
