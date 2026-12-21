use crate::{
    AsRawFileDescriptor, AsRawSocketDescriptor, BlockingMode, Error, FileDescriptor,
    FromRawFileDescriptor, FromRawSocketDescriptor, HandleType, IntoRawFileDescriptor,
    IntoRawSocketDescriptor, OwnedHandle, Pipe, Result, StdioDescriptor,
};
use conv2::ValueFrom;
use std::os::unix::prelude::*;

/// `RawFileDescriptor` is a platform independent type alias for the
/// underlying platform file descriptor type.  It is primarily useful
/// for avoiding using `cfg` blocks in platform independent code.
pub type RawFileDescriptor = RawFd;

/// `SocketDescriptor` is a platform independent type alias for the
/// underlying platform socket descriptor type.  It is primarily useful
/// for avoiding using `cfg` blocks in platform independent code.
pub type SocketDescriptor = RawFd;

impl<T: AsRawFd> AsRawFileDescriptor for T {
    fn as_raw_file_descriptor(&self) -> RawFileDescriptor {
        self.as_raw_fd()
    }
}

impl<T: IntoRawFd> IntoRawFileDescriptor for T {
    fn into_raw_file_descriptor(self) -> RawFileDescriptor {
        self.into_raw_fd()
    }
}

impl<T: FromRawFd> FromRawFileDescriptor for T {
    unsafe fn from_raw_file_descriptor(fd: RawFileDescriptor) -> Self {
        // SAFETY: the caller of this unsafe trait method guarantees `fd` is an
        // open descriptor that nothing else closes, which is the contract
        // `from_raw_fd` requires.
        unsafe { Self::from_raw_fd(fd) }
    }
}

impl<T: AsRawFd> AsRawSocketDescriptor for T {
    fn as_socket_descriptor(&self) -> SocketDescriptor {
        self.as_raw_fd()
    }
}

impl<T: IntoRawFd> IntoRawSocketDescriptor for T {
    fn into_socket_descriptor(self) -> SocketDescriptor {
        self.into_raw_fd()
    }
}

impl<T: FromRawFd> FromRawSocketDescriptor for T {
    unsafe fn from_socket_descriptor(fd: SocketDescriptor) -> Self {
        // SAFETY: the caller of this unsafe trait method guarantees `fd` is an
        // open descriptor that nothing else closes, which is the contract
        // `from_raw_fd` requires.
        unsafe { Self::from_raw_fd(fd) }
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: `self.handle` is an open descriptor owned by this
        // `OwnedHandle` (`into_raw_fd` forgets `self` before handing it out),
        // and drop runs once, so it is closed exactly once.
        unsafe {
            libc::close(self.handle);
        }
    }
}

impl std::os::fd::AsFd for OwnedHandle {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        // SAFETY: `self.handle` stays open for as long as `self` lives, and
        // the returned borrow cannot outlive `&self`.
        unsafe { std::os::fd::BorrowedFd::borrow_raw(self.handle) }
    }
}

impl AsRawFd for OwnedHandle {
    fn as_raw_fd(&self) -> RawFd {
        self.handle
    }
}

impl IntoRawFd for OwnedHandle {
    fn into_raw_fd(self) -> RawFd {
        let fd = self.handle;
        std::mem::forget(self);
        fd
    }
}

impl FromRawFd for OwnedHandle {
    unsafe fn from_raw_fd(fd: RawFd) -> Self {
        Self {
            handle: fd,
            handle_type: HandleType::Unknown,
        }
    }
}

