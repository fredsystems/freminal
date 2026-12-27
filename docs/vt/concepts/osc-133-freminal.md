# Semantic prompts (OSC 133) in freminal

OSC 133 marks the parts of a shell session a terminal can reason about:
where a prompt starts and ends, where the typed command ends and its output
begins, and when the command finished. The markers themselves come from the
[semantic prompts
proposal](https://gitlab.freedesktop.org/Per_Bothner/specifications/-/blob/master/proposals/semantic-prompts.md).
Setup for your shell is covered in the [shell integration
guide](../../shell-integration.md);
this page covers how freminal's parser treats the markers once they arrive.

## Which markers freminal understands

Freminal accepts `A` (prompt start), `N` (new command), `B` and `I` (prompt
end), `C` (output start), `D` (command finished) and `P` (prompt property),
with the `aid=<id>` option naming a command (at most 128 bytes; a marker with
a longer or non-UTF-8 `aid` is dropped whole) and, on `D`, an exit code or an
`err=` option. `L` (fresh line) moves to the start of the next line unless the
cursor is already at the start of one, from any program. `A` and `N` do not do
a fresh-line first, unlike the proposal, so a prompt is shown as the shell drew
it. Kitty's `k` prompt mark is accepted and does nothing.

Only an `A` or `N` with no `k` option or `k=i` is a primary prompt. A `k=s`,
`k=c` or `k=r` prompt (continuation or right-hand) never starts a command
block.

## How command blocks are built

A primary prompt opens a command block, identified by the tool that sent it
and its `aid`. After that:

- A repeated `A` before the command's output has started (a prompt redraw)
  changes nothing, and neither does a repeated `C`.
- A `D` closes the innermost open block with the same `aid`, along with every
  block opened after it; those get no exit code. A `D` with no `aid` closes the
  innermost open block from a tool other than freminal's own integration,
  whatever its `aid`. A `D` that matches no open block changes nothing.
- A `B`, `I` or `C` from another tool with no `aid` acts on the innermost open
  block from another tool, whatever its `aid`, the same way. With an `aid`, and
  for freminal's own markers, the block must have the same `aid`.
- On a `D`, the number after it is the exit code; a missing or non-numeric one
  gives no code and an unknown status. An `err=` option takes precedence, as
  the proposal says: empty means success, and any other value means the command
  failed. A numeric value is shown as the exit code (`err=0` is a failure with
  code 0) and a non-numeric one (`err=CANCEL`) is a failure with no number.
- An `A` or `N` that arrives after the output started and before any `D`
  closes that block with no exit code, so shells that never send `D` still
  get complete blocks. `N` also closes the innermost open block with the same
  `aid` first.

## Which tool's markers are used

Freminal's own shell integration sends `aid=freminal-<pid>` on its markers.
Other tools that mark the prompt, such as fish's built-in markers, kitty's
integration, Starship or iTerm2-style scripts, send markers without that
prefix.

- In a pane where freminal's markers have not been seen, the other tool's
  markers build the command blocks.
- From the first freminal marker in a pane on, markers from other tools are
  ignored there, so two integrations cannot produce duplicate blocks. Blocks
  the other tool left open are removed. This holds for the whole pane, so a
  shell started inside it stays ignored even when freminal's scripts are not
  loaded in that shell.
- A full reset (RIS, `ESC c`, or the Reset Terminal action) forgets this and
  the pane goes back to using whichever tool marks it next. A soft reset
  (DECSTR) keeps it.
- The exception is the Reset Terminal action when freminal's own prompt is put
  back (see below): the restored prompt is opened again as if its `A` had just
  arrived, so the pane stays latched. When no freminal prompt is put back, the
  latch is forgotten as for any full reset. A prompt from
  another tool is restored the same way but does not latch the pane.

The options `freminal=1` and `fid=<id>` do not make a marker freminal's own.
They are ignored, so without an `aid=` such a marker counts as one from another
tool with no identifier. Scripts you maintain should send `aid=freminal-<pid>`
instead.

## Reset Terminal keeps an open prompt

When the Reset Terminal action runs while a prompt block is open (an `A` or `N`
was seen, a `B` perhaps, and no `C`), freminal copies the rows from the start of
the prompt through everything the shell drew below it (the rest of a multi-line
command, a completion list), up to the last row that shows anything, runs the
reset, and writes those rows back at the top of the cleared screen. The cursor returns to
its place in them and the block is opened again with the same identifier and
phase, so a later `C` and `D` with that identifier close it as usual, with the
block starting on the first row. No prompt event or notification is produced and
nothing is sent to the program: the shell's line editor still believes its
prompt is on screen, and it is.

Nothing is restored while a command runs, on the alternate screen, when a
scroll region or left/right margins are set, when the cursor is above the
prompt, when the prompt has scrolled into scrollback, when the screen's width changed during the reset, when output is
held behind a partly applied file transfer, or when no integration has marked a
prompt.

The modes the shell had set stay reset until its next prompt, so a paste is not
bracketed until then. An `ESC c` sent by a program does none of this.

## Input-reporting reset when a command ends

When a command block closes, by `D` or because the next prompt started, freminal
resets a set of input-reporting modes that a crashed or killed program can
otherwise leave on, so garbage does not start appearing at the next prompt:
mouse tracking and its encoding, focus reporting, the kitty keyboard protocol
flags (on both the primary and alternate screen), `modifyOtherKeys`, in-band
resize reporting, and the application escape key mode. It also happens when a
`D` ends a running command whose block has already scrolled out of history.
Bracketed paste, cursor-key mode, keypad mode, backarrow-key mode and
alternate-scroll mode are left untouched, since programs do not normally forget
to restore those. The reset only moves modes back toward their defaults and
sends nothing to the program.

This applies to whichever tool's markers freminal is currently accepting. It is
controlled by `[shell_integration] reset_input_modes_on_command_end` in the
configuration (on by default); turning it off means a mode stays set until the
program that set it clears it or the terminal is fully reset (RIS, `ESC c`, or
the Reset Terminal action).
