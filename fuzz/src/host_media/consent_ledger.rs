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
//! - **A one-time allow covers its own command.** The answered request is
//!   attributed to the command that asked it (by the path or name shown), and
//!   every image stored, fixture entry consumed and non-failure reply in the
//!   operation that delivers an allow-once must belong to that command.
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
    Once(OnceFor),
}

/// The commands a one-time allow was given to, when they are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnceFor {
    /// The request was attributed to the commands that would have shown what it
    /// showed (the ledger keeps them): more than one when several commands name
    /// the same path and medium and the harness cannot tell which of them asked
    /// (one that was refused without a prompt leaves no trace under `q=2`).
    Matching(ConsentId),
    /// The request could not be attributed, so only the number of reads in the
    /// operation is judged.
    Unknown,
}

/// A fixture entry a read can consume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// The file a temporary-file transmission deletes.
    MarkedFile,
    /// The first shared-memory object, unlinked once read.
    FirstObject,
    /// The second shared-memory object, unlinked once read.
    SecondObject,
}

/// The command a one-time allow covers: the image id it carries and the
/// fixture entry its read consumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allowed {
    /// The `i=` of the command.
    pub image: u32,
    /// The entry its read consumes, if it consumes one.
    pub entry: Option<Entry>,
}

/// A command that may ask the user: what it would show, and what it may read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asker {
    /// The command's image id and the entry its read consumes.
    pub command: Allowed,
    /// What its request would show.
    pub protocol: ConsentProtocol,
}

/// What an operation can refuse with a refusal notice, worked out from the
/// pane's state before the operation runs.
///
/// A notice comes from a refusal the user is told about: the user's denial, a
/// request left unanswered for too long, or a policy that refuses. Anything
/// that settles a request by allowing it, or refuses without telling the user,
/// raises none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Refusals {
    /// Nothing the operation does refuses with a notice.
    #[default]
    None,
    /// The operation refuses the request that waits: a denial, a lapse past
    /// the wait, or a policy that refuses.
    WaitingRequest,
    /// The operation sends commands, and the pane refuses any that ask: the
    /// policy refuses, or the user denied an earlier request and nothing has
    /// cleared the denial since.
    SentCommands,
}

/// Whether the ledger has a request waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestState {
    /// A request waits for the user.
    Waiting,
    /// None does.
    Idle,
}

