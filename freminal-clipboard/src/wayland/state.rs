//! Protocol state of the guest clipboard: the globals it bound, the
//! per-seat objects it created, and the handlers that feed the focus and
//! serial tracker.
//!
//! The structure follows smithay-clipboard's `state.rs` (MIT; see
//! `ATTRIBUTIONS.md`), reduced to the parts this subsystem uses and rebuilt
//! on its own event queue rather than a calloop loop.

use std::collections::HashMap;
use std::sync::Arc;

use smithay_client_toolkit::data_device_manager::data_device::{
    DataDevice, DataDeviceData, DataDeviceHandler,
};
use smithay_client_toolkit::data_device_manager::data_offer::{DataOfferHandler, DragOffer};
use smithay_client_toolkit::data_device_manager::data_source::DataSourceHandler;
use smithay_client_toolkit::data_device_manager::{DataDeviceManagerState, WritePipe};
use smithay_client_toolkit::primary_selection::PrimarySelectionManagerState;
use smithay_client_toolkit::primary_selection::device::{
    PrimarySelectionDevice, PrimarySelectionDeviceData, PrimarySelectionDeviceHandler,
};
use smithay_client_toolkit::primary_selection::selection::PrimarySelectionSourceHandler;
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::pointer::{
    PointerData, PointerEvent, PointerEventKind, PointerHandler,
};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::{
    delegate_data_device, delegate_pointer, delegate_primary_selection, delegate_registry,
    delegate_seat, registry_handlers,
};
use wayland_backend::client::ObjectId;
use wayland_client::globals::GlobalList;
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_data_device::WlDataDevice;
use wayland_client::protocol::wl_data_device_manager::DndAction;
use wayland_client::protocol::wl_data_source::WlDataSource;
use wayland_client::protocol::wl_display::WlDisplay;
use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::wp::primary_selection::zv1::client::zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1;
use wayland_protocols::wp::primary_selection::zv1::client::zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1;

use super::confirm::{Generation, PendingConfirmations, Verdict};
use super::fallback::{resolve_copy, text_for_fallback};
use super::offer::CurrentOffer;
use super::seat::{SeatTracker, reading_seat};
use super::source::{self, MAX_SEND_THREADS, OwnedSelections, SourceObject, offered_names};
use crate::thread_slots::ThreadSlots;
use crate::{ClipboardContent, ClipboardError, SelectionKind};

/// The first protocol version of `wl_keyboard` and `wl_pointer` that has a
/// `release` request.
const RELEASE_SINCE_VERSION: u32 = 3;

/// Identifies a seat by its protocol object id.
///
/// `ObjectId` itself cannot key a map (it carries an atomic liveness flag),
/// and the numeric id is unique among the connection's live objects, which is
/// all a seat table needs: a seat's entries are removed with the seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeatKey(u32);

impl SeatKey {
    fn of(seat: &WlSeat) -> Self {
        Self::from_id(&seat.id())
    }

    fn from_id(id: &ObjectId) -> Self {
        Self(id.protocol_id())
    }
}

/// Which of a copy's two `wl_display.sync` requests a callback answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopySyncPhase {
    /// Sent just before the copy's request. It completes after every event
    /// the compositor sent before it handled that request, so a `selection`
    /// event seen after it can be the request's answer.
    Barrier,
    /// Sent just after the copy's request. It completes after the
    /// compositor's answer to the request, if it sends one: compositors
    /// announce an accepted selection to the setter before answering a later
    /// sync (wlroots does; the protocol does not write that down).
    Confirm,
}

/// The user data of a `wl_display.sync` issued around a copy: which copy it
/// belongs to, and which of the two syncs it is.
#[derive(Debug, Clone, Copy)]
struct CopySync {
    seat: SeatKey,
    kind: SelectionKind,
    generation: Generation,
    phase: CopySyncPhase,
}

impl CopySync {
    const fn new(
        seat: SeatKey,
        kind: SelectionKind,
        generation: Generation,
        phase: CopySyncPhase,
    ) -> Self {
        Self {
            seat,
            kind,
            generation,
            phase,
        }
    }
}

