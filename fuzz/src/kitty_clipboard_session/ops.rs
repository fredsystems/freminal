// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Operations: what the fuzzer chooses, and the decoder from bytes to them.

use freminal_common::buffer_states::consent::ConsentNotAsked;
use freminal_common::buffer_states::kitty_clipboard::{
    ClipboardLocation, MAX_REQUEST_TAG_BYTES, RequestTag,
};
use freminal_common::config::KittyClipboardReadPolicy;
use freminal_terminal_emulator::io::KittyClipboardStatus;

/// Most operations one input decodes to.
pub(super) const MAX_OPS: usize = 256;

/// Most bytes one [`Op::Raw`] carries.
pub(super) const MAX_RAW_BYTES: usize = 256;

/// Most entries (MIME types) a decoded write carries: past the terminal's own
/// cap of 64, so the over-cap answer is reachable.
pub(super) const MAX_WRITE_ENTRIES: usize = 80;

/// Most MIME names a decoded read, listing or paste event carries: past the
/// terminal's read cap of 64.
pub(super) const MAX_NAMES: usize = 72;

/// Most bytes one decoded data item materialises to.
pub(super) const MAX_DATUM_BYTES: usize = 1280 * 1024;

/// Most bytes all the ordinary (not large) data items of one input materialise
/// to. Every byte costs the emulator roughly a microsecond under
/// instrumentation, so this keeps an average execution in the low milliseconds.
pub(super) const ORDINARY_DATA_BYTES: usize = 8 * 1024;

/// The size byte from which a data item may be tens of kilobytes.
pub(super) const MID_DATA_FROM: u8 = 200;

/// The size byte that, with a fuzzer-chosen length divisible by four, makes the
/// data the fake GUI supplies for a read more than a megabyte: past
/// `MAX_PACED_BYTES_PER_PUMP`, which is what reaches the paced writer's yield
/// path. It is rare and only the GUI's answers use it: data a program writes is
/// parsed byte by byte, which costs hundreds of milliseconds per megabyte under
/// instrumentation, while the 64 MiB write cap is out of reach either way.
pub(super) const LARGE_DATA_BYTE: u8 = 255;

/// Most bytes all the data items of an input that captures logs materialise to.
pub(super) const CAPTURED_DATA_BYTES: usize = 4 * 1024;

/// Most fuzzer-chosen bytes in one data item, secret or name before the
/// marker and the repeat count are applied.
const MAX_FUZZ_BYTES: usize = 32;

/// Marker in every clipboard payload the harness generates.
pub(super) const DATA_MARKER: &[u8] = b"FUZZ-DATA-7f3a";

/// Marker in every MIME name the harness generates (after `text/`).
pub(super) const MIME_MARKER: &str = "x-fuzz-mime-7f3a";

/// Marker in every `pw` the harness generates.
pub(super) const PW_MARKER: &[u8] = b"FUZZ-PW-7f3a-";

/// Marker in every `name` the harness generates.
pub(super) const NAME_MARKER: &[u8] = b"FUZZ-NAME-7f3a";

/// Marker in the text the harness prints on the screen after each raw feed.
pub(super) const TEXT_MARKER: &[u8] = b"FUZZ-TEXT-7f3a";

/// Characters that survive in an `id` only to be stripped by the terminal.
const TAG_JUNK: &[u8] = b" !@#$%^&*()[]{}<>?~|,/";

/// The status codes the fake GUI answers a write with.
pub(super) const ALL_STATUSES: [KittyClipboardStatus; 7] = [
    KittyClipboardStatus::Done,
    KittyClipboardStatus::Einval,
    KittyClipboardStatus::Enosys,
    KittyClipboardStatus::Eperm,
    KittyClipboardStatus::Eio,
    KittyClipboardStatus::Efbig,
    KittyClipboardStatus::Ebusy,
];

/// The statuses a read can fail with.
const ERROR_STATUSES: [KittyClipboardStatus; 6] = [
    KittyClipboardStatus::Einval,
    KittyClipboardStatus::Enosys,
    KittyClipboardStatus::Eperm,
    KittyClipboardStatus::Eio,
    KittyClipboardStatus::Efbig,
    KittyClipboardStatus::Ebusy,
];

/// What an `id` looks like on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagShape {
    /// No `id` item at all.
    Absent,
    /// The harness-unique text.
    Plain,
    /// The unique text with characters between its own that the terminal
    /// strips.
    Noisy,
    /// The unique text followed by enough to pass the terminal's length cap.
    Long,
    /// Only characters the terminal strips, so the tag is empty.
    JunkOnly,
}

