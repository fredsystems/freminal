# Fuzzing Freminal

This directory is a standalone [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz)
crate (`freminal-fuzz`). It feeds hostile input to the parts of Freminal that
parse untrusted bytes: escape sequences, recordings, layouts, config files,
image formats and the scrollback row format.

- It is **excluded from the root workspace** (`exclude = ["fuzz"]` in the root
  `Cargo.toml`) and has its own `[workspace]` table and its own `Cargo.lock`
  (tracked). Nightly compiler flags and sanitizer instrumentation therefore can
  never leak into a normal `cargo build` / `cargo xtask ci`.
- Its lockfile is kept at the workspace's versions, so that the targets test
  what freminal ships. An `xtask` test fails when a package in both lockfiles
  has drifted to another compatible version, and prints the commands that fix
  it. So a pull request that updates such a package, Renovate's included, has to
  update both lockfiles. Where Cargo refuses, something only the fuzz crate uses
  needs the newer version, and the workspace moves to it instead.
- It needs a **nightly toolchain** (`-Zsanitizer=address`, libFuzzer
  instrumentation). The toolchain, `cargo-fuzz` and (on Linux) `bubblewrap` live
  in a dedicated dev shell: `nix develop .#fuzz`. The shell is separate from
  `default` and `ci` on purpose: fuzz tooling does not belong in the everyday
  shell, and `cargo` there must never resolve to a nightly compiler. The fuzz
  shell contains the nightly as the **only** `cargo`, because cargo-fuzz runs
  whichever `cargo` is first on `PATH`.
