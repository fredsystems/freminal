---
name: freminal-site-data
description: Use ONLY when working in the freminal repository AND changing anything `cargo xtask site-data` exports -- a config option or its doc comment, a command-line flag or its help, a theme, a `KeyAction` or default binding, a changelog fragment or version file, the escape-sequence data under `docs/vt/`, a page under `docs/` -- or editing `xtask/src/site_data/`, adding a new kind of exported data, or when the `site-data` CI step or a release's bundle step fails. Codifies what the bundle contains and where each file comes from, the "it must still generate" rule, the output-types-are-separate rule, the schema-version bump, and the never-export-internal-fields rule.
---

# Freminal: the website is built from the `site-data` bundle

The project website (`fredsystems/freminal-website`, served at freminal.com) holds no facts
about freminal. Every reference page is rendered from a bundle that freminal generates:

```sh
cargo xtask site-data --out target/site-data
```

writes `target/site-data/site-data/` and `target/site-data/site-data.tar.gz`. CI runs it on
every pull request (the `check` job's ubuntu stable leg), and the `release` jobs of
`deploy.yaml` and `nightly.yml` attach the tarball, plus a `SHA256SUMS` over every release
file, to each release and nightly, then notify the website, which syncs the data and redeploys.
So a change here reaches users through the website within a day; a change that breaks the
generation fails your pull request.

The notification is its own `notify-website` job, after the release job, using a token minted
from the site-sync GitHub App (`actions/create-github-app-token` with
`client-id: ${{ vars.SITE_SYNC_CLIENT_ID }}` and the `SITE_SYNC_APP_PRIVATE_KEY` secret,
limited to `contents: write` on `fredsystems/freminal-website`). The Client ID is a repository
variable because it is not secret. The private key is a secret of the `site-sync` environment,
which only `main` (nightlies) and `v*` tags (releases) may use, so a workflow on any other
branch cannot read it; keep the job's `environment: site-sync` and never move the key back to a
repository secret. A failed token or dispatch never fails the release: the job warns, and the
website's daily sync catches up.

## What the bundle holds

| File                | Shape                                                                                                                                                                                     | Source                                                                                                                                                        |
| ------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `manifest.json`     | `{schema_version, channel, version, tag, commit, commit_date}`                                                                                                                            | workspace `Cargo.toml`, `--channel`, `--tag`, git                                                                                                             |
| `config.json`       | `{sections: [{key, description, home_manager, options: [{key, type, default, description, values: [{value, description}], deprecated, settings: [{tab, group}], home_manager, since}]}]}` | `Config`'s JSON schema (doc comments), `Config::default()`, `OPTION_REFERENCES` (`freminal-common/src/config_reference.rs`) and `nix/home-manager-module.nix` |
| `cli.json`          | `{name, about, args: [{long, short, value_name, help, default, possible_values}]}`                                                                                                        | `freminal_common::args::Args` (clap), hidden args excluded                                                                                                    |
| `themes.json`       | `[{slug, name, default, foreground, background, cursor, cursor_text, selection_bg, selection_fg, ansi}]`                                                                                  | `freminal_common::themes::all_themes()`                                                                                                                       |
| `keybindings.json`  | `[{action, label, description, defaults: [{key, ctrl, shift, alt}]}]`                                                                                                                     | `KeyAction::ALL`, `BindingMap::default()`                                                                                                                     |
| `changelog.json`    | `{released: [{version, date, highlights, entries}], unreleased: [entries]}`                                                                                                               | `changelog/` and `changelog.d/`                                                                                                                               |
| `vt/sequences.json` | one object per entry, sorted by id, without `internal_notes`                                                                                                                              | `docs/vt/sequences/`                                                                                                                                          |
| `vt/sources.json`   | `[{id, title, kind, url}]`                                                                                                                                                                | `docs/vt/sources.toml`                                                                                                                                        |
| `vt/concepts/*.md`  | copied byte for byte                                                                                                                                                                      | `docs/vt/concepts/`                                                                                                                                           |
| `docs/*.md`         | copied byte for byte, front matter kept                                                                                                                                                   | `docs/*.md` (not `docs/vt/`)                                                                                                                                  |
| `assets.json`       | `[{name, size, sha256, url}]`, only with `--assets`                                                                                                                                       | the release's files                                                                                                                                           |

Changelog entries are `{kind, area, summary, details, migration, platforms, prs, issues,
advisories}`. `assets.json` lists every release file except `site-data.tar.gz` and
`SHA256SUMS`: the bundle cannot hold its own hash, and `SHA256SUMS` is written after it over
every other file, bundle included. The site builds the `SHA256SUMS` URL from the tag. With
`--channel stable` the tag must be `v` plus the workspace version. Colours are `#rrggbb`; key combos are structured, never display strings, so the
site can write both `Ctrl+Shift+T` and `⌘⇧T`.

The output is byte-for-byte reproducible: JSON keys sorted, pretty-printed with a trailing
newline, tar entries sorted with fixed times and ownership, and no date but the commit's. Two
runs on the same commit give the same tarball; keep it that way (no `HashMap` iteration
order, no timestamps, no absolute paths in the output).

## The rules

- **A change to an exported source must still generate.** Run `cargo xtask site-data --out
  target/site-data` before committing a change to config, the CLI, themes, keybindings, the
  changelog, `docs/vt/` or `docs/`. It fails, naming the file and field, when:
  - published text (doc titles, descriptions and bodies, config and keybinding descriptions,
    CLI help, theme names) refers to an internal planning document or contains a stray HTML
    tag -- the same rules `cargo xtask changelog check` applies;
  - `docs/vt/` does not pass `cargo xtask vt check`, or the changelog does not pass
    `cargo xtask changelog check`;
  - a page in `docs/` has a bad file name or front matter (the accepted subset is documented
    at the top of `xtask/src/site_data/docs.rs`).
- **Doc comments on config types are published text.** A config option's `///` comment and
  each enum variant's comment become the configuration reference; write them for a user (see
  `freminal-config-options`). The schema tests in `freminal-common` fail on a missing one.
