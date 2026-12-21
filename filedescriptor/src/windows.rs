use crate::{
    AsRawFileDescriptor, AsRawSocketDescriptor, BlockingMode, Error, FileDescriptor,
    FromRawFileDescriptor, FromRawSocketDescriptor, HandleType, IntoRawFileDescriptor,
    IntoRawSocketDescriptor, OwnedHandle, Pipe, Result, StdioDescriptor, clamp_len_i32,
    clamp_len_u32,
};
use conv2::ValueFrom;
use std::io::{self, Error as IoError};
use std::os::windows::prelude::*;
use std::ptr;
use std::sync::OnceLock;
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Networking::WinSock::{
    ADDRESS_FAMILY, AF_INET, FIONBIO, INADDR_LOOPBACK, INVALID_SOCKET, SO_ERROR, SOCK_STREAM,
    SOCKADDR, SOCKADDR_IN, SOCKET, SOL_SOCKET, WSA_FLAG_NO_HANDLE_INHERIT, WSADATA, WSAENOTSOCK,
    WSAGetLastError, WSAPoll, WSASocketW, WSAStartup, accept, bind, closesocket, connect,
    getsockname, getsockopt, htonl, ioctlsocket, listen, recv, send,
};
pub use windows_sys::Win32::Networking::WinSock::{
    POLLERR, POLLHUP, POLLIN, POLLOUT, WSAPOLLFD as pollfd,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
#[cfg(test)]
use windows_sys::Win32::Storage::FileSystem::FILE_TYPE_UNKNOWN;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType, ReadFile, WriteFile,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};
use windows_sys::Win32::System::Pipes::{CreatePipe, GetNamedPipeInfo};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// `RawFileDescriptor` is a platform independent type alias for the
/// underlying platform file descriptor type.  It is primarily useful
/// for avoiding using `cfg` blocks in platform independent code.
pub type RawFileDescriptor = RawHandle;

/// `SocketDescriptor` is a platform independent type alias for the
/// underlying platform socket descriptor type.  It is primarily useful
/// for avoiding using `cfg` blocks in platform independent code.
pub type SocketDescriptor = SOCKET;

/// Reinterprets a handle as a winsock `SOCKET`. A `SOCKET` is a kernel handle
/// stored as an integer, so the address is exposed rather than cast.
fn socket_from_handle(handle: RawHandle) -> SOCKET {
    handle.expose_provenance()
}

/// The inverse of [`socket_from_handle`].
const fn handle_from_socket(socket: SOCKET) -> RawHandle {
    ptr::with_exposed_provenance_mut(socket)
}

/// Converts the `u64` std uses for raw sockets into a `SOCKET`. A value that
/// does not fit cannot name a socket on this target, so it becomes
/// `INVALID_SOCKET`, which `OwnedHandle` never closes or duplicates.
fn socket_from_raw_socket(raw: RawSocket) -> SOCKET {
    SOCKET::value_from(raw).unwrap_or(INVALID_SOCKET)
}

/// The inverse of [`socket_from_raw_socket`]. A `SOCKET` always fits a
/// `u64`; the fallback only exists so no conversion can panic.
fn raw_socket_from_socket(socket: SOCKET) -> RawSocket {
    RawSocket::value_from(socket).unwrap_or(RawSocket::MAX)
}

/// The size of `T` as the `u32` a Windows structure-size field takes. The
/// structures passed here are a few dozen bytes, so the saturating fallback is
/// unreachable; it exists so no conversion can panic.
fn size_u32<T>() -> u32 {
    u32::value_from(std::mem::size_of::<T>()).unwrap_or(u32::MAX)
}

/// The size of `T` as the `i32` winsock length arguments take; see
/// [`size_u32`].
fn size_i32<T>() -> i32 {
    i32::value_from(std::mem::size_of::<T>()).unwrap_or(i32::MAX)
}

impl<T: AsRawHandle> AsRawFileDescriptor for T {
    fn as_raw_file_descriptor(&self) -> RawFileDescriptor {
        self.as_raw_handle()
    }
}

impl<T: IntoRawHandle> IntoRawFileDescriptor for T {
    fn into_raw_file_descriptor(self) -> RawFileDescriptor {
        self.into_raw_handle()
    }
}

