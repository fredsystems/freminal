//! Counting the work a piece of code does, as an exact number.
//!
//! Wall clock depends on the machine's load, so it cannot tell a slow input
//! from a busy machine. This module counts instead: with
//! `-Cinstrument-coverage` the compiler puts a counter in every region of
//! every crate it builds, and the sum of those counters is how much source
//! code ran. The same input gives the same number every time.
//!
//! # How the counters are read
//!
//! LLVM's profile runtime can keep its live counters in a file mapping. That
//! takes two things, and `xtask` sets both:
//!
//! - the build flags in [`BUILD_FLAGS`];
//! - [`PROFILE_ENV`] set to a path holding `%p` (the process ID) and `%c`
//!   (continuous mode) **before** the process starts.
//!
//! The counters are then ordinary file contents, so reading them needs no
//! `unsafe` code.
//!
//! # A number that is wrong looks like one that is right
//!
//! So [`WorkCounter::open`] refuses to return a counter it has not checked:
//! the file must have the layout this module knows, must count this crate and
//! the crates under test, and must count known loops exactly in proportion.
//! [`WorkCounter::measure`] fails if a counter ever falls.
//!
//! Fuzz targets use [`Counting`], which turns every such failure into a panic,
//! so a target that cannot count fails on its first input. Counting is left
//! out only by the `uncounted` build feature, for a coverage build, which owns
//! [`PROFILE_ENV`] itself. No environment variable turns it off, and a build
//! with that feature panics if it is started for counting.
//!
//! # What is not counted
//!
//! Code that was not built from source with the flags: the precompiled
//! standard library and bulk byte operations such as `memcmp` and `memcpy`.
//! Generic library code counts, because it is compiled into its user.
//!
//! The counters belong to the process. Nothing else may run while a
//! measurement does, so tests that measure need a process of their own.

use std::fmt;
use std::fs::File;
use std::hint::black_box;
use std::io;
use std::os::unix::fs::FileExt;

use freminal_terminal_emulator::ansi::FreminalAnsiParser;

/// The compiler flags a counted build needs.
pub const BUILD_FLAGS: [&str; 2] = [
    "-Cinstrument-coverage",
    "-Cllvm-args=-runtime-counter-relocation",
];

/// The variable the profile runtime takes its file name from.
pub const PROFILE_ENV: &str = "LLVM_PROFILE_FILE";

/// First eight bytes of a 64-bit raw profile.
const MAGIC: u64 = 0xff6c_7072_6f66_7281;
/// The raw profile version whose layout [`Layout::parse`] knows.
const VERSION: u64 = 11;
/// Header fields of a version 11 profile, eight bytes each.
const HEADER_FIELDS: usize = 19;
/// Size of a version 11 profile's header in bytes.
const HEADER_BYTES: usize = HEADER_FIELDS * 8;
/// Size of one per-function record in a version 11 profile.
const RECORD_BYTES: u64 = 72;
/// Most counters accepted. The whole emulator and GUI crate need well under a
/// million; a larger number is a misread header, not a large program.
const MAX_COUNTERS: u64 = 1 << 24;

/// Length of the shortest calibration loop.
const CALIBRATION: u64 = 1 << 12;

/// Why work cannot be counted.
#[derive(Debug)]
pub enum Unavailable {
    /// [`PROFILE_ENV`] is unset, or not a path with `%p` and `%c`.
    Pattern(Option<String>),
    /// The counter file could not be opened, read or removed.
    File(String, io::Error),
    /// The file is not a raw profile with the layout this module knows.
    Layout(&'static str),
    /// The counters did not count a known loop in proportion to its length.
    Calibration {
        /// What the loop ran.
        subject: &'static str,
        /// The counts at one, two and three times [`CALIBRATION`].
        counts: [u64; 3],
    },
    /// A counter fell, or a sum passed `u64::MAX`.
    Implausible(&'static str),
}

impl fmt::Display for Unavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the work counter is unavailable, so nothing was checked: ")?;
        match self {
            Self::Pattern(found) => write!(
                f,
                "{PROFILE_ENV} is {found:?}; set it before the process starts, for example to \
                 /tmp/freminal-work-%p%c.profraw"
            ),
            Self::File(path, error) => write!(
                f,
                "{path}: {error}; was the build given {}?",
                BUILD_FLAGS.join(" ")
            ),
            Self::Layout(problem) => write!(f, "unexpected profile layout: {problem}"),
            Self::Calibration { subject, counts } => write!(
                f,
                "{subject} counted {counts:?} at one, two and three times its length; was the \
                 build given {}?",
                BUILD_FLAGS.join(" ")
            ),
            Self::Implausible(problem) => write!(f, "implausible count: {problem}"),
        }
    }
}

impl std::error::Error for Unavailable {}

