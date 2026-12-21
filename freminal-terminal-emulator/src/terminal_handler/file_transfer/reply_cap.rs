// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The bound on the replies one session holds while its reader is not taking
//! them.
//!
//! A client that stops reading and keeps sending commands that are answered
//! with an error would otherwise grow its session's queue by about a reply per
//! command it writes. [`QueuedReplyCap`] counts the replies queued in answer
//! to client commands and the bytes they will write; a reply that would take
//! either over its bound ends the session (see `SessionReplies::push`).
//!
//! Replies a session produces itself as it streams (listing entries, file
//! data, signature and delta packets) are written as the pump takes them and
//! are never queued, so they are not counted here: their producers bound them.

/// The most replies a session holds, queued in answer to client commands,
/// while its reader is not taking them.
pub const MAX_QUEUED_REPLIES: usize = 1024;

/// The most bytes a session's queued replies may write, counted as each reply
/// is serialised (`5113;ac=...`, without the OSC framing).
pub const MAX_QUEUED_REPLY_BYTES: usize = 1 << 20;

/// A reply was refused because the session already holds as many replies, or
/// as many bytes of them, as it may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepliesFull;

/// How many replies a session has queued and how many bytes they write.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct QueuedReplyCap {
    items: usize,
    bytes: usize,
}

impl QueuedReplyCap {
    /// Account for one more reply of `bytes`, unless that would exceed
    /// [`MAX_QUEUED_REPLIES`] items or [`MAX_QUEUED_REPLY_BYTES`] bytes. Nothing
    /// is changed on an error.
    pub const fn charge(&mut self, bytes: usize) -> Result<(), RepliesFull> {
        let (Some(items), Some(total)) = (self.items.checked_add(1), self.bytes.checked_add(bytes))
        else {
            return Err(RepliesFull);
        };
        if items > MAX_QUEUED_REPLIES || total > MAX_QUEUED_REPLY_BYTES {
            return Err(RepliesFull);
        }
        self.items = items;
        self.bytes = total;
        Ok(())
    }

    /// Account for a queued reply of `old` bytes being replaced by one of
    /// `new`, unless that would exceed [`MAX_QUEUED_REPLY_BYTES`]. The count of
    /// replies is unchanged. Nothing is changed on an error.
    pub const fn replace(&mut self, old: usize, new: usize) -> Result<(), RepliesFull> {
        let total = self.bytes.saturating_sub(old);
        let Some(total) = total.checked_add(new) else {
            return Err(RepliesFull);
        };
        if total > MAX_QUEUED_REPLY_BYTES {
            return Err(RepliesFull);
        }
        self.bytes = total;
        Ok(())
    }

    /// A queued reply of `bytes` has been taken off the queue.
    pub const fn release(&mut self, bytes: usize) {
        self.items = self.items.saturating_sub(1);
        self.bytes = self.bytes.saturating_sub(bytes);
    }

