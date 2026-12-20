//! The owner thread: it holds this process's copies and answers every other
//! client's requests for them.
//!
//! One thread per backend, with its own connection and a hidden window. It
//! waits on the connection's socket, and the facade wakes it for a command by
//! sending a `ClientMessage` to that window from a second connection, so
//! neither side ever blocks on the other. The thread never waits without a
//! bound that matters: it sleeps until something arrives, but every pending
//! acquisition and every transfer in progress has a deadline that wakes it.

use std::os::fd::AsFd;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, EventMask, PropMode, Property,
    SELECTION_NOTIFY_EVENT, SelectionClearEvent, SelectionNotifyEvent, SelectionRequestEvent,
    Window,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use super::atom_budget::{AtomBudget, ServerKnows};
use super::conn::{Failure, Interning, intern_all, intern_many};
use super::handoff::{HANDOFF_TIMEOUT, Handoff, decide, is_excluded};
use super::incr::{IncrSend, MAX_INCR_SENDS, chunk_size, needs_incr, size_hint};
use super::own::OwnState;
use super::serve::{
    Answer, MAX_MULTIPLE_PAIRS, OwnedSelection, ProtocolAtoms, answer, answer_multiple, is_older,
    parse_pairs,
};
use super::targets::offered_names;
use crate::fd_wait::{wait_readable, wait_readable_forever};
use crate::write_gate::{StartWrite, WriteGate};
use crate::{BackendFailure, ClipboardContent, ClipboardError, SelectionKind};

/// How long taking ownership may wait for the server's timestamp before it is
/// given up. A server that never answers must not hold a copy up for ever; the
/// facade's own wait for the answer is a little longer.
pub const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(2);

/// The atoms the owner and its facade share.
#[derive(Debug, Clone, Copy)]
pub struct OwnerAtoms {
    pub clipboard: Atom,
    pub protocol: ProtocolAtoms,
    pub incr: Atom,
    /// The type of a `MULTIPLE` request's property.
    pub atom_pair: Atom,
    pub clipboard_manager: Atom,
    pub save_targets: Atom,
    /// The property the clipboard manager is asked to answer on.
    pub handoff_property: Atom,
    /// The property on the owner's own window that a zero-length write is made
    /// to, to learn the server's time.
    pub time_property: Atom,
    /// The type of the message that wakes the owner thread.
    pub wake: Atom,
}

impl OwnerAtoms {
    /// Interns the atoms on `conn`.
    ///
    /// # Errors
    ///
    /// [`Failure::Protocol`] when a request fails.
    pub fn intern(conn: &RustConnection) -> Result<Self, Failure> {
        let [
            clipboard,
            targets,
            timestamp,
            multiple,
            atom_pair,
            incr,
            time_property,
            wake,
            clipboard_manager,
            save_targets,
            handoff_property,
        ] = intern_all(
            conn,
            [
                "CLIPBOARD",
                "TARGETS",
                "TIMESTAMP",
                "MULTIPLE",
                "ATOM_PAIR",
                "INCR",
                "FREMINAL_CLIPBOARD_TIME",
                "FREMINAL_CLIPBOARD_WAKE",
                "CLIPBOARD_MANAGER",
                "SAVE_TARGETS",
                "FREMINAL_CLIPBOARD_HANDOFF",
            ],
            Interning::Create,
        )?;
        Ok(Self {
            clipboard,
            protocol: ProtocolAtoms {
                targets,
                timestamp,
                multiple,
                save_targets: None,
            },
            incr,
            atom_pair,
            clipboard_manager,
            save_targets,
            handoff_property,
            time_property,
            wake,
        })
    }

    /// The atom naming `kind`.
    pub fn selection(&self, kind: SelectionKind) -> Atom {
        match kind {
            SelectionKind::Clipboard => self.clipboard,
            SelectionKind::Primary => AtomEnum::PRIMARY.into(),
        }
    }

