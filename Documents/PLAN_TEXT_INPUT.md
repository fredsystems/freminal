# PLAN_TEXT_INPUT.md — v0.23.0 "Text Input"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Let people type and read their own language: input methods, a face for Chinese, Japanese and Korean text in the chrome, and a
Windows keyboard fault.

---

## Task Summary

| #   | Feature                                     | Scope           | Status | Depends On        |
| --- | ------------------------------------------- | --------------- | ------ | ----------------- |
| 88b | A CJK Face for the Chrome                   | Small           | Stub   | None              |
| 88a | Input Methods (IME)                         | Large           | Stub   | Task 88b          |
| 88c | Windows Session: AltGr, Fish, Manual Checks | Small to Medium | Stub   | A Windows machine |

---

## Task 88b — A CJK Face for the Chrome

From v0.14.0 entry 261.C10. No font family of the chrome has a Chinese, Japanese or Korean
face, so tab titles, menus and dialogs show missing-glyph boxes for such text in both chrome
profiles, while the terminal grid finds a system face. Approach: add the system fallback face the
grid uses to both chrome families (`freminal/src/gui/fonts.rs`), with a glyph test.

---

## Task 88a — Input Methods (IME)

Input Method Editor support for Chinese, Japanese and Korean. Its absence is a blocking gap for a large part of the global
developer population: they cannot type their own language into freminal.

Scope: verify/extend IME event forwarding from `freminal-windowing` (winit), position the
candidate window at the cursor, render pre-edit (composing) text, and handle fullwidth
cells correctly in the buffer.

Open questions (decide at activation): pre-edit rendering (inline vs overlay popup); cell
width for composing text; testing strategy (requires CJK testers — plan manual QA cycles).

Also absorbs Task 137's K13 (IME key encoding; maintainer ruling 2026-12-06). The terminal
widget never enables IME today, so no `Event::Ime` reaches it. Task 137 ships the encoder's
pure-text path (`CSI 0;;<cps>u` under kitty flags 8 and 16, raw UTF-8 under flag 8 alone or
legacy); this task routes IME commits to it and adds the vectors U11–U15 on the real IME path
(`Event::Ime`; Task 137 cleanup entry 137.C7).

**Also absorbs `295.C3`** (from Task 295's review, 2027-01-02). **Task 295's invariant holds and the outcome is still wrong:**
nothing acts behind the "Unsaved changes" prompt, but text already being composed was on screen *before* the question was
asked, so there is nothing for the cover to stop.

**Reproduced** by closing Settings with `ka` half-composed in a preset name. **It fails twice, in opposite directions:** the
draft kept `workka`, the raw keystrokes rather than a character, and the later commit of the composed text was then dropped.
So a fix that only discards the leftover text would lose the user's input, and one that only delivers the commit would leave
the raw keystrokes behind it.

It belongs here because the fix has to decide what a half-composed sequence *means* when the surface holding it is taken
away, which is an input-method question and not a Settings one. **Verification:** compose text, close the window, answer Save,
and check the file holds either the composed character or nothing — never the raw keystrokes. **Scope:** Small.

---

## Task 88c — Windows Session: AltGr, Fish, Manual Checks

Three pieces of work that need the same thing, a Windows machine, and so share one session.

### The AltGr fault

From v0.13.1 entry 137.C16: Ctrl+Alt+Shift+symbol is taken for AltGr. On Windows only, a real Ctrl+Alt+Shift chord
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

### Fish on Windows

Was B.78. **Severity: Low** | **Reference: Task 237 (cleanup entry 237.C13)**

freminal's fish injection joins its resources directory to `XDG_DATA_DIRS` with `:` on every
platform. On Windows the directory starts with a drive letter (`C:\...`), so a fish that splits the
variable on `:` would see `C` and `\...` instead of one path. This predates Task 237 and was not
introduced by it.

**Open question:** which separator a Windows fish (MSYS2, Cygwin, native builds) expects in
`XDG_DATA_DIRS`, and whether it converts paths.

**Approach:** check on a real Windows fish, then pick the separator per platform in the injection
and in the fish restore's fallback branch, with tests. **Why deferred:** no user report, and the
semantics need a Windows fish to check. **Scope:** Small (the separator in the injection and the restore script, plus tests).

### The manual checks

Was B.28. **Severity: Low** | **Reference: Tasks 148, 149, 281 (`281.C4`)**

Behaviour that compiles and passes `cargo xtask check-windows` but has never been run on
Windows, because no Windows machine was available to those tasks and no CI job exercises it:

- the kitty graphics `t=s` read on Windows (`MapViewOfFile`; `S=` required; capped at 400 MiB):
  an oversize or missing `S=` is refused;
- the refusal of Windows UNC and device paths before any filesystem call
  (`freminal_common::windows_path`: kitty file transmission, `HISTFILE`);
- the Windows notification toast (OSC 9 and the Settings "Test Notification" button): title,
  body, silent, short, the PowerShell app id, and an `Error` toast that is no longer a reminder;
- shortcuts on paste keys: with an action set to Shift+Insert, or to it with another key held, the
  action runs and nothing is pasted, and Settings can record the combination.

**Scope:** Small (a manual run). File any failure as a fix.