    /// The replies queued and the bytes they write.
    #[cfg(test)]
    pub const fn totals(&self) -> (usize, usize) {
        (self.items, self.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_item_cap_admits_exactly_its_count() {
        let mut cap = QueuedReplyCap::default();
        for _ in 0..MAX_QUEUED_REPLIES - 1 {
            assert_eq!(cap.charge(1), Ok(()));
        }
        assert_eq!(cap.totals().0, 1023);
        assert_eq!(cap.charge(1), Ok(()), "the 1,024th fits");
        assert_eq!(cap.charge(1), Err(RepliesFull), "the 1,025th does not");
        assert_eq!(cap.totals().0, 1024, "a refusal changes nothing");
    }

    #[test]
    fn the_byte_cap_admits_exactly_its_total() {
        let mut under = QueuedReplyCap::default();
        assert_eq!(under.charge(MAX_QUEUED_REPLY_BYTES - 1), Ok(()));
        assert_eq!(under.charge(1), Ok(()), "exactly the cap fits");
        assert_eq!(under.charge(0), Ok(()), "a reply of no bytes adds none");

        let mut over = QueuedReplyCap::default();
        assert_eq!(over.charge(MAX_QUEUED_REPLY_BYTES), Ok(()));
        assert_eq!(over.charge(1), Err(RepliesFull), "one byte over does not");

        let mut single = QueuedReplyCap::default();
        assert_eq!(single.charge(MAX_QUEUED_REPLY_BYTES + 1), Err(RepliesFull));
    }

    #[test]
    fn releasing_a_reply_makes_room_for_one() {
        let mut cap = QueuedReplyCap::default();
        for _ in 0..MAX_QUEUED_REPLIES {
            assert_eq!(cap.charge(10), Ok(()));
        }
        assert_eq!(cap.charge(10), Err(RepliesFull));
        cap.release(10);
        assert_eq!(cap.charge(10), Ok(()));
    }

    #[test]
    fn a_replacement_is_held_to_the_byte_cap_and_not_counted() {
        let mut cap = QueuedReplyCap::default();
        assert_eq!(cap.charge(MAX_QUEUED_REPLY_BYTES - 5), Ok(()));
        assert_eq!(cap.charge(5), Ok(()));
        assert_eq!(cap.replace(5, 5), Ok(()));
        assert_eq!(cap.replace(5, 4), Ok(()));
        assert_eq!(cap.replace(4, 6), Err(RepliesFull), "one over");
        assert_eq!(cap.replace(4, 5), Ok(()), "back to the cap");
        assert_eq!(cap.totals().0, 2);
    }
    // ── the cap on a session's reply queue ─────────────────────────────────

    use std::time::Instant;

    use freminal_common::buffer_states::{
        consent::{ConsentAnswer, ConsentDecision},
        file_transfer::{FtError, FtReply, FtStatus, SafeString},
        window_manipulation::WindowManipulation,
    };
    use freminal_common::{
        host_capabilities::{FileTransferPolicy, HostCapabilities},
        pty_write::PtyWrite,
    };

    use crate::ansi_components::osc_file_transfer::parse_file_transfer;
    use crate::terminal_handler::{
        PacedSource, PacedStep, ProtocolOwner, PumpTrigger, SessionKey, TerminalHandler,
        file_transfer::session::SessionReplies,
    };

    fn safe(text: &str) -> SafeString {
        SafeString::new(text).expect("a safe string")
    }

    fn status(id: &str, fid: Option<&str>, status: FtStatus, size: Option<u64>) -> FtReply {
        FtReply::Status {
            id: safe(id),
            file_id: fid.map(safe),
            status,
            size,
            transmission: None,
            name: None,
        }
    }

    fn error_for(fid: &str) -> FtReply {
        status(
            "s",
            Some(fid),
            FtStatus::Error(FtError::DuplicateFileId),
            None,
        )
    }

    fn progress(fid: &str, size: u64) -> FtReply {
        status("s", Some(fid), FtStatus::Progress, Some(size))
    }

    fn written(reply: &FtReply) -> String {
        let mut text = String::new();
        reply.serialize_into(&mut text);
        text
    }

    /// Everything the pump takes from `replies`, one reply per element.
    fn drained(replies: &mut SessionReplies) -> Vec<String> {
        let mut out = Vec::new();
        loop {
            let mut text = String::new();
            match replies.next_chunk(&mut text) {
                PacedStep::Emitted => out.push(text),
                _ => return out,
            }
        }
    }

    /// A reply that writes exactly `len` bytes: a long name to get near, and a
    /// file id (one byte per character) for the last few.
    fn reply_of_len(len: usize) -> FtReply {
        let base = written(&status("s", Some("a"), FtStatus::Ok, None)).len();
        let mut reply = status("s", Some("a"), FtStatus::Ok, None);
        let mut room = len - base;
        if room > 255 {
            // `;n=` and four characters for every three bytes of name.
            let blocks = (room - 3 - 255).div_ceil(4);
            if let FtReply::Status { name, .. } = &mut reply {
                *name = Some("x".repeat(blocks * 3));
            }
            room -= 3 + blocks * 4;
        }
        if let FtReply::Status { file_id, .. } = &mut reply {
            *file_id = Some(safe(&"a".repeat(room + 1)));
        }
        assert_eq!(written(&reply).len(), len);
        reply
    }

    #[test]
    fn a_session_holds_1023_and_1024_replies_and_ends_at_the_1025th() {
        let mut replies = SessionReplies::new();
        for n in 0..MAX_QUEUED_REPLIES - 1 {
            assert_eq!(replies.push(error_for(&format!("f{n}"))), Ok(()));
        }
        assert_eq!(replies.queued_replies().0, 1023);
        assert_eq!(replies.push(error_for("f1023")), Ok(()), "the 1,024th");
        assert_eq!(replies.push(error_for("f1024")), Err(RepliesFull));
        assert_eq!(replies.queued_replies().0, 1024);

        let out = drained(&mut replies);
        assert_eq!(out.len(), 1024, "what was queued goes out");
        assert!(out[0].contains("fid=f0;") && out[1023].contains("fid=f1023;"));
        assert_eq!(replies.queued_replies(), (0, 0), "taking releases both");
    }

    #[test]
    fn once_a_reply_is_refused_no_smaller_one_slips_in_behind_it() {
        let mut replies = SessionReplies::new();
        assert_eq!(replies.push(reply_of_len(MAX_QUEUED_REPLY_BYTES)), Ok(()));
        assert_eq!(replies.push(error_for("f")), Err(RepliesFull));
        drained(&mut replies);
        assert_eq!(replies.queued_replies(), (0, 0));
        assert_eq!(
            replies.push(error_for("g")),
            Err(RepliesFull),
            "the source stays shut though it is empty again"
        );
    }

    #[test]
    fn the_byte_cap_admits_up_to_its_total_and_refuses_one_byte_more() {
        let first = 500_000;
        for (second, fits) in [
            (MAX_QUEUED_REPLY_BYTES - first - 1, true),
            (MAX_QUEUED_REPLY_BYTES - first, true),
            (MAX_QUEUED_REPLY_BYTES - first + 1, false),
        ] {
            let mut replies = SessionReplies::new();
            assert_eq!(replies.push(reply_of_len(first)), Ok(()));
            let pushed = replies.push(reply_of_len(second));
            assert_eq!(pushed.is_ok(), fits, "{} bytes in all", first + second);
            if fits {
                assert_eq!(replies.queued_replies().1, first + second);
            } else {
                assert_eq!(replies.queued_replies().1, first, "nothing was added");
            }
        }
    }

    #[test]
    fn replies_below_the_caps_leave_in_the_order_they_were_queued() {
        let mut replies = SessionReplies::new();
        let queued = [
            status("s", None, FtStatus::Ok, None),
            status("s", Some("f1"), FtStatus::Started, None),
            error_for("f2"),
            status("s", Some("f1"), FtStatus::Ok, Some(5)),
            status("s", None, FtStatus::Canceled, None),
        ];
        for reply in &queued {
            replies.push(reply.clone()).expect("room");
        }
        let sent = drained(&mut replies);
        let expected: Vec<String> = queued.iter().map(written).collect();
        assert_eq!(sent, expected);
    }

    #[test]
    fn consecutive_progress_for_one_file_keeps_only_the_latest() {
        let mut replies = SessionReplies::new();
        for size in [10, 20, 30] {
            replies.push(progress("f1", size)).expect("room");
        }
        assert_eq!(replies.queued_replies().0, 1, "one item for the three");
        assert_eq!(drained(&mut replies), vec![written(&progress("f1", 30))]);
    }

    #[test]
    fn progress_is_not_merged_across_another_file_another_reply_or_another_session() {
        let mut replies = SessionReplies::new();
        let mut other_session = progress("f1", 15);
        if let FtReply::Status { id, .. } = &mut other_session {
            *id = safe("t");
        }
        let queued = [
            progress("f1", 10),
            progress("f2", 5),
            progress("f1", 20),
            status("s", Some("f1"), FtStatus::Started, None),
            progress("f1", 30),
            other_session,
            progress("f1", 40),
            progress("f1", 50),
        ];
        for reply in &queued {
            replies.push(reply.clone()).expect("room");
        }
        let mut expected: Vec<String> = queued.iter().map(written).collect();
        expected.remove(6); // 40 is replaced by 50
        assert_eq!(drained(&mut replies), expected);
    }

    #[test]
    fn a_merged_progress_is_charged_by_its_own_length_and_still_counts_once() {
        let mut replies = SessionReplies::new();
        replies.push(progress("f1", 9)).expect("room");
        let short = replies.queued_replies().1;
        replies.push(progress("f1", 1_000_000)).expect("room");
        let (items, bytes) = replies.queued_replies();
        assert_eq!(items, 1);
        assert_eq!(bytes, short + 6, "six more digits");
    }

    #[test]
    fn a_file_started_over_and_over_cannot_grow_a_queue_past_the_cap() {
        let mut replies = SessionReplies::new();
        let mut pushed = 0_usize;
        while replies.push(progress("f1", 1)).is_ok() {
            pushed += 1;
            // An error between each keeps the progress replies apart.
            if replies.push(error_for("f1")).is_err() {
                break;
            }
            assert!(pushed < MAX_QUEUED_REPLIES, "the queue never ended");
        }
        assert_eq!(replies.queued_replies().0, MAX_QUEUED_REPLIES);
    }

    // ── a reader that has stopped, through the handler ─────────────────────

    /// A handler whose reply channel holds one message and is never read, in
    /// a home of its own.
    struct BlockedReader {
        handler: TerminalHandler,
        _rx: crossbeam_channel::Receiver<PtyWrite>,
        home: tempfile::TempDir,
        now: Instant,
        /// The key of the session, noted while it is live.
        key: Option<SessionKey>,
    }

    impl BlockedReader {
        fn new() -> Self {
            let (tx, rx) = crossbeam_channel::bounded(1);
            let mut handler = TerminalHandler::new(80, 24);
            handler.set_write_tx(tx);
            handler.set_reply_budget(std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)));
            handler.set_host_capabilities(HostCapabilities {
                file_transfer: FileTransferPolicy::Ask,
                ..HostCapabilities::default()
            });
            let home = freminal_common::test_temp::tempdir().expect("temporary home");
            handler.set_file_transfer_home(home.path());
            Self {
                handler,
                _rx: rx,
                home,
                now: Instant::now(),
                key: None,
            }
        }

        fn feed(&mut self, body: &str) {
            let command = parse_file_transfer(body.as_bytes()).expect("a well-formed command");
            self.handler.handle_file_transfer_at(&command, self.now);
            if let Some(session) = self.handler.file_transfers.sessions.first() {
                self.key = Some(session.key);
            }
        }

        fn allow(&mut self) {
            let consent = self
                .handler
                .window_commands
                .iter()
                .find_map(|command| match command {
                    WindowManipulation::RequestConsent { id, .. } => Some(*id),
                    _ => None,
                })
                .expect("the user was asked");
            let _ = self
                .handler
                .deliver_consent(consent, ConsentAnswer::Decided(ConsentDecision::Allowed));
        }

        fn sessions(&self) -> usize {
            self.handler.file_transfers.sessions.len()
        }

        fn withdrawals(&self) -> usize {
            self.handler
                .window_commands
                .iter()
                .filter(|command| matches!(command, WindowManipulation::WithdrawConsent(_)))
                .count()
        }

        /// The replies the session still has queued, and their bytes.
        fn queued(&mut self) -> Option<(usize, usize)> {
            let key = self.key?;
            self.handler
                .paced_replies
                .source_mut::<SessionReplies>(ProtocolOwner::FileTransfer(key))
                .map(|source| source.queued_replies())
        }

        fn pump(&mut self) {
            self.handler.pump_paced_replies(PumpTrigger::Activity);
        }
    }

