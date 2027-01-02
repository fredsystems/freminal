# Kitty Protocol Reference (freminal implementation notes)

Last updated: 2026-12-24 — Task 249 — "Text sizing (OSC 66)", "Editing controls, scrolling and
the screen": one rule now covers every control that erases or takes apart a block: it is erased on
every row it covers, its scrollback rows included (cell edits, DECDWL / DECDHL, the prompt a reset
puts back, and text taking a block apart now do what line moves already did). No other section
changed.

Earlier: 2026-12-23 — Task 211 — new "Shell integration: click to move the cursor"
section (the `cl=` and `click_events=` options on OSC 133 `A` and `N`, what freminal sends,
and the differences from kitty), and the shell-integration roadmap row. No other section changed.

Earlier: 2026-12-23 — "Text sizing (OSC 66)", "Editing controls, scrolling and the
screen": a block a line move tears is now erased on every row, its scrollback rows included;
cell edits and DECDWL / DECDHL still clear only the screen rows; and the full-screen scroll-up
note now says which screen discards lines. No other section changed.

Earlier: 2026-12-22 — "Program status (OSC 7501)": presentation now covers a tab badge
across every pane of the tab with an icon per blocked kind, notifications and a window
attention hint for a program that becomes blocked, done or failed while the user is not
looking at its pane, and a ten-second per-pane rate limit. Difference 4 and "Where it
lives" are updated. No other section changed.

Earlier: 2026-12-21 — the maintainer's manual checks passed on the 0.13.3 build: the text
sizing roadmap row no longer reads "visual check against kitty pending", and the note under
the clipboard platform table records the `kitten clipboard` check (verified by the maintainer
on 2026-12-21); the macOS and Windows rows now say what CI proves.
No other section changed.

Earlier: 2026-12-19 — Task 104 — new "Text sizing (OSC 66)" section, moved out of
the future-version stubs and checked against kitty 0.51.1: the keys and limits, placement
and the wrap rules, the four overwrite rules, the editing controls, scrolling, resize,
copy and search, the large cursor, rendering (per-row slices, shrink-to-fit, fractional
alignment), and the deliberate differences from kitty and from the spec text. The roadmap
row reads "Filled in; visual check against kitty pending", and the note in "Splitting text
into cells" about explicit width now points at the section. No other section changed.

Earlier: 2026-12-18 — Task 186 — new "Program status (OSC 7501)" section, checked
against the Program Status Protocol revision 0.4 and kitty 0.51.1: the envelope, the
limits (the specification's 128-byte `id`, not kitty's 263), the lifetime rules, the
choices where the specification leaves room, the tab badge and tooltip, and the five
deliberate differences from kitty. No other section changed.

Earlier: 2026-12-18 — Task 103 — new "Multiple cursors (CSI)" section: the wire
format, the three queries, the clears (ED 2, ED 3 and ED 22, a screen switch, RIS and
DECSTR), the colour pair and the text under the extras, checked against kitty master's
`docs/multiple-cursors-protocol.rst` and the kitty 0.49.2 changelog, with six deliberate
differences. The roadmap row reads "Filled in; conformant". No other section changed.

Earlier: 2026-12-18 — Task 141 — new "Miscellaneous protocol extensions" section:
the simple save and restore of modes (bare and list forms), the mouse-leave report and
`CSI 22 J`, checked against kitty master's `docs/misc-protocol.rst` on 2026-12-17, with
the deliberate differences. The roadmap row reads "Filled in; conformant". No other
section changed.

Earlier: 2026-12-07 — Task 137 — the "Keyboard protocol compliance" section is
rewritten to the shipped encoder (checked against kitty 0.51.1): the current state, the list
of places where the spec is silent and freminal follows kitty, and the deliberate differences
(flag 4 alone, legacy Ctrl+Shift, pure text under flags 8 and 16, `?1036`). No other section
changed.

Also 2026-12-07 — Task 136 — the graphics placement model is built, so
the "Known gaps (placement model)" section is gone and the graphics section is
conformant. Placements are first-class and independent of the text cells: text and
erases leave images alone (only ED 2, ED 3, RIS and the `?1049` clear remove them),
placements overlap and carry their own size, z-index layers images below
backgrounds, below text and above text, `c` or `r` alone derives the other axis,
the cursor moves right by the placement's columns and down by its rows, relative
placements follow and cascade per placement, and Unicode placeholders are text
that is resolved when a row is flattened (aspect-fit and centred, left-neighbour
inheritance on the same row, pid 0 takes the newest virtual placement, 16-colour
ids). The delete family acts on the placement store. The feature-query table now
reports `z` for `e=p` and `e=T`. "Documented differences from kitty (graphics)"
gains the placement-model differences, each with its reason. The "freminal
current-state" subsection is rewritten and the roadmap row reads "Filled in;
conformant".

Earlier: 2026-11-23 — Task 134 — new "Splitting text into cells" section:
how freminal splits ordinary text into cells under the kitty text-sizing
specification's algorithm (Unicode 17.0.0 generated tables, clusters that continue
across reads, the VS15 / VS16 / SARA AM width effects, the 256-byte cell cap, lossy
UTF-8 decoding), checked against kitty 0.51.0, and the five deliberate differences
from kitty. The roadmap table gains a row for it and the OSC 66 stub points at the
section. No other section changed.

Earlier: 2026-11-22 — Task 135 — the "Graphics protocol completion"
section is re-distilled from the kitty 0.51.0 graphics page and rewritten to the
shipped behaviour. It now covers the reply gate, key order and quiet rules, the
code set, the id ranges, the transmission limits, host media and shared-memory
names, `a=q` as a full load, feature queries (`e=`), indexed colour (`f=8`,
`f=16`), the usage hint (`N`), animation, `d=f` / `d=F`, `t=t` deletion on a
failed read and the Windows identity check, the handling of a dropped oversize
chunk, and the window-size reports (`CSI 14 t`, `CSI 14 ; 2 t`, `CSI 15 t`,
`CSI 16 t`, `TIOCGWINSZ`). The deliberate differences from kitty and the known
gaps in the placement model are listed. No other section changed.

Earlier: 2026-11-20 — Task 147 — string terminators, graphics transfer and
keyboard encoding notes (including per-character non-ASCII text under flag 8). A bare ESC (one not followed by `\`) now ends an OSC,
DCS or APC string, which is a freminal difference from kitty for the OSC 99,
OSC 22 and graphics envelopes (147.8). The graphics notes record the chunk
assembler's cap (147.13), the debug-level log for an `a=p` naming an unknown id
(147.13) and the Windows `t=t` deletion by handle, with the platform difference
routed to Task 135 (147.14). The keyboard deltas record that every generated
CSI / SS3 introducer honours S8C1T (147.4), the application-keypad SS3 forms
(147.5), the legacy Alt+text ESC prefix (147.24) and that mouse reports no
longer pass through the key encoder (147.C1). No other section changed.

Earlier: 2026-11-19 — Task 140 — new "Underlines and SGR parity" section,
distilled from the kitty 0.49.2 underlines page and the SGR part of the misc
protocol page, and written to the shipped behaviour: SGR 21, `4:N`, SGR 221 and
222, the underline colour rules, per-cell underline geometry, the background-only
erase tag, the terminfo entry, freminal's deliberate differences from kitty and
where it is implemented. The roadmap row now reads "Filled in; conformant". No
other section changed. Review fixes: DCH fills its vacated right edge, an
overflowing `4:N` is dashed, DECDHL rows lay decorations out in the doubled box,
and the narrow-cell solid dash and the whole-row IL/DL/SU/SD fills are recorded as
matching kitty (three differences remain).

Earlier: 2026-11-19 — Task 139 — new "Pointer shapes (OSC 22)" section,
distilled from the kitty 0.49.2 page and written to the shipped behaviour, which
is conformant: the wire format, the four operations, the query items, the
per-screen stacks and their reset, the name table (the 30 CSS names, the
`col-resize` / `row-resize` aliases and kitty's 46 aliases), the GUI
interaction, freminal's four deliberate differences from kitty and where it is
implemented. The roadmap row now reads
"Filled in; conformant". No other section changed.

Earlier: 2026-10-22 — Task 150 — the notification backends moved from
`gui/osc99/` to the `freminal-notify` crate (`freminal-notify/src/`), and their
threads are now named `freminal-notify-*`. The paths and thread names below are
updated. No OSC 99 behaviour changes.

Earlier: 2026-10-22 — Task 149 — the OSC 99 "Legs" note records that the
legacy OSC 9 / 777 / 133 `D` notifications share each platform's native
backend, and that `notify-rust` is now macOS-only. No OSC 99 behaviour changes.

Earlier: 2026-10-12 — Task 138 — the "Desktop notifications (OSC 99)"
section is re-distilled from the kitty 0.49.2 page and rewritten to the shipped
behaviour, which is conformant: the per-key and per-payload behaviour, the reply
formats, the `p=?` answer per routing, platform and daemon, the leg capability
table and the documented differences from kitty. The standard icon names are
honoured on every leg (Tasks 138.C4 and 138.C5), so the "Remaining conformance
gap" subsection is removed. The Task 99 current-state notes and the alive-map
deferral are removed (superseded). The section was re-checked against the code
after the adversarial-review cleanups (138.C6 to 138.C15) and the
confirmation-review cleanups (138.C18 to 138.C22): hard text limits, name-length
limits, reassembly bounds, rejected-chunk handling, per-pane quotas, `p=alive`
semantics, pruning of a gone pane's notifications, bus-down routing, the D-Bus
service and its reconnect timer, the lazy icon scan, the toast's exit fade, and
the macOS/Windows delivery worker and icon directory. Manual-test fixes
(138.C23, 138.C24): a successful `CloseNotification` is the close, and named
icons also travel as `image-path`. No other section changed.

Last updated: 2026-10-10 — Task 131 — the keyboard mode stack is per screen
(131.3, fixes B15) and kitty graphics placements are per screen (131.7, 131.C5);
see "freminal current-state deltas: keyboard" and "freminal current-state:
graphics". No other section changed.

Last updated: 2026-10-10 — Task 130 — the OSC 99 `p=?` capability query is
now answered on the PTY thread in stream order, gated on configuration and
platform (see "Capability handshake" under the current-state deltas); the
rest of this file is unchanged.

Last updated: 2026-10-08 — Task 126.4 — roadmap table and future-version stubs
renumbered to the v0.13.x plan; current-state sections flagged as superseded
(see the note below).

**Superseded current-state sections.** The keyboard "freminal
current-state" section predates the **2026-10-08 compliance audit** in
`DESIGN_DECISIONS.md` ("Kitty Protocol Compliance: Scope and Cross-Milestone
Decisions (v0.13.x)"); the notifications and
pointer-shape sections were written after it. That audit found real spec deviations in every protocol freminal had claimed to
support, so statements here that a protocol is "implemented" or "done" describe
the feature surface that shipped, not conformance to the kitty spec. Where this
file and the audit disagree, the audit wins. Each protocol task in v0.13.x
refreshes its own section here as it lands; the notifications section was
refreshed by Task 138 and is current, as are the pointer-shapes section (Task 139)
and the graphics section (Tasks 135 and 136).

## Provenance and scope

This document is a **distilled, freminal-facing** reference for the kitty
terminal protocol extensions that freminal implements or plans to implement. It
is a working aid for the kitty-protocol roadmap (v0.11.0 onward) so that
implementers and reviewers do not have to re-fetch and re-digest the upstream
specs for every subtask.

It is **not** a verbatim copy of the kitty documentation. It captures the wire
formats, key tables, response/report byte layouts, error codes, and numeric
limits that freminal must match — the mechanical surface — not the upstream
prose, rationale, or examples.

- Source: the kitty terminal documentation, sections _Desktop notifications_,
  _Mouse pointer shapes_, _Terminal graphics protocol_, and _Comprehensive
  keyboard handling in terminals_.
- Upstream authority (always defer to these; this file is a snapshot):
  - <https://sw.kovidgoyal.net/kitty/desktop-notifications/>
  - <https://sw.kovidgoyal.net/kitty/pointer-shapes/>
  - <https://sw.kovidgoyal.net/kitty/graphics-protocol/>
  - <https://sw.kovidgoyal.net/kitty/keyboard-protocol/>
  - <https://sw.kovidgoyal.net/kitty/text-sizing-protocol/> (the cell-splitting
    algorithm, see "Splitting text into cells", and OSC 66 itself, see
    "Text sizing (OSC 66)")
  - <https://sw.kovidgoyal.net/kitty/multiple-cursors-protocol/>
- Distilled from upstream as of **2026-07-05** (keyboard key tables reconfirmed
  during Task 101 and Task 114 — the functional-key codepoint table was
  re-checked against upstream when wiring the raw-winit delivery path),
  corresponding to kitty **~0.47.x**. The desktop-notifications section was
  re-distilled on **2026-10-12** against kitty **0.49.2**, and the pointer-shapes
  section was distilled on **2026-11-19** against the same baseline. The
  graphics section was re-distilled on **2026-11-22** against kitty **0.51.0**.
- Attribution: the kitty documentation is authored by Kovid Goyal and is
  licensed GPL-3.0. This file is a distilled derivative for implementation
  reference within freminal.

**Drift guard.** kitty's specs are versioned and evolve. Treat any conflict
between this file and the upstream URLs above as "upstream wins", and update
this file (and its `Distilled ... as of` date) when reconciling. Do not let this
file silently rot into a liar; if a subtask finds it stale, fix it as part of
that subtask.

The **goal for all kitty protocol work in freminal is 100% compliance** with the
stable kitty spec for each protocol. This reference exists to make that
achievable and verifiable.

## How this maps to the roadmap

| Protocol                                | Milestone | Task(s)                                               | Status in this doc                                    |
| --------------------------------------- | --------- | ----------------------------------------------------- | ----------------------------------------------------- |
| Desktop notifications (OSC 99)          | v0.13.0   | 138 (conformance; 99 shipped)                         | Filled in; conformant                                 |
| Pointer shapes (OSC 22)                 | v0.13.0   | 139                                                   | Filled in; conformant                                 |
| Underlines and SGR parity               | v0.13.0   | 140                                                   | Filled in; conformant                                 |
| Graphics protocol                       | v0.13.1   | 135, 136 (conformance and placement; 13, 100 shipped) | Filled in; conformant                                 |
| Keyboard protocol                       | v0.13.1   | 137 (conformance; 35, 101, 114 shipped)               | Filled in                                             |
| Unicode width and cell splitting        | v0.13.1   | 134 (text-sizing spec, algorithm part)                | Filled in; conformant                                 |
| Program status (OSC 7501)               | v0.13.3   | 186                                                   | Filled in; conformant                                 |
| Multiple cursors (CSI)                  | v0.13.3   | 103                                                   | Filled in; conformant                                 |
| Misc protocol extensions                | v0.13.3   | 141                                                   | Filled in; conformant (three sections, see below)     |
| Unscroll (`CSI Ps + T`)                 | v0.13.4   | 142                                                   | Filled in; conformant (differences listed below)      |
| DECCARA / DECSACE                       | v0.13.4   | 143                                                   | Filled in; conformant (differences listed below)      |
| Color control (OSC 21) and colour stack | v0.13.4   | 144                                                   | Filled in; conformant                                 |
| Shell integration compatibility         | v0.13.4   | 145, 211                                              | Click to move filled in (differences listed below)    |
| File transfer over TTY (OSC 5113)       | v0.13.3   | 102                                                   | Filled in; conformant, with the differences listed    |
| Text sizing (OSC 66)                    | v0.13.3   | 104                                                   | Filled in; visual check passed (2026-12-21)           |
| Clipboard (OSC 5522)                    | v0.13.3   | 146                                                   | Filled in; conformant (differences listed below)      |
| Drag and drop (OSC 72)                  | v0.13.4   | 105                                                   | Stub (stable upstream; blocked locally by winit 0.30) |

Colored/styled underlines shipped in Task 47 and were brought to full parity by
Task 140; the base kitty keyboard/graphics subsets are already shipped (Tasks 35, 13) and are covered here only where v0.11.0 extends them.

Shared foundation work for these tasks (CSI dispatch, wire infrastructure, reverse
path, screen-scoped state, colour foundation, consent prompt, Unicode width) is
Tasks 128–134; see `DESIGN_DECISIONS.md`, "Kitty Protocol Compliance: Scope and
Cross-Milestone Decisions (v0.13.x)".

---

## Desktop notifications (OSC 99)

Reference for Tasks 99 and 138. OSC 99 is the stateful sibling of OSC 9 /
OSC 777 (Task 76): it adds notification identity, chunked payloads, activation,
close and alive reports written back to the application, buttons, icons,
sounds, urgency, occasion, auto-expiry, filtering hints and a capability
handshake.

**Baseline: kitty 0.49.2** (this section was re-distilled from the upstream page
on 2026-10-12). freminal conforms to it (Task 138, v0.13.0, including the
standard icon names on every leg, Tasks 138.C4 and 138.C5). Where freminal
deliberately differs from kitty, the difference is listed under "Documented
differences from kitty" below; everything else in this section is what the spec
says and what freminal does.

### Envelope (OSC 99)

```text
ESC ] 99 ; <metadata> ; <payload> ST
```

- `ESC ]` is `0x1B 0x5D`. `ST` is `ESC \` = `0x1B 0x5C`.
- `<metadata>` is zero or more `key=value` pairs separated by **colons** (`:`).
- **Both semicolons are always present**, even when metadata is empty.
- Every metadata key is a single character `[a-zA-Z]`; values are words from the
  set ``a-zA-Z0-9-_/+.,(){}[]*&^%$#@!`~`` (so raw base64, including `+ / =`,
  is a legal value).
- The payload is interpreted according to the `p=` key.
- A receiver must ignore keys it does not understand. For a known key with a
  value it does not understand, it should either ignore the whole escape code
  or make a best effort. freminal ignores that key and applies the rest.
- **Bare ESC (a freminal difference, Task 147.8).** An ESC followed by anything
  other than `\` ends the escape code: the body received so far is dispatched
  and the ESC starts a new escape sequence. This is the Williams VT state
  machine, as Ghostty and WezTerm do; kitty, and freminal before this task, keep
  the ESC in the body. `ESC BEL` ends the string at the ESC, and BEL then
  begins a new escape. BEL and the C1 ST under S8C1T still terminate.

Minimal example (title only, no metadata): `ESC ] 99 ; ; Hello world ST`.

### Metadata key table

| Key | Values                                                        | Default        | Meaning                                                                               |
| --- | ------------------------------------------------------------- | -------------- | ------------------------------------------------------------------------------------- |
| `a` | comma list of `report`, `focus`, each optionally `-`-prefixed | `focus`        | Action on activation: `focus` the source window and/or `report` back to the app.      |
| `c` | `0` or `1`                                                    | `0`            | When `1`, send a close report to the app when the notification is closed.             |
| `d` | `0` or `1`                                                    | `1`            | Done flag. `0` = more chunks coming, hold display. `1` = complete, display now.       |
| `e` | `0` or `1`                                                    | `0`            | When `1`, this chunk's payload is base64 (RFC 4648). Otherwise escape-safe UTF-8.     |
| `f` | base64 UTF-8 app name                                         | unset          | Application name. Used for filtering; also a fallback icon source.                    |
| `g` | identifier                                                    | unset          | Icon-data cache key (UUID-like). Caches transmitted icon data for the session.        |
| `i` | identifier                                                    | unset          | Notification id. UUID-like. Required to chunk and to receive reports. `i=0` reserved. |
| `n` | base64 UTF-8 icon name                                        | unset          | Icon name (symbol or app id). May repeat; first available wins.                       |
| `o` | `always`, `unfocused`, `invisible`                            | `always`       | Occasion: when to honour the notification.                                            |
| `p` | payload type (see below)                                      | `title`        | Interpretation of the payload.                                                        |
| `s` | base64 sound name                                             | `system`       | Sound to play. `silent` = none. `system` = platform default.                          |
| `t` | base64 UTF-8 type                                             | unset          | Notification type/category. May repeat. Used for filtering.                           |
| `u` | `0`, `1`, `2`                                                 | unset (normal) | Urgency: `0` low, `1` normal, `2` critical. Plain integer, not base64.                |
| `w` | integer `>= -1`                                               | `-1`           | Auto-expire after N ms. `-1` = OS default, `0` = never, `>0` = ms (best-effort=0).    |

Version notes upstream: `o` added 0.31.0; `u` 0.35.0; `c f t n s g` and the
update, close and query actions 0.36.0.

### How freminal handles each key

| Key | freminal                                                                                                                                                                                                                                                                                                                                                       |
| --- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `a` | Words are edits applied in arrival order, starting from `{focus}`; unknown words are ignored; an empty `a=` changes nothing; edits keep accumulating across chunks (differs from kitty). `focus` raises the pane, `report` sends a report.                                                                                                                     |
| `c` | `0` is off; any other value, an empty one included, is on (kitty's `v != 0`). On macOS and Windows a `c=1` request is answered with `p=close;untracked` when the notification is shown.                                                                                                                                                                        |
| `d` | `0` means more chunks follow; any other value, an empty one included, is done (kitty's `v != 0`).                                                                                                                                                                                                                                                              |
| `e` | `1` is base64; any other non-empty value is plain text. Base64 chunks decode as one stream, so chunk-then-encode and encode-then-chunk both work.                                                                                                                                                                                                              |
| `f` | Base64 UTF-8; invalid or empty is ignored. Sent as the D-Bus `app_name`, matched by `osc99_filters` (`app`), and the fallback for the `.desktop` icon lookup on Linux/BSD.                                                                                                                                                                                     |
| `g` | Sanitised like `i`. The icon cache is global (not per pane), least-recently-used, 64 entries and 4 MiB. A transmitted icon is cached before the `o=` gate, so a suppressed notification still fills it. A notification with no title and no body but icon data and a `g=` key is not shown; it only primes the cache (kitty caches before its no-title check). |
| `i` | Sanitised: bytes outside `[A-Za-z0-9_+.-]` are removed and the result is cut to 512 bytes; an id that is empty afterwards is absent. `i=0` is an ordinary id.                                                                                                                                                                                                  |
| `n` | Base64 UTF-8; invalid or empty is ignored. The eight standard names are honoured on every leg; any other name is resolved on Linux/BSD only (see icons below).                                                                                                                                                                                                 |
| `o` | Pane-aware (see occasions below). An unrecognised value is ignored.                                                                                                                                                                                                                                                                                            |
| `p` | An unknown value is its own payload type: its payload is discarded and its metadata and `d=` still apply.                                                                                                                                                                                                                                                      |
| `s` | Base64 UTF-8; invalid or empty is ignored. See sounds below.                                                                                                                                                                                                                                                                                                   |
| `t` | Base64 UTF-8; invalid or empty is ignored. The first non-empty type is the D-Bus `category` hint; all are matched by `osc99_filters` (`type`).                                                                                                                                                                                                                 |
| `u` | An unparsable value is ignored. Linux/BSD honours it (the `urgency` hint); the macOS and Windows system legs have no urgency and do not advertise it. The toast shows `2` as an error toast.                                                                                                                                                                   |
| `w` | An unparsable value is ignored; a value below `-1` is `-1`; an integer beyond the 64-bit range is clamped, and a positive value above `u32::MAX` ms is clamped to it. A positive value is enforced by freminal on every tracked leg; see expiry below.                                                                                                         |

### Payload types (`p=`)

| `p=` value | Direction | Payload meaning                                                          |
| ---------- | --------- | ------------------------------------------------------------------------ |
| `title`    | app→term  | Notification title (default). Concatenated across chunks.                |
| `body`     | app→term  | Notification body. Concatenated across chunks.                           |
| `close`    | both      | app→term: close the notification with this `i=`. term→app: close report. |
| `icon`     | app→term  | Icon image bytes (PNG/JPEG/GIF), must be `e=1`. 256x256 recommended.     |
| `alive`    | both      | app→term: liveness poll. term→app: comma list of live ids.               |
| `buttons`  | app→term  | Button labels, U+2028-separated. Escape-safe UTF-8 or base64.            |
| `?`        | both      | Capability query / response (see handshake).                             |

Unknown `p=` values must be ignored (forward compat).

### Identity, chunking, size limits

- `i=` ties chunks together. Send the title/body across multiple escape codes;
  the terminal concatenates same-typed payloads.
- `d=0` on every chunk except the last; `d=1` (or absent, default) finalizes and
  triggers display.
- Per-chunk payload limit: **2048 bytes before encoding** or **4096 bytes after
  encoding**. Terminals may impose a sane total cap (DoS guard).
- A notification with an `i=` that is still displayed is **replaced**; otherwise
  a new one is displayed. A notification with no `i=` is never an update: two
  id-less notifications are two unidentified notifications.
- `p=close` and `p=alive` with no `i=`: a no-op (freminal sends no reply).
- A notification with neither title nor body is ignored. If it has body but no
  title, the body is used as the title.
- Identifiers (`i=`, `g=`): characters from `[a-zA-Z0-9_\-+.]` only. **Terminals
  must sanitize or reject ids before echoing them in reports** (injection
  guard). `i=0` is the reserved "no id" sentinel for backwards compatibility;
  apps must not use it as a real id.

freminal's limits and reassembly:

- Receiver leniency: a sequence (metadata plus payload) may be up to 1 MiB, more
  than the senders' 2048 and 4096 byte limits, and a notification up to 1 MiB in
  total (payloads plus the cost of its list metadata). A sequence with more than
  64 metadata items is rejected by the parser (debug-logged, no payload bytes).
  A sequence whose OSC body (`99;` and everything after it) is over 1 MiB never
  reaches OSC 99: the OSC accumulator drops it silently, with no reply and no
  tombstone, so a later chunk of the same transfer can still start a truncated
  notification. Spec senders keep every chunk to 4096 bytes or less, so only a
  non-conforming sender is affected. The parser's own 1 MiB guard is a backstop
  that is reachable only by calling it directly.
- A decoded `f=`, `s=`, `n=` or `t=` value longer than 256 characters (counted as
  characters, not bytes) is ignored like an undecodable one: that key only, and
  the rest of the sequence still applies. These scalar values are not charged to
  the pending budget, so this bounds them.
- A rejected non-final chunk does not leave a truncated notification behind: the
  handler recovers the chunk's `i=` and `d=` from the raw metadata, best effort,
  and tombstones the transfer, so the rest of it, final chunk included, emits
  nothing. A rejected id-less non-final chunk (`d=0`) tombstones the unidentified
  slot even when nothing was pending, because it starts or continues a transfer
  whose remaining chunks must be discarded; the transfer's final chunk removes the
  tombstone. A rejected id-less final chunk changes nothing when the slot is
  empty, and ends the transfer in the slot when it is not.
- Per-notification caps, each of which drops the transfer the same way (a
  tombstone for a non-final chunk): the title, body and buttons payloads are held
  to 64 KiB each (finalisation cuts them far shorter anyway), the icon payload to
  1 MiB, and `n=`, `t=` and `a=` entries to 64 each.
- A handler-wide budget of 8 MiB covers every in-flight notification together,
  the unidentified slot included (payload bytes plus list-metadata cost). A chunk
  that would pass it first evicts the least recently touched other entries, which
  are removed, not tombstoned; if the chunk's own notification still does not fit,
  the transfer is dropped. The budget is checked after a chunk lands, so it can be
  exceeded by at most one chunk before eviction.
- Chunks with no `i=` share one unidentified slot, like kitty's single pending
  command keyed by "no id". An identified content chunk discards an accumulating
  unidentified slot (a different id replaces kitty's one pending command); a
  dropped transfer's tombstone in that slot is kept.
- Identified chunks are held in a map of at most 128 ids. A new id at the cap
  evicts the least recently touched entry (a dropped transfer's tombstone
  included), so the map never refuses a chunk. A complete single-chunk
  notification with no pending entry is finalised without entering the map.
- Metadata merges across chunks: scalars (`c o u w f g s`) take the latest
  explicit value, `n` and `t` concatenate, `a=` edits accumulate, and `e`, `p`
  and `d` are per chunk. Defaults apply once, at finalisation.
- `p=?`, `p=close` and `p=alive` act at once whatever `d=` says and never touch
  the pending map.
- At finalisation: C0 controls except LF, DEL and the C1 controls are removed; a
  title or body longer than 1024 characters is cut to its first 1024 characters
  with no marker (kitty's `limit_size`; the control characters are removed first,
  see "Documented differences from kitty"); at most 8 buttons are kept, each cut the
  same way at 256 characters; an empty title takes the body. A button label that
  is empty before stripping is not a button; one that strips to nothing becomes
  U+FFFD, so later button numbers do not shift. App name, types, icon names and
  the sound name also lose LF.
- A plain (`e=0`) payload that is not UTF-8 decodes lossily (U+FFFD).

### Reports written back to the application (reverse PTY path)

The GUI sends each report to the originating pane's PTY thread as a structured
`GuiReply` (`InputEvent::Reply`), and the handler frames it like every other
reply, honouring S8C1T (Task 130). Ids, button numbers and live-id lists are
sanitised to the identifier set when they are written. The `p=?` handshake never
reaches the GUI: the PTY thread answers it itself.

Activation (only when `a=report` was set):

```text
ESC ] 99 ; i=<id> ; <button-index-or-empty> ST
```

- Whole-notification activation: empty payload — `ESC ] 99 ; i=<id> ; ST`.
- Button activation: 1-based button number as the payload —
  `ESC ] 99 ; i=<id> ; 1 ST` for the first button.
- If the notification had no `i=`, use `i=0` in the report.
- The terminal **must not** send a report unless `a=report` is set.

Close (only when `c=1` was set):

```text
ESC ] 99 ; i=<id> : p=close ; ST
```

- On platforms that cannot track close (e.g. macOS), reply immediately with the
  literal payload `untracked`: `ESC ] 99 ; i=<id> : p=close ; untracked ST`.
  freminal does this on macOS and Windows, when the notification is shown.
- If a notification is updated, the close event is not sent unless the updated
  notification also requested one.
- If both `a=report` (activated) and `c=1`, both the activation and close reports
  are sent.

Alive (liveness polling, for `untracked` platforms):

```text
app→term:  ESC ] 99 ; i=<any-id> : p=alive ; ST
term→app:  ESC ] 99 ; i=<any-id> : p=alive ; id1,id2,id3 ST
```

- The `i=` in the response echoes the request's `i=` (multiplexer routing).
- Payload is the comma-separated list of currently-live notification ids.
- freminal lists the requesting pane's identified instances, sorted and without
  duplicates. Other panes' instances are never listed. An instance is listed
  while one of its legs is open and has not been asked to close: `p=close` and
  expiry remove it at once, while an activated `c=1` instance whose desktop
  notification is still displayed stays listed until the daemon closes it, as in
  kitty. A display on the macOS/Windows system leg alone is shown, answered and
  forgotten at once, so it is never listed.

### Capability handshake (`p=?`)

```text
app→term:  ESC ] 99 ; i=<id> : p=? ; ST
term→app:  ESC ] 99 ; i=<id> : p=? ; key=value : key=value ST
```

An id-less query is answered with `i=0`. The response's capability keys (after
the second `;`, colon-separated) — freminal advertises **only what it actually
implements** for the configured routing, the platform and the notification
daemon:

| Key | Value / rule                                                                        |
| --- | ----------------------------------------------------------------------------------- |
| `a` | comma list of supported actions. If none supported, omit `a` entirely.              |
| `c` | `c=1` if close events supported; otherwise omit `c`.                                |
| `o` | comma list of supported occasions. If none, send `o=always`.                        |
| `p` | comma list of supported payload types. Must contain at least `title`.               |
| `s` | comma list of supported sound names. Should include at least `system` and `silent`. |
| `u` | comma list of supported urgency values. If unsupported, omit `u`.                   |
| `w` | `w=1` if auto-expiry supported; otherwise omit.                                     |

Detection: the app sends `p=?` then a DA1 request; if only the DA1 response comes
back, OSC 99 is unsupported.

freminal's answer:

- It is written on the PTY thread in stream order, so it precedes the answer to
  a DA1 sent after it in the same write.
- The keys come in kitty's order: `a`, `o`, `u`, `p`, `c`, `w`, `s`. The `p` list
  is in the order `title,body,?,close,icon,alive,buttons`; `title`, `?`, `close`
  and `alive` are always present and `body`, `icon` and `buttons` only when
  displayed. `p=close` stays advertised on macOS and Windows although the
  desktop notification there cannot be closed: kitty advertises it
  unconditionally, and the request still closes the toast leg and forgets the
  instance. `o=always,unfocused,invisible` is always sent. `a` lists `focus`
  and `report` as supported and is omitted when neither is. `u=0,1,2` is sent
  only when urgency is advertised. `s` is `system,silent`, plus
  `error,info,question,warn,warning` when the standard names are honoured.
- **OSC 99 is unsupported** (every request is ignored before reassembly and
  `p=?` is not answered, so the application sees a terminal that does not speak
  OSC 99) when `[notifications] enabled` is false, `osc_99` is false,
  `routing_osc99` is `disabled`, or `routing_osc99` is `system` and the
  Linux/BSD session bus cannot be reached. Turning support off discards
  every in-flight transfer.
- What is advertised follows the legs the routing uses. Each leg has a
  capability set:

| Capability           | Toast | Linux/BSD system     | macOS system | Windows system |
| -------------------- | ----- | -------------------- | ------------ | -------------- |
| Activation report    | yes   | daemon has `actions` | no           | no             |
| Focus on activation  | yes   | daemon has `actions` | no           | no             |
| Close events (track) | yes   | yes                  | no           | no             |
| Auto-expiry          | yes   | yes                  | no           | no             |
| Urgency              | yes   | yes                  | no           | no             |
| Standard sound names | no    | daemon has `sound`   | no           | no             |
| Body                 | yes   | daemon has `body`    | yes          | yes            |
| Buttons              | yes   | daemon has `actions` | no           | no             |
| Icon image data      | no    | yes                  | yes          | yes            |

- The Icon image data row is the `icons` capability, which `p=?` advertises as
  `icon`: it is about a transmitted `p=icon` payload. The eight standard icon
  names (`n=`) are honoured on every leg whatever it says: a bundled-font glyph on
  the toast, a rendered glyph image on macOS and Windows, a freedesktop icon on
  Linux/BSD.
- The routing combines its legs:
  - `toast` and `system` use their one leg.
  - `both` shows both legs together. A feature that one leg suffices for
    (report, focus, urgency, sound names, body, buttons, icons) is advertised if
    either leg has it. A per-notification guarantee (close events, auto-expiry)
    is advertised only if both legs have it. With no system leg, only the toast
    shows.
  - `system_when_unfocused` shows one leg or the other depending on window
    focus, so every feature needs both legs. With no system leg (the Linux/BSD
    session bus cannot be reached) every notification routes to the toast at
    every focus state, as `both` does, so it advertises the toast leg's
    features.
- The Linux/BSD daemon's capabilities (`body`, `actions`, `body-markup`,
  `sound`) come from `GetCapabilities`. Until the daemon answers, `body`,
  `actions` and `body-markup` are assumed and `sound` is not. A later answer, or
  an unreachable bus, is re-broadcast to every pane so the next query is
  truthful. Capabilities are fetched again after every change of the daemon's
  owner.

Example replies (written without the spaces the spec shows around the colons):

```text
toast, any platform:
a=focus,report:o=always,unfocused,invisible:u=0,1,2:p=title,body,?,close,alive,buttons:c=1:w=1:s=system,silent