/// A request's `id`: its shape and a fuzzer-chosen amount of padding or noise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagSpec {
    /// How the `id` is written.
    pub shape: TagShape,
    /// How much noise or padding the shape adds.
    pub pad: u8,
}

impl TagSpec {
    /// The bytes after `id=`, or `None` when the request has no `id` item.
    /// `unique` is the harness-unique text of this request.
    #[must_use]
    pub fn wire_bytes(self, unique: &str) -> Option<Vec<u8>> {
        match self.shape {
            TagShape::Absent => None,
            TagShape::Plain => Some(unique.as_bytes().to_vec()),
            TagShape::Noisy => {
                let mut out = Vec::new();
                for (index, byte) in unique.bytes().enumerate() {
                    out.push(byte);
                    if (usize::from(self.pad) + index) % 3 == 0 {
                        let junk = TAG_JUNK
                            .get((usize::from(self.pad) + index) % TAG_JUNK.len())
                            .copied()
                            .unwrap_or(b'!');
                        out.push(junk);
                    }
                }
                Some(out)
            }
            TagShape::Long => {
                let mut out = unique.as_bytes().to_vec();
                out.resize(
                    out.len()
                        .saturating_add(MAX_REQUEST_TAG_BYTES)
                        .saturating_add(usize::from(self.pad)),
                    b'a',
                );
                Some(out)
            }
            TagShape::JunkOnly => {
                let len = 1 + usize::from(self.pad) % 16;
                Some(
                    (0..len)
                        .map(|n| TAG_JUNK.get(n % TAG_JUNK.len()).copied().unwrap_or(b'!'))
                        .collect(),
                )
            }
        }
    }

    /// The tag the terminal echoes for this `id`: the wire bytes, sanitised
    /// the way the terminal does it. `None` when nothing is left.
    #[must_use]
    pub fn echoed(self, unique: &str) -> Option<String> {
        let wire = self.wire_bytes(unique)?;
        RequestTag::sanitise(&wire).map(|tag| tag.as_str().to_owned())
    }
}

/// What a MIME name looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MimeShape {
    /// `text/` plus the marker and the tail byte: a usable type.
    Marked,
    /// `text/plain`.
    TextPlain,
    /// `UTF8_STRING`.
    Utf8String,
    /// `image/png`.
    Png,
    /// A marked name with a space inside, which reads as two names.
    WithSpace,
    /// A marked name past the terminal's length cap.
    TooLong,
    /// The empty name.
    Empty,
    /// A marked name with a control character in it.
    Control,
}

/// A MIME name chosen by the fuzzer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MimeSpec {
    /// The kind of name.
    pub shape: MimeShape,
    /// Makes marked names distinct.
    pub tail: u8,
}

impl MimeSpec {
    /// The name's bytes.
    #[must_use]
    pub fn name_bytes(self) -> Vec<u8> {
        let marked = format!("text/{MIME_MARKER}-{}", self.tail).into_bytes();
        match self.shape {
            MimeShape::Marked => marked,
            MimeShape::TextPlain => b"text/plain".to_vec(),
            MimeShape::Utf8String => b"UTF8_STRING".to_vec(),
            MimeShape::Png => b"image/png".to_vec(),
            MimeShape::WithSpace => {
                let mut out = marked;
                out.extend_from_slice(b" b");
                out
            }
            MimeShape::TooLong => {
                let mut out = marked;
                out.resize(out.len().saturating_add(260), b'x');
                out
            }
            MimeShape::Empty => Vec::new(),
            MimeShape::Control => {
                let mut out = marked;
                out.push(0x01);
                out
            }
        }
    }
}

/// Whether clipboard data carries the harness marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerUse {
    /// The marker comes first.
    Marked,
    /// Only the fuzzer's bytes.
    Unmarked,
}

/// A clipboard payload: a unit of bytes repeated to reach size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataSpec {
    /// Whether the unit starts with [`DATA_MARKER`].
    pub marker: MarkerUse,
    /// The fuzzer's bytes of the unit.
    pub fuzz: Vec<u8>,
    /// How many times the unit repeats (at least 1).
    pub repeat: usize,
}

impl DataSpec {
    fn unit(&self) -> Vec<u8> {
        let mut unit = Vec::new();
        if self.marker == MarkerUse::Marked {
            unit.extend_from_slice(DATA_MARKER);
        }
        unit.extend_from_slice(&self.fuzz);
        unit
    }

