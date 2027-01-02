# Freminal Layout File Format

Reference for Freminal saved layouts — TOML files that define complete
multi-window, multi-tab, multi-pane workspace configurations. Layouts are
hand-editable and designed to be checked into version control alongside
projects.

Layouts live in the `layouts/` folder of the config directory
(`~/.config/freminal/layouts/` on Linux) and are discovered automatically. The
menu bar lists them under "Layouts"; the Settings Modal's "Startup" tab lists
each one's name and description, with a Delete button.

---

## Example (Multi-Window)

```toml
# ~/.config/freminal/layouts/dev.toml

[layout]
name = "Development"
description = "Standard dev workspace: editor, server, logs"

# Named variables, used as ${VAR_NAME}. Override one from the command line:
# freminal --layout dev.toml --var project_dir=~/projects/myapp
# $1, $2, etc. are positional args and do not change a named variable.
[layout.variables]
project_dir = "~/projects/default"  # default value

# --- Window definitions ---
# Each [[windows]] entry defines a separate OS window.
# A layout with no [[windows]] section uses a single default window.

[[windows]]
size = [1200, 800]          # width, height in logical pixels (optional)
position = [100, 200]       # x, y in logical pixels (optional, ignored on Wayland)
monitor = 0                 # monitor index (optional; position becomes relative to it)

  # --- Tab definitions within this window ---

  [[windows.tabs]]
  title = "Editor"
  active = true  # this tab is focused on launch

    # Pane tree for this tab. The tree is defined as a flat list of nodes.
    # Each node has an "id" (local to this tab) and optionally a "parent" + "position".
    # The root node has no parent.

    [[windows.tabs.panes]]
    id = "root"
    split = "vertical"   # "vertical" (left/right) or "horizontal" (top/bottom)
    ratio = 0.65

    [[windows.tabs.panes]]
    id = "editor"
    parent = "root"
    position = "first"   # "first" (left/top) or "second" (right/bottom)
    directory = "${project_dir}"
    command = "nvim ."
    active = true         # this pane has focus within the tab

    [[windows.tabs.panes]]
    id = "sidebar"
    parent = "root"
    position = "second"
    split = "horizontal"
    ratio = 0.5

    [[windows.tabs.panes]]
    id = "terminal"
    parent = "sidebar"
    position = "first"
    directory = "${project_dir}"

    [[windows.tabs.panes]]
    id = "git"
    parent = "sidebar"
    position = "second"
    directory = "${project_dir}"
    command = "lazygit"

  [[windows.tabs]]
  title = "Server"

    [[windows.tabs.panes]]
    id = "server"
    directory = "${project_dir}"
    command = "cargo watch -x run"

[[windows]]
size = [800, 600]
position = [1350, 200]

  [[windows.tabs]]
  title = "Logs"

    [[windows.tabs.panes]]
    id = "logs"
    directory = "/var/log"
    command = "tail -f syslog"
```

## Single-Window Shorthand

A layout with no `[[windows]]` section and top-level `[[tabs]]` entries is
treated as a single-window layout. Simple layouts stay simple:

```toml
[layout]
name = "Simple"

[[tabs]]
title = "Main"

  [[tabs.panes]]
  id = "main"
  directory = "~/projects"
```

---

## Window Properties

| Field      | Type       | Required | Description                                                   |
| ---------- | ---------- | -------- | ------------------------------------------------------------- |
| `size`     | [u32, u32] | No       | Inner width, height in logical pixels (default: system size)  |
| `position` | [i32, i32] | No       | Outer X, Y in logical pixels (ignored on Wayland, see below)  |
| `monitor`  | u32        | No       | Monitor index, 0-based (ignored on Wayland, see below)        |

`size` and `position` are logical pixels whether or not `monitor` is set: on a
display scaled by 2, `position = [100, 0]` is 200 physical pixels.

### `monitor`

- **Without `monitor`:** `position` is absolute desktop coordinates, in
  logical pixels.
- **With `monitor = N`:** the window is placed on monitor `N`, counted in the
  platform's monitor order. `position` is relative to that monitor's top-left
  corner, in logical pixels of that monitor; with no `position` the window is centred on the monitor, using its
  requested `size` or its current size. Centring uses the content (inner)
  size, so a decorated window sits lower than exact centre by half its title
  bar.
- **An index with no monitor behind it** is logged as a warning (naming the
  index and the monitor count) and the window is placed as if `monitor` were
  absent.
- **Wayland:** ignored, like `position`; the compositor places windows.
- **Saving** a layout writes the window's absolute `position` and no
  `monitor`, so loading it puts the window where it was.

### Platform Behavior for `position`

