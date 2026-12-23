// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Consent for kitty graphics commands that make the terminal read a file or a
//! shared-memory object the program named (`t=f`, `t=t`, `t=s`).
//!
//! Under the `ask` policy such a command waits for the user. It waits by
//! holding the pane's output, the way a partly applied file-transfer packet
//! does: the command is kept, a consent request goes to the GUI, and nothing
//! after the command is parsed until the answer arrives. The command then runs
//! at its stream position, with the cursor as it stands after any resize that
//! happened while it waited, and the output behind it follows in order, so
//! replies to later queries stay in order too. The PTY consumer thread never
//! blocks: the hold only stops it from receiving further output. The reader
//! thread's channel to it is bounded, so the output waits there, then in the
//! kernel's terminal buffer, and the program blocks in `write` until the
//! request is settled (see `PTY_READ_QUEUE_CAPACITY`). A request therefore costs
//! a bounded amount of memory however much the program writes, and the program
//! is stalled for as long as the request waits (at most the 30 s wait).
//!
//! The state is per pane. A hold means at most one request can wait at a time,
//! because nothing after the waiting command is parsed.
//!
//! Every outcome that is not a grant answers with the same reply as a file that
//! cannot be read, so the program cannot tell a refusal from a missing file.
//! All of them go through [`TerminalHandler::refuse_image_file`].

use std::time::{Duration, Instant};

use freminal_common::{
    buffer_states::{
        consent::{
            ConsentAnswer, ConsentDecision, ConsentId, ConsentProtocol, ImageFileMedium, PathFit,
            SessionChoice, ShownPath,
        },
        file_transfer::MAX_FT_PATH_BYTES,
        kitty_graphics::{
            KittyAction, KittyGraphicsCommand, KittyGraphicsError, KittyResponseId,
            KittyTransmission,
        },
        window_manipulation::{ImageRefusalNotice, WindowManipulation},
    },
    host_capabilities::KittyFileTransmission,
};

use super::graphics_kitty::kitty_medium;
use super::{InputHold, ProtocolOwner, TerminalHandler};

/// How long a waiting image request waits for an answer before it is refused.
///
/// A pane in a background tab would otherwise hold its program's output for as
/// long as nobody looks at the prompt. The refusal covers that request only:
/// the next one asks again.
pub(super) const IMAGE_CONSENT_TIMEOUT: Duration = Duration::from_secs(30);

/// What the user has decided for this pane about reading image files.
///
/// Survives RIS and DECSTR, as the other per-pane allow-lists do, and is
/// cleared when the host's file-transmission policy changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PaneImageGrant {
    /// Nobody has been asked, or the policy changed since they were.
    #[default]
    Unasked,
    /// "Allow for this pane": every host medium is read without asking.
    Granted,
    /// The user denied a request: every host medium is refused at once,
    /// without a prompt.
    Denied,
    /// The program has ended, so nobody is left to ask: every host medium is
    /// refused at once, without a prompt. Nobody denied anything, so the user
    /// is not told that images were blocked.
    Ended,
}

/// The platform families whose limits the entry gate cares about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostPlatform {
    /// OpenBSD, where a shared-memory object named by the program never opens.
    OpenBsd,
    /// Every other platform.
    Other,
}

/// The platform this build runs on.
const HOST_PLATFORM: HostPlatform = if cfg!(target_os = "openbsd") {
    HostPlatform::OpenBsd
} else {
    HostPlatform::Other
};

/// Whether `platform` can never read `medium`: shared-memory objects named by
/// the program (`t=s`) always fail to open on OpenBSD.
const fn platform_cannot_read(platform: HostPlatform, medium: ImageFileMedium) -> bool {
    matches!(platform, HostPlatform::OpenBsd) && matches!(medium, ImageFileMedium::SharedMemory)
}

/// Which handler entry runs a held command again once it is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ImageEntry {
    /// A transmit, transmit-and-display or put (`a=t`, `a=T`, `a=p`).
    Single(KittyAction),
    /// An animation frame (`a=f`).
    AnimationFrame,
}