    /// The payload's size in bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        let unit = usize::from(self.marker == MarkerUse::Marked)
            .saturating_mul(DATA_MARKER.len())
            .saturating_add(self.fuzz.len());
        unit.saturating_mul(self.repeat.max(1))
    }

    /// Whether the payload has no bytes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The payload.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let unit = self.unit();
        let mut out = Vec::with_capacity(unit.len().saturating_mul(self.repeat.max(1)));
        for _ in 0..self.repeat.max(1) {
            out.extend_from_slice(&unit);
        }
        out
    }
}

/// A `pw` or `name` the request may carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretSpec {
    /// The key is left out.
    Absent,
    /// The key is there with no bytes.
    Empty,
    /// The harness marker followed by these bytes.
    Marked(Vec<u8>),
}

impl SecretSpec {
    /// The bytes behind the key, `None` when the key is left out.
    #[must_use]
    pub fn bytes(&self, marker: &[u8]) -> Option<Vec<u8>> {
        match self {
            Self::Absent => None,
            Self::Empty => Some(Vec::new()),
            Self::Marked(fuzz) => {
                let mut out = marker.to_vec();
                out.extend_from_slice(fuzz);
                Some(out)
            }
        }
    }
}

/// One MIME type of a write: its name and data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntrySpec {
    /// The type's name.
    pub mime: MimeSpec,
    /// Its data.
    pub data: DataSpec,
}

/// An alias packet: the aliases of one of the write's types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasSpec {
    /// Which entry (modulo the entry count) the aliases point at.
    pub target: u8,
    /// The alias names.
    pub aliases: Vec<MimeSpec>,
}

/// The byte that cuts an unfinished packet short.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelByte {
    /// CAN (0x18).
    Can,
    /// SUB (0x1A).
    Sub,
}

impl CancelByte {
    pub(super) const fn byte(self) -> u8 {
        match self {
            Self::Can => 0x18,
            Self::Sub => 0x1a,
        }
    }
}

/// How a write ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteEnd {
    /// The empty `wdata` packet.
    Complete,
    /// A `wdata` packet whose payload is not base64.
    BadBase64,
    /// The end packet is cut short by CAN or SUB.
    Cancelled(CancelByte),
    /// The write simply stops: no end packet.
    StopEarly,
}

/// A whole write, as the program sends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteSpec {
    /// The request's `id`.
    pub tag: TagSpec,
    /// Which selection.
    pub location: ClipboardLocation,
    /// The types, in order.
    pub entries: Vec<EntrySpec>,
    /// The alias packets.
    pub aliases: Vec<AliasSpec>,
    /// Picks where the data is split into `wdata` packets (and a few layout
    /// choices: bit 0 puts the `id` on every packet, bit 1 sends the aliases
    /// first).
    pub split_seed: u8,
    /// How the write ends.
    pub end: WriteEnd,
}

/// A read of types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadSpec {
    /// The request's `id`.
    pub tag: TagSpec,
    /// Which selection.
    pub location: ClipboardLocation,
    /// The types asked for.
    pub types: Vec<MimeSpec>,
    /// The request's `pw`.
    pub pw: SecretSpec,
    /// The request's `name`.
    pub name: SecretSpec,
}

/// How the fake GUI answers a consent request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentChoice {
    /// The user allows it.
    Allowed,
    /// The user allows it for the session.
    AllowedForSession,
    /// The user refuses.
    Denied,
    /// Nobody was asked, for this reason.
    NotAsked(ConsentNotAsked),
    /// An id nobody is waiting for.
    Stale,
}

/// The fake GUI's answer to a read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutcomeSpec {
    /// Bytes for these types: each pick chooses one of the requested names
    /// (by index, modulo) and gives its data.
    Types(Vec<(u8, DataSpec)>),
    /// The types the selection holds.
    List(Vec<MimeSpec>),
    /// The read failed with this status.
    Error(KittyClipboardStatus),
}

/// What an operation does to mode `?5522`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeAction {
    /// `CSI ? 5522 h`.
    Set,
    /// `CSI ? 5522 l`.
    Reset,
    /// `CSI ? 5522 $ p`.
    Query,
}

/// Whether the harness drains the write channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterDrain {
    /// The writer reads: replies leave the queue.
    Draining,
    /// The writer has stopped reading.
    Stalled,
}

