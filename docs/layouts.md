---
title: Layouts
description: Save your windows, tabs and split panes as a TOML layout, write one by hand with variables, and load it from the command line, the Layouts menu, the layout picker or at startup.
order: 30
---

A layout is a TOML file that describes a workspace: which windows to open, which tabs each one
has, how each tab is split into panes, and what each pane starts with (a directory, a command, a
shell, environment variables, a title, a preset). Layouts are plain text, so you can edit them by
hand, share them and keep them in version control next to a project.

## Where layout files live

Freminal keeps its layouts in one folder and finds every `.toml` file in it:

| Platform  | Folder                                            |
| --------- | ------------------------------------------------- |
| Linux/BSD | `$XDG_CONFIG_HOME/freminal/layouts/`              |
| macOS     | `~/Library/Application Support/Freminal/layouts/` |
| Windows   | `%APPDATA%\Freminal\layouts\`                     |

On most Linux systems the first one is `~/.config/freminal/layouts/`. Freminal creates the folder
the first time it needs it. A file that is not valid TOML, or that has a key with the wrong kind of value (a number where a
string belongs, say), is left out of the Layouts menu, and freminal shows a message at startup
naming the files it skipped.

## Write a layout

This layout opens one window with two tabs. The first tab has an editor on the left and a
terminal over a Git client on the right. Save it as `dev.toml` in the layouts folder:

```toml
[layout]
name = "Development"
description = "Editor, terminal and git, plus a server tab"

[layout.variables]
project_dir = "~/projects/default"

[[windows]]
size = [1200, 800]

  [[windows.tabs]]
  title = "Editor"
  active = true

    [[windows.tabs.panes]]
    id = "root"
    split = "vertical"
    ratio = 0.65

    [[windows.tabs.panes]]
    id = "editor"
    parent = "root"
    position = "first"
    directory = "${project_dir}"
    command = "nvim ."
    active = true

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
    env = { RUST_LOG = "debug", PROJECT_ROOT = "${project_dir}", USER_NAME = "$ENV{USER}" }
```

### The header

`[layout]` is optional. `name` is what the Layouts menu shows (a layout without one appears as
"Unnamed Layout"), and `description` is a note for you. `[layout.variables]` holds default values
for [variables](#use-variables-in-a-layout).

### Windows and tabs

Each `[[windows]]` block is one window. `size` is width and height in pixels, `position` is
`[x, y]` in pixels on the desktop. Both are optional.

`monitor` puts the window on a monitor, counted from 0 in the order your system lists them. With
`monitor` set, `position` is measured from that monitor's top-left corner, and a window with no
`position` is centred on it (by its content size, so a title bar sits it slightly low). A monitor
number that does not exist is logged and ignored, and `position` then counts from the desktop
origin as usual.

Freminal cannot position windows on Wayland, where the compositor decides, so `position` and
`monitor` are ignored there; `size` still applies.

Each `[[windows.tabs]]` block is a tab. Mark one tab `active = true` to have it selected when the
layout opens; otherwise the first tab is. `title` is the tab's starting title, and the shell can
replace it. `custom_name` is a name you pinned yourself (by renaming the tab), and freminal keeps it.

If you only need one window, leave out `[[windows]]` and write the tabs at the top level as
`[[tabs]]` with `[[tabs.panes]]`:

```toml
[layout]
name = "Simple"

[[tabs]]
title = "Main"

  [[tabs.panes]]
  id = "main"
  directory = "~/projects"
```

### Tab groups in a layout

A window can gather neighbouring tabs into [tab groups](tabs.md#group-tabs). List each group
under its window as `[[windows.tab_groups]]`, then name its `id` in each member tab's `group` key:

```toml
[[windows]]

  [[windows.tab_groups]]
  id = "work"
  name = "Work"
  color = "blue"
  collapsed = true

  [[windows.tabs]]
  title = "Editor"
  group = "work"

  [[windows.tabs]]
  title = "Server"
  group = "work"

  [[windows.tabs]]
  title = "Notes"
