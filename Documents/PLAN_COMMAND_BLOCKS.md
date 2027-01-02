# PLAN_COMMAND_BLOCKS.md — v0.20.0 "Command Blocks"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Do more with the commands a shell marks: find one again, read it in a pager, run it again, export it, and see which command is
running or being read.

---

## Task Summary

| #   | Feature                    | Scope  | Status | Depends On |
| --- | -------------------------- | ------ | ------ | ---------- |
| 312 | Session Outline and Pager  | Medium | Stub   | None       |
| 313 | Export a Block             | Medium | Stub   | None       |
| 314 | The Running Command's Text | Medium | Stub   | None       |
| 315 | Sticky Command Header      | Small  | Stub   | Task 314   |

---

## Task 312 — Session Outline and Pager

An outline of a pane's commands, with jump, run again, and edit then run. Also: open one block, or the whole scrollback, in a
pager.

---

## Task 313 — Export a Block

Write a block as text, HTML or SVG. There is no HTML or SVG export today. The HTML half is also what
`FUTURE_PLANS.md` B.22 waits for.

---

## Task 314 — The Running Command's Text

The text of a finished command is already captured. This is the text of one that is still running.

Was B.131. **Severity: Medium** | **Reference: Task 96, `R96.6`. From reading the code, not run**

The pane title bar shows a pane's title or its folder. A pane running `htop` or `cargo watch` shows neither
name unless something set a title for it, although telling such panes apart was the reason the bar was
first proposed. freminal does not know the text of a running command:

- `extract_command_text` (`freminal/src/gui/command_history.rs`) reads it from the visible rows, and is
  called only when a command finishes. A program on the alternate screen has replaced those rows, and fast
  output scrolls them away.
- kitty's `cmdline_url` on the OSC 133 `C` marker carries the text. The parser accepts it and drops it
  (`freminal-common/src/buffer_states/ftcs.rs`), and freminal's bash, zsh and fish scripts do not send it.

**Do not test `end_row: None` to find a running command.** An idle prompt has an open block with no end row
too. The test is `CommandBlock::is_open()` and `CommandBlock::executed()`.

**Approach:** send `cmdline_url` from all three scripts, with a new version marker; parse it under a named
length cap, drop control characters, and never log it; keep it on the command block, which the snapshot
already shares; and show it in the bar while the command runs. Read kitty's shell-integration page first
for the encoding and for `cmdline`. **Decide:** whether it goes before or after a title a program set, and
whether it needs an option, as a command line can hold a secret that the bar would keep on screen after it
has scrolled away.
**Scope:** Medium (parser,
snapshot benchmark, three shell scripts, bar, docs, changelog, fuzz seeds).

---

## Task 315 — Sticky Command Header

While a long block is being read, a header names the command it belongs to. For a command that is still running, it needs the text
that Task 314 supplies.
