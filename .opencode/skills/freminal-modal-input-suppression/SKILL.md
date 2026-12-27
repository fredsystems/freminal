---
name: freminal-modal-input-suppression
description: Use ONLY when working in the freminal repository AND adding, editing, or debugging a GUI modal, dialog, overlay, popup, or any in-window widget that contains a focusable input (a TextEdit, search box, name field, filter box, etc.). Triggers on "my dialog doesn't accept typing", "focus bounces back to the terminal", "the modal renders but I can't type in it", "Escape/Enter does nothing in the dialog", or creating a new egui::Window/Area on the terminal surface. Codifies the window_overlay.rs registration + lock_focus(true) + per-frame request_focus pattern that every working modal uses, and that every new modal forgets.
---

# Freminal: a new modal must register as an overlay or it can't be typed in

This is the single most-repeated GUI bug in freminal. A new modal/overlay
renders fine, but **keystrokes go to the terminal (the PTY) instead of the
modal's text field** — focus appears to "bounce back" to the terminal. It has
been (re)fixed for the settings modal, the buffer-search overlay, the
command-history palette, the tab-rename editor, the save-layout prompt, and the
paste, broadcast, close and protocol confirmation prompts, which share one
queue registered once (see Part 1).

The cause is always the same: the terminal widget aggressively grabs egui
keyboard focus and forwards every key event to the PTY. Unless the new modal
**opts the active pane out of that behaviour**, the modal's `TextEdit` never
keeps focus.

## The two-part fix (do both, every time)

### Part 1 — register the modal in `window_overlay.rs`

Every window-level overlay is declared in one list: the `window_overlays!`
macro in `freminal/src/gui/window_overlay.rs`. The macro generates the
`WindowOverlay` enum **and** its `ALL` array together, so a variant cannot
exist without a place in the order.

Add your overlay as a variant, **placed by priority** (highest first), then
fill in the match arms the compiler asks you for. The important one is
`FreminalGui::overlay_state`, which maps the variant to its open predicate:

```rust
WindowOverlay::ConsentPrompt => win.consent.is_open(),
WindowOverlay::TabRenameEditor => win.renaming_tab.is_some(),
WindowOverlay::SaveLayoutPrompt => self.pending_save_layout.is_some(),
// ... your overlay's predicate goes here
```

That single registration drives all three things that used to be edited
separately:

1. **Terminal input is held back** while the overlay is open
   (`FreminalGui::modal_open`), which is what stops the overlay's typing
   reaching the shell.
2. **The chrome repaints when the overlay appears or vanishes**
   (`OverlayPresence`), which is what stops it leaving residue on the frame it
   closes. Answer `presence_source` with `Sampled` unless your overlay already
   reports its own presence to chrome damage by another route, as the consent
   prompt, tab rename and group editor do (`OwnSignal`).
3. **Overlays that yield to yours stay hidden** while it is open
   (`overlay_cover`). If your overlay is one that yields, sample
   `overlay_cover` **before any dialog or editor draws this frame** and hold
   that answer for the rest of the frame. Dialogs clear their own state as they
   draw — Escape closes the Save Layout prompt and the tab rename editor in the
   same frame — so reading the live state afterwards would let your overlay
   take that same Escape and close along with them.

The open state is a named `OverlayState`, not a bare `bool`.

**Priority is one total order, not pairwise yielding.** An overlay that yields
does so to every overlay ahead of it in `ALL` (`above()`). Two overlays each
yielding to the other would hide both while both still held the keyboard.
Yielding is each overlay's own choice: today only the layout picker yields, and
the rest draw whenever they are open.

The confirmation prompts (paste, broadcast, close, protocol) are one queue,
`win.consent`, so they are one variant; a new confirmation prompt is a new
`ConsentRequest` variant, not a new overlay.

`modal_open` then feeds `ui_overlay_open` in
`freminal/src/gui/app_impl.rs`, which also OR-s in the things that are not
overlays — an open menu, the tab-bar popup and a tab being dragged.
`ui_overlay_open` is passed into every pane's `terminal_widget.show(...)`,
where it becomes `suppress_input` (in
`freminal/src/gui/terminal/widget.rs`, search `let suppress_input =`). When
`suppress_input` is true the widget:

1. **skips the focus-lock grab** — the block that calls
   `response.request_focus()` + `set_focus_lock_filter(...)` on the
   `terminal_focus` id is gated on `!suppress_input`. Skipping it releases the
   terminal's hold on Tab / arrows / Escape so egui can route them to your
   modal.
2. **bypasses `write_input_to_terminal` entirely** — the big
   `if suppress_input || ... { /* reset, send nothing */ } else { ui.input(... write_input_to_terminal ...) }`
   block means the PTY receives no key or mouse events that frame.

