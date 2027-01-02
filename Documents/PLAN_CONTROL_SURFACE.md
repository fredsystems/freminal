# PLAN_CONTROL_SURFACE.md — v0.17.0 "Control Surface"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Let another program ask freminal what it is doing and tell it to do something: a local socket, a command line that uses it, and
the shell completions and man page that go with the command line.

It is first because other planned work uses it: an agent's requests (Tasks 308 and 309), and what a hook may do (Task 84c). It
was split out of Task 84.

---

## Task Summary

| #   | Feature                          | Scope  | Status | Depends On     |
| --- | -------------------------------- | ------ | ------ | -------------- |
| 302 | Control Socket and Read Commands | Large  | Stub   | None           |
| 303 | Commands That Act                | Medium | Stub   | Task 302       |
| 304 | Shell Completions and Man Page   | Small  | Stub   | Tasks 302, 303 |

---

## Task 302 — Control Socket and Read Commands

A local socket, the rule for who may connect to it, a versioned message format, and the commands that only read.

None of it exists today: there is no control socket and no command line that talks to a running freminal.

- **The message format carries a version from the first release.**
- **Who may connect is part of this task, not a later hardening.** What can be read includes what is on the screen.
  `freminal-trust-boundary` applies to everything that arrives.

---

## Task 303 — Commands That Act

The commands that change something, built on the single route for running any `KeyAction` that Task 260 added, so that a command
does exactly what the key or the menu entry does.

Hooks reuse these commands (Task 84c). This task supplies what a hook may _do_. It does not supply events or a runtime.

---

## Task 304 — Shell Completions and Man Page

Both are generated from the command definitions, so that they cannot differ from what the program accepts.

---

## Design Decisions

- **The command and message formats are marked unstable, and the user docs say so,** until the maintainer chooses to promise
  more. Task 84's design wants an outside surface defined after the features it exposes. Shipping this one first is the
  exception, and this is its price. What the surface promises is in `DESIGN_DECISIONS.md`, "What Each Outside Surface Promises".
- **A command that sends text into a pane is its own permission** wherever an agent is the one asking (Task 308).

## Open questions (decide at activation)

- **The syntax.** `freminal yazi` already means "run yazi", so `freminal list` would be ambiguous. Task 93's stub writes
  `freminal +import-config`. Both should follow one rule.
- The access rule for the socket, and what stands in for a Unix socket on Windows.
- Whether a program inside a pane may use the socket, and what it may read about other panes.
