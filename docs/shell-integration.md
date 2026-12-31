---
title: Shell integration
description: Mark prompts and commands, track the working directory, and get notified when long commands finish, with no setup for bash, zsh and fish.
order: 40
---

Shell integration is a small script that runs inside your shell and tells freminal where each prompt, command and result begins and ends. Freminal turns that into command blocks and gutters, remembers your working directory, and can notify you when a long command finishes.

For bash, zsh and fish you do not have to set anything up. Freminal loads the scripts itself when it starts your shell.

## What you get

- **Command blocks and gutters.** Each command, with its output, becomes a block. A thin strip on the left edge shows its status: the theme's green for success, red for failure and yellow while it runs. Commands that run for two seconds or more get a duration label. Configure this under `[command_blocks]`.
- **Jump between commands.** `Ctrl+Shift+Up` and `Ctrl+Shift+Down` move to the previous and next prompt.
- **Copy a command's output.** `Ctrl+Shift+Y` copies the output of the last finished command. The right-click menu has "Copy Command Output" for the block under the pointer.
- **Fold and unfold output.** Clicking the placeholder row of a folded block unfolds it, and `Ctrl+Shift+U` unfolds every block. The fold actions `fold_previous_command` and `fold_all` have no default key; bind them under `[keybindings]` if you want them.
- **A new tab or split opens where you were.** The shell reports its working directory at every prompt, so a new tab or split starts in the directory you `cd`'d to. Without the integration, freminal falls back to asking the operating system for the shell's directory.
- **Quick command history.** `Ctrl+Shift+M` opens a searchable list of your shell history and this session's commands. The scripts tell freminal which history file your shell really uses. Picking an entry types it at the prompt without running it.
- **Click to move the cursor.** A plain left click on the line you are typing moves the cursor there. See [Click to move the cursor](#click-to-move-the-cursor).
- **Notifications.** See [Get notified when a command finishes](#get-notified-when-a-command-finishes).
- **`sudo` keeps the terminfo entry.** See [Keep TERMINFO under sudo](#keep-terminfo-under-sudo).

The default keys are listed on the [keybindings reference](/docs/keybindings/). The escape sequences the scripts send are documented as [OSC 133 A](/docs/vt/osc-133-a/), [OSC 133 D](/docs/vt/osc-133-d/), [OSC 7](/docs/vt/osc-7/) and [OSC 1338](/docs/vt/osc-1338/), and [how freminal treats OSC 133](vt/concepts/osc-133-freminal.md) explains which tool's markers freminal uses.

## How it is turned on

When freminal starts your shell in a pane, it recognises bash, zsh and fish by the name of the program and sets up the environment so the scripts load first:

| Shell | What freminal does                                                                                                         |
| ----- | -------------------------------------------------------------------------------------------------------------------------- |
| bash  | Starts bash with `--posix --login` or `--rcfile` so the script loads first, as below                                       |
| zsh   | Sets `ZDOTDIR` to the script's directory and restores your own `ZDOTDIR` afterwards                                        |
| fish  | Puts the script's directory first in `XDG_DATA_DIRS` so fish loads its `vendor_conf.d` file, then puts your own value back |

Bash starts the same kind of shell it would without shell integration:

- **Your default shell** (no `shell` from a layout pane or a [preset](configuration.md#presets), no `--shell` and no `[shell] path`) is a login bash. Freminal starts it with `--posix --login` and sets `ENV` to the script. In posix mode bash reads only `ENV`, so the script leaves posix mode, puts your own `ENV` back (an interactive `sh` you start later does not load the script again) and then reads your startup files itself.
- **A shell you set explicitly** (a layout pane's or a preset's `shell`, `--shell` or `[shell] path`) is a non-login bash. Freminal starts it with the script as its `--rcfile`. Bash reads its system bashrc first, if your bash was built with one, and the script then reads `~/.bashrc`.

Either way, bash reads the same startup files it reads without shell integration. A login shell reads `/etc/profile`, then the first of `~/.bash_profile`, `~/.bash_login` and `~/.profile` that exists. A non-login shell reads your system's bashrc (for example `/etc/bash.bashrc` on Debian and Ubuntu) and then `~/.bashrc`. Your default shell is a login shell, so if your `~/.bash_profile` does not source `~/.bashrc`, `~/.bashrc` is not read. That is the same as with shell integration off and in other terminals that start login shells. To have it read, source it from `~/.bash_profile`:

```bash
if [ -f ~/.bashrc ]; then . ~/.bashrc; fi
```

For zsh your usual files run after the script, `~/.zshenv` and the rest, and for fish its usual configuration. Your prompt theme, aliases and functions keep working. Prompt frameworks such as Starship are fine: the scripts re-attach their markers around whatever prompt you have.

For fish, freminal's directory is in `XDG_DATA_DIRS` only long enough for fish to load the script. The script then puts your own value back, or leaves the variable unset if you had none, so programs you start from fish after startup do not see freminal's directory, and a fish you start from inside one loads no integration, as with bash and zsh. If something earlier in fish's startup changed `XDG_DATA_DIRS`, only freminal's entry is removed.

A `ZDOTDIR` (zsh) or `XDG_DATA_DIRS` (fish) set in a [layout](layouts.md) pane's `env` counts as your own value: zsh reads your startup files from that `ZDOTDIR`, and fish gets that `XDG_DATA_DIRS` back. An inherited `ZDOTDIR` or `XDG_DATA_DIRS` (one in freminal's own environment) is kept the same way even when it is not valid UTF-8.

zsh has one limit. zsh reads the global zshenv (`/etc/zshenv` or `/etc/zsh/zshenv`, depending on how your zsh was built) first, and `$ZDOTDIR/.zshenv` after it. If the global zshenv sets `ZDOTDIR`, that runs before freminal's script can restore yours, while `ZDOTDIR` still points at freminal's folder. What happens next depends on how it is set:

- **A conditional default**, such as `: ${ZDOTDIR:=$HOME/.config/zsh}`. The default is not applied, because `ZDOTDIR` is already set, and zsh reads `~/.zshenv` and the rest from `$HOME`. To have your own `ZDOTDIR` used, set it in the login environment, so that freminal and your shell both inherit it, or in the pane's `env`, or in `~/.zshenv`.
- **An unconditional assignment**, such as `export ZDOTDIR=...`. It overrides the login environment, the pane's `env` and freminal's folder, so zsh never reads freminal's script or your `~/.zshenv`, and the integration is off without a message. None of the workarounds above help. Change the assignment in the global zshenv to a conditional default (the form above), or remove it.

The scripts are only loaded for a shell that freminal starts itself. They are not loaded when the pane runs a command instead of a shell (for example `freminal -- htop`), when the shell is anything other than bash, zsh or fish, or over `ssh` on a remote machine.

Freminal looks at the shell the pane runs: a [layout](layouts.md) pane's own `shell`, else the `shell` of the pane's [preset](configuration.md#presets), else `--shell`, else `[shell] path`, else your default shell. On Linux and macOS, your default shell is the program named by `SHELL` (a pane's `env` can set it), or your account's login shell when `SHELL` is unset or does not name an executable file. On Windows, your default program is `cmd.exe` (from `ComSpec`), so shell integration applies only to a bash, zsh or fish you set with `--shell`, `[shell] path` or the `shell` of a layout pane or preset.

**macOS's built-in bash starts without shell integration.** When your default shell is Apple's `/bin/bash` (version 3.2), Freminal starts it exactly as it does with shell integration off, because that bash never reads `ENV` in posix mode, which is how the login launch loads the script. You get your normal login shell, without command blocks from the integration. To get the integration, install a newer bash (Homebrew or Nix) and make it your shell, or set `[shell] path = "/bin/bash"`: an explicitly set shell is a non-login bash started with `--rcfile`, which works with Apple's bash.

Three limits come from bash's posix mode:

- Exported functions whose names are not valid identifiers (for example `my-func`) are not available in that bash. Bash does not import them in posix mode. Shells you start from it do get them.
- If `POSIXLY_CORRECT`, or `SHELLOPTS` containing `posix`, is exported into freminal's environment, a bash you named explicitly starts in posix mode and does not load the integration script. It still reads the same startup files as it does without shell integration.
- If `POSIXLY_CORRECT` is exported into freminal's environment, your default (login) bash leaves posix mode and reads your login files. Without shell integration it would stay in posix mode and read only `ENV`.

## Where the scripts are kept

Freminal carries the scripts inside its program and writes them to a folder at every launch, replacing any file whose contents differ. Do not edit them; your changes are overwritten. Put your own customisations in your usual startup files instead.

| Platform      | Folder                                                      |
| ------------- | ----------------------------------------------------------- |
| Linux and BSD | `$XDG_CONFIG_HOME/freminal/shell-integration/`              |
| macOS         | `~/Library/Application Support/Freminal/shell-integration/` |
| Windows       | `%APPDATA%\Freminal\shell-integration\`                     |

On most Linux systems the first one is `~/.config/freminal/shell-integration/`.

If `FREMINAL_RESOURCES_DIR` is set, freminal uses the `shell-integration` folder inside it. On Linux and BSD it does the same when a directory in `XDG_DATA_DIRS` already contains `freminal/shell-integration/`. In both cases it uses the scripts there and never writes to that folder.

## Turn it off

Set `set_term_program` to `false` in your [config file](configuration.md):

```toml
[shell_integration]
set_term_program = false
```

This switches off the whole feature for panes opened afterwards. Freminal no longer sets `TERM_PROGRAM` or `TERM_PROGRAM_VERSION`, no longer loads the scripts, no longer writes them to disk, and the `sudo` wrapper goes with them. Command blocks and gutters then stay empty, because nothing sends the markers.

It also shows up in the Settings window, on the Shell Integration tab.

## Choose what runs

Three other settings in `[shell_integration]` are independent of each other:

```toml
[shell_integration]
sudo_preserve_terminfo = true
reset_input_modes_on_command_end = true
click_to_move_cursor = true
```

- `sudo_preserve_terminfo` controls the `sudo` wrapper below. It only has an effect while `set_term_program` is `true`, and applies to panes opened afterwards.
- `reset_input_modes_on_command_end` turns off the mouse, focus-reporting, kitty keyboard, `modifyOtherKeys`, in-band resize and application-escape modes a crashed program can leave on, as soon as the command ends, whether the shell reports its end or the next prompt starts. This is what stops stray characters appearing at the prompt after a program is killed. It acts on running panes immediately and works with any tool's OSC 133 markers that freminal is accepting.
- `click_to_move_cursor` controls [clicking to move the cursor](#click-to-move-the-cursor). It applies to panes that are already open.

To switch command blocks off without turning off the scripts, set `enabled = false` under `[command_blocks]`; `gutter = "off"` hides only the strip. Every option is listed on the [configuration reference](/docs/config/).

## Click to move the cursor

With freminal's integration in bash, zsh or fish, a plain left click on the line you are typing moves the cursor to the character you clicked. Click in the middle of a long command to fix a typo without holding down the arrow key.

- The click is a single left click with no modifier keys. Dragging, double and triple clicks, and a click that only clears a selection do nothing to your command line. A click made right after you focus the window is ignored too, so the click that brings freminal to the front does not move the cursor.
- It works on the line the cursor is on, including a long command that wraps onto several rows. A click before the start of your input moves to the start (in fish before 4.1, which reports the start of the input before the prompt text, a click in the prompt moves to the start of the input and the shell may beep), and a click past the end moves to the end. It does not move between separate lines of a multi-line command.
- Wide characters, such as CJK text or emoji, count as one character. A letter with a combining accent counts as one character, as does an emoji sequence in fish. In bash and in zsh, a ZWJ emoji sequence (a family emoji, for example) takes two keypresses to cross, so a click after one can land one character off.
- It does nothing while a program has turned on mouse reporting (a full-screen editor or `htop`), on the alternate screen, or while you are scrolled back in history.
- The scripts ask for it on every prompt. Other shells get it only if they ask for it themselves through OSC 133, as fish 4.1 and later do when freminal has not loaded its scripts into them. A shell that marks its prompts but does not ask is left alone, so a program that uses the arrow keys for something else, such as a history browser, is never sent keys it did not expect.

To turn it off, set `click_to_move_cursor` to `false` under `[shell_integration]`. The change applies to panes that are already open. It is also on the Shell Integration tab of the Settings window.

```toml
[shell_integration]
click_to_move_cursor = false
```

With freminal's integration, a click moves the cursor without triggering what your own arrow keys are bound to. In zsh or fish, for example, a click does not accept an autosuggestion the way pressing Right at the end of the line would. Freminal sends the shell a private pair of keys that the integration binds to plain "move one character" actions, and the shell's own line editor does the moving. A few limits apply:

- A shell that asks for clicks without freminal's integration gets ordinary Left and Right arrow keys, so there an arrow-key binding such as accepting a suggestion can run. Freminal sends one arrow press for each character it draws, which is only an approximation for a shell that moves over something other than a code point.
- zsh draws a combining mark (an accent that follows its letter) as `<0301>`-style markup unless you set `COMBINING_CHARS` (`setopt COMBINING_CHARS`). The line is then wider on screen than freminal's grid shows, so a click after such a character lands too far to the right.
- In bash, and in zsh with `COMBINING_CHARS`, a ZWJ emoji sequence takes two keypresses to cross where freminal counts one character, so a click after one can land one character off.
- If you remove freminal's key bindings after the integration has loaded (zsh puts them back at every prompt), a click types stray characters into your command line.
- fish older than 3.1 gets ordinary arrow keys.
- A zsh that does not load freminal's integration but inherits an exported `PROMPT` from a freminal zsh (rare) types stray characters on a click. bash does not have this problem.
- A click over a greyed autosuggestion moves the cursor to the end of your input. The suggestion is not accepted, and the shell may beep.

This differs from kitty in a few ways:

- kitty moves the cursor for every prompt that is marked; freminal only does for prompts that ask for it.
- kitty ignores the terminal bell for a second after a click. Freminal does not. It stops at the end of your input instead.
- The number of keys is worked out from where freminal last saw the cursor. If you click again before the shell has redrawn (over a slow ssh link, for example), the second click can land off by the distance the first one moved. kitty has the same limitation.
- A right-hand prompt (zsh's `RPROMPT`, for example) is not visible to freminal. A click in the gap between your input and the right prompt can send the cursor to the end of the input, and if the shell has nothing further to move to it may beep.

## Keep TERMINFO under sudo

`sudo` resets its environment, which drops `TERMINFO`, the variable that points programs at freminal's own terminfo entry. To prevent that, the bash, zsh and fish scripts define a `sudo` function that runs `sudo --preserve-env=TERMINFO` with your arguments. `sudo -e` and `sudo --edit` are passed through unchanged, because sudo refuses that option there. It is on by default.

If your sudoers policy forbids preserving the environment, `sudo` refuses to run. Set `sudo_preserve_terminfo = false` and open a new pane. The [terminfo page](terminfo.md#keep-terminfo-under-sudo) covers the rest, including installing the entry system-wide.

## Get notified when a command finishes

Notifications are off until you turn them on:

```toml
[notifications]
enabled = true
on_command_finished = true
command_finished_threshold_secs = 10.0
```

A command that takes at least the threshold produces a notification when it ends. By default it appears as a desktop notification if freminal is in the background and as an in-app toast if it is focused (`routing_command_finished`). A command that fails is routed by `routing_error`, which defaults to both. Commands that were never run, such as pressing Ctrl+C at an empty prompt, never notify. The options, the message template and the routing choices are on the [configuration reference](/docs/config/).

## Detect freminal in your own scripts

Panes set `TERM_PROGRAM` to `freminal` while `set_term_program` is on:

```sh
if [ "${TERM_PROGRAM:-}" = "freminal" ]; then
    echo "running inside freminal"
fi
```

In fish:

```fish
if test "$TERM_PROGRAM" = "freminal"
    echo "running inside freminal"
end
```

## Load the scripts by hand

Use this only for a shell that freminal started without the scripts, for example one inside a pane whose command is a wrapper script. The zsh and fish scripts do nothing unless `TERM_PROGRAM` is `freminal`. The bash script installs nothing unless `TERM_PROGRAM` is `freminal`, but it still reads your startup files first, as bash would.

For zsh, add this to `~/.zshrc`, using the folder from [Where the scripts are kept](#where-the-scripts-are-kept) (the examples assume `~/.config`):

```zsh
source ~/.config/freminal/shell-integration/zsh/freminal-integration
```

For fish, add this to `~/.config/fish/config.fish`:

```fish
source ~/.config/freminal/shell-integration/fish/vendor_conf.d/freminal.fish
```

Do not source the bash script from `~/.bashrc` or `~/.bash_profile`. When freminal starts bash, a startup file that sources the script returns at once. Anywhere else, the script re-reads your startup files, so they are read a second time (it does not loop). Bash is supported only through freminal's own loading.

## Reset Terminal and your prompt

The Reset Terminal action (`Ctrl+Shift+Delete` by default, or the Edit menu) clears the screen and the scrollback and puts the pane back to its power-on state.

With shell integration, either freminal's own or another prompt that sends OSC 133 markers, a reset at an open prompt keeps the prompt. Once everything is cleared, freminal puts the prompt, whatever you had typed after it, and everything the shell had drawn below it (the rest of a multi-line command, a list of completions) back at the top of the screen with the cursor where it was, so you can carry on editing the line. Nothing is sent to the shell, and a reset from a program (`ESC c`) is not affected.

Without shell integration, the screen is left blank and the prompt comes back when you press Enter. While a command is running, the screen is left blank too, and the prompt comes back when the command finishes.

In a pane that is held open after its program exited, Reset Terminal does nothing. Once freminal has noticed the program exited, a toast says so (one at a time per pane); `routing_held_pane_reset` in the `[notifications]` section turns that toast off. A reset before that is ignored without a toast. Usually that is only an instant, but it lasts longer when much of the program's output is still being drawn.

The prompt is also left out when it has scrolled off the screen, when the screen's width changed, on the alternate screen (a full-screen program such as an editor), when a scroll region or left and right margins are set, when the cursor is above the prompt, or when output is being held back, for example during a file transfer.

The modes the shell had set stay reset until its next prompt. For example, a paste is not bracketed until the shell draws its next prompt.

When freminal's own prompt is put back, the pane stays tied to freminal's integration, as it was before the reset. When no freminal prompt is put back, for any of the reasons above, the reset makes the pane forget it, as described under [Troubleshooting](#troubleshooting).

## Troubleshooting

Gutters and blocks do not appear:

1. In the pane, run `echo $TERM_PROGRAM`. It should print `freminal`. If it is empty, `set_term_program` is off, or the pane was started by something other than freminal.
2. Run `echo $0` or `ps -p $$`. Only bash, zsh and fish are supported.
3. In bash or zsh, run `echo $__FREMINAL_SHELL_INTEGRATION_LOADED`. It prints `1` once the script has run. In fish, run `echo $__freminal_shell_integration_loaded`.
4. Check `[command_blocks]` is not disabled and `gutter` is not `"off"`.
5. The scripts load automatically only in a shell freminal itself starts. A pane that runs a command instead of a shell loads none, and neither does a shell you start from inside one. Open a new pane with a shell, or [load the scripts by hand](#load-the-scripts-by-hand) in the shell you are using. In a shell freminal did not load its scripts into, the prompt markers the shell or another tool sends natively (fish 4, for example) give you command blocks only while that pane has not seen freminal's integration. Once it has, the pane ignores native markers, even from a nested shell without freminal's scripts, until the pane is fully reset: a program sending RIS, or the Reset Terminal action when no freminal prompt is put back (see [Reset Terminal and your prompt](#reset-terminal-and-your-prompt)).

Other points:

- **Two tools mark the same prompt.** Once a pane has seen freminal's own scripts, freminal ignores other tools' OSC 133 markers (Starship, fish's built-in ones, kitty's) in that pane, so they cannot create duplicate blocks. This holds even in a nested shell that does not run freminal's scripts, until the pane is fully reset (see above). In a pane that has never seen freminal's scripts, those tools' markers drive command blocks instead. Reporting your directory twice (OSC 7) is harmless.
- **`~/.bashrc` is not read.** Your default shell is a login bash, which reads `~/.bash_profile` (or `~/.bash_login`, or `~/.profile`) and not `~/.bashrc`, just as it does without shell integration. Source `~/.bashrc` from `~/.bash_profile`, as shown in [How it is turned on](#how-it-is-turned-on).
- **zsh has no integration, with no message.** Check whether `/etc/zshenv` or `/etc/zsh/zshenv` sets `ZDOTDIR`; see [How it is turned on](#how-it-is-turned-on). A conditional default has workarounds there, and an unconditional assignment has to be changed or removed.
- **`sudo` refuses to run.** Turn off `sudo_preserve_terminfo`, as above.
- **Changes have no effect.** Settings that change how a pane is started apply to new panes only.

## Related pages

- [Configuration](configuration.md): where the config file lives and how settings are loaded.
- [Terminfo](terminfo.md): `TERM`, the terminfo entry and `sudo`.
- [Recording](recording.md): capture a session if you need to see the markers themselves.
- The scripts themselves are in the [shell-integration folder on GitHub](https://github.com/fredsystems/freminal/tree/main/shell-integration).
