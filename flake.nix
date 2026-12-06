{
  description = "Consumer repo using shared base + rust precommit system";

  inputs = {
    precommit.url = "github:FredSystems/pre-commit-checks";
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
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
      rust-overlay,
      cargo-bundle-src,
      ...
    }:
    let
      inherit (nixpkgs) lib;
      systems = precommit.lib.supportedSystems;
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
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ rust-overlay.overlays.default ];
          };

          rustToolchain = pkgs.rust-bin.stable.latest.default;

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

          version = "0.13.1-beta.1";

          # The build sandbox strips `.git`, so the crate's build.rs `git
          # describe` can only ever yield "unknown".  Feed it a real value via
          # the `VERGEN_GIT_DESCRIBE` env override (build.rs honours a pre-set
          # value verbatim).  `self.shortRev` is defined for a clean flake
          # source; `self.dirtyShortRev` covers a dirty working tree; "nix" is
          # the last-resort fallback when neither is available.
          gitDescribe = "v${version}-${self.shortRev or self.dirtyShortRev or "nix"}";
        in
        {
          inherit terminfo;

          freminal = rustPlatform.buildRustPackage {
            pname = "freminal";
            inherit version;
            src = pkgs.lib.cleanSource ./.;

            # Embedded build version — see `gitDescribe` above.
            env.VERGEN_GIT_DESCRIBE = gitDescribe;

            cargoLock.lockFile = ./Cargo.lock;

            nativeBuildInputs = [
              pkgs.pkg-config
              pkgs.makeWrapper
            ]
            ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
              pkgs.copyDesktopItems
            ];

            buildInputs = runtimeLibs;

            desktopItems = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
              desktopItem
            ];

            checkFlags = [
              "--skip=io::pty::echo_off_event_driven_tests::echo_off_flips_true_when_child_disables_echo_keeps_icanon"
              "--skip=io::pty::echo_off_event_driven_tests::echo_off_stays_false_in_normal_cooked_mode"
              "--skip=io::pty::echo_off_event_driven_tests::resize_then_write_still_reaches_child_after_rearchitecture"
            ];

            postInstall = ''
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
                    <string>0.13.1-beta.1</string>
                    <key>CFBundleShortVersionString</key>
                    <string>0.13.1-beta.1</string>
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
      checks = builtins.listToAttrs (
        map (
          system:
          let
            pkgs = import nixpkgs { inherit system; };

            # git-hooks.nix, reached transitively through the shared precommit
            # flake.  Used to re-run the hook generation with our extra TOML
            # hook merged in (mkCheck has no extraHooks parameter, so we
            # reconstruct the merged hook set the same way mkCheck does).
            gitHooks = precommit.inputs.git-hooks;

            extraExcludes = [
              "^speed_tests/"
              "^Documents/reference"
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

            # The shared base + rust modules, exactly as mkCheck would build
            # them.  We merge their hooks/excludes/passthru ourselves so we can
            # add the tombi hook before handing the result to git-hooks.
            baseModule = precommit.lib.mkBaseCheck {
              inherit system extraExcludes;
              # Self-hosted runner used by fuzz-nightly.yml.
              extraActionlintRunnerLabels = [ "freminal-fuzz" ];
            };
            rustModule = precommit.lib.mkRustCheck {
              inherit system extraExcludes;
              enableXtask = true;
              xtaskType = "pc";
            };

            # Custom hook: lint every staged TOML file with tombi, failing the
            # commit on warnings as well as errors.  TOML files are the Cargo
            # manifests and config_example.toml; `--error-on-warnings` makes
            # tombi exit non-zero on lint warnings (verified: clean files exit
            # 0, any warning exits 1), so this gates the commit.
            tombiHook = {
              tombi = {
                enable = true;
                name = "tombi (TOML lint)";
                description = "Lint TOML files with tombi, failing on warnings.";
                entry = "${pkgs.tombi}/bin/tombi lint --error-on-warnings";
                files = "\\.toml$";
                language = "system";
                pass_filenames = true;
              };
            };

            mergedHooks = baseModule.hooks // rustModule.hooks // tombiHook;
            mergedExcludes = (baseModule.excludes or [ ]) ++ (rustModule.excludes or [ ]) ++ extraExcludes;

            run = gitHooks.lib.${system}.run {
              src = ./.;
              hooks = mergedHooks;
              excludes = mergedExcludes;
            };
          in
          {
            name = system;
            value = {
              pre-commit-check = run // {
                passthru = {
                  devPackages = (baseModule.passthru.devPackages or [ ]) ++ (rustModule.passthru.devPackages or [ ]);
                  libPath = (baseModule.passthru.libPath or [ ]) ++ (rustModule.passthru.libPath or [ ]);
                };
                shellHook = run.shellHook or "";
                enabledPackages = run.enabledPackages or [ ];
              };
            };
          }
        ) systems
      );

      ##########################################################################
      ## DEV SHELLS — merged env + your extra Rust goodies
      ##########################################################################
      devShells = builtins.listToAttrs (
        map (system: {
          name = system;

          value =
            let
              pkgs = import nixpkgs { inherit system; };

              # nixpkgs with the rust-overlay applied, for the toolchains that
              # are NOT the mkRustCheck/CI one (the Windows cross-check
              # toolchain and the `fuzz` shell's nightly).
              rustPkgs = import nixpkgs {
                inherit system;
                overlays = [ rust-overlay.overlays.default ];
              };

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
              windowsCheck =
                let
                  # A stable toolchain that also carries the windows-gnu target's
                  # std. Kept as its own toolchain (not shadowing the CI/default
                  # cargo) and only invoked explicitly via `xtask check-windows`.
                  toolchain = rustPkgs.rust-bin.stable.latest.default.override {
                    targets = [ "x86_64-pc-windows-gnu" ];
                  };
                  cc = rustPkgs.pkgsCross.mingwW64.stdenv.cc;
                in
                {
                  inherit toolchain cc;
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

              # Tooling needed by the CI checks (lint / test / machete / deny /
              # coverage / docs lint).  Kept deliberately lean so the CI `ci`
              # devShell does not build heavy dev-only tools.
              ciRustTools = [
                pkgs.tombi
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
                # FIXME: drop once nixpkgs builds cargo-llvm-cov against the LLVM that
                # rustc 1.99 emits profiles for; its test suite fails on the profraw
                # version mismatch, but the tool works with the toolchain llvm-tools.
                (pkgs.cargo-llvm-cov.overrideAttrs { doCheck = false; })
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
                pkgs.fish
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

              # Extra dev packages provided by mkCheck (includes rustToolchain)
              extraDev = chk.passthru.devPackages or [ ];

              # Library path packages: whatever mkCheck wants + your GL/Wayland bits
              libPkgs =
                (chk.passthru.libPath or [ ])
                ++ [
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
              # on PATH: the mkRustCheck/CI toolchain (no windows-gnu std) and
              # `windowsCheck.toolchain` (with it). PATH order would otherwise
              # pick the wrong one, so `check_windows` invokes this cargo
              # explicitly rather than relying on `which cargo`.
              windowsCheckEnv = pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
                CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = windowsCheck.linker;
                FREMINAL_WINDOWS_CARGO = "${windowsCheck.toolchain}/bin/cargo";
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
              # edit to this one binding.  The date must exist in the locked
              # rust-overlay revision (manifests/nightly/<year>/<date>.nix);
              # if it does not, evaluation fails with a missing-attribute error.
              fuzzNightlyDate = "2026-11-14";
              fuzzToolchain = rustPkgs.rust-bin.nightly.${fuzzNightlyDate}.default;

              # Shared shell builder.  `extraTools` and `extraEnv` are the only
              # axes on which the `default` and `ci` shells differ.
              mkFreminalShell =
                extraTools: extraEnv:
                pkgs.mkShell (
                  {
                    buildInputs = extraDev ++ corePkgs ++ ciRustTools ++ extraTools;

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
              # cross-check env/toolchain.  Used by nightly.yml.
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

              # Fuzzing shell: cargo-fuzz plus a pinned-date nightly
              # toolchain, and on Linux bubblewrap to sandbox fuzz runs.
              #
              # Separate from `default` and `ci` by maintainer decision: fuzzing
              # tooling does not belong in the everyday shell, and a nightly
              # compiler must never be what `cargo` resolves to there.
              #
              # Deliberately NOT built with `mkFreminalShell`.  That builder puts
              # the stable toolchain from `extraDev` (the pre-commit module's
              # devPackages) on PATH, and cargo-fuzz invokes whatever `cargo` is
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
