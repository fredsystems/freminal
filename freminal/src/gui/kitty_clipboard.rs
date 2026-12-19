// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The GUI half of the kitty clipboard write protocol (`OSC 5522`).
//!
//! The terminal handler collects a write and, when it ends, sends the finished
//! data here as `WindowManipulation::SetClipboardContent`. The GUI is the only
//! side that can write the system clipboard, so it:
//!
//! 1. checks `[security] allow_clipboard_write`, in the window-command drain,
//!    with the same rule an OSC 52 write follows (`EPERM` when it refuses);
//! 2. turns the data into the clipboard crate's content, refusing a name it
//!    does not accept with `EINVAL` ([`admit_write`]);
//! 3. holds the write until a caller with a window handle can start it
//!    ([`KittyWrites::apply_queued`]), and remembers which pane and request
//!    the windowing layer's token belongs to; and
//! 4. answers the pane when the windowing layer reports the result
//!    ([`KittyWrites::finish`]): `DONE` when the clipboard took the data, `EIO`
//!    when it did not.
//!
//! Each reply travels as a typed `GuiReply`, so the PTY thread frames it. A
//! reply is held as a `Weak` pane handle, so a write still waiting does not
//! keep a closed pane's PTY thread alive, and a closed pane gets nothing. No
//! log line carries the content, a name or the `id`.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Weak};

use crossbeam_channel::Sender;
use freminal_common::buffer_states::kitty_clipboard::{ClipboardLocation, RequestTag};
use freminal_common::buffer_states::window_manipulation::KittyClipboardWriteData;
use freminal_terminal_emulator::io::{GuiReply, InputEvent, KittyClipboardStatus};
use freminal_windowing::{
    ClipboardContent, ClipboardError, MimeType, SelectionAvailability, SelectionKind,
};
use tracing::debug;

use super::rendering::send_gui_reply;

/// A write the security policy permitted, waiting for a caller that has a window
/// handle to start it.
#[derive(Debug)]
pub(super) struct KittyWriteRequest {
    /// The pane's reply channel; see the module documentation for why it is a
    /// `Weak`.
    reply: Weak<Sender<InputEvent>>,
    /// The request's `id`, echoed in the answer.
    tag: Option<RequestTag>,
    /// The selection to write.
    kind: SelectionKind,
    /// What to put on it.
    content: ClipboardContent,
}

/// Where the answer to a started write goes.
#[derive(Debug)]
struct KittyWriteAnswer {
    reply: Weak<Sender<InputEvent>>,
    tag: Option<RequestTag>,
}

/// The system selection a kitty clipboard location is.
const fn selection_kind(location: ClipboardLocation) -> SelectionKind {
    match location {
        ClipboardLocation::Clipboard => SelectionKind::Clipboard,
        ClipboardLocation::Primary => SelectionKind::Primary,
    }
}

/// The clipboard crate's content for `data`, or `None` when a type name is not
/// one it accepts.
fn clipboard_content(data: KittyClipboardWriteData) -> Option<ClipboardContent> {
    let (entries, aliases) = data.into_parts();
    let entries = entries
        .into_iter()
        .map(|(name, bytes)| Some((MimeType::new(&name).ok()?, Arc::from(bytes))))
        .collect::<Option<Vec<_>>>()?;
    let aliases = aliases
        .into_iter()
        .map(|(alias, target)| Some((MimeType::new(&alias).ok()?, MimeType::new(&target).ok()?)))
        .collect::<Option<Vec<_>>>()?;
    Some(ClipboardContent { entries, aliases })
}

/// Turn a write the policy permitted into a request to start, or the status to
/// answer it with when its data cannot be used (`EINVAL`).
pub(super) fn admit_write(
    reply_tx: &Arc<Sender<InputEvent>>,
    tag: Option<RequestTag>,
    location: ClipboardLocation,
    data: KittyClipboardWriteData,
) -> Result<KittyWriteRequest, KittyClipboardStatus> {
    let content = clipboard_content(data).ok_or(KittyClipboardStatus::Einval)?;
    Ok(KittyWriteRequest {
        reply: Arc::downgrade(reply_tx),
        tag,
        kind: selection_kind(location),
        content,
    })
}

