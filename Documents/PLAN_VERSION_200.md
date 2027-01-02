# PLAN_VERSION_200.md — v0.20.0 "Remote Sessions"

> **STATUS: ENRICHED STUB.** What is decided is below. The subtasks are written when the version is
> activated, in a session of their own, against the code as it then is (see the
> `freminal-version-activation` skill). Do not invent them early.

## Goal

A remote session that survives a lost connection, and typing that does not feel remote.

Of all the versions planned here, this is judged the likeliest to overrun: its protocol is undecided.

---

## Task Summary

| #   | Feature                    | Scope  | Status | Depends On |
| --- | -------------------------- | ------ | ------ | ---------- |
| 86c | Remote Detach and Reattach | Large  | Stub   | Task 86b   |
| 86d | Predictive Echo            | Medium | Stub   | Task 86c   |

---

## Task 86c — Remote Detach and Reattach

A remote multiplexer protocol: sessions persist across disconnects and can be detached and attached again. The local half (panes,
splits, zoom) is Task 58.

---

## Task 86d — Predictive Echo

Show what was typed before the remote host has echoed it.

---

## Open questions (decide at activation)

- The wire protocol: a new one, or WezTerm's multiplexer protocol.
- Decompose conservatively. If the design grows, split the version again.
