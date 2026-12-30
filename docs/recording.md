---
title: Recording sessions
description: Record everything that happens in freminal to a file, start and stop it while freminal runs, and read the result with the decoder script.
order: 60
---

Freminal can write a session to a single file: what every pane printed, what you typed, your mouse
activity and the windows that opened and closed, each with a timestamp. You can use a recording to
report a bug, to study exactly what a program sent to the terminal, or to keep a record of a
session.

## Read this before you record

A recording contains everything that was typed and everything that was shown in the recorded
panes. That includes passwords, tokens, and anything a command prints.

- **Output is recorded in full.** Anything a program prints, including a secret it echoes, is in
  the file.
- **Typed input is hidden only at ordinary password prompts.** While a pane's terminal has echo
  turned off (the state `sudo` and `ssh` use for a password prompt), freminal replaces what you
  type or paste with an empty value. Prompts that read input in raw mode, such as
  `pinentry-curses` or a readline prompt that mutes itself, are not detected, and what you type
  there is recorded.
- **The hiding is Unix only.** On Windows a recording is never redacted.
- **Timing is kept.** A hidden keystroke still has its timestamp, so the file shows how long a
  password was and how fast it was typed.
- **Who can read the file.** On Linux, macOS and other Unix systems freminal creates the file so
  that only you can read it, and tightens the permissions of an existing file before it
  overwrites it. On Windows the file inherits the permissions of its folder.

Treat a recording like a password file. Do not attach one to a public bug report without
decoding it and reading it first.

## Record from the command line

Pass `--recording-path` with the file to write:

```sh
freminal --recording-path ~/session.frec
```

Recording starts with freminal and covers every window, tab and pane you open from then on.
Freminal overwrites the file if it already exists and does not create missing folders. If it
cannot create the file, it logs an error and starts without recording.

Quit freminal normally to finish the file: freminal waits a moment on exit for the recording to
be completed. Freminal also finishes the file when it has to exit because of a fatal error, such
as the window shown when the shell cannot start. See [`/docs/cli/`](/docs/cli/) for the other
command line options.

## Start and stop a recording while freminal runs

You do not need the flag. Press `Ctrl+Shift+R` (`Cmd+Shift+R` on macOS) or choose Session, then
Start Recording. The same entry reads Stop Recording while a recording is running, and the same
shortcut stops it.

A toast tells you when the recording starts and stops, and shows the file path. A recording
started this way is saved in your recordings folder, in a file named `freminal-<number>.frec`,
where the number is the time the recording started in seconds since 1 January 1970. If that name is
taken, freminal adds `-1`, `-2` and so on, so it never overwrites an earlier recording there.

| Platform | Recordings folder                                    |
| -------- | ---------------------------------------------------- |
| Linux    | `$XDG_CONFIG_HOME/freminal/recordings`               |
| macOS    | `~/Library/Application Support/Freminal/recordings`  |
| Windows  | `%APPDATA%\Freminal\recordings`                      |

On Linux `$XDG_CONFIG_HOME` is usually `~/.config`. Freminal creates the folder when it needs it.

Because the toggle works on a running session, a recording started this way also stores the
windows, tabs, panes and working directories that already exist at that moment. If you stop a
recording that you started with `--recording-path`, pressing the shortcut again starts a new
file in the recordings folder.

If freminal cannot write a running recording, for example because the disk is full, it stops the
recording, the entry reads Start Recording again, and a "Recording failed" toast says the file is
incomplete. For a recording started from the menu or the shortcut, the toast also shows the file
path. Stopping a recording that has already failed shows the same toast. The decoder reads the
file up to the last part written before the failure; a recording that failed at its very start may
hold nothing usable.

To use another key, rebind the action in your config file. To silence the started, stopped and
failed toasts, turn off the recording routing; a failed recording still stops. The options are
listed in the [configuration reference](/docs/config/) and the
[keybindings reference](/docs/keybindings/); [configuration](configuration.md) explains where the
file lives:

```toml
[keybindings]
toggle_recording = "Ctrl+Alt+R"

[notifications]
routing_recording = "disabled"
```

## What is recorded

Every event carries the time since the recording started. Panes are identified by number.

- Everything each pane's program printed, and the bytes sent to it, including text you paste.
- Each key you pressed, by name and with its modifiers.
- Mouse movement, button presses and scrolling.
- Text selections you make with the mouse.
- Each pane's size when it opens and whenever it changes.
- The layout of a window whenever it changes: its tabs and their order, how each tab is split and
  how the space is divided, and which tab and pane are active or zoomed.
- Panes closing, and windows opening and closing.
- Reset Terminal and Clear Scrollback, at their place in the pane's output.

The file also begins with a header: the freminal version, when the recording was made, the `TERM`
value, the scrollback limit and the layout at the start. A recording started with
`--recording-path` begins before any window exists, so its starting layout is empty and the
windows appear as events.

A layout event says what the window looks like after a change, not what caused it. Names you give to
tabs, tab groups, theme changes, window moves and window resizes are not written as events. Freminal
does not play recordings back itself.

If a pane produces output faster than freminal can write it, some events can be dropped rather
than slowing the terminal down. Freminal counts them, and the decoder's summary reports how many
(see below).

## The file at a glance

A recording is one binary file in the FREC format: a header, the timestamped events, and at the
end an index with the total duration, the event count and the number of dropped events. The events
are compressed, so a recording is typically several times smaller than the text it holds.

If freminal stops before it can write the closing index, for example when it crashes or is killed,
the file keeps everything recorded up to about the last two seconds, and the decoder reads it and
reports that the file is truncated. You do not need to know the byte layout to use the decoder
below.

## Decode a recording

Freminal ships a Python script, `sequence_decoder.py`, that prints a recording as readable text.
Get it from the
[source repository](https://github.com/fredsystems/freminal/blob/main/sequence_decoder.py), for
example:

```sh
curl -O https://raw.githubusercontent.com/fredsystems/freminal/main/sequence_decoder.py
```

It needs Python 3 and the `msgpack` package:

```sh
pip install msgpack
```

It reads compressed recordings and the older, uncompressed ones. Run it with the recording's
path. Write the path after an equals sign:

```sh
python3 sequence_decoder.py --recording-path=session.frec
```

Each line is one event, numbered, with its type and contents:

```text
E0 PtyOutput: 'user@host:~$ '
E1 KeyboardInput: window_id=0 pane_id=0 key_name='l' modifiers=0 encoded='l'
```

A layout is one line too:

```text
E9 WindowLayout: window=0 size=1200x800 tab 0 (active): [0.500 pane 0 60x40 | pane 1* 60x40]
```

Here tab 0 is split in half, with pane 0 on the left and pane 1 on the right. A `/` in place of the
`|` means the first pane is above the second. The `*` marks the focused pane, and `zoomed=1` after the
panes means that pane 1 is zoomed.

Add options to change what you see:

| Option              | What it does                                                                  |
| ------------------- | ----------------------------------------------------------------------------- |
| `--summary`         | Print the header, duration, layouts, a count of each event and dropped ones.  |
| `--show-timing`     | Put the time since the start, in seconds, before each event.                  |
| `--convert-escape`  | Show each escape character as `ESC` so control sequences are visible.         |
| `--pane N`          | Show only the events for pane `N` and the layouts that contain it.            |
| `--events-only`     | Hide terminal output, bytes sent to a pane, and mouse movement.               |
| `--raw-pty=out.bin` | Write the terminal output, in order, to a file (add `--pane N` for one pane). |
| `--framed`          | With `--raw-pty`, put each chunk's size (a 4-byte number) before it.          |

For example, to see what pane 0 received, with timestamps and visible escape sequences:

```sh
python3 sequence_decoder.py --recording-path=session.frec --pane 0 --show-timing --convert-escape
```

To get a quick overview of a recording first:

```sh
python3 sequence_decoder.py --recording-path=session.frec --summary
```
