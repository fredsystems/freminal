// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The read half of the kitty clipboard protocol (`OSC 5522`, `type=read`).
//!
//! Specification: <https://sw.kovidgoyal.net/kitty/clipboard/>. A read names
//! the MIME types it wants (the payload: strictly padded base64 of a
//! whitespace-separated list) or asks for the list of types the selection
//! holds (the payload `Lg==`, the base64 of `.`). The
//! terminal answers `OK`, then one or more `DATA` packets per type, then
//! `DONE`; or a single error status in place of `OK`.
//!
//! A read goes through these steps, each one answered at once when it fails:
//!
//! 1. an invalid read (empty payload, nothing decodable) is ignored;
//! 2. a second read while one is in flight is `EBUSY`;
//! 3. `[security] kitty_clipboard_read = "off"` is `EPERM`, for the listing
//!    too;
//! 4. PRIMARY on a host without it is `ENOSYS`, for the listing too;
//! 5. the listing is served without a prompt; a read of types is served
//!    without one only when its `pw` and `name` match a password the user
//!    allowed for the pane's life, and otherwise asks the user (an `EPERM` if
//!    they refuse, `EBUSY` if nobody could be asked);
//! 6. the policy is checked again, then [`WindowManipulation::ReadClipboardContent`]
//!    goes to the GUI, which reads the selection and answers with a
//!    [`GuiReply::KittyClipboardData`];
//! 7. that answer is streamed to the program through a paced source, so a
//!    program that reads slowly is never sent a packet the writer has no room
//!    for, and nothing is dropped.
//!
//! A read that carries the one-time password of a paste event
//! (`kitty_paste_event`) and a `name` skips step 5's prompt, and uses the
//! password up; steps 1 to 4 still apply, so the password never overrides the
//! policy.
//!
//! The session allow-list holds SHA-256 digests of passwords, never the
//! passwords, compared in constant time, each with the location the prompt
//! named: a password allowed for CLIPBOARD still prompts for PRIMARY. It lives
//! as long as the pane and is not cleared by a reset. Nothing in a request's
//! payload, `name`, `pw` or `id` is logged above debug level, and no log line
//! carries a MIME name or data.

use std::collections::VecDeque;
use std::sync::Arc;

use freminal_common::base64;
use freminal_common::buffer_states::consent::{
    ClipboardLocation as ConsentLocation, ClipboardOperation, ConsentAnswer, ConsentDecision,
    ConsentProtocol, SessionChoice,
};
use freminal_common::buffer_states::kitty_clipboard::{
    ClipboardBytes, ClipboardLocation, KittyClipboardPacket, RequestTag,
};
use freminal_common::buffer_states::window_manipulation::{
    KittyClipboardReadRequest, WindowManipulation,
};
use freminal_common::config::KittyClipboardReadPolicy;
use freminal_common::host_capabilities::PrimarySelection;
use sha2::{Digest, Sha256};
use subtle::{Choice, ConstantTimeEq};

use crate::io::{
    GuiReply, KittyClipboardReadOutcome, KittyClipboardStatus, KittyClipboardTypeData,
};

use super::kitty_clipboard::mime_name;
use super::kitty_clipboard_status::StatusQueue;
use super::kitty_paste_event::{PasteTokenUse, PasteTokens};
use super::paced_replies::{HeldReplyRelease, PacedSource, PacedStart, PacedStep, PumpTrigger};
use super::{ProtocolOwner, RequestKey, TerminalHandler};

/// Most MIME types one read is served for. The first this many distinct valid
/// names are kept and the rest are left out, as a type that is not on the
/// selection is.
pub const MAX_KITTY_CLIPBOARD_READ_TYPES: usize = 64;

/// Most raw bytes one `DATA` packet carries. The sender binds this rule; the
/// bytes are base64 with padding on the wire.
pub const KITTY_CLIPBOARD_DATA_CHUNK_BYTES: usize = 4096;

/// Most passwords the session allow-list holds. Each entry took a user's
/// decision, so the cap only bounds a long-lived pane; when it is full the
/// oldest entry is forgotten.
pub const MAX_KITTY_CLIPBOARD_ALLOWED_PASSWORDS: usize = 64;

/// The `mime` of a packet that carries the list of types, base64 of `.`.
const LISTING_MIME: &str = "Lg==";

/// The SHA-256 digest of a password.
///
/// The password is not kept. `Debug` shows nothing of the digest.
#[derive(Clone, Copy)]
pub(super) struct PasswordDigest([u8; 32]);

impl PasswordDigest {
    /// The digest of `password`.
    pub(super) fn of(password: &[u8]) -> Self {
        Self(Sha256::digest(password).into())
    }

    /// Whether `other` is the same digest, compared in constant time.
    pub(super) fn matches(&self, other: &Self) -> Choice {
        self.0.as_slice().ct_eq(other.0.as_slice())
    }
}

impl std::fmt::Debug for PasswordDigest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PasswordDigest(<hidden>)")
    }
}

/// The passwords the user allowed for the rest of the pane's life, each for the
/// location the prompt named: allowing a password for CLIPBOARD does not allow
/// it for PRIMARY.
#[derive(Default)]
pub(super) struct SessionAllowList {
    entries: VecDeque<(PasswordDigest, ClipboardLocation)>,
}

impl std::fmt::Debug for SessionAllowList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SessionAllowList(<{} passwords>)", self.entries.len())
    }
}

impl SessionAllowList {
    /// Whether `digest` is on the list for `location`. Every entry is
    /// compared, so the time taken does not say which entry matched or whether
    /// one did. The location is not secret; only the digest is.
    pub(super) fn contains(&self, digest: &PasswordDigest, location: ClipboardLocation) -> bool {
        let mut found = Choice::from(0);
        for (entry, entry_location) in &self.entries {
            found |= entry.matches(digest) & Choice::from(u8::from(*entry_location == location));
        }
        found.into()
    }

    /// Add `digest` for `location`; a pair already present is not added twice,
    /// and the oldest entry goes when the list is at its cap.
    pub(super) fn insert(&mut self, digest: PasswordDigest, location: ClipboardLocation) {
        if self.contains(&digest, location) {
            return;
        }
        if self.entries.len() >= MAX_KITTY_CLIPBOARD_ALLOWED_PASSWORDS {
            self.entries.pop_front();
        }
        self.entries.push_back((digest, location));
    }

