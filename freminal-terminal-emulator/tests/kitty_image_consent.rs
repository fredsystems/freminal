// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Kitty graphics commands that read a host file or shared-memory object
//! (`t=f`, `t=t`, `t=s`) under the `ask` policy.
//!
//! Every case feeds real APC bytes through `TerminalEmulator::handle_incoming_data`
//! and watches the consent requests the handler queues for the GUI, answers
//! them the way the PTY consumer does (`receive_consent_answer`, then a pump),
//! and reads the exact bytes written back to the program. What is checked:
//!
//! - nothing is opened, read or deleted before an allow;
//! - the pane's output waits behind the command and resumes in order;
//! - every outcome that is not a grant answers the one reply of a failed open;
//! - the pane's grant and denial, their lifetime and what clears them.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use freminal_buffer::placement_store::PlacementAnchor;
use freminal_common::base64;
use freminal_common::buffer_states::consent::{
    ConsentAnswer, ConsentDecision, ConsentId, ConsentNotAsked, ConsentProtocol, ImageFileMedium,
    SessionChoice,
};
use freminal_common::buffer_states::window_manipulation::{ImageRefusalNotice, WindowManipulation};
use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::terminal_handler::{
    InputHold, MAX_PENDING_CONSENTS, ProtocolOwner, PumpTrigger, SessionKey,
};

const RIS: &[u8] = b"\x1bc";
const DECSTR: &[u8] = b"\x1b[!p";
const DA1: &[u8] = b"\x1b[c";
const HOST_FAILURE: &str = "EBADF:Failed to read image file";

/// The reply a refused or failed host-medium command with image id `id` gets.
fn failure(id: u32) -> Vec<u8> {
    format!("\x1b_Gi={id};{HOST_FAILURE}\x1b\\").into_bytes()
}

/// The reply `OK` for image id `id`.
fn ok(id: u32) -> Vec<u8> {
    format!("\x1b_Gi={id};OK\x1b\\").into_bytes()
}

/// An emulator with a reply receiver, a directory for the files it reads, and
/// the image-file policy under test.
struct Rig {
    emu: TerminalEmulator,
    rx: Receiver<PtyWrite>,
    dir: tempfile::TempDir,
}

impl Rig {
    fn with(policy: KittyFileTransmission) -> Self {
        let (mut emu, rx) = TerminalEmulator::new_headless(None);
        emu.internal
            .handler
            .set_host_capabilities(HostCapabilities {
                kitty_file_transmission: policy,
                ..HostCapabilities::default()
            });
        let dir = freminal_common::test_temp::tempdir()
            .unwrap_or_else(|error| panic!("temporary directory: {error}"));
        Self { emu, rx, dir }
    }

    fn asking() -> Self {
        Self::with(KittyFileTransmission::Ask)
    }

    fn set_policy(&mut self, policy: KittyFileTransmission) {
        self.emu
            .internal
            .handler
            .set_host_capabilities(HostCapabilities {
                kitty_file_transmission: policy,
                ..HostCapabilities::default()
            });
        self.pump();
    }

    /// A 1x1 PNG named `name` in the rig's directory.
    fn png(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        write_png(&path);
        path
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.emu.handle_incoming_data(bytes);
    }

    /// The pump the consumer runs after every batch: it applies the output
    /// that waited once the hold has ended.
    fn pump(&mut self) {
        let _ = self.emu.pump_paced_replies(PumpTrigger::Activity);
    }

    /// Everything written back to the program since the last call.
    fn replies(&self) -> Vec<u8> {
        let mut out = Vec::new();
        while let Ok(message) = self.rx.try_recv() {
            if let PtyWrite::Write(bytes) = message {
                out.extend_from_slice(&bytes);
            }
        }
        out
    }

    /// The window commands queued for the GUI since the last call.
    fn window_commands(&mut self) -> Vec<WindowManipulation> {
        std::mem::take(&mut self.emu.internal.window_commands)
    }

    /// The consent request ids queued since the last call, with their
    /// protocols, oldest first. Other window commands are dropped.
    fn requests(&mut self) -> Vec<(ConsentId, ConsentProtocol, SessionChoice)> {
        self.window_commands()
            .into_iter()
            .filter_map(|command| match command {
                WindowManipulation::RequestConsent {
                    id,
                    protocol,
                    session,
                } => Some((id, protocol, session)),
                _ => None,
            })
            .collect()
    }

    /// The refusal notices queued since the last call. Other window commands
    /// are dropped.
    fn notices(&mut self) -> Vec<ImageRefusalNotice> {
        self.window_commands()
            .into_iter()
            .filter_map(|command| match command {
                WindowManipulation::KittyFileImagesRefused(notice) => Some(notice),
                _ => None,
            })
            .collect()
    }

    /// The one request queued, with everything else queued ignored.
    #[track_caller]
    fn sole_request(&mut self) -> ConsentId {
        let mut requests = self.requests();
        assert_eq!(requests.len(), 1, "expected one request: {requests:?}");
        requests.remove(0).0
    }

    /// The user answers request `id`, and the consumer's pump runs.
    fn answer(&mut self, id: ConsentId, answer: ConsentAnswer) {
        let _ = self.emu.receive_consent_answer(id, answer);
        self.pump();
    }

    fn decide(&mut self, id: ConsentId, decision: ConsentDecision) {
        self.answer(id, ConsentAnswer::Decided(decision));
    }

    fn hold(&self) -> InputHold {
        self.emu.internal.handler.input_hold()
    }

    fn cursor(&self) -> (usize, usize) {
        let pos = self.emu.internal.handler.cursor_pos();
        (pos.x, pos.y)
    }

    fn stored(&self, id: u32) -> bool {
        self.emu
            .internal
            .handler
            .buffer()
            .image_store()
            .get(u64::from(id))
            .is_some()
    }

    /// The columns of the top-left cell of every placement of image `id`.
    fn placement_columns(&self, id: u32) -> Vec<u32> {
        self.emu
            .internal
            .handler
            .buffer()
            .placements()
            .iter()
            .filter(|placement| placement.key.image_id == u64::from(id))
            .filter_map(|placement| match placement.anchor {
                PlacementAnchor::Absolute { origin_col, .. } => Some(origin_col),
                _ => None,
            })
            .collect()
    }
}