- **X11:** Full support via `winit::Window::set_outer_position()`.
- **macOS:** Full support (same API, Y is from top-left).
- **Windows:** Full support (same API).
- **Wayland:** `set_outer_position()` is a no-op — the compositor manages
  window placement. Position is still _saved_ (via `outer_position()`, which
  works on some compositors like KDE/KWin) so that a layout saved on Wayland
  can be restored on X11. When restoring on Wayland, the position field is
  silently ignored. Size restoration works on all platforms.

Window geometry is best-effort: the file format stores it unconditionally
(portable) and restoration degrades silently where the compositor disallows
it. As Wayland compositors add positioning protocols (e.g.
xdg-toplevel-position-v1), Freminal can adopt them without format changes.

---

## Tab Properties

Each `[[windows.tabs]]` (or top-level `[[tabs]]`) entry describes one tab.

| Field         | Type   | Required | Description                                                   |
| ------------- | ------ | -------- | ------------------------------------------------------------- |
| `title`       | String | No       | Author-supplied seed for the OSC title (overridden by shell)  |
| `custom_name` | String | No       | Persisted user rename; combined with the OSC title per policy |
| `active`      | Bool   | No       | If true, this tab has focus on launch                         |
| `group`       | String | No       | `id` of the tab group this tab belongs to (see Tab Groups)    |
| `panes`       | Array  | No       | Pane tree entries (see Pane Node Properties)                  |

`title` and `custom_name` serve different roles. `title` is an author seed
for the shell-asserted (OSC 0/2) title; it is consumed once at load time
and is **not** written back when Freminal saves a running session.
`custom_name` is the explicit name the user pinned via "Rename Tab" or a
double-click; Freminal saves it on every session save and restores it on
load. How the two combine for display is controlled by the `[tab_title]`
config policy (see `config_example.toml`). Layouts written before
`custom_name` existed load with no custom name (fully backward compatible).

---

## Tab Groups

A window may declare tab groups: named, coloured runs of neighbouring tabs.
Groups are listed apart from the tabs, and a tab joins one by naming its `id`
in the tab's `group` key. Each `[[windows]]` entry takes `[[windows.tab_groups]]`;
the single-window shorthand takes top-level `[[tab_groups]]`, the groups of the
top-level `[[tabs]]`. When `windows` takes precedence over the shorthand, the
top-level `tab_groups` are ignored together with the top-level `tabs`.

```toml
[[windows]]

  [[windows.tab_groups]]
  id = "work"
  name = "Work"
  color = "blue"
  collapsed = true

  [[windows.tabs]]
  group = "work"

  [[windows.tabs]]
  group = "work"

  [[windows.tabs]]
```

| Field       | Type   | Required | Description                                                         |
| ----------- | ------ | -------- | ------------------------------------------------------------------- |
| `id`        | String | Yes      | Unique within the window; only tabs' `group` keys refer to it       |
| `name`      | String | No       | Name on the group's chip; absent means an unnamed group (a dot)     |
| `color`     | String | No       | One of the eight colour names below; default `grey`                 |
| `collapsed` | Bool   | No       | If true, the group's tabs are hidden behind its chip; default false |

`color` is one of `red`, `green`, `yellow`, `blue`, `magenta`, `cyan`, `grey`
or `orange`, in lowercase. A colour is a name, never an RGB value: it is
resolved from the active theme's palette when drawn, so a group follows a
theme change. Variable substitution does not touch group keys. On load,
surrounding whitespace is trimmed from `name`, and a name that is empty or only
whitespace loads as no name.

### Validation

`Layout::validate` rejects a layout with a validation error (as it does for the
other structural errors) when, within one window:

- two groups share an `id`;
- a tab's `group` names an `id` the window does not declare (a group of another
  window does not count);
- a group's tabs are not contiguous: another tab, grouped or not, sits between
  two of them;
- a group has no tabs.

The same `id` may appear in two different windows. A `color` that is not one of
the eight names is not a validation error but a parse error, as for any other
enum value.

### Compatibility

Every group key defaults, so layouts written before groups existed load
unchanged. A session without groups is saved exactly as before: the group
arrays and `group` are left out, so are `name` when the group has none and
`collapsed` when it is false. `color` is always written for a group that
exists. Freminal versions that predate groups ignore the keys they do not
know, so they load a grouped layout without its groups.

### Save and load

Saving writes groups under their window, with the ids `g1`, `g2`, ... in the
order each group's first tab appears, whatever ids the running window held.
Saving the same session twice gives the same bytes. When a layout's groups are
already in saved form (ids `g1`, `g2`, ... listed in first-tab order, trimmed
names, and no collapsed group holding the active tab), loading and saving it
writes its groups back unchanged. Otherwise its groups may change the first
time it is loaded and saved again: ids are renumbered, names trimmed, and a
collapsed group that holds the active tab comes back expanded.