impl OwnedHandle {
    /// Helper function to set the close-on-exec flag for a raw descriptor
    fn cloexec(&mut self) -> Result<()> {
        // SAFETY: `self.handle` is an open descriptor owned by `self`;
        // `F_GETFD` takes no pointer arguments.
        let flags = unsafe { libc::fcntl(self.handle, libc::F_GETFD) };
        if flags == -1 {
            return Err(Error::Fcntl(std::io::Error::last_os_error()));
        }
        // SAFETY: `self.handle` is an open descriptor owned by `self`;
        // `F_SETFD` takes an integer flag word, not a pointer.
        let result = unsafe { libc::fcntl(self.handle, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
        if result == -1 {
            Err(Error::Cloexec(std::io::Error::last_os_error()))
        } else {
            Ok(())
        }
    }

    fn non_atomic_dup(fd: RawFd) -> Result<Self> {
        // SAFETY: `dup` only reads the descriptor number; an invalid one is
        // reported as `EBADF` rather than causing undefined behaviour.
        let duped = unsafe { libc::dup(fd) };
        if duped == -1 {
            Err(Error::Dup {
                fd: fd.into(),
                source: std::io::Error::last_os_error(),
            })
        } else {
            let mut owned = Self {
                handle: duped,
                handle_type: HandleType::Unknown,
            };
            owned.cloexec()?;
            Ok(owned)
        }
    }

    /// Duplicates `fd` onto `dest_fd` with `dup2`, then sets close-on-exec in
    /// a second step.
    ///
    /// # Safety
    ///
    /// `dest_fd` is closed and replaced, so the caller must own it or accept
    /// that every other user of that descriptor number sees a different file.
    unsafe fn non_atomic_dup2(fd: RawFd, dest_fd: RawFd) -> Result<Self> {
        // SAFETY: `dup2` is memory-safe for any pair of descriptor numbers (a
        // bad `fd` is `EBADF`); the one obligation is replacing `dest_fd`,
        // which this function's contract passes to its caller.
        let duped = unsafe { libc::dup2(fd, dest_fd) };
        if duped == -1 {
            Err(Error::Dup2 {
                src_fd: fd.into(),
                dest_fd: dest_fd.into(),
                source: std::io::Error::last_os_error(),
            })
        } else {
            let mut owned = Self {
                handle: duped,
                handle_type: HandleType::Unknown,
            };
            owned.cloexec()?;
            Ok(owned)
        }
    }

    #[inline]
    pub(crate) fn dup_impl<F: AsRawFileDescriptor>(
        fd: &F,
        handle_type: HandleType,
    ) -> Result<Self> {
        let fd = fd.as_raw_file_descriptor();
        // SAFETY: `F_DUPFD_CLOEXEC` takes an integer minimum descriptor and
        // only reads `fd`; an invalid descriptor is reported as `EBADF`.
        let duped = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
        if duped == -1 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINVAL) {
                // We may be running on eg: WSL or an old kernel that
                // doesn't support F_DUPFD_CLOEXEC; fall back.
                Self::non_atomic_dup(fd)
            } else {
                Err(Error::Dup {
                    fd: fd.into(),
                    source: err,
                })
            }
        } else {
            Ok(Self {
                handle: duped,
                handle_type,
            })
        }
    }

    /// Duplicates `fd` onto `dest_fd`, closing whatever `dest_fd` referred to.
    ///
    /// # Safety
    ///
    /// The caller must own `dest_fd` or accept that it is silently replaced,
    /// because anything else using that descriptor number sees the new target.
    #[inline]
    pub(crate) unsafe fn dup2_impl<F: AsRawFileDescriptor>(fd: &F, dest_fd: RawFd) -> Result<Self> {
        let fd = fd.as_raw_file_descriptor();
        // SAFETY: `dup2_cloexec` requires the caller to own `dest_fd` or
        // accept its replacement, which is exactly the contract `dup2_impl`
        // passes on to its own caller.
        unsafe { Self::dup2_cloexec(fd, dest_fd) }
    }

    /// Duplicates `fd` onto `dest_fd` with close-on-exec set.
    ///
    /// # Safety
    ///
    /// `dest_fd` is closed and replaced, so the caller must own it or accept
    /// that every other user of that descriptor number sees a different file.
    #[cfg(not(target_os = "linux"))]
    unsafe fn dup2_cloexec(fd: RawFd, dest_fd: RawFd) -> Result<Self> {
        // SAFETY: the replacement of `dest_fd` is this function's own
        // contract, which the caller has accepted.
        unsafe { Self::non_atomic_dup2(fd, dest_fd) }
    }

