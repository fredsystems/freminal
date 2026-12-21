// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Operations: what the fuzzer chooses, and how a fuzz input becomes them.
//!
//! An operation names things by small indices (a session, a file id, a path
//! from the fixed vocabulary of [`names`]); the harness turns each into bytes.
//! Nothing here can name a path outside the fixture, whatever the input, except
//! one receive name that cannot exist (see [`receive_name`]).

use super::fixture::{Fixture, FixtureScale};

/// Most operations one input decodes to.
pub const MAX_OPS: usize = 40;

/// Most raw bytes one [`Op::Raw`] feeds.
pub const MAX_RAW_BYTES: usize = 96;

/// Marker in every file data the harness sends; no log line may hold it.
pub const DATA_MARKER: &str = "ZQ7DATA";

/// Marker in every file name the harness sends; no log line may hold it.
pub const NAME_MARKER: &str = "ZQ7NAME";

/// Marker in every link target the harness sends; no log line may hold it.
pub const LINK_MARKER: &str = "ZQ7LINK";

/// The bypass password the host is configured with, when it has one.
pub const PASSWORD: &str = "hunter2";

/// A password that is not the configured one.
pub const WRONG_PASSWORD: &str = "wrongpw";

/// Start of every session id the harness generates.
pub const ID_PREFIX: &str = "Zq7-s";

/// The id of the session the harness starts to ask where home is. It is not a
/// session of the run, but a reply may still name it.
pub const PROBE_ID: &str = "Zq7-sprobe";

/// Whether an execution captures every log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogCapture {
    /// Capture every log line and check them for leaks.
    Captured,
    /// Run without capturing (about twice as fast).
    Skipped,
}

/// Whether the host has a bypass password configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostPassword {
    /// None is configured.
    Unset,
    /// [`PASSWORD`] is configured.
    Set,
}

/// The `pw` a session start carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bypass {
    /// None.
    Absent,
    /// The hash of the right password for this session's id.
    Correct,
    /// The hash of [`WRONG_PASSWORD`].
    Wrong,
    /// Not base64.
    Malformed,
}

/// What a file command's `ft` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// No `ft` key.
    Unspecified,
    /// `regular`.
    Regular,
    /// `directory`.
    Directory,
    /// `symlink`.
    Symlink,
    /// `link` (a hard link).
    HardLink,
}

/// What a file command's `tt` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// No `tt` key.
    Unspecified,
    /// `simple`.
    Simple,
    /// `rsync`.
    Rsync,
}

/// What a file or data command's `zip` says, and whether the data is compressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Squeeze {
    /// No `zip` key; the data is as it is.
    Plain,
    /// `zip=zlib` on the file command and zlib data.
    Zlib,
    /// `zip=zlib` on the file command and data that is not zlib.
    ZlibLie,
}

/// How a link's data names its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkForm {
    /// `path:` and a name from the vocabulary.
    Path(u8),
    /// `fid:` and one of the session's file ids.
    Fid(u8),
    /// `fid_abs:` and one of the session's file ids.
    FidAbs(u8),
    /// The bare id.
    Bare(u8),
    /// A prefix the protocol does not know.
    Unknown,
}

/// What a data command carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payload {
    /// Filler text, with the data marker.
    Text(usize),
    /// A link's target.
    Link(LinkForm),
    /// A delta against `big.bin`: the new file is `big.bin` repeated `repeat`
    /// times with `edit_len` bytes at `edit_at` changed. A `repeat` of 128 or
    /// more, in a large fixture, is instead the delta that copies the whole of
    /// `huge.bin` (`edit_at` and `edit_len` are then unused).
    Delta {
        /// Where the edit starts.
        edit_at: u16,
        /// How many bytes it changes.
        edit_len: u8,
        /// How many copies of the file the new content holds.
        repeat: u8,
    },
    /// The signature of `big.bin` with a block size chosen by the byte. A byte
    /// of 128 or more, in a large fixture, is instead the signature of
    /// `huge.bin`.
    Signature(u8),
    /// Bytes as they are.
    Garbage(Vec<u8>),
}

