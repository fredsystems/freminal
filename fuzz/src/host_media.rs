//! A private fixture and a structured input format for fuzzing the kitty
//! graphics host media (`t=f`, `t=t`, `t=s`) against the real handler.
//!
//! # Why the input is structured
//!
//! With host media allowed, a byte stream chooses the path or shared-memory
//! name the terminal opens, and the handler's own safety rules cannot be
//! redirected: a `t=t` file is deleted when its path holds the temp-file
//! marker and lies under the process temp dir, `/tmp` or `/dev/shm`, and a
//! `t=s` object is unlinked by name in the host-wide namespace. A raw stream
//! could therefore delete real files and objects whenever the harness runs
//! outside a sandbox, and the required CI replay does run outside one.
//!
//! So the harness never forwards stream bytes. It decodes the fuzz input into
//! [`Command`]s (medium, which fixture entry, numeric keys) and builds each
//! escape sequence itself. Every path and name in a command is the fixture's
//! private root or prefix plus a fixed or input-derived suffix drawn from
//! `[a-z0-9-]`, so nothing outside the fixture can be named, whatever the
//! input. The numeric keys (`S`, `O`, `s`, `v`) range over their full width:
//! they are what drives the file-window and shared-memory size limits.
//!
//! # Input layout
//!
//! Byte 0 is the command count (`1 + byte % MAX_COMMANDS`). Each command then
//! takes [`COMMAND_BYTES`] bytes, read as zero past the end of the input:
//! a selector byte, `S` (`u32` little endian), `O` (`u32`), width (`u16`),
//! height (`u16`) and a suffix byte. Whatever follows (at most
//! [`MAX_FIXTURE_BYTES`]) is the content of every fixture file and object.
//!
//! A first byte with its top bit set selects the session layout instead, which
//! runs under any policy against a fake GUI: see `consent_session`.

mod consent_ledger;
mod consent_session;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use freminal_common::base64;
use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::interface::TerminalEmulator;

/// Most commands one input may carry.
pub const MAX_COMMANDS: usize = 8;

/// Bytes one encoded [`Command`] takes in the input.
pub const COMMAND_BYTES: usize = 14;

/// Most content bytes written into each fixture file and object.
pub const MAX_FIXTURE_BYTES: usize = 64 * 1024;

/// Name prefix shared by every fixture directory and shared-memory object.
const FIXTURE_PREFIX: &str = "freminal-fuzz-hm";

/// Name of the plain data file inside the fixture directory.
const DATA_FILE: &str = "data";

/// Name of the file whose path carries the kitty temp-file marker, so a
/// `t=t` read of it is deleted afterwards.
const MARKED_FILE: &str = "tty-graphics-protocol-data";

/// Directory holding shared-memory objects on Linux, where `shm_open` is a
/// plain file under this directory.
#[cfg(target_os = "linux")]
const SHM_DIR: &str = "/dev/shm";

/// Number of fixtures created so far; makes every fixture's names unique
/// within the process.
static FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// How the image data is carried (the `t=` key).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Medium {
    /// `t=f`: a regular file.
    File,
    /// `t=t`: a temporary file, deleted after reading when the handler's
    /// rules allow it.
    TempFile,
    /// `t=s`: a shared-memory object, unlinked after reading.
    SharedMemory,
}

impl Medium {
    /// The `t=` value.
    const fn key(self) -> char {
        match self {
            Self::File => 'f',
            Self::TempFile => 't',
            Self::SharedMemory => 's',
        }
    }
}

/// Which fixture entry a command names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// The plain data file, or the first shared-memory object.
    Existing,
    /// The temp-file-marked file, or the second shared-memory object.
    Marked,
    /// A name inside the fixture that does not exist.
    Missing,
    /// A name past every platform's name-length limit.
    OverLong,
}

/// The pixel format (the `f=` key) a transmission declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// `f=24`: raw RGB.
    Rgb,
    /// `f=32`: raw RGBA.
    Rgba,
    /// `f=100`: PNG.
    Png,
}

impl PixelFormat {
    /// The `f=` value.
    const fn key(self) -> u16 {
        match self {
            Self::Rgb => 24,
            Self::Rgba => 32,
            Self::Png => 100,
        }
    }
}