/// The protocol objects this clipboard created for one seat. They are held so
/// the compositor keeps delivering events to them; dropping one stops that.
#[derive(Default)]
struct SeatObjects {
    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
    data_device: Option<DataDevice>,
    primary_device: Option<PrimarySelectionDevice>,
}

impl SeatObjects {
    /// Releases the keyboard, if one was bound, so the compositor can free it.
    /// A keyboard older than the `release` request is only dropped.
    fn release_keyboard(&mut self) {
        if let Some(keyboard) = self.keyboard.take()
            && keyboard.version() >= RELEASE_SINCE_VERSION
        {
            keyboard.release();
        }
    }

    /// Releases the pointer, if one was bound; see [`Self::release_keyboard`].
    fn release_pointer(&mut self) {
        if let Some(pointer) = self.pointer.take()
            && pointer.version() >= RELEASE_SINCE_VERSION
        {
            pointer.release();
        }
    }

    /// Gives up every object of this seat that has a `release` request. The
    /// data devices release themselves when dropped.
    fn release_all(&mut self) {
        self.release_keyboard();
        self.release_pointer();
        self.data_device = None;
        self.primary_device = None;
    }
}

/// Everything the guest queue's handlers read and write.
pub struct GuestState {
    registry_state: RegistryState,
    seat_state: SeatState,
    data_device_manager: DataDeviceManagerState,
    /// `None` when the compositor offers no primary selection protocol.
    primary_manager: Option<PrimarySelectionManagerState>,
    seats: HashMap<SeatKey, SeatObjects>,
    tracker: SeatTracker<SeatKey>,
    /// The selections this clipboard currently owns on each seat, with their
    /// local copies.
    owned: OwnedSelections<SeatKey, SourceObject>,
    /// The send threads alive, against [`MAX_SEND_THREADS`].
    send_slots: ThreadSlots,
    /// The copies sent to the compositor and not yet known to be accepted.
    confirmations: PendingConfirmations<SeatKey>,
    /// The connection's display, which a copy's confirming sync is sent on.
    display: WlDisplay,
}

impl GuestState {
    /// Binds the globals the clipboard needs.
    ///
    /// # Errors
    ///
    /// [`ClipboardError::Unavailable`] when the compositor offers no
    /// `wl_data_device_manager`: without it nothing can be copied or pasted.
    pub fn new(
        globals: &GlobalList,
        queue_handle: &QueueHandle<Self>,
        display: WlDisplay,
    ) -> Result<Self, ClipboardError> {
        let data_device_manager =
            DataDeviceManagerState::bind(globals, queue_handle).map_err(|_| {
                tracing::warn!("the compositor offers no data device manager");
                ClipboardError::Unavailable
            })?;
        let primary_manager = PrimarySelectionManagerState::bind(globals, queue_handle).ok();
        tracing::debug!(
            primary_selection = primary_manager.is_some(),
            "guest clipboard bound its globals"
        );

        let seat_state = SeatState::new(globals, queue_handle);
        let mut seats = HashMap::new();
        let mut tracker = SeatTracker::default();
        // Seats that already exist are announced to the handlers only for
        // their capabilities, so they are recorded here.
        for seat in seat_state.seats() {
            let key = SeatKey::of(&seat);
            seats.insert(key, SeatObjects::default());
            tracker.add_seat(key);
        }
        Ok(Self {
            registry_state: RegistryState::new(globals),
            seat_state,
            data_device_manager,
            primary_manager,
            seats,
            tracker,
            owned: OwnedSelections::default(),
            send_slots: ThreadSlots::new(MAX_SEND_THREADS),
            confirmations: PendingConfirmations::default(),
            display,
        })
    }

