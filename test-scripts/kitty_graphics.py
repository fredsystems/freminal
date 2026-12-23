#!/usr/bin/env python3

"""Manual exerciser for the kitty graphics protocol.

Run this INSIDE a freminal window. This script is NOT a unit test and is NOT
wired into CI: it emits real kitty graphics APC escape sequences to your
terminal and, for most steps, reads the response bytes freminal writes back
to the PTY (`i=<id>[,I=<n>][,p=<p>] ; OK-or-ERROR`). A human has to watch the
terminal to confirm images actually appear/animate/move/vanish as expected;
the response bytes alone only prove the protocol-level bookkeeping succeeded.

Reference: `Documents/KITTY_PROTOCOL_REFERENCE.md`, "Graphics protocol
completion" section -- the envelope, the action-dependent control key table,
animation semantics, unicode placeholders, relative placements, delete
targets, transmission media, response format, compression, and storage
quotas are all documented there.

Usage:
    python3 test-scripts/kitty_graphics.py

The script presents a numbered menu (or `a` to run all steps in order,
pausing between each). Watch the terminal for the described visual result
and compare the printed wire bytes / responses against the reference doc.

Response reading uses `termios`/`tty`/`select` and is POSIX-only. On
platforms without those modules (e.g. Windows) the send-only steps still
work; steps that read a response will note that response reading is
unavailable there.
"""

from __future__ import annotations

import base64
import sys
import time
import zlib

try:
    import select
    import termios
    import tty

    _POSIX_TTY = True
except ImportError:  # pragma: no cover - Windows has no termios/tty
    _POSIX_TTY = False

ESC = "\x1b"
ST = "\x1b\\"  # String Terminator: ESC backslash
APC_START = "\x1b_G"  # APC (ESC _) followed by the kitty graphics marker 'G'

# Row/column diacritics for unicode placeholders. This is only
# the first two entries of the full `rowcolumn-diacritics.txt` table
# (khaledhosny/rowcolumn-diacritics, also used by kitty/iTerm2); that's all
# that's needed to address a 2x2 grid (rows/cols 0 and 1) in step 9.
ROWCOL_DIACRITICS = ["\u0305", "\u030d"]  # index 0 -> row/col 0, index 1 -> row/col 1
PLACEHOLDER_CODEPOINT = "\U0010eeee"


def escaped(data: bytes) -> str:
    """Render bytes as a human-readable escaped string for display."""
    out = []
    for b in data:
        if b == 0x1B:
            out.append("\\x1b")
        elif 0x20 <= b < 0x7F:
            out.append(chr(b))
        else:
            out.append(f"\\x{b:02x}")
    return "".join(out)


def build_apc(control: str, payload: bytes = b"") -> bytes:
    """Build one kitty graphics APC escape sequence.

    `control` is the already-comma-joined `key=value` control string (never
    base64 itself). `payload` is raw bytes -- pixel data, a PNG, a file
    path, or a shared-memory object name -- which this function base64-
    encodes per the wire format. An empty payload omits the `;` separator
    entirely (freminal's parser tolerates both forms).
    """
    if payload:
        b64_payload = base64.b64encode(payload).decode("ascii")
        return f"{APC_START}{control};{b64_payload}{ST}".encode("ascii")
    return f"{APC_START}{control}{ST}".encode("ascii")


def emit_apc(control: str, payload: bytes = b"") -> None:
    """Write one kitty graphics APC escape sequence and print what was sent."""
    sequence = build_apc(control, payload)
    print(f"    sending: {escaped(sequence)}")
    sys.stdout.buffer.write(sequence)
    sys.stdout.buffer.flush()


def emit_apc_silent(control: str, payload: bytes = b"") -> None:
    """Write one APC without printing anything.

    The steps that position the cursor by hand need this: a printed line
    would move the cursor and the image would land on the wrong row. Callers
    add `q=2` so no reply is written back either.
    """
    sys.stdout.buffer.write(build_apc(control, payload))
    sys.stdout.buffer.flush()


# How long a step that waits for the user's consent prompt listens for its
# reply: freminal refuses a request that nobody answers after 30 seconds, so
# this covers that window and the refusal that follows it.
CONSENT_WAIT_SECONDS = 35.0


