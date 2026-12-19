// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Conformance suite for the kitty graphics protocol, through the byte path.
//!
//! Every case feeds raw APC bytes through `TerminalState::handle_incoming_data`
//! and checks the exact bytes written back to the PTY and the observable image
//! store, the way an application talking to the terminal would see them. The
//! cases are written from the protocol specification
//! (<https://sw.kovidgoyal.net/kitty/graphics-protocol/>) and from freminal's
//! recorded decisions where the specification is silent or freminal differs
//! on purpose:
//!
//! - a command that names neither `i` nor `I` is never answered;
//! - naming both is `EINVAL`, checked first on every action;
//! - every failure to read a file or shared-memory object, a decode failure of
//!   one included, answers the one reply `EBADF:Failed to read image file`;
//! - file and shared-memory media are refused by default, with that same reply;
//! - `f=8`/`f=16` indexed pixel data is kept as indices and refuses animation;
//! - a reply with only `I` has no stray leading comma (`GI=7;OK`);
//! - a feature query leaves out keys whose value is the default.
//!
//! The text after the colon in an error reply is free-form, so error cases check
//! the ids and the code and that the message is printable ASCII, never its
//! wording. Replies to feature queries are compared as key sets, because the
//! specification allows any key order.
//!
//! Three behaviours cannot be driven through the byte path and are covered by
//! unit tests instead:
//!
//! - base-quota eviction order for transient images: the quota is a fixed
//!   320 MiB, so filling it takes gigabytes; see the `image_store.rs` tests in
//!   `freminal-buffer`;
//! - a chunked transfer whose total passes 400 MiB: the over-size chunk case
//!   below covers the reply, and the accumulation limits are tested with the
//!   chunk assembler;
//! - GUI-side playback (gapless frames are skipped, no catch-up, a seek
//!   continues a running animation): the emulator only publishes the declared
//!   state, which these cases check; the clock is tested in
//!   `freminal/src/gui/view_state.rs`.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crossbeam_channel::Receiver;
use freminal_buffer::image_store::{
    AnimationRunMode, FIRST_AUTO_IMAGE_ID, ImagePixelFormat, ImageStore, InlineImage,
};
use freminal_common::base64;
use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;
use freminal_common::buffer_states::modes::s8c1t::S8c1t;
use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// Unwrap a fixture step, panicking with a message that names it.
///
/// A plain `expect` is only allowed inside `#[test]` functions, and most of
/// these steps live in helpers.
trait OrPanic<T> {
    fn or_panic(self, what: &str) -> T;
}

impl<T, E: std::fmt::Debug> OrPanic<T> for Result<T, E> {
    #[track_caller]
    fn or_panic(self, what: &str) -> T {
        self.unwrap_or_else(|error| panic!("{what}: {error:?}"))
    }
}

impl<T> OrPanic<T> for Option<T> {
    #[track_caller]
    fn or_panic(self, what: &str) -> T {
        self.unwrap_or_else(|| panic!("{what}"))
    }
}

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];
/// Fully transparent blue: blending it changes nothing, overwriting it does.
const CLEAR_BLUE: [u8; 4] = [0, 0, 255, 0];
/// One RGBA pixel that is none of the colours above.
const PIXEL: [u8; 4] = [10, 20, 30, 40];

/// `0xff0000ff`: opaque red as the 32-bit RGBA value of the `Y` key.
const OPAQUE_RED_RGBA: &str = "4278190335";

/// The reply every host-medium failure gets.
const HOST_FAILURE: &str = "EBADF:Failed to read image file";

/// Pixel bytes of the listed RGBA pixels, in order.
fn px(pixels: &[[u8; 4]]) -> Vec<u8> {
    pixels.concat()
}

/// A PNG of `width` x `height` pixels, all `fill`.
fn png_bytes(width: u32, height: u32, fill: [u8; 4]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba(fill));
    let mut out = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .or_panic("encoding a PNG into memory cannot fail");
    out
}

/// `data` as an RFC 1950 zlib stream.
fn zlib(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(data)
        .or_panic("writing into memory cannot fail");
    encoder
        .finish()
        .or_panic("finishing into memory cannot fail")
}

/// `ESC _ G <control> ; <base64 of payload> ESC \`
fn apc(control: &str, payload: &[u8]) -> Vec<u8> {
    apc_text(control, &base64::encode(payload))
}

/// Like [`apc`] with the payload text given as it goes on the wire.
fn apc_text(control: &str, payload_text: &str) -> Vec<u8> {
    format!("\x1b_G{control};{payload_text}\x1b\\").into_bytes()
}

/// `body` (the part after `G`) in 7-bit framing.
fn framed(body: &str) -> Vec<u8> {
    format!("\x1b_G{body}\x1b\\").into_bytes()
}

/// The 7-bit reply `OK` with the id keys `keys`.
fn ok(keys: &str) -> Vec<u8> {
    framed(&format!("{keys};OK"))
}

// ---------------------------------------------------------------------------
// Reply checks
// ---------------------------------------------------------------------------

/// One parsed reply: the id keys before the `;` and the status after it.
#[derive(Debug, PartialEq, Eq)]
struct Reply {
    keys: String,
    status: String,
}

/// Split `bytes` into 7-bit framed graphics replies.
fn parse_replies(bytes: &[u8]) -> Vec<Reply> {
    let mut text = std::str::from_utf8(bytes).or_panic("replies are ASCII");
    let mut replies = Vec::new();
    while !text.is_empty() {
        let body = text
            .strip_prefix("\x1b_G")
            .unwrap_or_else(|| panic!("reply does not start with ESC _ G: {text:?}"));
        let (inner, tail) = body
            .split_once("\x1b\\")
            .unwrap_or_else(|| panic!("reply is not terminated by ESC backslash: {text:?}"));
        let (keys, status) = inner
            .split_once(';')
            .unwrap_or_else(|| panic!("reply has no ';': {inner:?}"));
        replies.push(Reply {
            keys: keys.to_owned(),
            status: status.to_owned(),
        });
        text = tail;
    }
    replies
}

/// The one reply in `bytes`.
fn only_reply(bytes: &[u8]) -> Reply {
    let mut replies = parse_replies(bytes);
    assert_eq!(replies.len(), 1, "expected exactly one reply in {bytes:?}");
    replies.remove(0)
}

/// `bytes` is exactly the reply `OK` carrying the id keys `keys`.
#[track_caller]
fn assert_ok(bytes: &[u8], keys: &str) {
    assert_eq!(bytes, ok(keys), "expected `{keys};OK`");
}

/// `bytes` is exactly one error reply with the id keys `keys` and error code
/// `code`, whatever its message, which must be printable ASCII.
#[track_caller]
fn assert_error(bytes: &[u8], keys: &str, code: &str) {
    let reply = only_reply(bytes);
    assert_eq!(reply.keys, keys, "reply ids in {bytes:?}");
    let (got, message) = reply
        .status
        .split_once(':')
        .unwrap_or_else(|| panic!("error without a message: {:?}", reply.status));
    assert_eq!(got, code, "error code in {bytes:?}");
    assert!(
        !message.is_empty() && message.bytes().all(|b| (0x20..0x7f).contains(&b)),
        "the message must be printable ASCII: {message:?}"
    );
}

/// `bytes` is exactly the uniform host-medium failure reply with ids `keys`.
#[track_caller]
fn assert_host_failure(bytes: &[u8], keys: &str) {
    assert_eq!(bytes, framed(&format!("{keys};{HOST_FAILURE}")));
}

/// Nothing was written back.
#[track_caller]
fn assert_silent(bytes: &[u8]) {
    assert!(bytes.is_empty(), "expected no reply, got {bytes:?}");
}

/// What a quiet-mode case expects on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sent {
    Reply,
    Nothing,
}

// ---------------------------------------------------------------------------
// The terminal under test
// ---------------------------------------------------------------------------

/// A terminal and the receiver of everything it writes to the PTY.
struct Term {
    state: TerminalState,
    rx: Receiver<PtyWrite>,
}

impl Term {
    /// A terminal whose host policy for file media is `files`.
    fn new(files: KittyFileTransmission) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut state = TerminalState::new(tx, None);
        state.handler.set_host_capabilities(HostCapabilities {
            kitty_file_transmission: files,
            ..HostCapabilities::default()
        });
        Self { state, rx }
    }

    /// A terminal that refuses file and shared-memory media (the default).
    fn refusing() -> Self {
        Self::new(KittyFileTransmission::Refused)
    }

    /// A terminal that honours file and shared-memory media.
    fn allowing() -> Self {
        Self::new(KittyFileTransmission::Allowed)
    }

    /// Feed `bytes` and return everything the terminal wrote back.
    fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.state.handle_incoming_data(bytes);
        let mut written = Vec::new();
        while let Ok(message) = self.rx.try_recv() {
            if let PtyWrite::Write(bytes) = message {
                written.extend_from_slice(&bytes);
            }
        }
        written
    }

    /// Send one graphics command and return the reply bytes.
    fn send(&mut self, control: &str, payload: &[u8]) -> Vec<u8> {
        self.feed(&apc(control, payload))
    }

    /// Send a command with no payload.
    fn command(&mut self, control: &str) -> Vec<u8> {
        self.send(control, b"")
    }

    const fn store(&self) -> &ImageStore {
        self.state.handler.buffer().image_store()
    }

    fn has_image(&self, id: u64) -> bool {
        self.store().get(id).is_some()
    }

    #[track_caller]
    fn image(&self, id: u64) -> &InlineImage {
        self.store()
            .get(id)
            .unwrap_or_else(|| panic!("image {id} is not stored"))
    }

    fn image_count(&self) -> usize {
        self.store().len()
    }

    /// Pixels of frame `frame` (1 is the root) of image `id`.
    #[track_caller]
    fn frame(&self, id: u64, frame: u32) -> Vec<u8> {
        self.image(id)
            .frame_pixels(frame)
            .unwrap_or_else(|| panic!("image {id} has no frame {frame}"))
            .to_vec()
    }

    /// Whether the active screen holds any placement. A kitty placement
    /// stamps no cell, so the store is where it is.
    fn has_cells(&self) -> bool {
        !self.state.handler.buffer().placements().is_empty()
    }

    /// `(row, column)` of every retained cell some placement covers, in
    /// retained row indices: the rows and columns of each placement's
    /// rectangle after its clip, as far as they are on the buffer.
    fn image_cells(&self) -> Vec<(usize, usize)> {
        let buffer = self.state.handler.buffer();
        let mut cells: Vec<(usize, usize)> = Vec::new();
        for placement in buffer.resolved_placements().iter() {
            let first = usize::try_from(placement.clip.top).unwrap_or(usize::MAX);
            let end = usize::try_from(placement.size.rows.saturating_sub(placement.clip.bottom))
                .unwrap_or(usize::MAX);
            for offset in first..end {
                let Some(row) = buffer.row_index_of(placement.origin_row.saturating_add(offset))
                else {
                    continue;
                };
                for column in 0..usize::try_from(placement.size.cols).unwrap_or(0) {
                    let column = i64::try_from(column)
                        .unwrap_or(i64::MAX)
                        .saturating_add(placement.origin_col);
                    if let Ok(column) = usize::try_from(column)
                        && column < buffer.terminal_width()
                    {
                        cells.push((row, column));
                    }
                }
            }
        }
        cells.sort_unstable();
        cells
    }

    /// `(column, row)` of the cursor.
    const fn cursor(&self) -> (usize, usize) {
        let pos = self.state.handler.buffer().cursor().pos;
        (pos.x, pos.y)
    }

    /// Cap the animation-frame pool at `bytes`.
    const fn set_frame_pool_cap(&mut self, bytes: usize) {
        self.state
            .handler
            .buffer_mut()
            .image_store_mut()
            .set_animation_pool_cap(bytes);
    }
}

/// A terminal holding image 1: two pixels wide, one tall, `[RED, BLUE]`.
fn term_with_image() -> Term {
    let mut term = Term::refusing();
    assert_ok(&term.send("a=t,i=1,f=32,s=2,v=1", &px(&[RED, BLUE])), "i=1");
    term
}

/// Append a frame of `pixels` to image 1, with `extra` control keys, and
/// return the reply.
fn add_frame(term: &mut Term, extra: &str, pixels: &[[u8; 4]]) -> Vec<u8> {
    let control = if extra.is_empty() {
        "a=f,i=1,f=32,s=2,v=1".to_owned()
    } else {
        format!("a=f,i=1,f=32,s=2,v=1,{extra}")
    };
    term.send(&control, &px(pixels))
}

/// A terminal holding image 1 with a second frame `[GREEN, GREEN]`.
fn term_with_frame() -> Term {
    let mut term = term_with_image();
    assert_ok(&add_frame(&mut term, "", &[GREEN, GREEN]), "i=1,r=2");
    term
}

/// A file in a directory of its own, removed when this value is dropped.
struct TempFile {
    _dir: tempfile::TempDir,
    path: PathBuf,
}

impl TempFile {
    /// A file with `contents` in a temporary directory whose path carries no
    /// special marker.
    fn with_contents(contents: &[u8]) -> Self {
        Self::create(
            freminal_common::test_temp::tempdir().or_panic("a temporary directory"),
            contents,
        )
    }

    /// A file whose path contains `tty-graphics-protocol`, the marker that
    /// lets a `t=t` transmission delete it.
    fn marked(contents: &[u8]) -> Self {
        let dir = freminal_common::test_temp::retry_on_delete_pending(|| {
            tempfile::Builder::new()
                .prefix("tty-graphics-protocol-")
                .tempdir()
        })
        .or_panic("a temporary directory");
        Self::create(dir, contents)
    }

    fn create(dir: tempfile::TempDir, contents: &[u8]) -> Self {
        let path = dir.path().join("image.bin");
        std::fs::write(&path, contents).or_panic("writing the temporary file");
        Self { _dir: dir, path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    /// The path as the payload a `t=f` / `t=t` command carries.
    fn path_bytes(&self) -> &[u8] {
        self.path
            .to_str()
            .or_panic("a UTF-8 temporary path")
            .as_bytes()
    }

    fn exists(&self) -> bool {
        self.path.exists()
    }
}

// ---------------------------------------------------------------------------
// Response matrix
// ---------------------------------------------------------------------------

mod response_matrix {
    use super::*;

    #[test]
    fn transmit_with_an_image_id_answers_ok_echoing_it() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=7,f=32,s=1,v=1", &PIXEL), "i=7");
        assert!(term.has_image(7));
    }

    #[test]
    fn the_default_action_is_transmit() {
        let mut term = Term::refusing();
        assert_ok(&term.send("i=7,f=32,s=1,v=1", &PIXEL), "i=7");
        assert!(term.has_image(7));
        assert!(!term.has_cells(), "a plain transmit displays nothing");
    }

    #[test]
    fn transmit_and_display_answers_ok_and_places_the_image() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=7,f=32,s=1,v=1", &PIXEL), "i=7");
        assert!(term.has_cells());
    }

