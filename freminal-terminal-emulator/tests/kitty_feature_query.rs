// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! End-to-end tests for the kitty graphics feature query (`a=q` with `e=`).
//!
//! Each test feeds raw APC bytes through `TerminalState::handle_incoming_data`
//! and compares the exact bytes written back to the PTY. The expected replies
//! are literal strings on purpose: a helper that built them would repeat the
//! production logic and could not catch a regression in it.

use crossbeam_channel::Receiver;
use freminal_common::buffer_states::modes::s8c1t::S8c1t;
use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

/// A state whose host refuses (`Refused`) or allows (`Allowed`) file media,
/// and the PTY write receiver.
fn make_state(files: KittyFileTransmission) -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.handler.set_host_capabilities(HostCapabilities {
        kitty_file_transmission: files,
        ..HostCapabilities::default()
    });
    (state, rx)
}

/// Drain every `PtyWrite::Write` currently queued and concatenate the bytes.
fn drain(rx: &Receiver<PtyWrite>) -> Vec<u8> {
    let mut buf = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        if let PtyWrite::Write(bytes) = msg {
            buf.extend_from_slice(&bytes);
        }
    }
    buf
}

/// `ESC _ G <control> ; <payload> ESC \`
fn apc(control: &str, payload: &str) -> Vec<u8> {
    format!("\x1b_G{control};{payload}\x1b\\").into_bytes()
}

/// The 7-bit framed reply carrying `body` (the part after `G`).
fn reply(body: &str) -> Vec<u8> {
    format!("\x1b_G{body}\x1b\\").into_bytes()
}

/// Feed one command and return the bytes the terminal answered.
fn answer(state: &mut TerminalState, rx: &Receiver<PtyWrite>, control: &str) -> Vec<u8> {
    state.handle_incoming_data(&apc(control, ""));
    drain(rx)
}

/// Feed one command to a fresh host that refuses file media.
fn answer_refusing(control: &str) -> Vec<u8> {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);
    answer(&mut state, &rx, control)
}

#[test]
fn spec_example_placeholder_and_cursor_policy_replies_exactly() {
    assert_eq!(
        answer_refusing("a=q,i=31,e=T,U=1,C=1"),
        reply("i=31,e=T,C=1,U=1;OK")
    );
}

#[test]
fn spec_example_animation_frame_reports_r_and_overwrite_mode() {
    assert_eq!(
        answer_refusing("a=q,i=31,e=f,r=1,X=1"),
        reply("i=31,e=f,X=1,r=1;OK")
    );
}

#[test]
fn indexed_formats_are_reported_for_loads_and_not_for_frames() {
    assert_eq!(
        answer_refusing("a=q,i=31,e=t,f=8"),
        reply("i=31,e=t,f=8;OK")
    );
    assert_eq!(
        answer_refusing("a=q,i=31,e=T,f=16"),
        reply("i=31,e=T,f=16;OK")
    );
    assert_eq!(answer_refusing("a=q,i=31,e=f,f=8"), reply("i=31,e=f;OK"));
    assert_eq!(answer_refusing("a=q,i=31,e=f,f=16"), reply("i=31,e=f;OK"));
    assert_eq!(
        answer_refusing("a=q,i=31,e=f,f=24"),
        reply("i=31,e=f,f=24;OK")
    );
}

#[test]
fn z_is_signed_for_frames_animation_and_placements() {
    assert_eq!(
        answer_refusing("a=q,i=31,e=f,z=-1"),
        reply("i=31,e=f,z=-1;OK")
    );
    assert_eq!(
        answer_refusing("a=q,i=31,e=a,z=-1"),
        reply("i=31,e=a,z=-1;OK")
    );
    assert_eq!(
        answer_refusing("a=q,i=31,e=T,z=-1"),
        reply("i=31,e=T,z=-1;OK")
    );
    assert_eq!(
        answer_refusing("a=q,i=31,e=p,z=-1"),
        reply("i=31,e=p,z=-1;OK")
    );
}

#[test]
fn a_placement_z_is_reported_in_every_layer_and_at_the_extremes() {
    for z in ["-1073741825", "-1073741824", "-5", "-1", "3", "2147483647"] {
        for target in ["T", "p"] {
            assert_eq!(
                answer_refusing(&format!("a=q,i=31,e={target},z={z}")),
                reply(&format!("i=31,e={target},z={z};OK")),
                "z={z} for e={target}"
            );
        }
    }
    assert_eq!(
        answer_refusing("a=q,i=31,e=p,z=-2147483648"),
        reply("i=31,e=p,z=-2147483648;OK"),
        "the lowest z is reported"
    );
}

#[test]
fn a_placement_z_of_zero_is_the_default_and_is_not_reported() {
    for target in ["T", "p"] {
        assert_eq!(
            answer_refusing(&format!("a=q,i=31,e={target},z=0")),
            reply(&format!("i=31,e={target};OK")),
            "z=0 for e={target}"
        );
    }
}