    /// How many entries are on the list.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// What a read asks for, once its payload is decoded.
#[derive(Debug, PartialEq, Eq)]
enum ParsedRead {
    /// The list of types the selection holds.
    List,
    /// These types: distinct, valid names, at most
    /// [`MAX_KITTY_CLIPBOARD_READ_TYPES`]. May be empty when every name asked
    /// for was unusable.
    Types(Vec<String>),
}

/// Decode a read's payload. `None` is an invalid read, which is ignored.
///
/// The payload `.` asks for the list (an extension: kitty ignores the raw
/// form); so does its base64 form, `Lg==`, which is what kitty specifies.
/// Anything else is the strictly padded base64 of a whitespace-separated list
/// of MIME names. Unpadded base64 is an invalid read. A name that is not a
/// valid MIME name is left out, a name that repeats is read once, and only the
/// first [`MAX_KITTY_CLIPBOARD_READ_TYPES`] are kept.
fn parse_read_payload(payload: &[u8]) -> Option<ParsedRead> {
    if payload.is_empty() {
        return None;
    }
    if payload == b"." {
        return Some(ParsedRead::List);
    }
    let decoded = base64::decode_strict(payload).ok()?;
    if decoded == b"." {
        return Some(ParsedRead::List);
    }
    let mut asked = decoded
        .split(u8::is_ascii_whitespace)
        .filter(|name| !name.is_empty())
        .peekable();
    asked.peek()?;
    let mut names: Vec<String> = Vec::new();
    for raw in asked {
        if names.len() >= MAX_KITTY_CLIPBOARD_READ_TYPES {
            tracing::debug!("OSC 5522 read names more types than the cap; the rest are left out");
            break;
        }
        match mime_name(&ClipboardBytes::new(raw.to_vec())) {
            Some(name) if !names.contains(&name) => names.push(name),
            Some(_) => {}
            None => tracing::debug!("OSC 5522 read names an unusable type; it is left out"),
        }
    }
    Some(ParsedRead::Types(names))
}

/// The program's `name` and `pw` of a read, as far as they can be used.
struct ReadCredentials {
    /// The program-supplied name, for the prompt's claimed line.
    name: Option<String>,
    /// The digest of the password, present only when the request has both a
    /// non-empty `name` and a non-empty `pw`: a `pw` alone counts as no
    /// password.
    password: Option<PasswordDigest>,
}

impl ReadCredentials {
    fn of(packet: &KittyClipboardPacket) -> Self {
        let name = packet
            .name
            .as_ref()
            .filter(|name| !name.is_empty())
            .map(|name| String::from_utf8_lossy(name.as_slice()).into_owned());
        let password = packet
            .pw
            .as_ref()
            .filter(|pw| !pw.is_empty() && name.is_some())
            .map(|pw| PasswordDigest::of(pw.as_slice()));
        Self { name, password }
    }
}

/// What the user's allowing a read for the session stores.
#[derive(Debug)]
enum SessionMemory {
    /// The request offered no session choice.
    Nothing,
    /// The request's password, kept so the next request with it is served
    /// without a prompt.
    Password(PasswordDigest),
}

/// A read waiting for the user's answer.
#[derive(Debug)]
struct ConsentWait {
    key: RequestKey,
    tag: Option<RequestTag>,
    location: ClipboardLocation,
    types: Vec<String>,
    session: SessionMemory,
}

/// Where a pane's kitty clipboard read stands.
#[derive(Debug, Default)]
enum ReadState {
    /// No read is in flight.
    #[default]
    Idle,
    /// The user is being asked.
    AwaitingConsent(ConsentWait),
    /// The GUI has the request and will answer it.
    AwaitingData { location: ClipboardLocation },
    /// The answer is being streamed to the program under `key`.
    Emitting { key: RequestKey },
    /// The GUI answered while a paste event was still streaming. The answer
    /// waits, whole, until the paste event's packets are out, so the two are
    /// not interleaved.
    AnswerHeld {
        location: ClipboardLocation,
        tag: Option<RequestTag>,
        outcome: KittyClipboardReadOutcome,
    },
}

/// A pane's kitty clipboard reads: the read in flight and the allow-list.
///
/// Terminal-scoped and not reset: RIS and DECSTR leave a read in flight, like
/// the pending consent request and the paced stream it rests on, and the
/// allow-list lives as long as the pane.
#[derive(Debug, Default)]
pub(super) struct KittyClipboardReads {
    state: ReadState,
    allowed: SessionAllowList,
    /// The one-time passwords paste events issued and no read has used yet.
    /// Unlike the allow-list they are cleared by RIS and DECSTR, which also
    /// turn paste events off.
    pub(super) paste_tokens: PasteTokens,
    /// The raw value of the next [`RequestKey`]. Keys are never reused, so a
    /// stale consent answer or paced stream cannot be taken for a new read's.
    next_key: u64,
    /// The paced-stream key of the paste event being sent, while there is one,
    /// so a read answer can wait for it.
    pub(super) paste_stream: Option<RequestKey>,
    /// Status packets waiting to be written, while no status source is
    /// running; see `kitty_clipboard_status`.
    pub(super) statuses: StatusQueue,
}

impl KittyClipboardReads {
    pub(super) const fn allocate_key(&mut self) -> RequestKey {
        let key = RequestKey::new(self.next_key);
        self.next_key = self.next_key.saturating_add(1);
        key
    }
}

/// One `OSC 5522` packet of a read answer.
enum ReadPacket<'a> {
    /// `OK`: the read is served. `location` is named only for PRIMARY.
    Ok { location: ClipboardLocation },
    /// `DATA` for one type; `payload` is base64 and may be empty.
    Data { mime: &'a str, payload: &'a str },
    /// A closing or error status: `DONE`, `EPERM`, `ENOSYS`, `EBUSY`, ...
    Status(KittyClipboardStatus),
}