    #[test]
    fn the_placement_id_is_echoed_after_the_image_id() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=7,p=3,f=32,s=1,v=1", &PIXEL), "i=7,p=3");
    }

    #[test]
    fn transmit_by_number_answers_with_the_assigned_id_and_the_number() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,I=13,f=32,s=1,v=1", &PIXEL), "i=1,I=13");
    }

    #[test]
    fn the_id_number_and_placement_are_echoed_in_that_order() {
        let mut term = Term::refusing();
        assert_ok(
            &term.send("a=T,I=13,p=4,f=32,s=1,v=1", &PIXEL),
            "i=1,I=13,p=4",
        );
    }

    #[test]
    fn a_transmit_with_neither_id_is_never_answered_but_is_stored() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,f=32,s=1,v=1", &PIXEL));
        assert_eq!(term.image_count(), 1);
    }

    #[test]
    fn a_failing_transmit_with_neither_id_is_never_answered() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,f=32,s=2,v=1", &PIXEL));
        assert_silent(&term.command("a=t,f=32,s=1,v=1"));
        assert_eq!(term.image_count(), 0);
    }

    #[test]
    fn an_id_or_number_of_zero_counts_as_not_given() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=0,f=32,s=1,v=1", &PIXEL));
        assert_silent(&term.send("a=t,I=0,f=32,s=1,v=1", &PIXEL));
        assert_silent(&term.send("a=t,i=0,I=0,f=32,s=1,v=1", &PIXEL));
        assert_silent(&term.send("a=t,i=0,f=32,s=2,v=1", &PIXEL));
    }

    #[test]
    fn naming_both_an_id_and_a_number_is_einval_on_every_action() {
        for control in [
            "a=t,i=3,I=4,f=32,s=1,v=1",
            "a=T,i=3,I=4,f=32,s=1,v=1",
            "a=q,i=3,I=4,f=32,s=1,v=1",
            "a=p,i=3,I=4",
            "a=f,i=3,I=4,f=32,s=1,v=1",
            "a=a,i=3,I=4,s=3",
            "a=c,i=3,I=4,r=1,c=2",
            "a=d,d=i,i=3,I=4",
            "a=d,d=f,i=3,I=4",
        ] {
            let mut term = Term::refusing();
            assert_error(&term.send(control, &PIXEL), "i=3,I=4", "EINVAL");
            assert_eq!(term.image_count(), 0, "{control} must store nothing");
        }
    }

    #[test]
    fn the_both_ids_error_also_echoes_the_placement_id() {
        let mut term = Term::refusing();
        assert_error(
            &term.send("a=t,i=3,I=4,p=5,f=32,s=1,v=1", &PIXEL),
            "i=3,I=4,p=5",
            "EINVAL",
        );
    }

    #[test]
    fn the_both_ids_error_leaves_an_existing_image_alone() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=3,f=32,s=1,v=1", &PIXEL), "i=3");
        assert_error(
            &term.send("a=t,i=3,I=4,f=32,s=1,v=1", &px(&[RED])),
            "i=3,I=4",
            "EINVAL",
        );
        assert_eq!(&term.image(3).pixels[..], PIXEL);
    }

    #[test]
    fn the_both_ids_error_is_only_suppressed_by_quiet_two() {
        let mut term = Term::refusing();
        assert_error(
            &term.send("a=t,i=3,I=4,q=1,f=32,s=1,v=1", &PIXEL),
            "i=3,I=4",
            "EINVAL",
        );
        assert_silent(&term.send("a=t,i=3,I=4,q=2,f=32,s=1,v=1", &PIXEL));
    }

    #[test]
    fn quiet_one_suppresses_ok_but_not_errors() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=1,f=32,s=1,v=1,q=1", &PIXEL));
        assert!(term.has_image(1), "quiet changes the reply, not the work");
        assert_error(
            &term.send("a=t,i=2,f=32,s=2,v=1,q=1", &PIXEL),
            "i=2",
            "ENODATA",
        );
    }

    #[test]
    fn quiet_two_suppresses_errors_as_well() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=1,f=32,s=1,v=1,q=2", &PIXEL));
        assert_silent(&term.send("a=t,i=2,f=32,s=2,v=1,q=2", &PIXEL));
        assert!(term.has_image(1));
        assert!(!term.has_image(2));
    }

    #[test]
    fn quiet_applies_to_put_frame_and_compose() {
        let mut term = term_with_image();
        for quiet in ["q=1", "q=2"] {
            assert_silent(&term.command(&format!("a=p,i=1,{quiet}")));
            assert_silent(&term.send(
                &format!("a=f,i=1,f=32,s=2,v=1,{quiet}"),
                &px(&[GREEN, GREEN]),
            ));
            assert_silent(&term.command(&format!("a=c,i=1,r=1,c=2,w=1,h=1,x=1,{quiet}")));
        }
        assert_error(&term.command("a=p,i=9,q=1"), "i=9", "ENOENT");
        assert_silent(&term.command("a=p,i=9,q=2"));
        assert_error(&term.command("a=c,i=9,r=1,c=2,q=1"), "i=9", "ENOENT");
        assert_silent(&term.command("a=c,i=9,r=1,c=2,q=2"));
    }

    #[test]
    fn direct_transmit_failures_use_the_matrix_codes() {
        let cases: [(&str, &str, Vec<u8>, &str); 11] = [
            ("missing width", "a=t,i=1,f=32,v=1", px(&[PIXEL]), "EINVAL"),
            ("missing height", "a=t,i=1,f=32,s=1", px(&[PIXEL]), "EINVAL"),
            ("zero width", "a=t,i=1,f=32,s=0,v=1", px(&[PIXEL]), "EINVAL"),
            (
                "zero height",
                "a=t,i=1,f=32,s=1,v=0",
                px(&[PIXEL]),
                "EINVAL",
            ),
            (
                "rgba too short",
                "a=t,i=1,f=32,s=2,v=1",
                px(&[PIXEL]),
                "ENODATA",
            ),
            (
                "rgb too short",
                "a=t,i=1,f=24,s=1,v=1",
                vec![1, 2],
                "ENODATA",
            ),
            ("no payload", "a=t,i=1,f=32,s=1,v=1", Vec::new(), "ENODATA"),
            (
                "rgba too long",
                "a=t,i=1,f=32,s=1,v=1",
                px(&[PIXEL, PIXEL]),
                "EFBIG",
            ),
            (
                "payload is not zlib",
                "a=t,i=1,f=32,s=1,v=1,o=z",
                vec![1, 2, 3, 4, 5, 6, 7, 8],
                "EINVAL",
            ),
            ("not a png", "a=t,i=1,f=100", vec![1, 2, 3, 4], "EBADPNG"),
            (
                "truncated png",
                "a=t,i=1,f=100",
                png_bytes(4, 4, RED)[..20].to_vec(),
                "EBADPNG",
            ),
        ];
        for (name, control, payload, code) in cases {
            let mut term = Term::refusing();
            assert_error(&term.send(control, &payload), "i=1", code);
            assert_eq!(term.image_count(), 0, "{name} must store nothing");
        }
    }

    #[test]
    fn a_failed_transmit_by_number_echoes_the_number_and_no_assigned_id() {
        let mut term = Term::refusing();
        assert_error(&term.send("a=t,I=5,f=32,s=2,v=1", &PIXEL), "I=5", "ENODATA");
    }

    #[test]
    fn the_spec_query_example_is_answered_ok_for_the_id() {
        let mut term = Term::refusing();
        let reply = term.feed(&apc_text("i=31,s=1,v=1,a=q,t=d,f=24", "AAAA"));
        assert_ok(&reply, "i=31");
    }

    #[test]
    fn a_query_is_answered_only_when_it_carries_an_image_id_and_echoes_only_it() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=q,i=31,p=9,f=32,s=1,v=1", &PIXEL), "i=31");
        assert_silent(&term.send("a=q,I=5,f=32,s=1,v=1", &PIXEL));
        assert_silent(&term.send("a=q,f=32,s=1,v=1", &PIXEL));
        assert_silent(&term.send("a=q,i=0,f=32,s=1,v=1", &PIXEL));
    }

    #[test]
    fn a_failing_query_answers_the_transmit_code_for_its_id() {
        let mut term = Term::refusing();
        assert_error(
            &term.send("a=q,i=31,f=32,s=2,v=1", &PIXEL),
            "i=31",
            "ENODATA",
        );
        assert_error(&term.send("a=q,i=31,f=100", &[1, 2, 3]), "i=31", "EBADPNG");
        assert_silent(&term.send("a=q,f=32,s=2,v=1", &PIXEL));
        assert_silent(&term.send("a=q,I=3,f=32,s=2,v=1", &PIXEL));
    }

    #[test]
    fn a_query_honours_quiet() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=q,i=31,q=1,f=32,s=1,v=1", &PIXEL));
        assert_error(
            &term.send("a=q,i=31,q=1,f=32,s=2,v=1", &PIXEL),
            "i=31",
            "ENODATA",
        );
        assert_silent(&term.send("a=q,i=31,q=2,f=32,s=2,v=1", &PIXEL));
    }

    #[test]
    fn a_query_stores_nothing_and_does_not_replace_or_unplace_an_image() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=31,f=32,s=1,v=1", &PIXEL), "i=31");
        assert_ok(&term.send("a=q,i=31,f=32,s=1,v=1", &px(&[RED])), "i=31");
        assert_eq!(term.image_count(), 1);
        assert_eq!(&term.image(31).pixels[..], PIXEL);
        assert!(term.has_cells(), "its placement survives the query");

        let mut empty = Term::refusing();
        assert_ok(&empty.send("a=q,i=5,f=32,s=1,v=1", &PIXEL), "i=5");
        assert_eq!(empty.image_count(), 0);
        assert!(!empty.has_cells());
    }

    #[test]
    fn a_chunked_query_is_answered_once_on_the_final_chunk() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=q,i=31,f=32,s=1,v=1,m=1", &[1, 2]));
        assert_ok(&term.send("m=0", &[3, 4]), "i=31");
        assert_eq!(term.image_count(), 0);
    }

    #[test]
    fn a_put_answers_ok_with_the_image_and_placement_ids() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=9,f=32,s=1,v=1", &PIXEL), "i=9");
        assert_ok(&term.command("a=p,i=9"), "i=9");
        assert_ok(&term.command("a=p,i=9,p=2"), "i=9,p=2");
        assert!(term.has_cells());
    }

    #[test]
    fn a_put_by_number_resolves_the_newest_image_with_that_number() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,I=1,f=32,s=1,v=1", &PIXEL), "i=1,I=1");
        assert_ok(&term.send("a=t,I=1,f=32,s=1,v=1", &PIXEL), "i=2,I=1");
        assert_ok(&term.command("a=p,I=1"), "i=2,I=1");
    }

    #[test]
    fn a_put_of_an_unknown_image_is_enoent_echoing_the_ids() {
        let mut term = Term::refusing();
        assert_error(&term.command("a=p,i=9"), "i=9", "ENOENT");
        assert_error(&term.command("a=p,i=9,p=2"), "i=9,p=2", "ENOENT");
    }

    #[test]
    fn a_put_of_an_unknown_number_is_enoent_echoing_only_the_number() {
        let mut term = Term::refusing();
        assert_error(&term.command("a=p,I=9"), "I=9", "ENOENT");
    }

    #[test]
    fn a_put_with_neither_id_is_never_answered() {
        let mut term = Term::refusing();
        assert_silent(&term.command("a=p"));
        assert_silent(&term.command("a=p,p=3"));
    }

    #[test]
    fn a_relative_placement_to_a_missing_parent_is_enoparent() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_error(&term.command("a=p,i=1,P=99,Q=1"), "i=1", "ENOPARENT");
    }

    #[test]
    fn a_virtual_placement_cannot_also_be_relative() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_error(&term.command("a=p,i=1,U=1,P=99,Q=1"), "i=1", "EINVAL");
    }

    #[test]
    fn a_relative_placement_that_would_form_a_cycle_is_ecycle() {
        let mut term = Term::refusing();
        for id in 1..=2 {
            assert_ok(
                &term.send(&format!("a=t,i={id},f=32,s=1,v=1"), &PIXEL),
                &format!("i={id}"),
            );
        }
        assert_ok(&term.command("a=p,i=1,p=1"), "i=1,p=1");
        assert_ok(&term.command("a=p,i=2,p=1,P=1,Q=1"), "i=2,p=1");
        assert_error(&term.command("a=p,i=1,p=1,P=2,Q=1"), "i=1,p=1", "ECYCLE");
    }

    #[test]
    fn a_chain_of_eight_relative_links_is_accepted_and_a_ninth_is_etoodeep() {
        let mut term = Term::refusing();
        for id in 1..=10 {
            assert_ok(
                &term.send(&format!("a=t,i={id},f=32,s=1,v=1"), &PIXEL),
                &format!("i={id}"),
            );
        }
        assert_ok(&term.command("a=p,i=1,p=1"), "i=1,p=1");
        for id in 2..=9 {
            let parent = id - 1;
            assert_ok(
                &term.command(&format!("a=p,i={id},p=1,P={parent},Q=1")),
                &format!("i={id},p=1"),
            );
        }
        assert_error(
            &term.command("a=p,i=10,p=1,P=9,Q=1"),
            "i=10,p=1",
            "ETOODEEP",
        );
    }

    /// Image 20 is a root with a chain of `links` relative placements below it
    /// (images 21 and up); image 30 is a separate root with images 31 and 32
    /// one and two links below it. Every placement is named 1.
    fn re_put_tree(links: u32) -> Term {
        let mut term = Term::refusing();
        for id in (20..=20 + links).chain(30..=32) {
            assert_ok(
                &term.send(&format!("a=t,i={id},f=32,s=1,v=1"), &PIXEL),
                &format!("i={id}"),
            );
        }
        assert_ok(&term.command("a=p,i=20,p=1"), "i=20,p=1");
        for id in 21..=20 + links {
            let parent = id - 1;
            assert_ok(
                &term.command(&format!("a=p,i={id},p=1,P={parent},Q=1")),
                &format!("i={id},p=1"),
            );
        }
        assert_ok(&term.command("a=p,i=30,p=1"), "i=30,p=1");
        assert_ok(&term.command("a=p,i=31,p=1,P=30,Q=1"), "i=31,p=1");
        assert_ok(&term.command("a=p,i=32,p=1,P=31,Q=1"), "i=32,p=1");
        term
    }

    /// How many placements of the active screen still resolve to a position.
    fn resolved_count(term: &Term) -> usize {
        term.state.handler.buffer().resolved_placements().len()
    }

    #[test]
    fn a_re_put_that_pushes_a_descendant_past_the_eighth_link_is_etoodeep_and_changes_nothing() {
        // Image 30 would sit on the seventh link below image 20, image 31 on
        // the eighth and image 32 on the ninth.
        let mut term = re_put_tree(6);
        let generation = term.state.handler.buffer().placements().generation();
        let resolved = resolved_count(&term);

        assert_error(
            &term.command("a=p,i=30,p=1,P=26,Q=1"),
            "i=30,p=1",
            "ETOODEEP",
        );

        assert_eq!(
            term.state.handler.buffer().placements().generation(),
            generation,
            "the refused re-put leaves the placements alone"
        );
        assert_eq!(
            resolved_count(&term),
            resolved,
            "image 30 keeps its subtree where it was"
        );
    }

    #[test]
    fn a_re_put_that_leaves_its_deepest_descendant_on_the_eighth_link_is_accepted() {
        let mut term = re_put_tree(5);
        let resolved = resolved_count(&term);

        assert_ok(&term.command("a=p,i=30,p=1,P=25,Q=1"), "i=30,p=1");

        assert_eq!(
            resolved_count(&term),
            resolved,
            "image 32, on the eighth link, still resolves"
        );
    }

    #[test]
    fn a_re_put_is_checked_for_a_cycle_before_the_depth_of_its_descendants() {
        let mut term = re_put_tree(6);
        // Image 32 is a descendant of image 30, so this is a cycle; it is also
        // too deep, but a cycle is named first.
        assert_error(&term.command("a=p,i=30,p=1,P=32,Q=1"), "i=30,p=1", "ECYCLE");
    }

    #[test]
    fn a_relative_placement_that_is_its_own_parent_is_einval() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_ok(&term.command("a=p,i=1,p=1"), "i=1,p=1");
        assert_error(&term.command("a=p,i=1,p=1,P=1,Q=1"), "i=1,p=1", "EINVAL");
    }

    #[test]
    fn a_relative_placement_naming_a_parent_that_does_not_exist_yet_is_enoparent() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        // (1, 1) is not a placement yet, so the parent lookup fails before the
        // placement could be recognised as its own parent.
        assert_error(&term.command("a=p,i=1,p=1,P=1,Q=1"), "i=1,p=1", "ENOPARENT");
    }

    #[test]
    fn a_parent_image_without_placements_is_enoparent() {
        let mut term = Term::refusing();
        for id in 1..=2 {
            assert_ok(
                &term.send(&format!("a=t,i={id},f=32,s=1,v=1"), &PIXEL),
                &format!("i={id}"),
            );
        }
        assert_error(&term.command("a=p,i=2,P=1"), "i=2", "ENOPARENT");
    }

    #[test]
    fn a_virtual_relative_placement_is_einval_before_the_image_is_looked_up() {
        let mut term = Term::refusing();
        // Neither image 7 nor image 99 exists: the `U=1` with `P=` refusal
        // does not depend on either.
        assert_error(&term.command("a=p,i=7,U=1,P=99,Q=1"), "i=7", "EINVAL");
    }

    #[test]
    fn a_cycle_is_reported_before_the_chain_is_too_deep() {
        let mut term = Term::refusing();
        for id in 1..=9 {
            assert_ok(
                &term.send(&format!("a=t,i={id},f=32,s=1,v=1"), &PIXEL),
                &format!("i={id}"),
            );
        }
        assert_ok(&term.command("a=p,i=1,p=1"), "i=1,p=1");
        for id in 2..=9 {
            let parent = id - 1;
            assert_ok(
                &term.command(&format!("a=p,i={id},p=1,P={parent},Q=1")),
                &format!("i={id},p=1"),
            );
        }
        // Image 9 is eight links below image 1, so putting image 1 under it
        // both closes a loop and would be a ninth link: the loop is named.
        assert_error(&term.command("a=p,i=1,p=1,P=9,Q=1"), "i=1,p=1", "ECYCLE");
    }

    #[test]
    fn transmit_and_display_acknowledges_the_transmit_even_when_placing_fails() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=1,f=32,s=1,v=1,P=99,Q=1", &PIXEL), "i=1");
        assert!(term.has_image(1));
    }

    #[test]
    fn delete_never_answers() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_silent(&term.command("a=d"));
        assert_silent(&term.command("a=d,d=i,i=1"));
        assert_silent(&term.command("a=d,d=I,i=1"));
        assert_silent(&term.command("a=d,d=i,i=99"));
        assert_silent(&term.command("a=d,d=n,I=99"));
    }

    #[test]
    fn malformed_commands_are_dropped_without_a_reply() {
        let cases = [
            "a=z,i=1,f=32,s=1,v=1",
            "a=t,i=1,f=7,s=1,v=1",
            "a=t,i=abc,f=32,s=1,v=1",
            "a=t,i=4294967296,f=32,s=1,v=1",
            "a=t,i=1,f=32,s=-1,v=1",
            "a=t,i=1,t=x,f=32,s=1,v=1",
            "a=t,i=1,o=y,f=32,s=1,v=1",
            "a=t,i,f=32,s=1,v=1",
            "a=t,i=,f=32,s=1,v=1",
            "a=d,d=!,i=1",
        ];
        for control in cases {
            let mut term = Term::refusing();
            assert_silent(&term.send(control, &PIXEL));
            assert_eq!(term.image_count(), 0, "`{control}` must store nothing");
        }
        let mut term = Term::refusing();
        assert_silent(&term.feed(&apc_text("a=t,i=1,f=32,s=1,v=1", "!!!not base64!!!")));
        assert_eq!(term.image_count(), 0);
    }

    #[test]
    fn intermediate_chunks_of_a_successful_transfer_are_not_answered() {
        let mut term = Term::refusing();
        let data = px(&[PIXEL, PIXEL, PIXEL]);
        let mut parts = data.chunks(3).peekable();
        let first = parts.next().or_panic("at least one chunk");
        assert_silent(&term.send("a=t,i=1,f=32,s=3,v=1,m=1", first));
        while let Some(part) = parts.next() {
            let control = if parts.peek().is_some() { "m=1" } else { "m=0" };
            let reply = term.send(control, part);
            if parts.peek().is_some() {
                assert_silent(&reply);
            } else {
                assert_ok(&reply, "i=1");
            }
        }
        assert_eq!(&term.image(1).pixels[..], data.as_slice());
    }

    #[test]
    fn a_chunked_transfer_is_answered_under_the_ids_of_its_first_chunk() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=5,p=2,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_ok(&term.send("m=0,i=9,p=7", &[4]), "i=5,p=2");
        assert!(term.has_image(5));
        assert!(!term.has_image(9));
    }

    #[test]
    fn the_chunk_quiet_rule_for_a_successful_transfer() {
        let cases = [
            (0, 0, Sent::Reply),
            (1, 0, Sent::Nothing),
            (0, 1, Sent::Nothing),
            (2, 0, Sent::Nothing),
            (0, 2, Sent::Nothing),
            (1, 2, Sent::Nothing),
            (2, 1, Sent::Nothing),
        ];
        for (first, last, expected) in cases {
            let mut term = Term::refusing();
            let first_q = quiet_key(first);
            let last_q = quiet_key(last);
            term.send(&format!("a=t,i=1,f=32,s=1,v=1,m=1{first_q}"), &[1, 2, 3]);
            let reply = term.send(&format!("m=0{last_q}"), &[4]);
            match expected {
                Sent::Reply => assert_ok(&reply, "i=1"),
                Sent::Nothing => assert_silent(&reply),
            }
            assert!(term.has_image(1), "q={first}/{last} must not stop the work");
        }
    }

    #[test]
    fn the_chunk_quiet_rule_for_a_failing_transfer() {
        let cases = [
            (0, 0, Sent::Reply),
            (1, 0, Sent::Reply),
            (0, 1, Sent::Reply),
            (2, 0, Sent::Nothing),
            (0, 2, Sent::Nothing),
            (1, 2, Sent::Nothing),
            (2, 1, Sent::Reply),
        ];
        for (first, last, expected) in cases {
            let mut term = Term::refusing();
            let first_q = quiet_key(first);
            let last_q = quiet_key(last);
            // Two pixels are declared and one pixel arrives.
            term.send(&format!("a=t,i=1,f=32,s=2,v=1,m=1{first_q}"), &[1, 2, 3]);
            let reply = term.send(&format!("m=0{last_q}"), &[4]);
            match expected {
                Sent::Reply => assert_error(&reply, "i=1", "ENODATA"),
                Sent::Nothing => assert_silent(&reply),
            }
        }
    }

    /// The `,q=N` control item, or nothing for the default `0`.
    fn quiet_key(quiet: u8) -> String {
        if quiet == 0 {
            String::new()
        } else {
            format!(",q={quiet}")
        }
    }

    #[test]
    fn both_ids_in_a_continuation_chunk_is_einval_and_ends_the_transfer() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=5,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_error(&term.send("m=0,i=5,I=6", &[4]), "i=5,I=6", "EINVAL");
        assert_eq!(term.image_count(), 0);
        assert_ok(&term.send("a=t,i=6,f=32,s=1,v=1", &PIXEL), "i=6");
    }

    #[test]
    fn an_over_size_chunk_in_the_middle_of_a_transfer_is_efbig_once() {
        let oversize = "A".repeat(1_100_000);
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=5,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_error(&term.feed(&apc_text("m=1", &oversize)), "i=5", "EFBIG");

        // The rest of the abandoned transfer is swallowed without a word.
        assert_silent(&term.send("m=1", &[1, 2, 3]));
        assert_silent(&term.send("m=0", &[4]));
        assert_eq!(term.image_count(), 0);

        assert_ok(&term.send("a=t,i=6,f=32,s=1,v=1", &PIXEL), "i=6");
        assert!(term.has_image(6));
    }

    #[test]
    fn the_over_size_chunk_error_follows_the_first_chunks_quiet() {
        let oversize = "A".repeat(1_100_000);
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=5,q=2,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_silent(&term.feed(&apc_text("m=1", &oversize)));
        assert_eq!(term.image_count(), 0);
    }

    #[test]
    fn an_over_size_chunk_of_a_query_with_only_an_image_number_is_silent() {
        let oversize = "A".repeat(1_100_000);
        let mut term = Term::refusing();
        assert_silent(&term.send("a=q,I=5,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_silent(&term.feed(&apc_text("m=1", &oversize)));
        assert_silent(&term.send("m=0", &[4]));
    }

    #[test]
    fn an_over_size_chunk_of_a_query_echoes_only_the_image_id() {
        let oversize = "A".repeat(1_100_000);
        let mut term = Term::refusing();
        assert_silent(&term.send("a=q,i=5,p=3,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_error(&term.feed(&apc_text("m=1", &oversize)), "i=5", "EFBIG");
        assert_silent(&term.send("m=0", &[4]));
        assert_eq!(term.image_count(), 0);
    }

    #[test]
    fn an_over_size_chunk_of_a_transmit_still_echoes_every_id() {
        let oversize = "A".repeat(1_100_000);
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=5,p=3,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_error(&term.feed(&apc_text("m=1", &oversize)), "i=5,p=3", "EFBIG");
    }
}

// ---------------------------------------------------------------------------
// Image ids and numbers
// ---------------------------------------------------------------------------

mod image_ids {
    use super::*;

    #[test]
    fn a_client_image_id_is_the_key_the_image_is_stored_under() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=7,f=32,s=1,v=1", &PIXEL), "i=7");
        assert_eq!(&term.image(7).pixels[..], PIXEL);
        assert!(!term.has_image(1));
    }

    #[test]
    fn the_largest_image_id_is_accepted_and_one_more_is_a_malformed_command() {
        let mut term = Term::refusing();
        assert_ok(
            &term.send("a=t,i=4294967295,f=32,s=1,v=1", &PIXEL),
            "i=4294967295",
        );
        assert!(term.has_image(4_294_967_295));
        assert_silent(&term.send("a=t,i=4294967296,f=32,s=1,v=1", &PIXEL));
        assert_eq!(term.image_count(), 1);
    }

    #[test]
    fn an_image_number_alone_is_given_the_smallest_free_id() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=2,f=32,s=1,v=1", &PIXEL), "i=2");
        assert_ok(&term.send("a=t,I=9,f=32,s=1,v=1", &PIXEL), "i=1,I=9");
        assert_ok(&term.send("a=t,I=10,f=32,s=1,v=1", &PIXEL), "i=3,I=10");
    }

    #[test]
    fn an_id_freed_by_a_delete_is_assigned_again() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,I=1,f=32,s=1,v=1", &PIXEL), "i=1,I=1");
        assert_ok(&term.send("a=t,I=2,f=32,s=1,v=1", &PIXEL), "i=2,I=2");
        assert_silent(&term.command("a=d,d=I,i=1"));
        assert!(!term.has_image(1));
        assert_ok(&term.send("a=t,I=3,f=32,s=1,v=1", &PIXEL), "i=1,I=3");
    }

    #[test]
    fn transmitting_a_number_again_creates_a_new_image_each_time() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,I=13,f=32,s=1,v=1", &PIXEL), "i=1,I=13");
        assert_ok(&term.send("a=t,I=13,f=32,s=1,v=1", &px(&[RED])), "i=2,I=13");
        assert_eq!(term.image_count(), 2);
        assert_eq!(&term.image(1).pixels[..], PIXEL);
        assert_eq!(&term.image(2).pixels[..], RED);
    }

    #[test]
    fn a_by_number_delete_acts_on_the_newest_image_with_that_number() {
        let mut term = Term::refusing();
        for _ in 0..2 {
            assert_eq!(
                only_reply(&term.send("a=T,I=13,f=32,s=1,v=1", &PIXEL)).status,
                "OK"
            );
        }
        assert_silent(&term.command("a=d,d=N,I=13"));
        assert!(term.has_image(1), "the older image keeps its data");
        assert!(!term.has_image(2), "the newest image is the one deleted");
    }

    #[test]
    fn an_image_sent_without_an_id_is_stored_outside_the_client_id_range() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,f=32,s=1,v=1", &PIXEL));
        let (key, _) = term.store().iter().next().or_panic("one image is stored");
        assert!(
            *key >= FIRST_AUTO_IMAGE_ID,
            "key {key} could collide with a client id"
        );
        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &px(&[RED])), "i=1");
        assert_eq!(term.image_count(), 2, "a client id never replaces it");
    }

    #[test]
    fn retransmitting_an_id_deletes_its_placements_and_does_not_display_the_new_data() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert!(term.has_cells());
        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &px(&[RED])), "i=1");
        assert!(!term.has_cells(), "the old placements are gone");
        assert_eq!(&term.image(1).pixels[..], RED);
    }

    #[test]
    fn retransmitting_with_display_places_the_new_image() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_ok(&term.send("a=T,i=1,f=32,s=1,v=1", &px(&[RED])), "i=1");
        assert_eq!(term.image_cells().len(), 1);
        assert_eq!(&term.image(1).pixels[..], RED);
    }

    #[test]
    fn a_failed_retransmit_leaves_the_id_gone() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_error(&term.send("a=t,i=1,f=32,s=2,v=1", &PIXEL), "i=1", "ENODATA");
        assert!(!term.has_image(1));
        assert!(!term.has_cells());
    }

    #[test]
    fn a_chunked_retransmit_frees_the_old_image_when_its_first_chunk_arrives() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert!(term.has_cells());
        assert_silent(&term.send("a=t,i=1,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert!(
            !term.has_image(1),
            "the old data is freed at the first chunk"
        );
        assert!(!term.has_cells(), "and so are its placements");
    }

    #[test]
    fn a_chunked_retransmit_that_fails_leaves_the_id_gone() {
        let oversize = "A".repeat(1_100_000);
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_silent(&term.send("a=t,i=1,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_error(&term.feed(&apc_text("m=1", &oversize)), "i=1", "EFBIG");
        assert!(!term.has_image(1));
        assert!(!term.has_cells());
    }

    #[test]
    fn a_chunked_retransmit_that_completes_stores_the_new_image() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_silent(&term.send("a=t,i=1,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_ok(&term.send("m=0", &[4]), "i=1");
        assert_eq!(&term.image(1).pixels[..], [1, 2, 3, 4]);
        assert_eq!(term.image_count(), 1);
        assert!(!term.has_cells(), "the old placements stay deleted");
    }

    #[test]
    fn a_chunked_query_never_frees_the_image_it_names() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_silent(&term.send("a=q,i=1,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert!(term.has_image(1));
        assert_ok(&term.send("m=0", &[4]), "i=1");
        assert_eq!(&term.image(1).pixels[..], PIXEL);
        assert!(term.has_cells());
    }

    #[test]
    fn retransmitting_an_id_drops_its_frames_and_animation_state() {
        let mut term = term_with_frame();
        assert_silent(&term.command("a=a,i=1,s=3,v=4"));
        assert_ok(&term.send("a=t,i=1,f=32,s=2,v=1", &px(&[RED, BLUE])), "i=1");
        let image = term.image(1);
        assert!(image.frames.is_empty());
        assert_eq!(image.animation.run_mode, AnimationRunMode::Stopped);
        assert_eq!(image.animation.loop_count, 1);
    }

    #[test]
    fn placements_of_one_image_do_not_survive_a_retransmit_of_another_id() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_ok(&term.send("a=t,i=2,f=32,s=1,v=1", &PIXEL), "i=2");
        assert_ok(&term.send("a=t,i=2,f=32,s=1,v=1", &px(&[RED])), "i=2");
        assert!(term.has_cells(), "image 1 keeps its placement");
    }
}

// ---------------------------------------------------------------------------
// Transmission: formats, compression, chunking
// ---------------------------------------------------------------------------

mod transmission {
    use super::*;

    #[test]
    fn rgba_is_the_default_format_and_is_stored_as_sent() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,s=2,v=1", &px(&[RED, BLUE])), "i=1");
        let image = term.image(1);
        assert_eq!((image.width_px, image.height_px), (2, 1));
        assert_eq!(image.pixel_format, ImagePixelFormat::Rgba8);
        assert_eq!(&image.pixels[..], px(&[RED, BLUE]));
    }

    #[test]
    fn rgb_is_expanded_to_opaque_rgba() {
        let mut term = Term::refusing();
        assert_ok(
            &term.send("a=t,i=1,f=24,s=2,v=1", &[1, 2, 3, 4, 5, 6]),
            "i=1",
        );
        assert_eq!(&term.image(1).pixels[..], [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn png_dimensions_come_from_the_png_not_from_s_and_v() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,f=100", &png_bytes(2, 1, RED)), "i=1");
        let image = term.image(1);
        assert_eq!((image.width_px, image.height_px), (2, 1));
        assert_eq!(&image.pixels[..], px(&[RED, RED]));

        assert_ok(
            &term.send("a=t,i=2,f=100,s=9,v=9", &png_bytes(3, 2, BLUE)),
            "i=2",
        );
        assert_eq!(
            (term.image(2).width_px, term.image(2).height_px),
            (3, 2),
            "s and v do not override the PNG header"
        );
    }

    #[test]
    fn zlib_compressed_raw_data_is_inflated() {
        let mut term = Term::refusing();
        let data = [1, 2, 3, 4, 5, 6];
        assert_ok(&term.send("a=t,i=1,f=24,s=2,v=1,o=z", &zlib(&data)), "i=1");
        assert_eq!(&term.image(1).pixels[..], [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn compressed_png_is_accepted_with_its_size() {
        let mut term = Term::refusing();
        let png = png_bytes(2, 1, GREEN);
        let control = format!("a=t,i=1,f=100,o=z,S={}", png.len());
        assert_ok(&term.send(&control, &zlib(&png)), "i=1");
        assert_eq!(&term.image(1).pixels[..], px(&[GREEN, GREEN]));
    }

    #[test]
    fn compressed_png_without_its_size_is_still_accepted() {
        let mut term = Term::refusing();
        assert_ok(
            &term.send("a=t,i=1,f=100,o=z", &zlib(&png_bytes(2, 1, GREEN))),
            "i=1",
        );
        assert!(term.has_image(1));
    }

    #[test]
    fn compressed_data_that_inflates_short_is_enodata() {
        let mut term = Term::refusing();
        assert_error(
            &term.send("a=t,i=1,f=32,s=2,v=1,o=z", &zlib(&px(&[RED]))),
            "i=1",
            "ENODATA",
        );
        assert_error(
            &term.send("a=q,i=1,f=32,s=2,v=1,o=z", &zlib(&px(&[RED]))),
            "i=1",
            "ENODATA",
        );
        assert_eq!(term.image_count(), 0);
    }

    #[test]
    fn a_chunked_transfer_assembles_the_image() {
        let mut term = Term::refusing();
        let data = px(&[RED, GREEN, BLUE, WHITE]);
        assert_silent(&term.send("a=t,i=1,f=32,s=2,v=2,m=1", &data[..6]));
        assert_silent(&term.send("m=1", &data[6..12]));
        assert_ok(&term.send("m=0", &data[12..]), "i=1");
        assert_eq!(&term.image(1).pixels[..], data.as_slice());
    }

    #[test]
    fn a_chunked_png_assembles_the_image() {
        let mut term = Term::refusing();
        let png = png_bytes(2, 2, BLUE);
        let (head, tail) = png.split_at(30);
        assert_silent(&term.send("a=t,i=1,f=100,m=1", head));
        assert_ok(&term.send("m=0", tail), "i=1");
        assert_eq!(term.image(1).width_px, 2);
    }

    #[test]
    fn a_chunked_compressed_transfer_is_inflated_after_assembly() {
        let mut term = Term::refusing();
        let compressed = zlib(&px(&[RED, GREEN]));
        let (head, tail) = compressed.split_at(6);
        assert_silent(&term.send("a=t,i=1,f=32,s=2,v=1,o=z,m=1", head));
        assert_ok(&term.send("m=0", tail), "i=1");
        assert_eq!(&term.image(1).pixels[..], px(&[RED, GREEN]));
    }

    #[test]
    fn a_chunked_transmit_and_display_places_the_image_where_the_cursor_is_at_the_end() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=T,i=1,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        term.feed(b"\x1b[5;7H");
        assert_ok(&term.send("m=0", &[4]), "i=1");
        let cells = term.image_cells();
        assert_eq!(cells.iter().min().copied(), Some((4, 6)));
    }

    #[test]
    fn c_one_leaves_the_cursor_where_it_was() {
        let mut term = Term::refusing();
        term.feed(b"\x1b[5;7H");
        let before = term.cursor();
        assert_ok(&term.send("a=T,i=1,C=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert!(term.has_cells());
        assert_eq!(term.cursor(), before, "a=T with C=1");
        assert_ok(&term.command("a=p,i=1,C=1"), "i=1");
        assert_eq!(term.cursor(), before, "a=p with C=1");
    }

    #[test]
    fn nothing_is_displayed_until_the_final_chunk_arrives() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=T,i=1,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert!(!term.has_cells());
        assert!(!term.has_image(1));
    }

    #[test]
    fn a_delete_in_the_middle_of_a_chunked_transfer_aborts_it() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=5,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_silent(&term.command("a=d,d=i,i=99"));
        // The tail has no command of its own to attach to, and no id.
        assert_silent(&term.send("m=0", &[4]));
        assert!(!term.has_image(5));
    }

    #[test]
    fn a_command_for_another_action_in_the_middle_of_a_chunked_transfer_discards_the_upload() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=5,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_ok(&term.send("a=q,i=6,f=32,s=1,v=1", &PIXEL), "i=6");
        assert_silent(&term.send("m=0", &[4]));
        assert_eq!(term.image_count(), 0, "image 5 was never completed");
    }

    #[test]
    fn the_direct_medium_works_while_file_media_are_refused() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,t=d,f=32,s=1,v=1", &PIXEL), "i=1");
    }

    // -- indexed colour -----------------------------------------------------

    #[test]
    fn f8_stores_one_palette_index_byte_per_pixel() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,f=8,s=2,v=2", &[0, 1, 248, 255]), "i=1");
        let image = term.image(1);
        assert_eq!(image.pixel_format, ImagePixelFormat::Indexed8);
        assert_eq!(&image.pixels[..], [0, 1, 248, 255]);
        assert_eq!((image.width_px, image.height_px), (2, 2));
    }

    #[test]
    fn f16_stores_an_index_and_an_alpha_byte_per_pixel() {
        let mut term = Term::refusing();
        let data = [0, 255, 1, 128, 248, 0, 255, 255];
        assert_ok(&term.send("a=t,i=1,f=16,s=2,v=2", &data), "i=1");
        let image = term.image(1);
        assert_eq!(image.pixel_format, ImagePixelFormat::IndexedAlpha16);
        assert_eq!(&image.pixels[..], data);
    }

    #[test]
    fn indexed_data_must_have_exactly_the_declared_length() {
        let cases: [(&str, usize, &str); 4] = [
            ("f=8", 3, "ENODATA"),
            ("f=8", 5, "EFBIG"),
            ("f=16", 7, "ENODATA"),
            ("f=16", 9, "EFBIG"),
        ];
        for (format, length, code) in cases {
            let mut term = Term::refusing();
            let control = format!("a=t,i=1,{format},s=2,v=2");
            assert_error(&term.send(&control, &vec![7; length]), "i=1", code);
            assert_eq!(term.image_count(), 0);
        }
    }

    #[test]
    fn an_indexed_query_answers_ok_and_stores_nothing() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=q,i=31,f=8,s=2,v=1", &[1, 2]), "i=31");
        assert_ok(&term.send("a=q,i=31,f=16,s=1,v=1", &[1, 2]), "i=31");
        assert_error(&term.send("a=q,i=31,f=8,s=2,v=1", &[1]), "i=31", "ENODATA");
        assert_eq!(term.image_count(), 0);
    }

    #[test]
    fn indexed_data_can_be_compressed_and_chunked() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,f=8,s=2,v=1,o=z", &zlib(&[3, 4])), "i=1");
        assert_eq!(&term.image(1).pixels[..], [3, 4]);

        assert_silent(&term.send("a=t,i=2,f=16,s=2,v=1,m=1", &[1, 2, 3]));
        assert_ok(&term.send("m=0", &[4]), "i=2");
        assert_eq!(&term.image(2).pixels[..], [1, 2, 3, 4]);
    }

    #[test]
    fn indexed_images_refuse_animation_frames_and_composition() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,f=8,s=2,v=1", &[1, 2]), "i=1");
        assert_error(
            &term.send("a=f,i=1,f=32,s=2,v=1", &px(&[RED, BLUE])),
            "i=1",
            "EINVAL",
        );
        assert_error(&term.command("a=c,i=1,r=1,c=1,w=1,x=1"), "i=1", "EINVAL");
        assert_error(&term.command("a=c,i=99,r=1,c=1"), "i=99", "ENOENT");
        assert!(term.image(1).frames.is_empty());
    }

    #[test]
    fn indexed_frame_data_is_refused_for_a_direct_colour_image() {
        let mut term = term_with_image();
        assert_error(&term.send("a=f,i=1,f=8,s=2,v=1", &[1, 2]), "i=1", "EINVAL");
        assert_error(
            &term.send("a=f,i=1,f=16,s=2,v=1", &[1, 2, 3, 4]),
            "i=1",
            "EINVAL",
        );
        assert!(term.image(1).frames.is_empty());
    }

    #[test]
    fn retransmitting_between_indexed_and_direct_formats_replaces_the_image() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,f=8,s=1,v=1", &[9]), "i=1");
        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_eq!(term.image(1).pixel_format, ImagePixelFormat::Rgba8);
        assert_ok(&term.send("a=t,i=1,f=16,s=1,v=1", &[9, 9]), "i=1");
        assert_eq!(term.image(1).pixel_format, ImagePixelFormat::IndexedAlpha16);
    }
}