    #[test]
    fn a_send_session_whose_reader_stopped_ends_at_the_cap_on_repeated_duplicate_ids() {
        let mut rig = BlockedReader::new();
        rig.feed("ac=send;id=s1");
        rig.allow();
        let name = freminal_common::base64::encode_unpadded(b"~/a.bin");
        let file = format!("ac=file;id=s1;fid=f1;n={name}");
        rig.feed(&file);
        assert_eq!(rig.sessions(), 1);

        let mut sent = 0_usize;
        while rig.sessions() == 1 {
            rig.feed(&file);
            sent += 1;
            let held = rig.queued().map_or(0, |(items, _)| items);
            assert!(held <= MAX_QUEUED_REPLIES, "the queue outgrew its cap");
            assert!(sent < 2 * MAX_QUEUED_REPLIES, "the session never ended");
        }
        rig.pump();

        let (items, bytes) = rig.queued().expect("what was queued still goes out");
        assert_eq!(items, MAX_QUEUED_REPLIES, "it ended with the queue full");
        assert!(bytes <= MAX_QUEUED_REPLY_BYTES);
        assert_eq!(rig.withdrawals(), 0, "the prompt was already answered");
    }

    #[test]
    fn a_receive_session_whose_reader_stopped_ends_at_the_cap_on_repeated_refused_requests() {
        let mut rig = BlockedReader::new();
        std::fs::write(rig.home.path().join("data.bin"), b"x").expect("write");
        let listed = freminal_common::base64::encode_unpadded(b"~/data.bin");
        rig.feed("ac=receive;id=r1;sz=1");
        rig.feed(&format!("ac=file;id=r1;fid=f1;n={listed}"));
        rig.allow();
        for _ in 0..50 {
            rig.pump();
        }
        assert_eq!(rig.sessions(), 1);

        // A file that was never listed is refused, and so is a repeated id.
        let unlisted = freminal_common::base64::encode_unpadded(b"~/never-listed");
        let request = format!("ac=file;id=r1;fid=d1;n={unlisted}");
        let mut sent = 0_usize;
        while rig.sessions() == 1 {
            rig.feed(&request);
            sent += 1;
            let held = rig.queued().map_or(0, |(items, _)| items);
            assert!(held <= MAX_QUEUED_REPLIES, "the queue outgrew its cap");
            assert!(sent < 2 * MAX_QUEUED_REPLIES, "the session never ended");
        }
        let (items, _) = rig.queued().expect("what was queued still goes out");
        assert_eq!(items, MAX_QUEUED_REPLIES);
    }

