---
name: freminal-escape-sequence-docs
description: Use ONLY when working in the freminal repository AND adding, removing, or changing how freminal handles an escape sequence, control code, mode or SGR code, or adding a source or a concept page to the escape-sequence reference data, or when `cargo xtask vt check` fails. Codifies the data-is-the-source-of-truth model under `docs/vt/`, entry status and gap rules, the source-citation preference order, TOML field ordering, and the render/check/changelog steps.
---

# Freminal: the escape-sequence reference is structured data

Every escape sequence, control code, mode and SGR code freminal
handles, or deliberately does not, is one TOML entry under
`docs/vt/sequences/<family>/<id>.toml`, citing a source in
`docs/vt/sources.toml`. Hand-written prose that does not fit a table
lives in `docs/vt/concepts/*.md`.

`Documents/ESCAPE_SEQUENCE_COVERAGE.md` and
`Documents/ESCAPE_SEQUENCE_GAPS.md` are **generated** from the data by
`cargo xtask vt render` and must never be hand-edited.
`SUPPORTED_CONTROL_CODES.md` and `SGR.md` no longer exist; their
content is entries now. If you find yourself editing a `.md` file
under `Documents/` to describe a sequence, stop -- you are editing a
generated file or a document this data replaced.

## Checklist for every change

1. **Edit or add the entry.** One file per sequence
   (`docs/vt/sequences/<family>/<id>.toml`); the families are `c0`,
   `c1`, `esc`, `csi`, `sgr`, `osc`, `dcs`, `apc`, `dec-mode`,
   `ansi-mode`. The file stem is the entry's id, unique across all
   families (`csi-cup`, `dec-mode-1049`, `sgr-30-37`). A row that
   covers several sequences is split into one entry each; an SGR range
   of identical meaning may stay one entry with a `codes` range, and
   its id is `sgr-<codes>`. A mode entry carries its `number` and its id
   is `<family>-<number>` (`dec-mode-25`).
2. **Set `status` for what the code actually does**, never what was
   intended: `done` (fully handled), `partial` (handled in part),
   `stub` (recognised, no effect) or `missing` (not recognised). A
   sequence freminal deliberately ignores is `stub` with gap
   `importance = "not-planned"`, not `missing`.
3. **Add a `[gap]` exactly when `status` is not `done`**: `importance`
   (`not-planned` when freminal deliberately does not implement it, a
   maintainer decision; otherwise `low` -- raise to `medium` only on the
   maintainer's say-so), and an optional `planned` release such as
   `v0.13.3` -- never a task number. `not-planned` and `planned` are
   mutually exclusive.
4. **Cite at least one `[[reference]]`**, in this order of preference:
   a published specification with its section (ECMA-48, DEC STD 070 /
   the VT510 manual, an RFC); else the de-facto reference the
   behaviour actually follows (xterm's control sequences, a kitty
   protocol page, the iTerm2 documentation, the OSC 8 hyperlink
   specification); else, for freminal's own extensions, a freminal
   document. Cite only what you verified by reading the source --
   never a guessed section or anchor. Use `page` for a manual with one
   page per function (VT510's `DECRQSS.html`); use `anchor` only when
   that id exists in the page's HTML, else use `section`. `section`
   and `anchor` are mutually exclusive.
5. **Adding a source**: open the URL and confirm it is the right
   document before adding a `[[source]]` to `docs/vt/sources.toml`,
   with the right `kind` (`specification`, `de-facto`, or `freminal`).
   A source you could not confirm is reported to the user, never
   added speculatively.
6. **Keep the TOML key order**: top-level scalar and array fields
   (`family`, `mnemonic`, `name`, `syntax`, `status`, `summary`,
   `description`, `example`, `concepts`, `internal_notes`, `number`,
   `codes`) before any `[gap]` or `[[reference]]` table.
7. **Published fields are user-facing.** `name`, `syntax`, `summary`,
   `description`, `example` and `mnemonic` never name a task, subtask,
   plan document or internal path, and never carry stray HTML; write
   what a user needs. `internal_notes` is the only field for
   implementation detail, code paths and history (`csi_commands/cup.rs`,
   "Status correction per the audit: ...").
8. **Render, then check.** Run `cargo xtask vt render` to regenerate
   `ESCAPE_SEQUENCE_COVERAGE.md` and `ESCAPE_SEQUENCE_GAPS.md`, then
   `cargo xtask vt check` to validate every entry and confirm the
   generated files are not stale. `vt check` also runs in
   `cargo xtask precommit`.
9. **Add a changelog fragment** for the user-visible effect of the
   change, per `freminal-changelog`.
10. **If a terminfo capability describes the sequence** (or the key it
    encodes), the terminfo entry and XTGETTCAP must change with it:
    follow `freminal-terminfo`.

## Concept pages

Prose that does not fit a table lives in `docs/vt/concepts/<slug>.md`,
one concept per page, with the title as its H1. An entry links to a page
by listing its slug in `concepts`; every slug needs a page, and the
generated `ESCAPE_SEQUENCE_COVERAGE.md` links every page. Concept pages
are published text: no task or plan numbers, no stray HTML, and
`cargo xtask vt check` enforces it. To add one, write the page, link it
from the entries it explains, then run `cargo xtask vt render` and
`cargo xtask vt check`.

## When to stop and ask

- A change needs a status this schema does not have a word for, or a
  gap whose importance is genuinely unclear.
- No source -- specification, de-facto, or freminal's own -- describes
  the behaviour you are documenting, and you cannot verify one.
- A `page` or `anchor` candidate cannot be confirmed to exist in the
  source's actual HTML; guessing one is worse than leaving it absent
  and asking.
- The change would touch `ESCAPE_SEQUENCE_COVERAGE.md` or
  `ESCAPE_SEQUENCE_GAPS.md` directly instead of the data they are
  rendered from.

## A complete example entry

```toml
family = "dec-mode"
number = 1
mnemonic = "DECCKM"
name = "Cursor Keys Mode"
syntax = "CSI ? 1 h"
status = "done"
summary = "Switches the arrow keys between ANSI cursor sequences and application sequences."
internal_notes = """
Wired to `TerminalModes.cursor_key` (`Decckm`); the GUI reads it to translate arrow-key
presses between the application and normal (ANSI) encodings.
"""

[[reference]]
source = "vt510"
page = "DECCKM.html"
anchor = "NDECCKM"
```