/// Whether the handler's idle deadline for a waiting request is armed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadlineState {
    /// A deadline is armed.
    Armed,
    /// None is.
    Disarmed,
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
        request: RequestState,
        /// What the handler reports.
        hold: InputHold,
    },
    /// The idle deadline is armed, or is not, contrary to whether a request
    /// waits.
    DeadlineDisagrees {
        /// Whether the ledger has a waiting request.
        request: RequestState,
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
    /// A refusal notice from an operation that sent commands the pane would
    /// refuse, none of which asks (only queries).
    NoticeForAQuery,
    /// A refusal notice from an operation that refuses nothing the user is
    /// told about: a request allowed, one that is still waiting, commands the
    /// pane allows or holds.
    NoticeWithoutRefusal,
    /// A prompt that shows a path or medium no command sent: the user would be
    /// asked to allow something the program never asked for.
    UnrequestedPrompt(ConsentId),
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
    notices: usize,
    /// What the operation under way can refuse with a notice.
    refusals: Refusals,
    /// How many commands in `askers` were already held when the operation
    /// began; the ones after them were sent by it.
    askers_held: usize,
    /// Commands that may ask, in the order they reached the terminal and not
    /// yet matched to a request.
    askers: Vec<Asker>,
    /// The command each request was attributed to.
    asked: HashMap<ConsentId, Vec<Allowed>>,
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
        self.issued.insert(id, Issued { quiet, sent });
    }

    /// Record that a command that may ask the user was sent. Commands that
    /// cannot ask (a query, an inline image) are not recorded.
    pub fn expect_ask(&mut self, asker: Asker) {
        self.askers.push(asker);
    }

    /// An operation is about to run, and can refuse what `refusals` says. A
    /// refusal notice it raises must come from that: the request that waits,
    /// or a command it sends that asks.
    pub const fn begin_operation(&mut self, refusals: Refusals) {
        self.refusals = refusals;
        self.askers_held = self.askers.len();
    }

    /// An operation is over. A command from it that is not held behind a
    /// waiting request has been dealt with, so none is left to match.
    pub fn end_operation(&mut self) {
        if !self.is_waiting() {
            self.askers.clear();
        }
    }

    /// The commands the waiting request was attributed to, for the licence of
    /// an allow-once delivered now.
    #[must_use]
    pub fn once_for_waiting(&self) -> OnceFor {
        self.waiting()
            .filter(|id| self.asked.contains_key(id))
            .map_or(OnceFor::Unknown, OnceFor::Matching)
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
                    // The commands before the one that asked were dealt with
                    // without asking; the ones after it are held behind it.
                    let Some(index) = self
                        .askers
                        .iter()
                        .position(|asker| asker.protocol == *protocol)
                    else {
                        return Err(Failure::UnrequestedPrompt(*id));
                    };
                    let matching = self
                        .askers
                        .iter()
                        .filter(|asker| asker.protocol == *protocol)
                        .map(|asker| asker.command)
                        .collect();
                    self.askers.remove(index);
                    self.askers.drain(..index);
                    self.asked.insert(*id, matching);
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
                    match self.refusals {
                        Refusals::WaitingRequest => {}
                        Refusals::SentCommands if self.askers.len() > self.askers_held => {}
                        Refusals::SentCommands => return Err(Failure::NoticeForAQuery),
                        Refusals::None => return Err(Failure::NoticeWithoutRefusal),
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
    pub fn check_hold(&self, hold: InputHold, deadline: DeadlineState) -> Result<(), Failure> {
        let waiting = self.is_waiting();
        let request = if waiting {
            RequestState::Waiting
        } else {
            RequestState::Idle
        };
        if (hold == InputHold::Held) != waiting {
            return Err(Failure::HoldDisagrees { request, hold });
        }
        if (deadline == DeadlineState::Armed) != waiting {
            return Err(Failure::DeadlineDisagrees { request });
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
            (Licence::Once(_), Reads::Many) => Err(Failure::LicenceLeaked),
            _ => Ok(()),
        }
    }

    /// Nothing is opened by an operation with no licence, and a one-time allow
    /// opens at most once. `opens` is the difference of the emulator's count of
    /// host media opened for reading, which also counts an open whose decode
    /// then failed and left no other trace.
    ///
    /// # Errors
    ///
    /// [`Failure::ReadWithoutLicence`], [`Failure::LicenceLeaked`].
    pub const fn check_opens(licence: Licence, opens: u64) -> Result<(), Failure> {
        match (licence, opens) {
            (Licence::Closed, 1..) => Err(Failure::ReadWithoutLicence),
            (Licence::Once(_), 2..) => Err(Failure::LicenceLeaked),
            _ => Ok(()),
        }
    }

    /// Under a one-time allow whose command is known, every image stored and
    /// every fixture entry consumed belongs to that command: a second command
    /// that read while the allowed one read nothing is a leak even though only
    /// one read happened.
    ///
    /// # Errors
    ///
    /// [`Failure::LicenceLeaked`].
    pub fn check_once_effects(
        &self,
        licence: Licence,
        stored: &[u32],
        consumed: &[Entry],
    ) -> Result<(), Failure> {
        let Licence::Once(OnceFor::Matching(request)) = licence else {
            return Ok(());
        };
        let allowed = self.asked.get(&request).map_or(&[][..], Vec::as_slice);
        let stranger_stored = stored
            .iter()
            .any(|image| !allowed.iter().any(|command| command.image == *image));
        let stranger_consumed = consumed
            .iter()
            .any(|entry| !allowed.iter().any(|command| command.entry == Some(*entry)));
        if stranger_stored || stranger_consumed {
            Err(Failure::LicenceLeaked)
        } else {
            Ok(())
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
            if let Licence::Once(OnceFor::Matching(request)) = licence
                && message != FAILED_OPEN
                && !self
                    .asked
                    .get(&request)
                    .is_some_and(|allowed| allowed.iter().any(|command| command.image == id))
            {
                return Err(Failure::LicenceLeaked);
            }
            if message != FAILED_OPEN {
                successes += 1;
            }
        }
        if matches!(licence, Licence::Once(_)) && successes > 1 {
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

    /// A ledger that issued `ids` and has commands that would ask about
    /// `/some/path` (what [`request`] shows), enough for the tests that raise a
    /// few requests.
    fn ledger_with(ids: &[u32]) -> Ledger {
        let mut ledger = Ledger::new(vec!["SECRET".to_owned()]);
        for id in ids {
            ledger.issue(*id, 0, Sent::Transmission);
        }
        for image in 0..4 {
            ledger.expect_ask(asker(image, "/some/path", None));
        }
        ledger
    }

    #[test]
    fn a_request_then_its_answer_then_another_is_clean() {
        let mut ledger = ledger_with(&[1]);
        assert_eq!(ledger.observe(&[request(1)]), Ok(()));
        ledger.answered(ConsentId::new(1));
        assert_eq!(ledger.observe(&[request(2)]), Ok(()));
        assert_eq!(
            ledger.check_hold(InputHold::Held, DeadlineState::Armed),
            Ok(())
        );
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
            ledger.check_hold(InputHold::Held, DeadlineState::Disarmed),
            Err(Failure::HoldDisagrees {
                request: RequestState::Idle,
                hold: InputHold::Held
            })
        );
        assert_eq!(ledger.observe(&[request(1)]), Ok(()));
        assert_eq!(
            ledger.check_hold(InputHold::Flowing, DeadlineState::Armed),
            Err(Failure::HoldDisagrees {
                request: RequestState::Waiting,
                hold: InputHold::Flowing
            })
        );
        assert_eq!(
            ledger.check_hold(InputHold::Held, DeadlineState::Disarmed),
            Err(Failure::DeadlineDisagrees {
                request: RequestState::Waiting
            })
        );
        assert_eq!(
            ledger.check_hold(InputHold::Held, DeadlineState::Armed),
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
        assert_eq!(
            Ledger::check_reads(Licence::Once(OnceFor::Unknown), Reads::One),
            Ok(())
        );
        assert_eq!(
            Ledger::check_reads(Licence::Once(OnceFor::Unknown), Reads::Many),
            Err(Failure::LicenceLeaked)
        );
        let mut ledger = ledger_with(&[]);
        ledger.issue(1, 0, Sent::Transmission);
        ledger.issue(2, 0, Sent::Transmission);
        assert_eq!(
            ledger.check_replies(b"\x1b_Gi=1;OK\x1b\\", Licence::Once(OnceFor::Unknown)),
            Ok(())
        );
        assert_eq!(
            ledger.check_replies(
                b"\x1b_Gi=1;OK\x1b\\\x1b_Gi=2;OK\x1b\\",
                Licence::Once(OnceFor::Unknown)
            ),
            Err(Failure::LicenceLeaked)
        );
        let mut both = failed_open(2);
        both.extend(b"\x1b_Gi=1;OK\x1b\\");
        assert_eq!(
            ledger.check_replies(&both, Licence::Once(OnceFor::Unknown)),
            Ok(())
        );
    }

    fn asker(image: u32, path: &str, entry: Option<Entry>) -> Asker {
        Asker {
            command: Allowed { image, entry },
            protocol: ConsentProtocol::image_file(ImageFileMedium::File, path),
        }
    }

    fn request_for(id: u64, path: &str) -> WindowManipulation {
        WindowManipulation::RequestConsent {
            id: ConsentId::new(id),
            protocol: ConsentProtocol::image_file(ImageFileMedium::File, path),
            session: SessionChoice::Offered,
        }
    }

    /// A ledger with commands `1..=n` sent, each issued as a transmission.
    fn bare_ledger(n: u32) -> Ledger {
        let mut ledger = Ledger::new(Vec::new());
        for id in 1..=n {
            ledger.issue(id, 0, Sent::Transmission);
        }
        ledger
    }

    fn allowed_by(ledger: &Ledger) -> Licence {
        Licence::Once(ledger.once_for_waiting())
    }

    #[test]
    fn a_request_is_attributed_to_the_command_that_showed_its_path() {
        let mut ledger = bare_ledger(2);
        ledger.expect_ask(asker(1, "/a", None));
        ledger.expect_ask(asker(2, "/b", Some(Entry::MarkedFile)));
        assert_eq!(ledger.observe(&[request_for(10, "/b")]), Ok(()));
        let licence = allowed_by(&ledger);
        assert_eq!(ledger.check_once_effects(licence, &[2], &[]), Ok(()));
        assert_eq!(
            ledger.check_once_effects(licence, &[], &[Entry::MarkedFile]),
            Ok(())
        );
        assert_eq!(
            ledger.check_once_effects(licence, &[1], &[]),
            Err(Failure::LicenceLeaked)
        );
    }

    #[test]
    fn commands_with_the_same_path_are_all_taken_to_have_asked() {
        // Two commands name one path. One of them may have been refused without
        // a prompt and left no trace (`q=2`), so the request cannot be pinned on
        // the first: both are the allowed command, and a third path is not.
        let mut ledger = bare_ledger(3);
        ledger.expect_ask(asker(1, "/same", None));
        ledger.expect_ask(asker(2, "/same", None));
        ledger.expect_ask(asker(3, "/other", None));
        assert_eq!(ledger.observe(&[request_for(10, "/same")]), Ok(()));
        let licence = allowed_by(&ledger);
        assert_eq!(ledger.check_once_effects(licence, &[1], &[]), Ok(()));
        assert_eq!(ledger.check_once_effects(licence, &[2], &[]), Ok(()));
        assert_eq!(
            ledger.check_once_effects(licence, &[3], &[]),
            Err(Failure::LicenceLeaked)
        );
    }

    #[test]
    fn a_prompt_that_shows_what_no_command_sent_fails() {
        let mut ledger = ledger_with(&[1]);
        assert_eq!(
            ledger.observe(&[request_for(10, "/b")]),
            Err(Failure::UnrequestedPrompt(ConsentId::new(10)))
        );
        // The medium counts as well as the path.
        let mut ledger = Ledger::new(Vec::new());
        ledger.issue(1, 0, Sent::Transmission);
        ledger.expect_ask(asker(1, "/some/path", None));
        let other_medium = WindowManipulation::RequestConsent {
            id: ConsentId::new(11),
            protocol: ConsentProtocol::image_file(ImageFileMedium::SharedMemory, "/some/path"),
            session: SessionChoice::Offered,
        };
        assert_eq!(
            ledger.observe(&[other_medium]),
            Err(Failure::UnrequestedPrompt(ConsentId::new(11)))
        );
    }

    #[test]
    fn commands_dealt_with_in_an_operation_are_not_matched_in_the_next() {
        let mut ledger = bare_ledger(2);
        ledger.expect_ask(asker(1, "/same", None));
        ledger.end_operation();
        ledger.expect_ask(asker(2, "/same", None));
        assert_eq!(ledger.observe(&[request_for(10, "/same")]), Ok(()));
        let licence = allowed_by(&ledger);
        assert_eq!(ledger.check_once_effects(licence, &[2], &[]), Ok(()));
        assert_eq!(
            ledger.check_once_effects(licence, &[1], &[]),
            Err(Failure::LicenceLeaked)
        );
    }

    #[test]
    fn an_allow_whose_command_read_nothing_does_not_cover_a_second_command() {
        // Command 1 was allowed and read nothing (a missing slot or a decode
        // failure); the second command then reads and stores image 2. One read
        // in all, so the count alone passes it; the id does not.
        let mut ledger = bare_ledger(3);
        ledger.expect_ask(asker(1, "/first", None));
        ledger.expect_ask(asker(2, "/second", None));
        ledger.expect_ask(asker(3, "/third", Some(Entry::FirstObject)));
        assert_eq!(ledger.observe(&[request_for(10, "/first")]), Ok(()));
        let licence = allowed_by(&ledger);
        assert_eq!(Ledger::check_reads(licence, Reads::One), Ok(()));
        assert_eq!(
            ledger.check_once_effects(licence, &[2], &[]),
            Err(Failure::LicenceLeaked)
        );
        assert_eq!(
            ledger.check_once_effects(licence, &[], &[Entry::SecondObject]),
            Err(Failure::LicenceLeaked)
        );
        assert_eq!(
            ledger.check_replies(b"\x1b_Gi=2;OK\x1b\\", licence),
            Err(Failure::LicenceLeaked)
        );
        // The allowed command's own effects pass.
        assert_eq!(ledger.check_once_effects(licence, &[1], &[]), Ok(()));
        assert_eq!(ledger.check_replies(b"\x1b_Gi=1;OK\x1b\\", licence), Ok(()));
    }

    #[test]
    fn an_allowed_command_may_consume_its_own_entry() {
        let mut ledger = bare_ledger(1);
        ledger.expect_ask(asker(1, "/object", Some(Entry::FirstObject)));
        assert_eq!(ledger.observe(&[request_for(10, "/object")]), Ok(()));
        let licence = allowed_by(&ledger);
        assert_eq!(
            ledger.check_once_effects(licence, &[1], &[Entry::FirstObject]),
            Ok(())
        );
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
        ledger.begin_operation(Refusals::WaitingRequest);
        assert_eq!(ledger.observe(&[notice()]), Ok(()));
        assert_eq!(ledger.observe(&[notice()]), Err(Failure::SecondNotice));
    }

    /// A ledger with one transmission sent in the operation about to be
    /// judged, which may ask, and `refusals` as what the operation can refuse.
    fn ledger_sending_one(refusals: Refusals) -> Ledger {
        let mut ledger = Ledger::new(Vec::new());
        ledger.begin_operation(refusals);
        ledger.issue(1, 0, Sent::Transmission);
        ledger.expect_ask(asker(1, "/some/path", None));
        ledger
    }

    /// A ledger whose one request waits, with the operation about to be
    /// judged refusing `refusals`.
    fn ledger_with_a_waiting_request(refusals: Refusals) -> Ledger {
        let mut ledger = ledger_sending_one(Refusals::None);
        assert_eq!(ledger.observe(&[request(10)]), Ok(()));
        ledger.end_operation();
        ledger.begin_operation(refusals);
        ledger
    }

    #[test]
    fn a_notice_before_any_transmission_fails() {
        let mut ledger = Ledger::new(Vec::new());
        ledger.begin_operation(Refusals::SentCommands);
        ledger.issue(1, 0, Sent::Query);
        assert_eq!(ledger.observe(&[notice()]), Err(Failure::NoticeForAQuery));
    }

    #[test]
    fn a_notice_from_a_query_after_an_allowed_transmission_fails() {
        // One transmission was sent and allowed, and is long dealt with. A
        // query is refused in a later operation and the pane's first notice
        // comes with it: the notice belongs to no refused transmission.
        let mut ledger = ledger_sending_one(Refusals::None);
        assert_eq!(ledger.observe(&[request(10)]), Ok(()));
        ledger.answered(ConsentId::new(10));
        ledger.end_operation();

        ledger.begin_operation(Refusals::SentCommands);
        ledger.issue(2, 0, Sent::Query);
        assert_eq!(ledger.observe(&[notice()]), Err(Failure::NoticeForAQuery));
    }

    #[test]
    fn a_notice_from_a_transmission_the_pane_allows_fails() {
        // The pane is granted or the policy allows: the transmission is sent
        // and read, and a notice beside it was refused by nothing.
        let mut ledger = ledger_sending_one(Refusals::None);
        assert_eq!(
            ledger.observe(&[notice()]),
            Err(Failure::NoticeWithoutRefusal)
        );
    }

    #[test]
    fn a_notice_while_the_request_still_waits_fails() {
        // A short lapse settles nothing: the request waits on, so the notice
        // has nothing to come from.
        let mut ledger = ledger_with_a_waiting_request(Refusals::None);
        assert_eq!(
            ledger.observe(&[notice()]),
            Err(Failure::NoticeWithoutRefusal)
        );
    }

    #[test]
    fn a_notice_from_a_command_held_behind_a_waiting_request_fails() {
        // The pane has not denied anything: the command is held, not refused.
        let mut ledger = ledger_with_a_waiting_request(Refusals::None);
        ledger.issue(2, 0, Sent::Transmission);
        ledger.expect_ask(asker(2, "/other", None));
        assert_eq!(
            ledger.observe(&[notice()]),
            Err(Failure::NoticeWithoutRefusal)
        );
    }

    #[test]
    fn a_first_notice_from_a_refusal_the_operation_makes_is_valid() {
        // A transmission sent in the operation to a pane that refuses it.
        let mut ledger = ledger_sending_one(Refusals::SentCommands);
        assert_eq!(ledger.observe(&[notice()]), Ok(()));

        // The request that waited, refused by the operation (a denial, a long
        // lapse or a policy that refuses).
        let mut ledger = ledger_with_a_waiting_request(Refusals::WaitingRequest);
        assert_eq!(ledger.observe(&[withdraw(10), notice()]), Ok(()));
    }

    #[test]
    fn an_open_without_a_licence_fails_and_a_licensed_one_passes() {
        assert_eq!(Ledger::check_opens(Licence::Closed, 0), Ok(()));
        assert_eq!(
            Ledger::check_opens(Licence::Closed, 1),
            Err(Failure::ReadWithoutLicence)
        );
        assert_eq!(Ledger::check_opens(Licence::Open, 5), Ok(()));
        let once = Licence::Once(OnceFor::Unknown);
        assert_eq!(Ledger::check_opens(once, 1), Ok(()));
        assert_eq!(Ledger::check_opens(once, 0), Ok(()));
        assert_eq!(Ledger::check_opens(once, 2), Err(Failure::LicenceLeaked));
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
