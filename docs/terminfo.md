---
title: Terminfo and TERM
description: How freminal advertises itself with TERM=xterm-freminal, where programs find the entry, and how to install it on remote hosts or switch to another TERM.
order: 50
---

Programs decide what a terminal can do by reading its terminfo entry, named by the `TERM` environment variable. Freminal ships its own entry, `xterm-freminal`, so programs such as `vim`, `tmux` and `ncurses` tools see what freminal really supports: curly and coloured underlines, synchronized output, true colour and more.

## What TERM freminal sets

Every program freminal starts gets `TERM=xterm-freminal`. The `xterm-` prefix keeps programs that look for `xterm*` working.

On Windows the default is `xterm-256color` instead, because there is no terminfo database to install into. Freminal does not set up a terminfo directory on Windows.

You can check what a pane uses:

```bash
echo $TERM
```

## Why it works with nothing installed

Freminal carries a copy of the entry and makes it available to every pane:

- On Linux and BSD, freminal unpacks the entry into a temporary directory for each pane and sets `TERMINFO` to it. The directory goes away with the pane.
- In the macOS app, the entry is part of the app bundle, and `TERMINFO` points there. A bare `freminal` binary run outside an app bundle unpacks the entry per pane, as on Linux.

The system terminfo database stays reachable, so a pane that uses another `TERM`, such as `xterm-256color`, still finds its entry normally.

If you export your own `TERMINFO` (a private database for a custom terminal), freminal keeps it reachable by moving it to the front of the pane's `TERMINFO_DIRS`. Because it is searched after `~/.terminfo`, an entry of the same name in `~/.terminfo` wins over the one in your `TERMINFO`.

Freminal also sets `FREMINAL_TERMINFO` in each pane. It is internal: do not set it or rely on it.

## Install the entry system-wide

The per-pane copy is only seen by programs that inherit the pane's environment. Programs that do not, such as a `tmux` server that outlives the pane, another user's session, or `sudo` when the [shell integration](shell-integration.md#keep-terminfo-under-sudo) wrapper that keeps `TERMINFO` is off, need the entry installed system-wide. These packages do it for you:

- The `.deb` and `.rpm` packages install it under `/usr/share/terminfo`.
- The Nix package installs it under its `share/terminfo`, so a profile or system that contains freminal also resolves `TERM=xterm-freminal`.
- The macOS app carries it inside the bundle.

The AppImage does not install it; it relies on the per-pane copy.

### On NixOS

To put only the entry on a machine, for example a server you log into from freminal, enable the NixOS module option:

```nix
{
  imports = [ freminal.nixosModules.default ];

  programs.freminal.terminfo.enable = true;
}
```

The flake also exposes the entry alone as `packages.<system>.terminfo`, which is what the module installs by default.

### From the source file

Every release attaches the entry's source as `freminal.ti`, matching that version. You can [download `freminal.ti` from the latest release](https://github.com/fredsystems/freminal/releases/latest/download/freminal.ti), or use the copy on the main branch:

```bash
curl -fsSL https://raw.githubusercontent.com/fredsystems/freminal/main/res/freminal.ti | tic -x -o ~/.terminfo -
```

That installs it for your account only. For the whole machine:

```bash
curl -fsSL https://raw.githubusercontent.com/fredsystems/freminal/main/res/freminal.ti | sudo env -u TERMINFO tic -x -
```

Name the destination on the machine you are in. Inside a freminal pane `TERMINFO` points at the pane's own copy, and `tic` writes there first, so a bare `tic -x -` would install into a temporary directory that disappears. The `-o ~/.terminfo` and the `env -u TERMINFO` avoid that.

## Install the entry on a remote host

A host that does not have the entry, such as a server you reach over `ssh`, fails with a message like this:

```text
'xterm-freminal': unknown terminal type.
```

Programs may also complain that the terminal is unknown, or fall back to a dumb terminal. Install the entry on that host.

From inside a freminal pane on Linux, macOS or BSD, copy the entry from the pane itself:

```bash
infocmp -x xterm-freminal | ssh YOUR-SERVER -- tic -x -
```

From anywhere, including Windows, send the source file instead. `curl` runs on your machine and `tic` on the server:

```bash
curl -fsSL https://raw.githubusercontent.com/fredsystems/freminal/main/res/freminal.ti | ssh YOUR-SERVER -- tic -x -
```

`ssh` does not forward `TERMINFO`, so the server's `tic` installs into the account's own `~/.terminfo`, which needs no privileges. Do this once per host and account.

## Use a different TERM instead

If you would rather install nothing, tell freminal to advertise a `TERM` that every host already knows. Set it in `config.toml` (see [configuration](configuration.md) for where the file lives):

```toml
[shell]
term = "xterm-256color"
```

This applies to new panes. You lose the extra capabilities that only the freminal entry declares, but nothing needs installing on remote hosts.

A `[shell] term` value is rejected, with a warning in the log, if it is empty, longer than 128 bytes, or contains whitespace, control characters or `/`. Freminal then uses the default. It does not check that an entry of that name exists, so a typo gives you the "unknown terminal type" message above.

A `TERM` in the `env` table of a layout's pane or of a [preset](configuration.md#presets) overrides the setting for that pane (an empty value is ignored; on Windows the key matches in any case). It is used exactly as written, without the checks above:

```toml
env = { TERM = "xterm-256color" }
```

The order is: the pane's `env`, then its preset's `env`, then `[shell] term`, then the default. See [layouts](layouts.md) for the `env` table, and the [config reference](/docs/config/) for every option.

## Keep TERMINFO under sudo

`sudo` resets its environment, so a program run under `sudo` loses the pane's copy and can only find a system-wide one. To avoid this, freminal's [shell integration](shell-integration.md) for bash, zsh and fish wraps `sudo` so it keeps `TERMINFO`: it runs `sudo --preserve-env=TERMINFO ...`. An edit (`sudo -e` or `sudo --edit`) is left alone. This is on by default.

Because the wrapper keeps `TERMINFO`, a plain `sudo tic -x -` writes to the pane's directory. Use `sudo env -u TERMINFO tic -x -` for a system-wide install, as above.

If your sudoers policy forbids preserving the environment, `sudo` refuses the command. Turn the wrapper off:

```toml
[shell_integration]
sudo_preserve_terminfo = false
```

It applies to new panes, needs `set_term_program` (the default), and is also in the Shell Integration tab of the Settings window.

## When the pane's copy is not enough

The pane's terminfo directory is private to your user. Anything that runs as someone else or in another environment cannot read it: `sudo -u otheruser`, `su`, `doas`, and containers (`docker exec -it` passes `TERM` but not the entry). Those need a system-wide copy, as above, or `[shell] term = "xterm-256color"`.
