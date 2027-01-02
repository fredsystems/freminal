# PLAN_VERSION_250.md — v0.25.0 "Event Hooks"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Let users register handlers, in Lua, that run when something happens in the terminal. What a handler may do in return, and the
places that use hooks, are v0.26.0.

The hooks come after the features they expose, so that events and their payloads are taken from working code rather than guessed.

---

## Task Summary

| #   | Feature                          | Scope  | Status | Depends On             |
| --- | -------------------------------- | ------ | ------ | ---------------------- |
| 84a | Hooks: Event List and Payloads   | Medium | Stub   | Tasks 72, 76, 86a, 86c |
| 84b | Hooks: Lua Runtime, First Events | Large  | Stub   | Task 84a               |

---

## What hooks are, and are not

**It is an event-handler API, not a config language.** `config.toml` remains the single
source of truth for configuration; the settings GUI keeps round-tripping it. There is **no
`config.lua`**. Lua-as-config (the WezTerm/Hyprland model) is explicitly rejected for
freminal because freminal committed early to a GUI settings story, and a Turing-complete
config file cannot be safely round-tripped by a settings panel. The value here is _behavior
in response to events_, which no config file can express.

Users register handlers (a separate `hooks.lua` / `~/.config/freminal/hooks/`, orthogonal
to config) that fire on events and may respond.

---

## Task 84a — Hooks: Event List and Payloads

A serious deep dive at activation should enumerate the full vocabulary. Illustrative,
non-exhaustive event categories:

- **Command lifecycle** (OSC 133): pre-exec, post-exec + exit code, duration, command text.
- **Output stream**: line matched regex, scrollback threshold, specific escape seen.
- **Pane/tab/window lifecycle**: created, closed, focused, split, zoomed, renamed, moved.
- **Process**: child spawned/exited, foreground process changed, CWD changed (OSC 7).
- **Input**: keybinding pressed, paste (Task 77), selection made.
- **Notification**: OSC 9/777/99 received (filtering — Task 76).
- **Connection**: SSH connect/disconnect, attach/detach (Tasks 86a and 86c).
- **Config/theme**: reloaded, profile switched (Task 78), theme changed.
- **Layout**: saved, loaded, applied (Task 61).
- **Misc**: bell, focus in/out, resize, clipboard read/write, URL/hint activated.

Each event needs a payload schema that can be relied on, and a version. `DESIGN_DECISIONS.md`, "What Each Outside Surface
Promises", says what is owed to users here.

---

## Task 84b — Hooks: Lua Runtime, First Events

The runtime, and the first two groups of events on it: commands and panes.

Lua earns its place _because_ the surface is this rich and stateful — declarative TOML
rules and shell-out hooks stop scaling once there are ~30 event types and cross-event
state. (Those lighter mechanisms remain reasonable for narrow cases; the deep dive decides
the boundary.)

---

## Why after the features it exposes

Users' hooks will depend on this surface, so it is defined against shipped features. Every part that emits events (notifications,
command blocks, SSH, presets, layouts, the paste guard, panes, tabs and windows) then exists, and the payloads can be listed from
real code. Building it earlier would churn the schema.

---

## Design Decisions (provisional)

- **Events, not config.** TOML stays the source of truth for configuration; there is no `config.lua`.
- **Lua (`mlua`) is the working assumption** for the runtime, because the events are many and handlers keep state between them,
  and not to imitate WezTerm's config model.
- **Hooks are added to features, and hold none up.** Nothing else waits for them.

## Open questions (decide at activation)

- The full list of events and the payload of each. This comes first.
- How `mlua` is integrated: sandboxing, the time a hook may take, and how the API is versioned.
- Where hooks live and how they are loaded and reloaded, apart from `config.toml`.
- Whether `#[non_exhaustive]` becomes a rule for the public hook types. Task 70 left that decision to this work, and
  `TerminalOutput` already has it.