impl<T: FromRawHandle> FromRawFileDescriptor for T {
    unsafe fn from_raw_file_descriptor(handle: RawHandle) -> Self {
        // SAFETY: the caller of this unsafe trait method guarantees `handle`
        // is an open handle that nothing else closes, which is the contract
        // `from_raw_handle` requires.
        unsafe { Self::from_raw_handle(handle) }
    }
}

impl<T: AsRawSocket> AsRawSocketDescriptor for T {
    fn as_socket_descriptor(&self) -> SocketDescriptor {
        socket_from_raw_socket(self.as_raw_socket())
    }
}

impl<T: IntoRawSocket> IntoRawSocketDescriptor for T {
    fn into_socket_descriptor(self) -> SocketDescriptor {
        socket_from_raw_socket(self.into_raw_socket())
    }
}

impl<T: FromRawSocket> FromRawSocketDescriptor for T {
    unsafe fn from_socket_descriptor(handle: SocketDescriptor) -> Self {
        // SAFETY: the caller of this unsafe trait method guarantees `handle`
        // is an open socket that nothing else closes, which is the contract
        // `from_raw_socket` requires.
        unsafe { Self::from_raw_socket(raw_socket_from_socket(handle)) }
    }
}

// SAFETY: an `OwnedHandle` is a Windows kernel object reference. Handles are
// process-wide values, not tied to the creating thread, and `CloseHandle` /
// `closesocket` may be called from any thread, so moving one between threads
// is sound.
unsafe impl Send for OwnedHandle {}
// SAFETY: `OwnedHandle` has no interior mutability; the only operations
// reachable through `&self` pass the handle value to thread-safe Win32 calls.
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    fn probe_handle_type_if_unknown(handle: RawHandle, handle_type: HandleType) -> HandleType {
        match handle_type {
            HandleType::Unknown => Self::probe_handle_type(handle),
            t => t,
        }
    }

    pub(crate) fn probe_handle_type(handle: RawHandle) -> HandleType {
        // SAFETY: `GetFileType` accepts any handle value and reports
        // `FILE_TYPE_UNKNOWN` for one that is not valid.
        match unsafe { GetFileType(handle) } {
            FILE_TYPE_CHAR => HandleType::Char,
            FILE_TYPE_DISK => HandleType::Disk,
            FILE_TYPE_PIPE => {
                // Could be a pipe or a socket.  Test if for pipeness
                let mut flags = 0;
                let mut out_buf = 0;
                let mut in_buf = 0;
                let mut inst = 0;
                // SAFETY: the four out-pointers refer to live local integers
                // of the types `GetNamedPipeInfo` writes.
                let is_named_pipe = unsafe {
                    GetNamedPipeInfo(
                        handle,
                        &raw mut flags,
                        &raw mut out_buf,
                        &raw mut in_buf,
                        &raw mut inst,
                    )
                } != 0;
                if is_named_pipe {
                    HandleType::Pipe
                } else {
                    // It's probably a socket, but it may be a special device used
                    // when piping between WSL and native win32 apps.
                    let mut err = 0_i32;
                    let mut errsize = size_i32::<i32>();
                    // SAFETY: `optval` points at the live local `err`, which is
                    // `errsize` bytes long, and `optlen` at the live local
                    // `errsize`.
                    let not_a_socket = unsafe {
                        getsockopt(
                            socket_from_handle(handle),
                            SOL_SOCKET,
                            SO_ERROR,
                            (&raw mut err).cast(),
                            &raw mut errsize,
                        ) != 0
                            && WSAGetLastError() == WSAENOTSOCK
                    };
                    if not_a_socket {
                        HandleType::Pipe
                    } else {
                        HandleType::Socket
                    }
                }
            }
            _ => HandleType::Unknown,
        }
    }

    fn is_socket_handle(&self) -> bool {
        match self.handle_type {
            HandleType::Socket => true,
            HandleType::Unknown => Self::probe_handle_type(self.handle) == HandleType::Socket,
            _ => false,
        }
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE && !self.handle.is_null() {
            let is_socket = self.is_socket_handle();
            // SAFETY: `self.handle` is a valid handle owned by this
            // `OwnedHandle` (`into_raw_handle` forgets `self` before handing it
            // out), and drop runs once, so it is closed exactly once, with the
            // close function matching its kind.
            unsafe {
                if is_socket {
                    closesocket(socket_from_handle(self.handle));
                } else {
                    CloseHandle(self.handle);
                }
            };
        }
    }
}