// ---------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------

mod limits {
    use super::*;

    #[test]
    fn ten_thousand_pixels_on_a_side_is_accepted() {
        let mut term = Term::refusing();
        assert_ok(
            &term.send("a=t,i=1,f=32,s=10000,v=1", &vec![0; 40_000]),
            "i=1",
        );
        assert_ok(
            &term.send("a=t,i=2,f=32,s=1,v=10000", &vec![0; 40_000]),
            "i=2",
        );
        assert_ok(
            &term.send("a=t,i=3,f=8,s=10000,v=1", &vec![0; 10_000]),
            "i=3",
        );
    }

    #[test]
    fn more_than_ten_thousand_pixels_is_einval_whatever_the_format() {
        for control in [
            "a=t,i=1,f=32,s=10001,v=1",
            "a=t,i=1,f=32,s=1,v=10001",
            "a=t,i=1,f=24,s=10001,v=1",
            "a=t,i=1,f=8,s=10001,v=1",
            "a=t,i=1,f=16,s=1,v=10001",
            "a=q,i=1,f=32,s=10001,v=1",
        ] {
            let mut term = Term::refusing();
            // Refused before the data length is compared, so short data is
            // still `EINVAL`, never `ENODATA`.
            assert_error(&term.send(control, &PIXEL), "i=1", "EINVAL");
            assert_eq!(term.image_count(), 0, "{control}");
        }
    }

    #[test]
    fn animation_frames_obey_the_same_dimension_limit() {
        let mut term = term_with_image();
        assert_error(
            &term.send("a=f,i=1,f=32,s=10001,v=1", &PIXEL),
            "i=1",
            "EINVAL",
        );
        assert_error(
            &term.send("a=f,i=1,f=100,s=1,v=10001", &png_bytes(1, 1, RED)),
            "i=1",
            "EINVAL",
        );
        assert!(term.image(1).frames.is_empty());
    }

    #[test]
    fn a_png_of_ten_thousand_pixels_is_accepted_and_one_more_is_enomem() {
        let mut term = Term::refusing();
        assert_ok(
            &term.send("a=t,i=1,f=100", &png_bytes(10_000, 1, RED)),
            "i=1",
        );
        assert_eq!(term.image(1).width_px, 10_000);

        assert_error(
            &term.send("a=t,i=2,f=100", &png_bytes(10_001, 1, RED)),
            "i=2",
            "ENOMEM",
        );
        assert_error(
            &term.send("a=t,i=3,f=100", &png_bytes(1, 10_001, RED)),
            "i=3",
            "ENOMEM",
        );
        assert_error(
            &term.send("a=q,i=4,f=100", &png_bytes(10_001, 1, RED)),
            "i=4",
            "ENOMEM",
        );
        assert!(!term.has_image(2) && !term.has_image(3));
    }

    #[test]
    fn data_that_inflates_past_the_pixel_size_is_einval() {
        let mut term = Term::refusing();
        let bomb = zlib(&vec![0; 1 << 20]);
        assert_error(
            &term.send("a=t,i=1,f=32,s=1,v=1,o=z", &bomb),
            "i=1",
            "EINVAL",
        );
        assert_error(
            &term.send("a=t,i=1,f=32,s=1,v=1,o=z", &zlib(&[0; 5])),
            "i=1",
            "EINVAL",
        );
        assert_error(
            &term.send("a=q,i=1,f=8,s=1,v=1,o=z", &bomb),
            "i=1",
            "EINVAL",
        );
        assert_eq!(term.image_count(), 0);
    }

    #[test]
    fn a_png_that_inflates_past_its_declared_size_is_einval() {
        let mut term = Term::refusing();
        let png = png_bytes(2, 2, RED);
        let control = format!("a=t,i=1,f=100,o=z,S={}", png.len() - 1);
        assert_error(&term.send(&control, &zlib(&png)), "i=1", "EINVAL");
        assert_eq!(term.image_count(), 0);
    }

    #[test]
    fn a_huge_s_for_a_small_file_is_not_used_to_size_anything() {
        // The sender's `S` bounds the read but never an allocation: a raw
        // read is clamped to the size the pixels need, so a four-gigabyte
        // claim over a four-byte file loads like any other.
        let mut term = Term::allowing();
        let file = TempFile::with_contents(&PIXEL);
        let control = "a=t,i=1,t=f,f=32,s=1,v=1,S=4000000000";
        assert_ok(&term.send(control, file.path_bytes()), "i=1");
        assert_eq!(&term.image(1).pixels[..], PIXEL);
    }
}

// ---------------------------------------------------------------------------
// Usage hints
// ---------------------------------------------------------------------------

mod usage_hint {
    use super::*;

    fn hint_of(term: &Term, id: u64) -> ImageUsageHint {
        term.image(id).usage_hint
    }

