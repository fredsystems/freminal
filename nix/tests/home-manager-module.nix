# Evaluation check for the Home Manager module's generated config.toml.
#
# Home Manager itself is not a flake input, so the module is evaluated with
# `lib.evalModules` against stub declarations of the three Home Manager
# options it writes (`home.packages`, `home.file`, `xdg.configFile`). The
# check then inspects the TOML the module would install.
#
# An unset optional setting must be omitted from the generated file so the
# value built into freminal applies; a set one must be written as given.
{
  pkgs,
  lib,
  module,
}:

let
  homeManagerStubs = {
    options = {
      home.packages = lib.mkOption {
        type = lib.types.listOf lib.types.package;
        default = [ ];
      };
      home.file = lib.mkOption {
        type = lib.types.attrsOf (lib.types.attrsOf lib.types.unspecified);
        default = { };
      };
      xdg.configFile = lib.mkOption {
        type = lib.types.attrsOf (lib.types.attrsOf lib.types.unspecified);
        default = { };
      };
    };
  };

  generatedConfig =
    settings:
    let
      evaluated = lib.evalModules {
        specialArgs = { inherit pkgs; };
        modules = [
          module
          homeManagerStubs
          {
            programs.freminal = {
              enable = true;
              # The stand-in keeps the check from building freminal itself.
              package = pkgs.hello;
              inherit settings;
            };
          }
        ];
      };
      files =
        if pkgs.stdenv.hostPlatform.isDarwin then
          evaluated.config.home.file
        else
          evaluated.config.xdg.configFile;
      path =
        if pkgs.stdenv.hostPlatform.isDarwin then
          "Library/Application Support/Freminal/config.toml"
        else
          "freminal/config.toml";
    in
    files.${path}.source;

  unset = generatedConfig { };

  # Whether the settings fail to evaluate.
  refused = settings: !(builtins.tryEval (generatedConfig settings).drvPath).success;

  sixteen = lib.genList (_: "#808080") 16;
  plainTheme = {
    foreground = "#D8DEE9";
    background = "#1d2129";
    ansi = sixteen;
  };
  withTheme = theme: { custom_themes.mine = plainTheme // theme; };

  customTheme = generatedConfig {
    custom_themes.mine = plainTheme // {
      cursor = "#ff0000";
    };
    theme.dark_name = "mine";
    theme.light_name = "nord";
  };
  noCustomThemes = generatedConfig { custom_themes = { }; };
  noPresets = generatedConfig { presets = { }; };
  # `false` differs from unset, so it must reach the file.
  ligaturesOff = generatedConfig { presets.work.ligatures = false; };
  ligaturesUnset = generatedConfig { presets.work.shell = "/bin/sh"; };

  mustBeRefused = {
    "a typo in theme.dark_name" = withTheme { } // {
      theme.dark_name = "mnie";
    };
    "a typo in theme.light_name" = {
      theme.light_name = "nrod";
    };
    "a typo in theme.name" = {
      theme.name = "nrod";
    };
    "a typo in a preset's dark_theme" = {
      presets.work.dark_theme = "nrod";
    };
    "a typo in a preset's light_theme" = {
      presets.work.light_theme = "nrod";
    };
    "a colour without a hash" = withTheme { foreground = "d8dee9"; };
    "a short colour" = withTheme { cursor = "#fff"; };
    "a colour with trailing text" = withTheme { selection_bg = "#1d2129 "; };
    "a bad ANSI colour" = withTheme { ansi = lib.genList (_: "#80808g") 16; };
    "15 ANSI colours" = withTheme { ansi = lib.take 15 sixteen; };
    "17 ANSI colours" = withTheme { ansi = sixteen ++ [ "#808080" ]; };
    "a theme without a background" = {
      custom_themes.mine = builtins.removeAttrs plainTheme [ "background" ];
    };
    "a blank theme name" = {
      custom_themes." \t" = plainTheme;
    };
    "a blank preset name" = {
      presets." \t".shell = "/bin/sh";
    };
  };

  mustBeAccepted = {
    "built-in themes everywhere" = {
      theme = {
        dark_name = "dracula";
        light_name = "solarized-light";
        name = "nord";
      };
      presets.work = {
        dark_theme = "nord";
        light_theme = "one-light";
      };
    };
    "a custom theme everywhere" = withTheme { } // {
      theme.light_name = "mine";
      theme.name = "mine";
      presets.work = {
        dark_theme = "mine";
        light_theme = "mine";
      };
    };
  };

  wronglyAccepted = builtins.filter (case: !(refused mustBeRefused.${case})) (
    builtins.attrNames mustBeRefused
  );
  wronglyRefused = builtins.filter (case: refused mustBeAccepted.${case}) (
    builtins.attrNames mustBeAccepted
  );
  explicit = generatedConfig {
    scrollback.limit = 20000;
    bell = {
      mode = "both";
      on_command_finished = true;
    };
  };
in
assert lib.assertMsg (wronglyAccepted == [ ]) (
  "these settings must fail to evaluate: " + lib.concatStringsSep ", " wronglyAccepted
);
assert lib.assertMsg (wronglyRefused == [ ]) (
  "these settings must evaluate: " + lib.concatStringsSep ", " wronglyRefused
);
pkgs.runCommand "freminal-home-manager-module-check" { } ''
  for line in '[custom_themes.mine]' 'foreground = "#D8DEE9"' 'cursor = "#ff0000"' \
    'dark_name = "mine"' 'light_name = "nord"'; do
    if ! grep -qxF "$line" ${customTheme}; then
      echo "custom theme config is missing: $line" >&2
      cat ${customTheme} >&2
      exit 1
    fi
  done
  if grep -qE '^(cursor_text|selection_bg|selection_fg)' ${customTheme}; then
    echo "a colour that is not set must be omitted from the generated config:" >&2
    cat ${customTheme} >&2
    exit 1
  fi
  if ! grep -qx '\[custom_themes\]' ${noCustomThemes}; then
    echo "an empty custom_themes must write an empty section:" >&2
    cat ${noCustomThemes} >&2
    exit 1
  fi
  if ! grep -qx '\[presets\]' ${noPresets}; then
    echo "an empty presets must write an empty section:" >&2
    cat ${noPresets} >&2
    exit 1
  fi
  if ! grep -qx 'ligatures = false' ${ligaturesOff}; then
    echo "a preset's ligatures = false must be written:" >&2
    cat ${ligaturesOff} >&2
    exit 1
  fi
  if grep -q 'ligatures' ${ligaturesUnset}; then
    echo "a preset's unset ligatures must be omitted:" >&2
    cat ${ligaturesUnset} >&2
    exit 1
  fi
  if grep -qE 'custom_themes|presets' ${unset}; then
    echo "unset custom_themes and presets must write no section:" >&2
    cat ${unset} >&2
    exit 1
  fi
  if grep -q '^\[scrollback\]' ${unset}; then
    echo "an unset scrollback.limit must be omitted from the generated config:" >&2
    cat ${unset} >&2
    exit 1
  fi
  if grep -q '^\[bell\]' ${unset}; then
    echo "unset bell options must be omitted from the generated config:" >&2
    cat ${unset} >&2
    exit 1
  fi
  for line in 'mode = "both"' 'on_command_finished = true'; do
    if ! grep -qx "$line" ${explicit}; then
      echo "explicit bell option missing from the generated config: $line" >&2
      cat ${explicit} >&2
      exit 1
    fi
  done
  if ! grep -q '^limit = 20000$' ${explicit}; then
    echo "an explicit scrollback.limit must be written to the generated config:" >&2
    cat ${explicit} >&2
    exit 1
  fi
  touch $out
''
