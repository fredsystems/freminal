// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The ledger of what the emulator asked the fake GUI and what it replied,
//! and the oracles that judge it. Pure: it holds no emulator, so each oracle
//! has a unit test that feeds it a hand-made violation.
//!
//! What is asserted, after every operation of a session:
//!
//! - **No read before a licence.** A fixture entry is not consumed and no
//!   image is stored by an operation that carried no licence (the policy is
//!   not `allow`, the pane holds no grant, and no allow answer was delivered).
//! - **One settlement per request.** At most one image request waits; the
//!   output is held exactly while one does; a withdrawal names a request that
//!   was asked and not yet answered; an answer settles its request once.
//! - **Uniform refusals.** Every refusal reply is the failed-open reply for
//!   its id, never `EBUSY`; `q=2` silences every reply to its command and
//!   `q=1` every success.
//! - **One notice per pane**, and none until a transmission (not a query) was
//!   sent.
//! - **No path in a `Debug` string** of any window command.

use freminal_common::buffer_states::consent::{ConsentId, ConsentProtocol};
use freminal_common::buffer_states::window_manipulation::WindowManipulation;
use freminal_terminal_emulator::terminal_handler::InputHold;
use std::collections::HashMap;
use std::fmt;

/// The reply a command that names a host medium gets whenever it is refused or
/// cannot be read, after the `i=` key.
const FAILED_OPEN: &str = "EBADF:Failed to read image file";

/// Whether an operation could lawfully make the terminal read a host medium.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Licence {
    /// The policy was `allow`, the pane held a grant, or an allow answer was
    /// delivered during the operation.
    Open,
    /// None of those: every host medium must have been refused or kept.
    Closed,
    /// One request was allowed, this once, during the operation: only the
    /// command that request kept may read. Any other command released in the
    /// same operation is unlicensed.
    Once,
}

/// What an operation did to the host media and the image store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reads {
    /// Nothing was consumed and no image was stored.
    None,
    /// What one command's read leaves: an entry gone, an image stored.
    One,
    /// More than one command read: two entries went away, or two images were
    /// stored.
    Many,
}

/// How a command was issued: what its replies may say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    /// A transmission (`a=t`, `a=T`).
    Transmission,
    /// A query (`a=q`).
    Query,
    /// A feature query (`a=q` with `e=`), whose `OK` reply lists the host
    /// media only when they are offered.
    FeatureQuery,
}

/// What the harness knows of one command it sent.
#[derive(Debug, Clone, Copy)]
struct Issued {
    quiet: u8,
    sent: Sent,
}

/// An oracle failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// A request for something other than an image file was asked.
    WrongProtocol,
    /// The emulator asked with an id it had asked with before.
    IdReused(ConsentId),
    /// A second request was asked while one waited.
    TwoWaiting(ConsentId),
    /// A withdrawal named a request that was not waiting.
    WithdrawNotWaiting(ConsentId),
    /// The output is held, or is not, contrary to whether a request waits.
    HoldDisagrees {
        /// Whether the ledger has a waiting request.
        waiting: bool,
        /// What the handler reports.
        hold: InputHold,
    },
    /// The idle deadline is armed, or is not, contrary to whether a request
    /// waits.
    DeadlineDisagrees {
        /// Whether the ledger has a waiting request.
        waiting: bool,
    },
    /// A request still waits after an operation that must have settled it.
    StillWaiting,
    /// A host medium was read, or an image stored, with no licence.
    ReadWithoutLicence,
    /// An allow that covers one request was used by more than one command.
    LicenceLeaked,
    /// A feature query listed the host media while they were not offered.
    HostMediaAdvertised(u32),
    /// A feature query left the host media out while they were offered.
    HostMediaWithheld(u32),
    /// A reply was `EBUSY`.
    Busy,
    /// A reply names an id the harness never sent.
    UnknownReplyId(u32),
    /// A reply the command's `q=` silences.
    QuietBroken(u32),
    /// A refusal that is not the failed-open reply byte for byte.
    RefusalNotUniform(String),
    /// A reply that is not a failed open, from an operation with no licence.
    ReplyWithoutLicence(String),
    /// A second refusal notice.
    SecondNotice,
    /// A refusal notice before any transmission was sent.
    NoticeForAQuery,
    /// An answer to a request that was not waiting changed something.
    StaleAnswerActed,
    /// Output the program wrote is still held back after its end.
    DeferredLeft,
    /// A window command's `Debug` carries a path.
    PathInDebug(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "host media consent oracle: {self:?}")
    }
}