/// One step of a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// A whole write.
    Write(WriteSpec),
    /// A read of types.
    Read(ReadSpec),
    /// A request for the list of types.
    List {
        /// The request's `id`.
        tag: TagSpec,
        /// Which selection.
        location: ClipboardLocation,
    },
    /// The fake GUI answers a consent request.
    AnswerConsent {
        /// Which pending request (modulo the number pending).
        which: u8,
        /// The answer.
        answer: ConsentChoice,
    },
    /// The fake GUI answers a read.
    AnswerRead {
        /// Which pending read (modulo the number pending).
        which: u8,
        /// The answer.
        outcome: OutcomeSpec,
    },
    /// The fake GUI answers a write.
    AnswerWrite {
        /// Which pending write (modulo the number pending).
        which: u8,
        /// The status.
        status: KittyClipboardStatus,
    },
    /// The user pastes while the paste-events mode is on.
    PasteEvent {
        /// Which selection.
        location: ClipboardLocation,
        /// The types it holds.
        listing: Vec<MimeSpec>,
    },
    /// A read that carries the password of the latest paste event.
    ReadWithPastePassword {
        /// The request's `id`.
        tag: TagSpec,
        /// Which selection the read names.
        location: ClipboardLocation,
        /// The request's `name`.
        name: SecretSpec,
    },
    /// Set, reset or query mode `?5522`.
    Mode5522(ModeAction),
    /// RIS.
    Ris,
    /// DECSTR.
    Decstr,
    /// The host's read policy changes.
    SetReadPolicy(KittyClipboardReadPolicy),
    /// The writer stops or resumes reading.
    StallWriter(WriterDrain),
    /// The paced-reply retry timer fires.
    Pump,
    /// Bytes fed as they are (at most `MAX_RAW_BYTES`).
    Raw(Vec<u8>),
}

/// A zero-padded byte reader that also tracks how much data the input may
/// still materialise.
struct Reader<'a> {
    rest: &'a [u8],
    budget: usize,
    /// What the one large item of this input may materialise to; spent once.
    large_room: usize,
}

impl<'a> Reader<'a> {
    const fn new(data: &'a [u8], budget: usize, large_room: usize) -> Self {
        Self {
            rest: data,
            budget,
            large_room,
        }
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

    fn bytes(&mut self, count: usize) -> Vec<u8> {
        let count = count.min(self.rest.len());
        let (head, tail) = self.rest.split_at(count);
        self.rest = tail;
        head.to_vec()
    }
}

/// The entry of `table` a byte selects, wrapping.
fn pick<T: Copy, const N: usize>(table: &[T; N], byte: u8) -> T {
    const { assert!(N > 0) };
    table[usize::from(byte) % N]
}

fn decode_location(reader: &mut Reader<'_>) -> ClipboardLocation {
    pick(
        &[
            ClipboardLocation::Clipboard,
            ClipboardLocation::Clipboard,
            ClipboardLocation::Clipboard,
            ClipboardLocation::Primary,
        ],
        reader.byte(),
    )
}

fn decode_tag(reader: &mut Reader<'_>) -> TagSpec {
    let shape = pick(
        &[
            TagShape::Plain,
            TagShape::Plain,
            TagShape::Plain,
            TagShape::Plain,
            TagShape::Absent,
            TagShape::Noisy,
            TagShape::Long,
            TagShape::JunkOnly,
        ],
        reader.byte(),
    );
    TagSpec {
        shape,
        pad: reader.byte(),
    }
}

fn decode_mime(reader: &mut Reader<'_>) -> MimeSpec {
    let shape = pick(
        &[
            MimeShape::Marked,
            MimeShape::Marked,
            MimeShape::Marked,
            MimeShape::Marked,
            MimeShape::TextPlain,
            MimeShape::Utf8String,
            MimeShape::Png,
            MimeShape::WithSpace,
            MimeShape::TooLong,
            MimeShape::Empty,
            MimeShape::Control,
            MimeShape::TextPlain,
        ],
        reader.byte(),
    );
    MimeSpec {
        shape,
        tail: reader.byte(),
    }
}

/// A name count that is mostly small and sometimes past the terminal's cap.
fn decode_count(reader: &mut Reader<'_>, small: usize, most: usize) -> usize {
    let byte = reader.byte();
    if byte % 16 == 0 {
        (usize::from(byte >> 4) * 6).min(most)
    } else {
        usize::from(byte) % small
    }
}

fn decode_mimes(reader: &mut Reader<'_>, small: usize) -> Vec<MimeSpec> {
    let count = decode_count(reader, small, MAX_NAMES);
    (0..count).map(|_| decode_mime(reader)).collect()
}

/// Who produces the data of an item.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DataSource {
    /// A program writes it, so the terminal parses every byte.
    Written,
    /// The fake GUI supplies it for a read.
    Supplied,
}

