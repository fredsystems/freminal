//! The consent prompt: one modal overlay, one queue, for every question the
//! GUI must put to the user before acting.
//!
//! A window owns one [`ConsentQueue`]. Requests are appended first-in
//! first-out and exactly one, the head, is on screen at a time; the rest wait.
//! [`ConsentQueue::show`] renders the head every frame and, when the user
//! resolves it, pops it and hands the resolved request back in a
//! [`ConsentOutcome`] so the caller applies it.
//!
//! The shell here owns everything the prompts share: the centred window, the
//! Cancel-then-confirm button row (with optional extra buttons that change the
//! prompt without resolving it), an optional footer under it, and the keys.
//! `Escape` always cancels; the confirm chord is each request's own
//! ([`ConfirmChord`]). A button click wins over a key pressed in the same
//! frame. A chord's modifiers are those attached to its own key event, not the
//! modifier state at the end of the frame.
//!
//! A prompt cannot be answered on the frame it first appears as the head,
//! whether it arrived, a resolution revealed it, or a close prompt left in front
//! of it: the keys and clicks of that frame were meant for what was there
//! before. It is drawn, the next frame is requested, and it answers from then
//! on. A protocol prompt waits longer still (see `arming`).
//!
//! Like every modal on the terminal surface the queue must be registered in
//! `ui_overlay_open` (see `app_impl.rs`) so Escape, Enter and clicks do not
//! leak to the terminal, and its shown prompt in the chrome damage
//! `DismissiblePresence` so a prompt appearing or vanishing repaints the
//! chrome.

mod arming;
mod broadcast;
mod claim;
mod close;
#[cfg(test)]
mod look_tests;
mod outcome;
mod paste;
mod protocol;
mod wire;

use crate::gui::window_overlay::window_layer;
use std::collections::VecDeque;

use freminal_common::buffer_states::consent::{ConsentId, ConsentNotAsked};

use crate::gui::close_guard::CloseScope;
use crate::gui::panes::PaneId;
use crate::gui::restored_session::LayoutSource;

pub(in crate::gui) use broadcast::BroadcastPrompt;
pub(in crate::gui) use close::ClosePrompt;
pub(in crate::gui) use paste::PastePrompt;
pub(in crate::gui) use protocol::{
    ConsentArrival, ConsentOrigin, PromptNames, ProtocolPrompt, ReplyPath,
};

use arming::{Arming, ArmingClock, KeysHeld};
pub(in crate::gui) use wire::ConsentWireEvent;

/// Most protocol prompts one pane may have queued, the shown one included.
/// More are refused unqueued, as not asked
/// ([`ConsentNotAsked::PromptQueueFull`]): the queue is the user's attention, and a program
/// that asks again and again must not be able to bury every other prompt.
pub(in crate::gui) const MAX_QUEUED_CONSENT_PER_PANE: usize = 8;

/// Identity of one queued prompt.
///
/// Allocated by the queue from a counter that only goes up, so an id is never
/// reused within a window: a prompt that replaces another has a different id,
/// which is what lets the chrome damage logic see the swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) struct ConsentPromptId(u64);

#[cfg(test)]
impl ConsentPromptId {
    /// An id with an explicit value, for tests of code that compares ids.
    pub(in crate::gui) const fn for_test(value: u64) -> Self {
        Self(value)
    }
}

/// What a prompt asks. Each variant supplies its own body, labels and key
/// policy through the methods below.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::gui) enum ConsentRequest {
    /// Confirm enabling broadcast input on a tab.
    Broadcast(BroadcastPrompt),
    /// Confirm a close, or a layout load, that would end a running command,
    /// or a close that would discard unsaved settings.
    Close(ClosePrompt),
    /// Confirm pasting a payload the paste guard flagged.
    Paste(PastePrompt),
    /// Ask permission for a protocol action a program in a pane requested.
    /// Unlike the other prompts these queue first in, first out: each is a
    /// separate question from a separate request.
    Protocol(ProtocolPrompt),
}

/// Which slot a request occupies. A request kind with one slot replaces the
/// queued request of the same kind instead of queuing a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestKind {
    /// A [`ConsentRequest::Broadcast`].
    Broadcast,
    /// A [`ConsentRequest::Close`].
    Close,
    /// A [`ConsentRequest::Paste`].
    Paste,
    /// A [`ConsentRequest::Protocol`].
    Protocol,
}

impl ConsentRequest {
    /// The slot this request occupies.
    const fn kind(&self) -> RequestKind {
        match self {
            Self::Broadcast(_) => RequestKind::Broadcast,
            Self::Close(_) => RequestKind::Close,
            Self::Paste(_) => RequestKind::Paste,
            Self::Protocol(_) => RequestKind::Protocol,
        }
    }

    /// The window title.
    const fn title(&self) -> &'static str {
        match self {
            Self::Broadcast(_) => broadcast::TITLE,
            Self::Close(prompt) => prompt.title(),
            Self::Paste(_) => paste::TITLE,
            Self::Protocol(prompt) => prompt.title(),
        }
    }

    /// The widest the prompt body may grow.
    const fn max_width(&self) -> f32 {
        match self {
            Self::Broadcast(_) => broadcast::MAX_WIDTH,
            Self::Close(_) => close::MAX_WIDTH,
            Self::Paste(_) => paste::MAX_WIDTH,
            Self::Protocol(_) => protocol::MAX_WIDTH,
        }
    }

    /// The label of the confirm button.
    const fn confirm_label(&self) -> &'static str {
        match self {
            Self::Broadcast(_) => broadcast::CONFIRM_LABEL,
            Self::Close(prompt) => prompt.confirm_label(),
            Self::Paste(_) => paste::CONFIRM_LABEL,
            Self::Protocol(_) => protocol::CONFIRM_LABEL,
        }
    }

    /// The key chord that confirms, besides clicking the button.
    const fn confirm_chord(&self) -> ConfirmChord {
        match self {
            Self::Broadcast(_) => ConfirmChord::Enter,
            Self::Close(_) | Self::Protocol(_) => ConfirmChord::CtrlEnter,
            Self::Paste(_) => ConfirmChord::CommandEnter,
        }
    }

    /// The vertical gap between the body and the button row.
    const fn button_gap(&self) -> f32 {
        match self {
            Self::Broadcast(_) | Self::Close(_) | Self::Protocol(_) => 12.0,
            Self::Paste(_) => 8.0,
        }
    }

    /// Draw the prompt's body above the button row.
    fn body(&mut self, ui: &mut egui::Ui) {
        match self {
            Self::Broadcast(prompt) => prompt.body(ui),
            Self::Close(prompt) => prompt.body(ui),
            Self::Paste(prompt) => prompt.body(ui),
            Self::Protocol(prompt) => prompt.body(ui),
        }
    }

    /// Whether the auto-repeat of a held `Escape` counts as a press.
    ///
    /// Decided apart from [`Self::enter_repeat`]: cancelling costs nothing,
    /// and a user with a stuck key must be able to get out. A protocol prompt
    /// still ignores it, so that one held key does not answer a run of
    /// prompts.
    const fn escape_repeat(&self) -> KeyRepeat {
        match self {
            Self::Broadcast(_) | Self::Close(_) | Self::Paste(_) => KeyRepeat::Counted,
            Self::Protocol(_) => KeyRepeat::Ignored,
        }
    }

    /// Whether the auto-repeat of a held `Enter`, the confirming key, counts
    /// as a press.
    ///
    /// Confirming cannot be taken back. The broadcast prompt confirms on a
    /// bare `Enter`, so the press that opened it, held a moment too long,
    /// must not also answer it. A protocol prompt ignores the repeat too, so
    /// that one held key does not answer a run of prompts.
    const fn enter_repeat(&self) -> KeyRepeat {
        match self {
            Self::Close(_) | Self::Paste(_) => KeyRepeat::Counted,
            Self::Broadcast(_) | Self::Protocol(_) => KeyRepeat::Ignored,
        }
    }

    /// The label of the cancel button.
    const fn cancel_label(&self) -> &'static str {
        match self {
            Self::Broadcast(_) | Self::Close(_) | Self::Paste(_) => "Cancel",
            Self::Protocol(_) => protocol::CANCEL_LABEL,
        }
    }

    /// The hover text of the cancel button, when the prompt has one.
    const fn cancel_hover(&self) -> Option<&'static str> {
        match self {
            Self::Broadcast(_) | Self::Close(_) | Self::Paste(_) => None,
            Self::Protocol(prompt) => prompt.cancel_hover(),
        }
    }

    /// Draw the prompt's own buttons after the confirm button. They either
    /// change the prompt's state and leave it open (`None`) or resolve it with
    /// a decision of their own.
    fn extra_buttons(&mut self, ui: &mut egui::Ui, arming: Arming) -> Option<Decision> {
        match self {
            Self::Broadcast(_) | Self::Close(_) => None,
            Self::Paste(prompt) => {
                prompt.extra_button(ui);
                None
            }
            Self::Protocol(prompt) => prompt.session_button(ui, arming),
        }
    }

    /// Draw the prompt's footer below the button row, if it has one.
    fn footer(&self, ui: &mut egui::Ui) {
        match self {
            Self::Broadcast(_) | Self::Paste(_) => {}
            Self::Close(prompt) => prompt.footer(ui),
            Self::Protocol(_) => ProtocolPrompt::footer(ui),
        }
    }
}

/// The keyboard chord that confirms a prompt. `Escape` cancels for every
/// request, so only the confirming side varies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfirmChord {
    /// Plain `Enter`, with no modifier check.
    Enter,
    /// `Enter` with `Ctrl` held.
    CtrlEnter,
    /// `Enter` with the platform's command modifier held (`Cmd` on macOS,
    /// `Ctrl` elsewhere).
    CommandEnter,
}