/// One kitty graphics transmission, before it is turned into an escape
/// sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    /// The transmission medium.
    pub medium: Medium,
    /// Which fixture entry the payload names.
    pub slot: Slot,
    /// The declared pixel format.
    pub format: PixelFormat,
    /// The `S=` key: the number of bytes to read.
    pub size: u32,
    /// The `O=` key: the offset to start reading at.
    pub offset: u32,
    /// The `s=` key: the declared width in pixels.
    pub width: u16,
    /// The `v=` key: the declared height in pixels.
    pub height: u16,
    /// Input byte that picks the name suffix of a missing entry and the
    /// length of an over-long one.
    pub suffix: u8,
}

/// A zero-padded little-endian reader over the fuzz input.
struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self { rest: data }
    }

    /// The next `N` bytes, zero past the end of the input.
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0u8; N];
        let (head, tail) = self.rest.split_at(N.min(self.rest.len()));
        for (slot, byte) in out.iter_mut().zip(head) {
            *slot = *byte;
        }
        self.rest = tail;
        out
    }

    /// The bytes not yet read.
    const fn remainder(&self) -> &'a [u8] {
        self.rest
    }
}

impl Command {
    /// Decode one command from `reader`.
    fn read(reader: &mut Reader<'_>) -> Self {
        let [selector] = reader.take::<1>();
        let medium = match selector % 3 {
            0 => Medium::File,
            1 => Medium::TempFile,
            _ => Medium::SharedMemory,
        };
        let slot = match (selector / 3) % 4 {
            0 => Slot::Existing,
            1 => Slot::Marked,
            2 => Slot::Missing,
            _ => Slot::OverLong,
        };
        let format = match (selector / 12) % 3 {
            0 => PixelFormat::Rgb,
            1 => PixelFormat::Rgba,
            _ => PixelFormat::Png,
        };
        let size = u32::from_le_bytes(reader.take::<4>());
        let offset = u32::from_le_bytes(reader.take::<4>());
        let width = u16::from_le_bytes(reader.take::<2>());
        let height = u16::from_le_bytes(reader.take::<2>());
        let [suffix] = reader.take::<1>();
        Self {
            medium,
            slot,
            format,
            size,
            offset,
            width,
            height,
            suffix,
        }
    }

    /// The escape sequence that transmits this command's image, naming an
    /// entry of `fixture`.
    #[must_use]
    pub fn to_sequence(&self, fixture: &Fixture) -> Vec<u8> {
        let mut sequence = String::from("\x1b_G");
        // Writing to a `String` cannot fail.
        let _ = write!(
            sequence,
            "a=T,f={},s={},v={},t={},S={},O={},i=1;",
            self.format.key(),
            self.width,
            self.height,
            self.medium.key(),
            self.size,
            self.offset,
        );
        sequence.push_str(&base64::encode(&fixture.payload(
            self.medium,
            self.slot,
            self.suffix,
        )));
        sequence.push_str("\x1b\\");
        sequence.into_bytes()
    }
}

/// A private directory and, on Linux, private shared-memory objects, removed
/// when the fixture is dropped.
///
/// Every name it hands out is inside it: see the module documentation.
#[derive(Debug)]
pub struct Fixture {
    root: PathBuf,
    shm_prefix: String,
    shm_objects: Vec<PathBuf>,
}

impl Fixture {
    /// Create the fixture, filling each file and object with `contents`.
    ///
    /// Returns `None` when the directory cannot be created, so a harness can
    /// skip the input instead of panicking.
    #[must_use]
    pub fn create(contents: &[u8]) -> Option<Self> {
        let serial = FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let stem = format!("{FIXTURE_PREFIX}-{}-{serial}", std::process::id());
        let root = std::env::temp_dir().join(&stem);
        std::fs::create_dir(&root).ok()?;
        // Built before anything else is created, so the drop below cleans up.
        let mut fixture = Self {
            root: std::fs::canonicalize(&root).unwrap_or(root),
            shm_prefix: stem,
            shm_objects: Vec::new(),
        };
        for name in [DATA_FILE, MARKED_FILE] {
            std::fs::write(fixture.root.join(name), contents).ok()?;
        }
        fixture.create_shm_objects(contents);
        Some(fixture)
    }

    /// The fixture directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The path of the plain data file.
    #[must_use]
    pub fn data_file(&self) -> PathBuf {
        self.root.join(DATA_FILE)
    }

    /// The path of the temp-file-marked file.
    #[must_use]
    pub fn marked_file(&self) -> PathBuf {
        self.root.join(MARKED_FILE)
    }

    /// The shared-memory object backing `Slot::Existing` or `Slot::Marked`,
    /// if this platform creates one.
    #[must_use]
    pub fn shm_object(&self, slot: Slot) -> Option<&Path> {
        match slot {
            Slot::Existing => self.shm_objects.first(),
            Slot::Marked => self.shm_objects.get(1),
            Slot::Missing | Slot::OverLong => None,
        }
        .map(PathBuf::as_path)
    }