fn decode_data(reader: &mut Reader<'_>, source: DataSource) -> DataSpec {
    let marker = pick(
        &[MarkerUse::Marked, MarkerUse::Marked, MarkerUse::Unmarked],
        reader.byte(),
    );
    let fuzz_len = usize::from(reader.byte()) % (MAX_FUZZ_BYTES + 1);
    let fuzz = reader.bytes(fuzz_len);
    // Most data is a few hundred bytes, some tens of kilobytes (still across
    // every chunk boundary), and a rare item is multi-megabyte: a typical input
    // then costs the emulator a few kilobytes of parsing, not megabytes.
    let size_byte = reader.byte();
    let large = source == DataSource::Supplied
        && size_byte == LARGE_DATA_BYTE
        && fuzz.len() % 4 == 0
        && reader.large_room > 0;
    let exponent = if large {
        21
    } else if size_byte >= MID_DATA_FROM {
        5 + u32::from(size_byte % 4)
    } else {
        u32::from(size_byte % 5)
    };
    let unit = usize::from(marker == MarkerUse::Marked)
        .saturating_mul(DATA_MARKER.len())
        .saturating_add(fuzz.len());
    let wanted = 1_usize.checked_shl(exponent).unwrap_or(1);
    let room = if large {
        let room = reader.large_room;
        reader.large_room = 0;
        room
    } else {
        reader.budget
    };
    // A unit with no bytes repeats to nothing, so one copy says it all.
    let repeat = wanted.min(room.checked_div(unit).unwrap_or(1).max(1));
    if !large {
        reader.budget = reader.budget.saturating_sub(unit.saturating_mul(repeat));
    }
    DataSpec {
        marker,
        fuzz,
        repeat,
    }
}

fn decode_secret(reader: &mut Reader<'_>) -> SecretSpec {
    let kind = reader.byte();
    match kind % 6 {
        0 => SecretSpec::Absent,
        1 => SecretSpec::Empty,
        _ => {
            let len = usize::from(reader.byte()) % 17;
            SecretSpec::Marked(reader.bytes(len))
        }
    }
}

fn decode_write(reader: &mut Reader<'_>) -> WriteSpec {
    let tag = decode_tag(reader);
    let location = decode_location(reader);
    let count = decode_count(reader, 4, MAX_WRITE_ENTRIES);
    let entries = (0..count)
        .map(|_| EntrySpec {
            mime: decode_mime(reader),
            data: decode_data(reader, DataSource::Written),
        })
        .collect();
    let alias_count = usize::from(reader.byte()) % 3;
    let aliases = (0..alias_count)
        .map(|_| AliasSpec {
            target: reader.byte(),
            aliases: decode_mimes(reader, 3),
        })
        .collect();
    let split_seed = reader.byte();
    let end = pick(
        &[
            WriteEnd::Complete,
            WriteEnd::Complete,
            WriteEnd::Complete,
            WriteEnd::Complete,
            WriteEnd::BadBase64,
            WriteEnd::Cancelled(CancelByte::Can),
            WriteEnd::Cancelled(CancelByte::Sub),
            WriteEnd::StopEarly,
        ],
        reader.byte(),
    );
    WriteSpec {
        tag,
        location,
        entries,
        aliases,
        split_seed,
        end,
    }
}

fn decode_read(reader: &mut Reader<'_>) -> ReadSpec {
    ReadSpec {
        tag: decode_tag(reader),
        location: decode_location(reader),
        types: decode_mimes(reader, 4),
        pw: decode_secret(reader),
        name: decode_secret(reader),
    }
}

fn decode_outcome(reader: &mut Reader<'_>) -> OutcomeSpec {
    match reader.byte() % 5 {
        0..=2 => {
            let count = 1 + usize::from(reader.byte()) % 3;
            OutcomeSpec::Types(
                (0..count)
                    .map(|_| (reader.byte(), decode_data(reader, DataSource::Supplied)))
                    .collect(),
            )
        }
        3 => OutcomeSpec::List(decode_mimes(reader, 4)),
        _ => OutcomeSpec::Error(pick(&ERROR_STATUSES, reader.byte())),
    }
}

