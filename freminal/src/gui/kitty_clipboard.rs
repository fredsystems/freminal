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
//!
//! A read (`ReadClipboardContent`, sent after the PTY thread's own policy and
//! consent checks) is the same shape the other way round. [`KittyReads`] holds
//! it until a caller with a window handle starts it: a listing is one
//! windowing-layer read, and a read of types is one per distinct usable name,
//! asked for one after another: the next type is asked for when the answer to
//! the one before comes back (by token), because a backend serves only a few
//! reads at once and fails the rest. The one `GuiReply` is sent when the last
//! has. A type that is not on the selection, cannot be read or is over the
//! read limit is left out of the answer, and so is any type that would take
//! the answer past [`MAX_READ_BYTES`]; once that budget is spent no further
//! type is asked for. A type whose read itself failed in a way that may pass
//! (a timeout, a busy or unavailable backend) is not "absent": it fails the
//! whole read with `EBUSY` and nothing is sent.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::{Arc, Weak};

use crossbeam_channel::Sender;
use freminal_common::buffer_states::kitty_clipboard::{
    ClipboardBytes, ClipboardLocation, RequestTag,
};
use freminal_common::buffer_states::window_manipulation::{
    KittyClipboardReadRequest, KittyClipboardWriteData,
};
use freminal_terminal_emulator::io::{
    GuiReply, InputEvent, KittyClipboardReadOutcome, KittyClipboardStatus,
};
use freminal_windowing::{
    BackendFailure, ClipboardContent, ClipboardError, MimeSupport, MimeType, ReadOutcome,
    SelectionAvailability, SelectionKind,
};
use tracing::debug;

use super::rendering::send_gui_completion;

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
    send_gui_completion(&reply_tx, GuiReply::KittyClipboardWrite { tag, status });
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

/// Most bytes of type data one read answer carries, summed over its types. The
/// same 64 MiB the write side accepts.
const MAX_READ_BYTES: usize = 64 * 1024 * 1024;

/// Most distinct usable types one read request is read for; the rest are left
/// out, as a type that is not on the selection is.
const MAX_READ_TYPES: usize = 64;

/// Most names a listing answer carries.
///
/// Defence in depth, not the listing's real bound: the macOS and Windows
/// backends already look at no more than 1024 formats and X11 at 256 targets,
/// but a Wayland offer is passed through as the compositor sent it. This is
/// the largest of the backend bounds, so it never cuts a listing a backend
/// would have produced.
const MAX_LISTED_NAMES: usize = 1024;

/// A read the PTY thread allowed, waiting to be started by a caller that has a
/// window handle.
#[derive(Debug)]
pub(super) struct KittyReadRequest {
    /// The pane's reply channel; see the module documentation for why it is a
    /// `Weak`.
    reply: Weak<Sender<InputEvent>>,
    /// The request's `id`, echoed in the answer.
    tag: Option<RequestTag>,
    /// The selection to read.
    kind: SelectionKind,
    /// A listing, or the types to read.
    request: KittyClipboardReadRequest,
}

impl KittyReadRequest {
    pub(super) fn new(
        reply_tx: &Arc<Sender<InputEvent>>,
        tag: Option<RequestTag>,
        location: ClipboardLocation,
        request: KittyClipboardReadRequest,
    ) -> Self {
        Self {
            reply: Arc::downgrade(reply_tx),
            tag,
            kind: selection_kind(location),
            request,
        }
    }
}

/// What a read needs from the windowing layer. `T` is the token each request
/// returns; tests supply their own implementation.
pub(super) trait ReadStarter<T> {
    /// Whether the selection exists on this host, and the formats it carries.
    fn support(&self, kind: SelectionKind) -> (SelectionAvailability, MimeSupport);
    /// Start a read of the formats the selection holds.
    fn list(&mut self, kind: SelectionKind) -> T;
    /// Start a read of the selection's text.
    fn text(&mut self, kind: SelectionKind) -> T;
    /// Start a read of one format of the selection.
    fn mime(&mut self, kind: SelectionKind, mime: MimeType) -> T;
}

/// How one type of a read is asked of the windowing layer.
#[derive(Debug)]
enum TypeFetch {
    /// A read of the format by name.
    Mime(MimeType),
    /// A read of the selection's text, for a text spelling on a text-only
    /// selection.
    Text,
}

/// Where one type of a read stands.
#[derive(Debug)]
enum TypeState<T> {
    /// Not asked for yet: the types of a read are asked for one at a time.
    NotStarted,
    /// Asked for; the answer is the one `T` will carry.
    Waiting(T),
    /// Answered: its bytes, or `None` when it is to be left out of the reply.
    Answered(Option<Arc<[u8]>>),
}

/// One type a read asked for.
#[derive(Debug)]
struct TypeSlot<T> {
    name: String,
    fetch: TypeFetch,
    state: TypeState<T>,
}

/// Whether a read of types has more to wait for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// A type has been asked for and is not answered yet.
    Waiting,
    /// Every type is answered or will not be asked for.
    Complete,
}

/// What recording a type's answer did to its read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recorded {
    /// The answer was taken, or was for no type waiting.
    Kept,
    /// The type's read failed, so the whole read fails.
    ReadFailed,
}

/// The types of one read, asked for one after another.
///
/// A selection backend serves only a few reads at once (X11 four, macOS a
/// queue of sixteen) and fails the rest at once, which would leave the types
/// past the limit out of the answer as if the selection lacked them. So a
/// type is asked for only when the one before it is answered.
#[derive(Debug)]
struct TypesRead<T> {
    /// The selection the types are read from.
    kind: SelectionKind,
    /// Bytes of the types kept so far, against [`MAX_READ_BYTES`]. It is set to
    /// the whole budget when a type is left out for passing it.
    kept: usize,
    /// The types, in the order asked for.
    slots: Vec<TypeSlot<T>>,
}

impl<T: Copy + Eq> TypesRead<T> {
    /// Whether a type is waiting for the answer to `token`.
    fn waits_for(&self, token: T) -> bool {
        self.slots
            .iter()
            .any(|slot| matches!(slot.state, TypeState::Waiting(waiting) if waiting == token))
    }