    /// Tears down what the guest created on the shared connection: the
    /// keyboards and pointers are released, and the devices and the sources
    /// it owns are destroyed. The caller flushes the connection afterwards so
    /// the compositor sees the requests.
    ///
    /// This runs before the guest's queue is destroyed: a proxy is only
    /// released properly while the connection and the queue are still there.
    /// Calling it twice is harmless.
    pub fn shutdown(&mut self) {
        for objects in self.seats.values_mut() {
            objects.release_all();
        }
        drop(self.owned.release_kind(SelectionKind::Clipboard));
        drop(self.owned.release_kind(SelectionKind::Primary));
    }

    /// Whether the compositor offers the PRIMARY selection protocol.
    pub const fn has_primary_selection(&self) -> bool {
        self.primary_manager.is_some()
    }

    /// The seat and serial a copy would use now, or why there is none.
    pub fn copy_authority(&self) -> Result<(SeatKey, u32), ClipboardError> {
        self.tracker.copy_authority()
    }

    /// Takes ownership of the selection `kind` with `content`, announcing a new
    /// source on the seat that last had input. The request is only queued;
    /// the caller flushes the connection. The copy belongs to that seat: the
    /// sources other seats hold are left alone.
    ///
    /// A `wl_display.sync` goes before the request and another after it, on
    /// the guest's queue, without waiting for either. A compositor can drop
    /// the request without a word; the completion of the second sync tells
    /// such a copy from an accepted one, assuming the compositor announces an
    /// accepted selection to the setter before it answers a later sync (a
    /// behaviour, not a protocol guarantee), and releases it. The first sync
    /// keeps a selection announced before the request from being mistaken for
    /// its answer (see [`PendingConfirmations`]).
    ///
    /// # Errors
    ///
    /// [`ClipboardError::NoSerial`] without keyboard focus or an input serial
    /// (the compositor would refuse the selection anyway),
    /// [`ClipboardError::Unavailable`] when that seat has no data device for
    /// `kind`, and [`ClipboardError::Unsupported`] for PRIMARY when the
    /// compositor has no such protocol.
    pub fn copy_content(
        &mut self,
        kind: SelectionKind,
        content: Arc<ClipboardContent>,
        queue_handle: &QueueHandle<Self>,
    ) -> Result<(), ClipboardError> {
        let (seat, serial) = self.copy_authority()?;
        let names = offered_names(&content);
        let objects = self.seats.get(&seat).ok_or(ClipboardError::Unavailable)?;
        let (source, generation) = match kind {
            SelectionKind::Clipboard => {
                let device = objects
                    .data_device
                    .as_ref()
                    .ok_or(ClipboardError::Unavailable)?;
                let source = self
                    .data_device_manager
                    .create_copy_paste_source(queue_handle, names);
                let generation = start_confirmation(
                    &self.display,
                    &mut self.confirmations,
                    queue_handle,
                    (seat, kind),
                );
                source.set_selection(device, serial);
                (SourceObject::Clipboard(source), generation)
            }
            SelectionKind::Primary => {
                let manager = self
                    .primary_manager
                    .as_ref()
                    .ok_or(ClipboardError::Unsupported)?;
                let device = objects
                    .primary_device
                    .as_ref()
                    .ok_or(ClipboardError::Unavailable)?;
                let source = manager.create_selection_source(queue_handle, names);
                let generation = start_confirmation(
                    &self.display,
                    &mut self.confirmations,
                    queue_handle,
                    (seat, kind),
                );
                source.set_selection(device, serial);
                (SourceObject::Primary(source), generation)
            }
        };
        // The displaced source is dropped (destroyed) here, after the new one
        // was announced: destroying the live selection's source first would
        // clear the selection for an instant. Only this seat's source of this
        // kind is displaced; other seats keep theirs.
        drop(self.owned.replace(seat, kind, source, content));
        self.display.sync(
            queue_handle,
            CopySync::new(seat, kind, generation, CopySyncPhase::Confirm),
        );
        Ok(())
    }
}