    /// Duplicates `fd` onto `dest_fd` with close-on-exec set.
    ///
    /// # Safety
    ///
    /// `dest_fd` is closed and replaced, so the caller must own it or accept
    /// that every other user of that descriptor number sees a different file.
    #[cfg(target_os = "linux")]
    unsafe fn dup2_cloexec(fd: RawFd, dest_fd: RawFd) -> Result<Self> {
        // SAFETY: `dup3` is memory-safe for any pair of descriptor numbers (a
        // bad `fd` is `EBADF`) and a constant flag word; the one obligation
        // is replacing `dest_fd`, which this function's contract passes to
        // its caller.
        let duped = unsafe { libc::dup3(fd, dest_fd, libc::O_CLOEXEC) };

        if duped == -1 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINVAL) {
                // We may be running on eg: WSL or an old kernel that
                // doesn't support O_CLOEXEC; fall back.
                //
                // SAFETY: the replacement of `dest_fd` is this function's
                // own contract, which the caller has accepted.
                unsafe { Self::non_atomic_dup2(fd, dest_fd) }
            } else {
                Err(Error::Dup2 {
                    src_fd: fd.into(),
                    dest_fd: dest_fd.into(),
                    source: err,
                })
            }
        } else {
            Ok(Self {
                handle: duped,
                handle_type: HandleType::Unknown,
            })
        }
    }

    pub(crate) const fn probe_handle_type(_handle: RawFileDescriptor) -> HandleType {
        HandleType::Unknown
    }
}

impl std::io::Read for FileDescriptor {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        // SAFETY: `self.handle.handle` is an open descriptor owned by `self`,
        // and `buf` is a live writable allocation of `buf.len()` bytes.
        let size = unsafe { libc::read(self.handle.handle, buf.as_mut_ptr().cast(), buf.len()) };
        usize::value_from(size).map_err(|_| std::io::Error::last_os_error())
    }
}

impl std::io::Write for FileDescriptor {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // SAFETY: `self.handle.handle` is an open descriptor owned by `self`,
        // and `buf` is a live readable allocation of `buf.len()` bytes.
        let size = unsafe { libc::write(self.handle.handle, buf.as_ptr().cast(), buf.len()) };
        usize::value_from(size).map_err(|_| std::io::Error::last_os_error())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::os::fd::AsFd for FileDescriptor {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.handle.as_fd()
    }
}

impl AsRawFd for FileDescriptor {
    fn as_raw_fd(&self) -> RawFd {
        self.handle.as_raw_fd()
    }
}

impl IntoRawFd for FileDescriptor {
    fn into_raw_fd(self) -> RawFd {
        self.handle.into_raw_fd()
    }
}

impl FromRawFd for FileDescriptor {
    unsafe fn from_raw_fd(fd: RawFd) -> Self {
        Self {
            // SAFETY: the caller of this unsafe trait method guarantees `fd`
            // is an open descriptor that nothing else closes.
            handle: unsafe { OwnedHandle::from_raw_fd(fd) },
        }
    }
}

impl FileDescriptor {
    #[inline]
    pub(crate) fn as_stdio_impl(&self) -> Result<std::process::Stdio> {
        let duped = OwnedHandle::dup(self)?;
        let fd = duped.into_raw_fd();
        // SAFETY: `fd` was just released by `into_raw_fd`, so it is open and
        // owned by nothing else; `Stdio` takes over closing it.
        let stdio = unsafe { std::process::Stdio::from_raw_fd(fd) };
        Ok(stdio)
    }

    #[inline]
    pub(crate) fn into_stdio_impl(self) -> std::process::Stdio {
        let fd = self.into_raw_fd();
        // SAFETY: `fd` was just released by `into_raw_fd`, so it is open and
        // owned by nothing else; `Stdio` takes over closing it.
        unsafe { std::process::Stdio::from_raw_fd(fd) }
    }

    #[inline]
    pub(crate) fn as_file_impl(&self) -> Result<std::fs::File> {
        let duped = OwnedHandle::dup(self)?;
        let fd = duped.into_raw_fd();
        // SAFETY: `fd` was just released by `into_raw_fd`, so it is open and
        // owned by nothing else; `File` takes over closing it.
        let stdio = unsafe { std::fs::File::from_raw_fd(fd) };
        Ok(stdio)
    }