```

A group has these keys:

| Key         | What it does                                                                                             |
| ----------- | -------------------------------------------------------------------------------------------------------- |
| `id`        | Required. A name for the group that tabs refer to. It must be unique within its window.                  |
| `name`      | The name on the group's chip. Without one the chip is a coloured dot.                                    |
| `color`     | One of `red`, `green`, `yellow`, `blue`, `magenta`, `cyan`, `grey` or `orange`. The default is `grey`.   |
| `collapsed` | `true` to hide the group's tabs behind its chip. The default is `false`.                                 |

The tabs of a group must sit next to each other in the list, and every group needs at least one
tab. A layout that breaks these rules, names a group that does not exist, repeats an `id` in one
window, or uses a colour that is not in the list is not loaded, and freminal says why. Group
names lose any whitespace at either end, and a name that is empty or only whitespace counts as no name;
variables are not filled in.

With the single-window shorthand, write `[[tab_groups]]` at the top level next to `[[tabs]]`.

If a collapsed group holds the tab marked `active = true`, the group opens expanded so the
active tab is never hidden.

When you save a session, freminal writes each window's groups, with their names, colours and
collapsed state, and gives every tab its `group`. Saved groups are numbered `g1`, `g2` and so on
in tab order. A session with no groups is written without any group keys, and layouts written
before groups existed load as they always did.

### Panes and splits

A tab's panes are a flat list. Each entry has an `id` that is unique within the tab. There are
two kinds:

- A **split** has `split = "vertical"` (left and right) or `split = "horizontal"` (top and
  bottom), and a `ratio` for how much room the first half gets. The ratio defaults to `0.5`, and
  freminal keeps it between `0.1` and `0.9`. Every split needs exactly two children.
- A **pane** is a terminal. It has no `split`.

Exactly one entry has no `parent`: it is the top of the tab, and it can sit anywhere in the list.
Every other entry names its `parent` (the `id` of a split) and its `position` in it, either
`"first"` (left or top) or `"second"` (right or bottom). A tab with a single pane needs only that
one entry. Mark one pane `active = true` to give it focus.

A pane can set:

| Key         | What it does                                                             |
| ----------- | ------------------------------------------------------------------------ |
| `directory` | Folder to start in. `~` means your home folder (see below).              |
| `command`   | Typed into the pane's shell, followed by Enter, once the shell starts.   |
| `shell`     | Program to run instead of your default shell, for this pane only.        |
| `env`       | Extra environment variables: `env = { FOO = "bar" }`.                    |
| `preset`    | Name of a [preset](#open-a-pane-with-a-preset) to open the pane with.    |
| `title`     | Starting title for the pane.                                             |
| `active`    | Give this pane focus when the layout opens.                              |

`~` is filled in from the `HOME` environment variable, which Windows usually does not set, so
write a full path on Windows.

If a `directory` does not exist, is not a folder, or cannot be checked within a fraction of a
second, the pane starts in the default folder instead of failing.

## Open a pane with a preset

A pane can name one of the [presets](configuration.md#presets) in your config:

```toml
[[tabs]]

  [[tabs.panes]]
  id = "main"
  preset = "work"
