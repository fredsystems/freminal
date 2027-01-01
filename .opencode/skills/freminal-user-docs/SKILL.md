---
name: freminal-user-docs
description: Use ONLY when working in the freminal repository AND writing or editing a page under `docs/` (not `docs/vt/`), or making a change a user would notice in something those pages describe -- installation and packaging, the config file's location, layering, hot reload or Settings window, layouts, shell integration, recording, terminfo and TERM, or which kitty protocols work -- or deciding where a piece of user-facing documentation belongs. Codifies the audience and voice, docs/ versus the generated references versus Documents/, the front matter, how links and headings must be written for the website, the no-internal-references rule, stable versus nightly visibility, and when a code change needs a docs change in the same pull request.
---

# Freminal: the user documentation in `docs/`

The pages directly under `docs/` are the prose half of the documentation at freminal.com. `cargo
xtask site-data` copies each one into the bundle byte for byte, and the website renders it at
`/docs/<name>/` (see `freminal-site-data` for the bundle). They are published text: everything in
them is read by people using freminal.

## Audience and voice

- Write for someone **using** freminal, not developing it. They know what a terminal and a shell
  are; they do not know the crate layout, the PTY thread or the snapshot.
- Second person, plain and direct: "Set `TERM` to …", "You can …". Short paragraphs.
- Headings name tasks ("Install the terminfo entry", "Record a session"), not components.
- Give concrete examples a reader can paste: a TOML snippet, a command line, a Nix expression.
  Mark every code block with its language.
- Say what freminal does now. No history ("used to", "was fixed"), no roadmap: what is not
  supported is stated plainly ("freminal does not support X"), with no promised date or version.

## Every fact comes from the code

Each flag, config key, default value, path, environment variable, keybinding, asset name and
command on a page is checked against the source that defines it, not copied from an older
document:

| Fact                              | Source of truth                                                                                       |
| --------------------------------- | ----------------------------------------------------------------------------------------------------- |
| Command-line flags                | `freminal-common/src/args.rs`                                                                         |
| Config keys, defaults, file paths | `freminal-common/src/config.rs`                                                                       |
| Default keybindings               | `freminal-common/src/keybindings.rs`                                                                  |
| Nix packages, modules, options    | `flake.nix`, `nix/home-manager-module.nix`, `nix/nixos-module.nix`                                    |
| Release asset names               | `.github/workflows/deploy.yaml`, `.github/workflows/nightly.yml`                                      |
| Shell integration                 | `shell-integration/`, `freminal/src/shell_integration.rs`, `freminal-terminal-emulator/src/io/pty.rs` |
| Terminfo entry, `TERM`            | `res/freminal.ti`, `freminal-common/src/term_name.rs`                                                 |
| Escape sequence support           | `docs/vt/sequences/` (`status`), `Documents/KITTY_PROTOCOL_REFERENCE.md`                              |

When `README.md`, a `Documents/` file or `config_example.toml` disagrees with the code, the code
wins; fix the page to match the code and report the disagreement so the other document gets fixed.

## Where a topic goes

- **`docs/*.md`** -- guides: how to install, configure, use and troubleshoot a feature, in prose.
- **Generated references** -- never restated by hand in a page; link to them instead:

  | Reference                       | Written in                                   | Site path                                      |
  | ------------------------------- | -------------------------------------------- | ---------------------------------------------- |
  | Every config option and default | `///` doc comments on `Config`               | `/docs/config/`                                |
  | Command line                    | clap help in `args.rs`                       | `/docs/cli/`                                   |
  | Default keybindings             | `KeyAction` descriptions, `BindingMap`       | `/docs/keybindings/`                           |
  | Themes                          | `freminal-common/src/themes.rs`              | `/docs/themes/`                                |
  | Escape sequences                | `docs/vt/` (`freminal-escape-sequence-docs`) | `/docs/vt/`, `/docs/vt/all/`, `/docs/vt/<id>/` |
  | Changelog                       | `changelog/`, `changelog.d/`                 | `/changelog`                                   |

  A page may name a few options or flags while explaining a task; the full list, types and
  defaults live in the reference.
- **`Documents/`** -- for maintainers and agents: plans, design decisions, and the format
  specifications (`LAYOUT_FORMAT.md`, `FREC_FORMAT.md`, `KITTY_PROTOCOL_REFERENCE.md`). A page is
  the user's view of a format; it must not contradict its specification.
- **`README.md`** -- the repository's front door: short, and links to the site.

A topic that fits no existing page is a new page and therefore a new URL: propose it to the
maintainer rather than adding it unasked (`no-summary-documents`).

## The pages