    #[inline]
    pub(crate) fn set_non_blocking_impl(&mut self, mode: BlockingMode) -> Result<()> {
        let on: libc::c_int = match mode {
            BlockingMode::Blocking => 0,
            BlockingMode::NonBlocking => 1,
        };
        // SAFETY: `self.handle` is an open descriptor owned by `self`, and
        // `FIONBIO` reads one `c_int` through the pointer, which refers to the
        // live local `on`.
        let res = unsafe {
            libc::ioctl(
                self.handle.as_raw_file_descriptor(),
                libc::FIONBIO,
                &raw const on,
            )
        };
        if res == 0 {
            Ok(())
        } else {
            Err(Error::FionBio(std::io::Error::last_os_error()))
        }
    }

    /// Attempt to duplicate the underlying handle from an object that is
    /// representable as the system `RawFileDescriptor` type and assign it to
    /// a destination file descriptor. It then returns a `FileDescriptor`
    /// wrapped around the duplicate.  Since the duplication requires kernel
    /// resources that may not be available, this is a potentially fallible operation.
    /// The returned handle has a separate lifetime from the source, but
    /// references the same object at the kernel level.
    ///
    /// # Errors
    ///
    /// Returns an error if the operating system cannot duplicate the
    /// descriptor onto `dest_fd`.
    ///
    /// # Safety
    ///
    /// `dest_fd` is closed and replaced by the duplicate. The caller must own
    /// `dest_fd`, or accept that every other user of that descriptor number
    /// now sees a different file.
    pub unsafe fn dup2<F: AsRawFileDescriptor>(f: &F, dest_fd: RawFd) -> Result<Self> {
        // SAFETY: the caller of this function accepts the replacement of
        // `dest_fd`, which is the only obligation `dup2_impl` has.
        unsafe { OwnedHandle::dup2_impl(f, dest_fd) }.map(|handle| Self { handle })
    }

    /// Helper function to unset the close-on-exec flag for a raw descriptor
    fn no_cloexec(fd: RawFd) -> Result<()> {
        // SAFETY: `F_GETFD` takes no pointer arguments and only reads `fd`;
        // an invalid descriptor is reported as `EBADF`.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags == -1 {
            return Err(Error::Fcntl(std::io::Error::last_os_error()));
        }
        // SAFETY: `F_SETFD` takes an integer flag word, not a pointer, and
        // only reads `fd`.
        let result = unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) };
        if result == -1 {
            Err(Error::Cloexec(std::io::Error::last_os_error()))
        } else {
            Ok(())
        }
    }

    pub(crate) fn redirect_stdio_impl<F: AsRawFileDescriptor>(
        f: &F,
        stdio: StdioDescriptor,
    ) -> Result<Self> {
        Self::redirect_stdio_with(f, stdio, Self::no_cloexec)
    }

    /// The body of `redirect_stdio_impl`, with the step that clears
    /// close-on-exec on the redirected descriptor passed in. That step cannot
    /// be made to fail on a descriptor `dup2` has just installed, so a test
    /// injects a failing one to reach the rollback.
    fn redirect_stdio_with<F: AsRawFileDescriptor>(
        f: &F,
        stdio: StdioDescriptor,
        clear_cloexec: impl Fn(RawFd) -> Result<()>,
    ) -> Result<Self> {
        let std_descriptor = match stdio {
            StdioDescriptor::Stdin => libc::STDIN_FILENO,
            StdioDescriptor::Stdout => libc::STDOUT_FILENO,
            StdioDescriptor::Stderr => libc::STDERR_FILENO,
        };

        let std_original = Self::dup(&std_descriptor)?;
        // Assign f into std_descriptor, then convert to an fd so that
        // we don't close it when the returned FileDescriptor is dropped.
        // Then we discard/ignore the fd because it is nominally owned by
        // the stdio machinery for the process
        //
        // SAFETY: `dup2` needs `f` to be an open descriptor and
        // `std_descriptor` to be a number the caller may replace. `f` is
        // borrowed and so open for the call; `std_descriptor` is one of the
        // three standard-stream numbers, which this function exists to
        // replace, and the stream it held is still reachable through
        // `std_original`, which the caller gets back.
        let _ = unsafe { Self::dup2(f, std_descriptor) }?.into_raw_fd();
        if let Err(err) = clear_cloexec(std_descriptor) {
            // The process is left as it was: put the original stream back
            // and re-clear close-on-exec, which `dup2` set. Both steps are
            // best effort because there is no further fallback; the error
            // from the first clear is the one reported. The re-clear is the
            // real step, not the injected one, so the restored original is
            // left inheritable exactly as it was found.
            //
            // SAFETY: as above; `std_original` is open and owned by this
            // function, and `std_descriptor` is the number being restored.
            let _ =
                unsafe { Self::dup2(&std_original, std_descriptor) }.map(IntoRawFd::into_raw_fd);
            let _ = Self::no_cloexec(std_descriptor);
            return Err(err);
        }

        Ok(std_original)
    }
}