    #[test]
    fn n_one_marks_an_image_transient_and_it_is_still_stored_and_acknowledged() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,N=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_eq!(hint_of(&term, 1), ImageUsageHint::Transient);
    }

    #[test]
    fn only_bit_zero_of_n_means_anything() {
        let mut term = Term::refusing();
        for (id, mask, expected) in [
            (1, 0, ImageUsageHint::Persistent),
            (2, 2, ImageUsageHint::Persistent),
            (3, 3, ImageUsageHint::Transient),
            (4, 1, ImageUsageHint::Transient),
        ] {
            let control = format!("a=t,i={id},N={mask},f=32,s=1,v=1");
            assert_ok(&term.send(&control, &PIXEL), &format!("i={id}"));
            assert_eq!(hint_of(&term, id), expected, "N={mask}");
        }
    }

    #[test]
    fn an_image_without_n_is_persistent() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_eq!(hint_of(&term, 1), ImageUsageHint::Persistent);
    }

    #[test]
    fn a_non_numeric_n_drops_the_command() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=1,N=x,f=32,s=1,v=1", &PIXEL));
        assert_eq!(term.image_count(), 0);
    }

    #[test]
    fn n_on_a_placement_command_changes_nothing() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        assert_ok(&term.send("a=t,i=2,N=1,f=32,s=1,v=1", &PIXEL), "i=2");
        assert_ok(&term.command("a=p,i=1,N=1"), "i=1");
        assert_ok(&term.command("a=p,i=2,N=0"), "i=2");
        assert_eq!(hint_of(&term, 1), ImageUsageHint::Persistent);
        assert_eq!(hint_of(&term, 2), ImageUsageHint::Transient);
    }

    #[test]
    fn a_frame_carries_the_hint_it_was_transmitted_with() {
        let mut term = term_with_image();
        assert_ok(&add_frame(&mut term, "N=1", &[GREEN, GREEN]), "i=1,r=2");
        assert_ok(&add_frame(&mut term, "", &[GREEN, GREEN]), "i=1,r=3");
        let image = term.image(1);
        assert_eq!(image.frame_usage_hint(1), Some(ImageUsageHint::Persistent));
        assert_eq!(image.frame_usage_hint(2), Some(ImageUsageHint::Transient));
        assert_eq!(image.frame_usage_hint(3), Some(ImageUsageHint::Persistent));
    }

    #[test]
    fn a_frame_composed_onto_a_transient_base_is_transient() {
        let mut term = term_with_image();
        assert_ok(&add_frame(&mut term, "N=1", &[GREEN, GREEN]), "i=1,r=2");
        assert_ok(&add_frame(&mut term, "c=2", &[RED, RED]), "i=1,r=3");
        assert_eq!(
            term.image(1).frame_usage_hint(3),
            Some(ImageUsageHint::Transient)
        );
    }

    #[test]
    fn a_frame_edited_in_place_keeps_a_transient_hint() {
        let mut term = term_with_image();
        assert_ok(&add_frame(&mut term, "N=1", &[GREEN, GREEN]), "i=1,r=2");
        assert_ok(&add_frame(&mut term, "r=2", &[RED, RED]), "i=1,r=2");
        assert_eq!(
            term.image(1).frame_usage_hint(2),
            Some(ImageUsageHint::Transient)
        );
    }

    #[test]
    fn a_composition_makes_the_destination_transient_if_either_frame_is() {
        let mut term = term_with_image();
        assert_ok(&add_frame(&mut term, "N=1", &[GREEN, GREEN]), "i=1,r=2");
        assert_ok(&add_frame(&mut term, "", &[RED, RED]), "i=1,r=3");
        assert_ok(&term.command("a=c,i=1,r=2,c=3,w=1,h=1"), "i=1");
        assert_eq!(
            term.image(1).frame_usage_hint(3),
            Some(ImageUsageHint::Transient),
            "a transient source taints the destination"
        );
        assert_ok(&term.command("a=c,i=1,r=1,c=2,w=1,h=1,x=1"), "i=1");
        assert_eq!(
            term.image(1).frame_usage_hint(2),
            Some(ImageUsageHint::Transient),
            "a transient destination stays transient"
        );
    }

    #[test]
    fn a_transient_frame_does_not_bypass_the_frame_pool() {
        let mut term = term_with_image();
        term.set_frame_pool_cap(8);
        assert_ok(&add_frame(&mut term, "N=1", &[GREEN, GREEN]), "i=1,r=2");
        assert_error(
            &add_frame(&mut term, "N=1", &[GREEN, GREEN]),
            "i=1",
            "ENOSPC",
        );
        assert_eq!(term.image(1).frames.len(), 1);
    }
}

// ---------------------------------------------------------------------------
// Host media: files and shared memory
// ---------------------------------------------------------------------------

mod host_media {
    use super::*;

    #[test]
    fn a_file_is_read_and_left_in_place() {
        let mut term = Term::allowing();
        let file = TempFile::with_contents(&PIXEL);
        assert_ok(
            &term.send("a=t,i=1,t=f,f=32,s=1,v=1", file.path_bytes()),
            "i=1",
        );
        assert_eq!(&term.image(1).pixels[..], PIXEL);
        assert!(file.exists());
    }

    #[test]
    fn a_png_file_is_decoded() {
        let mut term = Term::allowing();
        let file = TempFile::with_contents(&png_bytes(2, 1, GREEN));
        assert_ok(&term.send("a=t,i=1,t=f,f=100", file.path_bytes()), "i=1");
        assert_eq!(&term.image(1).pixels[..], px(&[GREEN, GREEN]));
    }

    #[test]
    fn a_file_is_read_by_a_query_too_and_nothing_is_stored() {
        let mut term = Term::allowing();
        let file = TempFile::with_contents(&PIXEL);
        assert_ok(
            &term.send("a=q,i=1,t=f,f=32,s=1,v=1", file.path_bytes()),
            "i=1",
        );
        assert_eq!(term.image_count(), 0);
        assert!(file.exists());
    }

    #[test]
    fn a_file_can_supply_an_animation_frame() {
        let mut term = term_with_image();
        term.state.handler.set_host_capabilities(HostCapabilities {
            kitty_file_transmission: KittyFileTransmission::Allowed,
            ..HostCapabilities::default()
        });
        let file = TempFile::with_contents(&px(&[GREEN, GREEN]));
        assert_ok(
            &term.send("a=f,i=1,t=f,f=32,s=2,v=1", file.path_bytes()),
            "i=1,r=2",
        );
        assert_eq!(term.frame(1, 2), px(&[GREEN, GREEN]));
    }

    #[test]
    fn s_and_o_select_the_range_of_the_file() {
        let mut term = Term::allowing();
        let file = TempFile::with_contents(&[9, 9, 9, 9, 1, 2, 3, 4, 8, 8]);
        assert_ok(
            &term.send("a=t,i=1,t=f,f=32,s=1,v=1,O=4,S=4", file.path_bytes()),
            "i=1",
        );
        assert_eq!(&term.image(1).pixels[..], [1, 2, 3, 4]);
    }

    #[test]
    fn without_s_a_raw_file_is_read_from_the_offset_up_to_the_pixel_size() {
        let mut term = Term::allowing();
        let file = TempFile::with_contents(&[9, 9, 9, 9, 1, 2, 3, 4, 8, 8]);
        assert_ok(
            &term.send("a=t,i=1,t=f,f=32,s=1,v=1,O=4", file.path_bytes()),
            "i=1",
        );
        assert_eq!(&term.image(1).pixels[..], [1, 2, 3, 4]);
    }

    #[test]
    fn s_zero_reads_to_the_end_of_the_file() {
        let mut term = Term::allowing();
        let mut contents = vec![0, 0, 0, 0];
        contents.extend_from_slice(&png_bytes(2, 1, BLUE));
        let file = TempFile::with_contents(&contents);
        assert_ok(
            &term.send("a=t,i=1,t=f,f=100,O=4,S=0", file.path_bytes()),
            "i=1",
        );
        assert_eq!(&term.image(1).pixels[..], px(&[BLUE, BLUE]));
    }

    #[test]
    fn a_range_the_file_cannot_supply_fails_uniformly() {
        let file = TempFile::with_contents(&[9, 9, 9, 9, 1, 2, 3, 4, 8, 8]);
        for window in ["O=10", "O=100", "O=8,S=4"] {
            let mut term = Term::allowing();
            let control = format!("a=t,i=1,t=f,f=32,s=1,v=1,{window}");
            assert_host_failure(&term.send(&control, file.path_bytes()), "i=1");
            assert_eq!(term.image_count(), 0, "{window}");
        }
    }

    #[test]
    fn a_file_smaller_than_the_claimed_size_fails_like_a_missing_one() {
        let mut term = Term::allowing();
        let file = TempFile::with_contents(&[1, 2]);
        assert_host_failure(
            &term.send("a=t,i=1,t=f,f=32,s=1,v=1", file.path_bytes()),
            "i=1",
        );
        let empty = TempFile::with_contents(&[]);
        assert_host_failure(
            &term.send("a=t,i=1,t=f,f=32,s=1,v=1", empty.path_bytes()),
            "i=1",
        );
    }

    #[test]
    fn every_way_a_file_can_fail_gets_the_identical_reply() {
        let dir = freminal_common::test_temp::tempdir().or_panic("a temporary directory");
        let missing = dir.path().join("missing.bin");
        let not_png = TempFile::with_contents(b"this is not an image");
        let wide_png = TempFile::with_contents(&png_bytes(10_001, 1, RED));
        let short_zlib = TempFile::with_contents(&zlib(&px(&[RED])));
        let good = TempFile::with_contents(&PIXEL);

        let path_of = |path: &Path| path.to_str().or_panic("a UTF-8 path").as_bytes().to_vec();
        let cases: Vec<(&str, &str, Vec<u8>)> = vec![
            (
                "missing file",
                "a=t,i=1,t=f,f=32,s=1,v=1",
                path_of(&missing),
            ),
            (
                "a directory",
                "a=t,i=1,t=f,f=32,s=1,v=1",
                path_of(dir.path()),
            ),
            (
                "a relative path",
                "a=t,i=1,t=f,f=32,s=1,v=1",
                b"relative/image.bin".to_vec(),
            ),
            (
                "not a png",
                "a=t,i=1,t=f,f=100",
                not_png.path_bytes().to_vec(),
            ),
            (
                "png too wide to decode",
                "a=t,i=1,t=f,f=100",
                wide_png.path_bytes().to_vec(),
            ),
            (
                "compressed data that inflates short",
                "a=t,i=1,t=f,f=32,s=2,v=1,o=z",
                short_zlib.path_bytes().to_vec(),
            ),
            (
                "missing width",
                "a=t,i=1,t=f,f=32,v=1",
                good.path_bytes().to_vec(),
            ),
            (
                "zero height",
                "a=t,i=1,t=f,f=32,s=1,v=0",
                good.path_bytes().to_vec(),
            ),
            (
                "dimensions over the limit",
                "a=t,i=1,t=f,f=32,s=10001,v=1",
                good.path_bytes().to_vec(),
            ),
        ];
        // Cases that need unix paths or symlinks.
        #[cfg(unix)]
        let cases = {
            let mut cases = cases;
            let loop_a = dir.path().join("loop-a");
            let loop_b = dir.path().join("loop-b");
            std::os::unix::fs::symlink(&loop_b, &loop_a).or_panic("creating a symlink");
            std::os::unix::fs::symlink(&loop_a, &loop_b).or_panic("creating a symlink");
            cases.push((
                "a symlink loop",
                "a=t,i=1,t=f,f=32,s=1,v=1",
                path_of(&loop_a),
            ));
            cases.push((
                "a file under /proc",
                "a=t,i=1,t=f,f=32,s=1,v=1",
                b"/proc/self/status".to_vec(),
            ));
            cases.push((
                "a device file",
                "a=t,i=1,t=f,f=32,s=1,v=1",
                b"/dev/zero".to_vec(),
            ));
            cases
        };

        for (name, control, payload) in cases {
            let mut term = Term::allowing();
            let reply = term.send(control, &payload);
            assert_eq!(
                reply,
                framed(&format!("i=1;{HOST_FAILURE}")),
                "{name}: every failure must answer identically"
            );
            let query = control.replacen("a=t", "a=q", 1);
            assert_host_failure(&term.send(&query, &payload), "i=1");
            assert_eq!(term.image_count(), 0, "{name}");
        }
    }

    #[test]
    fn a_host_failure_echoes_the_ids_the_command_sent() {
        let mut term = Term::allowing();
        assert_host_failure(
            &term.send("a=t,I=3,p=2,t=f,f=32,s=1,v=1", b"/nonexistent/path"),
            "I=3,p=2",
        );
        assert_silent(&term.send("a=t,t=f,f=32,s=1,v=1", b"/nonexistent/path"));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_to_a_regular_file_is_followed() {
        let mut term = Term::allowing();
        let file = TempFile::with_contents(&PIXEL);
        let link = file.path().with_file_name("link.bin");
        std::os::unix::fs::symlink(file.path(), &link).or_panic("creating a symlink");
        let payload = link.to_str().or_panic("a UTF-8 path").as_bytes().to_vec();
        assert_ok(&term.send("a=t,i=1,t=f,f=32,s=1,v=1", &payload), "i=1");
        assert_eq!(&term.image(1).pixels[..], PIXEL);
    }

    #[test]
    fn a_temporary_file_with_the_marker_is_deleted_after_it_is_read() {
        let mut term = Term::allowing();
        let file = TempFile::marked(&PIXEL);
        assert_ok(
            &term.send("a=t,i=1,t=t,f=32,s=1,v=1", file.path_bytes()),
            "i=1",
        );
        assert_eq!(&term.image(1).pixels[..], PIXEL);
        assert!(!file.exists(), "a marked temporary file is consumed");
    }

    #[test]
    fn a_query_consumes_a_marked_temporary_file_too() {
        let mut term = Term::allowing();
        let file = TempFile::marked(&PIXEL);
        assert_ok(
            &term.send("a=q,i=1,t=t,f=32,s=1,v=1", file.path_bytes()),
            "i=1",
        );
        assert!(!file.exists());
        assert_eq!(term.image_count(), 0);
    }

    #[test]
    fn a_temporary_file_without_the_marker_is_read_but_never_deleted() {
        let mut term = Term::allowing();
        let file = TempFile::with_contents(&PIXEL);
        assert_ok(
            &term.send("a=t,i=1,t=t,f=32,s=1,v=1", file.path_bytes()),
            "i=1",
        );
        assert!(file.exists(), "only marked files may be deleted");
    }

    #[test]
    fn a_marked_file_whose_read_fails_after_it_opened_is_still_deleted() {
        let mut term = Term::allowing();
        let file = TempFile::marked(&[1, 2]);
        assert_host_failure(
            &term.send("a=t,i=1,t=t,f=32,s=1,v=1", file.path_bytes()),
            "i=1",
        );
        assert!(!file.exists());
    }

    #[test]
    fn a_marked_file_that_does_not_exist_leaves_nothing_to_delete_and_fails_uniformly() {
        let mut term = Term::allowing();
        let file = TempFile::marked(&PIXEL);
        let payload = file
            .path()
            .with_file_name("gone.bin")
            .to_str()
            .or_panic("a UTF-8 path")
            .as_bytes()
            .to_vec();
        assert_host_failure(&term.send("a=t,i=1,t=t,f=32,s=1,v=1", &payload), "i=1");
        assert!(file.exists(), "an unrelated file is untouched");
    }

    #[test]
    fn a_refusing_host_answers_every_file_medium_with_the_uniform_failure() {
        for medium in ["f", "t", "s"] {
            let file = TempFile::marked(&PIXEL);
            let mut term = Term::refusing();
            for action in ["t", "T", "q"] {
                let control = format!("a={action},i=1,t={medium},f=32,s=1,v=1");
                assert_host_failure(&term.send(&control, file.path_bytes()), "i=1");
            }
            assert_eq!(term.image_count(), 0, "t={medium}");
            assert!(file.exists(), "t={medium} must not touch the file");
        }
    }

    #[test]
    fn a_refusing_host_refuses_frames_from_files_and_never_deletes_them() {
        let mut term = term_with_image();
        let file = TempFile::marked(&px(&[GREEN, GREEN]));
        assert_host_failure(
            &term.send("a=f,i=1,t=t,f=32,s=2,v=1", file.path_bytes()),
            "i=1",
        );
        assert!(file.exists());
        assert!(term.image(1).frames.is_empty());
    }

    #[test]
    fn a_refused_medium_is_indistinguishable_from_an_unreadable_file() {
        let mut refusing = Term::refusing();
        let mut allowing = Term::allowing();
        let control = "a=t,i=1,t=f,f=32,s=1,v=1";
        let payload = b"/nonexistent/path";
        assert_eq!(
            refusing.send(control, payload),
            allowing.send(control, payload)
        );
    }

    #[test]
    fn a_refusing_host_still_answers_quiet_rules_for_files() {
        let mut term = Term::refusing();
        assert_host_failure(&term.send("a=t,i=1,t=f,q=1,f=32,s=1,v=1", b"/x"), "i=1");
        assert_silent(&term.send("a=t,i=1,t=f,q=2,f=32,s=1,v=1", b"/x"));
        assert_silent(&term.send("a=t,t=f,f=32,s=1,v=1", b"/x"));
    }
}

// OpenBSD refuses every `t=s` transmission (its `shm_open` cannot open an
// object without risking a block on a planted FIFO); that refusal is tested
// beside `open_kitty_shm_object`.
#[cfg(all(unix, not(target_os = "openbsd")))]
mod shared_memory {
    use super::*;
    use nix::fcntl::OFlag;
    use nix::sys::mman::{shm_open, shm_unlink};
    use nix::sys::stat::Mode;
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT: AtomicU32 = AtomicU32::new(0);

