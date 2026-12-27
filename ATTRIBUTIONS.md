# Attributions

Freminal is licensed under the [MIT License](LICENSE). It also vendors source
code and Unicode data files, and bundles font and image assets, from third
parties whose licenses require attribution. Those components and their licenses are listed below.

This document is the single source of truth for attribution: the README and
the in-app About dialog both point here rather than duplicating license text.

## Vendored source code

### filedescriptor

- **Upstream:** WezTerm — <https://github.com/wezterm/wezterm> (crate `filedescriptor/`)
- **Version:** upstream 0.8.3 (`main` at commit `e832d45d`); freminal's copy is 0.9.0
- **License:** MIT — Copyright (c) 2018 Wez Furlong
- **Location:** vendored in-tree at [`filedescriptor/`](filedescriptor/); the full
  license text is in [`filedescriptor/LICENSE`](filedescriptor/LICENSE) and the
  local modifications are logged in
  [`filedescriptor/vendored.md`](filedescriptor/vendored.md).

### portable-pty

- **Upstream:** WezTerm — <https://github.com/wezterm/wezterm> (crate `pty/`)
- **Version:** upstream 0.9.1; freminal's copy is 0.11.1
- **License:** MIT — Copyright (c) 2018 Wez Furlong
- **Location:** vendored in-tree at [`portable-pty/`](portable-pty/); the full
  license text is in [`portable-pty/LICENSE`](portable-pty/LICENSE) and the
  local modifications are logged in
  [`portable-pty/vendored.md`](portable-pty/vendored.md).

### smithay-clipboard

- **Upstream:** Smithay — <https://github.com/smithay/smithay-clipboard>
- **Version:** 0.7.3
- **License:** MIT — Copyright (c) 2018 Lucas Timmins & Victor Berger
- **Location:** adapted, not vendored: the Wayland guest clipboard in
  [`freminal-clipboard/src/wayland/`](freminal-clipboard/src/wayland/) follows
  the structure of upstream's `state.rs` (seat, keyboard and pointer handling,
  data device and primary selection handlers), rewritten to run on its own
  event queue over smithay-client-toolkit 0.19.2. The upstream copyright and
  permission notice are reproduced in full below, as the license requires.

```text
Copyright (c) 2018 Lucas Timmins & Victor Berger

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

## Bundled fonts

The following fonts are embedded into the freminal binary at compile time. The
full upstream license texts are bundled under [`res/fonts/`](res/fonts/).

### CaskaydiaCove Nerd Font

- **Upstream:** Nerd Fonts — <https://github.com/ryanoasis/nerd-fonts> (Cascadia
  Code patched and renamed to "CaskaydiaCove"); base typeface Cascadia Code by
  Microsoft — <https://github.com/microsoft/cascadia-code>
- **License:** SIL Open Font License 1.1. The base typeface reserves the name
  "Cascadia Code" under the OFL Reserved Font Name clause; the Nerd Fonts patch
  renames the bundled faces to "CaskaydiaCove" to comply.
- **License text:**
  [`res/fonts/CaskaydiaCove-NerdFont-LICENSE.md`](res/fonts/CaskaydiaCove-NerdFont-LICENSE.md)
- **Files:** `res/CaskaydiaCoveNerdFont-{Regular,Bold,Italic,BoldItalic}.ttf`
  and `res/CaskaydiaCoveNerdFontPropo-Regular.ttf`, the variant whose icons
  advance by their own width, which menus and tab titles use. All five are the
  upstream files of release
  [`v3.4.0`](https://github.com/ryanoasis/nerd-fonts/releases/tag/v3.4.0),
  unmodified.

### IBM Plex Sans

- **Upstream:** IBM Plex — <https://github.com/IBM/plex>, release
  [`@ibm/plex-sans@1.3.6`](https://github.com/IBM/plex/releases/tag/%40ibm%2Fplex-sans%401.3.6)
- **License:** SIL Open Font License 1.1 — Copyright © 2017 IBM Corp. with
  Reserved Font Name "Plex". The bundled file is the upstream one, unmodified.
- **License text:**
  [`res/fonts/IBMPlexSans-LICENSE.txt`](res/fonts/IBMPlexSans-LICENSE.txt)
- **Files:** `res/IBMPlexSans-Regular.ttf`

### Noto Color Emoji

- **Upstream:** Google Noto Fonts —
  <https://github.com/googlefonts/noto-emoji>
- **License:** SIL Open Font License 1.1.
- **License text:**
  [`res/fonts/NotoColorEmoji-LICENSE.txt`](res/fonts/NotoColorEmoji-LICENSE.txt)
- **Files:** `res/NotoColorEmoji.ttf`
- **Notes:** Bundled so color emoji render without depending on a system-installed
  emoji font. The bundled face is always used for the terminal grid; system emoji
  fonts are intentionally not consulted, because a system font's aggregate coverage
  is not a stable guarantee that it maps any particular codepoint (issue #431).

## Test-only font fixtures

These fonts are **not shipped**: they are not embedded in the freminal binary
and are not part of any release artefact. They are test data under
[`freminal/tests/data/fonts/`](freminal/tests/data/fonts/), read only by
`#[cfg(test)]` code and benchmarks. Each is a subset of an upstream font, all
under the SIL Open Font License 1.1, with that licence's text committed beside
it as `OFL.txt`.

