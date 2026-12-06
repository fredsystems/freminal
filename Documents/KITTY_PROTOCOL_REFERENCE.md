# Kitty Protocol Reference (freminal implementation notes)

Last updated: 2026-11-23 — Task 134 — new "Splitting text into cells" section:
how freminal splits ordinary text into cells under the kitty text-sizing
specification's algorithm (Unicode 17.0.0 generated tables, clusters that continue
across reads, the VS15 / VS16 / SARA AM width effects, the 256-byte cell cap, lossy
UTF-8 decoding), checked against kitty 0.51.0, and the four deliberate differences
from kitty. The roadmap table gains a row for it and the OSC 66 stub points at the
section. No other section changed.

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

**Superseded current-state sections.** The graphics and keyboard "freminal
current-state" sections predate the **2026-10-08 compliance audit** in
`PLAN_VERSION_130.md` ("Compliance audit (2026-10-08)"); the notifications and
pointer-shape sections were written after it. That audit found real spec deviations in every protocol freminal had claimed to
support, so statements here that a protocol is "implemented" or "done" describe
the feature surface that shipped, not conformance to the kitty spec. Where this
file and the audit disagree, the audit wins. Each protocol task in v0.13.x
refreshes its own section here as it lands; the notifications section was
refreshed by Task 138 and is current, as is the pointer-shapes section (Task 139).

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
    algorithm only; see "Splitting text into cells")
- Distilled from upstream as of **2026-07-05** (keyboard key tables reconfirmed
  during Task 101 and Task 114 — the functional-key codepoint table was
  re-checked against upstream when wiring the raw-winit delivery path),
  corresponding to kitty **~0.47.x**. The desktop-notifications section was
  re-distilled on **2026-10-12** against kitty **0.49.2**, and the pointer-shapes
  section was distilled on **2026-11-19** against the same baseline.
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
| Graphics protocol                       | v0.13.1   | 135, 136 (conformance and placement; 13, 100 shipped) | Filled in                                             |
| Keyboard protocol                       | v0.13.1   | 137 (conformance; 35, 101, 114 shipped)               | Filled in                                             |
| Unicode width and cell splitting        | v0.13.1   | 134 (text-sizing spec, algorithm part)                | Filled in; conformant                                 |
| Multiple cursors (CSI)                  | v0.13.2   | 103                                                   | Stub                                                  |
| Misc protocol extensions                | v0.13.2   | 141                                                   | Not covered                                           |
| Unscroll (`CSI Ps + T`)                 | v0.13.2   | 142                                                   | Not covered                                           |
| DECCARA / DECSACE                       | v0.13.2   | 143                                                   | Not covered                                           |
| Color control (OSC 21) and colour stack | v0.13.2   | 144                                                   | Not covered                                           |
| Shell integration compatibility         | v0.13.2   | 145                                                   | Not covered                                           |
| File transfer over TTY (OSC 5113)       | v0.13.3   | 102                                                   | Stub                                                  |
| Text sizing (OSC 66)                    | v0.13.3   | 104                                                   | Stub                                                  |
| Clipboard (OSC 5522)                    | v0.13.3   | 146                                                   | Not covered                                           |
| Drag and drop (OSC 72)                  | v0.13.4   | 105                                                   | Stub (stable upstream; blocked locally by winit 0.30) |

Colored/styled underlines shipped in Task 47 and were brought to full parity by
Task 140; the base kitty keyboard/graphics subsets are already shipped (Tasks 35, 13) and are covered here only where v0.11.0 extends them.

Shared foundation work for these tasks (CSI dispatch, wire infrastructure, reverse
path, screen-scoped state, colour foundation, consent prompt, Unicode width) is
Tasks 128–134; see `PLAN_VERSION_130.md`.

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

## Graphics protocol completion

Reference for Task 100, now implemented (v0.11.0). Task 13 shipped
transmit/put/delete/query and unicode placeholders; Task 100 added animation
(frame transfer/control/compose), image-number (`I=`) references, relative
placements (`P`/`Q`/`H`/`V`, incl. their parser keys), storage quotas +
eviction, compression (`o=z`), shared memory (`t=s`, POSIX + Windows),
source-rect crop (`a=p` `x/y/w/h`), delete-target correctness, `p=` in
responses, and z-index render ordering. A follow-up live-testing pass
(Tasks 100.11–100.20) fixed the end-to-end render path: animation/compose
repaint, relative-placement origin under scrollback, image persistence across
subsequent output, `C=1` on `a=T`, native-vs-explicit display sizing,
per-placement identity (coexisting placements of one image), the sub-cell
`X`/`Y` offset, and placement-scoped delete. See the "freminal current-state"
section below for the full done list; the graphics surface is complete (only
the `t=f`/`t=t` security-hardening note remains, not a Task 100 item).