/// Whether the command being run again was allowed for itself alone.
///
/// Set only around the re-run of a command the user allowed once, so that
/// exactly that command may read, and cleared straight after.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ResumeGrant {
    /// No command is being run on the strength of a one-time allow.
    #[default]
    NotGranted,
    /// The command being run again was allowed once.
    ThisCommand,
}

/// Whether the terminal may read a host file for the command it is handling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostMediaAccess {
    /// The policy or a grant lets the command read.
    Permitted,
    /// The command may not read.
    Withheld,
}

/// What the entry gate decided for a command that names a host medium.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub(super) enum ImageGate {
    /// Carry on decoding the command.
    Proceed,
    /// The command is kept and the user asked; it runs, or is refused, when the
    /// answer arrives. No reply is due now.
    Waiting,
    /// The command was refused and answered.
    Refused,
}

/// Why a command that names a host medium was refused.
///
/// Every reason gets the same reply on the wire; the reason is for the debug
/// log, and for what the pane tells the user about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ImageRefusal {
    /// `[security] allow_kitty_file_transfer` is `deny`.
    Policy,
    /// The user denied this request.
    UserDenied,
    /// The user denied an earlier request, and the pane refuses the rest.
    PaneDenied,
    /// This platform cannot read the medium at all.
    Platform,
    /// The program has ended, and the pane refuses what its held output still
    /// holds without asking.
    ProgramEnded,
    /// Nobody was asked: the request could not be put to the user, or the
    /// prompt could not be shown.
    NotAsked,
    /// The user did not answer in time.
    TimedOut,
    /// A query (`a=q`) asked to read a host medium without a grant.
    Probe,
    /// The path or name is longer than any the terminal would read, or too long
    /// to show in full once its control characters are escaped, so the user
    /// could not see where it points.
    PathTooLong,
    /// The path or name is not text, so no read of it can succeed.
    NotText,
}

impl ImageRefusal {
    /// A payload-free description for the debug log.
    const fn describe(self) -> &'static str {
        match self {
            Self::Policy => "not allowed by [security] allow_kitty_file_transfer",
            Self::UserDenied => "the user denied the request",
            Self::PaneDenied => "the user denied an earlier request from this pane",
            Self::ProgramEnded => "the program has ended",
            Self::Platform => "this platform cannot read that medium",
            Self::NotAsked => "the user could not be asked",
            Self::TimedOut => "the user did not answer in time",
            Self::Probe => "a query may not read a host medium without a grant",
            Self::PathTooLong => "the path or name is too long to read or to show",
            Self::NotText => "the path or name is not text",
        }
    }
}

impl ImageRefusal {
    /// What the user is told, or `None` for a refusal the user did not cause
    /// and cannot act on: a query is a capability check, an over-long path or
    /// one that is not text is a malformed request, a request nobody could be asked about would be
    /// answered by a notice that points at a policy the user may already have
    /// set to `ask`, a refusal after the program has ended was nobody's
    /// denial, and the platform limit is not a setting the user can change.
    const fn notice(self) -> Option<ImageRefusalNotice> {
        match self {
            Self::Policy => Some(ImageRefusalNotice::Blocked),
            Self::UserDenied | Self::PaneDenied => Some(ImageRefusalNotice::UserDenied),
            Self::TimedOut => Some(ImageRefusalNotice::TimedOut),
            Self::NotAsked
            | Self::ProgramEnded
            | Self::Platform
            | Self::Probe
            | Self::PathTooLong
            | Self::NotText => None,
        }
    }
}

/// A command waiting for the user.
struct PendingImageConsent {
    /// The consent request put to the GUI.
    id: ConsentId,
    /// The command exactly as it arrived (a chunked one, whole).
    command: KittyGraphicsCommand,
    /// The entry that runs it again.
    entry: ImageEntry,
    /// The ids its reply echoes, worked out when it arrived.
    reply_id: KittyResponseId,
    /// When the request is refused for want of an answer.
    deadline: Instant,
}