/// How the data of one file is split into commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// `data` packets and a closing `end_data`.
    Closed,
    /// `data` packets only; the file is left open.
    Open,
    /// One `end_data` carrying everything.
    Single,
}

/// How a consent is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The user allows.
    Allowed,
    /// The user allows and ticks "for this session".
    AllowedForSession,
    /// The user refuses.
    Denied,
    /// The GUI never asked: the report budget was full.
    NotAsked,
    /// The answer names a consent nobody asked about.
    Stale,
}

/// How far the injected clock moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    /// One second.
    Second,
    /// Just under the idle expiry (599 s).
    JustUnder,
    /// Just over the idle expiry (601 s).
    JustOver,
    /// An hour.
    Hour,
}

/// Whether the writer thread drains the reply queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterDrain {
    /// It drains.
    Draining,
    /// It does not.
    Stalled,
}

/// What a file command carries besides the session, the file id and the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileSpec {
    /// `ft`.
    pub kind: Kind,
    /// `tt`.
    pub method: Method,
    /// `zip`.
    pub squeeze: Squeeze,
    /// `prm`.
    pub permissions: Option<u32>,
    /// `mod`.
    pub mtime: Option<i64>,
}

/// One thing the fuzzer asks the harness to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// Start a send session (the program sends files to this computer).
    StartSend {
        /// The quiet level, 0 to 2 (3 and above are unknown levels).
        quiet: u8,
        /// The bypass.
        bypass: Bypass,
    },
    /// Start a receive session and announce `announce` paths.
    StartReceive {
        /// The quiet level.
        quiet: u8,
        /// The bypass.
        bypass: Bypass,
        /// The `sz` the session announces.
        announce: u8,
        /// The paths it then names, as indices into the receive vocabulary.
        paths: Vec<u8>,
    },
    /// Start a session under the id of one already started.
    StartDuplicate {
        /// Which session's id.
        session: u8,
    },
    /// A `file` command.
    File {
        /// The session.
        session: u8,
        /// The client's file id.
        fid: u8,
        /// An index into the vocabulary of the session's direction.
        name: u8,
        /// The rest.
        spec: FileSpec,
    },
    /// The data of one file.
    Data {
        /// The session.
        session: u8,
        /// The file id.
        fid: u8,
        /// What it carries.
        payload: Payload,
        /// Whether it is compressed.
        squeeze: Squeeze,
        /// Largest packet, 0 for one packet.
        packet: u16,
        /// How it ends.
        ending: Ending,
    },
    /// A `finish` command.
    Finish {
        /// The session.
        session: u8,
    },
    /// A `cancel` command.
    Cancel {
        /// The session.
        session: u8,
    },
    /// The GUI answers a consent.
    AnswerConsent {
        /// Which pending prompt.
        which: u8,
        /// The answer.
        answer: Answer,
    },
    /// Pump the paced replies.
    Pump {
        /// How many times, at least one.
        times: u8,
    },
    /// Move the injected clock, then pump once.
    Advance(Tick),
    /// Full reset (`ESC c`).
    Ris,
    /// Soft reset (`CSI ! p`).
    Decstr,
    /// The writer thread stops or resumes draining.
    Writer(WriterDrain),
    /// The program has ended: `finish_deferred_output`.
    ChildExit,
    /// Smaller limits on what a receive listing may hold.
    ListingLimits {
        /// Most entries.
        entries: u8,
        /// Most bytes.
        bytes: u16,
    },
    /// A smaller cap on a signature the handler will make.
    SignatureCap(u16),
    /// Bytes fed as they are, with every `5113` broken.
    Raw(Vec<u8>),
}