/// The body of a read answer packet (without introducer or terminator), laid
/// out as `type=read:status=<S>`, then `:loc=primary` (only on `OK`, and only
/// for PRIMARY), `:id=`, `:mime=` (only on `DATA`), and `;<payload>` only when
/// there is a payload.
fn read_packet_body(tag: Option<&RequestTag>, packet: &ReadPacket<'_>) -> String {
    read_packet_body_with_password(tag, None, packet)
}

/// [`read_packet_body`], with the one-time password of a paste event written
/// as `:pw=` after the `mime` (the key order is `type`, `status`, `loc`, `id`,
/// `mime`, `pw`). `password` is already base64.
fn read_packet_body_with_password(
    tag: Option<&RequestTag>,
    password: Option<&str>,
    packet: &ReadPacket<'_>,
) -> String {
    let mut body = String::from("5522;type=read:status=");
    match packet {
        ReadPacket::Ok { .. } => body.push_str("OK"),
        ReadPacket::Data { .. } => body.push_str("DATA"),
        ReadPacket::Status(status) => body.push_str(status.as_str()),
    }
    if matches!(
        packet,
        ReadPacket::Ok {
            location: ClipboardLocation::Primary
        }
    ) {
        body.push_str(":loc=primary");
    }
    if let Some(tag) = tag {
        body.push_str(":id=");
        body.push_str(tag.as_str());
    }
    if let ReadPacket::Data { mime, .. } = packet {
        body.push_str(":mime=");
        body.push_str(mime);
    }
    if let Some(password) = password {
        body.push_str(":pw=");
        body.push_str(password);
    }
    if let ReadPacket::Data { payload, .. } = packet
        && !payload.is_empty()
    {
        body.push(';');
        body.push_str(payload);
    }
    body
}

/// What a [`ReadReplySource`] sends next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplyStep {
    /// The one error packet of a failed read.
    Error(KittyClipboardStatus),
    /// `OK`.
    Open,
    /// `DATA` packets, a type at a time.
    Data,
    /// `DONE`.
    Close,
    /// Everything has been sent.
    Finished,
}

/// One MIME type of an answer and how much of it has been sent.
struct ReplyPart {
    /// The base64 of the type's name.
    mime: String,
    bytes: Arc<[u8]>,
    sent: usize,
    /// Whether any `DATA` packet of this type has been sent, so a type with no
    /// bytes still gets one (empty) packet and the program sees the type.
    started: PartProgress,
}

/// Whether a type's `DATA` has begun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PartProgress {
    NotStarted,
    Started,
}

/// Streams the answer to a read to the program: `OK`, the data a type at a
/// time in chunks of [`KITTY_CLIPBOARD_DATA_CHUNK_BYTES`], `DONE`; or a lone
/// error status. One packet per call, so the pump writes it only when the
/// reply queue has room.
pub(super) struct ReadReplySource {
    tag: Option<RequestTag>,
    /// The base64 one-time password a paste event writes in every packet; a
    /// read answer carries none.
    password: Option<String>,
    location: ClipboardLocation,
    step: ReplyStep,
    parts: VecDeque<ReplyPart>,
}

impl ReadReplySource {
    /// The source that answers a read with `outcome`.
    fn new(
        tag: Option<RequestTag>,
        location: ClipboardLocation,
        outcome: &KittyClipboardReadOutcome,
    ) -> Self {
        let (step, parts) = match outcome {
            KittyClipboardReadOutcome::Error(status) => {
                (ReplyStep::Error(*status), VecDeque::new())
            }
            KittyClipboardReadOutcome::Types(types) => {
                (ReplyStep::Open, type_parts(types.as_slice()))
            }
            KittyClipboardReadOutcome::List(names) => (ReplyStep::Open, listing_parts(names)),
        };
        Self {
            tag,
            password: None,
            location,
            step,
            parts,
        }
    }

    /// The source of a paste event: the unsolicited `OK`, one `DATA` listing
    /// `names`, and `DONE`, with no `id` and `password` (base64) in each.
    pub(super) fn paste_event(
        location: ClipboardLocation,
        names: &[String],
        password: String,
    ) -> Self {
        let mut source = Self::new(
            None,
            location,
            &KittyClipboardReadOutcome::List(names.to_vec()),
        );
        source.password = Some(password);
        source
    }

    /// The next `DATA` packet, or `None` when every type is sent.
    fn next_data(&mut self) -> Option<String> {
        loop {
            let part = self.parts.front_mut()?;
            let total = part.bytes.len();
            if part.sent >= total && part.started == PartProgress::Started {
                self.parts.pop_front();
                continue;
            }
            let end = part
                .sent
                .saturating_add(KITTY_CLIPBOARD_DATA_CHUNK_BYTES)
                .min(total);
            let chunk = part.bytes.get(part.sent..end).unwrap_or_default();
            let payload = base64::encode(chunk);
            let body = read_packet_body_with_password(
                self.tag.as_ref(),
                self.password.as_deref(),
                &ReadPacket::Data {
                    mime: &part.mime,
                    payload: &payload,
                },
            );
            part.sent = end;
            part.started = PartProgress::Started;
            return Some(body);
        }
    }
}

/// The parts of a read of types, one per type, in the order read.
fn type_parts(types: &[KittyClipboardTypeData]) -> VecDeque<ReplyPart> {
    types
        .iter()
        .map(|(name, bytes)| ReplyPart {
            mime: base64::encode(name.as_bytes()),
            bytes: Arc::clone(bytes),
            sent: 0,
            started: PartProgress::NotStarted,
        })
        .collect()
}