    /// Record the answer `outcome` to the type `token` asked for. A type that
    /// would take the kept bytes past [`MAX_READ_BYTES`] is left out, and so
    /// is every type after it (see [`Self::advance`]). A read
    /// that failed (see [`TypeAnswer::Failed`]) is reported so the whole read
    /// can end.
    fn record(&mut self, token: T, outcome: ReadOutcome) -> Recorded {
        let Some(slot) = self
            .slots
            .iter_mut()
            .find(|slot| matches!(slot.state, TypeState::Waiting(waiting) if waiting == token))
        else {
            return Recorded::Kept;
        };
        let bytes = match type_answer(outcome) {
            TypeAnswer::Bytes(bytes) => Some(bytes),
            TypeAnswer::Absent => None,
            TypeAnswer::Failed => return Recorded::ReadFailed,
        }
        .filter(|bytes| {
            if let Some(total) = self
                .kept
                .checked_add(bytes.len())
                .filter(|total| *total <= MAX_READ_BYTES)
            {
                self.kept = total;
                true
            } else {
                debug!("kitty clipboard read: a type would pass the answer cap, left out");
                // The budget is spent: no later type is asked for, so a read
                // transfers at most the budget plus this one type.
                self.kept = MAX_READ_BYTES;
                false
            }
        });
        slot.state = TypeState::Answered(bytes);
        Recorded::Kept
    }

    /// Ask for the next type when none is outstanding. Once the answer's byte
    /// budget is spent no further type is asked for; each is left out.
    fn advance(&mut self, starter: &mut impl ReadStarter<T>) -> Step {
        if self
            .slots
            .iter()
            .any(|slot| matches!(slot.state, TypeState::Waiting(_)))
        {
            return Step::Waiting;
        }
        let kind = self.kind;
        let spent = self.kept >= MAX_READ_BYTES;
        for slot in &mut self.slots {
            if !matches!(slot.state, TypeState::NotStarted) {
                continue;
            }
            if spent {
                debug!("kitty clipboard read: the answer cap is spent, a type left out unread");
                slot.state = TypeState::Answered(None);
                continue;
            }
            let token = match &slot.fetch {
                TypeFetch::Mime(mime) => starter.mime(kind, mime.clone()),
                TypeFetch::Text => starter.text(kind),
            };
            slot.state = TypeState::Waiting(token);
            return Step::Waiting;
        }
        Step::Complete
    }

    /// The answer: the types that have bytes, in the order asked for.
    fn into_outcome(self) -> KittyClipboardReadOutcome {
        KittyClipboardReadOutcome::Types(
            self.slots
                .into_iter()
                .filter_map(|slot| match slot.state {
                    TypeState::Answered(Some(bytes)) => Some((slot.name, bytes)),
                    TypeState::NotStarted | TypeState::Waiting(_) | TypeState::Answered(None) => {
                        None
                    }
                })
                .collect(),
        )
    }
}

/// What a started read is waiting for.
#[derive(Debug)]
enum PendingWork<T> {
    /// The listing, answered by the token.
    List(T),
    /// The types, asked for one at a time.
    Types(TypesRead<T>),
}

/// A started read and where its answer goes.
#[derive(Debug)]
struct PendingRead<T> {
    reply: Weak<Sender<InputEvent>>,
    tag: Option<RequestTag>,
    work: PendingWork<T>,
}

impl<T: Copy + Eq> PendingRead<T> {
    /// Whether this read is waiting for the answer to `token`.
    fn waits_for(&self, token: T) -> bool {
        match &self.work {
            PendingWork::List(waiting) => *waiting == token,
            PendingWork::Types(types) => types.waits_for(token),
        }
    }
}

/// Send the read answer `outcome` for the read tagged `tag` to a pane that may
/// have closed.
fn answer_read(
    reply: &Weak<Sender<InputEvent>>,
    tag: Option<RequestTag>,
    outcome: KittyClipboardReadOutcome,
) {
    let Some(reply_tx) = reply.upgrade() else {
        debug!("kitty clipboard read answered after its pane closed, reply dropped");
        return;
    };
    send_gui_completion(&reply_tx, GuiReply::KittyClipboardData { tag, outcome });
}

/// What a finished read of one type contributes.
enum TypeAnswer {
    /// The type's bytes.
    Bytes(Arc<[u8]>),
    /// The type is not there to give, and asking again would not change that:
    /// the selection lacks it, the backend cannot carry it, it is over the
    /// read limit or its data cannot be converted. It is left out of the
    /// answer.
    Absent,
    /// The read itself failed in a way that may pass (it timed out, the
    /// backend was busy or unavailable). Leaving the type out would tell the
    /// program it is not there, so the whole read fails instead.
    Failed,
}

/// Classify a finished read of one type. Nothing here logs content or a name:
/// only what kind of outcome it was.
fn type_answer(outcome: ReadOutcome) -> TypeAnswer {
    match outcome {
        ReadOutcome::Bytes(bytes) => TypeAnswer::Bytes(bytes),
        ReadOutcome::Text(text) if !text.is_empty() => {
            TypeAnswer::Bytes(Arc::from(text.into_bytes()))
        }
        ReadOutcome::Text(_) | ReadOutcome::Empty => {
            debug!("kitty clipboard read: a type is not on the selection, left out");
            TypeAnswer::Absent
        }
        ReadOutcome::Unsupported | ReadOutcome::MimeList(_) => {
            debug!("kitty clipboard read: a type could not be read here, left out");
            TypeAnswer::Absent
        }
        ReadOutcome::Failed(ClipboardError::TooLarge) => {
            debug!("kitty clipboard read: a type is over the read limit, left out");
            TypeAnswer::Absent
        }
        ReadOutcome::Failed(
            error @ (ClipboardError::Unsupported
            | ClipboardError::NotRepresentable
            | ClipboardError::Backend(
                BackendFailure::ContentNotAvailable | BackendFailure::ConversionFailure,
            )),
        ) => {
            debug!(%error, "kitty clipboard read: a type cannot be given, left out");
            TypeAnswer::Absent
        }
        ReadOutcome::Failed(
            error @ (ClipboardError::Unavailable
            | ClipboardError::NoSerial
            | ClipboardError::TimedOut
            | ClipboardError::Backend(BackendFailure::Occupied | BackendFailure::Other)),
        ) => {
            debug!(%error, "kitty clipboard read: a type failed to read, the read fails");
            TypeAnswer::Failed
        }
    }
}