/// Send `status` for the write tagged `tag` to a pane that may have closed.
fn answer(reply: &Weak<Sender<InputEvent>>, tag: Option<RequestTag>, status: KittyClipboardStatus) {
    let Some(reply_tx) = reply.upgrade() else {
        debug!("kitty clipboard write answered after its pane closed, reply dropped");
        return;
    };
    send_gui_reply(&reply_tx, GuiReply::KittyClipboardWrite { tag, status });
}

/// The status a finished write is answered with.
///
/// The clipboard taking the data is `DONE`. Every refusal is `EIO`: the
/// clipboard could not carry the data (for example a text-only clipboard given
/// no text), or its backend failed, and the program learns nothing more.
const fn write_status(result: Result<(), ClipboardError>) -> KittyClipboardStatus {
    match result {
        Ok(()) => KittyClipboardStatus::Done,
        Err(_) => KittyClipboardStatus::Eio,
    }
}

/// One window's kitty clipboard writes: the ones waiting to be started, and the
/// ones started and not yet answered.
///
/// `T` is the token the windowing layer gives each started write. It is
/// generic only so tests can supply their own; the GUI uses the windowing
/// layer's `WriteToken`.
#[derive(Debug)]
pub(super) struct KittyWrites<T> {
    /// Writes the drain collected, started by the next caller with a handle.
    queued: Vec<KittyWriteRequest>,
    /// Started writes, by token.
    awaiting: HashMap<T, KittyWriteAnswer>,
}

impl<T> Default for KittyWrites<T> {
    fn default() -> Self {
        Self {
            queued: Vec::new(),
            awaiting: HashMap::new(),
        }
    }
}

impl<T: Copy + Eq + Hash> KittyWrites<T> {
    /// Take the writes a drain collected.
    pub(super) fn queue(&mut self, writes: &mut Vec<KittyWriteRequest>) {
        self.queued.append(writes);
    }

    /// Start every queued write. `support` says whether a selection exists on
    /// this host now, and `start` begins a write and returns its token.
    ///
    /// A selection that has gone (PRIMARY after the compositor changed) answers
    /// `ENOSYS` at once without starting anything. Does nothing, and allocates
    /// nothing, when no write is queued.
    pub(super) fn apply_queued(
        &mut self,
        support: impl Fn(SelectionKind) -> SelectionAvailability,
        mut start: impl FnMut(SelectionKind, ClipboardContent) -> T,
    ) {
        for request in self.queued.drain(..) {
            if support(request.kind) == SelectionAvailability::Unavailable {
                debug!("kitty clipboard write to an unavailable selection refused");
                answer(&request.reply, request.tag, KittyClipboardStatus::Enosys);
                continue;
            }
            let token = start(request.kind, request.content);
            self.awaiting.insert(
                token,
                KittyWriteAnswer {
                    reply: request.reply,
                    tag: request.tag,
                },
            );
        }
    }

    /// Answer the write that `token` started with its `result`. A token this
    /// window did not start, or one already answered, is ignored.
    pub(super) fn finish(&mut self, token: T, result: Result<(), ClipboardError>) {
        let Some(waiting) = self.awaiting.remove(&token) else {
            debug!("clipboard write finished that this window did not start");
            return;
        };
        if let Err(error) = &result {
            debug!(%error, "kitty clipboard write failed");
        }
        answer(&waiting.reply, waiting.tag, write_status(result));
    }

    /// The writes started and not yet answered.
    #[cfg(test)]
    fn awaiting_len(&self) -> usize {
        self.awaiting.len()
    }

    /// The writes collected and not yet started.
    #[cfg(test)]
    const fn queued_len(&self) -> usize {
        self.queued.len()
    }
}

#[cfg(test)]
mod tests {
    use crossbeam_channel::Receiver;
    use freminal_terminal_emulator::terminal_handler::{
        MAX_KITTY_CLIPBOARD_MIME_BYTES, is_text_plain_spelling,
    };

    use super::*;

    fn channel() -> (Arc<Sender<InputEvent>>, Receiver<InputEvent>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        (Arc::new(tx), rx)
    }

