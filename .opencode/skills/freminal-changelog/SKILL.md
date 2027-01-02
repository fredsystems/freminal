---
name: freminal-changelog
description: Use ONLY when working in the freminal repository AND a change touches a product path (`filedescriptor/src/`, `freminal/src/`, `freminal-buffer/src/`, `freminal-clipboard/src/`, `freminal-common/src/`, `freminal-notify/src/`, `freminal-terminal-emulator/src/`, `freminal-windowing/src/`, `portable-pty/src/`, `res/`, `shell-integration/`, `config_example.toml`, `nix/home-manager-module.nix`, `nix/nixos-module.nix`), when writing or reviewing a `changelog.d/*.toml` fragment, when the PR's "Changelog fragment" check fails, or when deciding whether a change needs a changelog entry at all. Codifies the fragment schema, the user-visible filter, how to write a summary, and the no-internal-references rule.
---

# Freminal: writing a changelog entry

freminal's changelog is structured data, not prose bolted onto commit
messages. Unreleased changes are fragments under `changelog.d/`, one TOML file
per change. At release time `cargo xtask changelog release` folds them into
`changelog/vX.Y.Z.toml` and deletes them. `cargo xtask changelog render`
produces `CHANGELOG.md` from the released versions; it changes only at release
time, so fragments never conflict on it. Unreleased fragments are published in
each nightly's release notes (`cargo xtask changelog notes unreleased`), a
tagged release's body is its version's section, and once the project website
ships it shows the changelog too. A fragment you write today is read by a user deciding
whether to upgrade, long after the PR that added it is forgotten. Write for
that reader, not for the diff.

## When a change needs a fragment

The filter is: **would a user of the previous tag notice this
difference in the next one?** Walk the change through this list:

- **A feature, behaviour change, user-noticeable performance change, security
  fix, removal, or breaking change** → yes, add a fragment.
- **A fix to behaviour that already shipped in a tagged release** → yes, add a
  fragment (`kind = "fixed"`).
- **A fix to a feature that has not shipped in any tag yet** (the feature's own
  fragment is still sitting in `changelog.d/`, unreleased) → no new fragment.
  Edit that feature's existing fragment so it describes the corrected
  behaviour; a user never saw the bug, so there is nothing to tell them was
  fixed. Example: you shipped a fragment for a new graphics keyword last week,
  review this week caught an off-by-one in it before it ever reached a tag —
  fix the bug and leave the one fragment as the accurate, final description of
  the feature.
- **A refactor, internal cleanup, or test-only change with no observable
  effect** → no fragment. Apply the `no-changelog` label to the PR instead.
- **A dependency, flake, CI, or tooling change** → no fragment, `no-changelog`
  label, _unless_ the bump changes behaviour a user can notice (a new codec
  supported, a protocol version bump that changes wire behaviour) — then it
  gets a fragment describing the user-visible effect, not the bump itself.
- **A plan, skill, or other internal-document change** → no fragment.

When in doubt, ask (see "When to stop and ask"). If you cannot ask, write the
fragment: one that turns out to describe something invisible is caught at
review, while a missing fragment for something a user did notice is the worse
failure, and the one the "Changelog fragment" CI check exists to catch.

## How: writing the fragment

**Location and naming.** One file per change, `changelog.d/<slug>.toml`, where
`<slug>` matches `^[a-z0-9][a-z0-9-]*\.toml$` — lowercase, digits and hyphens,
no underscores, no leading hyphen. Name it after what changed
(`reverse-wrap-xterm.toml`), not after the task or PR. One fragment per
_change_, not per commit: if a change took three commits to land correctly
(including fixups from review), it is still one fragment.

**Fields** (the authoritative schema is `xtask/src/changelog/schema.rs`;
`cargo xtask changelog check` enforces it). Every text field is Markdown: wrap
anything that looks like a tag, such as `<key>`, in backticks, or the check
rejects it.