impl std::fmt::Debug for PendingImageConsent {
    /// The command carries the path the program named, so it is left out.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingImageConsent")
            .field("id", &self.id)
            .field("entry", &self.entry)
            .field("payload_len", &self.command.payload.len())
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

/// Whether the pane has told the user that it refused image files.
///
/// One notice per pane for its lifetime: it survives RIS and DECSTR and is not
/// re-armed when the policy changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum RefusalNotice {
    /// No notice has been raised yet.
    #[default]
    NotShown,
    /// The notice was raised.
    Shown,
}

/// The per-pane state of image-file consent.
#[derive(Debug, Default)]
pub(super) struct ImageConsent {
    /// Whether the user has been told about a refusal.
    notice: RefusalNotice,
    /// What the user decided for the pane.
    grant: PaneImageGrant,
    /// The command waiting for an answer, if any.
    pending: Option<PendingImageConsent>,
    /// Whether the command being run again may read on a one-time allow.
    resume: ResumeGrant,
}

/// The consent prompt's name for a kitty medium that reads the host, or `None`
/// for one that carries the image inline.
///
/// No wildcard: a new medium must be classified here.
const fn image_file_medium(medium: KittyTransmission) -> Option<ImageFileMedium> {
    match medium {
        KittyTransmission::Direct => None,
        KittyTransmission::File => Some(ImageFileMedium::File),
        KittyTransmission::TempFile => Some(ImageFileMedium::TempFile),
        KittyTransmission::SharedMemory => Some(ImageFileMedium::SharedMemory),
    }
}

impl TerminalHandler {
    /// Whether the pane's output must wait: a file-transfer packet is partly
    /// applied, or an image request waits for the user.
    ///
    /// Plain output pays one field read for the image half.
    #[inline]
    #[must_use]
    pub fn input_hold(&self) -> InputHold {
        if self.image_consent.pending.is_some() {
            return InputHold::Held;
        }
        self.file_transfer_hold()
    }

    /// Whether the terminal may read a host file for the command it is
    /// handling: the policy allows it, or the pane holds a grant, or the
    /// command being run again was allowed once.
    fn host_media_access(&self) -> HostMediaAccess {
        match self.host_capabilities.kitty_file_transmission {
            KittyFileTransmission::Allowed => HostMediaAccess::Permitted,
            KittyFileTransmission::Refused => HostMediaAccess::Withheld,
            KittyFileTransmission::Ask => {
                if self.image_consent.grant == PaneImageGrant::Granted
                    || self.image_consent.resume == ResumeGrant::ThisCommand
                {
                    HostMediaAccess::Permitted
                } else {
                    HostMediaAccess::Withheld
                }
            }
        }
    }

    /// Whether the read gate lets the command read a host medium. Checked at
    /// the one place a file or object is opened.
    pub(super) fn host_media_read_permitted(&self) -> bool {
        self.host_media_access() == HostMediaAccess::Permitted
    }

    /// Whether a feature query lists the host media as supported: the policy
    /// allows them, or the pane holds a grant.
    pub(super) fn host_media_offered(&self) -> bool {
        match self.host_capabilities.kitty_file_transmission {
            KittyFileTransmission::Allowed => true,
            KittyFileTransmission::Refused => false,
            KittyFileTransmission::Ask => self.image_consent.grant == PaneImageGrant::Granted,
        }
    }

    /// Refuse a command that names a host medium: the one place every such
    /// refusal is answered and logged.
    ///
    /// The reply is the one a file that cannot be read gets, whatever the
    /// reason, honouring `q=` (`quiet`). The log line names the reason and
    /// nothing the program sent.
    ///
    /// The first refusal that is a policy outcome (not a query, not a malformed
    /// path) also tells the user, once per pane, even under `q=2`.
    pub(super) fn refuse_image_file(
        &mut self,
        id: KittyResponseId,
        quiet: u8,
        reason: ImageRefusal,
    ) {
        tracing::debug!(
            "Kitty graphics: refusing a host-medium transmission: {}",
            reason.describe()
        );
        self.send_kitty_error(id, quiet, KittyGraphicsError::HostMediumUnreadable);
        let Some(notice) = reason.notice() else {
            return;
        };
        if self.image_consent.notice == RefusalNotice::NotShown {
            self.image_consent.notice = RefusalNotice::Shown;
            self.window_commands
                .push(WindowManipulation::KittyFileImagesRefused(notice));
        }
    }

