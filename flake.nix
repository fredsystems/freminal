{
  description = "Consumer repo using shared base + rust precommit system";

  # Offers the binary cache that serves this flake's packages. Nix ignores this
  # when the flake is an input of another flake, and for users the daemon does
  # not trust; docs/install.md has the `nix.settings` form for those.
  nixConfig = {
    extra-substituters = [ "https://freminal.cachix.org" ];
    extra-trusted-public-keys = [
      "freminal.cachix.org-1:Dk3FSh3+2eo2T/KSBn/gxHAtSQI0NNXqa7kEaAIgqYM="
    ];
  };

  inputs = {
    precommit.url = "github:FredSystems/pre-commit-checks";
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    # cargo-bundle is only used inside the dev shell to produce the Linux
    # deb/appimage artifacts locally.  nixpkgs is pinned at 0.9.0, which predates
    # SVG-icon and `appimage` support; we build from upstream master so the dev
    # shell matches the cargo-bundle >= 0.12 the release CI installs via
    # `cargo install`.
    # `nix flake update cargo-bundle-src` picks up new upstream commits.
    cargo-bundle-src = {
      url = "github:burtonageo/cargo-bundle";
      flake = false;
    };
  };

  outputs =
    {
      self,
      precommit,
      nixpkgs,
      cargo-bundle-src,
      ...
    }:
    let
      inherit (nixpkgs) lib;
      systems = precommit.lib.supportedSystems;

      # nixpkgs with pre-commit-checks' rust-overlay (`rust-bin`).
      pkgsFor =
        system:
        import nixpkgs {
          inherit system;
          overlays = [ precommit.overlays.rust ];
        };

      # The one Rust toolchain, from rust-toolchain.toml: package build, dev
      # shells and lint hooks.
      rustToolchainFor = system: (pkgsFor system).rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
    in
    {
      ##########################################################################
      ## OVERLAY — adds `pkgs.freminal` when applied
      ##########################################################################
      overlays.default = import ./nix/overlay.nix { freminal-flake = self; };

      ##########################################################################
      ## HOME-MANAGER MODULE — `programs.freminal` option set
      ##########################################################################
      homeManagerModules.default = import ./nix/home-manager-module.nix { freminal-flake = self; };

      ##########################################################################
      ## NIXOS MODULE — `programs.freminal.terminfo` option set
      ##########################################################################
      nixosModules.default = import ./nix/nixos-module.nix { freminal-flake = self; };

      packages = lib.genAttrs systems (
        system:
        let
          pkgs = pkgsFor system;

          rustToolchain = rustToolchainFor system;

          rustPlatform = pkgs.makeRustPlatform {
            cargo = rustToolchain;
            rustc = rustToolchain;
          };

          runtimeLibs = [
            pkgs.libxkbcommon
          ]
          ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
            pkgs.wayland
            pkgs.libGL
          ];

          runtimeLibPath = pkgs.lib.makeLibraryPath runtimeLibs;

          desktopItem = pkgs.makeDesktopItem {
            name = "freminal";
            desktopName = "Freminal";
            comment = "A modern GPU-accelerated terminal emulator";
            exec = "freminal";
            terminal = false;
            categories = [
              "System"
              "TerminalEmulator"
            ];
            keywords = [
              "terminal"
              "shell"
              "console"
              "command line"
            ];
            startupNotify = false;
            icon = "freminal";

            # Match the app_id / WM_CLASS that Freminal sets on its windows.
            # This lets compositors and taskbars associate running windows with
            # this .desktop entry for icon lookup and window grouping.
            startupWMClass = "freminal";

            # Each launch from the .desktop entry or application launcher must
            # spawn a fully independent process. Launchers that honour this key
            # (e.g. vicinae, GNOME Shell) will never coalesce a new launch into
            # an already-running instance.
            singleMainWindow = false;

            # Explicit "New Terminal" action so launchers can offer spawning a
            # fresh instance even when their default is to focus an existing
            # window (e.g. vicinae Ctrl+B "open new").
            actions.new-terminal = {
              name = "New Terminal";
              exec = "freminal";
            };

            # xdg-terminal-exec spec: the flags launchers opening Terminal=true
            # entries use for the command, the start directory, the window
            # app id and keeping the terminal open (vicinae, xdg-terminal-exec,
            # GLib). Keep in sync with assets/freminal.desktop.
            extraConfig = {
              "X-TerminalArgExec" = "-e";
              "X-TerminalArgDir" = "--working-directory";
              "X-TerminalArgAppId" = "--app-id";
              "X-TerminalArgHold" = "--hold";
            };
          };

          # Only the compiled `xterm-freminal` / `freminal` entries, both
          # directory layouts, copied from the committed tree.  The source is
          # filtered to res/terminfo so unrelated changes never rebuild this,
          # and nothing here depends on the GUI toolchain.  A NixOS host that
          # only needs the entry (for sudo, detached tmux servers, ssh targets)
          # installs this instead of the whole terminal.
          terminfo =
            pkgs.runCommand "freminal-terminfo"
              {
                meta = {
                  description = "Freminal terminfo entries";
                  license = lib.licenses.mit;
                };
              }
              ''
                mkdir -p $out/share
                cp -r --no-preserve=mode ${
                  lib.fileset.toSource {
                    root = ./res/terminfo;
                    fileset = ./res/terminfo;
                  }
                } $out/share/terminfo
              '';

          version = "0.14.1-beta.1";

          # The build sandbox strips `.git`, so the crate's build.rs `git
          # describe` can only ever yield "unknown".  Feed it a real value via
          # the `VERGEN_GIT_DESCRIBE` env override (build.rs honours a pre-set
          # value verbatim).  The value is the version alone, with no commit
          # hash: a hash is different on every commit, so embedding it would
          # change the derivation (and rebuild every downstream consumer that
          # pins this flake) for commits that touch no build input, such as
          # documentation and CI.  Builds through cargo or CI keep the commit,
          # because build.rs runs `git describe` there.
          gitDescribe = "v${version}";

          # Everything the build, the test run (`doCheck`) and `postInstall`
          # read.  Derived from the code: the workspace manifests, every
          # workspace member crate, and each file outside a member crate that
          # is reached through `include_bytes!` / `include_str!`, a
          # `CARGO_MANIFEST_DIR`-relative `..` path, or a `postInstall` copy.
          # A commit that touches nothing listed here leaves the derivation
          # unchanged.  A new workspace member, or a new include from outside
          # a member crate, must be added here or the build will not find it.
          # `xtask` is a workspace member but is not a default member, so the
          # package build never compiles it; cargo only needs its manifest and
          # a target to load the workspace.  Bench-only fixtures outside member
          # crates (`speed_tests/`) are left out deliberately for the same
          # reason: the build never compiles benches.
          packageSrc = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./filedescriptor
              ./freminal
              ./freminal-buffer
              ./freminal-clipboard
              ./freminal-common
              ./freminal-notify
              ./freminal-terminal-emulator
              ./freminal-windowing
              ./portable-pty
              ./xtask/Cargo.toml
              ./xtask/src/main.rs
              # Fonts, terminfo source and tree, and the embedded tarball.
              ./res
              # Window and notification icon (`include_bytes!`), the Linux
              # hicolor tree and the macOS icns (both `postInstall`).
              ./assets/icon.png
              ./assets/icons/hicolor
              ./assets/macos/freminal.icns
              # Workload script pinned by a terminal-emulator test.
              ./assets/profiling/parity/workloads.sh
              # Shell scripts embedded by `include_str!`.
              ./shell-integration
              # Parsed by a config test.
              ./config_example.toml
              # Committed reproducers replayed by a recording-parser test.
              ./fuzz/regressions/frec_parse
            ];
          };
        in
        {
          inherit terminfo;

          freminal = rustPlatform.buildRustPackage {
            pname = "freminal";
            inherit version;
            src = packageSrc;

            # Embedded build version — see `gitDescribe` above.
            env.VERGEN_GIT_DESCRIBE = gitDescribe;

            cargoLock.lockFile = ./Cargo.lock;

            nativeBuildInputs = [
              pkgs.pkg-config
              pkgs.makeWrapper
              pkgs.removeReferencesTo
            ]
            ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
              pkgs.copyDesktopItems
            ];

            buildInputs = runtimeLibs;

            # The test suite drives real git to check which files the build
            # script watches. The build itself does not call git, because
            # VERGEN_GIT_DESCRIBE is set above.
            nativeCheckInputs = [ pkgs.gitMinimal ];

            # Fail the build if the output refers to the toolchain again, so
            # that a regression cannot silently bring it back into the closure.
            disallowedReferences = [ rustToolchain ];

            desktopItems = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
              desktopItem
            ];

            postInstall = ''
              # The standard library's panic locations embed the toolchain's
              # store path in the binary, which Nix counts as a runtime
              # dependency: every install would download the whole toolchain.
              # This runs first, while the real binary is still at this path.
              remove-references-to -t ${rustToolchain} "$out/bin/freminal"

              # System-wide terminfo, so a profile or system closure that
              # contains freminal also resolves TERM=xterm-freminal.
              mkdir -p $out/share
              cp -r --no-preserve=mode ${terminfo}/share/terminfo $out/share/terminfo
            ''
            + (
              if pkgs.stdenv.hostPlatform.isDarwin then
                ''
                  # Create a macOS .app bundle so Freminal appears in
                  # Finder / Spotlight / Launchpad.
                  mkdir -p "$out/Applications"
                  OUT_APP="$out/Applications/Freminal.app/Contents"
                  mkdir -p "$OUT_APP/MacOS" "$OUT_APP/Resources"

                  # macOS only recognises an app bundle if the real binary
                  # lives inside it.  Move the binary in, then create a
                  # symlink back to $out/bin/ so CLI usage still works.
                  mv "$out/bin/freminal" "$OUT_APP/MacOS/freminal"
                  ln -s "$OUT_APP/MacOS/freminal" "$out/bin/freminal"

                  # Write Info.plist
                  cat > "$OUT_APP/Info.plist" << 'PLIST'
                  <?xml version="1.0" encoding="UTF-8"?>
                  <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
                    "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
                  <plist version="1.0">
                  <dict>
                    <key>CFBundleName</key>
                    <string>Freminal</string>
                    <key>CFBundleDisplayName</key>
                    <string>Freminal</string>
                    <key>CFBundleIdentifier</key>
                    <string>io.github.fredclausen.freminal</string>
                    <key>CFBundleVersion</key>
                    <string>0.14.1-beta.1</string>
                    <key>CFBundleShortVersionString</key>
                    <string>0.14.1-beta.1</string>
                    <key>CFBundleExecutable</key>
                    <string>freminal</string>
                    <key>CFBundleIconFile</key>
                    <string>freminal</string>
                    <key>CFBundlePackageType</key>
                    <string>APPL</string>
                    <key>LSMinimumSystemVersion</key>
                    <string>13.0</string>
                    <key>NSHighResolutionCapable</key>
                    <true/>
                  </dict>
                  </plist>
                  PLIST

                  # Icon — use pre-generated .icns (multi-resolution, Retina-ready).
                  cp assets/macos/freminal.icns "$OUT_APP/Resources/freminal.icns"

                  # Terminfo for the bundled `xterm-freminal` entry, found by
                  # freminal itself relative to its executable (letter and
                  # hex directory layouts).
                  cp -R res/terminfo "$OUT_APP/Resources/terminfo"
                ''
              else
                ''
                  wrapProgram $out/bin/freminal \
                    --prefix LD_LIBRARY_PATH : ${runtimeLibPath}

                  # Install the full hicolor icon tree: square anti-aliased
                  # PNGs at every standard size plus a scalable SVG.  Sized PNGs
                  # are required because some taskbars (e.g. wayle) resolve a
                  # window's icon by app_id and only consult sized PNG
                  # directories, skipping scalable/.  The previous single
                  # 301x289 PNG dropped into a "256x256" directory was both
                  # malformed (wrong dimensions for the directory) and jagged
                  # (1-bit alpha), so loaders fell back to the generic icon.
                  mkdir -p $out/share/icons/hicolor
                  cp -r assets/icons/hicolor/. \
                    $out/share/icons/hicolor/
                ''
            );
          };
        }
      );

      ##########################################################################
      ## CHECKS — unified base+rust via mkCheck
      ##########################################################################
      checks = lib.genAttrs systems (system: {
        pre-commit-check = precommit.lib.mkCheck {
          inherit system;
          src = ./.;
          check_rust = true;
          rustToolchain = rustToolchainFor system;
          enableXtask = true;
          rust_options.xtaskCheck = "pc";
          # Self-hosted runner used by fuzz-nightly.yml.
          extraActionlintRunnerLabels = [ "freminal-fuzz" ];
          extraHooks = {
            # Replaces the bundle's lychee hook whole, declared as pre-commit-checks
            # declares it, plus one exclusion: the user documentation pages in
            # docs/ link to site routes such as /docs/cli/ that exist only on
            # freminal.com, so lychee cannot resolve them locally. The website's
            # end-to-end suite follows and checks every one of those links.
            lychee = {
              enable = true;
              entry = "${precommit.packages.${system}.link-check}/bin/lychee-wrapper";
              files = "\\.(md|mdx)$";
              excludes = [ "^docs/[^/]+\\.md$" ];
              pass_filenames = true;
              require_serial = true;
              verbose = true;
            };
            # The bundle's own xtask-check hook, plus a filter: it runs the whole
            # test suite, which is wasted on a commit that touches only the
            # documentation listed here. It is a list of files to skip, so that
            # an unlisted file, alone or beside these, still runs the hook.
            #
            # Nothing the hook runs may read a file listed here. Other Markdown
            # is read by tests or built into the binary (docs/, CHANGELOG.md, the
            # ESCAPE_SEQUENCE_ documents, shell-integration/README.md), so this
            # must not become "skip Markdown".
            #
            # Keep it the same as `is_safe_path` in .github/workflows/ci.yml,
            # which skips the Rust jobs for the same files: a test that starts to
            # read one of them would otherwise be missed in both places.
            #
            # A deletion is the exception to "an unlisted file runs the hook":
            # prek passes no name for a deleted file, so a commit that deletes a
            # source file and otherwise touches only files listed here skips it.
            # No file filter can fire on a deletion; CI's test jobs catch it.
            xtask-check =
              (precommit.lib.mkRustCheck {
                inherit system;
                rustToolchain = rustToolchainFor system;
                enableXtask = true;
                xtaskType = "pc";
              }).hooks.xtask-check
              // {
                excludes = [
                  "^Documents/(?!.*ESCAPE_SEQUENCE_).*\\.md$"
                  "^(README|agents|ATTRIBUTIONS)\\.md$"
                  "^LICENSE$"
                  "^\\.opencode/"
                ];
              };
            # Replaces the bundle's markdownlint hook whole, declared as
            # pre-commit-checks declares it except that it names no config, so
            # it reads this repository's `.markdownlint-cli2.yaml`: the one that
            # `cargo xtask lint-markdown`, and so CI, uses. With the bundle's
            # config a commit could pass the hook and fail CI.
            #
            # The known cost: the bundle turns MD060 (table column style) off
            # because it accepts only a few fixed padding styles and cannot be
            # told to leave a table's widths alone. It is on here deliberately.
            # The plan documents are mostly wide tables, read and edited as
            # text, and a misaligned row was otherwise caught only by eye. MD033
            # (inline HTML) is on for the same reason as the rest: one config.
            #
            # `package` is set for the reason given at typos below.
            markdownlint = {
              enable = true;
              package = (pkgsFor system).markdownlint-cli2;
              entry = "${(pkgsFor system).markdownlint-cli2}/bin/markdownlint-cli2";
              args = [ "--no-globs" ];
              files = "\\.(md|mdx)$";
              pass_filenames = true;
            };
            # CI's spelling gate (`cargo xtask lint-typos`), at commit time. It
            # runs beside codespell, which reads a long `snake_case` name as one
            # unknown word and passes a misspelling inside it.
            #
            # It takes no file names and always runs, so it is the same bare
            # `typos` over the whole tree that CI runs, and `typos.toml` is the
            # only list of exclusions. Given file names it would disagree with
            # CI: `extraExcludes` below hides files from every hook that CI's run
            # does read (the scripts under assets/, for one), and no hook can opt
            # out of it, while a path named on the command line ignores the
            # exclusions in `typos.toml`. The whole tree takes under a second.
            # That includes untracked files git does not ignore, which CI never
            # has: a misspelling in a stray local file also stops a commit.
            #
            # `package` is set because the dev shell puts it on PATH: left to the
            # hook bundle's default, `cargo xtask lint-typos` would run a
            # different build of typos from the hook.
            typos = {
              enable = true;
              package = (pkgsFor system).typos;
              entry = "${(pkgsFor system).typos}/bin/typos";
              pass_filenames = false;
              always_run = true;
            };
          };
          extraExcludes = [
            "^speed_tests/"
            "^res/"
            "typos.toml"
            "\\.bin$"
            "assets/"
            # Fuzz inputs are exact byte sequences (CR/LF, NUL, trailing
            # whitespace and binary FREC/CompactRow encodings are the point);
            # text fixers must never rewrite them.
            "^fuzz/seeds/"
            "^fuzz/regressions/"
            # Vendored Unicode data files are byte-exact copies (trailing
            # whitespace and the upstream header formatting included); text
            # fixers must never rewrite them.
            "^freminal-common/data/"
            # Test-only font fixtures and the upstream licence texts beside
            # them are byte-exact copies (the licence text has trailing
            # whitespace); text fixers must never rewrite them.
            "^freminal/tests/data/fonts/"
          ];
        };

        home-manager-module = import ./nix/tests/home-manager-module.nix {
          pkgs = pkgsFor system;
          inherit lib;
          module = self.homeManagerModules.default;
        };
      });

      ##########################################################################
      ## DEV SHELLS — merged env + your extra Rust goodies
      ##########################################################################
      devShells = builtins.listToAttrs (
        map (system: {
          name = system;

          value =
            let
              pkgs = pkgsFor system;

              # The toolchain the package builds with and the hooks lint with.
              rustToolchain = rustToolchainFor system;

              # ---------------------------------------------------------------
              # Windows cross-CHECK toolchain (dev-shell only; NEVER in `ci`).
              #
              # `cargo xtask check-windows` runs clippy for the
              # x86_64-pc-windows-gnu target so the Windows-only `#[cfg(windows)]`
              # code paths (portable-pty's ConPTY backend, the kitty shared-memory
              # tests, etc.) get linted locally instead of only in GitHub CI.
              # Clippy/`cargo check` type-check but do not *link*, so a full MSVC
              # toolchain is unnecessary; the mingw-w64 cross `cc` satisfies
              # cargo's link-probe and any proc-macro/build-script host needs.
              #
              # This is deliberately Linux-only and lives exclusively in the
              # `default` (interactive) shell's `devOnlyTools`. The `ci` shell
              # (mkFreminalShell []) never receives it, so CI runners never pull
              # the ~hundreds-of-MB mingw cross toolchain. The nixpkgs-provided
              # CI toolchain is untouched.
              #
              # `cargo xtask check-macos` shares the same toolchain: it adds the
              # aarch64-apple-darwin std so `#[cfg(target_os = "macos")]` code
              # is type-checked and linted on Linux. As with Windows, nothing is
              # linked, so no macOS SDK or linker is involved.
              crossCheckToolchain = pkgs.rust-bin.fromRustupToolchain (
                (lib.importTOML ./rust-toolchain.toml).toolchain
                // {
                  # rust-toolchain.toml's toolchain plus the windows-gnu and
                  # apple-darwin targets' std. Kept as its own toolchain (not
                  # shadowing the default cargo) and only invoked explicitly
                  # via `xtask check-windows` / `xtask check-macos`.
                  targets = [
                    "x86_64-pc-windows-gnu"
                    "aarch64-apple-darwin"
                  ];
                }
              );
              windowsCheck =
                let
                  cc = pkgs.pkgsCross.mingw-msvcrt-x86_64.stdenv.cc;
                in
                {
                  toolchain = crossCheckToolchain;
                  inherit cc;
                  linker = "${cc}/bin/${cc.targetPrefix}cc";
                };

              # cargo-bundle built from upstream master (see the cargo-bundle-src
              # input).  nixpkgs ships 0.9.0, which cannot bundle SVG icons or
              # produce appimages; this matches the cargo-bundle >= 0.12 the release
              # CI uses.
              # Mirrors the nixpkgs recipe (squashfsTools wrap for appimage).
              cargoBundleLatest = pkgs.rustPlatform.buildRustPackage {
                pname = "cargo-bundle";
                version = "unstable-${cargo-bundle-src.shortRev or "dirty"}";
                src = cargo-bundle-src;
                # Upstream stopped committing Cargo.lock after v0.9.0, so we
                # vendor one here.  The source tree has no lockfile, so copy
                # ours in for the build's own cargo invocation too.
                #
                # To refresh it after a `nix flake update cargo-bundle-src`,
                # copy this file into a checkout of the input at the new rev
                # and run `cargo metadata` there -- do NOT use
                # `cargo generate-lockfile` or `cargo update`.  Both re-resolve
                # from scratch, and cargo refuses to newly select a yanked
                # version; cargo-bundle depends on `dmg_layout`, whose every
                # published version is yanked, so a from-scratch resolve always
                # fails.  Seeding this lock first lets cargo keep the existing
                # dmg_layout pin and resolve only what upstream actually added.
                # The update-flakes workflow does this automatically.
                cargoLock.lockFile = ./nix/cargo-bundle.lock;
                postPatch = ''
                  cp ${./nix/cargo-bundle.lock} Cargo.lock
                '';
                nativeBuildInputs = [
                  pkgs.pkg-config
                ]
                ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
                  pkgs.makeBinaryWrapper
                ];
                # aws-lc: cargo-bundle's sigstore/rustls stack pulls aws-lc-sys,
                # which nixpkgs builds against a system AWS-LC.
                buildInputs = [
                  pkgs.aws-lc
                ]
                ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
                  pkgs.libxkbcommon
                  pkgs.wayland
                  pkgs.openssl
                ];
                # squashfs tools are needed to build appimages for Linux.
                postFixup = pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
                  wrapProgram $out/bin/cargo-bundle \
                    --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.squashfsTools ]}
                '';
                doCheck = false;
              };

              # Unified check result (base + rust)
              chk = self.checks.${system}."pre-commit-check";

              # Packages that git-hooks.nix / mkCheck say we need
              corePkgs = chk.enabledPackages or [ ];

              # nixpkgs' cargo check hook sets CARGO_BUILD_TARGET, which moves
              # build-script output under `target/<triple>/`. The `issue520`
              # test assumes the variable is unset and panics when it does not
              # find that output. The test only runs on Rust 1.100 and later.
              # Only the test is affected, not the tool. Remove once the locked
              # nixpkgs builds `cargo-llvm-cov` without this override.
              cargoLlvmCov = pkgs.cargo-llvm-cov.overrideAttrs (old: {
                checkFlags = (old.checkFlags or [ ]) ++ [ "--skip=issue520" ];
              });

              # Tooling needed by the CI checks (lint / test / machete / deny /
              # coverage / docs lint).  Kept deliberately lean so the CI `ci`
              # devShell does not build heavy dev-only tools.
              ciRustTools = [
                # Test runner behind `cargo xtask test` / `pc`.
                pkgs.cargo-nextest
                pkgs.cargo-deny
                pkgs.cargo-machete
                pkgs.cargo-make
                pkgs.typos
                pkgs.markdownlint-cli2
                pkgs.python313Packages.msgpack # For sequence decoder
              ]
              ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
                cargoLlvmCov
                pkgs.cachix
              ];

              # Interactive-only extras.  These are excluded from the `ci`
              # devShell: cargoBundleLatest is built from source (expensive) and
              # is only needed to produce local deb/appimage artifacts; the
              # profilers, vttest, dpkg and squashfsTools are likewise unused by
              # CI lint/test.  squashfsTools + dpkg let the local artifact patch
              # script (assets/ci/fix-linux-icon-metadata.sh) run by hand, and
              # back `cargo xtask package-local`, which round-trips the deb and
              # AppImage to patch the embedded binary's ELF interpreter.
              # patchelf resets the Nix-store interpreter on locally-built
              # binaries to the portable /lib64 loader so local rpm/deb/AppImage
              # artifacts run on non-Nix distros (see `cargo xtask package-local`).
              # imagemagick + librsvg + libicns regenerate the icon assets
              # (hicolor PNG tree, icon.png, macOS .icns) from the editable
              # vector sources under assets/source/ -- see that directory's
              # SVGs.  librsvg is imagemagick's SVG delegate (text + gradient
              # rendering); libicns provides `png2icns` for the macOS bundle.
              devOnlyTools = [
                pkgs.cargo-profiler
                cargoBundleLatest
                pkgs.vttest
                pkgs.cargo-flamegraph
                pkgs.dpkg
                pkgs.squashfsTools
                pkgs.patchelf
                pkgs.imagemagick
                pkgs.librsvg
                pkgs.libicns
                pkgs.cargo-msrv
                # `pyftsubset`, to regenerate the test-only font fixtures.
                pkgs.python313Packages.fonttools
              ]
              ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
                pkgs.amdgpu_top
                pkgs.perf
                # Exact per-benchmark instruction counts (callgrind) for
                # layout-sensitive hot-path benchmarks, where wall-clock timing
                # moves with code alignment and perf cannot attribute counts to
                # a single benchmark on every CPU.
                pkgs.valgrind
                pkgs.wtype
                # Windows cross-check toolchain (see `windowsCheck`). Linux-only,
                # `default`-shell-only — the `ci` shell never gets these.
                windowsCheck.toolchain
                windowsCheck.cc
              ];

              # Pixel / readback harness. Linux-only by
              # design, following the same `stdenv.isLinux` precedent as
              # `pkgs.perf` and documented as Tier 2 in PROFILING.md.
              #
              # `pkgs.libGL` (in `libPkgs` below) is libglvnd — a
              # vendor-neutral dispatcher with NO rendering backend. It can
              # resolve GL symbols but cannot rasterise anything, which is why
              # a headless pixel harness needs Mesa added explicitly rather
              # than just reusing what is already here.
              #
              # `mesa` supplies the llvmpipe software rasteriser; `xvfb` and
              # `xvfb-run` supply the X11 display EGL still needs to enumerate
              # configs. See `glPixelEnv` for the variables that select
              # llvmpipe at runtime.
              #
              # Kept separate from `devOnlyTools` so the `gl-pixel` shell can
              # take these WITHOUT the heavy interactive extras (cargo-bundle
              # builds from source), the same reason the lean `ci` shell
              # exists.
              glPixelTools = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
                pkgs.mesa
                pkgs.xvfb
                pkgs.xvfb-run
              ];

              # Live Wayland clipboard test: a headless sway compositor, a
              # virtual keyboard to give the test window focus and input
              # serials, and wl-clipboard as the other client that copies and
              # pastes. sway is used rather than weston because it offers the
              # PRIMARY selection and data-control, and checks selection
              # serials, so the test covers what real compositors enforce.
              # Linux-only, like the compositor itself.
              waylandTestTools = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
                pkgs.sway
                pkgs.wtype
                pkgs.wl-clipboard
              ];

              # GL/Wayland libraries for the dev shells' LD_LIBRARY_PATH.
              libPkgs = [
                pkgs.libGL
                pkgs.libxkbcommon
              ]
              ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
                pkgs.wayland
              ];

              # Windows cross-check env, set ONLY in the `default` shell (Linux).
              # Tells cargo which linker to use for the windows-gnu target and
              # which cargo binary to invoke, so `cargo xtask check-windows`
              # works. Empty for `ci` and non-Linux so nothing leaks into the
              # CI toolchain.
              #
              # `FREMINAL_WINDOWS_CARGO` is required because two toolchains are
              # on PATH: the default toolchain (no windows-gnu std) and
              # `windowsCheck.toolchain` (with it). PATH order would otherwise
              # pick the wrong one, so `check_windows` invokes this cargo
              # explicitly rather than relying on `which cargo`.
              windowsCheckEnv = pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
                CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = windowsCheck.linker;
                FREMINAL_WINDOWS_CARGO = "${windowsCheck.toolchain}/bin/cargo";
                # The macOS check needs no linker: clippy does not link. It
                # only needs the same cross-check toolchain, selected
                # explicitly for the same two-toolchains-on-PATH reason.
                FREMINAL_MACOS_CARGO = "${crossCheckToolchain}/bin/cargo";
                # Build scripts of a few dev-dependencies (criterion's
                # `alloca`) compile a trivial C file for the Apple target with
                # `-arch` flags that only clang understands. The unwrapped
                # clang cross-compiles that without any SDK. It cannot build
                # Objective-C that imports Apple frameworks, which is why
                # `xtask check-macos` excludes the crates that need those.
                CC_aarch64_apple_darwin = "${pkgs.llvmPackages.clang-unwrapped}/bin/clang";
              };

              # Pixel harness: point libglvnd at Mesa's software rasteriser
              # so an offscreen GL context can be created with no GPU.
              #
              # Set ONLY in the `gl-pixel` shell. It must not go into `default`
              # or `ci`, because these variables are inherited by every process
              # launched from the shell — including an interactively-run
              # `freminal` — and force it to rasterise on CPU instead of the
              # GPU.
              #
              # That is not hypothetical. This was once applied to the
              # `default` shell, and the result was a ~100x idle-CPU regression
              # for anyone developing in `nix develop`/direnv: 0.0% -> ~0.4% of
              # a core at idle and a clearly visible cost on mouse movement,
              # measured here as 0.10% -> 11.3% idle on the same binary with
              # only this variable changed. It cost a full bisect to find,
              # because the binary was innocent and every endpoint compared was
              # equally affected. Do not re-add it to an interactive shell.
              #
              # These are set explicitly rather than by adding
              # `pkgs.mesa.llvmpipeHook` to the package list. The hook would
              # set the same three variables, but its contents cannot be inspected
              # without building it, and a setup hook that silently overrides
              # an explicitly-set variable is exactly the kind of
              # action-at-a-distance this file otherwise avoids. The explicit
              # form also matches `windowsCheckEnv`'s idiom above, and both
              # paths below were verified to exist in the `mesa` derivation.
              #
              # LIBGL_ALWAYS_SOFTWARE  — never pick a hardware driver.
              # LIBGL_DRIVERS_PATH     — where llvmpipe's DRI module lives.
              # __EGL_VENDOR_LIBRARY_FILENAMES — pin glvnd's EGL vendor to
              #   Mesa, so an EGL path (Wayland, or a pbuffer surface) also
              #   resolves to the software stack instead of failing to find a
              #   vendor.
              glPixelEnv = pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
                LIBGL_ALWAYS_SOFTWARE = "1";
                LIBGL_DRIVERS_PATH = "${pkgs.mesa}/lib/dri";
                __EGL_VENDOR_LIBRARY_FILENAMES = "${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json";
              };

              # Pinned nightly for the `fuzz` shell.  cargo-fuzz needs nightly
              # for `-Zsanitizer=address` and libFuzzer instrumentation.  The
              # date is pinned (never `latest`) so a `nix flake update` cannot
              # silently move the fuzz toolchain; bumping it is a deliberate
              # edit to this one binding.  The date must exist in the
              # rust-overlay revision pre-commit-checks pins (`precommit/
              # rust-overlay` in flake.lock; manifests/nightly/<year>/<date>.nix);
              # if it does not, evaluation fails with a missing-attribute error.
              #
              # `llvm-tools-preview` puts llvm-profdata and llvm-cov in the
              # sysroot, which `cargo fuzz coverage` needs to turn a corpus
              # into a coverage report.
              fuzzNightlyDate = "2026-11-14";
              fuzzToolchain = pkgs.rust-bin.nightly.${fuzzNightlyDate}.default.override {
                extensions = [ "llvm-tools-preview" ];
              };

              # The shell-integration tests run the real shells. stdenv's bash
              # has no readline, so without `bashInteractive`, zsh and fish
              # those tests print SKIP instead of testing anything.
              shellTestTools = [
                pkgs.bashInteractive
                pkgs.zsh
                pkgs.fish
              ];

              # Shared shell builder.  `extraTools` and `extraEnv` are the only
              # axes on which the `default` and `ci` shells differ.
              mkFreminalShell =
                extraTools: extraEnv:
                pkgs.mkShell (
                  {
                    buildInputs = [ rustToolchain ] ++ corePkgs ++ ciRustTools ++ shellTestTools ++ extraTools;

                    LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath libPkgs;

                    shellHook = ''
                      ${chk.shellHook}

                      alias pre-commit="pre-commit run --all-files"
                    '';
                  }
                  // extraEnv
                );
            in
            {
              # Full interactive shell: lint/test tooling plus the dev-only
              # extras (cargo-bundle, profilers, vttest, ...) and the Windows
              # cross-check env.
              #
              # Carries `glPixelTools` (Mesa, Xvfb) so the pixel harness's
              # binaries are on PATH, but deliberately NOT `glPixelEnv` — see
              # that binding for why forcing software GL in an interactive
              # shell is a footgun. Run the pixel harness in `.#gl-pixel`.
              default = mkFreminalShell (devOnlyTools ++ glPixelTools) windowsCheckEnv;

              # Lean shell for CI lint/test gates.  Omits devOnlyTools so CI
              # never builds cargo-bundle from source, and gets no Windows
              # cross-check env/toolchain.  Used by ci.yml (build-and-check)
              # and nightly.yml.
              ci = mkFreminalShell [ ] { };

              # Lean shell for the pixel harness: the `ci`
              # shell's toolchain plus Mesa/Xvfb and the llvmpipe env, and
              # none of `devOnlyTools`. CI must not build cargo-bundle from
              # source just to read back some pixels.
              #
              # This is the ONLY shell carrying `glPixelEnv`. It is separate
              # from both `ci` and `default` for the same reason: those
              # variables force software GL on every process launched from the
              # shell, which would silently slow every unrelated check in `ci`
              # and cripple an interactively-run `freminal` from `default`.
              gl-pixel = mkFreminalShell glPixelTools glPixelEnv;

              # Live Wayland clipboard test shell (`cargo xtask test-wayland`):
              # the `gl-pixel` shell plus headless sway, wtype and wl-clipboard.
              # It carries `glPixelEnv` for the same reason `gl-pixel` does: the
              # test window draws through EGL on a compositor with no GPU, so
              # llvmpipe must be selected. Like `gl-pixel`, it is never an
              # interactive shell. The compositor's own variables (headless
              # backend, software renderer) are set by the xtask for the sway
              # process only, not here.
              wayland-test = mkFreminalShell (glPixelTools ++ waylandTestTools) glPixelEnv;

              # Fuzzing shell: cargo-fuzz plus a pinned-date nightly
              # toolchain, and on Linux bubblewrap to sandbox fuzz runs.
              #
              # Separate from `default` and `ci` by maintainer decision: fuzzing
              # tooling does not belong in the everyday shell, and a nightly
              # compiler must never be what `cargo` resolves to there.
              #
              # Deliberately NOT built with `mkFreminalShell`.  That builder puts
              # the stable toolchain on PATH, and cargo-fuzz invokes whatever `cargo` is
              # first on PATH, so nightly must be the ONLY cargo here.  Nightly
              # is pinned by date (see `fuzzNightlyDate`) so fuzz builds are
              # reproducible across `nix flake update`.
              #
              # bubblewrap: the end-to-end terminal-state fuzz target can drive
              # kitty graphics `t=f` / `t=t` / `t=s` transmission, which reads
              # arbitrary absolute paths and deletes kitty-marked temp files and
              # shm segments.  Fuzz runs are therefore wrapped in `bwrap` with a
              # private /tmp and /dev/shm.  bubblewrap is Linux-only.
              #
              # No C toolchain is added: mkShell's stdenv already provides the
              # `cc` that libfuzzer-sys compiles libFuzzer with.  No `git` is
              # added either: freminal-terminal-emulator/build.rs falls back to
              # "unknown" when `git describe` fails.
              fuzz = pkgs.mkShell {
                buildInputs = [
                  fuzzToolchain
                  pkgs.cargo-fuzz
                ]
                ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
                  pkgs.bubblewrap
                ];
              };
            };
        }) systems
      );
    };
}
