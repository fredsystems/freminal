# Home-manager module for Freminal terminal emulator.
#
# Usage (in your home-manager config):
#
#   imports = [ freminal.homeManagerModules.default ];
#
#   programs.freminal = {
#     enable = true;
#     settings = {
#       font.family = "JetBrainsMono Nerd Font";
#       font.size = 14.0;
#       cursor.shape = "bar";
#       theme.dark_name = "catppuccin-mocha";
#       theme.light_name = "catppuccin-latte";
#       theme.mode = "auto";
#     };
#   };
{ freminal-flake }:
{
  config,
  lib,
  pkgs,
  ...
}:

let
  inherit (lib)
    mkEnableOption
    mkOption
    mkIf
    types
    ;
  cfg = config.programs.freminal;

  # Resolve the package from the flake directly — no overlay required.
  defaultPackage = freminal-flake.packages.${pkgs.stdenv.hostPlatform.system}.freminal;

  # Use pkgs.formats.toml to convert a Nix attrset into a TOML derivation.
  tomlFormat = pkgs.formats.toml { };

  # The characters Rust's `str::trim` removes. freminal refuses to start on a
  # preset name made only of these, so the build refuses it first.
  whitespace = builtins.fromJSON ''
    ["\t", "\n", "\u000b", "\u000c", "\r", " ", "\u0085", "\u00a0", "\u1680",
     "\u2000", "\u2001", "\u2002", "\u2003", "\u2004", "\u2005", "\u2006",
     "\u2007", "\u2008", "\u2009", "\u200a", "\u2028", "\u2029", "\u202f",
     "\u205f", "\u3000"]
  '';
  isBlank = name: builtins.replaceStrings whitespace (map (_: "") whitespace) name == "";

  # The slugs of the built-in themes, sorted. An xtask test compares this list
  # with ALL_THEMES in freminal-common/src/themes.rs.
  themeSlugs = [
    "ayu-dark"
    "ayu-light"
    "catppuccin-frappe"
    "catppuccin-latte"
    "catppuccin-macchiato"
    "catppuccin-mocha"
    "dracula"
    "everforest-dark"
    "everforest-light"
    "ghostty-default"
    "gruvbox-dark"
    "gruvbox-light"
    "kanagawa"
    "material-dark"
    "monokai-pro"
    "nord"
    "one-dark"
    "one-light"
    "rose-pine"
    "rose-pine-dawn"
    "rose-pine-moon"
    "solarized-dark"
    "solarized-light"
    "tokyo-night"
    "tokyo-night-storm"
    "wezterm-default"
    "xterm-default"
  ];

  # freminal refuses to start on a theme it does not know, so the build refuses
  # it first. A custom theme is named by exactly its attribute name.
  knownTheme =
    customThemes: option: value:
    lib.assertMsg
      (
        value == null
        || builtins.elem value themeSlugs
        || (customThemes != null && builtins.hasAttr value customThemes)
      )
      (
        option
        + ": "
        + builtins.toJSON value
        + " is not a theme. Use the slug of a built-in theme ("
        + lib.concatStringsSep ", " themeSlugs
        + "), or define a theme of that name in programs.freminal.settings.custom_themes."
      );

  # A colour as freminal reads it.
  colour = types.strMatching "#[0-9a-fA-F]{6}";

  requiredColour =
    description:
    mkOption {
      type = colour;
      inherit description;
    };

  optionalColour =
    description:
    mkOption {
      type = types.nullOr colour;
      default = null;
      inherit description;
    };

  # The custom themes as they are written to the file. TOML has no null, so
  # colours that are not set are left out.
  writtenCustomThemes =
    themes:
    let
      blank = builtins.filter isBlank (builtins.attrNames themes);
    in
    assert lib.assertMsg (blank == [ ]) (
      "programs.freminal.settings.custom_themes: a theme's name must not be empty or only spaces, but got "
      + lib.concatMapStringsSep ", " builtins.toJSON blank
    );
    lib.mapAttrs (_: lib.filterAttrs (_: value: value != null)) themes;

  # The presets as they are written to the file. TOML has no null, so keys that
  # are not set are left out.
  writtenPresets =
    presets:
    let
      blank = builtins.filter isBlank (builtins.attrNames presets);
    in
    assert lib.assertMsg (blank == [ ]) (
      "programs.freminal.settings.presets: a preset's name must not be empty or only spaces, but got "
      + lib.concatMapStringsSep ", " builtins.toJSON blank
    );
    lib.mapAttrs (
      _: lib.filterAttrs (name: value: value != null && !(name == "env" && value == { }))
    ) presets;

  # Build the full config attrset from the user's settings.
  # We always inject `version = 1` and only include sections that the user
  # has explicitly configured (omitting empty/default subsections keeps the
  # generated file clean).
  configAttrset =
    let
      s = cfg.settings;

      # Only include font section keys that are set.
      fontSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.font)
          family
          size
          ligatures
          line_height
          ;
      };

      cursorSection = {
        inherit (s.cursor)
          shape
          blink
          trail
          trail_duration_ms
          unfocused_style
          ;
      };

      themeSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.theme)
          dark_name
          light_name
          mode
          name
          ;
      };

      # Only include shell section keys that are set.
      shellSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.shell) path term;
      };

      # Only include logging section keys that are set.
      loggingSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.logging) level;
      };

      # Only include scrollback section keys that are set.
      scrollbackSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.scrollback) limit;
      };

      uiSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.ui)
          hide_menu_bar
          background_opacity
          background_image
          background_image_mode
          background_image_opacity
          transparent_background_colors
          auto_detect_urls
          ;
      };

      chromeSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.chrome) profile;
      };

      tabsSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.tabs)
          show_single_tab
          position
          confirm_broadcast
          focus_follows_mouse
          pane_title_bar
          ;
      };

      bellSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.bell) mode on_command_finished;
      };

      securitySection = lib.filterAttrs (_: v: v != null) {
        inherit (s.security)
          allow_clipboard_read
          allow_clipboard_write
          kitty_clipboard_read
          allow_kitty_file_transfer
          kitty_file_transfer
          kitty_file_transfer_password
          allow_window_ops
          password_indicator
          ;
      };

      pasteGuardSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.paste_guard)
          enabled
          multiline
          control_chars
          patterns
          pattern_list
          ;
      };

      closeGuardSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.close_guard)
          enabled
          unknown_blocks
          guard_app_quit
          ;
      };

      tabTitleSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.tab_title) policy separator;
      };

      shellIntegrationSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.shell_integration)
          set_term_program
          sudo_preserve_terminfo
          reset_input_modes_on_command_end
          click_to_move_cursor
          ;
      };

      commandBlocksSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.command_blocks)
          enabled
          show_duration
          duration_threshold_secs
          gutter
          ;
      };

      notificationsSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.notifications)
          enabled
          osc_9
          osc_777
          osc_99
          on_command_finished
          command_finished_threshold_secs
          routing_error
          routing_osc_text
          routing_osc99
          routing_command_finished
          routing_clipboard_copy
          routing_clipboard_remote
          show_resize_overlay
          routing_layout
          routing_recording
          routing_paste_blocked
          routing_config_reload
          routing_kitty_file_images
          routing_held_pane_reset
          routing_program_blocked
          routing_program_done
          routing_program_error
          program_status_attention
          command_finished_template
          osc99_filters
          ;
      };

      progressSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.progress) enabled;
      };

      keyboardSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.keyboard) macos_option_as_alt;
      };

      selectionSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.selection)
          primary_on_select
          middle_click_paste
          word_characters
          word_characters_forward
          ;
      };

      keybindingsSection = s.keybindings;

      presetsSection = s.presets;

      customThemesSection = s.custom_themes;

      shaderSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.shader) path hot_reload;
      };

      startupSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.startup) layout restore_last_session;
      };

      onboardingSection = lib.filterAttrs (_: v: v != null) {
        inherit (s.onboarding) first_run_complete;
      };

      result = {
        version = 1;
        managed_by = "home-manager";
        cursor = cursorSection;
        theme = themeSection;
      }
      // lib.optionalAttrs (fontSection != { }) { font = fontSection; }
      // lib.optionalAttrs (scrollbackSection != { }) { scrollback = scrollbackSection; }
      // lib.optionalAttrs (shellSection != { }) { shell = shellSection; }
      // lib.optionalAttrs (loggingSection != { }) { logging = loggingSection; }
      // lib.optionalAttrs (uiSection != { }) { ui = uiSection; }
      // lib.optionalAttrs (chromeSection != { }) { chrome = chromeSection; }
      // lib.optionalAttrs (shaderSection != { }) { shader = shaderSection; }
      // lib.optionalAttrs (tabsSection != { }) { tabs = tabsSection; }
      // lib.optionalAttrs (bellSection != { }) { bell = bellSection; }
      // lib.optionalAttrs (securitySection != { }) { security = securitySection; }
      // lib.optionalAttrs (pasteGuardSection != { }) { paste_guard = pasteGuardSection; }
      // lib.optionalAttrs (closeGuardSection != { }) { close_guard = closeGuardSection; }
      // lib.optionalAttrs (tabTitleSection != { }) { tab_title = tabTitleSection; }
      // lib.optionalAttrs (shellIntegrationSection != { }) {
        shell_integration = shellIntegrationSection;
      }
      // lib.optionalAttrs (commandBlocksSection != { }) { command_blocks = commandBlocksSection; }
      // lib.optionalAttrs (notificationsSection != { }) { notifications = notificationsSection; }
      // lib.optionalAttrs (progressSection != { }) { progress = progressSection; }
      // lib.optionalAttrs (startupSection != { }) { startup = startupSection; }
      // lib.optionalAttrs (onboardingSection != { }) { onboarding = onboardingSection; }
      // lib.optionalAttrs (keyboardSection != { }) { keyboard = keyboardSection; }
      // lib.optionalAttrs (selectionSection != { }) { selection = selectionSection; }
      // lib.optionalAttrs (keybindingsSection != { }) { keybindings = keybindingsSection; }
      // lib.optionalAttrs (presetsSection != null) { presets = presetsSection; }
      // lib.optionalAttrs (customThemesSection != null) { custom_themes = customThemesSection; };

      knownSettingsTheme =
        key:
        knownTheme customThemesSection ("programs.freminal.settings.theme." + key) (
          themeSection.${key} or null
        );

      knownPresetThemes =
        name:
        let
          knownPresetTheme =
            key:
            knownTheme customThemesSection (
              "programs.freminal.settings.presets." + builtins.toJSON name + "." + key
            ) (presetsSection.${name}.${key} or null);
        in
        knownPresetTheme "dark_theme" && knownPresetTheme "light_theme";
    in
    assert lib.all knownSettingsTheme [
      "dark_name"
      "light_name"
      "name"
    ];
    assert presetsSection == null || lib.all knownPresetThemes (builtins.attrNames presetsSection);
    result;