/// Starts the confirmation of a copy of `kind` on `seat` and sends its barrier
/// sync. The caller sends the copy's `set_selection` request right after, so
/// the barrier is ahead of it on the connection.
fn start_confirmation(
    display: &WlDisplay,
    confirmations: &mut PendingConfirmations<SeatKey>,
    queue_handle: &QueueHandle<GuestState>,
    (seat, kind): (SeatKey, SelectionKind),
) -> Generation {
    let generation = confirmations.copied(seat, kind);
    display.sync(
        queue_handle,
        CopySync::new(seat, kind, generation, CopySyncPhase::Barrier),
    );
    generation
}

impl GuestState {
    /// [`GuestState::copy_content`], and when it fails only for want of a
    /// serial or focus, the copy `fallback` makes in its place. The fallback
    /// carries text only: it is given the content's plain-text form, so a copy
    /// of mixed content made through it keeps its text and drops every other
    /// format. On a successful fallback the guest gives up its own sources and
    /// local copies for `kind` on every seat; see [`resolve_copy`].
    ///
    /// # Errors
    ///
    /// The guest's error, unless it was [`ClipboardError::NoSerial`]; for that
    /// one, the fallback's error, or [`ClipboardError::NotRepresentable`] when
    /// the content has no plain-text form or that text is not valid UTF-8.
    pub fn copy_content_or(
        &mut self,
        kind: SelectionKind,
        content: &Arc<ClipboardContent>,
        queue_handle: &QueueHandle<Self>,
        fallback: impl FnOnce(&str) -> Result<(), ClipboardError>,
    ) -> Result<(), ClipboardError> {
        let guest = self.copy_content(kind, Arc::clone(content), queue_handle);
        resolve_copy(&mut self.owned, kind, guest, || {
            fallback(text_for_fallback(content)?)
        })
    }

    /// The seat a read of `kind` goes to: the focused seat that last had
    /// input, chosen from keyboard focus and not from copy authority, even
    /// when it has nothing for `kind` (a focused seat's empty selection must
    /// not be answered from another seat). With no focused seat (the window
    /// is not focused) it is the lowest-numbered seat that owns a copy or
    /// holds an offer, which is the only seat on virtually every system.
    fn reading_seat(&self, kind: SelectionKind) -> Option<SeatKey> {
        let focused = self.tracker.reading_authority();
        let with_offers = self
            .seats
            .keys()
            .copied()
            .filter(|seat| self.offer_of(*seat, kind).is_some());
        reading_seat(focused, self.owned.seats_owning(kind).chain(with_offers))
    }

    /// The text the reading seat owns for `kind`, if any: the local copy that
    /// a paste of our own selection is answered from. Another seat's copy
    /// never answers it.
    pub fn own_text(&self, kind: SelectionKind) -> Option<Arc<str>> {
        let seat = self.reading_seat(kind)?;
        self.owned.own_text(seat, kind)
    }

    /// The content the reading seat owns for `kind`, if any, whatever formats
    /// it holds. Another seat's copy never answers it.
    pub fn own_content(&self, kind: SelectionKind) -> Option<Arc<ClipboardContent>> {
        let seat = self.reading_seat(kind)?;
        self.owned.own_content(seat, kind)
    }

    /// The compositor's current offer for `kind` on the reading seat; see
    /// [`GuestState::reading_seat`] for how that seat is chosen.
    ///
    /// The data devices track the offer themselves: it is the one the
    /// compositor last announced as the selection, and stays until it is
    /// replaced or cleared. The compositor sends no selection to an unfocused
    /// client, so with no focused seat the offer is the one from the last time
    /// the keyboard was here and may be out of date.
    pub fn current_offer(&self, kind: SelectionKind) -> Option<CurrentOffer> {
        let seat = self.reading_seat(kind)?;
        self.offer_of(seat, kind)
    }

    /// The offer `seat`'s data device holds for `kind`, if any.
    fn offer_of(&self, seat: SeatKey, kind: SelectionKind) -> Option<CurrentOffer> {
        let objects = self.seats.get(&seat)?;
        match kind {
            SelectionKind::Clipboard => objects
                .data_device
                .as_ref()?
                .data()
                .selection_offer()
                .map(CurrentOffer::Clipboard),
            SelectionKind::Primary => objects
                .primary_device
                .as_ref()?
                .data()
                .selection_offer()
                .map(CurrentOffer::Primary),
        }
    }
}

