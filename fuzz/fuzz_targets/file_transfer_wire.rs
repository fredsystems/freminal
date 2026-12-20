//! Fuzz the kitty file-transfer (OSC 5113) wire types.
//!
//! Two halves, both on every input:
//!
//! - **Parse.** The input is the body of `ESC ] 5113 ; <body> ST`, handed to
//!   `parse_file_transfer`. A parsed command is `Debug`-formatted (plain and
//!   pretty), which exercises the redacting `Debug` implementations.
//! - **Reply.** The input also builds an `FtReply`: byte 0 picks the variant and
//!   the status, and the rest is split at every `0xFF` byte (never valid UTF-8,
//!   so it cannot occur inside a string) into the ids, names and data. The reply
//!   is serialised and `Debug`-formatted.
//!
//! Invariants asserted: a serialised reply is printable ASCII (so no control
//! byte can end or inject into the OSC that frames it), starts with `5113;ac=`,
//! carries no `=` padding in any value, and parses back as a command. A
//! command's `Debug` output depends on the length of its name, not its bytes.
//!
//! The target touches no files: the parser and the serialiser are pure.

#![no_main]

use freminal_common::buffer_states::file_transfer::{
    FtDataEnd, FtError, FtFileType, FtName, FtReply, FtStatus, FtTransmission, SafeString,
};
use freminal_terminal_emulator::ansi_components::osc_file_transfer::parse_file_transfer;
use libfuzzer_sys::fuzz_target;

/// Every error, so the first byte can pick one.
const ERRORS: [FtError; 23] = [
    FtError::RefusedByUser,
    FtError::Disabled,
    FtError::NotAsked,
    FtError::PathRefused,
    FtError::InvalidName,
    FtError::DuplicateFileId,
    FtError::InvalidData,
    FtError::WriteFailed,
    FtError::ReadFailed,
    FtError::NotFound,
    FtError::IsDirectory,
    FtError::UnknownLinkTarget,
    FtError::UnknownLinkFile,
    FtError::TooManyFiles,
    FtError::TooManyFileSpecs,
    FtError::NoFiles,
    FtError::SymlinkUnsupported,
    FtError::InvalidDelta,
    FtError::SignatureTooLarge,
    FtError::CommitFailed,
    FtError::PacketTooLarge,
    FtError::PacketLost,
    FtError::ProtocolViolation,
];

/// The reply the input describes, or `None` when a required id is not a valid
/// `safe_string`.
fn build_reply(data: &[u8]) -> Option<FtReply> {
    let (&head, rest) = data.split_first()?;
    let mut pieces = rest.split(|b| *b == 0xff);
    let mut piece = || pieces.next().unwrap_or_default();
    let id = SafeString::from_bytes(piece())?;
    let file_id = SafeString::from_bytes(piece());
    let text = String::from_utf8_lossy(piece()).into_owned();
    let bytes = piece().to_vec();
    let number = u64::from(head);

    Some(match head % 4 {
        0 => FtReply::Status {
            id,
            file_id,
            status: match (head >> 2) & 0x7 {
                0 => FtStatus::Ok,
                1 => FtStatus::Started,
                2 => FtStatus::Progress,
                3 => FtStatus::Canceled,
                _ => FtStatus::Error(ERRORS[usize::from(head >> 3) % ERRORS.len()]),
            },
            size: (head & 0x80 != 0).then_some(number),
            transmission: match (head >> 5) & 0x3 {
                0 => None,
                1 => Some(FtTransmission::Simple),
                _ => Some(FtTransmission::Rsync),
            },
            name: (head & 0x40 != 0).then_some(text),
        },
        1 => FtReply::ListingEntry {
            id,
            file_id: file_id?,
            entry_id: SafeString::from_bytes(&bytes)?,
            parent: SafeString::from_bytes(text.as_bytes()),
            name: text,
            size: number,
            mtime: i64::from(head) - 128,
            permissions: u32::from(head),
            file_type: match (head >> 2) & 0x3 {
                0 => FtFileType::Regular,
                1 => FtFileType::Directory,
                2 => FtFileType::Symlink,
                _ => FtFileType::Link,
            },
            link_target: SafeString::from_bytes(&bytes),
        },
        2 => FtReply::ListingDone { id, home: text },
        _ => FtReply::Data {
            id,
            file_id: file_id?,
            chunk: bytes,
            end: if head & 0x4 == 0 {
                FtDataEnd::More
            } else {
                FtDataEnd::Last
            },
        },
    })
}

fuzz_target!(|data: &[u8]| {
    if let Some(command) = parse_file_transfer(data) {
        let shown = format!("{command:?} {command:#?}");
        // Debug shows a name only as its length: the same command with a
        // different name of the same length prints identically. Comparing the
        // two avoids matching the name's text against fields Debug prints.
        if let FtName::Valid(name) = &command.name {
            let filler = if name.bytes().all(|b| b == b'a') {
                'b'
            } else {
                'a'
            };
            let mut other = command.clone();
            other.name = FtName::Valid(filler.to_string().repeat(name.len()));
            assert_eq!(
                shown,
                format!("{other:?} {other:#?}"),
                "a name reached Debug output"
            );
        }
    }

    if let Some(reply) = build_reply(data) {
        let mut body = String::new();
        reply.serialize_into(&mut body);
        let _ = format!("{reply:?} {:?}", reply.class());

        assert!(
            body.bytes().all(|b| (0x20..0x7f).contains(&b)),
            "reply is not printable ASCII"
        );
        assert!(body.starts_with("5113;ac="), "reply has no introducer");
        for item in body.split(';').skip(1) {
            if let Some((_, value)) = item.split_once('=') {
                assert!(!value.ends_with('='), "padded base64 in a reply");
            }
        }
        let Some(rest) = body.strip_prefix("5113;") else {
            return;
        };
        assert!(
            parse_file_transfer(rest.as_bytes()).is_some(),
            "reply does not parse back as a command"
        );
    }
});