impl FromRawHandle for OwnedHandle {
    unsafe fn from_raw_handle(handle: RawHandle) -> Self {
        Self {
            handle,
            handle_type: Self::probe_handle_type(handle),
        }
    }
}

impl OwnedHandle {
    #[inline]
    pub(crate) fn dup_impl<F: AsRawFileDescriptor>(f: &F, handle_type: HandleType) -> Result<Self> {
        let handle = f.as_raw_file_descriptor();
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Ok(Self {
                handle,
                handle_type,
            });
        }

        let handle_type = Self::probe_handle_type_if_unknown(handle, handle_type);

        // SAFETY: `GetCurrentProcess` has no preconditions. It returns the
        // constant current-process pseudo-handle, which refers to no kernel
        // object and so is never closed.
        let proc = unsafe { GetCurrentProcess() };
        let mut duped: HANDLE = INVALID_HANDLE_VALUE;
        // SAFETY: `handle` was checked above to be neither null nor
        // `INVALID_HANDLE_VALUE`, both process handles are the current-process
        // pseudo-handle, and `duped` is a live local the duplicate is written
        // to.
        let ok = unsafe {
            DuplicateHandle(
                proc,
                handle,
                proc,
                &raw mut duped,
                0,
                0, // not inheritable
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok == 0 {
            Err(IoError::last_os_error().into())
        } else {
            Ok(Self {
                handle: duped,
                handle_type,
            })
        }
    }
}

impl AsRawHandle for OwnedHandle {
    fn as_raw_handle(&self) -> RawHandle {
        self.handle
    }
}

impl IntoRawHandle for OwnedHandle {
    fn into_raw_handle(self) -> RawHandle {
        let handle = self.handle;
        std::mem::forget(self);
        handle
    }
}

impl FileDescriptor {
    #[inline]
    pub(crate) fn as_stdio_impl(&self) -> Result<std::process::Stdio> {
        let duped = self.handle.try_clone()?;
        let handle = duped.into_raw_handle();
        // SAFETY: `handle` was just released by `into_raw_handle`, so it is
        // open and owned by nothing else; `Stdio` takes over closing it.
        let stdio = unsafe { std::process::Stdio::from_raw_handle(handle) };
        Ok(stdio)
    }

    #[inline]
    pub(crate) fn into_stdio_impl(self) -> std::process::Stdio {
        let handle = self.into_raw_handle();
        // SAFETY: `handle` was just released by `into_raw_handle`, so it is
        // open and owned by nothing else; `Stdio` takes over closing it.
        unsafe { std::process::Stdio::from_raw_handle(handle) }
    }

    #[inline]
    pub(crate) fn as_file_impl(&self) -> Result<std::fs::File> {
        let duped = self.handle.try_clone()?;
        let handle = duped.into_raw_handle();
        // SAFETY: `handle` was just released by `into_raw_handle`, so it is
        // open and owned by nothing else; `File` takes over closing it.
        let stdio = unsafe { std::fs::File::from_raw_handle(handle) };
        Ok(stdio)
    }

    #[inline]
    pub(crate) fn set_non_blocking_impl(&mut self, mode: BlockingMode) -> Result<()> {
        if !self.handle.is_socket_handle() {
            return Err(Error::OnlySocketsNonBlocking);
        }

        let mut on = match mode {
            BlockingMode::Blocking => 0_u32,
            BlockingMode::NonBlocking => 1_u32,
        };
        // SAFETY: the descriptor was just confirmed to be a socket, and
        // `argp` points at the live local `on`, which `FIONBIO` reads.
        let res = unsafe { ioctlsocket(self.as_socket_descriptor(), FIONBIO, &raw mut on) };
        if res == 0 {
            Ok(())
        } else {
            Err(Error::FionBio(std::io::Error::last_os_error()))
        }
    }

