//! The protocol consent prompt.
//!
//! A program running in a pane (file transfer, kitty clipboard) asks the
//! user's permission through the emulator. The request travels to the GUI as
//! a window command, is queued here with the pane it came from, and the
//! user's answer travels back on that pane's input channel only.
//!
//! Everything the program supplied (paths, a name) is shown as the program's
//! claim. A prompt can appear at once while the user is typing into another
//! pane, so plain `Enter` never allows: `Escape` denies and `Ctrl+Enter`
//! allows. "Allow for this session" is a button only, and only when the
//! request offered it.

use std::sync::{Arc, Weak};

use crossbeam_channel::Sender;
use freminal_common::buffer_states::window_manipulation::{
    ClaimedText, ClipboardLocation, ClipboardOperation, ConsentDecision, ConsentId,
    ConsentProtocol, SessionChoice, TransferDirection,
};
use freminal_terminal_emulator::io::InputEvent;

use super::Decision;
use crate::gui::panes::PaneId;
use crate::gui::tabs::TabId;

/// The widest the prompt body may grow.
pub(super) const MAX_WIDTH: f32 = 480.0;

/// The label of the confirm button.
pub(super) const CONFIRM_LABEL: &str = "Allow";

/// The label of the cancel button.
pub(super) const CANCEL_LABEL: &str = "Deny";

/// The label of the session button, shown only when the request offers it.
const SESSION_LABEL: &str = "Allow for this session";

/// The tab and pane a request came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) struct ConsentOrigin {
    /// The tab that holds the pane.
    pub tab_id: TabId,
    /// The pane that asked.
    pub pane_id: PaneId,
}

#[cfg(test)]
impl ConsentOrigin {
    /// The first pane of the first tab, for tests that do not care.
    pub(in crate::gui) const fn first_for_test() -> Self {
        Self {
            tab_id: TabId::first(),
            pane_id: PaneId::first(),
        }
    }
}

/// The way back to the pane that asked: a weak handle to its input channel, so
/// a queued prompt never keeps a closed pane's PTY consumer alive.
#[derive(Debug, Clone)]
pub(in crate::gui) struct ReplyPath(Weak<Sender<InputEvent>>);

impl ReplyPath {
    /// A path to the pane whose input channel is `sender`.
    pub(in crate::gui) fn new(sender: &Arc<Sender<InputEvent>>) -> Self {
        Self(Arc::downgrade(sender))
    }

    /// Whether the pane still exists.
    pub(in crate::gui) fn is_alive(&self) -> bool {
        self.0.strong_count() > 0
    }

    /// Send `event` to the pane. Nothing is sent when it is gone.
    fn send(&self, event: InputEvent) {
        let Some(sender) = self.0.upgrade() else {
            return;
        };
        if let Err(e) = sender.send(event) {
            tracing::debug!("consent decision not delivered: {e}");
        }
    }
}

impl PartialEq for ReplyPath {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ReplyPath {}

/// How a prompt names the pane that asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::gui) enum PaneName {
    /// The pane's title.
    Titled(ClaimedText),
    /// The pane has no title: its 1-based position in the tab.
    Position(usize),
}

/// A request for a protocol action, as it arrives from a pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::gui) struct ConsentArrival {
    /// The pane that asked.
    pub origin: ConsentOrigin,
    /// The way back to that pane.
    pub reply: ReplyPath,
    /// The emulator's id for the request.
    pub id: ConsentId,
    /// What is being asked.
    pub protocol: ConsentProtocol,
    /// Whether "allow for this session" is offered.
    pub session: SessionChoice,
}

/// A protocol request awaiting the user's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::gui) struct ProtocolPrompt {
    arrival: ConsentArrival,
    tab_name: ClaimedText,
    pane_name: PaneName,
}

impl ProtocolPrompt {
    /// A prompt for `arrival`, naming the tab and pane it came from.
    pub(in crate::gui) const fn new(
        arrival: ConsentArrival,
        tab_name: ClaimedText,
        pane_name: PaneName,
    ) -> Self {
        Self {
            arrival,
            tab_name,
            pane_name,
        }
    }

