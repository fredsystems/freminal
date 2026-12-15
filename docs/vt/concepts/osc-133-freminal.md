# Semantic prompts (OSC 133) in freminal

OSC 133 marks the parts of a shell session a terminal can reason about:
where a prompt starts and ends, where the typed command ends and its output
begins, and when the command finished. The markers themselves come from the
[semantic prompts
proposal](https://gitlab.freedesktop.org/Per_Bothner/specifications/-/blob/master/proposals/semantic-prompts.md).
Setup for your shell is covered in the [shell integration
guide](../../shell-integration.md);
this page covers how freminal's parser treats the markers once they arrive.

## The `freminal=1;fid=` extension

Freminal extends the `A` (prompt start), `B` (prompt end), `C`
(pre-execution) and `D` (command finished) markers with a
`freminal=1;fid=<id>` parameter. A marker without `freminal=1` is silently
dropped by the parser rather than acted on. This matters when more than one
shell-integration layer is active at once (for example WezTerm's, Starship's
or kitty's own): without it, each layer's markers would otherwise produce
their own, duplicate command blocks. The `fid` value is a per-command
correlation id that lets a matching `A`/`D` pair be found directly instead of
by guessing from position in the output. The `P` (prompt property) marker is
accepted from any emitter and does not require `freminal=1`, since it only
carries informational metadata.

## Input-reporting reset on `D`

A `D` marker that closes an open command block — meaning it carries a
`fid` that matches one still open — resets a set of input-reporting modes
that a crashed or killed program can otherwise leave on, so garbage does not
start appearing at the next prompt: mouse tracking and its encoding, focus
reporting, the kitty keyboard protocol flags (on both the primary and
alternate screen), `modifyOtherKeys`, in-band resize reporting, and the
application escape key mode. Bracketed paste, cursor-key mode, keypad mode,
backarrow-key mode and alternate-scroll mode are left untouched, since
programs do not normally forget to restore those. This reset is controlled by
`[shell_integration] reset_input_modes_on_command_end` in the configuration
(on by default); turning it off means a matching `D` leaves every input mode
unchanged, so a mode stays set until the program that set it clears it or the
terminal is fully reset (RIS, `ESC c`, or the Reset Terminal action), which
still returns them all to their defaults. A `D` with no `freminal=1` tag, an unrecognized
`fid`, or no matching open block resets nothing.