impl ConfirmChord {
    /// Whether this chord was pressed this frame.
    fn state(self, ctx: &egui::Context, repeat: KeyRepeat) -> KeyPress {
        match self {
            Self::Enter => key_state(ctx, egui::Key::Enter, repeat),
            Self::CtrlEnter => modified_enter(ctx, |m| m.ctrl, repeat),
            Self::CommandEnter => modified_enter(ctx, |m| m.command, repeat),
        }
    }
}

/// Whether a key (or chord) was pressed this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyPress {
    /// It was pressed this frame.
    Pressed,
    /// It was not.
    Absent,
}

/// Whether the auto-repeat of a held key counts as a press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyRepeat {
    /// A repeat is a press, as for any key held in a dialog.
    Counted,
    /// Only the first event of a held key is a press, so one held key answers
    /// one prompt.
    Ignored,
}

/// Read whether a press event of `key` arrived this frame whose own modifiers
/// `held` accepts.
///
/// The modifiers are the ones attached to the key event, not the modifier
/// state at the end of the frame: `Enter` pressed bare and `Ctrl` pressed
/// afterwards in the same frame is a bare `Enter`.
fn key_event(
    ctx: &egui::Context,
    key: egui::Key,
    repeat: KeyRepeat,
    held: impl Fn(egui::Modifiers) -> bool,
) -> KeyPress {
    let pressed = ctx.input(|i| {
        i.events.iter().any(|event| match event {
            egui::Event::Key {
                key: k,
                pressed: true,
                repeat: is_repeat,
                modifiers,
                ..
            } => {
                *k == key
                    && held(*modifiers)
                    && match repeat {
                        KeyRepeat::Counted => true,
                        KeyRepeat::Ignored => !*is_repeat,
                    }
            }
            _ => false,
        })
    });
    if pressed {
        KeyPress::Pressed
    } else {
        KeyPress::Absent
    }
}

/// Read whether `key` was pressed this frame, with any modifiers.
fn key_state(ctx: &egui::Context, key: egui::Key, repeat: KeyRepeat) -> KeyPress {
    key_event(ctx, key, repeat, |_| true)
}

/// Read whether `Enter` was pressed this frame with the modifiers `held`
/// accepts.
fn modified_enter(
    ctx: &egui::Context,
    held: impl Fn(egui::Modifiers) -> bool,
    repeat: KeyRepeat,
) -> KeyPress {
    key_event(ctx, egui::Key::Enter, repeat, held)
}

/// Whether `Enter` or `Escape` was already down before this frame: down now,
/// and not pressed fresh this frame.
fn held_over_keys(ctx: &egui::Context) -> KeysHeld {
    let held = [egui::Key::Enter, egui::Key::Escape]
        .into_iter()
        .any(|key| {
            ctx.input(|i| i.key_down(key))
                && key_state(ctx, key, KeyRepeat::Ignored) == KeyPress::Absent
        });
    if held {
        KeysHeld::Held
    } else {
        KeysHeld::Released
    }
}

/// How the user answered a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    /// The user agreed.
    Confirm,
    /// The user agreed, and asked that the same kind of request be allowed for
    /// the rest of the session. Only a prompt that offers it can produce it.
    ConfirmForSession,
    /// The user declined.
    Cancel,
}

/// Turn this frame's inputs into a decision, if there is one.
///
/// A button click wins over any key; then `Escape` cancels; then the confirm
/// chord confirms.
const fn resolve(
    button: Option<Decision>,
    escape: KeyPress,
    confirm_chord: KeyPress,
) -> Option<Decision> {
    if let Some(decision) = button {
        return Some(decision);
    }
    match (escape, confirm_chord) {
        (KeyPress::Pressed, _) => Some(Decision::Cancel),
        (KeyPress::Absent, KeyPress::Pressed) => Some(Decision::Confirm),
        (KeyPress::Absent, KeyPress::Absent) => None,
    }
}

/// The result of showing the queue for one frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::gui) enum ConsentOutcome {
    /// Nothing is queued, or the shown prompt awaits a decision.
    Idle,
    /// The user agreed to the carried request, which has left the queue.
    Confirmed(ConsentRequest),
    /// The user agreed and chose "allow for this session"; the carried request
    /// has left the queue.
    ConfirmedForSession(ConsentRequest),
    /// The user declined the carried request, which has left the queue.
    Cancelled(ConsentRequest),
}

/// A queued request with its identity.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ConsentEntry {
    id: ConsentPromptId,
    request: ConsentRequest,
}

impl ConsentEntry {
    /// Whether this asks about closing a window that would lose unsaved
    /// settings.
    const fn is_unsaved_settings_close(&self) -> bool {
        matches!(
            &self.request,
            ConsentRequest::Close(ClosePrompt {
                scope: CloseScope::WindowUnsavedSettings,
                ..
            })
        )
    }
}

/// A window's consent prompts, shown one at a time in the order they arrived.
#[derive(Debug, Default)]
pub(in crate::gui) struct ConsentQueue {
    entries: VecDeque<ConsentEntry>,
    /// When the shown protocol prompt first appeared.
    arming: ArmingClock,
    /// The prompt drawn as the head on the last frame. A head that differs
    /// from it is on screen for the first time and cannot be answered yet.
    drawn_head: Option<ConsentPromptId>,
    /// The head that is owed one more frame before it can be answered,
    /// because something else was in the foreground when it first appeared.
    owed_a_frame: Option<ConsentPromptId>,
    /// The layer the last head was drawn in. It is still counted as on screen
    /// for the frame after that prompt leaves, and is not something else.
    drawn_layer: Option<egui::LayerId>,
    /// The raw value of the next [`ConsentPromptId`].
    next_id: u64,
}

impl ConsentQueue {
    /// Whether any prompt is queued (and so the head is on screen).
    pub(in crate::gui) fn is_open(&self) -> bool {
        !self.entries.is_empty()
    }

    /// The id of the prompt on screen, if any.
    pub(in crate::gui) fn shown_id(&self) -> Option<ConsentPromptId> {
        self.entries.front().map(|entry| entry.id)
    }

    /// Ask for confirmation before enabling broadcast input.
    ///
    /// The broadcast prompt has one slot: opening it while one is already
    /// queued replaces that request where it stands, under a new id.
    pub(in crate::gui) fn open_broadcast(&mut self, prompt: BroadcastPrompt) {
        self.open_in_slot(ConsentRequest::Broadcast(prompt));
    }

    /// Ask for confirmation before closing a pane, tab or window, or loading a
    /// layout over a window's tabs.
    ///
    /// A close is urgent and cannot wait behind a question about something
    /// else, so the close prompt jumps the queue: it goes to the head under a
    /// new id and is shown at once. A close prompt already queued is dropped
    /// (there is one slot), and every other prompt keeps its place, id and
    /// state, so the one it displaces, a half-edited paste for example, is
    /// still as the user left it when the close prompt is resolved.
    pub(in crate::gui) fn open_close(&mut self, prompt: ClosePrompt) {
        self.entries
            .retain(|entry| entry.request.kind() != RequestKind::Close);
        let id = self.allocate_id();
        self.entries.push_front(ConsentEntry {
            id,
            request: ConsentRequest::Close(prompt),
        });
    }

    /// Whether a question about closing the whole window waits for an answer.
    pub(in crate::gui) fn has_window_close(&self) -> bool {
        self.entries.iter().any(|entry| match &entry.request {
            ConsentRequest::Close(prompt) => prompt.scope.closes_window(),
            ConsentRequest::Broadcast(_)
            | ConsentRequest::Paste(_)
            | ConsentRequest::Protocol(_) => false,
        })
    }

    /// Whether a question waits that holds a layout read from the session file.
    pub(in crate::gui) fn holds_session_layout(&self) -> bool {
        self.entries.iter().any(|entry| match &entry.request {
            ConsentRequest::Close(ClosePrompt {
                scope: CloseScope::LoadLayout(request),
                ..
            }) => request.layout.source == LayoutSource::LastSession,
            ConsentRequest::Close(_)
            | ConsentRequest::Broadcast(_)
            | ConsentRequest::Paste(_)
            | ConsentRequest::Protocol(_) => false,
        })
    }

    /// Drop the question about closing a window that would lose unsaved
    /// settings, unanswered.
    pub(in crate::gui) fn withdraw_unsaved_settings_close(&mut self) {
        self.entries
            .retain(|entry| !entry.is_unsaved_settings_close());
    }

    /// Take the panes `runs` rejects off the list of the close prompt, and drop
    /// the prompt, unanswered, when none is left to ask about.
    ///
    /// A list that got shorter is a different question, so it gets a new id.
    /// The question about unsaved settings lists no panes and stays.
    pub(in crate::gui) fn retain_running_in_close(&mut self, runs: impl Fn(PaneId) -> bool) {
        let new_id = self.allocate_id();
        self.entries.retain_mut(|entry| {
            if entry.is_unsaved_settings_close() {
                return true;
            }
            let ConsentRequest::Close(prompt) = &mut entry.request else {
                return true;
            };
            let listed = prompt.running.len();
            prompt.running.retain(|info| runs(info.pane_id));
            if prompt.running.len() != listed {
                entry.id = new_id;
            }
            !prompt.running.is_empty()
        });
    }

    /// Ask for confirmation before pasting a flagged payload.
    ///
    /// The paste prompt has one slot, like the others. A `Safe` analysis never
    /// opens it.
    pub(in crate::gui) fn open_paste(&mut self, prompt: Option<PastePrompt>) {
        if let Some(prompt) = prompt {
            self.open_in_slot(ConsentRequest::Paste(prompt));
        }
    }