Loading rebuilds the groups after the tabs are built and the active tab is
chosen. A group that is saved `collapsed = true` but holds the active tab
loads expanded, because the active tab is never hidden. A tab that fails to
build drops out of its group; a group left with no tabs is dropped, and a group
whose built tabs are no longer one run is skipped.

---

## Pane Node Properties

The pane tree is a flat list of nodes with parent references. Each
`[[windows.tabs.panes]]` entry is either a **split node** (has `split` and
`ratio`) or a **leaf node** (has no `split`). Leaf nodes represent actual
terminal panes.

| Field       | Type   | Required | Description                                              |
| ----------- | ------ | -------- | -------------------------------------------------------- |
| `id`        | String | Yes      | Unique within the tab (for parent references)            |
| `parent`    | String | No       | ID of the parent split node (absent for root)            |
| `position`  | String | No       | `"first"` or `"second"` within the parent split          |
| `split`     | String | No       | `"vertical"` or `"horizontal"` — makes this a split node |
| `ratio`     | Float  | No       | Split ratio, default 0.5; clamped to 0.1-0.9             |
| `directory` | String | No       | Working directory (supports `~` and variables)           |
| `command`   | String | No       | Command to run after shell starts                        |
| `shell`     | String | No       | Override the default shell for this pane                 |
| `env`       | Table  | No       | Extra environment variables: `env = { FOO = "bar" }`     |
| `preset`    | String | No       | Name of a `[presets.<name>]` table in the config         |
| `title`     | String | No       | Initial pane title (before shell OSC overrides)          |
| `active`    | Bool   | No       | If true, this pane/tab has focus on launch               |

A pane whose `directory` does not exist, is not a directory, contains control
characters, or cannot be checked within 250 ms starts in the default directory
instead of failing.

A tab with a single pane omits `parent`, `position`, and `split` — just one
pane entry with the leaf properties.

The flat-list-with-parent-refs representation is used because deeply nested
inline TOML tables for trees are ugly and hard to edit. Each node is
self-contained and easy to add, remove, or reorder.

---

## Presets

A leaf may name a preset from the config (`preset = "work"`). The pane takes the
preset's theme, bell and ligature setting, and is spawned with its shell, command
and environment under the leaf's own values:

- the leaf's `shell` and `command` replace the preset's;
- the leaf's `env` is merged over the preset's by name;
- an empty `shell`, in the leaf or the preset, counts as unset, and so does an
  empty `command` in the preset;
- an empty `preset` name in the leaf counts as unset, and is not saved;
- an empty `command` in the leaf is a value: it replaces the preset's command,
  and only Enter is typed.

Variable names are compared as the platform compares them, with or without a
preset. On Windows they ignore case: the leaf's value beats the preset's, and
of several spellings in one table the one that sorts first is used, capitals
before small letters. Elsewhere names are case-sensitive. An empty `TERM` is
ignored in either table, so it hides no other `TERM`.

The name is literal: variable substitution is not applied to it, nor to any
value the preset holds. `preset` on a split node is ignored.

A name the config does not have is not an error. The pane opens without the
preset, a message says so, and the pane keeps the name, so that it is saved
again and takes the preset's theme, bell and ligature setting if a config reload
provides it.

The preset's command is typed when the user opens the layout (command line,
`[startup] layout`, menu or picker), even if the file is `last_session.toml`,
and not when freminal restores the last session by itself at startup. A leaf's
own `command` is typed either way.

---

## Variable Substitution

Layouts support variable substitution for reusability across projects. One
layout file can target many projects:

```sh
freminal --layout project.toml ~/projects/frontend
freminal --layout dev.toml --var project_dir=~/projects/backend
```

### Substitution Forms

- **Positional args:** `$1`, `$2`, etc. from the command line (in the first
  example above, `~/projects/frontend` is `$1`).
- **Named variables:** `${VAR_NAME}` references `[layout.variables]` defaults,
  overridable via `--var NAME=VALUE`.
- **Environment variables:** `$ENV{HOME}`, `$ENV{USER}` for system env vars.
- **Tilde expansion:** a leading `~` is expanded to `$HOME` in every
  substituted field (`directory`, `command`, `shell`, `title` and `env`
  values).

Without variables, layouts would be project-specific (hardcoded paths). The
`$1` positional convention follows shell scripting.

### Per-Pane Environment Variables

The `env` table on a leaf pane supports the same substitution forms as
`directory`, `command`, `shell`, and `title`. Each value is substituted
independently before the pane is spawned. This lets one layout target many
projects while still exporting project-scoped environment variables:

```toml
[[windows]]

[[windows.tabs]]

[[windows.tabs.panes]]
id = "main"
directory = "$1"
env = { PROJECT_ROOT = "$1", AWS_PROFILE = "$ENV{AWS_PROFILE}" }
```