    /// Decide whether `cmd` may go on to read the host medium it names, before
    /// anything is opened.
    ///
    /// A command with an inline medium, one under the `allow` policy, and one
    /// the pane is granted proceed. Under `deny` it proceeds to the read gate,
    /// which refuses it. Under `ask` a pane the user denied refuses it at
    /// once, and any other pane keeps it and asks.
    pub(super) fn image_consent_gate(
        &mut self,
        cmd: &KittyGraphicsCommand,
        entry: ImageEntry,
        reply_id: KittyResponseId,
    ) -> ImageGate {
        let Some(medium) = image_file_medium(kitty_medium(&cmd.control)) else {
            return ImageGate::Proceed;
        };
        if self.host_capabilities.kitty_file_transmission != KittyFileTransmission::Ask {
            return ImageGate::Proceed;
        }
        // The read cannot succeed here, so asking would hold the pane's output
        // for nothing. This is the platform's limit, not the user's choice, so
        // no notice is raised.
        if platform_cannot_read(HOST_PLATFORM, medium) {
            self.refuse_image_file(reply_id, cmd.control.quiet, ImageRefusal::Platform);
            return ImageGate::Refused;
        }
        // A path or name that is not text cannot be opened, so asking about it
        // would hold the pane for a read that always fails.
        if std::str::from_utf8(&cmd.payload).is_err() {
            self.refuse_image_file(reply_id, cmd.control.quiet, ImageRefusal::NotText);
            return ImageGate::Refused;
        }
        if self.host_media_read_permitted() {
            return ImageGate::Proceed;
        }
        match self.image_consent.grant {
            PaneImageGrant::Denied => {
                self.refuse_image_file(reply_id, cmd.control.quiet, ImageRefusal::PaneDenied);
                ImageGate::Refused
            }
            PaneImageGrant::Ended => {
                self.refuse_image_file(reply_id, cmd.control.quiet, ImageRefusal::ProgramEnded);
                ImageGate::Refused
            }
            // A granted pane was let through above; this arm keeps the match
            // exhaustive without asking a granted pane again.
            PaneImageGrant::Granted => ImageGate::Proceed,
            PaneImageGrant::Unasked => self.ask_to_read_image(cmd, entry, reply_id, medium),
        }
    }

    /// Keep `cmd`, put a consent request to the user and hold the pane's output
    /// until it is answered.
    fn ask_to_read_image(
        &mut self,
        cmd: &KittyGraphicsCommand,
        entry: ImageEntry,
        reply_id: KittyResponseId,
        medium: ImageFileMedium,
    ) -> ImageGate {
        let quiet = cmd.control.quiet;
        // Held output means no second request can arrive while one waits; if
        // one did, there is no room to keep it.
        if self.image_consent.pending.is_some() {
            self.refuse_image_file(reply_id, quiet, ImageRefusal::NotAsked);
            return ImageGate::Refused;
        }
        // The command is kept and its path shown, so the length is capped
        // before either.
        if cmd.payload.len() > MAX_FT_PATH_BYTES {
            self.refuse_image_file(reply_id, quiet, ImageRefusal::PathTooLong);
            return ImageGate::Refused;
        }
        // The user must see the whole path they are asked to allow, as the
        // file-transfer prompt does: one whose escaped form is cut at the shared
        // display cap hides where it ends, so nothing is read and nothing is
        // asked.
        let shown = String::from_utf8_lossy(&cmd.payload);
        if ShownPath::new(&shown).fit() == PathFit::Cut {
            self.refuse_image_file(reply_id, quiet, ImageRefusal::PathTooLong);
            return ImageGate::Refused;
        }
        let protocol = ConsentProtocol::image_file(medium, &shown);
        match self.request_consent(
            protocol,
            SessionChoice::Offered,
            ProtocolOwner::KittyGraphicsFile,
        ) {
            Ok(id) => {
                let now = Instant::now();
                self.image_consent.pending = Some(PendingImageConsent {
                    id,
                    command: cmd.clone(),
                    entry,
                    reply_id,
                    deadline: now.checked_add(IMAGE_CONSENT_TIMEOUT).unwrap_or(now),
                });
                // The output loop looks at the hold after this output and keeps
                // back what follows.
                self.require_batch_attention();
                ImageGate::Waiting
            }
            Err(refused) => {
                tracing::debug!("Kitty graphics: image consent request not made: {refused:?}");
                self.refuse_image_file(reply_id, quiet, ImageRefusal::NotAsked);
                ImageGate::Refused
            }
        }
    }