def read_response(timeout: float = 3.0, stop_at_reply: bool = False) -> bytes:
    """Read whatever bytes are available on stdin within `timeout` seconds.

    With `stop_at_reply`, returns as soon as a whole reply (ending in the
    string terminator) has arrived instead of listening for the full
    `timeout`; a step that waits for the user uses it so a quick answer does
    not cost the whole wait.

    Puts the tty into raw mode so escape sequences freminal writes back
    (the `i=<id>[,I=<n>][,p=<p>] ; OK-or-ERROR` responses) arrive unmangled.
    Always restores the original terminal mode. POSIX-only; returns b"" with
    a printed note on platforms without termios/tty/select.
    """
    if not _POSIX_TTY:
        print("    (response reading is POSIX-only; skipping on this platform)")
        return b""

    fd = sys.stdin.fileno()
    old_settings = termios.tcgetattr(fd)
    collected = bytearray()
    try:
        tty.setraw(fd)
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                break
            ready, _, _ = select.select([fd], [], [], remaining)
            if not ready:
                break
            chunk = sys.stdin.buffer.read1(4096)  # type: ignore[attr-defined]
            if not chunk:
                break
            collected.extend(chunk)
            if stop_at_reply and collected.endswith(ST.encode("ascii")):
                break
            # Small grace period to catch the rest of a multi-byte sequence
            # that may arrive in a second read() burst.
            time.sleep(0.05)
    finally:
        termios.tcsetattr(fd, termios.TCSADRAIN, old_settings)
    return bytes(collected)


def print_response(data: bytes) -> None:
    if data:
        print(f"    received: {escaped(data)}")
    else:
        print(
            "    no response received (was q=1/q=2 set, suppressing it? is "
            "this actually a freminal window?)"
        )


def pause(prompt: str = "Press Enter to continue...") -> None:
    try:
        input(f"    {prompt}")
    except EOFError:
        pass


def step_header(number: int, title: str, description: str) -> None:
    print()
    print(f"=== Step {number}: {title} ===")
    print(f"    {description}")


# ---------------------------------------------------------------------------
# Pixel data generators (stdlib only, no image libraries)
# ---------------------------------------------------------------------------


def rgba_solid(width: int, height: int, color: tuple[int, int, int, int]) -> bytes:
    """Raw RGBA pixel data (f=32) for a `width` x `height` solid-color image."""
    return bytes(color) * (width * height)


def rgba_quadrants(size: int) -> bytes:
    """Raw RGBA pixel data for a `size` x `size` four-quadrant test image.

    Top-left = red, top-right = green, bottom-left = blue, bottom-right =
    yellow. `size` must be even. Used so that a source-rect crop (step 5,
    step 14) produces a visibly different result than the full image.
    """
    half = size // 2
    red = (255, 0, 0, 255)
    green = (0, 255, 0, 255)
    blue = (0, 0, 255, 255)
    yellow = (255, 255, 0, 255)
    out = bytearray()
    for y in range(size):
        for x in range(size):
            if x < half and y < half:
                out.extend(red)
            elif x >= half and y < half:
                out.extend(green)
            elif x < half and y >= half:
                out.extend(blue)
            else:
                out.extend(yellow)
    return bytes(out)


def sgr_fg_truecolor(image_id: int) -> str:
    """SGR truecolor foreground escape carrying `image_id` in R/G/B."""
    r = (image_id >> 16) & 0xFF
    g = (image_id >> 8) & 0xFF
    b = image_id & 0xFF
    return f"{ESC}[38;2;{r};{g};{b}m"


def placeholder_cell(row: int, col: int) -> str:
    """One unicode-placeholder cell: codepoint plus row/col diacritics."""
    return PLACEHOLDER_CODEPOINT + ROWCOL_DIACRITICS[row] + ROWCOL_DIACRITICS[col]


# ---------------------------------------------------------------------------
# Individual test steps
# ---------------------------------------------------------------------------


def step_01_query() -> None:
    step_header(
        1,
        "Query support (a=q)",
        "A query never displays or stores anything -- it just asks 'could "
        "you handle this?'. Expect a bare OK response for i=1, f=32.",
    )
    emit_apc("a=q,f=32,s=1,v=1,i=1", rgba_solid(1, 1, (255, 255, 255, 255)))
    print_response(read_response())


def step_02_transmit_and_display() -> None:
    step_header(
        2,
        "Transmit + display a small RGBA image (a=T)",
        "A 4x4 four-quadrant image (red/green/blue/yellow corners) appears "
        "at the cursor as image id 1. Expect an OK response for i=1.",
    )
    emit_apc("a=T,f=32,s=4,v=4,i=1", rgba_quadrants(4))
    print_response(read_response())