in
{
  options.programs.freminal = {
    enable = mkEnableOption "Freminal terminal emulator";

    package = mkOption {
      type = types.package;
      default = defaultPackage;
      defaultText = lib.literalExpression "freminal.packages.\${pkgs.stdenv.hostPlatform.system}.freminal";
      description = "The Freminal package to install.";
    };

    settings = {
      font = {
        family = mkOption {
          type = types.nullOr types.str;
          default = null;
          description = ''
            Primary terminal font family.
            When null, the bundled CaskaydiaCove Nerd Font is used.
          '';
        };

        size = mkOption {
          type = types.nullOr (types.addCheck types.float (x: x >= 4.0 && x <= 96.0));
          default = null;
          description = "Font size in points (4.0–96.0). Null uses the default (12.0).";
        };

        ligatures = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Enable OpenType ligatures (liga, clig, calt).
            Null uses the default (true).
          '';
        };

        line_height = mkOption {
          type = types.nullOr (types.addCheck types.float (x: x >= 1.0 && x <= 2.0));
          default = null;
          description = ''
            Line-height multiplier applied to the font's ascent + descent to
            set the row pitch (1.0–2.0). Values above 1.0 add leading between
            rows. Null uses the default (1.05).
          '';
        };
      };

      cursor = {
        shape = mkOption {
          type = types.enum [
            "block"
            "underline"
            "bar"
          ];
          default = "block";
          description = "Cursor shape: block, underline, or bar.";
        };

        blink = mkOption {
          type = types.bool;
          default = true;
          description = "Whether the cursor should blink.";
        };

        trail = mkOption {
          type = types.bool;
          default = false;
          description = "Enable smooth cursor trail animation.";
        };

        trail_duration_ms = mkOption {
          type = types.ints.unsigned;
          default = 150;
          description = "Duration of the cursor trail animation in milliseconds.";
        };

        unfocused_style = mkOption {
          type = types.enum [
            "hollow"
            "unchanged"
            "hidden"
          ];
          default = "hollow";
          description = ''
            How the cursor is drawn in an inactive pane or an unfocused window:
            hollow (steady hollow block), unchanged (the application's shape,
            solid but steady), or hidden (no cursor).
          '';
        };
      };

      theme = {
        dark_name = mkOption {
          type = types.str;
          default = "catppuccin-mocha";
          description = ''
            Dark theme (used when mode = "dark" or as the dark variant for
            "auto"): the slug of a built-in theme, or a name from custom_themes.
          '';
        };

        light_name = mkOption {
          type = types.str;
          default = "catppuccin-latte";
          description = ''
            Light theme (used when mode = "light" or as the light variant for
            "auto"): the slug of a built-in theme, or a name from custom_themes.
          '';
        };

        mode = mkOption {
          type = types.enum [
            "dark"
            "light"
            "auto"
          ];
          default = "dark";
          description = ''
            How to select between dark_name and light_name.
            "dark" always uses dark_name; "light" always uses light_name;
            "auto" follows the OS light/dark preference.
          '';
        };

        name = mkOption {
          # Deprecated alias for dark_name.  Kept for backward compatibility.
          type = types.nullOr types.str;
          default = null;
          description = ''
            Deprecated. Use dark_name instead.
            When set, this value is written as the TOML `name` field for
            backward compatibility with older Freminal versions.
          '';
        };
      };

      shell = {
        path = mkOption {
          type = types.nullOr types.str;
          default = null;
          description = ''
            Default shell to launch.
            When null, the system default shell is used.
          '';
        };
        term = mkOption {
          type = types.nullOr types.str;
          default = null;
          description = ''
            The TERM value advertised to programs run in a pane.
            When null, the default is "xterm-freminal" ("xterm-256color" on
            Windows). Must be non-empty, contain no whitespace, control
            characters or "/", and be at most 128 bytes; an invalid value is
            ignored with a warning. A TERM in a layout or pane env overrides it.
          '';
        };
      };

      logging = {
        level = mkOption {
          type = types.nullOr (
            types.enum [
              "trace"
              "debug"
              "info"
              "warn"
              "error"
            ]
          );
          default = null;
          description = ''
            Log level for file output.
            Null uses the default ("info").
          '';
        };
      };

      scrollback = {
        limit = mkOption {
          type = types.nullOr (types.ints.between 1 100000);
          default = null;
          description = ''
            Maximum number of scrollback lines (1–100000).
            Null uses the default (10000).
          '';
        };
      };

      ui = {
        hide_menu_bar = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Hide the menu bar at the top of the window.
            Null uses the default (false).
          '';
        };

        background_opacity = mkOption {
          type = types.nullOr (types.addCheck types.float (x: x >= 0.0 && x <= 1.0));
          default = null;
          description = ''
            Background opacity (0.0 = fully transparent, 1.0 = fully opaque).
            Null uses the default (1.0).
          '';
        };

        background_image = mkOption {
          type = types.nullOr types.str;
          default = null;
          description = ''
            Path to a background image displayed behind the terminal grid.
            Supports PNG, JPEG, and WebP. Null disables the background image.
          '';
        };

        background_image_mode = mkOption {
          type = types.nullOr (
            types.enum [
              "fill"
              "fit"
              "cover"
              "tile"
            ]
          );
          default = null;
          description = ''
            How to fit the background image within the terminal viewport.
            "fill" stretches to fill (ignores aspect ratio);
            "fit" letterboxes (preserves aspect ratio, may show empty areas);
            "cover" crops to fill (preserves aspect ratio, default);
            "tile" repeats the image.
            Null uses the default ("cover").
          '';
        };

        background_image_opacity = mkOption {
          type = types.nullOr (types.addCheck types.float (x: x >= 0.0 && x <= 1.0));
          default = null;
          description = ''
            Opacity of the background image (0.0–1.0). Applied on top of the
            image itself; background_opacity then layers over that.
            Null uses the default (0.5).
          '';
        };

        transparent_background_colors = mkOption {
          type = types.nullOr (types.listOf types.str);
          default = null;
          example = [
            "red@0.5"
            "#00ff00@0.3"
          ];
          description = ''
            Background colours drawn semi-transparent. Each entry is
            "color@opacity" as in kitty; without "@opacity" the colour
            follows background_opacity. A cell whose background is exactly one
            of these colours is drawn with that opacity, which only shows
            while background_opacity is below 1.0. At most 7 colours are used,
            filling slots 1 to 7 in order; a colour listed again replaces the
            earlier entry's opacity in its slot, and an entry that is not a
            colour, or whose opacity is not a number, is ignored with a
            warning.
            Null uses the default (no colours).
          '';
        };

        auto_detect_urls = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Detect plain URLs (http, https, file, ftp, mailto) in terminal
            output and make them clickable, in addition to OSC 8 hyperlinks.
            An OSC 8 link wins where it overlaps a detected URL.
            Null uses the default (true).
          '';
        };
      };

      chrome = {
        profile = mkOption {
          type = types.nullOr (
            types.enum [
              "modern"
              "retro"
            ]
          );
          default = null;
          description = ''
            Visual style profile for the non-terminal chrome (menu bar, tabs,
            modals, dialogs, toasts). "modern" uses rounded corners, soft
            borders, roomier spacing, and sans-serif text; "retro" uses
            square corners, crisp borders, denser spacing, and text in the
            terminal font. Toasts use the terminal font under both. Both are
            fully theme-driven.
            Null uses the default ("modern").
          '';
        };
      };

      shader = {
        path = mkOption {
          type = types.nullOr types.str;
          default = null;
          description = ''
            Path to a custom GLSL fragment shader for post-processing.
            The shader receives these uniforms:
              uniform sampler2D u_terminal  — the terminal framebuffer texture
              uniform vec2      u_resolution — window size in pixels
              uniform float     u_time       — elapsed time in seconds
            The texture is the size of the window, and its 0..1 coordinates
            span the window. Only the terminal area of the output is drawn.
            Null disables the post-processing pass (default — no FBO overhead).
          '';
        };

        hot_reload = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, reload and recompile the shader automatically when the
            file on disk changes.
            Null uses the default (true).
          '';
        };
      };

      tabs = {
        show_single_tab = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Whether to show the tab bar when only one tab is open.
            Null uses the default (false).
          '';
        };

        position = mkOption {
          type = types.nullOr (
            types.enum [
              "top"
              "bottom"
            ]
          );
          default = null;
          description = ''
            Position of the tab bar: "top" or "bottom".
            Null uses the default ("top").
          '';
        };

        confirm_broadcast = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Whether enabling broadcast input (sending keystrokes to every
            pane in a tab) requires a confirmation dialog the first time it
            is turned on for a tab. Null uses the default (false).
          '';
        };

        focus_follows_mouse = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Whether keyboard focus follows the mouse across split panes.
            When true, mousing into a pane focuses it without a click; when
            false, panes are focused only by clicking. Tab switching is
            always click-to-focus. Null uses the default (true).
          '';
        };

        pane_title_bar = mkOption {
          type = types.nullOr (
            types.enum [
              "never"
              "split"
            ]
          );
          default = null;
          description = ''
            Which panes have a title bar, showing the pane's title, or the
            name of its folder when it has no title. The bar takes one row
            from each pane that has one. "never": no pane has one; "split":
            each pane of a tab that shows more than one pane has one, and a
            lone or zoomed pane has none. Null uses the default ("split").
          '';
        };
      };

      bell = {
        mode = mkOption {
          type = types.nullOr (
            types.enum [
              "visual"
              "none"
              "audio"
              "both"
            ]
          );
          default = null;
          description = ''
            How the terminal responds to a bell character.
            "visual" flashes the terminal area; "none" ignores it; "audio"
            plays the system beep; "both" flashes and beeps.
            Null uses the default ("visual").
          '';
        };

        on_command_finished = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, ring the bell (using the configured mode) when a
            command finishes (OSC 133 D), even if the program emitted no
            bell character.
            Null uses the default (false).
          '';
        };
      };

      security = {
        allow_clipboard_read = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Allow applications to read the system clipboard via OSC 52 query.
            When true, OSC 52 queries return the clipboard contents base64-encoded.
            Null uses the default (false).
          '';
        };

        allow_clipboard_write = mkOption {
          type = types.nullOr (
            types.enum [
              "active_pane"
              "all"
              "off"
            ]
          );
          default = null;
          description = ''
            Which panes may write the system clipboard via OSC 52.
            "active_pane" honours writes only from the active pane of the
            focused window; "all" honours writes from every pane, including
            background tabs; "off" never honours writes. A write whose decoded
            payload exceeds 1 MiB is always dropped.
            Null uses the default ("active_pane").
          '';
        };

        kitty_clipboard_read = mkOption {
          type = types.nullOr (
            types.enum [
              "ask"
              "off"
            ]
          );
          default = null;
          description = ''
            Whether applications may read the system clipboard through the
            kitty clipboard protocol (OSC 5522). "ask" prompts before each
            read unless it is already authorized, by an "allow for this
            session" grant (for a password and a clipboard or selection) or by
            a paste event's one-time password; "off" refuses every read.
            Listing the data types the clipboard holds never prompts.
            Independent of
            allow_clipboard_read, which covers OSC 52 only.
            Null uses the default ("ask").
          '';
        };

        allow_kitty_file_transfer = mkOption {
          type = types.nullOr (
            types.either types.bool (
              types.enum [
                "allow"
                "ask"
                "deny"
              ]
            )
          );
          default = null;
          description = ''
            Whether programs may make the terminal read image files and shared
            memory objects via the kitty graphics protocol (t=f, t=t, t=s).
            "allow" reads them without asking; "ask" asks before reading one;
            "deny" refuses every one. With
            "allow", any program writing to the terminal, including a remote
            host over ssh, can make the terminal read (and for t=t and t=s,
            remove) a path of its choosing and probe the reply to learn whether
            it succeeded. Direct transmission (t=d) is never affected.
            The old values true and false are still accepted and mean "allow"
            and "deny".
            Null uses the default ("ask").
          '';
        };

        kitty_file_transfer = mkOption {
          type = types.nullOr (
            types.enum [
              "off"
              "ask"
            ]
          );
          default = null;
          description = ''
            Whether programs may copy files to or from this machine with the
            kitty file-transfer protocol (OSC 5113). "off" refuses every
            transfer without asking; "ask" asks before each transfer and
            performs it only if you agree. Separate from
            allow_kitty_file_transfer, which only governs the graphics
            protocol's file and shared-memory image transmission.
            Null uses the default ("off").
          '';
        };

        kitty_file_transfer_password = mkOption {
          type = types.nullOr types.str;
          default = null;
          description = ''
            A password that lets a file transfer skip the confirmation prompt
            when the program supplies the same password. It has an effect only
            when kitty_file_transfer is "ask". WARNING: setting this option
            writes the password into the generated config.toml, a read-only
            link into the world-readable Nix store, so any local user can
            read it. Do not reuse a password that matters elsewhere. To keep
            it out of the store, leave this null and point the
            FREMINAL_CONFIG environment variable at a file outside the store,
            for example one managed by sops-nix or agenix, that holds a
            complete [security] section. A later file's section replaces an
            earlier one whole, so that file must repeat every other
            [security] setting you want to keep. This module marks the
            configuration as managed, so the Settings window opens read-only
            and never saves: it does not copy a password from that file into
            another one.
            Null leaves it unset (every transfer asks).
          '';
        };

        allow_window_ops = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Allow applications to change the window through XTWINOPS escape
            sequences: minimize, de-iconify, move, resize (pixels or
            characters), maximize/restore and full-screen. Equivalent to
            xterm's allowWindowOps. When true, any program writing to the
            terminal, including a remote host over ssh, can move, resize or
            full-screen your window. Resize and move targets are clamped to
            the monitor size, or to a fixed 16384 px extent when the monitor
            is unknown. Report-only
            queries (window size, position, state, title) and title push/pop
            are unaffected.
            Null uses the default (false).
          '';
        };

        password_indicator = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Show a lock icon in the tab bar when the foreground process
            disables terminal echo (for example a password prompt from sudo,
            ssh or passwd).
            Null uses the default (true).
          '';
        };
      };

      paste_guard = {
        enabled = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Master switch for the paste guard. When false, no paste is ever
            intercepted regardless of the per-trigger toggles below.
            Null uses the default (true).
          '';
        };

        multiline = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Confirm any paste containing a newline.
            Null uses the default (true).
          '';
        };

        control_chars = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Confirm any paste containing control characters (ESC, BEL, etc.)
            other than the newline covered by multiline and the bracketed-paste
            markers Freminal wraps the payload with.
            Null uses the default (true).
          '';
        };

        patterns = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, additionally match the payload against pattern_list and
            escalate the warning when a dangerous pattern is found.
            Null uses the default (true).
          '';
        };

        pattern_list = mkOption {
          type = types.nullOr (types.listOf types.str);
          default = null;
          description = ''
            Regex patterns (Rust regex syntax) treated as dangerous. Matched
            only when patterns is true. Malformed patterns are reported and
            skipped at match time.
            Null uses the default dangerous-command pattern set.
          '';
        };
      };

      close_guard = {
        enabled = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Master switch for the close-on-running-command guard. When true,
            closing a pane / tab / window that contains a running foreground
            command (per OSC 133 markers) shows a confirmation dialog, and so
            does loading a layout into a window that contains one.
            Null uses the default (true).
          '';
        };

        unknown_blocks = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, also ask about panes whose command status is unknown
            (no OSC 133 markers ever received).
            Null uses the default (false).
          '';
        };

        guard_app_quit = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, Quit All (which closes every window) runs the close
            guard for each window. When false, Quit All closes every window
            without asking. Quit closes only its own window and is always
            guarded like any window close.
            Null uses the default (true).
          '';
        };
      };

      tab_title = {
        policy = mkOption {
          type = types.nullOr (
            types.enum [
              "prefix"
              "suffix"
              "custom_wins"
              "osc_wins"
            ]
          );
          default = null;
          description = ''
            How a user-assigned custom tab name combines with a shell-set
            (OSC 0/2) title.
            "prefix"      shows "{custom}{separator}{osc}";
            "suffix"      shows "{osc}{separator}{custom}";
            "custom_wins" shows only the custom name when set;
            "osc_wins"    lets the shell title clear the custom name.
            Null uses the default ("prefix").
          '';
        };

        separator = mkOption {
          type = types.nullOr types.str;
          default = null;
          description = ''
            Separator inserted between the custom name and the shell title
            under the "prefix"/"suffix" policies.
            Null uses the default (": ").
          '';
        };
      };

      shell_integration = {
        set_term_program = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, Freminal sets TERM_PROGRAM=freminal and
            TERM_PROGRAM_VERSION in the PTY environment and injects its
            shell-integration scripts (OSC 133 command blocks, OSC 7 cwd).
            Null uses the default (true).
          '';
        };
        sudo_preserve_terminfo = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, the bundled bash, zsh and fish integrations wrap sudo so
            it keeps TERMINFO (sudo --preserve-env=TERMINFO ...), except for
            sudo -e / --edit (sudoedit), which is called unchanged. On by
            default, unlike Ghostty where it is opt-in: a sudoers policy that
            forbids preserving the environment makes sudo refuse the command,
            in which case set this to false. Requires set_term_program.
            Null uses the default (true).
          '';
        };
        reset_input_modes_on_command_end = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, a shell-integration command-end marker (OSC 133 D
            carrying Freminal's own tag) that closes an open command block
            turns off the input-reporting modes a crashed or killed program can
            leave on: mouse tracking and encoding, focus reporting, the kitty
            keyboard flags, modifyOtherKeys, in-band resize and the application
            escape key. Bracketed paste, DECCKM, keypad mode, DECBKM and
            alternate scroll are left alone. Does not depend on
            set_term_program.
            Null uses the default (true).
          '';
        };
        click_to_move_cursor = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, clicking in a shell prompt's input line moves the
            shell's cursor there, for prompts whose shell asks for it through
            OSC 133 (the cl= option on the prompt marker, or kitty's
            click_events= which fish 4.1 and later sends). Takes a plain left
            click with no modifier keys while mouse reporting is off, and
            applies immediately.
            Null uses the default (true).
          '';
        };
      };

      command_blocks = {
        enabled = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Master switch for OSC 133 command-block visualization. When false,
            markers are still parsed but no gutters, duration overlays, or
            fold/collapse affordances appear.
            Null uses the default (true).
          '';
        };

        show_duration = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Display the duration of long-running commands next to the gutter.
            Null uses the default (true).
          '';
        };

        duration_threshold_secs = mkOption {
          type = types.nullOr types.float;
          default = null;
          description = ''
            Minimum command duration (seconds) before a duration label is
            rendered, to avoid flicker on fast commands.
            Null uses the default (2.0).
          '';
        };

        gutter = mkOption {
          type = types.nullOr (
            types.enum [
              "left"
              "off"
            ]
          );
          default = null;
          description = ''
            Where the per-command status gutter is drawn. "left" reserves a
            thin colored strip on the left edge; "off" disables it.
            Null uses the default ("left").
          '';
        };
      };

      notifications = {
        enabled = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Master switch for the notification system. When false, no
            notifications (toast or desktop) are produced.
            Null uses the default (false — opt-in).
          '';
        };

        osc_9 = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, OSC 9 (iTerm2/WezTerm) text payloads create
            notifications.
            Null uses the default (true).
          '';
        };

        osc_777 = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, OSC 777 ("notify;TITLE;BODY", urxvt) payloads create
            notifications.
            Null uses the default (true).
          '';
        };

        osc_99 = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, OSC 99 (kitty stateful) notifications are honoured.
            Null uses the default (true).
          '';
        };

        on_command_finished = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, an OSC 133 D (command finished) event fires a
            notification.
            Null uses the default (true).
          '';
        };

        command_finished_threshold_secs = mkOption {
          type = types.nullOr types.float;
          default = null;
          description = ''
            Minimum command duration (seconds) before a command-finished
            notification fires, to avoid spamming on fast commands.
            Null uses the default (10.0).
          '';
        };

        routing_error = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "system"
              "both"
              "system_when_unfocused"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for error-category notifications: "toast" (in-app only),
            "system" (desktop only), "both", "system_when_unfocused"
            (desktop when unfocused, toast when focused), or "disabled"
            (suppress this category entirely).
            Null uses the default ("both").
          '';
        };

        routing_osc_text = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "system"
              "both"
              "system_when_unfocused"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for OSC 9 (iTerm2/WezTerm) and OSC 777
            ("notify;TITLE;BODY", urxvt) text notifications (see
            routing_error for the value meanings).
            Null uses the default ("toast").
          '';
        };

        routing_osc99 = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "system"
              "both"
              "system_when_unfocused"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for OSC 99 (kitty stateful) notifications (see
            routing_error for the value meanings).
            Null uses the default ("both").
          '';
        };

        routing_command_finished = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "system"
              "both"
              "system_when_unfocused"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for command-finished notifications (see routing_error for
            the value meanings).
            Null uses the default ("system_when_unfocused").
          '';
        };

        routing_clipboard_copy = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for the "copied to clipboard" toast (local Ctrl+C /
            menu Copy): "toast" (in-app only) or "disabled" (suppress).
            Null uses the default ("toast").
          '';
        };

        routing_clipboard_remote = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for the OSC 52 remote-clipboard toast (an application
            wrote to, or was blocked from reading, the clipboard): "toast"
            (in-app only) or "disabled" (suppress).
            Null uses the default ("toast").
          '';
        };

        show_resize_overlay = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Show a transient cols×rows overlay while resizing the OS window
            (not on split-border / pane-border drags).
            Null uses the default (true).
          '';
        };

        routing_layout = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for the layout saved/loaded toast: "toast" (in-app
            only) or "disabled" (suppress).
            Null uses the default ("toast").
          '';
        };

        routing_recording = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for the recording started/stopped/failed toast: "toast"
            (in-app only) or "disabled" (suppress).
            Null uses the default ("toast").
          '';
        };

        routing_paste_blocked = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for the "paste blocked" toast (smart-paste guard):
            "toast" (in-app only) or "disabled" (suppress).
            Null uses the default ("toast").
          '';
        };

        routing_config_reload = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for the "config reloaded" toast: "toast" (in-app only)
            or "disabled" (suppress).
            Null uses the default ("toast").
          '';
        };

        routing_kitty_file_images = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for the toast shown when images a program sent as files
            or shared memory were blocked in a pane: "toast" (in-app only)
            or "disabled" (suppress).
            Null uses the default ("toast").
          '';
        };

        routing_held_pane_reset = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for the toast shown when Reset Terminal is used in a pane
            whose program has exited: "toast" (in-app only) or "disabled"
            (suppress).
            Null uses the default ("toast").
          '';
        };

        routing_program_blocked = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "system"
              "both"
              "system_when_unfocused"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for the notification shown when a program running in the
            terminal reports that it is blocked waiting for you and you are
            not looking at its pane. Obeys `enabled`.
            Null uses the default ("system_when_unfocused").
          '';
        };

        routing_program_done = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "system"
              "both"
              "system_when_unfocused"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for the notification shown when a program running in the
            terminal reports that it is done and you are not looking at its
            pane. Obeys `enabled`.
            Null uses the default ("disabled").
          '';
        };

        routing_program_error = mkOption {
          type = types.nullOr (
            types.enum [
              "toast"
              "system"
              "both"
              "system_when_unfocused"
              "disabled"
            ]
          );
          default = null;
          description = ''
            Routing for the notification shown when a program running in the
            terminal reports that it failed and you are not looking at its
            pane. Obeys `enabled`.
            Null uses the default ("system_when_unfocused").
          '';
        };

        program_status_attention = mkOption {
          type = types.nullOr (
            types.enum [
              "blocked"
              "blocked_or_error"
              "off"
            ]
          );
          default = null;
          description = ''
            Ask the window manager for attention (a taskbar flash or an
            urgent workspace marker) when a program running in the terminal
            reports that it is blocked (or, with "blocked_or_error", failed)
            while you are not looking at its pane and the window is unfocused
            or minimised. At most once every 10 seconds per pane, shared with
            that pane's notifications. Values: "blocked", "blocked_or_error",
            "off". Does not depend on `enabled`.
            Null uses the default ("blocked").
          '';
        };

        command_finished_template = mkOption {
          type = types.nullOr types.str;
          default = null;
          description = ''
            Template for the body of command-finished notifications.
            Tokens: {command} (the command text, or "Command" if it scrolled
            away), {duration} (human-readable elapsed time, e.g. "3s" or
            "2m15s"), {exit_code} (the numeric exit code, or "?" if the shell
            omitted it), {cwd} (the working directory at prompt start, or
            empty), and {tab_name} (the display name of the tab the command
            ran in).
            Null uses the default ("{command} finished in {duration} (exit {exit_code})").
          '';
        };

        osc99_filters = mkOption {
          type = types.nullOr (types.listOf types.str);
          default = null;
          description = ''
            Filters for OSC 99 (kitty stateful) notifications, one rule per
            entry. A rule is either "all" (matches every notification) or
            "location:regex", where location is "title", "body", "app" (the
            application name) or "type" (matches if any of the notification's
            types matches). The regex is a Rust regular expression searched
            within the field; matching is case-sensitive, so prefix the
            pattern with (?i) to ignore case. A notification matching any
            rule is dropped silently, with no reply. Invalid rules are logged
            and ignored.
            Null uses the default (no filters).
          '';
        };
      };

      progress = {
        enabled = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Whether the per-pane OSC 9;4 progress indicator is drawn.
            Recognition and parsing of OSC 9;4 progress reports is
            unconditional regardless of this setting; it only gates display.
            Null uses the default (true).
          '';
        };
      };

      startup = {
        layout = mkOption {
          type = types.nullOr types.str;
          default = null;
          description = ''
            Name or path of a layout file to load on startup.
            If a plain name (no path separators), Freminal looks for
            ~/.config/freminal/layouts/<name>.toml.
            Overridden by the --layout CLI flag.
            Null uses the default (single pane, no layout).
          '';
        };

        restore_last_session = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When true, Freminal saves the current layout on exit and restores
            it on the next launch (unless --layout is given on the CLI).
            Null uses the default (false).
          '';
        };
      };

      onboarding = {
        first_run_complete = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            When false (or unset), Freminal shows the first-run welcome
            overlay on launch. It is automatically set to true once the user
            skips or completes the overlay. Users can re-trigger the overlay
            at any time via Help -> Show Welcome.
            Null uses the default (false).
          '';
        };
      };

      keyboard = {
        macos_option_as_alt = mkOption {
          type = types.nullOr (
            types.enum [
              "none"
              "left"
              "right"
              "both"
            ]
          );
          default = null;
          description = ''
            Which macOS Option keys act as Alt for terminal input, instead of
            composing characters (Option+B then sends ESC b rather than typing
            a special character). "none" leaves both Option keys composing;
            "left" or "right" makes only that Option key act as Alt; "both"
            makes both act as Alt. An Option key acting as Alt can no longer
            type characters that need it. Ignored on other platforms.
            Null uses the default ("none").
          '';
        };
      };

      selection = {
        primary_on_select = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Whether finishing a text selection also publishes it as the
            X11/Wayland PRIMARY selection, so other programs can middle-click
            paste it. Has no effect on macOS or Windows.
            Null uses the default (true).
          '';
        };

        middle_click_paste = mkOption {
          type = types.nullOr types.bool;
          default = null;
          description = ''
            Whether a middle-click pastes the X11/Wayland PRIMARY selection
            into the terminal. Has no effect on macOS or Windows.
            Null uses the default (true).
          '';
        };

        word_characters = mkOption {
          type = types.nullOr types.str;
          default = null;
          description = ''
            Characters, besides letters and numbers, that a double-click
            treats as part of a word. A ":" directly followed by "//" also
            stays in the word. At most 256 distinct characters are used.
            Null uses the default ("@-./_~?&=%+#").
          '';
        };

        word_characters_forward = mkOption {
          type = types.nullOr types.str;
          default = null;
          description = ''
            Characters that are part of a word to the right of the clicked
            character and on the lines below it. When not empty this replaces
            word_characters there; empty means word_characters applies in both
            directions. Null uses the default (empty).
          '';
        };
      };

      keybindings = mkOption {
        type = types.attrsOf (types.either types.str (types.listOf types.str));
        default = { };
        example = lib.literalExpression ''
          {
            copy = [ "Ctrl+Shift+C" "Ctrl+Insert" ];
            paste = "Ctrl+Shift+V";
            new_tab = "Ctrl+Shift+T";
            zoom_in = [ "Ctrl+Equals" "Ctrl+Plus" ];
          }
        '';
        description = ''
          Key binding overrides. Each key is an action name (snake_case) and
          each value is a combo string like "Ctrl+Shift+T" or a list of
          them. Set a value to "", "none" or [ ] to unbind an action. What
          you set replaces the action's default: list the default too to
          keep it. Actions you leave out keep their defaults.

          If the same combo is set for two actions, the action whose name
          comes first in the alphabet gets it, and the other does not go
          back to its default.

          Every action, with its default shortcut, is listed in the
          keybindings reference: https://freminal.com/docs/keybindings/
        '';
      };

      custom_themes = mkOption {
        type = types.nullOr (
          types.attrsOf (
            types.submodule {
              options = {
                foreground = requiredColour "The text colour, written \"#rrggbb\".";
                background = requiredColour "The background colour, written \"#rrggbb\".";
                ansi = mkOption {
                  type = types.addCheck (types.listOf colour) (colours: builtins.length colours == 16);
                  description = ''
                    The 16 ANSI colours, each written "#rrggbb": black, red, green,
                    yellow, blue, magenta, cyan and white, then the bright form of
                    each in the same order.
                  '';
                };
                cursor = optionalColour "The colour of the cursor. Null uses the text colour.";
                cursor_text = optionalColour ''
                  The colour of the text under the cursor. Null uses the background
                  colour, or a readable one where that cannot be read on the cursor.
                '';
                selection_bg = optionalColour ''
                  The background colour of selected text. Null derives one from the
                  text and background colours.
                '';
                selection_fg = optionalColour ''
                  The colour of selected text. Null uses one that can be read on
                  the selection background.
                '';
              };
            }
          )
        );
        default = null;
        apply = themes: if themes == null then null else writtenCustomThemes themes;
        example = lib.literalExpression ''
          {
            my-theme = {
              foreground = "#d8dee9";
              background = "#1d2129";
              ansi = [
                "#3b4252" "#bf616a" "#a3be8c" "#ebcb8b"
                "#81a1c1" "#b48ead" "#88c0d0" "#e5e9f0"
                "#4c566a" "#d06f79" "#b1d196" "#f0d399"
                "#8cafd2" "#c895bf" "#93ccdc" "#eceff4"
              ];
            };
          }
        '';
        description = ''
          Colour themes of your own. Each attribute name is a theme's name, which
          must not be blank, and is used in theme.dark_name, theme.light_name or a
          preset by exactly that spelling. A theme named as a built-in theme's
          slug is used in place of the built-in one.

          Null, the default, writes no [custom_themes] section, so themes from a
          configuration file freminal reads before this one stay in force (though
          they cannot be named by the options here). An empty set writes an empty
          section, which replaces theirs: there are then no custom themes.
        '';
      };

      presets = mkOption {
        type = types.nullOr (
          types.attrsOf (
            types.submodule {
              options = {
                dark_theme = mkOption {
                  type = types.nullOr types.str;
                  default = null;
                  description = ''
                    The colour theme used when the dark theme applies: the slug of
                    a built-in theme or a name from custom_themes, as for
                    theme.dark_name. Null keeps the global setting.
                  '';
                };

                light_theme = mkOption {
                  type = types.nullOr types.str;
                  default = null;
                  description = ''
                    The colour theme used when the light theme applies: the slug of
                    a built-in theme or a name from custom_themes, as for
                    theme.light_name. Null keeps the global setting.
                  '';
                };

                bell = mkOption {
                  type = types.nullOr (
                    types.enum [
                      "visual"
                      "none"
                      "audio"
                      "both"
                    ]
                  );
                  default = null;
                  description = ''
                    What happens when a program rings the terminal bell, with the
                    same values as bell.mode. Null keeps the global setting.
                  '';
                };

                ligatures = mkOption {
                  type = types.nullOr types.bool;
                  default = null;
                  description = ''
                    Whether font ligatures are drawn (multi-character symbols
                    such as -> and !=), as for font.ligatures. Null keeps the
                    global setting.
                  '';
                };

                shell = mkOption {
                  type = types.nullOr types.str;
                  default = null;
                  description = ''
                    The path of the shell program to start. Null keeps the global
                    setting.
                  '';
                };

                command = mkOption {
                  type = types.nullOr types.str;
                  default = null;
                  description = ''
                    A command that is typed into the shell once it has started.
                    Null types nothing.
                  '';
                };

                env = mkOption {
                  type = types.attrsOf types.str;
                  default = { };
                  description = ''
                    Extra environment variables for the pane, as names to strings.

                    WARNING: a value set here is written into the generated
                    config.toml, a read-only link into the world-readable Nix
                    store, so every user of the machine can read it. Do not put a
                    secret here. Instead, keep it in a file outside the store (for
                    example one managed by sops-nix or agenix) and point the
                    FREMINAL_CONFIG environment variable at that file. That file's
                    [presets] replaces the one from Nix whole, so it must hold
                    EVERY preset you want, not only the ones with secrets.
                  '';
                };
              };
            }
          )
        );
        default = null;
        apply = presets: if presets == null then null else writtenPresets presets;
        example = lib.literalExpression ''
          {
            work = {
              shell = "/run/current-system/sw/bin/zsh";
              command = "ssh build-host";
              env.AWS_PROFILE = "work";
              bell = "none";
              ligatures = false;
              dark_theme = "dracula";
              light_theme = "catppuccin-latte";
            };
          }
        '';
        description = ''
          Named bundles of settings that a pane can be opened with. Each
          attribute name is a preset's name, which must not be blank. Every key
          of a preset is optional.

          Null, the default, writes no [presets] section, so presets from a
          configuration file freminal reads before this one stay in force. An
          empty set writes an empty section, which replaces theirs: there are
          then no presets.

          WARNING: everything set here is written to the world-readable Nix
          store, so do not put a secret here (see env). If you keep presets in a
          file named by the FREMINAL_CONFIG environment variable instead, that
          file's [presets] replaces the one from Nix whole, so it must hold
          EVERY preset you want.
        '';
      };
    };
  };

  config = mkIf cfg.enable {
    home.packages = [ cfg.package ];

    # On Linux, Freminal reads $XDG_CONFIG_HOME/freminal/config.toml.
    # On macOS, it reads ~/Library/Application Support/Freminal/config.toml.
    xdg.configFile."freminal/config.toml" = lib.mkIf (!pkgs.stdenv.hostPlatform.isDarwin) {
      source = tomlFormat.generate "freminal-config" configAttrset;
    };
    home.file."Library/Application Support/Freminal/config.toml" =
      lib.mkIf pkgs.stdenv.hostPlatform.isDarwin
        {
          source = tomlFormat.generate "freminal-config" configAttrset;
        };

    # On macOS, Home Manager automatically copies .app bundles from
    # home.packages into ~/Applications/Home Manager Apps/. No custom
    # activation script is needed.
  };
}
