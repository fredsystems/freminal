# PLAN_SMALL_FEATURES_II.md — v0.32.0 "Small Features II"

> **STATUS: ENRICHED STUB.** What is proposed is below. **Only what is marked as the maintainer's ruling is settled;** the rest is
> there to be reacted to at activation. The subtasks are written then, in a session of their own, against the code as it then is
> (see the `freminal-version-activation` skill). Do not invent them early.

## Goal

Settings that work where the config file cannot be written, the example shaders in every build, and two pieces of tooling for the
people who build freminal.

**Four tasks, which is the most a version may plan:** three, and a fourth because Task 290 is Small (`freminal-version-cadence`).
**If it overflows, Task 330 comes out first.** No user sees it, nothing depends on it, and it is seven separate fixes that can fill
spare room in patches.

---

## Task Summary

| #   | Feature                                 | Scope  | Status | Depends On      |
| --- | --------------------------------------- | ------ | ------ | --------------- |
| 291 | Session-Scoped Settings                 | Medium | Stub   | None            |
| 299 | Track Held-Back Dependencies            | Medium | Stub   | Task 280        |
| 330 | Gates That Miss Things                  | Medium | Stub   | None            |
| 290 | Bundled Shaders, Picker, Warning Colour | Small  | Stub   | B.157 (v0.14.1) |

---

## Task 291 — Session-Scoped Settings

Make the Settings window useful where the config file cannot be written — a Home Manager or
NixOS-generated config in the Nix store being the case that prompted this — by applying changes
to the running session, marking them unmistakably as not persistent, and handing the user the
text to put into their real configuration.

### Today it does nothing at all

`freminal/src/gui/settings.rs` calls `config::save_config`, and on failure sets
`status_message = "Save failed: {e}"` and returns `SettingsAction::None`. So against a read-only
config, Apply changes **neither the file nor the session**. It is a complete dead end rather than
a partial one, which is why the window is not merely limited there but useless.

### Detect writability, never the distribution

The condition is **"the config file, or its parent, cannot be written"**. That covers Home
Manager, a read-only mount, a root-owned file, and `--config` pointing into the store. Detecting
NixOS would be both fragile and wrong in two directions: a NixOS user with a hand-written config
in `~/.config` should still get normal saving, and a non-Nix user with a read-only file should
still get the session mode.

### Making it unmistakable

A modal, a banner, or both was the maintainer's framing. Recommended, to settle at activation:

- **A persistent banner in the Settings window** for as long as the mode is active. A modal fires
  once and is gone; the banner stays true while the window is open.
- **The action's label says so** — "Apply for this session" rather than "Apply".
- A one-time modal on top of those is fine. The banner is the part that cannot be missed.

### Closing the loop is the point

The stated goal is to decide what you like in real time and then edit the real configuration. So
the mode must offer **the text to copy**: the changed settings as TOML, at minimum.

Converting to Home Manager attributes is a **candidate, not a commitment** — it would tie freminal
to another project's option names and carry its own upkeep. TOML is always correct, and the
Home Manager module takes the same keys, so a user pastes it with little translation.

### The parts that make this bigger than a banner

- **Every save path needs the same treatment.** Tasks 78 and 79 added presets and a theme editor
  that write files. Left alone they become a second and third dead end.
- **Hot reload interacts.** The config can be reloaded when the file changes — which is exactly
  what a `nixos-rebuild` does underneath a running session holding session-scoped changes. The
  changes must not be silently lost, and must not silently win. Decide which at activation and
  say so in the interface.
- **Visual previews already work this way.** `freminal-pending-visual-preview` means drafted
  appearance previews before Apply; session-scoped apply is that idea extended past the window's
  lifetime and should reuse it rather than grow a parallel path.

### Not a new config option

The mode is a consequence of the filesystem, not a preference. A `[settings]` toggle for it would
be a setting that a read-only config cannot change.

### Open questions for Task 291

- What happens to session changes when the file changes underneath.
- Whether Home Manager attribute output is in scope, or TOML only.
- Whether the mode should also be reachable deliberately, for testing the Settings window without
  a read-only config — which today needs a separate instance.