def step_03_transmit_then_put() -> None:
    step_header(
        3,
        "Transmit-only (a=t) then Put (a=p)",
        "Transmit a 4x4 solid green image as id 2 with a=t -- nothing "
        "should appear yet. Then a=p,i=2 displays it at the cursor. Expect "
        "an OK for both the transmit and the put.",
    )
    emit_apc("a=t,f=32,s=4,v=4,i=2", rgba_solid(4, 4, (0, 255, 0, 255)))
    print_response(read_response())
    print("    Nothing should be visible yet (transmit-only). Putting now...")
    emit_apc("a=p,i=2")
    print_response(read_response())


def step_04_put_with_size_override() -> None:
    step_header(
        4,
        "Put with display size override (c=/r=)",
        "Puts image 2 (the solid green 4x4 from step 3) again, stretched "
        "to 8 columns x 4 rows via c=8,r=4. Expect the same green image, "
        "wider than before, plus an OK response.",
    )
    emit_apc("a=p,i=2,c=8,r=4")
    print_response(read_response())


def step_05_put_source_rect_crop() -> None:
    step_header(
        5,
        "Put with source-rect crop straddling all four quadrants (x/y/w/h)",
        "Puts image 1 (the four-quadrant image from step 2) cropped to the "
        "2x2 pixel region starting at (1,1). Since the quadrant boundary is "
        "at pixel 2, this crop takes one pixel from each quadrant: expect a "
        "small 2x2 swatch containing one red, one green, one blue, and one "
        "yellow pixel -- NOT a clean single-color square.",
    )
    emit_apc("a=p,i=1,x=1,y=1,w=2,h=2")
    print_response(read_response())


def step_06_image_number_reference() -> None:
    step_header(
        6,
        "Image number reference (I=)",
        "Transmits a 2x2 solid purple image with I=13 and no i= -- "
        "freminal assigns a fresh image id and records it as the newest "
        "image numbered 13. Expect the response to echo i=<assigned-id>,"
        "I=13. Then a=p,I=13 puts that same image by number: expect the "
        "purple square to appear, echoing the same i=,I=13 pair.",
    )
    emit_apc("a=T,f=32,s=2,v=2,I=13", rgba_solid(2, 2, (128, 0, 128, 255)))
    print_response(read_response())
    print("    Putting by number (I=13) now...")
    emit_apc("a=p,I=13")
    print_response(read_response())


def step_07_animation() -> None:
    step_header(
        7,
        "Animation: frames (a=f), run/stop (a=a)",
        "Transmits a 4x4 red image as id 3 (root/frame 1), adds a green "
        "frame 2 and a blue frame 3 (each with a 500ms gap), then runs the "
        "animation (a=a,s=3,v=1 = run, loop forever). Expect the square at "
        "id 3 to cycle red -> green -> blue -> red... Press Enter to stop "
        "(a=a,s=1) once you've watched it cycle a few times.",
    )
    emit_apc("a=T,f=32,s=4,v=4,i=3", rgba_solid(4, 4, (255, 0, 0, 255)))
    print_response(read_response())
    emit_apc("a=f,i=3,s=4,v=4,z=500", rgba_solid(4, 4, (0, 255, 0, 255)))
    print_response(read_response())
    emit_apc("a=f,i=3,s=4,v=4,z=500", rgba_solid(4, 4, (0, 0, 255, 255)))
    print_response(read_response())
    print("    Running the animation (infinite loop)...")
    emit_apc("a=a,i=3,s=3,v=1")
    print_response(read_response())
    pause("Watch it cycle red/green/blue, then press Enter to stop it...")
    emit_apc("a=a,i=3,s=1")
    print_response(read_response())


def step_08_animation_compose() -> None:
    step_header(
        8,
        "Animation compose (a=c)",
        "Composes frame 1 (the red root frame of image 3) onto frame 2 "
        "(currently green), full-size, alpha-blended. Since red is fully "
        "opaque this overwrites frame 2 with red. Expect an OK response; "
        "re-running the animation (as in step 7) would now show "
        "red -> red -> blue instead of red -> green -> blue.",
    )
    emit_apc("a=c,i=3,r=1,c=2")
    print_response(read_response())