    /// Run a kept command again, as `resume` allows.
    fn run_kept_image_command(&mut self, pending: &PendingImageConsent, resume: ResumeGrant) {
        self.image_consent.resume = resume;
        match pending.entry {
            ImageEntry::Single(action) => self.handle_kitty_single(&pending.command, action),
            ImageEntry::AnimationFrame => self.handle_kitty_animation_frame(&pending.command),
        }
        self.image_consent.resume = ResumeGrant::NotGranted;
    }

    /// Refuse a kept command, for `reason`.
    fn refuse_kept_image_command(&mut self, pending: &PendingImageConsent, reason: ImageRefusal) {
        self.refuse_image_file(pending.reply_id, pending.command.control.quiet, reason);
    }

    /// The answer to consent request `id`, which the registry has already
    /// matched to this subsystem.
    ///
    /// Allow runs the kept command, for itself alone. "Allow for this pane"
    /// grants every later host medium too, and runs it. Deny refuses it and
    /// every later one, until the pane closes or the policy changes. A request
    /// nobody was asked about is refused for this command only. Either way the
    /// hold ends here, and the output behind the command is applied by the
    /// pump that follows.
    pub(super) fn settle_image_consent(&mut self, id: ConsentId, answer: ConsentAnswer) {
        let Some(pending) = self.image_consent.pending.take_if(|p| p.id == id) else {
            tracing::debug!("image consent answer matches no waiting request; ignored");
            return;
        };
        match answer {
            ConsentAnswer::Decided(ConsentDecision::Allowed) => {
                self.run_kept_image_command(&pending, ResumeGrant::ThisCommand);
            }
            ConsentAnswer::Decided(ConsentDecision::AllowedForSession) => {
                self.image_consent.grant = PaneImageGrant::Granted;
                self.run_kept_image_command(&pending, ResumeGrant::NotGranted);
            }
            ConsentAnswer::Decided(ConsentDecision::Denied) => {
                self.image_consent.grant = PaneImageGrant::Denied;
                self.refuse_kept_image_command(&pending, ImageRefusal::UserDenied);
            }
            ConsentAnswer::NotAsked(_) => {
                self.refuse_kept_image_command(&pending, ImageRefusal::NotAsked);
            }
        }
    }

    /// How long until the waiting request, if any, is refused for want of an
    /// answer, as of `now`: `Some(ZERO)` once that time has passed.
    #[must_use]
    pub fn time_until_image_consent_expires_at(&self, now: Instant) -> Option<Duration> {
        self.image_consent
            .pending
            .as_ref()
            .map(|pending| pending.deadline.saturating_duration_since(now))
    }

    /// Refuse the waiting request, if its time is up as of `now`: take its
    /// prompt back, answer the program as for any other refusal, and release
    /// the hold. The pane's grant stays as it was, so the next request asks
    /// again.
    pub fn expire_image_consent_at(&mut self, now: Instant) {
        let Some(pending) = self
            .image_consent
            .pending
            .take_if(|pending| now >= pending.deadline)
        else {
            return;
        };
        self.withdraw_consent(pending.id);
        self.refuse_kept_image_command(&pending, ImageRefusal::TimedOut);
    }

