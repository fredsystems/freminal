// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Paste events of the kitty clipboard protocol (`CSI ? 5522 h`).
//!
//! Specification: <https://sw.kovidgoyal.net/kitty/clipboard/>, "Detecting
//! support" and "Reading from the clipboard / paste events". A program that
//! turned the mode on does not receive pasted text. When the user pastes, the
//! terminal sends three unsolicited packets, as if the program had asked for
//! the listing:
//!
//! 1. `OSC 5522 ; type=read:status=OK` (`:loc=primary` for PRIMARY),
//! 2. `OSC 5522 ; type=read:status=DATA:mime=Lg==:pw=<password> ; <list>`,
//! 3. `OSC 5522 ; type=read:status=DONE:pw=<password>`;
//!
//! the `OK` carries the password too. None carries an `id`. The program then
//! reads the types it wants with the password and a `name`, and is served
//! without a prompt, because the paste was the user's own action.
//!
//! # The one-time password
//!
//! The password is 16 bytes from the operating system's random source, base64
//! on the wire. A release build always uses that source. Only with the
//! `test-utils` feature can a pane be switched to a deterministic seeded
//! source, so fuzzing and tests can replay passwords; that source is not
//! secure and cannot exist in a release build. The password is:
//!
//! - **scoped to the location**: a password issued for a CLIPBOARD paste does
//!   not serve a PRIMARY read, and the other way round;
//! - **single use**: a read that carries it (and a `name`) and is served
//!   consumes it; a read refused for another reason (a read in flight, the
//!   policy, PRIMARY missing) does not, and neither does the listing (`.`);
//! - **short lived**: it expires [`PASTE_TOKEN_TTL`] after it was issued;
//! - **current only**: a new paste event for a location retires the older
//!   passwords for that same location;
//! - **bounded**: at most [`MAX_LIVE_PASTE_TOKENS`] are live, and the oldest
//!   goes first;
//! - **dropped when the mode goes off**: RIS and DECSTR turn the mode off, and
//!   so does `CSI ? 5522 l` (or an XTRESTORE that restores it off); an
//!   outstanding paste goes with it.
//!
//! # Waiting for a read reply
//!
//! A paste event has no `id`, so it could not be told apart from an `id`-less
//! read reply streaming at the same moment, and paced streams take turns. A
//! paste event that arrives while a read reply is streaming is therefore held
//! and sent when that reply has ended, its packets contiguous. At most one is
//! held: a newer paste replaces it, since the newer paste's password is the
//! current one. Turning the mode off drops a held event.
//!
//! A password that does not match, or has expired, or was used, is treated
//! exactly as no password: the read goes on to the ordinary prompt. It is not
//! an error and the reply does not say which it was. A password without a
//! `name` counts as no password (the protocol's own rule). The password never
//! overrides `[security] kitty_clipboard_read = "off"`: that refuses first.
//!
//! The passwords are compared in constant time and never logged; `Debug`
//! shows a count only. If the random source fails, no paste event is sent: an
//! event without a password could not be read, and a predictable one must not
//! be invented.
//!
//! The decision to send a paste event is the GUI's (it sees the user's paste
//! action and the pane's mode). The handler sends it only while the mode is
//! still on, so a program that turned it off in between is not sent a packet
//! it no longer expects.

use std::collections::VecDeque;
#[cfg(feature = "test-utils")]
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use freminal_common::base64;
use freminal_common::buffer_states::kitty_clipboard::{ClipboardLocation, KittyClipboardPacket};
use freminal_common::buffer_states::modes::paste_events::PasteEvents;
use subtle::ConstantTimeEq;

use super::kitty_clipboard_read::ReadReplySource;
use super::paced_replies::{HeldReplyRelease, PacedStart, PumpTrigger};
use super::{ProtocolOwner, TerminalHandler};

/// How long a paste event's password stays valid.
pub const PASTE_TOKEN_TTL: Duration = Duration::from_secs(60);

/// Most paste-event passwords live at once. A paste is a user action, so this
/// only bounds a program that is pasted into over and over without reading;
/// the oldest password is forgotten first.
pub const MAX_LIVE_PASTE_TOKENS: usize = 8;

/// The length of a password, in bytes before base64.
const PASTE_TOKEN_BYTES: usize = 16;

/// The operating system's random source could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RandomUnavailable;

/// The system's random bytes.
fn system_random(buffer: &mut [u8]) -> Result<(), RandomUnavailable> {
    getrandom::fill(buffer).map_err(|_| RandomUnavailable)
}

/// Where a pane's paste-event passwords come from.
///
/// Release builds only ever have [`Self::System`]. The deterministic variant
/// exists only with the `test-utils` feature, so no build a user runs can be
/// switched to a predictable password.
#[derive(Default)]
pub(super) enum PasteRandomSource {
    /// The operating system's random source.
    #[default]
    System,
    /// A deterministic generator, for fuzzing and tests only.
    #[cfg(feature = "test-utils")]
    Seeded(SeededPasteRandom),
}

