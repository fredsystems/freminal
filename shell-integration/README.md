<!-- freminal-shell-integration v9 -->

# Freminal Shell Integration

This directory holds the bash, zsh and fish scripts that Freminal loads when it
starts your shell. They report prompts, commands, exit status and the working
directory, so Freminal can show command blocks and gutters and send
notifications. Freminal loads them for you, so you normally never source them
yourself.

The scripts are overwritten at every Freminal launch, so do not edit them. Bash
reads the same startup files it reads without shell integration.

For fish, Freminal adds its directory to `XDG_DATA_DIRS` only until the fish
script has run; the script then restores the user's own value (or leaves it
unset), so programs started from fish after startup do not see Freminal's
directory. A
`ZDOTDIR` or `XDG_DATA_DIRS` set in a layout pane's `env` is treated as the
user's own value by zsh and fish. zsh cannot honour a `ZDOTDIR` set by the
global zshenv, because zsh reads that file before this directory's `.zshenv`.

On macOS, the built-in `/bin/bash` as your default shell starts without shell
integration: it ignores the startup mechanism Freminal uses for a login bash.
Install a newer bash (Homebrew or Nix) and make it your shell, or set
`[shell] path = "/bin/bash"` for a non-login shell that does load the
integration.

## Markers

The scripts send the standard OSC 133 prompt markers (`A` prompt start, `B`
prompt end, `C` command start, `D` command finished with its exit status). Each
one carries the option `aid=freminal-<pid>`, where `<pid>` is the shell's
process id, for example `ESC ] 133 ; D ; 0 ; aid=freminal-1234 BEL`. That is how
Freminal knows a marker came from its own integration.

The prompt-start marker (`A`) also asks Freminal to move the shell's cursor when
the user clicks in the prompt. bash and zsh add `cl=line;freminal_move_keys=1`
after the `aid`
(`ESC ] 133 ; A ; aid=freminal-1234 ; cl=line ; freminal_move_keys=1 BEL`).
Freminal then answers a click with a private key pair, `CSI 64976 u` (left) and
`CSI 64977 u` (right), instead of arrow keys. The scripts bind those two
sequences to the shell's own move-only cursor commands, so a click never runs
the user's own Left/Right bindings (accepting an autosuggestion, for example).
Each key moves the cursor by one glyph (a grapheme cluster), which is what
Freminal counts. bash and zsh with `COMBINING_CHARS` do that with their own
`backward-char` / `forward-char`; fish moves with this script's own functions,
which step over one `\X` cluster. A ZWJ emoji sequence takes bash and zsh
two keys. The option is honoured only on markers from these scripts. fish 4.1 and later
add `click_events=1` instead, so Freminal reports the click to fish and fish
places its own cursor; fish 3.1 to 4.0.x use `cl=line;freminal_move_keys=1`
like bash and zsh; older fish gets plain `cl=line` and ordinary arrow keys. The
`[shell_integration] click_to_move_cursor = false` setting turns the feature off
(the default is `true`).

If a pane is running another tool's OSC 133 markers (a prompt framework, or a
shell set up by something else), Freminal uses them until its own markers show
up in that pane, and ignores them from then on.

Older versions of these scripts marked prompts with `freminal=1;fid=...`
instead. Freminal treats that form like another tool's markers, not as its own,
so update any older copy of the scripts you keep yourself, for example in
`FREMINAL_RESOURCES_DIR` or on a remote host.

The documentation is at <https://freminal.com/docs/shell-integration/>.
