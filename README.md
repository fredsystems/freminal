# Freminal

> A modern, GPU-accelerated terminal emulator built for speed, correctness, and the way people actually work in a terminal.

[![CI](https://github.com/fredsystems/freminal/actions/workflows/ci.yml/badge.svg?event=merge_group)](https://github.com/fredsystems/freminal/actions/workflows/ci.yml?query=event%3Amerge_group)
![License](https://img.shields.io/badge/license-MIT-blue)
[![Discord](https://img.shields.io/badge/discord-join-5865F2?logo=discord&logoColor=white)](https://discord.freminal.com)

---

## Why Freminal?

- **It is fast.** Every character you see is drawn on the GPU. The terminal and the renderer never wait on each other, so scrolling, resizing, and heavy output stay smooth even under load.

- **It gets the details right.** Vim, tmux, htop, fzf, yazi, nvim — the programs that tend to expose terminal bugs just work. Compatibility isn't a marketing claim here; it's enforced by an integration test suite that fails the build if behavior drifts.

- **It has a real multiplexer built in.** Split panes, navigate with the keyboard, resize, zoom, tabs, and multiple windows. You don't need tmux to work the way tmux users work.

- **It remembers your workspace.** Define a project's entire layout — which panes, which commands, which directories, which environment variables — in a single file. Load it and your whole session appears ready to go. Save your current session out to a layout file with a keystroke.

- **It looks good out of the box.** Twenty-seven hand-tuned themes — Catppuccin, Dracula, Nord, Solarized, Gruvbox, Tokyo Night, Kanagawa, Rose Pine, and more — previewed live as you pick them. Ligature support for programming fonts. Color emoji. Adjustable window transparency.

- **It records everything.** Start a session with one flag and every keystroke, every byte of output, every pane, every window is captured to a single file for replay, debugging, or post-mortems. Great for bug reports, teaching, and figuring out what on earth that script did last Tuesday.

- **It respects its own foundation.** Every release starts with a correctness-and-polish gate before new features ship, and that discipline never lets up — it's why the workflow features below (command blocks, notifications, paste guard) landed on top of a foundation that had already been audited end to end. When Freminal says a feature works, it works.

---

## Features at a glance

**Look and feel**
Ligature-aware programming fonts, color emoji, 27 built-in themes with a live-preview picker, adjustable background opacity, cursor styles with blink, and smooth GPU rendering on every platform.

**Terminal compatibility**
Full modern escape sequence support — true-color, mouse tracking, bracketed paste, focus reporting, Kitty keyboard protocol, alternate screens, scroll regions, left/right margins, blinking text, OSC 8 hyperlinks, shell-integration command blocks with exit-status tracking, desktop notifications (OSC 9 / 777 / 99), and even VT52 for the retro crowd.

**Inline images**
iTerm2 and Kitty graphics protocols plus Sixel. Tools like `yazi`, `timg`, and image-aware shells display images directly in the terminal.

**Search**
Live search across the visible buffer and scrollback with next/previous navigation, case sensitivity toggle, and configurable keybindings.

**Tabs, panes, and windows**
Split any direction, navigate with the keyboard, resize, zoom, close, reorder, and spawn additional windows. Every shortcut is rebindable.

**Saved layouts**
Reusable TOML-defined workspaces with per-pane working directory, startup command, shell override, and environment variables. Variable substitution for cross-project templates. Auto-save on exit, auto-restore on launch.

Layout files run their `command`, `shell` and `env` entries without confirmation, so treat them like shell scripts and only load ones you trust; see [Documents/LAYOUT_FORMAT.md](Documents/LAYOUT_FORMAT.md#security-layouts-are-trusted-input).

**Session recording**
Capture an entire multi-window, multi-pane session — output, input, and topology changes — into a single time-indexed file. Replay externally with the included decoder.

**Configuration**
One `config.toml` file, layered sensibly: system → user → environment → CLI flag. Every setting is also reachable from an in-app settings window that persists your changes. Platform-appropriate defaults — `Cmd` on macOS, `Ctrl` on Linux and Windows.

**Packaging**
Nix flake (with home-manager module), Debian and Ubuntu packages for amd64 and arm64, a Windows executable, and a macOS app bundle for Apple silicon.

---

## Installation

### Nix flake

```bash
# Run directly
nix run github:fredsystems/freminal#freminal

# Or install into your profile
nix profile install github:fredsystems/freminal#freminal
```

### Nix home-manager

```nix
{
  inputs.freminal.url = "github:fredsystems/freminal";

  outputs = { nixpkgs, home-manager, freminal, ... }: {
    homeConfigurations."user" = home-manager.lib.homeManagerConfiguration {
      pkgs = nixpkgs.legacyPackages.x86_64-linux;
      modules = [
        freminal.homeManagerModules.default
        {
          programs.freminal = {
            enable = true;
            settings = {
              font.family = "JetBrainsMono Nerd Font";
              font.size  = 14.0;
              theme.dark_name = "catppuccin-mocha";
            };
          };
        }
      ];
    };
  };
}
```

### Debian / Ubuntu

Grab the `.deb` from the [latest release](https://github.com/fredsystems/freminal/releases):

```bash
sudo dpkg -i freminal-<version>-linux-amd64.deb
```

ARM64 `.deb` packages are also available.

### Other Linux

Each release also has `.rpm` packages, an `.AppImage` and a bare binary, for
both amd64 and arm64: `freminal-<version>-linux-{amd64,arm64}.rpm`,
`freminal-<version>-linux-{amd64,arm64}.AppImage` and
`freminal-<version>-linux-{amd64,arm64}`.

### Windows

Download `freminal-<version>-windows-amd64.exe` from the [latest release](https://github.com/fredsystems/freminal/releases).

### macOS

Download `freminal-<version>-macos-arm64.app.zip` from the [latest release](https://github.com/fredsystems/freminal/releases).
A bare binary, `freminal-<version>-macos-arm64`, is attached too.

Every release also carries `freminal.ti` (the terminfo source) and `SHA256SUMS`.

### From source

```bash
cargo install --git https://github.com/fredsystems/freminal.git freminal
```

---

## Configuration

Copy [`config_example.toml`](./config_example.toml) to your platform's config directory:

| Platform | Path                                                 |
| -------- | ---------------------------------------------------- |
| Linux    | `$XDG_CONFIG_HOME/freminal/config.toml`              |
| macOS    | `~/Library/Application Support/Freminal/config.toml` |
| Windows  | `%APPDATA%\Freminal\config.toml`                     |

On Linux `$XDG_CONFIG_HOME` is usually `~/.config`.

All settings are optional and can also be edited in the Settings window from the menu bar. Layouts live in `~/.config/freminal/layouts/` (or your platform's equivalent) — see the example file for annotated samples.

---

## Terminfo

Freminal sets `TERM=xterm-freminal` for the programs it runs, so they get its real capabilities (curly and coloured underlines, synchronized output, true colour and more) from terminfo. The `xterm-` prefix keeps programs that look for `xterm*` working. On Windows the default stays `xterm-256color`.

Freminal embeds the entry and makes it available to every pane, so it works locally with nothing installed. A host that does not have it, such as a server you `ssh` into, fails with a message like this:

```text
'xterm-freminal': unknown terminal type.
```

Programs may also complain that the terminal is unknown or fall back to a dumb terminal. Install the entry on that host with whichever of these suits you.

From inside a Freminal pane on Linux, macOS or BSD (Freminal provides the entry there; on Windows it does not, so use the source-file command below):

```bash
infocmp -x xterm-freminal | ssh YOUR-SERVER -- tic -x -
```

From anywhere, without Freminal, using the source file (`curl` runs on this machine, `tic` on the server):

```bash
curl -fsSL https://raw.githubusercontent.com/fredsystems/freminal/main/res/freminal.ti | ssh YOUR-SERVER -- tic -x -
```

On this machine, name where the entry goes. Inside a Freminal pane `TERMINFO` points at the pane's own copy, and `tic` writes to `$TERMINFO` first, so a bare `tic -x -` would install into that temporary (or app-bundle) directory instead of anywhere lasting. For your account only:

```bash
curl -fsSL https://raw.githubusercontent.com/fredsystems/freminal/main/res/freminal.ti | tic -x -o ~/.terminfo -
```

System-wide:

```bash
curl -fsSL https://raw.githubusercontent.com/fredsystems/freminal/main/res/freminal.ti | sudo env -u TERMINFO tic -x -
```

The `env -u TERMINFO` matters because Freminal's `sudo` wrapper (below) keeps `TERMINFO` for the command it runs, which would send `tic` back to the pane's directory. `ssh` does not forward `TERMINFO`, so the `ssh YOUR-SERVER -- tic -x -` forms need nothing extra.

Every release also attaches the file as `freminal.ti`, matching that version: `https://github.com/fredsystems/freminal/releases/download/<tag>/freminal.ti`.

Outside Freminal, `tic -x` run without root installs the entry to `~/.terminfo`, which needs no privileges; inside a pane it does not (see above), hence `-o ~/.terminfo`. Inside a Freminal pane the pane's own copy is searched first, so it never goes stale after an upgrade; other terminals and `ssh` sessions on that account use the `~/.terminfo` copy.

A `TERMINFO` you export yourself (a private database for a custom `TERM`) stays reachable: Freminal moves it to the front of the pane's `TERMINFO_DIRS`, ahead of any `TERMINFO_DIRS` you set, and the system database stays reachable too. Because it moves into `TERMINFO_DIRS`, it is searched after `~/.terminfo`, so an entry of the same name in `~/.terminfo` shadows the one in your `TERMINFO`.

Freminal also sets `FREMINAL_TERMINFO` to the pane's directory. It is internal and not a setting: it lets a Freminal started inside a pane recognise the `TERMINFO` it inherited as its parent pane's, so nested panes do not chain every ancestor's directory into `TERMINFO_DIRS`. Do not set or rely on it.

Packages that carry the entry system-wide, which also covers `sudo` and tmux servers that outlive a pane:

- The `.deb` and `.rpm` packages install it under `/usr/share/terminfo`.
- Nix: `packages.<system>.terminfo` provides only `share/terminfo`, for servers that do not need Freminal itself. On NixOS, import `freminal.nixosModules.default` and set `programs.freminal.terminfo.enable = true;`.

`sudo` resets its environment, so a program run under `sudo` loses the pane's copy and only finds one of those system-wide copies. To avoid that, Freminal's bash, zsh and fish integrations wrap `sudo` so it keeps `TERMINFO` (`sudo --preserve-env=TERMINFO ...`; `sudo -e` / `--edit` is left alone). This is on by default. A sudoers policy that forbids preserving the environment makes `sudo` refuse the command; if yours does, turn it off:

```toml
[shell_integration]
sudo_preserve_terminfo = false
```

It applies to new panes, needs `set_term_program` (the default), and is also in the Settings modal's Shell Integration tab.

If you would rather not install anything, tell Freminal to use a `TERM` that every host knows by setting this in `config.toml` (see [Configuration](#configuration)):

```toml
[shell]
term = "xterm-256color"
```

It applies to new panes. A `TERM` set in a layout's or pane's `env` table overrides it for that pane (an empty value is ignored; on Windows the key `TERM` matches in any case). The order is: the pane's `env` `TERM`, then `[shell] term`, then the default.

The pane's terminfo directory is a temporary directory private to your user (mode 0700), so anything that runs as someone else, or in another environment, cannot read it (the macOS app-bundle copy is readable, but these tools generally do not carry `TERMINFO` over either): `sudo -u otheruser`, `su`, `doas`, and containers (`docker exec -it` passes `TERM` but not the entry). Those need a system-wide copy (above) or `[shell] term = "xterm-256color"`, the same as `ssh`.

---

## Command line

```text
freminal [OPTIONS] [COMMAND]...
```

| Flag / Argument               | Description                                                             |
| ----------------------------- | ----------------------------------------------------------------------- |
| `[COMMAND]...`                | Program to run in the first pane instead of the default shell           |
| `-e <COMMAND>...`             | Same as `[COMMAND]...`; everything after `-e` is the command            |
| `--working-directory <DIR>`   | Directory the first tab starts in                                       |
| `--layout <NAME>`             | Layout to load on startup; trailing arguments are its `$1`, `$2`        |
| `--app-id <ID>`               | Window app id / WM_CLASS of every terminal window (default: `freminal`) |
| `--hold`                      | Keep the first pane open after its program exits; any key closes it     |
| `--shell <PATH>`              | Shell to run (overrides config file and default shell)                  |
| `--config <PATH>`             | Path to a TOML config file (overrides default config search)            |
| `--recording-path <PATH>`     | Path to write a session recording                                       |
| `--write-logs-to-file[=BOOL]` | Write logs to a file in the current directory (default: false)          |
| `--show-all-debug`            | Show all debug output                                                   |
| `-h, --help`                  | Print help                                                              |
| `-V, --version`               | Print version                                                           |

Examples:

```bash
freminal                              # launch default shell
freminal yazi                         # launch yazi; exit when it exits
freminal -- nvim -u NONE file.txt     # launch nvim with arguments
freminal -e nvim -u NONE file.txt     # same, in the form launchers use
freminal --shell /bin/zsh             # override shell
freminal --layout dev ~/proj          # load the "dev" layout; ~/proj is its $1
freminal --app-id btop -e btop        # window class "btop" for compositor rules
freminal --hold -e make test          # keep the output on screen after make exits
freminal --recording-path ~/rec.frec  # record this session to disk
```

`-e` is the form application launchers, `$TERMINAL` and `x-terminal-emulator`
callers use to open `Terminal=true` desktop entries (btop, yazi, nvim, ...). The
desktop entry also declares `X-TerminalArgExec=-e`,
`X-TerminalArgDir=--working-directory`, `X-TerminalArgAppId=--app-id` and
`X-TerminalArgHold=--hold`, so launchers that follow the
[xdg-terminal-exec](https://github.com/Vladimir-csp/xdg-terminal-exec) spec
know how to pass a command, a start directory, a window app id and a request to
keep the terminal open to Freminal.

`--app-id` sets the Wayland `app_id` and the X11 `WM_CLASS` of every terminal
window Freminal opens (the Settings window keeps its own id). Compositor window
rules and taskbar grouping can then treat each TUI application, such as btop,
as its own application. It has no effect on macOS or Windows.

`--hold` keeps the first pane open after its program exits: the pane keeps its
final output and shows a dim `[process exited with status N]` line (or the
signal that ended the program, such as `SIGTERM`). Any key or paste then closes
the pane; Freminal's own shortcuts (copy, scroll, search, new tab, ...) keep
working while it is held. No shell is started in its place. It applies to the
first pane only, so new tabs, splits and new windows close when their program
exits.

A command runs only in the first pane. New tabs, splits and new windows open
your shell (honouring `--shell` and the config) rather than running the command
again. A command also skips a configured `[startup] layout` and the restored
last session, so `freminal -e btop` opens btop alone. With `--layout`, the
trailing arguments are not a command: they are the layout's `$1`, `$2` (see
[the layout format](Documents/LAYOUT_FORMAT.md)), every pane runs its own shell
or `command`, and `-e` cannot be combined with `--layout`.

Without `--working-directory`, a command starts in the directory Freminal was
launched from (`cd ~/proj && freminal nvim notes.md` opens `~/proj/notes.md`),
and a plain shell starts in your home directory.

---

## Roadmap

What each release changed is in [CHANGELOG.md](CHANGELOG.md).

Freminal is under active development with a public, versioned roadmap. Every version below has a written plan; far-out versions are captured as design-intent stubs and only get a full subtask breakdown once their turn comes.

| Version | Theme                           | Status      | Highlights                                                                                                                                                                                                                             |
| ------- | ------------------------------- | ----------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| v0.8.0  | Correctness & Polish            | Complete    | Full code-correctness and hygiene sweep plus a UX completeness pass — every rough edge closed before new features.                                                                                                                     |
| v0.9.0  | Modern Workflow Terminal        | Complete    | OSC 133 command blocks, broadcast input to panes, workspace-scoped environments, notifications, smart paste guard.                                                                                                                     |
| v0.10.0 | Beautification & Fonts          | Complete    | Bundled CaskaydiaCove Nerd Font (ligatures + powerline glyphs) and a theme-consistent UI chrome pass.                                                                                                                                  |
| v0.11.0 | Kitty: Notifications & Graphics | Complete    | Kitty desktop notifications (OSC 99), kitty graphics protocol completion, kitty keyboard protocol compliance.                                                                                                                          |
| v0.12.0 | Scrollback Memory & Performance | Complete    | Compact + LZ4-compressed scrollback, damage-tracked rendering, O(evicted) eviction, coalesced resize reflow.                                                                                                                           |
| v0.13.x | Kitty: Full Protocol Compliance | In progress | 1:1 compliance with every stable kitty protocol: conformance fixes to graphics, keyboard, notifications and pointer shapes; multiple cursors, text sizing, file transfer, clipboard, colour control, unscroll, DECCARA, drag and drop. |
| v0.14.0 | Power-User Toolkit              | Stub        | Named profiles, live theme editor, scrollback regex search, hint/quick-select mode, command palette.                                                                                                                                   |
| v0.15.0 | Remote                          | Stub        | SSH integration with remote multiplexing.                                                                                                                                                                                              |
| v0.16.0 | Reach & Credibility             | Stub        | CJK / IME input, accessibility hooks, opt-in crash reporting, config import from other terminals.                                                                                                                                      |
| v0.17.0 | Status Bar                      | Stub        | Powerline-capable status bar with built-in and shell-out segments.                                                                                                                                                                     |
| v0.18.0 | AI Assist — Advisory            | Stub        | Opt-in, read-only AI command assistance.                                                                                                                                                                                               |
| v0.19.0 | AI Assist — Generative          | Stub        | Opt-in AI-assisted command generation and execution.                                                                                                                                                                                   |
| v0.20.0 | Event Hook API                  | Stub        | Lua-based event hook API for scripting and third-party integrations.                                                                                                                                                                   |

For the full task list, dependencies, and design rationale, see [`Documents/MASTER_PLAN.md`](./Documents/MASTER_PLAN.md).

**Where things stand today.** The correctness-first foundation (v0.8.0) is done, and it bought real leverage: the modern-workflow feature set — command blocks, notifications, broadcast panes, paste guard (v0.9.0), the bundled-font and UI beautification pass (v0.10.0), and the first tranche of full kitty protocol coverage — desktop notifications, graphics-protocol completion, and keyboard-protocol compliance (v0.11.0) — are all built and merged, followed by a performance and memory release (v0.12.0): compact, LZ4-compressed scrollback at a 10k-line default, damage-tracked rendering, constant-time scrollback eviction, and responsive drag resizing. Next up is full kitty protocol compliance (v0.13.x): an audit found deviations in every kitty protocol freminal already claimed, so the version fixes those and adds every remaining stable kitty protocol, starting with an inactive-pane cursor improvement and shared parser foundations. Everything past that is durable design intent, not yet decomposed into implementation work.

---

## Community

Join the [Freminal Discord](https://discord.freminal.com) to ask questions, share
setups, and follow releases, nightly builds, issues, and pull requests as they
happen.

---

## Contributing

Contributions, bug reports, and feedback are welcome. The project operates under a strict set of rules described in [`agents.md`](./agents.md). Read that before opening a PR.

The Nix dev shell is the recommended setup — it provides the Rust toolchain and everything you need to build and test:

```bash
git clone https://github.com/fredsystems/freminal.git
cd freminal
direnv allow   # or: nix develop
```

Every PR must pass the full verification suite:

```bash
cargo xtask test
cargo clippy --all-targets --all-features -- -D warnings
cargo-machete
```

Pre-commit hooks run these automatically. `--no-verify` is forbidden.

---

## License

Licensed under the [MIT License](LICENSE).

Freminal vendors and bundles third-party code, fonts, and assets whose
licenses require attribution. See [ATTRIBUTIONS.md](ATTRIBUTIONS.md) for the
full list.

---

© 2024–2026 Fred Clausen — MIT License.