```

The pane gets the preset's theme, bell, ligatures, shell, command and environment variables. What
the pane entry sets itself wins: its own `shell` and `command` replace the preset's, and its `env`
is added to the preset's variables, replacing those with the same name.

An empty `shell` is the same as leaving `shell` out, and an empty `preset` the same as leaving
`preset` out. An empty `command` is not: `command = ""` replaces the preset's command, and only
presses Enter once in the shell.

On Windows, variable names ignore case, so a pane's `Path` replaces its preset's `PATH`. If one
`env` table spells a name in more than one way, only one spelling is used: the one that sorts
first, with capital letters before small ones (`PATH` before `Path`). An empty `TERM` is ignored
here too. On other systems, names that differ in case are different variables.

The name is taken literally, with no variables. If your config has no preset of that name, the pane
opens without it and freminal says so. A layout stores only the name, so you need the preset in your
own config to use a layout that someone else wrote.

## Use variables in a layout

Variables let one layout serve many projects. They work in `directory`, `command`, `shell`,
`title` and the values of `env`:

- `${name}` is a named variable. Give it a default under `[layout.variables]`.
- `$1`, `$2`, and so on are the extra words you put after `--layout` on the command line.
- `$ENV{NAME}` is an environment variable, such as `$ENV{HOME}`.

They are not filled in within `preset`, or within the preset's own values.

A reference that cannot be filled in stays as written, so a missing `$1` shows up as a literal
`$1`. Give every variable a default if you also load the layout from the menu, which passes no
extra words.

## Open a layout

From the command line, pass the layout's name (the file name without `.toml`) or a path to a
`.toml` file. Words after it become `$1`, `$2`; `--var NAME=VALUE` sets a named variable and can
be repeated:

```sh
freminal --layout dev --var project_dir=~/projects/backend
freminal --layout ./layouts/work.toml ~/projects/frontend
```

Extra words fill in only `$1`, `$2` and so on. They do not change a named variable, so the `dev`
layout above, which uses `${project_dir}`, needs `--var`.

`--layout` cannot be combined with `-e`. If you also pass `--working-directory`, panes that do
not set their own `directory` start there. See [the command-line reference](/docs/cli/).

To open a layout every time freminal starts, set it in `config.toml`. The value is a file name
without `.toml`, or a path:

```toml
[startup]
layout = "dev"
```

If no file has that name, freminal also accepts a layout's `name` from its `[layout]` header. A
`--layout` on the command line wins over this setting. A layout opened this way gets no `$1` and no
`--var` values, so rely on `[layout.variables]` defaults. The Startup tab of the Settings window
also has a Default Layout picker, which lists layouts by name and saves the file name (or the
file's full path, when its name without `.toml` would itself read as a path).

To open a layout from a running window, use the **Layouts** menu and click its name. The layout
replaces the current window's tabs and panes, and any extra windows in the layout open as new
windows. There is no way to add a layout's tabs next to your existing ones.

If a command is still running in the window, freminal lists what is running and asks first, because
loading the layout would end it. Choose **Load Anyway** or press Ctrl+Enter to load the layout, or
press Escape to keep your tabs as they are. Freminal reads the file before it asks, so a change you
make to the file while the question is open is not picked up. With nothing running, the layout loads
straight away. Freminal knows what is running from
[shell integration](shell-integration.md); the `[close_guard]` options in
[the configuration reference](/docs/config/) turn the question off, or make freminal also ask about
panes it knows nothing about. A layout opened when freminal starts replaces nothing, so it never
asks.

You can also open the layout picker from the keyboard, which works even when the menu bar is
hidden. It has no default key. To bind one, add it to `config.toml`; see
[the keybindings reference](/docs/keybindings/):

```toml
[keybindings]
load_layout = "Ctrl+Alt+O"
```

The picker is a centred window titled **Load Layout** that lists the same layouts as the Layouts
menu, with each layout's description beside its name. Type to filter the list by name, press Up
and Down to move the highlight, and press Enter or click a layout to load it. Escape closes the
picker without loading anything. If you have no layouts yet, the picker tells you which folder to
put them in. Loading from the picker works like the menu: it replaces the current window's tabs
and panes, and asks first if a command is still running in the window.

Layouts run what they contain: `command`, `shell` and `env` take effect as soon as the layout
loads, with no prompt. So do the command, shell and environment of a preset the layout names. Read a
layout you did not write before you open it, and keep the layouts folder writable only by you.

## Save your current session

Open **Layouts**, choose **Save Layout**, type a name and press Enter. Freminal writes every open
window to a file in the layouts folder, named after what you typed with anything other than
letters, digits, `-` and `_` turned into `_`. Saving under a name you already used replaces that
file. The new layout appears in the Layouts menu straight away.

A saved layout records each window's size and position, the tabs and their order, the
[tab groups](#tab-groups-in-a-layout) with their names, colours and collapsed state, the split
structure and ratios, each pane's folder and title, the active tab and its active pane, the
names you gave tabs, and the name of each pane's preset. It does not record running programs, a
pane's [Toggle Ligatures](configuration.md#turn-ligatures-on-or-off-in-one-pane) choice, or
any `command`, `shell` or `env`, including the values of a preset; add those by hand afterwards.
Folders are saved as absolute paths, and you can swap them for variables.

Freminal reads a pane's folder from the shell when shell integration is on (see
[shell integration](shell-integration.md)) and otherwise asks the operating system, so folders
are recorded even without it.

Save Layout has no default key. A key bound to it opens the same name prompt as the menu. To
bind one, add it to `config.toml`; see [the keybindings reference](/docs/keybindings/):

```toml
[keybindings]
save_layout = "Ctrl+Alt+S"
```

## Restore your last session automatically

Freminal keeps a layout called `last_session.toml` in the layouts folder. It rewrites it about
once a minute when something has changed, and again when you close freminal. At the next launch
it opens that layout, so your windows, tabs, splits and folders come back. Programs that were
running are not restarted.

A pane with a [preset](#open-a-pane-with-a-preset) comes back with that preset's theme, bell,
ligatures, shell and environment variables, as your config defines them now. The preset's command is
not typed, because you did not ask for these panes just now. (A layout you open yourself, including
this file opened from the Layouts menu, does type it.)

Only the preset's name is saved, so a pane you gave another preset with Switch Preset comes back
with **that** preset's shell and environment, not those of the program that was running in it. A
pane you switched to "No preset" comes back with your global settings.

Restore is on by default. To turn it off:

```toml
[startup]
restore_last_session = false
```

Freminal still keeps `last_session.toml` up to date when the setting is off, so you can turn it
back on later; it just does not open it. The last session is also not restored when:

- you pass `--layout`, or `[startup] layout` is set, because that layout opens instead;
- you start freminal with a command (`freminal -- vim notes.txt` or `freminal -e htop`);
- you pass `--working-directory`.

A launch that starts with a command is not saved either, since a one-off program is not worth
restoring.

If `last_session.toml` is empty or damaged, freminal shows a message and opens a normal shell.
The file also appears in the Layouts menu as "Last Session".

### If your last session does not come back

Freminal keeps your saved session when it cannot restore all of it:

- **The file is damaged, or some panes or windows do not open.** Freminal copies the file before
  saving over it, and a message names the copy.
- **Some shells exit by themselves before you type anything**, for example because of an error in a
  startup file, while others keep running. The next save leaves those panes out, so freminal copies
  the file first. With `--hold`, a pane that stays open after its shell exited is saved without its
  folder, so freminal makes a copy then too.
- **Every shell exits by itself before you type anything.** Closing the last window then does not
  save, so the file keeps what was last saved.
- **No pane starts**, for example because the shell set in your configuration no longer exists. The
  file is left alone. Fix the shell and start freminal again.

If freminal closes as it makes a copy, you will not see the message. Look in the layouts folder if
something is missing. Copies have names such as `last_session-backup-2026-12-27_14-03-22-UTC.toml.bak`,
with the time in UTC.

**Only the five most recent copies are kept.** Each new one replaces the oldest, so after five more,
the copy you need is gone. If something is missing, recover it now rather than after a few more
launches.

To use a copy:

1. Rename it so that it ends in `.toml`, for example `recovered.toml`. This also keeps it from being
   replaced.
2. If the file was damaged, correct it.
3. Run `freminal --layout recovered`.

The Layouts menu lists it too, the next time you start freminal, but as "Last Session": the menu
shows the `name` written in the file, so change that to tell the two apart.

If a message says "Session is not being saved", freminal could not make the copy, so it leaves the
file alone and saves no session until it can. The message gives the reason, such as a file that
freminal is not allowed to read. Fix that, or move `last_session.toml` out of the folder.

You cannot save a layout of your own under the name "last session", because freminal would replace
it with the next automatic save.

## Manage the library

Every `.toml` file in the layouts folder shows up in the Layouts menu and in the Startup tab of
the Settings window, which also lists each layout's description and has a Delete button. You can
also add, rename or delete files yourself. For every option mentioned here, see
[the configuration reference](/docs/config/).