---

## Task 299 — Track Held-Back Dependencies

Notice when a dependency that freminal holds back can move, and say so, without anyone having to
remember to look.

### What is missing today

A held dependency has an exact pin and a comment in the workspace `Cargo.toml`, and an
`allowedVersions` rule in `renovate.json`. Both answer _why is this pinned_. They answer _can it move
yet_ only when someone runs the test they give, and nothing notices when the blocker clears. The Renovate rule makes that worse as well
as better: it stops the pull request being proposed again, and with it the only reminder.

### The model

The maintainer's `nixos` repository already does this for upstream fixes, and this task adapts it:

- a manifest, `.github/tracked-upstream-fixes.json`, with an id, a summary, the repository, a check
  type, a minimum version, tracking links, the workaround and the action that reverts it;
- a script that checks every entry;
- a scheduled workflow that opens an issue when a blocker clears;
- `FIXME(<id>)` comments that tie code to entries. **Here that tie is the `Cargo.toml` comment and the
  `renovate.json` rule.**

### Task 299 rulings

- **`R299.1`** (maintainer, 2027-01-01) **The primary check is a declared requirement**: _crate X declares
  Y at or above Z_, read from the registry. That is the condition that clears these pins, a machine can
  read it with no heuristics, and the answer is yes or no rather than a link to go and read. Other check
  types are not ruled out.

### The manifest starts with these entries

All four come from Task 280. Each was checked on 2027-01-01 by raising the pin, and each put two versions in the graph.

| Held crate               | Pin       | Blocked by              | Clears when the blocker declares |
| ------------------------ | --------- | ----------------------- | -------------------------------- |
| `glow`                   | `=0.17.0` | `egui_glow`             | `glow` 0.18                      |
| `harfrust`               | `=0.15.0` | `epaint`                | `harfrust` 0.16                  |
| `smithay-client-toolkit` | `=0.19.2` | `winit`, `sctk-adwaita` | 0.20 or later, in **both**       |
| `x11rb`                  | `=0.13.2` | `winit`, `arboard`      | `x11rb` 0.14, in **both**        |

### Two kinds of hold

A dependency can also be held because the update brings no gain and a cost, and not because it would put two versions in the
graph (`R280.7`). It gets the same four parts (pin, comment, clearing test, Renovate rule). **Every entry must say which kind it
is**, because the two clear differently: `R299.1`'s check, a declared requirement, can only answer for the first kind, and no
`cargo tree -i` can show that the second has cleared.

So the manifest needs a check type for an event (an advisory against the held version, or a changelog to read), and the
comparison of pin, rule and entry has to accept an entry with no blocker.

**No dependency is held this way today.** `lz4_flex` was the one case, and that hold was withdrawn on 2027-01-02: the benchmark
behind it had measured blocks of 65,535 bytes or more, where both versions write the same bytes, while freminal's blocks are often
smaller. Hence one more demand on an entry of this kind: it names the measurement it rests on, so that the measurement can be
checked.

### Required field: does the upstream reason bind this repository

Every entry records **whether the upstream reason applies to freminal**, separately from what that reason
is. A tracker that copies an upstream blocker without asking this sends people after someone else's problem.

`glow` is the worked example. Its entry used to say that upstream could not move because of wgpu, which read
as if freminal had months to wait on that chain:

- **Binds freminal:** `egui_glow` declares `glow = "0.17.0"`, and freminal passes `Arc<glow::Context>` to
  `egui_glow::Painter`, so a second version is a type error.
- **Does not bind freminal:** egui's own wgpu backend, which is why egui has not moved. No wgpu crate is in
  freminal's graph.

The `glow` entry also says **what moving would gain**: nothing today, because the renderer uses only
long-established OpenGL 3.3 core calls. That is worth recording for each entry, beside why it is stuck.

### The three places must not drift

