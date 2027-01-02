# PLAN_VERSION_150.md — v0.15.0 "Remote"

> **STATUS: ENRICHED STUB.** Durable design decisions are captured below;
> per-subtask decomposition happens at activation in a dedicated session,
> against the code as it then exists (see the `freminal-version-activation`
> skill). Do not invent subtasks early.

## Goal

First-class SSH and remote multiplexing: connect to remote hosts from the terminal, and —
the differentiator — carry a saved freminal layout with you to the remote host, surviving
disconnects with detach/reattach.

Depends on v0.8.0. **Ships non-scriptable**: the event hook API (Task 84) lands later
(v0.20.0), so SSH v1 has no scripting hooks; hook integration is retrofitted when Task 84
lands.

**Three smaller tasks were added on 2027-01-01** (Tasks 290, 291 and 299), none of them remote
work: bundling the example shaders with a picker, making the Settings window useful where
the config file cannot be written, and tracking held-back dependencies. They are here because they are small, ready to describe, and
gate nothing — not because they belong to the codename. If v0.15.0 is split or reordered they
travel freely; **the codename no longer describes the whole version**, and renaming it is a
one-line edit while the version is still a stub.

---

## Task Summary

| #   | Feature                      | Scope      | Status | Depends On |
| --- | ---------------------------- | ---------- | ------ | ---------- |
| 86  | SSH Integration + Remote Mux | Very Large | Stub   | v0.8.0     |
| 290 | Bundled Shaders and Picker   | Medium     | Stub   | None       |
| 291 | Session-Scoped Settings      | Medium     | Stub   | None       |
| 295 | Settings Behind the Prompt   | Unknown    | Stub   | None       |
| 299 | Track Held-Back Dependencies | Medium     | Stub   | Task 280   |

Task 86 absorbs `FUTURE_PLANS.md` items B.1 (Remote Mux) and B.7 (SSH Integration).

---

## Task 86 — SSH Integration + Remote Mux

Direct SSH connection from the terminal (connection dialog, key management) plus a remote
multiplexer protocol that lets a layout move with the user to a remote host, survives
disconnects, and supports detach/reattach.

Differentiator vs. WezTerm: first-class **layout propagation** — "take my saved workspace
with me."