    /// Whether this prompt is for request `id` of `pane`.
    pub(super) fn is_for(&self, pane: PaneId, id: ConsentId) -> bool {
        self.arrival.origin.pane_id == pane && self.arrival.id == id
    }

    /// Whether the pane that asked still exists.
    pub(super) fn pane_is_alive(&self) -> bool {
        self.arrival.reply.is_alive()
    }

    /// Send the user's `decision` to the pane that asked, and to no other.
    pub(in crate::gui) fn answer(&self, decision: ConsentDecision) {
        self.arrival.reply.send(InputEvent::Consent {
            id: self.arrival.id,
            decision,
        });
    }

    /// The window title.
    pub(super) const fn title(&self) -> &'static str {
        match self.arrival.protocol {
            ConsentProtocol::FileTransfer { .. } => "File Transfer Request",
            ConsentProtocol::Clipboard { .. } => "Clipboard Request",
        }
    }

    /// The sentence naming who is asking and what for.
    pub(super) fn heading(&self) -> String {
        let who = self.who();
        match &self.arrival.protocol {
            ConsentProtocol::FileTransfer {
                direction: TransferDirection::Send,
            } => format!("A program in {who} wants to send files to this computer."),
            ConsentProtocol::FileTransfer {
                direction: TransferDirection::Receive(_),
            } => format!("A program in {who} wants to read files from this computer."),
            ConsentProtocol::Clipboard {
                operation,
                location,
                ..
            } => {
                let verb = match operation {
                    ClipboardOperation::Read => "read",
                    ClipboardOperation::Write => "write",
                };
                let target = match location {
                    ClipboardLocation::Clipboard => "the clipboard",
                    ClipboardLocation::Primary => "the primary selection",
                };
                format!("A program in {who} wants to {verb} {target}.")
            }
        }
    }

    /// `tab "Work", pane "vim"`, or `tab "Work", pane 2` for an untitled pane.
    fn who(&self) -> String {
        let pane = match &self.pane_name {
            PaneName::Titled(title) => format!("pane \"{}\"", title.as_str()),
            PaneName::Position(position) => format!("pane {position}"),
        };
        format!("tab \"{}\", {pane}", self.tab_name.as_str())
    }

    /// Draw the heading and what the program claimed.
    pub(super) fn body(&self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new(self.heading()).strong());
        match &self.arrival.protocol {
            ConsentProtocol::FileTransfer {
                direction: TransferDirection::Receive(requested),
            } => {
                ui.add_space(8.0);
                ui.colored_label(
                    ui.visuals().weak_text_color(),
                    "It names these paths (the program's claim, not checked):",
                );
                for path in requested.paths() {
                    ui.monospace(path.as_str());
                }
                if requested.overflow() > 0 {
                    ui.label(format!("… and {} more", requested.overflow()));
                }
            }
            ConsentProtocol::Clipboard {
                name: Some(name), ..
            } => {
                ui.add_space(8.0);
                ui.colored_label(
                    ui.visuals().weak_text_color(),
                    format!(
                        "It calls itself \"{}\" (the program's claim, not checked).",
                        name.as_str()
                    ),
                );
            }
            ConsentProtocol::FileTransfer {
                direction: TransferDirection::Send,
            }
            | ConsentProtocol::Clipboard { name: None, .. } => {}
        }
    }

    /// Draw "Allow for this session" after the confirm button when the request
    /// offers it. Clicking it resolves the prompt.
    pub(super) fn session_button(&self, ui: &mut egui::Ui) -> Option<Decision> {
        match self.arrival.session {
            SessionChoice::Offered if ui.button(SESSION_LABEL).clicked() => {
                Some(Decision::ConfirmForSession)
            }
            SessionChoice::Offered | SessionChoice::NotOffered => None,
        }
    }

    /// Draw the key hint below the button row.
    pub(super) fn footer(ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.colored_label(
            ui.visuals().weak_text_color(),
            "Esc to deny · Ctrl+Enter to allow",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::window_manipulation::ClaimedText;

    fn arrival(protocol: ConsentProtocol) -> ConsentArrival {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let tx = Arc::new(tx);
        ConsentArrival {
            origin: ConsentOrigin::first_for_test(),
            reply: ReplyPath::new(&tx),
            id: ConsentId::new(1),
            protocol,
            session: SessionChoice::NotOffered,
        }
    }

    fn prompt(protocol: ConsentProtocol, pane: PaneName) -> ProtocolPrompt {
        ProtocolPrompt::new(arrival(protocol), ClaimedText::name("Work"), pane)
    }

    #[test]
    fn a_send_request_says_the_program_wants_to_send_files() {
        let p = prompt(
            ConsentProtocol::file_send(),
            PaneName::Titled(ClaimedText::name("vim")),
        );
        assert_eq!(
            p.heading(),
            "A program in tab \"Work\", pane \"vim\" wants to send files to this computer."
        );
    }

    #[test]
    fn a_receive_request_says_the_program_wants_to_read_files() {
        let p = prompt(ConsentProtocol::file_receive(["/a"]), PaneName::Position(2));
        assert_eq!(
            p.heading(),
            "A program in tab \"Work\", pane 2 wants to read files from this computer."
        );
    }

    #[test]
    fn a_clipboard_request_names_the_operation_and_the_selection() {
        let p = prompt(
            ConsentProtocol::clipboard(ClipboardOperation::Write, ClipboardLocation::Primary, None),
            PaneName::Position(1),
        );
        assert_eq!(
            p.heading(),
            "A program in tab \"Work\", pane 1 wants to write the primary selection."
        );
        let read = prompt(
            ConsentProtocol::clipboard(
                ClipboardOperation::Read,
                ClipboardLocation::Clipboard,
                None,
            ),
            PaneName::Position(1),
        );
        assert!(read.heading().ends_with("wants to read the clipboard."));
    }

    #[test]
    fn the_title_follows_the_protocol() {
        let file = prompt(ConsentProtocol::file_send(), PaneName::Position(1));
        assert_eq!(file.title(), "File Transfer Request");
        let clip = prompt(
            ConsentProtocol::clipboard(
                ClipboardOperation::Read,
                ClipboardLocation::Clipboard,
                None,
            ),
            PaneName::Position(1),
        );
        assert_eq!(clip.title(), "Clipboard Request");
    }

    #[test]
    fn a_prompt_is_for_its_pane_and_id_only() {
        let p = prompt(ConsentProtocol::file_send(), PaneName::Position(1));
        assert!(p.is_for(PaneId::first(), ConsentId::new(1)));
        assert!(!p.is_for(PaneId::first(), ConsentId::new(2)));
        assert!(!p.is_for(
            crate::gui::panes::PaneIdGenerator::new(5).next_id(),
            ConsentId::new(1)
        ));
    }

    #[test]
    fn an_answer_reaches_the_requesting_pane_only() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (other_tx, other_rx) = crossbeam_channel::unbounded();
        let tx = Arc::new(tx);
        let other_tx: Arc<Sender<InputEvent>> = Arc::new(other_tx);
        let mut a = arrival(ConsentProtocol::file_send());
        a.reply = ReplyPath::new(&tx);
        let p = ProtocolPrompt::new(a, ClaimedText::name("T"), PaneName::Position(1));

        p.answer(ConsentDecision::AllowedForSession);

        assert!(matches!(
            rx.try_recv(),
            Ok(InputEvent::Consent {
                decision: ConsentDecision::AllowedForSession,
                ..
            })
        ));
        assert!(other_rx.try_recv().is_err());
        drop(other_tx);
    }

    #[test]
    fn an_answer_for_a_closed_pane_sends_nothing_and_does_not_fail() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let tx = Arc::new(tx);
        let mut a = arrival(ConsentProtocol::file_send());
        a.reply = ReplyPath::new(&tx);
        let p = ProtocolPrompt::new(a, ClaimedText::name("T"), PaneName::Position(1));
        drop(tx);

        assert!(!p.pane_is_alive());
        p.answer(ConsentDecision::Denied);
        assert!(rx.try_recv().is_err());
    }
}
