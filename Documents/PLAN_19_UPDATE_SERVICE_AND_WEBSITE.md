# PLAN 19 — freminal.com: Website and Update Feed

**Status:** In progress. Activated on 2026-12-14, after Task 182 (the changelog) and Task 183
(the escape-sequence data) merged; breakdown signed off (PR #638). Merged on 2026-12-14:
Phase A (#640), Phase C (#641), 19.C18 (#643), and in `fredsystems/freminal-website` Phases D
(#1), E (#3), F (#4, with the commit fix #6) and the fixture refresh (#5); 19.G1 is done.
19.F3 is done (2026-12-15): `nightly-20261215`'s bundle was synced, committed by the App and
deployed. The freminal side ships in v0.13.2; per R19.23 the website phases do not gate that
release, so this task stays In progress until 19.G2–19.G4 (hosting, launch, post-launch check)
and 19.22 (the README) are done.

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
  (allowed by its SHA-256 hash in the CSP, with a test that fails when the hash is stale), and
  Pagefind search, as progressive enhancement: every page works with scripts blocked, and
  search is hidden then.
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
- **R19.10 — Structured escape-sequence data.** Delivered by Task 183 (`docs/vt/`; rulings
  R183.1–R183.11 in `PLAN_VERSION_130_2.md`). The site renders one page per sequence, the
  concept pages, and the full reference table.
- **R19.11 — User-facing docs live in freminal.** A new `docs/` directory in freminal holds
  the published prose (installation, configuration guide, layouts, shell integration,
  recording, terminfo, the kitty protocols from a user's view). Published text carries no
  task numbers or plan references; `site-data` checks this with Task 182's checker.
- **R19.12 — Generated references.** Configuration (every option with its default and
  description), command line, themes (the real palettes from `ALL_THEMES`, rendered as an
  HTML terminal mock-up per theme, so there are no screenshots to go stale), default
  keybindings, and the changelog (with an Atom feed).
- **R19.13 — Skills.** Every procedure this work creates or changes is written down as a
  skill, in the phase that creates it, as its own subtask (see "Skills" below).

Recorded at activation on 2026-12-14 (maintainer, answering the stub's open questions and the
recon findings):

- **R19.14 — The configuration reference comes from the code.** `freminal-common` derives
  `schemars::JsonSchema` on `Config`, its section structs and their enums, behind a new
  `schema` cargo feature that only xtask enables. Descriptions, types and enum values come
  from the schema (that is, from the `///` doc comments); defaults come from serialising
  `Config::default()`. Every option and every enum value must carry a doc comment, enforced by
  a test. `config_example.toml` stays as the hand-written example for users.
- **R19.15 — The generated Markdown stays.** `ESCAPE_SEQUENCE_COVERAGE.md` and
  `ESCAPE_SEQUENCE_GAPS.md` remain generated in the repository for agents and skills. The site
  shows status and importance on each sequence page and in the reference table; it has no
  separate gaps or roadmap page.
- **R19.16 — Dispatch through a GitHub App.** A fredsystems GitHub App with `contents: write`
  on `fredsystems/freminal-website` only. freminal holds its Client ID as the repository
  variable `SITE_SYNC_CLIENT_ID` (it is not secret) and its private key as the secret
  `SITE_SYNC_APP_PRIVATE_KEY` of the `site-sync` environment, which only `main` and `v*` tags
  may use (19.C18); the workflows mint a short-lived token with
  `actions/create-github-app-token` (`client-id` input; `app-id` is deprecated in v3). The
  website repository holds the same variable, and the key in its own `site-sync` environment
  (only `main` may use it), and uses the same App to push the synced data, so the push triggers its deploy (a push made
  with `GITHUB_TOKEN` would not) and the App is the ruleset's only bypass actor.
- **R19.17 — A failed dispatch never fails a release.** The dispatch step is
  `continue-on-error: true` and emits a warning annotation; the daily sync (R19.7.4) catches
  up.
- **R19.18 — The README is slimmed** once the site is live: intro, why freminal, a short
  feature list, a quick install, and links to freminal.com for installation, configuration,
  the command line, terminfo and the changelog. The roadmap table is removed.
- **R19.19 — Emulator-rendered examples are deferred** to `FUTURE_PLANS.md` (B.22).
- **R19.20 — The theme toggle stays, as new work.** Recon found that zabnatca-site has no
  toggle, no inline script, no CSP hash test, and serves from root nginx on port 80. R19.4 and
  R19.5 stand; the toggle, the hash test and the unprivileged image are built here, not copied.
- **R19.21 — The image is unprivileged:** `nginx/nginx-unprivileged`, UID 101, listening on
  8080; the maintainer's front nginx proxies to it.
- **R19.22 — Releases publish `SHA256SUMS`.** The release and nightly jobs write and attach
  it; `site-data` records each attached asset's name, size and SHA-256, so the feed is built
  from the bundle with no API calls.
- **R19.23 — One task, both repositories.** All work is numbered 19.N. freminal-side phases
  ship in v0.13.2; the website-repository phases do not gate any freminal release.

Decided by the orchestrator at activation, within the rulings above:

- **R19.24 — Bundle format** (the contract between the two repositories; full field list in
  19.1 and in the `freminal-site-data` skill). `site-data.tar.gz` holds a `site-data/`
  directory: `manifest.json`, `config.json`, `cli.json`, `themes.json`, `keybindings.json`,
  `changelog.json`, `vt/sequences.json`, `vt/sources.json`, `vt/concepts/*.md`, `docs/*.md`,
  and, only when built by a release job, `assets.json`. The output is byte-for-byte
  reproducible: keys and lists sorted, no timestamps other than the commit date. Every file
  carries no field the site must not publish; `internal_notes` is never exported. Breaking
  changes bump `manifest.json`'s `schema_version`.
- **R19.25 — Output types are separate from input types.** `site-data` defines its own
  `Serialize` output structs and maps the changelog, vt and config data into them, so a field
  added to an input schema is never published by accident.
- **R19.26 — URLs.** Stable at `/docs/…`, `/docs/vt/…`; nightly at `/nightly/docs/…`, with a
  banner and a link to the stable page. The download page lists both channels. With no JS
  for platform detection (R19.4), the download page lists every platform in a fixed order.
- **R19.27 — A missing channel builds.** Until the first stable release carries a bundle, the
  site builds from the nightly data alone: stable pages and `/v1/latest.json` are omitted, and
  the download page shows the nightly only. Public launch (19.G3) waits for the first stable
  bundle (v0.13.2).
- **R19.28 — The website's default branch is `main`.**

## Site map

| Path                   | Content                                                                                   |
| ---------------------- | ----------------------------------------------------------------------------------------- |
| `/`                    | Landing page (copy adapted from the README)                                               |
| `/download`            | Stable and nightly, per platform: deb, rpm, AppImage, binary, macOS app, Windows exe, Nix |
| `/docs/…`              | The `docs/` prose, plus the generated configuration, keybindings, themes and CLI pages    |
| `/docs/vt/…`           | Overview, full reference table, one page per sequence, concept pages                      |
| `/nightly/docs/…`      | The same, from the nightly data                                                           |
| `/changelog`           | Every release, newest first, plus Unreleased from the nightly data                        |
| `/changelog/<version>` | One release                                                                               |
| `/changelog.xml`       | Atom feed                                                                                 |
| `/v1/latest.json`      | Update feed for Task 18                                                                   |

Release assets (from `deploy.yaml` and `nightly.yml` at activation):
`freminal-<ver>-linux-{amd64,arm64}` (binary, `.AppImage`, `.deb`, `.rpm`),
`freminal-<ver>-macos-arm64` (binary, `.app.zip`), `freminal-<ver>-windows-amd64.exe`, and
`freminal.ti`; plus `SHA256SUMS` and `site-data.tar.gz` from this task. Nightly tags are
`nightly-YYYYMMDD[.N]`, each its own prerelease.

## Execution model

Phases and branches:

- **A — freminal: the bundle** (19.1–19.12), branch `task-19/site-data`, one PR.
- **C — freminal: user docs** (19.13–19.21), branch `task-19/user-docs`, one PR; 19.22 (the
  README) is a separate small PR after the site is live.
- **D — website: scaffold** (19.D1–19.D8), **E — pages** (19.E1–19.E11), **F — data sync**
  (19.F1–19.F4), in `fredsystems/freminal-website`, one PR per phase.
- **G — maintainer** (19.G1–19.G4): the App, DNS, the front nginx, the container.

Order and parallelism:

- A and D run in parallel (different repositories).
- 19.1 is A's foundation: the output types every later A subtask fills. 19.2–19.7 are then
  independent of each other except 19.3 → 19.4 (schema feature before its export).
- C's 19.13 (the `docs/` front-matter rules and the skill) comes first; the per-topic pages
  19.14–19.20 are parallel-safe (one new file each). C merges after A, because A's 19.7
  exports `docs/`.
- E starts when D is merged; it develops against a fixture bundle produced by `cargo xtask
  site-data` from freminal `main` after A merges (committed as `test/fixtures/site-data/`).
- F needs A merged and 19.G1 (the App) done.
- 19.G3 (public launch) needs E and F merged and the first stable bundle (v0.13.2).

Creating `fredsystems/freminal-website` (19.D1) is outward-facing and needs the maintainer's
explicit go-ahead at that point.

## Phase A — freminal: the bundle

Shared rules for every A subtask: work in the `task-19/site-data` worktree; touch only the
named files; no `unwrap`/`expect` outside tests; new dependencies pinned to a full version and
sorted; tests first where behaviour is being pinned. Verification for every subtask:
`cargo xtask test`, `cargo clippy --all-targets --all-features -- -D warnings`,
`cargo machete`, plus the subtask's own commands.

### 19.1 — The `site-data` command and its output types

- **Scope:** `xtask/src/site_data/mod.rs`, `xtask/src/site_data/output.rs` (new),
  `xtask/src/main.rs` (one `Command::SiteData` variant and its dispatch), `xtask/Cargo.toml`,
  root `Cargo.toml` (`serde_json` in `[workspace.dependencies]`).
- **What:** `cargo xtask site-data --out <dir> [--channel stable|nightly] [--tag <tag>]
  [--assets <dir>]`. It writes `<dir>/site-data/` and `<dir>/site-data.tar.gz`. Define every
  output struct in `output.rs` (`Serialize` only), with these files and top-level shapes:
  - `manifest.json`: `{schema_version: 1, channel, version, tag, commit, commit_date}`
    (`version` from the workspace `Cargo.toml`; `commit`/`commit_date` from `git`).
  - `config.json`: `{sections: [{key, description, options: [{key, type, default,
    description, values: [{value, description}], deprecated}]}]}` (`default` is the TOML
    literal as a string).
  - `cli.json`: `{name, about, args: [{long, short, value_name, help, default,
    possible_values}]}`.
  - `themes.json`: `[{slug, name, default: bool, foreground, background, cursor, cursor_text,
    selection_bg, selection_fg, ansi: [16]}]`, colours as `#rrggbb`.
  - `keybindings.json`: `[{action, label, description, defaults: [{key, ctrl, shift, alt}]}]`.
  - `changelog.json`: `{released: [{version, date, highlights, entries}], unreleased:
    [entries]}`, each entry `{kind, area, summary, details, migration, platforms, prs, issues,
    advisories}`.
  - `vt/sequences.json`, `vt/sources.json`, `vt/concepts/*.md`, `docs/*.md`: filled in 19.6
    and 19.7.
  - `assets.json`: `[{name, size, sha256, url}]`, written only with `--assets`.
  This subtask writes `manifest.json` and empty arrays for the rest; JSON is written
  pretty-printed with sorted keys and a trailing newline; the tarball has fixed mtimes and
  ordering so the same input gives the same bytes.
- **Tests:** manifest fields; two runs give byte-identical output; `--assets` absent means no
  `assets.json`.
- **Done:** `site_data/{mod,output}.rs`, `--commit`/`--commit-date` overrides keep tests off
  git; `sha2` added for the checksums.

### 19.2 — Themes and keybindings

- **Scope:** `xtask/src/site_data/themes.rs`, `xtask/src/site_data/keybindings.rs` (new),
  `xtask/src/site_data/mod.rs`, `xtask/Cargo.toml` (path dependency on `freminal-common`).
- **What:** map `freminal_common::themes::all_themes()` into `themes.json`
  (`default` is `DEFAULT_THEME`'s slug). Map `KeyAction::ALL` with `name()`, `display_label()`
  and `BindingMap::default()` into `keybindings.json`; `description` comes from the
  `KeyAction` schema added in 19.3 (wire it there; until then empty). Combos are exported as
  structured keys, never as display strings, so the site formats both the `Ctrl+` and `⌘`
  forms.
- **Tests:** 27 themes with 16 ANSI colours each; every `KeyAction` appears once; the
  New Tab default is exported as its structured combo.
- **Done:** `site_data/{themes,keybindings}.rs`; 27 themes, 64 actions, descriptions empty
  until 19.4.

### 19.3 — The `schema` feature in `freminal-common`

- **Scope:** `freminal-common/Cargo.toml`, `freminal-common/src/config.rs`,
  `freminal-common/src/keybindings.rs`, root `Cargo.toml` (`schemars` in
  `[workspace.dependencies]`, latest 1.x, exact pin).
- **What:** an optional `schemars` dependency behind a `schema` feature; `#[cfg_attr(feature
  = "schema", derive(schemars::JsonSchema))]` on `Config`, every section struct, every enum
  they use, and `KeyAction`. No behaviour change. Write the four missing doc comments
  (`FontConfig::family`, `size`; `CursorConfig::shape`, `blink`) and a doc comment on every
  enum variant used by a config option, moving each value list from `config_example.toml`'s
  prose into the variant docs (the example keeps its own text).
- **Tests:** `every_config_option_has_a_description` and
  `every_config_enum_value_has_a_description` (with the feature on), walking the generated
  schema. `cargo xtask check-windows` and `cargo machete` stay green (the feature is off in
  every non-xtask build).
- **Note:** `--all-features` (used by `cargo xtask test`, clippy and `check-windows`) turns
  `schema` on in every workspace build, and `schemars` brings `serde_json`'s
  `PartialEq<Value>` impls with it. That made twelve `assert_eq!(x, [])` test asserts in nine
  files ambiguous; they now compare `x.len()` with 0 (`assert!(x.is_empty())` trips
  `clippy::assert_is_empty`, which suggests the ambiguous form). The scope was widened to
  those test files, `gui_theme.rs` (`StyleProfile`) and a doc comment on every `Config` field.
- **Done:** schema derives, banners made plain comments, docs added, three schema tests.

### 19.4 — Configuration export

- **Scope:** `xtask/src/site_data/config.rs` (new), `xtask/src/site_data/mod.rs`,
  `xtask/Cargo.toml` (enable `freminal-common/schema`).
- **What:** walk `schemars::schema_for!(Config)` into `config.json` sections in `Config`
  field order: descriptions, types, enum values with their descriptions, and `deprecated`
  (from the doc comment's "Deprecated" lead, as for `LoggingConfig::write_to_file`); defaults
  from `toml::Value` of `Config::default()`. `keybindings` is exported as a section whose
  description links to the keybindings page, with no options.
- **Tests:** every leaf field appears once; `font.size` has default `12.0`; an enum option
  lists all its values; the output contains no option without a description.
- **Done:** 24 sections, 81 options; `version` and `managed_by` excluded by a named list;
  rustdoc links flattened; xtask's `serde_json` gets `preserve_order` for field order;
  developer-only wording in a dozen config doc comments rewritten for users.

### 19.5 — Command line and changelog

- **Scope:** `xtask/src/site_data/cli.rs`, `xtask/src/site_data/changelog.rs` (new),
  `xtask/src/site_data/mod.rs`, `xtask/src/changelog/mod.rs` (make `load_data` and the data
  types `pub(crate)`; no other change).
- **What:** `freminal_common::args::Args::command()` into `cli.json` (hidden args excluded);
  the changelog's released versions (newest first) and fragments into `changelog.json`,
  mapped into the output types.
- **Tests:** `--layout` is present with its help text; the newest released version is first;
  a fragment appears under `unreleased`.
- **Done:** `site_data/{cli,changelog}.rs`; `CliArg.long` is nullable (the positional
  command and `-e`); `about` is the short description, not the type's developer docs.

### 19.6 — Escape-sequence data

- **Scope:** `xtask/src/site_data/vt.rs` (new), `xtask/src/site_data/mod.rs`,
  `xtask/src/vt/mod.rs` (make `read_tree` and the tree types `pub(crate)`; no other change).
- **What:** map every entry into `vt/sequences.json` without `internal_notes`, sources into
  `vt/sources.json`, and copy `docs/vt/concepts/*.md`. The export runs the same validation as
  `cargo xtask vt check` first and fails on any problem.
- **Tests:** 284 entries; no output contains an entry's `internal_notes` text (checked
  against a fixture entry with a unique marker); concept files are copied byte for byte.
- **Done:** `site_data/vt.rs`, `Vt*` output types; runs `vt check` first; 284 entries, 37
  sources, 6 concepts.

### 19.7 — `docs/` export and the published-text check

- **Scope:** `xtask/src/site_data/docs.rs` (new), `xtask/src/site_data/mod.rs`,
  `xtask/src/published_text.rs` (only if a new public helper is needed).
- **What:** copy `docs/*.md` (not `docs/vt/`) into the bundle, requiring YAML front matter
  with `title`, `description` (≤ 200 characters) and `order` (integer), and nothing else. Run
  `published_text` over every exported free-text field: docs bodies, config and keybinding
  descriptions, CLI help, theme names. Any problem fails the command with the file and field.
- **Tests:** a doc missing `title` fails; a config description containing a task reference
  fails; the real tree passes (with an empty `docs/` until Phase C).
- **Done:** `site_data/{docs,published}.rs`; hand-parsed front-matter subset (documented in
  `docs.rs`); the config walk is in place for 19.4.

### 19.8 — Run `site-data` in CI

- **Scope:** `.github/workflows/ci.yml`.
- **What:** a `cargo xtask site-data --out target/site-data` step in the `check` job's
  ubuntu-latest stable leg, beside `check-docs`. No new job, so `ci-success` needs no change.
- **Verification:** the step runs on the PR.
- **Done:** step added after `check-docs`; actionlint clean.

### 19.9 — `SHA256SUMS` and the bundle on releases

- **Scope:** `.github/workflows/deploy.yaml`, `.github/workflows/nightly.yml`.
- **What:** in each `release` job, before the release is created: run `cargo xtask site-data
  --out site-out --channel <stable|nightly> --tag <tag> --assets artifacts`, copy
  `site-out/site-data.tar.gz` into `artifacts/`, then write `artifacts/SHA256SUMS`
  (`sha256sum` over every other file in `artifacts/`, sorted by name). Both are attached by the
  existing `files: artifacts/*`. `assets.json` lists every file except the bundle itself, with
  `url` built from the tag.
- **Verification:** `actionlint` (via pre-commit) clean; a `workflow_dispatch` dry run of the
  nightly is the maintainer's call (outward-facing).
- **Done:** both `release` jobs build the bundle, then write `SHA256SUMS` over every other
  file; changelog fragment `release-checksums-and-site-data.toml`.

### 19.10 — The dispatch

- **Scope:** `.github/workflows/deploy.yaml`, `.github/workflows/nightly.yml`.
- **What:** after the release step: `actions/create-github-app-token` (SHA-pinned, exact tag
  comment) with `client-id: vars.SITE_SYNC_CLIENT_ID` and `SITE_SYNC_APP_PRIVATE_KEY`,
  `owner: fredsystems`,
  `repositories: freminal-website`; then `gh api repos/fredsystems/freminal-website/dispatches`
  with `event_type: freminal-site-data` and `client_payload: {channel, tag, sha256}` (the
  bundle's hash). Both steps `continue-on-error: true` with a `::warning::` on failure (R19.17).
- **Verification:** `actionlint` clean.
- **Done:** token (`create-github-app-token` v3.4.0, `client-id` from the
  `SITE_SYNC_CLIENT_ID` variable, `permission-contents: write`), `gh api` dispatch and a
  warning step, in both `release` jobs.

### 19.11 — Skill: `freminal-site-data` (new)

- **Scope:** `.opencode/skills/freminal-site-data/SKILL.md`, `agents.md` (skills table row).
- **What:** what the bundle exports and from where (the R19.24 field list); the rule that a
  change to config, CLI, themes, keybindings, changelog, vt data or `docs/` must still
  generate; adding a new exported kind (output type, schema version bump, website Zod schema in
  step); never exporting internal fields.
- **Done:** skill written; `agents.md` row added.

### 19.12 — Skill amendments

- **Scope:** `.opencode/skills/freminal-config-options/SKILL.md`,
  `.opencode/skills/freminal-release/SKILL.md`.
- **What:** config options: a new option and each enum value need a user-facing doc comment,
  because it is the published description (the schema test enforces it). Release: the bundle
  and `SHA256SUMS` are part of every release and nightly; confirm the dispatch ran and the
  website's sync committed the new data; a failed dispatch is caught by the daily sync.
- **Done:** `freminal-release` amended; `freminal-config-options` amended after 19.3 landed.

### Cleanup

- **19.C1 — The documented clippy command misses xtask.** Found during 19.2: `agents.md`'s
  verification command `cargo clippy --all-targets --all-features -- -D warnings` lints only
  the `default-members`, which leave out `xtask` (and `freminal-windowing`).
  - **Impact:** an agent following `agents.md` could commit xtask code that fails clippy
    locally unnoticed. CI is not affected: `cargo xtask check` (the `check` matrix) and
    `cargo xtask lint` lint `--workspace --exclude portable-pty`, and the pre-commit
    `cargo-clippy` hook runs `--workspace`.
  - **Fix:** `agents.md` (the command table and the verification suite) now says
    `cargo clippy --workspace --all-targets --all-features -- -D warnings`. No CI change.
  - **Resolved** in the `docs: 19.C1` commit.
- **19.C2 — `KeyAction`'s serde names disagreed with `name()`.** Found during 19.3: serde's
  `snake_case` wrote `switch_to_tab1` while `name()` and `FromStr` (the config-file form) use
  `switch_to_tab_1`.
  - **Impact:** none for users: no user-visible file serialises `KeyAction` with serde
    (`[keybindings]` keys are strings parsed by `FromStr`). The JSON schema's values and the
    site-data lookup used the serde form.
  - **Fix:** `rename` to the `name()` form with an `alias` for the old one on the nine numbered
    tab variants; tests that every action round-trips as `name()` and the old forms still load.
    No changelog fragment (nothing user-visible).
  - **Resolved** in the `fix(common): 19.C2` commit.
- **19.C3 — `toggle_recording`'s doc comment named the wrong file.** Surfaced during 19.18.
  - **Surfaced:** 19.18 (`docs/recording.md`).
  - **Impact:** the `KeyAction::ToggleRecording` doc comment said recordings are named
    `YYYY-MM-DD_HHMMSS.frec`; the code writes `freminal-<secs>.frec` (seconds since the Unix
    epoch). A comment in `gui/recording.rs` gave a third form.
  - **Fix:** both comments state the real name and folder. Comments only; no changelog fragment.
  - **Resolved** in the `docs: 19.C3` commit.
- **19.C4 — Published vt data was stale.**
  - **Surfaced:** 19.20 (`docs/kitty-protocols.md`).
  - **Impact:** the `osc-66` summary said the text is shown at normal size; the parser consumes
    the whole sequence and drops its text. Fourteen published `planned` fields still said
    v0.13.2 for work since moved to v0.13.3 (Tasks 103, 141) or v0.13.4 (Tasks 142–144).
  - **Fix:** the summary states what the code does; each `planned` field (and the matching
    `internal_notes` mention) names its task's current version; `vt render` regenerated the
    coverage and gaps documents.
  - **Resolved** in the `docs: 19.C4` commit.
- **19.C5 — `LAYOUT_FORMAT.md` had drifted from the code.**
  - **Surfaced:** 19.16 (`docs/layouts.md`).
  - **Impact:** the format reference described "Load Layout..." with a prompt and an append
    mode ("Load Layout in New Tab..."), a Settings "Layouts" tab with a topology preview,
    auto-save on clean exit only, Linux-only `/proc` working directories, a saved foreground
    process comment, and `~` expansion in `directory` only. None of that matches the code.
  - **Fix:** each passage rewritten to the code: one menu entry per layout that replaces the
    window with no prompt and no append mode; the "Startup" tab (name, description, Delete);
    auto-save about once a minute on change and at close, whatever `restore_last_session`
    says; OSC 7 first, then the OS process on Linux, macOS and Windows; no `command`, `shell`,
    `env` or process recorded; a leading `~` expanded in every substituted field.
  - **Resolved** in the `docs: 19.C5` commit.
- **19.C6 — `FREC_FORMAT.md` described behaviour the recorder does not have.**
  - **Surfaced:** 19.18 (`docs/recording.md`).
  - **Impact:** the format reference said mouse moves are debounced to about ten writes a
    second (every move is written, `coalesced_count` always 1), that the initial topology is
    the full tree (it is empty with `--recording-path`; only the runtime toggle snapshots the
    live tree), and implied all 23 event types are written (twelve never are).
  - **Fix:** the event table gains a "Written" column marking the twelve as "defined, not
    currently written" (they stay in the format; decoders accept them); the MouseMove,
    WindowMove and initial-topology text says what the code does.
  - **Resolved** in the `docs: 19.C6` commit.
- **19.C7 — README installation facts were wrong or incomplete.**
  - **Surfaced:** 19.14 (`docs/install.md`).
  - **Impact:** `nix run` / `nix profile install github:fredsystems/freminal` fail (the flake has
    no default package); `cargo install --git` without a package name is ambiguous (the
    workspace has the `freminal` and `xtask` binaries); the Home Manager example used the
    deprecated `theme.name` and lacked `pkgs` and `home-manager`; the asset list missed the
    `.rpm`, AppImage, bare binaries, `freminal.ti` and `SHA256SUMS`.
  - **Fix:** facts only, in place; the slimming stays 19.22.
  - **Resolved** in the `docs: 19.C7` commit.
- **19.C8 — Config-loading comments disagreed with the loader.**
  - **Surfaced:** 19.15 (`docs/configuration.md`).
  - **Impact:** `apply_cli_overrides`'s comment gave the order "CLI > TOML > env var > system
    config > defaults"; the loader applies defaults, the system file, the user file, the
    `FREMINAL_CONFIG` file, then the CLI, and `--config` replaces the three files. The
    `[startup]` doc comments (published in the configuration reference), `config_example.toml`
    and the README named `~/.config/freminal/` as the only location and said the session is
    saved only when `restore_last_session` is on. The code honours `$XDG_CONFIG_HOME` (through
    `directories`), so this is comment-only, and it saves the session regardless of the setting.
  - **Fix:** the comments, doc comments, example file and README table state the real order,
    the per-platform config directory and the save-always behaviour. No behaviour change; no
    changelog fragment.
  - **Resolved** in the `docs: 19.C8` commit.
- **19.C9 — Shell-feature and shell-integration pointers were stale.**
  - **Surfaced:** 19.17 (`docs/shell-integration.md`).
  - **Impact:** the `shell_features.rs` module doc said the scripts test
    `FREMINAL_SHELL_FEATURES` with a substring match; they match whole comma-separated items.
    The `osc-133-freminal` concept page sent readers to `shell-integration/README.md`, which is
    now a pointer to the user guide.
  - **Fix:** the module doc describes the whole-item match; the concept page links the
    shell integration guide.
  - **Resolved** in the `docs: 19.C9` commit.
  - **Deferred:** the scripts' own comments are also stale (the zsh `freminal-integration`
    header says it runs after the user's startup files, which `.zshenv` contradicts; the bash
    and zsh scripts name `~/.local/share/freminal` where the code uses the config directory's
    `shell-integration/`). Editing a shipped script needs a version-marker bump, so these wait
    for the next change that touches the scripts for a behavioural reason.
- **19.C17 — Published-data inaccuracies found by the website review.**
  - **Surfaced:** Phase E (an automated review of the website PR against a fixture bundle
    generated from `main`).
  - **Impact:** the escape-sequence data and the config and command-line help published on
    the site stated wrong facts: S8C1T terminator handling, OSC validation stages and the
    bare-ESC rule (`osc-parsing`); what still resets input modes (`osc-133-freminal`); which
    notification route has which limits (`osc-99`); which code point a variation selector
    looks at (`text-and-width`); inverted SRM set/reset; a shell-unsafe HPA example; the OSC
    1337 `File=` syntax; the OSC 10-19 chain example; no OSC 777 entry; `BellMode`'s values;
    what `guard_app_quit` does; when the session is saved and restored; what
    `--write-logs-to-file` does; command examples that ran together.
  - **Fix:** each item verified against the code and the cited spec before changing.
  - **Resolved (vt)** in the `docs: 19.C17 -- vt data` commit: `osc-parsing` gains the
    UTF-8-boundary rule for C1 `OSC`/`ST`, per-target validation, and the LF and CAN/SUB
    cases of the bare-ESC rule; `osc-133-freminal` says RIS and Reset Terminal still reset the
    modes; `osc-99` scopes the macOS/Windows limits to the system route; `text-and-width`
    says the selector acts on the preceding code point, with both examples; SRM (`ansi-mode-12`)
    set/reset corrected per ECMA-48 7.2.15 and VT510; the HPA example uses a single-quoted
    format (the only affected example); OSC 1337 shows `File=args : base64`; the OSC 13 chain
    example starts at 13 and applies at 17; OSC 66 says the payload is discarded; a new
    `osc-777` entry (status `partial`: a non-`notify` prefix is shown as an untitled
    notification rather than ignored) with a new `urxvtperl` source. No item was rejected.
  - **Resolved (config and CLI)** in the `docs: 19.C17 -- config and CLI` commit: `BellMode`
    and `bell.mode` list all four values with the default; `guard_app_quit` says it currently
    has no effect (nothing reads it; Quit and Quit All are guarded by `enabled` and
    `unknown_blocks`) and tells Quit from Quit All; `restore_last_session` lists every case
    that skips the restore and when the session is saved; `--write-logs-to-file` is marked
    deprecated and ignored and says where logs go; the positional command examples are separate
    paragraphs, so they stay separate in the exported Markdown and in `--help`.
- **19.C16 — `config.json` embeds a website URL.**
  - **Surfaced:** Phase E.
  - **Impact:** `config.json`'s `keybindings` section description embeds the site path
    `/docs/keybindings/`, tying freminal's data to the website's URL layout.
  - **Fix when taken up:** export a structured cross-reference (for example
    `reference: "keybindings"`) instead of a URL in the text, with a `schema_version` bump and
    the website schema in step.
  - **Scheduling:** not scheduled; the site handles it today.
- **19.C18 — The site-sync key was readable from any branch.**
  - **Surfaced:** the Phase F security review.
  - **Impact:** `SITE_SYNC_APP_PRIVATE_KEY` was a repository secret, so a workflow pushed to any
    branch of freminal or the website could read it and act as the ruleset's bypass actor.
  - **Fix:** the key is a secret of a `site-sync` environment in each repository (freminal:
    `main` and `v*` tags; website: `main`), and the repository-level copies are deleted. In
    freminal the website notification moves into its own `notify-website` job in `deploy.yaml`
    and `nightly.yml`, running in that environment, with the bundle's hash passed from the
    release job; the job never fails a release. The website's sync job runs in its environment.
  - **Resolved (2026-12-14)** in `ci: 19.C18 -- notify the website from a site-sync environment
    job`; the environments and secrets were set up the same day.

## Phase C — freminal: user docs

Shared rules: one new file per subtask unless named; front matter per 19.7; no task numbers,
plan references or internal file paths in the prose; facts checked against the code, not the
old documents. Verification: `cargo xtask site-data --out target/site-data`,
`cargo xtask lint-markdown`.

### 19.13 — Skill: `freminal-user-docs` (new)

- **Scope:** `.opencode/skills/freminal-user-docs/SKILL.md`, `agents.md` (skills table row).
- **What:** audience and voice; where a topic goes (`docs/` versus generated references versus
  `Documents/`); front matter; no internal references; stable versus nightly visibility (the
  nightly docs show unreleased behaviour); when a code change needs a docs change in the same
  PR.
- **Done:** skill written (pages, `order` values, website link and heading rules); `agents.md` row added.

### 19.14 — `docs/install.md`

From the README's Installation and the flake: Nix (`packages`, `overlays.default`,
`homeManagerModules.default`, `nixosModules.default` with `programs.freminal.terminfo`), deb,
rpm, AppImage, binary, macOS app, Windows exe, from source.

- **Done:** `docs/install.md` (order 10); flake commands name `#freminal` (there is no default package).

### 19.15 — `docs/configuration.md`

The guide: file location, `--config`, hot reload, layering, the Settings window, home-manager
`programs.freminal.settings`; links to the generated reference for every option.

- **Done:** `docs/configuration.md` (order 20): location, `--config`, layering incl. `FREMINAL_CONFIG`, Settings, reload, home-manager.

### 19.16 — `docs/layouts.md`

The user view of `Documents/LAYOUT_FORMAT.md` (which stays as the format reference).

- **Done:** `docs/layouts.md` (order 30), following the code where `LAYOUT_FORMAT.md` is stale (see 19.C5).

### 19.17 — `docs/shell-integration.md`

From `shell-integration/README.md`; that README becomes a pointer to this page (in scope).

- **Done:** `docs/shell-integration.md` (order 40); `shell-integration/README.md` is a pointer (its version marker kept).

### 19.18 — `docs/recording.md`

`--recording-path`, what is recorded, `sequence_decoder.py`; `Documents/FREC_FORMAT.md` stays
the format reference.

- **Done:** `docs/recording.md` (order 60): flag and runtime toggle, privacy, what is written, the decoder.

### 19.19 — `docs/terminfo.md`

From the README's Terminfo section: `TERM=xterm-freminal`, installing the entry, remote hosts.

- **Done:** `docs/terminfo.md` (order 50): `xterm-freminal`, per-pane entry, system and remote installs, `[shell] term`, sudo.

### 19.20 — `docs/kitty-protocols.md`

Which kitty protocols freminal supports and how far, from a user's view, with links to the
sequence pages; facts from `docs/vt/` and `Documents/KITTY_PROTOCOL_REFERENCE.md`, without its
task references.

- **Done:** `docs/kitty-protocols.md` (order 70): per-protocol support from the vt data, no dates or versions.

### 19.21 — Phase C review pass

READ-ONLY review of 19.14–19.20 against the code (every flag, option name and path verified)
before the PR.

- **Done:** independent review of the seven pages: 6 wrong or unverifiable claims, 11 misleading, 9 nits, all fixed (none rejected; OSC 7501 confirmed in kitty's spec and linked); `LAYOUT_FORMAT.md` `monitor` and ratio range, and the `ReloadConfig` and `reload_config_from_disk` doc comments, corrected to the code.

### 19.22 — Slim the README (after 19.G3)

- **Scope:** `README.md`.
- **What:** per R19.18. Separate PR, after the site is live, so no link points at a page that
  does not exist.

## Phase D — website: scaffold

In `fredsystems/freminal-website`. Shared rules: TypeScript strict; Biome and prettier clean;
no JavaScript beyond R19.4's two exceptions; every action SHA-pinned with an exact tag
comment. Verification for every subtask: `npm run check`, `npm run lint`, `npm run
format:check`, `npm test`, `npm run test:e2e`, and the flake's pre-commit hooks.

- **19.D1 — Create the repository** (maintainer go-ahead required): public, default branch
  `main`, MIT licence, from an empty tree; ruleset `default` requiring the three CI checks
  (D6), with the App (19.G1) as the only bypass actor once it exists.
- **19.D2 — Toolchain:** `package.json` (exact pins as zabnatca-site, `"license": "MIT"`),
  `astro.config.mjs` (`site: "https://freminal.com"`, static, directory format, sitemap),
  `tsconfig.json` (strictest), `biome.json`, `.prettierrc`, `flake.nix` (`mkCheck` as
  zabnatca-site; `default` and `e2e` shells), `.envrc`, `renovate.json`.
- **19.D3 — Theme:** `_flavors.scss`, `_tokens.scss`, `_theme.scss` from zabnatca-site
  without its brand colours; Mocha and Latte emitted under `[data-theme]`, with
  `@media (prefers-color-scheme)` choosing when no choice is stored.
- **19.D4 — Theme toggle and its hash:** a three-state toggle (auto, dark, light) in
  `BaseLayout.astro`; an inline script that applies the stored choice before first paint and
  wires the toggle; the toggle is hidden without JS. A vitest that computes the script's
  SHA-256 and fails if `nginx.conf`'s CSP does not carry it.
- **19.D5 — Container:** `Dockerfile` (digest-pinned `node:26-alpine` build,
  digest-pinned `nginx/nginx-unprivileged` serve, UID 101, port 8080, `COPY` of
  `freminal-data/` with no network), `nginx.conf` (cache map, server-level headers, CSP
  `script-src 'self' 'sha256-…'` plus Pagefind's needs, `/healthz`, styled 404),
  `.dockerignore`. Verified by `docker run --read-only --tmpfs /tmp --cap-drop ALL`.
- **19.D6 — CI:** `lint.yaml` (pre-commit), `test.yaml` (types, lint, unit; e2e and axe),
  `deploy.yaml` (GHCR, `latest` + sha tags, provenance, SBOM, attestation), on `main`.
- **19.D7 — Base layout:** header, navigation (Docs, VT reference, Download, Changelog,
  GitHub, Discord), footer, skip link, favicon and logo from freminal's
  `assets/source/freminal-icon-mark.svg` and `assets/logo.png`, styled 404, Playwright and axe
  smoke tests in both themes.
- **19.D8 — `AGENTS.md` and `agent-docs/`:** architecture (the R19.6 split, data arrival),
  theming (the toggle, the CSP hash and how to update it), testing, content (the landing copy
  is the only hand-written content).

## Phase E — website: pages

Each page renders from `freminal-data/<channel>/` through Zod schemas that mirror the bundle
(`schema_version` 1); a schema mismatch fails the build. Each subtask adds its route(s), unit
tests for any transform, and e2e/axe coverage. Shared verification as Phase D.

- **19.E1 — Data loading:** Zod schemas for every bundle file; loaders for both channels;
  the missing-channel rule (R19.27); the fixture bundle under `test/fixtures/site-data/`.
- **19.E2 — Landing page** (`/`), copy adapted from the README.
- **19.E3 — Download page** (`/download`): both channels from `assets.json`, every platform
  in a fixed order, sizes and SHA-256, Nix instructions.
- **19.E4 — Docs pages** (`/docs/<slug>`, `/nightly/docs/<slug>`) from `docs/*.md`, ordered
  by `order`, Shiki-highlighted (Mocha/Latte), nightly banner.
- **19.E5 — Configuration reference** from `config.json`.
- **19.E6 — Keybindings** from `keybindings.json`, with both the `Ctrl+` and `⌘` forms.
- **19.E7 — Themes gallery and CLI page:** one HTML terminal mock-up per theme from
  `themes.json`; the CLI reference from `cli.json`.
- **19.E8 — VT reference:** overview, the full table (status and importance), one page per
  sequence with its references to `sources.json`, the concept pages.
- **19.E9 — Changelog:** `/changelog` (Unreleased from nightly, then released), one page per
  version, `/changelog.xml` (Atom).
- **19.E10 — Update feed:** `/v1/latest.json` from the stable manifest and `assets.json`, in
  Plan 18's format (`sha256sums_url` points at the release's `SHA256SUMS`); a test validates
  it against that format.
- **19.E11 — Search:** Pagefind at build time; the search box hidden without JS; CSP updated
  and its test extended.

## Phase F — website: data sync

- **19.F1 — Sync workflow** (`sync-data.yaml`): triggers `repository_dispatch`
  (`freminal-site-data`), daily `schedule`, and `workflow_dispatch` (channel, tag). Mints the
  App token; downloads `site-data.tar.gz` from the freminal release; verifies its SHA-256
  against the payload and the release's `SHA256SUMS`; replaces `freminal-data/<channel>/`;
  writes `freminal-data/<channel>.lock.json` (`{tag, commit, sha256}`); commits and pushes to
  `main` as the App. The scheduled run picks the newest stable release and newest nightly
  prerelease and does nothing when the lock already matches.
- **19.F2 — Tests:** the selection and verification logic as a small TypeScript module with
  vitest (hash mismatch refused, unchanged lock is a no-op).
- **19.F3 — First sync:** run it manually for the nightly channel (maintainer go-ahead).
- **19.F4 — Skill:** website `.opencode/skills/freminal-data-sync/SKILL.md`: how
  `freminal-data/` arrives, that it is never edited by hand, re-running a sync, pinning or
  rolling back a channel (`workflow_dispatch` with an older tag).

## Phase G — maintainer

- **19.G1 — The GitHub App** (R19.16): create it, install it on `freminal-website`, add the
  `SITE_SYNC_CLIENT_ID` variable to both repositories and the `SITE_SYNC_APP_PRIVATE_KEY`
  secret to each repository's `site-sync` environment, add it as the ruleset bypass actor.
- **19.G2 — Container:** run the image on the maintainer's infrastructure with automatic
  `latest` updates, `--read-only --tmpfs /tmp --cap-drop ALL`.
- **19.G3 — Launch:** DNS for `freminal.com` and the front nginx (redirects from the other
  domains, TLS, proxy to 8080), after the first stable bundle.
- **19.G4 — Post-launch check:** every page loads; `/v1/latest.json` matches the release;
  the next nightly arrives through the dispatch.

## Skills

| Phase | Skill                                       | Where                          | Subtask |
| ----- | ------------------------------------------- | ------------------------------ | ------- |
| A     | `freminal-site-data` (new)                  | freminal `.opencode/skills/`   | 19.11   |
| A     | `freminal-config-options` (amended)         | freminal `.opencode/skills/`   | 19.12   |
| A     | `freminal-release` (amended)                | freminal `.opencode/skills/`   | 19.12   |
| B     | `freminal-escape-sequence-docs` (rewritten) | freminal `.opencode/skills/`   | Done    |
| C     | `freminal-user-docs` (new)                  | freminal `.opencode/skills/`   | 19.13   |
| D     | Website `AGENTS.md` and `agent-docs/`       | `fredsystems/freminal-website` | 19.D8   |
| F     | `freminal-data-sync` (new)                  | website `.opencode/skills/`    | 19.F4   |

Phase B (the escape-sequence data) became Task 183 and is complete (PR #632).

## Out of scope

- The home-manager module's own option list (`nix/home-manager-module.nix`), which mirrors
  the configuration by hand; generating it from the schema is a possible follow-up.
- Compressed release archives (Plan 18, 18.9); the feed lists the assets as they are.
- Emulator-rendered examples (R19.19).