fn decode_op(reader: &mut Reader<'_>) -> Op {
    match reader.byte() % 22 {
        0..=3 => Op::Write(decode_write(reader)),
        4..=6 => Op::Read(decode_read(reader)),
        7 => Op::List {
            tag: decode_tag(reader),
            location: decode_location(reader),
        },
        8 | 9 => Op::AnswerConsent {
            which: reader.byte(),
            answer: pick(
                &[
                    ConsentChoice::Allowed,
                    ConsentChoice::Allowed,
                    ConsentChoice::AllowedForSession,
                    ConsentChoice::Denied,
                    ConsentChoice::NotAsked(ConsentNotAsked::ReportBudgetFull),
                    ConsentChoice::NotAsked(ConsentNotAsked::PromptQueueFull),
                    ConsentChoice::Stale,
                ],
                reader.byte(),
            ),
        },
        10 | 11 => Op::AnswerRead {
            which: reader.byte(),
            outcome: decode_outcome(reader),
        },
        12 => Op::AnswerWrite {
            which: reader.byte(),
            status: pick(&ALL_STATUSES, reader.byte()),
        },
        13 => Op::PasteEvent {
            location: decode_location(reader),
            listing: decode_mimes(reader, 4),
        },
        14 => Op::ReadWithPastePassword {
            tag: decode_tag(reader),
            location: decode_location(reader),
            name: decode_secret(reader),
        },
        15 => Op::Mode5522(pick(
            &[
                ModeAction::Set,
                ModeAction::Set,
                ModeAction::Reset,
                ModeAction::Query,
            ],
            reader.byte(),
        )),
        16 => Op::Ris,
        17 => Op::Decstr,
        18 => Op::SetReadPolicy(pick(
            &[KittyClipboardReadPolicy::Ask, KittyClipboardReadPolicy::Off],
            reader.byte(),
        )),
        19 => Op::StallWriter(pick(
            &[WriterDrain::Stalled, WriterDrain::Draining],
            reader.byte(),
        )),
        20 => Op::Pump,
        _ => {
            let len = 1 + usize::from(reader.byte());
            Op::Raw(defuse_ids(reader.bytes(len.min(MAX_RAW_BYTES))))
        }
    }
}

/// Break every `id=` key in `raw`, so no packet the raw bytes provoke can echo
/// an `id`. The key is matched exactly by the terminal, so changing one byte
/// of it is enough.
pub(super) fn defuse_ids(mut raw: Vec<u8>) -> Vec<u8> {
    for index in 0..raw.len() {
        let is_key = matches!(raw.get(index..index + 3), Some([b'i', b'd', b'=']));
        if is_key && let Some(byte) = raw.get_mut(index + 1) {
            *byte = b'D';
        }
    }
    raw
}

/// Whether an execution captures every log line.
///
/// Capturing at trace level formats every event the emulator emits, which
/// roughly doubles the cost of an execution, so only half the inputs ask for it
/// and the other half run at full speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogCapture {
    /// Capture every log line and check them for payload.
    Captured,
    /// Run without capturing.
    Skipped,
}

/// FNV-1a (64 bit) offset basis.
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a (64 bit) prime.
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// The seed for the emulator's paste passwords: FNV-1a over the whole fuzz
/// input, so the same input always draws the same passwords and a finding
/// replays byte for byte.
#[must_use]
pub fn paste_seed(data: &[u8]) -> u64 {
    data.iter().fold(FNV_OFFSET_BASIS, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME)
    })
}

/// Decode a whole fuzz input: the low bit of the first byte chooses whether
/// the execution captures logs, and the rest is [`decode_ops`]'s input.
///
/// A captured execution materialises at most `CAPTURED_DATA_BYTES` of data:
/// every packet then logs, and the formatting costs more than a hundred times
/// what the emulator spends on the same bytes, so the payload oracle is fed
/// many small transfers rather than a few huge ones.
#[must_use]
pub fn decode_input(data: &[u8]) -> (LogCapture, Vec<Op>) {
    match data.split_first() {
        Some((first, rest)) => {
            let logs = if first & 1 == 1 {
                LogCapture::Captured
            } else {
                LogCapture::Skipped
            };
            let (budget, large_room) = match logs {
                LogCapture::Captured => (CAPTURED_DATA_BYTES, 0),
                LogCapture::Skipped => (ORDINARY_DATA_BYTES, MAX_DATUM_BYTES),
            };
            (logs, decode_with_budget(rest, budget, large_room))
        }
        None => (LogCapture::Skipped, Vec::new()),
    }
}