    #[cfg(target_os = "linux")]
    fn create_shm_objects(&mut self, contents: &[u8]) {
        for tag in ["a", "b"] {
            let path = Path::new(SHM_DIR).join(format!("{}-{tag}", self.shm_prefix));
            if std::fs::write(&path, contents).is_ok() {
                self.shm_objects.push(path);
            }
        }
    }

    /// Shared-memory objects are only created where `shm_open` is a plain
    /// file; elsewhere a shared-memory command names an object that does not
    /// exist, which still reaches the name checks.
    #[cfg(not(target_os = "linux"))]
    fn create_shm_objects(&mut self, _contents: &[u8]) {}

    /// The payload (a path or object name) for a command.
    ///
    /// Always the fixture's root or prefix plus characters from `[a-z0-9-]`.
    fn payload(&self, medium: Medium, slot: Slot, suffix: u8) -> Vec<u8> {
        let tail = missing_suffix(suffix);
        // Longer than any platform's name limit (255, 31 and 260 bytes).
        let padding = "x".repeat(256 + 16 * usize::from(suffix));
        match medium {
            Medium::File | Medium::TempFile => {
                let name = match slot {
                    Slot::Existing => DATA_FILE.to_owned(),
                    Slot::Marked => MARKED_FILE.to_owned(),
                    Slot::Missing => format!("missing-{tail}"),
                    Slot::OverLong => format!("long-{padding}"),
                };
                self.root
                    .join(name)
                    .to_string_lossy()
                    .into_owned()
                    .into_bytes()
            }
            Medium::SharedMemory => {
                let name = match slot {
                    Slot::Existing => "a".to_owned(),
                    Slot::Marked => "b".to_owned(),
                    Slot::Missing => format!("missing-{tail}"),
                    Slot::OverLong => format!("long-{padding}"),
                };
                format!("/{}-{name}", self.shm_prefix).into_bytes()
            }
        }
    }
}

/// A lowercase letter or digit chosen by `suffix`.
fn missing_suffix(suffix: u8) -> char {
    const ALPHABET: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    ALPHABET
        .get(usize::from(suffix) % ALPHABET.len())
        .map_or('x', |byte| char::from(*byte))
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        for object in &self.shm_objects {
            let _ = std::fs::remove_file(object);
        }
    }
}

/// Feed every command to a fresh headless emulator whose host-media policy is
/// `transmission`, and return the bytes the terminal replied with after each.
///
/// Returns `None` when the emulator cannot be set up.
#[must_use]
pub fn run_commands(
    fixture: &Fixture,
    commands: &[Command],
    transmission: KittyFileTransmission,
) -> Option<Vec<Vec<u8>>> {
    let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
    emulator
        .internal
        .handler
        .set_host_capabilities(HostCapabilities {
            kitty_file_transmission: transmission,
            ..HostCapabilities::default()
        });
    emulator.set_win_size(80, 24, 8, 16).ok()?;
    let mut replies = Vec::with_capacity(commands.len());
    for command in commands {
        emulator.handle_incoming_data(&command.to_sequence(fixture));
        emulator.internal.window_commands.clear();
        let mut reply = Vec::new();
        for write in write_rx.try_iter() {
            if let PtyWrite::Write(bytes) = write {
                reply.extend(bytes);
            }
        }
        replies.push(reply);
    }
    drop(emulator.build_snapshot());
    Some(replies)
}

/// An input of the layout that holds commands and fixture contents.
struct LegacyInput<'a> {
    /// The commands, as many as the first byte asks for.
    commands: Vec<Command>,
    /// Everything after them: the fixture's contents, before the cap.
    rest: &'a [u8],
}

/// Split an input of the command layout into its parts.
fn decode_legacy(input: &[u8]) -> LegacyInput<'_> {
    let mut reader = Reader::new(input);
    let [count] = reader.take::<1>();
    let commands = (0..=usize::from(count) % MAX_COMMANDS)
        .map(|_| Command::read(&mut reader))
        .collect();
    LegacyInput {
        commands,
        rest: reader.remainder(),
    }
}

