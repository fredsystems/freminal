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
//! frame.
//!
//! Like every modal on the terminal surface the queue must be registered in
//! `ui_overlay_open` (see `app_impl.rs`) so Escape, Enter and clicks do not
//! leak to the terminal, and its shown prompt in the chrome damage
//! `DismissiblePresence` so a prompt appearing or vanishing repaints the
//! chrome.

mod broadcast;
mod close;
mod outcome;
mod paste;

use std::collections::VecDeque;

pub(in crate::gui) use broadcast::BroadcastPrompt;
pub(in crate::gui) use close::ClosePrompt;
pub(in crate::gui) use paste::PastePrompt;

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
    /// Confirm a close that would end a running command or discard unsaved
    /// settings.
    Close(ClosePrompt),
    /// Confirm pasting a payload the paste guard flagged.
    Paste(PastePrompt),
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
}

impl ConsentRequest {
    /// The slot this request occupies.
    const fn kind(&self) -> RequestKind {
        match self {
            Self::Broadcast(_) => RequestKind::Broadcast,
            Self::Close(_) => RequestKind::Close,
            Self::Paste(_) => RequestKind::Paste,
        }
    }

    /// The window title.
    const fn title(&self) -> &'static str {
        match self {
            Self::Broadcast(_) => broadcast::TITLE,
            Self::Close(prompt) => prompt.title(),
            Self::Paste(_) => paste::TITLE,
        }
    }

    /// The widest the prompt body may grow.
    const fn max_width(&self) -> f32 {
        match self {
            Self::Broadcast(_) => broadcast::MAX_WIDTH,
            Self::Close(_) => close::MAX_WIDTH,
            Self::Paste(_) => paste::MAX_WIDTH,
        }
    }

    /// The label of the confirm button.
    const fn confirm_label(&self) -> &'static str {
        match self {
            Self::Broadcast(_) => broadcast::CONFIRM_LABEL,
            Self::Close(_) => close::CONFIRM_LABEL,
            Self::Paste(_) => paste::CONFIRM_LABEL,
        }
    }

    /// The key chord that confirms, besides clicking the button.
    const fn confirm_chord(&self) -> ConfirmChord {
        match self {
            Self::Broadcast(_) => ConfirmChord::Enter,
            Self::Close(_) => ConfirmChord::CtrlEnter,
            Self::Paste(_) => ConfirmChord::CommandEnter,
        }
    }

    /// The vertical gap between the body and the button row.
    const fn button_gap(&self) -> f32 {
        match self {
            Self::Broadcast(_) | Self::Close(_) => 12.0,
            Self::Paste(_) => 8.0,
        }
    }

    /// Draw the prompt's body above the button row.
    fn body(&mut self, ui: &mut egui::Ui) {
        match self {
            Self::Broadcast(prompt) => prompt.body(ui),
            Self::Close(prompt) => prompt.body(ui),
            Self::Paste(prompt) => prompt.body(ui),
        }
    }

    /// Draw the prompt's own buttons after the confirm button. They change
    /// the prompt's state but never resolve it.
    fn extra_buttons(&mut self, ui: &mut egui::Ui) {
        match self {
            Self::Broadcast(_) | Self::Close(_) => {}
            Self::Paste(prompt) => prompt.extra_button(ui),
        }
    }

    /// Draw the prompt's footer below the button row, if it has one.
    fn footer(&self, ui: &mut egui::Ui) {
        match self {
            Self::Broadcast(_) | Self::Paste(_) => {}
            Self::Close(_) => ClosePrompt::footer(ui),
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
    fn state(self, ctx: &egui::Context) -> KeyPress {
        match self {
            Self::Enter => key_state(ctx, egui::Key::Enter),
            Self::CtrlEnter => modified_enter(ctx, |m| m.ctrl),
            Self::CommandEnter => modified_enter(ctx, |m| m.command),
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

/// Read whether `key` was pressed this frame.
fn key_state(ctx: &egui::Context, key: egui::Key) -> KeyPress {
    if ctx.input(|i| i.key_pressed(key)) {
        KeyPress::Pressed
    } else {
        KeyPress::Absent
    }
}

/// Read whether `Enter` was pressed this frame with the modifiers `held`
/// accepts.
fn modified_enter(ctx: &egui::Context, held: impl Fn(egui::Modifiers) -> bool) -> KeyPress {
    if ctx.input(|i| held(i.modifiers) && i.key_pressed(egui::Key::Enter)) {
        KeyPress::Pressed
    } else {
        KeyPress::Absent
    }
}

/// How the user answered a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    /// The user agreed.
    Confirm,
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
    /// The user declined the carried request, which has left the queue.
    Cancelled(ConsentRequest),
}

/// A queued request with its identity.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ConsentEntry {
    id: ConsentPromptId,
    request: ConsentRequest,
}

/// A window's consent prompts, shown one at a time in the order they arrived.
#[derive(Debug, Default)]
pub(in crate::gui) struct ConsentQueue {
    entries: VecDeque<ConsentEntry>,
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

    /// Ask for confirmation before closing a pane, tab or window.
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

    /// Remove the close prompt and return its request, but only while it is
    /// the one on screen. `None` when the head is not a close prompt: a close
    /// prompt that is not shown is never answered by a key.
    pub(in crate::gui) fn take_shown_close(&mut self) -> Option<ConsentRequest> {
        let shown_is_close = self
            .entries
            .front()
            .is_some_and(|entry| entry.request.kind() == RequestKind::Close);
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

    /// Render the head prompt for one frame and return what the user did.
    ///
    /// Only the head is drawn. When the user resolves it, it leaves the queue
    /// before this returns, and the next prompt (if any) is drawn from the
    /// following frame on.
    pub(in crate::gui) fn show(&mut self, ctx: &egui::Context) -> ConsentOutcome {
        let Some(head) = self.entries.front_mut() else {
            return ConsentOutcome::Idle;
        };

        let escape = key_state(ctx, egui::Key::Escape);
        let confirm_chord = head.request.confirm_chord().state(ctx);

        let mut button = None;
        let title = head.request.title();
        let max_width = head.request.max_width();
        let gap = head.request.button_gap();
        let confirm_label = head.request.confirm_label();
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(max_width);
                head.request.body(ui);
                ui.add_space(gap);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        button = Some(Decision::Cancel);
                    }
                    if ui.button(confirm_label).clicked() {
                        button = Some(Decision::Confirm);
                    }
                    head.request.extra_buttons(ui);
                });
                head.request.footer(ui);
            });

        let Some(decision) = resolve(button, escape, confirm_chord) else {
            return ConsentOutcome::Idle;
        };
        let Some(entry) = self.entries.pop_front() else {
            return ConsentOutcome::Idle;
        };
        match decision {
            Decision::Confirm => ConsentOutcome::Confirmed(entry.request),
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
    let raw = egui::RawInput {
        events,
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
    use crate::gui::close_guard::CloseScope;
    use crate::gui::tabs::TabId;

    fn prompt(tab: u64) -> BroadcastPrompt {
        BroadcastPrompt {
            tab_id: TabId::offset(tab),
            pane_count: 2,
        }
    }

    fn request(tab: u64) -> ConsentRequest {
        ConsentRequest::Broadcast(prompt(tab))
    }

    fn frame(
        queue: &mut ConsentQueue,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> ConsentOutcome {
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
        queue.open_close(close_prompt(CloseScope::Tab(2)));

        let ctx = egui::Context::default();
        let outcome = frame(&mut queue, &ctx, vec![key(egui::Key::Escape)]);

        assert_eq!(
            outcome,
            ConsentOutcome::Cancelled(ConsentRequest::Close(close_prompt(CloseScope::Tab(2))))
        );
        assert!(!queue.is_open());
    }

    #[test]
    fn reopening_close_leaves_one_close_prompt_at_the_head_under_a_new_id() {
        let mut queue = ConsentQueue::default();
        queue.open_close(close_prompt(CloseScope::Pane));
        queue.open_broadcast(prompt(1));
        queue.open_close(close_prompt(CloseScope::Tab(1)));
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
        queue.open_close(close_prompt(CloseScope::Pane));

        assert_eq!(
            queue.take_shown_close(),
            Some(ConsentRequest::Close(close_prompt(CloseScope::Pane)))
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
            request: ConsentRequest::Close(close_prompt(CloseScope::Pane)),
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
        queue.open_close(close_prompt(CloseScope::Pane));
        assert!(!queue.has_paste());

        queue.open_paste(Some(paste_prompt("x")));
        assert!(queue.has_paste());
    }
}