/// The answer to a finished listing.
///
/// The listing is cut at [`MAX_LISTED_NAMES`] names.
pub(super) fn list_outcome(outcome: ReadOutcome) -> KittyClipboardReadOutcome {
    match outcome {
        ReadOutcome::MimeList(types) => {
            if types.len() > MAX_LISTED_NAMES {
                debug!(
                    "kitty clipboard listing of {} types cut to {MAX_LISTED_NAMES}",
                    types.len()
                );
            }
            KittyClipboardReadOutcome::List(
                types
                    .iter()
                    .take(MAX_LISTED_NAMES)
                    .map(|mime| mime.as_str().to_owned())
                    .collect(),
            )
        }
        ReadOutcome::Empty => KittyClipboardReadOutcome::List(Vec::new()),
        ReadOutcome::Unsupported | ReadOutcome::Failed(ClipboardError::Unsupported) => {
            KittyClipboardReadOutcome::Error(KittyClipboardStatus::Enosys)
        }
        ReadOutcome::Failed(error) => {
            // A read may be answered only `ENOSYS`, `EPERM` or `EBUSY`; the
            // selection could not be listed right now, which is `EBUSY`.
            debug!(%error, "kitty clipboard listing failed");
            KittyClipboardReadOutcome::Error(KittyClipboardStatus::Ebusy)
        }
        ReadOutcome::Text(_) | ReadOutcome::Bytes(_) => {
            debug!("kitty clipboard listing answered with data, not a list");
            KittyClipboardReadOutcome::Error(KittyClipboardStatus::Ebusy)
        }
    }
}

/// One window's kitty clipboard reads: the ones waiting to be started, and the
/// ones started and not yet answered.
///
/// A read of several types is several windowing-layer reads, one per type,
/// each asked for when the one before is answered (see [`TypesRead`]); the
/// answer is sent once, when the last of them has come back. A pane has at
/// most one read in flight, so at most one windowing-layer read of its own at a
/// time: a second one is answered `EBUSY`.
///
/// `T` is the token the windowing layer gives each started read. It is generic
/// only so tests can supply their own; the GUI uses the windowing layer's
/// `ReadToken`.
#[derive(Debug)]
pub(super) struct KittyReads<T> {
    /// Reads the drain collected, started by the next caller with a handle.
    queued: Vec<KittyReadRequest>,
    /// Started reads, waiting for the tokens they hold.
    pending: Vec<PendingRead<T>>,
}

impl<T> Default for KittyReads<T> {
    fn default() -> Self {
        Self {
            queued: Vec::new(),
            pending: Vec::new(),
        }
    }
}

impl<T: Copy + Eq> KittyReads<T> {
    /// Take the reads a drain collected.
    pub(super) fn queue(&mut self, reads: &mut Vec<KittyReadRequest>) {
        self.queued.append(reads);
    }

    /// Whether `token` belongs to a read this window started and has not
    /// finished.
    pub(super) fn owns(&self, token: T) -> bool {
        self.pending.iter().any(|read| read.waits_for(token))
    }

    /// Start every queued read.
    ///
    /// A read whose pane has closed is dropped without starting anything. A
    /// second read from a pane that has one in flight is answered `EBUSY` and a
    /// selection that does not exist here `ENOSYS`, each at once. Does nothing,
    /// and allocates nothing, when no read is queued.
    pub(super) fn apply_queued(&mut self, starter: &mut impl ReadStarter<T>) {
        let queued = std::mem::take(&mut self.queued);
        for request in queued {
            if request.reply.strong_count() == 0 {
                debug!("kitty clipboard read for a pane that has closed dropped");
                continue;
            }
            if self
                .pending
                .iter()
                .any(|read| Weak::ptr_eq(&read.reply, &request.reply))
            {
                debug!("kitty clipboard read while another from the pane is pending refused");
                answer_read(
                    &request.reply,
                    request.tag,
                    KittyClipboardReadOutcome::Error(KittyClipboardStatus::Ebusy),
                );
                continue;
            }
            self.start(request, starter);
        }
    }

    /// Start one admitted read, or answer it at once when there is nothing to
    /// wait for.
    fn start(&mut self, request: KittyReadRequest, starter: &mut impl ReadStarter<T>) {
        let KittyReadRequest {
            reply,
            tag,
            kind,
            request,
        } = request;
        let (availability, mime_support) = starter.support(kind);
        if availability == SelectionAvailability::Unavailable {
            debug!("kitty clipboard read of an unavailable selection refused");
            answer_read(
                &reply,
                tag,
                KittyClipboardReadOutcome::Error(KittyClipboardStatus::Enosys),
            );
            return;
        }
        let work = match request {
            KittyClipboardReadRequest::List => PendingWork::List(starter.list(kind)),
            KittyClipboardReadRequest::Types(names) => {
                let slots = plan_types(&names, mime_support);
                if slots.is_empty() {
                    answer_read(&reply, tag, KittyClipboardReadOutcome::Types(Vec::new()));
                    return;
                }
                let mut types = TypesRead {
                    kind,
                    kept: 0,
                    slots,
                };
                if types.advance(starter) == Step::Complete {
                    answer_read(&reply, tag, types.into_outcome());
                    return;
                }
                PendingWork::Types(types)
            }
        };
        self.pending.push(PendingRead { reply, tag, work });
    }

    /// Record the answer `outcome` to the read `token` started. A read of
    /// types then asks for its next type with `starter`, or, when it has no
    /// more to ask for, sends its answer. A token this window did not start is
    /// ignored, and a read whose pane has closed is dropped without asking for
    /// anything further.
    pub(super) fn finish(
        &mut self,
        token: T,
        outcome: ReadOutcome,
        starter: &mut impl ReadStarter<T>,
    ) {
        let Some(index) = self.pending.iter().position(|read| read.waits_for(token)) else {
            debug!("clipboard read finished that no kitty read was waiting for");
            return;
        };
        let Some(read) = self.pending.get_mut(index) else {
            return;
        };
        if read.reply.strong_count() == 0 {
            debug!("kitty clipboard read answered after its pane closed, dropped");
            self.pending.remove(index);
            return;
        }
        if let PendingWork::Types(types) = &mut read.work {
            if types.record(token, outcome) == Recorded::ReadFailed {
                let PendingRead { reply, tag, .. } = self.pending.remove(index);
                answer_read(
                    &reply,
                    tag,
                    KittyClipboardReadOutcome::Error(KittyClipboardStatus::Ebusy),
                );
                return;
            }
            if types.advance(starter) == Step::Waiting {
                return;
            }
            let PendingRead { reply, tag, work } = self.pending.remove(index);
            if let PendingWork::Types(types) = work {
                answer_read(&reply, tag, types.into_outcome());
            }
            return;
        }
        let read = self.pending.remove(index);
        answer_read(&read.reply, read.tag, list_outcome(outcome));
    }

    /// The reads started and not yet answered.
    #[cfg(test)]
    const fn pending_len(&self) -> usize {
        self.pending.len()
    }
}

