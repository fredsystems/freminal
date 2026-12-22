# Text and width

Ordinary printable text — as opposed to controls and escape sequences — is
split into cells using the cell-splitting algorithm from kitty's [text
sizing protocol](https://sw.kovidgoyal.net/kitty/text-sizing-protocol/),
specifically its section "The algorithm for splitting text into cells".
Freminal follows that algorithm for all text it prints, not only for text
sent through OSC 66 itself. The full write-up, including freminal's
deliberate differences from kitty's reference behavior, is in [freminal's
kitty protocol
reference](https://github.com/fredsystems/freminal/blob/main/Documents/KITTY_PROTOCOL_REFERENCE.md),
under "Splitting text into cells".

## Decoding

Invalid UTF-8 is replaced one U+FFFD per maximal ill-formed subpart, with the
valid text on either side kept rather than the whole read being discarded. A
multi-byte sequence cut off at the end of a read is held back until the rest
arrives. NUL, every other control character (including the UTF-8 encodings
of `U+0080`–`U+009F`) and the Unicode noncharacters never become cells.

## Width

Each code point is checked against the previous cell — the one to its left
on the same row, or the last cell of the row above when it continues a soft
wrap — so a combining mark, a variation selector, a zero-width joiner or a
width-changing spacing mark continues the same cluster across separate
reads and across an SGR change in between. A cell is at most two columns
wide. Width comes from tables generated from Unicode 17.0.0, with three
exceptions applied afterward: the variation selector `U+FE0F` (VS16) widens a
one-column cell to two, `U+FE0E` (VS15) narrows a two-column cell to one, and
the spacing marks `U+0E33` and `U+0EB3` widen a one-column cell to two. The
variation selectors act according to the code point immediately before them,
not the cell's first code point, and only when that code point has the matching
emoji variation sequence in Unicode's data. So `A` followed by `U+FE0F` stays
one column, because `A` has no emoji presentation, and `U+1F600` followed by
`U+0301` and then `U+FE0E` stays two columns, because the combining mark, not
the emoji, precedes the selector. A cell
holds at most 256 bytes of text; a code point that would grow it past that
is dropped.

A wide character is never left half drawn by an edit. An erase (ECH, EL, ED)
that starts or ends inside one clears the whole character. ICH and DCH clear
a wide character they cut, then open or remove exactly the requested number
of columns at the cursor. With left and right margins set, a scroll or line
insert or delete clears a wide character crossing a margin, both halves, on
every line it touches.

## Explicit width

The kitty text-sizing protocol lets a client tell the terminal exactly how
many cells a run of text should occupy, overriding the width rules above,
using the `w=` key on an OSC 66 sequence. Freminal implements that sequence
(OSC 66 in the sequence reference), and a cell written with a non-zero `w` has an
explicit width: the variation selectors and the spacing marks above never
change it. `w` is the width before scaling: the block occupies `s*w` columns
(`s=2:w=3` takes six), and all the text in the sequence is drawn in that
block, shrunk to fit if it is wider. With `w=0`, the text is split into cells
by the rules on this page and each cell becomes a block of the requested scale.