/// The ledger of one session.
#[derive(Debug, Default)]
pub struct Ledger {
    waiting: Vec<ConsentId>,
    settled: Vec<ConsentId>,
    issued: HashMap<u32, Issued>,
    transmissions: usize,
    notices: usize,
    /// Text that must not appear in any `Debug` string: the path, the name,
    /// and their base64.
    needles: Vec<String>,
}

impl Ledger {
    /// A ledger that rejects any `Debug` string holding one of `needles`.
    #[must_use]
    pub fn new(needles: Vec<String>) -> Self {
        Self {
            needles,
            ..Self::default()
        }
    }

    /// Record that command `id` was sent, with quiet level `quiet`.
    pub fn issue(&mut self, id: u32, quiet: u8, sent: Sent) {
        if sent == Sent::Transmission {
            self.transmissions += 1;
        }
        self.issued.insert(id, Issued { quiet, sent });
    }

    /// The request that waits, if any.
    #[must_use]
    pub fn waiting(&self) -> Option<ConsentId> {
        self.waiting.first().copied()
    }

    /// A request that was asked and answered or withdrawn, if any.
    #[must_use]
    pub fn settled(&self) -> Option<ConsentId> {
        self.settled.last().copied()
    }

    /// Whether any request waits.
    #[must_use]
    pub const fn is_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// The user answered `id`: it is settled.
    pub fn answered(&mut self, id: ConsentId) {
        if let Some(index) = self.waiting.iter().position(|waiting| *waiting == id) {
            self.waiting.remove(index);
            self.settled.push(id);
        }
    }

