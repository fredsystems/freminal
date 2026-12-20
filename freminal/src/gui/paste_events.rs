// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Paste events (`CSI ? 5522 h`): how a paste action reaches the panes that
//! asked to be told of pastes instead of being sent text.
//!
//! A pane whose snapshot has paste events on never receives pasted text and
//! never receives bracketed-paste markers: the user's paste is reported to the
//! program as an unsolicited `OSC 5522` listing of what the selection holds,
//! and the program reads what it wants with a one-time password (the PTY
//! thread issues it). The smart paste guard therefore does not run for such a
//! pane: no text is sent, so there is nothing to guard. The program's own
//! read is what the user's `kitty_clipboard_read` policy governs.
//!
//! Every paste action is a paste event while the mode is on: the paste
//! binding and `PasteUnsafe`, the Edit menu, the context menu and the Paste
//! key (which the windowing layer injects as text), and the middle-click paste
//! of PRIMARY. The paste is for a *source* pane, the one the user pasted
//! into, and, when its tab has broadcast input on, for every other running
//! pane of the tab as well. Each of those panes decides by its own mode: a
//! pane with the mode on is told of the paste, a pane without it is sent the
//! text as always, so one paste can need both a listing and the text.
//!
//! With `[security] kitty_clipboard_read = "off"` a paste is never a paste
//! event: the program could not read any of the data it was told about, so the
//! user's paste would simply be lost. Such a pane is sent the text exactly as
//! if it did not have the mode (bracketed paste per `?2004`, the paste guard
//! per its rules). The policy is read when the paste happens, from the config
//! the GUI holds, and the PTY thread still answers a read `EPERM` regardless.
//!
//! [`PasteDelivery`] is that decision; [`request_paste_reads`] asks for the
//! reads it calls for, and [`begin_injected_paste_events`] does the same for a
//! paste whose text the windowing layer has already read.

use freminal_common::buffer_states::kitty_clipboard::ClipboardLocation;
use freminal_common::buffer_states::modes::paste_events::PasteEvents;
use freminal_common::config::KittyClipboardReadPolicy;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_windowing::ReadToken;

use super::actions::paste_destinations;
use super::panes::PaneId;
use super::tabs::Tab;
use super::view_state::{PasteAudience, PasteGuardMode};
use super::window::PerWindowState;

/// Whether a paste still has text to send to some pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextPaste {
    /// At least one destination takes text.
    Wanted,
    /// Every destination has paste events on: the clipboard's text is never
    /// needed.
    NotWanted,
}

/// Whether a paste is reported to a pane with the snapshot `snap` as a paste
/// event instead of being sent as text: the program turned the mode on, and
/// the user's policy lets it read what it is told about.
pub(super) fn pane_is_told_of_paste(
    snap: &TerminalSnapshot,
    read_policy: KittyClipboardReadPolicy,
) -> bool {
    snap.paste_events == PasteEvents::Enabled && read_policy != KittyClipboardReadPolicy::Off
}

/// The two reads a paste action can need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PasteRead {
    /// The selection's text, for the panes that take text.
    Text,
    /// The selection's list of MIME types, for the panes with paste events.
    MimeList,
}

/// What a paste into `source` sends to each pane it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PasteDelivery {
    /// The panes to tell of the paste, because their mode is on.
    pub(super) event_panes: Vec<PaneId>,
    /// Whether any other pane is to be sent the text.
    pub(super) text: TextPaste,
}

impl PasteDelivery {
    /// The delivery that sends text only: what a paste does without the mode.
    const fn text_only() -> Self {
        Self {
            event_panes: Vec::new(),
            text: TextPaste::Wanted,
        }
    }

    /// The panes the text of this paste is not sent to, because they are told
    /// of it as an event.
    pub(super) fn audience(&self) -> PasteAudience {
        PasteAudience::except_told(self.event_panes.clone())
    }

    /// Decide the delivery of a paste into `source` of `tab`, from the
    /// current snapshot of each destination.
    ///
    /// A source whose child has ended gets the text path, which is where a
    /// paste into a held pane closes it: there is nobody to tell.
    pub(super) fn plan(tab: &Tab, source: PaneId, read_policy: KittyClipboardReadPolicy) -> Self {
        let destinations = paste_destinations(tab, source);
        if destinations
            .first()
            .is_none_or(|first| !first.life.takes_broadcast_input())
        {
            return Self::text_only();
        }
        let mut event_panes = Vec::new();
        let mut text = TextPaste::NotWanted;
        for pane in destinations {
            if pane_is_told_of_paste(&pane.arc_swap.load(), read_policy) {
                event_panes.push(pane.id);
            } else {
                text = TextPaste::Wanted;
            }
        }
        Self { event_panes, text }
    }
}

