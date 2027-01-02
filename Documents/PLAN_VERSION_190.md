# PLAN_VERSION_190.md — v0.19.0 "Remote"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Connect to another machine from freminal, with its terminfo entry in place, and take a saved layout along. **Carrying the layout
is what sets this apart** from WezTerm's remote support: "take my saved workspace with me".

Task 86 was Very Large with an undecided protocol, so it is split over two versions. What survives a lost connection is v0.20.0.

---

## Task Summary

| #   | Feature                  | Scope  | Status | Depends On |
| --- | ------------------------ | ------ | ------ | ---------- |
| 86a | SSH Launch and Terminfo  | Medium | Stub   | Task 151   |
| 86b | Layouts on a Remote Host | Medium | Stub   | Task 86a   |

---

## Task 86a — SSH Launch and Terminfo

A direct SSH connection from the terminal (a connection dialog, key management), and the copying of the terminfo entry.

**Terminfo propagation lands here** (absorbed from the dropped Task 92). Since Task 151 freminal
gives children `TERM=xterm-freminal` by default (see `DESIGN_DECISIONS.md`, "TERM Strategy
(Task 151)"), so copying that entry to remote hosts that lack it belongs to SSH integration —
mirroring kitty's `kitten ssh` — not a standalone `+install-terminfo` subcommand. Local
terminfo distribution remains an OS-packaging concern.

A config section for connections is likely to be the first that holds a secret. `FUTURE_PLANS.md` B.104 (refuse a value that is
not a table) waits for exactly that, so take it up with this task.

---

## Task 86b — Layouts on a Remote Host

Carry a saved layout to the remote host and open it there.

---

## Design Decisions (provisional)

- **No scripting here.** Hooks are Task 84. Hooks for remote connections are added when those tasks land.
- **Carrying the layout is in scope from the first ship,** not deferred.
- **Copying the terminfo entry belongs here, not in a self-install subcommand** (Task 92, dropped).
- Any connection or key-management dialog is a focusable overlay and MUST follow `freminal-modal-input-suppression`.

## Open questions (decide at activation)

- Authentication: key delegation, agent forwarding, the OS keychain. The `keyring` 4.x decisions kept with Tasks 87a and 87b
  (`FUTURE_PLANS.md` C.9) may apply here too.
- What the smallest useful first ship is.