def step_09_unicode_placeholder() -> None:
    step_header(
        9,
        "Unicode placeholder (U=1) -- subtlest step, best-effort",
        "Transmits a 2x2 four-quadrant image quietly (q=2, id 4) and "
        "creates a 2x2-cell virtual placement (U=1,c=2,r=2). Then prints "
        "four placeholder cells (U+10EEEE + row/col diacritics) with an "
        "SGR truecolor foreground that carries the image id in its R/G/B "
        "channels. A compliant renderer substitutes the four quadrant "
        "pixels for those cells instead of drawing the (near-black, "
        "id-encoded) foreground color as text. This only demonstrates the "
        "first two diacritic table entries (row/col 0 and 1), which is all "
        "a 2x2 grid needs -- the full rowcolumn-diacritics.txt table has "
        "hundreds of entries for larger grids.",
    )
    image_id = 4
    emit_apc(f"a=t,f=32,s=2,v=2,i={image_id},q=2", rgba_quadrants(2))
    emit_apc(f"a=p,i={image_id},U=1,c=2,r=2")
    print_response(read_response())
    sequence = sgr_fg_truecolor(image_id)
    for row in range(2):
        for col in range(2):
            sequence += placeholder_cell(row, col)
        sequence += "\n"
    sequence += f"{ESC}[0m"
    print(f"    sending placeholder cells: {escaped(sequence.encode('utf-8'))}")
    sys.stdout.write(sequence)
    sys.stdout.flush()


def step_10_relative_placement() -> None:
    step_header(
        10,
        "Relative placement (real parent)",
        "Transmits + displays a 4x4 cyan image as id 5 with placement id 1. "
        "Transmits a 4x4 magenta image as id 6 (not yet displayed), then "
        "places it relative to id 5's placement 1 (P=5,Q=1), offset 2 "
        "columns right and 1 row down (H=2,V=1). Expect the magenta square "
        "to appear offset from the cyan one by roughly that amount, and the "
        "cursor to NOT have moved after the relative placement. (Step 11 "
        "relies on placement 1 being named.)",
    )
    emit_apc("a=T,f=32,s=4,v=4,i=5,p=1", rgba_solid(4, 4, (0, 255, 255, 255)))
    print_response(read_response())
    emit_apc("a=t,f=32,s=4,v=4,i=6", rgba_solid(4, 4, (255, 0, 255, 255)))
    print_response(read_response())
    print("    Placing image 6 relative to image 5's placement 1...")
    emit_apc("a=p,i=6,P=5,Q=1,H=2,V=1")
    print_response(read_response())


def step_11_relative_placement_errors() -> None:
    step_header(
        11,
        "Relative placement error cases (ENOPARENT / ECYCLE / ETOODEEP)",
        "Three error paths: (1) a placement whose P= names a nonexistent "
        "image -- expect ENOPARENT. (2) re-putting image 5's named "
        "placement 1 (from step 10) under image 6, which is itself "
        "relative to it (5 -> 6 -> 5) -- expect ECYCLE; run step 10 first. "
        "(3) a fresh chain of ten placements: the first is absolute and "
        "each later one is a child of the previous, so the chain holds "
        "eight relative links (accepted) and the tenth placement is the "
        "ninth link -- expect ETOODEEP on that last one only. No images "
        "should appear for any of these three.",
    )
    emit_apc("a=t,f=32,s=1,v=1,i=7", rgba_solid(1, 1, (255, 255, 255, 255)))
    print_response(read_response())
    print("    (1) ENOPARENT: parent image 999 does not exist...")
    emit_apc("a=p,i=7,P=999")
    print_response(read_response())

    print("    (2) ECYCLE: re-putting image 5's placement 1 under image 6...")
    emit_apc("a=p,i=5,p=1,P=6")
    print_response(read_response())

    print("    (3) ETOODEEP: building a ten-placement chain (ninth link fails)...")
    base_id = 30
    for depth in range(10):
        image_id = base_id + depth
        emit_apc(
            f"a=t,f=32,s=1,v=1,i={image_id}",
            rgba_solid(1, 1, (depth * 25 % 256, 0, 0, 255)),
        )
        print_response(read_response())
        if depth == 0:
            emit_apc(f"a=p,i={image_id}")
        else:
            emit_apc(f"a=p,i={image_id},P={image_id - 1}")
        print_response(read_response())