- `kind` — one of `added`, `changed`, `performance`, `fixed`, `security`,
  `deprecated`, `removed`. Pick the one a user would reach for first: a fix to
  shipped behaviour is `fixed` even if the diff also refactored something;
  a new capability is `added` even if it required changing existing code.
- `area` — the part of freminal the change is about: `terminal`, `graphics`,
  `keyboard`, `mouse`, `clipboard`, `selection`, `search`, `scrollback`,
  `rendering`, `fonts`, `themes`, `ui`, `tabs-and-panes`, `windows`,
  `layouts`, `recording`, `shell-integration`, `notifications`, `config`,
  `cli`, `packaging`. Pick the one the change surfaces to the user through,
  not the crate it happens to live in — a clipboard fix that lives in
  `freminal-windowing/src/` is still `area = "clipboard"`. Adding a new area
  is not a thing a fragment does; raise it with the maintainer if none fits.
- `summary` — required, see below.
- `details` — optional Markdown shown under the summary. Add it when the
  summary alone would leave a reader wondering _how_ to use the feature, what
  the limits are, or which exact scenario a fix covers. Skip it when the
  summary already says everything a user needs.
- `migration` — Markdown, present **only** on a breaking change: exactly what
  the user must do. It is normally on a `changed` or `removed` entry. A
  breaking change without a `migration` is incomplete, and a present but
  blank one is an error.
- `platforms` — list of `linux`, `macos`, `windows`; omit (or leave empty) when
  the change applies everywhere. Set it only when the change is genuinely
  limited to those platforms, not merely verified on them.
- `prs`, `issues` — the PR and issue numbers in `fredsystems/freminal` that are
  public already; these are not internal references.
- `advisories` — the ids of freminal's own published advisories (GHSA) that the
  change fixes. **Name the advisory whatever the entry's `kind` is.** A crash or
  a freeze is naturally written up as `fixed` or `performance`, and the check
  on `security` entries never looks at those; this has already happened once.
  Before writing any fix's fragment, look whether it has an advisory. Deploy
  sets the patched version on exactly the ids listed here, so an id left out is
  an advisory that never says where the fix is. An advisory that is still a
  draft already has its id: name it (`freminal-release` says why that is safe).
- `no_advisory` — one sentence saying why a `security` entry has no advisory
  of freminal's own. A `security` entry has either this or `advisories`, never
  both. A flaw in a dependency has the dependency's advisory (a RUSTSEC id),
  which is not one of ours: name it in the sentence. It is not rendered or
  exported.

A version file has one more key a fragment does not: `unfixed_advisories`, the
published advisories that version does not fix, each with a reason. It is
written while cutting a release (`freminal-release`), never in a fragment.

