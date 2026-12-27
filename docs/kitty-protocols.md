---
title: Kitty protocols
description: Which of kitty's terminal protocol extensions freminal supports, how far each one goes, and the settings that affect them.
order: 70
---

Kitty defines a family of terminal protocol extensions: inline graphics, a richer keyboard protocol, desktop notifications, styled underlines and more. Many programs use them when they detect a terminal that speaks them. This page says which ones freminal supports and where the gaps are, so you know what to expect from a tool that relies on them.

Each section links to the generated reference for the sequence, which lists the exact status and what is covered. The kitty specification for each protocol is listed on [kitty's protocol extensions](https://sw.kovidgoyal.net/kitty/protocol-extensions/) page.

## Summary

| Protocol                           | Status            |
| ---------------------------------- | ----------------- |
| Graphics                           | Works             |
| Keyboard (progressive enhancement) | Works with limits |
| Desktop notifications (OSC 99)     | Works with limits |
| Underline styles and colours       | Works             |
| Pointer shapes (OSC 22)            | Works             |
| Program status (OSC 7501)          | Works             |
| Miscellaneous extensions           | Works with limits |
| Text sizing (OSC 66)               | Works             |
| File transfer (OSC 5113)           | Works with limits |
| Clipboard (OSC 5522)               | Works with limits |
| Colour control (OSC 21)            | Works             |
| Multiple cursors                   | Works             |
| Unscroll                           | Works             |
| DECCARA                            | Works with limits |
| Kitty shell integration            | Works with limits |
| Drag and drop (OSC 72)             | Not supported     |

"Works" means the protocol follows the kitty specification. "Works with limits" means the main features work and the sections below name what is missing. "Not supported" means freminal does not act on the sequence: it is consumed, and nothing is shown or replied.

## Graphics

Inline images work. Programs such as `kitten icat` can transmit, place, delete, animate and query images:

```sh
kitten icat picture.png
```

Freminal supports the PNG format and raw 24-bit and 32-bit pixel data, relative placements, Unicode placeholders, layering above and below text, and images that scroll with their text. A placement follows its text through scrolling and window resizes. Details are on the [kitty graphics](/docs/vt/apc-kitty-graphics/) reference page, and the [APC string limits](vt/concepts/dcs-apc-limits.md) apply. When a program replaces an image by sending it in pieces, freminal usually waits for the last piece before redrawing, and only for a moment, so images a program updates many times a second do not flicker.

### Images from files

Some programs do not send the image through the terminal. Instead they ask the terminal to read it from a file or a shared-memory object on your machine. Image viewers and editor image plugins (for example in Neovim) often do this. Freminal asks you before it reads such an image, because a program, including one on a remote host, could otherwise make the terminal read paths of its choosing. Images sent directly through the terminal never need your permission, so `kitten icat --transfer-mode=stream` always works.

When a program asks to read an image file, freminal shows a prompt naming the tab, the pane and the path the program gave. A very long path is shown as its end with its length, and a path containing `..` gets a warning line. The pane's output pauses until you answer:

- **Allow** reads this one image.
- **Allow for this pane** reads this image and every later one from the same pane, without asking, until the pane closes.
- **Deny** refuses this image and every later one from the same pane, without asking again, until the pane closes.

If you do not answer within 30 seconds, that image is refused and the pane carries on; the next image asks again. A refused image gets the same failure reply as an unreadable file, so the program cannot tell a refusal from a missing file. The first time a pane refuses an image, a toast says so and why: you chose Deny, the request went unanswered, or the setting below refuses such images; `routing_kitty_file_images` in the `[notifications]` section turns that toast off.

The setting is `allow_kitty_file_transfer` in the `[security]` section:

```toml
[security]
# "ask" (the default), "allow" to read image files without asking, or "deny" to refuse them all.
allow_kitty_file_transfer = "ask"
```

An older config that sets it to `true` or `false` keeps working: `true` means `"allow"` and `false` means `"deny"`. Changing the setting clears every pane's earlier Allow or Deny answer. You can also change it in the Settings window, on the Security tab.

A program that first checks whether file transmission works gets "no" until the pane is allowed, and then usually sends its images directly instead, with no prompt. On OpenBSD, reading from shared memory is always refused, even when allowed, because the system's shared-memory call can be made to hang the terminal; send images directly or as files there. See [configuration](configuration.md) for how config files work, and the [config reference](/docs/config/) for the option.

## Keyboard

Freminal implements kitty's keyboard protocol: programs can push, pop, set and query the encoding flags, and all five enhancement levels work (disambiguate escape codes, report event types, report alternate keys, report all keys as escape codes, and report associated text). Each screen (main and alternate) keeps its own flag stack. The sequences are [push](/docs/vt/csi-kitty-keyboard-push/), [pop](/docs/vt/csi-kitty-keyboard-pop/), [set](/docs/vt/csi-kitty-keyboard-set/) and [query](/docs/vt/csi-kitty-keyboard-query/).

Some things are never reported:

- The Caps Lock and Num Lock states. The lock keys themselves are reported, but the lock bits in the modifier field are never set.
- The ISO Level 5 Shift key and the "reverse" media key.
- Text committed through an input method (IME). Freminal does not report input-method commits through the protocol.

On macOS, the `macos_option_as_alt` key in the `[keyboard]` section chooses which Option keys act as Alt (`"none"`, `"left"`, `"right"` or `"both"`; the default is `"none"`). On other platforms it has no effect. Freminal also supports xterm's `modifyOtherKeys` as a fallback for programs that do not speak the kitty protocol. The sequence that sets it, [XTMODKEYS](/docs/vt/csi-xtmodkeys/), is only partly supported: its other resources are accepted but have no effect, and it does not apply while a kitty keyboard flag is active. See the [keybindings](/docs/keybindings/) reference for the terminal's own shortcuts.

## Desktop notifications

OSC 99 follows the kitty specification: titles, bodies, buttons, icons, update-in-place, close and activation reports, expiry, urgency and the capability query. Programs such as `kitten notify` use it:

```sh
kitten notify "Build finished" "All tests passed"
```

Notifications are off until you turn them on:

```toml
[notifications]
enabled = true
```

With the master switch off, or `osc_99 = false`, freminal does not answer the capability query, so programs detect that notifications are unavailable instead of getting a partial answer. `routing_osc99` chooses where notifications show: `"toast"` (inside the freminal window), `"system"` (the desktop's notification service), `"both"` (the default), `"system_when_unfocused"` or `"disabled"`. `osc99_filters` drops notifications that match a pattern. See the [config reference](/docs/config/) and the [OSC 99 notes](vt/concepts/osc-99.md).

The limits depend on where the notification is shown:

- The in-window toast supports buttons, activation, close and expiry, but plays no sounds and does not show transmitted icon images.
- On Linux and BSD the system notification follows what your notification daemon offers.
- On macOS and Windows the system notification shows the title, body and icon only. It has no buttons, activation or close reports, update-in-place or expiry, and the capability query only advertises what the current routing can do.

Notifications are limited to 1 MiB each and 8 MiB in flight at once. See the [OSC 99 sequence](/docs/vt/osc-99/) page.

## Underline styles and colours

Styled underlines work. `CSI 4:N m` selects the style: `4:1` single, `4:2` double, `4:3` curly, `4:4` dotted and `4:5` dashed. `CSI 58 ... m` sets the underline colour and `CSI 59 m` returns it to the text colour. For example:

```sh
printf '\e[4:3m\e[58;2;255;0;0mcurly red underline\e[0m\n'
```

Editors use these for spell-check and diagnostics. The reference pages are [underline](/docs/vt/sgr-4/), [underline colour](/docs/vt/sgr-58/), [default underline colour](/docs/vt/sgr-59/) and [double underline](/docs/vt/sgr-21/). The terminfo entry advertises them; see [terminfo](terminfo.md).

## Pointer shapes

Programs can change the mouse pointer over the terminal with OSC 22. Setting, pushing, popping and querying the shape all work, with the standard CSS cursor names and kitty's older aliases:

```sh
printf '\e]22;pointer\e\\'
```

Each screen keeps a stack of up to 16 shapes. The shape applies only over terminal content: hovering a link, a command-block gutter or a fold marker shows freminal's own pointer instead. See [OSC 22](/docs/vt/osc-22/).

## Program status

A program can tell the terminal what it is doing with OSC 7501, kitty's [program-status protocol](https://sw.kovidgoyal.net/kitty/misc-protocol/#reporting-the-status-of-a-program). The state is `idle`, `working`, `blocked`, `done` or `error`, and a report can add a progress percentage, a program name, a title and a one-line message (both base64-encoded). For example, a script can mark itself as working and then finished:

```sh
printf '\e]7501;state=working:app=backup:progress=40\e\\'
printf '\e]7501;state=done:app=backup:msg=%s\e\\' "$(printf 'Backup finished' | base64)"
```

Each tab shows a badge for the most urgent status reported in any of its panes: an error first, then blocked, working and done. When two panes are equally urgent, the active pane wins. A working badge shows its percentage when the program gave one, and a blocked badge shows what the program is waiting for: a question mark for a question, a shield for a permission request, a padlock for signing in, and a hand when the program did not say. Hover the badge to see the program name, title and message as plain text. The badge appears on every tab, including background tabs, so you can see which of them needs you.

A `done` or `error` badge goes away when you switch to that tab, move focus to that pane, or type in it. Switching to a tab counts only for its active pane, so a `done` in a split next to it stays until you focus or type in that pane. A `working` or `blocked` status goes away when the shell exits or a new shell prompt starts, which needs [shell integration](shell-integration.md) or another tool that marks prompts with OSC 133. The separate `OSC 9;4` progress bar is unaffected by this protocol.

### Notifications

When a program becomes blocked, finishes or fails while you are not looking at its pane, freminal can notify you. You count as looking only when the pane has keyboard focus in a window that is focused and not minimised, so a pane you can see in a split is still one you are not looking at. A report that repeats the state a program is already in does not notify, and neither does a change you were watching when it happened. Each pane notifies at most once every 10 seconds, and when several changes arrive together the most urgent one is shown: blocked, then failed, then done. A change that would show nothing, because its kind is turned off, does not count towards that limit.

Notifications are off until you turn them on, and then each kind has its own routing:

```toml
[notifications]
enabled = true
routing_program_blocked = "system_when_unfocused"
routing_program_done = "disabled"
routing_program_error = "system_when_unfocused"
```

The values shown are the defaults for the three routing keys; `enabled` defaults to `false`. A routing key takes `toast`, `system`, `both`, `system_when_unfocused` or `disabled`. The notification names the program and what it is doing, such as `cargo: waiting for permission`, followed by the program's title and message and the place it came from, such as `In tab 2, pane 1`. A failure asks a Linux or BSD notification daemon for critical urgency. Clicking a notification does nothing, and a notification is not withdrawn when the program clears its status.

### Asking for window attention

Separately from notifications, freminal can ask the window manager to draw your attention to the window when a program becomes blocked while the window is unfocused or minimised. This works even when the window is on another workspace, and it does not need `enabled = true`:

```toml
[notifications]
program_status_attention = "blocked"
```

The values are `blocked` (the default), `blocked_or_error` and `off`. It shares the 10-second limit with the notifications. What you see depends on the system: on macOS the Dock icon bounces once, on Windows the taskbar button flashes until you focus the window, and on X11 the window manager decides how to mark the window. On X11 freminal withdraws the request when you focus the window. On Wayland the request goes through the compositor's activation protocol, and whether it shows as a highlighted window or an urgent workspace is up to the compositor. All of these options are listed in the [configuration reference](/docs/config/).

A program can ask whether freminal supports the protocol with `OSC 7501 ; ? ST`, and freminal answers with the same sequence. The reply never contains anything a program reported, and a program cannot read its records back. A report that is too long, has invalid base64 or has control characters in its text is ignored whole. Freminal keeps up to 256 records per pane. The identifier limit is the specification's 128 bytes; kitty accepts longer ones. See [OSC 7501](/docs/vt/osc-7501/).

## File transfer

Programs can copy files to and from the machine freminal runs on, over the terminal connection, with kitty's file-transfer protocol. This works through `ssh` too, which is the main use: `kitten transfer` copies between the remote host and your local machine without a separate `scp`. Folders, symbolic links, hard links, compression and rsync-style deltas that send only the changed parts of a file all work.

Transfers are off by default. Because the program on the other end, which may be a remote host, chooses the files, freminal asks you first. Turn the prompt on in your config:

```toml
[security]
kitty_file_transfer = "ask"
```

With `"off"`, the default, every transfer is refused with a generic error and no prompt appears. With `"ask"`, a prompt appears for every transfer and nothing moves until you approve it. This is separate from `allow_kitty_file_transfer`, which only controls whether the graphics protocol may read image files. See the [config reference](/docs/config/).

Run `kitten transfer` in a freminal pane, usually in an `ssh` session, to use it. The first command copies a file from the host the command runs on into a folder on your local machine, and the second copies a folder from your local machine to the host the command runs on:

```sh
kitten transfer report.pdf \~/Downloads/
kitten transfer -d upload \~/project/ ./project/
```

Type the tilde as `\~` in these commands: the remote shell would otherwise expand a bare `~` to its own home directory, and freminal would be sent that path instead of yours. In a download the last path, where the files land, is on your local machine. In an upload the paths you copy from are on your local machine. `--transmit-deltas` (`-x`) sends only the changed parts of a file that already exists at the destination.

### Where files may be written

Files sent to your machine are written only inside your home directory. A destination outside it, or under `/proc`, `/sys` or `/dev`, is refused. A destination may be written as `~/name` or as a path relative to your home directory. Folders on the way that are symbolic links are followed only when they lead to somewhere else inside your home directory.

Approving a transfer to your machine lets the program replace any file in your home directory. If a file already exists at the destination, it is replaced. The new content is written to a temporary file beside it first and moved into place when the transfer finishes, so an interrupted transfer leaves the old file alone and a program cannot write through a symbolic link or into a file that has other hard links. If you do not want that file replaced, deny the prompt.

Of the permissions a program asks for, freminal keeps the read, write and execute bits and the sticky bit. It never sets the setuid or setgid bits, so a file arriving from another machine cannot become a program that runs as you. When the program names no permissions, a replaced file keeps its own, and a new file is readable and writable by you only. A folder that already exists keeps its permissions and times, whatever the program asks for; only folders the transfer creates get the permissions and times the program names.

Deltas are used only for existing files of at least 64 KiB; a smaller file is replaced by sending the new one whole. An rsync-style delta that would copy far more from the existing file than the file holds fails for that one file; this only happens with a pathologically repetitive file sent with `--transmit-deltas`. Send it again without deltas and it works.

### The prompt

For a transfer to your machine, the prompt says that a program in a named tab and pane wants to send files to this computer. It cannot list the names, because the program has not sent them yet.

For a transfer from your machine, the prompt lists every path the program asked for, written out in full: `~` is expanded to your home directory, and unusual characters such as right-to-left marks are shown as visible escapes such as `\u{202E}`, so a path cannot pretend to be another. Each path is marked: a folder is read "and everything inside it", a symbolic link is sent as a link and never followed, and a path that is missing or not allowed is skipped. Reading is not limited to your home directory, so read the list before you approve. If what a path turns out to be differs from what the prompt showed, that path is refused.

### Skipping the prompt with a password

To let a trusted program skip the prompt, set a password in your config:

```toml
[security]
kitty_file_transfer = "ask"
kitty_file_transfer_password = "choose-something-long"
```

The password is stored in plain text, so keep the file private and do not reuse a password that matters elsewhere. A program uses it by sending, as `pw`, the base64 of `sha256:` followed by the SHA-256 digest (in hex) of its session id, a semicolon and the password. A program that sends a wrong password is refused without a prompt, but after three wrong passwords every later one, even a correct one, gets the prompt until you close the pane. A session id can skip the prompt only once, so a program must choose a fresh id for each transfer. A program that sends a password when none is set, or a scheme freminal does not know, gets the prompt. The `kitten transfer` password option (`-p`) relies on kitty's own public-key scheme, which freminal does not implement: with `-p` the kitten stops with an error, so run it without `-p` and approve the prompt.

### Other differences from kitty

- Error replies carry fixed texts and never a path or an operating-system message.
- A reset of the terminal does not stop a transfer in progress; closing the pane, a cancel from the program, or turning the setting off does.
- Setting `kitty_file_transfer` to `"off"` ends sessions that are already running.
- A listing of more than 100,000 entries, or a program that sends more than 10,000 files in one transfer, is cut off with an error.
- Rsync deltas are never offered on Windows, and permissions map to the read-only attribute as the specification says.

See [OSC 5113](/docs/vt/osc-5113/) for the sequence reference.

## Multiple cursors

Editors that support several cursors can ask freminal to draw extra ones, in addition to the main cursor. This block-cursor example places one at row 3, column 4:

```sh
printf '\e[>1;2:3:4 q'
```

Extra cursors can be blocks, beams, underlines, or follow whatever shape the main cursor has (including later changes). A program places them on single cells or rectangles, sets their colour and the colour of the text under them, and can ask which are set. They blink and look the same as the main cursor, including the hollow outline in a pane that is not active. Hiding the main cursor does not hide them.

Extra cursors stay on their cells when the screen scrolls, and are not drawn while you are scrolled back in history. Clearing the screen (`CSI 2 J`, `CSI 3 J` or `CSI 22 J`), switching between the main and alternate screens, and resetting the terminal remove them, and shrinking the window removes any that fall outside it. The colour of the text under an extra cursor applies only to a solid block. See [multiple cursors](/docs/vt/csi-multiple-cursors/) and [set cursor style](/docs/vt/csi-decscusr/).

## Text sizing

Programs can draw text larger or smaller than the rest of the screen with OSC 66. The text is drawn in a block of cells, and the cursor moves past the whole block. This prints a word at double size and one at half size:

```sh
printf '\e]66;s=2;Big\a\n\n'
printf '\e]66;n=1:d=2:w=1;Ha\a\e]66;n=1:d=2:w=1;lf\a\n'
```

The scale `s` goes from 1 to 7, the width `w` fixes how many cells the text takes, and the fraction `n` and `d` with the alignments `v` and `h` give sub- and superscripts and other fractional sizes. Sizes follow the font size you configure, so changing it resizes the blocks too. Text that is wider than its `w` cells is shrunk to fit.

Blocks follow the kitty specification when the screen is edited. Writing over a block's top row removes it, while text written on one of its lower rows is placed after it. Inserting, deleting or erasing characters or lines through a block, and scrolling inside margins that cut across it, remove it. Selecting any part of a block selects all of it and copies its text once: text sent with an explicit width is a single character to the terminal, so it cannot be selected in part (a program that wants each letter selectable sends one sequence per character, as the specification recommends), and search and link detection see it once. The exception is a block whose top row has scrolled out of the history: what remains of it copies nothing. When the cursor sits on a block, it is drawn over the whole block. Resizing the window keeps a block only when each of its rows stays in the same columns; otherwise the block is erased, and a block larger than the window is discarded.

Programs detect support the way kitty describes: they print a test string and ask for the cursor position before and after. Freminal answers the position request, and the cursor moves by the block width, so the probe finds support. Freminal follows the version 0.51.1 specification and none of kitty's later additions, such as partial draw. It differs from kitty in a few places you might notice:

- Text wider than its `w` cells is shrunk to fit, where kitty clips it.
- A block that is erased by a resize, or pushed off the bottom of the screen by an insert-line, scroll-down or reverse-index control, is removed at once. Kitty moves a block on resize and leaves a pushed block drawn until the next line arrives.
- The large cursor shows on every cell of a block, where kitty shows it only on the top-left cell, and the unfocused outline covers the whole block.
- Alignment values above 2 count as 2, and a scaled block on a double-width line is ignored.
- Text with C1 control characters or invalid UTF-8 is ignored whole, where kitty draws what is left. Text over 4096 bytes, the limit the specification sets, is ignored too; kitty has no such limit, but keeps only the first 24 characters of text with a width.
- Each pane has a fixed amount of room for the text of large blocks held on screen and in scrollback at once. Text that nothing shows any more is freed when room runs low, so a program that keeps redrawing a block with changing text, such as a clock drawn with an explicit width that updates every second, does not use the room up. If more distinct block text than the room allows is held at once, a new long block keeps its size and position but shows a replacement character (U+FFFD) instead of its text. A block drawn that way stays that way, even after room is free again; only blocks drawn after that keep their text, and a program has to draw the block again to get its text back. Short texts, and blocks already on screen with their text, are not affected.

Freminal also splits all ordinary text into cells using the algorithm from kitty's text sizing specification, so wide characters, emoji and combining marks line up the way kitty lays them out. The [text and width](vt/concepts/text-and-width.md) page has the details, and the sequence is on the [OSC 66](/docs/vt/osc-66/) reference page.

## Miscellaneous extensions

Kitty groups a few small extensions together. Freminal supports these:

- Independent bold-off and faint-off (`CSI 221 m` and `CSI 222 m`) work. See [bold off](/docs/vt/sgr-221/) and [faint off](/docs/vt/sgr-222/).
- Saving and restoring modes works. `CSI ? Pm s` and `CSI ? Pm r` save and restore the modes you list, as xterm does. With no list, `CSI ? s` and `CSI ? r` save and restore the modes that have no side effects: line feed and insert modes, key auto-repeat, bracketed paste, focus, colour-scheme and resize reports, cursor keys, cursor visibility, autowrap, mouse tracking and encoding, and reverse video. A program can save them, change them for a while and put them back:

  ```sh
  printf '\e[?s'
  printf '\e[?1000h\e[?25l'
  printf '\e[?r'
  ```

  Restoring a mode that was never saved sets it to its power-on default with a bare `CSI ? r` (cursor visible, autowrap and key auto-repeat on, the rest off) and to its reset value when the mode is listed. A reset of the terminal returns the bare set to those defaults, and leaves saved values for other modes alone. Freminal keeps a single saved value for bracketed paste, where xterm keeps a stack. See [XTSAVE](/docs/vt/csi-xtsave/) and [XTRESTORE](/docs/vt/csi-xtrestore/).
- Moving the screen into scrollback works. `CSI 22 J` pushes everything on the screen, text and images, into the scrollback and leaves a blank screen (an image reaching below the last line of the screen is dropped, as `CSI 2 J` drops it), so a program can clear the screen without losing what was on it. On the alternate screen, which has no scrollback, it is the same as `CSI 2 J`. See [move screen to scrollback](/docs/vt/csi-move-to-scrollback/).
- The mouse-leave report works. A program that asked for SGR-pixel mouse reporting (`?1016`) is told when the pointer leaves its pane, either by leaving the window or by moving to another pane or to the tab bar. It is not sent when the window only loses focus, or while a mouse button is held. It is sent even while a dialog such as Settings is open over the panes, and not when a pane stops being shown (a tab switch, for example). See [mouse leave](/docs/vt/csi-mouse-leave/).

Freminal does not support the others:

- Kitty's private DCS wrapper for remote control (`kitten @`) and related kitten plumbing such as `kitten ssh`. The wrapper is consumed silently. See [kitten transport](/docs/vt/dcs-kitty-kitten/).

## Unscroll

`CSI Ps + T` scrolls the screen down and brings the newest lines of the scrollback back into the lines that open up at the top, so a program can undo a scroll:

```sh
printf '\e[2+T'
```

It works on the main screen when the scroll region starts at the first row, whatever its bottom row is. In every other case, including the alternate screen, an empty scrollback and partial left and right margins, it scrolls down like [SD](/docs/vt/csi-sd/) and the new lines are blank. A count of 0 or none means 1. Freminal never brings back more lines than the scroll region holds, where kitty accepts a larger count and loses the lines that do not fit. The cursor stays on its row. See [unscroll](/docs/vt/csi-unscroll/).

Scrolling at the bottom of a region that starts at the first row, whether by a line feed, wrapping text or [SU](/docs/vt/csi-su/), saves the lines that leave the top to the scrollback, even when the region stops above the last row, as under a status line.

## DECCARA

`CSI Pt ; Pl ; Pb ; Pr ; Pm $ r` changes the colours and attributes of a rectangular area of the screen without changing its text. Kitty's version accepts any text style or colour, not only the few the original VT420 sequence lists:

```sh
printf '\e[2*x\e[2;5;4;20;48;2;40;40;90$r\e[*x'
```

`CSI Ps * x` (DECSACE) chooses what the area means: `2` is an exact rectangle, and anything else is a stream of cells from the start position to the end position, wrapping at the screen edge. A stream leaves alone the part of a row past the last cell anything was written to, so a background colour shows only where the row holds something; blank cells that were written, such as those an erase with a background colour leaves, change too. A rectangle changes every cell in it, including the never-written ones. Only the visible screen changes, never the scrollback, and the cursor and the current colours stay as they were. With no attribute, or `CSI $ r` alone, the area is reset to the default style, except for links. While origin mode is on, rows and columns count from the scroll region and are limited by its margins, including left and right margins.

Where kitty and the original terminals differ, freminal follows the original terminals. For example, kitty changes every cell of a stream, ignores left and right margins, runs a multi-row stream whose left column is right of its right column (freminal changes nothing), and resets DECSACE on a soft reset, which freminal does not. A program can ask which extent is set with `DCS $ q * x ST`; freminal answers 2 for the rectangle where kitty answers 1. At most 256 values are read from one sequence, where kitty ignores a sequence with more than 256; later values are ignored here and the rest still apply. DECRARA, which toggles attributes in a rectangle, is not supported. See [DECCARA](/docs/vt/csi-deccara/) and [DECSACE](/docs/vt/csi-decsace/).

## Clipboard

Programs can read and write the clipboard in any data type, not only text, with kitty's clipboard protocol (`OSC 5522`), for example `kitten clipboard`. A program can copy text, an image and an HTML version of the same selection in one go, and another program can ask what the clipboard holds and read the type it wants. Where the system has a PRIMARY selection (Linux), a program can use it instead of the clipboard. A program detects the protocol by asking whether private mode 5522 exists; see [OSC 5522](/docs/vt/osc-5522/) and [mode 5522](/docs/vt/dec-mode-5522/).

Plain-text copy and paste through `OSC 52` works as well, and handles every selection it names: `c` and `s` are the clipboard, `p` is the PRIMARY selection, and data that is not text is stored unchanged where the system's clipboard can hold it. See [OSC 52](/docs/vt/osc-52/).

### Who may read and write

Three options in `[security]` decide this. They are independent:

| Option                  | Governs                           | Values                      | Default       |
| ----------------------- | --------------------------------- | --------------------------- | ------------- |
| `allow_clipboard_write` | Writes by `OSC 52` and `OSC 5522` | `active_pane`, `all`, `off` | `active_pane` |
| `allow_clipboard_read`  | Reads by `OSC 52` only            | `true`, `false`             | `false`       |
| `kitty_clipboard_read`  | Reads by `OSC 5522` only          | `ask`, `off`                | `ask`         |

```toml
[security]
allow_clipboard_write = "active_pane"
allow_clipboard_read = false
kitty_clipboard_read = "ask"
```

Writes are not prompted: they follow `allow_clipboard_write`, and a write from a pane that policy does not allow gets a permission-denied reply.

Reads through `OSC 5522` prompt unless they are already authorized: by an "Allow for this session" grant, or by a paste event's one-time password (below). A program may always ask what types the clipboard holds, because that reveals no content and needs no prompt, but reading the content opens a prompt that names the tab and pane that asked, and you allow or deny it. The program can also give a name, which the prompt shows on a separate line marked as claimed by the program and not checked. When the program supplies a password and a name, the prompt also offers "Allow for this session": later reads from that pane that present the same password for the same clipboard or selection are answered without a prompt until the pane closes (the same password asked for the other one prompts again). Freminal keeps only a digest of the password, in memory, and forgets it when the pane closes. Set `kitty_clipboard_read = "off"` to refuse every read, including the list of types. If a prompt cannot be shown right now, because another is already open, or the clipboard could not be read right now (for example it did not answer in time), the program is told the terminal is busy and can try again; a type that is simply not on the clipboard is left out of the answer.

Reads through `OSC 52` are separate: they are answered only when `allow_clipboard_read` is `true`, with no prompt.

### Paste events

A program can ask to be told about pastes instead of receiving the pasted text (private mode 5522). While it has done so, pasting in that pane, by key, menu or middle click, sends the program the list of types on the clipboard and a one-time password instead of any text, and the program then reads what it wants. That read goes ahead without a prompt, once, within a minute, and only for the clipboard or selection that was pasted. The password reads what the clipboard holds at the moment the program reads, which can differ from what was pasted if you copied something else in between. If a program is still being sent an earlier read's answer when you paste, the paste notice waits until that answer is complete, and a read answer that is ready while a paste notice is being sent waits for it in the same way. When the program turns the mode off, its outstanding passwords stop working. No bracketed-paste markers are sent and the paste guard does not run for that pane, because no text is sent. In a tab with broadcast input, a pane that did not ask still gets the text. If `kitty_clipboard_read` is `off`, a paste is an ordinary text paste, because the program could never read the data.

### What each platform carries

| Platform                                                          | Data types                           | PRIMARY selection |
| ----------------------------------------------------------------- | ------------------------------------ | ----------------- |
| Linux, Wayland                                                    | Any                                  | Yes               |
| Linux, Wayland, when freminal's own clipboard client cannot start | Text only                            | Yes               |
| Linux, X11                                                        | Any                                  | Yes               |
| macOS                                                             | Common types, any name               | No                |
| Windows                                                           | Any, HTML as a full CF_HTML document | No                |

Where only text can be reached, a program that writes another type is told the clipboard cannot hold it, and a read leaves non-text types out. A program that asks for the PRIMARY selection where there is none is told it is not supported. The macOS and Windows backends have not been run on those systems by the freminal developers yet; if something does not behave as described, please [open an issue](https://github.com/fredsystems/freminal/issues).

## Colour control

Programs can set, reset and query freminal's colours with [OSC 21](/docs/vt/osc-21/), one sequence that names the colours instead of numbering them. The keys are palette entries `0` to `255`, `foreground`, `background`, `selection_background`, `selection_foreground`, `cursor`, `cursor_text` and `visual_bell`:

```sh
printf '\e]21;foreground=?;cursor_text=#101010\e\\'
```

Freminal answers a query with `rgb:rr/gg/bb`. A key without a single colour is answered with nothing after the equals sign, and a key freminal does not know comes back as `unknown=` followed by its name in base64. An empty value (`selection_background=`) makes the colour dynamic: selected text is drawn in reverse video, the cursor takes the colour of the text under it, and the text under the cursor takes the cell's background. A dynamic `visual_bell` keeps the usual flash, and a colour you set tints it. The text under the cursor changes colour only while the cursor is a focused, visible, solid block: a bar or underline cursor, an unfocused cursor, a blinking cursor in its off phase, and a cursor over scaled text leave it alone. With no `cursor_text` set, the text keeps its own colour.

A full-screen program can save the user's colours and put them back when it exits, with kitty's [OSC 30001](/docs/vt/osc-30001/) and [OSC 30101](/docs/vt/osc-30101/) or xterm's [XTPUSHCOLORS](/docs/vt/csi-xtpushcolors/), [XTPOPCOLORS](/docs/vt/csi-xtpopcolors/) and [XTREPORTCOLORS](/docs/vt/csi-xtreportcolors/). The stack holds ten entries and is shared by a pane's main and alternate screens. It saves the changes a program made, so a colour you never changed follows your theme when it is restored. A push onto a full stack is ignored. XTREPORTCOLORS answers `CSI ? used ; last # Q`, as xterm does: `used` is the slot of the top entry (0 when empty) and `last` is the deepest the stack has been pushed. A push or pop that names a slot leaves `used` alone, where xterm's own code would move it. A full reset (RIS) clears the stack and every colour change. A soft reset (DECSTR) puts the palette back but keeps the other colour changes and the stack. A push or pop applies each number it is given, in order, and ignores a number above 10; a number that is not plain digits makes the whole sequence ignored.

Programs can also name up to seven background colours that are drawn at their own opacity, with the keys `transparent_background_color1` to `transparent_background_color7`:

```sh
printf '\e]21;transparent_background_color1=#303030@0.6\e\\'
```

A cell whose background is exactly a listed colour is drawn at that opacity. A negative, missing or non-numeric opacity follows `background_opacity`, and spaces around it are ignored. The number may have leading zeros (`transparent_background_color07`). These colours show only while `background_opacity` is below `1`; at full opacity every background is opaque. While a background image, or an image placed below the text, is shown in the pane, listed cells are blended over whatever is beneath them instead of showing exactly their opacity. Reverse-video cells stay opaque, and a colour listed twice multiplies its opacities. You can list colours yourself with `transparent_background_colors = ["red@0.5", "#00ff00@0.3"]` under `[ui]` (also in the Settings window); a colour listed again there replaces the earlier entry's opacity in its slot, and an entry whose opacity is not a number is skipped with a warning. A query answers `rgb:rr/gg/bb@x.xxxx`, or nothing while the slot is empty. Unlike kitty, `key=` with an empty value clears the slot, which also hides a configured colour, and a bare key restores the configured one. If a listed colour is the default background, the whole pane background uses that opacity alone, where kitty also multiplies it by the window opacity. The colour stack saves and restores these slots.

Limits: Kitty's own window-chrome keys such as `url_color` are answered as unknown, and setting a palette entry to an empty value is ignored. A request is limited to 16 KiB and 512 fields.

## Kitty shell integration

Freminal does not load kitty's own shell scripts; it has its own [shell integration](shell-integration.md). If kitty's scripts run in a pane anyway, the prompt markers they send build command blocks there, as any other tool's do. Once freminal's own scripts have sent a marker in that pane, kitty's markers are ignored, so you do not get duplicate blocks. See [how freminal treats OSC 133](vt/concepts/osc-133-freminal.md) and [OSC 133 A](/docs/vt/osc-133-a/).

Limits: Freminal moves the cursor on a click only at a prompt that asks for it, while kitty also does so at prompts that do not ask. The `redraw=` and `special_key=` options are ignored, and so is kitty's own `k` prompt mark. The command line that kitty's scripts report when a command starts (`cmdline=` or `cmdline_url=`) is ignored too.

## Not supported

Freminal does not act on the sequence below: it is consumed, and nothing is shown or replied.

### Drag and drop (OSC 72)

Programs cannot accept files dropped on the terminal or start a drag. See [OSC 72](/docs/vt/osc-72/).

## How the status of each protocol was decided

The status in the summary table comes from the generated sequence reference, which records one status per sequence, adjusted where what works depends on the platform or route. Desktop notifications are the example: the reference marks OSC 99 as complete, but the table says "Works with limits" because the system notification route on macOS and Windows cannot show buttons, report activation or closing, update in place or expire (see [Desktop notifications](#desktop-notifications)). Use the [escape sequence reference](/docs/vt/) to look up any single sequence, or [all sequences](/docs/vt/all/) to scan them.