    pub(crate) fn redirect_stdio_impl<F: AsRawFileDescriptor>(
        f: &F,
        stdio: StdioDescriptor,
    ) -> Result<Self> {
        let std_handle = match stdio {
            StdioDescriptor::Stdin => STD_INPUT_HANDLE,
            StdioDescriptor::Stdout => STD_OUTPUT_HANDLE,
            StdioDescriptor::Stderr => STD_ERROR_HANDLE,
        };

        // SAFETY: `GetStdHandle` takes one of the three standard-stream ids
        // and returns the process's handle for it, or a null/invalid value.
        // Only the raw value is kept here; it is not wrapped in an owner yet.
        let raw_std_handle = unsafe { GetStdHandle(std_handle) };

        // The duplicate is made first and the original standard handle is not
        // wrapped until the slot has been repointed: a failure before that
        // point must not close a handle the process is still using, so an
        // error here drops only the duplicate.
        let cloned_handle = OwnedHandle::dup(f)?;

        // SAFETY: `cloned_handle` is still owned here, so the raw handle it
        // yields is open for the duration of the call, and `SetStdHandle`
        // accepts any open handle for one of the three standard-stream ids.
        if unsafe { SetStdHandle(std_handle, cloned_handle.as_raw_handle()) } == 0 {
            // The slot was not changed; dropping `cloned_handle` closes the
            // duplicate, so nothing leaks.
            return Err(Error::SetStdHandle(std::io::Error::last_os_error()));
        }
        // The standard-stream slot now refers to the duplicate and owns it, so
        // it must not be closed when `cloned_handle` goes away.
        let _ = cloned_handle.into_raw_handle();

        // SAFETY: `SetStdHandle` succeeded, so the standard-stream slot no
        // longer refers to `raw_std_handle`; nothing else in this function
        // closes it, so the caller becomes its sole owner, which is the
        // documented behaviour of `redirect_stdio`. `OwnedHandle` tolerates
        // null and invalid values.
        Ok(unsafe { Self::from_raw_handle(raw_std_handle) })
    }
}

impl IntoRawHandle for FileDescriptor {
    fn into_raw_handle(self) -> RawHandle {
        self.handle.into_raw_handle()
    }
}

impl AsRawHandle for FileDescriptor {
    fn as_raw_handle(&self) -> RawHandle {
        self.handle.as_raw_handle()
    }
}

impl FromRawHandle for FileDescriptor {
    unsafe fn from_raw_handle(handle: RawHandle) -> Self {
        Self {
            // SAFETY: the caller of this unsafe trait method guarantees
            // `handle` is an open handle that nothing else closes.
            handle: unsafe { OwnedHandle::from_raw_handle(handle) },
        }
    }
}

impl IntoRawSocket for FileDescriptor {
    fn into_raw_socket(self) -> RawSocket {
        // A handle that is not a socket converts to a value that names no
        // socket, so winsock calls on it fail with `WSAENOTSOCK`; the
        // debug assertion catches the mistake in debug builds only.
        debug_assert!(self.handle.is_socket_handle());
        raw_socket_from_socket(socket_from_handle(self.handle.into_raw_handle()))
    }
}

impl AsRawSocket for FileDescriptor {
    fn as_raw_socket(&self) -> RawSocket {
        // A handle that is not a socket converts to a value that names no
        // socket, so winsock calls on it fail with `WSAENOTSOCK`; the
        // debug assertion catches the mistake in debug builds only.
        debug_assert!(self.handle.is_socket_handle());
        raw_socket_from_socket(socket_from_handle(self.handle.as_raw_handle()))
    }
}

impl FromRawSocket for FileDescriptor {
    unsafe fn from_raw_socket(handle: RawSocket) -> Self {
        Self {
            // SAFETY: the caller of this unsafe trait method guarantees
            // `handle` is an open socket that nothing else closes.
            handle: unsafe {
                OwnedHandle::from_raw_handle(handle_from_socket(socket_from_raw_socket(handle)))
            },
        }
    }
}

impl io::Read for FileDescriptor {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.handle.is_socket_handle() {
            // It's important to use the winsock functions to read/write
            // even though ReadFile and WriteFile technically work; only
            // the winsock functions respect non-blocking mode.
            //
            // SAFETY: the descriptor is an open socket owned by `self`, and
            // `buf` is a live writable allocation of at least the clamped
            // length.
            let num_read = unsafe {
                recv(
                    self.as_socket_descriptor(),
                    buf.as_mut_ptr(),
                    clamp_len_i32(buf.len()),
                    0,
                )
            };
            usize::value_from(num_read).map_err(|_| IoError::last_os_error())
        } else {
            let mut num_read = 0_u32;
            // SAFETY: the handle is an open handle owned by `self`, `buf` is a
            // live writable allocation of at least the clamped length,
            // `num_read` is a live local, and a null `OVERLAPPED` selects
            // synchronous I/O.
            let ok = unsafe {
                ReadFile(
                    self.handle.as_raw_handle(),
                    buf.as_mut_ptr(),
                    clamp_len_u32(buf.len()),
                    &raw mut num_read,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                let err = IoError::last_os_error();
                if err.kind() == std::io::ErrorKind::BrokenPipe {
                    Ok(0)
                } else {
                    Err(err)
                }
            } else {
                usize::value_from(num_read).map_err(|e| IoError::new(io::ErrorKind::InvalidData, e))
            }
        }
    }
}

impl io::Write for FileDescriptor {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.handle.is_socket_handle() {
            // SAFETY: the descriptor is an open socket owned by `self`, and
            // `buf` is a live readable allocation of at least the clamped
            // length.
            let num_wrote = unsafe {
                send(
                    self.as_socket_descriptor(),
                    buf.as_ptr(),
                    clamp_len_i32(buf.len()),
                    0,
                )
            };
            usize::value_from(num_wrote).map_err(|_| IoError::last_os_error())
        } else {
            let mut num_wrote = 0_u32;
            // SAFETY: the handle is an open handle owned by `self`, `buf` is a
            // live readable allocation of at least the clamped length,
            // `num_wrote` is a live local, and a null `OVERLAPPED` selects
            // synchronous I/O.
            let ok = unsafe {
                WriteFile(
                    self.handle.as_raw_handle(),
                    buf.as_ptr(),
                    clamp_len_u32(buf.len()),
                    &raw mut num_wrote,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                Err(IoError::last_os_error())
            } else {
                usize::value_from(num_wrote)
                    .map_err(|e| IoError::new(io::ErrorKind::InvalidData, e))
            }
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Pipe {
    /// Creates an anonymous pipe whose handles are not inheritable.
    ///
    /// # Errors
    ///
    /// Returns an error if the operating system cannot create the pipe.
    pub fn new() -> Result<Self> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_u32::<SECURITY_ATTRIBUTES>(),
            lpSecurityDescriptor: ptr::null_mut(),
            bInheritHandle: 0,
        };
        let mut read: HANDLE = INVALID_HANDLE_VALUE;
        let mut write: HANDLE = INVALID_HANDLE_VALUE;
        // SAFETY: `read`, `write` and `sa` are live locals of the types
        // `CreatePipe` reads and writes.
        if unsafe { CreatePipe(&raw mut read, &raw mut write, &raw const sa, 0) } == 0 {
            Err(Error::Pipe(IoError::last_os_error()))
        } else {
            Ok(Self {
                read: FileDescriptor {
                    handle: OwnedHandle {
                        handle: read,
                        handle_type: HandleType::Pipe,
                    },
                },
                write: FileDescriptor {
                    handle: OwnedHandle {
                        handle: write,
                        handle_type: HandleType::Pipe,
                    },
                },
            })
        }
    }
}

/// Starts winsock the first time it is called, and reports the `WSAStartup`
/// result on every call.
fn init_winsock() -> Result<()> {
    static START: OnceLock<i32> = OnceLock::new();
    let ret = *START.get_or_init(|| {
        // SAFETY: every field of `WSADATA` is an integer, array or pointer, so
        // the all-zero pattern is a valid value, which `WSAStartup` then
        // overwrites.
        let mut data: WSADATA = unsafe { std::mem::zeroed() };
        // SAFETY: `data` is a live local `WSAStartup` writes into.
        unsafe {
            WSAStartup(
                0x202, // version 2.2
                &raw mut data,
            )
        }
    });
    if ret == 0 {
        Ok(())
    } else {
        Err(Error::Socketpair(IoError::from_raw_os_error(ret)))
    }
}

fn socket(af: ADDRESS_FAMILY, sock_type: i32, proto: i32) -> Result<FileDescriptor> {
    // SAFETY: winsock was started by `init_winsock` before any caller reaches
    // here, and a null protocol-info pointer is allowed.
    let s = unsafe {
        WSASocketW(
            i32::from(af),
            sock_type,
            proto,
            ptr::null(),
            0,
            WSA_FLAG_NO_HANDLE_INHERIT,
        )
    };
    if s == INVALID_SOCKET {
        Err(Error::Socket(IoError::last_os_error()))
    } else {
        Ok(FileDescriptor {
            handle: OwnedHandle {
                handle: handle_from_socket(s),
                handle_type: HandleType::Socket,
            },
        })
    }
}

#[doc(hidden)]
pub fn socketpair_impl() -> Result<(FileDescriptor, FileDescriptor)> {
    init_winsock()?;

    let s = socket(AF_INET, SOCK_STREAM, 0)?;

    // SAFETY: all-zero is a valid `SOCKADDR_IN` (integers and a union of
    // integers).
    let mut in_addr: SOCKADDR_IN = unsafe { std::mem::zeroed() };
    in_addr.sin_family = AF_INET;
    // SAFETY: `htonl` is a pure byte-order conversion.
    in_addr.sin_addr.S_un.S_addr = unsafe { htonl(INADDR_LOOPBACK) };

    // SAFETY: `s` is an open socket, and `name` points at the live local
    // `in_addr`, which is `size_i32::<SOCKADDR_IN>()` bytes long.
    let bound = unsafe {
        bind(
            s.as_socket_descriptor(),
            (&raw const in_addr).cast::<SOCKADDR>(),
            size_i32::<SOCKADDR_IN>(),
        )
    };
    if bound != 0 {
        return Err(Error::Bind(IoError::last_os_error()));
    }

    let mut addr_len = size_i32::<SOCKADDR_IN>();

    // SAFETY: `s` is an open socket, `name` points at the live local
    // `in_addr`, which is `addr_len` bytes long, and `namelen` at the live
    // local `addr_len`.
    let named = unsafe {
        getsockname(
            s.as_socket_descriptor(),
            (&raw mut in_addr).cast::<SOCKADDR>(),
            &raw mut addr_len,
        )
    };
    if named != 0 {
        return Err(Error::Getsockname(IoError::last_os_error()));
    }

    // SAFETY: `s` is an open, bound socket.
    if unsafe { listen(s.as_socket_descriptor(), 1) } != 0 {
        return Err(Error::Listen(IoError::last_os_error()));
    }

    let client = socket(AF_INET, SOCK_STREAM, 0)?;

    // SAFETY: `client` is an open socket, and `name` points at the live local
    // `in_addr`, which is `addr_len` bytes long.
    let connected = unsafe {
        connect(
            client.as_socket_descriptor(),
            (&raw const in_addr).cast::<SOCKADDR>(),
            addr_len,
        )
    };
    if connected != 0 {
        return Err(Error::Connect(IoError::last_os_error()));
    }

    // SAFETY: `s` is an open listening socket; null address out-parameters are
    // allowed.
    let server = unsafe { accept(s.as_socket_descriptor(), ptr::null_mut(), ptr::null_mut()) };
    if server == INVALID_SOCKET {
        return Err(Error::Accept(IoError::last_os_error()));
    }
    let server = FileDescriptor {
        handle: OwnedHandle {
            handle: handle_from_socket(server),
            handle_type: HandleType::Socket,
        },
    };

    Ok((server, client))
}

#[doc(hidden)]
pub fn poll_impl(pfd: &mut [pollfd], duration: Option<Duration>) -> Result<usize> {
    let nfds = u32::value_from(pfd.len())
        .map_err(|_| Error::Poll(io::Error::from(io::ErrorKind::InvalidInput)))?;
    // SAFETY: `pfd` is a live, writable slice of `WSAPOLLFD`, and `nfds` is
    // its length.
    let poll_result = unsafe { WSAPoll(pfd.as_mut_ptr(), nfds, crate::poll_timeout_ms(duration)) };
    usize::value_from(poll_result).map_err(|_| Error::from(io::Error::last_os_error()))
}

#[cfg(test)]
mod test {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn socketpair() {
        let (mut a, mut b) = socketpair_impl().unwrap();
        a.write_all(b"hello").unwrap();
        let mut buf = [0u8; 5];
        assert_eq!(b.read(&mut buf).unwrap(), 5);
        assert_eq!(&buf, b"hello");
    }

