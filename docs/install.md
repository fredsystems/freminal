---
title: Installing freminal
description: Install freminal from Nix, a .deb or .rpm package, an AppImage, a standalone binary, the macOS app or the Windows executable, or build it from source.
order: 10
---

Freminal runs on Linux, macOS and Windows. Pick the route below that fits your system, then start `freminal` and see [configuration](configuration.md) to make it yours.

Prebuilt downloads come from the [releases page](https://github.com/fredsystems/freminal/releases). Stable releases are tagged `vX.Y.Z`. Each night that `main` has new commits, a pre-release named `Nightly …` is published there too; see [Nightly builds](#nightly-builds).

## Which download do I want?

These are the files to choose from on each release. Replace `VERSION` with the release number, without the leading `v`.

| System                    | File                                       |
| ------------------------- | ------------------------------------------ |
| Debian, Ubuntu (x86_64)   | `freminal-VERSION-linux-amd64.deb`         |
| Debian, Ubuntu (ARM64)    | `freminal-VERSION-linux-arm64.deb`         |
| Fedora, openSUSE (x86_64) | `freminal-VERSION-linux-amd64.rpm`         |
| Fedora, openSUSE (ARM64)  | `freminal-VERSION-linux-arm64.rpm`         |
| Any Linux (x86_64)        | `freminal-VERSION-linux-amd64.AppImage`    |
| Any Linux (ARM64)         | `freminal-VERSION-linux-arm64.AppImage`    |
| Any Linux, bare binary    | `freminal-VERSION-linux-amd64` or `-arm64` |
| macOS (Apple Silicon)     | `freminal-VERSION-macos-arm64.app.zip`     |
| macOS, bare binary        | `freminal-VERSION-macos-arm64`             |
| Windows (x86_64)          | `freminal-VERSION-windows-amd64.exe`       |

Releases are built for Apple Silicon Macs only. There is no Intel macOS download.

Each release also has `freminal.ti` (the terminal's terminfo source, see [terminfo](terminfo.md)) and `SHA256SUMS`.

## Install with Nix

The flake provides a `freminal` package for `x86_64-linux`, `aarch64-linux` and `aarch64-darwin`. Name the package in the flake reference:

```bash
# Try it without installing
nix run github:fredsystems/freminal#freminal

# Install it into your profile
nix profile install github:fredsystems/freminal#freminal
```

### Download instead of compiling

The `freminal` and `terminfo` packages of recent releases and nightlies are in a binary cache, `freminal.cachix.org`, for all three systems. Without the cache, Nix compiles freminal and runs its tests on your machine. Releases before v0.14.0 are not in the cache and are always compiled.

`nix run`, `nix build` and `nix profile install` on this flake ask whether to use the cache. Nix accepts your answer only if you are a trusted user. It never asks when freminal is an input of your own flake, as in the Home Manager, overlay and NixOS setups below, so add the cache to your system's settings.

On NixOS, and on nix-darwin when it manages Nix:

```nix
{
  nix.settings = {
    extra-substituters = [ "https://freminal.cachix.org" ];
    extra-trusted-public-keys = [
      "freminal.cachix.org-1:Dk3FSh3+2eo2T/KSBn/gxHAtSQI0NNXqa7kEaAIgqYM="
    ];
  };
}
```

On nix-darwin with the Determinate module, put the same two settings in `determinateNix.customSettings` instead:

```nix
{
  determinateNix.customSettings = {
    extra-substituters = [ "https://freminal.cachix.org" ];
    extra-trusted-public-keys = [
      "freminal.cachix.org-1:Dk3FSh3+2eo2T/KSBn/gxHAtSQI0NNXqa7kEaAIgqYM="
    ];
  };
}
```

On other systems, add this to `/etc/nix/nix.conf`, or to `/etc/nix/nix.custom.conf` with Determinate Nix, and restart the Nix daemon:

```text
extra-substituters = https://freminal.cachix.org
extra-trusted-public-keys = freminal.cachix.org-1:Dk3FSh3+2eo2T/KSBn/gxHAtSQI0NNXqa7kEaAIgqYM=
```

Apply the setting before you install freminal, so that the first install already uses it.

Two things make Nix compile freminal even with the cache set up:

- **Following a different nixpkgs.** With `inputs.freminal.inputs.nixpkgs.follows = "nixpkgs"`, your freminal is a different build from the one in the cache. Leave that line out to download it.
- **Using the latest commit.** `github:fredsystems/freminal` is the newest commit on `main`, which may be newer than the last nightly. Name a release or nightly tag from the [releases page](https://github.com/fredsystems/freminal/releases) instead: `github:fredsystems/freminal/nightly-YYYYMMDD#freminal` on the command line, or `inputs.freminal.url = "github:fredsystems/freminal/nightly-YYYYMMDD";` in a flake. Old packages are removed from the cache over time, so use a recent tag.

### Home Manager

The Home Manager module installs freminal and writes `config.toml` from your Nix settings:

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
              font.size = 14.0;
              theme.dark_name = "catppuccin-mocha";
            };
          };
        }
      ];
    };
  };
}
```

The settings mirror the config file's sections and keys; see the [config reference](/docs/config/) for what each one does. Because Nix generates the file, change settings in your Nix configuration rather than in `config.toml`.

### Overlay

To get `pkgs.freminal` in your own configuration, add the overlay:

```nix
nixpkgs.overlays = [ freminal.overlays.default ];
```

### NixOS terminfo

Programs that do not inherit freminal's environment, such as a long-running `tmux` server, or `sudo` when freminal's [shell integration](shell-integration.md#keep-terminfo-under-sudo) wrapper is off, need the `xterm-freminal` terminfo entry installed system-wide. The NixOS module does that:

```nix
{
  imports = [ freminal.nixosModules.default ];

  programs.freminal.terminfo.enable = true;
}
```

This installs only the terminfo entry, not the terminal. [Terminfo](terminfo.md) explains when you need it.

## Debian and Ubuntu

Install the `.deb` with `apt`, which also pulls in the libraries freminal needs (`libgl1`, `libegl1`, `libxkbcommon0` and `libwayland-client0`):

```bash
sudo apt install ./freminal-VERSION-linux-amd64.deb
```

The package installs a desktop entry and icons, so freminal appears in your application launcher, and the terminfo entry under `/usr/share/terminfo`.

## Fedora and openSUSE

Install the `.rpm` with your package manager:

```bash
sudo dnf install ./freminal-VERSION-linux-amd64.rpm
```

On openSUSE, use `sudo zypper install ./freminal-VERSION-linux-amd64.rpm`. The package needs the system's `libGL`, `libEGL`, `libxkbcommon` and `libwayland-client` libraries and also installs the desktop entry, icons and terminfo entry.

## AppImage

The AppImage runs on most Linux distributions without installing anything. Make it executable and start it:

```bash
chmod +x freminal-VERSION-linux-amd64.AppImage
./freminal-VERSION-linux-amd64.AppImage
```

## Standalone binary

The `freminal-VERSION-linux-amd64` and `freminal-VERSION-linux-arm64` downloads are the bare executable. The macOS release has one too, `freminal-VERSION-macos-arm64`. Make it executable and put it somewhere on your `PATH`:

```bash
chmod +x freminal-VERSION-linux-amd64
sudo install -m 755 freminal-VERSION-linux-amd64 /usr/local/bin/freminal
```

On Linux it needs the system's OpenGL (`libGL`/`libEGL`), `libxkbcommon` and Wayland client libraries, which any desktop distribution already has.

## macOS

Download `freminal-VERSION-macos-arm64.app.zip`, unzip it, and move `Freminal.app` into `/Applications`. The app carries its own copy of the terminfo entry.

The app in both stable and nightly releases is signed with a Developer ID certificate, with the hardened runtime, and notarized by Apple, with the notarization ticket stapled to the app. Gatekeeper opens it without a warning, even offline.

The bare `freminal-VERSION-macos-arm64` binary is not signed or notarized. If you downloaded it with a browser, macOS quarantines it and refuses to run it. Clear the quarantine flag first:

```bash
xattr -d com.apple.quarantine freminal-VERSION-macos-arm64
chmod +x freminal-VERSION-macos-arm64
```

## Windows

Download `freminal-VERSION-windows-amd64.exe` and run it. It is a single executable with no installer; keep it wherever you like, or add its folder to your `PATH` to start it from a shell.

On Windows freminal uses `TERM=xterm-256color` by default, as described in [terminfo](terminfo.md).

## Verify a download

Every release includes a `SHA256SUMS` file listing the SHA-256 checksum of each file. Download it next to the file you want, then check that file's line. On Linux:

```bash
grep '  freminal-VERSION-linux-amd64.deb$' SHA256SUMS | sha256sum --check -
```

On macOS:

```bash
grep '  freminal-VERSION-macos-arm64.app.zip$' SHA256SUMS | shasum -a 256 --check -
```

Either command prints `OK` for the file. It fails if the file does not match, and also if `SHA256SUMS` has no line for that name, so a typo in the name cannot pass. On Windows, run `Get-FileHash freminal-VERSION-windows-amd64.exe` in PowerShell and compare the hash with that file's line in `SHA256SUMS`.

## Nightly builds

When `main` has new commits, a nightly build is published as a pre-release. Its tag is `nightly-YYYYMMDD` (a second build on the same day adds `.1`, `.2` and so on), and its files are named after that tag:

```text
freminal-nightly-YYYYMMDD-linux-amd64.deb
freminal-nightly-YYYYMMDD-macos-arm64.app.zip
freminal-nightly-YYYYMMDD-windows-amd64.exe
```

The same set of files as a stable release is attached, including `SHA256SUMS`. Nightlies may be unstable; use a stable release if you want fewer surprises.

## Build from source

You need:

- a Rust toolchain, version 1.96.0 or newer (the repository's `rust-toolchain.toml` selects the current stable toolchain)
- `git`
- on Linux, `pkg-config` and the development packages for XCB, xkbcommon, Wayland and OpenGL

On Debian and Ubuntu, install those with:

```bash
sudo apt-get install -y pkg-config libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
  libxkbcommon-dev libwayland-dev libgl1-mesa-dev
```

Then build and install the `freminal` binary:

```bash
cargo install --git https://github.com/fredsystems/freminal.git freminal
```

Or clone the repository and build it in place:

```bash
git clone https://github.com/fredsystems/freminal.git
cd freminal
cargo build --release -p freminal
```

The binary is `target/release/freminal`. If you use Nix, `nix build github:fredsystems/freminal#freminal` builds it with every dependency supplied.

## Check the install

Run freminal with `--version` to see which build you have:

```bash
freminal --version
```

The full list of command-line options is in the [command-line reference](/docs/cli/).