/// The text of a listing: the distinct names joined by single spaces, with a
/// trailing newline when it is not empty.
fn listing_text(names: &[String]) -> String {
    let mut distinct: Vec<&str> = Vec::new();
    for name in names {
        if !distinct.contains(&name.as_str()) {
            distinct.push(name);
        }
    }
    let mut text = distinct.join(" ");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

/// The parts of a listing: always one, under the listing's own `mime`; with
/// nothing to list it carries one empty `DATA`, as kitty's and the paste-event
/// layout have it.
fn listing_parts(names: &[String]) -> VecDeque<ReplyPart> {
    let text = listing_text(names);
    VecDeque::from([ReplyPart {
        mime: LISTING_MIME.to_owned(),
        bytes: Arc::from(text.into_bytes()),
        sent: 0,
        started: PartProgress::NotStarted,
    }])
}

impl PacedSource for ReadReplySource {
    fn next_chunk(&mut self, out: &mut String) -> PacedStep {
        loop {
            match self.step {
                ReplyStep::Error(status) => {
                    out.push_str(&read_packet_body_with_password(
                        self.tag.as_ref(),
                        self.password.as_deref(),
                        &ReadPacket::Status(status),
                    ));
                    self.step = ReplyStep::Finished;
                    return PacedStep::Emitted;
                }
                ReplyStep::Open => {
                    out.push_str(&read_packet_body_with_password(
                        self.tag.as_ref(),
                        self.password.as_deref(),
                        &ReadPacket::Ok {
                            location: self.location,
                        },
                    ));
                    self.step = ReplyStep::Data;
                    return PacedStep::Emitted;
                }
                ReplyStep::Data => {
                    if let Some(body) = self.next_data() {
                        out.push_str(&body);
                        return PacedStep::Emitted;
                    }
                    self.step = ReplyStep::Close;
                }
                ReplyStep::Close => {
                    out.push_str(&read_packet_body_with_password(
                        self.tag.as_ref(),
                        self.password.as_deref(),
                        &ReadPacket::Status(KittyClipboardStatus::Done),
                    ));
                    self.step = ReplyStep::Finished;
                    return PacedStep::Emitted;
                }
                ReplyStep::Finished => return PacedStep::Done,
            }
        }
    }
}

/// The consent crate's location for a protocol location.
const fn consent_location(location: ClipboardLocation) -> ConsentLocation {
    match location {
        ClipboardLocation::Clipboard => ConsentLocation::Clipboard,
        ClipboardLocation::Primary => ConsentLocation::Primary,
    }
}

impl TerminalHandler {
    /// Answer a read with the single status `status`.
    ///
    /// The packet is queued with the pane's other statuses: it waits for a
    /// read reply or paste event in progress and is never dropped (see
    /// `kitty_clipboard_status`).
    fn answer_kitty_clipboard_read_status(
        &mut self,
        tag: Option<&RequestTag>,
        status: KittyClipboardStatus,
    ) {
        self.queue_kitty_status(read_packet_body(tag, &ReadPacket::Status(status)));
    }

    /// Whether a read is in flight: asking the user, with the GUI, or still
    /// being streamed to the program.
    fn kitty_clipboard_read_in_flight(&mut self) -> bool {
        match &self.kitty_clipboard_reads.state {
            ReadState::Idle => false,
            ReadState::AwaitingConsent(_)
            | ReadState::AwaitingData { .. }
            | ReadState::AnswerHeld { .. } => true,
            ReadState::Emitting { key } => {
                let owner = ProtocolOwner::KittyClipboard(*key);
                if self.paced_source_mut::<ReadReplySource>(owner).is_some() {
                    return true;
                }
                self.kitty_clipboard_reads.state = ReadState::Idle;
                false
            }
        }
    }

    /// The read policy now in force.
    const fn kitty_clipboard_read_policy(&self) -> KittyClipboardReadPolicy {
        self.host_capabilities.kitty_clipboard.read_policy
    }

    /// Act on a `type=read` packet.
    pub(super) fn handle_kitty_clipboard_read(&mut self, packet: &KittyClipboardPacket) {
        // CE3: an invalid read is ignored, with no reply.
        let Some(parsed) = parse_read_payload(packet.payload.as_slice()) else {
            tracing::debug!("OSC 5522 read with an unusable payload ignored");
            return;
        };
        let tag = packet.id.clone();
        let location = packet.location;

        if self.kitty_clipboard_read_in_flight() {
            tracing::debug!("OSC 5522 read while another is in flight: EBUSY");
            self.answer_kitty_clipboard_read_status(tag.as_ref(), KittyClipboardStatus::Ebusy);
            return;
        }
        if self.kitty_clipboard_read_policy() == KittyClipboardReadPolicy::Off {
            tracing::debug!("OSC 5522 read refused by policy: EPERM");
            self.answer_kitty_clipboard_read_status(tag.as_ref(), KittyClipboardStatus::Eperm);
            return;
        }
        if location == ClipboardLocation::Primary
            && self.host_capabilities.kitty_clipboard.primary == PrimarySelection::Unavailable
        {
            self.answer_kitty_clipboard_read_status(tag.as_ref(), KittyClipboardStatus::Enosys);
            return;
        }

        match parsed {
            ParsedRead::List => {
                self.send_kitty_clipboard_read(tag, location, KittyClipboardReadRequest::List);
            }
            ParsedRead::Types(types) => {
                self.serve_or_ask_kitty_clipboard_read(packet, tag, location, types);
            }
        }
    }

    /// A read of types: serve it when its password is on the allow-list, ask
    /// the user otherwise.
    fn serve_or_ask_kitty_clipboard_read(
        &mut self,
        packet: &KittyClipboardPacket,
        tag: Option<RequestTag>,
        location: ClipboardLocation,
        types: Vec<String>,
    ) {
        // Nothing usable was asked for, so nothing can be disclosed: answer
        // `OK` and `DONE` without a prompt. The answer goes through the same
        // gate as one from the GUI, so it waits for a paste event or the
        // statuses being written, and the policy is checked once more.
        if types.is_empty() {
            self.kitty_clipboard_reads.state = ReadState::AwaitingData { location };
            self.receive_kitty_clipboard_read_outcome(
                tag.as_ref(),
                &KittyClipboardReadOutcome::Types(Vec::new()),
            );
            return;
        }
        // The one-time password of a paste event stands for the user's own
        // paste: it is served without a prompt, and used up.
        if self.use_paste_token(packet, location) == PasteTokenUse::Accepted {
            tracing::debug!("OSC 5522 read allowed by a paste event's one-time password");
            self.send_kitty_clipboard_read(tag, location, types_request(&types));
            return;
        }
        let credentials = ReadCredentials::of(packet);
        if let Some(digest) = &credentials.password
            && self
                .kitty_clipboard_reads
                .allowed
                .contains(digest, location)
        {
            tracing::debug!("OSC 5522 read allowed by the session allow-list");
            self.send_kitty_clipboard_read(tag, location, types_request(&types));
            return;
        }
        let session = if credentials.password.is_some() {
            SessionChoice::Offered
        } else {
            SessionChoice::NotOffered
        };
        let key = self.kitty_clipboard_reads.allocate_key();
        let asked = self.request_consent(
            ConsentProtocol::clipboard(
                ClipboardOperation::Read,
                consent_location(location),
                credentials.name.as_deref(),
            ),
            session,
            ProtocolOwner::KittyClipboard(key),
        );
        if asked.is_err() {
            tracing::debug!("OSC 5522 read could not be put to the user: EBUSY");
            self.answer_kitty_clipboard_read_status(tag.as_ref(), KittyClipboardStatus::Ebusy);
            return;
        }
        let session = credentials
            .password
            .map_or(SessionMemory::Nothing, SessionMemory::Password);
        self.kitty_clipboard_reads.state = ReadState::AwaitingConsent(ConsentWait {
            key,
            tag,
            location,
            types,
            session,
        });
    }

    /// The registry settled a consent request owned by the read `key`:
    /// continue the read or refuse it.
    pub(super) fn settle_kitty_clipboard_consent(
        &mut self,
        key: RequestKey,
        answer: ConsentAnswer,
    ) {
        let ReadState::AwaitingConsent(wait) =
            std::mem::take(&mut self.kitty_clipboard_reads.state)
        else {
            tracing::debug!("consent answer for a kitty clipboard read that is not waiting");
            return;
        };
        if wait.key != key {
            self.kitty_clipboard_reads.state = ReadState::AwaitingConsent(wait);
            tracing::debug!("consent answer for a different kitty clipboard read ignored");
            return;
        }
        let ConsentWait {
            tag,
            location,
            types,
            session,
            ..
        } = wait;
        match answer {
            ConsentAnswer::Decided(ConsentDecision::Denied) => {
                self.answer_kitty_clipboard_read_status(tag.as_ref(), KittyClipboardStatus::Eperm);
            }
            // Nobody was asked and nobody refused: the problem is temporary.
            ConsentAnswer::NotAsked(_) => {
                self.answer_kitty_clipboard_read_status(tag.as_ref(), KittyClipboardStatus::Ebusy);
            }
            ConsentAnswer::Decided(decision) => {
                if decision == ConsentDecision::AllowedForSession
                    && let SessionMemory::Password(digest) = session
                {
                    self.kitty_clipboard_reads.allowed.insert(digest, location);
                }
                // The policy may have been switched off while the prompt was
                // open.
                if self.kitty_clipboard_read_policy() == KittyClipboardReadPolicy::Off {
                    self.answer_kitty_clipboard_read_status(
                        tag.as_ref(),
                        KittyClipboardStatus::Eperm,
                    );
                    return;
                }
                self.send_kitty_clipboard_read(tag, location, types_request(&types));
            }
        }
    }

    /// Hand a permitted read to the GUI and wait for its answer.
    fn send_kitty_clipboard_read(
        &mut self,
        tag: Option<RequestTag>,
        location: ClipboardLocation,
        request: KittyClipboardReadRequest,
    ) {
        self.kitty_clipboard_reads.state = ReadState::AwaitingData { location };
        self.window_commands
            .push(WindowManipulation::ReadClipboardContent {
                tag,
                location,
                request,
            });
    }

    /// Act on a GUI-originated reply: a read answer starts the paced stream
    /// that answers the read in flight, every other reply is written at once
    /// by [`Self::write_gui_reply`].
    pub fn handle_gui_reply(&mut self, reply: &GuiReply) {
        match reply {
            GuiReply::KittyClipboardData { tag, outcome } => {
                tracing::debug!(?outcome, "kitty clipboard read answer received");
                self.receive_kitty_clipboard_read_outcome(tag.as_ref(), outcome);
            }
            GuiReply::KittyPasteEvent { location, listing } => {
                tracing::debug!(?listing, "kitty paste event received");
                self.handle_kitty_paste_event(*location, listing.names());
            }
            GuiReply::KittyClipboardWrite { tag, status } => {
                self.answer_kitty_clipboard_write(tag.as_ref(), *status);
            }
            other => self.write_gui_reply(other),
        }
    }

    /// The GUI answered the read in flight: stream the answer to the program.
    fn receive_kitty_clipboard_read_outcome(
        &mut self,
        tag: Option<&RequestTag>,
        outcome: &KittyClipboardReadOutcome,
    ) {
        let ReadState::AwaitingData { location } = self.kitty_clipboard_reads.state else {
            tracing::debug!("kitty clipboard read answer with no read waiting for it ignored");
            return;
        };
        // A paste event has no `id` and paced streams take turns, so the
        // answer waits until the event's packets, and any statuses being
        // written, are all out.
        if self.kitty_paste_event_streaming() || self.kitty_status_draining() {
            tracing::debug!("OSC 5522 read answer held until the stream in progress ends");
            self.kitty_clipboard_reads.state = ReadState::AnswerHeld {
                location,
                tag: tag.cloned(),
                outcome: outcome.clone(),
            };
            return;
        }
        // The policy may have been switched off while the GUI had the read:
        // what it read is not sent.
        if self.kitty_clipboard_read_policy() == KittyClipboardReadPolicy::Off {
            self.kitty_clipboard_reads.state = ReadState::Idle;
            tracing::debug!("OSC 5522 read answer withheld: the policy is off now: EPERM");
            self.answer_kitty_clipboard_read_status(tag, KittyClipboardStatus::Eperm);
            return;
        }
        self.stream_kitty_clipboard_read(tag, location, outcome);
    }

    /// Stream the read answer held while a paste event or statuses were being
    /// written, now that they are out. Nothing happens while one is still
    /// streaming, or when no answer is held.
    pub(super) fn release_held_kitty_read_answer(&mut self) -> HeldReplyRelease {
        if !matches!(
            self.kitty_clipboard_reads.state,
            ReadState::AnswerHeld { .. }
        ) || self.kitty_paste_event_streaming()
            || self.kitty_status_draining()
        {
            return HeldReplyRelease::NothingSent;
        }
        let ReadState::AnswerHeld {
            location,
            tag,
            outcome,
        } = std::mem::take(&mut self.kitty_clipboard_reads.state)
        else {
            return HeldReplyRelease::NothingSent;
        };
        // As if the GUI had just answered: the policy is checked once more.
        self.kitty_clipboard_reads.state = ReadState::AwaitingData { location };
        self.receive_kitty_clipboard_read_outcome(tag.as_ref(), &outcome);
        HeldReplyRelease::Sent
    }

    /// Whether the answer to a read is being streamed to the program right now.
    pub(super) fn kitty_clipboard_read_streaming(&mut self) -> bool {
        let ReadState::Emitting { key } = self.kitty_clipboard_reads.state else {
            return false;
        };
        self.paced_source_mut::<ReadReplySource>(ProtocolOwner::KittyClipboard(key))
            .is_some()
    }

    /// Start the paced stream that answers a read, and give it its first turn
    /// at once so a reply the PTY thread can already give precedes a later
    /// query's.
    fn stream_kitty_clipboard_read(
        &mut self,
        tag: Option<&RequestTag>,
        location: ClipboardLocation,
        outcome: &KittyClipboardReadOutcome,
    ) {
        let key = self.kitty_clipboard_reads.allocate_key();
        let source = ReadReplySource::new(tag.cloned(), location, outcome);
        match self.start_paced_replies(ProtocolOwner::KittyClipboard(key), Box::new(source)) {
            PacedStart::Started => {
                self.kitty_clipboard_reads.state = ReadState::Emitting { key };
                let _progress = self.pump_paced_replies(PumpTrigger::Activity);
            }
            PacedStart::OwnerBusy | PacedStart::Full => {
                self.kitty_clipboard_reads.state = ReadState::Idle;
                tracing::debug!("OSC 5522 read answer could not be streamed: EBUSY");
                self.answer_kitty_clipboard_read_status(tag, KittyClipboardStatus::Ebusy);
            }
        }
    }
}

/// The request for `types`.
fn types_request(types: &[String]) -> KittyClipboardReadRequest {
    KittyClipboardReadRequest::Types(
        types
            .iter()
            .map(|name| ClipboardBytes::new(name.as_bytes().to_vec()))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::base64::encode;

    fn tag(id: &str) -> Option<RequestTag> {
        RequestTag::sanitise(id.as_bytes())
    }

    fn payload_of(names: &str) -> Vec<u8> {
        encode(names.as_bytes()).into_bytes()
    }

    /// Every packet body `source` produces, until it is done.
    fn bodies(mut source: ReadReplySource) -> Vec<String> {
        let mut all = Vec::new();
        loop {
            let mut out = String::new();
            match source.next_chunk(&mut out) {
                PacedStep::Emitted => all.push(out),
                PacedStep::Waiting => panic!("a read source never waits"),
                PacedStep::Yielded => panic!("a read source never yields"),
                PacedStep::Done => return all,
            }
        }
    }

    fn types_source(location: ClipboardLocation, types: Vec<(&str, Vec<u8>)>) -> ReadReplySource {
        let types = types
            .into_iter()
            .map(|(name, bytes)| (name.to_owned(), Arc::from(bytes)))
            .collect();
        ReadReplySource::new(
            tag("t1"),
            location,
            &KittyClipboardReadOutcome::Types(types),
        )
    }

    /// The decoded byte count of a `DATA` body's payload.
    fn data_len(body: &str) -> usize {
        let payload = body.rsplit_once(';').map_or("", |(_, payload)| payload);
        base64::decode(payload.as_bytes()).map_or(0, |bytes| bytes.len())
    }

    // ── payload parsing ─────────────────────────────────────────────────────

    #[test]
    fn a_dot_lists_in_both_its_raw_and_its_base64_form() {
        assert_eq!(parse_read_payload(b"."), Some(ParsedRead::List));
        assert_eq!(parse_read_payload(b"Lg=="), Some(ParsedRead::List));
    }

    #[test]
    fn an_empty_or_undecodable_payload_is_invalid() {
        assert_eq!(parse_read_payload(b""), None);
        assert_eq!(parse_read_payload(b"!!!"), None);
        assert_eq!(parse_read_payload(&payload_of("")), None, "an empty list");
        assert_eq!(parse_read_payload(&payload_of("   ")), None, "only spaces");
    }

    #[test]
    fn names_are_split_deduplicated_and_kept_in_order() {
        assert_eq!(
            parse_read_payload(&payload_of("text/plain  image/png text/plain")),
            Some(ParsedRead::Types(vec![
                "text/plain".to_owned(),
                "image/png".to_owned()
            ]))
        );
    }

    #[test]
    fn unpadded_base64_is_an_invalid_read() {
        // "text/plain" is 10 bytes, so its base64 needs padding.
        let padded = payload_of("text/plain");
        assert!(padded.ends_with(b"="));
        let unpadded: Vec<u8> = padded.iter().copied().filter(|b| *b != b'=').collect();
        assert!(parse_read_payload(&padded).is_some());
        assert_eq!(parse_read_payload(&unpadded), None);
    }

    #[test]
    fn names_may_be_separated_by_any_ascii_whitespace() {
        assert_eq!(
            parse_read_payload(&payload_of("text/plain\nimage/png\ttext/html\r\n x/y")),
            Some(ParsedRead::Types(vec![
                "text/plain".to_owned(),
                "image/png".to_owned(),
                "text/html".to_owned(),
                "x/y".to_owned()
            ]))
        );
    }

    #[test]
    fn an_unusable_name_is_left_out_and_all_unusable_leaves_none() {
        assert_eq!(
            parse_read_payload(&payload_of("a\u{1}b text/plain")),
            Some(ParsedRead::Types(vec!["text/plain".to_owned()]))
        );
        assert_eq!(
            parse_read_payload(&payload_of("a\u{1}b")),
            Some(ParsedRead::Types(Vec::new()))
        );
        let long = "x".repeat(257);
        assert_eq!(
            parse_read_payload(&payload_of(&long)),
            Some(ParsedRead::Types(Vec::new())),
            "a name over the length cap"
        );
    }

    #[test]
    fn the_type_cap_keeps_the_first_names_and_one_past_it_is_left_out() {
        let at: Vec<String> = (0..MAX_KITTY_CLIPBOARD_READ_TYPES)
            .map(|n| format!("x/{n}"))
            .collect();
        let mut over = at.clone();
        over.push("x/last".to_owned());
        for (names, kept) in [(&at, at.len()), (&over, at.len())] {
            let Some(ParsedRead::Types(parsed)) = parse_read_payload(&payload_of(&names.join(" ")))
            else {
                panic!("a read of types");
            };
            assert_eq!(parsed.len(), kept);
            assert_eq!(parsed, at);
        }
    }

    // ── allow-list ──────────────────────────────────────────────────────────

    #[test]
    fn a_digest_matches_only_the_same_password() {
        let a = PasswordDigest::of(b"hunter2");
        assert!(bool::from(a.matches(&PasswordDigest::of(b"hunter2"))));
        assert!(!bool::from(a.matches(&PasswordDigest::of(b"hunter3"))));
        assert!(!bool::from(a.matches(&PasswordDigest::of(b""))));
    }

    #[test]
    fn the_allow_list_finds_a_stored_digest_and_nothing_else() {
        let mut list = SessionAllowList::default();
        assert!(!list.contains(&PasswordDigest::of(b"a"), ClipboardLocation::Clipboard));
        list.insert(PasswordDigest::of(b"a"), ClipboardLocation::Clipboard);
        list.insert(PasswordDigest::of(b"b"), ClipboardLocation::Clipboard);
        assert!(list.contains(&PasswordDigest::of(b"a"), ClipboardLocation::Clipboard));
        assert!(list.contains(&PasswordDigest::of(b"b"), ClipboardLocation::Clipboard));
        assert!(!list.contains(&PasswordDigest::of(b"c"), ClipboardLocation::Clipboard));
    }

    #[test]
    fn a_digest_is_stored_once() {
        let mut list = SessionAllowList::default();
        list.insert(PasswordDigest::of(b"a"), ClipboardLocation::Clipboard);
        list.insert(PasswordDigest::of(b"a"), ClipboardLocation::Clipboard);
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn an_allowed_digest_matches_only_the_location_it_was_allowed_for() {
        let mut list = SessionAllowList::default();
        list.insert(PasswordDigest::of(b"a"), ClipboardLocation::Clipboard);
        assert!(list.contains(&PasswordDigest::of(b"a"), ClipboardLocation::Clipboard));
        assert!(!list.contains(&PasswordDigest::of(b"a"), ClipboardLocation::Primary));
        list.insert(PasswordDigest::of(b"a"), ClipboardLocation::Primary);
        assert_eq!(list.len(), 2, "the same password for the other location");
        assert!(list.contains(&PasswordDigest::of(b"a"), ClipboardLocation::Primary));
    }

    #[test]
    fn the_allow_list_forgets_the_oldest_digest_past_its_cap() {
        let mut list = SessionAllowList::default();
        for n in 0..MAX_KITTY_CLIPBOARD_ALLOWED_PASSWORDS {
            list.insert(
                PasswordDigest::of(format!("pw{n}").as_bytes()),
                ClipboardLocation::Clipboard,
            );
        }
        assert_eq!(list.len(), MAX_KITTY_CLIPBOARD_ALLOWED_PASSWORDS);
        assert!(
            list.contains(&PasswordDigest::of(b"pw0"), ClipboardLocation::Clipboard),
            "at the cap"
        );

        list.insert(
            PasswordDigest::of(b"one-more"),
            ClipboardLocation::Clipboard,
        );
        assert_eq!(list.len(), MAX_KITTY_CLIPBOARD_ALLOWED_PASSWORDS);
        assert!(
            !list.contains(&PasswordDigest::of(b"pw0"), ClipboardLocation::Clipboard),
            "oldest went"
        );
        assert!(list.contains(&PasswordDigest::of(b"pw1"), ClipboardLocation::Clipboard));
        assert!(list.contains(
            &PasswordDigest::of(b"one-more"),
            ClipboardLocation::Clipboard
        ));
    }

    #[test]
    fn debug_shows_no_password_or_digest() {
        let mut list = SessionAllowList::default();
        list.insert(
            PasswordDigest::of(b"SECRETPW"),
            ClipboardLocation::Clipboard,
        );
        let shown = format!("{list:?} {:?}", PasswordDigest::of(b"SECRETPW"));
        assert!(!shown.contains("SECRET"), "got {shown}");
        assert!(shown.contains("1 passwords"), "got {shown}");
    }

    // ── packet layout ───────────────────────────────────────────────────────

    #[test]
    fn packets_are_laid_out_status_loc_id_mime_payload() {
        let id = tag("k9");
        let id = id.as_ref();
        let primary = ReadPacket::Ok {
            location: ClipboardLocation::Primary,
        };
        let clipboard = ReadPacket::Ok {
            location: ClipboardLocation::Clipboard,
        };
        assert_eq!(
            read_packet_body(id, &primary),
            "5522;type=read:status=OK:loc=primary:id=k9"
        );
        assert_eq!(
            read_packet_body(id, &clipboard),
            "5522;type=read:status=OK:id=k9"
        );
        assert_eq!(
            read_packet_body(None, &clipboard),
            "5522;type=read:status=OK"
        );
        assert_eq!(
            read_packet_body(
                id,
                &ReadPacket::Data {
                    mime: "QQ==",
                    payload: "Yg=="
                }
            ),
            "5522;type=read:status=DATA:id=k9:mime=QQ==;Yg=="
        );
        assert_eq!(
            read_packet_body(
                None,
                &ReadPacket::Data {
                    mime: "QQ==",
                    payload: ""
                }
            ),
            "5522;type=read:status=DATA:mime=QQ==",
            "no `;` without a payload"
        );
        assert_eq!(
            read_packet_body(id, &ReadPacket::Status(KittyClipboardStatus::Done)),
            "5522;type=read:status=DONE:id=k9"
        );
    }

    // ── chunking ────────────────────────────────────────────────────────────

    #[test]
    fn a_type_is_sent_in_padded_chunks_of_at_most_4096_raw_bytes() {
        let total = KITTY_CLIPBOARD_DATA_CHUNK_BYTES * 2 + 1;
        let all = bodies(types_source(
            ClipboardLocation::Clipboard,
            vec![("a/b", vec![b'x'; total])],
        ));
        assert_eq!(all.len(), 5, "OK, three DATA, DONE: {all:?}");
        assert_eq!(all[0], "5522;type=read:status=OK:id=t1");
        assert_eq!(data_len(&all[1]), KITTY_CLIPBOARD_DATA_CHUNK_BYTES);
        assert_eq!(data_len(&all[2]), KITTY_CLIPBOARD_DATA_CHUNK_BYTES);
        assert_eq!(data_len(&all[3]), 1);
        assert!(
            all[3].ends_with(";eA=="),
            "a lone byte is padded: {}",
            all[3]
        );
        assert_eq!(all[4], "5522;type=read:status=DONE:id=t1");
        // 4096 raw bytes is 5464 base64 characters with padding.
        let payload = all[1].rsplit_once(';').map_or("", |(_, p)| p);
        assert_eq!(payload.len(), 5464);
        assert!(payload.ends_with("=="));
    }

    #[test]
    fn a_type_of_exactly_one_chunk_is_one_packet() {
        let all = bodies(types_source(
            ClipboardLocation::Clipboard,
            vec![("a/b", vec![1; KITTY_CLIPBOARD_DATA_CHUNK_BYTES])],
        ));
        assert_eq!(all.len(), 3, "{all:?}");
    }

    #[test]
    fn types_are_sent_one_at_a_time_in_order_each_under_its_own_mime() {
        let all = bodies(types_source(
            ClipboardLocation::Clipboard,
            vec![
                ("text/plain", b"hello".to_vec()),
                ("image/png", b"ab".to_vec()),
            ],
        ));
        assert_eq!(
            all,
            vec![
                "5522;type=read:status=OK:id=t1",
                "5522;type=read:status=DATA:id=t1:mime=dGV4dC9wbGFpbg==;aGVsbG8=",
                "5522;type=read:status=DATA:id=t1:mime=aW1hZ2UvcG5n;YWI=",
                "5522;type=read:status=DONE:id=t1",
            ]
        );
    }

    #[test]
    fn a_type_with_no_bytes_still_gets_one_empty_data_packet() {
        let all = bodies(types_source(
            ClipboardLocation::Clipboard,
            vec![("a/b", Vec::new()), ("c/d", b"x".to_vec())],
        ));
        assert_eq!(all.len(), 4, "{all:?}");
        assert_eq!(all[1], "5522;type=read:status=DATA:id=t1:mime=YS9i");
    }

    #[test]
    fn no_types_is_ok_then_done() {
        let all = bodies(types_source(ClipboardLocation::Clipboard, Vec::new()));
        assert_eq!(
            all,
            vec![
                "5522;type=read:status=OK:id=t1",
                "5522;type=read:status=DONE:id=t1"
            ]
        );
    }

    #[test]
    fn loc_primary_is_on_ok_only() {
        let all = bodies(types_source(
            ClipboardLocation::Primary,
            vec![("a/b", b"x".to_vec())],
        ));
        assert!(all[0].contains(":loc=primary"), "{all:?}");
        assert!(
            all[1..].iter().all(|body| !body.contains("loc=")),
            "{all:?}"
        );
    }

    #[test]
    fn an_error_outcome_is_one_status_packet() {
        let source = ReadReplySource::new(
            tag("e1"),
            ClipboardLocation::Primary,
            &KittyClipboardReadOutcome::Error(KittyClipboardStatus::Enosys),
        );
        assert_eq!(bodies(source), vec!["5522;type=read:status=ENOSYS:id=e1"]);
    }

    #[test]
    fn a_listing_is_distinct_names_with_a_trailing_newline_under_the_dot_mime() {
        let names = vec![
            "text/plain".to_owned(),
            "image/png".to_owned(),
            "text/plain".to_owned(),
        ];
        let source = ReadReplySource::new(
            tag("l1"),
            ClipboardLocation::Clipboard,
            &KittyClipboardReadOutcome::List(names),
        );
        assert_eq!(
            bodies(source),
            vec![
                "5522;type=read:status=OK:id=l1",
                "5522;type=read:status=DATA:id=l1:mime=Lg==;dGV4dC9wbGFpbiBpbWFnZS9wbmcK",
                "5522;type=read:status=DONE:id=l1",
            ]
        );
    }

    #[test]
    fn an_empty_listing_is_ok_one_empty_listing_data_then_done() {
        let source = ReadReplySource::new(
            None,
            ClipboardLocation::Clipboard,
            &KittyClipboardReadOutcome::List(Vec::new()),
        );
        assert_eq!(
            bodies(source),
            vec![
                "5522;type=read:status=OK",
                "5522;type=read:status=DATA:mime=Lg==",
                "5522;type=read:status=DONE"
            ]
        );
    }

    #[test]
    fn a_long_listing_is_chunked_at_4096_raw_bytes() {
        let names: Vec<String> = (0..600).map(|n| format!("application/x-t{n:04}")).collect();
        let expected = listing_text(&names);
        assert!(expected.len() > KITTY_CLIPBOARD_DATA_CHUNK_BYTES);
        let source = ReadReplySource::new(
            None,
            ClipboardLocation::Clipboard,
            &KittyClipboardReadOutcome::List(names),
        );
        let all = bodies(source);
        let data: Vec<&String> = all
            .iter()
            .filter(|body| body.starts_with("5522;type=read:status=DATA"))
            .collect();
        assert!(data.len() >= 2, "{}", data.len());
        let mut joined = Vec::new();
        for body in &data {
            assert!(body.contains(":mime=Lg=="));
            let payload = body.rsplit_once(';').map_or("", |(_, p)| p);
            let raw = base64::decode(payload.as_bytes()).unwrap_or_default();
            assert!(raw.len() <= KITTY_CLIPBOARD_DATA_CHUNK_BYTES);
            joined.extend(raw);
        }
        assert_eq!(joined, expected.into_bytes());
    }
}
