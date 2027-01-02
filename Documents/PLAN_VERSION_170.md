# PLAN_VERSION_170.md — v0.17.0 "Agent Host"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Make freminal a good place to run a coding agent: the agent can ask for what a command printed, its request for approval is shown
where the user looks, and a blocked program leads back to its pane.

This takes the place of the AI-assist versions. Freminal does not call a model. It already supports OSC 7501 program status,
with its blocked, working and done states, and the control surface of v0.15.0 is the way in. Tasks 87a and 87b are deferred with
their invariants (`FUTURE_PLANS.md` C.9).

---

## Task Summary

| #   | Feature                                   | Scope  | Status | Depends On |
| --- | ----------------------------------------- | ------ | ------ | ---------- |
| 308 | An Agent Asks for a Block                 | Medium | Stub   | Task 302   |
| 309 | An Agent's Approval Request in the Chrome | Medium | Stub   | Task 308   |
| 310 | Status Notifications Lead to Their Pane   | Medium | Stub   | None       |
| 311 | Program Text Stays Within Its Own Lines   | Small  | Stub   | Task 310   |

---

## Task 308 — An Agent Asks for a Block

Over the control socket (Task 302), and with the user's consent, an agent reads a command block: its text, its exit code and its
folder. The rules for consent are below.

---

## Task 309 — An Agent's Approval Request in the Chrome

An agent that waits for the user's approval has the request shown in freminal's own chrome. It needs the agent's cooperation:
freminal shows what the agent reports, and cannot see what an agent runs by itself. Blocks come from shell markers, so a command
that an agent runs internally is not one unless the agent reports it.

---

## Task 310 — Status Notifications Lead to Their Pane

Was B.48. **Severity: Low** | **Reference: Task 201 (rulings R201.9, R201.10)**

A program-status notification (OSC 7501 `blocked`, `done` or `error`) is a plain notification:
freminal keeps no handle to it. So clicking the desktop notification or the toast does nothing,
and a notification stays up after its record has cleared or the user has looked at the pane.
Only OSC 99 notifications are tracked today (the OSC 99 registry, with activation on the
Linux/BSD D-Bus leg).

**Approach:** track program-status notifications per pane and record `id`, as the OSC 99
registry does. A click focuses the window, tab and pane. The notification is withdrawn when the
record leaves the state that raised it, or when the user acknowledges it under R186.3's model,
on every platform whose backend can close a notification. Toasts gain the same click and
withdrawal. With more than one window open, "In tab N, pane M" does not say which window, and
the toast stack is shared by every window. The tracked notification should name the window, and
its toast should show in it (cleanup entry 201.C11). Confirming delivery before the
watch records a notification as fired (`last_fire`) was declined in Task 201 (201.C24) and is
revisited with this registry, which is the first thing able to report delivery. **Scope:** Medium (the notification backends'
close and activation paths, a registry in the GUI, tests per backend).

---

## Task 311 — Program Text Stays Within Its Own Lines

Was B.49. **Severity: Low** | **Reference: Task 201 (cleanup entry 201.C7)**

Program-status `title` and `msg` text is sanitised before freminal shows it in the tab tooltip
or a notification: control, format and invisible characters are removed. But a grapheme can
still carry a long stack of combining marks, which draws over the lines around it. And a
200-character message can wrap so that its end looks like the notification's own
`In tab N, pane M` line.

**Approach:** cap combining marks per grapheme in `sanitize_for_display`, for the tooltip and for
notifications. Ask the maintainer whether the location line should come first in the body,
since R201.7 ruled it last. **Scope:** Small (the sanitiser, its tests and the notice body).

---

## Agent Consent (maintainer, 2027-01-02)

These are rulings, not open questions. Why they are as they are is in `DESIGN_DECISIONS.md`, "Agents Are Hosted, Not Built In".

1. **Consent is per agent and per pane.** A grant to an agent alone would silently cover a pane opened later.
2. **A grant reads, and nothing more.** Sending text into a pane is a separate permission, asked for on its own.
3. **A grant is made once, explicitly, and is visibly marked on screen for as long as it is held.**

Any consent dialog is a focusable overlay and follows `freminal-modal-input-suppression`. It reuses the shared consent prompt.

## Open questions (decide at activation)

- How an agent is identified, so that "per agent" means something a program cannot simply claim.
- How long a grant lasts, how it is withdrawn, and what the mark looks like.
- Whether the location line comes first in a notification's body (Task 311; `R201.7` ruled it last).