    /// A shared-memory name unique to this process and call, with `prefix`
    /// (`"/"` or nothing) in front.
    fn unique_name(prefix: &str) -> String {
        format!(
            "{prefix}frem-gc-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }

    /// A POSIX shared-memory object removed on drop if it still exists.
    struct ShmObject {
        name: String,
    }

    impl ShmObject {
        /// The object's size as the kernel reports it. Linux reports exactly
        /// the bytes it was sized to; XNU rounds a shared-memory object up to
        /// whole pages, and a range inside that rounding reads as zeros.
        fn reported_len(&self) -> u64 {
            let fd = shm_open(self.name.as_str(), OFlag::O_RDONLY, Mode::empty())
                .or_panic("reopening the shared memory object");
            std::fs::File::from(fd)
                .metadata()
                .or_panic("measuring the shared memory object")
                .len()
        }

        /// Create and fill a POSIX shared-memory object (every platform but
        /// macOS: XNU shared-memory objects support `write`/`pwrite`
        /// everywhere else, so a plain `write_all` after `ftruncate` works).
        #[cfg(not(target_os = "macos"))]
        fn create(name: String, contents: &[u8]) -> Self {
            let fd = shm_open(
                name.as_str(),
                OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_RDWR,
                Mode::S_IRUSR | Mode::S_IWUSR,
            )
            .or_panic("creating a shared memory object");
            let mut file = std::fs::File::from(fd);
            file.set_len(u64::try_from(contents.len()).or_panic("a small length"))
                .or_panic("sizing the shared memory object");
            file.write_all(contents)
                .or_panic("filling the shared memory object");
            Self { name }
        }

        /// macOS variant: XNU POSIX shared-memory objects reject `write` /
        /// `pwrite` (`ESPIPE`/`ENXIO`), matching the production
        /// `read_kitty_shm_range` reader in `graphics_kitty.rs` and its own
        /// macOS test fixture — the only way in or out is `mmap`.
        #[cfg(target_os = "macos")]
        fn create(name: String, contents: &[u8]) -> Self {
            use nix::sys::mman::{MapFlags, ProtFlags, mmap, munmap};

            let fd = shm_open(
                name.as_str(),
                OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_RDWR,
                Mode::S_IRUSR | Mode::S_IWUSR,
            )
            .or_panic("creating a shared memory object");
            let file = std::fs::File::from(fd);
            file.set_len(u64::try_from(contents.len()).or_panic("a small length"))
                .or_panic("sizing the shared memory object");
            if let Some(len) = std::num::NonZeroUsize::new(contents.len()) {
                // SAFETY: the object was just sized to `contents.len()`
                // bytes, so the writable mapping covers exactly that and
                // nothing else; it is unmapped before this function returns.
                unsafe {
                    let ptr = mmap(
                        None,
                        len,
                        ProtFlags::PROT_READ | ProtFlags::PROT_WRITE,
                        MapFlags::MAP_SHARED,
                        &file,
                        0,
                    )
                    .or_panic("mapping the shared memory object");
                    std::ptr::copy_nonoverlapping(
                        contents.as_ptr(),
                        ptr.as_ptr().cast::<u8>(),
                        contents.len(),
                    );
                    munmap(ptr, len.get()).or_panic("unmapping the shared memory object");
                }
            }
            Self { name }
        }

        fn exists(&self) -> bool {
            shm_open(self.name.as_str(), OFlag::O_RDONLY, Mode::empty()).is_ok()
        }
    }

    impl Drop for ShmObject {
        fn drop(&mut self) {
            let _ = shm_unlink(self.name.as_str());
        }
    }

    #[test]
    fn an_object_is_read_and_then_unlinked() {
        let mut term = Term::allowing();
        let object = ShmObject::create(unique_name("/"), &PIXEL);
        assert_ok(
            &term.send("a=t,i=1,t=s,f=32,s=1,v=1", object.name.as_bytes()),
            "i=1",
        );
        assert_eq!(&term.image(1).pixels[..], PIXEL);
        assert!(!object.exists(), "the object is unlinked after the read");
    }

    #[test]
    fn a_name_without_a_leading_slash_is_accepted() {
        let mut term = Term::allowing();
        let object = ShmObject::create(unique_name(""), &PIXEL);
        assert_ok(
            &term.send("a=t,i=1,t=s,f=32,s=1,v=1", object.name.as_bytes()),
            "i=1",
        );
        assert_eq!(&term.image(1).pixels[..], PIXEL);
    }

    #[test]
    fn s_and_o_select_a_range_of_the_object() {
        let mut term = Term::allowing();
        let object = ShmObject::create(unique_name("/"), &[9, 9, 1, 2, 3, 4, 8]);
        assert_ok(
            &term.send("a=t,i=1,t=s,f=32,s=1,v=1,O=2,S=4", object.name.as_bytes()),
            "i=1",
        );
        assert_eq!(&term.image(1).pixels[..], [1, 2, 3, 4]);
    }

    #[test]
    fn an_object_longer_than_the_pixel_data_is_read_only_that_far() {
        let mut term = Term::allowing();
        let object = ShmObject::create(unique_name("/"), &[1, 2, 3, 4, 5]);
        assert_ok(
            &term.send("a=t,i=1,t=s,f=32,s=1,v=1", object.name.as_bytes()),
            "i=1",
        );
        assert_eq!(&term.image(1).pixels[..], [1, 2, 3, 4]);
        assert!(!object.exists());
    }

    #[test]
    fn s_past_the_pixel_data_is_clamped_to_it() {
        let mut term = Term::allowing();
        let object = ShmObject::create(unique_name("/"), &[1, 2, 3, 4, 5, 6]);
        assert_ok(
            &term.send("a=t,i=1,t=s,f=32,s=1,v=1,S=6", object.name.as_bytes()),
            "i=1",
        );
        assert_eq!(&term.image(1).pixels[..], [1, 2, 3, 4]);
    }

    #[test]
    fn s_zero_reads_the_whole_object_as_for_files() {
        let mut term = Term::allowing();
        let object = ShmObject::create(unique_name("/"), &px(&[RED, BLUE]));
        assert_ok(
            &term.send("a=t,i=1,t=s,f=32,s=2,v=1,S=0", object.name.as_bytes()),
            "i=1",
        );
        assert_eq!(&term.image(1).pixels[..], px(&[RED, BLUE]));
    }

    #[test]
    fn a_range_past_the_end_of_the_object_fails_uniformly() {
        let mut term = Term::allowing();
        let object = ShmObject::create(unique_name("/"), &[1, 2, 3, 4]);
        // Start two bytes before the reported end, so the four-byte range runs
        // past it on every platform (the end is page-rounded on macOS).
        let offset = object.reported_len() - 2;
        assert_host_failure(
            &term.send(
                &format!("a=t,i=1,t=s,f=32,s=1,v=1,O={offset},S=4"),
                object.name.as_bytes(),
            ),
            "i=1",
        );
    }

    #[test]
    fn a_query_reads_and_unlinks_the_object_too() {
        let mut term = Term::allowing();
        let object = ShmObject::create(unique_name("/"), &PIXEL);
        assert_ok(
            &term.send("a=q,i=1,t=s,f=32,s=1,v=1", object.name.as_bytes()),
            "i=1",
        );
        assert!(!object.exists());
        assert_eq!(term.image_count(), 0);
    }

    #[test]
    fn a_missing_object_fails_uniformly() {
        let mut term = Term::allowing();
        let name = unique_name("/");
        assert_host_failure(
            &term.send("a=t,i=1,t=s,f=32,s=1,v=1", name.as_bytes()),
            "i=1",
        );
    }

    #[test]
    fn unsafe_object_names_fail_uniformly() {
        let names: [&[u8]; 4] = [b"/a/../b", b"..", b"../x", b"/with\0nul"];
        for name in names {
            let mut term = Term::allowing();
            assert_host_failure(&term.send("a=t,i=1,t=s,f=32,s=1,v=1", name), "i=1");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_name_of_the_longest_length_is_accepted_and_one_more_is_not() {
        let mut at_limit = unique_name("/");
        while at_limit.len() < 256 {
            at_limit.push('z');
        }
        assert_eq!(at_limit.len(), 256, "a slash and 255 bytes");
        let object = ShmObject::create(at_limit, &PIXEL);
        let mut term = Term::allowing();
        assert_ok(
            &term.send("a=t,i=1,t=s,f=32,s=1,v=1", object.name.as_bytes()),
            "i=1",
        );

        let too_long = format!("/{}", "z".repeat(256));
        assert_host_failure(
            &term.send("a=t,i=2,t=s,f=32,s=1,v=1", too_long.as_bytes()),
            "i=2",
        );
    }

    #[test]
    fn a_refusing_host_leaves_the_object_alone() {
        let mut term = Term::refusing();
        let object = ShmObject::create(unique_name("/"), &PIXEL);
        assert_host_failure(
            &term.send("a=t,i=1,t=s,f=32,s=1,v=1", object.name.as_bytes()),
            "i=1",
        );
        assert!(object.exists(), "a refused read must not unlink");
    }
}

// ---------------------------------------------------------------------------
// Feature queries (`a=q` with `e=`)
// ---------------------------------------------------------------------------

mod feature_query {
    use super::*;

    /// The key set of a feature-query reply, which must be `OK`.
    #[track_caller]
    fn keys_of(bytes: &[u8]) -> BTreeMap<String, String> {
        let reply = only_reply(bytes);
        assert_eq!(reply.status, "OK", "a feature query only ever answers OK");
        reply
            .keys
            .split(',')
            .map(|item| {
                let (key, value) = item
                    .split_once('=')
                    .unwrap_or_else(|| panic!("`{item}` is not key=value"));
                (key.to_owned(), value.to_owned())
            })
            .collect()
    }

    /// `bytes` reports exactly `expected` keys, in any order.
    #[track_caller]
    fn assert_features(bytes: &[u8], expected: &[(&str, &str)]) {
        let want: BTreeMap<String, String> = expected
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        assert_eq!(keys_of(bytes), want, "reply was {bytes:?}");
    }

    #[test]
    fn the_spec_example_for_placeholders_and_the_cursor_policy() {
        let mut term = Term::refusing();
        assert_eq!(term.command("a=q,i=31,e=T,U=1,C=1"), ok("i=31,e=T,C=1,U=1"));
    }

    #[test]
    fn a_frame_query_reports_the_frame_number() {
        let mut term = Term::refusing();
        assert_features(
            &term.command("a=q,i=31,e=f,r=1"),
            &[("i", "31"), ("e", "f"), ("r", "1")],
        );
        assert_features(
            &term.command("a=q,i=31,e=f,r=1,X=1"),
            &[("i", "31"), ("e", "f"), ("r", "1"), ("X", "1")],
        );
    }

    #[test]
    fn keys_with_default_values_and_the_bookkeeping_keys_are_not_reported() {
        let mut term = Term::refusing();
        assert_features(
            &term.command("a=q,i=31,e=T,f=32,t=d,x=0,C=0,U=0,N=0,m=1,q=0"),
            &[("i", "31"), ("e", "T")],
        );
    }

    #[test]
    fn an_unknown_action_letter_is_answered_without_e_or_any_other_key() {
        let mut term = Term::refusing();
        assert_features(&term.command("a=q,i=31,e=z,s=1,U=1"), &[("i", "31")]);
    }

    #[test]
    fn a_target_that_is_not_a_letter_drops_the_command() {
        let mut term = Term::refusing();
        assert_silent(&term.command("a=q,i=31,e=1"));
        assert_silent(&term.command("a=q,i=31,e=%"));
    }

    #[test]
    fn a_feature_query_needs_an_image_id() {
        let mut term = Term::refusing();
        assert_silent(&term.command("a=q,I=7,e=T"));
        assert_silent(&term.command("a=q,e=T"));
        assert_silent(&term.command("a=q,i=0,e=T"));
    }

    #[test]
    fn an_id_and_a_number_together_is_einval_not_a_feature_reply() {
        let mut term = Term::refusing();
        assert_error(&term.command("a=q,i=31,I=7,e=T"), "i=31,I=7", "EINVAL");
        assert_silent(&term.command("a=q,i=31,I=7,e=T,q=2"));
    }

    #[test]
    fn quiet_suppresses_a_feature_reply() {
        let mut term = Term::refusing();
        assert_silent(&term.command("a=q,i=31,e=T,q=1"));
        assert_silent(&term.command("a=q,i=31,e=T,q=2"));
        assert_features(&term.command("a=q,i=31,e=T"), &[("i", "31"), ("e", "T")]);
    }

    #[test]
    fn the_payload_and_m_are_ignored_and_nothing_is_stored() {
        let mut term = Term::refusing();
        for payload in [&px(&[RED])[..], b"not an image"] {
            let reply = term.send("a=q,i=31,e=T,s=1,v=1,m=1", payload);
            assert_features(&reply, &[("i", "31"), ("e", "T"), ("s", "1"), ("v", "1")]);
        }
        assert_eq!(term.image_count(), 0);
        assert!(!term.has_cells());
        // `m=1` did not start a transfer: the next command is not a chunk.
        assert_ok(&term.send("a=t,i=6,f=32,s=1,v=1", &PIXEL), "i=6");
    }

    #[test]
    fn a_feature_query_never_replaces_an_existing_image() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=T,i=31,f=32,s=1,v=1", &PIXEL), "i=31");
        assert_features(&term.command("a=q,i=31,e=t"), &[("i", "31"), ("e", "t")]);
        assert_eq!(&term.image(31).pixels[..], PIXEL);
        assert!(term.has_cells());
    }

    #[test]
    fn a_feature_query_in_the_middle_of_a_chunked_transfer_leaves_it_intact() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=5,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_features(
            &term.command("a=q,i=31,e=T,U=1,m=1"),
            &[("i", "31"), ("e", "T"), ("U", "1")],
        );
        assert!(term.image_count() == 0, "nothing is stored before the end");
        assert_ok(&term.send("m=0", &[4]), "i=5");
        assert_eq!(&term.image(5).pixels[..], [1, 2, 3, 4]);
    }

    #[test]
    fn e_on_any_other_action_is_ignored() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=7,e=T,f=32,s=1,v=1", &PIXEL), "i=7");
        assert_ok(&term.send("a=t,i=8,e=z,f=32,s=1,v=1", &PIXEL), "i=8");
        assert_ok(&term.command("a=p,i=7,e=T"), "i=7");
        assert_eq!(term.image_count(), 2);
    }

    #[test]
    fn host_media_are_reported_only_while_the_host_allows_them() {
        for target in ["t", "T", "q", "f"] {
            for medium in ["f", "t", "s"] {
                let control = format!("a=q,i=31,e={target},t={medium}");
                assert_features(
                    &Term::refusing().command(&control),
                    &[("i", "31"), ("e", target)],
                );
                assert_features(
                    &Term::allowing().command(&control),
                    &[("i", "31"), ("e", target), ("t", medium)],
                );
            }
        }
    }

    #[test]
    fn the_direct_medium_is_never_reported() {
        assert_features(
            &Term::allowing().command("a=q,i=31,e=t,t=d"),
            &[("i", "31"), ("e", "t")],
        );
    }

    #[test]
    fn a_transmit_query_reports_the_data_keys() {
        for target in ["t", "q"] {
            let control =
                format!("a=q,i=31,e={target},f=100,o=z,s=2,v=3,S=4,O=5,N=1,x=9,c=2,U=1,z=4");
            assert_features(
                &Term::refusing().command(&control),
                &[
                    ("i", "31"),
                    ("e", target),
                    ("f", "100"),
                    ("o", "z"),
                    ("s", "2"),
                    ("v", "3"),
                    ("S", "4"),
                    ("O", "5"),
                    ("N", "1"),
                ],
            );
        }
    }

    #[test]
    fn indexed_formats_are_reported_for_loads_and_not_for_frames() {
        let mut term = Term::refusing();
        assert_features(
            &term.command("a=q,i=31,e=t,f=8"),
            &[("i", "31"), ("e", "t"), ("f", "8")],
        );
        assert_features(
            &term.command("a=q,i=31,e=T,f=16"),
            &[("i", "31"), ("e", "T"), ("f", "16")],
        );
        assert_features(
            &term.command("a=q,i=31,e=f,f=8"),
            &[("i", "31"), ("e", "f")],
        );
        assert_features(
            &term.command("a=q,i=31,e=f,f=24"),
            &[("i", "31"), ("e", "f"), ("f", "24")],
        );
    }

    #[test]
    fn placement_queries_report_the_placement_keys_and_z() {
        let keys = "x=1,y=2,w=3,h=4,X=5,Y=6,C=1,p=7,c=8,r=9,U=1,P=10,Q=11,H=-1,V=-2,z=-5,N=1";
        let expected_placement = [
            ("x", "1"),
            ("y", "2"),
            ("w", "3"),
            ("h", "4"),
            ("X", "5"),
            ("Y", "6"),
            ("C", "1"),
            ("p", "7"),
            ("c", "8"),
            ("r", "9"),
            ("U", "1"),
            ("P", "10"),
            ("Q", "11"),
            ("H", "-1"),
            ("V", "-2"),
            ("z", "-5"),
        ];
        let mut put = vec![("i", "31"), ("e", "p")];
        put.extend_from_slice(&expected_placement);
        assert_features(
            &Term::refusing().command(&format!("a=q,i=31,e=p,{keys}")),
            &put,
        );

        let mut display = vec![("i", "31"), ("e", "T"), ("N", "1")];
        display.extend_from_slice(&expected_placement);
        assert_features(
            &Term::refusing().command(&format!("a=q,i=31,e=T,{keys}")),
            &display,
        );
    }

    #[test]
    fn a_placement_query_reports_z_in_every_layer_and_not_a_zero() {
        let mut term = Term::refusing();
        for target in ["p", "T"] {
            // Below backgrounds, below text, above text, and the 32-bit extremes.
            for z in [
                "-2147483648",
                "-1073741825",
                "-1073741824",
                "-1",
                "1",
                "2147483647",
            ] {
                assert_features(
                    &term.command(&format!("a=q,i=31,e={target},z={z}")),
                    &[("i", "31"), ("e", target), ("z", z)],
                );
            }
            assert_features(
                &term.command(&format!("a=q,i=31,e={target},z=0")),
                &[("i", "31"), ("e", target)],
            );
        }
    }

    #[test]
    fn a_frame_query_reports_the_frame_keys_with_z_signed() {
        assert_features(
            &Term::refusing()
                .command("a=q,i=31,e=f,x=1,y=2,c=3,r=4,z=-1,X=1,Y=5,N=1,s=2,v=1,S=3,O=4,o=z"),
            &[
                ("i", "31"),
                ("e", "f"),
                ("x", "1"),
                ("y", "2"),
                ("c", "3"),
                ("r", "4"),
                ("z", "-1"),
                ("X", "1"),
                ("Y", "5"),
                ("N", "1"),
                ("s", "2"),
                ("v", "1"),
                ("S", "3"),
                ("O", "4"),
                ("o", "z"),
            ],
        );
    }

    #[test]
    fn an_animation_control_query_reports_its_keys() {
        assert_features(
            &Term::refusing().command("a=q,i=31,e=a,s=3,r=2,z=-1,c=4,v=2,x=1,N=1"),
            &[
                ("i", "31"),
                ("e", "a"),
                ("s", "3"),
                ("r", "2"),
                ("z", "-1"),
                ("c", "4"),
                ("v", "2"),
            ],
        );
    }

    #[test]
    fn a_composition_query_reports_its_keys() {
        assert_features(
            &Term::refusing().command("a=q,i=31,e=c,r=1,c=2,x=3,y=4,w=5,h=6,X=7,Y=8,C=1,z=9"),
            &[
                ("i", "31"),
                ("e", "c"),
                ("r", "1"),
                ("c", "2"),
                ("x", "3"),
                ("y", "4"),
                ("w", "5"),
                ("h", "6"),
                ("X", "7"),
                ("Y", "8"),
                ("C", "1"),
            ],
        );
    }

    #[test]
    fn a_delete_query_reports_the_target_and_its_case() {
        assert_features(
            &Term::refusing().command("a=q,i=31,e=d,d=I,x=1,y=2,z=3"),
            &[
                ("i", "31"),
                ("e", "d"),
                ("d", "I"),
                ("x", "1"),
                ("y", "2"),
                ("z", "3"),
            ],
        );
        assert_features(
            &Term::refusing().command("a=q,i=31,e=d,d=f"),
            &[("i", "31"), ("e", "d"), ("d", "f")],
        );
    }
}

// ---------------------------------------------------------------------------
// Animation: frames, control, composition
// ---------------------------------------------------------------------------

mod animation {
    use super::*;

    /// Image 1 with frames 2 (`[GREEN, GREEN]`) and 3 (`[BLUE, BLUE]`).
    fn term_with_three_frames() -> Term {
        let mut term = term_with_frame();
        assert_ok(&add_frame(&mut term, "", &[BLUE, BLUE]), "i=1,r=3");
        term
    }

    // -- a=f ----------------------------------------------------------------

    #[test]
    fn a_new_frame_is_appended_and_acknowledged_with_its_number() {
        let mut term = term_with_image();
        assert_ok(&add_frame(&mut term, "", &[GREEN, GREEN]), "i=1,r=2");
        assert_ok(&add_frame(&mut term, "", &[WHITE, WHITE]), "i=1,r=3");
        assert_eq!(term.image(1).frames.len(), 2);
        assert_eq!(term.frame(1, 2), px(&[GREEN, GREEN]));
        assert_eq!(term.frame(1, 3), px(&[WHITE, WHITE]));
        assert_eq!(term.frame(1, 1), px(&[RED, BLUE]), "the root is untouched");
    }

    #[test]
    fn a_new_frame_has_a_forty_millisecond_gap_and_the_root_has_none() {
        let term = term_with_frame();
        let image = term.image(1);
        assert_eq!(image.root_gap_ms, 0);
        assert_eq!(image.frames[0].gap_ms, 40);
    }

    #[test]
    fn z_sets_the_gap_of_a_new_frame() {
        let mut term = term_with_image();
        assert_ok(&add_frame(&mut term, "z=100", &[RED, RED]), "i=1,r=2");
        assert_ok(&add_frame(&mut term, "z=-1", &[RED, RED]), "i=1,r=3");
        assert_ok(&add_frame(&mut term, "z=0", &[RED, RED]), "i=1,r=4");
        let gaps: Vec<u32> = term.image(1).frames.iter().map(|f| f.gap_ms).collect();
        assert_eq!(gaps, [100, 0, 40], "negative is gapless, zero is ignored");
    }

    #[test]
    fn a_rectangle_is_composed_onto_a_transparent_black_canvas() {
        let mut term = term_with_image();
        let reply = term.send("a=f,i=1,f=32,s=1,v=1,x=1", &GREEN);
        assert_ok(&reply, "i=1,r=2");
        assert_eq!(term.frame(1, 2), px(&[[0, 0, 0, 0], GREEN]));
    }

    #[test]
    fn c_names_the_frame_whose_pixels_are_the_base() {
        let mut term = term_with_image();
        assert_ok(
            &term.send("a=f,i=1,f=32,s=1,v=1,x=1,c=1", &GREEN),
            "i=1,r=2",
        );
        assert_eq!(term.frame(1, 2), px(&[RED, GREEN]));
    }

    #[test]
    fn y_is_the_background_colour_of_the_canvas() {
        let mut term = term_with_image();
        let control = format!("a=f,i=1,f=32,s=1,v=1,x=1,Y={OPAQUE_RED_RGBA}");
        assert_ok(&term.send(&control, &GREEN), "i=1,r=2");
        assert_eq!(term.frame(1, 2), px(&[RED, GREEN]));
    }