- Everything is driven through `cargo xtask fuzz*` (see
  [Running locally](#running-locally)). `cargo xtask fuzz-list` works on stable;
  the other subcommands need the fuzz shell.

## Targets

Run `cargo xtask fuzz-list` for the authoritative list. A target that calls
into the GUI crate is built only with the fuzz crate's `gui` feature, so that
no other target compiles the GUI; `xtask` turns it on. "No invariant" means the
only property checked is that the code under test does not panic, hang or run
out of memory (AddressSanitizer also reports memory errors in any `unsafe` or
FFI code reached).

| Target                      | Covers                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | Invariants asserted                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| --------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `ansi_parser`               | `FreminalAnsiParser::push` alone, one parser instance across several chunks (split CSI/OSC/DCS/APC and UTF-8 sequences); every output is `Display`ed.                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | The bulk string scan and the byte-at-a-time reference give equal output per push and the same end state (a `Mismatch` names positions only).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `terminal_state`            | The whole emulator headlessly, OSC 99 supported, OSC 52 reads denied, OSC 5522 reads asked, never answered (PRIMARY, any MIME), resized once, idle compaction, scrolled snapshots (at most 16 per input): parser, handler, buffer, reflow, replies, `build_snapshot`.                                                                                                                                                                                                                                                                                                                                                     | One well-framed reply each (ESC, BEL only as framing; no C0, DEL, `DCS tmux;`; a CSI is params, intermediates, then one final byte); every OSC 21 reply is printable ASCII `key=value` fields in the kitty grammar (a `transparent_background_color1` to `7` value is empty or `rgb:rr/gg/bb@x.xxxx` with the opacity in `0.0000..=1.0000`; the host's background transparency, NaN opacities included, is delivered at start and at the resize) and no longer than 11 bytes per 2 bytes of the OSC 21 cap; every colour-stack report is `CSI ? used ; last # Q` with `used <= last <= 10`; every DECCIR is `Pr;Pc;1;R;@;F;g;h;@;DDDD` (positive decimal row and column, `R` and `F` in `0x40..=0x4F`, `g` and `h` in `0..=3`, designators from `B`, `A`, `0`) and every DECTABSR is empty or strictly increasing columns joined by `/`, with the position checked only against the widest row (65,535) because DECCOLM can resize within a chunk; at the end of every input each report is fed back as a DECRSPS and asked for again, and the two must be identical, a missing report fails unless a reply was counted dropped or the terminal is in VT52 mode, and a restore writes and pushes nothing; `FF FF` inputs replay old reproducers. The last snapshot must run no more counted code than 2,000,000 plus 1,000 per item held, see [Targets that count work](#targets-that-count-work). **Sandbox mandatory**, see [Why a sandbox](#why-a-sandbox).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `consumer_work`             | The GUI's readers of terminal state, called directly. A token input (`freminal_fuzz::consumer_work`) writes text, wide and combining characters, repeats, styles, URL schemes, OSC 8 links with repeated bodies, regions, margins, line sizes and sized text into a headless emulator, scrolls it, resizes it and leaves it idle; visible lines are shaped through one kept `ShapingCache` and the buffer searched. Bundled fonts only. Needs the `gui` feature.                                                                                                                                                          | After every step: lines from the kept, keyed cache equal lines from a new cache with no keys; a plain case-sensitive search equals a simple search of the same cells; the counted work of each shaping and of the search is at most a fixed amount plus a multiple of what it reads; compressed scrollback blocks, and the hyperlink text held outside them, are each at most a fixed amount plus a multiple of the bytes that built them. After the last step, 64 line feeds at the bottom margin are counted alone and held to a fixed amount plus a multiple of feeds times grid cells, with a higher multiple if the input sent sized text. Not counted: bulk byte operations, such as the `memcmp` that compares two links. Hermetic.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `hint_targets`              | Hints mode's `find_hints` and `presences`, called directly. A token input (`freminal_fuzz::hint_targets`) writes addresses, hashes, numbers and URLs among text, wide and combining characters, repeats, styles, OSC 8 links, line breaks, edits, regions, margins, line sizes, sized text and the alternate screen into a headless emulator, scrolls its view and resizes it. No GUI crate.                                                                                                                                                                                                                              | After every step, against a second reading of the snapshot: targets come from the top, lie in the window, share no cell and are within the limit on their number; each has the text, kind and link of its cells; no link begins or ends with a blank; a detected target, and a link whose text is its address, is parted by a blank from each edge of the window that its line goes on past; `presences` says `Shown` of nothing that changed and `Gone` of nothing that is still there (unless the separate copies of an address can pass the limit on address bytes); within the scan limits, runs of linked text, and numbers and dotted quads between blanks, are found (not asked: a link over its own address or a word that may be cut off, and a word after other text in one block), and `Complete` is not said when one of those or a line was left out; the counted work of each call is at most a fixed amount plus a multiple of what it reads. Not checked: that other detected targets are found. Not counted: the comparing of long link addresses held as separate copies, which unit tests of the address limit hold. Hermetic.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `terminal_state_host_media` | `terminal_state` with kitty host media (`t=f`, `t=t`, `t=s`) allowed, or whole image-consent sessions under any policy against a fake GUI. The input is decoded into commands against a private fixture, never forwarded as bytes.                                                                                                                                                                                                                                                                                                                                                                                        | Allowed commands: no invariant. Consent sessions (first byte 0x80 and up): no read before a grant, one settlement per request, uniform `EBADF`, one notice per pane, honest `t=` offer. Hermetic: [Why a sandbox](#why-a-sandbox).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `gui_reply`                 | `TerminalEmulator::write_gui_reply` for every `GuiReply` variant (including the kitty clipboard write status, read data and paste event), with S8C1T off and on; arbitrary strings and numbers.                                                                                                                                                                                                                                                                                                                                                                                                                           | Every reply is one well-framed sequence with no C0, DEL, `DCS tmux;` or Unicode control character in its body; a CSI is params, intermediates, then one final byte.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `kitty_clipboard_session`   | Whole OSC 5522 sessions against a fake GUI: writes (chunking, `walias`, `id` shapes, aborts), reads, listings, consent and GUI answers, paste events, `?5522`, RIS/DECSTR mid-transfer, a stalled writer, raw bytes. Seeded paste passwords: byte-identical replay.                                                                                                                                                                                                                                                                                                                                                       | One terminal status per request; well-framed replies; consent, read-type, write-size and write-type caps; no payload, MIME name, `name`, `pw` or printed text in any log (half the runs capture logs) or command `Debug`; output linear in input.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `multicell_ops`             | A small `Buffer`, no parser: text sizing blocks of every sizing, text with marks and selectors, editing and scrolling controls, tabs, reverse-wrap BS, DECOM, regions, margins, line attributes, resizes and reflows, both alternate screens, idle compaction and compression, sweeps of the cluster table, attribute changes (DECCARA), command blocks opened and closed at the cursor, small image placements, RIS, cuts of the text a search reads, an EL 0 on a soft-wrapped line on the screen, written first if there is none (either row of the wrap; column 0, 1, around the last stored cell, or the row's end). | Blocks whole (or excused where the buffer documents a tear, a remembered tear kept while any row is packed; the primary screen judged once more at the end of an input, its compressed history unpacked, when rows are packed or the input ends on the alternate screen; unjudged: damage in rows dropped before the end; a torn block matching a remembered partial one, packed rows or none, and while a row is packed even after the partial one is gone; a block whose top row left while a row it should still cover was packed, taken to be partial); wide glyphs whole; row marks cover cells; incremental flatten equals full merge; spans match cells; a changed row has a new epoch; compaction is lossless; a cluster id never changes meaning over time (identity oracle); the search text equals the full flatten, from read and unread rows alike, and cutting it leaves every row stored as it was; a cluster-table sweep changes no cell's text (compared against replays); a tall block that draws nothing leaves the rows, cursor and pending wrap unchanged (checked only with no lower block row on the screen before or after; a block the cluster table has no room for is drawn with U+FFFD, a case a unit test covers because the target cannot fill the 256 KiB block-text budget); after a scroll splice every command block the remap keeps is there and on the content it was on, and a block whose prompt row it removes is gone; placements follow kitty's scroll with margins: after a pure removal or pure insert splice with rows below the region, a placement that straddles the region's bottom edge or the window top, or lies below the region, keeps its screen rows, one wholly inside is clipped at the edge its rows leave through (bottom on unscroll, top on a save) and gone only when none is left, one in the scrollback follows its text, and with nothing below the region (or a mixed splice) placements follow their text (row-holders oracle); after a line move (scroll, reverse index, insert or delete of lines, unscroll, a region's line save) a tall block whose top-left cell was in the scrollback and whole is still whole at the translated row or gone from every readable row, never left as a stub in history (a block with a packed top row is judged from the rows below it; cell edits, line sizes, writes, restores and ED 3 are held to it too, against a stub left anywhere, and ED 3, unlike eviction at the scrollback limit, may not drop a block's top row and leave lower ones); soft wraps (erased-wrap oracle): an erase ends wraps only on the rows its sequence clears itself, so the cursor row after ECH, DCH or EL 2 and after an EL 0 with the cursor in column 0, the rows ED clears and the first screen row after a full clear are not left wrapped, the cursor row after EL 1 or ED 1 ends its wrap exactly when no text is left on it, every other wrapping row (the cursor row of an EL 0 from any other column among them) still wraps after ECH, DCH, ICH, EL, partial ED and a line size change, and a text write that caused no scroll (either insert mode) ends no wrap (not held: scrolls, line moves, unscrolls, resizes, restores, block draws, writes that scroll, the rows a full clear does not clear, ED 3, ED 22, and what packed rows hold); a write of several characters in insert mode leaves the same screen as the same characters written one at a time (compared against replays, at most 16 writes per input). |
| `sgr_attributes`            | The packed cell attribute word: SGR steps (every code with a meaning, a code beside each, `CSI 4 : n m`) through the real handler, one character per step on a three-row screen so the cells scroll into scrollback, then idle compaction and compression, and the scrollback byte encoding. No parser state or reply path.                                                                                                                                                                                                                                                                                               | After every step each field of the stored format (weight, blink, underline style, italic, faint, strikethrough, overline, framing, the three ideogram parts, superscript, subscript, reverse video) equals an independent per-field model in which only the code's own fields change, and the packed word equals the one the model builds; the surviving cells hold the attributes written; compaction and compression change none; every row survives `CompactRow` `to_bytes` / `from_bytes`; the `DECRQSS m` report, replayed on a second handler, reproduces the attributes and colours (every 8 steps). Hermetic: no files.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `string_caps`               | APC, OSC, OSC 52, DCS (sixel, tmux, other) and CSI size caps, by expanding a short spec in 64 KiB pieces. The two 64 MiB caps (DCS, OSC 1337) are not reached: those strings are fed 1 MiB (64 MiB times out).                                                                                                                                                                                                                                                                                                                                                                                                            | Open APC, DCS, CSI hold at most their cap; title at most 4096 bytes; clipboard at most 1 MiB; parser idle after a close (unless the block holds ESC, CAN, SUB or C1). Hermetic: files refused.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `frec_parse`                | `parse_recording_from_bytes_with_limits` (16 MiB budget): FREC v2 and v3 header, MessagePack metadata, event stream (raw records or zlib blocks), seek index, footer.                                                                                                                                                                                                                                                                                                                                                                                                                                                     | A parse that succeeds under the 16 MiB budget succeeds identically under the default budget (a limit only rejects).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `frec_blocks`               | A FREC v3 file built around the input (valid metadata, zlib blocks of scripted records or raw bytes, seek index, footer), parsed with a 16 MiB budget; reaches the record parser inside blocks, and breaks block framing and flags on purpose.                                                                                                                                                                                                                                                                                                                                                                            | Unbroken framing: exactly the written records (or a failure when a block is not whole records), footer totals and seek index as written. Any broken framing: never parses. No files touched.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `kitty_graphics_parse`      | `parse_kitty_graphics`: APC envelope, control data, `key=value` keys, base64 payload. Parsing only, never touches the filesystem.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | No invariant.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `osc99_parse`               | `parse_osc_99` (kitty notifications); input is split at the first `;` into metadata and payload.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | No invariant.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `kitty_clipboard_parse`     | `parse_kitty_clipboard` (kitty clipboard, OSC 5522): metadata split at the first `;`, `key=value` keys, strict base64 in `mime`, `name` and `pw`, `id` sanitising.                                                                                                                                                                                                                                                                                                                                                                                                                                                        | `Debug` output stays bounded; `id` stays within its character set and cap; the payload is a suffix of the input; decoded values are never longer than the input.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `file_transfer_wire`        | `parse_file_transfer` (kitty file transfer, OSC 5113) on the body after `5113;`, and the `FtReply` serialiser on a reply built from the input. Pure: never touches the filesystem.                                                                                                                                                                                                                                                                                                                                                                                                                                        | Replies are printable ASCII, unpadded, and parse back as commands; `Debug` never prints a name.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `file_transfer_session`     | Whole OSC 5113 sessions against a fake GUI and a private fixture: send and receive, the bypass password, every file type with rsync, zlib and setuid metadata, `..`/`~`/symlink names, consent answers, a clock, RIS/DECSTR, a stalled writer, raw bytes.                                                                                                                                                                                                                                                                                                                                                                 | `outside/` unchanged; no setuid, staged file or live session after exit; one terminal status per session; framed replies; no payload or path in logs; bounded work. **Sandbox recommended**: see [Why a sandbox](#why-a-sandbox).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `rsync_delta`               | `DeltaApplier` fed a delta in pieces against a fixed basis; `SignatureParser` fed a signature, then `DeltaGenerator` and the applier on what parsed. Readers and sinks are in memory: never touches the filesystem.                                                                                                                                                                                                                                                                                                                                                                                                       | A finished generated delta is non-empty; otherwise none beyond no panic, hang or out-of-memory (stream caps and range checks).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `sixel_parse`               | `parse_sixel` on DCS inner content; attacker-controlled raster size, repeat counts and colour registers (the likeliest runaway allocation).                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | No invariant.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `compact_row`               | `CompactRow::from_bytes` (the scrollback compression format), then `to_row` and re-encode.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | Consumed length never exceeds the input; `from_bytes(row.to_bytes())` succeeds and consumes every byte; re-encoding is stable (compared on the encoding).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `base64`                    | `decode`, `decode_strict` and `StreamDecoder` on raw input, plus encode/decode round trips.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | Strict success implies lenient agrees; padded and unpadded round trips return the data; `StreamDecoder` equals one-shot `decode` on encoder output (not asserted for raw input, where they differ).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `layout_toml`               | `Layout::from_str_content`, then `validate`, `resolve` and `to_toml_string`. Deliberately skips `apply_variables` and file I/O.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | Round trip: a parsed layout serialises, re-parses, and serialises to the same document.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `config_toml`               | Loading `Config` from TOML via `Config::from_toml_str` (`ConfigPartial`, `apply_partial` and `validate`), then resolving `[ui] transparent_background_colors` to slots and looking up every theme named, on a config that loads.                                                                                                                                                                                                                                                                                                                                                                                          | A resolved list has at most 7 set slots, no two set slots with the same colour, and a non-empty message for every skipped entry. Every theme named by `[theme]` or a preset resolves, and a custom theme comes before a built-in one.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |

Targets that take chunked input (`ansi_parser`, `terminal_state`, `base64`)
derive their chunk lengths from the first input byte(s) via
`freminal_fuzz::split_chunks` (`src/lib.rs`), so a crashing input reproduces
exactly. Harness code in this crate is linted with the same clippy bar as
production code (see `[lints.clippy]` in `Cargo.toml`): it must not panic on
its own, only the code under test may.

`terminal_state` reads its first two bytes as indices into two size tables in
`src/lib.rs`, modulo the table length, so the edge sizes a bare byte would
rarely or never reach are common. Columns: 1, 2, 3, 4, 5, 8, 10, 11, 20, 40,
80, 132, 200, 256, 300. Rows: 1, 2, 3, 4, 5, 8, 10, 24, 40, 50, 120. A byte
below the table length selects that entry (byte 0 is 1, byte 10 of the column
table is 80, byte 7 of the row table is 24). The mid-stream resize swaps the two
bytes, so the columns come from the row byte's column-table entry and the rows
from the column byte's row-table entry. It builds at most 16 evenly spaced
snapshots per input, plus one after the last chunk.

Reproducers committed before the size tables, the mid-stream resize, the idle
tick and the OSC 99 setup start with two `0xFF` size bytes and carry the old
size bytes after the seed (`FF FF <seed> <cols> <rows> <stream>`). The
harness replays those the way they were committed: the old size mapping
(`1 + byte % 300` columns, `1 + byte % 120` rows), default host capabilities,
and none of the later steps. Inputs from the fuzzer that happen to start
`FF FF` take the same path (one in 65,536). A new reproducer is committed as
the fuzzer found it, in the current layout.

Fuzz runs pass a per-target `-max_len` (the `TARGET_MAX_LEN` table in
`xtask/src/fuzz/args.rs`; `fuzz` and `fuzz-smoke` share it):

| Target           | `-max_len` | Why                                                                        |
| ---------------- | ---------- | -------------------------------------------------------------------------- |
| `terminal_state` | 32 KiB     | The longest seed is 16 KiB; longer inputs mostly cost time.                |
| `sixel_parse`    | 8 KiB      | Cost is in the declared raster and repeat counts, not input length.        |
| `string_caps`    | 128 bytes  | A spec is 5 header bytes plus a block of at most 64; the data is expanded. |
| every other      | 64 KiB     | Long enough for FREC streams and the like, short enough to be fast.        |

`string_caps` also runs with `-report_slow_units=12` (`TARGET_SLOW_UNIT_SECS` in the
same file; libFuzzer's default is 10 s): one input feeds up to 1 MiB and takes 3.7 to 5.5 s
idle, so default reports would only write noise. The 25 s timeout still catches a hang.

Replay and corpus merge never pass `-max_len`, so a committed reproducer of any
size replays whole.

## Directory layout and corpus policy

```text
fuzz/
  Cargo.toml, Cargo.lock   tracked
  fuzz_targets/<t>.rs      one harness per target
  src/lib.rs               helpers shared by more than one target, or needing unit tests
  src/host_media.rs        the private fixture and command builder of terminal_state_host_media
  seeds/<t>/               curated, small, COMMITTED, never written by any run
  dict/*.dict              libFuzzer dictionaries, COMMITTED, read by `fuzz` / `fuzz-smoke`
  regressions/<t>/         minimized crash reproducers, COMMITTED with the fix
  corpus/<t>/              local working corpus        (gitignored; a checkout of the
                           private corpus repository, see "Persistent corpus")
  artifacts/<t>/           crashes, OOMs, timeouts     (gitignored)
  target/                  build output                (gitignored)
  target/counted/          build output of the targets that count work
```

- **`seeds/<t>`** is hand-picked input that gets libFuzzer into interesting
  states quickly. Keep it small. A run reads it but writes new inputs to the
  working corpus (the first directory on the libFuzzer command line), never
  here.
- **`dict/`** holds libFuzzer dictionaries: lists of tokens (escape-sequence
  introducers, CSI/OSC/DCS/APC openers, sixel and kitty-graphics keys, OSC 66
  text-sizing keys, OSC 5522 clipboard and OSC 5113 file-transfer keys, wide and
  combining UTF-8) that libFuzzer splices into inputs, so a run does not have
  to rediscover `ESC [ ? 1 0 4 9 h` byte by byte. `xtask` passes
  `-dict=<repo>/fuzz/dict/<file>` to every `fuzz` and `fuzz-smoke` run (and so
  to the nightly job) for the targets that have one. `ansi_parser` and
  `terminal_state` share `ansi.dict`. `kitty_graphics_parse` uses
  `kitty_graphics.dict`, `osc99_parse` `osc99.dict`, `sixel_parse` `sixel.dict`,
  `kitty_clipboard_parse` `kitty_clipboard.dict`, `file_transfer_wire`
  `file_transfer.dict`, `config_toml` `config_toml.dict` and `layout_toml`
  `layout_toml.dict`: their own keys and values, taken from the kitty protocol specs,
  `config_example.toml` and `Documents/LAYOUT_FORMAT.md`. `frec_parse` and
  `frec_blocks` share `frec.dict` (the magic, version bytes, zlib headers and
  event variant names from `Documents/FREC_FORMAT.md`). The mapping is
  `dictionary_file_name` in `xtask/src/fuzz/dictionary.rs`. The structured
  session targets (`kitty_clipboard_session`, `file_transfer_session`, `multicell_ops`, `sgr_attributes`) have none: their input is decoded,
  not parsed. Replay and corpus merge do not use them. The
  repository is bound read-only at its real path inside the sandbox, so the
  file is visible there. A target with no mapping, or whose file is missing, runs
  without one.
- **`regressions/<t>`** holds minimized reproducers of bugs that have been
  **fixed**. Commit a reproducer here in the same PR as its fix. Do **not**
  commit a reproducer for a bug that still crashes: `fuzz-replay` replays this
  directory and is a required CI gate, so a live reproducer would block every PR.
  Attach an unfixed reproducer to the GitHub issue instead.
- **`corpus/`** and **`artifacts/`** are local working directories and are
  gitignored. The corpus is a **checkout of the private repository
  `fredsystems/freminal-fuzz-corpus`** (layout `<target>/<sha1>`), kept in sync
  with `cargo xtask fuzz-corpus pull` / `push` (see
  [Persistent corpus](#persistent-corpus)). It is never committed to this
  repository. **Seeds and regressions stay here**, in `seeds/` and
  `regressions/`: they are curated and reviewed, the corpus is machine-grown.
- Seeds and regressions are **byte-exact**: CR/LF, NUL, trailing whitespace and
  binary encodings are the point. They are excluded from the pre-commit text
  fixers (`extraExcludes` in `flake.nix`, which generates `.pre-commit-config.yaml`) and marked
  `binary` in `.gitattributes` so git never normalises them. Do not open and
  re-save them in an editor.

## Running locally

All commands run from the repository root. Enter the fuzz shell first, or prefix
each command with `nix develop .#fuzz --command`.

```bash
nix develop .#fuzz

cargo xtask fuzz-list                       # list targets (works on stable)
cargo xtask fuzz ansi_parser                # 300 s (the default), stop at first finding
cargo xtask fuzz osc99_parse --time 120     # 2 minutes
cargo xtask fuzz sixel_parse --time 600 --on-crash keep-going --jobs 4
cargo xtask fuzz-smoke --time 45            # every target, 45 s each (the default)
cargo xtask fuzz-replay                     # replay seeds + regressions, no fuzzing
cargo xtask fuzz-triage --names list.txt    # replay findings one by one, write reports
cargo xtask fuzz-issue-body --part details --names list.txt  # text for a run summary
cargo xtask fuzz-cmin ansi_parser           # minimise one working corpus
cargo xtask fuzz-cmin --all                 # minimise every working corpus
cargo xtask fuzz-corpus pull                # fetch the persistent corpus
cargo xtask fuzz-corpus push                # minimise, commit and publish it
```

Short aliases exist: `fz`, `fs`, `fr`, `ftr`, `fib`, `fcm`, `fl`, `fau`.

| Subcommand               | What it does                                                                                                                                                                                                                                                                                           |
|--------------------------|--------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `fuzz <t> [--time SECS]` | Builds the target and fuzzes it for `--time` seconds (default 300). `--on-crash stop` (default) ends at the first finding.                                                                                                                                                                             |
| `--on-crash keep-going`  | Fork mode (`-fork=<jobs>`, ignoring crashes, OOMs and timeouts): collects every finding as an artifact and keeps failed fork jobs' logs (see [Fork-job logs](#fork-job-logs)). `--jobs N` sets the workers; stop mode ignores it.                                                                      |
| `fuzz-smoke`             | Builds and fuzzes every target briefly in stop mode, prints a summary table, exits non-zero if any target failed.                                                                                                                                                                                      |
| `fuzz-replay`            | Lints and tests this crate, then runs every file in `seeds/<t>` and `regressions/<t>` once through its target, naming any file that fails. The CI gate.                                                                                                                                                |
| `fuzz-triage --names F`  | Replays the `<t>/<name>` findings listed in `F` once each, unforked. Writes a report `<artifacts>/<t>/replay/<name>.md` for every listed finding and a log `<name>.log` only for those replayed. `--first G` replays those in `G` first. The nightly run uses it.                                      |
| `fuzz-issue-body`        | Prints the nightly issue body (`--part body`) or run-summary details (`--part details`) from the findings lists and the reports above, in at most `--max-bytes` (60000) bytes. Alias `fib`.                                                                                                            |
| `fuzz-cmin <t>`          | libFuzzer merge: rewrites `<corpus-root>/<t>` as a minimal corpus with the same coverage.                                                                                                                                                                                                              |
| `fuzz-cmin --all`        | The same for every target; targets with no working corpus are skipped.                                                                                                                                                                                                                                 |
| `fuzz-corpus pull\|push` | Syncs the working corpus with the private corpus repository; see [Persistent corpus](#persistent-corpus).                                                                                                                                                                                              |
| `fuzz-audit <base>`      | Advisory release gate: for each `.rs` file changed since `<base>` under the parser, handler, buffer and protocol paths, lists the targets that reach its crate and every `HostCapabilities` value a target sets closed. Exits 0; works without the fuzz shell. See the `freminal-fuzz-coverage` skill. |

`fuzz-cmin` replaces the corpus by renaming, so an interrupted run is
recoverable. It merges `<corpus-root>/<t>` into `<t>.cmin`, parks the original
as `<t>.old`, renames `.cmin` into place and then deletes `.old`. On the next
run: if `<t>` is missing but `<t>.old` exists, the original is restored
automatically before minimising; if both exist, `xtask` stops and deletes
nothing (it cannot know which is the good corpus), so keep the one you want as
`<t>` and remove the other. A merge that produces no files from a non-empty
corpus is refused and leaves `<t>` untouched. If only the final deletion of
`.old` fails, the minimised corpus is already installed: `xtask` logs a warning
naming the leftover `.old` directory and succeeds, but the next `fuzz-cmin`
stops at the both-exist check until you delete it by hand.

Every run passes libFuzzer limits of 2048 MB RSS, 2048 MB per allocation and 25 s
per input.

The sandbox and directories are also available as flags on every command that
runs a fuzz binary: `--sandbox bwrap|none`, `--corpus-root DIR` and
`--artifacts-root DIR`. The two directories can be set through environment
variables:

| Variable                      | Default          | Meaning                                             |
| ----------------------------- | ---------------- | --------------------------------------------------- |
| `FREMINAL_FUZZ_CORPUS_DIR`    | `fuzz/corpus`    | Root of the working corpora (`<DIR>/<target>/`).    |
| `FREMINAL_FUZZ_ARTIFACTS_DIR` | `fuzz/artifacts` | Root receiving crash artifacts (`<DIR>/<target>/`). |

Relative paths resolve against the workspace root.

**Suggested cadence:** when you change parser, buffer or other code a target
covers, run that target for one to five minutes (`--time 60` to `--time 300`)
and run `cargo xtask fuzz-replay` before pushing.

### Targets that count work

Some targets assert on how much code an input ran, read from LLVM's profile
counters (`src/work.rs`). Today those are `terminal_state`, `consumer_work` and
`hint_targets`.
`xtask` does both things they need:

- it builds them with `-Cinstrument-coverage` and
  `-Cllvm-args=-runtime-counter-relocation`, added after any `RUSTFLAGS` you have
  set, under `fuzz/target/counted/` so the other targets are not rebuilt;
- it starts them with `LLVM_PROFILE_FILE` set, replacing any value you have. The
  file goes in the sandbox's private `/tmp`, or with `--sandbox none` in a
  private temporary directory that is removed when the run ends.

To run one by hand, set the variable yourself, to a path holding `%p` and `%c`,
as in [Triaging a finding](#triaging-a-finding). The list of counted targets is
in `xtask/src/fuzz/counted.rs`, next to the list of targets that need `gui`.

The counter checks at start-up that the flags reached the harness and the
parser. `consumer_work` also checks that they reached the GUI crate, by shaping
and searching a known screen, and refuses to run if either counts too little.

To build `consumer_work` by hand, in the fuzz shell:

```bash
cd fuzz
RUSTFLAGS='-Cinstrument-coverage -Cllvm-args=-runtime-counter-relocation' \
  cargo fuzz build consumer_work --features gui --target-dir target/counted
```

It shares `target/counted/` with `terminal_state`: the crates the GUI needs more
features of are compiled a second time and kept beside the first, so building
one target does not rebuild the other. The `consumer_work` library code has unit
tests, run with `cargo test --lib --features gui`, which `fuzz-replay` does.

### Scaling tests

`tests/scaling/` runs each consumer of terminal state (parsing, snapshots,
selection, word and line resolution, search, hint finding, idle compaction and
compression, resize) over content built at `N`, `2N` and `4N`, and fails if the counted work
grows more than 2.5 times for a doubling, or is more than the consumer's limit
for the state it reads. The first catches a quadratic too small to reach any
limit at these sizes, the second a loop that repeats a long piece of work for
every item. Planted loops with each fault are checked first, so a counter or a
check that cannot fail stops the run. The limits are in
`tests/scaling/consumers.rs` and the content in `tests/scaling/shapes.rs`.

A failure names the consumer, the content, the three sizes with their counts and
items read, and the limit passed. Do not raise a limit to hide one.

A window searches only the rows it shows for URLs, so some snapshot consumers
use a window tall enough to hold the whole wrapped line.

`cargo xtask fuzz-replay` runs them, in `target/counted/scaling/`. Cargo builds
every fuzz target along with an integration test, so a target that does not
compile fails this too. By hand, in the fuzz shell:

```bash
cd fuzz
host=$(rustc -vV | sed -n 's/^host: //p')
RUSTFLAGS='-Cinstrument-coverage -Cllvm-args=-runtime-counter-relocation' \
  cargo test --release --target "$host" --target-dir target/counted/scaling \
  --test scaling --no-run
LLVM_PROFILE_FILE='/tmp/freminal-work-%p%c.profraw' \
RUSTFLAGS='-Cinstrument-coverage -Cllvm-args=-runtime-counter-relocation' \
  cargo test --release --target "$host" --target-dir target/counted/scaling \
  --test scaling
```

Set `FREMINAL_SCALING_TABLE=1` to print every measurement.

### Coverage

The fuzz toolchain carries `llvm-tools-preview`, so a corpus can be turned into a
coverage report. From `fuzz/`, inside the fuzz shell:

```bash
# The corpus directory is optional.
cargo fuzz coverage --features uncounted base64 seeds/base64
# A target that calls into the GUI crate needs its feature as well.
cargo fuzz coverage --features uncounted,gui consumer_work seeds/consumer_work
```

`uncounted` leaves out the work assertions, whose counters a coverage build needs
for itself, and the binary prints a notice saying so. Without the feature, a
target that counts work panics on its first input. Use it for coverage only: an
`uncounted` binary panics if it is started for counting.

This runs the target once over each input (no fuzzing) and merges the result
into `fuzz/coverage/<target>/coverage.profdata`; cargo-fuzz finds
`llvm-profdata` itself. `llvm-cov` lives in the sysroot, at
`$(rustc --print sysroot)/lib/rustlib/<host>/bin/`, and reads that file together
with the instrumented binary, which cargo-fuzz builds under
`fuzz/target/<host>/coverage/`. Find it with:

```bash
find target/*/coverage -type f -perm -u+x -name base64
llvm-cov report <binary> -instr-profile=coverage/base64/coverage.profdata
```

`fuzz/coverage/` is git-ignored.

**Do not run `cargo fuzz coverage terminal_state` unsandboxed on a
workstation.** It runs the target binary directly, with none of the protection
described in "Why a sandbox", and `terminal_state` can read arbitrary paths and
delete kitty-marked temporary files. Every other target, including
`terminal_state_host_media`, is safe to run this way. For `terminal_state`,
either run the coverage-instrumented binary inside the `bwrap` command from
"Triaging a finding", or use a disposable environment.

### Persistent corpus

Coverage accumulates over days, so the working corpus is persisted in a
separate **private** git repository, `fredsystems/freminal-fuzz-corpus`, laid
out as `<target>/<sha1>` at its root. The corpus root (`fuzz/corpus`, or
`FREMINAL_FUZZ_CORPUS_DIR`) **is** the working tree of a clone of it.

Long local run:

```bash
cargo xtask fuzz-corpus pull     # clone (first time) or update the corpus
# ... fuzz as long as you like ...
cargo xtask fuzz-corpus push     # minimise, commit, publish
```

- **`pull`** clones the repository into the corpus root, or updates an existing
  checkout. Local corpus files that are not yet in the repository are first
  set aside in a local commit, then rebased onto the remote. It refuses to touch
  a root that is a checkout of some other repository, or a non-empty directory
  that holds anything other than target directories.
- **`push`** pulls again, runs `fuzz-cmin` on every target, commits whatever
  changed (`corpus: <host> <timestamp>`, with a per-target file count in the
  body) and pushes. If the remote moved in the meantime it fetches, rebases and
  pushes again, up to three pushes in all. It fails, publishing nothing, if the
  minimisation fails or if the root is not a checkout (run `pull` first).
  Minimisation also **deletes** corpus files whose coverage is redundant; that
  deletion is published too.
- **Merging is conflict-free.** libFuzzer names each corpus file by the SHA-1 of
  its content, so one name always means the same bytes. Two machines that find
  the same input add the same file, and a rebase can never hit a content
  conflict.
- **History can be squashed.** Only the latest tree matters; the repository's
  history exists to make concurrent pushes mergeable, and may be squashed and
  force-pushed by the maintainer whenever it grows too large. A checkout made
  before a squash needs a fresh clone (delete the corpus root and `pull`).
- **Options.** `--repo-url` / `FREMINAL_FUZZ_CORPUS_REPO` (default
  `https://github.com/fredsystems/freminal-fuzz-corpus.git`), `--corpus-root` /
  `FREMINAL_FUZZ_CORPUS_DIR`, `--artifacts-root` and `--sandbox` (applies to the
  minimisation `push` runs).
- **Authentication.** Locally, git uses your normal credentials for github.com
  (credential manager, `gh auth setup-git`, ssh via `--repo-url`, ...) and may
  prompt. In CI, the `PAT` repository secret is passed to the pull and push
  steps as `FREMINAL_FUZZ_CORPUS_TOKEN`; `xtask` hands it to git through an
  inline credential helper that reads it from the environment, so it never
  appears in a command line or on disk, and git never prompts.
- **Adopting an existing local corpus.** If `fuzz/corpus` already holds a corpus
  from before the repository existed (only target directories, plus `.cmin` /
  `.old` scratch directories), `pull` turns it into a checkout in place: files
  that are already in the repository are identical by name, and everything else
  stays untracked until `push` commits it.
- **Why private.** Corpus inputs are by construction close to the inputs that
  crash the code, including crashes behind advisories that are still open.

Recipe for a long local run over every target:

```bash
cargo xtask fuzz-corpus pull
for t in $(cargo xtask fuzz-list); do
  cargo xtask fuzz "$t" --on-crash keep-going --jobs 4 --time 1200
done
cargo xtask fuzz-corpus push
```

That is 20 minutes per target; findings land in `fuzz/artifacts/<t>/`.

### Why a sandbox

`terminal_state` drives the real terminal handler end to end, including kitty
graphics `t=f` / `t=t` / `t=s` transmission. Those paths **read arbitrary
paths** and **delete files that are marked as kitty temporaries** under `/tmp`
and `/dev/shm`. A fuzzer will happily generate such a payload, so an unsandboxed
local run can delete real files.

By default (`--sandbox bwrap`, Linux only) every fuzz process runs under
bubblewrap: a read-only root, a fresh `/dev` and `/proc`, **private empty tmpfs
mounts over `/tmp` and `/dev/shm`**, all namespaces unshared (so no network),
and only the corpus and artifact directories bound read-write. Consequences:

- **Read-only inputs must not live under `/tmp` or `/dev/shm`**: the sandbox
  replaces both with empty tmpfs mounts, so a binary, seed directory or corpus
  being minimised there would be invisible inside it, and `xtask` refuses
  them. The writable corpus and artifact directories may live anywhere: they
  are bound into the sandbox after the tmpfs mounts, so they stay visible.
- The build step is never sandboxed (it needs the network and writes
  `fuzz/target`); only the fuzz binary is.
- `terminal_state_host_media` is the exception: it allows the same media but
  does not forward stream bytes. It decodes the input into commands and builds
  each escape sequence itself, naming only entries of a private per-iteration
  directory (under the process temp dir) and, on Linux, private objects under
  `/dev/shm` whose names carry a per-process prefix; the fixture is removed
  when the iteration ends. It cannot reach a real file or object, so it is safe
  under `--sandbox none` (which the required CI replay uses). Do not "fix"
  its coverage gaps by forwarding raw bytes to it: that would make it as
  dangerous as `terminal_state` without the sandbox.
- `file_transfer_session` writes files, so it runs under the sandbox by default.
  It is hermetic like `terminal_state_host_media`: every path is inside a
  private per-execution directory, its `root/` is the file-transfer home and is
  checked to be so before anything runs (`set_file_transfer_home` falls back to
  the real home for a path it cannot use, so the check is the guard), every
  symbolic link the fixture makes points inside the directory, and every name
  the harness can send (a file name, a link target, a receive path) leads
  inside it too, except one receive path that does not exist and is only ever
  read; a receive is approved only when every path it carries is inside it.
  One execution in sixteen also builds a large fixture (a sparse 12 MiB file
  and a directory of 1,200 entries), so the work and listing bounds can be
  exceeded. The sandbox is the second line:
  the target exists to find a confinement bug, and a confinement bug is a
  write outside the fixture. Fuzzing it must use the default sandbox: pass
  `--sandbox none` only in a disposable environment. The required CI replay
  does run it with `--sandbox none` and writes into a real temp dir; that is
  safe because the seeds and regressions are hermetic (every path they name is
  inside the fixture, which the replay removes), not because the replay is
  sandboxed.
- `--sandbox none` runs on the host. Use it **only in disposable environments**
  (CI VMs, throwaway containers). Never on a workstation with data you care
  about. The bwrap sandbox is Linux-only, so on other platforms you must pass
  `--sandbox none` and accept that risk knowingly.

### Exit codes: what counts as a failure

`xtask` classifies the fuzz process exit code:

| Exit code                  | Meaning                                                      | Stop mode (default)   | `keep-going` mode     |
| -------------------------- | ------------------------------------------------------------ | --------------------- | --------------------- |
| `0`                        | Clean                                                        | pass                  | pass                  |
| `77`                       | Crash (libFuzzer `-error_exitcode`; ASan is mapped here too) | fail                  | pass with a warning   |
| `70`                       | Timeout (`-timeout_exitcode`)                                | fail                  | pass with a warning   |
| `71`                       | Out of memory (RSS or malloc limit)                          | fail                  | pass with a warning   |
| `72`                       | Interrupted (SIGINT)                                         | fail (infrastructure) | fail (infrastructure) |
| other / killed by a signal | Usage error or infrastructure problem                        | fail (infrastructure) | fail (infrastructure) |

In fork mode libFuzzer's parent exits with the **last** child's exit code, so a
finding code means "the run completed and the last worker hit a finding", not
"the run broke". Equally, a clean `0` does not mean nothing was found: the last
worker usually exits cleanly after the time budget stops it. A keep-going run
therefore never trusts the exit code for findings: it counts the new
`crash-`/`oom-`/`timeout-`/`leak-`/`slow-unit-` artifacts and always prints how
many there are and where. Artifact names are content hashes, so re-finding a
known input writes no new file; when nothing is new but the directory already
holds finding files, the summary says how many. It fails only when the run
itself did not complete.
AddressSanitizer would exit `1` by default, which collides with libFuzzer usage
errors, so `xtask` appends `exitcode=77` to `ASAN_OPTIONS` (after any value you
already set) so that every sanitizer finding reports as `77`.

### Fork-job logs

In fork mode libFuzzer runs each job with its output in a temporary log, copies
only the lines containing `ERROR:` to its own output, and deletes the log. A
Rust panic and its backtrace contain no such line, so they would be lost. To
keep them, a keep-going run starts the fuzz binary with `argv[0]` set to the
`xtask` executable: libFuzzer starts every job through its own `argv[0]`, so
each job runs through `xtask`, which runs the real binary and, when the job does
not end cleanly, keeps the last 256 KiB of its output in
`<artifacts>/<t>/worker-logs/`. After the run each kept log is renamed after the
finding it records (`crash-<hash>.log`); a log that records none, or only slow
units, keeps its `worker-<pid>-<n>.log` name. At most 64 logs are kept per
target: the cap counts only this run's logs (logs left by an earlier run do not
use it up), and a job that finds an artifact whose log was already kept is a
duplicate and takes no slot. Logs left by an earlier run that name no artifact
are removed when the run starts.

A job that reports a slow unit usually ends cleanly, and the duration libFuzzer
printed for it is nowhere else. From the last 256 KiB of every job log, `xtask`
therefore writes the two lines that report each slow unit (`Slowest unit: <N> s:`
and `Test unit written to <path>`) to `worker-logs/slow-unit-<hash>.log`, unless
that file exists. At most 64 of these are kept per target per run, counted apart,
so slow units never use the slot of a failed job's log.

Fork-job logs are kept on Linux only, because only Linux can open a job's
write-only log again for reading; on other platforms a keep-going run works as
before, without logs and without the worker warning below.

The worker is the built `xtask` executable itself, started again for every fork
job, so do not rebuild `xtask` (any `cargo xtask`, `cargo build` or a flake
rebuild that replaces it) while a keep-going run is going: the jobs still to
start would run the new binary.

libFuzzer starting jobs through `argv[0]` is not a documented interface, so the
run checks that it happened: every job that went through `xtask` is counted, the
count is written to `<artifacts>/<t>/fork-worker-jobs`, and a count of `0` is
reported as a warning (and, in the nightly run, in the run summary and the
findings issue). The count file is written only for a run that completed, so a
missing file means the run did not complete (the nightly run already records
that as an infrastructure failure) and is never read as a count of `0`. If the
substitution cannot be set up, the binary runs directly, exactly as it would
without it, and the count is `0`.

Every fuzz process `xtask` starts gets `RUST_BACKTRACE=1` unless you set the
variable yourself, so a panic prints a backtrace. It never gets `GH_TOKEN`,
`GITHUB_TOKEN` or the corpus token.

`cargo xtask fuzz-triage --names <file>` replays each finding listed in the file
(`<t>/<name>` per line, names as found in `<artifacts>/<t>/`) once, unforked,
with the same limits as `fuzz-replay`, and writes
`<artifacts>/<t>/replay/<name>.md` for every listed finding, a short report, and
`<name>.log` (the output, last 1 MiB) only for a finding it replayed (a stale
log of an earlier run is removed for the others). The report says whether the
replay reproduced the finding, did not reproduce it, failed, or was not run,
followed by the panic and backtrace (or libFuzzer's error report). **"Did not
reproduce"** means the input ran cleanly when replayed on its own, so the cause
is not in that input alone; the report then quotes the fork job's own log, if
one was kept, which is the only record of the failure. A `slow-unit-*` finding
is expected to run cleanly, so its report states how long the replay took, the
duration the fuzz run saw (when it was kept) and the command that runs the input
again; wall time depends on the load of the machine, so the two durations can
differ. A run replays at most 50 findings (`--max-findings`) and starts no
replay after 300 s (`--time-budget`); the rest are listed as not replayed. Slow
units get only the slots the other findings leave, and are replayed last. Among
the slow units, and among the rest, findings listed in the `--first` file are
chosen before the others, and within each of those two groups the choice goes
round-robin over the targets (one finding per target per pass, a target's own
order kept), so one noisy target cannot take every slot. A replay still running
after 60 s (twice libFuzzer's 25 s per-input timeout, plus a margin) is killed
and reported as failed. The directories of the runner's checkout and home are
shown as `<repo>` and `~` in the reports, and invisible Unicode format
characters are dropped from quoted output.

`cargo xtask fuzz-issue-body` builds the text the nightly run publishes from
those reports: `--part body` is the tracking-issue body (counts, a per-target
table, the new findings listed by name, at most 200, the worker warning and the
replay reports), `--part details` is the worker warning and the reports of all
findings, for the run summary. Its output is **never longer than `--max-bytes`**
(default 60,000; GitHub's limit is 65,536 characters): the closing text is
reserved first, a report is added whole or not at all, a finding without one
(not replayed, invalid name, over the limit) is counted in a line that points
at the artifact, and every name is checked before it is used in a path. If the
body cannot hold everything, the details go first, then the closing sentence,
the worker warning and the table; the listed names, which later runs dedupe
against, are never shortened (if they alone do not fit, the command fails and
prints nothing).

## Triaging a finding

1. **Locate the input.** A stop run prints where to look: crashes land in
   `fuzz/artifacts/<t>/` (or `$FREMINAL_FUZZ_ARTIFACTS_DIR/<t>/`) as
   `crash-*`, `oom-*` or `timeout-*`. For nightly findings, download the
   `fuzz-nightly-findings` artifact from the workflow run. Next to each input it
   holds `replay/<name>.md` (the report; there is one for every listed finding)
   and, when it was replayed, `replay/<name>.log` (the replay's output; absent
   for a finding past the replay limits, a target that did not build, a missing
   artifact file and a replay that could not be started). It also holds
   `worker-logs/<name>.log` (the fork job's output, or for a slow unit the two
   lines that report it) when one was kept; at most 64 of each are kept per
   target per run, and only on Linux, so it can be absent; see
   [Fork-job logs](#fork-job-logs).
2. **Reproduce** by running the built binary on the file. Replace
   `<host-triple>` with the output of `rustc -vV | sed -n 's/^host: //p'`
   (for example `x86_64-unknown-linux-gnu`):

   ```bash
   fuzz/target/<host-triple>/release/<t> fuzz/artifacts/<t>/crash-<hash>
   ```

   A target that counts work (see
   [Targets that count work](#targets-that-count-work)) is built under
   `fuzz/target/counted/` instead, and panics unless `LLVM_PROFILE_FILE` is set:

   ```bash
   LLVM_PROFILE_FILE='/tmp/freminal-work-%p%c.profraw' \
     fuzz/target/counted/<host-triple>/release/<t> fuzz/artifacts/<t>/crash-<hash>
   ```

   For `terminal_state` (and when in doubt, for any target) reproduce under the
   same sandbox `xtask` uses. The input file must not live under `/tmp` or
   `/dev/shm` (the sandbox hides both):

   ```bash
   bwrap --ro-bind / / --dev /dev --proc /proc \
     --tmpfs /tmp --tmpfs /dev/shm \
     --setenv TMPDIR /tmp \
     --setenv LLVM_PROFILE_FILE '/tmp/freminal-work-%p%c.profraw' \
     --unshare-all --die-with-parent --new-session -- \
     "$PWD/fuzz/target/counted/<host-triple>/release/<t>" \
     "$PWD/fuzz/artifacts/<t>/crash-<hash>"
   ```

   Set `RUST_BACKTRACE=1` for a Rust panic backtrace.

3. **Minimize.** Inside `fuzz/`, in the fuzz shell:

   ```bash
   cd fuzz
   cargo fuzz tmin <t> artifacts/<t>/crash-<hash>
   ```

   `cargo fuzz tmin` runs the target **unsandboxed** and builds it without the
   counting flags, so use it directly only for targets that neither need the
   sandbox nor count work. For `terminal_state` and the other counted targets,
   run libFuzzer's
   minimiser inside the same `bwrap` command as above, binding a writable output
   directory (outside `/tmp`) with an extra `--bind <dir> <dir>` placed before
   `--unshare-all`, and pass
   `-minimize_crash=1 -runs=10000 -exact_artifact_path=<dir>/minimized` after
   the binary.

4. **File a GitHub issue** with the minimized reproducer attached, the target
   name and the sanitizer or panic output. Do not commit the reproducer yet if
   the bug is still open (see the corpus policy above).
5. **Fix PR.** The PR that fixes the bug adds, in one commit series:
   - the minimized reproducer as `fuzz/regressions/<t>/<descriptive-name>`, so
     `fuzz-replay` guards against the bug returning; and
   - a unit or regression test in the **owning crate** (`freminal-buffer`,
     `freminal-common`, `freminal-terminal-emulator`, ...). The fuzz replay is a
     safety net, not a substitute for a focused test next to the code.

## CI

| Job / workflow   | Where                                | Gate                                                                                                                                                             |
| ---------------- | ------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `fuzz-replay`    | `.github/workflows/ci.yml`           | **Required** (part of `CI Success`). `cargo xtask fuzz-replay --sandbox none` (lints and tests this crate first). Deterministic: a failure is a real regression. |
| `fuzz-smoke`     | `.github/workflows/ci.yml`           | **Advisory** (`continue-on-error`). `cargo xtask fuzz-smoke --time 30 --sandbox none`; results go to the step summary and the `fuzz-smoke-artifacts` artifact.   |
| `Fuzz (nightly)` | `.github/workflows/fuzz-nightly.yml` | Not a PR check. Self-hosted, keep-going; `fuzz-corpus pull` first, `fuzz-corpus push` (minimise, commit, publish) last.                                          |

CI passes `--sandbox none` because bubblewrap cannot create user namespaces on
the hosted runners, which are disposable VMs anyway.

### Nightly run

`fuzz-nightly.yml` runs on `workflow_dispatch` only (inputs: `window`, `none` by
default; `minutes_per_target`, empty by default; `jobs`, default 8).
github-ci-exporter's scheduler, configured in fredsystems/nixos, dispatches it
daily at 01:00 UTC with `window: nightly`. It must **never** be
triggered by `pull_request` or `pull_request_target`: the repository is public
and the job runs on a self-hosted machine, so only maintainer-controlled code may
reach it.

**Time plan.** Each target's minutes come from [`nightly-plan.txt`](nightly-plan.txt)
(109 minutes in total, 113 while a temporary increase noted there lasts). Targets whose coverage was still growing get more time,
and plateaued ones get a short top-up run. Retune it after long runs: compare
`cov` / `ft` growth over the last quarter of each target's run. A manual
dispatch with `minutes_per_target` set gives every target that many minutes
instead.

**Reading a run.** `cargo xtask fuzz-report <log>...` summarises downloaded
logs (`gh run view <run-id> --log > run.log`; nothing here touches the
network). It prints one markdown table per log, one row per target:
planned and actual minutes, the build time, `cov` and `ft` at the start and
end of the run, the share of that growth that came in the last quarter of the
run, exec/s (total executions over the last reported time), the corpus size
before and after the push's minimisation, and the finding count. A line under
the table gives the time outside fuzzing: pull, per-target builds, corpus load
and push. A target whose log has no fork-mode stats lines gets dashes.
A target that finished no job, ended well before its planned time, or spent more
than half its run loading its corpus is named under the table.

`cargo xtask fuzz-report --step-log <file>` judges a run while it is going. The
file is a copy of what the fuzz step printed, standard output and standard error
both. It has no times, so the first stats line stands in for loading. The report
compares it with the fuzz crate's targets, and writes two lists, one sentence a
line without figures, each starting with the target's name:

- `--not-fuzzed <file>`: targets the job never started, those that finished no
  job, and those that executed nothing because every fork job died.
- `--doubtful <file>`: targets that mostly loaded their corpus, ended well before
  their planned time, or have coverage more than a tenth below the highest they
  had in the logs given with `--previous <file>` (a downloaded log of an earlier
  run; repeatable). A log that cannot be used is named and the others are used.
  A target with no earlier figure is said not to have been compared.

Both files are written even when empty. The exit code says only whether the
report could be made: it is not zero when the step log cannot be read or holds
no target, or a list cannot be written, and nothing the report says changes it.
The nightly run does this itself (see below), so nobody has to remember to.

**Temporary files.** The fuzz and push steps point `TMPDIR` at `$RUNNER_TEMP/tmp`,
which is on the runner unit's tmpfs. Otherwise libFuzzer's fork and merge
temporary files land in the unit's `/tmp` on the root NVMe, where fork mode was
measured writing about 4 MB/s (50-90 GB a night). The memory cost is the
in-flight jobs' temporary files, expected to be tens of MB.

**Nightly window.** The runner shares fredhub with the NixOS fleet's CI. That
CI is light (most builds come from the binary cache), and the runner's systemd
unit runs at the lowest CPU and I/O priority, so fleet builds win the CPU
whenever they overlap. A `window: nightly` run must finish by 08:00 UTC, which
keeps its memory out of the afternoon CI peak. If it starts late, every
target's time is scaled down proportionally, and it skips when less than a
quarter of the plan fits. A `window: none` dispatch is not limited. The
SCHEDULING comment in the workflow has the measurements.

Runner contract:

- labels `self-hosted`, `Linux`, `freminal-fuzz`;
- `nix` (flakes enabled) on `PATH`;
- registered **non-ephemeral** (recommended): the work directory, including
  `fuzz/target`, then survives between jobs and saves a cold build. This is
  only a build-cache optimisation; nothing breaks if the work directory is
  wiped.

The runner needs **no persistent corpus directory**. The job sets
`FREMINAL_FUZZ_CORPUS_DIR` to a directory under the runner's temp dir, runs
`fuzz-corpus pull` (a failed pull fails the job before any fuzzing), fuzzes, and
then runs `fuzz-corpus push` (`if: always()` after a successful pull, so progress
is published even when a target had an infrastructure failure, but never after a
failed pull). Both steps authenticate with the `PAT` repository secret as
`FREMINAL_FUZZ_CORPUS_TOKEN`, set on those two steps only. Secrets are
available because the workflow runs only on `workflow_dispatch`.
`PAT` needs read/write access to the corpus repository.

Each target runs with `--on-crash keep-going --sandbox none` (the hardened
systemd unit of the runner is the sandbox). Findings are listed in the run
summary, uploaded as the `fuzz-nightly-findings` artifact (30 days), and
reported in a single tracking issue titled **"Fuzzing: findings from nightly
run"** (an existing open issue gets a comment, otherwise one is created).
After the fuzzing, a `Find new findings` step (only `gh`, `jq` and `grep`; best
effort) lists the findings the issue has not been told about, and a
`Replay findings` step runs `fuzz-triage` over the run's findings (no secrets in
its environment) with those first, so the artifact carries each finding's
replay report and, where there is one, its replay log and fork-job log (a
finding that was not replayed has a report but no replay log, and the worker
keeps at most 64 fork-job logs per target). The issue body is rendered by
`cargo xtask fuzz-issue-body` under a hard 60,000-byte cap and quotes the
reports of the new findings; the rest are counted and left to the artifact. The
sync step computes the new findings itself rather than reuse the early list, so
it does not depend on a best-effort step. A target whose fork jobs did not run
through the `xtask` worker is
named in a warning in the run summary and the issue.
Infrastructure failures (build errors, missing tools, interrupted runs) fail the
job without aborting the remaining targets.

After the corpus push, the run judges itself: `fuzz-report --step-log` reads the
fuzz step's output, with the logs of up to five earlier runs that fuzzed, from
the newest ten completed runs of `main`, as `--previous` (fetched with `gh`, which
is what `actions: read` is for; skipped nights are passed over), and its report
goes into the run summary.

| What it finds | The job | Where it is said |
| --- | --- | --- |
| A target not fuzzed: never started, no job finished, nothing executed | fails, at the end | error annotation, summary |
| A target in doubt: mostly loading, ended early, coverage lower | passes | warning annotation, summary, tracking issue |
| The run cannot be judged | fails | error annotation |
| Findings | unchanged by them | summary, artifact, tracking issue |

A grown corpus or a late start can put a target in doubt, so doubt does not fail
the job: red nights that are normal stop being read. The issue is told a line
again only when it has not said it for 14 days. Not fuzzed means nothing was tested, which a
passing job would hide.

## Adding a new target

1. Create `fuzz_targets/<t>.rs` starting with `#![no_main]` and a `//!` doc
   comment that states what the target covers, what it deliberately does **not**
   call, and the invariants asserted (or "none beyond does not panic, hang or run
   out of memory"). If the target can touch the filesystem or process
   environment, say so and make sure the sandbox covers it.
2. Add a `[[bin]]` entry to `Cargo.toml` (`name`, `path`, and `test = false`,
   `doc = false`, `bench = false` like the existing ones). `xtask` discovers
   targets from these entries.
3. Create `seeds/<t>/` with a few small, meaningful inputs (`xtask` requires the
   directory to exist).
4. Create `regressions/<t>/` containing an empty `.gitkeep`.
5. Add a row to the [Targets](#targets) table above.
6. Run `cargo xtask fuzz-list`, `cargo xtask fuzz <t> --time 60` and
   `cargo xtask fuzz-replay`.

## Bumping the nightly toolchain

The nightly is pinned by date so `nix flake update` cannot silently move it.
Edit `fuzzNightlyDate` in `flake.nix`. The date must exist in the locked
`rust-overlay` revision (`manifests/nightly/<year>/<date>.nix`); if it does not,
evaluation fails with a missing-attribute error, and you need to update the
`rust-overlay` input first. Afterwards run `cargo xtask fuzz-replay` in the new
shell.
