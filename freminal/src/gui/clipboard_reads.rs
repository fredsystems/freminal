// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Clipboard reads the GUI has asked the windowing layer for and not yet been
//! answered, and what each answer is for.
//!
//! A read of the system clipboard can take a while (another Wayland client has
//! to send the text), so it is asynchronous: the GUI asks through
//! [`WindowHandle::request_clipboard_text`], keeps the returned token here
//! with the reason it asked, and acts when the windowing layer calls
//! [`App::on_clipboard_read`](freminal_windowing::App::on_clipboard_read) with
//! that token. Two things ask:
//!
//! - an OSC 52 query from the program in a pane, which the answer is sent back
//!   to as a reply on that pane's reply channel; and
//! - a paste bound to a key or a menu entry, whose guard mode must still be the
//!   one the user chose however long the read took, and which belongs to the
//!   pane that was active when it was asked for. Both are recorded with the
//!   token, so neither depends on which frame the text arrives in or on which
//!   pane or tab is active by then.
//!
//! A middle click that pastes the PRIMARY selection is the second kind of
//! paste: [`begin_middle_click_paste`] focuses the pane that was clicked and
//! records its read, under the enforced guard, like any other paste.
//!
//! A paste into a pane that has paste events (`?5522`) on does not read the
//! text: it reads the list of types ([`super::paste_events`]) and, when the
//! answer arrives, reports it to the pane as a paste event.
//!
//! A kitty clipboard read (`OSC 5522`) asks for several reads at once and is
//! answered once, so its tokens are routed to the aggregation in
//! [`super::kitty_clipboard`] rather than recorded here.
//!
//! The record belongs to the window the read was made for, so closing the
//! window drops what was waiting for it. The windowing layer answers every
//! request exactly once, which is what keeps a record from waiting for ever.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::{Arc, Weak};

use crossbeam_channel::Sender;
use freminal_common::base64::encode;
use freminal_common::buffer_states::kitty_clipboard::ClipboardLocation;
use freminal_common::buffer_states::osc_terminator::OscTerminator;
use freminal_common::buffer_states::window_manipulation::{
    Osc52Location, Osc52Payload, Osc52Selection,
};
use freminal_common::config::KittyClipboardReadPolicy;
use freminal_common::config::SecurityConfig;
use freminal_terminal_emulator::io::{
    GuiReply, InputEvent, KittyClipboardReadOutcome, KittyMimeListing,
};
use freminal_windowing::{
    ClipboardContent, MimeSupport, MimeType, ReadOutcome, ReadToken, SelectionAvailability,
    SelectionKind, WindowHandle, WindowId, WriteToken, pasted_text,
};
use tracing::debug;

use super::FreminalGui;
use super::follow_up_frame::RepaintSink;
use super::kitty_clipboard::{KittyReads, KittyWrites, ReadStarter, list_outcome};
use super::panes::PaneId;
use super::paste_events::{PasteRead, request_paste_reads};
use super::rendering::{
    Osc52Events, Osc52Toast, Osc52ToastEvent, WriteSource, send_gui_completion, send_gui_reply,
};
use super::view_state::{PasteAudience, PasteGuardMode, PasteOrigin, PendingPaste};
use super::window::PerWindowState;

/// Maximum clipboard payload size (bytes) returned for an OSC 52 query.
/// 100 KiB matches limits used by other terminal emulators (e.g. xterm).
const MAX_CLIPBOARD_BYTES: usize = 100 * 1024;

/// An OSC 52 query whose answer has not been sent yet.
#[derive(Debug)]
pub(super) struct Osc52Query {
    /// The reply channel of the pane that asked. A `Weak`, so a query still
    /// waiting does not keep a closed pane's input channel (and with it its
    /// PTY thread) alive; once the pane is gone the answer has nowhere to go
    /// and is dropped.
    pub(super) reply: Weak<Sender<InputEvent>>,
    /// The location the query asked about; its `c` or `p` is echoed in the
    /// reply.
    pub(super) location: Osc52Location,
    /// The terminator the query ended with; the reply ends with it too.
    pub(super) terminator: OscTerminator,
}

impl Osc52Query {
    pub(super) fn new(
        reply: &Arc<Sender<InputEvent>>,
        location: Osc52Location,
        terminator: OscTerminator,
    ) -> Self {
        Self {
            reply: Arc::downgrade(reply),
            location,
            terminator,
        }
    }
}

/// An OSC 52 write the policy permitted, waiting for a caller with a window
/// handle to carry it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Osc52Write {
    /// The locations to write, each in turn.
    pub(super) selection: Osc52Selection,
    /// The decoded bytes, unchanged. Empty clears the locations.
    pub(super) bytes: Osc52Payload,
    /// The window and pane whose program sent the write.
    pub(super) origin: (WindowId, PaneId),
}

/// The system selection an OSC 52 location is.
const fn selection_kind(location: Osc52Location) -> SelectionKind {
    match location {
        Osc52Location::Clipboard => SelectionKind::Clipboard,
        Osc52Location::Primary => SelectionKind::Primary,
    }
}

/// Why an OSC 52 write to one location is not carried out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Osc52WriteIgnored {
    /// The platform has no such selection.
    Unsupported,
    /// The bytes are not UTF-8 and the selection can only carry text, so they
    /// cannot be stored unchanged. They are never replaced with U+FFFD.
    BinaryOnTextOnlySelection,
}

/// What to do for an OSC 52 write to one location.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Osc52WritePlan {
    /// Put this text on the selection.
    Text(String),
    /// Put this content, one `text/plain` entry of the bytes, on the selection.
    Content(ClipboardContent),
    /// Do nothing.
    Ignore(Osc52WriteIgnored),
}

/// Decide how `bytes` are written to a selection that is `availability` and
/// carries `mime`.
///
/// A selection that can carry any format gets the bytes as one `text/plain`
/// entry, whatever they hold. One that only carries text gets them as text,
/// which they must be valid UTF-8 for: anything else is ignored rather than
/// converted. Empty bytes are an empty write, which clears the selection.
fn plan_osc52_write(
    availability: SelectionAvailability,
    mime: MimeSupport,
    bytes: &[u8],
) -> Osc52WritePlan {
    if availability == SelectionAvailability::Unavailable {
        return Osc52WritePlan::Ignore(Osc52WriteIgnored::Unsupported);
    }
    match mime {
        MimeSupport::AnyMime => Osc52WritePlan::Content(ClipboardContent {
            entries: vec![(MimeType::text_plain(), Arc::from(bytes))],
            aliases: Vec::new(),
        }),
        MimeSupport::TextOnly => std::str::from_utf8(bytes).map_or(
            Osc52WritePlan::Ignore(Osc52WriteIgnored::BinaryOnTextOnlySelection),
            |text| Osc52WritePlan::Text(text.to_owned()),
        ),
    }
}

/// The plan for each location `write` names, in order. `support` says what
/// each selection can do.
fn osc52_write_plans(
    write: &Osc52Write,
    support: impl Fn(SelectionKind) -> (SelectionAvailability, MimeSupport),
) -> Vec<(SelectionKind, Osc52WritePlan)> {
    write
        .selection
        .locations()
        .iter()
        .map(|&location| {
            let kind = selection_kind(location);
            let (availability, mime) = support(kind);
            (
                kind,
                plan_osc52_write(availability, mime, write.bytes.as_slice()),
            )
        })
        .collect()
}

/// The toast an OSC 52 write earns, given the plans for its locations: one for
/// the sequence if at least one location is written, none if every location is
/// ignored. The count is per sequence, not per location, so a write to both the
/// clipboard and PRIMARY toasts once.
fn osc52_write_toast(
    write: &Osc52Write,
    plans: &[(SelectionKind, Osc52WritePlan)],
) -> Option<Osc52Toast> {
    plans
        .iter()
        .any(|(_, plan)| !matches!(plan, Osc52WritePlan::Ignore(_)))
        .then(|| Osc52Toast {
            event: Osc52ToastEvent::Wrote {
                bytes: write.bytes.len(),
            },
            origin: write.origin,
        })
}

/// Carry out `write` on every location it names, and return the toast to raise
/// for it, if any (see [`osc52_write_toast`]).
///
/// The result of a content write is not waited for: the windowing layer logs a
/// failure, and the program that wrote gets no answer either way.
fn apply_osc52_write(
    write: &Osc52Write,
    window_id: WindowId,
    handle: &WindowHandle<'_>,
) -> Option<Osc52Toast> {
    let plans = osc52_write_plans(write, |kind| {
        (
            handle.clipboard_supports(kind),
            handle.clipboard_mime_support(kind),
        )
    });
    let toast = osc52_write_toast(write, &plans);
    for (kind, plan) in plans {
        match plan {
            Osc52WritePlan::Text(text) => handle.set_clipboard_text(kind, text),
            Osc52WritePlan::Content(content) => {
                let _token = handle.set_clipboard_content(window_id, kind, content);
            }
            Osc52WritePlan::Ignore(reason) => {
                debug!(
                    "OSC 52 write of {} bytes to {kind:?} ignored: {reason:?}",
                    write.bytes.len()
                );
            }
        }
    }
    toast
}

/// The base64 payload of the reply to an OSC 52 query, for a finished read.
///
/// Empty for an empty selection, a selection this platform lacks and a failed
/// read: that is the answer for a clipboard the program may not read, and the
/// program cannot tell the cases apart. Text beyond [`MAX_CLIPBOARD_BYTES`] is
/// truncated, at a character boundary, to bound the memory and PTY traffic a large clipboard causes. The
/// failure kind is logged at `debug`; the text never is.
fn reply_payload(outcome: &ReadOutcome) -> String {
    match outcome {
        ReadOutcome::Text(text) if !text.is_empty() => {
            if text.len() > MAX_CLIPBOARD_BYTES {
                // Cut at a character boundary, so the program that decodes the
                // reply is not handed a split multi-byte character.
                let end = text.floor_char_boundary(MAX_CLIPBOARD_BYTES);
                debug!(
                    "OSC 52 query: clipboard truncated from {} to {end} bytes",
                    text.len()
                );
                encode(&text.as_bytes()[..end])
            } else {
                encode(text.as_bytes())
            }
        }
        ReadOutcome::Text(_)
        | ReadOutcome::Empty
        | ReadOutcome::MimeList(_)
        | ReadOutcome::Bytes(_) => String::new(),
        ReadOutcome::Unsupported => {
            debug!("OSC 52 query: the selection is not supported here");
            String::new()
        }
        ReadOutcome::Failed(error) => {
            debug!(%error, "OSC 52 query: clipboard read failed");
            String::new()
        }
    }
}