/// Plan a windowing-layer read for each distinct usable name in `names`, in
/// the order asked for. Nothing is asked for here; see [`TypesRead`].
///
/// A name that repeats is read once. A name that is not valid UTF-8 or not a
/// valid MIME name is left out, and so is a type a text-only selection cannot
/// carry (anything but a spelling of plain text); a text spelling is read as
/// text there. Only the first [`MAX_READ_TYPES`] usable names are read; the
/// rest are left out.
fn plan_types<T>(names: &[ClipboardBytes], mime_support: MimeSupport) -> Vec<TypeSlot<T>> {
    let mut seen = HashSet::new();
    let mut slots = Vec::new();
    for raw in names {
        let Some(name) = std::str::from_utf8(raw.as_slice()).ok() else {
            debug!("kitty clipboard read: a type name is not UTF-8, left out");
            continue;
        };
        if !seen.insert(name) {
            continue;
        }
        let Ok(mime) = MimeType::new(name) else {
            debug!("kitty clipboard read: a type name is not a valid MIME name, left out");
            continue;
        };
        if slots.len() >= MAX_READ_TYPES {
            debug!("kitty clipboard read: a type past the cap left out");
            break;
        }
        let fetch = match mime_support {
            MimeSupport::AnyMime => TypeFetch::Mime(mime),
            MimeSupport::TextOnly if mime.is_text_plain_spelling() => TypeFetch::Text,
            MimeSupport::TextOnly => {
                debug!("kitty clipboard read: a non-text type on a text-only selection left out");
                continue;
            }
        };
        slots.push(TypeSlot {
            name: name.to_owned(),
            fetch,
            state: TypeState::NotStarted,
        });
    }
    slots
}