### Envelope (graphics)

```text
ESC _ G <control-data> ; <base64-payload> ESC \
```

`ESC _` (APC) is `0x1B 0x5F`. Control data is comma-separated `key=value` pairs.
On chunked transfers (`m=1`), only the first escape carries the full control set;
subsequent chunks carry only `m` (and optionally `q`), plus `a=f` for animation
frames.

A bare ESC inside the APC (one not followed by `\`) ends it as if ST had
arrived: the control data and payload received so far are dispatched, and the ESC
starts a new escape sequence. kitty, and freminal before Task 147.8, keep the ESC
in the body. The chunk assembler grows under the 400 MiB total cap and never
reserves capacity past it, so a doubling `Vec` cannot transiently take about
twice the cap (Task 147.13).

### Control key table — meaning depends on the action

**This is the single most important table for Task 100.** Several key letters
mean completely different things depending on `a=`. Getting this wrong is the
main correctness hazard.

Action and global:

| Key | Values            | Default | Meaning                                                                                 |
| --- | ----------------- | ------- | --------------------------------------------------------------------------------------- |
| `a` | `t T q p d f a c` | `t`     | Action: transmit / transmit+display / query / put / delete / frame / animate / compose. |
| `q` | `0 1 2`           | `0`     | Suppress responses: `1` suppress OK, `2` suppress all.                                  |

Transmission (used by `a=t`, `a=T`, `a=f`):

| Key | Values      | Default | Meaning                                                   |
| --- | ----------- | ------- | --------------------------------------------------------- |
| `f` | `24 32 100` | `32`    | Pixel format: RGB / RGBA / PNG.                           |
| `t` | `d f t s`   | `d`     | Medium: direct / file / temp-file / shared-memory.        |
| `s` | u32         | `0`     | Image width (pixels).                                     |
| `v` | u32         | `0`     | Image height (pixels).                                    |
| `S` | u32         | `0`     | Bytes to read from file/shm.                              |
| `O` | u32         | `0`     | Byte offset to read from file/shm.                        |
| `i` | u32         | `0`     | Image id.                                                 |
| `I` | u32         | `0`     | Image number.                                             |
| `p` | u32         | `0`     | Placement id.                                             |
| `o` | `z`         | none    | Compression: `z` = RFC 1950 zlib (applied before base64). |
| `m` | `0 1`       | `0`     | More chunks follow.                                       |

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

| Key     | Meaning under `a=f`                                                                            |
| ------- | ---------------------------------------------------------------------------------------------- |
| `x` `y` | Destination origin (px) within the frame where the transmitted rect is written.                |
| `s` `v` | Width/height of the transmitted rectangle (transmit-group meaning).                            |
| `c`     | 1-based frame number whose data is the base canvas (`c=1` = root). Default: black/transparent. |
| `r`     | 1-based frame number to **edit** (patch into an existing frame). Default: create new frame.    |
| `z`     | Gap-to-next-frame (ms). `0` ignored, negative = gapless, default `40ms` (root default `0`).    |
| `X`     | Compose mode: default alpha-blend, `1` = overwrite.                                            |
| `Y`     | Background color as 32-bit RGBA integer for unspecified pixels. Default `0`.                   |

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

### Animation semantics summary

- `a=f` (frame transfer): pastes a (possibly partial, `x/y/s/v`) rectangle onto a
  canvas that is either a background color (`Y=`), a previous frame (`c=`), or an
  edited existing frame (`r=`), using alpha-blend or overwrite (`X=`). Sets the
  frame gap (`z=`). Chunkable like image transmit; subsequent chunks need `a=f` +
  `m`.
- `a=a` (control): client-driven step (`c=`), or terminal-driven run/stop (`s=`)
  with loop count (`v=`) and per-frame gap (`r=`/`z=`). "Loop N times then stop" =
  `v=N+1`. Stopping resets the loop counter. The root frame's gap must be set via
  this control (it defaults to `0`).
- `a=c` (compose): copies a pixel rectangle from source frame (`r=`, offset
  `X/Y`) onto destination frame (`c=`, offset `x/y`), size `w/h`, blend `C`.
  Errors: `ENOENT` (frame/image missing), `EINVAL` (out of bounds, or same-frame
  overlapping rects), `ENOSPC` (compose forced a full render past quota).

### Unicode placeholders

- Placeholder codepoint: **U+10EEEE** (UTF-8 `F4 8E BB AE`).
- Create a virtual placement first: `ESC _ G a=p,U=1,i=<id>,c=<cols>,r=<rows> ESC \`
  (or fold into `a=T`). The image should have been transmitted quietly (`q=2`).
- Image id lower bits ride in the **foreground color** (8-bit in 256-color, 24-bit
  in truecolor); the **most-significant byte** rides in an optional 3rd diacritic.
- Placement id rides in the **underline color** (0 = any virtual placement).
- Cell position: 1st diacritic = row (0-based), 2nd diacritic = column (0-based).
  `U+0305`→0, `U+030D`→1, `U+030E`→2, ... per `rowcolumn-diacritics.txt`.
- Missing diacritics inherit left-to-right from the previous placeholder cell
  (same fg+underline color) per the 3 inheritance rules.
- Virtual placements are only deletable via `d=` in `{i, I, r, R, n, N}`;
  positional deletes never touch them.

freminal already implements this (dedicated `unicode_placeholder.rs`, 297-entry
diacritic table, inheritance rules, tests). Task 100.3 mainly verifies conformance
and closes the `image_number` reference-by-number gap.

### Relative placements (implemented — Task 100.4)

Relative placements are part of the **graphics protocol proper**, transmitted in
the same `ESC _ G ... ESC \` APC envelope with `a=p` — they are _not_ a separate
CSI extension. `P`/`Q`/`H`/`V` are typed fields on `KittyControlData` (added in
foundation subtask 110.0) and are handled by a dedicated relative-placement path:
real-parent placements get cell-stamp positioning (recorded at place time);
virtual-placeholder parents get render-time position derivation. Error handling
(`ENOPARENT`, `ECYCLE`, `ETOODEEP` at depth ≥ 8, and `EINVAL` for a
virtual-relative parent) and cascade delete are implemented; the cursor never
moves for a relative placement (Task 100.4a/100.4b).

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

### Delete targets (`d=`)

Lowercase = delete placements only (keep image data); uppercase = also free image
data (if not referenced in scrollback). `x/y` are cursor-style 1-based cells.

| `d=`    | Deletes                                                    |
| ------- | ---------------------------------------------------------- |
| `a` `A` | All placements visible on screen.                          |
| `i` `I` | Images with id `i=` (optionally placement `p=`).           |
| `n` `N` | Newest image with number `I=` (optionally placement `p=`). |
| `c` `C` | Placements intersecting the cursor cell.                   |
| `f` `F` | Animation frames.                                          |
| `p` `P` | Placements intersecting cell `x=`,`y=`.                    |
| `q` `Q` | Placements intersecting cell `x=`,`y=` with z-index `z=`.  |
| `r` `R` | Images with id in `[x, y]` (added kitty 0.33.0).           |
| `x` `X` | Placements intersecting column `x=`.                       |
| `y` `Y` | Placements intersecting row `y=`.                          |
| `z` `Z` | Placements with z-index `z=`.                              |

When all placements for an image are gone and the uppercase form was used, the
image is deleted. Under quota pressure, images without placements are evicted
first. A delete received mid-chunked-upload aborts the partial upload.

### Transmission media (`t=`)

| `t=` | Medium                                                                                                                                                                                                                                    |
| ---- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `d`  | Direct — data in the escape payload (implemented).                                                                                                                                                                                        |
| `f`  | Regular file — implemented via `read_kitty_file`; hardened by Task 126.2 (see the security note below). `S=`/`O=` are not honoured for files (Task 135).                                                                                  |
| `t`  | Temp file — as `f`, then deleted only if the canonical path is inside a temp directory (`temp_dir()`, `/tmp`, `/dev/shm`) and contains `tty-graphics-protocol` (Task 126.2).                                                              |
| `s`  | Shared-memory object; read `S` bytes at offset `O`. POSIX: `shm_open`/`mmap`, then `shm_unlink`+close. Windows: `OpenFileMappingW`/`MapViewOfFile`, then unmap+close (no unlink; `S=` required). Payload = object name. Both implemented. |

Security (upstream spec): refuse device/socket/special files; may refuse
`/proc`, `/sys`, `/dev`. **freminal current state (Task 126.2):** the path must
be absolute UTF-8; it is canonicalised and refused under `/proc`, `/sys` or
`/dev` (except `/dev/shm`) before opening; it is opened `O_NONBLOCK |
O_NOFOLLOW` (unix), must be a regular file, and is re-resolved after opening
with its `(dev, ino)` required to match the opened handle; reads are capped at
400 MiB. Every failure is answered with `EBADF:Failed to read image file`.
A `t=t` deletion is bound to the file that was read: the entry is re-opened
relative to a parent-directory handle, its identity checked, then `unlinkat`
(unix). On Windows (Task 147.14) the deletion decision is made before the open: a
file that may be deleted is opened with `FILE_FLAG_DELETE_ON_CLOSE` and a share
mode that includes delete, checked to be a regular file by handle, read through
that handle and dropped, so the file deleted is the file read. A platform
difference remains, routed to Task 135: on Windows a marked `t=t` file is
deleted even when reading it then fails (for example over the size cap), while
on unix it is kept; Task 135 settles which is right against kitty's source.

### Responses and error codes

```text
ESC _ G i=<id>[,p=<placement>] ; <OK-or-ERROR[:detail]> ESC \
```

- `p=` is included in the response **only if** the request specified a non-zero
  `p=`. (freminal's `format_kitty_response_body` emits `p=<pid>` for non-zero
  placements as of Task 100; renamed from `format_kitty_response` and framed
  S8C1T-aware by `write_apc_response` since Task 129.13.)
- `q=1` suppresses OK; `q=2` suppresses all. Message is printable ASCII.
- An `a=p` naming an unknown image id is answered `ENOENT` and logged at
  `debug!`, because the client already learns of it on the wire; a client probing
  every frame no longer fills the logs (Task 147.13).

Named error codes: `ENOENT`, `EINVAL`, `ENOTSUP`, `ETOODEEP`, `ECYCLE`,
`ENOPARENT`, `ENOSPC`. Error form is `CODE:detail`; success is bare `OK`.

### Compression (`o=z`)

`o=z` marks the payload as RFC 1950 zlib-deflated (before base64). Decompress
before interpreting pixels/PNG. Valid for any `f=`. With PNG + compression,
provide `S=` (source data size). Implemented in Task 100 (RFC 1950 inflate
via `flate2`/`miniz_oxide`).

### Storage quotas

kitty's reference values (freminal should mirror as named constants unless a
reason to differ):

| Budget                  | kitty value        |
| ----------------------- | ------------------ |
| Base image storage      | 320 MB per buffer  |
| Animation frame storage | 5x base (~1600 MB) |

Eviction: LRU on overflow, preferring images without placements. The protocol
floor is "at least a few full-screen images"; the exact number is an
implementation choice.

### freminal current-state: graphics — implemented in v0.11.0 (Task 100)

- Relative placements: `P`/`Q`/`H`/`V` are typed fields on `KittyControlData`
  (110.0) and fully handled: real-parent cell-stamp positioning at place time,
  virtual-placeholder-parent render-time position derivation, `ENOPARENT`/
  `ECYCLE`/`ETOODEEP` (depth ≥ 8)/virtual-relative `EINVAL`, cascade delete, and
  the cursor never moves for a relative placement (Task 100.4a/100.4b).
- Animation `a=f` (frame transfer), `a=a` (control: run/stop/loop, current
  frame, per-frame gap), and `a=c` (compose) are implemented with the
  action-dependent key re-aliasing documented in the control-key table above.
  `InlineImage` carries a frame model (`frames`, `root_gap_ms`,
  `AnimationControl`); the GUI selects the current frame by wall-clock and the
  renderer re-uploads the texture on frame change (Tasks 100.2a/100.2b/100.2c).
- Image number (`I=`) reference-by-number is implemented: transmit records
  number→id in the image store; `a=p`/`a=f` resolve a bare `I=` to the
  newest-transmitted image with that number; the response echoes
  `i=<id>,I=<n>` (Task 100.3).
- `o=z` (RFC 1950 zlib, via `flate2`) is decompressed before interpreting
  pixels/PNG; `t=s` shared memory is implemented on both POSIX
  (`shm_open`/`mmap`/`shm_unlink` via the `nix` crate's `"mman"` feature) and
  Windows (`OpenFileMappingW`/`MapViewOfFile`/`UnmapViewOfFile`/`CloseHandle`
  via `winapi`; Task 100.10); `O=` byte offset is applied when reading a
  file/shm object (Tasks 100.6, 100.10).
- `format_kitty_response(image_id, ok, message)` (since Task 129.13
  `format_kitty_response_body`) and `send_kitty_error` now
  take a placement id and emit `,p=<pid>` in the response when the request had
  a non-zero placement id (Tasks 100.2a, 100.3).
- Image storage quota + LRU eviction is implemented in `ImageStore` (base
  320 MB, animation budget 5× base; eviction prefers placement-less images,
  then oldest) (Task 100.5).
- Delete-target correctness (Task 100.7a): lowercase `d=` targets remove
  placements only and keep image data; uppercase targets additionally free the
  image data if no placement (including scrollback) still references it. Added
  the previously-missing `d=q`/`d=Q` (cell + z-index), `d=r`/`d=R` (id range,
  kitty 0.33.0+), and `d=f`/`d=F` (delete frames) variants; `d=a` (visible-only)
  vs `d=A` (all) is distinguished; the earlier `d=n`/`d=N` store-free bug is
  fixed.
- Image quads render in `(z-index, placement-instance)` order, with higher
  z-index drawn on top of lower (Task 100.7b; the tie-break basis changed from
  image id to placement-instance in Task 100.18) — the earlier id-only sort
  order was a real stacking bug and is fixed.
- Source-rect crop for `a=p`/`a=T` (Task 100.9): the `x`/`y`/`w`/`h` display
  keys select a pixel sub-rectangle of the transmitted image; the crop rides
  the per-placement `ImagePlacement.source_crop` and `compute_image_quad`
  composes it into the UV window (`w=0`/`h=0`/absent = full from the offset).
- Images survive a terminal reflow as coherent rectangles across all three
  supported protocols (Task 100.4.0 atomicity fix).
- A displayed image survives subsequent output: `place_image` leaves a fresh
  blank row below the image and moves the cursor there, so following text no
  longer overwrites (destroys) the image's cells (Task 100.15). `C=1` (no
  cursor movement) is honoured on `a=T`/Put, not only `a=p` (Task 100.16).
- Display sizing honours the spec's native-vs-explicit distinction (Task
  100.17): with no `c`/`r` (kitty), `auto` (iTerm2), or always (sixel) the image
  is drawn at its native pixel size anchored at the cell top-left
  (`ImageSizeMode::NativePixels`); with explicit `c`/`r` (kitty) or
  `width`/`height` (iTerm2) it is scaled to fill the declared cell grid
  (`ImageSizeMode::ExplicitCells`). Previously every image was stretched to fill
  its cell grid.
- Multiple placements of the same image coexist correctly (Task 100.18): per
  the spec, `a=p` puts with placement id `0`/unspecified create distinct
  coexisting placements, and a second put with the same non-zero placement id
  replaces the first. Each placement carries a monotonic `placement_instance`
  id; `build_image_verts` buckets by it (previously by `image_id` alone, which
  merged two on-screen placements of one image into a single oversized quad).
  This also resolved the earlier `z_index`/`source_crop` first-seen-collapse
  limitations for free.
- Sub-cell `X`/`Y` pixel offsets ARE applied (Task 100.19): the `X`/`Y` display
  keys shift the drawing origin within the first cell by that many pixels
  (clamped `< cell size`), via `ImagePlacement.subcell_offset` and an additive
  quad-origin translation in `compute_image_quad`. Orthogonal to size mode
  (position only) and source-crop (UV only). Kitty-only (iTerm2/sixel have no
  such key).
- Unicode-placeholder virtual placements with placement id `0` coexist
  distinctly, and `d=i,p=<n>` deletes only the named placement (Task 100.20).
- Kitty image DATA persists across scroll-out: when a placement scrolls off
  the end of scrollback (or is removed by a lowercase `d=` delete), the
  transmitted image data is retained and stays addressable by `id`/number for
  a later `a=p` put, per the spec's separate-lifetime rule. The scrollback GC
  (`ImageStore::retain_referenced`) is protocol-aware — it only garbage-
  collects cell-owned Sixel/iTerm2 images on scroll-out; Kitty image data is
  released only by an explicit uppercase free/delete or the quota-LRU path.
  (Previously scroll-out freed Kitty data unconditionally, breaking
  transmit-only `a=t` images and lowercase-deleted images referenced again by
  id — PR #382 review fix.)

- **Placements are per screen (Task 131.7).** `virtual_placements`,
  `real_placements` and the scrollback-prune base are kept per screen, as kitty's
  per-screen graphics manager does. `a=d` with `d=a`/`d=A` and the pruners act on
  the active screen only; a screen switch touches neither map, and a clear of the
  alternate screen (`?1049h`, or `?1047l` on the alternate) empties the alternate
  map. RIS clears both screens' maps. Placing an image at the alternate screen's
  bottom row scrolls the screen as a line feed would, instead of growing the
  store (Task 131.C5). Because the alternate screen persists while parked, a
  parked alternate keeps its image store and placements until it is cleared
  (`?1049h`, `?1047l`) or RIS, as kitty's alternate graphics manager does across
  toggles. A real screen switch also ends the placeholder continuity run.

**Closed after Task 100:**

- **`t=f`/`t=t` file-path security** — Task 100 left `read_kitty_file`
  checking only `is_absolute()`. Task 126.2 (v0.13.0) implemented the spec's
  file-safety rules; see the security note under "Transmission media" above.

---

## Keyboard protocol compliance

Reference for Task 101. Task 35 shipped the protocol; this task closes the
remaining compliance gaps against the current spec. freminal's known gaps: it
encodes only 3 of 8 modifier bits and a subset of functional keys.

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

**freminal gap:** only shift/alt/ctrl are modelled — super/hyper/meta/caps_lock/
num_lock (bits 8–128) are missing.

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
sub-32/127 legacy numbers. Selected values freminal must confirm/emit:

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
under flag 8. Under flag 8, freminal encodes non-ASCII text one character at a
time (`é` is `CSI 233 u`, `É` is `CSI 233 ; 2 u`), not one `CSI u` per UTF-8 byte
(Task 147 review, A5).

### Legacy ctrl mapping (reference for flag behaviour)

`ctrl+a`..`ctrl+z` → 1..26. `ctrl+space`/`ctrl+2`/`ctrl+@` → 0. `ctrl+3`/`ctrl+[`
→ 27. `ctrl+4`/`ctrl+\` → 28. `ctrl+5`/`ctrl+]` → 29. `ctrl+6`/`ctrl+^`/`ctrl+~`
→ 30. `ctrl+7`/`ctrl+/`/`ctrl+_` → 31. `ctrl+8`/`ctrl+?` → 127. `ctrl+9`/`ctrl+i`
→ 9. `ctrl+0` → 48, `ctrl+1` → 49 (no transform). Any other ASCII key is left
untouched by ctrl.

### freminal current-state deltas: keyboard (from 101.1 audit, 2026-07-01; updated 2026-07-05 after Task 101; lock-state reverted 2026-07-06)

The 101.1 audit found the real blocker was **egui 0.35 (via egui-winit)**, not
freminal's encoding layer. Work split into "encoding-only" (Task 101, **done**)
and "egui-blocked" (Task 114 — a raw-winit intercept in `freminal-windowing`,
since egui itself was never upgraded). Task 114 delivered the keypad/media/
Print/Pause/Menu keys (kept, correct on every platform), but its **lock-state
half was reverted** (see below): `caps_lock`/`num_lock` decoration and the
CapsLock/NumLock/ScrollLock transition events cannot be produced uniformly
across platforms. Remaining gaps: lock-state (reverted), ISO_Level3/5_Shift
(no winit `KeyCode`), and `hyper`/`meta` (no platform source).

- Modifiers: `KeyModifiers` models all 8 bits (110.0); `modifier_param()` returns
  `Option<u16>` (max 256).
  - **✅ Done (101.2):** `super` (bit 8) is sourced by tracking
    `Key::SuperLeft`/`SuperRight` press/release in the GUI loop (macOS routes
    `Modifiers::mac_cmd` to `super_key`, split out of `ctrl`).
  - **⏳ Gap (REVERTED 2026-07-06 — not producible uniformly):** true
    `caps_lock`/`num_lock` (bits 64/128) are **not** sourced. A Task 114 attempt
    (`evdev` on Linux, `GetKeyState` on Windows, `CGEventSourceFlagsState` on
    macOS) was reverted: on **Wayland** the compositor consumes the lock keys and
    sends only `wl_keyboard.modifiers` (winit delivers no `KeyboardInput`), so the
    state is not observable via events; on **Windows/macOS** the OS query is a
    level (current on/off) sampled only at cold-start/focus-gain, so decoration is
    stale mid-focus. A Linux-only `evdev` kernel LED watcher was rejected as
    fragile and platform-divergent. Half-shipping would over-advertise capability.
    The `KeyModifiers` fields stay `0`. Tracked upstream: egui#3653, egui#2041,
    winit#1426 (alacritty#7937 is the same limitation elsewhere).
  - **⏳ Gap (no platform source):** `hyper`/`meta` (16/32) remain unavailable on
    any current platform path. The `KeyModifiers` fields exist but stay `0`.
- Functional keys present: arrows, Home/End, Insert/Delete, PageUp/Down, F1–F35,
  Enter/Tab/Backspace/Escape, modifier-keys-as-keys. The legacy (non-KKP) keypad
  bytes are produced in the raw-key path, not as KKP codepoints: in application
  keypad mode (DECKPAM) they are the VT220 SS3 forms (`SS3 p` to `SS3 y`, and so
  on), and `TerminalInput::KeyPad` was removed (Task 147.5).
  - **✅ Done (101.3):** F13–F35 (`CSI 57376 u`…`57398 u`, KKP path only) and
    modifier-keys-as-keys ShiftLeft/Right, ControlLeft/Right, AltLeft/Right,
    SuperLeft/Right (57441–57444 / 57447–57450, under flag 8; Hyper/Meta omitted —
    egui has no such `Key` variants).
  - **✅ Done (Task 114):** keypad operators/directional/KP_Enter/KP_Begin, media
    keys, and PrintScreen/Pause/Menu-as-keys are delivered via a raw-winit
    `KeyboardInput` intercept (`App::on_raw_key_event` in
    `freminal-windowing/src/lib.rs`, wired through `event_loop.rs` before
    egui-winit translation) and encoded to
    `TerminalInput::KittyFunctional { codepoint, mods }` on the existing
    `build_csi_u` path — the same encoding Task 101 uses, just fed from a
    different delivery seam. Numpad digits/decimal remain unified with
    main-row digits per egui#3653.
  - **⏳ Gap (REVERTED 2026-07-06):** CapsLock/ScrollLock/NumLock **as keys**
    (their `CSI 57358/57359/57360 u` transition events) are **not** delivered.
    The transition is not observable off X11 (Wayland compositor consumes the
    key; Windows/macOS expose a level, not an edge), so shipping it only on X11
    would make one platform behave differently. Declined; tracked upstream
    (egui#3653, winit#1426). The `KKP_*_CODEPOINT` constants stay defined in
    `freminal-terminal-emulator` (spec table) — only the GUI delivery is absent.
  - **⏳ Gap (no winit `KeyCode`, not egui):** ISO_Level3_Shift / ISO_Level5_Shift
    (57453/57454) are still not delivered. The 114.5 recon confirmed the
    blocker moved from egui to **winit itself**: winit 0.30.13's `KeyCode` enum
    has no variant for these keys at all; the closest concept is the logical
    `NamedKey::AltGraph`, which carries no physical-key identity to intercept.
    Permanent, unscheduled gap pending upstream winit support.
- **✅ Done (101.3):** F3 is normalized to `13 ~` under KKP (was `ESC O R` SS3,
  which collides with CPR). The legacy (non-KKP) path keeps `ESC O R` for xterm
  terminfo compatibility.
- **✅ Done (Task 131.3, fixes B15): one stack per screen.** The primary and
  alternate screens each keep their own mode stack (`ScreenScoped<KittyKeyboardStack>`),
  and the active screen's stack is the one `CSI > u`, `CSI < u`, `CSI = u` and
  `CSI ? u` act on. The alternate stack persists between alternate-screen
  sessions, as kitty's `alt_key_encoding_flags` does, instead of being replaced by
  a fresh one on entry. Before, a second `?1049h` moved the alternate stack over
  the parked main stack and the main stack was lost. RIS **and DECSTR** clear both
  stacks, as kitty's `do_screen_reset` does (DECSTR previously left them).
- **Done (Task 147.4): S8C1T.** Every CSI or SS3 introducer the terminal generates,
  kitty `CSI u` and `modifyOtherKeys` included, is `0x9B` / `0x8F` under S8C1T and
  `ESC [` / `ESC O` otherwise. kitty has no S8C1T; freminal follows xterm's
  per-introducer rule. Alt-prefixed text and VT52 mode stay 7-bit.
- **Done (Task 147.24): legacy Alt+text.** While `?1036` is set (the default),
  legacy Alt+text (Alt without Ctrl) sends `ESC` followed by the text. With any
  kitty keyboard flag active the bytes are unchanged, and Alt on text keys is still
  not encoded as `CSI u` (Task 137). macOS Option keeps composing characters;
  Option as Alt is Task 152.
- **Done (Task 147.C1): mouse reports.** Mouse reports are sent as raw bytes, not
  through the key encoder, so flag 8 (or flag 2) no longer re-encodes each byte of
  a report as its own `CSI u`.
- Conformant, do not touch: stack set/push/pop, `CSI ? u` query, XTGETTCAP `u`
  (all tested). All 5 flag bits defined.
- Base-layout sub-field always equals the key codepoint (no physical-layout map).
- DA1 does not advertise kitty keyboard (correct — detection is via `CSI ? u`).

---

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
  append-only, deduplicated cluster table shared by both screens; the cell holds an
  id. The table never shrinks and RIS keeps it (snapshots taken before RIS still
  hold ids). It refuses new entries past either of two caps: 1 MiB of cluster text,
  or 65,536 entries. From then on every new long cluster in that pane is stored as
  U+FFFD until the pane closes. The text cap alone would allow about 69,900 entries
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
  explicit width alone. OSC 66 `w=` is the only thing that would set one, and
  nothing does yet: freminal has no OSC 66 producer (Task 104).

### Documented differences from kitty (text cells)

1. **A mark after an erased cell attaches.** A stored blank, whether erased or
   written, is a previous cell and accepts a combining mark or other continuing
   code point. kitty discards a mark that follows an erased cell. A position past
   the row's stored cells, which nothing has written, has no previous cell.
2. **`U+1160` and `U+FFA0` are width 1.** Both are
   `Other_Default_Ignorable_Code_Point` but neither is `M*` or `Cf`, so the spec
   text gives them width 1. kitty's generator gives them 0.
3. **A diacritic after a Unicode-placeholder cell is dropped when it arrives in a
   later read.** freminal stores a placeholder cell as a blank plus an image
   placement, not as `U+10EEEE` text, so there is no text for the diacritic to
   attach to; the cell is left unchanged. kitty keeps `U+10EEEE` as the cell's text
   and attaches it. Diacritics that arrive in the same read as the placeholder are
   unaffected.
4. **DECLRMM margins.** kitty has no left and right margins and the spec is silent.
   Under DECLRMM the previous cell at the left margin of a soft-wrapped row is the
   last in-margin cell of the row above, and column 0 outside the margins has no
   previous cell, because text never wraps to it. A cursor at the left margin of a row that
   did not soft-wrap (a hard line break) also has no previous cell, although the
   column left of the margin may hold text: the margin is where the row's text
   starts. Without DECLRMM the previous cell
   at column 0 is the last cell of the soft-wrapped row above, as the spec says.
5. **VS15 after a mark.** The spec says both variation selectors test "the last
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

## Future-version protocols (stubs)

These are decomposed at their own version's activation, against the code as it
then exists. Durable pointers only.

### File transfer over TTY — OSC 5113 (v0.13.3, Task 102)

Stateful bidirectional transfer with a mandatory user-consent prompt; reuses the
reverse-write path. Spec: <https://sw.kovidgoyal.net/kitty/file-transfer-protocol/>.

### Multiple cursors — CSI (v0.13.2, Task 103)

Renderer-light: snapshot gains a cursor list. Spec:
<https://sw.kovidgoyal.net/kitty/multiple-cursors-protocol/>.

### Text sizing — OSC 66 (v0.13.3, Task 104)

Highest-risk rendering item (multicell blocks, fractional scaling). The earlier
claim that OSC 66 collides with Contour's ColorScheme notification was wrong:
Contour does not use OSC 66 (its notification is `CSI ? 996 n` / `?2031`), and
freminal's current OSC 66 handler is a vestigial no-op. Spec:
<https://sw.kovidgoyal.net/kitty/text-sizing-protocol/>. The spec's algorithm for
splitting ordinary text into cells is implemented (Task 134); see "Splitting text
into cells". OSC 66 itself, including explicit width (`w=`), is not.

### Drag and drop — OSC 72 (v0.13.4, Task 105)

Spec marked stable upstream on 2026-06-12 (kitty issue #9984 closed); still blocked
locally by winit 0.30's DnD API. Spec: <https://sw.kovidgoyal.net/kitty/dnd-protocol/>.
