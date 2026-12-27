# PLAN_VERSION_160.md — v0.16.0 "Reach & Credibility"

> **STATUS: ENRICHED STUB.** Durable design decisions are captured below;
> per-subtask decomposition happens at activation in a dedicated session,
> against the code as it then exists (see the `freminal-version-activation`
> skill). Do not invent subtasks early.

## Goal

Close the credibility gaps that block adoption by specific user populations: CJK / IME
users, accessibility users, users evaluating freminal against their existing terminal, and
users who hit crashes, and users who never hear about a new release. None glamorous; all
high-leverage for growing the user base.

Depends on v0.8.0, and on Task 19 (complete) for the update feed Task 18 reads.

---

## Task Summary

| #   | Feature                            | Scope  | Status | Depends On     |
| --- | ---------------------------------- | ------ | ------ | -------------- |
| 18  | Client-Side Update Mechanism       | Medium | Stub   | Tasks 2, 3, 19 |
| 88  | IME / CJK Input Support            | Large  | Stub   | v0.8.0         |
| 89  | Accessibility Hooks (AT-SPI, NSA)  | Large  | Stub   | v0.8.0         |
| 91  | Crash Reporting (opt-in)           | Medium | Stub   | Task 19        |
| 93  | Config Import from Other Terminals | Medium | Stub   | None           |

Task 88 absorbs `FUTURE_PLANS.md` item B.8. Task 18 moved here from the unversioned backlog on
2026-12-21, once Task 19 had published the feed it reads. **Task 90 (Windows Platform Quality
Pass) and Task 92 (Terminfo Self-Install) were dropped** — see `MASTER_PLAN.md` "Dropped
Tasks".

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

## Task 88 — IME / CJK Input Support

Absorbs `FUTURE_PLANS.md` B.8. Input Method Editor support for Chinese, Japanese, Korean —
a blocking gap for a large part of the global developer population, required before 1.0.

Scope: verify/extend IME event forwarding from `freminal-windowing` (winit), position the
candidate window at the cursor, render pre-edit (composing) text, and handle fullwidth
cells correctly in the buffer.

Open questions (decide at activation): pre-edit rendering (inline vs overlay popup); cell
width for composing text; testing strategy (requires CJK testers — plan manual QA cycles).

Also absorbs v0.14.0 entry 261.C10: no font family of the chrome has a Chinese, Japanese or Korean
face, so tab titles, menus and dialogs show missing-glyph boxes for such text in both chrome
profiles, while the terminal grid finds a system face. Approach: add the system fallback face the
grid uses to both chrome families (`freminal/src/gui/fonts.rs`), with a glyph test.

Also absorbs Task 137's K13 (IME key encoding; maintainer ruling 2026-12-06). The terminal
widget never enables IME today, so no `Event::Ime` reaches it. Task 137 ships the encoder's
pure-text path (`CSI 0;;<cps>u` under kitty flags 8 and 16, raw UTF-8 under flag 8 alone or
legacy); this task routes IME commits to it and adds the vectors U11–U15 on the real IME path
(`Event::Ime`; Task 137 cleanup entry 137.C7).

Also absorbs v0.13.1 entry 137.C16 (Windows Ctrl+Alt+Shift+symbol is taken for AltGr), because
it needs the same Windows text-input verification. On Windows only, a real Ctrl+Alt+Shift chord
on a key whose shifted character is not a case change (Ctrl+Alt+Shift+`1`, text `!`) is read as
the AltGr aggregate, so Ctrl and Alt are dropped and `!` is sent instead of the chord. Linux, the
BSDs and macOS are unaffected, as are Ctrl+Alt+letter, Ctrl+Alt+Space and Ctrl+Alt+digit
without Shift on Windows. The text alone cannot tell this chord from AltGr+Shift+`1`; the fix
(`freminal/src/gui/terminal/key_event_builder.rs`, `modifiers` and `text_is_the_key`) needs what
winit's Windows layout cache reports for a key with no AltGr level under Ctrl+Alt (no text, or
the Shift-level character), which only a Windows machine can confirm. Approach: on Windows,
compare the record's `logical_key` / `text` for an unmapped Ctrl+Alt key with
`key_without_modifiers` and the layout's Shift level, and decide AltGr only when the text is
neither the key nor its Shift level. Verification: a Windows run of the keyboard manual
checklist, and a builder test with a Windows-shaped record of the confirmed shape.

---

## Task 89 — Accessibility Hooks

AT-SPI on Linux and NSAccessibility on macOS so screen readers can surface terminal
content to blind and low-vision users; Windows UI Automation if scope allows. None of the
GPU-accelerated terminals do this well today — a modest investment is a genuine
differentiator and an inclusivity win.

Accessible names already wait for this task. The chrome gives egui a name for the tab close button
("Close tab"), the broadcast label and the count badge. Nothing reads them today, because
freminal does not enable AccessKit or pass egui's accessibility tree to the system. Tests check the
names in that tree, so connecting it should be enough to expose them; confirm with a real screen
reader, since none has ever read them.

Open questions (decide at activation): which surfaces are exposed (live region for new
output, focusable cells, menu chrome); performance cost of continuous emission; testing
with NVDA, JAWS, VoiceOver, Orca.

---

## Task 91 — Crash Reporting (opt-in)

Local crash log dumps by default (always on, never sent anywhere). Optional, user-gated
upload of a redacted dump. Strictly opt-in, fully redacted (no env, no CWD, no command
history), local-first. Task 19 built `freminal.com` as a static site with no server-side
component (the update feed is a static file), so there is no update service to piggyback on:
the upload needs its own receiving end.

Open questions (decide at activation): dump format (minidump, backtrace-rs text, both);
redaction policy; where uploads are received, and server-side aggregation and deduplication.

---

## Task 93 — Config Import from Other Terminals

`freminal +import-config wezterm|alacritty|kitty|ghostty <path>` generates a best-effort
`config.toml` from the source terminal's configuration. The single most effective
acquisition feature for a new terminal: removes the "reconfiguring my terminal is an
afternoon" objection.

Open questions (decide at activation): import coverage (theme + keybindings + font + shell
at minimum); handling of unsupported features (log and skip vs annotated TODOs in the
generated config); export-to-other-terminal is out of scope.

---

## Design Decisions (provisional)

- **Accessibility is not optional for 1.0.** Task 89 is a non-negotiable, not a
  nice-to-have.
- **Crash reporting is local-first and opt-in.** No data leaves the machine without an
  explicit, per-incident user action; dumps are redacted.
- **Windows quality stays ad hoc** (Task 90 dropped). Regressions are fixed inline as they
  surface, as Task 68 already did.