    /// The selection `atom` names, if it is one this backend handles.
    pub fn kind_of(&self, atom: Atom) -> Option<SelectionKind> {
        if atom == self.clipboard {
            Some(SelectionKind::Clipboard)
        } else if atom == Atom::from(AtomEnum::PRIMARY) {
            Some(SelectionKind::Primary)
        } else {
            None
        }
    }
}

/// What the facade asks the owner thread to do.
pub enum Command {
    /// Take ownership of `kind` with `content`, and report the result.
    Set {
        kind: SelectionKind,
        content: Arc<ClipboardContent>,
        /// Whether the caller is still waiting; checked when the thread first
        /// acts on the command, so a copy whose caller gave up never lands.
        gate: Arc<WriteGate>,
        reply: SyncSender<Result<(), ClipboardError>>,
    },
    /// Stop the thread.
    Shutdown,
}

/// Gives a copy's caller its answer. A caller that gave up waiting has dropped
/// its end, which is expected and not an error.
fn answer_caller(
    reply: &SyncSender<Result<(), ClipboardError>>,
    result: Result<(), ClipboardError>,
) {
    if reply.send(result).is_err() {
        tracing::debug!("X11 clipboard copy finished after its caller stopped waiting");
    }
}

/// An ownership change waiting for the server's timestamp.
struct Pending {
    kind: SelectionKind,
    content: Arc<ClipboardContent>,
    targets: Vec<(Atom, String)>,
    reply: SyncSender<Result<(), ClipboardError>>,
    deadline: Instant,
}

/// What the command check found.
enum Next {
    /// Nothing to do now.
    Idle,
    /// A command was started: look at the connection again before sleeping.
    Busy,
    /// The thread is to stop.
    Stop,
}

/// The owner thread's state.
pub struct Owner {
    conn: RustConnection,
    window: Window,
    atoms: OwnerAtoms,
    commands: Receiver<Command>,
    own: Arc<OwnState>,
    clipboard: Option<OwnedSelection>,
    primary: Option<OwnedSelection>,
    transfers: Vec<IncrSend>,
    pending: Option<Pending>,
    chunk: usize,
    budget: AtomBudget,
}

impl Owner {
    /// An owner over `conn` and its hidden `window`, taking commands from
    /// `commands` and publishing what it owns to `own`.
    pub fn new(
        conn: RustConnection,
        window: Window,
        atoms: OwnerAtoms,
        commands: Receiver<Command>,
        own: Arc<OwnState>,
    ) -> Self {
        let chunk = chunk_size(conn.maximum_request_bytes());
        Self {
            conn,
            window,
            atoms,
            commands,
            own,
            clipboard: None,
            primary: None,
            transfers: Vec::new(),
            pending: None,
            chunk,
            budget: AtomBudget::new(),
        }
    }

    /// Runs until told to stop or the connection breaks.
    pub fn run(mut self) {
        loop {
            if self.drain_events().is_err() {
                break;
            }
            // An acquisition that has run out of time is dropped first, so a
            // copy queued behind it starts now and not on some later wake.
            self.sweep(Instant::now());
            match self.next_command() {
                Next::Stop => {
                    self.hand_off();
                    break;
                }
                Next::Busy => continue,
                Next::Idle => {}
            }
            if self.wait_for_activity().is_err() {
                break;
            }
        }
        self.finish();
    }

    /// Releases everything on the way out: whoever waits for a pending copy is
    /// told the backend is gone, and nothing is owned any more.
    fn finish(&mut self) {
        if let Some(pending) = self.pending.take() {
            answer_caller(&pending.reply, Err(ClipboardError::Unavailable));
        }
        self.clipboard = None;
        self.primary = None;
        self.own.clear();
        tracing::debug!("X11 clipboard owner thread ended");
    }

    const fn slot(&mut self, kind: SelectionKind) -> &mut Option<OwnedSelection> {
        match kind {
            SelectionKind::Clipboard => &mut self.clipboard,
            SelectionKind::Primary => &mut self.primary,
        }
    }

    const fn owned(&self, kind: SelectionKind) -> Option<&OwnedSelection> {
        match kind {
            SelectionKind::Clipboard => self.clipboard.as_ref(),
            SelectionKind::Primary => self.primary.as_ref(),
        }
    }