def step_12_zlib_compression() -> None:
    step_header(
        12,
        "Zlib compression (o=z)",
        "Transmits a 4x4 solid purple image as id 8, RFC 1950 zlib-"
        "compressed (o=z) before base64. Expect freminal to inflate it "
        "and the purple square to appear at the cursor, plus an OK.",
    )
    raw = rgba_solid(4, 4, (128, 0, 128, 255))
    compressed = zlib.compress(raw)
    emit_apc("a=T,f=32,s=4,v=4,i=8,o=z", compressed)
    print_response(read_response())


def step_13_shared_memory() -> None:
    step_header(
        13,
        "Shared memory (t=s)",
        "Creates a POSIX shared-memory object via "
        "multiprocessing.shared_memory (stdlib), writes a 4x4 orange "
        "image into it, then transmits with t=s, the payload being the "
        "object's name. Expect the orange square to appear and an OK "
        "response; freminal unlinks the shm object after a successful "
        "read, so our own unlink may report 'already gone' -- that's "
        "expected and handled below. With the default "
        "`allow_kitty_file_transfer = \"ask\"` freminal shows a prompt first "
        "and the image appears only once you allow it; with \"deny\" "
        "freminal refuses every t=f/t=t/t=s transmission with the same "
        "file-read error reply and draws nothing. \"allow\" skips the prompt.",
    )
    try:
        import multiprocessing.shared_memory as shm_module
    except ImportError:  # pragma: no cover - stdlib since Python 3.8
        print("    multiprocessing.shared_memory is unavailable; skipping.")
        return

    raw = rgba_solid(4, 4, (255, 165, 0, 255))
    shm = shm_module.SharedMemory(create=True, size=len(raw))
    # Python's public `.name` strips the leading slash it prepends
    # internally on POSIX before calling `shm_open`; freminal's
    # `shm_open`/`shm_name_is_safe` expect that leading slash on the wire,
    # so it is restored here.
    shm_name = f"/{shm.name}"
    try:
        shm.buf[: len(raw)] = raw
        print(f"    created POSIX shm object {shm_name!r} ({len(raw)} bytes)")
        emit_apc(f"a=T,f=32,s=4,v=4,i=9,t=s,S={len(raw)}", shm_name.encode("ascii"))
        # Under "ask" the object has to outlive the prompt: unlinking it before
        # the user answers would leave nothing to read.
        print_response(read_response(CONSENT_WAIT_SECONDS, stop_at_reply=True))
    finally:
        shm.close()
        try:
            shm.unlink()
            print(f"    unlinked shm object {shm_name!r}")
        except FileNotFoundError:
            print(
                f"    shm object {shm_name!r} was already unlinked "
                "(freminal unlinks it after a successful read -- expected)"
            )


def step_14_clean_quadrant_crop() -> None:
    step_header(
        14,
        "Source-rect crop: clean single-quadrant extraction",
        "Transmits a larger 8x8 four-quadrant image as id 15, then puts "
        "it cropped to exactly its top-left quadrant (x=0,y=0,w=4,h=4). "
        "Unlike step 5's straddling crop, this should show a CLEAN solid "
        "red square -- contrast the two crop behaviors.",
    )
    emit_apc("a=t,f=32,s=8,v=8,i=15", rgba_quadrants(8))
    print_response(read_response())
    emit_apc("a=p,i=15,x=0,y=0,w=4,h=4")
    print_response(read_response())


def step_15_delete() -> None:
    # Self-contained: clear the screen and place this step's own images on the
    # live screen, so the result does not depend on what earlier steps left in
    # the scrollback.
    write_text(f"{ESC}[H{ESC}[2J")
    step_header(
        15,
        "Delete (d=i / d=I / d=a)",
        "Clears the screen and places three images on it: a four-quadrant "
        "square (id 81, left) and two green squares (ids 82 and 83). Every "
        "delete is the delete action a=d with a d= target. d=i,i=81 removes "
        "id 81's placement but keeps its pixel data; d=I,i=81 then frees the "
        "data too (no visible change). d=a removes every placement on the "
        "live screen: both green squares disappear. Placements already "
        "scrolled into the scrollback are not on the live screen and stay, "
        "as in kitty, so do not scroll back before the deletes. None of "
        "these produce a response: a delete never replies, in kitty or "
        "freminal.",
    )
    print("    Placing the three images below...")
    make_room(5)
    emit_apc_silent("a=T,f=32,s=4,v=4,i=81,c=8,r=4,C=1,q=2", rgba_quadrants(4))
    write_text(f"{ESC}[10C")
    for image_id in (82, 83):
        emit_apc_silent(
            f"a=T,f=32,s=4,v=4,i={image_id},c=8,r=4,C=1,q=2",
            rgba_solid(4, 4, (0, 200, 0, 255)),
        )
        write_text(f"{ESC}[10C")
    write_text("\r" + cursor_down(5))
    pause("Three images are on screen. Press Enter for d=i,i=81...")
    emit_apc("a=d,d=i,i=81")
    print("    The four-quadrant square should be gone; its data is retained.")
    pause("Press Enter for d=I,i=81...")
    emit_apc("a=d,d=I,i=81")
    print("    Its data is now freed too (no visible change expected).")
    pause("Press Enter for d=a...")
    emit_apc("a=d,d=a")
    print("    Both green squares should now be gone.")