impl SeatHandler for GuestState {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat) {
        let key = SeatKey::of(&seat);
        self.seats.entry(key).or_default();
        self.tracker.add_seat(key);
    }

    fn new_capability(
        &mut self,
        _: &Connection,
        queue_handle: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        let key = SeatKey::of(&seat);
        let Some(objects) = self.seats.get_mut(&key) else {
            return;
        };
        match capability {
            Capability::Keyboard => {
                // The keyboard is bound raw: only its serials and focus are
                // wanted, so no keymap handling is needed.
                if objects.keyboard.is_none() {
                    objects.keyboard = Some(seat.get_keyboard(queue_handle, key));
                }
                if objects.data_device.is_none() {
                    objects.data_device = Some(
                        self.data_device_manager
                            .get_data_device(queue_handle, &seat),
                    );
                }
                if objects.primary_device.is_none() {
                    objects.primary_device = self
                        .primary_manager
                        .as_ref()
                        .map(|manager| manager.get_selection_device(queue_handle, &seat));
                }
            }
            Capability::Pointer if objects.pointer.is_none() => {
                match self.seat_state.get_pointer(queue_handle, &seat) {
                    Ok(pointer) => objects.pointer = Some(pointer),
                    Err(error) => {
                        tracing::debug!(%error, "guest clipboard could not bind a pointer");
                    }
                }
            }
            _ => {}
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        let key = SeatKey::of(&seat);
        let Some(objects) = self.seats.get_mut(&key) else {
            return;
        };
        match capability {
            Capability::Keyboard => {
                objects.data_device = None;
                objects.primary_device = None;
                objects.release_keyboard();
                self.tracker.keyboard_left(&key);
                self.confirmations.forget_seat(key);
                // Without its keyboard the seat has no data device to own a
                // selection on, so its copies go with it.
                drop(self.owned.release_seat(key));
            }
            Capability::Pointer => {
                objects.release_pointer();
            }
            _ => {}
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat) {
        let key = SeatKey::of(&seat);
        // The devices and the keyboard and pointer objects hold protocol
        // resources: release them rather than leaving them to live until
        // disconnect.
        if let Some(mut objects) = self.seats.remove(&key) {
            objects.release_all();
        }
        self.tracker.remove_seat(&key);
        self.confirmations.forget_seat(key);
        drop(self.owned.release_seat(key));
    }
}

impl PointerHandler for GuestState {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        pointer: &WlPointer,
        events: &[PointerEvent],
    ) {
        let Some(seat) = pointer
            .data::<PointerData>()
            .map(|data| SeatKey::from_id(&data.seat().id()))
        else {
            return;
        };
        for event in events {
            if let PointerEventKind::Press { serial, .. }
            | PointerEventKind::Release { serial, .. } = event.kind
            {
                self.tracker.input(&seat, serial);
            }
        }
    }
}

/// The keyboard's user data is the key of the seat it belongs to.
impl Dispatch<WlKeyboard, SeatKey> for GuestState {
    fn event(
        state: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        seat: &SeatKey,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { serial, .. } => {
                state.tracker.keyboard_entered(seat, serial);
            }
            wl_keyboard::Event::Leave { .. } => {
                state.tracker.keyboard_left(seat);
                // A compositor sends no selection to a client without
                // keyboard focus, so a copy in flight can no longer be judged.
                state.confirmations.keyboard_left(*seat);
            }
            wl_keyboard::Event::Key { serial, .. }
            | wl_keyboard::Event::Modifiers { serial, .. } => state.tracker.input(seat, serial),
            _ => {}
        }
    }
}

// The device, offer and drag-and-drop handlers below satisfy the delegates'
// trait bounds: the data devices track selection offers themselves, and the
// guest takes part in no drag and drop. A paste reads the current offer on
// demand through `GuestState::current_offer`, so no handler tracks one.

