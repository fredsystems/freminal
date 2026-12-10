---
name: freminal-unicode-tables
description: Use ONLY when working in the freminal repository AND changing which Unicode version freminal's text-width and grapheme rules follow -- editing the vendored UCD files under freminal-common/data/, regenerating freminal-common/src/buffer_states/unicode_cells/tables.rs with `cargo xtask unicode-tables`, editing the generator's version or data paths in xtask/src/unicode_tables.rs, bumping the unicode-segmentation dependency, or responding to a "Unicode version watch" issue opened by the unicode-version-watch workflow. Codifies why the version is pinned to kitty's text-sizing spec rather than to the latest Unicode, the upgrade procedure, and what the watcher issues mean.
---

# Freminal: the Unicode version is pinned to kitty's spec, not to "latest"

Freminal splits text into cells with kitty's text-sizing algorithm. That algorithm is
defined against one Unicode version, and the width tables
(`freminal-common/src/buffer_states/unicode_cells/tables.rs`) are generated from that
version's data. This skill is the procedure for moving the version, and for deciding
whether to.

## Why the pin is kitty's version

A terminal and the program running in it each decide how wide a string is. The program
moves the cursor using its own idea of the width; the terminal advances the cursor using
its own. When the two disagree about a single code point, every column after it on that
line is wrong: the cursor desynchronises, text overwrites itself, and the damage persists
until the next full redraw.

Programs that follow kitty's text-sizing algorithm use kitty's Unicode version. So
freminal must use that exact version. **Being ahead of kitty is as wrong as being
behind**: a code point that Unicode 18 assigns width 2 but kitty's version treats as
unassigned (width 1) breaks in precisely the same way as a stale table. "Latest Unicode"
is therefore never a reason to upgrade; "kitty's spec page now says a newer version" is.

## The moving parts

| Piece                                                                       | Role                                                                       |
| --------------------------------------------------------------------------- | -------------------------------------------------------------------------- |
| `freminal-common/data/unicode-N/`                                           | Vendored UCD files, byte-exact, one directory per version                  |
| `xtask/src/unicode_tables.rs`                                               | The generator; holds the version constant and the data directory path      |
| `cargo xtask unicode-tables`                                                | The only thing that writes `tables.rs`                                     |
| `freminal-common/src/buffer_states/unicode_cells/tables.rs`                 | Generated; carries `UNICODE_VERSION: (u8, u8, u8)`; never edit by hand     |
| `freminal-common/src/buffer_states/unicode_cells/mod.rs` (tests)            | Asserts the tables' version equals `unicode_segmentation::UNICODE_VERSION` |
| `committed_tables_match_the_generator` (xtask)                              | Regenerates in memory; fails if `tables.rs` differs from the data          |
| `freminal-common/tests/unicode_cells_conformance.rs`                        | `GraphemeBreakTest.txt` vectors for the segmentation loop                  |
| `assets/ci/unicode-version-watch.sh` + its workflow in `.github/workflows/` | Weekly watcher; opens an issue when versions drift                         |
| `ATTRIBUTIONS.md`, `Documents/KITTY_PROTOCOL_REFERENCE.md`                  | Name the version and the data's provenance                                 |
| `renovate.json` hold and `Cargo.toml` comment on `unicode-segmentation`     | Keep the crate on the tables' Unicode line; raise both with an upgrade     |

`unicode-segmentation` is the one crate allowed to know about UAX #29, and only the
`unicode_cells` module may reference it. Its Unicode version must equal the tables'; the
test above is what enforces that.

## Upgrade procedure

Only after kitty's text-sizing spec page says its algorithm is based on the new version.

1. **Re-read kitty's spec text** (<https://sw.kovidgoyal.net/kitty/text-sizing-protocol/>,
   "Splitting text into cells"), not just the version number. The rules themselves can
   change between versions. Compare against the rule list at the top of
   `xtask/src/unicode_tables.rs` and against `Documents/KITTY_PROTOCOL_REFERENCE.md`; if
   a rule changed, the generator and the segmentation loop change too, which is a design
   change, not a data refresh (see "When to stop and ask").
2. **Vendor the new data** under `freminal-common/data/unicode-N/`: `EastAsianWidth.txt`,
   `DerivedGeneralCategory.txt`, `emoji-sequences.txt` and `GraphemeBreakTest.txt`, taken
   byte-exact from `https://www.unicode.org/Public/N.M.P/`. Keep or remove the old
   directory as the existing layout does; do not leave both feeding the generator.
3. **Update the generator**: the `UNICODE_VERSION` constant and the `DATA_DIR` path in
   `xtask/src/unicode_tables.rs`, and the doc comment that names the directory.
4. **Regenerate**: `cargo xtask unicode-tables`. Commit the resulting `tables.rs`; its
   header and `UNICODE_VERSION` change with it.
5. **Bump `unicode-segmentation`** in the same change to a release whose
   `UNICODE_VERSION` equals the new version. If no such release exists yet, the upgrade
   is blocked: stop and report rather than shipping tables and segmentation on different
   versions.
   Raise the `renovate.json` `unicode-segmentation` `allowedVersions` hold and the
   comment above the workspace `Cargo.toml` entry to the new release line in the same
   change, or Renovate keeps refusing the bump.
6. **Update the literals that name the version**: the conformance test's expected
   `GraphemeBreakTest.txt` line count and its doc comments, the version assertions in
   `unicode_cells/mod.rs`, and the generator's own tests that spell out the version.
7. **Run the tests**: `cargo xtask test` (the drift test, the version-agreement test and
   the conformance vectors must pass), plus clippy.
8. **Update the documents**: the version and provenance in `ATTRIBUTIONS.md` (upstream
   URLs, version, retrieval date; the licence text stays), and
   `Documents/KITTY_PROTOCOL_REFERENCE.md` (the version the section names and any rule
   change from step 1).

## What a watcher issue means

The weekly workflow compares three things: the version pinned in `tables.rs`, the version
kitty's spec says it is based on, and the latest published Unicode version. It opens a
labelled `unicode-version` issue, deduplicated by exact title, when either of the last two
differs from the first. A failing run (red job, no issue) means the scraper broke, not
that versions drifted: fix the script.

- **"kitty text-sizing spec is based on Unicode N"**: kitty moved. Run the upgrade
  procedure. This is the actionable one.
- **"Unicode N is released"**: an early warning only. Do not upgrade; freminal follows
  kitty. Close the issue if the title is no longer accurate once kitty catches up and the
  upgrade lands, or leave it open as a reminder. Closing it does not cause it to be
  re-opened; a further release changes the title and produces a new issue.

## When to stop and ask

- kitty's spec text changed a rule, not just the version number.
- No `unicode-segmentation` release carries the new Unicode version yet.
- The new data makes a conformance vector fail, or the generator rejects the new files.
- The tables and kitty's spec disagree and you are tempted to pick one: that is the
  maintainer's decision.
- You are about to move freminal to a Unicode version kitty's spec does not name.