/// The delivery of a paste into `source`, from whichever tab holds it.
fn delivery_for(
    win: &PerWindowState,
    source: PaneId,
    read_policy: KittyClipboardReadPolicy,
) -> PasteDelivery {
    win.tabs
        .iter()
        .find(|tab| tab.pane_tree.find(source).is_some())
        .map_or_else(PasteDelivery::text_only, |tab| {
            PasteDelivery::plan(tab, source, read_policy)
        })
}

/// Ask for the reads a paste action into `source` needs.
///
/// `request` starts a read of the kind named and returns its token; the
/// selection it reads is the caller's (the clipboard for a binding, PRIMARY for
/// a middle click) and `location` names the same one for the paste event. The
/// list is read for the panes whose mode is on and the text for the rest, each
/// only when some pane needs it: with the mode on everywhere the clipboard's
/// text is not read at all.
pub(super) fn request_paste_reads(
    win: &mut PerWindowState,
    source: PaneId,
    guard_mode: PasteGuardMode,
    read_policy: KittyClipboardReadPolicy,
    location: ClipboardLocation,
    mut request: impl FnMut(PasteRead) -> ReadToken,
) {
    let delivery = delivery_for(win, source, read_policy);
    if !delivery.event_panes.is_empty() {
        let token = request(PasteRead::MimeList);
        win.clipboard_reads
            .track_paste_event(token, delivery.event_panes.clone(), location);
    }
    if delivery.text == TextPaste::Wanted {
        let token = request(PasteRead::Text);
        win.clipboard_reads
            .track_paste(token, source, guard_mode, delivery.audience());
    }
}