impl Pipe {
    /// Creates a pipe whose two ends are close-on-exec.
    ///
    /// # Errors
    ///
    /// Returns an error if the operating system cannot create the pipe.
    #[cfg(target_os = "linux")]
    pub fn new() -> Result<Self> {
        let mut fds = [-1_i32; 2];
        // SAFETY: `pipe2` writes two descriptors into the two-element array
        // `fds`, which is live and writable.
        let res = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
        if res == -1 {
            Err(Error::Pipe(std::io::Error::last_os_error()))
        } else {
            let read = FileDescriptor {
                handle: OwnedHandle {
                    handle: fds[0],
                    handle_type: HandleType::Unknown,
                },
            };
            let write = FileDescriptor {
                handle: OwnedHandle {
                    handle: fds[1],
                    handle_type: HandleType::Unknown,
                },
            };
            Ok(Self { read, write })
        }
    }

    /// Creates a pipe whose two ends are close-on-exec.
    ///
    /// # Errors
    ///
    /// Returns an error if the operating system cannot create the pipe or
    /// set the close-on-exec flag.
    #[cfg(not(target_os = "linux"))]
    pub fn new() -> Result<Self> {
        let mut fds = [-1_i32; 2];
        // SAFETY: `pipe` writes two descriptors into the two-element array
        // `fds`, which is live and writable.
        let res = unsafe { libc::pipe(fds.as_mut_ptr()) };
        if res == -1 {
            Err(Error::Pipe(std::io::Error::last_os_error()))
        } else {
            let mut read = FileDescriptor {
                handle: OwnedHandle {
                    handle: fds[0],
                    handle_type: HandleType::Unknown,
                },
            };
            let mut write = FileDescriptor {
                handle: OwnedHandle {
                    handle: fds[1],
                    handle_type: HandleType::Unknown,
                },
            };
            read.handle.cloexec()?;
            write.handle.cloexec()?;
            Ok(Self { read, write })
        }
    }
}

#[cfg(target_os = "linux")]
#[doc(hidden)]
pub fn socketpair_impl() -> Result<(FileDescriptor, FileDescriptor)> {
    let mut fds = [-1_i32; 2];
    // SAFETY: `socketpair` writes two descriptors into the two-element array
    // `fds`, which is live and writable.
    let res = unsafe {
        libc::socketpair(
            libc::PF_LOCAL,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC,
            0,
            fds.as_mut_ptr(),
        )
    };
    if res == -1 {
        Err(Error::Socketpair(std::io::Error::last_os_error()))
    } else {
        let read = FileDescriptor {
            handle: OwnedHandle {
                handle: fds[0],
                handle_type: HandleType::Unknown,
            },
        };
        let write = FileDescriptor {
            handle: OwnedHandle {
                handle: fds[1],
                handle_type: HandleType::Unknown,
            },
        };
        Ok((read, write))
    }
}