/// Send the reply to `query` for the finished read `outcome`, through the
/// pane's reply channel. A pane that has closed since gets nothing.
fn answer_osc52_query(query: &Osc52Query, outcome: &ReadOutcome) {
    let Some(reply_tx) = query.reply.upgrade() else {
        debug!("OSC 52 query answered after its pane closed, reply dropped");
        return;
    };
    send_gui_reply(
        &reply_tx,
        GuiReply::Clipboard {
            selection: query.location.reply_selection().into(),
            base64_payload: reply_payload(outcome),
            terminator: query.terminator,
        },
    );
}

/// Why a read was asked for.
#[derive(Debug)]
enum ReadPurpose {
    /// The answer is the reply to an OSC 52 query.
    Osc52Query(Osc52Query),
    /// The answer is a paste the user asked for, for the pane that was active
    /// then, to run under this guard mode.
    Paste {
        /// The pane the paste is for. Panes have ids that are never reused, so
        /// a pane that has closed since is not mistaken for another.
        pane: PaneId,
        guard_mode: PasteGuardMode,
        /// The panes told of the paste as an event, planned when it was asked
        /// for, which the text is not sent to.
        audience: PasteAudience,
    },
    /// The answer is the list of types a paste offers, to be reported to the
    /// panes that have paste events on as a paste event.
    PasteEvent {
        /// The panes to tell. They are looked up when the answer arrives, so a
        /// pane closed meanwhile is simply not told.
        panes: Vec<PaneId>,
        /// The selection that was pasted from.
        location: ClipboardLocation,
    },
}

/// One window's clipboard reads: the queries waiting to be asked for, and the
/// reads asked for and not yet answered.
#[derive(Debug, Default)]
pub(super) struct ClipboardReads {
    /// OSC 52 queries drained from the panes whose read has not been requested
    /// yet. The drain has no window handle (a window that gets no frames drains
    /// too), so the queries wait here for a caller that has one. Emptied by
    /// [`Self::request_queued`] at the end of every pass that drained, so it
    /// holds at most what one drain of the panes' budgeted commands produced.
    queued: Vec<Osc52Query>,
    /// OSC 52 writes drained from the panes and not carried out yet, for the
    /// same reason the queries wait. Taken by [`request_queued`].
    queued_writes: Vec<Osc52Write>,
    /// Which of the two write queues each queued write is on, oldest first, so
    /// OSC 52 and kitty writes are carried out in the order they arrived.
    write_order: VecDeque<WriteSource>,
    /// Requested reads, by the token the windowing layer returned.
    awaiting: HashMap<ReadToken, ReadPurpose>,
    /// Kitty clipboard writes (`OSC 5522`): the ones waiting to be started and
    /// the ones started and not yet answered.
    kitty_writes: KittyWrites<WriteToken>,
    /// Kitty clipboard reads (`OSC 5522`): the ones waiting to be started and
    /// the ones started and not yet fully answered. Their tokens come from the
    /// same windowing-layer allocator as the reads above, so they never
    /// collide with them.
    kitty_reads: KittyReads<ReadToken>,
}

impl ClipboardReads {
    /// Take the OSC 52 queries and writes, and the kitty clipboard writes, a
    /// drain collected, to be requested and carried out by [`request_queued`]
    /// (the queries by [`Self::request_queued`]).
    pub(super) fn queue_osc52_queries(&mut self, events: &mut Osc52Events) {
        self.queued.append(&mut events.queries);
        self.queued_writes.append(&mut events.writes);
        self.kitty_writes.queue(&mut events.kitty_writes);
        self.write_order.extend(events.write_order.drain(..));
        self.kitty_reads.queue(&mut events.kitty_reads);
    }

    /// Take the queued OSC 52 writes, the kitty writes' queue order and the
    /// order the two kinds arrived in, to be carried out by
    /// [`apply_writes_in_order`].
    fn take_queued_writes(&mut self) -> (Vec<Osc52Write>, VecDeque<WriteSource>) {
        (
            std::mem::take(&mut self.queued_writes),
            std::mem::take(&mut self.write_order),
        )
    }

    /// Request a read for every queued query. `request` asks the windowing
    /// layer for a read of the selection a query is about and returns its
    /// token. Does nothing, and allocates nothing, when no query is queued.
    pub(super) fn request_queued(&mut self, mut request: impl FnMut(SelectionKind) -> ReadToken) {
        for query in self.queued.drain(..) {
            let token = request(selection_kind(query.location));
            self.awaiting.insert(token, ReadPurpose::Osc52Query(query));
        }
    }

    /// Record that the read `token` is for a paste into `pane`, to run under
    /// `mode`.
    pub(super) fn track_paste(
        &mut self,
        token: ReadToken,
        pane: PaneId,
        mode: PasteGuardMode,
        audience: PasteAudience,
    ) {
        self.awaiting.insert(
            token,
            ReadPurpose::Paste {
                pane,
                guard_mode: mode,
                audience,
            },
        );
    }

    /// Record that the read `token` lists the types of a paste from `location`,
    /// to be reported to `panes` as a paste event.
    pub(super) fn track_paste_event(
        &mut self,
        token: ReadToken,
        panes: Vec<PaneId>,
        location: ClipboardLocation,
    ) {
        self.awaiting
            .insert(token, ReadPurpose::PasteEvent { panes, location });
    }

    /// Forget `token` and return why it was asked for. `None` for a token this
    /// window did not ask for, or has already been answered.
    fn finish(&mut self, token: ReadToken) -> Option<ReadPurpose> {
        self.awaiting.remove(&token)
    }

    /// The number of reads asked for and not yet answered.
    #[cfg(test)]
    fn awaiting_len(&self) -> usize {
        self.awaiting.len()
    }
}

/// Carry out a middle click on `pane` that asked for the PRIMARY selection:
/// focus the pane if it is not the active one, as a left click does, then
/// start the reads the paste needs and record them (see
/// [`request_paste_reads`]).
///
/// The paste is guarded ([`PasteGuardMode::Enforced`]): the selection came
/// from another program, so it gets the same bracketed-paste, paste-guard,
/// broadcast and held-pane handling as any paste. A pane with paste events on
/// is told of the paste instead of being sent text. The read finishes later
/// and the pane stays the one pasted into wherever the user has moved.
pub(super) fn begin_middle_click_paste(
    win: &mut PerWindowState,
    pane: PaneId,
    read_policy: KittyClipboardReadPolicy,
    request: impl FnMut(PasteRead) -> ReadToken,
) {
    win.focus_pane_in_active_tab(pane);
    request_paste_reads(
        win,
        pane,
        PasteGuardMode::Enforced,
        read_policy,
        ClipboardLocation::Primary,
        request,
    );
}

/// Whether a finished read leaves the window with something to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadCompletion {
    /// Nothing the window displays changed.
    NothingToShow,
    /// A paste was stashed for its pane; the window needs a frame to run it.
    FrameNeeded,
}

/// Act on the finished read `token` of `win`: send the reply to the query it
/// was, or queue the paste it was for the pane that asked.
///
/// `security` is the current `[security]` section. A query is answered with the
/// clipboard only if `allow_clipboard_read` is still on; if it was turned off
/// since the read was asked for, the reply is the empty one a denied read gets.
/// A paste is the user's own action and does not depend on it.
///
/// A paste is not run here. It is appended to that pane's `pending_pastes`
/// queue, with the guard mode its request recorded, and the frame the caller
/// asks for drains it through the same path as every other paste, so the guard
/// dialog, bracketed paste and broadcast behave as they always did. Two reads
/// that finish in one delivery batch queue two pastes, in the order they
/// finished; neither replaces the other. A queue already at its bound drops the
/// new paste. The pane is the one that was active when the paste was requested,
/// wherever the user has moved since: a paste never lands in a pane the user
/// did not paste into. A pane that has closed since gets nothing, and the text
/// is dropped. An empty paste is dropped: there is nothing to guard or send.
pub(super) fn complete_clipboard_read(
    win: &mut PerWindowState,
    token: ReadToken,
    outcome: ReadOutcome,
    security: &SecurityConfig,
) -> ReadCompletion {
    match win.clipboard_reads.finish(token) {
        None => {
            debug!("clipboard read finished that this window did not ask for");
            ReadCompletion::NothingToShow
        }
        Some(ReadPurpose::Osc52Query(query)) => {
            // The setting is read now, not when the read was asked for: a
            // user who turned reads off meanwhile is not answered with what
            // the clipboard held when they did. The program gets the reply a
            // denied read gets, so it cannot tell the cases apart.
            if security.allow_clipboard_read {
                answer_osc52_query(&query, &outcome);
            } else {
                debug!("OSC 52 query: clipboard reads were turned off while the read was pending");
                answer_osc52_query(&query, &ReadOutcome::Empty);
            }
            ReadCompletion::NothingToShow
        }
        Some(ReadPurpose::Paste {
            pane,
            guard_mode,
            audience,
        }) => {
            let text = pasted_text(outcome);
            if text.is_empty() {
                return ReadCompletion::NothingToShow;
            }
            let Some(pane) = win
                .tabs
                .iter_mut()
                .find_map(|tab| tab.pane_tree.find_mut(pane))
            else {
                debug!("paste read finished after its pane closed, paste dropped");
                return ReadCompletion::NothingToShow;
            };
            pane.view_state.pending_pastes.push(PendingPaste {
                text,
                guard_mode,
                origin: PasteOrigin::Requested,
                audience,
            });
            ReadCompletion::FrameNeeded
        }
        Some(ReadPurpose::PasteEvent { panes, location }) => {
            report_paste_event(win, &panes, location, outcome);
            ReadCompletion::NothingToShow
        }
    }
}

