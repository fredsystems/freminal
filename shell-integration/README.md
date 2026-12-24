<!-- freminal-shell-integration v8 -->

# Freminal Shell Integration

This directory holds the bash, zsh and fish scripts that Freminal loads when it
starts your shell. They report prompts, commands, exit status and the working
directory, so Freminal can show command blocks and gutters and send
notifications. Freminal loads them for you, so you normally never source them
yourself.

The scripts are overwritten at every Freminal launch, so do not edit them. Bash
reads the same startup files it reads without shell integration.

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

If a pane is running another tool's OSC 133 markers (a prompt framework, or a
shell set up by something else), Freminal uses them until its own markers show
up in that pane, and ignores them from then on.

Older versions of these scripts marked prompts with `freminal=1;fid=...`
instead. Freminal still understands that form for this release, so a shell that
was started before an upgrade keeps working; the scripts no longer send it.

The documentation is at <https://freminal.com/docs/shell-integration/>.