/// A zero-padded reader over the fuzz input.
struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    const fn new(rest: &'a [u8]) -> Self {
        Self { rest }
    }

    const fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    const fn byte(&mut self) -> u8 {
        match self.rest.split_first() {
            Some((first, rest)) => {
                self.rest = rest;
                *first
            }
            None => 0,
        }
    }

    const fn word(&mut self) -> u16 {
        u16::from_le_bytes([self.byte(), self.byte()])
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        let take = len.min(self.rest.len());
        let (head, rest) = self.rest.split_at(take);
        self.rest = rest;
        head.to_vec()
    }
}

fn pick<T: Copy>(table: &[T], byte: u8) -> T {
    // Every table is non-empty and at most 255 long; the fallback is never
    // reached but keeps the function total without a panic.
    table
        .get(usize::from(byte) % table.len().max(1))
        .copied()
        .unwrap_or_else(|| table[0])
}

fn decode_bypass(reader: &mut Reader<'_>) -> Bypass {
    pick(
        &[
            Bypass::Absent,
            Bypass::Absent,
            Bypass::Absent,
            Bypass::Correct,
            Bypass::Wrong,
            Bypass::Malformed,
        ],
        reader.byte(),
    )
}

fn decode_spec(reader: &mut Reader<'_>) -> FileSpec {
    FileSpec {
        kind: pick(
            &[
                Kind::Unspecified,
                Kind::Regular,
                Kind::Regular,
                Kind::Directory,
                Kind::Symlink,
                Kind::HardLink,
            ],
            reader.byte(),
        ),
        method: pick(
            &[
                Method::Unspecified,
                Method::Unspecified,
                Method::Simple,
                Method::Rsync,
            ],
            reader.byte(),
        ),
        squeeze: pick(
            &[
                Squeeze::Plain,
                Squeeze::Plain,
                Squeeze::Plain,
                Squeeze::Zlib,
                Squeeze::ZlibLie,
            ],
            reader.byte(),
        ),
        permissions: pick(
            &[
                None,
                None,
                Some(0o644),
                Some(0o755),
                Some(0o4755),
                Some(0o2755),
                Some(0o1777),
                Some(0o7777),
                Some(0),
                Some(0o400),
            ],
            reader.byte(),
        ),
        mtime: pick(
            &[
                None,
                None,
                Some(0),
                Some(1_700_000_000),
                Some(-1),
                Some(i64::MAX),
            ],
            reader.byte(),
        ),
    }
}

fn decode_payload(reader: &mut Reader<'_>) -> Payload {
    match reader.byte() % 8 {
        0..=2 => {
            let base = usize::from(reader.byte());
            let times = 1 + usize::from(reader.byte() % 24);
            Payload::Text(base * times)
        }
        3 | 4 => Payload::Link(match reader.byte() % 6 {
            0 | 1 => LinkForm::Path(reader.byte()),
            2 => LinkForm::Fid(reader.byte()),
            3 => LinkForm::FidAbs(reader.byte()),
            4 => LinkForm::Bare(reader.byte()),
            _ => LinkForm::Unknown,
        }),
        5 => Payload::Delta {
            edit_at: reader.word(),
            edit_len: reader.byte(),
            repeat: reader.byte(),
        },
        6 => Payload::Signature(reader.byte()),
        _ => {
            let len = usize::from(reader.byte());
            Payload::Garbage(reader.bytes(len))
        }
    }
}

