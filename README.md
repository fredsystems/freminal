# Freminal

> A modern, GPU-accelerated terminal emulator built for speed, correctness, and the way people actually work in a terminal.

[![CI](https://github.com/fredsystems/freminal/actions/workflows/ci.yml/badge.svg?event=merge_group)](https://github.com/fredsystems/freminal/actions/workflows/ci.yml?query=event%3Amerge_group)
![License](https://img.shields.io/badge/license-MIT-blue)
[![Discord](https://img.shields.io/badge/discord-join-5865F2?logo=discord&logoColor=white)](https://discord.freminal.com)
[![Website](https://img.shields.io/badge/website-freminal.com-informational)](https://freminal.com)

Documentation, downloads and the full configuration and escape-sequence references are at **[freminal.com](https://freminal.com)**.

---

## Why Freminal?

- **It is fast.** Every character you see is drawn on the GPU. The terminal and the renderer never wait on each other, so scrolling, resizing, and heavy output stay smooth even under load.

- **It gets the details right.** Vim, tmux, htop, fzf, yazi, nvim — the programs that tend to expose terminal bugs just work. Compatibility isn't a marketing claim here; it's enforced by an integration test suite that fails the build if behavior drifts.

- **It has a real multiplexer built in.** Split panes, navigate with the keyboard, resize, zoom, tabs, and multiple windows. You don't need tmux to work the way tmux users work.

- **It remembers your workspace.** Define a project's entire layout — which panes, which commands, which directories, which environment variables — in a single file. Load it and your whole session appears ready to go. Save your current session out to a layout file with a keystroke.

- **It looks good out of the box.** Twenty-seven hand-tuned themes — Catppuccin, Dracula, Nord, Solarized, Gruvbox, Tokyo Night, Kanagawa, Rose Pine, and more — previewed live as you pick them. Ligature support for programming fonts. Color emoji. Adjustable window transparency.

- **It records everything.** Start a session with one flag and every keystroke, every byte of output, every pane, every window is captured to a single file for replay, debugging, or post-mortems. Great for bug reports, teaching, and figuring out what on earth that script did last Tuesday.

- **It respects its own foundation.** Every release starts with a correctness-and-polish gate before new features ship, and that discipline never lets up — it's why the workflow features (command blocks, notifications, paste guard) landed on top of a foundation that had already been audited end to end. When Freminal says a feature works, it works.

---

## Features at a glance

- **Look and feel:** ligature-aware programming fonts, color emoji, 27 built-in themes with a live-preview picker, background opacity, and GPU rendering on every platform.
- **Compatibility:** true colour, mouse tracking, bracketed paste, focus reporting, the kitty keyboard protocol, OSC 8 hyperlinks, OSC 133 command blocks, desktop notifications (OSC 9 / 777 / 99), and VT52.
- **Inline images:** the iTerm2 and kitty graphics protocols, and Sixel.
- **Tabs, panes and windows:** split, navigate, resize, zoom and reorder, with every shortcut rebindable.
- **Saved layouts:** TOML workspaces with per-pane directory, command, shell and environment.
- **Session recording:** capture a whole multi-window session to one time-indexed file.
- **Search:** across the screen and scrollback.

---

## Installation

```bash
# Nix
nix run github:fredsystems/freminal#freminal

# From source
cargo install --git https://github.com/fredsystems/freminal.git freminal
```

Debian and Ubuntu `.deb`, `.rpm`, AppImage, Windows and macOS builds are on the [download page](https://freminal.com/download/) and the [releases page](https://github.com/fredsystems/freminal/releases). See [Installation](https://freminal.com/docs/install/) for the home-manager and NixOS modules and every package.

---

## Documentation

- [Installation](https://freminal.com/docs/install/)
- [Configuration](https://freminal.com/docs/configuration/) and the [configuration reference](https://freminal.com/docs/config/)
- [Command line](https://freminal.com/docs/cli/)
- [Keybindings](https://freminal.com/docs/keybindings/) and [themes](https://freminal.com/docs/themes/)
- [Layouts](https://freminal.com/docs/layouts/), [shell integration](https://freminal.com/docs/shell-integration/) and [recording](https://freminal.com/docs/recording/)
- [Terminfo](https://freminal.com/docs/terminfo/), including installing the entry on remote hosts
- [Escape-sequence reference](https://freminal.com/docs/vt/) and [kitty protocol support](https://freminal.com/docs/kitty-protocols/)
- [Changelog](https://freminal.com/changelog/)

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

Nix may ask whether to use the `freminal.cachix.org` binary cache, or warn that it ignores it. The dev shell does not need it, so either answer works.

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