    fn data(entries: &[(&str, &[u8])], aliases: &[(&str, &str)]) -> KittyClipboardWriteData {
        KittyClipboardWriteData::new(
            entries
                .iter()
                .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
                .collect(),
            aliases
                .iter()
                .map(|(alias, target)| ((*alias).to_owned(), (*target).to_owned()))
                .collect(),
        )
    }

    fn request(
        tx: &Arc<Sender<InputEvent>>,
        id: &str,
        location: ClipboardLocation,
    ) -> KittyWriteRequest {
        admit_write(
            tx,
            RequestTag::sanitise(id.as_bytes()),
            location,
            data(&[("text/plain", b"hi")], &[]),
        )
        .unwrap_or_else(|status| panic!("a valid write is admitted, got {status:?}"))
    }

    fn only_reply(rx: &Receiver<InputEvent>) -> GuiReply {
        let Ok(InputEvent::Reply(reply)) = rx.try_recv() else {
            panic!("expected one reply on the channel");
        };
        assert!(rx.try_recv().is_err(), "exactly one reply");
        reply
    }

    fn done_reply(id: &str, status: KittyClipboardStatus) -> GuiReply {
        GuiReply::KittyClipboardWrite {
            tag: RequestTag::sanitise(id.as_bytes()),
            status,
        }
    }

    fn available(_: SelectionKind) -> SelectionAvailability {
        SelectionAvailability::Available
    }

    // ── conversion ───────────────────────────────────────────────────────

    #[test]
    fn data_converts_to_content_in_order_with_aliases() {
        let (tx, _rx) = channel();
        let request = admit_write(
            &tx,
            None,
            ClipboardLocation::Primary,
            data(
                &[("text/plain", b"a"), ("image/png", b"\x89P")],
                &[("TEXT", "text/plain")],
            ),
        )
        .unwrap_or_else(|status| panic!("admitted, got {status:?}"));
        assert_eq!(request.kind, SelectionKind::Primary);
        let names: Vec<&str> = request
            .content
            .entries
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(names, ["text/plain", "image/png"]);
        assert_eq!(&*request.content.entries[1].1, b"\x89P");
        assert_eq!(request.content.aliases.len(), 1);
        assert_eq!(request.content.aliases[0].0.as_str(), "TEXT");
        assert_eq!(request.content.aliases[0].1.as_str(), "text/plain");
    }

    #[test]
    fn a_name_the_clipboard_crate_rejects_is_einval() {
        let (tx, _rx) = channel();
        for bad in [
            data(&[("bad name", b"x")], &[]),
            data(&[("", b"x")], &[]),
            data(&[("text/plain", b"x")], &[("bad alias", "text/plain")]),
            data(&[("text/plain", b"x")], &[("TEXT", "bad target")]),
        ] {
            let result = admit_write(&tx, None, ClipboardLocation::Clipboard, bad);
            assert!(
                matches!(result, Err(KittyClipboardStatus::Einval)),
                "got {result:?}"
            );
        }
    }

    #[test]
    fn the_handlers_mime_limits_match_the_clipboard_crates() {
        assert_eq!(
            MAX_KITTY_CLIPBOARD_MIME_BYTES,
            freminal_windowing::MAX_MIME_TYPE_BYTES
        );
        for name in [
            "text/plain",
            "TEXT/PLAIN",
            "text/plain;charset=utf-8",
            "Text/Plain;Charset=UTF-8",
            "UTF8_STRING",
            "utf8_string",
            "STRING",
            "TEXT",
            "text",
            "text/html",
            "image/png",
            "text/plain;charset=latin1",
        ] {
            let crate_says = MimeType::new(name).is_ok_and(|mime| mime.is_text_plain_spelling());
            assert_eq!(is_text_plain_spelling(name), crate_says, "{name}");
        }
    }

    // ── the token map ────────────────────────────────────────────────────