    #[test]
    fn blending_is_the_default_and_x_one_overwrites() {
        let mut term = term_with_image();
        assert_ok(
            &term.send("a=f,i=1,f=32,s=1,v=1,c=1", &CLEAR_BLUE),
            "i=1,r=2",
        );
        assert_eq!(
            term.frame(1, 2),
            px(&[RED, BLUE]),
            "a clear pixel blends away"
        );

        assert_ok(
            &term.send("a=f,i=1,f=32,s=1,v=1,c=1,X=1", &CLEAR_BLUE),
            "i=1,r=3",
        );
        assert_eq!(term.frame(1, 3), px(&[CLEAR_BLUE, BLUE]));
    }

    #[test]
    fn r_edits_an_existing_frame_using_that_frame_as_the_canvas() {
        let mut term = term_with_frame();
        assert_ok(
            &term.send("a=f,i=1,f=32,s=1,v=1,x=1,r=2", &WHITE),
            "i=1,r=2",
        );
        assert_eq!(term.image(1).frames.len(), 1, "no frame was added");
        assert_eq!(term.frame(1, 2), px(&[GREEN, WHITE]));
    }

    #[test]
    fn an_edit_ignores_c_and_y() {
        let mut term = term_with_frame();
        let control = format!("a=f,i=1,f=32,s=1,v=1,r=2,c=1,Y={OPAQUE_RED_RGBA}");
        assert_ok(&term.send(&control, &BLUE), "i=1,r=2");
        // The canvas is frame 2 itself: neither the root (`c=1`, blue second
        // pixel) nor the background colour (red) shows through.
        assert_eq!(term.frame(1, 2), px(&[BLUE, GREEN]));
    }

    #[test]
    fn r_one_edits_the_root_frame() {
        let mut term = term_with_image();
        assert_ok(
            &term.send("a=f,i=1,f=32,s=1,v=1,x=1,r=1", &WHITE),
            "i=1,r=1",
        );
        assert_eq!(term.frame(1, 1), px(&[RED, WHITE]));
        assert!(term.image(1).frames.is_empty());
    }

    #[test]
    fn r_past_the_last_frame_appends_a_frame_instead() {
        let mut term = term_with_image();
        assert_ok(&add_frame(&mut term, "r=9", &[GREEN, GREEN]), "i=1,r=2");
        assert_eq!(term.image(1).frames.len(), 1);
        assert_eq!(term.frame(1, 2), px(&[GREEN, GREEN]));
    }

    #[test]
    fn an_edit_sets_the_gap_with_z_and_z_zero_leaves_it() {
        let mut term = term_with_frame();
        assert_ok(
            &add_frame(&mut term, "r=2,z=250", &[GREEN, GREEN]),
            "i=1,r=2",
        );
        assert_eq!(term.image(1).frames[0].gap_ms, 250);
        assert_ok(&add_frame(&mut term, "r=2,z=0", &[GREEN, GREEN]), "i=1,r=2");
        assert_eq!(term.image(1).frames[0].gap_ms, 250);
        assert_ok(
            &add_frame(&mut term, "r=2,z=-3", &[GREEN, GREEN]),
            "i=1,r=2",
        );
        assert_eq!(term.image(1).frames[0].gap_ms, 0);
    }

    #[test]
    fn a_frame_can_be_addressed_by_image_number() {
        let mut term = Term::refusing();
        assert_ok(
            &term.send("a=t,I=13,f=32,s=2,v=1", &px(&[RED, BLUE])),
            "i=1,I=13",
        );
        assert_ok(
            &term.send("a=f,I=13,f=32,s=2,v=1", &px(&[GREEN, GREEN])),
            "i=1,I=13,r=2",
        );
        assert_eq!(term.image(1).frames.len(), 1);
    }

    #[test]
    fn a_frame_command_with_neither_id_is_never_answered() {
        let mut term = term_with_image();
        assert_silent(&term.send("a=f,f=32,s=2,v=1", &px(&[GREEN, GREEN])));
        assert_silent(&term.send("a=f,f=32,s=2,v=1", &px(&[GREEN])));
        assert!(term.image(1).frames.is_empty());
    }

    #[test]
    fn frame_failures_use_the_matrix_codes_and_store_nothing() {
        let two = px(&[GREEN, GREEN]);
        let cases: [(&str, &str, Vec<u8>, &str, &str); 6] = [
            (
                "unknown image",
                "a=f,i=9,f=32,s=2,v=1",
                two.clone(),
                "i=9",
                "ENOENT",
            ),
            (
                "unknown number",
                "a=f,I=9,f=32,s=2,v=1",
                two.clone(),
                "I=9",
                "ENOENT",
            ),
            (
                "missing base frame",
                "a=f,i=1,f=32,s=2,v=1,c=5",
                two,
                "i=1",
                "ENOENT",
            ),
            (
                "rectangle outside the image",
                "a=f,i=1,f=32,s=1,v=1,x=2",
                px(&[GREEN]),
                "i=1",
                "EINVAL",
            ),
            (
                "short data",
                "a=f,i=1,f=32,s=2,v=1",
                px(&[GREEN]),
                "i=1",
                "ENODATA",
            ),
            (
                "no payload",
                "a=f,i=1,f=32,s=2,v=1",
                Vec::new(),
                "i=1",
                "ENODATA",
            ),
        ];
        for (name, control, payload, keys, code) in cases {
            let mut term = term_with_image();
            assert_error(&term.send(control, &payload), keys, code);
            assert!(term.image(1).frames.is_empty(), "{name} must add no frame");
        }
    }

    #[test]
    fn a_chunked_frame_continues_when_the_chunks_repeat_a_f() {
        let mut term = term_with_image();
        let data = px(&[GREEN, GREEN]);
        assert_silent(&term.send("a=f,i=1,f=32,s=2,v=1,m=1", &data[..6]));
        assert_ok(&term.send("a=f,m=0", &data[6..]), "i=1,r=2");
        assert_eq!(
            term.image(1).frames.len(),
            1,
            "the transfer was not restarted"
        );
        assert_eq!(term.frame(1, 2), data);
    }

    #[test]
    fn a_chunked_frame_also_continues_with_bare_chunks() {
        let mut term = term_with_image();
        let data = px(&[GREEN, WHITE]);
        assert_silent(&term.send("a=f,i=1,f=32,s=2,v=1,m=1", &data[..3]));
        assert_silent(&term.send("a=f,m=1", &data[3..6]));
        assert_ok(&term.send("m=0", &data[6..]), "i=1,r=2");
        assert_eq!(term.frame(1, 2), data);
    }

    #[test]
    fn a_chunked_frame_follows_the_chunk_quiet_rule() {
        let mut term = term_with_image();
        let data = px(&[GREEN, GREEN]);
        term.send("a=f,i=1,f=32,s=2,v=1,m=1,q=1", &data[..6]);
        assert_silent(&term.send("a=f,m=0", &data[6..]));
        assert_eq!(term.image(1).frames.len(), 1, "quiet still does the work");
    }

    #[test]
    fn the_frame_pool_refuses_growth_with_enospc_and_evicts_nothing() {
        let mut term = term_with_image();
        assert_ok(&term.send("a=t,i=2,f=32,s=1,v=1", &PIXEL), "i=2");
        // One 2x1 RGBA frame is 8 bytes.
        term.set_frame_pool_cap(8);
        assert_ok(&add_frame(&mut term, "", &[GREEN, GREEN]), "i=1,r=2");
        assert_error(&add_frame(&mut term, "", &[WHITE, WHITE]), "i=1", "ENOSPC");
        assert_silent(&add_frame(&mut term, "q=2", &[WHITE, WHITE]));
        assert_eq!(term.image(1).frames.len(), 1);
        assert_eq!(term.image_count(), 2, "no other image was evicted");
        assert_eq!(&term.image(2).pixels[..], PIXEL);
    }

    #[test]
    fn an_edit_that_does_not_grow_the_pool_is_admitted_even_over_budget() {
        let mut term = term_with_frame();
        term.set_frame_pool_cap(0);
        assert_ok(&add_frame(&mut term, "r=2", &[WHITE, WHITE]), "i=1,r=2");
        assert_eq!(term.frame(1, 2), px(&[WHITE, WHITE]));
    }

    // -- a=a ----------------------------------------------------------------

    #[test]
    fn animation_control_is_never_acknowledged_when_it_succeeds() {
        let mut term = term_with_three_frames();
        assert_silent(&term.command("a=a,i=1,s=3,v=2,c=2,r=2,z=20"));
        assert_silent(&term.command("a=a,i=1,s=1,q=0"));
    }

    #[test]
    fn s_selects_the_run_mode() {
        let mut term = term_with_frame();
        assert_eq!(term.image(1).animation.run_mode, AnimationRunMode::Stopped);
        term.command("a=a,i=1,s=3");
        assert_eq!(term.image(1).animation.run_mode, AnimationRunMode::Running);
        term.command("a=a,i=1,s=2");
        assert_eq!(
            term.image(1).animation.run_mode,
            AnimationRunMode::RunLoading
        );
        term.command("a=a,i=1,s=1");
        assert_eq!(term.image(1).animation.run_mode, AnimationRunMode::Stopped);
    }

    #[test]
    fn v_sets_the_loop_count_and_zero_is_ignored() {
        let mut term = term_with_frame();
        assert_eq!(term.image(1).animation.loop_count, 1);
        term.command("a=a,i=1,v=3");
        assert_eq!(term.image(1).animation.loop_count, 3);
        term.command("a=a,i=1,v=0");
        assert_eq!(term.image(1).animation.loop_count, 3);
        term.command("a=a,i=1,v=1");
        assert_eq!(term.image(1).animation.loop_count, 1);
    }

    #[test]
    fn c_requests_a_one_shot_seek_to_an_existing_frame() {
        let mut term = term_with_three_frames();
        term.command("a=a,i=1,c=2");
        let first = term.image(1).animation.seek;
        assert_eq!((first.generation, first.frame), (1, 2));

        term.command("a=a,i=1,c=3");
        let second = term.image(1).animation.seek;
        assert_eq!((second.generation, second.frame), (2, 3));

        term.command("a=a,i=1,c=9");
        term.command("a=a,i=1,c=0");
        assert_eq!(
            term.image(1).animation.seek,
            second,
            "bad frames are ignored"
        );
    }

    #[test]
    fn a_bad_frame_or_run_value_is_ignored_without_a_reply() {
        let mut term = term_with_frame();
        assert_silent(&term.command("a=a,i=1,c=99,s=9,v=0"));
        let animation = term.image(1).animation;
        assert_eq!(animation.seek.generation, 0);
        assert_eq!(animation.run_mode, AnimationRunMode::Stopped);
        assert_eq!(animation.loop_count, 1);
    }

    #[test]
    fn any_non_zero_s_restarts_the_loop_count() {
        let mut term = term_with_frame();
        assert_eq!(term.image(1).animation.loop_reset_generation, 0);
        term.command("a=a,i=1,s=1");
        assert_eq!(term.image(1).animation.loop_reset_generation, 1);
        term.command("a=a,i=1,s=3");
        assert_eq!(term.image(1).animation.loop_reset_generation, 2);
        term.command("a=a,i=1,v=5");
        term.command("a=a,i=1,s=0");
        term.command("a=a,i=1,c=2");
        assert_eq!(term.image(1).animation.loop_reset_generation, 2);
    }

    #[test]
    fn stopping_does_not_move_the_current_frame() {
        let mut term = term_with_frame();
        term.command("a=a,i=1,s=1");
        assert_eq!(term.image(1).animation.seek.generation, 0);
    }

    #[test]
    fn r_and_z_set_the_gap_of_that_frame() {
        let mut term = term_with_frame();
        term.command("a=a,i=1,r=2,z=48");
        assert_eq!(term.image(1).frames[0].gap_ms, 48);
        term.command("a=a,i=1,r=2,z=0");
        assert_eq!(term.image(1).frames[0].gap_ms, 48, "zero is ignored");
        term.command("a=a,i=1,r=1,z=30");
        assert_eq!(term.image(1).root_gap_ms, 30, "the root's gap is set here");
        term.command("a=a,i=1,r=2,z=-5");
        assert_eq!(term.image(1).frames[0].gap_ms, 0, "negative is gapless");
    }

    #[test]
    fn one_command_applies_the_gap_the_seek_the_run_mode_and_the_loops() {
        let mut term = term_with_three_frames();
        assert_silent(&term.command("a=a,i=1,r=3,z=70,c=2,s=3,v=4"));
        let image = term.image(1);
        assert_eq!(image.frames[1].gap_ms, 70);
        assert_eq!(image.animation.seek.frame, 2);
        assert_eq!(image.animation.seek.generation, 1);
        assert_eq!(image.animation.run_mode, AnimationRunMode::Running);
        assert_eq!(image.animation.loop_count, 4);
        assert_eq!(image.animation.loop_reset_generation, 1);
    }

    #[test]
    fn control_by_number_resolves_the_newest_image_with_that_number() {
        let mut term = Term::refusing();
        for _ in 0..2 {
            assert_eq!(
                only_reply(&term.send("a=t,I=1,f=32,s=1,v=1", &PIXEL)).status,
                "OK"
            );
        }
        assert_silent(&term.command("a=a,I=1,s=3"));
        assert_eq!(term.image(2).animation.run_mode, AnimationRunMode::Running);
        assert_eq!(term.image(1).animation.run_mode, AnimationRunMode::Stopped);
    }

    #[test]
    fn controlling_a_missing_image_is_enoent_echoing_the_frame() {
        let mut term = Term::refusing();
        assert_error(&term.command("a=a,i=9,r=2,s=3"), "i=9,r=2", "ENOENT");
        assert_error(&term.command("a=a,i=9"), "i=9", "ENOENT");
        assert_error(&term.command("a=a,I=9,r=2"), "I=9,r=2", "ENOENT");
        assert_silent(&term.command("a=a,r=2,s=3"));
        assert_silent(&term.command("a=a,i=9,r=2,s=3,q=2"));
    }

    #[test]
    fn controlling_an_animation_leaves_every_frame_alone() {
        let mut term = term_with_three_frames();
        let before: Vec<Vec<u8>> = (1..=3).map(|n| term.frame(1, n)).collect();
        term.command("a=a,i=1,r=2,z=9,c=3,s=3,v=2");
        let after: Vec<Vec<u8>> = (1..=3).map(|n| term.frame(1, n)).collect();
        assert_eq!(before, after);
    }

    // -- a=c ----------------------------------------------------------------

    #[test]
    fn a_rectangle_is_composed_from_one_frame_onto_another() {
        let mut term = term_with_frame();
        let reply = term.command("a=c,i=1,r=1,c=2,w=1,h=1,X=0,Y=0,x=1,y=0");
        assert_ok(&reply, "i=1");
        assert_eq!(term.frame(1, 2), px(&[GREEN, RED]));
        assert_eq!(
            term.frame(1, 1),
            px(&[RED, BLUE]),
            "the source is unchanged"
        );
    }

    #[test]
    fn the_source_offset_is_x_and_y_in_capitals() {
        let mut term = term_with_frame();
        assert_ok(&term.command("a=c,i=1,r=1,c=2,w=1,h=1,X=1,x=0"), "i=1");
        assert_eq!(term.frame(1, 2), px(&[BLUE, GREEN]));
    }

    #[test]
    fn the_whole_frame_is_composed_when_no_size_is_given() {
        let mut term = term_with_frame();
        assert_ok(&term.command("a=c,i=1,r=1,c=2"), "i=1");
        assert_eq!(term.frame(1, 2), px(&[RED, BLUE]));
    }

    #[test]
    fn composition_blends_by_default_and_c_one_overwrites() {
        let mut term = term_with_frame();
        assert_ok(
            &term.send("a=f,i=1,f=32,s=2,v=1,X=1", &px(&[CLEAR_BLUE, CLEAR_BLUE])),
            "i=1,r=3",
        );
        assert_ok(&term.command("a=c,i=1,r=3,c=2,w=1,h=1"), "i=1");
        assert_eq!(term.frame(1, 2), px(&[GREEN, GREEN]), "blended away");
        assert_ok(&term.command("a=c,i=1,r=3,c=2,w=1,h=1,C=1"), "i=1");
        assert_eq!(term.frame(1, 2), px(&[CLEAR_BLUE, GREEN]), "overwritten");
    }

    #[test]
    fn a_composition_reply_echoes_the_number_given_and_never_the_source_frame() {
        let mut term = Term::refusing();
        assert_ok(
            &term.send("a=t,I=13,f=32,s=2,v=1", &px(&[RED, BLUE])),
            "i=1,I=13",
        );
        assert_ok(
            &term.send("a=f,I=13,f=32,s=2,v=1", &px(&[GREEN, GREEN])),
            "i=1,I=13,r=2",
        );
        assert_ok(&term.command("a=c,I=13,r=1,c=2,w=1,h=1,x=1"), "I=13");
    }

    #[test]
    fn composition_failures_use_the_matrix_codes() {
        let cases: [(&str, &str, &str, &str); 8] = [
            ("unknown image", "a=c,i=9,r=1,c=2", "i=9", "ENOENT"),
            ("unknown number", "a=c,I=9,r=1,c=2", "I=9", "ENOENT"),
            ("source frame zero", "a=c,i=1,r=0,c=2", "i=1", "ENOENT"),
            ("missing source frame", "a=c,i=1,r=9,c=2", "i=1", "ENOENT"),
            ("missing destination", "a=c,i=1,r=1,c=9", "i=1", "ENOENT"),
            (
                "overlapping rectangles in one frame",
                "a=c,i=1,r=2,c=2",
                "i=1",
                "EINVAL",
            ),
            (
                "destination rectangle outside the image",
                "a=c,i=1,r=1,c=2,w=2,x=1",
                "i=1",
                "EINVAL",
            ),
            (
                "source rectangle outside the image",
                "a=c,i=1,r=1,c=2,w=2,X=1",
                "i=1",
                "EINVAL",
            ),
        ];
        for (name, control, keys, code) in cases {
            let mut term = term_with_frame();
            let before = term.frame(1, 2);
            assert_error(&term.command(control), keys, code);
            assert_eq!(term.frame(1, 2), before, "{name} must change nothing");
        }
    }

    #[test]
    fn composition_within_one_frame_is_allowed_when_the_rectangles_are_apart() {
        let mut term = term_with_frame();
        assert_ok(&term.command("a=c,i=1,r=1,c=1,w=1,h=1,X=0,x=1"), "i=1");
        assert_eq!(term.frame(1, 1), px(&[RED, RED]));
    }

    #[test]
    fn a_composition_with_neither_id_is_never_answered() {
        let mut term = term_with_frame();
        assert_silent(&term.command("a=c,r=1,c=2"));
        assert_silent(&term.command("a=c,r=9,c=9"));
    }
}

// ---------------------------------------------------------------------------
// Deleting frames: d=f and d=F
// ---------------------------------------------------------------------------

mod delete_frames {
    use super::*;

    fn solid(colour: [u8; 4]) -> Vec<u8> {
        px(&[colour, colour])
    }

    /// Image 1 (2x1): root RED gap 10, then GREEN gap 20, BLUE gap 30 and
    /// WHITE gap 40.
    fn term_with_four_frames() -> Term {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,i=1,f=32,s=2,v=1", &solid(RED)), "i=1");
        for (frame, colour, gap) in [(2, GREEN, 20), (3, BLUE, 30), (4, WHITE, 40)] {
            let control = format!("a=f,i=1,f=32,s=2,v=1,z={gap}");
            assert_ok(
                &term.send(&control, &solid(colour)),
                &format!("i=1,r={frame}"),
            );
        }
        assert_silent(&term.command("a=a,i=1,r=1,z=10"));
        term
    }

    fn gaps(term: &Term) -> Vec<u32> {
        let image = term.image(1);
        std::iter::once(image.root_gap_ms)
            .chain(image.frames.iter().map(|frame| frame.gap_ms))
            .collect()
    }

    fn frames(term: &Term) -> Vec<Vec<u8>> {
        (1..=u32::try_from(term.image(1).frame_count()).or_panic("a few frames"))
            .map(|n| term.frame(1, n))
            .collect()
    }

    #[test]
    fn deleting_a_middle_frame_renumbers_the_later_ones() {
        let mut term = term_with_four_frames();
        assert_silent(&term.command("a=d,d=f,i=1,r=3"));
        assert_eq!(frames(&term), [solid(RED), solid(GREEN), solid(WHITE)]);
        assert_eq!(gaps(&term), [10, 20, 40]);
    }