- **Output types are separate from input types.** Every file's shape is a `Serialize`-only
  struct in `xtask/src/site_data/output.rs`, filled field by field from the input. Never
  serialise an input type (a changelog `Entry`, a vt `Entry`, `Config`) directly: a field added
  to an input schema must not be published by accident.
- **Never export internal fields.** `internal_notes` in the vt data has no output field, and a
  test proves it cannot reach the bundle. Anything written for maintainers (notes, plan
  references, file paths into the source tree) stays out.

## Adding a new exported kind

1. Add its output struct(s) to `output.rs`, with a doc comment on every field saying what the
   site shows.
2. Add a module under `xtask/src/site_data/` that maps the input into them, and one
   `insert_json` / `bundle.insert` call in `build_bundle`.
3. Add any free-text field to the published-text pass in `site_data/published.rs`.
4. Test it: the mapping, determinism, and that nothing internal leaks.
5. Any change to the shape of an exported file (an added, renamed or removed field or file, a
   changed type) bumps `SCHEMA_VERSION` in `site_data/mod.rs` (2 today). The website validates
   the bundle strictly and accepts only the versions it knows, so even an added field breaks
   its build. Write the new `shape_v<N>.txt` and add it to `SHAPE_FILES`; a published shape
   file is frozen, and the shape tests in `mod.rs` fail until all of this is done.
6. Update the website's Zod schemas first: the website lands a change that accepts both the
   old and the new version, then the freminal side merges.
7. Update the table above.

## When to stop and ask

- A change would change the bundle's shape (schema version bump); the website must accept the
  new version first, which is the maintainer's call to schedule.
- Something that looks internal is needed on the site; decide with the maintainer whether it
  belongs in the published data at all.