impl PasteRandomSource {
    /// Fill `buffer` with the next random bytes. The system source can fail;
    /// the seeded one never does.
    fn fill(&self, buffer: &mut [u8]) -> Result<(), RandomUnavailable> {
        match self {
            Self::System => system_random(buffer),
            #[cfg(feature = "test-utils")]
            Self::Seeded(generator) => {
                generator.fill(buffer);
                Ok(())
            }
        }
    }
}

/// A `SplitMix64` generator. It is not secure: it exists so a fuzz run or a test
/// can replay the same paste-event passwords.
#[cfg(feature = "test-utils")]
pub(super) struct SeededPasteRandom {
    /// An atomic so drawing takes `&self` like the system source, and so
    /// `PasteRandomSource` and `PasteTokens` are `Send + Sync` whether or not
    /// the feature is on.
    state: AtomicU64,
}

#[cfg(feature = "test-utils")]
impl SeededPasteRandom {
    const fn new(seed: u64) -> Self {
        Self {
            state: AtomicU64::new(seed),
        }
    }

    fn next_u64(&self) -> u64 {
        const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;
        let state = self
            .state
            .fetch_add(GAMMA, Ordering::Relaxed)
            .wrapping_add(GAMMA);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Fill `buffer` from successive draws, little-endian.
    fn fill(&self, buffer: &mut [u8]) {
        for chunk in buffer.chunks_mut(size_of::<u64>()) {
            let word = self.next_u64().to_le_bytes();
            let len = chunk.len();
            if let Some(prefix) = word.get(..len) {
                chunk.copy_from_slice(prefix);
            }
        }
    }
}

/// One issued password.
struct PasteToken {
    bytes: [u8; PASTE_TOKEN_BYTES],
    location: ClipboardLocation,
    issued: Instant,
}

impl PasteToken {
    /// Whether the password is still within its lifetime at `now`.
    fn is_live(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.issued) < PASTE_TOKEN_TTL
    }
}

/// Whether a read's password was a live paste-event password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PasteTokenUse {
    /// It was, and is now used up.
    Accepted,
    /// It was not: no password, no name, a wrong, used or expired one, or one
    /// issued for the other location. The read is treated as having no
    /// password.
    Refused,
}

/// A paste event waiting for the read reply that is streaming to end.
struct HeldPasteEvent {
    location: ClipboardLocation,
    listing: Vec<String>,
}

/// The live paste-event passwords of a pane, and the one paste event that may
/// be waiting to be sent.
#[derive(Default)]
pub(super) struct PasteTokens {
    live: VecDeque<PasteToken>,
    /// The paste event that arrived while a read reply was streaming. At most
    /// one is held: a newer paste replaces it, because the newer paste is the
    /// one whose password is current (a new paste event retires the older
    /// passwords for its location).
    held: Option<HeldPasteEvent>,
    /// Where new passwords come from. Not part of what [`Self::clear`] forgets:
    /// a reset does not switch a pane back to a different source.
    random: PasteRandomSource,
}

impl std::fmt::Debug for PasteTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PasteTokens(<{} live>)", self.live.len())
    }
}

impl PasteTokens {
    /// Hold a paste event of `location` listing `listing` until the read reply
    /// now streaming has ended, replacing any event already held.
    fn hold(&mut self, location: ClipboardLocation, listing: &[String]) {
        self.held = Some(HeldPasteEvent {
            location,
            listing: listing.to_vec(),
        });
    }

    /// The held paste event, if there is one, leaving none held.
    const fn take_held(&mut self) -> Option<HeldPasteEvent> {
        self.held.take()
    }

    /// Whether a paste event is held.
    pub(super) const fn is_holding(&self) -> bool {
        self.held.is_some()
    }

    /// Remember `bytes` as a password for `location`, issued at `now`. Expired
    /// passwords are dropped first, then every older password for the same
    /// location (only the current paste's password works), then the oldest
    /// while the store is full.
    fn issue(&mut self, bytes: [u8; PASTE_TOKEN_BYTES], location: ClipboardLocation, now: Instant) {
        self.live
            .retain(|token| token.is_live(now) && token.location != location);
        while self.live.len() >= MAX_LIVE_PASTE_TOKENS {
            self.live.pop_front();
        }
        self.live.push_back(PasteToken {
            bytes,
            location,
            issued: now,
        });
    }

    /// Use `presented` for a read of `location` at `now`: if it is a live
    /// password issued for that location, remove it and say so.
    ///
    /// Every live password is compared, in constant time, so the time taken
    /// does not say which one matched or how close a guess was.
    fn consume(
        &mut self,
        presented: &[u8],
        location: ClipboardLocation,
        now: Instant,
    ) -> PasteTokenUse {
        self.live.retain(|token| token.is_live(now));
        // The length of a password is not secret; only its bytes are.
        if presented.len() != PASTE_TOKEN_BYTES {
            return PasteTokenUse::Refused;
        }
        let mut hit = None;
        for (index, token) in self.live.iter().enumerate() {
            let same = token.bytes.as_slice().ct_eq(presented);
            if bool::from(same) && token.location == location {
                hit = Some(index);
            }
        }
        match hit.and_then(|index| self.live.remove(index)) {
            Some(_) => PasteTokenUse::Accepted,
            None => PasteTokenUse::Refused,
        }
    }