/// What [`KittyWrites::apply_next`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NextWrite {
    /// A write was taken off the queue (started, or refused).
    Started,
    /// No write was queued.
    NoneQueued,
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
        while self.apply_next(&support, &mut start) == NextWrite::Started {}
    }

    /// Start the oldest queued write, as [`Self::apply_queued`] does for each.
    /// [`NextWrite::NoneQueued`] when nothing was waiting.
    pub(super) fn apply_next(
        &mut self,
        support: &impl Fn(SelectionKind) -> SelectionAvailability,
        start: &mut impl FnMut(SelectionKind, ClipboardContent) -> T,
    ) -> NextWrite {
        if self.queued.is_empty() {
            return NextWrite::NoneQueued;
        }
        let request = self.queued.remove(0);
        if support(request.kind) == SelectionAvailability::Unavailable {
            debug!("kitty clipboard write to an unavailable selection refused");
            answer(&request.reply, request.tag, KittyClipboardStatus::Enosys);
            return NextWrite::Started;
        }
        let token = start(request.kind, request.content);
        self.awaiting.insert(
            token,
            KittyWriteAnswer {
                reply: request.reply,
                tag: request.tag,
            },
        );
        NextWrite::Started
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
    use freminal_terminal_emulator::io::KittyClipboardTypeData;
    use freminal_terminal_emulator::terminal_handler::{
        MAX_KITTY_CLIPBOARD_MIME_BYTES, MAX_KITTY_CLIPBOARD_WRITE_BYTES,
        MAX_KITTY_CLIPBOARD_WRITE_TYPES, is_text_plain_spelling,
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
    fn an_empty_write_is_started_with_no_content_and_a_refusal_is_eio() {
        let (tx, rx) = channel();
        let request = admit_write(&tx, None, ClipboardLocation::Clipboard, data(&[], &[]))
            .unwrap_or_else(|status| panic!("an empty write is admitted, got {status:?}"));
        // No backend can place content that offers nothing: a text-only one
        // finds no plain text, and a typed one has no name to offer.
        assert!(request.content.text_plain().is_none());
        assert_eq!(request.content.offered_types().len(), 0);

        let mut writes = KittyWrites::<u32>::default();
        let tag = RequestTag::sanitise(b"empty");
        writes.queue(&mut vec![KittyWriteRequest { tag, ..request }]);
        writes.apply_queued(available, |_, content| {
            assert_eq!(content.entries.len(), 0);
            1
        });
        writes.finish(1, Err(ClipboardError::NotRepresentable));
        assert_eq!(
            only_reply(&rx),
            done_reply("empty", KittyClipboardStatus::Eio)
        );
    }

    #[test]
    fn the_handlers_write_type_cap_is_what_the_clipboard_places() {
        assert_eq!(
            MAX_KITTY_CLIPBOARD_WRITE_TYPES,
            freminal_windowing::MAX_WRITE_TYPES
        );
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

    // ── reads ────────────────────────────────────────────────────────────

    /// What a fake windowing layer was asked to read.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Started {
        List(SelectionKind),
        Text(SelectionKind),
        Mime(SelectionKind, String),
    }

    /// A windowing layer that records the reads it is asked for and numbers
    /// them 1, 2, ...
    struct FakeStarter {
        primary: SelectionAvailability,
        mime: MimeSupport,
        started: Vec<Started>,
    }

    impl FakeStarter {
        const fn any_mime() -> Self {
            Self {
                primary: SelectionAvailability::Available,
                mime: MimeSupport::AnyMime,
                started: Vec::new(),
            }
        }

        const fn text_only() -> Self {
            Self {
                primary: SelectionAvailability::Available,
                mime: MimeSupport::TextOnly,
                started: Vec::new(),
            }
        }

        fn record(&mut self, started: Started) -> u32 {
            self.started.push(started);
            u32::try_from(self.started.len()).unwrap_or(u32::MAX)
        }
    }

    impl ReadStarter<u32> for FakeStarter {
        fn support(&self, kind: SelectionKind) -> (SelectionAvailability, MimeSupport) {
            let availability = match kind {
                SelectionKind::Primary => self.primary,
                SelectionKind::Clipboard => SelectionAvailability::Available,
            };
            (availability, self.mime)
        }

        fn list(&mut self, kind: SelectionKind) -> u32 {
            self.record(Started::List(kind))
        }

        fn text(&mut self, kind: SelectionKind) -> u32 {
            self.record(Started::Text(kind))
        }

        fn mime(&mut self, kind: SelectionKind, mime: MimeType) -> u32 {
            self.record(Started::Mime(kind, mime.as_str().to_owned()))
        }
    }

    fn names(types: &[&str]) -> KittyClipboardReadRequest {
        KittyClipboardReadRequest::Types(
            types
                .iter()
                .map(|name| ClipboardBytes::new(name.as_bytes().to_vec()))
                .collect(),
        )
    }

    fn read(
        tx: &Arc<Sender<InputEvent>>,
        id: &str,
        location: ClipboardLocation,
        request: KittyClipboardReadRequest,
    ) -> KittyReadRequest {
        KittyReadRequest::new(tx, RequestTag::sanitise(id.as_bytes()), location, request)
    }

    /// Queue `request` on the clipboard and start it.
    fn start_read(
        reads: &mut KittyReads<u32>,
        starter: &mut FakeStarter,
        tx: &Arc<Sender<InputEvent>>,
        id: &str,
        request: KittyClipboardReadRequest,
    ) {
        reads.queue(&mut vec![read(
            tx,
            id,
            ClipboardLocation::Clipboard,
            request,
        )]);
        reads.apply_queued(starter);
    }

    fn data_reply(id: &str, outcome: KittyClipboardReadOutcome) -> GuiReply {
        GuiReply::KittyClipboardData {
            tag: RequestTag::sanitise(id.as_bytes()),
            outcome,
        }
    }

    fn bytes(content: &[u8]) -> ReadOutcome {
        ReadOutcome::Bytes(Arc::from(content))
    }

    fn typed(name: &str, content: &[u8]) -> KittyClipboardTypeData {
        (name.to_owned(), Arc::from(content))
    }

    fn mime_list(types: &[&str]) -> ReadOutcome {
        ReadOutcome::MimeList(
            types
                .iter()
                .map(|name| MimeType::new(name).unwrap_or_else(|e| panic!("{name}: {e:?}")))
                .collect(),
        )
    }

    #[test]
    fn the_read_limits_are_the_write_limits() {
        assert_eq!(MAX_READ_BYTES, MAX_KITTY_CLIPBOARD_WRITE_BYTES);
        assert_eq!(MAX_READ_TYPES, MAX_KITTY_CLIPBOARD_WRITE_TYPES);
    }

    #[test]
    fn a_listing_is_one_list_read_answered_with_the_names() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(
            &mut reads,
            &mut starter,
            &tx,
            "l",
            KittyClipboardReadRequest::List,
        );
        assert_eq!(starter.started, [Started::List(SelectionKind::Clipboard)]);
        assert!(reads.owns(1));
        assert!(rx.try_recv().is_err(), "nothing is sent before the answer");

        reads.finish(1, mime_list(&["text/plain", "image/png"]), &mut starter);
        assert_eq!(
            only_reply(&rx),
            data_reply(
                "l",
                KittyClipboardReadOutcome::List(vec![
                    "text/plain".to_owned(),
                    "image/png".to_owned()
                ])
            )
        );
        assert_eq!(reads.pending_len(), 0);
        assert!(!reads.owns(1));
    }

    /// The listing a finished read of `count` types answers with.
    fn listing_of(count: usize) -> Vec<String> {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(
            &mut reads,
            &mut starter,
            &tx,
            "l",
            KittyClipboardReadRequest::List,
        );
        let many: Vec<String> = (0..count).map(|n| format!("x/{n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        reads.finish(1, mime_list(&many), &mut starter);
        let GuiReply::KittyClipboardData {
            outcome: KittyClipboardReadOutcome::List(listed),
            ..
        } = only_reply(&rx)
        else {
            panic!("expected a listing");
        };
        listed
    }

    #[test]
    fn a_listing_is_not_cut_at_the_request_cap() {
        let listed = listing_of(MAX_READ_TYPES + 5);
        assert_eq!(listed.len(), MAX_READ_TYPES + 5);
        assert_eq!(listed[0], "x/0");
    }

    #[test]
    fn a_listing_at_the_defensive_bound_is_whole_and_one_past_it_is_cut() {
        assert_eq!(listing_of(MAX_LISTED_NAMES).len(), MAX_LISTED_NAMES);
        let past = listing_of(MAX_LISTED_NAMES + 1);
        assert_eq!(past.len(), MAX_LISTED_NAMES);
        assert_eq!(past.last().map(String::as_str), Some("x/1023"));
    }

    #[test]
    fn an_empty_selection_lists_nothing() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(
            &mut reads,
            &mut starter,
            &tx,
            "e",
            KittyClipboardReadRequest::List,
        );
        reads.finish(1, ReadOutcome::Empty, &mut starter);
        assert_eq!(
            only_reply(&rx),
            data_reply("e", KittyClipboardReadOutcome::List(Vec::new()))
        );
    }

    #[test]
    fn a_failed_listing_is_enosys_when_unsupported_and_ebusy_otherwise() {
        for (outcome, status) in [
            (ReadOutcome::Unsupported, KittyClipboardStatus::Enosys),
            (
                ReadOutcome::Failed(ClipboardError::Unsupported),
                KittyClipboardStatus::Enosys,
            ),
            (
                ReadOutcome::Failed(ClipboardError::TimedOut),
                KittyClipboardStatus::Ebusy,
            ),
            (bytes(b"x"), KittyClipboardStatus::Ebusy),
        ] {
            let (tx, rx) = channel();
            let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
            start_read(
                &mut reads,
                &mut starter,
                &tx,
                "l",
                KittyClipboardReadRequest::List,
            );
            reads.finish(1, outcome, &mut starter);
            assert_eq!(
                only_reply(&rx),
                data_reply("l", KittyClipboardReadOutcome::Error(status))
            );
        }
    }

    #[test]
    fn one_type_is_read_and_answered_with_its_bytes_under_the_name_asked_for() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(&mut reads, &mut starter, &tx, "r", names(&["image/png"]));
        assert_eq!(
            starter.started,
            [Started::Mime(
                SelectionKind::Clipboard,
                "image/png".to_owned()
            )]
        );
        reads.finish(1, bytes(b"\x89PNG"), &mut starter);
        assert_eq!(
            only_reply(&rx),
            data_reply(
                "r",
                KittyClipboardReadOutcome::Types(vec![typed("image/png", b"\x89PNG")])
            )
        );
    }

    #[test]
    fn several_types_are_asked_for_one_at_a_time_and_answered_once_in_request_order() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(
            &mut reads,
            &mut starter,
            &tx,
            "r",
            names(&["text/html", "text/plain", "image/png"]),
        );
        assert_eq!(starter.started.len(), 1, "only the first type is asked for");
        assert!(reads.owns(1) && !reads.owns(2));

        reads.finish(1, bytes(b"<b>"), &mut starter);
        assert_eq!(starter.started.len(), 2, "its answer asks for the next");
        assert!(reads.owns(2) && !reads.owns(3));
        reads.finish(2, bytes(b"plain"), &mut starter);
        assert!(rx.try_recv().is_err(), "one type is still outstanding");
        assert!(reads.owns(3));
        reads.finish(3, bytes(b"png"), &mut starter);

        assert_eq!(
            only_reply(&rx),
            data_reply(
                "r",
                KittyClipboardReadOutcome::Types(vec![
                    typed("text/html", b"<b>"),
                    typed("text/plain", b"plain"),
                    typed("image/png", b"png"),
                ])
            )
        );
        assert_eq!(reads.pending_len(), 0);
    }

    #[test]
    fn a_type_asked_for_twice_is_read_once() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(
            &mut reads,
            &mut starter,
            &tx,
            "d",
            names(&["text/plain", "image/png", "text/plain"]),
        );
        reads.finish(1, bytes(b"a"), &mut starter);
        reads.finish(2, bytes(b"b"), &mut starter);
        assert_eq!(starter.started.len(), 2, "the repeat is not read");
        assert_eq!(
            only_reply(&rx),
            data_reply(
                "d",
                KittyClipboardReadOutcome::Types(vec![
                    typed("text/plain", b"a"),
                    typed("image/png", b"b"),
                ])
            )
        );
    }

    #[test]
    fn a_type_that_is_not_there_is_left_out_and_the_read_still_answers() {
        for absent in [
            ReadOutcome::Empty,
            ReadOutcome::Unsupported,
            ReadOutcome::Failed(ClipboardError::Unsupported),
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::ContentNotAvailable)),
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::ConversionFailure)),
            ReadOutcome::Text(String::new()),
        ] {
            let (tx, rx) = channel();
            let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
            start_read(
                &mut reads,
                &mut starter,
                &tx,
                "a",
                names(&["text/plain", "image/png"]),
            );
            reads.finish(1, absent, &mut starter);
            reads.finish(2, bytes(b"png"), &mut starter);
            assert_eq!(
                only_reply(&rx),
                data_reply(
                    "a",
                    KittyClipboardReadOutcome::Types(vec![typed("image/png", b"png")])
                )
            );
        }
    }

    #[test]
    fn a_type_whose_read_failed_fails_the_whole_read_with_ebusy_and_no_data() {
        for failure in [
            ClipboardError::TimedOut,
            ClipboardError::Unavailable,
            ClipboardError::NoSerial,
            ClipboardError::Backend(BackendFailure::Occupied),
            ClipboardError::Backend(BackendFailure::Other),
        ] {
            for failing_index in [1_u32, 2] {
                let (tx, rx) = channel();
                let (mut reads, mut starter) =
                    (KittyReads::<u32>::default(), FakeStarter::any_mime());
                start_read(
                    &mut reads,
                    &mut starter,
                    &tx,
                    "f",
                    names(&["a/first", "a/second", "a/third"]),
                );
                for token in 1..failing_index {
                    reads.finish(token, bytes(b"ok"), &mut starter);
                }
                reads.finish(failing_index, ReadOutcome::Failed(failure), &mut starter);
                assert_eq!(
                    only_reply(&rx),
                    data_reply(
                        "f",
                        KittyClipboardReadOutcome::Error(KittyClipboardStatus::Ebusy)
                    ),
                    "{failure:?} at type {failing_index}"
                );
                assert_eq!(reads.pending_len(), 0);
                assert_eq!(
                    starter.started.len(),
                    usize::try_from(failing_index).unwrap_or(usize::MAX),
                    "no further type is asked for"
                );
            }
        }
    }

    #[test]
    fn with_no_type_available_the_answer_is_an_empty_set_of_types() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(&mut reads, &mut starter, &tx, "n", names(&["text/plain"]));
        reads.finish(1, ReadOutcome::Empty, &mut starter);
        assert_eq!(
            only_reply(&rx),
            data_reply("n", KittyClipboardReadOutcome::Types(Vec::new()))
        );
    }

    #[test]
    fn a_type_over_the_backends_read_limit_is_left_out_and_the_others_kept() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(
            &mut reads,
            &mut starter,
            &tx,
            "b",
            names(&["image/png", "text/plain"]),
        );
        reads.finish(
            1,
            ReadOutcome::Failed(ClipboardError::TooLarge),
            &mut starter,
        );
        reads.finish(2, bytes(b"small"), &mut starter);
        assert_eq!(
            only_reply(&rx),
            data_reply(
                "b",
                KittyClipboardReadOutcome::Types(vec![typed("text/plain", b"small")])
            )
        );
    }

    #[test]
    fn a_type_that_would_pass_the_total_cap_is_left_out_and_no_later_type_is_read() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(
            &mut reads,
            &mut starter,
            &tx,
            "t",
            names(&["a/first", "a/second", "a/third"]),
        );
        let big = vec![0_u8; MAX_READ_BYTES / 2 + 1];
        let half = vec![1_u8; MAX_READ_BYTES / 2];
        reads.finish(1, bytes(&big), &mut starter);
        reads.finish(2, bytes(&half), &mut starter);
        assert_eq!(starter.started.len(), 2, "the third type is never read");

        let GuiReply::KittyClipboardData {
            outcome: KittyClipboardReadOutcome::Types(types),
            ..
        } = only_reply(&rx)
        else {
            panic!("expected types");
        };
        let kept: Vec<&str> = types.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(kept, ["a/first"]);
    }

    #[test]
    fn a_total_of_exactly_the_cap_is_kept() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(&mut reads, &mut starter, &tx, "t", names(&["a/x", "a/y"]));
        reads.finish(1, bytes(&vec![0_u8; MAX_READ_BYTES / 2]), &mut starter);
        reads.finish(2, bytes(&vec![1_u8; MAX_READ_BYTES / 2]), &mut starter);
        let GuiReply::KittyClipboardData {
            outcome: KittyClipboardReadOutcome::Types(types),
            ..
        } = only_reply(&rx)
        else {
            panic!("expected types");
        };
        assert_eq!(types.len(), 2);
    }

    #[test]
    fn a_text_only_selection_reads_a_text_spelling_as_text_and_leaves_other_types_out() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::text_only());
        start_read(
            &mut reads,
            &mut starter,
            &tx,
            "x",
            names(&["image/png", "TEXT", "text/plain"]),
        );
        reads.finish(1, ReadOutcome::Text("hello".to_owned()), &mut starter);
        reads.finish(2, ReadOutcome::Text("hello".to_owned()), &mut starter);
        assert_eq!(
            starter.started,
            [
                Started::Text(SelectionKind::Clipboard),
                Started::Text(SelectionKind::Clipboard)
            ],
            "the image is not asked for"
        );
        assert_eq!(
            only_reply(&rx),
            data_reply(
                "x",
                KittyClipboardReadOutcome::Types(vec![
                    typed("TEXT", b"hello"),
                    typed("text/plain", b"hello"),
                ])
            )
        );
    }

    #[test]
    fn a_text_only_read_of_only_non_text_answers_at_once_with_no_types() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::text_only());
        start_read(&mut reads, &mut starter, &tx, "x", names(&["image/png"]));
        assert_eq!(starter.started, vec![]);
        assert_eq!(
            only_reply(&rx),
            data_reply("x", KittyClipboardReadOutcome::Types(Vec::new()))
        );
        assert_eq!(reads.pending_len(), 0);
    }

    #[test]
    fn names_that_are_not_usable_are_left_out_without_a_read() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        let request = KittyClipboardReadRequest::Types(vec![
            ClipboardBytes::new(vec![0xff, 0xfe]),
            ClipboardBytes::new(b"bad name".to_vec()),
            ClipboardBytes::new(Vec::new()),
            ClipboardBytes::new(vec![b'a'; MAX_KITTY_CLIPBOARD_MIME_BYTES + 1]),
            ClipboardBytes::new(b"text/plain".to_vec()),
        ]);
        start_read(&mut reads, &mut starter, &tx, "u", request);
        assert_eq!(
            starter.started,
            [Started::Mime(
                SelectionKind::Clipboard,
                "text/plain".to_owned()
            )]
        );
        reads.finish(1, bytes(b"ok"), &mut starter);
        assert_eq!(
            only_reply(&rx),
            data_reply(
                "u",
                KittyClipboardReadOutcome::Types(vec![typed("text/plain", b"ok")])
            )
        );
    }

    #[test]
    fn a_request_naming_nothing_usable_is_answered_at_once_with_no_types() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(&mut reads, &mut starter, &tx, "z", names(&[]));
        assert_eq!(starter.started, vec![]);
        assert_eq!(
            only_reply(&rx),
            data_reply("z", KittyClipboardReadOutcome::Types(Vec::new()))
        );
    }

    #[test]
    fn a_request_naming_more_types_than_the_cap_reads_the_first_ones_only() {
        let many: Vec<String> = (0..=MAX_READ_TYPES).map(|n| format!("x/{n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();

        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(&mut reads, &mut starter, &tx, "f", names(&many));
        for n in 1..=MAX_READ_TYPES {
            assert!(
                rx.try_recv().is_err(),
                "nothing is answered before the last"
            );
            let token = u32::try_from(n).unwrap_or(u32::MAX);
            reads.finish(token, bytes(b"x"), &mut starter);
        }
        assert_eq!(
            starter.started.len(),
            MAX_READ_TYPES,
            "the first {MAX_READ_TYPES} are read and the one past the cap is left out"
        );
        let GuiReply::KittyClipboardData {
            outcome: KittyClipboardReadOutcome::Types(types),
            ..
        } = only_reply(&rx)
        else {
            panic!("expected types");
        };
        assert_eq!(types.len(), MAX_READ_TYPES);
    }

    /// A windowing layer that serves `limit` reads at once and fails every
    /// further one at once, the way the X11 backend does.
    struct LimitedStarter {
        limit: usize,
        issued: u32,
        in_flight: Vec<u32>,
        refused: Vec<u32>,
        refusals_total: usize,
    }

    impl LimitedStarter {
        const fn new(limit: usize) -> Self {
            Self {
                limit,
                issued: 0,
                in_flight: Vec::new(),
                refused: Vec::new(),
                refusals_total: 0,
            }
        }

        fn issue(&mut self) -> u32 {
            self.issued += 1;
            if self.in_flight.len() < self.limit {
                self.in_flight.push(self.issued);
            } else {
                self.refused.push(self.issued);
                self.refusals_total += 1;
            }
            self.issued
        }

        /// The next answer the backend delivers: a refusal at once, else the
        /// oldest accepted read's bytes.
        fn next_answer(&mut self) -> Option<(u32, ReadOutcome)> {
            if let Some(token) = self.refused.pop() {
                return Some((token, ReadOutcome::Failed(ClipboardError::TimedOut)));
            }
            if self.in_flight.is_empty() {
                return None;
            }
            let token = self.in_flight.remove(0);
            Some((token, bytes(format!("t{token}").as_bytes())))
        }
    }

    impl ReadStarter<u32> for LimitedStarter {
        fn support(&self, _kind: SelectionKind) -> (SelectionAvailability, MimeSupport) {
            (SelectionAvailability::Available, MimeSupport::AnyMime)
        }

        fn list(&mut self, _kind: SelectionKind) -> u32 {
            self.issue()
        }

        fn text(&mut self, _kind: SelectionKind) -> u32 {
            self.issue()
        }

        fn mime(&mut self, _kind: SelectionKind, _mime: MimeType) -> u32 {
            self.issue()
        }
    }

    #[test]
    fn eight_types_all_arrive_from_a_backend_that_serves_four_reads_at_once() {
        let (tx, rx) = channel();
        let mut reads = KittyReads::<u32>::default();
        let mut starter = LimitedStarter::new(4);
        let wanted: Vec<String> = (1..=8).map(|n| format!("x/{n}")).collect();
        let wanted: Vec<&str> = wanted.iter().map(String::as_str).collect();
        reads.queue(&mut vec![read(
            &tx,
            "m",
            ClipboardLocation::Clipboard,
            names(&wanted),
        )]);
        reads.apply_queued(&mut starter);
        while let Some((token, outcome)) = starter.next_answer() {
            reads.finish(token, outcome, &mut starter);
        }

        assert_eq!(
            starter.refusals_total, 0,
            "no read is started past the limit"
        );
        let GuiReply::KittyClipboardData {
            outcome: KittyClipboardReadOutcome::Types(types),
            ..
        } = only_reply(&rx)
        else {
            panic!("expected types");
        };
        let got: Vec<&str> = types.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(got, wanted, "every type arrives, in request order");
    }

    #[test]
    fn once_the_byte_budget_is_spent_no_further_type_is_asked_for() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(
            &mut reads,
            &mut starter,
            &tx,
            "b",
            names(&["a/first", "a/second", "a/third"]),
        );
        reads.finish(1, bytes(&vec![0_u8; MAX_READ_BYTES]), &mut starter);
        assert_eq!(
            starter.started.len(),
            1,
            "the budget is spent, nothing more is read"
        );
        let GuiReply::KittyClipboardData {
            outcome: KittyClipboardReadOutcome::Types(types),
            ..
        } = only_reply(&rx)
        else {
            panic!("expected types");
        };
        assert_eq!(types.len(), 1);
        assert_eq!(reads.pending_len(), 0);
    }

    #[test]
    fn a_type_over_the_budget_is_left_out_and_so_are_the_types_after_it() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(
            &mut reads,
            &mut starter,
            &tx,
            "o",
            names(&["a/first", "a/second", "a/third"]),
        );
        reads.finish(1, bytes(&vec![0_u8; MAX_READ_BYTES - 1]), &mut starter);
        // One byte of budget is left: the second type does not fit.
        reads.finish(2, bytes(b"xy"), &mut starter);
        assert_eq!(
            starter.started.len(),
            2,
            "the third type is not asked for, though it might have fit"
        );
        let GuiReply::KittyClipboardData {
            outcome: KittyClipboardReadOutcome::Types(types),
            ..
        } = only_reply(&rx)
        else {
            panic!("expected types");
        };
        assert_eq!(types.len(), 1, "only the first type is in the answer");
        assert_eq!(reads.pending_len(), 0);
    }

    #[test]
    fn a_pane_closed_mid_chain_stops_the_chain() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(
            &mut reads,
            &mut starter,
            &tx,
            "c",
            names(&["a/x", "a/y", "a/z"]),
        );
        drop(tx);
        reads.finish(1, bytes(b"x"), &mut starter);
        assert_eq!(starter.started.len(), 1, "no further type is asked for");
        assert_eq!(reads.pending_len(), 0);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn an_unavailable_selection_is_enosys_for_a_read_and_for_a_listing() {
        for request in [KittyClipboardReadRequest::List, names(&["text/plain"])] {
            let (tx, rx) = channel();
            let mut reads = KittyReads::<u32>::default();
            let mut starter = FakeStarter {
                primary: SelectionAvailability::Unavailable,
                ..FakeStarter::any_mime()
            };
            reads.queue(&mut vec![read(
                &tx,
                "p",
                ClipboardLocation::Primary,
                request,
            )]);
            reads.apply_queued(&mut starter);
            assert_eq!(starter.started, vec![]);
            assert_eq!(
                only_reply(&rx),
                data_reply(
                    "p",
                    KittyClipboardReadOutcome::Error(KittyClipboardStatus::Enosys)
                )
            );
            assert_eq!(reads.pending_len(), 0);
        }
    }

    #[test]
    fn a_read_reads_the_selection_its_location_is() {
        let (tx, _rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        reads.queue(&mut vec![read(
            &tx,
            "p",
            ClipboardLocation::Primary,
            KittyClipboardReadRequest::List,
        )]);
        reads.apply_queued(&mut starter);
        assert_eq!(starter.started, [Started::List(SelectionKind::Primary)]);
    }

    #[test]
    fn a_pane_closed_before_its_read_starts_gets_nothing_and_nothing_is_read() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        reads.queue(&mut vec![read(
            &tx,
            "c",
            ClipboardLocation::Clipboard,
            names(&["text/plain"]),
        )]);
        drop(tx);
        reads.apply_queued(&mut starter);
        assert_eq!(starter.started, vec![]);
        assert_eq!(reads.pending_len(), 0);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_pane_closed_while_its_read_is_pending_gets_no_send_and_does_not_hold_its_channel() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(&mut reads, &mut starter, &tx, "c", names(&["a/x", "a/y"]));
        assert_eq!(Arc::strong_count(&tx), 1, "the read holds a Weak only");
        drop(tx);

        reads.finish(1, bytes(b"x"), &mut starter);
        assert!(rx.try_recv().is_err(), "no sender is left to send");
        assert_eq!(reads.pending_len(), 0, "the aggregate is dropped");
        assert_eq!(
            starter.started.len(),
            1,
            "the second type is never asked for"
        );
    }

    #[test]
    fn a_second_read_from_a_pane_with_one_pending_is_ebusy_and_the_first_still_answers() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(&mut reads, &mut starter, &tx, "one", names(&["text/plain"]));
        start_read(&mut reads, &mut starter, &tx, "two", names(&["text/plain"]));
        assert_eq!(starter.started.len(), 1, "the second starts nothing");
        assert_eq!(
            only_reply(&rx),
            data_reply(
                "two",
                KittyClipboardReadOutcome::Error(KittyClipboardStatus::Ebusy)
            )
        );

        reads.finish(1, bytes(b"first"), &mut starter);
        assert_eq!(
            only_reply(&rx),
            data_reply(
                "one",
                KittyClipboardReadOutcome::Types(vec![typed("text/plain", b"first")])
            )
        );

        start_read(
            &mut reads,
            &mut starter,
            &tx,
            "three",
            names(&["text/plain"]),
        );
        assert_eq!(starter.started.len(), 2, "the pane may read again");
    }

    #[test]
    fn two_reads_queued_together_from_one_pane_admit_the_first_only() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        reads.queue(&mut vec![
            read(
                &tx,
                "a",
                ClipboardLocation::Clipboard,
                KittyClipboardReadRequest::List,
            ),
            read(
                &tx,
                "b",
                ClipboardLocation::Clipboard,
                KittyClipboardReadRequest::List,
            ),
        ]);
        reads.apply_queued(&mut starter);
        assert_eq!(starter.started.len(), 1);
        assert_eq!(
            only_reply(&rx),
            data_reply(
                "b",
                KittyClipboardReadOutcome::Error(KittyClipboardStatus::Ebusy)
            )
        );
    }

    #[test]
    fn reads_from_different_panes_are_answered_each_on_its_own_pane() {
        let (tx_a, rx_a) = channel();
        let (tx_b, rx_b) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(&mut reads, &mut starter, &tx_a, "a", names(&["text/plain"]));
        start_read(&mut reads, &mut starter, &tx_b, "b", names(&["text/plain"]));
        assert_eq!(starter.started.len(), 2);

        reads.finish(2, bytes(b"for b"), &mut starter);
        assert_eq!(
            only_reply(&rx_b),
            data_reply(
                "b",
                KittyClipboardReadOutcome::Types(vec![typed("text/plain", b"for b")])
            )
        );
        assert!(rx_a.try_recv().is_err());
        reads.finish(1, bytes(b"for a"), &mut starter);
        assert_eq!(
            only_reply(&rx_a),
            data_reply(
                "a",
                KittyClipboardReadOutcome::Types(vec![typed("text/plain", b"for a")])
            )
        );
    }

    #[test]
    fn an_unknown_or_repeated_read_token_is_ignored() {
        let (tx, rx) = channel();
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        start_read(&mut reads, &mut starter, &tx, "k", names(&["text/plain"]));
        assert!(!reads.owns(99));
        reads.finish(99, bytes(b"stray"), &mut starter);
        assert!(rx.try_recv().is_err());
        reads.finish(1, bytes(b"x"), &mut starter);
        reads.finish(1, bytes(b"again"), &mut starter);
        assert_eq!(
            only_reply(&rx),
            data_reply(
                "k",
                KittyClipboardReadOutcome::Types(vec![typed("text/plain", b"x")])
            )
        );
    }

    #[test]
    fn nothing_queued_reads_nothing() {
        let (mut reads, mut starter) = (KittyReads::<u32>::default(), FakeStarter::any_mime());
        reads.apply_queued(&mut starter);
        assert_eq!(starter.started, vec![]);
        assert_eq!(reads.pending_len(), 0);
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