def step_16_quota_stress() -> None:
    step_header(
        16,
        "Storage quota (light exercise, not a full eviction demo)",
        "Transmits five moderately-sized (32x32) images in quick "
        "succession (ids 90-94). This is a DoS-guard memory-pressure path "
        "(320MB base budget, 5x for animation frames per "
        "KITTY_PROTOCOL_REFERENCE.md) -- reliably forcing LRU eviction "
        "from a script isn't practical, so this step just exercises the "
        "insert path and confirms all five transmit and display "
        "successfully (five colored 32x32 squares, one per color).",
    )
    colors = [
        (255, 0, 0, 255),
        (0, 255, 0, 255),
        (0, 0, 255, 255),
        (255, 255, 0, 255),
        (0, 255, 255, 255),
    ]
    for offset, color in enumerate(colors):
        image_id = 90 + offset
        emit_apc(f"a=T,f=32,s=32,v=32,i={image_id}", rgba_solid(32, 32, color))
        print_response(read_response())


def cursor_up(rows: int) -> str:
    """CSI sequence moving the cursor up `rows` rows (stops at the top)."""
    return f"{ESC}[{rows}A"


def cursor_down(rows: int) -> str:
    """CSI sequence moving the cursor down `rows` rows (stops at the bottom)."""
    return f"{ESC}[{rows}B"


def write_text(text: str) -> None:
    """Write terminal text (not a graphics command) and flush."""
    sys.stdout.write(text)
    sys.stdout.flush()


def make_room(rows: int) -> None:
    """Scroll if needed so `rows` rows exist below the cursor, then come back.

    The cursor ends on the row it started on, so the steps below can place
    images relative to it without the screen scrolling underneath them.
    """
    write_text("\n" * rows + cursor_up(rows))


def put_over_text(image_id: int, z: int) -> None:
    """Write a 3-row text block, then put an image over it at layer `z`.

    Each row is ten characters on the default background followed by ten on a
    blue background. The image covers the whole 20x3-cell block. It is put
    with C=1 and q=2, silently, so the cursor stays where the placement was
    made and no reply or printed line disturbs the rows; the cursor is then
    moved back below the block.
    """
    make_room(4)
    for _ in range(3):
        write_text(f"left text {ESC}[44mright txt {ESC}[0m\n")
    write_text(cursor_up(3))
    emit_apc_silent(f"a=p,i={image_id},c=20,r=3,z={z},C=1,q=2")
    write_text(cursor_down(3))


def step_17_z_layers() -> None:
    step_header(
        17,
        "z layers: under text, under backgrounds, over text",
        "Each case writes a 3-row block of text (the left half on the default "
        "background, the right half on a blue background) and puts a solid "
        "red 20x3-cell image over it with a different z. (a) z=-1: the red "
        "image is drawn over the cell backgrounds but UNDER the text, so the "
        "blue is hidden by the red and the letters stay readable on top of "
        "it. (b) z=-1073741825 (below -1073741824): the image is drawn UNDER "
        "the cell backgrounds, so red shows behind the default-background "
        "left half and the blue right half stays blue. (c) z=1: the image is "
        "drawn over the text and hides it completely. The three puts are "
        "sent silently (q=2) so that nothing is printed over the blocks.",
    )
    image_id = 70
    emit_apc(f"a=t,f=32,s=4,v=4,i={image_id}", rgba_solid(4, 4, (255, 0, 0, 255)))
    print_response(read_response())

    print("    (a) z=-1: image under the text, over the blue backgrounds")
    put_over_text(image_id, -1)
    print("    (b) z=-1073741825: image under the backgrounds")
    put_over_text(image_id, -1073741825)
    print("    (c) z=1: image over the text")
    put_over_text(image_id, 1)