    /// A borrowed raw handle that owns nothing, so a bogus value can be passed
    /// as the redirect source without anything closing it.
    struct BorrowedRaw(RawHandle);

    impl AsRawHandle for BorrowedRaw {
        fn as_raw_handle(&self) -> RawHandle {
            self.0
        }
    }

    /// Both tests change or inspect the process-wide standard output handle.
    static STDOUT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn current_stdout() -> RawHandle {
        // SAFETY: `GetStdHandle` takes a standard-stream id and returns the
        // process's handle for it, or a null/invalid value.
        unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }
    }

    #[test]
    fn redirect_stdio_round_trips_through_a_pipe() {
        // `read_to_end` below assumes no other process holds a copy of the
        // pipe's write end (a child spawned concurrently with inherited
        // stdout would keep it open and the read would never see EOF). That
        // holds under nextest's process-per-test isolation, which CI uses.
        let _guard = STDOUT_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Pipe { mut read, write } = Pipe::new().unwrap();
        let original =
            FileDescriptor::redirect_stdio_impl(&write, StdioDescriptor::Stdout).unwrap();

        let message = b"redirected\n";
        let mut num_wrote = 0_u32;
        // SAFETY: the handle is the current standard output, which now refers
        // to the open pipe duplicate; `message` is a live readable buffer of
        // the given length, `num_wrote` is a live local, and a null
        // `OVERLAPPED` selects synchronous I/O.
        let wrote = unsafe {
            WriteFile(
                current_stdout(),
                message.as_ptr(),
                clamp_len_u32(message.len()),
                &raw mut num_wrote,
                ptr::null_mut(),
            )
        };

        // Restore before asserting so a failure does not leave stdout
        // redirected for the rest of the test run.
        let restored = FileDescriptor::redirect_stdio_impl(&original, StdioDescriptor::Stdout);

        assert_ne!(wrote, 0);
        // Every writer of the pipe must be closed for the read side to see
        // end of file: the test's own end and the duplicate that was standard
        // output until the restore.
        drop(write);
        drop(restored.unwrap());
        let mut output = Vec::new();
        read.read_to_end(&mut output).unwrap();
        // Other output may have reached standard output while it was
        // redirected, so the message must be present, not the whole content.
        assert!(
            output
                .windows(message.len())
                .any(|window| window == message)
        );
    }