/// Report a paste to each of `panes` as a paste event, for the finished
/// listing `outcome`. A pane closed since gets nothing. A listing that failed
/// or is empty is still reported, with an empty list of types: the paste
/// events specification requires an event for every paste, and the program
/// learns there is nothing to read.
fn report_paste_event(
    win: &PerWindowState,
    panes: &[PaneId],
    location: ClipboardLocation,
    outcome: ReadOutcome,
) {
    let names = if let KittyClipboardReadOutcome::List(names) = list_outcome(outcome) {
        names
    } else {
        debug!("paste event: the selection could not be listed, reported as empty");
        Vec::new()
    };
    let listing = KittyMimeListing::new(names);
    for id in panes {
        let Some(pane) = win.tabs.iter().find_map(|tab| tab.pane_tree.find(*id)) else {
            debug!("paste event for a pane that closed, dropped");
            continue;
        };
        send_gui_completion(
            &pane.reply_tx,
            GuiReply::KittyPasteEvent {
                location,
                listing: listing.clone(),
            },
        );
    }
}

impl FreminalGui {
    /// Handle the answer to a clipboard read the GUI asked for, for
    /// [`App::on_clipboard_read`](freminal_windowing::App::on_clipboard_read).
    ///
    /// A window that has been closed since has no record any more and the
    /// answer is dropped: its panes are gone, and so is whatever it was for.
    pub(super) fn finish_clipboard_read(
        &mut self,
        window_id: WindowId,
        token: ReadToken,
        outcome: ReadOutcome,
        handle: &WindowHandle<'_>,
    ) {
        let Some(win) = self.windows.get_mut(&window_id) else {
            debug!("clipboard read finished after its window closed");
            return;
        };
        // A read a kitty clipboard request started is answered by the
        // request's own chain, which asks for its next type through `handle`,
        // not by one of the purposes `complete_clipboard_read` knows.
        let outcome = match route_kitty_read(
            &mut win.clipboard_reads.kitty_reads,
            token,
            outcome,
            &mut HandleStarter { window_id, handle },
        ) {
            KittyRoute::Finished => return,
            KittyRoute::Unclaimed(outcome) => outcome,
        };
        if complete_clipboard_read(win, token, outcome, &self.config.security)
            == ReadCompletion::FrameNeeded
        {
            handle.request_repaint(window_id);
        }
    }

    /// Answer the kitty clipboard write that `token` started, with the
    /// windowing layer's `result`, for
    /// [`App::on_clipboard_write`](freminal_windowing::App::on_clipboard_write).
    ///
    /// A window that has been closed since has no record any more and the
    /// result is dropped: its panes are gone, and so is whoever was waiting.
    pub(super) fn finish_clipboard_write(
        &mut self,
        window_id: WindowId,
        token: WriteToken,
        result: Result<(), freminal_windowing::ClipboardError>,
    ) {
        let Some(win) = self.windows.get_mut(&window_id) else {
            debug!("clipboard write finished after its window closed");
            return;
        };
        win.clipboard_reads.kitty_writes.finish(token, result);
    }

    /// Do the clipboard work window `window_id`, which is getting no frames, has
    /// queued: see [`request_queued`]. Cheap when there is none.
    pub(super) fn request_withheld_clipboard_work(
        &mut self,
        window_id: WindowId,
        handle: &WindowHandle<'_>,
    ) {
        let toasts = self
            .windows
            .get_mut(&window_id)
            .map(|win| request_queued(win, window_id, handle))
            .unwrap_or_default();
        self.show_withheld_osc52_toasts(window_id, &toasts, handle);
    }

    /// Raise `toasts` for a window that is getting no frames, and wake the
    /// windows that are. The pass that drained the writes has already woken them
    /// for its own toasts, and nothing after this will.
    fn show_withheld_osc52_toasts(
        &self,
        withheld: WindowId,
        toasts: &[Osc52Toast],
        sink: &impl RepaintSink,
    ) {
        self.route_osc52_toasts(toasts);
        self.wake_toast_displays_except(withheld, sink);
    }

    /// Show the toasts OSC 52 events earn: a write carried out, a read blocked.
    ///
    /// Each is centered in the window, and carries its pane so that the same
    /// words from two panes stay two toasts.
    pub(super) fn route_osc52_toasts(&self, toasts: &[Osc52Toast]) {
        for Osc52Toast { event, origin } in toasts {
            let (title, detail) = super::rendering::osc52_toast_text(event);
            self.route_freminal_toast(
                freminal_common::config::FreminalToastCategory::ClipboardRemote,
                super::toast::ToastKind::Info,
                title,
                detail,
                super::toast::ToastPlacement::WINDOW_CENTERED.with_origin(Some(*origin)),
            );
        }
    }
}

/// Ask the windowing layer to read the clipboard for every OSC 52 query `win`
/// has queued, and carry out every OSC 52 write it has queued. Returns the
/// toasts for the writes that were carried out; the caller routes them (see
/// [`FreminalGui::route_osc52_toasts`]).
///
/// Each query reads the selection its location is, and each write goes to every
/// location it names. A selection the platform lacks answers a query with an
/// empty payload (the read comes back unsupported) and ignores a write.
pub(super) fn request_queued(
    win: &mut PerWindowState,
    window_id: WindowId,
    handle: &WindowHandle<'_>,
) -> Vec<Osc52Toast> {
    let (osc52_writes, order) = win.clipboard_reads.take_queued_writes();
    let toasts = apply_writes_in_order(
        osc52_writes,
        order,
        &mut win.clipboard_reads.kitty_writes,
        |write| apply_osc52_write(write, window_id, handle),
        |kind| handle.clipboard_supports(kind),
        |kind, content| handle.set_clipboard_content(window_id, kind, content),
    );
    win.clipboard_reads
        .kitty_reads
        .apply_queued(&mut HandleStarter { window_id, handle });
    win.clipboard_reads
        .request_queued(|kind| handle.request_clipboard_text(window_id, kind));
    toasts
}

/// Carry out the queued OSC 52 writes and the kitty clipboard writes in the
/// order they arrived, and return the toasts the OSC 52 ones earn.
///
/// Two writes to one selection must leave the later one on the clipboard
/// whichever protocol made it, so the two kinds are applied in one ordered
/// pass, `order` naming which kind comes next. `osc52` carries out one OSC 52
/// write; `support` and `start` are for the kitty ones (see
/// [`KittyWrites::apply_next`]). A write the order does not account for is
/// carried out after the rest; the app never queues one without it.
fn apply_writes_in_order<T: Copy + Eq + Hash>(
    osc52_writes: Vec<Osc52Write>,
    order: VecDeque<WriteSource>,
    kitty: &mut KittyWrites<T>,
    mut osc52: impl FnMut(&Osc52Write) -> Option<Osc52Toast>,
    support: impl Fn(SelectionKind) -> SelectionAvailability,
    mut start: impl FnMut(SelectionKind, ClipboardContent) -> T,
) -> Vec<Osc52Toast> {
    let mut toasts = Vec::new();
    let mut osc52_writes = osc52_writes.into_iter();
    for source in order {
        match source {
            WriteSource::Osc52 => {
                if let Some(write) = osc52_writes.next() {
                    toasts.extend(osc52(&write));
                }
            }
            WriteSource::Kitty => {
                let _ = kitty.apply_next(&support, &mut start);
            }
        }
    }
    for write in osc52_writes {
        toasts.extend(osc52(&write));
    }
    kitty.apply_queued(&support, &mut start);
    toasts
}

/// What became of a finished read offered to the kitty clipboard reads.
#[derive(Debug)]
enum KittyRoute {
    /// A kitty read was waiting for it and has taken it, asking for its next
    /// type through the starter or answering its program.
    Finished,
    /// No kitty read was waiting for it; the outcome is handed back.
    Unclaimed(ReadOutcome),
}

/// Give a finished read to the kitty read waiting for it, if there is one.
fn route_kitty_read(
    kitty_reads: &mut KittyReads<ReadToken>,
    token: ReadToken,
    outcome: ReadOutcome,
    starter: &mut impl ReadStarter<ReadToken>,
) -> KittyRoute {
    if !kitty_reads.owns(token) {
        return KittyRoute::Unclaimed(outcome);
    }
    kitty_reads.finish(token, outcome, starter);
    KittyRoute::Finished
}

/// The windowing layer, as kitty clipboard reads start their reads on it.
struct HandleStarter<'a, 'h> {
    window_id: WindowId,
    handle: &'a WindowHandle<'h>,
}

impl ReadStarter<ReadToken> for HandleStarter<'_, '_> {
    fn support(&self, kind: SelectionKind) -> (SelectionAvailability, MimeSupport) {
        (
            self.handle.clipboard_supports(kind),
            self.handle.clipboard_mime_support(kind),
        )
    }

    fn list(&mut self, kind: SelectionKind) -> ReadToken {
        self.handle
            .request_clipboard_mime_list(self.window_id, kind)
    }

    fn text(&mut self, kind: SelectionKind) -> ReadToken {
        self.handle.request_clipboard_text(self.window_id, kind)
    }

    fn mime(&mut self, kind: SelectionKind, mime: MimeType) -> ReadToken {
        self.handle
            .request_clipboard_mime(self.window_id, kind, mime)
    }
}

#[cfg(test)]
mod tests {
    use crossbeam_channel::Receiver;
    use freminal_common::config::{ClipboardWritePolicy, Config};
    use freminal_terminal_emulator::interface::TerminalEmulator;
    use freminal_terminal_emulator::io::WindowCommand;
    use freminal_windowing::ClipboardError;

    use super::*;
    use crate::gui::frame_drain::{CellPixels, WindowFocus, drain_window_manipulation_commands};
    use crate::gui::test_support::{RecordingSink, feed_window_commands, gui_with_windows};
    use crate::gui::viewport_effects::ViewportFacts;

    /// [`complete_clipboard_read`] under the default security policy, which
    /// lets a query that was asked for be answered with the clipboard.
    fn complete(
        win: &mut PerWindowState,
        token: ReadToken,
        outcome: ReadOutcome,
    ) -> ReadCompletion {
        complete_clipboard_read(win, token, outcome, &reads_allowed())
    }

    /// The `[security]` section as it stands when reads are allowed.
    fn reads_allowed() -> SecurityConfig {
        SecurityConfig {
            allow_clipboard_read: true,
            ..SecurityConfig::default()
        }
    }

    /// The `[security]` section after the user turned reads off.
    fn reads_denied() -> SecurityConfig {
        SecurityConfig {
            allow_clipboard_read: false,
            ..SecurityConfig::default()
        }
    }

    fn text(s: &str) -> ReadOutcome {
        ReadOutcome::Text(s.to_owned())
    }