    /// The program has ended: take back the waiting request's prompt and drop
    /// the kept command without a reply (nobody is left to read it), and
    /// refuse every later host medium without asking, so the output still
    /// waiting is applied without anything able to hold it again.
    pub(crate) fn end_image_consent_exited(&mut self) {
        if let Some(pending) = self.image_consent.pending.take() {
            self.withdraw_consent(pending.id);
        }
        // A user's denial stays what it was: it keeps its notice behaviour.
        if self.image_consent.grant == PaneImageGrant::Unasked {
            self.image_consent.grant = PaneImageGrant::Ended;
        }
    }

    /// The host's file-transmission policy was `was` and is now whatever
    /// [`Self::host_capabilities`] says.
    ///
    /// A change clears what the user decided for the pane, grant and denial
    /// alike. A waiting request is settled by the new policy: `allow` takes its
    /// prompt back and runs it, `deny` takes it back and refuses it, and `ask`
    /// leaves it waiting.
    pub(super) fn image_consent_policy_changed(&mut self, was: KittyFileTransmission) {
        let now = self.host_capabilities.kitty_file_transmission;
        if was == now {
            return;
        }
        self.image_consent.grant = PaneImageGrant::Unasked;
        if now == KittyFileTransmission::Ask {
            return;
        }
        let Some(pending) = self.image_consent.pending.take() else {
            return;
        };
        self.withdraw_consent(pending.id);
        if now == KittyFileTransmission::Allowed {
            self.run_kept_image_command(&pending, ResumeGrant::NotGranted);
        } else {
            self.refuse_kept_image_command(&pending, ImageRefusal::Policy);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_readable_on_every_platform() {
        for platform in [HostPlatform::OpenBsd, HostPlatform::Other] {
            assert!(!platform_cannot_read(platform, ImageFileMedium::File));
            assert!(!platform_cannot_read(platform, ImageFileMedium::TempFile));
        }
    }

    #[test]
    fn shared_memory_is_refused_on_openbsd_only() {
        assert!(platform_cannot_read(
            HostPlatform::OpenBsd,
            ImageFileMedium::SharedMemory
        ));
        assert!(!platform_cannot_read(
            HostPlatform::Other,
            ImageFileMedium::SharedMemory
        ));
    }

    #[test]
    fn the_current_platform_is_the_one_the_build_targets() {
        assert_eq!(
            HOST_PLATFORM == HostPlatform::OpenBsd,
            cfg!(target_os = "openbsd")
        );
    }

    #[test]
    fn only_the_inline_medium_is_not_a_host_medium() {
        assert_eq!(image_file_medium(KittyTransmission::Direct), None);
        assert_eq!(
            image_file_medium(KittyTransmission::File),
            Some(ImageFileMedium::File)
        );
        assert_eq!(
            image_file_medium(KittyTransmission::TempFile),
            Some(ImageFileMedium::TempFile)
        );
        assert_eq!(
            image_file_medium(KittyTransmission::SharedMemory),
            Some(ImageFileMedium::SharedMemory)
        );
    }

    #[test]
    fn a_pending_request_debug_names_no_path() {
        let pending = PendingImageConsent {
            id: ConsentId::new(3),
            command: KittyGraphicsCommand {
                control: freminal_common::buffer_states::kitty_graphics::KittyControlData::default(
                ),
                payload: b"/SECRET/path.png".to_vec(),
            },
            entry: ImageEntry::AnimationFrame,
            reply_id: KittyResponseId::default(),
            deadline: Instant::now(),
        };
        let text = format!("{pending:?}");
        assert!(!text.contains("SECRET"), "{text}");
        assert!(text.contains("payload_len: 16"), "{text}");
    }

    #[test]
    fn no_refusal_reason_describes_itself_with_a_path() {
        for reason in [
            ImageRefusal::Policy,
            ImageRefusal::UserDenied,
            ImageRefusal::PaneDenied,
            ImageRefusal::ProgramEnded,
            ImageRefusal::Platform,
            ImageRefusal::NotAsked,
            ImageRefusal::TimedOut,
            ImageRefusal::Probe,
            ImageRefusal::PathTooLong,
            ImageRefusal::NotText,
        ] {
            assert_ne!(reason.describe(), "");
            assert!(!reason.describe().contains('/'), "{reason:?}");
        }
    }
}