    /// Forget every password, and any paste event held.
    pub(super) fn clear(&mut self) {
        self.live.clear();
        self.held = None;
    }

    /// How many passwords are live (expired ones included until the next use).
    #[cfg(test)]
    fn len(&self) -> usize {
        self.live.len()
    }

    /// Test support: pretend every password was issued `by` earlier.
    #[cfg(test)]
    fn backdate(&mut self, by: Duration) {
        for token in &mut self.live {
            token.issued = token.issued.checked_sub(by).unwrap_or(token.issued);
        }
    }
}

impl TerminalHandler {
    /// Report a paste into this pane to the program: issue a password and
    /// stream the three packets of a paste event, in order.
    ///
    /// Nothing is sent when the mode is off, when the random source fails, or
    /// when the paced stream cannot start; in the last two cases no password
    /// is kept either.
    pub(super) fn handle_kitty_paste_event(
        &mut self,
        location: ClipboardLocation,
        listing: &[String],
    ) {
        self.send_kitty_paste_event(location, listing, PasteRandomSource::fill, Instant::now());
    }

    /// Draw this pane's paste-event passwords from a deterministic generator
    /// seeded with `seed`, so a fuzz run or a test can replay them. Not
    /// secure; available only with the `test-utils` feature.
    #[cfg(feature = "test-utils")]
    pub const fn seed_paste_passwords(&mut self, seed: u64) {
        self.kitty_clipboard_reads.paste_tokens.random =
            PasteRandomSource::Seeded(SeededPasteRandom::new(seed));
    }

    /// Whether the packets of a paste event are still being sent.
    pub(super) fn kitty_paste_event_streaming(&mut self) -> bool {
        let Some(key) = self.kitty_clipboard_reads.paste_stream else {
            return false;
        };
        let running = self
            .paced_source_mut::<ReadReplySource>(ProtocolOwner::KittyClipboard(key))
            .is_some();
        if !running {
            self.kitty_clipboard_reads.paste_stream = None;
        }
        running
    }

    /// Send the paste event held while a read reply was streaming, now that
    /// the reply has ended. Returns whether one was sent. Nothing happens while
    /// a read reply is still streaming, or when none is held.
    pub(super) fn release_held_kitty_paste_event(&mut self) -> HeldReplyRelease {
        self.release_held_kitty_paste_event_using(PasteRandomSource::fill, Instant::now())
    }

    /// [`Self::release_held_kitty_paste_event`] with the random source and the
    /// clock supplied, so a test can pin both. [`HeldReplyRelease::Sent`] only
    /// when the event's stream is running; one that failed to start, or was
    /// written whole at once, leaves the other held replies free to go.
    fn release_held_kitty_paste_event_using(
        &mut self,
        fill: impl FnOnce(&PasteRandomSource, &mut [u8]) -> Result<(), RandomUnavailable>,
        now: Instant,
    ) -> HeldReplyRelease {
        if !self.kitty_clipboard_reads.paste_tokens.is_holding()
            || self.kitty_reply_streaming()
            || self.kitty_status_draining()
        {
            return HeldReplyRelease::NothingSent;
        }
        let Some(held) = self.kitty_clipboard_reads.paste_tokens.take_held() else {
            return HeldReplyRelease::NothingSent;
        };
        self.send_kitty_paste_event(held.location, &held.listing, fill, now);
        if self.kitty_paste_event_streaming() {
            HeldReplyRelease::Sent
        } else {
            HeldReplyRelease::NothingSent
        }
    }

    /// [`Self::handle_kitty_paste_event`] with the random source and the clock
    /// supplied, so a test can pin both.
    fn send_kitty_paste_event(
        &mut self,
        location: ClipboardLocation,
        listing: &[String],
        fill: impl FnOnce(&PasteRandomSource, &mut [u8]) -> Result<(), RandomUnavailable>,
        now: Instant,
    ) {
        if self.paste_events != PasteEvents::Enabled {
            tracing::debug!("kitty paste event dropped: the mode is off");
            return;
        }
        // Paced streams take turns, so an event started now would be
        // interleaved with a read reply or another paste event still
        // streaming. It waits for that stream's `DONE`; a newer one replaces
        // an older one held, because its password is the current one.
        if self.kitty_reply_streaming() || self.kitty_status_draining() {
            tracing::debug!("kitty paste event held until the stream in progress ends");
            self.kitty_clipboard_reads
                .paste_tokens
                .hold(location, listing);
            return;
        }
        let mut bytes = [0_u8; PASTE_TOKEN_BYTES];
        // Drawn from the pane's own source where it lives, so a release from
        // inside the pump uses the same source as a direct paste.
        if fill(&self.kitty_clipboard_reads.paste_tokens.random, &mut bytes).is_err() {
            tracing::debug!("kitty paste event dropped: no random bytes for its password");
            return;
        }
        let source = ReadReplySource::paste_event(location, listing, base64::encode(&bytes));
        let key = self.kitty_clipboard_reads.allocate_key();
        match self.start_paced_replies(ProtocolOwner::KittyClipboard(key), Box::new(source)) {
            PacedStart::Started => {
                self.kitty_clipboard_reads.paste_stream = Some(key);
                // The password is kept before the first packet can be written,
                // so a read that answers it cannot arrive first.
                self.kitty_clipboard_reads
                    .paste_tokens
                    .issue(bytes, location, now);
                let _progress = self.pump_paced_replies(PumpTrigger::Activity);
            }
            PacedStart::OwnerBusy | PacedStart::Full => {
                tracing::debug!("kitty paste event dropped: its reply stream could not start");
            }
        }
    }

