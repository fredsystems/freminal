# PLAN_SMALL_FEATURES.md — v0.31.0 "Small Features"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Four features that do not depend on each other: selecting text by keyboard, hearing about a new release, bringing a configuration
from another terminal, and a local record of a crash.

**Four tasks, which is the most a version may plan:** three, and a fourth because Task 91a is Small (`freminal-version-cadence`).
**If it overflows, Task 93 moves to a later version first.** Nothing depends on it, and it helps a user once.

---

## Task Summary

| #   | Feature                            | Scope  | Status | Depends On     |
| --- | ---------------------------------- | ------ | ------ | -------------- |
| 329 | Keyboard Copy Mode                 | Medium | Stub   | None           |
| 18  | Client-Side Update Mechanism       | Medium | Stub   | Tasks 2, 3, 19 |
| 93  | Config Import from Other Terminals | Medium | Stub   | None           |
| 91a | Local Crash Log                    | Small  | Stub   | None           |

---

## Task 329 — Keyboard Copy Mode

Move a cursor through the screen and the scrollback, select and copy, without a mouse. There is no such mode today. Select All,
hints mode and copying a command's output already have key actions.

---

## Task 18 — Client-Side Update Mechanism

A background check of the static feed `https://freminal.com/v1/latest.json`, a menu-bar
indicator when a newer stable release exists, and a dialog that downloads the right asset and
shows install instructions for how freminal was installed. Nix and home-manager installs never
check. Reach: users on the AppImage, `.deb`, macOS `.app`, Windows and raw-binary installs, who
otherwise learn of a release only by looking.

The design, the feed contract the website publishes, and what the release workflow already
provides are in `PLAN_18_UPDATE_MECHANISM.md`, which stays as this task's detail document: it
predates this stub and carries the feed contract and the update-specific design that would
otherwise crowd this version plan. Its subtask list is historical and is re-decomposed at
activation against the code as it then exists.

Open questions (decide at activation): an HTTP client that fits the dependency rules
(`rust-best-practices`, `cargo deny`); the exact `latest.json` fields, reconciled with the
website's generator; whether raw binaries are compressed in the release (the one release-side
change still open); and where the update indicator lives in the chrome.

---

## Task 93 — Config Import from Other Terminals

`freminal +import-config wezterm|alacritty|kitty|ghostty <path>` generates a best-effort
`config.toml` from the source terminal's configuration. The single most effective
acquisition feature for a new terminal: removes the "reconfiguring my terminal is an
afternoon" objection.

Open questions (decide at activation): import coverage (theme + keybindings + font + shell
at minimum); handling of unsupported features (log and skip vs annotated TODOs in the
generated config); export-to-other-terminal is out of scope.

The spelling `+import-config` and the commands of v0.17.0 should follow one rule (Task 302).

---

## Task 91a — Local Crash Log

Write a log on this machine when freminal crashes. It is always on and is never sent anywhere. What it may contain is limited all
the same, because people attach such files to bug reports: no environment, no folder, no command history.

Open questions (decide at activation): the format (a minidump, a backtrace as text, or both), and the redaction rules.

**There is no upload half.** 91b was dropped (`MASTER_PLAN.md`, "Dropped Tasks").