**Writing the summary.** One sentence, present tense, declarative, ending in a
full stop, at most 160 characters. Describe what the user sees or can now do,
not what the code does internally. Do not start with "Added", "Fixed",
"Changed" or similar — the `kind` and the rendered section heading already say
that; repeating it wastes the start of the sentence on something the reader
already knows. Do not start the sentence with the product name ("Freminal
now…") — the whole document is about freminal; say what changed instead. Use
American English spelling. Write "kitty" lowercase (it is a program name, not
a proper noun in this context) even at the start of a sentence — rephrase the
sentence rather than capitalize it.

**Editing versus adding.** An _unreleased_ fragment describes a change that
has not reached a tag yet, so it can simply be corrected in place when
follow-up work changes what it describes — there is no reader to mislead by
rewriting history that was never published. A fragment already folded into a
released `changelog/vX.Y.Z.toml` is different: that text was published, so it
is edited only to correct a factual error (a wrong PR number, a typo), never
to describe new work — new work gets its own fragment in the next unreleased
set.

## Rules

- **No internal references.** No task or subtask numbers (`Task 148`,
  `148.4`, `126.C1`), no plan document names (`PLAN_VERSION_NNN`,
  `MASTER_PLAN`) in `summary`, `details`, `migration` or `highlights`. PR,
  issue and advisory references are fine — they are public. `cargo xtask
  changelog check` enforces the patterns it can detect, but review for the
  spirit of the rule too: anything a reader outside the project could not
  look up does not belong.
- **Never hand-edit `CHANGELOG.md`.** It is generated from the version files.
  Adding a fragment does not change it; editing a released version file does,
  so run `cargo xtask changelog render` after that.
- **Never edit a released version file** (`changelog/vX.Y.Z.toml`) except to
  correct an error in what it already says. New user-visible work always gets
  a new fragment, never an addition to history that already shipped.
- **Run `cargo xtask changelog check` before committing.** It validates every
  fragment and version file and confirms `CHANGELOG.md` matches a fresh
  render. It is also the first thing `precommit()` runs.
- **The `no-changelog` label** is for PRs a user cannot notice: refactors,
  tests, CI, dependency bumps with no behavioural effect, tooling. Applying it
  after the "Changelog fragment" job has already failed does not fix that run
  by itself — the job reads labels from the PR at the time it runs, so the
  failed job must be re-run once the label is on (label events do not
  retrigger CI).

## Good and bad summaries

| Bad                                                         | Why                                              | Good                                                                      |
| ----------------------------------------------------------- | ------------------------------------------------ | ------------------------------------------------------------------------- |
| "Fixed a bug in the reflow code."                           | Describes the code, not what the user sees       | "Resizing no longer loses the last line of scrollback during reflow."     |
| "Freminal now supports OSC 22 pointer shape stacks."        | Starts with the product name                     | "Pointer shape stacks (OSC 22) are now supported."                        |
| "Added support for per-pane title bars"                     | Starts with the kind; no full stop               | "Each pane can show its own title bar."                                   |
| "Refactored the clipboard backend to use arboard uniformly" | Internal implementation detail, not user-visible | (no fragment — `no-changelog` label)                                      |
| "See Task 175 for the xterm comparison."                    | Internal reference                               | "Backspace at the left margin with reverse wraparound now matches xterm." |

## When to stop and ask

- The change is a borderline refactor that might have a subtle user-visible
  side effect you are not sure about — ask rather than guess either way
  (silently skipping a fragment, or inventing a user-facing claim the change
  does not support).
- A fix touches behaviour and it is unclear whether that behaviour ever
  shipped in a tagged release (edit an existing fragment) or already went out
  in a release (new `fixed` fragment) — check `changelog/` for a matching
  entry, or ask.
- A change seems to need a new `area` or `kind` that does not exist. Adding
  one is a deliberate change to the schema in `xtask/src/changelog/schema.rs`,
  not something a fragment can do on its own.

## Example fragments

An included fix, to behaviour that already shipped:

```toml
kind = "fixed"
area = "terminal"
summary = "Backspace at the left margin with reverse wraparound now matches xterm."
details = """
With `?45` set, a backspace in column 1 moves to the last column of the row above, as xterm
does, and never into scrollback.
"""
prs = [625]
```

A feature:

```toml
kind = "added"
area = "selection"
summary = "Selecting text also sets the PRIMARY selection, and middle-click pastes it."
details = """
Hold Shift to select or paste with the mouse while a program has mouse reporting on.
"""
prs = [622]
```

A breaking change with a migration note:

```toml
kind = "changed"
area = "keyboard"
summary = "A lone Ctrl+V is no longer a paste shortcut and now reaches the running program."
migration = """
Paste with Ctrl+Shift+V, or bind `paste` back to Ctrl+V under `[keybindings]` in
`config.toml`.
"""
platforms = ["linux", "windows"]
prs = [604]
```

A performance entry with a measured figure:

```toml
kind = "performance"
area = "scrollback"
summary = "Dropping old scrollback lines under heavy, sustained output no longer slows down as history fills up."
details = """
A sustained-output workload dropped from about 429 ms of CPU time per second to about 9 ms per
second, putting freminal at or below WezTerm and Ghostty on the same workload.
"""
prs = [526]
```