| File                        | `order` | Covers                                                    |
| --------------------------- | ------- | --------------------------------------------------------- |
| `docs/install.md`           | 10      | Packages, release assets, Nix, building from source       |
| `docs/configuration.md`     | 20      | Config file location, layering, hot reload, Settings      |
| `docs/tabs.md`              | 25      | Tabs, tab groups, the tab bar under each style profile    |
| `docs/layouts.md`           | 30      | Saved layouts: writing, loading, saving, variables        |
| `docs/shell-integration.md` | 40      | What it does, enabling it per shell, the features         |
| `docs/terminfo.md`          | 50      | `TERM=xterm-freminal`, installing the entry, remote hosts |
| `docs/recording.md`         | 60      | `--recording-path`, what is captured, decoding            |
| `docs/kitty-protocols.md`   | 70      | Which kitty protocols work, and how far                   |

`order` sets the place in the site's page list. Leave gaps of ten so a page can be inserted
without renumbering.

## Front matter and file names

A page's file name is its URL slug and must match `^[a-z0-9][a-z0-9-]*\.md$`. The website
reserves the slugs `cli`, `config`, `keybindings`, `themes` and `vt` for its generated pages, so
no page may be named `cli.md`, `config.md`, `keybindings.md`, `themes.md` or `vt.md`. It starts with
front matter holding exactly three keys, in the strict YAML subset documented at the top of
`xtask/src/site_data/docs.rs`:

```markdown
---
title: Shell integration
description: Mark prompts and commands, track the working directory, and get notified when long commands finish.
order: 40
---
```

- `description` is one sentence of at most 200 characters; the site shows it under the title.
- Quote a `title` or `description` that contains a colon followed by a space, or a space followed
  by `#`, or that starts with a YAML indicator (`[`, `{`, a dash and a space, a backtick, …);
  `site-data` names the problem when you forget.

## Writing the body for the website

- **No `#` heading.** The site renders `title` as the page's `h1`, and markdownlint counts the
  front matter title as the first heading. Start the body with prose or a `##` heading.
- **Links between pages** are relative to the file: `[configuration](configuration.md#hot-reload)`.
  A concept page is `vt/concepts/<slug>.md`.
- **Links to generated pages** are site paths: `/docs/config/`, `/docs/cli/`,
  `/docs/keybindings/`, `/docs/themes/`, `/docs/vt/`, `/docs/vt/<id>/` (the sequence's file stem
  under `docs/vt/sequences/`, such as `/docs/vt/apc-kitty-graphics/`). The site moves them under
  `/nightly` on nightly pages.
- **Any other relative link fails the website's build**, including a link into the repository
  (`../README.md`, `../res/freminal.ti`). Link to the file on GitHub with a full `https://` URL if
  a reader really needs it.
- **No images and no raw HTML.** The bundle carries no images, and HTML is refused by
  `site-data` and shown as text by the site. Use Markdown only. That includes angle-bracket
  autolinks: `site-data` reads `<https://…>` as a tag, so write `[text](https://…)`.

## No internal references

Published text carries no task or subtask numbers, no plan or `Documents/` file names, no
source-tree paths (`freminal-common/src/...`), no freminal issue or PR numbers and no advisory IDs.
`site-data` catches plan and task references; it does not catch the rest, so check by reading.
Paths a user types or sources (`~/.config/freminal/config.toml`, the scripts in
`shell-integration/`) are not internal and belong on the page.

## Stable and nightly

The site publishes two channels: the latest stable release's `docs/`, and the nightly built from
`main` (under `/nightly/docs/`, with a banner). A page changed on `main` appears in the nightly
docs the next day and in the stable docs at the next release. So:

- Describe behaviour as it is on `main`; the stable channel catches up when the release ships.
- Do not write "new in vX.Y" or "coming soon": the changelog carries the history.

## A code change needs a docs change in the same pull request when

- it adds, removes or renames a command-line flag, a config section, a config file location, an
  environment variable freminal reads or sets, or a release asset or Nix output a page names;
- it changes what a page tells the user to do or expect (shell integration features, the layout
  format, what a recording captures, the terminfo entry, `TERM`);
- it changes how far a kitty protocol is supported (a `status` change in `docs/vt/` for a kitty
  sequence also changes `docs/kitty-protocols.md`).

New or changed config options and flags need only their doc comment or help text: the reference
is generated. The page changes only if it named the option.

## Verification

1. `cargo xtask site-data --out target/site-data` -- every page is accepted; the copy is in
   `target/site-data/site-data/docs/`.
2. `cargo xtask lint-markdown`, which the pre-commit hook also checks (`markdown-lint-discipline`).
3. Re-read the page for internal references and for every fact against its source.

## When to stop and ask

- A page would need a fact the code does not settle, or the code and a format specification in
  `Documents/` disagree.
- A topic needs a new page, or an existing page needs to be split or renamed (its URL changes).