/// Where the counters are in the profile file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    /// Offset of the first counter.
    offset: u64,
    /// Size of all counters in bytes.
    bytes: usize,
}

impl Layout {
    /// Find the counters from a profile's `header` and the file's length.
    ///
    /// # Errors
    ///
    /// Returns [`Unavailable::Layout`] for anything but a version 11 profile
    /// with 64-bit counters that all lie within the file.
    fn parse(header: &[u8; HEADER_BYTES], file_len: u64) -> Result<Self, Unavailable> {
        let mut fields = [0_u64; HEADER_FIELDS];
        for (field, bytes) in fields.iter_mut().zip(header.as_chunks::<8>().0) {
            *field = u64::from_le_bytes(*bytes);
        }
        let [magic, version, binary_ids, records, padding, counters, ..] = fields;
        if magic != MAGIC {
            return Err(Unavailable::Layout("not a 64-bit raw profile"));
        }
        // The top byte holds variant flags, among them one-byte counters.
        if version != VERSION {
            return Err(Unavailable::Layout("not a plain version 11 profile"));
        }
        if counters == 0 {
            return Err(Unavailable::Layout("no counters"));
        }
        if counters > MAX_COUNTERS {
            return Err(Unavailable::Layout("too many counters"));
        }
        let too_large = || Unavailable::Layout("sizes overflow");
        let offset = records
            .checked_mul(RECORD_BYTES)
            .and_then(|size| size.checked_add(u64::try_from(HEADER_BYTES).ok()?))
            .and_then(|size| size.checked_add(binary_ids))
            .and_then(|size| size.checked_add(padding))
            .ok_or_else(too_large)?;
        let bytes = counters * 8;
        if offset
            .checked_add(bytes)
            .is_none_or(|counters_end| counters_end > file_len)
        {
            return Err(Unavailable::Layout("counters past the end of the file"));
        }
        Ok(Self {
            offset,
            bytes: usize::try_from(bytes).map_err(|_| too_large())?,
        })
    }
}

/// The path the profile runtime opens for `pattern` in process `pid`.
///
/// # Errors
///
/// Returns [`Unavailable::Pattern`] unless the pattern holds `%p` and `%c`
/// once each and no other `%`: any other specifier expands to something this
/// module does not compute.
fn profile_path(pattern: Option<&str>, pid: u32) -> Result<String, Unavailable> {
    let refused = || Unavailable::Pattern(pattern.map(str::to_owned));
    let text = pattern.ok_or_else(refused)?;
    let once = |specifier| text.matches(specifier).count() == 1;
    if !once("%p") || !once("%c") || text.matches('%').count() != 2 {
        return Err(refused());
    }
    Ok(text.replace("%c", "").replace("%p", &pid.to_string()))
}

/// The sum of the little-endian 64-bit counters in `bytes`.
///
/// This loop is itself instrumented, and a large binary has enough counters for
/// reading them to be what a run spends its time on, so it takes eight at a
/// time. What it runs must depend on the number of counters only, never on what
/// they hold: the cost of a read is subtracted as a constant.
fn sum(bytes: &[u8]) -> Option<u64> {
    let (blocks, rest) = bytes.as_chunks::<8>().0.as_chunks::<8>();
    // Wrapping, because an overflow check is a comparison per addition, which
    // the fuzzer's instrumentation traces. It cannot wrap: at most
    // `MAX_COUNTERS` values of 64 bits each fit easily in 128.
    let add = |total: u128, counter| total.wrapping_add(u128::from(u64::from_le_bytes(counter)));
    let mut total = 0_u128;
    for &[a, b, c, d, e, f, g, h] in blocks {
        total = add(add(add(add(total, a), b), c), d);
        total = add(add(add(add(total, e), f), g), h);
    }
    for &counter in rest {
        total = add(total, counter);
    }
    u64::try_from(total).ok()
}

/// Whether counts for loops of `n`, `2n` and `3n` steps are those of a working
/// counter: at least one per step, and the same for each further `n`.
const fn in_proportion(n: u64, [one, two, three]: [u64; 3]) -> bool {
    match (two.checked_sub(one), three.checked_sub(two)) {
        (Some(first), Some(second)) => first >= n && first == second,
        _ => false,
    }
}

/// A checked, open view of this process's work counters.
#[derive(Debug)]
pub struct WorkCounter {
    /// The file the runtime maps its counters into.
    file: File,
    /// Its path, for messages only: the file has no name once opened.
    path: String,
    layout: Layout,
    /// Reused by every read, so that a read allocates nothing.
    buffer: Vec<u8>,
    /// What measuring nothing counts: the work of reading.
    overhead: u64,
}