    /// Whether a paste prompt is queued. Pastes wait while one is; other
    /// prompts do not hold them back.
    pub(in crate::gui) fn has_paste(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.request.kind() == RequestKind::Paste)
    }

    /// Queue a protocol request behind every prompt already waiting. Several
    /// may be queued, from different panes or the same one.
    ///
    /// A pane may have at most [`MAX_QUEUED_CONSENT_PER_PANE`] prompts queued
    /// (the shown one included). A request over that is refused at once as not
    /// asked ([`ConsentNotAsked::PromptQueueFull`]), on its own reply path, and
    /// never queued, so a program cannot grow the queue without bound.
    pub(in crate::gui) fn open_protocol(&mut self, prompt: ProtocolPrompt) {
        if self.protocol_prompts_of(prompt.pane()) >= MAX_QUEUED_CONSENT_PER_PANE {
            tracing::debug!("consent request over the per-pane queue cap; refusing");
            prompt.refuse(ConsentNotAsked::PromptQueueFull);
            return;
        }
        self.append(ConsentRequest::Protocol(prompt));
    }

    /// How many protocol prompts `pane` has queued.
    fn protocol_prompts_of(&self, pane: PaneId) -> usize {
        self.entries
            .iter()
            .filter(|entry| match &entry.request {
                ConsentRequest::Protocol(prompt) => prompt.pane() == pane,
                ConsentRequest::Broadcast(_)
                | ConsentRequest::Close(_)
                | ConsentRequest::Paste(_) => false,
            })
            .count()
    }

    /// Remove the protocol prompt request `id` of `pane` asked, queued or
    /// shown, without answering it. Nothing happens when there is none.
    pub(in crate::gui) fn withdraw_protocol(&mut self, pane: PaneId, id: ConsentId) {
        self.entries.retain(|entry| match &entry.request {
            ConsentRequest::Protocol(prompt) => !prompt.is_for(pane, id),
            ConsentRequest::Broadcast(_) | ConsentRequest::Close(_) | ConsentRequest::Paste(_) => {
                true
            }
        });
    }

    /// Bring the shown protocol prompt's tab and pane names up to date, from
    /// `resolve`, which finds where a pane is now. The tabs and panes move,
    /// close and retitle while a prompt waits, so the names are read when the
    /// prompt is drawn, never kept from when it arrived.
    ///
    /// A prompt whose pane no tab holds any more is dropped unanswered, like
    /// one whose pane has closed, and the next prompt is refreshed in its
    /// place.
    pub(in crate::gui) fn refresh_protocol_names(
        &mut self,
        resolve: impl Fn(PaneId) -> Option<PromptNames>,
    ) {
        while let Some(entry) = self.entries.front_mut() {
            let ConsentRequest::Protocol(prompt) = &mut entry.request else {
                return;
            };
            match resolve(prompt.pane()) {
                Some(names) => {
                    prompt.set_names(names);
                    return;
                }
                None => {
                    self.entries.pop_front();
                }
            }
        }
    }

    /// Drop every protocol prompt whose pane has closed, answering none: the
    /// emulator that asked is gone with its pane.
    pub(in crate::gui) fn drop_closed_pane_prompts(&mut self) {
        self.entries.retain(|entry| match &entry.request {
            ConsentRequest::Protocol(prompt) => prompt.pane_is_alive(),
            ConsentRequest::Broadcast(_) | ConsentRequest::Close(_) | ConsentRequest::Paste(_) => {
                true
            }
        });
    }

    /// Remove the close prompt and return its request, but only while it is
    /// the one on screen and has been drawn. `None` otherwise: a close prompt
    /// that is not shown is never answered by a key.
    pub(in crate::gui) fn take_shown_close(&mut self) -> Option<ConsentRequest> {
        let drawn = self.drawn_head.filter(|&id| self.owed_a_frame != Some(id));
        let shown_is_close = self.entries.front().is_some_and(|entry| {
            entry.request.kind() == RequestKind::Close && drawn == Some(entry.id)
        });
        if !shown_is_close {
            return None;
        }
        self.entries.pop_front().map(|entry| entry.request)
    }

    /// Queue `request`, or replace the queued request of the same kind where
    /// it stands, under a new id.
    fn open_in_slot(&mut self, request: ConsentRequest) {
        let kind = request.kind();
        if self
            .entries
            .iter()
            .any(|entry| entry.request.kind() == kind)
        {
            let id = self.allocate_id();
            if let Some(entry) = self
                .entries
                .iter_mut()
                .find(|entry| entry.request.kind() == kind)
            {
                *entry = ConsentEntry { id, request };
            }
        } else {
            self.append(request);
        }
    }

    /// Queue `request` behind every prompt already waiting.
    fn append(&mut self, request: ConsentRequest) -> ConsentPromptId {
        let id = self.allocate_id();
        self.entries.push_back(ConsentEntry { id, request });
        id
    }

    /// Hand out the next id.
    const fn allocate_id(&mut self) -> ConsentPromptId {
        let id = ConsentPromptId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// The egui layer the head prompt is drawn in.
    pub(in crate::gui) fn layer(&self) -> Option<egui::LayerId> {
        self.entries
            .front()
            .map(|head| window_layer(head.request.title()))
    }

    /// Render the head prompt for one frame and return what the user did.
    ///
    /// Only the head is drawn. When the user resolves it, it leaves the queue
    /// before this returns, and the next prompt (if any) is drawn from the
    /// following frame on.
    pub(in crate::gui) fn show(&mut self, ctx: &egui::Context) -> ConsentOutcome {
        let Some(head) = self.entries.front_mut() else {
            return ConsentOutcome::Idle;
        };

        // A prompt that has just become the head, however it got there, is
        // shown but not answerable until it has been on screen for a frame: the
        // keys and clicks of this frame were meant for whatever came before.
        //
        // With something else in the foreground, one frame is not enough.
        // egui measures a window it has not shown before in a pass that paints
        // nothing, and a window it has shown before stays below what was
        // pressed as it arrived, so the first frame may show the other thing
        // on top.
        let layer = window_layer(head.request.title());
        let first_draw = if self.drawn_head == Some(head.id) {
            self.owed_a_frame.take() == Some(head.id)
        } else {
            let before = self.drawn_layer;
            let company = ctx.memory(|memory| {
                memory.areas().visible_layer_ids().iter().any(|&other| {
                    other.order == layer.order && other != layer && Some(other) != before
                })
            });
            self.owed_a_frame = company.then_some(head.id);
            true
        };
        self.drawn_head = Some(head.id);
        self.drawn_layer = Some(layer);

        let escape = key_state(ctx, egui::Key::Escape, head.request.escape_repeat());
        let mut confirm_chord = head
            .request
            .confirm_chord()
            .state(ctx, head.request.enter_repeat());
        // Only a protocol prompt waits to be armed; the guards answer at once.
        let arming = match head.request.kind() {
            RequestKind::Protocol => {
                let shown_for = self.arming.shown_for(head.id, ctx.input(|i| i.time));
                let arming = arming::arming(shown_for, held_over_keys(ctx));
                if arming == Arming::Disarmed {
                    // Wake when the delay ends so the buttons enable without
                    // input. A held key wakes the frame when it is released.
                    let wait = arming::delay_remaining(shown_for);
                    if wait > 0.0 {
                        ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
                    }
                }
                arming
            }
            RequestKind::Broadcast | RequestKind::Close | RequestKind::Paste => {
                self.arming.clear();
                Arming::Armed
            }
        };
        if arming == Arming::Disarmed {
            confirm_chord = KeyPress::Absent;
        }

        let mut button = None;
        let title = head.request.title();
        let max_width = head.request.max_width();
        let gap = head.request.button_gap();
        let confirm_label = head.request.confirm_label();
        let cancel_label = head.request.cancel_label();
        egui::Window::new(title)
            .id(layer.id)
            .order(layer.order)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(max_width);
                head.request.body(ui);
                ui.add_space(gap);
                ui.horizontal(|ui| {
                    let mut cancel = ui.button(cancel_label);
                    if let Some(hover) = head.request.cancel_hover() {
                        cancel = cancel.on_hover_text(hover);
                    }
                    if cancel.clicked() {
                        button = Some(Decision::Cancel);
                    }
                    let confirm = egui::Button::new(confirm_label);
                    if ui.add_enabled(arming == Arming::Armed, confirm).clicked() {
                        button = Some(Decision::Confirm);
                    }
                    if let Some(decision) = head.request.extra_buttons(ui, arming) {
                        button = Some(decision);
                    }
                });
                head.request.footer(ui);
            });

        if first_draw {
            ctx.request_repaint();
            return ConsentOutcome::Idle;
        }
        let Some(decision) = resolve(button, escape, confirm_chord) else {
            return ConsentOutcome::Idle;
        };
        let Some(entry) = self.entries.pop_front() else {
            return ConsentOutcome::Idle;
        };
        match decision {
            Decision::Confirm => ConsentOutcome::Confirmed(entry.request),
            Decision::ConfirmForSession => ConsentOutcome::ConfirmedForSession(entry.request),
            Decision::Cancel => ConsentOutcome::Cancelled(entry.request),
        }
    }
}