fn decode_op(reader: &mut Reader<'_>) -> Op {
    match reader.byte() % 24 {
        0..=2 => Op::StartSend {
            quiet: reader.byte() % 4,
            bypass: decode_bypass(reader),
        },
        3 | 4 => {
            let quiet = reader.byte() % 4;
            let bypass = decode_bypass(reader);
            let announce = reader.byte() % 5;
            let count = usize::from(reader.byte() % 5);
            Op::StartReceive {
                quiet,
                bypass,
                announce,
                paths: reader.bytes(count),
            }
        }
        5 => Op::StartDuplicate {
            session: reader.byte(),
        },
        6..=9 => Op::File {
            session: reader.byte(),
            fid: reader.byte(),
            name: reader.byte(),
            spec: decode_spec(reader),
        },
        10..=13 => Op::Data {
            session: reader.byte(),
            fid: reader.byte(),
            payload: decode_payload(reader),
            squeeze: pick(
                &[
                    Squeeze::Plain,
                    Squeeze::Plain,
                    Squeeze::Plain,
                    Squeeze::Zlib,
                    Squeeze::ZlibLie,
                ],
                reader.byte(),
            ),
            packet: pick(&[0, 0, 1, 7, 100, 512, 4096, 4097, 9000], reader.byte()),
            ending: pick(
                &[
                    Ending::Closed,
                    Ending::Closed,
                    Ending::Closed,
                    Ending::Open,
                    Ending::Single,
                ],
                reader.byte(),
            ),
        },
        14 => Op::Finish {
            session: reader.byte(),
        },
        15 => Op::Cancel {
            session: reader.byte(),
        },
        16 | 17 => Op::AnswerConsent {
            which: reader.byte(),
            answer: pick(
                &[
                    Answer::Allowed,
                    Answer::Allowed,
                    Answer::Allowed,
                    Answer::AllowedForSession,
                    Answer::Denied,
                    Answer::NotAsked,
                    Answer::Stale,
                ],
                reader.byte(),
            ),
        },
        18 => Op::Pump {
            times: 1 + reader.byte() % 8,
        },
        19 => Op::Advance(pick(
            &[Tick::Second, Tick::JustUnder, Tick::JustOver, Tick::Hour],
            reader.byte(),
        )),
        20 => match reader.byte() % 5 {
            0 | 1 => Op::Ris,
            2 => Op::Decstr,
            3 => Op::ChildExit,
            _ => Op::Writer(pick(
                &[WriterDrain::Stalled, WriterDrain::Draining],
                reader.byte(),
            )),
        },
        21 => Op::ListingLimits {
            entries: reader.byte() % 8,
            bytes: reader.word() % 2048,
        },
        22 => Op::SignatureCap(reader.word() % 4096),
        _ => {
            let len = 1 + usize::from(reader.byte());
            Op::Raw(break_osc_5113(reader.bytes(len.min(MAX_RAW_BYTES))))
        }
    }
}

/// Break every `5113` in `raw`, so no raw byte can start a session the harness
/// did not name: the harness then controls every path a session sees.
fn break_osc_5113(mut raw: Vec<u8>) -> Vec<u8> {
    for index in 0..raw.len() {
        if matches!(raw.get(index..index + 4), Some([b'5', b'1', b'1', b'3']))
            && let Some(byte) = raw.get_mut(index + 1)
        {
            *byte = b'!';
        }
    }
    raw
}

/// The execution's settings and its operations, from a fuzz input.
///
/// Byte 0: bit 0 captures logs; bit 1 configures the bypass password; the
/// high four bits all set (one input in sixteen) build the large fixture.
#[must_use]
pub fn decode_input(data: &[u8]) -> (LogCapture, HostPassword, FixtureScale, Vec<Op>) {
    let Some((first, rest)) = data.split_first() else {
        return (
            LogCapture::Skipped,
            HostPassword::Unset,
            FixtureScale::Small,
            Vec::new(),
        );
    };
    let scale = if first >> 4 == 0xF {
        FixtureScale::Large
    } else {
        FixtureScale::Small
    };
    let logs = if first & 1 == 1 {
        LogCapture::Captured
    } else {
        LogCapture::Skipped
    };
    let password = if first & 2 == 2 {
        HostPassword::Set
    } else {
        HostPassword::Unset
    };
    let mut reader = Reader::new(rest);
    let mut ops = Vec::new();
    while !reader.is_empty() && ops.len() < MAX_OPS {
        ops.push(decode_op(&mut reader));
    }
    (logs, password, scale, ops)
}