    #[test]
    fn a_duplicate_start_with_a_full_queue_ends_the_session_and_withdraws_its_prompt() {
        let mut rig = BlockedReader::new();
        rig.feed("ac=send;id=s1");
        // Fill the session's reply queue to the cap before the user has
        // answered, so a reply queued now would overflow it.
        let key = rig.key.expect("the session has a key");
        {
            let source = rig
                .handler
                .paced_replies
                .source_mut::<SessionReplies>(ProtocolOwner::FileTransfer(key))
                .expect("source");
            for n in 0..MAX_QUEUED_REPLIES {
                source.push(error_for(&format!("f{n}"))).expect("room");
            }
        }
        assert_eq!(rig.sessions(), 1);
        assert_eq!(rig.withdrawals(), 0);

        // A second `send` with the same id ends the session directly through
        // the duplicate-start path. It queues no reply, so the full queue is
        // not what ends it.
        rig.feed("ac=send;id=s1");

        assert_eq!(rig.sessions(), 0, "the session ended");
        assert_eq!(rig.withdrawals(), 1, "its prompt was taken back");
    }

    #[test]
    fn a_reply_over_the_cap_ends_the_session_and_withdraws_its_prompt() {
        use freminal_common::buffer_states::file_transfer::FtQuiet;

        use crate::terminal_handler::file_transfer::FtCtx;

        let mut rig = BlockedReader::new();
        rig.feed("ac=send;id=s1");
        let key = rig.key.expect("the session has a key");
        assert_eq!(rig.sessions(), 1, "it waits for the user's answer");
        assert_eq!(rig.withdrawals(), 0);

        let handler = &mut rig.handler;
        let mut ctx = FtCtx::new(
            &mut handler.consent_requests,
            &mut handler.window_commands,
            &mut handler.paced_replies,
        );
        // Through the path every session reply takes, up to the cap.
        for n in 0..MAX_QUEUED_REPLIES {
            ctx.reply(key, FtQuiet::Verbose, error_for(&format!("f{n}")));
        }
        assert!(ctx.overflowed.is_empty(), "the cap itself still fits");
        assert_eq!(handler.file_transfers.sessions.len(), 1);

        // The next one does not, and the session is ended.
        ctx.reply(key, FtQuiet::Verbose, error_for("one-too-many"));
        assert_eq!(ctx.overflowed, vec![key]);
        handler.file_transfers.end_overflowed(&mut ctx);

        assert!(handler.file_transfers.sessions.is_empty());
        let withdrawn = handler
            .window_commands
            .iter()
            .filter(|command| matches!(command, WindowManipulation::WithdrawConsent(_)))
            .count();
        assert_eq!(withdrawn, 1, "its prompt was taken back");
        let held = handler
            .paced_replies
            .source_mut::<SessionReplies>(ProtocolOwner::FileTransfer(key))
            .map(|source| source.queued_replies().0);
        assert_eq!(
            held,
            Some(MAX_QUEUED_REPLIES),
            "what was queued still goes out"
        );
    }
}