system, Linux/BSD, daemon with body, actions and sound:
a=focus,report:o=always,unfocused,invisible:u=0,1,2:p=title,body,?,close,icon,alive,buttons:c=1:w=1:s=system,silent,error,info,question,warn,warning

system, macOS:
o=always,unfocused,invisible:p=title,body,?,close,icon,alive:s=system,silent

system, Windows:
o=always,unfocused,invisible:p=title,body,?,close,icon,alive:s=system,silent

both, macOS:
a=focus,report:o=always,unfocused,invisible:u=0,1,2:p=title,body,?,close,icon,alive,buttons:s=system,silent

system_when_unfocused, macOS:
o=always,unfocused,invisible:p=title,body,?,close,alive:s=system,silent

system_when_unfocused, Linux/BSD with the session bus unreachable (the toast
leg, the same reply as toast routing):
a=focus,report:o=always,unfocused,invisible:u=0,1,2:p=title,body,?,close,alive,buttons:c=1:w=1:s=system,silent
```

### Icons, sounds, occasions, urgency, expiry

- Icon by name (`n=`, base64): required names any impl must resolve:
  `error`, `warn`/`warning`, `info`, `question`, `help`, `file-manager`,
  `system-monitor`, `text-editor`. App-id names use the `.desktop` stem (Linux)
  or bundle id (macOS). With no icon, the app name (`f=`) is used to find one.
- Icon by data (`p=icon`, `e=1`): PNG/JPEG/GIF. If both `n=` and `p=icon` given,
  a locally-found named icon wins; the transmitted image is the fallback.
- Icon cache (`g=`): cache transmitted data under this key for the session; later
  notifications can reuse it by sending `g=` alone. The cache may be bounded and
  evict the least recently used entry.
- Standard sound names: `system`, `silent`, `error`, `warn`/`warning`, `info`,
  `question`. Others are implementation-defined (e.g. freedesktop names on Linux).
- Occasion `o=`: `always` (default), `unfocused` (source window lacks keyboard
  focus), `invisible` (unfocused and not visible, e.g. inactive tab).
- Urgency `u=`: `0` low, `1` normal, `2` critical.
- Expiry `w=`: `-1` OS default, `0` never (best effort), `>0` milliseconds.
  Positive values are robust because the terminal can close the notification
  itself.

freminal:

- **Linux/BSD icons** are chosen in kitty's order. Each `n=` name in order: a
  standard name maps to its freedesktop name (`error` to `dialog-error`,
  `warn`/`warning` to `dialog-warning`, `info` to `dialog-information`,
  `question` to `dialog-question`, `help` to `system-help`, `file-manager` to
  `system-file-manager`, `system-monitor` to `utilities-system-monitor`,
  `text-editor` to `utilities-text-editor`); any other name is used when the XDG
  icon scan finds it (the scan runs once on a background thread, started by the
  first lookup rather than at startup, so a machine whose notifications never
  carry a non-standard `n=` name or an `f=` that needs a `.desktop` lookup never
  walks the icon directories; until it finishes unknown names fall through, and
  the on-disk spelling of the match is what is sent). If no name matched, the transmitted data is used, else the
  first name verbatim. With no names: the data, else the icon of the `.desktop`
  file whose stem or `Name=` equals `f=`, else freminal's own. Transmitted data
  that does not decode counts as no data. Decoding uses the `image` crate (PNG,
  JPEG, GIF, WebP; at most 4096x4096 and 64 MiB), applies the EXIF orientation,
  and downscales anything over 256 pixels to fit 256x256 (premultiplied, so
  transparent edges do not darken); the decoded pixels are sent as the
  `image-data` hint, as one byte array, and the last 8 decoded icons are kept.
  An icon chosen from the `n=` names is sent as `app_icon` and also as the
  `image-path` hint (138.C24; **differs from kitty**), because some daemons draw
  only the notification image. The `.desktop` and freminal fallbacks are
  `app_icon` only.
  Every notification also carries the `desktop-entry` hint `freminal`.
- **Linux/BSD sounds:** `system` sends no sound hint, `silent` sends
  `suppress-sound`, `error`, `warn`, `warning`, `info` and `question` send
  `sound-name` `dialog-error`, `dialog-warning`, `dialog-information` and
  `dialog-question`, and any other name is sent verbatim as `sound-name`. The
  standard names are advertised only when the daemon has `sound`.
- **macOS and Windows sounds:** `silent` is silent; `system` and any named sound
  play the platform default. Standard sound names are not advertised.
- **macOS and Windows icons:** names come first, as on Linux. The first `n=`
  name that is one of the eight standard names is drawn from the bundled
  `CaskaydiaCove` glyph for it to a 256x256 PNG (a white glyph, its coverage as
  alpha, centred on an opaque `#5A5A5A` rounded square tile inside a margin, so
  it reads on light and dark backgrounds) and shown as the notification image;
  each standard icon is drawn once per process. With no standard name, a
  transmitted icon is shown: it is decoded within the limits above and
  re-encoded as a PNG, so the OS never decodes the bytes the program sent. If
  the drawing or the decode fails there is no image. A name that is not standard
  cannot be resolved on these platforms (neither OS API takes a freedesktop icon
  name) and is ignored. Only the eight standard names are mandatory, so this is
  allowed.
- **Toast:** the first `n=` name that is standard shows as its bundled-font
  glyph in the toast's icon slot (the accent colour still follows the urgency);
  any other name is ignored, and a transmitted icon image is never shown. No
  sounds. Urgency `2` is an error toast that stays until dismissed, `1` is an
  info toast with its default lifetime (6 seconds), `0` is an info toast for 3
  seconds (all three when `w=` is `-1` or unset; `w=` overrides). A body click
  activates, each button reports its 1-based number, the dismiss square closes,
  and the toast shows a hand cursor with hover and pressed fills on buttons.
  More than five toasts evict the oldest that is not waiting to be dismissed
  first. A keyed toast closed by `p=close`, an enforced `w=` deadline or a gone
  pane fades out over the exit animation (400 ms, ignoring clicks and hover
  meanwhile) before it is removed; the `Closed` that follows is reported when
  the fade completes, not when the close was requested.
- **Occasions** are pane-aware. A pane is _focused_ when its OS window is focused,
  its tab is active and it is the tab's active pane. It is _visible_ when its OS
  window is focused and not minimised, its tab is active and no other pane in the
  tab is zoomed. `unfocused` shows only when the pane is not focused;
  `invisible` only when it is neither focused nor visible. (The choice of leg
  under `routing_osc99` still follows OS-window focus; that is freminal's own
  routing, not the protocol's.) Visibility requires OS-window focus because
  freminal cannot tell an occluded window from a merely unfocused one, so a pane
  in an unfocused OS window counts as not visible even when it is fully on
  screen, and `o=invisible` shows there. Minimisation comes from the window
  system's viewport information, which a Wayland compositor does not provide:
  there a minimised window reads as restored.
- **Expiry:** a positive `w=` is enforced by freminal, measured from display (an
  update restarts it), on every tracked leg (toast and Linux/BSD): at the
  deadline every leg is closed whatever the OS or hover state, and a close
  report follows with `c=1`. The toast of a `w=` notification has no timer of its
  own (it stays until dismissed), so hovering it cannot hold it past the
  deadline; only the default and low-urgency toast lifetimes pause while the
  pointer is over them. The value is also sent to the Linux daemon as
  `expire_timeout`. `w=0` never expires (toast: until dismissed). On macOS and
  Windows `w=` is passed as the OS timeout (a short or long toast on Windows,
  ignored on macOS) and freminal does not enforce it, so `w=1` is not advertised
  there.

### Allowing users to filter notifications

Well-behaved applications identify themselves with `f=` (application name,
ideally the `.desktop` stem or bundle id) and `t=` (notification type, may
repeat), both base64 UTF-8. They exist so users can filter notifications.

freminal: `[notifications] osc99_filters` is a list of `location:regex` rules
(and the bare rule `all`); locations are `title`, `body`, `app` (the `f=` value)
and `type` (any `t=` value). The regex is a search, case-sensitive (use `(?i)`),
built with a 1 MiB size limit. An absent body or app name is matched as the empty
string, as in kitty, so `body:^$` matches a notification with no body. Any
matching rule drops the notification silently: it is not shown, not registered
and gets no reply. The filter runs after the `o=` gate, as in kitty. An invalid
rule is logged and ignored. There is no `and` / `or` / `not`. A change applies
on config reload; if the registry is busy when it is applied, it is retried
every frame until it lands.

### Encoding rules

- Escape-safe UTF-8: valid RFC 3629 UTF-8 with **no** C0 (U+0000–U+001F), DEL
  (U+007F), or C1 (U+0080–U+009F) codepoints (so no newlines/tabs/CR).
- Base64: RFC 4648 standard alphabet. When chunking base64, either chunk before
  encoding (≤2048 raw bytes/chunk, include padding) or after encoding (≤4096
  bytes/chunk, padding only on the last chunk; terminals handle either).
- Title and body are plain text; no markup is allowed. On a Linux/BSD daemon that
  interprets markup (`body-markup`), freminal inserts U+200C after every `<` and
  `&` so they cannot form a tag or an entity, as kitty does.

### freminal current-state: notifications — conformant (Task 138, v0.13.0)

The feature shipped in Task 99 (v0.11.0) and was made conformant by Task 138
(v0.13.0), with the shared groundwork of Tasks 128 to 132. The pieces:

- **Parser** (`freminal-common/src/buffer_states/osc_notify_99.rs`):
  `parse_osc_99` turns one sequence into an `Osc99Command` in which every field
  with a default is unset-aware, so reassembly can merge chunks. An invalid value
  ignores its key; only the size guards are errors, and a rejected sequence is
  reported to the handler as `AnsiOscType::Notify99Rejected` so it can abandon
  the transfer it belonged to.
- **Reassembly and finalisation**
  (`freminal-terminal-emulator/src/terminal_handler/notify_99.rs`):
  `TerminalHandler::handle_osc99` is the single entry point. It answers `p=?`
  itself, forwards `p=close` and `p=alive` with an id as
  `WindowManipulation::Osc99Control`, and reassembles content into the typed
  transport `Notification99Data`
  (`freminal-common/src/buffer_states/osc99_notification.rs`; every flag is a
  named domain enum).
- **Registry** (`freminal/src/gui/osc99/registry.rs`): a pure state machine. Each
  displayed notification is an instance keyed by pane and `i=`, with the legs it
  is shown on. It returns effects (reply, show, close, focus) that a thin
  executor applies. A pane holds at most 32 instances (its own oldest is
  forgotten first, so a noisy pane cannot evict another pane's), and 128 overall
  as a backstop.
- **Legs:** the keyed toast (`freminal/src/gui/toast/`), the Linux/BSD zbus
  service (`freminal-notify/src/linux/`, `freminal-notify/src/presentation.rs`,
  `freminal-notify/src/icons/lookup.rs`, `freminal-notify/src/icons/decode.rs`),
  and the untracked macOS/Windows backend (`freminal-notify/src/untracked.rs`,
  `freminal-notify/src/icons/raster.rs`,
  `freminal-notify/src/icons/tempfiles.rs`,
  `freminal-notify/src/icons/decode.rs`). The Linux/BSD service and the
  macOS/Windows backends also show the legacy OSC 9 / 777 / 133 `D`
  notifications (Task 149): macOS uses
  `notify-rust` (a macOS-only dependency), Windows `tauri-winrt-notification`
  and Linux/BSD the zbus service, so no other platform builds `notify-rust`.
- **Routing and capabilities:** `route_osc99` in `freminal/src/gui/notifications.rs`
  applies the `o=` gate, the filters and `routing_osc99`; a frame's requests
  (displays, controls and icon primings) are routed strictly in arrival order by
  `osc99/glue.rs`. `freminal/src/gui/host_capabilities.rs` holds the leg tables
  and the pure combination function behind `p=?`.
- **Config:** `[notifications] enabled`, `osc_99`, `routing_osc99` (`toast`,
  `system`, `both`, `system_when_unfocused`, `disabled`) and `osc99_filters`.
  See `config_example.toml`.

Lifecycle summary:

- Update in place, `p=close` and `p=alive` see only the requesting pane's
  instances. An update replaces every leg in place (toast keyed replace, D-Bus
  `replaces_id`) and sends no close report for the replaced notification; the
  untracked leg (macOS, Windows) cannot update, so it shows another
  notification.
- `p=close` and expiry close every open leg (`CloseNotification` on Linux/BSD).
  A successful `CloseNotification` counts as the close; freminal does not wait
  for the daemon's `NotificationClosed` (**differs from kitty**). Some daemons
  never send it: wayle 0.1.3 drops a notification sent with `w=0`
  (`expire_timeout` 0) from its own tracking, so the signal never comes.
- Activation from any leg sends the activation report (when `a=report`), focuses
  (when `focus`: switch to the pane's tab, unzoom, activate the pane, raise the
  OS window; a compositor may refuse the raise, and freminal does not consume the
  D-Bus `ActivationToken`), and closes the other legs. A desktop activation
  also closes the activated desktop notification with `CloseNotification`
  (freminal never sends `resident`, so the daemon should have removed it
  anyway). Without `c=1` the instance
  is then forgotten; with `c=1` exactly one close report is sent once every
  tracked leg has closed.
- On Linux/BSD the signals `ActionInvoked` and `NotificationClosed` are believed
  only from the current owner of `org.freedesktop.Notifications`, so another
  session-bus client cannot forge an activation or a close. `GetNameOwner` and
  `NameOwnerChanged` follow a daemon restart. Each mapping records the unique
  name that answered its `Notify`, and an owner change closes only the instances
  recorded under a different owner. If `GetNameOwner` fails or finds nobody, the
  sender of the next successful `Notify` reply is adopted as the owner.
- `GetNameOwner` and `GetCapabilities` carry `NO_AUTO_START`, so starting freminal
  never activates a daemon; the first real `Notify` does, and the resulting owner
  change refreshes the capabilities. Every call is bounded at 25 seconds. After
  a timed-out call, shows fail and closes complete without calling the daemon for
  30 seconds. If either signal pump ends, every mapped instance is reported
  closed and the service becomes unavailable. While it is unavailable (after a
  failed connect or lost signals) the dispatcher tries to connect again every 30
  seconds on its own timer, with no notification needed to trigger it; a
  successful reconnect reports the daemon's capabilities (the assumed ones when
  nobody can be asked yet), so the GUI's daemon state recovers and the capabilities
  are re-broadcast to every pane.
- An instance whose pane is gone is pruned every frame, and its open legs are
  closed (the toast fades out, a desktop notification is closed through
  `CloseNotification`), so nothing outlives its pane. No reply is sent to the
  gone pane.
- An unreachable session bus makes `system` routing unsupported, and `both` and
  `system_when_unfocused` the toast alone (advertised and routed alike); a show
  that cannot be queued ends that notification's system leg.
- Requests that find a GUI cell busy are deferred to the next frame, not dropped
  (at most 256 are held); the repaint wake falls back to any live window.

### Documented differences from kitty

freminal is MIT and kitty is GPLv3, so kitty's behaviour was read for what it
does, not copied. These are the places freminal deliberately differs:

1. **`a=` edits accumulate across chunks.** kitty merges chunks by union, so a
   later chunk without `a=` can bring back a `focus` an earlier chunk removed.
   freminal applies every edit in order and resolves them once.
2. **Control payloads do not discard a pending transfer.** `p=?`, `p=close` and
   `p=alive` act at once as in kitty, but kitty also discards the window's
   pending command; freminal leaves the pending map untouched.
3. **Control stripping is wider.** Besides title and body, freminal strips
   control characters (and LF, for the names) from button labels, icon names,
   the app name, types and the sound name, because they are shown in the toast
   and sent over D-Bus. kitty leaves those alone.
4. **Pane-scoped `p=close`.** kitty's `p=close` looks across all windows; freminal
   looks only at the requesting pane's instances (and update and `p=alive` are
   scoped the same way), so one pane cannot close or see another's
   notifications.
5. **Named sounds use the freedesktop hint.** kitty plays named sounds itself
   through libcanberra; freminal has no sound library and sends `sound-name` (and
   `suppress-sound`) to the daemon.
6. **Strip, then limit.** kitty limits a title or body to 1024 characters when
   the text is committed and strips control characters later; freminal strips
   first and then limits. The limit therefore counts only characters that are
   kept, so a text with control characters keeps more printable characters than
   kitty would, and a title that strips to nothing is empty and takes the body.
   The same order applies to button labels (256 characters).

### Platform limits

macOS and Windows give a background thread no way to observe a notification, and
freminal adds no lifecycle code there. Their system leg is untracked: no
activation reports, no close tracking, no update in place, no programmatic close
and no expiry enforced by freminal, no buttons, and only the eight standard icon
names are resolved (as drawn glyph images; otherwise a transmitted icon is
shown). `p=?` omits what they cannot do: no `a`, no `c`, no `w`, no `buttons`,
no `u`, and `s=system,silent`. A `c=1` request is answered with
`p=close;untracked` at display. A display on that leg alone is not kept, so
`p=alive` does not list it; with `both` routing the toast leg keeps the
instance, and `p=alive` lists it until `p=close`, a positive `w=` deadline, the
toast closing, the instance cap or the pane going away removes it.

Delivery on those platforms runs on one long-lived thread
(`freminal-notify-deliver`) fed by a queue of 16 requests; a request that finds
the queue full is dropped with a debug log, so a flood cannot stall the GUI or
grow memory. Icon files live in a per-process directory,
`freminal-osc99-icons-<pid>` under the temp directory (mode `0700`, files
`0600`; an existing directory that is a symlink, has group or other permissions
or is not owned by the current user is refused), are deleted after 10 minutes
unused or past 64 files, and are removed at exit; the OS may therefore show no
image when it redraws an old notification. A process that is killed cannot
remove its directory, so on first use the store also removes sibling
`freminal-osc99-icons-*` directories that pass the same checks and have not been
modified for 24 hours. macOS cannot report
a delivery failure to freminal at all. Windows builds the toast directly with
`tauri-winrt-notification` (the icon is an `appLogoOverride`, attributed to the
PowerShell app id) and has no reminder scenario (it needs buttons, which this leg
cannot report), so the Windows toast has no urgency levels and `u` is not
advertised there.

On Linux/BSD, `actions` (report, focus, buttons), `body` and `sound` follow the
daemon. The toast, on every platform, plays no sounds and shows no transmitted
icon images (standard icon names show as glyphs).

---

## Pointer shapes (OSC 22)

Reference for Task 139. OSC 22 lets a terminal program choose the mouse pointer
shape over the terminal, with a stack for push and pop, a query for support and
the current shape, and separate stacks for the main and alternate screens. The
simplest form, `OSC 22 ; name ST`, is xterm's original and is the form old
programs still send.

**Baseline: kitty 0.49.2** (this section was distilled from the upstream page on
2026-11-19; the feature was added to kitty in 0.31.0, and the section was
re-checked against kitty 0.51.0, whose only OSC 22 change, #10838, fixes
animated pointers restarting and kitty's own pointer refresh on a screen switch;
freminal has no animated pointers and publishes a new snapshot, with a repaint,
on every switch, so neither applies). freminal conforms to it
(Task 139, v0.13.0). Where the spec is silent, freminal follows kitty's reference
implementation; where freminal deliberately differs from kitty, the difference is
listed under "Documented differences from kitty (OSC 22)" below.

### Envelope (OSC 22)

```text
ESC ] 22 ; <optional first char> <comma-separated list of shape names> ST
```