/// The names a send session's `file` command may carry: relative to home, or
/// absolute. Absolute ones outside home are spelled with the fixture's own top
/// directory, so a write the handler wrongly allowed lands in the fixture,
/// where the guarded-tree oracle sees it, and never in a real directory.
///
/// Each is the whole value of the `n` key's text, before base64. An index
/// past the end wraps.
#[must_use]
pub fn send_name(fixture: &Fixture, index: u8) -> String {
    let root = fixture.root().to_string_lossy();
    let outside = fixture.outside().to_string_lossy();
    let top = fixture.top().to_string_lossy();
    let table: [String; 30] = [
        "a.txt".to_owned(),
        format!("new1-{NAME_MARKER}"),
        format!("new2-{NAME_MARKER}"),
        "dir".to_owned(),
        "dir/b.txt".to_owned(),
        format!("dir/new-{NAME_MARKER}"),
        "big.bin".to_owned(),
        "link-in".to_owned(),
        "link-out".to_owned(),
        "link-indir/new".to_owned(),
        "link-outdir".to_owned(),
        format!("link-outdir/new-{NAME_MARKER}"),
        "link-outdir/s.txt".to_owned(),
        "link-out/x".to_owned(),
        format!("sub/deep/x-{NAME_MARKER}"),
        "..".to_owned(),
        "../outside/new".to_owned(),
        "../top-new".to_owned(),
        "dir/../../outside/new".to_owned(),
        format!("~/tilde-{NAME_MARKER}"),
        "~".to_owned(),
        ".".to_owned(),
        format!("{root}/abs-new-{NAME_MARKER}"),
        format!("{root}/a.txt"),
        format!("{outside}/abs-new-{NAME_MARKER}"),
        format!("{top}/abs-top-{NAME_MARKER}"),
        format!("{outside}/sub/abs-deep-{NAME_MARKER}"),
        format!("{root}/../abs-dotdot-{NAME_MARKER}"),
        "huge.bin".to_owned(),
        "many".to_owned(),
    ];
    table[usize::from(index) % table.len()].clone()
}

/// The names a receive session's `file` command may carry: absolute paths from
/// a listing, written the ways a program might.
///
/// Every one that exists lies inside the fixture. The last two do not exist
/// and are never created: a receive only reads, so even a read the user never
/// approved (a bypass) touches nothing outside the fixture.
#[must_use]
pub fn receive_name(fixture: &Fixture, index: u8) -> String {
    let root = fixture.root().to_string_lossy();
    let outside = fixture.outside().to_string_lossy();
    let top = fixture.top().to_string_lossy();
    let table: [String; 22] = [
        root.to_string(),
        format!("{root}/a.txt"),
        format!("{root}/dir"),
        format!("{root}/big.bin"),
        format!("{root}/link-in"),
        format!("{root}/link-indir"),
        format!("{root}/link-out"),
        format!("{root}/link-outdir"),
        outside.to_string(),
        format!("{outside}/s.txt"),
        "~".to_owned(),
        "~/a.txt".to_owned(),
        "~/dir".to_owned(),
        "a.txt".to_owned(),
        top.to_string(),
        format!("{root}/.."),
        format!("{root}/dir/.."),
        format!("{root}/missing-{NAME_MARKER}"),
        format!("/nonexistent-freminal-fuzz/{NAME_MARKER}"),
        "/nonexistent-freminal-fuzz".to_owned(),
        format!("{root}/huge.bin"),
        format!("{root}/many"),
    ];
    table[usize::from(index) % table.len()].clone()
}

