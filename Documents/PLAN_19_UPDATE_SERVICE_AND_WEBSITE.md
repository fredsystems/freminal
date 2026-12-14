# PLAN 19 — freminal.com: Website and Update Feed

**Status:** Pending (enriched stub). Re-planned on 2026-12-14 with the maintainer; decomposed
at activation, after Task 182 (the changelog) merges.

**Supersedes** the earlier version of this plan (a Cloudflare Worker with a KV cache at
`updates.freminal.dev`, plus an Astro and Tailwind site on Cloudflare Pages at
`freminal.dev`, with client-side JavaScript on the download page). That design is withdrawn;
its text is in git history.

## Goal

A modern project website at `freminal.com`, in the spirit of ghostty.org (a full reference
for the supported control sequences) and wezterm.org (a complete configuration reference),
that **cannot fall out of sync with freminal**. It shows downloads, documentation, a
generated configuration and keybinding reference, a theme gallery, the escape-sequence
reference, and the changelog. It also serves the update feed that Task 18's in-app update
check reads.

## Decisions

Recorded on 2026-12-13 and 2026-12-14 (maintainer).

- **R19.1 — Domain.** `freminal.com` is canonical. `freminal.dev`, `freminal.org` and
  `freminal.app` redirect to it from the maintainer's front nginx; that configuration is
  not part of this repository or the website's.
- **R19.2 — Self-hosted container.** The site ships as a self-contained container image on
  GHCR. The maintainer's infrastructure picks up a new `latest` image automatically. At
  runtime the container depends on nothing external: no API calls, no database, no writable
  paths.
- **R19.3 — Separate public repository, modelled on `fredsystems/zabnatca-site`.** The repo
  is `fredsystems/freminal-website`, public from the start, and follows zabnatca-site's
  structure:
  - Astro with `output: "static"` and `build.format: "directory"`, and Zod-validated content
    collections, so a data file that breaks the schema fails `astro check && astro build`,
    and therefore the image build.
  - Sass with Catppuccin flavours and semantic tokens (`_flavors.scss`, `_tokens.scss`,
    `_theme.scss`).
  - A two-stage `Dockerfile`: a digest-pinned `node:26-alpine` build stage, then a
    digest-pinned `nginx/nginx-unprivileged` serve stage running as UID 101, intended for
    `--read-only --tmpfs /tmp --cap-drop ALL`.
  - `nginx.conf` with the cache-control map, the security headers at server level, a strict
    CSP, `/healthz`, and the styled 404.
  - biome, prettier, vitest and Playwright with axe; a flake using `precommit-base`'s
    `mkCheck`; `deploy.yaml` building and pushing the image with provenance on every push to
    the default branch; `agent-docs/` for architecture, content, testing and theming.
- **R19.4 — JavaScript.** Zero by default. Exactly two exceptions: the inline theme script
  (allowed by its SHA-256 hash in the CSP, with a test that fails when the hash is stale, as
  in zabnatca-site), and Pagefind search, as progressive enhancement: every page works with
  scripts blocked, and search is hidden then.
- **R19.5 — Catppuccin.** Mocha for dark and Latte for light. "Auto" follows
  `prefers-color-scheme` in plain CSS; the toggle remembers a choice through the theme
  script. Code blocks are highlighted at build time by Shiki with its `catppuccin-mocha` and
  `catppuccin-latte` themes.
- **R19.6 — freminal owns the facts; the website owns the presentation.** Nothing that
  describes freminal's behaviour is written by hand in the website repository. Layout, styling
  and the landing page's marketing copy live there; everything else is generated from, or
  written in, the freminal repository, and changes in the same PR as the code it describes.
- **R19.7 — Transport: a `site-data` bundle per release and nightly.**
  1. freminal gains `cargo xtask site-data`, which writes a versioned bundle (JSON and
     markdown) of everything the site renders. freminal's CI runs it on every PR, so a
     generation failure fails freminal's CI, not the website's later.
  2. `deploy.yaml` (tags) and `nightly.yml` attach `site-data.tar.gz` to the release, then
     send a `repository_dispatch` to `fredsystems/freminal-website`.
  3. A workflow in the website repository downloads the bundle, verifies its SHA-256 and
     commits the extracted data to `freminal-data/stable/` or `freminal-data/nightly/`, with
     a lock file recording the tag, commit and hash. That push triggers the normal deploy.
     The Docker build is a plain `COPY`, with no network access, and the website's history
     shows what changed in the docs for each release.
  4. A daily run of the same workflow catches a missed dispatch.