**The pin, the Renovate rule and the manifest entry must not be able to disagree.** Whatever this task
builds has to make that checkable: a pin with no entry, an entry with no pin, or a rule whose limit does
not match should fail a check rather than wait for someone to notice.

### Open questions for Task 299

- Whether `unicode-segmentation` belongs in the manifest. It is pinned and has a Renovate rule, but what
  it waits for is kitty's text-sizing specification, which no crate's requirements will show.
- Whether a pre-release counts. `winit` 0.31 is in beta, and a beta that declares a newer version does not
  clear anything for freminal.
- Where the check runs, and who owns the issue it opens.

---

## Task 330 — Gates That Miss Things

Seven small gaps in the checks around the code. None is worth a version, so they are one task.

### Local Gates Miss What CI Builds

Was B.98. **Severity: Low** | **Reference: Task 81 (cleanup entry 81.C24)**

Four gaps. The first three were found when every platform failed on a pull request whose branch had passed
every check on the list:

- **Nothing builds the merge result.** CI builds the branch merged with `main`. A method removed on one side
  and called on the other merges without a conflict and does not compile.
- **`cargo xtask check-msrv` does not check the minimum version locally.** It runs whichever compiler is on
  the path: 1.101.0 in the dev shell, not 1.96.0. It passes there whatever the code needs.
- **`cargo xtask check-macos` leaves out `freminal` and `freminal-notify`**, since one build script needs
  Apple's headers. A stand-in C compiler that writes empty files is enough to lint both from Linux.
- **A merge can compile and still fail lint.** Two branches each added lines to one function, and together
  they passed the 100-line limit. `cargo check` on the merge result passes there, so checking it is not
  enough.

**Approach:** an `xtask` command that writes out the merge of `HEAD` and `origin/main` (`git merge-tree
--write-tree`, `git archive`) and runs `cargo xtask lint` and the fuzz crate's clippy on it, added
to the list of checks before a pull request in `agents.md`; a 1.96.0 toolchain in the dev shell
that `check-msrv` selects, and a failure when the compiler is not the declared version; the stand-in
compiler for `check-macos`. **Scope:** Small.

### Two Branches Can Give Different Entries the Same Number

Was B.99. **Severity: Low** | **Reference: Task 81 (`R81.44`, `R81.45`)**

Entries in `FUTURE_PLANS.md` are numbered by hand on each branch. Two branches that take the same number merge without a
conflict, and one identifier then names two entries. Tasks 81 and 265 both took B.92; it was found by reading
all the branches. **This entry collided too, while it was being written:** it and the one above were numbered
B.98 and B.97, and Task 78 took B.97 on its own branch at about the same time.

**Approach:** a check that no `### B.N` or `### C.N` heading in `FUTURE_PLANS.md` repeats. Run by CI, which builds the
merge result, it catches a collision with anything already on `main`. Two open branches still collide unseen
until the first one merges. **Scope:**
Small.

### The Dev Shells Load `msgpack` for a Different Python

Was B.129. **Severity: Low** | **Reference: Task 259 (cleanup entry 259.C9)**

`flake.nix` takes `msgpack` from `python313Packages`, and `python3` in both the default and the `ci` shell is 3.14.
The compiled part of the package does not load there, so `sequence_decoder.py` uses its slower Python code. The
output is the same. `fonttools`, in the default shell, is taken from the same set.

**Approach:** name the Python version once in `flake.nix`, take `python3` and both packages from it, and check that
`msgpack` loads its compiled part. **Scope:** Small.

### Clippy Does Not Run for a `Cargo.toml` or Toolchain-Only Commit

Was B.143. **Severity: Low** | **Reference: the pre-commit audit, 2026-12-31. Measured from the evaluated hook config**

The `cargo-clippy` hook is gated to `\.rs$`, so a commit that changes only `Cargo.toml`,
`clippy.toml` or `rust-toolchain.toml` runs no clippy at all — although lint levels live in exactly
those files, and the workspace lints in the root `Cargo.toml` are what every crate inherits. A commit
raising a lint to `deny` therefore passes its own hooks and fails later.