    // -- commands ----------------------------------------------------------

    fn next_command(&mut self) -> Next {
        // One ownership change at a time: the next waits in the channel.
        if self.pending.is_some() {
            return Next::Idle;
        }
        match self.commands.try_recv() {
            Ok(Command::Set {
                kind,
                content,
                gate,
                reply,
            }) => {
                if gate.start() == StartWrite::Skip {
                    tracing::debug!(?kind, "X11 clipboard copy skipped: its caller gave up");
                    return Next::Busy;
                }
                self.begin_set(kind, content, reply);
                Next::Busy
            }
            Ok(Command::Shutdown) | Err(TryRecvError::Disconnected) => Next::Stop,
            Err(TryRecvError::Empty) => Next::Idle,
        }
    }

    /// Starts taking ownership: interns the offered names, then asks the
    /// server for the time by a zero-length property write to our own window.
    /// The `PropertyNotify` that answers finishes the change.
    fn begin_set(
        &mut self,
        kind: SelectionKind,
        content: Arc<ClipboardContent>,
        reply: SyncSender<Result<(), ClipboardError>>,
    ) {
        let started = self.resolve_names(&content).and_then(|targets| {
            if targets.is_empty() {
                return Ok(None);
            }
            self.request_time()?;
            Ok(Some(targets))
        });
        match started {
            Ok(None) => {
                tracing::debug!(
                    ?kind,
                    "X11 clipboard has no name left to offer a copy under"
                );
                answer_caller(&reply, Err(ClipboardError::NotRepresentable));
            }
            Ok(Some(targets)) => {
                self.pending = Some(Pending {
                    kind,
                    content,
                    targets,
                    reply,
                    deadline: Instant::now() + ACQUIRE_TIMEOUT,
                });
            }
            Err(failure) => {
                tracing::debug!(%failure, ?kind, "X11 clipboard could not start a copy");
                answer_caller(&reply, Err(ClipboardError::Backend(BackendFailure::Other)));
            }
        }
    }

    /// The atoms `content` is offered under. A name the server already knows
    /// costs nothing; a name it must create is spent from the budget, and one
    /// over the budget is dropped from the offer (only the count is logged).
    fn resolve_names(
        &mut self,
        content: &ClipboardContent,
    ) -> Result<Vec<(Atom, String)>, Failure> {
        let names = offered_names(content);
        let wanted = names.len();
        let known = intern_many(&self.conn, &names, Interning::ExistingOnly)?;
        // `None` marks a name that is admitted and still has to be created.
        let mut admitted: Vec<(String, Option<Atom>)> = Vec::with_capacity(names.len());
        for (name, atom) in names.into_iter().zip(known) {
            if atom != NONE {
                admitted.push((name, Some(atom)));
            } else if self.budget.admit(&name, ServerKnows::No) {
                admitted.push((name, None));
            }
        }
        let to_create: Vec<String> = admitted
            .iter()
            .filter(|(_, atom)| atom.is_none())
            .map(|(name, _)| name.clone())
            .collect();
        let mut created = intern_many(&self.conn, &to_create, Interning::Create)?.into_iter();
        let mut resolved = Vec::with_capacity(admitted.len());
        for (name, atom) in admitted {
            let atom = match atom {
                Some(atom) => atom,
                None => created.next().ok_or(Failure::Protocol)?,
            };
            resolved.push((atom, name));
        }
        if resolved.len() < wanted {
            tracing::debug!(
                dropped = wanted - resolved.len(),
                "X11 clipboard dropped names over the atom budget"
            );
        }
        Ok(resolved)
    }

    fn request_time(&self) -> Result<(), Failure> {
        self.conn.change_property(
            PropMode::APPEND,
            self.window,
            self.atoms.time_property,
            AtomEnum::STRING,
            8,
            0,
            &[],
        )?;
        self.conn.flush()?;
        Ok(())
    }