#[test]
fn host_media_are_omitted_while_refused_and_reported_while_allowed() {
    for target in ["t", "T", "q", "f"] {
        for medium in ["f", "t", "s"] {
            let control = format!("a=q,i=31,e={target},t={medium}");

            let (mut refusing, rx) = make_state(KittyFileTransmission::Refused);
            assert_eq!(
                answer(&mut refusing, &rx, &control),
                reply(&format!("i=31,e={target};OK")),
                "t={medium} for e={target} with file media refused"
            );

            let (mut allowing, rx) = make_state(KittyFileTransmission::Allowed);
            assert_eq!(
                answer(&mut allowing, &rx, &control),
                reply(&format!("i=31,e={target},t={medium};OK")),
                "t={medium} for e={target} with file media allowed"
            );
        }
    }
}

#[test]
fn host_media_are_withheld_while_the_user_is_asked() {
    for target in ["t", "T", "q", "f"] {
        for medium in ["f", "t", "s"] {
            let (mut asking, rx) = make_state(KittyFileTransmission::Ask);
            assert_eq!(
                answer(&mut asking, &rx, &format!("a=q,i=31,e={target},t={medium}")),
                reply(&format!("i=31,e={target};OK")),
                "t={medium} for e={target} with the user asked"
            );
        }
    }
}

#[test]
fn default_valued_keys_are_omitted_even_when_sent() {
    let (mut state, rx) = make_state(KittyFileTransmission::Allowed);
    assert_eq!(
        answer(&mut state, &rx, "a=q,i=31,e=T,t=d,f=32,x=0,C=0,U=0,N=0"),
        reply("i=31,e=T;OK")
    );
}

#[test]
fn usage_hint_is_reported_as_one_for_loads_and_never_for_put() {
    for target in ["t", "T", "q", "f"] {
        assert_eq!(
            answer_refusing(&format!("a=q,i=31,e={target},N=1")),
            reply(&format!("i=31,e={target},N=1;OK"))
        );
        assert_eq!(
            answer_refusing(&format!("a=q,i=31,e={target},N=2")),
            reply(&format!("i=31,e={target};OK")),
            "N=2 is not a defined hint"
        );
    }
    assert_eq!(answer_refusing("a=q,i=31,e=p,N=1"), reply("i=31,e=p;OK"));
}

#[test]
fn flag_keys_are_reported_only_when_sent_as_exactly_one() {
    assert_eq!(
        answer_refusing("a=q,i=31,e=T,N=3,C=2,U=2"),
        reply("i=31,e=T;OK")
    );
    assert_eq!(
        answer_refusing("a=q,i=31,e=T,N=1,C=1,U=1"),
        reply("i=31,e=T,C=1,N=1,U=1;OK")
    );
    assert_eq!(answer_refusing("a=q,i=31,e=f,X=2"), reply("i=31,e=f;OK"));
}

#[test]
fn an_unknown_action_letter_is_answered_without_e() {
    assert_eq!(answer_refusing("a=q,i=31,e=z,s=1,U=1"), reply("i=31;OK"));
}

#[test]
fn a_non_letter_target_drops_the_command_silently() {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);
    assert_eq!(answer(&mut state, &rx, "a=q,i=31,e=1"), Vec::<u8>::new());
    assert_eq!(answer(&mut state, &rx, "a=q,i=31,e=%"), Vec::<u8>::new());
}

#[test]
fn a_feature_query_needs_an_image_id() {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);
    assert_eq!(
        answer(&mut state, &rx, "a=q,I=7,e=T"),
        Vec::<u8>::new(),
        "an image number alone is not answered"
    );
    assert_eq!(
        answer(&mut state, &rx, "a=q,e=T"),
        Vec::<u8>::new(),
        "neither id is not answered"
    );
    assert_eq!(
        answer(&mut state, &rx, "a=q,i=0,e=T"),
        Vec::<u8>::new(),
        "i=0 means no id"
    );
}

#[test]
fn both_an_image_id_and_number_is_the_einval_reply_not_a_feature_reply() {
    assert_eq!(
        answer_refusing("a=q,i=31,I=7,e=T"),
        reply("i=31,I=7;EINVAL:image id and image number both given")
    );
}

#[test]
fn quiet_suppresses_the_ok_reply() {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);
    assert_eq!(
        answer(&mut state, &rx, "a=q,i=31,e=T,q=1"),
        Vec::<u8>::new()
    );
    assert_eq!(
        answer(&mut state, &rx, "a=q,i=31,e=T,q=2"),
        Vec::<u8>::new()
    );
    assert_eq!(
        answer(&mut state, &rx, "a=q,i=31,e=T"),
        reply("i=31,e=T;OK"),
        "without q the same query is answered"
    );
}