There is a deliberate **one-frame trailing suppression**
(`overlay_was_open_last_frame`) so the click that dismisses a modal does not
leak to the terminal as a pointer event. You do not need to touch it; just
make sure your open-predicate flips to `false` the frame the modal closes.

**A per-pane overlay is different and is not in this list.** The buffer search
bar and the command-history palette keep their state on `ViewState`, and the
terminal widget gates them itself (`view_state.search_state.is_open` /
`view_state.command_history.is_open` inside `widget.rs`). An overlay that
yields also yields to those (`pane_overlay_open`). Either location works; the
rule is that **some predicate the widget can see must be true while your modal
is open**. If your overlay's state lives on `PerWindowState` or `FreminalGui`
it belongs in `window_overlays!`; if it is genuinely per-pane, follow search
instead.

### Part 2 — make the modal's `TextEdit` hold focus

Registering the overlay stops the terminal from stealing focus, but
your field still has to _take and keep_ it. Requesting focus once on open is
**not enough** — egui can hand focus back. Mirror the search / command-history
pattern exactly:

```rust
let response = ui.add(
    egui::TextEdit::multiline(&mut state.edit_buffer)   // or ::singleline
        .font(egui::TextStyle::Monospace)
        .desired_width(f32::INFINITY)
        // Hold focus so Tab / clicks inside the dialog don't bounce focus away.
        .lock_focus(true),
);
// Pull focus EVERY frame it lacks it — not just on the first frame.
if !response.has_focus() {
    response.request_focus();
}
```

Reference implementations to copy from:

- `freminal/src/gui/search.rs` — `show_search_bar` (`.lock_focus(true)` +
  per-frame `request_focus`).
- `freminal/src/gui/command_history.rs` — `show_command_history_palette` (same
  pattern, plus consuming Up/Down/Enter/Escape via `ui.input` so they never
  reach the PTY).

Do **not** keep a `just_opened` / `just_entered_edit` bool to request focus
"only once" — that is the anti-pattern that causes the bounce. The per-frame
`if !has_focus { request_focus() }` is the correct idiom and makes such a flag
dead state (clippy will flag it).

## Keyboard shortcuts inside the modal

Read Escape / Enter / Ctrl+Enter via `ctx.input(|i| i.key_pressed(...))` (or
`ui.input`). Because the terminal's focus-lock is released (Part 1) and the
PTY is not being fed (Part 1), those keys are free for the modal. Resolve
button clicks before keyboard shortcuts in the same frame so a click wins if
both happen.

## How to verify

1. Build and run. Open the modal.
2. Type into its field — characters must appear in the field, **not** in the
   terminal behind it.
3. Press Escape — the modal cancels; the terminal does not receive an Escape.
4. With a text field focused, press Tab — focus stays in the field
   (that is what `lock_focus(true)` buys you).

There is no automated test for the full focus path (it needs a live egui
context). The boolean state machine for the one-frame trailing suppression is
unit-tested in `widget.rs` (`mod overlay_suppress_input_tests`,
`suppress_input_state_machine`); extend or mirror that if you change the
suppression logic itself, but the per-modal registration is verified manually.

## Why this keeps happening (and the smell to watch for)

Nothing forces you to register a new modal at all. Write an `egui::Window` with
a `TextEdit` in it, never touch `window_overlay.rs`, and it compiles, renders
and looks finished — the bug shows only when you try to type. That is the
original failure mode and it is still open.

What the `window_overlays!` macro closes is the narrower one: a **half**
registration. Because the macro generates the enum and `ALL` together and the
compiler then asks for the match arms, you cannot add a `WindowOverlay` variant
that is missing from the priority order, from input suppression or from chrome
damage. So once you decide your modal is an overlay, the compiler will not let
you forget part of it. Deciding that is still on you, and so is verifying it —
the suppression path has no automated test (see "How to verify").

A per-pane overlay gets even that much less: it gates itself inside the
terminal widget with nothing forcing it to. And neither case gets you Part 2
for free. **Whenever you add an `egui::Window` / `egui::Area` / popup on
the terminal surface that contains a focusable widget, treat registration and
"lock_focus + per-frame request_focus" as part of the definition of done**, the
same way a new config option is not done until it is wired through
`ConfigPartial` (see `freminal-config-options`).

## When to stop and ask

- Your modal's open-state lives somewhere the terminal widget cannot see
  (neither `PerWindowState`, `FreminalGui`, nor `ViewState`). Surface this —
  the gate needs a predicate the widget can read.
- You believe the modal genuinely should let some keys fall through to the
  terminal (a rare, deliberate design). Confirm with the user; the default is
  full suppression.
