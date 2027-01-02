//! This crate provides a cross platform API for working with the
//! pseudo terminal (pty) interfaces provided by the system.
//! Unlike other crates in this space, this crate provides a set
//! of traits that allow selecting from different implementations
//! at runtime.
//! This crate is part of [wezterm](https://github.com/wezterm/wezterm).
//!
//! ```no_run
//! use portable_pty::{CommandBuilder, PtySize, native_pty_system, PtySystem};
//! use anyhow::Error;
//!
//! // Use the native pty implementation for the system
//! let pty_system = native_pty_system();
//!
//! // Create a new pty
//! let mut pair = pty_system.openpty(PtySize {
//!     rows: 24,
//!     cols: 80,
//!     // Not all systems support pixel_width, pixel_height,
//!     // but it is good practice to set it to something
//!     // that matches the size of the selected font.  That
//!     // is more complex than can be shown here in this
//!     // brief example though!
//!     pixel_width: 0,
//!     pixel_height: 0,
//! })?;
//!
//! // Spawn a shell into the pty
//! let cmd = CommandBuilder::new("bash");
//! let child = pair.slave.spawn_command(cmd)?;
//!
//! // Read and parse output from the pty with reader
//! let mut reader = pair.master.try_clone_reader()?;
//!
//! // Send data to the pty by writing to the master
//! writeln!(pair.master.take_writer()?, "ls -l\r\n")?;
//! # Ok::<(), Error>(())
//! ```
//!
use anyhow::Error;
use downcast_rs::{Downcast, impl_downcast};
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
use std::io::Result as IoResult;
#[cfg(windows)]
use std::os::windows::prelude::{AsRawHandle, RawHandle};

pub mod cmdbuilder;
pub use cmdbuilder::{CommandBuilder, ControllingTty};

#[cfg(unix)]
pub mod unix;
#[cfg(windows)]
pub mod win;

pub mod serial;

#[cfg(test)]
mod log_capture;

/// Represents the size of the visible display area in the pty
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PtySize {
    /// The number of lines of text
    pub rows: u16,
    /// The number of columns of text
    pub cols: u16,
    /// The width of a cell in pixels.  Note that some systems never
    /// fill this value and ignore it.
    pub pixel_width: u16,
    /// The height of a cell in pixels.  Note that some systems never
    /// fill this value and ignore it.
    pub pixel_height: u16,
}