#[cfg(not(target_os = "linux"))]
#[doc(hidden)]
pub fn socketpair_impl() -> Result<(FileDescriptor, FileDescriptor)> {
    let mut fds = [-1_i32; 2];
    // SAFETY: `socketpair` writes two descriptors into the two-element array
    // `fds`, which is live and writable.
    let res = unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) };
    if res == -1 {
        Err(Error::Socketpair(std::io::Error::last_os_error()))
    } else {
        let mut read = FileDescriptor {
            handle: OwnedHandle {
                handle: fds[0],
                handle_type: HandleType::Unknown,
            },
        };
        let mut write = FileDescriptor {
            handle: OwnedHandle {
                handle: fds[1],
                handle_type: HandleType::Unknown,
            },
        };
        read.handle.cloexec()?;
        write.handle.cloexec()?;
        Ok((read, write))
    }
}

pub use libc::{POLLERR, POLLHUP, POLLIN, POLLOUT, pollfd};
use std::time::Duration;

#[cfg(not(target_os = "macos"))]
#[doc(hidden)]
pub fn poll_impl(pfd: &mut [pollfd], duration: Option<Duration>) -> Result<usize> {
    let nfds = libc::nfds_t::value_from(pfd.len())
        .map_err(|_| Error::Poll(std::io::Error::from(std::io::ErrorKind::InvalidInput)))?;
    // SAFETY: `pfd` is a live, writable slice of `pollfd`, and `nfds` is its
    // length.
    let poll_result =
        unsafe { libc::poll(pfd.as_mut_ptr(), nfds, crate::poll_timeout_ms(duration)) };
    usize::value_from(poll_result).map_err(|_| Error::Poll(std::io::Error::last_os_error()))
}

// macOS has a broken poll(2) implementation, so we introduce a layer to deal with that here
#[cfg(target_os = "macos")]
mod macos {
    use super::{Duration, Error, Result, pollfd};
    use conv2::ValueFrom;
    use libc::{FD_ISSET, FD_SET, FD_SETSIZE, FD_ZERO, POLLERR, POLLIN, POLLOUT, fd_set, timeval};
    use std::os::unix::io::RawFd;

    struct FdSet {
        set: fd_set,
    }

    #[inline]
    fn check_fd(fd: RawFd) -> Result<()> {
        let Ok(index) = usize::value_from(fd) else {
            return Err(Error::IllegalFdValue(fd.into()));
        };
        if index >= FD_SETSIZE {
            return Err(Error::FdValueOutsideFdSetSize(fd.into()));
        }
        Ok(())
    }

    impl FdSet {
        fn new() -> Self {
            let mut set = std::mem::MaybeUninit::uninit();
            // SAFETY: `FD_ZERO` initialises the whole `fd_set` that
            // `set.as_mut_ptr()` points at, so `assume_init` is sound after it.
            unsafe {
                FD_ZERO(set.as_mut_ptr());
                Self {
                    set: set.assume_init(),
                }
            }
        }

        fn add(&mut self, fd: RawFd) -> Result<()> {
            check_fd(fd)?;
            // SAFETY: `fd` is in `0..FD_SETSIZE` (checked above) and
            // `self.set` is an initialised `fd_set`.
            unsafe {
                FD_SET(fd, &raw mut self.set);
            }
            Ok(())
        }

        fn contains(&mut self, fd: RawFd) -> Result<bool> {
            check_fd(fd)?;
            // SAFETY: `fd` is in `0..FD_SETSIZE` (checked above) and
            // `self.set` is an initialised `fd_set`.
            Ok(unsafe { FD_ISSET(fd, &raw mut self.set) })
        }
    }

    fn materialize(set: &mut Option<FdSet>) -> &mut FdSet {
        set.get_or_insert_with(FdSet::new)
    }

    fn set_ptr(set: &mut Option<FdSet>) -> *mut fd_set {
        set.as_mut()
            .map_or_else(std::ptr::null_mut, |s| std::ptr::from_mut(&mut s.set))
    }

    fn is_set(set: &mut Option<FdSet>, fd: RawFd) -> Result<bool> {
        set.as_mut().map_or(Ok(false), |s| s.contains(fd))
    }

