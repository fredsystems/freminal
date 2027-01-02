# PLAN_HOOK_INTEGRATIONS.md — v0.28.0 "Hook Integrations"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

What a hook may do back to the terminal, and the first features that use hooks.

---

## Task Summary

| #   | Feature                             | Scope  | Status | Depends On     |
| --- | ----------------------------------- | ------ | ------ | -------------- |
| 84c | Hooks: What a Hook May Do           | Medium | Stub   | Tasks 84b, 303 |
| 84d | Hooks: Status Bar and Notifications | Medium | Stub   | Tasks 84c, 85  |

---

## Task 84c — Hooks: What a Hook May Do

Write to a pane, set a title, open a pane, show a notification and the like. **It reuses the commands of Task 303,** so that a hook
and a command line do the same thing by the same route. What a hook may do is part of what users will depend on, as the events
are.

---

## Task 84d — Hooks: Status Bar and Notifications

Segments of the status bar driven by a hook (Task 85), and a hook that can filter notifications (Task 76).

---

## Open questions (decide at activation)

- Which actions a hook may take without asking, and the security model for the rest.
- Which other features get hooks first.