impl Default for PtySize {
    fn default() -> Self {
        Self {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

/// A readable pty handle that can additionally report the slave's termios.
///
/// This mirrors [`std::io::Read`] (output from the slave is readable via this
/// stream) but adds [`PtyReader::get_termios`], so a reader-owning thread can
/// inspect the slave's line-discipline flags (e.g. `ECHO`/`ICANON` for
/// password-prompt detection) right after a read burst, without needing shared
/// access to the [`MasterPty`] itself. On non-unix platforms `get_termios`
/// returns `None`. On unix it also offers [`PtyReader::wait_fd`], the descriptor
/// being read, so the owner can wait on it together with other descriptors.
pub trait PtyReader: std::io::Read + Send {
    /// The descriptor this reader reads, so its owner can wait for it to become
    /// readable alongside other descriptors (for example to be woken without
    /// data). `None` when the reader has no such descriptor.
    #[cfg(unix)]
    fn wait_fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        None
    }

    /// Return the termios associated with the underlying stream, if the
    /// platform supports it. Mirrors [`MasterPty::get_termios`], but callable
    /// from the owner of this reader handle.
    #[cfg(unix)]
    fn get_termios(&self) -> Option<nix::sys::termios::Termios> {
        None
    }
}

/// Represents the master/control end of the pty
pub trait MasterPty: Downcast + Send {
    /// Inform the kernel and thus the child process that the window resized.
    /// It will update the winsize information maintained by the kernel,
    /// and generate a signal for the child to notice and update its state.
    ///
    /// # Errors
    ///
    /// Returns an error if the kernel rejects the new size.
    fn resize(&self, size: PtySize) -> Result<(), Error>;
    /// Retrieves the size of the pty as known by the kernel
    ///
    /// # Errors
    ///
    /// Returns an error if the size cannot be queried.
    fn get_size(&self) -> Result<PtySize, Error>;
    /// Obtain a readable handle; output from the slave(s) is readable
    /// via this stream.
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying handle cannot be duplicated.
    fn try_clone_reader(&self) -> Result<Box<dyn std::io::Read + Send>, Error>;
    /// Obtain a readable handle that can also report the slave's termios.
    ///
    /// Like [`MasterPty::try_clone_reader`], but the returned handle
    /// implements [`PtyReader`], so the reader-owning thread can query
    /// termios (e.g. for password-prompt echo detection) directly, rather
    /// than requiring the [`MasterPty`] to be shared across threads. The
    /// default implementation returns an error; platforms that support it
    /// (unix) override it.
    ///
    /// # Errors
    ///
    /// Returns an error if the platform does not support it, or if the
    /// underlying handle cannot be duplicated.
    fn try_clone_reader_termios(&self) -> Result<Box<dyn PtyReader>, Error> {
        Err(anyhow::anyhow!(
            "try_clone_reader_termios is not supported on this platform"
        ))
    }
    /// Obtain a writable handle; writing to it will send data to the
    /// slave end.
    /// Dropping the writer writes nothing to the slave end; it does not
    /// send EOF.
    /// It is invalid to take the writer more than once.
    ///
    /// # Errors
    ///
    /// Returns an error if the writer was already taken, or if the
    /// underlying handle cannot be duplicated.
    fn take_writer(&self) -> Result<Box<dyn std::io::Write + Send>, Error>;

    /// If applicable to the type of the tty, return the local process id
    /// of the process group or session leader
    #[cfg(unix)]
    fn process_group_leader(&self) -> Option<libc::pid_t>;

    /// If `get_termios()` and `process_group_leader()` are both implemented and
    /// return Some, then `as_raw_fd()` should return the same underlying fd
    /// associated with the stream. This is to enable applications that
    /// "know things" to query similar information for themselves.
    #[cfg(unix)]
    fn as_raw_fd(&self) -> Option<unix::RawFd>;

    #[cfg(unix)]
    fn tty_name(&self) -> Option<std::path::PathBuf>;

    /// If applicable to the type of the tty, return the termios
    /// associated with the stream
    #[cfg(unix)]
    fn get_termios(&self) -> Option<nix::sys::termios::Termios> {
        None
    }
}
impl_downcast!(MasterPty);

/// Represents a child process spawned into the pty.
/// This handle can be used to wait for or terminate that child process.
pub trait Child: std::fmt::Debug + ChildKiller + Downcast + Send {
    /// Poll the child to see if it has completed.
    /// Does not block.
    /// Returns None if the child has not yet terminated,
    /// else returns its exit status.
    ///
    /// # Errors
    ///
    /// Returns an error if the child's status cannot be queried.
    fn try_wait(&mut self) -> IoResult<Option<ExitStatus>>;
    /// Blocks execution until the child process has completed,
    /// yielding its exit status.
    ///
    /// # Errors
    ///
    /// Returns an error if waiting on the child fails.
    fn wait(&mut self) -> IoResult<ExitStatus>;
    /// Returns the process identifier of the child process,
    /// if applicable
    fn process_id(&self) -> Option<u32>;
    /// Returns the process handle of the child process, if applicable.
    /// Only available on Windows.
    #[cfg(windows)]
    fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle>;
}
impl_downcast!(Child);

/// Represents the ability to signal a Child to terminate
pub trait ChildKiller: std::fmt::Debug + Downcast + Send {
    /// Terminate the child process
    ///
    /// # Errors
    ///
    /// Returns an error if the child cannot be signalled.
    fn kill(&mut self) -> IoResult<()>;

    /// Clone an object that can be split out from the Child in order
    /// to send it signals independently from a thread that may be
    /// blocked in `.wait`.
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync>;
}
impl_downcast!(ChildKiller);

/// Represents the slave side of a pty.
/// Can be used to spawn processes into the pty.
pub trait SlavePty {
    /// Spawns the command specified by the provided `CommandBuilder`
    ///
    /// # Errors
    ///
    /// Returns an error if the command cannot be resolved or spawned.
    fn spawn_command(&self, cmd: CommandBuilder) -> Result<Box<dyn Child + Send + Sync>, Error>;
}

/// Represents the exit status of a child process.
#[derive(Debug, Clone)]
pub struct ExitStatus {
    code: u32,
    signal: Option<String>,
    signal_number: Option<i32>,
}

impl ExitStatus {
    /// Construct an `ExitStatus` from a process return code
    #[must_use]
    pub const fn with_exit_code(code: u32) -> Self {
        Self {
            code,
            signal: None,
            signal_number: None,
        }
    }

    /// Construct an `ExitStatus` from a signal name
    #[must_use]
    pub fn with_signal(signal: &str) -> Self {
        Self {
            code: 1,
            signal: Some(signal.to_string()),
            signal_number: None,
        }
    }

    /// Returns true if the status indicates successful completion
    #[must_use]
    pub const fn success(&self) -> bool {
        match self.signal {
            None => self.code == 0,
            Some(_) => false,
        }
    }

    /// Returns the exit code that this `ExitStatus` was constructed with
    #[must_use]
    pub const fn exit_code(&self) -> u32 {
        self.code
    }

    /// Returns the signal if present that this `ExitStatus` was constructed with
    #[must_use]
    pub fn signal(&self) -> Option<&str> {
        self.signal.as_deref()
    }

    /// Returns the number of the signal that terminated the process, when it
    /// is known.
    ///
    /// Only a status converted from a Unix [`std::process::ExitStatus`] that
    /// reports a signal carries one; statuses built with
    /// [`ExitStatus::with_exit_code`] or [`ExitStatus::with_signal`], and every
    /// status on other platforms, return `None`.
    #[must_use]
    pub const fn signal_number(&self) -> Option<i32> {
        self.signal_number
    }
}

impl From<std::process::ExitStatus> for ExitStatus {
    fn from(status: std::process::ExitStatus) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;

            if let Some(signal) = status.signal() {
                let signal_number = signal;
                // SAFETY: `strsignal` takes a plain signal number and returns
                // null or a NUL-terminated string in libc-owned storage. POSIX
                // does not make it thread-safe: a concurrent `strsignal` or
                // `setlocale` call in another thread could overwrite that
                // storage between this call and the copy below. The string is
                // copied out immediately, so the window is a few instructions,
                // and the worst outcome is a garbled description (the signal
                // number is carried separately). The description text
                // ("Terminated") is user visible, which a thread-safe
                // alternative such as a signal-name lookup would change.
                let signame = unsafe { libc::strsignal(signal) };
                let signal = if signame.is_null() {
                    format!("Signal {signal}")
                } else {
                    // SAFETY: `signame` was checked non-null above, and the
                    // string is copied out before any further libc call.
                    let signame = unsafe { std::ffi::CStr::from_ptr(signame) };
                    signame.to_string_lossy().to_string()
                };

                return Self {
                    code: status.code().map_or(1, i32::cast_unsigned),
                    signal: Some(signal),
                    signal_number: Some(signal_number),
                };
            }
        }

        let code = status
            .code()
            .map_or_else(|| u32::from(!status.success()), i32::cast_unsigned);

        Self {
            code,
            signal: None,
            signal_number: None,
        }
    }
}