fn write_png(path: &Path) {
    image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 255, 0, 255]))
        .save(path)
        .unwrap_or_else(|error| panic!("writing a test PNG: {error}"));
}

fn path_text(path: &Path) -> &str {
    path.to_str()
        .unwrap_or_else(|| panic!("the test path is not UTF-8"))
}

/// A `t=f` transmit-and-display of PNG `path` as image `id`, `extra` keys
/// appended to the control data.
fn transmit_file(path: &Path, id: u32, extra: &str) -> Vec<u8> {
    let control = format!("a=T,t=f,f=100,i={id}{extra}");
    format!(
        "\x1b_G{control};{}\x1b\\",
        base64::encode(path_text(path).as_bytes())
    )
    .into_bytes()
}

/// A PNG in the system temp directory whose name marks it as a temporary
/// transmission file (`t=t`). The file is removed when the guard drops, so a
/// failed assertion leaves nothing behind.
///
/// The guard owns the path only. A `NamedTempFile` would keep its handle open,
/// and on Windows a file that is deleted while any handle is open stays
/// delete-pending and still exists until that handle closes, so the terminal's
/// own deletion of the file would look as if it had not happened.
fn marked_png(tag: &str) -> tempfile::TempPath {
    let path = tempfile::Builder::new()
        .prefix(&format!("tty-graphics-protocol-{tag}-"))
        .suffix(".png")
        .tempfile()
        .unwrap_or_else(|error| panic!("creating a temporary PNG: {error}"))
        .into_temp_path();
    write_png(&path);
    path
}

/// Several byte strings back to back.
fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

// ---------------------------------------------------------------------------
// Waiting
// ---------------------------------------------------------------------------

#[test]
fn a_transmit_waits_for_the_user_and_holds_the_output_behind_it() {
    let mut rig = Rig::asking();
    let path = rig.png("wait.png");

    rig.feed(&cat(&[
        b"\x1b[5;7H",
        &transmit_file(&path, 7, ""),
        b"Z",
        DA1,
    ]));

    let requests = rig.requests();
    assert_eq!(requests.len(), 1, "one prompt: {requests:?}");
    assert_eq!(
        requests[0].1,
        ConsentProtocol::image_file(ImageFileMedium::File, path_text(&path)),
        "the prompt names the medium and the path"
    );
    assert_eq!(requests[0].2, SessionChoice::Offered);
    assert!(rig.replies().is_empty(), "no reply, not even to the DA1");
    assert!(path.exists());
    assert!(!rig.stored(7), "nothing was read");
    assert_eq!(rig.hold(), InputHold::Held);
    assert!(rig.emu.has_deferred_output(), "the output behind is kept");
    assert_eq!(rig.cursor(), (6, 4), "the text after it is not applied");
}

#[test]
fn an_allow_runs_the_command_where_it_arrived_and_then_the_output_behind_it() {
    let mut rig = Rig::asking();
    let path = rig.png("allow.png");
    rig.feed(&cat(&[
        b"\x1b[5;7H",
        &transmit_file(&path, 7, ""),
        b"Z",
        DA1,
    ]));
    let id = rig.sole_request();

    rig.decide(id, ConsentDecision::Allowed);

    let replies = rig.replies();
    let expected_ok = ok(7);
    assert!(
        replies.starts_with(&expected_ok),
        "the image's reply comes first: {replies:?}"
    );
    assert!(
        replies[expected_ok.len()..].starts_with(b"\x1b[?"),
        "then the reply to the DA1 that followed it: {replies:?}"
    );
    assert!(rig.stored(7));
    assert_eq!(
        rig.placement_columns(7),
        vec![6],
        "placed at the cursor the command arrived at"
    );
    assert_eq!(rig.hold(), InputHold::Flowing);
    assert!(!rig.emu.has_deferred_output());
    assert!(path.exists(), "t=f leaves the file");
}