/// Run one headless frame of `queue` with `events` as input.
#[cfg(test)]
pub(in crate::gui) fn headless_frame(
    queue: &mut ConsentQueue,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> ConsentOutcome {
    headless_frame_at(queue, ctx, events, None)
}

/// Run one headless frame at `time` seconds (the frame's own clock when
/// `None`), with `events` as input.
#[cfg(test)]
pub(in crate::gui) fn headless_frame_at(
    queue: &mut ConsentQueue,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    time: Option<f64>,
) -> ConsentOutcome {
    let raw = egui::RawInput {
        events,
        time,
        ..egui::RawInput::default()
    };
    let mut outcome = ConsentOutcome::Idle;
    let mut full_output = ctx.run_ui(raw, |ui| {
        outcome = queue.show(ui.ctx());
    });
    // No painter here: defuse the `TexturesDelta` drop-bomb.
    full_output.textures_delta.clear();
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::close_guard::RunningCommandInfo;
    use crate::gui::layout_ops::RequestedLayout;
    use crate::gui::panes::PaneIdGenerator;
    use crate::gui::tabs::TabId;
    use crate::gui::test_support::tap;
    use freminal_common::buffer_states::consent::ConsentAnswer;

    fn prompt(tab: u64) -> BroadcastPrompt {
        BroadcastPrompt {
            tab_id: TabId::offset(tab),
            pane_count: 2,
        }
    }

    fn request(tab: u64) -> ConsentRequest {
        ConsentRequest::Broadcast(prompt(tab))
    }

    /// One frame with `events`, after a frame without any: a prompt cannot be
    /// answered on the frame it first appears, so this puts the head on screen
    /// first. Tests of that rule call `headless_frame` directly.
    fn frame(
        queue: &mut ConsentQueue,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> ConsentOutcome {
        assert_eq!(
            headless_frame(queue, ctx, Vec::new()),
            ConsentOutcome::Idle,
            "an unanswered frame"
        );
        headless_frame(queue, ctx, events)
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn new_queue_is_closed() {
        let queue = ConsentQueue::default();
        assert!(!queue.is_open());
        assert_eq!(queue.shown_id(), None);
    }

    #[test]
    fn opening_a_prompt_opens_the_queue() {
        let mut queue = ConsentQueue::default();
        queue.open_broadcast(prompt(3));
        assert!(queue.is_open());
        assert!(queue.shown_id().is_some());
    }

    #[test]
    fn requests_are_shown_in_the_order_they_arrived() {
        let mut queue = ConsentQueue::default();
        let first = queue.append(request(1));
        let second = queue.append(request(2));
        assert_eq!(queue.shown_id(), Some(first));

        let ctx = egui::Context::default();
        let outcome = frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]);

        assert_eq!(outcome, ConsentOutcome::Cancelled(request(1)));
        assert_eq!(queue.shown_id(), Some(second), "the next request is shown");
    }

    #[test]
    fn only_the_head_is_resolved_by_a_frame() {
        let mut queue = ConsentQueue::default();
        queue.append(request(1));
        queue.append(request(2));

        let ctx = egui::Context::default();
        let outcome = frame(&mut queue, &ctx, vec![key(egui::Key::Enter)]);

        assert_eq!(outcome, ConsentOutcome::Confirmed(request(1)));
        assert_eq!(queue.entries.len(), 1, "one key resolves one prompt");
    }

    #[test]
    fn a_frame_without_input_leaves_the_head_waiting() {
        let mut queue = ConsentQueue::default();
        let id = queue.append(request(1));

        let ctx = egui::Context::default();
        assert_eq!(frame(&mut queue, &ctx, Vec::new()), ConsentOutcome::Idle);
        assert_eq!(queue.shown_id(), Some(id));
    }

    #[test]
    fn an_empty_queue_shows_idle() {
        let mut queue = ConsentQueue::default();
        let ctx = egui::Context::default();
        assert_eq!(
            frame(&mut queue, &ctx, vec![key(egui::Key::Enter)]),
            ConsentOutcome::Idle
        );
    }

    #[test]
    fn ids_are_never_reused() {
        let mut queue = ConsentQueue::default();
        let first = queue.append(request(1));
        let ctx = egui::Context::default();
        frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]);
        let second = queue.append(request(1));
        assert_ne!(
            first, second,
            "a resolved prompt's id is not handed out again"
        );
    }

    #[test]
    fn reopening_broadcast_replaces_it_in_place_under_a_new_id() {
        let mut queue = ConsentQueue::default();
        queue.open_broadcast(prompt(1));
        let before = queue.shown_id();

        queue.open_broadcast(prompt(2));

        assert_eq!(
            queue.entries.len(),
            1,
            "the slot is replaced, not appended to"
        );
        assert_ne!(
            queue.shown_id(),
            before,
            "a replacement is a different prompt"
        );
        assert_eq!(
            queue.entries.front().map(|entry| entry.request.clone()),
            Some(request(2))
        );
    }

    #[test]
    fn replacing_broadcast_keeps_its_position_in_the_queue() {
        let mut queue = ConsentQueue::default();
        queue.append(request(1));
        let id = queue.allocate_id();
        queue.entries.push_back(ConsentEntry {
            id,
            request: request(2),
        });
        // Both entries are broadcast prompts; the first match is replaced.
        queue.open_broadcast(prompt(9));
        let tabs: Vec<_> = queue
            .entries
            .iter()
            .map(|entry| entry.request.clone())
            .collect();
        assert_eq!(tabs, vec![request(9), request(2)]);
    }

    #[test]
    fn a_button_wins_over_escape_and_the_chord() {
        for button in [Decision::Confirm, Decision::Cancel] {
            assert_eq!(
                resolve(Some(button), KeyPress::Pressed, KeyPress::Pressed),
                Some(button)
            );
            assert_eq!(
                resolve(Some(button), KeyPress::Absent, KeyPress::Absent),
                Some(button)
            );
        }
    }

    #[test]
    fn escape_is_checked_before_the_chord() {
        assert_eq!(
            resolve(None, KeyPress::Pressed, KeyPress::Pressed),
            Some(Decision::Cancel)
        );
        assert_eq!(
            resolve(None, KeyPress::Pressed, KeyPress::Absent),
            Some(Decision::Cancel)
        );
    }

    #[test]
    fn the_chord_confirms_when_escape_is_absent() {
        assert_eq!(
            resolve(None, KeyPress::Absent, KeyPress::Pressed),
            Some(Decision::Confirm)
        );
    }

    #[test]
    fn no_input_resolves_nothing() {
        assert_eq!(resolve(None, KeyPress::Absent, KeyPress::Absent), None);
    }

    #[test]
    fn enter_confirms_a_broadcast_prompt_carrying_its_tab() {
        let mut queue = ConsentQueue::default();
        queue.open_broadcast(prompt(5));

        let ctx = egui::Context::default();
        let outcome = frame(&mut queue, &ctx, vec![key(egui::Key::Enter)]);

        assert_eq!(outcome, ConsentOutcome::Confirmed(request(5)));
        assert!(!queue.is_open());
    }

    #[test]
    fn escape_cancels_a_broadcast_prompt_carrying_its_tab() {
        let mut queue = ConsentQueue::default();
        queue.open_broadcast(prompt(5));

        let ctx = egui::Context::default();
        let outcome = frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]);

        assert_eq!(outcome, ConsentOutcome::Cancelled(request(5)));
        assert!(!queue.is_open());
    }

    fn close_prompt(scope: CloseScope) -> ClosePrompt {
        ClosePrompt {
            scope,
            running: Vec::new(),
        }
    }

    fn ctrl_enter() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        }
    }

    #[test]
    fn ctrl_enter_confirms_a_close_prompt() {
        let mut queue = ConsentQueue::default();
        queue.open_close(close_prompt(CloseScope::Window));

        let ctx = egui::Context::default();
        let outcome = frame(
            &mut queue,
            &ctx,
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::CTRL),
                ctrl_enter(),
            ],
        );

        assert_eq!(
            outcome,
            ConsentOutcome::Confirmed(ConsentRequest::Close(close_prompt(CloseScope::Window)))
        );
        assert!(!queue.is_open());
    }

    #[test]
    fn only_a_question_about_the_window_counts_as_a_window_close() {
        for (scope, expected) in [
            (CloseScope::Window, true),
            (CloseScope::WindowUnsavedSettings, true),
            (CloseScope::Pane(PaneId::first()), false),
            (CloseScope::Tab(TabId::first()), false),
            (
                CloseScope::LoadLayout(RequestedLayout::for_test("Dev")),
                false,
            ),
        ] {
            let mut queue = ConsentQueue::default();
            assert!(!queue.has_window_close(), "nothing is asked yet");
            queue.open_broadcast(prompt(1));
            queue.open_close(close_prompt(scope.clone()));
            assert_eq!(queue.has_window_close(), expected, "{scope:?}");
        }
    }

    /// A close prompt of `scope` that lists the panes `ids`.
    fn listing(scope: CloseScope, ids: &[PaneId]) -> ClosePrompt {
        ClosePrompt {
            scope,
            running: ids
                .iter()
                .map(|&pane_id| RunningCommandInfo {
                    pane_id,
                    tab_id: TabId::first(),
                    tab_name: String::new(),
                    command: String::new(),
                    elapsed: None,
                })
                .collect(),
        }
    }

    #[test]
    fn a_close_prompt_loses_the_panes_that_ended_and_goes_with_the_last() {
        let mut ids = PaneIdGenerator::new(0);
        let (ended, running) = (ids.next_id(), ids.next_id());
        for scope in [CloseScope::Window, CloseScope::Tab(TabId::first())] {
            let mut queue = ConsentQueue::default();
            queue.open_broadcast(prompt(1));
            queue.open_close(listing(scope.clone(), &[ended, running]));
            let asked = queue.shown_id();

            queue.retain_running_in_close(|_| true);
            assert_eq!(queue.shown_id(), asked, "nothing ended");

            queue.retain_running_in_close(|id| id == running);
            assert_ne!(queue.shown_id(), asked, "a different question");
            assert_eq!(
                queue.entries[0].request,
                ConsentRequest::Close(listing(scope, &[running]))
            );

            queue.retain_running_in_close(|_| false);
            assert_eq!(queue.entries.len(), 1, "the other prompt stays");
            assert_eq!(queue.entries[0].request, request(1));
        }
    }

    #[test]
    fn the_unsaved_settings_question_goes_only_when_it_is_withdrawn() {
        let mut queue = ConsentQueue::default();
        queue.open_broadcast(prompt(1));
        queue.open_close(close_prompt(CloseScope::WindowUnsavedSettings));

        queue.retain_running_in_close(|_| false);
        assert!(queue.has_window_close());

        queue.withdraw_unsaved_settings_close();
        assert!(!queue.has_window_close());
        assert_eq!(queue.entries.len(), 1, "the other prompt stays");

        queue.open_close(close_prompt(CloseScope::Window));
        queue.withdraw_unsaved_settings_close();
        assert!(queue.has_window_close(), "only that question");
    }

    #[test]
    fn plain_enter_does_not_confirm_a_close_prompt() {
        let mut queue = ConsentQueue::default();
        queue.open_close(close_prompt(CloseScope::Window));

        let ctx = egui::Context::default();
        let outcome = frame(&mut queue, &ctx, vec![key(egui::Key::Enter)]);

        assert_eq!(outcome, ConsentOutcome::Idle);
        assert!(queue.is_open());
    }

    #[test]
    fn escape_cancels_a_close_prompt() {
        let mut queue = ConsentQueue::default();
        queue.open_close(close_prompt(CloseScope::Tab(TabId::offset(2))));

        let ctx = egui::Context::default();
        let outcome = frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]);

        assert_eq!(
            outcome,
            ConsentOutcome::Cancelled(ConsentRequest::Close(close_prompt(CloseScope::Tab(
                TabId::offset(2)
            ))))
        );
        assert!(!queue.is_open());
    }

    #[test]
    fn reopening_close_leaves_one_close_prompt_at_the_head_under_a_new_id() {
        let mut queue = ConsentQueue::default();
        queue.open_close(close_prompt(CloseScope::Pane(PaneId::first())));
        queue.open_broadcast(prompt(1));
        queue.open_close(close_prompt(CloseScope::Tab(TabId::offset(1))));
        let before = queue.shown_id();

        queue.open_close(close_prompt(CloseScope::Window));

        assert_eq!(queue.entries.len(), 2, "one close prompt and the broadcast");
        assert_ne!(queue.shown_id(), before, "a replacement is a new prompt");
        assert_eq!(
            queue.entries.front().map(|entry| entry.request.clone()),
            Some(ConsentRequest::Close(close_prompt(CloseScope::Window)))
        );
        assert_eq!(
            queue.entries.back().map(|entry| entry.request.clone()),
            Some(request(1))
        );
    }

    #[test]
    fn a_close_prompt_opened_over_a_broadcast_prompt_is_shown_first() {
        let mut queue = ConsentQueue::default();
        queue.open_broadcast(prompt(1));
        let broadcast_id = queue.shown_id();

        queue.open_close(close_prompt(CloseScope::Window));

        assert_ne!(queue.shown_id(), broadcast_id, "the close prompt is shown");
        let ctx = egui::Context::default();
        assert_eq!(
            frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]),
            ConsentOutcome::Cancelled(ConsentRequest::Close(close_prompt(CloseScope::Window)))
        );
        assert_eq!(
            queue.shown_id(),
            broadcast_id,
            "the broadcast prompt follows"
        );
    }

    #[test]
    fn a_displaced_paste_editor_is_intact_when_the_close_prompt_is_resolved() {
        let mut queue = editing_queue("orig", "edited");
        queue.open_close(close_prompt(CloseScope::Window));
        let ctx = egui::Context::default();

        assert_eq!(
            frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]),
            ConsentOutcome::Cancelled(ConsentRequest::Close(close_prompt(CloseScope::Window)))
        );

        let outcome = command_enter_frame(&mut queue, &ctx);
        let ConsentOutcome::Confirmed(ConsentRequest::Paste(prompt)) = outcome else {
            panic!("expected the paste prompt to confirm, got {outcome:?}");
        };
        assert_eq!(prompt.confirmed_payload(), "edited");
    }

    #[test]
    fn a_shown_close_prompt_is_taken() {
        let mut queue = ConsentQueue::default();
        queue.open_broadcast(prompt(1));
        queue.open_close(close_prompt(CloseScope::Pane(PaneId::first())));
        // Taken only once drawn: a prompt not yet on screen is not answered.
        assert_eq!(queue.take_shown_close(), None);
        headless_frame(&mut queue, &egui::Context::default(), Vec::new());

        assert_eq!(
            queue.take_shown_close(),
            Some(ConsentRequest::Close(close_prompt(CloseScope::Pane(
                PaneId::first()
            ))))
        );
        assert_eq!(queue.entries.len(), 1);
        assert_eq!(queue.take_shown_close(), None);
    }

    #[test]
    fn a_close_prompt_that_is_not_shown_is_not_taken() {
        let mut queue = ConsentQueue::default();
        queue.open_broadcast(prompt(1));
        let id = queue.allocate_id();
        queue.entries.push_back(ConsentEntry {
            id,
            request: ConsentRequest::Close(close_prompt(CloseScope::Pane(PaneId::first()))),
        });
        let before: Vec<_> = queue.entries.iter().cloned().collect();

        assert_eq!(queue.take_shown_close(), None);

        let after: Vec<_> = queue.entries.iter().cloned().collect();
        assert_eq!(after, before, "the queue is unchanged");
    }

    fn paste_prompt(text: &str) -> PastePrompt {
        let analysis = crate::gui::paste_guard::PasteAnalysis::Multiline {
            line_count: 2,
            byte_count: text.len(),
        };
        let target = crate::gui::paste_guard::PasteTarget {
            tab_id: TabId::first(),
            pane_id: crate::gui::panes::PaneId::first(),
        };
        PastePrompt::new(text.to_owned(), analysis, target)
            .unwrap_or_else(|| panic!("a flagged analysis makes a prompt"))
    }

    fn paste_request(text: &str) -> ConsentRequest {
        ConsentRequest::Paste(paste_prompt(text))
    }

    /// A queue holding one paste prompt, already in edit mode with `edited` in
    /// the editor.
    fn editing_queue(original: &str, edited: &str) -> ConsentQueue {
        let mut prompt = paste_prompt(original);
        prompt.start_editing();
        prompt.set_edit_buffer_for_test(edited);
        let mut queue = ConsentQueue::default();
        queue.open_paste(Some(prompt));
        queue
    }

    fn command_enter_frame(queue: &mut ConsentQueue, ctx: &egui::Context) -> ConsentOutcome {
        frame(
            queue,
            ctx,
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: Some(egui::Key::Enter),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
            ],
        )
    }

    #[test]
    fn command_enter_confirms_a_paste_prompt_with_the_original_payload() {
        let mut queue = ConsentQueue::default();
        queue.open_paste(Some(paste_prompt("a\nb")));

        let ctx = egui::Context::default();
        let outcome = command_enter_frame(&mut queue, &ctx);

        assert_eq!(outcome, ConsentOutcome::Confirmed(paste_request("a\nb")));
        assert!(!queue.has_paste());
    }

    #[test]
    fn command_enter_in_edit_mode_confirms_the_edited_buffer() {
        let mut queue = editing_queue("orig", "edited");

        let ctx = egui::Context::default();
        let outcome = command_enter_frame(&mut queue, &ctx);

        let ConsentOutcome::Confirmed(ConsentRequest::Paste(prompt)) = outcome else {
            panic!("expected a confirmed paste, got {outcome:?}");
        };
        assert_eq!(prompt.confirmed_payload(), "edited");
    }

    #[test]
    fn plain_enter_does_not_confirm_a_paste_prompt() {
        let mut queue = ConsentQueue::default();
        queue.open_paste(Some(paste_prompt("a\nb")));

        let ctx = egui::Context::default();
        let outcome = frame(&mut queue, &ctx, vec![key(egui::Key::Enter)]);

        assert_eq!(outcome, ConsentOutcome::Idle);
        assert!(queue.has_paste());
    }

    #[test]
    fn escape_cancels_a_paste_prompt() {
        let mut queue = ConsentQueue::default();
        queue.open_paste(Some(paste_prompt("a\nb")));

        let ctx = egui::Context::default();
        let outcome = frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]);

        assert_eq!(outcome, ConsentOutcome::Cancelled(paste_request("a\nb")));
        assert!(!queue.has_paste());
    }

    #[test]
    fn the_paste_editor_holds_focus_in_edit_mode() {
        let mut queue = editing_queue("orig", "edited");

        let ctx = egui::Context::default();
        frame(&mut queue, &ctx, Vec::new());
        frame(&mut queue, &ctx, Vec::new());

        assert!(
            ctx.memory(egui::Memory::focused).is_some(),
            "the editor takes focus and keeps it"
        );
        assert!(queue.has_paste(), "entering edit mode does not resolve");
    }

    #[test]
    fn the_paste_preview_takes_no_focus() {
        let mut queue = ConsentQueue::default();
        queue.open_paste(Some(paste_prompt("orig")));

        let ctx = egui::Context::default();
        frame(&mut queue, &ctx, Vec::new());
        frame(&mut queue, &ctx, Vec::new());

        assert!(ctx.memory(egui::Memory::focused).is_none());
    }

    #[test]
    fn entering_edit_mode_leaves_the_prompt_queued_under_its_id() {
        let mut queue = ConsentQueue::default();
        queue.open_paste(Some(paste_prompt("orig")));
        let id = queue.shown_id();

        if let Some(ConsentRequest::Paste(prompt)) =
            queue.entries.front_mut().map(|entry| &mut entry.request)
        {
            prompt.start_editing();
        }

        assert_eq!(queue.shown_id(), id);
        assert!(queue.has_paste());
    }

    #[test]
    fn a_safe_analysis_opens_no_paste_prompt() {
        let target = crate::gui::paste_guard::PasteTarget {
            tab_id: TabId::first(),
            pane_id: crate::gui::panes::PaneId::first(),
        };
        let mut queue = ConsentQueue::default();
        queue.open_paste(PastePrompt::new(
            "ok".to_owned(),
            crate::gui::paste_guard::PasteAnalysis::Safe,
            target,
        ));
        assert!(!queue.is_open());
    }

    #[test]
    fn reopening_paste_replaces_it_in_place_under_a_new_id() {
        let mut queue = ConsentQueue::default();
        queue.open_paste(Some(paste_prompt("one")));
        queue.open_broadcast(prompt(1));
        let before = queue.shown_id();

        queue.open_paste(Some(paste_prompt("two")));

        assert_eq!(queue.entries.len(), 2);
        assert_ne!(queue.shown_id(), before);
        assert_eq!(
            queue.entries.front().map(|entry| entry.request.clone()),
            Some(paste_request("two"))
        );
    }

    #[test]
    fn only_a_paste_prompt_counts_as_a_queued_paste() {
        let mut queue = ConsentQueue::default();
        queue.open_broadcast(prompt(1));
        queue.open_close(close_prompt(CloseScope::Pane(PaneId::first())));
        assert!(!queue.has_paste());

        queue.open_paste(Some(paste_prompt("x")));
        assert!(queue.has_paste());
    }

    fn protocol_prompt(
        session: freminal_common::buffer_states::consent::SessionChoice,
        id: u64,
    ) -> (
        ProtocolPrompt,
        std::sync::Arc<crossbeam_channel::Sender<freminal_terminal_emulator::io::InputEvent>>,
        crossbeam_channel::Receiver<freminal_terminal_emulator::io::InputEvent>,
    ) {
        protocol_prompt_of(ConsentOrigin::first_for_test(), session, id)
    }

    fn protocol_prompt_of(
        origin: ConsentOrigin,
        session: freminal_common::buffer_states::consent::SessionChoice,
        id: u64,
    ) -> (
        ProtocolPrompt,
        std::sync::Arc<crossbeam_channel::Sender<freminal_terminal_emulator::io::InputEvent>>,
        crossbeam_channel::Receiver<freminal_terminal_emulator::io::InputEvent>,
    ) {
        protocol_prompt_asking(
            origin,
            session,
            id,
            freminal_common::buffer_states::consent::ConsentProtocol::file_send(),
        )
    }

    fn protocol_prompt_asking(
        origin: ConsentOrigin,
        session: freminal_common::buffer_states::consent::SessionChoice,
        id: u64,
        protocol: freminal_common::buffer_states::consent::ConsentProtocol,
    ) -> (
        ProtocolPrompt,
        std::sync::Arc<crossbeam_channel::Sender<freminal_terminal_emulator::io::InputEvent>>,
        crossbeam_channel::Receiver<freminal_terminal_emulator::io::InputEvent>,
    ) {
        use freminal_common::buffer_states::consent::ClaimedText;
        let (tx, rx) = crossbeam_channel::unbounded();
        let tx = std::sync::Arc::new(tx);
        let arrival = ConsentArrival {
            origin,
            reply: ReplyPath::new(&tx),
            id: ConsentId::new(id),
            protocol,
            session,
        };
        let prompt = ProtocolPrompt::new(
            arrival,
            PromptNames {
                tab_position: 1,
                pane_position: 1,
                tab_title: ClaimedText::name("T"),
                pane_title: ClaimedText::name("P"),
            },
        );
        (prompt, tx, rx)
    }

    fn not_offered() -> freminal_common::buffer_states::consent::SessionChoice {
        freminal_common::buffer_states::consent::SessionChoice::NotOffered
    }

    fn offered() -> freminal_common::buffer_states::consent::SessionChoice {
        freminal_common::buffer_states::consent::SessionChoice::Offered
    }

    /// Every piece of text one headless frame draws.
    fn drawn_text(queue: &mut ConsentQueue) -> String {
        fn collect(shape: &egui::Shape, out: &mut String) {
            match shape {
                egui::Shape::Text(text) => {
                    out.push_str(text.galley.text());
                    out.push('\n');
                }
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, out);
                    }
                }
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        let mut last = Vec::new();
        // A window is laid out invisibly on its first frame; read the second.
        for _ in 0..2 {
            let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
                queue.show(ui.ctx());
            });
            full_output.textures_delta.clear();
            last = full_output.shapes;
        }
        let mut out = String::new();
        for clipped in &last {
            collect(&clipped.shape, &mut out);
        }
        out
    }

    #[test]
    fn escape_denies_a_protocol_prompt() {
        let (prompt, _tx, _rx) = protocol_prompt(not_offered(), 1);
        let mut queue = ConsentQueue::default();
        queue.open_protocol(prompt.clone());

        let ctx = egui::Context::default();
        let outcome = frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]);

        assert_eq!(
            outcome,
            ConsentOutcome::Cancelled(ConsentRequest::Protocol(prompt))
        );
    }

    /// A broadcast prompt opened while `held` was already down, after the
    /// frame that first draws it.
    fn broadcast_under_a_held_key(held: egui::Key) -> (ConsentQueue, egui::Context) {
        let mut queue = ConsentQueue::default();
        let ctx = egui::Context::default();
        headless_frame(&mut queue, &ctx, vec![key(held)]);
        queue.open_broadcast(prompt(1));
        assert_eq!(
            headless_frame(&mut queue, &ctx, Vec::new()),
            ConsentOutcome::Idle
        );
        (queue, ctx)
    }

    #[test]
    fn a_held_enter_does_not_confirm_a_broadcast_prompt_and_a_fresh_one_does() {
        let (mut queue, ctx) = broadcast_under_a_held_key(egui::Key::Enter);

        for _ in 0..3 {
            assert_eq!(
                headless_frame(&mut queue, &ctx, vec![key(egui::Key::Enter)]),
                ConsentOutcome::Idle
            );
            assert!(queue.is_open());
        }

        assert_eq!(
            headless_frame(&mut queue, &ctx, tap(egui::Key::Enter)),
            ConsentOutcome::Confirmed(request(1))
        );
    }

    #[test]
    fn a_held_escape_still_cancels_a_broadcast_prompt() {
        let (mut queue, ctx) = broadcast_under_a_held_key(egui::Key::Escape);

        assert_eq!(
            headless_frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]),
            ConsentOutcome::Cancelled(request(1))
        );
    }

    fn ctrl_enter_events(repeat: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::CTRL),
            egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: Some(egui::Key::Enter),
                pressed: true,
                repeat,
                modifiers: egui::Modifiers::CTRL,
            },
        ]
    }

    /// Show `queue`'s protocol prompt for the first time at `t = 0`.
    fn show_first(queue: &mut ConsentQueue, ctx: &egui::Context) {
        assert_eq!(
            headless_frame_at(queue, ctx, Vec::new(), Some(0.0)),
            ConsentOutcome::Idle
        );
    }

    /// A time after the arming delay.
    const ARMED_AT: f64 = arming::ARM_DELAY_SECS + 0.5;

    #[test]
    fn ctrl_enter_allows_a_protocol_prompt_once_it_is_armed() {
        let (prompt, _tx, _rx) = protocol_prompt(not_offered(), 1);
        let mut queue = ConsentQueue::default();
        queue.open_protocol(prompt.clone());

        let ctx = egui::Context::default();
        show_first(&mut queue, &ctx);
        let outcome = headless_frame_at(&mut queue, &ctx, ctrl_enter_events(false), Some(ARMED_AT));

        assert_eq!(
            outcome,
            ConsentOutcome::Confirmed(ConsentRequest::Protocol(prompt))
        );
    }

    #[test]
    fn a_protocol_prompt_shown_less_than_the_delay_ago_ignores_ctrl_enter() {
        let (prompt, _tx, _rx) = protocol_prompt(not_offered(), 1);
        let mut queue = ConsentQueue::default();
        queue.open_protocol(prompt);

        let ctx = egui::Context::default();
        show_first(&mut queue, &ctx);
        let early = arming::ARM_DELAY_SECS - 0.1;
        let outcome = headless_frame_at(&mut queue, &ctx, ctrl_enter_events(false), Some(early));

        assert_eq!(outcome, ConsentOutcome::Idle);
        assert!(queue.is_open());
    }

    #[test]
    fn escape_denies_a_protocol_prompt_even_before_it_is_armed() {
        let (prompt, _tx, _rx) = protocol_prompt(not_offered(), 1);
        let mut queue = ConsentQueue::default();
        queue.open_protocol(prompt.clone());

        let ctx = egui::Context::default();
        show_first(&mut queue, &ctx);
        let outcome = headless_frame_at(&mut queue, &ctx, vec![key(egui::Key::Escape)], Some(0.01));

        assert_eq!(
            outcome,
            ConsentOutcome::Cancelled(ConsentRequest::Protocol(prompt))
        );
    }

    #[test]
    fn a_held_keys_repeats_do_not_answer_a_protocol_prompt() {
        let (prompt, _tx, _rx) = protocol_prompt(not_offered(), 1);
        let mut queue = ConsentQueue::default();
        queue.open_protocol(prompt);

        let ctx = egui::Context::default();
        show_first(&mut queue, &ctx);
        // The key goes down while the prompt is still disarmed...
        let early = arming::ARM_DELAY_SECS - 0.1;
        headless_frame_at(&mut queue, &ctx, ctrl_enter_events(false), Some(early));
        // ...and its auto-repeat arrives after the delay.
        let outcome = headless_frame_at(&mut queue, &ctx, ctrl_enter_events(true), Some(ARMED_AT));

        assert_eq!(outcome, ConsentOutcome::Idle);
        assert!(queue.is_open());
    }

    #[test]
    fn a_held_escapes_repeats_do_not_deny_the_next_protocol_prompt() {
        let (first, _t1, _r1) = protocol_prompt(not_offered(), 1);
        let (second, _t2, _r2) = protocol_prompt(not_offered(), 2);
        let mut queue = ConsentQueue::default();
        queue.open_protocol(first.clone());
        queue.open_protocol(second);

        let ctx = egui::Context::default();
        show_first(&mut queue, &ctx);
        assert_eq!(
            headless_frame_at(&mut queue, &ctx, vec![key(egui::Key::Escape)], Some(0.01)),
            ConsentOutcome::Cancelled(ConsentRequest::Protocol(first))
        );
        let repeat = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: true,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(
            headless_frame_at(&mut queue, &ctx, vec![repeat], Some(0.03)),
            ConsentOutcome::Idle
        );
        assert!(queue.is_open(), "the second prompt is still waiting");
    }

    #[test]
    fn a_replacement_prompt_is_disarmed_again() {
        let (first, _t1, _r1) = protocol_prompt(not_offered(), 1);
        let mut queue = ConsentQueue::default();
        queue.open_protocol(first);
        let ctx = egui::Context::default();
        show_first(&mut queue, &ctx);
        // Armed by now; the program withdraws that request and asks again.
        assert_eq!(
            headless_frame_at(&mut queue, &ctx, Vec::new(), Some(ARMED_AT)),
            ConsentOutcome::Idle
        );
        queue.withdraw_protocol(PaneId::first(), ConsentId::new(1));
        let (second, _t2, _r2) = protocol_prompt(not_offered(), 2);
        queue.open_protocol(second);

        let outcome = headless_frame_at(
            &mut queue,
            &ctx,
            ctrl_enter_events(false),
            Some(ARMED_AT + 0.01),
        );

        assert_eq!(outcome, ConsentOutcome::Idle, "the new prompt is not armed");
        assert!(queue.is_open());
    }

    #[test]
    fn a_key_held_over_from_before_the_frame_is_seen_as_held() {
        let ctx = egui::Context::default();
        let held = std::cell::Cell::new(KeysHeld::Released);
        let run = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                events,
                ..egui::RawInput::default()
            };
            let mut out = ctx.run_ui(raw, |ui| held.set(held_over_keys(ui.ctx())));
            out.textures_delta.clear();
        };

        run(vec![key(egui::Key::Enter)]);
        assert_eq!(
            held.get(),
            KeysHeld::Released,
            "a fresh press is not held over"
        );

        run(Vec::new());
        assert_eq!(held.get(), KeysHeld::Held, "still down a frame later");

        run(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(held.get(), KeysHeld::Released);
    }

    fn pane_origin(n: u64) -> ConsentOrigin {
        ConsentOrigin {
            pane_id: crate::gui::panes::PaneIdGenerator::new(n).next_id(),
        }
    }

    #[test]
    fn a_pane_may_queue_up_to_the_cap_and_no_more() {
        let mut queue = ConsentQueue::default();
        let mut kept = Vec::new();
        for id in 0..MAX_QUEUED_CONSENT_PER_PANE {
            let (prompt, tx, rx) = protocol_prompt_of(
                pane_origin(3),
                not_offered(),
                u64::try_from(id).unwrap_or(0),
            );
            queue.open_protocol(prompt);
            kept.push((tx, rx));
        }
        assert_eq!(
            queue.entries.len(),
            MAX_QUEUED_CONSENT_PER_PANE,
            "at the cap"
        );
        assert!(
            kept.iter().all(|(_, rx)| rx.try_recv().is_err()),
            "none at the cap is answered"
        );

        let (over, _tx, rx) = protocol_prompt_of(pane_origin(3), not_offered(), 99);
        queue.open_protocol(over);

        assert_eq!(
            queue.entries.len(),
            MAX_QUEUED_CONSENT_PER_PANE,
            "not queued"
        );
        assert!(matches!(
            rx.try_recv(),
            Ok(freminal_terminal_emulator::io::InputEvent::Consent {
                answer: ConsentAnswer::NotAsked(ConsentNotAsked::PromptQueueFull),
                ..
            })
        ));
    }

    #[test]
    fn another_panes_prompts_are_not_counted_against_a_full_pane() {
        let mut queue = ConsentQueue::default();
        let mut kept = Vec::new();
        for id in 0..MAX_QUEUED_CONSENT_PER_PANE {
            let made = protocol_prompt_of(
                pane_origin(3),
                not_offered(),
                u64::try_from(id).unwrap_or(0),
            );
            queue.open_protocol(made.0.clone());
            kept.push(made);
        }

        assert_eq!(
            kept.len(),
            MAX_QUEUED_CONSENT_PER_PANE,
            "senders stay alive"
        );
        let (other, _tx, rx) = protocol_prompt_of(pane_origin(4), not_offered(), 1);
        queue.open_protocol(other);

        assert_eq!(queue.entries.len(), MAX_QUEUED_CONSENT_PER_PANE + 1);
        assert!(rx.try_recv().is_err(), "the other pane is not answered");
    }

    #[test]
    fn plain_enter_does_nothing_to_a_protocol_prompt() {
        let (prompt, _tx, _rx) = protocol_prompt(offered(), 1);
        let mut queue = ConsentQueue::default();
        queue.open_protocol(prompt);

        let ctx = egui::Context::default();
        let outcome = frame(&mut queue, &ctx, vec![key(egui::Key::Enter)]);

        assert_eq!(outcome, ConsentOutcome::Idle);
        assert!(queue.is_open());
    }

    #[test]
    fn the_session_button_is_drawn_only_when_the_request_offers_it() {
        let (offered_prompt, _tx1, _rx1) = protocol_prompt(offered(), 1);
        let mut with = ConsentQueue::default();
        with.open_protocol(offered_prompt);
        let (plain_prompt, _tx2, _rx2) = protocol_prompt(not_offered(), 2);
        let mut without = ConsentQueue::default();
        without.open_protocol(plain_prompt);

        let with_text = drawn_text(&mut with);
        let without_text = drawn_text(&mut without);

        assert!(with_text.contains("Allow for this session"), "{with_text}");
        assert!(without_text.contains("Deny"), "{without_text}");
        assert!(without_text.contains("Allow"), "{without_text}");
        assert!(
            !without_text.contains("Allow for this session"),
            "{without_text}"
        );
    }

    /// A prompt asking to read an image file, offering the session choice.
    fn image_file_prompt() -> (
        ProtocolPrompt,
        std::sync::Arc<crossbeam_channel::Sender<freminal_terminal_emulator::io::InputEvent>>,
        crossbeam_channel::Receiver<freminal_terminal_emulator::io::InputEvent>,
    ) {
        use freminal_common::buffer_states::consent::{ConsentProtocol, ImageFileMedium};
        protocol_prompt_asking(
            ConsentOrigin::first_for_test(),
            offered(),
            1,
            ConsentProtocol::image_file(ImageFileMedium::File, "/a.png"),
        )
    }

    #[test]
    fn an_image_file_prompt_draws_pane_wording_and_other_prompts_keep_session() {
        let (image, _tx1, _rx1) = image_file_prompt();
        let mut queue = ConsentQueue::default();
        queue.open_protocol(image);
        let text = drawn_text(&mut queue);
        assert!(text.contains("Image File Request"), "{text}");
        assert!(text.contains("Allow for this pane"), "{text}");
        assert!(!text.contains("Allow for this session"), "{text}");
        assert!(text.contains("Deny"), "{text}");

        let (other, _tx2, _rx2) = protocol_prompt(offered(), 2);
        let mut other_queue = ConsentQueue::default();
        other_queue.open_protocol(other);
        let other_text = drawn_text(&mut other_queue);
        assert!(
            other_text.contains("Allow for this session"),
            "{other_text}"
        );
        assert!(!other_text.contains("Allow for this pane"), "{other_text}");
    }

    #[test]
    fn plain_enter_does_nothing_to_an_image_file_prompt_and_escape_denies() {
        let (prompt, _tx, _rx) = image_file_prompt();
        let mut queue = ConsentQueue::default();
        queue.open_protocol(prompt.clone());

        let ctx = egui::Context::default();
        assert_eq!(
            frame(&mut queue, &ctx, vec![key(egui::Key::Enter)]),
            ConsentOutcome::Idle
        );
        assert!(queue.is_open());
        assert_eq!(
            frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]),
            ConsentOutcome::Cancelled(ConsentRequest::Protocol(prompt))
        );
    }

    #[test]
    fn a_session_click_resolves_as_confirmed_for_the_session() {
        assert_eq!(
            resolve(
                Some(Decision::ConfirmForSession),
                KeyPress::Absent,
                KeyPress::Absent
            ),
            Some(Decision::ConfirmForSession)
        );
        assert_eq!(
            resolve(
                Some(Decision::ConfirmForSession),
                KeyPress::Pressed,
                KeyPress::Pressed
            ),
            Some(Decision::ConfirmForSession),
            "a button beats the keys"
        );
    }

    #[test]
    fn protocol_prompts_queue_first_in_first_out_and_never_replace_each_other() {
        let (first, _t1, _r1) = protocol_prompt(not_offered(), 1);
        let (second, _t2, _r2) = protocol_prompt(not_offered(), 2);
        let mut queue = ConsentQueue::default();
        queue.open_protocol(first.clone());
        queue.open_protocol(second.clone());
        assert_eq!(queue.entries.len(), 2);

        let ctx = egui::Context::default();
        assert_eq!(
            frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]),
            ConsentOutcome::Cancelled(ConsentRequest::Protocol(first))
        );
        assert_eq!(
            frame(&mut queue, &ctx, tap(egui::Key::Escape)),
            ConsentOutcome::Cancelled(ConsentRequest::Protocol(second))
        );
    }

    #[test]
    fn a_close_prompt_jumps_ahead_of_protocol_prompts_which_keep_their_order() {
        let (first, _t1, _r1) = protocol_prompt(not_offered(), 1);
        let (second, _t2, _r2) = protocol_prompt(not_offered(), 2);
        let mut queue = ConsentQueue::default();
        queue.open_protocol(first.clone());
        queue.open_protocol(second.clone());

        queue.open_close(close_prompt(CloseScope::Window));

        let ctx = egui::Context::default();
        let order: Vec<_> = (0..3)
            .map(|_| frame(&mut queue, &ctx, tap(egui::Key::Escape)))
            .collect();
        assert_eq!(
            order,
            vec![
                ConsentOutcome::Cancelled(ConsentRequest::Close(close_prompt(CloseScope::Window))),
                ConsentOutcome::Cancelled(ConsentRequest::Protocol(first)),
                ConsentOutcome::Cancelled(ConsentRequest::Protocol(second)),
            ]
        );
    }

    #[test]
    fn withdrawing_matches_the_pane_and_the_id() {
        let (prompt, _tx, _rx) = protocol_prompt(not_offered(), 4);
        let mut queue = ConsentQueue::default();
        queue.open_protocol(prompt);
        let other_pane = crate::gui::panes::PaneIdGenerator::new(7).next_id();

        queue.withdraw_protocol(other_pane, ConsentId::new(4));
        queue.withdraw_protocol(crate::gui::panes::PaneId::first(), ConsentId::new(5));
        assert_eq!(queue.entries.len(), 1, "neither matches");

        queue.withdraw_protocol(crate::gui::panes::PaneId::first(), ConsentId::new(4));
        assert!(!queue.is_open());
    }

    #[test]
    fn a_closed_panes_prompts_are_dropped_and_the_others_stay() {
        let (kept, _keep_tx, _keep_rx) = protocol_prompt(not_offered(), 1);
        let (gone, gone_tx, gone_rx) = protocol_prompt(not_offered(), 2);
        let mut queue = ConsentQueue::default();
        queue.open_broadcast(prompt(1));
        queue.open_protocol(gone);
        queue.open_protocol(kept);
        drop(gone_tx);

        queue.drop_closed_pane_prompts();

        assert_eq!(queue.entries.len(), 2);
        assert!(gone_rx.try_recv().is_err(), "nothing was sent");
    }

    /// A bare `Enter` followed, in the same frame, by the modifier going down.
    fn enter_then_modifier(modifiers: egui::Modifiers) -> Vec<egui::Event> {
        vec![
            egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: Some(egui::Key::Enter),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::ModifiersChanged(modifiers),
        ]
    }

    #[test]
    fn a_bare_enter_then_ctrl_in_one_frame_does_not_confirm_a_close_prompt() {
        let mut queue = ConsentQueue::default();
        queue.open_close(close_prompt(CloseScope::Window));
        let ctx = egui::Context::default();

        let outcome = frame(&mut queue, &ctx, enter_then_modifier(egui::Modifiers::CTRL));

        assert_eq!(outcome, ConsentOutcome::Idle);
        assert!(queue.is_open());
    }

    #[test]
    fn a_bare_enter_then_ctrl_in_one_frame_does_not_allow_an_armed_protocol_prompt() {
        let (prompt, _tx, _rx) = protocol_prompt(not_offered(), 1);
        let mut queue = ConsentQueue::default();
        queue.open_protocol(prompt);
        let ctx = egui::Context::default();
        show_first(&mut queue, &ctx);

        let outcome = headless_frame_at(
            &mut queue,
            &ctx,
            enter_then_modifier(egui::Modifiers::CTRL),
            Some(ARMED_AT),
        );

        assert_eq!(outcome, ConsentOutcome::Idle);
        assert!(queue.is_open());
    }

    #[test]
    fn a_bare_enter_then_command_in_one_frame_does_not_confirm_a_paste_prompt() {
        let mut queue = ConsentQueue::default();
        queue.open_paste(Some(paste_prompt("a\nb")));
        let ctx = egui::Context::default();

        let outcome = frame(
            &mut queue,
            &ctx,
            enter_then_modifier(egui::Modifiers::COMMAND),
        );

        assert_eq!(outcome, ConsentOutcome::Idle);
        assert!(queue.has_paste());
    }

    #[test]
    fn a_prompt_cannot_be_answered_on_the_frame_it_first_appears() {
        let mut queue = ConsentQueue::default();
        queue.open_broadcast(prompt(1));
        let ctx = egui::Context::default();

        assert_eq!(
            headless_frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]),
            ConsentOutcome::Idle,
            "Escape on the first frame is ignored"
        );
        assert!(queue.is_open());
        assert_eq!(
            headless_frame(&mut queue, &ctx, tap(egui::Key::Escape)),
            ConsentOutcome::Cancelled(request(1)),
            "and answers once the prompt has been on screen"
        );
    }

    #[test]
    fn a_prompt_that_becomes_the_head_is_unanswerable_for_a_frame() {
        let mut queue = ConsentQueue::default();
        queue.open_broadcast(prompt(1));
        queue.open_broadcast(prompt(1));
        queue.append(request(2));
        let ctx = egui::Context::default();
        headless_frame(&mut queue, &ctx, Vec::new());
        assert_eq!(
            headless_frame(&mut queue, &ctx, tap(egui::Key::Escape)),
            ConsentOutcome::Cancelled(request(1))
        );

        // The next prompt is the head now, but this frame's Enter is not for it.
        assert_eq!(
            headless_frame(&mut queue, &ctx, tap(egui::Key::Enter)),
            ConsentOutcome::Idle
        );
        assert_eq!(
            headless_frame(&mut queue, &ctx, tap(egui::Key::Enter)),
            ConsentOutcome::Confirmed(request(2))
        );
    }

    // ── a toast that never leaves ──────────────────────────────────────

    /// What is in the foreground beside the prompt.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Toasts {
        Nothing,
        One,
        Several,
        /// One more arrives in each frame.
        Arriving,
    }

    const LASTING: [Toasts; 3] = [Toasts::One, Toasts::Several, Toasts::Arriving];

    /// The key that answers a prompt.
    #[derive(Debug, Clone, Copy)]
    enum Answer {
        /// The prompt's own confirm chord.
        Confirm,
        Escape,
    }

    /// A fresh press of `answer`'s key: released first, so that egui does not
    /// report it as the repeat of a held key.
    fn press(request: &ConsentRequest, answer: Answer) -> Vec<egui::Event> {
        let (pressed, modifiers) = match answer {
            Answer::Escape => (egui::Key::Escape, egui::Modifiers::NONE),
            Answer::Confirm => (
                egui::Key::Enter,
                match request.confirm_chord() {
                    ConfirmChord::Enter => egui::Modifiers::NONE,
                    ConfirmChord::CtrlEnter => egui::Modifiers::CTRL,
                    ConfirmChord::CommandEnter => egui::Modifiers::COMMAND,
                },
            ),
        };
        let event = |down| egui::Event::Key {
            key: pressed,
            physical_key: Some(pressed),
            pressed: down,
            repeat: false,
            modifiers,
        };
        vec![
            egui::Event::ModifiersChanged(modifiers),
            event(false),
            event(true),
        ]
    }

    /// Show `queue`'s prompt beside `toasts`, pressing `answer`'s key in every
    /// frame, and return the number of the frame that answered it, the first
    /// being 1.
    ///
    /// The second frame is already past a protocol prompt's arming delay, so
    /// that only the wait for the foreground can hold it there.
    fn answering_frame(mut queue: ConsentQueue, toasts: Toasts, answer: Answer) -> usize {
        let ctx = egui::Context::default();
        let mut fonts = crate::gui::font_manager::FontManager::new_for_tests(
            &freminal_common::config::Config::default(),
            1.0,
        )
        .expect("fonts");
        let mut stack = crate::gui::toast::ToastStack::default();
        let push = |stack: &mut crate::gui::toast::ToastStack| {
            stack.push_arrived(
                "lasting",
                crate::gui::toast::ToastPlacement::WINDOW_CENTERED,
            );
        };
        match toasts {
            Toasts::Nothing => {}
            Toasts::One | Toasts::Arriving => push(&mut stack),
            Toasts::Several => (0..3).for_each(|_| push(&mut stack)),
        }

        let mut run = |queue: &mut ConsentQueue,
                       stack: &mut crate::gui::toast::ToastStack,
                       time: f64,
                       events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                events,
                time: Some(time),
                ..egui::RawInput::default()
            };
            let mut outcome = ConsentOutcome::Idle;
            let mut output = ctx.run_ui(raw, |ui| {
                outcome = queue.show(ui.ctx());
                stack.draw_for_test(ui.ctx(), &mut fonts);
            });
            output.textures_delta.clear();
            outcome
        };
        // The toasts are on screen before the prompt arrives.
        let head = queue.entries.pop_front().expect("a prompt");
        for _ in 0..2 {
            run(&mut queue, &mut stack, 0.0, Vec::new());
        }
        let events = press(&head.request, answer);
        queue.entries.push_front(head);

        for (number, time) in (1..).zip([1.0, 1.0 + ARMED_AT, 1.1 + ARMED_AT]) {
            if toasts == Toasts::Arriving {
                push(&mut stack);
            }
            let outcome = run(&mut queue, &mut stack, time, events.clone());
            match (&outcome, answer) {
                (ConsentOutcome::Idle, _) => {}
                (ConsentOutcome::Confirmed(_), Answer::Confirm)
                | (ConsentOutcome::Cancelled(_), Answer::Escape) => return number,
                _ => panic!("{answer:?} gave {outcome:?}"),
            }
        }
        panic!("{toasts:?}, {answer:?}: not answered in three frames");
    }

    /// A queue holding one prompt of `kind`, `protocol` being the protocol
    /// one.
    fn queued(kind: RequestKind, protocol: &ProtocolPrompt) -> ConsentQueue {
        let mut queue = ConsentQueue::default();
        match kind {
            RequestKind::Broadcast => queue.open_broadcast(prompt(1)),
            RequestKind::Close => queue.open_close(close_prompt(CloseScope::Window)),
            RequestKind::Paste => queue.open_paste(Some(paste_prompt("a\nb"))),
            RequestKind::Protocol => queue.open_protocol(protocol.clone()),
        }
        queue
    }

    #[test]
    fn a_lasting_toast_costs_a_prompt_one_extra_frame() {
        use RequestKind::{Broadcast, Close, Paste, Protocol};
        let (protocol, _tx, _rx) = protocol_prompt(not_offered(), 1);
        for kind in [Broadcast, Close, Paste, Protocol] {
            for answer in [Answer::Confirm, Answer::Escape] {
                let answered = |toasts| answering_frame(queued(kind, &protocol), toasts, answer);
                // Alone, only the first frame is refused.
                assert_eq!(answered(Toasts::Nothing), 2, "{kind:?} {answer:?}");
                for toasts in LASTING {
                    assert_eq!(answered(toasts), 3, "{kind:?} {answer:?} {toasts:?}");
                }
            }
        }
    }
}