impl std::fmt::Display for ExitStatus {
    fn fmt(&self, fmt: &mut std::fmt::Formatter) -> std::fmt::Result {
        if self.success() {
            write!(fmt, "Success")
        } else {
            match &self.signal {
                Some(sig) => write!(fmt, "Terminated by {sig}"),
                None => write!(fmt, "Exited with code {}", self.code),
            }
        }
    }
}

pub struct PtyPair {
    // slave is listed first so that it is dropped first.
    // The drop order is stable and specified by rust rfc 1857
    pub slave: Box<dyn SlavePty + Send>,
    pub master: Box<dyn MasterPty + Send>,
}

/// The `PtySystem` trait allows an application to work with multiple
/// possible Pty implementations at runtime.  This is important on
/// Windows systems which have a variety of implementations.
pub trait PtySystem: Downcast {
    /// Create a new Pty instance with the window size set to the specified
    /// dimensions.  Returns a (master, slave) Pty pair.  The master side
    /// is used to drive the slave side.
    ///
    /// # Errors
    ///
    /// Returns an error if the pty cannot be created.
    fn openpty(&self, size: PtySize) -> anyhow::Result<PtyPair>;
}
impl_downcast!(PtySystem);

impl Child for std::process::Child {
    fn try_wait(&mut self) -> IoResult<Option<ExitStatus>> {
        Self::try_wait(self).map(|s| s.map(Into::into))
    }

    fn wait(&mut self) -> IoResult<ExitStatus> {
        Self::wait(self).map(Into::into)
    }

    fn process_id(&self) -> Option<u32> {
        Some(self.id())
    }

    #[cfg(windows)]
    fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
        Some(std::os::windows::io::AsRawHandle::as_raw_handle(self))
    }
}

#[derive(Debug)]
struct ProcessSignaller {
    pid: Option<u32>,

    #[cfg(windows)]
    handle: Option<filedescriptor::OwnedHandle>,
}

