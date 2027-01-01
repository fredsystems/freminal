---
title: Configuration
description: Where freminal's config file lives, how settings are layered, how to change them from the Settings window or by reloading the file, and how to manage them with home-manager.
order: 20
---

Freminal reads one TOML file, `config.toml`. Every setting is optional: anything you leave out
keeps its built-in default, so a config file can be as short as one line.

## Find the config file

The file lives in a different place on each platform:

| Platform | Path                                                 |
| -------- | ---------------------------------------------------- |
| Linux    | `$XDG_CONFIG_HOME/freminal/config.toml`              |
| macOS    | `~/Library/Application Support/Freminal/config.toml` |
| Windows  | `%APPDATA%\Freminal\config.toml`                     |

On Linux `$XDG_CONFIG_HOME` is usually `~/.config`, so the file is `~/.config/freminal/config.toml`.
Freminal creates the folder, but not the file. Create the file yourself, or open the
[Settings window](#change-settings-in-the-settings-window) and click Apply, which writes it.

Linux also reads an optional system-wide file at `/etc/freminal/config.toml`.

For a starting point with every option documented, copy
[`config_example.toml`](https://github.com/fredsystems/freminal/blob/main/config_example.toml).
The full list of options and their defaults is in the [configuration reference](/docs/config/).

## Write a minimal config

This file sets a font, a cursor and a theme, and leaves everything else at its default:

```toml
[font]
family = "JetBrainsMono Nerd Font"
size = 14.0

[cursor]
shape = "bar"
blink = false

[theme]
dark_name = "catppuccin-mocha"
light_name = "catppuccin-latte"
mode = "auto"

[scrollback]
limit = 20000

[keybindings]
reload_config = "Ctrl+Alt+R"
```

Here `mode = "auto"` follows your operating system's light or dark setting. See
[themes](/docs/themes/) for the theme names and [keybindings](/docs/keybindings/) for the actions
you can rebind and their defaults.

If the file has a syntax error, an unknown theme name or a value outside its allowed range (a
font size outside 4 to 96, for example), freminal exits at startup instead of guessing. It prints
the error to the terminal it was started from. On Windows freminal has no console, so the error is
not shown and the window simply never opens.

## Use a different config file

Pass `--config` to read a specific file:

```sh
freminal --config ~/dotfiles/freminal-work.toml
```

With `--config`, freminal reads only that file on top of the built-in defaults. The user file, the
system file and `FREMINAL_CONFIG` are all ignored. Settings you apply in the Settings window are
saved to that file too.

## How settings are layered

Freminal builds its settings in this order, and a later step overrides an earlier one:

1. The built-in defaults.
2. `/etc/freminal/config.toml` (Linux only), if it exists.
3. Your user `config.toml`, if it exists.
4. The file named by the `FREMINAL_CONFIG` environment variable, if it is set and the file exists.
5. Command-line flags.

Layers are merged section by section. A file only affects the sections it contains, so a system
file can set a default `[font]` and your user file can set only `[theme]`. When two files both
contain the same section, the later file's section replaces the earlier one completely: keys the
later file leaves out go back to their defaults rather than keeping the earlier file's value.
`[keybindings]` is the exception. It merges action by action, so a later layer replaces only the
actions it names. See [Change a keyboard shortcut](#change-a-keyboard-shortcut) for how your shortcuts
and the defaults combine.

Passing `--config` replaces steps 2 to 4 with that one file.

Three command-line flags override a config setting: `--shell` overrides `[shell] path`,
`--hide-menu-bar` turns on `[ui] hide_menu_bar`, and `--layout` overrides `[startup] layout`. The
other flags describe the launch, not your settings. They are listed in the [command line
reference](/docs/cli/).

## Change settings in the Settings window

Open the Settings window with one of these:

- Choose Settings from the Freminal menu.
- Press `Ctrl+Shift+,` (`Cmd+Shift+,` on macOS), the default for the `open_settings` action.

Appearance changes such as the theme and the font preview live as you make them, so you can see
them before you commit. On the Theme tab you do not have to choose a theme to see it: rest the pointer
on one, or move to it with the arrow keys, and your open terminals show it until you move away. The
Theme tab is also where you [make themes of your own](#custom-themes). A terminal whose
[preset](#presets) sets the theme it shows keeps that one. Likewise, a terminal whose preset sets
`ligatures` does not follow a preview of the ligature setting.

The buttons at the bottom of the window decide what happens to your changes:

- **Apply** writes your changes to the config file and keeps the window open, so you can keep
  adjusting.
- **OK** does the same and closes the window.
- **Cancel** closes the window without saving. If you have unsaved edits, freminal asks whether to
  save them first. Cancelling puts back the appearance you had before any previews.
- **Reset to Defaults** fills the window with the built-in defaults. Nothing is saved until you
  click Apply or OK.

Apply writes the whole configuration, not only the settings you touched, and it does not keep
comments or formatting from a file you wrote by hand. If you hand-edit your config, make your edits
in the file and use [Reload Config](#reload-the-file-after-editing-it) instead.

The window saves to the `--config` file if you gave one, and otherwise to your user `config.toml`,
even when a system file or `FREMINAL_CONFIG` supplied some of the settings. If that file cannot be
written, or the configuration is managed by [home-manager](#manage-settings-with-home-manager), the
window opens read-only with a banner that says why.

A system file or the `FREMINAL_CONFIG` file can depend on something in your own file. For example, a
preset there may name a theme you made. If a change would stop freminal from starting next time because
of such a file, the window does not save it. The message names the file and says what to do, and your
changes stay in the window. If the other file was already broken, the window saves your change and warns
you that freminal will not start next time.

## Reload the file after editing it

Freminal does not watch the config file. After you edit it, choose Session, then Reload Config
from the menu bar. Freminal re-reads the config files and applies every change to all open windows
and panes. It shows a "Config reloaded" notice, or an error if a file would not load, in which case
your current settings stay in place.

Reload Config reads the same files freminal read when it started, in the same order: the
`--config` file if you gave one, and otherwise the system file, your user `config.toml` and the
`FREMINAL_CONFIG` file, whichever of them existed at startup. If freminal started with no config
file at all, the menu entry is greyed out, and a key bound to the action shows an error message
instead. A file you create after starting freminal is read the next time it starts; until then you
can make the change in the Settings window.

Reload Config has no default shortcut. Bind one with the `reload_config` action, as in the example
above. A reload re-reads the config files only. `--shell` stays in force for as long as freminal
runs, so a changed `[shell] path` reaches panes opened after the reload only if you started
freminal without it. `--hide-menu-bar` no longer applies after a reload.

## Change a keyboard shortcut

Set a shortcut on the Keybindings tab of the Settings window, or under `[keybindings]` in your config
file. The value is a key combination, a list of them, or `"none"` for no shortcut:

```toml
[keybindings]
copy = ["Ctrl+Shift+C", "Ctrl+Insert"]
new_tab = "Ctrl+Alt+N"
quit_all = "none"
```

What you set replaces the default. Here `Ctrl+Shift+T` no longer opens a tab. To keep a default and add
your own, list both, as `copy` does. Actions you leave out keep their defaults. Recording a shortcut in
the Settings window replaces everything the action had, so to give an action several, edit the file.

A combination runs one action. When two actions want the same one:

- One that you set wins over another action's default. The other action loses only that combination.
- If you set it for two actions, the one whose name comes first in the alphabet gets it, wherever the
  lines are and whichever file they are in. The other does not go back to its default. For example, if
  `paste` and `copy` are both `"Ctrl+Alt+X"`, it copies, and `paste` has no shortcut.

The Settings window shows the shortcuts each action really has, so look there if one does not work.

A combination that no action has goes to the program in the terminal. If you move `copy` away from
`Ctrl+Shift+C` and press it out of habit, nothing is copied: the program receives the key, and a shell
that does not know it may print a few characters, such as `9;6u`, on the command line. Delete them and
carry on.

The exception: Cmd+V and Cmd+Alt+V on macOS, and Shift+Insert on Windows, paste unless a shortcut
uses them, even with `paste = "none"`.

## Find and run an action by name

The command palette is a searchable list of the things freminal can do, each with its shortcut if
it has one. It is a quick way to run an action you have not bound to a key, or to look up a
shortcut you have forgotten.

Press `Ctrl+Shift+P` (`Cmd+Shift+P` on macOS), or choose Command Palette from the Window menu. Type
part of a name, press Up and Down to move the highlight, press Enter or click to run the action,
and press Escape to close the palette.

You do not have to type the whole name. The start of each word is enough, in any order, and so are
the first letters: `new t`, `tab new` and `nt` all put New Tab first.

Many actions that would do nothing at the moment are greyed out and cannot be chosen, such as Close
Tab when there is only one tab. Freminal cannot always tell, so an action that is not greyed out may
still have nothing to do, such as Paste with an empty clipboard. If the best match is greyed out,
Enter does nothing rather than run the next one in the list.

The palette acts on the pane that had focus when you opened it. Clicking another pane does not close
it; press Escape for that. It closes by itself if you click another tab or open a menu, if a dialog
appears, or if its pane closes. It does not open while the focused pane's search bar or
command history is showing.

To use another shortcut, bind the `open_command_palette` action:

```toml
[keybindings]
open_command_palette = "Ctrl+Alt+P"
```

## Copy or open something on screen with the keyboard

Hints mode puts a two-letter tag on everything in the focused pane that you may want to pick:

- links, both the ones a program marks as links and web addresses in plain text
- IPv4 and IPv6 addresses
- hashes, such as Git commit names, of 7 to 64 characters
- numbers of 4 to 64 digits

Press `Ctrl+Shift+E` (`Cmd+Shift+E` on macOS), or run Hints Mode from the command palette. Then:

- **To copy,** type the two letters of a tag.
- **To open a link,** hold Shift while you type the second letter. Freminal shows you the address. Press
  Enter to open it, or Escape to leave without opening it. With anything that is not a link, Shift makes
  no difference and the tag copies.
- **To take back the first letter,** press Backspace.
- **To leave,** press Escape, click in the pane, turn the mouse wheel over it or move to another pane.

Always look at the address before you press Enter. The text of a link can say something else than
where it goes, and a program can hide part of it. Characters outside plain English letters, digits
and punctuation are shown as codes such as `%D0%B0`, so that an address cannot pass for another one.
Copying gives you the address as it is. Only the main Enter key opens a link, not the one on the
number pad.

Some links are never opened, such as one to a file that would run as a program, or one where the
part of the address that says where it goes is over 512 characters long as shown. Freminal tells you
why.

What you type goes to hints mode until you leave it, and not to your shell. Output does not end the
mode. If a target is overwritten or scrolls away, its tag goes and the others keep theirs. New output
gets no tags; leave the mode and enter it again to tag it.

Something you can see may have no tag:

- It starts above the top of the pane or goes on below the bottom. You would copy only a part of it.
- It is inside a folded command block.
- It is a file path. Hints mode does not pick those.
- It is an abbreviated hash with no digit in it, or an IPv6 address with no decimal digit, such as
  `dead::beef`. These look too much like ordinary words and code.
- It is in a very long line, or the pane holds more text than hints mode searches at once. It searches
  from the bottom up.
- There are more than 676 targets. The ones nearest the bottom get the tags.

To use another shortcut, bind the `enter_hints_mode` action:

```toml
[keybindings]
enter_hints_mode = "Ctrl+Alt+E"
```

To have no shortcut, set `enter_hints_mode = "none"`. Hints Mode is then still in the command palette.

## Turn ligatures on or off in one pane

`[font] ligatures`, or the `ligatures` key of a pane's [preset](#presets), decides whether a pane
draws font ligatures. To change that for one pane only, focus it and run Toggle Ligatures from the
command palette. Run it again to switch back.

Toggle Ligatures has no default key. To use one, bind the `toggle_ligatures` action:

```toml
[keybindings]
toggle_ligatures = "Ctrl+Alt+F"
```

The choice lasts for the session. It is not saved in your config file, a layout or your last
session, and a pane you split from a toggled pane starts without it. It also ends when:

- Apply in the Settings window, or Reload Config, changes the ligature setting the pane follows.
- You use Switch Preset on the pane to give it a preset, or "No preset", even if the ligature
  setting stays the same.

While you preview a ligature change in Settings, a pane you toggled keeps your choice, and
cancelling does not end it.

## Custom themes

You can make colour themes of your own, in the Settings window or in the config file. A theme you
make can be used wherever a built-in one can: for `dark_name` and `light_name` in `[theme]`, and in a
[preset](#presets).

### Make a theme in the Settings window

Open the Theme tab of the [Settings window](#change-settings-in-the-settings-window) and scroll to
Your themes, below the two lists.

1. In the dark or the light list, choose the theme to start from. Then choose Copy the dark theme or
   Copy the light theme, to match. The copy takes the place of the theme it was
   copied from, so open terminals that use it show your changes as you make them.
   A terminal whose [preset](#presets) sets the theme changes when you click Apply.
2. Type a name for it.
3. Choose one of the 22 colours in the list and change it, either as a hex value such as `#1d2129` or
   by hue, saturation and value. A sample shows all of them together.
4. Click Apply or OK to save it.

The cursor and selection colours can be left for freminal to choose, by turning on Choose
automatically.

Renaming a theme also changes the settings and presets that name it. A theme that something still uses
cannot be deleted; freminal tells you what uses it.

You choose only the colours of the terminal. Freminal works out those of its menus, tabs and windows from
them, and makes sure that their main text can be read. Some built-in themes set those separately, so a copy
of one can look a little different there.

### Write a theme in the config file

Each theme is a `[custom_themes.NAME]` table. Every colour is written `"#rrggbb"`:

```toml
[theme]
dark_name = "my-theme"

[custom_themes.my-theme]
foreground = "#d8dee9"
background = "#1d2129"
ansi = [
  "#3b4252", "#bf616a", "#a3be8c", "#ebcb8b",
  "#81a1c1", "#b48ead", "#88c0d0", "#e5e9f0",
  "#4c566a", "#d06f79", "#b1d196", "#f0d399",
  "#8cafd2", "#c895bf", "#93ccdc", "#eceff4",
]
```

| Key            | What it colours                              | When left out                                |
| -------------- | -------------------------------------------- | -------------------------------------------- |
| `foreground`   | Text                                         | Required                                     |
| `background`   | The background                               | Required                                     |
| `ansi`         | The 16 ANSI colours, normal ones then bright | Required                                     |
| `cursor`       | The cursor                                   | The text colour                              |
| `cursor_text`  | The text under the cursor                    | The background, or a colour that can be read |
| `selection_bg` | The background of selected text              | Worked out from the text and background      |
| `selection_fg` | Selected text                                | A colour that can be read                    |

The order in `ansi` is black, red, green, yellow, blue, magenta, cyan and white, then the bright form of
each. Name the theme elsewhere exactly as you wrote it in its table, capitals included. After you edit the
file, [reload it](#reload-the-file-after-editing-it) to see the new colours in open terminals.

A theme with the config name of a built-in one, such as `dracula`, is used in its place, and the log says
so when the file is read. The Settings window does not let you give a theme such a name.

As with presets, when several [config files](#how-settings-are-layered) have custom themes, the last one
read replaces the whole set. With home-manager, set them under `programs.freminal.settings.custom_themes`.

## Presets

A preset is a named set of settings that you can open a tab or pane with: its own theme, shell,
startup command, environment variables, bell and ligatures. Use one for work you set up the same way
every time, such as a shell on a build host that should look different from your local ones.

```toml
[presets.work]
shell = "/bin/zsh"
command = "ssh build-host"
env = { AWS_PROFILE = "work" }
bell = "none"
ligatures = false
dark_theme = "dracula"
light_theme = "catppuccin-latte"
```

The name after `presets.` is what you see in freminal's lists. It must not be empty or only spaces.
Every key is optional:

| Key           | What it sets                                      | When left out          |
| ------------- | ------------------------------------------------- | ---------------------- |
| `dark_theme`  | Theme used when the dark theme applies            | `[theme] dark_name`    |
| `light_theme` | Theme used when the light theme applies           | `[theme] light_name`   |
| `bell`        | `"visual"`, `"none"`, `"audio"` or `"both"`       | `[bell] mode`          |
| `ligatures`   | `true` or `false`: whether ligatures are drawn    | `[font] ligatures`     |
| `shell`       | Path of the shell program to start                | Your usual shell       |
| `command`     | Typed into the shell, followed by Enter           | Nothing is typed       |
| `env`         | Extra environment variables, as names to strings  | No variables are added |

Whether the dark or the light theme applies is still decided by `[theme] mode`. A preset's `shell`
wins over `--shell`. `shell` and `env` values are used exactly as written, with no `~` or `$NAME`
expansion. A preset cannot set the font family, the font size or the opacity.

### Open and switch presets

- **New Tab with Preset** opens a new tab with the preset you pick. Press `Ctrl+Shift+Alt+T`
  (`Cmd+Option+Shift+T` on macOS), or choose New Tab with Preset from the Tab menu.
- **Switch Preset** gives the focused pane another preset, or "No preset". Press `Ctrl+Shift+Alt+P`
  (`Cmd+Option+Shift+P` on macOS), or choose Switch Preset from the Pane menu.

Both open a list. Type to filter it by name, press Up and Down to move the highlight, press Enter
or click to choose, and press Escape to close it. You can rebind them as `new_tab_with_preset` and
`switch_preset`; see the [keybindings reference](/docs/keybindings/).

The first preset is highlighted when a list opens, so Enter alone chooses it. If the focused pane
already has a preset, Switch Preset highlights that one instead. "No preset" is the first row of the
Switch Preset list, above the presets.

Switching changes the pane's theme, bell and ligatures at once. The program already running in the
pane keeps the shell and environment it started with, and the new preset's command is not typed.

When you split a pane that has a preset, the new pane takes the same preset, with its theme, bell,
ligatures, shell and environment, but its command is not typed again. A plain new tab or window uses
your global settings. To open a new window with a preset, name the preset in a
[layout](layouts.md#open-a-pane-with-a-preset).

### Edit presets in the Settings window

The Presets tab of the [Settings window](#change-settings-in-the-settings-window) lists your
presets. You can add, duplicate, rename and delete them, and edit every key. Environment values are
hidden until you choose Show values.

Click Apply or OK to save a preset you added or changed. Saving one does not put it on any pane: to
use it, [open a tab with it or switch a pane to it](#open-and-switch-presets). Only a pane that
already uses the preset takes its changed theme, bell or ligature setting at once. A changed shell,
command or environment applies to panes you open with the preset afterwards.

Renaming or deleting a preset leaves the panes that use it running, with your global theme, bell and
ligature setting. A layout that names the old name opens that pane without a preset and tells you.

### Keep secrets and recordings in mind

`env` values are plain text in the config file. When freminal saves a config file in which any
preset sets a variable, it makes the file readable by you alone (Linux, BSD and macOS). It does not
change the permissions of a file you write by hand or of the target of a symbolic link, so set those
yourself.

Do not put a secret into a home-manager setting. The file home-manager generates is in the Nix store,
which every user of the machine can read, and you cannot change its permissions. Put your presets in
a file of your own outside the store, readable by you alone, and point the `FREMINAL_CONFIG`
environment variable at it. Its `[presets]` replaces the whole set, so it must hold every preset you
want.

A preset's command is typed into the shell, so a [recording](recording.md) holds it as it holds
anything you type.

Where the debug log lists the settings freminal loaded, it names a preset's variables and says
whether it has a command, but shows neither a variable's value nor the command.

### Presets in more than one config file

When several [config files](#how-settings-are-layered) have presets, the last one read replaces the
whole set. Presets are not combined: if your user file defines one preset, you no longer see any
from the system file. Keep every preset you want in the same file.

With home-manager, set them under `programs.freminal.settings.presets`.

## Manage settings with home-manager

If you use Nix, the home-manager module generates `config.toml` for you from a `settings`
attribute set. Import the module from the freminal flake and enable it:

```nix
{
  imports = [ freminal.homeManagerModules.default ];

  programs.freminal = {
    enable = true;
    settings = {
      font.family = "JetBrainsMono Nerd Font";
      font.size = 14.0;
      cursor.shape = "bar";
      theme.dark_name = "catppuccin-mocha";
      theme.light_name = "catppuccin-latte";
      theme.mode = "auto";
      keybindings.new_tab = "Ctrl+Shift+T";
    };
  };
}
```

The attribute names match the TOML sections and keys. Most options in the
[configuration reference](/docs/config/) are available as typed attributes, but the module's list
is fixed and a few options are missing, so a setting you cannot find there cannot be set through
the module. The `[bell]` options are all there: `bell.mode` takes every mode, and
`bell.on_command_finished` is available. The module writes the file to
`$XDG_CONFIG_HOME/freminal/config.toml` on Linux and to
`~/Library/Application Support/Freminal/config.toml` on macOS. It only writes the settings you set,
plus `cursor` and `theme`, which are always written with the module's own defaults. A setting you
leave unset, such as `scrollback.limit`, keeps freminal's built-in default.

The generated file is marked as managed by home-manager. The Settings window then opens read-only
and tells you to change your home-manager configuration instead. See [install](install.md) for
getting the package itself.

## Related pages

- [Configuration reference](/docs/config/): every option, its type and default.
- [Command line reference](/docs/cli/): every flag.
- [Keybindings](/docs/keybindings/): the default shortcuts and the actions you can rebind.
- [Themes](/docs/themes/): the bundled colour schemes.
- [Layouts](layouts.md): saved tab and pane arrangements, loaded at startup or from the menu.
- [Shell integration](shell-integration.md): the `[shell_integration]` settings.