#[test]
fn the_payload_is_ignored_and_nothing_is_stored() {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);
    // A valid 1x1 RGBA payload, and then bytes that are not an image at all.
    for payload in ["AAAAAA==", "c2VjcmV0"] {
        state.handle_incoming_data(&apc("a=q,i=31,e=T,s=1,v=1", payload));
        assert_eq!(drain(&rx), reply("i=31,e=T,s=1,v=1;OK"));
    }
    assert!(state.handler.buffer().image_store().is_empty());
    assert!(state.handler.buffer().placements().is_empty());
}

#[test]
fn a_feature_query_never_replaces_an_existing_image() {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);
    state.handle_incoming_data(&apc("a=t,i=31,f=32,s=1,v=1", "AAAAAA=="));
    assert_eq!(drain(&rx), reply("i=31;OK"));
    assert_eq!(state.handler.buffer().image_store().len(), 1);

    assert_eq!(
        answer(&mut state, &rx, "a=q,i=31,e=t"),
        reply("i=31,e=t;OK")
    );
    assert_eq!(state.handler.buffer().image_store().len(), 1);
    assert!(state.handler.buffer().image_store().get(31).is_some());
}

#[test]
fn a_feature_query_in_the_middle_of_a_chunked_transfer_leaves_it_intact() {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);

    // A 1x1 RGBA image (4 bytes) in two chunks: 3 bytes, then 1.
    state.handle_incoming_data(&apc("a=t,i=5,f=32,s=1,v=1,m=1", "AAAA"));
    assert_eq!(drain(&rx), Vec::<u8>::new(), "no reply to a first chunk");

    assert_eq!(
        answer(&mut state, &rx, "a=q,i=31,e=T,U=1,m=1"),
        reply("i=31,e=T,U=1;OK")
    );
    assert!(
        state.handler.buffer().image_store().is_empty(),
        "nothing is stored before the final chunk"
    );

    state.handle_incoming_data(&apc("m=0", "AA=="));
    assert_eq!(drain(&rx), reply("i=5;OK"), "the transfer still completes");
    let stored = state.handler.buffer().image_store().get(5).unwrap();
    assert_eq!(stored.pixels.len(), 4);
}

#[test]
fn a_continuation_chunk_with_ignored_keys_still_continues_the_transfer() {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);
    state.handle_incoming_data(&apc("a=t,i=5,f=32,s=1,v=1,m=1", "AAAA"));
    assert_eq!(drain(&rx), Vec::<u8>::new());

    // `N=2` has no defined bit and `e=` means nothing to a transmit, so
    // neither makes the chunk a new command.
    state.handle_incoming_data(&apc("m=0,N=2,e=T", "AA=="));
    assert_eq!(drain(&rx), reply("i=5;OK"));
    assert!(state.handler.buffer().image_store().get(5).is_some());
}

#[test]
fn a_feature_query_with_more_data_does_not_start_a_transfer() {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);
    assert_eq!(
        answer(&mut state, &rx, "a=q,i=31,e=t,m=1"),
        reply("i=31,e=t;OK")
    );

    state.handle_incoming_data(&apc("a=t,i=6,f=32,s=1,v=1", "AAAAAA=="));
    assert_eq!(drain(&rx), reply("i=6;OK"));
    assert!(state.handler.buffer().image_store().get(6).is_some());
}

#[test]
fn e_on_a_transmit_is_ignored_and_the_image_is_stored() {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);
    state.handle_incoming_data(&apc("a=t,i=7,e=T,f=32,s=1,v=1", "AAAAAA=="));
    assert_eq!(drain(&rx), reply("i=7;OK"));
    assert!(state.handler.buffer().image_store().get(7).is_some());
}

#[test]
fn e_on_a_transmit_with_an_unknown_letter_is_ignored_too() {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);
    state.handle_incoming_data(&apc("a=t,i=8,e=z,f=32,s=1,v=1", "AAAAAA=="));
    assert_eq!(drain(&rx), reply("i=8;OK"));
    assert!(state.handler.buffer().image_store().get(8).is_some());
}

#[test]
fn eight_bit_framing_uses_c1_apc_and_st() {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);
    state.handler.set_s8c1t_mode(S8c1t::EightBit);
    let bytes = answer(&mut state, &rx, "a=q,i=31,e=T,C=1");
    assert_eq!(bytes, b"\x9fGi=31,e=T,C=1;OK\x9c".to_vec());
    assert!(!bytes.contains(&0x1b), "an 8-bit reply carries no ESC");
}

#[test]
fn the_reply_precedes_a_following_da1_reply() {
    let (mut state, rx) = make_state(KittyFileTransmission::Refused);
    let mut input = apc("a=q,i=31,e=T", "");
    input.extend_from_slice(b"\x1b[c");
    state.handle_incoming_data(&input);

    let bytes = drain(&rx);
    let expected = reply("i=31,e=T;OK");
    assert!(
        bytes.starts_with(&expected),
        "the feature reply must come first, got {bytes:?}"
    );
    assert!(
        bytes.len() > expected.len(),
        "the DA1 reply must follow the feature reply"
    );
}