    #[test]
    fn an_absent_or_zero_r_deletes_the_root_and_promotes_the_second_frame() {
        for control in ["a=d,d=f,i=1", "a=d,d=f,i=1,r=0", "a=d,d=f,i=1,r=1"] {
            let mut term = term_with_four_frames();
            assert_silent(&term.command(control));
            assert_eq!(
                frames(&term),
                [solid(GREEN), solid(BLUE), solid(WHITE)],
                "{control}"
            );
            assert_eq!(
                gaps(&term),
                [20, 30, 40],
                "the promoted frame keeps its gap"
            );
        }
    }

    #[test]
    fn r_past_the_last_frame_deletes_the_last_frame() {
        let mut term = term_with_four_frames();
        assert_silent(&term.command("a=d,d=f,i=1,r=9"));
        assert_eq!(frames(&term), [solid(RED), solid(GREEN), solid(BLUE)]);
    }

    #[test]
    fn the_uppercase_form_deletes_the_same_frame_while_frames_remain() {
        let mut term = term_with_four_frames();
        assert_silent(&term.command("a=d,d=F,i=1,r=2"));
        assert_eq!(frames(&term), [solid(RED), solid(BLUE), solid(WHITE)]);
        assert!(term.has_image(1));
    }

    #[test]
    fn a_frame_is_deleted_by_image_number_too() {
        let mut term = Term::refusing();
        assert_ok(&term.send("a=t,I=13,f=32,s=2,v=1", &solid(RED)), "i=1,I=13");
        assert_ok(
            &term.send("a=f,I=13,f=32,s=2,v=1", &solid(GREEN)),
            "i=1,I=13,r=2",
        );
        assert_silent(&term.command("a=d,d=f,I=13,r=2"));
        assert_eq!(term.image(1).frames.len(), 0);
    }

    #[test]
    fn nothing_happens_and_nothing_is_said_without_an_existing_image() {
        let mut term = term_with_four_frames();
        let before = frames(&term);
        assert_silent(&term.command("a=d,d=f,i=99,r=2"));
        assert_silent(&term.command("a=d,d=f,r=2"));
        assert_silent(&term.command("a=d,d=F,I=99,r=2"));
        assert_silent(&term.command("a=d,d=f,i=99,r=2,q=0"));
        assert_eq!(frames(&term), before);
    }

    #[test]
    fn deleting_a_frame_keeps_the_placements_and_the_animation_settings() {
        let mut term = term_with_four_frames();
        assert_ok(&term.command("a=p,i=1"), "i=1");
        assert_silent(&term.command("a=a,i=1,s=3,v=3"));
        assert_silent(&term.command("a=d,d=f,i=1,r=2"));
        assert!(term.has_cells(), "placements are untouched");
        let animation = term.image(1).animation;
        assert_eq!(animation.run_mode, AnimationRunMode::Running);
        assert_eq!(animation.loop_count, 3);
    }

    #[test]
    fn each_deletion_tells_the_playback_clock_which_frame_went() {
        let mut term = term_with_four_frames();
        term.command("a=d,d=f,i=1,r=3");
        let first = term.image(1).animation.deletion;
        assert_eq!((first.generation, first.frame), (1, 3));
        term.command("a=d,d=f,i=1,r=2");
        let second = term.image(1).animation.deletion;
        assert_eq!((second.generation, second.frame), (2, 2));
    }

    #[test]
    fn the_next_frame_is_numbered_after_the_frames_that_remain() {
        let mut term = term_with_four_frames();
        assert_silent(&term.command("a=d,d=f,i=1,r=3"));
        assert_ok(&add_frame(&mut term, "", &[RED, BLUE]), "i=1,r=4");
    }

    #[test]
    fn with_only_the_root_left_d_f_does_nothing() {
        let mut term = term_with_image();
        assert_ok(&term.command("a=p,i=1"), "i=1");
        assert_silent(&term.command("a=d,d=f,i=1"));
        assert_silent(&term.command("a=d,d=f,i=1,r=1"));
        assert!(term.has_image(1));
        assert!(term.has_cells());
        assert_eq!(term.frame(1, 1), px(&[RED, BLUE]));
    }

    #[test]
    fn with_only_the_root_left_d_capital_f_deletes_the_whole_image() {
        let mut term = term_with_image();
        assert_ok(&term.command("a=p,i=1"), "i=1");
        assert_silent(&term.command("a=d,d=F,i=1"));
        assert!(!term.has_image(1));
        assert!(!term.has_cells(), "its placements go with it");
    }

    #[test]
    fn deleting_down_to_the_root_and_then_once_more_with_the_lowercase_form_keeps_the_image() {
        let mut term = term_with_frame();
        assert_silent(&term.command("a=d,d=f,i=1,r=2"));
        assert_eq!(term.image(1).frames.len(), 0);
        assert_silent(&term.command("a=d,d=f,i=1"));
        assert!(term.has_image(1));
    }
}

// ---------------------------------------------------------------------------
// Framing and ordering of replies
// ---------------------------------------------------------------------------

mod framing_and_ordering {
    use super::*;

    /// `bytes` is the primary device attributes reply, `ESC [ ? ... c`.
    #[track_caller]
    fn assert_precedes_da1(bytes: &[u8], expected: &[u8]) {
        assert!(
            bytes.starts_with(expected),
            "the graphics reply must come first, got {bytes:?}"
        );
        let (_, rest) = bytes.split_at(expected.len());
        assert!(
            rest.starts_with(b"\x1b[?") && rest.ends_with(b"c"),
            "the DA1 reply must follow, got {rest:?}"
        );
    }

    /// The reply with `command` followed by a DA1 request in one read.
    fn with_da1(term: &mut Term, command: &[u8]) -> Vec<u8> {
        let mut input = command.to_vec();
        input.extend_from_slice(b"\x1b[c");
        term.feed(&input)
    }

    /// The body of an 8-bit reply: the C1 `APC` introducer, a body that starts
    /// with `G`, and the C1 `ST`, with no `ESC` anywhere.
    #[track_caller]
    fn eight_bit_body(bytes: &[u8]) -> String {
        assert_eq!(bytes.first(), Some(&0x9f), "starts with C1 APC: {bytes:?}");
        assert_eq!(bytes.last(), Some(&0x9c), "ends with C1 ST: {bytes:?}");
        assert!(!bytes.contains(&0x1b), "an 8-bit reply carries no ESC");
        let body = bytes.get(1..bytes.len() - 1).or_panic("a framed reply");
        String::from_utf8(body.to_vec()).or_panic("an ASCII body")
    }

    fn eight_bit_term() -> Term {
        let mut term = Term::allowing();
        term.state.handler.set_s8c1t_mode(S8c1t::EightBit);
        term
    }

    #[test]
    fn replies_are_seven_bit_by_default() {
        let mut term = Term::refusing();
        let reply = term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL);
        assert_eq!(reply, b"\x1b_Gi=1;OK\x1b\\");
    }

    #[test]
    fn an_eight_bit_terminal_frames_a_transmit_reply_with_c1_apc_and_st() {
        let mut term = eight_bit_term();
        let reply = term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL);
        assert_eq!(reply, b"\x9fGi=1;OK\x9c");
    }

    #[test]
    fn an_eight_bit_terminal_frames_error_replies_the_same_way() {
        let mut term = eight_bit_term();
        let short = eight_bit_body(&term.send("a=t,i=1,f=32,s=2,v=1", &PIXEL));
        let (keys, status) = short.split_once(';').or_panic("a status");
        assert_eq!(keys, "Gi=1");
        assert!(status.starts_with("ENODATA:"), "{status}");

        let missing = eight_bit_body(&term.command("a=p,i=9"));
        assert!(missing.starts_with("Gi=9;ENOENT:"), "{missing}");
    }

    #[test]
    fn an_eight_bit_terminal_frames_frame_query_and_host_failure_replies() {
        let mut term = eight_bit_term();
        assert_eq!(
            term.send("a=t,i=1,f=32,s=2,v=1", &px(&[RED, BLUE])),
            b"\x9fGi=1;OK\x9c"
        );
        assert_eq!(
            term.send("a=f,i=1,f=32,s=2,v=1", &px(&[GREEN, GREEN])),
            b"\x9fGi=1,r=2;OK\x9c"
        );
        assert_eq!(
            term.send("a=q,i=31,f=32,s=1,v=1", &PIXEL),
            b"\x9fGi=31;OK\x9c"
        );
        assert_eq!(
            term.command("a=q,i=31,e=T,C=1"),
            b"\x9fGi=31,e=T,C=1;OK\x9c"
        );

        let mut expected = vec![0x9f];
        expected.extend_from_slice(format!("Gi=2;{HOST_FAILURE}").as_bytes());
        expected.push(0x9c);
        assert_eq!(
            term.send("a=t,i=2,t=f,f=32,s=1,v=1", b"/nonexistent/path"),
            expected
        );
    }

    #[test]
    fn a_query_reply_precedes_a_following_da1_reply() {
        let mut term = Term::refusing();
        let bytes = with_da1(&mut term, &apc("a=q,i=31,s=1,v=1,t=d,f=24", &[0, 0, 0]));
        assert_precedes_da1(&bytes, &ok("i=31"));
    }

    #[test]
    fn the_spec_detection_sequence_gets_the_query_reply_before_the_da1_reply() {
        let mut term = Term::refusing();
        let mut input = apc_text("i=31,s=1,v=1,a=q,t=d,f=24", "AAAA");
        input.extend_from_slice(&apc("a=q,i=32,e=T,U=1", b""));
        input.extend_from_slice(&apc("a=q,i=33,e=f", b""));
        input.extend_from_slice(b"\x1b[c");
        let bytes = term.feed(&input);
        let mut expected = ok("i=31");
        expected.extend_from_slice(&ok("i=32,e=T,U=1"));
        expected.extend_from_slice(&ok("i=33,e=f"));
        assert_precedes_da1(&bytes, &expected);
    }

    #[test]
    fn a_failed_query_reply_precedes_a_following_da1_reply() {
        let mut term = Term::refusing();
        let bytes = with_da1(&mut term, &apc("a=q,i=1,t=f,f=32,s=1,v=1", b"/x"));
        assert_precedes_da1(&bytes, &framed(&format!("i=1;{HOST_FAILURE}")));
    }

    #[test]
    fn a_transmit_reply_precedes_a_following_da1_reply() {
        let mut term = Term::refusing();
        let bytes = with_da1(&mut term, &apc("a=t,i=1,f=32,s=1,v=1", &PIXEL));
        assert_precedes_da1(&bytes, &ok("i=1"));
    }

    #[test]
    fn the_reply_to_the_final_chunk_precedes_a_following_da1_reply() {
        let mut term = Term::refusing();
        assert_silent(&term.send("a=t,i=1,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        let bytes = with_da1(&mut term, &apc("m=0", &[4]));
        assert_precedes_da1(&bytes, &ok("i=1"));
    }

    #[test]
    fn replies_to_several_commands_in_one_read_keep_their_order() {
        let mut term = Term::refusing();
        let mut input = apc("a=t,i=1,f=32,s=1,v=1", &PIXEL);
        input.extend_from_slice(&apc("a=q,i=2,f=32,s=2,v=1", &PIXEL));
        input.extend_from_slice(&apc("a=p,i=1", b""));
        input.extend_from_slice(&apc("a=p,i=9", b""));
        let replies = parse_replies(&term.feed(&input));
        let keys: Vec<&str> = replies.iter().map(|reply| reply.keys.as_str()).collect();
        assert_eq!(keys, ["i=1", "i=2", "i=1", "i=9"]);
        assert_eq!(replies[0].status, "OK");
        assert!(replies[1].status.starts_with("ENODATA:"));
        assert_eq!(replies[2].status, "OK");
        assert!(replies[3].status.starts_with("ENOENT:"));
    }
}

/// Where the cursor goes after a placement: right by the rectangle's columns
/// and down by its rows (the specification's rule), wrapping to column 0 past
/// the last column, with room made first when the rows run past the bottom of
/// the scroll region or the screen. `C=1` and relative placements leave it.
mod cursor_after_placement {
    use super::*;

    /// A terminal `width` x `height` cells large.
    fn sized(width: usize, height: usize) -> Term {
        let mut term = Term::refusing();
        term.state.set_win_size(width, height, 8, 16);
        term
    }

    /// `ESC [ row ; col H` for 1-based coordinates.
    fn cup(row: usize, col: usize) -> Vec<u8> {
        format!("\x1b[{row};{col}H").into_bytes()
    }

    /// Fill the screen with one letter per row, so every row exists.
    fn fill(term: &mut Term, height: usize) {
        let text: Vec<String> = (0..height)
            .map(|row| char::from(b'A' + u8::try_from(row).unwrap_or(0)).to_string())
            .collect();
        term.feed(text.join("\r\n").as_bytes());
    }

    const fn row_count(term: &Term) -> usize {
        term.state.handler.buffer().rows().len()
    }

    /// The distinct rows that show an image, in order.
    fn image_rows(term: &Term) -> Vec<usize> {
        let mut rows: Vec<usize> = term.image_cells().iter().map(|&(row, _)| row).collect();
        rows.dedup();
        rows
    }

    #[test]
    fn the_cursor_moves_right_by_the_columns_and_down_by_the_rows() {
        let mut term = sized(20, 10);
        term.feed(&cup(3, 4));
        assert_eq!(term.cursor(), (3, 2));

        assert_ok(&term.send("a=T,i=1,c=3,r=2,f=32,s=1,v=1", &PIXEL), "i=1");

        assert_eq!(term.cursor(), (6, 4));
    }

    #[test]
    fn a_put_moves_the_cursor_by_the_same_rule() {
        let mut term = sized(20, 10);
        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL), "i=1");
        term.feed(&cup(3, 4));

        assert_ok(&term.command("a=p,i=1,c=2,r=3"), "i=1");

        assert_eq!(term.cursor(), (5, 5));
    }

    #[test]
    fn a_rectangle_past_the_last_column_wraps_to_column_zero_of_the_row_below_it() {
        let mut term = sized(20, 10);
        term.feed(&cup(3, 18));
        assert_eq!(term.cursor(), (17, 2));

        assert_ok(&term.send("a=T,i=1,c=3,r=2,f=32,s=1,v=1", &PIXEL), "i=1");

        assert_eq!(term.cursor(), (0, 4));
    }

    #[test]
    fn a_rectangle_ending_on_the_last_column_leaves_the_cursor_on_it() {
        let mut term = sized(20, 10);
        term.feed(&cup(3, 18));

        assert_ok(&term.send("a=T,i=1,c=2,r=2,f=32,s=1,v=1", &PIXEL), "i=1");

        assert_eq!(term.cursor(), (19, 4));
    }

    #[test]
    fn at_the_bottom_the_screen_scrolls_and_the_cursor_ends_on_the_last_row() {
        let mut term = sized(20, 5);
        term.feed(&cup(4, 1));

        // Rows 3..=6, the cursor row below them is 7: three past the bottom.
        assert_ok(&term.send("a=T,i=1,c=2,r=4,f=32,s=1,v=1", &PIXEL), "i=1");

        assert_eq!(row_count(&term), 8, "three rows went into scrollback");
        assert_eq!(term.cursor(), (2, 7));
        assert_eq!(image_rows(&term), vec![3, 4, 5, 6]);
    }

    #[test]
    fn inside_a_scroll_region_the_region_scrolls_and_the_cursor_ends_on_the_bottom_margin() {
        let mut term = sized(20, 8);
        fill(&mut term, 8);
        term.feed(b"\x1b[3;6r");
        term.feed(&cup(5, 1));
        assert_eq!(term.cursor(), (0, 4));

        // Rows 4..=6 would end on row 7; the bottom margin is row 5.
        assert_ok(&term.send("a=T,i=1,c=1,r=3,f=32,s=1,v=1", &PIXEL), "i=1");

        assert_eq!(row_count(&term), 8, "the region scrolled in place");
        assert_eq!(term.cursor(), (1, 5));
        assert_eq!(image_rows(&term), vec![2, 3, 4]);
    }

    #[test]
    fn below_the_scroll_region_the_screen_scrolls_instead() {
        let mut term = sized(20, 8);
        fill(&mut term, 8);
        term.feed(b"\x1b[3;6r");
        term.feed(&cup(7, 1));

        assert_ok(&term.send("a=T,i=1,c=1,r=3,f=32,s=1,v=1", &PIXEL), "i=1");

        assert_eq!(row_count(&term), 10, "two rows went into scrollback");
        assert_eq!(term.cursor(), (1, 9));
        assert_eq!(image_rows(&term), vec![6, 7, 8]);
    }

    #[test]
    fn a_relative_placement_leaves_the_cursor_where_the_parent_put_it() {
        let mut term = sized(20, 10);
        term.feed(&cup(3, 4));
        assert_ok(
            &term.send("a=T,i=1,p=1,c=2,r=2,f=32,s=1,v=1", &PIXEL),
            "i=1,p=1",
        );
        let after_parent = term.cursor();
        assert_eq!(after_parent, (5, 4));
        assert_ok(&term.send("a=t,i=2,f=32,s=1,v=1", &PIXEL), "i=2");

        assert_ok(&term.command("a=p,i=2,p=1,P=1,Q=1,c=1,r=1"), "i=2,p=1");

        assert_eq!(term.cursor(), after_parent);
    }

    #[test]
    fn c_one_makes_no_room_when_the_image_runs_past_the_bottom() {
        let mut term = sized(20, 5);
        fill(&mut term, 5);
        term.feed(&cup(4, 3));
        let before = term.cursor();
        let rows_before = row_count(&term);

        // Rows 3..=6 on a screen that ends at row 4.
        assert_ok(
            &term.send("a=T,i=1,C=1,c=2,r=4,f=32,s=1,v=1", &PIXEL),
            "i=1",
        );

        assert_eq!(term.cursor(), before, "the cursor did not move");
        assert_eq!(row_count(&term), rows_before, "nothing scrolled");
        assert_eq!(image_rows(&term), vec![3, 4], "clipped at the screen's end");
    }
}

/// Deleting images: every `d=` target acts on the placements of the screen,
/// by geometry or by identity, and what becomes of the image data follows the
/// case of the key.
///
/// Positional targets judge a placement at every cell of its rectangle, not
/// only its origin, and never touch a virtual placement. `d=a` takes every
/// placement not wholly in the scrollback. Lowercase keeps the data of an
/// image the client can name; uppercase frees an image once it has no
/// placement left, virtual placements and the scrollback included.
mod delete_targets {
    use super::*;

    /// A terminal `width` x `height` cells large.
    fn sized(width: usize, height: usize) -> Term {
        let mut term = Term::refusing();
        term.state.set_win_size(width, height, 8, 16);
        term
    }

    /// `ESC [ row ; col H` for 1-based coordinates.
    fn cup(row: usize, col: usize) -> Vec<u8> {
        format!("\x1b[{row};{col}H").into_bytes()
    }

    /// The `(image, placement id)` of every stored placement, sorted.
    fn placements(term: &Term) -> Vec<(u64, u32)> {
        let mut keys: Vec<(u64, u32)> = term
            .state
            .handler
            .buffer()
            .placements()
            .iter()
            .map(|p| (p.key.image_id, p.key.placement_id))
            .collect();
        keys.sort_unstable();
        keys
    }

    /// The `(image, placement id)` of every virtual placement, sorted.
    fn virtuals(term: &Term) -> Vec<(u64, u32)> {
        let mut keys: Vec<(u64, u32)> = term
            .state
            .handler
            .buffer()
            .placements()
            .virtuals()
            .map(|v| (v.key.image_id, v.key.placement_id))
            .collect();
        keys.sort_unstable();
        keys
    }

    /// Store a one-pixel image `id` without displaying it.
    fn store(term: &mut Term, id: u32) {
        assert_ok(
            &term.send(&format!("a=t,i={id},f=32,s=1,v=1"), &PIXEL),
            &format!("i={id}"),
        );
    }

    /// A 20 x 10 terminal holding image 1 with three placements: `p=1`, 3 x 2
    /// cells at (col 3, row 2) with z 2; `p=2`, one cell at (col 15, row 8)
    /// with z 0; and the virtual placement `p=9`. The cursor is left at the
    /// start of row 9.
    fn three_placements() -> Term {
        let mut term = sized(20, 10);
        store(&mut term, 1);
        term.feed(&cup(3, 4));
        term.command("a=p,i=1,p=1,c=3,r=2,z=2,C=1");
        term.feed(&cup(9, 16));
        term.command("a=p,i=1,p=2,c=1,r=1,z=0,C=1");
        term.command("a=p,i=1,p=9,U=1,c=3,r=2");
        term.feed(&cup(10, 1));
        assert_eq!(placements(&term), vec![(1, 1), (1, 2)], "setup");
        assert_eq!(virtuals(&term), vec![(1, 9)], "setup");
        term
    }