def step_18_text_over_images() -> None:
    step_header(
        18,
        "Text and erases leave images alone; ED 2 removes them",
        "Puts a solid green 20x3-cell image under the text (z=-1, C=1), then "
        "writes text on its three rows, blanks and shifts characters in the "
        "third row with ECH, ICH and DCH, erases the second row with EL 2 "
        "and runs ED 0 below the image. The green image must stay whole "
        "through all of it: only the text over it changes. After you press "
        "Enter, ED 2 (erase the whole display, this CLEARS YOUR SCREEN) "
        "removes the visible placement and the image disappears.",
    )
    image_id = 71
    emit_apc(
        f"a=t,f=32,s=4,v=4,i={image_id}",
        rgba_solid(4, 4, (0, 255, 0, 255)),
    )
    print_response(read_response())
    make_room(5)
    emit_apc_silent(f"a=p,i={image_id},c=20,r=3,z=-1,C=1,q=2")
    # C=1: the cursor did not move, so it is still on the image's top row.
    write_text("first row: text written over the image\r\n")
    write_text("second row: erased by EL 2\r\n")
    write_text("third row: ECH, ICH and DCH act here")
    write_text(f"\r{ESC}[10X{ESC}[3@{ESC}[3P")  # ECH 10, ICH 3, DCH 3 on row 3
    write_text(f"{cursor_up(1)}\r{ESC}[2K")  # EL 2 on row 2
    write_text(f"{cursor_down(2)}\r{ESC}[0J")  # ED 0 below the image
    print("    The green image must still be whole.")
    pause("Press Enter to clear the screen with ED 2...")
    write_text(f"{ESC}[2J{ESC}[H")
    print("    ED 2 ran: the image should now be gone.")


def step_19_relative_follow() -> None:
    step_header(
        19,
        "Relative placements follow their parent; deleting it cascades",
        "Puts a cyan 6x3-cell parent (id 72, placement 1) and a magenta "
        "3x3-cell child (id 73) relative to it, 8 columns right (H=8,V=0). "
        "Then the parent is re-put (same id and placement id) 6 rows lower: "
        "the child must move down with it, keeping its offset, and neither "
        "image may be left behind at the old spot. Finally a lowercase "
        "delete of the parent's placement (d=i,i=72,p=1) must remove the "
        "child too, although it names only the parent. The puts are sent "
        "silently (q=2) so that nothing is printed over the images.",
    )
    emit_apc("a=t,f=32,s=4,v=4,i=72", rgba_solid(4, 4, (0, 255, 255, 255)))
    print_response(read_response())
    emit_apc("a=t,f=32,s=4,v=4,i=73", rgba_solid(4, 4, (255, 0, 255, 255)))
    print_response(read_response())
    # The demo area starts on this row and spans 12 rows below it.
    make_room(14)
    emit_apc_silent("a=p,i=72,p=1,c=6,r=3,C=1,q=2")
    emit_apc_silent("a=p,i=73,P=72,Q=1,H=8,V=0,c=3,r=3,q=2")
    write_text(cursor_down(10))
    pause("Parent and child are side by side. Press Enter to move the parent...")
    # The prompt and the Enter moved the cursor to the row below the prompt.
    write_text(cursor_up(11) + cursor_down(6))
    emit_apc_silent("a=p,i=72,p=1,c=6,r=3,C=1,q=2")
    write_text(cursor_down(5))
    print("    Parent re-put 6 rows lower: the child should have followed it.")
    pause("Press Enter to delete the parent's placement...")
    emit_apc_silent("a=d,d=i,i=72,p=1,q=2")
    print("    Parent and child should both be gone.")