The resolved env map is applied to the pane's PTY environment over the
spawn-time defaults (`TERM_PROGRAM`, etc.), so a layout can override those by
naming the same key. The variables that load shell integration are set again
afterwards.

---

## Save Current Layout

"Save Layout" captures the running session:

- Window count, positions, and sizes
- Tab count and order per window
- Per-tab user rename (`custom_name`), when one was set
- Per-window tab groups (name, colour, collapsed state) and each tab's group
- Per-tab pane tree structure (split directions, ratios)
- Per-pane working directory: the shell's last OSC 7 report when it names an
  existing directory, otherwise read from the OS process (`/proc/<pid>/cwd` on
  Linux, `sysinfo` on macOS and Windows)
- Per-pane title (current OSC title)
- The name of each pane's preset, as the pane has it now
- The active tab and its active pane

The output is a valid layout TOML file. Directories are written as absolute
paths; the user can edit the file to use variables afterward.

Save captures topology + geometry + CWD but **not** running programs, because
we cannot reliably restart an arbitrary program the user was running. Saving
CWDs and window geometry covers 90% of the restore value. A saved pane never
carries `command`, `shell` or `env`, even when the layout it came from set
them, and no foreground process is recorded, as a field or as a comment.

Of a preset only the name is saved. Its values written beside the name would win
over later edits to the preset. It follows that a pane switched to another
preset is restored with that preset's shell and environment, not those of the
program that was running in it.

When neither source yields a working directory (no OSC 7 report and the
process cannot be inspected), the pane is saved without `directory`.

---

## Layout Application Modes

Layouts can be applied in two ways:

1. **Startup (replace):** `freminal --layout dev.toml` or
   `startup.layout = "dev"` in config. Creates the workspace from scratch on
   launch. This is the primary use case.

2. **On-demand replace:** Menu bar > "Layouts" > the layout's name replaces the
   current window's tabs and panes with the layout. If a command is running in
   the window, the close guard (`[close_guard]`) asks first; the prompt holds the
   layout as it was read when it opened, and confirming applies exactly that.
   Further windows in the layout open as new windows.

There is no append mode: a layout cannot be added as extra tabs next to the
existing ones.

---

## Auto-Save and Restore

```toml
[startup]
# Restore the session saved in last_session.toml on the next launch.
# The layout is saved to ~/.config/freminal/layouts/last_session.toml
restore_last_session = true
```

Freminal saves the current layout to `last_session.toml` about once a minute
when the session has changed, and again when it closes. It does this whether or
not `restore_last_session` is enabled; the setting only decides whether the
file is restored. On next launch (if no `--layout` flag or `startup.layout` is
given), it restores from this file. Topology, geometry, CWDs and preset names are
restored; running programs are not (they have exited), and a preset's command is
not typed.

Some cases do not replace the file outright. A session with no open window
is never saved. The save made as the last window closes is skipped when
every restored pane ended by itself without receiving input. The file is
first copied to `last_session-backup-<date>_<time>-UTC.toml.bak` beside it
when it could not be read, when some of its panes or windows did not open,
or when some restored panes have ended by themselves without receiving
input. If the copy cannot be made, the file is not replaced. Only the five
most recent copies are kept. A layout cannot be saved by hand under the name
`last_session`.

---

## Layout Library

Layouts in the layouts folder are discovered automatically. The menu bar
shows them under "Layouts" with their `layout.name` field. The Settings Modal's
"Startup" tab lists all discovered layouts with name and description, and a
Delete button for each; there is no topology preview.

---

## Security: layouts are trusted input

A layout file is executable configuration, equivalent to a shell script. The
`command`, `shell` and `env` fields (and each pane's working directory) are
applied with no confirmation prompt when the layout is loaded: `command` is
typed into the pane's shell as if you had entered it, `shell` selects the
program that is spawned, and `env` is exported into the pane's environment. A
`preset` name applies the shell, command and environment of that preset in the
user's own config in the same way.

A layout can reach Freminal from several places, and none of them asks about
what the layout runs (the close guard asks only about commands a load would end):

- Any file in the layout library (`~/.config/freminal/layouts/` or your
  platform's equivalent), including `last_session.toml`, which auto-save
  writes and `startup.restore_last_session` reloads on launch.
- The `--layout <name|path>` command-line argument, which accepts either a
  library name or a path to any `.toml` file.
- The `[startup] layout` config key, which takes the same name or path.
- The Layouts menu, which loads from the library.

Terminal output cannot write `command`, `shell`, `env` or `preset`. A program running in
a pane can only influence the working directory recorded when a layout is
saved (through OSC 7), and that value is validated before it is used.

Only load layouts you wrote or have read. Treat a layout you downloaded the
same way you would treat a script: read it before you run it. Keep the layout
directory writable only by you, since anyone who can write a file there can
have its commands run the next time that layout, or the last session, loads.