- **Noto Sans Thai, Devanagari and Hebrew** let the shaping tests cover those
  clusters on every host whatever fonts it has installed. Each holds only the
  code points its test uses (two each) and keeps the glyph substitution,
  positioning and definition tables (GSUB, GPOS, GDEF).
- **Noto Sans** (printable ASCII) is a proportional face for the tests of the
  font picker's uniform-advance rule.
- **CaskaydiaCove ASCII** (two subsets of the bundled font, mapping 89 and 90
  printable ASCII characters) pins that rule's minimum character count.

The Noto fonts are by The Noto Project Authors. Each Noto directory holds the
upstream `OFL.txt` byte-exact; none declares a Reserved Font Name.

### Noto Sans Thai

- **Upstream:** <https://github.com/notofonts/thai>, release
  [`NotoSansThai-v2.002`](https://github.com/notofonts/thai/releases/tag/NotoSansThai-v2.002)
- **Source TTF** (`NotoSansThai/unhinted/ttf/NotoSansThai-Regular.ttf`) sha256:
  `d4303fe9c63ebb72759ca8b6d2040c8ae81689f7d08d7b91c656154382b49313`
- **Subset:** `freminal/tests/data/fonts/NotoSansThai/NotoSansThai-Subset.ttf`
  (U+0E01, U+0E34)

### Noto Sans Devanagari

- **Upstream:** <https://github.com/notofonts/devanagari>, release
  [`NotoSansDevanagari-v2.007`](https://github.com/notofonts/devanagari/releases/tag/NotoSansDevanagari-v2.007)
- **Source TTF** (`NotoSansDevanagari/unhinted/ttf/NotoSansDevanagari-Regular.ttf`)
  sha256: `9c7d935139ea6a1e6ad9dbac4f6d27ece1e04bca8123c8888d00a0f9df4724cd`
- **Subset:**
  `freminal/tests/data/fonts/NotoSansDevanagari/NotoSansDevanagari-Subset.ttf`
  (U+0915, U+093F)

### Noto Sans Hebrew

- **Upstream:** <https://github.com/notofonts/hebrew>, release
  [`NotoSansHebrew-v3.001`](https://github.com/notofonts/hebrew/releases/tag/NotoSansHebrew-v3.001)
- **Source TTF** (`NotoSansHebrew/unhinted/ttf/NotoSansHebrew-Regular.ttf`)
  sha256: `04272f5600d0ec816d31d0df73b23aa8d3501ea359ebe820da31c11ffcf00853`
- **Subset:** `freminal/tests/data/fonts/NotoSansHebrew/NotoSansHebrew-Subset.ttf`
  (U+05E9, U+05BC)

### Noto Sans

- **Upstream:** <https://github.com/notofonts/latin-greek-cyrillic>, release
  [`NotoSans-v2.015`](https://github.com/notofonts/latin-greek-cyrillic/releases/tag/NotoSans-v2.015)
- **Source TTF** (`NotoSans/unhinted/ttf/NotoSans-Regular.ttf`) sha256:
  `f3961a9cde016d41a4879aecda1474d3a36d6bf54fa0e4643de029cc2248b0e8`
- **Release archive** (`NotoSans-v2.015.zip`, retrieved 2026-12-13) sha256:
  `0c34df072a3fa7efbb7cbf34950e1f971a4447cffe365d3a359e2d4089b958f5`
- **Subset:** `freminal/tests/data/fonts/NotoSans/NotoSans-Subset.ttf`
  (U+0020–U+007E, no layout features)
- **Regeneration:** with `$REPO` the freminal checkout and `$SRC` the unpacked
  release archive (`pyftsubset` is fontTools 4.63.0 from the dev shell):

  ```sh
  nix develop "$REPO" --command pyftsubset \
    "$SRC/NotoSans/unhinted/ttf/NotoSans-Regular.ttf" \
    --unicodes=U+0020-007E --layout-features='' --no-hinting --name-IDs='*' \
    --output-file="$REPO/freminal/tests/data/fonts/NotoSans/NotoSans-Subset.ttf"
  ```

### CaskaydiaCove ASCII

- **Source:** the bundled `res/CaskaydiaCoveNerdFont-Regular.ttf` (see
  "CaskaydiaCove Nerd Font" above), sha256
  `701d7ec08f58f07251c1758361c5d1ab57ba0a867dd378cbb0fa52e1d2beccad`.
- **Licence:** `OFL.txt` is the licence text from
  `res/fonts/CaskaydiaCove-NerdFont-LICENSE.md`. The subsets keep the
  "CaskaydiaCove" name and do not use the reserved name "Cascadia Code".
- **Subsets:** in `freminal/tests/data/fonts/CaskaydiaCoveAscii/`,
  `CaskaydiaCove-Ascii89.ttf` (U+0020–U+0078) and `CaskaydiaCove-Ascii90.ttf`
  (U+0020–U+0079), no layout features.
- **Regeneration:** for `89` with `U+0020-0078` and `90` with `U+0020-0079`:

  ```sh
  nix develop "$REPO" --command pyftsubset \
    "$REPO/res/CaskaydiaCoveNerdFont-Regular.ttf" \
    --unicodes=<code points> --layout-features='' --no-hinting --name-IDs='*' \
    --output-file="$REPO/freminal/tests/data/fonts/CaskaydiaCoveAscii/CaskaydiaCove-Ascii<N>.ttf"
  ```

### Fixture provenance and regeneration (Thai, Devanagari, Hebrew)

- **Retrieved:** 2026-12-06, from the release archives
  `https://github.com/notofonts/<script>/releases/download/<tag>/<tag>.zip`
  (archive sha256: Thai
  `af889cc673fc714060ce5e4e088fbad32aa4c0571a19958efeaff128a22da485`,
  Devanagari
  `820c7da45b1e63562cb41c0a8cac5d9a4202312043a3a040ed1325857ef469b1`,
  Hebrew
  `df0a71814b4e63644cf40fcc4529111b61266b7a2dafbe95068b29a7520cc3cb`).
- **Licence:** SIL Open Font License 1.1; the licence text is committed beside
  each font as `freminal/tests/data/fonts/NotoSans<Script>/OFL.txt`.
- **Regeneration:** unpack the three release archives, then for each script
  (`Thai` with `U+0E01,U+0E34`, `Devanagari` with `U+0915,U+093F`, `Hebrew`
  with `U+05E9,U+05BC`) run, with `$REPO` the freminal checkout and `$SRC` the
  unpacked archive of that script:

  ```sh
  nix develop "$REPO" --command pyftsubset \
    "$SRC/NotoSans<Script>/unhinted/ttf/NotoSans<Script>-Regular.ttf" \
    --unicodes=<code points> --layout-features='*' --no-hinting --name-IDs='*' \
    --output-file="$REPO/freminal/tests/data/fonts/NotoSans<Script>/NotoSans<Script>-Subset.ttf"
  ```

  `pyftsubset` is fontTools 4.63.0 from the dev shell.

## Bundled images

All bundled image assets are first-party to the freminal project and are
covered by freminal's own [MIT License](LICENSE):

- Application/window icon — `assets/icon.png`
- Logo — `assets/logo.png`
- macOS bundle icon — `assets/macos/freminal.icns`

## Data tables

### X11 colour names (rgb.txt)

The table of X11 colour names in
[`freminal-common/src/colors/x11_names.rs`](freminal-common/src/colors/x11_names.rs)
is transcribed by script from the X.Org `rgb.txt` colour database.

- Upstream: <https://gitlab.freedesktop.org/xorg/app/rgb>
- File: `rgb.txt` at commit `2b2019cabfe5697f54fde2f95c5d00395909458f`
- Retrieved: 2026-10-11
- Licence: permissive notices of The Open Group and Oracle (MIT-style); the
  copyright and permission notices from the upstream `COPYING` file are
  reproduced in full below, as the licence requires.

```text
Copyright 1985, 1989, 1998  The Open Group

Permission to use, copy, modify, distribute, and sell this software and its
documentation for any purpose is hereby granted without fee, provided that
the above copyright notice appear in all copies and that both that
copyright notice and this permission notice appear in supporting
documentation.

The above copyright notice and this permission notice shall be included
in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
IN NO EVENT SHALL THE OPEN GROUP BE LIABLE FOR ANY CLAIM, DAMAGES OR
OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
OTHER DEALINGS IN THE SOFTWARE.

Except as contained in this notice, the name of The Open Group shall
not be used in advertising or otherwise to promote the sale, use or
other dealings in this Software without prior written authorization
from The Open Group.

Copyright (c) 1994, 2008, Oracle and/or its affiliates.

Permission is hereby granted, free of charge, to any person obtaining a
copy of this software and associated documentation files (the "Software"),
to deal in the Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, sublicense,
and/or sell copies of the Software, and to permit persons to whom the
Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice (including the next
paragraph) shall be included in all copies or substantial portions of the
Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.
```

### Unicode character data (Unicode 17.0.0)

The Unicode data files in
[`freminal-common/data/unicode-17/`](freminal-common/data/unicode-17/) are
vendored byte-exact. The width and variation tables in
[`freminal-common/src/buffer_states/unicode_cells/tables.rs`](freminal-common/src/buffer_states/unicode_cells/tables.rs)
are generated from them by `cargo xtask unicode-tables`.

- Upstream: <https://www.unicode.org/Public/17.0.0/>
  - <https://www.unicode.org/Public/17.0.0/ucd/EastAsianWidth.txt>
  - <https://www.unicode.org/Public/17.0.0/ucd/extracted/DerivedGeneralCategory.txt>
  - <https://www.unicode.org/Public/17.0.0/ucd/auxiliary/GraphemeBreakTest.txt>
  - <https://www.unicode.org/Public/17.0.0/emoji/emoji-sequences.txt>
- Version: 17.0.0
- Retrieved: 2026-11-22
- Licence: Unicode License v3 (Unicode-3.0); the licence text from
  <https://www.unicode.org/license.txt> is reproduced in full below, as the
  licence requires.
- Location: `freminal-common/data/unicode-17/` (the four files above) and the
  generated `tables.rs` (derived from `EastAsianWidth.txt`,
  `DerivedGeneralCategory.txt` and `emoji-sequences.txt`).
- Use: `GraphemeBreakTest.txt` is the conformance vector for the grapheme
  segmentation tests; the other three files feed the generated tables.

```text
UNICODE LICENSE V3

COPYRIGHT AND PERMISSION NOTICE

Copyright © 1991-2026 Unicode, Inc.

NOTICE TO USER: Carefully read the following legal agreement. BY
DOWNLOADING, INSTALLING, COPYING OR OTHERWISE USING DATA FILES, AND/OR
SOFTWARE, YOU UNEQUIVOCALLY ACCEPT, AND AGREE TO BE BOUND BY, ALL OF THE
TERMS AND CONDITIONS OF THIS AGREEMENT. IF YOU DO NOT AGREE, DO NOT
DOWNLOAD, INSTALL, COPY, DISTRIBUTE OR USE THE DATA FILES OR SOFTWARE.

Permission is hereby granted, free of charge, to any person obtaining a
copy of data files and any associated documentation (the "Data Files") or
software and any associated documentation (the "Software") to deal in the
Data Files or Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, and/or sell
copies of the Data Files or Software, and to permit persons to whom the
Data Files or Software are furnished to do so, provided that either (a)
this copyright and permission notice appear with all copies of the Data
Files or Software, or (b) this copyright and permission notice appear in
associated Documentation.

THE DATA FILES AND SOFTWARE ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY
KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF
THIRD PARTY RIGHTS.

IN NO EVENT SHALL THE COPYRIGHT HOLDER OR HOLDERS INCLUDED IN THIS NOTICE
BE LIABLE FOR ANY CLAIM, OR ANY SPECIAL INDIRECT OR CONSEQUENTIAL DAMAGES,
OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION,
ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THE DATA
FILES OR SOFTWARE.

Except as contained in this notice, the name of a copyright holder shall
not be used in advertising or otherwise to promote the sale, use or other
dealings in these Data Files or Software without prior written
authorization of the copyright holder.
```

## Color themes

Freminal ships color palettes adapted from a number of community theme
projects (Catppuccin, Dracula, Nord, Solarized, Gruvbox, Tokyo Night,
Kanagawa, Rosé Pine, Everforest, Ayu, One Dark/Light, Material, Monokai Pro,
WezTerm, Ghostty, and the xterm defaults). Each palette is attributed at its
definition site in
[`freminal-common/src/themes.rs`](freminal-common/src/themes.rs) with its
upstream source and license (most are MIT). Only numeric color values are
reproduced; no upstream theme source is vendored.

## Rust dependencies

Freminal depends on a graph of permissively licensed Rust crates resolved
through Cargo. These are not enumerated individually here; their licenses are
constrained by the allowlist in [`deny.toml`](deny.toml) and enforced by
`cargo deny`. A full software bill of materials can be generated with
`cargo deny list` or `cargo license`.