#[test]
fn an_allow_is_for_that_request_alone() {
    let mut rig = Rig::asking();
    let path = rig.png("once.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let id = rig.sole_request();
    rig.decide(id, ConsentDecision::Allowed);
    let _ = rig.replies();

    rig.feed(&transmit_file(&path, 8, ""));

    assert_eq!(rig.requests().len(), 1, "the next request asks again");
    assert!(!rig.stored(8));
}

#[test]
fn output_written_after_the_answer_is_applied_directly() {
    let mut rig = Rig::asking();
    let path = rig.png("direct.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let id = rig.sole_request();
    rig.decide(id, ConsentDecision::Allowed);
    let _ = rig.replies();

    rig.feed(DA1);

    assert!(rig.replies().starts_with(b"\x1b[?"), "nothing is held now");
    assert!(!rig.emu.has_deferred_output());
}

// ---------------------------------------------------------------------------
// Allow for this pane
// ---------------------------------------------------------------------------

#[test]
fn allow_for_this_pane_covers_the_rest_of_the_pane_through_resets() {
    let mut rig = Rig::asking();
    let path = rig.png("grant.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let id = rig.sole_request();
    rig.decide(id, ConsentDecision::AllowedForSession);
    assert_eq!(rig.replies(), ok(7));
    assert!(rig.stored(7));

    rig.feed(&transmit_file(&path, 8, ""));
    assert!(rig.requests().is_empty(), "no prompt for the next one");
    assert_eq!(rig.replies(), ok(8));
    assert!(rig.stored(8));

    for reset in [RIS, DECSTR] {
        rig.feed(reset);
        rig.feed(&transmit_file(&path, 9, ""));
        assert!(rig.requests().is_empty(), "{reset:?} keeps the grant");
        assert_eq!(rig.replies(), ok(9));
        assert!(rig.stored(9));
    }
}

#[test]
fn a_pane_grant_makes_the_feature_query_list_the_host_media() {
    let mut rig = Rig::asking();
    let withheld = b"\x1b_Ga=q,i=31,e=T,t=f\x1b\\";
    rig.feed(withheld);
    assert_eq!(
        rig.replies(),
        b"\x1b_Gi=31,e=T;OK\x1b\\",
        "withheld at first"
    );

    let path = rig.png("offer.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let id = rig.sole_request();
    rig.decide(id, ConsentDecision::AllowedForSession);
    let _ = rig.replies();

    rig.feed(withheld);
    assert_eq!(
        rig.replies(),
        b"\x1b_Gi=31,e=T,t=f;OK\x1b\\",
        "offered once the pane holds a grant"
    );
}

// ---------------------------------------------------------------------------
// Deny
// ---------------------------------------------------------------------------

#[test]
fn a_deny_answers_as_a_failed_open_and_nothing_is_read() {
    let mut rig = Rig::asking();
    let path = rig.png("deny.png");
    rig.feed(&cat(&[&transmit_file(&path, 7, ""), DA1]));
    let id = rig.sole_request();

    rig.decide(id, ConsentDecision::Denied);

    let replies = rig.replies();
    let expected = failure(7);
    assert!(replies.starts_with(&expected), "{replies:?}");
    assert!(
        replies[expected.len()..].starts_with(b"\x1b[?"),
        "the DA1 behind it is answered after: {replies:?}"
    );
    assert!(!rig.stored(7));
    assert!(path.exists());
    assert_eq!(rig.hold(), InputHold::Flowing);
}

#[test]
fn a_deny_refuses_the_rest_of_the_pane_without_asking_through_resets() {
    let mut rig = Rig::asking();
    let path = rig.png("sticky.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let id = rig.sole_request();
    rig.decide(id, ConsentDecision::Denied);
    let _ = rig.replies();

    for (n, reset) in [(8, None), (9, Some(RIS)), (10, Some(DECSTR))] {
        if let Some(reset) = reset {
            rig.feed(reset);
        }
        rig.feed(&transmit_file(&path, n, ""));
        assert!(rig.requests().is_empty(), "no prompt for image {n}");
        assert_eq!(rig.replies(), failure(n), "refused at once");
        assert_eq!(rig.hold(), InputHold::Flowing);
        assert!(!rig.stored(n));
    }
}

#[test]
fn a_changed_policy_clears_a_grant_and_a_denial() {
    for decision in [ConsentDecision::AllowedForSession, ConsentDecision::Denied] {
        let mut rig = Rig::asking();
        let path = rig.png("cleared.png");
        rig.feed(&transmit_file(&path, 7, ""));
        let id = rig.sole_request();
        rig.decide(id, decision);
        let _ = rig.replies();

        rig.set_policy(KittyFileTransmission::Allowed);
        rig.set_policy(KittyFileTransmission::Ask);

        rig.feed(&transmit_file(&path, 8, ""));
        assert_eq!(rig.requests().len(), 1, "{decision:?} was forgotten");
    }
}

#[test]
fn a_policy_set_again_to_the_same_value_keeps_the_pane_decision() {
    let mut rig = Rig::asking();
    let path = rig.png("same.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let id = rig.sole_request();
    rig.decide(id, ConsentDecision::Denied);
    let _ = rig.replies();

    rig.set_policy(KittyFileTransmission::Ask);

    rig.feed(&transmit_file(&path, 8, ""));
    assert_eq!(rig.requests().len(), 0);
    assert_eq!(rig.replies(), failure(8));
}

// ---------------------------------------------------------------------------
// Refusals that are not a deny
// ---------------------------------------------------------------------------

#[test]
fn a_request_nobody_was_asked_about_is_refused_once_and_asks_again_later() {
    for reason in [
        ConsentNotAsked::PromptQueueFull,
        ConsentNotAsked::ReportBudgetFull,
    ] {
        let mut rig = Rig::asking();
        let path = rig.png("not-asked.png");
        rig.feed(&cat(&[&transmit_file(&path, 7, ""), DA1]));
        let id = rig.sole_request();

        rig.answer(id, ConsentAnswer::NotAsked(reason));

        let replies = rig.replies();
        let expected = failure(7);
        assert!(replies.starts_with(&expected), "{reason:?}: {replies:?}");
        assert!(replies[expected.len()..].starts_with(b"\x1b[?"));
        assert!(!rig.stored(7));
        assert_eq!(rig.hold(), InputHold::Flowing);

        rig.feed(&transmit_file(&path, 8, ""));
        assert_eq!(rig.requests().len(), 1, "{reason:?} is not sticky");
    }
}

#[test]
fn a_full_consent_registry_refuses_at_once_without_holding() {
    let mut rig = Rig::asking();
    let path = rig.png("full.png");
    for n in 0..MAX_PENDING_CONSENTS {
        let n = u64::try_from(n).unwrap_or_default();
        let made = rig.emu.internal.handler.request_consent(
            ConsentProtocol::file_send(),
            SessionChoice::NotOffered,
            ProtocolOwner::FileTransfer(SessionKey::new(n)),
        );
        assert!(made.is_ok());
    }
    // The prompts for those requests are not the ones under test.
    let _ = rig.emu.internal.handler.take_window_commands();
    let _ = rig.window_commands();

    rig.feed(&cat(&[&transmit_file(&path, 7, ""), DA1]));

    let replies = rig.replies();
    let expected = failure(7);
    assert!(replies.starts_with(&expected), "{replies:?}");
    assert!(replies[expected.len()..].starts_with(b"\x1b[?"));
    assert_eq!(rig.requests().len(), 0);
    assert_eq!(rig.hold(), InputHold::Flowing);
    assert!(!rig.stored(7));
}

#[test]
fn a_denied_policy_refuses_without_a_prompt() {
    let mut rig = Rig::with(KittyFileTransmission::Refused);
    let path = rig.png("refused.png");

    rig.feed(&transmit_file(&path, 7, ""));

    assert_eq!(rig.requests().len(), 0);
    assert_eq!(rig.replies(), failure(7));
    assert_eq!(rig.hold(), InputHold::Flowing);
}

#[test]
fn quiet_levels_apply_to_every_refusal() {
    for (extra, expect_reply) in [(",q=1", true), (",q=2", false)] {
        let mut rig = Rig::asking();
        let path = rig.png("quiet.png");
        rig.feed(&transmit_file(&path, 7, extra));
        let id = rig.sole_request();

        rig.decide(id, ConsentDecision::Denied);

        let replies = rig.replies();
        if expect_reply {
            assert_eq!(replies, failure(7), "q=1 keeps errors");
        } else {
            assert!(replies.is_empty(), "q=2 silences them: {replies:?}");
        }
        rig.feed(&transmit_file(&path, 8, extra));
        let sticky = rig.replies();
        if expect_reply {
            assert_eq!(sticky, failure(8));
        } else {
            assert_eq!(sticky.len(), 0);
        }
    }
}

#[test]
fn a_path_longer_than_any_the_terminal_reads_is_refused_without_a_prompt() {
    let mut rig = Rig::asking();
    let long = "/".to_owned() + &"a".repeat(5000);
    let command = format!(
        "\x1b_Ga=T,t=f,f=100,i=7;{}\x1b\\",
        base64::encode(long.as_bytes())
    );

    rig.feed(command.as_bytes());

    assert_eq!(rig.requests().len(), 0);
    assert_eq!(rig.replies(), failure(7));
    assert_eq!(rig.hold(), InputHold::Flowing);
}

#[test]
fn a_path_too_long_to_show_once_escaped_is_refused_without_a_prompt() {
    // 519 control characters under 4096 raw bytes, each shown as an eight-byte
    // escape: the shown path passes the display cap, so its end (and where it
    // points) could never be seen by the user. The refusal happens before any
    // file system call, so the claim is the same on every platform.
    let mut rig = Rig::asking();
    let mut dir = rig.dir.path().to_path_buf();
    for _ in 0..3 {
        dir.push("\u{1}".repeat(173));
    }
    let target = dir.join("target.png");
    // Control characters are not legal in Windows file names, so the real
    // directories and file (to show that nothing touches the file) exist only
    // where they can be created. Elsewhere the claim names nothing.
    #[cfg(unix)]
    {
        std::fs::create_dir_all(&dir)
            .unwrap_or_else(|error| panic!("creating the directories: {error}"));
        write_png(&target);
    }
    let raw = path_text(&target).to_owned();
    assert!(raw.len() < 4096, "under the raw cap: {}", raw.len());
    let command = format!(
        "\x1b_Ga=T,t=f,f=100,i=7;{}\x1b\\",
        base64::encode(raw.as_bytes())
    );

    rig.feed(command.as_bytes());

    assert_eq!(
        rig.window_commands(),
        vec![],
        "no prompt, no withdrawal and no notice"
    );
    assert_eq!(rig.replies(), failure(7));
    assert_eq!(rig.hold(), InputHold::Flowing);
    assert!(!rig.stored(7));
    #[cfg(unix)]
    assert!(target.exists(), "the file was not touched");
}

#[test]
fn a_path_that_is_not_text_is_refused_without_a_prompt() {
    for medium in ["f", "t", "s"] {
        let mut rig = Rig::asking();
        let command = [
            format!("\x1b_Ga=T,t={medium},f=100,i=7;").into_bytes(),
            base64::encode(b"/tmp/\xff\xfe.png").into_bytes(),
            b"\x1b\\".to_vec(),
        ]
        .concat();

        rig.feed(&command);

        assert_eq!(
            rig.window_commands(),
            vec![],
            "t={medium}: no prompt and no notice"
        );
        assert_eq!(rig.replies(), failure(7), "t={medium}");
        assert_eq!(rig.hold(), InputHold::Flowing, "t={medium}");
    }
}

/// A `t=f` command of `path` as image `id`, with `keys` as its control data.
fn file_command(keys: &str, path: &Path) -> Vec<u8> {
    format!(
        "\x1b_G{keys};{}\x1b\\",
        base64::encode(path_text(path).as_bytes())
    )
    .into_bytes()
}

#[test]
fn a_raw_request_that_cannot_decode_is_refused_without_a_prompt() {
    // The dimensions are checked by the decode that follows an allow, so the
    // answer could not change the result: nobody is asked and the reply is the
    // one every host-medium failure gets.
    for (label, keys) in [
        ("no dimensions", "a=T,t=f,f=32,i=7"),
        ("no height", "a=T,t=f,f=32,s=1,i=7"),
        ("zero width", "a=T,t=f,f=32,s=0,v=1,i=7"),
        ("zero height", "a=T,t=f,f=24,s=1,v=0,i=7"),
        ("oversize width", "a=T,t=f,f=32,s=10001,v=1,i=7"),
        ("oversize height", "a=T,t=t,f=24,s=1,v=10001,i=7"),
    ] {
        let mut rig = Rig::asking();
        let path = rig.png("dimensions.png");

        rig.feed(&file_command(keys, &path));

        assert_eq!(
            rig.window_commands(),
            vec![],
            "{label}: no prompt or notice"
        );
        assert_eq!(rig.replies(), failure(7), "{label}");
        assert_eq!(rig.hold(), InputHold::Flowing, "{label}");
        assert!(!rig.stored(7), "{label}");
    }
}

#[test]
fn a_raw_request_with_usable_dimensions_and_a_png_without_any_still_ask() {
    for keys in ["a=T,t=f,f=32,s=1,v=1,i=7", "a=T,t=f,f=100,i=7"] {
        let mut rig = Rig::asking();
        let path = rig.png("asks.png");

        rig.feed(&file_command(keys, &path));

        assert_eq!(rig.requests().len(), 1, "{keys}");
        assert_eq!(rig.hold(), InputHold::Held, "{keys}");
    }
}

#[test]
fn an_animation_frame_that_cannot_decode_is_refused_without_a_prompt() {
    // A direct image first, then a frame of it from a file.
    for (label, keys) in [
        ("oversize width", "a=f,t=f,f=32,s=10001,v=1,i=5"),
        ("oversize height, PNG", "a=f,t=f,f=100,s=1,v=10001,i=5"),
        ("zero width", "a=f,t=f,f=32,s=0,v=1,i=5"),
        ("zero height", "a=f,t=f,f=24,s=1,v=0,i=5"),
    ] {
        let mut rig = Rig::asking();
        let path = rig.png("frame-dimensions.png");
        rig.feed(b"\x1b_Ga=t,t=d,f=32,s=1,v=1,i=5,q=2;AAAAAA==\x1b\\");
        rig.replies();

        rig.feed(&file_command(keys, &path));

        assert_eq!(
            rig.window_commands(),
            vec![],
            "{label}: no prompt or notice"
        );
        assert_eq!(rig.replies(), failure(5), "{label}");
        assert_eq!(rig.hold(), InputHold::Flowing, "{label}");
    }
}

#[test]
fn an_animation_frame_with_a_usable_or_missing_rectangle_still_asks() {
    for keys in [
        "a=f,t=f,f=32,s=1,v=1,i=5",
        "a=f,t=f,f=32,i=5",
        "a=f,t=f,f=100,s=0,v=0,i=5",
    ] {
        let mut rig = Rig::asking();
        let path = rig.png("frame-asks.png");
        rig.feed(b"\x1b_Ga=t,t=d,f=32,s=1,v=1,i=5,q=2;AAAAAA==\x1b\\");
        rig.replies();

        rig.feed(&file_command(keys, &path));

        assert_eq!(rig.requests().len(), 1, "{keys}");
    }
}

#[test]
fn an_inline_transmit_is_never_asked_about() {
    let mut rig = Rig::asking();

    rig.feed(b"\x1b_Ga=T,t=d,f=32,s=1,v=1,i=7;AAAAAA==\x1b\\");

    assert_eq!(rig.requests().len(), 0);
    assert_eq!(rig.replies(), ok(7));
    assert!(rig.stored(7));
}

// ---------------------------------------------------------------------------
// Timeout
// ---------------------------------------------------------------------------

#[test]
fn an_unanswered_request_is_refused_for_that_request_alone_after_its_time() {
    let mut rig = Rig::asking();
    let path = rig.png("late.png");
    rig.feed(&cat(&[&transmit_file(&path, 7, ""), DA1]));
    let id = rig.sole_request();
    let remaining = rig.emu.time_until_image_consent_expires();
    assert!(
        remaining.is_some_and(|left| left > Duration::from_secs(25)),
        "about thirty seconds are left: {remaining:?}"
    );

    rig.emu
        .expire_image_consent_at(Instant::now() + Duration::from_secs(20));
    assert_eq!(rig.hold(), InputHold::Held, "not before its time");
    assert_eq!(rig.replies().len(), 0);

    rig.emu
        .expire_image_consent_at(Instant::now() + Duration::from_secs(31));

    assert_eq!(
        rig.window_commands(),
        vec![
            WindowManipulation::WithdrawConsent(id),
            WindowManipulation::KittyFileImagesRefused(ImageRefusalNotice::TimedOut),
        ],
        "the prompt is taken back and the user is told"
    );
    let replies = rig.replies();
    let expected = failure(7);
    assert!(replies.starts_with(&expected), "{replies:?}");
    assert!(
        replies[expected.len()..].starts_with(b"\x1b[?"),
        "the output behind it resumed: {replies:?}"
    );
    assert_eq!(rig.hold(), InputHold::Flowing);
    assert_eq!(rig.emu.time_until_image_consent_expires(), None);
    assert!(!rig.stored(7));

    rig.feed(&transmit_file(&path, 8, ""));
    assert_eq!(rig.requests().len(), 1, "a timeout is not a denial");
}

#[test]
fn a_late_answer_after_the_timeout_is_ignored() {
    let mut rig = Rig::asking();
    let path = rig.png("later.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let id = rig.sole_request();
    rig.emu
        .expire_image_consent_at(Instant::now() + Duration::from_secs(31));
    let _ = rig.replies();

    rig.decide(id, ConsentDecision::Allowed);

    assert_eq!(rig.replies().len(), 0);
    assert!(!rig.stored(7));
}

#[test]
fn no_request_means_no_deadline() {
    let rig = Rig::asking();
    assert_eq!(rig.emu.time_until_image_consent_expires(), None);
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

#[test]
fn a_query_for_a_host_medium_is_refused_at_once_without_a_prompt_or_a_hold() {
    let mut rig = Rig::asking();
    let path = rig.png("probe.png");
    let query = format!(
        "\x1b_Ga=q,t=f,f=100,i=31;{}\x1b\\",
        base64::encode(path_text(&path).as_bytes())
    );

    rig.feed(&cat(&[query.as_bytes(), DA1]));

    let replies = rig.replies();
    let expected = failure(31);
    assert!(replies.starts_with(&expected), "{replies:?}");
    assert!(replies[expected.len()..].starts_with(b"\x1b[?"));
    assert_eq!(rig.requests().len(), 0);
    assert_eq!(rig.hold(), InputHold::Flowing);
    assert!(path.exists());
}

#[test]
fn a_query_for_a_host_medium_reads_once_the_pane_is_granted() {
    let mut rig = Rig::asking();
    let path = rig.png("probe-granted.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let id = rig.sole_request();
    rig.decide(id, ConsentDecision::AllowedForSession);
    let _ = rig.replies();

    let query = format!(
        "\x1b_Ga=q,t=f,f=100,i=31;{}\x1b\\",
        base64::encode(path_text(&path).as_bytes())
    );
    rig.feed(query.as_bytes());

    assert_eq!(rig.replies(), ok(31));
    assert_eq!(rig.requests().len(), 0);
}

#[test]
fn a_query_after_a_deny_is_refused_like_any_other_probe() {
    let mut rig = Rig::asking();
    let path = rig.png("probe-denied.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let id = rig.sole_request();
    rig.decide(id, ConsentDecision::Denied);
    let _ = rig.replies();

    let query = format!(
        "\x1b_Ga=q,t=f,f=100,i=31;{}\x1b\\",
        base64::encode(path_text(&path).as_bytes())
    );
    rig.feed(query.as_bytes());

    assert_eq!(rig.replies(), failure(31));
}

// ---------------------------------------------------------------------------
// Deleting media
// ---------------------------------------------------------------------------

#[test]
fn a_marked_temp_file_is_deleted_only_after_the_allow() {
    let mut rig = Rig::asking();
    let guard = marked_png("consent");
    let path = guard.to_path_buf();
    let command = format!(
        "\x1b_Ga=T,t=t,f=100,i=7;{}\x1b\\",
        base64::encode(path_text(&path).as_bytes())
    );

    rig.feed(command.as_bytes());
    let requests = rig.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].1,
        ConsentProtocol::image_file(ImageFileMedium::TempFile, path_text(&path))
    );
    assert!(path.exists(), "still there while the user is asked");

    rig.decide(requests[0].0, ConsentDecision::Allowed);

    assert!(rig.stored(7));
    assert!(!path.exists(), "removed once it was read");
}

#[test]
fn one_allow_does_not_cover_a_second_command_released_in_the_same_batch() {
    let mut rig = Rig::asking();
    let first = rig.png("batch-first.png");
    let guard = marked_png("batch");
    let second = guard.to_path_buf();
    let both = format!(
        "\x1b_Ga=T,t=f,f=100,i=7;{}\x1b\\\x1b_Ga=T,t=t,f=100,i=8;{}\x1b\\",
        base64::encode(path_text(&first).as_bytes()),
        base64::encode(path_text(&second).as_bytes()),
    );
    rig.feed(both.as_bytes());
    let id = rig.sole_request();

    rig.decide(id, ConsentDecision::Allowed);

    assert!(rig.stored(7), "the answered command ran");
    assert!(!rig.stored(8), "the second one did not borrow the allow");
    assert!(second.exists(), "its file was not read or deleted");
    let next = rig.sole_request();
    assert_ne!(next, id, "it asks for itself");
    rig.decide(next, ConsentDecision::Allowed);
    assert!(rig.stored(8));
    assert!(!second.exists());
}

#[test]
fn a_denied_temp_file_is_left_alone() {
    let mut rig = Rig::asking();
    let guard = marked_png("denied");
    let path = guard.to_path_buf();
    let command = format!(
        "\x1b_Ga=T,t=t,f=100,i=7;{}\x1b\\",
        base64::encode(path_text(&path).as_bytes())
    );

    rig.feed(command.as_bytes());
    let id = rig.sole_request();
    rig.decide(id, ConsentDecision::Denied);

    assert!(path.exists(), "a refused t=t deletes nothing");
}

// ---------------------------------------------------------------------------
// Policy change while waiting
// ---------------------------------------------------------------------------

#[test]
fn allowing_the_policy_while_a_request_waits_runs_it_and_takes_the_prompt_back() {
    let mut rig = Rig::asking();
    let path = rig.png("now-allowed.png");
    rig.feed(&cat(&[&transmit_file(&path, 7, ""), DA1]));
    let id = rig.sole_request();

    rig.set_policy(KittyFileTransmission::Allowed);

    assert_eq!(
        rig.window_commands(),
        vec![WindowManipulation::WithdrawConsent(id)]
    );
    let replies = rig.replies();
    assert!(replies.starts_with(&ok(7)), "{replies:?}");
    assert!(rig.stored(7));
    assert_eq!(rig.hold(), InputHold::Flowing);
}

#[test]
fn refusing_the_policy_while_a_request_waits_refuses_it_and_takes_the_prompt_back() {
    let mut rig = Rig::asking();
    let path = rig.png("now-refused.png");
    rig.feed(&cat(&[&transmit_file(&path, 7, ""), DA1]));
    let id = rig.sole_request();

    rig.set_policy(KittyFileTransmission::Refused);

    assert_eq!(
        rig.window_commands(),
        vec![
            WindowManipulation::WithdrawConsent(id),
            WindowManipulation::KittyFileImagesRefused(ImageRefusalNotice::Blocked),
        ]
    );
    let replies = rig.replies();
    let expected = failure(7);
    assert!(replies.starts_with(&expected), "{replies:?}");
    assert!(replies[expected.len()..].starts_with(b"\x1b[?"));
    assert!(!rig.stored(7));
    assert_eq!(rig.hold(), InputHold::Flowing);
}

// ---------------------------------------------------------------------------
// The pane's program ends
// ---------------------------------------------------------------------------

#[test]
fn a_pane_that_ends_while_a_request_waits_takes_the_prompt_back_without_a_reply() {
    let mut rig = Rig::asking();
    let path = rig.png("exit.png");
    rig.feed(&cat(&[&transmit_file(&path, 7, ""), b"Z", DA1]));
    let id = rig.sole_request();

    rig.emu.finish_deferred_output();

    assert_eq!(
        rig.window_commands(),
        vec![WindowManipulation::WithdrawConsent(id)]
    );
    let replies = rig.replies();
    assert!(
        replies.starts_with(b"\x1b[?"),
        "only the DA1 is answered: {replies:?}"
    );
    assert!(!replies.windows(4).any(|w| w == b"EBAD"), "{replies:?}");
    assert_eq!(rig.hold(), InputHold::Flowing);
    assert!(!rig.emu.has_deferred_output());
    assert!(!rig.stored(7));

    rig.feed(&transmit_file(&path, 8, ""));
    assert_eq!(
        rig.window_commands(),
        vec![],
        "no one is left to ask, and nobody denied anything, so no notice"
    );
    assert_eq!(rig.replies(), failure(8));
    assert_eq!(rig.hold(), InputHold::Flowing);
}

#[test]
fn a_transmit_held_behind_a_request_when_the_program_ends_is_refused_without_a_notice() {
    let mut rig = Rig::asking();
    let path = rig.png("exit-held.png");
    rig.feed(&cat(&[
        &transmit_file(&path, 7, ""),
        &transmit_file(&path, 8, ""),
    ]));
    let id = rig.sole_request();

    rig.emu.finish_deferred_output();

    assert_eq!(
        rig.window_commands(),
        vec![WindowManipulation::WithdrawConsent(id)],
        "the prompt goes, and the held command raises no notice"
    );
    assert_eq!(
        rig.replies(),
        failure(8),
        "only the held command is answered"
    );
    assert!(!rig.stored(7));
    assert!(!rig.stored(8));
    assert_eq!(rig.hold(), InputHold::Flowing);
}

#[test]
fn a_user_deny_before_the_program_ends_keeps_its_notice() {
    let mut rig = Rig::asking();
    let path = rig.png("deny-then-exit.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let id = rig.sole_request();
    rig.decide(id, ConsentDecision::Denied);
    assert_eq!(rig.notices(), vec![ImageRefusalNotice::UserDenied]);

    rig.emu.finish_deferred_output();
    rig.feed(&transmit_file(&path, 8, ""));

    assert_eq!(rig.window_commands(), vec![], "one notice per pane");
    assert_eq!(rig.replies(), [failure(7), failure(8)].concat());
}

#[test]
fn a_pane_that_ends_with_a_grant_still_reads() {
    let mut rig = Rig::asking();
    let path = rig.png("exit-granted.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let id = rig.sole_request();
    rig.decide(id, ConsentDecision::AllowedForSession);
    let _ = rig.replies();

    rig.emu.finish_deferred_output();
    rig.feed(&transmit_file(&path, 8, ""));

    assert_eq!(rig.replies(), ok(8));
}

// ---------------------------------------------------------------------------
// Chunked transmission and animation frames
// ---------------------------------------------------------------------------

#[test]
fn a_chunked_file_transmission_waits_at_its_final_chunk() {
    let mut rig = Rig::asking();
    let path = rig.png("chunked.png");
    let encoded = base64::encode(path_text(&path).as_bytes());
    let split = (encoded.len() / 8) * 4;
    let (first, rest) = encoded.split_at(split);
    let first_chunk = format!("\x1b_Ga=T,t=f,f=100,i=7,m=1;{first}\x1b\\");
    let last_chunk = format!("\x1b_Gm=0;{rest}\x1b\\");

    rig.feed(first_chunk.as_bytes());
    assert!(rig.requests().is_empty(), "nothing to ask about yet");
    assert_eq!(rig.hold(), InputHold::Flowing);

    rig.feed(&cat(&[last_chunk.as_bytes(), DA1]));
    let id = rig.sole_request();
    assert_eq!(rig.hold(), InputHold::Held);
    assert_eq!(rig.replies().len(), 0);

    rig.decide(id, ConsentDecision::Allowed);

    let replies = rig.replies();
    assert!(replies.starts_with(&ok(7)), "{replies:?}");
    assert!(rig.stored(7));
}

#[test]
fn an_animation_frame_from_a_file_waits_and_is_added_on_an_allow() {
    let mut rig = Rig::asking();
    let path = rig.png("frame.png");
    rig.feed(b"\x1b_Ga=t,t=d,f=32,s=1,v=1,i=9;AAAAAA==\x1b\\");
    let _ = rig.replies();
    let frames = |rig: &Rig| {
        rig.emu
            .internal
            .handler
            .buffer()
            .image_store()
            .get(9)
            .map_or(0, freminal_buffer::image_store::InlineImage::frame_count)
    };
    let before = frames(&rig);
    let command = format!(
        "\x1b_Ga=f,t=f,f=100,i=9;{}\x1b\\",
        base64::encode(path_text(&path).as_bytes())
    );

    rig.feed(command.as_bytes());
    let id = rig.sole_request();
    assert_eq!(frames(&rig), before, "no frame before the allow");
    assert_eq!(rig.hold(), InputHold::Held);

    rig.decide(id, ConsentDecision::Allowed);

    assert_eq!(frames(&rig), before + 1, "the frame was added");
    assert_eq!(rig.hold(), InputHold::Flowing);
}

// ---------------------------------------------------------------------------
// The refusal notice
// ---------------------------------------------------------------------------

#[test]
fn a_deny_policy_refusal_tells_the_user_once_for_the_pane() {
    let mut rig = Rig::with(KittyFileTransmission::Refused);
    let path = rig.png("notice-deny.png");

    rig.feed(&transmit_file(&path, 7, ""));
    assert_eq!(rig.notices(), vec![ImageRefusalNotice::Blocked]);

    for n in 8..12 {
        rig.feed(&transmit_file(&path, n, ""));
        let _ = rig.replies();
        assert_eq!(rig.notices(), vec![], "no second notice for image {n}");
    }
}

#[test]
fn a_user_deny_and_the_sticky_refusals_after_it_raise_one_notice() {
    let mut rig = Rig::asking();
    let path = rig.png("notice-user.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let id = rig.sole_request();

    rig.decide(id, ConsentDecision::Denied);
    assert_eq!(rig.notices(), vec![ImageRefusalNotice::UserDenied]);

    rig.feed(&transmit_file(&path, 8, ""));
    rig.feed(&transmit_file(&path, 9, ""));
    assert_eq!(rig.notices(), vec![]);
}

#[test]
fn an_unanswered_first_request_raises_the_timed_out_notice_and_no_other_after_it() {
    let mut rig = Rig::asking();
    let path = rig.png("notice-timeout.png");
    rig.feed(&transmit_file(&path, 7, ""));
    let _ = rig.sole_request();

    rig.emu
        .expire_image_consent_at(Instant::now() + Duration::from_secs(31));
    assert_eq!(rig.notices(), vec![ImageRefusalNotice::TimedOut]);
    let _ = rig.replies();

    rig.feed(&transmit_file(&path, 8, ""));
    let id = rig.sole_request();
    rig.decide(id, ConsentDecision::Denied);
    assert_eq!(rig.notices(), vec![], "the pane has been told once");
}

#[test]
fn the_notice_is_raised_even_when_the_program_asked_for_silence() {
    let mut rig = Rig::with(KittyFileTransmission::Refused);
    let path = rig.png("notice-quiet.png");

    rig.feed(&transmit_file(&path, 7, ",q=2"));

    assert_eq!(rig.replies(), Vec::<u8>::new());
    assert_eq!(rig.notices(), vec![ImageRefusalNotice::Blocked]);
}

#[test]
fn a_refusal_nobody_was_asked_about_raises_no_notice_and_keeps_the_latch() {
    for reason in [
        ConsentNotAsked::PromptQueueFull,
        ConsentNotAsked::ReportBudgetFull,
    ] {
        let mut rig = Rig::asking();
        let path = rig.png("notice-not-asked.png");
        rig.feed(&cat(&[&transmit_file(&path, 7, ""), DA1]));
        let id = rig.sole_request();

        rig.answer(id, ConsentAnswer::NotAsked(reason));

        assert!(rig.replies().starts_with(&failure(7)), "{reason:?}");
        assert_eq!(rig.notices(), vec![], "{reason:?}: the user saw no prompt");

        // The latch was not used up: the first user denial still tells them.
        rig.feed(&transmit_file(&path, 8, ""));
        let id = rig.sole_request();
        rig.decide(id, ConsentDecision::Denied);
        assert_eq!(
            rig.notices(),
            vec![ImageRefusalNotice::UserDenied],
            "{reason:?}"
        );
    }
}

#[test]
fn a_full_consent_registry_raises_no_notice() {
    let mut rig = Rig::asking();
    let path = rig.png("notice-full.png");
    for n in 0..MAX_PENDING_CONSENTS {
        let n = u64::try_from(n).unwrap_or_default();
        let made = rig.emu.internal.handler.request_consent(
            ConsentProtocol::file_send(),
            SessionChoice::NotOffered,
            ProtocolOwner::FileTransfer(SessionKey::new(n)),
        );
        assert!(made.is_ok());
    }
    let _ = rig.emu.internal.handler.take_window_commands();

    rig.feed(&transmit_file(&path, 7, ""));

    assert_eq!(rig.replies(), failure(7));
    assert_eq!(rig.notices(), vec![]);
}

#[test]
fn a_refused_probe_raises_no_notice() {
    for policy in [KittyFileTransmission::Refused, KittyFileTransmission::Ask] {
        let mut rig = Rig::with(policy);
        let path = rig.png("notice-probe.png");
        let query = format!(
            "\x1b_Ga=q,t=f,f=100,i=31;{}\x1b\\",
            base64::encode(path_text(&path).as_bytes())
        );

        rig.feed(query.as_bytes());

        assert_eq!(rig.replies(), failure(31), "{policy:?}");
        assert_eq!(rig.notices(), vec![], "{policy:?}");
    }
}

#[test]
fn a_probe_does_not_use_up_the_notice() {
    let mut rig = Rig::with(KittyFileTransmission::Refused);
    let path = rig.png("notice-probe-first.png");
    let query = format!(
        "\x1b_Ga=q,t=f,f=100,i=31;{}\x1b\\",
        base64::encode(path_text(&path).as_bytes())
    );
    rig.feed(query.as_bytes());

    rig.feed(&transmit_file(&path, 7, ""));

    assert_eq!(rig.notices(), vec![ImageRefusalNotice::Blocked]);
}

#[test]
fn an_over_long_path_raises_no_notice() {
    let mut rig = Rig::asking();
    let long = "/".to_owned() + &"a".repeat(5000);
    let command = format!(
        "\x1b_Ga=T,t=f,f=100,i=7;{}\x1b\\",
        base64::encode(long.as_bytes())
    );

    rig.feed(command.as_bytes());

    assert_eq!(rig.replies(), failure(7));
    assert_eq!(rig.notices(), vec![]);
}

#[test]
fn the_notice_is_not_raised_again_after_a_reset_or_a_policy_change() {
    let mut rig = Rig::with(KittyFileTransmission::Refused);
    let path = rig.png("notice-latch.png");
    rig.feed(&transmit_file(&path, 7, ""));
    assert_eq!(rig.notices(), vec![ImageRefusalNotice::Blocked]);

    for reset in [RIS, DECSTR] {
        rig.feed(reset);
        rig.feed(&transmit_file(&path, 8, ""));
        assert_eq!(
            rig.notices(),
            vec![],
            "{reset:?} does not re-arm the notice"
        );
    }

    rig.set_policy(KittyFileTransmission::Ask);
    rig.set_policy(KittyFileTransmission::Refused);
    rig.feed(&transmit_file(&path, 9, ""));
    assert_eq!(rig.notices(), vec![], "a policy change does not re-arm it");
}

#[test]
fn an_allowed_request_raises_no_notice() {
    let mut rig = Rig::with(KittyFileTransmission::Allowed);
    let path = rig.png("notice-allowed.png");

    rig.feed(&transmit_file(&path, 7, ""));

    assert_eq!(rig.notices(), vec![]);
}

// ---------------------------------------------------------------------------
// tmux passthrough
// ---------------------------------------------------------------------------

/// `inner` wrapped as tmux does: `ESC P tmux; <ESC-doubled inner> ESC \`.
fn tmux_wrap(inner: &[u8]) -> Vec<u8> {
    let mut out = b"\x1bPtmux;".to_vec();
    for &byte in inner {
        if byte == 0x1b {
            out.push(0x1b);
        }
        out.push(byte);
    }
    out.extend_from_slice(b"\x1b\\");
    out
}

#[test]
fn a_transmit_through_tmux_passthrough_asks_and_holds_the_output_behind_it() {
    let mut rig = Rig::asking();
    let path = rig.png("tmux.png");
    rig.feed(&cat(&[&tmux_wrap(&transmit_file(&path, 7, "")), DA1]));

    let requests = rig.requests();
    assert_eq!(requests.len(), 1, "one prompt: {requests:?}");
    assert_eq!(
        requests[0].1,
        ConsentProtocol::image_file(ImageFileMedium::File, path_text(&path))
    );
    assert_eq!(rig.replies(), Vec::<u8>::new(), "the DA1 waits too");
    assert_eq!(rig.hold(), InputHold::Held);
    assert!(!rig.stored(7));

    rig.decide(requests[0].0, ConsentDecision::Allowed);

    let replies = rig.replies();
    assert!(replies.starts_with(&ok(7)), "{replies:?}");
    assert!(replies[ok(7).len()..].starts_with(b"\x1b[?"), "{replies:?}");
    assert!(rig.stored(7));
    assert_eq!(rig.hold(), InputHold::Flowing);
}

#[test]
fn two_commands_in_one_tmux_wrapper_are_held_one_at_a_time() {
    let mut rig = Rig::asking();
    let path = rig.png("tmux-two.png");
    let both = cat(&[&transmit_file(&path, 7, ""), &transmit_file(&path, 8, "")]);
    rig.feed(&tmux_wrap(&both));

    let first = rig.sole_request();
    assert!(!rig.stored(7));
    assert!(!rig.stored(8));

    rig.decide(first, ConsentDecision::Allowed);

    assert!(rig.stored(7), "the answered command ran");
    assert!(!rig.stored(8), "the one behind it did not borrow the allow");
    let second = rig.sole_request();
    assert_eq!(rig.hold(), InputHold::Held);

    rig.decide(second, ConsentDecision::Denied);
    assert!(!rig.stored(8));
    assert_eq!(rig.hold(), InputHold::Flowing);
}