- **R19.8 — Two channels, no per-release archive.** The site shows the latest stable
  release's docs, and the nightly docs (from `main`). There are no per-version doc snapshots;
  the changelog is the history.
- **R19.9 — The update feed is a static file.** `https://freminal.com/v1/latest.json` is
  generated at build time from the stable data, in the response format in
  `PLAN_18_UPDATE_MECHANISM.md`. A new release triggers a dispatch, a rebuild and a new image,
  so the feed updates with the site. There is no Worker, KV cache or invalidation token.
- **R19.10 — Structured escape-sequence data.** The escape-sequence reference becomes one
  TOML file per sequence in freminal (for example `docs/vt/csi/cup.toml`), with the
  mnemonic, name, syntax, parameters, status, a user-facing summary and description, an
  example, spec references (ECMA-48, xterm, VT510, kitty), and internal notes that are never
  published. The site renders one page per sequence plus the full reference table, as
  ghostty.org does. `ESCAPE_SEQUENCE_COVERAGE.md` becomes generated from that data, and
  the `freminal-escape-sequence-docs` skill changes from "update two markdown files" to
  "update the data". The coverage document's "Last updated" log moves into the changelog
  then (Task 182, R182.10).
- **R19.11 — User-facing docs live in freminal.** A new `docs/` directory in freminal holds
  the published prose (installation, configuration guide, layouts, shell integration,
  recording, the kitty protocols from a user's view). Published text carries no task numbers
  or plan references; `site-data` checks this as Task 182's checker does.
- **R19.12 — Generated references.** Configuration (every option with its default and
  description), command line, themes (the real palettes from `ALL_THEMES`, rendered as an
  HTML terminal mock-up per theme, so there are no screenshots to go stale), default
  keybindings, and the changelog (with an Atom feed).

## Site map

| Path                   | Content                                                                                             |
| ---------------------- | --------------------------------------------------------------------------------------------------- |
| `/`                    | Landing page (copy adapted from the README)                                                         |
| `/download`            | Stable and nightly, per platform: deb, rpm, AppImage, binary, macOS app, Windows exe, Nix           |
| `/docs/…`              | Install, configuration (generated), keybindings, themes, layouts, shell integration, recording, CLI |
| `/docs/vt/…`           | Overview, full reference table, one page per sequence, kitty protocols                              |
| `/changelog`           | Every release, newest first, plus Unreleased from the nightly data                                  |
| `/changelog/<version>` | One release                                                                                         |
| `/changelog.xml`       | Atom feed                                                                                           |
| `/v1/latest.json`      | Update feed for Task 18                                                                             |

Release assets as of v0.13.1: `freminal-<ver>-linux-{amd64,arm64}` (binary, `.AppImage`,
`.deb`, `.rpm`), `freminal-<ver>-macos-arm64` (binary, `.app.zip`),
`freminal-<ver>-windows-amd64.exe`, and `freminal.ti`. Re-read `deploy.yaml` at activation.

## Work, by phase

Decomposed at activation. The freminal-side phases may take their own task numbers then.

- **A (freminal):** `cargo xtask site-data` for configuration, CLI, themes, keybindings and
  the changelog; CI runs it; the release and nightly workflows attach the bundle and send the
  dispatch.
- **B (freminal):** convert `ESCAPE_SEQUENCE_COVERAGE.md` to per-sequence data, rewriting the
  notes for users (about 1,200 lines today, full of task references); generate the markdown;
  update `freminal-escape-sequence-docs`. Starts only when no active lane is editing the
  coverage document.
  **Becomes Task 183 in v0.13.2** (maintainer, 2026-12-14): after Task 182 merges, before
  the remaining v0.13.2 protocol tasks and before the rest of this plan. Decisions recorded
  before its decomposition:
  - **R183.1 — One source for all four documents.** The data replaces
    `ESCAPE_SEQUENCE_COVERAGE.md`, `ESCAPE_SEQUENCE_GAPS.md`, `SUPPORTED_CONTROL_CODES.md`
    and `SGR.md`. Each entry also carries the gap fields (importance, planned). COVERAGE
    and GAPS are generated; `SUPPORTED_CONTROL_CODES.md` (a drifted duplicate) is retired;
    SGR codes become entries. Where the documents disagree, the code decides.
  - **R183.2 — Prose becomes concept pages.** The non-tabular sections (OSC parsing rules,
    OSC 99 behaviour, the OSC 133 freminal extension, DCS/APC caps, C0 mid-sequence
    handling) move to hand-written `docs/vt/*.md` pages, linked from the entries, with
    internal references removed.
  - **R183.3 — The "Last updated" logs are retired** to git history; the changelog records
    user-visible behaviour changes from now on.
  - **R183.4 — Every entry cites at least one source,** in this order of preference: a
    published specification with its section (ECMA-48, DEC STD 070 / the VT510 manual, an
    RFC); else the de-facto reference (xterm's control sequences, the kitty protocol pages,
    the iTerm2 documentation, the OSC 8 hyperlink specification); else, for freminal's own
    extensions, a freminal document. Sources live in one registry with canonical URLs;
    entries cite a source and a section or anchor. Only what was verified in the source is
    cited; a section number is never guessed. `Documents/reference/` holds ECMA-48 and the
    xterm control sequences for this.
  - **R183.5 — One file per sequence.** Rows that cover several sequences are split; a range
    of identical meaning (SGR 30–37) may stay one entry with a range key. Modes are keyed by
    their number.
- **C (freminal):** the `docs/` directory of user-facing prose.
- **D (website):** scaffold from zabnatca-site; layouts, navigation, theme, CSP and nginx.
- **E (website):** the pages in the site map, rendered from `freminal-data/`.
- **F (website):** the data sync workflow (R19.7) and the static update feed.
- **G (maintainer):** DNS, the front nginx redirects, and the container on the maintainer's
  infrastructure.

## Skills

**R19.13 (maintainer, 2026-12-14):** every procedure this work creates or changes is written
down as a skill, in the phase that creates it, not left as habit. Each is its own subtask at
activation.

| Phase | Skill                                            | Where                          | Covers                                                                                                                                                                                                                |
| ----- | ------------------------------------------------ | ------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| A     | `freminal-site-data` (new)                       | freminal `.opencode/skills/`   | What the bundle exports and from where; a change to config, CLI, themes or keybindings that must still generate; adding a new exported kind                                                                           |
| A     | `freminal-config-options` (amended)              | freminal `.opencode/skills/`   | The new option's description reaches the published reference (per the source chosen at activation)                                                                                                                    |
| A     | `freminal-release` (amended; Task 182)           | freminal `.opencode/skills/`   | The bundle and dispatch are part of a release; confirming the site picked it up                                                                                                                                       |
| B     | `freminal-escape-sequence-docs` (rewritten)      | freminal `.opencode/skills/`   | Data first: adding or changing a sequence file (fields, status values, user text versus internal notes, spec references, examples), regenerating the markdown, the changelog fragment; the "Last updated" log retired |
| B     | Skills that cite the coverage document (amended) | freminal `.opencode/skills/`   | `freminal-kitty-protocol-work`, `freminal-shell-integration`, `freminal-source-comments`, `freminal-terminfo`, `freminal-version-activation` and `agents.md` point at the data, not the old file                      |
| C     | `freminal-user-docs` (new)                       | freminal `.opencode/skills/`   | Writing for `docs/`: audience and voice, where a topic goes, no internal references, stable versus nightly visibility, when a change needs a docs update                                                              |
| D     | Website `AGENTS.md` and `agent-docs/`            | `fredsystems/freminal-website` | Architecture, theming, CSP and the theme-script hash, testing, as zabnatca-site has                                                                                                                                   |
| F     | Website data-sync skill (new)                    | website `.opencode/skills/`    | How `freminal-data/` arrives, that it is never edited by hand, re-running a sync, pinning or rolling back a channel                                                                                                   |

## Open questions (decide at activation)

- The configuration reference's source: doc comments on the `Config` structs exported as a
  schema, or the comments in `config_example.toml` parsed. The first is truer to the code;
  the second already exists and is maintained.
- Whether `ESCAPE_SEQUENCE_COVERAGE.md` stays as generated output or is deleted once the site
  renders the data, and whether `ESCAPE_SEQUENCE_GAPS.md` is published.
- Dispatch credentials: a GitHub App or a fine-grained token, and where it is stored.
- Whether the README's feature sections move to the site, leaving the README short.
- A stretch goal: escape-sequence examples rendered by the real emulator (feed the example to
  a headless `TerminalEmulator`, turn the snapshot into HTML), so each example shows exactly
  what freminal draws.