**Terminfo propagation lands here** (absorbed from the dropped Task 92). Since Task 151 freminal
gives children `TERM=xterm-freminal` by default (see `DESIGN_DECISIONS.md`, "TERM Strategy
(Task 151)"), so copying that entry to remote hosts that lack it belongs to SSH integration —
mirroring kitty's `kitten ssh` — not a standalone `+install-terminfo` subcommand. Local
terminfo distribution remains an OS-packaging concern.

Open questions (decide at activation):

- Wire protocol (new vs. piggyback on the WezTerm mux protocol).
- Authentication (key delegation, agent forwarding, OS keychain integration — note the
  `keyring` 4.x decisions captured for AI key storage in `PLAN_VERSION_180.md` may apply
  here too).
- Whether a `freminal` TERM is introduced at all (today: `TERM=xterm-256color` +
  XTGETTCAP per Task 12); if not, terminfo propagation is moot. _Superseded by
  Task 151 (2026-11-19): freminal defaults to `TERM=xterm-freminal`, so terminfo
  propagation to remote hosts is a real question for this task; the README
  documents the manual fallbacks (`infocmp -x xterm-freminal | ssh HOST -- tic -x -`)._
- Minimum viable first ship vs. full feature set. SSH may itself slip into more than one
  version if scope balloons during design — decompose conservatively at activation.

---

## Task 290 — Bundled Shaders and Picker

Ship the example shaders inside the application, give the shader setting a picker rather than a
bare path field, and grow the bundled set toward shaders someone would actually drive a terminal
with.

### Why this is two different sizes of work

**Part A, bundling and the picker, is small and bounded.** Four files totalling about 5 kB, one
config representation, one picker control, one compile test. It could ship on its own.

**Part B, expanding the set, has no natural end.** "More cool stuff" is open-ended design, and
every bundled shader becomes a standing obligation: it must compile on every GL version and
platform freminal supports, and a broken one ships broken. Part B should never hold a release.

Split them at activation if the parts want different versions.

### The claim that is currently false

`config_example.toml` line 286 says **"Bundled examples can be found in `shaders/examples/`"**.
They are not bundled. The four files (`bloom.frag`, `crt.frag`, `grayscale.frag`,
`retro_amber.frag`) live in the repository, and `shaders/` appears nowhere in `flake.nix` or
`nix/`, so **no installed build has them at all** — a packaged user reading that line finds
nothing. Part A makes the sentence true.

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

### Candidates for Part B, to be chosen at activation and not decided here

Leaning on usability, as asked, with fun kept deliberately rather than by accident:

- **Colour-vision-deficiency correction** (daltonisation for deuteranopia, protanopia,
  tritanopia). The strongest usability candidate by some distance, a real accessibility feature,
  and related to Task 89. Also the one most easily done badly: it must be a correct transform,
  not a plausible-looking tint.
- **Warm / night tint** — reduce blue without a separate screen-tinting tool.
- **Contrast or gamma lift** for a bright room, and a dim pass for a dark one.
- **Text sharpening** — a light unsharp mask for crispness at small sizes.
- **Vignette** — draw the eye to the centre.
- **Restrained phosphor glow** — the subtle half of `crt.frag`, usable all day.
- Fun, kept: film grain, and the existing demos stay.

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
- Which shaders ship, and whether Part B is one task or several.

---

## Task 291 — Session-Scoped Settings When the Config Is Not Writable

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

Four of the five come from Task 280. Each was checked on 2027-01-01 by raising the pin: all four put two versions in the
graph. The fifth, `lz4_flex`, is held for another reason; see "Two kinds of hold" below.

| Held crate               | Pin       | Blocked by              | Clears when the blocker declares |
| ------------------------ | --------- | ----------------------- | -------------------------------- |
| `glow`                   | `=0.17.0` | `egui_glow`             | `glow` 0.18                      |
| `harfrust`               | `=0.15.0` | `epaint`                | `harfrust` 0.16                  |
| `smithay-client-toolkit` | `=0.19.2` | `winit`, `sctk-adwaita` | 0.20 or later, in **both**       |
| `x11rb`                  | `=0.13.2` | `winit`, `arboard`      | `x11rb` 0.14, in **both**        |

### Two kinds of hold

**`R280.7`** (maintainer, 2027-01-02): a dependency can also be held because the update brings no gain and a cost, not
because it would put two versions in the graph. It gets the same four parts (pin, comment, clearing test, Renovate rule),
and **every entry must say which kind it is**, because the two clear differently. `R299.1`'s check, a declared requirement,
can only answer for the first kind.

| Held crate  | Kind                 | Clears when                                                  |
| ----------- | -------------------- | ------------------------------------------------------------ |
| `lz4_flex`  | No gain and a cost   | A security advisory, or a fix that lands only in 1.x         |

`lz4_flex` 1.0.1 was declined in #815; the reasons are in `DESIGN_DECISIONS.md`, "Dependencies Held Back". **Its four parts do
not exist yet:** `Cargo.toml` still says `lz4_flex = "0.14.2"` without a pin. They are scheduled for v0.14.1 and can be
done before the rest of this task. The pin and its rule go together, or Renovate proposes the update again.

So the manifest needs a check type for an event (an advisory against the held version, or a changelog to read), and the
comparison of pin, rule and entry has to accept an entry with no blocker.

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

## Task 295 — Settings Controls Behind the Close Prompt

When the Settings window is closed with unsaved changes, it asks what to do with them. Most of the window's controls
still act while it asks, and what they change is saved if the answer is Save. This task is the audit: which controls a
prompt should stop, and how all of them are stopped in one place.

What is known:

- **The Presets buttons are fixed, in v0.14.0** (subtask 262.9, `R262.17`). Delete behind the prompt, then Save, removed
  a preset for good. Presets are new in v0.14.0, so that version would have been the first to ship it. An earlier text
  here said that released versions had the fault, which was false.
- **So are the other losses found, also in v0.14.0** (subtask 262.10, `R262.18`): everything that edits a custom theme or a
  preset, Reset to Defaults, unbinding a shortcut, removing a paste guard pattern, and deleting a saved layout.
- **The cause is that the prompt does not take the keyboard**, so a box that had the focus takes what is typed: a user who
  presses "s" for Save types it into the box. Giving the prompt the focus, or keeping the events from what is behind it,
  would settle it in one place.
- **Still acting:** the text boxes, lists, checkboxes and sliders of every other setting. Emptying a box there removes its
  value. So do OK and Apply, which save without an answer to the prompt; the button that adds a paste guard pattern; and
  Accept in the dialog that assigns a shortcut, which can take the shortcut from another action, but is drawn over the
  prompt and asks first. Almost all of it is in v0.13.4 too; the Tabs tab's list for the pane title bar is new in v0.14.0,
  and nothing the user made is lost by it.
- The lists of both tabs hold still behind the prompt already.
- It is the same family as Tasks 266 and 267 (v0.14.0): input reaching something a dialog is in front of.

**Not checked:** the controls still acting were not gone through one by one. The task is therefore an audit of the
whole window (`R262.12`): with only the losses fixed the fault would look closed while it was not.

---

## Design Decisions (provisional)

- **SSH ships non-scriptable.** The earlier plan coupled SSH's security boundary to the
  scripting layer; that dependency is cut. SSH v1 has no hooks; the event hook API
  (Task 84, v0.20.0) retrofits remote-connection hooks later.
- **Layout propagation is the differentiator** and should be in scope from the first
  ship, not deferred.
- **Terminfo-to-remote belongs here, not in a self-install subcommand** (Task 92 dropped).
- Any connection/key-management dialog is a focusable overlay and MUST follow
  `freminal-modal-input-suppression`.