impl WorkCounter {
    /// Open this process's counters and check that they count.
    ///
    /// The file is removed once open. The mapping keeps it alive, and a
    /// fuzzing run starts too many processes to leave one file for each.
    ///
    /// # Errors
    ///
    /// Returns [`Unavailable`] if the process was not built or started for
    /// counting, or if the counters fail any check.
    pub fn open() -> Result<Self, Unavailable> {
        let pattern = std::env::var(PROFILE_ENV).ok();
        let path = profile_path(pattern.as_deref(), std::process::id())?;
        let failed = |error| Unavailable::File(path.clone(), error);
        let file = File::open(&path).map_err(failed)?;
        let length = file.metadata().map_err(failed)?.len();
        let mut header = [0; HEADER_BYTES];
        file.read_exact_at(&mut header, 0).map_err(failed)?;
        let layout = Layout::parse(&header, length)?;
        std::fs::remove_file(&path).map_err(failed)?;

        let mut counter = Self {
            file,
            path,
            layout,
            buffer: vec![0; layout.bytes],
            overhead: 0,
        };
        counter.overhead = counter.measure(|| ())?.1;
        counter.calibrate("a loop in the harness", |steps| {
            for step in 0..steps {
                black_box(step);
            }
        })?;
        // Shows that the flags reached the code under test, not just this crate.
        counter.calibrate("the escape-sequence parser", |steps| {
            let mut parser = FreminalAnsiParser::new();
            for _ in 0..steps {
                black_box(parser.push(b"\x1b[m"));
            }
        })?;
        Ok(counter)
    }

    /// Run `work`, and return its result with how much source code it ran.
    ///
    /// # Errors
    ///
    /// Returns [`Unavailable`] if the counters cannot be read or are
    /// implausible. The count is then unknown, not zero.
    #[inline(never)]
    pub fn measure<T>(&mut self, work: impl FnOnce() -> T) -> Result<(T, u64), Unavailable> {
        let before = self.read()?;
        let result = black_box(work());
        let after = self.read()?;
        let count = after
            .checked_sub(before)
            .ok_or(Unavailable::Implausible("the counters went backwards"))?
            .checked_sub(self.overhead)
            .ok_or(Unavailable::Implausible("less than measuring nothing"))?;
        Ok((result, count))
    }

    /// The sum of every counter now.
    #[inline(never)]
    fn read(&mut self) -> Result<u64, Unavailable> {
        self.file
            .read_exact_at(&mut self.buffer, self.layout.offset)
            .map_err(|error| Unavailable::File(self.path.clone(), error))?;
        sum(&self.buffer).ok_or(Unavailable::Implausible("the sum overflowed"))
    }

    /// Check that `subject` counts exactly in proportion to its length.
    fn calibrate(&mut self, subject: &'static str, run: impl Fn(u64)) -> Result<(), Unavailable> {
        let mut counts = [0; 3];
        for (count, times) in counts.iter_mut().zip(1..) {
            *count = self.measure(|| run(black_box(CALIBRATION * times)))?.1;
        }
        if in_proportion(CALIBRATION, counts) {
            Ok(())
        } else {
            Err(Unavailable::Calibration { subject, counts })
        }
    }
}

/// Work counting as a fuzz target uses it: it counts, or the target fails.
#[derive(Debug)]
pub enum Counting {
    /// The counter was opened and checked.
    On(WorkCounter),
    /// Built with the `uncounted` feature.
    LeftOut,
}

impl Counting {
    /// Start counting.
    ///
    /// # Panics
    ///
    /// If work cannot be counted, whatever the reason, including an absent
    /// [`PROFILE_ENV`]. With the `uncounted` feature, if the process was
    /// started for counting.
    #[must_use]
    pub fn start() -> Self {
        if cfg!(feature = "uncounted") {
            let pattern = std::env::var(PROFILE_ENV).ok();
            assert!(
                !started_for_counting(pattern.as_deref()),
                "this binary was built with the `uncounted` feature but started for counting, so \
                 it would check nothing"
            );
            eprintln!("NOTICE: built with `uncounted`: the work assertions are NOT checked");
            return Self::LeftOut;
        }
        match WorkCounter::open() {
            Ok(counter) => Self::On(counter),
            Err(error) => panic!("{error}"),
        }
    }

    /// Run `work`, and return its result with its count, `None` only when
    /// counting was left out of the build.
    ///
    /// # Panics
    ///
    /// If the count is not to be trusted.
    pub fn measure<T>(&mut self, work: impl FnOnce() -> T) -> (T, Option<u64>) {
        match self {
            Self::On(counter) => match counter.measure(work) {
                Ok((result, count)) => (result, Some(count)),
                Err(error) => panic!("{error}"),
            },
            Self::LeftOut => (work(), None),
        }
    }
}