    /// Every positional target, with the cursor on a cell of placement 1 that
    /// is not its origin (col 5, row 3).
    const POSITIONAL: [&str; 6] = [
        "a=d,d=c",
        "a=d,d=p,x=6,y=4",
        "a=d,d=q,x=6,y=4,z=2",
        "a=d,d=x,x=5",
        "a=d,d=y,y=4",
        "a=d,d=z,z=2",
    ];

    #[test]
    fn each_positional_target_removes_the_placements_it_meets_and_never_a_virtual_one() {
        for control in POSITIONAL {
            let mut term = three_placements();
            term.feed(&cup(4, 6));

            assert_silent(&term.command(control));

            assert_eq!(
                placements(&term),
                vec![(1, 2)],
                "{control}: only the placement it meets goes"
            );
            assert_eq!(
                virtuals(&term),
                vec![(1, 9)],
                "{control}: a virtual placement has no position"
            );
            assert!(term.has_image(1), "{control}: lowercase keeps the data");
        }
    }

    #[test]
    fn each_uppercase_positional_target_keeps_an_image_that_still_has_a_placement() {
        for control in POSITIONAL {
            let upper = control
                .replace("d=c", "d=C")
                .replace("d=p", "d=P")
                .replace("d=q", "d=Q")
                .replace("d=x", "d=X")
                .replace("d=y", "d=Y")
                .replace("d=z", "d=Z");
            let mut term = three_placements();
            term.feed(&cup(4, 6));

            assert_silent(&term.command(&upper));

            assert_eq!(placements(&term), vec![(1, 2)], "{upper}");
            assert!(
                term.has_image(1),
                "{upper}: placement 2 and the virtual placement still show the image"
            );
        }
    }

    #[test]
    fn a_positional_target_that_meets_nothing_removes_nothing() {
        for control in [
            // A cell, column, row and z that no real placement has.
            "a=d,d=p,x=1,y=1",
            "a=d,d=q,x=6,y=4,z=7",
            "a=d,d=x,x=12",
            "a=d,d=y,y=6",
            "a=d,d=z,z=9",
            // x and y are 1-based: 0 names nothing.
            "a=d,d=p,x=0,y=4",
            "a=d,d=x,x=0",
            "a=d,d=y,y=0",
        ] {
            let mut term = three_placements();
            assert_silent(&term.command(control));
            assert_eq!(placements(&term), vec![(1, 1), (1, 2)], "{control}");
            assert_eq!(virtuals(&term), vec![(1, 9)], "{control}");
        }
    }

    #[test]
    fn a_placement_with_text_written_over_it_is_still_found_by_d_p() {
        let mut term = three_placements();
        // Text over the covered cell (col 5, row 3).
        term.feed(&cup(4, 6));
        term.feed(b"x");
        assert!(
            term.image_cells().contains(&(3, 5)),
            "the placement still covers the cell the text was written to"
        );
        assert_eq!(placements(&term), vec![(1, 1), (1, 2)]);

        assert_silent(&term.command("a=d,d=p,x=6,y=4"));

        assert_eq!(placements(&term), vec![(1, 2)]);
    }

    #[test]
    fn d_a_takes_what_touches_the_screen_or_lies_below_it_and_leaves_the_scrollback() {
        let mut term = sized(20, 4);
        store(&mut term, 1);
        // Scrollback first, so there are rows above the window.
        term.feed("pad\r\n".repeat(8).as_bytes());
        // Three images at the top of the screen; two newlines scroll them up.
        term.feed(&cup(1, 1));
        term.command("a=p,i=1,p=1,c=1,r=1,C=1"); // 1 row: ends in the scrollback
        term.feed(&cup(2, 1));
        term.command("a=p,i=1,p=2,c=1,r=3,C=1"); // 3 rows: straddles the top
        term.feed(&cup(4, 1));
        term.feed(b"\n\n");
        term.feed(&cup(4, 5));
        term.command("a=p,i=1,p=3,c=1,r=1,C=1"); // on the last row
        assert_eq!(placements(&term), vec![(1, 1), (1, 2), (1, 3)], "setup");

        assert_silent(&term.command("a=d,d=a"));

        assert_eq!(
            placements(&term),
            vec![(1, 1)],
            "only the placement wholly in the scrollback stays"
        );
        assert!(term.has_image(1), "lowercase keeps the data");
    }

    #[test]
    fn d_a_takes_a_placement_pushed_below_the_screen() {
        let mut term = sized(20, 4);
        store(&mut term, 1);
        term.feed("pad\r\n".repeat(8).as_bytes());
        term.feed(&cup(4, 1));
        term.command("a=p,i=1,p=1,c=1,r=1,C=1");
        // SD: the text and the placement move down by two rows, off the screen.
        term.feed(b"\x1b[2T");
        assert_eq!(placements(&term), vec![(1, 1)], "kept below the screen");

        assert_silent(&term.command("a=d,d=a"));

        assert_eq!(placements(&term), vec![]);
    }

    #[test]
    fn d_a_judges_a_relative_child_by_its_resolved_position() {
        for (control, child_image_kept) in [("a=d,d=a", true), ("a=d,d=A", false)] {
            let mut term = sized(20, 4);
            store(&mut term, 1);
            store(&mut term, 2);
            term.feed("pad\r\n".repeat(8).as_bytes());
            term.feed(&cup(1, 1));
            term.command("a=p,i=1,p=1,c=1,r=1,C=1");
            term.command("a=p,i=2,p=2,P=1,Q=1,V=2,c=1,r=1");
            // One scroll: the parent is wholly in the scrollback, its child,
            // two rows below it, is on screen.
            term.feed(&cup(4, 1));
            term.feed(b"\n");
            assert_eq!(placements(&term), vec![(1, 1), (2, 2)], "setup");

            assert_silent(&term.command(control));

            assert_eq!(
                placements(&term),
                vec![(1, 1)],
                "{control}: the parent stays"
            );
            assert_eq!(
                term.has_image(2),
                child_image_kept,
                "{control}: the child was selected, not cascaded"
            );
            assert!(
                term.has_image(1),
                "{control}: the parent keeps its placement"
            );
        }
    }

    #[test]
    fn d_i_with_p_removes_one_placement_and_without_p_every_placement_virtual_included() {
        let mut term = three_placements();

        assert_silent(&term.command("a=d,d=i,i=1,p=9"));
        assert_eq!(placements(&term), vec![(1, 1), (1, 2)]);
        assert_eq!(virtuals(&term), vec![], "p=9 names the virtual one");

        assert_silent(&term.command("a=d,d=i,i=1,p=1"));
        assert_eq!(placements(&term), vec![(1, 2)]);

        let mut term = three_placements();
        assert_silent(&term.command("a=d,d=i,i=1"));
        assert_eq!(placements(&term), vec![]);
        assert_eq!(virtuals(&term), vec![]);
        assert!(term.has_image(1), "lowercase keeps the data of a client id");
    }

    #[test]
    fn d_n_acts_on_the_newest_image_with_the_number_and_honours_p() {
        let mut term = sized(20, 10);
        assert_ok(&term.send("a=t,I=13,f=32,s=1,v=1", &PIXEL), "i=1,I=13");
        assert_ok(&term.send("a=t,I=13,f=32,s=1,v=1", &PIXEL), "i=2,I=13");
        for id in [1, 2] {
            term.command(&format!("a=p,i={id},p=1,c=1,r=1,C=1"));
            term.command(&format!("a=p,i={id},p=2,c=1,r=1,C=1"));
        }

        // With `p`: one placement of the newest image only.
        assert_silent(&term.command("a=d,d=n,I=13,p=1"));
        assert_eq!(placements(&term), vec![(1, 1), (1, 2), (2, 2)]);

        // Without: every placement of the newest image.
        assert_silent(&term.command("a=d,d=n,I=13"));
        assert_eq!(placements(&term), vec![(1, 1), (1, 2)]);
    }

    #[test]
    fn deleting_the_newest_image_with_a_number_leaves_the_older_one_placeable() {
        let mut term = sized(20, 10);
        assert_ok(&term.send("a=t,I=7,f=32,s=1,v=1", &PIXEL), "i=1,I=7");
        assert_ok(&term.send("a=t,I=7,f=32,s=1,v=1", &PIXEL), "i=2,I=7");

        assert_silent(&term.command("a=d,d=N,I=7"));
        assert!(!term.has_image(2));
        assert!(term.has_image(1));

        assert_ok(&term.command("a=p,I=7,c=1,r=1,C=1"), "i=1,I=7");
        assert_eq!(placements(&term), vec![(1, 0)], "the older image is placed");
    }

    #[test]
    fn d_r_takes_every_placement_of_the_images_in_the_range_virtual_ones_included() {
        for (control, freed) in [("a=d,d=r,x=1,y=2", false), ("a=d,d=R,x=1,y=2", true)] {
            let mut term = sized(20, 10);
            for id in 1..=3 {
                store(&mut term, id);
                term.command(&format!("a=p,i={id},p=1,c=1,r=1,C=1"));
                term.command(&format!("a=p,i={id},p=2,U=1,c=1,r=1"));
            }

            assert_silent(&term.command(control));

            assert_eq!(placements(&term), vec![(3, 1)], "{control}");
            assert_eq!(virtuals(&term), vec![(3, 2)], "{control}");
            assert_eq!(term.has_image(1), !freed, "{control}");
            assert_eq!(term.has_image(2), !freed, "{control}");
            assert!(term.has_image(3), "{control}: outside the range");
        }
    }

    #[test]
    fn lowercase_frees_an_image_the_client_cannot_name_and_keeps_one_it_can() {
        let mut term = sized(20, 10);
        // No `i`, no `I`: an id from the terminal's own counter.
        assert_silent(&term.send("a=T,f=32,s=1,v=1,C=1", &PIXEL));
        assert_ok(&term.send("a=T,i=1,f=32,s=1,v=1,C=1", &PIXEL), "i=1");
        assert_eq!(term.image_count(), 2, "setup");

        assert_silent(&term.command("a=d,d=a"));

        assert!(term.has_image(1), "a client id stays addressable");
        assert_eq!(term.image_count(), 1, "the unnameable image is freed");
    }

    #[test]
    fn uppercase_frees_an_image_only_when_no_placement_is_left() {
        let mut term = sized(20, 10);
        store(&mut term, 1);
        store(&mut term, 2);
        store(&mut term, 3);
        term.feed(&cup(3, 1));
        term.command("a=p,i=1,p=1,c=1,r=1,C=1");
        // Image 2 keeps a virtual placement, image 3 a second real one.
        term.command("a=p,i=2,p=1,c=1,r=1,C=1");
        term.command("a=p,i=2,p=2,U=1,c=1,r=1");
        term.command("a=p,i=3,p=1,c=1,r=1,C=1");
        term.feed(&cup(9, 1));
        term.command("a=p,i=3,p=2,c=1,r=1,C=1");

        assert_silent(&term.command("a=d,d=Y,y=3"));

        assert!(!term.has_image(1), "no placement left");
        assert!(term.has_image(2), "a virtual placement is left");
        assert!(term.has_image(3), "its other placement is left");
    }

    #[test]
    fn uppercase_keeps_an_image_whose_other_placement_is_in_the_scrollback() {
        let mut term = sized(20, 4);
        store(&mut term, 1);
        term.feed("pad\r\n".repeat(8).as_bytes());
        term.feed(&cup(1, 1));
        term.command("a=p,i=1,p=1,c=1,r=1,C=1");
        term.feed(&cup(4, 1));
        term.feed(b"\n\n\n\n");
        term.feed(&cup(2, 1));
        term.command("a=p,i=1,p=2,c=1,r=1,C=1");
        assert_eq!(placements(&term), vec![(1, 1), (1, 2)], "setup");

        assert_silent(&term.command("a=d,d=A"));

        assert_eq!(placements(&term), vec![(1, 1)]);
        assert!(
            term.has_image(1),
            "the scrollback still references the image"
        );
    }

    #[test]
    fn d_i_names_an_image_with_no_placement_and_only_uppercase_frees_it() {
        let mut term = sized(20, 10);
        store(&mut term, 1);

        assert_silent(&term.command("a=d,d=i,i=1"));
        assert!(term.has_image(1), "lowercase never frees a nameable image");

        assert_silent(&term.command("a=d,d=I,i=1"));
        assert!(!term.has_image(1));
    }

    #[test]
    fn a_relative_child_that_loses_its_parent_frees_its_image_even_for_lowercase() {
        let mut term = sized(20, 10);
        store(&mut term, 1);
        store(&mut term, 2);
        term.command("a=p,i=1,p=1,c=1,r=1,C=1");
        term.command("a=p,i=2,p=2,P=1,Q=1,H=1,V=1,c=1,r=1");
        assert_eq!(placements(&term), vec![(1, 1), (2, 2)], "setup");

        assert_silent(&term.command("a=d,d=i,i=1,p=1"));

        assert!(
            placements(&term).is_empty(),
            "the child went with its parent"
        );
        assert!(term.has_image(1), "the parent's image keeps its data");
        assert!(
            !term.has_image(2),
            "the child's last placement went through a cascade"
        );
    }

    #[test]
    fn a_child_image_with_another_placement_is_not_freed_by_a_cascade() {
        let mut term = sized(20, 10);
        store(&mut term, 1);
        store(&mut term, 2);
        term.command("a=p,i=1,p=1,c=1,r=1,C=1");
        term.command("a=p,i=2,p=2,P=1,Q=1,H=1,V=1,c=1,r=1");
        term.feed(&cup(8, 8));
        term.command("a=p,i=2,p=3,c=1,r=1,C=1");

        assert_silent(&term.command("a=d,d=i,i=1,p=1"));

        assert_eq!(placements(&term), vec![(2, 3)]);
        assert!(term.has_image(2), "image 2 still has a placement");
    }

    #[test]
    fn a_retransmit_frees_the_image_of_a_child_that_loses_its_parent() {
        let mut term = sized(20, 10);
        store(&mut term, 1);
        store(&mut term, 2);
        term.command("a=p,i=1,p=1,c=1,r=1,C=1");
        term.command("a=p,i=2,p=2,P=1,Q=1,H=1,V=1,c=1,r=1");
        assert_eq!(placements(&term), vec![(1, 1), (2, 2)], "setup");

        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL), "i=1");

        assert_eq!(placements(&term), vec![], "the child went with its parent");
        assert!(term.has_image(1), "the replacement is stored");
        assert!(
            !term.has_image(2),
            "the child's last placement went through a cascade"
        );
    }

    #[test]
    fn a_retransmit_keeps_a_child_image_that_has_another_placement() {
        let mut term = sized(20, 10);
        store(&mut term, 1);
        store(&mut term, 2);
        term.command("a=p,i=1,p=1,c=1,r=1,C=1");
        term.command("a=p,i=2,p=2,P=1,Q=1,H=1,V=1,c=1,r=1");
        term.feed(&cup(8, 8));
        term.command("a=p,i=2,p=3,c=1,r=1,C=1");

        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL), "i=1");

        assert_eq!(placements(&term), vec![(2, 3)]);
        assert!(term.has_image(2), "image 2 still has an absolute placement");
    }

    /// A 20 x 10 terminal holding image 1 with the virtual placement `p=1`
    /// and image 2 with the placement `p=2` relative to it.
    fn virtual_parent_with_child() -> Term {
        let mut term = sized(20, 10);
        store(&mut term, 1);
        store(&mut term, 2);
        term.command("a=p,i=1,p=1,U=1,c=1,r=1");
        term.command("a=p,i=2,p=2,P=1,Q=1,H=1,V=1,c=1,r=1");
        assert_eq!(
            placements(&term),
            vec![(2, 2)],
            "setup: the child is stored"
        );
        assert_eq!(
            virtuals(&term),
            vec![(1, 1)],
            "setup: its parent is virtual"
        );
        term
    }

    #[test]
    fn deleting_a_virtual_placement_by_id_takes_its_relative_child_and_frees_its_image() {
        for (control, parent_data_freed) in [
            ("a=d,d=i,i=1,p=1", false),
            ("a=d,d=i,i=1", false),
            ("a=d,d=I,i=1,p=1", true),
            ("a=d,d=I,i=1", true),
        ] {
            let mut term = virtual_parent_with_child();

            assert_silent(&term.command(control));

            assert_eq!(virtuals(&term), vec![], "{control}");
            assert_eq!(placements(&term), vec![], "{control}: the child went too");
            assert_eq!(
                term.has_image(1),
                !parent_data_freed,
                "{control}: the parent image follows the usual case rule"
            );
            assert!(
                !term.has_image(2),
                "{control}: the child's last placement went through a cascade"
            );
        }
    }

    #[test]
    fn deleting_another_placement_id_leaves_a_virtual_placements_child() {
        let mut term = virtual_parent_with_child();

        assert_silent(&term.command("a=d,d=i,i=1,p=9"));

        assert_eq!(placements(&term), vec![(2, 2)]);
        assert_eq!(virtuals(&term), vec![(1, 1)]);
        assert!(term.has_image(2));
    }

    #[test]
    fn deleting_by_id_range_takes_the_relative_child_of_a_virtual_placement() {
        let mut term = virtual_parent_with_child();

        assert_silent(&term.command("a=d,d=r,x=1,y=1"));

        assert_eq!(virtuals(&term), vec![]);
        assert_eq!(placements(&term), vec![]);
        assert!(!term.has_image(2));
    }

    #[test]
    fn a_child_image_with_another_placement_survives_the_loss_of_its_virtual_parent() {
        let mut term = virtual_parent_with_child();
        term.feed(&cup(8, 8));
        term.command("a=p,i=2,p=3,c=1,r=1,C=1");

        assert_silent(&term.command("a=d,d=i,i=1,p=1"));

        assert_eq!(placements(&term), vec![(2, 3)]);
        assert!(term.has_image(2), "image 2 still has a placement");
    }

    #[test]
    fn a_retransmit_takes_the_relative_children_of_the_images_virtual_placements() {
        let mut term = virtual_parent_with_child();

        assert_ok(&term.send("a=t,i=1,f=32,s=1,v=1", &PIXEL), "i=1");

        assert_eq!(virtuals(&term), vec![]);
        assert_eq!(placements(&term), vec![], "the child went with its parent");
        assert!(term.has_image(1), "the replacement is stored");
        assert!(
            !term.has_image(2),
            "the child's last placement went through a cascade"
        );
    }

    #[test]
    fn a_child_of_a_deleted_virtual_placement_is_not_taken_over_by_a_new_one_with_its_name() {
        let mut term = virtual_parent_with_child();
        assert_silent(&term.command("a=d,d=i,i=1,p=1"));
        store(&mut term, 2);

        term.command("a=p,i=1,p=1,U=1,c=1,r=1");

        assert_eq!(virtuals(&term), vec![(1, 1)], "the name is in use again");
        assert_eq!(placements(&term), vec![], "but it has no children");
        assert!(
            term.state.handler.buffer().resolved_placements().is_empty(),
            "nothing is drawn from the new virtual placement's placeholders"
        );
    }

    #[test]
    fn evicting_a_virtual_placement_over_the_cap_takes_its_relative_child() {
        use freminal_buffer::placement_store::MAX_VIRTUAL_PLACEMENTS_PER_SCREEN;

        let mut term = sized(20, 10);
        store(&mut term, 1);
        store(&mut term, 2);
        // `Q` is absent, so the child follows the image's oldest placement:
        // the first unnamed virtual placement, the one eviction takes first.
        term.command("a=p,i=1,U=1,c=1,r=1");
        term.command("a=p,i=2,p=2,P=1,H=1,V=1,c=1,r=1");
        assert_eq!(
            placements(&term),
            vec![(2, 2)],
            "setup: the child is stored"
        );
        for _ in 1..MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
            term.command("a=p,i=1,U=1,c=1,r=1");
        }
        assert_eq!(
            placements(&term),
            vec![(2, 2)],
            "setup: the cap is reached, not passed"
        );

        term.command("a=p,i=1,U=1,c=1,r=1");

        assert_eq!(placements(&term), vec![], "the child went with its parent");
        assert_eq!(virtuals(&term).len(), MAX_VIRTUAL_PLACEMENTS_PER_SCREEN);
    }

    #[test]
    fn a_delete_aborts_a_partial_upload() {
        // Without a delete the two chunks complete image 5.
        let mut control = sized(20, 10);
        assert_silent(&control.send("a=t,i=5,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        control.send("m=0", &[4]);
        assert!(control.has_image(5), "setup: the upload completes");

        let mut term = sized(20, 10);
        assert_silent(&term.send("a=t,i=5,f=32,s=1,v=1,m=1", &[1, 2, 3]));
        assert_silent(&term.command("a=d,d=a"));
        term.send("m=0", &[4]);

        assert!(
            !term.has_image(5),
            "the partial upload was aborted by the delete"
        );
    }
}