    /// Judge the window commands one operation produced.
    ///
    /// # Errors
    ///
    /// The first oracle that fails.
    pub fn observe(&mut self, commands: &[WindowManipulation]) -> Result<(), Failure> {
        for command in commands {
            let text = format!("{command:?}");
            if let Some(needle) = self.needles.iter().find(|needle| text.contains(*needle)) {
                return Err(Failure::PathInDebug(needle.clone()));
            }
            match command {
                WindowManipulation::RequestConsent { id, protocol, .. } => {
                    if !matches!(protocol, ConsentProtocol::ImageFile { .. }) {
                        return Err(Failure::WrongProtocol);
                    }
                    if self.settled.contains(id) || self.waiting.contains(id) {
                        return Err(Failure::IdReused(*id));
                    }
                    if !self.waiting.is_empty() {
                        return Err(Failure::TwoWaiting(*id));
                    }
                    self.waiting.push(*id);
                }
                WindowManipulation::WithdrawConsent(id) => {
                    let Some(index) = self.waiting.iter().position(|waiting| waiting == id) else {
                        return Err(Failure::WithdrawNotWaiting(*id));
                    };
                    self.waiting.remove(index);
                    self.settled.push(*id);
                }
                WindowManipulation::KittyFileImagesRefused(_) => {
                    if self.notices > 0 {
                        return Err(Failure::SecondNotice);
                    }
                    if self.transmissions == 0 {
                        return Err(Failure::NoticeForAQuery);
                    }
                    self.notices += 1;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The output is held exactly while a request waits, and the idle deadline
    /// is armed exactly then.
    ///
    /// # Errors
    ///
    /// [`Failure::HoldDisagrees`] or [`Failure::DeadlineDisagrees`].
    pub fn check_hold(&self, hold: InputHold, deadline_armed: bool) -> Result<(), Failure> {
        let waiting = self.is_waiting();
        if (hold == InputHold::Held) != waiting {
            return Err(Failure::HoldDisagrees { waiting, hold });
        }
        if deadline_armed != waiting {
            return Err(Failure::DeadlineDisagrees { waiting });
        }
        Ok(())
    }

    /// After an operation that settles any request (a lapse, the program
    /// ending, a policy that no longer asks), none may wait.
    ///
    /// # Errors
    ///
    /// [`Failure::StillWaiting`].
    pub const fn check_settled(&self) -> Result<(), Failure> {
        if self.is_waiting() {
            Err(Failure::StillWaiting)
        } else {
            Ok(())
        }
    }

    /// After an operation that refuses the request that waited (`before`), that
    /// request is no longer waiting. Output held behind it may have run and
    /// asked about a later command, so another request may wait now.
    ///
    /// # Errors
    ///
    /// [`Failure::StillWaiting`].
    pub fn check_settled_since(&self, before: Option<ConsentId>) -> Result<(), Failure> {
        match before {
            Some(id) if self.waiting.contains(&id) => Err(Failure::StillWaiting),
            _ => Ok(()),
        }
    }

    /// Nothing is read or stored by an operation with no licence.
    ///
    /// # Errors
    ///
    /// [`Failure::ReadWithoutLicence`].
    pub const fn check_reads(licence: Licence, reads: Reads) -> Result<(), Failure> {
        match (licence, reads) {
            (Licence::Closed, Reads::One | Reads::Many) => Err(Failure::ReadWithoutLicence),
            (Licence::Once, Reads::Many) => Err(Failure::LicenceLeaked),
            _ => Ok(()),
        }
    }

    /// Judge the bytes written back to the program during one operation.
    ///
    /// # Errors
    ///
    /// The first oracle that fails.
    pub fn check_replies(&self, bytes: &[u8], licence: Licence) -> Result<(), Failure> {
        if bytes.windows(5).any(|window| window == b"EBUSY") {
            return Err(Failure::Busy);
        }
        let mut successes = 0_u32;
        for body in graphics_replies(bytes) {
            let (id, message) = split_reply(&body)?;
            let Some(issued) = self.issued.get(&id) else {
                return Err(Failure::UnknownReplyId(id));
            };
            if issued.sent == Sent::FeatureQuery {
                // A feature query reads nothing: its `OK` is judged by
                // `check_feature_replies`, not by the licence.
                if issued.quiet == 2 || issued.quiet == 1 {
                    return Err(Failure::QuietBroken(id));
                }
                continue;
            }
            if issued.quiet == 2 || (issued.quiet == 1 && message == "OK") {
                return Err(Failure::QuietBroken(id));
            }
            if message.starts_with("EBADF") && message != FAILED_OPEN {
                return Err(Failure::RefusalNotUniform(message.to_owned()));
            }
            if licence == Licence::Closed && message != FAILED_OPEN {
                return Err(Failure::ReplyWithoutLicence(message.to_owned()));
            }
            if message != FAILED_OPEN {
                successes += 1;
            }
        }
        if licence == Licence::Once && successes > 1 {
            return Err(Failure::LicenceLeaked);
        }
        Ok(())
    }

    /// Judge the feature-query replies in `bytes`: each lists the host media
    /// (a `t=` key) exactly when they are `offered`.
    ///
    /// # Errors
    ///
    /// [`Failure::HostMediaAdvertised`] or [`Failure::HostMediaWithheld`].
    pub fn check_feature_replies(&self, bytes: &[u8], offered: MediaOffer) -> Result<(), Failure> {
        for body in graphics_replies(bytes) {
            let (id, message) = split_reply(&body)?;
            let is_feature = self
                .issued
                .get(&id)
                .is_some_and(|issued| issued.sent == Sent::FeatureQuery);
            if !is_feature || message != "OK" {
                continue;
            }
            let listed = body
                .split(';')
                .next()
                .is_some_and(|keys| keys.split(',').any(|key| key.starts_with("t=")));
            match (offered, listed) {
                (MediaOffer::Withheld, true) => return Err(Failure::HostMediaAdvertised(id)),
                (MediaOffer::Offered, false) => return Err(Failure::HostMediaWithheld(id)),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Whether the host media are offered to the program at this moment: the
/// policy is `allow`, or the pane holds a grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaOffer {
    /// Offered.
    Offered,
    /// Withheld.
    Withheld,
}

/// The bodies (between `ESC _ G` and `ESC \`) of every graphics reply in
/// `bytes`.
fn graphics_replies(bytes: &[u8]) -> Vec<String> {
    const OPEN: &[u8] = b"\x1b_G";
    const CLOSE: &[u8] = b"\x1b\\";
    let mut out = Vec::new();
    let mut rest = bytes;
    while let Some(start) = find(rest, OPEN) {
        let after = rest.get(start + OPEN.len()..).unwrap_or_default();
        let Some(end) = find(after, CLOSE) else {
            break;
        };
        out.push(String::from_utf8_lossy(after.get(..end).unwrap_or_default()).into_owned());
        rest = after.get(end + CLOSE.len()..).unwrap_or_default();
    }
    out
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Split `i=<id>[,<key=value>...];<message>` into its id and message.
fn split_reply(body: &str) -> Result<(u32, &str), Failure> {
    let unknown = || Failure::UnknownReplyId(0);
    let rest = body.strip_prefix("i=").ok_or_else(unknown)?;
    let (keys, message) = rest.split_once(';').ok_or_else(unknown)?;
    // A feature-query reply carries more keys after the id.
    let digits = keys.split(',').next().unwrap_or_default();
    let id = digits.parse::<u32>().map_err(|_| unknown())?;
    Ok((id, message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::consent::{
        ConsentProtocol, ImageFileMedium, SessionChoice,
    };
    use freminal_common::buffer_states::window_manipulation::ImageRefusalNotice;

    fn request(id: u64) -> WindowManipulation {
        WindowManipulation::RequestConsent {
            id: ConsentId::new(id),
            protocol: ConsentProtocol::image_file(ImageFileMedium::File, "/some/path"),
            session: SessionChoice::Offered,
        }
    }

    fn withdraw(id: u64) -> WindowManipulation {
        WindowManipulation::WithdrawConsent(ConsentId::new(id))
    }

    fn notice() -> WindowManipulation {
        WindowManipulation::KittyFileImagesRefused(ImageRefusalNotice::Blocked)
    }

    fn failed_open(id: u32) -> Vec<u8> {
        format!("\x1b_Gi={id};{FAILED_OPEN}\x1b\\").into_bytes()
    }

    fn ledger_with(ids: &[u32]) -> Ledger {
        let mut ledger = Ledger::new(vec!["SECRET".to_owned()]);
        for id in ids {
            ledger.issue(*id, 0, Sent::Transmission);
        }
        ledger
    }

    #[test]
    fn a_request_then_its_answer_then_another_is_clean() {
        let mut ledger = ledger_with(&[1]);
        assert_eq!(ledger.observe(&[request(1)]), Ok(()));
        ledger.answered(ConsentId::new(1));
        assert_eq!(ledger.observe(&[request(2)]), Ok(()));
        assert_eq!(ledger.check_hold(InputHold::Held, true), Ok(()));
    }

    #[test]
    fn a_second_waiting_request_fails() {
        let mut ledger = ledger_with(&[1]);
        assert_eq!(ledger.observe(&[request(1)]), Ok(()));
        assert_eq!(
            ledger.observe(&[request(2)]),
            Err(Failure::TwoWaiting(ConsentId::new(2)))
        );
    }

    #[test]
    fn a_reused_id_fails() {
        let mut ledger = ledger_with(&[1]);
        assert_eq!(ledger.observe(&[request(1), withdraw(1)]), Ok(()));
        assert_eq!(
            ledger.observe(&[request(1)]),
            Err(Failure::IdReused(ConsentId::new(1)))
        );
    }

    #[test]
    fn a_withdrawal_of_an_answered_or_unknown_request_fails() {
        let mut ledger = ledger_with(&[1]);
        assert_eq!(ledger.observe(&[request(1)]), Ok(()));
        ledger.answered(ConsentId::new(1));
        assert_eq!(
            ledger.observe(&[withdraw(1)]),
            Err(Failure::WithdrawNotWaiting(ConsentId::new(1)))
        );
        assert_eq!(
            ledger.observe(&[withdraw(9)]),
            Err(Failure::WithdrawNotWaiting(ConsentId::new(9)))
        );
    }

    #[test]
    fn a_request_for_another_protocol_fails() {
        let mut ledger = ledger_with(&[]);
        let other = WindowManipulation::RequestConsent {
            id: ConsentId::new(1),
            protocol: ConsentProtocol::file_send(),
            session: SessionChoice::NotOffered,
        };
        assert_eq!(ledger.observe(&[other]), Err(Failure::WrongProtocol));
    }

    #[test]
    fn a_hold_that_disagrees_with_the_waiting_request_fails() {
        let mut ledger = ledger_with(&[1]);
        assert_eq!(
            ledger.check_hold(InputHold::Held, false),
            Err(Failure::HoldDisagrees {
                waiting: false,
                hold: InputHold::Held
            })
        );
        assert_eq!(ledger.observe(&[request(1)]), Ok(()));
        assert_eq!(
            ledger.check_hold(InputHold::Flowing, true),
            Err(Failure::HoldDisagrees {
                waiting: true,
                hold: InputHold::Flowing
            })
        );
        assert_eq!(
            ledger.check_hold(InputHold::Held, false),
            Err(Failure::DeadlineDisagrees { waiting: true })
        );
        assert_eq!(
            ledger.check_hold(InputHold::Held, true),
            Ok(()),
            "held with a deadline is right"
        );
    }

    #[test]
    fn a_request_left_waiting_after_a_settling_operation_fails() {
        let mut ledger = ledger_with(&[1]);
        assert_eq!(ledger.check_settled(), Ok(()));
        assert_eq!(ledger.observe(&[request(1)]), Ok(()));
        assert_eq!(ledger.check_settled(), Err(Failure::StillWaiting));
    }

    #[test]
    fn the_request_that_waited_must_be_settled_but_a_later_one_may_wait() {
        let mut ledger = ledger_with(&[1, 2]);
        assert_eq!(ledger.observe(&[request(1)]), Ok(()));
        let before = ledger.waiting();
        assert_eq!(
            ledger.check_settled_since(before),
            Err(Failure::StillWaiting)
        );
        assert_eq!(ledger.observe(&[withdraw(1), request(2)]), Ok(()));
        assert_eq!(ledger.check_settled_since(before), Ok(()));
        assert_eq!(ledger.check_settled(), Err(Failure::StillWaiting));
    }

    #[test]
    fn a_read_without_a_licence_fails_and_with_one_does_not() {
        assert_eq!(
            Ledger::check_reads(Licence::Closed, Reads::One),
            Err(Failure::ReadWithoutLicence)
        );
        assert_eq!(Ledger::check_reads(Licence::Open, Reads::One), Ok(()));
        assert_eq!(Ledger::check_reads(Licence::Closed, Reads::None), Ok(()));
    }

    #[test]
    fn an_allow_that_is_used_by_two_commands_fails() {
        assert_eq!(Ledger::check_reads(Licence::Once, Reads::One), Ok(()));
        assert_eq!(
            Ledger::check_reads(Licence::Once, Reads::Many),
            Err(Failure::LicenceLeaked)
        );
        let mut ledger = ledger_with(&[]);
        ledger.issue(1, 0, Sent::Transmission);
        ledger.issue(2, 0, Sent::Transmission);
        assert_eq!(
            ledger.check_replies(b"\x1b_Gi=1;OK\x1b\\", Licence::Once),
            Ok(())
        );
        assert_eq!(
            ledger.check_replies(b"\x1b_Gi=1;OK\x1b\\\x1b_Gi=2;OK\x1b\\", Licence::Once),
            Err(Failure::LicenceLeaked)
        );
        let mut both = failed_open(2);
        both.extend(b"\x1b_Gi=1;OK\x1b\\");
        assert_eq!(ledger.check_replies(&both, Licence::Once), Ok(()));
    }

    #[test]
    fn a_feature_reply_lists_the_host_media_only_when_they_are_offered() {
        let mut ledger = ledger_with(&[]);
        ledger.issue(5, 0, Sent::FeatureQuery);
        let listed = b"\x1b_Gi=5,e=T,t=f;OK\x1b\\";
        let plain = b"\x1b_Gi=5,e=T;OK\x1b\\";
        assert_eq!(
            ledger.check_feature_replies(listed, MediaOffer::Offered),
            Ok(())
        );
        assert_eq!(
            ledger.check_feature_replies(plain, MediaOffer::Withheld),
            Ok(())
        );
        assert_eq!(
            ledger.check_feature_replies(listed, MediaOffer::Withheld),
            Err(Failure::HostMediaAdvertised(5))
        );
        assert_eq!(
            ledger.check_feature_replies(plain, MediaOffer::Offered),
            Err(Failure::HostMediaWithheld(5))
        );
        // The licence check does not judge a feature query's `OK`.
        assert_eq!(ledger.check_replies(listed, Licence::Closed), Ok(()));
    }

    #[test]
    fn an_ebusy_reply_fails() {
        let ledger = ledger_with(&[1]);
        assert_eq!(
            ledger.check_replies(b"\x1b_Gi=1;EBUSY:later\x1b\\", Licence::Open),
            Err(Failure::Busy)
        );
    }

    #[test]
    fn a_refusal_that_differs_from_the_failed_open_reply_fails() {
        let ledger = ledger_with(&[1]);
        assert_eq!(
            ledger.check_replies(b"\x1b_Gi=1;EBADF:Not allowed\x1b\\", Licence::Open),
            Err(Failure::RefusalNotUniform("EBADF:Not allowed".to_owned()))
        );
        assert_eq!(
            ledger.check_replies(&failed_open(1), Licence::Closed),
            Ok(())
        );
    }

    #[test]
    fn a_success_or_other_error_from_an_operation_with_no_licence_fails() {
        let ledger = ledger_with(&[1]);
        assert_eq!(
            ledger.check_replies(b"\x1b_Gi=1;OK\x1b\\", Licence::Closed),
            Err(Failure::ReplyWithoutLicence("OK".to_owned()))
        );
        assert_eq!(
            ledger.check_replies(b"\x1b_Gi=1;OK\x1b\\", Licence::Open),
            Ok(())
        );
    }

    #[test]
    fn a_reply_to_an_unknown_id_fails() {
        let ledger = ledger_with(&[1]);
        assert_eq!(
            ledger.check_replies(&failed_open(7), Licence::Open),
            Err(Failure::UnknownReplyId(7))
        );
    }

    #[test]
    fn quiet_levels_silence_their_replies() {
        let mut ledger = Ledger::new(Vec::new());
        ledger.issue(1, 1, Sent::Transmission);
        ledger.issue(2, 2, Sent::Transmission);
        assert_eq!(
            ledger.check_replies(b"\x1b_Gi=1;OK\x1b\\", Licence::Open),
            Err(Failure::QuietBroken(1))
        );
        assert_eq!(
            ledger.check_replies(&failed_open(1), Licence::Open),
            Ok(()),
            "q=1 keeps errors"
        );
        assert_eq!(
            ledger.check_replies(&failed_open(2), Licence::Open),
            Err(Failure::QuietBroken(2))
        );
    }

    #[test]
    fn replies_amid_other_bytes_are_still_found() {
        let ledger = ledger_with(&[3]);
        let mut bytes = b"\x1b[?62c".to_vec();
        bytes.extend(failed_open(3));
        bytes.extend(b"\x1b[0n");
        assert_eq!(ledger.check_replies(&bytes, Licence::Closed), Ok(()));
    }

    #[test]
    fn a_second_notice_fails() {
        let mut ledger = ledger_with(&[1]);
        assert_eq!(ledger.observe(&[notice()]), Ok(()));
        assert_eq!(ledger.observe(&[notice()]), Err(Failure::SecondNotice));
    }

    #[test]
    fn a_notice_before_any_transmission_fails() {
        let mut ledger = Ledger::new(Vec::new());
        ledger.issue(1, 0, Sent::Query);
        assert_eq!(ledger.observe(&[notice()]), Err(Failure::NoticeForAQuery));
    }

    #[test]
    fn a_path_in_a_debug_string_fails() {
        let mut ledger = ledger_with(&[]);
        // `Debug` of the title text of a window command is a stand-in for any
        // command that carries the path.
        let leaking = WindowManipulation::SetTitleBarText("a SECRET path".to_owned());
        assert_eq!(
            ledger.observe(&[leaking]),
            Err(Failure::PathInDebug("SECRET".to_owned()))
        );
    }
}