/// Decode `input` (see the module documentation) and run it against a private
/// fixture: with host media allowed, or, for the session layout, under the
/// policy it picks.
///
/// Does nothing when the fixture or emulator cannot be set up.
///
/// # Panics
///
/// When a session-layout input breaks an oracle (see `consent_ledger`): that is
/// the finding.
pub fn run_input(input: &[u8]) {
    if input
        .first()
        .is_some_and(|byte| consent_session::selects_session(*byte))
    {
        assert_eq!(consent_session::run(input), Ok(()));
        return;
    }
    let LegacyInput { commands, rest } = decode_legacy(input);
    let contents = rest.get(..MAX_FIXTURE_BYTES).unwrap_or(rest);

    let Some(fixture) = Fixture::create(contents) else {
        return;
    };
    drop(run_commands(
        &fixture,
        &commands,
        KittyFileTransmission::Allowed,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_MEDIA: [Medium; 3] = [Medium::File, Medium::TempFile, Medium::SharedMemory];
    const ALL_SLOTS: [Slot; 4] = [Slot::Existing, Slot::Marked, Slot::Missing, Slot::OverLong];

    /// Every seed of the command layout holds each command it asks for in full,
    /// none of them made up from the zeros a short input reads as, and no more
    /// contents than the fixture takes.
    #[test]
    fn every_command_layout_seed_is_read_whole() {
        let mut seen = 0;
        for (name, bytes) in crate::corpus_files::seeds("terminal_state_host_media") {
            if bytes
                .first()
                .is_some_and(|byte| consent_session::selects_session(*byte))
            {
                continue;
            }
            let LegacyInput { commands, rest } = decode_legacy(&bytes);
            let needed = 1 + commands.len() * COMMAND_BYTES;
            assert!(
                bytes.len() >= needed,
                "{name}: {} bytes, {needed} needed",
                bytes.len()
            );
            assert!(rest.len() <= MAX_FIXTURE_BYTES, "{name}: contents cut");
            seen += 1;
        }
        assert!(seen > 0, "no seed of the command layout");
    }

    /// A one-pixel RGBA transmission of `size` bytes from `offset`.
    const fn command(medium: Medium, slot: Slot, size: u32, offset: u32) -> Command {
        Command {
            medium,
            slot,
            format: PixelFormat::Rgba,
            size,
            offset,
            width: 1,
            height: 1,
            suffix: 0,
        }
    }

    fn fixture() -> Fixture {
        Fixture::create(&[0x7f; 64]).expect("fixture directory can be created")
    }

    fn run_one(fixture: &Fixture, command: Command, policy: KittyFileTransmission) -> Vec<u8> {
        run_commands(fixture, &[command], policy)
            .expect("emulator sets up")
            .remove(0)
    }

    fn succeeded(reply: &[u8]) -> bool {
        reply.windows(2).any(|pair| pair == b"OK")
    }

    fn refused(reply: &[u8]) -> bool {
        reply.windows(5).any(|word| word == b"EBADF")
    }

    #[test]
    fn every_payload_stays_inside_the_fixture() {
        let fixture = fixture();
        let root = fixture.root().to_string_lossy().into_owned();
        let shm_prefix = format!("/{}", fixture.shm_prefix);
        for medium in ALL_MEDIA {
            for slot in ALL_SLOTS {
                for suffix in 0..=u8::MAX {
                    let payload =
                        String::from_utf8(fixture.payload(medium, slot, suffix)).expect("utf-8");
                    let (base, rest) = match medium {
                        Medium::File | Medium::TempFile => (&root, payload.strip_prefix(&root)),
                        Medium::SharedMemory => (&shm_prefix, payload.strip_prefix(&shm_prefix)),
                    };
                    let rest = rest.unwrap_or_else(|| {
                        panic!("{payload:?} does not start with {base:?} ({medium:?})")
                    });
                    assert!(
                        rest.bytes().all(|b| b.is_ascii_lowercase()
                            || b.is_ascii_digit()
                            || b == b'-'
                            || b == b'/'),
                        "{rest:?} holds a character outside [a-z0-9-/]"
                    );
                    assert!(!rest.contains(".."), "{rest:?} could climb out");
                    // Only the path separator after the root, never another.
                    let separators = rest.bytes().filter(|b| *b == b'/').count();
                    assert_eq!(separators, usize::from(medium != Medium::SharedMemory));
                }
            }
        }
    }

    #[test]
    fn dropping_the_fixture_removes_everything_it_created() {
        let fixture = fixture();
        let root = fixture.root().to_path_buf();
        let objects: Vec<PathBuf> = [Slot::Existing, Slot::Marked]
            .into_iter()
            .filter_map(|slot| fixture.shm_object(slot).map(Path::to_path_buf))
            .collect();
        assert!(root.is_dir());
        drop(fixture);
        assert!(!root.exists());
        assert!(objects.iter().all(|object| !object.exists()));
    }

    #[test]
    fn a_file_window_inside_the_file_is_read_and_one_past_the_end_is_refused() {
        let fixture = fixture();
        let allowed = KittyFileTransmission::Allowed;

        let inside = run_one(
            &fixture,
            command(Medium::File, Slot::Existing, 4, 0),
            allowed,
        );
        assert!(succeeded(&inside), "{:?}", String::from_utf8_lossy(&inside));

        let past_end = run_one(
            &fixture,
            command(Medium::File, Slot::Existing, u32::MAX, u32::MAX),
            allowed,
        );
        assert!(
            refused(&past_end),
            "{:?}",
            String::from_utf8_lossy(&past_end)
        );

        // The file is 64 bytes: the window is fully present up to offset 60,
        // and short from 61 on.
        let last_fit = run_one(
            &fixture,
            command(Medium::File, Slot::Existing, 4, 60),
            allowed,
        );
        assert!(succeeded(&last_fit));
        let one_short = run_one(
            &fixture,
            command(Medium::File, Slot::Existing, 4, 61),
            allowed,
        );
        assert!(refused(&one_short));
    }

    #[test]
    fn refusing_host_media_refuses_the_in_range_read_too() {
        let fixture = fixture();
        let reply = run_one(
            &fixture,
            command(Medium::File, Slot::Existing, 4, 0),
            KittyFileTransmission::Refused,
        );
        assert!(refused(&reply), "{:?}", String::from_utf8_lossy(&reply));
        assert!(!succeeded(&reply));
    }

    #[test]
    fn a_temp_file_read_deletes_only_the_marked_fixture_file() {
        let fixture = fixture();

        let reply = run_one(
            &fixture,
            command(Medium::TempFile, Slot::Existing, 4, 0),
            KittyFileTransmission::Allowed,
        );
        assert!(succeeded(&reply));
        assert!(fixture.data_file().exists(), "an unmarked file is kept");

        let reply = run_one(
            &fixture,
            command(Medium::TempFile, Slot::Marked, 4, 0),
            KittyFileTransmission::Allowed,
        );
        assert!(succeeded(&reply));
        assert!(!fixture.marked_file().exists(), "a marked file is deleted");
    }

    #[test]
    fn a_refused_temp_file_read_deletes_nothing() {
        let fixture = fixture();
        let reply = run_one(
            &fixture,
            command(Medium::TempFile, Slot::Marked, 4, 0),
            KittyFileTransmission::Refused,
        );
        assert!(refused(&reply));
        assert!(fixture.marked_file().exists());
    }

    #[test]
    fn missing_and_over_long_names_are_refused_for_every_medium() {
        let fixture = fixture();
        for medium in ALL_MEDIA {
            for slot in [Slot::Missing, Slot::OverLong] {
                let reply = run_one(
                    &fixture,
                    command(medium, slot, 4, 0),
                    KittyFileTransmission::Allowed,
                );
                assert!(refused(&reply), "{medium:?} {slot:?}");
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_shared_memory_read_consumes_the_object_only_when_allowed() {
        let fixture = fixture();
        let object = fixture
            .shm_object(Slot::Existing)
            .expect("Linux fixtures create shared-memory objects")
            .to_path_buf();

        let reply = run_one(
            &fixture,
            command(Medium::SharedMemory, Slot::Existing, 4, 0),
            KittyFileTransmission::Refused,
        );
        assert!(refused(&reply));
        assert!(object.exists(), "a refused read leaves the object alone");

        let reply = run_one(
            &fixture,
            command(Medium::SharedMemory, Slot::Existing, 4, 0),
            KittyFileTransmission::Allowed,
        );
        assert!(succeeded(&reply), "{:?}", String::from_utf8_lossy(&reply));
        assert!(!object.exists(), "an allowed read unlinks the object");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_shared_memory_window_past_the_end_is_refused() {
        let fixture = fixture();
        let reply = run_one(
            &fixture,
            command(Medium::SharedMemory, Slot::Existing, 4, 61),
            KittyFileTransmission::Allowed,
        );
        assert!(refused(&reply), "{:?}", String::from_utf8_lossy(&reply));
    }

    #[test]
    fn short_and_saturated_inputs_run_without_panicking() {
        run_input(&[]);
        run_input(&[0]);
        run_input(&[0xff; 3]);
        run_input(&[0xff; 4096]);
        run_input(&[0u8; COMMAND_BYTES * MAX_COMMANDS + 1]);
    }
}