    /// Implements `poll` over `select(2)`.
    ///
    /// # Errors
    ///
    /// Returns an error if a descriptor is negative or too large for an fd
    /// set, or if `select(2)` fails.
    pub fn poll_impl(pfd: &mut [pollfd], duration: Option<Duration>) -> Result<usize> {
        let mut read_set = None;
        let mut write_set = None;
        let mut exception_set = None;
        let mut nfds = 0;

        for item in pfd.iter_mut() {
            item.revents = 0;

            nfds = nfds.max(item.fd);

            if item.events & POLLIN != 0 {
                materialize(&mut read_set).add(item.fd)?;
            }
            if item.events & POLLOUT != 0 {
                materialize(&mut write_set).add(item.fd)?;
            }
            materialize(&mut exception_set).add(item.fd)?;
        }

        // `tv_sec` saturates for a duration too long to represent;
        // `subsec_micros` is below 1_000_000, so `tv_usec` always fits.
        let mut timeout = match duration {
            Some(d) => Some(timeval {
                tv_sec: libc::time_t::value_from(d.as_secs()).unwrap_or(libc::time_t::MAX),
                tv_usec: libc::suseconds_t::value_from(d.subsec_micros()).map_err(|_| {
                    Error::Poll(std::io::Error::from(std::io::ErrorKind::InvalidInput))
                })?,
            }),
            None => None,
        };

        // SAFETY: every non-null set pointer refers to an initialised
        // `fd_set` that lives in this function, every descriptor in them is
        // below `FD_SETSIZE` (checked by `add`), `nfds + 1` bounds them, and
        // the timeout pointer is null or refers to the live local `timeout`.
        let res = unsafe {
            libc::select(
                nfds + 1,
                set_ptr(&mut read_set),
                set_ptr(&mut write_set),
                set_ptr(&mut exception_set),
                timeout
                    .as_mut()
                    .map_or_else(std::ptr::null_mut, std::ptr::from_mut),
            )
        };

        if res < 0 {
            Err(Error::Poll(std::io::Error::last_os_error()))
        } else {
            for item in pfd.iter_mut() {
                if is_set(&mut read_set, item.fd)? {
                    item.revents |= POLLIN;
                }
                if is_set(&mut write_set, item.fd)? {
                    item.revents |= POLLOUT;
                }
                if is_set(&mut exception_set, item.fd)? {
                    item.revents |= POLLERR;
                }
            }

            usize::value_from(res).map_err(|_| Error::Poll(std::io::Error::last_os_error()))
        }
    }
}

