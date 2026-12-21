//! The purpose of this crate is to make it a bit more ergonomic for portable
//! applications that need to work with the platform level `RawFd` and
//! `RawHandle` types.
//!
//! Rather than conditionally using `RawFd` and `RawHandle`, the `FileDescriptor`
//! type can be used to manage ownership, duplicate, read and write.
//!
//! ## `FileDescriptor`
//!
//! This is a bit of a contrived example, but demonstrates how to avoid
//! the conditional code that would otherwise be required to deal with
//! calling `as_raw_fd` and `as_raw_handle`:
//!
//! ```
//! use filedescriptor::{FileDescriptor, FromRawFileDescriptor, Result};
//! use std::io::Write;
//!
//! fn get_stdout() -> Result<FileDescriptor> {
//!   let stdout = std::io::stdout();
//!   let handle = stdout.lock();
//!   FileDescriptor::dup(&handle)
//! }
//!
//! fn print_something() -> Result<()> {
//!    get_stdout()?.write(b"hello")?;
//!    Ok(())
//! }
//! ```
//!
//! ## Pipe
//! The `Pipe` type makes it more convenient to create a pipe and manage
//! the lifetime of both the read and write ends of that pipe.
//!
//! ```
//! use filedescriptor::{Pipe, Error};
//! use std::io::{Read, Write};
//!
//! let mut pipe = Pipe::new()?;
//! pipe.write.write(b"hello")?;
//! drop(pipe.write);
//!
//! let mut s = String::new();
//! pipe.read.read_to_string(&mut s)?;
//! assert_eq!(s, "hello");
//! # Ok::<(), Error>(())
//! ```
//!
//! ## Socketpair
//! The `socketpair` function returns a pair of connected `SOCK_STREAM`
//! sockets and functions both on posix and windows systems.
//!
//! ```
//! use std::io::{Read, Write};
//! use filedescriptor::Error;
//!
//! let (mut a, mut b) = filedescriptor::socketpair()?;
//! a.write(b"hello")?;
//! drop(a);
//!
//! let mut s = String::new();
//! b.read_to_string(&mut s)?;
//! assert_eq!(s, "hello");
//! # Ok::<(), Error>(())
//! ```
//!
//! ## Polling
//! The `mio` crate offers powerful and scalable IO multiplexing, but there
//! are some situations where `mio` doesn't fit.  The `filedescriptor` crate
//! offers a `poll(2)` compatible interface suitable for testing the readiness
//! of a set of file descriptors.  On unix systems this is a very thin wrapper
//! around `poll(2)`, except on macOS where it is actually a wrapper around
//! the `select(2)` interface.  On Windows systems the winsock `WSAPoll`
//! function is used instead.
//!
//! ```
//! use filedescriptor::*;
//! use std::time::Duration;
//! use std::io::{Read, Write};
//!
//! let (mut a, mut b) = filedescriptor::socketpair()?;
//! let mut poll_array = [pollfd {
//!    fd: a.as_socket_descriptor(),
//!    events: POLLIN,
//!    revents: 0
//! }];
//! // sleeps for 20 milliseconds because `a` is not yet ready
//! assert_eq!(poll(&mut poll_array, Some(Duration::from_millis(20)))?, 0);
//!
//! b.write(b"hello")?;
//!
//! // Now a is ready for read
//! assert_eq!(poll(&mut poll_array, Some(Duration::from_millis(20)))?, 1);
//!
//! # Ok::<(), Error>(())
//! ```

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use crate::unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use crate::windows::*;

use std::time::Duration;

use thiserror::Error;