    #[test]
    fn failed_redirect_leaves_the_standard_handle_open_and_unchanged() {
        let _guard = STDOUT_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Install a known, valid handle first so the comparison does not
        // depend on what the test harness gave the process as standard output.
        let pipe = Pipe::new().unwrap();
        let original =
            FileDescriptor::redirect_stdio_impl(&pipe.write, StdioDescriptor::Stdout).unwrap();

        let before = current_stdout();
        // SAFETY: `GetFileType` accepts any handle value.
        let type_before = unsafe { GetFileType(before) };

        // A handle value that names nothing makes `DuplicateHandle` fail.
        let bogus = BorrowedRaw(ptr::with_exposed_provenance_mut(0x00ff_fff0));
        let result = FileDescriptor::redirect_stdio_impl(&bogus, StdioDescriptor::Stdout);

        let after = current_stdout();
        // SAFETY: as above.
        let type_after = unsafe { GetFileType(after) };

        // Restore before asserting so a failure does not leave stdout
        // redirected for the rest of the test run.
        let restored = FileDescriptor::redirect_stdio_impl(&original, StdioDescriptor::Stdout);

        assert_ne!(type_before, FILE_TYPE_UNKNOWN);
        assert!(result.is_err());
        assert_eq!(before, after);
        assert_eq!(type_before, type_after);
        drop(restored.unwrap());
    }

    #[test]
    fn socket_conversions_round_trip() {
        let handle = handle_from_socket(0x1234);
        assert_eq!(socket_from_handle(handle), 0x1234);
        assert_eq!(
            socket_from_raw_socket(raw_socket_from_socket(0x1234)),
            0x1234
        );
    }
}
