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
  explicit = generatedConfig {
    scrollback.limit = 20000;
    bell = {
      mode = "both";
      on_command_finished = true;
    };
  };
in
pkgs.runCommand "freminal-home-manager-module-check" { } ''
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