    /// Whether `packet`, a read for `location`, carries a live paste-event
    /// password and a `name`; if so the password is used up.
    pub(super) fn use_paste_token(
        &mut self,
        packet: &KittyClipboardPacket,
        location: ClipboardLocation,
    ) -> PasteTokenUse {
        let named = packet.name.as_ref().is_some_and(|name| !name.is_empty());
        let Some(password) = packet.pw.as_ref().filter(|_| named) else {
            return PasteTokenUse::Refused;
        };
        self.kitty_clipboard_reads.paste_tokens.consume(
            password.as_slice(),
            location,
            Instant::now(),
        )
    }

    /// Test support: pretend every outstanding password was issued `by`
    /// earlier.
    #[cfg(test)]
    pub(crate) fn backdate_paste_tokens(&mut self, by: Duration) {
        self.kitty_clipboard_reads.paste_tokens.backdate(by);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::base64::encode;
    use freminal_common::buffer_states::kitty_clipboard::{
        ClipboardBytes, MetadataItems, PacketType,
    };
    use freminal_common::buffer_states::modes::s8c1t::S8c1t;
    use freminal_common::pty_write::PtyWrite;

    /// 0, 1, ..., 15: the password the tests pin.
    const BYTES: [u8; PASTE_TOKEN_BYTES] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    /// `BYTES` in base64.
    const BYTES_B64: &str = "AAECAwQFBgcICQoLDA0ODw==";

    const CLIPBOARD: ClipboardLocation = ClipboardLocation::Clipboard;
    const PRIMARY: ClipboardLocation = ClipboardLocation::Primary;

    /// A random source that always gives `BYTES`.
    fn fixed() -> impl FnOnce(&PasteRandomSource, &mut [u8]) -> Result<(), RandomUnavailable> {
        |_source, buffer| {
            buffer.copy_from_slice(&BYTES);
            Ok(())
        }
    }

    fn broken(_source: &PasteRandomSource, _buffer: &mut [u8]) -> Result<(), RandomUnavailable> {
        Err(RandomUnavailable)
    }

    fn handler_with_rx(
        mode: PasteEvents,
    ) -> (TerminalHandler, crossbeam_channel::Receiver<PtyWrite>) {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        handler.set_s8c1t_mode(S8c1t::SevenBit);
        handler.paste_events = mode;
        (handler, rx)
    }

    fn written(rx: &crossbeam_channel::Receiver<PtyWrite>) -> Vec<u8> {
        let mut all = Vec::new();
        while let Ok(PtyWrite::Write(bytes)) = rx.try_recv() {
            all.extend(bytes);
        }
        all
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    fn read_packet(name: Option<&[u8]>, pw: Option<&[u8]>) -> KittyClipboardPacket {
        KittyClipboardPacket {
            kind: PacketType::Read,
            location: CLIPBOARD,
            mime: None,
            name: name.map(|bytes| ClipboardBytes::new(bytes.to_vec())),
            pw: pw.map(|bytes| ClipboardBytes::new(bytes.to_vec())),
            id: None,
            payload: ClipboardBytes::new(b"dGV4dC9wbGFpbg==".to_vec()),
            metadata: MetadataItems::AllPairs,
        }
    }

    // ── the store ───────────────────────────────────────────────────────────

    #[test]
    fn a_password_is_accepted_once() {
        let now = Instant::now();
        let mut tokens = PasteTokens::default();
        tokens.issue(BYTES, CLIPBOARD, now);
        assert_eq!(
            tokens.consume(&BYTES, CLIPBOARD, now),
            PasteTokenUse::Accepted
        );
        assert_eq!(
            tokens.consume(&BYTES, CLIPBOARD, now),
            PasteTokenUse::Refused
        );
        assert_eq!(tokens.len(), 0);
    }

    #[test]
    fn a_password_is_refused_for_the_other_location_and_kept() {
        let now = Instant::now();
        let mut tokens = PasteTokens::default();
        tokens.issue(BYTES, CLIPBOARD, now);
        assert_eq!(tokens.consume(&BYTES, PRIMARY, now), PasteTokenUse::Refused);
        assert_eq!(
            tokens.consume(&BYTES, CLIPBOARD, now),
            PasteTokenUse::Accepted,
            "a refused use does not consume it"
        );
    }

    #[test]
    fn a_password_expires_after_the_ttl_and_not_before() {
        let issued = Instant::now();
        let mut tokens = PasteTokens::default();
        tokens.issue(BYTES, CLIPBOARD, issued);
        let almost = issued + PASTE_TOKEN_TTL.saturating_sub(Duration::from_millis(1));
        assert_eq!(
            tokens.consume(&BYTES, CLIPBOARD, almost),
            PasteTokenUse::Accepted
        );

        tokens.issue(BYTES, CLIPBOARD, issued);
        assert_eq!(
            tokens.consume(&BYTES, CLIPBOARD, issued + PASTE_TOKEN_TTL),
            PasteTokenUse::Refused,
            "at the ttl it is gone"
        );
        assert_eq!(tokens.len(), 0, "an expired password is dropped");
    }

    #[test]
    fn a_wrong_or_wrongly_sized_password_is_refused_and_keeps_the_real_one() {
        let now = Instant::now();
        let mut tokens = PasteTokens::default();
        tokens.issue(BYTES, CLIPBOARD, now);
        let mut wrong = BYTES;
        wrong[15] ^= 1;
        for presented in [&wrong[..], &BYTES[..15], &[][..], &[0_u8; 17][..]] {
            assert_eq!(
                tokens.consume(presented, CLIPBOARD, now),
                PasteTokenUse::Refused
            );
        }
        assert_eq!(tokens.len(), 1);
    }

    #[test]
    fn a_new_password_retires_the_older_ones_for_the_same_location_only() {
        let now = Instant::now();
        let mut tokens = PasteTokens::default();
        let mut older = [0_u8; PASTE_TOKEN_BYTES];
        older[0] = 1;
        let mut other_location = [0_u8; PASTE_TOKEN_BYTES];
        other_location[0] = 2;
        let mut newer = [0_u8; PASTE_TOKEN_BYTES];
        newer[0] = 3;
        tokens.issue(older, CLIPBOARD, now);
        tokens.issue(other_location, PRIMARY, now);
        tokens.issue(newer, CLIPBOARD, now);
        assert_eq!(tokens.len(), 2);
        assert_eq!(
            tokens.consume(&older, CLIPBOARD, now),
            PasteTokenUse::Refused,
            "the old one for the same location is gone"
        );
        assert_eq!(
            tokens.consume(&other_location, PRIMARY, now),
            PasteTokenUse::Accepted,
            "the other location's is unaffected"
        );
        assert_eq!(
            tokens.consume(&newer, CLIPBOARD, now),
            PasteTokenUse::Accepted
        );
    }

    #[test]
    fn two_pastes_in_a_row_leave_only_the_second_password_working() {
        let (mut handler, _rx) = handler_with_rx(PasteEvents::Enabled);
        let first = |_source: &PasteRandomSource, buffer: &mut [u8]| {
            buffer.fill(7);
            Ok(())
        };
        handler.send_kitty_paste_event(CLIPBOARD, &names(&["a/b"]), first, Instant::now());
        handler.send_kitty_paste_event(CLIPBOARD, &names(&["a/b"]), fixed(), Instant::now());
        assert_eq!(handler.kitty_clipboard_reads.paste_tokens.len(), 1);
        assert_eq!(
            handler.use_paste_token(
                &read_packet(Some(b"app"), Some(&[7_u8; PASTE_TOKEN_BYTES])),
                CLIPBOARD
            ),
            PasteTokenUse::Refused
        );
        assert_eq!(
            handler.use_paste_token(&read_packet(Some(b"app"), Some(&BYTES)), CLIPBOARD),
            PasteTokenUse::Accepted
        );
    }

    #[test]
    fn an_empty_listing_paste_event_has_one_empty_listing_data() {
        let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
        handler.send_kitty_paste_event(CLIPBOARD, &[], fixed(), Instant::now());
        assert_eq!(
            String::from_utf8(written(&rx)).unwrap_or_default(),
            format!(
                "\x1b]5522;type=read:status=OK:pw={BYTES_B64}\x1b\\\
                 \x1b]5522;type=read:status=DATA:mime=Lg==:pw={BYTES_B64}\x1b\\\
                 \x1b]5522;type=read:status=DONE:pw={BYTES_B64}\x1b\\"
            )
        );
    }

    #[test]
    fn debug_shows_a_count_and_never_a_password() {
        let mut tokens = PasteTokens::default();
        tokens.issue(BYTES, CLIPBOARD, Instant::now());
        assert_eq!(format!("{tokens:?}"), "PasteTokens(<1 live>)");
    }

    // ── the packets ─────────────────────────────────────────────────────────

    #[test]
    fn a_paste_event_is_ok_data_done_with_the_password_in_each_and_no_id() {
        let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
        handler.send_kitty_paste_event(
            CLIPBOARD,
            &names(&["text/plain", "image/png"]),
            fixed(),
            Instant::now(),
        );
        assert_eq!(
            String::from_utf8(written(&rx)).unwrap_or_default(),
            format!(
                "\x1b]5522;type=read:status=OK:pw={BYTES_B64}\x1b\\\
                 \x1b]5522;type=read:status=DATA:mime=Lg==:pw={BYTES_B64};dGV4dC9wbGFpbiBpbWFnZS9wbmcK\x1b\\\
                 \x1b]5522;type=read:status=DONE:pw={BYTES_B64}\x1b\\"
            )
        );
    }

    #[test]
    fn a_primary_paste_event_says_loc_primary_on_the_ok_only() {
        let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
        handler.send_kitty_paste_event(PRIMARY, &names(&["text/plain"]), fixed(), Instant::now());
        assert_eq!(
            String::from_utf8(written(&rx)).unwrap_or_default(),
            format!(
                "\x1b]5522;type=read:status=OK:loc=primary:pw={BYTES_B64}\x1b\\\
                 \x1b]5522;type=read:status=DATA:mime=Lg==:pw={BYTES_B64};dGV4dC9wbGFpbgo=\x1b\\\
                 \x1b]5522;type=read:status=DONE:pw={BYTES_B64}\x1b\\"
            )
        );
    }

    #[test]
    fn the_event_is_framed_in_the_current_s8c1t_mode() {
        let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
        handler.set_s8c1t_mode(S8c1t::EightBit);
        handler.send_kitty_paste_event(CLIPBOARD, &names(&["a/b"]), fixed(), Instant::now());
        let out = written(&rx);
        assert!(
            out.starts_with(b"\x9d5522;type=read:status=OK:pw="),
            "{out:?}"
        );
        assert!(out.ends_with(b"\x9c"), "{out:?}");
    }

    #[test]
    fn the_event_is_not_sent_while_the_mode_is_off() {
        let (mut handler, rx) = handler_with_rx(PasteEvents::Disabled);
        handler.send_kitty_paste_event(CLIPBOARD, &names(&["a/b"]), fixed(), Instant::now());
        assert_eq!(written(&rx), b"");
        assert_eq!(handler.kitty_clipboard_reads.paste_tokens.len(), 0);
    }

    #[test]
    fn no_event_and_no_password_when_the_random_source_fails() {
        let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
        handler.send_kitty_paste_event(CLIPBOARD, &names(&["a/b"]), broken, Instant::now());
        assert_eq!(written(&rx), b"");
        assert_eq!(handler.kitty_clipboard_reads.paste_tokens.len(), 0);
    }

    #[test]
    fn a_held_paste_event_that_fails_to_start_leaves_a_held_read_answer_to_go() {
        use crate::io::{KittyClipboardReadOutcome, KittyMimeListing};
        use crate::terminal_handler::RequestKey;
        use freminal_common::host_capabilities::{
            HostCapabilities, KittyClipboardSupport, PrimarySelection,
        };
        use std::sync::Arc;
        use std::sync::atomic::AtomicUsize;

        let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
        handler.set_host_capabilities(HostCapabilities {
            kitty_clipboard: KittyClipboardSupport {
                read_policy: freminal_common::config::KittyClipboardReadPolicy::Ask,
                primary: PrimarySelection::Available,
                ..KittyClipboardSupport::CONSERVATIVE
            },
            ..HostCapabilities::default()
        });
        // A listing read the GUI has: its answer is the one that will be held.
        let mut listing_read = read_packet(None, None);
        listing_read.payload = ClipboardBytes::new(b"Lg==".to_vec());
        handler.handle_kitty_clipboard_read(&listing_read);
        // A paste event whose stream the full writer keeps running.
        let queued = Arc::new(AtomicUsize::new(
            crate::terminal_handler::MAX_PACED_BYTES_PER_PUMP,
        ));
        handler.set_reply_budget(Arc::clone(&queued));
        handler.send_kitty_paste_event(CLIPBOARD, &names(&["a/b"]), fixed(), Instant::now());
        assert!(handler.kitty_paste_event_streaming());
        handler.handle_gui_reply(&crate::io::GuiReply::KittyClipboardData {
            tag: None,
            outcome: KittyClipboardReadOutcome::List(names(&["text/plain"])),
        });
        // A second paste event waits behind the first.
        handler.handle_gui_reply(&crate::io::GuiReply::KittyPasteEvent {
            location: CLIPBOARD,
            listing: KittyMimeListing::new(names(&["c/d"])),
        });
        assert!(handler.kitty_clipboard_reads.paste_tokens.is_holding());

        // The first stream goes (as if its packets were all written) and the
        // held event's random source fails: nothing is sent for it, so the
        // held read answer is not left waiting for a stream that never came.
        queued.store(0, std::sync::atomic::Ordering::Relaxed);
        let owner = ProtocolOwner::KittyClipboard(
            handler
                .kitty_clipboard_reads
                .paste_stream
                .unwrap_or_else(|| RequestKey::new(0)),
        );
        handler.paced_replies.cancel(owner);
        let _ = written(&rx);
        assert_eq!(
            handler.release_held_kitty_paste_event_using(broken, Instant::now()),
            HeldReplyRelease::NothingSent
        );
        assert_eq!(
            handler.release_held_kitty_read_answer(),
            HeldReplyRelease::Sent
        );
        let out = String::from_utf8_lossy(&written(&rx)).into_owned();
        assert!(
            out.contains("status=DONE"),
            "the read answer went out: {out:?}"
        );
    }

    #[test]
    fn the_system_source_gives_distinct_passwords() {
        let mut first = [0_u8; PASTE_TOKEN_BYTES];
        let mut second = [0_u8; PASTE_TOKEN_BYTES];
        assert_eq!(system_random(&mut first), Ok(()));
        assert_eq!(system_random(&mut second), Ok(()));
        assert_ne!(first, second);
        assert_ne!(first, [0_u8; PASTE_TOKEN_BYTES]);
    }

    // ── use by a read ───────────────────────────────────────────────────────

    #[test]
    fn a_read_with_a_name_and_the_password_is_accepted_once() {
        let (mut handler, _rx) = handler_with_rx(PasteEvents::Enabled);
        handler.send_kitty_paste_event(CLIPBOARD, &names(&["a/b"]), fixed(), Instant::now());
        let packet = read_packet(Some(b"app"), Some(&BYTES));
        assert_eq!(
            handler.use_paste_token(&packet, CLIPBOARD),
            PasteTokenUse::Accepted
        );
        assert_eq!(
            handler.use_paste_token(&packet, CLIPBOARD),
            PasteTokenUse::Refused
        );
    }

    #[test]
    fn a_password_without_a_name_counts_as_no_password_and_is_kept() {
        let (mut handler, _rx) = handler_with_rx(PasteEvents::Enabled);
        handler.send_kitty_paste_event(CLIPBOARD, &names(&["a/b"]), fixed(), Instant::now());
        for packet in [
            read_packet(None, Some(&BYTES)),
            read_packet(Some(b""), Some(&BYTES)),
        ] {
            assert_eq!(
                handler.use_paste_token(&packet, CLIPBOARD),
                PasteTokenUse::Refused
            );
        }
        assert_eq!(handler.kitty_clipboard_reads.paste_tokens.len(), 1);
    }

    #[test]
    fn a_password_older_than_the_ttl_is_refused() {
        let (mut handler, _rx) = handler_with_rx(PasteEvents::Enabled);
        handler.send_kitty_paste_event(CLIPBOARD, &names(&["a/b"]), fixed(), Instant::now());
        handler.backdate_paste_tokens(PASTE_TOKEN_TTL + Duration::from_secs(1));
        assert_eq!(
            handler.use_paste_token(&read_packet(Some(b"app"), Some(&BYTES)), CLIPBOARD),
            PasteTokenUse::Refused
        );
    }

    #[test]
    fn a_reset_forgets_the_passwords() {
        use super::super::reset::ResetKind;
        for kind in [ResetKind::Hard, ResetKind::Soft] {
            let (mut handler, _rx) = handler_with_rx(PasteEvents::Enabled);
            handler.send_kitty_paste_event(CLIPBOARD, &names(&["a/b"]), fixed(), Instant::now());
            assert_eq!(handler.kitty_clipboard_reads.paste_tokens.len(), 1);
            handler.reset(kind);
            assert_eq!(
                handler.kitty_clipboard_reads.paste_tokens.len(),
                0,
                "{kind:?}"
            );
        }
    }

    // ── the random source ───────────────────────────────────────────────────

    #[test]
    fn the_source_and_the_tokens_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<PasteRandomSource>();
        assert_send_sync::<PasteTokens>();
    }

    #[test]
    fn a_new_handler_and_default_tokens_use_the_system_source() {
        assert!(matches!(
            PasteTokens::default().random,
            PasteRandomSource::System
        ));
        let handler = TerminalHandler::new(80, 24);
        assert!(matches!(
            handler.kitty_clipboard_reads.paste_tokens.random,
            PasteRandomSource::System
        ));
    }

    /// The password of the first packet of the paste event just written.
    #[cfg(feature = "test-utils")]
    fn password_in(out: &[u8]) -> String {
        let text = String::from_utf8_lossy(out).into_owned();
        text.split("\x1b\\")
            .next()
            .and_then(|packet| packet.split("pw=").nth(1))
            .unwrap_or_default()
            .to_owned()
    }

    /// One paste event from a handler seeded with `seed`, its password.
    #[cfg(feature = "test-utils")]
    fn seeded_password(seed: u64) -> String {
        let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
        handler.seed_paste_passwords(seed);
        handler.handle_kitty_paste_event(CLIPBOARD, &names(&["a/b"]));
        password_in(&written(&rx))
    }

    #[cfg(feature = "test-utils")]
    #[test]
    fn the_same_seed_gives_the_same_password_on_two_handlers() {
        let first = seeded_password(42);
        assert_ne!(first, "");
        assert_eq!(first, seeded_password(42));
        assert_ne!(first, seeded_password(43));
    }

    #[cfg(feature = "test-utils")]
    #[test]
    fn a_pinned_seed_gives_a_pinned_password() {
        assert_eq!(seeded_password(0), "r80dezmoIOL0Zbmhap54bg==");
    }

    #[cfg(feature = "test-utils")]
    #[test]
    fn successive_seeded_passwords_differ_and_each_draw_advances_once() {
        let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
        handler.seed_paste_passwords(7);
        handler.handle_kitty_paste_event(CLIPBOARD, &names(&["a/b"]));
        let first = password_in(&written(&rx));
        // Drain the paced stream so the next event is not held.
        while handler.kitty_paste_event_streaming() {
            let _ = handler.pump_paced_replies(PumpTrigger::Activity);
        }
        let _ = written(&rx);
        handler.handle_kitty_paste_event(CLIPBOARD, &names(&["a/b"]));
        let second = password_in(&written(&rx));
        assert_ne!(first, second);

        // A mode-off event draws nothing: the next password is the same as
        // the second draw of a fresh handler with the same seed.
        let (mut off, off_rx) = handler_with_rx(PasteEvents::Disabled);
        off.seed_paste_passwords(7);
        off.handle_kitty_paste_event(CLIPBOARD, &names(&["a/b"]));
        assert_eq!(written(&off_rx), b"");
        off.paste_events = PasteEvents::Enabled;
        off.handle_kitty_paste_event(CLIPBOARD, &names(&["a/b"]));
        assert_eq!(password_in(&written(&off_rx)), first);
    }

    #[cfg(feature = "test-utils")]
    #[test]
    fn the_seed_survives_a_reset() {
        use super::super::reset::ResetKind;
        for kind in [ResetKind::Hard, ResetKind::Soft] {
            let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
            handler.seed_paste_passwords(99);
            handler.reset(kind);
            // The reset turned the mode off; the program turns it on again.
            handler.paste_events = PasteEvents::Enabled;
            handler.handle_kitty_paste_event(CLIPBOARD, &names(&["a/b"]));
            assert_eq!(password_in(&written(&rx)), seeded_password(99), "{kind:?}");
        }
    }

    #[cfg(feature = "test-utils")]
    #[test]
    fn the_seed_survives_the_mode_going_off_and_on() {
        use freminal_common::buffer_states::mode::Mode;
        use freminal_common::buffer_states::terminal_output::TerminalOutput;
        let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
        handler.seed_paste_passwords(99);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::PasteEvents(
            PasteEvents::Disabled,
        ))]);
        assert_eq!(handler.paste_events, PasteEvents::Disabled);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::PasteEvents(
            PasteEvents::Enabled,
        ))]);
        handler.handle_kitty_paste_event(CLIPBOARD, &names(&["a/b"]));
        assert_eq!(password_in(&written(&rx)), seeded_password(99));
    }

    /// The first `count` passwords a handler seeded with `seed` issues, each
    /// paste event streamed out before the next.
    #[cfg(feature = "test-utils")]
    fn seeded_passwords(seed: u64, count: usize) -> Vec<String> {
        let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
        handler.seed_paste_passwords(seed);
        let mut passwords = Vec::new();
        for _ in 0..count {
            handler.handle_kitty_paste_event(CLIPBOARD, &names(&["a/b"]));
            passwords.push(password_in(&written(&rx)));
            while handler.kitty_paste_event_streaming() {
                let _ = handler.pump_paced_replies(PumpTrigger::Activity);
            }
            let _ = written(&rx);
        }
        passwords
    }

    #[cfg(feature = "test-utils")]
    #[test]
    fn a_held_paste_event_released_by_the_pump_draws_from_the_seed() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let expected = seeded_passwords(5, 3);
        let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
        handler.seed_paste_passwords(5);
        // A full writer keeps the first paste event streaming.
        let queued = Arc::new(AtomicUsize::new(
            crate::terminal_handler::MAX_PACED_BYTES_PER_PUMP,
        ));
        handler.set_reply_budget(Arc::clone(&queued));
        handler.handle_kitty_paste_event(CLIPBOARD, &names(&["a/b"]));
        assert!(handler.kitty_paste_event_streaming());
        let mut all = String::from_utf8_lossy(&written(&rx)).into_owned();

        // The second event waits behind it and draws nothing yet.
        handler.handle_kitty_paste_event(CLIPBOARD, &names(&["c/d"]));
        assert!(handler.kitty_clipboard_reads.paste_tokens.is_holding());
        all.push_str(&String::from_utf8_lossy(&written(&rx)));
        assert!(!all.contains(&expected[1]), "{all:?}");

        // The first stream ends; the pump releases the held event through the
        // production path.
        queued.store(0, Ordering::Relaxed);
        for _ in 0..100 {
            let _ = handler.pump_paced_replies(PumpTrigger::Activity);
            all.push_str(&String::from_utf8_lossy(&written(&rx)));
            if !handler.kitty_clipboard_reads.paste_tokens.is_holding()
                && !handler.kitty_paste_event_streaming()
            {
                break;
            }
        }
        assert!(!handler.kitty_clipboard_reads.paste_tokens.is_holding());
        assert!(all.contains(&expected[0]), "{all:?}");
        assert!(
            all.contains(&expected[1]),
            "the released event used the seed's second draw: {all:?}"
        );

        handler.handle_kitty_paste_event(CLIPBOARD, &names(&["e/f"]));
        assert_eq!(password_in(&written(&rx)), expected[2]);
    }

    #[test]
    fn the_listing_text_is_the_distinct_names_with_a_trailing_newline() {
        let (mut handler, rx) = handler_with_rx(PasteEvents::Enabled);
        handler.send_kitty_paste_event(
            CLIPBOARD,
            &names(&["a/b", "a/b", "c/d"]),
            fixed(),
            Instant::now(),
        );
        let out = String::from_utf8(written(&rx)).unwrap_or_default();
        let data = out
            .split("\x1b\\")
            .find(|packet| packet.contains("status=DATA"))
            .unwrap_or_default();
        let payload = data.rsplit_once(';').map_or("", |(_, payload)| payload);
        assert_eq!(
            base64::decode(payload.as_bytes()).unwrap_or_default(),
            b"a/b c/d\n"
        );
        assert_eq!(encode(b"a/b c/d\n"), payload);
    }
}