#[cfg(windows)]
impl ChildKiller for ProcessSignaller {
    fn kill(&mut self) -> IoResult<()> {
        if let Some(handle) = &self.handle {
            // SAFETY: `handle` is an owned, open process handle for as long as
            // `self` lives, so it is valid for the duration of the call;
            // `TerminateProcess` has no other preconditions.
            unsafe {
                if windows_sys::Win32::System::Threading::TerminateProcess(
                    handle.as_raw_handle(),
                    127,
                ) == 0
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
        }
        Ok(())
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Self {
            pid: self.pid,
            handle: self.handle.as_ref().and_then(|h| h.try_clone().ok()),
        })
    }
}

#[cfg(unix)]
impl ChildKiller for ProcessSignaller {
    fn kill(&mut self) -> IoResult<()> {
        if let Some(pid) = self.pid {
            let pid = <libc::pid_t as conv2::ValueFrom<u32>>::value_from(pid)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
            // SAFETY: `kill` takes plain integers and touches no memory; a pid
            // that no longer exists fails with `ESRCH`.
            let result = unsafe { libc::kill(pid, libc::SIGHUP) };
            if result != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Self { pid: self.pid })
    }
}

impl ChildKiller for std::process::Child {
    fn kill(&mut self) -> IoResult<()> {
        #[cfg(unix)]
        {
            // On unix, we send the SIGHUP signal instead of trying to kill
            // the process. The default behavior of a process receiving this
            // signal is to be killed unless it configured a signal handler.
            let pid = <libc::pid_t as conv2::ValueFrom<u32>>::value_from(self.id())
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
            // SAFETY: `kill` takes plain integers and touches no memory; a pid
            // that no longer exists fails with `ESRCH`.
            let result = unsafe { libc::kill(pid, libc::SIGHUP) };
            if result != 0 {
                return Err(std::io::Error::last_os_error());
            }

            // We successfully delivered SIGHUP, but the semantics of Child::kill
            // are that on success the process is dead or shortly about to
            // terminate.  Since SIGUP doesn't guarantee termination, we
            // give the process a bit of a grace period to shutdown or do whatever
            // it is doing in its signal handler before we proceed with the
            // full on kill.
            for attempt in 0..5 {
                if attempt > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }

                if let Ok(Some(_)) = self.try_wait() {
                    // It completed, so report success!
                    return Ok(());
                }
            }

            // it's still alive after a grace period, so proceed with a kill
        }

        // The inherent `std::process::Child::kill`: path resolution prefers
        // inherent methods over this trait's, so this is not a recursive call.
        Self::kill(self)
    }

    #[cfg(windows)]
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        struct RawDup(RawHandle);
        impl AsRawHandle for RawDup {
            fn as_raw_handle(&self) -> RawHandle {
                self.0
            }
        }

        Box::new(ProcessSignaller {
            pid: self.process_id(),
            handle: Child::as_raw_handle(self)
                .as_ref()
                .and_then(|h| filedescriptor::OwnedHandle::dup(&RawDup(*h)).ok()),
        })
    }

    #[cfg(unix)]
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(ProcessSignaller {
            pid: self.process_id(),
        })
    }
}

#[must_use]
pub fn native_pty_system() -> Box<dyn PtySystem + Send> {
    Box::new(NativePtySystem::default())
}

#[cfg(unix)]
pub type NativePtySystem = unix::UnixPtySystem;
#[cfg(windows)]
pub type NativePtySystem = win::conpty::ConPtySystem;

#[cfg(test)]
mod exit_status_tests {
    use super::ExitStatus;

    #[test]
    fn constructors_carry_no_signal_number() {
        assert_eq!(ExitStatus::with_exit_code(3).signal_number(), None);
        assert_eq!(ExitStatus::with_signal("Terminated").signal_number(), None);
    }

    #[cfg(unix)]
    #[test]
    fn unix_signal_death_reports_its_number() {
        use std::os::unix::process::ExitStatusExt;

        // A raw wait status whose low seven bits hold the terminating signal.
        let status = ExitStatus::from(std::process::ExitStatus::from_raw(libc::SIGTERM));
        assert_eq!(status.signal_number(), Some(libc::SIGTERM));
        assert!(status.signal().is_some());
        assert!(!status.success());
    }

    #[cfg(unix)]
    #[test]
    fn unix_normal_exit_has_no_signal_number() {
        use std::os::unix::process::ExitStatusExt;

        // A raw wait status for a normal exit carries the code in bits 8..16.
        let status = ExitStatus::from(std::process::ExitStatus::from_raw(7 << 8));
        assert_eq!(status.signal_number(), None);
        assert_eq!(status.exit_code(), 7);
    }
}
