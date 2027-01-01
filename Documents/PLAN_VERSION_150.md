# PLAN_VERSION_150.md — v0.15.0 "Remote"

> **STATUS: ENRICHED STUB.** Durable design decisions are captured below;
> per-subtask decomposition happens at activation in a dedicated session,
> against the code as it then exists (see the `freminal-version-activation`
> skill). Do not invent subtasks early.

## Goal

First-class SSH and remote multiplexing: connect to remote hosts from the terminal, and —
the differentiator — carry a saved freminal layout with you to the remote host, surviving
disconnects with detach/reattach.

Depends on v0.8.0. **Ships non-scriptable**: the event hook API (Task 84) lands later
(v0.20.0), so SSH v1 has no scripting hooks; hook integration is retrofitted when Task 84
lands.

---

## Task Summary

| #   | Feature                      | Scope      | Status | Depends On |
| --- | ---------------------------- | ---------- | ------ | ---------- |
| 86  | SSH Integration + Remote Mux | Very Large | Stub   | v0.8.0     |
| 295 | Settings Behind the Prompt   | Unknown    | Stub   | None       |

Task 86 absorbs `FUTURE_PLANS.md` items B.1 (Remote Mux) and B.7 (SSH Integration).

---

## Task 86 — SSH Integration + Remote Mux

Direct SSH connection from the terminal (connection dialog, key management) plus a remote
multiplexer protocol that lets a layout move with the user to a remote host, survives
disconnects, and supports detach/reattach.

Differentiator vs. WezTerm: first-class **layout propagation** — "take my saved workspace
with me."

**Terminfo propagation lands here** (absorbed from the dropped Task 92). Since Task 151 freminal
gives children `TERM=xterm-freminal` by default (see `DESIGN_DECISIONS.md`, "TERM Strategy
(Task 151)"), so copying that entry to remote hosts that lack it belongs to SSH integration —
mirroring kitty's `kitten ssh` — not a standalone `+install-terminfo` subcommand. Local
terminfo distribution remains an OS-packaging concern.

Open questions (decide at activation):

- Wire protocol (new vs. piggyback on the WezTerm mux protocol).
- Authentication (key delegation, agent forwarding, OS keychain integration — note the
  `keyring` 4.x decisions captured for AI key storage in `PLAN_VERSION_180.md` may apply
  here too).
- Whether a `freminal` TERM is introduced at all (today: `TERM=xterm-256color` +
  XTGETTCAP per Task 12); if not, terminfo propagation is moot. _Superseded by
  Task 151 (2026-11-19): freminal defaults to `TERM=xterm-freminal`, so terminfo
  propagation to remote hosts is a real question for this task; the README
  documents the manual fallbacks (`infocmp -x xterm-freminal | ssh HOST -- tic -x -`)._
- Minimum viable first ship vs. full feature set. SSH may itself slip into more than one
  version if scope balloons during design — decompose conservatively at activation.

---

## Task 295 — Settings Controls Behind the Close Prompt

When the Settings window is closed with unsaved changes, it asks what to do with them. On the Presets tab, the Add,
Duplicate and Delete buttons still act while it asks.

What is known:

- Delete really removes the preset from the unsaved draft, so choosing Save in the prompt then persists the removal.
- This is in released versions. Task 262 found it (subtask 262.5) and did not cause it. That subtask made the preset
  list itself hold still behind the prompt, as the theme lists do.
- It is the same family as Tasks 266 and 267 (v0.14.0): input reaching something a dialog is in front of.

**Not checked:** whether other Settings controls do the same. The task is therefore an audit of the whole window and
not a fix to three buttons (`R262.12`): with only those fixed the fault would look closed while it was not.

---

## Design Decisions (provisional)

- **SSH ships non-scriptable.** The earlier plan coupled SSH's security boundary to the
  scripting layer; that dependency is cut. SSH v1 has no hooks; the event hook API
  (Task 84, v0.20.0) retrofits remote-connection hooks later.
- **Layout propagation is the differentiator** and should be in scope from the first
  ship, not deferred.
- **Terminfo-to-remote belongs here, not in a self-install subcommand** (Task 92 dropped).
- Any connection/key-management dialog is a focusable overlay and MUST follow
  `freminal-modal-input-suppression`.