    #[test]
    fn a_started_write_is_answered_to_its_own_pane_with_its_own_id() {
        let (tx_a, rx_a) = channel();
        let (tx_b, rx_b) = channel();
        let mut writes = KittyWrites::<u32>::default();
        writes.queue(&mut vec![
            request(&tx_a, "a", ClipboardLocation::Clipboard),
            request(&tx_b, "b", ClipboardLocation::Clipboard),
        ]);
        let mut next = 10;
        writes.apply_queued(available, |_, _| {
            next += 1;
            next
        });
        assert_eq!(writes.queued_len(), 0);
        assert_eq!(writes.awaiting_len(), 2);
        assert!(rx_a.try_recv().is_err() && rx_b.try_recv().is_err());

        // Answered out of order: each reaches the pane that asked.
        writes.finish(12, Ok(()));
        assert_eq!(
            only_reply(&rx_b),
            done_reply("b", KittyClipboardStatus::Done)
        );
        assert!(rx_a.try_recv().is_err());
        writes.finish(11, Ok(()));
        assert_eq!(
            only_reply(&rx_a),
            done_reply("a", KittyClipboardStatus::Done)
        );
        assert_eq!(writes.awaiting_len(), 0);
    }

    #[test]
    fn a_refused_write_is_eio_for_every_error() {
        for error in [
            ClipboardError::NotRepresentable,
            ClipboardError::Unavailable,
            ClipboardError::TimedOut,
        ] {
            let (tx, rx) = channel();
            let mut writes = KittyWrites::<u32>::default();
            writes.queue(&mut vec![request(&tx, "w", ClipboardLocation::Clipboard)]);
            writes.apply_queued(available, |_, _| 1);
            writes.finish(1, Err(error));
            assert_eq!(only_reply(&rx), done_reply("w", KittyClipboardStatus::Eio));
        }
    }

    #[test]
    fn an_unknown_or_repeated_token_is_ignored() {
        let (tx, rx) = channel();
        let mut writes = KittyWrites::<u32>::default();
        writes.queue(&mut vec![request(&tx, "w", ClipboardLocation::Clipboard)]);
        writes.apply_queued(available, |_, _| 1);
        writes.finish(99, Ok(()));
        assert!(rx.try_recv().is_err());
        writes.finish(1, Ok(()));
        writes.finish(1, Ok(()));
        assert_eq!(only_reply(&rx), done_reply("w", KittyClipboardStatus::Done));
    }

    #[test]
    fn a_closed_pane_gets_no_answer_and_does_not_hold_its_channel_open() {
        let (tx, rx) = channel();
        let mut writes = KittyWrites::<u32>::default();
        writes.queue(&mut vec![request(&tx, "w", ClipboardLocation::Clipboard)]);
        writes.apply_queued(available, |_, _| 1);
        assert_eq!(Arc::strong_count(&tx), 1, "the write holds a Weak only");
        drop(tx);
        writes.finish(1, Ok(()));
        assert!(rx.try_recv().is_err(), "no sender is left to send");
    }

    #[test]
    fn a_selection_that_has_gone_is_enosys_and_nothing_is_started() {
        let (tx, rx) = channel();
        let mut writes = KittyWrites::<u32>::default();
        writes.queue(&mut vec![
            request(&tx, "p", ClipboardLocation::Primary),
            request(&tx, "c", ClipboardLocation::Clipboard),
        ]);
        let mut started = Vec::new();
        writes.apply_queued(
            |kind| match kind {
                SelectionKind::Primary => SelectionAvailability::Unavailable,
                SelectionKind::Clipboard => SelectionAvailability::Available,
            },
            |kind, _| {
                started.push(kind);
                7
            },
        );
        assert_eq!(started, [SelectionKind::Clipboard]);
        assert_eq!(
            only_reply(&rx),
            done_reply("p", KittyClipboardStatus::Enosys)
        );
        assert_eq!(writes.awaiting_len(), 1);
    }

    #[test]
    fn nothing_queued_starts_nothing() {
        let mut writes = KittyWrites::<u32>::default();
        writes.apply_queued(available, |_, _| panic!("nothing is queued"));
        assert_eq!(writes.awaiting_len(), 0);
    }

    // ── the status ───────────────────────────────────────────────────────

    #[test]
    fn done_and_eio_are_the_only_outcomes_of_a_started_write() {
        assert_eq!(write_status(Ok(())), KittyClipboardStatus::Done);
        assert_eq!(
            write_status(Err(ClipboardError::NotRepresentable)),
            KittyClipboardStatus::Eio
        );
    }
}
