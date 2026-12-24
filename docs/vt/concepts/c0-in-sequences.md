# C0 controls inside escape sequences

A C0 control byte can legally arrive in the middle of an escape sequence —
for example a carriage return sent between the parameter bytes of a CSI
sequence, perhaps because output from two sources was interleaved on the
wire. This is freminal's own parsing behaviour, following the common
DEC VT500-series terminal parser design: the C0 control executes immediately,
in place, and the sequence being parsed resumes afterward as if the control
byte had not been there.

## Inline execution

A C0 control such as backspace, carriage return, linefeed, vertical tab or
form feed encountered mid-CSI is executed at that point, and parsing of the
CSI sequence continues from the next byte. A sequence like `CSI 3 <CR> 1 m`
therefore performs the carriage return where it appears and still ends up
applying SGR parameter 31, rather than treating the whole thing as
malformed.

## CAN and SUB cancel instead

Two C0 bytes are not executed inline: CAN (`0x18`) and SUB (`0x1A`) cancel
whatever sequence is in progress — CSI, DCS, OSC, APC, SOS or PM, a bare ESC, an
ESC followed by intermediate bytes, or a VT52 escape — and return the parser to ground state
with nothing dispatched. In a string (OSC, DCS, APC, SOS, PM) they cancel it even
when an ESC is pending, so `ESC CAN` inside a string ends it without dispatching it, where a bare
ESC otherwise ends the string and dispatches it. The byte that follows a cancelled sequence is
parsed as ordinary text (or as the start of a new sequence, if it happens to be ESC). CAN and SUB
act alike. Unlike xterm, SUB draws no error character. In ground state both are silently
dropped. This applies uniformly across every sequence type; see [OSC string parsing](osc-parsing.md) and
[DCS and APC string limits](dcs-apc-limits.md) for the same rule stated for
those string types specifically. A cancelled CSI applies nothing: `CSI 3 CAN
1 m` leaves the text attributes alone and prints `1m`.

In ground state, mid-CSI and inside an open OSC string, every other C0
control that has no assigned meaning (such as `0x01`–`0x04`, `0x10`–`0x17`)
is simply dropped, without ending an OSC string in progress (see [OSC string
parsing](osc-parsing.md)). DEL follows the same rule in ground state and
inside OSC, but not mid-CSI: there, DEL is not one of the bytes a CSI
sequence can contain, so it invalidates the sequence in progress instead of
being silently skipped. Inside an open DCS or APC string, by contrast, an
unassigned C0 byte or DEL is kept as part of the body instead of being
dropped (see [DCS and APC string limits](dcs-apc-limits.md)); CAN and SUB are
still the only bytes that cancel it.
