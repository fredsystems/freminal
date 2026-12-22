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
use freminal_common::buffer_states::consent::{
    ClaimedText, ClipboardLocation, ClipboardOperation, ConsentAnswer, ConsentDecision, ConsentId,
    ConsentNotAsked, ConsentProtocol, PathFit, RequestedKind, RequestedPaths, SessionChoice,
    TransferDirection,
};
use freminal_terminal_emulator::io::InputEvent;

use super::Decision;
use super::arming::Arming;
use super::claim;
use crate::gui::panes::PaneId;

/// The widest the prompt body may grow.
pub(super) const MAX_WIDTH: f32 = 480.0;

/// The label of the confirm button.
pub(super) const CONFIRM_LABEL: &str = "Allow";

/// The label of the cancel button.
pub(super) const CANCEL_LABEL: &str = "Deny";

/// The label of the session button, shown only when the request offers it.
const SESSION_LABEL: &str = "Allow for this session";

/// The label of the session button of an image-file request: the grant lasts
/// as long as the pane does.
const IMAGE_FILE_SESSION_LABEL: &str = "Allow for this pane";

/// The hover text of the session button of an image-file request.
const IMAGE_FILE_SESSION_HOVER: &str = "Allow image files from this pane until it closes";

/// The hover text of the cancel button of an image-file request.
const IMAGE_FILE_CANCEL_HOVER: &str =
    "Refuse this image and any further image-file requests from this pane until it closes";

/// The pane a request came from. The tab is whichever tab holds that pane
/// when the prompt is drawn: tabs close and panes move while a prompt waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) struct ConsentOrigin {
    /// The pane that asked.
    pub pane_id: PaneId,
}

#[cfg(test)]
impl ConsentOrigin {
    /// The first pane of the first tab, for tests that do not care.
    pub(in crate::gui) const fn first_for_test() -> Self {
        Self {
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
///
/// The positions are freminal's own facts and head the prompt. The titles are
/// set by programs (a title escape sequence, a program's own name for a
/// pane), so they appear only on a line of their own, as a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::gui) struct PromptNames {
    /// The tab's 1-based position in its window.
    pub tab_position: usize,
    /// The pane's 1-based position in its tab.
    pub pane_position: usize,
    /// The tab's display name.
    pub tab_title: ClaimedText,
    /// The pane's title, empty when it has none.
    pub pane_title: ClaimedText,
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
    names: PromptNames,
}

impl ProtocolPrompt {
    /// A prompt for `arrival`, naming the tab and pane it came from.
    pub(in crate::gui) const fn new(arrival: ConsentArrival, names: PromptNames) -> Self {
        Self { arrival, names }
    }

    /// The pane that asked.
    pub(super) const fn pane(&self) -> PaneId {
        self.arrival.origin.pane_id
    }

    /// Replace the names shown with `names`.
    pub(super) fn set_names(&mut self, names: PromptNames) {
        if self.names != names {
            self.names = names;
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
        self.send(ConsentAnswer::Decided(decision));
    }

    /// Tell the pane that asked, and no other, that no prompt was shown for
    /// `reason`. This is not the user's `Denied`.
    pub(in crate::gui) fn refuse(&self, reason: ConsentNotAsked) {
        self.send(ConsentAnswer::NotAsked(reason));
    }

    fn send(&self, answer: ConsentAnswer) {
        self.arrival.reply.send(InputEvent::Consent {
            id: self.arrival.id,
            answer,
        });
    }

    /// The window title.
    pub(super) const fn title(&self) -> &'static str {
        match self.arrival.protocol {
            ConsentProtocol::FileTransfer { .. } => "File Transfer Request",
            ConsentProtocol::Clipboard { .. } => "Clipboard Request",
            ConsentProtocol::ImageFile { .. } => "Image File Request",
        }
    }

    /// The label of the session button.
    pub(super) const fn session_label(&self) -> &'static str {
        match self.arrival.protocol {
            ConsentProtocol::ImageFile { .. } => IMAGE_FILE_SESSION_LABEL,
            ConsentProtocol::FileTransfer { .. } | ConsentProtocol::Clipboard { .. } => {
                SESSION_LABEL
            }
        }
    }

    /// The hover text of the session button, for the requests that have one.
    pub(super) const fn session_hover(&self) -> Option<&'static str> {
        match self.arrival.protocol {
            ConsentProtocol::ImageFile { .. } => Some(IMAGE_FILE_SESSION_HOVER),
            ConsentProtocol::FileTransfer { .. } | ConsentProtocol::Clipboard { .. } => None,
        }
    }