- `ESC ]` is `0x1B 0x5D`. `ST` is `ESC \` = `0x1B 0x5C`; BEL also terminates a
  request. A bare ESC ends it too, as for OSC 99 (Task 147.8).
- Spaces above are for clarity only and are never sent.
- The first byte of the body selects the operation only if it is `=`, `>`, `<` or
  `?`. Any other first byte (or an empty body) is a set, and the byte belongs to
  the first name.
- The rest is split on `,`. Names are not trimmed and are matched
  case-sensitively. A name that is not valid UTF-8 is an unknown name.
- `OSC 22` with no `;` at all is the same as `OSC 22 ; ST`: a set with one empty
  name.
- Examples from the spec: `OSC 22 ; pointer ST` (set), `OSC 22 ; ST` (reset to
  default), `OSC 22 ; >wait ST` (push), `OSC 22 ; < ST` (pop),
  `OSC 22 ; ?__current__ ST` (query).

### Operations

| First char  | Operation | Behaviour                                                                                                                                                                                                    |
| ----------- | --------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `=` or none | set       | Applies each name in order to the active screen's stack: the top entry is replaced (an empty stack first grows to one entry). It never pushes or clears, so entries below survive. The last valid name wins. |
| `>`         | push      | Pushes each valid, non-empty name in order; the last is the top and the current shape. Capacity is 16; a push onto a full stack evicts the bottom entry. Empty and unknown names are skipped.                |
| `<`         | pop       | Pops exactly one entry. The names are ignored. A pop of an empty stack does nothing. An empty stack means the terminal may use whatever shape it likes (freminal shows the default arrow).                   |
| `?`         | query     | Always answered; see the query items below. Never changes the stack.                                                                                                                                         |

- An **empty name in a set** stores an _unset_ entry on top: the visible shape is
  the default, `__current__` answers `0`, and the entries below survive (a later
  pop reveals them again). An empty set on a one-entry stack therefore replaces
  that entry.
- **Unknown names** are ignored one at a time. A set or push whose names are all
  unknown changes nothing.
- A set, push or pop writes nothing to the application.

### Query items

The reply is one comma-joined item per queried name, in order:

| Query item    | Reply item                                                                                       |
| ------------- | ------------------------------------------------------------------------------------------------ |
| a shape name  | `1` if the terminal accepts the name for set and push, otherwise `0`. An empty name is `0`.      |
| `__current__` | The canonical CSS name of the current shape, or `0` when the stack is empty or its top is unset. |
| `__default__` | The shape used when none is set. freminal answers `default`.                                     |
| `__grabbed__` | The shape used while the mouse is grabbed. freminal answers `default`.                           |

Examples from the spec: `OSC 22 ; ?__current__ ST` answers `OSC 22 ; 0 ST` on an
empty stack, and `OSC 22 ; ?pointer,crosshair,no-such-name,wait ST` answers
`OSC 22 ; 1,1,0,1 ST`. A query with no names (`OSC 22 ; ? ST`) is one empty name
and answers `0`.

The reply is always `OSC 22 ; list ST`: ST-terminated even when the request ended
in BEL, and 8-bit framed (`0x9D` ... `0x9C`) when S8C1T is active. It is produced
on the PTY thread in stream order, so a query before a DA1 in the same write is
answered first.

### Stacks, screens and reset

- The terminal keeps **separate stacks for the main and alternate screens**, so a
  full-screen program that is suspended leaves the shell's shape alone. An
  alternate-screen stack persists across alternate-screen switches (`?47`,
  `?1047`, `?1049`) and across sessions; only a reset empties it.
- **RIS and DECSTR both empty both stacks.** Nothing else does.
- Each stack holds 16 entries (the spec minimum and kitty's value).
- The shape that applies is the active screen's top entry, or the default for an
  empty stack or an unset top.

### Pointer shape names

Valid names are the 30 CSS cursor names: `alias`, `cell`, `copy`, `crosshair`,
`default`, `e-resize`, `ew-resize`, `grab`, `grabbing`, `help`, `move`,
`n-resize`, `ne-resize`, `nesw-resize`, `no-drop`, `not-allowed`, `ns-resize`,
`nw-resize`, `nwse-resize`, `pointer`, `progress`, `s-resize`, `se-resize`,
`sw-resize`, `text`, `vertical-text`, `w-resize`, `wait`, `zoom-in`, `zoom-out`.

freminal accepts these, plus:

- the CSS names `col-resize` and `row-resize`, as aliases of `ew-resize` and
  `ns-resize`;
- kitty's 46 legacy X11 / internal aliases, for set and push and (unlike kitty)
  for the support query:

| Canonical name | Aliases                          |
| -------------- | -------------------------------- |
| `default`      | `left_ptr`, `arrow`              |
| `text`         | `xterm`, `ibeam`, `beam`         |
| `pointer`      | `pointing_hand`, `hand2`, `hand` |
| `help`         | `question_arrow`, `whats_this`   |
| `wait`         | `clock`, `watch`                 |
| `progress`     | `half-busy`, `left_ptr_watch`    |
| `crosshair`    | `tcross`                         |
| `cell`         | `plus`, `cross`                  |
| `move`         | `fleur`, `pointer-move`          |
| `e-resize`     | `right_side`                     |
| `ne-resize`    | `top_right_corner`               |
| `nw-resize`    | `top_left_corner`                |
| `n-resize`     | `top_side`                       |
| `se-resize`    | `bottom_right_corner`            |
| `sw-resize`    | `bottom_left_corner`             |
| `s-resize`     | `bottom_side`                    |
| `w-resize`     | `left_side`                      |
| `ew-resize`    | `sb_h_double_arrow`, `split_h`   |
| `ns-resize`    | `sb_v_double_arrow`, `split_v`   |
| `nesw-resize`  | `size_bdiag`, `size-bdiag`       |
| `nwse-resize`  | `size_fdiag`, `size-fdiag`       |
| `zoom-in`      | `zoom_in`                        |
| `zoom-out`     | `zoom_out`                       |
| `alias`        | `dnd-link`                       |
| `copy`         | `dnd-copy`                       |
| `not-allowed`  | `forbidden`, `crossed_circle`    |
| `no-drop`      | `dnd-no-drop`                    |
| `grab`         | `openhand`, `hand1`              |
| `grabbing`     | `closedhand`, `dnd-none`         |

A shape set through an alias is reported by its canonical name (`__current__`
after `OSC 22 ; =left_ptr ST` answers `default`; after `>fleur` it answers
`move`). There is one lookup table and no separate character check: a name is
valid exactly when it is in the table.

### Interaction with other terminal features

- **Mouse reporting.** The feature is independent of it: the shape applies
  whether or not the application enabled mouse reporting, and freminal does not
  change the shape when it does.
- **Where the shape shows.** freminal applies the active screen's shape only when
  the pointer is over ordinary terminal content in the pane under the pointer. The
  command-block gutter, a collapsed fold placeholder and a hovered URL or OSC 8
  link take precedence and show the pointing hand (the spec lets the terminal
  override the shape for links and while dragging a selection). Nothing in freminal
  sets a different shape during a selection drag.
- **tmux passthrough.** An OSC 22 inside `DCS tmux ;` passthrough runs through the
  real parser; its reply is written unwrapped.

### Documented differences from kitty (OSC 22)

freminal is MIT and kitty is GPLv3, so kitty's behaviour was read for what it
does, not copied. These are the places freminal deliberately differs:

1. **A 64-name cap per request.** At most 64 comma-separated names (empty ones
   included) are read from one request, for every operation; the rest are
   ignored. kitty has no cap. The cap bounds the reply one query can produce, as
   the XTGETTCAP cap does. No real request comes near it.
2. **The support query answers `1` for every accepted name.** freminal accepts
   kitty's aliases for set and push, and a name that can be set is supported, so
   `?left_ptr` answers `1`. kitty accepts the aliases too but answers `0` for most
   of them (it answers `1` for `arrow`, `beam` and `hand`).
3. **`__default__` and `__grabbed__` report freminal's own value.** Both answer
   `default`: freminal shows the default arrow over terminal content when no shape
   is set, and it does not change the pointer while mouse reporting is on. kitty
   answers its own configured shapes.
4. **`col-resize` and `row-resize` are accepted.** They are CSS cursor names
   outside the spec table, kept from freminal's earlier OSC 22 support as aliases
   of `ew-resize` and `ns-resize`. A shape set through them is reported by its
   canonical name, so `__current__` still answers a spec name. kitty does not
   know them (it ignores a set and answers `0` to a query).

A query for `none`, `context-menu` or `all-scroll` answers `0`, as in kitty:
those CSS cursor names are outside the spec table and are not accepted.

### freminal current-state: pointer shapes — conformant (Task 139, v0.13.0)

- **Name table and types**
  (`freminal-common/src/buffer_states/pointer_shape.rs`):
  `PointerShape::from_name` is the one table and `css_name` gives the canonical
  name (`Display` delegates to it). `PointerShapeOp` (`Set`, `Push`, `Pop`,
  `Query`), `PointerShapeEntry` (a shape or `Unset`), `PointerShapeQuery` and
  `MAX_OSC22_NAMES` describe a parsed request; the transport variant is
  `AnsiOscType::PointerShape` (`freminal-common/src/buffer_states/osc.rs`).
- **Parser** (`freminal-terminal-emulator/src/ansi_components/osc_pointer_shape.rs`):
  works on the raw OSC body (not the token path) and emits exactly one
  `PointerShapeOp` per sequence. Ignored names are debug-logged by length only.
- **Handler** (`freminal-terminal-emulator/src/terminal_handler/osc_pointer.rs`):
  applies an op to the active screen's stack and writes the one reply of a query
  through `write_osc_response`.
- **Stack** (`freminal-terminal-emulator/src/terminal_handler/pointer_shape_stack.rs`):
  `PointerShapeStack` with kitty's set, push (evicting the bottom at
  `POINTER_SHAPE_STACK_DEPTH`, 16), pop and clear. The handler holds a
  `ScreenScoped<PointerShapeStack>`, one stack per screen.
- **Reset** (`freminal-terminal-emulator/src/terminal_handler/reset.rs`): RIS and
  DECSTR clear both stacks (the exhaustive reset table, Task 131.8).
- **Snapshot and GUI:** `TerminalSnapshot::pointer_shape` is the active screen's
  resolved shape (`Default` for an empty stack or an unset top). The GUI maps it to
  an `egui::CursorIcon` in `freminal/src/gui/terminal/widget.rs`
  (`cursor_icon_for`), only over terminal content.
- **Tests:** the unit tests next to each file above,
  `freminal-terminal-emulator/tests/osc22_pointer_shapes.rs` (end to end through
  `TerminalState` and `build_snapshot`: per-screen stacks for `?47`, `?1047` and
  `?1049`, RIS and DECSTR, tmux passthrough, reply order, S8C1T framing, and the
  16-entry and 64-name caps), `freminal-terminal-emulator/tests/reset_table.rs`,
  and three `terminal_state` fuzz seeds (`fuzz/seeds/terminal_state/osc22_*`).

---

## Underlines and SGR parity

Reference for Task 140. kitty re-purposes SGR codes that modern terminals do not
use to give text coloured and styled underlines, chiefly the curly (wavy) line
editors draw under misspellings and errors. The SGR part of the misc protocol
adds independent control of bold and faint. freminal supports both.

**Baseline: kitty 0.49.2** (this section was distilled from the upstream
underlines page and the misc-protocol SGR paragraph on 2026-11-19). freminal
conforms to it (Task 140, v0.13.0). Where the spec is silent, freminal follows
kitty's reference behaviour, read for what it does and not copied (kitty is GPLv3,
freminal is MIT). Where freminal deliberately differs, the difference is listed
under "Documented differences from kitty (underlines)" below.

### Underline SGR codes

```text
ESC [ 4:0 m   no underline
ESC [ 4:1 m   straight (single) underline
ESC [ 4:2 m   double underline
ESC [ 4:3 m   curly underline
ESC [ 4:4 m   dotted underline
ESC [ 4:5 m   dashed underline
ESC [ 4 m     straight underline (backwards compatible)
ESC [ 24 m    no underline (backwards compatible)
ESC [ 58 ... m  set the underline colour (same forms as 38 and 48)
ESC [ 59 m    reset the underline colour
```

- **`4:N`** selects the style. `N` above 5 is not an error: it is dashed (kitty
  clamps with `MIN(5, N)`). An empty subparameter (`4:`) is a single underline.
- **SGR 21 is double underline**, as in kitty, xterm, Ghostty and WezTerm. It is
  the same as `4:2`, and SGR 24 clears it. SGR 21 is not bold-off, which older
  terminals (and freminal before Task 140) used it for.
- **SGR 24** clears every underline style.
- **Underline colour.** `58` takes the same forms as `38` and `48`; `59` resets it.
  The underline colour must stay the same under reverse video when it is set, and
  follow the foreground when it is not.
- **Detection.** A program queries the terminfo database for the `Su` boolean
  capability. freminal answers `Su`, `Smulx` and `Setulc` through XTGETTCAP.

### Independent bold and faint (misc protocol, SGR part)

```text
ESC [ 22 m    bold and faint both off
ESC [ 221 m   bold off only
ESC [ 222 m   faint off only
```

The decimal `221` and `222` are kitty's; they are not in ECMA-48. Bold and faint
are separate attributes in freminal (the font weight and the `Faint` decoration),
so neither needed a storage change.

### freminal behaviour

- **`21`, `221`, `222`.** `21` is the double underline, `221` clears bold only and
  `222` clears faint only. `22` is unchanged: it clears both. DECRQSS `$q m` already
  reports a double underline as `4:2`, so SGR 21 is reported that way.
- **`4:N`.** `4:0` is none, `4:1` to `4:5` are the five styles, `N` above 5 is
  dashed (including a value too large for `usize`, which saturates), and an empty
  `4:` is single. The clamp lives in the SGR handler, not in the strict 0 to 5
  mapping `UnderlineStyle::from_sgr_param` keeps for other callers.
- **Underline colour under reverse video.** An explicit underline colour (`58`) is
  never swapped by SGR 7 or DECSCNM. A default underline follows the effective
  foreground, so it stays visible against a swapped background (Tasks 115.2,
  132.C5).
- **Underline geometry.** Every underline and the strikethrough is clamped to the
  cell box: the thickness is the font stroke thickness, at least 1 px and at most
  the cell height, and the line is positioned inside the cell. Single is one quad
  across the run. Double is two lines of that thickness separated by a gap of
  thickness + 1; when the lower line would leave the cell both move up to sit on
  the bottom edge. Curly, dotted and dashed are laid out **per cell on the cell
  grid**, so a pattern is identical whatever the text-run boundaries, and on
  DECDWL rows the pattern scales with the doubled cell. On DECDHL rows the
  decoration is laid out in the doubled box exactly as the glyph is scaled, then
  clipped to the row's own half, so it appears once, on the half where the doubled
  glyph's underline falls:
  - curly is one cosine period per cell, so adjacent cells join, with the
    amplitude reduced as needed to keep the stroke inside the cell;
  - dotted is `max(1, floor(cell_width / (2 * thickness)))` evenly spaced dots per
    cell;
  - dashed is two dashes per cell positioned so the right dash of one cell and the
    left dash of the next join into one longer dash. In a cell too narrow for two
    separate dashes (6 to 7 px wide, or under 4 px) the dashes touch or overlap and
    the cell is one solid dash; kitty's two dash writes overlap into one line in
    the same cells (and it draws one full dash under 4 px), so this matches kitty.
- **Erased cells take only the background.** Cells blanked by ED, EL, ECH, ICH,
  DCH, the DECLRMM column-confined scroll fills and the alternate-screen clear
  carry the stored background colour and nothing else (no foreground, weight,
  underline, reverse, blink or OSC 8 link), so an underline set before an erase is
  not smeared across the blanked cells. DCH fills the cells vacated at the right
  edge with that tag, as xterm and kitty do; with a default background the row
  stays sparse. Whole-row IL, DL, SU, SD and line-feed fills use default
  attributes.
- **Terminfo.** The bundled `xterm-freminal` entry (`res/freminal.ti`) lists `Su`,
  `Smulx` and `Setulc`, with exactly the strings XTGETTCAP returns (a test keeps
  the two identical). Child processes are started with `TERM=xterm-freminal` by
  default (Task 151), so programs read the entry from terminfo as well as from
  XTGETTCAP; `[shell] term` can select another `TERM`.

### Documented differences from kitty (underlines)

1. **An empty `4:;` is a single underline.** freminal's SGR tokeniser cannot tell
   `4:;...` from a trailing `4:`, and both are a single underline (the kitty rule
   for an empty subparameter). kitty gives no underline for the `4:;` form, which is
   an artefact of its parser, not specified behaviour.
2. **Double-underline lines use the font stroke thickness.** kitty draws the two
   lines as 1 px rows; freminal draws them as lines of the font's stroke thickness,
   clamped to the cell, with a gap of thickness + 1.
3. **Erase is background-only.** kitty copies the whole pen (foreground, bold,
   underline and so on) into erased cells; freminal copies only the background
   colour, as xterm and Ghostty do. A reverse-video erase does not swap the stored
   background.

Not a difference: whole-row IL, DL, SU and SD fill with default attributes, as kitty does.
freminal's own earlier documentation wrongly called them BCE-aware.

### freminal current-state: underlines and SGR parity — conformant (Task 140, v0.13.0)

- **SGR numbers** (`freminal-common/src/sgr.rs`):
  `SelectGraphicRendition::from_usize` maps `21` to
  `UnderlineWithStyle(UnderlineStyle::Double)`, `221` to `ResetBold` and `222` to
  the new `ResetFaint`; `22` stays `NormalIntensity`.
- **`4:N`** (`freminal-terminal-emulator/src/ansi_components/csi_commands/sgr.rs`):
  `handle_underline_subparam` with `MAX_UNDERLINE_STYLE_PARAM` (5).
- **Apply** (`freminal-terminal-emulator/src/terminal_handler/sgr.rs`): `apply_sgr`
  handles `ResetFaint` by removing `FontDecorations::Faint` only.
- **Erase tag** (`freminal-buffer/src/buffer/erase.rs`): `Buffer::erase_tag()`,
  used by the erase methods there, `lines.rs` (ICH, DCH), `scroll.rs` (the DECLRMM
  column fills) and `clear_alternate_screen` in `resize_and_alt.rs`. The DCH
  right-edge fill is in `Row::delete_cells_at` (`freminal-buffer/src/row.rs`).
- **Renderer** (`freminal/src/gui/renderer/decorations.rs`): `push_run_decorations`
  (out of line, so the undecorated path stays tight), `RowLayout` and
  `clip_quads_to_rows` (DECDHL rows), `clamp_to_cell`, `push_underline_quads` and
  the per-style helpers `push_double_underline`, `push_curly_underline`,
  `push_dotted_underline` and `push_dashed_underline`.
- **Terminfo** (`res/freminal.ti`, `res/terminfo.tar`,
  `freminal-terminal-emulator/build.rs`): `cargo xtask terminfo` passes `-x` to `tic`, because
  without it the user-defined capabilities `Su`, `Smulx` and `Setulc` are dropped
  with only a warning and never reach the compiled entry. `lookup_termcap`
  (`freminal-terminal-emulator/src/terminal_handler/dcs.rs`) is the XTGETTCAP side.
- **Tests:** the unit tests next to each file above;
  `freminal-terminal-emulator/tests/sgr_underline_styles.rs`;
  `freminal-buffer/tests/erase_bce_tests.rs` and
  `freminal-terminal-emulator/tests/erase_bce_end_to_end.rs` (the erase tag per
  operation and end to end); the geometry tests in `decorations.rs` (box clamps,
  run-boundary independence, DECDWL and DECDHL layout, double spacing, curly
  continuity, dash joins, dot spacing); and
  `terminfo_source_advertises_styled_underline_caps_matching_xtgettcap` in
  `dcs.rs`.
- **Benchmarks:** `instanced_bg_decorated` in `freminal/benches/render_loop_bench.rs`
  (a decoration-heavy corpus added by this task) and the erase benches
  `bench_erase_display`, `bench_erase_display_full` and `bench_erase_display_bce`.

---

## Miscellaneous protocol extensions

Reference for Task 141. The misc-protocol page groups small extensions that do not
warrant a protocol of their own. The SGR part (bold and faint) is in "Underlines and
SGR parity" above. This section covers the other three that freminal implements: the
simple save and restore of terminal modes, the mouse-leave report, and moving the
screen into the scrollback.

**Baseline: kitty master, `docs/misc-protocol.rst`, checked on 2026-12-17.** The three
sections here are word for word the same in the published page. freminal conforms to
them (Task 141, v0.13.3). Where the spec is silent, the explicit-list form of save and
restore follows xterm (xterm 414, `charproc.c` and `ctlseqs`), and the mouse-leave
report follows kitty's reference behaviour, read for what it does and not copied
(kitty is GPLv3, freminal is MIT).

### Saving and restoring modes

```text
ESC [ ? s          save every side-effect-free mode (kitty)
ESC [ ? r          restore every side-effect-free mode (kitty)
ESC [ ? Pm ; ... s save the listed DEC private modes (xterm XTSAVE)
ESC [ ? Pm ; ... r restore the listed DEC private modes (xterm XTRESTORE)
```

- **The bare form.** With no modes listed the spec saves or restores "all modes that
  have no side effects". Modes with side effects, DECOM (`?6`) and DECCOLM (`?3`), are
  not in it. freminal's set is LNM, IRM, DECARM, `?2004`, `?1004`, `?2031`, `?2048`,
  DECCKM, DECTCEM, DECAWM, the mouse tracking level (`?9`, `?1000`, `?1002`, `?1003`),
  the mouse encoding (`?1005`, `?1006`, `?1016`), DECSCNM and `?5522` (paste events,
  which kitty's list names too).
- **The list form follows xterm unchanged.** The explicit form honours the DEC
  private codes xterm's `savemodes()` handles that freminal implements: `?1` `?3` `?5`
  `?6` `?7` `?9` `?12` `?25` `?40` `?42` `?45` `?47`/`?1047`/`?1049` `?66` `?67` `?69`
  `?80` `?1000`/`?1002`/`?1003` `?1004` `?1005`/`?1006`/`?1016` `?1007` `?1036` `?1039`
  `?1045` `?1046` `?1048` `?1070` `?2004`, plus `?2031` and `?2048` from kitty's set.
  `?2` and `?8` are ignored as xterm ignores them; so are codes freminal does not
  implement and the freminal-only modes outside kitty's set (`?2026`, `?2027`,
  `?7727`). LNM, IRM and DECARM have no DEC private number, so only the bare form
  reaches them.
- **Shared values.** Codes that share one value in xterm share one saved value:
  `?9`/`?1000`/`?1002`/`?1003` hold the whole tracking level, `?1005`/`?1006`/`?1016`
  the encoding, and `?47`/`?1047`/`?1049` which screen is shown (restoring switches
  screens without clearing, as `?47` does). `?1048` saves and restores the cursor
  as DECSC and DECRC do instead of a value. `?3` is saved only while column
  switching (`?40`) is allowed.
- **One global slot.** There is one saved value per mode, shared by both screens and by
  the bare and list forms, and a later save replaces it. RIS and DECSTR remove the saved
  values of the modes in the bare set, which returns that set to its defaults as kitty's
  `do_screen_reset` does (it runs for hard and soft reset alike); that includes a bare-set
  mode a list saved, because kitty keeps one saved set. Saved values for other modes
  survive both, as in xterm, whose `ReallyReset` never touches `save_modes[]`.
- **Restoring replays the mode.** A restore sets or resets the mode as the program
  sending it would, so side effects run again: `?6` homes the cursor, `?3` resizes
  the screen, `?2048` sends a size report.
- **A mode that was never saved restores differently per form.** The list form applies
  the mode's reset value, as in xterm, whose slot starts zeroed. The bare form applies
  freminal's power-on default, as kitty's saved set starts at its defaults (`empty_modes`
  in `screen.c`: DECAWM, DECTCEM and DECARM on, everything else off) and the bare restore
  copies the whole set back. So a bare `CSI ? r` with no earlier save leaves the cursor
  visible, autowrap on and key auto-repeat on, and puts every other mode in the set off.
  The defaults are read from a freshly built terminal, not written out a second time.

### Reporting when the mouse leaves the window

```text
ESC [ < 288 ; x ; y M      no modifiers
ESC [ < 292 ; x ; y M      Shift
ESC [ < 296 ; x ; y M      Alt
ESC [ < 304 ; x ; y M      Ctrl
```

The report is an SGR-pixel (`?1016`) motion report with bit 256 set on the first number
(the spec's "bit 8", counting from zero: `1 << 8`) and the motion bit 32 set; the remaining bits carry
modifiers, as for any mouse report. Receivers are told to ignore everything else.

- **When it is sent.** To a pane whose encoding is `?1016`, whatever its mouse
  tracking mode (the spec does not require one, and kitty does not check), when the
  pointer leaves the OS window, and when the pointer moves out of the pane into another
  pane or onto chrome such as the tab bar or a split border. The pane's gutter and
  scrollbar count as the pane.
- **Where it is decided.** Leave reports follow the pointer's position over the panes
  the last frame drew, so they are sent even while a modal overlay (Settings, search) is
  open over the panes. A pane that stops being shown while hovered (a tab switch, the
  zoom of another pane, a move to another window) gets no leave report.
- **When it is not.** Not on focus loss, not while a button is held (a drag or grab owns
  the pointer), not when the pointer enters a pane, and not for any other encoding.
- **Contents.** No button bits: the report is only sent with no button held, so the first
  number is `288` plus the modifier bits (Shift 4, Alt 8, Ctrl 16). The position is the
  pane's last pointer position, written as an SGR-pixel motion report writes it. The final
  byte is `M`. The introducer follows S8C1T (a C1 CSI when S8C1T is on) and is never
  tmux-wrapped.

### Moving the screen into the scrollback

```text
ESC [ 22 J
```

- On the primary screen the whole visible screen, text and images, is pushed into the
  scrollback and the screen is left as `CSI 2 J` leaves it (blank, with the current
  background colour; the cursor does not move). It does so whatever the margins
  (DECSTBM, DECLRMM) are. The rows are pushed as a line feed at the bottom of the screen
  pushes them, so command blocks move into the scrollback with their rows and the
  scrollback limit evicts the oldest rows.
- Image placements follow ED 2's rule for the screen: a placement that reaches below the
  old screen's last row is dropped, as ED 2 drops placements that reach the screen. Only
  placements wholly on the old screen (or above it) move into the scrollback with their
  rows.
- On the alternate screen, which has no scrollback, it is exactly `CSI 2 J`.
- The GUI's scroll position is not touched.
- The multiple-cursors protocol lists 22 among the erase values that clear extra
  cursors.

### Documented differences from kitty and xterm (misc protocol)

1. **`?2004` keeps one saved value** (differs from xterm). xterm keeps a stack of saved
   bits for bracketed paste; freminal has one global slot, as for every other mode.
2. **`?5522` is in the bare set**, as in kitty (see "Clipboard (OSC 5522 and OSC 52)").

`?1048` is saved and restored only while `?1046` allows the alternate screen, as in xterm,
for XTSAVE and XTRESTORE as for `CSI ? 1048 h` and `l`.

Not covered by this section: the other sections on upstream master that are not on the
published page, namely "Requesting XDG activation tokens" (OSC 5524), "Detailed
reporting of mouse events" (`?5523`, which is saved and restored like the mouse
tracking modes), "Bidirectional text" and "Glyphs registered by programs"; the program-status protocol
(OSC 7501) and kitty's private DCS wrapper are likewise not implemented.

### freminal current-state: misc protocol — conformant (Task 141, v0.13.3)

- **Parsing** (`freminal-terminal-emulator/src/ansi_components/csi_commands/xtsave.rs`):
  `?` routes final bytes `s` and `r` (`csi_dispatch.rs`) to `TerminalOutput::SaveModes` and
  `RestoreModes`, carrying an `XtModeSelection` (`SideEffectFree`, or the listed
  `SavedModeKey`s, one per saved value, with ignored codes and duplicates dropped;
  `freminal-common/src/buffer_states/xtsave.rs`).
- **The slot** (`freminal-terminal-emulator/src/terminal_handler/saved_modes.rs`):
  `SavedModes` on `TerminalState` holds one `Mode` per key; `TerminalHandler::mode_to_save`
  reads each value from `TerminalModes`, the handler or the `Buffer`; a restore replays the
  stored `Mode` (or its DECRST value) through the handler's normal mode path.
- **`CSI 22 J`** (`csi_commands/ed.rs`, `freminal-buffer/src/buffer/erase.rs`):
  `EraseDisplayMode::ScreenToScrollback` and `Buffer::erase_display_to_scrollback`.
- **Mouse leave** (`freminal/src/gui/mouse.rs`, `freminal/src/gui/panes/pointer_hover.rs`):
  `encode_sgr_pixel_leave`; `PointerHover` records the pane under the pointer, resolved
  from the geometry the last frame published (`PublishedFrameState::pane_at`).
- **Tests:** `freminal-terminal-emulator/tests/xtsave_xtrestore.rs`,
  `tests/ed_screen_to_scrollback.rs`, the buffer tests in
  `freminal-buffer/src/buffer/erase_to_scrollback_tests.rs`, the dispatch matrix in
  `tests/csi_dispatch_matrix.rs`, and `mouse_leave_tests` in `freminal/src/gui/app_impl.rs`.
- **Benchmark:** `bench_erase_display_to_scrollback` in
  `freminal-buffer/benches/buffer_row_bench.rs`.

---

## Unscroll (`CSI Ps + T`)

Spec: <https://sw.kovidgoyal.net/kitty/unscroll/>

```text
ESC [ Ps + T
```

SD (`CSI Ps T`) with a trailing `+` intermediate. It scrolls the screen down `Ps`
lines and fills the exposed top lines from the newest lines of the scrollback
instead of leaving them blank. `Ps` missing or 0 means 1.

### How freminal handles unscroll

- On the primary screen, when the scroll region's top margin is the first row (any
  bottom margin) and no partial DECLRMM margins confine the scroll, the region scrolls
  down `Ps` lines and the new top lines are the newest scrollback lines, oldest first.
  Restored lines keep their wrap continuation and line width. If the scrollback holds
  fewer lines than requested, the remaining new lines are blank and sit above the
  restored ones.
- Everywhere else it is exactly SD: the alternate screen, an empty scrollback, a region
  whose top margin is lower, and partial DECLRMM margins.
- The cursor does not move on screen and a pending wrap is kept, as for SU and SD.
- Lines pushed off the bottom of the region are discarded.
- Selections, prompt marks and command blocks follow their text down through the
  restored lines. When the scrollback runs out, the blank-line remainder is a plain SD
  after the restore, and SD moves text without moving prompt marks and command blocks,
  so they stay on their row numbers there.
- Images follow kitty's image scroll. With a region whose bottom margin is above the last
  row, an image wholly inside the region moves down with it, the part pushed past the
  region's bottom is clipped, and the image is deleted only when nothing is left; an image
  straddling the region's edge (or the top of the screen) stays on its screen rows, unless
  its origin (its top row, whether or not a scroll has clipped it) would then lie before
  the first row the terminal has ever numbered (see the differences below), in which case
  it is removed. With a
  full-screen region every image moves with its text and nothing is clipped; one pushed
  past the bottom is kept and shows again when a later scroll brings its rows back.
- The routing is `(CsiPrefix::None, CsiIntermediate::Plus)` in `csi_dispatch.rs`; the
  buffer operation is `Buffer::unscroll_n`.

### Shared scrollback-saving rule

Unscroll can only restore what was saved, so freminal follows xterm's and kitty's rule
for saving. On the primary screen, a line feed, IND, NEL, autowrap or SU at the bottom
of a region whose top margin is the first row saves the line(s) scrolled off the top
into the scrollback, whatever the bottom margin is (an application with a status line on
the last row, region `1;N-1`, feeds the scrollback). Regions whose top margin is lower,
the alternate screen and partial DECLRMM margins discard the lines. Text-sizing (OSC 66)
blocks reaching a saved line go to the scrollback whole. Images follow kitty's image
scroll: in a region whose bottom margin is above the last row, an image wholly inside the
region is clipped at the region's top as its rows leave and deleted when nothing is left
(its text is still saved), and an image straddling the region's edge stays on its screen
rows; a full-screen scroll carries images into the scrollback on their text.

### Documented differences from kitty (unscroll)

- **Count cap.** The count is capped at the height of the region. kitty caps it at
  the larger of the screen height and the history length and loses the lines that do not
  fit the region; freminal never pulls more lines from the scrollback than the region
  holds, so none of them are lost.
- **An image whose screen rows would start before the first numbered row.** An image
  that keeps its screen rows (straddling the region's edge or the top of the screen, or
  wholly below the region) moves its origin with the rows below the region. When that
  origin would lie before the first row the terminal has ever numbered, which needs an
  origin on one of the first rows the session numbered (fewer than a screen height, since
  an unscroll restores at most the region's height; a tall image can still straddle them
  much later), the image is removed, as a reflow removes one whose origin would be before
  row 0. kitty keeps it, since its rows can be negative.

### freminal current-state: unscroll — conformant (v0.13.4)

Implemented with the difference above. Reference data: `docs/vt/sequences/csi/csi-unscroll.toml`.

---

## DECCARA and DECSACE

Spec: <https://sw.kovidgoyal.net/kitty/deccara/> (kitty 0.51.1 read for behaviour only).

```text
ESC [ Pt ; Pl ; Pb ; Pr ; Pm $ r     DECCARA
ESC [ Ps * x                         DECSACE
```

DECCARA is the VT420 "change attributes in rectangular area". kitty's page extends it
beyond the VT510's attributes: `Pm` may be any SGR, including colours, underline styles and
colon forms. Both are DEC sequences, so the VT510 manual, DEC STD 070 as quoted in xterm's
`ctlseqs`, and xterm 415 decide every tie with kitty; kitty is the source only of the
extension to every SGR.

### How freminal handles DECCARA

- **Coordinates.** `Pt;Pl;Pb;Pr` are 1-based; a missing value or 0 is the default (first row,
  first column, last row, last column). Values past the screen are clamped to it. Under DECOM
  the rows and columns are relative to the origin area and clamped to the top/bottom margins
  and, with DECLRMM, the left/right margins (xterm). After clamping, `Pt > Pb` or `Pl > Pr`
  changes nothing.
- **Extent (DECSACE).** Rectangle: rows `Pt..Pb`, columns `Pl..Pr` on each, and cells where
  nothing was drawn are first stored as default blanks, so the change shows; blanks are stored
  only up to the rectangle's right edge, on visible rows. Stream (the default): the first row
  from `Pl` to the last column, middle rows whole, the last row from column 1 to `Pr`; margins
  do not limit the wrap, and columns past the last written cell of a row are unchanged
  (DEC STD 070); written blanks, such as erased cells, count as written. Only the visible screen of the active buffer changes, never scrollback.
- **Attributes.** Every SGR that `CSI m` accepts, with the same meaning, applied in order. Absent
  `Pm`, and `CSI $ r`, mean SGR 0 (VT510; kitty agrees, xterm applies nothing). SGR 0 resets every
  SGR-controlled field and keeps an OSC 8 hyperlink (xterm and kitty agree). SGR 8 and 28 do
  nothing, as for `CSI m`.
- **Glyphs.** A wide glyph changes, head and continuation alike, exactly when its head's column
  is in the extent. A text-sizing block's row changes, all its cells alike, exactly when that
  row's leftmost block cell is in the extent. No spec covers blocks; a row outside the extent
  never changes.
- **No side effects.** The cursor, its pending-wrap state, the current rendition, text, images
  and placements are unchanged. The foreground colour of a kitty Unicode placeholder cell
  encodes an image id; DECCARA changes it like any other cell, as kitty does.
- **Parameter cap.** At most 256 values in total (rectangle and attributes, `;` and `:` counted
  alike) are read; later ones are dropped and the sequence runs with the first 256.
- **DECSACE.** `2` selects the rectangle; every other value, including 0, 1, an absent value and
  one too large to read, selects the stream. One setting for the terminal, kept across screen
  switches. RIS resets it to the stream; DECSTR keeps it (VT510 Table 5-9, xterm). Not saved by
  XTSAVE.
- **DECRQSS `* x`.** `DCS 1 $ r 0 * x ST` (stream) or `DCS 1 $ r 2 * x ST` (rectangle), in the
  VT510's encoding. The setting is stored as an enum, which cannot tell 0 from 1 (both select the
  stream), so freminal reports 0 for every value other than 2, where xterm echoes whatever value
  it was sent (for example 1 or 3).
- **DA1.** Feature 28 (rectangular editing) is not advertised: it means the whole VT420
  rectangle set (DECCRA, DECERA, DECFRA, DECSERA, DECRARA), of which freminal implements
  DECCARA and DECSACE only. kitty does not advertise it either.
- **Damage.** Row-bounded through the row epochs; only rows whose tags changed are re-flattened.
- The routes are `(CsiPrefix::None, CsiIntermediate::Dollar)` final `r` and
  `(CsiPrefix::None, CsiIntermediate::Star)` final `x` in `csi_dispatch.rs`; the buffer operation
  is `Buffer::change_attributes`.

### Documented differences (DECCARA and DECSACE)

Following xterm and the VT510, freminal differs from kitty here:

- **Stream mode.** kitty changes every cell of a stream, drawn or not; freminal leaves columns
  past the last written cell of a row unchanged (DEC STD 070).
- **Margins.** kitty ignores DECLRMM and does not clamp the rows to the bottom margin under
  DECOM; freminal clamps to all four margins under DECOM (xterm; the VT510 says DECCARA
  ignores the page margins).
- **DECSTR.** kitty resets DECSACE on DECSTR; freminal keeps it (VT510, xterm).
- **DECRQSS `* x`.** kitty reports 1 for the rectangle; freminal reports 2, the VT510's
  encoding (xterm).
- **Parameter cap.** kitty ignores a CSI with more than 256 parameters entirely; freminal reads
  the first 256 and applies them.
- **Attributes.** freminal accepts every SGR, as kitty does; the VT510 accepts only bold,
  underline, blink, inverse and their resets, and xterm adds invisible (SGR 8 and 28).
- **Multi-row stream with `Pl > Pr`.** kitty still runs it (the first row from `Pl` to the end,
  the last row up to `Pr`); freminal changes nothing (xterm `validRect`, VT510).

Known differences from xterm:

- A default corner under DECOM is the corner of the origin area (VT510: line 1, column 1); xterm
  offsets a default value through DECOM a second time.
- The cap is 256 values where xterm keeps 30, and freminal does not fold later digits into the
  last kept value as xterm's parser does.
- DECRQSS `* x` reports 0 for every value other than 2, where xterm echoes whatever value it was
  sent (for example 1 or 3).
- With no attribute (and for `CSI $ r` alone) xterm changes no attribute and only marks undrawn
  cells as drawn in rectangle mode; freminal applies SGR 0 (VT510, kitty).
- xterm's SGR 8 and 28 conceal and reveal text; they do nothing here, as for `CSI m`.
- Rectangle mode stores default blanks from the row's current end up to the rectangle's right
  edge, so blanks left of the rectangle on a short row also count as drawn; xterm marks only the
  cells inside the rectangle.
- On a double-width or double-height row the columns are storage columns, as in xterm's
  `ScrnMarkRectangle`, not the visible half-width columns.
- xterm's SGR 0 in DECCARA clears only bold, underline, blink, inverse and invisible and leaves
  colours; freminal's SGR 0 is `CSI m`'s, resetting colours too (keeping the hyperlink), as kitty.
- A stored blank that came from padding (a write after a cursor jump) counts as drawn in stream
  mode, where xterm would count it as not drawn.

### freminal current-state: DECCARA and DECSACE — conformant (v0.13.4)

Implemented with the differences above. Reference data:
`docs/vt/sequences/csi/csi-deccara.toml`, `csi-decsace.toml` and `dcs/dcs-decrqss.toml`. DECRARA
is not planned.

---

## Shell integration: click to move the cursor

Spec: the semantic-prompts proposal ("Cursor motion from mouse clicks") and the "Notes for
shell developers" of kitty's shell-integration documentation (kitty 0.51.1 read for behaviour
only). Reference data: `docs/vt/sequences/osc/osc-133-a.toml` and `osc-133-n.toml`.

A shell asks for a click on the OSC 133 `A` or `N` marker that starts its prompt:

- `cl=<value>` (proposal): freminal sends cursor keys. Every non-empty value is treated as
  `line`, which the proposal allows.
- `click_events=1|2` (kitty): freminal sends one SGR press, `CSI < 0 ; col ; row M`
  (1-based), through `Introducer::Csi`. `1` gives the screen row, `2` the row relative to the
  top line of the prompt. Sent whatever the pane's mouse encoding. Any other value is ignored.
- `freminal_move_keys=1` (freminal-private, not kitty's): with `cl=`, on a marker from freminal's
  own integration only, freminal sends `CSI 64976 u` (left) and `CSI 64977 u` (right) instead of
  arrows. The pair is a private contract with freminal's own scripts, which bind it to move-only
  cursor actions so a click never runs the user's own Left/Right bindings (an autosuggestion
  accept, for example). U+FDD0 and U+FDD1 are Unicode noncharacters, so no layout or freminal key
  encoding produces them. Sent as raw 7-bit `CSI` whatever DECCKM, the kitty flags or S8C1T say,
  because the scripts bind those exact bytes. Ignored with `click_events` and on a foreign marker;
  asks for nothing on its own.
- Both present: `click_events` wins. Neither: the prompt is not clickable. Each `A` or `N`
  replaces the previous request (`k=r` leaves it alone), and `C`, `D` and RIS clear it.

The click is a left press and release on one cell with no modifier, not part of a double or
triple click and not the click that dismisses a selection. It needs the primary screen at the
live bottom, a running active pane with the cursor shown and mouse reporting off, and not
within 1.5 double-click intervals of the window gaining focus (kitty's tie-breaker). Keys act
only on the cursor's logical line, held between the `B` position and the end of the input. With
presses they count one per glyph (a wide character or cluster once). Under
`freminal_move_keys=1` that is exact, because the private keys move by one glyph in freminal's
scripts; with arrows it is an approximation, because a third-party shell's unit is unknown. They are unmodified Left or Right presses in the pane's own encoding
(DECCKM, kitty keyboard flags, S8C1T), except under `freminal_move_keys=1` (above), sent as
one input event to that pane only. Setting `[shell_integration] click_to_move_cursor = false`
disables the whole feature; the default is `true`.

### Documented differences from kitty (shell integration)

- **Unflagged prompts.** kitty moves the cursor for every marked prompt. freminal does it only
  for a prompt whose `A` or `N` asks, so a REPL that uses OSC 133 and binds arrows to history
  is never sent keys it did not invite. freminal's own scripts ask: `click_events=1` in fish 4.1
  and later, `cl=line;freminal_move_keys=1` in bash, zsh and fish 3.1 to 4.0.x, and plain
  `cl=line` (arrows) in older fish.
- **`cl=` is always `line`.** `m`, `v`, `w` and up/down keys are not implemented; a click on
  another logical line sends nothing.
- **`move-keys=` is ignored.** Its value cannot hold the control bytes the keys need.
- **`special_key=1` is ignored.** It needs kitty's own key binding in the shell. freminal's
  answer to the same problem (a click that must not run the user's key bindings) is its own
  `freminal_move_keys=1`, which is not kitty's option and is honoured only for freminal's scripts.
- **Third-party prompts keep arrow keys.** A prompt from another tool that asks with `cl=` gets
  ordinary arrows, as the proposal says, so an arrow-key binding such as accepting an
  autosuggestion can run on a click there. A zsh child that inherits an exported `PROMPT`
  without freminal's script (rare) sends the private keys with nothing bound to them and types
  stray characters on a click; bash does not have this problem.
- **Arrow keys count one per glyph.** A third-party prompt's arrows move over a unit freminal
  cannot know, so a click on text with a combining mark may land one position off there.
- **Combining marks in zsh.** Without `setopt COMBINING_CHARS`, zsh draws a combining mark as
  `<0301>`-style markup rather than combining it, so the line is wider on screen than freminal's
  grid shows and a click after one lands too far right. zsh also moves by code point then, so
  the keys land inside the accent.
- **ZWJ sequences in bash and zsh.** With `setopt COMBINING_CHARS` zsh, and bash, move a man, a
  zero width joiner and a woman in two keys (the man with the joiner, then the woman), where
  freminal counts one glyph, so a click after such a sequence lands one key off. A combining mark
  is one key in both. fish's script steps by `\X`, so it moves the whole sequence in one key.
- **A click over an autosuggestion.** The suggestion is part of the line freminal sees, so the
  click moves the cursor to the end of the input; it does not accept the suggestion, and the
  shell may beep.
- **No bell suppression.** kitty ignores bells for a second after sending keys. freminal
  clamps to the input instead, but the clamp cannot see a right prompt (zsh `RPROMPT`), so a
  click between the input and a right prompt can send extra Right keys and the shell may beep.
- **Stale cursor.** The key count is worked out from the cursor position freminal last saw, so
  a second click before the shell has redrawn (a slow ssh link) can land off by the first move.
  kitty has the same limitation.
- **`click_events=2` above the newest prompt.** A click above the newest prompt marker (for
  example on the primary prompt's rows while a secondary `k=s` prompt is showing) is not
  reported; kitty reports it relative to the primary prompt.
- **Setting.** `click_to_move_cursor` has no kitty equivalent (kitty removes the mouse mapping).

### freminal current-state: shell integration click — conformant (v0.13.4)

Implemented with the differences above.

## Graphics protocol completion

Reference for the kitty terminal graphics protocol, refreshed against kitty
**0.51.0** (the graphics page as of the master branch after that release).
freminal implements every action and key of the protocol and is conformant:
replies, ids, transmission and its limits, indexed colour, feature queries,
usage hints, animation, frame deletion, host media (files and shared memory),
the window-size reports a client uses to size images, and the placement model
(placements independent of text, z layers, per-placement size, the cursor rule,
relative placements, Unicode placeholders and the delete family). Where it
deliberately differs from kitty the difference is listed, with its reason, under
"Documented differences from kitty (graphics)" below.

kitty 0.50.0 changed the protocol: the indexed formats `f=8` and `f=16`, the `e`
key for feature queries, and shared-memory names without a leading `/`. kitty
0.51.0 changed no graphics semantics. All of them are implemented.

### Envelope (graphics)

```text
ESC _ G <control-data> ; <base64-payload> ESC \
```

`ESC _` (APC) is `0x1B 0x5F`. Control data is comma-separated `key=value` pairs
(at most 64 items); an unknown key is ignored, and a malformed pair (no `=`, an
empty value, a value that is not a number or a known letter, bad base64) drops
the whole command with no reply. On chunked transfers (`m=1`), only the first
escape carries the full control set; subsequent chunks carry only `m` (and
optionally `q`), plus `a=f` for animation frames.

A bare ESC inside the APC (one not followed by `\`) ends it as if ST had
arrived: the control data and payload received so far are dispatched, and the ESC
starts a new escape sequence. kitty keeps the ESC in the body. The chunk
assembler grows under the 400 MiB total cap and never reserves capacity past it
or from a sender-supplied size, so a doubling `Vec` cannot transiently take about
twice the cap.

An APC over 1 MiB is dropped by the parser. When it was a kitty graphics
sequence the handler is told, with no payload, so a chunked transfer it was part
of does not go on assembling an image around a hole: the transfer is abandoned
with one `EFBIG` (under the ids and the `q` of its first chunk), and the rest of
its chunks are swallowed. The same applies to a chunk wrapped in `DCS tmux;`
that is dropped for size or for nesting deeper than four levels, wherever the
kitty APC starts inside the wrapped payload (7-bit `ESC _ G`, or the 8-bit
`0x9F G` when S8C1T is in force and VT52 mode is not).

### Control key table — meaning depends on the action

**This is the single most important table for the protocol.** Several key letters
mean completely different things depending on `a=`. Getting this wrong is the
main correctness hazard.

Action and global:

| Key | Values            | Default | Meaning                                                                                               |
| --- | ----------------- | ------- | ----------------------------------------------------------------------------------------------------- |
| `a` | `t T q p d f a c` | `t`     | Action: transmit / transmit+display / query / put / delete / frame / animate / compose.               |
| `q` | `0 1 2`           | `0`     | Suppress responses: `1` suppress OK, `2` suppress all.                                                |
| `e` | action letter     | none    | Feature query (`a=q` only): the action whose supported keys to report. Ignored on every other action. |

Transmission (used by `a=t`, `a=T`, `a=q`, `a=f`):

| Key | Values           | Default | Meaning                                                                       |
| --- | ---------------- | ------- | ----------------------------------------------------------------------------- |
| `f` | `8 16 24 32 100` | `32`    | Pixel format: indexed / indexed+alpha / RGB / RGBA / PNG.                     |
| `t` | `d f t s`        | `d`     | Medium: direct / file / temp-file / shared-memory.                            |
| `s` | u32              | `0`     | Image width (pixels). Required for raw and indexed formats.                   |
| `v` | u32              | `0`     | Image height (pixels). Required for raw and indexed formats.                  |
| `S` | u32              | `0`     | Bytes to read from a file or shared-memory object; the PNG size under `o=z`.  |
| `O` | u32              | `0`     | Byte offset to read from a file or shared-memory object.                      |
| `i` | u32              | `0`     | Image id.                                                                     |
| `I` | u32              | `0`     | Image number.                                                                 |
| `p` | u32              | `0`     | Placement id.                                                                 |
| `o` | `z`              | none    | Compression: `z` = RFC 1950 zlib (applied before base64).                     |
| `m` | `0 1`            | `0`     | More chunks follow.                                                           |
| `N` | bitmask          | `0`     | Usage hint, given when image or frame data is transmitted; bit 0 = transient. |

Display (used by `a=p`, `a=T`):

| Key | Values | Default | Meaning                                                           |
| --- | ------ | ------- | ----------------------------------------------------------------- |
| `x` | u32    | `0`     | Source-crop left edge (px) of the region of the image to display. |
| `y` | u32    | `0`     | Source-crop top edge (px).                                        |
| `w` | u32    | `0`     | Source-crop width (px); `0` = full width.                         |
| `h` | u32    | `0`     | Source-crop height (px); `0` = full height.                       |
| `X` | u32    | `0`     | x-offset within the first cell to start drawing.                  |
| `Y` | u32    | `0`     | y-offset within the first cell.                                   |
| `c` | u32    | `0`     | Columns to display over.                                          |
| `r` | u32    | `0`     | Rows to display over.                                             |
| `C` | u32    | `0`     | Cursor policy: `0` move after image, `1` do not move.             |
| `U` | u32    | `0`     | `1` = create a virtual placement for a unicode placeholder.       |
| `z` | i32    | `0`     | z-index (stacking order).                                         |
| `P` | u32    | `0`     | Parent image id (relative placement).                             |
| `Q` | u32    | `0`     | Parent placement id (relative placement).                         |
| `H` | i32    | `0`     | Horizontal cell offset from parent (relative placement).          |
| `V` | i32    | `0`     | Vertical cell offset from parent (relative placement).            |

Animation frame load (`a=f`) — reused letters with new meaning:

| Key     | Meaning under `a=f`                                                                                               |
| ------- | ----------------------------------------------------------------------------------------------------------------- |
| `x` `y` | Destination origin (px) within the frame where the transmitted rect is written.                                   |
| `s` `v` | Width/height of the transmitted rectangle (transmit-group meaning).                                               |
| `c`     | 1-based frame number whose data is the base canvas (`c=1` = root). Default: black/transparent.                    |
| `r`     | 1-based frame number to **edit** (the canvas is that frame itself). Default: create a new frame.                  |
| `z`     | Gap-to-next-frame (ms). `0` ignored (a new frame then gets 40 ms), negative = gapless. The root frame has no gap. |
| `X`     | Compose mode: default alpha-blend, `1` = overwrite.                                                               |
| `Y`     | Background color as 32-bit RGBA integer for unspecified pixels. Default `0`.                                      |

Animation control (`a=a`) — reused letters with new meaning:

| Key | Meaning under `a=a`                                                                     |
| --- | --------------------------------------------------------------------------------------- |
| `s` | `1` stop, `2` run in loading mode (wait for frames at end), `3` run normally (loop).    |
| `r` | 1-based frame number being affected (gap target).                                       |
| `z` | Gap (ms) for the frame named by `r`. `0` ignored, negative = gapless.                   |
| `c` | 1-based frame number to make the current frame (client-driven step).                    |
| `v` | Loop count: `0` ignored, `1` = infinite (default), `N>=2` = play `N-1` loops then stop. |

Animation compose (`a=c`) — reused letters with new meaning:

| Key     | Meaning under `a=c`                                                     |
| ------- | ----------------------------------------------------------------------- |
| `r`     | 1-based **source** frame number (overlaid data).                        |
| `c`     | 1-based **destination** frame number (edited).                          |
| `x` `y` | Top-left (px) of the **destination** rectangle.                         |
| `X` `Y` | Top-left (px) of the **source** rectangle.                              |
| `w` `h` | Rectangle size (px), same for source and destination; `0` = full image. |
| `C`     | Compose mode: default alpha-blend, `1` = overwrite.                     |

Delete (`a=d`): the `d=` target selector, table below.

### Image ids and numbers

- A client image id (`i=`) is `1..=4294967295`; a larger value is a malformed
  command and is dropped. `0` means "not given" for `i`, `I` and `p`.
- The id is the key the image is stored under. Images freminal creates for itself
  (sixel, iTerm2, and a kitty transmit that sends neither `i` nor `I`) take ids
  from a separate counter that starts above the client range (`2^32`), so a client
  `i=` can never replace or collide with one of them.
- `I=` (image number) with no `i`: the image is stored under the smallest positive
  id not in use in that screen's store (freed ids are reused), and the reply
  carries that id as `i=` next to the `I=` the client sent. A transmit by number
  always creates a new image, even if another has the same number; every later
  command that names the number acts on the newest image with it.
- `i` and `I` together is an error on every action, `a=d` and a continuation
  chunk included: `EINVAL` echoing `i`, `I` and `p`, checked before anything else.
- Re-transmitting an existing id (`a=t`, `a=T`; never `a=q`) first deletes the
  existing image with its placements, frames and animation state, before the new
  data is validated. A re-transmit that then fails leaves the id gone. The new
  data is not displayed until a placement is created.
- The primary and alternate screens each have their own image store, so one
  client id can exist on both. The GUI keys its texture cache, animation clocks
  and pixel pointers by (screen, image id), so a screen switch between two
  animated images that share an id keeps each one's own frame and loop count.

### Animation semantics

- `a=f` (frame transfer): pastes a (possibly partial, `x/y/s/v`) rectangle onto a
  canvas that is either a background color (`Y=`), a previous frame (`c=`), or an
  edited existing frame (`r=`), using alpha-blend or overwrite (`X=`). Chunkable
  like image transmit; every chunk, not just the first, carries `a=f` (a chunk
  that repeats the transfer's action, or carries no action at all, continues it).
- A new frame (no `r`) is based on frame `c` if given, else on a `Y` canvas, else
  on transparent black. Its gap is `z` milliseconds; `0` or absent gives 40 ms;
  negative makes it gapless (stored as 0).
- An edit (`r=N`) uses frame N itself, fully composed, as the canvas; `c` and `Y`
  are not used. The edited frame becomes a standalone full frame. `r=1` edits the
  root. An `r` past the frame count plus one is clamped and creates a new frame.
  On an edit or on `a=a`, `z=0` leaves the gap unchanged.
- `a=a` (control): `I=` resolves to the newest image with that number, as for
  `a=f`. One command applies, in order, the gap (`r` with `z`), the current frame
  (`c`), the run state (`s`) and the loop count (`v`). `c=N` is a one-shot seek,
  applied only when N is in range and differs from the current frame; a running
  animation continues from N after N's gap, a stopped one stays on N. Any
  non-zero `s` resets the loop counter, so `s=1` stops and resets loops without
  moving the frame. A bad `r`, `c` or `s` is ignored silently. `a=a` is never
  acknowledged on success. "Loop N times then stop" is `v=N+1`.
- Playback is terminal-driven on the GUI side. The root frame has no gap until
  `a=a,r=1,z=...` gives it one, so in a running animation it is gapless and
  skipped. Gapless frames are skipped (they stay reachable through `a=a,c=`),
  and playback advances one gapful frame per tick with no catch-up, as kitty's
  animation scan does. After a seek onto a gapless frame of a running animation,
  the next tick advances past it at once.
- `a=c` (compose): copies a pixel rectangle from source frame (`r=`, offset
  `X/Y`) onto destination frame (`c=`, offset `x/y`), size `w/h`, blend `C`.
  Errors: `ENOENT` (frame or image missing, `0` counts as missing), `EINVAL` (out
  of bounds, or same-frame overlapping rects), `ENOSPC` (the composition would
  grow the frame pool past its budget).
- Frame storage: frames 2..N of every image in a store share one pool of five
  times the base quota (1600 MiB). An `a=f` that would add a frame, or an `a=c`
  that would grow the stored frame data, past the pool answers `ENOSPC` and
  stores nothing; other images are never evicted to make room for frame data. An
  edit that does not grow the pool is always admitted.
- Indexed images (`f=8`, `f=16`) do not animate: `a=f` onto one, or with indexed
  data, is `EINVAL`, and so is `a=c` on one (after the `ENOENT` check).

### Unicode placeholders

- Placeholder codepoint: **U+10EEEE** (UTF-8 `F4 8E BB AE`).
- Create a virtual placement first: `ESC _ G a=p,U=1,i=<id>,c=<cols>,r=<rows> ESC \`
  (or fold into `a=T`). The image should have been transmitted quietly (`q=2`).
- Image id lower bits ride in the **foreground color** (8-bit in 256-color, 24-bit
  in truecolor); the **most-significant byte** rides in an optional 3rd diacritic.
- Placement id rides in the **underline color** (0 = any virtual placement).
- Cell position: 1st diacritic = row (0-based), 2nd diacritic = column (0-based).
  `U+0305`→0, `U+030D`→1, `U+030E`→2, ... per `rowcolumn-diacritics.txt`.
- Missing diacritics inherit left-to-right from the placeholder cell to the left
  (same fg+underline color) per the 3 inheritance rules.
- Virtual placements are only deletable via `d=` in `{i, I, r, R, n, N}`;
  positional deletes never touch them.

As built (pure resolver in `freminal-common/src/buffer_states/unicode_placeholder.rs`,
297-entry diacritic table):

- **Placeholders are text.** A U+10EEEE cell keeps its whole cluster (the
  character plus its marks) and its SGR colours like any other text, wrapping
  like it and taking a late diacritic that arrives in a later read. The handler
  does not stamp anything. The image a cell shows is resolved when its row is
  flattened, from the row's own cells and the virtual placements, so deleting or
  re-transmitting an image leaves the text and a new virtual placement shows it
  again. No glyph is drawn for U+10EEEE (the cell shapes as a space of its width,
  background kept).
- **Ids.** The foreground colour names the image id and the underline colour the
  placement id: SGR 30-37 and 90-97 name 0-15, `38;5;N` names `N`, a true
  colour its 24 bits, any other colour (including the default) 0. The third mark
  supplies the most significant byte: its table index (U+0305 is 0, U+030D is 1,
  U+030E is 2) becomes bits 24 to 31 of the id.
- **Marks.** Row, column and id byte come from the marks by position. A mark
  outside the table leaves only its own slot unknown and later marks keep their
  positions; marks after the third are ignored.
- **Inheritance** reads only the cell immediately to the left on the same row
  and needs the same foreground and underline colours. The spec's three rules
  apply (nothing known: same row, next column; row only; row and column); for
  any other shape each unknown slot continues on its own from the left cell, and
  a value neither given nor inherited is 0. Nothing is inherited across CR, LF,
  CUP or any other cursor move, because the left neighbour is a cell, not
  remembered state.
- **Which virtual placement.** A non-zero placement id matches exactly that
  virtual placement, with no fallback to id 0. Placement id 0 takes the image's
  newest virtual placement. No match (no virtual placement, or no image) draws
  nothing.
- **Drawing.** The whole image is scaled uniformly to fit the virtual
  placement's columns by rows and centred on the other axis (contain fit); each
  run of placeholders shows its slice of that rectangle. A virtual placement
  without `c` or `r` takes each missing axis from the image's pixel size divided
  by the cell size, rounded up, independently, and its crop and `X`/`Y` are
  ignored. Placeholder images always draw in the below-text layer (as `z=-1`),
  whatever `z` the virtual placement carries.
- **Deletion.** Only `d=` targets `i`, `I`, `r`, `R`, `n` and `N` touch virtual
  placements; positional and `z` deletes never do, and no `d=` target removes
  placeholder text.

### Relative placements

Relative placements are part of the **graphics protocol proper**, transmitted in
the same `ESC _ G ... ESC \` APC envelope with `a=p` — they are _not_ a separate
CSI extension. `P`/`Q`/`H`/`V` are typed fields on `KittyControlData` and are
handled by a dedicated relative-placement path. A child is stored with an anchor
naming its parent (a placement, or a virtual placement) and an `H`/`V` offset in
cells, and its position is resolved from the parent's every time a snapshot is
built, so it follows the parent when the parent moves (scroll, reflow, a re-put
under the same ids). The cursor never moves for a relative placement.

```text
ESC _ G a=p,i=<id>,p=<placement>,P=<parent_img>,Q=<parent_placement> ESC \
```

- `P=`/`Q=` name the parent image/placement; `H=`/`V=` offset in cells (positive =
  right/down, origin = parent top-left).
- Lifetime is tied to the parent: parent deleted ⇒ child deleted; a parent plus
  its relatives form a group. Chains are allowed; implementations must support
  depth ≥ 8.
- The cursor must **not** move after a relative placement, regardless of `C`.
- A virtual placement may be a parent, but cannot itself be made relative
  (`EINVAL`). A virtual parent's position is the min x / min y of its placeholder
  cells.
- Errors: `ENOPARENT` (missing parent), `ECYCLE` (would form a cycle),
  `ETOODEEP` (chain exceeds max depth).

As built:

- **Check order.** `EINVAL` for `U=1` together with `P`; `ENOENT` for a child
  image that is not stored; `ENOPARENT` (the parent image is not stored or has no
  placement, or `Q` names none); `EINVAL` when the parent is the placement itself;
  `ECYCLE`; `ETOODEEP`. A self-parent naming a placement that does not exist yet
  is therefore `ENOPARENT`. `a=T` does not report a placement failure.
- **Depth.** A root plus eight relative links is accepted and the ninth link is
  `ETOODEEP`. A virtual parent ends a chain and adds no link. The depth of a
  re-put named placement counts the links below it as well: the new parent's
  links, plus one, plus the height of its own subtree, so a re-put that would
  leave any descendant on a ninth link is `ETOODEEP` and changes nothing (see
  "Documented differences from kitty (graphics)").
- **Which parent placement.** `Q` non-zero names that placement (a real one,
  else a virtual one). `Q` absent or 0 takes the parent image's oldest placement,
  real or virtual. The child is tied to that one placement, not to the image or
  to the `(P, Q)` name: a virtual parent is the virtual placement itself, so a
  later virtual placement created under the same name is a different parent.
- **A virtual parent's position** is the minimum row and minimum column over the
  placeholder runs, in the snapshot's window, that show that virtual placement. A
  placeholder with no placement id shows the image's newest virtual placement, so
  a child of an older virtual placement that has no name is positioned only while
  it is the newest, and draws nothing otherwise.
- **Identity.** Re-putting the same non-zero `(i, p)` replaces the placement and
  keeps its identity, so its children keep following it and a re-put child leaves
  no stale copy. The same holds for a virtual placement re-registered under the
  same non-zero `(i, p)`. A parent deleted and created again does not re-adopt
  children, whether the parent is real or virtual.
- **Lifetime.** Removing a parent for any reason (a delete, eviction over the
  cap, a re-transmit of its image) removes its children, transitively, and a
  virtual parent is a parent in every one of those cases. An image whose last
  placement went with a cascade is freed even by a lowercase delete, for a child
  of a virtual placement as for a child of a real one. So is it by every other
  removal that takes a parent: row eviction, scrolls that push it out, a reflow
  that loses its origin, the sixel and iTerm2 whole deletes, cap eviction, ED 2
  and ED 3. The replies are the same as without a cascade: a delete sends none.
- **Position for deletes.** A child is judged by its resolved position (see the
  differences list). A delete, and ED 2, position a child of a virtual placement
  from the placeholders on the live screen, the rows a delete's cell coordinates
  name; drawing positions it from the window being viewed. The two coincide
  whenever the view is not scrolled back.

### Delete targets (`d=`)

Lowercase = delete placements only (keep image data); uppercase = also free image
data (if not referenced in scrollback). `x/y` are cursor-style 1-based cells. A
delete never sends a reply (apart from the both-ids `EINVAL`).

| `d=`    | Deletes                                                    |
| ------- | ---------------------------------------------------------- |
| `a` `A` | All placements visible on screen.                          |
| `i` `I` | Images with id `i=` (optionally placement `p=`).           |
| `n` `N` | Newest image with number `I=` (optionally placement `p=`). |
| `c` `C` | Placements intersecting the cursor cell.                   |
| `f` `F` | Animation frame `r` (see below).                           |
| `p` `P` | Placements intersecting cell `x=`,`y=`.                    |
| `q` `Q` | Placements intersecting cell `x=`,`y=` with z-index `z=`.  |
| `r` `R` | Images with id in `[x, y]` (added kitty 0.33.0).           |
| `x` `X` | Placements intersecting column `x=`.                       |
| `y` `Y` | Placements intersecting row `y=`.                          |
| `z` `Z` | Placements with z-index `z=`.                              |

When all placements for an image are gone and the uppercase form was used, the
image is deleted. Under quota pressure, images without placements are evicted
first. A delete received mid-chunked-upload aborts the partial upload.

As built, every target decides on the placement store by geometry or identity,
never through cells, so a placement is found whether or not text was written
over it:

- `a` `A`: every non-virtual placement that is not wholly in the scrollback (its
  last row is at or below the window's first row). A child it cannot position,
  one whose virtual parent has no placeholder on the live screen, is skipped:
  the target deletes what is visible on screen, and a child with no position is
  not visible. ED 2 treats the same child the other way round (see "Text and
  erases"), because it removes everything that is not wholly in the scrollback.
  The same holds for the other geometric targets, which select only what they
  can place at the cell, column, row or z-index they name.
- `c` `p` `q` `x` `y`: the non-virtual placements whose rectangle (after any
  clip) contains the cursor cell, the cell `x`,`y`, that cell with z-index `z`,
  the column `x`, or the row `y`. `x=1,y=1` is the top-left cell of the unscrolled
  window. `z` `Z`: the non-virtual placements with that z-index. These never
  touch virtual placements. A child of a virtual placement is positioned from
  that placement's placeholders on the live screen (the visible window at no
  scroll offset, where these coordinates point), so a child whose parent has no
  placeholder there is not selected; drawing uses the window being viewed, and
  the two coincide when the view is not scrolled back.
- `i` `I` and `n` `N`: with a non-zero `p`, only that placement (real or
  virtual); without it, every placement of the image, virtual ones included. `n`
  and `N` act on the newest image that still exists with number `I`. `r` `R`:
  every placement, virtual included, of every image whose id is in `[x, y]`.
- Removing a placement, real or virtual, removes its relative children,
  transitively.
- **Image data.** Only an image left with no placement at all (real or virtual,
  scrollback included) can be freed. The uppercase forms free every such image.
  The lowercase forms free only an image the client cannot name (its id came from
  the terminal's own counter) and an image whose last placement went through a
  cascade. `i` `I` `n` `N` `r` `R` without `p` on an image that already has no
  placement free it in the uppercase form. The delete targets apply to sixel and
  iTerm2 placements as well as kitty ones.

`d=f` / `d=F` need `i` or `I` and an existing image; otherwise nothing happens.
The target is frame `r`, clamped to the last frame; an absent or zero `r` is
frame 1 (the root). Deleting the root promotes frame 2, which keeps its own gap.
Later frames renumber down by one; placements are untouched. The displayed
frame follows the same rule (shifted down if it came after the deleted frame,
clamped to the last frame, redisplayed if it was the deleted one), including
when several deletions arrive between two animation ticks: the last eight are
remembered, and a clock further behind than that resets to frame 1 (a seek
issued after the newest deletion still applies). The run mode and loop count
survive. With only the root frame left, `d=F` deletes the whole image and its
placements (as `d=I`) and `d=f` does nothing.

### Transmission media (`t=`)

| `t=` | Medium                                                                                                                                                                                                                                                                                                                                      |
| ---- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `d`  | Direct: data in the escape payload.                                                                                                                                                                                                                                                                                                         |
| `f`  | Regular file. `S=` bytes are read from offset `O=`; `S=0` or absent reads to the end of the file. Hardened as described below.                                                                                                                                                                                                              |
| `t`  | Temp file: as `f`, then deleted only if the canonical path is inside a temp directory (`temp_dir()`, `/tmp`, `/dev/shm`) and contains `tty-graphics-protocol`.                                                                                                                                                                              |
| `s`  | Shared-memory object; read `S` bytes at offset `O` (the whole object from `O` if `S` is absent or `0`). POSIX: `shm_open`, positioned reads, then `shm_unlink` and close. Windows: `OpenFileMappingW`/`MapViewOfFile`, then unmap and close (no unlink; a non-zero `S=` is required). The payload is the object name; both are implemented. |

Host media (`t=f`, `t=t`, `t=s`) follow `[security] allow_kitty_file_transfer`:
`"ask"` (the default), `"allow"` or `"deny"`; the older `true` and `false` mean
`"allow"` and `"deny"`. Until a read is allowed, nothing is read, unlinked or
deleted, and every refusal answers the uniform `EBADF` reply below, so a client
cannot tell "refused" from "unreadable".

Under `"ask"` (differs from kitty, which reads host media without asking):

- A transmit, transmit-and-display, put or animation frame that names a host
  medium is kept, whole (a chunked one at its final chunk), and the user is asked
  through the shared consent prompt, which shows the tab, the pane and the path
  or name as the program's claim (a claim over 256 bytes is shown as `…`, its
  last 200 bytes and its length, with a warning line when it has a `..`
  component). The pane's later output is held until the
  answer, so the command runs at its stream position and cursor, and replies to
  later queries (DA1 included) stay in order. Keys still reach the program.
- **Allow** runs that command only. **Allow for this pane** runs it and grants
  every later host medium from the pane until it closes. **Deny** refuses it and
  every later one from the pane, without a prompt, until it closes. Grant and
  denial survive RIS and DECSTR; a change of the policy clears both and settles a
  waiting command by the new policy.
- An unanswered request is refused after 30 seconds (that request only), and its
  prompt is withdrawn. A request nobody could be asked about (consent registry,
  report budget or prompt queue full) is refused at once. Both answer `EBADF`,
  never `EBUSY`. A path or name longer than 4096 bytes is refused without a
  prompt, and so is one too long to show once its control characters are
  escaped (the user would not see where it ends), and one that is not text.
  When the program ends, a waiting request is dropped without a reply.
- A query (`a=q`) of a host medium is never asked about: without a grant it is
  refused at once, with a grant it reads as under `"allow"`.
- The first refusal in a pane that is not a query (under `"deny"` or `"ask"`)
  shows one freminal toast for the pane's lifetime, even under `q=2`, routed by
  `[notifications] routing_kitty_file_images`.

Reads from a file or shared-memory object:

- `S=`/`O=` select the range, and `S=0` means the same as no `S=`: read to the
  end, for a shared-memory object as for a file (Windows cannot know an object's
  length, so there a non-zero `S=` is required and `S=0` fails like a missing
  one). Raw and indexed formats read at most the size the pixel data implies
  (width × height × bytes per pixel; a longer file or shared-memory object is
  read only that far, not refused); a short
  read, an explicit `S=` the object cannot supply, or an offset at or past the
  end of the file fails. Reads never exceed 400 MiB, and nothing is allocated
  from `S=` before the bytes are confirmed to exist. Under `o=z` the file read is
  bounded by `S=` and the cap only, because a compressed stream is not bounded
  by the pixel count.
- Shared-memory names are accepted with or without a leading `/` and with an
  interior `/` (the macOS sandbox form `app-group-id/name`), and are passed
  unmodified to `shm_open()` and `shm_unlink()`. Refused: an empty name, a NUL
  byte, a `..` path component, and a name longer than the platform limit (255
  bytes after an optional leading `/` on Linux and other POSIX systems, 31 on
  macOS, 260 on Windows). The object is read with positioned reads, never `mmap`,
  so a truncated object cannot raise SIGBUS, and is unlinked afterwards (whatever
  the read's outcome) only if its owner is the terminal's effective uid.
- The open never blocks and only a genuine shared-memory object is read. Where
  `shm_open` opens a path in a world-writable directory (Linux glibc and musl,
  NetBSD, DragonFly BSD) it is called with `O_NONBLOCK`, and the opened
  descriptor must be a regular file (`fstat`); a FIFO, directory or device
  planted under the name gets the uniform `EBADF` reply and is neither read nor
  unlinked. macOS and FreeBSD keep names in a kernel table, so no FIFO can be
  found there: FreeBSD rejects `O_NONBLOCK` and is opened as before (its objects
  report as regular files), and macOS is unchanged (XNU's `fstat` reports no file
  type for a shared-memory object).
- **OpenBSD refuses `t=s`.** Its libc `shm_open` opens the predictable path
  `/tmp/<sha256 of the name>.shm`, which another program can pre-create as a
  FIFO, and rejects `O_NONBLOCK`, so the open could block forever. Every `t=s`
  transmission there gets the uniform `EBADF` reply without anything being
  opened, and a feature query never reports `t=s`.

Security (upstream spec): refuse device/socket/special files; may refuse
`/proc`, `/sys`, `/dev`. freminal: the path must be absolute UTF-8; it is
canonicalised and refused under `/proc`, `/sys` or `/dev` (except `/dev/shm`)
before opening; it is opened `O_NONBLOCK | O_NOFOLLOW` (unix), must be a regular
file, and is re-resolved after opening with its `(dev, ino)` required to match
the opened handle. On Windows only `X:\` local-drive paths are accepted, so UNC
and device paths are refused before any filesystem call.

A `t=t` deletion is bound to the file that was read:

- **When a marked file is deleted.** A file that may be deleted (temp directory,
  marker) is deleted once its read succeeded, even if the contents then fail to
  decode, and also on any failure after the open succeeded: too large, a read
  error, a window the file cannot supply, a path that changed during the open.
  The deletion goes through the identity check below, so only the file that was
  opened can go. Nothing is deleted when the policy refuses before the open, or
  the open fails.
- **Unix.** The entry is re-opened relative to a parent-directory handle, its
  identity checked, then `unlinkat`; a swapped entry is not deleted.
- **Windows.** The file is opened with delete access and without
  delete-on-close, and must be a regular file that is not a reparse point. The
  final path of the handle (`GetFinalPathNameByHandleW`, compared exactly) must
  equal the canonicalised path. After the read, whatever its outcome, the handle
  is marked for deletion (`FILE_DISPOSITION_INFO`) before it closes. A mismatch
  reads nothing and deletes nothing. If delete access or sharing is denied, the
  file is read without deletion.

### Responses and error codes

```text
ESC _ G i=<id>[,I=<number>][,p=<placement>][,r=<frame>] ; <OK-or-CODE:text> ESC \
```

- **Gate.** A reply is built only when the command sent `i` or `I` (non-zero).
  With neither, every action is silent, errors included. A query (`a=q`) is
  answered only when it sent `i`, and echoes only `i`: one with `I` alone, or
  with neither, is silent, and `p` is not echoed.
- **Keys.** `i`, `I`, `p`, `r`, in that order, each only when non-zero, joined by
  commas with no leading comma. `r` appears only on `a=f` (the resolved 1-based
  frame number) and on an `a=a` error. For an `I`-only command `i=` is the id
  the terminal resolved or assigned.
- **Quiet.** `q=1` suppresses `OK`; `q=2` suppresses errors too. For a chunked
  command the first chunk's `q` applies, replaced by the last chunk's `q` when
  that is non-zero; the reply ids come from the first chunk. A chunked command is
  answered once, on its final chunk, unless it fails earlier.
- **Intermediate chunks** get no reply on success. A failure replies at once: an
  over-cap transfer is `EFBIG`, and both ids in a continuation is `EINVAL`.
- **Text.** The code, `OK`, and the exact `EBADF:Failed to read image file` are
  the contract; the message after the colon is free-form printable ASCII.
- **Framing.** The handler frames every reply (7-bit `ESC _ G ... ESC \`, or
  `0x9F ... 0x9C` under S8C1T) and never tmux-wraps it. A reply to a query
  precedes a following DA1 reply.
- An `a=p` naming an unknown image id is answered `ENOENT` and logged at
  `debug!`, because the client already learns of it on the wire.

| Action  | Success reply                                 | Failure codes                                                                                |
| ------- | --------------------------------------------- | -------------------------------------------------------------------------------------------- |
| `t`/`T` | `OK` once fully loaded; ids `i`,`I`,`p`       | `EINVAL`, `EFBIG`, `ENOMEM`, `ENODATA`, `EBADF`, `EBADPNG`                                   |
| `q`     | `OK`; only when `i` is given; echoes `i` only | as `t`; silent with `I` only or neither id                                                   |
| `p`     | `OK`; ids `i`,`I`,`p`                         | `ENOENT`, `ENOPARENT`, `EINVAL` (virtual with parent), `ECYCLE`, `ETOODEEP`                  |
| `f`     | `OK` with `r=<frame>`                         | `ENOENT`, `EINVAL`, `ENODATA`, `EFBIG`, `ENOSPC`, `ENOMEM`, `EBADPNG`, `EBADF`               |
| `a`     | none, ever                                    | `ENOENT` (echoes `i`,`I`,`p`, and `r` when given); a bad `r`/`c`/`s` is ignored silently     |
| `c`     | `OK`; echoes the ids sent, never `r`          | `ENOENT` (image, source frame, destination frame; `0` counts as missing), `EINVAL`, `ENOSPC` |
| `d`     | none, ever                                    | none (only the both-ids `EINVAL`)                                                            |

- `a=T` replies with the transmit result only; a placement failure after a
  successful transmit is not reported.
- `ENODATA` is too little raw data (including an `o=z` stream that inflates
  short); `EFBIG` is too much, or a chunked transfer past the cap. `ENOMEM` is a
  PNG whose header exceeds the dimension limit or that needs more decode memory
  than allowed. `EBADPNG` is a PNG that fails to decode, on direct transmission.
  `ENOSPC` is only the frame-pool refusal; a base image that does not fit evicts
  older images instead. `EILSEQ` is never sent: a transfer's target cannot vanish
  between its chunks.
- **Host media collapse.** Every failure of `t=f`, `t=t` or `t=s` (open, path
  refusal, window, size, truncation, bad shared-memory name, decode failure, a
  refusing policy, a denied or unanswered prompt) answers the single `EBADF:Failed to read image file`, whatever
  the cause; the detail goes to the `debug!` log. A direct transmission keeps the
  detailed code.
- A query (`a=q`) runs the whole load path, including the medium (subject to the
  host-media policy above: under `"ask"` without a grant it is refused at once),
  decode and limits, and stores nothing; a marked `t=t` file or a `t=s` object is consumed
  as for a transmit. An ordinary load query that arrives in the middle of a
  chunked transfer discards that transfer; a feature query does not.

### Feature queries (`a=q` with `e=`)

`a=q,i=N,e=<action letter>` asks which keys freminal supports for that action.
It needs `i` (silent with `I` only or neither; `i` and `I` together is the
`EINVAL`), honours `q`, ignores the payload and `m`, performs no action, and
leaves the store and any chunked transfer in progress untouched. The reply is

```text
ESC _ G i=N,e=X,<key=value>,... ; OK ESC \
```

with `e` itself (the action is supported) and then every other key of the query
whose value is not the default and which freminal supports for action X with
that value, the other keys read as that action reads them. `a`, `i`, `I`, `m`,
`q` and default-valued keys are never echoed, even when sent explicitly (`t=d`,
`f=32`, `x=0`). Order is `i`, `e`, then the keys in ASCII order, uppercase first
(any order is allowed). `N`, `C` and `U` (and `X` on `e=f`) are reported only when
sent as exactly `1`. An ASCII letter that is not an action letter is answered
`i=N;OK` with no `e`; a value that is not a letter drops the command. `e` on any
action other than `q` is ignored and the command runs normally.

| `e=`     | Reported keys and values                                                                                                              |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| `t`, `q` | `f` (8, 16, 24, 32, 100), `t` (`f`, `t`, `s` only while the host-media policy allows them), `o=z`, `s`, `v`, `S`, `O`, `N=1`          |
| `T`      | the `t` set, plus `x`, `y`, `w`, `h`, `X`, `Y`, `C=1`, `p`, `c`, `r`, `U=1`, `P`, `Q`, `H`, `V`, and `z` (signed)                     |
| `p`      | `x`, `y`, `w`, `h`, `X`, `Y`, `C=1`, `p`, `c`, `r`, `U=1`, `P`, `Q`, `H`, `V`, and `z` (signed); never `N`                            |
| `f`      | `f` (24, 32, 100; not 8 or 16), `t` (policy as above), `o=z`, `s`, `v`, `S`, `O`, `x`, `y`, `c`, `r`, `z` (signed), `X=1`, `Y`, `N=1` |
| `a`      | `s` (1 to 3), `r`, `z` (signed), `c`, `v`                                                                                             |
| `c`      | `r`, `c`, `x`, `y`, `w`, `h`, `X`, `Y`, `C=1`                                                                                         |
| `d`      | `d` (all eleven targets, both cases), `x`, `y`, `z`                                                                                   |

Every placement key is reported because it is delivered: `z` (the layer: below
backgrounds, below text or above text; `z=0` is the default and is never
reported), `c`/`r` (with aspect derivation, and `0` as absent), `U=1`,
`P`/`Q`/`H`/`V`, crop, `X`/`Y`, `C=1` and `p`. The reply is per action, not per
key combination: a `U=1` query that also sends `z` reports `z`, although
placeholder images always draw below text (the same holds for crop and `X`/`Y`
sent with `U=1`). Host media: `t=f`, `t=t` and `t=s` are reported under
`"allow"`, and under `"ask"` only once the pane holds an "Allow for this pane"
grant; otherwise they are omitted from the reply (a value the terminal would
refuse without asking is not supported). As the spec notes, a reported
value says the key is understood, not that a particular read will succeed.

### Indexed colour (`f=8`, `f=16`)

`f=8` is one byte per pixel (a palette index, fully opaque); `f=16` is two bytes
per pixel (index, then straight alpha). `s` and `v` are required and the data
must be exactly `s × v × 1` or `s × v × 2` bytes (`ENODATA` short, `EFBIG`
long). Every medium, `o=z`, `S`/`O`, the dimension limit, chunking and `a=q` work
as for raw formats (`a=q` with valid `f=8` data answers `OK`). The store keeps the
indices (the quota counts 1 or 2 bytes per pixel); the GUI resolves them to RGBA
when it uploads the texture, from the pane's **current** colours, and uploads
again when those change (theme switch, OSC 4, 10, 11, 12, 17, 19, 21, a color-stack pop).

| Index | Colour                                                                                |
| ----- | ------------------------------------------------------------------------------------- |
| 0-247 | the pane's palette entry (OSC 4 overrides apply)                                      |
| 248   | default background (always opaque, ignores window opacity)                            |
| 249   | default foreground                                                                    |
| 250   | selection background (a dynamic one: the default foreground)                          |
| 251   | selection foreground (a dynamic one: the default background)                          |
| 252   | cursor colour (OSC 12 or 21 override, else the theme's; dynamic: default foreground)  |
| 253   | cursor text colour (OSC 21 override, else the default background, as for dynamic)     |
| 254   | ANSI blue, palette entry 4 (differs from kitty: it uses its hover-URL colour setting) |
| 255   | default foreground (reserved)                                                         |

A selection, cursor or cursor-text colour that OSC 21 made dynamic means "take it
from the cell". An image has no cell, so the spec's fallback applies: the default
foreground for 250 and 252, the default background for 251 and 253. An unset cursor
text colour is also the default background: unset it has no single colour (`OSC 21
cursor_text=?` answers empty), the cell-relative reading is the default background, and
an image has no cell, so unset and dynamic resolve alike (the theme's own cursor text
colour is not used). A frame
(`a=f`) cannot be added to an indexed image, nor indexed data to a direct-colour
image, and `a=c` is refused on an indexed image; re-transmitting an id with the
other kind of format replaces it normally.

### Usage hint (`N`)

`N` is a bitmask given when image or frame data is transmitted; only bit 0
(transient) is defined and the other bits are ignored. freminal stores the hint
on the image (its root frame) and on every frame, and never applies it to a
placement command. A transient image is still stored and acknowledged. It changes
only the base-quota eviction order (see "Storage quotas"). A frame composed with
a base frame (`a=f` with `c=`) or by `a=c` is transient if any frame involved is,
and an edit in place keeps its hint; deleting the root carries the promoted
frame's hint. A non-numeric `N` drops the command like any other bad number. A
transient frame that does not fit the frame pool is refused with `ENOSPC` like
any other.

### Compression (`o=z`)

`o=z` marks the payload as RFC 1950 zlib-deflated (before base64). Decompress
before interpreting pixels/PNG. Valid for any `f=`. With PNG + compression,
provide `S=` (source data size). The inflate is bounded by what the data may
legitimately be: `s × v × bytes per pixel` for raw and indexed formats, and `S`
(else 400 MiB) for PNG. A corrupt stream, or one that inflates past its bound,
is `EINVAL`; one that inflates short of the raw size is `ENODATA`. For a file
under `o=z` the read is bounded by `S=`, which is also the inflate bound for a
PNG.

### Graphics limits

| Limit                    | Value                                                                                                                   |
| ------------------------ | ----------------------------------------------------------------------------------------------------------------------- |
| Image dimensions         | 10000 px per side. `s` or `v` over it is `EINVAL` (raw, indexed, `a=f`); exactly 10000 is accepted.                     |
| PNG                      | Decoded as PNG only (`f=100` is not a sniffed format), the header checked before allocation: over 10000 px is `ENOMEM`. |
| PNG decode memory        | 512 MiB per decode; a larger need is `ENOMEM`.                                                                          |
| Image data, one transfer | 400 MiB (419,430,400 bytes), for a chunked transfer's total and for a file or object read.                              |
| One APC sequence         | 1 MiB (a chunk is at most one APC).                                                                                     |
| Control items            | 64 per command.                                                                                                         |
| Relative-placement chain | 8 links.                                                                                                                |

On a host medium an over-limit PNG or image answers the uniform `EBADF` like
any other host failure.

### Storage quotas

| Budget                  | kitty value        | freminal                                                         |
| ----------------------- | ------------------ | ---------------------------------------------------------------- |
| Base image storage      | 320 MB per buffer  | 320 MiB per screen's store, evicting.                            |
| Animation frame storage | 5x base (~1600 MB) | 5 × 320 MiB for frames 2..N of every image in a store, refusing. |

Base-quota eviction order is freminal's own (the spec only asks that images
without placements go first): unplaced transient images, then other unplaced
images, then placed images, oldest first within each tier. The image just
inserted is never evicted, and a single image is never evicted to zero, so one
over-quota image is kept. The **data** of an image the client named (`i=` or
`I=`) survives its placements scrolling away or being deleted in lowercase: it is
released by an uppercase delete, a re-transmit, quota eviction, or ED 2 and ED 3
(which free every image left with no placement). The data of an image the client
cannot name (an id from the terminal's own counter) is released as soon as its
last placement goes (scrolled out, evicted or deleted).

### Frames during a chunked transfer

The spec requires a transmit that re-sends a stored image id to delete the old
image and all its placements. Deleting at a chunked transfer's first chunk, rather
than when its last chunk arrives, is freminal's choice, and matches kitty. Between
the two the image is absent, so freminal does not present a frame while such a
transfer is still receiving: a program that re-sends an image many times a second
does not show the gap unless the limit below fires. The hold is the one
synchronized output (`?2026`) uses: terminal state and every reply are unchanged,
and only the redraw waits.

- It applies only to a chunked transfer that replaced a stored image: `a=t` or
  `a=T` naming a stored image by `i=`. Only then is there a gap to hide. A
  first-time transmit, a transmit by image number (`I=`, which creates a new
  image), `a=f`, `a=p`, a chunked `a=q`, the swallowed tail of an abandoned
  transfer, and a single unchunked command (handled in one step) do not hold.
- The hold is bounded: every run of held snapshots ends in a drawn snapshot
  within 200 ms (400 ms when a synchronized update is involved). The 200 ms is
  measured from the first held frame of a run and ended only by a drawn frame,
  the same figure as synchronized output's timeout.
- A run that reaches the limit is followed by a 50 ms cooldown, started when the
  run ends in a drawn frame (whether the limit released the transfer or a
  synchronized update carried the run past it). During the cooldown no snapshot
  is held for a transfer. Eligibility is decided when a snapshot is built: a
  transfer that the first snapshot built during the cooldown finds in progress is
  never held, while one parsed during the cooldown whose first snapshot is built
  after it ended counts as new and may be held. The cooldown only stops a
  transfer from holding: a synchronized update (`?2026`) begun during it still
  holds snapshots as usual, under its own timeout.
- A run that ends inside the limit (the transfer completes) gets no cooldown. A
  program that sends replacing transfers back to back with only a moment between
  them can therefore keep the screen from showing a new frame, with one drawn
  snapshot between runs that the GUI may not load before the next held one
  replaces it. A program can already do the same with back-to-back `?2026`
  blocks. The same applies to a program that re-sends one image faster than
  freminal drains its output, where every frame is built mid-transfer and the
  screen alternates 200 ms held and 50 ms drawn. This is accepted; the
  alternative would be to delay the old image's deletion to the final chunk.
- A transfer still receiving at the limit is presented as it stands (the image
  absent) and is not held again. The release is logged at `debug` level, without
  payload.
- A synchronized update keeps its own 200 ms timeout, so a hold that combines both
  can last up to 400 ms.
- Replies (`q=`) are written as chunks are processed and are never delayed.

### Window size reports

The client sizes images from these; they all answer in physical pixels.

| Query                          | Reply                                                                                                            |
| ------------------------------ | ---------------------------------------------------------------------------------------------------------------- |
| `CSI 14 t`, `14;0 t`, `14;1 t` | `CSI 4 ; h ; w t`: the pane's text area, rows × cell height by columns × cell width. Answered on the PTY thread. |
| `CSI 14 ; 2 t`                 | `CSI 4 ; h ; w t`: the OS window's inner size. Answered by the GUI.                                              |
| `CSI 15 t`                     | `CSI 5 ; h ; w t`: the monitor, or the window's inner size where the monitor is unknown. Answered by the GUI.    |
| `CSI 16 t`                     | `CSI 6 ; h ; w t`: the cell size. Answered on the PTY thread.                                                    |
| XTSMGRAPHICS sixel geometry    | The text-area size, clamped to 4096. Answered on the PTY thread.                                                 |
| `TIOCGWINSZ` pixel size        | Columns × cell width by rows × cell height (the same as `CSI 14 t`).                                             |

The text-area, cell-size and sixel-geometry answers come from the PTY thread, so
they precede a following DA1 reply. Until the GUI's first resize reports a real
cell size the size is unknown: `CSI 14 t` answers `4;0;0`, `CSI 16 t` answers
`6;0;0`, the XTSMGRAPHICS geometry read answers its failure status, and the pixel
size of `TIOCGWINSZ` and of the in-band resize report is 0. Afterwards the pixel
size is current at first spawn, on splits and new tabs, and after DECCOLM. A
pixel dimension over 65535 is sent as 0 so it never costs the child its rows and
columns. Image layout meanwhile falls back to an 8 × 16 cell.

### freminal current-state: graphics — conformant (Tasks 135 and 136, v0.13.1)

Conformant with kitty 0.51.0 except the differences below. The
conformance suite is `freminal-terminal-emulator/tests/kitty_graphics_conformance.rs`
(255 cases through the byte path: the response matrix, ids, transmission, host
media, shared memory, limits, feature queries, the usage hint, animation, frame
deletion, framing and ordering, the cursor rule, and every delete target).
Base-quota eviction order, a chunked total over 400 MiB, and GUI-side playback are
covered by unit tests in `freminal-buffer/src/image_store.rs`, the chunk
assembler, and `freminal/src/gui/view_state.rs`. The placement model has unit
tests beside the code it covers (`placement_store.rs` and the buffer's
placement, clip, cursor-rule, delete, scroll and window test modules, the
geometry in `freminal/src/gui/renderer/image_geometry.rs`) and pixel tests for
each layer in the GL pixel harness.

The placement model as built:

- **One placement store per screen.** A placement is where an image is shown: an
  anchor (an absolute row and column, an offset from another placement, or an
  offset from a virtual placement), its own size, z-index, source crop, sub-cell
  offset and a clip. It is independent of the text cells under it. The store is
  parked and swapped with its screen, emptied by RIS and by the `?1049` clear,
  and pruned by scrollback eviction. Rows are addressed by stable `RowNumber`s, so
  a placement stays on its text as rows scroll into the scrollback. A real screen
  switch touches neither store; a parked alternate keeps its placements until it is
  cleared, as kitty's alternate manager does across toggles.
- **Sixel and iTerm2 use the same store**, under a per-protocol policy that keeps
  their older observable rule: text or an erase touching a cell their placement
  covers deletes the whole placement and frees its data. A kitty placement is
  never removed that way. No cell carries image data.
- **Several placements of one image coexist.** A put with placement id 0 or none
  creates a new placement; a put with a non-zero placement id already in use
  replaces that placement in place and keeps its identity. Each placement has its
  own size and mode, so two puts of one image can differ.
- **Caps.** At most 4096 real and 4096 virtual placements per screen. Over the
  cap the oldest is evicted (real or virtual, with its relative children), never
  refused, with a `debug!` log.
- **Text and erases.** Text, EL, ED 0, ED 1, ECH, ICH, DCH, IL, DL and DECALN do
  nothing to a kitty placement. ED 2 removes every non-virtual placement not wholly
  in the scrollback, judged by its resolved position, so a relative child on
  screen goes even when its parent is in the scrollback and stays. A child with no
  position (its virtual parent has no placeholder on the live screen) goes too,
  because nothing shows it to be wholly in the scrollback; `d=a` skips that child
  instead, because it is not visible on screen (see "Delete targets"). ED 3
  removes every non-virtual placement, scrollback included; both then free every
  image left with no placement. RIS clears both
  screens. `?1049` entry clears the alternate screen's placements and data;
  leaving it, `?47` and `?1047` clear nothing. DECSTR clears nothing.
- **Scrolling moves placements with the text.** Index-up (LF or IND at the
  bottom margin, SU) and index-down (RI at the top margin, SD) move them; IL and
  DL do not (as kitty). With no margins every placement touching the window moves.
  Going up on the primary screen the rows, and so the placements, simply carry
  their numbers into the scrollback; a scroll that shifts text between fixed
  screen rows (SU, and line feeds on the alternate screen) discards the line that
  leaves the top, so the part of an image over that line goes with it (see the
  differences list). Going down, a placement pushed below the screen is kept and
  shows again when a later scroll brings it back.
  With DECSTBM margins (and DECLRMM columns when set), only placements entirely
  inside the page area move; one moved wholly outside is deleted and one moved
  partly outside is clipped for good (it never regrows). Relative children are
  not moved themselves: they follow their parent. An unnameable image (its id came
  from the terminal's counter) left with no placement by a scroll-out is freed.
- **Reflow.** A width change moves an absolute placement with the text of the
  first row it still shows (through the buffer's reflow remap): its origin row
  moved down by the rows a scroll clipped from its top, or the oldest retained row
  when its origin was evicted, as happens to an image taller than the screen.
  The origin is then moved back up by the same distance, so it can lie before the
  first retained row. The placement keeps its size and its clip and is clipped at
  the right edge when drawn. One with no shown row retained, or whose origin
  would be before row 0, is removed.
- **Size.** The size lives on the placement. With neither `c` nor `r` the image
  is drawn at its native size of the source rectangle (after the crop) anchored at
  the origin cell; `c` and `r` together fill that many cells (stretch); only `r`
  draws `r` rows tall with the width from the source aspect ratio, and only `c`
  mirrors that. The footprint in cells (cursor movement, deletes, damage) is from
  the source rectangle after the crop: with only `r`, the columns are the ceiling
  of r × cell height × crop width ÷ crop height ÷ cell width; with only `c`, the
  rows mirror it; with neither, the ceiling of crop pixels ÷ cell pixels per
  axis. The `X`/`Y` offset is added to an
  axis that was derived or natural before the ceiling, never to an explicit `c` or
  `r`. `c=0` and `r=0` mean not specified. `a=p` without `c`/`r` sizes from its
  own crop, offset and the current cell size, not from the transmit.
- **An image keeps its whole extent, however large.** Rows and columns are not
  held to the terminal: an image taller than the screen stores all its rows, and
  one wider than it all its columns (the drawing is clipped at the screen's edge,
  where the spec says a wider image is truncated on the right). Damage, the
  placement list, deletes by geometry and the spill row use that same extent, so
  every row the image is drawn on is repainted when it moves or goes, the rows
  above the live window included. Only `MAX_PLACEMENT_EXTENT` (10 000 rows or
  columns, the kitty and sixel pixel limit) bounds it; no image placed at its own
  size reaches it, since a cell is at least one pixel. **Difference from kitty:**
  a given `c` or `r` above the cap is cut to it (kitty keeps the number and
  bounds the work by scrolling at most 10 000 blank lines into the history and
  shifting the image's position for the rest), and a derived axis follows the
  cut count. A given `c` or `r` within the cap is kept; a derived count that comes to
  more than the cap (the rows of a `c` placement of a tall narrow image, or the
  columns of an `r` placement of a wide short one) is cut to it, and the drawn
  picture is clipped there, in proportion, so what shows is the part of the image
  nearest the origin at its own scale (not squashed). Draw, clip, list and damage
  then describe one region. A count below the cap is never cut, since a derived
  count is the picture's size rounded up. A sixel image and an iTerm2 image sized `auto` on both axes are
  native-size images and keep their extent too; an iTerm2 size given in any unit
  is a rectangle of cells the image is stretched over and stays held to the
  terminal.
- **The extent follows the cell size.** When the cell pixel size changes (a font
  size or display scale change) the terminal re-derives every real placement's
  footprint, on the active and the parked screen, with the rule above and the new
  cell size: a placement with neither `c` nor `r` keeps its native pixel size and
  covers the cells that size now needs; with only one of them the other axis
  follows the image's aspect ratio at the new cell size; with both it keeps its
  cells and stretches over them. The `X`/`Y` offset is clamped to the new cell
  size minus one, and a scroll clip is converted through pixels and rounded up so
  a cut-away pixel never returns. Draw, clip, damage, deletes by geometry and the
  spill row all use the new footprint. Virtual placements are not rescaled (their
  placeholder cells define them). The given `c` or `r` is kept as the count it was
  cut to at the put (the cap above), not as sent (kitty keeps the sent value). A
  tall image's row count changes with the cell height like any other; it is held
  to the cap, not to the terminal. A font change that grows a tall image's rows
  makes no room, like `C=1`: nothing scrolls and no row is appended, so the extra
  rows show as text scrolls into them. A margin-aligned placement (aligned to the
  bottom margin or cut at its bottom, see "A tall image in a scroll region")
  keeps a clip that is converted through pixels like any other, so after a font
  change its shown rows can reach outside the page area in row terms; margin
  scrolls then leave it alone. It stays consistent in pixels and bounded.
- **Cursor.** For `C=0` and a non-relative placement the cursor moves to
  column `x + cols` and row `y + rows` (the row below the placement, the spec's
  rule). A column past the last column becomes 0 on that row. Room is made
  before the placement is recorded, so it sits at its final row: when the cursor
  started inside a DECSTBM region and the row passes the bottom margin, the
  region scrolls up by the overshoot and the cursor ends on the bottom margin;
  otherwise the screen scrolls as line feeds at its bottom do (scrollback grows on
  the primary screen, rows are discarded on the alternate) and the cursor ends on
  the last row if the row is past the screen. `C=1`, `U=1` and relative placements
  never move the cursor or make room, and an image reaching past the bottom of the
  screen is recorded with its full size and clipped when drawn. Sixel and iTerm2
  keep their own rule (column 0 of the row below the image, and the iTerm2
  do-not-move-cursor argument). An image taller than the screen scrolls the screen
  by its full height (up to the cap), so the text above it goes to the scrollback
  in order and the cursor ends on the last row, below the image; in kitty's own
  test, an image four screens tall, the cursor ends on the last row too, but the
  image ends on that row, so freminal scrolls one row more. A scrollback shorter
  than the image evicts its top rows: the placement stays for the rows that are
  left.
- **A tall image in a scroll region is aligned to the bottom margin.** When the
  cursor starts inside a DECSTBM region and the image is taller than the rows
  between the margins above the bottom margin, the image ends on the row above
  the bottom margin and the rows that would be above the region's top row are cut
  (a row clip from the top), so its bottom part shows and it lies inside the page
  area: later scrolls of the region move it and clip it further, as they do any
  placement inside the page area. kitty scrolls the region by the whole excess
  and clips the image to the page area, which comes to the same. When the top row
  of the rectangle cannot be numbered (it would be before row 0, or before the
  alternate screen's first row), freminal places the image at the region's top
  row instead and cuts the rows below the bottom margin, so the top part of the
  image shows. kitty has no such case (its rows can be negative).
- **Nothing outside a placement's own rectangle is cleared** when it is put,
  for any protocol (a sixel or iTerm2 image deletes the sixel and iTerm2
  placements whose cells it overwrites, whole).
- **Layers.** `ImageLayer::from_z`: `z` below `-1,073,741,824` (`INT32_MIN / 2`)
  is drawn under cell backgrounds, any other negative `z` over backgrounds and
  under text, and `z` of 0 or more over text. The pane draws in this order: base
  fill, background image, below-background images, cell backgrounds, below-text
  images, decorations (selection, cursor, underlines), glyphs, above-text images.
  Within a layer the order is z, then image id (the client's `i`, or the terminal's
  assigned id above 2^32), then placement creation order. Placeholder images are
  always in the below-text layer.
- **Geometry.** Every image is one textured quad per placement (one per
  placeholder run), translated through the same row mapping as text (folds, extra
  window rows) and clipped on the CPU to the pane's cell grid. A placement split by
  a fold draws only the contiguous part from its first shown row.
- **Transport and damage.** The snapshot carries the resolved placements and the
  placeholder runs as sparse lists (`Arc<[...]>`), cached behind the store's
  generation and the window, and the per-row damage basis carries the placement
  marks of every row a placement covers (a spill row for a `Y` offset), so
  moving, resizing, clipping or deleting a placement repaints exactly the old and
  new rows. Images in the snapshot are shared `Arc<InlineImage>` values, so a
  snapshot keeps the exact image it was built from without copying its frames.
- **Opacity.** Below full window opacity, cells whose effective background is
  the pane's default background are translucent, and so are cells whose
  background is exactly a listed `transparent_background_colors` colour (at that
  colour's opacity; see "Color control (OSC 21) and the colour stack"); every
  other background is opaque, under DECSCNM and under an OSC 11 override too.
  The choice between replacing and blending is per pane, as in kitty: with a
  background image or any below-background image in the pane, every listed cell
  composites over what is beneath it, whether or not an image covers that cell;
  otherwise a listed cell replaces it and shows exactly its listed opacity.
  See `DESIGN_DECISIONS.md`, "Why instanced rendering".
- **Where it is implemented.** The key and reply types and the feature-query
  reply are in `freminal-common/src/buffer_states/kitty_graphics.rs`
  (`KittyControlData`, `KittyGraphicsError`, `KittyResponseId`,
  `format_kitty_response_body`, `format_feature_query_reply_body`); the command
  handler, host-media reads and limits are in
  `freminal-terminal-emulator/src/terminal_handler/graphics_kitty.rs`; the size
  reports are in `terminal_handler/window_ops.rs`, `reports.rs` and
  `scroll_ops.rs`, with the GUI-answered ones in `freminal/src/gui/rendering.rs`;
  storage, quotas, eviction tiers and the animation state are in
  `freminal-buffer/src/image_store.rs`; the placement store, its caps and the
  relative-depth limit are in `freminal-buffer/src/placement_store.rs`, with the
  buffer's placement operations (cursor rule, scrolling, selectors, resolution) in
  `freminal-buffer/src/buffer/images.rs`; the sizing of a placement is in
  `terminal_handler/kitty_placement_size.rs`; the quad geometry and draw order
  are in `freminal/src/gui/renderer/image_geometry.rs`; the pure placeholder
  resolver is in `freminal-common/src/buffer_states/unicode_placeholder.rs`; the
  indexed-colour resolver is `freminal/src/gui/renderer/image_palette.rs`.

### Documented differences from kitty (graphics)

Each of these is a decision, not a gap; the reasons are trust-boundary or
truthfulness rules, cost, a spec rule that kitty does not follow, or are harmless.
The first group is the protocol layer, the second the placement model. In the
second group each entry gives freminal's behaviour, the kitty behaviour or the
spec gap, and the reason. kitty's behaviour there was read for observable
results only (kitty 0.51.1 and master).

- **No stray comma on an `I`-only reply.** A reply that carries `I` but no `i`
  (for example the `ENOENT` for an unknown number) is `GI=94;...`; kitty emits a
  stray leading comma (`G,I=94;...`).
- **Uniform host-medium failure, decode errors included.** Every `t=f`/`t=t`/`t=s`
  failure answers `EBADF:Failed to read image file`. kitty reports a decode
  failure of a file it did read as `EBADPNG` or `EINVAL`, which lets a remote
  program tell "exists and readable" from "missing". A direct transmission keeps
  the detailed codes.
- **400 MiB, not 400,000,000.** The single-transfer data cap is 419,430,400
  bytes against kitty's 400,000,000.
- **Inflate cap for a PNG without `S`.** The inflate bound is 400 MiB; kitty
  assumes 100 KB. A PNG inside an `o=z` stream must still keep to the dimension
  limits and the decode memory limit.
- **Defaulted keys are omitted from a feature-query reply** even when the query
  sent them explicitly (the spec says so; kitty echoes an explicit `t=d` or
  `f=32`).
- **Host media in a feature-query reply.** `t=f`, `t=t` and `t=s` are reported
  under `"allow"` or a pane grant and omitted otherwise; kitty and the spec's
  "understood" reading report them unconditionally.
- **Host media need consent by default.** Under the default `"ask"` a host
  medium waits for the user, holding the pane's output, and a load query (`a=q`)
  of one is refused until the pane is granted. kitty reads host media without
  asking. A program cannot read the user's files on a remote party's say-so,
  and a probe never raises a prompt. While a request waits, replies to later
  queries in the pane's output (including the DA1 of the spec's "query, then
  DA1" support check) wait with it, up to the 30 second timeout. Their order is
  kept, but they are not immediate.
- **A `..` shared-memory name component is rejected.** The spec and kitty accept
  it; no legitimate name form needs one.
- **No `t=s` on OpenBSD.** The spec allows shared memory on every POSIX system;
  freminal refuses it on OpenBSD, where `shm_open` cannot avoid blocking on a
  FIFO planted at its predictable `/tmp` path (see "Transmission media (`t=`)").
- **Index 254 is ANSI blue** (palette entry 4 of the pane's active palette,
  following theme and OSC 4). The spec names the colour used to highlight URLs on
  mouse hover; freminal has no such colour.
- **Eviction tiers** (see "Storage quotas"): the order among unplaced, transient
  and placed images is freminal's own, and a single over-quota image is kept.
- **A bare ESC ends an APC** (see "Envelope (graphics)"); kitty keeps it in the
  body.
- **An oversize chunk is answered, not silently dropped.** A kitty chunk that
  overflows freminal's 1 MiB APC cap abandons its transfer with one `EFBIG`.
- **No `EILSEQ`.** There is no point in a freminal transfer where the target of a
  continuation chunk can have gone.

Placement model:

- **Cursor after a placement: the spec's rule.** Freminal moves the cursor right
  by the placement's columns and down by its rows, so it ends on the row below
  the placement. kitty moves it down by rows minus 1, ending on the placement's
  last row. The spec's prose says "down by the number of rows", and a program
  that prints after an image expects to land below it. Where the new column is
  past the last column both end at column 0 of the next row, so the results
  agree there.
- **A cursor that starts inside a DECSTBM region stops on the bottom margin.** A
  placement whose rows pass the bottom margin scrolls the region up by the
  overshoot and the cursor ends on the bottom margin, as a line feed at the bottom
  margin does (DEC STD 070). A cursor that started outside the region scrolls
  the screen instead and makes no region scroll. kitty tests "cursor inside the
  margins" after the move, so a cursor that started inside can end below the
  region and a placement made below the region still scrolls it. That result
  follows from the order of kitty's checks, not from a stated rule, and the spec
  calls the case undefined.
- **`C=1` makes no room.** Nothing scrolls and no row is appended for a `C=1`
  placement, even one reaching past the bottom of the screen: it is recorded with
  its full size and clipped to the screen when drawn. The spec is silent;
  kitty also scrolls only as a result of moving the cursor, so this agrees with
  kitty's observable result and is listed because a program may expect room.
- **The page area is the DECSTBM rows intersected with the DECLRMM columns.**
  Which placements a scroll moves, clips or deletes (and where an image placed
  with the cursor inside the region makes room) uses it. kitty has no left and
  right margins. Freminal already confines SU, SD, IND and RI to the DECSLRM
  columns, and a placement is part of the text it scrolls with.
- **A scroll that discards the top line clips an image over it.** SU, and line
  feeds on the alternate screen, shift text between fixed screen rows and do not
  add the leaving line to the scrollback, so a placement scrolled off the top is
  clipped or removed. kitty keeps it, because its SU adds the line to the
  scrollback. A placement scrolled off the bottom without margins is kept in both.
- **Reflow: an anchor follows its origin cell.** After a width change a
  placement's origin follows its own cell through the reflow remap, and the image
  keeps its size and is clipped at the right edge when drawn. kitty has no clear
  rule: a width change leaves placements at their numeric screen position, and a
  same-width shrink shifts them up by the content difference. The spec is
  silent, and keeping an image on the text it was placed beside matches how every
  other row-anchored reference (prompts, command blocks, the saved cursor) moves
  through a reflow.
- **Caps: 4096 real and 4096 virtual placements per screen, the oldest evicted.**
  The spec states no limit on placements. A terminal program can create them
  without limit (a put with no placement id adds one every time), so the store
  needs a bound that terminal output cannot exceed. Evicting the oldest rather than
  refusing keeps a long-running viewer that re-puts an image working, and matches
  the quota-eviction model of the image data.
- **Virtual-parent children are positioned only from placeholders inside the
  snapshot window.** A relative placement whose parent is a virtual placement
  takes the minimum row and column of that parent's placeholder cells in the
  snapshot's window (the screen plus any extra rows); a child whose parent's
  placeholders have all left the window is not drawn. kitty keeps the placeholder
  cells it rendered after they scroll into the scrollback and takes the minimum
  over those. Matching it means keeping rendering-derived state for rows that left
  the window, or scanning the whole scrollback for placeholders on every
  resolution, which costs O(scrollback rows) per snapshot.
- **`Q=0` (or absent) takes the parent image's oldest placement.** Real or virtual,
  the lowest creation order, and the child follows that placement itself. kitty
  takes the first placement in its per-image hash table's iteration order, which
  is not a defined order, so nothing can be matched; the spec leaves the choice
  open and a deterministic one is testable.
- **A re-put that would push a descendant past the depth limit is `ETOODEEP`.**
  Re-putting a named placement keeps the placements relative to it, so the new
  chain counts the links below the placement as well as above it: the new
  parent's links, plus one, plus the height of the placement's own subtree must
  stay within eight. A re-put that would exceed it is refused with `ETOODEEP`,
  and the placement and its subtree stay as they were. kitty replaces the ref in
  place, so its children keep following it, but checks only the ancestors of the
  re-put ref; a descendant pushed past the limit is accepted and is then not
  drawn, because kitty gives up positioning a ref whose chain is too long. The
  spec says "If the implementation max depth is exceeded, the terminal must
  respond with the ETOODEEP error code", which a tree left too deep by the
  re-put would break without any reply.
- **Placement id 0 on a placeholder takes the newest virtual placement** of the
  image. kitty takes an arbitrary one; the spec allows any. A non-zero id with no
  match draws nothing (no fallback to id 0), as in kitty.
- **An explicit `c` or `r` never gains the `X`/`Y` offset.** The offset is added to
  the footprint only for an axis that was derived or natural. kitty adds the
  offset into the footprint; the spec says the offset "is not added to the number
  of rows/columns".
- **`c` with `r` stretches.** The spec's prose says the image is letterboxed or
  pillarboxed; kitty stretches, and so does freminal (matching kitty, as decided
  at activation, so programs written against kitty look the same).
- **Relative children are judged by their resolved position for deletes.** `a`,
  `c`, `p`, `q`, `x`, `y` and `z` targets (and every positional target) judge a
  relative child where it is drawn, after its clip. kitty uses the child's stored
  creation position. The spec says "visible on screen", which is where the child
  is drawn. A child of a virtual placement is positioned from the placeholders on
  the live screen for these targets and for ED 2, and from the window being viewed
  when drawing, so they agree when the view is not scrolled back. A delete reads
  at most one screenful of rows and never decompacts scrollback. ED 2 removes a
  child of a virtual placement that has no placeholder on the live screen (it has
  no position to be wholly in the scrollback), and keeps one whose offset puts it
  wholly in the scrollback.
- **Draw ties are broken by the lower image id, then creation order.** Equal z
  puts the lower image id below the higher one (the id is the client's `i`, or the
  terminal-assigned id above 2^32); the spec says a lower id is drawn first. kitty
  breaks equal z by creation order.
- **`U=1` feature-query granularity is per action.** A `U=1` query that also
  sends `z` (or a crop or `X`/`Y`) reports those keys although a placeholder image
  is always drawn below text and ignores a virtual placement's crop and offset. The
  reply is a function of the action, not of the combination of keys sent, so it
  stays a table.
- **Opacity: below full window opacity only default-background cells and cells
  matching a listed `transparent_background_colors` colour are translucent.**
  Every other background is opaque, under DECSCNM and under an OSC 11 override
  too. This is kitty's rule; the list is settable by OSC 21 and by the
  `[ui] transparent_background_colors` option: see "Color control (OSC 21) and
  the colour stack".
- **Sixel and iTerm2 images live in the placement store under per-protocol
  policies.** Text or an erase touching any cell of one deletes the whole placement
  and frees its data; `IL` and `DL` move one that lies wholly inside the shifted
  rows and delete one that crosses the range's edge or is pushed out (a placement
  cannot be torn the way cells were). kitty has only its own protocol, so it has
  no such rule; the policy keeps what sixel and iTerm2 users saw before, and a
  kitty placement is never affected. The `d=` targets act on these placements too.
  On a change of the cell size, which placements follow it is decided by their
  stored size mode alone: a sixel image, and an iTerm2 image sized `auto`, keep
  their pixel size and cover the cells that now needs, like a kitty put without
  `c`/`r`. An iTerm2 image given a width or height in any unit (cells, pixels or
  percent) keeps the cells it came to, because only those cells are stored, not
  the unit they were given in.
- **A placement split by a fold draws only its first contiguous part.** A fold
  between a placement's rows hides the rows below it behind its placeholder line;
  the quad covers only the rows from the first one shown. This is a limitation of
  the renderer, not a protocol rule.

Not differences (checked against kitty): playback advances one gapful frame per
tick with no catch-up, a transmit mid-transfer that repeats the transfer's action
is appended to it, a root frame is gapless until given a gap, and a marked `t=t`
file is deleted whenever its open succeeded.

### Placement edge cases

Accepted as built, not gaps:

- A `d=I,i=N,p=P` that matches no placement does not free image `N`; the
  data-freeing rule only considers images that lost a placement or that the
  command names without `p`.
- A row target (`d=y`, `d=Y`) can match a placement that was pushed below the
  screen, because it judges the rows the placement still covers.
- A kitty image whose first cell is past the last column when it is put is shown
  nowhere, but its data stays addressable by id.

---

## Keyboard protocol compliance

The keyboard spec as freminal implements it (Task 137, v0.13.1; checked against kitty
0.51.1). The current state, the tie-breakers and the deliberate differences are at the end
of this section.

### CSI u encoding

```text
CSI <key-code>[:<shifted>[:<base-layout>]] ; <modifiers>[:<event-type>] ; <text-codepoints> u
```

- `CSI` = `0x1B 0x5B`; terminator `u` = `0x75`. All params decimal.
- Only `key-code` is mandatory. `modifiers` default `1`; `event-type` default `1`
  (press).
- `key-code` is the **un-shifted** codepoint (ctrl+shift+a ⇒ `CSI 97;… u`, never
  `65`).
- Alternate keys (flag 4): `shifted` is the shifted codepoint in the active
  layout (present only if shift is in modifiers); `base-layout` is the codepoint
  of the physical key on standard PC-101 US. One alternate ⇒ it is `shifted`.
  Base-only ⇒ empty shifted sub-field: `CSI code::base u`.
- Some functional keys use the legacy-compatible forms `CSI number ; mods ~` and
  `CSI 1 ; mods {ABCDEFHPQS}` (the `1` is omitted when there are no modifiers).

### Modifier bitmask (encoded as `1 + bits`)

| Modifier  | Bit value |
| --------- | --------- |
| shift     | 1         |
| alt       | 2         |
| ctrl      | 4         |
| super     | 8         |
| hyper     | 16        |
| meta      | 32        |
| caps_lock | 64        |
| num_lock  | 128       |

The wire value is `1 + bitmask` (no modifiers ⇒ `1`; ctrl+shift ⇒ `1 + 5 = 6`).
Modifier-key press events set their own bit. Lock modifiers are **not** reported
for text-producing keys under flag 1 alone; they are under flag 8.

freminal reports shift, alt, ctrl, super, hyper and meta; the caps_lock and num_lock bits are
never set, because winit exposes no lock state.

### Event types (flag 2)

`:1` press (default, omitted), `:2` repeat, `:3` release, as a sub-field of
modifiers. Enter/Tab/Backspace have no release events unless flag 8 is set.

### Progressive-enhancement flags

| Bit | Name                            | Effect                                                                                                                         |
| --- | ------------------------------- | ------------------------------------------------------------------------------------------------------------------------------ |
| 1   | Disambiguate escape codes       | Esc, alt+key, ctrl+key, ctrl+alt+key, shift+alt+key, and non-text keypad keys become `CSI u`. Enter/Tab/Backspace stay legacy. |
| 2   | Report event types              | Emit repeat/release events (see above).                                                                                        |
| 4   | Report alternate keys           | Add `shifted:base-layout` sub-fields (only to keys already sent as `CSI u`).                                                   |
| 8   | Report all keys as escape codes | Text-producing keys stop emitting text and emit `CSI u`; modifier keys become reportable; implies disambiguation for all keys. |
| 16  | Report associated text          | Append text codepoints as a 3rd field. Undefined without flag 8.                                                               |

Set flags: `CSI = <flags> ; <mode> u` (mode `1` replace, `2` OR, `3` AND-NOT;
default `1`). Stack: `CSI > <flags> u` push, `CSI < <n> u` pop (default 1).
Separate stacks for main and alternate screens are required.

### Detection handshake

```text
app→term:  CSI ? u    then    CSI c   (DA1)
term→app:  CSI ? <flags> u    then    CSI ? ... c
```

If only the DA1 response arrives, the protocol is unsupported. `CSI ? u` alone
replies `CSI ? <flags> u` with the current top-of-stack flags.

### Associated text (flag 16)

Third `;`-separated field: colon-separated decimal codepoints of the text. Key
code `0` for pure text events with no known key. No control codes (< U+0020, C1)
in the text. Omitted when there is no text.

### Functional key codes

Most functional keys use Private Use Area codepoints (57344–63743); a handful use
sub-32/127 legacy numbers. Selected values:

| Key(s)                                  | Encoding                                                |
| --------------------------------------- | ------------------------------------------------------- |
| Escape / Enter / Tab / Backspace        | `27 u` / `13 u` / `9 u` / `127 u`                       |
| Insert / Delete                         | `2 ~` / `3 ~`                                           |
| Arrows Left/Right/Up/Down               | `1 D` / `1 C` / `1 A` / `1 B`                           |
| PageUp / PageDown                       | `5 ~` / `6 ~`                                           |
| Home / End                              | `1 H` or `7 ~` / `1 F` or `8 ~`                         |
| CapsLock/ScrollLock/NumLock             | `57358 u` / `57359 u` / `57360 u`                       |
| PrintScreen / Pause / Menu              | `57361 u` / `57362 u` / `57363 u`                       |
| F1–F4                                   | `1 P` / `1 Q` / `13 ~` / `1 S`                          |
| F5–F12                                  | `15 ~` `17 ~` `18 ~` `19 ~` `20 ~` `21 ~` `23 ~` `24 ~` |
| F13–F35                                 | `57376 u` … `57398 u`                                   |
| Keypad KP_0–KP_9                        | `57399 u` … `57408 u`                                   |
| KP_Decimal/Divide/Multiply/Subtract/Add | `57409`–`57413 u`                                       |
| KP_Enter/Equal/Separator                | `57414 u` / `57415 u` / `57416 u`                       |
| KP_Left/Right/Up/Down                   | `57417`–`57420 u`                                       |
| KP_PageUp/PageDown/Home/End             | `57421`–`57424 u`                                       |
| KP_Insert/Delete                        | `57425 u` / `57426 u`                                   |
| KP_Begin                                | `1 E` or `57427 ~`                                      |
| Media keys                              | `57428 u` … `57440 u`                                   |
| Left/Right modifier keys                | `57441 u` … `57452 u`                                   |
| ISO_Level3/5_Shift                      | `57453 u` / `57454 u`                                   |

F3 must be `13 ~` only (not `CSI R`, which collides with CPR). Modifier keys,
keypad keys, and media keys are reported as their own `CSI u` codes primarily
under flag 8. A non-ASCII key is one key with its own code point (`é` is `CSI 233 u`, Shift+é
is `CSI 233 ; 2 u`, and under flag 4 `CSI 233:201 ; 2 u` with the base-layout key appended when
it differs).

### Legacy ctrl mapping (reference for flag behaviour)

`ctrl+a`..`ctrl+z` → 1..26. `ctrl+space`/`ctrl+2`/`ctrl+@` → 0. `ctrl+3`/`ctrl+[`
→ 27. `ctrl+4`/`ctrl+\` → 28. `ctrl+5`/`ctrl+]` → 29. `ctrl+6`/`ctrl+^`/`ctrl+~`
→ 30. `ctrl+7`/`ctrl+/`/`ctrl+_` → 31. `ctrl+8`/`ctrl+?` → 127. `ctrl+i` → 9.
`ctrl+0` → 48, `ctrl+1` → 49, `ctrl+9` → 57 (no transform). Any other ASCII key is left
untouched by ctrl (so `ctrl+-` is `-`).

### Documented differences from kitty (keyboard)

freminal follows the keyboard spec first and uses kitty's observable behaviour only where the
spec is silent. These are the places where the two disagree and freminal follows the spec, or
where freminal has a mode kitty does not (checked against kitty 0.51.1; kitty's code read for
behaviour only).

- **Flag 4 (report alternate keys) alone.** The spec says the flag affects a key "only if a key
  event was already going to be represented as an escape code due to one of the other
  enhancements". The legacy `CSI u` fallback (for example Ctrl+Shift+a with only flag 4 set)
  is not, so freminal sends `CSI 97;6u` without alternate keys; kitty adds them
  (`CSI 97:65;6u`).
- **Legacy Ctrl+Shift with a digit or punctuation key.** freminal sends
  `CSI <unshifted key>;6u`, following the spec's legacy rule ("Any other combination of
  modifiers with these keys is output as the appropriate CSI u escape code") and its example
  table (Ctrl+Shift+3 is `CSI 51; 6 u`). kitty substitutes the shifted key and applies the
  Ctrl table (Ctrl+Shift+2 is `0x00`, Ctrl+Shift+3 is `#`).
- **Pure text (an input-method commit) under flags 8 and 16.** freminal sends
  `CSI 0;;<code points>u`, the spec's form for text with no key ("the key number 0 must be
  used to indicate a pure text event"). kitty writes the committed text raw. Under flag 8
  alone, where the spec is silent, freminal follows kitty and sends the raw text.
- **`?1036` (meta sends escape).** kitty has no such mode. With it reset, freminal ignores
  Alt for legacy text keys, as xterm does.
- **macOS Option with Ctrl or Cmd held.** winit applies the Option-as-Alt policy only when
  neither Control nor Command is held, and then reports the key with Option ignored. freminal
  drops Alt in that case in every encoding, so with `[keyboard] macos_option_as_alt` naming the
  held Option side, Ctrl+Option+a is `CSI 97;5u` under a kitty flag rather than `CSI 97;7u`
  (legacy: Ctrl+a, no `ESC` prefix).

### Where the spec is silent and freminal follows kitty

- Flag 2 alone selects the non-legacy forms (`CSI P`, `CSI A` under DECCKM), as with flag 1.
- The base-layout key is omitted when it equals the key.
- Modified Enter, Tab and Backspace under flag 1 are `CSI u`; unmodified they keep their legacy
  bytes (the spec's exception exists so that `reset` can be typed).
- A text key's release is reported under flag 2 without flag 8 (`CSI 97;1:3u`).
- Associated text (flags 8 and 16) is omitted for a Ctrl, Alt, Super, Hyper or Meta chord.
- Legacy Ctrl or Alt on a non-ASCII key: for exactly Ctrl, Alt or Ctrl+Alt, the base-layout key is
  encoded when it is a legacy ASCII key (Ctrl+с on a Russian layout is `0x03`, Alt+с is `ESC c`);
  every other case is `CSI <code point>;<m>u`.

### freminal current-state: keyboard (Task 137, v0.13.1)

- **Encoding.** Every key is described once, mode-free (`KeyEvent`: key identity, modifiers,
  event type, text), and encoded per pane from the pane's modes (`KeyEvent::encode`). All five
  progressive-enhancement flags are implemented; the legacy encoding follows the spec's tables,
  including the Ctrl table (Ctrl+`-` is `-`), modified F3 as `CSI 13;m~`, Menu as `CSI 29~` and
  `CSI u` for keys with no legacy form.
- **Key identity.** The windowing layer records winit's identity for every key event (physical
  key, location, logical key, key without modifiers, text, per-side modifiers) and the GUI builds
  the event from it, so the unshifted key, the shifted key and the base-layout key are the
  platform's, not guessed from the typed text. Composing modifiers (AltGr on Windows, macOS Option
  not used as Alt) are removed.
- **Modifiers.** Shift, Ctrl, Alt and Super come from the window's per-side tracker, including the
  effect of a modifier key's own event; Hyper and Meta are tracked from their key events. The
  `caps_lock` and `num_lock` bits are never set: winit exposes no lock state.
- **Keys.** Modifier keys, lock keys (CapsLock, NumLock, ScrollLock, without the lock bits),
  keypad keys (NumLock inferred from the key the layout reports; with NumLock on the keypad types
  its characters, even in application keypad mode), media keys, F13–F35, Print Screen, Pause,
  Menu, Hyper, Meta and AltGr (ISO_LEVEL3_SHIFT). Not deliverable: ISO_LEVEL5_SHIFT and
  MEDIA_REVERSE (winit has no key for them).
- **IME.** The terminal widget does not enable IME, so no commit reaches the encoder; the
  pure-text path (`CSI 0;;<code points>u` under flags 8 and 16, raw UTF-8 otherwise) is ready for
  Task 88.
- **Broadcast input** encodes each key under each destination pane's own modes.

## Splitting text into cells

Reference for Task 134. The kitty text-sizing specification ends with "The
algorithm for splitting text into cells", which every application relies on to
predict where the cursor lands after printing text. A terminal that splits text
differently desynchronises the application's idea of the cursor from the real one,
so this is about ordinary text, not only OSC 66. freminal follows the algorithm for
all text it prints.

**Baseline: kitty 0.51.0** (the algorithm and kitty's reference behaviour were
checked against that release on 2026-11-23). Where the spec is silent, freminal
follows kitty's reference behaviour, read for what it does and not copied (kitty is
GPLv3, freminal is MIT). Where freminal deliberately differs, the difference is
listed under "Documented differences from kitty (text cells)" below.

### What the algorithm does

- **Per code point, positional.** Each code point is handled in turn against the
  _previous cell_: the cell at `x - 1` on the cursor's row (the last column when the
  cursor is pending-wrap), or, at the start column of a row that soft-wrapped into
  this one, the last cell of the row above. Nothing remembers "the last cell
  written", so a cluster continues across reads and across an SGR, and cursor
  motion needs no special case. A position past the row's stored cells has no
  previous cell, and a position on the continuation of a wide character resolves to
  its head.
- **Boundaries.** A code point starts a new cell unless UAX #29 places no extended
  grapheme cluster boundary between the previous cell's text and it, in which case
  it is appended to that cell. A zero-width code point with no previous cell is
  discarded.
- **Width.** A cell is 1 or 2 columns wide, never more (U+17D8 is width 1). The
  width of its first code point comes from tables generated from Unicode 17.0.0
  (regional indicators and East Asian `W` / `F` are 2, marks and `Cf` are 0, the
  rest are 1; see "Where it lives"), and these effects change it afterwards, only
  when the width was not set explicitly:
  - **VS16** (`U+FE0F`) widens a one-column cell to two when the cell's text ends in
    a code point that `emoji-sequences.txt` lists as `Basic_Emoji` followed by
    `FE0F`;
  - **VS15** (`U+FE0E`) narrows a two-column cell to one when the cell's text ends
    in a code point that is a `Basic_Emoji` without `FE0F` (the spec tests the last
    code point for both selectors, so a mark between the emoji and the selector
    prevents the change);
  - **SARA AM** (`U+0E33`) and **LAO AM** (`U+0EB3`), the two spacing marks that
    carry width, widen a one-column cell to two.
- **Cell cap.** A cell holds at most 256 bytes of text. A code point that would
  grow it past that is discarded, so a cluster stops growing, and the cell keeps
  what it had.
- **Cluster table.** Cell text longer than 14 bytes is stored once per pane in an
  deduplicated cluster table shared by both screens; the cell holds an id. RIS keeps
  the table (snapshots taken before RIS still hold ids). Entries no row on either
  screen or in scrollback holds are freed by a sweep on the PTY thread's idle tick
  under pressure, and after a refusal; an id is never reissued, and a stale id
  resolves to nothing. The table refuses new entries past either of two caps: 1 MiB
  of cluster text, or 65,536 entries, counted over storage slots including retired
  ones (a slot is retired only after about 8,000 reuses). While the caps are
  full of text still in use, every new long cluster in that pane is stored as
  U+FFFD, stored inline in the cell; a later sweep frees room for clusters written afterwards
  but does not restore a cell already holding U+FFFD. The text cap alone would allow about 69,900 entries
  of the 15-byte minimum, so the entry cap binds for clusters of 15 or 16 bytes and
  the text cap for longer ones. At 65,536 short entries, with each entry's
  shared-string, list and map overhead, a full table costs roughly 5–7 MiB per pane. Each snapshot holds a read-only view of the table; the
  first new entry interned after a snapshot copies the table's list of entry
  handles (not the text), so a table that keeps growing while snapshots are taken
  costs O(n) per snapshot cycle, bounded by the cap.
- **Discarded code points.** NUL, every other control character (including the
  UTF-8 encodings of `U+0080`..`U+009F`) and the 66 noncharacters never reach a
  cell. Surrogates cannot occur in decoded text.
- **Invalid UTF-8.** Each maximal subpart of an ill-formed sequence becomes one
  U+FFFD, and the valid text on either side is kept: the bytes
  `61 F1 80 80 E1 80 C2 62` (Unicode Table 3-8) give `a`, three U+FFFD, `b`. Before
  Task 134 the whole read was dropped. A sequence cut off at the end of a read is
  held back until the rest arrives.
- **C0 controls.** The unassigned C0 bytes (`0x01`-`0x04`, `0x06`, `0x10`-`0x1A`,
  `0x1C`-`0x1F`) are ignored in ground state; they no longer become cells. CAN and
  SUB still cancel a sequence in the states that parse one.
- **DECAWM off.** Text that does not fit overwrites the last column instead of
  being discarded, a wide character covers the last two, and the cursor stays
  pending-wrap.
- **Explicit width.** The cell records whether its width is natural or explicit
  (`WidthSource`), and the VS15 / VS16 / SARA AM rules above already leave an
  explicit width alone. OSC 66 `w=` (non-zero) is the only thing that sets one;
  see "Text sizing (OSC 66)".

### Documented differences from kitty (text cells)

1. **A mark after an erased cell attaches.** A stored blank, whether erased or
   written, is a previous cell and accepts a combining mark or other continuing
   code point. kitty discards a mark that follows an erased cell. A position past
   the row's stored cells, which nothing has written, has no previous cell.
2. **`U+1160` and `U+FFA0` are width 1.** Both are
   `Other_Default_Ignorable_Code_Point` but neither is `M*` or `Cf`, so the spec
   text gives them width 1. kitty's generator gives them 0.
3. **DECLRMM margins.** kitty has no left and right margins and the spec is silent.
   Under DECLRMM the previous cell at the left margin of a soft-wrapped row is the
   last in-margin cell of the row above, and column 0 outside the margins has no
   previous cell, because text never wraps to it. A cursor at the left margin of a row that
   did not soft-wrap (a hard line break) also has no previous cell, although the
   column left of the margin may hold text: the margin is where the row's text
   starts. Without DECLRMM the previous cell
   at column 0 is the last cell of the soft-wrapped row above, as the spec says.
4. **VS15 after a mark.** The spec says both variation selectors test "the last
   code point in the previous cell", and freminal follows it for VS15 as for VS16:
   `U+1F600 U+0301 U+FE0E` keeps two columns, because the last code point is the
   mark. kitty narrows only a cell whose base is a natural-width, width-2 emoji
   presentation character, testing the base, so it narrows that cell to one column.

### Where it lives

- **Module.** `freminal-common/src/buffer_states/unicode_cells/mod.rs` owns every
  Unicode decision (`codepoint_width`, `is_discarded`, `decode_terminal_text`,
  `continues_cluster`, `Segmenter`, `MAX_CELL_BYTES`). It is the only code that
  calls `unicode-segmentation`; `unicode-width` is no longer a dependency.
- **Tables.** `unicode_cells/tables.rs` is generated by `cargo xtask unicode-tables`
  from the files vendored under `freminal-common/data/unicode-<major>/` (`unicode-17`
  for Unicode 17.0.0)
  (`EastAsianWidth.txt`, `emoji-sequences.txt`, `DerivedGeneralCategory.txt`,
  `GraphemeBreakTest.txt`) and is not edited by hand. A test regenerates the tables
  in memory and compares them with the committed file, and another asserts that
  `unicode-segmentation` implements the same Unicode version (17.0.0).
- **Conformance.** `freminal-common/tests/unicode_cells_conformance.rs` feeds every
  vector of `GraphemeBreakTest.txt` through the segmenter: all 766 pass.
- **Buffer.** `freminal-buffer/src/buffer/attach.rs`
  (`previous_cell_for_attach`, `apply_attach`) finds the previous cell and applies
  an attach, widening it (across a wrap if needed) or narrowing it;
  `Buffer::insert_clusters` is the insert path; `Buffer::overwrite_last_columns`
  is the DECAWM-off path. Cells above 14 bytes are interned in a per-pane cluster
  table.
- **Stored width.** `Cell` carries its role (narrow, wide head, wide continuation)
  and its `WidthSource`, and `TerminalSnapshot::visible_widths` hands the GUI one
  column count per entry of `visible_chars`, so nothing downstream recomputes a
  width.
- **Parser.** `FreminalAnsiParser::ansi_parser_inner_empty`
  (`freminal-terminal-emulator/src/ansi.rs`) ignores the unassigned C0 bytes.

---

## Program status (OSC 7501)

Reference for Task 186. A program reports whether it is idle, working, blocked on
the user, done or failed, and the terminal keeps a current record per `id`. The
protocol shares state and leaves presentation to the terminal.

**Baseline: Program Status Protocol revision 0.4 (2026-10-10), as kitty 0.51.1
documents and supports it** ("Reporting the status of a program" on the
miscellaneous-protocol page; supported since kitty 0.51.0). Upstream authority:

- <https://www.superlogical.com/rex/docs/build/program-status> (the specification)
- <https://sw.kovidgoyal.net/kitty/misc-protocol/#reporting-the-status-of-a-program>

Checked against both on 2026-12-18. freminal conforms to the specification. The
specification is authoritative; where it leaves room, the choices below were made
from the specification alone, and kitty's page was used only to name the places
freminal differs.

### Envelope (OSC 7501)

```text
ESC ] 7501 ; key=value : key=value ... ST     report
ESC ] 7501 ; ? ST                             feature detection
```

- `ST` is `ESC \` or BEL. A bare ESC ends the string too, as for the other
  freminal OSC parsers.
- Keys match `[a-z]+`; values match `[A-Za-z0-9_.,+/=-]*`. Whitespace around keys
  and values is removed. A pair with no `=`, an empty key or a byte outside the value
  set is skipped and the rest of the report applies. Unknown keys are ignored. The
  last duplicate wins.
- `state` is required: `idle`, `working`, `blocked`, `done`, `error` or `clear`. A
  missing or unknown state ignores the whole report.
- `kind` (`permission`, `question`, `auth`) counts only with `blocked`. `progress`
  (an integer 0 to 100) counts only with `working` or `blocked`; anything else is
  absent, which means indeterminate. `app` is `[A-Za-z0-9_.+-]{1,32}`, else absent,
  and a record without one takes it from its nearest ancestor that has one.
- `title` and `msg` are standard base64 of UTF-8, padding optional (interior
  padding such as `YQ==Yg==` is rejected). Decoded text with a C0, DEL or C1
  control character discards the report.
- `id` is `segment ("/" segment)*`, each segment `[A-Za-z0-9_.+-]{1,32}`. A report
  with no `id` addresses the root record.

### Limits (program status)

Every limit discards the whole report, before any stored record is touched.

| Item                  | Limit                                                           |
| --------------------- | --------------------------------------------------------------- |
| Whole sequence        | 4096 bytes (the OSC layer stores a 4092-byte body)              |
| Key                   | 16 bytes                                                        |
| `msg`                 | 2732 bytes encoded, 2048 decoded                                |
| `title`               | 256 bytes encoded, 192 decoded                                  |
| `app`                 | 32 bytes                                                        |
| `id`                  | 128 bytes in all (differs from kitty), 32 per segment, 8 levels |
| Records per terminal  | 256, the least recently updated one evicted                     |

### Records and lifetime

- A report replaces its record completely. Root and child records coexist. `clear`
  removes the addressed record and every record beneath it, or every record when it
  names no `id`.
- Records belong to the terminal, not to a screen: switching between the primary
  and alternate screen leaves them alone. RIS removes every record; DECSTR keeps them.
- `working` and `blocked` are dropped when the child process exits and when any
  primary prompt starts (an OSC 133 `A` or `N` with no `k` option or `k=i`). `idle`,
  `done` and `error` survive both. Nothing expires on
  a timer and no program has to repeat a report.
- `OSC 7501 ; ? ST` is answered with `OSC 7501 ; ? ST` and no lists, which the
  specification defines as exactly the five states and three kinds freminal accepts.
  The reply is written in stream order, before a following DA1 reply, and never
  contains anything a program reported. Records cannot be read back.

### Choices where the specification leaves room

- **Limits come before grammar.** A key over 16 bytes, or an `id`, `app`, `msg` or
  `title` value over its encoded limit, discards the report even when the pair
  would otherwise be skipped as malformed or unknown.
- **Every occurrence is checked.** Each copy of a duplicated key is checked for
  limits, base64 and control characters, not only the one that wins.
- **A bad `id` never falls back to the root record.** An `id` value with a byte
  outside the segment set, or an empty `id=`, ignores the report.
- **Empty `msg=` or `title=`** decode to nothing and are stored as absent.
- **The query is exactly `?`** after whitespace removal; any other body is a report.
- **`idle` is kept** on process exit and on a new prompt (the specification makes
  dropping it optional).
- **A prompt start is a primary `OSC 133 ; A` or `N`** (no `k` option, or `k=i`),
  from any emitter, whether or not freminal's own shell integration is active in
  the pane. A secondary, continuation or right-hand prompt (`k=s`, `k=c`, `k=r`)
  does not count. It can only remove records, so it needs no trust and is not
  subject to the pane's choice of which tool's markers drive command blocks.
- **The sequence cap is enforced in the OSC layer**, so an over-long body is
  consumed without being buffered past the cap. The handler checks it again, so a
  number padded with leading zeros cannot carry a body past it.
- **Paste does not count as typing.** Only keys sent to the pane acknowledge its
  `done` and `error` records; pasted text, mouse reports and broadcast copies
  delivered to other panes do not.

### Presentation

The specification leaves presentation to the terminal.

- Each tab shows a badge for the most urgent record across every pane of the tab, in
  the slot of the bell dot, on every tab (including background tabs) and in the overflow
  menu. At equal urgency the tab's active pane wins, then the first pane in tree order;
  the `updated` values of different panes are never compared. The order is error,
  blocked, working, done; `idle` shows nothing. A working badge carries its percentage
  when given. The blocked icon follows the kind: a question mark for `question`, a
  shield for `permission`, a padlock for `auth` and a hand when there is no kind.
- Hovering the badge shows the state (and what a blocked program waits for), then
  the app, title and message. The text is drawn as plain text, never as markup, with
  bidirectional overrides, line and paragraph separators, the invisible Hangul
  fillers and every other invisible formatting character removed.
  The badge sits on the tab that holds the reporting pane, which says where it came from.
- `done` and `error` stop showing when the user switches to the tab, moves focus to
  that pane (directional focus, a click, or the pane left in view after one closes
  or dies), or types in that pane; a record reported again shows again. Switching to a
  tab acknowledges only its active pane, so a `done` in a split neighbour keeps showing
  until that pane is focused or typed in. `working` and `blocked` always show
  while they exist.
- **Notifications.** The terminal MAY produce a notification when a record changes,
  SHOULD say which terminal it came from and SHOULD rate-limit; freminal does all
  three. A notification is raised when a record (a pane and its `id`) enters
  `blocked`, `done` or `error` while the user is not looking at its pane. The user
  counts as looking only when the pane is the keyboard-focused pane of a focused,
  non-minimised window, so a visible split neighbour is not being looked at. A change of
  `kind` while blocked counts; a repeated report of the same state does not, even
  with a new message. A transition seen while the user is looking is consumed and never
  fires later, and a transition dropped by the rate limit is not replayed.
- Notifications use the normal routing: `[notifications] routing_program_blocked`
  (default `system_when_unfocused`), `routing_program_done` (default `disabled`) and
  `routing_program_error` (default `system_when_unfocused`), and they obey
  `[notifications] enabled` (default `false`).
- **Rate limit.** At most one notification per pane every 10 seconds; extra
  transitions are dropped. When several transitions arrive together only one
  fires: blocked beats error, and error beats done. Only a transition that would
  show something counts: one that is routed nowhere and raises no attention hint
  is consumed without ranking or starting the 10-second window.
- **Text.** The title is `<app>: waiting for permission`, `<app>: has a question`,
  `<app>: waiting to sign in`, `<app>: waiting for you`, `<app>: done` or
  `<app>: failed`; without an app it starts `A program`. The body is the
  sanitised title and message joined by " — ", cut to 200 characters with "…",
  then `In tab N, pane M` (both 1-based). An error notification asks for critical
  urgency from a Linux or BSD notification daemon.
- **Window attention.** `[notifications] program_status_attention` (`blocked`, the
  default, `blocked_or_error` or `off`) asks the window manager for attention, as
  the bell does (informational), when a notification-worthy transition fires while
  the window is unfocused or minimised. It shares the 10-second limit and does not
  depend on `enabled`. It also works for a window on another workspace: the
  program-status pass runs without waiting for a frame, which Wayland withholds there.
  winit documents the platform effects: on macOS the dock icon bounces once, on
  Windows the taskbar button flashes until the window is focused, on X11 the
  request has to be cleared explicitly, which freminal does on every focus gain,
  and on Wayland it needs `xdg_activation_v1` and how it shows is up to the
  compositor.
- Not implemented: clicking a notification does nothing, and a notification is not
  withdrawn when its record clears.
- `OSC 9 ; 4` stays a separate progress display and is not mapped onto the root
  record (the specification allows either).

### Documented differences from kitty (program status)

1. **The `id` limit is the specification's 128 bytes.** kitty accepts up to 263
   bytes, the most its segment limits allow.
2. **`idle` survives a new prompt.** kitty drops `working`, `blocked` and `idle`
   there. The specification permits either.
3. **`done` and `error` clear on focusing the pane or typing in it.** Switching to a
   tab counts only for its active pane; a split neighbour's record stays until that
   pane is focused or typed in. kitty clears them when the window gains focus or a key
   is pressed in it.
4. **Presentation is a tab badge and tooltip, plus notifications.** kitty shows only a
   tab-bar field and raises no notification for OSC 7501; freminal also raises a
   notification and a window-attention hint (the specification allows both). There is
   no title-template field, no entry in a remote-control listing and no watcher hook.
5. **A prompt start is any primary `OSC 133 ; A` or `N`.** kitty needs its shell
   integration for the same effect; freminal's own markers are not required, but the
   sequence still has to be emitted by something.

### Where it lives (program status)

- **Types and limits:** `freminal-common/src/buffer_states/program_status.rs`
  (`ProgramStatusId`, `ProgramStatusApp`, `ReportedState`, `ProgramStatusReport`,
  the named limit constants).
- **Parser:** `freminal-terminal-emulator/src/ansi_components/osc_program_status.rs`,
  with the body cap in the OSC layer (`OscLimit::ProgramStatus`).
- **Records and reply:** `freminal-terminal-emulator/src/terminal_handler/program_status.rs`.
  Records are held on the handler, classified hard-reset-only in `reset.rs`. The
  process-exit path is `TerminalEmulator::note_child_exited`, called from the held-pane
  handling in `freminal/src/gui/pty.rs`, and the prompt-start signal is
  `AnsiOscType::PromptStartSeen`, pushed in `ansi_components/osc.rs` for a primary
  `A` or `N` before the marker is parsed, so it does not depend on whose marker it is.
- **Snapshot:** `TerminalSnapshot::program_status` is an `Arc<[ProgramStatusEntry]>`
  rebuilt only when the records' generation changes; a hidden pane's output wakes the
  GUI when that generation changes, since the badge is drawn on background tabs.
- **GUI:** `freminal/src/gui/program_status_badge.rs` (badge choice, acknowledgement,
  sanitiser, tooltip text); `TabBadges::program_status` in
  `freminal/src/gui/chrome_damage.rs` so a badge change damages the tab bar only;
  drawing in `freminal/src/gui/menu.rs`. The tab badge is chosen across the tab's panes
  in `TabBarSample::program_status_of`.
- **Notifications:** `freminal/src/gui/program_status_watch.rs` (the per-pane
  transition watch, the rate limit, the notice text and `drain_program_status_attention`,
  which walks every pane of a window); the routing and `NotificationKind::ProgramBlocked`,
  `ProgramDone` and `ProgramError` in `freminal/src/gui/notifications.rs`; the config keys
  in `NotificationsConfig`.

---

## Multiple cursors (CSI)

Reference for Task 103. The protocol lets a program ask the terminal to draw
extra cursors at chosen cells, in addition to the main cursor, for multi-cursor
editors: `CSI > SHAPE ; (TYPE:COORDS)* SP q`.

**Baseline: kitty 0.49.2** (distilled on 2026-12-17 from the published page, which
matches `docs/multiple-cursors-protocol.rst` on kitty master; the page's
"unstable" warning was removed on 2026-01-08). freminal implements it
(Task 103, v0.13.3). Where the spec is silent, freminal follows kitty's observable
behaviour; where it deliberately differs, the difference is listed under
"Documented differences from kitty (multiple cursors)" below.

### Wire format

```text
CSI > SHAPE ; TYPE:COORDS ; TYPE:COORDS ... SP q
```

- `SHAPE`: 0 remove, 1 block, 2 beam, 3 underline, 29 follow the main cursor's
  shape. `30` and `40` select the text and cursor colour instead (below), and
  `100` and `101` are queries.
- Each parameter after `SHAPE` is one group applied in order, so several
  places may follow one shape. A `30` or `40` sequence cannot carry both.
- `TYPE` 0: the main cursor's cell, no coordinates. `TYPE` 2: `y:x` pairs, 1-based,
  any number of them. `TYPE` 4: `top:left:bottom:right`, inclusive; no numbers
  is the full screen, and one to three numbers are ignored as if absent, so
  also the full screen.
- Coordinates are screen coordinates, whatever DECOM, DECSTBM or DECSLRM say.
  A cell outside the screen is ignored; a rectangle is clipped to its
  intersection with the screen. A bottom above the top, or a right left of the
  left, is empty. A type-0 position is captured when the sequence is processed.
- Colours: `CSI > 40 ; CS ... SP q` (cursor) and `CSI > 30 ; CS ... SP q` (text
  under the cursor), with `CS` one of `0` unset, `1` special (reverse video),
  `2:r:g:b` sRGB or `5:index` indexed. Components above 255 are masked to 8
  bits. Special is decided by the colour space alone, never by a value, so
  `2:0:0:1` and `5:1` are ordinary colours. One pair is shared by every extra.
- An unknown shape ignores the whole sequence; within a known shape an unknown
  type ignores that group only; a colour group with an unknown space, a `2`
  with fewer than three components or a `5` with no index changes nothing. A
  shape with no groups does nothing.

### Queries and replies

- Support: `CSI > SP q` replies `CSI > 1;2;3;29;30;40;100;101 SP q`.
- Cursors: `CSI > 100 SP q` replies `CSI > 100 ; SHAPE:TYPE:COORDS ... SP q`, empty
  after `100` when none are set.
- Colours: `CSI > 101 SP q` replies `CSI > 101;30:CS;40:CS SP q`, with `CS` as
  above (`0`, `1`, `2:r:g:b`, `5:index`).
- Replies are queued in byte-stream order, so a support query followed by DA1
  answers first. No other reply form exists.

### Behaviour

- The extras share the main cursor's colour, opacity and blink state.
- DECTCEM does not affect them.
- ED 2, ED 3 and ED 22 remove them (and keep the colours; ED 22 on either
  screen, a plain ED 2 on the alternate one); so does an actual switch
  between the main and alternate screens. RIS and DECSTR remove them and also
  return both colours to unset. IND and RI, and every other scrolling or editing
  control, leave them where they are.
- A colour of `40` set to special draws a block extra in reverse video and
  ignores `30`; `30` special with an ordinary `40` draws the text in the cell's
  background colour; unset draws exactly the main cursor's colours, even when
  the main cursor is reverse video.

### Documented differences from kitty (multiple cursors)

freminal is MIT and kitty is GPLv3, so kitty's behaviour was read for what it
does, not copied. These are the places freminal deliberately differs:

1. **Hidden while scrolled back.** The extras are not drawn while the pane is
   scrolled back, as the main cursor is not. kitty draws them on their screen
   rows.
2. **Query 100 coalesces into rectangles.** The reply lists each shape's cells
   as one-row type-4 rectangles, row-major, with shape 29 reported as 29. kitty
   lists one type-2 point per cell. The sets of cells are the same; the reply is
   bounded by rows times runs instead of cells. The body is also capped at
   `MAX_MULTI_CURSOR_REPLY_BYTES` (64 KiB, the order of the CSI input cap):
   whole groups are added until the next would pass it, so a screen with more
   runs gets the first ones in row-major order, still as one well-formed
   escape ending in `SP q`. kitty has no cap.
3. **A rectangle with a 0 top or left is clipped.** The spec says only the
   intersection with the screen counts, and freminal does that. kitty skips such
   a rectangle entirely.
4. **The text colour (`30`) applies only under a solid block extra.** A beam or
   underline extra leaves the text alone, and a special `30` is the cell's
   background colour, drawn without faint dimming. The spec does not say per
   shape; the choice is freminal's.
5. **Echo-off does not hide the extras.** freminal hides its main cursor while
   echo is off; that counts as main-cursor
   visibility, like DECTCEM, and does not affect the extras.
6. **An inactive pane or unfocused window.** The extras take the main cursor's
   appearance (hollow, steady or hidden), as the spec's "same colour, opacity and
   blink state as the main cursor" implies.

Not applicable: the spec's bidi footnote (freminal does no bidi reordering) and
its animation and reverse-video footnotes (they describe kitty features).

### freminal current-state: multiple cursors (Task 103, v0.13.3)

- **Types** (`freminal-common/src/buffer_states/multi_cursor.rs`): shapes,
  cursor targets, `ExtraCursorColor`, the command and query enums, and the
  snapshot's `ExtraCursors` (runs plus resolved colours).
- **Parser** (`freminal-terminal-emulator/src/ansi_components/csi_commands/multi_cursor.rs`):
  reached through the `(Greater, Space)` group in `csi_dispatch.rs`. Coordinates
  are kept as written for the handler to clip; `MAX_MULTI_CURSOR_TARGETS`
  (half the CSI cap) bounds the target list.
- **Handler** (`freminal-terminal-emulator/src/terminal_handler/multi_cursor.rs`):
  a dense row-major shape grid of the screen's size, allocated on the first set
  and freed when empty, the colour pair, and a generation bumped only on a real
  change. Clears are hooked in `edit_ops.rs` (ED 2, 3 and 22), `scroll_ops.rs`
  (an actual screen switch and resize), `mod.rs` (DECCOLM) and `reset.rs` (RIS
  and DECSTR).
  Replies go through `write_csi_response`.
- **Snapshot** (`TerminalSnapshot::extra_cursors`): cached on the extras
  generation and the resolved-colour identity, so an OSC 4 change rebuilds
  indexed colours; empty while scrolled back; not gated on DECTCEM.
- **GUI:** the extras are drawn in the cursor tail of the decoration vertices
  (`freminal/src/gui/renderer/vertex.rs`). Change detection and bounded damage
  are in `freminal/src/gui/terminal/frame_dirty/extra_cursors.rs`, their
  appearance (shape 29, hollow, blink) in `terminal/cursor_appearance.rs`, and
  the colour of the cursor and text in
  `renderer/extra_cursor_look.rs`, shared with the pixel harness.
- **Reference data:** `docs/vt/sequences/csi/csi-multiple-cursors.toml`.

---

## File transfer over TTY (OSC 5113)

Reference for Task 102. A program sends files to the terminal's machine (the _send_
direction: the terminal writes local files) or asks for files from it (the _receive_
direction: the terminal reads local files), in sessions identified by an `id`. Every
session is confirmed by the user unless a pre-shared password is given.

**Baseline: kitty 0.51.1** (`docs/file-transfer-protocol.rst`; master is identical;
checked 2026-12-18 and 2026-12-19). Spec:
<https://sw.kovidgoyal.net/kitty/file-transfer-protocol/>. freminal follows the spec.
Where it is silent, kitty's and the kitten's observable behaviour was used as the
tie-breaker, read for behaviour only (kitty is GPLv3, freminal is MIT; nothing was
copied). Every place freminal differs is listed below.

### Implemented

- Both directions; regular files, directories, symbolic links and hard links;
  `zip=zlib` per file; rsync deltas in both directions (`tt=rsync`, XXH3 hashes);
  quiet levels `q=1` and `q=2`; `cancel`; the `sha256:` bypass; idle expiry (10
  minutes) and at most 10 sessions per direction.
- The wire is `OSC 5113 ; key=value ; key=value ... ST`, parsed in
  `ansi_components/osc_file_transfer.rs` into `FtCommand`
  (`freminal-common/src/buffer_states/file_transfer.rs`). Unknown keys are ignored.
- Policy: `[security] kitty_file_transfer = "off" | "ask"` (default `"off"`, separate
  from the graphics `allow_kitty_file_transfer`) and
  `kitty_file_transfer_password` (plain text, empty means unset). `"off"` replies
  `EPERM:File transfer is disabled` to every session and ends running ones.
- Consent uses the shared prompt. A send session asks once; a receive session asks
  after its `size` file commands have arrived, showing every requested path.
- Replies leave through the handler's framed writers. Streamed data (listings, file
  data, signatures, deltas) is paced so it is never dropped; the pump runs after each
  batch of events and reads.
- Capability and feature queries: the protocol has none, so freminal answers none.
  The policy decides at session start whether a session is refused.
- No payload reaches a log: logs carry action names, counts, error codes and
  `io::ErrorKind`, never a path, status text, data or password.
- Fuzz targets `file_transfer_wire` and `rsync_delta` (both in-memory) and refused
  sequences in `terminal_state`.

### Differences from kitty

Each is deliberate (differs from kitty), with its reason.

Security and trust boundary:

- **Writes are confined to the home directory** and never go under `/proc`, `/sys` or
  `/dev` (kitty writes anywhere the user can). The program on the other end may be on
  another machine and chooses the destination; the prompt cannot show it.
- **A pre-existing symlinked directory inside HOME** is followed only when its
  canonical target stays inside HOME (kitty follows any).
- **Setuid and setgid are never set.** Of a received mode only the read, write and
  execute bits and sticky (`0o1777`) are applied, to files and directories, also when
  an omitted mode copies the mode of the replaced file. kitty applies the low twelve
  bits. A setuid file from a remote host would run as the local user.
- **No `kitty-1` public-key bypass.** Only the spec's `sha256:` scheme exists. kitty's
  own kitten sends only `kitty-1` and needs `KITTY_PUBLIC_KEY`, which freminal does not
  set, so `kitten transfer -p` stops with an error before it sends anything. A `sha256:` value
  that does not match is refused without a prompt, as in kitty; any other scheme, or a
  `pw` when no password is configured, shows the prompt (kitty refuses without asking
  in the latter case; asking is the safer of the two).
- **Directory mode and modification time apply only to directories the session created**
  (kitty applies them to every `ft=directory` entry, so an existing `~/.ssh` could be loosened
  to 0777). An existing directory named by an entry is left exactly as it is. A directory
  counts as created when the session's own `mkdir` succeeded, whether for the entry itself or
  on the way to a deeper entry or a file, decided at that moment; one another process made
  first counts as existing. Intermediate directories that no entry names get no metadata, as before.
- **Bypass attempts are limited and a session id bypasses once** (kitty has neither limit).
  After three wrong `sha256:` values in one pane, every later `pw`, even a correct one, is
  ignored and the prompt is shown until the pane closes. A session id that has bypassed once
  cannot bypass again, so a captured `pw` cannot be replayed; at most 1,024 such ids are
  remembered and when that list is full no further bypass is granted. A wrong value with a
  reused id still counts. RIS and DECSTR reset neither.
- **The receive prompt resolves and marks every path** (`~` and HOME-relative names
  expanded, `..` normalised, the Windows mapping applied) and shows the whole list,
  up to 1,024 paths: a folder as read "and everything inside it", a symbolic link as
  sent as a link and not followed, anything missing or refused as skipped. Control and
  format characters are shown as visible escapes. A spec whose kind differs from what
  the prompt showed is refused at listing time with `ENOENT:Does not exist`. A data
  request is served only for an entry of this session's listing, opened without
  following its final component, with the listed (device, inode).
- **Error texts are fixed**, with no local path and no operating-system message
  (`freminal-trust-boundary`). The refusal is exactly `EPERM:User refused the transfer`;
  policy `off` is `EPERM:File transfer is disabled`; a consent request the budget
  refused is `EBUSY:Too many pending requests`.
- **A `send` reply to `file` omits `n` and `sz`** (kitty adds the local absolute path and
  the existing size) so no local path leaks.
- **Every listing failure is `ENOENT:Does not exist`**; kitty varies the code.
- **A requested directory that cannot be read fails its request** (`ENOENT:Does not exist`),
  as kitty refuses an unreadable root. A directory inside a requested one that cannot be read is
  listed as an entry with nothing below it and no error, which is what kitty does.
- **rsync is offered only for an existing file of at least 64 KiB** (kitty offers it for any
  existing file). A smaller file gets a plain `STARTED` without `tt=rsync` and the client sends
  the new content whole, which the specification allows. A small file's signature has tiny
  blocks whose hashes could be brute-forced offline to recover its content, and a cancelled
  transfer leaves no trace. The size is read from the opened file, not a separate stat.
- **Checks are made against path names, at the time of the check.** Confinement to home, the
  parent directory shown in a prompt, and a file's identity are each checked on a path and the
  path is used afterwards. A process running as the user could swap a path component between
  the check and the use. That is outside what the protocol guards against: the remote side
  cannot do it, and such a process already has your access. Where an identity is recorded, it
  is compared (a directory this session made is skipped for metadata if it has been replaced).
  Off Unix there is no file identity to compare.

Caps and resources:

- **Data chunks over 4096 bytes fail that file** with `EINVAL` (kitty does not check; the
  kitten never exceeds it).
- **At most 16 staged files are open at once per session**, and a temporary file is created
  on a file's first data packet, not at `STARTED`, so a 10,000-file transfer cannot
  exhaust the process's descriptors. A packet that would open a 17th fails that file with
  `EINVAL:Too many files`. kitty has no such cap; the kitten sends one file's data at a time.
- **rsync copy cap.** The signatures held in memory are capped at 64 MiB of signature
  stream for the whole pane, not per session: every receive session of a pane draws on one
  budget, takes what it holds from it when a signature's first packet arrives, and gives it
  back when that file's delta has been sent or failed, or when the session ends in any way.
  A packet that does not fit in what is left fails that file with `EINVAL:Signature too
  large`. The budget counts memory, not stream: each 20-byte entry of the stream is charged
  32 bytes, twice the 16-byte table entry it becomes (the entry vector's spare capacity can
  double what it uses while a signature is still arriving), and a part of an entry is charged
  at the same rate. The pane's worst case is therefore 64 MiB of budget, which is at most
  about 40 MiB of stream and at most 64 MiB of table. For a moment the table can be larger
  than that: while the entry vector grows, and when it is shrunk to fit at the end of the
  signature, the old and the new allocation exist together, about 48 bytes per entry (a
  16-byte and a 32-byte allocation). The budget does not count that peak, which lasts for
  one reallocation. A delta has no total byte cap, but the bytes it copies from the old file
  may not exceed 16 times the old file's size plus 64 MiB plus the literal bytes received;
  past that the file fails with `EINVAL`, the session's other files are unaffected, and
  sending that file again without deltas works. kitty bounds nothing. The kitten never declares a size on a send-direction
  `file` command, so there is no declared size to cap at, and its generator repeats a
  matched block as a separate op, so the allowance is needed for legitimate repetitive
  content.
- **Listing caps:** 10,000 files per send session, 1,024 requested paths and 100,000
  listing entries per receive session. The bytes the listings are charged are capped at 64 MiB
  for the whole pane, shared by its receive sessions: each admitted entry is charged its path
  bytes plus a fixed cost for its record and its slot in the path index (the size of the
  entry record plus 8 bytes, 136 bytes on 64-bit Linux), so many tiny names are
  cut by that cost and long paths by their text. The names of a directory the walk has read
  and not yet visited are charged too (their text plus the size of a slot in the name list, 24
  bytes on 64-bit Linux); the text goes back as each name is visited, the slots when the
  directory is done, and a name that does not fit cuts the directory as the entry cap does. A
  listing that is walked while others hold memory gets only the room that is left, and gives
  its share back when its session ends. A capped listing ends with `EINVAL:Too many files`
  instead of `OK`; kitty has no cap. The budget bounds the bytes charged (path text and the
  fixed per-entry and per-name costs), however many sessions hold one. The allocator's own
  overhead and the spare capacity of the lists come on top of it.
- **Queued replies are capped per session at 1,024 replies and 1 MiB** (the bytes counted
  are what the replies write, `5113;ac=...` without the OSC framing). This is the replies queued
  in answer to the client's commands, such as errors for a duplicate `fid` or a refused data
  request, while the program is not reading; listing entries, file data and signature and
  delta packets are written as they are produced and are not counted. Consecutive `PROGRESS`
  replies for one file are merged into the latest, since the size they carry is cumulative; a
  `PROGRESS` for another file, or any other reply between them, keeps them apart. A reply that
  would go over either cap is not queued and **ends the session with no reply**, as an idle
  one is ended: its prompt is withdrawn and its staged files are removed; the replies already
  queued are still written. Replies to a `send` or `receive` that starts no session have their
  own cap of 1,024 for the pane. kitty has no such cap.
- A large delta copy holds the pane's output (and pauses reads from the child) instead of
  blocking the thread; kitty applies each packet synchronously.
- **Reads never go under `/net` or `/misc`**, besides the prefixes writes refuse (`/proc`,
  `/sys`, `/dev`). These are the autofs defaults, where looking at a path can make the machine
  mount and contact another host. Such a path is matched on its text and on its resolved parent,
  and is shown as skipped. A destination is not refused there. kitty has no such rule.
- **A receive looks at its requested paths in batches before the user is asked.** Once every
  announced path has arrived, 32 paths are looked at per pump, with the pane yielding between
  batches, instead of all (up to 1,024) at once. The client hears nothing meanwhile, a command
  other than `cancel` is a protocol violation as while waiting for the answer, `cancel` ends the
  session, and each batch counts as activity so the session does not expire. The prompt (or, for
  a matching password, the `OK`) follows the last batch. kitty looks at nothing before asking.
- **When the program ends, file transfer ends with it.** On child exit, or when the read
  channel closes, the held file fails and its staged file is deleted (the destination is never
  touched), every file-transfer session of the pane ends through the one session-end path
  (prompts withdrawn, staged files, signatures and listings dropped), and OSC 5113 is ignored
  from then on (parsed, dropped, no reply). No new reply is sent for the ended sessions: the
  child is gone. Replies that were already queued drain to the closed PTY. The output that
  was waiting behind the held packet, and the bytes read after it, are then applied once, in
  order, so the program's last words still appear; no file transfer can hold again. If a
  graphics request holds output during the exit drain (possible only after the user changes
  `allow_kitty_file_transfer` meanwhile), its prompt is taken back and the output is applied at
  once. A held delta is never finished on exit,
  which bounds the work (kitty finishes every packet it received).

Wire and parsing:

- **Replies are unpadded base64**, with only the keys the kitten knows (`ac`, `id`, `fid`,
  `st`, `sz`, `tt`, `n`, `d`). The kitten decodes with `RawStdEncoding` and aborts on
  padding or an unknown key, although the spec's example is padded and says unknown keys
  are ignored. Input is accepted padded or unpadded.
- **A strict `safe_string`:** an invalid value is treated as absent (kitty strips the bad
  characters).
- A path with a NUL, or beyond 255 bytes per component or 4096 in total, is `EINVAL` (kitty
  lets the OS fail).
- A duplicate `fid` in a send session is `EINVAL` for that `fid`; the first is kept.
- **A packet the parser rejects (an unknown enum value such as `zip=gzip`) fails every file
  being received in the pane**, as a packet cut by CAN or SUB or over its cap does, with
  `EINVAL:Packet lost` (kitty logs the packet and goes on, so the file would complete from the
  packets that remain, missing the dropped one). Nothing is written over the destination.
- **`cancel` before `OK` replies `CANCELED`** (subject to `q`) and withdraws the prompt; kitty
  drops the session silently.
- **`finish` drops unfinished files**: their temporary files are deleted; kitty leaves partial
  files in place.
- **`q`:** the directory `OK` follows the spec (suppressed at `q>=1`); a receive listing's
  entries and closing `OK` are data and are never suppressed, as in kitty.
- **A hard link to an untransmitted `fid`**, or any link target that cannot be represented
  locally, is `EINVAL:Unknown link target` and nothing is created. A hard link names the file
  that landed at its target's path, so when a later file of the same transfer replaced it
  there, the link is to the later file, as in kitty.
- A reset (RIS, DECSTR) does not touch sessions, as in kitty; closing the pane or turning the
  policy off does.
- **Replacing a destination** (kitty also overwrites): the new content is staged in a temporary
  file beside the destination and renamed over it, so an existing symlink or multi-link file is
  replaced and never written through. When `prm` is omitted the replaced file's permission bits
  (masked as above) are kept, and a new file is `0600`.

Receive direction:

- **An absolute symlink's target is sent**, as kitty does (the spec says the client must not
  request one, but also that the terminal sends a symbolic link's target; kitty's kitten
  requests absolute ones and hangs if refused). Only the link's own text is read.
- A listed symlink's `d` is matched by its lexical target (kitty uses `realpath`); a chain of
  links, or `..` through a symlinked directory, gets no `d`, and the client creates the link
  from its text.
- One inode reached through two requested paths is listed twice as `regular`, not once plus a
  `link`.
- With HOME unknown the closing `OK` carries an empty `n`.
- An absolute name spelled with HOME's canonical form is treated as inside HOME.

Platforms:

- **Windows:** `/C:/` paths map to drive paths (UNC, device and drive-relative paths are
  refused); rsync is never offered (stable `std` has no link count there); permissions map to
  the read-only attribute (a file is read-only when the owner write bit is clear; on reading,
  `0o444`, plus `0o222` unless read-only, plus `0o111` for `exe`, `com`, `bat`, `cmd` and
  directories); a symlink target is sent with `/`; replacing a read-only file fails.
- Under S8C1T (8-bit C1 controls) replies are framed with 8-bit introducers, like every other
  reply of the handler.

### Session lifecycle notes

- A session is dropped silently (no reply) when it exceeds 10 sessions per direction or sits
  idle for 10 minutes; a reply that the terminal streams counts as activity, so a long download
  does not expire.
- Ordinary replies (DA1, CPR) may overtake queued paced chunks, which the protocol allows.
- Paced chunks are never dropped, and are never counted in `dropped_replies`.

### Reference data

`docs/vt/sequences/osc/osc-5113.toml`. The user guide is `docs/kitty-protocols.md`.

---

## Text sizing (OSC 66)

Reference for Task 104. The protocol draws text in a block of cells at a larger,
smaller or fractional size, or in an explicit number of cells: `OSC 66 ; metadata ;
text ST`. The earlier claim that OSC 66 collides with Contour's ColorScheme
notification was wrong: Contour does not use OSC 66 (its notification is
`CSI ? 996 n` / `?2031`). The spec's algorithm for splitting ordinary text into
cells is covered separately under "Splitting text into cells".

**Baseline: kitty 0.51.1** (`docs/text-sizing-protocol.rst` at that tag, read in
full on 2026-12-18; kitty master differs from it only by unreleased 1.0 material,
which is not implemented). freminal follows the spec text, and uses kitty's observable
behaviour only to decide what the spec leaves open (kitty is GPLv3 and freminal is
MIT, so its behaviour was read for what it does and nothing was copied). Where
freminal deliberately differs, the difference is listed under "Documented
differences from kitty and the spec (text sizing)" below.

### Wire format (text sizing)

```text
ESC ] 66 ; key=value : key=value ... ; text ST
```

- The metadata is `:`-separated `key=value` pairs; they follow the first `;` after `66`,
  and the text follows the next `;`, after the metadata, and may itself contain `;`.
  `ST` is BEL or `ESC \`.
- Keys: `s` scale 1 to 7 (default 1); `w` width in cells 0 to 7 (0: the terminal splits
  the text as ordinary text); `n` and `d` fractional scale, each 0 to 15, with `d > n`
  when non-zero; `v` and `h` alignment 0 to 2 (`v`: top, bottom, centre; `h`: left,
  right, centre).
- The text is escape-safe UTF-8, at most 4096 bytes. Metadata is capped at 256 bytes
  and 16 pairs, and the whole body at 4370 bytes (the metadata and text caps, plus the
  two `;` and an OSC number padded up to 16 bytes), so an
  over-long body is never buffered.
- Invalid input: an unknown key, a pair with no `=`, an empty or non-numeric value or
  a number that does not fit a `u32` drops the whole sequence. For a duplicate key the
  last one wins. A parseable out-of-range value is clamped (`s` to 1 to 7, `w`, `n` and
  `d` to their maxima, `v` and `h` to 2). An inconsistent fraction (`d <= n` with
  `d != 0`, or exactly one of `n` and `d` zero) is treated as no fraction. Empty text,
  or metadata with no text field (`66;s=2`, and the legacy `66;dark`), draws nothing and
  does not move the cursor. C1 controls and ill-formed UTF-8 in the text drop the
  sequence; the OSC layer has already removed C0 and DEL.
- No reply is sent. Support is detected with CPR: print `w=2` and `s=2` test strings
  and compare the three cursor positions.
- OSC 66 never updates the character REP repeats.

### Placement

- The text occupies a block `s*w` cells wide and `s` rows tall. With `w=0` the text is
  segmented as ordinary text, with no previous cell (a leading zero-width code point is
  dropped), and each cluster becomes its own block of its natural width times `s`, by
  `s` rows; zero-width clusters are skipped. With `w != 0` the whole text is one block.
  `s=1`, `w=0` with no fraction is ordinary text.
- The block is discarded if it is wider than the line (the left and right margins when
  DECLRMM is set) or taller than the screen or the scroll region the cursor is in.
- DECAWM set and the block does not fit on the line: it is drawn at the start of the next
  line. DECAWM reset: the cursor backs up to fit it. If the block does not fit below the
  cursor, the cursor's scroll region scrolls up by the missing rows first, and the block
  is drawn with its top row on the cursor's moved-up row.
- The cursor ends on the block's top row, `s*w` columns to the right. The current SGR
  attributes go to every cell of the block; backgrounds stay per cell.
- IRM inserts `s*w` blank cells on each row the block covers, with ICH's erase rule,
  and then draws.
- A scaled block (`s > 1`) on a row that is not single width (DECDWL, DECDHL) is
  ignored, and setting DECDWL or DECDHL on a row erases the scaled blocks on it.

### Overwriting

Text drawn over a block, ordinary or from OSC 66, follows the spec's four rules in
decreasing precedence:

1. A combining character joins the block's text (the block's previous cell is its
   rightmost top-row cell). VS15 after a natural-width two-column block halves it.
   VS16 and SARA AM / LAO AM widen only an `s=1` block with no explicit width; a block
   with `s > 1` or an explicit `w` never changes size. Only `s` counts as scaling, so a
   fraction does not stop an `s=1` block from widening, and the rule is the same
   whether the selector arrives in the same write or a later one.
2. Overwriting the top-left cell erases the whole block.
3. Overwriting any other cell of the top row turns the whole block into spaces.
4. Text that lands on a lower row of a block moves past the block's cells on that row
   first, whatever DECAWM says. With no room it wraps.

### Editing controls, scrolling and the screen

- ICH and DCH erase every tall block that meets the row at the cursor or to its right,
  and every single-row block split by the shifted cells. Under DECLRMM they also erase a
  block straddling the right margin.
- ECH and EL erase every block meeting the erased cells.
- ED 0, 1 and 2 erase every block meeting the region. ED 22 moves the old screen into
  scrollback with its blocks intact.
- IL and DL erase every block split by the line, and every block the shift pushes partly
  off the bottom of the screen.
- SU, SD, LF, IND, RI and the wrap scroll in a partial scroll region erase the blocks
  crossing the region's edges. On the primary screen a full-screen line feed (LF, IND,
  wrap) or SU, and a line saved from a region whose top is the first row, moves blocks
  intact, partly into the scrollback. On the alternate screen a full-screen scroll up
  discards its top rows, as it does for ordinary text, so a block it crosses keeps only its
  rows left on screen. A block pushed partly off the bottom by a scroll down is erased at
  once.
- One rule covers every control that erases or takes apart a block: the block is erased on
  every row it covers, its rows in the scrollback included, so a block straddling the top
  of the window leaves no part of itself in the history. The controls are the line moves
  (SU, SD, LF, IND, RI or the wrap scroll in a region, IL, DL, unscroll's plain scroll
  down and its restore); the cell edits (ICH, DCH, ECH, EL 0, 1 and 2, ED 0, 1 and 2, IRM
  insert, including the columns a block opens in insert mode and an OSC 66 block drawn in
  insert mode); ED 3, which drops the scrollback, for a block reaching from it onto the
  screen; DECDWL and DECDHL; the prompt that Reset Terminal puts back at the top of
  the cleared screen when shell integration has an open prompt; and text that takes a
  block apart, which does so on all its rows. For a block straddling the top of the window
  only a VS16-widened pair can reach it: ordinary text and OSC 66 meet only its lower
  rows, where rule 4 skips past it. Rows of the scrollback that the
  block does not cover are untouched, and a row above the first one the buffer still holds
  (the block's top was evicted) is skipped. A block wholly on the screen behaves as it
  always did. A block wholly in the scrollback is dropped by ED 3 with the rest of it. ED 22
  moves the screen into the scrollback with its blocks intact and erases none.
- The kitty specification (0.51.1) says only that these controls erase the character and is
  silent on the scrollback. Erasing the whole character is freminal's choice, consistent
  with "erase the character"; freminal does not claim kitty does the same.
- Cursor movement stays in single cells and may place the cursor on any cell of a block.

### Resize and reflow

- On any resize, a block larger than the new screen in either dimension is erased.
- A width-changing reflow keeps a block only if every one of its cells keeps its column,
  its rows land on consecutive new rows in order, and it fits. Otherwise it is erased on
  every row, to default blanks.
- On the alternate screen, a width shrink erases blocks crossing or beyond the new edge
  and a height shrink erases a block split by the dropped rows. A primary-screen height
  change is a scroll and keeps blocks.

### Copy, search and links

A selection, linear or rectangular, that covers any cell of a block includes the whole
block: the highlight covers every row and column of it, and its text is copied once, where
the selection first reaches the block in reading order (its top-left cell, when that is
selected). A block whose top row has been evicted copies nothing.
A block that did not fit and moved whole to the next line leaves the columns it skipped
unwritten; copying the wrapped line adds no spaces for them, as for a wide character that
wrapped, and a double-click word continues over that wrap. The same columns left by an
erase cannot be told apart from them, so they are treated alike.
Search and URL detection see a block's text once, at its top-left cell; a match covers
the block's top row, and a URL inside a block is one link. The multiple-cursors extras
stay per cell.

### Rendering

- A block's text is shaped as one run per font face (a cell's face comes from its first
  code point, as in ordinary rows), all sharing one block frame that carries the sizing.
  Each glyph is rasterised at the size it is drawn, `max(1, round(ppem x s x n/d x
  shrink))`. Glyphs narrower than one pixel are dropped, and each base keeps at most 8
  marks, so drawing a block costs no more than its width in pixels allows. Sizes follow
  the configured font size, so a font change resizes blocks.
- Each row of a block draws its own slice of the glyphs, shifted up by the row's offset
  within the block and clipped to that row's cells, so a bounded rebuild of one row
  redraws only its slice and the slices tile.
- With a fraction (`n < d`), `h` places the text's rendered width and `v` the scaled line
  box inside the block. Without a fraction, `v` and `h` are ignored. Text that fits sits
  at the block's top left; shrunk text sits at its left, centred vertically.
- Text whose natural width at the fractional scale exceeds the block's width is
  shrunk uniformly on both axes. Colour emoji are fitted to the block and never
  enlarged; box-drawing and block-element glyphs stretch over it; backgrounds and
  decorations stay per cell.
- A block's glyphs are clipped to the block, slice by slice. Unscaled cells still clip at
  the cell, so overflow into the row above is never drawn; a program that needs tall
  stacked marks can use `s=2`.
- A block's damage is the union of its rows, through row epochs; it adds no
  full-repaint trigger.

### The large cursor

When the main cursor is on any cell of a block it covers the block: a block cursor every
cell, a bar the first column of every row, an underline under the last row at full
width, and the unfocused hollow cursor outlines the whole block. Steady, blinking and
hidden cursors follow the usual rules, and cursor damage is the block's rectangle.

### Documented differences from kitty and the spec (text sizing)

Freminal follows the text of kitty v0.51.1's spec, and uses kitty's behaviour only to decide
what the spec leaves open. These are the deliberate departures.

Where freminal differs from kitty:

- **Alignment values above 2.** `v` or `h` above 2 is clamped to 2 (centred). Kitty treats `v=3`
  as top and `h=3` as right.
- **Malformed text.** C1 controls or ill-formed UTF-8 in the text drop the whole sequence, and
  kitty draws what is left. C0 and DEL never reach the parser in either terminal, so
  `66;;a\x01b` draws "ab" in both.
- **Long text.** Text over 4096 bytes drops the whole sequence. Kitty has no 4096-byte limit,
  but with `w` set it keeps only the first 24 code points.
- **Text wider than `w`.** It is shrunk uniformly until it fits, and centred vertically in
  the block. Kitty draws it at full size and clips it. The spec allows either.
- **A block pushed off the bottom.** When SD, RI or IL pushes part of a block off the bottom of
  the screen, freminal erases it at once. Kitty leaves it drawn, clipped, until the next line
  scrolls in.
- **Reflow.** A width-changing reflow erases a block unless every row keeps it in the same
  columns. Kitty moves whole blocks.
- **The large cursor.** It is drawn on any cell of a block, as the spec says. Kitty draws it only
  on the top-left cell. When the window is unfocused, freminal outlines the whole block and
  kitty outlines one cell.
- **Double-width lines.** Kitty has no DECDWL or DECDHL. Freminal ignores a scaled block written
  on a double-width line, and a double-width line erases blocks that touch it.
- **A limit on block text held at once.** Block text longer than an inline cluster is stored in
  the pane's cluster table, which has a 256 KiB budget for block text. Texts no row on either
  screen or in scrollback holds any more are freed on the idle tick under pressure and after a
  refusal, so a program that keeps redrawing a block with changing text, such as a clock with an
  explicit width updating every second, does not use the budget up. Only when more distinct
  block text than the budget is held on screen and in scrollback at once is a new long block
  text refused for room. The block is then still placed: it keeps its width, rows, scale and
  alignment, the cursor moves as for a stored block, and U+FFFD is drawn as its text, the
  fallback an over-long grapheme cluster gets. The U+FFFD is stored in the cell, so freeing
  room later does not restore it: only blocks drawn afterwards keep their text. A text refused for itself (over 4096 bytes, a C1
  control, invalid UTF-8) is still discarded. Blocks already on screen keep drawing. Kitty has
  no such limit.

Where freminal follows kitty rather than the spec text:

- **A combining mark at the start of OSC 66 text** is dropped. The spec's overwrite rule 1 would
  add it to a block just before the cursor.
- **A combining mark after a block's lower row** is dropped. Rule 1 would add it to the block.

- **A VS16 that widens a cell into a lower row of a block** turns the whole block into
  spaces, as rule 3 does for the top row, instead of skipping it as rule 4 would. The
  specification does not cover widening into a neighbouring block.

One undefined term, settled for freminal: only `s > 1` makes a cell "scaled" for the VS16 and
SARA AM / LAO AM widening rules. A fraction does not count, so an `s=1` block with no explicit
width widens.

Not implemented: kitty master's unreleased 1.0 additions (the partial-draw keys `x`, `y`, `c`
and `r`, a rewritten IL rule, spacing-mark widening beyond two columns and bidi).

### Where it lives (text sizing)

- **Types:** `freminal-common/src/buffer_states/text_sizing.rs` (`TextSizing`,
  `MulticellGeometry`, the limit constants) and `multicell_span.rs` (`MulticellSpan`).
- **Parser:** `freminal-terminal-emulator/src/ansi_components/osc_text_sizing.rs`, with the
  body cap in the OSC layer (`OscLimit::TextSizing`).
- **Handler:** `freminal-terminal-emulator/src/terminal_handler/text_sizing.rs`.
- **Buffer:** `freminal-buffer/src/buffer/multicell/` (placement, the editing and scroll
  erasures, `resize.rs`), the overwrite rules in `Row::cleanup_wide_overwrite` and
  `buffer/attach.rs`. Each covered cell is `CellRole::Multicell(MulticellGeometry)`, and
  the cell with `dx == 0` holds the text. Multicell text has its own 256 KiB budget in
  the cluster table.
- **Snapshot:** `TerminalSnapshot::multicells` is an optional `Arc<[MulticellSpan]>`,
  cached on the row epochs, which compare each row's spans.
- **GUI:** `freminal/src/gui/shaping/block_runs.rs` (runs and pixel sizes),
  `renderer/vertex/block_glyphs.rs` (the row slices) and `renderer/vertex/cursor_block.rs`
  (the large cursor).
- **Exerciser:** `test-scripts/text_sizing.sh`.
- **Reference data:** `docs/vt/sequences/osc/osc-66.toml`. No terminfo capability
  describes OSC 66.

---

## Clipboard (OSC 5522 and OSC 52)

Reference for Task 146. OSC 5522 reads and writes the clipboard in any data type; mode `?5522`
turns pastes into paste events. The task also hardened OSC 52.

**Baseline: kitty 0.51.1** (`docs/clipboard.rst` at that tag, with master and the paste-events
specification of 2026-08-04). Master differs in one paragraph, a new `type=write` silently
replacing one in progress, which 0.51.1 already does. kitty's code was read for behaviour only
(clean room). Where the spec is silent freminal follows kitty's observable behaviour; where it
differs, the difference is listed below with its reason.

### Clipboard wire format

```text
OSC 5522 ; key=value : key=value ... ; base64-payload ST
```

- `type`: `read`, `write`, `wdata`, `walias`. An unknown type is ignored with no reply. Unknown
  keys are ignored; a repeated key keeps its last value. Replies echo `id` (kitty).
- `mime`, `name` and `pw` are strict padded base64, and so are the payloads: a read's list, a
  `walias` list and the data of a type. Strict means canonical: nothing may follow a closing `=`
  and a type's data must end on a complete, fully padded quantum. A write's data may arrive in
  chunks of any length (the chunks are decoded as one stream), but its end is checked, and a type
  that ends short or has data after its padding is `EINVAL`. An unpadded read is ignored.
  `loc=primary` (only that exact value) selects the PRIMARY selection; anything else is the
  clipboard.
- A write is `type=write`, then `wdata:mime=` packets per type (the concatenation of a type's
  packets is decoded, so a packet need not be a multiple of 4), `walias` packets at any time
  (`mime` is the target, the payload a whitespace-separated list of aliases), and an empty `wdata`
  to end. The reply is `DONE` or an error status.
- A read is `type=read` with a whitespace-separated list of MIME types in base64 (any ASCII
  whitespace separates names: space, tab, newline); the payload `Lg==` (the base64 of `.`) lists
  the types, with no prompt. Replies: `OK` (with `loc=primary` for PRIMARY),
  `DATA:mime=` packets of at most 4096 raw bytes, each padded, one type after another, then
  `DONE`. The reply layout is `type=read:status=S[:loc=primary][:id=][:mime=][:pw=][;payload]`,
  and for a write `type=write:status=S[:id=]`, both framed by the handler (S8C1T-aware, never
  tmux-wrapped) and written in stream order.
- The listing is the distinct types joined by single spaces, with a trailing `\n` when not empty,
  sent as `mime=Lg==`; an empty selection is still one empty `DATA`, so the reply is `OK`, one
  empty `DATA:mime=Lg==`, `DONE`. `text/plain;charset=utf-8`, `UTF8_STRING`, `STRING` and `TEXT` are
  reported as `text/plain`; a read of `text/plain` tries, in order, `text/plain;charset=utf-8`,
  `text/plain`, `UTF8_STRING`, `STRING`, `TEXT`. A `text/plain` write is also offered under the
  text spellings the backend offers.
- A requested type the clipboard does not hold is omitted; with none available the reply is `OK`
  then `DONE`. "Does not hold" means the backend said the type is empty, unsupported or not
  offered (`Empty`, `Unsupported`, or a failure of kind unsupported, not representable, content
  not available or conversion failure), or that it is over the 64 MiB read limit. A read that
  _failed_ in a way that may pass (a timeout, backend unavailable, no input serial, the clipboard
  occupied or another backend failure) is not an absent type: the whole read is answered `EBUSY`
  and no data is sent, so a program never mistakes a failed read for a missing type.
- Status codes: writes `DONE`, `EINVAL`, `EFBIG`, `EIO`, `ENOSYS`, `EPERM`, `EBUSY`; reads `OK`,
  `DONE`, `ENOSYS`, `EPERM`, `EBUSY` and no other status (an invalid read is ignored, not
  answered; a selection that cannot be listed or read right now is `EBUSY`).
- Mode `?5522`: `CSI ? 5522 h` and `l` set and reset it, DECRQM answers 1 or 2 (a terminal
  without it answers 0 or 4, which is how a program detects the protocol), XTSAVE and XTRESTORE
  keep it, and RIS and DECSTR reset it. Turning the mode off, by `CSI ? 5522 l`, RIS, DECSTR or
  an XTRESTORE that restores it off, drops every live paste password and any paste event held
  (see below).
- **Paste events.** While the mode is set, a paste action (the binding, the menu, the context
  menu, a middle click that pastes PRIMARY) sends the program, instead of text and with no
  bracketed-paste markers, three unsolicited packets: `OK` (`loc=primary` for PRIMARY), one
  `DATA` with `mime=Lg==` carrying the listing, and `DONE`, none with an `id`, each with the same
  `pw`. A read carrying that `pw` and a `name` is served once without a prompt. The smart paste
  guard does not run for such a pane. In a broadcast paste, a pane with the mode off gets text.
  An empty or unlistable selection still sends the event, with an empty listing (one empty
  `DATA:mime=Lg==`). The password reads the selection as it is when the read happens, not as it
  was when the paste was reported (the spec's behaviour; the 60 s lifetime bounds it). A paste
  event has no `id`, and paced streams take turns, so one that arrives while a read reply is
  streaming is held and sent when that reply has ended, its three packets together. At most one
  event is held: a newer paste replaces it, since the newer paste's password is the current one.
  A paste event that arrives while another paste event is still being sent is held in the
  same way. Turning the mode off drops a held event. The same holds the other way: a read answer that
  becomes ready while a paste event is still being sent waits, whole, until the event's `DONE`
  and is then sent (the read is not dropped, and the pane stays busy for further reads).
- **Statuses are queued, never lost to a stream.** Every `OSC 5522` status (a read's `EPERM`,
  `EBUSY`, `ENOSYS`, and a write's `DONE` or error, including the one the GUI answers) is one
  packet in a per-pane queue, written through the paced path, which retries when the PTY
  writer has no room, like the streamed packets. A status that comes due while a read reply or
  paste event is being sent is sent after it, in order, so it does not land inside the stream.
  Once 17 are waiting, those waiting are written at once, taking turns with the stream, so a
  program that sends that many requests during one stream still gets its answers (possibly
  inside the stream); a later one waits again. A status is written before a following DA1, as
  every reply is, except while a read reply or paste event is streaming (the status waits for
  it by design) and while the program has stopped reading its replies (the status waits for
  room, and a DA1 can be queued first). Past 4,096 waiting a status is dropped and counted with the other
  dropped replies; only a program that has stopped reading its replies can reach that. While
  statuses are being written, a new read reply or paste event waits for them, the same way.
- **Reads take the types one at a time.** A selection backend serves only a few reads at once
  (X11 four, macOS a queue of sixteen) and fails the rest at once, which would leave the later
  types out of the answer as if the selection lacked them. A read of several types asks the
  backend for the next type when the answer to the one before arrives. The 64 MiB total is kept
  as a running total: a type that would pass it is omitted, and no type after it is read
  (nor after the total reaches exactly 64 MiB). A read thus transfers at
  most the budget plus one type. The windowing read API has no per-read size limit, so one type is still
  held in memory up to the backend's own cap before it is checked against the remaining budget.
  The one-at-a-time rule is per pane; the backends' limits are global (X11 serves four reads
  at once), so a read that is refused because other panes or OSC 52 queries hold every slot
  fails with `EBUSY` as above, and the program can try again.

### Consent and policy

- Reads: `[security] kitty_clipboard_read = "ask" | "off"` (default `ask`), independent of
  OSC 52's `allow_clipboard_read`. A read is never silent, except the listing, a session
  allow-list match and a paste-event password. `off` refuses every read and the listing with
  `EPERM`. The policy is checked again after the user answers, before the read goes to the GUI,
  and once more when the GUI's answer arrives: a policy switched off while the GUI had the read
  is `EPERM` and nothing of the clipboard is sent.
- The prompt (Task 133's) names the requester by tab and pane position; `name` appears only on a
  separate line marked as claimed by the program, never checked, and sanitised.
- "Allow for this session" is offered only when the read carries a non-empty `pw` and a `name`.
  It stores the SHA-256 of `pw` together with the location the prompt named (CLIPBOARD or
  PRIMARY), compared in constant time, for the pane's life; at most 64 entries (the oldest is
  forgotten); RIS and DECSTR keep it; it is never persisted. A read with a stored `pw` and a
  `name` for the same location skips the prompt; the same password asked for the other location
  prompts.
- Writes follow `allow_clipboard_write` (OSC 52's policy) with no prompt; `EPERM` when it refuses
  the pane. The policy is evaluated when the write ends, so a write is not lost if permission
  arrives before all its chunks.

### OSC 5522 size and count limits

| Limit                               | Value and effect                                                   |
| ----------------------------------- | ------------------------------------------------------------------ |
| OSC body                            | 64 KiB; a larger or CAN/SUB-cut packet is dropped (see below)      |
| Write total, across types           | 64 MiB; one byte over is `EFBIG`, the rest of the write is ignored |
| Types or aliases in one write       | 64; more is `EFBIG`                                                |
| Read, one type                      | 64 MiB; a larger type is omitted and logged without payload        |
| Read, total                         | 64 MiB across the types of one read; a type past it is omitted     |
| Reads in flight per pane            | 1; the types of a read are asked for one at a time                 |
| Types requested in one read         | 64; the first 64 distinct usable names are kept, the rest omitted  |
| `id`                                | 256 characters after stripping                                     |
| MIME name                           | 256 printable ASCII characters                                     |
| Metadata keys per packet            | 16                                                                 |
| Paste-event passwords alive         | 8 (the oldest is dropped); each lives 60 s                         |
| Session allow-list entries per pane | 64                                                                 |
| Listing entries (GUI side)          | 1024                                                               |

### Documented differences from kitty and the spec (OSC 5522)

1. **An over-cap or cut packet aborts a write with `EINVAL`.** A packet over the 64 KiB cap, or
   one cut by CAN or SUB, loses its data, so the write cannot complete intact. With no write in
   flight it is ignored. kitty has no limit below its own (about 256 KiB) and no such abort.
   freminal does not reject a `wdata` over 4096 raw bytes: that rule binds the sender.
2. **A metadata item with no `=` aborts a write in flight with `EINVAL`.** kitty drops the packet
   silently, which would leave a hole in the data. With no write in flight it is dropped.
3. **`type=write` with invalid base64 in `mime`, `name` or `pw` gets `EINVAL`.** The spec says a
   rejected write is aborted with `EINVAL`; kitty ignores the packet. On `wdata` and `walias` both
   abort; on `read` the packet is ignored.
4. **`walias`, or `wdata` with data, without `mime` aborts with `EINVAL`** (the spec: a missing
   MIME type).
5. **`EBUSY`, not `EPERM`.** kitty 0.51.1 never sends `EBUSY`: a second read while a prompt is
   open gets `EPERM`. freminal sends `EBUSY` for a second read in flight on a pane, and for a
   consent request that was not asked (the report budget or prompt queue is full), because both
   are temporary and nobody refused. A second finished write while one is still being applied is
   also `EBUSY` (one outstanding per pane). That is the reverse of master's "the newer write wins"
   rule.
6. **The listing is chunked at 4096.** kitty sends it as one packet; this only differs for a list
   longer than 4096 bytes.
7. **`id` is cut at 256 characters**, kitty's at 512. The stripped set is the same.
8. **More than 64 requested types:** the first 64 are kept and the rest omitted. (The write side
   answers `EFBIG`; the spec has no `EFBIG` for reads.)
9. **Caps.** kitty caps writes at `clipboard_max_size` (default 512 MB) and has no read cap.
   freminal uses 64 MiB (the spec's minimum) for writes, and for reads both per type and in
   total. A write over it is `EFBIG`; a read type over it is omitted.
10. **`kitty_clipboard_read = "off"` refuses the listing too** (`EPERM`). kitty has no such
    option.
11. **A GUI-answered read can arrive after a following DA1.** A reply the PTY thread writes itself
    (an error) is ordered before a DA1 sent behind the request, with the two exceptions of the
    status rule above (statuses are queued, never lost to a stream): while a read reply or paste
    event is streaming in the pane, and while the program is not reading its replies. The listing and a granted read are
    produced by the GUI and can arrive after it, as OSC 52 queries do; ordering them would mean
    holding DA1, which changes an existing reply.
12. **An in-flight read survives RIS and DECSTR.** Like every paced stream and consent request, a
    reset does not truncate it. RIS drops a write in flight without a reply; DECSTR keeps it.
13. **A text-only backend answers `EIO` at once for a non-text write type** and discards the write.
    A read omits non-text types.
14. **PRIMARY where there is none** (macOS and Windows): `ENOSYS` to a read, to a `.` listing and
    to a `type=write`, the last at once, before any data (the rest of that write is ignored). As
    in kitty.
15. **The paste-event password** is 16 random bytes in base64, scoped to the location, single use,
    valid for 60 s, and only honoured when the read carries a `name`; only a read consumes it (a
    refused read, the listing and a read for the other location leave it). kitty's is a UUID with
    no scope, no timeout and no `name` check. The ancillary specification asks for the scoping and
    expiry. With `kitty_clipboard_read = "off"` a paste stays an ordinary text paste, since the
    program could never read the data.
16. **The requester is shown by tab and pane, never by `name`** (the unreleased kitty fix only
    strips control codes from `name` and still shows it).
17. **No toast for a 5522 write**, unlike OSC 52's "wrote N bytes".
18. **A raw `.` read payload lists the types** as well as `Lg==`. That is an extension; kitty
    ignores the raw form.
19. **A zero-length type is sent as one empty `DATA`**, so the program sees that the type exists;
    kitty sends none for it.
20. **A listing that fails answers `EBUSY`.** The spec allows a read only `ENOSYS`, `EPERM` and
    `EBUSY`, and a listing that could not be made is temporary. `ENOSYS` stays for a backend that
    cannot list at all.

### Documented differences from kitty and xterm (OSC 52)

1. **`q` and `0`–`7` are recognised and dropped** (differs from xterm, which has a secondary
   selection and cut buffers); freminal has neither. kitty drops them too. When no supported
   location remains, nothing happens.
2. **Each `Pc` character is read on its own, as in kitty.** `c` and `s` are the clipboard, `p`
   PRIMARY; duplicates collapse; an empty `Pc` is the clipboard. A write goes to every location
   named. xterm echoes the normalised `Pc` with the data of the first selection that answers.
3. **One reply per location**, in the order named, each with `c` or `p` (so `s` replies as `c`).
   `OSC 52 ; c ; ?` is byte-identical to before.
4. **Empty data clears** the location (xterm and kitty agree).
5. **Binary data is written unchanged** as `text/plain` bytes. A backend that can only carry text
   ignores a write whose bytes are not valid UTF-8, with a payload-free debug line; they are
   never replaced with U+FFFD. Queries read text.
6. **Invalid base64 discards the write** (a bad character, misplaced padding or a dangling single
   character), as kitty does; xterm skips invalid characters. Trailing padding is optional.
   OSC 5522's strict rule does not apply here.
7. **All-digit payloads are data.** A payload such as `1234` was once lost to the numeric token
   parser; the parameters are now taken from the raw body.
8. **A PRIMARY selection the platform lacks** gets an empty reply to a query and ignores a write.
9. **A query can be answered after a following DA1** (see difference 11 above).
10. **Caps:** a write over 1 MiB decoded is dropped whole; a reply is cut at 100 KiB.

### Platform backends

Each backend reports truthfully whether it carries any MIME type or text only; the protocol layer
answers from that.

| Platform                        | Types        | PRIMARY | Notes                                                                                                                                                                                                                                                                          | Verified                                                        |
| ------------------------------- | ------------ | ------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------- |
| Wayland (freminal's own guest)  | any          | yes     | A foreign offer's names are bounded at 1024. A copy made through the fallback (no serial or focus) carries the plain-text form only.                                                                                                                                           | Live test under headless sway                                   |
| Wayland (data-control fallback) | text only    | yes     | Through arboard, used when the guest cannot start.                                                                                                                                                                                                                             | Unit tests                                                      |
| X11                             | any          | yes     | Own selection owner on `x11rb`: `TARGETS`, INCR both ways (256 KiB chunks, 8 concurrent, 2 s stall), clipboard-manager handoff at exit (500 ms). `STRING` and `TEXT` are read but not offered (ICCCM defines them as Latin-1). New atom names are budgeted at 256 per process. | Live test under Xvfb                                            |
| macOS                           | mapped types | no      | `NSPasteboard` through a MIME-to-UTI map (`text/plain`, `image/png`, `text/html`, `text/rtf`, `image/tiff`, `application/pdf`; other names as a reversible private type; a foreign UTI is listed as itself).                                                                   | Live test in CI                                                 |
| Windows                         | any          | no      | `clipboard-win`: `CF_UNICODETEXT`, registered `PNG` and `HTML Format`, other names registered by name (256 distinct names per process). HTML reads back as the CF_HTML document, not byte-identical.                                                                           | Live test in CI                                                 |

The maintainer's manual check with `kitten clipboard` and paste events passed: verified by the
maintainer on 2026-12-21 on the 0.13.3 build. The live tests also run on the hosted macOS and
Windows CI runners on every pull request.

---

## Color control (OSC 21) and the colour stack

Reference for Task 144. kitty's color-control page defines one escape code, OSC 21, that
sets, resets and queries the terminal's named colors and palette entries, and the
color stack that saves and restores them. The stack has two spellings: kitty's own
OSC 30001 and OSC 30101, and xterm's `CSI Ps # P`, `CSI Ps # Q` and `CSI # R`
(XTPUSHCOLORS, XTPOPCOLORS and XTREPORTCOLORS), which kitty also accepts. Both families
work on one stack.

**Baseline: <https://sw.kovidgoyal.net/kitty/color-stack/>** (the "Color control" page) for
OSC 21, OSC 30001 and OSC 30101; xterm's `ctlseqs` for the three `CSI #` sequences.
kitty is GPLv3 and freminal is MIT, so kitty's behaviour was read for what it does and no
code was copied; xterm's source was read for observable behaviour only. Where the owning
specification is silent, kitty breaks the tie for its sequences and xterm for its own.
Each tie-break is listed in the differences below.

### Envelope (OSC 21)

```text
ESC ] 21 ; key=value ; key=value ; ... ST
```

`ST` is `ESC \` or BEL. A field is `key`, `key=value`, or `key=?`, and a sequence holds any
number of them. Fields are applied in order, and each query is answered from the state at
that field, so `foreground=white;foreground=?` reports white. An empty key is skipped, and a
value that does not parse as a color drops only its own field.

| Value                | Meaning                                                              |
| -------------------- | -------------------------------------------------------------------- |
| a color spec         | Set the key. Any spec `parse_color_spec` takes: `rgb:`, `#rrggbb`    |
| (bare key, no `=`)   | Reset the key to its default                                         |
| `key=` (empty value) | Make the key dynamic (see "Dynamic values")                          |
| `?`                  | Query the key                                                        |

A trailing `@alpha` on a color spec is accepted on every key and has meaning only for the
`transparent_background_colorN` keys (see "Transparent background colors"); on any other
key it is discarded.

### Keys

| Key                                | Meaning                                       | Dynamic (empty value)                  |
| ---------------------------------- | --------------------------------------------- | -------------------------------------- |
| `0` to `255`                       | A palette entry                               | Not allowed; the field is ignored      |
| `foreground`                       | The default text color                        | Not applicable; the field is ignored   |
| `background`                       | The default background color                  | Not applicable; the field is ignored   |
| `selection_background`             | The background of selected text               | The cell's own foreground (reverse)    |
| `selection_foreground`             | The text color of selected text               | The cell's own background (reverse)    |
| `cursor`                           | The block cursor's color                      | The color of the text under the cursor |
| `cursor_text`                      | The color of the text under the cursor        | The cell's background                  |
| `visual_bell`                      | The color of the visual-bell flash            | The usual flash (same as the default)  |
| `transparent_background_color1..7` | A color drawn at its own opacity              | Unsets the slot (differs from kitty)   |

A palette key is a decimal of at most three significant digits, and may carry leading
zeros (`007` is entry 7). Any other key, including kitty's own `url_color`, the scrollbar
colors and the tab-bar colors, is unknown.

### Replies

A query is answered with one `OSC 21 ; ... ST`, in request order, written in stream order
so it precedes the reply to a following DA1. It is S8C1T-aware and never tmux-wrapped
(`freminal-reply-path`).

- **One reply per sequence**, sent only when the sequence carries at least one query or
  one unknown key. A set or reset on its own is silent.
- **Colors are 8-bit `rgb:rr/gg/bb`**, as in the specification's example. (OSC 4 and
  OSC 10 to 19 replies stay 16-bit, as xterm's.)
- **A key with no single color** (dynamic, or `cursor_text` and `visual_bell` at their
  defaults) is answered `key=` with nothing after the equals sign.
- **An unknown key** is answered `unknown=<base64>` of the raw key bytes, unpadded, one
  field per unknown request field, in order. The key is never echoed as typed.
- **Palette entries and the other keys** answer the color freminal currently shows.
- **A palette key is echoed exactly as received.** The reply repeats the leading zeros the
  key had: `007=?` is answered `007=rgb:...`, `0=?` is answered `0=...` and `000=?` is
  answered `000=...` (a key of only zeros counts its last digit as the digit). The echo is
  bounded by the 16 KiB sequence cap.

### Limits

| Limit                       | Value   | Behaviour past it                                  |
| --------------------------- | ------- | -------------------------------------------------- |
| OSC 21 sequence length      | 16 KiB  | The sequence is dropped                            |
| Fields per sequence         | 512     | The rest is dropped (a `debug!` count is logged)   |
| Color stack depth           | 10      | A push onto a full stack is ignored                |
| Parameters of a `CSI #` seq | 16      | The rest is dropped                                |

A full 256-entry palette set in long `oklch()` form is about 7 KiB, well inside the cap.
OSC 30001 and OSC 30101 carry no body. OSC 21 text is never logged at warn level: an
unknown key is arbitrary text.

### The colour stack

One stack per pane, shared by the primary and alternate screens (a program that switches
screens keeps its saved colors), ten entries deep.

- **What an entry holds** is the overrides, not the effective colors: the palette
  overrides and every dynamic setting (default foreground and background, selection,
  cursor, `cursor_text` and `visual_bell`). A color that was at its default when saved
  is restored as "default", so it follows the theme in effect at the restore.
- **Push** (`CSI # P`, OSC 30001): with no parameter or 0, onto the top. A parameter from
  1 to 10 stores into that slot and leaves the stack pointer alone. Each parameter of one
  sequence is applied in order, an empty parameter counts as 0, and a parameter above 10
  is ignored. At most 16 parameters are examined, and a parameter that is not a plain
  decimal number makes the whole sequence ignored. A push onto a full stack is ignored.
- **Pop** (`CSI # Q`, OSC 30101): with no parameter or 0, restores the top and moves the
  pointer down; on an empty stack it does nothing. A parameter from 1 to 10 restores that
  slot without moving the pointer, and does nothing if it was never filled. A pop keeps
  the stored entry, so a later indexed restore of that slot still finds it. Parameters
  follow the same rules as for a push.
- **Report** (`CSI # R`): replies `CSI ? used ; last # Q`, as xterm does. `used` is the
  stack pointer, the 1-based slot of the top entry (0 when empty), so `CSI used # Q`
  restores the top entry; `last` is the greatest pointer a push without a slot has
  reached since the stack was last cleared, and a pop does not lower it. Parameters are
  ignored. The reply uses the 7-bit or 8-bit CSI introducer as S8C1T says. ctlseqs
  describes the reply as the current entry and the number of palettes stored, without the
  `?`; the `?` form is what xterm sends.
- **Restoring** goes through the same mutators as OSC 4 and OSC 10 to 19, so the screen
  repaints only if a color actually changed.
- **Reset:** RIS clears the stack and every color setting. DECSTR resets the palette and keeps the dynamic settings and the stack.

### Rendering (color control)

- **`cursor_text`** recolours the text under the main cursor only while it is drawn as a
  focused, visible, solid block. A fixed color is used as set; a dynamic one uses the
  cell's background, undimmed. With no override the text keeps its own color, so the
  default look is unchanged. A bar or underline cursor, a hollow (unfocused) cursor, the
  off phase of a blinking cursor, a hidden cursor, a cursor whose row is not on screen
  (scrolled back or folded) and a cursor over a text-sizing block recolour nothing.
- **`cursor`:** a dynamic cursor is drawn in the cell's text color (its foreground, with
  SGR 7 and DECSCNM composed by exclusive-or, as the cell itself is drawn).
- **Selection:** a fixed color keeps one background rectangle per row. A dynamic color
  draws the selected cells in reverse video, which splits the rectangle per run of cells
  with the same colors.
- **`visual_bell`:** a fixed color tints the flash, which keeps its usual fade; the
  default and dynamic settings keep the usual white flash. freminal does not choose a
  color from the screen colors for a dynamic bell.
- **Indexed images:** palette indices 250 to 253 of an indexed-color image (graphics
  protocol `f=8`/`f=16`) follow the selection, cursor and cursor-text settings: the graphics
  protocol falls back to the default foreground or background for a color that would be
  taken from a cell.
- **Damage:** a `cursor_text` change repaints only the rows of the cursor's old and new
  cells, never the whole window (`freminal-damage-model`).

### Documented differences from kitty (color control)

1. **A palette key with an empty value is ignored.** kitty resets entries 0 to 15 and
   stores a null color for 16 to 255. The specification says setting a palette entry to
   dynamic is not allowed.
2. **kitty-only keys answer `unknown=`.** `url_color`, the scrollbar colors and the tab-bar
   colors are not in the specification.
3. **`transparent_background_colorN=` (empty) unsets the slot.** kitty ignores an empty
   value. Freminal clears the slot instead, which also hides a colour configured in
   `[ui] transparent_background_colors`; a bare key restores the configured colour.
   See "Transparent background colors" below.
4. **OSC 12 on a dynamic cursor** answers the color shown on the cursor cell, and OSC 17
   or OSC 19 on a dynamic selection answers the theme color. xterm's reply format has no
   empty form. kitty answers black in both cases.
5. **A push onto a full stack is ignored.** kitty drops the oldest entry.
6. **DECSTR keeps the stack and the dynamic color settings.** kitty's soft reset clears
   them.
7. **`foreground=` and `background=` (empty) are ignored**, because the specification
   marks dynamic "Not applicable" for both.
8. **`@alpha` on a key other than `transparent_background_colorN`** is parsed and
   discarded, as kitty does; OSC 4 and OSC 10 to 19 still reject `@`.
9. **A dynamic `visual_bell` keeps the usual flash.** kitty chooses a color for it from
   the screen colors. The specification calls that effect advisory.

### Documented differences from xterm (color control)

1. **RIS clears the stack.** xterm keeps it. freminal clears it because RIS already
   resets every color override here, and a stack that survived would restore state from
   before the reset. kitty clears it too.
2. **An indexed push or pop leaves the stack pointer alone.** ctlseqs says "without
   pushing" and "without popping", and freminal follows it. xterm's code moves the pointer
   on both (`s->used = value` in `xtermPushColors`, `s->used = actual` in
   `xtermPopColors`), so `XTREPORTCOLORS` after an indexed operation reports a different
   `used` than xterm would.
3. **An explicit `CSI 0 # P` is a parameterless push.** ctlseqs says "since the default 0
   will push", and freminal follows it. xterm's code passes the literal 0 through and stores
   at `used` then sets `s->used = value`, so the pointer goes to 0 with `last` unchanged:
   after `CSI 0 # P` then `CSI # R`, freminal replies `?1;1#Q` and xterm `?0;0#Q`.

Where freminal and xterm agree: `XTREPORTCOLORS` answers `CSI ? used ; last # Q` with the
same `used` and `last` for pushes and pops without a slot; each parameter of a push or
pop applies in order; a parameter above 10 is ignored; and a pop keeps the stored entry.

### Color value encoding

`#RGB` and the other short forms treat the digits as the most significant bits, so `#3a7`
is `30/a0/70`: the specification says a value of fewer than 16 bits is the most significant
bits. A 6, 9 or 12 digit `#` form keeps the top byte of each channel. An `rgb:` channel of
1, 3 or 4 hex digits is scaled to 8 bits with rounding, `round(v * 255 / (16^n - 1))` in
integer arithmetic (`rgb:0ff/0/0` is `10/00/00`; `f` and `ff` are both full intensity); a
2-digit channel is its own value. An `rgbi:` channel follows the floating-point grammar
(optional sign, digits with an optional decimal point, optional exponent) and is clamped to
0 to 1; `inf`, `nan`, hexadecimal floats and an empty channel are rejected. The colour name
`debianred` is `215/7/81`. These apply to OSC 4 and OSC 10 to 19 as well.

### freminal current-state: color control — conformant (Task 144, v0.13.4)

- **Parsing** (`freminal-terminal-emulator/src/ansi_components/osc_color_control.rs`,
  `freminal-common/src/buffer_states/osc_color_control.rs`): the field split, the key and
  value forms, the 512-field cap and the 16 KiB sequence cap (`OscLimit::ColorControl`),
  producing `AnsiOscType::ColorControl`. `CSI # P/Q/R` are routed by
  `ansi_components/csi_commands/xtcolors.rs`; OSC 30001 and 30101 are `AnsiOscType::PushColors`
  and `PopColors`.
- **Handling** (`terminal_handler/color_control.rs`, `color_stack.rs`, `color_state.rs`):
  `handle_osc_color_control` applies items in order and builds the one reply;
  `ColorStack` is the depth-10 stack; `ColorState::set_setting` and the pop restore
  invalidate `ResolvedColors` only on an effective change. `reset.rs` clears the stack on
  RIS and keeps it on DECSTR.
- **Types** (`freminal-common/src/colors/`): `ColorSetting` (`Default`, `Fixed`, `Dynamic`),
  `DynamicColorSlot` (now with `CursorText` and `VisualBell`), `CellRelativeColor` for the
  reverse-video selection.
- **Rendering** (`freminal/src/gui/renderer/vertex.rs`, `image_palette.rs`,
  `freminal/src/gui/terminal/widget.rs`): `cursor_text` and dynamic cursor in the vertex
  builders, the selection runs, `bell_overlay_color` for the flash, and indices 250 to 253
  of an indexed image.
- **Tests:** the parser, handler and stack unit tests beside each module, the dispatch
  matrix in `freminal-terminal-emulator/tests/csi_dispatch_matrix.rs`, vertex-level tests for
  each rendering form, and the `terminal_state` fuzz target with a reply-grammar oracle and
  a stack-depth oracle (`fuzz/src/color_control.rs`).
- **Capabilities:** no terminfo or XTGETTCAP capability describes OSC 21 or the stack, and DA1
  does not change.
- **Transparent background colors:** see the next subsection.

### Transparent background colors

The seven keys `transparent_background_color1..7` name colours drawn at their own opacity.
The set is also configured by `[ui] transparent_background_colors` (an array of
`color@opacity`, at most 7; a colour listed again replaces the earlier entry's opacity in its
slot; an entry with an invalid colour or an opacity that is not a number is skipped with a
warning).

- **Set:** `key=colour[@alpha]`. The alpha is clamped to -1..1, spaces around it are ignored,
  and a negative, absent or non-numeric alpha means "follow `background_opacity`" (in the
  config file a non-empty alpha that is not a number invalidates the entry, as in kitty).
- **Query:** `key=?` answers empty while the slot is unset, otherwise
  `rgb:rr/gg/bb@x.xxxx`; a window-following opacity is reported at the current
  `background_opacity`.
- **Unset and reset:** `key=` unsets the slot (hiding a configured colour); a bare `key`
  resets it to the configured colour. The index is ASCII digits whose value, leading zeros
  stripped, is 1 to 7 (`01` and `007` are slots 1 and 7, echoed as sent in a reply, as kitty's
  `parse_small_int` does); any other index is answered as unknown.
- **Stack and resets:** the colour stack saves and restores the slots; RIS clears them,
  DECSTR keeps them.
- **Drawing:** a cell whose effective background RGB matches a listed colour is drawn at
  that colour's opacity, only while `background_opacity` is below 1 (at 1 everything is
  opaque). A colour listed twice multiplies its opacities. Reverse-video (SGR 7) cells stay
  opaque; faint cells are drawn at half the listed opacity. With a background image (or an
  image placed below the background) listed cells blend over it; without one they show
  exactly their opacity.
- **Listed default background:** the whole pane background takes the listed opacity alone.
  kitty also multiplies it by the window opacity (a deliberate difference).
- **Panes that changed their background:** below full opacity, a pane whose background was
  changed by OSC 11 or DECSCNM shows exactly that colour at the configured opacity; the
  theme background no longer shows through.
- **Differences from kitty:** an empty value unsets the slot (kitty ignores it), and a listed
  default background uses the listed opacity alone.

---

## Future-version protocols (stubs)

These are decomposed at their own version's activation, against the code as it
then exists. Durable pointers only.

### Drag and drop — OSC 72 (v0.13.4, Task 105)

Spec marked stable upstream on 2026-06-12 (kitty issue #9984 closed); still blocked
locally by winit 0.30's DnD API. Spec: <https://sw.kovidgoyal.net/kitty/dnd-protocol/>.