/// Tell the panes of the active pane's paste that have paste events on, for a
/// paste whose text the windowing layer already read from the clipboard.
///
/// `request_list` starts the read of the clipboard's list of types and returns
/// its token. The text is no longer needed when every pane has the mode on;
/// the answer says so.
pub(super) fn begin_injected_paste_events(
    win: &mut PerWindowState,
    read_policy: KittyClipboardReadPolicy,
    request_list: impl FnOnce() -> ReadToken,
) -> (TextPaste, PasteAudience) {
    let source = win.tabs.active_tab().active_pane;
    let delivery = delivery_for(win, source, read_policy);
    if !delivery.event_panes.is_empty() {
        let token = request_list();
        win.clipboard_reads.track_paste_event(
            token,
            delivery.event_panes.clone(),
            ClipboardLocation::Clipboard,
        );
    }
    (delivery.text, delivery.audience())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crossbeam_channel::Receiver;
    use freminal_common::buffer_states::modes::rl_bracket::RlBracket;
    use freminal_common::config::Config;
    use freminal_terminal_emulator::io::{GuiReply, InputEvent};
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::{ReadOutcome, WindowId};

    use super::*;
    use crate::gui::FreminalGui;
    use crate::gui::clipboard_reads::begin_middle_click_paste;
    use crate::gui::clipboard_reads::{ReadCompletion, complete_clipboard_read};
    use crate::gui::panes::{PaneIdGenerator, PaneLife, SplitDirection};
    use crate::gui::test_support::{gui_with_windows, pane_with_input_rx};

    fn snapshot(events: PasteEvents) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.paste_events = events;
        snap.bracketed_paste = RlBracket::Enabled;
        snap
    }

    /// A window with one tab of three panes: `source` (the active pane),
    /// `events` and `plain`, with the paste-events mode as given for each.
    struct Fixture {
        win: PerWindowState,
        source: (PaneId, Receiver<InputEvent>),
        events: (PaneId, Receiver<InputEvent>),
        plain: (PaneId, Receiver<InputEvent>),
    }

    impl Fixture {
        fn new(source_mode: PasteEvents) -> Self {
            let (mut gui, mut windows) = gui_with_windows(&Config::default(), &[1]);
            let mut win = gui
                .windows
                .remove(&WindowId::for_test(1))
                .unwrap_or_else(|| panic!("window 1 exists"));
            let (source_id, source_rx) = windows
                .remove(0)
                .into_iter()
                .next()
                .unwrap_or_else(|| panic!("a pane"));
            let tab = win.tabs.active_tab_mut();
            if let Some(pane) = tab.pane_tree.find(source_id) {
                pane.arc_swap.store(Arc::new(snapshot(source_mode)));
            }
            let mut ids = PaneIdGenerator::new(100);
            let mut add = |mode: PasteEvents| {
                let id = ids.next_id();
                let (pane, rx) = pane_with_input_rx(id, snapshot(mode));
                if let Err(e) =
                    tab.pane_tree
                        .split_with_id(source_id, SplitDirection::Horizontal, pane)
                {
                    panic!("split: {e}");
                }
                (id, rx)
            };
            let events = add(PasteEvents::Enabled);
            let plain = add(PasteEvents::Disabled);
            Self {
                win,
                source: (source_id, source_rx),
                events,
                plain,
            }
        }

        fn set_broadcast(&mut self) {
            self.win.tabs.active_tab_mut().broadcast_input = true;
        }

        fn delivery(&self) -> PasteDelivery {
            PasteDelivery::plan(
                self.win.tabs.active_tab(),
                self.source.0,
                KittyClipboardReadPolicy::Ask,
            )
        }
    }

    fn pane_events(rx: &Receiver<InputEvent>) -> Vec<InputEvent> {
        rx.try_iter().collect()
    }

    // ── the plan ────────────────────────────────────────────────────────────

    #[test]
    fn a_source_with_the_mode_on_is_told_and_gets_no_text() {
        let f = Fixture::new(PasteEvents::Enabled);
        assert_eq!(
            f.delivery(),
            PasteDelivery {
                event_panes: vec![f.source.0],
                text: TextPaste::NotWanted
            }
        );
    }

    #[test]
    fn a_source_without_the_mode_is_sent_text_as_always() {
        let f = Fixture::new(PasteEvents::Disabled);
        assert_eq!(f.delivery(), PasteDelivery::text_only());
    }

    #[test]
    fn broadcast_lets_each_pane_decide_by_its_own_mode() {
        let mut f = Fixture::new(PasteEvents::Disabled);
        f.set_broadcast();
        let delivery = f.delivery();
        assert_eq!(delivery.event_panes, vec![f.events.0]);
        assert_eq!(delivery.text, TextPaste::Wanted, "the other two take text");

        let mut f = Fixture::new(PasteEvents::Enabled);
        f.set_broadcast();
        let delivery = f.delivery();
        assert_eq!(delivery.event_panes, vec![f.source.0, f.events.0]);
        assert_eq!(delivery.text, TextPaste::Wanted, "`plain` takes text");
    }

    #[test]
    fn broadcast_with_the_mode_on_everywhere_wants_no_text() {
        let mut f = Fixture::new(PasteEvents::Enabled);
        f.set_broadcast();
        if let Some(pane) = f.win.tabs.active_tab().pane_tree.find(f.plain.0) {
            pane.arc_swap
                .store(Arc::new(snapshot(PasteEvents::Enabled)));
        }
        let delivery = f.delivery();
        assert_eq!(delivery.event_panes.len(), 3);
        assert_eq!(delivery.text, TextPaste::NotWanted);
    }

    #[test]
    fn a_held_source_takes_the_text_path_so_the_paste_can_close_it() {
        let mut f = Fixture::new(PasteEvents::Enabled);
        let source = f.source.0;
        if let Some(pane) = f.win.tabs.active_tab_mut().pane_tree.find_mut(source) {
            pane.life = PaneLife::Held;
        }
        assert_eq!(f.delivery(), PasteDelivery::text_only());
    }

    #[test]
    fn a_pane_of_another_tab_or_a_missing_source_gets_the_text_path() {
        let f = Fixture::new(PasteEvents::Enabled);
        let gone = PaneIdGenerator::new(900).next_id();
        assert_eq!(
            PasteDelivery::plan(f.win.tabs.active_tab(), gone, KittyClipboardReadPolicy::Ask),
            PasteDelivery::text_only()
        );
    }

    // ── the reads a paste action asks for ───────────────────────────────────

    /// A request closure that hands out tokens 1, 2, ... and records the
    /// kind of each.
    fn recording(log: &mut Vec<PasteRead>) -> impl FnMut(PasteRead) -> ReadToken + '_ {
        move |read| {
            log.push(read);
            ReadToken(u64::try_from(log.len()).unwrap_or(0))
        }
    }

    #[test]
    fn with_the_mode_on_a_paste_reads_the_list_and_never_the_text() {
        let mut f = Fixture::new(PasteEvents::Enabled);
        let mut asked = Vec::new();
        request_paste_reads(
            &mut f.win,
            f.source.0,
            PasteGuardMode::Enforced,
            KittyClipboardReadPolicy::Ask,
            ClipboardLocation::Clipboard,
            recording(&mut asked),
        );
        assert_eq!(asked, vec![PasteRead::MimeList]);
    }

    #[test]
    fn without_the_mode_a_paste_reads_the_text_and_never_the_list() {
        let mut f = Fixture::new(PasteEvents::Disabled);
        let mut asked = Vec::new();
        request_paste_reads(
            &mut f.win,
            f.source.0,
            PasteGuardMode::Bypassed,
            KittyClipboardReadPolicy::Ask,
            ClipboardLocation::Clipboard,
            recording(&mut asked),
        );
        assert_eq!(asked, vec![PasteRead::Text]);
    }

    #[test]
    fn a_mixed_broadcast_paste_reads_both() {
        let mut f = Fixture::new(PasteEvents::Disabled);
        f.set_broadcast();
        let mut asked = Vec::new();
        request_paste_reads(
            &mut f.win,
            f.source.0,
            PasteGuardMode::Enforced,
            KittyClipboardReadPolicy::Ask,
            ClipboardLocation::Clipboard,
            recording(&mut asked),
        );
        assert_eq!(asked, vec![PasteRead::MimeList, PasteRead::Text]);
    }

    /// The paste event each pane received, if any, as (location, names).
    fn pasted_events(rx: &Receiver<InputEvent>) -> Vec<(ClipboardLocation, Vec<String>)> {
        pane_events(rx)
            .into_iter()
            .filter_map(|event| match event {
                InputEvent::Reply(GuiReply::KittyPasteEvent { location, listing }) => {
                    Some((location, listing.names().to_vec()))
                }
                _ => None,
            })
            .collect()
    }

    fn list_of(names: &[&str]) -> ReadOutcome {
        ReadOutcome::MimeList(
            names
                .iter()
                .map(|name| {
                    freminal_windowing::MimeType::new(name)
                        .unwrap_or_else(|e| panic!("{name}: {e:?}"))
                })
                .collect(),
        )
    }

    #[test]
    fn the_answered_list_becomes_a_paste_event_for_each_pane_told() {
        let mut f = Fixture::new(PasteEvents::Enabled);
        f.set_broadcast();
        let mut asked = Vec::new();
        request_paste_reads(
            &mut f.win,
            f.source.0,
            PasteGuardMode::Enforced,
            KittyClipboardReadPolicy::Ask,
            ClipboardLocation::Primary,
            recording(&mut asked),
        );
        let completion = complete_clipboard_read(
            &mut f.win,
            ReadToken(1),
            list_of(&["text/plain", "image/png"]),
            &Config::default().security,
        );
        assert_eq!(completion, ReadCompletion::NothingToShow);

        let expected = vec![(
            ClipboardLocation::Primary,
            vec!["text/plain".to_owned(), "image/png".to_owned()],
        )];
        assert_eq!(pasted_events(&f.source.1), expected);
        assert_eq!(pasted_events(&f.events.1), expected);
        assert!(
            pasted_events(&f.plain.1).is_empty(),
            "a pane without the mode is not told"
        );
    }

    #[test]
    fn an_empty_or_failed_listing_is_still_a_paste_event_with_no_types() {
        for outcome in [
            ReadOutcome::MimeList(Vec::new()),
            ReadOutcome::Empty,
            ReadOutcome::Unsupported,
            ReadOutcome::Failed(freminal_windowing::ClipboardError::TimedOut),
        ] {
            let mut f = Fixture::new(PasteEvents::Enabled);
            let mut asked = Vec::new();
            request_paste_reads(
                &mut f.win,
                f.source.0,
                PasteGuardMode::Enforced,
                KittyClipboardReadPolicy::Ask,
                ClipboardLocation::Clipboard,
                recording(&mut asked),
            );
            let _ = complete_clipboard_read(
                &mut f.win,
                ReadToken(1),
                outcome,
                &Config::default().security,
            );
            assert_eq!(
                pasted_events(&f.source.1),
                vec![(ClipboardLocation::Clipboard, Vec::new())]
            );
        }
    }

    #[test]
    fn a_pane_closed_while_the_list_was_read_gets_nothing_and_does_not_panic() {
        let mut f = Fixture::new(PasteEvents::Enabled);
        let gone = PaneIdGenerator::new(900).next_id();
        f.win.clipboard_reads.track_paste_event(
            ReadToken(5),
            vec![gone],
            ClipboardLocation::Clipboard,
        );
        let _ = complete_clipboard_read(
            &mut f.win,
            ReadToken(5),
            list_of(&["text/plain"]),
            &Config::default().security,
        );
        assert!(pane_events(&f.source.1).is_empty());
    }

    #[test]
    fn a_middle_click_on_a_pane_with_the_mode_is_a_primary_paste_event_and_runs_no_guard() {
        let mut f = Fixture::new(PasteEvents::Enabled);
        let mut asked = Vec::new();
        begin_middle_click_paste(
            &mut f.win,
            f.source.0,
            KittyClipboardReadPolicy::Ask,
            recording(&mut asked),
        );
        assert_eq!(
            asked,
            vec![PasteRead::MimeList],
            "PRIMARY's text is not read"
        );

        let completion = complete_clipboard_read(
            &mut f.win,
            ReadToken(1),
            list_of(&["text/plain"]),
            &Config::default().security,
        );

        assert_eq!(completion, ReadCompletion::NothingToShow);
        assert_eq!(
            pasted_events(&f.source.1),
            vec![(ClipboardLocation::Primary, vec!["text/plain".to_owned()])]
        );
        let queued = f
            .win
            .tabs
            .active_tab()
            .pane_tree
            .find(f.source.0)
            .map_or(1, |pane| pane.view_state.pending_pastes.len());
        assert_eq!(
            queued, 0,
            "no text is queued, so the guard has nothing to run on"
        );
        assert!(!f.win.consent.has_paste(), "no paste prompt");
    }

    #[test]
    fn a_bound_unsafe_paste_is_a_clipboard_paste_event_too() {
        let mut f = Fixture::new(PasteEvents::Enabled);
        let mut asked = Vec::new();
        request_paste_reads(
            &mut f.win,
            f.source.0,
            PasteGuardMode::Bypassed,
            KittyClipboardReadPolicy::Ask,
            ClipboardLocation::Clipboard,
            recording(&mut asked),
        );
        assert_eq!(asked, vec![PasteRead::MimeList]);
        let _ = complete_clipboard_read(
            &mut f.win,
            ReadToken(1),
            list_of(&["text/plain"]),
            &Config::default().security,
        );
        assert_eq!(
            pasted_events(&f.source.1),
            vec![(ClipboardLocation::Clipboard, vec!["text/plain".to_owned()])]
        );
    }

    // ── an injected paste ───────────────────────────────────────────────────

    #[test]
    fn an_injected_paste_into_a_pane_with_the_mode_is_told_and_drops_its_text() {
        let mut f = Fixture::new(PasteEvents::Enabled);
        let mut asked = 0;
        let (text, _audience) =
            begin_injected_paste_events(&mut f.win, KittyClipboardReadPolicy::Ask, || {
                asked += 1;
                ReadToken(7)
            });
        assert_eq!(text, TextPaste::NotWanted);
        assert_eq!(asked, 1);
        let _ = complete_clipboard_read(
            &mut f.win,
            ReadToken(7),
            list_of(&["text/plain"]),
            &Config::default().security,
        );
        assert_eq!(
            pasted_events(&f.source.1),
            vec![(ClipboardLocation::Clipboard, vec!["text/plain".to_owned()])]
        );
    }

    #[test]
    fn an_injected_paste_without_the_mode_asks_for_nothing() {
        let mut f = Fixture::new(PasteEvents::Disabled);
        let (text, audience) =
            begin_injected_paste_events(&mut f.win, KittyClipboardReadPolicy::Ask, || {
                panic!("no read is needed")
            });
        assert_eq!(text, TextPaste::Wanted);
        assert_eq!(audience, PasteAudience::everyone());
    }

    // ── text for panes without the mode ─────────────────────────────────────

    #[test]
    fn a_text_paste_is_sent_to_panes_without_the_mode_and_never_to_those_with_it() {
        let mut f = Fixture::new(PasteEvents::Disabled);
        f.set_broadcast();

        let audience = f.delivery().audience();
        FreminalGui::send_paste_to_active_pane(&mut f.win, "ls".to_owned(), &audience);

        let keys = |rx: &Receiver<InputEvent>| -> Vec<Vec<u8>> {
            rx.try_iter()
                .filter_map(|event| match event {
                    InputEvent::Key(bytes) => Some(bytes),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(keys(&f.source.1), vec![b"\x1b[200~ls\x1b[201~".to_vec()]);
        assert_eq!(keys(&f.plain.1), vec![b"\x1b[200~ls\x1b[201~".to_vec()]);
        assert!(
            keys(&f.events.1).is_empty(),
            "no text and no bracketed paste for a pane with paste events"
        );
    }

    #[test]
    fn a_pane_with_the_mode_on_gets_no_bracketed_paste_markers() {
        let mut f = Fixture::new(PasteEvents::Enabled);

        let audience = f.delivery().audience();
        FreminalGui::send_paste_to_active_pane(&mut f.win, "ls".to_owned(), &audience);

        assert!(
            f.source
                .1
                .try_iter()
                .all(|event| !matches!(event, InputEvent::Key(_))),
            "neither ?2004 wrapping nor raw text"
        );
    }

    // ── a mode that changes between the plan and the delivery ───────────────

    fn keys(rx: &Receiver<InputEvent>) -> Vec<Vec<u8>> {
        rx.try_iter()
            .filter_map(|event| match event {
                InputEvent::Key(bytes) => Some(bytes),
                _ => None,
            })
            .collect()
    }

    /// The program in `id` turns paste events on.
    fn turn_mode_on(f: &Fixture, id: PaneId) {
        if let Some(pane) = f.win.tabs.active_tab().pane_tree.find(id) {
            pane.arc_swap
                .store(Arc::new(snapshot(PasteEvents::Enabled)));
        }
    }

    #[test]
    fn a_paste_planned_as_text_is_still_text_when_the_mode_comes_on_before_delivery() {
        let mut f = Fixture::new(PasteEvents::Disabled);
        let audience = f.delivery().audience();
        assert!(audience.takes_text(f.source.0), "planned as text");

        turn_mode_on(&f, f.source.0);
        FreminalGui::send_paste_to_active_pane(&mut f.win, "ls".to_owned(), &audience);

        assert_eq!(
            keys(&f.source.1),
            vec![b"\x1b[200~ls\x1b[201~".to_vec()],
            "the text the plan promised is delivered, not dropped"
        );
    }

    #[test]
    fn a_pane_told_of_a_paste_gets_no_text_even_if_the_mode_goes_off_before_delivery() {
        let mut f = Fixture::new(PasteEvents::Enabled);
        let audience = f.delivery().audience();
        assert!(!audience.takes_text(f.source.0), "planned as an event");

        if let Some(pane) = f.win.tabs.active_tab().pane_tree.find(f.source.0) {
            pane.arc_swap
                .store(Arc::new(snapshot(PasteEvents::Disabled)));
        }
        FreminalGui::send_paste_to_active_pane(&mut f.win, "ls".to_owned(), &audience);

        assert!(keys(&f.source.1).is_empty(), "told once, not sent text too");
    }

    #[test]
    fn a_requested_paste_keeps_its_plan_through_the_read_and_the_drain() {
        let mut f = Fixture::new(PasteEvents::Disabled);
        let mut asked = Vec::new();
        request_paste_reads(
            &mut f.win,
            f.source.0,
            PasteGuardMode::Bypassed,
            KittyClipboardReadPolicy::Ask,
            ClipboardLocation::Clipboard,
            recording(&mut asked),
        );
        assert_eq!(asked, vec![PasteRead::Text]);
        let _ = complete_clipboard_read(
            &mut f.win,
            ReadToken(1),
            ReadOutcome::Text("ls".to_owned()),
            &Config::default().security,
        );

        // The program turns the mode on while the read was in flight.
        turn_mode_on(&f, f.source.0);

        // What the frame drain does with the queued paste.
        let Some(pending) = f.win.take_pending_paste() else {
            panic!("the finished read queued a paste");
        };
        FreminalGui::send_paste_to_active_pane(&mut f.win, pending.text, &pending.audience);
        assert_eq!(keys(&f.source.1), vec![b"\x1b[200~ls\x1b[201~".to_vec()]);
    }

    #[test]
    fn an_injected_paste_planned_as_text_survives_the_mode_coming_on() {
        let mut f = Fixture::new(PasteEvents::Disabled);
        let (text, audience) =
            begin_injected_paste_events(&mut f.win, KittyClipboardReadPolicy::Ask, || {
                panic!("no list is needed")
            });
        assert_eq!(text, TextPaste::Wanted);

        turn_mode_on(&f, f.source.0);
        FreminalGui::send_paste_to_active_pane(&mut f.win, "ls".to_owned(), &audience);
        assert_eq!(keys(&f.source.1), vec![b"\x1b[200~ls\x1b[201~".to_vec()]);
    }

    // ── reads switched off ──────────────────────────────────────────────────

    const OFF: KittyClipboardReadPolicy = KittyClipboardReadPolicy::Off;

    #[test]
    fn with_reads_off_a_pane_with_the_mode_is_sent_text_like_any_other() {
        let f = Fixture::new(PasteEvents::Enabled);
        assert_eq!(
            PasteDelivery::plan(f.win.tabs.active_tab(), f.source.0, OFF),
            PasteDelivery::text_only()
        );
    }

    #[test]
    fn with_reads_off_a_paste_reads_the_text_and_never_the_list() {
        let mut f = Fixture::new(PasteEvents::Enabled);
        let mut asked = Vec::new();
        request_paste_reads(
            &mut f.win,
            f.source.0,
            PasteGuardMode::Enforced,
            OFF,
            ClipboardLocation::Clipboard,
            recording(&mut asked),
        );
        assert_eq!(asked, vec![PasteRead::Text]);

        let mut asked = Vec::new();
        begin_middle_click_paste(&mut f.win, f.source.0, OFF, recording(&mut asked));
        assert_eq!(asked, vec![PasteRead::Text], "a middle click too");
    }

    #[test]
    fn with_reads_off_an_injected_paste_keeps_its_text_and_asks_for_no_list() {
        let mut f = Fixture::new(PasteEvents::Enabled);
        let (text, _audience) =
            begin_injected_paste_events(&mut f.win, OFF, || panic!("no list is read"));
        assert_eq!(text, TextPaste::Wanted);
    }

    #[test]
    fn with_reads_off_every_pane_gets_the_text_in_a_mixed_broadcast() {
        let mut f = Fixture::new(PasteEvents::Enabled);
        f.set_broadcast();
        let delivery = PasteDelivery::plan(f.win.tabs.active_tab(), f.source.0, OFF);
        assert_eq!(delivery.event_panes, Vec::<PaneId>::new());
        assert_eq!(delivery.text, TextPaste::Wanted);

        let audience = delivery.audience();
        FreminalGui::send_paste_to_active_pane(&mut f.win, "ls".to_owned(), &audience);

        let keys = |rx: &Receiver<InputEvent>| -> Vec<Vec<u8>> {
            rx.try_iter()
                .filter_map(|event| match event {
                    InputEvent::Key(bytes) => Some(bytes),
                    _ => None,
                })
                .collect()
        };
        let bracketed = vec![b"\x1b[200~ls\x1b[201~".to_vec()];
        assert_eq!(keys(&f.source.1), bracketed, "the pane with the mode");
        assert_eq!(keys(&f.events.1), bracketed, "the other pane with the mode");
        assert_eq!(keys(&f.plain.1), bracketed, "the pane without it");
    }

    #[test]
    fn the_policy_is_what_turns_a_pane_with_the_mode_into_an_event_pane() {
        let snap = snapshot(PasteEvents::Enabled);
        assert!(pane_is_told_of_paste(&snap, KittyClipboardReadPolicy::Ask));
        assert!(!pane_is_told_of_paste(&snap, OFF));
        let off_mode = snapshot(PasteEvents::Disabled);
        assert!(!pane_is_told_of_paste(
            &off_mode,
            KittyClipboardReadPolicy::Ask
        ));
    }
}