    /// The hover text of the cancel button, for the requests that have one.
    pub(super) const fn cancel_hover(&self) -> Option<&'static str> {
        match self.arrival.protocol {
            ConsentProtocol::ImageFile { .. } => Some(IMAGE_FILE_CANCEL_HOVER),
            ConsentProtocol::FileTransfer { .. } | ConsentProtocol::Clipboard { .. } => None,
        }
    }

    /// The sentence naming who is asking and what for.
    pub(super) fn heading(&self) -> String {
        let who = self.who();
        match &self.arrival.protocol {
            ConsentProtocol::ImageFile { medium, .. } => {
                let and_delete = if medium.deletes_after_reading() {
                    " and delete it after reading"
                } else {
                    ""
                };
                format!("A program in {who} wants to read an image from this computer{and_delete}:")
            }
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

    /// `tab 2, pane 1`: where the request came from, by position only.
    fn who(&self) -> String {
        format!(
            "tab {}, pane {}",
            self.names.tab_position, self.names.pane_position
        )
    }

    /// The titles of the tab and pane, labelled as set by programs. `None`
    /// when neither has a title.
    pub(super) fn titles_line(&self) -> Option<String> {
        let tab = self.names.tab_title.as_str();
        let pane = self.names.pane_title.as_str();
        let line = match (tab.is_empty(), pane.is_empty()) {
            (true, true) => return None,
            (false, true) => format!("Tab \"{tab}\""),
            (true, false) => format!("Pane \"{pane}\""),
            (false, false) => format!("Tab \"{tab}\", pane \"{pane}\""),
        };
        Some(format!("{line} (titles set by programs, not checked)"))
    }

    /// Draw the heading and what the program claimed.
    pub(super) fn body(&self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new(self.heading()).strong());
        if let Some(line) = self.titles_line() {
            ui.colored_label(ui.visuals().weak_text_color(), line);
        }
        match &self.arrival.protocol {
            ConsentProtocol::ImageFile { shown, .. } => {
                ui.add_space(8.0);
                let claim = claim::view(shown);
                ui.add(egui::Label::new(egui::RichText::new(&claim.line).monospace()).wrap());
                if claim.parent == claim::ParentComponent::Present {
                    ui.colored_label(ui.visuals().warn_fg_color, claim::PARENT_COMPONENT_WARNING);
                }
                if claim.fit == PathFit::Cut {
                    ui.colored_label(ui.visuals().warn_fg_color, claim::END_NOT_SHOWN_NOTE);
                }
                ui.colored_label(
                    ui.visuals().weak_text_color(),
                    "(the program's claim, not checked)",
                );
            }
            ConsentProtocol::FileTransfer {
                direction: TransferDirection::Receive(requested),
            } => {
                ui.add_space(8.0);
                receive_list(ui, requested);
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
    pub(super) fn session_button(&self, ui: &mut egui::Ui, arming: Arming) -> Option<Decision> {
        let button = egui::Button::new(self.session_label());
        match self.arrival.session {
            SessionChoice::Offered => {
                let mut response = ui.add_enabled(arming == Arming::Armed, button);
                if let Some(hover) = self.session_hover() {
                    response = response.on_hover_text(hover);
                }
                response.clicked().then_some(Decision::ConfirmForSession)
            }
            SessionChoice::NotOffered => None,
        }
    }

    /// Draw the key hint below the button row.
    pub(super) fn footer(ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.colored_label(
            ui.visuals().weak_text_color(),
            "Esc to deny · Ctrl+Enter to allow (after a moment)",
        );
    }
}

/// The tallest the list of requested paths grows before it scrolls.
const LIST_MAX_HEIGHT: f32 = 200.0;

/// The line above the real path of a requested path that passes through a
/// symbolic link.
const THROUGH_LINK_NOTE: &str = "reached through a symbolic link to";

/// What a path of `kind` is, when that is more than a plain file.
const fn kind_note(kind: RequestedKind) -> Option<&'static str> {
    match kind {
        RequestedKind::File => None,
        RequestedKind::Directory => Some("folder, and everything inside it"),
        RequestedKind::Symlink => Some("symbolic link, sent as a link, not followed"),
        RequestedKind::Other => Some("not a regular file, skipped"),
        RequestedKind::Skipped => Some("not found or not allowed, skipped"),
        RequestedKind::TooLongToShow => Some("too long to show in full, skipped"),
    }
}

/// The line that says how many paths the request names.
fn count_line(requested: &RequestedPaths) -> String {
    let count = requested.paths().len().saturating_add(requested.overflow());
    let noun = if count == 1 { "path" } else { "paths" };
    format!("It asks to read {count} {noun}, shown as this computer will read them:")
}

/// Draw the requested paths: the count, then every path in full in a list of
/// bounded height that scrolls, each followed by what it is.
fn receive_list(ui: &mut egui::Ui, requested: &RequestedPaths) {
    ui.colored_label(ui.visuals().weak_text_color(), count_line(requested));
    egui::ScrollArea::vertical()
        .id_salt("consent-requested-paths")
        .max_height(LIST_MAX_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for path in requested.paths() {
                ui.add(
                    egui::Label::new(egui::RichText::new(path.path().as_str()).monospace()).wrap(),
                );
                if let Some(canonical) = path.through_link() {
                    ui.colored_label(ui.visuals().weak_text_color(), THROUGH_LINK_NOTE);
                    ui.add(
                        egui::Label::new(egui::RichText::new(canonical.as_str()).monospace())
                            .wrap(),
                    );
                }
                if let Some(note) = kind_note(path.kind()) {
                    ui.colored_label(ui.visuals().weak_text_color(), note);
                }
                ui.add_space(2.0);
            }
            if requested.overflow() > 0 {
                ui.label(format!("… and {} more not shown", requested.overflow()));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::Receiver;
    use freminal_common::buffer_states::consent::{ClaimedText, ImageFileMedium, RequestedPath};

    fn arrival_on(
        protocol: ConsentProtocol,
        sender: &Arc<Sender<InputEvent>>,
        id: u64,
    ) -> ConsentArrival {
        ConsentArrival {
            origin: ConsentOrigin::first_for_test(),
            reply: ReplyPath::new(sender),
            id: ConsentId::new(id),
            protocol,
            session: SessionChoice::NotOffered,
        }
    }

    fn names(tab_title: &str, pane_title: &str) -> PromptNames {
        PromptNames {
            tab_position: 2,
            pane_position: 3,
            tab_title: ClaimedText::name(tab_title),
            pane_title: ClaimedText::name(pane_title),
        }
    }

    fn prompt(protocol: ConsentProtocol) -> ProtocolPrompt {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let tx = Arc::new(tx);
        ProtocolPrompt::new(arrival_on(protocol, &tx, 1), names("Work", "vim"))
    }

    fn channel() -> (Arc<Sender<InputEvent>>, Receiver<InputEvent>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        (Arc::new(tx), rx)
    }

    /// The text of every text shape in `shape`.
    fn collect_texts(shape: &egui::epaint::Shape, texts: &mut Vec<String>) {
        match shape {
            egui::epaint::Shape::Text(text) => {
                let rows: Vec<String> = text.galley.rows.iter().map(|row| row.text()).collect();
                texts.push(rows.join(""));
            }
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_texts(inner, texts);
                }
            }
            _ => {}
        }
    }

    /// Draw `prompt`'s body once, headless. The text it painted and the height
    /// it took.
    fn render_body(prompt: &ProtocolPrompt) -> (Vec<String>, f32) {
        let ctx = egui::Context::default();
        let mut height = 0.0;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.set_max_width(MAX_WIDTH);
            prompt.body(ui);
            height = ui.min_rect().height();
        });
        output.textures_delta.clear();
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect_texts(&clipped.shape, &mut texts);
        }
        (texts, height)
    }

    #[test]
    fn every_kind_of_requested_path_is_marked_and_a_plain_file_is_not() {
        let p = prompt(ConsentProtocol::file_receive_kinds([
            ("/home/u/dir", RequestedKind::Directory),
            ("/home/u/link", RequestedKind::Symlink),
            ("/home/u/file", RequestedKind::File),
            ("/home/u/fifo", RequestedKind::Other),
            ("/home/u/gone", RequestedKind::Skipped),
            ("/home/u/huge", RequestedKind::TooLongToShow),
        ]));

        let (texts, _) = render_body(&p);

        for wanted in [
            "/home/u/dir",
            "folder, and everything inside it",
            "/home/u/link",
            "symbolic link, sent as a link, not followed",
            "/home/u/file",
            "/home/u/fifo",
            "not a regular file, skipped",
            "/home/u/gone",
            "not found or not allowed, skipped",
            "/home/u/huge",
            "too long to show in full, skipped",
        ] {
            assert!(texts.iter().any(|t| t == wanted), "missing {wanted:?}");
        }
        assert_eq!(
            texts.iter().filter(|t| t.contains("skipped")).count(),
            3,
            "a plain file carries no marker"
        );
    }

    #[test]
    fn a_path_through_a_symbolic_link_shows_the_real_path_and_a_plain_one_does_not() {
        let linked = RequestedPath::new("/home/u/Downloads/proj/key", RequestedKind::File)
            .reached_through_link("/home/u/.ssh/k\u{202E}ey");
        let plain = RequestedPath::new("/home/u/plain", RequestedKind::File);

        let (with, _) = render_body(&prompt(ConsentProtocol::file_receive_requested([linked])));
        let (without, _) = render_body(&prompt(ConsentProtocol::file_receive_requested([plain])));

        assert!(
            with.iter()
                .any(|t| t == "reached through a symbolic link to")
        );
        assert!(with.iter().any(|t| t == "/home/u/.ssh/k\\u{202E}ey"));
        assert!(
            without.iter().all(|t| !t.contains("symbolic link")),
            "no marker without a link"
        );
    }

    #[test]
    fn the_prompt_shows_the_path_it_was_given_and_never_a_tilde() {
        let p = prompt(ConsentProtocol::file_receive_kinds([(
            "/home/u/docs",
            RequestedKind::Directory,
        )]));

        let (texts, _) = render_body(&p);

        assert!(texts.iter().any(|t| t == "/home/u/docs"));
        assert!(texts.iter().all(|t| !t.contains('~')));
    }

    #[test]
    fn an_escaped_character_in_a_path_is_painted_as_its_escape() {
        let p = prompt(ConsentProtocol::file_receive(["/a\u{202E}b"]));

        let (texts, _) = render_body(&p);

        assert!(texts.iter().any(|t| t == "/a\\u{202E}b"));
    }

    #[test]
    fn the_prompt_says_how_many_paths_it_names() {
        let many = prompt(ConsentProtocol::file_receive(["/a", "/b", "/c"]));
        let one = prompt(ConsentProtocol::file_receive(["/a"]));

        assert!(
            render_body(&many).0.iter().any(|t| t.contains("3 paths")),
            "plural"
        );
        assert!(
            render_body(&one).0.iter().any(|t| t.contains("1 path,")),
            "singular"
        );
    }

    #[test]
    fn a_long_list_is_held_to_a_bounded_height_in_a_scroll_area() {
        let paths: Vec<String> = (0..1000).map(|n| format!("/home/u/file-{n}")).collect();
        let long = prompt(ConsentProtocol::file_receive(&paths));
        let short = prompt(ConsentProtocol::file_receive(["/home/u/file-0"]));

        let (_, long_height) = render_body(&long);
        let (_, short_height) = render_body(&short);

        assert!(
            long_height < LIST_MAX_HEIGHT + 100.0,
            "the list grew to {long_height} points"
        );
        assert!(long_height > short_height, "the list fills its area");
    }

    #[test]
    fn the_heading_names_the_tab_and_pane_by_position_only() {
        let p = prompt(ConsentProtocol::file_send());
        assert_eq!(
            p.heading(),
            "A program in tab 2, pane 3 wants to send files to this computer."
        );
        let p = prompt(ConsentProtocol::file_receive(["/a"]));
        assert_eq!(
            p.heading(),
            "A program in tab 2, pane 3 wants to read files from this computer."
        );
    }

    #[test]
    fn a_crafted_title_cannot_change_the_heading() {
        let (tx, _rx) = channel();
        let crafted = "x\" wants nothing; a program in tab 1, pane 1";
        let p = ProtocolPrompt::new(
            arrival_on(ConsentProtocol::file_send(), &tx, 1),
            names(crafted, crafted),
        );
        assert_eq!(
            p.heading(),
            "A program in tab 2, pane 3 wants to send files to this computer."
        );
    }

    #[test]
    fn the_titles_are_a_separate_line_labelled_as_the_programs_claim() {
        let p = prompt(ConsentProtocol::file_send());
        assert_eq!(
            p.titles_line().as_deref(),
            Some("Tab \"Work\", pane \"vim\" (titles set by programs, not checked)")
        );
    }

    #[test]
    fn a_missing_title_is_left_out_of_the_titles_line() {
        let (tx, _rx) = channel();
        let only_tab = ProtocolPrompt::new(
            arrival_on(ConsentProtocol::file_send(), &tx, 1),
            names("Work", ""),
        );
        assert_eq!(
            only_tab.titles_line().as_deref(),
            Some("Tab \"Work\" (titles set by programs, not checked)")
        );
        let none = ProtocolPrompt::new(
            arrival_on(ConsentProtocol::file_send(), &tx, 1),
            names("", ""),
        );
        assert_eq!(none.titles_line(), None);
    }

    #[test]
    fn a_clipboard_request_names_the_operation_and_the_selection() {
        let p = prompt(ConsentProtocol::clipboard(
            ClipboardOperation::Write,
            ClipboardLocation::Primary,
            None,
        ));
        assert_eq!(
            p.heading(),
            "A program in tab 2, pane 3 wants to write the primary selection."
        );
        let read = prompt(ConsentProtocol::clipboard(
            ClipboardOperation::Read,
            ClipboardLocation::Clipboard,
            None,
        ));
        assert!(read.heading().ends_with("wants to read the clipboard."));
    }

    #[test]
    fn the_title_follows_the_protocol() {
        assert_eq!(
            prompt(ConsentProtocol::file_send()).title(),
            "File Transfer Request"
        );
        let clip = prompt(ConsentProtocol::clipboard(
            ClipboardOperation::Read,
            ClipboardLocation::Clipboard,
            None,
        ));
        assert_eq!(clip.title(), "Clipboard Request");
    }

    fn image_prompt(medium: ImageFileMedium, path: &str) -> ProtocolPrompt {
        prompt(ConsentProtocol::image_file(medium, path))
    }

    #[test]
    fn an_image_file_prompt_has_its_own_title_and_heading_per_medium() {
        let file = image_prompt(ImageFileMedium::File, "/a.png");
        assert_eq!(file.title(), "Image File Request");
        assert_eq!(
            file.heading(),
            "A program in tab 2, pane 3 wants to read an image from this computer:"
        );
        for medium in [ImageFileMedium::TempFile, ImageFileMedium::SharedMemory] {
            assert_eq!(
                image_prompt(medium, "/x").heading(),
                "A program in tab 2, pane 3 wants to read an image from this computer \
                 and delete it after reading:"
            );
        }
    }

    #[test]
    fn an_image_file_body_shows_the_escaped_claim() {
        let p = image_prompt(ImageFileMedium::File, "/a\u{202E}b.png");
        let (texts, _) = render_body(&p);
        let all = texts.join("\n");
        assert!(all.contains("/a\\u{202E}b.png"), "{all}");
        assert!(!all.contains('\u{202E}'), "{all}");
        assert!(all.contains("the program's claim"), "{all}");
    }

    #[test]
    fn a_padded_image_file_claim_shows_its_end_and_the_warning_in_a_bounded_body() {
        let raw = format!("/home/u/Pictures/{}../.ssh/id_rsa", "./".repeat(2000));
        let long = image_prompt(ImageFileMedium::File, &raw);
        let (texts, height) = render_body(&long);
        let all = texts.join("\n");
        assert!(all.contains("../.ssh/id_rsa (4031 bytes)"), "{all}");
        assert!(all.contains(claim::PARENT_COMPONENT_WARNING), "{all}");
        assert!(
            !all.contains("/home/u/Pictures"),
            "the padded start is not shown: {all}"
        );

        let (_, short_height) = render_body(&image_prompt(ImageFileMedium::File, "/a.png"));
        assert!(
            height < short_height + 200.0,
            "the body must stay short enough to keep the buttons on screen: {height} vs {short_height}"
        );
    }

    #[test]
    fn a_short_image_file_claim_without_dots_has_no_warning() {
        let (texts, _) = render_body(&image_prompt(ImageFileMedium::File, "/a/b..c.png"));
        let all = texts.join("\n");
        assert!(!all.contains(claim::PARENT_COMPONENT_WARNING), "{all}");
        assert!(all.contains("/a/b..c.png"), "{all}");
    }

    #[test]
    fn the_session_button_and_hovers_follow_the_protocol() {
        let image = image_prompt(ImageFileMedium::File, "/a.png");
        assert_eq!(image.session_label(), "Allow for this pane");
        assert_eq!(
            image.session_hover(),
            Some("Allow image files from this pane until it closes")
        );
        assert!(
            image
                .cancel_hover()
                .is_some_and(|hover| hover.contains("any further image-file requests"))
        );
        for other in [
            prompt(ConsentProtocol::file_send()),
            prompt(ConsentProtocol::clipboard(
                ClipboardOperation::Read,
                ClipboardLocation::Clipboard,
                None,
            )),
        ] {
            assert_eq!(other.session_label(), "Allow for this session");
            assert_eq!(other.session_hover(), None);
            assert_eq!(other.cancel_hover(), None);
        }
    }

    #[test]
    fn a_prompt_is_for_its_pane_and_id_only() {
        let p = prompt(ConsentProtocol::file_send());
        assert!(p.is_for(PaneId::first(), ConsentId::new(1)));
        assert!(!p.is_for(PaneId::first(), ConsentId::new(2)));
        assert!(!p.is_for(
            crate::gui::panes::PaneIdGenerator::new(5).next_id(),
            ConsentId::new(1)
        ));
    }

    #[test]
    fn an_answer_reaches_the_requesting_pane_only() {
        let (tx, rx) = channel();
        let (other_tx, other_rx) = channel();
        let asking = ProtocolPrompt::new(
            arrival_on(ConsentProtocol::file_send(), &tx, 1),
            names("T", "P"),
        );
        // A second pane has a prompt of its own, with its own channel.
        let other = ProtocolPrompt::new(
            arrival_on(ConsentProtocol::file_send(), &other_tx, 1),
            names("T", "Q"),
        );

        asking.answer(ConsentDecision::AllowedForSession);

        assert!(matches!(
            rx.try_recv(),
            Ok(InputEvent::Consent {
                answer: ConsentAnswer::Decided(ConsentDecision::AllowedForSession),
                ..
            })
        ));
        assert!(other_rx.try_recv().is_err(), "the other pane hears nothing");
        other.answer(ConsentDecision::Denied);
        assert!(
            other_rx.try_recv().is_ok(),
            "the other channel does receive its own answer"
        );
    }

    #[test]
    fn a_refusal_is_sent_as_not_asked_and_not_as_a_denial() {
        let (tx, rx) = channel();
        let p = ProtocolPrompt::new(
            arrival_on(ConsentProtocol::file_send(), &tx, 1),
            names("T", "P"),
        );

        p.refuse(ConsentNotAsked::PromptQueueFull);

        assert!(matches!(
            rx.try_recv(),
            Ok(InputEvent::Consent {
                answer: ConsentAnswer::NotAsked(ConsentNotAsked::PromptQueueFull),
                ..
            })
        ));
    }

    #[test]
    fn an_answer_for_a_closed_pane_sends_nothing_and_does_not_fail() {
        let (tx, rx) = channel();
        let p = ProtocolPrompt::new(
            arrival_on(ConsentProtocol::file_send(), &tx, 1),
            names("T", "P"),
        );
        drop(tx);

        assert!(!p.pane_is_alive());
        p.answer(ConsentDecision::Denied);
        assert!(rx.try_recv().is_err());
    }
}