/// Decode a fuzz input into at most `MAX_OPS` operations.
///
/// Total: every byte string decodes, an exhausted input reads as zeros, and
/// every operation consumes at least its selector byte, so the loop ends. The
/// data all the operations materialise to is bounded (`ORDINARY_DATA_BYTES`
/// plus one small item each once spent).
#[must_use]
pub fn decode_ops(data: &[u8]) -> Vec<Op> {
    decode_with_budget(data, ORDINARY_DATA_BYTES, MAX_DATUM_BYTES)
}

fn decode_with_budget(data: &[u8], budget: usize, large_room: usize) -> Vec<Op> {
    let mut reader = Reader::new(data, budget, large_room);
    let mut ops = Vec::new();
    while !reader.is_empty() && ops.len() < MAX_OPS {
        ops.push(decode_op(&mut reader));
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::super::test_support::noise;
    use super::*;
    use freminal_terminal_emulator::terminal_handler::MAX_KITTY_CLIPBOARD_WRITE_TYPES;

    #[test]
    fn the_paste_seed_is_fnv_1a_64_of_the_whole_input() {
        assert_eq!(paste_seed(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(paste_seed(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_ne!(paste_seed(b"xy"), paste_seed(b"yx"));
    }

    #[test]
    fn decoding_an_empty_input_gives_no_operations() {
        assert_eq!(decode_ops(&[]).len(), 0);
    }

    #[test]
    fn the_decoder_is_total_and_bounded_on_arbitrary_bytes() {
        let mut inputs: Vec<Vec<u8>> = vec![vec![0; 70_000], vec![0xff; 70_000], vec![0x15; 4096]];
        for seed in 0..60_u64 {
            let len = usize::try_from(seed * 977 % 70_000).unwrap_or(0);
            inputs.push(noise(seed + 1, len));
        }
        for input in &inputs {
            let ops = decode_ops(input);
            assert!(ops.len() <= MAX_OPS, "{} operations", ops.len());
            let mut materialised = 0_usize;
            let mut items = 0_usize;
            for op in &ops {
                match op {
                    Op::Raw(bytes) => assert!(bytes.len() <= MAX_RAW_BYTES),
                    Op::Write(spec) => {
                        assert!(spec.entries.len() <= MAX_WRITE_ENTRIES);
                        for entry in &spec.entries {
                            materialised += entry.data.len();
                            items += 1;
                        }
                    }
                    Op::AnswerRead {
                        outcome: OutcomeSpec::Types(picks),
                        ..
                    } => {
                        for (_, data) in picks {
                            materialised += data.len();
                            items += 1;
                        }
                    }
                    Op::Read(spec) => assert!(spec.types.len() <= MAX_NAMES),
                    _ => {}
                }
            }
            assert!(
                materialised <= ORDINARY_DATA_BYTES + MAX_DATUM_BYTES + 64 * items,
                "{materialised} bytes in {items} items"
            );
        }
    }

    #[test]
    fn only_the_top_of_the_size_byte_range_asks_for_large_data() {
        let repeats = |size: u8| {
            // A write: selector, tag (2), location, one entry, mime (2), data.
            let input = [0, 0, 0, 0, 1, 4, 0, 2, 0, size];
            match decode_ops(&input).first() {
                Some(Op::Write(spec)) => spec.entries.first().map_or(0, |e| e.data.repeat),
                _ => 0,
            }
        };
        let supplied_len = |size: u8| {
            // An answer to a read: selector, which, `Types`, one type, its
            // pick, then the data.
            let input = [10, 0, 0, 0, 0, 0, 0, size];
            match decode_ops(&input).first() {
                Some(Op::AnswerRead {
                    outcome: OutcomeSpec::Types(picks),
                    ..
                }) => picks.first().map_or(0, |(_, data)| data.len()),
                _ => 0,
            }
        };
        assert!(
            (0..=u8::MAX).all(|size| repeats(size) <= 256),
            "a written item stays small"
        );
        assert!((0..MID_DATA_FROM).all(|size| repeats(size) <= 16));
        // Past one megabyte: what reaches the paced writer's yield path.
        assert!(supplied_len(LARGE_DATA_BYTE) > 1024 * 1024);
        assert!((0..LARGE_DATA_BYTE).all(|size| supplied_len(size) <= 256 * 64));
    }

    #[test]
    fn the_first_byte_chooses_log_capture_and_the_rest_is_decoded() {
        assert_eq!(decode_input(&[]), (LogCapture::Skipped, Vec::new()));
        let rest = noise(4, 300);
        for (first, expected) in [
            (0_u8, LogCapture::Skipped),
            (1, LogCapture::Captured),
            (2, LogCapture::Skipped),
            (255, LogCapture::Captured),
        ] {
            let mut input = vec![first];
            input.extend_from_slice(&rest);
            let (logs, ops) = decode_input(&input);
            assert_eq!(logs, expected);
            assert_eq!(ops.len(), decode_ops(&rest).len());
        }
    }

    #[test]
    fn an_input_that_captures_logs_materialises_little_data() {
        // A GUI answer asking for the largest data there is, repeated.
        let mut rest = Vec::new();
        for _ in 0..8 {
            rest.extend_from_slice(&[10, 0, 0, 0, 0, 0, 0, LARGE_DATA_BYTE]);
        }
        let total = |first: u8| {
            let mut input = vec![first];
            input.extend_from_slice(&rest);
            decode_input(&input)
                .1
                .iter()
                .map(|op| match op {
                    Op::AnswerRead {
                        outcome: OutcomeSpec::Types(picks),
                        ..
                    } => picks.iter().map(|(_, data)| data.len()).sum(),
                    _ => 0,
                })
                .sum::<usize>()
        };
        assert!(total(1) <= CAPTURED_DATA_BYTES + 8 * 64);
        assert!(total(0) > 1_000_000);
    }

    #[test]
    fn the_decoder_is_deterministic() {
        let input = noise(9, 3000);
        assert_eq!(decode_ops(&input), decode_ops(&input));
    }

    #[test]
    fn every_operation_family_is_reachable_from_a_selector_byte() {
        let mut families = std::collections::BTreeSet::new();
        for selector in 0..=u8::MAX {
            let mut input = vec![selector];
            input.extend(std::iter::repeat_n(1_u8, 200));
            if let Some(op) = decode_ops(&input).first() {
                families.insert(
                    format!("{op:?}")
                        .split(|c: char| !c.is_alphanumeric())
                        .next()
                        .unwrap_or_default()
                        .to_owned(),
                );
            }
        }
        for family in [
            "Write",
            "Read",
            "List",
            "AnswerConsent",
            "AnswerRead",
            "AnswerWrite",
            "PasteEvent",
            "ReadWithPastePassword",
            "Mode5522",
            "Ris",
            "Decstr",
            "SetReadPolicy",
            "StallWriter",
            "Pump",
            "Raw",
        ] {
            assert!(families.contains(family), "{family} is unreachable");
        }
    }

    #[test]
    fn a_write_can_carry_more_types_than_the_terminal_allows() {
        // Selector 0 is a write;
        // the count byte is the fifth; a multiple of 16 scales it up to 80 types.
        let mut best = 0;
        for count_byte in (0..=u8::MAX).filter(|b| b % 16 == 0) {
            let mut input = vec![0, 0, 0, 0, count_byte];
            input.extend(std::iter::repeat_n(0_u8, 4000));
            if let Some(Op::Write(spec)) = decode_ops(&input).first() {
                best = best.max(spec.entries.len());
            }
        }
        assert!(best > MAX_KITTY_CLIPBOARD_WRITE_TYPES, "{best}");
    }

    #[test]
    fn raw_bytes_never_carry_an_id_key() {
        let raw = defuse_ids(b"type=write:id=x:iid=y:ID=z:id=".to_vec());
        let text = String::from_utf8_lossy(&raw).into_owned();
        assert!(!text.contains("id="), "{text}");
        assert!(
            text.contains("iD="),
            "the key is changed, not removed: {text}"
        );
        assert_eq!(defuse_ids(b"abc".to_vec()), b"abc");
    }

    #[test]
    fn a_decoded_raw_operation_has_its_ids_defused() {
        let mut input = vec![21, 7];
        input.extend_from_slice(b"id=a:id=b");
        let ops = decode_ops(&input);
        let Some(Op::Raw(bytes)) = ops.first() else {
            panic!("a raw operation: {ops:?}");
        };
        assert!(!String::from_utf8_lossy(bytes).contains("id="));
    }
}
