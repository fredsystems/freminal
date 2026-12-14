# OSC string parsing

An OSC (Operating System Command) sequence starts with `ESC ]` (or the C1
byte `0x9D` under S8C1T) and carries a command number, usually more
parameters, and a payload, defined informally across many terminals; see the
[xterm control sequences](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html)
reference for the sequences freminal implements.

## Terminator

An OSC string ends at BEL (`0x07`) or at the two-byte string terminator
`ESC \` (also the C1 byte `0x9C` under S8C1T). Only the terminator bytes
themselves are removed from the payload: a payload that legitimately ends in
a backslash keeps it, so `OSC 0;C:\` followed by BEL sets the title to
`C:\`.

## Dispatch

The OSC number is read from the bytes before the first `;`, and most targets
receive the rest of the payload as raw bytes rather than pre-validated text,
so a non-UTF-8 byte in, for example, a window title or a hyperlink URI does
not invalidate the whole sequence. The clipboard sequence (OSC 52) is the
exception: its argument is tokenized on `;` and rejected if it is not valid
UTF-8.

## Size limits

An OSC sequence is capped at 1 MiB, with two exceptions: the iTerm2 inline
image sequence (OSC 1337) allows up to 64 MiB, and the clipboard sequence
(OSC 52) allows a base64 payload of about 1.33 MiB (enough to carry 1 MiB of
decoded data). Window and icon titles (OSC 0/1/2) are truncated to 4096
bytes. A sequence over its cap is consumed through its terminator and
produces no output; nothing is written back to the application.

## A bare ESC ends the string

An ESC byte followed by anything other than `\` ends the OSC string
immediately, as if the terminator had arrived: the payload collected so far
is dispatched, and the ESC starts a new escape sequence using the next byte.
For example, an OSC title sequence with no terminator, followed by an SGR
sequence, still sets the title and still applies the SGR. This matches
[Ghostty](https://ghostty.org/docs/vt/osc/conemu) and WezTerm; xterm instead
discards the whole string, and kitty keeps the ESC as part of the payload. The
same rule applies to [DCS and APC strings](dcs-apc-limits.md).

## Control bytes inside the string

Other than BEL and ESC, a C0 control byte or DEL found inside an OSC string
is dropped and does not end the string, so a stray linefeed before the
terminator still lets the string finish normally. CAN (`0x18`) and SUB
(`0x1A`) cancel the OSC with no output at all, the same way they cancel any
other in-progress sequence; see [C0 controls inside escape
sequences](c0-in-sequences.md). No kitty protocol sends raw C0 bytes inside
an OSC string, so a compliant client is unaffected either way.