impl DataDeviceHandler for GuestState {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataDevice,
        _: f64,
        _: f64,
        _: &WlSurface,
    ) {
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}

    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, _: f64, _: f64) {}

    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice) {
        if let Some(data) = device.data::<DataDeviceData>() {
            self.confirmations
                .selection_seen(SeatKey::of(data.seat()), SelectionKind::Clipboard);
        }
    }

    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
}

impl DataSourceHandler for GuestState {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: Option<String>,
    ) {
    }

    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        mime: String,
        pipe: WritePipe,
    ) {
        let content = self
            .owned
            .content_if_current(SelectionKind::Clipboard, |held| held.is_clipboard(source));
        source::serve(
            SelectionKind::Clipboard,
            &mime,
            content,
            pipe,
            &self.send_slots,
        );
    }

    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        // Another client took the selection. Only the source we hold counts:
        // a replaced source's late cancellation must not drop the newer copy.
        let dropped = self
            .owned
            .cancel(SelectionKind::Clipboard, |held| held.is_clipboard(source));
        if dropped.is_some() {
            tracing::debug!("guest clipboard selection was taken by another client");
        }
    }

    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}

    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}

    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}
}

impl DataOfferHandler for GuestState {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }

    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }
}

impl PrimarySelectionDeviceHandler for GuestState {
    fn selection(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &ZwpPrimarySelectionDeviceV1,
    ) {
        // The toolkit also calls this when the selection was cleared (no
        // offer). That still shows the device receives selection events, but
        // only an announced selection is an answer to a copy, as for the
        // clipboard handler.
        if let Some(data) = device.data::<PrimarySelectionDeviceData>() {
            let seat = SeatKey::of(data.seat());
            if data.selection_offer().is_some() {
                self.confirmations
                    .selection_seen(seat, SelectionKind::Primary);
            } else {
                self.confirmations
                    .selection_heard(seat, SelectionKind::Primary);
            }
        }
    }
}

impl PrimarySelectionSourceHandler for GuestState {
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &ZwpPrimarySelectionSourceV1,
        mime: String,
        pipe: WritePipe,
    ) {
        let content = self
            .owned
            .content_if_current(SelectionKind::Primary, |held| held.is_primary(source));
        source::serve(
            SelectionKind::Primary,
            &mime,
            content,
            pipe,
            &self.send_slots,
        );
    }

    fn cancelled(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &ZwpPrimarySelectionSourceV1,
    ) {
        let dropped = self
            .owned
            .cancel(SelectionKind::Primary, |held| held.is_primary(source));
        if dropped.is_some() {
            tracing::debug!("guest primary selection was taken by another client");
        }
    }
}

/// A sync issued around a copy completed. The barrier opens the window in
/// which a `selection` event counts as the compositor's answer. The confirming
/// sync closes it: a copy the compositor dropped without a word has had no
/// `selection` event by then, and is released, because it must not keep
/// answering pastes for a selection it does not own.
impl Dispatch<WlCallback, CopySync> for GuestState {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        sync: &CopySync,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let wl_callback::Event::Done { .. } = event else {
            return;
        };
        match sync.phase {
            CopySyncPhase::Barrier => {
                state
                    .confirmations
                    .barrier_done(sync.seat, sync.kind, sync.generation);
            }
            CopySyncPhase::Confirm => {
                let verdict = state
                    .confirmations
                    .sync_done(sync.seat, sync.kind, sync.generation);
                if verdict == Verdict::Rejected
                    && state.owned.release(sync.seat, sync.kind).is_some()
                {
                    tracing::info!(
                        kind = ?sync.kind,
                        "the compositor did not accept the copy; the local copy was released"
                    );
                }
            }
        }
    }
}

impl ProvidesRegistryState for GuestState {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }

    registry_handlers![SeatState];
}

delegate_registry!(GuestState);
delegate_seat!(GuestState);
delegate_pointer!(GuestState);
delegate_data_device!(GuestState);
delegate_primary_selection!(GuestState);
