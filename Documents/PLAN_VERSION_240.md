# PLAN_VERSION_240.md — v0.24.0 "Status Bar"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

A minimal status bar that can be turned off, with powerline glyphs: the folder, the git branch, the layout's name, a clock and
segments of the user's own. An agent's pane can pin what it is working on.

---

## Task Summary

| #   | Feature                      | Scope  | Status | Depends On |
| --- | ---------------------------- | ------ | ------ | ---------- |
| 85  | Powerline-Capable Status Bar | Medium | Stub   | None       |
| 321 | Agent Pane Segment           | Medium | Stub   | Task 85    |

---

## Task 85 — Powerline-Capable Status Bar

A minimal, toggleable status bar (per-window or per-tab) with built-in segments (CWD, git
branch, layout name, session clock) and a **shell-out segment type** (run a command, show
its output) so users get dynamic content without scripting. Powerline glyphs via the font
fallback chain.

Coexists with the per-pane title bar (Task 96) — a different bar at a different scale; the
two must not conflict.

Open questions (decide at activation):

- Position: top vs. bottom, per-window vs. per-tab.
- Powerline glyph requirements (font fallback chain).
- Refresh rate and performance cost (especially for shell-out segments — must not block
  the GUI thread; shell-out runs off-thread).
- Segment config schema in `config.toml` (follow `freminal-config-options`).

---

## Task 321 — Agent Pane Segment

Pin an agent pane's folder, branch and uncommitted changes, using Task 85's segments.

---

## Design Decisions (provisional)

- **Complete without hooks.** It ships with built-in segments and a segment that runs a command, and is not blocked on hooks.
  Segments driven by hooks are Task 84d.
- **A segment that runs a command never blocks the frame.** The command runs off the GUI thread; the bar shows the last known
  value.
- **Built-in segments cover the common case,** so that the bar is useful to people who write no scripts.
