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

Under S8C1T the C1 bytes `0x9D` (OSC) and `0x9C` (ST) are recognised only at a
UTF-8 character boundary, because both are also continuation bytes of
multi-byte characters. A `0x9C` that completes a character, such as the one in
`Ü` (`C3 9C`), stays part of the title, while a standalone `0x9C` ends the
string. Under the default S7C1T mode `0x9D` and `0x9C` are ordinary bytes.

## Replies

A reply to an OSC query ends with the terminator the query ended with, as
xterm does: a query ended by BEL is answered with BEL, and a query ended by
`ESC \` or the C1 byte `0x9C` is answered with the string terminator. The
reply's own introducer and string terminator are 7-bit or 8-bit by S8C1T, as
for every other reply. This covers OSC 4, OSC 10 to OSC 19, OSC 21, OSC 22,
OSC 52 (denied and answered), the OSC 99 capability query (`p=?`) and OSC 7501.

These always end with the string terminator, whatever ended the request:

- The OSC 5113 (file transfer) and OSC 5522 (kitty clipboard) replies, which
  are streams that answer many packets, and which both kitty specifications
  write with ST.
- The OSC 99 activation, close and alive reports, which are not replies to a
  query.
- The title and icon label reports a window-operations query (`CSI 20 t` and
  `CSI 21 t`) asks for.

## Dispatch

The OSC number is read from the bytes before the first `;`, and most targets
receive the rest of the payload as raw bytes rather than pre-validated text.
What happens to a payload that is not valid UTF-8 depends on the target:

- The clipboard sequence (OSC 52) is tokenized on `;` before it is handled, so
  invalid UTF-8 makes the whole sequence invalid at that point and nothing is
  applied.
- The title sequences (OSC 0/1/2), the remote-host sequence (OSC 7) and the
  hyperlink sequence (OSC 8) are handled after dispatch: the handler finds the
  text is not valid UTF-8 and drops the sequence without applying it.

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
sequence, still sets the title and still applies the SGR. Ignored control
bytes (see below) are dropped before this check, so `ESC LF \` is still the
string terminator. CAN and SUB are the exception: they cancel the string with
no dispatch even when an ESC is pending. This matches
[Ghostty](https://ghostty.org/docs/vt/osc/conemu) and WezTerm; xterm instead
discards the whole string, and kitty keeps the ESC as part of the payload. The
same rule applies to [DCS and APC strings](dcs-apc-limits.md).

## Control bytes inside the string

Other than BEL and ESC, a C0 control byte or DEL found inside an OSC string
is dropped and does not end the string, so a stray linefeed before the
terminator still lets the string finish normally. CAN (`0x18`) and SUB
(`0x1A`) cancel the OSC without dispatching it, the same way they cancel any
other in-progress sequence, and draw nothing; see [C0 controls inside escape
sequences](c0-in-sequences.md). The one thing a cancelled OSC can still produce is a
report for a file-transfer (OSC 5113) or kitty clipboard (OSC 5522) packet that was cut short, so
the program is not left waiting. No kitty protocol sends raw C0 bytes inside
an OSC string, so a compliant client is unaffected either way.