#[cfg(target_os = "macos")]
#[doc(hidden)]
pub use macos::poll_impl;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{ErrorKind, Read, Write};

    #[test]
    fn pipe_round_trip() {
        let mut pipe = Pipe::new().unwrap();
        pipe.write.write_all(b"hello").unwrap();
        let mut buf = [0_u8; 5];
        pipe.read.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"hello");
    }

    #[test]
    fn socketpair_round_trip() {
        let (mut a, mut b) = socketpair_impl().unwrap();
        a.write_all(b"ping").unwrap();
        let mut buf = [0_u8; 4];
        b.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"ping");
        b.write_all(b"pong").unwrap();
        a.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"pong");
    }

    #[test]
    fn poll_reports_idle_then_readable_socket() {
        let (a, mut b) = socketpair_impl().unwrap();
        let mut fds = [pollfd {
            fd: a.as_raw_fd(),
            events: POLLIN,
            revents: 0,
        }];
        assert_eq!(
            poll_impl(&mut fds, Some(Duration::from_millis(10))).unwrap(),
            0
        );
        b.write_all(b"x").unwrap();
        assert_eq!(
            poll_impl(&mut fds, Some(Duration::from_millis(1000))).unwrap(),
            1
        );
        assert_ne!(fds[0].revents & POLLIN, 0);
    }

    #[test]
    fn dup_gives_an_independent_working_descriptor() {
        let mut pipe = Pipe::new().unwrap();
        let mut dup_write = FileDescriptor::dup(&pipe.write).unwrap();
        assert_ne!(dup_write.as_raw_fd(), pipe.write.as_raw_fd());
        drop(pipe.write);
        dup_write.write_all(b"via dup").unwrap();
        drop(dup_write);
        let mut s = String::new();
        pipe.read.read_to_string(&mut s).unwrap();
        assert_eq!(s, "via dup");
    }

    #[test]
    fn owned_handle_dup_gives_an_independent_descriptor() {
        let pipe = Pipe::new().unwrap();
        let dup = OwnedHandle::dup(&pipe.write).unwrap();
        assert_ne!(dup.as_raw_fd(), pipe.write.as_raw_fd());
        let mut writer = FileDescriptor::new(dup);
        drop(pipe.write);
        writer.write_all(b"ok").unwrap();
    }

    #[test]
    fn dup_of_an_invalid_descriptor_names_it_in_the_error() {
        // No process can have this many descriptors open, so the number can
        // never name a live one.
        let fd = libc::c_int::MAX;
        let err = OwnedHandle::dup(&fd).unwrap_err();
        assert!(matches!(err, Error::Dup { fd: f, .. } if f == i64::from(fd)));
    }

    /// Serialises the tests that replace descriptor 0: the descriptor table is
    /// shared by every test thread in the process.
    static STDIN_REDIRECT: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Which file a descriptor refers to.
    fn identity(fd: RawFd) -> (libc::dev_t, libc::ino_t) {
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: `fstat` writes a whole `stat` through the pointer, which
        // refers to live uninitialised storage of that type.
        let res = unsafe { libc::fstat(fd, st.as_mut_ptr()) };
        assert_eq!(res, 0, "fstat({fd}) failed");
        // SAFETY: `fstat` returned 0, so it initialised the whole structure.
        let st = unsafe { st.assume_init() };
        (st.st_dev, st.st_ino)
    }

    fn has_cloexec(fd: RawFd) -> bool {
        // SAFETY: `F_GETFD` takes no pointer arguments and only reads `fd`.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert_ne!(flags, -1, "F_GETFD({fd}) failed");
        flags & libc::FD_CLOEXEC != 0
    }

    #[test]
    fn redirect_stdio_rolls_back_when_clearing_close_on_exec_fails() {
        let _guard = STDIN_REDIRECT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = identity(libc::STDIN_FILENO);
        let pipe = Pipe::new().unwrap();
        assert_ne!(identity(pipe.read.as_raw_fd()), before);

        let err = FileDescriptor::redirect_stdio_with(&pipe.read, StdioDescriptor::Stdin, |_| {
            Err(Error::Cloexec(std::io::Error::other("injected failure")))
        })
        .unwrap_err();

        match &err {
            Error::Cloexec(source) => assert_eq!(source.to_string(), "injected failure"),
            other => panic!("expected the injected Error::Cloexec, got {other:?}"),
        }
        assert_eq!(identity(libc::STDIN_FILENO), before);
        assert!(!has_cloexec(libc::STDIN_FILENO));
    }

    #[test]
    fn redirect_stdio_installs_the_stream_and_hands_back_the_original() {
        let _guard = STDIN_REDIRECT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = identity(libc::STDIN_FILENO);
        let pipe = Pipe::new().unwrap();
        let pipe_identity = identity(pipe.read.as_raw_fd());
        assert_ne!(pipe_identity, before);

        let original =
            FileDescriptor::redirect_stdio_impl(&pipe.read, StdioDescriptor::Stdin).unwrap();
        let during = (
            identity(libc::STDIN_FILENO),
            has_cloexec(libc::STDIN_FILENO),
        );
        // Put stdin back before asserting, so a failure does not leave the
        // process reading from the pipe.
        let restored = FileDescriptor::redirect_stdio_impl(&original, StdioDescriptor::Stdin);
        let after = (
            identity(libc::STDIN_FILENO),
            has_cloexec(libc::STDIN_FILENO),
        );

        assert_eq!(during, (pipe_identity, false));
        assert!(restored.is_ok());
        assert_eq!(after, (before, false));
    }

    #[test]
    fn set_non_blocking_makes_an_empty_read_would_block() {
        let (mut a, _b) = socketpair_impl().unwrap();
        a.set_non_blocking(BlockingMode::NonBlocking).unwrap();
        let mut buf = [0_u8; 1];
        let err = a.read(&mut buf).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::WouldBlock);
    }
}