**Why it is low:** CI runs clippy over everything, so nothing reaches `main` unlinted; the cost is a
surprise after the commit rather than a defect in the product.

**Approach:** extend the hook's `files` to include those files, with the `Cargo.toml` of every crate and not only the root one. The
merge form is `cargo-clippy // { files = "(\\.rs|(^|/)Cargo\\.toml|^clippy\\.toml|^rust-toolchain\\.toml)$"; }`.
**Verification:** a commit that changes only `freminal/Cargo.toml` runs the hook.
Note this widens rather than narrows, so nothing can slip past that does not already.
**Scope:** Small.

### No Hook Lints the Fuzz Crate

Was B.144. **Severity: Low** | **Reference: the pre-commit audit, 2026-12-31. Measured**

`fuzz/` holds 62 Rust files, and editing one triggers `cargo-fmt`, `cargo-clippy` and `xtask-check`
— **none of which lint it**, because `fuzz/` is a separate workspace. So the hooks pay full price for
a fuzz-only change and check none of it. CI's `fuzz-replay` builds the targets, which is the only
reason this is not worse.

**Approach:** either lint `fuzz/` explicitly (a hook that runs clippy with its own manifest) or
exclude `fuzz/` from the three cargo hooks so the cost matches the coverage. **Do not simply
exclude it** without deciding where its linting then happens — the first option is the better one if
fuzz code is worth linting at all, and it is: `freminal-fuzz-coverage` treats the targets as real
code.
**Scope:** Small.

### `nix flake check` Cannot Pass

Was B.156. **Severity: Low** | **Reference: Task 280, `280.C2`, 2027-01-01**

The `pre-commit-check` output runs every hook inside the Nix sandbox, which has no network. The `cargo clippy` hook then
fails to fetch the crates.io index, after about 25 minutes of retries. No workflow runs `nix flake check`, and the hooks pass in the
dev shell, where CI runs them, so the cost is a command that looks useful and always fails.

**Approach, not ruled:** leave the cargo hooks out of the sandboxed check, or give it vendored crates as the package build
has. The check comes from the shared `pre-commit-checks` flake, so the first choice may belong there. **Verification:**
`nix flake check` exits 0. **Scope:** Small.

---

### Test Code Is Scanned Like Production Code

**Severity: Low** | **Reference: the code-scanning triage of 2027-01-02**

freminal has no CodeQL configuration, so code scanning runs GitHub's default setup over the whole tree.
**96 of the first 100 alerts were dismissed "used in tests"** — a hard-coded password or a logged secret in a
test is what a test is for — and every one had to be read and dismissed by hand. By rule:
`rust/hard-coded-cryptographic-value` 88, `rust/cleartext-logging` 11, `rust/weak-sensitive-data-hashing` 1.

**`paths-ignore` is not enough on its own.** Of those 96, 53 are in a `tests/` path and **43 are inline in a
production file**, and freminal's tests are mostly inline (`terminal/input.rs` is 79% tests, `widget.rs` 47%).
A path filter works per file and cannot reach an inline `#[cfg(test)]` module. That the 43 exist at all shows
the extractor is building test targets, so the likelier lever is moving from default setup to advanced setup,
where the build command is ours. Measure before choosing.

**There is a precedent for narrowing what is scanned.** Python was configured until mid-2026, produced analyses
from 2025-12-03 to 2026-04-15 and **found nothing in its whole life**. It was removed, and its 140 stale
analyses on `main` were deleted on 2027-01-02 to clear the "results may be out of date" banner, which had been
advising a reader to check a workflow that does not exist. No `.py` file ships: the flake pulls `msgpack` and
`fonttools` into the dev shell only.

**Do not exclude a rule globally.** `rust/hard-coded-cryptographic-value` covers real code — `Sha256` password
digests compared through `subtle::ConstantTimeEq` in `file_transfer/bypass.rs` and `kitty_clipboard_read.rs`.
The two alerts dismissed as false positives on 2027-01-02 were egui widget-ID seeds, which egui itself calls
"salts" (`egui::AsIdSalt`); renaming away from that name was declined.

