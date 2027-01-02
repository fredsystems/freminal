# Design Decisions

Durable architectural decisions and reference data extracted from completed task plans.
The full plans are available in git history. This document captures only the "why" that cannot
be recovered from reading the current code.

---

## Renderer Architecture (Tasks 1, 34)

### Why harfrust + swash (not cosmic-text)

`cosmic-text` bundles layout logic a terminal doesn't need (paragraph reflow, line-breaking) and
had a hard version conflict with `swash` via `skrifa`. The modular `harfrust` + `swash` stack
gives direct control over OpenType feature flags (needed for ligatures) without pulling in an
opinionated layout engine. harfrust handles shaping; swash handles rasterisation (including color
emoji) and font metrics.

harfrust (the HarfBuzz project's Rust port, built on the fontations `read-fonts` crate) replaced
`rustybuzz` in #530, after rustybuzz was archived and left unmaintained (RUSTSEC-2026-0206). It is
held to the 0.15 line that `epaint` declares, so that `read-fonts` / `font-types` are shared with
egui's text layout rather than duplicated. It is therefore bumped together with the egui stack;
`renovate.json` enforces `<0.16`. swash 0.2.11 accepts `skrifa` up to 0.50 and cargo picks the
newest, so swash resolves `skrifa` 0.50 / `read-fonts` 0.47, a different pair from the 0.49 / 0.46
that `epaint` and harfrust share; swash only rasterises, and no font type crosses between it and
harfrust.

`FontManager` caches the owned `harfrust::Font` per face (it shares the face's bytes) and
rebuilds the cheap `harfrust::ShaperFont` borrow view on every shape call, which avoids
self-referential storage. Compiled shape plans are cached under
`(FaceId, LigatureShaping, Option<Script>, Direction)`; the script is the buffer's own optional
script, the same value a one-shot shape call plans for.
`LigatureShaping` owns the full OpenType feature list for each mode, so the key fully determines
the plan's inputs and one caller (for example toast text) can never decide the plan another
caller (the terminal grid) gets. `shape_cached` takes the text and builds the harfrust buffer
itself (no language set; script and direction guessed), so the plan key captures every input to
the plan. `FontManager::rebuild` clears both caches; a font size or DPI change evicts only the
`FaceId::System` entries (system face ids are reassigned), because shaping data and plans are
size-independent and every other entry stays valid.

**Cold-shaping cost of harfrust 0.15 (accepted by the maintainer).** Moving from harfrust 0.12 to
0.15 made shaping with a new `FontManager` much slower: `shape_visible_clusters` +83%,
`shape_placeholder_line` +37–41%. Warm paths are flat or faster (`shape_visible_persistent_fm_cache`
−1.2%, ligatures on −18%). User-space `perf` puts nearly all of the increase in harfrust's lazy
per-lookup accelerator build (`get_lookup` → `build_lookup`), about five times the work of 0.12's
equivalent. It runs once per lookup per `harfrust::Font`, and the `Font` is cached per face, so in
the app it is a one-off per face per session (again after a font change, or for system fallback
faces after a size or DPI change). The `harfrust::ShaperFont` view is still built on every shape
call, as 0.12 rebuilt its `Shaper`: it borrows the cached `Font`, so caching it per face would
need self-referential storage, and therefore `unsafe`. Its per-call cost does not show on the
warm benchmarks.

Toast text deliberately shapes with ligatures disabled (`TOAST_LIGATURE_SHAPING`, one constant
shared by measurement and drawing), so the shared plan cache never mixes feature sets. Until the
fix in #530 the plan key ignored the feature list, so a toast could switch ligatures on in the
terminal.

Two pinned golden tests in `freminal/src/gui/shaping.rs` are the output-identity guard across the
shaping-library change, both captured from rustybuzz 0.20.1 before the migration:
`golden_bundled_shaping_output_is_pinned` covers the regular face with a Latin and ligature
corpus, and `golden_extended_bundled_shaping_matches_rustybuzz` covers every bundled face (bold,
italic and bold-italic CaskaydiaCove; Noto Color Emoji including ZWJ, VS16 and flags) plus CJK,
RTL and Indic text on the regular face.

### Why winit and egui-winit build without default features

`winit` and `egui-winit` are both declared with `default-features = false` in the workspace
`Cargo.toml`, each with an explicit feature list. winit's list is its own default set with
`wayland-csd-adwaita` swapped for `wayland-csd-adwaita-notitle`: the default feature draws
client-side decorations with `ab_glyph`, which pulls `ttf-parser` (unmaintained,
RUSTSEC-2026-0192; #530), while the `-notitle` variant keeps the decorations but drops the title
font dependency. egui-winit's list is its own default set minus `winit/default`, because
enabling its defaults would turn winit's defaults back on.

The tradeoff: on Wayland compositors that require client-side decorations (GNOME), the window
title text is not drawn; the border, buttons and drag area remain. winit 0.31's
`wayland-csd-adwaita-skrifa` restores titles using `skrifa`, which is already in the tree, and
becomes available once `egui-winit` moves to winit 0.31. Re-enabling the default features on
either crate (egui-winit forwards `winit/default`) reintroduces `ttf-parser`, so both must stay
opted out together.

### Why full glow bypass (not egui Shape::mesh)

egui's `Shape::mesh` still goes through egui's tessellator and text layout, adding overhead and
losing pixel-exact control. The custom renderer uses `PaintCallback` / `egui_glow::CallbackFn`
to own its own GL state, shaders, and textures entirely. egui handles only chrome (menu bar,
settings modal). The terminal area is drawn by custom shaders with no egui involvement in
positioning or rendering.

### egui GL state contract

egui's blend state on entry to a `PaintCallback`: `GL_SCISSOR_TEST` enabled, `GL_BLEND` enabled
(premultiplied alpha: `SRC_ALPHA=ONE, DST_ALPHA=ONE_MINUS_SRC_ALPHA`), `GL_DEPTH_TEST` disabled,
`GL_CULL_FACE` disabled, `TEXTURE0` active. Shaders must output premultiplied alpha. The egui
FBO must be restored via `gl.bind_framebuffer(FRAMEBUFFER, painter.intermediate_fbo())` on exit.

### Why instanced rendering

The per-quad vertex approach built ~900K floats per full rebuild for a 200x50 terminal
(36 floats/bg-quad + 54 floats/fg-quad per cell). Instanced rendering uses a single static unit
quad drawn N times via `glDrawArraysInstanced`. Per-cell instance data is 7 floats (bg) or
14 floats (fg), yielding ~210K floats total — a ~4x reduction in CPU-to-GPU data.

Background opacity applies to default-background cells only, as in kitty. Below full opacity
a cell whose effective background (after SGR 7 and DECSCNM) is the pane's default background
emits no instance at all: the base fill (the pane's default background colour, drawn at the
window opacity only when it differs from the theme's) or the panel beneath it shows through
for it. Every other background is drawn opaque, under DECSCNM and under an OSC 11 override too.
Decorations and the cursor stay opaque. Nothing composites twice: the earlier design applied a
`u_bg_opacity` uniform to every cell background, which tinted explicit backgrounds over the
translucent base fill and made their alpha too high. The skip decision and the base-fill colour
both read `pane_base_color`, so they cannot disagree.

kitty's `transparent_background_colors` list (OSC 21 and `[ui] transparent_background_colors`) is
drawn as a second contiguous instance range after the opaque ones. Each listed instance carries its
own alpha. Without a background image or an image placed below the background the range is drawn
with blending off, replacing the pixels so the cell shows exactly its opacity; with one, it blends
over the image. Listed cells are translucent only below full window opacity.

---

## Font Ligatures (Task 5)

### Cell-grid authority

Ligature glyphs are forced to span exactly N x `cell_width` pixels regardless of the font's
reported advance. The cell grid is authoritative over font metrics for positioning. This prevents
sub-pixel drift and ensures cursor-within-ligature positioning is always correct.

### Feature set

`liga`, `clig` and `calt` are enabled (standard ligatures, contextual ligatures and contextual
alternates). `dlig` is always explicitly disabled (too aggressive for terminal use — produces
unexpected substitutions in code). With ligatures off, `liga`, `clig` and `calt` are _explicitly
disabled_ too (not just unset), because fonts can enable them by default.

Khmer keeps `clig` whatever the setting, because its script specification needs it: harfrust turns
it back on after applying the caller's features. A test pins this, so an upgrade cannot undo it
unnoticed. Other scripts need no exemption. OpenType puts ligatures "required for correct display
of a script" in `rlig`, which freminal never sets and harfrust enables for every script, while
`clig` is a "discretionary feature" open to user control. The known limit is a font for another
script that puts a required form in `clig`: turning ligatures off loses it.

### Color-break policy

When a format change (color, bold, italic) occurs mid-ligature, the run breaks and the ligature
does not form. Policy is "break, not blend" — no partial-color ligatures.

---

## Theming (Task 11)

### Static references, not Arc

Embedded themes are `&'static ThemePalette` references. All themes are `const` values with
`'static` lifetime, making transport zero-cost (pointer-sized). Future custom (user-defined)
themes would use `Box::leak` to achieve the same `'static` lifetime, avoiding `Arc` overhead
in the snapshot transport path.

### Symbolic colors in cells

Cells store `TerminalColor` enum variants (e.g., `DefaultForeground`, `Ansi(3)`), not resolved
RGB. Color resolution happens at render time at the GUI boundary. This means a theme switch
causes all existing buffer content to immediately re-render in the new colors without requiring
a buffer rewrite.

---

## Image Protocols (Task 13)

### Protocol comparison

| Protocol        | Bandwidth                           | Complexity | Adoption                      | Transparency | Animation   |
| --------------- | ----------------------------------- | ---------- | ----------------------------- | ------------ | ----------- |
| Sixel           | Poor (~100% overhead, ASCII bitmap) | Medium     | Broad (legacy)                | No           | No          |
| iTerm2 OSC 1337 | Moderate (~33% base64 overhead)     | Low-Medium | Broad (modern)                | No           | GIF only    |
| Kitty APC `_G`  | Best (shared-mem zero-copy locally) | High       | Kitty/Ghostty/partial WezTerm | Yes          | Frame-based |

### Priority rationale

iTerm2 first (de-facto common denominator for non-Kitty terminals, simplest), Kitty second
(richest feature set, required by tools like yazi), Sixel third (legacy, implemented but lowest
priority).

### Protocol format strings

- Sixel: `ESC P <params> q <sixel data> ESC \`
- iTerm2: `ESC ] 1337 ; File = [args] : <base64 data> BEL`
- Kitty: `ESC _ G <control data> ; <base64 payload> ESC \`

### yazi detection gap

yazi detects terminal image protocol support via environment variables (`$TERM`, `$TERM_PROGRAM`,
`$XDG_SESSION_TYPE`) with a priority order where Kitty Unicode placeholders are tried first and
iTerm2 is tried only for specific known `TERM_PROGRAM` values. Freminal does not currently set
`TERM_PROGRAM` to a yazi-recognized value, nor has an upstream yazi detection PR been merged.
This remains an actionable gap.

---

## DEC Private Modes (Task 20)

### Intentionally omitted

`?1015` (urxvt mouse encoding): The encoding format clashes with DL/SD/window manipulation
sequences. `?1006` (SGR) is the universally preferred replacement. Do not implement.

### Permanently stubbed

`?4` (DECSCLM — smooth scroll): No modern terminal implements this. All rendering is already
smooth at 60+ fps. Left as a no-op stub.

`?2031` (Color Palette Updates) was listed here; it has since been implemented (see "Adaptive
Theming and DECRPM ?2031" below).

---

## vttest Compliance (Task 22)

### Pending-wrap model

Freminal encodes pending-wrap state implicitly: `cursor.pos.x == width` (e.g., `x == 80` in an
80-column terminal). There is no explicit `pending_wrap` boolean flag. All cursor operations that
could interact with this state (CUP, CUF, backspace, CR, LF, RI) must be aware of this encoding.

### Menu classification

Every vttest menu was classified for automation potential:

| Code     | Meaning                                                        |
| -------- | -------------------------------------------------------------- |
| `[A]`    | Fully automatable — deterministic sequences, buffer-verifiable |
| `[I]`    | Input automatable, visual verification needed                  |
| `[V]`    | Visual only                                                    |
| `[SKIP]` | Not relevant (hardware, unimplemented features)                |

**Automatable:** Menus 1 (cursor), 2 (screen), 3 (G0 to G3 charsets), 6 (reports), 7 (VT52),
8 (insert/delete), 9 (VT100 bugs), 10.1 (RIS), 11 (non-VT100 extensions).

**Skipped:** Menu 3 NRC sets other than UK and ISO Latin (not implemented; G0 to G3,
SO/SI and the single shifts are, since Task 147.20), Menu 4 DECDWL/DECDHL (renderer not
implemented), Menu 5 keyboard (requires GUI key input), Menu 9 Bug A (smooth scroll), Menu 9
Bugs C-L (visual-only), Menu 10.2 DECTST (hardware), Menu 11 BCE/mouse/window (not implemented
or requires GUI).

### Bugs fixed during compliance testing

| #   | Description                                           | Root cause                      |
| --- | ----------------------------------------------------- | ------------------------------- |
| 1   | TBC Ps=2 incorrectly clears character tab stop        | Wrong tab-clear variant         |
| 2   | `handle_lf`/`handle_ri` don't clear pending-wrap      | Missing x-clamp                 |
| 4a  | `character_replace` not saved/restored by DECSC/DECRC | Missing field in save           |
| 4b  | `ESC ) B` (designate G1 as US-ASCII) produces Invalid | Unrecognized SCS sequence       |
| 4c  | SI/SO (0x0E/0x0F) not handled as C0 control chars     | Missing C0 dispatch             |
| 5   | Autowrap doesn't respect DECSTBM scroll region        | Scroll check used screen bottom |
| 6   | BS from pending-wrap state lands at wrong column      | Off-by-one in pending-wrap path |
| 7   | VT52 `ESC Y` OOB row clamps col instead of col-only   | Wrong clamping logic            |
| 8   | IRM (Insert/Replace Mode) and LNM not implemented     | Missing mode handlers           |
| 9   | 8-bit C1 controls (S8C1T/S7C1T) not implemented       | Missing parser path             |

---

## Kitty Keyboard Protocol (Task 35)

### Protocol reference

**Sequences received (PTY-to-terminal):**

| Sequence               | Meaning                                                |
| ---------------------- | ------------------------------------------------------ |
| `CSI ? u`              | Query current mode stack top → respond `CSI ? flags u` |
| `CSI > flags u`        | Push flags onto mode stack                             |
| `CSI < number u`       | Pop N entries from mode stack (default 1)              |
| `CSI = flags ; mode u` | Set current flags (mode: 1=replace, 2=OR, 3=AND-NOT)   |

**Flag bitmask:**

| Bit | Dec | Name                              | Implemented                          |
| --- | --- | --------------------------------- | ------------------------------------ |
| 0   | 1   | `DISAMBIGUATE_ESCAPE`             | Yes — encoding active                |
| 1   | 2   | `REPORT_EVENT_TYPES`              | Yes — press/repeat/release           |
| 2   | 4   | `REPORT_ALTERNATE_KEYS`           | Yes — shifted and base-layout keys   |
| 3   | 8   | `REPORT_ALL_KEYS_AS_ESCAPE_CODES` | Yes — encoding active                |
| 4   | 16  | `REPORT_ASSOCIATED_TEXT`          | Yes — IME / multi-char text reported |

The kitty encoding applies whenever any of flags 1, 2 or 8 is set; flags 4 and 16 alone leave the
legacy encoding in force. Task 137 rewrote the encoder; its decisions are in "Keyboard
Conformance: Key Identity and the Encoder (Task 137)".

### Flag 2 — event types (Task 50)

Press is the default. Repeat is emitted when winit reports `repeat: true` on a
key-down. Release is emitted on key-up. Modifier and lock keys are reported, press and
release, only under flag 8, and Enter, Tab and Backspace send no release
without flag 8. Every key event carries a windowing-built record of its
identity (Task 137).

### Flag 4 — alternate (shifted) keys (Task 50)

Alternates follow the code point of a `CSI u` form that is already an escape code because of
another flag: `CSI <key>[:<shifted>[:<base-layout>]] ...`, the unshifted key first. `Shift+a` is
`CSI 97:65;2u`. The shifted key is present only while Shift is held and it differs; the
base-layout key only when it differs from the key (`<key>::<base>` without a shifted key).

### Flag 16 — associated text (Task 50)

IME composition and multi-character key events carry text not reducible to a
single keycode. The associated text is appended after the keycode/modifier
fields separated by `;` and each character separated by `:`, encoded as
decimal Unicode codepoints.

**Key encoding (CSI u format):** `CSI keycode [; modifiers [: event-type]] u`

- `keycode`: Unicode codepoint (always lowercase/unshifted), or PUA code for non-Unicode keys
- `modifiers`: `1 + shift(1) + alt(2) + ctrl(4) + super(8) + hyper(16) + meta(32) + caps(64) + num(128)` — base is 1, not 0
- `event-type`: 1=press (default), 2=repeat, 3=release

**Functional key encoding:** Arrow/Home/End/F1-F12 use legacy `CSI ~ / CSI [letter]` format with
modifiers inserted. Escape uses `CSI 27 u` under flag 1. Enter, Tab and Backspace keep their
legacy bytes unless a modifier is held or flag 8 is set, so `reset` can still be typed after a
program exits without restoring the flags.

### Separate stacks per screen

Main and alternate screens maintain independent keyboard mode stacks. Entering alt screen saves
the main stack and starts fresh; leaving alt screen discards the alternate stack and restores
the main stack.

---

## Tabs and Per-Tab State (Task 36)

Each tab owns an independent `TerminalEmulator`, PTY reader thread, and
`Arc<ArcSwap<TerminalSnapshot>>`. Switching tabs flips which `ArcSwap` the GUI
renders from; inactive tabs continue receiving PTY output and updating their
snapshots. The PTY-processing thread is per-tab, not shared, which preserves
the lock-free architecture (see `agents.md` "Architecture" section) across
tabs.

Tab IDs are `u64` generated by a monotonic counter on the GUI thread. Closing a
tab signals its PTY thread to exit and drops the `ArcSwap` handle.

---

## Keybinding System (Task 37)

All keyboard shortcuts go through `BindingMap` in
`freminal-common/src/keybindings.rs`. Hardcoded keyboard shortcuts outside this
system are forbidden — every shortcut must be discoverable and configurable
through the `[keybindings]` config section and the Settings Modal.

### Convention

Every feature that introduces or modifies a keyboard shortcut must:

1. Add a `KeyAction` variant (with `name()`, `display_label()`, `FromStr`, and
   inclusion in `ALL`).
2. Add a default binding in `BindingMap::default()` via the
   `register_*_bindings()` helpers.
3. Handle the action in `dispatch_binding_action()` in
   `freminal/src/gui/terminal/input.rs` (or at a higher level in
   `gui/mod.rs` for actions requiring full GUI state).
4. Document the default combo in `config_example.toml` under `[keybindings]`.

This convention is mirrored in `agents.md`.

### Menu shortcut labels

Menu items display the bound shortcut using platform-canonical modifier
symbols: `⌘ ⌥ ⇧ ⌃` on macOS, `Ctrl+ Alt+ Shift+` on Linux/Windows. Labels are
looked up from the _current_ `BindingMap` so user customizations are reflected
immediately; defaults are never hardcoded into the menu.

---

## Bell Handling (Task 41)

The bell is raised by the PTY thread via `WindowCommand::Bell` sent over the
PTY→GUI channel. The GUI sets a tab-level bell-pending flag for 200 ms (visible
in the tab bar as a subtle indicator) and optionally emits an audible beep
through the OS. The 200 ms clear interval is arbitrary but chosen to be long
enough to notice and short enough to avoid stale indicators.

The bell intentionally does not use a dedicated thread or timer — the GUI's
existing repaint-after-duration mechanism clears it on the next relevant
frame.

---

## OSC 52 Clipboard Security (Task 43)

OSC 52 allows the terminal application to programmatically set and read the
system clipboard. Clipboard **writes** are accepted by default from the active
pane of the focused window only (`allow_clipboard_write = "active_pane"`,
matching user expectation when piping through tmux or SSH, while a background
program cannot replace what the user pastes next; see "Security Defaults and
Disclosure (Task 148)"). Clipboard **reads** are gated behind
`allow_clipboard_read`, defaulting to `false`.

Untrusted programs running inside the terminal could otherwise exfiltrate
clipboard contents silently. The default-off read gate is the conservative
choice and can be enabled per-profile once profiles exist.

---

## SGR Underline Encoding (Task 47)

Underline style is encoded in `FontDecorationFlags` using three bits to
represent the five kitty/xterm underline styles: none, straight, double,
curly, dotted, dashed. The three bits cover all existing styles with room for
one future variant. The chosen encoding reuses the existing underline flag
bit as a "present" bit plus two additional bits for the style.

The colon-subparameter form (`CSI 4 : 3 m` for curly) is parsed in addition to
the semicolon form for compatibility with xterm and kitty. Underline color is
stored separately on the format run so it can differ from foreground color.

---

## Background Color Erase (BCE) (Task 48, refined by Task 140)

Cells blanked by an erase take the **current** SGR background color, not a
fixed default. The old behavior of writing `default_cell()` was incorrect and
user-visible: `tput clear` with a non-default background produces a one-color
field in other terminals but not in pre-Task-48 Freminal.

Which operations, and which attributes, are decided as follows (Task 140,
2026-11-19):

- **Erased cells take only the background.** ED, EL, ECH, ICH, DCH, the
  column-confined fills used while DECLRMM is enabled (these also cover IL, DL,
  SU, SD and margin-triggered scrolls) and the alternate-screen clear all blank
  with one tag, built by `Buffer::erase_tag()`: the stored background colour of
  the current format and nothing else. No foreground, weight, underline,
  reverse, blink or OSC 8 hyperlink is copied, so an open hyperlink no longer
  leaks into erased cells. The stored background is used as it is, so SGR 7 does
  not swap it (xterm's `cur_background`). With a default background the tag is
  visually default and rows erased with it stay sparse. Background-only is the
  tie-break the project applies when the reference terminals disagree: xterm
  and Ghostty blank with the background only, kitty (`line_apply_cursor`) and
  WezTerm copy the whole pen, and freminal follows xterm and Ghostty, consistent
  with the Task 131 alternate-screen clear. It is a deliberate difference from
  kitty.
- **DCH fills the cells it vacates at the right edge** with the same tag, as
  xterm and kitty do; with a default background the row stays sparse.
- **Whole-row IL, DL, SU, SD and line-feed scrolling fill with default
  attributes, not BCE.** The rows they create are `Row::new` with no format
  (kitty parity), which keeps scrollback rows sparse. Earlier text here, and
  the escape-sequence coverage table, said IL and DL were BCE-aware; that was
  wrong and was corrected in Task 140. Only the DECLRMM column-confined variants
  take the background, because they blank cells inside an existing row rather
  than creating one.
- **The erase methods read the format from `Buffer`**, through `erase_tag()`,
  rather than taking it as a parameter. Task 48's text described the current
  format as an explicit parameter of every erase method, but the code read the
  buffer's current format; one helper that every blanking site uses is what
  keeps the rule above uniform.

---

## DECDWL / DECDHL Line Width (Task 49)

DECDWL (double-width lines) and DECDHL (double-height lines) are modeled as a
`LineWidth` enum on each row: `Normal`, `DoubleWidth`, `DoubleHeightTop`,
`DoubleHeightBottom`. The cursor column is **halved** when on a double-width
line — writing at logical column 40 on a double-width line puts the cursor at
physical column 80. Cursor horizontal movement commands (CUF, CUB) scale by
the line's width.

Both halves of a DECDHL pair are rendered. Each row draws its glyphs scaled to
twice the cell height from the pair's top (the bottom half is shifted up one
cell), so each row shows its own half of the doubled glyph. Underline and
strikethrough are laid out in the same doubled box and clipped to the row
(Task 140). (Earlier text here said only the top half was rendered; that no
longer describes the code.)

---

## Password Detection and OSC 133 Bracketing (Task 51)

Password entry is detected by polling the PTY's termios with `tcgetattr`. When
`ECHO` is cleared, the pane is in password-input mode. A per-pane
`Arc<AtomicBool>` is flipped to suppress recording of `PtyInput` events (so
passwords never land in FREC recordings) and to paint a subtle lock indicator
in the status area.

Polling is used rather than listening for termios changes because POSIX does
not expose a "termios changed" notification. The poll interval is short enough
to catch `sudo` / `ssh` password prompts in practice.

---

## Adaptive Theming and DECRPM ?2031 (Task 52)

Freminal supports three theming modes: **auto**, **light**, **dark**. In auto
mode, the theme follows the OS dark-mode setting at startup and on change
(macOS and GNOME supported; other desktops fall back to the configured
default).

The terminal's **effective colour scheme** (`ColorScheme::{Dark, Light}`) is that mode, or the OS
preference in auto mode. The GUI owns it and pushes it to each pane's PTY thread on the existing
input channel (`InputEvent::ColorSchemeUpdate`, seeded at spawn through `PtyTabInitialState`);
the PTY thread stores it in `TerminalModes`, where RIS does not reset it.

Both halves follow contour's "Dark and Light Mode detection" extension
(<https://contour-terminal.org/vt-extensions/color-palette-update-notifications/>):

- `CSI ? 996 n` is answered in stream order with `CSI ? 997 ; 1 n` (dark) or
  `CSI ? 997 ; 2 n` (light).
- `?2031` is a plain set/reset mode (reset by default and by RIS). While it is set, each actual
  change of the effective scheme sends one unsolicited `CSI ? 997 ; Ps n`; a push of the
  unchanged scheme sends nothing. DECRQM answers 1 (set) or 2 (reset).

An earlier design treated DECSET/DECRST `?2031` as the application choosing light or dark (only
honoured in auto mode) and answered DECRQM with 1-4 from the configured mode. That is not what
the extension defines, and it was replaced.

A palette change that keeps the scheme (one dark theme for another) is not reported: the report
carries only the scheme, so it would tell the application nothing new.

---

## Multi-Window Architecture (Task 53)

Freminal runs a single process with multiple OS windows — **not** one
process per window. This was chosen over a multi-process architecture
because:

1. Shared resources (glyph atlas, shader programs, font cache, theme
   registry) avoid duplicating ~50 MB per window.
2. Clipboard, selection, and drag-drop between windows are trivial inside
   one process.
3. The GUI thread can coalesce repaints across windows and share the single
   egui context per window without inter-process synchronization.

### Split of per-window vs shared

- **Per-window:** window handle, egui context, `ViewState`, tab list, GL
  context, texture for glyph atlas (each window's GL context has its own
  upload).
- **Shared:** glyph atlas source data, font descriptors, theme registry,
  config, keybindings, image cache.

### `.desktop` integration

On X11 and Wayland, the `StartupWMClass` field must match the application ID
set via `winit::WindowAttributes::with_app_id()`. A mismatch causes the
compositor to fail to associate the window with the `.desktop` entry and
breaks icon/taskbar grouping.

---

## Custom Shader Pipeline (Task 55)

User-supplied GLSL fragment shaders post-process the rendered terminal
image. The pipeline is: render terminal to an offscreen FBO → run the
fragment shader sampling the FBO texture → composite to screen. The shader
sees a complete terminal frame; it cannot see individual cells.

### Uniform contract

Every user shader receives:

- `u_terminal: sampler2D` — the rendered terminal texture
- `u_resolution: vec2` — framebuffer size in pixels, which is the window's size
- `u_time: float` — seconds since startup (monotonic)

The FBO is the size of the window, so its 0..1 texture coordinates span the
window. The panes draw into it with the viewport and scissor egui sets for the
screen, which count from the window's corner; a buffer the size of the terminal
area would apply the margin around the panes twice. The composite is clipped to
the terminal area, so a shader cannot paint over the menu bar, the tab bar or
the margin.

The composite is blended over the window, so whatever lies beneath a pane adds
to its opacity. A pane with a background of its own has its surround beneath it,
so below full opacity the surround leaves the cells transparent while a shader
runs. At full opacity nothing is blended twice, and the fill stays: a shader
that outputs transparency then shows the pane's background, not the desktop.

Additional uniforms can be declared by the shader; Freminal ignores uniforms
it does not know about.

### Failure modes

Shader compilation errors fall back to pass-through rendering and surface a
non-fatal error to the user (logged, shown in settings). A broken shader
never crashes the terminal. Hot-reload (`shader.hot_reload = true`) reloads
the shader file on change; compile failure keeps the previous program
active.

---

## Render Loop Optimization (Task 57)

Before Task 57, moving the mouse over the terminal caused two repaints per
event: one from egui's default behavior, one from our cell-change detection.
The root cause was in egui-winit 0.34.1 `src/lib.rs:333-338`, which
unconditionally sets `repaint: true` for `WindowEvent::CursorMoved` regardless
of whether any widget needed redrawing.

### Fix

The `TerminalSnapshot` was extended with three fields that let the GUI decide
whether a mouse move actually changes the displayed output:

- `has_urls: bool` — true if any OSC 8 hyperlink is visible
- `row_offsets: Vec<u32>` — byte offsets into the shaped text per row
- `url_tag_indices: Vec<u32>` — indices of format runs that carry URLs

If `has_urls` is false, mouse movement over the terminal never changes what
is painted, and the repaint is skipped. If `has_urls` is true, the GUI
computes which URL (if any) is under the cursor and only repaints when the
hover target actually changes.

### Rejected render-loop alternatives

- **Fork egui-winit** to remove the unconditional repaint — rejected because
  maintaining a fork of egui is a long-term burden and the upstream behavior
  is intentional (tooltips rely on it).
- **Move rendering to a worker thread** — measured in a spike: no net gain
  because the repaint cost is dominated by egui's layout pass, which cannot
  be threaded. Benchmark table showed equivalent frame times with added
  complexity.
- **Strip `PointerMoved` events before passing to egui** — breaks tooltip
  hover on menu items and settings controls.

---

## Built-in Multiplexer / PaneTree (Task 58)

Freminal ships with built-in horizontal and vertical split panes inside a
tab. This is local-only multiplexing — no detach/reattach, no remote
sessions, no status bar. Remote mux (tmux-style) is deferred.

### Pane tree data model

```rust
enum PaneNode {
    Leaf(Pane),
    Split {
        direction: SplitDirection, // Horizontal or Vertical
        ratio: f32,                // 0.0..1.0, position of the divider
        first: Box<PaneNode>,
        second: Box<PaneNode>,
    },
}

struct Pane {
    id: PaneId,
    emulator_handle: Arc<ArcSwap<TerminalSnapshot>>,
    input_tx: Sender<InputEvent>,
    view_state: ViewState,
    cols: u32,
    rows: u32,
}
```

### Multiplexer design decisions

1. **Local-only.** No remote multiplexing, no detach/reattach. Those are
   separate features that can be added later without changing the pane
   model.
2. **Binary tree, not grid.** A binary split tree matches user mental models
   (tmux / zellij) and covers all practical layouts. A grid layout is harder
   to navigate, less composable, and rare in practice.
3. **Ratio-based dividers, not pixel-based.** Ratios survive window resize
   trivially. Pixel positions would require recomputing on every resize and
   break when a window becomes smaller than the stored positions.
4. **No status bar.** Freminal is a terminal, not a workspace manager. Status
   bars are a separate concern tied to profiles/themes and belong in a
   future task.
5. **Tree on GUI thread, PTY threads unaware.** The pane tree is GUI state.
   Each pane's PTY thread owns a `TerminalEmulator` and has no knowledge of
   neighbors. This preserves the lock-free architecture.
6. **Reuse `spawn_pty_tab`.** Creating a new pane uses the same spawn helper
   as creating a tab, just with explicit initial dimensions. Tabs and panes
   share the same lifecycle plumbing.

### Input routing

- **Keyboard** routes to the active pane based on the tab's `active_pane_id`.
- **Mouse** hit-tests the pane tree: the deepest `Leaf` containing the
  cursor position receives the event. Inactive-pane clicks that would focus
  the pane are converted to pure focus changes (the underlying app receives
  no mouse event), matching the convention in `widget.rs`.

### Zoom model

One pane per tab can be "zoomed" — rendered full-size, other panes hidden.
Zoomed panes retain their size (no PTY resize on zoom); toggling zoom is a
pure rendering decision so programs do not see SIGWINCH storms.

### Rejected multiplexer alternatives

- **Trait-based `Pane` (WezTerm-style).** Dynamic dispatch adds complexity
  and did not pay off in experiments — every production pane is a normal
  terminal pane. Revisit only if image/overlay panes become a real use case.
- **Grid layout.** See design decision 2.
- **Tree on a separate thread.** Would reintroduce lock contention between
  GUI (renders) and tree owner (structure mutations from keyboard commands).
  Keeping the tree GUI-thread-owned matches the single-owner principle of
  the rest of the GUI.

---

## `freminal-windowing` Crate (Tasks 62–66)

eframe was removed. All window management, event loop ownership, and
egui/glutin integration now live in the `freminal-windowing` crate. This
section is the durable charter for that crate — what it owns, what it does
not, and the contracts it exposes.

### Responsibilities

- Own the winit event loop and dispatch events to per-window handlers.
- Own each window's glutin GL context, GL config, and `egui::Context`.
- Provide a trait-based `App` interface that the `freminal` binary
  implements to render and respond to events.
- Manage window creation, destruction, and focus; hand back `WindowId`s for
  the binary to correlate with tabs.

### What it does NOT own

- Terminal state, PTY threads, tab/pane trees, snapshots, or any
  freminal-specific semantics. The binary owns all of this.
- Fonts, glyph atlases, shader programs. The binary's renderer loads and
  manages these per-window via the `App` trait.
- Keybindings, input dispatch, or any high-level input routing. The
  `App::handle_event()` receives raw winit events.

### Public API sketch

```rust
pub trait App {
    fn handle_event(&mut self, window: WindowId, event: WindowEvent, ctx: &Context);
    fn render(&mut self, window: WindowId, ctx: &Context);
    fn on_window_close(&mut self, window: WindowId);
}

pub struct WindowConfig {
    pub title: String,
    pub size: (u32, u32),
    pub position: Option<(i32, i32)>,
    pub transparent: bool,
    pub app_id: String,
}

pub struct WindowHandle { /* opaque */ }

impl WindowHandle {
    pub fn create_window(&self, cfg: WindowConfig) -> WindowId;
    pub fn close_window(&self, id: WindowId);
    pub fn request_repaint(&self, id: WindowId);
    pub fn focus(&self, id: WindowId);
}

pub fn run(app: impl App + 'static) -> !;
```

### Dependency version floor

| Crate             | Min version |
| ----------------- | ----------- |
| winit             | 0.30        |
| glutin            | 0.32        |
| egui              | 0.34        |
| raw-window-handle | 0.6         |

### freminal-windowing design decisions

1. **Separate crate, not a module.** Isolation lets the binary depend on a
   stable windowing surface while the winit/glutin versions churn below.
2. **winit 0.30 `ApplicationHandler` trait.** Matches upstream winit
   direction. The event loop is owned by winit and we implement
   `ApplicationHandler` rather than running a custom poll loop.
3. **One `egui::Context` per window, not shared.** eframe's shared context
   caused repaint storms across windows (typing in one window triggered
   repaints in all). A per-window context is independent and reflects the
   reality that each window has its own egui widget tree.
4. **GL context per window.** Simpler than a shared context with per-window
   FBOs and avoids platform-specific shared-context bugs. The glyph atlas
   is re-uploaded per window (small cost; atlases are ~1–4 MB).
5. **No root window — all peers.** No window is privileged. Closing any
   window does not close others; closing the last one exits the app. eframe
   had a "main window" concept that broke when the first window closed.
6. **Render order per window:** egui chrome pass first (it sets up GL
   state), then the terminal GL pass draws over it using the egui
   `PaintCallback` mechanism.
7. **EventLoopProxy for PTY→GUI wakeups.** PTY threads signal new output
   via `winit::EventLoopProxy::send_event()`. This was chosen over a
   channel + `ControlFlow::Poll` loop because the proxy directly wakes the
   event loop from sleep without busy-polling.
8. **Wayland present sync.** Each window calls
   `pre_present_notify()` before `swap_buffers()` on Wayland to let the
   compositor schedule the next frame correctly. Skipping this causes frame
   pacing glitches on sway/Hyprland.

### Frame pacing and idle optimization (Task 65)

When no window has dirty state, the event loop uses `ControlFlow::WaitUntil`
targeting the next scheduled repaint (cursor blink, animation, or far
future). Dirty windows use `ControlFlow::Poll`. The "clean frame" check asks
each window whether it needs to redraw; if none do, the frame is skipped
entirely — no GL commands issued, no swap, no CPU beyond the wake.

### Known diagnostic: initial-spawn truncation (Task 67)

Early child windows were created with default 100×100 dimensions before the
compositor delivered a proper size, causing the terminal to compute a tiny
cell grid and then CUP-reflow when the real size arrived. The fix delays
PTY spawn until the first `Resized` event with non-default dimensions.

### Frames withheld from hidden windows (Task 157)

On Wayland, winit delivers `RedrawRequested` only after the compositor's frame callback,
and a hidden surface (minimised, on another workspace) gets none. User events and
`about_to_wait` keep running; only the frame is lost. Everything `App::update` did for
the child then stalled until the window was shown: XTWINOPS / title / OSC 52 / OSC 99
replies, command-finished notifications, closing a dead pane's tab or window. X11 and
macOS keep delivering redraws; Windows is compile-checked only.

- **Detection is a windowing fact, not GUI policy.** A per-window `FrameWatchdog` arms on
  every redraw request and clears on every frame. If 50 ms pass with no frame, the loop
  calls `App::on_frame_withheld` (default: nothing), at most once per interval per window,
  and only while repaint requests keep arriving. It is platform-agnostic: a platform that
  delivers frames never reaches it.
- **The windowing layer reports live facts the app cannot read without a frame:** focus
  and minimised state on `WindowGeometry` (named enums, `Unknown` where the platform cannot
  tell, Wayland's minimised state included). `WindowHandle::request_close` closes through
  `App::on_close_requested`, as an OS close does, so guards and auto-save run.
- **The window-command drain is egui-free.** It reads a `ViewportFacts` value (read once per frame,
  remembered for frameless passes) and appends `ViewportEffect`s instead of touching egui. In a
  frame the effects are applied at once. Outside a frame the replies and GUI-state writes happen
  immediately, and the effects queue (bounded) for the next frame, ahead of that frame's own, in
  arrival order. A query after a queued effect sees the pre-effect state, as one inside a frame
  already does (egui applies viewport commands after the pass). Calling egui outside a pass was
  rejected: it relies on undocumented egui behaviour. Stopping a pane's drain at its first command
  that needs egui was rejected too: shells set the title at every prompt, so most replies would have
  stayed stuck. A window that has never had a frame has no facts to answer from (a reply would
  invent a window of size zero), so its commands stay queued for its first frame; the rest of a
  frameless pass still runs.
- **What a window that is not shown cannot wait for is applied at once.** The last title
  a frameless drain produced is set on the OS window through the windowing layer
  (`WindowHandle::set_title`) as well as queued, so egui's own record is brought in line by
  the next frame, and it is folded into the remembered facts so a later `ReportTitle` sees
  it (only the title: every other fact can only be read by a frame). A request for the
  user's attention (the bell) is made at once through
  `WindowHandle::request_user_attention` and is not queued, since attention asked for
  when the window is finally shown is pointless. The frameless pass reaches the window
  through a small `FramelessHost` trait (repaint wakes, title, attention, close),
  implemented by `WindowHandle` and by a recording fake in tests.
- **A frameless pass never requests a repaint of its own window.** For a withheld window
  that would only re-arm the watchdog and spin the hook every interval. One exception,
  which the pass does not control: raising the window for an activated OSC 99
  notification of this window, done by the hook before the pass, is one-shot and
  user-initiated. A change that needs a frame is recorded in the window's `FollowUpFrame`;
  the first real frame after the window is shown re-samples the tab bar and the OSC 99
  state itself, so that follow-up request is a belt-and-braces extra frame, not what
  delivers the change.
- **Hidden-pane sizing waits for a frame**, except that finished or timed-out in-flight
  resizes are released, because the resize batch is shared by every window.
- **Hot-path note.** Making the drain take an immutable facts reference let LLVM hoist the
  reply arithmetic ahead of the drain loop, running it for every pane on every frame even
  with an empty channel. The drain returns early on an empty channel. Measure such a
  change by instructions as well as time: a few-hundred-nanosecond benchmark moves with
  code layout, and only the instruction profile showed the real cause.

---

## FREC v2 Recording Rationale (Task 59)

See `FREC_FORMAT.md` for the full format specification. The design decisions
below capture _why_ the format is shaped this way.

1. **No playback in Freminal itself.** Playback of multi-window, multi-pane
   sessions requires re-creating the full topology, re-spawning PTYs,
   running a second virtual time source, and handling input events that
   should or should not be replayed. The complexity outweighs the value for
   a terminal. Recording remains valuable for diagnostics and session
   analysis — external tools (and `sequence_decoder.py`) can analyze and
   partially replay if needed.
2. **No feature flag.** Recording code is always compiled. `--recording-path`
   is a runtime activation. A feature gate added build-matrix complexity
   for no real benefit — recording is cheap when inactive (a single pointer
   check on the hot path).
3. **No FREC v1 backward compatibility.** The format had one real user
   (developer-only). A clean break was cheaper than a forever-supported
   translator.
4. **Single writer thread with bounded channel.** All events funnel through
   one `BufWriter<File>` to guarantee ordering and avoid multi-writer
   synchronization. PTY threads, GUI thread, and input thread all send to
   the channel; the writer drains it.
5. **Mouse moves are not debounced.** The plan was to coalesce `MouseMove` to
   ~10 Hz. That was never built: every move is written, and `coalesced_count`
   is always 1.
6. **Seek index retained despite no playback.** External tooling benefits
   enormously from random access — analyzing a long recording for a
   specific timestamp or topology event would otherwise require a full
   scan. The index is cheap to produce at finalization.
7. **The layout is recorded as a result, not as actions.** The event types this
   version defined for single changes were never written. See "Recording Layout
   Changes (Task 259)".
8. **`winit::window::WindowId` not serialized.** The opaque type is not
   serializable and could change representation across winit versions. A
   monotonic `u32` assigned per recording is stable and small.

---

## Saved Layouts Rationale (Task 61)

See `LAYOUT_FORMAT.md` for the full format specification. The design
decisions below capture _why_ the format is shaped this way.

1. **TOML over JSON.** Consistent with the existing config format. TOML's
   nesting limitations are overcome by the flat node list with parent
   references — more readable than deeply nested inline tables and lets
   the user define nodes in any order.
2. **Flat node list with parent refs for the pane tree.** The two
   alternatives — deeply nested inline tables or a custom DSL — were both
   worse for hand editing. The flat form is how many config systems handle
   trees and each node is self-contained.
3. **Variables for project-independence.** Without variables, layouts
   hardcode paths and become project-specific. `$1` positional args follow
   shell scripting convention; `${name}` and `$ENV{...}` cover the rest.
4. **Save captures topology + geometry + CWD, not running programs.** We
   cannot reliably restart arbitrary programs. Saving CWDs + geometry
   covers 90% of the restore value. Detected foreground processes are
   written as comments, not auto-run commands, to avoid surprising
   behavior.
5. **Subsumes Task 56 entirely.** The previously planned flat
   `[startup.tabs]` design is a strict subset of the layout system. The
   `[startup]` config section is unified under layouts.
6. **Window geometry is best-effort.** Position is stored unconditionally
   (portable file) and restoration degrades silently on Wayland. As Wayland
   adds positioning protocols, Freminal can adopt them without format
   changes.
7. **Multi-window format with single-window shorthand.** `[[windows]]` is
   required for multi-window layouts, optional for single-window ones, so
   simple layouts stay simple.

---

## UI Polish Decisions (Task 69)

1. **ASCII close buttons over Unicode glyphs.** Unicode symbols like ✕
   (U+2715) are not guaranteed to be in egui's default font on all
   platforms and render as squares on systems with limited font coverage.
   A plain `"X"` or egui's built-in close icon is universally reliable.
   Visual polish is not worth broken rendering.
   _Superseded by Task 112: chrome glyphs come from `ChromeIcon` in the
   bundled font; see "UI Chrome Styling and Bundled Assets"._
2. **Per-pane search overlay ID.** The scrollback-search overlay uses
   `egui::Id::new(("search_overlay", pane_id))` so each pane has
   independent search state and positioning. A shared Area ID caused egui
   to treat all panes' search bars as the same widget.
3. **Settings as independent OS window.** An in-window modal (a) blocks
   interaction with the terminal behind it, (b) cannot be moved to a
   second monitor, (c) is coupled to the parent window's lifecycle. A
   standalone window solves all three and follows the peer-window model
   established in Task 64.
4. **Platform-native modifier symbols in menus.** Users expect `⌘` on
   macOS and `Ctrl` on Linux/Windows. Menu labels reflect the _current_
   binding (not hardcoded defaults) so user customizations are always
   visible.

---

## Platform Performance Principles (Task 68)

1. **Diagnose first, fix second.** Performance issues on unfamiliar
   platforms (Windows launch spike, macOS idle CPU) are dangerous to fix
   by guessing. Profiling data must precede code changes. The task's
   subtask ordering enforced this: measure with platform-appropriate tools
   (Instruments on macOS, ETW/superluminal on Windows) before intervening.
2. **Target numbers for idle CPU/GPU:**

   | Scenario              | Linux                  | macOS | Windows |
   | --------------------- | ---------------------- | ----- | ------- |
   | Steady cursor, idle   | ~0%                    | ~0%   | ~0%     |
   | Blinking cursor, idle | ~0.1%                  | ~0.1% | ~0.1%   |
   | Active PTY output     | Proportional to output |       |         |

   Any platform exceeding 1% CPU at steady idle is a correctness bug.

---

## Shell Integration Architecture (Task 72.8b / 72.8c)

### Why Ghostty-style spawn-time injection (not PTY-side scripting, not on-system install)

freminal provides command-aware features (gutters, navigation, notifications,
command-block fold/collapse) by parsing OSC 133 (FTCS) prompt/command
markers emitted by the user's shell. To do this reliably, freminal needs
those markers to actually be emitted — which means the shell must source
some integration script before drawing its first prompt.

Three options were considered:

1. **User manually sources a script in their rc file.** Standard practice for
   bash/zsh users. Rejected because:
   - Users must take action; if they don't, command-aware features silently
     don't work.
   - Re-launching freminal from inside another terminal (or freminal-in-
     freminal) doesn't help — the user's rc was loaded once at session
     start; the injection happens at that moment, not at PTY spawn.

2. **PTY-side injection: write the script bytes to the master side of the
   PTY after the shell starts.** Investigated empirically (validation in
   `/tmp/nix-shell.noQLDq/opencode/freminal-shell-injection/` on
   2026-05-18). **Rejected because it is fundamentally visible** to the
   user. Both bash and zsh echo all stdin via their line editor; heredoc
   blocks render their body verbatim before evaluation. Bracketed-paste
   wrapping makes it worse (reverse-video flash of the pasted code).
   There is no way to inject through the PTY's input side that doesn't
   show on screen.

3. **Ghostty-style spawn-time env injection.** freminal sets shell-specific
   env vars (`ENV` for bash, `ZDOTDIR` for zsh, `XDG_DATA_DIRS` for
   fish) on the child process before spawn. The shell's standard
   startup-file discovery finds our scripts and sources them silently
   alongside the user's normal rc files. **This is the architecture
   adopted in 72.8b.**

The empirical confirmation that Ghostty does exactly this and that the
result is invisible to the user came from reading their source
documentation ([Ghostty Shell Integration](https://ghostty.org/docs/features/shell-integration)
and `src/shell-integration/README.md`, retrieved 2026-05-18). iTerm2 3.5+
has the same feature ("Load shell integration automatically"); WezTerm
distributes `wezterm.sh` via `/etc/profile.d/` on packaged installs and
relies on users sourcing it manually otherwise — a less ambitious model
than Ghostty's.

### The OSC 133 marker convention (`aid=freminal-<pid>`)

freminal parses OSC 133 as the
[semantic prompts proposal](https://gitlab.freedesktop.org/Per_Bothner/specifications/-/blob/master/proposals/semantic-prompts.md)
defines it, so a marker means the same thing whoever sent it: `A` (with
`k=i|s|c|r`), `N`, `B`, `I`, `C`, `D` with a status or `err=`, `P`, `L`, and
kitty's `k`. The proposal's `aid=<id>` option names the command a marker
belongs to, and freminal's own shell scripts use it:

```text
OSC 133 ; A ; aid=freminal-12345 ST
OSC 133 ; B ; aid=freminal-12345 ST
OSC 133 ; C ; aid=freminal-12345 ST
OSC 133 ; D ; 0 ; aid=freminal-12345 ST
```

The identifier is `freminal-<pid>`, the shell's PID, with no per-command
counter. The `freminal-` prefix is how the parser recognises a marker as
freminal's own (`parse_ftcs_params` and `MarkerKey` in
`freminal-common/src/buffer_states/ftcs.rs`). The earlier scheme tagged every
marker `freminal=1;fid=<pid>-<counter>` and dropped everything else. It was
replaced because it used two options no other tool knows and a per-command
counter the shells had to maintain, while the proposal already provides an
identifier. A counter is not needed: a `D` closes the innermost open block
with its `aid` (below), so one identifier per shell session is enough. The
scripts build their markers in `__freminal_mark_prompt_start` and the
`__FREMINAL_MARK_A` / `__FREMINAL_MARK_B` strings. The bash and zsh scripts also strip a prompt wrap
left by the old form: the load guard returns early on a re-source, so this only
matters for a new shell that inherits an exported `PS1`/`PROMPT` still holding
the old wrap (for example `exec bash` from a shell started by an older
freminal).

**The old form is a foreign marker.** v0.13.4 still accepted `freminal=1` with
`fid=<id>` as freminal's own, so that a shell already running the previous
scripts kept working across that one upgrade. Since v0.14.0 the two options are
ignored like any unknown one: without an `aid=` the marker still builds command
blocks, but as a foreign one with no identifier, so it does not turn the latch
on and is ignored once a current marker has. The scripts still strip an old wrap from an inherited
prompt: that cleans up the user's prompt text and does not depend on what the
parser accepts.

An `aid` is capped at 128 bytes (`MAX_FTCS_AID_LEN`) because every command
block stores it, and program-supplied text must be bounded; an over-cap or
non-UTF-8 `aid` drops the marker.

Blocks are keyed by an origin (`Freminal` or `Foreign`) plus the `aid`, and
the buffer API takes that key (`Buffer::start_command_block` and
`finish_command_block` with a `MarkerKey`). The rules the handler applies
(`handle_osc_ftcs` in `terminal_handler/osc.rs`), all decided by the
maintainer on 2026-12-21:

- A primary prompt (`A` or `N` with no `k`, or `k=i`) opens a block. A `k=s`,
  `k=c` or `k=r` prompt never does. The proposal and kitty's shell-developer
  notes use `k=s` for secondary prompts, so counting them would give one
  command several blocks.
- A repeated `A` before `C`, a repeated `C` and a `D` that names nothing open
  are no-ops. zsh redraws its prompt, and the repeated `A` used to make a
  duplicate block.
- A `D` closes the innermost open block with its key and every block opened
  after it; the nested ones get no exit code. This is the rule of the DomTerm
  reference implementation the proposal was written from. A foreign `D` with
  no `aid` closes the innermost open foreign block. A ruling of 2026-12-21
  extends this to a foreign `B`, `I` or `C` with no `aid`: it acts on the
  innermost open foreign block, whatever its `aid`, and a `C` records that
  block's key as the running command. With an `aid`, and for freminal's own
  markers, the key must match exactly.
- An `A` or `N` after `C` with no `D` closes that block with no exit code.
  kitty's notes make `D` optional, and shells that never send one would
  otherwise leave every block open.
- `err=` on a `D` follows the semantic-prompts proposal, and supersedes the
  earlier rule (a number is the exit code, an empty value is success, anything
  else gives no code), which misread the proposal. With `err=` present, an
  empty value is success and any non-empty value, `0` and non-numeric text
  included, is a failure; it overrides the number after `D`. A numeric value is
  shown as the exit code (`err=0` is a failure with code 0); a non-numeric one
  is a failure with no number. The block records this as a `FinishVerdict`
  beside `exit_code`, which stays "the number to show", and its status is
  `FailedWithoutCode` when there is no number. Without `err=`, the number after
  `D` decides: `0` is success, another number a failure, and a missing or
  non-numeric one gives no code and an unknown status.
- `N` and `I` are recognised. `L` does the proposal's fresh-line from any
  emitter (CR then LF, unless the cursor is already where a CR would put it
  and no wrap is pending). `A` and `N` deliberately do not, though the proposal
  says they should: kitty, foot, Konsole and Contour do none either, and a line
  break the shell did not print would change what it drew (zsh and fish already
  print their own omitted-newline mark). A shell that wants one sends `L` first;
  freminal's own scripts do not. Maintainer ruling, 2026-12-24 (Task 237).
- Program status (OSC 7501) counts a primary `A` or `N` as a prompt start.
- **Click options on `A` and `N`.** `cl=<value>` (the proposal) asks for cursor
  keys, `click_events=1|2` (kitty) asks for an SGR click press, and
  `click_events` wins when both are present. An `A` or `N` carrying neither asks
  for nothing: only prompts that ask are clickable, a deliberate difference from
  kitty, which moves the cursor for every marked prompt, so a REPL that uses
  OSC 133 and maps arrows to history is never sent keys it did not invite. Every
  `cl=` value is treated as `line`, as the proposal allows; `move-keys=` and
  `special_key=` are ignored. A freminal-private `freminal_move_keys=1`, last on
  the marker, is honoured only on a freminal-marked `A`/`N` that also carries
  `cl=`: the click then sends `CSI 64976 u` / `CSI 64977 u` (U+FDD0/U+FDD1,
  Unicode noncharacters, so no layout or key encoding produces them) as raw
  7-bit bytes whatever DECCKM, the kitty flags or S8C1T say, because freminal's
  scripts bind those exact bytes to move-only cursor actions. A click therefore
  never runs the user's own Left/Right bindings (an autosuggestion accept). It
  is ignored with `click_events` and on foreign markers, so third-party prompts
  that ask with `cl=` keep the spec's arrows. freminal's scripts send
  `cl=line;freminal_move_keys=1` in bash, zsh and fish 3.1-4.0.x,
  `click_events=1` in fish 4.1+, and `cl=line` in older fish (fish before 3.1
  installs its default bindings after `vendor_conf.d` and erases ours).
  Residuals:
  - Foreign `cl=` prompts and fish below 3.1 keep arrows.
  - Removing the script's bindings makes a click type stray characters.
  - bash writes the option into `PS1` as a reference to an unexported variable,
    so a child bash that inherits the exported `PS1` without the script asks for
    arrows (with `promptvars` off the text is an unknown option, with the same
    result). zsh's `PROMPT` is rarely exported and `PROMPT_SUBST` is off by
    default, so its marker is literal: a child zsh that inherits an exported
    `PROMPT` without the script gets stray characters on a click.
  - A click over an autosuggestion moves the cursor to the end of the input
    (the suggestion text is part of the snapshot's line, but is not accepted),
    and the shell may beep.
  - zsh without `setopt COMBINING_CHARS` draws a combining mark as
    `<0301>`-style markup, so the line is wider on screen than freminal's grid
    shows and a click after one lands too far right.
  - Arrow keys (third-party prompts, older fish) are counted one per glyph, an
    approximation: the real unit of that shell's line editor is unknown.
  - A ZWJ sequence takes bash and zsh with `COMBINING_CHARS` more than one key:
    measured on bash 5.3 and zsh 5.9, a man, a zero width joiner and a woman
    takes two Left presses to cross (the editors move the woman, then the man
    with the joiner; measured from the end of `a`, the sequence and `b`, three
    presses reach before the sequence), where freminal counts one glyph. A click after such a sequence
    lands one key off in those shells. Combining marks (`e` plus an accent) are
    one key in both.

  The private pair's contract is "one key moves one glyph" (a grapheme cluster),
  the unit the GUI counts for arrows as well. bash's readline and zsh with
  `COMBINING_CHARS` move a base character with its combining marks as one unit
  already, so the pair is bound to their own `backward-char` / `forward-char`
  (`.backward-char` / `.forward-char` in zsh). fish has no move by cluster
  (`backward-char-passive` and `forward-char-passive`, fish 4.0 only, move by
  code point), so the script binds the pair to its own functions that step over
  the first or last `\X` match of the text beside the cursor.

  The request is kept per prompt on the PTY thread (`PromptClickTarget`,
  replaced by each `A`/`N`, set up with the `B` position, cleared by `C`, `D`
  and RIS) for the emitter whose markers act in the pane, and published in the
  snapshot; the GUI decides and sends the bytes.
  `[shell_integration] click_to_move_cursor = false` (the default is `true`)
  turns it off for every emitter. freminal does not copy kitty's one-second bell mute; it clamps the
  click to the input, which a right prompt defeats (`FUTURE_PLANS.md` B.71).

OSC 7 also accepts `kitty-shell-cwd://`, the scheme kitty's shell integration
uses, with the path taken verbatim and the same host, absolute-path, control
character and Windows rules as `file://`.

`[shell_integration] set_term_program` gates both `TERM_PROGRAM` and the
shell injection, because the two are coupled: a user who opts out of one
is opting out of freminal's shell hooks.

### Input-reporting reset on command end (Task 170)

A program that turned on mouse tracking, focus reporting or an extended
keyboard protocol and then died without cleaning up (an `ssh` drop under a
TUI, a crash, `cat` of a file containing the sequences) leaves the terminal
reporting mouse, focus, resize and key events into whatever reads the PTY
next, usually the shell prompt. freminal fixes this in two places, and
only those two.

**Reset on any OSC 133 close.** A `D` that closes an open command block
(`finish_command_block` returned a block), or an `A` or `N` that closes the
previous command's block because the shell never sent a `D`, means the shell
is at its prompt again, so whatever ran under it is over. It does not matter
whether the marker was freminal's own or another tool's: the reset applies to
whichever markers the pane is currently accepting (see the latch under "Why we
do NOT attempt to detect and disable other FTCS emitters"). Kitty's notes make
`D` optional, so a shell that never sends one would otherwise never reset.
`TerminalState::sync_mode_flags` then runs one named operation,
`InputReportingReset`, when the capability
`HostCapabilities::command_end_mode_reset` is `Enabled`. The operation has
two halves that always run together, because the state lives in two owners:
the handler (modifyOtherKeys, `?7727`, `?2048`, both kitty stacks) and
`TerminalState`'s `TerminalModes` (mouse tracking and encoding, `?1004`).
A `D` that matches no open block (the first prompt, or a repeated `D`) resets
nothing. Eviction prunes an open block whose prompt row left the scrollback, so a
`D` also counts as closing when it ends the command the shell started running
(remembered from that command's `C`); otherwise a command whose output outgrew
the scrollback would skip the reset. The hook runs at every tmux passthrough depth,
as the rest of `sync_mode_flags` does, and writes nothing back to the application.
Trust: the `aid` does not authenticate, and a forged `D` can only move modes toward
their defaults, which any program can already do with `?1000l`; that bound is why a
tagged and an untagged close may both reset.

**A "Reset Terminal" action.** `KeyAction::ResetTerminal` (default
`Ctrl+Shift+Delete`, also in the Edit menu) sends `InputEvent::ResetTerminal`;
the PTY consumer feeds `CAN CAN ESC < ESC c` through `handle_incoming_data`,
so it is exactly RIS, with no second reset path (with shell integration active the open prompt
is then put back: "Reset Terminal Puts the Open Prompt Back"). The prefix leaves whatever
state the dead program left the parser in without acting on it: CAN cancels
an open OSC, DCS or APC with nothing dispatched (a bare ESC would dispatch a
truncated OSC 52 or DECRQSS), the second CAN finishes a VT52 `ESC Y` cursor
address, and `ESC <` leaves VT52 mode, where `ESC c` is not a reset. It is ignored for a pane whose child
has ended, because RIS would erase the notice saying how the child ended and
that pane's modes are already treated as off.

**Why this set.** The set is mouse tracking and encoding, focus reporting
`?1004`, both kitty keyboard stacks, modifyOtherKeys, in-band resize
`?2048` and the application escape key `?7727`: the modes whose stale state
produces unsolicited input or changes how every key is encoded. Bracketed
paste, DECCKM, keypad mode, DECBKM and alternate scroll are left alone: a
shell sets bracketed paste and DECCKM itself and its line editor expects
them on (zsh emits `smkx` after its prompt hook), and none of the five
produces unsolicited input. The same named set drives the held-pane gate in
the GUI (a pane whose child has ended encodes with no kitty flags,
modifyOtherKeys 0, `?7727` off and no mouse tracking), so what the reset
turns off and what a held pane ignores cannot drift apart.

**Peer survey (2026-12-13).** WezTerm, Ghostty and kitty reset no modes on
any shell marker, and their bundled shell integrations emit no reset at the
prompt. Ghostty and kitty closed the same bug as expected behaviour and
point to a reset keybind (kitty's default is `ctrl+shift+delete`); kitty's
`ssh` kitten saves and restores modes around `ssh`. None of them resets
bracketed paste, DECBKM or alternate scroll short of a full reset. The
reset on `D` therefore goes beyond the peers, which is why it is a user option,
`[shell_integration] reset_input_modes_on_command_end` (default on; off
keeps every mode until the program that set it clears it). It is separate
from `set_term_program` and applies to running panes immediately.

**Not taken.** The maintainer chose these two over a prompt-hook reset
emitted by the shell scripts and over tracking the PTY's foreground process
group (the reset keys on the block closure the emulator already tracks, so neither
adds a new signal). Saving and restoring modes around `ssh` belongs to the
SSH integration task (Task 86).

### Why freminal owns the on-disk script files

The scripts live on disk at runtime (see "File layout" below). They are
shipped as `include_bytes!()` constants in the binary so the install does
not depend on packaging shipping the scripts as separate files.

**freminal owns the on-disk files. User edits are not preserved.** On
every launch, `sync_to_disk` (in `freminal/src/shell_integration.rs`)
compares the on-disk content of each script against the embedded bytes
and overwrites any file that differs.

Rationale: the scripts are tightly coupled to freminal's parser. A
user-modified script may emit markers in an incompatible format,
producing parser errors that the user cannot easily debug. Treating the
scripts as a managed resource (like a vendored binary) keeps the
parser/script contract closed and testable. Users who genuinely need to
customise the integration are expected to fork freminal and modify the
embedded scripts.

The Settings Modal does NOT expose a manual sync trigger or path-copy
button. The auto-sync runs on every launch silently. This was a
deliberate UI simplification: removing the buttons removed the
`SettingsAction::ReinstallShellScripts` and `CopyShellIntegrationPath`
variants and the corresponding `pending_shell_action` field on
`SettingsModal`.

### Version-marker hygiene (developer-facing, not runtime-load-bearing)

Each shipped script starts with a `# freminal-shell-integration v<N>`
comment (or `<!-- ... -->` for README.md). A single Rust constant
`FREMINAL_SHELL_INTEGRATION_VERSION: u32` lives in `shell_integration.rs`.
A `cargo test` invariant asserts that the marker line in every shipped
script agrees with the constant. It does not detect an edited script whose
marker and constant were both left unchanged, so bumping the version after
editing a script is a discipline, not a CI gate.

The runtime install path (`sync_to_disk`) does NOT read the version
marker. It compares bytes directly. The version is purely a development-
discipline marker — it gives us a stable, greppable identifier for
support diagnostics ("what version of the integration is this user
running?") and ensures the team cannot ship asymmetric script/parser
changes.

### File layout on disk

```text
$FREMINAL_RESOURCES_DIR/shell-integration/    (or user fallback)
├── bash/
│   └── freminal-init.bash       — sourced via $ENV (login) or --rcfile (non-login)
├── zsh/
│   ├── .zshenv                  — read by zsh when $ZDOTDIR points here
│   └── freminal-integration     — sourced from .zshenv after user's rc
├── fish/
│   └── vendor_conf.d/
│       └── freminal.fish        — auto-loaded via $XDG_DATA_DIRS
└── README.md
```

The bash, zsh, and fish entries use the shell-specific subdirectory
structures required by each shell's standard startup-file discovery:

- **bash** has two launch kinds. The rule is that integration on starts the
  same kind of shell, reading the same startup files, as integration off:
  the Unix default program is started by `portable_pty` as a login shell,
  an explicit shell as a non-login one.
  - **Login** (Unix default program): `[shell, "--posix", "--login"]` with
    `ENV` pointing at `freminal-init.bash`. An interactive bash in POSIX mode
    reads only `$ENV` and none of its own startup files, so the script is the
    only way in. It runs `set +o posix`, restores the user's `ENV`, then reads
    the login files itself: `/etc/profile`, then the first of
    `~/.bash_profile`, `~/.bash_login` and `~/.profile` that exists.
  - **Known limitation.** The login launch needs POSIX mode to read `$ENV`, and
    bash does not import exported functions whose names are not identifiers
    (`my-func`) in POSIX mode, so they are missing from that bash; shells
    started from it import them. The integration started bash with `--posix`
    before the login launch existed, so this is not new.
  - **Which program decides the kind.** The shell kind is decided from the
    program `portable_pty` will run, not from freminal's own `SHELL`: an
    explicit shell as given, otherwise `CommandBuilder::get_shell()` on a copy
    of the builder with the pane's `env` applied, on every platform (Unix: the
    `SHELL` if executable, else the password database; Windows: `ComSpec`,
    which is `cmd.exe` and none of the recognised shells, so a Windows default
    program is never injected and never replaced).
  - **Non-login** (an explicit shell; on Windows a bash is always an explicit
    one): the script is
    passed as `--rcfile` and `ENV` is left alone. Bash reads its compiled-in
    system bashrc itself before the rcfile; that path differs per distribution
    and cannot be discovered from outside, which is why the script does not
    try to read it. The script reads `~/.bashrc`.
  - **`ENV` restore.** Left exported, `ENV` would make every interactive `sh`
    or `bash --posix` in the session run the integration again and would lose
    the user's own value. The user's value travels in `__FREMINAL_BASH_ENV`
    (set, possibly empty, when the user had one) and
    `__FREMINAL_BASH_RESTORE_ENV=1` asks the script to put it back; neither
    sentinel is left in the environment. The spawn code re-asserts them after
    the per-pane environment is applied, so a pane `env` naming `ENV` or
    `TERM_PROGRAM` cannot stop the startup files from loading.
  - **Order and errors.** The startup files are read before the `TERM_PROGRAM`
    guard, because they are the shell's own startup rather than part of the
    integration. Their errors and prompts are not silenced: after
    `set +o posix` a failing `.` does not abort the script, so the hook
    install is not at risk.
- **zsh** treats `$ZDOTDIR` as a directory and looks for `.zshenv`,
  `.zshrc`, etc. inside it. Our `.zshenv` (written independently; the
  same restore-then-chain sequence Ghostty and kitty use) restores the
  user's original `$ZDOTDIR` from `$__FREMINAL_ZSH_ZDOTDIR` (a sentinel
  env var we set before spawn), sources the user's real `.zshenv`, then
  sources our `freminal-integration` script. zsh's `${+name}` test
  distinguishes "user had `$ZDOTDIR` set even if empty" from "user did
  not have `$ZDOTDIR` set at all".
- **fish** auto-loads files matching `<XDG_DATA_DIR>/fish/vendor_conf.d/*.fish`
  on startup. We prepend our resources dir to `$XDG_DATA_DIRS`, and fish
  finds `freminal.fish` via standard discovery. Because `XDG_DATA_DIRS` is
  an ordinary variable that every child of fish would inherit, the script
  puts the user's value back (or erases the variable when there was none),
  using the sentinels `__FREMINAL_FISH_DATA_DIR` and
  `__FREMINAL_FISH_XDG_DATA_DIRS`; if an earlier snippet changed the
  variable, only freminal's entry is removed. A nested fish therefore loads
  no integration, as nested bash and zsh do not. For both zsh and fish a
  `ZDOTDIR` or `XDG_DATA_DIRS` in a pane's `env` is the user's value.
  zsh cannot honour a `ZDOTDIR` set by the global zshenv: zsh reads that
  file first, while `ZDOTDIR` is still ours, and has no other hook.

### Search order for the resources dir

At runtime, `freminal_common::config::shell_integration_dir()` returns
the first existing directory among:

1. `$FREMINAL_RESOURCES_DIR/shell-integration/` (packaging override —
   intended for distros that ship our scripts in a system location like
   `/usr/share/freminal/shell-integration/`).
2. Entries in `$XDG_DATA_DIRS` containing `freminal/shell-integration/`
   (alternate system-wide install path on Linux).
3. `~/.config/freminal/shell-integration/` (user-local fallback,
   populated by `sync_to_disk` on launch).

The fallback location is the only one freminal itself writes to.
Packaging overrides (1, 2) are read-only and managed by the packager;
freminal's `sync_to_disk` does not write to them. If `$FREMINAL_RESOURCES_DIR`
points at a directory that lacks `shell-integration/`, freminal falls
through to the user-local fallback and treats the packaging override
as missing.

### Fail-graceful semantics

The whole shell-integration pipeline is best-effort. Any failure mode
results in "no command-aware features for this session" with no error
surface beyond a `tracing::warn!` log line. Failure paths:

- Resources dir cannot be resolved (e.g. `BaseDirs::new()` returns None) —
  PTY spawns normally without env injection. Other terminal features
  unaffected.
- `sync_to_disk` cannot write (read-only filesystem, missing parent dir,
  permission denied) — PTY spawns normally without env injection. Toast
  is NOT surfaced (this happens at startup before the toast system
  exists); only logged.
- Shell binary is unknown (not bash/zsh/fish) — no env injection.
  Shell starts as usual, no integration.
- User runs an explicit `command` instead of a shell (e.g. `freminal vim`)
  — no env injection. The command runs as itself; command-aware features
  are obviously not relevant.
- Scripts are present but malformed (should never happen at runtime
  because the byte content is compiled in; would happen only if a
  packaging override has corrupted scripts) — the shell itself surfaces
  a syntax error to stderr; our parser sees no markers; user sees a
  brief error message in their shell. Recovery is to remove the
  packaging override.

### Why we do NOT attempt to detect and disable other FTCS emitters

The shell user's environment may include WezTerm's `wezterm.sh`,
Starship's `starship init`, iTerm2's `iterm2_shell_integration.zsh`,
kitty's integration, etc. — any of these distributed by packaging or
sourced manually by the user — and fish emits OSC 133 markers natively.
None of them carries `aid=freminal-<pid>`.

Earlier designs considered detecting these (via env vars like
`$WEZTERM_PANE`, `$ITERM_SHELL_INTEGRATION_INSTALLED`) and disabling
them. This was rejected because:

- Detection signals are unreliable. A NixOS environment where WezTerm's
  shell integration is sourced via home-manager has no `$WEZTERM_PANE`
  (no live WezTerm parent process) but the integration runs anyway.
- Disabling other emitters means modifying the user's shell environment
  in ways that affect their experience outside freminal (e.g. unsetting
  Starship's OSC 133 emission would also affect non-freminal terminals
  they later launch).

**What freminal does instead: a per-pane latch.** The first design ignored
every marker without freminal's tag. That left panes with no command blocks
whenever freminal's own integration was absent (a shell freminal does not
inject into, ssh to a host with a tool that marks prompts, fish's native
markers, Starship), even though those markers say the same thing. So now:

- `TerminalHandler` holds a `ShellIntegrationPresence` (`NotSeen` or `Active`)
  per pane. While it is `NotSeen`, markers from any emitter build command
  blocks.
- The first marker with a `freminal-` `aid` switches it to `Active`. From then
  on markers from other emitters are ignored in that pane, and the open blocks
  they left are removed at that moment. Without the latch, freminal's
  integration running alongside another tool would open two blocks for every
  command.
- RIS clears the latch, so a pane that was reset goes back to using whichever
  tool marks it next. DECSTR keeps it, since a soft reset does not restart the
  shell.

Blocks are keyed by origin and `aid`, so a foreign `aid` can never close
freminal's block.

### Why the latch and the keys are shaped this way (Task 145)

Maintainer rulings of 2026-12-21 chose each of these over the alternatives named.

- **Recognising freminal's own markers.** An `aid` starting `freminal-` was chosen. Rejected: a
  canonical `aid=<pid>` plus a `freminal=1` option (a second private option, which is what the
  scheme was retired for), and a per-spawn random token in the environment (every form is
  forgeable by a program that tries, and the secret would have to follow nested shells and `sudo`).
  The `aid` does not authenticate; the bound on a forgery is in "Input-reporting reset on command
  end".
- **What turns the latch on.** Only a freminal-marked OSC 133 marker applied by the handler. Not
  `TERM_PROGRAM`, spawn-time injection, OSC 1338 or OSC 7: those say freminal tried, not that the
  shell is marking prompts.
- **What cannot turn it off.** Nothing detects that a shell `exec`'d another shell or that `ssh`
  started a remote one, so none of those clear it. While `Active`, a remote fish's native markers
  are ignored and the `ssh` command stays one local block. "Not freminal's" is read broadly: a
  foreign marker carrying its own `aid` (a REPL nested in freminal's shell) is ignored too. A nested
  shell that inherits the injection (fish always does, through `XDG_DATA_DIRS`) emits freminal
  markers with its own pid as `aid`, so nesting follows the `aid` rules: its blocks open inside the
  outer command's output and close on their own `D`.
- **tmux.** Markers arriving through DCS passthrough are processed like top-level output and latch
  the outer pane like any other; the rows tmux redraws make such blocks approximate.
- **Rejected for the latch lifetime:** never clearing it (a hard reset must hand the pane back to
  whichever tool marks it next), and finishing the superseded foreign blocks as `Unknown` instead
  of removing them (fish's own `A`, seen before freminal's first, would leave a duplicate `Running`
  block beside freminal's).
- **Rejected for `D` matching:** closing the most recent open block whatever its `aid` (a nested
  REPL's `D` would close the shell's command). The aid-less foreign fallback exists because
  emitters that put `aid` on `A` only would otherwise leave blocks `Running` forever and make the
  close guard ask every time.
- **Rejected for an `A` after `C` with no `D`:** leaving the block `Running` and nesting the new
  one (the proposal's plain `A`). Kitty's notes make `D` optional, so every kitty-style pane would
  keep a `Running` block. The implicit close also runs the input-reporting reset, because the
  command is over either way.
- **"Open" means `finished_at` unset** (`CommandBlock::is_open`), not `end_row` unset: finishing a
  block on the alternate screen clears its `end_row`, and treating that as open let a later marker
  re-finish it (a duplicate event and a spurious reset).
- **The log keeps an exact open-block count** (`CommandBlockLog`), maintained by every mutator,
  so the lookup an `A` does returns at once when nothing is open. Without it a prompt on every line
  at the 10,000-block cap cost about 29k instructions per prompt (+35% on the eviction benchmark).
- **`aid` is capped at 128 bytes** with boundary tests; an over-cap or non-UTF-8 `aid` drops the
  whole marker with a payload-free debug line. Unknown options are ignored, as the proposal
  requires.
- **Cost.** Instructions against the build before the change (callgrind, parser plus handler plus
  buffer): within 1% on every workload whose work is unchanged; +10.8% on 400 `aid=freminal-`
  cycles and +6.7% on 400 fish-style untagged cycles, because the old build dropped those markers
  at the parser and the new one builds, marks and closes a block for each (about 5.3k and 2.8k
  instructions per prompt). That is the feature, not overhead. `CommandBlock` grew from 168 to 176
  bytes; it is neither `Cell` nor `Row`.

### The bash script under prompt frameworks (Task 145)

bash has no prompt hook that cannot be clobbered, so the script is built around what frameworks do:

- **The A/B wrap is its own `PROMPT_COMMAND` entry, kept last** (`__freminal_wrap_prompt`), moved
  only when PS1 reached the main hook unwrapped. The main hook stays where it is and returns the
  status it read. Starship wraps a string `PROMPT_COMMAND` in pre and post entries and rewrites PS1
  after ours, which removed the marks; a plain move-to-end fails because `$?` after the post entry
  is no longer the command's status. A sentinel at the front was rejected because it clobbers `$?`
  and `PIPESTATUS` for the entries behind it. Limit: the first prompt after a framework rewrites
  `PROMPT_COMMAND` has no A/B.
- **`C` comes from the DEBUG trap, armed only after the prompt hook has run**, so a command in
  `.bashrc` after the script gets no `C` and the first prompt sends no `D;0`. The old filter that
  skipped `_*` commands lost a user's `_build`; prompt machinery is now recognised by an exact match
  of a whole `PROMPT_COMMAND` entry. On bash 4.4+ a PS0 fragment (prints nothing, no fork) marks a
  submitted line exactly; 3.2 falls back to the text match, a documented limit.
- **A prompt that follows no command sends a code-less `D`**, as fish does and as the proposal
  allows for a command that never ran. An empty Enter after `false` otherwise marks the empty
  prompt's block failed with the previous `$?`.
- **A literal `\[` `\]` around the markers means a bash built without readline** (nixpkgs' plain
  `bash`, which is also the dev shell's), not bash 5.3: unpatched 5.3.0, 5.3 with every official
  patch and `bashInteractive` all decode them with `promptvars` off. Raw `\001`/`\002` in PS1 was
  tried and rejected: 3.2's readline does not count them as zero width.
- The tests render PS1 without `${PS1@P}` (4.4+) so they pass on macOS's bash 3.2, and give the
  fixture's parent `aid` a leading zero so no real pid can collide with it.

### Bash reads the system startup files (Task 219)

- **Rejected for the non-login launch: probing a list of system bashrc paths.** It reads files
  bash would not (Fedora and macOS build no `SYS_BASHRC`) and runs Fedora's `/etc/bashrc` twice
  (its skeleton `~/.bashrc` sources it). Letting bash read its own compiled-in file with
  `--rcfile` does what bash does, so a file runs twice only when it would without freminal.
- **The login launch undoes `--posix` start-up choices**: `HISTFILE=~/.sh_history` and
  `MAILCHECK=600` revert to bash's defaults unless exported, `$0` becomes `-bash`
  (`BASH_ARGV0`, bash 5.0+), `inherit_errexit` is reset, and an exported `BASHOPTS` is re-applied
  afterwards through a login-only sentinel (an imported `BASHOPTS` reads back as live state after
  `set +o posix`). The login file is chosen by bash's open rule: the search stops on any error
  but "no such file". An option name from an inherited `BASHOPTS` is passed to `shopt` after `--`,
  so it can never act as a flag. The `ENV` path is escaped, because bash expands `$ENV` before opening.
- **Apple's `/bin/bash` 3.2 ignores `$ENV` under `--posix`** (its `run_startup_files` reads the
  normal files and `$ENV` only when invoked as `sh`). On macOS, when the default program resolves
  to `/bin/bash`, freminal does not inject at all: no `--posix`, no `ENV`, no sentinels, so the
  user gets the shell they get with integration off (R219.5). An explicit `/bin/bash` keeps the
  `--rcfile` launch, which works there. Login-shell integration for it is `FUTURE_PLANS.md` B.70.
- **A user's `functrace` or `extdebug` no longer breaks markers**: the DEBUG trap returns at once
  when called from inside a function (`FUNCNAME[1]` set and not `main`; unset is treated as
  `main` for bash 3.2). The PS0 fragment tests `${FUNCNAME+1}` because `${#FUNCNAME[@]}` is
  unbound under `set -u`.
- **A startup file that sources the integration by hand recurses**, so the startup step carries an
  unexported in-progress guard. Test shells run with `--noediting` and build tags at run time:
  readline echoes piped input after the `133;B` marker on some runners, so a tag parsed from
  output could be the echoed command text.
- zsh and fish already kept the system files (login shell; `ZDOTDIR` and `XDG_DATA_DIRS` move only
  the user's files). zsh no longer hides errors from the user's `.zshenv`.

### zsh and fish parity (Task 237)

- **The user's `ZDOTDIR` / `XDG_DATA_DIRS` is the pane `env` value when the pane sets one,
  otherwise the command builder's value before injection** (an `OsStr`, so non-UTF-8 survives).
  The zsh and fish state is re-applied after the pane `env`, as bash's is, and the sentinels
  are always freminal's: removed when there is no value, whatever the parent carried.
- **A global zshenv that sets `ZDOTDIR` cannot be honoured, and this is documented rather than
  worked around.** zsh reads that file first with `ZDOTDIR` still ours and has no other startup
  hook; re-sourcing a guessed `/etc/zshenv` or `/etc/zsh/zshenv` would run it twice, and the
  NixOS and nix-darwin files guard against that and would do nothing. An unconditional global
  `export ZDOTDIR=...` silently turns integration off; a conditional default is the form to use.
- **The fish restore avoids `read`, command substitution and pipes.** fish 3.0's `read` drops
  non-UTF-8 bytes, and substitution splits on newlines. The script splits with
  `set -l --path items $XDG_DATA_DIRS` and joins with `"$items"`; fish 4.10 makes every `*_DIRS`
  variable a path variable, so tests quote concatenations.
- **The shell tests must run in CI.** `ci.yml`'s `test` job installs zsh and fish (apt; Homebrew
  on macOS, with bash because `/bin/bash` 3.2 lacks features the tests need); the dev shells
  carry them for local and nightly runs. Interactive fish tests start with `--no-config`.
- Windows fish joins `XDG_DATA_DIRS` with `:` after a drive-letter path: Task 88c.

---

## Command Blocks, Gutters and Fold (Tasks 72, 73)

### Block lifecycle and coordinates

A `CommandBlock` is created by OSC 133 A, annotated by B and C, and closed by D, all keyed by the
sender's origin (freminal or foreign) plus its `aid` (see "Shell Integration Architecture"). Blocks live on the primary screen only: alternate
screen entry and exit neither clear nor extend them, and the GUI suppresses the gutter, hover and
duration label while the alternate screen is active. A block's row fields are buffer row numbers,
never snapshot rows. Anything that draws or hits a block must translate to the visible window first
(`translate_ranges_to_snapshot`); feeding buffer rows to a snapshot-space structure silently drops
every block that is not in the first screenful.

Fold state is view state (`ViewState`, keyed by `CommandBlockId`), never buffer state. When a block
is evicted its fold is dropped silently, and folds are not persisted across sessions or layouts.

### Duration is C to D, and an unexecuted block has none

`duration()` measures `executed_at` (OSC 133 C) to `finished_at` (D). The first version measured A to
D, which includes the time the user spent reading and typing, so an instant `ls` after a 30 s pause
reported 30 s. A block that never saw C (Ctrl-C at an idle prompt) has no duration and never raises a
command-finished notification: `executed()` is the shared predicate, and the notification path checks
it explicitly so a zero threshold cannot produce a false notification. A still-running block extends
to the cursor row, not the pane bottom.

### Fold anchor and `FoldPreviousCommand`

The fold range starts at `output_start_row` (C) and falls back to `command_start_row` (B) only for a
shell that never emits C; starting at B hides the prompt and the typed command. `FoldPreviousCommand`
folds the most recent completed block, not the block under the cursor: the PTY cursor is always on the
live prompt, after every completed block, so a cursor-containment rule never fires. The placeholder's
"N lines hidden" uses the block's full height, not the clipped on-screen range.

### Transport: a dedicated channel, not a `WindowCommand` variant

Finished blocks reach the GUI over a per-pane `Sender<CommandFinishedEvent>`, drained by the PTY
consumer thread. `WindowCommand` only wraps viewport and report manipulations; a `CommandFinished`
variant would have pulled the GUI enum into the handler crate or restructured the PTY loop.
`Pane::recent_commands` is a ring capped at 64, so a long-lived shell cannot grow GUI memory without
bound.

### The gutter

- **One inset, two consumers.** The left inset is computed once per frame and used for both the column
  count sent to the PTY and the terminal rect the renderer draws. Deriving either independently
  desynchronises wrapping and cursor addressing.
- **Hit zone.** The whole inset is the click and hover target. Gutter pixels lie outside
  `terminal_rect`, so DEC mouse modes, selection and URL hover never see them.
- **The gutter is the only hover trigger.** Tinting a block when the pointer was over any of its cells
  fired during text selection and with mouse-tracking applications, so the cell trigger was removed.
- **The duration label floats** just inside the cell grid, anchored to the block's last visible row,
  instead of widening the gutter or sitting on the prompt row, which scrolls away first.
- **Live hover needs two things.** The gutter must be a `Sense::click()` egui region, or a bare
  pointer move never wakes a frame; and a hover-only change must rebuild the background instance
  buffer, because the tint is baked into it. Either alone shows nothing.

### Command-history palette (Task 72.15)

The palette merges the shell-history seed with this session's live commands, kept parallel
(`history_seed` beside `recent_commands`) and merged at render time. Extending `CommandBlock` with
command text was rejected: every buffer-row consumer would have to handle a variant with no rows. The
merge is newest-first with a global text dedup, because the rendered list is capped after filtering;
an oldest-first merge pushed this session's commands past the cap. The binding is `Ctrl+Shift+M`:
`Ctrl+R` is the shell's reverse search, `Ctrl+Shift+R` recording, `Ctrl+Shift+P` the command palette.
Selecting an entry types it without a trailing newline, so the user reviews and presses Enter.

OSC 1338 exists because `HISTFILE` is often a shell variable set in `.zshrc`, invisible to the
environment freminal spawned the shell with. The shell reports its evaluated value after its rc files
have run, and a sequence-tagged seed lets that report win regardless of arrival order.

## Paste, Broadcast and Close Guards (Tasks 74, 77, 98)

### Paste guard

- **Where it runs.** The `input.rs` paste sites have no `Config`, no compiled-regex cache and no
  per-window dialog state, so paste is deferred to `update()`, which has all three. `PasteGuard`
  (compiled regexes) lives on the GUI, not on the serde config value. Bad regexes are reported, not
  fatal at load (`freminal-common` has no UI to toast from), and are skipped at match time.
- **The clipboard is read once, by the windowing layer.** On Ctrl/Cmd+V the event loop asks the
  freminal-owned clipboard for a read (asynchronous on Wayland; see "Freminal-Owned Clipboard") and
  injects `Event::Paste` into the window that asked when it completes. A paste bound to a key or a
  menu entry goes through `WindowHandle::request_clipboard_text`, and the guard mode it was requested
  under travels with the read's token, so it survives a read that lands several frames later.
  Re-reading the clipboard in the GUI is not done.
- **Bypass.** `PasteUnsafe` defaults to `Ctrl+Shift+Alt+V`, because `Ctrl+Shift+V` is `Paste`. The
  interceptor converts any `command + v` into `Event::Paste`, so the bypass is recognised by the Alt
  modifier on that event, not by the `BindingMap`.
- **Target is captured at open.** The dialog records the destination `(TabId, PaneId)` when it opens.
  With focus-follows-mouse, moving onto the dialog's buttons changes the active pane, and resolving
  against the current active pane pasted into the wrong pane. A closed target drops the paste.
- **Triggers.** Multi-line, control characters (C0/C1 except `\n`, `\r`, `\t`) and an opt-in pattern
  list. A bad regex never blocks paste.

### Broadcast

Broadcast is per tab and keyboard-only. Mouse, scroll-derived arrow keys, mouse-tracking reports,
resize, focus and selection are pane-local. A key is encoded once per destination pane, under that
pane's own modes (cursor-key mode, kitty keyboard flags, 8-bit controls, auto-repeat), so a pane in
another mode gets bytes for its own mode. A paste goes to every broadcast target, each wrapped for
bracketed paste from its own snapshot; the paste guard asks once, on the active pane's paste, and
its decision applies to every target.

### Close guard

A pane is "running" only when its latest block has seen C and not D; an idle prompt, or a prompt after
Ctrl-C with no C, never blocks close. Detection is OSC 133 only: `/proc` or process-tree introspection
was rejected as platform-specific and unnecessary now that shell integration is injected by default. A
pane that never saw a prompt marker is "unknown" and blocks only if `unknown_blocks` is set, which keeps
`vim`, `cat` and shells without integration closeable. Window close goes through `on_close_requested`;
a confirmed force close is remembered per window so the `ViewportCommand::Close` round trip is not
re-prompted. The dialog shows the pane title, because `CommandBlock` carries no command text.

- **A pane whose program has ended runs nothing** (Task 294), whatever its last block says. bash and
  zsh report a command as finished only from the next prompt, and after `exit`, `exec` or a kill there
  is none, so that block stays running for good.
- **Whatever refuses a close must leave the user able to answer it.** The window of a dead last pane
  once refused to close without drawing the frame that showed the question, and could not be closed
  at all. A question whose reason has gone is withdrawn. Settings being open with nothing unsaved is
  not such a reason: a slider dragged past its saved value would close the window in mid-drag.
- **Loading a layout is guarded as a window close is** (Task 336), because it replaces every tab. The
  prompt holds the layout as it was parsed when it opened, and a Yes applies exactly that: the user
  answers about the thing they asked for, and a file broken in the meantime cannot fail a load after the
  commands were given up. Reading the file again on the answer, and asking again when it changed, were
  both declined. While the prompt holds the saved session, the periodic session save waits, so a copy
  made because one of its panes did not start is still a copy of that session. Startup replaces nothing,
  so it never asks.

## Tab Titles, Focus and the Active-Pane Highlight (Tasks 94, 109, 110)

- **Tab title precedence.** The default policy is `prefix` (`"{custom}: {osc}"`). The old behaviour
  cleared a custom name whenever the shell set an OSC 0/1/2 title, which made renaming pointless under
  any prompt framework. The OSC title always stays in the snapshot; the policy decides what is shown,
  and `OscWins` is the only policy where an OSC title clears `custom_name`. Persisted names are
  `LayoutTab::custom_name`, distinct from the author-supplied `title` seed (`LAYOUT_FORMAT.md`).
- **Focus follows the mouse** (default on): hover changes only the keyboard target and never retargets
  in-flight mouse input. Tab switching stays click-to-focus.
- **Active-pane highlight.** With three or more panes, every interior divider edge of the active pane
  is highlighted over its full length; outer window edges never are. With exactly two panes they share
  one divider, so surrounding either lights the same line; that divider is half-filled on the active
  side (classic tmux). The trigger is whole-tab pane count: a per-divider rule wrongly split the shared
  bar in the three-pane case.

## Startup Failure and Teardown (Tasks 106, 107)

- **A window with no `PerWindowState` renders nothing**, so a failed only-shell spawn used to leave a
  blank, unrecoverable window. The app-level `fatal_error` panel renders for that window and offers
  Exit. A failed sub-pane with other shells alive is only a toast plus a skipped pane.
- **Bash injection must keep the shell as `args[0]`.** On a default-program builder the first pushed
  argument becomes the executable, so `cmd.arg("--posix")` made bash unspawnable. Use
  `replace_default_prog([shell, "--posix", "--login"])` (a non-login bash is `--rcfile <script>`
  instead).
- **Reader shutdown is classified, not silenced.** The PTY consumer thread exits first when the GUI
  drops the input channel, so the reader may legitimately fail one last send. A flag set by the consumer
  before it exits distinguishes expected teardown (`debug`) from a receiver that vanished early
  (`error`).
- **Every window destroys its egui-glow painter** with the GL context current (`close_window()` and
  `exiting()`; `destroy()` is idempotent). The standalone Settings window is its own winit window.
- **Version embedding had three independent `unknown` paths:** a local build (no `rerun-if-changed` on
  git `HEAD`/refs), CI (shallow, tagless checkout; build jobs use `fetch-depth: 0` and
  `fetch-tags: true`), and Nix (the sandbox has no `.git`, so the flake passes the describe through an
  env override `build.rs` honours verbatim). Fixing one leaves the other two broken.
- **The Nix package is the one exception to "the build embeds the commit".** Its describe is the version
  alone (`v<version>`, no commit hash), and its source is a `lib.fileset.toSource` union of the workspace
  manifests, every member crate and the few out-of-crate files the build, tests and `postInstall` read,
  instead of `cleanSource ./.`. Together these make the derivation change only when a build input
  changes: a commit hash in the describe, or any file of the whole tree in the source, would change the
  derivation (and rebuild every downstream flake that pins this one) on commits that touch only
  documentation or CI. The cost is that a new workspace member or a new include from outside a member
  crate must be added to the fileset, and on Nix builds the About dialog's "Build" line repeats the
  version with only a `v` prefix, and `TERM_PROGRAM_VERSION` reads `<version> (v<version>)`. Cargo
  and CI builds are unaffected and still embed the commit.

## Notification Defaults and Detection (Task 76)

Delivery is in "Desktop Notification Backends (Tasks 149, 150)". Notifications are opt-in
(`[notifications] enabled = false`) because they are noisy and platform-dependent, while the paste guard
is on by default because it prevents real foot-guns. OSC 9 and OSC 777 have no capability query, so
clients detect freminal through `TERM_PROGRAM=freminal`. The Settings "Test Notification" button
bypasses the `enabled` master switch (but not per-category routing).

## Layout Environment Scope (Task 75)

Only per-pane `env` is supported. A layout-wide env table, per-layout theme or font, and profile
binding are deferred to Profiles (Task 78); per-pane env covers the realistic cases.

---

## Auto-Detected URLs (Task 71.7b)

Plain URLs (`http`, `https`, `file`, `ftp`, `mailto`) in output from programs that do not
emit OSC 8 are made clickable by the same hover/click machinery as OSC 8.

- **Detection runs inside the per-row flatten cache, not on the PTY read path.** The
  rejected design scanned in `TerminalHandler` after each PTY batch and stamped matches onto
  cells, adding allocations per batch on the hot path under bursty output (`cat bigfile`,
  build logs). Auto-detected URLs therefore never touch cells and never enter cell-level
  OSC 8 storage. The cost is paid once per dirty row (`RowCacheEntry` carries `bytes`,
  `byte_to_char` and `auto_urls`) and later frames reuse it. No allocation or per-batch work
  may be added to `handle_incoming_data` / `process_outputs` for this.
- **OSC 8 wins.** Detected ranges are spliced into the tag sequence at merge time, and a tag
  that already carries a URL is never overlaid.
- **`url_detect` lives in `freminal-buffer`**, its only caller; the emulator crate would have
  needed a dependency inversion.
- **Syntactic only.** Byte-based matching (`regex::bytes`) with GFM-style termination:
  whitespace or control bytes end the match, trailing `.,;:!?` is stripped, and closers are
  stripped only when unbalanced, so `.../Foo_(bar)` survives. No validation, no unescaping,
  and no bare-path detection (`/tmp/foo`): users write `file://`, matching WezTerm, iTerm2
  and kitty.
- Toggling `ui.auto_detect_urls` invalidates every cache entry.
- **The work is bounded, because output is untrusted.** Finding and placing URLs is linear in the text, and `url_detect`
  has three limits: 8,192 bytes for one URL (RFC 9110 recommends supporting at least 8,000), 8,192 for one row and
  65,536 for one soft-wrapped line whose rows are searched together, which happens only when a URL may run from one
  into the next. The row and line limits exist because a text sizing block can hold 4,096 bytes in one cell. Text over
  a limit gets no link. It is not shortened to fit, since a shortened URL is a different address.
- **There is no limit per snapshot.** It would make links come and go with unrelated output. With the limits above,
  the costliest text found takes the pane's thread about 1.3 times as long as an ordinary flood in a 200x50 window.

## Persisted Runtime State vs Config (Task 71)

`config.toml` is declarative user intent. State the program writes on the user's behalf
(today only `first_run_complete`) lives in a separate, always-writable `state.toml`
(`freminal_common::app_state`; paths are in the module header). The trigger was a NixOS
home-manager user whose `config.toml` is a read-only symlink: mutating it failed with
`EROFS`, raised an error toast, and re-opened the welcome overlay on every launch.
`OnboardingConfig` stays only for back-compat parsing, and a `true` value is migrated
forward. Anything the program mutates on its own (dismissed prompts, tips) goes in
`state.toml`, never in `config.toml`.

## Surfacing Failures: Toasts, Not Modals (Task 71)

Recoverable failures that used to log and vanish (PTY spawn failure, layout load/save
failure, malformed layout files, shader compile errors) surface as non-blocking toasts. A
modal or banner was rejected as more intrusive than the failure warrants.

- Code that cannot reach the GUI state (the GL `PaintCallback` closures) records
  `last_error`, and the main thread drains it at the top of **every window's `update()`**.
  Draining only on the spawn path surfaced a compile error one window creation too late.
- Startup failures must be reachable by the toast system, so the first PTY spawn happens in
  `on_window_created`, not before the event loop (a failure there used to exit silently
  through `main`). A positional `command` also suppresses last-session restore, or the
  requested command never runs.
- Auto-save failures during shutdown are log-only: the UI is already tearing down.

## Channel Boundedness (Task 70)

A blanket "bound all channels" was rejected after a per-channel audit.

- The PTY read path must never _drop_: that corrupts output (bytes lost mid-sequence). It was
  first left unbounded on the grounds that the OS pipe already backpressures it; it is now
  bounded with _block_ at `PTY_READ_QUEUE_CAPACITY` (256 reads), so a pane whose output is held
  (a consent prompt) stalls its child instead of buffering without limit ("Kitty Image File
  Consent").
- `input_tx` is unbounded on purpose: it carries keystrokes, which must never be dropped. Its
  reply traffic is bounded at the source by the per-pane window-command budgets (Task 148).
- Only diagnostic traffic may drop on overflow: the FREC writer channel and the notification
  workers are bounded and drop on full, so they cannot stall a frame.

Any future bound needs measured high-water depths across platforms and workloads
(`cat large_file`, `yes`, `find /`, recording on and off); without that data a bound is a
guess.

## Library-Crate Hygiene (Task 70)

- **`TerminalHandler` belongs in `freminal-terminal-emulator`.** It is escape-sequence
  semantics, graphics protocols and PTY write paths; `freminal-buffer` stays a pure data
  model.
- **Thread names** are `freminal-<role>-<pane_id>`. `pane_id` alone is used because it is
  process-globally unique and the tab id is not reachable from the crate that owns the PTY
  threads.
- **Open-ended numeric namespaces stay `usize`.** SGR and DA2 parameters are not closed sets,
  so they are not enums. Closed sets (ED, EL, TBC) are enums.
- **"Complete" is audit-gated.** Tasks 26, 29, 30 and 31 were marked Complete while
  violations remained (casts, a bool-to-enum miss, oversized files). A completion claim needs
  a verification pass, not just the plan row.

## Screen Reverse Video (DECSCNM) Rendering (Task 115)

DECSCNM (`CSI ? 5 h`) is a **per-pane** mode, applied at render time to that pane's cells
only. Chrome (menu bar, tab bar, inter-pane background) never reacts to it. Before Task 115
the only consumer was the egui visuals builder, which repainted the whole window from the
_active pane's_ snapshot, so one pane's DECSCNM recoloured every pane. A window-global flag
cannot be correct with more than one pane.

- A cell's effective reverse is `SGR 7 XOR DECSCNM` (DEC/xterm semantics). It is implemented
  without touching `StateColors`: its accessors already return SGR-7-resolved colours, so
  under DECSCNM the vertex builders call the _opposite_ accessor (`effective_fg` /
  `effective_bg` in `renderer/vertex.rs`). Every per-cell colour read in the renderer goes
  through those two helpers; underline and strikethrough follow the same effective state.
- The flag comes from the pane's own snapshot (`ScreenInversion`). The buffer and parser do
  not know about the XOR.

## Text Selection State Machine (Task 116)

A click-drag selection used to clear itself on release and then stay stuck. Three invariants
fix it:

1. **Finalize from tracked state, never from a re-derivation.** Mouse-up commits the
   `selection.end` that `PointerMoved` maintained. Recomputing from the release position went
   through `visible_window_start`, which depends on the snapshot's `total_rows`; PTY output
   between the last move and the release shifted it, the end collided with the anchor, and
   `anchor == end` is the "plain click, collapse" path.
2. **A commit is an edge, distinct from `is_selecting`.** The content-changed auto-clear runs
   after input processing, in the frame where release already cleared `is_selecting`.
   `ViewState::selection_committed_this_frame` suppresses the auto-clear for exactly that
   frame. Do not weaken the `snap.content_changed` (versus `Arc::ptr_eq`) distinction it
   relies on.
3. **Interrupted drags finalize through the same collapse-or-keep rule.** Suppressed input, a
   menu, search, scrollbar drag, or a release outside the origin pane all end a drag without a
   release. `SelectionState::finalize_interrupted_drag` keeps a real range and clears a
   zero-length one, so `anchor`/`end` are never stranded (a stranded selection made the next
   press take the "clear, don't start a drag" branch).
   Two later rules concern what a selection means once the text reflows. Copying a soft-wrapped line
   joins its rows: only a hard line end becomes a newline, so the copied text does not depend on the
   window width at the moment of the copy. And the selection's anchors follow reflows (see "GUI anchors
   follow reflows through a bounded log").

## DECSLRM Scroll Confinement and Half-Width Wrap (Task 117)

- **Confinement has one decision point.** With DECLRMM enabled and margins narrower than the
  screen (full-width margins scroll whole rows: "DECLRMM Confines a Scroll Only When the Margins
  Are Narrower Than the Screen"), every scroll that moves
  existing rows (SU, SD, IL, DL, margin-triggered LF/IND/RI/NEL) is confined to the
  left/right margins by the `scroll_slice_{up,down}_confined(_n)` helpers in
  `buffer/scroll.rs`. A new scroll path must go through them. The first fix patched only the
  primary-buffer helpers and missed the alternate-screen arms of `handle_lf` / `handle_ri`,
  so every scroll change must be tested on **both** buffer types.
- **Half-width wrap halves the span, not the stored column count.** On DECDWL/DECDHL rows
  `row_wrap_bounds` halves the usable span (at least 1), including the DECSLRM span. The
  row's stored column count is unchanged, so line width stays a render attribute everywhere
  except the wrap boundary.

---

## UI Chrome Styling and Bundled Assets (Tasks 111, 112)

### Why CaskaydiaCove Nerd Font is the bundled face

The ligature feature (`liga`, `clig` and `calt`, on by default) did nothing with the previous bundled MesloLGS
Nerd Font Mono: its GSUB table held only `rtla`. CaskaydiaCove NF is a superset of MesloLGS (full Nerd
set plus Braille) and makes ligatures work out of the box. Constraints for any future font change:

- **Bundle the `Cove` (Code) variant under the name "CaskaydiaCove".** Cascadia Code's OFL reserves
  the name "Cascadia Code"; the Nerd Fonts patch renames it. `CaskaydiaMono` strips ligatures and must
  not be used.
- **`isFixedPitch=0` is benign.** ASCII advances are uniform; the flag is unset only because Nerd icons
  are double-width.
- **Ligatures are `calt` chaining substitutions into "ligature piece" glyphs**, not many-to-one
  collapses: shaped glyph count is unchanged and glyph IDs change. Tests assert on ID difference with
  ligatures on versus off, never on count reduction or a specific ID.
- **Hack was dropped** (never loaded). "Detect the platform default font" was rejected: platform fonts
  have neither ligatures nor powerline glyphs.
- **Licence gate:** no font is bundled until its licence is confirmed to permit redistribution.

### One centralized chrome style layer

All non-terminal chrome (menus, tabs, modals, toasts, dialogs, overlays) is styled by one function,
`chrome_style::build_visuals`, from the active `ThemePalette` plus a `StyleProfile` (`Modern`: rounded,
roomy; `Retro`: square, dense, heavier strokes). The terminal buffer has its own renderer and is out of
scope.

- **Data in `freminal-common`, mapping in the binary.** `GuiTheme` / `StyleProfile` are plain serde
  data with no egui types; `build_visuals` and `apply_chrome_spacing` live in `chrome_style.rs`, as
  `ThemePalette` / `colors.rs` do. Spacing cannot live in `Visuals`, so it is a sibling function.
- **Chrome colours come from authored UI roles, not borrowed ANSI slots.** Deriving chrome from
  `background`/`foreground`/`ansi[..]` produced invisible borders (Tokyo Night's `ansi[0]` is nearly
  its background) and low-contrast active tabs, because a terminal palette declares no UI surfaces.
  `ThemePalette` carries optional `chrome_*` roles, copied from upstream for vetted themes (never
  invented); raw palettes fall back to best-fit, then a contrast-guaranteed derivation. Do not tune
  contrast per theme: a fix is a transcribed upstream role or a resolver improvement for a whole class.
- **Apply visuals globally (`ctx.set_visuals`), never in a scoped `ui.scope`.** egui draws combo-box
  dropdowns and context menus in a top-level popup layer that ignores scoped style.
- **One application point, one cache.** The per-frame style hook rebuilds only when the
  `(display mode, palette, opacity, GuiTheme)` key changes. The standalone Settings window has its own
  egui context and applies `build_visuals` itself; anything new with its own context must do the same.
- **The tuning gallery is a cargo example** (`cargo run -p freminal --example chrome_gallery`), calling
  the real `build_visuals` for every built-in theme. It is a developer instrument, not a settings tab.
- **Shared painters draw what stock widgets do not (Task 261).** `gui/chrome_paint/` holds item frames,
  cards, list rows, the count badge, the close button and the pane-border colours. A painter takes its
  shape from the profile (`ChromeShape`) and its colours from the live `Visuals` or its caller, so a
  surface built from them follows both without holding either. Pane borders lie over the terminal and
  take theirs from the theme. `build_visuals` stays a pure mapping with no drawing. What
  only one surface has stays with it: the strip's gaps, dividers and group line are in `tab_geometry`.
- **The chrome's typeface is part of the profile.** `GuiTheme::ui_font` is `Proportional` in Modern (the
  bundled IBM Plex Sans) and `Monospace` in Retro (the user's terminal font, or the bundled one).
  `apply_chrome_spacing` maps it onto the text styles. A user's terminal font is never used for
  proportional text. Plex was chosen over Inter because its average advance matches the face it
  replaced (5.99 against 5.98 points at 13), so no tab-width bound moved; Retro has wider bounds of
  its own.
- **Proportional text takes its icons from the Propo variant of the bundled face.** The terminal variant
  advances every icon by one cell but draws most of them wider, so in proportional text an icon covers
  the narrower space after it. Correct metrics in the font fix that everywhere a title is drawn; spacing
  added in layout code would have to be repeated at each place. **Retro has the same overhang and looks
  right only because its space is a whole cell wide.** A test over every bundled icon guards both.
- **Pane borders are the theme's `Accent` and `Border`, held to limits.** The focused pane's is at least
  3:1 against the terminal background and the others' at most 2:1, so the two differ by at least 1.5:1
  on every theme. Plain roles differ by as little as 1.15:1. The cost is a smaller difference than the
  former fixed colours gave on some themes (Gruvbox Dark, 3.00:1 to 1.76:1), accepted by the maintainer.
  Broadcast yellows stay fixed, because no theme role is known to stand out as a warning.

### Text on cards and accents (Task 262)

- **The drop prompt is an opaque card over a light scrim.** Text straight on a scrim needs 93 to 96% opacity to reach
  4.5:1 in three bundled themes, which hides the terminal the drop is aimed at. On the card the lowest of the 27 themes
  is 4.99:1. The resize readout uses the same painter.
- **The menu bar and context menus were left alone.** A height change there resizes every terminal and reflows its text.
- **Do not use `.strong()` for a label in the chrome.** egui draws it in the colour meant for text on the accent, which is
  the window's own colour in most dark themes: 1.33:1 or less in 19 of the 27. What is still wrong outside the prompts is scheduled
  for v0.14.2 (B.161 to B.166).
- **No custom field margin.** egui already gives a text field the theme's padding. Setting it again shrank Modern's fields
  and made them jump 4 points on hover, so the setting was deleted and not kept unused.
- **A painter that replaces a label sets `widget_info`.** Without it the text leaves the accessibility tree and nothing
  else shows it.

### A popup is not always where egui says (Task 284)

Two facts about the pinned egui, both found as a border left behind by the search bar:

- **`Shadow::margin` is negative on the sides the shadow is offset away from**, so adding it to a rectangle can shrink it.
  A damage rectangle is the union of the two, never the expanded one alone.
- **An `Area` whose pivot is not its top left is reported one frame early when it resizes.** egui paints it with the old
  size's position and reports the new one. Damage bounded to the reported rectangle misses it, so a resize asks for one
  more frame. The comparison has a small tolerance, or rounding would ask forever.

### Action glyphs are an icon font, not emoji, SVG or a PNG atlas

On Linux several chrome symbols were emoji codepoints that rendered as tofu without a system emoji
font. Chrome symbols now come from `ChromeIcon`, mapping each variant to a Nerd Font codepoint in the
bundled face, drawn monospace and tinted. Rejected: SVG via `egui_extras` + `resvg` (a heavy crate chain
for about 15 icons) and a pre-rasterised PNG atlas (opaque diffs, manual UV upkeep, one atlas per DPI).
A small supplemental icon TTF is the fallback for a symbol with no Nerd Font equivalent. Icons are
monochrome by design, which is what makes them tintable; every codepoint is checked against the bundled
face's cmap by a guard test.

## Primary-Buffer Height Grow (Task 113)

On the primary screen a height _grow_ appends no rows: it pops trailing pristine `ScrollFill` rows below
the cursor and lets the bottom-anchored window reveal real scrollback above. `rows.len()` may therefore
be less than `height`, as after `Buffer::new`, and the GUI pads below the live bottom. Appending blank
rows (the original behaviour) accumulated an unreclaimable tail under the cursor across grow/shrink
cycles (a tiling WM, repeated font-size changes), stranding the live prompt in scrollback until `clear`.
The alternate screen keeps its strict `rows.len() == height` invariant and top-anchored growth.

## Kitty Keyboard: Raw-Key Delivery and the Transition Rule (Task 114)

egui's `Key` enum has no variant for keypad operators, media keys, or Print/Pause/Menu; winit's
`KeyCode` carries them all. `Handler::window_event` in `freminal-windowing` intercepts only that
blocked physical-key set and calls `App::on_raw_key_event`; egui-winit stays the translator for
every other key. A raw-winit-primary rewrite was rejected as far larger and riskier; Task 137 kept
that boundary and added a per-key record beside egui's events. The GUI does not encode in the
callback: it queues onto `PerWindowState.pending_raw_keys` and drains in `update()`, where the
active pane's super state, keyboard-mode snapshot and input funnel are in scope.

The protocol reports **transitions; it does not diff state.** Rules for any lock-key or modifier work:

- Never synthesise a press or release from a state delta (for example on focus gain). The protocol
  has no resync event, and a fabricated release corrupts flag-8 consumers.
- Never track or report keys while unfocused, and never add a background keyboard-polling thread.
- On focus loss, clear held-key tracking and emit nothing.
- Ambient lock bits decorate other keys' reports; they are never events themselves.

Why the lock bits are absent is under "freminal current-state deltas: keyboard" in
`KITTY_PROTOCOL_REFERENCE.md`.

---

## Scrollback Memory and Resize Cost (Tasks 118-120)

### Why scrollback rows are stored compactly

A live `Cell` is 72 bytes: an 18-byte `TChar`, a 40-byte `FormatTag` duplicated in full on every
cell, two flags, and an 8-byte `Option<Box<ImagePlacement>>` that is `None` for essentially every
text cell. Adjacent cells almost always share one `FormatTag`. A feasibility spike (100k-line
corpora) measured the saving from run-length sharing of formatting and dropping the image slot.
(The image slot was later removed from `Cell` altogether, when kitty, sixel and iTerm2 images moved
to the placement store; see "Graphics Placement Model". A live `Cell` is now 64 bytes and carries
no image pointer. The measurements below are of the cell as it was then.)

| Corpus                  | Live cells   | Compact (Task 118) | Compact + LZ4 (Task 119) |
| ----------------------- | ------------ | ------------------ | ------------------------ |
| Shell session (typical) | ~4160 B/line | ~345 B/line (12x)  | ~106 B/line (~39x)       |
| Source / logs           | ~3739 B/line | ~310 B/line (12x)  | ~120 B/line (~31x)       |
| High-entropy coloured   | ~5800 B/line | ~732 B/line (8x)   | ~625 B/line (~9x)        |

The compact form (`CompactRow`) is the only thing safe to byte-compress, because a live `Cell`
holds an `Arc` (the format tag's URL; it also held a `Box` for an image when this was written). It
is lossless. Only rows that have scrolled out of the visible window are compacted. Rows holding an
inline image used to opt out; with images in the placement store no cell carries one, so every row
compacts. A compact row also holds no `row_cache` entry: that second flattened
copy of cold history was part of the saving. The settled cost is ~1.0-1.7 KB/line for realistic
coloured scrollback, so the default limit was raised from 4000 to 10000 at roughly constant memory.

### Compaction lives inside `Row`, not `Buffer`

Making `Buffer.rows` a `Vec<StoredRow { Live, Compact }>` touches ~228 `self.rows[...]` sites across
all of `buffer/`; giving `Row` an internal storage enum confines the change to `row.rs`. Neither costs
anything on the hot paths, so correctness risk decided it. `Row`'s borrow-returning accessors are the
decompaction seam: a compact row materialises to `Live` on first access. The compact form is internal
to `freminal-buffer`; snapshots and the GUI never see it. Resize does not decompact the whole buffer:
`reflow_rows` moves each row's cells out by value (`Row::into_cells`) and only restores LZ4 blocks up
front, because a block is one blob.

### Compaction and compression are idle work, never hot-path work

The most recent snapshot reaching the user is worth more than getting the memory saving immediately.
Compacting synchronously in `enforce_scrollback_limit` put the cost on hot paths (`softwrap_heavy`
+45%, because reflowing one long line to width 10 creates ~420 scrollback rows inside the timed
resize). So:

- No hot path compacts. Rows that scroll into history stay `Live` until idle.
- The PTY consumer thread's `select!` loop has an idle arm that runs a bounded budget of
  `compact_idle_scrollback` then `compress_idle_scrollback` (compact first: only compact rows are
  compression candidates). The thread still owns `TerminalEmulator` exclusively. The arm is not
  re-armed once nothing is left, so a quiescent terminal is never woken forever. Interval and
  budgets are constants in `freminal/src/gui/pty.rs`.
- After the backlog drains, a one-shot `malloc_trim(0)` returns freed pages to the OS (glibc only).

### LZ4 only, in blocks

- **LZ4 (`lz4_flex`, pure Rust, block format) is the only codec.** A zstd tier was dropped: a C
  dependency and a Windows cross-check burden for a ratio gain that does not justify it.
- **Blocks, never per line.** A ~40-byte line compresses terribly and pays fixed per-call overhead.
  A block is 256 rows (~88 KB flat, ~34 us to decompress). Per-call overhead, block granularity and
  allocation churn govern the on-the-fly cost, hence a reusable scratch buffer.
- **Single residency.** A row is `Live`, `Compact`, or in exactly one compressed block, never two.
  Touching a block decompresses it to `Compact` (not `Live`) and removes it from the block store;
  the idle tick compresses it again later. A decompressed-block LRU was planned and not built.
- The visible rows and the compact rows near the viewport are never compressed.

### Block-compression benchmarks measure captured output (Task 301)

- **The test data was denser than real output, and that changed the answer.** Every corpus filled every row to the full width, so
  each block came to 72 KB or more. Below 65,535 bytes `lz4_flex` uses a different hash table, and real blocks of 256 rows are
  often below it. So every measurement was taken in the one range where two versions of the library write identical bytes. A
  decision about the dependency rested on those numbers and had to be reversed.
- **The benchmark says which range it measures.** It prints the serialised size of each corpus, and tests pin the side of 65,535
  bytes on which every block it compresses falls. The sizes and times behind the reversed decision were right for the blocks that
  were measured. What nobody could see was which range they came from.
- **One unit for the whole group, and it is rows.** Compression works in rows: a block is up to 256 of them, and the idle budgets
  count them. Two benchmarks had declared cells and the rest rows, all as `Throughput::Elements`, so their figures could not be
  compared. Each count is read from its fixture and set directly before its benchmark, on every pass of a loop. A count inherited
  from the benchmark before it had made two visible-window rates 42.67 times too high.
- **The dense corpora are kept, and they are not a worst case.** More colour changes or a wider terminal make a larger block. They
  are the largest that were measured, and not a bound.
- **256 rows is a maximum, not a typical block.** Output that arrives with pauses makes smaller blocks, and the saving shrinks with
  them. The blocks of `lz4_flex` 1.0.1, against those of the version before it:

  | Rows in a block | Size          |
  | --------------- | ------------- |
  | 256             | 20.7% smaller |
  | 64              | 13.3% smaller |
  | 16              | 7.5% smaller  |
  | 1               | 2.1% larger   |

  The first row is over 903 full blocks.
- **No test can notice `lz4_flex` moving its boundary of 65,535 bytes.** It was read from the source of both versions. A comment
  beside the tests says to check it again with every update.

### Resize: coalesce, do not window

Measured 2026-10-08: a full-scrollback reflow was ~100-190 ms at the 10k default and ~1-1.5 s at the
100k maximum; LZ4 added only ~25-50%. The cost is proportional to scrollback depth, not to the width
delta. The real defect was uncoalesced drags: the GUI sends one `InputEvent::Resize` per frame in which
the grid changes, and the PTY thread reflowed every intermediate size in order while processing no
output (a 60-column drag queued ~3.8 s of reflow at 10k). About 70% of reflow time was `Cell`
clone/drop and per-row image-cell counting (the counting existed when cells carried images; it is
gone with them).

- **Coalesce on the PTY thread**, where the backlog forms. A GUI-side debounce was rejected: it adds
  latency to every resize and cannot help a backlog that forms during a long reflow.
- **Order is preserved.** Only a `Resize` superseded by a later `Resize` is dropped; the first
  non-resize event ends the drain. The child only sees the applied size (`TIOCSWINSZ`), and a FREC
  recording holds one `PaneResize` for it.
- **Move, do not clone.** `reflow_to_width` consumes the rows it discards. (It once also skipped an
  image scan and recount when `image_cell_count` was zero; with no image in any cell there is
  neither. Placements follow the reflow through the remap instead, see "Graphics Placement Model".)
- Result: 26-67 ms per resize at 10k. Windowed reflow was not built: the default depth does not
  warrant it. At very deep scrollback, unpacking rows is the larger cost, so reflowing the compact form directly comes first.

Every width change reflows: font zoom, gutter toggle, pane split, zoom/unzoom, closing a pane, window
snap or maximize, and the Settings preview. Height-only changes do not.

## Orchestration Extraction (Task 122)

### What was actually wrong

`App::update` had grown to 3,132 lines, its `central_body` closure to 2,033, `widget.rs::show` to
1,882, and `write_input_to_terminal` to 1,226 lines with 17 parameters. The drift was entirely in the
frame path, with one nameable cause: **render-time state written during a frame purely so a consumer
outside any frame can read it, with no name, type or invariant.** The out-of-frame pointer-motion
repaint predicate needed toast phase, resize-HUD schedule, toast geometry, pane layout and gutter
widths, and each was cached ad hoc on `PerWindowState`.

Three lifetime classes were separated, because only one was unowned:

- **Intra-frame drains** (`take_frame_damage`, `take_chrome_damage`): drained by
  `freminal-windowing` synchronously after `update()`, reset-on-read. Left alone.
- **Cross-event-boundary reads** from the `CursorMoved` fast path between `update()` calls: given a
  type, `PublishedFrameState`. Each field reaches its final value at most once per completing
  `update()`, from one site; it is one frame stale by construction; an early-returning `update()`
  leaves the previous values intact.
- **Cross-module next-frame caches** on `PaneRenderCache`: noted, not restructured.

### Decisions

- **Modules designed as if they were crates.** Crate extraction needs maintainer sign-off and is
  deferred, not decided (see `DECOUPLING_FRAMEWORK.md`).
- **The `App` trait keeps `egui::Pos2`.** The app side converts to `freminal_common::geometry::Point`
  on entry. Changing the trait would widen a no-behaviour-change refactor into API design the egui
  decision has not been made for.
- **Neutral geometry is scoped to `panes/mod.rs`'s own math.** `Rect::contains` is inclusive on all
  four bounds: `split_rect` gives both halves the same boundary coordinate, and a half-open rule would
  make every split a one-pixel dead stripe.
- **`write_input_to_terminal` is not decomposed.** Its concerns are interleaved, and the apparent
  duplicate is a trap: `control_key` maps `Space` to `Ctrl(NUL)` and has a C0 table,
  `egui_key_to_terminal_input` maps `Space` to a space and has none, and both are right for their call
  sites. Characterisation tests pin the divergence (resolved since by Task 137, which deleted both). Its parameters were named
  instead (`InputCarryState`, `PaneFocus`). Task 137 later deleted both functions: every key is now
  encoded by `KeyEvent::encode` from a mode-free key event.
- **Success criterion: the pointer-motion pane-resolution chain is headlessly testable**, not line
  counts.

### Extraction that does not relocate makes the file bigger

Three subtasks extracted logic but left the new types and tests in the god file, which then grew. Each
was fixed by moving the concept to its own module (`pointer_motion.rs`, `frame_drain.rs`,
`terminal/frame_dirty.rs`) with visibility no wider than `pub(super)`. **An extraction is not done until
the extracted code has a home outside the file it came from.**

### Benchmarking pane resolution on a development laptop

The `pane_resolution_bench` IDs are nanosecond-scale: two pinned runs of the identical binary differed
by more than 15% on 12 of 39 IDs. They are good for algorithmic shape within one run and for
order-of-magnitude changes, not for a 15% gate; do not report per-ID percentage deltas.

---

## Render Performance: the Phase 0 / Task 121 outcome (Task 124.8)

### Why this entry exists at all

`Documents/DECOUPLING_FRAMEWORK.md` §2A is the source of truth for the
Phase 0 measurements, and Task 121's plan (retired; in git history) was
the work tracker. This entry exists because both are documents a future
reader has to know to go looking for, and because the durable lesson is not
in either one's conclusions — it is in **how often the conclusions were
wrong**.

### The direction, stated plainly

**Phase 0 weakened rather than strengthened the case for replacing egui in
the main window.** It was undertaken partly expecting to justify a rewrite.
It did the opposite.

The strongest maintenance argument on the table had been "we carry 13
undocumented assumptions about egui internals for an optimisation that never
fires". Finding 1 established that the optimisation never firing was a
**one-line bug** — `WindowEvent::RedrawRequested` drove every frame, egui-winit
reported it as input, and the chrome-input gate consumed that as evidence of
input, so the event that drove the frame disqualified that same frame. Fixed,
`ChromeMode::Replay` went from 0% to 100% duty cycle at idle, chrome
construction 69 us -> 10 us, total frame 434 us -> 376 us.

The performance case is spent. Idle was already 0.073% of a core; pointer
motion went from about 2% to about 0.08%. **Nothing measured justifies a
multi-version rewrite on CPU grounds.** The maintainer position at the end of
Phase 0 was _leaning against the rewrite, explicitly undecided_, and it rests
now on maintainability and undocumented-internals reliance, not speed.

### The inconvenient numbers, recorded deliberately

An entry that listed only the wins would misrepresent the method, so:

- **Task 121 closed with four of six issue #459 candidate items refuted by
  their own verification step.** The refutations were the deliverable, not a
  failure of it. A profiling task whose candidate list survives contact
  intact has probably not been checking.
- **Task 121 itself was closed as an umbrella**, not completed. It reached
  36 subtasks across seven groups, executed out of order, with much of
  Groups F and G predicated on a chrome cache that had since been disabled
  by default. It stopped working as a tracker and was retired to a
  historical record.
- **The chrome cache was re-disabled after being fixed.** Finding 1 made it
  engage and deliver; 121.32 then turned it off by default anyway, because
  `ChromeMode::Replay` skips _constructing_ chrome widgets and egui resolves
  hit-testing against the previous pass's widget set — so unbuilt widgets are
  uninteractable. That shipped as a tab-click and pane-border-drag regression
  in 0.12.0-beta.7. A measured, real speed-up was reverted for correctness,
  and that is the right trade every time.
- **Task 123's Obligation 2 verdict was itself wrong, and was corrected on
  2026-08-21** after the maintainer noticed that its two tests had assumed
  away the very mechanism they were meant to test. The corrected verdict was
  _partially refuted_: the symptom was real, but the accused predicate
  (`pointer_forces_full_present`) was innocent; the actual cause was the
  `Unchanged -> Full` fallback in `decide_frame_damage`.

That last item is the reason this entry is worded the way it is. **The
verification step caught a wrong diagnosis; then a human caught a wrong
verification.** Both layers were necessary, and a record that shows only the
successful refutations would teach the wrong lesson about how much to trust
a test that agrees with you.

### Durable principles

1. **Measure before optimising, and treat refutation as success.** Four of
   six candidates were wrong. The cost of checking was far below the cost of
   having "fixed" them.
2. **A test that confirms your hypothesis deserves more scrutiny than one
   that refutes it.** Obligation 2's first pass produced a comfortable
   confirmation by assuming away the mechanism.
3. **Correctness outranks a measured speed-up.** The chrome cache was faster
   and was still disabled.
4. **Justify render work on the right unit.** Task 123 found the waste is
   overwhelmingly **bandwidth** — roughly 350x the bytes for roughly 1.08x
   the calls. Call counts are the intuitive metric and were the wrong one.
5. **Docs describing a removed mechanism are worse than no docs.**
   `decide_frame_damage`'s comment still named a `pointer_moving` term that
   issue #459 had deleted, and it stated precisely the hypothesis under
   investigation — a reader checking the docs would have taken a false
   confirmation of a refuted diagnosis (fixed as 124.C1).

### The chrome cache: final disposition

The #436 chrome cache was removed (Task 124.5), not merely disabled. `ChromeMode::Replay` skipped
_constructing_ chrome widgets, and egui resolves hit-testing against the **previous** frame's widget
set, so unbuilt widgets were uninteractable. That shipped in 0.12.0-beta.7 as lost tab clicks and
inconsistent pane-border drags, worst while a TUI ran in a pane.

- **Hover is not evidence the cache works.** A `Replay` frame replays the cached texture, highlight
  included, so hover looks live while the widget set behind it is absent.
- **Input latency appears before dropped clicks.** A click that landed on a `Replay` frame waited for
  the next `Full` frame. If a cache is ever reintroduced, watch for latency first.
- **No scheduling policy repairs it.** The frame whose mode decides whether a click can land is the
  frame _before_ an event that has not happened yet. Three code-reading hypotheses were each disproved
  by one click test; measure this subsystem, do not argue about it.
- **The sound variant** (cache tessellated output while still constructing the widgets) has a measured
  ceiling of chrome construction 32.9 us plus tessellation 10.3 us, about 8% of a ~434 us frame. It was
  not built; it would bring back egui assumption A12.

### Candidates declined, refuted or never built

Recorded so they are not re-litigated; each stands on its own measurement.

| Candidate                                       | Verdict            | Why                                                                                                                                                                                               |
| ----------------------------------------------- | ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Incremental vertex-instance build (#459 item 3) | Refuted (Task 125) | Per-row instance counts are content-dependent, so one cell shifts every later row's offset; `deco_verts` is not row-major; a maintained offset index is the bug class of issue #432.              |
| ASCII / simple-text shaping fast path (item 4)  | Dead on arrival    | ASCII does not imply "cannot ligate" (`->`, `=>`, `!=`), so the only safe gate is `ligatures == false`, which is not the default. The surviving lever was the run-level shaping cache (Task 124). |
| Compute-dispatched buffer clear (item 6)        | No freminal lever  | freminal issues a plain `glClear`; the compute clear is Mesa radeonsi's internal fast-clear. The clear is load-bearing: default-background cells emit no quad because the clear paints them.      |
| `wayland_client_handle` call frequency (item 7) | Not actionable     | freminal fetches the handle once per window; the callers are in calloop-wayland-source and winit, and the sample share was suspect.                                                               |
| Per-`CursorMoved` `Vec` allocations             | Refuted            | `layout()` + `iter_panes()` cost ~22.8 ns at one pane, ~1.4% of the residual they were blamed for.                                                                                                |
| Unbounded suppressed-pointer fallback           | Rejected           | Driven by `Context::repaint_causes()`, it depends on five egui internals, two of them present-day holes, for ~0.075% of a core over the 500 ms fallback.                                          |
| Config kill switch for pointer suppression      | Rejected           | It ships two code paths and tests neither. Scheduling behaviour is not a user toggle; the remedy for misbehaviour is fix or revert.                                                               |

A CPU meter cannot discriminate between vetoed and unvetoed pointer paths (a ~1.1% burst lasting a few
hundred ms averages to 0.1-0.2%). Use the `frame-profiling` counters.

---

## GL Call Boundary and Measurement Harnesses (Task 123)

### Why a concrete `Gl` facade

`glow::HasContext` is sealed: it is implemented only for glow's own `native::Context`, so a recording
wrapper cannot implement it. The facade is a concrete `Gl<'a>` over an internal `Real` / `Recording`
enum, never a trait object or a generic parameter; a trait would have forced generics onto about 52
`&glow::Context` parameters, and the enum keeps the `Real` arm monomorphic.

The call surface is frozen in `gl_facade/surface.rs` (`GL_CALL_SURFACE`: draw, state and upload calls
plus the timer-query and capability calls added by Task 125). A test walks the `freminal` crate and
fails if `HasContext` is mentioned outside an allowlist, in both directions, so a new raw call fails and
a stale allowlist entry fails.

Known boundary: `freminal-windowing` still calls `glow` directly (`GlState::clear`, `clear_scissored`,
the offscreen context, the GPU timing source). The guard cannot see it, and the recording log omits two
zero-byte calls (`clear_color`, `clear`) on every `Full` frame. Extending the facade needs either
exporting `Gl` from a lower crate or duplicating it, and is worth it only for a measurement that needs those calls.

### Zero cost is verified by reading assembly, not by benchmarking

The facade adds at most one pointer load in front of an indirect jump into the driver; a Criterion
benchmark could only fail to detect that. `assets/ci/check-gl-dispatch-codegen.sh` builds
`gl_facade/codegen_probe.rs` (`gl-codegen-probe`) at `--release` and fails on conditional control flow
in the emitted bodies. The realistic shape (build the facade once, make several calls) is folded by LLVM
into an alias of the direct-call version. It is a manual script, not a `#[test]`, because it is
toolchain- and architecture-specific. A default build pins `size_of::<Gl>() == size_of::<&Context>()`.

### Phase 1: the recording harness

The `Recording` arm fabricates handles, needs no GPU or display, and runs in the normal four-platform
test matrix. Its tests are gated on `gl-recording` and run in CI only because `xtask test` passes
`--all-features`; if that flag is dropped the harness stops running and nothing fails.

Reference data (80x24, bundled font, `pixels_per_point = 1.0`):

| Workload            | Calls | Draws | State changes | Uploads | Bytes     |
| ------------------- | ----- | ----- | ------------- | ------- | --------- |
| One-time init       | 261   | 0     | 30            | 2       | 96        |
| Full redraw, steady | 52    | 2     | 21            | 4       | ~200,000  |
| Cursor-only, steady | ~48   | 2     | ~19           | ~2      | ~576      |
| Toast present       | 121   | 4     | 41            | 10      | 4,658,448 |

A full rebuild costs roughly 350x the bytes of a cursor-only frame for roughly 1.08x the calls: the
cursor-only path is a bandwidth optimisation, not a call-count one. Call count is independent of grid
size; only instance count and bytes scale. The harness drives the renderer below the GUI layer, so it
measures what each path costs, not which path a frame takes.

### Phase 2: the pixel harness

- Linux-only. winit has no headless backend and the CI `test` matrix does not run under Nix, so the
  harness has its own `gl-pixel` dev shell and an advisory `.github/workflows/gl-pixel.yml` (weekly plus
  manual), not a job in `nightly.yml`, where a rasteriser change could block a release.
- `glPixelEnv` (llvmpipe) is set in the `gl-pixel` shell only, never in `default` or `ci`: in `default`
  it forced every interactively run freminal onto the CPU rasteriser.
- The tolerance is exact, decided before any golden existed. A golden is only comparable on the
  rasteriser that captured it (the `.renderer` sidecar); llvmpipe numbers are never performance
  evidence.
- `freminal-windowing/src/frame_paint_harness.rs` runs egui's head/band/tail split on an offscreen
  surface with a caller-chosen buffer age, which is what makes the real double-buffered case (age 2)
  testable.

### What the harnesses still leave open

- **A see-through pane in a partial frame.** With `background_opacity` below 1.0, a pane must blend over cleared pixels and not
  over what an earlier frame left there. The clear is tested with a shape egui paints
  (`a_taken_frame_scissors_the_clear_to_the_redraw_region`), and no test was found that does it with a real pane.
  `pane_surround/pixel_harness_tests.rs` can: it draws real panes through the real frame painter, but its one see-through test
  presents the whole frame. Write it before the next change to the paint callbacks or to the partial clear.
- **Making `gl-pixel.yml` a required check is owed, not just possible.** It is meant to become one after a recorded period of
  stability. No such record was found. Whether it is required today is in the branch-protection settings on GitHub and cannot be
  read from the repository. Find the cause of any flake first; never widen the tolerance or add retries.
- **The pointer workload was never compared with the other terminals** ("inconclusive" in Task 125's table). Run it if someone
  reports what moving the pointer costs.

## Damage Model (Task 124)

The rules live in the `freminal-damage-model` skill; this records why the model has this shape.

### A bool cannot cross a many-producers-to-one-consumer boundary

The dirty signal was collapsed to a `bool` at four places between the buffer and the GPU. The emulator
computed an accurate content diff and the GUI discarded it for `Arc::ptr_eq`, because a sticky
`content_changed` bool went stale across the roughly 14 snapshots published between rendered frames. A
monotonic counter compared against a baseline the consumer holds cannot be lost by a skipped frame.

### Per-row content epoch

- It lives on the merge output (`MergeCache::row_epochs`), not on `RowCacheEntry`: URL refinement is
  applied at merge time and never written back, and per-row counters over an absolute-indexed cache
  alias when the window slides.
- One globally monotonic `u64` on `Buffer`, deliberately not a content hash: a collision is an
  under-report, and an under-report is silent visual corruption. The stamp can only over-report.
- `Row::dirty` means "was written to"; the epoch means "actually changed". Full-screen TUIs rewrite
  identical bytes by idiom.
- The basis is `chars`, widths, post-refinement `tags`, `line_width` and the row's placement marks,
  compared in one choke point (`RowRenderBasis::row_renders_identically`). A placement is held only
  by the placement store, so no cell shows its change; each row a placement covers carries a mark
  of it. A mark is the placement's instance, revision, resolved origin row and column, size and
  clip (the rows it covers include the spill row for a `Y` offset); a Unicode placeholder run on
  the row carries a mark of its virtual placement (instance and size), its tile and its cells. The
  marks are compared as whole values in creation order, with an absent row equal to an empty one.
  Compare literally: an omitted field is corruption, a field that does not matter only costs a
  repaint.
- Only under-reporting is dangerous, so every "does not bump" test needs a "does bump" control.
  `debug_verify_epochs` is an always-on `debug_assertions` oracle for the carrying direction.
- Accepted over-reporter: an alternate-screen round trip restamps every row (a per-buffer merge-cache
  stash was declined because an incorrect stash under-reports).

### The two missing states

- `PaneFrameDamage::Region(Vec<PaneDamageRect>)` carries rects, not one bounding box: a bbox is lossy
  (rows 3 and 40 would present the 37 between them). An empty rect set is reported as `Full`.
- `FrameDamage::None` still runs egui's UI pass but skips tessellation, clear, paint and swap, and
  records no `DamageHistory` entry.
- `VertexRebuild::Bounded` bounds the present, not the upload. `upload_verts` writes whole buffers,
  because no instance buffer has a fixed stride per row (see "Fixed-stride relayout" under Task 125).
- Selection and hover damage are cached in screen-row space, because buffer-absolute and snapshot-row
  spaces alias when the window moves. Hover tint is baked into the background buffer.
- Search crosses the terminal/chrome split: the framebuffer is one surface, so search highlight rows
  and the floating search-bar bounds (plus egui's popup shadow margin) are composed into `FrameDamage`.
- Cursor damage is the extent of the quad actually drawn, old and new, never the real cursor row. With
  the cursor trail the quad is painted at a fractional, animated position, so a bound derived from the
  cursor's cell misses the pixels drawn last frame. Each quad is its own cell-sized rect, and the
  previous quad is damaged on every frame, content-changing and cursor-only glide frames alike.

### Partial present was inert, and three defects hid behind it

`decide_partial_present` required `buffer_age() == 1`. A double-buffered GPU surface reports 2 in
steady state, so on real hardware the path was taken 0 times in 8,160 frames; llvmpipe reports 1,
which is why a first, llvmpipe-contaminated measurement concluded the gate was open.

- Windowing owns the staleness arithmetic: `DamageHistory` unions the current damage with the previous
  `age - 1` frames and publishes one bounding `PresentRegion`. The app emits rects and never learns
  `buffer_age`. `age == 0` or history deeper than retained falls back to `Full`.
- Every egui primitive's clip rect is intersected with that region (head/band/tail chrome painted
  unconditionally, and the opaque `CentralPanel` erased everything outside the band).
- The clear is scissored to the region, not skipped: skipping it makes translucent content blend
  against stale pixels (`a*fill + (1-a)*stale`).
- The app's full-draw paint arm reads the same `PresentRegion` through one helper as the partial arm.
- One region governs clip, clear, draw and present. Multi-rect scissoring is a later optimisation to
  justify by measurement.
- Result (AMD GPU, Hyprland, sustained output): `buffer_age()` is 2 on every query and 86-88% of frames
  take the partial path, with no corruption.

The clear itself is not removable: it is two zero-byte calls on a fast-clear path. Painting every cell
opaque would delete window transparency (Task 34), an alpha-zero quad writes nothing under blending, and
disabling blending breaks the image and shader layers.

### Pointer motion and PTY mouse reports are separate axes

A mouse report used to be encoded only inside the frame path, masked by `mouse_tracking_active` forcing
a repaint on every motion event.

- Reports are emitted from a synchronous, PTY-agnostic `freminal-windowing::App` hook
  (`pty_mouse_report.rs`), independent of scheduling; one physical motion produces at most one report.
- Held-button state is window-owned; per-pane state could strand a press across a focus or tab change.
- Repaint suppression is positional (content cell, gutter row, scrollbar hit rect, outside, unknown),
  not a bool: a scrollbar A -> B move is `true -> true` as a bool but still needs a repaint. Missing
  geometry resolves to unknown and forces a repaint. A drag always forces.
- Result: a pointer over `btop` gave 920 events/s, 99.89% suppressed (~4.9 fps, btop's own redraws).

### Shaping: run-level cache

The line cache is keyed by line index, so a one-line scroll missed every line although 23 of 24 rows
were byte-identical. `ShapingCache` also holds a content-addressed run cache keyed by exact
`(FaceId, LigatureShaping, run text, per-character widths)` (exact equality, not a hash; widths joined
the key because equal text with different grapheme widths aliased). Two generations, rotating only on
miss-bearing calls; templates are shaped at column 0 and rebased on a hit. A one-line scroll went
975.7 -> 198.4 us.

### GPU buffer orphaning

`upload_verts` orphans small payloads only above `SMALL_UPLOAD_ORPHAN_THRESHOLD_BYTES` (4 KiB, a bound,
not a measured optimum). `glBufferSubData` is synchronous with respect to prior GL commands, so skipping
the orphan cannot tear; issue #432's corruption was CPU-side offset bookkeeping.

## Performance Parity and the `RowStore` (Task 125)

### Parity verdicts

Measured against WezTerm and Ghostty on a Radeon RX 7900 XTX under Hyprland, 10 workloads; the protocol
is in `PROFILING.md`. A gap is material only if the bootstrap 95% CI of the paired task-clock delta
excludes zero and the median delta is at least 0.5 ms per wall-second.

| Candidate                             | Verdict      |
| ------------------------------------- | ------------ |
| Idle / cursor-blink / retained chrome | refuted      |
| Fixed-stride per-row uploads          | refuted      |
| Incremental CPU row construction      | refuted      |
| Persistent GPU buffers                | refuted      |
| Scheduling / wakeups                  | refuted      |
| Presentation / compositor             | refuted      |
| Scroll-aware row reuse                | refuted      |
| Scrollback eviction                   | confirmed    |
| Pointer workload                      | inconclusive |

`sustained-output` was 428.9 ms/s against 19.9 (WezTerm) and 37.1 (Ghostty): 96.5% of samples were in
`memmove` under `Vec::drain` in `Buffer::enforce_scrollback_limit`. Once scrollback is full, every line
feed shifted ~20,000 entries.

### Fixed-stride relayout (refuted)

Do not revive it without new evidence. If it is revisited: fixed stride beats a maintained offset table
(the table must be invalidated on every per-row content, format and blink-visibility change); padded
slots must emit no fragments, because `DefaultBackground` means "leave pixels untouched"; `deco_verts`
keeps its cursor-quad-last invariant, which makes the cursor-only patch offset stable.

### Scrollback eviction and the `RowStore`

- Rows were addressed by physical position in three manually synchronised `Vec`s (`rows`, `row_cache`,
  `row_block_map`), so front eviction shifted storage and every holder of a row index had to be
  rewritten or silently drifted (selection, DECSC, kitty placements). Batched eviction was rejected: it
  stays O(retained), loosens the exact limit and keeps the drift bugs.
- `RowStore` keeps the three `Vec`s with a shared moving `head` plus a `base: RowNumber`. Eviction
  replaces slots with placeholders and advances `head` and `base`; it compacts at `max(live / 2, 64)`
  dead slots. `VecDeque` was rejected: flatten needs single contiguous `&mut` slices.
- `RowNumber(u64)` is never reused. RIS and ED 3 advance `base` rather than resetting it; the alternate
  screen's namespace starts at `1 << 63`. Width-changing reflow installs rows at the old `next_number()`
  and returns a `ReflowRemap` for prompts, blocks, saved cursor and image placements (every
  protocol's, which follow their origin cell); anything not remapped falls below `base` and is
  detectably invalid instead of aliasing.
- Cursor position and `scroll_offset` stay screen-relative; prompts, block rows, placement origins
  and GUI selection/search anchors are logical.
- Search staleness is keyed on `BufferExtent { row_base, total_rows }`, because a sum does not change
  across ED 3.
- Result: a 200-line burst at capacity fell from 4.39 ms to ~118 us; eviction no longer scales with
  retained rows. `sustained-output` became 8.9 ms/s versus 19.2 and 37.5.

Task 159 extended this to the GUI's own anchors; see "GUI Anchors Follow Reflows (Task 159)".

### Benchmark-validity cautions

- `sustained-output` repeats `seq 1 200`, so the screen is identical after each burst and row epochs
  make Freminal paint almost nothing. `sustained-output-varying` (`seq n n+199`) removes that effect;
  Freminal still used the least CPU and GPU of the three.
- An OSC 133 workload exercises blocks reliably only if the marks carry freminal's `aid=freminal-<n>`
  identifier: unprefixed marks build blocks only until freminal's own markers appear in the pane.

---

## Unicode Width and Segmentation (Task 134)

Ordinary text is split into cells exactly per the kitty text-sizing spec's algorithm ("The
algorithm for splitting text into cells"). An application predicts where the cursor lands from
that algorithm, so a terminal that splits differently desynchronises the cursor. The rule tables
and per-rule behaviour are in `KITTY_PROTOCOL_REFERENCE.md`, "Splitting text into cells"; the
version policy is in the `freminal-unicode-tables` skill.

### Positional, per code point, no anchor state

- Each code point is handled against the _previous cell_: the cell at `x - 1` on the cursor's row,
  the last column when pending-wrap, or the last cell of the row above at the start column of a row
  that soft-wrapped into this one. Under DECLRMM the start column is the left margin, and a cursor
  there on a row that did not soft-wrap (a hard line break) has no previous cell; see
  `KITTY_PROTOCOL_REFERENCE.md`, "Splitting text into cells", difference 3.
- Nothing remembers "the last cell written". Clusters therefore continue across reads and across an
  SGR, and cursor motion needs no reset. Segmenting inside one `Data` chunk was the original defect:
  a mark, VS16, ZWJ tail or SARA AM arriving in a later read became its own cell.
- A stored `TChar::Space` (erased or written) is a previous cell; only positions past the row's
  stored cells have none. This differs from kitty and is intentional: freminal cannot tell an erased
  cell from a written space without a new representation, and attaching is the safer result.
- Under DECLRMM the soft-wrap start column is the left margin. Column 0 outside the margins has no
  previous cell, because text never wraps to it (the spec and kitty are silent; kitty has no
  margins).

### One replaceable module; tables generated, not wrapped

- `freminal-common/src/buffer_states/unicode_cells/` owns every Unicode decision: code point width,
  discarded code points, the UAX #29 boundary, the VS15 / VS16 / SARA AM effects, the 256-byte cell
  cap, lossy decode, and the segmenter. Nothing else calls `unicode-segmentation`; the upstream
  algorithm is volatile, hence one module.
- Widths come from tables generated by `cargo xtask unicode-tables` from vendored UCD files. The
  output is committed, and a drift test regenerates it in memory and asserts byte equality.
- _Rejected: wrapping `unicode-width`._ Measured against the spec's rules at Unicode 17, 5,531 of
  1,111,933 code points disagreed (lone regional indicators, 438 marks, 4,054 non-marks given 0,
  `U+17D8` given 3, 1,027 code points unassigned at 17 but wide at 18), and `UnicodeWidthStr`
  applies script-ligature rules. Overrides plus a mark table would be larger and less auditable than
  a standalone table of about 462 ranges. _Also rejected:_ `unicode-properties` (Unicode 18) and
  `unicode-general-category` (Unicode 16, misses 42 marks).
- Width follows the spec's priority order: regional indicators 2; East Asian `W` / `F` 2;
  emoji-sequence leads 2; marks (`M*`, `Cf`, emoji modifiers) 0; everything else 1. A cell is never
  wider than 2 (`CellWidth { Single, Double }`).
- VS16 widens only when the cell's text ends in a `Basic_Emoji ... FE0F` code point; VS15 narrows
  only when it ends in a `Basic_Emoji`. The sets come from `emoji-sequences.txt`, not
  `emoji-variation-sequences.txt`, which would widen the keycap bases (`#` + FE0F stays 1). Both
  selectors test the last code point, per the spec.
- Two deliberate width differences from kitty (the full list is in `KITTY_PROTOCOL_REFERENCE.md`):
  `U+1160` and `U+FFA0` are width 1 per the spec text (kitty's generator gives 0); VS15 after a mark
  keeps two columns, because the last code point is the mark (kitty tests the base).
- `unicode-segmentation`'s `GraphemeCursor` misses the boundary after a Prepend character when the
  next code point is handed over alone, so the cell's last code point is handed over together with
  the new one, pinned by a test. All 766 `GraphemeBreakTest.txt` vectors pass. A test requires the
  tables' Unicode version to equal the segmentation crate's.

### Width is stored once, on the cell

- `Cell` carries `role: CellRole` and `width_source: WidthSource { Natural, Explicit }`. The enum
  replaced an `is_wide_head` / `is_wide_continuation` bool pair that could represent an impossible
  state. `Explicit` is what OSC 66 `w=` sets, and the VS / SARA AM rules leave it alone.
- The snapshot carries `visible_widths` parallel to `visible_chars`; the row cache stores widths as
  wide-head indices, so an all-narrow row allocates nothing; the search corpus carries the same
  widths. Every GUI-side recompute was deleted, and `unicode-width` left the workspace.
- A cell's stored width, not anything recomputed from its text, is what a row lays out.

### Long clusters: a per-pane cluster table, `TChar` stays `Copy`

- `TChar` is 16 bytes: tag, 14 inline bytes, length. Cell text over 14 bytes is
  `TChar::Cluster(ClusterId)`, an id into a per-pane, deduplicated table shared by both
  screens, read by a snapshot through a cheap view. The natural width is packed into the id's top
  three bits, so code that writes cells without the tables (REP, DECALN) needs none. The table was
  built append-only and a reset keeps it, because snapshot-side holders of ids outlive RIS; entries
  no row holds are now freed by a sweep ("Cluster Table Reclamation (Task 193)").
- Caps: 256 bytes per cell, 1 MiB of cluster text per table, 65,536 entries (the entry cap binds for
  15- and 16-byte clusters). A full table costs 5–7 MiB per pane. Past a cap, new long clusters in
  that pane are drawn as U+FFFD, stored inline in the cell. A later sweep frees room for clusters
  written afterwards; it cannot restore a cell already holding U+FFFD, which needs a redraw.
  Multicell text has its own budgets (Task 104).
- Copy-on-write copies the entry list once per snapshot cycle while the table grows: O(n) per cycle,
  bounded by the cap, accepted. Paged storage (fixed-size shared pages) is the answer if a profile ever shows the copy.
- _Rejected: `TChar::Cluster(Arc<Box<str>>)`._ It removes `Copy`, and measured 2.5–5x on hot paths
  (`bench_visible_flatten` +495%). _Also rejected: `Arc<str>`_, which makes `TChar` 24 bytes.

### Ordinary-text conformance

- _Invalid UTF-8_: each maximal subpart becomes one U+FFFD and the valid text either side is kept
  (the whole chunk used to be dropped). Truncated tails are held back for the next read.
- _Discarded code points_ (never cells): NUL, `Cc` including the UTF-8 encodings of U+0080–9F, and
  the 66 noncharacters. The unassigned C0 bytes are ignored in ground state; CAN and SUB still
  cancel sequences.
- _DECAWM off_: a cluster that does not fit is drawn at `limit - width` and the cursor ends
  pending-wrap, so a wide cluster with one column left covers the last two. The old behaviour
  discarded the rest of the text. xterm differs only by dropping a wide cluster that does not fit;
  the spec and kitty are followed.
- _Widening attach in the last column_ (DECAWM on): the old cell is blanked, the row is marked
  soft-wrapped, and the widened cluster is written on the next row; with DECAWM off, or when no line
  feed is possible, it is written over the last two columns with pending-wrap. The attach returns
  what it actually stored (`AttachOutcome`), so REP repeats only what was drawn, at the width drawn.
  An attach does not honour IRM: a widening VS16 overwrites the next cell, as kitty does.

### Rendering whole clusters

- The shaper receives every code point of a cell, width on the first and 0 on the rest, so column
  arithmetic is unchanged. The first code point picks the face and the cluster is shaped as a unit.
- Placement rule (spec-silent, chosen for grid integrity): a cell's first glyph is always drawn; a
  further colour glyph never is, so an unfused ZWJ sequence shows its first component; a further
  non-colour glyph is drawn only if its pen position is strictly inside the cell's columns. Drawing
  the parts side by side spilled into neighbouring cells.
- Glyphs are clipped to the cell's vertical extent, so tall stacked marks lose their tops. A program
  that needs the room uses OSC 66 `s=2` (Task 104).
- ASCII runs are hashed as length-prefixed byte slices: a per-`TChar` dispatch was latency-bound on
  the hasher's dependent multiply chain.

### Benchmark method

The gate was 5% on hot-path groups, confirmed on re-run on a quiet machine, with the base
re-captured beside the change and identical sample settings on both sides. These findings recur:

- _glibc's dynamic trim threshold._ Benchmarks that drop and rebuild a `Buffer` every iteration
  measure the allocator as well as the code: glibc raises the threshold to the largest chunk freed
  so far. Shrinking `TChar` from 18 to 16 bytes made the largest chunk smaller (9.97 against
  10.49 MB), so each drop trimmed and re-faulted the heap: `insert_chunks_1000_combining` read
  +25–28% at equal instructions, page faults 4.16 M → 8.32 M, against about 124 k for every build
  with `MALLOC_TRIM_THRESHOLD_=2147483648`. Procedure: pin that value identically on both sides,
  also run unpinned, and confirm the pin moves only the allocator-sensitive rows (a shift over 5% on
  any other row means the pin may hide a change). See `PROFILING.md`, "Allocator-sensitive
  benchmarks". It has no real-use effect: freminal trims only once per quiet settle after idle
  compaction, sets no `mallopt` values, and no steady path frees and rebuilds a multi-megabyte
  allocation.
- _`iter_batched` drops its input inside the timed span._ Alt-screen leave spent about 85% of its
  timed region in `Vec<Cell>` drop; such rows use `iter_batched_ref`. Instruction counts
  (`perf stat -e instructions:u`, fixed iteration budget) are repeatable under load where wall time
  is not.
- _A store-forwarding stall._ Building an inline `TChar` on the stack (narrow stores) and moving it
  into the vector (wide loads) stalled 76% of the hot closure's samples; the constructors write the
  value in the vector's storage.
- _`RowCacheEntry` is pinned at 152 bytes or less._ It is copied on every eviction and push; growing
  it to 176 bytes cost 16% more bytes copied and 27% more L1 misses on `seq_200_burst`. Optional
  fields are `Box<[T]>`, which allocates nothing when empty. A test pins the size.
- Layout and allocator noise sits at 3–7% on some rows. Where instructions are equal or lower and
  the sign flips with `GLIBC_TUNABLES`, the cause is code layout or heap state and is not chased
  (example: a byte-identical `shape_visible_cache_hit` whose start address mod 64 moved).
- Result: `seq_200_burst` −11%, eviction rows −11% to −22%, dirty snapshots −17% to −42%. The one
  real cost, the cluster shaping row (+24%, about 70% more code points shaped), is accepted.
  Compacted scrollback memory fell about 6% from the 16-byte `TChar`.

---

## Kitty Graphics Protocol Conformance (Task 135)

The spec decides behaviour; kitty's source is read for observable behaviour only, as a tie-breaker
where the spec is silent (GPLv3: prose, no code). Every accepted difference is listed in
"Documented differences from kitty (graphics)" in `KITTY_PROTOCOL_REFERENCE.md`; the reasons are
here.

### Replies

- **No id, no reply.** A reply is built only when the client sent `i` or `I`; with neither, every
  action is silent, errors included. Replying `i=0;...` (the old behaviour) told a client nothing
  and polluted the input of programs that never asked.
- **One typed error, one reply path.** `KittyGraphicsError` has one variant per wire code and its
  `Display` is the wire text; a single reply function owns the `q` policy (`q>=1` drops `OK`,
  `q>=2` drops errors). Reply strings used to be literals with `q` re-implemented at each site. Only
  the code before the colon is contract.
- **`i` and `I` together is `EINVAL`**, checked first on every action. For a chunked command the
  first chunk's ids and `q` apply, replaced by the last chunk's `q` when non-zero.
- **Parse errors in the control data stay silent**, as in kitty.
- **Invented codes removed** (`EPERM`, `EIO`, `ENOTSUP`); `ENODATA`, `EFBIG`, `EBADPNG`, `ENOMEM`
  (PNG over the dimension limit) and `ENOSPC` (frame pool) added. `EILSEQ` is not sent: a
  continuation's target cannot vanish between chunks in this model.
- **The host-medium collapse stays.** Every `t=f` / `t=t` / `t=s` failure, decode errors included,
  answers one `EBADF`, so a remote party cannot tell "exists and readable" from "missing"
  (`freminal-trust-boundary`). kitty reports a decode failure of a file it read as `EBADPNG`
  (accepted divergence).

### Image ids: two spaces separated by range

Kitty client ids are the store keys `1..=u32::MAX`; the process-global counter used by sixel,
iTerm2 and id-less kitty images starts at `2^32` (`FIRST_AUTO_IMAGE_ID`). A client `i=` can
therefore never overwrite another protocol's image, and the store key equals the id the client
sees. An `I`-only transmit takes the smallest unused client id in that store, so the echoed `i=` is
always a `u32`.

- _Rejected: a per-store `u64` allocator._ One pane's primary and alternate stores could hold the
  same id, which the GUI could tell apart only by `Arc` address (an ABA hazard).
- _Rejected: a client-id to internal-id map._ The placeholder path would have had to translate ids.
- A re-transmit of an existing id frees the old image's placements, frames and animation state
  before the new data is validated, so a failed re-transmit leaves the id gone (kitty's order).

### Transmission and limits

- **`a=q` runs the whole load** (consent, medium, `S` / `O`, inflate, decode, limits) and stores
  nothing; a marked `t=t` file or `t=s` object is consumed as for a transmit.
- **10,000 px per side** (`EINVAL` for raw formats; PNG is checked in its header through the
  decoder's limits, `ENOMEM`, before any allocation).
- **`f=100` is PNG only.** The decoder used to sniff GIF, JPEG and WebP too, which widened the
  decoder surface reachable from terminal output.
- **`o=z` inflates to at most the size the other keys imply**: `s*v*bpp` for raw (longer is
  `EINVAL`, shorter `ENODATA`), `S` for PNG (the data cap when `S` is absent; kitty assumes 100 KB).
  A compressed stream is not bounded by the pixel count, so a file read under `o=z` is bounded by
  `S` and the file cap only.
- **`S` / `O` for files**: nothing is allocated from `S` before the read confirms the bytes exist;
  a short read or an offset at or past the end is the collapsed `EBADF`.
- **Data cap 400 MiB**, kitty's 400,000,000 bytes; the difference is under 5% (accepted).
- **Shared-memory names follow the spec**: with or without a leading `/`, passed unmodified to
  `shm_open` (kitty restored this for sandboxed macOS clients). Empty, NUL, a `..` component and a
  name over the platform maximum are refused; the `..` rule is defence in depth (accepted
  divergence).
- **Quotas.** Base images evict at 320 MiB (unplaced transient, unplaced persistent, then placed,
  oldest first). Animation frames do not: kitty refuses a new frame with `ENOSPC`, so freminal does
  too, and frame data never evicts other images.
- **Indexed formats `f=8` / `f=16`** are stored as indices and resolved to RGBA by the GUI at upload
  from the pane's current colours, re-uploaded when they change. Index 254 is ANSI blue (freminal
  has no URL-hover colour). A cursor-colour change while a visible indexed image exists forces a
  whole-pane rebuild; bounding it to the image quads was classified BOUNDABLE-WITH-WORK and
  declined, because OSC 12 is rare and the signal is gated on indexed images.
- **The `a=q,e=` feature query** reports only keys freminal supports, default-valued keys omitted.
  `t=f` / `t=t` / `t=s` are reported only while `[security]` allows kitty file transmission
  (truthful capability; kitty reports them unconditionally).

### Host files

- **Deleting a marked `t=t` file is attempted whenever the open succeeded**, whatever the read's
  outcome (kitty's behaviour); not when policy refuses before the open or the open fails. The
  attempt can fail and the file then stays: on Unix when `unlinkat` fails (for example the parent
  directory is not writable) or the entry changed after the read, on Windows when `DELETE` access
  is refused (below). A failed deletion is logged and does not affect the data already read.
- **Windows** opens without delete-on-close (it cannot be withdrawn once the open succeeds),
  rejects a non-regular or reparse-point handle, requires `GetFinalPathNameByHandleW` to equal the
  canonical path exactly (case-sensitive on purpose: a false mismatch costs a refused read, a false
  match could accept a swapped entry), then marks that same handle for deletion after the read. A
  refused `DELETE` access falls back to a plain read that is never deleted. Unix is described under
  "Security Defaults and Disclosure (Task 148)".

### Animation

- **Seek is a one-shot, not a sticky current frame.** `a=a,c=N` used to re-snap the GUI clock every
  tick. Seeks, loop resets and frame deletions are one-shot events the tick consumes once;
  deletions are a bounded history (8) replayed in order, past which the clock resets to frame 1.
- Gapless frames are skipped in playback; a new frame without `z` gets 40 ms; playback advances one
  gapful frame per tick with no wall-clock catch-up (kitty's scan advances one per scan).
- `d=f` / `d=F` delete frame `r` and renumber later frames; deleting the root promotes frame 2.
- Cost: the one-shot machinery first measured +28% on `image_animation_tick`. Borrowing the control
  instead of copying it per image per tick, short-circuiting when no generation changed, and
  computing gaps only when a frame is due brought it to +3%. The gap is not cached in the clock: a
  stored gap can change with no generation change.

### A dropped chunk must not leave a transfer receiving

An oversize `_G` APC is dropped by the parser before the handler sees it, so a chunked transfer used
to stay receiving and the next chunk was appended after a hole. Only the parser knows a drop
happened, so it emits a payload-free `KittyGraphicsDropped` at the terminator; the handler answers
`EFBIG` under the transfer's ids and `q` and swallows the tail. The same applies to a `DCS tmux;`
wrapper over its cap and to a payload dropped for tmux nesting depth. The detectors scan a bounded
prefix (4096 bytes) and replay it through a parser seeded with the S8C1T / DECANM state in force,
so they report a drop exactly where the real parser would have run the chunk.

### Window and cell size

- `CSI 14 t` is the pane's **text area** (`rows*cell_h` by `cols*cell_w`), answered on the PTY
  thread so it precedes a following DA1. `CSI 14;2 t` and `CSI 15 t` are the window and screen in
  **physical** pixels, answered by the GUI. The parse table used to be reversed and answered in egui
  points.
- `TIOCGWINSZ` pixel size is always `cols*cell_w` by `rows*cell_h`; a dimension over `u16::MAX` is
  sent as 0 rather than failing the resize.
- **The cell size is `Unknown` until the GUI's first resize** (`CellSizeKnowledge`): until then the
  size reports, DECCOLM and the XTSMGRAPHICS sixel geometry answer 0 or their failure status rather
  than computing from an invented 8x16. Image layout keeps the 8x16 fallback. Rejected: staying
  silent until known, and answering from the placeholder.

### Conformance and fuzzing

`freminal-terminal-emulator/tests/kitty_graphics_conformance.rs` is written from the spec.
Host-media limits are unreachable from raw-stream fuzzing under `--sandbox none`, because the stream
chooses its own paths, so `terminal_state_host_media` builds the commands itself and names only
files and shm objects inside a per-iteration private fixture; raw-byte path traversal is
deliberately not fuzzed by it.

### Codegen-only regressions

Two `instanced_bg*` regressions (+20%, +8%) came from inlining flips, not new work: crate-level
inlining of the colour conversion changed, and `f32::mul_add` compiles to a software `fmaf` on the
target. The conversion is a private `#[inline]` core behind an `#[inline(never)]` public wrapper,
and a run's colour is converted only when it changes. `suboptimal_flops` is a hard lint and
`inline_always` is denied, so neither is suppressed.

---

## Graphics Placement Model (Task 136)

### Why a placement store, not cell stamps

A kitty placement used to be stamped into the cells it covered, one placement per cell. That made
the text and image models one: writing text or erasing destroyed tiles (the spec says only ED 2 and
the delete commands affect graphics), two placements could not overlap, size and display mode were
shared per image, and a z-index could only order images among themselves. A placement is now a
record in a per-screen `PlacementStore` (`freminal-buffer/src/placement_store.rs`): an anchor, its
own size, z-index, crop, sub-cell offset and a clip. Text and erases never read it. The anchor is a
stable `RowNumber`, so a placement stays on its text through scrollback eviction and reflow.
`Cell::image` is deleted outright (`size_of::<Cell>()` 72 to 64).

### The six rulings

- **Sixel and iTerm2 use the store too (one model).** One snapshot list and one draw path beat a
  second cell-tile path kept alive for two protocols. A per-protocol policy keeps their old
  observable rule (text or an erase over any covered cell deletes the whole placement and frees its
  data), because those protocols have no delete command and users rely on the image going away.
- **Reflow: the anchor follows its origin cell.** The spec is silent and kitty has no clear rule (a
  width change leaves placements at their numeric position). Following the cell is how prompts and
  command blocks already move, and the image keeps its size and is clipped at the right edge.
- **Caps with eviction of the oldest.** Terminal output can create placements without limit (a put
  with no placement id adds one each time), so the store holds at most 4096 real and 4096 virtual
  placements. Refusing (`ENOSPC`) would break a long-running viewer that re-puts an image; evicting
  the oldest is the model the image data already uses. The cap is not configurable.
- **Background opacity applies to default-background cells only.** Checking kitty showed it does
  exactly this; the original per-cell fill under every background was a freminal invention that
  tinted explicit backgrounds. See "Why instanced rendering".
- **The spec's cursor rule beats kitty's.** After a placement the cursor goes right by its columns
  and down by its rows (the row below), where kitty stops on the last row. A program that prints
  after an image expects to land below it.
- **The page area is the DECSTBM rows intersected with the DECLRMM columns.** Freminal already
  confines SU, SD, IND and RI to the DECSLRM columns, and a placement scrolls with the text.

### Snapshots share images and cache by generation

- The store stamps every mutation with a process-global `PlacementsGeneration`; it hands out no
  `&mut` access, so a mutator cannot forget the stamp. The emulator caches the snapshot's resolved
  placement list and the placeholder runs behind that generation and the window, so a clean
  snapshot clones two `Arc`s. A placement change bumps the row epoch of every row it covered, old
  and new, through the per-row placement marks in the damage basis (`freminal-damage-model`).
- Images are `Arc<InlineImage>` in the image store, the snapshot and the GUI, and an edit builds a
  new image and replaces it. A snapshot therefore keeps the exact image it was built from without
  deep-cloning its frames, and the per-snapshot image paths are 49 to 77% faster than the
  per-cell design. The accepted cost is teardown: dropping a full 257-image store does four
  serialised cold refcount decrements per image against two, 22 us against 35 us in the profile.
  No hot production path drops a full store (pane close and RIS are rare, the alternate-screen
  clear's store is normally empty, every other removal drops one image).

### A placement keeps its whole extent

The footprint used to be held to the terminal's size at put time, while the renderer draws a native
image at its pixel size, so a 50-row image on a 24-row screen stored 24 rows and drew 50: the
rows past the footprint had no damage mark and dropped out of the placement list once the
footprint scrolled away. The footprint is now the image's whole extent, bounded only by
`MAX_PLACEMENT_EXTENT` (10 000 rows or columns), as in kitty.

- **Why a cap, and why this one.** Every put that scrolls past the image does work per row (rows
  appended, scrollback evicted, cells blanked for sixel and iTerm2), and a `c` or `r` from the stream
  can be as large as a `u32`. 10 000 is the largest image the protocols accept per side, so an image
  at its own size never reaches it. kitty bounds the work differently (at most 10 000 blank history
  lines, then it only shifts the image); freminal numbers rows without gaps, so it bounds the count
  instead and a given `r` or `c` above the cap is cut (documented in `KITTY_PROTOCOL_REFERENCE.md`).
  A derived count above the cap is cut too, and the renderer clips the picture at the stored count
  (in proportion, so the visible part is the image's top at its own scale) rather than shrinking the
  client's `c` or `r` to fit: the stored extent, the placement list and the damage marks are then
  one region with what is drawn. The clip applies only to a count at the cap; a stored count
  below it is the picture rounded up and never cuts, and a frame drawn before a font change reaches
  the terminal keeps its whole picture rather than being trimmed to a stale count.
- **Cursor and scroll.** The screen scrolls by the whole height and the cursor ends on the row below
  the image (the spec's rule, one row more than kitty's); the cursor is located by the image's row
  number, not an index, because eviction can remove the image's top rows during the put.
- **Margins.** A tall image placed with the cursor inside a narrowed region is aligned to the bottom
  margin and cut above the region (kitty's observable result), so it stays inside the page area and
  scrolls and clips with the text; where the rectangle's top row has no row number, it is placed at
  the region top with its lower rows cut instead.
- **Which images.** A sixel image and an iTerm2 image sized `auto` on both axes are native-size and
  keep their extent. An iTerm2 size given in any unit is a rectangle of cells the image stretches
  over, so holding it to the terminal is consistent with how it is drawn.

### The extent follows the cell size

A placement's footprint in cells is derived from the cell pixel size when it is made, and the
renderer draws a placement without `c`/`r` at its image's own pixel size, so a font or display
scale change used to leave the stored footprint, and with it the damage, the placement list and the
deletes by geometry, describing a different rectangle from the one drawn. The ruling is that an
image keeps its native pixel size (as in the spec and kitty) and its covered columns and rows
follow the cell size, so draw, clip, damage and delete all use one extent.

- **Where it runs.** The buffer knows no cell pixel size, so the PTY thread's handler re-runs the
  put-time sizing rule over what each placement stores, from `handle_resize` and only when the
  stored cell size changed. The buffer applies it through one closure-taking method over the
  placements of the active and both parked screens, so no new message, snapshot field or crate
  edge exists: the new extent reaches the GUI in the placement list as before. The GUI sends the
  resize message when the cell size changed even if the grid did not, because that case never
  reached the terminal otherwise. A cell-size-only change therefore now resizes the child's tty
  with the new pixel dimensions (`ws_xpixel`/`ws_ypixel`), which is correct and also new.
- **Which placements.** The stored size mode alone decides. Without `c`/`r` and with only one of
  them follow the cell size; with both, and every iTerm2 image given a size in any unit, keep their
  cells, because the unit the size was given in is not kept. A sixel image and an iTerm2 `auto`
  image follow it.
- **Why the put-time rule and not kitty's text.** Re-running it makes an unchanged cell size a
  fixpoint and keeps put and rescale agreeing; the one difference from kitty (the offset is added
  only to a derived or natural axis) is the documented one in `KITTY_PROTOCOL_REFERENCE.md`.
- **Clips.** A scroll clip counts rows, so it is converted through pixels at the old cell height,
  rounded up and held to the new rectangle: the cut never shrinks. This holds for the clip of a
  margin-aligned placement (a tall image aligned to the bottom margin, or cut at its bottom) too:
  after a font change its shown rows can reach outside the page area in row terms, and later margin
  scrolls leave it alone. It stays consistent in pixels and bounded.
- **No room is made.** A font change that grows a tall image's rows neither scrolls the screen nor
  appends rows, like a `C=1` put: the extra rows show as text scrolls into them.

### Placeholders are text

A U+10EEEE cell keeps its cluster and SGR colours like any text, so a late diacritic attaches and
deleting or re-transmitting the image leaves the text, which shows again under a new virtual
placement. The image a cell shows is resolved when its row is flattened, from the row's own cells,
so nothing remembers state across a cursor move and no handler state can go stale. The cost is a
placeholder test per cell in `flatten_row`, kept to a first-variant check.

### Layers and draw order

`ImageLayer::from_z`: below `-1,073,741,824` is below cell backgrounds, other negative values are
below text, `z >= 0` is above text. The order is base fill, background image, below-background
images, cell backgrounds, below-text images, decorations, glyphs, above-text images, held in one
function for both the full and the cursor-only path. Ties sort by `(z, image id, instance)`:
freminal keeps the spec's "lower id" where kitty uses creation order.

### Scrolling and erasing

- Only index commands move placements (LF / IND, RI, SU, SD); IL and DL do not, as in kitty. With
  margins, only a placement entirely inside the scrolled area moves; one moved partly out keeps a
  permanent row clip, one moved wholly out is deleted.
- Only ED 2, ED 3, RIS and entering `?1049` remove placements, after which ED 2 / 3 free every image
  left with none.
- A scroll that discards the top line (SU, or LF on the alternate screen) clips or removes an image
  over it; kitty keeps it, because its SU feeds scrollback.

### Relative placements

Children are anchors resolved at flatten time, by parent _instance_, not by key: anchoring by key
was the bug that let a child follow a re-created parent. Parent removal cascades and frees the
cascaded children's images. `Q=0` takes the parent image's oldest placement (kitty's choice is hash
order). A re-put that pushes descendants past depth 8 answers `ETOODEEP`, per the spec (kitty
accepts and silently does not draw). A virtual parent's origin is the top-left of its placeholder
runs in the extended window; a child whose placeholders left that window is not drawn (cost-bound,
differs from kitty).

### Placeholder resolution

Contain-fit and centre in the virtual rectangle, always below text. Missing diacritics inherit from
the cell to the left on the same row. Placement id 0 selects the newest virtual placement
(deterministic; the spec allows any). A non-zero id with no match draws nothing, with no fallback to
id 0. A placement split by a fold draws only its first contiguous part (documented limit).

### Deletes are geometric, on the store

Deletes never go through cells; positional targets use resolved positions and never match virtual
placements. Lowercase frees image data only for images the client cannot name; uppercase frees when
no placement remains; an image emptied by a cascade is freed either way. Accepted as implemented:
`d=I` that matches nothing does not free the image, and `d=a` / `d=p` also select sixel and iTerm2
placements.

### Reflow and the cache

A reflow drops a tall placement whose first shown row is gone or would land above row 0: moving the
origin and raising the clip was rejected, because the clip cannot express the offset. The GPU cache
holds one screen's textures at a time, so switching screens drops the other's.

---

## Keyboard Conformance: Key Identity and the Encoder (Task 137)

The goal is that the bytes for every key event match the kitty keyboard spec for every flag
combination, legacy mode included. The spec comes first; kitty's behaviour is the tie-breaker only
where the spec is silent, read for behaviour with no code copied (GPLv3). xterm governs flag 0 and
`modifyOtherKeys`. Wire-level detail is in `KITTY_PROTOCOL_REFERENCE.md` (keyboard section).

### Key identity: stay on egui, add a side channel

The fix needs identity egui does not carry: the logical key without modifiers, text with all
modifiers, location, physical key and per-side modifiers.

- _Rejected: widening the Task 114 raw-winit intercept to every key._ It would reverse Task 114 and
  make the binding map, overlays, IME and text widgets depend on a hand-rolled translator.
- _Chosen:_ egui-winit stays the translator. `freminal-windowing` builds a plain-data `KeyRecord`
  for every `KeyboardInput` it forwards and delivers it through `App::on_key_record`. Windowing
  reports what winit and egui-winit did and makes no input-policy decision. The Task 114
  blocked-key intercept builds a record the same way (with no egui event).

**Correlating records with egui events.** egui-winit's emission rules depend on private tables, on
`allow_ime` and on clipboard contents, so a positional predictor desynchronises for good after one
miss; matching by (key, pressed) is ambiguous within a frame; matching text by string fails because
egui can take text from `logical_key.to_text()`. Windowing therefore measures the length of
`RawInput::events` around each `on_window_event` call and stores per record the indices of the
events it produced (`EmittedEvents`), plus an origin (`KeyOrigin`: physical or focus-synthesized).
Every forwarded event gets a record, even one that produced nothing. Rejected as well: mirroring
egui-winit's rules (drifts on every upgrade), building egui events ourselves (that is the raw-winit
option), a FIFO with resync. The GUI takes the queue once per window per pass, before any early
return. Records with no egui event (Hyper, Meta, AltGr, extra media and lock keys) are encoded
straight from the record.

**Per-side modifiers.** winit's per-side state is populated only on macOS, and elsewhere a modifier
key's own event arrives before its `ModifiersChanged`, which caused stale modifier bits on
modifier-key events. The window tracks sides from physical key events and uses `ModifiersChanged`
only to clear a modifier whose aggregate is false, never to set a side.

- A record carries the state after its own event. Focus loss clears everything; focus gain clears
  nothing, because X11 and Windows replay synthetic presses.
- `AltGraph` is not Alt: the aggregate Alt is false while AltGr is held on Windows and X11.
- `ModifierSide::Unknown` means "held per the aggregate, side not observed" and counts as held
  (Wayland, a Super held before focus). On macOS an aggregate held with no side named reports
  `Unknown`, not the carried side.
- Hyper and Meta are tracked from their own key events only; the aggregate never reports them.
- The state is window-level and record-driven, which fixed three per-pane faults: an inactive pane
  started stale, suppressor frames never updated it, and a Super held at focus-in was missed.

### One mode-free event, encoded per destination

`TerminalInput::to_payload` could not express modifiers on text keys or on Enter / Tab / Backspace /
Escape, key identity (unshifted, shifted, base layout) or a pure-text event; extending it in place
would have grown into the same thing with worse names. It was replaced by `KeyEvent` (identity,
modifiers, event type, text, no mode state) plus `EncodeModes`, read from a pane's snapshot.
Encoding is per destination, so broadcast input encodes each key under each target pane's own
DECCKM, keypad mode, kitty flags, S8C1T and DECARM, with no new PTY channel.

The harness is a shared vector table (about 720 vectors) with four lists: known deviations (each
stores today's bytes, so a still-wrong change is visible), open, accepted divergences and
unrepresentable (asserted, never skipped). A hand-written GUI model cannot track GUI fixes, so the
GUI half runs on the real GUI path.

### Rulings

| Ruling | Decision                                                                                   | Reason                                                                                          |
| ------ | ------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------- |
| D1     | Legacy Ctrl+Shift+digit or punctuation sends `CSI <unshifted>;6u`.                         | The spec says "any other combination of modifiers"; kitty's shifted key loses Ctrl on Ctrl+#.   |
| D2     | A text key's release under flag 2 without flag 8 is reported.                              | A release produces no text, and "report event types" says releases are reported (kitty too).    |
| D3     | Modified Enter, Tab, Backspace under flag 1 use `CSI u`; unmodified keep legacy bytes.     | The exception exists so `reset` can be typed after a crash, which needs only unmodified keys.   |
| D4     | NumLock on: the keypad sends its character even under DECKPAM; `?1035` reports set.        | xterm's default; `smkx` enables DECKPAM for every curses program, so SS3 broke numpad digits.   |
| D5     | Pure text is `CSI 0;;<cps>u` under flags 8+16, raw UTF-8 under flag 8 alone.               | The spec names key 0 under flag 16 and is silent for 8 alone; the tie-breaker gives raw.        |
| D6     | Lock keys report under flag 8, without lock bits.                                          | The events are required; the missing bit is the deviation every flag-8 key carries.             |
| D7     | Legacy F13–F35, media, print and pause send `CSI u`.                                       | "Any key events not described … use the standard CSI u encoding."                               |
| D8     | A lone Ctrl+V reaches the application; paste stays on `BindingMap`, Paste and macOS Cmd+V. | The windowing intercept was a hard-coded shortcut and broke vim visual-block and quoted-insert. |
| D9     | Alt+key at `modifyOtherKeys` 1 is the ESC prefix; `CSI 27;3;<c>~` only at level 2.         | Matches what xterm sends, not its documentation.                                                |
| D10    | Composed text (AltGr, macOS Option) uses the physical key's unshifted code.                | Key 0 is only for no key information, and press and release codes must match.                   |
| D11    | IME is deferred to Task 88; the pure-text path is ready for it.                            | The terminal widget never enables IME, so no `Event::Ime` arrives.                              |
| D12    | The `KeyEvent` encoder and the ratcheted harness above.                                    | See above.                                                                                      |
| D13–14 | For a lone Ctrl+V off macOS, egui's clipboard shortcuts are off for that one event only.   | A global switch would also remove Ctrl+C/X/V from egui text fields.                             |
| D15    | Ctrl+Shift+V does not paste into an egui text field; Ctrl+V does.                          | Bindings are suppressed under overlays (D8).                                                    |
| D16    | The bound paste is one frame asynchronous; two in a frame keep the last guard mode.        | The paste is requested from windowing and injected as an event.                                 |
| D17    | macOS Cmd+V chords paste as before, carrying the guard bypass as a `PasteGuardMode`.       | `BindingModifiers` has no Command.                                                              |
| D18    | If the V-position key has a non-Latin logical key, the physical V counts as Ctrl+V.        | The base-layout rule.                                                                           |

Windowing gained only mechanism for paste (a request, the one-event shortcut toggle, a shared
clipboard read); the paste-guard policy stays in the GUI.

### Other durable answers

- Legacy Ctrl+`-` sends `-`: keys not in the spec's table are left untouched, and xterm agrees.
- Flag 2 alone is non-legacy. The base-layout key is omitted when it equals the key; flag 4 alone
  sends no alternates (spec over kitty); associated text is omitted for chords and releases.
- Modified F3 is `CSI 13;m~`, because `CSI R` collides with the cursor position report.
- Legacy Ctrl or Alt on a non-ASCII key follows kitty (spec silent): if the key's base-layout key is
  ASCII that key is encoded (Ctrl+с on a Russian layout is `0x03`), otherwise `CSI <cp>;<m>u`.
- VT52 mode encodes every key in the legacy family, 7-bit, ignoring kitty flags,
  `modifyOtherKeys` and `?7727`.
- Under a kitty flag, a text-producing keypad operator sends its character, not `CSI u`.
- Not deliverable: ISO_LEVEL5_SHIFT and MEDIA_REVERSE (winit has no key) and the lock bits (Task
  189).
- Broadcast: a typed key or paste fans out to the tab's running panes, each encoded or bracketed
  from its own snapshot; the paste guard asks once; mouse reports are not broadcast; a held pane is
  never a destination (Task 159).

### Testability limits that shaped the design

`App::update` cannot run headless (`WindowHandle` needs a live event loop, and `update` touches the
GL context eagerly), so the pass prologue is a `PerWindowState` method and the terminal widget's
`show` runs headless. `winit::KeyEvent` cannot be constructed, so the tracker and record builder are
pure functions over plain data behind a thin untested `from_winit`.

---

## macOS Option as Alt (Task 152)

`[keyboard] macos_option_as_alt = "none" | "left" | "right" | "both"` (default `none`), as kitty
and Ghostty offer. The mechanism is winit's native Option-as-Alt, not a base key carried through
windowing.

- _Why not the base key._ winit's macOS key-without-modifiers comes from `UCKeyTranslate` with
  modifiers 0, so it drops Shift too and Option+Shift+b would send `ESC b`; kitty and Ghostty send
  `ESC B`. winit's `set_option_as_alt` rebuilds the event with Shift kept and Option dropped, before
  dead-key handling, so the text is already the base character.
- _Split._ Windowing owns mechanism (its own `OptionAsAlt` type and
  `WindowHandle::set_option_as_alt`, a no-op off macOS). The GUI owns policy: terminal windows get
  the configured value at creation and on every config apply; the Settings window always gets none,
  so its text fields compose.
- _The GUI's ESC-prefix rule matches winit's exactly_, so they cannot disagree: `Left` needs the Alt
  side Left or Both, `Right` needs Right or Both, `Both` any side, `None` never; `Unknown` matches
  neither single side; Ctrl or Cmd held means no prefix and composed text.
- Dead keys and IME on the non-Alt side are untouched by construction. Elsewhere Alt is always the
  prefix; AltGr and Ctrl+Alt never are.
- Known difference: Ctrl+Option or Cmd+Option loses the Alt bit under the kitty flags, because one
  modifier set feeds every encoding. Whether to change that, and the unrun macOS checklist, are Task
  212.

---

## Cursor-Trail Damage (Task 153)

The rule is in "Damage Model (Task 124)": cursor damage is the quad actually drawn, old and new.
Task 153 made it hold with the cursor trail.

- **Draw and damage read one record.** `CursorQuadRect` is the pixel rect built from the quad
  builders' own origin and x-scale and kept on the pane's render cache. _Drawn_ means the builder
  emitted vertices. A second coordinate transform for damage was rejected: that is how the bound
  drifted from the animated quad.
- **The glide's last step must be drawn.** When the animation converges (under 0.01 cell) it snaps
  to the target. A change of the _visual_ position counts as a cursor-state change, so the snap
  frame takes the cursor-only path; keying on the real position left the quad up to about 0.2 px
  short until the next cursor change.
- **The pixel test needs a faithful negative control.** The old bug is modelled as the real cursor
  jumping to the glide's target while the quad glides toward it. Modelling it as the integer part of
  the animated position hid the bug, because full-width row runs happened to cover every quad.
- **Cost.** Two cell rects instead of a row run cost nothing once written into one pre-sized buffer
  (`cursor_only_steady_glide` 18.5 → 13.8 ns); a first version doubled it through a reallocation.
  Gate a refactor against the old arm's real work, or the comparison flatters the branch.

---

## xdg-terminal-exec and Which Pane Runs the Command (Task 154)

Launchers pass a key's flag whenever the desktop key is present, so each `X-TerminalArg*` key lands
with its flag; a key without its flag fails every launch. Values not ending in `=` are separate
arguments and launchers place options before `-e`; parse tests cover both forms and that order.

### `--app-id`

Applies to every terminal window the process opens (a launcher-opened app is one window group),
from one function with fallback `freminal` (also for an empty value); there is no config field. The
Settings window keeps `freminal-settings`: it is not a terminal window, and compositor rules
written for it keep working.

### A command-line command runs only in the startup pane

Every spawn used to read the command-line command, so new tabs, splits, New Window and every layout
leaf re-ran `freminal btop`, ignoring `--shell`, config and a leaf's `shell`. kitty and Alacritty
open the shell there.

- The program is a named choice (`PaneProgram::{Shell, Command}`). One function, keyed by
  `PaneSpawnSite` (`Startup`, `StartupLayoutFirstPane`, `LayoutPane`, `NewTab`, `Split`,
  `NewWindow`), yields the program and the exit policy for every spawn. A bare default would let a
  new tab inherit the command or `--hold`.
- **`--layout` positionals are layout variables, not a command:** `$1`, `$2` as `LAYOUT_FORMAT.md`
  documents. Layout leaves never receive the command; each runs its own `shell`. `--layout` with
  `-e` is a parse error (a layout has no single command pane). Keeping the old "command in every
  leaf" was rejected.
- A command-line command skips a configured `[startup] layout`, as it already skipped session
  restore, so `freminal -e btop` opens btop alone.

### `--hold`

- After the child exits the pane keeps its final output, gets a dim `[process exited with status N]`
  line (`with signal SIGTERM`; `[process exited]` when unknown) and accepts no input except a key
  that closes it, as foot and Alacritty do. It never starts a shell (kitty's `--hold` drops to a
  prompt).
- It applies to the pane running the command or, with no command, the first pane of the first tab
  of the first window (including a layout's or restored session's first pane).
- The line is local output fed to the emulator after the final drain, preceded by CAN, SGR 0,
  `ESC ( B` and SI so a program that left a charset or SGR state cannot corrupt it. Nothing is
  written to the PTY.
- The exit status comes from the child watcher; the vendored `portable-pty` gained
  `ExitStatus::signal_number` because it kept only the `strsignal` text.
- The PTY thread owns the emulator and posts the final snapshot and a held death; the GUI decides
  closing. The thread keeps serving resize, scroll, theme, search and selection.
- **A pane is also held when the user declines to close the window with it** (Task 296). Any pane's
  thread lives until the GUI drops the pane, so there is one kind of held pane and one code path. A
  closing pane's thread reports the death first and then waits, without showing the exit line, waiting
  for a late status or doing background work on the scrollback; `InputEvent::KeepEndedPane` turns it
  into a held pane. Ending the thread at the program's end left a kept pane that could not scroll,
  search or copy.
- `PaneLife::gate_input` is the one gate: any key, text or paste that would reach the program closes
  the pane; freminal's own bindings are matched first. Mouse reports and focus events are dropped
  without closing. A held pane is treated as legacy keyboard and mouse-tracking off, so a key
  release or a modifier press cannot close it before a shortcut completes, and local selection
  works.
- A held pane's reaped child pid is cleared, so new tabs and session saves never read the working
  directory of a reused pid. A child that closes its PTY but keeps running shows `[process exited]`
  after a bounded wait (documented limit).

---

## Every Display Change Gets a Frame (Task 155)

An audit enumerated every path that changes what a frame draws and how that frame gets scheduled.
The reported bug, a zoom taking up to 500 ms to show, was one case of four shared causes; each got a
structural fix, not a per-call-site patch.

### How frames were lost

- A frame that consumed egui input gets two implicit follow-ups (probed at egui 0.37: delay 0, 0,
  then none). Every key and menu action is applied _after_ the pane and chrome draw, so it was shown
  only by that implicit follow-up, which nothing in freminal requested.
- The windowing scheduler turned that follow-up into 500 ms: its "suppressed pointer" flag was
  _assigned_ on every pointer event, so a suppressed `CursorMoved` between the key and the frame
  re-set it.
- A single min-merged deadline slot per window dropped any later deadline whenever an earlier frame
  ran.
- Shared producers (toasts, shader hot-reload, history loaders) changed state no window was told
  about.

### Windowing: no lost deadlines

- **`InputSinceFrame`** classifies input since the last frame and only moves toward "real input"
  until a frame consumes it; it replaced the assigned flag.
- **`RepaintSchedule`** keeps every requested deadline across earlier frames, with "next frame"
  requests kept apart from at-or-after deadlines. Deadlines within 16 ms collapse into a group
  anchored on its _first_ member (chained merging delayed the first without bound), capped at 8.
  Accepted cost: a debounced Settings field can cost one extra Settings-window frame per keystroke,
  bounded by the cap. Idle frame counts are unchanged.

### GUI: one owner for post-draw frames

- **`FollowUpFrame`** on the per-window state is raised by everything applied after the draw (action
  dispatch, only when an action changed something; tab and menu actions; paste; pane focus; layout
  application; the OSC 99 wake; the shader hand-off) and flushed as one repaint request at the end
  of `update()`.
- The window-command drain stays after the tab bar draws, because size reports read the central
  panel's geometry; a drain that changes tab-visible state requests a follow-up instead.
- **Shared producers wake their displays.** The toast stack records "changed since drained"
  (`ToastChange`) and every terminal window is woken once per change, since every window draws every
  toast. Shader hot-reload wakes the windows it hands a shader to; history loaders wake through
  `RepaintProxy`; toast fades wake at the next fade or hold boundary, polling every 250 ms while
  settled.
- **The pointer-motion gate uses the hover resolver itself.** The widget publishes its hover targets
  (gutter strip, fold placeholders, OSC 22 shape) and the gate calls the same resolution the cursor
  icon uses, so the two cannot drift. A hand-maintained trigger list was the cause of the gap.
- **Time-based emulator state is armed by the PTY thread.** The idle wake delay is the earliest of
  the compaction cadence (only with a backlog), the progress and the synchronized-update deadlines,
  re-armed after each snapshot; a no-repaint publish whose build changed time-based state is
  upgraded to a wake.
- **Copy is asynchronous (`CopyTracker`).** The GUI used to block 100 ms on the selection reply; on
  timeout it copied nothing and the late reply was pasted by the _next_ copy. The GUI now counts
  outstanding requests and completes on the last reply. Replies carry no id, and adding one would
  have changed `InputEvent` in the emulator crate, so the reply channel is unbounded (bounded in
  practice by user-initiated copies). A 2 s timeout toasts "Copy failed".
- **`echo_off` is stored before the read is announced**, so a frame never sees new bytes with the
  old echo state.

### Zoom entry points

Window-menu Zoom In / Out / Reset dispatch the same `KeyAction`s and show the bound shortcut.
Ctrl-alone plus the wheel zooms one step per notch (pixel deltas accumulate, at most 10 steps per
event) and is consumed: never reported to the application, never scrolled, also while search is
open.

### A repaint requested is not a repaint presented

Each newly found display change was given a damage classification (`freminal-damage-model`):

- Background-image opacity, fit and a queued clear are pane content changes (BOUNDABLE-NOW).
  `BackgroundImagePresence::{Absent, Configured, Clearing}` lets an absent pane read nothing; a
  cache-based "presence changed" rule was rejected because a skipped-draw frame could apply a load
  unobserved and leave a later clear undetected.
- Moved chrome (menu, tab bar, central and pane rects as drawn) is a layout change (GLOBAL); pane
  rects catch a keyboard-resized divider that leaves the PTY grid unchanged.
- Closing a popup was `FrameDamage::None`, because "overlay open" was a level; the open-popup set is
  now diffed frame to frame. A cleared bell flash and the recording dot are chrome signals too.
- **Exact comparison, not change counters.** The sampled chrome fields are written from a dozen
  places; counters could not be proven complete, and a missed writer under-reports damage. The live
  values are compared to the previous snapshot in place, destructured without `..` so a new field
  fails to compile until it is compared.

### Smaller decisions

- Toggle Menu Bar is session-only, so Settings Apply cannot save it.
- OS dark-mode detection reads egui's system theme, never `Visuals::dark_mode`, which freminal
  itself sets from the palette.
- The dirty-decision benchmark regressed +14% after a refactor, not from new logic: a larger
  function lost the inlining of a per-frame map build that ran even for an empty image store.
  Comparing in place removed the allocation. Read the profile before trimming the logic you wrote.

---

## Steady-Load CPU: Diagnose, Then Fix (Task 156)

Task 156 found and removed CPU freminal spent against Ghostty and WezTerm on steady workloads (a
full-screen program refreshing itself, a spinner, a status line). The method is in
`PROFILING.md`; the harness is `assets/profiling/parity/` (`run-matrix.sh steady`, `latency`,
`capture-steady.sh`). This section keeps what the measurements decided.

### The report did not reproduce; the gap was elsewhere

The trigger was an eyeball reading of about 0.3% for btop against 0.0% for the peers. Measured
on the same laptop, freminal was already the lowest of the three (6.83 ms/s against WezTerm 8.75
and Ghostty 11.92); btop's per-process figure is a share of all 16 threads, so 0.3% was about
7x what freminal used. The harness found a different, real gap instead: small updates (spinner,
status line, `watch`), where freminal spent 1.5–1.7x WezTerm's CPU and woke about 2.2x as often
per frame.

Measure frames and wakeups, not only CPU. Per update the spinner cost about 17 wakeups (WezTerm
8.2) and drew about twice as many frames as updates. Parser and buffer cost were minor (the PTY
consumer was about 3% of samples); egui's per-frame pass was about 48%, chrome about 27% of it.

### Ranked causes

1. **A second, empty frame after every update.** A new snapshot requested a 16 ms follow-up
   repaint that found nothing new, resolved to `FrameDamage::None`, and still ran the whole egui
   pass: half of all frames. Removing it cut process instructions by 31%. The PTY thread's own
   wake already pairs every snapshot with a frame, so the per-pane repaint decision
   (`pane_repaint_need`) now asks only for the text-blink tick and the cursor-blink period.
   Invariant: a snapshot published while a frame is running is drawn by the next wake.
2. **egui-winit's clipboard worker** shared winit's Wayland connection, so every compositor
   event batch woke it and the main thread: about 6 of 17 wakes per update. See "Clipboard
   option space" below; the design that replaced it is "Freminal-Owned Clipboard (Task 160)".
3. **Chrome laid out every frame.** Not fixed: a chrome cache was tried and deleted in Task 124;
   halving the frames halves the chrome passes.
4. **The whole pane re-shaped on every drawn frame.** Fixed for shaping only (below). Per-row
   instance rebuild stays refuted (Task 125).
5. **The deferred frame:** a PTY request armed a plain 16 ms timer, one extra wake and up to 16 ms
   of latency.
6. **The idle compaction tick**, re-armed after every update with nothing to compact, with two
   full scrollback scans each time.
7. **Background-tab output:** each hidden update cost a full egui pass that resolved to `None`,
   about 55% of a visible spinner's cost, for nothing presented.

### What was changed

**PTY-requested frames are paced from the monitor, with a 4 ms coalescing window.** The obvious
fix for cause 5 (`max(now, last_frame + 16 ms)`) was built and rejected: the old 16 ms deferral
was also what coalesced a chunked redraw into one frame (btop writes its redraw from two threads
about 12–13 ms apart), so removing it raised frames (btop 31 → 45 per 30 s; sustained output
+14%). Adopted: a PTY frame is due at `max(now + 4 ms, last_frame_start + monitor_interval)`,
the interval from the window's monitor refresh rate clamped to 30–240 Hz (60 Hz fallback). egui's
own delays, pointer scheduling and the watchdog keep their 16 ms floor. Accepted cost: btop +0.5
frames/s. On the flood it raised presented frames from 61 to 144/s at flat CPU. The refresh rate
is cached and refreshed on geometry events, so a rate change on the same monitor is seen at the
next move, resize or scale change.

**The idle compaction tick arms only on evidence:** a backlog left by the previous tick, a change
in the scrollback extent (oldest retained row and first visible row) in either direction, a
reshape, or a read of scrollback. The first visible row moves backwards when the window grows and
a width reflow renumbers forward, so the signal is direction-agnostic. An owed trim cannot be
stranded, because only a tick that did work sets the trim debt.

**Shaping skips re-hashing lines that cannot have changed.** `shape_visible` keys each line by
`LineKey`: the row's logical number, its content epoch and a digest of its text-sizing blocks. The
epoch is kept only when the row renders identically and stamps are never reused, so no snapshot
field was needed. A key match reuses the cached run; a mismatch falls back to the content hash,
which stays the authority. Lines with no stable key (placeholders, search overlays) always hash.
Measured: `shape_visible_cache_hit` −85%, `identical_redraw` −94%, `partial_dirty_200x50` −29%. It
does not help a program that rewrites most lines (btop); see "Full-Redraw Shaping Cost (Task 162)".

**The glyph cache is keyed and bounded.** It uses `foldhash` with a per-process seed, so a program
choosing code points cannot predict collisions, at near-Fx speed (unkeyed Fx was rejected).
foldhash does not claim full HashDoS resistance, so a cap bounds the map: `GLYPH_CACHE_CAP` =
65,536 entries (about 4 MiB; a CJK-heavy session uses about 20k), cleared at the cap. The cache
is terminal-controlled, so it must have a cap (`freminal-trust-boundary`).

**A hidden pane's plain output posts no repaint.** `PaneVisibility { Shown, Hidden }` lives in an
atomic the GUI syncs from the active tab. The PTY thread skips the repaint request only when the
pane is hidden, the wake is plain output (no window commands or events, no time-driven repaint)
and the echo state has not changed (the tab bar draws the password lock from it). Snapshots are
always published. A hidden spinner went from 3.3 wakes per update to 0.7/s total. **Ordering is
load-bearing:** the PTY thread publishes, then reads visibility; the GUI stores `Shown` before it
loads any pane snapshot and requests a follow-up frame when it reveals a pane; both sides are
`SeqCst`. Otherwise a publish can land after a frame loaded the old snapshot, with no wake to draw
it. Replies, window commands, a child exit and hidden-sizing answers still wake (Tasks 155, 157).

**Swap damage reports the rect list; drawing stays on the box.** The swap is given this frame's
rects united with the buffer-age history's (a safe over-report), capped at 16 rects, above which
it reports the box. Clear, clip, draw and `PresentRegion` stay on one bounding box
(`freminal-damage-model`).

**Hidden-tab sizing allocates nothing per frame.** Tree visitors replace `Vec` walks; the steady
check returns early only when geometry, cell size and the walked targets are unchanged (split
ratios have no generation counter, so grids are computed). A hidden tab with its own zoom is
measured with `FontManager::cell_size_at` (memoised, no atlas work). A one-tab idle window skips
the work entirely (13.9 → 3.6 ns).

**The tab-bar lock is chrome damage**, folded into the tab-title change; before, a frame whose
only change was a lock could resolve to `None`.

**Wayland ETOOMANYREFS: freminal does not raise `RLIMIT_NOFILE`.** winit exits on any Wayland
flush error. The cause was other programs holding the user's in-flight `SCM_RIGHTS` fds at the
per-user limit (a stuck input-sharing tool and hundreds of stale portal sockets). Raising the limit
would paper over a broken system. Instead, after an event-loop failure, `fd_passing_probe` sends one
fd over a fresh socketpair (safe `sendmsg`, no `unsafe`) and on ETOOMANYREFS reports an actionable
error. The parity harness got matching desktop guards (see `agents.md`, "Performance parity
harness").

### Clipboard option space

The worker polls winit's display fd because it must track focus, serials and selection offers
continuously, so idle wakes are inherent to any second thread on that fd. winit exposes no
connection, queue or serial, so any clipboard on its connection needs one `unsafe`. Mutter sends no
selection to a data device bound while the client already has focus, which rules out a lazily
started worker on GNOME. Rejected: arboard only (GNOME falls back to the XWayland clipboard, and
PRIMARY needs data-control); an own connection with core protocols (no focus or serial, so copies
are dropped); a lazy worker. A data-control hybrid shipped here (about 17 → 9 wakes per update) and
was replaced by Task 160's main-thread guest clipboard. Terminal-text PRIMARY was never implemented
on either backend; it was a missing feature, added by Task 161.

### Refuted or declined levers

- **Multi-rect drawing** (scissored passes or a stencil): 600–900 lines at medium-high risk, since
  one egui clip cannot express disjoint rects and translucent primitives would double-blend. Rects
  are already full-width row runs, so the box only ever costs vertical space; the CPU rebuild, not
  the box, dominated.
- **Plain `max(now, last + 16 ms)` pacing:** raises frames (above).
- **Raising `RLIMIT_NOFILE`:** declined (above).
- **A chrome layout cache:** deleted in Task 124, not reintroduced.
- **A second btop frame each second** is not a freminal bug: btop writes the clock and the data
  redraw from two threads.

### Results, and benchmark rules

At 144 Hz, 3 × 30 s medians: CPU down 4–20% on every steady workload, wakeups down 31–68%. Against
peers: below Ghostty everywhere but the unpaced flood, where every terminal saturates and CPU per
second is not a fair comparison (see "Full-Redraw Shaping and Flood Cost"); below WezTerm on idle,
btop, htop, page scroll and sustained output; still above WezTerm on `watch` (+11%), status line
(+73%) and spinner (+66%, 4.9 against 2.95 ms/s); see Task 324. Keystroke latency 2.36 ms median against
WezTerm 0.34 and Ghostty 7.4; 2.1 ms of it, echo arrival to frame commit, is unattributed.

- Gate every hot-crate change on its own capture before the next: a new module and a `nix`
  feature flag moved shaping by 8–15% with no shaping code changed.
- Shaping rows and `damage_decision/bounded_scattered_rows` are code-layout sensitive (12.5 M
  against 232 M L1 icache misses for the same work). Settle them with alternated runs of the base
  and head bench binaries, never one Criterion comparison.
- The idle-tick groups are bimodal on the desktop, and `render_terminal_text_bursty` reads high
  only in Criterion's baseline-comparison mode; gate both from alternated direct runs.
- Keystroke latency is measured from the client's own log (key press to the first buffer commit at
  or after the echo's PTY read), which excludes compositor and scan-out time.

---

## Hidden Tabs Are Kept at Their Real Size (Task 158)

The first switch to a background tab flashed a reflow: panes started from a 100x100 model, spawned
at the whole window's grid, and only the active tab was ever resized. The fix is structural and
GUI-side.

- **The emulator starts at the spawn size** (`TerminalState::with_size`) and records the spawn cell
  size as reported, so a hidden pane answers the size reports correctly before any resize. The
  spawn grid seeds the last-sent size, so a pane already at its size gets no redundant `SIGWINCH`.
- **One pane-grid function**, free of egui, serves active and hidden panes.
- **Settle, then batch.** The active tab follows a resize live. Hidden panes retarget after a 150 ms
  settle (restarted on each change), so a pane reflows once per drag however long it lasts, then
  dispatch K at a time, K being half the cores clamped to 1–8. A pane completes when its published
  snapshot reports the target grid (the snapshot wakes the GUI; no polling) or after a 1 s timeout
  (DECCOLM, a held synchronized update or a dead PTY never report). The queue is
  most-recently-shown first; switching to a queued tab takes it out of the queue and the live path
  resizes it that frame. A tab switch that changes only the hidden set does not restart the settle.
- **The batch budget is app-wide.** A per-window K would multiply reflow threads by the window
  count. The frameless pass (Task 157) releases a hidden window's finished or timed-out resizes, so
  they cannot hold slots.
- **Startup sizing waits for a stable layout.** Chrome heights are known only after the first frame,
  so hidden tabs are sized on the first frame whose geometry equals the previous one (normally frame
  2), with a settle fallback if it never stabilises.
- **Per-tab zoom.** A tab has one font zoom (`FontZoom`) for all its panes. A window has one font
  manager, so it draws every pane at one size: a zoom per pane made each focus change resize and
  reflow every pane, and a split or a closed pane lose the zoom. A hidden tab is measured at its
  zoom through `FontManager::cell_size_at` (memoised, no atlas work), and the cell size is stored
  per tab: per target cost +10%.
- **A steady frame allocates nothing.** The check walks the layout with visitors and compares to
  the stored key; grids are computed rather than keyed on pane id, because split ratios have no
  generation counter.
- Runtime layout loads spawn at the window's grid, not 100x100.
- Per-site spawn choices are named functions pinned by tests, because `NewWindow` and `Startup`
  spawn inside the window-creation callback.

---

## GUI Anchors Follow Reflows (Task 159)

The emulator's own references follow a width reflow through `ReflowRemap` (see "Performance Parity
and the `RowStore` (Task 125)"). The GUI also holds row numbers outside it: the selection's
endpoints and its held copy, the last click, the context-menu cell, and an in-flight copy request.
A width change renumbers every row, so each must be translated or it names different text. The
general rules are in the `freminal-row-addressing` skill.

- **A log, not the latest remap.** The snapshot carries a `ReflowLog`: each reflow is stamped with a
  generation, and the GUI translates its anchors through every entry newer than the generation it
  last applied. Handing over only the latest remap loses a reflow whenever the GUI skips snapshots
  (many are published per frame) or a hidden tab is not drawn. Composing the remaps into one was
  rejected: it needs new composition code over every row and still has to know how far the GUI has
  got, which the generation already tells it.
- **An empty log costs a snapshot no reference-count traffic.** The snapshot carries the newest
  generation as a plain value (`reflow_latest`) and the log itself only while it holds entries
  (`Option<Arc<ReflowLog>>`). In steady state (nothing reflowed, or everything acknowledged) there
  is no `Arc` to clone, so every snapshot build avoids an atomic increment and its matching
  decrement; cloning it unconditionally measured as a regression of several percent on every clean
  `build_snapshot` path. While a reflow is unacknowledged the clean path measured about 8% slower
  (about 105 to 113 ns, `build_snapshot_80x24_clean_pending_reflow`); the acknowledged steady state
  measured within about 2 to 4% of the baseline from before the log. Consumers ask
  `TerminalSnapshot::reflow_since`, which answers `Current` from the generation alone and reports a
  gap for a consumer that is behind with no log to translate through.
- **Acknowledged on the input channel.** After applying, the GUI sends `InputEvent::ReflowApplied`,
  and the PTY thread prunes the log through that generation. Riding the same channel as resizes
  keeps the acknowledgement ordered with the reflows it answers. A copy request carries the
  generation its row numbers are in, and the PTY thread translates it through any later reflow
  before extracting, so a resize between forming and serving a copy does not change the text.
- **Bounded.** The log holds at most `MAX_REFLOW_LOG_ENTRIES`, whether or not anything is
  acknowledged, so the PTY side stays bounded when the GUI never answers (a window that is not
  drawing). A GUI that falls behind the oldest entry gets a gap and drops its anchors; dropping is
  always safe, translating through an incomplete chain is not.
- **Every pane, every frame, hidden tabs included.** A hidden tab's PTY thread still reflows when
  the window resizes, so waiting until the tab is shown could find its reflows already dropped. The
  common frame has no reflow: one snapshot load and one generation comparison per pane
  (`hidden_sizing/follow_reflows/steady/16x4`).
- **A reflow is not a content change.** The content-changed selection auto-clear is skipped on the
  frame that first draws a reflowed pane, because the translated selection still names the same
  text. Text rewritten after that frame clears the selection as before.
- **Past-the-end rows keep their distance.** An anchor beyond the last row (Select All in a young
  terminal, a click below the text) has no text to follow; `ReflowRemap::follow_cell` keeps its
  distance from the end of the rows.
- **A block selection follows its corners, not its rectangle.** Each of the two corners follows its
  own cell, so after a re-wrap the rectangle between them covers different text; a rectangle has no
  reflow-invariant meaning, and following the corners is the chosen behaviour.
- **What is not translated.** Search matches are dropped and the search corpus refresh is made due
  (one in-flight reply may still be shown for a frame). The render cache's previous selection, the
  hover and gutter caches, folded blocks (keyed by block id) and copy-command-output are not row
  anchors and are left alone.
- **A gap clears.** An anchor whose cell was evicted, or a consumer behind the oldest log entry
  (the log holds 8), drops the anchor; an in-flight copy with a gap extracts nothing.
- **The frameless pass follows reflows too** (Task 157), or a window that gets no frames never
  translates its anchors. The order of the three follow sites within `App::update` is held by
  comments only (accepted).
- **Sizing runs once before drawing.** Hidden-pane sizing is one phase before the drawing loop; the
  order of shown and hidden panes is not observable, because the active tab is never a hidden
  target.
- **Copying a soft-wrapped line** joins its rows without a newline and trims only at a hard line end
  (block selection unchanged). Accepted ambiguities: a row one column short before a wide glyph
  copies with no space, and a row wrapped inside DECSLRM margins pads to the full row width.
- **A selection's shape crosses the GUI→PTY channel as `SelectionShape`**, not a bool.
- **Broadcast skips panes whose child has exited** (`PaneLife::takes_broadcast_input`); a held pane
  closes only from input aimed at it.
- Benchmark fixtures acknowledge their setup reflow, and one row measures a pending reflow, so the
  clean `build_snapshot` rows stay comparable.

---

## Full-Redraw Shaping and Flood Cost (Tasks 162, 163, 174)

Three follow-ups to Task 156: what a full-screen redraw costs to shape, what a raw output flood
costs per line, and why the first flood comparison could not answer its question. Method and
harness are in `PROFILING.md`; the bench rows are in the `freminal-bench-table` skill.

### Rules that governed the fixes

- **A fix is taken only if the profile attributes at least 5% to it and the code stays simple.**
  Small wins bought with complex code were declined even when they passed the gate.
- **Profile before fixing.** A benchmark was built first for the case nothing modelled (every row
  changing, colour runs, non-ASCII), then profiled, and each candidate carried its measured share.
- **Shares rise as the dominant cost goes.** Removing 36% scales the rest by about 1.56x, so a
  candidate under 5% is re-profiled after the big fix before it is dropped.
- **Instruction counts and sample shares, not wall time,** when other builds share the machine.
  Copy-only changes (`rep movsb`) retire almost no instructions and need cycles from a quiet slot.

### Full-redraw shaping (Task 162)

`shaping_full_redraw` models a btop-like screen (box drawing, braille, digits, an 8–16 colour
palette, every row changing every frame), so every row misses the line cache. Baseline on the
laptop at 2.0 GHz: 124x31 about 2.3 ms, 200x50 about 9.3 ms. The 4.06x growth for 2.6x the
cells was the clue: cost scaled with cells times tags.

- **A per-cell reverse scan of the format-tag list was about 36% of the time.** It became a
  forward `TagCursor` seeded by binary search, which relies on snapshot tags being sorted and
  disjoint (the buffer's merge paths guarantee it). 124x31 −45%, 200x50 −73%.
- **The run-cache key cloned its text on every lookup and SipHashed it (about 12%).** It is now one
  foldhash over borrowed slices, with owned text stored only on insert and collisions resolved by
  comparing slices. The hasher is randomly seeded, and the structural bound is two generations,
  each holding at most one call's runs (`freminal-trust-boundary`).
- **A bucketed `HashMap<u64, Vec<_>>` added an allocation per entry** and made freeing the previous
  generation 7.4% of the row; a `hashbrown::HashTable` that stores the hash removed it.
- Net: about 20 M to under 10 M instructions per frame; 124x31 with ligatures 2.28 → 0.97 ms. On
  `btop-default`, total frame p99 4.09 → 3.15 ms and frames over 4 ms from 8 to 1.

Not taken: reusing the harfrust buffer (allocation was about 0.5%); a same-glyph memo (the whole
glyph lookup is about 5%, so the memo's ceiling is below the bar); colour-agnostic shaping runs,
which were conditional on the row staying above about 1.5 ms (it fell to about 1.0 ms).

### Flood cost per line (Task 163)

`flood_pipeline` benches the whole PTY-consumer drain (parse, handle, one `build_snapshot()`); gate
on both ids, because the batch-1 id stands in for the window's real snapshot frequency. A window
profile showed it a fair gate (same stages, about 85% of consumer cycles), though 20–25% high in
absolute cost. The cost was about 3,700 user instructions per `seq` line. The premise that a new row
is filled to full width was **refuted**: rows are sparse and trimmed.

- **Append without writing a blank first.** Inserting resized the row with a blank 64-byte cell and
  immediately overwrote it; a width-1 append at the end of the row now pushes the final cell.
  −12% instructions per line; other insert rows −30% to −45%.
- **One spare cell vector.** Eviction keeps the evicted row's cleared vector and the next new row
  is built from it, bounded at 512 cells (32 KiB) so one wide line cannot pin memory, and counted
  in the heap accounting. In a flood the evicted row is always live, so every new row reuses one.
  −10% per line; eviction rows −25%.
- **A boxed row-cache slot.** The slot is 8 bytes instead of 144, so a `RowStore` slot went from
  284 to 148 bytes and compaction copies half as much: flood rows −10% to −12%, scrollback
  snapshots −11% to −14%, for one allocation per rebuilt visible row. A test pins the slot at one
  word.

Declined after measuring:

- **Keeping the parser's data capacity across reads** (−4% of the flood) measured −18% on ASCII
  and +15% to +34% on CJK, combining and emoji: instructions fell everywhere, but branch
  mispredictions rose 5–10x because a larger function fell out of line and changed the per-byte
  loop's layout. Gate parser changes on the non-ASCII rows, not on ASCII alone.
- **Compacting dead slots more eagerly:** no measurable gain, and the dead-slot bound doubles.
- **A ring layout for `RowStore`** breaks its contiguous-slice contract; **batched eviction** saves
  1–2% and lets scrollback exceed its limit; **shrinking `Cell` or `Row`** touches every reader;
  **memset blank fill** cannot work, because a blank cell is not all-zero bytes.
- Pooling flatten-cache entries and reusing the output vector across reads measured 2–3.5% and
  under 3% in the bench, adjacent to the layout-sensitive parser, and was not taken.

### The flood gap was saturation (Task 174)

`throughput` is an unthrottled flood, so every terminal saturates (1.6–1.9 cores) and CPU time per
second measures occupancy: a reading of "freminal +260–310 ms/s over the peers" could not tell a gap
from saturation, and an efficiency gain shows up as more lines per second, not less CPU. The harness
now counts lines and derives lines/s and CPU per million lines, and adds paced workloads at fixed
rates (800,000 and 1,900,000 lines/s, about 25% and 60% of the slowest terminal's ceiling), where
CPU per second is CPU per unit of work. A sample outside the rate tolerance is invalid. Per-thread
CPU comes from `schedstat`, so no freminal change was made for measurement.

Result: freminal's unpaced ceiling (3.70 M lines/s) is above WezTerm (3.53 M) and Ghostty (3.16 M),
and at equal work it uses the least CPU per line of the four terminals measured. **The earlier flood
gap was saturation, not inefficiency.** Paced, the consumer does not saturate, so the declined
candidates stay declined. Unpaced, the reader (about 841,000 reads/s of about 30 bytes) and the
consumer each sit near one core: the ceiling is a read-size question, not a parser one.

**Not explained:** in an unpaced flood the GUI thread uses more CPU than v0.13.1's did, 31–62 ms/s against 22–43. Nobody has found
the cause, so this is an open question and not an accepted cost. Look into it when a window profile shows 5% or more there, or when
a user reports what a flood costs.

---

## System Font Fallback: a Coverage Index (Task 164)

The old fallback walked every installed face on the GUI thread when shaping met a code point the
primary, bundled and emoji faces lack. Each step read a whole font file, so finding the one system
font that covers a glyph cost hundreds of milliseconds on first use and again after a settings
rebuild. A stream of distinct uncovered code points from terminal output cost one full walk each,
which is a trust-boundary concern as well as a latency one.

- **The index is built from installed fonts only, never from terminal bytes.** For each
  file-backed face, in fontdb order, it stores the face's path and collection index and its coverage
  as sorted, coalesced ranges; a lookup returns the first face that covers the code point, the same
  winner the walk would pick. Files are read through fontdb's memory-mapped access, so freminal
  needs no `unsafe`.
- **One index per process, built on a background thread, shared by every window, never persisted.**
  The GUI takes no lock (it is published through an `ArcSwapOption`). A font installed mid-session is
  picked up on restart.
- **The walk stays as the fallback while the index builds**, so nothing is slower than before; once
  the index is ready an uncovered code point costs no file reads and a hit reads only the winning
  face.
- **The result cache is bounded** (4096 entries, cleared when full), so distinct uncovered code points
  from output cannot grow it.
- **swash's charmap enumeration is used rather than a new direct dependency.** It iterates every code
  point of a format-12 group, so a malformed font with a huge group would slow the background build;
  accepted, because a slow build only delays the index (the walk covers the gap). Measured: 438.6 ms
  for 4,770 real faces. Reopen if a slow build is reported.
- Measured: a new uncovered code point 5.16 ms → 832 ns on a 200-face fixture (the gate was 100x);
  first use of an unseen code point end to end, slowest frame 115.7 → 8.8 ms.

### The Settings font picker: the uniform-ASCII rule (Task 178)

fontdb's `monospaced` flag is the `post` table's `isFixedPitch`, which the non-Mono Nerd Font
variants clear because of their wide icon glyphs, although their text cells are uniform. A family is
therefore listed if fontdb flags it monospaced, or if one of its faces maps at least 90 of the 95
printable ASCII characters with one non-zero advance (unscaled units, so equality is exact).

- A character counts only if the cmap lists it directly. swash aliases U+0020–U+00FF onto U+F020…
  for a symbol cmap, so a dingbat font with one advance would otherwise be offered and draw no text.
  Coverage lookups keep the alias, where it is correct.
- The check runs on the index build thread (about 1 µs per face), and the picker uses fontdb's flag
  alone until the index is ready, so the list can grow the next time Settings opens. Only families
  the renderer's own database can load are listed.
- A lookup-miss regression of 8–12% with unchanged lookup code is unexplained and accepted: about
  20 ns, paid once for each character that no font covers, because the result is cached.

---

## A Pending Shader Clear Must Not Create the Window FBO (Task 166)

After Apply in Settings, the main window's grid stayed blank until the pointer entered it. Three
hypotheses were refuted by a desktop run with Wayland protocol logging: damage (the rebuild frame's
damage is the whole pane rect), compositor frame-callback withholding (every commit got its callback
within 30 ms) and swap damage narrower than the grid.

The cause was not font-specific. Apply queued a window-shader clear whenever no shader was
configured; the next frame's pre-pane callback created the window FBO for that pending clear, the
panes drew into it, and the post callback took the clear and destroyed the FBO without compositing
it. That frame's pixels were lost and nothing redrew them.

- A clear never creates the FBO. It destroys an existing one before the panes draw, because panes
  pick their render target when they draw.
- A clear is queued only when a shader is active; otherwise a pending compile is cancelled, so an
  Apply with no shader no longer recompiles a passthrough program.
- The renderer's lazy GPU init runs before the FBO is created, because init deletes the FBO. A failed
  first compile on a window with no user shader releases the FBO after compositing, so the window
  does not stay in passthrough mode repainting every 16 ms.
- The render-target choice lives inside the pane paint callback, which no headless harness reaches,
  so that wiring is covered by a manual check; the renderer logic has recording-GL tests.

---

## Chrome Fonts Depend on the Family Alone (Task 167)

A font-size change stalled about 230 ms, once for the Settings preview and once on Apply, with
0.2 ms of shaping. At least 95% was system-font resolution (each full font-database scan cost
150–170 ms and ran once or twice); egui's own font rebuild was 3–6 ms.

- **egui's font definitions carry no size**, so the chrome font configuration has no size and a
  size-only change does nothing to the chrome fonts. The preview stays; it was made cheap, not
  removed.
- **`ChromeFonts` owns a window's chrome definitions, keyed by family.** Asking for the family in
  place is a no-op; a family whose file could not be read is retried.
- **System resolution happens once per process:** one font-database scan, the emoji choice and the
  last-resort reads, shared as `Arc` blobs.
- **The named-family cache keeps only the latest resolution.** An unbounded cache would keep every
  file the user previews while browsing (tens of MB for CJK families). A name with no match is
  memoised; a failed read is not, since that failure is about the file.
- **The face index travels with the bytes**, so face N of a `.ttc` reaches egui as face N, and the
  colour-font check tests the face that is drawn.
- Measured: size change 143 / 234 ms (default / named family) → 0.007 ms; warm family change
  0.5–2.2 ms. The first construction (about 185 ms) is paid once at startup, as before.
- **The Settings window owns a `ChromeFonts` of its own**, because it has its own egui context. It
  is built with the window and refreshed while the window is open, once a drafted family settles, so
  the font sample shows the draft. The refresh has to wake the window itself: a settled preview
  repaints only the terminal windows.
- Tests of fonts do not scan the host's fonts (about 0.8 s and host-dependent): they construct the
  font manager on an empty database, and two named tests keep the real constructors. In a test build
  the GUI's own window and Settings-window setup does the same, so the shared `gui_with_windows` fixture
  and every window a test opens are covered too. Benches keep the scan in untimed setup.

---

## Resize Keeps the Cursor on Screen (Task 168)

A primary-screen resize used to leave the cursor in scrollback, so the next write landed in a
history row. It happened on a narrowing reflow and equally on a height shrink: no height path clamped
the cursor into the visible window. Row identity rules are in the `freminal-row-addressing` skill.

- **Keep content, not the cursor's line.** Peers split in two. One family (xterm, VTE, Alacritty on a
  height change) keeps the cursor on its line and drops everything below it, whatever it holds. The
  other (kitty, WezTerm, Ghostty, Alacritty on a width change) keeps non-blank content, drops trailing
  blank rows, and when the cursor's line still leaves the screen pins the cursor to the top row at
  its old column. freminal follows the second: no output is ever lost; the price is that, in the rare
  case the cursor's own line goes into history, the cursor leaves its line.
- **Drop only what the resize needs.** After the reflow and height change, blank rows below the cursor
  are dropped, but only as many as the first row of the cursor's logical line sits above the window.
  A width-only grow drops none, and after `clear` the prompt stays on the top row. Counting from the
  line's first row keeps a wrapped prompt or long command on the top row after a narrowing. Rejected:
  dropping every blank row on any resize (a resize after `clear` pulled the cleared history back), and
  dropping up to the full height reduction. The count includes distance the line was already above
  the window, so a height grow can drop a blank row too; only blank rows go, and a test pins it.
- **Blank means blank by content:** every cell a default space, however it got there. This is
  stricter than all three peers: a background-coloured or hyperlinked blank row is kept, because
  dropping it would lose a coloured fill. A row an image placement touches is never blank, and the
  cursor's row is never dropped.
- **Dropped rows are a remap, not silence.** Popping rows re-issues row numbers, so a GUI anchor on a
  popped row would alias the next row pushed. The drop records an O(1) cut stage in the reflow log
  (kept rows map to themselves, dropped rows are gone). Rejected: the GUI dropping anchors when the
  next row number moves backwards, which a pop followed by new rows between two frames hides, and
  which cannot fix an in-flight copy. See "GUI Anchors Follow Reflows (Task 159)".
- **Marks and the saved cursor** on dropped rows are clamped to the last surviving row; a DECSC slot on
  a dropped row is never restored onto history.
- **Reverse index stays on screen.** RI tested the cursor's stored-row index rather than its screen
  row, so on the top screen row it stepped into scrollback. Invariant: the primary cursor stays in the
  visible window. Kitty `C=1` and iTerm2 `doNotMoveCursor` cannot reach scrollback either; tests pin
  them.

### Follow-ups (Task 177)

- **Kitty virtual-placement children protect their rows.** The placement floor for the drop is
  computed after the reflow, when the placeholders are nearly always above the window, so resolving
  against the live screen protected nothing. It resolves against the window extended upward by the
  drop limit (slightly conservative). Deletes keep the unextended window.
- **A scrolled-back view keeps its place across a resize**, translated on the PTY side: the view's top
  row is noted by `RowNumber` and followed through the reflow log. Translating the GUI's offset was
  rejected, because it is a mirror of the snapshot. Since Task 215 output keeps the view too, so a
  shell's redraw after the resize no longer undoes it (see "A Scrolled-Back View Keeps Its Place").
- **An autowrap at a region bottom marks the line wrapped** when the wrap scrolls whole rows, on both
  screens, so reverse wrap, reflow and URL grouping see one line, as in xterm. Column-confined scrolls
  and one-row regions keep a new logical line (deviations; full-width margins under DECLRMM scroll
  whole rows, see "DECLRMM Confines a Scroll Only When the Margins Are Narrower Than the Screen"). Whole-row scroll primitives keep the top row's own join, and a row pushed below an
  inserted blank starts a new line.

---

## An Erase Ends a Soft Wrap (Task 263)

A row that continues the row above it carries `RowJoin::ContinueLogicalLine`. Before Task 263 no erase
changed that mark, so a program that wrapped a line, erased it and printed separate lines in its place
left the second one marked. Widening the window then joined them (`one` and `two` became `onetwo`), and
line selection, copy and URL detection joined them too.

- **No specification covers this.** ECMA-48 and the DEC manuals say what an erase does to cells and
  nothing about a stored wrap. The rule is matched to implementations. xterm (patch 415, `util.c`,
  `charproc.c`, `screen.c`) flags the row that wraps; freminal marks the row it wraps onto, so ending
  the wrap of row R means giving row R+1 `NewLogicalLine`.

  | Operation            | xterm's flag on the row               | freminal                                    |
  | -------------------- | ------------------------------------- | ------------------------------------------- |
  | ECH, DCH             | Cleared, whatever the count           | Same                                        |
  | EL 0                 | Cleared                               | **Ended only from column 0**                |
  | EL 1                 | Kept                                  | **Ended if no text is left on the row**     |
  | EL 2                 | Kept                                  | **Ended**                                   |
  | ED 0                 | Cleared from the cursor row down      | Same                                        |
  | ED 1                 | Cleared above, kept on the cursor row | Same, and the cursor row as EL 1            |
  | ED 2, ED 0 from home | Cleared on every screen row           | Same, and **the top row starts a new line** |
  | ICH, DECALN, writing | Kept                                  | Same                                        |
  | DECDWL, DECDHL       | Not compared                          | Kept                                        |

- **The differences are deliberate, and they are one principle. Do not "fix" them back to xterm.** xterm's
  rule predates reflow: xterm never rewraps a line on a resize, so its flag only feeds `?45`, selection, printing and
  `dabbrev-expand`, and keeping it across EL 2 costs xterm nothing. A terminal that reflows pastes
  unrelated lines together. The terminals that do reflow end the wrap at EL 2:
  - **Ghostty** (`Terminal.zig`, `eraseLine`) resets it and says why in a comment: xterm preserves the
    flag for EL 2, but does not reflow.
  - **kitty** (0.51.1) keeps the flag in the row's last cell, so any erase that covers that cell clears
    it, EL 1 included. Replaying the reproduction through kitty keeps `one` and `two` apart.
  - **tmux** (3.8, `grid_clear_lines`) clears it for a whole-line erase, on that row and on the row above.
- **EL 0 ends a wrap only from column 0** (`R263.40`). From any other column it changes no wrap, whatever it erases. The
  cursor's column is meant literally: on the second half of a wide character that starts at column 0, the wrap stays.
  xterm clears its flag at every EL 0. This is the same principle as EL 2, applied the other way: fish redraws a
  wrapped line with an EL 0 in the gap before a wide character, and a reflowing terminal must not split that line.
  - **Why not judge what was erased.** Three finer rules were built and patched in turn, and each was refuted. They
    asked whether the blanked gap was too narrow for the character that starts the next row, whether any text was
    erased, and whether that text belonged to the wrapped line. Each needs to know where
    the row wrapped and where its line went on. The buffer does not keep those facts reliably: they go stale on a double-width
    row, when margins are set, moved or reset, on the lower rows of a tall block and after a scroll inside margins. Every one of
    the three split some line that had been whole before Task 263. The cursor's column is always known. **Do not refine
    this rule again from what a row holds.**
  - **What it costs:** a program that prints first and clears the rest of the row afterwards leaves the old wrap,
    as before Task 263. `one`, EL 0, new line, `two`, EL 0 over an old wrapped line still widens to `onetwo`. Clearing
    before printing (EL 2, or EL 0 at the start of the row) keeps them apart.
- **ECH and DCH split a line whose text is still there, and shells repair it.** Recorded from bash, zsh and fish with a wrapped command
  edited in the middle: bash sends DCH only on the last row of the command, and fish sends none. zsh sends it on every row, then
  writes the row's last character and the next row's first, which wraps the row again. No bash or zsh command was
  left split. A program that deletes inside a wrapped row and writes nothing after it does split the line.
- **The top row after a full clear.** xterm leaves the last scrollback row's flag set, so after `clear` the
  new prompt still continued old output, and widening joined them. tmux ends that wrap too when it clears
  the screen in place (with `scroll-on-clear` it moves the screen into its history instead). EL 2 and a
  partial ED leave a row's own mark about the row above alone, as xterm, kitty and Ghostty do.
- **An erase ends wraps only on the rows its sequence clears.** A tall text sizing block is erased whole, on every
  row it covers, whichever row the sequence named and whatever tore it (an erase, ICH, a scroll, IL, DL or a line
  size change). The wraps of its other rows stay.
  - **The wider rule was built first and withdrawn (`R263.27`).** It ended the wrap of every row whose last wrapping
    column an erase blanked. That needs to know which rows really hold a block and where each row wrapped. The buffer
    keeps neither reliably: a block whose top rows were evicted still has its old shape; the record of the column
    (`Row::wrap_column`) is missing after an alternate screen is narrowed past it, and after a scroll inside left and
    right margins it can say that there is nothing to attach to although the row still wraps. Each version of that rule split lines that no erase had
    touched. **Do not widen the rule again without first making those two facts reliable.**
  - **What the narrow rule costs:** a covered row that the sequence did not name keeps a stale mark when the block held
    its end. Separate text printed there later still joins the next row, as before Task 263.
- **EL 1 and ED 1 look at what is left on the cursor row.** Its wrap ends only when no text is left anywhere on the
  row. This needs no column, so nothing can make it wrong about where the row wrapped. A row of nothing but spaces
  counts as no text, even if the spaces were printed.
- **No erase reads the column a row wrapped at** (`Row::wrap_column`), for the reasons given under EL 0.
- **A line move treats a leftover block half as whole on its own.** A block counts as cut from above only if the row above
  holds its previous row, so IL, DL, RI, SD, an unscroll and a scroll of the region above no longer erase what is left of a
  block whose top was evicted, unless they cut between the rows that are left. This was
  first done for the wider rule. It does not depend on it: the half used to vanish.
  - **The same holds from below (Task 264).** DECALN overwrites a block's lower rows and can leave its top rows in the scrollback, so a block does not
    only lose rows from the top. A move up counts a block as cut only if the row below holds its next row, a restore of saved rows
    checks every row, and copy takes a block's text only if every row from its top to the copied one is still that block.
- **Two other things follow the mark.** The first is `?45`. Backspace at column 0 no longer steps back onto a row
  above that EL 2 erased, or that EL 1 or ED 1 left without text; in xterm it does. After an EL 0 that started past
  column 0 it does step back, as before Task 263; in xterm it does not. For EL 0 from column 0, ECH, DCH, ED 0, ED 2 and
  the rows above the cursor in ED 1 the change moves `?45` to what xterm does.
  The second is a combining mark typed at the start of a row whose wrap has ended (`R263.31`, `R263.33`). The row above no
  longer continues onto this one, so the mark has no base character in its line and is dropped, as on any row that starts a
  line. Before, it was added to the last character of the row above.
- **One mark for every reader.** Reflow, `?45`, line selection, copy, URL grouping and combining marks read the same
  `join`.
  A second mark for `?45` alone was rejected: the readers would disagree about where a line ends.
- **Overwriting does not end a wrap,** as in xterm and Ghostty (`FUTURE_PLANS.md` B.89).
- **Moving lines does not end one either, and that is a known limit** (Task 320). IL, DL and a
  scroll inside a region can put an unrelated line below a row that wrapped. The mark stays, as in xterm;
  Ghostty resets it, for the same reflow reason as here.
- **Real wraps still join.** Padded rows that autowrapped (a progress bar printed at full width with no
  newline) join on widening and come out shifted on narrowing. kitty breaks the same bytes at the same
  places. That is not a stale mark, and nothing here changes it.

---

## Insert Mode Wraps, and Writes a Run at a Time (Task 264)

Text typed in insert mode (IRM) used to vanish at the end of a row: the columns were opened first and the text
wrapped afterwards, so the last characters were pushed off the row. Wide characters were lost too.

- **Wrap first, then open columns.** Each character wraps if it does not fit, and the columns open on the row it lands on, as
  in xterm and kitty. A wide character that does not fit leaves the last column alone.
- **Columns open only between the margins,** and none with the cursor outside them. This is ICH's rule. Text that skips past
  a tall block into the margins opens its columns there.
- **Text with no room shifts nothing.** On a double-width or double-height row, text at a cursor past the last usable column is
  dropped before any column opens, as in xterm. Opening them first shifted the hidden half of the row.
- **REP is typed text.** `CSI b` follows insert mode, as in xterm and kitty.
- **A run that fits on a row shares one shift.** Shifting once per character made a long run on a 500-column row more than ten times
  dearer, and one `CSI 65535 b` far worse. The rule is that a run gives the same screen as the same characters one at a time.
  - **With autowrap off, an overflowing character may be skipped only once later ones have pushed it off the end of the shifted
    columns.** Keeping just the last character looks right and is wrong: on a double-width row the text ends at half the width and the
    shift runs over all of it. The grouping rule was wrong twice before a differential test pinned it. Do not write a second copy
    of it, for REP or anything else.
  - A single character goes straight to the write loop, which keeps ordinary typing cheap and keeps the comparison honest: the reference does
    not run the code it checks. The suite compares 4,000 random screens, and `multicell_ops` compares up to 16 insert-mode writes of each input.
- **A tall block in the way is still erased whole,** as for the other cell edits (see "Erasing a Text-Sizing Block Erases It
  Whole, History Included"). Text in replace mode skips past the lower rows of such a block. The two differ, and that is the
  current decision.

---

## The Recorded Wrap Column (Tasks 194, 264)

A combining character at the start of a continuation row attaches to the last cell of the row above. The row above records the
column its text wrapped at, because margins and widths change later (R194.7). `WrapRecord` says one of four things:

| Record       | Meaning                                                         | The combining character                                  |
| ------------ | --------------------------------------------------------------- | -------------------------------------------------------- |
| `Unrecorded` | Nothing is known                                                | Attaches at the last column of the current margins       |
| `Column`     | The last column written before the wrap                         | Attaches there                                           |
| `Unused`     | What came next was too wide, so the wrap left this column as is | Attaches to what stands there now; dropped on a blank    |
| `NoCell`     | The text wrapped after was scrolled away or cut off             | Dropped                                                  |

- **"Nothing recorded" and "scrolled away" are different states.** Both were once a missing record. The fallback to the margins was right for
  one and put the character on a wrong letter for the other, and nothing in the fallback could tell them apart.
- **An unused column is judged when the character arrives, not when the text wraps.** In between, the column can be written or the row reflowed.
  Judged at the wrap, the rule dropped characters that belonged on text. A recorded value is safe to keep when it is a fact about the
  past (where the text wrapped) and not when it is an answer about the present (whether a cell is blank).
- **`NoCell` is an early answer, and right to be.** Whether the row below still continues this text cannot be read from the cell, and being wrong only
  drops a character. Bringing the record back when text is written there was measured: it puts characters on wrong letters.
- **In a scroll inside left and right margins the record moves with its text.** If the text did not wrap onto the next row, or was
  separated from it, the row gets `NoCell`. Dropping every record in the scrolled columns was tried first, and lost far more
  characters than it corrected. The wrap mark itself does not move, so some characters are still dropped: `FUTURE_PLANS.md` B.113.
- **It fits the two bytes the record always had.** Columns up to 32,765 can be stored. A larger one becomes `NoCell`, because a
  dropped character is better than one on the wrong letter.
- **Only a comparison with the old code found the faults in the first versions.** The suite, clippy and the fuzz corpus all passed on them. A
  random generator for this must overwrite old rows often and resize, because every fault here comes from stale state.
- **A comparison cannot find a fault that both sides share.** Text moved past a tall block recorded an unused column as written on `main`, in the new
  code, inside margins and on an ordinary screen alike, so every comparison agreed. More input does not help; a check that knows what is correct
  does. The seeded test for tall blocks states the rule itself: no mark on a column that was blank before the write and still is.

---

## Reverse Wraparound and Cursor Back Follow xterm (Task 175)

BS, CUB and VT52 `ESC D` share one routine shaped after xterm's `CursorBack` (described, not
copied). No per-step loop runs over the application-supplied count: the column is closed-form and
the `?1045` cycle through the scroll region is reduced modulo its height.

- **Rules.** Both reverse-wrap modes need DECAWM. A pending wrap only clears (it consumes one move
  when a mode is set). Margins are the DECLRMM margins or the full width. `?45` wraps only into a row
  above that autowrap continued; `?1045` wraps into any row, and from the region's top row to its
  bottom row. The cursor never enters scrollback; on the top screen row above the region it stays put
  (xterm leaves this undefined; Ghostty also stops). Double-width target rows land on the full right
  margin, as in xterm.
- **Deliberate deviations from xterm.** A count from a pending wrap with a reverse-wrap mode moves
  `n - 1` columns, not xterm's `n - 2` (an apparent xterm off-by-one; BS is the same either way).
  After a failed `?45` wrap below a region the cursor stays on the last row reached; xterm leaves it
  one row up.
- **Later deviation, also deliberate (Task 263): `?45` does not step back onto a row that EL 2 erased, or
  that EL 1 or ED 1 left without text.** xterm keeps its wrap flag there. freminal
  ends the wrap because it reflows and xterm does not. After an EL 0 that started past column 0 the cursor does step
  back, and in xterm it does not; see "An Erase Ends a Soft Wrap".
- **Entering VT52 mode saves and clears what xterm clears** (DECAWM, `?45`, `?1045`, DECLRMM and its
  left/right margins (the top/bottom region is kept), DECOM, IRM, LNM including the Enter key's copy, and the SGR rendition); `ESC <` restores
  them. The OSC 8 hyperlink is kept. DECSCNM is left alone: xterm clears the flag without repainting,
  so its screen stays reversed. RIS drops the save; DECSTR keeps it.
- **Origin mode honours the left margin.** With DECOM and DECLRMM on, absolute column moves and the
  home position are margin-relative and clamped, and CPR reports margin-relative columns. DECRC with
  DECOM caps the row at the region bottom and the column at the right margin (upper bounds only, as in
  xterm).
- **Private status reports as xterm answers them, truthfully.** `CSI ? 6 n` is DECXCPR, a named
  report form rather than a bool, and private replies carry the `?` introducer. freminal answers the
  DEC private queries xterm answers, with truthful values, and never one xterm does not; `CSI ? 25 n`
  says user-defined keys are locked, because freminal has no DECUDK (xterm says unlocked). Plain and
  private DSR read the first two parameters, each saturating at 65,535; `CSI n` with no parameter
  gets no reply.
- Measured: the routine costs about the same as the old CUB path. The pending-wrap cursor state and the
  remaining parity items are in "Pending-Wrap Cursor State".

---

## CSI Dispatch and the Pre-Kitty Safety Gate (Tasks 126, 128)

### The sequence is the key, not the final byte

The parser used to dispatch on the final byte alone. A private marker (`?`, `>`, `<`, `=`) sat
inside the parameter bytes and intermediates were consulted for two finals, so a sequence that
merely shared a final byte ran as the wrong command: kitty's unscroll `CSI Ps + T` scrolled,
XTPUSHCOLORS `CSI Ps # P` deleted characters, DECSACE `CSI Ps * x` wrote an unsolicited
DECREQTPARM reply, DECRARA `CSI … $ t` could resize the window, and kitty's multiple-cursors
clear `CSI > 0;4 SP q` wrote an XTVERSION reply into the application's input. Every kitty
extension added later would have collided the same way, so routing was fixed once, ahead of
them, rather than per protocol.

`CsiKey` (prefix, intermediate, final byte) is the identity of a sequence. Classification is
pure and total: a private marker anywhere but the first parameter byte is an error, and two or
more intermediates are one `Multiple` shape that no route accepts. `dispatch_csi` selects a
small group function on `(prefix, intermediate)`, then a handler on the final byte.

- **Strict, never falling through.** A key with valid grammar and no route is recognised and
  unhandled: one warn-level log, no output. It never runs the handler of a sequence that shares
  its final byte. `TerminalOutput::Invalid` is reserved for a routed key whose handler rejects
  its parameters. The warn level is a maintainer decision: a probing application can make the
  log noisy, and that was accepted so that an unsupported sequence is visible.
- **Handlers keep their signatures** and still receive the prefix byte in `params`; the router
  only routes. A new protocol adds an arm in one group plus a handler.
- **Bare `CSI Ps q` is not DECSCUSR.** DECSCUSR requires the SP intermediate; the bare form is
  xterm's DECLL, which freminal does not implement. XTVERSION accepts exactly `CSI > q` and
  `CSI > 0 q`.
- The routing table in `csi_dispatch.rs` is the single list of what freminal accepts. The
  exhaustive matrix test (`tests/csi_dispatch_matrix.rs`: every prefix, intermediate shape and
  final byte, plus the exact output of every routed key) keeps it honest: a swapped handler or a
  newly reachable key fails it.
- tmux passthrough payloads go through the same router (see "Reverse Path and Capability
  Queries (Task 130)"), so there is no second CSI dispatcher.

### Sub-parsers carry no trace buffer

Every escape sequence built a fresh sub-parser that embedded an 8 KB `SequenceTracer` ring,
about 16 KB of memory traffic for a 15-byte SGR; `perf` put memmove and memset at 26–36% of
`bench_parse_sgr_heavy`. The tracer duplicated bytes the parser already holds, so sub-parsers
render diagnostics from what they have, with sequence bytes in logs bounded to 256 (head, tail
and an omitted count). `ParserInner` fell from about 8.3 KB to about 80 bytes; a size test keeps it
under 128. Measured: SGR-heavy parsing about 25% faster, plain text about 15%, a full parse-and-handle
frame about 5%. The CSI parser also reuses its buffers across sequences.

An apparent +7% on the SGR benchmark after the router landed was investigated rather than
accepted or dismissed: interleaved A/B runs gave the same median and the CSI parser's share of
samples fell. A one-off regression reading is not a verdict until interleaved runs agree.

### Kitty file transmission is a trust boundary (Task 126)

`t=f` and `t=t` read a path the program names, so the path is never used as given. The rules
follow kitty's own and live in `terminal_handler/host_fs.rs`, shared with file transfer (see
"Kitty File Transfer (Task 102)"); wire behaviour is in `KITTY_PROTOCOL_REFERENCE.md`. Whether
transmission is allowed at all is a `[security]` policy, off by default (see "Security
Defaults and Disclosure (Task 148)").

- Canonicalise and refuse `/proc`, `/sys` and `/dev` (component-wise) before opening: opening a
  device node has side effects, and a failed open reveals whether a file exists. `/dev/shm` is
  exempt because clients legitimately use it.
- Open with `O_NONBLOCK | O_NOFOLLOW`, so a FIFO cannot block the PTY thread and a swapped-in
  symlink fails, then require the opened handle to be a regular file (`fstat`, not a path test).
  Read at most the protocol's data cap.
- Every failure answers one reply, `EBADF:Failed to read image file`. Distinct errors would let
  a program probe which files exist and are readable; the reason goes to a debug log with no
  contents.
- `t=t` deletes only a file under a known temporary directory whose **full path** contains
  `tty-graphics-protocol`, as the spec says (matching the file name alone was rejected). On unix
  the file is re-opened relative to a parent-directory handle, its `(dev, ino)` compared with the
  file that was read, and removed with `unlinkat` relative to the same handle. Pathname
  resolution can no longer redirect the unlink to another directory. A residual window remains
  between the identity check and the unlink: someone with write access to that directory can
  replace the entry, and the replacement is then removed.

---

## Unfocused Cursor (Task 127)

A pane without keyboard focus draws a steady hollow block: an inactive pane in a focused window,
or any pane in an unfocused window (the model kitty, Alacritty, Ghostty and WezTerm share).
Before this, inactive panes drew no cursor and the active pane of an unfocused window kept a
solid, blinking one.

### One pure decision

`cursor_appearance.rs` holds the whole decision. `cursor_focus(PaneFocus, WindowFocus)` yields
`Focused`, `InactivePane` or `UnfocusedWindow` (an unfocused window wins, because blink gating
needs that variant), and `resolve_cursor_appearance` yields `Hidden`, `Solid(style)` or
`Hollow`. Focus is GUI state and never reaches the snapshot or the PTY thread.

- **Hidden stays hidden.** DECTCEM off and password echo-off hide the cursor in every focus
  state.
- **Every style becomes the same hollow block** when unfocused, so the "not focused" signal does
  not depend on the application's DECSCUSR.
- **Steady, no trail, normal colour.** An unfocused cursor never blinks, so it schedules no
  500 ms wake; its trail snaps rather than animates; it uses the OSC 12 or theme colour.
- **`[cursor] unfocused_style`** (`hollow`, `unchanged`, `hidden`; default `hollow`). It previews
  live in Settings through `VisualPreview`.

### Geometry and patching

- One helper builds the cursor quads for the full rebuild and for the cursor-only patch, so the
  two cannot disagree. A hollow cursor is four non-overlapping inset quads (side edges span only
  the interior height, so corners are not double-blended), thickness
  `max(drawn_width * 0.1, 1)` in whole pixels, degrading to one filled quad when the cell has no
  interior.
- The background builder returns the exact range of the cursor's vertices (`CursorVertRange`).
  The cursor-only patch truncates to its start and appends, so a cursor that changes length
  (solid, hollow, hidden) cannot corrupt the offsets.
- **`cursor_vert_range` is `Option`, and `None` means "never built".** A first version used an
  empty decoration buffer as that signal; a cursor that was the only decoration and hid on
  blink-off made every blink-on frame a full rebuild and a `Full` present. Never use an empty
  vector as a "not built" signal.
- Focus is part of cursor change detection, because a focus switch changes the shape while
  visibility stays constant. A non-focused cursor pins its blink phase. Baselines advance only on
  frames that were drawn, or a move during a skipped frame leaves the old cursor on screen. The
  blink re-anchors when focus returns, so a refocused cursor does not open on its off half.
- A new window seeds egui's focus from the window's real focus, because egui-winit starts
  unfocused (assumption A14 in `EGUI_UPGRADE_ASSUMPTIONS.md`); otherwise its first frames would
  show a hollow cursor.

---

## Kitty Wire Infrastructure (Task 129)

Every kitty OSC, APC and DCS protocol had re-implemented the same plumbing (a `key=value`
splitter, a base64 decoder, a chunk accumulator), each with its own rules and no limits: four
splitters with four rule sets, an unbounded accumulator, and a `Vec::with_capacity` taken from a
sender-chosen size. The plumbing was built once; protocol modules keep their own typed models
and error enums.

### One tokenizer that reports; consumers decide

`freminal-common/src/key_value.rs` yields `Pair { key, value }` (split at the first `=`, so a
value may contain `=`) or `Bare(segment)`, skips empty segments, and past the item cap yields
one `TooManyItems` and stops. It does not decide what a bare item, an empty key or an empty value
means: each consumer keeps its own rule, which is why four protocols with incompatible rules
could migrate without a behaviour change. The cap is 64 items for every consumer; OSC 99,
graphics, OSC 5522 and OSC 7501 treat overflow as an error, the others ignore the excess.

### base64: typed, lenient by default, streaming

- `decode` is lenient (padding optional) but returns a typed error, and rejects a dangling single
  character (`len % 4 == 1`) and padding beyond the final quantum. Both are invalid under
  RFC 4648 and previously decoded silently to wrong bytes.
- `decode_strict` requires padded, multiple-of-4 input. Protocols choose strict or lenient
  deliberately (OSC 5522 strict, OSC 52 lenient).
- `StreamDecoder` accepts a chunk that ends mid-quantum or with its own padding. OSC 99 needs
  it: its spec permits both encode-then-chunk and chunk-then-encode, and decoding each chunk
  alone corrupted the first style. Graphics requires non-final chunks to be a multiple of 4, so
  per-chunk decoding there is conformant.

### Bounded chunk assembly

`BoundedChunkAssembler` is the one accumulator for a chunked payload. Chunk length is checked as
received (encoded), the total on decoded bytes. An error poisons the assembler; abandonment means
the owner drops it. Nothing pre-allocates from a sender-supplied size.

- Caps: graphics 400 MiB (kitty's own limit), iTerm2 multipart 64 MiB, OSC 99 1 MiB per
  notification.
- Exceeding a cap abandons the transfer with a size-only warn. Whether a reply follows is the
  protocol's decision, not the plumbing's: kitty graphics answers an addressed transfer with
  `ChunkTransferTooLarge`, subject to `q=` like every graphics error; iTerm2 and OSC 99 have no
  error reply and drop the transfer silently.
- Abandoning must also discard the tail, or the remaining continuation chunks were read as a new
  transmit and the final one produced a spurious `EINVAL`. Kitty transfer state is therefore
  `Idle | Receiving | Discarding`; `Discarding` swallows only bare continuations, so a new
  command after an abandonment whose final chunk never came is still processed.
- OSC 99: a dropped id leaves a tombstone, or a later chunk for it started a fresh notification
  and a `d=1` tail displayed a truncated one.
- `o=z` inflation is read through a limit; over the limit takes the corrupt-stream reply. A
  1 MiB compressed payload otherwise inflated to about 1 GiB and made the assembly cap cosmetic.

### Parser byte caps

OSC, APC and DCS accumulation is capped per target, default 1 MiB. DCS (sixel, tmux passthrough)
and OSC 1337 get 64 MiB, because one large sequence is legitimate there; other OSC numbers that
carry payloads (52, 66, 5113, 5522, 7501) have their own caps. kitty's cap is 256 KiB; freminal
is more generous because it also implements iTerm2 images and sixel.

- Over the cap the buffer is released at once and only terminator-detection state is kept
  (length, previous-ESC, and for tmux DCS the run of consecutive ESC bytes so the odd/even rule
  holds). The sequence is consumed through its real terminator, nothing is emitted, and one warn
  names the introducer, cap and length. Text after it prints normally.
- The cap counts stored bytes before the terminator. A trailing ESC is not counted until the next
  byte shows it is not the start of ST; counting it made the real limit `cap - 2`.
- The OSC number is examined only once the body passes the smallest per-number cap (OSC 7501's,
  about 4 KiB), so the common path is one length comparison.
- **C0 inside an OSC follows xterm and the VT500 parser:** CAN and SUB cancel the string, other
  C0 bytes and DEL are ignored without disturbing ST detection. Before, LF inside an OSC returned
  to ground and printed the rest of the payload as text, letting a program inject visible text.
  kitty never aborts; xterm/VT500 was the maintainer's choice. (A bare ESC is a separate rule:
  see "Escape-Sequence Tie-Breaks (Task 147)".)

### OSC dispatch takes raw bytes

The dispatcher parses only the OSC number and hands each target its raw body. The old design
split every OSC on `;` and required UTF-8 fields, so one non-UTF-8 byte invalidated every OSC,
including the raw-payload ones. Consequences, all intended:

- Targets that need tokens tokenise for themselves; raw targets validate their own input.
- The terminator strip removes exactly the terminator. Stripping every trailing `\`, BEL or ESC
  made `OSC 0;C:\ BEL` set the title `C:`.
- OSC 0/1/2/7 take the whole remainder after the first `;`, as xterm and kitty do, so a title
  containing `;` is not truncated and a title `?` is a title, not a query.
- OSC 8 is `params ; URI` split at the first `;`, so `http://a;b` survives; an empty URI ends
  the link.

### Logs and tests

- Warn-level logs carry no payload bytes or strings derived from them: the introducer, the OSC
  number, a sub-command name freminal defines, and lengths. Payload detail goes to `debug!`,
  bounded. The rule is in `freminal-trust-boundary` and `freminal-kitty-protocol-work`.
- Log-capture tests install one process-global, always-interested subscriber that routes events
  to a thread-local sink. With a per-thread default dispatcher, `tracing-core` caches a
  callsite's interest process-wide from whichever thread reaches it first, so a parallel test
  thread with no subscriber made the callsite permanently silent (7 failures in 200 runs before,
  none in 300 after).

---

## Reverse Path and Capability Queries (Task 130)

Every reply to the application is framed by the handler (S8C1T-aware), except the VT52
`ESC / Z` identify reply (it has no C1 form) and the ENQ answerback, which are written raw. Every
reply is truthful about what the host delivers. A reply the PTY thread can answer is produced there in byte-stream order, so it
precedes a following DA1. A report that needs GUI state (window position or state, the title,
the icon label, a clipboard read) is deferred to the GUI and can arrive after a DA1 sent later in
the same read. The operational rules are
the `freminal-reply-path` skill; this section holds the reasons.

### Outputs are processed in order

`TerminalState` processes parsed outputs one at a time: handler, its own mode sync, its own RIS
reset. Previously a whole batch went through the handler, then mode sync, then a post-hoc RIS
scan, so a DECRQM reply for a `TerminalState`-owned mode landed after a DA1 that followed it in
the same read (breaking the query-then-DA1 detection recipe), and `ESC c` followed by `CSI ?1h`
in one read lost the `?1h`. Batch benchmarks moved within ±5%.

### tmux passthrough goes through the real parser

- The handler un-doubles the ESC bytes and queues the inner payload, whatever its introducer.
  `TerminalState` parses each payload right after the output that produced it, with a fresh
  parser seeded with the outer VT52 and S8C1T modes, recursively to a depth of 4.
- A fresh parser per payload cannot splice into the outer parser's partial sequence (the old
  queue was fed into the main parser at the end of the batch), and an incomplete inner sequence
  is discarded, not leaked.
- Rejected: a second CSI dispatcher for passthrough. It covered cursor and erase only and
  predated prefix-aware dispatch.
- **Replies are never tmux-wrapped.** tmux reads the outer terminal's replies as key input and
  never unwraps `ESC P tmux;`, so wrapped replies arrived as garbage keystrokes. kitty, WezTerm
  and Ghostty reply unwrapped.

### Reply framing and GUI replies

- DECRPM bodies are formatted without the introducer; every DECRPM, `CSI ? u` and the `?2031`
  reply goes through the handler's framing. The only raw writes left are the VT52 `ESC / Z`
  reply (no C1 form) and ENQ.
- The GUI never formats reply bytes. It sends `InputEvent::Reply(GuiReply::…)` with structured
  fields and the handler frames and sanitises. Replies are not recorded to FREC.
- A reply that echoes application-supplied text (title, icon label, OSC 52 selection, OSC 99 ids,
  XTGETTCAP names) is sanitised in the one serialiser every GUI reply passes through: an
  application can set a title containing `ESC [6n` and have `CSI 21 t` type it into its own
  input (the title-report injection class, CVE-2003-0063). XTGETTCAP answers a bare
  `DCS 0 + r ST` for a non-hex name, as xterm specifies.
- A closed pane's shell must not stay alive while a notification is shown. The pane owns an
  `Arc` of its reply sender and long-lived helpers hold a `Weak`; a reply for a closed pane is
  dropped.

### Host capabilities

Facts the PTY thread cannot know (configuration, platform) are typed in `HostCapabilities`
(`freminal-common`), seeded at spawn and re-sent as an input event when the config changes.
Rejected: an `ArcSwap` for config, which would put shared mutable state across the thread
boundary the architecture avoids.

- The registry holds only host-dependent facts. Answers intrinsic to the handler's own
  implementation (DA1, XTGETTCAP, kitty `a=q`, `CSI ? u`, DECRQSS) stay in the code that
  implements them, because that code is their source of truth. The default answers nothing as
  supported.
- OSC 99 `p=?` is answered by the handler in stream order and only with what the host delivers.
  While notifications are disabled or routed nowhere, the terminal does not speak the protocol:
  `p=?` gets no reply and every OSC 99 request is dropped before reassembly. Dropping only the
  query would leave a terminal that ignores a notification yet caches its icon.

### Reply-content bugs found on the way

- DECRQM for ANSI modes must not use the DEC-private form (LNM is `20;Ps$y`, IRM `4;Ps$y`), and a
  DECRQM for LNM or IRM must not write `Query` into the stored state (it flipped Enter encoding
  and insert mode).
- DECSCLM is recognised but never settable, so DECRQM reports it permanently reset.

---

## Screen-Scoped State and the Reset Lifecycle (Task 131)

Wire behaviour is in `KITTY_PROTOCOL_REFERENCE.md` (the per-screen kitty stacks) and the
escape-sequence data under `docs/vt/`. This section records the model. The rule for every choice
below: follow the reference terminals' consensus; on a split, follow xterm and Ghostty (xterm
defines the modes and Ghostty matches it deliberately); kitty wins for kitty-protocol state.

### The three alternate-screen modes

- `?47` switches screens only: no save, no clear; cursor position and attributes are kept.
- `?1047` enters as `?47`; leaving from the alternate screen clears it, then switches.
- `?1049` enter: DECSC on the current screen, switch (a no-op if already there), then clear. A
  second `?1049h` re-saves into the alternate slot and clears, leaving the main screen's save
  untouched. `?1049` leave: switch (a no-op if already there), then DECRC unconditionally, so
  `?1049l` on the primary screen restores the cursor (xterm).
- Alternate contents persist; only `?1049` enter and `?1047` leave clear them. The clear uses
  the current background (BCE), as xterm and Ghostty do (kitty and WezTerm use the default).
- Before this, all three modes shared one save-clear-home path, which is what let a second
  `?1049h` move the alternate keyboard stack over the parked main one.

### Per-screen state is a type, not a convention

`ScreenScoped<T> { primary, alternate }` has no "active" notion; it is indexed by the buffer's
kind, so enter and leave are idempotent by construction. Per screen: the kitty keyboard stacks
(the alternate stack persists between sessions, as kitty's does), the OSC 22 pointer-shape stacks,
the DECSC slot, and the kitty placement maps (`d=a` and `d=A` act on the active screen only, as
kitty's per-screen graphics manager does). Global on purpose: scroll margins (shared in xterm,
Ghostty, WezTerm and kitty; a switch does not touch them) and in-flight transfer state, which is
stream state.

### Parked screens

- The `Buffer` parks exactly the inactive screen (the alternate may also be absent). The cursor
  keeps its screen coordinates across a switch; it is not restored from the parked screen.
- A parked screen keeps a reflow anchor used only to anchor reflow and shrink trimming while it
  is resized; it is never restored. Without it a home cursor made a shrink trim the wrong rows.
- A parked alternate is resized eagerly, so every store matches the buffer's dimensions. Its
  images and placements persist under repeated `?47` use; kitty keeps its alternate graphics
  manager across toggles too.
- Clearing installs a fresh `RowStore` at the old next row number, so no mark, placement or
  horizon aliases the blank rows; RIS keeps both row-number namespaces monotonic. Alternate
  marks and blocks are dropped on every leave, because the GUI never shows gutters there. The
  selection is cleared on a switch, because alternate rows are a different namespace
  (`freminal-row-addressing`).
- A real switch also ends the live OSC 8 hyperlink (kitty and Ghostty do) and removes the extra
  cursors; an idempotent request does none of this.
- Accepted costs: a first-ever alternate entry builds two row stores, and a parked primary's
  popped padding rows can hold no marks (marks sit on the cursor row, which a padding pop never
  removes).

### The reset table is exhaustive destructuring

`TerminalHandler::reset(ResetKind::{Hard, Soft})` destructures `self` with no `..`: every field
is reset per kind or bound to `_` with the reason it survives, so an unclassified new field is a
compile error. This replaced two hand-maintained lists that had drifted. `full_reset` adds the
DECCOLM width restore; `TerminalState` resets the state it owns (its modes, DECCKM, DECNKM).
Mode changes caused by a RIS govern the next byte of the same read (see "Escape-Sequence
Tie-Breaks (Task 147)").

| State                                   | RIS                                 | DECSTR                                           | Why                                                          |
| --------------------------------------- | ----------------------------------- | ------------------------------------------------ | ------------------------------------------------------------ |
| DECCOLM width                           | restored only if DECCOLM changed it | unchanged                                        | xterm resets column mode only if 132-column mode is on       |
| Cursor style (DECSCUSR)                 | configured style                    | configured style                                 | xterm, Ghostty; `CSI 0 SP q` also means the configured style |
| DECTCEM, IRM, DECNRCM, SGR, G0–G3       | default                             | default                                          | VT510 Table 5-9                                              |
| `?45`, `?1045`                          | off                                 | off                                              | xterm, Ghostty, WezTerm (`?45` defaults off)                 |
| `modifyOtherKeys`                       | 0                                   | 0                                                | xterm, Ghostty, WezTerm                                      |
| OSC 4 palette                           | reset                               | reset                                            | xterm, Ghostty, kitty                                        |
| Dynamic colours (OSC 10–19)             | reset                               | kept                                             | kitty, Ghostty, WezTerm reset on RIS; xterm keeps on DECSTR  |
| DECAWM                                  | on                                  | on                                               | xterm, Ghostty, WezTerm, kitty (VT510 says off)              |
| DECLRMM and margins                     | off, full width                     | off, full width                                  | consistency with the DECSTBM reset                           |
| Kitty keyboard stacks, both screens     | cleared                             | cleared                                          | kitty `do_screen_reset`                                      |
| OSC 22 pointer stacks, both screens     | cleared                             | cleared                                          | kitty `do_screen_reset`                                      |
| Extra cursors and their colours         | removed                             | removed                                          | kitty multiple-cursors spec                                  |
| Paste events and paste tokens           | off, tokens dropped                 | off, tokens dropped                              | tokens go with the mode that issued them                     |
| Bare-form XTSAVE keys                   | cleared                             | cleared                                          | see "Saved Modes and Extra Cursors"                          |
| OSC 9;4 progress                        | reset                               | reset                                            | freminal-private                                             |
| DECCKM, DECNKM, `?1036`, `?1039`        | default                             | default                                          | VT510 Table 5-9 (`TerminalState` modes)                      |
| DECSC slot, per screen                  | both emptied                        | active slot set to home, default SGR and charset | xterm, Ghostty                                               |
| Sixel display mode and colour registers | default                             | kept                                             | xterm                                                        |
| S8C1T, DECANM, VT52 saved state         | 7-bit, ANSI                         | kept                                             | xterm                                                        |
| Escape-key and in-band-resize modes     | off                                 | kept                                             | convention                                                   |
| Graphics, iTerm2, OSC 99, 5522 writes   | idle, dropped unanswered            | kept                                             | stream state, not screen state                               |
| OSC 5113, paced replies, prompts        | kept                                | kept                                             | a reset must not abort or orphan them                        |
| Program-status records (OSC 7501)       | removed                             | kept                                             | they describe hosted programs, not modes                     |
| FTCS state, last exit code, REP char    | reset                               | kept                                             | the shell has not changed                                    |
| Placements, images, blocks              | emptied                             | untouched                                        | buffer reset                                                 |
| Transport, OSC 7 cwd, host facts        | kept                                | kept                                             | they describe the host or process, not the terminal          |
| Parser in-flight sequence               | kept                                | kept                                             | bytes after the reset still belong to it                     |

Deviations from the literal VT510 DECSTR table: DECAWM goes on (as every reference terminal
does; xterm records the deviation in its own source); DECLRMM goes off with full-width margins,
for consistency with the DECSTBM reset; and kitty state (both keyboard stacks, the pointer
stacks, extra cursors) is cleared.

### DECSC saved state (per screen)

- Buffer half: the position, held as the cell's row number and column so it follows its text
  through reflow, height change and eviction (Ghostty's saved-cursor pin; an evicted or
  off-screen cell restores to the top-left); DECOM; the pending-wrap flag (xterm, Ghostty,
  WezTerm; kitty loses it).
- Handler half: the charset state (G0–G3, GL, GR and a pending single shift) and the SGR
  rendition. An open OSC 8 hyperlink is deliberately not saved (xterm, kitty, Ghostty).
- DECRC with an empty slot homes the cursor and resets SGR and charset (xterm, Ghostty); this is
  reachable on every first alternate session. DECRC under DECOM clamps to the screen only
  (kitty, Ghostty, WezTerm; xterm alone clamps to the margins).
- xterm also saves the selective-erase attribute; freminal has no DECSCA.

### Measured: screen switching

`enter_alternate` about 1.0 µs, `leave_alternate` and re-entry about 0.16 µs, an end-to-end
transition 16–18 µs. The earlier alternate-switch benchmark dropped the buffer inside the timed
closure and measured deallocation (about 37 µs), so there is no valid before/after comparison.

---

## Colour Foundation (Task 132)

### Cells store the palette index; the renderer resolves

Before this, SGR baked every 0–255 index to an RGB value, so OSC 4 and theme changes did not
recolour `38;5;1`, unicode-placeholder ids decoded wrong, and DECRQSS could not report
`38;5;n`. Now `38;5;n`, `48;5;n` and `58;5;n` store the index (the compact and LZ4 row formats
already round-tripped it), and named colours 30–37 and 90–97 resolve through the same first 16
palette slots, so OSC 4 affects them too.

- The snapshot carries `Arc<ResolvedColors>` (256-entry palette plus foreground, background and
  selection colours). The handler caches it and invalidates only on an effective change: palette
  sets compare effective RGB, and equal themes count as unchanged.
- **The cursor colour is deliberately not in `ResolvedColors`.** OSC 12 stays on the
  cursor-only damage path, so a cursor-colour change does not force a pane rebuild. A new
  cursor-adjacent colour (OSC 21 `cursor_text`, Task 144) should do the same unless it must
  recolour cells.
- A resolved-colours change is pane-bounded damage, the same shape as a theme change: every
  vertex of the pane is stale. Row epochs do not move, so the bounded path would reuse stale
  vertices; the `Arc` identity check vetoes it (`freminal-damage-model`).
- Index 16 is `(0,0,0)`, as in xterm and kitty; there is one default-table function.
- SGR 7 on default colours swaps the stored colours verbatim, so OSC 10/11 apply to the
  inverted cell. The renderer handles all four SGR 7 × DECSCNM combinations.
- DECSCNM is transported as the enum `ScreenInversion`, and a toggle is content damage. Before,
  `?5` with no other output did not repaint.

### OSC 11 draws a pane base fill

Default-background cells are skipped by the renderer, so an override had nothing to draw. One
quad covers the whole terminal rectangle, sub-cell remainder included, drawn first and only when
the resolved background differs from the theme's, so with no override no GL call is made. The
fill is drawn with blending off, so below full opacity it replaces the theme panel fill and shows
its colour at exactly its opacity rather than letting a `(1 − opacity)` share of the theme
background through.

### Colour-spec parser

- Accepted forms: `#RGB` through `#RRRRGGGGBBBB`, `rgb:`, `rgbi:`, X11 names (the full `rgb.txt`,
  782 entries, plus `debianred` from the colour-stack specification's name table, 783 in all,
  MIT/X11, listed in `ATTRIBUTIONS.md`; lookup ASCII-lowercase, spaces significant),
  `oklch()` and `lab()`. `@alpha` is not parsed; a spec with `@` is rejected.
- `rgb:` channels of 1, 3 or 4 hex digits are scaled to 8 bits with rounding,
  `round(v * 255 / max)`.
- `rgbi:` accepts only the specification's float grammar: a sign, digits with an optional point,
  and an optional exponent. `inf` and `nan` are rejected.
- `#RGB` keeps its digits as the most significant bits (`#3a7` is `0x30a070`), following
  XParseColor and kitty's spec prose.
- `oklch()` and `lab()` follow CSS Color 4, not kitty, which differs in four ways: its
  achromatic shortcut feeds L straight into the sRGB transfer function; it treats `lab()` as D65
  (CSS: D50 with Bradford adaptation); its gamut mapping clips before testing, so never runs; and
  its percentage scales differ. Clean room: CSS Color 4 and Ottosson's OKLab notes, not kitty's
  code (GPLv3).
- The gamut search runs in OKLCh with a JND of 0.02 and is capped, so one OSC 4 body with
  thousands of entries cannot stall the PTY thread; huge finite chroma is handled by halvings
  bit-exact with the uncapped search.

### SGR and OSC colour edge cases

- SGR follows kitty: indices and components are masked with `& 0xFF`; an incomplete colour
  changes nothing; an unknown colour type drops the rest of that SGR; in the colon form four or
  more values after `2` mean the first is a colourspace id; a bare `38`/`48`/`58` no longer
  resets the colour.
- OSC 4: an odd field count drops the sequence; a bad pair is skipped and the rest apply. OSC 104
  with no parameters resets the whole table.
- OSC 10–19 chain as xterm and kitty do (`OSC 10;a;b` sets 10 then 11; slots 13–16 and 18
  consume a value and are ignored); 110–119 reset one slot each. OSC 17/19 set the selection
  colours.
- Colour replies are 16-bit (`rgb:rrrr/gggg/bbbb`) with the handler's framing, as kitty and xterm
  do. There is no per-sequence query cap: the body is already bounded by the OSC cap, and DA/DSR
  have the same amplification shape.

### Measured: colour resolution

Against the pre-change commit in isolated runs: SGR parse −11% to −13%, indexed SGR handling −18%,
dirty `build_snapshot` −11%, clean +1%, instanced draws 0 to +4%. A first pass showing
`build_snapshot` +28% did not reproduce in isolation; it was machine contention.

---

## OSC 99 Notification Lifecycle (Task 138)

Wire detail and every deliberate difference from kitty are in `KITTY_PROTOCOL_REFERENCE.md`;
delivery is in "Desktop Notification Backends (Tasks 149, 150)". kitty was read for observable
behaviour only (clean room), and is the tie-breaker where the spec is silent.

### Parsing: ignore the key, not the sequence

An invalid value for a known key ignores that key; the rest of the sequence applies. Dropping
the whole sequence silently truncated a chunked transfer whenever a middle chunk had one bad key.
For the same reason a chunk the parser rejects tombstones its id. `i=` and `g=` are sanitised
(characters outside `[A-Za-z0-9_+.-]` removed, 512 bytes), not rejected.

`a=` tokens are edits applied in arrival order from the default `{focus}`. kitty merges chunks by
union, which lets a later chunk without `a=` bring back a removed `focus`. Across chunks, scalars
take the latest value, lists concatenate, and defaults are applied once at finalisation, which is
why the parser fills an unset-aware command (options, not defaults).

### Reassembly is bounded, linear and never refuses

- Control payloads (`p=?`, `p=close`, `p=alive`) act at once and never enter the pending map.
- The pending map evicts its least-recently-touched entry at 128 entries, tombstones included.
  The first design refused new notifications when full, so a hostile sender could silence OSC 99
  by filling it.
- One handler-wide budget of 8 MiB covers every entry; text accumulators are capped at 64 KiB
  (finalisation cuts them to 1024 characters, buttons to 8 × 256 anyway); `n=`, `t=` and `a=`
  hold at most 64 entries with a running count, because summing per chunk was quadratic.
- Control characters are stripped before the length limit (kitty limits first), so a title that
  strips to nothing falls back to the body. The cut is hard, as kitty's. A button that strips to
  nothing becomes U+FFFD so later button numbers do not shift.

### One registry, per-pane scope

The GUI owns a pure state machine (`gui/osc99/registry.rs`) that returns effects for a thin
executor to apply; keeping decisions out of `app_impl.rs` made the glue unit-testable.

- Instances are keyed by pane and id. Update, close and `p=alive` see only the requesting pane's
  instances (kitty's map is global), so one pane cannot close or enumerate another's. A pane
  holds at most 32 and evicts its own oldest first; 128 is a global backstop. Without the quota
  one pane's flood evicted other panes' notifications.
- A closed pane's instances are pruned every frame and their open legs closed, so a `w=` toast
  does not outlive its pane.
- A frame's requests are one ordered list, so a close cannot overtake the display it followed.
- An activation closes the other legs. With `c=1` the instance stays until its last tracked leg
  closes and exactly one close report is sent.
- A display on an untracked leg alone is not kept; with `c=1` it answers `p=close;untracked`.
  Windows and macOS cannot observe a notification, and freminal advertises only what the route
  can honour rather than add a best-effort lifecycle there.
- A positive `w=` is enforced by the registry on every leg. Toasts for `w=` never time
  themselves out, because hover-pause would otherwise defeat `w=`.
- `o=` is pane-aware (focused: window focused, tab active, pane active). The routing choice
  between toast and system leg deliberately stays on OS-window focus: that is freminal routing,
  not protocol.
- Activation focus switches tab, unzooms, activates the pane and raises the window; a
  compositor may refuse the raise, which is platform policy, so the D-Bus activation token is not
  consumed.

### `p=?` tells the truth, per leg and per routing

Each leg has a capability set. `Both` advertises a feature either leg has, but a
per-notification guarantee (close events, expiry) only if both do; `SystemWhenUnfocused` needs
both for everything; with the bus down the system leg is unsupported and the mixed routings fall
back to the toast leg. The tables are pure functions with no wildcard arms, so a new capability
does not compile until every leg answers it.

### Linux/BSD service

`notify-rust` was replaced on this leg because its action wait is one-shot and consuming and it
opens a connection per notification, so update in place, programmatic close and
close-after-activation were impossible. One dispatcher thread owns the connection and the id
map; the signal pump forwards into the dispatcher's own input, not the GUI, so a signal that
arrives during `Notify` is processed after the call recorded its id.

- **Signals are believed only from the current owner of `org.freedesktop.Notifications`**,
  followed through `NameOwnerChanged` (itself accepted only from the bus). Without this a
  session-bus peer that guesses a live id can forge an activation, and freminal sends the report
  and may raise the window. zbus's client-side match does not resolve well-known names, so the
  filter is in the dispatcher.
- Probes carry `NO_AUTO_START`, so starting freminal never D-Bus-activates a daemon.
- A hung daemon is a resource problem: calls time out at 25 s, then a 30 s breaker fails queued
  shows at once; the command queue is bounded (256, `try_send`, the GUI never blocks); an
  unavailable service reconnects every 30 s.
- A successful `CloseNotification` is the close (kitty waits for the daemon's signal). Waiting
  hung forever on a daemon that treats an expiry of 0 as already expired and drops the
  notification silently.
- A named icon also travels as `image-path` (some daemons ignore `app_icon`). `image-data` is
  downscaled past 256 px, because the D-Bus byte array is one value per byte (a 1024 px icon
  cost about 100 MB in transit). Decoding is bounded (4096 × 4096, 64 MiB) because the bytes are
  untrusted. The XDG icon scan is lazy and bounded (depth, entries, names, `.desktop` files).
- Named sounds use the freedesktop `sound-name` hint; freminal has no sound library.
- Tests use a hand-written fake daemon on a socket pair, which must subscribe before the service
  starts (a rig that did not lost a call 1 run in 6).

### macOS and Windows delivery

One long-lived worker with a bounded queue does image preparation and `show()`; the GUI thread
only builds a request (the macOS call blocks up to 2 s on delivery). Transmitted icons are
decoded by the bounded decoder and re-encoded as PNG before the OS sees them, in a per-process
`0700` directory pruned by age and count. Standard icon names are rasterised from the bundled
Nerd Font onto a mid-grey tile, because a dark glyph was invisible on dark notification
backgrounds.

### Toast leg and filters

- The toast stack has a keyed lifecycle and emits events only for keyed toasts, so freminal's
  own toasts are unchanged. Eviction prefers the oldest toast that does not wait for dismissal,
  and never the one just pushed.
- `[notifications] osc99_filters` is a `location:regex` list with kitty's semantics: any match
  drops the notification silently, after the `o=` check. There is no boolean expression
  language; kitty's list semantics were enough. Regexes compile with a 1 MiB size limit.
- Every transported OSC 99 flag is a named enum, and the title is guaranteed non-empty.

---

## Pointer Shapes (OSC 22) (Task 139)

Wire format, name table and the differences from kitty are in `KITTY_PROTOCOL_REFERENCE.md`.

- **Parsing is kitty's exactly:** the first byte selects the operation only if it is `=`, `>`,
  `<` or `?`; names split on `,` with no trimming, match case-sensitively, and unknown names are
  ignored one at a time. The body is the raw OSC body, not `;`-tokenised, because an empty name
  is meaningful: a set with an empty name stores an "unset" entry that shows the default.
- **Per-screen stacks of 16** (the same template as the kitty keyboard stack); a push onto a full
  stack evicts the bottom. A switch touches neither stack; RIS and DECSTR clear both. The
  snapshot carries one resolved shape, so the GUI needed no change.
- **64 names per request** (kitty has no limit) bounds a query's reply, which is one item per
  name. Answering `0` past the cap would make the reply unbounded again, so names past 64 are
  dropped by design.
- **The support query answers `1` for every accepted name, aliases included** (kitty answers `0`
  for most aliases): a name that can be set is supported.
- **Only spec names are accepted.** freminal's extras (`none`, `context-menu`, `all-scroll`)
  were removed: `__current__` must answer a spec name, and `none` let a program hide the pointer
  until the next reset.

---

## Underline and SGR Parity (Task 140)

The erase half is in "Background Color Erase (BCE) (Task 48, refined by Task 140)"; wire
behaviour and the differences from kitty are in `KITTY_PROTOCOL_REFERENCE.md`.

- **SGR 21 is double underline**, as in all four reference terminals (it was bold-off). `221`
  is bold off only and `222` faint off only; `22` still clears both.
- **`4:N` follows kitty:** N above 5 clamps to dashed, an empty `4:` is single, `4:0` is none.
  The clamp lives in the SGR handler; the style type's own conversion stays strict.
- **Decorations are laid out per cell, anchored to the grid and clamped to the cell box.** The
  rejected design drew one pattern per text run: dotted and dashed restarted their phase at
  every run boundary and double and curly could leave the cell. Per-cell layout makes the result
  independent of how a row was split into runs. Curly is one period per cell so neighbours join;
  dashed is two dashes per cell, and a cell too narrow for two is one solid dash (as kitty).
  Thickness and position come from the font. The geometry is a pure function in
  `renderer/decorations.rs`, out of line so the undecorated path stays tight.
- **DECDHL rows lay the decoration out in the doubled box** and clip each quad to the row's own
  half, so the underline appears once.
- **DCH, ICH and ECH on DECDWL/DECDHL rows act across the full stored row.** A review asked for
  the halved width; declined because xterm does the same (only text writes use the halved
  limit), and kitty and Ghostty do not implement DECDWL.
- **Terminfo:** `Su`, `Smulx` and `Setulc` use exactly the strings XTGETTCAP returns, tied by a
  test (`freminal-terminfo`). `tic` must run with `-x`, or user-defined capabilities are dropped
  with only a warning.
- Count-driven DCH/ICH/ECH arithmetic saturates (`CSI <huge> P` overflowed in debug builds).
- No benchmark corpus contained decorations, so decorated instanced-draw benches were added.
  An earlier "−20%" was a load artefact: a baseline taken under load makes an improvement look
  real.

---

## Escape-Sequence Tie-Breaks (Task 147)

When the reference terminals disagree, freminal follows xterm and Ghostty and records the choice
in the sequence's entry under `docs/vt/`. Decisions made in the v0.13.0 cleanup:

- **A bare ESC inside an OSC, DCS or APC ends the string** (Ghostty, WezTerm, the VT500 state
  machine): the body so far is dispatched and the ESC starts a new escape. xterm drops the
  string; kitty keeps the ESC in the body. Inside `DCS tmux;` a doubled `ESC ESC` is data. Under
  S8C1T, C1 ST ends a string only at a UTF-8 character boundary, or a UTF-8 continuation byte
  would end an OSC.
- **Mode changes (S8C1T/S7C1T, DECANM, RIS) govern the next byte of the same read**, and a
  `DCS tmux;` wrapper stops the outer parse so its payload's mode changes apply to the rest of
  the read.
- **`CSI Ps u` with any parameter is ignored** (xterm, kitty, WezTerm; Ghostty restores).
- **Application keypad (DECKPAM) sends SS3** (xterm, Ghostty).
- **Every generated CSI or SS3 introducer honours S8C1T**, including kitty-keyboard and
  `modifyOtherKeys` forms and bracketed-paste markers (`Introducer`, `freminal-reply-path`).
  UTF-8 title and icon replies under S8C1T stay raw UTF-8 (xterm).
- **Mouse reports are raw bytes, not key events.** Routing them through the key encoder made
  kitty flag 8 turn every byte into its own `CSI u`.
- **XTSMTITLE / XTRMTITLE are recognised and ignored** (kitty, Ghostty, WezTerm).
- **Sixel under DECSDM draws at the screen origin and never scrolls** (xterm).
- **VT52 mode follows xterm's VT52 escape table** byte for byte.
- **Layout startup commands go through the pane's input channel**, so a recording captures them
  in order with all other input.
- **Test-only helpers shared between crates sit behind the `test-utils` feature**, because
  `cfg(test)` cannot span crates (the `freminal-notify` and `freminal-windowing` pattern).

### Reviewed and decided: not defects

Raised in v0.13.0 reviews and deliberately left as they are; do not re-raise without new
evidence:

- A parked alternate screen keeps its images and placements (kitty does too).
- The selection is cleared on a screen switch (the alternate is another row namespace).
- `ResetKind` and the kitty keyboard stack type are `pub` inside private modules, because the
  denied `clippy::redundant_pub_crate` rejects `pub(crate)` there.
- `?1049l` on the primary screen restores the cursor (xterm).
- XTGETTCAP answers per name, as kitty does.
- A kitty graphics continuation chunk that repeats `i=`/`f=` is accepted, as in kitty.

---

## Security Defaults and Disclosure (Task 148)

Terminal output is untrusted input: `cat` of a file or `ssh` output is enough to feed freminal
arbitrary bytes. The rules this produced (caps, policies, uniform replies, path and URL rules,
payload-free logs, reproducer-with-the-fix) are the `freminal-trust-boundary` skill; tooling is
in "Security Tooling: Dependency Advisories and Fuzzing (issue 553)". This section records the
decisions behind them.

### Disclosure: advisories published before their fixes ship

All thirteen advisories from the fuzzing and trust-boundary audit (issue 553) were published
before the fixes shipped (maintainer, 2026-10-18). Waiting kept nothing confidential: the public
`sixel_parse` and `terminal_state` fuzz targets rediscover several findings within seconds, and
public CI uploads fuzz artifacts. Three were high severity and triggered by benign command
output, so the fixes shipped in v0.13.0, ahead of the protocol work that adds parser surface.
`.github/SECURITY.md` states the general policy. Editing a published advisory and requesting a
CVE are the maintainer's actions, never an agent's.

A fuzz reproducer is committed only together with its fix: `fuzz-replay` is a required gate, so
a reproducer without its fix turns `main` red.

### Defaults for what terminal output can drive

Each is a `[security]` policy checked before any side effect, off or narrowest by default.

- **Kitty graphics file and shared-memory transmission** (`t=f`, `t=t`, `t=s`;
  `allow_kitty_file_transfer`, `ask` by default; it was off before Task 202). It reads, and
  for `t=t`/`t=s` deletes, a path the sender chooses, and replies would let a remote party probe
  the disk. Refused means nothing is opened, read or deleted and the reply is the same
  failed-open `EBADF` as an unreadable file; when allowed, every failure on a file-backed
  medium collapses to that one reply. A Windows UNC or device path is refused before any
  filesystem call, because resolving it contacts the host and leaks an NTLMv2
  challenge-response.
- **OSC 52 write** (`allow_clipboard_write`, `active_pane`). Only the active pane of the focused
  window may write; a write from a background tab, an unfocused split or an unfocused window is
  dropped with no toast, because a background program could otherwise replace what the user
  pastes next. The decoded payload is capped at 1 MiB whatever the policy, and the parser's
  accumulation limit follows it, so an oversize sequence no longer buffers 64 MiB. OSC 5522
  writes follow the same policy. Reads are separate policies (see "OSC 52 Clipboard Security"
  and "Kitty Clipboard (OSC 5522) (Task 146)").
- **XTWINOPS move, resize, minimise and raise** (`allow_window_ops`, off), as xterm's
  `allowWindowOps`. Reports, title set and the title stack stay on. The classifier is an
  exhaustive `const fn`, so a new window operation does not compile until it is classified.
  When allowed, targets are clamped to the monitor (or 16384 px when it is unknown).
- **Recordings** are created mode 0600, and an existing file is tightened before it is
  truncated. While the pane's echo is off, input events keep their timing, pane and modifiers
  but lose their content (the FREC format is unchanged). Output is still recorded in full, so a
  program that echoes a secret is captured; `FREC_FORMAT.md` lists the limits.
- **Layouts are trusted input.** `command`, `shell` and `env` run without confirmation, because
  terminal output cannot write the layout library, `--layout` or `[startup] layout`. A
  confirm-before-run prompt was rejected: layouts are the user's own files, so it would only
  train dismissal. Restore still validates what output can influence: the saved working
  directory (no control characters, a deadline-bounded `is_dir`, a fallback). See
  `LAYOUT_FORMAT.md`.

### Caps follow xterm or kitty where one exists

- REP is clamped to 65535 (xterm's maximum parameter), not to the visible cell count, which would
  change the cursor column and scrollback for counts past one screen.
  The repeats are written in one call, so one sequence can allocate up to about 1.3 MB (65,535 cells of
  20 bytes), freed when it ends. Pieces would be smaller but far slower: in insert mode with autowrap
  off, on a 500-column double-width row, `CSI 65535 b` costs 697 million instructions in pieces of 256,
  175 million in pieces of 1,024 and 3.7 million in one (Task 264).
- The title stack holds 10 entries and drops the oldest (xterm and kitty). Titles are cut to
  4096 bytes at parse time, a freminal cap, because neither reference bounds them below the OSC
  buffer.
- Sixel is capped at 10000 px per axis (kitty) and 4096 × 4096 pixels in total; an oversize
  raster declaration is ignored and over-cap data clipped, as xterm does.
- XTGETTCAP answers at most 64 names a request (freminal policy; xterm answers every name).

### Replies never delay keystrokes

The PTY writer reads two channels, user input first: unbounded user input, and a reply channel
bounded at 1024 messages and a 4 MiB byte budget (an atomic counter shared by handler and
writer; one oversize legitimate reply is admitted into an empty queue). A reply that does not
fit is dropped and counted. Report-class window commands are capped at 256 outstanding per pane.
A DECCOLM resize is not a reply and travels the user channel, coalesced.

### Paths and URLs

- **OSC 7 is checked, not trusted:** the host must be empty, `localhost` or the local host name;
  the path absolute, valid UTF-8, free of control characters and at most 4096 bytes. The spawn
  directory is used only if it is a directory, checked on a helper thread under a 250 ms deadline
  so a hung network mount cannot stall the GUI. A rejected URI clears the stored directory.
- **OSC 8 links and detected URLs share one rule:** `http`, `https`, `ftp`, `mailto` and local
  `file` (no remote authority, no UNC, no backslash); everything else is refused with a warn
  naming only the reason. There is no confirm dialog, because refusing is a strict subset of
  what a prompt would allow. Known residual: a local `file:` link to a launcher (`.desktop`,
  `.command`) still reaches the OS opener.
- **`HISTFILE` (OSC 1338)** is opened without following symlinks, must be a regular file, is read
  through a cap and must pass the basename allow-list.
- **Bracketed paste strips both markers**, 7-bit and 8-bit, including markers reassembled around
  a removed one, in one linear pass. kitty strips the end marker; stripping the start marker too
  is freminal's extension. Other C0 controls are not stripped, because terminals disagree and the
  paste guard already flags them.
- **Kitty `t=s` is read with `pread`, not `mmap`, on Linux and the BSDs:** another process can
  truncate the object, and touching the removed pages raises SIGBUS. macOS must use `mmap`
  (its shared-memory objects reject `read`, and an object's size is fixed at its first
  `ftruncate`); Windows keeps `MapViewOfFile`, since a section cannot shrink while mapped. The
  non-blocking open is under "Graphics `t=s` opens" (Tasks 185–188).

Windows-only behaviour (the UNC refusal; the `t=s` read through `MapViewOfFile`, which requires
`S=` and is capped at 400 MiB) compiles and passes
`check-windows` but has never been run on Windows; it is on the manual list of
Task 88c.

---

## Desktop Notification Backends (Tasks 149, 150)

### What `freminal-notify` owns, and what stays a caller

"Show this notification on the operating system" has one owner: the
`freminal-notify` crate (`freminal-notify/src/`). It contains the OS backends
(the Linux/BSD D-Bus service in `linux/`, the macOS/Windows plain worker and the
macOS/Windows OSC 99 untracked worker), the icon pipeline (`icons/`: decode,
raster, temp files, lookup), `presentation.rs`, body-markup escaping
(`markup.rs`), the daemon capability types and the backend interface types.

These stay outside it, as callers:

- `gui/osc99/`: the OSC 99 registry, filter, pane state, effects, glue, toast
  spec and the `g=` icon cache. They are protocol state, not delivery.
- `gui/notifications.rs`: routing, and the mapping from a `NotificationRequest`
  to a `PlainNotification`.
- `gui/host_capabilities.rs`: capability policy, including the decision whether
  the service is wanted (`plain_notification_demand`).
- `gui/notify_wake.rs`: the repaint wake. It uses `freminal_windowing`, so it is
  the GUI's adapter. The service only takes a `Box<dyn Fn() + Send>` waker.

### One native backend per platform (Task 149)

Every notification source (OSC 9, OSC 777, OSC 133 `D`, the Settings "Test Notification"
button, OSC 99) ends in one backend per platform: freminal's own D-Bus service on Linux and the
BSDs (zbus 6), `tauri-winrt-notification` on Windows, and `notify-rust` on macOS only.

The driver was a set of RustSec advisories against crates zbus 6 folded into `zbus::wire`. Two
crates pulled zbus 5: freminal's own OSC 99 service and `notify-rust`. Dropping `notify-rust`
alone would not have cleared them, so the port did not wait for its upstream bump: `notify-rust`
is a macOS-only dependency with default features off, its zbus never enters the graph, and
`deny.toml` has no `ignore` entries.

- **Legacy notifications ride the OSC 99 dispatcher** as a fire-and-forget command, reusing its
  connection, breaker, reconnect loop and daemon capabilities. A separate one-shot path was
  rejected: it would duplicate the breaker and open a connection per notification, as
  `notify-rust` did. They are untracked, and a legacy notification sent while the service is
  reconnecting is dropped with a debug log.
- **Plain notifications have their own in-flight budget (16)** inside the shared queue, so a loop
  on OSC 9 cannot starve OSC 99 shows and closes.
- **The Linux wire content matches OSC 99's:** the `desktop-entry` hint, the icon through
  `image-data`, and summary and body escaped only when the daemon advertises `body-markup`.
- **The Windows toast matches OSC 99's** (title, body, silent, short, no reminder scenario),
  so it has no urgency levels: a reminder needs buttons freminal cannot report.
- **zbus 6 has no blocking API.** The dispatcher and pump threads stay, and each call is
  `zbus::block_on`. That is safe because each thread gets its own runtime, and the pumps only
  send on unbounded channels, so no thread blocks inside a `block_on`. Collapsing everything
  into one async loop would have been a redesign and was not taken. zbus's `tracing` feature is
  on, because zbus 6 logs only through `tracing`.

### Two request kinds

- **Plain**: fire and forget. OSC 9, OSC 777, OSC 133 `D` command-finished and the
  Settings "Test Notification" button carry a summary, a body and an urgency
  (read on Linux/BSD only). A caller holds a `PlainSink`, a cloneable value with
  one `show(PlainNotification)` method on every platform. A notification that
  cannot be shown is dropped.
- **Tracked**: OSC 99, where freminal observes the notification afterwards. The
  registry hands a `NotificationInstanceId` and a `&Notification99Data` to a
  `TrackedBackend` (the Linux/BSD service), which queues the request and reports
  `Shown` / `ShowFailed` / `Closed` / `Activated` / capability events back as
  `SystemNotifyEvent`s. macOS and Windows cannot observe a notification, so their
  system leg is an `UntrackedBackend`: shown and forgotten, with the same
  `Notification99Data` payload and no events.

`SYSTEM_LEG` (`Tracked` on Linux/BSD, `Untracked` elsewhere) is a `const` of a
two-variant enum defined with `cfg!`, so every platform compiles both arms and
the OSC 99 router picks the registry's leg from it without a `#[cfg]`.

### The one-surface rule

Outside code names only what `freminal-notify/src/lib.rs` re-exports, plus
`freminal_notify::test_support` (behind the `test-utils` feature: the
recording backends, the fake-daemon rig and the test assets). No path such as
`freminal_notify::linux::state::...` appears outside the crate, and nothing
inside it imports the GUI, egui, `freminal_windowing` or
`freminal_terminal_emulator`. The crate depends only on `freminal_common` and
external crates.

### `DesktopNotifier` and `ServiceDemand`

`DesktopNotifier` is the single `FreminalGui` field that owns the backends: the
service (started on first demand, kept for the process) and the untracked
backend. `plain_sink` and `with_backends` exist on every platform.
`ensure_started`, `is_started` and `drain_events` exist on Linux/BSD only: only
there is a service to start or events to drain. The GUI's two `ensure_started`
call sites (one per frame, one after a settings apply) and its per-frame
event-delivery call are each gated with one `#[cfg]` that says why; nothing else
in the GUI names a platform.

Whether the service is wanted is policy, and the policy stays with the caller:
it passes a `ServiceDemand { Wanted, NotWanted }` and the notifier only obeys.
A cell that is borrowed elsewhere never panics. The notifier falls back to a
sink that drops, or to the failing `NoTrackedBackend`, because showing a
notification calls nothing back into the GUI, so a busy cell is transient.
Dropping the notifier drops the service first and the untracked backend second.

### Injected assets

`NotifyAssets { app_icon_png, icon_font }` is built once by the GUI
(`app_icon::notify_assets()`) and passed to every backend constructor. The
`include_bytes!` calls stay in the GUI, so the backend never reaches for the
application icon or the font manager. The eight standard icon names are one
table, `StandardIcon`, which carries the kitty name, the freedesktop name and the
glyph codepoint; the GUI's `ChromeIcon` converts from it.

### Two macOS/Windows worker lifecycles, deliberately not merged

| Worker                    | Thread                    | Lifecycle                                                                                                                                                                                                                                  |
| ------------------------- | ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Plain (`plain_worker.rs`) | `freminal-notify`         | Process-wide static. Started on first use, restarted at most every 5 s if it exits, never shut down. Queue of 16.                                                                                                                          |
| OSC 99 (`untracked.rs`)   | `freminal-notify-deliver` | Owned by the untracked backend, spawned on the first notification. If it has exited, the notification that finds it gone is dropped and the next one spawns a new worker (no rate limit). Joined (bounded at 500 ms) on drop. Queue of 16. |

Both are bounded queues that drop on full, so neither can stall the frame
thread. They were kept apart because each lifecycle is load-bearing: the OSC 99
worker owns the icon temp-file store and must remove it on exit, and a slow
macOS delivery for one kind must not stall the other. Only the non-blocking
offer to a bounded queue is shared (`queue.rs`). The two outcome types differ
(the plain one reports a suppressed respawn and hands a disconnected item back
for retry; the untracked one logs inline), so merging them would have changed
behaviour. On Linux/BSD both kinds go through the one D-Bus service, where plain
notifications have their own budget of 16 inside the service's shared command
queue, so a flood of one kind cannot starve the other.

Threads are named `freminal-notify-dbus`, `-owner` and `-signals` (the D-Bus
service), `freminal-notify-icons` (the icon-theme scan) and the two workers
above.

### The icon directory keeps its old name

Icon files live in `<temp dir>/freminal-osc99-icons-<pid>`. The constant was
renamed (`ICON_DIR_PREFIX`) but its value was not: a process that is killed
leaves its directory behind, and the startup sweep removes siblings by that
prefix. Renaming the value would orphan every directory left by an earlier build
for good. The probe file prefix (`freminal-osc99-probe-`) is unchanged for the
same reason.

### Tests never reach the OS

Only GUI production code constructs a sink that reaches the OS:
`PlainSink::platform_worker` is called only from `DesktopNotifier::plain_sink`,
and `PlainSink::through_service` needs a running service's sender. A test uses
`PlainSink::nowhere` or the `PlainSink::recording` recorder, or runs a service
against the fake-daemon rig on a private peer-to-peer bus. This is a correctness
requirement, not tidiness: on macOS `notify-rust`'s `show()` throws an uncatchable
Objective-C exception from a binary that is not an `.app` bundle, as a
`cargo test` binary is, and the process aborts during teardown.

### The crate

`freminal-notify` is its own crate (Task 150.10) and depends only on
`freminal-common`. That is why zbus, `tauri-winrt-notification` and `notify-rust`
and their platform `cfg`s live in it rather than in `freminal`. Its submodules
are private; the crate's public API is what `lib.rs` re-exports.

`test_support` is compiled for the crate's own tests and for any build that
enables the `test-utils` feature. `freminal` enables it in its
`[dev-dependencies]` only, so a production build never contains the recording
backends, `PlainSink::recording` or the fake daemon. The feature also turns on
`zbus`'s `p2p` feature, which the fake daemon's socket-pair connection needs.

An exported item of a library is never dead code, so the crate carries no
dead-code exceptions: the `NotifyAssets` fields and the `StandardIcon` methods
are plain `pub` items with no `cfg` gate or `expect`.

---

## TERM Strategy (Task 151)

### The reversed decision

Task 12 decided that freminal would keep `TERM=xterm-256color` (as WezTerm and Alacritty do)
and advertise anything extra through XTGETTCAP. Task 92 (a terminfo self-install subcommand)
was dropped on the strength of that decision. Task 151 reverses it: children get
`TERM=xterm-freminal` by default. The reasons:

- **The entry was never read.** `res/terminfo.tar` was embedded and extracted for every PTY,
  but the child's `TERM` named an entry that tar did not contain, so nothing used it.
- **XTGETTCAP is a poor substitute.** Only programs that send the query see its answers, and
  it is a runtime round trip per program. Terminfo is what ncurses, `tput`, tmux, vim and
  readline already read.
- **Programs should know which terminal they are in.** Capabilities such as `Smulx`,
  `Setulc`, `Sync` and `Tc` are declared once, accurately, instead of being inherited from
  an xterm that does not behave like freminal.
- **The `xterm-` prefix keeps compatibility.** Programs that match `xterm*` keep working, as
  they do for `xterm-kitty` and `xterm-ghostty`.

The price is the ssh case: a host that does not have the entry reports `unknown terminal type`.
The README's "Terminfo" section gives the fixes (below).

### The entry is checked, not trusted

A wrong capability is worse than a missing one once programs trust it, so the entry
(`res/freminal.ti`) is held to what freminal does:

- It was audited capability by capability against the parser, handler and input encoder
  (Task 151.1). Capabilities freminal does not implement are not declared: `km` (Alt sends no
  8th bit). `invis` and the SGR 8 part of `sgr` were held back while conceal was parsed and
  ignored, and are declared now that SGR 8 is implemented.
  `acsc` is `xterm-256color`'s value.
- A test parses `res/freminal.ti` and compares it with `lookup_termcap`, the XTGETTCAP
  table. Every name XTGETTCAP answers must match the entry, except a short list of
  XTGETTCAP-only names, and every entry capability is either answered identically or sits in
  an explicit terminfo-only list with a reason. A new arm on either side fails the test. Every
  `k*` value is also compared with the bytes the encoder sends, except `kent`, `kcbt` and
  `kmous`, which are declared but not sent and sit in an explicit `DECLARED_NOT_SENT` list
  with the reason for each.
- XTGETTCAP `TN` reports the pane's actual `TERM`, so the two cannot disagree. `Se` is
  `CSI 0 SP q` (DECSCUSR 0 restores the configured cursor style).
- An integration test spawns a real child through the production spawn path and checks that
  `infocmp -x xterm-freminal` and `tput` resolve the entry from the directory freminal put on
  `TERMINFO`, with a stale `~/.terminfo` copy present in the child's `HOME`, and that
  `TERM=xterm-256color` still resolves from the system database.
- The committed tree under `res/terminfo/` holds the bytes the build host's `tic` produced,
  and they can differ between ncurses versions. The tests therefore check that the tree and
  `res/terminfo.tar` agree with each other and that `res/freminal.ti` compiles, on the same
  host, to the committed entry; they do not pin one byte image across hosts.

### Which value the child gets

The effective `TERM` is resolved once per pane at spawn (`TermName::resolve`), in this order:

1. A `TERM` in the pane's `env` table, or the layout's (taken as given, not validated). An
   empty value is ignored. On Windows the key is matched case-insensitively (`term` names
   `TERM`, as the environment does there); elsewhere only `TERM` itself matches.
2. `[shell] term` in `config.toml`.
3. The platform default: `xterm-freminal`, and `xterm-256color` on Windows.

That single value is used for the child's environment, for XTGETTCAP `TN`, and for the FREC
recording header, with one limitation: the header is per recording, not per pane, so it
records the `[shell] term` resolution (steps 2 and 3) and a `TERM` set in one pane's `env` is
not reflected there. `FREC_FORMAT.md` says the same.

A `[shell] term` value is passed through unchecked apart from a syntax check (non-empty, at
most 128 bytes, no whitespace, control characters or `/`). An invalid value is dropped with a
config warning and the platform default is used. freminal does not check that the named entry
exists: it cannot see the remote end of an ssh session. Changes apply to new panes only.

**Windows keeps `xterm-256color`.** There is no terminfo distribution path on Windows, and
MSYS2 and Cygwin programs running under ConPTY read their own terminfo databases, which do not
have `xterm-freminal`. `TERM` is still set, and `[shell] term` is honoured on every platform.

### How terminfo reaches programs

The entry is shipped in two directory layouts: the letter layout (`x/xterm-freminal`,
`f/freminal`) that most ncurses uses, and the hex layout (`78/…`, `66/…`) that Apple's ncurses
uses. The compiled tree is committed under `res/terminfo/`, together with the embedded
`res/terminfo.tar`, and `cargo xtask terminfo` regenerates both from `res/freminal.ti`.
`build.rs` does not write them: a build script may write only to `OUT_DIR`, and a build that
rewrote the tree could embed a tar that lags the tree. The stdin-compile test in
`terminfo_tree.rs` fails when `res/freminal.ti` changes without a regeneration. Packaging
copies the committed files, so no package build needs `tic`.

The child's `TERMINFO` is `<dir>`, where `<dir>` is, in order of preference:

1. **macOS, inside a `.app` bundle:** `Contents/Resources/terminfo`, when that directory exists.
   The release workflows and the Nix Darwin package copy the tree into the bundle (before
   `codesign --deep` in the workflows). Nothing is extracted. A `.app` built locally with
   `cargo bundle` has no such directory.
2. **Otherwise (Linux, a raw macOS binary):** a per-pane temporary directory that the embedded
   tar is extracted into, deleted when the pane closes.

`TERMINFO` is not an exclusive directory, and it outranks the user's home. ncurses searches
`$TERMINFO`, then `$HOME/.terminfo`, then `$TERMINFO_DIRS` (an empty element means the system
database), then the compiled-in default (`db_iterator.c`; the same order is in Apple's
ncurses and in ncurses 5.7). The first directory that holds the requested entry wins and a
miss falls through to the next, so the tree here, which holds only `xterm-freminal` and
`freminal`, does not hide the system entries and every other `TERM` still resolves. kitty and
Ghostty set `TERMINFO` to their bundled directory the same way. The inherited `TERMINFO_DIRS`
is left as it is.

On Windows nothing is extracted and `TERMINFO` is not touched. On the other platforms
`TERMINFO` is set to the directory above. An inherited non-empty `TERMINFO` (a private database
the user exported for a custom `TERM`) is not discarded: it is moved to the front of the child's
`TERMINFO_DIRS`, followed by the inherited `TERMINFO_DIRS`, or by an empty element (which
ncurses reads as the system database) when that is unset. Without an inherited `TERMINFO` the
inherited `TERMINFO_DIRS` is left alone. Because the user's directory moves into
`TERMINFO_DIRS`, it is searched after `~/.terminfo`, so a same-named entry in `~/.terminfo`
shadows it (it ranked first while it was `TERMINFO`).

`FREMINAL_TERMINFO` is set to the same directory as `TERMINFO`. It is internal, not a setting,
and exists for one reason: a freminal started inside a pane inherits the parent pane's
`TERMINFO`, which is not the user's. An inherited `TERMINFO` that equals the pane's own
directory, or equals the inherited `FREMINAL_TERMINFO` (set by a parent freminal pane), is
therefore not moved into `TERMINFO_DIRS`; otherwise each nesting level would add another
ancestor's temporary directory to the list. A `TERMINFO` the user exports inside a pane
differs from `FREMINAL_TERMINFO` and is kept. Both variables are set even when
`set_term_program` is off.

Installed copies:

- The `.deb` and `.rpm` install `/usr/share/terminfo/{x,f}/…` (the `.deb` is repacked by
  `assets/ci/fix-linux-icon-metadata.sh`).
- The flake's `packages.<system>.terminfo` contains only `share/terminfo` (all four layouts),
  with no GUI dependencies, for servers that do not install freminal. The main package
  installs the same tree.
- The NixOS module option `programs.freminal.terminfo.enable` adds that package to
  `environment.systemPackages`. The home-manager module stays for desktops.
- The AppImage ships nothing extra and relies on per-pane extraction. Users who need the
  entry system-wide install one of the packages above or use the fallback commands.

### Known limits

- **`sudo` drops `TERMINFO`** (its `env_reset`), as it does for kitty and Ghostty, so `sudo`
  programs only find a system-installed copy. Separately, ncurses ignores `TERMINFO` and
  `TERMINFO_DIRS` in setuid and setgid programs; programs run as root read them unless ncurses
  was configured with `--disable-root-environ`. The `[shell_integration] sudo_preserve_terminfo` toggle
  (default on, maintainer decision 2026-11-19; Task 151.12) wraps `sudo` in the bundled bash,
  zsh and fish integrations as `sudo --preserve-env=TERMINFO` (except an edit, `-e` /
  `--edit`, which sudo refuses to combine with `--preserve-env`). The wrappers are freminal's
  own implementation, written clean-room from sudo(8)'s option syntax (Task 151.C5; the first
  version copied third-party GPL code and was replaced). An argument scan decides whether the
  call is an edit: it reads the arguments left to right up to the command word, skips option
  operands (`-u root`, `--user root`, `--user=root`, a value letter ending a grouped `-ku`
  word, or taking the rest of its word as in `-uroot`; a standalone `-h` also takes the next
  word as the host unless it starts with `-` or is a `NAME=value` assignment) and `NAME=value` words, stops at `--`,
  and treats `e` / `--edit` as an edit, so `sudo -u root -e file` is recognised as an edit and
  left unchanged. The feature is on by default whenever shell integration is active; a
  sudoers policy that forbids preserving the environment makes `sudo` refuse the command, and
  the user then sets the toggle to `false`. Freminal tells the scripts the feature is on
  through `FREMINAL_SHELL_FEATURES=sudo` (a comma-separated list matched by whole item), set
  at spawn only when the toggle is on and shell integration is injected, and removed otherwise
  so a value inherited from a parent freminal pane cannot turn it on.
- **Other users and other environments cannot read the pane's directory.** The per-pane
  directory is a temporary directory created mode 0700, so `sudo -u otheruser`, `su`, `doas`
  and containers (`docker exec -it` passes `TERM` but not the entry) cannot read it, and
  those tools typically reset the environment as well. They need a system-wide copy or
  `[shell] term`. ssh is not the only such case.
- **`tic -x` inside a pane installs into the pane's directory.** `tic` writes to `$TERMINFO`
  first, and in a pane that is the pane's temporary (or signed-bundle) directory, so the
  documented local installs name their target: `tic -x -o ~/.terminfo -` per user and
  `sudo env -u TERMINFO tic -x -` system-wide (the sudo wrapper keeps `TERMINFO`, so it has
  to be unset for a system install). `ssh HOST -- tic -x -` is unaffected because ssh does not
  forward `TERMINFO`.
- **Detached processes outlive the pane's temporary directory.** A tmux server started from a
  pane keeps running after the pane closes and deletes the per-pane directory, so it needs a
  system-wide or per-user copy.
- **A per-user `~/.terminfo` copy no longer shadows the pane's entry**, because `TERMINFO` is
  searched first, so a copy installed there by the `tic -x -o ~/.terminfo` fallback below cannot go stale
  inside a pane after freminal is upgraded. It is still the copy that other terminals and ssh
  sessions on the same account use, since they do not set `TERMINFO`.
- **Remote hosts have no entry** unless one of the fallbacks is used. Copying it automatically
  belongs to SSH integration (Task 86); there is deliberately no install subcommand
  (Task 92 stays dropped).

### The fallback that always works

The README documents installing the entry on any host, with or without freminal present, as
Ghostty's terminfo help page does:

- From inside a freminal pane (every build, the AppImage included, because each pane has the
  entry on `TERMINFO`): `infocmp -x xterm-freminal | ssh YOUR-SERVER -- tic -x -`.
- From anywhere, from the source file, piped through `ssh YOUR-SERVER -- tic -x -`, or on the
  local machine with an explicit target (see the limit above):
  `curl -fsSL https://raw.githubusercontent.com/fredsystems/freminal/main/res/freminal.ti | tic -x -o ~/.terminfo -`
  per user, or `... | sudo env -u TERMINFO tic -x -` system-wide. `res/freminal.ti` is therefore
  a public URL and must not be moved or renamed; its header comment says so.
- A version-pinned copy: every release and nightly carries `freminal.ti` as an asset.
  `releases/latest/download/…` is not used, because every release so far is a prerelease and
  GitHub's `latest` skips prereleases.

Outside freminal, `tic -x` run without root installs to `~/.terminfo`, which needs no
privileges; inside a pane it does not, which is why the local forms above use `-o`. Setting
`[shell] term = "xterm-256color"` is the other way out, at the cost of the extra capabilities.

---

## Changelog: Fragments and Retroactive History (Task 182)

### One structured source, past and future

Every user-visible change is one TOML entry. Unreleased changes are fragments,
`changelog.d/<slug>.toml`, one file per change, so parallel worktrees never conflict on a shared
file. At release time the fragments are folded into `changelog/vX.Y.Z.toml` and deleted.
`CHANGELOG.md` is generated from that data and committed; `cargo xtask changelog check` fails when
it differs from a fresh render. The schema rejects unknown fields and has closed enums for kind and
area, so adding an area is a deliberate change, not an escape hatch. Procedures are in the
`freminal-changelog` and `freminal-release` skills.

_Rejected:_ git-cliff, changie and towncrier. They work from commit messages, which are exactly the
noise the changelog filters out (thousands of commits, many fixing work that never shipped), or add
a tool to the dev shell for a few hundred lines of Rust.

### What gets an entry

The filter is the user's view between two tags: what someone on the previous tag would notice.
Included: features, behaviour changes, fixes to behaviour that shipped in an earlier tag,
performance a user can notice (with the measured figure), security fixes (with advisories),
removals, and breaking changes with a migration note. Excluded: dependency, flake, CI and tooling
changes, internal docs, refactors with no observable effect, and fixes to work that never shipped,
which belong in the feature's own entry.

Published text carries no internal references: no task or subtask numbers, no plan document names.
PR, issue and advisory links are public and allowed. The check (`xtask/src/published_text.rs`) is
shared with the escape-sequence data and the website bundle. It exempts version numbers, but only
numeric ones, so "Task 5.1" cannot slip through.

### Versions are the real tags

The history covers the stable GitHub releases, not plan versions; nightlies are not versions.
`roadmap` records the plan versions a tag delivered where they differ (v0.11.0 and v0.11.1 were
never tagged; v0.11.2 delivered both). The v0.1.0 entry is a baseline, not a history of the commits
before it. `date` is the GitHub publication date (UTC). The history was written directly as version
files, never as fragments.

### `CHANGELOG.md` lists released versions only

An Unreleased section made every two PRs that each add a fragment conflict on it, which defeated the
fragment design. Unreleased changes are published through `changelog notes unreleased` (the nightly
release body) and the website bundle.

### The changelog is the release notes

A tagged release's GitHub body is that version's section; a tag with no version file fails the
release on purpose. A nightly's body is the unreleased notes, with a fallback line when empty.
GitHub's generated notes are off, and xtask logs go to stderr so a log line cannot land in a release
body. Every earlier release body was rewritten from the history; every PR the old generated lists
named is still on GitHub.

### Gates

- `cargo xtask precommit` runs `changelog check`, so the hooks and CI enforce it.
- A PR that touches a product path adds or edits a fragment, or carries the `no-changelog` label.
  The product paths are named constants, and the decision is a pure function over the
  `(status, path)` list from `git diff -z`, so quoted or tabbed paths cannot slip past.
- The `changelog` CI job is inside the required check (success or skipped; merge-group runs skip
  it). It reads labels when it runs, so after adding the label the failed job is re-run; a failing
  label lookup fails the step rather than skipping the check.
- Changelog data and `CHANGELOG.md` are forced to LF in `.gitattributes`; otherwise a Windows
  checkout breaks the golden tests and the staleness check.
- Under a commit hook git exports `GIT_DIR` and `GIT_INDEX_FILE`, and a test's `git init` then
  re-initialised the shared repository as bare, breaking every worktree. Test helpers drop every
  inherited `GIT_*` variable, and a test that runs git builds its environment as one map (duct's
  `full_env` discards `.env` calls chained after it).
- CI had two copies of the Rust version: the toolchain action's input, which Renovate updates, and a
  job-level `RUSTUP_TOOLCHAIN`, which it does not. Jobs that pin a version now export
  `RUSTUP_TOOLCHAIN` from the install step's output, so the version exists in one place
  (`toolchain-ownership`).

### Release procedure rulings

The tag goes on the final merge commit on `main`, annotated (`git tag -a`), and an agent creates and
pushes it only when the maintainer says so in that session. Betas are bumped on request, never
tagged, and reach users only through nightlies. A stable release has its own `release/vX.Y.Z` PR
(changelog fold and highlights, dependency refresh if needed, the bump), which merges last, then the
tag; the next beta bump follows in a small PR. Outward-facing steps (deleting remote branches or
tags, creating labels, rewriting published release bodies) need the maintainer's go-ahead at the
time. The ordered procedure is the `freminal-release` skill.

---

## Escape-Sequence Reference as Data (Task 183)

`docs/vt/` holds one TOML entry per sequence, a source registry and hand-written concept pages. It
replaced four hand-written documents that had drifted apart (coverage, gaps, supported control
codes, SGR). Coverage and gaps are generated by `cargo xtask vt render`; the other two were deleted.
`cargo xtask precommit` runs `vt check`. The same data feeds the website bundle, so every protocol
task writes data, not markdown. Schema and field rules are in `xtask/src/vt/` and the
`freminal-escape-sequence-docs` skill. Entries' internal notes cite the rulings below by number.

### The R183 rulings

- **R183.1 — One source for all four documents.** Where the old documents disagreed, the code
  decided: a coverage document that cannot be checked against the code rots.
- **R183.2 — Prose becomes concept pages** (`docs/vt/concepts/`), published with the data.
- **R183.3 — The "Last updated" logs are retired** to git history; user-visible behaviour changes go
  in the changelog.
- **R183.4 — Every entry cites at least one source**, in order of preference: a published
  specification with its section (ECMA-48, DEC STD 070 and the VT510 manual, an RFC); else the
  de-facto reference (xterm ctlseqs, the kitty protocol pages, iTerm2, the OSC 8 spec); else, for
  freminal's own extensions, a freminal document. A reference names exactly one of a section or an
  anchor. Only what was verified in the source is cited; a section number is never guessed, and an
  entry with no findable source is reported.
- **R183.5 — One file per sequence.** A row covering several sequences is split; a range of identical
  meaning may stay one entry (`codes = "30-37"`). Modes are keyed by number.
- **R183.6 — Status follows the code.** `done`: handled. `partial`: handled in part. `stub`:
  freminal has code for that specific sequence and ignores it. `missing`: not recognised. A gap is
  present if and only if the status is not `done`; `planned` is a release, never a task number.
- **R183.7 — Behaviour the documents got wrong is documented truthfully** and fixed in its own small
  change, with the entry updated afterwards (see below).
- **R183.8 — Gap importance** defaults to `not-planned` if any source document said so, else `low`;
  the maintainer raises items to `medium`.
- **R183.9 — Placement.** A C1 control is one `c1` entry covering its 7-bit and 8-bit forms; SM, RM,
  DECSET and DECRST are entries only through their modes; OSC 133 is one set of `osc` entries;
  keyboard-protocol gaps go in the keyboard entries' `gap`, which makes them `partial`.
- **R183.10 — Unrouted CSI is `missing`**, as unknown ESC and OSC already are; `stub` only when
  freminal has code for that sequence. A sequence deliberately ignored is `stub` with importance
  `not-planned` (the HP escapes, KAM, SRM, `?1001`, `?1034`).
- **R183.11 — DECSCLM (`?4`) is `stub`, `not-planned`:** it can never be set, DECRQM reports it
  permanently reset, and smooth scroll is deliberately not implemented.

Internal notes are never published; published fields follow the changelog's published-text rules,
and `vt check` applies them to the concept pages too. A user-facing summary of a non-done entry says
what freminal does, not what the spec describes.

### Behaviour fixed rather than documented around

- **DECID:** ANSI-mode `ESC Z` and 8-bit `0x9A` answer like DA1.
- **OSC 0, 1 and 2:** OSC 1 sets the icon name only, OSC 2 the title only, OSC 0 both. The title
  stack (`CSI 22/23 ; Ps t`) holds both labels; an empty-stack pop changes nothing; RIS changes
  neither label, as in xterm.
- **Mouse limits:** the default encoding clamps to 223 and `?1005` to 2015, as xterm does. Motion
  de-duplication compares the position as encoded for the active encoding. The last of `?1005`,
  `?1006` and `?1016` set wins (one `MouseEncoding`).
- **Theme report:** `?2031` is a plain reporting flag. The GUI pushes the effective colour scheme to
  the PTY thread, which answers `?996` from it and reports a change once. `Ps = 1` is dark and
  `Ps = 2` light (the old reply said light for dark). Layout panes are seeded with the window's
  effective palette and scheme at spawn.
- **XTWINOPS sizes** are `ResizeExtent::{KeepCurrent, Display, Exact}`: omitted keeps the current
  size, 0 is the display, and exact `CSI 4 t` sizes are physical pixels divided by the scale
  factor. `CSI Ps t` with Ps of 24 or more is a lines resize, never a title change.

Accepted: a resize after a maximise in the same drain keeps the pre-maximise size. It needs an option that is off by default and
an unlikely sequence.

---

## Website and the Site-Data Bundle (Task 19)

freminal.com is the project site: downloads, user docs, a generated configuration, keybinding, theme
and escape-sequence reference, the changelog, and the update feed the in-app update check will read
(`PLAN_18_UPDATE_MECHANISM.md`). It lives in a separate public repository,
`fredsystems/freminal-website`. This section records why the freminal side is shaped as it is; the
mechanics are in the `freminal-site-data`, `freminal-user-docs` and `freminal-release` skills.

### freminal owns the facts, the website owns the presentation

Nothing that describes freminal's behaviour is written by hand in the website repository: layout,
styling and the landing page live there, and everything else is generated from, or written in, this
repository, changing in the same PR as the code it describes. A site with hand-copied facts drifts.

_Withdrawn:_ a Cloudflare Worker with a KV cache and an invalidation token serving the update
check, plus a site on Cloudflare Pages with client-side JavaScript on the download page. It put
runtime services, a second source of truth and an external dependency in the path of a terminal's
update check. It was replaced by a static site and a static feed file, with nothing running at serve
time.

### A `site-data` bundle per release and nightly

- **CI runs `cargo xtask site-data` on every PR**, so a change that breaks the export fails here, not
  in the website's build days later.
- **Release and nightly workflows attach the bundle and notify the website**, which verifies its
  SHA-256, commits the extracted data into its own tree and deploys from that commit: the image build
  needs no network, and its history shows what changed in the docs per release. A daily sync catches a
  missed notification, so a failed notification never fails a release (it is a separate,
  `continue-on-error` job).
- **Two channels, no per-version archive.** The site shows the latest stable docs and nightly docs
  marked as unreleased; the changelog is the history. A missing channel is never a build failure.
- **Cross-repository access uses a GitHub App, not a personal token**, with write access to the
  website repository only. Its private key is a secret of the `site-sync` environment, which only
  `main` and `v*` tags may use: a repository secret was readable from any branch's workflow. Never
  move it back.
- **Releases and nightlies publish `SHA256SUMS`**, and release bundles carry `assets.json` (name,
  size, SHA-256 and URL of each asset), so the feed is built with no API calls.

### What is published, and what never is

- **Output types are separate from input types**, so a field added to an input schema is never
  published by accident; escape-sequence internal notes have no output field at all.
- **The bundle is the contract between the repositories:** reproducible (sorted keys, fixed archive
  order and times), with a `schema_version` bumped on any change to a file's shape, because the
  website validates the bundle strictly. The shape is derived from the output types, and a test
  freezes each version's shape file by its digest.
- **Published text carries no internal references**, checked by the same rule as the changelog; a
  violation fails the export.
- **The configuration reference comes from the code:** a JSON schema derived on `Config` behind a
  feature only xtask enables, descriptions from doc comments, defaults from `Config::default()`. A
  test requires every option and enum value to carry a doc comment, because that comment is the
  published description. `config_example.toml` stays as the hand-written example.
- **Each option also says where else it is set, and since when (Task 209).** For every option,
  `config.json` carries three more fields:
  - `settings`: the tab and heading of its control in the Settings window.
  - `home_manager`: its Home Manager option path.
  - `since`: the release that introduced it.

  Where each comes from:
  - The Settings location and the release are declared in one table,
    `freminal-common/src/config_reference.rs`, next to the `SettingsTab` and `SettingsGroup`
    enums the Settings window takes its labels from. So a tab or heading cannot be renamed in
    the window without the reference following it.
  - The Settings location cannot be derived from the imperative egui code.
  - The release cannot be derived from git at export time: release jobs use shallow clones,
    and a nightly's tag does not exist when the pull request adding the option is written. So
    an option not yet released declares the upcoming release, and the site shows it as
    unreleased.
  - The Home Manager path is read from the hand-written module's `inherit` lists, and from
    where each list is written into the generated file.
    - The parser reads Nix strings and comments, and rejects three things: any use of the
      settings attrset it does not recognise (including inside a string interpolation), a
      block comment, and any section that never reaches the result.
    - A test fails when a non-deprecated option is missing from the module.
  - The Settings window's tab functions may not draw a heading from a string literal, so a new
    heading has to become a `SettingsGroup`. Moving a control to another tab still needs its
    reference row updated by hand.
  - A test pins how many options each past release introduced, so a new option cannot be
    copied with an old release number.
  - There is no NixOS field: the NixOS module installs the terminfo entry and has no settings.

  The website validates the bundle with strict schemas that reject unknown keys, so even these
  added fields raised `schema_version` to 2. The order is fixed: the website accepts the new
  version (and keeps accepting the old one for older bundles) before freminal produces it.
- **Themes and keybindings** are exported from the code, and the site renders each theme as a
  terminal mock-up, so there are no screenshots to go stale.
- **Escape-sequence data** is exported after the same validation as `cargo xtask vt check`; the
  generated coverage and gaps files stay in the repository for agents.

### User docs live in `docs/`

The published prose (installation, configuration, layouts, shell integration, terminfo, recording,
kitty protocols) is `docs/*.md` with three front-matter fields. It is written for users and checked
against the code, not against older documents: writing the first set found about a dozen stale
reference-document claims and six product bugs, all fixed before release. Format references
(`LAYOUT_FORMAT.md`, `FREC_FORMAT.md`) stay in `Documents/`. A change that alters something a page
describes updates the page in the same PR. Nightly docs show unreleased behaviour by design.

### The feed is a static file

`https://freminal.com/v1/latest.json` is generated by the website's build from the stable bundle's
manifest and `assets.json`, in the format in `PLAN_18_UPDATE_MECHANISM.md`, so the feed moves with
the site. A missing feed is normal until the first stable bundle.

### Website-side choices that constrain freminal's data

The site is static output served by an unprivileged nginx container with no API calls or writable
paths, behind the maintainer's proxy; it uses no JavaScript beyond the theme switch and search as a
progressive enhancement, so the download page lists every platform rather than detecting one. Stable
docs are at `/docs/`, nightly at `/nightly/docs/`. Emulator-rendered examples are `FUTURE_PLANS.md`
B.22.

### The configuration reference table (Task 209)

Rejected alternatives and the reasons behind the reference-data design:

- **Settings location: a table in `freminal-common`, not a schemars extension next to each field.**
  Free-string tab names in `config.rs` would drift from the window. The table sits beside the
  `SettingsTab` / `SettingsGroup` enums the window draws its labels from, with no egui or GUI
  dependency in `freminal-common`: only plain enums and labels moved. Deriving the location by
  parsing `settings.rs` was rejected, since the UI is imperative egui code. An option with no
  control is marked `SettingsControl::NotShown` deliberately, so a missing row is a test failure.
- **`since`: a declared release version, backfilled once from the release tags.** Git history at
  export time was rejected (shallow release clones, renames). Changelog fragments were rejected
  (they do not reliably name keys, and history before v0.13.2 has none). A new option declares the
  workspace version without its pre-release suffix. The export rejects a `since` later than the
  workspace version; membership in the changelog's released list is a test, because test roots
  have no changelog.
- **Home Manager stays hand-written, with a strict reader.** Declaring the path in the table was
  rejected (redundant, drifts). Generating the module was dropped, since a test fails when it misses an option. The export parses
  the module's `inherit (s.<section>)` lists and must see each binding written into `result`. A
  matcher that accepts more shapes is how false paths get published, so any shape the reader does
  not know is an error: a binding counts only as a whole statement at the start of a line, writes
  count only inside `result` (a top attrset plus `// lib.optionalAttrs (...) { ... }` terms), and
  `with s;`, a bare `s`, an empty `inherit`, `${...}` inside a string and nested-table `inherit`
  all fail loudly.
- **Anti-drift tests.** Each published shape file is frozen by a pinned digest, and the shape is
  derived from the output types, not today's data. A test pins how many options each past release
  introduced (released versions only), and a literal heading in `settings.rs` fails a test.
  `.gitattributes` forces LF on the shape files and the Home Manager module, because a Windows
  CRLF checkout broke the digest.

---

## Pre-Release Fixes From the User Docs (Task 184)

Writing the user docs checked every documented fact against the code and found product bugs, which
were fixed before the release rather than documented around.

- **`[close_guard] guard_app_quit` governs Quit All only.** Off, Quit All closes every window
  without asking. Quit and a plain window close are window closes and stay guarded whatever it says.
- **Default layout.** The Settings picker saves the layout's file stem, which is what startup looks
  up. Startup falls back to a display-name match, so configs the picker already wrote still load; a
  file-name match wins.
- **Reload Config** is available whenever any config file was loaded, and re-reads exactly the list
  startup used, computed once.
- **Layout `monitor`.** The semantics are in `LAYOUT_FORMAT.md`; the resolution is a pure function
  returning a physical or logical placement, because macOS desktop coordinates are points.
- **Home Manager.** An unset option is omitted from the generated TOML, so the code default applies
  (the module had pinned the scrollback limit to 4000 against a code default of 10000).

---

## Freminal-Owned Clipboard (Task 160)

freminal owns copy, paste and the PRIMARY selection on every platform. The platform backends live in
the `freminal-clipboard` crate; the event-loop wiring (creation, dispatch, copy and paste routing,
the app-facing API) lives in `freminal-windowing`; `freminal` reaches the clipboard only through
`freminal-windowing`'s API. egui-winit's `clipboard` feature is turned off, so its `Clipboard` is an
in-memory stub and nothing of egui-winit's reads or writes the system clipboard (the stub's
behaviour is assumption A15 in `EGUI_UPGRADE_ASSUMPTIONS.md`).

### Why a new crate

The backends need a home that can depend on `wayland-client`, sctk and arboard without egui or winit,
and that a test can build without a window. `freminal-clipboard` depends only on external crates
(and, if it ever needs a shared type, `freminal-common`). The direction is `freminal` ->
`freminal-windowing` -> `freminal-clipboard`; the binary never depends on the crate directly.

### Why `unsafe`

The Wayland clipboard protocol is bound to the connection that holds keyboard focus. That connection
is winit's, and `wayland_backend::client::Backend::from_foreign_display` is the only way to attach to
it. egui-winit's smithay-clipboard made the same call on the same pointer, so the `unsafe` moved from
a dependency into freminal rather than being new to the process. Every alternative was checked
against the pinned code and rejected:

| Alternative                                                 | Why it was rejected                                                                     |
| ----------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| One shared egui-winit clipboard injected into every `State` | No injection API (`State.clipboard` is private); needs a fork of the exact-pinned crate |
| One "host" `State` owning the only clipboard                | Still one smithay worker polling the shared display fd, so no wakes saved               |
| A safe `wayland_client::Connection` from winit              | winit exposes only the raw `rwh_06` display pointer                                     |
| An own safe connection (`Connection::connect_to_env`)       | Has no focus and no input serials, so compositors reject its selections                 |
| Data-control only (the earlier hybrid)                      | Mutter does not offer data-control (as far as is known), so GNOME is not served         |
| A lazily started worker                                     | Mutter sends no selection to a late-bound data device                                   |
| Upstream guest mode in smithay-clipboard                    | Needs smithay-clipboard and egui-winit to change; the `unsafe` would only move          |

The contract is one rule: **winit's display must outlive the clipboard.** It appears in exactly two
places, the `from_foreign_display` call inside `freminal-clipboard` (a `SAFETY` comment refers to the
function's contract) and the `unsafe` call to `Clipboard::wayland_guest` in `freminal-windowing`
(a `SAFETY` comment states why the display outlives the clipboard). Nothing else in the clipboard
code is `unsafe`.

### The drop-in-`exiting` rule

`EventLoop::run_app` consumes the event loop and drops it, disconnecting the display, **before** the
`App` and the handler are dropped. A clipboard dropped with the handler would therefore be a
use-after-free. `ClipboardHost` holds the clipboard in `ManuallyDrop`, so no implicit drop path
exists, and releases it only from `exiting` (`LoopExiting`), before any window and before winit drops
the event loop. Dropping the guest destroys its own queue and proxies and does not disconnect a
display it does not own. The guest is created right after the first window and before the first
frame, because Mutter sends no selection to a data device bound later.

### Backend choice

- **Wayland guest.** On a Wayland display `Clipboard::wayland_guest` attaches to winit's
  `wl_display` with its own event queue, binds its own seat, `wl_keyboard`, `wl_pointer`, data
  device and primary-selection device, and tracks keyboard focus and the latest input serial per
  seat. It is adapted from smithay-clipboard's `state.rs` (MIT; `ATTRIBUTIONS.md`) onto the same
  sctk 0.19.2 winit uses, so no second copy of sctk is in the graph. `dispatch()` drains only the
  events already queued for the guest and never reads the socket; socket reads stay with winit.
- **arboard** as the text fallback. Task 146 gave X11, macOS and Windows native backends (see
  "Kitty Clipboard (OSC 5522)"); arboard serves when one cannot start, and as the Wayland
  fallback. arboard is built with
  `wayland-data-control`, so on a compositor that offers data-control the fallback uses it rather
  than XWayland. If the guest cannot start (no data device manager, a registry or round-trip
  failure) the host logs a payload-free warning and builds arboard; a clipboard that cannot start
  never stops the terminal from starting. The chosen backend is logged once at `info`.

A copy needs keyboard focus and a recent serial; without them the guest returns `NoSerial` before
anything is sent. Keyboard _enter_ counts as a serial, so a copy before any key press in the window
works. A failed copy is logged at `debug` with the error kind only, never the text.

When the guest answers `NoSerial` (an OSC 52 write while no freminal window is focused), the copy is
made through a lazily opened arboard clipboard instead; any other guest error is returned as it is.
arboard needs no focus where the compositor offers data-control (Hyprland, Sway, KWin); on GNOME,
which has none, it goes through XWayland's X11 clipboard or fails, and the failure is returned, which
is accepted. After a successful fallback the guest drops its own sources and local copies for that
selection on every seat at once, so a self-paste never serves stale text. arboard's Wayland path
serves from a thread that outlives the clipboard value, but its X11 path needs the value alive, so
the instance is kept after first use rather than made per write.

### Asynchronous reads

A paste from another Wayland client arrives through a pipe and completes later, so every read is a
request: `request_text(kind, token)` returns at once, and the answer comes back through
`take_completed()` as a `CompletedRead { token, kind, outcome }`. arboard answers synchronously
through the same queue, so callers are backend-agnostic. The queue is a mutex and the waker, and the
waker is called after the lock is released.

- **Tokens.** The windowing layer's own pastes and the application's requests use separate counters
  (`PendingPastes`, and `AppTokens` with `AppReads`), so neither can take the other's answer.
  Every request is answered exactly once; an application request for a window that has since closed
  is still answered, and the application decides what the answer is worth. The GUI keeps a
  per-window map from token to purpose (`clipboard_reads.rs`): an OSC 52 query, or a bound paste
  whose guard mode must survive however long the read takes.
- **The waker** posts a user event to the event loop. A read thread can finish after the loop has
  exited, so a failed send is ignored, with a payload-free `debug` log.
- **Self paste.** Reading a selection freminal owns is served from the local copy without a round
  trip. Invalid UTF-8 from another client is decoded lossily.
- **Mime choice.** A read takes the first offered of `text/plain;charset=utf-8`, `UTF8_STRING`,
  `text/plain`, `TEXT`, `STRING`; `STRING` is decoded as Latin-1 (ICCCM §2.6.2), the rest as UTF-8
  with replacement. A copy offers only the three UTF-8 types, never `STRING` or `TEXT`, which
  would mislabel UTF-8 bytes.
- **Threads.** A foreign read runs on a short-lived `freminal-clip-read` thread; serving our own
  selection runs on a short-lived `freminal-clip-send` thread, on a duplicate of the received fd.
  On Linux an arboard read runs on a `freminal-clip-arboard` worker with a `freminal-clip-read`
  supervisor that completes the request. The main thread never reads or writes a pipe, and no
  clipboard thread lives at idle (barring an arboard worker stranded on an owner that never writes;
  see "The caps").
- **An unfocused paste uses the last offer the guest knew of (maintainer ruling).** Under the core
  protocol the compositor sends a client a selection only while one of its surfaces has keyboard
  focus, so an unfocused client has no newer offer to read; a copy made in another application
  meanwhile becomes visible on the next focus. Nothing fresher exists, so no code was added for it.

### Copies per seat, bound text-field pastes, confirmed selections

- **One copy per seat and kind.** A copy is announced on one seat's data device, so the guest keeps
  its source and local copy per seat and selection kind (`OwnedSelections`). A copy on one seat
  leaves the other seats' sources alive. A read goes to one seat (`reading_seat`): the focused seat,
  even when it has nothing for the kind, else the lowest-numbered seat with a copy or an offer. Both
  the local-copy answer and the offer come from that seat, so a read is never answered from another
  seat's copy. A seat's copies go with the seat or its keyboard.
- **Text-field pastes are bound to their field.** Each windowing-layer paste carries a guard
  (`PasteGuard`), checked when its read completes. A keyboard paste into an egui text field is bound
  to the focused field; a middle-click paste is bound to the field under the pointer at the press,
  taken from egui's interaction snapshot (one frame old), which is the field egui's text edit inserts
  into. If that field no longer has focus (or is no longer under the pointer) the text is dropped,
  with a payload-free `debug` log, rather than inserted into whatever widget holds focus by then.
  The check reads egui's state as of its last pass, so focus that moves during the pass that
  handles the paste is not seen: the guard narrows the window to one frame rather than closing
  it, which egui 0.38 offers no way to do. Terminal pastes stay unbound: the deferred, pane-bound delivery in the GUI is unchanged.
- **A silently rejected copy is released.** Mutter drops a `set_selection` with a stale serial and
  sends nothing, not even `cancelled`, so the guest would keep answering from a copy it does not
  own. Every guest copy is therefore bracketed by two non-blocking `wl_display.sync` requests on the
  guest's queue: a barrier before `set_selection` and a confirming sync after it. Compositors handle
  a client's requests in order and announce an accepted selection to the setter before they answer
  a later sync. That is observed behaviour (verified live on sway), not a guarantee written in the
  protocol. So only a `selection` event for that seat and kind that arrives between the barrier and
  the confirming sync counts; one the compositor sent before it handled the copy, still queued,
  does not. A confirming sync with no such event means the copy was rejected, and it is released
  (`PendingConfirmations`), with a payload-free `info` log. A keyboard leave in that window is
  inconclusive, because an unfocused client is sent no selection, and the copy is kept; a
  `selection` event that is not ours (another client copying inside the window) counts as accepted,
  and the `cancelled` that follows clears the copy. A sync for a copy that a newer copy replaced
  changes nothing. wlroots destroys a rejected source, which sends `cancelled`, so there the
  confirmation agrees with it. A compositor that announced the selection only after answering the
  sync would make the guest release, and so destroy, a live selection; the `info` log makes that
  visible. The live `test-wayland` run reads every focused copy from another client and from
  freminal, so a confirmation that misfired on sway would fail it. The behaviour on GNOME and KDE
  has not been checked by hand yet; it is a row of the clipboard checklist in `PROFILING.md`.
  A primary `selection` that carries no offer is not acceptance. Waiting for `cancelled` instead of
  a sync was rejected: Mutter drops a stale-serial `set_selection` without sending it, so GNOME
  would have kept serving a copy it does not own.

### The caps

Clipboard text is untrusted input (`freminal-trust-boundary`); every size and time has a named cap,
and which cap applies depends on the backend:

| Limit                                             | Value   | Applies to                                           | What happens beyond it                                                                                                                                                                                            |
| ------------------------------------------------- | ------- | ---------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Read size (`READ_CAP`)                            | 64 MiB  | Guest and X11 reads; arboard fallback on Linux       | Guest: the excess is dropped as it arrives, the prefix is delivered, a payload-free `warn` is logged. arboard: the cap is applied after the read, because arboard's own read is not memory-bounded                |
| Read stall (`READ_STALL_TIMEOUT`)                 | 2 s     | Guest and X11 reads; arboard fallback on Linux       | Guest: a read with no byte for 2 s completes `Failed(TimedOut)`, and the clock restarts on every chunk. arboard: the read returns in one piece, so it has 2 s to answer at all, then completes `Failed(TimedOut)` |
| Read total (`READ_TOTAL_TIMEOUT`)                 | 60 s    | Wayland guest and X11 reads                          | A read that is still running after 60 s completes `Failed(TimedOut)`, however steadily bytes arrive; an owner that trickles a byte inside every stall window cannot hold a read thread and a paste slot for ever  |
| arboard read workers (`MAX_ARBOARD_READ_WORKERS`) | 4       | arboard fallback reads on Linux                      | A worker whose owner never writes cannot be interrupted and stays blocked, so a fifth read is refused at once with `Failed(TimedOut)`; at most four threads are ever stranded                                     |
| Send stall (`SEND_STALL_TIMEOUT`)                 | 2 s     | Wayland guest and X11 sends                          | A send whose reader makes no progress for 2 s is abandoned                                                                                                                                                        |
| Send threads (`MAX_SEND_THREADS`)                 | 16      | Wayland guest sends                                  | A request over 16 live send threads is answered with an empty paste, so a client that pastes repeatedly cannot start unbounded threads                                                                            |
| In-flight pastes (`MAX_PENDING_PASTES`)           | 16      | Windowing layer's own pastes                         | A paste request over the cap is dropped and pastes nothing; the clipboard is not asked. There is no application path any more                                                                                     |
| In-flight app reads (`MAX_PENDING_APP_READS`)     | 16      | Application reads                                    | A request over the cap completes at once as a failed read                                                                                                                                                         |
| OSC 52 query reply                                | 100 KiB | Allowed OSC 52 queries                               | The text is truncated to 100 KiB, at a character boundary, before it is base64-encoded and sent back; the reply payload is validated as strict base64 by the PTY-side serialiser                                  |
| Fallback retry (`FALLBACK_RETRY_INTERVAL`)        | 30 s    | Unfocused-copy arboard fallback on the Wayland guest | If arboard failed to open, a later fallback copy tries again, but no more often than once per 30 s; a copy sooner than that is answered `Unavailable` without trying                                              |

- **Wayland guest and the X11 backend:** 64 MiB, a 2 s stall and a 60 s total on reads; a 2 s stall
  on sends; 16 send threads on the guest.
- **arboard fallback on Linux:** each read runs on a short-lived worker
  (`freminal-clip-arboard`) with a supervisor (`freminal-clip-read`) that waits 2 s for the answer. The
  64 MiB cap is applied to the text after arboard returns it; arboard's own read is not
  memory-bounded, so a very large selection is still held in memory once before it is cut. A worker
  whose owner never writes stays blocked, at most four of them.
- **Windowing layer:** 16 in-flight pastes and 16 in-flight application reads.
- **OSC 52:** the 100 KiB reply cap, with the payload checked as strict base64 on the PTY thread
  before it is written; a denied query is answered on the PTY thread (see "The OSC 52 query reply").

The send thread duplicates the received fd, makes it non-blocking and polls it for writability,
because a reader that made its own end non-blocking shares the file description, and a blocking write
would fail partway with `EAGAIN`. A reader that closes early gives `EPIPE`, not a signal: Rust's
runtime ignores `SIGPIPE` and freminal does not change that.

### Idle control flow: `WaitUntil(far)` for the guest only

Under `ControlFlow::Wait`, winit 0.30's Wayland loop swallows a socket wake that produces no winit
event, and another client's paste request (`wl_data_source.send`) reaches only the guest's queue, so
an idle freminal would not serve it until the next input event. Under any `WaitUntil` the same wake
runs `about_to_wait`, where the guest is dispatched. `idle_control_flow` therefore returns
`WaitUntil(now + 1 h)` when no repaint deadline is pending and the backend is the Wayland guest;
every other backend keeps `Wait`, which has no such blind spot. The deadline is re-armed on every
pass and never meant to fire. It costs the main thread one `about_to_wait` per wake `Wait` would
have swallowed (for example Mesa's buffer-release events); the thread-wake count is unchanged. A
helper thread that waits on the display fd and wakes the loop works under `Wait` too, but it is a
second reader on the display fd, the same pattern as the worker it would replace (measured at about
nine wakes a second idle), so it was not chosen. The behaviour depends on a winit internal and is
assumption A16 in `EGUI_UPGRADE_ASSUMPTIONS.md`, guarded by the live test `cargo xtask test-wayland`.

Measured on Hyprland: under `Wait`, a `wl-paste` against an idle freminal timed out; under
`WaitUntil` both selections answered in 46–47 ms. Against the earlier hybrid, wakes per update fell
from 9.56 to 8.53 (spinner) and 31.40 to 29.67 (btop), all of it main-thread timer wakes. A
`cancelled` still unread on the socket is invisible to a paste made in that window, so a stale own
copy can be served once; dispatching before each operation narrows this and cannot close it
(smithay-clipboard accepts the same).

### Why the live test uses sway, not weston

weston offers no PRIMARY selection and does not check selection serials, so a serial bug would pass
under it. `cargo xtask test-wayland` runs sway headless with `wtype`, and fails if the guest's idle
control flow is `Wait`.

### Paste shortcuts are the windowing layer's

With egui-winit's `clipboard` feature off, its stub turns a paste shortcut into an empty paste or
nothing and consumes the key, so the windowing layer intercepts paste shortcuts itself on every
platform and suppresses egui-winit's. Each request yields exactly one paste event, even when empty.
A paste whose pane is no longer active is kept for that pane and delivered through the paste guard
when the user returns: nothing goes where the user did not aim it. Clipboard types' `Debug` impls
print lengths only, so a log or panic message cannot carry clipboard text.

### What was removed

The earlier hybrid (Task 156) and everything it needed are gone: the data-control probe and its
`clipboard backend chosen` variants, hiding the Wayland display handle from egui-winit, the
second-window paste workaround and `read_shared_clipboard`, the `wl-clipboard-rs` direct dependency
(it remains in the graph only through arboard's `wayland-data-control`), and
smithay-clipboard with its sctk 0.20 and calloop 0.14 copies. `arboard` is no longer a dependency of
the `freminal` crate. Every window's egui-winit state now gets the real display handle, which no
longer matters for the clipboard.

### The OSC 52 query reply

OSC 52 _write_ is carried out at the `WindowHandle` (see "Kitty Clipboard (OSC 5522)"); egui
text-field copies reach the clipboard through the windowing layer's copy routing (`CopyText` as
CLIPBOARD, `TextSelectionSettled` as PRIMARY; `CopyImage` is dropped). OSC 52 _query_ depends on
`[security] allow_clipboard_read`:

- **Denied (the default)** is answered on the PTY thread, in stream order. The read policy is part
  of `HostCapabilities` as a named enum (`ClipboardRead { Denied, Allowed }`), so the handler
  answers the empty reply itself with the same reply serialiser the GUI path uses, and tells the GUI
  only so it can show the "read blocked" toast. Before this a denied query was answered from the
  GUI and could follow a later DA1 reply, which broke the ordering rule in `freminal-reply-path` in
  the default configuration. The GUI's own arm keeps a fail-closed empty reply for the moment
  between a config change and the new capabilities reaching the PTY thread.
- **Allowed** is answered by the GUI when the asynchronous read completes. A DA1 reply to a later
  query in the same output is sent at once, so the clipboard reply can follow it. This is an accepted
  limitation. If a program is found that misbehaves, the candidate fix is to hold a DA1 reply, with a timeout, while a query from
  the same read still waits for the GUI.

---

## PRIMARY Selection (Task 161)

freminal takes part in the X11/Wayland PRIMARY selection, as other Linux terminals do. Both
halves are on by default and each has a `[selection]` toggle (`primary_on_select`,
`middle_click_paste`). On macOS and Windows, and on a Wayland compositor without a
primary-selection protocol, the clipboard reports PRIMARY as unsupported
(`WindowHandle::clipboard_supports`) and neither half does anything, so no selection text is
extracted for nothing.

### Triggers and the no-clear rule

A selection becomes PRIMARY when it _settles_: the release of a drag (which covers double- and
triple-click word and line selections), an interrupted drag that kept a real range, and Select All
from the menu, the binding or the context menu. A click that collapses to nothing settles nothing.
The text comes from the PTY thread with the same `ExtractSelection` round trip an explicit Copy
uses; the copy tracker keeps one in-flight request per destination, so a PRIMARY extraction never
replaces an explicit Copy or the reverse. A PRIMARY copy raises no toast, and a timeout is only
logged. Clearing a selection leaves PRIMARY as it is, and ownership is not released, as kitty and
most peers behave: the selection the user made is still the one other programs paste.

### Middle-click paste

A middle press in a pane pastes PRIMARY when the terminal keeps the press: mouse reporting is off
for that pane (a scrolled-back or held pane counts as off), or Shift took it. It reads PRIMARY with
`request_clipboard_text(window, Primary)` and records the token with the pane and
`PasteGuardMode::Enforced`, so it goes through the ordinary paste path: bracketed paste, the paste
guard, broadcast and the held-pane gate. A middle click on an inactive pane focuses it first and
pastes into it, unless that pane's application would have received the press (reporting on, no
Shift), in which case nothing happens. The paste belongs to the pane that was clicked even if the
user moves on before the read completes.

egui-winit's clipboard is compiled out (see "Freminal-Owned Clipboard"), so it no longer turns a
middle press into `egui::Event::MiddleClickPaste` for chrome text fields. The windowing layer does
it instead, through its own paste reads (so the in-flight paste cap applies), and only when the
focused egui widget is a text field, a text field is under the pointer, and PRIMARY is supported.
egui-winit used to read PRIMARY on every middle press and paste into whichever field was under the
pointer; reading it only while a field is focused avoids a read per middle press, at the cost that
the first middle click on an unfocused field pastes nothing. The paste is bound to the field under
the pointer at the press (see "Copies per seat, bound text-field pastes, confirmed selections").

### The Shift override

While an application has mouse reporting on, Shift+left and Shift+middle are the terminal's, as in
xterm, kitty and WezTerm: Shift+left drags select text, and Shift+middle pastes. Nothing about such
a press is reported, neither the press, the motion, nor the release. The decision is taken once, at
the press, and remembered per button (`ViewState::override_presses`), so the release pairs with its
press whether or not Shift is still held, and overlapping left and middle presses each pair. The
out-of-frame motion path decides from how the held press began (`HeldPress`, recorded by the
window when the button went down), not from the current Shift state, so pressing Shift partway
through an ordinary reported drag does not silence it. Shift+right keeps its own escape hatch (the
context menu), and wheel events and unshifted buttons are reported as before. Shift+middle is the
terminal's even with `middle_click_paste = false`: the press then does nothing rather than reaching
the application, so the Shift rule does not depend on a paste setting. "Reporting on" means
one of the four tracking levels; a mode query is not one.

### Copy ordering and paste queues (both selections)

- Every copy request, CLIPBOARD or PRIMARY, takes a number from one process-wide counter, and a
  completion older than the newest already delivered to its destination is dropped: a late copy
  from one pane used to overwrite a newer one from another.
- A pane holds at most 8 pending pastes, each with its own guard mode; one arriving at a full queue
  is dropped. The queue drains in order, for the active pane only, and waits while the paste-confirm
  dialog is open.
- An OSC 52 read checks `allow_clipboard_read` again when it completes, so turning it off meanwhile
  yields the empty denial.
- A PRIMARY copy has no size cap, like an explicit Copy: the selection is the user's own.
- A plain left click on an inactive pane focuses it; its release and any drag after it are the
  terminal's, so an application never sees a release with no press.

---

## Tab Width and Overflow (Task 97)

Before this change a tab was as wide as its label. A long title pushed later tabs, their close
buttons and the `+` button past the edge of the bar, where they were clipped and could not be
reached. Nothing set an overflow behaviour. Now every tab in the strip has one bounded width, and
tabs that do not fit are reached through a dropdown.

### Widths are chrome points, fixed constants

`TAB_MIN_WIDTH` (125) and `TAB_MAX_WIDTH` (245) in `freminal/src/gui/tab_strip_layout.rs` are egui
points for the whole tab: the frame, the status icons, the label and the close button. They scale
with the display, as all chrome does. Terminal zoom does not change them, because the tab bar is
chrome and its label is always 13 pt. The values were measured from the proportional chrome font so
that, with no status icons, the label holds about 12 and about 32 average characters. Under Retro the
label is monospace and wider, so `TabWidths::of` gives it bounds of its own, 142 and 295, for the same
numbers of characters. A unit test measures the bundled fonts again under both chrome profiles, so a
change to the font or to the spacing that invalidates them fails. Under Retro a user's own terminal
font can be wider or narrower than the bundled one, and then a tab holds fewer or more characters.

The bounds and the overflow behaviour are constants, not config options. Each option would have
to be wired, documented and tested, and no one has asked to tune them.

### Layout

`layout_tab_strip` is the whole policy, and it is a pure function. The strip is what is left of
the bar after the `+` button and, when tabs overflow, the overflow button. Each shown tab gets an
equal share of the strip, held between the bounds.

When `count × min` does not fit, the strip shows as many tabs as fit at the minimum width: one
contiguous run that always contains the active tab. So switching to a tab from the keyboard or the
dropdown always brings it into view. The run is sticky: it stays where it was as long as it still
holds the active tab, so choosing a shown tab never moves the strip under the pointer. When the
active tab leaves the run, the run moves by the least that brings it back in, and slides back
inside the tabs when tabs close.

The `+` button and the overflow button sit outside the strip, so they can always be reached.
Drag-reorder works only within the shown run. A tab that is not shown is first chosen from the
dropdown, which makes it shown, and is then dragged.

### Dragging a tab

The drag behaves like a browser's:

- The picked-up tab floats with the pointer, held inside the strip, and the slot it left
  stays empty.
- The floating tab is fully opaque. A background tab keeps its hovered look for the whole
  drag, with no bell underline, and the active tab keeps its active look.
- When the floating tab's centre crosses the midpoint between two slots, the neighbour
  slides into the gap. The floating tab's position decides this, not the raw pointer, so a
  tab never moves while the pointer is still over it.
- A release anywhere drops the tab into the gap with one reorder. Escape cancels.
- The run and the slot geometry are frozen at pickup. A change to the run's tabs, the shown
  range or the tab width cancels the drag; changes outside the run do not. The drag remembers
  which tabs it carries, not only their indices.
- After a cancel, the bar keeps the pointer until the button comes up, so the rest of the
  press never reaches the terminal.

While a tab is being dragged, the drag counts as an overlay (`ui_overlay_open`). Every frame
then presents in full and the terminal under the pointer takes no input. The terminal pane
leaves the cursor to the overlay, so the grabbing hand holds over the terminal too. The frame
that resolves a drop still draws the drag, so it counts as a drag frame. The frame after it,
which puts the tabs back in their slots, is the one the end of the drag is presented on.

### Truncation and the tooltip

OSC titles and custom names are cut the same way: at the end, with an ellipsis, within the room
the tab leaves for its label. Hovering a tab always shows the full name, whether or not it was
cut. The rename editor takes the tab's content width, so a tab never changes width while it is
being renamed.

A tooltip paints outside the tab bar, over the terminal band, and egui shows it only once the
pointer has rested a moment, a frame on which nothing else changes. `show_tab_bar` therefore
reports `TabBarTooltip::MayShow` for the whole hover over a widget that carries a tooltip. That
value joins `foreground_overlay_open`, as the pane URL tooltip does, and forces a full present.
It also takes part in `PopupPresence`, so the frame on which the hover ends is presented. The
tooltip's rect is not recorded, so its damage is classed BOUNDABLE-WITH-WORK: a pointer resting
on a label presents every frame in full. It is kept out of `ui_overlay_open`, because a tooltip
takes no input.

### The overflow dropdown

Scroll chevrons were rejected in favour of a dropdown, because a dropdown reaches any tab in one
click. The dropdown is a chevron menu button placed before `+`, drawn only when tabs overflow. It
lists every tab, not only the hidden ones, so its order matches the tab order. Each entry carries
the tab's name, the selected state for the active tab, and the bell icon for a background tab with
an unacknowledged bell.

The menu is as wide as its widest entry. It is never narrower than a tab (`TAB_MAX_WIDTH`) and
never wider than `OVERFLOW_MENU_MAX_WIDTH`, about 64 average characters, measured from the font
like the tab bounds. It is also never wider than the screen. Every entry fills that width. A name
is cut at the end only when it does not fit, and only a cut entry shows the full name on hover.
The entries scroll when they do not fit between the button and the edge of the screen.

Popups opened from the tab bar are chrome overlays. This covers the overflow menu and a tab's
right-click menu. `show_tab_bar` reports them as `TabBarPopup`, and that value feeds both
`PopupPresence` (`OpenPopup::TabBarMenu`) and `ui_overlay_open`, the same paths a menu-bar dropdown
takes. While one is open the frame presents in full and the terminal under it takes no input. The
frame that closes it is presented as well.

### Cost

The tab bar runs one to three hidden sizing passes a frame. Measured on the real tab bar: 4 tabs
18 → 24 µs, 8 long-titled tabs 24 → 43–63 µs, 40 overflowing tabs 105 → 46–68 µs (only shown tabs
are drawn). The worst case, about 60 µs per drawn chrome frame, is under 1% of a 144 Hz frame; the
maintainer accepted the rise over the 5% gate.

---

## Tab Groups and the Pill Tab Bar (Task 180)

Tabs in a window can be collected into named, coloured groups that collapse to a single chip, in
the manner of Chromium's tab groups. In the same change the `Modern` profile's tab bar became
pill-shaped and shorter. The user page is `docs/tabs.md`; the layout keys are in
`LAYOUT_FORMAT.md`.

### The model and its invariants

The group model is a pure module, `freminal/src/gui/tab_groups.rs`: `TabGroupId` (a `NonZeroU64`,
so `Option<TabGroupId>` costs a tab 8 bytes), `TabGroup` and every operation, which `TabManager`
calls. `TabGroupColor` and `GroupCollapse` live in `freminal-common/src/tab_group.rs`, because the
layout format carries them across the crate boundary. Collapse is an enum, never a `bool`, except
for the layout file's own `collapsed = true` key.

`TabManager` keeps three invariants after every operation, and a property test over random
operation sequences checks them:

- **A group's tabs are contiguous.** No operation can put another tab between them.
- **Empty groups do not exist.** A group losing its last tab is deleted.
- **The active tab is never inside a collapsed group.** Collapsing the active tab's group first
  switches to the nearest tab outside it, right before left. A group holding every tab cannot be
  collapsed. Switching to a tab in a collapsed group expands it. The one exception is the
  temporary switch the frame drain makes to deliver work to a hidden tab
  (`switch_to_without_reveal`), which must not change what the user sees.

Groups are per window. Moving tabs or groups between windows is Task 328.

### Colours follow the theme

A group stores one of eight colour **names**, not an RGB value, so it follows a theme change.
Red, green, yellow, blue, magenta, cyan and grey are the theme's ANSI slots 1–6 and 8. Orange is
the OKLab midpoint of red and yellow, because ANSI has no orange slot. The fill is the normal slot
if it reaches 3:1 against the tab bar's surface, else the bright slot if that does. Otherwise it is
the better of the two, pushed away from the surface until it reaches 3:1. That last step makes the
floor a guarantee rather than a property of the shipped themes, and the ladder is one rule for the
whole class, not tuning per theme. Chip text is the theme's background or foreground, whichever
contrasts more, pushed the same way if it falls short of 4.5:1.
Authored per-theme group colours were rejected because they would invent colours for every theme,
and fixed sRGB colours because they clash with every theme. Users cannot pick an arbitrary colour.
Tests check the 3:1 floor, chip text at 4.5:1, and inactive tab text on the bar at 4.5:1 for every
bundled theme.

### Dragging and membership

A dropped tab takes its group from its new neighbours (`drop_membership`):

- between two tabs of one group, it joins that group;
- at the edge of its own group, it stays in it;
- at the edge of another group, or between ungrouped tabs, it leaves its group.

A drop next to a collapsed chip never joins it. The keyboard moves first join or leave a group
without moving, and a tab alone in its group jumps a neighbouring group's whole run.

The drag freezes the run's entries at pickup. A window without groups keeps the uniform slot
geometry and allocates nothing, so plain windows pay nothing for groups. A grouped window freezes
chips and tabs with their widths, and any change to them cancels the drag. Dragging a chip lifts
the whole group as one block (`move_group`), whose gaps are only group boundaries. A target inside
another group snaps to its nearer end, so a chip drop never fails. An expanded group lifts only
when all of its tabs are in the shown run, which keeps the rule that a drag stays within the shown
run.

### Close Group and the menus

Close Group goes through the close guard and asks only when a pane in the group is running a
command, as closing a window does. It is unavailable when the group holds every tab, so it can
never close the window. The group editor is a foreground `egui::Area` under the chip. It registers
as a tab-bar popup and as a modal, as `freminal-modal-input-suppression` requires for a text field.
The three key actions have no default chord, as in Chromium. The collapse action is labelled
"Collapse Tab's Group", because the active tab is never in a collapsed group, so it can only
collapse.

### Collapsed chips

A collapsed chip shows the strongest program-status badge among its hidden tabs, in the order
error, blocked, done, working, and the bell only when no hidden tab has a badge. That differs from
the per-tab badge order (error, blocked, working, done) on purpose: behind a collapsed group a
finished job is news, while one still running is not. The chip has its own ranking, so the per-tab
order is unchanged.

### Chrome damage

The tab-bar sample stores the groups themselves and compares them on every drawn frame. It is
empty when a window has no groups, so the check costs a count comparison there. A group-change
counter bumped by every operation was rejected: a missed bump leaves a stale bar that no test
fails. The comparison costs about 32 instructions on a steady chrome frame, about 2% of
`damage_decision/stage_chrome_steady_frame`, and was accepted.

When the pointer leaves the window from chrome, the close button's hover must be drawn away. The
window tracks this as `PointerChrome` (`Away`, `Over`, `Gone`, `Settling`): a `Settling` frame
presents once more and requests a repaint, so the bar does not keep a stale hover.

### Hover reach

egui counts a widget as hovered while the pointer is within `style.interaction.interact_radius` of
it (5 pt by default). A hit test on the bare chrome rects therefore disagrees with what egui
draws: a slow move off the tab bar leaves the tab drawn hovered while the pointer already counts
as over the terminal, and the next event is suppressed, so the hover stays until an unrelated
repaint. The hover hit test grows every chrome rect (menu and tab bars, pane-divider sensors,
toasts) by that radius. It is one function, `PublishedFrameState::pointer_over_chrome`, read by
both the pointer-motion gate and the frame's damage decision, so the two cannot disagree. The
radius is published with the head rects every frame, for the gate, which runs outside a frame.
Setting the radius to 0 instead was rejected, because it changes hit testing for all chrome,
touch included.

The cost is a 5 pt band around the chrome, and around pane dividers and toasts, where pointer
motion now counts as chrome and forces a full present. Beyond the band, motion over the terminal
schedules nothing. A slow exit crosses the band, and the event that leaves it is the one that
presents the cleared bar.

### The bell on a tab

A background tab with an unseen bell keeps the fill and the text colour of its state. Its mark is
the bell icon, drawn in the text colour, and a thin underline in the warning colour along the
bottom edge of the tab, inside its rect, so the bar does not reflow. Under pills the underline is
inset by the corner radius. The group's colour line is below the tab, outside its frame, so the
two never touch (see "The group line and the collapsed count"). The underline is painted beneath
the tab's content, so the close button's round fill stays on top.

An earlier design tinted the fill toward the warning colour and drew the text in it. That failed
the 3:1 component floor in most bundled themes, and no tint weak enough to pass left a visible
signal (the warning-coloured icon fails 3:1 on the untinted fill in several light themes). The
text, the close button and the icon are therefore held to 3:1 on the real fill in every theme. The
underline is deliberately not held to 3:1: it is a supplementary colour cue, and the icon in the
text colour carries the meaning.

### Layout files

Each window gets `[[tab_groups]]` (`id`, `name`, `color`, `collapsed`) and each tab
`group = "<id>"`. Nested groups containing their tabs were rejected because they cannot express
interleaved grouped and ungrouped tabs. Repeating the group's fields on every tab was rejected
because the copies can disagree. A broken file is rejected by `validate()` rather than guessed at:
a duplicate id, a tab naming an unknown group, a split group or an empty group. Every new field
defaults and is skipped when empty, so old layouts load unchanged and a session without groups is
written byte for byte as before. A test pins that against the output of the build before groups
existed. Loading never puts the active tab inside a collapsed group.

### The pill tab bar (`Modern` only)

`Modern` draws pills (`freminal/src/gui/tab_geometry.rs`):

- tabs sit 4 pt apart with no dividers;
- an idle tab has no fill and a transparent 1 pt stroke, so no state change reflows the bar;
- a hovered tab gets the hover fill, and the active tab is a filled pill with 8 pt corners;
- the frame and panel margins are trimmed, which makes the tab row 27 pt instead of 35 (the bar
  is 31 pt once the group-line band below is added).

`Retro` keeps square tabs, dividers and its 37 pt tab row (41 pt with the band). Making pills a
separate option, or the look for both profiles, was rejected: the profile already is the style
switch.

Under `Modern` the close button shows only on the active tab, the tab under the pointer and a
dragged tab. The button is a 22 pt slot with a 22 x 24 pt hit rectangle, and its cross is two
stroked segments about the slot's centre, snapped to whole physical pixels. At rest the cross is a
muted glyph; under the pointer the colours invert: a circle in the tab's text colour with the cross
in the fill that was under it. That ruling came after the first hands-on
build, where the button on every pill looked out of place. An idle tab reserves the button's
space, so nothing moves when it appears. A press on that reserved space acts on the tab, because
a touch tap arrives and presses in one frame, before any hover. The button counts as a close
button only once it has been drawn in an earlier frame with no button down, so a press that began
before it appeared belongs to the tab.

Not building close buttons on idle tabs made the tab bar cheaper: the `tab_bar` benches fell
30–35% against the commit before groups. `tab_bar/groups/12` and `tab_bar/overflow_groups/40`
measure grouped windows.

### The group line and the collapsed count

The first design drew the group's colour line inside the tab frame. On the active tab that put it
on the accent fill, and the default red group colour on the blue fill has almost no contrast, so
the line was close to invisible exactly where it matters. The line now runs along the bar's
background below the frames (`group_line_segments` in `tab_geometry.rs`), and nothing about it
depends on the tab's fill, so hover and active states never change it.

- **Gap: 2 pt** (`GROUP_LINE_GAP`), with the line 2 pt thick and its ends rounded by half that. At
  1 pt, egui's anti-aliasing feathers each edge by about half a physical pixel into the gap, which
  leaves only about 0.25 px of pure bar colour at a 1.25 scale factor, so the line would still look
  as if it touched the active fill. 2 pt leaves about 1 px clear at 1.0 and 1.5 px at 1.25.
- **A constant 4 pt band** (`GROUP_LINE_BAND`) is reserved below the tab row under both profiles,
  whether or not the window has groups: the bar is 31 pt under `Modern` and 41 pt under `Retro`.
  A band that exists only while groups do was rejected: it saves 4 pt in a window without groups,
  but creating the first group or removing the last would move and reflow every pane. The terminal
  moves once, on upgrade. The band is reserved without a widget, so it senses nothing; it is inside
  the bar's panel, so the hover reach (see "Hover reach") grows from it and can only over-report.
- **One segment per run** of consecutive drawn members of a group, from the left edge of its chip
  (or first drawn tab) to the right edge of its last drawn tab, across the gaps between them, so a
  group reads as one line. Ungrouped tabs have none.
- **A collapsed chip has no line.** The chip is already filled with the group colour, and the line
  marks which tabs belong to a group.
- **A dragged tab** carries its own segment under it, never joined to its neighbours', which stay
  joined at their animated places. The segment is in the colour of the group the tab will land in,
  and absent when it will land outside every group, so it previews the drop. Preview and drop ask
  the same function (`TabManager::group_after_move`, over `membership_after_move`), so they cannot
  disagree. Showing the tab's current group was the first design; it showed a group the drop then
  took the tab out of. A dragged chip block carries one segment across the chip and its tabs.
- **Contrast.** A test holds the line's colour against the bar background at 3:1 for every bundled
  theme, group colour and profile. A failing combination is reported, not met by weakening the
  threshold. No combination failed.
- **Damage.** There is no new trigger and no new sampled state: the line is a function of what the
  tab-bar sample already holds and of the head rects, so any change to it is already a full chrome
  present.
- **The overflow menu is unchanged.** Its group header rows already carry a swatch of the group's
  colour, so it needs no line.

A collapsed chip's count was 11 pt beside a 13 pt name. It is now drawn at the name's size
(`CHIP_TEXT_SIZE`) in a rounded pill filled with the chip's text colour, with the digits in the
group colour: the name's own, already contrast-checked pair, swapped, so no new colour is
introduced. The pill is `CHIP_COUNT_PADDING` wider than the digits each side and at least as wide
as tall. The count is never cut; the name is cut first. The pill senses only hover, so a click on
the digits still toggles the chip. A test draws a collapsed chip live for every theme, group colour
and profile, reads back the painted pill and digit colours, checks the roles (so unswapping the
colours fails it) and holds both pairs to 3:1.

### Collapse, navigation and the strip (Task 180)

- **Collapse is unavailable when the group holds every tab.** Chromium opens a new tab; for a
  terminal that would spawn a shell nobody asked for. Close Group is disabled for the same reason.
- **`NextTab` and `PrevTab` skip collapsed groups; `SwitchToTab1`-`9` count every tab in strip
  order** and expand the group, so a tab's number never shifts when a group collapses. A bell or
  notification activation and the overflow menu expand the group too.
- **The strip's items are chips and tabs.** A chip has its own measured width (between 24 pt and
  the tab minimum); tabs share what is left. The shown run is still one contiguous sticky run
  holding the active item, and collapse takes effect before overflow because it is the main way to
  save room. The overflow menu lists every tab, groups as unclickable header rows with their tabs
  indented, then the ungrouped tabs.
- **`NewTab` stays ungrouped** and appends, as in Chromium; "New Tab in Group" appends at the end of
  its group, and a split never changes groups.
- **The group editor commits the name only on Enter, a click outside, or any action that closes
  it.** Escape restores the name it opened with, and a swatch applies at once without committing the
  typed name; otherwise Escape after a swatch click kept a half-typed name.
- **A new group takes the colour used least in the window**, ties to the earliest of red, green,
  yellow, blue, magenta, cyan, grey, orange.
- **Layouts:** there is no format version, so an older freminal reading a layout with groups drops
  them silently. A collapsed group holding the active tab loads expanded. Tab and group names have
  no length cap yet (`FUTURE_PLANS.md` B.75).
- **Drag and the bell:** a drag cancels when the frozen entries change. A chip drag is refused (the
  click still toggles) when an expanded group is not wholly in the shown run.

---

## Shared Consent Prompt (Task 133)

### One shell, one queue

Paste, broadcast and close confirmations were three separate dialogs that
could be on screen together, each with its own registration in
`ui_overlay_open` and its own key handling. They are now one shell in
`gui/consent/` and one per-window queue, which also carries the protocol
consent prompts. The window registers the queue once in
`ui_overlay_open`, and `DismissiblePresence` is keyed by the id of the prompt
being shown, so a change of prompt is a change of presence. Only the head of
the queue is drawn. A new confirmation is a new request variant, not a new
registration, which is the mistake the modal-input skill exists to prevent.

### Key policy is per variant

Escape cancels every prompt. The confirming chord differs: Ctrl+Enter for
close, Cmd/Ctrl+Enter for paste, plain Enter for broadcast. Protocol prompts
never allow on plain Enter: they can appear while the user is typing in another
pane, and a stray Enter must not grant access. They allow on Ctrl+Enter only.

A protocol prompt also starts disarmed. A program can replace the prompt under a
keypress or click, and a held key auto-repeats into whatever appears next, so
the Allow buttons are disabled and Ctrl+Enter is ignored until the prompt has
been on screen for half a second and neither Enter nor Escape is being held
over from before. Key auto-repeat is ignored for protocol prompts, so one held
key answers at most one. Deny stays available throughout, and Escape denies
even while disarmed (a first press only, never a repeat), because refusing is
always safe. The guard prompts keep their immediate, repeat-counting keys.

Every prompt, of any kind, ignores keys and clicks on the frame it first becomes
the head: a resolution, a force-close or an arriving close prompt can reveal it
mid-frame, and that frame's Enter was meant for the prompt before. A chord's
modifiers are read from its own key event, so Enter pressed bare and Ctrl
pressed afterwards in the same frame is not Ctrl+Enter.

### Close jumps the queue

Each guard has one slot: opening it again replaces its queued prompt where it
stands, as the old dialogs overwrote themselves. A close confirmation is placed in
front of any other prompt, because the user asked for it just now and it must
not wait behind a request from a program. Only a close prompt that is the one
being shown can be forced closed.

### Protocol requests

Protocol requests queue first in, first out. A request is queued in the window
that owns the pane, whichever tab is active, and the prompt names the tab and
pane by position, read when the prompt is drawn from wherever that pane is then (tabs close and move while a prompt waits). Their titles, which programs can set, appear on a separate
line labelled as the programs' claim, never inside the heading. An unfocused window asks the
OS for attention. A window that gets no frames keeps the request queued. A
request whose pane has closed is dropped unanswered, because the emulator that
asked is gone. A pane may have at most eight protocol prompts queued; a request
over that is denied on the spot and never queued, so a program cannot bury the
queue.

The decision is three-valued: allowed, allowed for the session, denied. Whether
"allow for this session" is offered is the request's choice, so the button
appears only when it can mean something. A request can be withdrawn by its
`ConsentId`, which removes a queued or shown prompt with no answer and no toast.
Three protocols exist, file transfer, clipboard and kitty graphics image files
(whose session button reads "Allow for this pane"); adding another is a
deliberate change to the type.

### The wire

Requests and withdrawals travel as window commands in the Report class, with
explicit `payload_bytes` arms so the byte budget counts what they carry. The
GUI holds only a `Weak` path back to the pane's input channel, so a queued
prompt never keeps a closed pane alive, and the decision goes to that pane's
channel alone. `ConsentId` is per emulator, so a prompt is keyed by pane and id
together. The emulator keeps the set of ids it awaits and ignores, with a
payload-free log, an answer for any other id. The handler's registry allocates
ids, never reuses them, caps pending requests at `MAX_PENDING_CONSENTS` (32), and
delivers each decision to its owning protocol exactly once.

A request the Report budget or the pane's prompt queue refused was never shown,
so it is not the user's Deny: it is answered at once as
`ConsentAnswer::NotAsked` (`ConsentNotAsked::ReportBudgetFull` or
`PromptQueueFull`), and the protocol reports it as busy (file transfer answers
`EBUSY`), not as a refusal. A withdrawal of an admitted, unanswered request skips
the Report cap, because a stale prompt must always be removable, but is still
counted; withdrawals are therefore bounded by admitted requests.

### Claimed text

Everything a program supplies (paths, a name, a title) is untrusted. It is
stripped of control and format characters (bidirectional controls, zero-width
characters, the byte-order mark) and capped at construction, with named caps and boundary
tests, and shown as the program's claim. Paths are capped in number with an
overflow count, and a send request carries no paths at all.

---

## Saved Modes and Extra Cursors (Tasks 141, 103)

The wire behaviour of both protocols is in `KITTY_PROTOCOL_REFERENCE.md` ("Miscellaneous
protocol extensions", "Multiple cursors"). This section records why they are built the way
they are.

### One save slot across three owners

Mode state is split between `TerminalModes`, handler fields and the `Buffer`, so XTSAVE and
XTRESTORE use one global slot on the handler (`SavedModes`) holding one `Mode` per
`SavedModeKey`. The bare and explicit-list forms share it. Keys exist per saved value, not
per DEC code: xterm codes that share one value (the mouse tracking level, the mouse
encoding, the alternate screen variants) must save and restore as one. A restore replays the
saved mode through the ordinary set/reset path, so the side effects of `?6`, `?3` and `?2048`
come from the existing code instead of a second per-mode restore that could drift from it.
Rejected: xterm's per-mode bit stack for `?2004`, and a slot per screen. A bare restore with
nothing saved falls back to the power-on defaults, while the list form restores each listed
mode's reset value; RIS and DECSTR clear the keys the bare form set.

### Extra cursors are protocol state

Extra cursors are not cursor state. They live in a dense, row-major shape grid sized to the
screen, allocated on the first set and freed when it empties, so a coordinate group is a
slice fill and a maximal request costs about as much as the same number of ED 2s. They reach
the GUI as `TerminalSnapshot::extra_cursors: Arc<ExtraCursors>`, cached on the extras
generation and on the identity of the resolved colour `Arc`, so an OSC 4 change rebuilds
indexed colours. The snapshot carries none while scrolled back, and is not gated on
DECTCEM.

The GUI draws extras in the cursor tail of the decoration vertices. Their damage is
BOUNDABLE-NOW: one rect per drawn run, only when the drawn extras changed, so a far,
unchanged extra never widens a blink's damage and the feature adds no `Full` trigger. The
zero-extras path stays byte-identical to the path before the feature, because an earlier
form of the check cost 14 % on the cursor-only damage benchmark. One function
(`extra_cursor_cell_look`) owns the cell colour table, shared by the frame builder and the
pixel harness.

---

## Kitty Text Sizing (Task 104)

The protocol rules, caps and differences from kitty are in `KITTY_PROTOCOL_REFERENCE.md`,
"Text sizing (OSC 66)". This section records the model behind them.

### Blocks are cells, not an overlay

Every cell a block covers carries `CellRole::Multicell(MulticellGeometry)`, and the cell
with `dx == 0` holds the text. Because blocks are cells, the alternate screen, RIS, DECSTR,
scrollback, compaction and reflow need no special case. The geometry packs scale, `w`, `n`,
`d`, `v`, `h`, `dx` and `dy` into 4 bytes, and its first byte is a `#[repr(u8)]` scale enum
whose spare values give `CellRole` its niche: `CellRole` stays 4 bytes and `Cell` 64.
Rejected: a `NonZeroU32` payload, whose single niche would have taken `Cell` to 72 bytes.
Compact rows without blocks are byte-identical to before; a row's geometry sits in an
optional boxed side vector.

### A row marker keeps the ordinary path free

Each row carries `RowBlocks { Absent, SingleRow, Tall }`, which only rises while the row
lives and is rebuilt from the geometry when a compact row is expanded. Every block-aware
path (erase, scroll, flatten, reflow, compaction) tests the marker first, and `Absent` rows
take the loop that existed before blocks, with the block paths out of line. Rule for future
work: a feature that must look at every cell is gated on a row-level marker. Ungated
per-cell checks measured +5–7 % on compaction and reflow and +1.9 % on flatten; gated, the
ordinary path stayed within noise.

### Block text has its own budget

Block text is interned under its own per-entry cap (`MAX_MULTICELL_TEXT_BYTES`, 4096) and
its own table budget (`MAX_MULTICELL_TABLE_BYTES`, 256 KiB), counted apart from the
ordinary cluster budget; without the split, 4096-byte entries would starve ordinary
clusters after a few hundred distinct texts. A text refused for want of room does not
discard the sequence: the block is placed with its size and geometry and U+FFFD as its text,
as a long cluster is (Task 193, "Exhausted block text"); only a text refused for itself, over
the per-entry cap, is discarded. The table first shipped append-only, because a correct sweep
had to see every holder (compressed scrollback, snapshots the GUI still holds) and was an
architectural change of its own; it is now reclaimed under "Cluster Table Reclamation
(Task 193)", and the budget is exhausted only by text still in use.

### Damage stays row-granular

`TerminalSnapshot::multicells` is `None` when there are no blocks; a shared empty `Arc`
cost 9.6 % on the idle frame. Row epochs compare each row's block spans, and format-tag runs
break at block edges, so every row of a block changes epoch together and row-granular damage
is exact. Blocks add no full-repaint trigger. `MulticellSpan` lives in `freminal-common` so
the GUI can name it without depending on `freminal-buffer`.

### Rendering in row slices

Each row of a block draws its own slice: glyphs are rasterised at the drawn size, shifted by
`-dy` cell heights and clipped to that row, generalising the DECDHL bottom-half technique so
a bounded rebuild of one row is correct. Blocks draw in a separate cold pass, because a
branch inside the ordinary glyph loop cost 3.2 % in instructions. Text wider than its block
is shrunk to fit rather than rasterised at full size, since a 4096-byte `w=1` text would
otherwise emit millions of instances; a slice is capped in instances and a base glyph keeps
at most `MAX_ATTACHED_GLYPHS` (8) marks. All scales render, not only integer ones.

Unscaled text keeps clipping at its cell. Overflow into the row above cannot be bounded by
row-epoch damage, so it was ruled out.

### The atlas has a layout epoch

Atlas growth, shelf eviction or a clear during a foreground build leaves earlier instances
with stale UVs. This predates blocks and could also hit ordinary text. The atlas carries a
`layout_epoch`, and the foreground build rebuilds at most twice more when it moved. The
final pass pins the layout: shelves it touched are not evicted and growth or clearing is
refused, so a glyph that cannot be placed is dropped and its row is rebuilt on a later frame
(see "Frames During Chunked Graphics Transfers" for how those rows are presented). Each pane
owns its atlas, so nothing outside one build can hold stale UVs.

### Placement work is bounded

Placing blocks has one `(W+1)(H+1)` pass budget per call, after which the remaining blocks
are discarded, and a block is discarded when a pass returns to a (row, column) it already
tried. Ordinary cluster insertion bounds forced wraps with a stall guard forgiven only
`height + 1` times per call; a reset on every wrap loops forever on a row that cannot
scroll. A crafted 4096-block wall went from 9.1 s to 18 ms.

### One margin rule

`Buffer::wrap_bounds_at` is the single wrap rule for text and blocks, following xterm: the
right margin applies unless the cursor is already right of it, in which case the line runs
to the screen edge, and a wrap lands on the left margin.

---

## Kitty File Transfer (Task 102)

The wire rules, caps, refusals and differences from kitty are in `KITTY_PROTOCOL_REFERENCE.md`,
"File transfer over TTY (OSC 5113)". This section records the structure behind them.

### Paced replies are never dropped

The ordinary reply queue is bounded and drops over budget, which is right for query replies
and wrong for file data and status: a lost `OK` or `CANCELED` hangs the client. A protocol
owner therefore runs a paced source that produces one framed body per step, and a pump emits
it only while the bytes in flight stay under `PACED_REPLY_IN_FLIGHT_BYTES` (a quarter of the
reply budget), which leaves room for DA1 and CPR. A chunk that does not fit is staged, not
dropped, and a pump yields after 1 MiB so parsing and input interleave. Every status reply,
not only data, goes through the owner's source. Retries run on their own arm of the PTY
consumer with a 1 ms to 100 ms backoff, separate from the compaction idle tick. Ordinary
replies may overtake paced chunks; order is kept per owner. Rejected: a worker thread per
session, which needs a new channel into the consumer.

Every paced producer yields on a work counter, not on bytes read or wall-clock time: delta
generation counts input plus strong-hashed bytes, each delta op costs at least a minimum
toward the copy bound, and silent failed requests yield after a fixed number of steps. A
crafted signature once froze the PTY thread; any new paced producer must state its work
unit.

### Bounded I/O on the PTY thread

File work runs on the PTY thread in bounded steps (at most one 4096-byte chunk per command,
64 KiB inflate steps), with no worker thread. The accepted cost is that a slow filesystem can
stall its own pane for one chunk. A long rsync copy enters `InputHold::Held`: the rest of the
output batch is deferred in order with its parser modes, PTY reads stop (which throttles the
child), keys, Ctrl-C, resize and focus still pass, and the paced retry advances the copy.

The output loop reads one `BatchAttention` field per output and runs the tmux queue and hold
check only when it is set, keeping plain text free of file-transfer cost; a per-output
`matches!` had cost about 1.2 % of the plain-text parse.

### Commit order makes the symlink rule structural

Nothing is written to a destination until the transfer finishes. Files go to a temporary
file beside the destination (mode `0600`) and are renamed in arrival order, so the last file
to one destination wins. Hard links come next, then symlinks, then metadata. Since symlinks
exist only from the commit on, no data is written after any link exists, so a symlink sent
earlier can never redirect a later write. Safe opens (no follow, regular file only, device
and inode identity) live in one module, `host_fs`, shared with graphics `t=f`, so the two
cannot diverge.

### Secrets in the config

The bypass password reaches the PTY thread on the pane's input channel at spawn and on every
config apply, survives RIS and DECSTR, has a redacting `Debug` and is never logged. Config and
layout parse errors show the parser's message with line and column, never the source line,
because that line can hold the password or a layout `env` secret; the password's own
deserialiser returns a fixed text. Redacting every quoted value was rejected: the quoted
value is what makes a typo findable, and the message is only shown locally. Saving creates
new config files `0600`, and tightens an existing file to `0600` only when the saved config
contains the password, on the open handle after an identity check and never through a
symlink. A failed mode change never fails the save; a file still readable by others is
warned about once, without its path. Always tightening was rejected because it would change
modes users set deliberately.

### Tests never need setuid

Tests also run inside the Nix build sandbox, whose seccomp filter refuses setuid and setgid
`chmod`. Tests therefore use modes without those bits, and the special-bit masks are tested
as pure functions. CI builds the Nix package so that this is exercised.

---

## Kitty Clipboard (OSC 5522) (Task 146)

The wire format, limits, consent rules and differences from kitty are in
`KITTY_PROTOCOL_REFERENCE.md`, "Clipboard (OSC 5522 and OSC 52)".

### Policy

Writes follow `allow_clipboard_write` with no prompt, evaluated when the write ends so a
write is never lost to a policy change mid-stream. Reads have their own key,
`[security] kitty_clipboard_read = "ask" | "off"` (default `ask`), separate from OSC 52's
boolean `allow_clipboard_read`: OSC 5522 never reads silently (only the type listing, a
session allow-list match and a paste-event password skip the prompt), and a boolean cannot
express "ask". The prompt names the tab and pane, never the program's `name`. OSC 5522
base64 is strict and canonical while OSC 52 stays lenient, deliberately.

The PTY thread assembles a write with a strict streaming decode, capped at 64 MiB, and hands
the GUI one content message, admitted outside the viewport byte budget, one per pane.

### MIME layer and backends

`freminal-clipboard` has a MIME API beside the unchanged text API, and each backend reports
`MimeSupport::{TextOnly, AnyMime}` truthfully; the protocol layer answers from that report
and a `TextOnly` backend fails a non-text write at once. The Wayland guest carries any type,
X11 uses its own `x11rb` selection owner (TARGETS, INCR) in place of arboard, macOS uses
`NSPasteboard` through a MIME-to-UTI map, and Windows uses `clipboard-win` with registered
formats; arboard remains only as the text fallback. None of these needed new `unsafe`, and
their crates are exact-pinned at versions already in the graph.

Names a program controls become permanent server or OS objects, so each has a
process-lifetime budget: 256 created X11 atoms and 256 registered Windows formats. A name
already known costs nothing.

On macOS, objc2's `generalPasteboard` panics when there is no pasteboard (under launchd) and
has no safe accessor, so arboard's constructor runs first as the check and a dedicated
pasteboard thread fetches it once; there is no `catch_unwind`. On Windows there is no startup
probe: the sequence number is 0 in a fresh session, and opening the clipboard also fails
under contention, so each operation reports its own failure instead.

### Paste events

DECRQM `?5522` is how a program detects OSC 5522 at all. With the mode set and the read
policy not `off`, every paste action (binding, menu, context menu, middle-click PRIMARY)
becomes a paste event: the pane gets no text, no paste guard and no bracketed-paste markers.
With the policy `off` a paste stays ordinary text, since the program could never read the
data. The one-time password is 16 random bytes, scoped to the location, single use, valid for
60 s, honoured only with a `name`, and consumed only by a read; a new paste event retires
older passwords for the same location, and turning the mode off drops them.

### Status replies and reads

All OSC 5522 statuses go through one paced queue per pane, so none is dropped or lands inside
a stream. Normally they wait for a running read reply or paste event to end; past 16 waiting
they take turns with the stream, and past 4,096 a status is dropped and counted. Dropping the
newest past 16 was rejected. A status may follow a later DA1 only while a stream runs or the
program has stopped reading replies; holding DA1 was rejected because it changes an existing
reply.

The session allow-list is per pane, stores a SHA-256 of the password plus the location,
compares in constant time, holds at most 64 entries, survives RIS and DECSTR and is never
persisted. The types of one read are fetched one at a time, because X11 allows four
concurrent reads and macOS queues 16, and parallel extras would fail and look absent. A type
that fails to read ends the whole read with `EBUSY`; an absent or unrepresentable type is
omitted.

### OSC 52

OSC 52 writes are carried out where the `WindowHandle` is, not through the egui context,
which cannot reach PRIMARY or the content API, and its parameters are raw bytes, because
digit-only payloads were once eaten by the numeric token parser.

---

## Program Status, Terminal Controls and the Layout Picker (Tasks 185–188, 201)

### Program status (OSC 7501)

The protocol rules are in `KITTY_PROTOCOL_REFERENCE.md`. OSC `9;4` progress is deliberately not
mapped onto the root record. A status change can raise a notification and a window-attention
hint, under these rules:

- The user is "looking" only at the keyboard-focused pane of a focused, non-minimised window;
  a visible split neighbour is not watched.
- Only a transition into `blocked` (a kind change counts), `done` or `error` fires; a repeat of
  the same state does not. A transition seen while looking is consumed and never fires later.
- One pane fires at most once per 10 seconds, shared by the notification and the hint; a
  transition dropped by the limit is not deferred. Several arriving in one look fire one
  notice, chosen blocked over error over done. Only a transition that would be shown (routed
  somewhere, or raising the hint) counts; any other is consumed without ranking or starting
  the window, so a silent `done` under the defaults cannot swallow a later `blocked` hint.
- Routing obeys `[notifications] enabled`; the attention hint does not, because it is the
  cheap signal for a user who turned notifications off.
- The check walks every pane of every tab in a pass that does not wait for a frame, because
  Wayland withholds frames from a window on another workspace and that is exactly where the
  user is not looking.
- The tab badge is chosen across all panes of the tab, ties to the active pane, because a
  blocked program in a split neighbour is the one that needs the user.
- Clicking a notification and withdrawing one when its record clears are not done: plain
  notifications are untracked, so there is no handle to act on.

Acknowledgement state lives on `ViewState`, because the
typing path has no `Pane`. Closing a dead background tab must not acknowledge or focus the
tab it reveals, and a no-op tab switch acknowledges nothing. Focus stays per tab: the active
pane of every tab is the one told it is focused.

Debug logs and the trace ring redact payloads by default: every OSC except the structural
colour and pointer numbers, and every DCS and APC, is recorded as its number and length only,
so a new handler is redacted until someone allowlists it. Printed text is a length too, because
a mode without OSC (VT52) turns a whole request, password included, into text. It is counted
rather than pushed and redacted afterwards, so the hot path does not write it into the ring;
only a byte that cuts a broken VT52 character short is pushed with it, then dropped and counted
in the same step. The OSC length cap is selected from the finished number; an unfinished number
past the cap is held as pending and re-checked at every terminator, because zero-padded numbers
otherwise escaped their caps.

### Graphics `t=s` opens

`/dev/shm` is world-writable, so a FIFO planted there made a shared-memory open block the PTY
thread, and a FIFO the user owned was unlinked. The open is non-blocking, no-follow and
no-controlling-tty, and requires a regular file before reading or unlinking. macOS and
FreeBSD keep shared-memory names in a kernel table, so there is no FIFO to block on, and they
open with `O_RDONLY` only (FreeBSD rejects `O_NONBLOCK`). FreeBSD still requires a regular
file; macOS skips that check because `pshm_stat` reports no file type. On OpenBSD `t=s` is
refused.
DragonFly creates intermediate directories on `ENOENT`; refusing that was declined because it
would break the spec's `app-group-id/name` form.

### OSC 9 and DECST8C

ConEmu sub-command bodies (`1` to `12`, no leading zero, then `;` or the end) are never shown
as notifications. `9;4` is progress when valid and discarded when malformed, and `9;9;<path>`
reports the working directory through the OSC 7 sink with the same trust rules; a rejected
path clears the directory, as OSC 7 does. DECST8C follows VT510 and kitty: only
`CSI ? 5 W` with exactly one parameter resets tab stops. xterm also accepts an empty or `0`
parameter and ignores extra ones; freminal deliberately does not.

### Layout picker

The layout picker is a floating overlay drawn in `update()`, so a hidden menu bar does not
affect it. It loads into the window it was opened in, through the same load function as the
menu (which asks first when a command is running there; see "Close guard"), lists the cached
discovered layouts, and yields to any open dialog, search bar or history palette. The layouts directory is injected into the GUI so
tests never touch the real one.

### Program-status attention: how transitions are found (Task 201)

kitty's page shows status only in the tab bar; every notification choice here is freminal's. The
spec's two SHOULD rules for anything shown outside the grid, say which terminal it came from and
rate-limit it, are what the limit and the "In tab N, pane M" line satisfy. Program text is
shown only after `sanitize_for_display`, 200 characters at a grapheme boundary, location line
last.

- **Detection needs no snapshot change.** Each record carries `updated`, a per-terminal clock
  strictly larger for every later report, a repeat included. A per-pane watch remembers each
  record's last state class and the `Arc` it last looked at, so a steady frame costs one
  pointer comparison per pane. Records are matched by index first (they keep their order) and
  by search only on a mismatch, carrying the found offset forward: a full collection evicts its
  oldest record per new id, so a flood shifts the whole list every frame and a plain search was
  quadratic.
- **Several transitions in one look fire one notice**, ranked blocked, error, done, then newest
  `updated`; the rest are dropped, never replayed. A dropped one still shows on the badge.
- **The drain runs in the frameless pass too.** Wayland sends no frames to a window on another
  workspace, which is the main case.
- **A refresh-then-read order is enforced by type.** `refresh_program_status` loads each pane's
  snapshot once per frame and stores the records in the watch; it returns `ProgramStatusLook`,
  a token that cannot be cloned, copied, defaulted or stored. Every badge reader and the drain
  require it and read the watch, never the snapshot. Without it the all-panes badge (ruled
  necessary) cost +17% on steady chrome staging from a second load per pane; with it chrome
  staging is below its old cost. The option of letting the badge reload was rejected as a
  hidden second source of truth. A publish after the refresh is read next frame, which that
  publish wakes.
- **Icons by kind**: `question` a question mark, `permission` a shield (the bundled font covers
  it), `auth` the padlock, not the echo-off key (that would duplicate the password badge), no
  kind the hand. The tab badge and tooltip describe the most urgent record over all panes;
  acknowledgement stays per active pane, so a split neighbour's `done` shows until that pane is
  focused.
- **The attention hint must be cleared by hand on X11.** winit's request persists there until
  `Reset`; nothing ever sent one, so BEL and consent hints stuck after focus. Every focus gain
  sends `Reset`; on Windows it stops the flash, and on macOS and Wayland it does nothing, so
  docs must not claim a cancel there. The focus tracker is its own `WindowFocus` stepped by
  both the frame and the frameless pass, because a frameless request can see the window
  unfocused without the frame's chrome baseline recording the loss. A focused but minimised
  window can gain focus and request in one frame; reset goes first so the request stands.
- **Delivery is not confirmed, and the rate window does not wait for it.** The plain sink is
  fire-and-forget (daemon failures never come back). "Shown" means routed somewhere or
  raising the hint. Real delivery tracking needs the reply channel that click and withdrawal
  need (Task 310); revisit there. A busy toast stack observes nothing, so
  transitions wait for the next pass instead of losing the system leg.
- **Bench seams take the sink from the caller** (`SystemSinkFactory`). The null sink exists
  outside `test-utils` only on Linux and the BSDs, so a seam that named it broke the release
  library on macOS and Windows while `--all-targets` clippy hid it; gating the seam would have
  dropped the bench IDs there, widening the sink would add a production null sink to platforms
  that always have a destination.
- Left as is on purpose: `NotificationKind` already holds GUI-derived kinds, so splitting them
  off would rewrite about 50 arms for nothing. Wrapping tricks that make a 200-character `msg`
  look like the location line, and stacked combining marks, are Task 311.

---

## Pane Close and Child Hang-Up (Task 197)

Closing a pane, tab or window must never run a half-typed line. The writer used to write a
newline and `VEOF` when dropped, which submitted whatever was typed; that is gone. Closing the
master does not hang up the terminal, because the reader thread holds a cloned master in
`read()`. So on close the writer thread sends `SIGHUP` then `SIGCONT` to the terminal's
foreground process group (when it is not the child's own) and to the child, at once, because
a leader such as `su` blocks `SIGHUP` and never exits. (Task 199 changed the order: the line is
now hung up first and the signals follow; see "Wakeable PTY Reader and a Real Hangup".) After a 5 s
grace period a child still running gets `SIGKILL`. A child already reaped, or whose output reached
EOF, is never signalled. Rejected: keeping the write, and removing it without signalling, which
would leave the shell and its reader alive forever. Among peers, Alacritty and xterm do not escalate
to `SIGKILL`; WezTerm does after about 200 ms.

The child watcher waits for the exit without reaping: with `waitid(WEXITED | WNOWAIT)` on Linux,
Android and FreeBSD, and with a kqueue `EVFILT_PROC` / `NOTE_EXIT` watch on macOS (nix's `event`
feature). It then reaps and records under the same lock the hang-up signals under, so a
signalled pid is running or a zombie and cannot have been reused. XNU refuses to attach
`EVFILT_PROC` to a process that has exited (a zombie) and answers `ESRCH`, which the code reads
as "already exited": only the watcher reaps, so the child is still a zombie. The wait's
correctness rests on that answer. Were the registration to succeed and never fire for a zombie,
the watcher would never report the exit: the pane would neither close nor hold, and the child
would stay a zombie. A macOS test covers a child that exited before the wait. A real `NOTE_EXIT`
is accepted as well. The other BSDs, which have neither, keep reaping first. Kqueue is not used
there because freminal has no CI on them (ruling R199.3). A child freminal hung up is logged at
`debug` and other exits at `info`, using the exit status's own description, because
portable-pty's raw status reports signal deaths as exit code 1.

## Wakeable PTY Reader and a Real Hangup (Task 199)

Task 197's signals did not reach a process that ignores `SIGHUP` and is not the foreground
group (a job that ignores `SIGHUP` with `trap '' HUP` or `disown -h` and still has the terminal
open). It kept a working terminal, and the pane's reader thread stayed blocked in `read()` on
its copy of the master. On Unix the reader now waits with
`filedescriptor::poll`, with no timeout, on its master copy and on a self-pipe. On close the
writer thread drops the pipe's write end, which wakes the reader without writing a byte, and
waits until the reader has dropped its master copy. Then it drops the master. That is normally
the last close. POSIX requires only that the last close of a pseudo-terminal master sends
`SIGHUP` to the controlling process; Linux and macOS also apply the modem-disconnect rules, so
reads return end of file and writes fail with `EIO`. A child being forked at that moment
(another pane spawning) holds a copy of every descriptor until it execs, so the hangup can come
that much later. That is harmless: the signals below do not depend on it. The reader and its
wake half share one owner, which drops the reader first, so on every way the thread can end the
descriptor copy is gone before the writer's wait returns.

Only then do Task 197's signals go out, and all of them are kept (R199.1). The kernel signals
the session leader on the close, and the terminal's old foreground group once the leader exits;
freminal repeats the signals. A leader that blocks `SIGHUP` (`su`) still needs freminal's
foreground-group signal. The kernels differ at the leader's exit: Linux sends the old foreground
group `SIGHUP` and `SIGCONT` (`disassociate_ctty`), but macOS sends it only `SIGHUP`
(`proc_exit` in XNU), and `SIGCONT` reaches only an orphaned group with a stopped member
(`orphanpg`). A stopped foreground group that is not orphaned would therefore stay stopped if
freminal skipped its signals once the leader was reaped. So the foreground group gets `SIGHUP`
then `SIGCONT` whether or not the child is reaped, and only the signals aimed at the child's pid
(including `SIGKILL`) are skipped after a reap, because a reap frees that pid. A group id cannot
be handed out as a new pid while the group has members (XNU's `forkproc` checks
`pghash_exists_locked`; Linux keeps the group's `struct pid`), and the child's pid does not pin
the group's id, so signalling the group after a reap carries the exposure the group signal
always had. `SIGKILL` reaches only freminal's own child.
Before the hang-up the teardown marks the child as hung up, so an exit during the close is
logged as one freminal caused. Signalling after the hangup means a child that writes in its
`SIGHUP` handler gets `EIO` instead of blocking. That is why the reader no longer drains output
after a close until the child is reaped: once the consumer stops receiving, it discards output
until it is woken.

The wake is a pipe from the vendored `filedescriptor` crate (R199.2). It works on Linux, macOS
and the BSDs with no new `unsafe`. `eventfd` is Linux and FreeBSD only, and a signal sent to
interrupt `read()` needs a handler and is racy. `filedescriptor::poll` uses `select(2)` on
macOS, where `poll(2)` does not support devices. If the wait fails (on macOS, `filedescriptor`
rejects a descriptor at or above `FD_SETSIZE` before it calls `select`), that pane's reader goes
back to blocking reads and the drain until the child is reaped. It reports this, so the writer
does not wait for it. A failed wait is not a failed spawn. Windows is unchanged, because closing
the pseudoconsole ends its processes.

The consumer thread sets `reader_shutdown` before every expected end of the read channel. That
covers the close, a child that exits under either exit policy, and a held pane (R199.4). So a
background job still writing after its child exits is discarded without an error log and does
not block, until the pane closes and the line is hung up. The wait costs about 0.5 µs per read
of up to 4 KiB (`pipe_io/poll_read_4x4k`).

### Rejected wakes, kept signals and the macOS reap

- **Rejected for the wake:** `eventfd` (Linux, Android, FreeBSD only, so the pipe is needed on
  macOS anyway), interrupting `read()` with a signal (needs a handler, racy, process-wide), and a
  kqueue `EVFILT_READ` on macOS (kqueue does not support terminal devices; libuv also falls back
  to `select`). The write end is dropped, not written, so a writer thread that unwinds still wakes
  the reader. If both descriptors are ready the wake wins: the pane is closed and its output is
  discarded.
- **Signals stay (R199.1).** Dropping `SIGKILL` (as Alacritty and xterm) would leave a child that
  ignores `SIGHUP` and never touches the terminal alive after its pane closed; dropping all of
  them breaks the `su` case, where the leader blocks `SIGHUP`.
- **macOS reaps late (197's gap).** nix offers `waitid` with `WNOWAIT` only on Linux, Android and
  FreeBSD, so on macOS the watcher waits with a kqueue `EVFILT_PROC`/`NOTE_EXIT` registration
  (nix's `event` feature) and reaps under the teardown lock, so a pane closing then cannot signal
  a freed pid. Registration on a zombie answers `ESRCH`, which counts as exited; correctness rests
  on XNU refusing to attach to an exited process, never delivering `NOTE_EXIT` at once. kqueue is
  macOS only (R199.3): the other BSDs keep reap-first, since nothing would compile that code.
- **Test scripts and stdio.** A shell `printf` writes through stdio. Apple's libc keeps bytes it
  failed to flush, glibc drops them, so a hung-up job's failed terminal write reappeared in its
  next report on macOS. Real-PTY test scripts run each terminal write in a subshell. busybox ash
  installs handlers without `SA_RESTART`, so a `SIGCHLD` can fail a trap's FIFO `open()`: open the
  FIFO before arming.

---

## A Scrolled-Back View Keeps Its Place (Task 215)

Output used to return a scrolled-back view to the bottom, so a shell's prompt redraw after a resize
undid the resize's translation at once. The maintainer ruled (R215.1) that output, including that
redraw, does not move a scrolled-back view. Row identity rules are in the `freminal-row-addressing`
skill.

- **The PTY thread keeps owning the offset.** The GUI's `ViewState::scroll_offset` still mirrors
  the snapshot. Around each `handle_incoming_data` on a scrolled-back primary screen the row at the
  top of the view is noted by `RowNumber` with the reflow generation, and the offset is recomputed
  from it afterwards: the resize path's own machinery (`scrolled_view_top_row`,
  `scroll_offset_for_top_row`), shared by both paths. A view at the bottom keeps following output at
  the cost of one branch.
- **Where the row cannot be kept.** An evicted top row leaves the view at the oldest row retained,
  and the history moves under it (kitty caps its scroll position at the history size; xterm's
  Scroll Lock stops holding past `saveLines`). Entering or leaving the alternate screen, ED 3, RIS
  (and Reset Terminal) and Clear Scrollback return to the bottom, as in kitty, even when output
  follows in the same read. Row numbers alone cannot tell that apart from eviction (the noted row
  falls below `row_base` either way), so the buffer keeps a `HistoryEpoch` that advances when the
  history is erased or swapped away (never on eviction, scrolling or reflow); a noted view or a
  queued request from another epoch goes to the bottom. A fold extension of the flatten window is
  kept while the view stays back and dropped with it.
- **GUI requests name a row.** With output no longer resetting the view, a request sent as a
  distance from the bottom landed rows away whenever output arrived before the PTY thread applied
  it; during a flood the view could not be scrolled back at all. `InputEvent::ScrollView` carries
  `ScrollTarget::LiveBottom` or `TopRow { row, numbered_in, history }`, built from the snapshot the
  request was computed from and followed through the reflow log on arrival.
- **Typing returns to the bottom (R215.9).** A `Key` (a press or repeat of a typing key, pastes,
  dropped paths, history inserts, broadcast copies) returns the view before its bytes are written,
  so the echo lands at the bottom; this keeps what the echo used to do, so there is no option. A
  paste sent as a kitty paste event (`GuiReply::KittyPasteEvent`) returns it too. Key releases and
  modifier or lock keys on their own, which the kitty keyboard protocol can report as bytes, travel
  as `InputEvent::KeyReport` and keep the view, as kitty's press-only, non-modifier rule does
  (kitty counts Caps Lock, Scroll Lock and Num Lock as modifiers); kitty does not return on a
  paste. Mouse reports and the alternate screen's wheel-to-arrow bytes travel as
  `InputEvent::PointerInput`; they, focus reports, the other GUI replies and consent answers keep
  the view. The PTY thread classifies every `InputEvent` and every `GuiReply` kind without a
  wildcard, and a typed key that moved the view republishes the snapshot (with the echo off nothing
  else would).
- **Nothing marks new output while scrolled back (R215.10).** The scrollbar is shown while scrolled
  back, and its thumb moves as the history grows. A held view during output produces no pane
  damage (the merge cache is keyed by the window's first `RowNumber` and row epochs carry over), so
  the thumb, painted outside per-pane damage, adds its own damage when it moves: its old and new
  rects, converted to framebuffer pixels as the gutter and progress-bar damage are, merged into the
  pane's region (a full present only when a rect does not convert). The thumb appearing, vanishing
  or changing hover alpha still presents everything (`FUTURE_PLANS.md` B.61).
- **The emulator re-flattens a window that slid.** At capacity, a view held at the oldest row keeps
  the same offset while eviction moves its rows; the snapshot cache, keyed on the offset, would
  have reused the old text. `build_snapshot` also compares the window's first `RowNumber` with the
  previous snapshot's and drops the cache when it moved (one compare at the live bottom).
- **Held output keeps the view too.** Output held behind a consent prompt or a partly applied
  file-transfer packet is applied later by the pump, a consent's expiry or the program's end; each
  of those paths notes and restores the view exactly as `handle_incoming_data` does, through one
  shared pair of helpers.

---

## Abandoned Dependencies and Vendored Crates (Task 198)

The vendoring rule, the registration points and the per-crate change logs are in the
`freminal-vendored-crates` skill and each crate's `vendored.md`.

### `dirs` replaces `directories`

`directories` is archived upstream. `dirs` 7 computes every path with the same `dirs-sys`
expression, so no path changed. `freminal-common`'s `BaseDirs` keeps the old all-or-nothing
answer: it is `None` without a home directory (Unix) or without the profile, roaming and
local folders (Windows), because callers rely on one "cannot be determined" answer rather
than per-directory gaps. That gate has no test, accepted: Linux falls back to the passwd entry
when `HOME` is unset, and a Windows known folder cannot be removed in a test. If `dirs` ever
stops using the same `dirs-sys` functions, the path-pinning tests must be re-checked.

### `windows-sys`, not `winapi`

`winapi` has had no release activity for years, so freminal's own Windows FFI, including the
vendored `filedescriptor` (which replaced the crates.io 0.8.3 that depends on `winapi`), uses
`windows-sys`, one version, declared once as a workspace dependency. `winapi` still reaches
the lockfile through `sysinfo` and some dev and build dependencies; that is outside freminal's
control and accepted.

### Windows process launch

The vendored launcher mirrors `CreateProcessW` and `SearchPathW`: a name that already ends in a
`PATHEXT` extension is tried only as written; otherwise the extensions are tried first and the
bare name last. The child's `PATH` is the launching process's `PATH` followed by registry
entries not already present (compared case-insensitively), joined the way `std::env::join_paths`
does. Upstream tried an extension before an exact `tool.exe` and split `PATH` on every `;`;
both could start the wrong program.

### Exec failures are reported

The Unix launcher marks inherited descriptors close-on-exec instead of closing them, which
keeps the standard library's exec-error pipe alive, so a failed exec (for example a missing
interpreter) makes the spawn return an error instead of a pane that dies at once. See "Spawn
Failure Reporting" for how it is shown.

---

## Frames During Chunked Graphics Transfers (Tasks 204, 205)

The limits, cooldown and reply timing are in `KITTY_PROTOCOL_REFERENCE.md`, "Frames during a
chunked transfer".

A program that re-sends a stored image id as a chunked transfer has the old image deleted at
the first chunk (spec-correct, and what kitty does), so a frame drawn before the last chunk
flickers. While a replacing transfer is receiving, the PTY thread marks snapshots `skip_draw`.
This reuses the `?2026` path rather than a parallel one: the snapshot is still published, the
GUI stays a pure reader, and the deferred scroll edge, cursor baselines and damage already
handle `skip_draw`. The hold changes no protocol state and no reply.

The synchronized-update timeout is deliberately not shared, because its expiry resets
`?2026`, which DECRQM reports, and the graphics hold must change nothing a program can see.
The hold limit is a separate constant derived from the same 200 ms, so freminal has one
figure for "the longest a program may keep the screen from updating". The 50 ms cooldown
exists because, with a single drawn snapshot between runs, the next transfer's first chunk
replaced it before the GUI loaded it and the screen stayed frozen.

The hold is per pane (maintainer ruling): every tab, split and window has its own emulator
and snapshot, so a program sending back-to-back replacing transfers can only keep its own
pane on an old frame, which it can already do with `?2026`. A cooldown after every run was
rejected because it brings the flicker back. Delaying the old image's deletion to the final
chunk was rejected as a protocol-timing change. A held frame during a drag-resize repaints the
previous render state at the new size, as inside `?2026`; the maintainer checked it on a
release binary and found nothing beyond what `?2026` programs already show.

### Merging damage passes

`FrameDamage::Partial` with no rectangles means "present everything". Merged with another
pass's rectangles it would shrink the frame to those rectangles, so an empty `Partial` merges
as `Full` against anything, and the merged damage states the fallback outright.

### Rows left out by the atlas

When a build settles with rows left out because the glyph atlas was full, the rows are
remembered by stable identity (a logical row, or a command-block fold), translated through
the reflow log, and a later build that draws one adds its screen rows to that build's bounded
damage. This is not a full or pane-wide repaint, and a settled shortfall requests no frame,
so an idle screen does not rebuild. If the reflow log no longer reaches back to the settling
build, the rows are forgotten and presented when they next change (maintainer ruling); a
pane-wide fallback was rejected.

---

## Spawn Failure Reporting (Task 206)

A spawn failure carries the program kind (`Shell` or `Command`), the program name and the
reason. The name is `argv[0]` as given, never taken from the environment. The reason is, in
order: an `io::Error` anywhere in the vendored launcher's error chain, then on Unix a probe of
the path that mirrors the launcher's search and never prints `PATH`, then the first line of
the launcher's message. An error either prints its source or returns it from `source()`,
never both; callers show or log the chain with `{e:#}`. The GUI words the fatal panel, the
toasts and the layout "Failed to start session" panel from the typed failure: "shell" or
"command", or "terminal" when the failure was not starting the program, and never "shell" for
a command. The spawn path is not fuzzed, because the program comes from the command line,
config or a layout, never from terminal output.

## SGR Decoration Completion (Task 200)

The user-facing geometry is on the concept page `docs/vt/concepts/sgr-decorations.md`; the
per-code entries are under `docs/vt/sequences/sgr/`. This section records the decisions behind
them. ECMA-48 8.3.117 settles the semantics of 51-55 and 60-65 and says nothing about drawing;
73-75 are mintty extensions, taken from its documentation only (its source is GPLv3, so clean
room). SGR 50 stays a no-op: freminal is monospace and does not implement SGR 26. The mintty
private forms `CSI ? 4 m` and `CSI ? 5 m` are not implemented, because `CSI ? Ps m` is xterm's
XTQMODKEYS.

### Storage: one packed 3-byte word

`FormatTag`'s `font_weight`, `font_decorations` and `blink` became one `TextAttributes`
(`[u8; 3]`, align 1): bits 0-15 hold `FontDecorationFlags` (now `u16`), bit 16 the weight, bits
17-18 the blink state, 19 concealment (SGR 8), 20-23 spare. Measured in a scratch copy before the change: widening only
the flags to `u16` took `FormatTag` from 40 to 48 bytes and `Cell` from 64 to 72, which a cell
that is stored by the million cannot pay; folding the blink state into a `u16` was 16 of 16 bits
and did not fit once the ideogram parts compose. The packed word keeps `FormatTag` 40, `Cell`
64 and `Row` 128, asserted by tests. Accessors are plain bit operations, with hand-written
`PartialEq` and `Hash`; two derived forms (`FormatTag::default` out of line, a derived `[u8; 3]`
compare in `CompactRow::from_row`) cost 4 % in callgrind and were replaced. The compact-row
encoding gains one byte per format run in memory only.

### Semantics

- **Framed and encircled share one state**; the last of 51 and 52 wins and 54 clears it.
- **Ideogram attributes are three independent parts**: under (60/61), over (62/63) and stress
  (64). Within a part the last code wins and 65 clears all three. They are separate from SGR 4,
  SGR 53 and the other decorations, which is why 53 with 62 draws one overline.
- **73 and 74 are independent flags** (mintty), 75 clears both, and both set draws half-size
  characters vertically centred. WezTerm keeps a single vertical-align state; the independent
  form is the one that can express mintty's documented "small characters at normal position".
- **Colour:** SGR 58 colours only SGR 4 and 21; every new decoration uses the effective
  foreground, so reverse video and faint treat them like text (a block cursor covers them, as it
  covers an underline).

### Geometry

- **Overline** is a font-stroke line at the top of the cell box; double overline mirrors double
  underline. The **ideogram lines** are drawn as single underline, double underline, overline and
  double overline; there are no side lines because freminal writes horizontally only.
- **Frame:** one rectangle per run of framed cells, with each side edge decided from the
  neighbouring cell rather than from the run, so splitting the same row into runs differently
  draws the same pixels (pinned by a test). **Circle:** an ellipse inscribed in each character's
  cells, wide for a wide character, built from per-pixel-row spans merged into quads and mirrored
  in whole pixels. **Stress mark:** one dot centred above each character, round,
  diameter `max(2 * stroke, 2)`, at most a quarter of the box high and never wider than it is
  high or than the character, a square under 3 px, one pixel below any overline (single or double) and otherwise one stroke below the box
  top. **Over a ligature** both the circle and the dot are per character, each over that
  character's own cells (Task 200 ruling R200.14): `ShapedGlyph` carries a one-byte
  `GlyphCharacters` record of its characters' widths, in padding the glyph already had (40 bytes
  before and after). It tracks the first seven characters of a ligature; a wide character after
  the seventh would be drawn one column wide, which no font ligature reaches.
- **Superscript and subscript** are half size, top- or bottom-aligned and left-aligned in the
  cell (kitty's text-sizing default `h=0`, so a superscript sits against the character before
  it). Decorations keep the cell's metrics.
- **Inside a text-sizing block** the block's own scale wins and 73/74 are ignored. A frame is one
  rectangle around the block's whole box, a circle one ellipse per character and a stress mark
  one dot per character inside the top of the block (on its top row), all at the block's size; underline, overline,
  strikethrough and the ideogram lines stay per row. Drawing them per row had put a line through
  the middle of a framed block and a ring on every row. A block split across faces is still
  marked whole, and one-row blocks on DECDWL/DECDHL rows follow the row's scale and clip.

### Superscript and subscript are a cold path

Superscript and subscript reuse the fractional-scale text-sizing drawing: each glyph is placed
as a one-row `n=1:d=2` block in its own cells, so ordinary, fallback, colour and procedural
glyphs share one geometry and the glyph key carries the half size, which keeps sizes from mixing
in the atlas. The ordinary run loop pays one mask test per run and routes a scaled run to an
out-of-line function; decoration drawing is the same, with a single `has_line_decorations` mask
admitting overline, ideogram lines, framing and stress before any helper runs. An earlier cut
without the mask cost +4.3 % on the decorated bench. Rule for future work: a decoration that
must look at every run is admitted by one mask test and drawn out of line, so the undecorated
path is unchanged.

### Reporting

DECRQSS reports 51/52/53/60-64/73/74 and blink (5/6, which it omitted), in an order that a
replay into a fresh handler reproduces. `res/freminal.ti` declares tmux's `Smol=\E[53m` with a
matching XTGETTCAP arm, tied by the table-of-truth test.

### Measurement

- **Gating:** callgrind against the previous subtask's commit, summing only the timed
  `Bencher::iter*` frames. Instance-geometry tests pin the exact quads; gl-pixel tests
  (`decoration_pixel_tests`) pin where the ink lands, at 99 % opacity because the harness draws
  opaque frames with blending off, unlike production.
- **Why the decorated bench warms its buffers.** The first measurement of the packed storage
  showed +2.98 % on `instanced_bg_decorated`, all in `_int_malloc` and `memcpy`. The bench built
  its vectors inside `bench_function`, so the one iteration of a `--test` pass grew them from
  empty and the cost depended on glibc heap state; the reserve call counts were identical in both
  builds. Production builds into the renderer's persistent buffers, which keep their capacity
  between frames. Both `instanced_bg` groups now grow the buffers in one untimed build before
  timing, and the timed region was then 5,439,290 Ir on both builds. A one-iteration allocation
  difference is not a regression in the code under test.

### Fuzzing

The `sgr_attributes` target feeds each input byte as one SGR step through the real handler and
compares an independent per-field model (`test_support::sgr_model`) after every step, field by
field and as a whole packed word, so a code that bled into another field is caught. Written
cells must survive eviction, idle compaction and compression, and the compact-row encoding;
every eighth step a DECRQSS report is replayed into a fresh handler and must reproduce the
attributes and colours. Neither byte-stream target could assert per-field state, which is why
this one is direct. The same model drives `tests/sgr_packed_word.rs` in the normal test run.

---

## Cluster Table Reclamation (Task 193)

The per-pane cluster table holds the text of grapheme clusters longer than a cell stores inline,
and of text sizing (OSC 66) block text. It first shipped append-only, so a long session (a clock
redrawn with OSC 66, many distinct long clusters) ran out of room: new clusters became U+FFFD and
new blocks were dropped. Entries no row holds are now freed. What the budgets mean when they are
genuinely full of live text changed for blocks only: see "Exhausted block text" below.

### Exhausted block text keeps the block and draws U+FFFD

When live content holds the whole block-text budget, a new text-sizing block with an explicit
width keeps its size and geometry (scale, width, rows and columns, alignment) and draws U+FFFD as
its text, the fallback a long grapheme cluster already got. The maintainer chose this over
discarding the block because the layout a program asked for survives, the cursor moves as it
would for a stored block, and clusters and blocks stop failing differently.

- The table says why it refused (`MulticellRefusal`): `Room` (the budget or entry cap has no room;
  the pressure counters already record exactly these) or `Text` (empty, or over the 4096-byte
  per-entry cap). Only `Room` falls back; `Text` still discards, as do C1 controls and invalid
  UTF-8 (refused before the table) and geometric refusals (a block taller than its region, a
  scaled block on a DECDWL/DECDHL row).
- The substitute is an inline `Utf8` U+FFFD, so it needs no table room and goes through the same
  shaping path as any block text. Because it is stored in the cell, it is permanent: freeing room
  later does not bring the original text back, and only blocks drawn after room is free keep
  their text. `TChar::from_block_text` is the placement path's entry point;
  `from_multicell_text` keeps returning `None` for any refusal, which the code that drops
  characters joined onto an existing block relies on (it keeps the block's old text).
- `multicell_ops` cannot hold 256 KiB of live block text on its small screen, so the room
  fallback is covered by a unit test in the target's refused-block module and the oracle's
  "nothing drawn" premise simply sees a drawn block.

### Raw ids are never reissued; slots are

- `ClusterId` is 3 width bits, 13 generation bits and 16 index bits. The entry cap is 65,536, so
  every index fits. Freeing a slot bumps its generation, so a reused slot issues an id no holder
  has seen. A slot whose generation is used up is retired and never reused (after 8,191 reuses; a
  table needs about 5 × 10⁸ reuses before the entry cap could bind again). A stale id resolves to
  nothing (U+FFFD in a cell), never to another entry's text.
- The danger is not a view reading a freed entry: views are copy-on-write, so a published
  snapshot keeps resolving its own cells whatever the table does later. The danger is **raw-id
  equality across time**. Row epochs compare `TChar` by raw id, the snapshot flatten caches
  (`previous_visible_snap`, `merge_cache`, the per-row cache entries) keep ids across snapshots,
  and the GUI's `last_rendered_visible` is compared with each new snapshot, a hidden pane
  keeping it for hours. A reused raw id would compare equal to an older holder's and hide a
  change. With ids never reissued, every one of those comparisons stays exact, so none of those
  caches is a root and none needs invalidating.
- _Rejected: a snapshot epoch_, with a GUI acknowledgement like the reflow one, holding freed
  slots in quarantine until every pane acknowledged. A hidden pane or a withheld frame stalls
  it, and it adds an input event and GUI state. _Also rejected: quarantine on view liveness_
  (a `Weak` of the slots), because `last_rendered_visible` carries no view. The GUI needed no
  change.
- No index is lost to the layout: both intern paths refuse once the slot count reaches 65,536,
  so the largest index ever issued is 65,535. Raw ids never leave the process: the only
  serialisation is a compact row's byte form, held in memory in compressed scrollback blocks
  and read by fuzz targets, never in a recording, a layout or the site-data bundle.

### The sweep and its triggers

- A sweep runs on the PTY thread in one call, so no cell copy can move an id out of the scanned
  region. It marks every id its roots hold in a 65,536-bit set, then frees each occupied slot
  whose slot index is unmarked: the dedup entry goes, the bytes return to the budget they were
  counted against (cluster or block text), the generation is bumped and the slot joins a FIFO
  free list. Interning takes a free slot before it appends one, so the cost is on the intern
  path only, never per cell. Marking is by slot, so a holder of an older generation keeps the
  slot until the next sweep: conservative and harmless.
- **Roots:** rows at every storage tier (live cells and compact rows' stored characters);
  compressed scrollback blocks, which record the sorted ids they hold when they are made, so a
  sweep never decompresses (a block's rows cannot change while it is compressed, because
  touching one decompresses and removes it); both parked screens (the primary while the
  alternate is up and the alternate while the primary is up); and REP's last character, which
  survives every cell and lives in the emulator, passed as an extra root. Saved cursors, marks,
  command blocks, placements, the image store and the reflow log hold no `TChar`.
- **Triggers (pressure, with a backstop).** The idle tick, after compaction and compression,
  sweeps when one budget (entries, cluster bytes, block-text bytes) is at least half used and
  that same budget has grown by a sixteenth of its cap since the last sweep, or when anything
  was refused since the last sweep, whatever the backoff says. The PTY thread arms the idle tick
  while a sweep is due, not only when the scrollback moved: a program that redraws in place (a
  clock, a status line) never changes the scrollback extent, so without this its pane would never
  tick and the pressure and recovery triggers would be unreachable. A sweep resets every counter
  the due state is read from, and a table with no live entry is never due, so the tick disarms
  again after the sweep rather than spinning. A constant-time check after each batch of output
  (and after resumed deferred output) sweeps only when the refusals since the last sweep reach a
  backoff threshold _and_ the work bound below is met, for a flood that never lets the idle tick
  fire. Neither trigger posts a snapshot: no cell's content changed. Eager sweeping on every
  idle tick was rejected: it scans about 1.2 million cells at the default scrollback every
  100 ms of idleness for no gain.
- **The backoff recovers; the work bound limits the cost.** A sweep that followed refusals is
  _fruitful_ only if it freed at least a sixteenth of the capacity of a budget that was refusing
  (entries for the entry cap, bytes for a byte budget). A fruitful sweep returns the threshold
  to 1; any other doubles it, up to the entry cap. Two failures shaped this. With a doubling-only
  rule, a table that had been full of live text carried a large threshold into a clear, ED 3 or
  RIS, and new long clusters stayed U+FFFD until that many refusals had piled up: the idle tick
  now sweeps on any refusal. The idle tick can do that because it runs only at the idle cadence
  (the PTY thread's 100 ms idle arm): a stream pausing just over that between bursts gets one
  sweep per pause, never one per call. And with "anything freed" as the reset rule, a 32-byte
  call that interned one entry, killed it and was refused made every end-of-output sweep free
  exactly that entry and reset the threshold: a full sweep per call. A sweep with no refusal
  behind it (due by pressure) keeps the older rule: it returns the threshold to 1 if it freed
  anything and doubles it if it freed nothing. A table with no live entry is never due, since a
  sweep frees only live entries.
- **The end-of-output sweep is bounded by work, not by the backoff.** The backoff does not bound
  the work a stream can make sweeps cost: a stream that keeps the block-text budget full of live
  text and, on every call, erases a row of four 4 KiB texts, writes four new ones and is refused a
  fifth made every call sweep (500 sweeps in 500 calls of about 20.5 KB), each scanning every
  stored cell. The end-of-output check therefore sweeps only when the input processed since the
  last sweep is at least a sixteenth (`RECLAIM_WORK_DIVISOR`) of the work that sweep did
  (the first sweep has no previous sweep and is allowed). Work is everything a sweep walks: the
  stored cells of every row of the active and both parked screens (a compact row counts its
  stored characters, and a row with none counts 1), the ids recorded by every compressed block
  (a block with none counts 1), the table's slots for each pass it makes over them, and the
  words of the marks set it clears. The emulator adds the length of each read to a saturating
  counter once per call, before any deferral, and a sweep restarts it. The backstop's sweep work
  is therefore amortised O(1) per input byte (at most 16 units of work per byte, plus one
  sweep), whatever the stream does; the sixteenth rule governs the backoff only. The bound uses
  the previous sweep's cost, so after ED 3 or RIS shrinks the buffer the backstop can wait for up
  to a sixteenth of that old sweep's work in bytes. The idle tick is not held to the bound, and
  it stays armed while a sweep is due, so what the bound holds back at the end of a flood is
  swept when the stream pauses.
- **The idle tick's cost is accepted.** Sweeping on any refusal at the idle cadence costs one full
  sweep per idle pause. The worst case is a stream that has the table refuse one entry and then
  pauses for about 100 ms: a sweep each time, about ten a second in one pane. A program that is
  not hostile can do the same by accident: with a table full of live text, one that redraws a new
  long cluster in place every 200 ms or more gets a fruitless sweep per redraw. Both are accepted
  as the idle cadence.
- The 8 KiB mark set is a field of the buffer, allocated at the first sweep and cleared per sweep,
  so a sweep allocates nothing after that. The buffer owns it because the buffer fills it from
  its rows and blocks; the table only reads it. A buffer that never sweeps holds none.
- **Generation exhaustion is an accepted limit.** A slot can be reused 8,191 times before it is
  retired; a hostile stream that interns and frees every slot repeatedly retires them all after
  about 8.6 GB of output. From then on long clusters in that pane show as U+FFFD and long
  text-sizing block text is refused, through the same constant-time refusal path a full table
  uses, with no sweep storm (a table with nothing live is never due, and with a live remnant the
  backoff bounds end-of-output sweeps). Nothing crashes or leaks, other panes are unaffected, and
  RIS does not recover it; a new pane does. A legitimate workload does not come near it (a clock
  redrawn once a second would need centuries). Reusing a retired slot would break raw-id
  uniqueness while a published snapshot can still name the id, so the fix is deferred.
- RIS keeps the table, as before, for the same reason ids are never reissued; the sweep after it
  frees what the discarded rows held.

### How it is fuzzed

The `multicell_ops` target gained operations for compressing scrollback, a forced sweep that
ignores pressure, and long distinct cluster texts. Three oracles guard the design: **identity
over time** (every raw id the run has ever seen resolves to the same text or to nothing,
forever); **a sweep changes no text** (replay twins, because `Buffer` is not `Clone`: the run
up to a sweep and through it are replayed and both screens are read in full, decompressed, so
compressed rows and the parked screen are covered); and the **accounting self-check**, a debug
assertion at the end of every sweep that the counters, lookup map and free list agree with the
slots. Removing the compressed-block marking makes a seed fail.

---

## Kitty Protocol Compliance: Scope and Cross-Milestone Decisions (v0.13.x)

The v0.13.x goal was 1:1 compliance with every current, stable kitty protocol extension, with
<https://sw.kovidgoyal.net/kitty/protocol-extensions/> as the authority. It was re-scoped after a
code-grounded audit (2026-10-08) found that every protocol freminal already claimed had real spec
deviations and that six protocol pages (pointer-shape stack, unscroll, colour control, DECCARA,
clipboard OSC 5522, misc) were not on the roadmap at all. The audit treated freminal's own docs
as claims to verify, not evidence. Two stable-spec features remain unimplemented because winit
blocks them: drag and drop (no DnD API in winit 0.30) and the keyboard `caps_lock` / `num_lock`
bits (winit reports no lock state); both sit in `FUTURE_PLANS.md` C.4 and C.5. Separately,
freminal keeps documented divergences where the spec is silent or a maintainer ruling chose
another behaviour; each is listed per protocol in `KITTY_PROTOCOL_REFERENCE.md`. Examples
recorded here: unscroll removes an image whose origin would precede row 0, which kitty keeps
("Unscroll Removes an Image Whose Origin Would Precede Row 0"); unscroll caps its count at the
region height ("Unscroll and Saving From Top-Anchored Regions"); DECSACE survives DECSTR ("DECCARA and DECSACE"); a full colour stack ignores a push
("Colour Control and the Colour Stack").

### What "stable" meant

A protocol was in scope when its spec carries no experimental language and has had no
substantive change for a release or more. Two exceptions shaped the work:

- **The text-sizing width algorithm is volatile** (upstream warns of it; kitty 0.49.0 changed
  the SARA AM and VS15 rules). It lives behind one replaceable module, and the Unicode version
  follows the published spec page, never "latest" (`freminal-unicode-tables`).
- **OSC 5522 paste-events mode (`?5522`) was still being revised**, so it was TENTATIVE until
  the maintainer signed it off. The same applied to the keyboard architecture choice (Task 137,
  option (b)), the untagged OSC 133 policy reversal (Task 145) and the SGR 21 change (Task 140):
  none was decomposed before a maintainer decision.

### Out of scope, and why

- **Remote control (`DCS @kitty-cmd{json}`) and the kitten plumbing DCS** (`@kitty-print`, `echo`,
  `ssh`, `ask`, `clone`, `edit`). The first is a window-manager API for controlling kitty itself
  (launch, set-colors, screenshot), not an app-to-terminal protocol; the second is a private
  kitten transport with no protocol documentation. The parser recognises and silences both so
  they are not warn-logged as unknown.
- **XTGETTCAP `kitty-query-*` names** reveal kitty's own configuration and mean nothing elsewhere.
- **`OSC 1337;SetUserVar`** is iTerm2's, not a kitty protocol. **OSC 3008** is ignored by kitty too.
- **DECRARA** is standard DEC but kitty does not implement it; freminal only stops it executing as
  a window operation.
- **Custom shaders, cursor trails, layouts and sessions** are kitty application features.
- Wide-gamut colour specs (`oklch()`, `lab()`) were first listed here and then implemented in the
  colour foundation, CSS Color 4 correct, in every colour spec.

### Foundations before consumers

The audit found the same missing seams in protocol after protocol, so seven were built once and
first, each with at least three consumers: CSI dispatch on (private prefix, intermediate, final);
wire infrastructure (bounded `key=value` tokenizer, streaming base64, chunk accumulator, size
caps, payload-safe logging); reverse path and capability queries; screen-scoped state with an
explicit RIS-versus-DECSTR reset table; the colour foundation; the shared consent prompt; and
width and segmentation with width stored on the cell as the single authority. A protocol task
does not re-implement a foundation locally. Two seams were deliberately not made tasks: snapshot
shape (a design rule, below) and a shared protocol error-code module (graphics, OSC 99 and OSC 5113
share no codes, and the repo rules already require a typed error enum per protocol).

### Rules that span protocols

- **Spec first, kitty's code as tie-breaker.** Where the spec is silent or self-contradictory,
  kitty's observable behaviour decides and the owning task records the case (graphics `c`+`r`
  stretch, `d=f` per frame, mouse-leave bit 288). Where the spec is explicit it wins even if
  kitty's code differs, unless the maintainer rules otherwise (`#RGB` expansion). Kitty is GPLv3:
  read for behaviour only, never copied (`freminal-kitty-protocol-work`).
- **Snapshot additions are sparse lists.** Extra cursors, graphics placements and text-sizing
  blocks travel as `Arc<[...]>` lists with generation caching (the `command_blocks_cache`
  precedent), never as per-cell parallel vectors like the old `visible_image_placements`.
- **No payload reaches a log at warn level.** Clipboard, transfer, notification and graphics
  payloads can carry secrets; unknown-sequence logs record length and introducer only.
- **Capability answers are truthful and ordered**: computed on the PTY thread from the enabled
  feature set, before any following DA1 reply.
- **Consent is never bypassed by default.** OSC 5113 and OSC 5522 password bypass works only when
  the user configured it; OSC 72 always asks.
- **The unscaled-text fast path must not regress.** Width, text-sizing and placement work carried
  mandatory before/after benchmarks at the 15% threshold.
- **New state is a named enum** (`freminal-state-representation`); no new `bool` fields or
  parameters.
- **Task numbers are allocation order, not execution order.** Milestones carry execution order.

---

## Unscroll and Saving From Top-Anchored Regions (Task 142)

kitty's `CSI Ps + T` is SD that fills the exposed top lines from the scrollback. The spec is silent
on which regions fill and on the count cap, so the maintainer broke the ties (R142.1, R142.3).
Behaviour is in `KITTY_PROTOCOL_REFERENCE.md`; this records why it is built as it is.

- **Which regions.** kitty's rule: main screen, top margin at the first row, any bottom margin. A
  bottom status line (region `1;N-1`) is the common real case, so a full-screen-only rule would
  miss it. Partial DECLRMM margins are plain SD under every reading, since scrollback lines are
  whole rows.
- **Saving follows, or unscroll restores nothing (R142.3).** SU, LF, IND, NEL and the autowrap save
  the scrolled-off line under the same predicate (`region_adjoins_scrollback`). xterm agrees: its
  `scroll_all_lines` path needs `top_marg == 0` and a full-width scroll. Widening LF's save test is
  a visible change and has a changelog entry. DL at the top row is deliberately not saved (kitty
  does not).
- **Open: should DL save, as xterm's `DeleteLine` can?** That function saves the lines when its `canSave` argument allows it, the
  cursor is on the top row and the region is full width. Nobody has checked in xterm's `charproc.c` whether `CSI Ps M` sets
  `canSave`; if only an internal caller does, the two terminals agree and the question is gone. If xterm does save, which one to
  follow is the maintainer's decision. Saving would be a splice of the deleted rows, as for SU. It matters when a program is found
  to rely on either.
- **Count cap is the region height (R142.2).** kitty caps at `max(screen, scrollback)` and loses
  the surplus off the bottom. The spec only requires "at least one screen", so freminal never
  destroys scrollback it cannot show.
- **One primitive, a splice of the single `RowStore`.** A save from a top-anchored region inserts
  `n` blank rows after the region (the top `n` rows become scrollback; rows below move down `n`);
  an unscroll removes the `m` rows at the region's bottom (rows below move up `m`; the window
  start moves up, pulling scrollback rows in, still adjacent to the history above so no wrap join
  tears). A full-screen region is the same splice with nothing below it. The pulled rows are
  decompressed first. This replaced rotating the region in place, and it is faster: `lf_top`
  -14%, `wrap_top` -9.5%, `su_top` -27%, `su_full` -33% (callgrind Ir).
- **Row numbers are the hard part.** Removing rows mid-store renumbers everything below, so every
  row-number holder must be remapped or invalidated (`freminal-row-addressing`). `ReflowRemap`
  gained a splice stage keyed by row numbers, not indices, so eviction between two splices does
  not disturb it: rows before `at` are unchanged, rows in the removed band are gone (clamped like
  a cut), rows after move by `inserted - removed`, a row past the old end keeps its distance from
  the new end. Adjacent splices chain into one stage, so a line-feed flood in a status-line region
  stays one stage. Delivery reuses the reflow path end to end (marks, blocks, placements, then
  the handler, `ReflowLog`, the GUI's `follow_reflow`); the handler now records once per output
  batch rather than only on resize.
- **`ReflowLog` bounds (trust boundary).** Splices make log entries routine, so the log changed:
  a remap recorded while the newest entry is not yet in a published snapshot chains into it
  (no consumer can have applied it); on overflow two adjacent splice-only entries fold into one,
  keeping the older start generation (a consumer inside a fold gets a `Gap`, the safe fallback;
  a resize entry survives a flood); at most `MAX_REFLOW_ENTRY_STAGES` (256) stages per entry, and
  one remap past that invalidates the log instead of growing without bound. Reflow stages carry
  per-row vectors and never accumulate.
- **Cost bounds.** A splice visits only what it can move: prompt marks are kept ascending and
  searched, command blocks carry a running-maximum `reach`, placements out of reach are skipped
  (a region line feed with 10k marks fell from ~16.6 us to ~0.1 us). Search matches translate
  through splice-only stages inside a fixed budget, else are invalidated. A search corpus cut
  before a renumbering is dropped at the pane's applied generation: correct beats fresh, at the
  price of search refreshing only when streaming output pauses. Task 81 lifted that for one-way
  streams ("Scrollback Search Runs Off the GUI Thread"); what is left is B.66.
- **Placements follow kitty's image scroll.** With margins, an image wholly inside the region
  moves and is clipped at the edge its rows leave by (deleted when nothing is left); one
  straddling the region edge or the window top stays on its screen rows; one below the region
  keeps its screen rows. Without margins everything moves with its text. Accepted consequence:
  scrollback text saved by a margined scroll keeps no image.
- **Known gaps, scheduled.** Plain SD, RI, IL, DL rotate in place and record no remap, so marks
  and blocks stay on their row numbers while text moves under them (Task 320). A tall text-sizing
  block torn at the window top by a plain scroll kept its scrollback rows (fixed by Task 246; see
  "Erasing a Text-Sizing Block Erases It Whole, History Included").
  The fuzz targets created no blocks or placements through splices (fixed by Task 193).
- **Fuzz scheme.** `multicell_ops` tag byte 245 is a prefix: the next byte selects an extended op,
  appended and never renumbered, an out-of-range selector wraps. A test checks committed inputs
  use in-range selectors, since an appended op would silently reinterpret them. A differential
  oracle follows row content and prompt marks through every remap.

---

## DECCARA and DECSACE (Task 143)

kitty extends the VT420 "change attributes in rectangular area" to take any SGR. These are DEC
sequences, so the standing rule is: VT510, DEC STD 070 and xterm win every disagreement with kitty,
and each kitty difference is a documented divergence in `KITTY_PROTOCOL_REFERENCE.md`.

- **Extent semantics.** Rectangle mode (DECSACE 2) changes columns `Pl..Pr` on each row and first
  stores blanks where nothing was drawn. Stream mode changes only cells where a character was
  drawn. Rows store no trailing default blanks, so a column at or past a row's stored length is
  "nothing drawn"; a blank stored by cursor-jump padding counts as drawn (xterm would not): a
  listed approximation. Stored blanks stop at the rectangle's right edge, within the visible
  window, so a row never grows past the screen width and no scrollback row is touched.
- **Corners.** Under DECOM rows and columns are relative to and clamped to all four margins. A
  default corner is the origin area's corner; xterm applies the DECOM offset twice to a default
  top, which is not copied.
- **No side effects (VT510).** Cursor, pending wrap, current SGR, text, images and placements are
  untouched; a Unicode-placeholder cell's foreground (an image id) changes like any other.
- **SGR 0 keeps the OSC 8 hyperlink** (xterm and kitty agree). DECCARA applies its list through
  the same SGR code as `CSI m`, so SGR 8 conceals and 28 reveals the cells in the extent (conceal
  was a no-op when DECCARA landed; implemented by Task 200, see "SGR Decoration Completion").
- **DECSACE** is one value per terminal, kept across screen switches; RIS resets it to stream,
  DECSTR keeps it (VT510 Table 5-9, xterm; kitty resets on DECSTR). DECRQSS `*x` replies 0 or 2.
- **Parameter cap `MAX_DECCARA_PARAMS` = 256.** xterm keeps 30 and folds later digits into the
  last value; freminal does not copy that (the kept value would depend on bytes past the cap) and
  is larger because colon colours (`38:2::r:g:b`) overrun 30 quickly. A memo of the last tag's
  result makes a run of equal tags one step per cell.
- **Wide glyphs and text-sizing blocks.** The head decides: a glyph changes, continuation
  included, exactly when its head's column is in the extent (xterm draws a wide glyph with its
  head's attributes). A block's row changes exactly when that row's `dx == 0` cell is in the
  extent, so no row outside the extent is touched and one tag per glyph per row is kept.
- **DA1 28 is not advertised.** 28 means the whole VT420 rectangular set (DECCRA, DECERA, DECFRA,
  DECSERA, DECRARA); a capability answer must be truthful, and kitty does not advertise it either.
  What would make it true: Task 331.
- **Work per input byte.** One 256-value DECCARA over a 300x100 screen of distinct tags costs
  ~225k Ir per byte, against ~1.0M for DECALN and ~93k for ED 2 with a background: within the
  order of magnitude of whole-screen operations a program can already send, so no tighter cap.
  The per-cell walk dominates, not the parameter count. Deduplicating the list is the option if
  it is ever wanted. Damage is row-bounded through the row epochs.
- **Rejected.** Returning structured damage from the mutator: its siblings report damage through
  row dirty flags and epochs and return `()`. DECCARA skips only an unknown 38/48 colour type
  (xterm continues past it); `CSI m` still stops there, a divergence tracked as Task 333. A
  narrowing resize erases a block whose row stores blanks to the screen edge: Task 319.

---

## Colour Control and the Colour Stack (Tasks 144, 225)

OSC 21, OSC 30001/30101 and xterm's `CSI Ps # P/Q/R` work one stack. Wire behaviour, key table,
caps and every difference from kitty and xterm are in `KITTY_PROTOCOL_REFERENCE.md`. Authority:
kitty's spec for OSC 21; xterm's ctlseqs, then xterm's code, for the `CSI #` forms; kitty's code
breaks ties only for kitty's own sequences.

- **Three-state settings.** `ColorSetting { Default, Fixed, Dynamic }` per dynamic slot, and
  `CellRelativeColor` for selection, so "take the cell's colour" is a value rather than a flag.
  `cursor_text` and `visual_bell` are new slots owned here; `ResolvedColors` carries only content
  colours, and the cursor colours travel on their own snapshot path (`CursorColors`) so a cursor
  change stays cursor-only damage.
- **The default look does not change.** With no `cursor_text` override the block cursor's text
  keeps its own colour and `cursor_text=?` answers empty, because there is no single colour to
  report; index 253 of an indexed image then follows the default background. Cost: while a
  `cursor_text` override is active a cursor move takes the bounded rebuild instead of the
  cursor-only path. Damage is bounded to the old and new cursor rows, never `Full`; an unfocused,
  hidden or blink-off cursor recolours nothing, so an inactive pane never fans out; a recolour
  whose rows are off screen is `Unchanged`, not a window repaint. A selection with a fixed
  colour keeps one quad per row; a dynamic one splits per run.
- **Dynamic answers are truthful.** OSC 12 on a dynamic cursor answers the colour shown on the
  cursor cell and 17/19 on a dynamic selection the theme colour: xterm's reply format has no
  empty form and kitty's black is not true. DECSCNM, held only by `TerminalState`, is stored in
  `ColorState` so the handler can compose it.
- **The stack saves overrides, not effective colours**, so a "default" entry follows the theme at
  pop time. It is per pane across both screens. A pop moves only the pointer and keeps the entry,
  so a later indexed restore finds it. A push onto a full stack is ignored (xterm); kitty drops
  the oldest. DECSTR keeps the stack (xterm `ReallyReset`); RIS clears it, which xterm does not,
  because a stack that survived RIS would restore pre-reset state.
- **XTREPORTCOLORS matches xterm exactly** (`CSI ? used ; last # Q`), not the earlier
  `idx;count` reading: it is an xterm form and no kitty page documents a reply. The indexed forms
  follow ctlseqs ("without pushing") over xterm's code, which moves the pointer; `CSI 0 # P` is a
  plain push per ctlseqs.
- **Short `#RGB` digits are the most significant bits** (`#3a7` is `30/a0/70`), also for OSC 4 and
  10-19. This changed visible colours and has its own changelog line.
- **Reply bound.** An OSC 21 reply body is at most `MAX_OSC_COLOR_CONTROL_BYTES / 2 * 11` (a
  1-byte unknown key is 2 input bytes and 11 reply bytes); the fuzz oracle checks it.
- **Fuzz lessons.** A stack-depth oracle read through a test accessor was tautological and was
  replaced by oracles on the replies. Inserting an OSC kind mid-list in `string_caps` re-pointed
  committed seeds at the wrong parser for weeks: new kinds are appended, and spread lengths
  multiply before dividing so caps under 32 KiB are not degenerate. One OSC 52 regression guards
  nothing now (the path it covered no longer exists) and is kept as a valid input.
- **Cost.** `osc_colors` +2.2% Ir: `set_setting` resolves the content colours before and after so a
  write that changes nothing keeps the cached `Arc`.

### Transparent background colours (Task 225)

Task 144 left `transparent_background_color1..7` answering `unknown=` (nothing drew them); Task 225
split the draw out so the GL change had its own reviewed task. Drawing and defaults are in
"Why instanced rendering" and "OSC 11 draws a pane base fill".

- **Range is 1..7.** The spec table and kitty master agree (an earlier 1..8 reading was kitty
  0.51.1).
- **Opacity only below a translucent window (R225.1).** kitty's documented precondition; at
  window opacity 1 listed colours draw opaque, exactly as before.
- **The PTY learns the window opacity through an event, never a shared read (R225.2):**
  `InputEvent::BackgroundTransparencyChange` at spawn, on Apply and reload, and on Settings
  preview. A query of a follow-the-window colour reports the last delivered opacity.
- **Config `[ui] transparent_background_colors`** (maintainer, R225.3) is the configured layer a
  bare-key reset returns to: at most 7 `color@opacity` entries, a repeat replaces in place, an
  invalid entry is a skipped config warning, never fatal. It is also a `VisualPreview` field so
  Cancel reverts it.
- **Tie-breaks.** A missing or non-numeric alpha follows the window (kitty's code, over the two
  disagreeing kitty pages); an empty value unsets the slot, hiding a configured colour (the spec's
  "Unset"; kitty ignores it); a listed default background uses the listed opacity, not multiplied
  by the window's (the spec's wording); SGR 7, selection and block-cursor cells stay opaque; a
  faint listed cell is listed alpha x 0.5.
- **No facade change was needed.** Replace is `disable(BLEND)` then `enable(BLEND)` through the
  existing raw-`u32` calls, and egui_glow re-prepares state after every callback. The same draw
  fixes the base fill, which blended over the theme panel fill and showed `(1 - opacity)` of the
  theme through.
- **Blend granularity is per pane.** With a background image or below-background image in the pane
  a listed cell blends over it; kitty decides per OS window and blends every cell once any layer
  exists, and the spec does not say what an uncovered cell composites over.
- **Zero cost when off.** The gate is decided once per frame; off, the instance buffer is
  byte-identical. The builder is generic over a policy (`NoListed` / `Listed`): giving the shared
  emitter a second caller cost +6.2% Ir by losing its inlining; the split restored +0.03%.
- **Open:** the pixel harness draws opaque frames with blending off, unlike production (Task 322).

---

## Reset Terminal Puts the Open Prompt Back (Task 181)

Reset Terminal is a plain RIS, and no peer restores the prompt: kitty restores the pty's termios
and sends nothing to the child, Ghostty's documentation says to press Enter, and WezTerm behaves as
freminal did. With shell integration active, freminal now puts the prompt back itself.

**Mechanism.** On the PTY thread, `reset_terminal` captures the open prompt before feeding the
reset bytes (`TerminalHandler::capture_prompt_for_reset`), feeds exactly `CAN CAN ESC < ESC c` in
stream order, then writes the captured rows at the top of the cleared screen, puts the cursor at the
same offset and re-opens the block with its key and phase, emitting no event
(`restore_prompt_after_reset`; the buffer side is `capture_visible_rows` and
`restore_rows_at_top`). Nothing is written to the child and no signal is sent. The shell's line
editor moves the cursor relatively from where it believes it is, and the cursor is at the same
place relative to the prompt text, so editing continues. A `freminal-` key re-latches the pane; any
other key leaves it reset, which matters only until the shell's next marker.

**What is captured.** From the open block's prompt-start row (which must be on the visible screen,
with the cursor at or below it) through the furthest of: the end of the cursor's wrapped line, the
`B` row, and the last non-blank row below the cursor, capped at the screen bottom. The last two
exist because shells redraw only the lines they think changed: a multi-line command edited from
its first line, or fish's completion pager, lost their lower rows with the narrower range. Cells are
copied whole (text, colours, wide glyphs, hyperlinks, wrap flags); images and placements are not. A
text-sizing block cut by the range is blanked whole. A width change at the reset (DECCOLM) restores
nothing. The pending-wrap cursor state is captured and restored, so a prompt exactly filling the
row still wraps its next character as before.

**Without an open prompt block** (no integration, or a command running) the reset is exactly the
plain RIS and the user presses Enter. freminal does not guess a prompt from the cursor row.
Modes the shell had set (bracketed paste, focus reporting, kitty keyboard flags) stay reset until
its next prompt, because restoring them would make Reset Terminal not a reset.

**Rejected.**

- _Shell hooks on `SIGWINCH`._ Tried under a real pty: zsh (`TRAPWINCH` with `zle reset-prompt`) and
  fish (`--on-signal WINCH` with `commandline -f repaint`) redraw, but a bash `trap WINCH` runs
  only after the line is submitted, so no signal reaches bash's line editor while it waits. A
  signal-based mechanism does not cover the default shell and signals whatever runs in the
  foreground.
- _Injecting a key_ (Ctrl-L, or a private sequence bound with `bind -x`): input the user did not
  type.
- _Restoring the spawn-time termios as kitty does._ With the pty back in canonical, echoing mode
  while bash, zsh or fish waits at its prompt, the tty echoes keys itself and holds them until
  Enter, and Tab stops completing until the next prompt.

**Verification.** A pty premise check under bash, zsh and fish (15 cases: mid-line edits, a line
wrapped over two rows, Tab completion, a two-line prompt, a multi-line `for` command edited from its
first line, fish's pager) compared each run with a no-reset run; all matched, and the negative
controls (cursor one column off, rows not restored) differed. The fuzz target `terminal_state` runs
capture, reset and restore on seeds that select it, because everything the restore copies is shaped
by output bytes. Capture and restore run only on the user's action, so no output-path benchmark
applies.

---

## Pending-Wrap Cursor State (Task 194)

The cursor column never passes the last column of its line. A print that fills the line leaves
the cursor on that column with `WrapState::Pending` (`Settled` otherwise), as xterm's `do_wrap`
flag does (R194.1). It used to be recorded as a column one past the end. At a DECLRMM right
margin that column, `right + 1`, is also an ordinary column CUP can reach, so a pending wrap and
a cursor addressed there were the same state, and `x == width` was a third encoding.
`pending_wrap_column` inferred it from the column. Keeping `x` one past the end plus a flag only
for `right + 1` was rejected: two sources of truth that can disagree.

- **Which operations clear it** follows xterm's `ResetWrap` callers (R194.2). Clear: every
  absolute and relative move, CR, LF/IND/NEL/RI, ICH/DCH/IL/DL, ECH, EL 0, ED 0, ED 2, DECALN,
  RIS. Keep: HT, CHT, CBT (HT and CHT stop at the DECLRMM right margin, and a cursor right of
  it moves back to it), EL 1, EL 2, ED 1 (except at the bottom-right cell, where xterm turns it
  into a full clear), SU, SD. ICH and DCH leave it while the cursor is outside the margins.
  DECSC saves it and DECRC restores it unconditionally (R194.4); kitty differs, xterm is
  explicit. `?1049h` clears it, `?47`/`?1047` keep it.
- **Print right of the margin** follows xterm's `dotext`: a cursor right of the right margin
  prints to the line's last column and wraps only there. On a double-width row the margin and
  line end are halved (`real_rmargin = rmargin / 2`, `LineMaxCol`). A write starting at or past
  its line's end drops the text and clears the wrap, wrapping onto a line with no room drops it
  and settles on the landing row's left margin.
- **DECSTR** keeps the live state; its saved slot is home, `Settled` (R194.5). kitty, probed
  first as the tie-breaker, does the same.
- **Resize always clears a live pending wrap** (R194.6, kitty's behaviour, probed headless). The
  cursor goes to the reflowed position of the column after the last cell written, clamped to the
  new last column, so a line that now fills the width is overwritten at its last character on
  the next print. xterm does not reflow and keeps the flag. The saved cursor keeps its own rule
  (`settle_saved_cursor`).
- **The end of a wrapped row (R194.7).** A combining mark, VS16 or SARA AM arriving as the first
  character of a continuation row must find the previous row's last cell. That is not always the
  margin: a line that started right of it ran to the screen edge. `Row` records the column its
  write wrapped at, in two bytes of existing padding (`Row` stays 128, `Cell` 64: stop if either
  would grow). A column, not a margin-or-edge flag, because margins can change after the write.
  Reflow sets it, clears and joins drop it. What the record can say has since grown: see "The Recorded Wrap
  Column".
- **Line-size controls move the cursor (R194.9).** Making a row double width or double height
  clamps the cursor to half the width and keeps the wrap flag, as xterm's `repaint_line`. That
  applies only when DECLRMM is off; xterm ignores the controls under margins.
- **Visible effects.** CPR reports the last column, and the GUI draws the cursor on it (xterm
  and kitty both do). The snapshot carries the state as `cursor_wrap: WrapState` beside
  `cursor_pos`, since a cursor holding a pending wrap is otherwise indistinguishable from one on
  the last column (added for click-to-move; see "Click to Move the Cursor at a Prompt: Gating and Rejected
  Designs").
- **Deliberate kitty-over-xterm choices:** a glyph wider than the line, arriving on a pending
  wrap, leaves the cursor where it is (xterm wraps first); an image placed at a pending wrap
  starts one column past the line (kitty, probed); xterm's CR under DECOM goes to the left
  margin, and freminal now does too.

### Why the first attempt failed and this one passed

A "placed cursor" mark set by every non-printing mover and checked where a wrap is consumed cost
`bench_move_cursor_relative/alternating_dx_dy_80x24` +25% (28.9 to 36.2 µs) and was dropped. The
explicit state makes each mover one store: +1.8% timed at the representation switch. The CUF clamp
of xterm's `CursorForward` needs the cursor row's line width, a row-store lookup of about 13
instructions per forward move: the maintainer accepted that over the +5% gate (R194.8: +5.97%
timed, +6.88% callgrind), with a shortcut that skips the lookup when the target is at or below the
halved last column. The benchmark's moves land past the half, so it still pays.

`bench_lf_heavy` was bimodal (0.82 or 3.4 ms) on unchanged code: glibc's dynamic trim threshold
decides whether each iteration's ~25 MB of freed rows is returned to the OS, so the next
iteration faults every page back. With `glibc.malloc.trim_threshold` raised every run was 0.84 ms.
The benchmark frees one 31 MiB block once per process first, the state a long-running process
reaches. A bimodal bench is allocator state until proven otherwise.

---

## OSC Bulk Terminator Scan (Task 196)

Callgrind of a 4 MiB file send put about 60% of instructions in the per-byte OSC path
(`push_to_limit`, `AnsiOscParser::push`, two `tracing::instrument` span checks per byte) and
about 7% in base64. A run of plain body bytes has exactly three effects: append to `params`,
advance the trace ring, and under S8C1T feed the UTF-8 tracker; so it is appended in one step.

- **What a run is.** Under S7C1T `0x20`-`0x7E` and `0x80`-`0xFF`; under S8C1T `0x20`-`0x7E`
  only, because `0x9C` ends the string unless it continues a UTF-8 character and the tracker
  must see every non-ASCII byte (an ASCII byte always leaves it empty, so skipping it is
  equivalent). C0, DEL, BEL, ESC, CAN and SUB always end a run. Ignored C0 and DEL are not
  folded in: that would turn a copy into a filter for bytes no real payload carries.
- **Where runs are taken**: `Params` with a settled cap and no stored ESC, and `Overflow` when
  the previous byte was not ESC (a hostile multi-megabyte OSC is the costliest case, and
  overflow is just a count). A run is cut at the current cap so the byte that crosses it takes
  the per-byte path, which classifies the number and raises the cap. `Pending` (zero cap) never
  takes a run. The attempt lives only in the OSC arm after a byte that keeps the sequence open;
  attempting it at the top of every iteration cost every state a call per byte (+7% on plain
  text). The segment loop avoids computing an absolute index per byte (about 3 Ir per byte).
- **The differential oracle is the safety argument.** Only running both paths shows a run is
  indistinguishable from the per-byte machine, and a one-byte-per-push comparison still sends
  one-byte runs through the new code. `StringScan::{Bulk, PerByte}` exists only under `test`
  and `test-utils`, so no shipped build carries it; the `ansi_parser` fuzz target asserts equal
  outputs per push and equal end state across chunkings, with seeds for caps, `Pending`,
  S8C1T `0x9C` after UTF-8, CAN/SUB and every terminator split across reads. Its mismatch
  message names an index or the end state, never bytes.
- **Measured (callgrind Ir, vs before):** a 1 MiB OSC 52 -82%, OSC 5113 packets -82%, 4 MiB
  oversize drop -94%, OSC 2 titles -83%, S8C1T -84%; short OSC 8 and 133 sequences -41% and
  -26%; end-to-end file transfer -82%; plain ASCII -2%. Timed: file send 55 -> 18 ms, per packet
  45 -> 11 us. Timed SGR rows read +18% only under `setarch -R`: callgrind on the bench's exact
  payload was -1.1%, the instruction count per call fell 11.7%, and with ASLR on both builds
  span the same range; fixed-address comparison measures which layout cluster each binary falls
  in.
- **After the change base64 is the cost**: 65-66% of `handle_incoming_data` for a send
  (`FUTURE_PLANS.md` B.42). APC and DCS still go per byte (about 105 Ir per byte, B.41; DCS
  keeps `DCS tmux;`'s `ESC ESC` rule).

---

## Kitty Image File Consent (Task 202)

nvim's image plugin sends `t=f` with `q=2`. Task 148's `deny` default made that fail silently
(no failure reply, so no fallback to `t=d`), while WezTerm and Ghostty allow it. `[security]
allow_kitty_file_transfer` is now `allow` / `ask` / `deny`, default `ask`, through the shared
consent prompt; the old bool still loads (`true` is allow, `false` is deny) through the layered
path. A later layer whose `[security]` omits the key resets it to `ask`, never to `allow`.

- **The request waits by holding output, not by re-running later.** The handler stashes the
  command and uses the file-transfer output hold: the command runs at the stream position and
  cursor it arrived at, query and DA1 replies stay in byte order (the spec requires immediate
  query replies), the PTY thread never blocks, and at most one image prompt per pane exists
  because nothing after it is parsed. Rejected: refusing the first request and asking for later
  ones (the first image is lost and a `q=2` program never retries), and running only the image
  later (stale cursor, reordered against `a=p` / `a=d`). A resize while waiting moves the
  command's cursor; docs say so.
- **A hold must stall the child, so the read channel is bounded.** The reader used to keep
  queueing 4 KiB reads into an unbounded channel while the consumer was held, so `t=f` plus a
  flood grew memory for 30 s per request, repeatably. `pty_read_channel` is bounded to 256
  reads (1 MiB); a held pane parks the reader in `send`, the kernel buffer fills and the child
  blocks in `write`. The consumer never blocks on it (its read arm is `never()` while held, its
  drains use `try_recv`); dropping the receiver ends a parked reader. The same bound fixes
  OSC 5113's hold. Chosen over 64 by measurement: with a real PTY child and the production
  consumer, five interleaved passes each at PSI below 2, 64 reads lost 5.5% on `seq 1 3000000`
  to one outlier and 256 lost 2.8%; flood throughput on 64 MiB of `a` was unchanged (-0.2%).
  The channel micro-bench measures only the producer/consumer handoff (about 2x slower, noisy)
  and is not a regression gate; the two ignored flood tests are.
- **Timeout 30 s**, refused as if denied for that request only, so a pane in a background tab
  cannot hold its program's output forever. An answer at or after the deadline counts as the
  timeout and leaves the pane's grant and denial unchanged (an answer racing the expiry tick
  must not run a command after 30 s).
- **Scope of an answer.** Allow is this request. "Allow for this pane" covers `t=f`, `t=t`,
  `t=s` until the pane closes and survives RIS and DECSTR, as OSC 5522's allow-list does. Deny
  is sticky for the pane (an editor showing many images asks once) and later requests get no
  new toast; Escape means Deny. A policy change in the config clears both. The grant
  after the program ended is `Ended`, not `Denied`: nobody denied anything, so no "blocked"
  toast. A directory-scoped grant needs a path model and is a later task.
- **Probes under `ask`.** `a=q` with a host medium and no grant is refused at once with
  `EBADF`: no prompt, hold or toast, and the feature query advertises those media only under
  `allow` or a pane grant. Probing programs fall back to `t=d`; only programs that send files
  blind see a prompt.
- **One reply for every non-grant**: deny, the user's Deny, timeout, sticky Deny, and
  `NotAsked` (a queue or budget was full) all answer `EBADF`, the spec's single error and Task
  148's rule. This differs from OSC 5113, which answers `EBUSY` for `NotAsked`. Refused at the
  gate before any prompt, same reply: OpenBSD `t=s`, a non-UTF-8 path, a path or name over 4096
  bytes or whose escaped form passes the shared display cap, and raw-format dimensions that
  cannot decode (these would otherwise prompt, hold, then fail after Allow).
- **Prompt text is the program's claim.** Heading "Image File Request"; for `t=t` and `t=s` it
  adds "and delete it after reading". A claim over 256 bytes shows as an ellipsis, its last 200
  bytes cut forward to a grapheme boundary, and its escaped length, because a path padded with
  `./` and ending `../.ssh/id_rsa` pushed the real target off screen and the buttons with it; a
  `..` component adds a warning line. The length is of the escaped text, never shorter than the
  raw claim.
- **Refusal toast** uses `FreminalToastRouting` (`routing_kitty_file_images`), once per pane
  lifetime and surviving RIS, even under `q=2`. It is never raised for a probe, for `NotAsked`
  or after the program ended. Three wordings: for `deny`, naming the setting; for a timeout; and
  after the user's Deny, which says they chose Deny and that a new pane or a changed setting
  re-allows, because telling them to set `ask` is not a change and did nothing. The notice
  is admitted past the Report cap once per pane (it is latched in the emulator, so a dropped
  one would silence the pane for life).
- **Fuzz decision.** Before this, no target reached `ask`. `terminal_state_host_media` has a
  session layout with a fake GUI that answers every outcome (late and stale too), injected-clock
  lapses, policy changes, RIS and exit. Oracles: nothing opened before a grant (a per-thread
  open counter, compiled only under test, at the one open site), a one-time Allow licenses only
  the answered command, one settlement per request, hold matches waiting state, refusals
  byte-identical `EBADF`, a notice only from a refusal the operation actually made, no path in
  any `Debug`. A short-lapse timeout being reported as a mismatch is unreachable while every
  input has a 25 s limit; revisit if that limit passes 29 s.

---

## Multi-Click Selection (Task 203)

Triple-click failed on every word of two or more columns, not only wide ones: the press handler
dismissed an existing selection before counting the click, and a word selection spans more than
one column. Only a one-column word collapses on release and reaches the counter.

- **Count first (xterm `EvalSelectUnit`, kitty `add_press`).** A press that continues a
  sequence replaces the selection with the word or line; a press that starts a sequence over an
  existing selection only dismisses it, seeds no sequence, and a single press never starts a
  new selection over an old one (kept rule). The count cycles after three, so a fourth quick
  click is a single click, as in both references. Tests must go through the real press handler;
  view-state tests that set the selection by hand are what hid the bug.
- A kept single-click drag ends the sequence only when the drag's end left the double-click
  radius, otherwise a wobble across a cell edge lost the double click. Word and line presses set
  the selection shape to linear (an earlier Alt+drag left a rectangle).
- **A word or line drag keeps the clicked unit whole in both directions**, recording the unit on
  the selection (translated with it through reflow), as xterm `ComputeSelect` and kitty's
  `initial_extent` do. Word lookups in a drag use the snapshot row, not the pointer row, which
  differ with a folded block in view.
- The line was still the visual row here. xterm and kitty select the soft-wrapped logical line
  (kitty into scrollback); that needed a per-row wrap flag across the snapshot boundary and was
  split into its own task (fixed by Task 221; see "Selection Units: Logical Lines and Word
  Characters").

---

## Wide-Glyph Integrity Across Buffer Operations (Task 207)

Invariant: every continuation directly follows its head and every head is directly followed by
its continuation, with no exemption, in every stored row. The fuzz check had exempted a head as
the last stored cell; that hid a real bug (EL 0 and ED 0 from a continuation left the head
drawing over the erased column) and the shape behind most failures.

- **Root cause: trimming dropped continuations.** `trim_trailing_blanks` popped any trailing
  default-tag space, and a continuation is one. A bare trailing head then made the next write pad
  with a narrow blank, so in insert mode `中文` stored `W.W~` and drew a column off. The trim now
  stops at a continuation. This alone took 169 of 400 deterministic noise inputs to 17. Cost:
  one stored cell on a row ending in a wide glyph; `Cell` and `Row` do not change size. The
  rejected alternative, keeping trimmed continuations legal and repairing every path that
  extends past a head, touches too many sites to keep checkable.
- **Cut glyphs follow xterm and kitty (maintainer ruling).** ICH and DCH blank the glyph they
  cut (the cursor's glyph, a glyph the range ends inside, one the shift pushes into the last
  column or across a limit) and then shift exactly `n` columns at the cursor column. The old
  "back up to the head" made DCH `n` remove `n + 1` columns and left an application's line one
  column off from where it tracks it. ECH, EL 0 and ED 0 starting on a continuation blank the
  head too; EL 1 and ED 1 ending on a head blank its continuation (xterm `ClearRight` and
  `ClearLeft`). Blanks carry the erase tag (BCE) and delete placements over exactly the cells
  blanked.
- **Margin-confined line moves blank every straddler on every row** the move reads or writes,
  before cells move. This deliberately differs from xterm's `scrollInMargins`, which repairs
  only source rows and so can leave a split glyph on a destination-only row. Both column-confined
  scroll paths are the only DECLRMM line-move paths (SU, SD, IL, DL, margin LF/IND/RI/NEL).
- **A wide write whose second column lands on another glyph's head** cleans that head up: the
  text-write hot path. Only wide clusters reach the loop, so the narrow fast path pays nothing.
- `multicell_ops` checks the rule after every operation and runs all 400 noise seeds; the
  `WideGlyphRule` switch was deleted as dead configuration. Every fix was gated on callgrind Ir
  (timed runs were unusable on a loaded machine): text modes within 0.3%, the worst line edit
  `el0` +3.6% (one role test per popped blank, explained); a later quiet-machine timed pass
  found nothing past 15%, the two fixed ECH/EL operations being +12% and +9% because they now
  blank one more cell.
- A glyph half displaced by an overwrite is blanked with default attributes; xterm keeps the
  cell's attributes and kitty agrees. Which cells are blanked already matches; the attribute
  difference was fixed with the pending-wrap work.

---

## FREC Compressed Blocks (Task 210)

The format is in `FREC_FORMAT.md` (version 3). These are the reasons.

- **Why compress, and what.** A short nvim session recorded about 3 MB and images through the PTY
  grow a file fast; recordings are meant to be attached to bug reports. Measured with CPython zlib
  on 1 MiB blocks of colour `git log -p`: level 1 3.2x at 165 MB/s, level 6 3.9x at 56 MB/s,
  level 9 3.9x at 25 MB/s. Real writer, level 1: PTY output 4.24 to 0.99 MB, TUI redraw 5.38 to
  1.42 MB.
- **Deflate through `flate2`, zlib-wrapped per block (maintainer).** LZ4 (already used for
  scrollback) was rejected for the recording: Python's standard library reads zlib, so
  `sequence_decoder.py` and anyone decoding a recording needs no new package, and the Adler-32
  gives a free per-block check.
- **One block per seek-index entry, not one stream with full-flush points.** A single stream is
  harder to read in Python, and one damaged byte would lose everything after it. A block holds
  whole events and closes at 1 s of recording time, 1 MiB raw, 1 s of idle wall time (so an idle
  session reaches disk within about a second), a flush request, or finalisation. An event larger
  than 1 MiB gets its own block.
- **Level 1, always on, no option (maintainer).** The PTY thread never compresses; the writer
  thread does, and a slower writer drops events under a flood. Level 6 would have to reach twice
  the flood-pipeline byte rate to justify itself: the level 1 writer ran 284 / 199 MiB/s (text /
  TUI) against a 53.5 MiB/s flood, level 6 38 / 29 MiB/s. Level 1 stayed. `emit` cost on the PTY
  thread was unchanged (callgrind 185.227M vs 185.223M Ir).
- **Version 3 with `Flags` bit 0, strict readers.** The version had to bump because an old Rust
  reader ignores `Flags` and would misparse a compressed v2 file. "v3 with bit 0 clear means
  stored blocks" was rejected: no writer would emit them, so it would be a reader path only tests
  exercise. Readers reject a v3 file with bit 0 clear or any other bit set. Rust reads v2 and v3,
  Python v1 to v3.
- **Reader bounds (trust boundary).** A block's `raw_len` is capped at 144 MiB: one event can be
  a 64 MiB clipboard paste, and a `Vec<u8>` is a MessagePack array of integers, so a high-byte
  paste encodes to about 128 MiB. Inflation reads one byte past
  `raw_len` and must produce exactly `raw_len`. The Rust parser also keeps a total budget
  (`ParseLimits`, 1 GiB default) because it holds every event in memory; the Python decoder works
  block by block and needs no total. For v3 the reader also requires the footer's event count,
  one seek entry per block with the block header's offset and first timestamp, the index ending
  exactly at the footer, and each record's type byte matching its payload variant. v2 is not
  tightened.
- **Dropped events are counted in the footer** (`dropped_events`, 36-byte footer). A full channel
  used to drop with no trace and compression makes a slower writer likelier; adding the field
  later would have needed a v4. A write error stops writing, counts the open block and every
  later event as dropped, and writes no footer.
- **Finishing a recording.** Before this, a normal exit threw the writer's join handle away, so
  the footer, seek index and up to 8 KiB of events could be lost. `normal_run` stores `None` in
  the recording swap after the GUI returns and `finish_recordings` waits on every live writer
  until one shared 2 s deadline. A panic hook (chained to the previous hook, never panicking
  itself) closes and writes every open block through a process-wide registry of control channels,
  but writes **no footer**: under `unwind` the application can keep running after a thread
  panics, so a crash file is a footer-less v3 prefix, which Python decodes block by block and the
  Rust parser rejects.
- **A writer that failed is never reported as finished.** The exit guard reports `Failed` unless
  the footer was written. A process-wide failed-writer count is incremented (Release) before the
  guard deregisters and read (Acquire) only after waiting on every writer snapshotted, so every
  failure is seen.
  The count is never reset in production: a failed recording replaced by a good one still
  reports at quit, because the first file is still broken.
- **macOS Cmd+Q never returns from `gui::run`**: winit's default menu calls `terminate:` and
  Cocoa calls `exit()`. The windowing layer's `exiting` forwards to an `App` hook that runs the
  same bounded finish, through a helper that runs once per process; the call after `gui::run` is
  the backstop.
- **Fuzzing.** `frec_parse` runs the parser under a small budget and asserts a success there is
  the identical success under the default; the structured `frec_blocks` target builds a valid v3
  file around its input and breaks the framing on purpose. Oracle: with framing intact, exactly
  the written records (or a failure when a block is not whole records); with framing broken, it
  never parses.

---

## Click to Move the Cursor at a Prompt: Gating and Rejected Designs (Task 211)

The marker options, the private `CSI 64976 u` / `64977 u` pair and the residuals are in "The OSC
133 marker convention". The decisions behind them:

- **Sources.** The semantic-prompts proposal defines `cl=` (a terminal may treat any value as
  `line`), kitty's documentation defines `click_events=1|2`. kitty's terminal code was read only
  as tie-breaker for gating and the click-event bytes; nothing copied (GPLv3). `click_events` wins
  when both are present, as the shell then handles clicks itself.
- **Only prompts that ask are clickable, with a setting to turn it off.** Acting on every marked
  prompt (kitty) would send keystrokes to programs that never said arrows move their cursor.
  `[shell_integration] click_to_move_cursor` (default true) covers every emitter, fish's native
  request included, because the click sends input the user did not type.
- **What counts as a click.** A left press and release on the same cell, no modifier, not
  dismissing a selection, not part of a double or triple click, the pane active with its child
  running, mouse reporting off (also off while scrolled back), the view at the live bottom, the
  primary screen, the cursor shown, and a prompt target present. A press within 1.5 double-click
  intervals of the window gaining focus does nothing (kitty's tie-breaker), and every pane records
  the focus gain, not only the active one. "Same cell" means anchor equals end, so a drag away and
  back still counts; kitty treats any drag as no click.
- **The target lives on the PTY thread and is published as a `Copy` value.** Each primary,
  secondary or continuation `A`/`N` replaces it (an `A` with neither option clears it, as kitty
  resets options per `A`; a repeated `A` still updates the row; `k=r` leaves it); `B`/`I` records
  the input start; `C`, `D` and RIS clear it, DECSTR keeps it. It is remapped through every reflow,
  blank-row drop and splice, and the GUI ignores it when the row is gone or on the alternate
  screen. The snapshot also carries the cursor's `WrapState`, since a cursor holding a pending
  wrap is otherwise indistinguishable from one on the last column. `B` with a pending wrap is
  recorded one past the last column.
- **Key mode is bounded to the cursor's logical line.** Positions count glyphs (a wide character,
  a cluster, a text-sizing span each count once), clamped to the input: not before `B`, not after
  the later of the cursor and the cell after the last non-blank glyph. Keys go through the pane's
  own key encoder as one `InputEvent::Key`, are never broadcast, and pass the input gate. A right
  prompt (zsh `RPROMPT`) is invisible to the clamp (`FUTURE_PLANS.md` B.71). freminal does not
  copy kitty's one-second bell mute.
- **Click events** send one SGR press `CSI < 0 ; col ; row M` through the S8C1T-aware introducer,
  whatever the mouse encoding; with `click_events=2` the row is relative to the prompt row.
- **The private pair, rejected alternatives.** `CSI <n> ~` was rejected because fish 4 drops an
  unknown one before bindings see it. Setting `CURSOR` directly in zsh was rejected (it splits
  clusters under `COMBINING_CHARS`); the dot-prefixed builtins `.backward-char` / `.forward-char`
  cannot be redefined, so a wrapping plugin (zsh-autosuggestions) is bypassed. zsh re-binds in
  the precmd hook so a later `bindkey -e/-v` cannot drop it. fish 4.1+ keeps `click_events=1` and
  places its own cursor. fish 3.1 to 4.0.x bind script functions that step over one `\X` cluster
  (`*-char-passive` moves by code point, so it was dropped); the whole buffer is measured with
  `string collect -N`, since a per-line split broke multi-line commands. fish below 3.1 erases
  user binds when its defaults install, so it keeps plain `cl=line`.
- **Shell tests drive the real scripts through a pty** with Right bound to a widget that inserts
  text: the private Right must move without inserting, plain `CSI C` must insert (the control).
  The GUI click logic is not fuzzable and is covered by unit tests over real snapshots.

---

## DECLRMM Confines a Scroll Only When the Margins Are Narrower Than the Screen (Task 213)

With DECLRMM on, a scroll is column-confined only when the left/right margins are narrower than
the screen (`declrmm_margins_are_partial()`), on both screens. With full-width margins the scroll
moves whole rows, as xterm's `xtermScroll` (`scroll_full_line`) does, whatever DECLRMM says. This
supersedes the "with DECLRMM enabled" wording in "DECSLRM Scroll Confinement and Half-Width Wrap".

- **One predicate, every site.** The slice scrolls, `region_wrap_scrolls_whole_rows`, the
  placement shifts for IL/DL, the placement scroll and the multicell row-width rule all ask it, so
  cells, placements and row metadata (DECDWL width, join) agree. A whole-row scroll's exposed rows
  take default attributes; only the column-confined fill takes the background (the BCE ruling).
  DECLRMM on with full margins therefore looks the same as DECLRMM off.
- **A full-screen region honours partial margins.** `bottom_scroll_feeds_scrollback` (primary,
  whole-screen region, margins not partial) replaces five separate full-screen tests. With partial
  margins an LF or autowrap at the bottom moves only the margin columns and saves nothing to
  scrollback, as xterm's `scrollInMargins` does. The confined path costs about
  180 Ir per cell, until Task 271 moved the cells in place.
- **IL and DL on the region's bottom row clear that row** (xterm clamps the amount to the rows
  left, clears, moves nothing), with the fill of the path taken. The slice primitives clear a
  one-row slice instead of skipping it; SU, SD, LF, RI and wraps on a one-row screen clear too.
  The cleared row keeps its slot's join, as xterm keeps the wrap flag on the line above, and the
  row below a whole-row blank starts a new logical line so reflow keeps the blank line. A blank
  row exposed at the bottom of a scroll up also starts a new line (xterm would continue the line
  above; xterm does not reflow, so the flag is invisible there).
- **Index and reverse index do nothing to the screen with the cursor outside narrower margins**
  (xterm's `xtermIndex` / `RevIndex` only move the cursor), and an autowrap whose text ran past
  the right margin to the screen edge stays on its row at the left margin. NEL indexes from the
  current column and then returns the carriage, not the reverse.
- **A refused text-sizing block must not change the screen.** `block_verdict_at` is read-only and
  runs before the wrap, so a block that is ignored (a scaled block over a double-width row) no
  longer scrolls margin columns or clears a pending wrap first.

---

## The OS Colour Preference Is a `ColorScheme` (Task 214)

The OS light/dark preference is carried as `ColorScheme` everywhere it is stored or passed
(`ThemeConfig::active_slug`, the per-window state, the Settings modal, `VisualPreview`), not a
`bool` and not a second two-valued enum: the theme code already took the OS preference as a
`ColorScheme`, so another type only adds a conversion at each seam. The type names a scheme, not
whose choice it is; field and parameter names (`os_color_scheme`) carry the source. Trap:
`ColorScheme::default()` is `Dark`, while the seeds that exist before a window does were light, so
they are an explicit `ColorScheme::Light`, never a default. When the OS reports nothing, egui's own
default applies as before.

---

## Website Hides a Stale Nightly (Task 216)

The release notifies the website before the next nightly exists, so a site build paired stable
v0.13.3 with a nightly built before it: the "Unreleased" changelog section listed what the release
had just shipped. The website's loader treats the nightly as absent when its manifest version is not
newer than the stable one under semver precedence (`0.13.3-beta.1` < `0.13.3`). The nightly links
and `/nightly/` pages vanish together and return with the first nightly after the post-release beta
bump. The data from both channels was correct; only the pairing was wrong, so no `site-data` schema
change was needed.

---

## Nightly Fuzz Keeps Crash Details (Task 217)

The nightly run once reported two crashes with only a bare `deadly signal` line. `cargo xtask fuzz`
in keep-going mode runs libFuzzer with `-fork=N -ignore_crashes=1`. In fork mode each job's output
goes to a temporary log. The parent copies back only lines containing `ERROR:` or
`runtime error:`, then deletes the log. A Rust panic message and its backtrace contain neither, so
both were lost, and a triage that replayed the inputs cleanly misjudged them. The crashes were real
and deterministic.

- **`xtask` is the fork-mode `argv[0]`.** Under keep-going, `xtask` starts the fuzz binary with
  `argv[0]` set to its own executable and two variables naming the real binary and a log directory.
  libFuzzer then runs every job through `xtask`'s worker mode, which runs the real binary and, on
  any non-clean end, copies the tail of the job log into the log directory and exits with the same
  code. The kept log is renamed after the artifact it produced. Caps: 64 logs per target per run,
  256 KiB each (the tail, where the panic is). Rejected: asking libFuzzer to keep logs (it cannot),
  and replacing the fork mode.
- **libFuzzer re-running `argv[0]` is undocumented, so a breakage detector is mandatory (R217.2).**
  Every worker invocation appends one byte to a counter file, `xtask` records the count, and a
  count of 0 raises a warning in the run, the summary and the findings issue. If the substitution
  cannot be set up, or the worker fails before starting the real binary, the binary runs as it
  would without the worker (`exec`). A worker never changes a job's exit code.
- **Logs are kept on Linux only.** libFuzzer's `>LOG` redirect is write-only. Reading it back needs
  `/proc/self/fd/N`, which opens the file anew; `/dev/fd/N` on macOS and the BSDs duplicates the
  descriptor and keeps the write-only mode, and `F_GETPATH` would need `unsafe`. Elsewhere the
  worker is not engaged and no warning is produced.
- **Replay runs inside the nightly job (R217.1).** `cargo xtask fuzz-triage` replays each new
  finding once, unforked, and writes a markdown fragment stating the outcome: reproduced,
  **did not reproduce**, replay failed, or not replayed. A separate job would need an artifact
  round trip and possibly a cold build. Caps: 50 findings and 300 s per run, new findings first,
  round-robin across targets so one noisy target cannot take every replay, slow units never
  replayed. A replay that outlives its limit is abandoned even if a grandchild holds the pipe.
- **Issue text is public, so it is scrubbed.** Fragments redact runner paths to `<repo>` and `~`,
  strip control and Unicode format characters, and fence quotes with a longer backtick run. Fuzz
  processes get `RUST_BACKTRACE=1` and never `GH_TOKEN`, `GITHUB_TOKEN` or the corpus token.
  `cargo xtask fuzz-issue-body` renders the issue body and run summary under a hard 60,000-byte
  cap (GitHub's limit is 65,536), with the closing text reserved.
- **One name rule in two places.** The workflow's finding-name check and `fuzz-triage` must accept
  exactly the same names (whole name at most 128 characters, a bare kind prefix is invalid), or a
  name the workflow counts as new but triage drops is never deduped and is reported every night. A
  test reads the workflow's pattern and checks it against the parser.

### Payload-in-log oracles judge the trace as rendered (Task 241)

A nightly `kitty_clipboard_session` failure was a false positive, not a leak. The parser's
recent-bytes trace renders non-printable bytes as `\xNN`, so a raw `0x14` followed by the data
marker's hex without its first digit rendered as a complete marker. The emulator was correct (it
redacts string sequences, OSC 5522 included).

- **One shared helper, `fuzz/src/log_spellings.rs`, for both session targets.** It judges raw
  fuzzer bytes the way `escape_sequence_for_log` renders them, calling it rather than copying it.
  It also judges the bytes with C0 and DEL removed (an OSC body drops them, so a needle can
  reassemble in a title or notification), breaks each needle's hex encoding (XTGETTCAP logs a
  hex-decoded name), and allows up to five leading characters from what precedes a raw feed in the
  trace (`5522h`, `x1bc` after RIS). Each replacement removes a match and creates none, so the loop
  ends after at most one pass per byte.
- **The log calls on the OSC 52, 99, 5113 and 5522 paths were audited**: none formats a payload,
  MIME name, path or password. The OSC 99 `i=` id is logged as a length. Notification backend error
  text from the daemon was the one open spot (fixed by Task 245; see "Notification Errors Are
  Logged by Kind").

---

## Shell Tests Isolated From the Host's /etc (Task 218)

Every test that starts a real shell must give the same result whatever the build host's system
startup files do. The trigger was a nix-darwin builder: nixpkgs bash reads `/etc/bashrc` before
`--rcfile` (the compile-time `SYS_BASHRC`), Nix builds on macOS have no filesystem sandbox, and
nix-darwin's file reassigns `PATH`, so a helper's fixture directory vanished. NixOS reproduces it
by unsetting `__NIXOS_SET_ENVIRONMENT_DONE` and its siblings. zsh reads `/etc/zshenv` even under
`-f` (zsh manual: "this cannot be overridden"), so zsh tests are exposed the same way; fish under
`--no-config` is not.

- **The test sets what it depends on after the host file ran.** The bash rcfile runs a fake host
  startup file, then sets `PATH` and clears prompt state (`PROMPT_COMMAND`, `PS0`, DEBUG/ERR/RETURN
  traps, `nounset`, `errexit`, `functrace`, aliases). zsh and fish `-c` commands set `PATH` first.
  Fixtures are found through `PATH`, never by absolute path.
- **Regression check without root or namespaces.** `HostStartup` writes one fake system file per
  shell, containing what nix-darwin's set-environment does, and the tests assert the normal result.
  It runs on every CI platform and in the Nix build. A real-`/etc` check was rejected:
  `unshare`/`bwrap` are not in the dev shells, Ubuntu 24.04 restricts user namespaces, and Darwin
  has none.
- **Host files that still run in tests are accepted** where nothing depends on them: a login
  bash's `SYS_BASH_LOGOUT` at exit, zsh's global `zshenv`.

### Tests do not wait for a named pipe to end (Task 273)

Six recording tests hung on macOS, each joined to a thread reading a named pipe to its end. macOS can lose
that end: if the last writer closes while a read has briefly let go of the lock, nothing wakes the reader
again. This was read from Apple's published source, and the hang was reproduced on Linux by forcing that
outcome; it was not run on a Mac. The tests hold the writer back in memory instead.

### Typos gate in CI (Task 242)

`typos` had stopped `cargo xtask ci` on `main` with nobody noticing: the pre-commit bundle runs
codespell, not typos, and no CI job ran `cargo xtask lint`, so `typos.toml` was read only by a
local `ci`, `lint` or `lint-typos`. CI's `build-and-check` job now runs `cargo xtask lint-typos`
inside its dev-shell step, so CI uses the same invocation and `typos.toml` as `cargo xtask lint`.

A repo-local typos pre-commit hook was rejected then and added later (Task 287), after a
misspelling inside a test name passed every hook and failed CI. It runs beside codespell and takes
no file names: the hooks' global exclusion list hides files that CI's run reads, and a path given
to `typos` explicitly ignores `typos.toml`, so only the same bare run over the whole tree is certain
to agree with CI.

Deliberate exceptions are allowed narrowly rather than ignored wholesale: the DECID mnemonic is
the allowed word `decid`, a clipboard test's `\x1b[31m` running into "app" is the ignored regex
`\[31mapp` rather than a word allowed everywhere, and only the escaped text-sizing exerciser
script is excluded as a file. Real misspellings are corrected, never allowed, so the same words
are still reported in any other text. A broader escape-sequence regex in place of the exerciser
exclusion was considered and not taken.

---

## Line-Size Controls, DECLRMM and Friends (Task 220)

DEC and xterm treat double-size lines and left/right margins as mutually exclusive. The rules, in
order of authority: the VT510 manual, then xterm's code (`doublechr.c`, `charproc.c`).

- **The four line-size controls (`ESC # 3/4/5/6`) do nothing while DECLRMM is set** (R220.1). The
  VT510 DECLRMM page names DECDWL and DECDHL; DECSWL follows xterm's `repaint_line`, since the
  manual is silent.
- **Setting DECLRMM makes every row of the active screen single size** (R220.2), on every
  `CSI ? 69 h`, including one that is already set and an XTRESTORE restoring it set. The bottom row
  is included: the manual says "all line attributes", and xterm's `row < max_row` loop is a slip
  against it. Scrollback rows and the parked screen keep their sizes (xterm walks the current
  screen only), which is why a double line under DECLRMM stays reachable: a double row parked by
  `?47`/`?1047`/`?1049`, or a scrollback row pulled back by a resize. The width-with-margins
  handling ported from xterm's `dotext` stays live for that reason. Cursor and wrap state are
  untouched.
- **The raw buffer primitives keep their meaning** (R220.4). `set_cursor_line_width` and
  `set_declrmm` are unchanged, because many buffer tests and the `multicell_ops` fuzz driver build
  double lines under margins. The handler applies the rule: it gates the four controls and pairs
  `?69h` with `Buffer::reset_line_sizes`. Fuzz oracles need no rule: every state they build is
  reachable from bytes.
- **DECALN** resets line sizes (bottom row included), left/right margins, origin mode and the SGR
  rendition (bold, faint, italic, every underline style, blink, inverse, strikethrough), keeping
  colours, the underline colour and the OSC 8 link (R220.3, R220.6). xterm also drops its
  direct-colour flags, turning a 24-bit colour into a palette index; that is a storage side
  effect, not copied.
- **DECCOLM** resets line sizes and left/right margins on every switch, same width or not (R220.7),
  and turns DECLRMM off (R220.8): the VT510 DECCOLM page is explicit, while xterm's code leaves it
  alone and calls the DEC pseudo-code inconsistent. The manual wins; the difference is recorded in
  the `dec-mode-3` entry. A same-width switch keeps origin mode (R220.10, xterm).
- **XTRESTORE of `?3` is xterm's, not a DECCOLM** (R220.9): with `?40` set it clears and homes, and
  only a width change resizes, which resets every margin and origin mode. At the same width margins,
  double lines, DECLRMM and DECOM survive. A width-changing restore resizes before clearing,
  because the reflow can bring scrollback rows into the window, so only a clear after it leaves the
  screen blank (xterm clears first only because it does not reflow). The original reason, a cleared row
  still joined to scrollback, no longer arises: see "An Erase Ends a Soft Wrap" (Task 263).
- **`CSI s` follows DECLRMM, not its parameter count.** With DECLRMM set, `CSI s` with any
  parameters, including none, is DECSLRM (right defaults to the width; margins set and cursor
  homed only when right > left); with it reset only a bare `CSI s` saves the cursor (xterm
  `CASE_ANSI_SC`).
- **Mutations return `()`** and report through each row's dirty flag and epoch. `reset_line_sizes`
  follows that crate convention; changing it is its own decision.
- **Open:** a width-changing resize makes every double line single, because reflow does not carry
  `line_width`; how a double line reflows is a design decision (Task 318).

---

## Selection Units: Logical Lines and Word Characters (Tasks 221, 244)

A triple-click selects the whole logical line (every row joined by a soft wrap, including scrollback
and rows below a scrolled-back viewport) and a double-click word continues over a soft wrap.

- **The buffer already records the wrap** in `Row::join` (`RowJoin`), O(1) even for compacted or
  compressed rows. Copying already treats a soft wrap as one line, so the work was the selection's
  extent. The snapshot publishes `row_joins` (one per window row, a named enum, not a `bool`) and
  `join_below_window`. A join-only change does not bump a row epoch, so the vector is compared by
  value on every snapshot and the `Arc` is reused when equal.
- **Off-window units are resolved on demand, never per snapshot (R221.6).** A per-snapshot edge walk
  measured up to ~11.6 ms on a 10,024-row wrapped line (word walks ~5.8 ms each way). A
  cross-snapshot cache would need a counter bumped on every scrollback-touching operation, and
  scrollback rows change through reflow, ED 3, RIS, eviction, compression and resize (a height
  change moves rows between scrollback and screen). The GUI highlights the visible part at once and
  sends `InputEvent::ResolveSelectionUnit` only when the unit reaches the window edge; the PTY
  thread resolves it, translating through any reflow since, and answers in the next snapshot. The
  click and the drag's moving edge have separate request and answer slots, so neither overwrites
  the other. An answer applies only if its request is still pending. Rejected: a blocking round
  trip (a click would lag a frame) and a symbolic "to line start" endpoint (it would touch
  extraction, PRIMARY and the renderer). The cost: a copy in the same frame as the click copies only
  the part in view.
- **Line extent (R221.3).** Start at column 0 of the first row (xterm `cutToBeginningOfLine`, so
  indentation survives), end at the last non-blank cell (kitty), and no trailing newline, so a
  paste into a shell does not run the line. Following kitty, the walk enters scrollback in both
  directions; xterm stops at the screen only because of its storage. A selection that holds text is
  kept even when it is one cell, and only an all-blank unit collapses on release (R221.7).
- **One word predicate for both walks, in `freminal-common`.** The GUI walk and the buffer's
  whole-word walk must agree, so the rule lives next to `TChar` and the snapshot carries the
  buffer's `Arc<WordCharacters>`; the GUI reads the set from there, not from its own config, so
  both stay consistent while an Apply is in flight.
- **Word model is kitty's (R244.1-R244.5).** A word is a run of Unicode letters or numbers (General
  Category L or N, tested on the cell's first code point, from a generated table at the version the
  other tables use) plus `[selection] word_characters` (default kitty's `@-./_~?&=%+#`). A `:`
  counts when the next two cells are `//`, so URLs select whole. `word_characters_forward`
  (kitty's `select_by_word_characters_forward`) replaces the main set for cells right of the click
  and rows below; empty means the main set. Freminal differs from kitty in one place: a double-click
  on a non-word cell selects that cell. The keys change no pixel, so they apply on Apply and are
  not part of the visual preview. Sets are capped at 256 distinct characters.
- **A word crosses a wrap only where copy would not pad.** _Since Task 263 an ECH or DCH in the upper row ends the
  wrap, so copy gives two lines there. An EL 0 past column 0 keeps it, so what follows still holds for
  that, the limitation included. See "An Erase Ends a Soft Wrap"._ An erase leaves the upper row's tail
  unstored, and copy pads the gap with spaces; xterm clears the wrap flag when the right part is
  erased. One rule, `wrap_gap_joins` in `freminal-common`, serves copy and both walks: a short row
  joins unless the gap is smaller than the next row's first entry and that entry is a wide head or
  a text-sizing block's top-left cell. Limitation: an erase just before such an entry that then
  wrapped is indistinguishable from the entry's own gap.
- **Word walks cost O(cells)**, line walks O(rows): a word continues over a row only if the whole
  row is word characters. Walks read compressed and compacted rows in place without warming the
  decompaction memo (186.8 M to 79.1 M Ir on the worst case; about 60% of what is left is block
  decompression).
- **Streaming adapter** for the buffer walk holds back at most two cells after a candidate `:`,
  with the per-direction ASCII bitmap chosen once per row; its membership type is a named enum.

---

## Lib-Only Cross-Platform Check (Task 228)

A test-only item reached from non-test library code (`PlainSink::nowhere`, which exists outside
`test-utils` only on Linux and the BSDs) broke the macOS package build while every local gate
passed: `--all-targets` turns dev-dependency features (`test-utils`) on for the library, and
`check-macos` excludes `freminal` and `freminal-notify` (they need the Apple SDK).

- **The pass is `clippy --workspace --exclude xtask --lib --bins -D warnings`, default features.**
  Not `-p freminal`: a library deeper in the graph can have the same fault. Not `--all-features`
  or `--all-targets`: either turns every `test-utils` back on. `--workspace` is safe because no
  member enables a `test-utils` feature through a normal dependency; `xtask` is excluded because
  it never ships and its normal dependency is what unifies `freminal-common`'s `schema` on.
  `cfg(test)` is not part of the class: `--all-targets` still builds each library without it.
- **It runs from `check` (so CI's `check` matrix runs it natively on Linux, Windows and macOS,
  where it covers `freminal` with the real SDK), from `check-windows` (local cross target) and
  from `test_default_features` (local `ci`).** No new job or required check. `check-macos` is
  unchanged. It was proven by reintroducing the original call: only this pass failed.
- The first run flagged `default_block_size` and `UNKNOWN_SIZE_BLOCK_SIZE` as dead off unix: their
  only non-test caller is the rsync basis, which needs a link count and device and inode of an
  open handle, which `std` offers on unix only. They carry
  `#[cfg(any(unix, test, feature = "test-utils"))]`, with no `#[allow(dead_code)]`.

---

## Recording Layout Changes (Task 259)

The events are in `FREC_FORMAT.md` ("Following the layout"). These are the reasons.

- **One event carries a window's whole resulting layout** (`WindowLayout`), written when the live tree differs from
  the last one recorded. The alternative was an event per action.
  - An action such as moving a pane would make every reader reimplement Freminal's tree operations, and a test that
    did the same would share their faults.
  - The recorder drops events when its queue is full. A lost action leaves the tree wrong from then on; a lost layout
    is repaired by the next one.
  - About 25 places change the tree. Comparing needs no call at any of them, so a new one cannot be forgotten. Six
    event types defined for single changes had never been written by any code, which is how the gap arose.
- **What that gives up:** the cause of a change is not in the file, and a change undone within a frame is not seen.
- **`LayoutRecorder` is an `Option` that is `Some` only while recording.** With no recording there is nothing to
  compare with, so no tree is read. It must never hold a `RecordingHandle`: stopping waits until every handle is gone.
- **Recording starts and stops at the end of a frame.** The window being drawn is out of the window map during its
  frame, so a header built there lacked the window the user started the recording in.
- **The format stays at version 3.** A version change makes readers refuse the whole file, while an unknown event type
  can be stepped over.
- **A reset that does nothing is not recorded.** A recording that claims a reset that did not happen misleads, which is
  worse than one that lacks it.

---

## Finishing a Recording on Fatal Exits (Task 234)

Recordings are finished after `gui::run` returns, from the event loop's exit and from the panic
hook. Seven GUI paths call `std::process::exit(1)` directly (a font manager or font rebuild
failing, the shell failing to start) and skipped both, so the file had no footer and lost up to
about two seconds of events. Every one now calls `recording_exit::exit_fatally(code) -> !`.

- **One shared helper, not routing through the event loop.** Making five widget methods and their
  callers fallible would have been a font-handling refactor for a recording fix. The helper
  finishes through the same `Once` and 2 s bound as a normal quit. The widget has no swap, so
  `normal_run` registers the application's swap once in a process-wide `OnceLock`; it is the same
  `Arc` the GUI and PTY threads hold, so clearing it releases the handles and the footer is
  written. A process-wide slot is acceptable because the writer registry it pairs with is already
  process-wide. With no registered swap the helper only flushes the open block.
- **Exits that are left alone.** The three in `main.rs` run before any recording can exist.
  `freminal-windowing`'s `pick_best_config` exit cannot reach the helper, and glutin's contract
  rules it out once a display exists.
- **A writer publishes its health.** `RecordingHealth { Writing, Failed }` lives in an `Arc` shared
  by the handle clones, the join handle and the writer, per recording (a new recording after a
  failed one starts `Writing`). It is marked at the header write, the first failed block write,
  a failed finalize and a panic. "The writer exited" is not usable as the signal: after a block
  failure the writer keeps draining and discarding until every sender is gone.
- **Poll plus wake.** The GUI polls once per `update()`; the handle also takes a wake callback,
  run once when health first becomes `Failed` (immediately if registered afterwards). The wake
  runs under `catch_unwind` after the writer's `done` is sent, and must not block or panic. It
  is `NotifyWake::broadcast_waker()`, which repaints every live terminal window, because the
  single-target waker reaches the last-rendered window, and a minimized one would notice the
  failure while no visible window announced it.
- **What the user sees.** The swap is cleared, the toggle goes off, and an error toast in the
  recording category ("Recording failed", centred) shows the path when the GUI knows it (not for
  `--recording-path`). `routing_recording = "disabled"` silences the toast, not the toggle. The
  writer's error text stays in the log. A withheld or Settings window still notices the failure,
  but the toast waits (`RecordingFailureNotice`) for a window that draws the stack, since a
  toast's lifetime starts when it is pushed. A failure in the final drain or footer is reported
  from the join handle's health, not as "Saved to".
- **The failed writer is never joined while the GUI holds a sender clone**: it keeps draining until
  every sender drops, so joining froze `update()` on a full disk. The join handle is detached; the
  quit finish waits for it.
- **No fuzzing**: only local I/O failures reach these paths. The end-to-end fatal-error run is a
  manual check, not a merge gate (maintainer).

---

## Mouse Reporting Edge Cases (Task 243)

Facts from xterm `button.c` (`EditorButton`, `SendMousePosition`) and the maintainer rulings.

- **Hover motion** (`?1003`, no button held) is button code 3 plus 32 for motion, final byte `M`:
  `CSI < 35 ; x ; y M` under SGR and SGR-pixel, `CSI M` with `C` under default and `?1005`.
  freminal had sent the last button's code with `m`. The encoder takes a private `ButtonReport`
  enum (press, release, drag, hover) in place of two bool parameters.
- **A release is reported only for a press the pane reported** (R243.1), tracked per pane and
  button in `ReportedPresses` (`Reported`, `ReleasePending`). Unpaired releases came from a press
  on chrome (a toast, the menu bar), a suppressed frame, another pane, scrolled-back view,
  before tracking was on, or Shift+right-click. An unpaired release sends nothing and falls
  through to the terminal's own handling, so a selection begun while tracking was off still ends.
  The record is not cleared when the pointer leaves, because winit delivers a held button's
  release after the pointer leaves and returns. Panes not run in a frame (hidden tab, zoom) forget.
- **A pane that forgets a reported press sends the paired release** (R243.3), at the last
  position reported to the program (kept apart from the hover baseline, which presence loss
  clears), unless tracking was turned off or the program exited. xterm drops such a release (it
  rejects out-of-text-area button events), but the pane switch and overlay cases have no xterm
  counterpart and a program stuck with a held button is worse (the recommendation was no change;
  the maintainer ruled otherwise). The synthetic release carries no modifier bits: it exists only
  to unstick the button, the modifiers held when the press is forgotten belong to no gesture, and
  the pane keeps none from its last report.
- **Drag motion is reported only for a reported press** of that pane (the gate reads the pane's
  own records, so the pane-switch case needs no press-pane payload). Motion before the frame
  that reports the press is held and replayed after the press report. Every button report sent,
  press, release or wheel, moves the motion baseline (xterm records the position after every
  report). X10 (`?9`) press reports carry no modifier bits.
- **Reset Terminal on a held pane** (its program exited) raises a freminal toast, routed
  Toast/Disabled through `FreminalToastCategory::HeldPaneReset`
  and `routing_held_pane_reset`. The PTY-side guard stays. The refusal carries the pane's id into
  a per-window list drained after the frame's deferred actions, because re-resolving the active
  pane could reset a pane the user did not target; one toast per pane, shown only in the window
  holding the pane (`ToastReach::OriginWindow`).
- No fuzz target changes: no program byte reaches these GUI-thread paths.

---

## Notification Errors Are Logged by Kind (Task 245)

A D-Bus error reply carries a name and a description that the daemon chooses, so a daemon that
echoed a notification's title or body there would put notification text in a freminal log line,
against the payload-free-logs rule (`freminal-trust-boundary`). Every `freminal-notify` site that
logs a library error goes through `LoggedError` in `error_log.rs`, a value made only of fixed
text and numbers.

- **A cap is not enough.** A description capped at N characters still holds the first N characters
  of an echoed title, so the helper logs the description's _length_ only. Read in source: mako
  fails with errno texts, dunst echoes caller input in its own control-method errors, and GNOME
  Shell returns JavaScript exception messages that can quote values. No daemon is known to echo a
  `Notify`'s text, but nothing stops one.
- **The name allowlist is an exact list**, the names the D-Bus specification defines (the set
  zbus's `fdo::Error` maps). A prefix match would let a daemon choose
  `org.freedesktop.DBus.Error.SecretTitle`. The Desktop Notifications Specification defines no
  error names, so dunst's `org.freedesktop.Notifications.Error` logs the fixed fallback. A test
  checks that every allowlisted name arrives from zbus as an `FDO` error.
- **`notify-rust` keeps its error kind private**, so macOS logs a fixed kind. Windows logs an
  HRESULT or a `std::io::ErrorKind` and OS code.
- **Library log records are capped too.** `tracing-subscriber`'s default `tracing-log` bridge
  forwards the `log` crate, and `notify-rust` logs the whole notification at trace on macOS.
  `notification_library_cap()` (`freminal/src/notification_log_cap.rs`) is a per-layer filter that
  drops `notify_rust` and `mac_notification_sys` records below warn under any `RUST_LOG` and with
  `--show-all-debug`. It is a separate filter, not an `EnvFilter` directive, because a more
  specific `RUST_LOG` directive (`notify_rust::macos=trace`) would override an added
  `notify_rust=warn`. The framework silencers are noise controls that `--show-all-debug` lifts;
  this cap is a trust-boundary rule and is never lifted. zbus prints messages through `Debug`,
  which shows the body's signature, not its contents, so it keeps its existing silencer.
- **Unchanged:** thread-spawn `io::Error`, icon temp-file errors and the crossbeam send error carry
  OS or fixed text that no daemon or terminal program chose.
- **Tests.** Log-capture tests per call site run against the fake daemon, which can refuse a
  member with an error whose name and description hold a marker; real `log::Record`s go through
  `tracing_log::format_trace`, which checks `enabled` against the record's own `log` target.
  Connection-close failures are not driven: a production seam only for log coverage of identical
  calls costs more than it protects. `check-macos` excludes `freminal-notify`, so macOS-only lines
  compile only on the macOS CI job.

---

## Erasing a Text-Sizing Block Erases It Whole, History Included (Tasks 246, 249, 251)

The kitty page says IL, DL, ICH, DCH, ECH, EL and ED erase any multi-line character they touch,
and is silent on the scrollback. freminal's choice (maintainer, R246.1, R246.5, R249.1): **every
control that erases or takes apart a block erases all of it, scrollback rows included**, so a
block never leaves a remnant in the history. This covers line moves (SD, RI, SU/LF in a region
below row 0, IL, DL, unscroll's fallback, the splice seam), cell edits (ICH, DCH, ECH, EL, ED
0/1/2, IRM), DECDWL/DECDHL, the take-apart before ordinary text or a widened pair, and the
restore of saved screen rows. That last path is driven only by Reset Terminal putting the open
prompt back at the top of the cleared screen. Not erasers: ED 22 (moves the screen into the history
whole) and the resize paths.

**ED 3 was on that second list and has been taken off it** (R276.8, maintainer, 2027-01-02). R246 and
R249 left it out because it only drops history. But a block that straddles the history and the
screen then loses its upper rows and keeps the lower ones, which is the remnant those same rulings
forbid. Where the two statements meet, "a block never leaves a remnant" wins, so the earlier ruling
is narrowed and ED 3 erases the whole block. kitty's page does not settle it: it speaks of the erased
region of the screen and says nothing of the history. On the primary screen
`Buffer::erase_scrollback` erases such a block through `erase_blocks_crossing_seam` before it drops
the history.

- **One blanking path.** Every eraser goes through `blank_tall_block_from`, which starts at the
  block's top row (or a caller's first row) and decompresses each row as it goes;
  `erase_tall_block_whole` is its whole-block form. The earlier blanker that covered screen rows
  only was removed rather than kept for one caller (R249.2). A block whose top row was evicted keeps only its lower rows, and erasing it
  erases what is left. A blanked row is marked dirty so a scrolled-back view re-flattens.
- **Erased history cells take the erase tag** (current background, BCE), as on-screen erasures do:
  one erase rule for every row of a block, not a default tag above the window (R246.4).
- **Text cannot tear a straddler.** Ordinary text meeting a lower row skips past the block (the
  spec's overwrite rule 4), and an OSC 66 block drawn over a straddler meets it on its top row
  too. Only a VS16-widened pair written left of a lower row reaches it; it now takes the block
  apart on every row, a choice the spec does not cover.
- **Fuzz oracle.** `straddling_tear.rs` runs after every operation that may erase a straddler and
  requires a block whose top-left cell was in history to be whole or gone from every row. When the
  top row itself has left the buffer, eviction at the scrollback limit may leave the lower rows,
  and ED 3 may not (`TopRowLoss`). The structure oracle's excuses for straddlers
  (`StraddlesHistory`, `LowerRows::MayBeLost`) existed only because edits used to leave rows
  behind; they were removed. `TopRowsEvicted` stays, since eviction legitimately leaves lower
  rows. The `BlockPastBottom` fuzz finding was an EL leaving a block in history.

---

## Seeded Paste Password for the Clipboard Fuzz Harness (Task 247)

A nightly finding involving an OSC 5522 paste event could not replay, because the paste password
came from the OS random source. The kitty spec says the terminal should send a one-time password
(`pw`, base64) and says nothing about how it is generated; freminal's own rules (16 bytes of OS
randomness, single use, scoped, short lived, constant-time compare, no event if the source fails)
are unchanged in release builds.

- `PasteRandomSource` is an enum: `System` (default) and, only under `test-utils`, `Seeded`
  (SplitMix64, no new dependency; its state is an `AtomicU64` so `PasteTokens` stays
  `Send + Sync` in every feature set). Without `test-utils` the seam does not exist.
- The source lives in `PasteTokens`, which is created once with the handler and never replaced:
  RIS, DECSTR and `?5522 l` clear passwords and the held event but leave the source, so a harness
  stays seeded after a reset. Both draw points read the source in place; an earlier take-and-
  restore left `System` standing during a paced reply stream.
- `Session::run_input` decodes, seeds from an FNV-1a hash of the whole fuzz input and runs; the
  fuzz target and the library tests that replay committed inputs both use it, so a regression
  replays under the password it was found with.

---

## Sender-Supplied Times and Durations Must Not Panic (Tasks 248, 252)

- A file-transfer symlink's `mod=` is converted with a checked split (`div_euclid` /
  `rem_euclid` by 10^9, `conv2`, the non-panicking `TimeSpec::new`) and skipped when the platform
  `timespec` cannot hold it, as the file and directory paths already skip a time `SystemTime`
  cannot hold. The kitty page is silent on out-of-range times, so this is not a protocol choice:
  no reply changes and the session still commits. The `file_transfer_session` target gets no new
  oracle: "the link's stored mtime equals the request" would depend on each file system's range
  and precision, and the spec allows the closest approximation, so it would be flaky, not a check.
- The same audit found that a config `duration_threshold_secs = inf` panicked the GUI
  (`Duration::from_secs_f32`). `CommandBlocksConfig::duration_threshold` uses the `try_` form, and
  an infinite or too-large value means `Duration::MAX`, so no block reaches it.
- Rule from a flaky test: a test asserting the _absence_ of a value must not rely on process-wide
  counters (`PlacementsGeneration` and the command-block generation advance across every handler
  in a test binary; a debug-output check for `"83,\n"` failed only when parallel tests landed on
  83). Assert on the payload's own byte run instead.

---

## Unscroll Removes an Image Whose Origin Would Precede Row 0 (Tasks 253, 250)

Unscroll keeps an image straddling the window's top on its screen rows by moving its origin up
by the splice's shift. When the new origin would be before the first row the session ever
numbered (the primary namespace starts at 0 and is never reset), `RowNumber::checked_offset`
returns `None` and the placement is removed, though part of it was on screen. kitty's image rows
can be negative, so it keeps the image. Ruled R253.1 (maintainer): **document the removal now as
a difference from kitty, and represent the position properly later** (Task 332, which
covers reflow and the placement fallback too). Rejected for now: keeping the image at origin
row 0 with its bottom rows cut, which shows the wrong rows. The fuzz oracle excuses a
missing straddler only when the shifted origin cannot be numbered. Only an image placed in the
session's first rows can reach it.

---

## Escape-Sequence Audit: Code Rulings (Task 254)

A read-only audit of `docs/vt/` against the code produced these rulings. xterm is the tie-breaker
unless noted; each behaviour is on its `docs/vt/` entry, so only the reasons are here.

- **OSC query replies end with the query's terminator** (BEL answered with BEL, ST with ST), as
  xterm does (R254.2). Paced streams (OSC 5113, 5522) keep ST, because both kitty specs write
  them with ST and they answer many packets; unsolicited OSC 99 activation, close and alive
  reports are not query replies and keep ST (R254.8). `OscTerminator` rides on the reply-capable
  variants, `WindowManipulation::QueryClipboard` and `GuiReply::Clipboard`, whose `selection` became
  `Box<str>` to hold `InputEvent` within its 56-byte cap. The fuzz oracle cannot see the query,
  so its BEL check goes quiet once any BEL was fed (a tmux-wrapped query is answered when the DCS
  ends, possibly in a later chunk); exact pairing is covered by integration tests.
- **DA1 answers `?65;1;4;17;18;22c`**: printer (2) and selective erase (6) dropped, because
  neither is implemented (R254.3). 17 stays and is backed by DECRQM, DECRQSS, DECRQPSR and DECRSPS
  (R254.10); 18 is DEC's windowing extension (the DECSLRM family), not XTWINOPS. DA2 reads only
  its first parameter, as xterm's `CASE_DA2`.
- **SOS and PM are consumed to ST** by a one-byte-state discard parser that stores nothing, so it
  needs no cap. It ends at ST, a bare ESC (which restarts an escape, as APC does), CAN or SUB. BEL
  does not end it (xterm rings the bell). Its body run is skipped in one step, and the arm lives
  out of line: in the hot `push_to_limit` match it cost +2–3 % Ir on plain text.
- **CAN and SUB cancel a CSI** (xterm routes both to `ResetState` in every table). SUB draws no
  error character, a deliberate difference from xterm's U+2426 (maintainer).
- **CSI counts saturate at 65535** (xterm's `MAX_I_PARAM`) instead of dropping the sequence, for
  cursor movement, DECSTBM and REP. The saturated count then follows the normal rules: CUB with
  reverse wrap cycles through the region, it does not land at the margin.
- **DECSTBM** applies defaults (missing or zero bottom is the last line, zero top is line 1); a
  region whose bottom is not below its top is ignored, with no cursor move, as xterm's
  `CASE_DECSTBM` (R254.9). Extra parameters are ignored.
- **CUU, CUD, CNL, CPL and VT52 `ESC A`/`ESC B` stop at the scroll margins** when the cursor is
  inside the region (xterm `CursorUp`/`CursorDown`, VT510).
- **`?1007` is honoured**: xterm's `alternateScroll` exists so wheel-to-arrows can be switched
  off. The mode defaults to set (Ghostty's default), so programs that never send it see no
  change; a reset stops the arrows (R254.5).
- **SGR 8/28 conceal** is implemented in `TextAttributes` bit 19 (any growth of `Cell` or `Row`
  was a hard stop; both are unchanged). A concealed cell draws its background, reverse video
  included, and no glyph or decoration; cursor, selection and URL hover are unaffected, and a
  neighbour joins frame edges only when visible. Copy still copies the text, as xterm does
  (R254.6, R254.7). terminfo declares `invis`; XTGETTCAP does not answer it, like `bold` and
  `blink`. DECCARA 0 clears conceal, where xterm's mask keeps it.
- **SGR 0 keeps an open OSC 8 link**; only `OSC 8 ;;`, DECSTR and RIS end it. The OSC 8 spec is
  silent; VTE (its author's implementation) and freminal's DECCARA and VT52 paths already kept it.
- **DECSCUSR above 6 changes nothing** (xterm has arms for 0 to 6 only). DECLL, DECSMBV, DECSCLM,
  the ANSI conformance levels and `?1015` get explicit debug-level ignore arms, so a program
  cannot trigger a warn; DECRQM answers 4 for the permanently reset ones. OSC 777 without the
  `notify;` prefix is dropped with a length-only debug log.

---

## Escape-Sequence Reference Data Rules (Task 255)

Decisions from the reference-data audit that apply to future entries:

- Reference-data-only fixes and code fixes are separate work, so an entry changed by a code fix is
  edited in that change.
- **`not-planned` is a maintainer decision.** An entry written without a ruling is `low` until
  ruled. Ruled `not-planned`: OSC 13-16, 18 and 113-116, 118, `apc-other`, `c1-other`,
  `esc-vt52-other`, `osc-other`. A combination with no meaning in any source is not a gap, so the
  `CSI > SP c` entry was removed. A deliberately ignored sequence is `stub` + `not-planned` and
  needs an explicit ignore arm; without one it falls to a warn-logging unknown arm.
- **Cite symbols, never line numbers or task numbers** in `internal_notes`; per-number ctlseqs
  anchors on OSC entries, each confirmed in the page. A source nothing cites is removed from the
  registry (DEC STD 070 returned once its PDF was read for DECRQPSR).
- **VT52 has one entry per escape.** In VT52 mode `save_and_clear_modes_for_vt52` clears DECAWM,
  `?45`, `?1045` and DECLRMM, and nothing can set them again (the table ignores `ESC [`, 8-bit C1
  is ANSI-only), so VT52 cursor motion stops at the edges. Clearing DECLRMM resets the
  left/right margins to full width; they are saved and `ESC <` restores them. The top/bottom
  scroll region (DECSTBM) is left as it is.

---

## Presentation and Terminal State Reports (Task 256)

DA1 attribute 17 ("terminal state interrogation") needs DECRQPSR (`CSI Ps $ w`) and its restore
half. DEC STD 070 and xterm define: Ps 1 DECCIR, Ps 2 DECTABSR, anything else ignored; reply
`DCS Ps $ u D..D ST`, S8C1T-aware and never tmux-wrapped (`freminal-reply-path`).

- **DECRQTSR, DECTSR, DECRSTS and the DECCTR colour table are not implemented** (R256.2). xterm
  itself implements none of them although it sends 17, and STD 070 says the DECTSR body is
  firmware dependent and software must not rely on it. A freminal-defined body would have no
  reader. `csi-decrqtsr` and `dcs-decrsts` are `stub` + `not-planned`; DECRSTS is recognised and
  consumed quietly. 17 is backed by xterm's set.
- **DECRSPS is implemented for both reports** (R256.1): it gives a program no power CSI, SGR,
  DECOM, SCS, HTS and TBC lack. Following xterm, a restore stops at the first invalid field and
  keeps what was applied, requires `Pp` = 1, bounds row and column, ignores `Satt` (no DECSCA),
  maps an unknown designator to ASCII (xterm's restore; freminal's SCS escape leaves the slot
  alone), and restores a pending wrap at any column, since xterm's DECLRMM reset leaves the wrap
  flag where it was. Tab restore accepts column 1 and any column of the width, so freminal's own
  report round-trips; xterm refuses column 1 and columns past 1024.
- **DECCIR** reports the absolute 1-based screen position whatever DECOM and DECLRMM say (unlike
  CPR), `Pp` always 1, `Scss` always `@` (no 96-character sets modelled), the pen's rendition (no
  concealment, as xterm's report). **The underline bit is set for any underline style** (R256.3),
  STD 070's "underline rendition selected"; xterm sets it only for SGR 4 and freminal cannot tell
  "4 then 21" from "21". A restore gives a single underline.
- **DECTABSR lists every stop inside the width, with no truncation** (R256.4); xterm truncates at
  26 because of its reply buffer, and a truncated list restored through DECRSPS would lose stops.
  The reply is bounded by the width and the byte-budgeted reply queue; an over-budget reply is
  counted as dropped without being built. A DECRSPS tab list is applied while scanning, never
  collected, because a 64 MiB body of `1/1/..` once allocated about 256 MiB.
- **Fuzz.** An oracle checks each reply's grammar, then restores it through DECRSPS and requires
  an identical second report (this found the pending-wrap deviation); a missing report must be
  explained by the dropped-reply counter or VT52, and DECRSPS must write nothing.

---

## Scrollback Search Runs Off the GUI Thread (Task 81)

Search used to match on the GUI thread, so a costly pattern stopped the window (0.59 s at 100,000 rows),
and cutting the text to search paused the terminal thread (0.21 s there).

- **The text is cut by one read-only walk** (`Buffer::search_text_corpus`) that restores no compacted or
  compressed row. The full flattens have no production caller left and are the reference it is checked
  against, in tests and in the `multicell_ops` fuzz target.
- **One search thread per pane with search open.** The newest query wins and an older scan stops at the next
  row. There is no time limit: a pattern that finds nothing can never reach a match cap, so only
  cancelling bounds the wait, and a slow pattern no longer blocks anything.
- **Limits** (`gui/search_engine.rs`): the newest 100,000 matches, 1,024 query characters, and 10 MiB and
  2 MiB for a compiled pattern. The 1 MiB that the OSC 99 filter uses was rejected: it refuses
  `(?i)\w{0,60}zq`, an ordinary pattern.
- **Matches are carried, not recomputed, when rows are renumbered.** The pane keeps the splices it has followed
  since its last request and brings late answers up to date through them. Only matches on or after the
  first renumbered row are visited, and only they count toward the work limit. What can still starve a
  search is `FUTURE_PLANS.md` B.66.
- **Refresh follows text, not size.** An `OutputGeneration` advances with each output batch and with each
  change made without one (clear, reset, resize, an allowed image). A corpus is stale when it is
  older than the snapshot; a newer one is not, whatever its size.
- **A tenth of the terminal thread at most.** The next corpus waits the larger of 0.25 s and ten times what the
  last one took to cut. After a re-wrap, or when search is closed with every request answered and opened
  again, only the ten times applies. None is asked for while one waits to be searched. The exception is a
  pane's first cut: its cost is unknown until it arrives, so closing and opening search before then can
  queue cuts, at most four requests a second.
- **Memory.** A hidden pane keeps at most one unread corpus: 21 MB at 10,000 full rows of 124 columns, 211 MB at
  100,000. Before the search thread finishes there can be two, or three after a renumbering (63 MB and
  633 MB). The limit is per pane, not for the application.
- **The bar** keeps what it showed for 0.2 s after an edit before it says "Searching…", so it does not flicker on
  every key. A refresh that finds the same matches shows nothing.

**Refuted: allocation as the cause of the uneven cutting times.** If it were, the reader that allocates far
less would have narrowed the relative spread. The time fell sharply and the spread did not; at 100,000 rows
it split into two groups, unexplained. Do not reopen the question without explaining the two groups.

Not done: matches across lines, and searching a whole tab or window.

---

## Presets (Task 78)

A preset is a named bundle of theme, shell, startup command, environment, bell and ligatures,
chosen when a tab or pane is opened or switched to on a live pane. It is called a preset because
`[chrome] profile` already means something else and "workspace" would read as a layout.

### Ligatures belong to a pane

The font belongs to the window, but ligatures belong to a pane: they change which glyphs are drawn
and not the size of a cell. Each pane's render cache records the mode its rows were shaped in and
clears itself when it is asked to draw in another, so no place that changes a setting has to
remember to invalidate anything.

The mode sets `liga`, `calt` and `clig` together (Task 80). `clig` has to be named, because `harfrust`
turns it on by default and "off" would otherwise leave some ligatures. `harfrust` turns it back on for
Khmer, whose spelling needs it, and `rlig`, the feature for required forms, is never touched.

A pane's mode can also be toggled by hand. One rule covers when that ends: an explicit choice about
the pane's configuration clears it. Three things are such a choice: a Settings Apply or a config
reload that changes the pane's configured value, and Switch Preset.

The toggle outranks a preview by design, so previewing and cancelling leave it alone. The gap that
remains is that an override equal to the configured value, which a toggle made during a preview can
leave behind, cannot be seen. The fix for that is to show the override, never to change the
precedence or to make Cancel clear it.

### Not a configuration layer

A preset is never merged into the live `Config`. A pane keeps the preset's name and what it
resolved to, and every place that applies a global setting to a pane asks the pane for its answer.
Merging was rejected for two reasons: config merging replaces whole sections, so a preset setting
one key would reset the rest of that section, and Settings Apply serialises the whole live config,
so a merged preset would be written into the user's global settings.

Only settings that belong to a pane are in. Font family, font size and opacity belong to the
window: one font manager's cell size sets the grid of every pane in it, and the window's fill and
clear colour use one opacity.

### Saved layouts hold the name only

A saved layout or session records each pane's preset name and none of its values. Values written
beside the name would win over later edits to the preset, and would copy `env` values into a
second file. The consequence is accepted: a pane switched to another preset is restored with that
preset's shell and environment, not those of the program that was running.

A restored session does not type a preset's command, since the user did not ask for those panes
just then. A split takes the focused pane's preset without the command, being a second shell and
not a second run of what the preset starts.

### One config file's presets replace another's

A later config file's `[presets]` replaces the earlier one's whole, as every section but
`[keybindings]` does. Merging by name breaks deleting: Settings Apply writes only the user's file,
so a deleted preset that came from the system file would be back at the next load. Merging would
first need a way to record a deletion. It follows that an empty `[presets]` is written, not left
out.

### Themes and backgrounds

Two panes of one window can have different themes. The chrome is therefore drawn in the window's
own theme, not the focused pane's, so that menus and tabs do not change colour with focus, and each
pane is told what colour lies beneath it and paints its own background when that differs.

That background reaches past the cells, over the pane's command-block gutter and the window's margin beside the pane, so
that no band of the window's colour is left around the text. It is the pane's actual background, not its preset's theme: a
program's OSC 11 colour counts, and a reversed screen (DECSCNM) reverses its band with it. That reversal is intended.
Colouring the margin after the focused pane was rejected, because it would change with focus and be wrong for the other
panes. Title bars, dividers and the margin beside them stay the window's.

Every theme sent to a running pane is built by one function (`theme_event` in the GUI's window
state), so the preset rules are applied in one place. A push that forgets them gives a preset pane
the global theme.

### Parse errors drop values and keep keys

A config or layout parse error gives the line and column, names the key when the file is valid TOML,
and never quotes the value: the
message reaches the log and a toast, and any value may be a secret. Keys are not secrets, and an
error with neither would be useless. This covers only what the parser reports. Validation runs on
values that loaded, and quotes some on purpose (an unknown theme name). Because a derived struct
can also be read from a list, `[presets]` and each preset are required to be tables: otherwise a
misplaced `env = ["..."]` would load as a theme name and be quoted. A new section that holds
secrets beside a value that validation quotes needs the same check. `Debug` is separate: a type
holding secrets needs its own. The rule for both, in any section: **names yes, values no**, for a field
such as `env` or `command`, whether or not today's example looks like a secret.

### A Settings editor refuses text it cannot accept

While an edited box holds something invalid, Apply, OK and the close prompt's Save refuse and point
to it, because saving would silently keep the old value. A value that came from the file and was
not edited is saved back as it was, even if the editor would refuse it, so that a config written by
hand or by Nix never has to be repaired in order to change another setting.

---

## Custom Themes and Theme Preview (Task 79)

A user's theme is a `[custom_themes.NAME]` table holding 22 colours. It can be named wherever a built-in
theme can.

### Interface colours are derived, never set

A custom theme sets only what a terminal shows. The colours of menus, tabs and windows are derived, with
main text forced to be readable (muted text keeps the lower limit it has under every theme), as are the
cursor and selection colours it leaves out. A theme that made the Settings window unusable could not be put
right from inside it. The cost is that a copy of a built-in theme which sets its interface colours can look
slightly different there.

### Themes are values, compared by palette

`SharedTheme` is a built-in `&'static` palette or an `Arc` to one built at run time. Leaking run-time palettes
would lose one for every frame of a slider drag. Two themes are compared by address and then by value, never
by name, because editing a colour keeps the name. Each custom theme's `Arc` is built once, when the config is
read or the theme is changed, so a lookup on a per-frame path costs one clone.

### A built-in name is refused in Settings and accepted on load

A config stops freminal only for something the user could have got wrong. A release that adds a built-in
theme with the name of a user's own is not that, and on Windows the user would see no error. So such a name
loads, with a warning in the log. Where it is the built-in's slug the user's theme is used.

### A preview says what each window shows

In `auto` mode windows can differ in their system preference, so a preview is either one theme pointed at, which
every window shows, or what a draft resolves to for each preference. It holds palettes, not names. There
is no separate revert: going back to what is committed ends the preview.

What is pointed at is previewed after it has stayed the same for 200 ms. Moving across a list that alternates
dark and light themes would otherwise flash every terminal, a photosensitivity risk. A pause of
200 ms settles what is pointed at, and a preview starts no sooner than 500 ms after the last change of what
is previewed. So any one second holds at most two starts and three
ends, apart from a theme the user newly chooses or edits, which shows at once. The limit is on the rate itself:
closing the routes to a flash one at a time was tried three times, and each time a review found another. A
test with random input checks it.

Only the user's own pointing starts a preview. One that ends for any other reason (Apply, Reload, a rename,
rows moving under a resting pointer) stays ended until the pointer moves or a list is used with keys. A longer
pause would not do: a key that repeats more slowly than the pause would still alternate two themes, and
slow repeat is an accessibility setting.

Settings writes only the user's file, and the `FREMINAL_CONFIG` file applied after it may name a theme the
user has just renamed. So a save is first checked against the files the next start would read, and refused,
naming the other file, if they would not load. If they load neither with the config already in use nor as they
are on disk, they were broken before, and the save goes ahead with a warning: an unrelated fault must not
stop every save. Both are asked, because a mistake made by hand in the user's file must not switch the check
off, and an edit made to both files since they were read must not be lost. After a refusal the files must load
before a save goes through, or a half-finished correction would count as broken before. A successful
Reload Config, or reopening Settings, ends that.

A missing theme does not fall back to a default, so a mistyped name is still reported at start.

### One Tab stop for each list

An inline list is one Tab stop with the arrow keys moving inside it. The 22 colours share one set of
controls for the same reason: a set for each would be about 150 stops. Rows in several lists have accessible
names that say which list they are in, which a screen reader can use once Task 89 connects egui's
accessibility tree to the platform.

---

## One Keyboard Owner per Frame (Tasks 78, 83, 260, 266, 267)

"Does the search bar have focus" and "does the history list have focus" used to be separate yes/no checks. Each was
right alone; together they could leave nobody with the keyboard, or two surfaces acting on one key.

- **One enum answers who has the keyboard** (`KeyboardOwner` in `gui/window_overlay.rs`), in a fixed order: dialogs, menus
  and drags; what is closing in this frame; a surface of the focused pane; a filterable list; the terminal. Of one
  pane's surfaces the one opened or clicked last wins, because typed text must go to what the user just opened.
- **The owner is drawn on top and gets the clicks.** Who gets keys, what is painted on top and what a click hits are
  moved together. A change to one must check the other two.
- **Overlays have one priority order, not pairs that yield to each other.** Two that yielded to one another would both
  hide and both still hold the keyboard. A `WindowOverlay` variant registers input suppression, chrome damage and
  covering in one place, and the compiler asks for every arm. **A surface of a pane has no such forcing**; it is
  registered by convention, so a new one is where this can still go wrong.
- **Dialogs do not ask for the owner.** They read keys while open; the owner is computed to agree with them.
- **Losing the keyboard is as delicate as gaining it.** A field is given up before it is drawn in the frame that
  loses it, or that frame's text still goes into it.

### A covered dialog answers nothing

A prompt opened over Save Layout let the dialog beneath still read keys: the Ctrl+Enter that confirmed the prompt also
saved the layout, over an existing file of that name, without asking. A covered dialog therefore reads no keys and
ignores clicks. It does **not** count as having lost the focus: the first wording said so, and tab rename, which treats
lost focus as cancel, threw the typed name away.

### Keys still held when a surface closes

The Enter that closes a list goes on repeating, and its repeats ran commands in the shell. One record per window
(`HeldKeys`) remembers presses that arrived while the terminal was held back, and drops their repeats and releases.
Dropping every repeat whose press the terminal never saw was rejected: that also drops a key already held when the
window gains the focus. For the same reason a repeat never chooses a list entry: a held Enter on "Load Layout…" would
load the first layout over every open tab. Close and paste prompts do not follow this yet (`FUTURE_PLANS.md` B.135).

A shortcut, text typed after it and Enter can arrive in one slow frame, before the surface the shortcut opens exists.
The text is passed on to that surface. **Enter, and everything after it, is dropped**, so nothing is confirmed on the
user's behalf. A new window cannot be handed text, so there the text is dropped too.

### One way to invoke an action

Scroll, fold, clear-scrollback and copy-output did nothing from a menu, because only the key path prepared the pane first
(newest snapshot, reflow followed). Menus, the palette and keys now share one path, and anything that invokes an action
by name later must use it. `ActionApplicability` is one-sided on purpose: `DoesNothing` is certain, while `Applies` may
still turn out to change nothing. `OnlyExplains` is an action that only says why it cannot act.

---

## Command Palette and Filterable Lists (Tasks 83, 293, 298)

- **The palette finds actions, not everything.** Layouts and presets keep their own lists.
- **An action that does not apply is greyed in place** and takes no highlight, click or Enter. Enter never moves on to the
  next match that does apply: that would run something other than what is shown.
- **One list is exhaustive and the other is not, on purpose.** `action_applicability` matches every `KeyAction`, so a new action
  has to answer. The palette's exclusions do not, so a new action appears there without an edit. Do not make them alike.
- **The palette closes when it loses the keyboard or the focused pane changes**; the other lists hide and return. Its rows
  mean the pane it was opened over, and a palette that is visible but does not react looks available and is not.
- **No history and no frecency.** They need storage and a decay rule, which nothing here has decided.
- **In a narrow window the shortcut is cut, not the label.** The label is what tells two actions apart.
- **The highlight rule is tested against a model.** Which row is highlighted as rows come, go or are filtered was fixed by
  hand five times, each fix right for the case its author had in mind. The test that settled it runs every sequence of
  up to three changes against a written model of the rule, and found a case five reviews had missed. Extend the
  model before adding one more example.
- **A test must not take one platform's text as the answer.** A width that cuts "Ctrl+Shift+T" does not cut macOS's
  "⌘⇧T", so the test searches for a width that cuts the shortcut instead of fixing one.

---

## Hints Mode (Task 82)

- **A link is never opened by its tag alone.** The address is always shown and Enter opens it, even when the text on
  screen equals the address. The first design opened those in one step. Review found three ways for the text to look
  right and be wrong: trailing characters concealed or in the background colour, a look-alike letter, and a row
  folded away. This is the same kind of cost as a consent prompt.
- **Detectors are written by hand, not with `regex`.** Iterating over all matches can cost the square of the length with
  that crate, by its own documentation, which is the fault just removed from URL detection.
- **Detectors are a registry**, so that a new kind is one variant and one entry. File paths are left out for the reasons
  in "Expanded Auto-Detection Declined".
- **New kinds are detected once, as the mode opens, on the GUI thread.** They serve hints alone, so detecting them as rows
  are flattened would charge every user for every changed row.
- **Tags never move.** Targets are held by `RowNumber` and tagged once. A tag that changes meaning under the user's
  fingers is worse than one that disappears.
- **Output does not close the mode.** The next key would otherwise go into the shell. This can be reversed if it proves
  wrong in use.
- **The text belongs to the program**, so the bytes searched, the targets and the link addresses compared each have a
  limit, and the footer says when one was reached. A target that runs past the window's edge gets no tag.

---

## Per-Pane Title Bars (Task 96)

- **Shown only in a tab with more than one pane on screen** (`PaneTitleBar::Split`, the default, or `Never`). A lone or
  zoomed pane has none, and neither has a pane too short to lose a row.
- **It takes a whole terminal row**, so every place that works out a pane's size has to agree: the render loop, the sizing of
  shown and hidden tabs, and the two estimates made when a pane is spawned. An estimate that forgets it costs each new
  pane a second resize.
- **No PID.** It is missing on some platforms and for a held pane.
- **The title's cost is bounded, because a program can send a new one every frame.** Cleaning reads about twice the
  characters that fit, and a folder path is searched again only when its first byte or its last 4,096 change.
- **Damage is bounded**: a changed title repaints that bar's old and new rectangle, never the window.

---

## Moving Panes From the Keyboard (Task 265)

- **Four directional moves cannot reach every arrangement.** They were chosen because they seemed to. A search over every
  arrangement gives all 4 of two panes, all 36 of three, and 480 of the 528 of four; the 48 missed are the 2x2 grids,
  because a move never splits a lone pane to make a new pair. A fifth action, "stack with neighbor", reaches all 528.
  i3 and sway have the same gap and fill it with `split`.
- **A move climbs to the nearest split on its own axis and enters the next item one level deep.** Ties go down or right,
  compared exactly: a tolerance would only move the places where ties occur.
- **Hover takes the focus only for a movement made over the panes as they now are.** That the pointer moved in this frame is
  not enough. A movement can arrive with something that changes the panes or the focus (a closed pane, a notification
  clicked, a layout), and judging it against what was there before undoes that change at once.

### The saved session is copied before something less replaces it

Auto-save writes to the file the last session is restored from. When that file could not be read, or some panes did not
start, the next save replaced the only record of the arrangement. It is now copied first, beside the original, and the
newest five copies are kept. The save as the last window closes is skipped only when a session was restored and the
programs of every restored pane, and of every pane still open, ended by themselves without ever receiving input. Skipping wrongly costs the changes since the last timed save;
saving wrongly costs the session.

---

## A Configured Shortcut Replaces the Default (Task 281)

A shortcut under `[keybindings]` used to be added to the default, so a combination the user believed free never reached
the program. What is bound now depends only on what is configured, never on the order it is read in:

1. A listed action has the combinations listed for it and none of its defaults.
2. A listed combination beats another action's default. That action keeps its other defaults.
3. If two listed actions name one combination, the action first in the alphabet gets it, and the other does not fall back
   to a default.

The alphabet, because it takes one line to explain and can be checked by reading the file. The order of lines is not
kept by the map and could not decide between two files. An action also takes a list, without which a user could not
keep a default beside a key of their own. Settings shows what the binding map holds, not what the file says.

---

## One Font Zoom per Tab (Task 282)

Zooming in any pane zooms its tab. Each pane used to hold its own zoom, but a window has one font manager and draws
all its panes at one size, the focused pane's. So moving the focus between two panes of different zoom resized and
reflowed the whole tab, and splitting a zoomed tab reset it. A zoom per pane needs a font size per pane, which is a
change to the renderer and not a fix; an option would cost the same and the option on top. Switching between tabs of
different zoom still rebuilds the glyphs.

---

## A Repeated Toast Refreshes the One Showing (Task 292)

One copy in some programs sends three OSC 52 writes, which showed three toasts. Toasts are the same when their kind,
title, detail, placement and originating pane are equal. A repeat restarts the lifetime of the one showing and makes it the
newest. OSC 99 notifications are left out: they belong to the program and have their own replacement rules. The pane is
part of the identity so that the same words from two panes do not silence one of them.

**The toast for a write to PRIMARY says "clipboard", and that is known and kept.** With the right word, the two writes of
one copy would differ and be two toasts again. The way out, if it is wanted, is one toast that can name both selections.

---

## Workspace Lint Configuration (issue 552)

### Where the lints live

The clippy lint set is declared once, in `[workspace.lints.clippy]` in the root
`Cargo.toml`, and inherited with `[lints] workspace = true` by every first-party
crate: `freminal`, `freminal-buffer`, `freminal-clipboard`, `freminal-common`,
`freminal-notify`, `freminal-terminal-emulator`, `freminal-windowing`, `xtask`
and the vendored `portable-pty` and `filedescriptor`. The crate-root
`#![deny(...)]` blocks that used to repeat the set in every `lib.rs` / `main.rs`
are gone. `xtask` previously lacked the `cargo`, `unwrap_used` and `expect_used`
lints and now gets the full set.

The vendored `portable-pty` crate was originally left out, as third-party code
that could then track upstream without lint churn. It opted in on 2026-11-21
(maintainer decision): it runs in every pane, and the lint pass found real
Windows defects -- an unaligned `[u16]` view of registry bytes (undefined
behaviour), an under-aligned buffer handed to Win32 as a
`PROC_THREAD_ATTRIBUTE_LIST`, and a console size cast that wrapped silently. Freminal's copy has diverged from upstream
(`portable-pty/vendored.md` lists the changes), so a re-sync is a manual merge
in any case. The vendored `filedescriptor` followed under the same rule.

Every gate (`test`, `check`, clippy, `check-windows`, coverage) runs over the
whole workspace (`--workspace`), vendored crates included, and `check-macos`
over the same scope minus `freminal` and `freminal-notify`: a gate
that skips a crate does not check the lints that crate is held to, and a new
member is covered without anyone remembering to add it.

### Why `[workspace.lints]` and not crate-root attributes

Workspace lints are passed to every target of the crate (tests, integration
tests, benches, `build.rs`). A crate-root `#![deny]` attribute only reaches the
crate it is written in, so test and bench targets were silently held to a lower
bar. Moving to the manifest tightened them, and the findings that surfaced in
tests, benches and `build.rs` were fixed in the same change.

### Test code and `unwrap` / `expect`

`unwrap_used` and `expect_used` are denied for production code. `clippy.toml`
sets `allow-unwrap-in-tests` and `allow-expect-in-tests`, which exempts
`#[test]` functions and `#[cfg(test)]` code, matching the repository rule that
`unwrap()` / `expect()` are forbidden outside tests. That exemption does not
cover non-test helper functions inside integration-test files (`tests/`) or
bench files (`benches/`), so those files carry a file-level `#![allow(...)]`
with a comment saying why. Production code never does.

### `multiple_crate_versions` is allowed, and where duplicates are tracked

`clippy::multiple_crate_versions` (part of the `cargo` group) is explicitly
allowed. Every duplicate crate version is **transitive** and cannot be fixed by
changing one of our direct dependencies: they are dominated by the exact-pinned
egui 0.38 / winit 0.30 windowing stack (objc2 0.5/0.6, rustix 0.38/1,
windows-sys 0.52-0.61), plus `thiserror` 1
via `conv2`, `skrifa` / `read-fonts` via `swash`, and `windows-sys` 0.101 via `polling`,
`async-signal`, `dirs-sys`, `os_pipe` and clap's `anstyle` crates. A lint that can only be satisfied
by moving that stack would be permanently red or permanently suppressed.
Duplicate tracking therefore moved to `deny.toml` (`[bans] multiple-versions =
"warn"`), where `cargo deny check` lists them without failing the build.
**Revisit when the windowing stack moves**: if the duplicates shrink
substantially, tighten `deny.toml` to `deny` and drop the clippy allow.

---

## Security Tooling: Dependency Advisories and Fuzzing (issue 553)

Procedures live in `fuzz/README.md`; this section records only the decisions
and the reasons.

### Dependency advisories: cargo-deny, not cargo-audit

`cargo deny --locked check` runs on every pull request as the `deny` job and is
part of the required `CI Success` gate, so a new advisory, banned crate,
disallowed licence or unknown registry blocks the merge. Advisories also appear
between PRs, so `security-audit.yml` runs `cargo deny --locked check
advisories` daily against `main`. On failure it opens (or comments on) one
tracking issue, "Security audit: cargo-deny advisories failing on main"; when a
later run passes it comments and **closes that issue itself**, so there is at
most one open issue and it reflects the current state.

Every `ignore` entry in `deny.toml` must carry a reason that references a
tracking issue, and is removed when the advisory is resolved. There are none at
the time of writing; #567, for the zbus 5 crates merged into zbus 6, was the
last (resolved by Task 149). `deny.toml` is the authoritative list.

`cargo-audit` is deliberately **not** used. It reads the same RustSec advisory
database as cargo-deny, so running both would report the same findings twice
and add a second ignore list to keep in sync.

### Fuzzing design

- **Standalone crate, separate shell.** `fuzz/` is excluded from the workspace
  and has its own `Cargo.lock`, because it needs a nightly compiler and
  sanitizer flags that must never reach a normal build. Its toolchain is the
  `fuzz` dev shell with a nightly pinned by date (`fuzzNightlyDate` in
  `flake.nix`), so `nix flake update` cannot move it silently.
- **Three kinds of input, kept apart.** `seeds/` is curated, small, committed
  and never written by a run. `regressions/` holds minimized reproducers of
  fixed bugs, committed with the fix. `corpus/` and `artifacts/` are local and
  gitignored. Keeping them apart means the committed trees are deterministic
  and a run can never rewrite them; seeds and regressions are also byte-exact,
  so they are excluded from the pre-commit text fixers and marked `binary` in
  `.gitattributes`.
- **Three CI tiers.** `fuzz-replay` is **required**: it runs every seed and
  regression file once, as an individual input (libFuzzer only names the
  failing file in that mode), so a failure is a real regression
  and never flaky. `fuzz-smoke` is **advisory** (`continue-on-error`): a short
  time-boxed run is stochastic, and gating merges on a random search would make
  CI flaky. `fuzz-nightly.yml` is the real fuzzing: it runs on a self-hosted
  runner with `--on-crash keep-going` and a **persistent corpus** (pulled from
  and pushed to the corpus repository, below), because coverage accumulates
  over days and a fresh run starts from nothing otherwise. It is triggered only
  by `workflow_dispatch` (nightly, by github-ci-exporter's scheduler), never
  `pull_request`, since a
  self-hosted runner on a public repository must not execute fork-controlled
  code.
- **The persistent corpus lives in a separate private git repository**
  (`fredsystems/freminal-fuzz-corpus`, layout `<target>/<sha1>`), synced by
  `cargo xtask fuzz-corpus pull|push`. Alternatives rejected:
  - _In this repository:_ every clone and every CI checkout would fetch the
    corpus and its ever-growing history, for data almost nobody needs.
  - _Actions cache or artifacts:_ both are evicted or expire, which loses
    exactly the accumulated coverage the corpus exists to keep.
  - _The runner's disk:_ ties the corpus to one machine and one wipe of its
    work directory. It now holds only build cache.

  The corpus is small: after a 90 s run plus `fuzz-cmin`, `ansi_parser` held
  3,286 files / 868 KB, `frec_parse` 3,284 files / 2.8 MB and `terminal_state`
  3,262 files / 2.7 MB; individual files are hundreds of bytes to a few KB.
  libFuzzer names a corpus file by the SHA-1 of its content, so names are
  content-addressed: machines that find the same input add the same file and a
  rebase never conflicts, which is what lets `push` simply rebase and retry.
  The repository is **private** because corpus inputs sit close to the inputs
  that crash the code, including crashes behind advisories that are still
  open. Its history exists only to make concurrent pushes mergeable and may be
  squashed whenever it grows. CI authenticates with the `PAT` repository
  secret, handed to git through an inline credential helper so the token is
  never on a command line or on disk.

### Sandbox decision

`terminal_state` can drive kitty graphics `t=f` / `t=t` / `t=s` transmission,
which reads arbitrary paths and deletes kitty-marked files under `/tmp` and
`/dev/shm`. Filtering that in the harness would mean fuzzing something other
than the production code path, so the process is isolated instead: locally,
`xtask` runs every fuzz binary under bubblewrap by default (read-only root,
private `/tmp` and `/dev/shm`, no network). In CI, bubblewrap cannot create user
namespaces on hosted runners or under the self-hosted runner's hardened systemd
unit, so CI passes `--sandbox none` and relies on isolation that already exists:
a disposable VM for hosted jobs, the hardened unit for the self-hosted runner
(the nixpkgs `services.github-runners` defaults: `DynamicUser`, `PrivateTmp`,
`PrivateDevices`, `ProtectSystem=strict`, `ProtectHome`; the runner itself is
provisioned in the separate NixOS configuration repository).
The runner's hardening was **deliberately not relaxed** to make bubblewrap work;
weakening the host's isolation to enable a second layer would be a net loss.

### Keep-going exit-code classification

In libFuzzer fork mode the parent exits with the **last child's** exit code. A
naive "non-zero means failure" check therefore misreports a completed keep-going
run as broken whenever the final worker happened to hit a finding, and hides
real infrastructure failures among the findings. `xtask` classifies the codes
instead: 70 (timeout), 71 (out of memory) and 77 (crash) are findings (fatal in
stop mode, a warning pointing at the artifacts in keep-going mode); 72
(interrupt), death by signal and any other code are infrastructure failures in
both modes. AddressSanitizer exits `1` by default, which collides with
libFuzzer usage errors, so `ASAN_OPTIONS` gets `exitcode=77` appended and every
sanitizer finding reports as a crash. The exit code is never the finding
signal in keep-going mode, in either direction: after the time budget stops the
workers, the last one usually exits `0` even when earlier ones found crashes, so
`xtask` counts new artifact files and reports them, and the nightly workflow
counts them too. A non-zero exit from a keep-going run means infrastructure
trouble.

### Miri: deferred

Miri is **not** adopted for now. `freminal-buffer` and `freminal-common`, the
crates whose logic is pure Rust, contain no `unsafe` in production code (the
only `unsafe` in their `src` is `std::env::set_var` / `std::env::remove_var`
in test modules), so Miri would have nothing to check there. The `unsafe` that
remains is GL, mmap and other OS FFI, which Miri cannot execute. **Revisit if
pure-Rust `unsafe` is introduced** (for example in a hot-path data structure).

### AddressSanitizer is already covered

cargo-fuzz builds fuzz targets with AddressSanitizer by default, so memory
errors in any `unsafe` or FFI code **reachable from a fuzz target** are already
detected. Code that no fuzz target reaches is not covered by this.

### The fuzz crate's own dependencies

`fuzz/` is outside the workspace, so the `deny` job and `security-audit.yml`
do not see `fuzz/Cargo.lock`. That is accepted: the fuzz crate never ships, and
its only direct dependencies beyond the workspace crates are `libfuzzer-sys`
and `toml` (`arbitrary` is pulled in transitively by `libfuzzer-sys`).

### Reachability, work counters and redacted `Debug`

Added with the v0.13.3 fuzz coverage. The procedure is in the `freminal-fuzz-coverage` skill
and `fuzz/README.md`; these are the reasons behind it.

- **`cargo xtask fuzz-audit` is advisory and always exits 0.** "A target links the crate" is
  not "a target reaches the path": every target that links the emulator reaches every buffer
  file, so a hard failure would be noise. Reachability is judged per policy and capability
  gate by the reviewer and at the release gate.
- **Work bounds are asserted with counters, not time.** The file-transfer work meter is
  compiled only under `test-utils`, has no public API outside it and changes no behaviour; the
  bound it checks is per live session, per yield. A timing assertion would be flaky, and an
  unobservable bound cannot be checked.
- **Program-supplied text is redacted in `Debug` by type.** The consent and file-transfer
  types that hold claimed text, paths and names print lengths and kinds only. The
  payload-free rule covers `Debug`, not just log calls, and a fuzz oracle checks it.
- **DECLRMM edits (maintainer rulings).** With left/right margins on, ICH, DCH, IL and DL do
  nothing when the cursor column is outside the margins (VT510 and xterm agree). ECH ignores
  the margins and erases toward the screen edge, following xterm, since VT510 is silent. A
  wide glyph cut by the right margin under ICH or DCH is blanked whole, both halves, even the
  half outside the margin: xterm leaves an orphan half there, which freminal's rows cannot
  hold. IRM shifts nothing outside the margins and the text overwrites there, as in xterm.
- **Recorded no-fuzz decisions.** OSC 52 reads stay denied in `terminal_state`, so the
  emulator's own reply and selection-name sanitising stay under the reply check. Pane
  teardown, spawn, the Windows `PATH` and `PATHEXT` search and the home-directory fallback are
  driven by pane lifecycle and environment, not terminal bytes. The kitty clipboard refusals
  for an unavailable PRIMARY and a text-only backend depend on platform capability and are
  covered by integration tests; the clipboard targets report PRIMARY and every type as
  available.

### Nightly time, reach and heat (Task 165)

- **The time plan is tuned on measured coverage growth.** The first plan was weighted from one run
  taken before most v0.13 work landed. Eight nightly runs showed the parse-only targets had plateaued
  (55 of 200 minutes for nothing new) while the terminal-stream targets, which sit on the trust
  boundary, grew every night. The plan was cut to 90 minutes and weighted toward `terminal_state`. A
  plateaued target is moved by dictionaries and seeds, not by time. `cargo xtask fuzz-report` gives
  the retune metric, the last-quarter share of coverage growth.
- **Reach before time.** The v0.13 handler code was reachable only through `terminal_state`, and the
  largest gaps were code it never called, so the harness was extended rather than the minutes: OSC 99
  enabled, a resize at the midpoint, the idle compaction tick, scrolled snapshots, every drained reply
  checked, a size table that reaches edge widths (the old `1 + b % 300` on a `u8` never exceeded 256),
  and per-target input limits. Inputs starting `FF FF` replay the old layout, so older reproducers stay
  valid.
- **The reply invariant.** A reply is one well-framed sequence: ESC and BEL only as framing, no other
  C0 and no DEL, no `DCS tmux;`, a CSI is parameters, intermediates and one final byte. It is checked
  on every `terminal_state` reply and in `gui_reply`; application text reaches replies only
  hex-encoded, numeric or sanitised.
- **Caps above the input limit** are reached by `string_caps` expanding a short spec. The two 64 MiB
  caps are fed at most 1 MiB, because a full feed takes 30–95 s in the instrumented build; their
  boundaries are unit-tested. A fuzz-only production hook was rejected. That target alone runs with a
  raised slow-unit report threshold, since the nightly counts slow units as findings.
- **Count instructions before calling anything superlinear.** An instrumented build costs about
  20,000 instructions per byte through the emulator, and wall-clock times from a loaded machine made
  two hot paths look superlinear (Tasks 171 and 173).
- **Saved layouts serialise in sorted key order** (`BTreeMap`): the round-trip check had compensated
  for `HashMap` order and failed intermittently; it now compares documents exactly.
- **`TMPDIR` goes to the runner's tmpfs.** libFuzzer fork mode writes per-job files under `TMPDIR`,
  which the dev shell put on the root disk (50–90 GB a night).
- **The drive-temperature alert on the nightly host is a CPU and case-cooling problem**, not disk:
  the drive follows CPU temperature (r 0.95) and ambient (r 0.99), not write rate (r 0.20), and
  halving the workers did not stop it. Eight workers stay the default; the remedy is host
  configuration, outside this repository.
- Deferred targets are in `FUTURE_PLANS.md` B.33. Extracting the shell-history parsers for a target
  was rejected: about 150 lines moved for the user's own file.

### ESC-dense strings parse linearly (Task 171)

An early finding reported that a DCS body repeating `ESC ESC` blocks was superlinear (2.9 s at
1 MiB, 14.9 s at 2 MiB). It was refuted: instruction counts scale with input (release parser about
221 instructions per byte, about 631 through the emulator; 15.9x for 16x the input). The figures
were wall-clock times of an instrumented build at a load average of 25–34. The profile is flat, so
there is no single step to fix, and the constant factor was declined. No code changed.

### A cheap debug consistency check (Task 173)

The debug-only buffer consistency check walked every row's block reference on each line feed, about
1.9 M instructions per line feed, past the fuzz timeout on 13 bytes of line feeds. Rather than bound
the harness, the check was made amortised O(1) without losing coverage where the invariant can
change: a debug-only tally of block references and live rows is compared on every call, eviction
asserts its block fell by exactly the rows released, and the full walk runs only after compression,
decompression, ED 3, resize, alternate-screen switches and full reset (and on every call under
`cfg(test)`). The tally cannot see offsetting errors or a wrong block id; the walk can, and a test
pins it. That input fell from 515 G to 29.8 G instructions. Release code is unchanged.

---

## CI Pins and Live-Test Coverage (Tasks 169, 179)

- **A pinned action carries the exact tag at that SHA** (`# v7.0.1`, not `# v7`): a major-only
  comment hides how old a pin is, and one was wrong (a `v3` tag pointed at a different commit).
  `dtolnay/rust-toolchain` is published by branch, so its comment names the branch; the SHA stays
  pinned and Renovate keeps both current. The README CI badge filters on `merge_group`, because CI
  runs only on pull requests and the merge queue and an unfiltered badge showed a stale `push` run.
- **The live Wayland clipboard test uploads its own coverage.** The Wayland guest is reached only by
  that headless-sway test, so it showed as uncovered. `cargo xtask test-wayland --coverage` writes a
  separate lcov report, uploaded under its own Codecov flag with carryforward. Carryforward reuses
  hits as uploaded and does not follow edits, so a PR that changes the guest dispatches the workflow
  on its head before reading patch coverage. It stays dispatch-only (sway and a long instrumented
  build), with the existing test timeouts unchanged. An empty report fails the run.

---

## Nix Binary Cache (Task 208)

`https://freminal.cachix.org` serves the three systems the flake supports.

- **The Rust toolchain must not be a runtime dependency.** Panic locations put its store path into the binary, and Nix
  treats any store path in an output as a dependency. Stripping it took the closure from 2,516 MB to 145 MB. Any flag or
  `env!` that embeds a build input's path brings this back without a word, so `disallowedReferences` fails the build.
- **The token belongs to an environment, not the repository.** A branch controls the workflows it runs, so anyone who can
  push one can read a repository secret. `nix-cache` admits only `main` and `v*`. A called workflow that names the same
  environment still gets an **empty string** unless its caller passes the secret, and no error says so.
- **The flake's own `nixConfig` reaches few users**: Nix ignores it for untrusted users and when freminal is an input of
  another flake. The documented `nix.settings` is the real route.
- **Retention is the account's, not the cache's.** Cachix collects the least recently used paths against one limit for the
  whole account, which this cache shares with `fredsystems`, so each can push the other's paths out. Pinned paths and
  their runtime closure are exempt. Releases are pinned, three revisions for each package and system; nightlies are
  not, so the oldest of them go first. A pin's newest revision is whichever was pinned last, so a failed push is
  repeated before the next release is tagged.

---

## What the Build Script Watches (Task 278)

A build script cannot skip a rebuild by comparing its answer with one saved earlier. Cargo decides from the timestamps of
the watched paths before the script runs, so an identical answer rebuilds as well. The only lever is what is watched.

The set is `HEAD`, this worktree's `logs/HEAD`, the branch's own ref file and `refs/tags`. `packed-refs` and the rest of
`refs/` are shared by every worktree, and watching them rebuilt everything after any fetch. **Accepted:** a new tag, or a
fetch that brings one, rebuilds each worktree once. Not watching tags would leave a wrong version instead. `-dirty` is
worked out only when the script runs. `vergen` was removed, since nothing read what it produced.

---

## Dependencies Held Back (Task 280)

**Every held dependency has four parts**: an exact pin, a comment naming what blocks it, a test that shows when that has
cleared, and an `allowedVersions` rule in `renovate.json`. The pin alone is not enough, because Renovate proposes updates
to exact pins too. There are two kinds of hold, and each entry must say which it is:

- **Two versions in the graph.** Taking the update would compile a second copy beside the one a dependency needs
  (`glow`, `harfrust`, `smithay-client-toolkit`, `x11rb`). It clears when the blocker declares the newer version, and
  `cargo tree -i` shows that.
- **No gain and a cost** (maintainer, 2027-01-02). The update resolves, and is declined on what it does. `cargo tree` can
  never clear such a hold, so the entry names the event that would, and the measurement it rests on: a security advisory,
  or a fix that lands only in the newer version. Nothing is held this way now. `lz4_flex`, below, was the one case, and
  measuring again overturned it: the benchmark had measured blocks larger than most of freminal's.

An entry also says whether upstream's reason binds freminal. egui cannot move `glow` because of its wgpu backend, which
freminal does not use; what binds freminal is that `egui_glow` takes the `glow` context by type.

### `lz4_flex` 1.0: declined (#815), then taken (Task 334)

1.0.1 was first declined as slower to decompress, for a saving not worth that cost. **The cost was not real**: it is faster
to decompress. The update was taken on a second measurement.

**Why the first answer was wrong.** `lz4_flex` uses a different hash table for inputs below 65,535 bytes. Every benchmark
corpus filled each row to the full width, so every block came to 72 KB or more. That is the side where both versions
emit identical bytes, and real 256-row blocks are frequently on the other. The slower decompression did not hold on that
side either: over six rounds every dense decompression row overlaps, within 2.2%. Task 301 added corpora cut from
captured terminal output, and a test that checks which side of the boundary each is on.

Six alternated rounds on a quiet machine, 1.0.1 against 0.14.2, with no overlap between the ranges:

| 256-row block      | Compress | Decompress | Size   |
| ------------------ | -------- | ---------- | ------ |
| Shell session      | -10.3%   | -7.8%      | -16.7% |
| Build and test log | -7.9%    | -5.2%      | -19.0% |
| Coloured diff      | -11.7%   | -6.9%      | -20.1% |

Decompression matters most: a scrolled-back view, a copy and a search all wait for it. Over 903 full blocks 1.0.1 is 20.7%
smaller, and 23.8% on source code alone.

**In absolute terms it is small**: 8 to 9 bytes a row in those three blocks (54 to 45 for the shell session), so under
100 KB for 10,000 rows and under 1 MB for 100,000, for each pane.

**What bounds the claim:**

- **256 rows is the most a block holds, not what it usually holds.** Output that arrives with pauses makes smaller blocks,
  and they gain less: 13.3% at 64 rows and 7.5% at 16. A block of one row is 2.1% **larger**.
- **The dense corpora are the largest measured, not a worst case.** More colour runs or a wider terminal make a bigger
  block.
- **No test can notice `lz4_flex` moving its boundary.** It was read from the source of both versions. Read it again on
  each upgrade; the constant in `freminal-buffer/benches/block_corpora/mod.rs` says where.

**An exception to the 5% benchmark gate** (maintainer, 2027-01-02). Two rows are over, both compressing a dense synthetic
block: `worst_case_combining` +7.8% (60.4 to 65.1 µs) and `worst_case_emoji_zwj_flags` +5.6% (88.6 to 93.6 µs). It covers
those two rows and no others.

- **For it:** it is about 5 µs a block, on the idle tick, where nobody waits. The two corpora are neither representative nor a
  true worst case, and captured output is faster both ways and about a fifth smaller.
- **Against it: the cost is real.** Both rows are clean over six alternated rounds, so this is not noise.

**What the first decision had right.** Neither is a reason for or against:

- **API.** freminal calls three `block` functions (`compress`, `decompress`, `decompress_into`) and no frame API. All three
  are unchanged, and no call site was edited. 1.0 removed deprecated re-exports at the crate root, which freminal did
  not use.
- **Safety.** The build is no safer than before, because the safe encoder and decoder were already the defaults. In 1.0
  they are the only ones: the unsafe code and the features that chose between them are gone, so this no longer depends
  on the default features staying on.

Blocks live in memory only, so no stored data depends on the version.

---

## Patched Versions on Security Advisories (Task 285)

A published advisory tells users of an older version where the fix is only if its patched version is set. Deploy sets it
after the release, from the changelog's version files, which are the only list of what a release fixes. While a release
is being prepared `cargo xtask advisories check` compares the two, and it fails on an advisory nobody accounted for.

- **The job never changes which versions are affected.** That is a claim about who is vulnerable, and a person's to make. It
  stops instead, and the message says what to correct.
- **It sends the whole `vulnerabilities` array back** with one field changed, because GitHub replaces the array and a part
  of it would delete the rest.
- **A draft advisory is named by its id**, which exists from the start. `no_advisory` is for an entry that has none at all.

### What the GitHub App must be

The default token cannot write advisories. This is the requirement to audit the App against. It stays beside the reasons
for it, and the `freminal-release` skill points here for the day the job fails.

| Item                   | Must be                                                                                     |
| ---------------------- | ------------------------------------------------------------------------------------------- |
| Installed on           | `fredsystems/freminal` only ("Only select repositories", one entry)                         |
| Repository permissions | "Repository security advisories": read and write. GitHub adds "Metadata": read to every App |
| Other permissions      | None: no other repository permission, no organization or account permission                 |
| Webhook                | Off                                                                                         |
| Environment            | `security-advisories` on `fredsystems/freminal`, deployments limited to tags matching `v*`  |
| Environment variable   | `SECURITY_ADVISORIES_CLIENT_ID`, the App's client ID                                        |
| Environment secret     | `SECURITY_ADVISORIES_APP_PRIVATE_KEY`. Never a repository or organization secret            |

- **The token holds everything the App holds.** The pinned action has no input for this permission, so it cannot be
  narrowed when it is made. The App's own list is the limit, which is why it must hold nothing else. The token lasts an
  hour at most.
- **Check the `v*` rule; do not assume it.** A run that names a missing environment creates it, open to every branch.
- **Do not reuse the `site-sync` App.** Every token made from it would gain this permission, and its key is available to
  `main` as well as to tags.
- **The job must not be given `id-token: write`.** Without it an empty key stops the action with an error.

---

## Pruning Superseded Build Units (Task 286)

`cargo xtask prune-target` deletes only what is provably superseded: a first-party unit, when Cargo named another unit of
the same kind in the same run.

- **What is live is asked of Cargo, never guessed from timestamps.** A wrong guess there destroys work, where a wrong
  deletion here costs a rebuild. Stable Cargo reports units only by building them, so the report without `--delete` runs
  the builds too.
- **Never "delete whatever Cargo did not name".** Its output leaves live units out: 13 of 676 on a clean tree.
- **The same crate and name is not the same kind.** Clippy makes a unit under a real binary's name, and on that test alone
  three live binaries looked superseded. What the unit holds, its features, profile, target and path count too, and
  binaries are matched by hard link.

---

## Which Checks a Documentation Change Skips (Tasks 277, 279, 288)

- **Lists name what to skip, not what to run on.** A file nobody thought of still runs everything. The skipped documents are
  named one by one, because tests read others (`docs/*.md`, `CHANGELOG.md`, the escape-sequence documents) and one
  README is compiled into the binary.
- **Only clippy is skipped in CI's hooks run, and a later step proves the skip was right.** The cheap hooks were left
  alone: each would need its own proof. "If we get in to having edge cases on edge cases then we just leave it how it is
  since it is the safe default" (maintainer).
- **CI lints Markdown with this repository's config**, in freminal's own workflow. The shared config serves other
  repositories and is looser.
- **Accepted:** a commit that only deletes files does not run the whole-workspace hook, because no filter on file names can
  see a deletion. CI's path filter does.

---

## Counted Work in the Fuzz Crate (Task 269)

A cost assertion needs a number that does not depend on the machine's load. The fuzz crate sums the
counters the compiler inserts with `-Cinstrument-coverage`: exact, the same on every run, and present
in every loop built from source. A counter written into production code sees only the loops somebody
already suspected, so it stays the tool for one known bound. It is also the only tool for bulk byte
operations such as `memcmp`, which are precompiled and have no compiler counters.

### `unsafe`: granted, and returned unused (2026-12-30)

Reading those counters from memory needs `unsafe`, so the maintainer granted it for one module of the
fuzz crate that never ships (`R269.1`), on condition that a safe way be used if one is adequate. The
safe way was found afterwards and proved sufficient, so the grant was returned unused: LLVM's profile
runtime can keep its live counters in a mapped file (`%c` in `LLVM_PROFILE_FILE`, with
`-Cllvm-args=-runtime-counter-relocation`), and `fuzz/src/work.rs` reads that file. The library half of
the crate carries `#![forbid(unsafe_code)]`. New `unsafe` there needs a new grant.

No published crate did the job. These were rejected from reading their source:

| Crate                     | Why it was rejected                                                                                   |
| ------------------------- | ----------------------------------------------------------------------------------------------------- |
| `minicov` 0.3.9           | Its capture call is an `unsafe fn`, and it replaces the compiler's own runtime                        |
| `xcover` 0.1.3            | Safe call, but it copies the counters once and returns that copy ever after; also an older layout     |
| `testchimp-cover` 0.1.0   | Reads live counters, but only behind its own HTTP server; the function itself is private              |
| `proptastic-probes` 1.3.0 | One-byte counters, which wrap, and it defines the same callbacks as libFuzzer                         |
| `perf-event2` 0.7.4       | Safe, but the CPU's instruction counter varies with CPU and kernel and is not available on every host |

LLVM documents the mapped mode as needing more testing on Linux, so it was tested there first: under
the address sanitizer, in the sandbox and in fork jobs, a fixed parser loop gave identical counts in
every process, at a load above 50. Nothing rests on that staying true: opening the counter fails
unless the file has the known layout, and loops in the harness and in the parser count exactly in
proportion to their length. A failure, an unset variable included, panics in the target with its
cause; it is never a number and never a skipped check. Coverage builds leave the counting out with a
build feature, not a variable, and such a binary panics if started for counting. A compiler that
changes the profile layout therefore stops the check loudly, and `VERSION` in that module is then
updated from LLVM's `InstrProfData.inc`.

### A green run is not coverage

- **A seed is not evidence until something asserts that it took effect.** A seed the decoder refuses returns
  early and passes. Twenty-five committed seeds in five targets had been dead for 8 to 78 days.
- **The nightly judges its own log** (Task 276). A target that was never fuzzed, or a report that cannot be
  made, fails the job: that state used to pass. Lost coverage, an early end or a run spent loading only tells
  the tracking issue, because a grown corpus can cause them, and red nights that mean nothing stop being read.
- **The two cargo lock files must agree** on the versions they share. An `xtask` test holds them to it, on
  Renovate's pull requests too. Otherwise the fuzzers test other versions than the ones shipped.
- **The GUI crate is an optional dependency** of the fuzz crate, only for targets that need it (shaping,
  matching search text). It takes a clean build from 63 s to 160 s and the binary from 144 MB to 401 MB.

### The crate cannot ship

The root workspace excludes it, it sets `publish = false`, no workspace
crate depends on it, and the Nix package's source list holds none of its code.

---

## Expanded Auto-Detection Declined (Task 83a)

Task 83a proposed detecting three further kinds of target in terminal output, each shippable alone:
absolute file paths, schemeless URLs behind a TLD allow-list, and explicit `./` and `../` relative
paths. It stood as `TENTATIVE` from v0.14.0's activation and was **declined by the maintainer on
2026-12-31** after a read-only audit measured it. This section records what the audit measured, so
that the question does not have to be asked a third time.

**The evidence.** 33 named corpora of real output, 57,960 lines, from one NixOS machine and a
Rust-heavy repository. Four corpora used a path style the audit chose and are excluded from its
totals.

- **Absolute paths: 869 matches, 405 of which exist on disk.** The misses are not noise but whole
  categories — Nix sandbox and store paths that no longer exist (158 matches, 2 existing), Rust
  backtrace `/rustc/<hash>/library/...` frames, example paths and fragments such as `/mode` and
  `/a+w` in man pages, site links in Markdown, and paths inside sandbox arguments in `ps` output.
- **Schemeless URLs: 12 of 115 matches were real hosts.** 72 were `.rs` filenames, 21 were macOS
  `.app` bundles, 7 were `.sh` scripts, and 2 were Rust method calls (`first.dev()`). Narrowing the
  list to com/org/net/edu/gov gets 11 of 12 right, but 7 of those are a single hostname in one CI
  configuration file.
- **Explicit relative paths: 26 matches in 55,960 lines, of which 3 resolved.**
- **What the existing open path would do with them.** Running `classify_link` over the 872 targets:
  130 openable files, 191 directories, 57 refused as executable, 30 special files (mostly device
  nodes) that it _would_ open, and 464 missing, of which 452 would still be handed to the OS opener
  and fail.
- **Cost on the eager flatten path** (callgrind, against the current detector on 200x50 windows):
  +0.6% to +3.3% on prose, code, documentation and diffs, but +4.9% to +8.6% on `ls -la`, `ps`, Nix
  logs and backtraces, +19% on `mount`, and +44% on one path per line. The worst window measured
  goes from 82.6M to 180.8M instructions. Extending the existing regular expression instead of
  scanning separately costs between +13% and +192%. Neither `Cell` nor `Row` would have grown.

**Why that decided it.** The sub-features are least accurate exactly where they fire most — build
logs, process lists, backtraces — so the cost and the false positives rise together. And the
targets users actually want are mostly outside all three: compiler error locations, `git log
--stat` (446 existing paths in the corpora), `rg` (112) and `grep -rn` (110) print **bare** relative
paths, which Task 83a excluded by design as too ambiguous. No surveyed terminal documents marking
paths without a mode, a modifier or user configuration.

**What covers the need instead.** Task 82's hints mode labels targets only when a user asks for
them, detecting on the GUI thread at entry rather than per flatten (`R82.1`), and its detectors are
a registry so a copy-only path kind could be added later without a redesign. Copying also sidesteps
what makes a path target unreliable: `TerminalSnapshot::cwd` is OSC 7 only, and when a shell stops
sending it the value is **stale rather than empty** — after `ssh` to a host that sends no OSC 7 the
snapshot still holds the local directory, so a relative path would resolve on the wrong machine.

**The one thing worth doing in this area** was found by the same audit and is not path guessing:
`ls --hyperlink` emits `file://<hostname>/...` and `classify_link` refuses it as a remote file host,
although OSC 7 already accepts the local hostname. Exact, program-declared file links work by
construction where detection guesses.

---

## Links in Untrusted Output: Detection, Comparison and Memory (Tasks 268, 270, 272)

A program chooses how many links it sends and how long they are, so no step may do work over a link's whole text for each
cell, run or row. Several did: 411 KB of output froze a pane for over 40 seconds, and one 1 MB link styled cell by cell
made a 300x120 window hash 36 GB to draw once.

- **Limits, not a cache.** A link's address may be 8,192 bytes (`MAX_URL_BYTES`, for detected and declared links alike), an
  OSC 8 `id` 250, the text searched 8,192 in one row and 65,536 in one wrapped line. Over a limit there is no link.
  **An address is never shortened**, because a shortened address is a different one.
- **Detection stays eager**, as rows are flattened. With the limits its cost is bounded, detecting on hover would move the
  cost into the moment a user waits, and hints mode needs every link anyway. The accepted cost is that a ligature never
  forms across a link's edge.
- **A `Url` is digested once.** Hashing uses only the digest, and text is compared only when digests are equal. The key is
  **random for each process on purpose**: with a fixed one a sender could make different links share a digest and bring
  the full comparison back. Equal links sent as separate objects are still compared whole; the limit bounds that.

### One copy of a link in compressed history

The limit alone did not bound memory. Two simpler designs failed by measurement: one copy for each block multiplies the
text when a program pauses after every line (682 KB sent, 32.5 MB held), and never compressing a link has no bound on
their number (547 MB for 100,000 rows of `ls --hyperlink`, now 28 MB). A block therefore refers to links by number beside
its compressed rows, and a link is freed when nothing refers to it.

**Accepted cost (maintainer), over the 5% gate:** +14.1% to store and +11.0% to resize text with many different short
links. The alternative is memory without a bound.

---

## Scrolling Between Left/Right Margins Moves Cells (Task 271)

A line feed at the bottom of a DECLRMM region copied every cell between the margins. At 300x120 that was about 0.57 ms
for each one, and a flood of them kept Ctrl-C from a pane for over two minutes. Rows now swap cells, and swap whichever
side is cheaper: those inside the margins, or whole rows and then those outside. Wide margins cost about 90 times fewer
instructions; half-width margins, 11 to 12 times fewer, are the new worst case.

A link must move with its cells. The test for that first missed a deliberate fault when scrolling down, because the row
left wrong is overwritten next, so check that such a test fails in both directions.

It was not an advisory: the stall was one pane's, and each batch of output was finite. The missing limit on a batch is
the next section.

---

## A Time Limit on a Batch of Output, and One Drain at Exit (Tasks 274, 275)

The PTY thread applies queued reads in batches, then publishes a snapshot and serves input.

- **A batch is limited by time, not by bytes or a count of work.** One 4,096-byte read costs from under 0.1 ms to 137 ms.
  A byte limit safe for the worst would publish after every ordinary read, and a counter would be needed in every slow
  operation, where the next one added could leave it out. A batch can overrun by one read.
- **16 ms.** 8 and 16 behaved alike for all output measured; 33 doubled the wait of a key during a flood of line feeds.
- **One waiting input event is served after each batch**, before the thread waits on its channels again. That is what helps
  ordinary output, where the limit never fires, and one at a time cannot starve output or the program's exit.

**The same loop runs after the program ends.** A second drain used to apply everything queued in one go, and a pane closing
after a flood froze for 33 s; now the longest wait is 0.13 s. No output is dropped, since the last lines are what a held
pane is for. Two rounds of reads have no time limit: those queued at the exit, and those waiting when that round is done.
Only after them do 200 ms without output, or 1 s in all, end the drain. Output held behind a prompt is released **before**
the limits start; the other order loses the program's last lines.

---

## The History May Have Several Widths (Task 276)

Each switch between 80 and 132 columns wrapped the whole history, and 4 KiB of switches over 10,000 rows took 34 s. A
switch now gives the screen the new width and leaves the history at the widths its rows have. It is wrapped once, after
100 ms without output, as a resize does at once.

- **Nothing that reads the history may cause the wrap.** A program could pair a switch with such a read and pay nothing for
  the work.
- **So every reader must cope with rows of other widths**, and with a wrap still due. Two reviews passed a list of
  readers that was short; a third found eight faults, and the list was then made from the compiler's own (263
  functions). Copy, search and selection use the row's own end, not the pane's edge.
- **Accepted:** a wider row brought back onto the screen is cut there, as xterm does. One wrap costs 34 ms for 10,000 rows
  and 309 ms for 100,000, once for each pause.
- **A reader keeps its last two decompressed blocks.** With one, rows that refer across a block's edge decompress the same
  two blocks for every row.

---

## Reported Directories Are Limited and Shared (Task 289)

A directory reported by OSC 7 or OSC 9;9 may be 4,096 bytes. A longer one is refused and **clears** the stored directory; a
shortened path names another directory, which is worse than none. Consecutive command blocks with the same directory share
one copy. Before, each block held its own and each snapshot copied them all: one report of 1,048,000 bytes and 1,000
prompt marks held 2.69 GiB, now 9.6 MiB.

---

## Printed Text Is Traced as a Length (Task 300)

The parser logs its recent input at `debug` when a sequence is malformed. OSC, DCS, APC, SOS and PM bodies were replaced
there by a length, but text was not. VT52 mode has no OSC, so a whole clipboard request is text there and reached the
log; in the default mode any text before a malformed sequence did. Text is now counted and **never written to the trace**,
in both modes. A string body has to be written first and replaced, because whether it is redacted is known only at its
end. For text that is known at once, and no later mistake can show what was never stored.

**An exception to the 5% benchmark gate (`R300.3`).** The orchestrator granted it, and it is open to the maintainer's
review. Five rows are over: `bench_parse_sgr_heavy` +14.7%, `bench_parse_insert_mode` mid-row ASCII +9.7%,
`bench_parse_sgr_indexed` +8.3%, `bench_parse_cursor_back` reverse wrap +8.1% and `bench_handle_sgr_indexed` +5.4%. The
condition was set before measuring: accept only if a change that does nothing makes the unfixed code equally slow.

- **For it: the time is not added work.** The fix runs 0.1% more instructions. The same unfixed binary takes 43 or 52 µs for
  `sgr_heavy`, decided at each start, and built in another directory it was slow in 30 of 40 starts. In the slow state the
  processor runs fewer instructions per cycle (4.3 falls to about 3.6) and loads held up by earlier stores about double,
  which depends on where memory lands.
- **Against it: the fixed build was never fast in 40 starts**, and the unfixed one was in 23 of 80. So on average
  `sgr_heavy` costs about 7% more. Why the fix never reaches the fast state is not known. An attempt
  to make writing the label cheaper did not help: the row measured worse afterwards, though the two measurements were
  taken under different conditions and cannot be compared directly.

---

## Supported Platforms, and Why Intel macOS Is Not One (2026-12-31)

freminal is built for **`x86_64-linux`**, **`aarch64-linux`** and **`aarch64-darwin`** through the
flake, plus a **Windows x86_64** release binary that Nix does not build. **Intel macOS
(`x86_64-darwin`) is deliberately not supported** — maintainer decision, taken when Task 208 asked
which systems the binary cache should publish.

Three facts decided it:

- The flake's system list is not freminal's to set alone: `systems` is
  `precommit.lib.supportedSystems`, from the shared `fredsystems/precommit-base` flake, so adding a
  system is a cross-repository change.
- GitHub's Intel macOS runner images are believed retired; `macos-latest` is Apple Silicon. The
  remaining route is a Rosetta cross-build on an Apple Silicon runner, which would run the package's
  tests under emulation — a weaker gate than every other platform gets.
- Releases have never carried an Intel macOS artefact either, so supporting it in the flake alone
  would mean a platform users could obtain only through Nix.

`docs/install.md` already states this to users ("Releases are built for Apple Silicon Macs only.
There is no Intel macOS download") and names the three flake systems. This entry exists so that the
omission is known to be a decision rather than an oversight, and so the question is not reopened
every time a platform list is written down. The binary cache therefore publishes those same three
systems and no others; Windows stays outside it by construction.

---

## The Order of the Roadmap (2027-01-02)

The maintainer's decisions when the versions from v0.14.1 on were rearranged. Which release a piece of work belongs to is decided by
the `freminal-version-cadence` skill, and not repeated here.

- **Order is by importance, on two axes:** how much other work depends on it, and how good the feature is.
- **The control surface comes before rewind, although rewind is the better feature.** Other work waits for the control surface, and
  almost nothing waits for rewind, so rewind loses one version at most. The price is an outside surface that is defined before all
  the features it exposes, so its formats are marked unstable.
- **Remote comes before text input and accessibility.** This was close. Remote draws people who can already use freminal; the other
  two decide whether others can use it at all. What settled it is that three later tasks build on the first remote one.
- **Hooks come after the features they expose,** so that events and payloads are taken from working code.
- **Rewind is live only.** It steps back through a running pane. Opening a saved recording is separate (`FUTURE_PLANS.md` B.177).
- **No library and no conformance suite yet,** and no version for either. Each has a trigger (`FUTURE_PLANS.md` B.183 and B.184).
- **Crash reporting is a log on the user's machine.** The reason is structural. An upload is a commitment to run a service, with a
  position on holding other people's terminal state, and `freminal.com` is a static site.
- **History lost by narrowing a pane (Task 317) waits for its own version.** It is a Medium defect, but its fix is an undecided design
  that is too large for a patch. A defect that has a version does not count as one that is waiting for a patch.
- **Older Medium defects get one patch after each minor,** until none is left. Clearing them all first would have put about four
  patches in front of the control surface. Never letting them start a patch would have left them to luck.

### When a Feature Turns Out to Be More

The maintainer's rule for changing the order (2027-01-02). It is for a change of mind about what a feature is, and not for a defect.

- **It never goes into a patch.** A patch carries work with **no new user-facing surface and no unsettled design:** defects,
  measurements, baselines and internal improvements. It never carries a new capability. That is why it can ship with less scrutiny
  than a minor.
- **The test is design risk, not the kind of work.** The rule was first written as "defects only", and v0.14.1 already broke it: Task
  334 is an improvement and Task 301 is benchmark work. Both belong in a patch, because neither gives a user anything new to learn
  or leaves a design open. "Defects only" stood in for the real test, and failed on the contents of its own version.
- **It applies to defects too.** One whose fix needs a design that is not settled waits for a version, as Task 317 does. A small choice
  between ways to fix something is made when the patch is activated, and does not count as unsettled design.
- **At each new minor the maintainer says what they think of its tasks,** and adds any new ideas. This comes before the version is
  broken into subtasks. There is one maintainer, and no team or group of users that questions a feature before its code is written.
  Without this talk the same review still happens, later and at a higher price, as rulings in the middle of tasks.
- **The orchestrator then decides:** the version absorbs the change, or every later minor moves back one version and the expanded
  scope takes the free place. Patch slots move with their minors.
- **The budget of 2–3 days is guidance, not a gate.** There is room on purpose.
- **Version numbers move and task numbers never do.** This is not an inconsistency. A task number is an identity: published commit
  subjects and every cross-reference use it. A version number is a place in a queue. Moving one means editing the roadmap, renaming
  the later plan documents and correcting what points at them, all of it in this repository and none of it published.

**How to decide. This test is the orchestrator's proposal and not a ruling,** so the maintainer can overrule it without changing the
rule above:

- **Absorb** a change that stays inside the version's premise and adds no new kind of risk: more of the same work, or a better form
  of what was planned.
- **Shift** for a new outside surface, a new question of consent or privacy, or a design that is not settled. These are what break a
  budget, because they are slow to review and not slow to type.

**The case that produced the rule:** rewind that can also record what has already happened. That shifts. It writes the history
freminal kept to a `.frec` file, which is a new thing on disk, and the user agrees after the bytes were captured and not before. So
it is a second feature, and not more rewind.

**The orchestrator writes down its reasons every time.** A delegated decision that is not recorded cannot be found wrong later.

**A stub is a straw man to react to at activation, not a set of decisions already taken.** The maintainer was asked whether the stubs
of distant versions should be cut to a paragraph, because a confident design for an unformed feature looks more settled than it is.
They declined: nobody knows yet what these features are like in use, and a concrete stub is easier to react to than a blank page.
Overturning one is expected and is meant to cost nothing, which is why moving the later versions back is a normal step and not an
emergency exit. The risk is that a stub reads like a decision, so a lead must not treat one as settled without the maintainer's word
at activation.

### Agents Are Hosted, Not Built In

Freminal does not call a model. It gives an agent that runs in a pane a way to ask for what a command printed, and it shows the
agent's state and requests. Tasks 87a and 87b, in which freminal would have called a model itself, are deferred with their
invariants (`FUTURE_PLANS.md` C.9). Three of those invariants bind the agent work too, and this is how each is kept:

- **No bytes leave without a gesture (invariant 5).** An agent that asks for a block is not a gesture by the user. The gesture is a
  grant: made once, explicitly, and **visibly marked on screen for as long as it is held**.
- **Consent is per agent and per pane.** A grant to an agent alone would silently cover a pane opened later, which the user never had
  in view when they agreed.
- **Never run what a model decided (invariants 1 and 2).** This is kept by construction. A grant only reads. Sending text into a pane
  is a separate permission, asked for on its own.

---

## What Each Outside Surface Promises

Eight surfaces are used by something outside this repository: a user's file, a script, a package or the website. For each, this is
what it promises and for how long, and what nobody has decided. Each row stands on its own, and the list schedules no work.

**"Promised today" was checked** on 2027-01-02 against the code or the document it names, except the packaging formats, which were
checked against `docs/install.md` and not against a release. **"Not decided" is a judgement:** it says that no rule was found, by a
search of the places named here and not of every document.

| Surface                       | Promised today                                                                                                                                                                                                                                                                                                       | For how long                                                                 | Not decided                                                                                                                           |
| ----------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| Config file                   | A renamed or retired option still loads: the old key is an alias, or is accepted and ignored (`config.rs`). Each option records the release that introduced it                                                                                                                                                       | No limit is stated                                                           | Whether an old key may ever be removed, and after how much notice. The practice is not written down as a rule                         |
| Layout files                  | A freminal that does not know a key ignores it, so a newer layout loads in an older one without the parts that one does not understand (`LAYOUT_FORMAT.md`, "Compatibility"). Layouts from before groups load unchanged. **Not enforced:** no test holds freminal to ignoring unknown keys (`FUTURE_PLANS.md` B.187) | No limit is stated                                                           | What happens to a renamed key, and to a new value of a known key: an older freminal refuses the whole file. The format has no version |
| FREC recordings               | The file carries its version. Freminal writes v3, its reader takes v2 and v3, and `sequence_decoder.py` takes v1 to v3 (`FREC_FORMAT.md`). The reader of an older build may refuse a newer recording of the same version, because it rejects event types it does not know                                            | No limit is stated                                                           | How long v2 stays readable in the application                                                                                         |
| Site-data contract            | `schema_version` (2) rises with any change of shape, and a test fails otherwise. The website accepts a new version before freminal produces it, and goes on accepting the old one for older bundles                                                                                                                  | No limit is stated                                                           | When the website may stop accepting an old version                                                                                    |
| Control commands and messages | Nothing: they do not exist yet. They ship marked unstable, with a version in the message format (Task 302)                                                                                                                                                                                                           | —                                                                            | When they stop being unstable, and how a change is announced                                                                          |
| Hook API                      | Nothing: it does not exist yet (Tasks 84a to 84d)                                                                                                                                                                                                                                                                    | —                                                                            | Payloads, actions, a version, and what a change may break                                                                             |
| The `xterm-freminal` name     | It is the default `TERM`, except on Windows, and the entry declares only what freminal does ("TERM Strategy")                                                                                                                                                                                                        | Not stated. Copies of the entry on remote hosts outlive any freminal release | A promise that the name stays, and that a capability is not taken away                                                                |
| Packaging                     | `docs/install.md` lists the files of a release and their names: `.deb`, `.rpm`, AppImage, the macOS app, the Windows program, bare binaries, `freminal.ti` and `SHA256SUMS`. The flake provides `freminal` and `terminfo`                                                                                            | Not stated. Task 18's update check will depend on the names                  | Which formats and names are promised, and how a change is announced                                                                   |

---

## An Accepted Benchmark Regression With No Proven Cause (2027-01-02)

Tasks 338 and 339 shipped with `pane_frame/long_folder_change_dearest/4` **16.5% slower**, against a 5% gate. The maintainer
accepted it. This section records the figures so that a recurrence has a baseline, because accepting an unexplained number
without writing it down means the next person meets it with nothing to compare against.

**The measurement.** Six alternating passes per build, with the quiet gate (PSI `some avg10` under 2.00 and mean idle at or
above 90%) met before every capture:

| Build     | Six passes (ns)                      | Spread | Median      |
| --------- | ------------------------------------ | ------ | ----------- |
| Base      | 6754, 6704, 6770, 6918, 6754, 6481   | 6.7%   | 6754        |
| 338 alone | 7659, 8116, 7895, 7852, 7621, 7748   | 6.5%   | +15.5%      |
| Final     | 7884, 7605, 7891, 8041, 7855, 7796   | 5.7%   | +16.5%      |

**It is not noise.** The ranges do not overlap: the fastest final pass is 9.9% slower than the slowest base pass. That was
checked because the base's own spread is 6.7%, which is large enough that a smaller difference would have been unreadable.

**It is not an algorithmic cost.** Every build runs about 229,800 instructions per iteration, within 0.1%; only the cycles go
up. The code that got slower, `PaneTitleBars::refresh`, has the same source and the same instruction sequence in all four
builds, and sits at the same address in a fast build and a slow one. The 339.1 build, which contains the whole of 338, runs at
base speed (6694 to 6821 ns over three passes).

**It is not a per-frame cost.** `refresh` runs every frame, but the slow path runs only when a title changes, and this
benchmark changes four very long folder names on every iteration. The four benchmarks in the group where nothing changes are
between 0.0% and +3.2%.

**Why it was accepted rather than chased.** Memory or code placement fits every observation, and nothing else does, but it was
not proven. Pinning a placement effect needs profiling below the instruction level, for a cost paid when a folder name changes
— which is more than a patch is worth. **What would change the decision:** the same benchmark regressing further on an
unrelated branch, or any benchmark in the group where nothing changes moving above the gate. Either would mean the cost is
real work rather than layout.

**The rule this does not create.** An unexplained regression is accepted only when the instruction count is unchanged _and_
the slower code is untouched _and_ some build containing the same feature code runs at base speed. Absent any of those three,
the gate stands.