/// Whether `pattern` is one a counted run is started with.
fn started_for_counting(pattern: Option<&str>) -> bool {
    pattern.is_some_and(|text| text.contains("%c"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header with `fields` first and zeros after.
    fn header(fields: &[u64]) -> [u8; HEADER_BYTES] {
        let mut bytes = [0; HEADER_BYTES];
        for (slot, field) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(fields) {
            slot.copy_from_slice(&field.to_le_bytes());
        }
        bytes
    }

    fn layout_problem(fields: &[u64], file_len: u64) -> &'static str {
        match Layout::parse(&header(fields), file_len) {
            Err(Unavailable::Layout(problem)) => problem,
            other => panic!("expected a layout error, got {other:?}"),
        }
    }

    #[test]
    fn counters_follow_the_header_ids_records_and_padding() {
        // 152 + 16 + 3 * 72 + 8 = 392, then five counters.
        let fields = [MAGIC, VERSION, 16, 3, 8, 5];
        let expected = Layout {
            offset: 392,
            bytes: 40,
        };
        assert_eq!(Layout::parse(&header(&fields), 432).unwrap(), expected);
        assert_eq!(
            layout_problem(&fields, 431),
            "counters past the end of the file"
        );
    }

    #[test]
    fn an_unknown_layout_is_refused_rather_than_guessed() {
        let len = u64::MAX;
        assert_eq!(
            layout_problem(&[0, VERSION, 0, 1, 0, 1], len),
            "not a 64-bit raw profile"
        );
        for version in [10, 12, VERSION | 1 << 60] {
            assert_eq!(
                layout_problem(&[MAGIC, version, 0, 1, 0, 1], len),
                "not a plain version 11 profile"
            );
        }
        assert_eq!(
            layout_problem(&[MAGIC, VERSION, 0, 1, 0, 0], len),
            "no counters"
        );
        assert_eq!(
            layout_problem(&[MAGIC, VERSION, 0, 1, 0, MAX_COUNTERS + 1], len),
            "too many counters"
        );
        assert_eq!(
            layout_problem(&[MAGIC, VERSION, 0, u64::MAX, 0, 1], len),
            "sizes overflow"
        );
    }

    #[test]
    fn the_path_is_the_one_the_runtime_opens() {
        assert_eq!(
            profile_path(Some("/tmp/work-%p%c.profraw"), 42).unwrap(),
            "/tmp/work-42.profraw"
        );
    }

    #[test]
    fn a_pattern_without_live_counters_is_refused() {
        for pattern in [
            None,
            Some(""),
            Some("/tmp/work.profraw"),
            Some("/tmp/work-%p.profraw"),
            Some("/tmp/work%c.profraw"),
            Some("/tmp/work-%p%c-%m.profraw"),
            Some("/tmp/work-%p%p%c.profraw"),
        ] {
            assert!(
                matches!(profile_path(pattern, 42), Err(Unavailable::Pattern(_))),
                "{pattern:?}"
            );
        }
    }

    #[test]
    fn the_sum_reads_little_endian_counters_and_reports_overflow() {
        let bytes: Vec<u8> = [1_u64, 256, 3]
            .iter()
            .flat_map(|counter| counter.to_le_bytes())
            .collect();
        assert_eq!(sum(&bytes), Some(260));
        assert_eq!(sum(&[0xff; 16]), None);
        // Every place in a block of eight, and the counters after the last one.
        let bytes: Vec<u8> = (1..=19_u64).flat_map(u64::to_le_bytes).collect();
        assert_eq!(sum(&bytes), Some(190));
    }

    #[test]
    fn only_counts_in_exact_proportion_pass() {
        assert!(in_proportion(10, [17, 27, 37]));
        assert!(in_proportion(10, [35, 65, 95]));
        // Never moves, as a copy of the counters taken once would not.
        assert!(!in_proportion(10, [0, 0, 0]));
        assert!(!in_proportion(10, [5, 5, 5]));
        // Moves, but not once per step.
        assert!(!in_proportion(10, [1, 2, 3]));
        // Something else ran during one of the three.
        assert!(!in_proportion(10, [17, 27, 38]));
        assert!(!in_proportion(10, [37, 27, 17]));
    }

    #[test]
    fn a_process_not_started_for_counting_gets_an_error() {
        // The unit tests are built and run without the flags.
        let error = WorkCounter::open().unwrap_err();
        assert!(error.to_string().contains("nothing was checked"), "{error}");
    }

    #[cfg(not(feature = "uncounted"))]
    #[test]
    #[should_panic(expected = "nothing was checked")]
    fn a_target_that_cannot_count_panics() {
        let _ = Counting::start();
    }

    #[test]
    fn a_coverage_run_is_told_apart_from_a_counted_one() {
        assert!(started_for_counting(Some("/tmp/work-%p%c.profraw")));
        assert!(!started_for_counting(Some("/tmp/default-%m.profraw")));
        assert!(!started_for_counting(None));
    }
}