def step_20_placeholders_after_cr_lf() -> None:
    step_header(
        20,
        "Placeholders: no inheritance across CR LF; they stay text",
        "Creates a 2x2-cell virtual placement of a four-quadrant image "
        "(id 74: red top-left, green top-right, blue bottom-left, yellow "
        "bottom-right). Row 1 is one placeholder with explicit row and "
        "column diacritics followed by one bare placeholder, which inherits "
        "from the cell to its left on the same row (the next column): "
        "expect red then green. Row 2, after CR LF, is a single bare "
        "placeholder: it has no cell to its left on its own row, so it must "
        "NOT inherit from the end of row 1; expect red (the top-left tile). "
        "Row 3 gives explicit (1,0) then a bare one: blue, yellow. Then "
        "d=I frees the image: the placeholders stay in the text (nothing is "
        "drawn), and re-transmitting the image and putting the virtual "
        "placement again brings the same cells back.",
    )
    image_id = 74
    emit_apc(f"a=t,f=32,s=2,v=2,i={image_id},q=2", rgba_quadrants(2))
    emit_apc(f"a=p,i={image_id},U=1,c=2,r=2,q=2")
    sequence = sgr_fg_truecolor(image_id)
    sequence += placeholder_cell(0, 0) + PLACEHOLDER_CODEPOINT + "\r\n"
    sequence += PLACEHOLDER_CODEPOINT + "\r\n"
    sequence += placeholder_cell(1, 0) + PLACEHOLDER_CODEPOINT + "\r\n"
    sequence += f"{ESC}[0m"
    print(f"    sending placeholder cells: {escaped(sequence.encode('utf-8'))}")
    write_text(sequence)
    print("    Expected: row 1 red green, row 2 red, row 3 blue yellow.")
    pause("Press Enter to free the image (the placeholder text stays)...")
    emit_apc(f"a=d,d=I,i={image_id}")
    print("    The three rows should now show nothing, but remain text.")
    pause("Press Enter to transmit the image again and put the virtual placement...")
    emit_apc(f"a=t,f=32,s=2,v=2,i={image_id},q=2", rgba_quadrants(2))
    emit_apc(f"a=p,i={image_id},U=1,c=2,r=2,q=2")
    print("    The same three rows should show their tiles again.")


STEPS = [
    (1, "Query support (a=q)", step_01_query),
    (2, "Transmit + display (a=T)", step_02_transmit_and_display),
    (3, "Transmit-only (a=t) then Put (a=p)", step_03_transmit_then_put),
    (4, "Put with display size override (c=/r=)", step_04_put_with_size_override),
    (5, "Put source-rect crop, straddling quadrants", step_05_put_source_rect_crop),
    (6, "Image number reference (I=)", step_06_image_number_reference),
    (7, "Animation frames + run/stop (a=f/a=a)", step_07_animation),
    (8, "Animation compose (a=c)", step_08_animation_compose),
    (9, "Unicode placeholder (U=1)", step_09_unicode_placeholder),
    (10, "Relative placement (real parent)", step_10_relative_placement),
    (11, "Relative placement errors (ENOPARENT/ECYCLE/ETOODEEP)", step_11_relative_placement_errors),
    (12, "Zlib compression (o=z)", step_12_zlib_compression),
    (13, "Shared memory (t=s)", step_13_shared_memory),
    (14, "Clean single-quadrant crop", step_14_clean_quadrant_crop),
    (15, "Delete (d=i/d=I/d=a)", step_15_delete),
    (16, "Storage quota (light exercise)", step_16_quota_stress),
    (17, "z layers (under text, under backgrounds, over text)", step_17_z_layers),
    (18, "Text and erases leave images; ED 2 removes them", step_18_text_over_images),
    (19, "Relative placements follow and cascade", step_19_relative_follow),
    (20, "Placeholders after CR LF stay text", step_20_placeholders_after_cr_lf),
]


def print_menu() -> None:
    print()
    print("Kitty graphics protocol exerciser")
    print("Run inside a freminal window.")
    print()
    for number, title, _ in STEPS:
        print(f"  {number:>2}) {title}")
    print("   a) run all steps in order (pausing between each)")
    print("   q) quit")


def run_all() -> None:
    for number, title, fn in STEPS:
        print()
        print(f"--- Running step {number}: {title} ---")
        fn()
        if number != STEPS[-1][0]:
            pause("Press Enter for the next step...")


def main() -> None:
    if not _POSIX_TTY:
        print(
            "Note: termios/tty/select are unavailable on this platform "
            "(likely Windows). Send-only steps still work; steps that read "
            "a response will skip response reading."
        )

    while True:
        print_menu()
        try:
            choice = input("Select a step: ").strip().lower()
        except EOFError:
            break
        if choice in ("q", "quit", "exit"):
            break
        if choice == "a":
            run_all()
            continue
        matched = [fn for number, _, fn in STEPS if str(number) == choice]
        if not matched:
            print(f"Unrecognized choice: {choice!r}")
            continue
        matched[0]()


if __name__ == "__main__":
    main()