    /// A pane's reply channel, the receiving end, and a query on it.
    fn query_on_new_channel(
        location: Osc52Location,
    ) -> (Arc<Sender<InputEvent>>, Receiver<InputEvent>, Osc52Query) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let tx = Arc::new(tx);
        let query = Osc52Query::new(&tx, location, OscTerminator::St);
        (tx, rx, query)
    }

    fn collected(queries: Vec<Osc52Query>) -> Osc52Events {
        Osc52Events {
            toasts: Vec::new(),
            queries,
            writes: Vec::new(),
            kitty_writes: Vec::new(),
            write_order: Vec::new(),
            kitty_reads: Vec::new(),
        }
    }

    /// A token source handing out 100, 101, ...
    fn tokens() -> impl FnMut(SelectionKind) -> ReadToken {
        let mut next = 100;
        move |_| {
            let token = ReadToken(next);
            next += 1;
            token
        }
    }

    fn window() -> PerWindowState {
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        gui.windows
            .remove(&WindowId::for_test(1))
            .unwrap_or_else(|| panic!("the fixture has window 1"))
    }

    /// Record a paste request for the pane that is active now, as a bound
    /// paste does.
    fn track_paste(win: &mut PerWindowState, token: ReadToken, mode: PasteGuardMode) {
        let pane = win.tabs.active_tab().active_pane;
        win.clipboard_reads
            .track_paste(token, pane, mode, PasteAudience::everyone());
    }

    /// A window of `tabs` tabs with one pane each, and the pane ids in tab order.
    fn window_with_tabs(tabs: u64) -> (PerWindowState, Vec<PaneId>) {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[tabs]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .unwrap_or_else(|| panic!("the fixture has window 1"));
        let ids = panes
            .into_iter()
            .flatten()
            .map(|(id, _receiver)| id)
            .collect();
        // Adding a tab makes it the active one; start on the first.
        win.tabs
            .switch_to(0)
            .unwrap_or_else(|e| panic!("switch to the first tab: {e:?}"));
        (win, ids)
    }

    /// Take the paste stashed in pane `pane`, wherever it is.
    fn stashed_in(win: &mut PerWindowState, pane: PaneId) -> Option<PendingPaste> {
        win.tabs
            .iter_mut()
            .find_map(|tab| tab.pane_tree.find_mut(pane))
            .and_then(|pane| pane.view_state.pending_pastes.pop_front())
    }

    fn stashed(win: &mut PerWindowState) -> Option<PendingPaste> {
        win.tabs
            .active_tab_mut()
            .active_pane_mut()
            .and_then(|pane| pane.view_state.pending_pastes.pop_front())
    }

    fn only_reply(rx: &Receiver<InputEvent>) -> GuiReply {
        let Ok(InputEvent::Reply(reply)) = rx.try_recv() else {
            panic!("expected one reply on the channel");
        };
        assert!(rx.try_recv().is_err(), "exactly one reply");
        reply
    }

    // ── the reply payload ────────────────────────────────────────────────

    #[test]
    fn the_payload_is_the_base64_of_the_text() {
        assert_eq!(reply_payload(&text("hello")), "aGVsbG8=");
        let multibyte = "h\u{e9}llo \u{2014} \u{2713}";
        assert_eq!(
            reply_payload(&text(multibyte)),
            encode(multibyte.as_bytes())
        );
    }

    #[test]
    fn the_payload_is_empty_for_every_outcome_without_text() {
        for outcome in [
            ReadOutcome::Empty,
            text(""),
            ReadOutcome::MimeList(Vec::new()),
            ReadOutcome::Bytes(Arc::from(&b"x"[..])),
            ReadOutcome::Unsupported,
            ReadOutcome::Failed(ClipboardError::Unavailable),
            ReadOutcome::Failed(ClipboardError::TimedOut),
        ] {
            assert_eq!(reply_payload(&outcome), "", "{outcome:?}");
        }
    }

    #[test]
    fn the_payload_is_truncated_to_the_cap_and_not_before() {
        let at_cap = "a".repeat(MAX_CLIPBOARD_BYTES);
        assert_eq!(reply_payload(&text(&at_cap)), encode(at_cap.as_bytes()));

        let over = "b".repeat(MAX_CLIPBOARD_BYTES + 10);
        assert_eq!(
            reply_payload(&text(&over)),
            encode(&over.as_bytes()[..MAX_CLIPBOARD_BYTES])
        );
    }

    #[test]
    fn a_truncated_payload_never_splits_a_character() {
        // A three-byte character straddles the cap: its first byte is the last
        // one inside it.
        let mut straddling = "a".repeat(MAX_CLIPBOARD_BYTES - 1);
        straddling.push('\u{2713}');
        straddling.push_str("tail");
        assert!(straddling.len() > MAX_CLIPBOARD_BYTES);
        assert!(!straddling.is_char_boundary(MAX_CLIPBOARD_BYTES));

        let payload = reply_payload(&text(&straddling));
        let decoded = freminal_common::base64::decode_strict(payload.as_bytes())
            .unwrap_or_else(|e| panic!("the payload is strict base64: {e:?}"));
        let decoded = String::from_utf8(decoded)
            .unwrap_or_else(|_| panic!("the payload decodes to valid UTF-8"));
        assert!(decoded.len() <= MAX_CLIPBOARD_BYTES);
        assert_eq!(decoded, "a".repeat(MAX_CLIPBOARD_BYTES - 1));
    }

    // ── the token map ────────────────────────────────────────────────────

    #[test]
    fn queued_queries_are_requested_once_each_and_the_queue_is_emptied() {
        let mut reads = ClipboardReads::default();
        let (_tx_a, _rx_a, a) = query_on_new_channel(Osc52Location::Clipboard);
        let (_tx_b, _rx_b, b) = query_on_new_channel(Osc52Location::Primary);
        let mut events = collected(vec![a, b]);
        reads.queue_osc52_queries(&mut events);
        assert!(events.queries.is_empty(), "the events no longer hold them");

        let mut asked = 0;
        let mut next = tokens();
        reads.request_queued(|kind| {
            asked += 1;
            next(kind)
        });
        assert_eq!(asked, 2);
        assert_eq!(reads.awaiting_len(), 2);

        reads.request_queued(|_| panic!("nothing is queued any more"));
        assert_eq!(reads.awaiting_len(), 2);
    }

    #[test]
    fn nothing_queued_requests_nothing() {
        let mut reads = ClipboardReads::default();
        reads.request_queued(|_| panic!("no query is queued"));
        assert_eq!(reads.awaiting_len(), 0);
    }

    #[test]
    fn a_completion_removes_its_record_and_a_second_one_finds_none() {
        let mut reads = ClipboardReads::default();
        reads.track_paste(
            ReadToken(7),
            PaneId::first(),
            PasteGuardMode::Enforced,
            PasteAudience::everyone(),
        );
        assert!(matches!(
            reads.finish(ReadToken(7)),
            Some(ReadPurpose::Paste {
                guard_mode: PasteGuardMode::Enforced,
                ..
            })
        ));
        assert!(reads.finish(ReadToken(7)).is_none());
        assert!(reads.finish(ReadToken(8)).is_none());
    }

    // ── OSC 52 answers ───────────────────────────────────────────────────

    #[test]
    fn an_osc52_answer_is_the_clipboard_reply_for_its_selector() {
        let mut win = window();
        let (_tx, rx, query) = query_on_new_channel(Osc52Location::Clipboard);
        win.clipboard_reads
            .queue_osc52_queries(&mut collected(vec![query]));
        let mut next = tokens();
        win.clipboard_reads.request_queued(&mut next);

        let completion = complete(&mut win, ReadToken(100), text("hello"));
        assert_eq!(completion, ReadCompletion::NothingToShow);
        assert_eq!(
            only_reply(&rx),
            GuiReply::Clipboard {
                selection: "c".into(),
                base64_payload: "aGVsbG8=".to_owned(),
                terminator: OscTerminator::St,
            }
        );
    }

    #[test]
    fn an_osc52_answer_ends_with_the_terminator_its_query_ended_with() {
        let mut win = window();
        let (tx, rx, _) = query_on_new_channel(Osc52Location::Clipboard);
        let query = Osc52Query::new(&tx, Osc52Location::Clipboard, OscTerminator::Bel);
        win.clipboard_reads
            .queue_osc52_queries(&mut collected(vec![query]));
        let mut next = tokens();
        win.clipboard_reads.request_queued(&mut next);

        complete(&mut win, ReadToken(100), text("hello"));
        assert_eq!(
            only_reply(&rx),
            GuiReply::Clipboard {
                selection: "c".into(),
                base64_payload: "aGVsbG8=".to_owned(),
                terminator: OscTerminator::Bel,
            }
        );
    }

    #[test]
    fn a_query_whose_permission_was_withdrawn_before_the_read_finished_gets_an_empty_reply() {
        let mut win = window();
        let (_tx, rx, query) = query_on_new_channel(Osc52Location::Clipboard);
        win.clipboard_reads
            .queue_osc52_queries(&mut collected(vec![query]));
        win.clipboard_reads.request_queued(tokens());

        // The read was asked for while reads were allowed; the user turns the
        // setting off before it finishes, and it finishes with text.
        let completion =
            complete_clipboard_read(&mut win, ReadToken(100), text("secret"), &reads_denied());

        assert_eq!(completion, ReadCompletion::NothingToShow);
        assert_eq!(
            only_reply(&rx),
            GuiReply::Clipboard {
                selection: "c".into(),
                base64_payload: String::new(),
                terminator: OscTerminator::St,
            },
            "the same reply a denied or failed read gets"
        );
        assert_eq!(win.clipboard_reads.awaiting_len(), 0, "the record is gone");
    }

    #[test]
    fn withdrawing_read_permission_does_not_affect_a_paste_read() {
        let mut win = window();
        track_paste(&mut win, ReadToken(1), PasteGuardMode::Enforced);

        let completion =
            complete_clipboard_read(&mut win, ReadToken(1), text("ls"), &reads_denied());

        assert_eq!(completion, ReadCompletion::FrameNeeded);
        assert_eq!(
            stashed(&mut win).map(|paste| paste.text),
            Some("ls".to_owned())
        );
    }

    #[test]
    fn an_empty_clipboard_answers_with_an_empty_payload() {
        let mut win = window();
        let (_tx, rx, query) = query_on_new_channel(Osc52Location::Primary);
        win.clipboard_reads
            .queue_osc52_queries(&mut collected(vec![query]));
        win.clipboard_reads.request_queued(tokens());

        complete(&mut win, ReadToken(100), ReadOutcome::Empty);
        assert_eq!(
            only_reply(&rx),
            GuiReply::Clipboard {
                selection: "p".into(),
                base64_payload: String::new(),
                terminator: OscTerminator::St,
            }
        );
    }

    #[test]
    fn a_failed_read_answers_with_an_empty_payload() {
        let mut win = window();
        let (_tx, rx, query) = query_on_new_channel(Osc52Location::Clipboard);
        win.clipboard_reads
            .queue_osc52_queries(&mut collected(vec![query]));
        win.clipboard_reads.request_queued(tokens());

        complete(
            &mut win,
            ReadToken(100),
            ReadOutcome::Failed(ClipboardError::TimedOut),
        );
        assert_eq!(
            only_reply(&rx),
            GuiReply::Clipboard {
                selection: "c".into(),
                base64_payload: String::new(),
                terminator: OscTerminator::St,
            }
        );
    }

    #[test]
    fn an_answer_for_a_pane_that_closed_in_between_goes_nowhere() {
        let mut win = window();
        let (tx, rx, query) = query_on_new_channel(Osc52Location::Clipboard);
        win.clipboard_reads
            .queue_osc52_queries(&mut collected(vec![query]));
        win.clipboard_reads.request_queued(tokens());
        // The pane closes: its reply channel's owner is dropped. The record
        // holds only a `Weak`, so it did not keep the channel alive.
        drop(tx);

        let completion = complete(&mut win, ReadToken(100), text("secret"));
        assert_eq!(completion, ReadCompletion::NothingToShow);
        assert!(rx.try_recv().is_err(), "nothing was sent");
        assert_eq!(win.clipboard_reads.awaiting_len(), 0, "the record is gone");
    }

    #[test]
    fn two_queries_are_answered_each_on_its_own_pane() {
        let mut win = window();
        let (_tx_a, rx_a, a) = query_on_new_channel(Osc52Location::Clipboard);
        let (_tx_b, rx_b, b) = query_on_new_channel(Osc52Location::Primary);
        win.clipboard_reads
            .queue_osc52_queries(&mut collected(vec![a, b]));
        win.clipboard_reads.request_queued(tokens());

        complete(&mut win, ReadToken(101), text("for b"));
        complete(&mut win, ReadToken(100), text("for a"));
        assert_eq!(
            only_reply(&rx_a),
            GuiReply::Clipboard {
                selection: "c".into(),
                base64_payload: encode(b"for a"),
                terminator: OscTerminator::St,
            }
        );
        assert_eq!(
            only_reply(&rx_b),
            GuiReply::Clipboard {
                selection: "p".into(),
                base64_payload: encode(b"for b"),
                terminator: OscTerminator::St,
            }
        );
    }

    #[test]
    fn an_unknown_token_does_nothing() {
        let mut win = window();
        let completion = complete(&mut win, ReadToken(5), text("stray"));
        assert_eq!(completion, ReadCompletion::NothingToShow);
        assert!(stashed(&mut win).is_none());
    }

    #[test]
    fn each_queued_query_reads_the_selection_its_location_is() {
        let mut reads = ClipboardReads::default();
        let (_tx_a, _rx_a, a) = query_on_new_channel(Osc52Location::Primary);
        let (_tx_b, _rx_b, b) = query_on_new_channel(Osc52Location::Clipboard);
        reads.queue_osc52_queries(&mut collected(vec![a, b]));

        let mut asked = Vec::new();
        let mut next = tokens();
        reads.request_queued(|kind| {
            asked.push(kind);
            next(kind)
        });
        assert_eq!(asked, [SelectionKind::Primary, SelectionKind::Clipboard]);
    }

    #[test]
    fn a_primary_query_is_answered_with_p() {
        let mut win = window();
        let (_tx, rx, query) = query_on_new_channel(Osc52Location::Primary);
        win.clipboard_reads
            .queue_osc52_queries(&mut collected(vec![query]));
        win.clipboard_reads.request_queued(tokens());

        complete(&mut win, ReadToken(100), text("primary text"));
        assert_eq!(
            only_reply(&rx),
            GuiReply::Clipboard {
                selection: "p".into(),
                base64_payload: encode(b"primary text"),
                terminator: OscTerminator::St,
            }
        );
    }

    #[test]
    fn a_query_for_an_unsupported_selection_gets_an_empty_framed_payload_with_its_own_pc() {
        let mut win = window();
        let (_tx, rx, query) = query_on_new_channel(Osc52Location::Primary);
        win.clipboard_reads
            .queue_osc52_queries(&mut collected(vec![query]));
        win.clipboard_reads.request_queued(tokens());

        complete(&mut win, ReadToken(100), ReadOutcome::Unsupported);
        assert_eq!(
            only_reply(&rx),
            GuiReply::Clipboard {
                selection: "p".into(),
                base64_payload: String::new(),
                terminator: OscTerminator::St,
            }
        );
    }

    // ── kitty clipboard reads ────────────────────────────────────────────

    /// A windowing layer that hands out the tokens 200, 201, ... for reads of
    /// anything, as the real one does from one allocator.
    struct NumberingStarter(u64);

    impl ReadStarter<ReadToken> for NumberingStarter {
        fn support(&self, _kind: SelectionKind) -> (SelectionAvailability, MimeSupport) {
            (SelectionAvailability::Available, MimeSupport::AnyMime)
        }

        fn list(&mut self, _kind: SelectionKind) -> ReadToken {
            self.next()
        }

        fn text(&mut self, _kind: SelectionKind) -> ReadToken {
            self.next()
        }

        fn mime(&mut self, _kind: SelectionKind, _mime: MimeType) -> ReadToken {
            self.next()
        }
    }

    impl NumberingStarter {
        fn next(&mut self) -> ReadToken {
            let token = ReadToken(self.0);
            self.0 += 1;
            token
        }
    }

    fn kitty_read_on(
        win: &mut PerWindowState,
        tx: &Arc<Sender<InputEvent>>,
        request: freminal_common::buffer_states::window_manipulation::KittyClipboardReadRequest,
    ) {
        use freminal_common::buffer_states::kitty_clipboard::ClipboardLocation;
        let mut events = collected(Vec::new());
        events
            .kitty_reads
            .push(super::super::kitty_clipboard::KittyReadRequest::new(
                tx,
                None,
                ClipboardLocation::Clipboard,
                request,
            ));
        win.clipboard_reads.queue_osc52_queries(&mut events);
        win.clipboard_reads
            .kitty_reads
            .apply_queued(&mut NumberingStarter(200));
    }

    #[test]
    fn a_kitty_read_asks_for_its_types_in_turn_and_answers_once_complete() {
        use freminal_common::buffer_states::kitty_clipboard::ClipboardBytes;
        use freminal_common::buffer_states::window_manipulation::KittyClipboardReadRequest;
        use freminal_terminal_emulator::io::KittyClipboardReadOutcome;

        let mut win = window();
        let (tx, rx) = crossbeam_channel::unbounded();
        let tx = Arc::new(tx);
        kitty_read_on(
            &mut win,
            &tx,
            KittyClipboardReadRequest::Types(vec![
                ClipboardBytes::new(b"text/plain".to_vec()),
                ClipboardBytes::new(b"image/png".to_vec()),
            ]),
        );
        assert_eq!(
            win.clipboard_reads.awaiting_len(),
            0,
            "not a recorded purpose"
        );

        // The first type is out; the second is asked for when it is answered.
        let mut next = NumberingStarter(201);
        assert!(win.clipboard_reads.kitty_reads.owns(ReadToken(200)));
        assert!(!win.clipboard_reads.kitty_reads.owns(ReadToken(201)));
        win.clipboard_reads.kitty_reads.finish(
            ReadToken(200),
            ReadOutcome::Bytes(Arc::from(&b"txt"[..])),
            &mut next,
        );
        assert!(rx.try_recv().is_err(), "one type is still outstanding");
        assert!(win.clipboard_reads.kitty_reads.owns(ReadToken(201)));
        win.clipboard_reads.kitty_reads.finish(
            ReadToken(201),
            ReadOutcome::Bytes(Arc::from(&b"png"[..])),
            &mut next,
        );

        assert_eq!(
            only_reply(&rx),
            GuiReply::KittyClipboardData {
                tag: None,
                outcome: KittyClipboardReadOutcome::Types(vec![
                    ("text/plain".to_owned(), Arc::from(&b"txt"[..])),
                    ("image/png".to_owned(), Arc::from(&b"png"[..])),
                ]),
            }
        );
    }

    #[test]
    fn a_finished_read_is_routed_to_the_kitty_read_that_owns_it_or_handed_back() {
        use freminal_common::buffer_states::kitty_clipboard::ClipboardBytes;
        use freminal_common::buffer_states::window_manipulation::KittyClipboardReadRequest;

        let mut win = window();
        let (tx, rx) = crossbeam_channel::unbounded();
        let tx = Arc::new(tx);
        kitty_read_on(
            &mut win,
            &tx,
            KittyClipboardReadRequest::Types(vec![
                ClipboardBytes::new(b"text/plain".to_vec()),
                ClipboardBytes::new(b"image/png".to_vec()),
            ]),
        );
        let reads = &mut win.clipboard_reads.kitty_reads;
        let mut next = NumberingStarter(201);

        // A token no kitty read waits for falls through, outcome intact.
        let stranger = ReadOutcome::Text("t".to_owned());
        let KittyRoute::Unclaimed(back) =
            route_kitty_read(reads, ReadToken(999), stranger.clone(), &mut next)
        else {
            panic!("a token nobody owns is not claimed");
        };
        assert_eq!(back, stranger);
        assert_eq!(next.0, 201, "nothing was started");

        // The first type's answer is taken and starts the second type.
        let routed = route_kitty_read(
            reads,
            ReadToken(200),
            ReadOutcome::Bytes(Arc::from(&b"txt"[..])),
            &mut next,
        );
        assert!(matches!(routed, KittyRoute::Finished));
        assert_eq!(next.0, 202, "the next type was started");
        assert!(reads.owns(ReadToken(201)));
        assert!(rx.try_recv().is_err(), "the read is not answered yet");
    }

    #[test]
    fn a_kitty_read_answer_for_a_pane_that_closed_in_between_goes_nowhere() {
        use freminal_common::buffer_states::window_manipulation::KittyClipboardReadRequest;

        let mut win = window();
        let (tx, rx) = crossbeam_channel::unbounded();
        let tx = Arc::new(tx);
        kitty_read_on(&mut win, &tx, KittyClipboardReadRequest::List);
        drop(tx);

        win.clipboard_reads.kitty_reads.finish(
            ReadToken(200),
            ReadOutcome::Empty,
            &mut NumberingStarter(201),
        );
        assert!(rx.try_recv().is_err(), "nothing was sent");
        assert!(!win.clipboard_reads.kitty_reads.owns(ReadToken(200)));
    }

    #[test]
    fn a_kitty_read_does_not_disturb_an_osc52_query_waiting_beside_it() {
        use freminal_common::buffer_states::window_manipulation::KittyClipboardReadRequest;

        let mut win = window();
        let (_tx_q, rx_q, query) = query_on_new_channel(Osc52Location::Clipboard);
        win.clipboard_reads
            .queue_osc52_queries(&mut collected(vec![query]));
        win.clipboard_reads.request_queued(tokens());

        let (tx, rx) = crossbeam_channel::unbounded();
        let tx = Arc::new(tx);
        kitty_read_on(&mut win, &tx, KittyClipboardReadRequest::List);

        complete(&mut win, ReadToken(100), text("clip"));
        assert_eq!(
            only_reply(&rx_q),
            GuiReply::Clipboard {
                selection: "c".into(),
                base64_payload: encode(b"clip"),
                terminator: OscTerminator::St,
            }
        );
        assert!(rx.try_recv().is_err(), "the kitty read is still waiting");
        assert!(win.clipboard_reads.kitty_reads.owns(ReadToken(200)));
    }

    // ── OSC 52 writes ────────────────────────────────────────────────────

    const AVAILABLE: SelectionAvailability = SelectionAvailability::Available;

    /// The pane the writes under test come from.
    fn test_origin() -> (WindowId, PaneId) {
        (WindowId::for_test(1), PaneId::first())
    }

    #[test]
    fn queued_writes_are_taken_once_and_in_order() {
        let mut reads = ClipboardReads::default();
        let first = Osc52Write {
            selection: Osc52Selection::Primary,
            bytes: Osc52Payload::new(b"one".to_vec()),
            origin: test_origin(),
        };
        let second = Osc52Write {
            selection: Osc52Selection::Clipboard,
            bytes: Osc52Payload::new(Vec::new()),
            origin: test_origin(),
        };
        let mut events = Osc52Events {
            toasts: Vec::new(),
            queries: Vec::new(),
            writes: vec![first.clone(), second.clone()],
            kitty_writes: Vec::new(),
            write_order: vec![WriteSource::Osc52, WriteSource::Osc52],
            kitty_reads: Vec::new(),
        };
        reads.queue_osc52_queries(&mut events);
        assert!(events.writes.is_empty(), "the events no longer hold them");

        let (writes, order) = reads.take_queued_writes();
        assert_eq!(writes, [first, second]);
        assert_eq!(order, [WriteSource::Osc52, WriteSource::Osc52]);
        let (writes, order) = reads.take_queued_writes();
        assert_eq!(writes, vec![]);
        assert_eq!(order, []);
    }

    /// What one ordered pass of writes did, in the order it did it.
    #[derive(Debug, PartialEq, Eq)]
    enum Applied {
        Osc52(Vec<u8>),
        Kitty(Vec<u8>),
    }

    fn osc52_write(bytes: &[u8]) -> Osc52Write {
        Osc52Write {
            selection: Osc52Selection::Clipboard,
            bytes: Osc52Payload::new(bytes.to_vec()),
            origin: test_origin(),
        }
    }

    fn kitty_write(
        tx: &Arc<Sender<InputEvent>>,
        bytes: &[u8],
    ) -> crate::gui::kitty_clipboard::KittyWriteRequest {
        let data =
            freminal_common::buffer_states::window_manipulation::KittyClipboardWriteData::new(
                vec![("text/plain".to_owned(), bytes.to_vec())],
                Vec::new(),
            );
        crate::gui::kitty_clipboard::admit_write(tx, None, ClipboardLocation::Clipboard, data)
            .unwrap_or_else(|status| panic!("an admissible write, got {status:?}"))
    }

    /// Run the writes `arrivals` names through one ordered pass, and say what
    /// was applied and in which order.
    fn applied_in_order(arrivals: &[WriteSource]) -> Vec<Applied> {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let tx = Arc::new(tx);
        let mut osc52_writes = Vec::new();
        let mut kitty_requests = Vec::new();
        for (n, source) in arrivals.iter().enumerate() {
            let value = vec![u8::try_from(n).unwrap_or(0)];
            match source {
                WriteSource::Osc52 => osc52_writes.push(osc52_write(&value)),
                WriteSource::Kitty => kitty_requests.push(kitty_write(&tx, &value)),
            }
        }
        let mut kitty = KittyWrites::<u32>::default();
        kitty.queue(&mut kitty_requests);
        let log = std::cell::RefCell::new(Vec::new());
        let _toasts = apply_writes_in_order(
            osc52_writes,
            arrivals.iter().copied().collect(),
            &mut kitty,
            |write| {
                log.borrow_mut()
                    .push(Applied::Osc52(write.bytes.as_slice().to_vec()));
                None
            },
            |_| AVAILABLE,
            |_, content| {
                let bytes = content
                    .bytes_for(&MimeType::text_plain())
                    .map(|b| b.to_vec())
                    .unwrap_or_default();
                log.borrow_mut().push(Applied::Kitty(bytes));
                1_u32
            },
        );
        log.into_inner()
    }

    #[test]
    fn a_kitty_write_that_arrived_before_an_osc52_write_is_applied_first_so_osc52_wins() {
        let applied = applied_in_order(&[WriteSource::Kitty, WriteSource::Osc52]);
        assert_eq!(applied, [Applied::Kitty(vec![0]), Applied::Osc52(vec![1])]);
    }

    #[test]
    fn an_osc52_write_that_arrived_before_a_kitty_write_is_applied_first_so_kitty_wins() {
        let applied = applied_in_order(&[WriteSource::Osc52, WriteSource::Kitty]);
        assert_eq!(applied, [Applied::Osc52(vec![0]), Applied::Kitty(vec![1])]);
    }

    #[test]
    fn interleaved_writes_keep_their_arrival_order() {
        use WriteSource::{Kitty, Osc52};
        let applied = applied_in_order(&[Osc52, Kitty, Osc52, Kitty, Kitty]);
        assert_eq!(
            applied,
            [
                Applied::Osc52(vec![0]),
                Applied::Kitty(vec![1]),
                Applied::Osc52(vec![2]),
                Applied::Kitty(vec![3]),
                Applied::Kitty(vec![4]),
            ]
        );
    }

    #[test]
    fn a_write_to_a_selection_that_carries_any_format_is_one_text_plain_entry_of_the_bytes() {
        let bytes = [0xff, 0x00, 0xfe, b'a'];
        let Osc52WritePlan::Content(content) =
            plan_osc52_write(AVAILABLE, MimeSupport::AnyMime, &bytes)
        else {
            panic!("expected a content write");
        };
        assert_eq!(content.entries.len(), 1);
        assert_eq!(content.aliases, vec![]);
        let (mime, stored) = &content.entries[0];
        assert_eq!(*mime, MimeType::text_plain());
        assert_eq!(&**stored, &bytes[..], "the bytes are stored unchanged");
    }

    #[test]
    fn a_write_to_a_text_only_selection_is_text_when_the_bytes_are_utf8() {
        assert_eq!(
            plan_osc52_write(AVAILABLE, MimeSupport::TextOnly, "h\u{e9}llo".as_bytes()),
            Osc52WritePlan::Text("h\u{e9}llo".to_owned())
        );
    }

    #[test]
    fn a_non_utf8_write_to_a_text_only_selection_is_ignored_not_converted() {
        assert_eq!(
            plan_osc52_write(AVAILABLE, MimeSupport::TextOnly, &[b'a', 0xff, b'b']),
            Osc52WritePlan::Ignore(Osc52WriteIgnored::BinaryOnTextOnlySelection)
        );
    }

    #[test]
    fn an_empty_write_clears_the_selection_in_both_forms() {
        assert_eq!(
            plan_osc52_write(AVAILABLE, MimeSupport::TextOnly, b""),
            Osc52WritePlan::Text(String::new())
        );
        let Osc52WritePlan::Content(content) =
            plan_osc52_write(AVAILABLE, MimeSupport::AnyMime, b"")
        else {
            panic!("expected a content write");
        };
        assert_eq!(content.text_plain().map(|bytes| bytes.len()), Some(0));
    }

    #[test]
    fn a_write_to_an_unavailable_selection_is_ignored_whatever_the_bytes() {
        for mime in [MimeSupport::AnyMime, MimeSupport::TextOnly] {
            assert_eq!(
                plan_osc52_write(SelectionAvailability::Unavailable, mime, b"x"),
                Osc52WritePlan::Ignore(Osc52WriteIgnored::Unsupported)
            );
        }
    }

    #[test]
    fn a_write_goes_to_every_location_it_names_on_that_locations_selection() {
        let write = Osc52Write {
            selection: Osc52Selection::PrimaryThenClipboard,
            bytes: Osc52Payload::new(b"x".to_vec()),
            origin: test_origin(),
        };
        let plans = osc52_write_plans(&write, |kind| match kind {
            SelectionKind::Clipboard => (AVAILABLE, MimeSupport::TextOnly),
            SelectionKind::Primary => (SelectionAvailability::Unavailable, MimeSupport::TextOnly),
        });
        assert_eq!(
            plans,
            [
                (
                    SelectionKind::Primary,
                    Osc52WritePlan::Ignore(Osc52WriteIgnored::Unsupported)
                ),
                (
                    SelectionKind::Clipboard,
                    Osc52WritePlan::Text("x".to_owned())
                ),
            ]
        );
    }

    /// Feed `output` to a real emulator for the pane at each of `tabs`, run the
    /// frame's drain over the window, carry the writes out on a platform with
    /// both selections, and raise the toasts.
    ///
    /// Returns the locations written, in order, how many toasts were raised,
    /// and the titles left on the stack.
    fn osc52_output_to_toasts(
        config: &Config,
        tab_outputs: &[&[u8]],
    ) -> (Vec<SelectionKind>, usize, Vec<String>) {
        let id = WindowId::for_test(1);
        let tab_count = u64::try_from(tab_outputs.len()).expect("a handful of tabs");
        let (mut gui, mut panes) = gui_with_windows(config, &[tab_count]);
        for ((pane, _rx), output) in panes.remove(0).into_iter().zip(tab_outputs) {
            let feed = feed_window_commands(&mut gui, id, pane);
            let (mut emulator, _pty_rx) = TerminalEmulator::new_headless(None);
            emulator.handle_incoming_data(output);
            for command in std::mem::take(&mut emulator.internal.window_commands) {
                feed.send(WindowCommand::Viewport(command));
            }
        }

        let win = gui.windows.get_mut(&id).expect("window 1 exists");
        let mut events = drain_window_manipulation_commands(
            &ViewportFacts::unknown(),
            &mut Vec::new(),
            &mut win.tabs,
            CellPixels {
                width: 8,
                height: 16,
            },
            WindowFocus::Focused,
            id,
            config,
        );
        win.clipboard_reads
            .queue_osc52_queries(&mut events.osc52_events);
        let (writes, order) = win.clipboard_reads.take_queued_writes();
        let mut written = Vec::new();
        let raised = apply_writes_in_order(
            writes,
            order,
            &mut KittyWrites::<u32>::default(),
            |write| {
                let plans = osc52_write_plans(write, |_| (AVAILABLE, MimeSupport::TextOnly));
                written.extend(plans.iter().map(|(kind, _)| *kind));
                osc52_write_toast(write, &plans)
            },
            |_| AVAILABLE,
            |_, _| 1_u32,
        );
        gui.route_osc52_toasts(&raised);
        let titles = gui.toasts.borrow().titles();
        (written, raised.len(), titles)
    }

    #[test]
    fn one_copy_sent_as_three_osc52_writes_shows_one_toast() {
        // What an application sends for one copy when it writes the clipboard,
        // PRIMARY and the clipboard again.
        let output = b"\x1b]52;c;dGVzdGluZyBvdXQ=\x1b\\\
            \x1b]52;p;dGVzdGluZyBvdXQ=\x1b\\\
            \x1b]52;c;dGVzdGluZyBvdXQ=\x1b\\";

        let (written, raised, shown) = osc52_output_to_toasts(&Config::default(), &[output]);

        assert_eq!(
            written,
            [
                SelectionKind::Clipboard,
                SelectionKind::Primary,
                SelectionKind::Clipboard
            ],
            "every write is still carried out"
        );
        assert_eq!(raised, 3, "each write has its toast to raise");
        assert_eq!(shown, ["Clipboard updated"]);
    }

    #[test]
    fn a_copy_in_a_window_without_frames_wakes_only_the_other_windows() {
        let (gui, _panes) = gui_with_windows(&Config::default(), &[1, 1]);
        let sink = RecordingSink::default();
        let toast = Osc52Toast {
            event: Osc52ToastEvent::Wrote { bytes: 3 },
            origin: test_origin(),
        };

        gui.show_withheld_osc52_toasts(WindowId::for_test(1), &[toast], &sink);
        assert_eq!(gui.toasts.borrow().titles(), ["Clipboard updated"]);
        assert_eq!(sink.requests(), [WindowId::for_test(2)]);

        gui.show_withheld_osc52_toasts(WindowId::for_test(1), &[], &sink);
        assert_eq!(sink.requests().len(), 1, "nothing new, nobody woken");
    }

    #[test]
    fn copies_of_different_sizes_show_a_toast_each() {
        let output = b"\x1b]52;c;b25l\x1b\\\x1b]52;c;dGhyZWU=\x1b\\";
        let (_, _, shown) = osc52_output_to_toasts(&Config::default(), &[output]);
        assert_eq!(shown, ["Clipboard updated", "Clipboard updated"]);
    }

    #[test]
    fn the_same_copy_from_two_panes_shows_two_toasts() {
        let mut config = Config::default();
        config.security.allow_clipboard_write = ClipboardWritePolicy::All;
        let output = b"\x1b]52;c;b25l\x1b\\";
        let (_, _, shown) = osc52_output_to_toasts(&config, &[output, output]);
        assert_eq!(shown, ["Clipboard updated", "Clipboard updated"]);
    }

    fn write_of(selection: Osc52Selection, bytes: &[u8]) -> Osc52Write {
        Osc52Write {
            selection,
            bytes: Osc52Payload::new(bytes.to_vec()),
            origin: test_origin(),
        }
    }

    #[test]
    fn a_write_to_an_unsupported_location_earns_no_toast() {
        let write = write_of(Osc52Selection::Primary, b"x");
        let plans = osc52_write_plans(&write, |_| {
            (SelectionAvailability::Unavailable, MimeSupport::TextOnly)
        });
        assert!(osc52_write_toast(&write, &plans).is_none());
    }

    #[test]
    fn a_binary_write_to_a_text_only_selection_earns_no_toast() {
        let write = write_of(Osc52Selection::Clipboard, &[0xff, 0xfe]);
        let plans = osc52_write_plans(&write, |_| (AVAILABLE, MimeSupport::TextOnly));
        assert!(osc52_write_toast(&write, &plans).is_none());
    }

    #[test]
    fn a_write_that_is_carried_out_earns_one_toast_with_its_byte_count() {
        let write = write_of(Osc52Selection::Clipboard, b"payload");
        let plans = osc52_write_plans(&write, |_| (AVAILABLE, MimeSupport::TextOnly));
        assert!(matches!(
            osc52_write_toast(&write, &plans),
            Some(Osc52Toast {
                event: Osc52ToastEvent::Wrote { bytes: 7 },
                ..
            })
        ));
    }

    #[test]
    fn a_two_location_write_toasts_once_when_both_are_written() {
        let write = write_of(Osc52Selection::ClipboardThenPrimary, b"abc");
        let plans = osc52_write_plans(&write, |_| (AVAILABLE, MimeSupport::AnyMime));
        assert_eq!(plans.len(), 2);
        assert!(matches!(
            osc52_write_toast(&write, &plans),
            Some(Osc52Toast {
                event: Osc52ToastEvent::Wrote { bytes: 3 },
                ..
            })
        ));
    }

    #[test]
    fn a_two_location_write_toasts_once_when_only_one_is_written() {
        let write = write_of(Osc52Selection::ClipboardThenPrimary, b"abc");
        let plans = osc52_write_plans(&write, |kind| match kind {
            SelectionKind::Clipboard => (AVAILABLE, MimeSupport::TextOnly),
            SelectionKind::Primary => (SelectionAvailability::Unavailable, MimeSupport::TextOnly),
        });
        assert!(matches!(
            osc52_write_toast(&write, &plans),
            Some(Osc52Toast {
                event: Osc52ToastEvent::Wrote { bytes: 3 },
                ..
            })
        ));
    }

    #[test]
    fn a_primary_write_reaches_primary_and_not_the_clipboard() {
        let write = Osc52Write {
            selection: Osc52Selection::Primary,
            bytes: Osc52Payload::new(b"sel".to_vec()),
            origin: test_origin(),
        };
        let plans = osc52_write_plans(&write, |_| (AVAILABLE, MimeSupport::TextOnly));
        assert_eq!(
            plans,
            [(
                SelectionKind::Primary,
                Osc52WritePlan::Text("sel".to_owned())
            )]
        );
    }

    // ── bound pastes ─────────────────────────────────────────────────────

    #[test]
    fn a_completed_paste_is_stashed_under_the_guard_mode_of_its_request() {
        for mode in [PasteGuardMode::Enforced, PasteGuardMode::Bypassed] {
            let mut win = window();
            track_paste(&mut win, ReadToken(1), mode);
            let completion = complete(&mut win, ReadToken(1), text("ls -la"));
            assert_eq!(completion, ReadCompletion::FrameNeeded);
            let paste = stashed(&mut win).unwrap_or_else(|| panic!("a paste was stashed"));
            assert_eq!(paste.text, "ls -la");
            assert_eq!(paste.guard_mode, mode);
        }
    }

    #[test]
    fn two_pastes_completing_before_a_frame_are_both_queued_in_order_with_their_own_modes() {
        // Two reads for one pane finish in the same delivery batch (a Paste
        // key autorepeating, a double middle click), before any frame drains
        // either. The second must not replace the first.
        let mut win = window();
        track_paste(&mut win, ReadToken(1), PasteGuardMode::Bypassed);
        track_paste(&mut win, ReadToken(2), PasteGuardMode::Enforced);

        for (token, body) in [(1, "first"), (2, "second")] {
            let completion = complete(&mut win, ReadToken(token), text(body));
            assert_eq!(completion, ReadCompletion::FrameNeeded);
        }

        let first = stashed(&mut win).unwrap_or_else(|| panic!("the first paste is queued"));
        assert_eq!(
            (first.text.as_str(), first.guard_mode),
            ("first", PasteGuardMode::Bypassed)
        );
        let second = stashed(&mut win).unwrap_or_else(|| panic!("the second paste is queued"));
        assert_eq!(
            (second.text.as_str(), second.guard_mode),
            ("second", PasteGuardMode::Enforced)
        );
        assert!(stashed(&mut win).is_none());
    }

    #[test]
    fn a_paste_completing_for_a_full_queue_is_dropped_and_the_queue_keeps_its_order() {
        use crate::gui::view_state::MAX_QUEUED_PASTES;

        let mut win = window();
        for (id, n) in (1_u64..).zip(0..=MAX_QUEUED_PASTES) {
            let token = ReadToken(id);
            track_paste(&mut win, token, PasteGuardMode::Enforced);
            complete(&mut win, token, text(&format!("paste {n}")));
        }

        for n in 0..MAX_QUEUED_PASTES {
            let paste = stashed(&mut win).unwrap_or_else(|| panic!("paste {n} is queued"));
            assert_eq!(paste.text, format!("paste {n}"));
        }
        assert!(
            stashed(&mut win).is_none(),
            "the one past the bound is gone"
        );
    }

    #[test]
    fn the_pasted_text_has_windows_line_endings_normalised() {
        let mut win = window();
        track_paste(&mut win, ReadToken(1), PasteGuardMode::Enforced);
        complete(&mut win, ReadToken(1), text("a\r\nb\r\n"));
        assert_eq!(
            stashed(&mut win).map(|paste| paste.text),
            Some("a\nb\n".to_owned())
        );
    }

    #[test]
    fn a_completion_after_any_number_of_other_reads_still_applies_its_own_mode() {
        // The read for the unguarded paste is slow (another client sends the
        // text); the reads asked for after it finish first, and one of them is
        // a guarded paste. Nothing about the order, or how long the slow one
        // took, changes which mode belongs to which text.
        let mut win = window();
        track_paste(&mut win, ReadToken(1), PasteGuardMode::Bypassed);
        track_paste(&mut win, ReadToken(2), PasteGuardMode::Enforced);

        complete(&mut win, ReadToken(2), text("guarded"));
        let second = stashed(&mut win).unwrap_or_else(|| panic!("the second paste"));
        assert_eq!(
            (second.text.as_str(), second.guard_mode),
            ("guarded", PasteGuardMode::Enforced)
        );

        complete(&mut win, ReadToken(1), text("unguarded"));
        let first = stashed(&mut win).unwrap_or_else(|| panic!("the first paste"));
        assert_eq!(
            (first.text.as_str(), first.guard_mode),
            ("unguarded", PasteGuardMode::Bypassed)
        );
    }

    #[test]
    fn a_request_that_never_completes_leaves_nothing_for_a_later_paste_to_inherit() {
        let mut win = window();
        // An unguarded paste was requested and its read never answers.
        track_paste(&mut win, ReadToken(1), PasteGuardMode::Bypassed);

        // A stray answer stashes nothing.
        let stray = complete(&mut win, ReadToken(2), text("stray"));
        assert_eq!(stray, ReadCompletion::NothingToShow);
        assert!(stashed(&mut win).is_none());

        // A later paste, with its own request, runs under its own mode.
        track_paste(&mut win, ReadToken(3), PasteGuardMode::Enforced);
        complete(&mut win, ReadToken(3), text("later"));
        let later = stashed(&mut win).unwrap_or_else(|| panic!("the later paste"));
        assert_eq!(later.guard_mode, PasteGuardMode::Enforced);
    }

    #[test]
    fn an_empty_or_failed_paste_stashes_nothing_and_asks_for_no_frame() {
        for outcome in [
            ReadOutcome::Empty,
            text(""),
            ReadOutcome::Unsupported,
            ReadOutcome::Failed(ClipboardError::Unavailable),
        ] {
            let mut win = window();
            track_paste(&mut win, ReadToken(1), PasteGuardMode::Bypassed);
            let completion = complete(&mut win, ReadToken(1), outcome);
            assert_eq!(completion, ReadCompletion::NothingToShow);
            assert!(stashed(&mut win).is_none());
        }
    }

    #[test]
    fn a_paste_lands_in_the_pane_that_asked_after_the_tab_changed() {
        let (mut win, panes) = window_with_tabs(2);
        let (asked, other) = (panes[0], panes[1]);
        assert_eq!(win.tabs.active_tab().active_pane, asked);
        track_paste(&mut win, ReadToken(1), PasteGuardMode::Enforced);

        // The user moves to the other tab while the read is outstanding.
        win.tabs
            .switch_to(1)
            .unwrap_or_else(|e| panic!("switch tab: {e:?}"));
        assert_eq!(win.tabs.active_tab().active_pane, other);

        let completion = complete(&mut win, ReadToken(1), text("ls"));
        assert_eq!(completion, ReadCompletion::FrameNeeded);
        assert!(
            stashed_in(&mut win, other).is_none(),
            "the pane now active gets nothing"
        );
        let paste = stashed_in(&mut win, asked)
            .unwrap_or_else(|| panic!("the pane that asked has the paste"));
        assert_eq!(paste.text, "ls");
        assert_eq!(paste.guard_mode, PasteGuardMode::Enforced);
        assert_eq!(win.clipboard_reads.awaiting_len(), 0);
    }

    #[test]
    fn a_paste_for_a_pane_that_closed_in_between_is_dropped_without_a_trace() {
        let (mut win, panes) = window_with_tabs(2);
        let (asked, other) = (panes[0], panes[1]);
        track_paste(&mut win, ReadToken(1), PasteGuardMode::Bypassed);

        // The asking pane's tab closes; the other becomes the only one.
        win.tabs
            .close_tab(0)
            .unwrap_or_else(|e| panic!("close tab: {e:?}"));
        assert_eq!(win.tabs.active_tab().active_pane, other);

        let completion = complete(&mut win, ReadToken(1), text("rm -rf"));
        assert_eq!(completion, ReadCompletion::NothingToShow);
        assert!(stashed_in(&mut win, asked).is_none());
        assert!(
            stashed_in(&mut win, other).is_none(),
            "the surviving pane gets nothing"
        );
        assert_eq!(win.clipboard_reads.awaiting_len(), 0, "no record is left");
    }

    // ── middle-click pastes ──────────────────────────────────────────────

    /// A window whose one tab holds two panes side by side, the first active.
    /// Returns the window, the two pane ids and the first pane's input
    /// receiver (what the pane that loses focus is told).
    fn window_with_two_panes() -> (PerWindowState, PaneId, PaneId, Receiver<InputEvent>) {
        use crate::gui::app_impl::window_bench::detached_pane;
        use crate::gui::panes::{PaneIdGenerator, SplitDirection};

        let (mut win, ids) = window_with_tabs(1);
        let first = ids[0];
        let mut generator = PaneIdGenerator::new(500);
        let second = generator.next_id();
        win.tabs
            .active_tab_mut()
            .pane_tree
            .split_with_id(first, SplitDirection::Horizontal, detached_pane(second).0)
            .unwrap_or_else(|e| panic!("split: {e:?}"));
        // The first pane's input channel is not the fixture's own receiver
        // once replaced, so take a fresh one to observe focus events.
        let (tx, rx) = crossbeam_channel::unbounded();
        if let Some(pane) = win.tabs.active_tab_mut().pane_tree.find_mut(first) {
            pane.input_tx = tx;
        }
        (win, first, second, rx)
    }

    #[test]
    fn a_middle_click_on_an_inactive_pane_focuses_it_then_pastes_into_it() {
        let (mut win, first, second, first_rx) = window_with_two_panes();
        assert_eq!(win.tabs.active_tab().active_pane, first);

        begin_middle_click_paste(&mut win, second, KittyClipboardReadPolicy::Ask, |_| {
            ReadToken(9)
        });

        assert_eq!(
            win.tabs.active_tab().active_pane,
            second,
            "the clicked pane is focused first"
        );
        assert!(
            matches!(first_rx.try_recv(), Ok(InputEvent::FocusChange(false))),
            "the pane that lost focus is told"
        );

        let completion = complete(&mut win, ReadToken(9), text("selected"));
        assert_eq!(completion, ReadCompletion::FrameNeeded);
        let paste = stashed_in(&mut win, second)
            .unwrap_or_else(|| panic!("the clicked pane has the paste"));
        assert_eq!(paste.text, "selected");
        assert!(
            stashed_in(&mut win, first).is_none(),
            "the previously active pane gets nothing"
        );
    }

    #[test]
    fn a_middle_click_on_the_active_pane_changes_no_focus_and_still_pastes() {
        let (mut win, first, _second, first_rx) = window_with_two_panes();

        begin_middle_click_paste(&mut win, first, KittyClipboardReadPolicy::Ask, |_| {
            ReadToken(3)
        });

        assert_eq!(win.tabs.active_tab().active_pane, first);
        assert!(first_rx.try_recv().is_err(), "no focus event for no change");
        complete(&mut win, ReadToken(3), text("x"));
        assert!(stashed_in(&mut win, first).is_some());
    }

    #[test]
    fn a_middle_click_paste_is_tracked_under_the_enforced_guard() {
        let (mut win, _first, second, _rx) = window_with_two_panes();

        begin_middle_click_paste(&mut win, second, KittyClipboardReadPolicy::Ask, |_| {
            ReadToken(4)
        });
        complete(&mut win, ReadToken(4), text("rm -rf /\n"));

        let paste = stashed_in(&mut win, second).unwrap_or_else(|| panic!("a paste"));
        assert_eq!(
            paste.guard_mode,
            PasteGuardMode::Enforced,
            "PRIMARY text comes from another program and is guarded"
        );
    }

    #[test]
    fn a_middle_click_asks_for_exactly_one_read() {
        let (mut win, _first, second, _rx) = window_with_two_panes();
        let mut asked = 0;

        begin_middle_click_paste(&mut win, second, KittyClipboardReadPolicy::Ask, |_| {
            asked += 1;
            ReadToken(5)
        });

        assert_eq!(asked, 1);
        assert_eq!(win.clipboard_reads.awaiting_len(), 1);
    }

    #[test]
    fn an_empty_or_failed_primary_pastes_nothing_into_the_clicked_pane() {
        for outcome in [
            ReadOutcome::Empty,
            text(""),
            ReadOutcome::Unsupported,
            ReadOutcome::Failed(ClipboardError::Unavailable),
        ] {
            let (mut win, _first, second, _rx) = window_with_two_panes();
            begin_middle_click_paste(&mut win, second, KittyClipboardReadPolicy::Ask, |_| {
                ReadToken(6)
            });

            let completion = complete(&mut win, ReadToken(6), outcome);

            assert_eq!(completion, ReadCompletion::NothingToShow);
            assert!(stashed_in(&mut win, second).is_none());
            assert_eq!(win.clipboard_reads.awaiting_len(), 0);
        }
    }

    #[test]
    fn a_bound_paste_still_reads_for_the_active_pane_under_its_own_mode() {
        let (mut win, first, _second, _rx) = window_with_two_panes();

        request_paste_reads(
            &mut win,
            first,
            PasteGuardMode::Bypassed,
            KittyClipboardReadPolicy::Ask,
            ClipboardLocation::Clipboard,
            |_| ReadToken(8),
        );
        complete(&mut win, ReadToken(8), text("ls"));

        let paste = stashed_in(&mut win, first).unwrap_or_else(|| panic!("a paste"));
        assert_eq!(paste.guard_mode, PasteGuardMode::Bypassed);
    }
}