/// The ways an operation in this crate can fail.
#[derive(Error, Debug)]
#[non_exhaustive]
pub enum Error {
    /// Creating a pipe failed.
    #[error("failed to create a pipe")]
    Pipe(#[source] std::io::Error),
    /// Creating a connected socket pair failed.
    #[error("failed to create a socketpair")]
    Socketpair(#[source] std::io::Error),
    /// Creating a socket failed.
    #[error("failed to create a socket")]
    Socket(#[source] std::io::Error),
    /// Binding a socket failed.
    #[error("failed to bind a socket")]
    Bind(#[source] std::io::Error),
    /// Fetching a socket's local address failed.
    #[error("failed to fetch socket name")]
    Getsockname(#[source] std::io::Error),
    /// Putting a socket into listen mode failed.
    #[error("failed to set socket to listen mode")]
    Listen(#[source] std::io::Error),
    /// Connecting a socket failed.
    #[error("failed to connect socket")]
    Connect(#[source] std::io::Error),
    /// Accepting a connection failed.
    #[error("failed to accept socket")]
    Accept(#[source] std::io::Error),
    /// Reading a descriptor's flags with `fcntl` failed.
    #[error("fcntl read failed")]
    Fcntl(#[source] std::io::Error),
    /// Changing a descriptor's close-on-exec flag failed.
    #[error("failed to set cloexec")]
    Cloexec(#[source] std::io::Error),
    /// Changing a descriptor's non-blocking mode failed.
    #[error("failed to change non-blocking mode")]
    FionBio(#[source] std::io::Error),
    /// Waiting for readiness failed, or the poll arguments could not be
    /// expressed in the platform's types.
    #[error("poll failed")]
    Poll(#[source] std::io::Error),
    /// Duplicating a descriptor failed.
    #[error("dup of fd {fd} failed")]
    Dup {
        /// The descriptor that was being duplicated, or `-1` if the platform
        /// handle value does not fit.
        fd: i64,
        /// The operating system error.
        source: std::io::Error,
    },
    /// Duplicating a descriptor onto a specific descriptor number failed.
    #[error("dup of fd {src_fd} to fd {dest_fd} failed")]
    Dup2 {
        /// The descriptor that was being duplicated.
        src_fd: i64,
        /// The descriptor number it was being duplicated onto.
        dest_fd: i64,
        /// The operating system error.
        source: std::io::Error,
    },
    /// A descriptor value that can never be valid, such as a negative one,
    /// was passed where an open descriptor is required.
    #[error("Illegal fd value {0}")]
    IllegalFdValue(i64),
    /// A descriptor value is too large for the `select(2)` fd set.
    #[error("fd value {0} too large to use with select(2)")]
    FdValueOutsideFdSetSize(i64),
    /// Only sockets can be put into non-blocking mode on Windows.
    #[error("Only socket descriptors can change their non-blocking mode on Windows")]
    OnlySocketsNonBlocking,
    /// Replacing a standard stream handle failed.
    #[error("SetStdHandle failed")]
    SetStdHandle(#[source] std::io::Error),

    /// Any other I/O failure.
    #[error("IoError")]
    Io(#[from] std::io::Error),
}

/// A `Result` whose error type is this crate's [`enum@Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// Unix descriptors need no per-handle classification; the type exists so
/// the platform-independent `OwnedHandle` has the same shape on every platform.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
pub(crate) enum HandleType {
    Unknown,
}

/// What kind of object a Windows handle refers to, which decides whether it
/// is closed with `closesocket` or `CloseHandle` and whether reads use
/// winsock.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HandleType {
    Char,
    Disk,
    Pipe,
    Socket,
    #[default]
    Unknown,
}

/// Converts a poll timeout into the millisecond count `poll(2)` and
/// `WSAPoll` take: `-1` (wait forever) for `None`, and a duration too long to
/// represent saturates at `c_int::MAX` instead of wrapping into a short or
/// negative wait. A non-zero duration shorter than a millisecond rounds up to
/// one millisecond: truncating it to zero would turn a short wait into a
/// non-blocking poll and make a caller's wait loop spin.
#[cfg(not(target_os = "macos"))]
fn poll_timeout_ms(timeout: Option<Duration>) -> libc::c_int {
    use conv2::ValueFrom;
    timeout.map_or(-1, |wait| {
        // `conv2` has no `u128` source, so the millisecond total is built in
        // `u64`, where it cannot overflow without saturating first.
        let total = wait
            .as_secs()
            .saturating_mul(1000)
            .saturating_add(u64::from(wait.subsec_millis()));
        let millis = libc::c_int::value_from(total).unwrap_or(libc::c_int::MAX);
        if millis == 0 && !wait.is_zero() {
            1
        } else {
            millis
        }
    })
}

/// Clamps a buffer length to what a `u32` length argument can express. A read
/// or write shorter than the buffer is valid under the `Read` and `Write`
/// contracts, so an oversized buffer is shortened rather than truncated
/// modulo 2^32.
#[cfg(any(windows, test))]
fn clamp_len_u32(len: usize) -> u32 {
    use conv2::ValueFrom;
    u32::value_from(len).unwrap_or(u32::MAX)
}

/// Clamps a buffer length to what an `i32` length argument can express; see
/// [`clamp_len_u32`].
#[cfg(any(windows, test))]
fn clamp_len_i32(len: usize) -> i32 {
    use conv2::ValueFrom;
    i32::value_from(len).unwrap_or(i32::MAX)
}

/// `AsRawFileDescriptor` is a platform independent trait for returning
/// a non-owning reference to the underlying platform file descriptor
/// type.
pub trait AsRawFileDescriptor {
    /// Returns the platform descriptor without transferring ownership.
    fn as_raw_file_descriptor(&self) -> RawFileDescriptor;
}

/// `IntoRawFileDescriptor` is a platform independent trait for converting
/// an instance into the underlying platform file descriptor type.
pub trait IntoRawFileDescriptor {
    /// Consumes `self`, returning the platform descriptor. The caller becomes
    /// responsible for closing it.
    fn into_raw_file_descriptor(self) -> RawFileDescriptor;
}

/// `FromRawFileDescriptor` creates an instance from the underlying platform
/// file descriptor type.
///
/// Because the platform file descriptor type has no inherent ownership
/// management, the `from_raw_file_descriptor` function is marked as unsafe
/// to indicate that care must be taken by the caller to ensure that it
/// is used appropriately.
pub trait FromRawFileDescriptor {
    /// Takes ownership of a platform descriptor.
    ///
    /// # Safety
    ///
    /// `fd` must be an open descriptor that nothing else will close, because
    /// the returned value closes it on drop.
    unsafe fn from_raw_file_descriptor(fd: RawFileDescriptor) -> Self;
}

/// `AsRawSocketDescriptor` returns a non-owning reference to the underlying
/// platform socket descriptor.
pub trait AsRawSocketDescriptor {
    /// Returns the platform socket descriptor without transferring ownership.
    fn as_socket_descriptor(&self) -> SocketDescriptor;
}
/// `IntoRawSocketDescriptor` converts an instance into the underlying
/// platform socket descriptor.
pub trait IntoRawSocketDescriptor {
    /// Consumes `self`, returning the platform socket descriptor. The caller
    /// becomes responsible for closing it.
    fn into_socket_descriptor(self) -> SocketDescriptor;
}
/// `FromRawSocketDescriptor` creates an instance from the underlying platform
/// socket descriptor.
pub trait FromRawSocketDescriptor {
    /// Takes ownership of a platform socket descriptor.
    ///
    /// # Safety
    ///
    /// `fd` must be an open socket descriptor that nothing else will close,
    /// because the returned value closes it on drop.
    unsafe fn from_socket_descriptor(fd: SocketDescriptor) -> Self;
}

/// `OwnedHandle` manages the lifetime of the platform `RawFileDescriptor`.
///
/// It is exposed in the interface of this crate primarily for convenience
/// on Windows where the system handle type is used for a variety of objects
/// that don't support reading and writing.
#[derive(Debug)]
pub struct OwnedHandle {
    handle: RawFileDescriptor,
    handle_type: HandleType,
}

impl OwnedHandle {
    /// Create a new handle from some object that is convertible into
    /// the system `RawFileDescriptor` type.  This consumes the parameter
    /// and replaces it with an `OwnedHandle` instance.
    #[must_use]
    pub fn new<F: IntoRawFileDescriptor>(f: F) -> Self {
        let handle = f.into_raw_file_descriptor();
        Self {
            handle,
            handle_type: Self::probe_handle_type(handle),
        }
    }

    /// Attempt to duplicate the underlying handle and return an
    /// `OwnedHandle` wrapped around the duplicate.  Since the duplication
    /// requires kernel resources that may not be available, this is a
    /// potentially fallible operation.
    /// The returned handle has a separate lifetime from the source, but
    /// references the same object at the kernel level.
    ///
    /// # Errors
    ///
    /// Returns an error if the operating system cannot duplicate the handle.
    pub fn try_clone(&self) -> Result<Self> {
        Self::dup_impl(self, self.handle_type)
    }

    /// Attempt to duplicate the underlying handle from an object that is
    /// representable as the system `RawFileDescriptor` type and return an
    /// `OwnedHandle` wrapped around the duplicate.  Since the duplication
    /// requires kernel resources that may not be available, this is a
    /// potentially fallible operation.
    /// The returned handle has a separate lifetime from the source, but
    /// references the same object at the kernel level.
    ///
    /// # Errors
    ///
    /// Returns an error if the operating system cannot duplicate the handle.
    pub fn dup<F: AsRawFileDescriptor>(f: &F) -> Result<Self> {
        Self::dup_impl(f, HandleType::Unknown)
    }
}

/// `FileDescriptor` is a thin wrapper on top of the `OwnedHandle` type that
/// exposes the ability to Read and Write to the platform `RawFileDescriptor`.
///
/// This is a bit of a contrived example, but demonstrates how to avoid
/// the conditional code that would otherwise be required to deal with
/// calling `as_raw_fd` and `as_raw_handle`:
///
/// ```
/// use filedescriptor::{FileDescriptor, FromRawFileDescriptor, Result};
/// use std::io::Write;
///
/// fn get_stdout() -> Result<FileDescriptor> {
///   let stdout = std::io::stdout();
///   let handle = stdout.lock();
///   FileDescriptor::dup(&handle)
/// }
///
/// fn print_something() -> Result<()> {
///    get_stdout()?.write(b"hello")?;
///    Ok(())
/// }
/// ```
#[derive(Debug)]
pub struct FileDescriptor {
    handle: OwnedHandle,
}

/// Whether reads and writes on a descriptor wait for data or return at once.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum BlockingMode {
    /// Reads and writes wait until they can make progress.
    Blocking,
    /// Reads and writes that cannot make progress fail with `WouldBlock`.
    NonBlocking,
}

/// Names one of the process's standard streams.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum StdioDescriptor {
    /// Standard input.
    Stdin,
    /// Standard output.
    Stdout,
    /// Standard error.
    Stderr,
}

impl FileDescriptor {
    /// Create a new descriptor from some object that is convertible into
    /// the system `RawFileDescriptor` type.  This consumes the parameter
    /// and replaces it with a `FileDescriptor` instance.
    #[must_use]
    pub fn new<F: IntoRawFileDescriptor>(f: F) -> Self {
        let handle = OwnedHandle::new(f);
        Self { handle }
    }

    /// Attempt to duplicate the underlying handle from an object that is
    /// representable as the system `RawFileDescriptor` type and return a
    /// `FileDescriptor` wrapped around the duplicate.  Since the duplication
    /// requires kernel resources that may not be available, this is a
    /// potentially fallible operation.
    /// The returned handle has a separate lifetime from the source, but
    /// references the same object at the kernel level.
    ///
    /// # Errors
    ///
    /// Returns an error if the operating system cannot duplicate the handle.
    pub fn dup<F: AsRawFileDescriptor>(f: &F) -> Result<Self> {
        OwnedHandle::dup(f).map(|handle| Self { handle })
    }

    /// Attempt to duplicate the underlying handle and return a
    /// `FileDescriptor` wrapped around the duplicate.  Since the duplication
    /// requires kernel resources that may not be available, this is a
    /// potentially fallible operation.
    /// The returned handle has a separate lifetime from the source, but
    /// references the same object at the kernel level.
    ///
    /// # Errors
    ///
    /// Returns an error if the operating system cannot duplicate the handle.
    pub fn try_clone(&self) -> Result<Self> {
        self.handle.try_clone().map(|handle| Self { handle })
    }

    /// A convenience method for creating a `std::process::Stdio` object
    /// to be used for eg: redirecting the stdio streams of a child
    /// process.  The `Stdio` is created using a duplicated handle so
    /// that the source handle remains alive.
    ///
    /// # Errors
    ///
    /// Returns an error if the operating system cannot duplicate the handle.
    pub fn as_stdio(&self) -> Result<std::process::Stdio> {
        self.as_stdio_impl()
    }

    /// A convenience method for creating a `std::process::Stdio` object,
    /// transferring ownership of the underlying handle to the returned `Stdio`.
    #[must_use]
    pub fn into_stdio(self) -> std::process::Stdio {
        self.into_stdio_impl()
    }

    /// A convenience method for creating a `std::fs::File` object.
    /// The `File` is created using a duplicated handle so
    /// that the source handle remains alive.
    ///
    /// # Errors
    ///
    /// Returns an error if the operating system cannot duplicate the handle.
    pub fn as_file(&self) -> Result<std::fs::File> {
        self.as_file_impl()
    }

    /// Attempt to change the non-blocking IO mode of the file descriptor.
    /// Not all kinds of file descriptor can be placed in non-blocking mode
    /// on all systems, and some file descriptors will claim to be in
    /// non-blocking mode but it will have no effect.
    /// File descriptors based on sockets are the most portable type
    /// that can be successfully made non-blocking.
    ///
    /// # Errors
    ///
    /// Returns an error if the operating system rejects the mode change, or,
    /// on Windows, if the descriptor is not a socket.
    pub fn set_non_blocking(&mut self, mode: BlockingMode) -> Result<()> {
        self.set_non_blocking_impl(mode)
    }

    /// Attempt to redirect stdio to the underlying handle and return
    /// a `FileDescriptor` wrapped around the original stdio source.
    /// Since the redirection requires kernel resources that may not be
    /// available, this is a potentially fallible operation.
    /// Supports stdin, stdout, and stderr redirections.
    ///
    /// # Errors
    ///
    /// Returns an error if the original stream cannot be duplicated or the
    /// redirection is rejected by the operating system.
    pub fn redirect_stdio<F: AsRawFileDescriptor>(f: &F, stdio: StdioDescriptor) -> Result<Self> {
        Self::redirect_stdio_impl(f, stdio)
    }
}

impl From<FileDescriptor> for std::process::Stdio {
    fn from(value: FileDescriptor) -> Self {
        value.into_stdio()
    }
}

/// Represents the readable and writable ends of a pair of descriptors
/// connected via a kernel pipe.
///
/// ```
/// use filedescriptor::{Pipe, Error};
/// use std::io::{Read,Write};
///
/// let mut pipe = Pipe::new()?;
/// pipe.write.write(b"hello")?;
/// drop(pipe.write);
///
/// let mut s = String::new();
/// pipe.read.read_to_string(&mut s)?;
/// assert_eq!(s, "hello");
/// # Ok::<(), Error>(())
/// ```
pub struct Pipe {
    /// The readable end of the pipe
    pub read: FileDescriptor,
    /// The writable end of the pipe
    pub write: FileDescriptor,
}

/// Examines a set of `FileDescriptor`s to see if some of them are ready for I/O,
/// or if certain events have occurred on them.
///
/// This uses the system native readiness checking mechanism, which on Windows
/// means that it does NOT use IOCP and that this only works with sockets on
/// Windows.  If you need IOCP then the `mio` crate is recommended for a much
/// more scalable solution.
///
/// On macOS, the `poll(2)` implementation has problems when used with eg: pty
/// descriptors, so this implementation of poll uses the `select(2)` interface
/// under the covers.  That places a limit on the maximum file descriptor value
/// that can be passed to poll.  If a file descriptor is out of range then an
/// error will returned.  This limitation could potentially be lifted in the
/// future.
///
/// On Windows, `WSAPoll` is used to implement readiness checking, which has
/// the consequence that it can only be used with sockets.
///
/// If `duration` is `None`, then `poll` will block until any of the requested
/// events are ready.  Otherwise, `duration` specifies how long to wait for
/// readiness before giving up.
///
/// The return value is the number of entries that were satisfied; `0` means
/// that none were ready after waiting for the specified duration.
///
/// The `pfd` array is mutated and the `revents` field is updated to indicate
/// which of the events were received.
///
/// A `duration` too long to express in milliseconds as a `c_int` waits for
/// `c_int::MAX` milliseconds instead, and a non-zero `duration` shorter than a
/// millisecond waits one millisecond rather than not at all (macOS keeps
/// microsecond resolution).
///
/// # Errors
///
/// Returns an error if the operating system's readiness check fails, or if
/// (on macOS) a descriptor is negative or too large for `select(2)`.
pub fn poll(pfd: &mut [pollfd], duration: Option<Duration>) -> Result<usize> {
    poll_impl(pfd, duration)
}

/// Create a pair of connected sockets
///
/// This implementation creates a pair of `SOCK_STREAM` sockets.
///
/// # Errors
///
/// Returns an error if the operating system cannot create or connect the
/// sockets.
pub fn socketpair() -> Result<(FileDescriptor, FileDescriptor)> {
    socketpair_impl()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn poll_timeout_none_waits_forever() {
        assert_eq!(poll_timeout_ms(None), -1);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn poll_timeout_converts_milliseconds() {
        assert_eq!(poll_timeout_ms(Some(Duration::from_millis(20))), 20);
        assert_eq!(poll_timeout_ms(Some(Duration::ZERO)), 0);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn poll_timeout_rounds_a_sub_millisecond_wait_up() {
        // Truncating to zero would make the poll non-blocking and a caller's
        // wait loop would spin.
        assert_eq!(poll_timeout_ms(Some(Duration::from_micros(1))), 1);
        assert_eq!(poll_timeout_ms(Some(Duration::from_nanos(999_999))), 1);
        assert_eq!(poll_timeout_ms(Some(Duration::from_millis(1))), 1);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn poll_timeout_saturates_instead_of_wrapping() {
        // 2^31 ms wraps to a negative `c_int` (an infinite wait) with a
        // plain cast; one more than `c_int::MAX` milliseconds must saturate.
        let just_over = Duration::from_millis(u64::from(libc::c_int::MAX.unsigned_abs()) + 1);
        assert_eq!(poll_timeout_ms(Some(just_over)), libc::c_int::MAX);
        assert_eq!(
            poll_timeout_ms(Some(Duration::from_secs(u64::MAX))),
            libc::c_int::MAX
        );
    }

    #[test]
    fn length_clamps_pass_small_lengths_through() {
        assert_eq!(clamp_len_u32(0), 0);
        assert_eq!(clamp_len_u32(4096), 4096);
        assert_eq!(clamp_len_i32(4096), 4096);
    }

    #[test]
    fn length_clamps_saturate_instead_of_truncating() {
        assert_eq!(clamp_len_u32(usize::MAX), u32::MAX);
        assert_eq!(clamp_len_i32(usize::MAX), i32::MAX);
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn length_clamps_saturate_just_past_the_limit() {
        // A plain cast of 2^32 to u32 would be 0, and of 2^31 to i32 negative.
        assert_eq!(clamp_len_u32(1 << 32), u32::MAX);
        assert_eq!(clamp_len_i32(1 << 31), i32::MAX);
    }
}
