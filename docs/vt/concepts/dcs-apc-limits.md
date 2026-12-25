# DCS and APC string limits

DCS (Device Control String, `ESC P`) and APC (Application Program Command,
`ESC _`) sequences are both string-type sequences: they collect bytes until a
terminator, much like OSC. See [OSC string parsing](osc-parsing.md) for the
terminator and cancellation rules shared by all three; this page covers what
is specific to DCS and APC.

## Bare ESC inside the string

As with OSC, an ESC byte followed by anything other than `\` ends a DCS or
APC string as if the string terminator had arrived: the body collected so
far is dispatched, and the ESC starts a new escape sequence from the next
byte. BEL does not end a DCS or APC string (unlike OSC, where it does). The
C1 string-terminator byte `0x9C` ends either string only while 8-bit control
mode (S8C1T) is active, and only when that byte is not a UTF-8 continuation
byte: a `0x9C` that completes a multi-byte character (`Ü` is `C3 9C`) stays
part of the body instead. CAN and SUB cancel a DCS or APC string outright,
with nothing dispatched.

One case is handled differently: inside a tmux passthrough sequence (`DCS
tmux;`), a doubled `ESC ESC` pair is treated as literal data rather than as a
bare ESC, matching tmux's own escaping, and only an unpaired ESC followed by
a byte other than `\` ends the wrapper.

## SOS and PM strings

Start of String (`ESC X`) and Privacy Message (`ESC ^`) strings end by the
same rules as an APC string (`ESC \`, C1 ST under S8C1T, a bare ESC, CAN or
SUB; BEL does not end them), but freminal keeps nothing of them. The body is
dropped as it arrives, so they have no size cap.

## Size caps

DCS and APC sequences have independent caps, because DCS routinely carries
large payloads (sixel images, tmux passthrough) that APC does not:

- APC sequences are capped at 1 MiB.
- DCS sequences are capped at 64 MiB.

A sequence over its cap is consumed through its terminator, produces no
output, and is logged with only its introducer, its cap and its length —
never its payload bytes.
