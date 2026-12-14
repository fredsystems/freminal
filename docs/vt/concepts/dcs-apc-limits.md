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
mode (S8C1T) is active; while it is active, a `0x9C` byte that occurs inside
UTF-8 text also ends the string early, for the same reason any other C1 byte
does under S8C1T. CAN and SUB cancel a DCS or APC string outright, with
nothing dispatched.

One case is handled differently: inside a tmux passthrough sequence (`DCS
tmux;`), a doubled `ESC ESC` pair is treated as literal data rather than as a
bare ESC, matching tmux's own escaping, and only an unpaired ESC followed by
a byte other than `\` ends the wrapper.

## Size caps

DCS and APC sequences have independent caps, because DCS routinely carries
large payloads (sixel images, tmux passthrough) that APC does not:

- APC sequences are capped at 1 MiB (`MAX_APC_BYTES`).
- DCS sequences are capped at 64 MiB (`MAX_DCS_BYTES`).

A sequence over its cap is consumed through its terminator, produces no
output, and is logged with only its introducer, its cap and its length —
never its payload bytes.
