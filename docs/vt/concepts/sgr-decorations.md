# SGR decorations

ECMA-48 defines a family of text decorations (framed, encircled, overlined and the ideogram attributes) but says nothing about how to draw them, and superscript and subscript (SGR 73 to 75) are a mintty extension. This page records what freminal draws.

Every decoration here is drawn in the foreground color. SGR 58 (underline color) colors only the underline from SGR 4 and SGR 21. All of them are cleared by SGR 0 and are saved and restored with the cursor (DECSC and DECRC).

## Lines

- Overline (SGR 53) is a line of the font's stroke thickness along the top of the cell.
- The ideogram lines (SGR 60 to 63) are drawn as an underline, a double underline, an overline and a double overline. Freminal writes horizontally only, so it draws no side lines. SGR 60 and 61 replace each other, as do 62 and 63, and SGR 65 clears them with the stress marking.
- A double overline mirrors the double underline, two lines at the top of the cell.

## Frame and circle

- Framed (SGR 51) draws one rectangle around each run of framed cells. A side edge is drawn only where the neighboring cell is not framed, so the result is the same however the row was split into runs.
- Encircled (SGR 52) draws one ellipse inscribed in each character's cells; a double-width character gets a wide ellipse.
- A ligature (one glyph the font draws for several characters, such as `->`) still counts as its characters: each gets its own ellipse and its own stress dot over its own cells.
- SGR 51 and 52 share one state: the last one wins, and SGR 54 clears it.

## Stress marking

SGR 64 draws a small filled dot above each character, centred across a double-width one and inside the top of the cell. Its size follows the stroke thickness. If an overline or double overline is also drawn, the dot sits just below it.

## Superscript and subscript

SGR 73 draws text at half size against the top of the cell and SGR 74 against the bottom, left-aligned in the cell. They are independent: with both set the small text is centred vertically (mintty describes this as small characters at normal position). SGR 75 clears both. Other decorations stay on the full-size cell.

## Inside a text-sizing block

Text in a text-sizing block (OSC 66) keeps the block's own size: superscript and subscript have no effect in it. In a block taller than one row, a frame is one rectangle around the whole block, with no line between its rows. A circle is one ellipse per character at the block's size, and a stress mark is one dot per character inside the top of the block, on its top row. Underline, overline, strikethrough and the ideogram lines are drawn on each row.

## Reporting

A program can read these back with DECRQSS, which reports 51, 52, 53, 60 to 64, 73 and 74 along with the other attributes. The terminfo entry declares `Smol` (overline, `CSI 53 m`), and XTGETTCAP answers it.