    /// Takes the selection with the server's `time`, checks that it is ours,
    /// and answers whoever asked for the copy.
    fn finish_set(&mut self, time: u32) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let result = self.take_ownership(pending.kind, time);
        if result.is_ok() {
            let owned = OwnedSelection {
                content: Arc::clone(&pending.content),
                time,
                targets: pending.targets,
            };
            *self.slot(pending.kind) = Some(owned);
            self.own.set(pending.kind, Some(pending.content));
            tracing::debug!(kind = ?pending.kind, "X11 clipboard took the selection");
        }
        answer_caller(&pending.reply, result);
    }

    fn take_ownership(&self, kind: SelectionKind, time: u32) -> Result<(), ClipboardError> {
        let selection = self.atoms.selection(kind);
        let other = ClipboardError::Backend(BackendFailure::Other);
        self.conn
            .set_selection_owner(self.window, selection, time)
            .map_err(|_| other)?;
        let owner = self
            .conn
            .get_selection_owner(selection)
            .map_err(|_| other)?
            .reply()
            .map_err(|_| other)?
            .owner;
        if owner == self.window {
            Ok(())
        } else {
            Err(ClipboardError::Backend(BackendFailure::Occupied))
        }
    }

    // -- events ------------------------------------------------------------

    fn drain_events(&mut self) -> Result<(), Failure> {
        while let Some(event) = self.conn.poll_for_event()? {
            self.on_event(&event);
        }
        Ok(())
    }

    fn on_event(&mut self, event: &Event) {
        match event {
            Event::SelectionRequest(request) => self.serve(request),
            Event::SelectionClear(clear) => self.on_clear(clear),
            Event::PropertyNotify(notify) => {
                if notify.window == self.window
                    && notify.atom == self.atoms.time_property
                    && notify.state == Property::NEW_VALUE
                {
                    self.finish_set(notify.time);
                } else if notify.state == Property::DELETE {
                    self.advance(notify.window, notify.atom);
                }
            }
            // The requestor's window is gone: nothing more can be delivered.
            Event::DestroyNotify(destroyed) => {
                self.transfers
                    .retain(|transfer| transfer.requestor() != destroyed.window);
            }
            // A request to a window that has since gone, and similar: the
            // transfer concerned stalls out, which is how it is dropped.
            Event::Error(_) => tracing::debug!("X11 clipboard saw a protocol error"),
            _ => {}
        }
    }

    /// Another client took the selection: what it held is dropped, unless the
    /// message is about an ownership older than ours.
    fn on_clear(&mut self, clear: &SelectionClearEvent) {
        let Some(kind) = self.atoms.kind_of(clear.selection) else {
            return;
        };
        let current = self
            .owned(kind)
            .is_some_and(|owned| clear.time == CURRENT_TIME || !is_older(clear.time, owned.time));
        if current {
            *self.slot(kind) = None;
            self.own.set(kind, None);
            tracing::debug!(?kind, "X11 clipboard lost the selection");
        }
    }

    // -- serving -----------------------------------------------------------

    fn serve(&mut self, request: &SelectionRequestEvent) {
        // An old client names no property: the target doubles as one.
        let property = if request.property == NONE {
            request.target
        } else {
            request.property
        };
        let reply_property = match self.respond(request, property) {
            Ok(true) => property,
            Ok(false) => NONE,
            Err(failure) => {
                tracing::debug!(%failure, "X11 clipboard could not answer a request");
                NONE
            }
        };
        if let Err(failure) = self.notify(request, reply_property) {
            tracing::debug!(%failure, "X11 clipboard could not notify a requestor");
        }
    }

    /// Writes the answer to `property` on the requestor. `false` is a refusal.
    fn respond(
        &mut self,
        request: &SelectionRequestEvent,
        property: Atom,
    ) -> Result<bool, Failure> {
        let Some(kind) = self.atoms.kind_of(request.selection) else {
            return Ok(false);
        };
        if request.target == self.atoms.protocol.multiple {
            return self.respond_multiple(request, kind, property);
        }
        let decision = self.owned(kind).map_or(Answer::Refuse, |owned| {
            answer(
                owned,
                self.protocol_for(kind, owned),
                request.target,
                request.time,
            )
        });
        match decision {
            Answer::Refuse => Ok(false),
            Answer::Targets(atoms) => {
                self.conn.change_property32(
                    PropMode::REPLACE,
                    request.requestor,
                    property,
                    AtomEnum::ATOM,
                    &atoms,
                )?;
                Ok(true)
            }
            Answer::Timestamp(time) => {
                self.conn.change_property32(
                    PropMode::REPLACE,
                    request.requestor,
                    property,
                    AtomEnum::INTEGER,
                    &[time],
                )?;
                Ok(true)
            }
            Answer::Data { type_, bytes } => {
                if needs_incr(bytes.len(), self.chunk) {
                    self.start_incr(request.requestor, property, type_, bytes)
                } else {
                    self.conn.change_property8(
                        PropMode::REPLACE,
                        request.requestor,
                        property,
                        type_,
                        &bytes,
                    )?;
                    Ok(true)
                }
            }
        }
    }

    /// The protocol atoms for `owned`: only CLIPBOARD is handed to a manager,
    /// and a sensitive copy is not.
    fn protocol_for(&self, kind: SelectionKind, owned: &OwnedSelection) -> ProtocolAtoms {
        let hands_over = kind == SelectionKind::Clipboard && !is_excluded(&owned.content);
        ProtocolAtoms {
            save_targets: hands_over.then_some(self.atoms.save_targets),
            ..self.atoms.protocol
        }
    }

    /// Answers a `MULTIPLE` request (ICCCM 2.6.2): the property holds
    /// (target, property) pairs; each is answered as its own request, a
    /// refused pair has its target replaced by `None` in the list written
    /// back, and the whole is then acknowledged. A pair whose data would need
    /// an `INCR` series is refused, as a series cannot run inside one request.
    fn respond_multiple(
        &self,
        request: &SelectionRequestEvent,
        kind: SelectionKind,
        property: Atom,
    ) -> Result<bool, Failure> {
        let reply = self
            .conn
            .get_property(
                false,
                request.requestor,
                property,
                self.atoms.atom_pair,
                0,
                u32::try_from(MAX_MULTIPLE_PAIRS * 2 + 1).unwrap_or(u32::MAX),
            )?
            .reply()?;
        let Some(pairs) = reply
            .value32()
            .filter(|_| reply.bytes_after == 0 && reply.type_ == self.atoms.atom_pair)
            .and_then(|values| parse_pairs(&values.collect::<Vec<_>>()))
        else {
            return Ok(false);
        };
        let chunk = self.chunk;
        let answers = match self.owned(kind) {
            Some(owned) => answer_multiple(
                owned,
                self.protocol_for(kind, owned),
                &pairs,
                request.time,
                |len| needs_incr(len, chunk),
            ),
            None => return Ok(false),
        };
        let mut written: Vec<Atom> = Vec::with_capacity(pairs.len() * 2);
        for pair in &answers {
            let done = match &pair.answer {
                Answer::Data { type_, bytes } => self
                    .conn
                    .change_property8(
                        PropMode::REPLACE,
                        request.requestor,
                        pair.property,
                        *type_,
                        bytes,
                    )
                    .is_ok(),
                Answer::Targets(atoms) => self
                    .conn
                    .change_property32(
                        PropMode::REPLACE,
                        request.requestor,
                        pair.property,
                        AtomEnum::ATOM,
                        atoms,
                    )
                    .is_ok(),
                Answer::Timestamp(time) => self
                    .conn
                    .change_property32(
                        PropMode::REPLACE,
                        request.requestor,
                        pair.property,
                        AtomEnum::INTEGER,
                        &[*time],
                    )
                    .is_ok(),
                Answer::Refuse => false,
            };
            written.push(if done { pair.target } else { NONE });
            written.push(pair.property);
        }
        self.conn.change_property32(
            PropMode::REPLACE,
            request.requestor,
            property,
            self.atoms.atom_pair,
            &written,
        )?;
        Ok(true)
    }

    /// Announces a series, and registers it to be continued as the requestor
    /// deletes the property. Refused when too many are already running or one
    /// to the same property is.
    fn start_incr(
        &mut self,
        requestor: Window,
        property: Atom,
        type_: Atom,
        bytes: Arc<[u8]>,
    ) -> Result<bool, Failure> {
        let busy = self.transfers.iter().any(|t| t.is_for(requestor, property));
        if busy || self.transfers.len() >= MAX_INCR_SENDS {
            tracing::debug!(
                active = self.transfers.len(),
                "X11 clipboard refused a large transfer: too many in progress"
            );
            return Ok(false);
        }
        // Interest in the requestor's property deletions (and in its window
        // going away) is selected before the series is announced.
        self.conn.change_window_attributes(
            requestor,
            &ChangeWindowAttributesAux::new()
                .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
        )?;
        self.conn.change_property32(
            PropMode::REPLACE,
            requestor,
            property,
            self.atoms.incr,
            &[size_hint(bytes.len())],
        )?;
        tracing::debug!(len = bytes.len(), "X11 clipboard started a large transfer");
        self.transfers.push(IncrSend::new(
            requestor,
            property,
            type_,
            bytes,
            self.chunk,
            Instant::now(),
        ));
        Ok(true)
    }

    /// The requestor deleted `property`: write its next piece.
    fn advance(&mut self, window: Window, property: Atom) {
        let Some(position) = self
            .transfers
            .iter()
            .position(|transfer| transfer.is_for(window, property))
        else {
            return;
        };
        let Some(transfer) = self.transfers.get_mut(position) else {
            return;
        };
        let range = transfer.next_range(Instant::now());
        let ended = range.is_empty();
        let written = self
            .conn
            .change_property8(
                PropMode::REPLACE,
                window,
                property,
                transfer.type_(),
                transfer.piece(range),
            )
            .map_err(Failure::from)
            .and_then(|_| self.conn.flush().map_err(Failure::from));
        if ended || written.is_err() {
            if let Err(failure) = written {
                tracing::debug!(%failure, "X11 clipboard could not write a piece");
            }
            self.transfers.remove(position);
            self.release_requestor(window);
        }
    }

    /// Stops watching a requestor once no transfer to it remains.
    fn release_requestor(&self, window: Window) {
        if self.transfers.iter().any(|t| t.requestor() == window) {
            return;
        }
        let released = self
            .conn
            .change_window_attributes(
                window,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
            )
            .map_err(Failure::from)
            .and_then(|_| self.conn.flush().map_err(Failure::from));
        if let Err(failure) = released {
            tracing::debug!(%failure, "X11 clipboard could not release a requestor");
        }
    }

    /// Tells the requestor the conversion is finished: `property` is `NONE`
    /// for a refusal.
    fn notify(&self, request: &SelectionRequestEvent, property: Atom) -> Result<(), Failure> {
        let event = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property,
        };
        self.conn
            .send_event(false, request.requestor, EventMask::NO_EVENT, event)?;
        self.conn.flush()?;
        Ok(())
    }

    // -- handing the clipboard to a clipboard manager --------------------------

    /// On the way out: lets a clipboard manager keep the clipboard, if one runs
    /// and we still own it (see the handoff module).
    fn hand_off(&mut self) {
        let owners = self
            .selection_owner(self.atoms.clipboard)
            .and_then(|clipboard| {
                self.selection_owner(self.atoms.clipboard_manager)
                    .map(|manager| (clipboard, manager))
            });
        let Ok((clipboard_owner, manager_owner)) = owners else {
            tracing::debug!("X11 clipboard could not look up the clipboard manager");
            return;
        };
        let content = self
            .clipboard
            .as_ref()
            .map(|owned| Arc::clone(&owned.content));
        match decide(
            content.as_deref(),
            clipboard_owner,
            self.window,
            manager_owner,
        ) {
            Handoff::Request => {
                if let Err(failure) = self.request_save() {
                    tracing::debug!(%failure, "X11 clipboard handoff failed");
                }
            }
            Handoff::Excluded => {
                let released = self
                    .conn
                    .set_selection_owner(NONE, self.atoms.clipboard, CURRENT_TIME)
                    .map_err(Failure::from)
                    .and_then(|_| self.conn.flush().map_err(Failure::from));
                if let Err(failure) = released {
                    tracing::debug!(%failure, "X11 clipboard could not release a sensitive copy");
                }
            }
            Handoff::NoManager | Handoff::NotOwner => {
                tracing::debug!("X11 clipboard has nothing to hand to a clipboard manager");
            }
        }
    }

    /// The owner of `selection`, or `None` when it has none.
    fn selection_owner(&self, selection: Atom) -> Result<Option<Window>, Failure> {
        let owner = self.conn.get_selection_owner(selection)?.reply()?.owner;
        Ok((owner != NONE).then_some(owner))
    }

    /// Asks the manager to save, then keeps answering its requests (they are
    /// served like any other client's, in pieces if need be) until it says it
    /// is done or [`HANDOFF_TIMEOUT`] passes.
    fn request_save(&mut self) -> Result<(), Failure> {
        self.conn.convert_selection(
            self.window,
            self.atoms.clipboard_manager,
            self.atoms.save_targets,
            self.atoms.handoff_property,
            CURRENT_TIME,
        )?;
        self.conn.flush()?;
        let deadline = Instant::now() + HANDOFF_TIMEOUT;
        loop {
            while let Some(event) = self.conn.poll_for_event()? {
                if let Event::SelectionNotify(done) = &event
                    && (done.requestor, done.selection)
                        == (self.window, self.atoms.clipboard_manager)
                {
                    tracing::debug!("X11 clipboard manager saved the clipboard");
                    return Ok(());
                }
                self.on_event(&event);
            }
            let now = Instant::now();
            self.sweep(now);
            let Some(left) = deadline
                .checked_duration_since(now)
                .filter(|left| !left.is_zero())
            else {
                tracing::warn!("X11 clipboard manager did not confirm saving in time");
                return Ok(());
            };
            self.conn.flush()?;
            wait_readable(self.conn.stream().as_fd(), left).map_err(|errno| {
                tracing::debug!(%errno, "X11 clipboard handoff could not wait");
                Failure::Protocol
            })?;
        }
    }

    // -- deadlines and waiting ---------------------------------------------

    /// Drops what has waited too long: a copy still waiting for the server's
    /// time, and every transfer whose requestor has stopped deleting.
    fn sweep(&mut self, now: Instant) {
        if self.pending.as_ref().is_some_and(|p| now >= p.deadline)
            && let Some(pending) = self.pending.take()
        {
            tracing::warn!("X11 clipboard gave up waiting for the server's time");
            answer_caller(
                &pending.reply,
                Err(ClipboardError::Backend(BackendFailure::Other)),
            );
        }
        let stalled: Vec<Window> = self
            .transfers
            .iter()
            .filter(|transfer| transfer.is_stalled(now))
            .map(IncrSend::requestor)
            .collect();
        if stalled.is_empty() {
            return;
        }
        self.transfers.retain(|transfer| !transfer.is_stalled(now));
        tracing::warn!(
            abandoned = stalled.len(),
            "X11 clipboard abandoned transfers whose requestor stopped reading"
        );
        for window in stalled {
            self.release_requestor(window);
        }
    }

    /// The nearest moment something must be looked at again.
    fn next_deadline(&self) -> Option<Instant> {
        self.transfers
            .iter()
            .map(IncrSend::stall_deadline)
            .chain(self.pending.as_ref().map(|pending| pending.deadline))
            .min()
    }

    /// Sleeps until the connection has something to read, or the nearest
    /// deadline passes.
    fn wait_for_activity(&self) -> Result<(), Failure> {
        self.conn.flush()?;
        let fd = self.conn.stream().as_fd();
        let waited = self.next_deadline().map_or_else(
            || wait_readable_forever(fd),
            |deadline| wait_readable(fd, deadline.saturating_duration_since(Instant::now())),
        );
        waited.map(drop).map_err(|errno| {
            tracing::debug!(%errno, "X11 clipboard owner could not wait on its connection");
            Failure::Protocol
        })
    }
}