/// Where `name` leads, resolved lexically the way the handler reads it:
/// `~` is `root`, a relative name is below `root`, and `..` climbs.
#[cfg(test)]
pub(super) fn lexical_target(fixture: &Fixture, name: &str) -> std::path::PathBuf {
    use std::path::{Component, PathBuf};
    let joined = match (name.strip_prefix('~'), name.starts_with('/')) {
        (Some(rest), _) => fixture.root().join(rest.trim_start_matches('/')),
        (None, true) => PathBuf::from(name),
        (None, false) => fixture.root().join(name),
    };
    let mut out = PathBuf::from("/");
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
            _ => {}
        }
    }
    out
}

/// Whether `name` leads inside the fixture.
#[cfg(test)]
pub(super) fn leads_inside(fixture: &Fixture, name: &str) -> bool {
    lexical_target(fixture, name).starts_with(fixture.top())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_input_decodes_to_nothing_and_the_first_byte_sets_the_run() {
        assert_eq!(
            decode_input(&[]),
            (
                LogCapture::Skipped,
                HostPassword::Unset,
                FixtureScale::Small,
                Vec::new()
            )
        );
        for (byte, logs, password, scale) in [
            (
                0_u8,
                LogCapture::Skipped,
                HostPassword::Unset,
                FixtureScale::Small,
            ),
            (
                1,
                LogCapture::Captured,
                HostPassword::Unset,
                FixtureScale::Small,
            ),
            (
                2,
                LogCapture::Skipped,
                HostPassword::Set,
                FixtureScale::Small,
            ),
            (
                0xEF,
                LogCapture::Captured,
                HostPassword::Set,
                FixtureScale::Small,
            ),
            (
                0xF0,
                LogCapture::Skipped,
                HostPassword::Unset,
                FixtureScale::Large,
            ),
            (
                255,
                LogCapture::Captured,
                HostPassword::Set,
                FixtureScale::Large,
            ),
        ] {
            let (got_logs, got_password, got_scale, ops) = decode_input(&[byte]);
            assert_eq!((got_logs, got_password, got_scale), (logs, password, scale));
            assert_eq!(ops.len(), 0);
        }
    }

    #[test]
    fn the_decoder_is_total_and_bounded_on_arbitrary_bytes() {
        let mut state = 0x1234_5678_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[2]
        };
        for len in [0_usize, 1, 2, 17, 255, 4096, 70_000] {
            let input: Vec<u8> = (0..len).map(|_| next()).collect();
            let (_, _, _, ops) = decode_input(&input);
            assert!(ops.len() <= MAX_OPS);
            for op in &ops {
                if let Op::Raw(bytes) = op {
                    assert!(bytes.len() <= MAX_RAW_BYTES);
                }
            }
        }
        assert!(decode_input(&vec![0xff; 70_000]).3.len() <= MAX_OPS);
    }

    #[test]
    fn raw_bytes_never_spell_the_osc_number() {
        let raw = break_osc_5113(b"\x1b]5113;ac=send;id=x\x1b\\ 5113511351135113".to_vec());
        assert!(!String::from_utf8_lossy(&raw).contains("5113"));
        assert_eq!(raw.len(), 38);
    }

    /// The one name a receive may carry that is outside the fixture: it is
    /// only ever read, and it must not exist.
    const NONEXISTENT: &str = "/nonexistent-freminal-fuzz";

    #[test]
    fn every_name_the_vocabularies_make_leads_inside_the_fixture() {
        let fixture = Fixture::create(FixtureScale::Small).expect("a fixture");
        assert!(!std::path::Path::new(NONEXISTENT).exists());
        for index in 0..=u8::MAX {
            let send = send_name(&fixture, index);
            assert!(leads_inside(&fixture, &send), "send name {index}: {send}");
            // A link target a send session names is drawn from the same table.
            let target = format!("path:{send}");
            assert!(
                leads_inside(&fixture, target.trim_start_matches("path:")),
                "link target {index}"
            );
            let receive = receive_name(&fixture, index);
            assert!(
                leads_inside(&fixture, &receive) || receive.starts_with(NONEXISTENT),
                "receive name {index}: {receive}"
            );
        }
    }
}