**Scope:** Small.

---

## Task 290 — Bundled Shaders, Picker, Warning Colour

Ship the example shaders inside the application, and give the shader setting a picker rather than a
bare path field. With it goes a theme colour for warnings, a second small piece of appearance work.

### How much of it this is

Bundling and the picker: four files totalling about 5 kB, one config representation, one picker control, one compile test. Adding
more shaders has no natural end, so it is a separate entry (`FUTURE_PLANS.md` B.185) and never holds a release.

### The claim that is currently false

`config_example.toml` line 286 says **"Bundled examples can be found in `shaders/examples/`"**.
They are not bundled. The four files (`bloom.frag`, `crt.frag`, `grayscale.frag`,
`retro_amber.frag`) live in the repository, and `shaders/` appears nowhere in `flake.nix` or
`nix/`, so **no installed build has them at all** — a packaged user reading that line finds
nothing. Embedding the shaders does not make the sentence true, because it installs no such directory. This task replaces it with
one that says to choose a bundled shader in the picker. Any patch may correct the comment before then.

### Embed in the binary, not install as files

Recommended and durable: `include_str!` them. No path resolution, no per-format packaging step
for Nix, deb, rpm, Homebrew, the macOS app bundle and Windows alike, and a bundled shader can
never be missing, moved or edited into a broken state. The cost — adding one needs a rebuild — is
right, because they are part of the product rather than user data. At about 5 kB the size is not
an argument either way.

### The picker's shape

One control listing `None`, then the bundled shaders by name, then a final entry that reveals a
path field for the user's own file. **Wording proposal: `Custom file…`** — the ellipsis signals
that more input is needed, and it names the thing rather than its provider, which is what reads
oddly about "user provided". `None` must stay reachable; today it is the absence of a path.

### What a fullscreen pass cannot do

The shader is one fullscreen post-process pass with the uniforms `config_example.toml` documents.
Anything needing per-pane or per-cell knowledge — dimming only the inactive pane, tinting one
pane's background — is **not available to it**. Recorded so activation does not plan one.

### Obligations a new bundled shader brings

- **A test that every bundled shader compiles**, in the existing `check-gl-pixel` harness. That
  test is what makes the set safe to grow.
- The config representation is a **named domain enum with a custom-path variant**, never a bool
  and never a bare string that might be either (`freminal-state-representation`), and it needs
  the full `ConfigPartial` / `apply_partial` wiring or it silently does nothing
  (`freminal-config-options`).
- `cargo xtask site-data` exports the config reference; if the bundled names become part of it,
  the exporter has to name them (`freminal-site-data`).
- If the picker previews live, `freminal-pending-visual-preview` governs it — a field on
  `VisualPreview`, never a new `Preview*` / `Revert*` pair.
- The user docs and `config_example.toml`'s shader section both change here
  (`freminal-user-docs`).

### Open questions for Task 290

- The config representation: a separate `bundled` key, or a scheme on `path`. It must round-trip.
- The final wording of the custom entry, and whether `None` is shown as `None` or `Off`.
- Whether the picker previews live.

### A theme colour for warnings

Was B.84. **Severity: Low** | **Reference: Task 261 (ruling R261.5)**

The pane borders and the "BROADCAST" label shown while input goes to every pane are hard-coded
yellows (`freminal/src/gui/chrome_paint/pane_border.rs`), because a theme has no warning colour.
They ignore the theme, and on light themes the focused border contrasts the background by only 1.42
to 1.54, while the unfocused ones contrast it more (about 2.5), so the wrong borders stand out. A
`warning` role in `ChromeRole` was declined for v0.14.0.

**Approach:** add `ChromeRole::Warning` (`freminal-common/src/themes.rs`), authored where a theme
defines one and taken from its yellow otherwise. Draw the broadcast borders and the label from it,
the focused borders held to at least 3:1 against the background and the others faded to at most 2:1,
as `pane_border_colors` does. Tests: both limits over every bundled theme.
**Scope:** Small.
